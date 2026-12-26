use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock, Weak};

use egui::epaint::text::FontDefinitions;
use egui::{Color32, CornerRadius, FontData, FontFamily, Stroke, Style, Visuals};

type SharedFontBlob = Arc<dyn AsRef<[u8]> + Send + Sync>;

static FONT_BLOB_CACHE: OnceLock<Mutex<HashMap<PathBuf, Weak<dyn AsRef<[u8]> + Send + Sync>>>> =
    OnceLock::new();

fn load_font_blob(path: &Path) -> Option<SharedFontBlob> {
    let cache = FONT_BLOB_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    {
        let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(weak) = map.get(path) {
            if let Some(arc) = weak.upgrade() {
                return Some(arc);
            }
            map.remove(path);
        }
    }

    let blob: SharedFontBlob = {
        #[cfg(unix)]
        {
            let file = std::fs::File::open(path).ok()?;
            // SAFETY: Local system/user font files are treated as immutable regular files,
            // matching `fontique` inside eframe's `system_fonts` provider.
            if let Ok(mmap) = unsafe { memmap2::Mmap::map(&file) } {
                Arc::new(mmap)
            } else {
                Arc::new(std::fs::read(path).ok()?)
            }
        }
        #[cfg(not(unix))]
        {
            Arc::new(std::fs::read(path).ok()?)
        }
    };

    let mut map = cache.lock().unwrap_or_else(|e| e.into_inner());
    map.retain(|_, w| w.strong_count() > 0);
    if let Some(weak) = map.get(path) {
        if let Some(existing) = weak.upgrade() {
            return Some(existing);
        }
    }
    map.insert(path.to_path_buf(), Arc::downgrade(&blob));
    Some(blob)
}

#[derive(Clone, Debug)]
pub struct FontFaceSpec {
    pub path: PathBuf,
    pub index: u32,
}

#[derive(Clone, Debug)]
pub struct EditorFontPreset {
    pub id: String,
    pub display_name: String,
    pub category: &'static str,
    pub regular_faces: Vec<FontFaceSpec>,
    pub bold_faces: Vec<FontFaceSpec>,
}

impl EditorFontPreset {
    pub fn regular_family(&self) -> FontFamily {
        if self.id == "system" {
            FontFamily::Proportional
        } else {
            FontFamily::Name(format!("editor_reg_{}", self.id).into())
        }
    }

    pub fn bold_family(&self) -> FontFamily {
        if self.id == "system" {
            bold_font_family()
        } else {
            FontFamily::Name(format!("editor_bold_{}", self.id).into())
        }
    }
}

pub fn bold_font_family() -> FontFamily {
    FontFamily::Name("bold".into())
}

fn find_asset_font(filename: &str) -> Option<PathBuf> {
    let base = Path::new("/System/Library/AssetsV2/com_apple_MobileAsset_Font8");
    let entries = std::fs::read_dir(base).ok()?;
    for entry in entries.flatten() {
        let candidate = entry.path().join("AssetData").join(filename);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    None
}

fn existing_face(path: impl Into<PathBuf>, index: u32) -> Option<FontFaceSpec> {
    let p = path.into();
    if p.is_file() {
        Some(FontFaceSpec { path: p, index })
    } else {
        None
    }
}

/// Discovers curated local reading/writing font presets that are installed on this machine.
pub fn discover_available_fonts() -> Vec<EditorFontPreset> {
    let mut presets = vec![EditorFontPreset {
        id: "system".to_string(),
        display_name: "系统默认".to_string(),
        category: "无衬线",
        regular_faces: Vec::new(),
        bold_faces: Vec::new(),
    }];

    #[cfg(target_os = "macos")]
    {
        let user_fonts = directories::UserDirs::new()
            .map(|u| u.home_dir().join("Library/Fonts"))
            .unwrap_or_default();

        let songti_reg = existing_face("/System/Library/Fonts/Supplemental/Songti.ttc", 6);
        let songti_bold = existing_face("/System/Library/Fonts/Supplemental/Songti.ttc", 1);
        let hiragino_reg = existing_face("/System/Library/Fonts/Hiragino Sans GB.ttc", 0);
        let hiragino_bold = existing_face("/System/Library/Fonts/Hiragino Sans GB.ttc", 2);
        let helv_reg = existing_face("/System/Library/Fonts/HelveticaNeue.ttc", 0);
        let helv_bold = existing_face("/System/Library/Fonts/HelveticaNeue.ttc", 1);

        // 1. PingFang SC (macOS MobileAsset)
        if let Some(pf_path) = find_asset_font("PingFang.ttc") {
            let mut reg = Vec::new();
            if let Some(h) = helv_reg.clone() {
                reg.push(h);
            }
            reg.push(FontFaceSpec {
                path: pf_path.clone(),
                index: 3, // PingFang SC Regular
            });
            let mut bold = Vec::new();
            if let Some(h) = helv_bold.clone() {
                bold.push(h);
            }
            bold.push(FontFaceSpec {
                path: pf_path,
                index: 11, // PingFang SC Semibold
            });
            presets.push(EditorFontPreset {
                id: "pingfang".to_string(),
                display_name: "苹方黑体".to_string(),
                category: "无衬线",
                regular_faces: reg,
                bold_faces: bold,
            });
        }

        // 2. Hiragino Sans GB (冬青黑体)
        if let Some(h_reg) = hiragino_reg.clone() {
            let mut reg = Vec::new();
            if let Some(h) = helv_reg.clone() {
                reg.push(h);
            }
            reg.push(h_reg);
            let mut bold = Vec::new();
            if let Some(h) = helv_bold.clone() {
                bold.push(h);
            }
            if let Some(h_b) = hiragino_bold.clone() {
                bold.push(h_b);
            }
            presets.push(EditorFontPreset {
                id: "hiragino".to_string(),
                display_name: "冬青黑体".to_string(),
                category: "无衬线",
                regular_faces: reg,
                bold_faces: bold,
            });
        }

        // 3. Songti SC + Georgia (宋体学术)
        if let Some(s_reg) = songti_reg.clone() {
            let mut reg = Vec::new();
            if let Some(g) = existing_face("/System/Library/Fonts/Supplemental/Georgia.ttf", 0) {
                reg.push(g);
            }
            reg.push(s_reg);
            let mut bold = Vec::new();
            if let Some(gb) =
                existing_face("/System/Library/Fonts/Supplemental/Georgia Bold.ttf", 0)
            {
                bold.push(gb);
            }
            if let Some(s_b) = songti_bold.clone() {
                bold.push(s_b);
            }
            presets.push(EditorFontPreset {
                id: "songti".to_string(),
                display_name: "宋体学术".to_string(),
                category: "衬线",
                regular_faces: reg,
                bold_faces: bold,
            });
        }

        // 4. Libertinus Serif + Songti SC (installed in ~/Library/Fonts)
        if let Some(lib_reg) = existing_face(user_fonts.join("LibertinusSerif-Regular.otf"), 0) {
            let mut reg = vec![lib_reg];
            if let Some(s) = songti_reg.clone() {
                reg.push(s);
            }
            let mut bold = Vec::new();
            if let Some(lb) = existing_face(user_fonts.join("LibertinusSerif-Bold.otf"), 0)
                .or_else(|| existing_face(user_fonts.join("LibertinusSerif-Semibold.otf"), 0))
            {
                bold.push(lb);
            }
            if let Some(s) = songti_bold.clone() {
                bold.push(s);
            }
            presets.push(EditorFontPreset {
                id: "libertinus".to_string(),
                display_name: "Libertinus".to_string(),
                category: "学术衬线",
                regular_faces: reg,
                bold_faces: bold,
            });
        }

        // 5. Anthropic Serif + Songti SC (installed in ~/Library/Fonts)
        if let Some(a_reg) = existing_face(user_fonts.join("AnthropicSerif-Regular.ttf"), 0) {
            let mut reg = vec![a_reg];
            if let Some(s) = songti_reg.clone() {
                reg.push(s);
            }
            let mut bold = Vec::new();
            if let Some(ab) = existing_face(user_fonts.join("AnthropicSerif-Bold.ttf"), 0) {
                bold.push(ab);
            }
            if let Some(s) = songti_bold.clone() {
                bold.push(s);
            }
            presets.push(EditorFontPreset {
                id: "anthropic_serif".to_string(),
                display_name: "Anthropic 衬线".to_string(),
                category: "衬线",
                regular_faces: reg,
                bold_faces: bold,
            });
        }

        // 6. Sarasa UI SC (更纱黑体, installed in ~/Library/Fonts)
        if let Some(su_reg) = existing_face(user_fonts.join("SarasaUiSC-Regular.ttf"), 0) {
            let mut bold = Vec::new();
            if let Some(sub) = existing_face(user_fonts.join("SarasaUiSC-Bold.ttf"), 0)
                .or_else(|| existing_face(user_fonts.join("SarasaUiSC-SemiBold.ttf"), 0))
            {
                bold.push(sub);
            }
            presets.push(EditorFontPreset {
                id: "sarasa_ui".to_string(),
                display_name: "更纱黑体".to_string(),
                category: "无衬线",
                regular_faces: vec![su_reg],
                bold_faces: bold,
            });
        }

        // 7. Sarasa Mono Slab SC (更纱等宽 Slab, installed in ~/Library/Fonts)
        if let Some(sm_reg) = existing_face(user_fonts.join("SarasaMonoSlabSC-Regular.ttf"), 0) {
            let mut bold = Vec::new();
            if let Some(smb) = existing_face(user_fonts.join("SarasaMonoSlabSC-Bold.ttf"), 0)
                .or_else(|| existing_face(user_fonts.join("SarasaMonoSlabSC-SemiBold.ttf"), 0))
            {
                bold.push(smb);
            }
            presets.push(EditorFontPreset {
                id: "sarasa_mono".to_string(),
                display_name: "更纱等宽".to_string(),
                category: "等宽",
                regular_faces: vec![sm_reg],
                bold_faces: bold,
            });
        }

        // 8. Kaiti SC + Charter (楷体书韵)
        if let Some(kaiti_path) = find_asset_font("Kaiti.ttc") {
            let mut reg = Vec::new();
            if let Some(ch) = existing_face("/System/Library/Fonts/Supplemental/Charter.ttc", 0) {
                reg.push(ch);
            }
            reg.push(FontFaceSpec {
                path: kaiti_path.clone(),
                index: 0, // 楷體-簡 標準體
            });
            let mut bold = Vec::new();
            if let Some(chb) = existing_face("/System/Library/Fonts/Supplemental/Charter.ttc", 3) {
                bold.push(chb);
            }
            bold.push(FontFaceSpec {
                path: kaiti_path,
                index: 3, // 楷體-簡 粗體
            });
            presets.push(EditorFontPreset {
                id: "kaiti".to_string(),
                display_name: "楷体书韵".to_string(),
                category: "楷体",
                regular_faces: reg,
                bold_faces: bold,
            });
        }

        // 9. STFangsong + Palatino (仿宋清雅)
        if let Some(fs_path) = find_asset_font("STFANGSO.ttf") {
            let mut reg = Vec::new();
            if let Some(pal) = existing_face("/System/Library/Fonts/Palatino.ttc", 0) {
                reg.push(pal);
            }
            reg.push(FontFaceSpec {
                path: fs_path.clone(),
                index: 0,
            });
            let mut bold = Vec::new();
            if let Some(palb) = existing_face("/System/Library/Fonts/Palatino.ttc", 2) {
                bold.push(palb);
            }
            if let Some(sb) = songti_bold.clone() {
                bold.push(sb);
            } else {
                bold.push(FontFaceSpec {
                    path: fs_path,
                    index: 0,
                });
            }
            presets.push(EditorFontPreset {
                id: "fangsong".to_string(),
                display_name: "仿宋清雅".to_string(),
                category: "仿宋",
                regular_faces: reg,
                bold_faces: bold,
            });
        }

        // 10. Avenir Next + Hiragino Sans GB (现代几何)
        if let Some(av_reg) = existing_face("/System/Library/Fonts/Avenir Next.ttc", 7) {
            let mut reg = vec![av_reg];
            if let Some(h) = hiragino_reg.clone() {
                reg.push(h);
            }
            let mut bold = Vec::new();
            if let Some(av_b) = existing_face("/System/Library/Fonts/Avenir Next.ttc", 0) {
                bold.push(av_b);
            }
            if let Some(h) = hiragino_bold.clone() {
                bold.push(h);
            }
            presets.push(EditorFontPreset {
                id: "avenir".to_string(),
                display_name: "Avenir 现代".to_string(),
                category: "几何无衬线",
                regular_faces: reg,
                bold_faces: bold,
            });
        }
    }

    presets
}

fn strip_custom_editor_fonts(defs: &mut FontDefinitions) {
    defs.font_data
        .retain(|k, _| !k.starts_with("ed_reg_") && !k.starts_with("ed_bold_"));
    defs.families.retain(|fam, _| match fam {
        FontFamily::Name(name) => {
            !name.starts_with("editor_reg_") && !name.starts_with("editor_bold_")
        }
        _ => true,
    });
}

fn build_editor_family(
    defs: &mut FontDefinitions,
    key_prefix: &str,
    faces: &[FontFaceSpec],
    default_fallbacks: &[String],
) -> Vec<String> {
    let mut list = Vec::new();
    for (idx, spec) in faces.iter().enumerate() {
        if let Some(blob) = load_font_blob(&spec.path) {
            let key = format!("{key_prefix}_f{idx}");
            defs.font_data
                .insert(key.clone(), Arc::new(FontData::from_blob(blob, spec.index)));
            list.push(key);
        }
    }

    // Reuse the already-registered Hiragino Sans GB regular face on macOS so rare CJK
    // glyphs never become tofu boxes without duplicating the font mapping or FontData.
    #[cfg(target_os = "macos")]
    {
        if defs.font_data.contains_key("sys_cjk_regular_fallback") {
            list.push("sys_cjk_regular_fallback".to_string());
        } else if let Some(blob) = load_font_blob(Path::new("/System/Library/Fonts/Hiragino Sans GB.ttc"))
        {
            let key = format!("{key_prefix}_cjk_fb");
            defs.font_data
                .insert(key.clone(), Arc::new(FontData::from_blob(blob, 0)));
            list.push(key);
        }
    }

    // Reuse egui's built-in proportional fallback fonts for symbols & emojis without cloning bytes.
    for fname in default_fallbacks {
        if defs.font_data.contains_key(fname) && !list.contains(fname) {
            list.push(fname.clone());
        }
    }
    list
}

fn default_proportional_fallbacks() -> Vec<String> {
    FontDefinitions::default()
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default()
}

/// Ensures only the requested `EditorFontPreset` is kept loaded in `egui::Context`,
/// replacing and releasing any previously selected custom preset so unused `.ttc` mappings
/// are unmapped immediately.
pub fn ensure_editor_font_loaded(
    ctx: &egui::Context,
    preset: &EditorFontPreset,
    loaded: &mut HashSet<String>,
) {
    if preset.id == "system" {
        if loaded.is_empty() {
            return;
        }
        let mut defs = ctx.fonts(|f| f.definitions().clone());
        strip_custom_editor_fonts(&mut defs);
        ctx.set_fonts(defs);
        loaded.clear();
        return;
    }

    if loaded.len() == 1 && loaded.contains(&preset.id) {
        return;
    }

    let mut defs = ctx.fonts(|f| f.definitions().clone());
    strip_custom_editor_fonts(&mut defs);

    let default_fallbacks = default_proportional_fallbacks();
    let reg_list = build_editor_family(
        &mut defs,
        &format!("ed_reg_{}", preset.id),
        &preset.regular_faces,
        &default_fallbacks,
    );
    let bold_list = if preset.bold_faces.is_empty() {
        reg_list.clone()
    } else {
        build_editor_family(
            &mut defs,
            &format!("ed_bold_{}", preset.id),
            &preset.bold_faces,
            &default_fallbacks,
        )
    };

    defs.families.insert(preset.regular_family(), reg_list);
    defs.families.insert(preset.bold_family(), bold_list);
    ctx.set_fonts(defs);

    loaded.clear();
    loaded.insert(preset.id.clone());
}

/// Registers the default `"bold"` font family backed by true bold Latin + CJK system fonts
/// (without replacing `eframe`'s `system_fonts` fallback chain).
pub fn register_fonts(ctx: &egui::Context) {
    let mut defs = ctx.fonts(|f| f.definitions().clone());
    let bold_family = bold_font_family();
    let mut bold_list = Vec::new();

    let mut push_face = |name: &str, path: &str, index: u32| -> bool {
        let Some(blob) = load_font_blob(Path::new(path)) else {
            return false;
        };
        defs.font_data
            .insert(name.to_string(), Arc::new(FontData::from_blob(blob, index)));
        bold_list.push(name.to_string());
        true
    };

    #[cfg(target_os = "macos")]
    {
        if !push_face(
            "sys_latin_bold",
            "/System/Library/Fonts/HelveticaNeue.ttc",
            1, // Helvetica Neue Bold
        ) {
            push_face(
                "sys_latin_bold_fallback",
                "/System/Library/Fonts/Supplemental/Arial Bold.ttf",
                0,
            );
        }

        if !push_face(
            "sys_cjk_bold",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            2, // Hiragino Sans GB W6 (Bold)
        ) {
            push_face(
                "sys_cjk_bold_fallback",
                "/System/Library/Fonts/STHeiti Medium.ttc",
                1,
            );
        }

        // Shares the single mmap'd Blob with `sys_cjk_bold`.
        push_face(
            "sys_cjk_regular_fallback",
            "/System/Library/Fonts/Hiragino Sans GB.ttc",
            0,
        );
    }

    for fname in default_proportional_fallbacks() {
        if defs.font_data.contains_key(&fname) && !bold_list.contains(&fname) {
            bold_list.push(fname);
        }
    }
    defs.families.insert(bold_family, bold_list);
    ctx.set_fonts(defs);
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ThemeId {
    ObsidianNight,
    NordicPaper,
    EverforestSlate,
    SepiaAtelier,
}

impl ThemeId {
    pub const ALL: [ThemeId; 4] = [
        ThemeId::ObsidianNight,
        ThemeId::NordicPaper,
        ThemeId::EverforestSlate,
        ThemeId::SepiaAtelier,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ThemeId::ObsidianNight => "obsidian_night",
            ThemeId::NordicPaper => "nordic_paper",
            ThemeId::EverforestSlate => "everforest_slate",
            ThemeId::SepiaAtelier => "sepia_atelier",
        }
    }

    pub fn from_str_or_dark(s: &str, dark_fallback: bool) -> Self {
        match s {
            "obsidian_night" => ThemeId::ObsidianNight,
            "nordic_paper" => ThemeId::NordicPaper,
            "everforest_slate" => ThemeId::EverforestSlate,
            "sepia_atelier" => ThemeId::SepiaAtelier,
            _ => {
                if dark_fallback {
                    ThemeId::ObsidianNight
                } else {
                    ThemeId::NordicPaper
                }
            }
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ThemeId::ObsidianNight => "深邃墨夜",
            ThemeId::NordicPaper => "晨光纸韵",
            ThemeId::EverforestSlate => "松烟青墨",
            ThemeId::SepiaAtelier => "暖褐羊皮",
        }
    }

    pub fn is_dark(self) -> bool {
        matches!(self, ThemeId::ObsidianNight | ThemeId::EverforestSlate)
    }

    pub fn toggled_polarity(self) -> Self {
        match self {
            ThemeId::ObsidianNight => ThemeId::NordicPaper,
            ThemeId::EverforestSlate => ThemeId::SepiaAtelier,
            ThemeId::NordicPaper => ThemeId::ObsidianNight,
            ThemeId::SepiaAtelier => ThemeId::EverforestSlate,
        }
    }

    pub fn swatch_colors(self) -> (Color32, Color32) {
        let p = ThemePalette::from_id(self);
        (p.bg_editor, p.accent)
    }
}

#[derive(Clone, Debug)]
pub struct ThemePalette {
    pub id: ThemeId,
    pub dark: bool,
    pub bg_rail: Color32,
    pub bg_editor: Color32,
    pub bg_sidebar: Color32,
    pub bg_tabbar: Color32,
    pub bg_tab_active: Color32,
    pub bg_tab_hover: Color32,
    pub bg_elevated: Color32,
    pub bg_input: Color32,
    pub bg_code: Color32,
    pub bg_quote: Color32,
    pub bg_active_block: Color32,
    pub bg_formula_hover: Color32,
    pub bg_formula_edit: Color32,
    pub bg_selection: Color32,
    pub bg_banner: Color32,
    pub border: Color32,
    pub border_subtle: Color32,
    pub border_strong: Color32,
    pub accent: Color32,
    pub accent_soft: Color32,
    pub accent_fg: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub heading: Color32,
    pub link: Color32,
    pub inline_code: Color32,
    pub quote_bar: Color32,
    pub danger: Color32,
    pub success: Color32,
    pub warning: Color32,
    // LaTeX syntax highlighting in edit mode
    pub tex_delim: Color32,
    pub tex_cmd: Color32,
    pub tex_brace: Color32,
    pub tex_comment: Color32,
    pub tex_number: Color32,
    pub math_ink: [f32; 3],
}

#[derive(Clone, Copy, Debug)]
pub struct CodeTheme {
    pub plain: Color32,
    pub keyword: Color32,
    pub type_name: Color32,
    pub string: Color32,
    pub number: Color32,
    pub comment: Color32,
    pub function: Color32,
    pub macro_or_attr: Color32,
    pub operator: Color32,
    pub builtin: Color32,
    pub punctuation: Color32,
}

#[derive(Clone, Debug)]
pub struct CalloutStyle {
    pub canonical: &'static str,
    pub default_title: String,
    pub accent: Color32,
    pub bg: Color32,
    pub header_bg: Color32,
    pub border: Color32,
    pub is_proof: bool,
}

impl ThemePalette {
    pub fn from_id(id: ThemeId) -> Self {
        match id {
            ThemeId::ObsidianNight => Self::obsidian_night(),
            ThemeId::NordicPaper => Self::nordic_paper(),
            ThemeId::EverforestSlate => Self::everforest_slate(),
            ThemeId::SepiaAtelier => Self::sepia_atelier(),
        }
    }

    pub fn obsidian_night() -> Self {
        Self {
            id: ThemeId::ObsidianNight,
            dark: true,
            bg_rail: Color32::from_rgb(0x11, 0x11, 0x11),
            bg_sidebar: Color32::from_rgb(0x15, 0x15, 0x15),
            bg_tabbar: Color32::from_rgb(0x15, 0x15, 0x15),
            bg_editor: Color32::from_rgb(0x1B, 0x1B, 0x1B),
            bg_tab_active: Color32::from_rgb(0x21, 0x21, 0x21),
            bg_tab_hover: Color32::from_rgb(0x22, 0x22, 0x22),
            bg_elevated: Color32::from_rgb(0x21, 0x21, 0x21),
            bg_input: Color32::from_rgb(0x16, 0x16, 0x16),
            bg_code: Color32::from_rgb(0x16, 0x16, 0x16),
            bg_quote: Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 7),
            bg_active_block: Color32::TRANSPARENT,
            bg_formula_hover: Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 11),
            bg_formula_edit: Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 8),
            bg_selection: Color32::from_rgba_unmultiplied(0xA6, 0xB8, 0xCE, 54),
            bg_banner: Color32::from_rgb(0x26, 0x21, 0x17),
            border: Color32::from_rgb(0x27, 0x27, 0x27),
            border_subtle: Color32::from_rgb(0x21, 0x21, 0x21),
            border_strong: Color32::from_rgb(0x38, 0x38, 0x38),
            accent: Color32::from_rgb(0xDF, 0xDF, 0xDF),
            accent_soft: Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 18),
            accent_fg: Color32::from_rgb(0x14, 0x14, 0x14),
            text_primary: Color32::from_rgb(0xDA, 0xDA, 0xDA),
            text_secondary: Color32::from_rgb(0x96, 0x96, 0x96),
            text_muted: Color32::from_rgb(0x60, 0x60, 0x60),
            heading: Color32::from_rgb(0xF2, 0xF2, 0xF2),
            link: Color32::from_rgb(0x9A, 0xB8, 0xD8),
            inline_code: Color32::from_rgb(0xC8, 0xCE, 0xD6),
            quote_bar: Color32::from_rgb(0x46, 0x46, 0x46),
            danger: Color32::from_rgb(0xDC, 0x6F, 0x6F),
            success: Color32::from_rgb(0x6E, 0xBF, 0x8B),
            warning: Color32::from_rgb(0xD4, 0xA6, 0x56),
            tex_delim: Color32::from_rgb(0x78, 0x78, 0x78),
            tex_cmd: Color32::from_rgb(0xD4, 0x84, 0x84),
            tex_brace: Color32::from_rgb(0x8C, 0x92, 0x9A),
            tex_comment: Color32::from_rgb(0x5A, 0x5E, 0x64),
            tex_number: Color32::from_rgb(0xCB, 0xA1, 0x74),
            math_ink: [0.89, 0.89, 0.89],
        }
    }

    pub fn nordic_paper() -> Self {
        Self {
            id: ThemeId::NordicPaper,
            dark: false,
            bg_rail: Color32::from_rgb(0xEB, 0xE8, 0xE1),
            bg_sidebar: Color32::from_rgb(0xF3, 0xF1, 0xEC),
            bg_tabbar: Color32::from_rgb(0xEF, 0xEC, 0xE6),
            bg_editor: Color32::from_rgb(0xFB, 0xFA, 0xF7),
            bg_tab_active: Color32::from_rgb(0xFB, 0xFA, 0xF7),
            bg_tab_hover: Color32::from_rgb(0xE6, 0xE2, 0xDA),
            bg_elevated: Color32::from_rgb(0xFF, 0xFF, 0xFD),
            bg_input: Color32::from_rgb(0xFA, 0xF9, 0xF6),
            bg_code: Color32::from_rgb(0xF2, 0xF0, 0xEA),
            bg_quote: Color32::from_rgba_unmultiplied(0x1C, 0x1B, 0x19, 8),
            bg_active_block: Color32::TRANSPARENT,
            bg_formula_hover: Color32::from_rgba_unmultiplied(0x1C, 0x1B, 0x19, 10),
            bg_formula_edit: Color32::from_rgba_unmultiplied(0x1C, 0x1B, 0x19, 8),
            bg_selection: Color32::from_rgba_unmultiplied(0x5B, 0x4A, 0xE6, 38),
            bg_banner: Color32::from_rgb(0xFE, 0xF6, 0xE4),
            border: Color32::from_rgb(0xE2, 0xDE, 0xD5),
            border_subtle: Color32::from_rgb(0xEB, 0xE7, 0xDF),
            border_strong: Color32::from_rgb(0xD2, 0xCE, 0xC5),
            accent: Color32::from_rgb(0x2F, 0x2E, 0x2B),
            accent_soft: Color32::from_rgba_unmultiplied(0x1C, 0x1B, 0x19, 14),
            accent_fg: Color32::from_rgb(0xFF, 0xFF, 0xFF),
            text_primary: Color32::from_rgb(0x1E, 0x1D, 0x1B),
            text_secondary: Color32::from_rgb(0x57, 0x54, 0x4F),
            text_muted: Color32::from_rgb(0x8C, 0x87, 0x7E),
            heading: Color32::from_rgb(0x11, 0x11, 0x10),
            link: Color32::from_rgb(0x2B, 0x5B, 0x9E),
            inline_code: Color32::from_rgb(0x0F, 0x5B, 0x78),
            quote_bar: Color32::from_rgb(0xC6, 0xC1, 0xB6),
            danger: Color32::from_rgb(0xDC, 0x26, 0x26),
            success: Color32::from_rgb(0x15, 0x80, 0x3D),
            warning: Color32::from_rgb(0xC2, 0x6D, 0x0A),
            tex_delim: Color32::from_rgb(0x7C, 0x78, 0x70),
            tex_cmd: Color32::from_rgb(0xC4, 0x32, 0x46),
            tex_brace: Color32::from_rgb(0x72, 0x6E, 0x67),
            tex_comment: Color32::from_rgb(0x94, 0xA3, 0xB8),
            tex_number: Color32::from_rgb(0x9E, 0x58, 0x14),
            math_ink: [0.11, 0.11, 0.13],
        }
    }

    pub fn everforest_slate() -> Self {
        Self {
            id: ThemeId::EverforestSlate,
            dark: true,
            bg_rail: Color32::from_rgb(0x11, 0x15, 0x14),
            bg_sidebar: Color32::from_rgb(0x15, 0x1B, 0x1A),
            bg_tabbar: Color32::from_rgb(0x15, 0x1B, 0x1A),
            bg_editor: Color32::from_rgb(0x1A, 0x21, 0x20),
            bg_tab_active: Color32::from_rgb(0x21, 0x2A, 0x28),
            bg_tab_hover: Color32::from_rgb(0x1F, 0x28, 0x26),
            bg_elevated: Color32::from_rgb(0x21, 0x2A, 0x29),
            bg_input: Color32::from_rgb(0x17, 0x1E, 0x1D),
            bg_code: Color32::from_rgb(0x15, 0x1C, 0x1B),
            bg_quote: Color32::from_rgba_unmultiplied(0xE1, 0xE6, 0xDD, 8),
            bg_active_block: Color32::TRANSPARENT,
            bg_formula_hover: Color32::from_rgba_unmultiplied(0xE1, 0xE6, 0xDD, 11),
            bg_formula_edit: Color32::from_rgba_unmultiplied(0xE1, 0xE6, 0xDD, 8),
            bg_selection: Color32::from_rgba_unmultiplied(0x6C, 0xC4, 0xA1, 56),
            bg_banner: Color32::from_rgb(0x2B, 0x25, 0x18),
            border: Color32::from_rgb(0x27, 0x33, 0x31),
            border_subtle: Color32::from_rgb(0x21, 0x2B, 0x29),
            border_strong: Color32::from_rgb(0x38, 0x48, 0x45),
            accent: Color32::from_rgb(0x7A, 0xBD, 0xA1),
            accent_soft: Color32::from_rgba_unmultiplied(0x7A, 0xBD, 0xA1, 24),
            accent_fg: Color32::from_rgb(0x0E, 0x17, 0x15),
            text_primary: Color32::from_rgb(0xDE, 0xE4, 0xDB),
            text_secondary: Color32::from_rgb(0x98, 0xA7, 0xA0),
            text_muted: Color32::from_rgb(0x64, 0x75, 0x6F),
            heading: Color32::from_rgb(0xF0, 0xF3, 0xEB),
            link: Color32::from_rgb(0x88, 0xC8, 0xAD),
            inline_code: Color32::from_rgb(0xB2, 0xC9, 0xC0),
            quote_bar: Color32::from_rgb(0x47, 0x5D, 0x57),
            danger: Color32::from_rgb(0xE0, 0x7A, 0x78),
            success: Color32::from_rgb(0x83, 0xC9, 0x79),
            warning: Color32::from_rgb(0xDF, 0xBA, 0x6B),
            tex_delim: Color32::from_rgb(0x75, 0x89, 0x82),
            tex_cmd: Color32::from_rgb(0x7F, 0xC8, 0xA9),
            tex_brace: Color32::from_rgb(0x8A, 0x9B, 0x94),
            tex_comment: Color32::from_rgb(0x64, 0x75, 0x6F),
            tex_number: Color32::from_rgb(0xDB, 0xA4, 0x6D),
            math_ink: [0.89, 0.91, 0.88],
        }
    }

    pub fn sepia_atelier() -> Self {
        Self {
            id: ThemeId::SepiaAtelier,
            dark: false,
            bg_rail: Color32::from_rgb(0xE3, 0xD9, 0xC9),
            bg_sidebar: Color32::from_rgb(0xEC, 0xE3, 0xD5),
            bg_tabbar: Color32::from_rgb(0xE8, 0xDF, 0xD0),
            bg_editor: Color32::from_rgb(0xF6, 0xF0, 0xE5),
            bg_tab_active: Color32::from_rgb(0xF6, 0xF0, 0xE5),
            bg_tab_hover: Color32::from_rgb(0xDF, 0xD4, 0xC3),
            bg_elevated: Color32::from_rgb(0xFA, 0xF5, 0xEC),
            bg_input: Color32::from_rgb(0xF4, 0xED, 0xE1),
            bg_code: Color32::from_rgb(0xEC, 0xE4, 0xD6),
            bg_quote: Color32::from_rgba_unmultiplied(0x2E, 0x24, 0x1B, 9),
            bg_active_block: Color32::TRANSPARENT,
            bg_formula_hover: Color32::from_rgba_unmultiplied(0x2E, 0x24, 0x1B, 11),
            bg_formula_edit: Color32::from_rgba_unmultiplied(0x2E, 0x24, 0x1B, 9),
            bg_selection: Color32::from_rgba_unmultiplied(0xB8, 0x5C, 0x38, 44),
            bg_banner: Color32::from_rgb(0xF6, 0xE7, 0xC8),
            border: Color32::from_rgb(0xDA, 0xCE, 0xBC),
            border_subtle: Color32::from_rgb(0xE3, 0xD9, 0xC8),
            border_strong: Color32::from_rgb(0xC2, 0xB3, 0x9C),
            accent: Color32::from_rgb(0xB8, 0x5C, 0x38),
            accent_soft: Color32::from_rgba_unmultiplied(0xB8, 0x5C, 0x38, 22),
            accent_fg: Color32::from_rgb(0xFF, 0xFA, 0xF4),
            text_primary: Color32::from_rgb(0x2C, 0x24, 0x1D),
            text_secondary: Color32::from_rgb(0x63, 0x56, 0x48),
            text_muted: Color32::from_rgb(0x94, 0x85, 0x73),
            heading: Color32::from_rgb(0x1D, 0x16, 0x10),
            link: Color32::from_rgb(0xA6, 0x4D, 0x2B),
            inline_code: Color32::from_rgb(0x1E, 0x66, 0x7A),
            quote_bar: Color32::from_rgb(0xC2, 0xB3, 0x9C),
            danger: Color32::from_rgb(0xC0, 0x39, 0x2B),
            success: Color32::from_rgb(0x2D, 0x7D, 0x46),
            warning: Color32::from_rgb(0xB9, 0x6B, 0x12),
            tex_delim: Color32::from_rgb(0x8D, 0x7E, 0x6B),
            tex_cmd: Color32::from_rgb(0xA6, 0x4D, 0x2B),
            tex_brace: Color32::from_rgb(0x7A, 0x6D, 0x5E),
            tex_comment: Color32::from_rgb(0x94, 0x85, 0x73),
            tex_number: Color32::from_rgb(0x9C, 0x42, 0x21),
            math_ink: [0.16, 0.13, 0.11],
        }
    }

    pub fn popup_shadow(&self) -> egui::epaint::Shadow {
        egui::epaint::Shadow {
            offset: [0, 8],
            blur: 24,
            spread: 0,
            color: Color32::from_black_alpha(if self.dark { 110 } else { 32 }),
        }
    }

    pub fn code_theme(&self) -> CodeTheme {
        if self.dark {
            match self.id {
                ThemeId::EverforestSlate => CodeTheme {
                    plain: self.text_primary,
                    keyword: Color32::from_rgb(0xE6, 0x7E, 0x80),
                    type_name: Color32::from_rgb(0xDB, 0xBC, 0x7F),
                    string: Color32::from_rgb(0xA7, 0xC0, 0x80),
                    number: Color32::from_rgb(0xD6, 0x99, 0xB6),
                    comment: Color32::from_rgb(0x7A, 0x84, 0x78),
                    function: Color32::from_rgb(0x7F, 0xBB, 0xB3),
                    macro_or_attr: Color32::from_rgb(0xE6, 0x98, 0x75),
                    operator: Color32::from_rgb(0x9D, 0xA9, 0xA0),
                    builtin: Color32::from_rgb(0x83, 0xC0, 0x92),
                    punctuation: self.text_secondary,
                },
                _ => CodeTheme {
                    plain: self.text_primary,
                    keyword: Color32::from_rgb(0xC6, 0x78, 0xDD),
                    type_name: Color32::from_rgb(0xE5, 0xC0, 0x7B),
                    string: Color32::from_rgb(0x98, 0xC3, 0x79),
                    number: Color32::from_rgb(0xD1, 0x9A, 0x66),
                    comment: Color32::from_rgb(0x6C, 0x73, 0x80),
                    function: Color32::from_rgb(0x61, 0xAF, 0xEF),
                    macro_or_attr: Color32::from_rgb(0xE0, 0x6C, 0x75),
                    operator: Color32::from_rgb(0x9E, 0xA8, 0xB8),
                    builtin: Color32::from_rgb(0x56, 0xB6, 0xC2),
                    punctuation: self.text_secondary,
                },
            }
        } else {
            match self.id {
                ThemeId::SepiaAtelier => CodeTheme {
                    plain: self.text_primary,
                    keyword: Color32::from_rgb(0x8F, 0x3F, 0x71),
                    type_name: Color32::from_rgb(0x9C, 0x5B, 0x10),
                    string: Color32::from_rgb(0x4F, 0x6B, 0x1B),
                    number: Color32::from_rgb(0xA8, 0x43, 0x1A),
                    comment: Color32::from_rgb(0x8E, 0x80, 0x70),
                    function: Color32::from_rgb(0x28, 0x5F, 0x82),
                    macro_or_attr: Color32::from_rgb(0xB1, 0x3E, 0x2F),
                    operator: Color32::from_rgb(0x6B, 0x5D, 0x4E),
                    builtin: Color32::from_rgb(0x1E, 0x6D, 0x68),
                    punctuation: self.text_secondary,
                },
                _ => CodeTheme {
                    plain: self.text_primary,
                    keyword: Color32::from_rgb(0x8E, 0x24, 0xAA),
                    type_name: Color32::from_rgb(0x9A, 0x67, 0x00),
                    string: Color32::from_rgb(0x2E, 0x7D, 0x32),
                    number: Color32::from_rgb(0xB4, 0x53, 0x09),
                    comment: Color32::from_rgb(0x7A, 0x82, 0x8E),
                    function: Color32::from_rgb(0x15, 0x65, 0xC0),
                    macro_or_attr: Color32::from_rgb(0xC6, 0x28, 0x28),
                    operator: Color32::from_rgb(0x52, 0x58, 0x62),
                    builtin: Color32::from_rgb(0x00, 0x75, 0x84),
                    punctuation: self.text_secondary,
                },
            }
        }
    }

    pub fn callout_style(&self, raw_type: &str) -> CalloutStyle {
        let t = raw_type.trim().to_lowercase();
        let (canonical, default_title, rgb_dark, rgb_light) = match t.as_str() {
            "definition" | "def" | "defn" | "定义" => (
                "definition",
                "Definition",
                (0x38, 0xB2, 0xAC),
                (0x0F, 0x76, 0x6E),
            ),
            "theorem" | "thm" | "定理" => (
                "theorem",
                "Theorem",
                (0x7C, 0x8C, 0xF8),
                (0x43, 0x38, 0xCA),
            ),
            "lemma" | "lem" | "引理" => (
                "lemma",
                "Lemma",
                (0x60, 0xA5, 0xFA),
                (0x1D, 0x4E, 0xD8),
            ),
            "corollary" | "cor" | "推论" => (
                "corollary",
                "Corollary",
                (0xA7, 0x8B, 0xFA),
                (0x6D, 0x28, 0xD9),
            ),
            "proposition" | "prop" | "命题" => (
                "proposition",
                "Proposition",
                (0x81, 0x8C, 0xF8),
                (0x37, 0x30, 0xA3),
            ),
            "axiom" | "postulate" | "公理" => (
                "axiom",
                "Axiom",
                (0xC0, 0x84, 0xFC),
                (0x7E, 0x22, 0xCE),
            ),
            "proof" | "prf" | "pf" | "证明" => (
                "proof",
                "Proof",
                (0x94, 0xA3, 0xB8),
                (0x47, 0x55, 0x69),
            ),
            "example" | "ex" | "例" | "例题" => (
                "example",
                "Example",
                (0x4A, 0xDE, 0x80),
                (0x15, 0x80, 0x3D),
            ),
            "exercise" | "problem" | "prob" | "习题" | "问题" => (
                "exercise",
                "Exercise",
                (0xFB, 0x92, 0x3C),
                (0xC2, 0x41, 0x0C),
            ),
            "remark" | "rem" | "注" | "批注" => (
                "remark",
                "Remark",
                (0x67, 0xE8, 0xF9),
                (0x0E, 0x74, 0x90),
            ),
            "tip" | "hint" | "提示" | "技巧" => (
                "tip",
                "Tip",
                (0x2D, 0xD4, 0xBF),
                (0x0D, 0x94, 0x88),
            ),
            "warning" | "warn" | "caution" | "attention" | "注意" | "警告" => (
                "warning",
                "Warning",
                (0xFB, 0xBF, 0x24),
                (0xB4, 0x53, 0x09),
            ),
            "danger" | "error" | "bug" | "fail" | "failure" | "重要" | "危险" => (
                "danger",
                "Danger",
                (0xF8, 0x71, 0x71),
                (0xB9, 0x1C, 0x1C),
            ),
            "abstract" | "summary" | "tldr" | "摘要" | "总结" => (
                "abstract",
                "Abstract",
                (0x38, 0xBD, 0xF8),
                (0x03, 0x69, 0xA1),
            ),
            "question" | "faq" | "help" | "疑问" => (
                "question",
                "Question",
                (0xFA, 0xCC, 0x15),
                (0xA1, 0x62, 0x07),
            ),
            "quote" | "cite" | "引用" => (
                "quote",
                "Quote",
                (0x9C, 0xA3, 0xAF),
                (0x52, 0x52, 0x5B),
            ),
            _ => (
                "note",
                "Note",
                (0x60, 0xA5, 0xFA),
                (0x25, 0x63, 0xEB),
            ),
        };
        let (r, g, b) = if self.dark { rgb_dark } else { rgb_light };
        let accent = Color32::from_rgb(r, g, b);
        let bg = Color32::from_rgba_unmultiplied(r, g, b, if self.dark { 22 } else { 15 });
        let border = Color32::from_rgba_unmultiplied(r, g, b, if self.dark { 72 } else { 58 });
        let header_bg = Color32::from_rgba_unmultiplied(r, g, b, if self.dark { 28 } else { 20 });
        let label = if raw_type.chars().any(|c| !c.is_ascii()) {
            raw_type.trim().to_string()
        } else {
            default_title.to_string()
        };
        CalloutStyle {
            canonical,
            default_title: label,
            accent,
            bg,
            header_bg,
            border,
            is_proof: canonical == "proof",
        }
    }

    pub fn apply_to_ctx(&self, ctx: &egui::Context) {
        let mut style = Style::default();
        let mut visuals = if self.dark {
            Visuals::dark()
        } else {
            Visuals::light()
        };

        visuals.panel_fill = self.bg_editor;
        visuals.window_fill = self.bg_elevated;
        visuals.extreme_bg_color = self.bg_input;
        visuals.faint_bg_color = self.bg_tab_hover;
        visuals.selection.bg_fill = self.bg_selection;
        visuals.selection.stroke = Stroke::new(1.0, self.accent);

        visuals.widgets.noninteractive.bg_fill = self.bg_sidebar;
        visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, self.border);
        visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, self.text_primary);
        visuals.widgets.noninteractive.corner_radius = CornerRadius::same(6);

        visuals.widgets.inactive.bg_fill = self.bg_elevated;
        visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, self.border);
        visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, self.text_secondary);
        visuals.widgets.inactive.corner_radius = CornerRadius::same(6);

        visuals.widgets.hovered.bg_fill = self.bg_tab_hover;
        visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, self.border_strong);
        visuals.widgets.hovered.fg_stroke = Stroke::new(1.0, self.text_primary);
        visuals.widgets.hovered.corner_radius = CornerRadius::same(6);

        visuals.widgets.active.bg_fill = self.accent_soft;
        visuals.widgets.active.bg_stroke = Stroke::new(1.0, self.accent);
        visuals.widgets.active.fg_stroke = Stroke::new(1.0, self.text_primary);
        visuals.widgets.active.corner_radius = CornerRadius::same(6);

        visuals.window_corner_radius = CornerRadius::same(12);
        visuals.window_stroke = Stroke::new(1.0, self.border_strong);
        visuals.popup_shadow = self.popup_shadow();
        visuals.window_shadow = visuals.popup_shadow;
        visuals.menu_corner_radius = CornerRadius::same(8);

        style.visuals = visuals;
        style.spacing.item_spacing = egui::vec2(6.0, 4.0);
        style.spacing.button_padding = egui::vec2(10.0, 5.0);
        style.spacing.scroll.bar_width = 6.0;
        style.spacing.scroll.floating = true;
        style.spacing.scroll.bar_outer_margin = 3.0;
        style.animation_time = 0.08;

        let theme = if self.dark {
            egui::Theme::Dark
        } else {
            egui::Theme::Light
        };
        ctx.set_style_of(theme, style);
        ctx.set_theme(theme);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn discovers_and_loads_local_editor_fonts() {
        let presets = discover_available_fonts();
        assert!(!presets.is_empty());
        assert_eq!(presets[0].id, "system");
        #[cfg(target_os = "macos")]
        {
            assert!(
                presets.len() >= 4,
                "expected multiple local macOS font presets, found {}",
                presets.len()
            );
        }
        let ctx = egui::Context::default();
        register_fonts(&ctx);
        let mut loaded = HashSet::new();
        for p in presets.iter().take(4) {
            ensure_editor_font_loaded(&ctx, p, &mut loaded);
            if p.id == "system" {
                assert!(loaded.is_empty());
            } else {
                assert_eq!(loaded.len(), 1);
                assert!(loaded.contains(&p.id));
            }
        }
        #[cfg(target_os = "macos")]
        {
            ctx.fonts(|f| {
                let defs = f.definitions();
                let cjk_bold = defs.font_data.get("sys_cjk_bold").expect("sys_cjk_bold");
                let cjk_reg = defs
                    .font_data
                    .get("sys_cjk_regular_fallback")
                    .expect("sys_cjk_regular_fallback");
                assert!(
                    Arc::ptr_eq(&cjk_bold.font, &cjk_reg.font),
                    "Hiragino Sans GB faces must share one mapped Blob"
                );
                let custom_keys: Vec<_> = defs
                    .font_data
                    .keys()
                    .filter(|k| k.starts_with("ed_reg_") || k.starts_with("ed_bold_"))
                    .collect();
                assert!(!custom_keys.is_empty());
                let last_id = &presets[3].id;
                assert!(custom_keys
                    .iter()
                    .all(|k| k.starts_with(&format!("ed_reg_{last_id}"))
                        || k.starts_with(&format!("ed_bold_{last_id}"))));
            });
            ensure_editor_font_loaded(&ctx, &presets[0], &mut loaded);
            assert!(loaded.is_empty());
            ctx.fonts(|f| {
                assert!(f
                    .definitions()
                    .font_data
                    .keys()
                    .all(|k| !k.starts_with("ed_reg_") && !k.starts_with("ed_bold_")));
            });
        }
    }
}
