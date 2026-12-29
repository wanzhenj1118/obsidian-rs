use std::collections::HashMap;
use std::hash::{Hash, Hasher};
use std::io::Cursor;

use egui::{ColorImage, Context, TextureHandle, TextureOptions};
use ratex_layout::{layout, to_display_list, validate_layout, LayoutOptions};
use ratex_parser::parse;
use ratex_render::{render_to_png, RenderOptions};
use ratex_types::{Color, MathStyle};

use crate::macros::MacroRegistry;

const MAX_CACHE_ENTRIES: usize = 512;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
struct CacheKey {
    tex_hash: u64,
    macro_fp: u64,
    font_size_d10: u32,
    dpr_d100: u32,
    color_rgb: [u8; 3],
    display_mode: bool,
}

pub struct RenderedMath {
    pub texture: TextureHandle,
    /// Logical width in points.
    pub width_pt: f32,
    /// Logical height in points (ascent + descent + padding).
    pub height_pt: f32,
    /// Logical distance from top of image to baseline.
    pub ascent_pt: f32,
}

enum CacheEntry {
    Ok(RenderedMath),
    Err(String),
}

struct TimedEntry {
    entry: CacheEntry,
    last_used_frame: u64,
}

pub struct MathRenderer {
    cache: HashMap<CacheKey, TimedEntry>,
    frame_counter: u64,
    pub last_render_ms: f32,
    pub rendered_this_frame: usize,
    pub cache_hits_this_frame: usize,
}

impl Default for MathRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl MathRenderer {
    pub fn new() -> Self {
        Self {
            cache: HashMap::new(),
            frame_counter: 0,
            last_render_ms: 0.0,
            rendered_this_frame: 0,
            cache_hits_this_frame: 0,
        }
    }

    pub fn begin_frame(&mut self) {
        self.frame_counter = self.frame_counter.wrapping_add(1);
        self.rendered_this_frame = 0;
        self.cache_hits_this_frame = 0;
    }

    pub fn invalidate_all(&mut self) {
        self.cache.clear();
    }

    pub fn cache_len(&self) -> usize {
        self.cache.len()
    }

    pub fn get_or_render(
        &mut self,
        ctx: &Context,
        raw_tex: &str,
        macros: &MacroRegistry,
        font_size_pt: f32,
        display_mode: bool,
        ink_rgb: [f32; 3],
        dpr: f32,
    ) -> Result<&RenderedMath, &str> {
        let mut h = std::collections::hash_map::DefaultHasher::new();
        raw_tex.hash(&mut h);
        let tex_hash = h.finish();

        let key = CacheKey {
            tex_hash,
            macro_fp: macros.fingerprint(),
            font_size_d10: (font_size_pt * 10.0).round() as u32,
            dpr_d100: (dpr.clamp(1.0, 4.0) * 100.0).round() as u32,
            color_rgb: [
                (ink_rgb[0].clamp(0.0, 1.0) * 255.0).round() as u8,
                (ink_rgb[1].clamp(0.0, 1.0) * 255.0).round() as u8,
                (ink_rgb[2].clamp(0.0, 1.0) * 255.0).round() as u8,
            ],
            display_mode,
        };

        if let Some(entry) = self.cache.get_mut(&key) {
            entry.last_used_frame = self.frame_counter;
            self.cache_hits_this_frame += 1;
        } else {
            if self.cache.len() >= MAX_CACHE_ENTRIES {
                self.evict_lru();
            }
            let t0 = std::time::Instant::now();
            let expanded = crate::math_symbols::expand_formula(macros, raw_tex);
            let entry = render_formula_to_texture(
                ctx,
                &expanded,
                font_size_pt,
                display_mode,
                ink_rgb,
                dpr.clamp(1.0, 4.0),
                tex_hash,
            );
            let ms = t0.elapsed().as_secs_f32() * 1000.0;
            self.last_render_ms = ms;
            self.rendered_this_frame += 1;
            self.cache.insert(
                key,
                TimedEntry {
                    entry,
                    last_used_frame: self.frame_counter,
                },
            );
        }

        match &self.cache.get(&key).unwrap().entry {
            CacheEntry::Ok(rendered) => Ok(rendered),
            CacheEntry::Err(msg) => Err(msg.as_str()),
        }
    }

    fn evict_lru(&mut self) {
        let remove_count = self.cache.len() / 4;
        if remove_count == 0 {
            return;
        }
        let mut keys_by_age: Vec<(u64, CacheKey)> = self
            .cache
            .iter()
            .map(|(k, v)| (v.last_used_frame, *k))
            .collect();
        keys_by_age.sort_unstable_by_key(|(age, _)| *age);
        for (_, k) in keys_by_age.into_iter().take(remove_count) {
            self.cache.remove(&k);
        }
    }
}

fn render_formula_to_texture(
    ctx: &Context,
    tex: &str,
    font_size_pt: f32,
    display_mode: bool,
    ink_rgb: [f32; 3],
    dpr: f32,
    tex_hash: u64,
) -> CacheEntry {
    let trimmed = tex.trim();
    if trimmed.is_empty() {
        return CacheEntry::Err("空公式".to_string());
    }

    let nodes = match parse(trimmed) {
        Ok(n) => n,
        Err(e) => return CacheEntry::Err(format!("语法错误: {e}")),
    };

    let color = Color::new(ink_rgb[0], ink_rgb[1], ink_rgb[2], 1.0);
    let style = if display_mode {
        MathStyle::Display
    } else {
        MathStyle::Text
    };
    let layout_opts = LayoutOptions::default().with_style(style).with_color(color);
    let lbox = layout(&nodes, &layout_opts);
    if let Err(e) = validate_layout(&lbox) {
        return CacheEntry::Err(format!("布局超限: {e}"));
    }
    let mut display_list = to_display_list(&lbox);
    let stix_overlays = crate::math_symbols::extract_stix_glyph_overlays(&mut display_list);

    let padding_pt = if display_mode { 6.0 } else { 2.0 };
    let render_opts = RenderOptions {
        font_size: font_size_pt,
        padding: padding_pt,
        background_color: Color::new(0.0, 0.0, 0.0, 0.0),
        font_dir: String::new(),
        device_pixel_ratio: dpr,
    };

    let png_bytes = match render_to_png(&display_list, &render_opts) {
        Ok(bytes) => bytes,
        Err(e) => return CacheEntry::Err(format!("渲染错误: {e}")),
    };

    let (w, h, mut rgba) = match decode_png_rgba(&png_bytes) {
        Ok(img) => img,
        Err(e) => return CacheEntry::Err(format!("解码错误: {e}")),
    };

    if w == 0 || h == 0 {
        return CacheEntry::Err("空图像".to_string());
    }

    if !stix_overlays.is_empty() {
        crate::math_symbols::composite_stix_glyphs(
            &mut rgba,
            w,
            h,
            font_size_pt * dpr,
            padding_pt * dpr,
            &stix_overlays,
        );
    }

    let color_image = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
    let texture = ctx.load_texture(
        format!("math_{tex_hash:x}_{}", if display_mode { "d" } else { "i" }),
        color_image,
        TextureOptions::LINEAR,
    );

    let width_pt = w as f32 / dpr;
    let height_pt = h as f32 / dpr;
    let ascent_pt = (display_list.height as f32 * font_size_pt) + padding_pt;

    CacheEntry::Ok(RenderedMath {
        texture,
        width_pt,
        height_pt,
        ascent_pt,
    })
}

fn decode_png_rgba(png_bytes: &[u8]) -> Result<(u32, u32, Vec<u8>), String> {
    let mut decoder = png::Decoder::new(Cursor::new(png_bytes));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder.read_info().map_err(|e| e.to_string())?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).map_err(|e| e.to_string())?;
    let data = &buf[..info.buffer_size()];

    let rgba = match info.color_type {
        png::ColorType::Rgba => data.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for chunk in data.chunks_exact(3) {
                out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for chunk in data.chunks_exact(2) {
                out.extend_from_slice(&[chunk[0], chunk[0], chunk[0], chunk[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((info.width * info.height * 4) as usize);
            for &g in data {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        other => return Err(format!("Unsupported PNG color type: {other:?}")),
    };

    Ok((info.width, info.height, rgba))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verify_ratex_baseline_and_ink_bounds() {
        for tex in ["x", "X", "Z_j", r"\frac{a}{b}", r"e^{i\pi} + 1 = 0"] {
            let nodes = parse(tex).unwrap();
            let opts = LayoutOptions::default()
                .with_style(MathStyle::Text)
                .with_color(Color::new(1.0, 1.0, 1.0, 1.0));
            let lbox = layout(&nodes, &opts);
            let dl = to_display_list(&lbox);
            let font_size = 19.2_f32;
            let pad = 2.0_f32;
            let dpr = 2.0_f32;
            let png = render_to_png(
                &dl,
                &RenderOptions {
                    font_size,
                    padding: pad,
                    background_color: Color::new(0.0, 0.0, 0.0, 0.0),
                    font_dir: String::new(),
                    device_pixel_ratio: dpr,
                },
            )
            .unwrap();
            let (w, h, rgba) = decode_png_rgba(&png).unwrap();
            let mut min_y = h;
            let mut max_y = 0u32;
            for y in 0..h {
                for x in 0..w {
                    if rgba[((y * w + x) * 4 + 3) as usize] > 20 {
                        min_y = min_y.min(y);
                        max_y = max_y.max(y);
                    }
                }
            }
            let height_pt = h as f32 / dpr;
            let ascent_pt = dl.height as f32 * font_size + pad;
            let ink_top = min_y as f32 / dpr;
            let ink_bot = max_y as f32 / dpr;
            assert!(ink_top >= 0.0 && ink_bot <= height_pt);
            if dl.depth == 0.0 {
                assert!(
                    (ascent_pt - ink_bot).abs() <= 1.0,
                    "baseline should match ink bottom for {tex}: ascent={ascent_pt}, ink_bot={ink_bot}"
                );
            }
        }
    }
}
