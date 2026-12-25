use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::SystemTime;

use egui::{ColorImage, Context, TextureHandle, TextureOptions, Vec2};

const MAX_IMAGE_CACHE: usize = 64;
const MAX_PDF_EMBED_CACHE: usize = 24;

pub fn is_image_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| {
            matches!(
                ext.to_ascii_lowercase().as_str(),
                "png" | "jpg" | "jpeg" | "webp" | "gif" | "bmp" | "tif" | "tiff" | "heic"
            )
        })
}

pub fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown" | "txt"))
}

/// Resolve an embed target (`![[foo.png]]`, `![alt](../figs/bar.png)`, `![[paper.pdf#page=3]]`)
/// against the active file's parent directory, the vault root, and finally a vault-wide stem/name lookup.
pub fn resolve_embed_path(
    raw_target: &str,
    current_file: Option<&Path>,
    vault_root: Option<&Path>,
) -> Option<PathBuf> {
    let (clean_path, _page) = crate::document::parse_page_fragment(raw_target);
    let normalized = clean_path.replace('\\', "/");
    let trimmed = normalized.trim();
    if trimmed.is_empty() {
        return None;
    }

    let as_path = Path::new(trimmed);
    if as_path.is_absolute() && as_path.is_file() {
        return Some(as_path.to_path_buf());
    }
    if let Some(dir) = current_file.and_then(|p| p.parent()) {
        let p = dir.join(trimmed);
        if p.is_file() {
            return Some(p);
        }
        if Path::new(trimmed).extension().is_none() {
            let with_md = dir.join(format!("{trimmed}.md"));
            if with_md.is_file() {
                return Some(with_md);
            }
        }
    }
    if let Some(root) = vault_root {
        let rel = trimmed.trim_start_matches('/');
        let p = root.join(rel);
        if p.is_file() {
            return Some(p);
        }
        if Path::new(rel).extension().is_none() {
            let with_md = root.join(format!("{rel}.md"));
            if with_md.is_file() {
                return Some(with_md);
            }
        }
        // Vault-wide attachment / note filename search (matching Obsidian behavior)
        if let Some(found) = find_file_in_vault(root, trimmed, 0, 8) {
            return Some(found);
        }
    }
    None
}

fn find_file_in_vault(dir: &Path, target: &str, depth: usize, max_depth: usize) -> Option<PathBuf> {
    if depth > max_depth {
        return None;
    }
    let target_lower = target.to_lowercase();
    let target_md = format!("{target_lower}.md");
    let target_base = Path::new(target)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(target)
        .to_lowercase();

    let entries = std::fs::read_dir(dir).ok()?;
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "target" || name == "node_modules" {
            continue;
        }
        if p.is_dir() {
            subdirs.push(p);
        } else {
            let nl = name.to_lowercase();
            let stem = p
                .file_stem()
                .and_then(|s| s.to_str())
                .unwrap_or("")
                .to_lowercase();
            if nl == target_lower || nl == target_base || nl == target_md || stem == target_lower {
                return Some(p);
            }
        }
    }
    for d in subdirs {
        if let Some(found) = find_file_in_vault(&d, target, depth + 1, max_depth) {
            return Some(found);
        }
    }
    None
}

#[derive(Clone)]
pub struct CachedImage {
    pub texture: TextureHandle,
    pub size_px: Vec2,
    mtime: Option<SystemTime>,
    last_used: u64,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct PdfEmbedKey {
    path: PathBuf,
    page_0based: usize,
    width_px: u32,
    dark_invert: bool,
}

struct PdfEmbedJob {
    key: PdfEmbedKey,
    ctx: Context,
    viewport_id: egui::ViewportId,
}

struct PdfEmbedResult {
    key: PdfEmbedKey,
    result: Result<(u32, u32, Vec<u8>, usize, Vec2), String>,
}

enum PdfEmbedEntry {
    Ready {
        texture: TextureHandle,
        size_px: Vec2,
        total_pages: usize,
        last_used: u64,
    },
    Failed {
        error: String,
        last_used: u64,
    },
}

pub struct PdfEmbedSnapshot {
    pub texture: Option<TextureHandle>,
    pub size_px: Vec2,
    pub total_pages: usize,
    pub error: Option<String>,
}

pub struct MediaRenderer {
    frame: u64,
    images: HashMap<PathBuf, Result<CachedImage, (String, Option<SystemTime>, u64)>>,
    pdf_embeds: HashMap<PdfEmbedKey, PdfEmbedEntry>,
    pdf_page_counts: HashMap<PathBuf, usize>,
    pdf_in_flight: HashSet<PdfEmbedKey>,
    /// Per-embed ephemeral page override keyed by `(doc_path, block_byte_start)`.
    pdf_page_overrides: HashMap<(PathBuf, usize), usize>,
    /// Per-embed ephemeral dark-invert override.
    pdf_invert_overrides: HashMap<(PathBuf, usize), bool>,
    job_tx: Option<Sender<PdfEmbedJob>>,
    res_rx: Option<Receiver<PdfEmbedResult>>,
}

impl Default for MediaRenderer {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaRenderer {
    pub fn new() -> Self {
        let (jtx, jrx) = mpsc::channel::<PdfEmbedJob>();
        let (rtx, rrx) = mpsc::channel::<PdfEmbedResult>();
        let spawned = std::thread::Builder::new()
            .name("pdf-embed".to_string())
            .spawn(move || {
                while let Ok(job) = jrx.recv() {
                    let res = crate::pdf_viewer::render_pdf_page_rgba(
                        &job.key.path,
                        job.key.page_0based,
                        job.key.width_px,
                        job.key.dark_invert,
                    );
                    let ctx = job.ctx.clone();
                    let viewport_id = job.viewport_id;
                    if rtx.send(PdfEmbedResult { key: job.key, result: res }).is_err() {
                        break;
                    }
                    ctx.request_repaint_of(viewport_id);
                }
            })
            .is_ok();

        Self {
            frame: 0,
            images: HashMap::new(),
            pdf_embeds: HashMap::new(),
            pdf_page_counts: HashMap::new(),
            pdf_in_flight: HashSet::new(),
            pdf_page_overrides: HashMap::new(),
            pdf_invert_overrides: HashMap::new(),
            job_tx: if spawned { Some(jtx) } else { None },
            res_rx: if spawned { Some(rrx) } else { None },
        }
    }

    pub fn begin_frame(&mut self, ctx: &Context) {
        self.frame = self.frame.wrapping_add(1);
        let mut results = Vec::new();
        if let Some(rx) = &self.res_rx {
            while let Ok(r) = rx.try_recv() {
                results.push(r);
            }
        }
        for r in results {
            self.pdf_in_flight.remove(&r.key);
            match r.result {
                Ok((w, h, rgba, total_pages, _pt)) => {
                    self.pdf_page_counts.insert(r.key.path.clone(), total_pages);
                    let img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                    let tex = ctx.load_texture(
                        format!("pdf_embed:{}:{}", r.key.path.display(), r.key.page_0based),
                        img,
                        TextureOptions::LINEAR,
                    );
                    self.pdf_embeds.insert(
                        r.key,
                        PdfEmbedEntry::Ready {
                            texture: tex,
                            size_px: Vec2::new(w as f32, h as f32),
                            total_pages,
                            last_used: self.frame,
                        },
                    );
                }
                Err(error) => {
                    self.pdf_embeds.insert(
                        r.key,
                        PdfEmbedEntry::Failed {
                            error,
                            last_used: self.frame,
                        },
                    );
                }
            }
        }
        self.evict_if_needed();
    }

    fn evict_if_needed(&mut self) {
        if self.images.len() > MAX_IMAGE_CACHE {
            let mut items: Vec<(PathBuf, u64)> = self
                .images
                .iter()
                .map(|(k, v)| {
                    let lu = match v {
                        Ok(c) => c.last_used,
                        Err((_, _, t)) => *t,
                    };
                    (k.clone(), lu)
                })
                .collect();
            items.sort_by_key(|(_, lu)| *lu);
            let remove_n = self.images.len() - MAX_IMAGE_CACHE;
            for (k, _) in items.into_iter().take(remove_n) {
                self.images.remove(&k);
            }
        }
        if self.pdf_embeds.len() > MAX_PDF_EMBED_CACHE {
            let mut items: Vec<(PdfEmbedKey, u64)> = self
                .pdf_embeds
                .iter()
                .map(|(k, v)| {
                    let lu = match v {
                        PdfEmbedEntry::Ready { last_used, .. } => *last_used,
                        PdfEmbedEntry::Failed { last_used, .. } => *last_used,
                    };
                    (k.clone(), lu)
                })
                .collect();
            items.sort_by_key(|(_, lu)| *lu);
            let remove_n = self.pdf_embeds.len() - MAX_PDF_EMBED_CACHE;
            for (k, _) in items.into_iter().take(remove_n) {
                self.pdf_embeds.remove(&k);
            }
        }
    }

    pub fn get_image(&mut self, ctx: &Context, path: &Path) -> Result<(TextureHandle, Vec2), String> {
        let mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
        if let Some(entry) = self.images.get_mut(path) {
            match entry {
                Ok(cached) if cached.mtime == mtime => {
                    cached.last_used = self.frame;
                    return Ok((cached.texture.clone(), cached.size_px));
                }
                Err((msg, cached_mtime, last_used)) if *cached_mtime == mtime => {
                    *last_used = self.frame;
                    return Err(msg.clone());
                }
                _ => {}
            }
        }

        match decode_image_rgba(path, 2000) {
            Ok((w, h, rgba)) => {
                let img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                let tex = ctx.load_texture(
                    format!("img:{}", path.display()),
                    img,
                    TextureOptions::LINEAR,
                );
                let sz = Vec2::new(w as f32, h as f32);
                self.images.insert(
                    path.to_path_buf(),
                    Ok(CachedImage {
                        texture: tex.clone(),
                        size_px: sz,
                        mtime,
                        last_used: self.frame,
                    }),
                );
                Ok((tex, sz))
            }
            Err(e) => {
                self.images
                    .insert(path.to_path_buf(), Err((e.clone(), mtime, self.frame)));
                Err(e)
            }
        }
    }

    pub fn embed_page_override(&self, doc_path: &Path, block_start: usize, default_page_0: usize) -> usize {
        self.pdf_page_overrides
            .get(&(doc_path.to_path_buf(), block_start))
            .copied()
            .unwrap_or(default_page_0)
    }

    pub fn set_embed_page_override(&mut self, doc_path: &Path, block_start: usize, page_0: usize) {
        self.pdf_page_overrides
            .insert((doc_path.to_path_buf(), block_start), page_0);
    }

    pub fn embed_invert_override(&self, doc_path: &Path, block_start: usize, default_invert: bool) -> bool {
        self.pdf_invert_overrides
            .get(&(doc_path.to_path_buf(), block_start))
            .copied()
            .unwrap_or(default_invert)
    }

    pub fn toggle_embed_invert(&mut self, doc_path: &Path, block_start: usize, current: bool) {
        self.pdf_invert_overrides
            .insert((doc_path.to_path_buf(), block_start), !current);
    }

    pub fn get_pdf_embed(
        &mut self,
        ctx: &Context,
        path: &Path,
        page_0based: usize,
        width_px: u32,
        dark_invert: bool,
    ) -> PdfEmbedSnapshot {
        let bucket_w = ((width_px.max(200) + 63) / 64) * 64;
        let bucket_w = bucket_w.clamp(256, 1600);
        let key = PdfEmbedKey {
            path: path.to_path_buf(),
            page_0based,
            width_px: bucket_w,
            dark_invert,
        };
        if let Some(entry) = self.pdf_embeds.get_mut(&key) {
            return match entry {
                PdfEmbedEntry::Ready {
                    texture,
                    size_px,
                    total_pages,
                    last_used,
                } => {
                    *last_used = self.frame;
                    PdfEmbedSnapshot {
                        texture: Some(texture.clone()),
                        size_px: *size_px,
                        total_pages: *total_pages,
                        error: None,
                    }
                }
                PdfEmbedEntry::Failed { error, last_used } => {
                    *last_used = self.frame;
                    PdfEmbedSnapshot {
                        texture: None,
                        size_px: Vec2::new(bucket_w as f32, bucket_w as f32 * 1.3),
                        total_pages: 0,
                        error: Some(error.clone()),
                    }
                }
            };
        }

        if !self.pdf_in_flight.contains(&key) {
            if let Some(tx) = &self.job_tx {
                self.pdf_in_flight.insert(key.clone());
                let _ = tx.send(PdfEmbedJob {
                    key,
                    ctx: ctx.clone(),
                    viewport_id: ctx.viewport_id(),
                });
            }
        }
        let known_pages = self.pdf_page_counts.get(path).copied().unwrap_or(0);
        PdfEmbedSnapshot {
            texture: None,
            size_px: Vec2::new(bucket_w as f32, bucket_w as f32 * 1.29),
            total_pages: known_pages,
            error: None,
        }
    }
}

/// Decode an image file (PNG, JPEG, WebP, GIF, BMP, TIFF, HEIC on macOS via ImageIO; PNG fallback elsewhere).
/// Automatically downscales very large images so `max(w, h) <= max_dim`.
pub fn decode_image_rgba(path: &Path, max_dim: u32) -> Result<(u32, u32, Vec<u8>), String> {
    #[cfg(target_os = "macos")]
    {
        if let Ok(decoded) = imageio_decode_rgba(path, max_dim) {
            return Ok(decoded);
        }
    }
    decode_png_fallback(path, max_dim)
}

fn decode_png_fallback(path: &Path, _max_dim: u32) -> Result<(u32, u32, Vec<u8>), String> {
    let data = std::fs::read(path).map_err(|e| format!("无法读取图片: {e}"))?;
    let mut decoder = png::Decoder::new(std::io::Cursor::new(&data));
    decoder.set_transformations(png::Transformations::normalize_to_color8());
    let mut reader = decoder
        .read_info()
        .map_err(|e| format!("图片解码失败: {e}"))?;
    let mut buf = vec![0; reader.output_buffer_size()];
    let info = reader
        .next_frame(&mut buf)
        .map_err(|e| format!("图片帧读取失败: {e}"))?;
    let bytes = &buf[..info.buffer_size()];
    let w = info.width;
    let h = info.height;
    let rgba = match info.color_type {
        png::ColorType::Rgba => bytes.to_vec(),
        png::ColorType::Rgb => {
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for chunk in bytes.chunks_exact(3) {
                out.extend_from_slice(&[chunk[0], chunk[1], chunk[2], 255]);
            }
            out
        }
        png::ColorType::GrayscaleAlpha => {
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for chunk in bytes.chunks_exact(2) {
                out.extend_from_slice(&[chunk[0], chunk[0], chunk[0], chunk[1]]);
            }
            out
        }
        png::ColorType::Grayscale => {
            let mut out = Vec::with_capacity((w * h * 4) as usize);
            for &g in bytes {
                out.extend_from_slice(&[g, g, g, 255]);
            }
            out
        }
        png::ColorType::Indexed => return Err("不支持的索引色 PNG".to_string()),
    };
    Ok((w, h, rgba))
}

#[cfg(target_os = "macos")]
fn imageio_decode_rgba(path: &Path, max_dim: u32) -> Result<(u32, u32, Vec<u8>), String> {
    use std::ffi::c_void;
    use std::os::unix::ffi::OsStrExt;

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGPoint {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGSize {
        width: f64,
        height: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct CGRect {
        origin: CGPoint,
        size: CGSize,
    }

    type CFURLRef = *const c_void;
    type CGImageSourceRef = *mut c_void;
    type CGImageRef = *mut c_void;
    type CGColorSpaceRef = *mut c_void;
    type CGContextRef = *mut c_void;

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        fn CGImageSourceCreateWithURL(url: CFURLRef, options: *const c_void) -> CGImageSourceRef;
        fn CGImageSourceCreateImageAtIndex(
            isrc: CGImageSourceRef,
            index: usize,
            options: *const c_void,
        ) -> CGImageRef;
    }
    #[link(name = "CoreGraphics", kind = "framework")]
    unsafe extern "C" {
        fn CGImageGetWidth(image: CGImageRef) -> usize;
        fn CGImageGetHeight(image: CGImageRef) -> usize;
        fn CGImageRelease(image: CGImageRef);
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
        fn CGContextDrawImage(ctx: CGContextRef, rect: CGRect, image: CGImageRef);
        fn CGContextSetInterpolationQuality(ctx: CGContextRef, quality: i32);
    }
    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFURLCreateFromFileSystemRepresentation(
            alloc: *const c_void,
            buf: *const u8,
            len: isize,
            is_dir: u8,
        ) -> CFURLRef;
        fn CFRelease(cf: *const c_void);
    }

    let raw_bytes = path.as_os_str().as_bytes();
    unsafe {
        let url = CFURLCreateFromFileSystemRepresentation(
            std::ptr::null(),
            raw_bytes.as_ptr(),
            raw_bytes.len() as isize,
            0,
        );
        if url.is_null() {
            return Err("无法构造图片 URL".to_string());
        }
        let src = CGImageSourceCreateWithURL(url, std::ptr::null());
        CFRelease(url);
        if src.is_null() {
            return Err("ImageIO 无法识别图片格式".to_string());
        }
        let img = CGImageSourceCreateImageAtIndex(src, 0, std::ptr::null());
        CFRelease(src);
        if img.is_null() {
            return Err("无法解码图片内容".to_string());
        }

        let orig_w = CGImageGetWidth(img);
        let orig_h = CGImageGetHeight(img);
        if orig_w == 0 || orig_h == 0 {
            CGImageRelease(img);
            return Err("图片尺寸无效".to_string());
        }
        let max_d = max_dim as f64;
        let scale = if orig_w.max(orig_h) as f64 > max_d {
            max_d / orig_w.max(orig_h) as f64
        } else {
            1.0
        };
        let w = ((orig_w as f64 * scale).round() as usize).max(1);
        let h = ((orig_h as f64 * scale).round() as usize).max(1);
        let mut rgba = vec![0u8; w * h * 4];
        let cs = CGColorSpaceCreateDeviceRGB();
        // kCGImageAlphaPremultipliedLast (1)
        let cg_ctx = CGBitmapContextCreate(rgba.as_mut_ptr() as *mut c_void, w, h, 8, w * 4, cs, 1);
        CGColorSpaceRelease(cs);
        if cg_ctx.is_null() {
            CGImageRelease(img);
            return Err("无法创建位图上下文".to_string());
        }
        CGContextSetInterpolationQuality(cg_ctx, 3); // High
        CGContextDrawImage(
            cg_ctx,
            CGRect {
                origin: CGPoint { x: 0.0, y: 0.0 },
                size: CGSize {
                    width: w as f64,
                    height: h as f64,
                },
            },
            img,
        );
        CGContextRelease(cg_ctx);
        CGImageRelease(img);

        // Un-premultiply RGB so egui ColorImage::from_rgba_unmultiplied renders alpha accurately
        for px in rgba.chunks_exact_mut(4) {
            let a = px[3];
            if a > 0 && a < 255 {
                let af = a as f32 / 255.0;
                px[0] = ((px[0] as f32 / af).round()).clamp(0.0, 255.0) as u8;
                px[1] = ((px[1] as f32 / af).round()).clamp(0.0, 255.0) as u8;
                px[2] = ((px[2] as f32 / af).round()).clamp(0.0, 255.0) as u8;
            }
        }

        Ok((w as u32, h as u32, rgba))
    }
}

/// Extract a concise preview snippet from another Markdown note (optionally scoped to a `#heading` anchor)
/// for `![[note]]` / `![[note#heading]]` transclusion cards.
pub fn load_note_transclusion(path: &Path, anchor: Option<&str>) -> Option<(String, Vec<String>)> {
    let text = std::fs::read_to_string(path).ok()?;
    let doc = crate::document::Document::new(&text);
    let title = path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("笔记")
        .to_string();

    let lines: Vec<&str> = text.lines().collect();
    if let Some(anc) = anchor.filter(|a| !a.trim().is_empty()) {
        if let Some(byte_pos) = doc.find_heading_byte(anc) {
            let start_line = doc.rope.byte_to_line(byte_pos);
            let start_level = doc
                .blocks
                .iter()
                .find(|b| b.start_line == start_line)
                .and_then(|b| match b.kind {
                    crate::document::BlockKind::Heading { level, .. } => Some(level),
                    _ => None,
                });
            let mut out = Vec::new();
            for (offset, l) in lines.iter().skip(start_line).enumerate() {
                if offset > 0 {
                    if let Some(sl) = start_level {
                        let hashes = l.bytes().take_while(|&b| b == b'#').count();
                        if hashes > 0 && hashes <= sl as usize && l.as_bytes().get(hashes) == Some(&b' ') {
                            break;
                        }
                    }
                }
                let trimmed = l.trim();
                if !trimmed.is_empty() {
                    out.push(trimmed.to_string());
                }
                if out.len() >= 10 {
                    break;
                }
            }
            return Some((format!("{title} #{}", anc.trim_start_matches('#')), out));
        }
    }

    let preview: Vec<String> = lines
        .iter()
        .map(|l| l.trim())
        .filter(|l| !l.is_empty())
        .take(8)
        .map(|l| l.to_string())
        .collect();
    Some((title, preview))
}
