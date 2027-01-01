use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{Duration, Instant};

use egui::output::IMEOutput;
use egui::text::{CCursor, LayoutJob, TextFormat};
use egui::{
    Align2, Color32, CornerRadius, CursorIcon, Event, FontFamily, FontId, Galley, IMEPurpose,
    ImeEvent, Key, Modifiers, Painter, Pos2, Rect, Response, Sense, Stroke, StrokeKind, TextureId,
    Ui, Vec2,
};

use crate::code_highlight::highlight_code_lines;
use crate::config::MarkdownReadingState;
use crate::document::{
    parse_callout_body, parse_inlines, parse_list_prefix, parse_page_fragment, parse_quote_prefix,
    Block, BlockKind, CalloutBodyItem, CalloutFold, Document, InlineSpanKind, TableAlign,
};
use crate::icons::{paint_icon, Icon};
use crate::link_rewrite::ValidLinkSet;
use crate::macros::MacroRegistry;
use crate::math_renderer::MathRenderer;
use crate::media_renderer::{
    is_image_path, is_image_target, is_markdown_path, resolve_embed_path, ImageSnapshot,
    MediaRenderer,
};
use crate::mermaid::{is_mermaid_lang, layout_mermaid, paint_diagram_egui};
use crate::pdf_viewer::is_pdf_path;
use crate::theme::ThemePalette;

#[derive(Debug, Clone)]
pub struct EditorFonts {
    pub regular: FontFamily,
    pub bold: FontFamily,
}

impl EditorFonts {
    pub fn regular(&self, size: f32) -> FontId {
        FontId::new(size, self.regular.clone())
    }

    pub fn bold(&self, size: f32) -> FontId {
        FontId::new(size, self.bold.clone())
    }

    fn resolve_for_ui(&self, ui: &Ui) -> Self {
        let families = ui.fonts(|f| f.families());
        let reg = if families.contains(&self.regular) {
            self.regular.clone()
        } else {
            FontFamily::Proportional
        };
        let bold = if families.contains(&self.bold) {
            self.bold.clone()
        } else {
            reg.clone()
        };
        Self { regular: reg, bold }
    }
}

impl Default for EditorFonts {
    fn default() -> Self {
        Self {
            regular: FontFamily::Proportional,
            bold: crate::theme::bold_font_family(),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ImePreedit {
    pub text: String,
    pub active_range_chars: Option<std::ops::Range<usize>>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EditorAction {
    OpenLink { target: String, is_wikilink: bool },
    CursorOrContentChanged,
    CopyText { text: String, toast: String },
    ImagePasted { path: PathBuf, wiki_target: String },
    Toast(String),
}

pub struct EditorExtra<'a> {
    pub doc_path: Option<&'a Path>,
    pub vault_root: Option<&'a Path>,
    pub media: Option<&'a mut MediaRenderer>,
    pub allow_scroll: bool,
    pub smart_pairing: bool,
    pub attachments_folder: &'a str,
    pub valid_links: Option<&'a ValidLinkSet>,
}

#[derive(Debug, Clone)]
enum CardButtonAction {
    CopyCode { block_start: usize, code: String },
    CopyHeadingAnchor { anchor: String },
    ToggleCalloutFold { hash: u64, default_collapsed: bool },
    ToggleTaskItem { block_start: usize },
    JumpFootnote { label: String, to_def: bool },
    SetEmbedPdfPage { block_start: usize, page_0: usize },
    ToggleEmbedPdfInvert { block_start: usize, current: bool },
    OpenLink { target: String, is_wikilink: bool },
}

#[derive(Debug, Clone)]
struct CardButtonHit {
    rect: Rect,
    action: CardButtonAction,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FormatKind {
    Bold,
    Italic,
    InlineCode,
    InlineMath,
    BlockMath,
    Heading,
    Quote,
    BulletList,
}

/// Maps slices of a collapsed galley string back to byte offsets in `raw_text` (starting at piece byte_start).
/// Each tuple is `(galley_byte_start, galley_byte_end, raw_byte_start)`.
type CollapsedMap = Vec<(usize, usize, usize)>;

/// Visual representation of a single screen row used for hit-testing,
/// caret rendering, selection painting, and up/down navigation.
enum VisualRow {
    Text {
        rect: Rect,
        byte_start: usize,
        byte_end: usize,
        pieces: Vec<RowPiece>,
    },
    MathBlockCard {
        rect: Rect,
        block_byte_start: usize,
        block_byte_end: usize,
        inner_cursor_byte: usize,
        link_hits: Vec<LinkHit>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum LinkPayload {
    Url { target: String, is_wikilink: bool },
    Footnote { label: String, to_def: bool },
}

#[derive(Debug, Clone)]
struct LinkHit {
    rect: Rect,
    payload: LinkPayload,
}

enum RowPiece {
    TextRun {
        rect: Rect,
        byte_start: usize,
        byte_end: usize,
        galley: Arc<Galley>,
        preedit_rel_byte: Option<usize>,
        preedit_len: usize,
        raw_text_len: usize,
        collapsed_map: Option<CollapsedMap>,
    },
    MathInline {
        rect: Rect,
        inner_start: usize,
        inner_end: usize,
    },
    LinkHit {
        rect: Rect,
        payload: LinkPayload,
    },
}

pub struct LivePreviewEditor {
    pub scroll_y: f32,
    pub has_focus: bool,
    pub ime_preedit: Option<ImePreedit>,
    pub dragging_selection: bool,
    pub dragging_scrollbar: bool,
    pub need_scroll_to_cursor: bool,
    scroll_cursor_to_top: bool,
    pub request_focus_next: bool,
    last_cursor_rect: Option<Rect>,
    cached_heights: Vec<f32>,
    cached_width: f32,
    cached_font_size: f32,
    cached_live_preview: bool,
    callout_fold_overrides: HashMap<u64, bool>,
    copied_code_block: Option<(usize, Instant)>,
    card_buttons: Vec<CardButtonHit>,
    current_top_line: usize,
    current_block_frac: f32,
    current_scroll_y_tracked: f32,
    current_cursor_byte: usize,
    pending_restore: Option<MarkdownReadingState>,
    dirty_position: bool,
    last_position_change: Instant,
}

impl Default for LivePreviewEditor {
    fn default() -> Self {
        Self::new()
    }
}

impl LivePreviewEditor {
    pub fn new() -> Self {
        Self {
            scroll_y: 0.0,
            has_focus: false,
            ime_preedit: None,
            dragging_selection: false,
            dragging_scrollbar: false,
            need_scroll_to_cursor: false,
            scroll_cursor_to_top: false,
            request_focus_next: true,
            last_cursor_rect: None,
            cached_heights: Vec::new(),
            cached_width: 0.0,
            cached_font_size: 0.0,
            cached_live_preview: true,
            callout_fold_overrides: HashMap::new(),
            copied_code_block: None,
            card_buttons: Vec::new(),
            current_top_line: 0,
            current_block_frac: 0.0,
            current_scroll_y_tracked: 0.0,
            current_cursor_byte: 0,
            pending_restore: None,
            dirty_position: false,
            last_position_change: Instant::now(),
        }
    }

    pub fn with_saved_state(doc: &mut Document, saved: Option<MarkdownReadingState>) -> Self {
        let mut editor = Self::new();
        if let Some(state) = saved {
            let clamped_cursor = crate::document::clamp_char_boundary(
                &doc.rope,
                state.cursor_byte.min(doc.len_bytes()),
            );
            doc.cursor_byte = clamped_cursor;
            doc.selection_anchor = None;
            doc.preferred_x = None;

            let max_line = doc.len_lines().saturating_sub(1);
            let clamped_state = MarkdownReadingState {
                top_line: state.top_line.min(max_line),
                block_frac: state.block_frac.clamp(0.0, 0.99),
                scroll_y: state.scroll_y.max(0.0),
                cursor_byte: clamped_cursor,
            };
            editor.current_top_line = clamped_state.top_line;
            editor.current_block_frac = clamped_state.block_frac;
            editor.current_scroll_y_tracked = clamped_state.scroll_y;
            editor.current_cursor_byte = clamped_cursor;
            if clamped_state.top_line > 0
                || clamped_state.block_frac > 0.001
                || clamped_state.scroll_y > 1.0
            {
                editor.pending_restore = Some(clamped_state);
            }
        }
        editor
    }

    pub fn reading_state(&self) -> MarkdownReadingState {
        MarkdownReadingState {
            top_line: self.current_top_line,
            block_frac: self.current_block_frac.clamp(0.0, 0.99),
            scroll_y: self.current_scroll_y_tracked.max(0.0),
            cursor_byte: self.current_cursor_byte,
        }
    }

    /// Returns `Some(state)` once ~600ms have elapsed since the last scroll/cursor change.
    pub fn take_debounced_save(&mut self) -> Option<MarkdownReadingState> {
        if self.dirty_position && self.last_position_change.elapsed().as_secs_f32() >= 0.6 {
            self.dirty_position = false;
            Some(self.reading_state())
        } else {
            None
        }
    }

    fn mark_position_dirty(&mut self, ctx: &egui::Context) {
        self.dirty_position = true;
        self.last_position_change = Instant::now();
        ctx.request_repaint_after(Duration::from_millis(650));
    }

    fn update_reading_position(
        &mut self,
        ctx: &egui::Context,
        doc: &Document,
        font_size: f32,
        top_pad: f32,
        allow_mark_dirty: bool,
    ) {
        let (new_top_line, new_block_frac) = if doc.blocks.is_empty() {
            (0, 0.0)
        } else {
            let probe_y = self.scroll_y + 12.0;
            let mut y = top_pad;
            let mut found = (doc.blocks.last().unwrap().start_line, 0.0f32);
            for (bi, block) in doc.blocks.iter().enumerate() {
                let h = self
                    .cached_heights
                    .get(bi)
                    .copied()
                    .filter(|&h| h > 0.0)
                    .unwrap_or_else(|| estimate_block_height(block, font_size));
                if y + h > probe_y || bi + 1 == doc.blocks.len() {
                    let frac = ((self.scroll_y - y) / h.max(1.0)).clamp(0.0, 0.99);
                    found = (block.start_line, frac);
                    break;
                }
                y += h;
            }
            found
        };

        let cur_cursor = doc.cursor_byte;
        let changed = new_top_line != self.current_top_line
            || (new_block_frac - self.current_block_frac).abs() > 0.005
            || (self.scroll_y - self.current_scroll_y_tracked).abs() > 2.0
            || cur_cursor != self.current_cursor_byte;
        if changed {
            self.current_top_line = new_top_line;
            self.current_block_frac = new_block_frac;
            self.current_scroll_y_tracked = self.scroll_y;
            self.current_cursor_byte = cur_cursor;
            if allow_mark_dirty {
                self.mark_position_dirty(ctx);
            }
        }
    }

    pub fn jump_to_range(&mut self, doc: &mut Document, start: usize, end: usize) {
        let s = crate::document::clamp_char_boundary(&doc.rope, start);
        let e = crate::document::clamp_char_boundary(&doc.rope, end);
        if e > s {
            doc.selection_anchor = Some(s);
            doc.cursor_byte = e;
        } else {
            doc.set_cursor(s, false);
        }
        doc.preferred_x = None;
        self.pending_restore = None;
        self.need_scroll_to_cursor = true;
        self.scroll_cursor_to_top = true;
        self.request_focus_next = true;
    }

    pub fn request_focus(&mut self) {
        self.request_focus_next = true;
    }

    pub fn reset_layout_cache(&mut self) {
        self.cached_heights.clear();
    }

    pub fn jump_to_byte(&mut self, doc: &mut Document, byte_pos: usize) {
        doc.set_cursor(byte_pos, false);
        doc.preferred_x = None;
        self.pending_restore = None;
        self.need_scroll_to_cursor = true;
        self.scroll_cursor_to_top = true;
        self.request_focus_next = true;
    }

    pub fn apply_format(&mut self, doc: &mut Document, kind: FormatKind) {
        match kind {
            FormatKind::Bold => wrap_selection_or_insert(doc, "**", "**", "加粗文本"),
            FormatKind::Italic => wrap_selection_or_insert(doc, "*", "*", "斜体文本"),
            FormatKind::InlineCode => wrap_selection_or_insert(doc, "`", "`", "code"),
            FormatKind::InlineMath => wrap_selection_or_insert(doc, "$", "$", "x^2 + y^2 = r^2"),
            FormatKind::BlockMath => {
                if let Some(sel) = doc.selected_text() {
                    let snippet = format!("\n$$\n{sel}\n$$\n");
                    doc.insert_text(&snippet);
                } else {
                    let line = doc.rope.byte_to_line(doc.cursor_byte);
                    let line_start = doc.rope.line_to_byte(line);
                    let prefix = if doc.cursor_byte > line_start { "\n" } else { "" };
                    let snippet = format!("{prefix}$$\n\n$$\n");
                    let cur_before = doc.cursor_byte;
                    doc.insert_text(&snippet);
                    let target = cur_before + prefix.len() + 3;
                    doc.set_cursor(target, false);
                }
            }
            FormatKind::Heading => toggle_line_prefix(doc, "## "),
            FormatKind::Quote => toggle_line_prefix(doc, "> "),
            FormatKind::BulletList => toggle_line_prefix(doc, "- "),
        }
        self.pending_restore = None;
        self.need_scroll_to_cursor = true;
        self.request_focus_next = true;
    }

    #[cfg(test)]
    #[allow(clippy::too_many_arguments)]
    pub fn ui(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        math_renderer: &mut MathRenderer,
        vault_macros: &MacroRegistry,
        palette: &ThemePalette,
        font_size: f32,
        editor_fonts: &EditorFonts,
        max_col_width: f32,
        live_preview: bool,
        allow_auto_focus: bool,
        editor_id: egui::Id,
    ) -> Vec<EditorAction> {
        let mut extra = EditorExtra {
            doc_path: None,
            vault_root: None,
            media: None,
            allow_scroll: true,
            smart_pairing: true,
            attachments_folder: "assets",
            valid_links: None,
        };
        self.ui_with_extra(
            ui,
            doc,
            math_renderer,
            vault_macros,
            palette,
            font_size,
            editor_fonts,
            max_col_width,
            live_preview,
            allow_auto_focus,
            editor_id,
            &mut extra,
        )
    }

    #[allow(clippy::too_many_arguments)]
    pub fn ui_with_extra(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        math_renderer: &mut MathRenderer,
        vault_macros: &MacroRegistry,
        palette: &ThemePalette,
        font_size: f32,
        editor_fonts: &EditorFonts,
        max_col_width: f32,
        live_preview: bool,
        allow_auto_focus: bool,
        editor_id: egui::Id,
        extra: &mut EditorExtra<'_>,
    ) -> Vec<EditorAction> {
        let mut actions = Vec::new();
        // Constrain strictly to CentralPanel's clipped available rect so side/outline
        // panels can never overlap or clip editor columns when resized.
        let avail_rect = ui.available_rect_before_wrap().intersect(ui.clip_rect());
        let avail = Vec2::new(avail_rect.width().max(1.0), avail_rect.height().max(1.0));

        // CRITICAL FIX: Allocate space and interact using `editor_id` so egui registers
        // `editor_id` in `used_ids`. Previously `allocate_exact_size` registered an auto-id,
        // causing egui's dead-man's-switch in `Memory::end_pass` to immediately strip focus
        // on the very next frame, making all typing impossible.
        let (_, viewport_rect) = ui.allocate_space(avail);
        let response = ui.interact(viewport_rect, editor_id, Sense::click_and_drag());
        ui.memory_mut(|m| m.interested_in_focus(editor_id, ui.layer_id()));

        // Focus management: focus immediately on pointer press/click/drag or requested auto-focus
        let pointer_engaged =
            response.is_pointer_button_down_on() || response.clicked() || response.drag_started();
        if pointer_engaged {
            ui.memory_mut(|m| m.request_focus(editor_id));
            self.request_focus_next = false;
        } else if self.request_focus_next && allow_auto_focus {
            self.request_focus_next = false;
            ui.memory_mut(|m| m.request_focus(editor_id));
        }

        let focused = ui.memory(|m| m.has_focus(editor_id));
        let owns_ime = ui.memory(|m| m.owns_ime_events(editor_id));
        if focused {
            ui.memory_mut(|m| {
                m.set_focus_lock_filter(
                    editor_id,
                    egui::EventFilter {
                        tab: true,
                        horizontal_arrows: true,
                        vertical_arrows: true,
                        escape: false,
                    },
                )
            });
        }
        if !owns_ime {
            self.ime_preedit = None;
        }
        self.has_focus = focused;

        // Paint editor canvas background
        let painter = ui.painter_at(viewport_rect);
        painter.rect_filled(viewport_rect, CornerRadius::ZERO, palette.bg_editor);

        // Compute symmetrical, centered readable column width
        let h_pad = (viewport_rect.width() * 0.06).clamp(24.0, 44.0);
        let max_col = max_col_width.clamp(560.0, 1200.0);
        let col_width = (viewport_rect.width() - h_pad * 2.0).max(160.0).min(max_col);
        let col_left = viewport_rect.left() + (viewport_rect.width() - col_width) * 0.5;
        let top_pad = 32.0;
        let bottom_pad = (viewport_rect.height() * 0.45).max(160.0);
        let resolved_fonts = editor_fonts.resolve_for_ui(ui);

        // Invalidate cached block heights if layout parameters changed
        if (self.cached_width - col_width).abs() > 1.0
            || (self.cached_font_size - font_size).abs() > 0.1
            || self.cached_live_preview != live_preview
            || self.cached_heights.len() != doc.blocks.len()
        {
            self.cached_width = col_width;
            self.cached_font_size = font_size;
            self.cached_live_preview = live_preview;
            self.cached_heights = vec![0.0; doc.blocks.len()];
        }

        // Apply pending exact reading position restore on first frame
        let mut restored_this_frame = false;
        let mut restore_refine: Option<(usize, f32)> = None;
        if let Some(restore) = self.pending_restore.take() {
            if viewport_rect.height() > 10.0 {
                if doc.blocks.is_empty() {
                    self.scroll_y = 0.0;
                    self.current_top_line = 0;
                    self.current_block_frac = 0.0;
                    self.current_scroll_y_tracked = 0.0;
                } else {
                    let target_bi = doc
                        .blocks
                        .partition_point(|b| b.end_line <= restore.top_line)
                        .min(doc.blocks.len() - 1);
                    let frac = restore.block_frac.clamp(0.0, 0.99);
                    let mut target_y = top_pad;
                    for bi in 0..target_bi {
                        target_y += if self.cached_heights[bi] > 0.0 {
                            self.cached_heights[bi]
                        } else {
                            estimate_block_height(&doc.blocks[bi], font_size)
                        };
                    }
                    let target_est_h = if self.cached_heights[target_bi] > 0.0 {
                        self.cached_heights[target_bi]
                    } else {
                        estimate_block_height(&doc.blocks[target_bi], font_size)
                    };
                    self.scroll_y = target_y + frac * target_est_h;
                    self.current_top_line = doc.blocks[target_bi].start_line;
                    self.current_block_frac = frac;
                    self.current_scroll_y_tracked = self.scroll_y;
                    restore_refine = Some((target_bi, frac));
                }
                restored_this_frame = true;
            } else {
                self.pending_restore = Some(restore);
            }
        }

        // Smooth mouse wheel scrolling (respect layer hit-testing and blocking modals)
        let scroll_delta = ui.input(|i| i.smooth_scroll_delta.y);
        let wheel_scrolled = extra.allow_scroll
            && ui.rect_contains_pointer(viewport_rect)
            && scroll_delta.abs() > 0.01;
        if wheel_scrolled {
            self.scroll_y -= scroll_delta;
        }

        // Handle keyboard & IME events BEFORE layout so frame reflects keystroke immediately
        let mut cursor_moved_by_key = false;
        if focused {
            let prev_cursor = doc.cursor_byte;
            let prev_hash = doc.content_hash;
            let key_actions =
                self.process_input_events(ui, doc, owns_ime, extra, &mut cursor_moved_by_key);
            actions.extend(key_actions);
            if doc.cursor_byte != prev_cursor || doc.content_hash != prev_hash {
                self.need_scroll_to_cursor = true;
                actions.push(EditorAction::CursorOrContentChanged);
                if self.cached_heights.len() != doc.blocks.len() {
                    self.cached_heights = vec![0.0; doc.blocks.len()];
                }
            }
        }

        // Merge vault macros with document-local macros
        let merged_macros = vault_macros.merged_with(&doc.doc_macros);
        let dpr = ui.ctx().pixels_per_point();
        let selection = doc.selection_range();

        // Clamp scroll_y using total estimated height
        let est_total_h: f32 = self
            .cached_heights
            .iter()
            .enumerate()
            .map(|(idx, &h)| {
                if h > 0.0 {
                    h
                } else {
                    estimate_block_height(&doc.blocks[idx], font_size)
                }
            })
            .sum::<f32>()
            + top_pad
            + bottom_pad;
        let max_scroll = (est_total_h - viewport_rect.height()).max(0.0);
        self.scroll_y = self.scroll_y.clamp(0.0, max_scroll);

        // Layout and paint visible blocks (plus overscan)
        let mut visual_rows: Vec<VisualRow> = Vec::new();
        let mut card_buttons: Vec<CardButtonHit> = Vec::new();
        let mut cursor_rect_this_frame: Option<Rect> = None;
        let mut hover_pointer = false;

        let mut y = top_pad;
        let vis_top = self.scroll_y - 400.0;
        let vis_bot = self.scroll_y + viewport_rect.height() + 400.0;

        let mut total_h_actual = top_pad;
        let mut target_block_y_actual: Option<f32> = None;

        let block_count = doc.blocks.len();
        if block_count == 0 {
            // Empty document fallback so caret & IME always have a valid rect
            let screen_y = viewport_rect.top() + y - self.scroll_y;
            let h = (font_size * 1.56).max(22.0);
            let rect = Rect::from_min_size(Pos2::new(col_left, screen_y), Vec2::new(col_width, h));
            cursor_rect_this_frame = Some(Rect::from_min_size(
                Pos2::new(col_left, screen_y + 2.0),
                Vec2::new(2.0, font_size * 1.25),
            ));
            visual_rows.push(VisualRow::Text {
                rect,
                byte_start: 0,
                byte_end: 0,
                pieces: Vec::new(),
            });
            total_h_actual += h;
        } else {
            for bi in 0..block_count {
                let block = &doc.blocks[bi];
                let block_active = block.contains_cursor(doc.cursor_byte, selection);
                let est_h = if self.cached_heights[bi] > 0.0 {
                    self.cached_heights[bi]
                } else {
                    estimate_block_height(block, font_size)
                };

                let block_bottom_est = y + est_h;
                let must_layout = block_active || (block_bottom_est >= vis_top && y <= vis_bot);

                if !must_layout {
                    y += est_h;
                    total_h_actual += est_h;
                    continue;
                }

                let screen_y = viewport_rect.top() + y - self.scroll_y;
                let block_h = self.layout_and_paint_block(
                    ui,
                    &painter,
                    doc,
                    block,
                    col_left,
                    screen_y,
                    col_width,
                    font_size,
                    &resolved_fonts,
                    live_preview,
                    block_active,
                    focused,
                    selection,
                    math_renderer,
                    &merged_macros,
                    palette,
                    dpr,
                    extra,
                    &mut visual_rows,
                    &mut card_buttons,
                    &mut cursor_rect_this_frame,
                    &mut hover_pointer,
                );

                if restore_refine.is_some_and(|(target_bi, _)| target_bi == bi) {
                    target_block_y_actual = Some(y);
                }

                self.cached_heights[bi] = block_h;
                y += block_h;
                total_h_actual += block_h;
            }
        }
        self.card_buttons = card_buttons;
        total_h_actual += bottom_pad;

        // Re-clamp scroll after accurate block heights
        let max_scroll_actual = (total_h_actual - viewport_rect.height()).max(0.0);
        if let Some((target_bi, frac)) = restore_refine {
            if !wheel_scrolled && !self.need_scroll_to_cursor && !cursor_moved_by_key {
                if let Some(actual_y) = target_block_y_actual {
                    let actual_h = self.cached_heights[target_bi].max(1.0);
                    let refined_y = (actual_y + frac * actual_h).clamp(0.0, max_scroll_actual);
                    if (refined_y - self.scroll_y).abs() > 1.0 {
                        self.scroll_y = refined_y;
                        ui.ctx().request_repaint();
                    }
                }
            }
        }
        if self.scroll_y > max_scroll_actual {
            self.scroll_y = max_scroll_actual;
        }

        // Custom interactive scrollbar (check before text pointer interaction)
        let scrollbar_hit = self.handle_and_paint_scrollbar(
            ui,
            &painter,
            viewport_rect,
            total_h_actual,
            max_scroll_actual,
            palette,
            &mut hover_pointer,
        );

        // Handle pointer click / double-click / triple-click / drag selection
        if !scrollbar_hit && !self.dragging_scrollbar {
            self.handle_pointer(
                ui,
                &response,
                viewport_rect,
                doc,
                &visual_rows,
                editor_id,
                extra,
                &mut actions,
                &mut hover_pointer,
            );
        }

        // Handle ArrowUp / ArrowDown / PageUp / PageDown using laid-out visual rows
        if focused {
            self.handle_vertical_navigation(ui, doc, &visual_rows, viewport_rect.height());
        }

        // Scroll cursor into view if moved by keyboard, typing, link jump, or outline jump
        if self.need_scroll_to_cursor {
            if let Some(crect) = cursor_rect_this_frame {
                self.need_scroll_to_cursor = false;
                let align_top = self.scroll_cursor_to_top;
                self.scroll_cursor_to_top = false;
                let pad = 56.0;
                let mut scrolled = false;
                if align_top {
                    let target_top = viewport_rect.top() + 48.0;
                    let delta = crect.top() - target_top;
                    if delta.abs() > 1.0 {
                        self.scroll_y += delta;
                        scrolled = true;
                    }
                } else if crect.top() < viewport_rect.top() + pad {
                    self.scroll_y -= (viewport_rect.top() + pad) - crect.top();
                    scrolled = true;
                } else if crect.bottom() > viewport_rect.bottom() - pad {
                    self.scroll_y += crect.bottom() - (viewport_rect.bottom() - pad);
                    scrolled = true;
                }
                self.scroll_y = self.scroll_y.clamp(0.0, max_scroll_actual);
                if scrolled {
                    ui.ctx().request_repaint();
                }
            }
        }

        // Draw active caret + update macOS IME cursor rect
        if focused {
            if let Some(crect) = cursor_rect_this_frame {
                self.last_cursor_rect = Some(crect);
                if viewport_rect.intersects(crect) {
                    // Crisp, minimalist caret bar
                    painter.rect_filled(crect, CornerRadius::same(1), palette.accent);
                }
            }

            // Crucial for macOS Chinese IME: ALWAYS emit IMEOutput while we own IME events
            // so winit never toggles `set_ime_allowed(false)`.
            if owns_ime {
                let to_global = ui
                    .ctx()
                    .layer_transform_to_global(ui.layer_id())
                    .unwrap_or_default();
                let ime_caret = cursor_rect_this_frame.or(self.last_cursor_rect).unwrap_or_else(
                    || {
                        Rect::from_min_size(
                            Pos2::new(col_left, viewport_rect.top() + top_pad),
                            Vec2::new(2.0, font_size * 1.25),
                        )
                    },
                );
                ui.ctx().output_mut(|o| {
                    o.ime = Some(IMEOutput {
                        purpose: IMEPurpose::Normal,
                        rect: to_global * viewport_rect,
                        cursor_rect: to_global * ime_caret.expand2(Vec2::new(2.0, 2.0)),
                        should_interrupt_composition: false,
                    });
                });
            }
        } else if let Some(crect) = cursor_rect_this_frame {
            // Subtle dimmed resting caret indicator when editor is unfocused
            if viewport_rect.intersects(crect) {
                painter.rect_filled(
                    crect,
                    CornerRadius::same(1),
                    palette.text_muted.gamma_multiply(0.35),
                );
            }
        }

        if hover_pointer {
            ui.ctx().set_cursor_icon(CursorIcon::PointingHand);
        } else if response.hovered() {
            ui.ctx().set_cursor_icon(CursorIcon::Text);
        }

        let user_changed_pos =
            wheel_scrolled || scrollbar_hit || self.dragging_scrollbar || cursor_moved_by_key;
        self.update_reading_position(
            ui.ctx(),
            doc,
            font_size,
            top_pad,
            !restored_this_frame || user_changed_pos,
        );

        let _ = cursor_moved_by_key;
        actions
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_and_paint_scrollbar(
        &mut self,
        ui: &Ui,
        painter: &Painter,
        viewport_rect: Rect,
        total_h: f32,
        max_scroll: f32,
        palette: &ThemePalette,
        hover_pointer: &mut bool,
    ) -> bool {
        if total_h <= viewport_rect.height() + 4.0 || max_scroll <= 0.5 {
            self.dragging_scrollbar = false;
            return false;
        }

        let track_top = viewport_rect.top() + 8.0;
        let track_h = (viewport_rect.height() - 16.0).max(20.0);
        let ratio = (viewport_rect.height() / total_h).clamp(0.06, 1.0);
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
        hovered || self.dragging_scrollbar
    }

    fn process_input_events(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        owns_ime: bool,
        extra: &EditorExtra<'_>,
        cursor_moved_by_key: &mut bool,
    ) -> Vec<EditorAction> {
        let mut actions = Vec::new();
        let events = ui.input(|i| i.events.clone());
        let has_nonempty_paste = events
            .iter()
            .any(|e| matches!(e, Event::Paste(t) if !t.is_empty()));

        for event in events {
            match event {
                Event::Ime(ime) if owns_ime => match ime {
                    ImeEvent::Preedit {
                        text,
                        active_range_chars,
                    } => {
                        if text.is_empty() && self.ime_preedit.is_none() {
                            continue;
                        }
                        if text == "\n" || text == "\r" {
                            continue;
                        }
                        if text.is_empty() {
                            self.ime_preedit = None;
                        } else {
                            self.ime_preedit = Some(ImePreedit {
                                text,
                                active_range_chars,
                            });
                        }
                    }
                    ImeEvent::Commit(text) => {
                        if text.is_empty() && self.ime_preedit.is_none() {
                            continue;
                        }
                        let had_preedit = self.ime_preedit.is_some();
                        self.ime_preedit = None;
                        if !text.is_empty() && text != "\n" && text != "\r" {
                            insert_text_with_math_guard(
                                doc,
                                &text,
                                extra.smart_pairing && !had_preedit,
                            );
                        }
                    }
                    ImeEvent::DeleteSurrounding {
                        before_chars,
                        after_chars,
                    } => {
                        for _ in 0..before_chars {
                            doc.delete_backward();
                        }
                        for _ in 0..after_chars {
                            doc.delete_forward();
                        }
                    }
                    #[allow(deprecated)]
                    ImeEvent::Enabled | ImeEvent::Disabled => {}
                },
                Event::Text(text) => {
                    // Don't double-insert when IME preedit is active, and skip control-only text
                    if self.ime_preedit.is_none()
                        && !text.is_empty()
                        && !text.chars().all(|c| c.is_control())
                    {
                        insert_text_with_math_guard(doc, &text, extra.smart_pairing);
                    }
                }
                Event::Copy => {
                    if let Some(sel) = doc.selected_text() {
                        ui.ctx().copy_text(sel);
                    }
                }
                Event::Cut => {
                    if let Some(sel) = doc.selected_text() {
                        ui.ctx().copy_text(sel);
                        doc.insert_text("");
                    }
                }
                Event::Paste(text) => {
                    self.ime_preedit = None;
                    if text.is_empty() {
                        try_paste_clipboard_image(doc, extra, None, &mut actions);
                    } else if looks_like_image_filename(&text)
                        && try_paste_clipboard_image_file_url(doc, extra, &mut actions)
                    {
                        // Finder copied an image file (`public.file-url`) alongside its filename.
                    } else {
                        insert_text_with_math_guard(doc, &text, false);
                    }
                }
                Event::PasteImage(image) => {
                    self.ime_preedit = None;
                    try_paste_clipboard_image(doc, extra, Some(image.as_ref()), &mut actions);
                }
                Event::Key {
                    key: Key::V,
                    pressed: true,
                    modifiers,
                    ..
                } if self.ime_preedit.is_none()
                    && modifiers.command
                    && !modifiers.shift
                    && !modifiers.alt
                    && !has_nonempty_paste =>
                {
                    try_paste_clipboard_image(doc, extra, None, &mut actions);
                }
                Event::Key {
                    key,
                    pressed: true,
                    modifiers,
                    ..
                } => {
                    if self.ime_preedit.is_some() {
                        if key == Key::Escape {
                            self.ime_preedit = None;
                            ui.memory_mut(|m| m.interrupt_ime());
                        }
                        continue;
                    }
                    self.handle_key_event(
                        ui,
                        doc,
                        key,
                        modifiers,
                        extra,
                        &mut actions,
                        cursor_moved_by_key,
                    );
                }
                _ => {}
            }
        }
        actions
    }

    fn handle_key_event(
        &mut self,
        ui: &mut Ui,
        doc: &mut Document,
        key: Key,
        mods: Modifiers,
        extra: &EditorExtra<'_>,
        _actions: &mut Vec<EditorAction>,
        cursor_moved_by_key: &mut bool,
    ) {
        let cmd = mods.command;
        let shift = mods.shift;
        let alt = mods.alt;

        match key {
            Key::A if cmd => {
                doc.selection_anchor = Some(0);
                doc.cursor_byte = doc.len_bytes();
            }
            Key::Z if cmd && shift => {
                doc.redo();
            }
            Key::Z if cmd => {
                doc.undo();
            }
            Key::B if cmd => {
                self.apply_format(doc, FormatKind::Bold);
            }
            Key::I if cmd => {
                self.apply_format(doc, FormatKind::Italic);
            }
            Key::K if cmd && !shift => {
                self.apply_format(doc, FormatKind::InlineCode);
            }
            Key::M if cmd => {
                self.apply_format(doc, FormatKind::InlineMath);
            }
            Key::C if cmd => {
                if let Some(sel) = doc.selected_text() {
                    ui.ctx().copy_text(sel);
                }
            }
            Key::X if cmd => {
                if let Some(sel) = doc.selected_text() {
                    ui.ctx().copy_text(sel);
                    doc.insert_text("");
                }
            }
            Key::ArrowLeft => {
                *cursor_moved_by_key = true;
                if cmd {
                    let line = doc.rope.byte_to_line(doc.cursor_byte);
                    let start = doc.rope.line_to_byte(line);
                    doc.set_cursor(start, shift);
                } else if alt {
                    let p = doc.prev_word_boundary(doc.cursor_byte);
                    doc.set_cursor(p, shift);
                } else if !shift {
                    if let Some((s, _)) = doc.selection_range() {
                        doc.set_cursor(s, false);
                    } else {
                        let p = doc.prev_char_pos(doc.cursor_byte);
                        doc.set_cursor(p, false);
                    }
                } else {
                    let p = doc.prev_char_pos(doc.cursor_byte);
                    doc.set_cursor(p, true);
                }
                doc.preferred_x = None;
            }
            Key::ArrowRight => {
                *cursor_moved_by_key = true;
                if cmd {
                    let line = doc.rope.byte_to_line(doc.cursor_byte);
                    let start = doc.rope.line_to_byte(line);
                    let slice = doc.rope.line(line);
                    let mut len = slice.len_bytes();
                    if len > 0 && slice.byte(len - 1) == b'\n' {
                        len -= 1;
                    }
                    doc.set_cursor(start + len, shift);
                } else if alt {
                    let n = doc.next_word_boundary(doc.cursor_byte);
                    doc.set_cursor(n, shift);
                } else if !shift {
                    if let Some((_, e)) = doc.selection_range() {
                        doc.set_cursor(e, false);
                    } else {
                        let n = doc.next_char_pos(doc.cursor_byte);
                        doc.set_cursor(n, false);
                    }
                } else {
                    let n = doc.next_char_pos(doc.cursor_byte);
                    doc.set_cursor(n, true);
                }
                doc.preferred_x = None;
            }
            Key::ArrowUp if cmd => {
                *cursor_moved_by_key = true;
                doc.set_cursor(0, shift);
                doc.preferred_x = None;
            }
            Key::ArrowDown if cmd => {
                *cursor_moved_by_key = true;
                doc.set_cursor(doc.len_bytes(), shift);
                doc.preferred_x = None;
            }
            Key::Home => {
                *cursor_moved_by_key = true;
                let line = doc.rope.byte_to_line(doc.cursor_byte);
                let start = doc.rope.line_to_byte(line);
                doc.set_cursor(start, shift);
                doc.preferred_x = None;
            }
            Key::End => {
                *cursor_moved_by_key = true;
                let line = doc.rope.byte_to_line(doc.cursor_byte);
                let start = doc.rope.line_to_byte(line);
                let slice = doc.rope.line(line);
                let mut len = slice.len_bytes();
                if len > 0 && slice.byte(len - 1) == b'\n' {
                    len -= 1;
                }
                doc.set_cursor(start + len, shift);
                doc.preferred_x = None;
            }
            Key::Enter => {
                let line = doc.rope.byte_to_line(doc.cursor_byte);
                let line_start = doc.rope.line_to_byte(line);
                let line_text = doc.rope.line(line).to_string();
                let line_no_nl = line_text.strip_suffix('\n').unwrap_or(&line_text);
                let cursor_rel = doc.cursor_byte.saturating_sub(line_start);
                let at_line_end = doc.cursor_byte == line_start + line_no_nl.len();
                let indent: String = line_no_nl
                    .chars()
                    .take_while(|c| *c == ' ' || *c == '\t')
                    .collect();

                if extra.smart_pairing
                    && try_split_display_math_enter(doc, line_start, line_no_nl, cursor_rel, &indent)
                {
                    // Handled splitting `$$|$$` into a valid display math block
                } else if at_line_end && line_no_nl.trim() == "$$" && !line_no_nl.is_empty() {
                    doc.insert_text("\n\n$$");
                    let back = doc.cursor_byte.saturating_sub(3);
                    doc.set_cursor(back, false);
                } else if at_line_end
                    && parse_quote_prefix(line_no_nl)
                        .is_some_and(|q_len| line_no_nl[q_len..].trim() == "$$")
                {
                    let q_len = parse_quote_prefix(line_no_nl).unwrap();
                    let q_prefix = &line_no_nl[..q_len];
                    let insert = format!("\n{q_prefix}\n{q_prefix}$$");
                    let mid = doc.cursor_byte + 1 + q_prefix.len();
                    doc.insert_text(&insert);
                    doc.set_cursor(mid, false);
                } else if let Some(continuation) = smart_list_or_quote_enter(line_no_nl, cursor_rel)
                {
                    match continuation {
                        EnterContinuation::ClearEmptyMarker => {
                            doc.selection_anchor = Some(line_start);
                            doc.cursor_byte = line_start + line_no_nl.len();
                            doc.insert_text("");
                        }
                        EnterContinuation::Insert(s) => {
                            doc.insert_text(&s);
                        }
                    }
                } else {
                    doc.insert_text(&format!("\n{indent}"));
                }
            }
            Key::Tab => {
                if !doc.indent_selection_or_line(shift) && !shift {
                    doc.insert_text("  ");
                }
            }
            Key::Backspace => {
                if cmd {
                    doc.delete_to_line_start();
                } else if alt {
                    doc.delete_word_backward();
                } else if !(extra.smart_pairing && doc.delete_pair_at_cursor()) {
                    doc.delete_backward();
                }
            }
            Key::Delete => {
                if alt {
                    doc.delete_word_forward();
                } else {
                    doc.delete_forward();
                }
            }
            _ => {}
        }
    }

    fn handle_vertical_navigation(
        &mut self,
        ui: &Ui,
        doc: &mut Document,
        visual_rows: &[VisualRow],
        viewport_h: f32,
    ) {
        if self.ime_preedit.is_some() {
            return;
        }
        let (up, down, page_up, page_down, shift, cmd) = ui.input(|i| {
            let m = i.modifiers;
            (
                i.key_pressed(Key::ArrowUp),
                i.key_pressed(Key::ArrowDown),
                i.key_pressed(Key::PageUp),
                i.key_pressed(Key::PageDown),
                m.shift,
                m.command,
            )
        });
        if cmd {
            return;
        }
        if !up && !down && !page_up && !page_down {
            return;
        }

        if page_up {
            self.scroll_y = (self.scroll_y - viewport_h * 0.85).max(0.0);
            return;
        }
        if page_down {
            self.scroll_y += viewport_h * 0.85;
            return;
        }

        let cur_idx = visual_rows.iter().position(|r| match r {
            VisualRow::Text {
                byte_start,
                byte_end,
                ..
            } => doc.cursor_byte >= *byte_start && doc.cursor_byte <= *byte_end,
            VisualRow::MathBlockCard {
                block_byte_start,
                block_byte_end,
                ..
            } => doc.cursor_byte >= *block_byte_start && doc.cursor_byte <= *block_byte_end,
        });

        let target_x = doc.preferred_x.unwrap_or_else(|| {
            self.last_cursor_rect
                .map(|r| r.center().x)
                .unwrap_or(100.0)
        });
        doc.preferred_x = Some(target_x);

        // First try navigating row-by-row inside a multi-row wrapped galley!
        if let Some(i) = cur_idx {
            if let VisualRow::Text { pieces, .. } = &visual_rows[i] {
                for p in pieces {
                    if let RowPiece::TextRun {
                        rect,
                        byte_start,
                        byte_end,
                        galley,
                        preedit_rel_byte,
                        preedit_len,
                        raw_text_len,
                        collapsed_map,
                    } = p
                    {
                        if doc.cursor_byte >= *byte_start
                            && doc.cursor_byte <= *byte_end
                            && galley.rows.len() > 1
                        {
                            let cur_galley_byte = raw_to_galley_byte(
                                doc.cursor_byte - *byte_start,
                                *preedit_rel_byte,
                                *preedit_len,
                                collapsed_map.as_deref(),
                            );
                            let gtext = galley.text();
                            let cur_char =
                                gtext[..cur_galley_byte.min(gtext.len())].chars().count();
                            let cur_cc = CCursor::new(cur_char);
                            let lc = galley.layout_from_cursor(cur_cc);
                            let local_x = (target_x - rect.left()).max(0.0);
                            if up && lc.row > 0 {
                                let (new_cc, _) = galley.cursor_up_one_row(&cur_cc, Some(local_x));
                                let new_byte = piece_ccursor_to_doc_byte(
                                    *byte_start,
                                    *byte_end,
                                    galley,
                                    new_cc,
                                    *preedit_rel_byte,
                                    *preedit_len,
                                    *raw_text_len,
                                    collapsed_map.as_deref(),
                                );
                                doc.set_cursor(new_byte, shift);
                                self.need_scroll_to_cursor = true;
                                return;
                            } else if down && lc.row + 1 < galley.rows.len() {
                                let (new_cc, _) =
                                    galley.cursor_down_one_row(&cur_cc, Some(local_x));
                                let new_byte = piece_ccursor_to_doc_byte(
                                    *byte_start,
                                    *byte_end,
                                    galley,
                                    new_cc,
                                    *preedit_rel_byte,
                                    *preedit_len,
                                    *raw_text_len,
                                    collapsed_map.as_deref(),
                                );
                                doc.set_cursor(new_byte, shift);
                                self.need_scroll_to_cursor = true;
                                return;
                            }
                        }
                    }
                }
            }
        }

        let moved = if up {
            if let Some(i) = cur_idx {
                if i > 0 {
                    // Land on bottom visual row of previous block
                    Some(byte_at_row_x_edge(&visual_rows[i - 1], target_x, true))
                } else {
                    Some(0)
                }
            } else {
                let line = doc.rope.byte_to_line(doc.cursor_byte);
                if line > 0 {
                    Some(doc.rope.line_to_byte(line - 1))
                } else {
                    Some(0)
                }
            }
        } else if down {
            if let Some(i) = cur_idx {
                if i + 1 < visual_rows.len() {
                    // Land on top visual row of next block
                    Some(byte_at_row_x_edge(&visual_rows[i + 1], target_x, false))
                } else {
                    Some(doc.len_bytes())
                }
            } else {
                let line = doc.rope.byte_to_line(doc.cursor_byte);
                if line + 1 < doc.len_lines() {
                    Some(doc.rope.line_to_byte(line + 1))
                } else {
                    Some(doc.len_bytes())
                }
            }
        } else {
            None
        };

        if let Some(pos) = moved {
            doc.set_cursor(pos, shift);
            self.need_scroll_to_cursor = true;
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn handle_pointer(
        &mut self,
        ui: &Ui,
        response: &Response,
        viewport_rect: Rect,
        doc: &mut Document,
        visual_rows: &[VisualRow],
        editor_id: egui::Id,
        extra: &mut EditorExtra<'_>,
        actions: &mut Vec<EditorAction>,
        hover_pointer: &mut bool,
    ) {
        let hover_pos = ui.input(|i| i.pointer.hover_pos());
        if let Some(pos) = hover_pos {
            if viewport_rect.contains(pos) {
                for btn in &self.card_buttons {
                    if btn.rect.contains(pos) {
                        *hover_pointer = true;
                        break;
                    }
                }
                for row in visual_rows {
                    match row {
                        VisualRow::MathBlockCard { rect, .. } if rect.contains(pos) => {
                            *hover_pointer = true;
                        }
                        VisualRow::Text { pieces, .. } => {
                            for p in pieces {
                                match p {
                                    RowPiece::MathInline { rect, .. }
                                    | RowPiece::LinkHit { rect, .. }
                                        if rect.contains(pos) =>
                                    {
                                        *hover_pointer = true;
                                    }
                                    _ => {}
                                }
                            }
                        }
                        _ => {}
                    }
                }
            }
        }

        if response.triple_clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                ui.memory_mut(|m| {
                    m.request_focus(editor_id);
                    m.interrupt_ime();
                });
                self.ime_preedit = None;
                let byte_pos = hit_test_visual_rows(visual_rows, pos, doc.len_bytes());
                let line = doc.rope.byte_to_line(byte_pos);
                let start = doc.rope.line_to_byte(line);
                let slice = doc.rope.line(line);
                let mut len = slice.len_bytes();
                if len > 0 && slice.byte(len - 1) == b'\n' {
                    len -= 1;
                }
                doc.selection_anchor = Some(start);
                doc.cursor_byte = start + len;
                doc.preferred_x = None;
                actions.push(EditorAction::CursorOrContentChanged);
                return;
            }
        } else if response.double_clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                ui.memory_mut(|m| {
                    m.request_focus(editor_id);
                    m.interrupt_ime();
                });
                self.ime_preedit = None;
                let byte_pos = hit_test_visual_rows(visual_rows, pos, doc.len_bytes());
                let (start, end) = doc.word_range_at(byte_pos);
                doc.selection_anchor = Some(start);
                doc.cursor_byte = end;
                doc.preferred_x = None;
                actions.push(EditorAction::CursorOrContentChanged);
                return;
            }
        }

        if response.clicked() {
            if let Some(pos) = response.interact_pointer_pos() {
                ui.memory_mut(|m| {
                    m.request_focus(editor_id);
                    m.interrupt_ime();
                });
                self.ime_preedit = None;
                let (shift, alt) = ui.input(|i| {
                    let btn_alt = i.events.iter().any(|e| {
                        matches!(e, Event::PointerButton { modifiers, .. } if modifiers.alt)
                    });
                    (i.modifiers.shift, i.modifiers.alt || btn_alt)
                });

                // Check interactive card buttons first
                if !shift && !alt {
                    let hit_btn = self
                        .card_buttons
                        .iter()
                        .find(|b| b.rect.contains(pos))
                        .map(|b| b.action.clone());
                    if let Some(btn_act) = hit_btn {
                        match btn_act {
                            CardButtonAction::CopyCode { block_start, code } => {
                                self.copied_code_block = Some((block_start, Instant::now()));
                                actions.push(EditorAction::CopyText {
                                    text: code,
                                    toast: "已复制代码块".to_string(),
                                });
                            }
                            CardButtonAction::CopyHeadingAnchor { anchor } => {
                                let wiki = format!("[[#{anchor}]]");
                                actions.push(EditorAction::CopyText {
                                    text: wiki.clone(),
                                    toast: format!("已复制锚点 {wiki}"),
                                });
                            }
                            CardButtonAction::ToggleCalloutFold { hash, default_collapsed } => {
                                let cur = self
                                    .callout_fold_overrides
                                    .get(&hash)
                                    .copied()
                                    .unwrap_or(default_collapsed);
                                self.callout_fold_overrides.insert(hash, !cur);
                                self.cached_heights.clear();
                            }
                            CardButtonAction::ToggleTaskItem { block_start } => {
                                if doc.toggle_task_item(block_start) {
                                    actions.push(EditorAction::CursorOrContentChanged);
                                }
                            }
                            CardButtonAction::JumpFootnote { label, to_def } => {
                                let found = if to_def {
                                    doc.find_footnote_def_byte(&label)
                                } else {
                                    doc.find_footnote_ref_byte(&label)
                                };
                                if let Some(pos) = found {
                                    self.jump_to_byte(doc, pos);
                                    actions.push(EditorAction::CursorOrContentChanged);
                                } else {
                                    actions.push(EditorAction::Toast(if to_def {
                                        format!("未找到脚注定义 [^{label}]:")
                                    } else {
                                        format!("未找到脚注引用 [^{label}]")
                                    }));
                                }
                            }
                            CardButtonAction::SetEmbedPdfPage { block_start, page_0 } => {
                                if let (Some(doc_path), Some(media)) =
                                    (extra.doc_path, extra.media.as_deref_mut())
                                {
                                    media.set_embed_page_override(doc_path, block_start, page_0);
                                }
                            }
                            CardButtonAction::ToggleEmbedPdfInvert { block_start, current } => {
                                if let (Some(doc_path), Some(media)) =
                                    (extra.doc_path, extra.media.as_deref_mut())
                                {
                                    media.toggle_embed_invert(doc_path, block_start, current);
                                }
                            }
                            CardButtonAction::OpenLink { target, is_wikilink } => {
                                actions.push(EditorAction::OpenLink {
                                    target,
                                    is_wikilink,
                                });
                            }
                        }
                        return;
                    }
                }

                // Check Markdown links, WikiLinks, and footnote jumps first (hold Alt/Option to place caret inside for editing)
                if !shift && !alt {
                    let mut hit_payload: Option<LinkPayload> = None;
                    'search_links: for row in visual_rows {
                        match row {
                            VisualRow::Text { pieces, .. } => {
                                for p in pieces {
                                    if let RowPiece::LinkHit { rect, payload } = p {
                                        if rect.contains(pos) {
                                            hit_payload = Some(payload.clone());
                                            break 'search_links;
                                        }
                                    }
                                }
                            }
                            VisualRow::MathBlockCard { link_hits, .. } => {
                                for hit in link_hits {
                                    if hit.rect.contains(pos) {
                                        hit_payload = Some(hit.payload.clone());
                                        break 'search_links;
                                    }
                                }
                            }
                        }
                    }
                    if let Some(payload) = hit_payload {
                        match payload {
                            LinkPayload::Url {
                                target,
                                is_wikilink,
                            } => {
                                actions.push(EditorAction::OpenLink {
                                    target,
                                    is_wikilink,
                                });
                            }
                            LinkPayload::Footnote { label, to_def } => {
                                let found = if to_def {
                                    doc.find_footnote_def_byte(&label)
                                } else {
                                    doc.find_footnote_ref_byte(&label)
                                };
                                if let Some(target_byte) = found {
                                    self.jump_to_byte(doc, target_byte);
                                    actions.push(EditorAction::CursorOrContentChanged);
                                } else {
                                    actions.push(EditorAction::Toast(if to_def {
                                        format!("未找到脚注定义 [^{label}]:")
                                    } else {
                                        format!("未找到脚注引用 [^{label}]")
                                    }));
                                }
                            }
                        }
                        return;
                    }
                }

                let byte_pos = hit_test_visual_rows(visual_rows, pos, doc.len_bytes());
                doc.set_cursor(byte_pos, shift);
                doc.preferred_x = None;
                actions.push(EditorAction::CursorOrContentChanged);
            }
        } else if response.drag_started() {
            if let Some(pos) = response.interact_pointer_pos() {
                ui.memory_mut(|m| {
                    m.request_focus(editor_id);
                    m.interrupt_ime();
                });
                self.ime_preedit = None;
                let byte_pos = hit_test_visual_rows(visual_rows, pos, doc.len_bytes());
                doc.set_cursor(byte_pos, false);
                doc.selection_anchor = Some(byte_pos);
                self.dragging_selection = true;
            }
        } else if response.dragged() && self.dragging_selection {
            if let Some(pos) = ui.input(|i| i.pointer.interact_pos()) {
                let byte_pos = hit_test_visual_rows(visual_rows, pos, doc.len_bytes());
                doc.cursor_byte = byte_pos;
            }
        } else if response.drag_stopped() {
            self.dragging_selection = false;
            if doc.selection_anchor == Some(doc.cursor_byte) {
                doc.selection_anchor = None;
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn layout_and_paint_block(
        &self,
        ui: &Ui,
        painter: &Painter,
        doc: &Document,
        block: &Block,
        col_left: f32,
        screen_y: f32,
        col_width: f32,
        font_size: f32,
        editor_fonts: &EditorFonts,
        live_preview: bool,
        block_active: bool,
        editor_focused: bool,
        selection: Option<(usize, usize)>,
        math_renderer: &mut MathRenderer,
        macros: &MacroRegistry,
        palette: &ThemePalette,
        dpr: f32,
        extra: &mut EditorExtra<'_>,
        visual_rows: &mut Vec<VisualRow>,
        card_buttons: &mut Vec<CardButtonHit>,
        cursor_rect_out: &mut Option<Rect>,
        hover_pointer: &mut bool,
    ) -> f32 {
        let link_check = LinkCheck {
            valid_links: extra.valid_links,
            doc_dir: extra.doc_path.and_then(|p| p.parent()),
        };
        match &block.kind {
            BlockKind::Empty => {
                let h = (font_size * 0.95).max(16.0);
                let rect =
                    Rect::from_min_size(Pos2::new(col_left, screen_y), Vec2::new(col_width, h));
                if block_active {
                    if editor_focused && palette.bg_active_block != Color32::TRANSPARENT {
                        painter.rect_filled(
                            rect.expand2(Vec2::new(8.0, 0.0)),
                            CornerRadius::same(5),
                            palette.bg_active_block,
                        );
                    }
                    let crect = Rect::from_min_size(
                        Pos2::new(col_left, screen_y + 2.0),
                        Vec2::new(2.0, (h - 4.0).max(font_size * 1.15)),
                    );
                    *cursor_rect_out = Some(crect);
                }
                visual_rows.push(VisualRow::Text {
                    rect,
                    byte_start: block.byte_start,
                    byte_end: block.byte_end,
                    pieces: Vec::new(),
                });
                h
            }
            BlockKind::HorizontalRule if live_preview && !block_active => {
                let h = 28.0;
                let rect =
                    Rect::from_min_size(Pos2::new(col_left, screen_y), Vec2::new(col_width, h));
                let mid_y = rect.center().y;
                painter.line_segment(
                    [
                        Pos2::new(col_left, mid_y),
                        Pos2::new(col_left + col_width, mid_y),
                    ],
                    Stroke::new(1.0, palette.border_strong),
                );
                visual_rows.push(VisualRow::MathBlockCard {
                    rect,
                    block_byte_start: block.byte_start,
                    block_byte_end: block.byte_end,
                    inner_cursor_byte: block.byte_start,
                    link_hits: Vec::new(),
                });
                h
            }
            BlockKind::Frontmatter { entries, closed } => {
                if live_preview && !block_active && *closed {
                    let card_top = screen_y + 4.0;
                    let pad_x = 14.0;
                    let pad_y = 8.0;
                    let header_h = 24.0;
                    let row_h = (font_size * 1.40 + 4.0).max(20.0);
                    let rows_h = (entries.len().max(1) as f32) * row_h;
                    let card_h = header_h + rows_h + pad_y;
                    let rect = Rect::from_min_size(
                        Pos2::new(col_left, card_top),
                        Vec2::new(col_width, card_h),
                    );
                    painter.rect_filled(rect, CornerRadius::same(8), palette.bg_quote);
                    painter.rect_stroke(
                        rect,
                        CornerRadius::same(8),
                        Stroke::new(1.0, palette.border_subtle),
                        StrokeKind::Inside,
                    );
                    painter.text(
                        Pos2::new(col_left + pad_x, card_top + 13.0),
                        Align2::LEFT_CENTER,
                        "属性",
                        editor_fonts.bold((font_size * 0.78).max(10.5)),
                        palette.text_muted,
                    );
                    painter.line_segment(
                        [
                            Pos2::new(col_left + pad_x, card_top + header_h),
                            Pos2::new(col_left + col_width - pad_x, card_top + header_h),
                        ],
                        Stroke::new(1.0, palette.border_subtle),
                    );
                    let key_w = (col_width * 0.28).clamp(80.0, 180.0);
                    let mut ry = card_top + header_h + 4.0;
                    if entries.is_empty() {
                        painter.text(
                            Pos2::new(col_left + pad_x, ry + row_h * 0.5),
                            Align2::LEFT_CENTER,
                            "(空 Frontmatter)",
                            editor_fonts.regular((font_size * 0.86).max(11.0)),
                            palette.text_muted,
                        );
                    } else {
                        for (k, v) in entries {
                            let val_clip = Rect::from_min_max(
                                Pos2::new(col_left + pad_x + key_w, ry),
                                Pos2::new(col_left + col_width - pad_x, ry + row_h),
                            );
                            painter.text(
                                Pos2::new(col_left + pad_x, ry + row_h * 0.5),
                                Align2::LEFT_CENTER,
                                k,
                                editor_fonts.regular((font_size * 0.86).max(11.0)),
                                palette.text_muted,
                            );
                            painter.with_clip_rect(val_clip).text(
                                Pos2::new(col_left + pad_x + key_w, ry + row_h * 0.5),
                                Align2::LEFT_CENTER,
                                v,
                                editor_fonts.regular((font_size * 0.88).max(11.5)),
                                palette.text_secondary,
                            );
                            ry += row_h;
                        }
                    }
                    visual_rows.push(VisualRow::MathBlockCard {
                        rect,
                        block_byte_start: block.byte_start,
                        block_byte_end: block.byte_end,
                        inner_cursor_byte: block.byte_start,
                        link_hits: Vec::new(),
                    });
                    card_h + 12.0
                } else {
                    self.paint_source_frontmatter(
                        ui,
                        painter,
                        doc,
                        block,
                        col_left,
                        screen_y,
                        col_width,
                        font_size,
                        selection,
                        palette,
                        visual_rows,
                        cursor_rect_out,
                    )
                }
            }
            BlockKind::MathBlock { tex, closed } => {
                if live_preview && !block_active && *closed {
                    self.paint_collapsed_math_block(
                        ui,
                        painter,
                        block,
                        tex,
                        col_left,
                        screen_y,
                        col_width,
                        font_size,
                        math_renderer,
                        macros,
                        palette,
                        dpr,
                        visual_rows,
                        hover_pointer,
                    )
                } else {
                    self.paint_source_math_block(
                        ui,
                        painter,
                        doc,
                        block,
                        tex,
                        *closed,
                        live_preview,
                        col_left,
                        screen_y,
                        col_width,
                        font_size,
                        selection,
                        math_renderer,
                        macros,
                        palette,
                        dpr,
                        visual_rows,
                        cursor_rect_out,
                    )
                }
            }
            BlockKind::CodeBlock { lang, closed } => {
                if live_preview && !block_active && *closed && is_mermaid_lang(lang) {
                    self.paint_mermaid_block(
                        ui,
                        painter,
                        doc,
                        block,
                        col_left,
                        screen_y,
                        col_width,
                        palette,
                        visual_rows,
                        hover_pointer,
                    )
                } else {
                    self.paint_code_block(
                        ui,
                        painter,
                        doc,
                        block,
                        lang,
                        col_left,
                        screen_y,
                        col_width,
                        font_size,
                        selection,
                        palette,
                        visual_rows,
                        card_buttons,
                        cursor_rect_out,
                    )
                }
            }
            BlockKind::Callout {
                callout_type,
                title,
                fold,
            } => {
                if live_preview && !block_active {
                    self.paint_collapsed_callout(
                        ui,
                        painter,
                        doc,
                        block,
                        callout_type,
                        title,
                        *fold,
                        col_left,
                        screen_y,
                        col_width,
                        font_size,
                        editor_fonts,
                        math_renderer,
                        macros,
                        palette,
                        dpr,
                        link_check,
                        extra.media.as_deref_mut(),
                        extra.doc_path,
                        extra.vault_root,
                        visual_rows,
                        card_buttons,
                        hover_pointer,
                    )
                } else {
                    self.paint_source_callout(
                        ui,
                        painter,
                        doc,
                        block,
                        callout_type,
                        col_left,
                        screen_y,
                        col_width,
                        font_size,
                        editor_fonts,
                        selection,
                        palette,
                        visual_rows,
                        cursor_rect_out,
                    )
                }
            }
            BlockKind::Embed {
                target,
                alt,
                width,
                page,
                is_wiki,
            } => {
                if live_preview && !block_active {
                    self.paint_embed_block(
                        ui,
                        painter,
                        block,
                        target,
                        alt,
                        *width,
                        *page,
                        *is_wiki,
                        col_left,
                        screen_y,
                        col_width,
                        font_size,
                        palette,
                        extra,
                        visual_rows,
                        card_buttons,
                        hover_pointer,
                    )
                } else {
                    self.paint_inline_block(
                        ui,
                        painter,
                        doc,
                        block,
                        col_left,
                        screen_y + 2.0,
                        col_width,
                        font_size,
                        editor_fonts,
                        false,
                        palette.text_secondary,
                        live_preview,
                        block_active,
                        0,
                        selection,
                        math_renderer,
                        macros,
                        palette,
                        dpr,
                        link_check,
                        extra.media.as_deref_mut(),
                        extra.doc_path,
                        extra.vault_root,
                        visual_rows,
                        cursor_rect_out,
                    ) + 6.0
                }
            }
            BlockKind::Table {
                headers,
                alignments,
                rows,
            } => {
                if live_preview && !block_active {
                    self.paint_collapsed_table(
                        ui,
                        painter,
                        block,
                        headers,
                        alignments,
                        rows,
                        col_left,
                        screen_y,
                        col_width,
                        font_size,
                        editor_fonts,
                        math_renderer,
                        macros,
                        palette,
                        dpr,
                        link_check,
                        extra.media.as_deref_mut(),
                        extra.doc_path,
                        extra.vault_root,
                        visual_rows,
                        hover_pointer,
                    )
                } else {
                    self.paint_source_table(
                        ui,
                        painter,
                        doc,
                        block,
                        headers,
                        alignments,
                        rows,
                        live_preview,
                        col_left,
                        screen_y,
                        col_width,
                        font_size,
                        editor_fonts,
                        selection,
                        math_renderer,
                        macros,
                        palette,
                        dpr,
                        link_check,
                        extra.media.as_deref_mut(),
                        extra.doc_path,
                        extra.vault_root,
                        visual_rows,
                        cursor_rect_out,
                    )
                }
            }
            BlockKind::Heading { level, marker_len } => {
                let scale = match level {
                    1 => 1.78,
                    2 => 1.42,
                    3 => 1.22,
                    4 => 1.10,
                    _ => 1.0,
                };
                let h_font = font_size * scale;
                let top_space = match level {
                    1 => 18.0,
                    2 => 16.0,
                    3 => 12.0,
                    _ => 8.0,
                };
                let bot_space = if *level <= 2 { 10.0 } else { 5.0 };

                if block_active && editor_focused {
                    // Subtle heading level tag in left gutter
                    painter.text(
                        Pos2::new(col_left - 10.0, screen_y + top_space + h_font * 0.55),
                        Align2::RIGHT_CENTER,
                        format!("H{level}"),
                        FontId::monospace(10.5),
                        palette.text_muted,
                    );
                } else if live_preview {
                    // Hoverable heading anchor copy handle `#` in left gutter
                    let anchor_rect = Rect::from_center_size(
                        Pos2::new(col_left - 18.0, screen_y + top_space + h_font * 0.55),
                        Vec2::splat(20.0),
                    );
                    let row_hover_rect = Rect::from_min_size(
                        Pos2::new(col_left - 34.0, screen_y + top_space - 2.0),
                        Vec2::new(col_width + 38.0, h_font * 1.45),
                    );
                    let hovered = ui
                        .input(|i| i.pointer.hover_pos())
                        .is_some_and(|p| row_hover_rect.contains(p));
                    if hovered {
                        let raw_h = doc.slice_string(block.byte_start, block.byte_end);
                        let title = raw_h.get(*marker_len..).unwrap_or(&raw_h).trim().to_string();
                        if !title.is_empty() {
                            if anchor_rect.contains(
                                ui.input(|i| i.pointer.hover_pos().unwrap_or(Pos2::new(-1.0, -1.0))),
                            ) {
                                painter.rect_filled(anchor_rect, CornerRadius::same(4), palette.accent_soft);
                                *hover_pointer = true;
                            }
                            painter.text(
                                anchor_rect.center(),
                                Align2::CENTER_CENTER,
                                "#",
                                FontId::monospace(12.0),
                                palette.accent,
                            );
                            card_buttons.push(CardButtonHit {
                                rect: anchor_rect,
                                action: CardButtonAction::CopyHeadingAnchor { anchor: title },
                            });
                        }
                    }
                }

                let h = self.paint_inline_block(
                    ui,
                    painter,
                    doc,
                    block,
                    col_left,
                    screen_y + top_space,
                    col_width,
                    h_font,
                    editor_fonts,
                    true,
                    palette.heading,
                    live_preview,
                    block_active,
                    *marker_len,
                    selection,
                    math_renderer,
                    macros,
                    palette,
                    dpr,
                    link_check,
                    extra.media.as_deref_mut(),
                    extra.doc_path,
                    extra.vault_root,
                    visual_rows,
                    cursor_rect_out,
                );
                if *level == 1 && live_preview {
                    let rule_y = screen_y + top_space + h + 5.0;
                    painter.line_segment(
                        [
                            Pos2::new(col_left, rule_y),
                            Pos2::new(col_left + col_width, rule_y),
                        ],
                        Stroke::new(1.0, palette.border),
                    );
                }
                top_space + h + bot_space
            }
            BlockKind::Quote { marker_len } => {
                let pad_y = 6.0;
                let indent = 18.0;
                let bg_slot = painter.add(egui::Shape::Noop);
                let h = self.paint_inline_block(
                    ui,
                    painter,
                    doc,
                    block,
                    col_left + indent,
                    screen_y + pad_y,
                    (col_width - indent - 12.0).max(120.0),
                    font_size,
                    editor_fonts,
                    false,
                    palette.text_secondary,
                    live_preview,
                    block_active,
                    *marker_len,
                    selection,
                    math_renderer,
                    macros,
                    palette,
                    dpr,
                    link_check,
                    extra.media.as_deref_mut(),
                    extra.doc_path,
                    extra.vault_root,
                    visual_rows,
                    cursor_rect_out,
                );
                let card_rect = Rect::from_min_size(
                    Pos2::new(col_left, screen_y + 1.0),
                    Vec2::new(col_width, h + pad_y * 2.0 - 2.0),
                );
                painter.set(
                    bg_slot,
                    egui::Shape::rect_filled(card_rect, CornerRadius::same(6), palette.bg_quote),
                );
                let bar_rect = Rect::from_min_size(
                    Pos2::new(col_left, screen_y + 2.0),
                    Vec2::new(3.5, h + pad_y * 2.0 - 4.0),
                );
                painter.rect_filled(bar_rect, CornerRadius::same(2), palette.quote_bar);
                h + pad_y * 2.0 + 6.0
            }
            BlockKind::FootnoteDef { label, marker_len } => {
                let fn_font = (font_size * 0.90).max(11.5);
                let tag = format!("[{label}]");
                let marker_pad = if live_preview && !block_active {
                    let badge_y = screen_y + 2.0 + fn_font * 0.72;
                    let galley = ui.fonts_mut(|f| {
                        f.layout_no_wrap(tag.clone(), editor_fonts.bold(fn_font * 0.92), palette.accent)
                    });
                    let bw = galley.size().x.max(20.0);
                    let bh = galley.size().y.max(16.0);
                    let brect = Rect::from_min_size(
                        Pos2::new(col_left, badge_y - bh * 0.5),
                        Vec2::new(bw + 4.0, bh),
                    );
                    painter.galley(Pos2::new(brect.left() + 2.0, brect.top()), galley, palette.accent);
                    card_buttons.push(CardButtonHit {
                        rect: brect.expand(2.0),
                        action: CardButtonAction::JumpFootnote {
                            label: label.clone(),
                            to_def: false,
                        },
                    });
                    bw + 12.0
                } else {
                    0.0
                };
                let prefix_hide = if live_preview && !block_active {
                    *marker_len
                } else {
                    0
                };
                let h = self.paint_inline_block(
                    ui,
                    painter,
                    doc,
                    block,
                    col_left + marker_pad,
                    screen_y + 2.0,
                    (col_width - marker_pad).max(120.0),
                    fn_font,
                    editor_fonts,
                    false,
                    palette.text_secondary,
                    live_preview,
                    block_active,
                    prefix_hide,
                    selection,
                    math_renderer,
                    macros,
                    palette,
                    dpr,
                    link_check,
                    extra.media.as_deref_mut(),
                    extra.doc_path,
                    extra.vault_root,
                    visual_rows,
                    cursor_rect_out,
                );
                h + 6.0
            }
            BlockKind::ListItem {
                indent,
                marker_len,
                ordered,
                task,
            } => {
                let extra_indent = (*indent as f32) * 11.0;
                let marker_pad = if live_preview && !block_active {
                    let bullet_x = col_left + extra_indent + 8.0;
                    let bullet_y = screen_y + 3.0 + font_size * 0.65;
                    if let Some(checked) = task {
                        let sz = (font_size * 0.90).clamp(13.0, 17.0);
                        let brect = Rect::from_center_size(
                            Pos2::new(col_left + extra_indent + sz * 0.5 + 1.0, bullet_y),
                            Vec2::splat(sz),
                        );
                        paint_task_checkbox(painter, brect, *checked, palette.accent, palette.text_muted);
                        card_buttons.push(CardButtonHit {
                            rect: brect.expand(4.0),
                            action: CardButtonAction::ToggleTaskItem {
                                block_start: block.byte_start,
                            },
                        });
                        sz + 10.0
                    } else if *ordered {
                        let line_raw = doc.slice_string(block.byte_start, block.byte_end);
                        let m = &line_raw[*indent..(*indent + *marker_len).min(line_raw.len())];
                        painter.text(
                            Pos2::new(col_left + extra_indent + 2.0, bullet_y),
                            Align2::LEFT_CENTER,
                            m.trim(),
                            editor_fonts.regular(font_size * 0.92),
                            palette.text_muted,
                        );
                        28.0
                    } else {
                        painter.circle_filled(
                            Pos2::new(bullet_x, bullet_y),
                            2.6,
                            palette.text_muted,
                        );
                        22.0
                    }
                } else {
                    0.0
                };
                let prefix_hide = if live_preview && !block_active {
                    *indent + *marker_len
                } else {
                    0
                };
                let base_color = if live_preview && !block_active && *task == Some(true) {
                    palette.text_muted
                } else {
                    palette.text_primary
                };
                let h = self.paint_inline_block(
                    ui,
                    painter,
                    doc,
                    block,
                    col_left + extra_indent + marker_pad,
                    screen_y + 2.0,
                    (col_width - extra_indent - marker_pad).max(120.0),
                    font_size,
                    editor_fonts,
                    false,
                    base_color,
                    live_preview,
                    block_active,
                    prefix_hide,
                    selection,
                    math_renderer,
                    macros,
                    palette,
                    dpr,
                    link_check,
                    extra.media.as_deref_mut(),
                    extra.doc_path,
                    extra.vault_root,
                    visual_rows,
                    cursor_rect_out,
                );
                h + 6.0
            }
            BlockKind::Paragraph | BlockKind::HorizontalRule => {
                let bg_slot =
                    if block_active && editor_focused && palette.bg_active_block != Color32::TRANSPARENT {
                        Some(painter.add(egui::Shape::Noop))
                    } else {
                        None
                    };
                let h = self.paint_inline_block(
                    ui,
                    painter,
                    doc,
                    block,
                    col_left,
                    screen_y + 2.0,
                    col_width,
                    font_size,
                    editor_fonts,
                    false,
                    palette.text_primary,
                    live_preview,
                    block_active,
                    0,
                    selection,
                    math_renderer,
                    macros,
                    palette,
                    dpr,
                    link_check,
                    extra.media.as_deref_mut(),
                    extra.doc_path,
                    extra.vault_root,
                    visual_rows,
                    cursor_rect_out,
                );
                if let Some(slot) = bg_slot {
                    let bg_rect = Rect::from_min_size(
                        Pos2::new(col_left - 8.0, screen_y),
                        Vec2::new(col_width + 16.0, h + 4.0),
                    );
                    painter.set(
                        slot,
                        egui::Shape::rect_filled(
                            bg_rect,
                            CornerRadius::same(6),
                            palette.bg_active_block,
                        ),
                    );
                }
                h + 7.0
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_collapsed_math_block(
        &self,
        ui: &Ui,
        painter: &Painter,
        block: &Block,
        tex: &str,
        col_left: f32,
        screen_y: f32,
        col_width: f32,
        font_size: f32,
        math_renderer: &mut MathRenderer,
        macros: &MacroRegistry,
        palette: &ThemePalette,
        dpr: f32,
        visual_rows: &mut Vec<VisualRow>,
        hover_pointer: &mut bool,
    ) -> f32 {
        let math_font = font_size * 1.24;
        let v_margin = 16.0;
        let inner_cursor = (block.byte_start + 3).min(block.byte_end);

        match math_renderer.get_or_render(
            ui.ctx(),
            tex,
            macros,
            math_font,
            true,
            palette.math_ink,
            dpr,
        ) {
            Ok(rendered) => {
                let pad_y = 22.0;
                let card_h = (rendered.height_pt + pad_y * 2.0).max(64.0);
                let card_rect = Rect::from_min_size(
                    Pos2::new(col_left, screen_y + v_margin * 0.5),
                    Vec2::new(col_width, card_h),
                );
                let pointer_pos = ui.input(|i| i.pointer.hover_pos());
                let hovered = pointer_pos.is_some_and(|p| card_rect.contains(p));

                // Minimalist Obsidian-style math block:
                // transparent background, delicate hairline rounded frame & `</>` edit icon on hover.
                if hovered {
                    *hover_pointer = true;
                    painter.rect_stroke(
                        card_rect,
                        CornerRadius::same(6),
                        Stroke::new(1.0, palette.border_strong),
                        StrokeKind::Inside,
                    );
                    painter.rect_stroke(
                        card_rect,
                        CornerRadius::same(6),
                        Stroke::new(1.0, palette.border.gamma_multiply(0.35)),
                        StrokeKind::Outside,
                    );

                    let btn_rect = Rect::from_center_size(
                        Pos2::new(card_rect.right() - 18.0, card_rect.top() + 16.0),
                        Vec2::splat(22.0),
                    );
                    let btn_hovered = pointer_pos.is_some_and(|p| btn_rect.contains(p));
                    if btn_hovered {
                        painter.rect_filled(btn_rect, CornerRadius::same(5), palette.bg_tab_hover);
                    }
                    let icon_rect = Rect::from_center_size(btn_rect.center(), Vec2::splat(13.5));
                    paint_icon(
                        painter,
                        icon_rect,
                        Icon::CodeSource,
                        if btn_hovered {
                            palette.text_primary
                        } else {
                            palette.text_secondary
                        },
                    );
                }

                let max_w = (col_width - 36.0).max(100.0);
                let scale = if rendered.width_pt > max_w {
                    max_w / rendered.width_pt
                } else {
                    1.0
                };
                let draw_w = rendered.width_pt * scale;
                let draw_h = rendered.height_pt * scale;
                let img_rect =
                    Rect::from_center_size(card_rect.center(), Vec2::new(draw_w, draw_h));
                painter.image(
                    rendered.texture.id(),
                    img_rect,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );

                visual_rows.push(VisualRow::MathBlockCard {
                    rect: card_rect,
                    block_byte_start: block.byte_start,
                    block_byte_end: block.byte_end,
                    inner_cursor_byte: inner_cursor,
                    link_hits: Vec::new(),
                });
                card_h + v_margin
            }
            Err(err_msg) => {
                let card_h = 44.0;
                let card_rect = Rect::from_min_size(
                    Pos2::new(col_left, screen_y + v_margin * 0.5),
                    Vec2::new(col_width, card_h),
                );
                painter.rect_stroke(
                    card_rect,
                    CornerRadius::same(6),
                    Stroke::new(1.0, palette.danger.gamma_multiply(0.45)),
                    StrokeKind::Inside,
                );
                painter.text(
                    Pos2::new(card_rect.left() + 14.0, card_rect.center().y),
                    Align2::LEFT_CENTER,
                    format!("公式渲染失败（点击编辑）: {err_msg}"),
                    FontId::proportional(12.5),
                    palette.danger,
                );
                visual_rows.push(VisualRow::MathBlockCard {
                    rect: card_rect,
                    block_byte_start: block.byte_start,
                    block_byte_end: block.byte_end,
                    inner_cursor_byte: inner_cursor,
                    link_hits: Vec::new(),
                });
                card_h + v_margin
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_source_math_block(
        &self,
        ui: &Ui,
        painter: &Painter,
        doc: &Document,
        block: &Block,
        tex: &str,
        _closed: bool,
        live_preview: bool,
        col_left: f32,
        screen_y: f32,
        col_width: f32,
        font_size: f32,
        selection: Option<(usize, usize)>,
        math_renderer: &mut MathRenderer,
        macros: &MacroRegistry,
        palette: &ThemePalette,
        dpr: f32,
        visual_rows: &mut Vec<VisualRow>,
        cursor_rect_out: &mut Option<Rect>,
    ) -> f32 {
        // Ultra-minimalist Obsidian-style math edit mode:
        // raw `$$ ... $$` lines directly on the canvas (no card, no border, no badges),
        // followed by a cleanly centered borderless live preview directly underneath.
        let top_space = 4.0;
        let mono_size = (font_size * 0.94).max(12.5);
        let line_h = mono_size * 1.56;

        let preview_result = if live_preview && !tex.trim().is_empty() {
            Some(
                math_renderer
                    .get_or_render(
                        ui.ctx(),
                        tex,
                        macros,
                        font_size * 1.24,
                        true,
                        palette.math_ink,
                        dpr,
                    )
                    .map(|r| (r.texture.id(), r.width_pt, r.height_pt))
                    .map_err(|e| e.to_string()),
            )
        } else {
            None
        };

        let mut cur_y = screen_y + top_space;
        for line_idx in block.start_line..block.end_line {
            let line_start = doc.rope.line_to_byte(line_idx);
            let raw_line = doc.rope.line(line_idx).to_string();
            let line_text = raw_line.strip_suffix('\n').unwrap_or(&raw_line);
            let line_end = line_start + line_text.len();

            let (display_text, preedit_rel, preedit_len) =
                self.inject_preedit(line_text, line_start, line_end, doc.cursor_byte);

            let mut job = build_latex_highlight_job(
                &display_text,
                mono_size,
                palette,
                preedit_rel,
                preedit_len,
                self.ime_preedit
                    .as_ref()
                    .and_then(|p| p.active_range_chars.clone()),
            );
            job.wrap.max_width = col_width;

            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let row_h = galley.size().y.max(line_h);
            let text_pos = Pos2::new(col_left, cur_y);
            let row_rect = Rect::from_min_size(text_pos, Vec2::new(col_width, row_h));

            if let Some((sel_s, sel_e)) = selection {
                paint_selection_in_galley(
                    painter,
                    &galley,
                    text_pos,
                    line_start,
                    line_end,
                    sel_s,
                    sel_e,
                    preedit_rel,
                    preedit_len,
                    None,
                    palette.bg_selection,
                );
            }

            painter.galley(text_pos, Arc::clone(&galley), palette.text_primary);

            if doc.cursor_byte >= line_start && doc.cursor_byte <= line_end {
                let rel_in_display = doc.cursor_byte - line_start + preedit_len;
                let char_idx = display_text[..rel_in_display.min(display_text.len())]
                    .chars()
                    .count();
                let crect = caret_rect_in_galley(&galley, text_pos, char_idx, mono_size * 1.25);
                *cursor_rect_out = Some(crect);
            }

            visual_rows.push(VisualRow::Text {
                rect: row_rect,
                byte_start: line_start,
                byte_end: line_end,
                pieces: vec![RowPiece::TextRun {
                    rect: row_rect,
                    byte_start: line_start,
                    byte_end: line_end,
                    galley,
                    preedit_rel_byte: preedit_rel,
                    preedit_len,
                    raw_text_len: line_text.len(),
                    collapsed_map: None,
                }],
            });

            cur_y += row_h;
        }

        // Borderless live rendered preview floating cleanly underneath `$$`
        if let Some(res) = preview_result {
            match res {
                Ok((tex_id, rw, rh)) => {
                    let preview_top = cur_y + 12.0;
                    let max_w = (col_width - 24.0).max(100.0);
                    let scale = if rw > max_w { max_w / rw } else { 1.0 };
                    let draw_w = rw * scale;
                    let draw_h = rh * scale;
                    let img_rect = Rect::from_center_size(
                        Pos2::new(col_left + col_width * 0.5, preview_top + draw_h * 0.5),
                        Vec2::new(draw_w, draw_h),
                    );
                    painter.image(
                        tex_id,
                        img_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    cur_y = preview_top + draw_h + 14.0;
                }
                Err(err) => {
                    painter.text(
                        Pos2::new(col_left, cur_y + 8.0),
                        Align2::LEFT_TOP,
                        format!("预览提示: {err}"),
                        FontId::proportional(11.5),
                        palette.text_muted,
                    );
                    cur_y += 28.0;
                }
            }
        } else {
            cur_y += 6.0;
        }

        (cur_y - screen_y).max(line_h)
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_mermaid_block(
        &self,
        _ui: &Ui,
        painter: &Painter,
        doc: &Document,
        block: &Block,
        col_left: f32,
        screen_y: f32,
        col_width: f32,
        palette: &ThemePalette,
        visual_rows: &mut Vec<VisualRow>,
        hover_pointer: &mut bool,
    ) -> f32 {
        let mut src_lines = Vec::new();
        for li in (block.start_line + 1)..block.end_line {
            if li + 1 == block.end_line {
                let raw = doc.rope.line(li).to_string();
                if raw.trim_start().starts_with("```") {
                    break;
                }
            }
            let raw = doc.rope.line(li).to_string();
            src_lines.push(raw.strip_suffix('\n').unwrap_or(&raw).to_string());
        }
        let code = src_lines.join("\n");
        let pad_x = 18.0;
        let pad_y = 26.0;
        let inner_w = (col_width - pad_x * 2.0).max(160.0);
        let diagram = layout_mermaid(&code, inner_w, palette);
        let draw_scale = if diagram.width > inner_w && diagram.width > 1.0 {
            (inner_w / diagram.width).clamp(0.45, 1.0)
        } else {
            1.0
        };
        let draw_w = diagram.width * draw_scale;
        let draw_h = diagram.height * draw_scale;
        let card_h = (draw_h + pad_y + 14.0).max(72.0);
        let card_rect = Rect::from_min_size(
            Pos2::new(col_left, screen_y + 5.0),
            Vec2::new(col_width, card_h),
        );
        let hovered = painter
            .ctx()
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| card_rect.contains(p));
        if hovered {
            *hover_pointer = true;
        }
        painter.rect_filled(card_rect, CornerRadius::same(9), palette.bg_code);
        painter.rect_stroke(
            card_rect,
            CornerRadius::same(9),
            Stroke::new(
                1.0,
                if hovered {
                    palette.border_strong
                } else {
                    palette.border
                },
            ),
            StrokeKind::Inside,
        );

        let badge = Rect::from_min_size(
            Pos2::new(card_rect.right() - 72.0, card_rect.top() + 8.0),
            Vec2::new(62.0, 18.0),
        );
        painter.rect_filled(badge, CornerRadius::same(5), palette.bg_elevated);
        painter.text(
            badge.center(),
            Align2::CENTER_CENTER,
            "Mermaid",
            FontId::monospace(10.0),
            palette.text_muted,
        );

        if let Some(err) = &diagram.error {
            painter.text(
                card_rect.center() + Vec2::new(0.0, 6.0),
                Align2::CENTER_CENTER,
                err,
                FontId::proportional(12.5),
                palette.text_secondary,
            );
        } else {
            let ox = card_rect.left() + (card_rect.width() - draw_w) * 0.5;
            let oy = card_rect.top() + pad_y;
            paint_diagram_egui(painter, &diagram, Pos2::new(ox, oy), inner_w);
        }

        let inner_cursor = doc
            .rope
            .line_to_byte((block.start_line + 1).min(doc.len_lines().saturating_sub(1)));
        visual_rows.push(VisualRow::MathBlockCard {
            rect: card_rect,
            block_byte_start: block.byte_start,
            block_byte_end: block.byte_end,
            inner_cursor_byte: inner_cursor,
            link_hits: Vec::new(),
        });
        card_h + 14.0
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_collapsed_callout(
        &self,
        ui: &Ui,
        painter: &Painter,
        doc: &Document,
        block: &Block,
        callout_type: &str,
        title: &str,
        fold: CalloutFold,
        col_left: f32,
        screen_y: f32,
        col_width: f32,
        font_size: f32,
        editor_fonts: &EditorFonts,
        math_renderer: &mut MathRenderer,
        macros: &MacroRegistry,
        palette: &ThemePalette,
        dpr: f32,
        link_check: LinkCheck<'_>,
        mut media: Option<&mut MediaRenderer>,
        doc_path: Option<&Path>,
        vault_root: Option<&Path>,
        visual_rows: &mut Vec<VisualRow>,
        card_buttons: &mut Vec<CardButtonHit>,
        hover_pointer: &mut bool,
    ) -> f32 {
        let style = palette.callout_style(callout_type);
        let display_title = if title.is_empty() {
            style.default_title.clone()
        } else {
            format!("{} · {title}", style.default_title)
        };
        let default_collapsed = fold == CalloutFold::Closed;
        let is_collapsed = fold != CalloutFold::None
            && self
                .callout_fold_overrides
                .get(&block.hash)
                .copied()
                .unwrap_or(default_collapsed);

        let header_h = 34.0;
        let inner_pad_x = 16.0;
        let inner_w = (col_width - inner_pad_x * 2.0 - 4.0).max(120.0);
        let bg_slot = painter.add(egui::Shape::Noop);
        let hdr_slot = painter.add(egui::Shape::Noop);
        let card_top = screen_y + 4.0;

        let mut cur_y = card_top + header_h;
        let mut link_hits = Vec::new();
        let code_theme = palette.code_theme();

        if !is_collapsed {
            cur_y += 6.0;
            let body_items = parse_callout_body(doc, block);
            for item in body_items {
                match item {
                    CalloutBodyItem::Spacer => {
                        cur_y += (font_size * 0.48).max(7.0);
                    }
                    CalloutBodyItem::Paragraph(text) => {
                        let spans = parse_inlines(&text, 0);
                        let tpos = Pos2::new(col_left + inner_pad_x + 2.0, cur_y);
                        let has_media_or_math = spans.iter().any(|s| {
                            matches!(s.kind, InlineSpanKind::Math { .. })
                                || matches!(&s.kind, InlineSpanKind::Image { target, .. } if media.is_some() && is_image_target(target))
                        });
                        if has_media_or_math {
                            cur_y += paint_callout_math_paragraph(
                                ui,
                                painter,
                                &text,
                                &spans,
                                tpos.x,
                                cur_y,
                                inner_w,
                                font_size * 0.96,
                                editor_fonts,
                                palette,
                                math_renderer,
                                macros,
                                dpr,
                                link_check,
                                media.as_deref_mut(),
                                doc_path,
                                vault_root,
                                &mut link_hits,
                            );
                        } else {
                            let (mut job, cmap) = build_inline_rich_job(
                                &text,
                                &spans,
                                0,
                                font_size * 0.96,
                                editor_fonts,
                                false,
                                palette.text_primary,
                                palette,
                                0,
                                usize::MAX,
                                None,
                                None,
                                0,
                                None,
                                link_check,
                            );
                            job.wrap.max_width = inner_w;
                            let galley = ui.fonts_mut(|f| f.layout_job(job));
                            let h = galley.size().y.max(font_size * 1.45);
                            collect_galley_link_hits(
                                &galley,
                                tpos,
                                inner_w,
                                &spans,
                                0,
                                text.len(),
                                cmap.as_deref(),
                                |_| true,
                                &mut link_hits,
                            );
                            painter.galley(tpos, galley, palette.text_primary);
                            cur_y += h + 3.0;
                        }
                    }
                    CalloutBodyItem::ListItem { ordered, marker, text, task } => {
                        let tx = col_left + inner_pad_x + 18.0;
                        let mw = (inner_w - 18.0).max(80.0);
                        if let Some(checked) = task {
                            let sz = (font_size * 0.84).clamp(12.0, 15.0);
                            let brect = Rect::from_center_size(
                                Pos2::new(col_left + inner_pad_x + sz * 0.5 + 1.0, cur_y + font_size * 0.62),
                                Vec2::splat(sz),
                            );
                            paint_task_checkbox(painter, brect, checked, style.accent, palette.text_muted);
                        } else if ordered {
                            painter.text(
                                Pos2::new(col_left + inner_pad_x + 2.0, cur_y + font_size * 0.62),
                                Align2::LEFT_CENTER,
                                &marker,
                                editor_fonts.bold(font_size * 0.90),
                                style.accent,
                            );
                        } else {
                            painter.circle_filled(
                                Pos2::new(col_left + inner_pad_x + 8.0, cur_y + font_size * 0.62),
                                2.6,
                                style.accent,
                            );
                        }
                        let item_color = if task == Some(true) {
                            palette.text_muted
                        } else {
                            palette.text_primary
                        };
                        let spans = parse_inlines(&text, 0);
                        let has_media_or_math = spans.iter().any(|s| {
                            matches!(s.kind, InlineSpanKind::Math { .. })
                                || matches!(&s.kind, InlineSpanKind::Image { target, .. } if media.is_some() && is_image_target(target))
                        });
                        if has_media_or_math {
                            cur_y += paint_callout_math_paragraph(
                                ui,
                                painter,
                                &text,
                                &spans,
                                tx,
                                cur_y,
                                mw,
                                font_size * 0.96,
                                editor_fonts,
                                palette,
                                math_renderer,
                                macros,
                                dpr,
                                link_check,
                                media.as_deref_mut(),
                                doc_path,
                                vault_root,
                                &mut link_hits,
                            );
                        } else {
                            let (mut job, cmap) = build_inline_rich_job(
                                &text,
                                &spans,
                                0,
                                font_size * 0.96,
                                editor_fonts,
                                false,
                                item_color,
                                palette,
                                0,
                                usize::MAX,
                                None,
                                None,
                                0,
                                None,
                                link_check,
                            );
                            job.wrap.max_width = mw;
                            let galley = ui.fonts_mut(|f| f.layout_job(job));
                            let tpos = Pos2::new(tx, cur_y);
                            collect_galley_link_hits(
                                &galley,
                                tpos,
                                mw,
                                &spans,
                                0,
                                text.len(),
                                cmap.as_deref(),
                                |_| true,
                                &mut link_hits,
                            );
                            let h = galley.size().y.max(font_size * 1.45);
                            painter.galley(tpos, galley, item_color);
                            cur_y += h + 3.0;
                        }
                    }
                    CalloutBodyItem::MathBlock(tex) => {
                        match math_renderer.get_or_render(
                            ui.ctx(),
                            &tex,
                            macros,
                            font_size * 1.08,
                            true,
                            palette.math_ink,
                            dpr,
                        ) {
                            Ok(rendered) => {
                                let max_mw = (inner_w - 12.0).max(60.0);
                                let s = if rendered.width_pt > max_mw && rendered.width_pt > 1.0 {
                                    max_mw / rendered.width_pt
                                } else {
                                    1.0
                                };
                                let ds = Vec2::new(rendered.width_pt * s, rendered.height_pt * s);
                                let mx = col_left + inner_pad_x + (inner_w - ds.x) * 0.5;
                                let img_rect = Rect::from_min_size(Pos2::new(mx, cur_y + 4.0), ds);
                                painter.image(
                                    rendered.texture.id(),
                                    img_rect,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                                cur_y += ds.y + 10.0;
                            }
                            Err(err) => {
                                painter.text(
                                    Pos2::new(col_left + inner_pad_x + 4.0, cur_y + 10.0),
                                    Align2::LEFT_CENTER,
                                    format!("LaTeX 错误: {err}"),
                                    FontId::monospace(11.0),
                                    palette.danger,
                                );
                                cur_y += 22.0;
                            }
                        }
                    }
                    CalloutBodyItem::CodeBlock { lang, code } => {
                        let hl = highlight_code_lines(&code, &lang);
                        let lines: Vec<&str> = code.split('\n').collect();
                        let mono_sz = (font_size * 0.84).max(11.0);
                        let lh = mono_sz * 1.45;
                        let box_h = lines.len().max(1) as f32 * lh + 14.0;
                        let bx = Rect::from_min_size(
                            Pos2::new(col_left + inner_pad_x, cur_y + 2.0),
                            Vec2::new(inner_w, box_h),
                        );
                        painter.rect_filled(bx, CornerRadius::same(6), palette.bg_code);
                        painter.rect_stroke(bx, CornerRadius::same(6), Stroke::new(1.0, palette.border), StrokeKind::Inside);
                        let mut ly = bx.top() + 7.0;
                        for (ri, ls) in lines.iter().enumerate() {
                            let mut job = LayoutJob::default();
                            job.wrap.max_width = inner_w - 16.0;
                            let spans = hl.get(ri).map(|v| v.as_slice()).unwrap_or(&[]);
                            append_highlighted_line(&mut job, ls, spans, mono_sz, &code_theme, None, 0, None, palette);
                            let g = ui.fonts_mut(|f| f.layout_job(job));
                            painter.galley(Pos2::new(bx.left() + 8.0, ly), g, code_theme.plain);
                            ly += lh;
                        }
                        cur_y += box_h + 6.0;
                    }
                }
            }
            cur_y += if style.is_proof { 14.0 } else { 8.0 };
        }

        let card_h = (cur_y - card_top).max(header_h);
        let card_rect = Rect::from_min_size(Pos2::new(col_left, card_top), Vec2::new(col_width, card_h));
        painter.set(
            bg_slot,
            egui::Shape::rect_filled(card_rect, CornerRadius::same(8), style.bg),
        );
        let hdr_rect = Rect::from_min_size(Pos2::new(col_left, card_top), Vec2::new(col_width, header_h));
        let hdr_cr = if is_collapsed {
            CornerRadius::same(8)
        } else {
            CornerRadius { nw: 8, ne: 8, sw: 0, se: 0 }
        };
        painter.set(hdr_slot, egui::Shape::rect_filled(hdr_rect, hdr_cr, style.header_bg));
        painter.rect_stroke(card_rect, CornerRadius::same(8), Stroke::new(1.0, style.border), StrokeKind::Inside);
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(col_left, card_top + 1.0), Vec2::new(3.5, card_h - 2.0)),
            CornerRadius::same(2),
            style.accent,
        );

        let icon = match style.canonical {
            "definition" | "axiom" => Icon::Book,
            "theorem" | "lemma" | "corollary" | "proposition" => Icon::Sigma,
            "proof" => Icon::Check,
            "example" | "tip" => Icon::Lightbulb,
            "warning" | "exercise" | "question" => Icon::Warning,
            "danger" => Icon::Flame,
            "quote" => Icon::Quote,
            _ => Icon::Info,
        };
        paint_icon(
            painter,
            Rect::from_center_size(Pos2::new(col_left + 18.0, hdr_rect.center().y), Vec2::splat(14.0)),
            icon,
            style.accent,
        );
        painter.text(
            Pos2::new(col_left + 32.0, hdr_rect.center().y),
            Align2::LEFT_CENTER,
            &display_title,
            editor_fonts.bold(font_size * 0.96),
            style.accent,
        );

        if fold != CalloutFold::None {
            let chev_rect = Rect::from_center_size(
                Pos2::new(card_rect.right() - 18.0, hdr_rect.center().y),
                Vec2::splat(22.0),
            );
            paint_icon(
                painter,
                Rect::from_center_size(chev_rect.center(), Vec2::splat(12.0)),
                if is_collapsed { Icon::ChevronRight } else { Icon::ChevronDown },
                style.accent,
            );
            card_buttons.push(CardButtonHit {
                rect: chev_rect,
                action: CardButtonAction::ToggleCalloutFold {
                    hash: block.hash,
                    default_collapsed,
                },
            });
        }

        if style.is_proof && !is_collapsed {
            painter.text(
                Pos2::new(card_rect.right() - 14.0, card_rect.bottom() - 12.0),
                Align2::RIGHT_CENTER,
                "∎",
                FontId::proportional(font_size * 0.95),
                style.accent,
            );
        }

        if ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| link_hits.iter().any(|lh| lh.rect.contains(p)))
        {
            *hover_pointer = true;
        }

        visual_rows.push(VisualRow::MathBlockCard {
            rect: card_rect,
            block_byte_start: block.byte_start,
            block_byte_end: block.byte_end,
            inner_cursor_byte: block.byte_start,
            link_hits,
        });

        card_h + 12.0
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_source_callout(
        &self,
        ui: &Ui,
        painter: &Painter,
        doc: &Document,
        block: &Block,
        callout_type: &str,
        col_left: f32,
        screen_y: f32,
        col_width: f32,
        font_size: f32,
        editor_fonts: &EditorFonts,
        selection: Option<(usize, usize)>,
        palette: &ThemePalette,
        visual_rows: &mut Vec<VisualRow>,
        cursor_rect_out: &mut Option<Rect>,
    ) -> f32 {
        let style = palette.callout_style(callout_type);
        let pad_x = 14.0;
        let pad_y = 8.0;
        let inner_w = (col_width - pad_x * 2.0).max(80.0);
        let line_h = (font_size * 1.54).max(20.0);
        let bg_slot = painter.add(egui::Shape::Noop);
        let card_top = screen_y + 3.0;
        let mut cur_y = card_top + pad_y;

        for li in block.start_line..block.end_line {
            let ls = doc.rope.line_to_byte(li);
            let raw = doc.rope.line(li).to_string();
            let text = raw.strip_suffix('\n').unwrap_or(&raw);
            let le = ls + text.len();
            let (display_text, preedit_rel, preedit_len) =
                self.inject_preedit(text, ls, le, doc.cursor_byte);

            let base_col = if li == block.start_line {
                style.accent
            } else {
                palette.text_primary
            };
            let mut job = LayoutJob::default();
            job.wrap.max_width = inner_w;
            append_text_with_preedit(
                &mut job,
                &display_text,
                editor_fonts.regular(font_size * 0.96),
                base_col,
                palette,
                preedit_rel,
                preedit_len,
                self.ime_preedit.as_ref().and_then(|p| p.active_range_chars.clone()),
            );
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let rh = galley.size().y.max(line_h);
            let tpos = Pos2::new(col_left + pad_x, cur_y);
            let row_rect = Rect::from_min_size(tpos, Vec2::new(inner_w, rh));
            if let Some((ss, se)) = selection {
                paint_selection_in_galley(
                    painter,
                    &galley,
                    tpos,
                    ls,
                    le,
                    ss,
                    se,
                    preedit_rel,
                    preedit_len,
                    None,
                    palette.bg_selection,
                );
            }
            painter.galley(tpos, Arc::clone(&galley), base_col);
            if doc.cursor_byte >= ls && doc.cursor_byte <= le {
                let rel = doc.cursor_byte - ls + preedit_len;
                let ci = display_text[..rel.min(display_text.len())].chars().count();
                *cursor_rect_out = Some(caret_rect_in_galley(&galley, tpos, ci, font_size * 1.2));
            }
            visual_rows.push(VisualRow::Text {
                rect: row_rect,
                byte_start: ls,
                byte_end: le,
                pieces: vec![RowPiece::TextRun {
                    rect: row_rect,
                    byte_start: ls,
                    byte_end: le,
                    galley,
                    preedit_rel_byte: preedit_rel,
                    preedit_len,
                    raw_text_len: text.len(),
                    collapsed_map: None,
                }],
            });
            cur_y += rh;
        }

        let card_h = (cur_y - card_top + pad_y).max(36.0);
        let card_rect = Rect::from_min_size(Pos2::new(col_left, card_top), Vec2::new(col_width, card_h));
        painter.set(bg_slot, egui::Shape::rect_filled(card_rect, CornerRadius::same(8), style.bg));
        painter.rect_stroke(card_rect, CornerRadius::same(8), Stroke::new(1.0, style.border), StrokeKind::Inside);
        painter.rect_filled(
            Rect::from_min_size(Pos2::new(col_left, card_top + 1.0), Vec2::new(3.5, card_h - 2.0)),
            CornerRadius::same(2),
            style.accent,
        );
        card_h + 10.0
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_source_frontmatter(
        &self,
        ui: &Ui,
        painter: &Painter,
        doc: &Document,
        block: &Block,
        col_left: f32,
        screen_y: f32,
        col_width: f32,
        font_size: f32,
        selection: Option<(usize, usize)>,
        palette: &ThemePalette,
        visual_rows: &mut Vec<VisualRow>,
        cursor_rect_out: &mut Option<Rect>,
    ) -> f32 {
        let pad_x = 14.0;
        let pad_y = 8.0;
        let inner_w = (col_width - pad_x * 2.0).max(80.0);
        let mono_sz = (font_size * 0.90).max(11.5);
        let line_h = (mono_sz * 1.56).max(19.0);
        let bg_slot = painter.add(egui::Shape::Noop);
        let card_top = screen_y + 3.0;
        let mut cur_y = card_top + pad_y;

        for li in block.start_line..block.end_line {
            let ls = doc.rope.line_to_byte(li);
            let raw = doc.rope.line(li).to_string();
            let text = raw.strip_suffix('\n').unwrap_or(&raw);
            let le = ls + text.len();
            let (display_text, preedit_rel, preedit_len) =
                self.inject_preedit(text, ls, le, doc.cursor_byte);

            let t_trim = text.trim();
            let base_col = if t_trim == "---" || t_trim == "..." {
                palette.text_muted
            } else {
                palette.text_secondary
            };
            let mut job = LayoutJob::default();
            job.wrap.max_width = inner_w;
            append_text_with_preedit(
                &mut job,
                &display_text,
                FontId::monospace(mono_sz),
                base_col,
                palette,
                preedit_rel,
                preedit_len,
                self.ime_preedit.as_ref().and_then(|p| p.active_range_chars.clone()),
            );
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let rh = galley.size().y.max(line_h);
            let tpos = Pos2::new(col_left + pad_x, cur_y);
            let row_rect = Rect::from_min_size(tpos, Vec2::new(inner_w, rh));
            if let Some((ss, se)) = selection {
                paint_selection_in_galley(
                    painter,
                    &galley,
                    tpos,
                    ls,
                    le,
                    ss,
                    se,
                    preedit_rel,
                    preedit_len,
                    None,
                    palette.bg_selection,
                );
            }
            painter.galley(tpos, Arc::clone(&galley), base_col);
            if doc.cursor_byte >= ls && doc.cursor_byte <= le {
                let rel = doc.cursor_byte - ls + preedit_len;
                let ci = display_text[..rel.min(display_text.len())].chars().count();
                *cursor_rect_out = Some(caret_rect_in_galley(&galley, tpos, ci, mono_sz * 1.25));
            }
            visual_rows.push(VisualRow::Text {
                rect: row_rect,
                byte_start: ls,
                byte_end: le,
                pieces: vec![RowPiece::TextRun {
                    rect: row_rect,
                    byte_start: ls,
                    byte_end: le,
                    galley,
                    preedit_rel_byte: preedit_rel,
                    preedit_len,
                    raw_text_len: text.len(),
                    collapsed_map: None,
                }],
            });
            cur_y += rh;
        }

        let card_h = (cur_y - card_top + pad_y).max(36.0);
        let card_rect = Rect::from_min_size(Pos2::new(col_left, card_top), Vec2::new(col_width, card_h));
        painter.set(bg_slot, egui::Shape::rect_filled(card_rect, CornerRadius::same(8), palette.bg_quote));
        painter.rect_stroke(card_rect, CornerRadius::same(8), Stroke::new(1.0, palette.border_subtle), StrokeKind::Inside);
        card_h + 10.0
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_embed_block(
        &self,
        ui: &Ui,
        painter: &Painter,
        block: &Block,
        target: &str,
        alt: &str,
        width_opt: Option<f32>,
        page_opt: Option<usize>,
        is_wiki: bool,
        col_left: f32,
        screen_y: f32,
        col_width: f32,
        font_size: f32,
        palette: &ThemePalette,
        extra: &mut EditorExtra<'_>,
        visual_rows: &mut Vec<VisualRow>,
        card_buttons: &mut Vec<CardButtonHit>,
        hover_pointer: &mut bool,
    ) -> f32 {
        let resolved = if let Some(media) = extra.media.as_deref_mut() {
            media.resolve_embed_path_cached(target, extra.doc_path, extra.vault_root)
        } else {
            resolve_embed_path(target, extra.doc_path, extra.vault_root)
        };
        let Some(path) = resolved else {
            let h = 42.0;
            let rect = Rect::from_min_size(Pos2::new(col_left, screen_y + 4.0), Vec2::new(col_width, h));
            painter.rect_filled(rect, CornerRadius::same(7), palette.bg_code);
            painter.rect_stroke(rect, CornerRadius::same(7), Stroke::new(1.0, palette.danger.gamma_multiply(0.5)), StrokeKind::Inside);
            painter.text(
                rect.left_center() + Vec2::new(14.0, 0.0),
                Align2::LEFT_CENTER,
                format!("⚠  未找到嵌入文件: {target}"),
                FontId::proportional(12.5),
                palette.danger,
            );
            visual_rows.push(VisualRow::MathBlockCard {
                rect,
                block_byte_start: block.byte_start,
                block_byte_end: block.byte_end,
                inner_cursor_byte: block.byte_start,
                link_hits: Vec::new(),
            });
            return h + 10.0;
        };

        let target_w = width_opt.map(|w| w.clamp(64.0, col_width)).unwrap_or(col_width);

        // 1. Embedded Image
        if is_image_path(&path) {
            let Some(media) = extra.media.as_deref_mut() else {
                return 40.0;
            };
            match media.get_image_async(ui.ctx(), &path) {
                ImageSnapshot::Ready {
                    texture: tex,
                    size_px: px_sz,
                } => {
                    let nat_w = px_sz.x.max(1.0);
                    let aspect = (px_sz.y / nat_w).clamp(0.1, 6.0);
                    let draw_w = nat_w.min(target_w);
                    let draw_h = (draw_w * aspect).min(680.0);
                    let final_w = if (draw_w * aspect) > 680.0 { draw_h / aspect } else { draw_w };
                    let caption = if !alt.is_empty() {
                        alt.to_string()
                    } else {
                        path.file_name().and_then(|s| s.to_str()).unwrap_or("").to_string()
                    };
                    let cap_h = if caption.is_empty() { 0.0 } else { 22.0 };
                    let total_h = draw_h + cap_h + 10.0;
                    let card_rect = Rect::from_min_size(Pos2::new(col_left, screen_y + 4.0), Vec2::new(col_width, total_h));
                    let ix = col_left + (col_width - final_w) * 0.5;
                    let img_rect = Rect::from_min_size(Pos2::new(ix, screen_y + 8.0), Vec2::new(final_w, draw_h));
                    painter.rect_filled(img_rect, CornerRadius::same(6), palette.bg_code);
                    painter.image(
                        tex.id(),
                        img_rect,
                        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    painter.rect_stroke(img_rect, CornerRadius::same(6), Stroke::new(1.0, palette.border), StrokeKind::Inside);
                    if !caption.is_empty() {
                        painter.text(
                            Pos2::new(col_left + col_width * 0.5, img_rect.bottom() + 12.0),
                            Align2::CENTER_CENTER,
                            caption,
                            FontId::proportional(11.5),
                            palette.text_muted,
                        );
                    }
                    visual_rows.push(VisualRow::MathBlockCard {
                        rect: card_rect,
                        block_byte_start: block.byte_start,
                        block_byte_end: block.byte_end,
                        inner_cursor_byte: block.byte_start,
                        link_hits: Vec::new(),
                    });
                    return total_h + 10.0;
                }
                ImageSnapshot::Loading => {
                    let h = 120.0;
                    let rect = Rect::from_min_size(Pos2::new(col_left, screen_y + 4.0), Vec2::new(col_width, h));
                    painter.rect_filled(rect, CornerRadius::same(7), palette.bg_code);
                    painter.rect_stroke(rect, CornerRadius::same(7), Stroke::new(1.0, palette.border), StrokeKind::Inside);
                    painter.text(rect.center(), Align2::CENTER_CENTER, "正在加载图片…", FontId::proportional(12.0), palette.text_muted);
                    visual_rows.push(VisualRow::MathBlockCard { rect, block_byte_start: block.byte_start, block_byte_end: block.byte_end, inner_cursor_byte: block.byte_start, link_hits: Vec::new() });
                    return h + 10.0;
                }
                ImageSnapshot::Failed(e) => {
                    let h = 40.0;
                    let rect = Rect::from_min_size(Pos2::new(col_left, screen_y + 4.0), Vec2::new(col_width, h));
                    painter.rect_filled(rect, CornerRadius::same(7), palette.bg_code);
                    painter.text(rect.left_center() + Vec2::new(12.0, 0.0), Align2::LEFT_CENTER, format!("图片加载失败: {e}"), FontId::proportional(12.0), palette.danger);
                    visual_rows.push(VisualRow::MathBlockCard { rect, block_byte_start: block.byte_start, block_byte_end: block.byte_end, inner_cursor_byte: block.byte_start, link_hits: Vec::new() });
                    return h + 10.0;
                }
            }
        }

        // 2. Embedded PDF Page
        if is_pdf_path(&path) {
            let Some(media) = extra.media.as_deref_mut() else {
                return 48.0;
            };
            let default_p0 = page_opt.unwrap_or(1).saturating_sub(1);
            let cur_p0 = extra
                .doc_path
                .map(|dp| media.embed_page_override(dp, block.byte_start, default_p0))
                .unwrap_or(default_p0);
            let dark_inv = extra
                .doc_path
                .map(|dp| media.embed_invert_override(dp, block.byte_start, palette.dark))
                .unwrap_or(palette.dark);
            let dpr = ui.ctx().pixels_per_point();
            let draw_w = target_w.min(col_width - 24.0).max(200.0);
            let snap = media.get_pdf_embed(ui.ctx(), &path, cur_p0, (draw_w * dpr) as u32, dark_inv);

            let header_h = 32.0;
            let aspect = (snap.size_px.y / snap.size_px.x.max(1.0)).clamp(0.3, 2.2);
            let page_h = (draw_w * aspect).clamp(180.0, 620.0);
            let page_w = (page_h / aspect).min(draw_w);
            let card_h = header_h + page_h + 18.0;
            let card_rect = Rect::from_min_size(Pos2::new(col_left, screen_y + 4.0), Vec2::new(col_width, card_h));

            painter.rect_filled(card_rect, CornerRadius::same(9), palette.bg_code);
            painter.rect_stroke(card_rect, CornerRadius::same(9), Stroke::new(1.0, palette.border), StrokeKind::Inside);
            let hdr_rect = Rect::from_min_size(card_rect.min, Vec2::new(col_width, header_h));
            painter.rect_filled(hdr_rect, CornerRadius { nw: 9, ne: 9, sw: 0, se: 0 }, palette.bg_elevated);
            painter.line_segment([hdr_rect.left_bottom(), hdr_rect.right_bottom()], Stroke::new(1.0, palette.border));

            paint_icon(painter, Rect::from_center_size(Pos2::new(hdr_rect.left() + 16.0, hdr_rect.center().y), Vec2::splat(13.0)), Icon::Pdf, palette.danger);
            let fname = path.file_name().and_then(|s| s.to_str()).unwrap_or("PDF");
            let clip_title = Rect::from_min_max(Pos2::new(hdr_rect.left() + 28.0, hdr_rect.top()), Pos2::new(hdr_rect.right() - 210.0, hdr_rect.bottom()));
            painter.with_clip_rect(clip_title).text(
                Pos2::new(hdr_rect.left() + 28.0, hdr_rect.center().y),
                Align2::LEFT_CENTER,
                fname,
                FontId::proportional(11.5),
                palette.text_primary,
            );

            // Right header controls: Open PDF, Invert, Prev / Page / Next
            let mut rx = hdr_rect.right() - 8.0;
            let open_r = Rect::from_min_size(Pos2::new(rx - 52.0, hdr_rect.top() + 6.0), Vec2::new(52.0, 20.0));
            painter.rect_filled(open_r, CornerRadius::same(5), palette.accent_soft);
            painter.text(open_r.center(), Align2::CENTER_CENTER, "打开", FontId::proportional(10.5), palette.accent);
            let (clean_pdf_target, _) = parse_page_fragment(target);
            card_buttons.push(CardButtonHit {
                rect: open_r,
                action: CardButtonAction::OpenLink {
                    target: format!("{clean_pdf_target}#page={}", cur_p0 + 1),
                    is_wikilink: is_wiki,
                },
            });
            rx = open_r.left() - 6.0;

            let inv_r = Rect::from_min_size(Pos2::new(rx - 22.0, hdr_rect.top() + 6.0), Vec2::new(22.0, 20.0));
            painter.rect_filled(inv_r, CornerRadius::same(5), if dark_inv { palette.accent_soft } else { palette.bg_input });
            paint_icon(painter, Rect::from_center_size(inv_r.center(), Vec2::splat(11.0)), if dark_inv { Icon::Moon } else { Icon::Sun }, palette.text_secondary);
            card_buttons.push(CardButtonHit {
                rect: inv_r,
                action: CardButtonAction::ToggleEmbedPdfInvert { block_start: block.byte_start, current: dark_inv },
            });
            rx = inv_r.left() - 8.0;

            let next_r = Rect::from_min_size(Pos2::new(rx - 20.0, hdr_rect.top() + 6.0), Vec2::new(20.0, 20.0));
            painter.rect_filled(next_r, CornerRadius::same(5), palette.bg_input);
            paint_icon(painter, Rect::from_center_size(next_r.center(), Vec2::splat(10.0)), Icon::ChevronRight, palette.text_secondary);
            let next_p = if snap.total_pages > 0 { (cur_p0 + 1).min(snap.total_pages - 1) } else { cur_p0 + 1 };
            card_buttons.push(CardButtonHit {
                rect: next_r,
                action: CardButtonAction::SetEmbedPdfPage { block_start: block.byte_start, page_0: next_p },
            });
            rx = next_r.left() - 4.0;

            let pg_lbl = if snap.total_pages > 0 {
                format!("{}/{}", cur_p0 + 1, snap.total_pages)
            } else {
                format!("p.{}", cur_p0 + 1)
            };
            let pg_w = (pg_lbl.len() as f32 * 6.8 + 10.0).max(34.0);
            painter.text(Pos2::new(rx - pg_w * 0.5, hdr_rect.center().y), Align2::CENTER_CENTER, pg_lbl, FontId::monospace(10.5), palette.text_secondary);
            rx -= pg_w + 4.0;

            let prev_r = Rect::from_min_size(Pos2::new(rx - 20.0, hdr_rect.top() + 6.0), Vec2::new(20.0, 20.0));
            painter.rect_filled(prev_r, CornerRadius::same(5), palette.bg_input);
            paint_icon(painter, Rect::from_center_size(prev_r.center(), Vec2::splat(10.0)), Icon::ChevronLeft, palette.text_secondary);
            card_buttons.push(CardButtonHit {
                rect: prev_r,
                action: CardButtonAction::SetEmbedPdfPage { block_start: block.byte_start, page_0: cur_p0.saturating_sub(1) },
            });

            let px_x = col_left + (col_width - page_w) * 0.5;
            let page_rect = Rect::from_min_size(Pos2::new(px_x, hdr_rect.bottom() + 9.0), Vec2::new(page_w, page_h));
            if let Some(tex) = snap.texture {
                painter.image(tex.id(), page_rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                painter.rect_stroke(page_rect, CornerRadius::same(3), Stroke::new(1.0, palette.border_strong), StrokeKind::Inside);
            } else if let Some(err) = snap.error {
                painter.rect_filled(page_rect, CornerRadius::same(4), palette.bg_elevated);
                painter.text(page_rect.center(), Align2::CENTER_CENTER, err, FontId::proportional(12.0), palette.danger);
            } else {
                painter.rect_filled(page_rect, CornerRadius::same(4), palette.bg_elevated);
                painter.text(page_rect.center(), Align2::CENTER_CENTER, "正在渲染 PDF 页面…", FontId::proportional(12.0), palette.text_muted);
            }

            visual_rows.push(VisualRow::MathBlockCard {
                rect: card_rect,
                block_byte_start: block.byte_start,
                block_byte_end: block.byte_end,
                inner_cursor_byte: block.byte_start,
                link_hits: Vec::new(),
            });
            return card_h + 12.0;
        }

        // 3. Embedded Markdown note transclusion (`![[note]]` / `![[note#heading]]`)
        if is_markdown_path(&path) {
            let Some(media) = extra.media.as_deref_mut() else {
                return 36.0;
            };
            let anchor = target.split_once('#').map(|(_, f)| f);
            let Some((title, lines)) = media.get_note_transclusion(&path, anchor) else {
                return 36.0;
            };
            let header_h = 28.0;
            let lh = font_size * 1.48;
            let body_h = lines.len().max(1) as f32 * lh + 14.0;
            let card_h = header_h + body_h;
            let card_rect = Rect::from_min_size(Pos2::new(col_left, screen_y + 4.0), Vec2::new(col_width, card_h));
            painter.rect_filled(card_rect, CornerRadius::same(8), palette.bg_quote);
            painter.rect_stroke(card_rect, CornerRadius::same(8), Stroke::new(1.0, palette.border), StrokeKind::Inside);
            painter.rect_filled(Rect::from_min_size(card_rect.min, Vec2::new(3.0, card_h)), CornerRadius::same(2), palette.link);
            painter.text(
                Pos2::new(card_rect.left() + 14.0, card_rect.top() + header_h * 0.52),
                Align2::LEFT_CENTER,
                title,
                FontId::proportional(12.0),
                palette.link,
            );
            let open_r = Rect::from_min_size(Pos2::new(card_rect.right() - 56.0, card_rect.top() + 5.0), Vec2::new(48.0, 18.0));
            painter.rect_filled(open_r, CornerRadius::same(4), palette.accent_soft);
            painter.text(open_r.center(), Align2::CENTER_CENTER, "打开", FontId::proportional(10.0), palette.accent);
            card_buttons.push(CardButtonHit {
                rect: open_r,
                action: CardButtonAction::OpenLink { target: target.to_string(), is_wikilink: is_wiki },
            });
            let mut ly = card_rect.top() + header_h + 4.0;
            for l in lines {
                let clip = Rect::from_min_max(Pos2::new(card_rect.left() + 14.0, ly), Pos2::new(card_rect.right() - 12.0, ly + lh));
                painter.with_clip_rect(clip).text(
                    Pos2::new(card_rect.left() + 14.0, ly + lh * 0.5),
                    Align2::LEFT_CENTER,
                    l,
                    FontId::proportional((font_size * 0.90).max(11.5)),
                    palette.text_secondary,
                );
                ly += lh;
            }
            if ui.input(|i| i.pointer.hover_pos()).is_some_and(|p| open_r.contains(p)) {
                *hover_pointer = true;
            }
            visual_rows.push(VisualRow::MathBlockCard {
                rect: card_rect,
                block_byte_start: block.byte_start,
                block_byte_end: block.byte_end,
                inner_cursor_byte: block.byte_start,
                link_hits: Vec::new(),
            });
            return card_h + 10.0;
        }

        let h = 38.0;
        let rect = Rect::from_min_size(Pos2::new(col_left, screen_y + 4.0), Vec2::new(col_width, h));
        painter.rect_filled(rect, CornerRadius::same(7), palette.bg_code);
        painter.text(rect.left_center() + Vec2::new(12.0, 0.0), Align2::LEFT_CENTER, format!("附件: {target}"), FontId::proportional(12.0), palette.text_secondary);
        visual_rows.push(VisualRow::MathBlockCard { rect, block_byte_start: block.byte_start, block_byte_end: block.byte_end, inner_cursor_byte: block.byte_start, link_hits: Vec::new() });
        h + 10.0
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_code_block(
        &self,
        ui: &Ui,
        painter: &Painter,
        doc: &Document,
        block: &Block,
        lang: &str,
        col_left: f32,
        screen_y: f32,
        col_width: f32,
        font_size: f32,
        selection: Option<(usize, usize)>,
        palette: &ThemePalette,
        visual_rows: &mut Vec<VisualRow>,
        card_buttons: &mut Vec<CardButtonHit>,
        cursor_rect_out: &mut Option<Rect>,
    ) -> f32 {
        let pad_x = 16.0;
        let pad_y = 12.0;
        let mono_size = (font_size * 0.88).max(11.5);
        let line_h = mono_size * 1.50;
        let inner_w = (col_width - pad_x * 2.0).max(80.0);
        let code_theme = palette.code_theme();

        // Collect interior source text for cross-line syntax highlighting & copy button
        let last_is_close_fence = block.end_line > block.start_line + 1 && {
            let l = doc.rope.line(block.end_line - 1).to_string();
            l.trim_start().starts_with("```")
        };
        let body_start_line = block.start_line + 1;
        let body_end_line = if last_is_close_fence {
            block.end_line - 1
        } else {
            block.end_line
        };
        let mut body_raw_lines: Vec<String> = Vec::new();
        for li in body_start_line..body_end_line {
            let raw = doc.rope.line(li).to_string();
            body_raw_lines.push(raw.strip_suffix('\n').unwrap_or(&raw).to_string());
        }
        let body_joined = body_raw_lines.join("\n");
        let hl_lines = highlight_code_lines(&body_joined, lang);

        struct LaidOutCodeLine {
            line_start: usize,
            line_end: usize,
            raw_len: usize,
            display_text: String,
            preedit_rel: Option<usize>,
            preedit_len: usize,
            galley: Arc<Galley>,
            row_h: f32,
            base_color: Color32,
        }

        let mut laid_out = Vec::with_capacity(block.end_line - block.start_line);
        let mut total_text_h = 0.0f32;
        for line_idx in block.start_line..block.end_line {
            let line_start = doc.rope.line_to_byte(line_idx);
            let raw_line = doc.rope.line(line_idx).to_string();
            let line_text = raw_line.strip_suffix('\n').unwrap_or(&raw_line);
            let line_end = line_start + line_text.len();

            let (display_text, preedit_rel, preedit_len) =
                self.inject_preedit(line_text, line_start, line_end, doc.cursor_byte);

            let mut job = LayoutJob::default();
            job.wrap.max_width = inner_w;
            let is_fence = line_idx == block.start_line
                || (last_is_close_fence && line_idx + 1 == block.end_line);
            let base_color = if is_fence {
                palette.text_muted
            } else {
                code_theme.plain
            };
            if is_fence {
                append_text_with_preedit(
                    &mut job,
                    &display_text,
                    FontId::monospace(mono_size),
                    base_color,
                    palette,
                    preedit_rel,
                    preedit_len,
                    self.ime_preedit
                        .as_ref()
                        .and_then(|p| p.active_range_chars.clone()),
                );
            } else {
                let body_idx = line_idx.saturating_sub(body_start_line);
                let spans = hl_lines.get(body_idx).map(|v| v.as_slice()).unwrap_or(&[]);
                append_highlighted_line(
                    &mut job,
                    &display_text,
                    spans,
                    mono_size,
                    &code_theme,
                    preedit_rel,
                    preedit_len,
                    self.ime_preedit
                        .as_ref()
                        .and_then(|p| p.active_range_chars.clone()),
                    palette,
                );
            }
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let row_h = galley.size().y.max(line_h);
            total_text_h += row_h;
            laid_out.push(LaidOutCodeLine {
                line_start,
                line_end,
                raw_len: line_text.len(),
                display_text,
                preedit_rel,
                preedit_len,
                galley,
                row_h,
                base_color,
            });
        }

        let box_h = total_text_h + pad_y * 2.0;
        let box_rect = Rect::from_min_size(
            Pos2::new(col_left, screen_y + 5.0),
            Vec2::new(col_width, box_h),
        );

        painter.rect_filled(box_rect, CornerRadius::same(8), palette.bg_code);
        painter.rect_stroke(
            box_rect,
            CornerRadius::same(8),
            Stroke::new(1.0, palette.border),
            StrokeKind::Inside,
        );

        // Top-right copy button + language badge
        let recently_copied = self
            .copied_code_block
            .as_ref()
            .is_some_and(|(bs, ts)| *bs == block.byte_start && ts.elapsed().as_secs_f32() < 1.5);
        let copy_w = if recently_copied { 52.0 } else { 40.0 };
        let copy_rect = Rect::from_min_size(
            Pos2::new(box_rect.right() - copy_w - 10.0, box_rect.top() + 8.0),
            Vec2::new(copy_w, 18.0),
        );
        let box_hovered = ui
            .input(|i| i.pointer.hover_pos())
            .is_some_and(|p| box_rect.contains(p));
        if box_hovered || recently_copied {
            painter.rect_filled(
                copy_rect,
                CornerRadius::same(5),
                if recently_copied {
                    palette.accent_soft
                } else {
                    palette.bg_elevated
                },
            );
            painter.text(
                copy_rect.center(),
                Align2::CENTER_CENTER,
                if recently_copied { "已复制" } else { "复制" },
                FontId::proportional(10.0),
                if recently_copied {
                    palette.accent
                } else {
                    palette.text_secondary
                },
            );
            card_buttons.push(CardButtonHit {
                rect: copy_rect,
                action: CardButtonAction::CopyCode {
                    block_start: block.byte_start,
                    code: body_joined.clone(),
                },
            });
        }

        if !lang.is_empty() {
            let bw = (lang.len() as f32 * 6.5 + 16.0).clamp(36.0, 96.0);
            let right_edge = if box_hovered || recently_copied {
                copy_rect.left() - 6.0
            } else {
                box_rect.right() - 10.0
            };
            let badge = Rect::from_min_size(
                Pos2::new(right_edge - bw, box_rect.top() + 8.0),
                Vec2::new(bw, 18.0),
            );
            painter.rect_filled(badge, CornerRadius::same(5), palette.bg_elevated);
            painter.text(
                badge.center(),
                Align2::CENTER_CENTER,
                lang,
                FontId::monospace(10.0),
                palette.text_muted,
            );
        }

        let mut cur_y = box_rect.top() + pad_y;
        for item in laid_out {
            let text_pos = Pos2::new(box_rect.left() + pad_x, cur_y);
            let row_rect = Rect::from_min_size(text_pos, Vec2::new(inner_w, item.row_h));

            if let Some((sel_s, sel_e)) = selection {
                paint_selection_in_galley(
                    painter,
                    &item.galley,
                    text_pos,
                    item.line_start,
                    item.line_end,
                    sel_s,
                    sel_e,
                    item.preedit_rel,
                    item.preedit_len,
                    None,
                    palette.bg_selection,
                );
            }

            painter.galley(text_pos, Arc::clone(&item.galley), item.base_color);

            if doc.cursor_byte >= item.line_start && doc.cursor_byte <= item.line_end {
                let rel = doc.cursor_byte - item.line_start + item.preedit_len;
                let char_idx = item.display_text[..rel.min(item.display_text.len())]
                    .chars()
                    .count();
                let crect = caret_rect_in_galley(&item.galley, text_pos, char_idx, mono_size * 1.25);
                *cursor_rect_out = Some(crect);
            }

            visual_rows.push(VisualRow::Text {
                rect: row_rect,
                byte_start: item.line_start,
                byte_end: item.line_end,
                pieces: vec![RowPiece::TextRun {
                    rect: row_rect,
                    byte_start: item.line_start,
                    byte_end: item.line_end,
                    galley: item.galley,
                    preedit_rel_byte: item.preedit_rel,
                    preedit_len: item.preedit_len,
                    raw_text_len: item.raw_len,
                    collapsed_map: None,
                }],
            });

            cur_y += item.row_h;
        }

        box_h + 14.0
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_collapsed_table(
        &self,
        ui: &Ui,
        painter: &Painter,
        block: &Block,
        headers: &[String],
        alignments: &[TableAlign],
        rows: &[Vec<String>],
        col_left: f32,
        screen_y: f32,
        col_width: f32,
        font_size: f32,
        editor_fonts: &EditorFonts,
        math_renderer: &mut MathRenderer,
        macros: &MacroRegistry,
        palette: &ThemePalette,
        dpr: f32,
        link_check: LinkCheck<'_>,
        media: Option<&mut MediaRenderer>,
        doc_path: Option<&Path>,
        vault_root: Option<&Path>,
        visual_rows: &mut Vec<VisualRow>,
        hover_pointer: &mut bool,
    ) -> f32 {
        let top_gap = 8.0;
        let mut table_link_hits = Vec::new();
        let table_h = paint_rendered_table_box(
            ui,
            painter,
            headers,
            alignments,
            rows,
            col_left,
            screen_y + top_gap,
            col_width,
            font_size,
            editor_fonts,
            math_renderer,
            macros,
            palette,
            dpr,
            link_check,
            media,
            doc_path,
            vault_root,
            true,
            hover_pointer,
            Some(&mut table_link_hits),
        );
        let card_rect = Rect::from_min_size(
            Pos2::new(col_left, screen_y + top_gap),
            Vec2::new(col_width, table_h),
        );
        visual_rows.push(VisualRow::MathBlockCard {
            rect: card_rect,
            block_byte_start: block.byte_start,
            block_byte_end: block.byte_end,
            inner_cursor_byte: block.byte_start,
            link_hits: table_link_hits,
        });
        table_h + top_gap + 10.0
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_source_table(
        &self,
        ui: &Ui,
        painter: &Painter,
        doc: &Document,
        block: &Block,
        headers: &[String],
        alignments: &[TableAlign],
        rows: &[Vec<String>],
        live_preview: bool,
        col_left: f32,
        screen_y: f32,
        col_width: f32,
        font_size: f32,
        editor_fonts: &EditorFonts,
        selection: Option<(usize, usize)>,
        math_renderer: &mut MathRenderer,
        macros: &MacroRegistry,
        palette: &ThemePalette,
        dpr: f32,
        link_check: LinkCheck<'_>,
        media: Option<&mut MediaRenderer>,
        doc_path: Option<&Path>,
        vault_root: Option<&Path>,
        visual_rows: &mut Vec<VisualRow>,
        cursor_rect_out: &mut Option<Rect>,
    ) -> f32 {
        let top_space = 4.0;
        let mono_size = (font_size * 0.90).max(12.0);
        let line_h = mono_size * 1.54;
        let mut cur_y = screen_y + top_space;

        for line_idx in block.start_line..block.end_line {
            let line_start = doc.rope.line_to_byte(line_idx);
            let raw_line = doc.rope.line(line_idx).to_string();
            let line_text = raw_line.strip_suffix('\n').unwrap_or(&raw_line);
            let line_end = line_start + line_text.len();

            let (display_text, preedit_rel, preedit_len) =
                self.inject_preedit(line_text, line_start, line_end, doc.cursor_byte);

            let mut job = build_table_source_job(
                &display_text,
                mono_size,
                palette,
                line_idx == block.start_line + 1,
                preedit_rel,
                preedit_len,
                self.ime_preedit
                    .as_ref()
                    .and_then(|p| p.active_range_chars.clone()),
            );
            job.wrap.max_width = col_width;

            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let row_h = galley.size().y.max(line_h);
            let text_pos = Pos2::new(col_left, cur_y);
            let row_rect = Rect::from_min_size(text_pos, Vec2::new(col_width, row_h));

            if let Some((sel_s, sel_e)) = selection {
                paint_selection_in_galley(
                    painter,
                    &galley,
                    text_pos,
                    line_start,
                    line_end,
                    sel_s,
                    sel_e,
                    preedit_rel,
                    preedit_len,
                    None,
                    palette.bg_selection,
                );
            }

            painter.galley(text_pos, Arc::clone(&galley), palette.text_primary);

            if doc.cursor_byte >= line_start && doc.cursor_byte <= line_end {
                let rel_in_display = doc.cursor_byte - line_start + preedit_len;
                let char_idx = display_text[..rel_in_display.min(display_text.len())]
                    .chars()
                    .count();
                let crect = caret_rect_in_galley(&galley, text_pos, char_idx, mono_size * 1.25);
                *cursor_rect_out = Some(crect);
            }

            visual_rows.push(VisualRow::Text {
                rect: row_rect,
                byte_start: line_start,
                byte_end: line_end,
                pieces: vec![RowPiece::TextRun {
                    rect: row_rect,
                    byte_start: line_start,
                    byte_end: line_end,
                    galley,
                    preedit_rel_byte: preedit_rel,
                    preedit_len,
                    raw_text_len: line_text.len(),
                    collapsed_map: None,
                }],
            });

            cur_y += row_h;
        }

        if live_preview {
            let mut dummy_hover = false;
            let preview_top = cur_y + 10.0;
            let table_h = paint_rendered_table_box(
                ui,
                painter,
                headers,
                alignments,
                rows,
                col_left,
                preview_top,
                col_width,
                font_size,
                editor_fonts,
                math_renderer,
                macros,
                palette,
                dpr,
                link_check,
                media,
                doc_path,
                vault_root,
                false,
                &mut dummy_hover,
                None,
            );
            cur_y = preview_top + table_h + 12.0;
        } else {
            cur_y += 6.0;
        }

        (cur_y - screen_y).max(line_h)
    }

    #[allow(clippy::too_many_arguments)]
    fn paint_inline_block(
        &self,
        ui: &Ui,
        painter: &Painter,
        doc: &Document,
        block: &Block,
        x_start: f32,
        y_start: f32,
        max_width: f32,
        font_size: f32,
        editor_fonts: &EditorFonts,
        base_bold: bool,
        base_color: Color32,
        live_preview: bool,
        block_active: bool,
        prefix_marker_len: usize,
        selection: Option<(usize, usize)>,
        math_renderer: &mut MathRenderer,
        macros: &MacroRegistry,
        palette: &ThemePalette,
        dpr: f32,
        link_check: LinkCheck<'_>,
        mut media: Option<&mut MediaRenderer>,
        doc_path: Option<&Path>,
        vault_root: Option<&Path>,
        visual_rows: &mut Vec<VisualRow>,
        cursor_rect_out: &mut Option<Rect>,
    ) -> f32 {
        let line_text = doc.slice_string(block.byte_start, block.byte_end);
        let line_start = block.byte_start;
        let line_end = block.byte_end;
        let line_h = (font_size * 1.62).max(22.0);
        let base_font = if base_bold {
            editor_fonts.bold(font_size)
        } else {
            editor_fonts.regular(font_size)
        };

        // Pure Source Mode
        if !live_preview {
            let (display_text, preedit_rel, preedit_len) =
                self.inject_preedit(&line_text, line_start, line_end, doc.cursor_byte);
            let mut job = LayoutJob::default();
            job.wrap.max_width = max_width;
            append_text_with_preedit(
                &mut job,
                &display_text,
                editor_fonts.regular(font_size),
                base_color,
                palette,
                preedit_rel,
                preedit_len,
                self.ime_preedit
                    .as_ref()
                    .and_then(|p| p.active_range_chars.clone()),
            );
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let text_pos = Pos2::new(x_start, y_start);
            let h = galley.size().y.max(line_h);
            let row_rect = Rect::from_min_size(text_pos, Vec2::new(max_width, h));

            if let Some((sel_s, sel_e)) = selection {
                paint_selection_in_galley(
                    painter,
                    &galley,
                    text_pos,
                    line_start,
                    line_end,
                    sel_s,
                    sel_e,
                    preedit_rel,
                    preedit_len,
                    None,
                    palette.bg_selection,
                );
            }
            painter.galley(text_pos, Arc::clone(&galley), base_color);

            if doc.cursor_byte >= line_start && doc.cursor_byte <= line_end {
                let rel = doc.cursor_byte - line_start + preedit_len;
                let char_idx = display_text[..rel.min(display_text.len())].chars().count();
                let crect = caret_rect_in_galley(&galley, text_pos, char_idx, font_size * 1.25);
                *cursor_rect_out = Some(crect);
            }
            visual_rows.push(VisualRow::Text {
                rect: row_rect,
                byte_start: line_start,
                byte_end: line_end,
                pieces: vec![RowPiece::TextRun {
                    rect: row_rect,
                    byte_start: line_start,
                    byte_end: line_end,
                    galley,
                    preedit_rel_byte: preedit_rel,
                    preedit_len,
                    raw_text_len: line_text.len(),
                    collapsed_map: None,
                }],
            });
            return h;
        }

        let has_inline_math = block
            .inlines
            .iter()
            .any(|s| matches!(s.kind, InlineSpanKind::Math { .. }));

        let any_rendered_math = block.inlines.iter().any(|s| {
            matches!(s.kind, InlineSpanKind::Math { .. })
                && !span_contains_cursor(
                    line_start + s.start,
                    line_start + s.end,
                    doc.cursor_byte,
                    selection,
                )
        });

        let any_rendered_image = media.is_some()
            && block.inlines.iter().any(|s| match &s.kind {
                InlineSpanKind::Image { target, .. } => {
                    is_image_target(target)
                        && !span_contains_cursor(
                            line_start + s.start,
                            line_start + s.end,
                            doc.cursor_byte,
                            selection,
                        )
                }
                _ => false,
            });

        // Fast path: no rendered inline math or image on this line -> single rich LayoutJob with native wrapping
        if (!has_inline_math || !any_rendered_math) && !any_rendered_image {
            let hide_prefix =
                if !block_active && prefix_marker_len > 0 && prefix_marker_len <= line_text.len() {
                    prefix_marker_len
                } else {
                    0
                };
            let visible_text = &line_text[hide_prefix..];
            let visible_byte_start = line_start + hide_prefix;
            let (display_text, preedit_rel, preedit_len) =
                self.inject_preedit(visible_text, visible_byte_start, line_end, doc.cursor_byte);

            let (mut job, collapsed_map) = build_inline_rich_job(
                &display_text,
                &block.inlines,
                hide_prefix,
                font_size,
                editor_fonts,
                base_bold,
                base_color,
                palette,
                line_start,
                doc.cursor_byte,
                selection,
                preedit_rel,
                preedit_len,
                self.ime_preedit
                    .as_ref()
                    .and_then(|p| p.active_range_chars.clone()),
                link_check,
            );
            job.wrap.max_width = max_width;

            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let text_pos = Pos2::new(x_start, y_start);
            let h = galley.size().y.max(line_h);
            let row_rect = Rect::from_min_size(text_pos, Vec2::new(max_width, h));

            if let Some((sel_s, sel_e)) = selection {
                paint_selection_in_galley(
                    painter,
                    &galley,
                    text_pos,
                    visible_byte_start,
                    line_end,
                    sel_s,
                    sel_e,
                    preedit_rel,
                    preedit_len,
                    collapsed_map.as_deref(),
                    palette.bg_selection,
                );
            }

            painter.galley(text_pos, Arc::clone(&galley), base_color);

            if doc.cursor_byte >= line_start && doc.cursor_byte <= line_end {
                let rel_raw = doc.cursor_byte.saturating_sub(visible_byte_start);
                let g_byte = raw_to_galley_byte(
                    rel_raw,
                    preedit_rel,
                    preedit_len,
                    collapsed_map.as_deref(),
                );
                let gtext = galley.text();
                let char_idx = gtext[..g_byte.min(gtext.len())].chars().count();
                let crect = caret_rect_in_galley(&galley, text_pos, char_idx, font_size * 1.25);
                *cursor_rect_out = Some(crect);
            }

            let mut pieces = vec![RowPiece::TextRun {
                rect: row_rect,
                byte_start: visible_byte_start,
                byte_end: line_end,
                galley: Arc::clone(&galley),
                preedit_rel_byte: preedit_rel,
                preedit_len,
                raw_text_len: visible_text.len(),
                collapsed_map: collapsed_map.clone(),
            }];

            // Add accurate click hitboxes for both Markdown `[label](url)` links and `[[wikilinks]]`
            // whenever the individual link span is collapsed (not being actively edited).
            if preedit_len == 0 {
                let mut link_hits = Vec::new();
                collect_galley_link_hits(
                    &galley,
                    text_pos,
                    max_width,
                    &block.inlines,
                    hide_prefix,
                    visible_text.len(),
                    collapsed_map.as_deref(),
                    |span| {
                        !span_contains_cursor(
                            line_start + span.start,
                            line_start + span.end,
                            doc.cursor_byte,
                            selection,
                        )
                    },
                    &mut link_hits,
                );
                for hit in link_hits {
                    pieces.push(RowPiece::LinkHit {
                        rect: hit.rect,
                        payload: hit.payload,
                    });
                }
            }

            visual_rows.push(VisualRow::Text {
                rect: row_rect,
                byte_start: line_start,
                byte_end: line_end,
                pieces,
            });
            return h;
        }

        // Mixed inline rendering: styled wrappable text tokens + baseline-aligned RaTeX inline math textures
        let hide_prefix =
            if !block_active && prefix_marker_len > 0 && prefix_marker_len <= line_text.len() {
                prefix_marker_len
            } else {
                0
            };

        #[derive(Clone)]
        enum FlowStyle {
            Plain,
            Dim,
            CommentDim,
            Bold,
            Italic,
            BoldItalic,
            Code,
            Strike,
            Highlight,
            Footnote {
                payload: Option<LinkPayload>,
            },
            Link {
                payload: Option<LinkPayload>,
                broken: bool,
            },
            MathSource,
        }

        struct Seg {
            byte_start: usize,
            byte_end: usize,
            kind: SegKind,
        }
        enum SegKind {
            Text { style: FlowStyle },
            MathImg {
                tex_id: TextureId,
                w: f32,
                h: f32,
                ascent: f32,
                inner_start: usize,
                inner_end: usize,
                display_break: bool,
            },
            MathErr {
                msg: String,
                inner_start: usize,
                inner_end: usize,
            },
            EmbeddedImg {
                tex_id: TextureId,
                w: f32,
                h: f32,
                caption: Option<String>,
                inner_start: usize,
                inner_end: usize,
                display_break: bool,
            },
            EmbeddedImgPlaceholder {
                msg: String,
                is_error: bool,
                w: f32,
                h: f32,
                inner_start: usize,
                inner_end: usize,
                display_break: bool,
            },
        }

        let mut segs: Vec<Seg> = Vec::new();
        let push_tokenized = |segs: &mut Vec<Seg>, rel_s: usize, rel_e: usize, style: FlowStyle| {
            if rel_s >= rel_e || rel_e > line_text.len() {
                return;
            }
            let slice = &line_text[rel_s..rel_e];
            for (ts, te) in split_wrappable_tokens(slice) {
                segs.push(Seg {
                    byte_start: line_start + rel_s + ts,
                    byte_end: line_start + rel_s + te,
                    kind: SegKind::Text {
                        style: style.clone(),
                    },
                });
            }
        };

        let mut cursor_rel = hide_prefix;
        for span in &block.inlines {
            if span.start < cursor_rel || span.end > line_text.len() {
                continue;
            }
            if span.start > cursor_rel {
                push_tokenized(&mut segs, cursor_rel, span.start, FlowStyle::Plain);
            }

            let abs_s = line_start + span.start;
            let abs_e = line_start + span.end;
            let active_span = span_contains_cursor(abs_s, abs_e, doc.cursor_byte, selection);

            match &span.kind {
                InlineSpanKind::Math {
                    inner_start,
                    inner_end,
                } => {
                    if active_span {
                        push_tokenized(&mut segs, span.start, span.end, FlowStyle::MathSource);
                    } else {
                        let inner_tex = line_text[*inner_start..*inner_end].trim();
                        match math_renderer.get_or_render(
                            ui.ctx(),
                            inner_tex,
                            macros,
                            font_size * 1.20,
                            false,
                            palette.math_ink,
                            dpr,
                        ) {
                            Ok(rendered) => {
                                let scale = if rendered.width_pt > max_width {
                                    (max_width / rendered.width_pt).max(0.25)
                                } else {
                                    1.0
                                };
                                let is_double_dollar =
                                    line_text[span.start..span.end].starts_with("$$")
                                        && line_text[span.start..span.end].ends_with("$$");
                                let display_break = is_double_dollar
                                    && (rendered.height_pt > font_size * 2.2
                                        || inner_tex.contains(r"\\")
                                        || inner_tex.contains(r"\begin{")
                                        || inner_tex.contains(r"\ba"));
                                segs.push(Seg {
                                    byte_start: abs_s,
                                    byte_end: abs_e,
                                    kind: SegKind::MathImg {
                                        tex_id: rendered.texture.id(),
                                        w: rendered.width_pt * scale,
                                        h: rendered.height_pt * scale,
                                        ascent: rendered.ascent_pt * scale,
                                        inner_start: line_start + *inner_start,
                                        inner_end: line_start + *inner_end,
                                        display_break,
                                    },
                                });
                            }
                            Err(e) => {
                                segs.push(Seg {
                                    byte_start: abs_s,
                                    byte_end: abs_e,
                                    kind: SegKind::MathErr {
                                        msg: format!("$err:{e}$"),
                                        inner_start: line_start + *inner_start,
                                        inner_end: line_start + *inner_end,
                                    },
                                });
                            }
                        }
                    }
                }
                InlineSpanKind::Bold {
                    inner_start,
                    inner_end,
                } => {
                    if active_span {
                        push_tokenized(&mut segs, span.start, *inner_start, FlowStyle::Dim);
                    }
                    push_tokenized(&mut segs, *inner_start, *inner_end, FlowStyle::Bold);
                    if active_span {
                        push_tokenized(&mut segs, *inner_end, span.end, FlowStyle::Dim);
                    }
                }
                InlineSpanKind::Italic {
                    inner_start,
                    inner_end,
                } => {
                    if active_span {
                        push_tokenized(&mut segs, span.start, *inner_start, FlowStyle::Dim);
                    }
                    push_tokenized(&mut segs, *inner_start, *inner_end, FlowStyle::Italic);
                    if active_span {
                        push_tokenized(&mut segs, *inner_end, span.end, FlowStyle::Dim);
                    }
                }
                InlineSpanKind::BoldItalic {
                    inner_start,
                    inner_end,
                } => {
                    if active_span {
                        push_tokenized(&mut segs, span.start, *inner_start, FlowStyle::Dim);
                    }
                    push_tokenized(&mut segs, *inner_start, *inner_end, FlowStyle::BoldItalic);
                    if active_span {
                        push_tokenized(&mut segs, *inner_end, span.end, FlowStyle::Dim);
                    }
                }
                InlineSpanKind::Code {
                    inner_start,
                    inner_end,
                } => {
                    if active_span {
                        push_tokenized(&mut segs, span.start, *inner_start, FlowStyle::Dim);
                    }
                    push_tokenized(&mut segs, *inner_start, *inner_end, FlowStyle::Code);
                    if active_span {
                        push_tokenized(&mut segs, *inner_end, span.end, FlowStyle::Dim);
                    }
                }
                InlineSpanKind::Strikethrough {
                    inner_start,
                    inner_end,
                } => {
                    if active_span {
                        push_tokenized(&mut segs, span.start, *inner_start, FlowStyle::Dim);
                    }
                    push_tokenized(&mut segs, *inner_start, *inner_end, FlowStyle::Strike);
                    if active_span {
                        push_tokenized(&mut segs, *inner_end, span.end, FlowStyle::Dim);
                    }
                }
                InlineSpanKind::Highlight {
                    inner_start,
                    inner_end,
                } => {
                    if active_span {
                        push_tokenized(&mut segs, span.start, *inner_start, FlowStyle::Dim);
                    }
                    push_tokenized(&mut segs, *inner_start, *inner_end, FlowStyle::Highlight);
                    if active_span {
                        push_tokenized(&mut segs, *inner_end, span.end, FlowStyle::Dim);
                    }
                }
                InlineSpanKind::Comment { .. } => {
                    if active_span {
                        push_tokenized(&mut segs, span.start, span.end, FlowStyle::CommentDim);
                    }
                }
                InlineSpanKind::FootnoteRef {
                    label,
                    inner_start,
                    inner_end,
                } => {
                    if active_span {
                        push_tokenized(&mut segs, span.start, span.end, FlowStyle::Dim);
                    } else {
                        let payload = Some(LinkPayload::Footnote {
                            label: label.clone(),
                            to_def: true,
                        });
                        push_tokenized(
                            &mut segs,
                            span.start,
                            span.start + 1,
                            FlowStyle::Footnote {
                                payload: payload.clone(),
                            },
                        );
                        push_tokenized(
                            &mut segs,
                            *inner_start,
                            *inner_end,
                            FlowStyle::Footnote {
                                payload: payload.clone(),
                            },
                        );
                        push_tokenized(
                            &mut segs,
                            span.end - 1,
                            span.end,
                            FlowStyle::Footnote { payload },
                        );
                    }
                }
                InlineSpanKind::Link {
                    label_start,
                    label_end,
                    url,
                } => {
                    let broken = !link_check.is_valid(url);
                    if active_span {
                        push_tokenized(&mut segs, span.start, *label_start, FlowStyle::Dim);
                    }
                    push_tokenized(
                        &mut segs,
                        *label_start,
                        *label_end,
                        FlowStyle::Link {
                            payload: (!active_span).then(|| LinkPayload::Url {
                                target: url.clone(),
                                is_wikilink: false,
                            }),
                            broken,
                        },
                    );
                    if active_span {
                        push_tokenized(&mut segs, *label_end, span.end, FlowStyle::Dim);
                    }
                }
                InlineSpanKind::WikiLink {
                    target,
                    display_start,
                    display_end,
                } => {
                    let broken = !link_check.is_valid(target);
                    if active_span {
                        push_tokenized(&mut segs, span.start, *display_start, FlowStyle::Dim);
                    }
                    push_tokenized(
                        &mut segs,
                        *display_start,
                        *display_end,
                        FlowStyle::Link {
                            payload: (!active_span).then(|| LinkPayload::Url {
                                target: target.clone(),
                                is_wikilink: true,
                            }),
                            broken,
                        },
                    );
                    if active_span {
                        push_tokenized(&mut segs, *display_end, span.end, FlowStyle::Dim);
                    }
                }
                InlineSpanKind::Image {
                    alt_start,
                    alt_end,
                    target,
                    is_wiki,
                    width,
                } => {
                    if active_span {
                        push_tokenized(&mut segs, span.start, span.end, FlowStyle::Dim);
                    } else {
                        let inner_start = (abs_s + 2).min(abs_e);
                        let inner_end = abs_e.saturating_sub(1).max(inner_start);
                        match load_inline_image_state(
                            ui.ctx(),
                            media.as_deref_mut(),
                            target,
                            doc_path,
                            vault_root,
                        ) {
                            InlineImageState::Ready { texture, size_px } => {
                                let (final_w, draw_h, display_break) =
                                    fit_embedded_image_size(size_px, *width, max_width, 680.0);
                                let caption = inline_image_caption(
                                    &line_text,
                                    *alt_start,
                                    *alt_end,
                                    target,
                                    *is_wiki,
                                );
                                segs.push(Seg {
                                    byte_start: abs_s,
                                    byte_end: abs_e,
                                    kind: SegKind::EmbeddedImg {
                                        tex_id: texture.id(),
                                        w: final_w,
                                        h: draw_h,
                                        caption,
                                        inner_start,
                                        inner_end,
                                        display_break,
                                    },
                                });
                            }
                            InlineImageState::Loading => {
                                segs.push(Seg {
                                    byte_start: abs_s,
                                    byte_end: abs_e,
                                    kind: SegKind::EmbeddedImgPlaceholder {
                                        msg: "正在加载图片…".to_string(),
                                        is_error: false,
                                        w: max_width.min(320.0),
                                        h: 96.0,
                                        inner_start,
                                        inner_end,
                                        display_break: true,
                                    },
                                });
                            }
                            InlineImageState::Failed(err) => {
                                segs.push(Seg {
                                    byte_start: abs_s,
                                    byte_end: abs_e,
                                    kind: SegKind::EmbeddedImgPlaceholder {
                                        msg: format!("图片加载失败: {err}"),
                                        is_error: true,
                                        w: max_width,
                                        h: 40.0,
                                        inner_start,
                                        inner_end,
                                        display_break: true,
                                    },
                                });
                            }
                            InlineImageState::Missing => {
                                segs.push(Seg {
                                    byte_start: abs_s,
                                    byte_end: abs_e,
                                    kind: SegKind::EmbeddedImgPlaceholder {
                                        msg: format!("⚠  未找到图片: {target}"),
                                        is_error: true,
                                        w: max_width,
                                        h: 40.0,
                                        inner_start,
                                        inner_end,
                                        display_break: true,
                                    },
                                });
                            }
                            InlineImageState::NotImage => {
                                let broken = !link_check.is_valid(target);
                                let (s, e) = if *alt_end > *alt_start {
                                    (*alt_start, *alt_end)
                                } else {
                                    (span.start, span.end)
                                };
                                push_tokenized(
                                    &mut segs,
                                    s,
                                    e,
                                    FlowStyle::Link {
                                        payload: Some(LinkPayload::Url {
                                            target: target.clone(),
                                            is_wikilink: *is_wiki,
                                        }),
                                        broken,
                                    },
                                );
                            }
                        }
                    }
                }
            }
            cursor_rel = span.end;
        }
        if cursor_rel < line_text.len() {
            push_tokenized(&mut segs, cursor_rel, line_text.len(), FlowStyle::Plain);
        }

        let mut x = x_start;
        let mut row_top = y_start;
        let text_baseline_from_top = font_size * 0.86;
        let mut row_max_ascent = text_baseline_from_top;
        let mut row_max_descent = font_size * 0.38;
        let mut current_row_byte_start = line_start + hide_prefix;
        let mut current_row_byte_end = current_row_byte_start;

        struct PendingDraw {
            piece_x: f32,
            w: f32,
            ascent: f32,
            byte_start: usize,
            byte_end: usize,
            data: PendingData,
        }
        enum PendingData {
            Galley {
                galley: Arc<Galley>,
                display_text: String,
                preedit_rel: Option<usize>,
                preedit_len: usize,
                raw_len: usize,
                is_math_source: bool,
                link_payload: Option<LinkPayload>,
            },
            Img {
                tex_id: TextureId,
                h: f32,
                inner_start: usize,
                inner_end: usize,
            },
            ErrPill {
                msg: String,
                inner_start: usize,
                inner_end: usize,
            },
            EmbeddedImg {
                tex_id: TextureId,
                h: f32,
                caption: Option<String>,
                inner_start: usize,
                inner_end: usize,
                display_break: bool,
            },
            EmbeddedImgPlaceholder {
                msg: String,
                is_error: bool,
                h: f32,
                inner_start: usize,
                inner_end: usize,
            },
        }

        let flush_row = |items: &mut Vec<PendingDraw>,
                         row_top: f32,
                         max_asc: f32,
                         max_desc: f32,
                         row_bs: usize,
                         row_be: usize,
                         visual_rows: &mut Vec<VisualRow>,
                         cursor_rect_out: &mut Option<Rect>|
         -> f32 {
            let row_h = (max_asc + max_desc + 4.0).max(line_h);
            let baseline_y = row_top + max_asc;
            let mut pieces = Vec::new();
            for item in items.drain(..) {
                match item.data {
                    PendingData::Galley {
                        galley,
                        display_text,
                        preedit_rel,
                        preedit_len,
                        raw_len,
                        is_math_source,
                        link_payload,
                    } => {
                        let top_y = baseline_y - text_baseline_from_top;
                        let pos = Pos2::new(item.piece_x, top_y);
                        let rect = Rect::from_min_size(
                            pos,
                            Vec2::new(item.w.max(2.0), galley.size().y.max(font_size * 1.3)),
                        );
                        if is_math_source {
                            painter.rect_filled(
                                rect.expand2(Vec2::new(2.0, 1.0)),
                                CornerRadius::same(4),
                                palette.bg_formula_edit,
                            );
                        }
                        if let Some((sel_s, sel_e)) = selection {
                            paint_selection_in_galley(
                                painter,
                                &galley,
                                pos,
                                item.byte_start,
                                item.byte_end,
                                sel_s,
                                sel_e,
                                preedit_rel,
                                preedit_len,
                                None,
                                palette.bg_selection,
                            );
                        }
                        painter.galley(pos, Arc::clone(&galley), base_color);

                        if doc.cursor_byte >= item.byte_start && doc.cursor_byte <= item.byte_end {
                            let rel = doc.cursor_byte - item.byte_start + preedit_len;
                            let char_idx = display_text[..rel.min(display_text.len())]
                                .chars()
                                .count();
                            let x_off = caret_x_in_galley(&galley, char_idx);
                            *cursor_rect_out = Some(Rect::from_min_size(
                                Pos2::new(pos.x + x_off, pos.y + 1.0),
                                Vec2::new(2.0, font_size * 1.25),
                            ));
                        }
                        if let Some(payload) = link_payload {
                            pieces.push(RowPiece::LinkHit { rect, payload });
                        }
                        pieces.push(RowPiece::TextRun {
                            rect,
                            byte_start: item.byte_start,
                            byte_end: item.byte_end,
                            galley,
                            preedit_rel_byte: preedit_rel,
                            preedit_len,
                            raw_text_len: raw_len,
                            collapsed_map: None,
                        });
                    }
                    PendingData::Img {
                        tex_id,
                        h,
                        inner_start,
                        inner_end,
                    } => {
                        let top_y = baseline_y - item.ascent;
                        let rect = Rect::from_min_size(
                            Pos2::new(item.piece_x, top_y),
                            Vec2::new(item.w, h),
                        );
                        let hovered = ui
                            .input(|i| i.pointer.hover_pos())
                            .is_some_and(|p| rect.contains(p));
                        if hovered {
                            painter.rect_filled(
                                rect.expand2(Vec2::new(3.0, 1.5)),
                                CornerRadius::same(4),
                                palette.bg_formula_hover,
                            );
                        }
                        painter.image(
                            tex_id,
                            rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        pieces.push(RowPiece::MathInline {
                            rect,
                            inner_start,
                            inner_end,
                        });
                    }
                    PendingData::ErrPill {
                        msg,
                        inner_start,
                        inner_end,
                    } => {
                        let top_y = baseline_y - font_size;
                        let rect = Rect::from_min_size(
                            Pos2::new(item.piece_x, top_y),
                            Vec2::new(item.w, font_size * 1.3),
                        );
                        painter.rect_filled(
                            rect,
                            CornerRadius::same(4),
                            palette.danger.gamma_multiply(0.15),
                        );
                        painter.text(
                            Pos2::new(rect.left() + 3.0, rect.center().y),
                            Align2::LEFT_CENTER,
                            &msg,
                            FontId::proportional(font_size * 0.8),
                            palette.danger,
                        );
                        pieces.push(RowPiece::MathInline {
                            rect,
                            inner_start,
                            inner_end,
                        });
                    }
                    PendingData::EmbeddedImg {
                        tex_id,
                        h,
                        caption,
                        inner_start,
                        inner_end,
                        display_break,
                    } => {
                        let top_y = if display_break {
                            row_top + 4.0
                        } else {
                            baseline_y - item.ascent
                        };
                        let rect = Rect::from_min_size(
                            Pos2::new(item.piece_x, top_y),
                            Vec2::new(item.w, h),
                        );
                        let hovered = ui
                            .input(|i| i.pointer.hover_pos())
                            .is_some_and(|p| rect.contains(p));
                        painter.rect_filled(rect, CornerRadius::same(6), palette.bg_code);
                        painter.image(
                            tex_id,
                            rect,
                            Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                            Color32::WHITE,
                        );
                        let border_color = if hovered {
                            palette.accent
                        } else {
                            palette.border
                        };
                        painter.rect_stroke(
                            rect,
                            CornerRadius::same(6),
                            Stroke::new(1.0, border_color),
                            StrokeKind::Inside,
                        );
                        if let Some(cap) = caption {
                            painter.text(
                                Pos2::new(rect.center().x, rect.bottom() + 11.0),
                                Align2::CENTER_CENTER,
                                cap,
                                FontId::proportional(11.5),
                                palette.text_muted,
                            );
                        }
                        pieces.push(RowPiece::MathInline {
                            rect,
                            inner_start,
                            inner_end,
                        });
                    }
                    PendingData::EmbeddedImgPlaceholder {
                        msg,
                        is_error,
                        h,
                        inner_start,
                        inner_end,
                    } => {
                        let rect = Rect::from_min_size(
                            Pos2::new(item.piece_x, row_top + 4.0),
                            Vec2::new(item.w, h),
                        );
                        painter.rect_filled(rect, CornerRadius::same(7), palette.bg_code);
                        let stroke_c = if is_error {
                            palette.danger.gamma_multiply(0.5)
                        } else {
                            palette.border
                        };
                        painter.rect_stroke(
                            rect,
                            CornerRadius::same(7),
                            Stroke::new(1.0, stroke_c),
                            StrokeKind::Inside,
                        );
                        if is_error {
                            let clip = rect.shrink2(Vec2::new(12.0, 2.0));
                            painter.with_clip_rect(clip).text(
                                Pos2::new(rect.left() + 12.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                msg,
                                FontId::proportional(12.0),
                                palette.danger,
                            );
                        } else {
                            painter.text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                msg,
                                FontId::proportional(12.0),
                                palette.text_muted,
                            );
                        }
                        pieces.push(RowPiece::MathInline {
                            rect,
                            inner_start,
                            inner_end,
                        });
                    }
                }
            }
            let row_rect =
                Rect::from_min_size(Pos2::new(x_start, row_top), Vec2::new(max_width, row_h));
            visual_rows.push(VisualRow::Text {
                rect: row_rect,
                byte_start: row_bs,
                byte_end: row_be,
                pieces,
            });
            row_h
        };

        let mut pending: Vec<PendingDraw> = Vec::new();
        let mut total_height = 0.0f32;

        for seg in segs {
            match seg.kind {
                SegKind::Text { style } => {
                    let seg_text = doc.slice_string(seg.byte_start, seg.byte_end);
                    if seg_text.is_empty() && doc.cursor_byte != seg.byte_start {
                        continue;
                    }
                    let (display_text, preedit_rel, preedit_len) = self.inject_preedit(
                        &seg_text,
                        seg.byte_start,
                        seg.byte_end,
                        doc.cursor_byte,
                    );
                    let is_math_source = matches!(style, FlowStyle::MathSource);
                    let link_payload = match &style {
                        FlowStyle::Link { payload: Some(p), .. }
                        | FlowStyle::Footnote { payload: Some(p) } => Some(p.clone()),
                        _ => None,
                    };
                    let job = match style {
                        FlowStyle::MathSource => build_latex_highlight_job(
                            &display_text,
                            font_size * 0.94,
                            palette,
                            preedit_rel,
                            preedit_len,
                            self.ime_preedit
                                .as_ref()
                                .and_then(|p| p.active_range_chars.clone()),
                        ),
                        FlowStyle::Plain => {
                            let mut j = LayoutJob::default();
                            append_text_with_preedit(
                                &mut j,
                                &display_text,
                                base_font.clone(),
                                base_color,
                                palette,
                                preedit_rel,
                                preedit_len,
                                self.ime_preedit
                                    .as_ref()
                                    .and_then(|p| p.active_range_chars.clone()),
                            );
                            j
                        }
                        FlowStyle::Dim => {
                            let mut j = LayoutJob::default();
                            append_text_with_preedit(
                                &mut j,
                                &display_text,
                                editor_fonts.regular(font_size * 0.92),
                                palette.text_muted,
                                palette,
                                preedit_rel,
                                preedit_len,
                                self.ime_preedit
                                    .as_ref()
                                    .and_then(|p| p.active_range_chars.clone()),
                            );
                            j
                        }
                        FlowStyle::Bold => {
                            let mut j = LayoutJob::default();
                            append_text_with_preedit(
                                &mut j,
                                &display_text,
                                editor_fonts.bold(font_size),
                                palette.heading,
                                palette,
                                preedit_rel,
                                preedit_len,
                                self.ime_preedit
                                    .as_ref()
                                    .and_then(|p| p.active_range_chars.clone()),
                            );
                            j
                        }
                        FlowStyle::Italic => {
                            let mut j = LayoutJob::default();
                            j.append(
                                &display_text,
                                0.0,
                                TextFormat {
                                    font_id: base_font.clone(),
                                    color: base_color,
                                    italics: true,
                                    ..Default::default()
                                },
                            );
                            j
                        }
                        FlowStyle::BoldItalic => {
                            let mut j = LayoutJob::default();
                            j.append(
                                &display_text,
                                0.0,
                                TextFormat {
                                    font_id: editor_fonts.bold(font_size),
                                    color: palette.heading,
                                    italics: true,
                                    ..Default::default()
                                },
                            );
                            j
                        }
                        FlowStyle::Code => {
                            let mut j = LayoutJob::default();
                            j.append(
                                &display_text,
                                0.0,
                                TextFormat {
                                    font_id: FontId::monospace(font_size * 0.88),
                                    color: palette.inline_code,
                                    background: palette.bg_code,
                                    ..Default::default()
                                },
                            );
                            j
                        }
                        FlowStyle::Strike => {
                            let mut j = LayoutJob::default();
                            j.append(
                                &display_text,
                                0.0,
                                TextFormat {
                                    font_id: base_font.clone(),
                                    color: palette.text_muted,
                                    strikethrough: Stroke::new(1.0, palette.text_muted),
                                    ..Default::default()
                                },
                            );
                            j
                        }
                        FlowStyle::CommentDim => {
                            let mut j = LayoutJob::default();
                            j.append(
                                &display_text,
                                0.0,
                                TextFormat {
                                    font_id: editor_fonts.regular(font_size * 0.92),
                                    color: palette.text_muted.gamma_multiply(0.65),
                                    italics: true,
                                    ..Default::default()
                                },
                            );
                            j
                        }
                        FlowStyle::Highlight => {
                            let mut j = LayoutJob::default();
                            j.append(
                                &display_text,
                                0.0,
                                TextFormat {
                                    font_id: base_font.clone(),
                                    color: base_color,
                                    background: highlight_bg(palette),
                                    ..Default::default()
                                },
                            );
                            j
                        }
                        FlowStyle::Footnote { .. } => {
                            let mut j = LayoutJob::default();
                            j.append(
                                &display_text,
                                0.0,
                                TextFormat {
                                    font_id: editor_fonts.bold((font_size * 0.78).max(10.0)),
                                    color: palette.accent,
                                    ..Default::default()
                                },
                            );
                            j
                        }
                        FlowStyle::Link { broken, .. } => {
                            let mut j = LayoutJob::default();
                            j.append(
                                &display_text,
                                0.0,
                                link_text_format(base_font.clone(), palette, broken),
                            );
                            j
                        }
                    };
                    let galley = ui.fonts_mut(|f| f.layout_job(job));
                    let w = galley.size().x;
                    if x > x_start && x + w > x_start + max_width && !pending.is_empty() {
                        let rh = flush_row(
                            &mut pending,
                            row_top,
                            row_max_ascent,
                            row_max_descent,
                            current_row_byte_start,
                            current_row_byte_end,
                            visual_rows,
                            cursor_rect_out,
                        );
                        row_top += rh;
                        total_height += rh;
                        x = x_start;
                        row_max_ascent = text_baseline_from_top;
                        row_max_descent = font_size * 0.38;
                        current_row_byte_start = seg.byte_start;
                    }
                    pending.push(PendingDraw {
                        piece_x: x,
                        w,
                        ascent: text_baseline_from_top,
                        byte_start: seg.byte_start,
                        byte_end: seg.byte_end,
                        data: PendingData::Galley {
                            galley,
                            display_text,
                            preedit_rel,
                            preedit_len,
                            raw_len: seg_text.len(),
                            is_math_source,
                            link_payload,
                        },
                    });
                    x += w;
                    current_row_byte_end = seg.byte_end;
                }
                SegKind::MathImg {
                    tex_id,
                    w,
                    h,
                    ascent,
                    inner_start,
                    inner_end,
                    display_break,
                } => {
                    let descent = (h - ascent).max(0.0);
                    let needs_wrap =
                        display_break || (x > x_start && x + w > x_start + max_width);
                    if needs_wrap && !pending.is_empty() {
                        let rh = flush_row(
                            &mut pending,
                            row_top,
                            row_max_ascent,
                            row_max_descent,
                            current_row_byte_start,
                            current_row_byte_end,
                            visual_rows,
                            cursor_rect_out,
                        );
                        row_top += rh;
                        total_height += rh;
                        x = x_start;
                        row_max_ascent = text_baseline_from_top;
                        row_max_descent = font_size * 0.38;
                        current_row_byte_start = seg.byte_start;
                    }
                    let piece_x = if display_break {
                        x_start + (max_width - w).max(0.0) * 0.5
                    } else {
                        x
                    };
                    row_max_ascent = row_max_ascent.max(ascent);
                    row_max_descent = row_max_descent.max(descent);
                    pending.push(PendingDraw {
                        piece_x,
                        w,
                        ascent,
                        byte_start: seg.byte_start,
                        byte_end: seg.byte_end,
                        data: PendingData::Img {
                            tex_id,
                            h,
                            inner_start,
                            inner_end,
                        },
                    });
                    x += w;
                    current_row_byte_end = seg.byte_end;
                    if display_break {
                        let rh = flush_row(
                            &mut pending,
                            row_top,
                            row_max_ascent,
                            row_max_descent,
                            current_row_byte_start,
                            current_row_byte_end,
                            visual_rows,
                            cursor_rect_out,
                        );
                        row_top += rh;
                        total_height += rh;
                        x = x_start;
                        row_max_ascent = text_baseline_from_top;
                        row_max_descent = font_size * 0.38;
                        current_row_byte_start = seg.byte_end;
                    }
                }
                SegKind::MathErr {
                    msg,
                    inner_start,
                    inner_end,
                } => {
                    let w = (msg.chars().count() as f32 * font_size * 0.55 + 8.0).min(240.0);
                    if x > x_start && x + w > x_start + max_width && !pending.is_empty() {
                        let rh = flush_row(
                            &mut pending,
                            row_top,
                            row_max_ascent,
                            row_max_descent,
                            current_row_byte_start,
                            current_row_byte_end,
                            visual_rows,
                            cursor_rect_out,
                        );
                        row_top += rh;
                        total_height += rh;
                        x = x_start;
                        row_max_ascent = text_baseline_from_top;
                        row_max_descent = font_size * 0.38;
                        current_row_byte_start = seg.byte_start;
                    }
                    pending.push(PendingDraw {
                        piece_x: x,
                        w,
                        ascent: font_size,
                        byte_start: seg.byte_start,
                        byte_end: seg.byte_end,
                        data: PendingData::ErrPill {
                            msg,
                            inner_start,
                            inner_end,
                        },
                    });
                    x += w;
                    current_row_byte_end = seg.byte_end;
                }
                SegKind::EmbeddedImg {
                    tex_id,
                    w,
                    h,
                    caption,
                    inner_start,
                    inner_end,
                    display_break,
                } => {
                    let cap_h = if caption.is_some() { 20.0 } else { 0.0 };
                    let needs_wrap =
                        display_break || (x > x_start && x + w > x_start + max_width);
                    if needs_wrap && !pending.is_empty() {
                        let rh = flush_row(
                            &mut pending,
                            row_top,
                            row_max_ascent,
                            row_max_descent,
                            current_row_byte_start,
                            current_row_byte_end,
                            visual_rows,
                            cursor_rect_out,
                        );
                        row_top += rh;
                        total_height += rh;
                        x = x_start;
                        row_max_ascent = text_baseline_from_top;
                        row_max_descent = font_size * 0.38;
                        current_row_byte_start = seg.byte_start;
                    }
                    let piece_x = if display_break {
                        x_start + (max_width - w).max(0.0) * 0.5
                    } else {
                        x
                    };
                    let (ascent, descent) = if display_break {
                        (h + 4.0, cap_h + 6.0)
                    } else {
                        ((h * 0.85).max(text_baseline_from_top), (h * 0.15).max(font_size * 0.38))
                    };
                    row_max_ascent = row_max_ascent.max(ascent);
                    row_max_descent = row_max_descent.max(descent);
                    pending.push(PendingDraw {
                        piece_x,
                        w,
                        ascent,
                        byte_start: seg.byte_start,
                        byte_end: seg.byte_end,
                        data: PendingData::EmbeddedImg {
                            tex_id,
                            h,
                            caption,
                            inner_start,
                            inner_end,
                            display_break,
                        },
                    });
                    x += w;
                    current_row_byte_end = seg.byte_end;
                    if display_break {
                        let rh = flush_row(
                            &mut pending,
                            row_top,
                            row_max_ascent,
                            row_max_descent,
                            current_row_byte_start,
                            current_row_byte_end,
                            visual_rows,
                            cursor_rect_out,
                        );
                        row_top += rh;
                        total_height += rh;
                        x = x_start;
                        row_max_ascent = text_baseline_from_top;
                        row_max_descent = font_size * 0.38;
                        current_row_byte_start = seg.byte_end;
                    }
                }
                SegKind::EmbeddedImgPlaceholder {
                    msg,
                    is_error,
                    w,
                    h,
                    inner_start,
                    inner_end,
                    display_break,
                } => {
                    if display_break && !pending.is_empty() {
                        let rh = flush_row(
                            &mut pending,
                            row_top,
                            row_max_ascent,
                            row_max_descent,
                            current_row_byte_start,
                            current_row_byte_end,
                            visual_rows,
                            cursor_rect_out,
                        );
                        row_top += rh;
                        total_height += rh;
                        x = x_start;
                        row_max_ascent = text_baseline_from_top;
                        row_max_descent = font_size * 0.38;
                        current_row_byte_start = seg.byte_start;
                    }
                    let piece_x = x_start + (max_width - w).max(0.0) * 0.5;
                    row_max_ascent = row_max_ascent.max(h + 4.0);
                    row_max_descent = row_max_descent.max(6.0);
                    pending.push(PendingDraw {
                        piece_x,
                        w,
                        ascent: h + 4.0,
                        byte_start: seg.byte_start,
                        byte_end: seg.byte_end,
                        data: PendingData::EmbeddedImgPlaceholder {
                            msg,
                            is_error,
                            h,
                            inner_start,
                            inner_end,
                        },
                    });
                    x += w;
                    current_row_byte_end = seg.byte_end;
                    if display_break {
                        let rh = flush_row(
                            &mut pending,
                            row_top,
                            row_max_ascent,
                            row_max_descent,
                            current_row_byte_start,
                            current_row_byte_end,
                            visual_rows,
                            cursor_rect_out,
                        );
                        row_top += rh;
                        total_height += rh;
                        x = x_start;
                        row_max_ascent = text_baseline_from_top;
                        row_max_descent = font_size * 0.38;
                        current_row_byte_start = seg.byte_end;
                    }
                }
            }
        }

        if !pending.is_empty() {
            let rh = flush_row(
                &mut pending,
                row_top,
                row_max_ascent,
                row_max_descent,
                current_row_byte_start,
                current_row_byte_end,
                visual_rows,
                cursor_rect_out,
            );
            total_height += rh;
        }

        total_height.max(line_h)
    }

    fn inject_preedit(
        &self,
        raw_text: &str,
        seg_byte_start: usize,
        seg_byte_end: usize,
        cursor_byte: usize,
    ) -> (String, Option<usize>, usize) {
        if let Some(preedit) = &self.ime_preedit {
            if !preedit.text.is_empty()
                && cursor_byte >= seg_byte_start
                && cursor_byte <= seg_byte_end
            {
                let rel = (cursor_byte - seg_byte_start).min(raw_text.len());
                let mut combined = String::with_capacity(raw_text.len() + preedit.text.len());
                combined.push_str(&raw_text[..rel]);
                combined.push_str(&preedit.text);
                combined.push_str(&raw_text[rel..]);
                return (combined, Some(rel), preedit.text.len());
            }
        }
        (raw_text.to_string(), None, 0)
    }
}

#[derive(Debug, PartialEq, Eq)]
enum EnterContinuation {
    ClearEmptyMarker,
    Insert(String),
}

fn smart_list_or_quote_enter(line_no_nl: &str, cursor_rel: usize) -> Option<EnterContinuation> {
    let indent_len = line_no_nl
        .bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .count();
    let indent = &line_no_nl[..indent_len];
    let rest = &line_no_nl[indent_len..];

    // Task list: "- [ ] ", "- [x] ", "- [X] " (and *, +)
    let rbytes = rest.as_bytes();
    if rbytes.len() >= 5
        && matches!(rbytes[0], b'-' | b'*' | b'+')
        && rbytes[1] == b' '
        && rbytes[2] == b'['
        && matches!(rbytes[3], b' ' | b'x' | b'X')
        && rbytes[4] == b']'
        && (rbytes.len() == 5 || rbytes[5] == b' ')
    {
        let marker_len = if rbytes.len() >= 6 && rbytes[5] == b' ' {
            6
        } else {
            5
        };
        let bullet = &rest[..1];
        if rest[marker_len..].trim().is_empty() && cursor_rel >= indent_len {
            if rest.len() == marker_len || cursor_rel == line_no_nl.len() {
                return Some(EnterContinuation::ClearEmptyMarker);
            }
        }
        if cursor_rel >= indent_len + marker_len {
            return Some(EnterContinuation::Insert(format!("\n{indent}{bullet} [ ] ")));
        }
    }

    // Bullet list: "- ", "* ", "+ "
    if rest.starts_with("- ") || rest.starts_with("* ") || rest.starts_with("+ ") {
        let marker = &rest[..2];
        if cursor_rel <= indent_len + 2 && rest.len() == 2 {
            return Some(EnterContinuation::ClearEmptyMarker);
        }
        if rest[2..].trim().is_empty() && cursor_rel == line_no_nl.len() {
            return Some(EnterContinuation::ClearEmptyMarker);
        }
        if cursor_rel >= indent_len + 2 {
            return Some(EnterContinuation::Insert(format!("\n{indent}{marker}")));
        }
    }

    // Ordered list: "1. "
    let digits = rest.bytes().take_while(|b| b.is_ascii_digit()).count();
    if digits > 0 && rest[digits..].starts_with(". ") {
        let marker_len = digits + 2;
        if rest[marker_len..].trim().is_empty() && cursor_rel == line_no_nl.len() {
            return Some(EnterContinuation::ClearEmptyMarker);
        }
        if cursor_rel >= indent_len + marker_len {
            if let Ok(num) = rest[..digits].parse::<usize>() {
                return Some(EnterContinuation::Insert(format!(
                    "\n{indent}{}. ",
                    num + 1
                )));
            }
        }
    }

    // Quote: "> "
    if let Some(after) = rest.strip_prefix("> ") {
        if after.trim().is_empty() && cursor_rel == line_no_nl.len() {
            return Some(EnterContinuation::ClearEmptyMarker);
        }
        if cursor_rel >= indent_len + 2 {
            return Some(EnterContinuation::Insert(format!("\n{indent}> ")));
        }
    }

    None
}

#[derive(Clone, Copy)]
struct LinkCheck<'a> {
    valid_links: Option<&'a ValidLinkSet>,
    doc_dir: Option<&'a Path>,
}

impl LinkCheck<'_> {
    fn is_valid(&self, target: &str) -> bool {
        match self.valid_links {
            Some(set) => set.is_valid(target, self.doc_dir),
            None => true,
        }
    }
}

fn highlight_bg(palette: &ThemePalette) -> Color32 {
    if palette.id.is_dark() {
        Color32::from_rgba_unmultiplied(235, 195, 65, 76)
    } else {
        Color32::from_rgba_unmultiplied(255, 224, 92, 118)
    }
}

fn link_text_format(font_id: FontId, palette: &ThemePalette, broken: bool) -> TextFormat {
    if broken {
        let c = palette.text_muted.gamma_multiply(0.66);
        TextFormat {
            font_id,
            color: c,
            underline: Stroke::new(0.9, palette.text_muted.gamma_multiply(0.38)),
            ..Default::default()
        }
    } else {
        TextFormat {
            font_id,
            color: palette.link,
            underline: Stroke::new(1.0, palette.link.gamma_multiply(0.55)),
            ..Default::default()
        }
    }
}

fn paint_task_checkbox(
    painter: &Painter,
    rect: Rect,
    checked: bool,
    accent: Color32,
    border_muted: Color32,
) {
    let radius = CornerRadius::same(3);
    if checked {
        painter.rect_filled(rect, radius, accent);
        let p0 = Pos2::new(rect.left() + rect.width() * 0.22, rect.top() + rect.height() * 0.52);
        let p1 = Pos2::new(rect.left() + rect.width() * 0.44, rect.top() + rect.height() * 0.74);
        let p2 = Pos2::new(rect.left() + rect.width() * 0.80, rect.top() + rect.height() * 0.28);
        painter.line_segment([p0, p1], Stroke::new(1.6, Color32::WHITE));
        painter.line_segment([p1, p2], Stroke::new(1.6, Color32::WHITE));
    } else {
        painter.rect_stroke(rect, radius, Stroke::new(1.2, border_muted), StrokeKind::Inside);
    }
}

fn is_escaped_at_byte(doc: &Document, byte_pos: usize) -> bool {
    let mut b = byte_pos.min(doc.len_bytes());
    let mut count = 0usize;
    while b > 0 {
        let prev_b = doc.prev_char_pos(b);
        if doc.rope.byte_slice(prev_b..b).to_string() == "\\" {
            count += 1;
            b = prev_b;
        } else {
            break;
        }
    }
    count % 2 == 1
}

fn is_escaped_before_cursor(doc: &Document) -> bool {
    is_escaped_at_byte(doc, doc.cursor_byte)
}

fn prev_char_before_byte(doc: &Document, byte_pos: usize) -> Option<char> {
    let b = byte_pos.min(doc.len_bytes());
    if b == 0 {
        return None;
    }
    let ch_idx = doc.rope.byte_to_char(b);
    if ch_idx == 0 {
        None
    } else {
        Some(doc.rope.char(ch_idx - 1))
    }
}

fn next_char_after_byte(doc: &Document, byte_pos: usize) -> Option<char> {
    let b = byte_pos.min(doc.len_bytes());
    if b >= doc.len_bytes() {
        return None;
    }
    let ch_idx = doc.rope.byte_to_char(b);
    Some(doc.rope.char(ch_idx))
}

/// Only upgrade `$|$` -> `$$|$$` when the surrounding `$` characters are a standalone
/// empty pair — not when already inside `$$|$$`, overtyping the closing half of `$$...$$`,
/// or sitting between two adjacent inline formulas like `$a$|$b$`.
fn should_upgrade_dollar_pair(doc: &Document) -> bool {
    let cur = doc.cursor_byte;
    let prev_b = doc.prev_char_pos(cur);
    let next_b = doc.next_char_pos(cur);
    if prev_char_before_byte(doc, prev_b) == Some('$')
        || next_char_after_byte(doc, next_b) == Some('$')
    {
        return false;
    }
    if is_escaped_at_byte(doc, prev_b) {
        return false;
    }

    let bi = doc.block_index_at_byte(cur);
    let Some(block) = doc.blocks.get(bi) else {
        return true;
    };
    if matches!(block.kind, BlockKind::MathBlock { .. }) {
        let cur_line = doc.rope.byte_to_line(cur);
        if cur_line > block.start_line {
            return false;
        }
        let line_start = doc.rope.line_to_byte(cur_line);
        let before_prev = doc.slice_string(line_start, prev_b);
        return before_prev.trim().is_empty();
    }

    let rel = cur.saturating_sub(block.byte_start);
    !block.inlines.iter().any(|sp| {
        matches!(
            sp.kind,
            InlineSpanKind::Math { inner_start, .. }
                if rel == sp.end || (inner_start == sp.start + 2 && rel + 1 == sp.end)
        )
    })
}

fn try_split_display_math_enter(
    doc: &mut Document,
    line_start: usize,
    line_no_nl: &str,
    cursor_rel: usize,
    indent: &str,
) -> bool {
    if doc.selection_range().is_some() {
        return false;
    }
    let cur_clamped = cursor_rel.min(line_no_nl.len());
    if !line_no_nl.is_char_boundary(cur_clamped) {
        return false;
    }
    let before_cur = &line_no_nl[..cur_clamped];
    let after_cur = &line_no_nl[cur_clamped..];
    if !before_cur.ends_with("$$") || !after_cur.starts_with("$$") {
        return false;
    }

    let before_open = &before_cur[..before_cur.len() - 2];
    let after_close = &after_cur[2..];
    let close_end = line_start + cur_clamped + 2;
    let line_end = close_end + after_close.len();

    if before_open.trim().is_empty() && after_close.trim().is_empty() {
        let insert = format!("\n{indent}\n{indent}");
        let mid = doc.cursor_byte + 1 + indent.len();
        doc.insert_text(&insert);
        doc.set_cursor(mid, false);
        return true;
    }

    let (rep_start, leading_nl, block_prefix, tail_prefix) = if before_open.trim().is_empty() {
        (
            line_start + before_open.len(),
            false,
            indent.to_string(),
            indent.to_string(),
        )
    } else if let Some(q_len) = parse_quote_prefix(before_open) {
        let q_prefix = &before_open[..q_len];
        if before_open[q_len..].trim().is_empty() {
            (
                line_start + q_len,
                false,
                q_prefix.to_string(),
                q_prefix.to_string(),
            )
        } else {
            let trimmed = before_open.trim_end_matches([' ', '\t']);
            (
                line_start + trimmed.len(),
                true,
                q_prefix.to_string(),
                q_prefix.to_string(),
            )
        }
    } else if let Some((li_indent, li_marker_len, _, _)) = parse_list_prefix(before_open) {
        let body_indent = format!("{indent}  ");
        if before_open[li_indent + li_marker_len..].trim().is_empty() {
            (
                line_start + li_indent + li_marker_len,
                true,
                body_indent.clone(),
                body_indent,
            )
        } else {
            let trimmed = before_open.trim_end_matches([' ', '\t']);
            (
                line_start + trimmed.len(),
                true,
                body_indent.clone(),
                body_indent,
            )
        }
    } else {
        let trimmed = before_open.trim_end_matches([' ', '\t']);
        (
            line_start + trimmed.len(),
            true,
            indent.to_string(),
            indent.to_string(),
        )
    };

    let tail = if after_close.trim().is_empty() {
        String::new()
    } else {
        format!("\n{tail_prefix}{}", after_close.trim_start())
    };
    let (replacement, mid) = if leading_nl {
        let rep = format!("\n{block_prefix}$$\n{block_prefix}\n{block_prefix}$${tail}");
        let m = rep_start + 1 + block_prefix.len() + 3 + block_prefix.len();
        (rep, m)
    } else {
        let rep = format!("$$\n{block_prefix}\n{block_prefix}$${tail}");
        let m = rep_start + 3 + block_prefix.len();
        (rep, m)
    };
    doc.replace_range(rep_start, line_end, &replacement);
    doc.set_cursor(mid, false);
    true
}

/// If the cursor is positioned after the closing `$$` of a standalone display math block
/// (with only horizontal whitespace between `$$` and the end of that line) and the user
/// begins entering non-whitespace text without pressing Enter first, return
/// `(close_end, line_end, indent)` so callers can replace trailing whitespace with `\n{indent}`.
fn auto_newline_after_display_math(doc: &Document, text: &str) -> Option<(usize, usize, String)> {
    if doc.selection_range().is_some() {
        return None;
    }
    if text.is_empty()
        || text.starts_with('\n')
        || text.starts_with('\r')
        || text.trim().is_empty()
    {
        return None;
    }
    let bi = doc.block_index_at_byte(doc.cursor_byte);
    let block = doc.blocks.get(bi)?;
    let BlockKind::MathBlock { tex, closed: true } = &block.kind else {
        return None;
    };
    if tex.trim().is_empty() {
        return None;
    }

    let cur_line = doc.rope.byte_to_line(doc.cursor_byte);
    let line_start = doc.rope.line_to_byte(cur_line);
    let raw_line = doc.rope.line(cur_line).to_string();
    let line_no_nl = raw_line.strip_suffix('\n').unwrap_or(&raw_line);
    let line_end = line_start + line_no_nl.len();
    if doc.cursor_byte > line_end {
        return None;
    }

    let open_line_raw = doc.rope.line(block.start_line).to_string();
    let open_line = open_line_raw.strip_suffix('\n').unwrap_or(&open_line_raw);
    let indent: String = open_line
        .chars()
        .take_while(|c| *c == ' ' || *c == '\t')
        .collect();

    let close_end_rel = if block.end_line == block.start_line + 1 {
        if cur_line != block.start_line {
            return None;
        }
        let open_rel = indent.len();
        let after_open = line_no_nl.get(open_rel..)?.strip_prefix("$$")?;
        let close_rel = crate::document::find_closing_double_dollar(after_open)?;
        open_rel + 2 + close_rel + 2
    } else {
        if cur_line + 1 != block.end_line {
            return None;
        }
        let close_rel = crate::document::find_closing_double_dollar(line_no_nl)?;
        close_rel + 2
    };

    let close_end = line_start + close_end_rel;
    if doc.cursor_byte < close_end {
        return None;
    }
    if !line_no_nl[close_end_rel..]
        .chars()
        .all(|c| c == ' ' || c == '\t')
    {
        return None;
    }
    Some((close_end, line_end, indent))
}

fn is_smart_pair_candidate(text: &str) -> bool {
    let mut chars = text.chars();
    let Some(ch) = chars.next() else {
        return false;
    };
    chars.next().is_none()
        && matches!(
            ch,
            '(' | '[' | '{' | '"' | '\'' | '`' | '$' | ')' | ']' | '}'
        )
}

fn insert_text_with_math_guard(doc: &mut Document, text: &str, smart_pairing: bool) {
    if let Some((close_end, line_end, indent)) = auto_newline_after_display_math(doc, text) {
        if smart_pairing && is_smart_pair_candidate(text) {
            doc.replace_range(close_end, line_end, &format!("\n{indent}"));
            if handle_smart_pairing_text(doc, text) {
                return;
            }
            doc.insert_text(text);
            return;
        }
        let normalized = text.replace("\r\n", "\n");
        let rep = format!("\n{indent}{normalized}");
        doc.replace_range(close_end, line_end, &rep);
        return;
    }
    if !(smart_pairing && handle_smart_pairing_text(doc, text)) {
        doc.insert_text(text);
    }
}

fn handle_smart_pairing_text(doc: &mut Document, text: &str) -> bool {
    let mut chars = text.chars();
    let Some(ch) = chars.next() else {
        return false;
    };
    if chars.next().is_some() {
        return false;
    }

    let in_code = doc.is_cursor_in_code_block();
    let in_math = doc.is_cursor_in_math();

    // Selection wrap
    if let Some((s, e)) = doc.selection_range() {
        if s < e {
            let close = match ch {
                '(' => ')',
                '[' => ']',
                '{' => '}',
                '"' => '"',
                '\'' => '\'',
                '`' => '`',
                '$' if !in_code => '$',
                _ => return false,
            };
            let sel = doc.slice_string(s, e);
            let wrapped = format!("{ch}{sel}{close}");
            doc.insert_text(&wrapped);
            doc.selection_anchor = Some(s + ch.len_utf8());
            doc.cursor_byte = s + ch.len_utf8() + sel.len();
            return true;
        }
    }

    // Protect LaTeX escapes like `\{`, `\[`, `\(`, `\$`, `\"`, `\'`, `\``
    if is_escaped_before_cursor(doc) {
        return false;
    }

    let prev = doc.char_before_cursor();
    let next = doc.char_after_cursor();

    // Upgrade `$|$` + `$` -> `$$|$$` and `[|]` + `[` -> `[[|]]`
    if ch == '$' && !in_code && prev == Some('$') && next == Some('$') && should_upgrade_dollar_pair(doc) {
        let cur = doc.cursor_byte;
        doc.insert_text("$$");
        doc.set_cursor(cur + 1, false);
        return true;
    }
    if ch == '$' && !in_code && prev == Some('$') && next.is_none() {
        let prev_b = doc.prev_char_pos(doc.cursor_byte);
        let prev2_b = doc.prev_char_pos(prev_b);
        if prev_char_before_byte(doc, prev_b) == Some('$') && !is_escaped_at_byte(doc, prev2_b) {
            return false;
        }
    }
    if ch == '[' && prev == Some('[') && next == Some(']') {
        let cur = doc.cursor_byte;
        doc.insert_text("[]");
        doc.set_cursor(cur + 1, false);
        return true;
    }

    // Overtype closing delimiter
    let should_overtype = match ch {
        ')' | ']' | '}' | '"' | '`' => next == Some(ch),
        '$' => !in_code && next == Some('$'),
        '\'' => !in_math && next == Some('\''),
        _ => false,
    };
    if should_overtype {
        let next_b = doc.next_char_pos(doc.cursor_byte);
        doc.set_cursor(next_b, false);
        return true;
    }

    // Auto-pair opening delimiter
    let close = match ch {
        '(' => ')',
        '[' => ']',
        '{' => '}',
        '"' => '"',
        '\'' => '\'',
        '`' => '`',
        '$' if !in_code => '$',
        _ => return false,
    };

    // Protect math derivatives like `f'(x)` and ASCII contractions like `don't`
    if ch == '\'' && (in_math || prev.is_some_and(|c| c.is_ascii_alphanumeric())) {
        return false;
    }

    let ok_next = match next {
        None => true,
        Some(c) => {
            c.is_whitespace()
                || matches!(
                    c,
                    ')' | ']'
                        | '}'
                        | ','
                        | '.'
                        | ';'
                        | ':'
                        | '!'
                        | '?'
                        | '$'
                        | '"'
                        | '\''
                        | '`'
                        | '，'
                        | '。'
                        | '；'
                        | '：'
                        | '！'
                        | '？'
                        | '、'
                        | '）'
                        | '】'
                        | '》'
                )
        }
    };
    if !ok_next {
        return false;
    }

    let pair = format!("{ch}{close}");
    let cur = doc.cursor_byte;
    doc.insert_text(&pair);
    doc.set_cursor(cur + ch.len_utf8(), false);
    true
}

fn looks_like_image_filename(text: &str) -> bool {
    let t = text.trim();
    if t.is_empty() || t.contains('\n') || t.contains('\r') {
        return false;
    }
    let low = t.to_ascii_lowercase();
    [".png", ".jpg", ".jpeg", ".webp", ".gif", ".bmp", ".tif", ".tiff", ".heic"]
        .iter()
        .any(|ext| low.ends_with(ext))
}

fn save_and_insert_clipboard_image(
    doc: &mut Document,
    extra: &EditorExtra<'_>,
    img: &crate::clipboard::ClipboardImage,
    actions: &mut Vec<EditorAction>,
) {
    let Some(doc_path) = extra.doc_path else {
        actions.push(EditorAction::Toast("请先保存当前笔记后再粘贴图片".to_string()));
        return;
    };
    match crate::clipboard::save_clipboard_image(doc_path, extra.attachments_folder, img) {
        Ok((abs_path, wiki_target)) => {
            doc.insert_text(&format!("![[{wiki_target}]]"));
            actions.push(EditorAction::ImagePasted {
                path: abs_path,
                wiki_target,
            });
        }
        Err(e) => {
            actions.push(EditorAction::Toast(e));
        }
    }
}

fn try_paste_clipboard_image_file_url(
    doc: &mut Document,
    extra: &EditorExtra<'_>,
    actions: &mut Vec<EditorAction>,
) -> bool {
    let Some(img) = crate::clipboard::read_clipboard_file_url_image() else {
        return false;
    };
    save_and_insert_clipboard_image(doc, extra, &img, actions);
    true
}

fn try_paste_clipboard_image(
    doc: &mut Document,
    extra: &EditorExtra<'_>,
    fallback_image: Option<&egui::ColorImage>,
    actions: &mut Vec<EditorAction>,
) -> bool {
    if let Some(img) = crate::clipboard::read_clipboard_image() {
        save_and_insert_clipboard_image(doc, extra, &img, actions);
        return true;
    }
    if let Some(ci) = fallback_image {
        let pixels = ci.pixels();
        let sz = ci.resolution();
        let mut rgba = Vec::with_capacity(pixels.len() * 4);
        for px in pixels {
            rgba.extend_from_slice(&px.to_srgba_unmultiplied());
        }
        if let Some(png_bytes) =
            crate::clipboard::encode_rgba_to_png(sz[0], sz[1], &rgba)
        {
            let img = crate::clipboard::ClipboardImage {
                bytes: png_bytes,
                ext: "png",
            };
            save_and_insert_clipboard_image(doc, extra, &img, actions);
            return true;
        }
    }
    false
}

fn wrap_selection_or_insert(doc: &mut Document, open: &str, close: &str, placeholder: &str) {
    if let Some((s, e)) = doc.selection_range() {
        let sel = doc.slice_string(s, e);
        let wrapped = format!("{open}{sel}{close}");
        doc.insert_text(&wrapped);
        doc.selection_anchor = Some(s + open.len());
        doc.cursor_byte = s + open.len() + sel.len();
    } else {
        let start = doc.cursor_byte;
        let snippet = format!("{open}{placeholder}{close}");
        doc.insert_text(&snippet);
        doc.selection_anchor = Some(start + open.len());
        doc.cursor_byte = start + open.len() + placeholder.len();
    }
}

fn toggle_line_prefix(doc: &mut Document, prefix: &str) {
    let line = doc.rope.byte_to_line(doc.cursor_byte);
    let line_start = doc.rope.line_to_byte(line);
    let raw = doc.rope.line(line).to_string();
    let cur_offset = doc.cursor_byte.saturating_sub(line_start);
    if raw.starts_with(prefix) {
        doc.selection_anchor = Some(line_start);
        doc.cursor_byte = line_start + prefix.len();
        doc.insert_text("");
        doc.set_cursor(line_start + cur_offset.saturating_sub(prefix.len()), false);
    } else {
        doc.set_cursor(line_start, false);
        doc.insert_text(prefix);
        doc.set_cursor(line_start + cur_offset + prefix.len(), false);
    }
}

fn span_contains_cursor(
    abs_start: usize,
    abs_end: usize,
    cursor_byte: usize,
    selection: Option<(usize, usize)>,
) -> bool {
    if let Some((s, e)) = selection {
        if s != e {
            return s < abs_end && e > abs_start;
        }
    }
    cursor_byte >= abs_start && cursor_byte <= abs_end
}

fn estimate_block_height(block: &Block, font_size: f32) -> f32 {
    match &block.kind {
        BlockKind::Empty => (font_size * 0.95).max(16.0),
        BlockKind::Frontmatter { entries, .. } => {
            (entries.len().max(1) as f32 * (font_size * 1.40 + 4.0) + 44.0).max(56.0)
        }
        BlockKind::HorizontalRule => 28.0,
        BlockKind::MathBlock { .. } => 86.0,
        BlockKind::CodeBlock { .. } => {
            ((block.end_line - block.start_line) as f32 * font_size * 1.42 + 30.0).max(46.0)
        }
        BlockKind::Table { rows, .. } => {
            ((rows.len() + 1) as f32 * (font_size * 1.9 + 14.0) + 20.0).max(76.0)
        }
        BlockKind::Callout { .. } => {
            ((block.end_line - block.start_line) as f32 * font_size * 1.6 + 44.0).max(72.0)
        }
        BlockKind::Embed { target, .. } => {
            if target.to_lowercase().contains(".pdf") {
                360.0
            } else {
                220.0
            }
        }
        BlockKind::Heading { level, .. } => {
            let scale = match level {
                1 => 1.78,
                2 => 1.42,
                3 => 1.22,
                _ => 1.1,
            };
            font_size * scale * 1.62 + 24.0
        }
        BlockKind::Quote { .. } => (font_size * 1.65 + 18.0).max(34.0),
        BlockKind::FootnoteDef { .. } => (font_size * 1.55 + 8.0).max(26.0),
        BlockKind::ListItem { .. } | BlockKind::Paragraph => (font_size * 1.65 + 8.0).max(28.0),
    }
}

fn hit_test_visual_rows(visual_rows: &[VisualRow], pos: Pos2, doc_len: usize) -> usize {
    if visual_rows.is_empty() {
        return 0;
    }
    for row in visual_rows {
        match row {
            VisualRow::MathBlockCard {
                rect,
                inner_cursor_byte,
                ..
            } => {
                if pos.y >= rect.top() && pos.y <= rect.bottom() {
                    return *inner_cursor_byte;
                }
            }
            VisualRow::Text { rect, .. } => {
                if pos.y >= rect.top() && pos.y <= rect.bottom() {
                    return byte_at_row_pos(row, pos);
                }
            }
        }
    }
    // Check if between rows (gap between blocks) -> pick nearest row
    let mut best_row: Option<(f32, &VisualRow)> = None;
    for row in visual_rows {
        let r = row.rect();
        let dist = if pos.y < r.top() {
            r.top() - pos.y
        } else if pos.y > r.bottom() {
            pos.y - r.bottom()
        } else {
            0.0
        };
        if best_row.is_none_or(|(d, _)| dist < d) {
            best_row = Some((dist, row));
        }
    }
    if pos.y < visual_rows.first().unwrap().top_y() {
        0
    } else if pos.y > visual_rows.last().unwrap().bottom_y() + 18.0 {
        doc_len
    } else if let Some((_, row)) = best_row {
        byte_at_row_pos(row, pos)
    } else {
        doc_len
    }
}

impl VisualRow {
    fn rect(&self) -> Rect {
        match self {
            VisualRow::Text { rect, .. } | VisualRow::MathBlockCard { rect, .. } => *rect,
        }
    }
    fn top_y(&self) -> f32 {
        self.rect().top()
    }
    fn bottom_y(&self) -> f32 {
        self.rect().bottom()
    }
}

fn byte_at_row_x_edge(row: &VisualRow, x: f32, prefer_bottom: bool) -> usize {
    let r = row.rect();
    let y = if prefer_bottom {
        (r.bottom() - 4.0).max(r.top() + 2.0)
    } else {
        r.top() + 4.0
    };
    byte_at_row_pos(row, Pos2::new(x, y))
}

fn byte_at_row_pos(row: &VisualRow, pos: Pos2) -> usize {
    let x = pos.x;
    match row {
        VisualRow::MathBlockCard {
            inner_cursor_byte, ..
        } => *inner_cursor_byte,
        VisualRow::Text {
            byte_start,
            byte_end,
            pieces,
            ..
        } => {
            if pieces.is_empty() {
                return *byte_start;
            }
            for piece in pieces {
                match piece {
                    RowPiece::MathInline {
                        rect,
                        inner_start,
                        inner_end,
                        ..
                    } => {
                        if x >= rect.left() && x <= rect.right() {
                            return if x < rect.center().x {
                                *inner_start
                            } else {
                                *inner_end
                            };
                        }
                    }
                    RowPiece::TextRun {
                        rect,
                        byte_start: p_start,
                        byte_end: p_end,
                        galley,
                        preedit_rel_byte,
                        preedit_len,
                        raw_text_len,
                        collapsed_map,
                    } => {
                        if x >= rect.left() && x <= rect.right() {
                            let local = Vec2::new(
                                (x - rect.left()).max(0.0),
                                (pos.y - rect.top()).clamp(0.0, rect.height().max(1.0)),
                            );
                            let ccursor = galley.cursor_from_pos(local);
                            return piece_ccursor_to_doc_byte(
                                *p_start,
                                *p_end,
                                galley,
                                ccursor,
                                *preedit_rel_byte,
                                *preedit_len,
                                *raw_text_len,
                                collapsed_map.as_deref(),
                            );
                        }
                    }
                    RowPiece::LinkHit { .. } => {}
                }
            }
            let first_left = pieces.first().map(|p| p.left()).unwrap_or(0.0);
            if x < first_left {
                *byte_start
            } else {
                *byte_end
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn piece_ccursor_to_doc_byte(
    p_start: usize,
    p_end: usize,
    galley: &Galley,
    ccursor: CCursor,
    preedit_rel_byte: Option<usize>,
    preedit_len: usize,
    raw_text_len: usize,
    collapsed_map: Option<&[(usize, usize, usize)]>,
) -> usize {
    let text = galley.text();
    let galley_byte = char_idx_to_byte(text, ccursor.index.0);
    let orig_rel = if let Some(map) = collapsed_map {
        galley_to_raw_byte(galley_byte, map).min(raw_text_len)
    } else if let (Some(pr), true) = (preedit_rel_byte, preedit_len > 0) {
        if galley_byte <= pr {
            galley_byte
        } else if galley_byte >= pr + preedit_len {
            galley_byte - preedit_len
        } else {
            pr
        }
        .min(raw_text_len)
    } else {
        galley_byte.min(raw_text_len)
    };
    (p_start + orig_rel).min(p_end)
}

fn galley_to_raw_byte(galley_byte: usize, map: &[(usize, usize, usize)]) -> usize {
    for &(gs, ge, rs) in map {
        if galley_byte <= ge {
            return rs + galley_byte.saturating_sub(gs);
        }
    }
    if let Some(&(gs, ge, rs)) = map.last() {
        rs + (ge - gs)
    } else {
        galley_byte
    }
}

fn raw_to_galley_byte(
    raw_rel: usize,
    preedit_rel: Option<usize>,
    preedit_len: usize,
    collapsed_map: Option<&[(usize, usize, usize)]>,
) -> usize {
    if let Some(map) = collapsed_map {
        for &(gs, ge, rs) in map {
            let re = rs + (ge - gs);
            if raw_rel < rs {
                return gs;
            }
            if raw_rel <= re {
                return gs + (raw_rel - rs);
            }
        }
        if let Some(&(_, ge, _)) = map.last() {
            return ge;
        }
        return raw_rel;
    }
    if let (Some(pr), true) = (preedit_rel, preedit_len > 0) {
        if raw_rel >= pr {
            return raw_rel + preedit_len;
        }
    }
    raw_rel
}

impl RowPiece {
    fn left(&self) -> f32 {
        match self {
            RowPiece::TextRun { rect, .. }
            | RowPiece::MathInline { rect, .. }
            | RowPiece::LinkHit { rect, .. } => rect.left(),
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn collect_galley_link_hits(
    galley: &Galley,
    text_pos: Pos2,
    max_width: f32,
    spans: &[crate::document::InlineSpan],
    hide_prefix: usize,
    visible_text_len: usize,
    collapsed_map: Option<&[(usize, usize, usize)]>,
    mut is_clickable: impl FnMut(&crate::document::InlineSpan) -> bool,
    out: &mut Vec<LinkHit>,
) {
    let gtext = galley.text();
    for span in spans {
        let (payload, disp_start, disp_end) = match &span.kind {
            InlineSpanKind::WikiLink {
                target,
                display_start,
                display_end,
            } => (
                LinkPayload::Url {
                    target: target.clone(),
                    is_wikilink: true,
                },
                *display_start,
                *display_end,
            ),
            InlineSpanKind::Link {
                url,
                label_start,
                label_end,
            } => (
                LinkPayload::Url {
                    target: url.clone(),
                    is_wikilink: false,
                },
                *label_start,
                *label_end,
            ),
            InlineSpanKind::FootnoteRef { label, .. } => (
                LinkPayload::Footnote {
                    label: label.clone(),
                    to_def: true,
                },
                span.start,
                span.end,
            ),
            _ => continue,
        };
        if !is_clickable(span) {
            continue;
        }
        let s_rel = disp_start.saturating_sub(hide_prefix);
        let e_rel = disp_end.saturating_sub(hide_prefix);
        if s_rel >= e_rel || e_rel > visible_text_len {
            continue;
        }
        let gs = raw_to_galley_byte(s_rel, None, 0, collapsed_map);
        let ge = raw_to_galley_byte(e_rel, None, 0, collapsed_map);
        let c0 = gtext[..gs.min(gtext.len())].chars().count();
        let c1 = gtext[..ge.min(gtext.len())].chars().count();
        if c0 >= c1 {
            continue;
        }
        let r0 = galley.pos_from_cursor(CCursor::new(c0));
        let r1 = galley.pos_from_cursor(CCursor::new(c1));
        if (r0.top() - r1.top()).abs() < 4.0 {
            if r1.left() > r0.left() {
                out.push(LinkHit {
                    rect: Rect::from_min_max(
                        Pos2::new(text_pos.x + r0.left(), text_pos.y + r0.top()),
                        Pos2::new(text_pos.x + r1.left(), text_pos.y + r1.bottom()),
                    ),
                    payload,
                });
            }
        } else {
            // Wrapped across 2+ visual rows inside the galley
            let top_right = (text_pos.x + max_width).max(text_pos.x + r0.left() + 8.0);
            out.push(LinkHit {
                rect: Rect::from_min_max(
                    Pos2::new(text_pos.x + r0.left(), text_pos.y + r0.top()),
                    Pos2::new(top_right, text_pos.y + r0.bottom()),
                ),
                payload: payload.clone(),
            });
            if r1.top() > r0.bottom() + 2.0 {
                out.push(LinkHit {
                    rect: Rect::from_min_max(
                        Pos2::new(text_pos.x, text_pos.y + r0.bottom()),
                        Pos2::new(text_pos.x + max_width, text_pos.y + r1.top()),
                    ),
                    payload: payload.clone(),
                });
            }
            if r1.left() > 0.5 {
                out.push(LinkHit {
                    rect: Rect::from_min_max(
                        Pos2::new(text_pos.x, text_pos.y + r1.top()),
                        Pos2::new(text_pos.x + r1.left(), text_pos.y + r1.bottom()),
                    ),
                    payload,
                });
            }
        }
    }
}

fn char_idx_to_byte(s: &str, char_idx: usize) -> usize {
    s.char_indices()
        .nth(char_idx)
        .map(|(i, _)| i)
        .unwrap_or(s.len())
}

fn caret_x_in_galley(galley: &Galley, char_idx: usize) -> f32 {
    let cursor = CCursor::new(char_idx);
    galley.pos_from_cursor(cursor).left()
}

fn caret_rect_in_galley(galley: &Galley, text_pos: Pos2, char_idx: usize, fallback_h: f32) -> Rect {
    let cursor = CCursor::new(char_idx);
    let r = galley.pos_from_cursor(cursor);
    let h = r.height().max(fallback_h * 0.9);
    Rect::from_min_size(
        Pos2::new(text_pos.x + r.left(), text_pos.y + r.top()),
        Vec2::new(2.0, h),
    )
}

#[allow(clippy::too_many_arguments)]
fn paint_selection_in_galley(
    painter: &Painter,
    galley: &Galley,
    text_pos: Pos2,
    seg_start: usize,
    seg_end: usize,
    sel_start: usize,
    sel_end: usize,
    preedit_rel: Option<usize>,
    preedit_len: usize,
    collapsed_map: Option<&[(usize, usize, usize)]>,
    color: Color32,
) {
    let os = sel_start.max(seg_start);
    let oe = sel_end.min(seg_end);
    if os >= oe {
        return;
    }
    let text = galley.text();
    let b0 = raw_to_galley_byte(os - seg_start, preedit_rel, preedit_len, collapsed_map);
    let b1 = raw_to_galley_byte(oe - seg_start, preedit_rel, preedit_len, collapsed_map);
    let c0 = text[..b0.min(text.len())].chars().count();
    let c1 = text[..b1.min(text.len())].chars().count();
    if c0 >= c1 {
        return;
    }
    let r0 = galley.pos_from_cursor(CCursor::new(c0));
    let r1 = galley.pos_from_cursor(CCursor::new(c1));
    if (r0.top() - r1.top()).abs() < 2.0 {
        let sel_rect = Rect::from_min_max(
            Pos2::new(text_pos.x + r0.left(), text_pos.y + r0.top()),
            Pos2::new(text_pos.x + r1.left(), text_pos.y + r1.bottom()),
        );
        painter.rect_filled(sel_rect, CornerRadius::same(3), color);
    } else {
        let row_rects = [
            Rect::from_min_max(
                Pos2::new(text_pos.x + r0.left(), text_pos.y + r0.top()),
                Pos2::new(text_pos.x + galley.size().x, text_pos.y + r0.bottom()),
            ),
            Rect::from_min_max(
                Pos2::new(text_pos.x, text_pos.y + r0.bottom()),
                Pos2::new(text_pos.x + galley.size().x, text_pos.y + r1.top()),
            ),
            Rect::from_min_max(
                Pos2::new(text_pos.x, text_pos.y + r1.top()),
                Pos2::new(text_pos.x + r1.left(), text_pos.y + r1.bottom()),
            ),
        ];
        for rr in row_rects {
            if rr.width() > 0.5 && rr.height() > 0.5 {
                painter.rect_filled(rr, CornerRadius::same(2), color);
            }
        }
    }
}

#[allow(clippy::too_many_arguments)]
fn append_text_with_preedit(
    job: &mut LayoutJob,
    display_text: &str,
    font_id: FontId,
    color: Color32,
    palette: &ThemePalette,
    preedit_rel: Option<usize>,
    preedit_len: usize,
    active_range_chars: Option<std::ops::Range<usize>>,
) {
    let base_fmt = TextFormat {
        font_id: font_id.clone(),
        color,
        ..Default::default()
    };
    if let (Some(rel), true) = (preedit_rel, preedit_len > 0) {
        let end = (rel + preedit_len).min(display_text.len());
        if rel > 0 {
            job.append(&display_text[..rel], 0.0, base_fmt.clone());
        }
        let pre = &display_text[rel..end];
        if let Some(ar) = active_range_chars {
            let mut cur = 0usize;
            for (ci, (bi, ch)) in pre.char_indices().enumerate() {
                let next_bi = bi + ch.len_utf8();
                let is_active = ci >= ar.start && ci < ar.end;
                let fmt = TextFormat {
                    font_id: font_id.clone(),
                    color: palette.text_primary,
                    underline: Stroke::new(if is_active { 2.0 } else { 1.0 }, palette.accent),
                    background: if is_active {
                        palette.accent_soft
                    } else {
                        Color32::TRANSPARENT
                    },
                    ..Default::default()
                };
                job.append(&pre[bi..next_bi], 0.0, fmt);
                cur = next_bi;
            }
            if cur < pre.len() {
                job.append(&pre[cur..], 0.0, base_fmt.clone());
            }
        } else {
            let pre_fmt = TextFormat {
                font_id: font_id.clone(),
                color: palette.text_primary,
                underline: Stroke::new(1.5, palette.accent),
                ..Default::default()
            };
            job.append(pre, 0.0, pre_fmt);
        }
        if end < display_text.len() {
            job.append(&display_text[end..], 0.0, base_fmt);
        }
    } else {
        job.append(display_text, 0.0, base_fmt);
    }
}

#[allow(clippy::too_many_arguments)]
fn build_latex_highlight_job(
    text: &str,
    font_size: f32,
    palette: &ThemePalette,
    preedit_rel: Option<usize>,
    preedit_len: usize,
    _active_range: Option<std::ops::Range<usize>>,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let font_id = FontId::monospace(font_size);
    let bytes = text.as_bytes();
    let mut i = 0;

    let preedit_range = preedit_rel.map(|r| r..(r + preedit_len).min(text.len()));

    while i < bytes.len() {
        let in_preedit = preedit_range
            .as_ref()
            .is_some_and(|r| i >= r.start && i < r.end);

        if in_preedit {
            let r = preedit_range.as_ref().unwrap();
            let fmt = TextFormat {
                font_id: font_id.clone(),
                color: palette.text_primary,
                underline: Stroke::new(1.5, palette.accent),
                ..Default::default()
            };
            job.append(&text[r.start..r.end], 0.0, fmt);
            i = r.end;
            continue;
        }

        let b = bytes[i];
        let (end, color) = if b == b'%' {
            let mut j = i;
            while j < bytes.len() && bytes[j] != b'\n' {
                j += 1;
            }
            (j, palette.tex_comment)
        } else if b == b'$' {
            if i + 1 < bytes.len() && bytes[i + 1] == b'$' {
                (i + 2, palette.tex_delim)
            } else {
                (i + 1, palette.tex_delim)
            }
        } else if b == b'\\' {
            let mut j = i + 1;
            if j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                while j < bytes.len() && bytes[j].is_ascii_alphabetic() {
                    j += 1;
                }
            } else if j < bytes.len() {
                let ch = text[j..].chars().next().unwrap();
                j += ch.len_utf8();
            }
            (j, palette.tex_cmd)
        } else if matches!(b, b'{' | b'}' | b'[' | b']' | b'&' | b'_' | b'^') {
            (i + 1, palette.tex_brace)
        } else if b.is_ascii_digit() {
            let mut j = i;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b'.') {
                j += 1;
            }
            (j, palette.tex_number)
        } else {
            let ch = text[i..].chars().next().unwrap();
            (i + ch.len_utf8(), palette.text_primary)
        };

        let clamped_end = if let Some(r) = &preedit_range {
            if i < r.start && end > r.start {
                r.start
            } else {
                end
            }
        } else {
            end
        };

        job.append(
            &text[i..clamped_end],
            0.0,
            TextFormat {
                font_id: font_id.clone(),
                color,
                ..Default::default()
            },
        );
        i = clamped_end;
    }

    job
}

fn is_cjk_or_wide(c: char) -> bool {
    matches!(
        c as u32,
        0x2E80..=0x2FFF
            | 0x3000..=0x30FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFFEF
            | 0x20000..=0x2FA1F
    )
}

fn split_wrappable_tokens(s: &str) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut cur_start: Option<usize> = None;
    let mut cur_chars = 0usize;

    for (bi, ch) in s.char_indices() {
        let next_bi = bi + ch.len_utf8();
        if ch.is_whitespace() || is_cjk_or_wide(ch) {
            if let Some(st) = cur_start.take() {
                out.push((st, bi));
                cur_chars = 0;
            }
            out.push((bi, next_bi));
        } else {
            if cur_start.is_none() {
                cur_start = Some(bi);
            }
            cur_chars += 1;
            if cur_chars >= 20 {
                if let Some(st) = cur_start.take() {
                    out.push((st, next_bi));
                    cur_chars = 0;
                }
            }
        }
    }
    if let Some(st) = cur_start {
        out.push((st, s.len()));
    }
    out
}

#[allow(clippy::too_many_arguments)]
fn build_table_source_job(
    text: &str,
    font_size: f32,
    palette: &ThemePalette,
    is_separator_row: bool,
    preedit_rel: Option<usize>,
    preedit_len: usize,
    _active_range: Option<std::ops::Range<usize>>,
) -> LayoutJob {
    let mut job = LayoutJob::default();
    let font_id = FontId::monospace(font_size);
    let preedit_range = preedit_rel.map(|r| r..(r + preedit_len).min(text.len()));
    let bytes = text.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if let Some(r) = &preedit_range {
            if i >= r.start && i < r.end {
                job.append(
                    &text[r.start..r.end],
                    0.0,
                    TextFormat {
                        font_id: font_id.clone(),
                        color: palette.text_primary,
                        underline: Stroke::new(1.5, palette.accent),
                        ..Default::default()
                    },
                );
                i = r.end;
                continue;
            }
        }

        let ch = text[i..].chars().next().unwrap();
        let next_i = i + ch.len_utf8();
        let color = if ch == '|' || is_separator_row {
            palette.text_muted
        } else {
            palette.text_primary
        };
        job.append(
            &text[i..next_i],
            0.0,
            TextFormat {
                font_id: font_id.clone(),
                color,
                ..Default::default()
            },
        );
        i = next_i;
    }
    job
}

enum InlineImageState {
    NotImage,
    Ready {
        texture: egui::TextureHandle,
        size_px: Vec2,
    },
    Loading,
    Failed(String),
    Missing,
}

fn load_inline_image_state(
    ctx: &egui::Context,
    media: Option<&mut MediaRenderer>,
    target: &str,
    doc_path: Option<&Path>,
    vault_root: Option<&Path>,
) -> InlineImageState {
    let Some(media) = media else {
        return InlineImageState::NotImage;
    };
    let resolved = media.resolve_embed_path_cached(target, doc_path, vault_root);
    match resolved {
        Some(path) if is_image_path(&path) => match media.get_image_async(ctx, &path) {
            ImageSnapshot::Ready { texture, size_px } => {
                InlineImageState::Ready { texture, size_px }
            }
            ImageSnapshot::Loading => InlineImageState::Loading,
            ImageSnapshot::Failed(e) => InlineImageState::Failed(e),
        },
        Some(_) => InlineImageState::NotImage,
        None if is_image_target(target) => InlineImageState::Missing,
        None => InlineImageState::NotImage,
    }
}

fn fit_embedded_image_size(
    px_sz: Vec2,
    width_opt: Option<f32>,
    max_width: f32,
    max_height: f32,
) -> (f32, f32, bool) {
    let target_w = width_opt
        .map(|w| w.min(max_width).max(8.0))
        .unwrap_or(max_width);
    let nat_w = px_sz.x.max(1.0);
    let aspect = (px_sz.y / nat_w).clamp(0.1, 6.0);
    let draw_w = nat_w.min(target_w);
    let draw_h = (draw_w * aspect).min(max_height);
    let final_w = if draw_w * aspect > max_height {
        draw_h / aspect
    } else {
        draw_w
    };
    let display_break = final_w > 64.0 || draw_h > 48.0;
    (final_w, draw_h, display_break)
}

fn inline_image_caption(
    text: &str,
    alt_start: usize,
    alt_end: usize,
    target: &str,
    is_wiki: bool,
) -> Option<String> {
    if alt_end <= alt_start || alt_end > text.len() {
        return None;
    }
    let raw = text[alt_start..alt_end].trim();
    if raw.is_empty() || (is_wiki && raw == target.trim()) {
        return None;
    }
    let cleaned = if is_wiki {
        raw.to_string()
    } else {
        let (alt, _) = crate::document::parse_alt_and_width(raw);
        if alt.is_empty() {
            return None;
        }
        alt
    };
    Some(cleaned)
}

#[allow(clippy::too_many_arguments)]
fn paint_rendered_table_box(
    ui: &Ui,
    painter: &Painter,
    headers: &[String],
    alignments: &[TableAlign],
    rows: &[Vec<String>],
    col_left: f32,
    top_y: f32,
    col_width: f32,
    font_size: f32,
    editor_fonts: &EditorFonts,
    math_renderer: &mut MathRenderer,
    macros: &MacroRegistry,
    palette: &ThemePalette,
    dpr: f32,
    link_check: LinkCheck<'_>,
    mut media: Option<&mut MediaRenderer>,
    doc_path: Option<&Path>,
    vault_root: Option<&Path>,
    interactive_hover: bool,
    hover_pointer: &mut bool,
    mut link_hits_out: Option<&mut Vec<LinkHit>>,
) -> f32 {
    let num_cols = headers.len().max(1);
    let cell_font_size = (font_size * 0.93).max(12.5);
    let cell_pad_x = 12.0;
    let cell_pad_y = 8.0;
    let min_col_w = (col_width / num_cols as f32).min(64.0).max(36.0);

    // 1. Estimate natural width of each column to allocate proportional widths strictly inside col_width
    let mut natural_w = vec![min_col_w; num_cols];
    let measure_cell_natural = |ui: &Ui, cell: &str, is_header: bool| -> f32 {
        let mut job = LayoutJob::default();
        let fid = if is_header {
            editor_fonts.bold(cell_font_size)
        } else {
            editor_fonts.regular(cell_font_size)
        };
        job.append(
            cell,
            0.0,
            TextFormat {
                font_id: fid,
                color: palette.text_primary,
                ..Default::default()
            },
        );
        ui.fonts_mut(|f| f.layout_job(job)).size().x + cell_pad_x * 2.0 + 4.0
    };

    for (c, h) in headers.iter().enumerate() {
        natural_w[c] = natural_w[c].max(measure_cell_natural(ui, h, true));
    }
    for row in rows {
        for (c, cell) in row.iter().enumerate().take(num_cols) {
            natural_w[c] = natural_w[c].max(measure_cell_natural(ui, cell, false));
        }
    }

    let sum_nat: f32 = natural_w.iter().sum();
    let table_w = col_width;
    let mut col_widths = vec![min_col_w; num_cols];
    if sum_nat > 0.1 {
        let mut used = 0.0f32;
        for c in 0..num_cols {
            let w = if c + 1 == num_cols {
                (table_w - used).max(min_col_w)
            } else {
                (natural_w[c] / sum_nat * table_w).max(min_col_w)
            };
            col_widths[c] = w;
            used += w;
        }
        let total: f32 = col_widths.iter().sum();
        if total > table_w && total > 0.1 {
            let s = table_w / total;
            for w in &mut col_widths {
                *w *= s;
            }
        }
    }

    // 2. Layout cells (supporting bold/italic/code/strike/links AND inline $math$)
    enum CellContent {
        RichGalley {
            galley: Arc<Galley>,
            spans: Vec<crate::document::InlineSpan>,
            cell_len: usize,
            collapsed_map: Option<CollapsedMap>,
        },
        MathFlow {
            rows: Vec<Vec<TableFlowItem>>,
            row_heights: Vec<f32>,
            total_h: f32,
        },
    }
    struct TableFlowItem {
        x_off: f32,
        w: f32,
        h: f32,
        ascent: f32,
        kind: TableFlowKind,
        link: Option<LinkPayload>,
    }
    enum TableFlowKind {
        Galley(Arc<Galley>),
        Img(TextureId),
        EmbeddedImg(TextureId),
    }

    let layout_cell = |ui: &Ui,
                       math_renderer: &mut MathRenderer,
                       media: &mut Option<&mut MediaRenderer>,
                       cell: &str,
                       cell_w: f32,
                       is_header: bool|
     -> (CellContent, f32) {
        let inner_w = (cell_w - cell_pad_x * 2.0).max(20.0);
        let spans = parse_inlines(cell, 0);
        let has_math = spans
            .iter()
            .any(|s| matches!(s.kind, InlineSpanKind::Math { .. }));
        let has_image = media.is_some()
            && spans
                .iter()
                .any(|s| matches!(&s.kind, InlineSpanKind::Image { target, .. } if is_image_target(target)));
        let base_color = if is_header {
            palette.heading
        } else {
            palette.text_primary
        };

        if !has_math && !has_image {
            let (mut job, collapsed_map) = build_inline_rich_job(
                cell,
                &spans,
                0,
                cell_font_size,
                editor_fonts,
                is_header,
                base_color,
                palette,
                usize::MAX / 2,
                0,
                None,
                None,
                0,
                None,
                link_check,
            );
            job.wrap.max_width = inner_w;
            let galley = ui.fonts_mut(|f| f.layout_job(job));
            let h = galley.size().y.max(cell_font_size * 1.4);
            return (
                CellContent::RichGalley {
                    galley,
                    spans,
                    cell_len: cell.len(),
                    collapsed_map,
                },
                h,
            );
        }

        let mut flow_rows: Vec<Vec<TableFlowItem>> = Vec::new();
        let mut row_heights: Vec<f32> = Vec::new();
        let mut cur_row: Vec<TableFlowItem> = Vec::new();
        let mut x = 0.0f32;
        let base_asc = cell_font_size * 0.86;
        let base_desc = cell_font_size * 0.38;
        let mut max_asc = base_asc;
        let mut max_desc = base_desc;
        let line_min_h = cell_font_size * 1.45;
        let base_font = if is_header {
            editor_fonts.bold(cell_font_size)
        } else {
            editor_fonts.regular(cell_font_size)
        };

        let flush = |flow_rows: &mut Vec<Vec<TableFlowItem>>,
                     row_heights: &mut Vec<f32>,
                     cur_row: &mut Vec<TableFlowItem>,
                     max_asc: &mut f32,
                     max_desc: &mut f32,
                     x: &mut f32| {
            if cur_row.is_empty() {
                return;
            }
            let rh = (*max_asc + *max_desc + 2.0).max(line_min_h);
            flow_rows.push(std::mem::take(cur_row));
            row_heights.push(rh);
            *max_asc = base_asc;
            *max_desc = base_desc;
            *x = 0.0;
        };

        let push_text = |ui: &Ui,
                         txt: &str,
                         fmt: TextFormat,
                         link: Option<LinkPayload>,
                         flow_rows: &mut Vec<Vec<TableFlowItem>>,
                         row_heights: &mut Vec<f32>,
                         cur_row: &mut Vec<TableFlowItem>,
                         max_asc: &mut f32,
                         max_desc: &mut f32,
                         x: &mut f32| {
            for (ts, te) in split_wrappable_tokens(txt) {
                let mut job = LayoutJob::default();
                job.append(&txt[ts..te], 0.0, fmt.clone());
                let galley = ui.fonts_mut(|f| f.layout_job(job));
                let w = galley.size().x;
                let h = galley.size().y;
                if *x > 0.0 && *x + w > inner_w && !cur_row.is_empty() {
                    flush(flow_rows, row_heights, cur_row, max_asc, max_desc, x);
                }
                cur_row.push(TableFlowItem {
                    x_off: *x,
                    w,
                    h,
                    ascent: base_asc,
                    kind: TableFlowKind::Galley(galley),
                    link: link.clone(),
                });
                *x += w;
            }
        };

        let plain_fmt = TextFormat {
            font_id: base_font.clone(),
            color: base_color,
            ..Default::default()
        };

        let mut pos = 0usize;
        for span in &spans {
            if span.start > pos {
                push_text(
                    ui,
                    &cell[pos..span.start],
                    plain_fmt.clone(),
                    None,
                    &mut flow_rows,
                    &mut row_heights,
                    &mut cur_row,
                    &mut max_asc,
                    &mut max_desc,
                    &mut x,
                );
            }
            match &span.kind {
                InlineSpanKind::Math {
                    inner_start,
                    inner_end,
                } => {
                    let tex = cell[*inner_start..*inner_end].trim();
                    if let Ok(r) = math_renderer.get_or_render(
                        ui.ctx(),
                        tex,
                        macros,
                        cell_font_size * 1.18,
                        false,
                        palette.math_ink,
                        dpr,
                    ) {
                        let scale = if r.width_pt > inner_w {
                            (inner_w / r.width_pt).max(0.3)
                        } else {
                            1.0
                        };
                        let w = r.width_pt * scale;
                        let h = r.height_pt * scale;
                        let asc = r.ascent_pt * scale;
                        let desc = (h - asc).max(0.0);
                        if x > 0.0 && x + w > inner_w && !cur_row.is_empty() {
                            flush(
                                &mut flow_rows,
                                &mut row_heights,
                                &mut cur_row,
                                &mut max_asc,
                                &mut max_desc,
                                &mut x,
                            );
                        }
                        max_asc = max_asc.max(asc);
                        max_desc = max_desc.max(desc);
                        cur_row.push(TableFlowItem {
                            x_off: x,
                            w,
                            h,
                            ascent: asc,
                            kind: TableFlowKind::Img(r.texture.id()),
                            link: None,
                        });
                        x += w;
                    } else {
                        push_text(
                            ui,
                            &cell[span.start..span.end],
                            plain_fmt.clone(),
                            None,
                            &mut flow_rows,
                            &mut row_heights,
                            &mut cur_row,
                            &mut max_asc,
                            &mut max_desc,
                            &mut x,
                        );
                    }
                }
                InlineSpanKind::Bold {
                    inner_start,
                    inner_end,
                } => {
                    push_text(
                        ui,
                        &cell[*inner_start..*inner_end],
                        TextFormat {
                            font_id: editor_fonts.bold(cell_font_size),
                            color: palette.heading,
                            ..Default::default()
                        },
                        None,
                        &mut flow_rows,
                        &mut row_heights,
                        &mut cur_row,
                        &mut max_asc,
                        &mut max_desc,
                        &mut x,
                    );
                }
                InlineSpanKind::Italic {
                    inner_start,
                    inner_end,
                } => {
                    push_text(
                        ui,
                        &cell[*inner_start..*inner_end],
                        TextFormat {
                            font_id: base_font.clone(),
                            color: base_color,
                            italics: true,
                            ..Default::default()
                        },
                        None,
                        &mut flow_rows,
                        &mut row_heights,
                        &mut cur_row,
                        &mut max_asc,
                        &mut max_desc,
                        &mut x,
                    );
                }
                InlineSpanKind::BoldItalic {
                    inner_start,
                    inner_end,
                } => {
                    push_text(
                        ui,
                        &cell[*inner_start..*inner_end],
                        TextFormat {
                            font_id: editor_fonts.bold(cell_font_size),
                            color: palette.heading,
                            italics: true,
                            ..Default::default()
                        },
                        None,
                        &mut flow_rows,
                        &mut row_heights,
                        &mut cur_row,
                        &mut max_asc,
                        &mut max_desc,
                        &mut x,
                    );
                }
                InlineSpanKind::Code {
                    inner_start,
                    inner_end,
                } => {
                    push_text(
                        ui,
                        &cell[*inner_start..*inner_end],
                        TextFormat {
                            font_id: FontId::monospace(cell_font_size * 0.88),
                            color: palette.inline_code,
                            background: palette.bg_code,
                            ..Default::default()
                        },
                        None,
                        &mut flow_rows,
                        &mut row_heights,
                        &mut cur_row,
                        &mut max_asc,
                        &mut max_desc,
                        &mut x,
                    );
                }
                InlineSpanKind::Strikethrough {
                    inner_start,
                    inner_end,
                } => {
                    push_text(
                        ui,
                        &cell[*inner_start..*inner_end],
                        TextFormat {
                            font_id: base_font.clone(),
                            color: palette.text_muted,
                            strikethrough: Stroke::new(1.0, palette.text_muted),
                            ..Default::default()
                        },
                        None,
                        &mut flow_rows,
                        &mut row_heights,
                        &mut cur_row,
                        &mut max_asc,
                        &mut max_desc,
                        &mut x,
                    );
                }
                InlineSpanKind::Highlight {
                    inner_start,
                    inner_end,
                } => {
                    push_text(
                        ui,
                        &cell[*inner_start..*inner_end],
                        TextFormat {
                            font_id: base_font.clone(),
                            color: base_color,
                            background: highlight_bg(palette),
                            ..Default::default()
                        },
                        None,
                        &mut flow_rows,
                        &mut row_heights,
                        &mut cur_row,
                        &mut max_asc,
                        &mut max_desc,
                        &mut x,
                    );
                }
                InlineSpanKind::Comment { .. } => {}
                InlineSpanKind::FootnoteRef { label, .. } => {
                    let tag = format!("[{label}]");
                    push_text(
                        ui,
                        &tag,
                        TextFormat {
                            font_id: editor_fonts.bold((cell_font_size * 0.78).max(9.5)),
                            color: palette.accent,
                            ..Default::default()
                        },
                        Some(LinkPayload::Footnote {
                            label: label.clone(),
                            to_def: true,
                        }),
                        &mut flow_rows,
                        &mut row_heights,
                        &mut cur_row,
                        &mut max_asc,
                        &mut max_desc,
                        &mut x,
                    );
                }
                InlineSpanKind::Link {
                    label_start,
                    label_end,
                    url,
                } => {
                    let broken = !link_check.is_valid(url);
                    push_text(
                        ui,
                        &cell[*label_start..*label_end],
                        link_text_format(base_font.clone(), palette, broken),
                        Some(LinkPayload::Url {
                            target: url.clone(),
                            is_wikilink: false,
                        }),
                        &mut flow_rows,
                        &mut row_heights,
                        &mut cur_row,
                        &mut max_asc,
                        &mut max_desc,
                        &mut x,
                    );
                }
                InlineSpanKind::WikiLink {
                    target,
                    display_start,
                    display_end,
                } => {
                    let broken = !link_check.is_valid(target);
                    push_text(
                        ui,
                        &cell[*display_start..*display_end],
                        link_text_format(base_font.clone(), palette, broken),
                        Some(LinkPayload::Url {
                            target: target.clone(),
                            is_wikilink: true,
                        }),
                        &mut flow_rows,
                        &mut row_heights,
                        &mut cur_row,
                        &mut max_asc,
                        &mut max_desc,
                        &mut x,
                    );
                }
                InlineSpanKind::Image {
                    alt_start,
                    alt_end,
                    target,
                    is_wiki,
                    width,
                } => match load_inline_image_state(
                    ui.ctx(),
                    media.as_deref_mut(),
                    target,
                    doc_path,
                    vault_root,
                ) {
                    InlineImageState::Ready { texture, size_px } => {
                        let (iw, ih, display_break) =
                            fit_embedded_image_size(size_px, *width, inner_w, 220.0);
                        if display_break && !cur_row.is_empty() {
                            flush(
                                &mut flow_rows,
                                &mut row_heights,
                                &mut cur_row,
                                &mut max_asc,
                                &mut max_desc,
                                &mut x,
                            );
                        } else if !cur_row.is_empty() && x + iw > inner_w {
                            flush(
                                &mut flow_rows,
                                &mut row_heights,
                                &mut cur_row,
                                &mut max_asc,
                                &mut max_desc,
                                &mut x,
                            );
                        }
                        let asc = if display_break {
                            ih + 2.0
                        } else {
                            (ih * 0.85).max(base_asc)
                        };
                        let desc = if display_break {
                            2.0
                        } else {
                            (ih * 0.15).max(base_desc)
                        };
                        max_asc = max_asc.max(asc);
                        max_desc = max_desc.max(desc);
                        cur_row.push(TableFlowItem {
                            x_off: x,
                            w: iw,
                            h: ih,
                            ascent: asc,
                            kind: TableFlowKind::EmbeddedImg(texture.id()),
                            link: None,
                        });
                        x += iw;
                        if display_break {
                            flush(
                                &mut flow_rows,
                                &mut row_heights,
                                &mut cur_row,
                                &mut max_asc,
                                &mut max_desc,
                                &mut x,
                            );
                        }
                    }
                    InlineImageState::Loading => {
                        push_text(
                            ui,
                            "加载图片…",
                            TextFormat {
                                font_id: base_font.clone(),
                                color: palette.text_muted,
                                italics: true,
                                ..Default::default()
                            },
                            None,
                            &mut flow_rows,
                            &mut row_heights,
                            &mut cur_row,
                            &mut max_asc,
                            &mut max_desc,
                            &mut x,
                        );
                    }
                    InlineImageState::Failed(_) | InlineImageState::Missing => {
                        push_text(
                            ui,
                            &format!("[缺少图片: {target}]"),
                            TextFormat {
                                font_id: base_font.clone(),
                                color: palette.danger,
                                ..Default::default()
                            },
                            None,
                            &mut flow_rows,
                            &mut row_heights,
                            &mut cur_row,
                            &mut max_asc,
                            &mut max_desc,
                            &mut x,
                        );
                    }
                    InlineImageState::NotImage => {
                        let broken = !link_check.is_valid(target);
                        let lbl = if *alt_end > *alt_start {
                            &cell[*alt_start..*alt_end]
                        } else {
                            target.as_str()
                        };
                        let mut fmt = link_text_format(base_font.clone(), palette, broken);
                        fmt.italics = true;
                        push_text(
                            ui,
                            lbl,
                            fmt,
                            Some(LinkPayload::Url {
                                target: target.clone(),
                                is_wikilink: *is_wiki,
                            }),
                            &mut flow_rows,
                            &mut row_heights,
                            &mut cur_row,
                            &mut max_asc,
                            &mut max_desc,
                            &mut x,
                        );
                    }
                },
            }
            pos = span.end;
        }
        if pos < cell.len() {
            push_text(
                ui,
                &cell[pos..],
                plain_fmt,
                None,
                &mut flow_rows,
                &mut row_heights,
                &mut cur_row,
                &mut max_asc,
                &mut max_desc,
                &mut x,
            );
        }
        flush(
            &mut flow_rows,
            &mut row_heights,
            &mut cur_row,
            &mut max_asc,
            &mut max_desc,
            &mut x,
        );

        let total_h: f32 = row_heights.iter().sum::<f32>().max(line_min_h);
        (
            CellContent::MathFlow {
                rows: flow_rows,
                row_heights,
                total_h,
            },
            total_h,
        )
    };

    let mut header_cells = Vec::with_capacity(num_cols);
    let mut header_h = cell_font_size * 1.45;
    for (c, h_txt) in headers.iter().enumerate() {
        let (content, ch) =
            layout_cell(ui, math_renderer, &mut media, h_txt, col_widths[c], true);
        header_h = header_h.max(ch);
        header_cells.push(content);
    }
    let header_row_h = header_h + cell_pad_y * 2.0;

    let mut body_laid: Vec<(Vec<CellContent>, f32)> = Vec::with_capacity(rows.len());
    for row in rows {
        let mut r_cells = Vec::with_capacity(num_cols);
        let mut rh = cell_font_size * 1.45;
        for c in 0..num_cols {
            let txt = row.get(c).map(|s| s.as_str()).unwrap_or("");
            let (content, ch) =
                layout_cell(ui, math_renderer, &mut media, txt, col_widths[c], false);
            rh = rh.max(ch);
            r_cells.push(content);
        }
        body_laid.push((r_cells, rh + cell_pad_y * 2.0));
    }

    let total_table_h = header_row_h + body_laid.iter().map(|(_, h)| *h).sum::<f32>();
    let table_rect = Rect::from_min_size(Pos2::new(col_left, top_y), Vec2::new(table_w, total_table_h));

    let header_rect =
        Rect::from_min_size(Pos2::new(col_left, top_y), Vec2::new(table_w, header_row_h));
    painter.rect_filled(
        header_rect,
        CornerRadius {
            nw: 6,
            ne: 6,
            sw: if body_laid.is_empty() { 6 } else { 0 },
            se: if body_laid.is_empty() { 6 } else { 0 },
        },
        palette.bg_code,
    );

    let mut paint_cell = |content: &CellContent,
                          cell_rect: Rect,
                          align: TableAlign,
                          base_color: Color32| {
        let inner_w = (cell_rect.width() - cell_pad_x * 2.0).max(1.0);
        match content {
            CellContent::RichGalley {
                galley,
                spans,
                cell_len,
                collapsed_map,
            } => {
                let gw = galley.size().x;
                let gh = galley.size().y;
                let x = match align {
                    TableAlign::Left => cell_rect.left() + cell_pad_x,
                    TableAlign::Center => {
                        cell_rect.left() + cell_pad_x + ((inner_w - gw) * 0.5).max(0.0)
                    }
                    TableAlign::Right => {
                        cell_rect.left() + cell_pad_x + (inner_w - gw).max(0.0)
                    }
                };
                let y = cell_rect.center().y - gh * 0.5;
                let text_pos = Pos2::new(x, y);
                painter.galley(text_pos, Arc::clone(galley), base_color);
                if let Some(hits) = link_hits_out.as_deref_mut() {
                    collect_galley_link_hits(
                        galley,
                        text_pos,
                        inner_w,
                        spans,
                        0,
                        *cell_len,
                        collapsed_map.as_deref(),
                        |_| true,
                        hits,
                    );
                }
            }
            CellContent::MathFlow {
                rows,
                row_heights,
                total_h,
            } => {
                let mut ry = cell_rect.center().y - total_h * 0.5;
                let base_asc = cell_font_size * 0.86;
                for (r_items, &rh) in rows.iter().zip(row_heights.iter()) {
                    let line_w = r_items.last().map(|it| it.x_off + it.w).unwrap_or(0.0);
                    let x_shift = match align {
                        TableAlign::Left => cell_rect.left() + cell_pad_x,
                        TableAlign::Center => {
                            cell_rect.left() + cell_pad_x + ((inner_w - line_w) * 0.5).max(0.0)
                        }
                        TableAlign::Right => {
                            cell_rect.left() + cell_pad_x + (inner_w - line_w).max(0.0)
                        }
                    };
                    let max_asc = r_items
                        .iter()
                        .map(|it| it.ascent)
                        .fold(base_asc, f32::max);
                    let baseline_y = ry + max_asc;
                    for it in r_items {
                        match &it.kind {
                            TableFlowKind::Galley(g) => {
                                let pos = Pos2::new(x_shift + it.x_off, baseline_y - base_asc);
                                painter.galley(pos, Arc::clone(g), base_color);
                                if let (Some(hits), Some(payload)) =
                                    (link_hits_out.as_deref_mut(), &it.link)
                                {
                                    hits.push(LinkHit {
                                        rect: Rect::from_min_size(pos, Vec2::new(it.w, it.h)),
                                        payload: payload.clone(),
                                    });
                                }
                            }
                            TableFlowKind::Img(tex_id) => {
                                let rect = Rect::from_min_size(
                                    Pos2::new(x_shift + it.x_off, baseline_y - it.ascent),
                                    Vec2::new(it.w, it.h),
                                );
                                painter.image(
                                    *tex_id,
                                    rect,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                            }
                            TableFlowKind::EmbeddedImg(tex_id) => {
                                let rect = Rect::from_min_size(
                                    Pos2::new(x_shift + it.x_off, baseline_y - it.ascent),
                                    Vec2::new(it.w, it.h),
                                );
                                painter.rect_filled(rect, CornerRadius::same(4), palette.bg_code);
                                painter.image(
                                    *tex_id,
                                    rect,
                                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                                    Color32::WHITE,
                                );
                                painter.rect_stroke(
                                    rect,
                                    CornerRadius::same(4),
                                    Stroke::new(1.0, palette.border),
                                    StrokeKind::Inside,
                                );
                            }
                        }
                    }
                    ry += rh;
                }
            }
        }
    };

    let mut cx = col_left;
    for (c, cell) in header_cells.iter().enumerate() {
        let cr = Rect::from_min_size(Pos2::new(cx, top_y), Vec2::new(col_widths[c], header_row_h));
        let align = alignments.get(c).copied().unwrap_or(TableAlign::Left);
        paint_cell(cell, cr, align, palette.heading);
        cx += col_widths[c];
    }

    let mut cur_y = top_y + header_row_h;
    if !body_laid.is_empty() {
        painter.line_segment(
            [Pos2::new(col_left, cur_y), Pos2::new(col_left + table_w, cur_y)],
            Stroke::new(1.0, palette.border),
        );
    }

    for (ri, (r_cells, rh)) in body_laid.iter().enumerate() {
        let mut bx = col_left;
        for (c, cell) in r_cells.iter().enumerate() {
            let cr = Rect::from_min_size(Pos2::new(bx, cur_y), Vec2::new(col_widths[c], *rh));
            let align = alignments.get(c).copied().unwrap_or(TableAlign::Left);
            paint_cell(cell, cr, align, palette.text_primary);
            bx += col_widths[c];
        }
        cur_y += *rh;
        if ri + 1 < body_laid.len() {
            painter.line_segment(
                [Pos2::new(col_left, cur_y), Pos2::new(col_left + table_w, cur_y)],
                Stroke::new(1.0, palette.border_subtle),
            );
        }
    }

    let mut vx = col_left;
    for w in col_widths.iter().take(num_cols.saturating_sub(1)) {
        vx += *w;
        painter.line_segment(
            [Pos2::new(vx, top_y), Pos2::new(vx, top_y + total_table_h)],
            Stroke::new(1.0, palette.border_subtle),
        );
    }

    let pointer_pos = ui.input(|i| i.pointer.hover_pos());
    let hovered = interactive_hover && pointer_pos.is_some_and(|p| table_rect.contains(p));
    painter.rect_stroke(
        table_rect,
        CornerRadius::same(6),
        Stroke::new(
            1.0,
            if hovered {
                palette.border_strong
            } else {
                palette.border
            },
        ),
        StrokeKind::Inside,
    );

    if hovered {
        *hover_pointer = true;
        let btn_rect = Rect::from_center_size(
            Pos2::new(table_rect.right() - 16.0, table_rect.top() + 14.0),
            Vec2::splat(20.0),
        );
        let btn_hovered = pointer_pos.is_some_and(|p| btn_rect.contains(p));
        painter.rect_filled(
            btn_rect,
            CornerRadius::same(4),
            if btn_hovered {
                palette.bg_tab_hover
            } else {
                palette.bg_code
            },
        );
        let icon_rect = Rect::from_center_size(btn_rect.center(), Vec2::splat(12.5));
        paint_icon(
            painter,
            icon_rect,
            Icon::CodeSource,
            if btn_hovered {
                palette.text_primary
            } else {
                palette.text_secondary
            },
        );
    }

    total_table_h
}

#[allow(clippy::too_many_arguments)]
fn build_inline_rich_job(
    display_text: &str,
    inlines: &[crate::document::InlineSpan],
    hide_prefix: usize,
    font_size: f32,
    editor_fonts: &EditorFonts,
    base_bold: bool,
    base_color: Color32,
    palette: &ThemePalette,
    line_byte_start: usize,
    cursor_byte: usize,
    selection: Option<(usize, usize)>,
    preedit_rel: Option<usize>,
    preedit_len: usize,
    active_range: Option<std::ops::Range<usize>>,
    link_check: LinkCheck<'_>,
) -> (LayoutJob, Option<CollapsedMap>) {
    let base_font = if base_bold {
        editor_fonts.bold(font_size)
    } else {
        editor_fonts.regular(font_size)
    };

    if preedit_len > 0 || inlines.is_empty() {
        let mut job = LayoutJob::default();
        append_text_with_preedit(
            &mut job,
            display_text,
            base_font,
            base_color,
            palette,
            preedit_rel,
            preedit_len,
            active_range,
        );
        return (job, None);
    }

    let mut job = LayoutJob::default();
    let mut map: CollapsedMap = Vec::new();
    let mut g_pos = 0usize;
    let mut pos = 0usize;
    let total_len = display_text.len();

    let push_slice = |job: &mut LayoutJob,
                      map: &mut CollapsedMap,
                      g_pos: &mut usize,
                      raw_start: usize,
                      slice: &str,
                      fmt: TextFormat| {
        if slice.is_empty() {
            return;
        }
        let gs = *g_pos;
        let ge = gs + slice.len();
        job.append(slice, 0.0, fmt);
        map.push((gs, ge, raw_start));
        *g_pos = ge;
    };

    for span in inlines {
        let rel_s = span.start.saturating_sub(hide_prefix);
        let rel_e = span.end.saturating_sub(hide_prefix);
        if span.end <= hide_prefix || rel_s >= total_len || rel_s < pos {
            continue;
        }
        let end = rel_e.min(total_len);
        if rel_s > pos {
            push_slice(
                &mut job,
                &mut map,
                &mut g_pos,
                pos,
                &display_text[pos..rel_s],
                TextFormat {
                    font_id: base_font.clone(),
                    color: base_color,
                    ..Default::default()
                },
            );
        }

        let abs_s = line_byte_start.saturating_add(span.start);
        let abs_e = line_byte_start.saturating_add(span.end);
        // Only reveal delimiters when cursor/selection actually touches this span
        let span_active = span_contains_cursor(abs_s, abs_e, cursor_byte, selection);

        let dim_fmt = TextFormat {
            font_id: editor_fonts.regular(font_size * 0.92),
            color: palette.text_muted,
            ..Default::default()
        };

        match &span.kind {
            InlineSpanKind::Code {
                inner_start,
                inner_end,
            } => {
                let is_s = inner_start.saturating_sub(hide_prefix).min(end);
                let is_e = inner_end.saturating_sub(hide_prefix).min(end);
                if span_active && is_s > rel_s {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        rel_s,
                        &display_text[rel_s..is_s],
                        dim_fmt.clone(),
                    );
                }
                push_slice(
                    &mut job,
                    &mut map,
                    &mut g_pos,
                    is_s,
                    &display_text[is_s..is_e],
                    TextFormat {
                        font_id: FontId::monospace(font_size * 0.88),
                        color: palette.inline_code,
                        background: palette.bg_code,
                        ..Default::default()
                    },
                );
                if span_active && end > is_e {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        is_e,
                        &display_text[is_e..end],
                        dim_fmt.clone(),
                    );
                }
            }
            InlineSpanKind::BoldItalic {
                inner_start,
                inner_end,
            } => {
                let is_s = inner_start.saturating_sub(hide_prefix).min(end);
                let is_e = inner_end.saturating_sub(hide_prefix).min(end);
                if span_active && is_s > rel_s {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        rel_s,
                        &display_text[rel_s..is_s],
                        dim_fmt.clone(),
                    );
                }
                push_slice(
                    &mut job,
                    &mut map,
                    &mut g_pos,
                    is_s,
                    &display_text[is_s..is_e],
                    TextFormat {
                        font_id: editor_fonts.bold(font_size),
                        color: palette.heading,
                        italics: true,
                        ..Default::default()
                    },
                );
                if span_active && end > is_e {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        is_e,
                        &display_text[is_e..end],
                        dim_fmt.clone(),
                    );
                }
            }
            InlineSpanKind::Bold {
                inner_start,
                inner_end,
            } => {
                let is_s = inner_start.saturating_sub(hide_prefix).min(end);
                let is_e = inner_end.saturating_sub(hide_prefix).min(end);
                if span_active && is_s > rel_s {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        rel_s,
                        &display_text[rel_s..is_s],
                        dim_fmt.clone(),
                    );
                }
                push_slice(
                    &mut job,
                    &mut map,
                    &mut g_pos,
                    is_s,
                    &display_text[is_s..is_e],
                    TextFormat {
                        font_id: editor_fonts.bold(font_size),
                        color: palette.heading,
                        ..Default::default()
                    },
                );
                if span_active && end > is_e {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        is_e,
                        &display_text[is_e..end],
                        dim_fmt.clone(),
                    );
                }
            }
            InlineSpanKind::Italic {
                inner_start,
                inner_end,
            } => {
                let is_s = inner_start.saturating_sub(hide_prefix).min(end);
                let is_e = inner_end.saturating_sub(hide_prefix).min(end);
                if span_active && is_s > rel_s {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        rel_s,
                        &display_text[rel_s..is_s],
                        dim_fmt.clone(),
                    );
                }
                push_slice(
                    &mut job,
                    &mut map,
                    &mut g_pos,
                    is_s,
                    &display_text[is_s..is_e],
                    TextFormat {
                        font_id: base_font.clone(),
                        color: base_color,
                        italics: true,
                        ..Default::default()
                    },
                );
                if span_active && end > is_e {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        is_e,
                        &display_text[is_e..end],
                        dim_fmt.clone(),
                    );
                }
            }
            InlineSpanKind::Strikethrough {
                inner_start,
                inner_end,
            } => {
                let is_s = inner_start.saturating_sub(hide_prefix).min(end);
                let is_e = inner_end.saturating_sub(hide_prefix).min(end);
                if span_active && is_s > rel_s {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        rel_s,
                        &display_text[rel_s..is_s],
                        dim_fmt.clone(),
                    );
                }
                push_slice(
                    &mut job,
                    &mut map,
                    &mut g_pos,
                    is_s,
                    &display_text[is_s..is_e],
                    TextFormat {
                        font_id: base_font.clone(),
                        color: palette.text_muted,
                        strikethrough: Stroke::new(1.0, palette.text_muted),
                        ..Default::default()
                    },
                );
                if span_active && end > is_e {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        is_e,
                        &display_text[is_e..end],
                        dim_fmt.clone(),
                    );
                }
            }
            InlineSpanKind::Highlight {
                inner_start,
                inner_end,
            } => {
                let is_s = inner_start.saturating_sub(hide_prefix).min(end);
                let is_e = inner_end.saturating_sub(hide_prefix).min(end);
                if span_active && is_s > rel_s {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        rel_s,
                        &display_text[rel_s..is_s],
                        dim_fmt.clone(),
                    );
                }
                push_slice(
                    &mut job,
                    &mut map,
                    &mut g_pos,
                    is_s,
                    &display_text[is_s..is_e],
                    TextFormat {
                        font_id: base_font.clone(),
                        color: base_color,
                        background: highlight_bg(palette),
                        ..Default::default()
                    },
                );
                if span_active && end > is_e {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        is_e,
                        &display_text[is_e..end],
                        dim_fmt.clone(),
                    );
                }
            }
            InlineSpanKind::Comment { .. } => {
                if span_active {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        rel_s,
                        &display_text[rel_s..end],
                        TextFormat {
                            font_id: editor_fonts.regular(font_size * 0.92),
                            color: palette.text_muted.gamma_multiply(0.65),
                            italics: true,
                            ..Default::default()
                        },
                    );
                }
            }
            InlineSpanKind::FootnoteRef {
                inner_start,
                inner_end,
                ..
            } => {
                let is_s = inner_start.saturating_sub(hide_prefix).min(end);
                let is_e = inner_end.saturating_sub(hide_prefix).min(end);
                if span_active {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        rel_s,
                        &display_text[rel_s..end],
                        dim_fmt.clone(),
                    );
                } else {
                    let fn_fmt = TextFormat {
                        font_id: editor_fonts.bold((font_size * 0.78).max(10.0)),
                        color: palette.accent,
                        ..Default::default()
                    };
                    if rel_s < end {
                        push_slice(
                            &mut job,
                            &mut map,
                            &mut g_pos,
                            rel_s,
                            &display_text[rel_s..rel_s + 1],
                            fn_fmt.clone(),
                        );
                    }
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        is_s,
                        &display_text[is_s..is_e],
                        fn_fmt.clone(),
                    );
                    if end > is_e {
                        push_slice(
                            &mut job,
                            &mut map,
                            &mut g_pos,
                            end - 1,
                            &display_text[end - 1..end],
                            fn_fmt,
                        );
                    }
                }
            }
            InlineSpanKind::Math { .. } => {
                let sub = build_latex_highlight_job(
                    &display_text[rel_s..end],
                    font_size * 0.94,
                    palette,
                    None,
                    0,
                    None,
                );
                for sec in sub.sections {
                    let s0 = rel_s + sec.byte_range.start.0;
                    let s1 = rel_s + sec.byte_range.end.0;
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        s0,
                        &display_text[s0..s1],
                        sec.format,
                    );
                }
            }
            InlineSpanKind::WikiLink {
                target,
                display_start,
                display_end,
            } => {
                let broken = !link_check.is_valid(target);
                let is_s = display_start.saturating_sub(hide_prefix).min(end);
                let is_e = display_end.saturating_sub(hide_prefix).min(end);
                if span_active && is_s > rel_s {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        rel_s,
                        &display_text[rel_s..is_s],
                        dim_fmt.clone(),
                    );
                }
                push_slice(
                    &mut job,
                    &mut map,
                    &mut g_pos,
                    is_s,
                    &display_text[is_s..is_e],
                    link_text_format(base_font.clone(), palette, broken),
                );
                if span_active && end > is_e {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        is_e,
                        &display_text[is_e..end],
                        dim_fmt.clone(),
                    );
                }
            }
            InlineSpanKind::Link {
                label_start,
                label_end,
                url,
            } => {
                let broken = !link_check.is_valid(url);
                let is_s = label_start.saturating_sub(hide_prefix).min(end);
                let is_e = label_end.saturating_sub(hide_prefix).min(end);
                if span_active && is_s > rel_s {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        rel_s,
                        &display_text[rel_s..is_s],
                        dim_fmt.clone(),
                    );
                }
                push_slice(
                    &mut job,
                    &mut map,
                    &mut g_pos,
                    is_s,
                    &display_text[is_s..is_e],
                    link_text_format(base_font.clone(), palette, broken),
                );
                if span_active && end > is_e {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        is_e,
                        &display_text[is_e..end],
                        dim_fmt.clone(),
                    );
                }
            }
            InlineSpanKind::Image {
                alt_start,
                alt_end,
                target,
                ..
            } => {
                let broken = !link_check.is_valid(target);
                let is_s = alt_start.saturating_sub(hide_prefix).min(end);
                let is_e = alt_end.saturating_sub(hide_prefix).min(end);
                let mut img_fmt = link_text_format(base_font.clone(), palette, broken);
                img_fmt.italics = true;
                if span_active {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        rel_s,
                        &display_text[rel_s..end],
                        dim_fmt.clone(),
                    );
                } else if is_e > is_s {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        is_s,
                        &display_text[is_s..is_e],
                        img_fmt,
                    );
                } else {
                    push_slice(
                        &mut job,
                        &mut map,
                        &mut g_pos,
                        rel_s,
                        &display_text[rel_s..end],
                        img_fmt,
                    );
                }
            }
        }
        pos = end;
    }

    if pos < total_len {
        push_slice(
            &mut job,
            &mut map,
            &mut g_pos,
            pos,
            &display_text[pos..total_len],
            TextFormat {
                font_id: base_font,
                color: base_color,
                ..Default::default()
            },
        );
    }

    let has_collapse = g_pos != total_len;
    (job, if has_collapse { Some(map) } else { None })
}

#[allow(clippy::too_many_arguments)]
fn append_highlighted_line(
    job: &mut LayoutJob,
    display_text: &str,
    spans: &[crate::code_highlight::HighlightSpan],
    mono_size: f32,
    code_theme: &crate::theme::CodeTheme,
    preedit_rel: Option<usize>,
    preedit_len: usize,
    active_range_chars: Option<std::ops::Range<usize>>,
    palette: &ThemePalette,
) {
    // If an IME preedit string is currently inserted into this line, fall back cleanly to flat highlight
    // so byte indices never shift out of sync with the lexer spans.
    if preedit_rel.is_some() && preedit_len > 0 {
        append_text_with_preedit(
            job,
            display_text,
            FontId::monospace(mono_size),
            code_theme.plain,
            palette,
            preedit_rel,
            preedit_len,
            active_range_chars,
        );
        return;
    }
    let font_id = FontId::monospace(mono_size);
    let mut cur = 0usize;
    let total = display_text.len();
    for sp in spans {
        let s = sp.start.min(total);
        let e = sp.end.min(total);
        if s > cur && display_text.is_char_boundary(cur) && display_text.is_char_boundary(s) {
            job.append(
                &display_text[cur..s],
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: code_theme.plain,
                    ..Default::default()
                },
            );
        }
        if e > s && display_text.is_char_boundary(s) && display_text.is_char_boundary(e) {
            job.append(
                &display_text[s..e],
                0.0,
                TextFormat {
                    font_id: font_id.clone(),
                    color: sp.kind.color(code_theme),
                    ..Default::default()
                },
            );
        }
        cur = e;
    }
    if cur < total && display_text.is_char_boundary(cur) {
        job.append(
            &display_text[cur..],
            0.0,
            TextFormat {
                font_id,
                color: code_theme.plain,
                ..Default::default()
            },
        );
    }
}

#[allow(clippy::too_many_arguments)]
#[allow(clippy::too_many_arguments)]
fn paint_callout_math_paragraph(
    ui: &Ui,
    painter: &Painter,
    text: &str,
    spans: &[crate::document::InlineSpan],
    x_start: f32,
    y_start: f32,
    max_width: f32,
    font_size: f32,
    editor_fonts: &EditorFonts,
    palette: &ThemePalette,
    math_renderer: &mut MathRenderer,
    macros: &MacroRegistry,
    dpr: f32,
    link_check: LinkCheck<'_>,
    mut media: Option<&mut MediaRenderer>,
    doc_path: Option<&Path>,
    vault_root: Option<&Path>,
    link_hits: &mut Vec<LinkHit>,
) -> f32 {
    enum Piece {
        Text(Arc<Galley>, f32, f32, Option<LinkPayload>),
        Math(egui::TextureId, Vec2, f32),
        EmbeddedImg {
            tex_id: egui::TextureId,
            size: Vec2,
            caption: Option<String>,
            display_break: bool,
        },
        ImgPlaceholder {
            msg: String,
            is_error: bool,
            size: Vec2,
        },
    }
    let mut pieces: Vec<Piece> = Vec::new();
    let base_fmt = TextFormat {
        font_id: editor_fonts.regular(font_size),
        color: palette.text_primary,
        ..Default::default()
    };
    let push_txt = |ui: &Ui, s: &str, fmt: TextFormat, link: Option<LinkPayload>, out: &mut Vec<Piece>| {
        for (ts, te) in split_wrappable_tokens(s) {
            let tok = &s[ts..te];
            let mut job = LayoutJob::default();
            job.append(tok, 0.0, fmt.clone());
            let g = ui.fonts_mut(|f| f.layout_job(job));
            let w = g.size().x;
            let h = g.size().y.max(font_size * 1.25);
            out.push(Piece::Text(g, w, h, link.clone()));
        }
    };

    let mut cur = 0usize;
    for sp in spans {
        if sp.start > cur {
            push_txt(ui, &text[cur..sp.start], base_fmt.clone(), None, &mut pieces);
        }
        match &sp.kind {
            InlineSpanKind::Math { inner_start, inner_end } => {
                let tex = text[*inner_start..*inner_end].trim();
                match math_renderer.get_or_render(ui.ctx(), tex, macros, font_size * 1.04, false, palette.math_ink, dpr) {
                    Ok(r) => pieces.push(Piece::Math(
                        r.texture.id(),
                        Vec2::new(r.width_pt, r.height_pt),
                        r.ascent_pt,
                    )),
                    Err(_) => push_txt(ui, &format!("${tex}$"), TextFormat { font_id: FontId::monospace(font_size * 0.9), color: palette.danger, ..Default::default() }, None, &mut pieces),
                }
            }
            InlineSpanKind::Bold { inner_start, inner_end } => {
                push_txt(ui, &text[*inner_start..*inner_end], TextFormat { font_id: editor_fonts.bold(font_size), color: palette.text_primary, ..Default::default() }, None, &mut pieces);
            }
            InlineSpanKind::Italic { inner_start, inner_end } => {
                push_txt(ui, &text[*inner_start..*inner_end], TextFormat { font_id: editor_fonts.regular(font_size), color: palette.text_primary, italics: true, ..Default::default() }, None, &mut pieces);
            }
            InlineSpanKind::BoldItalic { inner_start, inner_end } => {
                push_txt(ui, &text[*inner_start..*inner_end], TextFormat { font_id: editor_fonts.bold(font_size), color: palette.text_primary, italics: true, ..Default::default() }, None, &mut pieces);
            }
            InlineSpanKind::Strikethrough { inner_start, inner_end } => {
                push_txt(ui, &text[*inner_start..*inner_end], TextFormat { font_id: editor_fonts.regular(font_size), color: palette.text_muted, strikethrough: Stroke::new(1.0, palette.text_muted), ..Default::default() }, None, &mut pieces);
            }
            InlineSpanKind::Highlight { inner_start, inner_end } => {
                push_txt(ui, &text[*inner_start..*inner_end], TextFormat { font_id: editor_fonts.regular(font_size), color: palette.text_primary, background: highlight_bg(palette), ..Default::default() }, None, &mut pieces);
            }
            InlineSpanKind::Comment { .. } => {}
            InlineSpanKind::FootnoteRef { label, .. } => {
                let tag = format!("[{label}]");
                push_txt(ui, &tag, TextFormat { font_id: editor_fonts.bold((font_size * 0.78).max(9.5)), color: palette.accent, ..Default::default() }, Some(LinkPayload::Footnote { label: label.clone(), to_def: true }), &mut pieces);
            }
            InlineSpanKind::Code { inner_start, inner_end } => {
                push_txt(ui, &text[*inner_start..*inner_end], TextFormat { font_id: FontId::monospace(font_size * 0.88), color: palette.inline_code, background: palette.bg_code, ..Default::default() }, None, &mut pieces);
            }
            InlineSpanKind::WikiLink { target, display_start, display_end } => {
                let broken = !link_check.is_valid(target);
                push_txt(ui, &text[*display_start..*display_end], link_text_format(editor_fonts.regular(font_size), palette, broken), Some(LinkPayload::Url { target: target.clone(), is_wikilink: true }), &mut pieces);
            }
            InlineSpanKind::Link { label_start, label_end, url } => {
                let broken = !link_check.is_valid(url);
                push_txt(ui, &text[*label_start..*label_end], link_text_format(editor_fonts.regular(font_size), palette, broken), Some(LinkPayload::Url { target: url.clone(), is_wikilink: false }), &mut pieces);
            }
            InlineSpanKind::Image { alt_start, alt_end, target, is_wiki, width } => {
                match load_inline_image_state(
                    ui.ctx(),
                    media.as_deref_mut(),
                    target,
                    doc_path,
                    vault_root,
                ) {
                    InlineImageState::Ready { texture, size_px } => {
                        let (iw, ih, display_break) =
                            fit_embedded_image_size(size_px, *width, max_width, 520.0);
                        let caption = inline_image_caption(
                            text,
                            *alt_start,
                            *alt_end,
                            target,
                            *is_wiki,
                        );
                        pieces.push(Piece::EmbeddedImg {
                            tex_id: texture.id(),
                            size: Vec2::new(iw, ih),
                            caption,
                            display_break,
                        });
                    }
                    InlineImageState::Loading => {
                        pieces.push(Piece::ImgPlaceholder {
                            msg: "正在加载图片…".to_string(),
                            is_error: false,
                            size: Vec2::new(max_width.min(280.0), 80.0),
                        });
                    }
                    InlineImageState::Failed(err) => {
                        pieces.push(Piece::ImgPlaceholder {
                            msg: format!("图片加载失败: {err}"),
                            is_error: true,
                            size: Vec2::new(max_width, 36.0),
                        });
                    }
                    InlineImageState::Missing => {
                        pieces.push(Piece::ImgPlaceholder {
                            msg: format!("⚠  未找到图片: {target}"),
                            is_error: true,
                            size: Vec2::new(max_width, 36.0),
                        });
                    }
                    InlineImageState::NotImage => {
                        let broken = !link_check.is_valid(target);
                        let lbl = if *alt_end > *alt_start { &text[*alt_start..*alt_end] } else { target.as_str() };
                        let mut fmt = link_text_format(editor_fonts.regular(font_size), palette, broken);
                        fmt.italics = true;
                        push_txt(ui, lbl, fmt, Some(LinkPayload::Url { target: target.clone(), is_wikilink: *is_wiki }), &mut pieces);
                    }
                }
            }
        }
        cur = sp.end;
    }
    if cur < text.len() {
        push_txt(ui, &text[cur..], base_fmt, None, &mut pieces);
    }

    let mut rows: Vec<(Vec<(f32, Piece)>, f32, f32)> = Vec::new();
    let mut cur_row: Vec<(f32, Piece)> = Vec::new();
    let mut x = 0.0f32;
    let mut asc = font_size * 0.86;
    let mut desc = font_size * 0.36;
    for p in pieces {
        let (pw, pa, pd, force_break) = match &p {
            Piece::Text(_, w, h, _) => (*w, font_size * 0.86, (h - font_size * 0.86).max(font_size * 0.36), false),
            Piece::Math(_, sz, base) => (sz.x, *base, (sz.y - *base).max(font_size * 0.30), false),
            Piece::EmbeddedImg { size, caption, display_break, .. } => {
                if *display_break {
                    let cap_h = if caption.is_some() { 18.0 } else { 0.0 };
                    (size.x, size.y + 4.0, cap_h + 4.0, true)
                } else {
                    (size.x, (size.y * 0.85).max(font_size * 0.86), (size.y * 0.15).max(font_size * 0.36), false)
                }
            }
            Piece::ImgPlaceholder { size, .. } => (size.x, size.y + 4.0, 4.0, true),
        };
        if !cur_row.is_empty() && (force_break || x + pw > max_width) {
            rows.push((std::mem::take(&mut cur_row), asc, desc));
            x = 0.0;
            asc = font_size * 0.86;
            desc = font_size * 0.36;
        }
        let ox = if force_break {
            (max_width - pw).max(0.0) * 0.5
        } else {
            x
        };
        cur_row.push((ox, p));
        x += pw;
        asc = asc.max(pa);
        desc = desc.max(pd);
        if force_break {
            rows.push((std::mem::take(&mut cur_row), asc, desc));
            x = 0.0;
            asc = font_size * 0.86;
            desc = font_size * 0.36;
        }
    }
    if !cur_row.is_empty() {
        rows.push((cur_row, asc, desc));
    }

    let mut ry = y_start;
    for (row_items, r_asc, r_desc) in rows {
        let base_y = ry + r_asc;
        for (ox, p) in row_items {
            match p {
                Piece::Text(g, w, h, link) => {
                    let pos = Pos2::new(x_start + ox, base_y - font_size * 0.86);
                    if let Some(payload) = link {
                        link_hits.push(LinkHit {
                            rect: Rect::from_min_size(pos, Vec2::new(w, h)),
                            payload,
                        });
                    }
                    painter.galley(pos, g, palette.text_primary);
                }
                Piece::Math(tid, sz, m_base) => {
                    let rect = Rect::from_min_size(Pos2::new(x_start + ox, base_y - m_base), sz);
                    painter.image(tid, rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                }
                Piece::EmbeddedImg { tex_id, size, caption, display_break } => {
                    let top_y = if display_break {
                        ry + 4.0
                    } else {
                        base_y - (size.y * 0.85).max(font_size * 0.86)
                    };
                    let rect = Rect::from_min_size(Pos2::new(x_start + ox, top_y), size);
                    painter.rect_filled(rect, CornerRadius::same(5), palette.bg_code);
                    painter.image(tex_id, rect, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                    painter.rect_stroke(rect, CornerRadius::same(5), Stroke::new(1.0, palette.border), StrokeKind::Inside);
                    if let Some(cap) = caption {
                        painter.text(
                            Pos2::new(rect.center().x, rect.bottom() + 9.0),
                            Align2::CENTER_CENTER,
                            cap,
                            FontId::proportional(11.0),
                            palette.text_muted,
                        );
                    }
                }
                Piece::ImgPlaceholder { msg, is_error, size } => {
                    let rect = Rect::from_min_size(Pos2::new(x_start + ox, ry + 4.0), size);
                    painter.rect_filled(rect, CornerRadius::same(6), palette.bg_code);
                    painter.rect_stroke(
                        rect,
                        CornerRadius::same(6),
                        Stroke::new(1.0, if is_error { palette.danger.gamma_multiply(0.5) } else { palette.border }),
                        StrokeKind::Inside,
                    );
                    painter.text(
                        rect.center(),
                        Align2::CENTER_CENTER,
                        msg,
                        FontId::proportional(11.5),
                        if is_error { palette.danger } else { palette.text_muted },
                    );
                }
            }
        }
        ry += r_asc + r_desc + 4.0;
    }
    (ry - y_start).max(font_size * 1.45)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run_editor_frame(
        ctx: &egui::Context,
        raw_input: egui::RawInput,
        editor: &mut LivePreviewEditor,
        doc: &mut Document,
        math_renderer: &mut MathRenderer,
        macros: &MacroRegistry,
        palette: &ThemePalette,
        editor_id: egui::Id,
    ) -> egui::PlatformOutput {
        let mut out = ctx.run_ui(raw_input, |ui| {
            egui::CentralPanel::default().show(ui, |ui| {
                editor.ui(
                    ui,
                    doc,
                    math_renderer,
                    macros,
                    palette,
                    16.0,
                    &EditorFonts::default(),
                    820.0,
                    true,
                    true,
                    editor_id,
                );
            });
        });
        out.textures_delta.clear();
        out.platform_output
    }

    #[test]
    fn editor_keeps_focus_and_accepts_text_and_chinese_ime_across_frames() {
        let ctx = egui::Context::default();
        let palette = ThemePalette::obsidian_night();
        let macros = MacroRegistry::new();
        let mut math_renderer = MathRenderer::new();
        let mut doc = Document::new("# Title\n\nHello ");
        doc.set_cursor(doc.len_bytes(), false);
        let mut editor = LivePreviewEditor::new();
        let editor_id = egui::Id::unique(("test_editor", "doc1"));

        let base_input = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
            focused: true,
            ..Default::default()
        };

        // Frame 1: initial auto-focus
        let out1 = run_editor_frame(
            &ctx,
            base_input(),
            &mut editor,
            &mut doc,
            &mut math_renderer,
            &macros,
            &palette,
            editor_id,
        );
        assert!(editor.has_focus, "editor should gain focus on frame 1");
        assert!(out1.ime.is_some(), "IMEOutput must be emitted when focused");

        // Frame 2 & 3: focus MUST persist (previously killed by egui dead-man's-switch!)
        for _ in 0..2 {
            let out = run_editor_frame(
                &ctx,
                base_input(),
                &mut editor,
                &mut doc,
                &mut math_renderer,
                &macros,
                &palette,
                editor_id,
            );
            assert!(editor.has_focus, "editor focus must persist across idle frames");
            assert!(out.ime.is_some(), "IMEOutput must stay active");
        }

        // Frame 4: type ASCII text
        let mut inp = base_input();
        inp.events.push(Event::Text("World".to_string()));
        run_editor_frame(
            &ctx,
            inp,
            &mut editor,
            &mut doc,
            &mut math_renderer,
            &macros,
            &palette,
            editor_id,
        );
        assert_eq!(doc.full_text(), "# Title\n\nHello World");

        // Frame 5: Chinese IME Preedit
        let mut inp = base_input();
        inp.events.push(Event::Ime(ImeEvent::Preedit {
            text: "ni hao".to_string(),
            active_range_chars: Some(0..6),
        }));
        run_editor_frame(
            &ctx,
            inp,
            &mut editor,
            &mut doc,
            &mut math_renderer,
            &macros,
            &palette,
            editor_id,
        );
        assert!(editor.ime_preedit.is_some());
        assert_eq!(doc.full_text(), "# Title\n\nHello World");

        // Frame 6: Chinese IME Commit
        let mut inp = base_input();
        inp.events.push(Event::Ime(ImeEvent::Commit("你好".to_string())));
        run_editor_frame(
            &ctx,
            inp,
            &mut editor,
            &mut doc,
            &mut math_renderer,
            &macros,
            &palette,
            editor_id,
        );
        assert!(editor.ime_preedit.is_none());
        assert_eq!(doc.full_text(), "# Title\n\nHello World你好");

        // Frame 7: Backspace deletes one CJK character cleanly
        let mut inp = base_input();
        inp.events.push(Event::Key {
            key: Key::Backspace,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        run_editor_frame(
            &ctx,
            inp,
            &mut editor,
            &mut doc,
            &mut math_renderer,
            &macros,
            &palette,
            editor_id,
        );
        assert_eq!(doc.full_text(), "# Title\n\nHello World你");
    }

    #[test]
    fn empty_document_accepts_typing_and_smart_list_enter() {
        let ctx = egui::Context::default();
        let palette = ThemePalette::nordic_paper();
        let macros = MacroRegistry::new();
        let mut math_renderer = MathRenderer::new();
        let mut doc = Document::new("");
        let mut editor = LivePreviewEditor::new();
        let editor_id = egui::Id::unique(("test_editor", "empty"));

        let base_input = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 600.0))),
            focused: true,
            ..Default::default()
        };

        // Frame 1: focus + type bullet item
        let mut inp = base_input();
        inp.events.push(Event::Text("- 第一项".to_string()));
        run_editor_frame(
            &ctx,
            inp,
            &mut editor,
            &mut doc,
            &mut math_renderer,
            &macros,
            &palette,
            editor_id,
        );
        assert_eq!(doc.full_text(), "- 第一项");

        // Frame 2: Enter auto-continues bullet list
        let mut inp = base_input();
        inp.events.push(Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        run_editor_frame(
            &ctx,
            inp,
            &mut editor,
            &mut doc,
            &mut math_renderer,
            &macros,
            &palette,
            editor_id,
        );
        assert_eq!(doc.full_text(), "- 第一项\n- ");
    }

    #[test]
    fn math_block_renders_in_collapsed_and_minimal_edit_states() {
        let ctx = egui::Context::default();
        let palette = ThemePalette::obsidian_night();
        assert_eq!(palette.accent.r(), palette.accent.g());
        assert_eq!(palette.accent.g(), palette.accent.b());

        let macros = MacroRegistry::new();
        let mut math_renderer = MathRenderer::new();
        let mut doc = Document::new(
            "Intro\n\n$$\nZ_j = \\frac{\\hat{\\beta}_j}{SE(\\hat{\\beta}_j)}, \\qquad p_j = 2\\Phi(-|Z_j|).\n$$\n",
        );
        doc.set_cursor(0, false); // Cursor outside math block -> collapsed state
        let mut editor = LivePreviewEditor::new();
        let editor_id = egui::Id::unique(("test_editor", "math_block"));

        let base_input = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
            focused: true,
            ..Default::default()
        };

        // Frame 1: collapsed math block
        run_editor_frame(
            &ctx,
            base_input(),
            &mut editor,
            &mut doc,
            &mut math_renderer,
            &macros,
            &palette,
            editor_id,
        );
        assert!(math_renderer.cache_len() >= 1);

        // Frame 2: cursor inside math block -> minimalist edit state with borderless live preview
        let math_start = doc.blocks.iter().find(|b| matches!(b.kind, BlockKind::MathBlock { .. })).unwrap().byte_start;
        doc.set_cursor(math_start + 3, false);
        run_editor_frame(
            &ctx,
            base_input(),
            &mut editor,
            &mut doc,
            &mut math_renderer,
            &macros,
            &palette,
            editor_id,
        );
        assert!(math_renderer.cache_len() >= 1);
    }

    #[test]
    fn bold_italic_tables_and_cjk_wrapping_stay_inside_column() {
        let ctx = egui::Context::default();
        crate::theme::register_fonts(&ctx);
        let palette = ThemePalette::obsidian_night();
        let macros = MacroRegistry::new();
        let mut math_renderer = MathRenderer::new();

        let md = concat!(
            "这是一段很长的中文段落，用来验证没有空格的长中文句子在右侧拉出大纲面板的时候不会顶到右边缘或者被大纲遮挡，同时测试 **加粗文本**、*斜体文本*、***粗斜体*** 与 ~~删除线~~。\n\n",
            "混合公式段落：**欧拉公式** $e^{i\\pi}+1=0$ 与 *范数* $\\norm{x}$ 在很长的中文说明文字中也能自动换行并且正确渲染加粗和斜体样式而不会顶到右边。\n\n",
            "| 统计量 | 公式 | 含义 |\n",
            "| :--- | :---: | ---: |\n",
            "| **Z 统计量** | $Z_j = \\frac{\\hat{\\beta}_j}{SE}$ | *标准化系数* |\n",
            "| p 值 | $p_j = 2\\Phi(-|Z_j|)$ | 双侧检验 |\n",
        );

        let mut doc = Document::new(md);
        assert!(
            doc.blocks.iter().any(|b| matches!(b.kind, BlockKind::Table { ref rows, .. } if rows.len() == 2)),
            "table should be parsed with 2 body rows (preserving $|Z_j|$ pipes)"
        );

        let first_para = &doc.blocks[0];
        assert!(first_para.inlines.iter().any(|s| matches!(s.kind, InlineSpanKind::Bold { .. })));
        assert!(first_para.inlines.iter().any(|s| matches!(s.kind, InlineSpanKind::Italic { .. })));
        assert!(first_para.inlines.iter().any(|s| matches!(s.kind, InlineSpanKind::BoldItalic { .. })));
        assert!(first_para.inlines.iter().any(|s| matches!(s.kind, InlineSpanKind::Strikethrough { .. })));

        // Verify CJK LayoutJob wraps within max_width in epaint
        let mut editor = LivePreviewEditor::new();
        let editor_id = egui::Id::unique(("test_editor", "table_and_wrap"));
        let mut out = ctx.run_ui(
            egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(900.0, 700.0))),
                focused: true,
                ..Default::default()
            },
            |ui| {
                // Simulate right outline panel + central editor panel
                egui::Panel::right("test_outline")
                    .exact_size(300.0)
                    .show(ui, |ui| {
                        ui.label("Outline");
                    });
                egui::CentralPanel::default().show(ui, |ui| {
                    // Check epaint CJK wrapping width directly
                    let mut job = LayoutJob::default();
                    job.wrap.max_width = 120.0;
                    job.append(
                        "这是一段非常非常非常长的连续中文测试文本没有任何空格用于验证自动换行不会超出列宽",
                        0.0,
                        TextFormat {
                            font_id: FontId::proportional(16.0),
                            color: palette.text_primary,
                            ..Default::default()
                        },
                    );
                    let galley = ui.fonts_mut(|f| f.layout_job(job));
                    assert!(
                        galley.size().x <= 130.0 && galley.rows.len() > 1,
                        "CJK galley must wrap within max_width! got width={} rows={}",
                        galley.size().x,
                        galley.rows.len()
                    );

                    editor.ui(
                        ui,
                        &mut doc,
                        &mut math_renderer,
                        &macros,
                        &palette,
                        16.0,
                        &EditorFonts::default(),
                        820.0,
                        true,
                        true,
                        editor_id,
                    );
                });
            },
        );
        out.textures_delta.clear();
        assert!(editor.cached_width <= 600.0 - 48.0 + 1.0, "editor col_width must stay symmetrically padded inside central panel: got {}", editor.cached_width);
    }

    #[test]
    fn clicking_markdown_and_wiki_links_emits_open_link_actions() {
        let ctx = egui::Context::default();
        crate::theme::register_fonts(&ctx);
        let palette = ThemePalette::obsidian_night();
        let macros = MacroRegistry::new();
        let mut math_renderer = MathRenderer::new();

        let md = concat!(
            "[Jump Local](#target-heading)\n\n",
            "$x^2$ [[other-note#sec|Open Other Note Long Label]]\n\n",
            "| Col |\n",
            "| :--- |\n",
            "| [Table Link](./sub.md#s1) |\n\n",
            "## Target Heading\n",
        );
        let mut doc = Document::new(md);
        // Place cursor on the heading at the bottom so both links above are collapsed
        let heading_pos = doc.find_heading_byte("#target-heading").unwrap();
        doc.set_cursor(heading_pos, false);

        let mut editor = LivePreviewEditor::new();
        let editor_id = egui::Id::unique(("test_editor", "click_links"));

        let run_frame = |raw_input: egui::RawInput,
                         editor: &mut LivePreviewEditor,
                         doc: &mut Document,
                         math_renderer: &mut MathRenderer|
         -> Vec<EditorAction> {
            let mut captured = Vec::new();
            let mut out = ctx.run_ui(raw_input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    captured = editor.ui(
                        ui,
                        doc,
                        math_renderer,
                        &macros,
                        &palette,
                        16.0,
                        &EditorFonts::default(),
                        820.0,
                        true,
                        true,
                        editor_id,
                    );
                });
            });
            out.textures_delta.clear();
            captured
        };

        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0));
        // Warmup frame to settle layout
        run_frame(
            egui::RawInput {
                screen_rect: Some(screen),
                focused: true,
                ..Default::default()
            },
            &mut editor,
            &mut doc,
            &mut math_renderer,
        );

        // First link sits at top of centered column: col_left = (1000 - 820)/2 = 90, top_pad = 32
        let click_md_link = Pos2::new(120.0, 42.0);
        // Press
        run_frame(
            egui::RawInput {
                screen_rect: Some(screen),
                focused: true,
                events: vec![
                    Event::PointerMoved(click_md_link),
                    Event::PointerButton {
                        pos: click_md_link,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            &mut editor,
            &mut doc,
            &mut math_renderer,
        );
        // Release -> click triggers OpenLink
        let actions = run_frame(
            egui::RawInput {
                screen_rect: Some(screen),
                focused: true,
                events: vec![Event::PointerButton {
                    pos: click_md_link,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            },
            &mut editor,
            &mut doc,
            &mut math_renderer,
        );
        assert!(
            actions.contains(&EditorAction::OpenLink {
                target: "#target-heading".to_string(),
                is_wikilink: false,
            }),
            "expected Markdown link OpenLink action, got: {:?}",
            actions
        );

        // Click the WikiLink on the mixed inline-math line below (block 2)
        // CentralPanel has 8px top margin + editor top_pad (32.0)
        let block2_y = 8.0 + 32.0 + editor.cached_heights[0] + editor.cached_heights[1] + 12.0;
        let click_math_line_wikilink = Pos2::new(160.0, block2_y);
        run_frame(
            egui::RawInput {
                screen_rect: Some(screen),
                focused: true,
                events: vec![
                    Event::PointerMoved(click_math_line_wikilink),
                    Event::PointerButton {
                        pos: click_math_line_wikilink,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            &mut editor,
            &mut doc,
            &mut math_renderer,
        );
        let wiki_actions = run_frame(
            egui::RawInput {
                screen_rect: Some(screen),
                focused: true,
                events: vec![Event::PointerButton {
                    pos: click_math_line_wikilink,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            },
            &mut editor,
            &mut doc,
            &mut math_renderer,
        );
        assert!(
            wiki_actions.contains(&EditorAction::OpenLink {
                target: "other-note#sec".to_string(),
                is_wikilink: true,
            }),
            "expected WikiLink OpenLink on inline-math line, got: {:?}",
            wiki_actions
        );

        // Click the Markdown link inside the collapsed table body cell (block 4: table)
        let table_top = 8.0
            + 32.0
            + editor.cached_heights[0]
            + editor.cached_heights[1]
            + editor.cached_heights[2]
            + editor.cached_heights[3]
            + 8.0;
        let table_h = editor.cached_heights[4] - 18.0;
        let table_body_click = Pos2::new(125.0, table_top + table_h * 0.75);
        run_frame(
            egui::RawInput {
                screen_rect: Some(screen),
                focused: true,
                events: vec![
                    Event::PointerMoved(table_body_click),
                    Event::PointerButton {
                        pos: table_body_click,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::NONE,
                    },
                ],
                ..Default::default()
            },
            &mut editor,
            &mut doc,
            &mut math_renderer,
        );
        let table_actions = run_frame(
            egui::RawInput {
                screen_rect: Some(screen),
                focused: true,
                events: vec![Event::PointerButton {
                    pos: table_body_click,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::NONE,
                }],
                ..Default::default()
            },
            &mut editor,
            &mut doc,
            &mut math_renderer,
        );
        assert!(
            table_actions.contains(&EditorAction::OpenLink {
                target: "./sub.md#s1".to_string(),
                is_wikilink: false,
            }),
            "expected table cell link OpenLink, got: {:?}",
            table_actions
        );

        // Alt+Click on the first link should NOT open it; instead it moves the cursor into the link for editing
        run_frame(
            egui::RawInput {
                screen_rect: Some(screen),
                focused: true,
                events: vec![
                    Event::PointerMoved(click_md_link),
                    Event::PointerButton {
                        pos: click_md_link,
                        button: egui::PointerButton::Primary,
                        pressed: true,
                        modifiers: Modifiers::ALT,
                    },
                ],
                ..Default::default()
            },
            &mut editor,
            &mut doc,
            &mut math_renderer,
        );
        let alt_actions = run_frame(
            egui::RawInput {
                screen_rect: Some(screen),
                focused: true,
                events: vec![Event::PointerButton {
                    pos: click_md_link,
                    button: egui::PointerButton::Primary,
                    pressed: false,
                    modifiers: Modifiers::ALT,
                }],
                ..Default::default()
            },
            &mut editor,
            &mut doc,
            &mut math_renderer,
        );
        assert!(
            !alt_actions
                .iter()
                .any(|a| matches!(a, EditorAction::OpenLink { .. })),
            "Alt+Click should edit link rather than open it, got: {:?}",
            alt_actions
        );
        assert!(doc.cursor_byte < 30, "Alt+Click should move cursor into line 1");
    }

    #[test]
    fn restores_markdown_reading_position_and_cursor_and_respects_jumps() {
        let mut md = String::new();
        for i in 1..=80 {
            md.push_str(&format!(
                "## Section {i}\n\nParagraph {i} with enough content to create a tall scrollable document for position memory testing.\n\n"
            ));
        }

        let ctx = egui::Context::default();
        let palette = ThemePalette::obsidian_night();
        let macros = MacroRegistry::default();
        let mut math_renderer = MathRenderer::new();
        let editor_id = egui::Id::unique("md_pos_memory_test");
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));

        // 1. Scroll down and move cursor, verify reading_state captures non-zero position
        let mut doc = Document::new(&md);
        let mut editor = LivePreviewEditor::new();
        for _ in 0..2 {
            run_editor_frame(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(screen),
                    focused: true,
                    ..Default::default()
                },
                &mut editor,
                &mut doc,
                &mut math_renderer,
                &macros,
                &palette,
                editor_id,
            );
        }

        let target_byte = doc.find_heading_byte("Section 30").expect("Section 30 exists");
        editor.jump_to_byte(&mut doc, target_byte);
        for _ in 0..3 {
            run_editor_frame(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(screen),
                    focused: true,
                    ..Default::default()
                },
                &mut editor,
                &mut doc,
                &mut math_renderer,
                &macros,
                &palette,
                editor_id,
            );
        }
        let saved = editor.reading_state();
        assert!(saved.top_line > 50, "expected top_line past Section 30 area, got {}", saved.top_line);
        assert!(saved.scroll_y > 500.0, "expected positive scroll_y, got {}", saved.scroll_y);
        assert_eq!(saved.cursor_byte, target_byte);
        assert!(!saved.is_initial());

        // 2. Reopen in a fresh editor with saved state; verify restoration does NOT mark dirty
        let mut reopened_doc = Document::new(&md);
        let mut reopened_editor = LivePreviewEditor::with_saved_state(&mut reopened_doc, Some(saved.clone()));
        // Before any frame renders, reading_state must still preserve exact saved values
        assert_eq!(reopened_editor.reading_state().top_line, saved.top_line);
        assert_eq!(reopened_editor.reading_state().cursor_byte, saved.cursor_byte);

        for _ in 0..2 {
            run_editor_frame(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(screen),
                    focused: true,
                    ..Default::default()
                },
                &mut reopened_editor,
                &mut reopened_doc,
                &mut math_renderer,
                &macros,
                &palette,
                editor_id,
            );
        }
        assert_eq!(reopened_doc.cursor_byte, target_byte, "cursor_byte must be restored");
        assert!(
            reopened_editor.scroll_y > 500.0,
            "scroll_y must restore near saved section, got {}",
            reopened_editor.scroll_y
        );
        assert!(
            reopened_editor.reading_state().top_line.abs_diff(saved.top_line) <= 2,
            "top_line should match saved {}, got {}",
            saved.top_line,
            reopened_editor.reading_state().top_line
        );
        assert!(
            !reopened_editor.dirty_position,
            "merely restoring position should not mark position dirty"
        );

        // 3. Explicit jump immediately after open must override pending_restore
        let mut jump_doc = Document::new(&md);
        let mut jump_editor = LivePreviewEditor::with_saved_state(&mut jump_doc, Some(saved));
        jump_editor.jump_to_byte(&mut jump_doc, 0);
        for _ in 0..2 {
            run_editor_frame(
                &ctx,
                egui::RawInput {
                    screen_rect: Some(screen),
                    focused: true,
                    ..Default::default()
                },
                &mut jump_editor,
                &mut jump_doc,
                &mut math_renderer,
                &macros,
                &palette,
                editor_id,
            );
        }
        assert_eq!(jump_doc.cursor_byte, 0);
        assert!(
            jump_editor.scroll_y < 100.0,
            "explicit jump to top must override restored scroll, got {}",
            jump_editor.scroll_y
        );
    }

    #[test]
    fn restores_clamped_state_when_markdown_file_shortens() {
        let short_md = "# Title\n\nJust one short line.\n";
        let stale_saved = MarkdownReadingState {
            top_line: 999,
            block_frac: 0.75,
            scroll_y: 12000.0,
            cursor_byte: 99999,
        };
        let mut doc = Document::new(short_md);
        let editor = LivePreviewEditor::with_saved_state(&mut doc, Some(stale_saved));
        assert_eq!(doc.cursor_byte, doc.len_bytes());
        assert!(editor.reading_state().top_line < doc.len_lines());
        assert!(editor.reading_state().cursor_byte == doc.len_bytes());
    }

    #[test]
    fn wheel_scroll_is_blocked_by_overlay_and_allow_scroll_flag() {
        let mut md = String::new();
        for i in 0..80 {
            md.push_str(&format!("Paragraph {i} with enough content to scroll.\n\n"));
        }
        let mut doc = Document::new(&md);
        let mut editor = LivePreviewEditor::new();
        let mut math_renderer = MathRenderer::new();
        let macros = MacroRegistry::default();
        let palette = ThemePalette::obsidian_night();
        let editor_id = egui::Id::unique("test_scroll_block_editor");
        let ctx = egui::Context::default();
        let screen = Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 600.0));
        let center = screen.center();

        let mut now = 0.0;
        let wheel_input = |t: f64| egui::RawInput {
            time: Some(t),
            screen_rect: Some(screen),
            focused: true,
            events: vec![
                Event::PointerMoved(center),
                Event::MouseWheel {
                    unit: egui::MouseWheelUnit::Point,
                    delta: Vec2::new(0.0, -120.0),
                    phase: egui::TouchPhase::Move,
                    source: egui::MouseWheelSource::Unknown,
                    modifiers: Modifiers::NONE,
                },
            ],
            ..Default::default()
        };

        let mut run = |input: egui::RawInput, allow_scroll: bool, show_overlay: bool| -> f32 {
            let mut out = ctx.run_ui(input, |ui| {
                egui::CentralPanel::default().show(ui, |ui| {
                    let mut extra = EditorExtra {
                        doc_path: None,
                        vault_root: None,
                        media: None,
                        allow_scroll,
                        smart_pairing: true,
                        attachments_folder: "assets",
                        valid_links: None,
                    };
                    editor.ui_with_extra(
                        ui,
                        &mut doc,
                        &mut math_renderer,
                        &macros,
                        &palette,
                        16.0,
                        &EditorFonts {
                            regular: FontFamily::Proportional,
                            bold: FontFamily::Proportional,
                        },
                        820.0,
                        true,
                        allow_scroll,
                        editor_id,
                        &mut extra,
                    );
                });
                if show_overlay {
                    egui::Area::new(egui::Id::unique("test_overlay_backdrop"))
                        .order(egui::Order::Middle)
                        .fixed_pos(screen.min)
                        .show(ui.ctx(), |ui| {
                            ui.allocate_exact_size(screen.size(), Sense::click_and_drag());
                        });
                }
            });
            out.textures_delta.clear();
            editor.scroll_y
        };

        // Prime layout and layer hit-test with pointer over editor
        now += 0.016;
        let _ = run(
            egui::RawInput {
                time: Some(now),
                screen_rect: Some(screen),
                focused: true,
                events: vec![Event::PointerMoved(center)],
                ..Default::default()
            },
            true,
            false,
        );

        // 1. Unobstructed scrolling with allow_scroll=true advances scroll_y
        now += 0.016;
        let after_unblocked = run(wheel_input(now), true, false);
        assert!(
            after_unblocked > 0.0,
            "expected unobstructed wheel scroll to move editor, got {after_unblocked}"
        );

        // 2. allow_scroll=false blocks scrolling immediately (even on frame 0 without overlay)
        now += 0.016;
        let after_flag_blocked = run(wheel_input(now), false, false);
        assert_eq!(
            after_flag_blocked, after_unblocked,
            "expected allow_scroll=false to block wheel scrolling"
        );

        // 3. A floating overlay (backdrop/modal) above the editor blocks scrolling via layer hit-test
        // Prime the overlay layer for two frames so egui completes the Area's initial sizing pass
        // (frame 0 is protected by `allow_scroll=false` in ObsidianApp).
        for _ in 0..2 {
            now += 0.016;
            let _ = run(
                egui::RawInput {
                    time: Some(now),
                    screen_rect: Some(screen),
                    focused: true,
                    events: vec![Event::PointerMoved(center)],
                    ..Default::default()
                },
                false,
                true,
            );
        }
        now += 0.016;
        let after_overlay_blocked = run(wheel_input(now), true, true);
        assert_eq!(
            after_overlay_blocked, after_unblocked,
            "expected overlay layer to block wheel scrolling underneath it"
        );
    }

    #[test]
    fn smart_pairing_handles_pairs_upgrades_escapes_derivatives_and_wrapping() {
        // 1. Auto-pair `$` -> `$|$`, upgrade `$|$` + `$` -> `$$|$$`, and Enter splits `$$|$$`
        let mut doc = Document::new("");
        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert_eq!(doc.full_text(), "$$");
        assert_eq!(doc.cursor_byte, 1);

        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert_eq!(doc.full_text(), "$$$$");
        assert_eq!(doc.cursor_byte, 2);

        // 2. Auto-pair `[` -> `[|]`, upgrade `[|]` + `[` -> `[[|]]`
        let mut doc = Document::new("");
        assert!(handle_smart_pairing_text(&mut doc, "["));
        assert_eq!(doc.full_text(), "[]");
        assert_eq!(doc.cursor_byte, 1);
        assert!(handle_smart_pairing_text(&mut doc, "["));
        assert_eq!(doc.full_text(), "[[]]");
        assert_eq!(doc.cursor_byte, 2);

        // 3. Overtype closer and backspace empty pair
        let mut doc = Document::new("");
        assert!(handle_smart_pairing_text(&mut doc, "("));
        assert_eq!(doc.full_text(), "()");
        assert_eq!(doc.cursor_byte, 1);
        assert!(handle_smart_pairing_text(&mut doc, ")"));
        assert_eq!(doc.cursor_byte, 2);

        let mut doc = Document::new("");
        assert!(handle_smart_pairing_text(&mut doc, "{"));
        assert_eq!(doc.full_text(), "{}");
        assert!(doc.delete_pair_at_cursor());
        assert_eq!(doc.full_text(), "");

        // 4. Protect LaTeX escapes `\{`, `\[`, `\(`, `\$`, `\"`
        for ch in ["{", "[", "(", "$", "\""] {
            let mut doc = Document::new("\\");
            doc.cursor_byte = 1;
            assert!(!handle_smart_pairing_text(&mut doc, ch), "escape \\{ch} must not pair");
        }

        // 5. Protect derivatives `f'(x)` / math mode `'` and English contractions `don't`
        let mut doc = Document::new("f");
        doc.cursor_byte = 1;
        assert!(!handle_smart_pairing_text(&mut doc, "'"));

        let mut doc = Document::new("$f$");
        doc.cursor_byte = 2;
        assert!(doc.is_cursor_in_math());
        assert!(!handle_smart_pairing_text(&mut doc, "'"));

        // 6. CJK prefix still auto-pairs `$`
        let mut doc = Document::new("设");
        doc.cursor_byte = "设".len();
        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert_eq!(doc.full_text(), "设$$");
        assert_eq!(doc.cursor_byte, "设".len() + 1);

        // 7. Selection wrap preserves inner selection
        let mut doc = Document::new("hello");
        doc.selection_anchor = Some(0);
        doc.cursor_byte = 5;
        assert!(handle_smart_pairing_text(&mut doc, "\""));
        assert_eq!(doc.full_text(), "\"hello\"");
        assert_eq!(doc.selected_text().as_deref(), Some("hello"));

        // 8. Do not explode `$$|$$`, `$$x|$$`, `$$\nx\n|$$`, `设 $$x|$$`, `$a$|$b$`, or `$$|`
        let mut doc = Document::new("$$$$");
        doc.cursor_byte = 2;
        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert_eq!(doc.full_text(), "$$$$");
        assert_eq!(doc.cursor_byte, 3);
        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert_eq!(doc.full_text(), "$$$$");
        assert_eq!(doc.cursor_byte, 4);

        let mut doc = Document::new("$$x$$");
        doc.cursor_byte = 3;
        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert_eq!(doc.cursor_byte, 4);
        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert_eq!(doc.full_text(), "$$x$$");
        assert_eq!(doc.cursor_byte, 5);

        let mut doc = Document::new("$$\nx\n$$");
        doc.cursor_byte = 5;
        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert_eq!(doc.cursor_byte, 6);
        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert_eq!(doc.full_text(), "$$\nx\n$$");
        assert_eq!(doc.cursor_byte, 7);

        let mut doc = Document::new("设 ");
        doc.cursor_byte = "设 ".len();
        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert_eq!(doc.full_text(), "设 $$$$");
        assert_eq!(doc.cursor_byte, "设 $$".len());
        doc.insert_text("x");
        assert_eq!(doc.full_text(), "设 $$x$$");
        assert_eq!(doc.blocks[0].inlines.len(), 1);
        assert!(matches!(
            doc.blocks[0].inlines[0].kind,
            InlineSpanKind::Math { inner_start, inner_end }
                if &doc.full_text()[inner_start..inner_end] == "x"
        ));
        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert_eq!(doc.full_text(), "设 $$x$$");
        assert_eq!(doc.cursor_byte, "设 $$x$$".len());

        let mut doc = Document::new("$a$$b$");
        doc.cursor_byte = 3;
        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert_eq!(doc.full_text(), "$a$$b$");
        assert_eq!(doc.cursor_byte, 4);

        let mut doc = Document::new("$$");
        doc.cursor_byte = 2;
        assert!(!handle_smart_pairing_text(&mut doc, "$"));

        // Escaped dollar before `$` still auto-pairs a fresh `$|$`
        let mut doc = Document::new("\\$$");
        doc.cursor_byte = 3;
        assert!(handle_smart_pairing_text(&mut doc, "$"));
        assert_eq!(doc.full_text(), "\\$$$$");
        assert_eq!(doc.cursor_byte, 4);

        // Split display math Enter handles inline prefix, quote, list, and trailing text
        let mut doc = Document::new("设 $$$$");
        doc.cursor_byte = "设 $$".len();
        assert!(try_split_display_math_enter(&mut doc, 0, "设 $$$$", "设 $$".len(), ""));
        assert_eq!(doc.full_text(), "设\n$$\n\n$$");
        assert_eq!(doc.cursor_byte, "设\n$$\n".len());

        let mut doc = Document::new("> $$$$");
        doc.cursor_byte = 4;
        assert!(try_split_display_math_enter(&mut doc, 0, "> $$$$", 4, ""));
        assert_eq!(doc.full_text(), "> $$\n> \n> $$");
        assert_eq!(doc.cursor_byte, "> $$\n> ".len());

        let mut doc = Document::new("- $$$$");
        doc.cursor_byte = 4;
        assert!(try_split_display_math_enter(&mut doc, 0, "- $$$$", 4, ""));
        assert_eq!(doc.full_text(), "- \n  $$\n  \n  $$");
        assert_eq!(doc.cursor_byte, "- \n  $$\n  ".len());

        let mut doc = Document::new("  $$$$ foo");
        doc.cursor_byte = 4;
        assert!(try_split_display_math_enter(&mut doc, 0, "  $$$$ foo", 4, "  "));
        assert_eq!(doc.full_text(), "  $$\n  \n  $$\n  foo");
        assert_eq!(doc.cursor_byte, "  $$\n  ".len());
    }

    #[test]
    fn ime_commit_and_text_events_pair_double_dollars_consistently() {
        let ctx = egui::Context::default();
        let mut doc = Document::new("");
        let mut editor = LivePreviewEditor::new();
        editor.request_focus();
        let mut mr = MathRenderer::new();
        let macros = MacroRegistry::new();
        let palette = ThemePalette::obsidian_night();
        let editor_id = egui::Id::unique("test_ime_double_dollar");

        for _ in 0..2 {
            let mut inp = egui::RawInput::default();
            inp.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0)));
            inp.focused = true;
            inp.events.push(Event::Ime(ImeEvent::Commit("$".to_string())));
            run_editor_frame(&ctx, inp, &mut editor, &mut doc, &mut mr, &macros, &palette, editor_id);
        }
        assert_eq!(doc.full_text(), "$$$$");
        assert_eq!(doc.cursor_byte, 2);
        assert!(matches!(doc.blocks[0].kind, BlockKind::MathBlock { closed: true, .. }));
    }

    #[test]
    fn enter_splits_display_math_and_continues_tasks() {
        let ctx = egui::Context::default();
        let mut doc = Document::new("$$$$");
        doc.cursor_byte = 2;
        let mut editor = LivePreviewEditor::new();
        editor.request_focus();
        let mut mr = MathRenderer::new();
        let macros = MacroRegistry::new();
        let palette = ThemePalette::obsidian_night();
        let editor_id = egui::Id::unique("test_enter_splits_display_math");
        let mut inp = egui::RawInput::default();
        inp.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0)));
        inp.focused = true;
        run_editor_frame(&ctx, inp, &mut editor, &mut doc, &mut mr, &macros, &palette, editor_id);

        let mut inp = egui::RawInput::default();
        inp.screen_rect = Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0)));
        inp.focused = true;
        inp.events.push(Event::Key {
            key: Key::Enter,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Modifiers::NONE,
        });
        run_editor_frame(&ctx, inp, &mut editor, &mut doc, &mut mr, &macros, &palette, editor_id);
        assert_eq!(doc.full_text(), "$$\n\n$$");
        assert_eq!(doc.cursor_byte, 3);

        // Task list Enter continuation
        assert_eq!(
            smart_list_or_quote_enter("- [ ] todo", 10),
            Some(EnterContinuation::Insert("\n- [ ] ".to_string()))
        );
        assert_eq!(
            smart_list_or_quote_enter("- [x] done", 10),
            Some(EnterContinuation::Insert("\n- [ ] ".to_string()))
        );
        assert_eq!(
            smart_list_or_quote_enter("- [ ] ", 6),
            Some(EnterContinuation::ClearEmptyMarker)
        );
    }

    #[test]
    fn syntax_extensions_and_single_undo_replace_all_work() {
        let md = concat!(
            "---\n",
            "title: Demo\n",
            "tags: [math, rust]\n",
            "---\n\n",
            "- [ ] task one\n",
            "Text ==mark== %%hidden%% ref[^1]\n",
            "[^1]: Footnote body\n",
        );
        let mut doc = Document::new(md);
        assert!(matches!(doc.blocks[0].kind, BlockKind::Frontmatter { closed: true, .. }));
        let task_block = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::ListItem { task: Some(false), .. }))
            .unwrap()
            .byte_start;
        assert!(doc.toggle_task_item(task_block));
        assert!(doc.full_text().contains("- [x] task one"));

        let para = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Paragraph))
            .unwrap();
        assert!(para.inlines.iter().any(|s| matches!(s.kind, InlineSpanKind::Highlight { .. })));
        assert!(para.inlines.iter().any(|s| matches!(s.kind, InlineSpanKind::Comment { .. })));
        assert!(para.inlines.iter().any(|s| matches!(s.kind, InlineSpanKind::FootnoteRef { ref label, .. } if label == "1")));

        assert!(doc.find_footnote_def_byte("1").is_some());
        assert!(doc.find_footnote_ref_byte("1").is_some());

        // Single-undoable replace all
        let mut d2 = Document::new("foo bar foo baz foo");
        assert_eq!(d2.replace_all_matches("foo", "qux", true), 3);
        assert_eq!(d2.full_text(), "qux bar qux baz qux");
        d2.undo();
        assert_eq!(d2.full_text(), "foo bar foo baz foo");
    }

    #[test]
    fn valid_link_set_dims_deleted_target_only() {
        let vault = Path::new("/vault");
        let a = PathBuf::from("/vault/a.md");
        let b = PathBuf::from("/vault/b.md");
        let set_before = ValidLinkSet::from_vault_files(Some(vault), &[a.clone(), b]);
        assert!(set_before.is_valid("b", Some(vault)));
        assert!(set_before.is_valid("https://example.com", Some(vault)));
        assert!(set_before.is_valid("#heading", Some(vault)));

        let set_after_delete = ValidLinkSet::from_vault_files(Some(vault), &[a]);
        assert!(!set_after_delete.is_valid("b", Some(vault)));
        assert!(set_after_delete.is_valid("https://example.com", Some(vault)));
    }

    #[test]
    fn typing_after_display_math_auto_inserts_newline() {
        let ctx = egui::Context::default();
        let palette = ThemePalette::obsidian_night();
        let macros = MacroRegistry::new();
        let mut math_renderer = MathRenderer::new();
        let editor_id = egui::Id::unique(("test_editor", "math_guard"));

        let base_input = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
            focused: true,
            ..Default::default()
        };

        let focus_editor = |editor: &mut LivePreviewEditor, doc: &mut Document, mr: &mut MathRenderer| {
            editor.request_focus_next = true;
            run_editor_frame(&ctx, base_input(), editor, doc, mr, &macros, &palette, editor_id);
        };

        // 1. Single-line `$$...$$ ` + typing `and` trims trailing space and inserts newline
        let mut doc = Document::new("# test\n$$\\ba E[u\\mid X]&{}=0\\ea$$ ");
        doc.set_cursor(doc.len_bytes(), false);
        let mut editor = LivePreviewEditor::new();
        focus_editor(&mut editor, &mut doc, &mut math_renderer);

        for ch in ["a", "n", "d"] {
            let mut inp = base_input();
            inp.events.push(Event::Text(ch.to_string()));
            run_editor_frame(&ctx, inp, &mut editor, &mut doc, &mut math_renderer, &macros, &palette, editor_id);
        }
        assert_eq!(doc.full_text(), "# test\n$$\\ba E[u\\mid X]&{}=0\\ea$$\nand");
        assert!(matches!(doc.blocks[1].kind, BlockKind::MathBlock { closed: true, .. }));
        assert!(matches!(doc.blocks[2].kind, BlockKind::Paragraph));

        // 2. Single undo reverts the auto-newlined first char cleanly
        doc.undo(); // 'd'
        doc.undo(); // 'n'
        doc.undo(); // '\na'
        assert_eq!(doc.full_text(), "# test\n$$\\ba E[u\\mid X]&{}=0\\ea$$ ");

        // 3. Multi-line closing `$$|` + Chinese IME commit auto-newlines
        let mut doc = Document::new("$$\nE = mc^2\n$$");
        doc.set_cursor(doc.len_bytes(), false);
        let mut editor = LivePreviewEditor::new();
        focus_editor(&mut editor, &mut doc, &mut math_renderer);

        let mut inp = base_input();
        inp.events.push(Event::Ime(ImeEvent::Preedit {
            text: "yinwei".to_string(),
            active_range_chars: Some(0..6),
        }));
        run_editor_frame(&ctx, inp, &mut editor, &mut doc, &mut math_renderer, &macros, &palette, editor_id);
        let mut inp = base_input();
        inp.events.push(Event::Ime(ImeEvent::Commit("因为".to_string())));
        run_editor_frame(&ctx, inp, &mut editor, &mut doc, &mut math_renderer, &macros, &palette, editor_id);
        assert_eq!(doc.full_text(), "$$\nE = mc^2\n$$\n因为");

        // 4. Indented single-line `  $$x=1$$` + Paste preserves indent
        let mut doc = Document::new("  $$x=1$$");
        doc.set_cursor(doc.len_bytes(), false);
        let mut editor = LivePreviewEditor::new();
        focus_editor(&mut editor, &mut doc, &mut math_renderer);

        let mut inp = base_input();
        inp.events.push(Event::Paste("then".to_string()));
        run_editor_frame(&ctx, inp, &mut editor, &mut doc, &mut math_renderer, &macros, &palette, editor_id);
        assert_eq!(doc.full_text(), "  $$x=1$$\n  then");

        // 5. Smart-pairing delimiter (`$`) after `$$x=1$$|` starts on the next line
        let mut doc = Document::new("$$x=1$$");
        doc.set_cursor(doc.len_bytes(), false);
        let mut editor = LivePreviewEditor::new();
        focus_editor(&mut editor, &mut doc, &mut math_renderer);

        let mut inp = base_input();
        inp.events.push(Event::Text("$".to_string()));
        run_editor_frame(&ctx, inp, &mut editor, &mut doc, &mut math_renderer, &macros, &palette, editor_id);
        assert_eq!(doc.full_text(), "$$x=1$$\n$$");
        assert_eq!(doc.cursor_byte, "$$x=1$$\n$".len());

        // 6. Does NOT trigger inside `$$x|$$`, on empty `$$$$|`, unclosed `$$|`, inline `设 $$x$$|`, or plain space
        let mut inside = Document::new("$$x$$");
        inside.set_cursor(3, false);
        assert!(auto_newline_after_display_math(&inside, "y").is_none());

        let mut empty = Document::new("$$$$");
        empty.set_cursor(4, false);
        assert!(auto_newline_after_display_math(&empty, "a").is_none());

        let mut unclosed = Document::new("$$");
        unclosed.set_cursor(2, false);
        assert!(auto_newline_after_display_math(&unclosed, "a").is_none());

        let mut inline_dd = Document::new("设 $$x$$");
        inline_dd.set_cursor("设 $$x$$".len(), false);
        assert!(auto_newline_after_display_math(&inline_dd, "a").is_none());

        let mut after_closed = Document::new("$$x$$");
        after_closed.set_cursor("$$x$$".len(), false);
        assert!(auto_newline_after_display_math(&after_closed, " ").is_none());
        assert!(auto_newline_after_display_math(&after_closed, "\n").is_none());
    }

    #[test]
    fn option_arrow_word_movement_and_selection_in_editor() {
        let ctx = egui::Context::default();
        let palette = ThemePalette::obsidian_night();
        let macros = MacroRegistry::new();
        let mut math_renderer = MathRenderer::new();
        let editor_id = egui::Id::unique(("test_editor", "opt_arrow"));

        let base_input = || egui::RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
            focused: true,
            ..Default::default()
        };

        let mut doc = Document::new("alpha(beta) $$E=mc^2$$ gamma");
        doc.set_cursor(doc.len_bytes(), false);
        let mut editor = LivePreviewEditor::new();
        editor.request_focus_next = true;
        run_editor_frame(&ctx, base_input(), &mut editor, &mut doc, &mut math_renderer, &macros, &palette, editor_id);

        let send_key = |editor: &mut LivePreviewEditor, doc: &mut Document, mr: &mut MathRenderer, key: Key, alt: bool, shift: bool| {
            let mut inp = base_input();
            inp.events.push(Event::Key {
                key,
                physical_key: None,
                pressed: true,
                repeat: false,
                modifiers: egui::Modifiers {
                    alt,
                    shift,
                    ..Default::default()
                },
            });
            run_editor_frame(&ctx, inp, editor, doc, mr, &macros, &palette, editor_id);
        };

        // Option+Left moves word-by-word past punctuation (`$$`, `^`, `=`, `)`)
        send_key(&mut editor, &mut doc, &mut math_renderer, Key::ArrowLeft, true, false);
        assert_eq!(&doc.full_text()[doc.cursor_byte..], "gamma");
        send_key(&mut editor, &mut doc, &mut math_renderer, Key::ArrowLeft, true, false);
        assert_eq!(&doc.full_text()[doc.cursor_byte..], "2$$ gamma");
        send_key(&mut editor, &mut doc, &mut math_renderer, Key::ArrowLeft, true, false);
        assert_eq!(&doc.full_text()[doc.cursor_byte..], "mc^2$$ gamma");
        send_key(&mut editor, &mut doc, &mut math_renderer, Key::ArrowLeft, true, false);
        assert_eq!(&doc.full_text()[doc.cursor_byte..], "E=mc^2$$ gamma");

        // Option+Shift+Right selects word forward
        send_key(&mut editor, &mut doc, &mut math_renderer, Key::ArrowRight, true, true);
        assert_eq!(doc.selected_text().as_deref(), Some("E"));

        // Option+Right clears selection and jumps to end of next word
        send_key(&mut editor, &mut doc, &mut math_renderer, Key::ArrowRight, true, false);
        assert!(doc.selection_range().is_none());
        assert_eq!(&doc.full_text()[doc.cursor_byte..], "^2$$ gamma");

        // Option+Delete deletes next word forward cleanly
        send_key(&mut editor, &mut doc, &mut math_renderer, Key::Delete, true, false);
        assert_eq!(doc.full_text(), "alpha(beta) $$E=mc$$ gamma");
    }

    #[test]
    fn inline_image_renders_preview_instead_of_link_text() {
        let dir = std::path::PathBuf::from(format!(
            "/tmp/agy-scratch/obsidian_rs_inline_editor_test_{}",
            std::process::id()
        ));
        let assets = dir.join("assets");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&assets).unwrap();
        let note_path = dir.join("test.md");
        let img_path = assets.join("Pasted image 20261230-124812.png");
        let (w, h) = (80u32, 48u32);
        let rgba = vec![180u8; (w * h * 4) as usize];
        {
            let f = std::fs::File::create(&img_path).unwrap();
            let mut enc = png::Encoder::new(f, w, h);
            enc.set_color(png::ColorType::Rgba);
            enc.set_depth(png::BitDepth::Eight);
            enc.write_header().unwrap().write_image_data(&rgba).unwrap();
        }
        std::fs::write(
            &note_path,
            "and through the graph ![[assets/Pasted image 20261230-124812.png]]\n\nnext line\n",
        )
        .unwrap();

        let ctx = egui::Context::default();
        let palette = ThemePalette::nordic_paper();
        let macros = MacroRegistry::new();
        let mut math_renderer = MathRenderer::new();
        let mut media = MediaRenderer::new();
        media.set_vault_root(Some(dir.clone()));
        let editor_id = egui::Id::unique(("test_editor", "inline_image_preview"));

        let mut doc = Document::new(&std::fs::read_to_string(&note_path).unwrap());
        // Cursor sits on `next line`, matching the user screenshot where line 0 is collapsed.
        doc.set_cursor(doc.len_bytes(), false);
        let mut editor = LivePreviewEditor::new();
        let font_fam = FontFamily::Proportional;
        let editor_fonts = EditorFonts {
            regular: font_fam.clone(),
            bold: font_fam,
        };

        let mut run_frame = |editor: &mut LivePreviewEditor, doc: &mut Document, media: &mut MediaRenderer| {
            let mut out = ctx.run_ui(
                egui::RawInput {
                    screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1000.0, 700.0))),
                    focused: true,
                    ..Default::default()
                },
                |ui| {
                    media.begin_frame(ui.ctx());
                    egui::CentralPanel::default().show(ui, |ui| {
                        let mut extra = EditorExtra {
                            doc_path: Some(&note_path),
                            vault_root: Some(&dir),
                            media: Some(media),
                            allow_scroll: true,
                            smart_pairing: true,
                            attachments_folder: "assets",
                            valid_links: None,
                        };
                        editor.ui_with_extra(
                            ui,
                            doc,
                            &mut math_renderer,
                            &macros,
                            &palette,
                            16.0,
                            &editor_fonts,
                            820.0,
                            true,
                            true,
                            editor_id,
                            &mut extra,
                        );
                    });
                },
            );
            let new_tex_ids: Vec<TextureId> = out
                .textures_delta
                .set
                .iter()
                .map(|(id, _)| *id)
                .filter(|id| *id != TextureId::Managed(0))
                .collect();
            let mesh_tex_ids: Vec<TextureId> = out
                .shapes
                .iter()
                .filter_map(|cs| match &cs.shape {
                    egui::Shape::Mesh(m) => Some(m.texture_id),
                    _ => None,
                })
                .collect();
            out.textures_delta.clear();
            (new_tex_ids, mesh_tex_ids)
        };

        // Wait until async image decode completes and uploads its texture.
        let mut img_tex_id = None;
        let mut rendered_img_mesh = false;
        for _ in 0..40 {
            let (new_tex, mesh_tex) = run_frame(&mut editor, &mut doc, &mut media);
            if img_tex_id.is_none() {
                img_tex_id = new_tex.into_iter().next();
            }
            if let Some(tid) = img_tex_id {
                if mesh_tex.contains(&tid) {
                    rendered_img_mesh = true;
                    break;
                }
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        assert!(rendered_img_mesh, "expected inline image texture mesh to be painted");
        let collapsed_h = editor.cached_heights[0];
        assert!(
            collapsed_h > 70.0,
            "expected paragraph with inline image to expand height (>70pt), got {collapsed_h}"
        );

        // Moving the cursor inside the image span should reveal raw source text instead.
        doc.set_cursor(26, false);
        let (_, expanded_meshes) = run_frame(&mut editor, &mut doc, &mut media);
        if let Some(tid) = img_tex_id {
            assert!(
                !expanded_meshes.contains(&tid),
                "active image span should show raw markdown source, not image mesh"
            );
        }

        let _ = std::fs::remove_dir_all(&dir);
    }
}

