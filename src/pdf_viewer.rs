use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::Instant;

use egui::{
    Align, Align2, Color32, ColorImage, CornerRadius, CursorIcon, FontId, Key, Layout, Margin,
    Pos2, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, TextureOptions, Ui, Vec2,
};

use crate::config::PdfReadingState;
use crate::theme::ThemePalette;

const MAX_CACHED_TEXTURES: usize = 24;
const MAX_CACHE_BYTES: usize = 128 * 1024 * 1024;
const PAGE_GAP: f32 = 16.0;
const TOP_PAD: f32 = 20.0;
const BOTTOM_PAD: f32 = 48.0;
const MAX_RENDER_DIM_PX: u32 = 3200;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct PdfDest {
    pub page_idx: usize,
    /// Normalized vertical offset in `[0.0, 1.0)` from top of the rendered page.
    pub y_frac: f32,
}

#[derive(Debug, Clone)]
pub enum PdfLinkTarget {
    Internal(PdfDest),
    ExternalUri(String),
}

#[derive(Debug, Clone)]
pub struct PdfLink {
    /// Normalized bounding box inside `[0.0, 1.0] x [0.0, 1.0]` (top-left origin).
    pub norm_rect: Rect,
    pub target: PdfLinkTarget,
}

#[derive(Debug, Clone)]
pub struct PdfOutlineItem {
    pub title: String,
    pub level: u8,
    pub dest: Option<PdfDest>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct PageTexKey {
    page_idx: usize,
    width_px: u32,
    dark_invert: bool,
}

struct RenderJob {
    key: PageTexKey,
    width_px: u32,
    height_px: u32,
}

struct RenderResult {
    key: PageTexKey,
    width_px: u32,
    height_px: u32,
    rgba: Vec<u8>,
}

struct CachedPageTex {
    texture: TextureHandle,
    bytes: usize,
    last_used_frame: u64,
}

pub struct PdfViewer {
    pub page_sizes: Vec<Vec2>,
    /// Internal & URI link annotations per 0-based page index.
    pub page_links: Vec<Vec<PdfLink>>,
    /// Embedded PDF Table of Contents / Bookmarks (`/Outlines`).
    pub outlines: Vec<PdfOutlineItem>,
    pub load_error: Option<String>,
    pub scroll_y: f32,
    pub scroll_x: f32,
    pub zoom: f32,
    pub fit_width: bool,
    pub dark_invert: bool,
    pub current_page: usize,
    pub current_page_frac: f32,
    effective_scale: f32,
    last_viewport_w: f32,
    pending_restore: Option<PdfReadingState>,
    pending_jump_dest: Option<PdfDest>,
    jump_back_stack: Vec<PdfReadingState>,
    jump_forward_stack: Vec<PdfReadingState>,
    /// Brief visual arrival indicator `(page_idx, y_frac, timestamp)` after jumping via a link.
    jump_flash: Option<(usize, f32, Instant)>,
    page_input_buf: String,
    page_input_focused: bool,
    dragging_scrollbar: bool,
    dirty_position: bool,
    last_position_change: Instant,
    frame_counter: u64,
    cache: HashMap<PageTexKey, CachedPageTex>,
    cached_bytes: usize,
    /// Most recent texture rendered for each page (any resolution) to avoid flash during zoom.
    fallback_by_page: HashMap<usize, TextureHandle>,
    in_flight: HashSet<PageTexKey>,
    job_tx: Option<Sender<RenderJob>>,
    res_rx: Option<Receiver<RenderResult>>,
}

impl PdfViewer {
    pub fn open(
        path: PathBuf,
        saved: Option<PdfReadingState>,
        ctx: egui::Context,
        viewport_id: egui::ViewportId,
    ) -> Self {
        let initial_state = saved.clone().unwrap_or_default();
        let (page_sizes, page_links, outlines, load_error) = match cg_pdf::CgPdfDoc::open(&path) {
            Ok(doc) => {
                let sizes = doc.page_sizes();
                if sizes.is_empty() {
                    (
                        Vec::new(),
                        Vec::new(),
                        Vec::new(),
                        Some("PDF 文件不包含任何页面".to_string()),
                    )
                } else {
                    let (links, outlines) = doc.extract_links_and_outlines();
                    (sizes, links, outlines, None)
                }
            }
            Err(e) => (Vec::new(), Vec::new(), Vec::new(), Some(e)),
        };

        let (job_tx, res_rx) = if load_error.is_none() {
            let (jtx, jrx) = mpsc::channel::<RenderJob>();
            let (rtx, rrx) = mpsc::channel::<RenderResult>();
            let worker_path = path.clone();
            let worker_ctx = ctx;
            std::thread::Builder::new()
                .name("pdf-render".to_string())
                .spawn(move || {
                    let Ok(doc) = cg_pdf::CgPdfDoc::open(&worker_path) else {
                        return;
                    };
                    while let Ok(first) = jrx.recv() {
                        // Drain queued jobs and keep only the latest request per page_idx
                        // so fast scrolling doesn't waste time on obsolete zoom/scroll jobs.
                        let mut batch = vec![first];
                        while let Ok(more) = jrx.try_recv() {
                            batch.push(more);
                        }
                        let mut dedup: Vec<RenderJob> = Vec::new();
                        let mut seen = HashSet::new();
                        for job in batch.into_iter().rev() {
                            if seen.insert(job.key.page_idx) {
                                dedup.push(job);
                            }
                        }
                        dedup.reverse();

                        for job in dedup {
                            if let Ok(rgba) = doc.render_page(
                                job.key.page_idx,
                                job.width_px,
                                job.height_px,
                                job.key.dark_invert,
                            ) {
                                let _ = rtx.send(RenderResult {
                                    key: job.key,
                                    width_px: job.width_px,
                                    height_px: job.height_px,
                                    rgba,
                                });
                                worker_ctx.request_repaint_of(viewport_id);
                            }
                        }
                    }
                })
                .ok();
            (Some(jtx), Some(rrx))
        } else {
            (None, None)
        };

        let clamped_page = if page_sizes.is_empty() {
            0
        } else {
            initial_state.page.min(page_sizes.len() - 1)
        };
        let clamped_frac = initial_state.page_frac.clamp(0.0, 0.99);
        let restored = PdfReadingState {
            page: clamped_page,
            page_frac: clamped_frac,
            zoom: initial_state.zoom.clamp(0.4, 3.5),
            fit_width: initial_state.fit_width,
            dark_invert: initial_state.dark_invert,
        };

        Self {
            page_sizes,
            page_links,
            outlines,
            load_error,
            scroll_y: 0.0,
            scroll_x: 0.0,
            zoom: restored.zoom,
            fit_width: restored.fit_width,
            dark_invert: restored.dark_invert,
            current_page: clamped_page,
            current_page_frac: clamped_frac,
            effective_scale: restored.zoom,
            last_viewport_w: 0.0,
            pending_restore: saved.map(|_| restored),
            pending_jump_dest: None,
            jump_back_stack: Vec::new(),
            jump_forward_stack: Vec::new(),
            jump_flash: None,
            page_input_buf: format!("{}", clamped_page + 1),
            page_input_focused: false,
            dragging_scrollbar: false,
            dirty_position: false,
            last_position_change: Instant::now(),
            frame_counter: 0,
            cache: HashMap::new(),
            cached_bytes: 0,
            fallback_by_page: HashMap::new(),
            in_flight: HashSet::new(),
            job_tx,
            res_rx,
        }
    }

    pub fn page_count(&self) -> usize {
        self.page_sizes.len()
    }

    pub fn current_page_1based(&self) -> usize {
        if self.page_sizes.is_empty() {
            0
        } else {
            (self.current_page + 1).min(self.page_sizes.len())
        }
    }

    pub fn effective_zoom_pct(&self) -> u32 {
        (self.effective_scale * 100.0).round().max(10.0) as u32
    }

    pub fn reading_state(&self) -> PdfReadingState {
        PdfReadingState {
            page: self.current_page,
            page_frac: self.current_page_frac.clamp(0.0, 0.99),
            zoom: self.zoom.clamp(0.4, 3.5),
            fit_width: self.fit_width,
            dark_invert: self.dark_invert,
        }
    }

    /// Returns `Some(state)` once ~600ms have elapsed since the last scroll/zoom change.
    pub fn take_debounced_save(&mut self) -> Option<PdfReadingState> {
        if self.dirty_position && self.last_position_change.elapsed().as_secs_f32() >= 0.6 {
            self.dirty_position = false;
            Some(self.reading_state())
        } else {
            None
        }
    }

    fn mark_position_dirty(&mut self) {
        self.dirty_position = true;
        self.last_position_change = Instant::now();
    }

    pub fn jump_to_page(&mut self, page_0based: usize) {
        self.jump_to_dest(
            PdfDest {
                page_idx: page_0based,
                y_frac: 0.0,
            },
            false,
        );
    }

    pub fn jump_to_dest(&mut self, dest: PdfDest, record_history: bool) {
        if self.page_sizes.is_empty() {
            return;
        }
        let target_page = dest.page_idx.min(self.page_sizes.len() - 1);
        let target_frac = dest.y_frac.clamp(0.0, 0.98);
        if record_history {
            let cur = self.reading_state();
            if cur.page != target_page || (cur.page_frac - target_frac).abs() > 0.04 {
                self.jump_back_stack.push(cur);
                if self.jump_back_stack.len() > 64 {
                    self.jump_back_stack.remove(0);
                }
                self.jump_forward_stack.clear();
            }
            self.jump_flash = Some((target_page, target_frac, Instant::now()));
        }
        self.pending_jump_dest = Some(PdfDest {
            page_idx: target_page,
            y_frac: target_frac,
        });
        self.pending_restore = None;
        self.current_page = target_page;
        self.current_page_frac = target_frac;
        self.page_input_buf = format!("{}", target_page + 1);
        self.mark_position_dirty();
    }

    pub fn can_go_back(&self) -> bool {
        !self.jump_back_stack.is_empty()
    }

    pub fn can_go_forward(&self) -> bool {
        !self.jump_forward_stack.is_empty()
    }

    pub fn go_back(&mut self) {
        let Some(prev) = self.jump_back_stack.pop() else {
            return;
        };
        self.jump_forward_stack.push(self.reading_state());
        self.jump_to_dest(
            PdfDest {
                page_idx: prev.page,
                y_frac: prev.page_frac,
            },
            false,
        );
    }

    pub fn go_forward(&mut self) {
        let Some(next) = self.jump_forward_stack.pop() else {
            return;
        };
        self.jump_back_stack.push(self.reading_state());
        self.jump_to_dest(
            PdfDest {
                page_idx: next.page,
                y_frac: next.page_frac,
            },
            false,
        );
    }

    pub fn zoom_in(&mut self) {
        let base = if self.fit_width {
            self.effective_scale
        } else {
            self.zoom
        };
        self.fit_width = false;
        self.zoom = ((base + 0.15) * 20.0).round() / 20.0;
        self.zoom = self.zoom.clamp(0.4, 3.5);
        self.pending_restore = Some(self.reading_state());
        self.mark_position_dirty();
    }

    pub fn zoom_out(&mut self) {
        let base = if self.fit_width {
            self.effective_scale
        } else {
            self.zoom
        };
        self.fit_width = false;
        self.zoom = ((base - 0.15) * 20.0).round() / 20.0;
        self.zoom = self.zoom.clamp(0.4, 3.5);
        self.pending_restore = Some(self.reading_state());
        self.mark_position_dirty();
    }

    pub fn reset_fit_width(&mut self) {
        self.fit_width = true;
        self.pending_restore = Some(self.reading_state());
        self.mark_position_dirty();
    }

    fn poll_rendered_pages(&mut self, ctx: &egui::Context) {
        let mut received = Vec::new();
        if let Some(rx) = &self.res_rx {
            while let Ok(res) = rx.try_recv() {
                received.push(res);
            }
        }
        for res in received {
            self.in_flight.remove(&res.key);
            if res.width_px == 0 || res.height_px == 0 {
                continue;
            }
            let bytes = res.rgba.len();
            let img = ColorImage::from_rgba_unmultiplied(
                [res.width_px as usize, res.height_px as usize],
                &res.rgba,
            );
            let tex = ctx.load_texture(
                format!(
                    "pdf_p{}_{}_{}",
                    res.key.page_idx, res.key.width_px, res.key.dark_invert as u8
                ),
                img,
                TextureOptions::LINEAR,
            );
            self.fallback_by_page.insert(res.key.page_idx, tex.clone());
            if let Some(prev) = self.cache.insert(
                res.key,
                CachedPageTex {
                    texture: tex,
                    bytes,
                    last_used_frame: self.frame_counter,
                },
            ) {
                self.cached_bytes = self.cached_bytes.saturating_sub(prev.bytes);
            }
            self.cached_bytes = self.cached_bytes.saturating_add(bytes);
            if self.cache.len() > MAX_CACHED_TEXTURES || self.cached_bytes > MAX_CACHE_BYTES {
                self.evict_lru();
            }
        }
    }

    fn evict_lru(&mut self) {
        while self.cache.len() > MAX_CACHED_TEXTURES
            || (self.cached_bytes > MAX_CACHE_BYTES && self.cache.len() > 2)
        {
            let Some(oldest_key) = self
                .cache
                .iter()
                .min_by_key(|(_, v)| v.last_used_frame)
                .map(|(k, _)| *k)
            else {
                break;
            };
            if let Some(removed) = self.cache.remove(&oldest_key) {
                self.cached_bytes = self.cached_bytes.saturating_sub(removed.bytes);
                if self
                    .fallback_by_page
                    .get(&oldest_key.page_idx)
                    .is_some_and(|fb| fb.id() == removed.texture.id())
                {
                    self.fallback_by_page.remove(&oldest_key.page_idx);
                }
            }
        }
    }

    fn compute_layout(&self, viewport_w: f32) -> (Vec<f32>, Vec<Vec2>, f32, f32) {
        let h_pad = (viewport_w * 0.05).clamp(20.0, 44.0);
        let max_page_w = (viewport_w - h_pad * 2.0).max(160.0);
        // Reference width for `fit_width` mode: fit the widest/median page cleanly up to 980pt
        let ref_page_w = self
            .page_sizes
            .get(self.current_page)
            .or_else(|| self.page_sizes.first())
            .map(|s| s.x.max(100.0))
            .unwrap_or(612.0);
        let scale = if self.fit_width {
            (max_page_w.min(980.0) / ref_page_w).clamp(0.35, 3.0)
        } else {
            self.zoom.clamp(0.4, 3.5)
        };

        let mut tops = Vec::with_capacity(self.page_sizes.len());
        let mut sizes = Vec::with_capacity(self.page_sizes.len());
        let mut y = TOP_PAD;
        for &sz in &self.page_sizes {
            let draw_w = (sz.x * scale).max(60.0);
            let draw_h = (sz.y * scale).max(60.0);
            tops.push(y);
            sizes.push(Vec2::new(draw_w, draw_h));
            y += draw_h + PAGE_GAP;
        }
        let total_h = (y - PAGE_GAP).max(TOP_PAD) + BOTTOM_PAD;
        (tops, sizes, total_h, scale)
    }

    fn update_current_page_from_scroll(&mut self, tops: &[f32], sizes: &[Vec2]) {
        if tops.is_empty() {
            return;
        }
        // Track the page occupying the upper-top of the viewport (small 24pt bias so
        // scrolling barely past a page gap cleanly advances the page number).
        let probe_y = self.scroll_y + 24.0;
        let idx = tops
            .partition_point(|&t| t <= probe_y)
            .saturating_sub(1)
            .min(tops.len() - 1);
        let page_h = sizes[idx].y.max(1.0);
        let frac = ((self.scroll_y - tops[idx]) / page_h).clamp(0.0, 0.99);

        if idx != self.current_page || (frac - self.current_page_frac).abs() > 0.005 {
            self.current_page = idx;
            self.current_page_frac = frac;
            if !self.page_input_focused {
                self.page_input_buf = format!("{}", idx + 1);
            }
            self.mark_position_dirty();
        }
    }

    pub fn render_toolbar(
        &mut self,
        ui: &mut Ui,
        breadcrumb_parts: &[String],
        palette: &ThemePalette,
    ) {
        let header_w = ui.available_width().max(120.0);
        let frame = egui::Frame::new()
            .fill(palette.bg_editor)
            .inner_margin(Margin::symmetric(20, 6));

        let resp = frame.show(ui, |ui| {
            ui.set_width((header_w - 40.0).max(80.0));
            ui.set_height(24.0);
            ui.set_clip_rect(ui.max_rect());
            let inner_w = ui.available_width();
            let controls_w = if self.can_go_back() || self.can_go_forward() {
                356.0
            } else {
                296.0
            };
            let left_w = (inner_w - controls_w - 8.0).max(60.0);

            ui.horizontal_centered(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(left_w, 24.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_clip_rect(ui.max_rect());
                        for (idx, part) in breadcrumb_parts.iter().enumerate() {
                            let is_last = idx + 1 == breadcrumb_parts.len();
                            if idx > 0 {
                                ui.label(RichText::new("›").size(12.0).color(palette.text_muted));
                            }
                            ui.add(
                                egui::Label::new(
                                    RichText::new(part)
                                        .size(12.0)
                                        .color(if is_last {
                                            palette.text_secondary
                                        } else {
                                            palette.text_muted
                                        }),
                                )
                                .truncate(),
                            );
                        }
                    },
                );

                // Right-aligned minimalist PDF navigation & zoom controls
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;

                    // Dark paper invert toggle (only highlight in dark mode or when active)
                    let inv_btn = egui::Button::new(
                        RichText::new(if self.dark_invert { "深色纸" } else { "原色纸" })
                            .size(10.5)
                            .color(if self.dark_invert {
                                palette.heading
                            } else {
                                palette.text_muted
                            }),
                    )
                    .fill(if self.dark_invert {
                        palette.accent_soft
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(Stroke::new(
                        1.0,
                        if self.dark_invert {
                            palette.border_strong
                        } else {
                            palette.border
                        },
                    ))
                    .corner_radius(CornerRadius::same(5))
                    .min_size(Vec2::new(46.0, 21.0));
                    if ui
                        .add(inv_btn)
                        .on_hover_text("切换 PDF 夜间反色纸张")
                        .clicked()
                    {
                        self.dark_invert = !self.dark_invert;
                        self.fallback_by_page.clear();
                        self.mark_position_dirty();
                    }

                    // Fit width toggle
                    let fit_btn = egui::Button::new(
                        RichText::new("适宽").size(10.5).color(if self.fit_width {
                            palette.heading
                        } else {
                            palette.text_muted
                        }),
                    )
                    .fill(if self.fit_width {
                        palette.accent_soft
                    } else {
                        Color32::TRANSPARENT
                    })
                    .stroke(Stroke::new(
                        1.0,
                        if self.fit_width {
                            palette.border_strong
                        } else {
                            palette.border
                        },
                    ))
                    .corner_radius(CornerRadius::same(5))
                    .min_size(Vec2::new(36.0, 21.0));
                    if ui
                        .add(fit_btn)
                        .on_hover_text("自动适应编辑器宽度")
                        .clicked()
                    {
                        self.reset_fit_width();
                    }

                    // Zoom + / pct / -
                    let small_btn = |ui: &mut Ui, label: &str, tip: &str| -> bool {
                        let (r, resp) =
                            ui.allocate_exact_size(Vec2::new(20.0, 21.0), Sense::click());
                        if resp.hovered() {
                            ui.painter()
                                .rect_filled(r, CornerRadius::same(4), palette.bg_tab_hover);
                            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
                        }
                        ui.painter().text(
                            r.center(),
                            Align2::CENTER_CENTER,
                            label,
                            FontId::proportional(13.0),
                            if resp.hovered() {
                                palette.heading
                            } else {
                                palette.text_secondary
                            },
                        );
                        resp.on_hover_text(tip).clicked()
                    };

                    if small_btn(ui, "+", "放大 (Cmd+=)") {
                        self.zoom_in();
                    }
                    ui.label(
                        RichText::new(format!("{}%", self.effective_zoom_pct()))
                            .size(11.0)
                            .monospace()
                            .color(palette.text_secondary),
                    );
                    if small_btn(ui, "−", "缩小 (Cmd+-)") {
                        self.zoom_out();
                    }

                    ui.add_space(6.0);

                    // Next page / page input / total / Prev page
                    let total = self.page_count();
                    if small_btn(ui, "›", "下一页") && self.current_page + 1 < total {
                        self.jump_to_page(self.current_page + 1);
                    }
                    ui.label(
                        RichText::new(format!("/ {total}"))
                            .size(11.0)
                            .color(palette.text_muted),
                    );

                    let edit_resp = ui.add(
                        egui::TextEdit::singleline(&mut self.page_input_buf)
                            .font(FontId::monospace(11.0))
                            .align(Align2::CENTER_CENTER)
                            .desired_width(34.0),
                    );
                    self.page_input_focused = edit_resp.has_focus();
                    if edit_resp.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)) {
                        if let Ok(p) = self.page_input_buf.trim().parse::<usize>() {
                            if p >= 1 && p <= total {
                                self.jump_to_page(p - 1);
                            }
                        }
                        self.page_input_buf = format!("{}", self.current_page_1based());
                    }

                    if small_btn(ui, "‹", "上一页") && self.current_page > 0 {
                        self.jump_to_page(self.current_page - 1);
                    }

                    // Jump Back / Forward buttons (shown whenever link/TOC jump history exists)
                    if self.can_go_forward() {
                        ui.add_space(4.0);
                        if small_btn(ui, "↪", "前进到跳转位置 (Alt+→)") {
                            self.go_forward();
                        }
                    }
                    if self.can_go_back() {
                        ui.add_space(2.0);
                        if small_btn(ui, "↩", "返回跳转前位置 (Alt+←)") {
                            self.go_back();
                        }
                    }
                });
            });
        });

        let rect = resp.response.rect;
        ui.painter().line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            Stroke::new(1.0, palette.border_subtle),
        );
    }

    pub fn ui(
        &mut self,
        ui: &mut Ui,
        palette: &ThemePalette,
        allow_keyboard: bool,
        allow_scroll: bool,
    ) {
        self.frame_counter = self.frame_counter.wrapping_add(1);
        self.poll_rendered_pages(ui.ctx());

        let avail_rect = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        let avail = Vec2::new(avail_rect.width().max(1.0), avail_rect.height().max(1.0));
        let (_, viewport_rect) = ui.allocate_space(avail);
        let painter = ui.painter_at(viewport_rect);
        painter.rect_filled(viewport_rect, CornerRadius::ZERO, palette.bg_editor);

        if let Some(err) = &self.load_error {
            painter.text(
                viewport_rect.center(),
                Align2::CENTER_CENTER,
                format!("无法打开 PDF：{err}"),
                FontId::proportional(14.0),
                palette.danger,
            );
            return;
        }
        if self.page_sizes.is_empty() {
            return;
        }

        // Preserve reading spot if the viewport width changed while in fit_width mode
        let width_changed =
            self.last_viewport_w > 10.0 && (self.last_viewport_w - viewport_rect.width()).abs() > 2.0;
        if width_changed && self.fit_width && self.pending_restore.is_none() {
            self.pending_restore = Some(self.reading_state());
        }
        self.last_viewport_w = viewport_rect.width();

        let (tops, sizes, total_h, scale) = self.compute_layout(viewport_rect.width());
        self.effective_scale = scale;
        let max_scroll = (total_h - viewport_rect.height()).max(0.0);

        // Apply pending exact position restore on first frame (or after resize/zoom)
        if let Some(restore) = self.pending_restore.take() {
            if viewport_rect.width() > 10.0 {
                let idx = restore.page.min(tops.len() - 1);
                let target_y = tops[idx] + restore.page_frac.clamp(0.0, 0.99) * sizes[idx].y;
                self.scroll_y = target_y.clamp(0.0, max_scroll);
                self.current_page = idx;
                self.current_page_frac = restore.page_frac.clamp(0.0, 0.99);
                if !self.page_input_focused {
                    self.page_input_buf = format!("{}", idx + 1);
                }
            } else {
                self.pending_restore = Some(restore);
            }
        }

        // Apply explicit destination jump (from internal link, TOC bookmark, or page input)
        if let Some(dest) = self.pending_jump_dest.take() {
            let idx = dest.page_idx.min(tops.len() - 1);
            let y_off = if dest.y_frac > 0.001 {
                // Leave a comfortable ~24pt breathing margin above the target heading/equation
                (dest.y_frac * sizes[idx].y - 24.0).max(-12.0)
            } else {
                -12.0
            };
            self.scroll_y = (tops[idx] + y_off).clamp(0.0, max_scroll);
        }

        // Mouse wheel smooth scrolling (vertical + horizontal when zoomed) & trackpad pinch zoom
        let hovered_viewport = allow_scroll && ui.rect_contains_pointer(viewport_rect);
        if hovered_viewport {
            let scroll_delta = ui.input(|i| i.smooth_scroll_delta);
            if scroll_delta.y.abs() > 0.01 {
                self.scroll_y -= scroll_delta.y;
            }
            if scroll_delta.x.abs() > 0.01 {
                self.scroll_x -= scroll_delta.x;
            }
            let pinch = ui.input(|i| i.zoom_delta());
            if (pinch - 1.0).abs() > 0.005 {
                let base = if self.fit_width {
                    self.effective_scale
                } else {
                    self.zoom
                };
                self.fit_width = false;
                self.zoom = (base * pinch).clamp(0.4, 3.5);
                self.pending_restore = Some(self.reading_state());
                self.mark_position_dirty();
            }
        }

        // Keyboard reading navigation (when no modal/input is focused)
        if allow_keyboard && !self.page_input_focused {
            let mut key_delta = 0.0f32;
            let mut jump_target: Option<usize> = None;
            let mut do_back = false;
            let mut do_forward = false;
            ui.input(|i| {
                let m = i.modifiers;
                if (m.alt && i.key_pressed(Key::ArrowLeft))
                    || (m.command && !m.shift && i.key_pressed(Key::OpenBracket))
                {
                    do_back = true;
                } else if (m.alt && i.key_pressed(Key::ArrowRight))
                    || (m.command && !m.shift && i.key_pressed(Key::CloseBracket))
                {
                    do_forward = true;
                } else if i.key_pressed(Key::PageDown) || (i.key_pressed(Key::Space) && !m.shift) {
                    key_delta += viewport_rect.height() * 0.85;
                } else if i.key_pressed(Key::PageUp) || (i.key_pressed(Key::Space) && m.shift) {
                    key_delta -= viewport_rect.height() * 0.85;
                } else if i.key_pressed(Key::ArrowDown) && m.command {
                    jump_target = Some(tops.len().saturating_sub(1));
                } else if i.key_pressed(Key::ArrowUp) && m.command {
                    jump_target = Some(0);
                } else if i.key_pressed(Key::ArrowDown) || i.key_pressed(Key::J) {
                    key_delta += 84.0;
                } else if i.key_pressed(Key::ArrowUp) || i.key_pressed(Key::K) {
                    key_delta -= 84.0;
                } else if i.key_pressed(Key::ArrowRight) && !m.any() {
                    if self.current_page + 1 < tops.len() {
                        jump_target = Some(self.current_page + 1);
                    }
                } else if i.key_pressed(Key::ArrowLeft) && !m.any() {
                    if self.current_page > 0 {
                        jump_target = Some(self.current_page - 1);
                    }
                } else if i.key_pressed(Key::Home) {
                    jump_target = Some(0);
                } else if i.key_pressed(Key::End) {
                    jump_target = Some(tops.len().saturating_sub(1));
                }
            });
            if do_back {
                self.go_back();
            } else if do_forward {
                self.go_forward();
            }
            if key_delta.abs() > 0.1 {
                self.scroll_y += key_delta;
            }
            if let Some(p) = jump_target {
                self.scroll_y = (tops[p] - 12.0).clamp(0.0, max_scroll);
            }
        }

        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);

        // Interactive scrollbar
        let mut hover_pointer = false;
        self.handle_and_paint_scrollbar(
            ui,
            &painter,
            viewport_rect,
            total_h,
            max_scroll,
            palette,
            &mut hover_pointer,
        );
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);
        self.update_current_page_from_scroll(&tops, &sizes);

        // Determine visible page range + prefetch margin (1 above, 2 below)
        let vis_top = self.scroll_y;
        let vis_bot = self.scroll_y + viewport_rect.height();
        let first_vis = tops
            .partition_point(|&t| t <= vis_top)
            .saturating_sub(1);
        let mut last_vis = first_vis;
        while last_vis + 1 < tops.len() && tops[last_vis + 1] <= vis_bot {
            last_vis += 1;
        }
        let prefetch_start = first_vis.saturating_sub(1);
        let prefetch_end = (last_vis + 2).min(tops.len().saturating_sub(1));

        let max_page_w = sizes.iter().map(|s| s.x).fold(0.0_f32, f32::max);
        let max_scroll_x = ((max_page_w + 40.0) - viewport_rect.width()).max(0.0) * 0.5;
        self.scroll_x = self.scroll_x.clamp(-max_scroll_x, max_scroll_x);

        let dpr = ui.ctx().pixels_per_point().clamp(1.0, 3.0);

        let pointer_pos = ui.input(|i| i.pointer.hover_pos());
        let primary_clicked = ui.input(|i| i.pointer.primary_clicked())
            && !self.dragging_scrollbar
            && pointer_pos.is_some_and(|p| viewport_rect.contains(p));
        let mut clicked_link: Option<PdfLinkTarget> = None;
        let mut hovered_link_tip: Option<(Pos2, String)> = None;

        // Expire arrival flash smoothly after 0.9s
        if let Some((_, _, ts)) = self.jump_flash {
            if ts.elapsed().as_secs_f32() > 0.95 {
                self.jump_flash = None;
            } else {
                ui.ctx().request_repaint();
            }
        }

        // Request background rendering for visible + prefetch pages
        for idx in prefetch_start..=prefetch_end {
            let draw_sz = sizes[idx];
            // Quantize width in 16px buckets to avoid cache thrash on micro-resizes
            let raw_w = ((draw_sz.x * dpr).round() as u32).clamp(64, MAX_RENDER_DIM_PX);
            let q_w = ((raw_w + 15) / 16) * 16;
            let aspect = (draw_sz.y / draw_sz.x.max(1.0)).max(0.1);
            let q_h = ((q_w as f32 * aspect).round() as u32).clamp(64, MAX_RENDER_DIM_PX);

            let key = PageTexKey {
                page_idx: idx,
                width_px: q_w,
                dark_invert: self.dark_invert,
            };

            if let Some(entry) = self.cache.get_mut(&key) {
                entry.last_used_frame = self.frame_counter;
            } else if !self.in_flight.contains(&key) {
                if let Some(tx) = &self.job_tx {
                    self.in_flight.insert(key);
                    let _ = tx.send(RenderJob {
                        key,
                        width_px: q_w,
                        height_px: q_h,
                    });
                }
            }

            // Only paint pages intersecting the viewport
            let page_top = tops[idx];
            let page_bot = page_top + draw_sz.y;
            if page_bot < vis_top - 40.0 || page_top > vis_bot + 40.0 {
                continue;
            }

            let screen_y = viewport_rect.top() + page_top - self.scroll_y;
            let screen_x =
                viewport_rect.left() + (viewport_rect.width() - draw_sz.x) * 0.5 - self.scroll_x;
            let page_rect = Rect::from_min_size(Pos2::new(screen_x, screen_y), draw_sz);

            // Subtle crisp page shadow
            painter.rect_filled(
                page_rect.translate(Vec2::new(0.0, 2.0)).expand(1.0),
                CornerRadius::same(4),
                Color32::from_black_alpha(if palette.dark { 58 } else { 18 }),
            );

            // Draw rendered page texture (or fallback scaled texture while re-rendering zoom)
            if let Some(entry) = self.cache.get(&key) {
                painter.image(
                    entry.texture.id(),
                    page_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else if let Some(fb) = self.fallback_by_page.get(&idx) {
                painter.image(
                    fb.id(),
                    page_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            } else {
                let placeholder_bg = if self.dark_invert {
                    Color32::from_rgb(0x1E, 0x1E, 0x1E)
                } else {
                    Color32::from_rgb(0xFA, 0xFA, 0xFA)
                };
                painter.rect_filled(page_rect, CornerRadius::same(3), placeholder_bg);
                painter.text(
                    page_rect.center(),
                    Align2::CENTER_CENTER,
                    format!("第 {} 页", idx + 1),
                    FontId::proportional(13.0),
                    palette.text_muted,
                );
            }

            // Crisp hairline border around page
            painter.rect_stroke(
                page_rect,
                CornerRadius::same(3),
                Stroke::new(1.0, palette.border),
                StrokeKind::Inside,
            );

            // Subtle arrival flash line when jumping to an internal link / bookmark
            if let Some((flash_page, flash_frac, ts)) = self.jump_flash {
                if flash_page == idx {
                    let elapsed = ts.elapsed().as_secs_f32();
                    let alpha = (1.0 - elapsed / 0.95).clamp(0.0, 1.0);
                    let fy = page_rect.top() + flash_frac * page_rect.height();
                    let band = Rect::from_min_size(
                        Pos2::new(page_rect.left() + 8.0, fy - 2.0),
                        Vec2::new((page_rect.width() - 16.0).max(20.0), 4.0),
                    );
                    painter.rect_filled(
                        band,
                        CornerRadius::same(2),
                        palette.link.gamma_multiply(alpha * 0.45),
                    );
                }
            }

            // Interactive PDF internal / URI link annotations on this page
            if let Some(links) = self.page_links.get(idx) {
                for link in links {
                    let lr = Rect::from_min_max(
                        Pos2::new(
                            page_rect.left() + link.norm_rect.min.x * page_rect.width(),
                            page_rect.top() + link.norm_rect.min.y * page_rect.height(),
                        ),
                        Pos2::new(
                            page_rect.left() + link.norm_rect.max.x * page_rect.width(),
                            page_rect.top() + link.norm_rect.max.y * page_rect.height(),
                        ),
                    );
                    let is_hovered = pointer_pos
                        .is_some_and(|p| viewport_rect.contains(p) && lr.expand(1.5).contains(p));
                    if is_hovered {
                        *(&mut hover_pointer) = true;
                        let hl_fill = if self.dark_invert {
                            Color32::from_rgba_unmultiplied(0x9A, 0xB8, 0xD8, 36)
                        } else {
                            Color32::from_rgba_unmultiplied(0x2B, 0x5B, 0x9E, 24)
                        };
                        let hl_stroke = if self.dark_invert {
                            Color32::from_rgba_unmultiplied(0x9A, 0xB8, 0xD8, 120)
                        } else {
                            Color32::from_rgba_unmultiplied(0x2B, 0x5B, 0x9E, 100)
                        };
                        painter.rect_filled(lr.expand(1.0), CornerRadius::same(3), hl_fill);
                        painter.rect_stroke(
                            lr.expand(1.0),
                            CornerRadius::same(3),
                            Stroke::new(1.0, hl_stroke),
                            StrokeKind::Outside,
                        );
                        let tip = match &link.target {
                            PdfLinkTarget::Internal(d) => format!("跳转至第 {} 页", d.page_idx + 1),
                            PdfLinkTarget::ExternalUri(u) => u.clone(),
                        };
                        hovered_link_tip = Some((Pos2::new(lr.left(), lr.top() - 6.0), tip));
                        if primary_clicked && clicked_link.is_none() {
                            clicked_link = Some(link.target.clone());
                        }
                    }
                }
            }
        }

        // Paint crisp subtle floating tooltip for hovered PDF link
        if let Some((anchor, tip)) = hovered_link_tip {
            let galley = ui.painter().layout_no_wrap(
                tip,
                FontId::proportional(11.0),
                palette.text_primary,
            );
            let pad = Vec2::new(8.0, 4.0);
            let sz = galley.size() + pad * 2.0;
            let mut pos = Pos2::new(anchor.x, anchor.y - sz.y);
            if pos.y < viewport_rect.top() + 4.0 {
                pos.y = anchor.y + 20.0;
            }
            pos.x = pos
                .x
                .clamp(viewport_rect.left() + 6.0, (viewport_rect.right() - sz.x - 6.0).max(viewport_rect.left() + 6.0));
            let tip_rect = Rect::from_min_size(pos, sz);
            painter.rect_filled(tip_rect, CornerRadius::same(5), palette.bg_elevated);
            painter.rect_stroke(
                tip_rect,
                CornerRadius::same(5),
                Stroke::new(1.0, palette.border_strong),
                StrokeKind::Inside,
            );
            painter.galley(pos + pad, galley, palette.text_primary);
        }

        // Execute clicked link action
        if let Some(target) = clicked_link {
            match target {
                PdfLinkTarget::Internal(dest) => {
                    self.jump_to_dest(dest, true);
                    ui.ctx().request_repaint();
                }
                PdfLinkTarget::ExternalUri(uri) => {
                    #[cfg(target_os = "macos")]
                    {
                        if uri.starts_with("http://")
                            || uri.starts_with("https://")
                            || uri.starts_with("mailto:")
                        {
                            let _ = std::process::Command::new("open").arg(&uri).spawn();
                        }
                    }
                }
            }
        }

        if hover_pointer {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_and_paint_scrollbar(
        &mut self,
        ui: &Ui,
        painter: &egui::Painter,
        viewport_rect: Rect,
        total_h: f32,
        max_scroll: f32,
        palette: &ThemePalette,
        hover_pointer: &mut bool,
    ) {
        if total_h <= viewport_rect.height() + 4.0 || max_scroll <= 0.5 {
            self.dragging_scrollbar = false;
            return;
        }
        let track_top = viewport_rect.top() + 8.0;
        let track_h = (viewport_rect.height() - 16.0).max(20.0);
        let ratio = (viewport_rect.height() / total_h).clamp(0.05, 1.0);
        let thumb_h = (track_h * ratio).max(32.0);
        let scroll_frac = (self.scroll_y / max_scroll).clamp(0.0, 1.0);
        let thumb_y = track_top + scroll_frac * (track_h - thumb_h);

        let hit_strip = Rect::from_min_max(
            Pos2::new(viewport_rect.right() - 16.0, viewport_rect.top()),
            Pos2::new(viewport_rect.right(), viewport_rect.bottom()),
        );
        let pointer_pos = ui.input(|i| i.pointer.latest_pos());
        let any_down = ui.input(|i| i.pointer.primary_down());
        let pressed = ui.input(|i| i.pointer.primary_pressed());
        let hovered = pointer_pos.is_some_and(|p| hit_strip.contains(p));

        if pressed && hovered {
            self.dragging_scrollbar = true;
        }
        if !any_down {
            self.dragging_scrollbar = false;
        }
        if self.dragging_scrollbar {
            if let Some(pos) = pointer_pos {
                let frac = ((pos.y - track_top - thumb_h * 0.5) / (track_h - thumb_h).max(1.0))
                    .clamp(0.0, 1.0);
                self.scroll_y = frac * max_scroll;
            }
            *hover_pointer = true;
        } else if hovered {
            *hover_pointer = true;
        }

        let active_bar = hovered || self.dragging_scrollbar;
        let bar_w = if active_bar { 7.0 } else { 4.5 };
        let thumb_rect = Rect::from_min_size(
            Pos2::new(viewport_rect.right() - bar_w - 4.0, thumb_y),
            Vec2::new(bar_w, thumb_h),
        );
        let color = if self.dragging_scrollbar {
            palette.accent.gamma_multiply(0.85)
        } else if hovered {
            palette.text_muted.gamma_multiply(0.85)
        } else {
            palette.border_strong.gamma_multiply(0.75)
        };
        painter.rect_filled(thumb_rect, CornerRadius::same(4), color);
    }
}

pub fn is_pdf_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("pdf"))
}

pub fn inspect_pdf_pages(path: &Path) -> Result<Vec<Vec2>, String> {
    let doc = cg_pdf::CgPdfDoc::open(path)?;
    Ok(doc.page_sizes())
}

pub fn render_pdf_page_rgba(
    path: &Path,
    page_0based: usize,
    width_px: u32,
    dark_invert: bool,
) -> Result<(u32, u32, Vec<u8>, usize, Vec2), String> {
    let doc = cg_pdf::CgPdfDoc::open(path)?;
    let sizes = doc.page_sizes();
    if sizes.is_empty() {
        return Err("PDF 不包含任何页面".to_string());
    }
    let idx = page_0based.min(sizes.len() - 1);
    let pt_size = sizes[idx];
    let w = width_px.clamp(64, 2400);
    let aspect = (pt_size.y / pt_size.x.max(1.0)).clamp(0.25, 4.0);
    let h = ((w as f32 * aspect).round() as u32).clamp(64, 3200);
    let rgba = doc.render_page(idx, w, h, dark_invert)?;
    Ok((w, h, rgba, sizes.len(), pt_size))
}

#[cfg(target_os = "macos")]
pub fn draw_pdf_page_into_cg(
    path: &Path,
    page_0based: usize,
    cg_ctx: *mut std::ffi::c_void,
    dst_x: f64,
    dst_y: f64,
    dst_w: f64,
    dst_h: f64,
) -> Result<Vec2, String> {
    cg_pdf::draw_page_into_context(path, page_0based, cg_ctx, dst_x, dst_y, dst_w, dst_h)
}

#[cfg(target_os = "macos")]
mod cg_pdf {
    use std::collections::{HashMap, HashSet};
    use std::ffi::{c_char, c_void, CStr};
    use std::os::unix::ffi::OsStrExt;
    use std::path::Path;

    use egui::{Pos2, Rect, Vec2};

    use super::{PdfDest, PdfLink, PdfLinkTarget, PdfOutlineItem};

    type CFAllocatorRef = *const c_void;
    type CFURLRef = *const c_void;
    type CFStringRef = *const c_void;
    type CGPDFDocumentRef = *mut c_void;
    type CGPDFPageRef = *mut c_void;
    type CGPDFDictionaryRef = *mut c_void;
    type CGPDFArrayRef = *mut c_void;
    type CGPDFObjectRef = *mut c_void;
    type CGPDFStringRef = *mut c_void;
    type CGColorSpaceRef = *mut c_void;
    type CGContextRef = *mut c_void;
    type CGFloat = f64;
    type CGPDFDictionaryApplierFn =
        unsafe extern "C" fn(key: *const c_char, value: CGPDFObjectRef, info: *mut c_void);

    const K_CG_PDF_MEDIA_BOX: i32 = 0;
    const K_CG_PDF_CROP_BOX: i32 = 1;
    const K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST: u32 = 1;
    const K_CG_BITMAP_BYTE_ORDER_32_BIG: u32 = 4 << 12;
    const K_CG_INTERPOLATION_HIGH: i32 = 3;
    const K_CF_STRING_ENCODING_UTF8: u32 = 0x0800_0100;

    const K_CGPDF_OBJECT_TYPE_NAME: i32 = 5;
    const K_CGPDF_OBJECT_TYPE_STRING: i32 = 6;
    const K_CGPDF_OBJECT_TYPE_ARRAY: i32 = 7;
    const K_CGPDF_OBJECT_TYPE_DICTIONARY: i32 = 8;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: CGFloat,
        y: CGFloat,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: CGFloat,
        height: CGFloat,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            allocator: CFAllocatorRef,
            buffer: *const u8,
            buf_len: isize,
            is_directory: u8,
        ) -> CFURLRef;
        fn CFStringGetLength(s: CFStringRef) -> isize;
        fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
        fn CFStringGetCString(
            s: CFStringRef,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> u8;
        fn CFRelease(cf: *const c_void);
    }

    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGPDFDocumentCreateWithURL(url: CFURLRef) -> CGPDFDocumentRef;
        fn CGPDFDocumentRelease(doc: CGPDFDocumentRef);
        fn CGPDFDocumentGetNumberOfPages(doc: CGPDFDocumentRef) -> usize;
        fn CGPDFDocumentGetPage(doc: CGPDFDocumentRef, page_number: usize) -> CGPDFPageRef;
        fn CGPDFDocumentGetCatalog(doc: CGPDFDocumentRef) -> CGPDFDictionaryRef;
        fn CGPDFPageGetDictionary(page: CGPDFPageRef) -> CGPDFDictionaryRef;
        fn CGPDFPageGetBoxRect(page: CGPDFPageRef, box_type: i32) -> CGRect;
        fn CGPDFPageGetRotationAngle(page: CGPDFPageRef) -> i32;

        fn CGPDFDictionaryGetObject(
            dict: CGPDFDictionaryRef,
            key: *const c_char,
            value: *mut CGPDFObjectRef,
        ) -> bool;
        fn CGPDFDictionaryGetName(
            dict: CGPDFDictionaryRef,
            key: *const c_char,
            value: *mut *const c_char,
        ) -> bool;
        fn CGPDFDictionaryGetString(
            dict: CGPDFDictionaryRef,
            key: *const c_char,
            value: *mut CGPDFStringRef,
        ) -> bool;
        fn CGPDFDictionaryGetArray(
            dict: CGPDFDictionaryRef,
            key: *const c_char,
            value: *mut CGPDFArrayRef,
        ) -> bool;
        fn CGPDFDictionaryGetDictionary(
            dict: CGPDFDictionaryRef,
            key: *const c_char,
            value: *mut CGPDFDictionaryRef,
        ) -> bool;
        fn CGPDFDictionaryApplyFunction(
            dict: CGPDFDictionaryRef,
            function: CGPDFDictionaryApplierFn,
            info: *mut c_void,
        );

        fn CGPDFArrayGetCount(array: CGPDFArrayRef) -> usize;
        fn CGPDFArrayGetObject(
            array: CGPDFArrayRef,
            index: usize,
            value: *mut CGPDFObjectRef,
        ) -> bool;
        fn CGPDFArrayGetInteger(
            array: CGPDFArrayRef,
            index: usize,
            value: *mut isize,
        ) -> bool;
        fn CGPDFArrayGetNumber(
            array: CGPDFArrayRef,
            index: usize,
            value: *mut CGFloat,
        ) -> bool;
        fn CGPDFArrayGetName(
            array: CGPDFArrayRef,
            index: usize,
            value: *mut *const c_char,
        ) -> bool;
        fn CGPDFArrayGetString(
            array: CGPDFArrayRef,
            index: usize,
            value: *mut CGPDFStringRef,
        ) -> bool;
        fn CGPDFArrayGetDictionary(
            array: CGPDFArrayRef,
            index: usize,
            value: *mut CGPDFDictionaryRef,
        ) -> bool;

        fn CGPDFObjectGetType(object: CGPDFObjectRef) -> i32;
        fn CGPDFObjectGetValue(
            object: CGPDFObjectRef,
            obj_type: i32,
            value: *mut c_void,
        ) -> bool;

        fn CGPDFStringGetLength(string: CGPDFStringRef) -> usize;
        fn CGPDFStringGetBytePtr(string: CGPDFStringRef) -> *const u8;
        fn CGPDFStringCopyTextString(string: CGPDFStringRef) -> CFStringRef;

        fn CGColorSpaceCreateDeviceRGB() -> CGColorSpaceRef;
        fn CGColorSpaceRelease(space: CGColorSpaceRef);
        fn CGBitmapContextCreate(
            data: *mut c_void,
            width: usize,
            height: usize,
            bits_per_component: usize,
            bytes_per_row: usize,
            space: CGColorSpaceRef,
            bitmap_info: u32,
        ) -> CGContextRef;
        fn CGContextRelease(ctx: CGContextRef);
        fn CGContextSetRGBFillColor(
            ctx: CGContextRef,
            r: CGFloat,
            g: CGFloat,
            b: CGFloat,
            a: CGFloat,
        );
        fn CGContextFillRect(ctx: CGContextRef, rect: CGRect);
        fn CGContextSetInterpolationQuality(ctx: CGContextRef, quality: i32);
        fn CGContextSetShouldAntialias(ctx: CGContextRef, should_antialias: bool);
        fn CGContextSetShouldSmoothFonts(ctx: CGContextRef, should_smooth: bool);
        fn CGContextTranslateCTM(ctx: CGContextRef, tx: CGFloat, ty: CGFloat);
        fn CGContextScaleCTM(ctx: CGContextRef, sx: CGFloat, sy: CGFloat);
        fn CGContextRotateCTM(ctx: CGContextRef, angle: CGFloat);
        fn CGContextClipToRect(ctx: CGContextRef, rect: CGRect);
        fn CGContextDrawPDFPage(ctx: CGContextRef, page: CGPDFPageRef);
    }

    #[derive(Clone, Copy)]
    struct PageGeom {
        box_rect: CGRect,
        rot: i32,
    }

    unsafe fn pdf_string_to_rust(s: CGPDFStringRef) -> Option<String> {
        if s.is_null() {
            return None;
        }
        unsafe {
            let cf = CGPDFStringCopyTextString(s);
            if !cf.is_null() {
                let len = CFStringGetLength(cf);
                let max_bytes = CFStringGetMaximumSizeForEncoding(len, K_CF_STRING_ENCODING_UTF8) + 1;
                if max_bytes > 0 {
                    let mut buf = vec![0u8; max_bytes as usize];
                    let ok = CFStringGetCString(
                        cf,
                        buf.as_mut_ptr() as *mut c_char,
                        max_bytes,
                        K_CF_STRING_ENCODING_UTF8,
                    );
                    CFRelease(cf);
                    if ok != 0 {
                        let cstr = CStr::from_ptr(buf.as_ptr() as *const c_char);
                        return Some(cstr.to_string_lossy().into_owned());
                    }
                } else {
                    CFRelease(cf);
                }
            }
            // Raw byte fallback (UTF-8 / Latin-1)
            let len = CGPDFStringGetLength(s);
            let ptr = CGPDFStringGetBytePtr(s);
            if ptr.is_null() || len == 0 {
                return Some(String::new());
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            Some(String::from_utf8_lossy(slice).into_owned())
        }
    }

    unsafe fn pdf_string_raw_key(s: CGPDFStringRef) -> Option<String> {
        if s.is_null() {
            return None;
        }
        unsafe {
            let len = CGPDFStringGetLength(s);
            let ptr = CGPDFStringGetBytePtr(s);
            if ptr.is_null() {
                return None;
            }
            let slice = std::slice::from_raw_parts(ptr, len);
            Some(String::from_utf8_lossy(slice).into_owned())
        }
    }

    unsafe fn dict_get_name_str(dict: CGPDFDictionaryRef, key: &[u8]) -> Option<String> {
        unsafe {
            let mut ptr: *const c_char = std::ptr::null();
            if CGPDFDictionaryGetName(dict, key.as_ptr() as *const c_char, &mut ptr)
                && !ptr.is_null()
            {
                Some(CStr::from_ptr(ptr).to_string_lossy().into_owned())
            } else {
                None
            }
        }
    }

    fn pdf_y_to_y_frac(geom: PageGeom, pdf_top: f64) -> f32 {
        let bh = geom.box_rect.size.height.abs().max(1.0);
        let box_bot = geom.box_rect.origin.y;
        let box_top = geom.box_rect.origin.y + geom.box_rect.size.height;
        let frac = match geom.rot {
            180 => (pdf_top - box_bot) / bh,
            90 | 270 => 0.0,
            _ => (box_top - pdf_top) / bh,
        };
        (frac as f32).clamp(0.0, 0.98)
    }

    fn pdf_rect_to_norm_rect(geom: PageGeom, x1: f64, y1: f64, x2: f64, y2: f64) -> Option<Rect> {
        let bx = geom.box_rect.origin.x;
        let by = geom.box_rect.origin.y;
        let bw = geom.box_rect.size.width.abs().max(1.0);
        let bh = geom.box_rect.size.height.abs().max(1.0);

        let min_x = x1.min(x2);
        let max_x = x1.max(x2);
        let min_y = y1.min(y2);
        let max_y = y1.max(y2);
        if max_x - min_x < 0.5 || max_y - min_y < 0.5 {
            return None;
        }

        // Convert the 4 corners of the PDF rect into normalized [0,1]x[0,1] displayed page coords
        let corners = [(min_x, min_y), (max_x, min_y), (max_x, max_y), (min_x, max_y)];
        let mut u_min = 1.0_f32;
        let mut u_max = 0.0_f32;
        let mut v_min = 1.0_f32;
        let mut v_max = 0.0_f32;
        for (px, py) in corners {
            let nx = ((px - bx) / bw) as f32;
            let ny_up = ((py - by) / bh) as f32; // 0 = bottom, 1 = top in unrotated PDF
            let (u, v) = match geom.rot {
                90 => (1.0 - ny_up, nx),
                180 => (1.0 - nx, ny_up),
                270 => (ny_up, 1.0 - nx),
                _ => (nx, 1.0 - ny_up),
            };
            u_min = u_min.min(u);
            u_max = u_max.max(u);
            v_min = v_min.min(v);
            v_max = v_max.max(v);
        }

        let u0 = u_min.clamp(0.0, 1.0);
        let u1 = u_max.clamp(0.0, 1.0);
        let v0 = v_min.clamp(0.0, 1.0);
        let v1 = v_max.clamp(0.0, 1.0);
        if u1 - u0 <= 0.0005 || v1 - v0 <= 0.0005 {
            return None;
        }
        Some(Rect::from_min_max(Pos2::new(u0, v0), Pos2::new(u1, v1)))
    }

    unsafe fn parse_dest_array(
        arr: CGPDFArrayRef,
        page_ptr_map: &HashMap<usize, usize>,
        page_geoms: &[PageGeom],
    ) -> Option<PdfDest> {
        if arr.is_null() {
            return None;
        }
        unsafe {
            let count = CGPDFArrayGetCount(arr);
            if count == 0 {
                return None;
            }
            let mut page_dict: CGPDFDictionaryRef = std::ptr::null_mut();
            let page_idx = if CGPDFArrayGetDictionary(arr, 0, &mut page_dict)
                && !page_dict.is_null()
            {
                *page_ptr_map.get(&(page_dict as usize))?
            } else {
                let mut page_num: isize = -1;
                if CGPDFArrayGetInteger(arr, 0, &mut page_num)
                    && page_num >= 0
                    && (page_num as usize) < page_geoms.len()
                {
                    page_num as usize
                } else {
                    return None;
                }
            };

            let mut y_frac = 0.0_f32;
            if count >= 2 {
                let mut fit_ptr: *const c_char = std::ptr::null();
                if CGPDFArrayGetName(arr, 1, &mut fit_ptr) && !fit_ptr.is_null() {
                    let fit = CStr::from_ptr(fit_ptr).to_string_lossy();
                    let top_idx = match fit.as_ref() {
                        "XYZ" => Some(3),
                        "FitH" | "FitBH" => Some(2),
                        "FitR" => Some(5),
                        _ => None,
                    };
                    if let Some(ti) = top_idx {
                        if ti < count {
                            let mut top_val: CGFloat = 0.0;
                            if CGPDFArrayGetNumber(arr, ti, &mut top_val) && top_val.is_finite() {
                                y_frac = pdf_y_to_y_frac(page_geoms[page_idx], top_val);
                            }
                        }
                    }
                }
            }

            Some(PdfDest { page_idx, y_frac })
        }
    }

    unsafe fn resolve_dest_obj(
        obj: CGPDFObjectRef,
        page_ptr_map: &HashMap<usize, usize>,
        page_geoms: &[PageGeom],
        named_dests: &HashMap<String, PdfDest>,
    ) -> Option<PdfDest> {
        if obj.is_null() {
            return None;
        }
        unsafe {
            match CGPDFObjectGetType(obj) {
                K_CGPDF_OBJECT_TYPE_ARRAY => {
                    let mut arr: CGPDFArrayRef = std::ptr::null_mut();
                    if CGPDFObjectGetValue(
                        obj,
                        K_CGPDF_OBJECT_TYPE_ARRAY,
                        &mut arr as *mut _ as *mut c_void,
                    ) {
                        parse_dest_array(arr, page_ptr_map, page_geoms)
                    } else {
                        None
                    }
                }
                K_CGPDF_OBJECT_TYPE_DICTIONARY => {
                    let mut d: CGPDFDictionaryRef = std::ptr::null_mut();
                    if CGPDFObjectGetValue(
                        obj,
                        K_CGPDF_OBJECT_TYPE_DICTIONARY,
                        &mut d as *mut _ as *mut c_void,
                    ) && !d.is_null()
                    {
                        let mut arr: CGPDFArrayRef = std::ptr::null_mut();
                        if CGPDFDictionaryGetArray(d, b"D\0".as_ptr() as *const c_char, &mut arr) {
                            return parse_dest_array(arr, page_ptr_map, page_geoms);
                        }
                    }
                    None
                }
                K_CGPDF_OBJECT_TYPE_STRING => {
                    let mut s: CGPDFStringRef = std::ptr::null_mut();
                    if CGPDFObjectGetValue(
                        obj,
                        K_CGPDF_OBJECT_TYPE_STRING,
                        &mut s as *mut _ as *mut c_void,
                    ) {
                        if let Some(k) = pdf_string_raw_key(s) {
                            if let Some(&dest) = named_dests.get(&k) {
                                return Some(dest);
                            }
                        }
                        if let Some(k) = pdf_string_to_rust(s) {
                            if let Some(&dest) = named_dests.get(&k) {
                                return Some(dest);
                            }
                        }
                    }
                    None
                }
                K_CGPDF_OBJECT_TYPE_NAME => {
                    let mut ptr: *const c_char = std::ptr::null();
                    if CGPDFObjectGetValue(
                        obj,
                        K_CGPDF_OBJECT_TYPE_NAME,
                        &mut ptr as *mut _ as *mut c_void,
                    ) && !ptr.is_null()
                    {
                        let name = CStr::from_ptr(ptr).to_string_lossy();
                        named_dests.get(name.as_ref()).copied()
                    } else {
                        None
                    }
                }
                _ => None,
            }
        }
    }

    struct LegacyDestsCollector<'a> {
        page_ptr_map: &'a HashMap<usize, usize>,
        page_geoms: &'a [PageGeom],
        named_dests: &'a mut HashMap<String, PdfDest>,
    }

    unsafe extern "C" fn collect_legacy_dest_entry(
        key: *const c_char,
        value: CGPDFObjectRef,
        info: *mut c_void,
    ) {
        if key.is_null() || value.is_null() || info.is_null() {
            return;
        }
        unsafe {
            let state = &mut *(info as *mut LegacyDestsCollector<'_>);
            let name = CStr::from_ptr(key).to_string_lossy().into_owned();
            let empty = HashMap::new();
            if let Some(dest) =
                resolve_dest_obj(value, state.page_ptr_map, state.page_geoms, &empty)
            {
                state.named_dests.insert(name, dest);
            }
        }
    }

    unsafe fn walk_name_tree(
        node: CGPDFDictionaryRef,
        page_ptr_map: &HashMap<usize, usize>,
        page_geoms: &[PageGeom],
        named_dests: &mut HashMap<String, PdfDest>,
        visited: &mut HashSet<usize>,
        depth: usize,
    ) {
        if node.is_null() || depth > 24 || !visited.insert(node as usize) {
            return;
        }
        unsafe {
            let empty = HashMap::new();
            let mut names_arr: CGPDFArrayRef = std::ptr::null_mut();
            if CGPDFDictionaryGetArray(node, b"Names\0".as_ptr() as *const c_char, &mut names_arr)
                && !names_arr.is_null()
            {
                let n = CGPDFArrayGetCount(names_arr);
                let mut i = 0;
                while i + 1 < n {
                    let mut name_s: CGPDFStringRef = std::ptr::null_mut();
                    let mut val_obj: CGPDFObjectRef = std::ptr::null_mut();
                    if CGPDFArrayGetString(names_arr, i, &mut name_s)
                        && CGPDFArrayGetObject(names_arr, i + 1, &mut val_obj)
                    {
                        if let Some(dest) =
                            resolve_dest_obj(val_obj, page_ptr_map, page_geoms, &empty)
                        {
                            if let Some(raw_k) = pdf_string_raw_key(name_s) {
                                named_dests.insert(raw_k, dest);
                            }
                            if let Some(txt_k) = pdf_string_to_rust(name_s) {
                                named_dests.entry(txt_k).or_insert(dest);
                            }
                        }
                    }
                    i += 2;
                }
            }

            let mut kids_arr: CGPDFArrayRef = std::ptr::null_mut();
            if CGPDFDictionaryGetArray(node, b"Kids\0".as_ptr() as *const c_char, &mut kids_arr)
                && !kids_arr.is_null()
            {
                let kcount = CGPDFArrayGetCount(kids_arr);
                for i in 0..kcount {
                    let mut kid: CGPDFDictionaryRef = std::ptr::null_mut();
                    if CGPDFArrayGetDictionary(kids_arr, i, &mut kid) && !kid.is_null() {
                        walk_name_tree(
                            kid,
                            page_ptr_map,
                            page_geoms,
                            named_dests,
                            visited,
                            depth + 1,
                        );
                    }
                }
            }
        }
    }

    unsafe fn resolve_action_or_dest(
        dict: CGPDFDictionaryRef,
        page_ptr_map: &HashMap<usize, usize>,
        page_geoms: &[PageGeom],
        named_dests: &HashMap<String, PdfDest>,
    ) -> Option<PdfLinkTarget> {
        if dict.is_null() {
            return None;
        }
        unsafe {
            // 1. Direct `/Dest` entry
            let mut dest_obj: CGPDFObjectRef = std::ptr::null_mut();
            if CGPDFDictionaryGetObject(dict, b"Dest\0".as_ptr() as *const c_char, &mut dest_obj)
                && !dest_obj.is_null()
            {
                if let Some(dest) =
                    resolve_dest_obj(dest_obj, page_ptr_map, page_geoms, named_dests)
                {
                    return Some(PdfLinkTarget::Internal(dest));
                }
            }

            // 2. `/A` action dictionary (`/S /GoTo` or `/S /URI`)
            let mut action: CGPDFDictionaryRef = std::ptr::null_mut();
            if CGPDFDictionaryGetDictionary(dict, b"A\0".as_ptr() as *const c_char, &mut action)
                && !action.is_null()
            {
                let subtype = dict_get_name_str(action, b"S\0")?;
                match subtype.as_str() {
                    "GoTo" => {
                        let mut d_obj: CGPDFObjectRef = std::ptr::null_mut();
                        if CGPDFDictionaryGetObject(
                            action,
                            b"D\0".as_ptr() as *const c_char,
                            &mut d_obj,
                        ) {
                            if let Some(dest) =
                                resolve_dest_obj(d_obj, page_ptr_map, page_geoms, named_dests)
                            {
                                return Some(PdfLinkTarget::Internal(dest));
                            }
                        }
                    }
                    "URI" => {
                        let mut uri_s: CGPDFStringRef = std::ptr::null_mut();
                        if CGPDFDictionaryGetString(
                            action,
                            b"URI\0".as_ptr() as *const c_char,
                            &mut uri_s,
                        ) {
                            if let Some(uri) = pdf_string_to_rust(uri_s) {
                                if !uri.is_empty() {
                                    return Some(PdfLinkTarget::ExternalUri(uri));
                                }
                            }
                        }
                    }
                    _ => {}
                }
            }

            None
        }
    }

    unsafe fn walk_outline_siblings(
        mut item: CGPDFDictionaryRef,
        level: u8,
        page_ptr_map: &HashMap<usize, usize>,
        page_geoms: &[PageGeom],
        named_dests: &HashMap<String, PdfDest>,
        visited: &mut HashSet<usize>,
        out: &mut Vec<PdfOutlineItem>,
    ) {
        if level > 10 {
            return;
        }
        unsafe {
            while !item.is_null() && visited.insert(item as usize) && out.len() < 4000 {
                let mut title_s: CGPDFStringRef = std::ptr::null_mut();
                let title = if CGPDFDictionaryGetString(
                    item,
                    b"Title\0".as_ptr() as *const c_char,
                    &mut title_s,
                ) {
                    pdf_string_to_rust(title_s)
                        .unwrap_or_default()
                        .replace(['\r', '\n'], " ")
                        .trim()
                        .to_string()
                } else {
                    String::new()
                };

                let dest = match resolve_action_or_dest(item, page_ptr_map, page_geoms, named_dests)
                {
                    Some(PdfLinkTarget::Internal(d)) => Some(d),
                    _ => None,
                };

                if !title.is_empty() {
                    out.push(PdfOutlineItem { title, level, dest });
                }

                let mut first_child: CGPDFDictionaryRef = std::ptr::null_mut();
                if CGPDFDictionaryGetDictionary(
                    item,
                    b"First\0".as_ptr() as *const c_char,
                    &mut first_child,
                ) && !first_child.is_null()
                {
                    walk_outline_siblings(
                        first_child,
                        level.saturating_add(1),
                        page_ptr_map,
                        page_geoms,
                        named_dests,
                        visited,
                        out,
                    );
                }

                let mut next_sib: CGPDFDictionaryRef = std::ptr::null_mut();
                if CGPDFDictionaryGetDictionary(
                    item,
                    b"Next\0".as_ptr() as *const c_char,
                    &mut next_sib,
                ) {
                    item = next_sib;
                } else {
                    break;
                }
            }
        }
    }

    pub struct CgPdfDoc {
        raw: CGPDFDocumentRef,
    }

    impl Drop for CgPdfDoc {
        fn drop(&mut self) {
            if !self.raw.is_null() {
                unsafe {
                    CGPDFDocumentRelease(self.raw);
                }
            }
        }
    }

    impl CgPdfDoc {
        pub fn open(path: &Path) -> Result<Self, String> {
            let bytes = path.as_os_str().as_bytes();
            if bytes.is_empty() {
                return Err("无效的 PDF 路径".to_string());
            }
            unsafe {
                let url = CFURLCreateFromFileSystemRepresentation(
                    std::ptr::null(),
                    bytes.as_ptr(),
                    bytes.len() as isize,
                    0,
                );
                if url.is_null() {
                    return Err("无法创建文件 URL".to_string());
                }
                let doc = CGPDFDocumentCreateWithURL(url);
                CFRelease(url);
                if doc.is_null() {
                    return Err("无法解析 PDF 文件（文件可能已损坏或受密码保护）".to_string());
                }
                Ok(Self { raw: doc })
            }
        }

        pub fn page_sizes(&self) -> Vec<Vec2> {
            unsafe {
                let count = CGPDFDocumentGetNumberOfPages(self.raw);
                let mut sizes = Vec::with_capacity(count);
                for p in 1..=count {
                    let page = CGPDFDocumentGetPage(self.raw, p);
                    if page.is_null() {
                        sizes.push(Vec2::new(612.0, 792.0));
                        continue;
                    }
                    let mut rect = CGPDFPageGetBoxRect(page, K_CG_PDF_CROP_BOX);
                    if rect.size.width <= 1.0 || rect.size.height <= 1.0 {
                        rect = CGPDFPageGetBoxRect(page, K_CG_PDF_MEDIA_BOX);
                    }
                    let mut w = rect.size.width.abs() as f32;
                    let mut h = rect.size.height.abs() as f32;
                    if w <= 1.0 || h <= 1.0 {
                        w = 612.0;
                        h = 792.0;
                    }
                    let rot = CGPDFPageGetRotationAngle(page).rem_euclid(360);
                    if rot == 90 || rot == 270 {
                        std::mem::swap(&mut w, &mut h);
                    }
                    sizes.push(Vec2::new(w, h));
                }
                sizes
            }
        }

        pub fn render_page(
            &self,
            page_idx: usize,
            width_px: u32,
            height_px: u32,
            dark_invert: bool,
        ) -> Result<Vec<u8>, String> {
            let w = width_px as usize;
            let h = height_px as usize;
            if w == 0 || h == 0 {
                return Err("无效的渲染尺寸".to_string());
            }
            let mut rgba = vec![255u8; w * h * 4];
            unsafe {
                let page = CGPDFDocumentGetPage(self.raw, page_idx + 1);
                if page.is_null() {
                    return Err("页码越界".to_string());
                }
                let space = CGColorSpaceCreateDeviceRGB();
                if space.is_null() {
                    return Err("无法创建色彩空间".to_string());
                }
                let bitmap_info =
                    K_CG_IMAGE_ALPHA_PREMULTIPLIED_LAST | K_CG_BITMAP_BYTE_ORDER_32_BIG;
                let ctx = CGBitmapContextCreate(
                    rgba.as_mut_ptr() as *mut c_void,
                    w,
                    h,
                    8,
                    w * 4,
                    space,
                    bitmap_info,
                );
                if ctx.is_null() {
                    CGColorSpaceRelease(space);
                    return Err("无法创建位图上下文".to_string());
                }

                let target_rect = CGRect {
                    origin: CGPoint { x: 0.0, y: 0.0 },
                    size: CGSize {
                        width: w as CGFloat,
                        height: h as CGFloat,
                    },
                };
                CGContextSetRGBFillColor(ctx, 1.0, 1.0, 1.0, 1.0);
                CGContextFillRect(ctx, target_rect);
                CGContextSetInterpolationQuality(ctx, K_CG_INTERPOLATION_HIGH);
                CGContextSetShouldAntialias(ctx, true);
                CGContextSetShouldSmoothFonts(ctx, true);

                let crop = CGPDFPageGetBoxRect(page, K_CG_PDF_CROP_BOX);
                let box_rect = if crop.size.width.abs() > 1.0 && crop.size.height.abs() > 1.0 {
                    crop
                } else {
                    CGPDFPageGetBoxRect(page, K_CG_PDF_MEDIA_BOX)
                };
                let rot = CGPDFPageGetRotationAngle(page).rem_euclid(360);
                let bw = box_rect.size.width.abs().max(1.0);
                let bh = box_rect.size.height.abs().max(1.0);
                let (nat_w, nat_h) = if rot == 90 || rot == 270 {
                    (bh, bw)
                } else {
                    (bw, bh)
                };
                // NOTE: Do NOT use CGPDFPageGetDrawingTransform here because Apple's
                // implementation clamps scale <= 1.0 (never scales up for Retina or zoom!).
                let scale = (w as CGFloat / nat_w).min(h as CGFloat / nat_h);
                CGContextTranslateCTM(ctx, w as CGFloat * 0.5, h as CGFloat * 0.5);
                CGContextScaleCTM(ctx, scale, scale);
                if rot != 0 {
                    CGContextRotateCTM(ctx, -(rot as CGFloat).to_radians());
                }
                CGContextTranslateCTM(
                    ctx,
                    -(box_rect.origin.x + box_rect.size.width * 0.5),
                    -(box_rect.origin.y + box_rect.size.height * 0.5),
                );
                CGContextClipToRect(ctx, box_rect);
                CGContextDrawPDFPage(ctx, page);

                CGContextRelease(ctx);
                CGColorSpaceRelease(space);
            }

            if dark_invert {
                // Soft matte dark paper inversion (#FFFFFF -> #1B1B1B, #000000 -> #E4E4E4)
                const LOW: u32 = 0x1B;
                const SPAN: u32 = 0xE4 - LOW;
                for px in rgba.chunks_exact_mut(4) {
                    px[0] = (LOW + (255 - px[0] as u32) * SPAN / 255) as u8;
                    px[1] = (LOW + (255 - px[1] as u32) * SPAN / 255) as u8;
                    px[2] = (LOW + (255 - px[2] as u32) * SPAN / 255) as u8;
                    px[3] = 255;
                }
            }

            Ok(rgba)
        }

        pub fn extract_links_and_outlines(&self) -> (Vec<Vec<PdfLink>>, Vec<PdfOutlineItem>) {
            unsafe {
                let count = CGPDFDocumentGetNumberOfPages(self.raw);
                let mut page_ptr_map = HashMap::with_capacity(count);
                let mut page_geoms = Vec::with_capacity(count);
                let mut page_dicts = Vec::with_capacity(count);

                for p in 0..count {
                    let page = CGPDFDocumentGetPage(self.raw, p + 1);
                    if page.is_null() {
                        page_geoms.push(PageGeom {
                            box_rect: CGRect {
                                origin: CGPoint { x: 0.0, y: 0.0 },
                                size: CGSize {
                                    width: 612.0,
                                    height: 792.0,
                                },
                            },
                            rot: 0,
                        });
                        page_dicts.push(std::ptr::null_mut());
                        continue;
                    }
                    let dict = CGPDFPageGetDictionary(page);
                    if !dict.is_null() {
                        page_ptr_map.insert(dict as usize, p);
                    }
                    let crop = CGPDFPageGetBoxRect(page, K_CG_PDF_CROP_BOX);
                    let box_rect = if crop.size.width.abs() > 1.0 && crop.size.height.abs() > 1.0 {
                        crop
                    } else {
                        CGPDFPageGetBoxRect(page, K_CG_PDF_MEDIA_BOX)
                    };
                    let rot = CGPDFPageGetRotationAngle(page).rem_euclid(360);
                    page_geoms.push(PageGeom { box_rect, rot });
                    page_dicts.push(dict);
                }

                let mut named_dests: HashMap<String, PdfDest> = HashMap::new();
                let catalog = CGPDFDocumentGetCatalog(self.raw);
                if !catalog.is_null() {
                    // Legacy PDF 1.1 `/Dests` dictionary
                    let mut legacy_dests: CGPDFDictionaryRef = std::ptr::null_mut();
                    if CGPDFDictionaryGetDictionary(
                        catalog,
                        b"Dests\0".as_ptr() as *const c_char,
                        &mut legacy_dests,
                    ) && !legacy_dests.is_null()
                    {
                        let mut collector = LegacyDestsCollector {
                            page_ptr_map: &page_ptr_map,
                            page_geoms: &page_geoms,
                            named_dests: &mut named_dests,
                        };
                        CGPDFDictionaryApplyFunction(
                            legacy_dests,
                            collect_legacy_dest_entry,
                            &mut collector as *mut _ as *mut c_void,
                        );
                    }

                    // Standard PDF 1.2+ `/Names -> /Dests` name tree (used by LaTeX hyperref)
                    let mut names_dict: CGPDFDictionaryRef = std::ptr::null_mut();
                    if CGPDFDictionaryGetDictionary(
                        catalog,
                        b"Names\0".as_ptr() as *const c_char,
                        &mut names_dict,
                    ) && !names_dict.is_null()
                    {
                        let mut dests_tree: CGPDFDictionaryRef = std::ptr::null_mut();
                        if CGPDFDictionaryGetDictionary(
                            names_dict,
                            b"Dests\0".as_ptr() as *const c_char,
                            &mut dests_tree,
                        ) && !dests_tree.is_null()
                        {
                            let mut visited = HashSet::new();
                            walk_name_tree(
                                dests_tree,
                                &page_ptr_map,
                                &page_geoms,
                                &mut named_dests,
                                &mut visited,
                                0,
                            );
                        }
                    }
                }

                // Extract `/Annots` link annotations for every page
                let mut page_links: Vec<Vec<PdfLink>> = Vec::with_capacity(count);
                for p in 0..count {
                    let mut links = Vec::new();
                    let pdict = page_dicts[p];
                    if !pdict.is_null() {
                        let mut annots: CGPDFArrayRef = std::ptr::null_mut();
                        if CGPDFDictionaryGetArray(
                            pdict,
                            b"Annots\0".as_ptr() as *const c_char,
                            &mut annots,
                        ) && !annots.is_null()
                        {
                            let acount = CGPDFArrayGetCount(annots);
                            for ai in 0..acount {
                                let mut annot: CGPDFDictionaryRef = std::ptr::null_mut();
                                if !CGPDFArrayGetDictionary(annots, ai, &mut annot)
                                    || annot.is_null()
                                {
                                    continue;
                                }
                                let is_link = dict_get_name_str(annot, b"Subtype\0")
                                    .is_some_and(|s| s == "Link");
                                if !is_link {
                                    continue;
                                }
                                let mut rect_arr: CGPDFArrayRef = std::ptr::null_mut();
                                if !CGPDFDictionaryGetArray(
                                    annot,
                                    b"Rect\0".as_ptr() as *const c_char,
                                    &mut rect_arr,
                                ) || rect_arr.is_null()
                                    || CGPDFArrayGetCount(rect_arr) < 4
                                {
                                    continue;
                                }
                                let (mut x1, mut y1, mut x2, mut y2) = (0.0, 0.0, 0.0, 0.0);
                                if !(CGPDFArrayGetNumber(rect_arr, 0, &mut x1)
                                    && CGPDFArrayGetNumber(rect_arr, 1, &mut y1)
                                    && CGPDFArrayGetNumber(rect_arr, 2, &mut x2)
                                    && CGPDFArrayGetNumber(rect_arr, 3, &mut y2))
                                {
                                    continue;
                                }
                                let Some(norm_rect) =
                                    pdf_rect_to_norm_rect(page_geoms[p], x1, y1, x2, y2)
                                else {
                                    continue;
                                };
                                if let Some(target) = resolve_action_or_dest(
                                    annot,
                                    &page_ptr_map,
                                    &page_geoms,
                                    &named_dests,
                                ) {
                                    links.push(PdfLink { norm_rect, target });
                                }
                            }
                        }
                    }
                    page_links.push(links);
                }

                // Extract embedded PDF `/Outlines` bookmark tree
                let mut outlines = Vec::new();
                if !catalog.is_null() {
                    let mut outlines_root: CGPDFDictionaryRef = std::ptr::null_mut();
                    if CGPDFDictionaryGetDictionary(
                        catalog,
                        b"Outlines\0".as_ptr() as *const c_char,
                        &mut outlines_root,
                    ) && !outlines_root.is_null()
                    {
                        let mut first_item: CGPDFDictionaryRef = std::ptr::null_mut();
                        if CGPDFDictionaryGetDictionary(
                            outlines_root,
                            b"First\0".as_ptr() as *const c_char,
                            &mut first_item,
                        ) && !first_item.is_null()
                        {
                            let mut visited = HashSet::new();
                            walk_outline_siblings(
                                first_item,
                                0,
                                &page_ptr_map,
                                &page_geoms,
                                &named_dests,
                                &mut visited,
                                &mut outlines,
                            );
                        }
                    }
                }

                (page_links, outlines)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    pub unsafe fn draw_page_into_context_unsafe(
        doc: &CgPdfDoc,
        page_idx: usize,
        ctx: CGContextRef,
        dst_x: f64,
        dst_y: f64,
        dst_w: f64,
        dst_h: f64,
    ) -> Result<Vec2, String> {
        unsafe {
            let page = CGPDFDocumentGetPage(doc.raw, page_idx + 1);
            if page.is_null() {
                return Err("无法读取 PDF 页面".to_string());
            }
            let media = CGPDFPageGetBoxRect(page, K_CG_PDF_MEDIA_BOX);
            let rot = CGPDFPageGetRotationAngle(page).rem_euclid(360);
            let (vis_w, vis_h) = if rot == 90 || rot == 270 {
                (media.size.height.max(1.0), media.size.width.max(1.0))
            } else {
                (media.size.width.max(1.0), media.size.height.max(1.0))
            };
            let sx = dst_w / vis_w;
            let sy = dst_h / vis_h;
            unsafe extern "C" {
                fn CGContextSaveGState(c: CGContextRef);
                fn CGContextRestoreGState(c: CGContextRef);
            }
            CGContextSaveGState(ctx);
            CGContextClipToRect(
                ctx,
                CGRect {
                    origin: CGPoint { x: dst_x, y: dst_y },
                    size: CGSize { width: dst_w, height: dst_h },
                },
            );
            CGContextSetRGBFillColor(ctx, 1.0, 1.0, 1.0, 1.0);
            CGContextFillRect(
                ctx,
                CGRect {
                    origin: CGPoint { x: dst_x, y: dst_y },
                    size: CGSize { width: dst_w, height: dst_h },
                },
            );
            CGContextTranslateCTM(ctx, dst_x, dst_y);
            match rot {
                90 => {
                    CGContextTranslateCTM(ctx, 0.0, dst_h);
                    CGContextRotateCTM(ctx, -std::f64::consts::FRAC_PI_2);
                    CGContextScaleCTM(ctx, sy, sx);
                }
                180 => {
                    CGContextTranslateCTM(ctx, dst_w, dst_h);
                    CGContextRotateCTM(ctx, std::f64::consts::PI);
                    CGContextScaleCTM(ctx, sx, sy);
                }
                270 => {
                    CGContextTranslateCTM(ctx, dst_w, 0.0);
                    CGContextRotateCTM(ctx, std::f64::consts::FRAC_PI_2);
                    CGContextScaleCTM(ctx, sy, sx);
                }
                _ => {
                    CGContextScaleCTM(ctx, sx, sy);
                }
            }
            CGContextTranslateCTM(ctx, -media.origin.x, -media.origin.y);
            CGContextDrawPDFPage(ctx, page);
            CGContextRestoreGState(ctx);
            Ok(Vec2::new(vis_w as f32, vis_h as f32))
        }
    }

    pub fn draw_page_into_context(
        path: &Path,
        page_idx: usize,
        ctx: *mut c_void,
        dst_x: f64,
        dst_y: f64,
        dst_w: f64,
        dst_h: f64,
    ) -> Result<Vec2, String> {
        let doc = CgPdfDoc::open(path)?;
        let count = unsafe { CGPDFDocumentGetNumberOfPages(doc.raw) };
        if count == 0 {
            return Err("PDF 不包含任何页面".to_string());
        }
        let idx = page_idx.min(count - 1);
        unsafe { draw_page_into_context_unsafe(&doc, idx, ctx, dst_x, dst_y, dst_w, dst_h) }
    }
}

#[cfg(not(target_os = "macos"))]
mod cg_pdf {
    use std::path::Path;
    use egui::Vec2;
    use super::{PdfLink, PdfOutlineItem};

    pub struct CgPdfDoc;

    impl CgPdfDoc {
        pub fn open(_path: &Path) -> Result<Self, String> {
            Err("当前平台暂不支持原生 PDF 渲染".to_string())
        }
        pub fn page_sizes(&self) -> Vec<Vec2> {
            Vec::new()
        }
        pub fn extract_links_and_outlines(&self) -> (Vec<Vec<PdfLink>>, Vec<PdfOutlineItem>) {
            (Vec::new(), Vec::new())
        }
        pub fn render_page(
            &self,
            _page_idx: usize,
            _width_px: u32,
            _height_px: u32,
            _dark_invert: bool,
        ) -> Result<Vec<u8>, String> {
            Err("当前平台暂不支持原生 PDF 渲染".to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn write_minimal_two_page_pdf(path: &Path) {
        // Construct a byte-exact valid 2-page PDF with accurate xref offsets
        let mut pdf = Vec::<u8>::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let mut offsets = Vec::new();
        let objects: [&[u8]; 5] = [
            b"1 0 obj << /Type /Catalog /Pages 2 0 R >> endobj\n",
            b"2 0 obj << /Type /Pages /Kids [3 0 R 5 0 R] /Count 2 >> endobj\n",
            b"3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 400 600] /Contents 4 0 R >> endobj\n",
            b"4 0 obj << /Length 29 >> stream\n0 0 0 rg 50 450 300 100 re f\nendstream endobj\n",
            b"5 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 400 600] >> endobj\n",
        ];
        for obj in objects {
            offsets.push(pdf.len());
            pdf.extend_from_slice(obj);
        }
        let xref_pos = pdf.len();
        pdf.extend_from_slice(b"xref\n0 6\n0000000000 65535 f \n");
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer << /Size 6 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n").as_bytes(),
        );
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, pdf).unwrap();
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn renders_real_pdf_and_restores_reading_position() {
        let path = PathBuf::from("/tmp/agy-scratch/test_obsidian_rs.pdf");
        write_minimal_two_page_pdf(&path);

        let doc = cg_pdf::CgPdfDoc::open(&path).expect("CoreGraphics should open valid PDF");
        let sizes = doc.page_sizes();
        assert_eq!(sizes.len(), 2);
        assert!((sizes[0].x - 400.0).abs() < 1.0);
        assert!((sizes[0].y - 600.0).abs() < 1.0);

        let rgba = doc.render_page(0, 200, 300, false).expect("render page 1");
        assert_eq!(rgba.len(), 200 * 300 * 4);
        // Top-ish drawn rectangle at PDF y=[450..550] maps to image y=[25..75] -> dark pixels
        let mut dark_in_top_half = 0usize;
        for y in 20..80 {
            for x in 40..160 {
                let idx = (y * 200 + x) * 4;
                if rgba[idx] < 50 && rgba[idx + 1] < 50 && rgba[idx + 2] < 50 {
                    dark_in_top_half += 1;
                }
            }
        }
        assert!(
            dark_in_top_half > 1000,
            "expected rendered black rectangle in top half (right-side-up), found {dark_in_top_half}"
        );

        // Verify UP-SCALING (2.5x Retina/zoom: 400x600 PDF -> 1000x1500 px) fills the full canvas!
        // PDF rect x=[50..350], y=[450..550] at 2.5x maps to image x=[125..875], y=[125..375].
        let hi_rgba = doc.render_page(0, 1000, 1500, false).expect("render 2.5x");
        let sample_dark = |x: usize, y: usize| -> bool {
            let i = (y * 1000 + x) * 4;
            hi_rgba[i] < 50 && hi_rgba[i + 1] < 50 && hi_rgba[i + 2] < 50
        };
        assert!(
            sample_dark(200, 250) && sample_dark(800, 250),
            "2.5x upscaled PDF must fill full width/height instead of staying stuck at 1x!"
        );

        // Verify PdfViewer restores exact saved page & fraction on first UI frame
        let ctx = egui::Context::default();
        let saved = PdfReadingState {
            page: 1,
            page_frac: 0.35,
            zoom: 1.25,
            fit_width: false,
            dark_invert: false,
        };
        let mut viewer = PdfViewer::open(
            path.clone(),
            Some(saved),
            ctx.clone(),
            egui::ViewportId::ROOT,
        );
        let palette = ThemePalette::obsidian_night();
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0))),
                focused: true,
                ..Default::default()
            },
            |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    viewer.ui(ui, &palette, true, true);
                });
            },
        );
        out.textures_delta.clear();

        let restored = viewer.reading_state();
        assert_eq!(restored.page, 1, "must restore to page 2 (index 1)");
        assert!(
            viewer.scroll_y > 600.0,
            "scroll_y must restore into page 2, got {}",
            viewer.scroll_y
        );
        assert!((restored.zoom - 1.25).abs() < 0.01);

        let _ = std::fs::remove_file(&path);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn extracts_internal_links_named_dests_and_outlines_and_jumps_back() {
        let path = PathBuf::from("/tmp/agy-scratch/test_obsidian_rs_links.pdf");
        // Build a 2-page PDF containing:
        // - Named destination `(sec.2)` in `/Names -> /Dests` pointing to Page 2 at y=300 (halfway down 600pt page)
        // - Link annotation on Page 1 `/A << /S /GoTo /D (sec.2) >>` at `/Rect [50 400 250 440]`
        // - Embedded `/Outlines` bookmark "2 Main Theorem" pointing to `(sec.2)`
        let mut pdf = Vec::<u8>::new();
        pdf.extend_from_slice(b"%PDF-1.4\n");
        let mut offsets = Vec::new();
        let objects: [&[u8]; 9] = [
            b"1 0 obj << /Type /Catalog /Pages 2 0 R /Names 7 0 R /Outlines 8 0 R >> endobj\n",
            b"2 0 obj << /Type /Pages /Kids [3 0 R 4 0 R] /Count 2 >> endobj\n",
            b"3 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 400 600] /Annots [5 0 R] >> endobj\n",
            b"4 0 obj << /Type /Page /Parent 2 0 R /MediaBox [0 0 400 600] >> endobj\n",
            b"5 0 obj << /Type /Annot /Subtype /Link /Rect [50 400 250 440] /A << /S /GoTo /D (sec.2) >> >> endobj\n",
            b"6 0 obj << /Names [(sec.2) [4 0 R /XYZ 0 300 0]] >> endobj\n",
            b"7 0 obj << /Dests 6 0 R >> endobj\n",
            b"8 0 obj << /Type /Outlines /First 9 0 R /Last 9 0 R /Count 1 >> endobj\n",
            b"9 0 obj << /Title (2 Main Theorem) /Parent 8 0 R /Dest (sec.2) >> endobj\n",
        ];
        for obj in objects {
            offsets.push(pdf.len());
            pdf.extend_from_slice(obj);
        }
        let xref_pos = pdf.len();
        pdf.extend_from_slice(b"xref\n0 10\n0000000000 65535 f \n");
        for off in offsets {
            pdf.extend_from_slice(format!("{off:010} 00000 n \n").as_bytes());
        }
        pdf.extend_from_slice(
            format!("trailer << /Size 10 /Root 1 0 R >>\nstartxref\n{xref_pos}\n%%EOF\n")
                .as_bytes(),
        );
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, pdf).unwrap();

        let ctx = egui::Context::default();
        let mut viewer = PdfViewer::open(path.clone(), None, ctx, egui::ViewportId::ROOT);
        assert_eq!(viewer.page_links.len(), 2);
        assert_eq!(viewer.page_links[0].len(), 1, "page 1 should have 1 link annotation");

        let link = &viewer.page_links[0][0];
        let PdfLinkTarget::Internal(dest) = &link.target else {
            panic!("expected internal GoTo link target");
        };
        assert_eq!(dest.page_idx, 1, "link should resolve named dest (sec.2) to page 2");
        assert!(
            (dest.y_frac - 0.5).abs() < 0.02,
            "y=300 on 600pt page should map to y_frac ~0.5, got {}",
            dest.y_frac
        );

        assert_eq!(viewer.outlines.len(), 1);
        assert_eq!(viewer.outlines[0].title, "2 Main Theorem");
        assert_eq!(viewer.outlines[0].dest.unwrap().page_idx, 1);

        // Verify jump & go_back history
        assert_eq!(viewer.current_page, 0);
        viewer.jump_to_dest(*dest, true);
        assert_eq!(viewer.current_page, 1);
        assert!(viewer.can_go_back());
        viewer.go_back();
        assert_eq!(viewer.current_page, 0);
        assert!(viewer.can_go_forward());

        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn evicts_page_cache_by_byte_budget_and_prunes_fallback() {
        let ctx = egui::Context::default();
        let mut viewer = PdfViewer {
            page_sizes: Vec::new(),
            page_links: Vec::new(),
            outlines: Vec::new(),
            load_error: None,
            scroll_y: 0.0,
            scroll_x: 0.0,
            zoom: 1.0,
            fit_width: true,
            dark_invert: false,
            current_page: 0,
            current_page_frac: 0.0,
            effective_scale: 1.0,
            last_viewport_w: 0.0,
            pending_restore: None,
            pending_jump_dest: None,
            jump_back_stack: Vec::new(),
            jump_forward_stack: Vec::new(),
            jump_flash: None,
            page_input_buf: "1".to_string(),
            page_input_focused: false,
            dragging_scrollbar: false,
            dirty_position: false,
            last_position_change: Instant::now(),
            frame_counter: 0,
            cache: HashMap::new(),
            cached_bytes: 0,
            fallback_by_page: HashMap::new(),
            in_flight: HashSet::new(),
            job_tx: None,
            res_rx: None,
        };
        let chunk = 48 * 1024 * 1024;
        for page in 0..4usize {
            let tex = ctx.load_texture(
                format!("dummy_pdf_{page}"),
                ColorImage::filled([1, 1], Color32::WHITE),
                TextureOptions::LINEAR,
            );
            let key = PageTexKey {
                page_idx: page,
                width_px: 1000,
                dark_invert: false,
            };
            viewer.fallback_by_page.insert(page, tex.clone());
            viewer.cache.insert(
                key,
                CachedPageTex {
                    texture: tex,
                    bytes: chunk,
                    last_used_frame: page as u64,
                },
            );
            viewer.cached_bytes += chunk;
        }
        viewer.evict_lru();
        assert_eq!(viewer.cache.len(), 2);
        assert_eq!(viewer.cached_bytes, 2 * chunk);
        assert_eq!(viewer.fallback_by_page.len(), 2);
        assert!(!viewer.fallback_by_page.contains_key(&0));
        assert!(!viewer.fallback_by_page.contains_key(&1));
        assert!(viewer.fallback_by_page.contains_key(&2));
        assert!(viewer.fallback_by_page.contains_key(&3));
    }
}
