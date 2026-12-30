use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use egui::{
    Align, Align2, Color32, CornerRadius, FontId, Key, Layout, Margin, Pos2, Rect, RichText,
    Sense, Stroke, StrokeKind, Vec2, ViewportBuilder, ViewportCommand, ViewportId,
};

use crate::clipboard::sanitize_attachments_folder;
use crate::config::{AppConfig, MarkdownReadingState, PdfReadingState, VaultState};
use crate::document::{BlockKind, Document, InlineSpanKind};
use crate::editor::{EditorAction, EditorFonts, FormatKind, LivePreviewEditor};
use crate::file_tree::{can_move_into_dir, DraggedTreeItem, FileTree, TreeAction};
use crate::icons::{icon_button, paint_icon, Icon};
use crate::link_rewrite::{rewrite_links_for_move, ValidLinkSet};
use crate::macros::{vault_macros_path, MacroRegistry};

const AUTO_SAVE_DEBOUNCE_SECS: f32 = 1.5;
use crate::math_renderer::MathRenderer;
use crate::media_renderer::MediaRenderer;
use crate::pdf_export::{export_markdown_to_pdf, PdfExportOptions, PdfFontStyle, PdfPaperSize};
use crate::pdf_viewer::{is_pdf_path, PdfViewer};
use crate::sample_vault::ensure_demo_vault;
use crate::theme::{
    discover_available_fonts, ensure_editor_font_loaded, EditorFontPreset, ThemeId, ThemePalette,
};
use crate::vault_index::{
    find_all_in_text, BacklinkHit, FileSearchResult, UnlinkedMention, VaultIndex,
};
use crate::watcher::{VaultWatcher, WatchEvent};

enum TabContent {
    Markdown {
        doc: Document,
        editor: LivePreviewEditor,
        external_conflict: bool,
    },
    Pdf {
        viewer: PdfViewer,
    },
}

struct OutlineHeading {
    level: u8,
    title: String,
    byte_start: usize,
}

struct DocStatsCache {
    path: PathBuf,
    content_hash: u64,
    headings: Vec<OutlineHeading>,
    math_blocks: usize,
    inline_maths: usize,
    paragraphs: usize,
    total_chars: usize,
    read_mins: usize,
}

struct BacklinksCache {
    target_path: PathBuf,
    vault_index_version: u64,
    include_overlays: bool,
    overlay_sig: Vec<(PathBuf, u64)>,
    linked: Vec<BacklinkHit>,
    unlinked: Vec<UnlinkedMention>,
}

struct EditorTab {
    path: PathBuf,
    title: String,
    content: TabContent,
}

impl EditorTab {
    fn from_markdown(
        path: PathBuf,
        content: &str,
        saved: Option<MarkdownReadingState>,
    ) -> Self {
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("未命名")
            .to_string();
        let mut doc = Document::new(content);
        let editor = LivePreviewEditor::with_saved_state(&mut doc, saved);
        Self {
            path,
            title,
            content: TabContent::Markdown {
                doc,
                editor,
                external_conflict: false,
            },
        }
    }

    fn from_pdf(
        path: PathBuf,
        saved: Option<PdfReadingState>,
        ctx: egui::Context,
        viewport_id: ViewportId,
    ) -> Self {
        let title = path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("PDF 文档")
            .to_string();
        let viewer = PdfViewer::open(path.clone(), saved, ctx, viewport_id);
        Self {
            path,
            title,
            content: TabContent::Pdf { viewer },
        }
    }

    fn is_pdf(&self) -> bool {
        matches!(self.content, TabContent::Pdf { .. })
    }

    fn is_dirty(&self) -> bool {
        match &self.content {
            TabContent::Markdown { doc, .. } => doc.is_dirty(),
            TabContent::Pdf { .. } => false,
        }
    }

    fn reset_layout_cache(&mut self) {
        if let TabContent::Markdown { editor, .. } = &mut self.content {
            editor.reset_layout_cache();
        }
    }

    fn request_focus(&mut self) {
        if let TabContent::Markdown { editor, .. } = &mut self.content {
            editor.request_focus();
        }
    }
}

enum PaletteItemKind {
    OpenFile(PathBuf),
    Action(&'static str),
    SetTheme(ThemeId),
    SetFont(String),
}

struct PaletteEntry {
    title: String,
    subtitle: String,
    badge: &'static str,
    kind: PaletteItemKind,
}

struct SharedAppState {
    config: AppConfig,
    available_fonts: Vec<EditorFontPreset>,
    loaded_fonts: HashSet<String>,
    open_vault_map: Vec<(ViewportId, PathBuf)>,
    open_requests: Vec<(PathBuf, Option<Pos2>)>,
    focus_requests: Vec<ViewportId>,
    closed_viewports: Vec<ViewportId>,
    last_focused_viewport: Option<ViewportId>,
    settings_rev: u64,
}

impl SharedAppState {
    fn sync_open_vaults_into_config(&mut self) {
        if !self.open_vault_map.is_empty() {
            let paths: Vec<PathBuf> = self
                .open_vault_map
                .iter()
                .map(|(_, p)| p.clone())
                .collect();
            self.config.open_vaults = paths.clone();
            self.config.vault_path = Some(paths[0].clone());
        }
    }

    fn find_viewport_for_vault(&self, canonical: &Path) -> Option<ViewportId> {
        self.open_vault_map
            .iter()
            .find(|(_, p)| p == canonical)
            .map(|(id, _)| *id)
    }

    fn remove_viewport(&mut self, viewport_id: ViewportId, closing_vault: Option<PathBuf>) {
        let remaining_len = self
            .open_vault_map
            .iter()
            .filter(|(id, _)| *id != viewport_id)
            .count();
        if remaining_len > 0 {
            self.open_vault_map.retain(|(id, _)| *id != viewport_id);
            self.sync_open_vaults_into_config();
        } else {
            self.open_vault_map.retain(|(id, _)| *id != viewport_id);
            // Remember the last closed vault so next launch reopens it.
            if let Some(vp) = closing_vault {
                self.config.open_vaults = vec![vp.clone()];
                self.config.vault_path = Some(vp);
            }
        }
    }
}

pub fn vault_window_title(vault_path: &Path) -> String {
    let name = vault_path
        .file_name()
        .and_then(|n| n.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("未命名仓库");
    format!("{name} — Obsidian-RS")
}

fn is_known_document_ext(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "md" | "markdown" | "txt" | "tex" | "pdf"
            )
        })
}

/// Splits CLI positional arguments into vault directories and document files.
pub fn classify_cli_args(args: &[String]) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let mut vaults = Vec::new();
    let mut files = Vec::new();
    for arg in args {
        if arg.starts_with('-') || arg.is_empty() {
            continue;
        }
        let path = PathBuf::from(arg);
        if path.is_dir() {
            vaults.push(path);
        } else if path.is_file() || is_known_document_ext(&path) {
            files.push(path);
        } else {
            vaults.push(path);
        }
    }
    (vaults, files)
}

/// Returns the viewport whose canonical vault root is the deepest ancestor of `file_path`.
pub fn find_best_vault_viewport<'a>(
    vaults: impl IntoIterator<Item = (ViewportId, &'a Path)>,
    file_path: &Path,
) -> Option<ViewportId> {
    vaults
        .into_iter()
        .filter(|(_, root)| file_path.starts_with(root))
        .max_by_key(|(_, root)| root.components().count())
        .map(|(vp_id, _)| vp_id)
}

pub fn resolve_initial_vaults(cli_vault: Option<PathBuf>, cfg: &AppConfig) -> Vec<PathBuf> {
    if let Some(vp) = cli_vault {
        return vec![vp];
    }

    let mut vaults = Vec::new();
    let mut seen = HashSet::new();
    for candidate in &cfg.open_vaults {
        if candidate.is_dir() {
            let canon = std::fs::canonicalize(candidate).unwrap_or_else(|_| candidate.clone());
            if seen.insert(canon.clone()) {
                vaults.push(canon);
            }
        }
    }
    if !vaults.is_empty() {
        return vaults;
    }

    if let Some(vp) = cfg.vault_path.clone().filter(|p| p.is_dir()) {
        return vec![std::fs::canonicalize(&vp).unwrap_or(vp)];
    }

    directories::UserDirs::new()
        .and_then(|u| {
            u.document_dir()
                .map(|d| d.join("Obsidian-RS Demo"))
                .or_else(|| Some(u.home_dir().join("Obsidian-RS Demo")))
        })
        .into_iter()
        .collect()
}

fn ensure_vault_if_demo_or_empty(vp: &Path) {
    if !vp.exists()
        || std::fs::read_dir(vp)
            .map(|mut d| d.next().is_none())
            .unwrap_or(false)
    {
        let _ = ensure_demo_vault(vp);
    }
}

fn make_vault_viewport_builder(
    vault_path: &Path,
    cfg: &AppConfig,
    position: Option<Pos2>,
) -> ViewportBuilder {
    let mut builder = ViewportBuilder::default()
        .with_title(vault_window_title(vault_path))
        .with_inner_size([cfg.window_width.max(960.0), cfg.window_height.max(620.0)])
        .with_min_inner_size([760.0, 500.0]);
    if let Some(pos) = position {
        builder = builder.with_position(pos);
    }
    builder
}

struct ChildWindow {
    viewport_id: ViewportId,
    builder: ViewportBuilder,
    window: Arc<Mutex<VaultWindow>>,
}

pub struct ObsidianApp {
    shared: Arc<Mutex<SharedAppState>>,
    root_window: Option<VaultWindow>,
    children: Vec<ChildWindow>,
    next_window_seq: u64,
    exiting: bool,
    egui_ctx: egui::Context,
}

impl ObsidianApp {
    pub fn new(
        cc: &eframe::CreationContext<'_>,
        cli_vault: Option<PathBuf>,
        cli_extra_vaults: Vec<PathBuf>,
        cli_files: Vec<PathBuf>,
        launch_instant: Instant,
    ) -> Self {
        if std::env::var_os("OBSIDIAN_RS_LOG_PERF").is_some() {
            eprintln!(
                "PERF: app_new_enter_ms={:.2}",
                launch_instant.elapsed().as_secs_f32() * 1000.0
            );
        }
        crate::macos_open::set_egui_ctx(cc.egui_ctx.clone());
        crate::macos_ime::set_egui_ctx(cc.egui_ctx.clone());
        let mut config = AppConfig::load();
        let theme_id = ThemeId::from_str_or_dark(&config.theme_id, config.dark_mode);
        config.theme_id = theme_id.as_str().to_string();
        config.dark_mode = theme_id.is_dark();

        let palette = ThemePalette::from_id(theme_id);
        crate::theme::register_fonts(&cc.egui_ctx);
        let available_fonts = discover_available_fonts();
        let mut loaded_fonts = HashSet::new();
        let active_font = available_fonts
            .iter()
            .find(|f| f.id == config.font_family)
            .unwrap_or(&available_fonts[0])
            .clone();
        config.font_family = active_font.id.clone();
        ensure_editor_font_loaded(&cc.egui_ctx, &active_font, &mut loaded_fonts);
        palette.apply_to_ctx(&cc.egui_ctx);

        let initial_vaults = resolve_initial_vaults(cli_vault, &config);
        if let Some(first) = initial_vaults.first() {
            ensure_vault_if_demo_or_empty(first);
        }

        let shared = Arc::new(Mutex::new(SharedAppState {
            config,
            available_fonts,
            loaded_fonts,
            open_vault_map: Vec::new(),
            open_requests: Vec::new(),
            focus_requests: Vec::new(),
            closed_viewports: Vec::new(),
            last_focused_viewport: Some(ViewportId::ROOT),
            settings_rev: 0,
        }));

        let mut app = Self {
            shared,
            root_window: None,
            children: Vec::new(),
            next_window_seq: 1,
            exiting: false,
            egui_ctx: cc.egui_ctx.clone(),
        };

        if let Some((first, rest)) = initial_vaults.split_first() {
            let root_vp = VaultWindow::new(
                cc.egui_ctx.clone(),
                ViewportId::ROOT,
                Arc::clone(&app.shared),
                Some(first.clone()),
                launch_instant,
            );
            cc.egui_ctx
                .send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Title(vault_window_title(first)));
            app.root_window = Some(root_vp);

            for (i, vp) in rest.iter().enumerate() {
                let offset = 36.0 * (i as f32 + 1.0);
                app.spawn_child_vault(vp.clone(), Some(Pos2::new(80.0 + offset, 60.0 + offset)));
            }
        } else {
            let root_vp = VaultWindow::new(
                cc.egui_ctx.clone(),
                ViewportId::ROOT,
                Arc::clone(&app.shared),
                None,
                launch_instant,
            );
            app.root_window = Some(root_vp);
        }

        for (i, vp) in cli_extra_vaults.into_iter().enumerate() {
            let offset = 36.0 * ((app.children.len() + i + 1) as f32);
            app.spawn_child_vault(vp, Some(Pos2::new(80.0 + offset, 60.0 + offset)));
        }

        let mut s = app.shared.lock().unwrap();
        s.sync_open_vaults_into_config();
        s.config.save();
        drop(s);

        let mut pending = cli_files;
        pending.extend(crate::macos_open::take_pending_paths());
        if !pending.is_empty() {
            app.open_external_paths(pending);
        }

        app
    }

    fn spawn_child_vault(&mut self, vault_path: PathBuf, position: Option<Pos2>) {
        let canonical = std::fs::canonicalize(&vault_path).unwrap_or(vault_path);
        if let Some(existing_vp) = self.shared.lock().unwrap().find_viewport_for_vault(&canonical) {
            self.egui_ctx
                .send_viewport_cmd_to(existing_vp, ViewportCommand::Visible(true));
            self.egui_ctx
                .send_viewport_cmd_to(existing_vp, ViewportCommand::Focus);
            self.egui_ctx.request_repaint_of(existing_vp);
            return;
        }

        let seq = self.next_window_seq;
        self.next_window_seq += 1;
        let viewport_id = ViewportId::from_hash_of(("vault_window", seq));
        let cfg_snapshot = self.shared.lock().unwrap().config.clone();
        let builder = make_vault_viewport_builder(&canonical, &cfg_snapshot, position);
        let win = VaultWindow::new(
            self.egui_ctx.clone(),
            viewport_id,
            Arc::clone(&self.shared),
            Some(canonical),
            Instant::now(),
        );
        self.children.push(ChildWindow {
            viewport_id,
            builder,
            window: Arc::new(Mutex::new(win)),
        });
        self.shared.lock().unwrap().sync_open_vaults_into_config();
        self.shared.lock().unwrap().config.save();
        self.egui_ctx
            .send_viewport_cmd_to(viewport_id, ViewportCommand::Focus);
        self.egui_ctx.request_repaint_of(viewport_id);
    }

    fn is_viewport_alive(&self, vp_id: ViewportId) -> bool {
        if vp_id == ViewportId::ROOT {
            return self.root_window.is_some();
        }
        self.children.iter().any(|c| c.viewport_id == vp_id)
    }

    fn fallback_viewport(&self) -> Option<ViewportId> {
        let last_focused = self.shared.lock().unwrap().last_focused_viewport;
        if let Some(vp_id) = last_focused.filter(|id| self.is_viewport_alive(*id)) {
            return Some(vp_id);
        }
        if self.root_window.is_some() {
            return Some(ViewportId::ROOT);
        }
        self.children.first().map(|c| c.viewport_id)
    }

    fn target_viewport_for_external_file(&self, canonical: &Path) -> Option<ViewportId> {
        let mut vaults: Vec<(ViewportId, PathBuf)> = Vec::new();
        if let Some(root) = &self.root_window {
            if let Some(vr) = &root.vault_root {
                vaults.push((ViewportId::ROOT, vr.clone()));
            }
        }
        for child in &self.children {
            if let Some(vr) = child.window.lock().unwrap().vault_root.clone() {
                vaults.push((child.viewport_id, vr));
            }
        }
        if let Some(best) = find_best_vault_viewport(
            vaults.iter().map(|(id, p)| (*id, p.as_path())),
            canonical,
        ) {
            return Some(best);
        }
        self.fallback_viewport()
    }

    fn open_file_in_viewport(&mut self, vp_id: ViewportId, path: PathBuf) {
        if vp_id == ViewportId::ROOT {
            if let Some(root) = &mut self.root_window {
                root.open_file(path);
            } else {
                return;
            }
        } else if let Some(child) = self.children.iter().find(|c| c.viewport_id == vp_id) {
            child.window.lock().unwrap().open_file(path);
        } else {
            return;
        }
        self.shared.lock().unwrap().last_focused_viewport = Some(vp_id);
        self.egui_ctx
            .send_viewport_cmd_to(vp_id, ViewportCommand::Visible(true));
        self.egui_ctx
            .send_viewport_cmd_to(vp_id, ViewportCommand::Minimized(false));
        self.egui_ctx
            .send_viewport_cmd_to(vp_id, ViewportCommand::Focus);
        self.egui_ctx.request_repaint_of(vp_id);
    }

    fn toast_in_fallback_viewport(&mut self, msg: String) {
        let Some(vp_id) = self.fallback_viewport() else {
            return;
        };
        if vp_id == ViewportId::ROOT {
            if let Some(root) = &mut self.root_window {
                root.set_toast(msg);
            }
        } else if let Some(child) = self.children.iter().find(|c| c.viewport_id == vp_id) {
            child.window.lock().unwrap().set_toast(msg);
        }
        self.egui_ctx.request_repaint_of(vp_id);
    }

    fn open_external_paths(&mut self, paths: Vec<PathBuf>) {
        let mut seen = HashSet::new();
        for raw in paths {
            let canonical = std::fs::canonicalize(&raw).unwrap_or(raw);
            if !seen.insert(canonical.clone()) {
                continue;
            }
            if canonical.is_dir() {
                self.spawn_child_vault(canonical, None);
            } else if canonical.is_file() {
                if let Some(vp_id) = self.target_viewport_for_external_file(&canonical) {
                    self.open_file_in_viewport(vp_id, canonical);
                }
            } else {
                let name = canonical
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("文件");
                self.toast_in_fallback_viewport(format!("无法打开：{name}（文件不存在）"));
            }
        }
    }

    fn process_shared_requests(&mut self, ctx: &egui::Context) {
        let (open_requests, focus_requests, closed_viewports) = {
            let mut s = self.shared.lock().unwrap();
            (
                std::mem::take(&mut s.open_requests),
                std::mem::take(&mut s.focus_requests),
                std::mem::take(&mut s.closed_viewports),
            )
        };

        if !closed_viewports.is_empty() {
            let closed_set: HashSet<ViewportId> = closed_viewports.into_iter().collect();
            self.children.retain(|c| !closed_set.contains(&c.viewport_id));
        }

        for vp_id in focus_requests {
            ctx.send_viewport_cmd_to(vp_id, ViewportCommand::Visible(true));
            ctx.send_viewport_cmd_to(vp_id, ViewportCommand::Focus);
            ctx.request_repaint_of(vp_id);
        }

        for (vault_path, pos) in open_requests {
            self.spawn_child_vault(vault_path, pos);
        }

        let external_paths = crate::macos_open::take_pending_paths();
        if !external_paths.is_empty() {
            self.open_external_paths(external_paths);
        }

        if crate::macos_open::take_reopen_requested() {
            if let Some(vp_id) = self.fallback_viewport() {
                ctx.send_viewport_cmd_to(vp_id, ViewportCommand::Visible(true));
                ctx.send_viewport_cmd_to(vp_id, ViewportCommand::Minimized(false));
                ctx.send_viewport_cmd_to(vp_id, ViewportCommand::Focus);
                ctx.request_repaint_of(vp_id);
            }
        }

        // If the root window was closed while child windows were open, exit once the last child closes.
        if self.root_window.is_none() && self.children.is_empty() && !self.exiting {
            self.exiting = true;
            ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
            ctx.request_repaint_of(ViewportId::ROOT);
        }
    }

    fn register_child_viewports(&self, ctx: &egui::Context) {
        for child in &self.children {
            let win_arc = Arc::clone(&child.window);
            let vp_id = child.viewport_id;
            let builder = child.builder.clone();
            ctx.show_viewport_deferred(vp_id, builder, move |ui, _class| {
                let child_ctx = ui.ctx().clone();
                if child_ctx.input(|i| i.viewport().focused == Some(true)) {
                    let win = win_arc.lock().unwrap();
                    win.shared.lock().unwrap().last_focused_viewport = Some(vp_id);
                }
                let should_close = {
                    let mut win = win_arc.lock().unwrap();
                    let close_req = child_ctx.input(|i| i.viewport().close_requested());
                    if close_req && !win.close_confirmed {
                        win.flush_auto_save_tabs();
                        if win.has_dirty_tabs() {
                            win.pending_close_window = true;
                        } else {
                            win.close_confirmed = true;
                        }
                    }
                    if !win.close_confirmed {
                        win.render_ui(&child_ctx, ui);
                        if child_ctx.input(|i| i.viewport().focused == Some(true)) {
                            let ime_rect = child_ctx.output(|o| o.ime.as_ref().map(|ime| ime.cursor_rect));
                            crate::macos_ime::sync_ime_rect(ime_rect);
                        }
                    }
                    win.close_confirmed
                };
                if should_close {
                    let mut win = win_arc.lock().unwrap();
                    win.finalize_close(&child_ctx);
                }
            });
        }
    }
}

struct VaultWindow {
    viewport_id: ViewportId,
    shared: Arc<Mutex<SharedAppState>>,
    last_settings_rev: u64,
    config: AppConfig,
    palette: ThemePalette,
    available_fonts: Vec<EditorFontPreset>,
    editor_fonts: EditorFonts,
    vault_root: Option<PathBuf>,
    file_tree: FileTree,
    watcher: Option<VaultWatcher>,
    tabs: Vec<EditorTab>,
    active_tab_idx: usize,
    math_renderer: MathRenderer,
    media_renderer: MediaRenderer,
    vault_index: VaultIndex,
    outline_cache: Option<DocStatsCache>,
    backlinks_cache: Option<BacklinksCache>,
    vault_macros: MacroRegistry,
    vault_macros_raw: String,
    show_macros_modal: bool,
    macros_draft: String,
    show_appearance_popover: bool,
    pdf_outline_show_pages: bool,
    left_panel_search: bool,
    right_panel_backlinks: bool,
    show_unlinked_mentions: bool,
    fulltext_query: String,
    fulltext_case_sensitive: bool,
    fulltext_results: Vec<FileSearchResult>,
    fulltext_last_query: String,
    fulltext_last_case: bool,
    fulltext_dirty: bool,
    fulltext_just_opened: bool,
    show_find_bar: bool,
    show_replace_row: bool,
    find_query: String,
    replace_query: String,
    find_case_sensitive: bool,
    find_active_idx: usize,
    find_just_opened: bool,
    replace_just_opened: bool,
    valid_links: ValidLinkSet,
    valid_links_dirty: bool,
    last_auto_save: Option<(String, Instant)>,
    show_export_pdf_modal: bool,
    export_pdf_paper: PdfPaperSize,
    export_pdf_font: PdfFontStyle,
    export_pdf_hf: bool,
    export_pdf_open_after: bool,
    show_quick_switcher: bool,
    quick_switcher_query: String,
    quick_switcher_selected: usize,
    quick_switcher_just_opened: bool,
    status_toast: Option<(String, Instant)>,
    pending_close_tab: Option<usize>,
    pending_close_window: bool,
    close_confirmed: bool,
    recent_self_writes: HashMap<PathBuf, Instant>,
    startup_ms: f32,
    launch_instant: Instant,
    perf_logged: bool,
    theme_applied: bool,
    egui_ctx: egui::Context,
}

impl VaultWindow {
    fn new(
        egui_ctx: egui::Context,
        viewport_id: ViewportId,
        shared: Arc<Mutex<SharedAppState>>,
        vault_path: Option<PathBuf>,
        launch_instant: Instant,
    ) -> Self {
        let (config, available_fonts, settings_rev) = {
            let s = shared.lock().unwrap();
            (s.config.clone(), s.available_fonts.clone(), s.settings_rev)
        };
        let theme_id = ThemeId::from_str_or_dark(&config.theme_id, config.dark_mode);
        let palette = ThemePalette::from_id(theme_id);
        let active_font = available_fonts
            .iter()
            .find(|f| f.id == config.font_family)
            .unwrap_or(&available_fonts[0]);
        let editor_fonts = EditorFonts {
            regular: active_font.regular_family(),
            bold: active_font.bold_family(),
        };

        let mut win = Self {
            viewport_id,
            shared,
            last_settings_rev: settings_rev,
            config,
            palette,
            available_fonts,
            editor_fonts,
            vault_root: None,
            file_tree: FileTree::new(),
            watcher: None,
            tabs: Vec::new(),
            active_tab_idx: 0,
            math_renderer: MathRenderer::new(),
            media_renderer: MediaRenderer::new(),
            vault_index: VaultIndex::new(),
            outline_cache: None,
            backlinks_cache: None,
            vault_macros: MacroRegistry::new(),
            vault_macros_raw: String::new(),
            show_macros_modal: false,
            macros_draft: String::new(),
            show_appearance_popover: false,
            pdf_outline_show_pages: false,
            left_panel_search: false,
            right_panel_backlinks: false,
            show_unlinked_mentions: false,
            fulltext_query: String::new(),
            fulltext_case_sensitive: false,
            fulltext_results: Vec::new(),
            fulltext_last_query: String::new(),
            fulltext_last_case: false,
            fulltext_dirty: true,
            fulltext_just_opened: false,
            show_find_bar: false,
            show_replace_row: false,
            find_query: String::new(),
            replace_query: String::new(),
            find_case_sensitive: false,
            find_active_idx: 0,
            find_just_opened: false,
            replace_just_opened: false,
            valid_links: ValidLinkSet::default(),
            valid_links_dirty: true,
            last_auto_save: None,
            show_export_pdf_modal: false,
            export_pdf_paper: PdfPaperSize::A4,
            export_pdf_font: PdfFontStyle::Sans,
            export_pdf_hf: true,
            export_pdf_open_after: true,
            show_quick_switcher: false,
            quick_switcher_query: String::new(),
            quick_switcher_selected: 0,
            quick_switcher_just_opened: false,
            status_toast: None,
            pending_close_tab: None,
            pending_close_window: false,
            close_confirmed: false,
            recent_self_writes: HashMap::new(),
            startup_ms: 0.0,
            launch_instant,
            perf_logged: false,
            theme_applied: true,
            egui_ctx,
        };

        if let Some(vp) = vault_path {
            win.open_vault(vp, true);
        }

        win.startup_ms = launch_instant.elapsed().as_secs_f32() * 1000.0;
        if std::env::var_os("OBSIDIAN_RS_LOG_PERF").is_some() {
            eprintln!("PERF: app_new_done_ms={:.2}", win.startup_ms);
        }
        win
    }

    fn win_id(&self, key: impl std::hash::Hash + std::fmt::Debug) -> egui::Id {
        egui::Id::unique((self.viewport_id, key))
    }

    fn has_dirty_tabs(&self) -> bool {
        self.tabs.iter().any(|t| t.is_dirty())
    }

    fn sync_shared_settings(&mut self) {
        let (
            rev,
            theme_id_str,
            dark_mode,
            font_family,
            font_size,
            editor_max_width,
            live_preview,
            auto_save,
            smart_pairing,
            attachments_folder,
        ) = {
            let s = self.shared.lock().unwrap();
            if s.settings_rev == self.last_settings_rev {
                return;
            }
            (
                s.settings_rev,
                s.config.theme_id.clone(),
                s.config.dark_mode,
                s.config.font_family.clone(),
                s.config.font_size,
                s.config.editor_max_width,
                s.config.live_preview,
                s.config.auto_save,
                s.config.smart_pairing,
                s.config.attachments_folder.clone(),
            )
        };

        self.last_settings_rev = rev;
        let new_theme_id = ThemeId::from_str_or_dark(&theme_id_str, dark_mode);
        let theme_changed = new_theme_id != self.palette.id;
        let font_changed = font_family != self.config.font_family;
        let mode_changed = live_preview != self.config.live_preview;

        self.config.theme_id = new_theme_id.as_str().to_string();
        self.config.dark_mode = new_theme_id.is_dark();
        self.config.font_family = font_family;
        self.config.font_size = font_size;
        self.config.editor_max_width = editor_max_width;
        self.config.live_preview = live_preview;
        self.config.auto_save = auto_save;
        self.config.smart_pairing = smart_pairing;
        self.config.attachments_folder = attachments_folder;

        if theme_changed {
            self.palette = ThemePalette::from_id(new_theme_id);
            self.math_renderer.invalidate_all();
        }
        if font_changed {
            if let Some(preset) = self
                .available_fonts
                .iter()
                .find(|f| f.id == self.config.font_family)
            {
                self.editor_fonts = EditorFonts {
                    regular: preset.regular_family(),
                    bold: preset.bold_family(),
                };
            }
            for tab in &mut self.tabs {
                tab.reset_layout_cache();
            }
        }
        if mode_changed {
            for tab in &mut self.tabs {
                tab.reset_layout_cache();
            }
        }
    }

    fn update_global_setting(&mut self, f: impl FnOnce(&mut AppConfig)) {
        let siblings: Vec<ViewportId> = {
            let mut s = self.shared.lock().unwrap();
            f(&mut self.config);
            s.config.theme_id = self.config.theme_id.clone();
            s.config.dark_mode = self.config.dark_mode;
            s.config.font_family = self.config.font_family.clone();
            s.config.font_size = self.config.font_size;
            s.config.editor_max_width = self.config.editor_max_width;
            s.config.live_preview = self.config.live_preview;
            s.config.auto_save = self.config.auto_save;
            s.config.smart_pairing = self.config.smart_pairing;
            s.config.attachments_folder = self.config.attachments_folder.clone();
            s.settings_rev += 1;
            self.last_settings_rev = s.settings_rev;
            s.config.save();
            s.open_vault_map
                .iter()
                .map(|(id, _)| *id)
                .filter(|id| *id != self.viewport_id)
                .collect()
        };
        for vp in siblings {
            self.egui_ctx.request_repaint_of(vp);
        }
    }

    fn finalize_close(&mut self, ctx: &egui::Context) {
        let closing_vault = self.vault_root.clone();
        let mut s = self.shared.lock().unwrap();
        self.sync_reading_positions_into(&mut s.config);
        if let Some(ref vr) = closing_vault {
            let state = VaultState {
                open_tabs: self.tabs.iter().map(|t| t.path.clone()).collect(),
                active_tab: self.tabs.get(self.active_tab_idx).map(|t| t.path.clone()),
            };
            s.config.set_vault_state(vr.clone(), state);
        }
        s.remove_viewport(self.viewport_id, closing_vault);
        s.config.save();
        if self.viewport_id != ViewportId::ROOT {
            s.closed_viewports.push(self.viewport_id);
        }
        drop(s);
        ctx.request_repaint_of(ViewportId::ROOT);
    }

    fn set_toast(&mut self, msg: impl Into<String>) {
        self.status_toast = Some((msg.into(), Instant::now()));
    }

    fn focus_active_editor(&mut self) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
            tab.request_focus();
        }
    }

    fn set_theme(&mut self, theme_id: ThemeId) {
        self.palette = ThemePalette::from_id(theme_id);
        self.palette.apply_to_ctx(&self.egui_ctx);
        self.math_renderer.invalidate_all();
        self.update_global_setting(|cfg| {
            cfg.theme_id = theme_id.as_str().to_string();
            cfg.dark_mode = theme_id.is_dark();
        });
    }

    fn set_font_family(&mut self, font_id: &str) {
        let Some(preset) = self
            .available_fonts
            .iter()
            .find(|f| f.id == font_id)
            .cloned()
        else {
            return;
        };
        {
            let mut s = self.shared.lock().unwrap();
            ensure_editor_font_loaded(&self.egui_ctx, &preset, &mut s.loaded_fonts);
        }
        self.editor_fonts = EditorFonts {
            regular: preset.regular_family(),
            bold: preset.bold_family(),
        };
        for tab in &mut self.tabs {
            tab.reset_layout_cache();
        }
        self.set_toast(format!("已切换字体：{}", preset.display_name));
        let new_id = preset.id;
        self.update_global_setting(|cfg| {
            cfg.font_family = new_id;
        });
    }

    fn toggle_theme_polarity(&mut self) {
        let next = self.palette.id.toggled_polarity();
        self.set_theme(next);
    }

    fn open_quick_switcher(&mut self) {
        self.show_quick_switcher = true;
        self.show_appearance_popover = false;
        self.quick_switcher_query.clear();
        self.quick_switcher_selected = 0;
        self.quick_switcher_just_opened = true;
    }

    fn open_vault(&mut self, path: PathBuf, restore_tabs: bool) {
        let canonical = std::fs::canonicalize(&path).unwrap_or(path);
        self.vault_root = Some(canonical.clone());
        {
            let mut s = self.shared.lock().unwrap();
            s.open_vault_map.retain(|(id, _)| *id != self.viewport_id);
            s.open_vault_map.push((self.viewport_id, canonical.clone()));
            s.sync_open_vaults_into_config();
        }
        self.file_tree.set_root(canonical.clone());
        self.vault_index.set_root(canonical.clone());
        self.media_renderer.set_vault_root(Some(canonical.clone()));
        self.valid_links_dirty = true;
        self.outline_cache = None;
        self.backlinks_cache = None;
        self.fulltext_dirty = true;
        self.egui_ctx.send_viewport_cmd_to(
            self.viewport_id,
            ViewportCommand::Title(vault_window_title(&canonical)),
        );

        let (raw_macros, reg) = MacroRegistry::load_from_vault(&canonical);
        self.vault_macros_raw = raw_macros.clone();
        self.macros_draft = raw_macros;
        self.vault_macros = reg;
        self.math_renderer.invalidate_all();

        match VaultWatcher::start(&canonical, self.egui_ctx.clone(), self.viewport_id) {
            Ok(w) => self.watcher = Some(w),
            Err(e) => {
                self.watcher = None;
                self.set_toast(format!("文件监听启动失败: {e}"));
            }
        }

        self.tabs.clear();
        self.active_tab_idx = 0;

        if restore_tabs {
            let saved_state = self.shared.lock().unwrap().config.vault_state_for(&canonical);
            for p in saved_state.open_tabs {
                if p.is_file() && (p.starts_with(&canonical) || is_pdf_path(&p)) {
                    self.open_file(p);
                }
            }
            if let Some(act) = saved_state.active_tab {
                if let Some(idx) = self.tabs.iter().position(|t| t.path == act) {
                    self.active_tab_idx = idx;
                }
            }
        }

        if self.tabs.is_empty() {
            let files = self.file_tree.all_markdown_files();
            if let Some(welcome) = files
                .iter()
                .find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.contains("欢迎"))
                })
                .or_else(|| files.first())
            {
                self.open_file(welcome.clone());
            }
        }

        self.focus_active_editor();
        self.save_config();
    }

    fn open_file(&mut self, path: PathBuf) {
        self.open_file_impl(path, true);
    }

    fn open_file_impl(&mut self, path: PathBuf, show_restore_toast: bool) {
        let canonical = std::fs::canonicalize(&path).unwrap_or(path);
        if let Some(idx) = self.tabs.iter().position(|t| t.path == canonical) {
            self.active_tab_idx = idx;
            self.focus_active_editor();
            self.save_config();
            return;
        }
        if is_pdf_path(&canonical) {
            let saved = self
                .shared
                .lock()
                .unwrap()
                .config
                .pdf_positions
                .get(&canonical)
                .cloned();
            let restored_page = saved.as_ref().map(|s| s.page).unwrap_or(0);
            let tab = EditorTab::from_pdf(
                canonical,
                saved,
                self.egui_ctx.clone(),
                self.viewport_id,
            );
            let page_count = match &tab.content {
                TabContent::Pdf { viewer } => viewer.page_count(),
                _ => 0,
            };
            self.tabs.push(tab);
            self.active_tab_idx = self.tabs.len() - 1;
            if show_restore_toast && restored_page > 0 && restored_page < page_count {
                self.set_toast(format!("已恢复至第 {} / {} 页", restored_page + 1, page_count));
            }
            self.save_config();
            return;
        }
        let content = match std::fs::read_to_string(&canonical) {
            Ok(c) => c,
            Err(e) => {
                let name = canonical
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("文件");
                self.set_toast(format!("无法读取文件 {name}: {e}"));
                return;
            }
        };
        let saved = self
            .shared
            .lock()
            .unwrap()
            .config
            .markdown_positions
            .get(&canonical)
            .cloned();
        let restored_top_line = saved.as_ref().map(|s| s.top_line).unwrap_or(0);
        let tab = EditorTab::from_markdown(canonical, &content, saved);
        let line_count = match &tab.content {
            TabContent::Markdown { doc, .. } => doc.len_lines(),
            _ => 0,
        };
        self.tabs.push(tab);
        self.active_tab_idx = self.tabs.len() - 1;
        if show_restore_toast && restored_top_line > 0 && restored_top_line < line_count {
            self.set_toast(format!("已恢复至第 {} 行", restored_top_line + 1));
        }
        self.focus_active_editor();
        self.save_config();
    }

    fn resolve_link_path(&self, raw_path: &str) -> Option<PathBuf> {
        let normalized = raw_path.replace('\\', "/");
        let trimmed = normalized.trim();
        if trimmed.is_empty() {
            return None;
        }

        let try_candidate = |base: &Path, rel: &str| -> Option<PathBuf> {
            let direct = base.join(rel);
            if direct.is_file() {
                return Some(direct);
            }
            if Path::new(rel).extension().is_none() {
                let with_md = base.join(format!("{rel}.md"));
                if with_md.is_file() {
                    return Some(with_md);
                }
            }
            None
        };

        // 1. Absolute path
        let as_path = Path::new(trimmed);
        if as_path.is_absolute() {
            if as_path.is_file() {
                return Some(as_path.to_path_buf());
            }
            if as_path.extension().is_none() {
                let with_md = PathBuf::from(format!("{trimmed}.md"));
                if with_md.is_file() {
                    return Some(with_md);
                }
            }
        }

        // 2. Relative to active file's parent directory
        if let Some(active_dir) = self
            .tabs
            .get(self.active_tab_idx)
            .and_then(|t| t.path.parent())
        {
            if let Some(found) = try_candidate(active_dir, trimmed) {
                return Some(found);
            }
        }

        // 3. Relative to vault root (including leading `/` vault-relative paths)
        if let Some(root) = self.vault_root.as_deref() {
            let vault_rel = trimmed.trim_start_matches('/');
            if let Some(found) = try_candidate(root, vault_rel) {
                return Some(found);
            }
        }

        // 4. Vault-wide WikiLink / filename / stem fallback
        self.file_tree.resolve_wikilink(trimmed)
    }

    fn jump_active_markdown_anchor(&mut self, frag: &str, opened_new_file: bool) {
        let Some(tab) = self.tabs.get_mut(self.active_tab_idx) else {
            return;
        };
        let TabContent::Markdown { doc, editor, .. } = &mut tab.content else {
            return;
        };
        if frag.is_empty() {
            editor.jump_to_byte(doc, 0);
            return;
        }
        if let Some(pos) = doc.find_heading_byte(frag) {
            editor.jump_to_byte(doc, pos);
        } else if opened_new_file {
            self.set_toast(format!("已打开文件，未找到标题: {frag}"));
        } else {
            self.set_toast(format!("本文件未找到标题: {frag}"));
        }
    }

    fn handle_markdown_link(&mut self, raw_target: &str, is_wikilink: bool) {
        let trimmed = raw_target
            .trim()
            .trim_start_matches('<')
            .trim_end_matches('>')
            .trim();
        if trimmed.is_empty() {
            return;
        }

        // External web / mailto links -> open with macOS default handler
        let lower = trimmed.to_ascii_lowercase();
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || lower.starts_with("mailto:")
        {
            #[cfg(target_os = "macos")]
            {
                let _ = std::process::Command::new("open").arg(trimmed).spawn();
            }
            return;
        }

        // Split optional `#anchor`
        let (raw_path, has_hash, raw_frag) = match trimmed.split_once('#') {
            Some((p, f)) => (p.trim(), true, f.trim()),
            None => (trimmed, false, ""),
        };

        let raw_path_no_scheme = raw_path
            .strip_prefix("file://localhost")
            .or_else(|| raw_path.strip_prefix("file://"))
            .unwrap_or(raw_path);
        let path_part = crate::document::percent_decode(raw_path_no_scheme)
            .trim()
            .to_string();
        let frag = crate::document::percent_decode(raw_frag).trim().to_string();

        // Same-file anchor: `#heading`, `[顶部](#)`, `[[#heading]]`
        if path_part.is_empty() {
            if has_hash {
                self.jump_active_markdown_anchor(&frag, false);
            }
            return;
        }

        // File link: resolve target path
        if let Some(resolved) = self.resolve_link_path(&path_part) {
            let resolved_canon = std::fs::canonicalize(&resolved).unwrap_or(resolved);
            let active_path = self.tabs.get(self.active_tab_idx).map(|t| t.path.clone());

            // Target points to the currently open file -> jump in place without opening another tab
            if active_path.as_ref() == Some(&resolved_canon) {
                if has_hash {
                    if is_pdf_path(&resolved_canon) {
                        if let Some(p1) = parse_pdf_page_anchor(&frag) {
                            if let Some(TabContent::Pdf { viewer }) =
                                self.tabs.get_mut(self.active_tab_idx).map(|t| &mut t.content)
                            {
                                viewer.jump_to_page(p1 - 1);
                            }
                        }
                    } else {
                        self.jump_active_markdown_anchor(&frag, false);
                    }
                }
                return;
            }

            // Different file -> open in a new tab (or switch to it if already open)
            if !is_pdf_path(&resolved_canon) && std::fs::read_to_string(&resolved_canon).is_err() {
                // Non-UTF8 binary file (e.g. image/archive) -> delegate to macOS Finder/default app
                #[cfg(target_os = "macos")]
                {
                    let _ = std::process::Command::new("open")
                        .arg(&resolved_canon)
                        .spawn();
                }
                return;
            }

            self.open_file_impl(resolved_canon.clone(), !has_hash);
            if has_hash {
                if is_pdf_path(&resolved_canon) {
                    if let Some(p1) = parse_pdf_page_anchor(&frag) {
                        if let Some(TabContent::Pdf { viewer }) =
                            self.tabs.get_mut(self.active_tab_idx).map(|t| &mut t.content)
                        {
                            viewer.jump_to_page(p1 - 1);
                            self.set_toast(format!("已跳转至第 {} 页", p1));
                        }
                    }
                } else {
                    self.jump_active_markdown_anchor(&frag, true);
                }
            }
        } else if is_wikilink && !is_pdf_path(Path::new(&path_part)) {
            if let Some(root) = self.vault_root.clone() {
                let target_rel = path_part.trim_start_matches('/');
                let p = if Path::new(target_rel).extension().is_some() {
                    root.join(target_rel)
                } else {
                    root.join(format!("{target_rel}.md"))
                };
                self.create_file_at(p);
            }
        } else {
            self.set_toast(format!("未找到链接目标: {path_part}"));
        }
    }

    fn pick_pdf_dialog(&mut self) {
        if let Some(file) = rfd::FileDialog::new()
            .set_title("选择要阅读的 PDF 文件")
            .add_filter("PDF 文档", &["pdf", "PDF"])
            .pick_file()
        {
            self.open_file(file);
        }
    }

    fn ensure_valid_links(&mut self) {
        if !self.valid_links_dirty {
            return;
        }
        let files = self.file_tree.all_vault_files();
        self.valid_links = ValidLinkSet::from_vault_files(self.vault_root.as_deref(), &files);
        self.valid_links_dirty = false;
    }

    fn rewrite_vault_links_for_move(
        &mut self,
        old_canon: &Path,
        new_canon: &Path,
        is_dir: bool,
    ) -> (usize, usize) {
        let md_files = self.file_tree.all_markdown_files();
        let vault_root = self.vault_root.clone();
        let mut updated_files = 0usize;
        let mut updated_links = 0usize;
        let mut changed_paths = Vec::new();

        for cur_path in md_files {
            let cur_canon = std::fs::canonicalize(&cur_path).unwrap_or_else(|_| cur_path.clone());
            let source_old = if cur_canon == new_canon {
                old_canon.to_path_buf()
            } else if is_dir {
                rewrite_moved_path(&cur_canon, new_canon, old_canon)
                    .unwrap_or_else(|| cur_canon.clone())
            } else {
                cur_canon.clone()
            };

            let open_idx = self.tabs.iter().position(|t| {
                let tp = std::fs::canonicalize(&t.path).unwrap_or_else(|_| t.path.clone());
                tp == cur_canon
            });

            if let Some(ti) = open_idx {
                let (was_dirty, text) = match &self.tabs[ti].content {
                    TabContent::Markdown { doc, .. } => (doc.is_dirty(), doc.full_text()),
                    TabContent::Pdf { .. } => continue,
                };
                let (updated, count) = rewrite_links_for_move(
                    &text,
                    &source_old,
                    &cur_canon,
                    vault_root.as_deref(),
                    old_canon,
                    new_canon,
                    is_dir,
                );
                if count > 0 {
                    if let TabContent::Markdown { doc, editor, .. } = &mut self.tabs[ti].content {
                        doc.rewrite_buffer_preserve_cursor(&updated);
                        editor.reset_layout_cache();
                        if !was_dirty && std::fs::write(&cur_canon, &updated).is_ok() {
                            doc.mark_saved();
                            self.recent_self_writes
                                .insert(cur_canon.clone(), Instant::now());
                        }
                    }
                    self.vault_index.update_live_content(&cur_canon, &updated);
                    changed_paths.push(cur_canon);
                    updated_files += 1;
                    updated_links += count;
                }
            } else if let Ok(raw) = std::fs::read_to_string(&cur_canon) {
                let normalized = raw.replace("\r\n", "\n");
                let (updated, count) = rewrite_links_for_move(
                    &normalized,
                    &source_old,
                    &cur_canon,
                    vault_root.as_deref(),
                    old_canon,
                    new_canon,
                    is_dir,
                );
                if count > 0 && std::fs::write(&cur_canon, &updated).is_ok() {
                    self.recent_self_writes
                        .insert(cur_canon.clone(), Instant::now());
                    self.vault_index.update_live_content(&cur_canon, &updated);
                    changed_paths.push(cur_canon);
                    updated_files += 1;
                    updated_links += count;
                }
            }
        }

        if !changed_paths.is_empty() {
            self.vault_index.invalidate_paths(&changed_paths);
            self.media_renderer.invalidate_paths(&changed_paths);
        }
        self.vault_index.mark_dirty();
        self.backlinks_cache = None;
        self.media_renderer.invalidate_resolved_paths();
        self.fulltext_dirty = true;
        self.valid_links_dirty = true;
        (updated_files, updated_links)
    }

    fn save_tab(&mut self, idx: usize) {
        self.save_tab_impl(idx, false);
    }

    fn save_tab_impl(&mut self, idx: usize, is_auto: bool) -> bool {
        let Some(tab) = self.tabs.get_mut(idx) else {
            return false;
        };
        let TabContent::Markdown {
            doc,
            external_conflict,
            ..
        } = &mut tab.content
        else {
            if !is_auto {
                self.save_config();
                self.set_toast("已记忆当前 PDF 阅读位置");
            }
            return true;
        };
        if is_auto && *external_conflict {
            return false;
        }
        let text = doc.full_text();
        if let Some(parent) = tab.path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        match std::fs::write(&tab.path, &text) {
            Ok(()) => {
                doc.mark_saved();
                *external_conflict = false;
                let path = tab.path.clone();
                let title = tab.title.clone();
                self.vault_index.update_live_content(&path, &text);
                self.media_renderer.invalidate_paths(std::slice::from_ref(&path));
                self.fulltext_dirty = true;
                self.recent_self_writes.insert(path, Instant::now());
                if is_auto {
                    self.last_auto_save = Some((title, Instant::now()));
                } else {
                    self.set_toast(format!("已保存 {title}"));
                }
                true
            }
            Err(e) => {
                self.set_toast(format!("保存失败: {e}"));
                false
            }
        }
    }

    fn tick_auto_save(&mut self, ctx: &egui::Context) {
        if !self.config.auto_save {
            return;
        }
        let mut due_indices = Vec::new();
        let mut min_rem: Option<f32> = None;
        for (idx, tab) in self.tabs.iter().enumerate() {
            if let TabContent::Markdown {
                doc,
                external_conflict,
                ..
            } = &tab.content
            {
                if *external_conflict || !doc.is_dirty() {
                    continue;
                }
                if let Some(last_edit) = doc.last_edit_at {
                    let elapsed = last_edit.elapsed().as_secs_f32();
                    if elapsed >= AUTO_SAVE_DEBOUNCE_SECS {
                        due_indices.push(idx);
                    } else {
                        let rem = (AUTO_SAVE_DEBOUNCE_SECS - elapsed).max(0.05);
                        min_rem = Some(min_rem.map_or(rem, |m| m.min(rem)));
                    }
                }
            }
        }
        for idx in due_indices {
            self.save_tab_impl(idx, true);
        }
        if let Some(rem) = min_rem {
            ctx.request_repaint_after(Duration::from_secs_f32(rem));
        }
    }

    fn flush_auto_save_tabs(&mut self) {
        if !self.config.auto_save {
            return;
        }
        for idx in 0..self.tabs.len() {
            let should_save = matches!(
                &self.tabs[idx].content,
                TabContent::Markdown { doc, external_conflict: false, .. } if doc.is_dirty()
            );
            if should_save {
                self.save_tab_impl(idx, true);
            }
        }
    }

    fn save_active_tab(&mut self) {
        if !self.tabs.is_empty() {
            self.save_tab(self.active_tab_idx);
        }
    }

    fn create_new_note_auto(&mut self) {
        let Some(root) = self.vault_root.clone() else {
            return;
        };
        let mut idx = 1usize;
        let path = loop {
            let name = if idx == 1 {
                "未命名笔记.md".to_string()
            } else {
                format!("未命名笔记 {idx}.md")
            };
            let candidate = root.join(name);
            if !candidate.exists() {
                break candidate;
            }
            idx += 1;
        };
        self.create_file_at(path);
    }

    fn create_file_at(&mut self, path: PathBuf) {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if !path.exists() {
            let title = path
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("新笔记");
            let initial = format!("# {title}\n\n");
            if let Err(e) = std::fs::write(&path, initial) {
                self.set_toast(format!("创建文件失败: {e}"));
                return;
            }
        }
        self.file_tree.refresh();
        self.valid_links_dirty = true;
        self.open_file(path);
        if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
            if let TabContent::Markdown { doc, editor, .. } = &mut tab.content {
                let end = doc.len_bytes();
                doc.set_cursor(end, false);
                editor.request_focus();
            }
        }
    }

    fn close_tab(&mut self, idx: usize, force: bool) {
        let Some(tab) = self.tabs.get(idx) else {
            return;
        };
        if !force && tab.is_dirty() {
            let can_auto_flush = self.config.auto_save
                && matches!(
                    &tab.content,
                    TabContent::Markdown {
                        external_conflict: false,
                        ..
                    }
                );
            if can_auto_flush {
                self.save_tab_impl(idx, true);
            }
        }
        let Some(tab) = self.tabs.get(idx) else {
            return;
        };
        if !force && tab.is_dirty() {
            self.pending_close_tab = Some(idx);
            return;
        }
        {
            let mut s = self.shared.lock().unwrap();
            match &tab.content {
                TabContent::Pdf { viewer } => {
                    s.config
                        .pdf_positions
                        .insert(tab.path.clone(), viewer.reading_state());
                }
                TabContent::Markdown { editor, .. } => {
                    let state = editor.reading_state();
                    if state.is_initial() {
                        s.config.markdown_positions.remove(&tab.path);
                    } else {
                        s.config
                            .markdown_positions
                            .insert(tab.path.clone(), state);
                    }
                }
            }
        }
        self.tabs.remove(idx);
        if self.active_tab_idx >= self.tabs.len() && !self.tabs.is_empty() {
            self.active_tab_idx = self.tabs.len() - 1;
        }
        self.focus_active_editor();
        self.save_config();
    }

    fn poll_watcher(&mut self) {
        let mut events = Vec::new();
        if let Some(w) = &self.watcher {
            while let Some(ev) = w.try_recv() {
                events.push(ev);
            }
        }
        if events.is_empty() {
            return;
        }

        self.recent_self_writes
            .retain(|_, t| t.elapsed().as_secs_f32() < 1.5);

        let mut tree_dirty = false;
        let mut reloaded_any = false;
        let mut changed_paths: Vec<PathBuf> = Vec::new();

        for ev in events {
            match ev {
                WatchEvent::TreeChanged => {
                    tree_dirty = true;
                }
                WatchEvent::MacrosChanged => {
                    if let Some(root) = self.vault_root.clone() {
                        let self_wrote = self
                            .recent_self_writes
                            .contains_key(&vault_macros_path(&root));
                        let (raw, reg) = MacroRegistry::load_from_vault(&root);
                        self.vault_macros_raw = raw.clone();
                        if !self.show_macros_modal {
                            self.macros_draft = raw;
                        }
                        self.vault_macros = reg;
                        self.math_renderer.invalidate_all();
                        if !self_wrote {
                            self.set_toast("已同步外部宏定义");
                        }
                    }
                }
                WatchEvent::FilesChanged(paths) => {
                    for p in paths {
                        let canon = std::fs::canonicalize(&p).unwrap_or(p.clone());
                        if self.recent_self_writes.contains_key(&canon)
                            || self.recent_self_writes.contains_key(&p)
                        {
                            continue;
                        }
                        changed_paths.push(p.clone());
                        if canon != p {
                            changed_paths.push(canon.clone());
                        }
                        if let Some(tab) = self
                            .tabs
                            .iter_mut()
                            .find(|t| t.path == canon || t.path == p)
                        {
                            if let TabContent::Markdown {
                                doc,
                                editor,
                                external_conflict,
                            } = &mut tab.content
                            {
                                if let Ok(disk_content) = std::fs::read_to_string(&tab.path) {
                                    let disk_norm = disk_content.replace("\r\n", "\n");
                                    let cur_text = doc.full_text();
                                    if disk_norm == cur_text {
                                        *external_conflict = false;
                                        continue;
                                    }
                                    if doc.is_dirty() {
                                        *external_conflict = true;
                                    } else {
                                        doc.replace_all_from_disk(&disk_norm);
                                        editor.reset_layout_cache();
                                        *external_conflict = false;
                                        reloaded_any = true;
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }

        if !changed_paths.is_empty() {
            self.vault_index.invalidate_paths(&changed_paths);
            self.media_renderer.invalidate_paths(&changed_paths);
            self.fulltext_dirty = true;
        }
        if tree_dirty {
            self.file_tree.refresh();
            self.vault_index.mark_dirty();
            self.backlinks_cache = None;
            self.media_renderer.invalidate_resolved_paths();
            self.fulltext_dirty = true;
            self.valid_links_dirty = true;
        }
        if reloaded_any {
            self.set_toast("已自动同步外部文件修改");
        }
    }

    fn handle_global_shortcuts(&mut self, ctx: &egui::Context) {
        let mut actions = Vec::new();
        ctx.input(|i| {
            let m = i.modifiers;
            if i.key_pressed(Key::Escape) {
                actions.push("escape");
            } else if m.command && i.key_pressed(Key::P) {
                actions.push("quick_switcher");
            } else if m.command && i.key_pressed(Key::S) {
                actions.push("save");
            } else if m.command && (i.key_pressed(Key::N) || i.key_pressed(Key::T)) {
                actions.push("new");
            } else if m.command && i.key_pressed(Key::W) {
                actions.push("close");
            } else if m.command && m.shift && i.key_pressed(Key::O) {
                actions.push("toggle_outline");
            } else if m.command && m.shift && i.key_pressed(Key::F) {
                actions.push("global_search");
            } else if m.command && m.shift && i.key_pressed(Key::E) {
                actions.push("export_pdf");
            } else if m.command && m.shift && i.key_pressed(Key::Enter) {
                actions.push("toggle_zen");
            } else if m.command && m.alt && !m.shift && i.key_pressed(Key::F) {
                actions.push("replace_in_file");
            } else if m.command && !m.shift && i.key_pressed(Key::F) {
                actions.push("find_in_file");
            } else if m.command && i.key_pressed(Key::O) {
                actions.push("open_vault");
            } else if m.command && i.key_pressed(Key::Backslash) {
                actions.push("toggle_sidebar");
            } else if m.command && (i.key_pressed(Key::E) || i.key_pressed(Key::Slash)) {
                actions.push("toggle_mode");
            } else if m.command && m.shift && i.key_pressed(Key::L) {
                actions.push("toggle_theme");
            } else if m.command && (i.key_pressed(Key::Equals) || i.key_pressed(Key::Plus)) {
                actions.push("font_up");
            } else if m.command && i.key_pressed(Key::Minus) {
                actions.push("font_down");
            } else if m.command && m.shift && i.key_pressed(Key::CloseBracket) {
                actions.push("next_tab");
            } else if m.command && m.shift && i.key_pressed(Key::OpenBracket) {
                actions.push("prev_tab");
            }
        });

        for a in actions {
            match a {
                "escape" => {
                    if self.show_quick_switcher {
                        self.show_quick_switcher = false;
                        self.focus_active_editor();
                    } else if self.show_export_pdf_modal {
                        self.show_export_pdf_modal = false;
                        self.focus_active_editor();
                    } else if self.show_find_bar {
                        self.show_find_bar = false;
                        self.focus_active_editor();
                    } else if self.show_appearance_popover {
                        self.show_appearance_popover = false;
                        self.focus_active_editor();
                    } else if self.show_macros_modal {
                        self.show_macros_modal = false;
                        self.focus_active_editor();
                    } else if self.pending_close_window {
                        self.pending_close_window = false;
                        self.focus_active_editor();
                    } else if self.pending_close_tab.is_some() {
                        self.pending_close_tab = None;
                        self.focus_active_editor();
                    }
                }
                "quick_switcher" => {
                    if self.show_quick_switcher {
                        self.show_quick_switcher = false;
                        self.focus_active_editor();
                    } else {
                        self.open_quick_switcher();
                    }
                }
                "save" => self.save_active_tab(),
                "new" => self.create_new_note_auto(),
                "close" => {
                    if !self.tabs.is_empty() {
                        self.close_tab(self.active_tab_idx, false);
                    }
                }
                "open_vault" => self.pick_vault_dialog(),
                "toggle_sidebar" => {
                    if self.config.zen_mode {
                        self.config.zen_mode = false;
                        self.config.sidebar_open = true;
                    } else {
                        self.config.sidebar_open = !self.config.sidebar_open;
                    }
                    self.save_config();
                }
                "toggle_outline" => {
                    if self.config.zen_mode {
                        self.config.zen_mode = false;
                        self.config.outline_open = true;
                    } else {
                        self.config.outline_open = !self.config.outline_open;
                    }
                    self.save_config();
                }
                "global_search" => {
                    self.config.zen_mode = false;
                    self.config.sidebar_open = true;
                    self.left_panel_search = true;
                    self.fulltext_dirty = true;
                    self.fulltext_just_opened = true;
                    self.save_config();
                }
                "find_in_file" => {
                    if self.tabs.get(self.active_tab_idx).is_some_and(|t| !t.is_pdf()) {
                        self.show_find_bar = true;
                        self.find_just_opened = true;
                    }
                }
                "replace_in_file" => {
                    if self.tabs.get(self.active_tab_idx).is_some_and(|t| !t.is_pdf()) {
                        if !self.show_find_bar {
                            self.show_find_bar = true;
                            self.show_replace_row = true;
                            if self.find_query.is_empty() {
                                self.find_just_opened = true;
                            } else {
                                self.replace_just_opened = true;
                            }
                        } else {
                            self.show_replace_row = !self.show_replace_row;
                            if self.show_replace_row {
                                self.replace_just_opened = true;
                            }
                        }
                    }
                }
                "export_pdf" => {
                    if self.tabs.get(self.active_tab_idx).is_some_and(|t| !t.is_pdf()) {
                        self.show_export_pdf_modal = true;
                    } else {
                        self.set_toast("请先打开一个 Markdown 笔记");
                    }
                }
                "toggle_zen" => {
                    self.config.zen_mode = !self.config.zen_mode;
                    self.save_config();
                    self.set_toast(if self.config.zen_mode {
                        "已进入专注写作模式 (Cmd+Shift+Enter 退出)"
                    } else {
                        "已退出专注模式"
                    });
                }
                "toggle_mode" => {
                    let next = !self.config.live_preview;
                    for tab in &mut self.tabs {
                        tab.reset_layout_cache();
                    }
                    self.update_global_setting(|cfg| cfg.live_preview = next);
                }
                "toggle_theme" => self.toggle_theme_polarity(),
                "font_up" => {
                    if let Some(TabContent::Pdf { viewer }) =
                        self.tabs.get_mut(self.active_tab_idx).map(|t| &mut t.content)
                    {
                        viewer.zoom_in();
                    } else {
                        let next = (self.config.font_size + 1.0).min(26.0);
                        self.update_global_setting(|cfg| cfg.font_size = next);
                    }
                }
                "font_down" => {
                    if let Some(TabContent::Pdf { viewer }) =
                        self.tabs.get_mut(self.active_tab_idx).map(|t| &mut t.content)
                    {
                        viewer.zoom_out();
                    } else {
                        let next = (self.config.font_size - 1.0).max(12.0);
                        self.update_global_setting(|cfg| cfg.font_size = next);
                    }
                }
                "next_tab" if !self.tabs.is_empty() => {
                    self.active_tab_idx = (self.active_tab_idx + 1) % self.tabs.len();
                    self.focus_active_editor();
                    self.save_config();
                }
                "prev_tab" if !self.tabs.is_empty() => {
                    self.active_tab_idx =
                        (self.active_tab_idx + self.tabs.len() - 1) % self.tabs.len();
                    self.focus_active_editor();
                    self.save_config();
                }
                _ => {}
            }
        }
    }

    fn pick_vault_dialog(&mut self) {
        if let Some(folder) = rfd::FileDialog::new()
            .set_title("打开仓库文件夹")
            .pick_folder()
        {
            self.request_open_vault(folder);
        }
    }

    fn request_open_vault(&mut self, folder: PathBuf) {
        let canonical = std::fs::canonicalize(&folder).unwrap_or(folder);
        if self.vault_root.as_deref() == Some(canonical.as_path()) {
            self.set_toast("当前窗口已打开此仓库");
            return;
        }
        let existing = {
            let s = self.shared.lock().unwrap();
            s.find_viewport_for_vault(&canonical)
        };
        if let Some(existing_vp) = existing {
            {
                let mut s = self.shared.lock().unwrap();
                s.focus_requests.push(existing_vp);
            }
            self.egui_ctx
                .send_viewport_cmd_to(existing_vp, ViewportCommand::Visible(true));
            self.egui_ctx
                .send_viewport_cmd_to(existing_vp, ViewportCommand::Focus);
            self.egui_ctx.request_repaint_of(ViewportId::ROOT);
            self.set_toast("该仓库已在另一个窗口中打开");
            return;
        }

        let cascade_pos = self
            .egui_ctx
            .input(|i| i.viewport().outer_rect)
            .map(|r| Pos2::new(r.min.x + 36.0, r.min.y + 36.0));
        {
            let mut s = self.shared.lock().unwrap();
            s.open_requests.push((canonical, cascade_pos));
        }
        self.egui_ctx.request_repaint_of(ViewportId::ROOT);
    }

    fn handle_tree_actions(&mut self, actions: Vec<TreeAction>) {
        for action in actions {
            match action {
                TreeAction::OpenFile(p) => self.open_file(p),
                TreeAction::CreateFile(p) => self.create_file_at(p),
                TreeAction::CreateFolder(p) => {
                    let _ = std::fs::create_dir_all(&p);
                    self.file_tree.refresh();
                    self.valid_links_dirty = true;
                }
                TreeAction::Rename { old, new } => {
                    let is_dir = old.is_dir();
                    let old_canon = std::fs::canonicalize(&old).unwrap_or_else(|_| old.clone());
                    if std::fs::rename(&old, &new).is_ok() {
                        let new_canon = std::fs::canonicalize(&new).unwrap_or(new);
                        {
                            let mut s = self.shared.lock().unwrap();
                            rewrite_path_map(&mut s.config.markdown_positions, &old_canon, &new_canon);
                            rewrite_path_map(&mut s.config.pdf_positions, &old_canon, &new_canon);
                        }
                        if is_dir {
                            let old_expanded: Vec<PathBuf> =
                                self.file_tree.expanded.drain().collect();
                            for p in old_expanded {
                                let updated =
                                    rewrite_moved_path(&p, &old_canon, &new_canon).unwrap_or(p);
                                self.file_tree.expanded.insert(updated);
                            }
                        }
                        for tab in &mut self.tabs {
                            let tp_canon =
                                std::fs::canonicalize(&tab.path).unwrap_or_else(|_| tab.path.clone());
                            if let Some(updated) =
                                rewrite_moved_path(&tp_canon, &old_canon, &new_canon)
                                    .or_else(|| rewrite_moved_path(&tab.path, &old, &new_canon))
                            {
                                tab.path = updated;
                                if !is_dir {
                                    tab.title = tab
                                        .path
                                        .file_stem()
                                        .and_then(|s| s.to_str())
                                        .unwrap_or("未命名")
                                        .to_string();
                                }
                            }
                        }
                        self.file_tree.refresh();
                        let (files_n, links_n) =
                            self.rewrite_vault_links_for_move(&old_canon, &new_canon, is_dir);
                        self.save_config();
                        if links_n > 0 {
                            self.set_toast(format!(
                                "已重命名并更新 {files_n} 个文件中的 {links_n} 处链接"
                            ));
                        }
                    }
                }
                TreeAction::Move { src, target_dir } => {
                    let is_dir = src.is_dir();
                    if !can_move_into_dir(&src, &target_dir, is_dir) {
                        continue;
                    }
                    let Some(name) = src.file_name() else {
                        continue;
                    };
                    let dest = target_dir.join(name);
                    if dest.exists() {
                        self.set_toast(format!(
                            "目标文件夹已存在同名项：{}",
                            name.to_string_lossy()
                        ));
                        continue;
                    }
                    let src_canon = std::fs::canonicalize(&src).unwrap_or_else(|_| src.clone());
                    match std::fs::rename(&src, &dest) {
                        Ok(()) => {
                            let dest_canon = std::fs::canonicalize(&dest).unwrap_or(dest);
                            {
                                let mut s = self.shared.lock().unwrap();
                                rewrite_path_map(&mut s.config.markdown_positions, &src_canon, &dest_canon);
                                rewrite_path_map(&mut s.config.pdf_positions, &src_canon, &dest_canon);
                            }
                            let old_expanded: Vec<PathBuf> =
                                self.file_tree.expanded.drain().collect();
                            for p in old_expanded {
                                let updated =
                                    rewrite_moved_path(&p, &src_canon, &dest_canon).unwrap_or(p);
                                self.file_tree.expanded.insert(updated);
                            }
                            for tab in &mut self.tabs {
                                let tp_canon = std::fs::canonicalize(&tab.path)
                                    .unwrap_or_else(|_| tab.path.clone());
                                if let Some(updated) =
                                    rewrite_moved_path(&tp_canon, &src_canon, &dest_canon)
                                        .or_else(|| rewrite_moved_path(&tab.path, &src, &dest_canon))
                                {
                                    tab.path = updated;
                                }
                            }
                            self.file_tree.expanded.insert(target_dir.clone());
                            self.file_tree.refresh();
                            let (files_n, links_n) =
                                self.rewrite_vault_links_for_move(&src_canon, &dest_canon, is_dir);
                            self.save_config();
                            let folder_name =
                                target_dir_label(&target_dir, self.vault_root.as_deref());
                            if links_n > 0 {
                                self.set_toast(format!(
                                    "已将 {} 移动到 {folder_name}，并更新 {files_n} 个文件中的 {links_n} 处链接",
                                    name.to_string_lossy()
                                ));
                            } else {
                                self.set_toast(format!(
                                    "已将 {} 移动到 {}",
                                    name.to_string_lossy(),
                                    folder_name
                                ));
                            }
                        }
                        Err(e) => {
                            self.set_toast(format!("移动失败: {e}"));
                        }
                    }
                }
                TreeAction::ImportExternalFiles { paths, target_dir } => {
                    let mut imported = 0usize;
                    let mut last_err: Option<String> = None;
                    let mut skipped_exists: Option<String> = None;
                    let mut skipped_same = false;
                    for src in paths {
                        if !src.exists() {
                            continue;
                        }
                        let Some(name) = src.file_name() else {
                            continue;
                        };
                        let dest = target_dir.join(name);
                        if src.is_file() {
                            let src_canon =
                                std::fs::canonicalize(&src).unwrap_or_else(|_| src.clone());
                            if dest.exists() {
                                let dest_canon =
                                    std::fs::canonicalize(&dest).unwrap_or_else(|_| dest.clone());
                                if src_canon == dest_canon {
                                    skipped_same = true;
                                } else {
                                    skipped_exists = Some(name.to_string_lossy().to_string());
                                }
                                continue;
                            }
                            match std::fs::copy(&src, &dest) {
                                Ok(_) => imported += 1,
                                Err(e) => last_err = Some(e.to_string()),
                            }
                        } else if src.is_dir() {
                            last_err = Some("暂不支持拖入外部文件夹".to_string());
                        }
                    }
                    if imported > 0 {
                        self.file_tree.expanded.insert(target_dir.clone());
                        self.file_tree.refresh();
                        self.valid_links_dirty = true;
                        self.media_renderer.invalidate_resolved_paths();
                        self.fulltext_dirty = true;
                        let folder_name = target_dir_label(&target_dir, self.vault_root.as_deref());
                        self.set_toast(format!("已导入 {imported} 个文件到 {folder_name}"));
                    } else if let Some(err) = last_err {
                        self.set_toast(format!("导入失败: {err}"));
                    } else if let Some(name) = skipped_exists {
                        self.set_toast(format!("目标文件夹已存在同名文件：{name}"));
                    } else if skipped_same {
                        self.set_toast("文件已在目标文件夹中");
                    }
                }
                TreeAction::Delete(p) => {
                    let ok = if p.is_dir() {
                        std::fs::remove_dir_all(&p).is_ok()
                    } else {
                        std::fs::remove_file(&p).is_ok()
                    };
                    if ok {
                        {
                            let mut s = self.shared.lock().unwrap();
                            s.config
                                .markdown_positions
                                .retain(|path, _| !path.starts_with(&p));
                            s.config
                                .pdf_positions
                                .retain(|path, _| !path.starts_with(&p));
                        }
                        self.tabs.retain(|t| !t.path.starts_with(&p));
                        if self.active_tab_idx >= self.tabs.len() && !self.tabs.is_empty() {
                            self.active_tab_idx = self.tabs.len() - 1;
                        }
                        self.file_tree.refresh();
                        self.vault_index.mark_dirty();
                        self.backlinks_cache = None;
                        self.media_renderer.invalidate_resolved_paths();
                        self.fulltext_dirty = true;
                        self.valid_links_dirty = true;
                        self.save_config();
                    }
                }
                TreeAction::RevealInFinder(p) => {
                    #[cfg(target_os = "macos")]
                    {
                        let _ = std::process::Command::new("open").arg("-R").arg(p).spawn();
                    }
                }
                TreeAction::OpenVaultPicker => self.pick_vault_dialog(),
                TreeAction::OpenMacrosEditor => {
                    self.macros_draft = self.vault_macros_raw.clone();
                    self.show_macros_modal = true;
                }
            }
        }
    }

    fn sync_reading_positions_into(&self, cfg: &mut AppConfig) {
        for tab in &self.tabs {
            match &tab.content {
                TabContent::Pdf { viewer } => {
                    cfg.pdf_positions
                        .insert(tab.path.clone(), viewer.reading_state());
                }
                TabContent::Markdown { editor, .. } => {
                    let state = editor.reading_state();
                    if state.is_initial() {
                        cfg.markdown_positions.remove(&tab.path);
                    } else {
                        cfg.markdown_positions.insert(tab.path.clone(), state);
                    }
                }
            }
        }
    }

    fn save_config(&mut self) {
        let mut s = self.shared.lock().unwrap();
        self.sync_reading_positions_into(&mut s.config);
        s.config.sidebar_open = self.config.sidebar_open;
        s.config.sidebar_width = self.config.sidebar_width;
        s.config.outline_open = self.config.outline_open;
        s.config.outline_width = self.config.outline_width;
        s.config.zen_mode = self.config.zen_mode;
        if let Some(ref vr) = self.vault_root {
            let state = VaultState {
                open_tabs: self.tabs.iter().map(|t| t.path.clone()).collect(),
                active_tab: self.tabs.get(self.active_tab_idx).map(|t| t.path.clone()),
            };
            s.config.set_vault_state(vr.clone(), state);
        }
        s.sync_open_vaults_into_config();
        s.config.save();
    }

    fn render_activity_rail(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette.clone();
        ui.vertical_centered(|ui| {
            ui.add_space(10.0);

            // Geometric Obsidian crystal emblem
            let (logo_rect, logo_resp) = ui.allocate_exact_size(Vec2::splat(28.0), Sense::click());
            let c = logo_rect.center();
            let crystal = vec![
                Pos2::new(c.x, c.y - 10.5),
                Pos2::new(c.x + 8.5, c.y - 2.0),
                Pos2::new(c.x + 5.0, c.y + 10.0),
                Pos2::new(c.x - 5.5, c.y + 10.0),
                Pos2::new(c.x - 8.5, c.y - 1.0),
            ];
            ui.painter()
                .add(egui::Shape::convex_polygon(crystal, palette.accent_soft, Stroke::new(1.3, palette.accent)));
            ui.painter().line_segment(
                [Pos2::new(c.x, c.y - 10.5), Pos2::new(c.x - 1.0, c.y + 10.0)],
                Stroke::new(1.0, palette.accent.gamma_multiply(0.55)),
            );
            if logo_resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if logo_resp.on_hover_text("Obsidian-RS · 快速命令 (Cmd+P)").clicked() {
                self.open_quick_switcher();
            }

            ui.add_space(12.0);
            let sep_rect = Rect::from_min_size(
                Pos2::new(ui.min_rect().center().x - 10.0, ui.cursor().top()),
                Vec2::new(20.0, 1.0),
            );
            ui.painter().rect_filled(sep_rect, CornerRadius::ZERO, palette.border);
            ui.add_space(10.0);

            ui.spacing_mut().item_spacing.y = 6.0;

            if icon_button(
                ui,
                Icon::Sidebar,
                32.0,
                16.0,
                self.config.sidebar_open && !self.left_panel_search,
                palette.text_muted,
                palette.accent,
                palette.bg_tab_hover,
                palette.accent_soft,
                "文件树侧栏 (Cmd+\\)",
            )
            .clicked()
            {
                if self.config.sidebar_open && self.left_panel_search {
                    self.left_panel_search = false;
                } else {
                    self.config.sidebar_open = !self.config.sidebar_open;
                    self.left_panel_search = false;
                }
                self.save_config();
            }

            if icon_button(
                ui,
                Icon::Search,
                32.0,
                15.5,
                self.config.sidebar_open && self.left_panel_search,
                palette.text_muted,
                palette.accent,
                palette.bg_tab_hover,
                palette.accent_soft,
                "全文搜索 (Cmd+Shift+F)",
            )
            .clicked()
            {
                if self.config.sidebar_open && self.left_panel_search {
                    self.config.sidebar_open = false;
                } else {
                    self.config.sidebar_open = true;
                    self.left_panel_search = true;
                    self.fulltext_dirty = true;
                    self.fulltext_just_opened = true;
                }
                self.save_config();
            }

            if icon_button(
                ui,
                Icon::Command,
                32.0,
                15.0,
                self.show_quick_switcher,
                palette.text_muted,
                palette.accent,
                palette.bg_tab_hover,
                palette.accent_soft,
                "快速切换与命令面板 (Cmd+P)",
            )
            .clicked()
            {
                self.open_quick_switcher();
            }

            if icon_button(
                ui,
                Icon::Backlink,
                32.0,
                15.0,
                self.config.outline_open && self.right_panel_backlinks,
                palette.text_muted,
                palette.accent,
                palette.bg_tab_hover,
                palette.accent_soft,
                "反向链接 (Backlinks)",
            )
            .clicked()
            {
                if self.config.outline_open && self.right_panel_backlinks {
                    self.config.outline_open = false;
                } else {
                    self.config.outline_open = true;
                    self.right_panel_backlinks = true;
                    if self.watcher.is_none() {
                        self.vault_index.mark_dirty();
                    }
                }
                self.save_config();
            }

            if icon_button(
                ui,
                Icon::NewNote,
                32.0,
                16.0,
                false,
                palette.text_muted,
                palette.accent,
                palette.bg_tab_hover,
                palette.accent_soft,
                "新建笔记 (Cmd+N)",
            )
            .clicked()
            {
                self.create_new_note_auto();
            }

            if icon_button(
                ui,
                Icon::Vault,
                32.0,
                15.5,
                false,
                palette.text_muted,
                palette.accent,
                palette.bg_tab_hover,
                palette.accent_soft,
                "打开仓库文件夹 (Cmd+O)",
            )
            .clicked()
            {
                self.pick_vault_dialog();
            }

            // Bottom utility icons
            ui.with_layout(Layout::bottom_up(Align::Center), |ui| {
                ui.add_space(10.0);
                ui.spacing_mut().item_spacing.y = 6.0;

                let theme_icon = if palette.dark { Icon::Sun } else { Icon::Moon };
                if icon_button(
                    ui,
                    theme_icon,
                    32.0,
                    15.5,
                    false,
                    palette.text_muted,
                    palette.accent,
                    palette.bg_tab_hover,
                    palette.accent_soft,
                    "切换深色 / 浅色模式 (Cmd+Shift+L)",
                )
                .clicked()
                {
                    self.toggle_theme_polarity();
                }

                if icon_button(
                    ui,
                    Icon::FocusZen,
                    32.0,
                    15.0,
                    self.config.zen_mode,
                    palette.text_muted,
                    palette.accent,
                    palette.bg_tab_hover,
                    palette.accent_soft,
                    "专注写作模式 (Cmd+Shift+F)",
                )
                .clicked()
                {
                    self.config.zen_mode = !self.config.zen_mode;
                    self.save_config();
                }

                if icon_button(
                    ui,
                    Icon::Sigma,
                    32.0,
                    15.0,
                    self.show_macros_modal,
                    palette.text_muted,
                    palette.accent,
                    palette.bg_tab_hover,
                    palette.accent_soft,
                    "LaTeX 自定义宏 (.obsidian-rs/macros.tex)",
                )
                .clicked()
                {
                    self.macros_draft = self.vault_macros_raw.clone();
                    self.show_macros_modal = true;
                }

                if icon_button(
                    ui,
                    Icon::Outline,
                    32.0,
                    15.5,
                    self.config.outline_open,
                    palette.text_muted,
                    palette.accent,
                    palette.bg_tab_hover,
                    palette.accent_soft,
                    "文档大纲与统计 (Cmd+Shift+O)",
                )
                .clicked()
                {
                    self.config.outline_open = !self.config.outline_open;
                    self.save_config();
                }
            });
        });
    }

    fn render_tab_bar(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette.clone();
        let tab_h = 40.0;
        let frame = egui::Frame::new()
            .fill(palette.bg_tabbar)
            .inner_margin(Margin::symmetric(10, 0));

        let mut open_from_drop: Vec<PathBuf> = Vec::new();
        let mut rejected_dir_drop = false;

        frame.show(ui, |ui| {
            ui.set_height(tab_h);
            let row_rect = ui.max_rect();
            let mut tabs_content_right = row_rect.left();
            let mut scroll_inner_right = row_rect.left();
            let mut right_controls_left = row_rect.right();

            ui.horizontal_centered(|ui| {
                if self.config.zen_mode {
                    let exit_btn = egui::Button::new(
                        RichText::new("退出专注")
                            .size(11.5)
                            .color(palette.accent),
                    )
                    .fill(palette.accent_soft)
                    .stroke(Stroke::new(1.0, palette.accent.gamma_multiply(0.4)))
                    .corner_radius(CornerRadius::same(6));
                    if ui
                        .add(exit_btn)
                        .on_hover_text("退出专注模式 (Cmd+Shift+F)")
                        .clicked()
                    {
                        self.config.zen_mode = false;
                        self.save_config();
                    }
                    ui.add_space(6.0);
                }

                // Scrollable tabs strip
                let mut switch_to = None;
                let mut close_idx = None;
                let right_controls_w = 224.0;
                let tabs_avail = (ui.available_width() - right_controls_w).max(120.0);

                let scroll_out = egui::ScrollArea::horizontal()
                    .id_salt("tabs_scroll")
                    .max_width(tabs_avail)
                    .show(ui, |ui| {
                        ui.horizontal_centered(|ui| {
                            ui.spacing_mut().item_spacing.x = 4.0;
                            for (i, tab) in self.tabs.iter().enumerate() {
                                let is_active = i == self.active_tab_idx;
                                let is_dirty = tab.is_dirty();
                                let is_pdf = tab.is_pdf();

                                let text_galley = ui.painter().layout_no_wrap(
                                    tab.title.clone(),
                                    FontId::proportional(12.5),
                                    palette.text_primary,
                                );
                                let tab_w = (text_galley.size().x + 52.0).clamp(96.0, 224.0);
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(tab_w, 30.0),
                                    Sense::click(),
                                );

                                let bg = if is_active {
                                    palette.bg_tab_active
                                } else if resp.hovered() {
                                    palette.bg_tab_hover
                                } else {
                                    Color32::TRANSPARENT
                                };
                                ui.painter()
                                    .rect_filled(rect, CornerRadius::same(8), bg);

                                if is_active {
                                    ui.painter().rect_stroke(
                                        rect,
                                        CornerRadius::same(7),
                                        Stroke::new(1.0, palette.border),
                                        StrokeKind::Inside,
                                    );
                                }

                                // Tiny file icon
                                let ficon = Rect::from_center_size(
                                    Pos2::new(rect.left() + 14.0, rect.center().y),
                                    Vec2::splat(11.5),
                                );
                                paint_icon(
                                    ui.painter(),
                                    ficon,
                                    if is_pdf { Icon::Pdf } else { Icon::File },
                                    if is_active {
                                        palette.text_secondary
                                    } else {
                                        palette.text_muted
                                    },
                                );

                                // Title text clipped nicely before close button
                                let title_clip = Rect::from_min_max(
                                    Pos2::new(rect.left() + 24.0, rect.top()),
                                    Pos2::new(rect.right() - 24.0, rect.bottom()),
                                );
                                ui.painter().with_clip_rect(title_clip).text(
                                    Pos2::new(rect.left() + 24.0, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    &tab.title,
                                    FontId::proportional(12.5),
                                    if is_active {
                                        palette.heading
                                    } else {
                                        palette.text_secondary
                                    },
                                );

                                // Close / dirty indicator on right
                                let close_rect = Rect::from_center_size(
                                    Pos2::new(rect.right() - 13.0, rect.center().y),
                                    Vec2::splat(16.0),
                                );
                                let close_hover = ui
                                    .input(|inp| inp.pointer.hover_pos())
                                    .is_some_and(|p| close_rect.contains(p));
                                let tab_hover = resp.hovered() || close_hover;

                                if is_dirty && !tab_hover {
                                    ui.painter().circle_filled(
                                        close_rect.center(),
                                        3.2,
                                        palette.warning,
                                    );
                                } else if tab_hover || is_active {
                                    if close_hover {
                                        ui.painter().rect_filled(
                                            close_rect,
                                            CornerRadius::same(4),
                                            palette.border_strong,
                                        );
                                    }
                                    paint_icon(
                                        ui.painter(),
                                        Rect::from_center_size(close_rect.center(), Vec2::splat(10.0)),
                                        Icon::Close,
                                        if close_hover {
                                            palette.heading
                                        } else {
                                            palette.text_muted
                                        },
                                    );
                                }

                                if resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if resp.middle_clicked() {
                                    close_idx = Some(i);
                                } else if resp.clicked() {
                                    if close_hover {
                                        close_idx = Some(i);
                                    } else {
                                        switch_to = Some(i);
                                    }
                                }
                            }

                            let plus_resp = icon_button(
                                ui,
                                Icon::Plus,
                                26.0,
                                13.0,
                                false,
                                palette.text_muted,
                                palette.accent,
                                palette.bg_tab_hover,
                                palette.accent_soft,
                                "新建笔记 (Cmd+N)",
                            );
                            tabs_content_right = plus_resp.rect.right();
                            if plus_resp.clicked() {
                                self.create_new_note_auto();
                            }
                        });
                    });
                scroll_inner_right = scroll_out.inner_rect.right();

                if let Some(i) = switch_to {
                    self.active_tab_idx = i;
                    self.focus_active_editor();
                    self.save_config();
                }
                if let Some(i) = close_idx {
                    self.close_tab(i, false);
                }

                // Right toolbar controls
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 6.0;

                    if icon_button(
                        ui,
                        Icon::Outline,
                        28.0,
                        14.5,
                        self.config.outline_open && !self.config.zen_mode,
                        palette.text_muted,
                        palette.accent,
                        palette.bg_tab_hover,
                        palette.accent_soft,
                        "切换大纲面板 (Cmd+Shift+O)",
                    )
                    .clicked()
                    {
                        if self.config.zen_mode {
                            self.config.zen_mode = false;
                            self.config.outline_open = true;
                        } else {
                            self.config.outline_open = !self.config.outline_open;
                        }
                        self.save_config();
                    }

                    if icon_button(
                        ui,
                        Icon::Typography,
                        28.0,
                        15.0,
                        self.show_appearance_popover,
                        palette.text_secondary,
                        palette.accent,
                        palette.bg_tab_hover,
                        palette.accent_soft,
                        "外观、主题与排版设置",
                    )
                    .clicked()
                    {
                        self.show_appearance_popover = !self.show_appearance_popover;
                    }

                    // Segmented Live / Source pill toggle
                    let seg_w = 114.0;
                    let seg_h = 26.0;
                    let (seg_rect, seg_resp) =
                        ui.allocate_exact_size(Vec2::new(seg_w, seg_h), Sense::click());
                    ui.painter()
                        .rect_filled(seg_rect, CornerRadius::same(7), palette.bg_input);
                    ui.painter().rect_stroke(
                        seg_rect,
                        CornerRadius::same(7),
                        Stroke::new(1.0, palette.border),
                        StrokeKind::Inside,
                    );

                    let half_w = (seg_w - 4.0) * 0.5;
                    let left_pill = Rect::from_min_size(
                        Pos2::new(seg_rect.left() + 2.0, seg_rect.top() + 2.0),
                        Vec2::new(half_w, seg_h - 4.0),
                    );
                    let right_pill = Rect::from_min_size(
                        Pos2::new(seg_rect.left() + 2.0 + half_w, seg_rect.top() + 2.0),
                        Vec2::new(half_w, seg_h - 4.0),
                    );
                    let active_pill = if self.config.live_preview {
                        left_pill
                    } else {
                        right_pill
                    };
                    ui.painter().rect_filled(
                        active_pill,
                        CornerRadius::same(5),
                        palette.accent_soft,
                    );
                    ui.painter().rect_stroke(
                        active_pill,
                        CornerRadius::same(5),
                        Stroke::new(1.0, palette.border_strong),
                        StrokeKind::Inside,
                    );

                    let draw_seg = |pill: Rect, icon: Icon, label: &str, active: bool| {
                        let fg = if active {
                            palette.heading
                        } else {
                            palette.text_muted
                        };
                        let ir = Rect::from_center_size(
                            Pos2::new(pill.left() + 13.0, pill.center().y),
                            Vec2::splat(11.0),
                        );
                        paint_icon(ui.painter(), ir, icon, fg);
                        ui.painter().text(
                            Pos2::new(pill.left() + 23.0, pill.center().y),
                            Align2::LEFT_CENTER,
                            label,
                            FontId::proportional(11.0),
                            fg,
                        );
                    };
                    draw_seg(left_pill, Icon::LiveEye, "预览", self.config.live_preview);
                    draw_seg(
                        right_pill,
                        Icon::CodeSource,
                        "源码",
                        !self.config.live_preview,
                    );

                    if seg_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    right_controls_left = seg_resp.rect.left() - 8.0;
                    if seg_resp
                        .on_hover_text("切换 Live Preview / 纯源码模式 (Cmd+E)")
                        .clicked()
                    {
                        let clicked_live = ui
                            .input(|i| i.pointer.interact_pos())
                            .map(|p| p.x < seg_rect.center().x)
                            .unwrap_or(!self.config.live_preview);
                        if clicked_live != self.config.live_preview {
                            for tab in &mut self.tabs {
                                tab.reset_layout_cache();
                            }
                            self.update_global_setting(|cfg| cfg.live_preview = clicked_live);
                        } else {
                            // Clicking active half still toggles for convenience
                            let next = !self.config.live_preview;
                            for tab in &mut self.tabs {
                                tab.reset_layout_cache();
                            }
                            self.update_global_setting(|cfg| cfg.live_preview = next);
                        }
                        self.focus_active_editor();
                    }
                });
            });

            // Empty tab bar area acts as a drop zone to directly open dragged files
            let empty_left = (tabs_content_right + 8.0).min(scroll_inner_right);
            let empty_right = right_controls_left.max(empty_left);
            let empty_rect = Rect::from_min_max(
                Pos2::new(empty_left, row_rect.top() + 5.0),
                Pos2::new(empty_right, row_rect.bottom() - 5.0),
            );
            if empty_rect.width() >= 20.0 {
                let internal_drag = egui::DragAndDrop::payload::<DraggedTreeItem>(ui.ctx())
                    .filter(|it| it.source_viewport == self.viewport_id);
                let internal_openable = internal_drag.as_ref().is_some_and(|it| !it.is_dir);
                let ext_hovering = ui.input(|i| !i.raw.hovered_files.is_empty());
                let ext_dropped: Vec<PathBuf> = ui.input(|i| {
                    i.raw
                        .dropped_files
                        .iter()
                        .map(|f| f.path().to_path_buf())
                        .collect()
                });
                let ptr_pos = ui.input(|i| i.pointer.hover_pos().or_else(|| i.pointer.latest_pos()));
                let ptr_in_empty = ptr_pos.is_some_and(|p| empty_rect.contains(p));
                let pointer_released = ui.input(|i| i.pointer.any_released());

                if internal_openable || ext_hovering {
                    let (fill, stroke, text_col, hint) = if ptr_in_empty {
                        (
                            palette.accent_soft,
                            Stroke::new(1.5, palette.accent),
                            palette.heading,
                            "松开以打开",
                        )
                    } else {
                        (
                            palette.accent_soft.gamma_multiply(0.32),
                            Stroke::new(1.0, palette.accent.gamma_multiply(0.45)),
                            palette.text_muted,
                            "拖至此处打开",
                        )
                    };
                    ui.painter()
                        .rect_filled(empty_rect, CornerRadius::same(7), fill);
                    ui.painter().rect_stroke(
                        empty_rect,
                        CornerRadius::same(7),
                        stroke,
                        StrokeKind::Inside,
                    );
                    if empty_rect.width() >= 92.0 {
                        ui.painter().text(
                            empty_rect.center(),
                            Align2::CENTER_CENTER,
                            hint,
                            FontId::proportional(11.5),
                            text_col,
                        );
                    }
                }

                if ptr_in_empty && internal_openable && pointer_released {
                    if let Some(item) = egui::DragAndDrop::take_payload::<DraggedTreeItem>(ui.ctx())
                    {
                        if !item.is_dir {
                            open_from_drop.push(item.path.clone());
                        }
                    }
                }
                if ptr_in_empty && !ext_dropped.is_empty() {
                    for p in ext_dropped {
                        if p.is_file() {
                            open_from_drop.push(p);
                        } else if p.is_dir() {
                            rejected_dir_drop = true;
                        }
                    }
                }
            }
        });

        for path in open_from_drop {
            self.open_file(path);
        }
        if rejected_dir_drop {
            self.set_toast("文件夹无法作为标签页打开");
        }

        let rect = ui.min_rect();
        ui.painter().line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            Stroke::new(1.0, palette.border),
        );
    }

    fn render_document_header(
        &mut self,
        ui: &mut egui::Ui,
    ) -> (Option<FormatKind>, bool) {
        let mut fmt_action = None;
        let mut save_clicked = false;
        let palette = self.palette.clone();
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            return (None, false);
        };

        let rel_path = self
            .vault_root
            .as_ref()
            .and_then(|r| tab.path.strip_prefix(r).ok())
            .unwrap_or(&tab.path);
        let parts: Vec<String> = rel_path
            .iter()
            .filter_map(|p| p.to_str())
            .map(|s| s.strip_suffix(".md").unwrap_or(s).to_string())
            .collect();
        let is_dirty = tab.is_dirty();

        let header_w = ui.available_width().max(120.0);
        let frame = egui::Frame::new()
            .fill(palette.bg_editor)
            .inner_margin(Margin::symmetric(20, 6));

        let resp = frame.show(ui, |ui| {
            ui.set_width((header_w - 40.0).max(80.0));
            ui.set_height(24.0);
            ui.set_clip_rect(ui.max_rect());
            let inner_w = ui.available_width();
            let fmt_buttons_w = 196.0;
            let show_fmt = inner_w > 340.0;
            let left_w = if show_fmt {
                (inner_w - fmt_buttons_w - 8.0).max(80.0)
            } else {
                inner_w
            };

            ui.horizontal_centered(|ui| {
                ui.allocate_ui_with_layout(
                    Vec2::new(left_w, 24.0),
                    Layout::left_to_right(Align::Center),
                    |ui| {
                        ui.set_clip_rect(ui.max_rect());
                        // Breadcrumb trail
                        for (idx, part) in parts.iter().enumerate() {
                            let is_last = idx + 1 == parts.len();
                            if idx > 0 {
                                ui.label(
                                    RichText::new("›")
                                        .size(12.0)
                                        .color(palette.text_muted),
                                );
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

                        ui.add_space(6.0);

                        // Save status chip
                        if is_dirty {
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::new(66.0, 20.0), Sense::click());
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(10),
                                palette.warning.gamma_multiply(if resp.hovered() { 0.24 } else { 0.14 }),
                            );
                            ui.painter().circle_filled(
                                Pos2::new(rect.left() + 10.0, rect.center().y),
                                2.8,
                                palette.warning,
                            );
                            ui.painter().text(
                                Pos2::new(rect.left() + 18.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                "未保存",
                                FontId::proportional(10.5),
                                palette.warning,
                            );
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.on_hover_text("点击立即保存 (Cmd+S)").clicked() {
                                save_clicked = true;
                            }
                        } else {
                            let (dot_r, _) =
                                ui.allocate_exact_size(Vec2::new(8.0, 14.0), Sense::hover());
                            ui.painter().circle_filled(
                                dot_r.center(),
                                2.5,
                                palette.success.gamma_multiply(0.75),
                            );
                            ui.label(
                                RichText::new("已保存")
                                    .size(10.5)
                                    .color(palette.text_muted),
                            );
                        }
                    },
                );

                // Right-aligned subtle quick-format strip (hidden gracefully on very narrow panes)
                if show_fmt {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 3.0;
                        let (exp_r, exp_resp) =
                            ui.allocate_exact_size(Vec2::new(56.0, 22.0), Sense::click());
                        ui.painter().rect_filled(
                            exp_r,
                            CornerRadius::same(5),
                            if exp_resp.hovered() {
                                palette.accent_soft
                            } else {
                                palette.bg_input
                            },
                        );
                        ui.painter().rect_stroke(
                            exp_r,
                            CornerRadius::same(5),
                            Stroke::new(
                                1.0,
                                if exp_resp.hovered() {
                                    palette.accent
                                } else {
                                    palette.border
                                },
                            ),
                            StrokeKind::Inside,
                        );
                        paint_icon(
                            ui.painter(),
                            Rect::from_center_size(
                                Pos2::new(exp_r.left() + 11.0, exp_r.center().y),
                                Vec2::splat(11.0),
                            ),
                            Icon::ExportPdf,
                            if exp_resp.hovered() {
                                palette.accent
                            } else {
                                palette.text_secondary
                            },
                        );
                        ui.painter().text(
                            Pos2::new(exp_r.left() + 21.0, exp_r.center().y),
                            Align2::LEFT_CENTER,
                            "PDF",
                            FontId::proportional(10.5),
                            if exp_resp.hovered() {
                                palette.accent
                            } else {
                                palette.text_secondary
                            },
                        );
                        if exp_resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        if exp_resp.on_hover_text("导出为 PDF (Cmd+Shift+E)").clicked() {
                            self.show_export_pdf_modal = true;
                        }

                        ui.add_space(4.0);
                        let buttons: [(&str, &str, FormatKind); 8] = [
                            ("$$", "插入块级公式", FormatKind::BlockMath),
                            ("$", "插入行内公式 (Cmd+M)", FormatKind::InlineMath),
                            ("•", "无序列表", FormatKind::BulletList),
                            ("“", "引用块", FormatKind::Quote),
                            ("H", "切换二级标题", FormatKind::Heading),
                            ("<>", "行内代码 (Cmd+K)", FormatKind::InlineCode),
                            ("I", "斜体 (Cmd+I)", FormatKind::Italic),
                            ("B", "加粗 (Cmd+B)", FormatKind::Bold),
                        ];
                        for (label, tip, kind) in buttons {
                            let w = if label.len() > 1 { 26.0 } else { 22.0 };
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::new(w, 22.0), Sense::click());
                            if resp.hovered() {
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(5),
                                    palette.bg_tab_hover,
                                );
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            let font = if matches!(
                                kind,
                                FormatKind::InlineCode
                                    | FormatKind::InlineMath
                                    | FormatKind::BlockMath
                            ) {
                                FontId::monospace(11.0)
                            } else {
                                FontId::proportional(11.5)
                            };
                            ui.painter().text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                label,
                                font,
                                if resp.hovered() {
                                    palette.accent
                                } else {
                                    palette.text_muted
                                },
                            );
                            if resp.on_hover_text(tip).clicked() {
                                fmt_action = Some(kind);
                            }
                        }
                    });
                }
            });
        });

        let rect = resp.response.rect;
        ui.painter().line_segment(
            [rect.left_bottom(), rect.right_bottom()],
            Stroke::new(1.0, palette.border_subtle),
        );

        (fmt_action, save_clicked)
    }

    fn render_outline_panel(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette.clone();
        let Some(tab) = self.tabs.get(self.active_tab_idx) else {
            ui.vertical_centered(|ui| {
                ui.add_space(32.0);
                ui.label(
                    RichText::new("打开笔记后显示大纲")
                        .size(12.0)
                        .color(palette.text_muted),
                );
            });
            return;
        };

        // PDF reading navigation & native TOC bookmarks panel when a PDF tab is active
        if let TabContent::Pdf { viewer } = &tab.content {
            let total_pages = viewer.page_count();
            let cur_page = viewer.current_page;
            let cur_frac = viewer.current_page_frac;
            let zoom_pct = viewer.effective_zoom_pct();
            let fit_mode = viewer.fit_width;
            let title = tab.title.clone();
            let outlines = viewer.outlines.clone();
            let has_outlines = !outlines.is_empty();
            let show_toc = has_outlines && !self.pdf_outline_show_pages;

            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(if show_toc { "PDF 目录" } else { "PDF 页码" })
                        .size(11.5)
                        .strong()
                        .color(palette.text_secondary),
                );
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    if has_outlines {
                        let toggle_label = if show_toc { "页码" } else { "目录" };
                        let btn = egui::Button::new(
                            RichText::new(toggle_label)
                                .size(10.0)
                                .color(palette.text_secondary),
                        )
                        .fill(palette.bg_input)
                        .stroke(Stroke::new(1.0, palette.border))
                        .corner_radius(CornerRadius::same(5))
                        .min_size(Vec2::new(34.0, 18.0));
                        if ui
                            .add(btn)
                            .on_hover_text("切换 PDF 目录书签 / 页码列表")
                            .clicked()
                        {
                            self.pdf_outline_show_pages = !self.pdf_outline_show_pages;
                        }
                    } else {
                        ui.label(
                            RichText::new(format!("{total_pages} 页"))
                                .size(10.5)
                                .color(palette.text_muted),
                        );
                    }
                });
            });
            ui.add_space(8.0);

            let mut jump_dest: Option<crate::pdf_viewer::PdfDest> = None;
            let stats_reserved_h = 132.0;
            let scroll_h = (ui.available_height() - stats_reserved_h).max(40.0);

            if show_toc {
                // Find the active bookmark matching current (page, page_frac)
                let cur_pos = cur_page as f32 + cur_frac + 0.05;
                let active_bm_idx = outlines.iter().rposition(|item| {
                    item.dest
                        .is_some_and(|d| (d.page_idx as f32 + d.y_frac) <= cur_pos)
                });

                egui::ScrollArea::vertical()
                    .id_salt("pdf_toc_scroll")
                    .max_height(scroll_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        for (idx, item) in outlines.iter().enumerate() {
                            let is_active = active_bm_idx == Some(idx);
                            let indent = (item.level.min(5) as f32) * 11.0;
                            let w = ui.available_width();
                            let (rect, resp) =
                                ui.allocate_exact_size(Vec2::new(w, 25.0), Sense::click());

                            if is_active {
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(6),
                                    palette.accent_soft,
                                );
                            } else if resp.hovered() && item.dest.is_some() {
                                ui.painter().rect_filled(
                                    rect,
                                    CornerRadius::same(6),
                                    palette.bg_tab_hover,
                                );
                            }

                            let page_label = item
                                .dest
                                .map(|d| format!("{}", d.page_idx + 1))
                                .unwrap_or_default();
                            let page_w = if page_label.is_empty() { 4.0 } else { 28.0 };
                            let tx = rect.left() + 8.0 + indent;
                            let clip = Rect::from_min_max(
                                Pos2::new(tx, rect.top()),
                                Pos2::new((rect.right() - page_w).max(tx + 12.0), rect.bottom()),
                            );
                            ui.painter().with_clip_rect(clip).text(
                                Pos2::new(tx, rect.center().y),
                                Align2::LEFT_CENTER,
                                &item.title,
                                FontId::proportional(if item.level == 0 { 12.0 } else { 11.5 }),
                                if is_active {
                                    palette.heading
                                } else if item.level == 0 {
                                    palette.text_primary
                                } else {
                                    palette.text_secondary
                                },
                            );
                            if !page_label.is_empty() {
                                ui.painter().text(
                                    Pos2::new(rect.right() - 6.0, rect.center().y),
                                    Align2::RIGHT_CENTER,
                                    page_label,
                                    FontId::monospace(10.0),
                                    palette.text_muted,
                                );
                            }
                            if resp.hovered() && item.dest.is_some() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.clicked() {
                                if let Some(d) = item.dest {
                                    jump_dest = Some(d);
                                }
                            }
                        }
                    });
            } else {
                egui::ScrollArea::vertical()
                    .id_salt("pdf_pages_scroll")
                    .max_height(scroll_h)
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 2.0;
                        if total_pages == 0 {
                            ui.add_space(16.0);
                            ui.label(
                                RichText::new("无可用页面")
                                    .size(12.0)
                                    .color(palette.text_muted),
                            );
                        } else {
                            for p in 0..total_pages {
                                let is_cur = p == cur_page;
                                let w = ui.available_width();
                                let (rect, resp) =
                                    ui.allocate_exact_size(Vec2::new(w, 25.0), Sense::click());
                                if is_cur {
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(6),
                                        palette.accent_soft,
                                    );
                                } else if resp.hovered() {
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(6),
                                        palette.bg_tab_hover,
                                    );
                                }
                                ui.painter().text(
                                    Pos2::new(rect.left() + 10.0, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    format!("第 {} 页", p + 1),
                                    FontId::proportional(12.0),
                                    if is_cur {
                                        palette.heading
                                    } else {
                                        palette.text_secondary
                                    },
                                );
                                if resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if resp.clicked() {
                                    jump_dest = Some(crate::pdf_viewer::PdfDest {
                                        page_idx: p,
                                        y_frac: 0.0,
                                    });
                                }
                            }
                        }
                    });
            }

            if let Some(dest) = jump_dest {
                if let Some(TabContent::Pdf { viewer }) =
                    self.tabs.get_mut(self.active_tab_idx).map(|t| &mut t.content)
                {
                    viewer.jump_to_dest(dest, true);
                }
            }

            ui.add_space(8.0);
            ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
                let stats_frame = egui::Frame::new()
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0, palette.border))
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::symmetric(11, 9));
                stats_frame.show(ui, |ui| {
                    ui.with_layout(Layout::top_down(Align::Min), |ui| {
                        ui.set_width(ui.available_width());
                        ui.label(
                            RichText::new("阅读信息")
                                .size(10.5)
                                .strong()
                                .color(palette.text_muted),
                        );
                        ui.add_space(6.0);
                        egui::Grid::new("pdf_stats_grid")
                            .num_columns(2)
                            .spacing([12.0, 5.0])
                            .show(ui, |ui| {
                                let stat = |ui: &mut egui::Ui, k: &str, v: String| {
                                    ui.label(RichText::new(k).size(11.0).color(palette.text_muted));
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(v)
                                                .size(11.5)
                                                .strong()
                                                .color(palette.text_primary),
                                        )
                                        .truncate(),
                                    );
                                };
                                stat(ui, "文档", title);
                                ui.end_row();
                                stat(
                                    ui,
                                    "进度",
                                    format!("{} / {} 页", (cur_page + 1).min(total_pages), total_pages),
                                );
                                ui.end_row();
                                stat(
                                    ui,
                                    "缩放",
                                    if fit_mode {
                                        format!("{zoom_pct}% (适宽)")
                                    } else {
                                        format!("{zoom_pct}%")
                                    },
                                );
                                ui.end_row();
                                stat(ui, "记忆", "已开启".to_string());
                                ui.end_row();
                            });
                    });
                });
            });
            return;
        }

        let cursor_byte = match &tab.content {
            TabContent::Markdown { doc, .. } => doc.cursor_byte,
            _ => return,
        };

        self.ensure_doc_stats_cache(self.active_tab_idx);
        self.ensure_backlinks_cache();

        let (headings_len, active_heading_idx, total_chars, total_formulas, paragraphs, read_mins) =
            if let Some(cache) = self.outline_cache.as_ref() {
                let active_idx = cache
                    .headings
                    .iter()
                    .rposition(|h| h.byte_start <= cursor_byte);
                (
                    cache.headings.len(),
                    active_idx,
                    cache.total_chars,
                    cache.math_blocks + cache.inline_maths,
                    cache.paragraphs,
                    cache.read_mins,
                )
            } else {
                (0, None, 0, 0, 0, 1)
            };

        let backlink_count = self
            .backlinks_cache
            .as_ref()
            .map(|c| c.linked.len())
            .unwrap_or(0);

        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 4.0;
            let seg = |ui: &mut egui::Ui, label: &str, active: bool| -> bool {
                let tw = (label.chars().count() as f32 * 10.5 + 16.0).max(52.0);
                let (rect, resp) = ui.allocate_exact_size(Vec2::new(tw, 24.0), Sense::click());
                if active {
                    ui.painter().rect_filled(rect, CornerRadius::same(6), palette.accent_soft);
                } else if resp.hovered() {
                    ui.painter().rect_filled(rect, CornerRadius::same(6), palette.bg_tab_hover);
                }
                ui.painter().text(
                    rect.center(),
                    Align2::CENTER_CENTER,
                    label,
                    FontId::proportional(11.5),
                    if active { palette.accent } else { palette.text_secondary },
                );
                if resp.hovered() {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                }
                resp.clicked()
            };
            if seg(ui, "大纲", !self.right_panel_backlinks) {
                self.right_panel_backlinks = false;
            }
            let bl_label = if backlink_count > 0 {
                format!("反链 {backlink_count}")
            } else {
                "反链".to_string()
            };
            if seg(ui, &bl_label, self.right_panel_backlinks) {
                self.right_panel_backlinks = true;
                if self.watcher.is_none() {
                    self.vault_index.mark_dirty();
                }
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if !self.right_panel_backlinks {
                    ui.label(
                        RichText::new(format!("{headings_len}"))
                            .size(10.5)
                            .color(palette.text_muted),
                    );
                }
            });
        });
        ui.add_space(8.0);

        if self.right_panel_backlinks {
            self.ensure_backlinks_cache();
            let scroll_h = (ui.available_height() - 16.0).max(60.0);
            let mut open_hit: Option<(PathBuf, usize, Option<String>)> = None;
            let (linked_backlinks, unlinked_mentions) = match self.backlinks_cache.as_ref() {
                Some(c) => (c.linked.as_slice(), c.unlinked.as_slice()),
                None => (&[][..], &[][..]),
            };
            egui::ScrollArea::vertical()
                .id_salt("backlinks_scroll")
                .max_height(scroll_h)
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    ui.spacing_mut().item_spacing.y = 6.0;
                    if linked_backlinks.is_empty() {
                        ui.add_space(16.0);
                        ui.label(
                            RichText::new("暂无其他笔记引用当前文档\n使用 [[标题]] 建立双向链接")
                                .size(11.5)
                                .color(palette.text_muted),
                        );
                    } else {
                        for bl in linked_backlinks {
                            let fr = egui::Frame::new()
                                .fill(palette.bg_elevated)
                                .stroke(Stroke::new(1.0, palette.border))
                                .corner_radius(CornerRadius::same(7))
                                .inner_margin(Margin::symmetric(9, 7));
                            let inner = fr.show(ui, |ui| {
                                ui.set_width(ui.available_width());
                                ui.horizontal(|ui| {
                                    ui.label(
                                        RichText::new(&bl.source_title)
                                            .size(12.0)
                                            .strong()
                                            .color(palette.link),
                                    );
                                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                        ui.label(
                                            RichText::new(format!("L{}", bl.line_num))
                                                .size(10.0)
                                                .color(palette.text_muted),
                                        );
                                        if bl.is_embed {
                                            ui.label(
                                                RichText::new("嵌入")
                                                    .size(9.5)
                                                    .color(palette.warning),
                                            );
                                        }
                                    });
                                });
                                if let Some(ref frag) = bl.fragment {
                                    ui.label(
                                        RichText::new(format!("#{frag}"))
                                            .size(10.0)
                                            .color(palette.accent),
                                    );
                                }
                                ui.label(
                                    RichText::new(&bl.snippet)
                                        .size(11.0)
                                        .color(palette.text_secondary),
                                );
                            });
                            let resp = inner.response.interact(Sense::click());
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.clicked() {
                                open_hit = Some((bl.source_path.clone(), bl.byte_start, bl.fragment.clone()));
                            }
                        }
                    }

                    if !unlinked_mentions.is_empty() {
                        ui.add_space(10.0);
                        let toggle_lbl = if self.show_unlinked_mentions {
                            format!("▾ 未链接提及 ({})", unlinked_mentions.len())
                        } else {
                            format!("▸ 未链接提及 ({})", unlinked_mentions.len())
                        };
                        if ui
                            .add(
                                egui::Button::new(
                                    RichText::new(toggle_lbl)
                                        .size(11.0)
                                        .color(palette.text_muted),
                                )
                                .fill(Color32::TRANSPARENT)
                                .stroke(Stroke::NONE),
                            )
                            .clicked()
                        {
                            self.show_unlinked_mentions = !self.show_unlinked_mentions;
                        }
                        if self.show_unlinked_mentions {
                            for m in unlinked_mentions {
                                let fr = egui::Frame::new()
                                    .fill(palette.bg_input)
                                    .stroke(Stroke::new(1.0, palette.border_subtle))
                                    .corner_radius(CornerRadius::same(6))
                                    .inner_margin(Margin::symmetric(8, 6));
                                let inner = fr.show(ui, |ui| {
                                    ui.set_width(ui.available_width());
                                    ui.horizontal(|ui| {
                                        ui.label(
                                            RichText::new(&m.source_title)
                                                .size(11.5)
                                                .color(palette.text_secondary),
                                        );
                                        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                            ui.label(
                                                RichText::new(format!("L{}", m.line_num))
                                                    .size(9.5)
                                                    .color(palette.text_muted),
                                            );
                                        });
                                    });
                                    ui.label(
                                        RichText::new(&m.snippet)
                                            .size(10.5)
                                            .color(palette.text_muted),
                                    );
                                });
                                let resp = inner.response.interact(Sense::click());
                                if resp.hovered() {
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                if resp.clicked() {
                                    open_hit = Some((m.source_path.clone(), m.byte_start, None));
                                }
                            }
                        }
                    }
                });

            if let Some((path, byte_pos, _frag)) = open_hit {
                self.open_file_impl(path, false);
                if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                    if let TabContent::Markdown { doc, editor, .. } = &mut tab.content {
                        editor.jump_to_byte(doc, byte_pos);
                    }
                }
            }
            return;
        }

        let mut jump_target: Option<usize> = None;
        let stats_reserved_h = 132.0;
        let scroll_h = (ui.available_height() - stats_reserved_h).max(40.0);

        let headings: &[OutlineHeading] = self
            .outline_cache
            .as_ref()
            .map(|c| c.headings.as_slice())
            .unwrap_or(&[]);

        egui::ScrollArea::vertical()
            .id_salt("outline_scroll")
            .max_height(scroll_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if headings.is_empty() {
                    ui.add_space(16.0);
                    ui.label(
                        RichText::new("当前笔记暂无标题\n使用 # 添加章节")
                            .size(12.0)
                            .color(palette.text_muted),
                    );
                } else {
                    for (idx, h) in headings.iter().enumerate() {
                        let is_active = active_heading_idx == Some(idx);
                        let indent = (h.level.saturating_sub(1) as f32) * 11.0;
                        let w = ui.available_width();
                        let (rect, resp) =
                            ui.allocate_exact_size(Vec2::new(w, 25.0), Sense::click());

                        if is_active {
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(6),
                                palette.accent_soft,
                            );
                        } else if resp.hovered() {
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(6),
                                palette.bg_tab_hover,
                            );
                        }

                        let tx = rect.left() + 10.0 + indent;
                        let clip = Rect::from_min_max(
                            Pos2::new(tx, rect.top()),
                            Pos2::new(rect.right() - 6.0, rect.bottom()),
                        );
                        ui.painter().with_clip_rect(clip).text(
                            Pos2::new(tx, rect.center().y),
                            Align2::LEFT_CENTER,
                            &h.title,
                            FontId::proportional(if h.level == 1 { 12.5 } else { 12.0 }),
                            if is_active {
                                palette.heading
                            } else if h.level == 1 {
                                palette.text_primary
                            } else {
                                palette.text_secondary
                            },
                        );

                        if resp.hovered() {
                            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                        }
                        resp.context_menu(|ui| {
                            if ui.button(format!("复制锚点 [[#{}]]", h.title)).clicked() {
                                ui.ctx().copy_text(format!("[[#{}]]", h.title));
                                ui.close();
                            }
                        });
                        if resp.clicked() {
                            jump_target = Some(h.byte_start);
                        }
                    }
                }
            });

        if let Some(pos) = jump_target {
            if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                if let TabContent::Markdown { doc, editor, .. } = &mut tab.content {
                    editor.jump_to_byte(doc, pos);
                }
            }
        }

        // Bottom document statistics card (explicitly top-down inside to prevent overlap)
        ui.add_space(8.0);
        ui.with_layout(Layout::bottom_up(Align::Min), |ui| {
            let stats_frame = egui::Frame::new()
                .fill(palette.bg_elevated)
                .stroke(Stroke::new(1.0, palette.border))
                .corner_radius(CornerRadius::same(9))
                .inner_margin(Margin::symmetric(11, 9));

            stats_frame.show(ui, |ui| {
                ui.with_layout(Layout::top_down(Align::Min), |ui| {
                    ui.set_width(ui.available_width());
                    ui.label(
                        RichText::new("文档统计")
                            .size(10.5)
                            .strong()
                            .color(palette.text_muted),
                    );
                    ui.add_space(6.0);
                    egui::Grid::new("doc_stats_grid")
                        .num_columns(2)
                        .spacing([12.0, 5.0])
                        .show(ui, |ui| {
                            let stat = |ui: &mut egui::Ui, k: &str, v: String| {
                                ui.label(RichText::new(k).size(11.0).color(palette.text_muted));
                                ui.label(
                                    RichText::new(v)
                                        .size(11.5)
                                        .strong()
                                        .color(palette.text_primary),
                                );
                            };
                            stat(ui, "字符", format!("{total_chars}"));
                            ui.end_row();
                            stat(ui, "公式", format!("{total_formulas}"));
                            ui.end_row();
                            stat(ui, "段落", format!("{paragraphs}"));
                            ui.end_row();
                            stat(ui, "阅读", format!("约 {read_mins} 分钟"));
                            ui.end_row();
                        });
                });
            });
        });
    }

    fn ensure_doc_stats_cache(&mut self, tab_idx: usize) {
        let Some(tab) = self.tabs.get(tab_idx) else {
            self.outline_cache = None;
            return;
        };
        let TabContent::Markdown { doc, .. } = &tab.content else {
            return;
        };
        let hash = doc.content_hash;
        if self
            .outline_cache
            .as_ref()
            .is_some_and(|c| c.path == tab.path && c.content_hash == hash)
        {
            return;
        }
        let mut headings = Vec::new();
        let mut math_blocks = 0usize;
        let mut inline_maths = 0usize;
        let mut paragraphs = 0usize;
        for b in &doc.blocks {
            match &b.kind {
                BlockKind::Heading { level, marker_len } => {
                    let raw = doc.slice_string(b.byte_start, b.byte_end);
                    let title = raw
                        .get(*marker_len..)
                        .unwrap_or(&raw)
                        .trim()
                        .to_string();
                    if !title.is_empty() {
                        headings.push(OutlineHeading {
                            level: *level,
                            title,
                            byte_start: b.byte_start,
                        });
                    }
                }
                BlockKind::MathBlock { .. } => math_blocks += 1,
                BlockKind::Empty | BlockKind::Frontmatter { .. } => {}
                _ => paragraphs += 1,
            }
            for s in &b.inlines {
                if matches!(s.kind, InlineSpanKind::Math { .. }) {
                    inline_maths += 1;
                }
            }
        }
        let total_chars = doc.len_chars();
        let read_mins = ((total_chars as f32) / 360.0).ceil().max(1.0) as usize;
        self.outline_cache = Some(DocStatsCache {
            path: tab.path.clone(),
            content_hash: hash,
            headings,
            math_blocks,
            inline_maths,
            paragraphs,
            total_chars,
            read_mins,
        });
    }

    fn ensure_backlinks_cache(&mut self) {
        let Some(ap) = self.tabs.get(self.active_tab_idx).map(|t| t.path.clone()) else {
            self.backlinks_cache = None;
            return;
        };
        self.vault_index.ensure_fresh();
        let idx_ver = self.vault_index.version();
        let include_overlays = self.right_panel_backlinks;
        let mut overlay_sig: Vec<(PathBuf, u64)> = if include_overlays {
            self.tabs
                .iter()
                .filter_map(|t| match &t.content {
                    TabContent::Markdown { doc, .. } if doc.is_dirty() && t.path != ap => {
                        Some((t.path.clone(), doc.content_hash))
                    }
                    _ => None,
                })
                .collect()
        } else {
            Vec::new()
        };
        if overlay_sig.len() > 1 {
            overlay_sig.sort_by(|a, b| a.0.cmp(&b.0));
        }

        let cache_hit = self.backlinks_cache.as_ref().is_some_and(|c| {
            c.target_path == ap
                && c.vault_index_version == idx_ver
                && (!include_overlays || c.include_overlays)
                && if include_overlays {
                    c.overlay_sig == overlay_sig
                } else {
                    true
                }
        });
        if cache_hit {
            return;
        }

        let open_bufs: Vec<(PathBuf, String)> = if include_overlays && !overlay_sig.is_empty() {
            self.tabs
                .iter()
                .filter_map(|t| match &t.content {
                    TabContent::Markdown { doc, .. } if doc.is_dirty() && t.path != ap => {
                        Some((t.path.clone(), doc.full_text()))
                    }
                    _ => None,
                })
                .collect()
        } else {
            Vec::new()
        };

        let (linked, unlinked) =
            self.vault_index
                .backlinks_for_with_options(&ap, &open_bufs, include_overlays);
        self.backlinks_cache = Some(BacklinksCache {
            target_path: ap,
            vault_index_version: idx_ver,
            include_overlays,
            overlay_sig,
            linked,
            unlinked,
        });
    }

    fn render_status_bar(&mut self, ui: &mut egui::Ui) {
        let is_active_md = self
            .tabs
            .get(self.active_tab_idx)
            .is_some_and(|t| matches!(t.content, TabContent::Markdown { .. }));
        if is_active_md {
            self.ensure_doc_stats_cache(self.active_tab_idx);
        }
        let cached_formulas = self
            .outline_cache
            .as_ref()
            .map(|c| c.math_blocks + c.inline_maths)
            .unwrap_or(0);
        let palette = self.palette.clone();
        let frame = egui::Frame::new()
            .fill(palette.bg_sidebar)
            .inner_margin(Margin::symmetric(14, 3));

        frame.show(ui, |ui| {
            ui.set_height(24.0);
            ui.horizontal_centered(|ui| {
                if let Some(tab) = self.tabs.get(self.active_tab_idx) {
                    match &tab.content {
                        TabContent::Markdown { doc, .. } => {
                            let (line, col) = doc.line_col(doc.cursor_byte);
                            let chars = doc.len_chars();
                            let formulas = cached_formulas;

                            ui.label(
                                RichText::new(format!("行 {line}, 列 {col}"))
                                    .size(11.0)
                                    .color(palette.text_secondary),
                            );
                            ui.label(RichText::new("·").size(11.0).color(palette.text_muted));
                            ui.label(
                                RichText::new(format!("{chars} 字符"))
                                    .size(11.0)
                                    .color(palette.text_muted),
                            );
                            ui.label(RichText::new("·").size(11.0).color(palette.text_muted));
                            ui.label(
                                RichText::new(format!("{formulas} 公式"))
                                    .size(11.0)
                                    .color(palette.text_muted),
                            );
                        }
                        TabContent::Pdf { viewer } => {
                            ui.label(
                                RichText::new(format!(
                                    "PDF · 第 {} / {} 页",
                                    viewer.current_page_1based(),
                                    viewer.page_count()
                                ))
                                .size(11.0)
                                .color(palette.text_secondary),
                            );
                            ui.label(RichText::new("·").size(11.0).color(palette.text_muted));
                            ui.label(
                                RichText::new(format!("{}%", viewer.effective_zoom_pct()))
                                    .size(11.0)
                                    .color(palette.text_muted),
                            );
                            ui.label(RichText::new("·").size(11.0).color(palette.text_muted));
                            ui.label(
                                RichText::new("自动记忆阅读位置")
                                    .size(11.0)
                                    .color(palette.text_muted),
                            );
                        }
                    }
                }

                if let Some((_, ts)) = &self.status_toast {
                    if ts.elapsed().as_secs_f32() > 3.2 {
                        self.status_toast = None;
                    }
                }
                if let Some((msg, _)) = &self.status_toast {
                    ui.add_space(10.0);
                    egui::Frame::new()
                        .fill(palette.accent_soft)
                        .corner_radius(CornerRadius::same(8))
                        .inner_margin(Margin::symmetric(8, 1))
                        .show(ui, |ui| {
                            ui.label(RichText::new(msg).size(11.0).color(palette.accent));
                        });
                }

                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    ui.spacing_mut().item_spacing.x = 10.0;

                    let macro_count = self.vault_macros.len();
                    let cache_len = self.math_renderer.cache_len();
                    let render_ms = self.math_renderer.last_render_ms;
                    let (parse_ms, reparsed, total_blocks) = self
                        .tabs
                        .get(self.active_tab_idx)
                        .and_then(|t| match &t.content {
                            TabContent::Markdown { doc, .. } => {
                                Some((doc.last_parse_ms, doc.last_reparsed_blocks, doc.blocks.len()))
                            }
                            TabContent::Pdf { .. } => None,
                        })
                        .unwrap_or((0.0, 0, 0));

                    let perf_tip = format!(
                        "增量解析: {parse_ms:.2} ms ({reparsed}/{total_blocks} 块)\n公式渲染: {render_ms:.2} ms (GPU 缓存 {cache_len})\n冷启动: {:.0} ms",
                        self.startup_ms
                    );
                    ui.label(
                        RichText::new(format!("{parse_ms:.1}ms"))
                            .size(10.5)
                            .color(palette.text_muted),
                    )
                    .on_hover_text(perf_tip);

                    let macro_resp = ui
                        .add(
                            egui::Label::new(
                                RichText::new(format!("∑ 宏 {macro_count}"))
                                    .size(11.0)
                                    .color(palette.text_secondary),
                            )
                            .sense(Sense::click()),
                        )
                        .on_hover_text("编辑仓库自定义 LaTeX 宏");
                    if macro_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if macro_resp.clicked() {
                        self.macros_draft = self.vault_macros_raw.clone();
                        self.show_macros_modal = true;
                    }

                    ui.label(
                        RichText::new(self.palette.id.display_name())
                            .size(10.5)
                            .color(palette.text_muted),
                    );

                    // Subtle auto-save indicator (clickable to toggle)
                    let active_md_state = self.tabs.get(self.active_tab_idx).and_then(|t| {
                        match &t.content {
                            TabContent::Markdown {
                                doc,
                                external_conflict,
                                ..
                            } => Some((doc.is_dirty(), *external_conflict)),
                            TabContent::Pdf { .. } => None,
                        }
                    });
                    let recently_auto_saved = self
                        .last_auto_save
                        .as_ref()
                        .is_some_and(|(_, ts)| ts.elapsed().as_secs_f32() < 2.6);
                    let (as_label, as_color) = if !self.config.auto_save {
                        ("手动保存", palette.text_muted)
                    } else if let Some((dirty, conflict)) = active_md_state {
                        if conflict && dirty {
                            ("冲突·未自动保存", palette.danger)
                        } else if dirty {
                            ("待自动保存…", palette.accent)
                        } else if recently_auto_saved {
                            ("已自动保存", palette.text_secondary)
                        } else {
                            ("自动保存", palette.text_muted)
                        }
                    } else {
                        ("自动保存", palette.text_muted)
                    };
                    let as_resp = ui
                        .add(
                            egui::Label::new(RichText::new(as_label).size(10.5).color(as_color))
                                .sense(Sense::click()),
                        )
                        .on_hover_text(if self.config.auto_save {
                            "自动保存已开启（约 1.5s 防抖，冲突文件不覆盖），点击切换为手动保存"
                        } else {
                            "自动保存已关闭，点击开启（约 1.5s 防抖）"
                        });
                    if as_resp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if as_resp.clicked() {
                        let next = !self.config.auto_save;
                        self.update_global_setting(|cfg| cfg.auto_save = next);
                        self.set_toast(if next {
                            "已开启自动保存 (1.5s 防抖)"
                        } else {
                            "已关闭自动保存"
                        });
                    }
                });
            });
        });
    }

    fn render_appearance_popover(&mut self, ctx: &egui::Context) {
        if !self.show_appearance_popover {
            return;
        }
        let palette = self.palette.clone();
        let mut close = false;

        let font_rows = self.available_fonts.len().div_ceil(2);
        let font_area_h = (font_rows as f32 * 38.0).min(186.0);
        let popover_h = 338.0 + font_area_h;

        egui::Window::new("appearance_popover")
            .id(self.win_id("appearance_popover"))
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .anchor(Align2::RIGHT_TOP, Vec2::new(-16.0, 46.0))
            .fixed_size(Vec2::new(280.0, popover_h))
            .frame(
                egui::Frame::new()
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0, palette.border_strong))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(14))
                    .shadow(palette.popup_shadow()),
            )
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("外观与排版")
                            .size(13.0)
                            .strong()
                            .color(palette.heading),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if icon_button(
                            ui,
                            Icon::Close,
                            22.0,
                            11.0,
                            false,
                            palette.text_muted,
                            palette.heading,
                            palette.bg_tab_hover,
                            palette.accent_soft,
                            "关闭",
                        )
                        .clicked()
                        {
                            close = true;
                        }
                    });
                });

                ui.add_space(10.0);
                ui.label(
                    RichText::new("主题配色")
                        .size(11.0)
                        .color(palette.text_muted),
                );
                ui.add_space(5.0);

                // 2x2 Theme swatch grid
                let mut selected_theme = None;
                egui::Grid::new("theme_swatch_grid")
                    .num_columns(2)
                    .spacing([8.0, 8.0])
                    .show(ui, |ui| {
                        for (idx, tid) in ThemeId::ALL.iter().enumerate() {
                            let is_cur = self.palette.id == *tid;
                            let (bg_sw, acc_sw) = tid.swatch_colors();
                            let (rect, resp) = ui.allocate_exact_size(
                                Vec2::new(116.0, 32.0),
                                Sense::click(),
                            );
                            ui.painter().rect_filled(
                                rect,
                                CornerRadius::same(8),
                                if is_cur {
                                    palette.accent_soft
                                } else if resp.hovered() {
                                    palette.bg_tab_hover
                                } else {
                                    palette.bg_input
                                },
                            );
                            ui.painter().rect_stroke(
                                rect,
                                CornerRadius::same(8),
                                Stroke::new(
                                    if is_cur { 1.4 } else { 1.0 },
                                    if is_cur {
                                        palette.accent
                                    } else {
                                        palette.border
                                    },
                                ),
                                StrokeKind::Inside,
                            );

                            // Dual color swatch circle
                            let sc = Pos2::new(rect.left() + 16.0, rect.center().y);
                            ui.painter().circle_filled(sc, 7.5, bg_sw);
                            ui.painter().circle_stroke(
                                sc,
                                7.5,
                                Stroke::new(1.0, palette.border_strong),
                            );
                            ui.painter().circle_filled(
                                Pos2::new(sc.x + 3.0, sc.y + 2.5),
                                3.8,
                                acc_sw,
                            );

                            ui.painter().text(
                                Pos2::new(rect.left() + 30.0, rect.center().y),
                                Align2::LEFT_CENTER,
                                tid.display_name(),
                                FontId::proportional(11.5),
                                if is_cur {
                                    palette.heading
                                } else {
                                    palette.text_secondary
                                },
                            );

                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            if resp.clicked() {
                                selected_theme = Some(*tid);
                            }
                            if idx % 2 == 1 {
                                ui.end_row();
                            }
                        }
                    });

                if let Some(tid) = selected_theme {
                    self.set_theme(tid);
                }

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new("正文字体")
                            .size(11.0)
                            .color(palette.text_muted),
                    );
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.label(
                            RichText::new(format!("{} 种本机可用", self.available_fonts.len()))
                                .size(10.0)
                                .color(palette.text_muted),
                        );
                    });
                });
                ui.add_space(5.0);

                let mut selected_font: Option<String> = None;
                let fonts_snapshot = self.available_fonts.clone();
                let cur_font_id = self.config.font_family.clone();
                egui::ScrollArea::vertical()
                    .id_salt("font_picker_scroll")
                    .max_height(font_area_h)
                    .show(ui, |ui| {
                        egui::Grid::new("font_swatch_grid")
                            .num_columns(2)
                            .spacing([8.0, 6.0])
                            .show(ui, |ui| {
                                for (idx, preset) in fonts_snapshot.iter().enumerate() {
                                    let is_cur = cur_font_id == preset.id;
                                    let (rect, resp) = ui.allocate_exact_size(
                                        Vec2::new(120.0, 32.0),
                                        Sense::click(),
                                    );
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(7),
                                        if is_cur {
                                            palette.accent_soft
                                        } else if resp.hovered() {
                                            palette.bg_tab_hover
                                        } else {
                                            palette.bg_input
                                        },
                                    );
                                    ui.painter().rect_stroke(
                                        rect,
                                        CornerRadius::same(7),
                                        Stroke::new(
                                            if is_cur { 1.3 } else { 1.0 },
                                            if is_cur {
                                                palette.accent
                                            } else {
                                                palette.border
                                            },
                                        ),
                                        StrokeKind::Inside,
                                    );

                                    let clip = Rect::from_min_max(
                                        Pos2::new(rect.left() + 8.0, rect.top()),
                                        Pos2::new(rect.right() - 6.0, rect.bottom()),
                                    );
                                    ui.painter().with_clip_rect(clip).text(
                                        Pos2::new(rect.left() + 9.0, rect.top() + 11.5),
                                        Align2::LEFT_CENTER,
                                        &preset.display_name,
                                        FontId::proportional(11.5),
                                        if is_cur {
                                            palette.heading
                                        } else {
                                            palette.text_primary
                                        },
                                    );
                                    ui.painter().with_clip_rect(clip).text(
                                        Pos2::new(rect.left() + 9.0, rect.bottom() - 8.5),
                                        Align2::LEFT_CENTER,
                                        preset.category,
                                        FontId::proportional(9.5),
                                        palette.text_muted,
                                    );

                                    if resp.hovered() {
                                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                    }
                                    if resp.clicked() {
                                        selected_font = Some(preset.id.clone());
                                    }
                                    if idx % 2 == 1 {
                                        ui.end_row();
                                    }
                                }
                            });
                    });

                if let Some(fid) = selected_font {
                    self.set_font_family(&fid);
                }

                ui.add_space(10.0);

                // Font size stepper
                ui.horizontal(|ui| {
                    ui.label(RichText::new("正文字号").size(11.5).color(palette.text_secondary));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        if ui
                            .add(
                                egui::Button::new(RichText::new("A+").size(11.5))
                                    .min_size(Vec2::new(32.0, 24.0)),
                            )
                            .clicked()
                        {
                            let next = (self.config.font_size + 1.0).min(26.0);
                            self.update_global_setting(|cfg| cfg.font_size = next);
                        }
                        ui.label(
                            RichText::new(format!("{:.0}px", self.config.font_size))
                                .size(11.5)
                                .strong()
                                .color(palette.text_primary),
                        );
                        if ui
                            .add(
                                egui::Button::new(RichText::new("A-").size(11.5))
                                    .min_size(Vec2::new(32.0, 24.0)),
                            )
                            .clicked()
                        {
                            let next = (self.config.font_size - 1.0).max(12.0);
                            self.update_global_setting(|cfg| cfg.font_size = next);
                        }
                    });
                });

                ui.add_space(8.0);

                // Reading width selector
                ui.horizontal(|ui| {
                    ui.label(RichText::new("阅读宽度").size(11.5).color(palette.text_secondary));
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        for (label, width) in [("宽屏", 1020.0f32), ("标准", 820.0), ("紧凑", 680.0)] {
                            let active = (self.config.editor_max_width - width).abs() < 30.0;
                            let btn = egui::Button::new(
                                RichText::new(label).size(11.0).color(if active {
                                    palette.accent
                                } else {
                                    palette.text_secondary
                                }),
                            )
                            .fill(if active {
                                palette.accent_soft
                            } else {
                                palette.bg_input
                            })
                            .stroke(Stroke::new(
                                1.0,
                                if active { palette.accent } else { palette.border },
                            ))
                            .min_size(Vec2::new(42.0, 24.0));
                            if ui.add(btn).clicked() {
                                self.update_global_setting(|cfg| cfg.editor_max_width = width);
                            }
                        }
                    });
                });

                ui.add_space(10.0);
                ui.separator();
                ui.add_space(6.0);

                // Editing toggles
                let mut auto_save = self.config.auto_save;
                if ui
                    .checkbox(&mut auto_save, RichText::new("自动保存 (1.5s 防抖)").size(11.5).color(palette.text_secondary))
                    .changed()
                {
                    self.update_global_setting(|cfg| cfg.auto_save = auto_save);
                }
                let mut smart_pairing = self.config.smart_pairing;
                if ui
                    .checkbox(&mut smart_pairing, RichText::new("智能括号 / 公式配对").size(11.5).color(palette.text_secondary))
                    .changed()
                {
                    self.update_global_setting(|cfg| cfg.smart_pairing = smart_pairing);
                }
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.label(RichText::new("附件文件夹").size(11.0).color(palette.text_muted));
                    let mut folder_buf = self.config.attachments_folder.clone();
                    let resp = ui.add(
                        egui::TextEdit::singleline(&mut folder_buf)
                            .desired_width(130.0)
                            .font(FontId::proportional(11.5))
                            .hint_text("assets"),
                    );
                    if resp.changed() {
                        self.update_global_setting(|cfg| cfg.attachments_folder = folder_buf);
                    }
                    if resp.lost_focus() {
                        let clean = sanitize_attachments_folder(&self.config.attachments_folder);
                        if clean != self.config.attachments_folder {
                            self.update_global_setting(|cfg| cfg.attachments_folder = clean);
                        }
                    }
                });
            });

        if close {
            self.show_appearance_popover = false;
            self.focus_active_editor();
        }
    }

    fn render_quick_switcher(&mut self, ctx: &egui::Context) {
        if !self.show_quick_switcher {
            return;
        }
        let palette = self.palette.clone();

        // Build candidate list (Markdown notes + PDF documents)
        let mut entries: Vec<PaletteEntry> = Vec::new();
        for p in self.file_tree.all_vault_files() {
            let is_pdf = is_pdf_path(&p);
            let title = if is_pdf {
                p.file_name()
            } else {
                p.file_stem()
            }
            .and_then(|s| s.to_str())
            .unwrap_or("未命名")
            .to_string();
            let subtitle = self
                .vault_root
                .as_ref()
                .and_then(|r| p.parent()?.strip_prefix(r).ok())
                .map(|rel| rel.to_string_lossy().to_string())
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| "根目录".to_string());
            entries.push(PaletteEntry {
                title,
                subtitle,
                badge: if is_pdf { "PDF" } else { "笔记" },
                kind: PaletteItemKind::OpenFile(p),
            });
        }

        // Built-in commands
        entries.push(PaletteEntry {
            title: "导出当前笔记为 PDF...".to_string(),
            subtitle: "含公式、表格、Callout、Mermaid、代码高亮与嵌入图片/PDF (Cmd+Shift+E)".to_string(),
            badge: "PDF",
            kind: PaletteItemKind::Action("export_pdf"),
        });
        entries.push(PaletteEntry {
            title: "全仓库全文搜索".to_string(),
            subtitle: "跨所有笔记搜索知识点、公式与代码 (Cmd+Shift+F)".to_string(),
            badge: "搜索",
            kind: PaletteItemKind::Action("global_search"),
        });
        entries.push(PaletteEntry {
            title: "文档内查找".to_string(),
            subtitle: "在当前打开的笔记中查找关键词 (Cmd+F)".to_string(),
            badge: "搜索",
            kind: PaletteItemKind::Action("find_in_file"),
        });
        entries.push(PaletteEntry {
            title: "查看反向链接 (Backlinks)".to_string(),
            subtitle: "查看当前笔记/定理被哪些笔记引用".to_string(),
            badge: "反链",
            kind: PaletteItemKind::Action("show_backlinks"),
        });
        entries.push(PaletteEntry {
            title: "插入 Definition 定义 Callout".to_string(),
            subtitle: "插入 > [!definition] 块".to_string(),
            badge: "插入",
            kind: PaletteItemKind::Action("insert_def"),
        });
        entries.push(PaletteEntry {
            title: "插入 Theorem 定理 Callout".to_string(),
            subtitle: "插入 > [!theorem] 块".to_string(),
            badge: "插入",
            kind: PaletteItemKind::Action("insert_thm"),
        });
        entries.push(PaletteEntry {
            title: "插入 Proof 证明 Callout".to_string(),
            subtitle: "插入 > [!proof] 块".to_string(),
            badge: "插入",
            kind: PaletteItemKind::Action("insert_proof"),
        });
        entries.push(PaletteEntry {
            title: "插入 Example 例题 Callout".to_string(),
            subtitle: "插入 > [!example] 块".to_string(),
            badge: "插入",
            kind: PaletteItemKind::Action("insert_example"),
        });
        entries.push(PaletteEntry {
            title: "插入 Mermaid 流程图模板".to_string(),
            subtitle: "插入 ```mermaid flowchart 块".to_string(),
            badge: "插入",
            kind: PaletteItemKind::Action("insert_mermaid"),
        });
        entries.push(PaletteEntry {
            title: "插入 GFM 表格模板".to_string(),
            subtitle: "插入 3 列 Markdown 表格".to_string(),
            badge: "插入",
            kind: PaletteItemKind::Action("insert_table"),
        });
        entries.push(PaletteEntry {
            title: "打开 PDF 文件...".to_string(),
            subtitle: "选择本机任意 PDF 文档并记忆阅读位置".to_string(),
            badge: "PDF",
            kind: PaletteItemKind::Action("open_pdf"),
        });
        entries.push(PaletteEntry {
            title: "新建笔记".to_string(),
            subtitle: "在当前仓库创建新 Markdown 文档 (Cmd+N)".to_string(),
            badge: "命令",
            kind: PaletteItemKind::Action("new"),
        });
        entries.push(PaletteEntry {
            title: "编辑 LaTeX 自定义宏".to_string(),
            subtitle: "打开 .obsidian-rs/macros.tex 宏编辑器".to_string(),
            badge: "命令",
            kind: PaletteItemKind::Action("macros"),
        });
        entries.push(PaletteEntry {
            title: "切换 Live Preview / 纯源码模式".to_string(),
            subtitle: "快捷键 Cmd+E".to_string(),
            badge: "命令",
            kind: PaletteItemKind::Action("toggle_mode"),
        });
        entries.push(PaletteEntry {
            title: "切换专注写作模式".to_string(),
            subtitle: "隐藏侧栏和大纲，沉浸写作 (Cmd+Shift+F)".to_string(),
            badge: "命令",
            kind: PaletteItemKind::Action("toggle_zen"),
        });
        entries.push(PaletteEntry {
            title: "打开仓库文件夹".to_string(),
            subtitle: "在新窗口中打开本地 Markdown 仓库 (Cmd+O)".to_string(),
            badge: "命令",
            kind: PaletteItemKind::Action("open_vault"),
        });
        for tid in ThemeId::ALL {
            entries.push(PaletteEntry {
                title: format!("主题：{}", tid.display_name()),
                subtitle: if tid.is_dark() { "深色主题" } else { "浅色主题" }.to_string(),
                badge: "主题",
                kind: PaletteItemKind::SetTheme(tid),
            });
        }
        for preset in &self.available_fonts {
            entries.push(PaletteEntry {
                title: format!("字体：{}", preset.display_name),
                subtitle: format!("本机{}字体", preset.category),
                badge: "字体",
                kind: PaletteItemKind::SetFont(preset.id.clone()),
            });
        }

        let q = self.quick_switcher_query.trim().to_lowercase();
        let filtered: Vec<PaletteEntry> = entries
            .into_iter()
            .filter(|e| {
                q.is_empty()
                    || e.title.to_lowercase().contains(&q)
                    || e.subtitle.to_lowercase().contains(&q)
                    || e.badge.contains(&q)
            })
            .collect();

        if filtered.is_empty() {
            self.quick_switcher_selected = 0;
        } else {
            self.quick_switcher_selected = self.quick_switcher_selected.min(filtered.len() - 1);
        }

        // Keyboard navigation inside switcher
        let mut trigger_idx: Option<usize> = None;
        ctx.input(|i| {
            if i.key_pressed(Key::ArrowDown) && !filtered.is_empty() {
                self.quick_switcher_selected = (self.quick_switcher_selected + 1) % filtered.len();
            } else if i.key_pressed(Key::ArrowUp) && !filtered.is_empty() {
                self.quick_switcher_selected =
                    (self.quick_switcher_selected + filtered.len() - 1) % filtered.len();
            } else if i.key_pressed(Key::Enter) && !filtered.is_empty() {
                trigger_idx = Some(self.quick_switcher_selected);
            }
        });

        // Dim backdrop
        let screen_rect = ctx.content_rect();
        egui::Area::new(self.win_id("quick_switcher_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen_rect.min)
            .show(ctx, |ui| {
                let (_, bg_resp) = ui.allocate_exact_size(screen_rect.size(), Sense::click());
                ui.painter().rect_filled(
                    screen_rect,
                    CornerRadius::ZERO,
                    Color32::from_black_alpha(if palette.dark { 120 } else { 55 }),
                );
                if bg_resp.clicked() {
                    self.show_quick_switcher = false;
                }
            });

        egui::Window::new("quick_switcher_modal")
            .id(self.win_id("quick_switcher_modal"))
            .title_bar(false)
            .resizable(false)
            .collapsible(false)
            .order(egui::Order::Foreground)
            .anchor(Align2::CENTER_TOP, Vec2::new(0.0, 72.0))
            .fixed_size(Vec2::new(540.0, 380.0))
            .frame(
                egui::Frame::new()
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0, palette.border_strong))
                    .corner_radius(CornerRadius::same(14))
                    .inner_margin(Margin::same(12))
                    .shadow(palette.popup_shadow()),
            )
            .show(ctx, |ui| {
                // Search header
                egui::Frame::new()
                    .fill(palette.bg_input)
                    .stroke(Stroke::new(1.0, palette.accent.gamma_multiply(0.55)))
                    .corner_radius(CornerRadius::same(9))
                    .inner_margin(Margin::symmetric(10, 8))
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let (ir, _) = ui.allocate_exact_size(Vec2::splat(15.0), Sense::hover());
                            paint_icon(ui.painter(), ir, Icon::Search, palette.accent);
                            let resp = ui.add(
                                egui::TextEdit::singleline(&mut self.quick_switcher_query)
                                    .frame(egui::Frame::NONE)
                                    .hint_text(
                                        RichText::new("搜索笔记、主题或命令...")
                                            .size(14.0)
                                            .color(palette.text_muted),
                                    )
                                    .font(FontId::proportional(14.0))
                                    .desired_width(ui.available_width() - 44.0),
                            );
                            if self.quick_switcher_just_opened {
                                resp.request_focus();
                                self.quick_switcher_just_opened = false;
                            }
                            ui.label(RichText::new("ESC").size(10.0).color(palette.text_muted));
                        });
                    });

                ui.add_space(8.0);

                egui::ScrollArea::vertical()
                    .id_salt("quick_switcher_list")
                    .max_height(300.0)
                    .show(ui, |ui| {
                        ui.spacing_mut().item_spacing.y = 3.0;
                        if filtered.is_empty() {
                            ui.add_space(28.0);
                            ui.vertical_centered(|ui| {
                                ui.label(
                                    RichText::new("没有匹配的结果")
                                        .size(13.0)
                                        .color(palette.text_muted),
                                );
                            });
                        } else {
                            for (idx, entry) in filtered.iter().enumerate() {
                                let selected = idx == self.quick_switcher_selected;
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 40.0),
                                    Sense::click(),
                                );
                                if resp.hovered() {
                                    self.quick_switcher_selected = idx;
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                let bg = if selected {
                                    palette.accent_soft
                                } else if resp.hovered() {
                                    palette.bg_tab_hover
                                } else {
                                    Color32::TRANSPARENT
                                };
                                ui.painter().rect_filled(rect, CornerRadius::same(8), bg);

                                ui.painter().text(
                                    Pos2::new(rect.left() + 12.0, rect.top() + 12.0),
                                    Align2::LEFT_CENTER,
                                    &entry.title,
                                    FontId::proportional(13.0),
                                    if selected {
                                        palette.heading
                                    } else {
                                        palette.text_primary
                                    },
                                );
                                ui.painter().text(
                                    Pos2::new(rect.left() + 12.0, rect.bottom() - 11.0),
                                    Align2::LEFT_CENTER,
                                    &entry.subtitle,
                                    FontId::proportional(10.5),
                                    palette.text_muted,
                                );

                                // Right badge
                                let badge_rect = Rect::from_center_size(
                                    Pos2::new(rect.right() - 28.0, rect.center().y),
                                    Vec2::new(38.0, 18.0),
                                );
                                ui.painter().rect_filled(
                                    badge_rect,
                                    CornerRadius::same(5),
                                    if selected {
                                        palette.accent.gamma_multiply(0.25)
                                    } else {
                                        palette.bg_input
                                    },
                                );
                                ui.painter().text(
                                    badge_rect.center(),
                                    Align2::CENTER_CENTER,
                                    entry.badge,
                                    FontId::proportional(10.0),
                                    if selected {
                                        palette.accent
                                    } else {
                                        palette.text_muted
                                    },
                                );

                                if resp.clicked() {
                                    trigger_idx = Some(idx);
                                }
                            }
                        }
                    });
            });

        if let Some(idx) = trigger_idx {
            if let Some(entry) = filtered.get(idx) {
                self.show_quick_switcher = false;
                match &entry.kind {
                    PaletteItemKind::OpenFile(p) => self.open_file(p.clone()),
                    PaletteItemKind::SetTheme(tid) => {
                        self.set_theme(*tid);
                        self.focus_active_editor();
                    }
                    PaletteItemKind::SetFont(fid) => {
                        self.set_font_family(fid);
                        self.focus_active_editor();
                    }
                    PaletteItemKind::Action(act) => match *act {
                        "export_pdf" => {
                            if self.tabs.get(self.active_tab_idx).is_some_and(|t| !t.is_pdf()) {
                                self.show_export_pdf_modal = true;
                            } else {
                                self.set_toast("请先打开一个 Markdown 笔记");
                            }
                        }
                        "global_search" => {
                            self.config.zen_mode = false;
                            self.config.sidebar_open = true;
                            self.left_panel_search = true;
                            self.fulltext_dirty = true;
                            self.fulltext_just_opened = true;
                            self.save_config();
                        }
                        "find_in_file" => {
                            if self.tabs.get(self.active_tab_idx).is_some_and(|t| !t.is_pdf()) {
                                self.show_find_bar = true;
                                self.find_just_opened = true;
                            }
                        }
                        "show_backlinks" => {
                            self.config.zen_mode = false;
                            self.config.outline_open = true;
                            self.right_panel_backlinks = true;
                            if self.watcher.is_none() {
                                self.vault_index.mark_dirty();
                            }
                            self.save_config();
                        }
                        "insert_def" => self.insert_snippet_at_cursor("\n> [!definition] 定义标题\n> 在此输入定义内容与公式 $x \\in X$。\n\n"),
                        "insert_thm" => self.insert_snippet_at_cursor("\n> [!theorem] 定理标题\n> 设条件成立，则结论：\n> $$\n> f(x) = y\n> $$\n\n"),
                        "insert_proof" => self.insert_snippet_at_cursor("\n> [!proof]\n> 证明过程：\n\n"),
                        "insert_example" => self.insert_snippet_at_cursor("\n> [!example] 例题\n> 考虑具体情形：\n\n"),
                        "insert_mermaid" => self.insert_snippet_at_cursor("\n```mermaid\nflowchart TD\n    A[前提] --> B{条件}\n    B -->|成立| C([结论])\n    B -.->|反例| D[注记]\n```\n\n"),
                        "insert_table" => self.insert_snippet_at_cursor("\n| 符号 | 含义 | 备注 |\n| :--- | :---: | ---: |\n| $x$ | 变量 | 实数 |\n| $f(x)$ | 函数 | 连续 |\n\n"),
                        "open_pdf" => self.pick_pdf_dialog(),
                        "new" => self.create_new_note_auto(),
                        "macros" => {
                            self.macros_draft = self.vault_macros_raw.clone();
                            self.show_macros_modal = true;
                        }
                        "toggle_mode" => {
                            let next = !self.config.live_preview;
                            for tab in &mut self.tabs {
                                tab.reset_layout_cache();
                            }
                            self.update_global_setting(|cfg| cfg.live_preview = next);
                            self.focus_active_editor();
                        }
                        "toggle_zen" => {
                            self.config.zen_mode = !self.config.zen_mode;
                            self.save_config();
                            self.focus_active_editor();
                        }
                        "open_vault" => self.pick_vault_dialog(),
                        _ => {}
                    },
                }
            }
        }
    }

    fn render_macros_modal(&mut self, ctx: &egui::Context) {
        if !self.show_macros_modal {
            return;
        }
        let mut open = true;
        let mut should_save = false;
        let palette = self.palette.clone();

        // Dim blocking backdrop (absorbs clicks/drags/scrolls without discarding unsaved edits)
        let screen_rect = ctx.content_rect();
        egui::Area::new(self.win_id("macros_modal_backdrop"))
            .order(egui::Order::Middle)
            .fixed_pos(screen_rect.min)
            .default_size(screen_rect.size())
            .show(ctx, |ui| {
                ui.allocate_exact_size(screen_rect.size(), Sense::click_and_drag());
                ui.painter().rect_filled(
                    screen_rect,
                    CornerRadius::ZERO,
                    Color32::from_black_alpha(if palette.dark { 120 } else { 55 }),
                );
            });

        egui::Window::new("∑ 自定义 LaTeX 宏")
            .id(self.win_id("macros_modal"))
            .open(&mut open)
            .order(egui::Order::Foreground)
            .resizable(true)
            .collapsible(false)
            .default_size(Vec2::new(640.0, 460.0))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(
                egui::Frame::new()
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0, palette.border_strong))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(16))
                    .shadow(palette.popup_shadow()),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(
                        "仓库级宏文件 (.obsidian-rs/macros.tex) · 支持 \\newcommand、\\renewcommand、\\providecommand、\\def 与 \\DeclareMathOperator。",
                    )
                    .size(12.0)
                    .color(palette.text_secondary),
                );
                ui.add_space(10.0);

                egui::Frame::new()
                    .fill(palette.bg_code)
                    .stroke(Stroke::new(1.0, palette.border))
                    .corner_radius(CornerRadius::same(8))
                    .inner_margin(Margin::same(8))
                    .show(ui, |ui| {
                        egui::ScrollArea::vertical()
                            .id_salt("macros_editor_scroll")
                            .max_height(320.0)
                            .show(ui, |ui| {
                                ui.add(
                                    egui::TextEdit::multiline(&mut self.macros_draft)
                                        .frame(egui::Frame::NONE)
                                        .code_editor()
                                        .desired_width(f32::INFINITY)
                                        .desired_rows(16)
                                        .font(FontId::monospace(13.0)),
                                );
                            });
                    });

                ui.add_space(12.0);
                ui.horizontal(|ui| {
                    let save_btn = egui::Button::new(
                        RichText::new("保存并应用")
                            .size(12.5)
                            .strong()
                            .color(palette.accent_fg),
                    )
                    .fill(palette.accent)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(7))
                    .min_size(Vec2::new(96.0, 30.0));
                    if ui.add(save_btn).clicked() {
                        should_save = true;
                    }
                    let cancel_btn = egui::Button::new(
                        RichText::new("取消")
                            .size(12.5)
                            .color(palette.text_secondary),
                    )
                    .fill(palette.bg_input)
                    .stroke(Stroke::new(1.0, palette.border))
                    .corner_radius(CornerRadius::same(7))
                    .min_size(Vec2::new(68.0, 30.0));
                    if ui.add(cancel_btn).clicked() {
                        self.show_macros_modal = false;
                        self.focus_active_editor();
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let mut preview = MacroRegistry::new();
                        preview.load_tex_str(&self.macros_draft);
                        egui::Frame::new()
                            .fill(palette.accent_soft)
                            .corner_radius(CornerRadius::same(8))
                            .inner_margin(Margin::symmetric(8, 3))
                            .show(ui, |ui| {
                                ui.label(
                                    RichText::new(format!("已识别 {} 个宏", preview.len()))
                                        .size(11.5)
                                        .color(palette.accent),
                                );
                            });
                    });
                });
            });

        if should_save {
            if let Some(root) = self.vault_root.clone() {
                if let Err(e) = MacroRegistry::save_to_vault(&root, &self.macros_draft) {
                    self.set_toast(format!("宏保存失败: {e}"));
                } else {
                    self.recent_self_writes
                        .insert(vault_macros_path(&root), Instant::now());
                    self.vault_macros_raw = self.macros_draft.clone();
                    let mut reg = MacroRegistry::new();
                    reg.load_tex_str(&self.vault_macros_raw);
                    self.vault_macros = reg;
                    self.math_renderer.invalidate_all();
                    self.set_toast(format!("已保存 {} 个自定义宏", self.vault_macros.len()));
                    self.show_macros_modal = false;
                    self.focus_active_editor();
                }
            }
        } else if !open {
            self.show_macros_modal = false;
            self.focus_active_editor();
        }
    }

    fn render_close_confirm_modal(&mut self, ctx: &egui::Context) {
        let Some(idx) = self.pending_close_tab else {
            return;
        };
        let Some(title) = self.tabs.get(idx).map(|t| t.title.clone()) else {
            self.pending_close_tab = None;
            return;
        };
        let palette = self.palette.clone();

        egui::Window::new("未保存的修改")
            .id(self.win_id("close_tab_confirm_modal"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(
                egui::Frame::new()
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0, palette.border_strong))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(18))
                    .shadow(palette.popup_shadow()),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!("“{title}” 还有未保存的修改，是否保存？"))
                        .size(13.5)
                        .color(palette.text_primary),
                );
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    let save_btn = egui::Button::new(
                        RichText::new("保存并关闭")
                            .size(12.5)
                            .strong()
                            .color(palette.accent_fg),
                    )
                    .fill(palette.accent)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(7))
                    .min_size(Vec2::new(92.0, 30.0));
                    if ui.add(save_btn).clicked() {
                        self.save_tab(idx);
                        self.close_tab(idx, true);
                        self.pending_close_tab = None;
                    }
                    let discard_btn = egui::Button::new(
                        RichText::new("不保存").size(12.5).color(palette.danger),
                    )
                    .fill(palette.danger.gamma_multiply(0.12))
                    .stroke(Stroke::new(1.0, palette.danger.gamma_multiply(0.4)))
                    .corner_radius(CornerRadius::same(7))
                    .min_size(Vec2::new(68.0, 30.0));
                    if ui.add(discard_btn).clicked() {
                        self.close_tab(idx, true);
                        self.pending_close_tab = None;
                    }
                    let cancel_btn = egui::Button::new(
                        RichText::new("取消")
                            .size(12.5)
                            .color(palette.text_secondary),
                    )
                    .fill(palette.bg_input)
                    .stroke(Stroke::new(1.0, palette.border))
                    .corner_radius(CornerRadius::same(7))
                    .min_size(Vec2::new(64.0, 30.0));
                    if ui.add(cancel_btn).clicked() {
                        self.pending_close_tab = None;
                        self.focus_active_editor();
                    }
                });
            });
    }
    fn render_close_window_confirm_modal(&mut self, ctx: &egui::Context) {
        if !self.pending_close_window {
            return;
        }
        let dirty_count = self.tabs.iter().filter(|t| t.is_dirty()).count();
        if dirty_count == 0 {
            self.pending_close_window = false;
            self.close_confirmed = true;
            return;
        }
        let palette = self.palette.clone();
        let vault_name = self
            .vault_root
            .as_ref()
            .and_then(|p| p.file_name())
            .and_then(|n| n.to_str())
            .unwrap_or("当前仓库")
            .to_string();

        egui::Window::new("未保存的修改")
            .id(self.win_id("close_window_confirm_modal"))
            .collapsible(false)
            .resizable(false)
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(
                egui::Frame::new()
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0, palette.border_strong))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(18))
                    .shadow(palette.popup_shadow()),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!(
                        "“{vault_name}” 还有 {dirty_count} 个未保存的文件，是否保存后关闭当前窗口？"
                    ))
                    .size(13.5)
                    .color(palette.text_primary),
                );
                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    let save_btn = egui::Button::new(
                        RichText::new("全部保存并关闭")
                            .size(12.5)
                            .strong()
                            .color(palette.accent_fg),
                    )
                    .fill(palette.accent)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(7))
                    .min_size(Vec2::new(112.0, 30.0));
                    if ui.add(save_btn).clicked() {
                        for i in 0..self.tabs.len() {
                            if self.tabs[i].is_dirty() {
                                self.save_tab(i);
                            }
                        }
                        if !self.has_dirty_tabs() {
                            self.pending_close_window = false;
                            self.pending_close_tab = None;
                            self.close_confirmed = true;
                        }
                    }
                    let discard_btn = egui::Button::new(
                        RichText::new("不保存并关闭").size(12.5).color(palette.danger),
                    )
                    .fill(palette.danger.gamma_multiply(0.12))
                    .stroke(Stroke::new(1.0, palette.danger.gamma_multiply(0.4)))
                    .corner_radius(CornerRadius::same(7))
                    .min_size(Vec2::new(96.0, 30.0));
                    if ui.add(discard_btn).clicked() {
                        self.pending_close_window = false;
                        self.pending_close_tab = None;
                        self.close_confirmed = true;
                    }
                    let cancel_btn = egui::Button::new(
                        RichText::new("取消")
                            .size(12.5)
                            .color(palette.text_secondary),
                    )
                    .fill(palette.bg_input)
                    .stroke(Stroke::new(1.0, palette.border))
                    .corner_radius(CornerRadius::same(7))
                    .min_size(Vec2::new(64.0, 30.0));
                    if ui.add(cancel_btn).clicked() {
                        self.pending_close_window = false;
                        self.focus_active_editor();
                    }
                });
            });
    }

    fn render_ui(&mut self, ctx: &egui::Context, ui: &mut egui::Ui) {
        self.sync_shared_settings();
        if !self.theme_applied {
            self.palette.apply_to_ctx(ctx);
            self.theme_applied = true;
        }

        self.math_renderer.begin_frame();
        self.media_renderer.begin_frame(ctx);
        self.handle_global_shortcuts(ctx);

        let palette = self.palette.clone();
        let active_path: Option<PathBuf> =
            self.tabs.get(self.active_tab_idx).map(|t| t.path.clone());
        let dirty_files: HashSet<PathBuf> = self
            .tabs
            .iter()
            .filter(|t| t.is_dirty())
            .map(|t| t.path.clone())
            .collect();

        // Far-left Activity Rail (hidden in Zen Mode)
        if !self.config.zen_mode {
            egui::Panel::left(self.win_id("activity_rail"))
                .resizable(false)
                .exact_size(46.0)
                .frame(egui::Frame::new().fill(palette.bg_rail))
                .show(ui, |ui| {
                    self.render_activity_rail(ui);
                    let r = ui.max_rect();
                    ui.painter().line_segment(
                        [r.right_top(), r.right_bottom()],
                        Stroke::new(1.0, palette.border),
                    );
                });
        }

        // Bottom status bar
        egui::Panel::bottom(self.win_id("status_bar"))
            .frame(egui::Frame::new().fill(palette.bg_sidebar))
            .show(ui, |ui| {
                let rect = ui.max_rect();
                ui.painter().line_segment(
                    [rect.left_top(), rect.right_top()],
                    Stroke::new(1.0, palette.border),
                );
                self.render_status_bar(ui);
            });

        // Left collapsible file tree / full-text search sidebar
        if self.config.sidebar_open && !self.config.zen_mode {
            let mut tree_actions = Vec::new();
            egui::Panel::left(self.win_id("sidebar"))
                .resizable(true)
                .default_size(self.config.sidebar_width)
                .size_range(190.0..=420.0)
                .frame(
                    egui::Frame::new()
                        .fill(palette.bg_sidebar)
                        .inner_margin(Margin::symmetric(10, 10)),
                )
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 4.0;
                        let tab_btn = |ui: &mut egui::Ui, label: &str, active: bool| -> bool {
                            let bw = 72.0;
                            let (rect, resp) = ui.allocate_exact_size(Vec2::new(bw, 24.0), Sense::click());
                            if active {
                                ui.painter().rect_filled(rect, CornerRadius::same(6), palette.accent_soft);
                            } else if resp.hovered() {
                                ui.painter().rect_filled(rect, CornerRadius::same(6), palette.bg_tab_hover);
                            }
                            ui.painter().text(
                                rect.center(),
                                Align2::CENTER_CENTER,
                                label,
                                FontId::proportional(11.5),
                                if active { palette.accent } else { palette.text_secondary },
                            );
                            if resp.hovered() {
                                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                            }
                            resp.clicked()
                        };
                        if tab_btn(ui, "文件树", !self.left_panel_search) {
                            self.left_panel_search = false;
                        }
                        if tab_btn(ui, "全文搜索", self.left_panel_search) {
                            self.left_panel_search = true;
                            self.fulltext_dirty = true;
                            self.fulltext_just_opened = true;
                        }
                    });
                    ui.add_space(8.0);

                    if self.left_panel_search {
                        self.render_fulltext_search_panel(ui);
                    } else {
                        let macro_count = self.vault_macros.len();
                        tree_actions = self.file_tree.ui(
                            ui,
                            &palette,
                            active_path.as_deref(),
                            &dirty_files,
                            macro_count,
                        );
                    }
                    let r = ui.max_rect();
                    ui.painter().line_segment(
                        [
                            Pos2::new(r.right() + 10.0, r.top() - 10.0),
                            Pos2::new(r.right() + 10.0, r.bottom() + 10.0),
                        ],
                        Stroke::new(1.0, palette.border),
                    );
                });
            self.handle_tree_actions(tree_actions);
        }

        // Top unified tab bar
        egui::Panel::top(self.win_id("tab_bar"))
            .frame(egui::Frame::new().fill(palette.bg_tabbar))
            .show(ui, |ui| {
                self.render_tab_bar(ui);
            });

        // Right collapsible outline / TOC panel
        if self.config.outline_open && !self.config.zen_mode {
            egui::Panel::right(self.win_id("outline_panel"))
                .resizable(true)
                .default_size(self.config.outline_width)
                .size_range(170.0..=340.0)
                .frame(
                    egui::Frame::new()
                        .fill(palette.bg_sidebar)
                        .inner_margin(Margin::symmetric(12, 12)),
                )
                .show(ui, |ui| {
                    let r = ui.max_rect();
                    ui.painter().line_segment(
                        [
                            Pos2::new(r.left() - 12.0, r.top() - 12.0),
                            Pos2::new(r.left() - 12.0, r.bottom() + 12.0),
                        ],
                        Stroke::new(1.0, palette.border),
                    );
                    self.render_outline_panel(ui);
                });
        }

        // Main central Live Preview editor pane
        let mut link_to_open: Option<(String, bool)> = None;
        let mut do_save_active = false;
        let font_size = self.config.font_size;
        let max_col_width = self.config.editor_max_width;
        let live_preview = self.config.live_preview;
        let blocking_modal_open = self.show_macros_modal
            || self.show_quick_switcher
            || self.show_export_pdf_modal
            || self.pending_close_tab.is_some()
            || self.pending_close_window;
        let any_modal_open = blocking_modal_open || self.show_find_bar;

        let mut pdf_state_to_persist: Option<(PathBuf, PdfReadingState)> = None;
        let mut markdown_state_to_persist: Option<(PathBuf, MarkdownReadingState)> = None;
        let mut copy_req: Option<(String, String)> = None;
        let mut toast_req: Option<String> = None;
        let mut pasted_image_toast: Option<String> = None;
        let vault_root_clone = self.vault_root.clone();
        let smart_pairing_enabled = self.config.smart_pairing;
        let attachments_folder_owned = sanitize_attachments_folder(&self.config.attachments_folder);
        self.ensure_valid_links();

        egui::CentralPanel::default()
            .frame(egui::Frame::new().fill(palette.bg_editor))
            .show(ui, |ui| {
                if !self.tabs.is_empty() {
                    let is_active_pdf = self
                        .tabs
                        .get(self.active_tab_idx)
                        .is_some_and(|t| t.is_pdf());

                    if is_active_pdf {
                        if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                            let rel_path = vault_root_clone
                                .as_ref()
                                .and_then(|r| tab.path.strip_prefix(r).ok())
                                .unwrap_or(&tab.path);
                            let parts: Vec<String> = rel_path
                                .iter()
                                .filter_map(|p| p.to_str())
                                .map(|s| s.to_string())
                                .collect();
                            if let TabContent::Pdf { viewer } = &mut tab.content {
                                viewer.render_toolbar(ui, &parts, &palette);
                                viewer.ui(ui, &palette, !any_modal_open, !blocking_modal_open);
                                if let Some(state) = viewer.take_debounced_save() {
                                    pdf_state_to_persist = Some((tab.path.clone(), state));
                                }
                            }
                        }
                    } else {
                        // Breadcrumb + quick formatting header
                        let (fmt_req, save_req) = self.render_document_header(ui);
                        if save_req {
                            do_save_active = true;
                        }
                        if self.show_find_bar {
                            self.render_find_bar(ui);
                        }
                        if let Some(fmt) = fmt_req {
                            if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                                if let TabContent::Markdown { doc, editor, .. } = &mut tab.content {
                                    editor.apply_format(doc, fmt);
                                }
                            }
                        }

                        if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                            let tab_path = tab.path.clone();
                            if let TabContent::Markdown {
                                doc,
                                editor,
                                external_conflict,
                            } = &mut tab.content
                            {
                                // External conflict banner if file modified on disk while dirty locally
                                if *external_conflict {
                                    let mut reload = false;
                                    let mut dismiss = false;
                                    egui::Frame::new()
                                        .fill(palette.bg_banner)
                                        .inner_margin(Margin::symmetric(16, 8))
                                        .show(ui, |ui| {
                                            ui.horizontal(|ui| {
                                                ui.label(
                                                    RichText::new("⚠  磁盘上的文件已被外部修改，当前标签页有未保存改动。")
                                                        .size(12.5)
                                                        .color(palette.warning),
                                                );
                                                ui.with_layout(
                                                    Layout::right_to_left(Align::Center),
                                                    |ui| {
                                                        if ui.button("保留本地").clicked() {
                                                            dismiss = true;
                                                        }
                                                        if ui.button("重新加载磁盘版本").clicked() {
                                                            reload = true;
                                                        }
                                                    },
                                                );
                                            });
                                        });
                                    if reload {
                                        if let Ok(content) = std::fs::read_to_string(&tab_path) {
                                            doc.replace_all_from_disk(&content);
                                            editor.reset_layout_cache();
                                            *external_conflict = false;
                                        }
                                    } else if dismiss {
                                        *external_conflict = false;
                                    }
                                }

                                let editor_id =
                                    egui::Id::unique(("live_preview_editor", self.viewport_id, &tab_path));
                                let mut extra = crate::editor::EditorExtra {
                                    doc_path: Some(&tab_path),
                                    vault_root: vault_root_clone.as_deref(),
                                    media: Some(&mut self.media_renderer),
                                    allow_scroll: !blocking_modal_open,
                                    smart_pairing: smart_pairing_enabled,
                                    attachments_folder: &attachments_folder_owned,
                                    valid_links: Some(&self.valid_links),
                                };
                                let actions = editor.ui_with_extra(
                                    ui,
                                    doc,
                                    &mut self.math_renderer,
                                    &self.vault_macros,
                                    &palette,
                                    font_size,
                                    &self.editor_fonts,
                                    max_col_width,
                                    live_preview,
                                    !any_modal_open,
                                    editor_id,
                                    &mut extra,
                                );
                                if let Some(state) = editor.take_debounced_save() {
                                    markdown_state_to_persist = Some((tab_path.clone(), state));
                                }
                                for act in actions {
                                    match act {
                                        EditorAction::OpenLink {
                                            target,
                                            is_wikilink,
                                        } => {
                                            link_to_open = Some((target, is_wikilink));
                                        }
                                        EditorAction::CopyText { text, toast } => {
                                            copy_req = Some((text, toast));
                                        }
                                        EditorAction::ImagePasted { wiki_target, .. } => {
                                            pasted_image_toast = Some(wiki_target);
                                        }
                                        EditorAction::Toast(msg) => {
                                            toast_req = Some(msg);
                                        }
                                        EditorAction::CursorOrContentChanged => {}
                                    }
                                }
                            }
                        }
                    }
                } else {
                    // Refined empty state
                    ui.vertical_centered(|ui| {
                        ui.add_space(ui.available_height() * 0.30);
                        let (logo_rect, _) =
                            ui.allocate_exact_size(Vec2::splat(52.0), Sense::hover());
                        let c = logo_rect.center();
                        let crystal = vec![
                            Pos2::new(c.x, c.y - 20.0),
                            Pos2::new(c.x + 16.0, c.y - 4.0),
                            Pos2::new(c.x + 10.0, c.y + 19.0),
                            Pos2::new(c.x - 10.0, c.y + 19.0),
                            Pos2::new(c.x - 16.0, c.y - 2.0),
                        ];
                        ui.painter().add(egui::Shape::convex_polygon(
                            crystal,
                            palette.accent_soft,
                            Stroke::new(1.8, palette.accent),
                        ));
                        ui.add_space(14.0);
                        ui.label(
                            RichText::new("Obsidian-RS")
                                .size(24.0)
                                .strong()
                                .color(palette.heading),
                        );
                        ui.add_space(6.0);
                        ui.label(
                            RichText::new("纯 Rust 原生 Markdown + LaTeX 实时预览笔记空间")
                                .size(13.5)
                                .color(palette.text_muted),
                        );
                        ui.add_space(20.0);
                        ui.horizontal(|ui| {
                            ui.add_space((ui.available_width() - 216.0).max(0.0) * 0.5);
                            let new_btn = egui::Button::new(
                                RichText::new("新建笔记 (Cmd+N)")
                                    .size(12.5)
                                    .strong()
                                    .color(palette.accent_fg),
                            )
                            .fill(palette.accent)
                            .stroke(Stroke::NONE)
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(136.0, 34.0));
                            if ui.add(new_btn).clicked() {
                                self.create_new_note_auto();
                            }
                            let cmd_btn = egui::Button::new(
                                RichText::new("快速跳转")
                                    .size(12.5)
                                    .color(palette.text_secondary),
                            )
                            .fill(palette.bg_elevated)
                            .stroke(Stroke::new(1.0, palette.border))
                            .corner_radius(CornerRadius::same(8))
                            .min_size(Vec2::new(74.0, 34.0));
                            if ui.add(cmd_btn).clicked() {
                                self.open_quick_switcher();
                            }
                        });
                    });
                }
            });

        if pdf_state_to_persist.is_some() || markdown_state_to_persist.is_some() {
            let mut s = self.shared.lock().unwrap();
            if let Some((pdf_path, state)) = pdf_state_to_persist {
                s.config.pdf_positions.insert(pdf_path, state);
            }
            if let Some((md_path, state)) = markdown_state_to_persist {
                if state.is_initial() {
                    s.config.markdown_positions.remove(&md_path);
                } else {
                    s.config.markdown_positions.insert(md_path, state);
                }
            }
            s.config.save();
        }
        if do_save_active {
            self.save_active_tab();
        }
        if let Some(wiki_target) = pasted_image_toast {
            self.file_tree.refresh();
            self.valid_links_dirty = true;
            self.media_renderer.invalidate_resolved_paths();
            self.set_toast(format!("已粘贴图片：{wiki_target}"));
        }
        if let Some(msg) = toast_req {
            self.set_toast(msg);
        }
        if let Some((text, toast)) = copy_req {
            ctx.copy_text(text);
            self.set_toast(toast);
        }
        if let Some((target, is_wikilink)) = link_to_open {
            self.handle_markdown_link(&target, is_wikilink);
        }

        self.render_appearance_popover(ctx);
        self.render_quick_switcher(ctx);
        self.render_macros_modal(ctx);
        self.render_export_pdf_modal(ctx);
        self.render_close_confirm_modal(ctx);
        self.render_close_window_confirm_modal(ctx);
        self.render_drag_preview(ctx);

        if !self.perf_logged {
            self.perf_logged = true;
            let first_frame_ms = self.launch_instant.elapsed().as_secs_f32() * 1000.0;
            self.startup_ms = first_frame_ms;
            if std::env::var_os("OBSIDIAN_RS_LOG_PERF").is_some() {
                eprintln!(
                    "PERF: first_frame_ms={first_frame_ms:.2} rendered_formulas={} cache_len={}",
                    self.math_renderer.rendered_this_frame,
                    self.math_renderer.cache_len()
                );
            }
        }
    }
}

impl eframe::App for ObsidianApp {
    fn logic(&mut self, ctx: &egui::Context, _frame: &mut eframe::Frame) {
        if let Some(root) = &mut self.root_window {
            root.poll_watcher();
            root.tick_auto_save(ctx);
        }
        for child in &self.children {
            let mut win = child.window.lock().unwrap();
            win.poll_watcher();
            win.tick_auto_save(ctx);
        }
        self.process_shared_requests(ctx);
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.process_shared_requests(&ctx);

        let close_root_req = ctx.input(|i| i.viewport().close_requested());
        let mut close_root_now = false;

        if let Some(root) = &mut self.root_window {
            if ctx.input(|i| i.viewport().focused == Some(true)) {
                self.shared.lock().unwrap().last_focused_viewport = Some(ViewportId::ROOT);
            }
            if close_root_req && !root.close_confirmed {
                root.flush_auto_save_tabs();
                if root.has_dirty_tabs() {
                    root.pending_close_window = true;
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::CancelClose);
                } else {
                    root.close_confirmed = true;
                }
            }
            if !root.close_confirmed {
                root.render_ui(&ctx, ui);
                if ctx.input(|i| i.viewport().focused == Some(true)) {
                    let ime_rect = ctx.output(|o| o.ime.as_ref().map(|ime| ime.cursor_rect));
                    crate::macos_ime::sync_ime_rect(ime_rect);
                }
            }
            if root.close_confirmed {
                close_root_now = true;
            }
        }

        if close_root_now {
            if let Some(mut root) = self.root_window.take() {
                root.finalize_close(&ctx);
            }
            if !self.children.is_empty() {
                ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::CancelClose);
                ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Visible(false));
            } else {
                self.exiting = true;
                if !close_root_req {
                    ctx.send_viewport_cmd_to(ViewportId::ROOT, ViewportCommand::Close);
                    ctx.request_repaint_of(ViewportId::ROOT);
                }
            }
        }

        self.register_child_viewports(&ctx);
    }

    fn on_exit(&mut self) {
        if self.exiting {
            return;
        }
        if let Some(root) = &mut self.root_window {
            root.flush_auto_save_tabs();
        }
        for child in &self.children {
            child.window.lock().unwrap().flush_auto_save_tabs();
        }
        let mut s = self.shared.lock().unwrap();
        let mut open_vaults = Vec::new();
        if let Some(root) = &self.root_window {
            root.sync_reading_positions_into(&mut s.config);
            if let Some(ref vr) = root.vault_root {
                let state = VaultState {
                    open_tabs: root.tabs.iter().map(|t| t.path.clone()).collect(),
                    active_tab: root.tabs.get(root.active_tab_idx).map(|t| t.path.clone()),
                };
                s.config.set_vault_state(vr.clone(), state);
                open_vaults.push(vr.clone());
            }
        }
        for child in &self.children {
            let win = child.window.lock().unwrap();
            win.sync_reading_positions_into(&mut s.config);
            if let Some(ref vr) = win.vault_root {
                let state = VaultState {
                    open_tabs: win.tabs.iter().map(|t| t.path.clone()).collect(),
                    active_tab: win.tabs.get(win.active_tab_idx).map(|t| t.path.clone()),
                };
                s.config.set_vault_state(vr.clone(), state);
                open_vaults.push(vr.clone());
            }
        }
        if !open_vaults.is_empty() {
            s.config.open_vaults = open_vaults.clone();
            s.config.vault_path = Some(open_vaults[0].clone());
        }
        s.config.save();
    }
}

#[allow(dead_code)]
fn _path_is_inside(root: &Path, path: &Path) -> bool {
    path.starts_with(root)
}

fn parse_pdf_page_anchor(frag: &str) -> Option<usize> {
    let f = frag.trim();
    if f.is_empty() {
        return None;
    }
    let first_part = f.split('&').next().unwrap_or(f).trim();
    if first_part.len() >= 5 && first_part[..5].eq_ignore_ascii_case("page=") {
        return first_part[5..].trim().parse::<usize>().ok().filter(|&n| n >= 1);
    }
    first_part.parse::<usize>().ok().filter(|&n| n >= 1)
}

impl VaultWindow {
    fn render_drag_preview(&self, ctx: &egui::Context) {
        let Some(item) = egui::DragAndDrop::payload::<DraggedTreeItem>(ctx)
            .filter(|it| it.source_viewport == self.viewport_id)
        else {
            return;
        };
        let Some(pos) = ctx.input(|i| i.pointer.hover_pos().or_else(|| i.pointer.latest_pos()))
        else {
            return;
        };
        let palette = &self.palette;
        let display_name = if !item.is_dir {
            item.name.strip_suffix(".md").unwrap_or(&item.name)
        } else {
            &item.name
        };
        let icon = if item.is_dir {
            Icon::FolderClosed
        } else if is_pdf_path(&item.path) {
            Icon::Pdf
        } else {
            Icon::File
        };
        egui::Area::new(self.win_id("tree_drag_preview"))
            .order(egui::Order::Tooltip)
            .interactable(false)
            .fixed_pos(pos + Vec2::new(14.0, 12.0))
            .show(ctx, |ui| {
                egui::Frame::new()
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.2, palette.accent))
                    .corner_radius(CornerRadius::same(7))
                    .inner_margin(Margin::symmetric(9, 5))
                    .shadow(palette.popup_shadow())
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            let (ir, _) = ui.allocate_exact_size(Vec2::splat(12.5), Sense::hover());
                            paint_icon(ui.painter(), ir, icon, palette.accent);
                            ui.label(
                                RichText::new(display_name)
                                    .size(12.0)
                                    .color(palette.heading),
                            );
                        });
                    });
            });
    }

    fn insert_snippet_at_cursor(&mut self, snippet: &str) {
        if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
            if let TabContent::Markdown { doc, editor, .. } = &mut tab.content {
                doc.insert_text(snippet);
                editor.need_scroll_to_cursor = true;
                editor.request_focus();
            }
        }
    }

    fn render_fulltext_search_panel(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette.clone();
        let search_frame = egui::Frame::new()
            .fill(palette.bg_input)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(CornerRadius::same(7))
            .inner_margin(Margin::symmetric(8, 5));

        search_frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 5.0;
                let (mr, _) = ui.allocate_exact_size(Vec2::splat(12.5), Sense::hover());
                paint_icon(ui.painter(), mr, Icon::Search, palette.text_muted);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.fulltext_query)
                        .frame(egui::Frame::NONE)
                        .hint_text(
                            RichText::new("搜索全文、公式、代码...")
                                .size(12.0)
                                .color(palette.text_muted),
                        )
                        .font(FontId::proportional(12.0))
                        .desired_width((ui.available_width() - 32.0).max(40.0)),
                );
                if self.fulltext_just_opened {
                    resp.request_focus();
                    self.fulltext_just_opened = false;
                }
                let aa_btn = egui::Button::new(
                    RichText::new("Aa")
                        .size(10.5)
                        .color(if self.fulltext_case_sensitive {
                            palette.accent
                        } else {
                            palette.text_muted
                        }),
                )
                .fill(if self.fulltext_case_sensitive {
                    palette.accent_soft
                } else {
                    Color32::TRANSPARENT
                })
                .stroke(Stroke::NONE)
                .min_size(Vec2::new(22.0, 18.0));
                if ui.add(aa_btn).on_hover_text("区分大小写").clicked() {
                    self.fulltext_case_sensitive = !self.fulltext_case_sensitive;
                    self.fulltext_dirty = true;
                }
            });
        });

        if self.fulltext_dirty
            || self.fulltext_query != self.fulltext_last_query
            || self.fulltext_case_sensitive != self.fulltext_last_case
        {
            self.fulltext_last_query = self.fulltext_query.clone();
            self.fulltext_last_case = self.fulltext_case_sensitive;
            self.fulltext_dirty = false;
            let open_bufs: Vec<(PathBuf, String)> = self
                .tabs
                .iter()
                .filter_map(|t| match &t.content {
                    TabContent::Markdown { doc, .. } if doc.is_dirty() => {
                        Some((t.path.clone(), doc.full_text()))
                    }
                    _ => None,
                })
                .collect();
            self.fulltext_results = self.vault_index.search(
                &self.fulltext_query,
                self.fulltext_case_sensitive,
                &open_bufs,
                60,
                8,
            );
        }

        ui.add_space(6.0);
        let total_hits: usize = self.fulltext_results.iter().map(|f| f.matches.len()).sum();
        ui.horizontal(|ui| {
            let summary = if self.fulltext_query.trim().is_empty() {
                "输入关键词开始全库搜索".to_string()
            } else {
                format!("{} 个文件 · {} 处匹配", self.fulltext_results.len(), total_hits)
            };
            ui.label(RichText::new(summary).size(10.5).color(palette.text_muted));
        });
        ui.add_space(6.0);

        let mut jump_target: Option<(PathBuf, usize, usize)> = None;
        let scroll_h = (ui.available_height() - 10.0).max(40.0);
        egui::ScrollArea::vertical()
            .id_salt("fulltext_search_scroll")
            .max_height(scroll_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 6.0;
                if self.fulltext_query.trim().is_empty() {
                    return;
                }
                if self.fulltext_results.is_empty() {
                    ui.add_space(20.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            RichText::new("未找到匹配内容")
                                .size(12.0)
                                .color(palette.text_muted),
                        );
                    });
                    return;
                }
                for file_res in &self.fulltext_results {
                    egui::Frame::new()
                        .fill(palette.bg_elevated)
                        .stroke(Stroke::new(1.0, palette.border))
                        .corner_radius(CornerRadius::same(7))
                        .inner_margin(Margin::symmetric(8, 6))
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            let hdr = ui.horizontal(|ui| {
                                ui.label(
                                    RichText::new(&file_res.title)
                                        .size(12.0)
                                        .strong()
                                        .color(palette.heading),
                                );
                                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                                    ui.label(
                                        RichText::new(format!("{}", file_res.matches.len().max(1)))
                                            .size(10.0)
                                            .color(palette.accent),
                                    );
                                });
                            });
                            if hdr.response.interact(Sense::click()).clicked() {
                                jump_target = Some((file_res.path.clone(), 0, 0));
                            }
                            for m in &file_res.matches {
                                let (rect, resp) = ui.allocate_exact_size(
                                    Vec2::new(ui.available_width(), 20.0),
                                    Sense::click(),
                                );
                                if resp.hovered() {
                                    ui.painter().rect_filled(
                                        rect,
                                        CornerRadius::same(4),
                                        palette.accent_soft,
                                    );
                                    ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                                }
                                let ltag = format!("{} ", m.line_num);
                                ui.painter().text(
                                    Pos2::new(rect.left() + 4.0, rect.center().y),
                                    Align2::LEFT_CENTER,
                                    &ltag,
                                    FontId::monospace(9.5),
                                    palette.text_muted,
                                );
                                let lx = rect.left() + 28.0;
                                let clip = Rect::from_min_max(
                                    Pos2::new(lx, rect.top()),
                                    Pos2::new(rect.right() - 4.0, rect.bottom()),
                                );
                                let before = m.line_text[..m.match_start_in_line.min(m.line_text.len())].trim_start();
                                let before_trim = if before.chars().count() > 14 {
                                    let skip = before.chars().count() - 14;
                                    let start_b = before.char_indices().nth(skip).map(|(i, _)| i).unwrap_or(0);
                                    format!("…{}", &before[start_b..])
                                } else {
                                    before.to_string()
                                };
                                let matched = &m.line_text[m.match_start_in_line.min(m.line_text.len())..m.match_end_in_line.min(m.line_text.len())];
                                let after = &m.line_text[m.match_end_in_line.min(m.line_text.len())..];
                                let mut job = egui::text::LayoutJob::default();
                                job.append(
                                    &before_trim,
                                    0.0,
                                    egui::text::TextFormat {
                                        font_id: FontId::proportional(11.0),
                                        color: palette.text_secondary,
                                        ..Default::default()
                                    },
                                );
                                job.append(
                                    matched,
                                    0.0,
                                    egui::text::TextFormat {
                                        font_id: FontId::proportional(11.0),
                                        color: palette.heading,
                                        background: palette.warning.gamma_multiply(0.32),
                                        ..Default::default()
                                    },
                                );
                                job.append(
                                    after,
                                    0.0,
                                    egui::text::TextFormat {
                                        font_id: FontId::proportional(11.0),
                                        color: palette.text_secondary,
                                        ..Default::default()
                                    },
                                );
                                let g = ui.fonts_mut(|f| f.layout_job(job));
                                ui.painter()
                                    .with_clip_rect(clip)
                                    .galley(Pos2::new(lx, rect.top() + 3.0), g, palette.text_secondary);
                                if resp.clicked() {
                                    jump_target = Some((file_res.path.clone(), m.byte_start, m.byte_end));
                                }
                            }
                        });
                }
            });

        if let Some((path, s, e)) = jump_target {
            self.open_file_impl(path, false);
            if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                if let TabContent::Markdown { doc, editor, .. } = &mut tab.content {
                    editor.jump_to_range(doc, s, e);
                }
            }
        }
    }

    fn render_find_bar(&mut self, ui: &mut egui::Ui) {
        let palette = self.palette.clone();
        let mut jump_to: Option<(usize, usize)> = None;
        let mut do_replace_one = false;
        let mut do_replace_all = false;
        let mut close = false;

        let active_text = self.tabs.get(self.active_tab_idx).and_then(|t| match &t.content {
            TabContent::Markdown { doc, .. } => Some(doc.full_text()),
            TabContent::Pdf { .. } => None,
        });
        let hits = active_text
            .as_deref()
            .map(|t| find_all_in_text(t, &self.find_query, self.find_case_sensitive))
            .unwrap_or_default();
        if !hits.is_empty() {
            self.find_active_idx %= hits.len();
        } else {
            self.find_active_idx = 0;
        }

        egui::Frame::new()
            .fill(palette.bg_elevated)
            .inner_margin(Margin::symmetric(14, 6))
            .show(ui, |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 5.0;
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 6.0;
                        let toggle_lbl = if self.show_replace_row { "▾" } else { "▸" };
                        let toggle_btn = ui.add(
                            egui::Button::new(
                                RichText::new(toggle_lbl)
                                    .size(11.5)
                                    .color(palette.text_secondary),
                            )
                            .fill(if self.show_replace_row {
                                palette.accent_soft
                            } else {
                                Color32::TRANSPARENT
                            })
                            .stroke(Stroke::NONE)
                            .min_size(Vec2::new(20.0, 22.0)),
                        );
                        if toggle_btn
                            .on_hover_text("切换替换栏 (Cmd+Alt+F)")
                            .clicked()
                        {
                            self.show_replace_row = !self.show_replace_row;
                            if self.show_replace_row {
                                self.replace_just_opened = true;
                            }
                        }

                        let (ir, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                        paint_icon(ui.painter(), ir, Icon::Search, palette.text_muted);

                        let prev_q = self.find_query.clone();
                        let resp = ui.add(
                            egui::TextEdit::singleline(&mut self.find_query)
                                .hint_text("查找当前文档内容...")
                                .font(FontId::proportional(12.5))
                                .desired_width(220.0),
                        );
                        if self.find_just_opened {
                            resp.request_focus();
                            self.find_just_opened = false;
                        }
                        if self.find_query != prev_q {
                            self.find_active_idx = 0;
                            if let Some(txt) = active_text.as_deref() {
                                let new_hits =
                                    find_all_in_text(txt, &self.find_query, self.find_case_sensitive);
                                if let Some(&first) = new_hits.first() {
                                    jump_to = Some(first);
                                }
                            }
                        }

                        let aa = ui.add(
                            egui::Button::new(
                                RichText::new("Aa").size(11.0).color(if self.find_case_sensitive {
                                    palette.accent
                                } else {
                                    palette.text_muted
                                }),
                            )
                            .fill(if self.find_case_sensitive {
                                palette.accent_soft
                            } else {
                                palette.bg_input
                            })
                            .min_size(Vec2::new(26.0, 22.0)),
                        );
                        if aa.on_hover_text("区分大小写").clicked() {
                            self.find_case_sensitive = !self.find_case_sensitive;
                        }

                        let count_lbl = if self.find_query.is_empty() {
                            "".to_string()
                        } else if hits.is_empty() {
                            "无匹配".to_string()
                        } else {
                            format!("{} / {}", self.find_active_idx + 1, hits.len())
                        };
                        ui.label(RichText::new(count_lbl).size(11.0).color(palette.text_muted));

                        let enter_pressed =
                            resp.has_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                        let shift_held = ui.input(|i| i.modifiers.shift);
                        if (ui
                            .add(egui::Button::new("↑").min_size(Vec2::new(24.0, 22.0)))
                            .clicked()
                            || (enter_pressed && shift_held))
                            && !hits.is_empty()
                        {
                            self.find_active_idx =
                                (self.find_active_idx + hits.len() - 1) % hits.len();
                            jump_to = Some(hits[self.find_active_idx]);
                        }
                        if (ui
                            .add(egui::Button::new("↓").min_size(Vec2::new(24.0, 22.0)))
                            .clicked()
                            || (enter_pressed && !shift_held))
                            && !hits.is_empty()
                        {
                            self.find_active_idx = (self.find_active_idx + 1) % hits.len();
                            jump_to = Some(hits[self.find_active_idx]);
                        }
                        if icon_button(
                            ui,
                            Icon::Close,
                            22.0,
                            11.0,
                            false,
                            palette.text_muted,
                            palette.heading,
                            palette.bg_tab_hover,
                            palette.accent_soft,
                            "关闭 (Esc)",
                        )
                        .clicked()
                        {
                            close = true;
                        }
                    });

                    if self.show_replace_row {
                        ui.horizontal(|ui| {
                            ui.spacing_mut().item_spacing.x = 6.0;
                            ui.add_space(39.0);
                            let r_resp = ui.add(
                                egui::TextEdit::singleline(&mut self.replace_query)
                                    .hint_text("替换为...")
                                    .font(FontId::proportional(12.5))
                                    .desired_width(220.0),
                            );
                            if self.replace_just_opened {
                                r_resp.request_focus();
                                self.replace_just_opened = false;
                            }
                            let enter_in_replace =
                                r_resp.has_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                            let can_replace = !self.find_query.is_empty() && !hits.is_empty();
                            if ui
                                .add_enabled(
                                    can_replace,
                                    egui::Button::new(RichText::new("替换").size(11.5))
                                        .min_size(Vec2::new(50.0, 22.0)),
                                )
                                .on_hover_text("替换当前匹配项并跳到下一个 (Enter)")
                                .clicked()
                                || (enter_in_replace && can_replace)
                            {
                                do_replace_one = true;
                            }
                            if ui
                                .add_enabled(
                                    can_replace,
                                    egui::Button::new(RichText::new("全部替换").size(11.5))
                                        .min_size(Vec2::new(66.0, 22.0)),
                                )
                                .on_hover_text("一次撤销即可回退全部替换")
                                .clicked()
                            {
                                do_replace_all = true;
                            }
                        });
                    }
                });
            });
        let r = ui.min_rect();
        ui.painter().line_segment(
            [Pos2::new(r.left(), r.bottom()), Pos2::new(r.right(), r.bottom())],
            Stroke::new(1.0, palette.border_subtle),
        );

        if do_replace_all && !self.find_query.is_empty() {
            let mut replaced_count = 0usize;
            if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                if let TabContent::Markdown { doc, editor, .. } = &mut tab.content {
                    replaced_count = doc.replace_all_matches(
                        &self.find_query,
                        &self.replace_query,
                        self.find_case_sensitive,
                    );
                    editor.reset_layout_cache();
                }
            }
            self.find_active_idx = 0;
            if replaced_count > 0 {
                self.set_toast(format!("已替换 {replaced_count} 处"));
            }
        } else if do_replace_one && !self.find_query.is_empty() && !hits.is_empty() {
            let (s, e) = hits[self.find_active_idx % hits.len()];
            let repl_len = self.replace_query.len();
            if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                if let TabContent::Markdown { doc, editor, .. } = &mut tab.content {
                    doc.replace_range(s, e, &self.replace_query);
                    let updated = doc.full_text();
                    let next_hits =
                        find_all_in_text(&updated, &self.find_query, self.find_case_sensitive);
                    if !next_hits.is_empty() {
                        let next_idx = next_hits
                            .iter()
                            .position(|&(hs, _)| hs >= s + repl_len)
                            .unwrap_or(0);
                        self.find_active_idx = next_idx;
                        let (ns, ne) = next_hits[next_idx];
                        editor.jump_to_range(doc, ns, ne);
                    } else {
                        self.find_active_idx = 0;
                    }
                }
            }
        } else if let Some((s, e)) = jump_to {
            if let Some(tab) = self.tabs.get_mut(self.active_tab_idx) {
                if let TabContent::Markdown { doc, editor, .. } = &mut tab.content {
                    editor.jump_to_range(doc, s, e);
                }
            }
        }
        if close {
            self.show_find_bar = false;
            self.focus_active_editor();
        }
    }

    fn render_export_pdf_modal(&mut self, ctx: &egui::Context) {
        if !self.show_export_pdf_modal {
            return;
        }
        let palette = self.palette.clone();
        let mut open = true;
        let mut do_export = false;
        let default_title = self
            .tabs
            .get(self.active_tab_idx)
            .map(|t| t.title.clone())
            .unwrap_or_else(|| "未命名笔记".to_string());

        egui::Window::new("导出为 PDF")
            .id(self.win_id("export_pdf_modal"))
            .open(&mut open)
            .resizable(false)
            .collapsible(false)
            .fixed_size(Vec2::new(470.0, 280.0))
            .anchor(Align2::CENTER_CENTER, Vec2::ZERO)
            .frame(
                egui::Frame::new()
                    .fill(palette.bg_elevated)
                    .stroke(Stroke::new(1.0, palette.border_strong))
                    .corner_radius(CornerRadius::same(12))
                    .inner_margin(Margin::same(18))
                    .shadow(palette.popup_shadow()),
            )
            .show(ctx, |ui| {
                ui.label(
                    RichText::new(format!("导出文档：{default_title}.pdf"))
                        .size(13.0)
                        .strong()
                        .color(palette.heading),
                );
                ui.add_space(4.0);
                ui.label(
                    RichText::new("纯原生矢量 PDF 渲染 · 自动包含 LaTeX 公式与宏、表格、Callout、Mermaid、代码高亮与嵌入图片/PDF。")
                        .size(11.0)
                        .color(palette.text_secondary),
                );
                ui.add_space(12.0);

                egui::Grid::new("export_pdf_grid")
                    .num_columns(2)
                    .spacing([14.0, 10.0])
                    .show(ui, |ui| {
                        ui.label(RichText::new("纸张尺寸").size(12.0).color(palette.text_secondary));
                        ui.horizontal(|ui| {
                            for p in [PdfPaperSize::A4, PdfPaperSize::Letter] {
                                let act = self.export_pdf_paper == p;
                                if ui.selectable_label(act, p.label()).clicked() {
                                    self.export_pdf_paper = p;
                                }
                            }
                        });
                        ui.end_row();

                        ui.label(RichText::new("正文字体").size(12.0).color(palette.text_secondary));
                        ui.horizontal(|ui| {
                            for f in [PdfFontStyle::Sans, PdfFontStyle::Serif] {
                                let act = self.export_pdf_font == f;
                                if ui.selectable_label(act, f.label()).clicked() {
                                    self.export_pdf_font = f;
                                }
                            }
                        });
                        ui.end_row();
                    });

                ui.add_space(10.0);
                ui.checkbox(&mut self.export_pdf_hf, "显示页眉与页码");
                ui.checkbox(&mut self.export_pdf_open_after, "导出完成后在 Obsidian-RS 中打开");

                ui.add_space(14.0);
                ui.horizontal(|ui| {
                    let exp_btn = egui::Button::new(
                        RichText::new("选择位置并导出...")
                            .size(12.5)
                            .strong()
                            .color(palette.accent_fg),
                    )
                    .fill(palette.accent)
                    .stroke(Stroke::NONE)
                    .corner_radius(CornerRadius::same(7))
                    .min_size(Vec2::new(142.0, 32.0));
                    if ui.add(exp_btn).clicked() {
                        do_export = true;
                    }
                    if ui
                        .add(egui::Button::new("取消").min_size(Vec2::new(66.0, 32.0)))
                        .clicked()
                    {
                        self.show_export_pdf_modal = false;
                        self.focus_active_editor();
                    }
                });
            });

        if do_export {
            self.show_export_pdf_modal = false;
            if let Some(out_path) = rfd::FileDialog::new()
                .set_title("导出 Markdown 为 PDF")
                .set_file_name(format!("{default_title}.pdf"))
                .add_filter("PDF 文档", &["pdf"])
                .save_file()
            {
                let res = self.tabs.get(self.active_tab_idx).and_then(|tab| {
                    if let TabContent::Markdown { doc, .. } = &tab.content {
                        let opts = PdfExportOptions {
                            paper_size: self.export_pdf_paper,
                            font_style: self.export_pdf_font,
                            base_font_size: 10.5,
                            include_header_footer: self.export_pdf_hf,
                            doc_title: tab.title.clone(),
                        };
                        Some(export_markdown_to_pdf(
                            doc,
                            Some(&tab.path),
                            self.vault_root.as_deref(),
                            &self.vault_macros,
                            &out_path,
                            &opts,
                        ))
                    } else {
                        None
                    }
                });
                match res {
                    Some(Ok(r)) => {
                        self.set_toast(format!(
                            "已导出 PDF（{} 页）: {}",
                            r.pages,
                            out_path.file_name().and_then(|s| s.to_str()).unwrap_or("output.pdf")
                        ));
                        if self.export_pdf_open_after {
                            self.open_file(r.output_path);
                        }
                    }
                    Some(Err(e)) => self.set_toast(format!("PDF 导出失败: {e}")),
                    None => self.set_toast("当前标签页不是 Markdown 文档"),
                }
            }
        } else if !open {
            self.show_export_pdf_modal = false;
            self.focus_active_editor();
        }
    }
}

fn rewrite_moved_path(path: &Path, old_prefix: &Path, new_prefix: &Path) -> Option<PathBuf> {
    let rel = path.strip_prefix(old_prefix).ok()?;
    if rel.as_os_str().is_empty() {
        Some(new_prefix.to_path_buf())
    } else {
        Some(new_prefix.join(rel))
    }
}

fn rewrite_path_map<T>(map: &mut HashMap<PathBuf, T>, old_prefix: &Path, new_prefix: &Path) {
    let keys: Vec<PathBuf> = map
        .keys()
        .filter(|k| k.starts_with(old_prefix))
        .cloned()
        .collect();
    for old_key in keys {
        if let (Some(val), Some(new_key)) = (
            map.remove(&old_key),
            rewrite_moved_path(&old_key, old_prefix, new_prefix),
        ) {
            map.insert(new_key, val);
        }
    }
}

fn target_dir_label(target_dir: &Path, vault_root: Option<&Path>) -> String {
    if vault_root == Some(target_dir) {
        "根目录".to_string()
    } else {
        target_dir
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("文件夹")
            .to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_moved_file_and_folder_reading_positions() {
        let mut map: HashMap<PathBuf, MarkdownReadingState> = HashMap::new();
        map.insert(
            PathBuf::from("/vault/a/note.md"),
            MarkdownReadingState {
                top_line: 12,
                block_frac: 0.4,
                scroll_y: 300.0,
                cursor_byte: 88,
            },
        );
        map.insert(
            PathBuf::from("/vault/a/sub/deep.md"),
            MarkdownReadingState {
                top_line: 40,
                block_frac: 0.2,
                scroll_y: 900.0,
                cursor_byte: 256,
            },
        );
        map.insert(
            PathBuf::from("/vault/other.md"),
            MarkdownReadingState {
                top_line: 3,
                block_frac: 0.0,
                scroll_y: 50.0,
                cursor_byte: 10,
            },
        );

        rewrite_path_map(
            &mut map,
            Path::new("/vault/a"),
            Path::new("/vault/b/a"),
        );

        assert!(!map.contains_key(Path::new("/vault/a/note.md")));
        assert!(!map.contains_key(Path::new("/vault/a/sub/deep.md")));
        assert_eq!(map[Path::new("/vault/b/a/note.md")].top_line, 12);
        assert_eq!(map[Path::new("/vault/b/a/sub/deep.md")].top_line, 40);
        assert_eq!(map[Path::new("/vault/other.md")].top_line, 3);
        assert_eq!(
            target_dir_label(Path::new("/vault"), Some(Path::new("/vault"))),
            "根目录"
        );
        assert_eq!(
            target_dir_label(Path::new("/vault/docs"), Some(Path::new("/vault"))),
            "docs"
        );
    }

    #[test]
    fn resolves_initial_vaults_and_titles() {
        let dir = std::env::temp_dir().join(format!("obsidian_rs_mv_{}", std::process::id()));
        let va = dir.join("Alpha");
        let vb = dir.join("Beta");
        let missing = dir.join("Missing");
        let _ = std::fs::create_dir_all(&va);
        let _ = std::fs::create_dir_all(&vb);
        let va_canon = std::fs::canonicalize(&va).unwrap_or_else(|_| va.clone());
        let vb_canon = std::fs::canonicalize(&vb).unwrap_or_else(|_| vb.clone());

        let mut cfg = AppConfig::default();
        cfg.open_vaults = vec![va.clone(), missing, va.clone(), vb.clone()];
        assert_eq!(
            resolve_initial_vaults(None, &cfg),
            vec![va_canon.clone(), vb_canon.clone()]
        );
        assert_eq!(
            resolve_initial_vaults(Some(vb.clone()), &cfg),
            vec![vb.clone()]
        );

        cfg.open_vaults.clear();
        cfg.vault_path = Some(va.clone());
        assert_eq!(resolve_initial_vaults(None, &cfg), vec![va_canon]);
        assert_eq!(vault_window_title(&vb), "Beta — Obsidian-RS");

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn closing_viewport_preserves_remaining_or_last_vault() {
        let mut s = SharedAppState {
            config: AppConfig::default(),
            available_fonts: Vec::new(),
            loaded_fonts: HashSet::new(),
            open_vault_map: vec![
                (ViewportId::ROOT, PathBuf::from("/vault/a")),
                (ViewportId::from_hash_of("v1"), PathBuf::from("/vault/b")),
            ],
            open_requests: Vec::new(),
            focus_requests: Vec::new(),
            closed_viewports: Vec::new(),
            last_focused_viewport: None,
            settings_rev: 0,
        };
        let v1 = ViewportId::from_hash_of("v1");
        assert_eq!(s.find_viewport_for_vault(Path::new("/vault/b")), Some(v1));

        s.remove_viewport(ViewportId::ROOT, Some(PathBuf::from("/vault/a")));
        assert_eq!(s.config.open_vaults, vec![PathBuf::from("/vault/b")]);
        assert_eq!(s.config.vault_path, Some(PathBuf::from("/vault/b")));

        s.remove_viewport(v1, Some(PathBuf::from("/vault/b")));
        assert!(s.open_vault_map.is_empty());
        assert_eq!(s.config.open_vaults, vec![PathBuf::from("/vault/b")]);
        assert_eq!(s.config.vault_path, Some(PathBuf::from("/vault/b")));
    }

    #[test]
    fn classifies_cli_args_and_matches_deepest_vault() {
        let dir = std::env::temp_dir().join(format!("obsidian_rs_cli_{}", std::process::id()));
        let outer = dir.join("vault");
        let inner = outer.join("subvault");
        let file = inner.join("README.md");
        let _ = std::fs::create_dir_all(&inner);
        std::fs::write(&file, "# hi\n").unwrap();

        let args = vec![
            "--flag".to_string(),
            outer.to_string_lossy().into_owned(),
            file.to_string_lossy().into_owned(),
            dir.join("missing.md").to_string_lossy().into_owned(),
            dir.join("new-vault").to_string_lossy().into_owned(),
        ];
        let (vaults, files) = classify_cli_args(&args);
        assert_eq!(vaults, vec![outer.clone(), dir.join("new-vault")]);
        assert_eq!(files, vec![file.clone(), dir.join("missing.md")]);

        let v_inner = ViewportId::from_hash_of("inner");
        let mapping = [
            (ViewportId::ROOT, outer.as_path()),
            (v_inner, inner.as_path()),
        ];
        assert_eq!(find_best_vault_viewport(mapping, &file), Some(v_inner));
        assert_eq!(
            find_best_vault_viewport(mapping, &outer.join("top.md")),
            Some(ViewportId::ROOT)
        );
        assert_eq!(
            find_best_vault_viewport(mapping, Path::new("/tmp/outside.md")),
            None
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
