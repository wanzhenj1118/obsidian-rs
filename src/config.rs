use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct PdfReadingState {
    /// 0-based page index at the top of the viewport.
    pub page: usize,
    /// Normalized vertical offset within `page` in `[0.0, 1.0)`.
    pub page_frac: f32,
    /// Manual zoom factor when `fit_width == false`.
    pub zoom: f32,
    /// Whether pages automatically fit the viewport width.
    pub fit_width: bool,
    /// Optional dark-mode paper inversion for night reading.
    pub dark_invert: bool,
}

impl Default for PdfReadingState {
    fn default() -> Self {
        Self {
            page: 0,
            page_frac: 0.0,
            zoom: 1.0,
            fit_width: true,
            dark_invert: false,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct MarkdownReadingState {
    /// 0-based line index at the start of the top visible block.
    pub top_line: usize,
    /// Normalized vertical offset within that block in `[0.0, 1.0)`.
    pub block_frac: f32,
    /// Last scroll offset in logical points (used before first layout frame).
    pub scroll_y: f32,
    /// Last cursor byte position in the document.
    pub cursor_byte: usize,
}

impl Default for MarkdownReadingState {
    fn default() -> Self {
        Self {
            top_line: 0,
            block_frac: 0.0,
            scroll_y: 0.0,
            cursor_byte: 0,
        }
    }
}

impl MarkdownReadingState {
    pub fn is_initial(&self) -> bool {
        self.top_line == 0
            && self.block_frac <= 0.001
            && self.scroll_y <= 1.0
            && self.cursor_byte == 0
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub vault_path: Option<PathBuf>,
    pub open_tabs: Vec<PathBuf>,
    pub active_tab: Option<PathBuf>,
    pub pdf_positions: HashMap<PathBuf, PdfReadingState>,
    pub markdown_positions: HashMap<PathBuf, MarkdownReadingState>,
    pub dark_mode: bool,
    pub theme_id: String,
    pub sidebar_open: bool,
    pub sidebar_width: f32,
    pub outline_open: bool,
    pub outline_width: f32,
    pub zen_mode: bool,
    pub font_size: f32,
    pub font_family: String,
    pub editor_max_width: f32,
    pub live_preview: bool,
    pub window_width: f32,
    pub window_height: f32,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            vault_path: None,
            open_tabs: Vec::new(),
            active_tab: None,
            pdf_positions: HashMap::new(),
            markdown_positions: HashMap::new(),
            dark_mode: true,
            theme_id: "obsidian_night".to_string(),
            sidebar_open: true,
            sidebar_width: 256.0,
            outline_open: true,
            outline_width: 224.0,
            zen_mode: false,
            font_size: 16.0,
            font_family: "system".to_string(),
            editor_max_width: 820.0,
            live_preview: true,
            window_width: 1260.0,
            window_height: 800.0,
        }
    }
}

impl AppConfig {
    pub fn config_path() -> Option<PathBuf> {
        directories::ProjectDirs::from("dev", "obsidian-rs", "obsidian-rs")
            .map(|dirs| dirs.config_dir().join("state.json"))
    }

    pub fn load() -> Self {
        let Some(path) = Self::config_path() else {
            return Self::default();
        };
        let Ok(content) = std::fs::read_to_string(path) else {
            return Self::default();
        };
        serde_json::from_str(&content).unwrap_or_default()
    }

    pub fn save(&self) {
        let Some(path) = Self::config_path() else {
            return;
        };
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Ok(json) = serde_json::to_string_pretty(self) {
            let _ = std::fs::write(path, json);
        }
    }
}
