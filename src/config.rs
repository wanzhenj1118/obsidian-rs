use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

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

#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct VaultState {
    pub open_tabs: Vec<PathBuf>,
    pub active_tab: Option<PathBuf>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct AppConfig {
    pub vault_path: Option<PathBuf>,
    pub open_vaults: Vec<PathBuf>,
    pub vault_states: HashMap<PathBuf, VaultState>,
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
    pub auto_save: bool,
    pub smart_pairing: bool,
    pub attachments_folder: String,
    pub window_width: f32,
    pub window_height: f32,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            vault_path: None,
            open_vaults: Vec::new(),
            vault_states: HashMap::new(),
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
            auto_save: true,
            smart_pairing: true,
            attachments_folder: "assets".to_string(),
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

    pub fn vault_state_for(&self, vault_root: &Path) -> VaultState {
        if let Some(state) = self.vault_states.get(vault_root) {
            return state.clone();
        }
        let legacy_matches = self
            .vault_path
            .as_deref()
            .map(|p| std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()))
            .is_some_and(|p| p == vault_root);
        if legacy_matches {
            VaultState {
                open_tabs: self.open_tabs.clone(),
                active_tab: self.active_tab.clone(),
            }
        } else {
            VaultState::default()
        }
    }

    pub fn set_vault_state(&mut self, vault_root: PathBuf, state: VaultState) {
        self.vault_path = Some(vault_root.clone());
        self.open_tabs = state.open_tabs.clone();
        self.active_tab = state.active_tab.clone();
        self.vault_states.insert(vault_root, state);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn vault_state_falls_back_to_legacy_fields_only_for_matching_vault() {
        let dir = std::env::temp_dir().join(format!("obsidian_rs_cfg_{}", std::process::id()));
        let vault_a = dir.join("a");
        let vault_b = dir.join("b");
        let _ = std::fs::create_dir_all(&vault_a);
        let _ = std::fs::create_dir_all(&vault_b);
        let vault_a_canon = std::fs::canonicalize(&vault_a).unwrap_or_else(|_| vault_a.clone());
        let vault_b_canon = std::fs::canonicalize(&vault_b).unwrap_or_else(|_| vault_b.clone());

        let mut cfg = AppConfig::default();
        cfg.vault_path = Some(vault_a_canon.clone());
        cfg.open_tabs = vec![vault_a_canon.join("note.md")];
        cfg.active_tab = Some(vault_a_canon.join("note.md"));

        assert_eq!(
            cfg.vault_state_for(&vault_a_canon).open_tabs,
            vec![vault_a_canon.join("note.md")]
        );
        assert!(cfg.vault_state_for(&vault_b_canon).open_tabs.is_empty());

        cfg.set_vault_state(
            vault_b_canon.clone(),
            VaultState {
                open_tabs: vec![vault_b_canon.join("b.md")],
                active_tab: Some(vault_b_canon.join("b.md")),
            },
        );
        assert_eq!(
            cfg.vault_state_for(&vault_b_canon).open_tabs,
            vec![vault_b_canon.join("b.md")]
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
