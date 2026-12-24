use std::collections::HashSet;
use std::path::{Path, PathBuf};

use egui::{Align2, CornerRadius, FontId, Pos2, Rect, Sense, Stroke, StrokeKind, Vec2};

use crate::icons::{icon_button, paint_icon, Icon};
use crate::theme::ThemePalette;

#[derive(Debug, Clone)]
pub struct TreeNode {
    pub path: PathBuf,
    pub name: String,
    pub is_dir: bool,
    pub children: Vec<TreeNode>,
}

pub struct FileTree {
    pub root: Option<PathBuf>,
    pub nodes: Vec<TreeNode>,
    pub expanded: HashSet<PathBuf>,
    pub filter: String,
    pub rename_target: Option<PathBuf>,
    pub rename_buf: String,
    rename_just_started: bool,
    pub new_item_parent: Option<(PathBuf, bool)>, // (parent_dir, is_dir)
    pub new_item_buf: String,
    new_item_just_started: bool,
}

#[derive(Debug, Clone)]
pub enum TreeAction {
    OpenFile(PathBuf),
    CreateFile(PathBuf),
    CreateFolder(PathBuf),
    Rename { old: PathBuf, new: PathBuf },
    Delete(PathBuf),
    RevealInFinder(PathBuf),
    OpenVaultPicker,
    OpenMacrosEditor,
}

impl Default for FileTree {
    fn default() -> Self {
        Self::new()
    }
}

impl FileTree {
    pub fn new() -> Self {
        Self {
            root: None,
            nodes: Vec::new(),
            expanded: HashSet::new(),
            filter: String::new(),
            rename_target: None,
            rename_buf: String::new(),
            rename_just_started: false,
            new_item_parent: None,
            new_item_buf: String::new(),
            new_item_just_started: false,
        }
    }

    pub fn set_root(&mut self, root: PathBuf) {
        self.root = Some(root.clone());
        self.expanded.clear();
        self.expanded.insert(root);
        self.refresh();
    }

    pub fn refresh(&mut self) {
        let Some(root) = self.root.clone() else {
            self.nodes.clear();
            return;
        };
        self.nodes = read_dir_recursive(&root, 0, 12);
    }

    pub fn collapse_all(&mut self) {
        let root = self.root.clone();
        self.expanded.clear();
        if let Some(r) = root {
            self.expanded.insert(r);
        }
    }

    pub fn all_markdown_files(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        collect_md_files(&self.nodes, &mut out);
        out
    }

    pub fn all_vault_files(&self) -> Vec<PathBuf> {
        let mut out = Vec::new();
        collect_all_files(&self.nodes, &mut out);
        out
    }

    pub fn file_count(&self) -> usize {
        count_files(&self.nodes)
    }

    pub fn resolve_wikilink(&self, target: &str) -> Option<PathBuf> {
        let target_clean = target.split('#').next().unwrap_or(target).trim();
        if target_clean.is_empty() {
            return None;
        }
        let target_lower = target_clean.to_lowercase();
        let target_md = format!("{target_lower}.md");
        let files = self.all_vault_files();
        files.into_iter().find(|p| {
            let name = p
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_lowercase();
            let stem = p
                .file_stem()
                .and_then(|n| n.to_str())
                .unwrap_or("")
                .to_lowercase();
            name == target_lower || name == target_md || stem == target_lower
        })
    }

    pub fn start_new_file(&mut self, parent: PathBuf) {
        self.expanded.insert(parent.clone());
        self.new_item_parent = Some((parent, false));
        self.new_item_buf = "未命名笔记.md".to_string();
        self.new_item_just_started = true;
    }

    pub fn start_new_folder(&mut self, parent: PathBuf) {
        self.expanded.insert(parent.clone());
        self.new_item_parent = Some((parent, true));
        self.new_item_buf = "新建文件夹".to_string();
        self.new_item_just_started = true;
    }

    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        palette: &ThemePalette,
        active_file: Option<&Path>,
        dirty_files: &HashSet<PathBuf>,
        macro_count: usize,
    ) -> Vec<TreeAction> {
        let mut actions = Vec::new();

        // Vault header
        ui.horizontal(|ui| {
            let avail_w = ui.available_width();
            let actions_w = 88.0;
            let name_w = (avail_w - actions_w).max(40.0);
            let vault_name = self
                .root
                .as_ref()
                .and_then(|p| p.file_name())
                .and_then(|n| n.to_str())
                .unwrap_or("未打开仓库");

            ui.allocate_ui_with_layout(
                Vec2::new(name_w, 26.0),
                egui::Layout::left_to_right(egui::Align::Center),
                |ui| {
                    ui.set_clip_rect(ui.max_rect());
                    ui.spacing_mut().item_spacing.x = 6.0;
                    let (icon_rect, _) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::hover());
                    paint_icon(ui.painter(), icon_rect, Icon::Vault, palette.text_secondary);
                    ui.add(
                        egui::Label::new(
                            egui::RichText::new(vault_name)
                                .strong()
                                .size(13.0)
                                .color(palette.text_primary),
                        )
                        .truncate(),
                    );
                },
            );

            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 2.0;
                if let Some(root) = self.root.clone() {
                    if icon_button(
                        ui,
                        Icon::CollapseAll,
                        24.0,
                        13.5,
                        false,
                        palette.text_muted,
                        palette.accent,
                        palette.bg_tab_hover,
                        palette.accent_soft,
                        "折叠全部文件夹",
                    )
                    .clicked()
                    {
                        self.collapse_all();
                    }
                    if icon_button(
                        ui,
                        Icon::NewFolder,
                        24.0,
                        14.0,
                        false,
                        palette.text_muted,
                        palette.accent,
                        palette.bg_tab_hover,
                        palette.accent_soft,
                        "新建文件夹",
                    )
                    .clicked()
                    {
                        self.start_new_folder(root.clone());
                    }
                    if icon_button(
                        ui,
                        Icon::NewNote,
                        24.0,
                        14.0,
                        false,
                        palette.text_muted,
                        palette.accent,
                        palette.bg_tab_hover,
                        palette.accent_soft,
                        "新建笔记 (Cmd+N)",
                    )
                    .clicked()
                    {
                        self.start_new_file(root);
                    }
                } else if icon_button(
                    ui,
                    Icon::FolderOpen,
                    24.0,
                    14.0,
                    false,
                    palette.text_secondary,
                    palette.accent,
                    palette.bg_tab_hover,
                    palette.accent_soft,
                    "打开仓库文件夹 (Cmd+O)",
                )
                .clicked()
                {
                    actions.push(TreeAction::OpenVaultPicker);
                }
            });
        });

        ui.add_space(6.0);

        // Sleek pill search/filter input
        let search_frame = egui::Frame::new()
            .fill(palette.bg_input)
            .stroke(Stroke::new(1.0, palette.border))
            .corner_radius(CornerRadius::same(8))
            .inner_margin(egui::Margin::symmetric(8, 5));

        search_frame.show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (mag_rect, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
                paint_icon(ui.painter(), mag_rect, Icon::Search, palette.text_muted);

                let clear_space = if self.filter.is_empty() { 0.0 } else { 18.0 };
                let edit = egui::TextEdit::singleline(&mut self.filter)
                    .frame(egui::Frame::NONE)
                    .hint_text(
                        egui::RichText::new("筛选笔记...")
                            .size(12.5)
                            .color(palette.text_muted),
                    )
                    .font(FontId::proportional(12.5))
                    .desired_width((ui.available_width() - clear_space).max(30.0));
                ui.add(edit);

                if !self.filter.is_empty() {
                    let (cr, cresp) = ui.allocate_exact_size(Vec2::splat(14.0), Sense::click());
                    paint_icon(
                        ui.painter(),
                        cr,
                        Icon::Close,
                        if cresp.hovered() {
                            palette.text_primary
                        } else {
                            palette.text_muted
                        },
                    );
                    if cresp.hovered() {
                        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
                    }
                    if cresp.clicked() {
                        self.filter.clear();
                    }
                }
            });
        });

        ui.add_space(8.0);

        // Section label row
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new("文档")
                    .size(10.5)
                    .strong()
                    .color(palette.text_muted),
            );
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let count = self.file_count();
                ui.label(
                    egui::RichText::new(format!("{count} 篇"))
                        .size(10.5)
                        .color(palette.text_muted),
                );
            });
        });

        ui.add_space(4.0);

        // Inline creation input at root
        if let Some((parent, is_dir)) = self.new_item_parent.clone() {
            if Some(&parent) == self.root.as_ref() {
                if let Some(act) = self.render_new_item_input(ui, &parent, is_dir, 0, palette) {
                    actions.push(act);
                }
            }
        }

        // Scrollable tree
        let scroll_h = (ui.available_height() - 48.0).max(40.0);
        egui::ScrollArea::vertical()
            .id_salt("file_tree_scroll")
            .max_height(scroll_h)
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.spacing_mut().item_spacing.y = 2.0;
                if self.nodes.is_empty() {
                    ui.add_space(24.0);
                    ui.vertical_centered(|ui| {
                        ui.label(
                            egui::RichText::new("暂无 Markdown 笔记")
                                .size(12.5)
                                .color(palette.text_muted),
                        );
                    });
                } else {
                    let filter_lower = self.filter.trim().to_lowercase();
                    let nodes_snapshot = self.nodes.clone();
                    for node in &nodes_snapshot {
                        self.render_node(
                            ui,
                            node,
                            0,
                            &filter_lower,
                            palette,
                            active_file,
                            dirty_files,
                            &mut actions,
                        );
                    }
                }
            });

        // Bottom macros card
        ui.with_layout(egui::Layout::bottom_up(egui::Align::Min), |ui| {
            ui.add_space(2.0);
            let card_w = ui.available_width();
            let (rect, resp) = ui.allocate_exact_size(Vec2::new(card_w, 34.0), Sense::click());
            let bg = if resp.hovered() {
                palette.bg_tab_hover
            } else {
                palette.bg_elevated
            };
            let stroke = if resp.hovered() {
                palette.border_strong
            } else {
                palette.border
            };
            ui.painter().rect_filled(rect, CornerRadius::same(8), bg);
            ui.painter().rect_stroke(
                rect,
                CornerRadius::same(8),
                Stroke::new(1.0, stroke),
                StrokeKind::Inside,
            );
            let icon_rect = Rect::from_center_size(
                Pos2::new(rect.left() + 16.0, rect.center().y),
                Vec2::splat(14.0),
            );
            paint_icon(ui.painter(), icon_rect, Icon::Sigma, palette.accent);

            ui.painter().text(
                Pos2::new(rect.left() + 30.0, rect.center().y),
                Align2::LEFT_CENTER,
                "LaTeX 自定义宏",
                FontId::proportional(12.0),
                palette.text_secondary,
            );

            // Count badge pill
            let badge_txt = format!("{macro_count}");
            let badge_w = (badge_txt.len() as f32 * 7.0 + 12.0).max(24.0);
            let badge_rect = Rect::from_center_size(
                Pos2::new(rect.right() - badge_w * 0.5 - 8.0, rect.center().y),
                Vec2::new(badge_w, 18.0),
            );
            ui.painter()
                .rect_filled(badge_rect, CornerRadius::same(9), palette.accent_soft);
            ui.painter().text(
                badge_rect.center(),
                Align2::CENTER_CENTER,
                badge_txt,
                FontId::proportional(10.5),
                palette.accent,
            );

            if resp.hovered() {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if resp.clicked() {
                actions.push(TreeAction::OpenMacrosEditor);
            }
        });

        actions
    }

    fn render_new_item_input(
        &mut self,
        ui: &mut egui::Ui,
        parent: &Path,
        is_dir: bool,
        depth: usize,
        palette: &ThemePalette,
    ) -> Option<TreeAction> {
        let mut action = None;
        let mut cancel = false;
        let mut commit = false;

        ui.horizontal(|ui| {
            ui.add_space(depth as f32 * 14.0 + 6.0);
            let (ir, _) = ui.allocate_exact_size(Vec2::splat(13.0), Sense::hover());
            paint_icon(
                ui.painter(),
                ir,
                if is_dir {
                    Icon::FolderClosed
                } else {
                    Icon::File
                },
                palette.accent,
            );
            let resp = ui.add(
                egui::TextEdit::singleline(&mut self.new_item_buf)
                    .font(FontId::proportional(12.5))
                    .desired_width((ui.available_width() - 4.0).max(60.0)),
            );
            if self.new_item_just_started {
                resp.request_focus();
                self.new_item_just_started = false;
            } else if ui.input(|i| i.key_pressed(egui::Key::Escape)) {
                cancel = true;
            } else if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                commit = true;
            } else if resp.lost_focus() {
                commit = true;
            }
        });

        if commit {
            let mut name = self.new_item_buf.trim().to_string();
            if !name.is_empty() {
                if !is_dir && !name.contains('.') {
                    name.push_str(".md");
                }
                let target = parent.join(name);
                action = Some(if is_dir {
                    TreeAction::CreateFolder(target)
                } else {
                    TreeAction::CreateFile(target)
                });
            }
            cancel = true;
        }
        if cancel {
            self.new_item_parent = None;
            self.new_item_buf.clear();
            self.new_item_just_started = false;
        }
        action
    }

    #[allow(clippy::too_many_arguments)]
    fn render_node(
        &mut self,
        ui: &mut egui::Ui,
        node: &TreeNode,
        depth: usize,
        filter_lower: &str,
        palette: &ThemePalette,
        active_file: Option<&Path>,
        dirty_files: &HashSet<PathBuf>,
        actions: &mut Vec<TreeAction>,
    ) {
        if !filter_lower.is_empty() && !node_matches_filter(node, filter_lower) {
            return;
        }

        let is_active = active_file == Some(node.path.as_path());
        let is_dirty = dirty_files.contains(&node.path);
        let is_expanded = !filter_lower.is_empty() || self.expanded.contains(&node.path);

        // Inline rename mode
        if self.rename_target.as_ref() == Some(&node.path) {
            let mut commit = false;
            let mut cancel = false;
            ui.horizontal(|ui| {
                ui.add_space(depth as f32 * 14.0 + 8.0);
                let resp = ui.add(
                    egui::TextEdit::singleline(&mut self.rename_buf)
                        .font(FontId::proportional(12.5))
                        .desired_width((ui.available_width() - 6.0).max(60.0)),
                );
                if self.rename_just_started {
                    resp.request_focus();
                    self.rename_just_started = false;
                } else if ui.input(|i| i.key_pressed(egui::Key::Enter)) {
                    commit = true;
                } else if ui.input(|i| i.key_pressed(egui::Key::Escape)) || resp.lost_focus() {
                    cancel = true;
                }
            });
            if commit {
                let new_name = self.rename_buf.trim().to_string();
                if !new_name.is_empty() && new_name != node.name {
                    if let Some(parent) = node.path.parent() {
                        actions.push(TreeAction::Rename {
                            old: node.path.clone(),
                            new: parent.join(new_name),
                        });
                    }
                }
                self.rename_target = None;
            } else if cancel {
                self.rename_target = None;
            }
            return;
        }

        let row_height = 28.0;
        let full_width = ui.available_width();
        let (rect, response) =
            ui.allocate_exact_size(Vec2::new(full_width, row_height), Sense::click());

        let painter = ui.painter();

        // Subtle vertical indent guides for nested items
        for d in 0..depth {
            let gx = rect.min.x + 12.0 + d as f32 * 14.0;
            painter.line_segment(
                [Pos2::new(gx, rect.top()), Pos2::new(gx, rect.bottom())],
                Stroke::new(1.0, palette.border_subtle),
            );
        }

        if is_active {
            painter.rect_filled(rect, CornerRadius::same(6), palette.accent_soft);
        } else if response.hovered() {
            painter.rect_filled(rect, CornerRadius::same(6), palette.bg_tab_hover);
        }

        let indent_x = rect.min.x + 10.0 + depth as f32 * 14.0;

        if node.is_dir {
            let chev_rect = Rect::from_center_size(
                Pos2::new(indent_x + 4.0, rect.center().y),
                Vec2::splat(10.0),
            );
            paint_icon(
                painter,
                chev_rect,
                if is_expanded {
                    Icon::ChevronDown
                } else {
                    Icon::ChevronRight
                },
                palette.text_muted,
            );
            let folder_rect = Rect::from_center_size(
                Pos2::new(indent_x + 18.0, rect.center().y),
                Vec2::splat(13.0),
            );
            paint_icon(
                painter,
                folder_rect,
                if is_expanded {
                    Icon::FolderOpen
                } else {
                    Icon::FolderClosed
                },
                if response.hovered() {
                    palette.accent
                } else {
                    palette.text_secondary
                },
            );
        } else {
            let is_pdf = node.name.to_lowercase().ends_with(".pdf");
            let file_rect = Rect::from_center_size(
                Pos2::new(indent_x + 12.0, rect.center().y),
                Vec2::splat(12.5),
            );
            paint_icon(
                painter,
                file_rect,
                if is_pdf { Icon::Pdf } else { Icon::File },
                if is_active {
                    palette.accent
                } else {
                    palette.text_muted
                },
            );
        }

        let is_pdf = !node.is_dir && node.name.to_lowercase().ends_with(".pdf");
        let display_name = if !node.is_dir {
            node.name.strip_suffix(".md").unwrap_or(&node.name)
        } else {
            &node.name
        };

        let text_color = if is_active {
            palette.heading
        } else if node.is_dir {
            palette.text_secondary
        } else {
            palette.text_primary
        };

        let label_left = if node.is_dir {
            indent_x + 30.0
        } else {
            indent_x + 24.0
        };
        let label_right = if is_dirty {
            rect.max.x - 18.0
        } else if is_pdf {
            rect.max.x - 36.0
        } else {
            rect.max.x - 8.0
        };
        let max_label_w = (label_right - label_left).max(20.0);

        let clipped = painter.with_clip_rect(Rect::from_min_max(
            Pos2::new(label_left, rect.top()),
            Pos2::new(label_left + max_label_w, rect.bottom()),
        ));
        clipped.text(
            Pos2::new(label_left, rect.center().y),
            Align2::LEFT_CENTER,
            display_name,
            FontId::proportional(13.0),
            text_color,
        );

        if is_pdf {
            let badge = Rect::from_center_size(
                Pos2::new(rect.max.x - 18.0, rect.center().y),
                Vec2::new(26.0, 15.0),
            );
            painter.rect_filled(badge, CornerRadius::same(4), palette.bg_input);
            painter.rect_stroke(
                badge,
                CornerRadius::same(4),
                Stroke::new(1.0, palette.border),
                StrokeKind::Inside,
            );
            painter.text(
                badge.center(),
                Align2::CENTER_CENTER,
                "PDF",
                FontId::monospace(8.5),
                palette.text_muted,
            );
        }

        if is_dirty {
            painter.circle_filled(
                Pos2::new(rect.max.x - 10.0, rect.center().y),
                3.2,
                palette.warning,
            );
        }

        if response.hovered() {
            ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
        }

        if response.clicked() {
            if node.is_dir {
                if self.expanded.contains(&node.path) {
                    self.expanded.remove(&node.path);
                } else {
                    self.expanded.insert(node.path.clone());
                }
            } else {
                actions.push(TreeAction::OpenFile(node.path.clone()));
            }
        }

        response.context_menu(|ui| {
            if node.is_dir {
                if ui.button("新建笔记").clicked() {
                    self.start_new_file(node.path.clone());
                    ui.close();
                }
                if ui.button("新建文件夹").clicked() {
                    self.start_new_folder(node.path.clone());
                    ui.close();
                }
                ui.separator();
            }
            if ui.button("重命名").clicked() {
                self.rename_target = Some(node.path.clone());
                self.rename_buf = node.name.clone();
                self.rename_just_started = true;
                ui.close();
            }
            if ui.button("在访达中显示").clicked() {
                actions.push(TreeAction::RevealInFinder(node.path.clone()));
                ui.close();
            }
            ui.separator();
            if ui
                .button(egui::RichText::new("删除").color(palette.danger))
                .clicked()
            {
                actions.push(TreeAction::Delete(node.path.clone()));
                ui.close();
            }
        });

        if node.is_dir && is_expanded {
            if let Some((parent, is_dir)) = self.new_item_parent.clone() {
                if parent == node.path {
                    if let Some(act) =
                        self.render_new_item_input(ui, &parent, is_dir, depth + 1, palette)
                    {
                        actions.push(act);
                    }
                }
            }
            for child in &node.children {
                self.render_node(
                    ui,
                    child,
                    depth + 1,
                    filter_lower,
                    palette,
                    active_file,
                    dirty_files,
                    actions,
                );
            }
        }
    }
}

fn read_dir_recursive(dir: &Path, depth: usize, max_depth: usize) -> Vec<TreeNode> {
    if depth > max_depth {
        return Vec::new();
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut dirs = Vec::new();
    let mut files = Vec::new();

    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "node_modules" || name == "target" {
            continue;
        }
        let is_dir = path.is_dir();
        if is_dir {
            let children = read_dir_recursive(&path, depth + 1, max_depth);
            dirs.push(TreeNode {
                path,
                name,
                is_dir: true,
                children,
            });
        } else {
            let lower = name.to_lowercase();
            if lower.ends_with(".md")
                || lower.ends_with(".markdown")
                || lower.ends_with(".txt")
                || lower.ends_with(".tex")
                || lower.ends_with(".pdf")
                || lower.ends_with(".png")
                || lower.ends_with(".jpg")
                || lower.ends_with(".jpeg")
                || lower.ends_with(".webp")
                || lower.ends_with(".gif")
                || lower.ends_with(".bmp")
                || lower.ends_with(".tif")
                || lower.ends_with(".tiff")
                || lower.ends_with(".heic")
            {
                files.push(TreeNode {
                    path,
                    name,
                    is_dir: false,
                    children: Vec::new(),
                });
            }
        }
    }

    dirs.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    files.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    dirs.extend(files);
    dirs
}

fn node_matches_filter(node: &TreeNode, filter_lower: &str) -> bool {
    if node.name.to_lowercase().contains(filter_lower) {
        return true;
    }
    node.children
        .iter()
        .any(|c| node_matches_filter(c, filter_lower))
}

fn collect_md_files(nodes: &[TreeNode], out: &mut Vec<PathBuf>) {
    for node in nodes {
        if node.is_dir {
            collect_md_files(&node.children, out);
        } else if !node.name.to_lowercase().ends_with(".pdf") {
            out.push(node.path.clone());
        }
    }
}

fn collect_all_files(nodes: &[TreeNode], out: &mut Vec<PathBuf>) {
    for node in nodes {
        if node.is_dir {
            collect_all_files(&node.children, out);
        } else {
            out.push(node.path.clone());
        }
    }
}

fn count_files(nodes: &[TreeNode]) -> usize {
    nodes
        .iter()
        .map(|n| if n.is_dir { count_files(&n.children) } else { 1 })
        .sum()
}
