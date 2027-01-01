use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant, SystemTime};

use egui::{ColorImage, Context, TextureHandle, TextureOptions, Vec2};

const MAX_IMAGE_CACHE: usize = 64;
const MAX_IMAGE_CACHE_BYTES: usize = 96 * 1024 * 1024;
const MAX_PDF_EMBED_CACHE: usize = 24;
const MAX_PDF_EMBED_CACHE_BYTES: usize = 64 * 1024 * 1024;
const MAX_TRANSCLUSION_CACHE: usize = 64;
const MAX_RESOLVE_CACHE: usize = 512;
const EXTERNAL_MTIME_POLL_INTERVAL: Duration = Duration::from_secs(2);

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

pub fn is_external_media_url(target: &str) -> bool {
    let low = target.trim().to_ascii_lowercase();
    low.starts_with("http://")
        || low.starts_with("https://")
        || low.starts_with("data:")
}

/// Returns `true` when a raw Markdown/wikilink embed target (possibly with `#fragment`
/// or percent-encoding) names a local image file.
pub fn is_image_target(raw_target: &str) -> bool {
    let (clean_path, _page) = crate::document::parse_page_fragment(raw_target);
    let trimmed = clean_path.trim();
    if trimmed.is_empty() || is_external_media_url(trimmed) {
        return false;
    }
    if is_image_path(Path::new(trimmed)) {
        return true;
    }
    if trimmed.contains('%') {
        let decoded = crate::document::percent_decode(trimmed);
        return is_image_path(Path::new(decoded.trim()));
    }
    false
}

pub fn is_markdown_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| matches!(ext.to_ascii_lowercase().as_str(), "md" | "markdown" | "txt"))
}

/// Resolve an embed target (`![[foo.png]]`, `![alt](../figs/bar.png)`, `![[paper.pdf#page=3]]`)
/// against the active file's parent directory, the vault root, and finally a vault-wide stem/name lookup.
/// Handles both raw spaces and percent-encoded paths (`%20`, UTF-8 `%E4%...`).
pub fn resolve_embed_path(
    raw_target: &str,
    current_file: Option<&Path>,
    vault_root: Option<&Path>,
) -> Option<PathBuf> {
    let (clean_path, _page) = crate::document::parse_page_fragment(raw_target);
    let normalized = clean_path.replace('\\', "/");
    let trimmed = normalized.trim();
    if trimmed.is_empty() || is_external_media_url(trimmed) {
        return None;
    }

    if let Some(found) = resolve_embed_path_once(trimmed, current_file, vault_root) {
        return Some(found);
    }
    if trimmed.contains('%') {
        let decoded = crate::document::percent_decode(trimmed);
        let dec_trimmed = decoded.trim();
        if dec_trimmed != trimmed && !dec_trimmed.is_empty() {
            return resolve_embed_path_once(dec_trimmed, current_file, vault_root);
        }
    }
    None
}

fn resolve_embed_path_once(
    trimmed: &str,
    current_file: Option<&Path>,
    vault_root: Option<&Path>,
) -> Option<PathBuf> {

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
    bytes: usize,
    mtime: Option<SystemTime>,
    last_mtime_check: Instant,
    last_used: u64,
}

enum ImageEntry {
    Ready(CachedImage),
    Failed {
        error: String,
        mtime: Option<SystemTime>,
        last_mtime_check: Instant,
        last_used: u64,
    },
}

pub enum ImageSnapshot {
    Ready { texture: TextureHandle, size_px: Vec2 },
    Loading,
    Failed(String),
}

struct ImageDecodeJob {
    path: PathBuf,
    generation: u64,
    ctx: Context,
    viewport_id: egui::ViewportId,
}

struct ImageDecodeResult {
    path: PathBuf,
    generation: u64,
    mtime: Option<SystemTime>,
    result: Result<(u32, u32, Vec<u8>), String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct ResolveKey {
    target: String,
    current_dir: Option<PathBuf>,
    vault_root: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct TransclusionKey {
    path: PathBuf,
    anchor: Option<String>,
}

struct TransclusionEntry {
    value: Option<(String, Vec<String>)>,
    mtime: Option<SystemTime>,
    last_mtime_check: Instant,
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
    generation: u64,
    ctx: Context,
    viewport_id: egui::ViewportId,
}

struct PdfEmbedResult {
    key: PdfEmbedKey,
    generation: u64,
    result: Result<(u32, u32, Vec<u8>, usize, Vec2), String>,
}

enum PdfEmbedEntry {
    Ready {
        texture: TextureHandle,
        size_px: Vec2,
        bytes: usize,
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
    vault_root: Option<PathBuf>,
    path_gen: HashMap<PathBuf, u64>,
    global_gen: u64,
    resolve_cache: HashMap<ResolveKey, (Option<PathBuf>, u64)>,
    images: HashMap<PathBuf, ImageEntry>,
    image_in_flight: HashSet<PathBuf>,
    transclusions: HashMap<TransclusionKey, TransclusionEntry>,
    pdf_embeds: HashMap<PdfEmbedKey, PdfEmbedEntry>,
    pdf_page_counts: HashMap<PathBuf, usize>,
    pdf_in_flight: HashSet<PdfEmbedKey>,
    /// Per-embed ephemeral page override keyed by `(doc_path, block_byte_start)`.
    pdf_page_overrides: HashMap<(PathBuf, usize), usize>,
    /// Per-embed ephemeral dark-invert override.
    pdf_invert_overrides: HashMap<(PathBuf, usize), bool>,
    img_job_tx: Option<Sender<ImageDecodeJob>>,
    img_res_rx: Option<Receiver<ImageDecodeResult>>,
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
                    if rtx
                        .send(PdfEmbedResult {
                            key: job.key,
                            generation: job.generation,
                            result: res,
                        })
                        .is_err()
                    {
                        break;
                    }
                    ctx.request_repaint_of(viewport_id);
                }
            })
            .is_ok();

        let (ijtx, ijrx) = mpsc::channel::<ImageDecodeJob>();
        let (irtx, irrx) = mpsc::channel::<ImageDecodeResult>();
        let img_spawned = std::thread::Builder::new()
            .name("image-decode".to_string())
            .spawn(move || {
                while let Ok(job) = ijrx.recv() {
                    let mtime = std::fs::metadata(&job.path).ok().and_then(|m| m.modified().ok());
                    let res = decode_image_rgba(&job.path, 2000);
                    let ctx = job.ctx.clone();
                    let viewport_id = job.viewport_id;
                    if irtx
                        .send(ImageDecodeResult {
                            path: job.path,
                            generation: job.generation,
                            mtime,
                            result: res,
                        })
                        .is_err()
                    {
                        break;
                    }
                    ctx.request_repaint_of(viewport_id);
                }
            })
            .is_ok();

        Self {
            frame: 0,
            vault_root: None,
            path_gen: HashMap::new(),
            global_gen: 0,
            resolve_cache: HashMap::new(),
            images: HashMap::new(),
            image_in_flight: HashSet::new(),
            transclusions: HashMap::new(),
            pdf_embeds: HashMap::new(),
            pdf_page_counts: HashMap::new(),
            pdf_in_flight: HashSet::new(),
            pdf_page_overrides: HashMap::new(),
            pdf_invert_overrides: HashMap::new(),
            img_job_tx: if img_spawned { Some(ijtx) } else { None },
            img_res_rx: if img_spawned { Some(irrx) } else { None },
            job_tx: if spawned { Some(jtx) } else { None },
            res_rx: if spawned { Some(rrx) } else { None },
        }
    }

    pub fn set_vault_root(&mut self, root: Option<PathBuf>) {
        self.vault_root = root;
        self.resolve_cache.clear();
        self.transclusions.clear();
        self.images.clear();
        self.pdf_embeds.clear();
        self.pdf_page_counts.clear();
        self.path_gen.clear();
        self.global_gen = self.global_gen.wrapping_add(1);
    }

    pub fn invalidate_resolved_paths(&mut self) {
        self.resolve_cache.clear();
    }

    pub fn invalidate_paths(&mut self, paths: &[PathBuf]) {
        if paths.is_empty() {
            return;
        }
        let mut touched: HashSet<PathBuf> = HashSet::new();
        for p in paths {
            touched.insert(p.clone());
            let entry = self.path_gen.entry(p.clone()).or_insert(0);
            *entry = (*entry).max(self.global_gen).wrapping_add(1);
            self.images.remove(p);
            self.pdf_page_counts.remove(p);
        }
        self.transclusions.retain(|k, _| !touched.contains(&k.path));
        self.pdf_embeds.retain(|k, _| !touched.contains(&k.path));
    }

    fn current_gen(&self, path: &Path) -> u64 {
        self.path_gen.get(path).copied().unwrap_or(self.global_gen)
    }

    fn is_inside_vault(&self, path: &Path) -> bool {
        self.vault_root
            .as_deref()
            .is_some_and(|root| path.starts_with(root))
    }

    pub fn resolve_embed_path_cached(
        &mut self,
        raw_target: &str,
        current_file: Option<&Path>,
        vault_root: Option<&Path>,
    ) -> Option<PathBuf> {
        let key = ResolveKey {
            target: raw_target.to_string(),
            current_dir: current_file.and_then(|p| p.parent()).map(Path::to_path_buf),
            vault_root: vault_root.map(Path::to_path_buf),
        };
        if let Some((cached, last_used)) = self.resolve_cache.get_mut(&key) {
            *last_used = self.frame;
            return cached.clone();
        }
        let resolved = resolve_embed_path(raw_target, current_file, vault_root);
        self.resolve_cache.insert(key, (resolved.clone(), self.frame));
        resolved
    }

    pub fn begin_frame(&mut self, ctx: &Context) {
        self.frame = self.frame.wrapping_add(1);

        let mut img_results = Vec::new();
        if let Some(rx) = &self.img_res_rx {
            while let Ok(r) = rx.try_recv() {
                img_results.push(r);
            }
        }
        for r in img_results {
            self.image_in_flight.remove(&r.path);
            if r.generation != self.current_gen(&r.path) {
                continue;
            }
            let now = Instant::now();
            match r.result {
                Ok((w, h, rgba)) => {
                    let bytes = rgba.len();
                    let img = ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &rgba);
                    let tex = ctx.load_texture(
                        format!("img:{}", r.path.display()),
                        img,
                        TextureOptions::LINEAR,
                    );
                    self.images.insert(
                        r.path,
                        ImageEntry::Ready(CachedImage {
                            texture: tex,
                            size_px: Vec2::new(w as f32, h as f32),
                            bytes,
                            mtime: r.mtime,
                            last_mtime_check: now,
                            last_used: self.frame,
                        }),
                    );
                }
                Err(error) => {
                    self.images.insert(
                        r.path,
                        ImageEntry::Failed {
                            error,
                            mtime: r.mtime,
                            last_mtime_check: now,
                            last_used: self.frame,
                        },
                    );
                }
            }
        }

        let mut results = Vec::new();
        if let Some(rx) = &self.res_rx {
            while let Ok(r) = rx.try_recv() {
                results.push(r);
            }
        }
        for r in results {
            self.pdf_in_flight.remove(&r.key);
            if r.generation != self.current_gen(&r.key.path) {
                continue;
            }
            match r.result {
                Ok((w, h, rgba, total_pages, _pt)) => {
                    let bytes = rgba.len();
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
                            bytes,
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
        let mut img_bytes: usize = self
            .images
            .values()
            .map(|v| match v {
                ImageEntry::Ready(c) => c.bytes,
                ImageEntry::Failed { .. } => 0,
            })
            .sum();
        if self.images.len() > MAX_IMAGE_CACHE || img_bytes > MAX_IMAGE_CACHE_BYTES {
            let mut items: Vec<(PathBuf, u64, usize)> = self
                .images
                .iter()
                .map(|(k, v)| match v {
                    ImageEntry::Ready(c) => (k.clone(), c.last_used, c.bytes),
                    ImageEntry::Failed { last_used, .. } => (k.clone(), *last_used, 0),
                })
                .collect();
            items.sort_by_key(|(_, lu, _)| *lu);
            let mut remaining = self.images.len();
            for (k, _, b) in items {
                if remaining <= MAX_IMAGE_CACHE && (img_bytes <= MAX_IMAGE_CACHE_BYTES || remaining <= 1) {
                    break;
                }
                self.images.remove(&k);
                remaining -= 1;
                img_bytes = img_bytes.saturating_sub(b);
            }
        }
        let mut pdf_bytes: usize = self
            .pdf_embeds
            .values()
            .map(|v| match v {
                PdfEmbedEntry::Ready { bytes, .. } => *bytes,
                PdfEmbedEntry::Failed { .. } => 0,
            })
            .sum();
        if self.pdf_embeds.len() > MAX_PDF_EMBED_CACHE || pdf_bytes > MAX_PDF_EMBED_CACHE_BYTES {
            let mut items: Vec<(PdfEmbedKey, u64, usize)> = self
                .pdf_embeds
                .iter()
                .map(|(k, v)| match v {
                    PdfEmbedEntry::Ready {
                        last_used, bytes, ..
                    } => (k.clone(), *last_used, *bytes),
                    PdfEmbedEntry::Failed { last_used, .. } => (k.clone(), *last_used, 0),
                })
                .collect();
            items.sort_by_key(|(_, lu, _)| *lu);
            let mut remaining = self.pdf_embeds.len();
            for (k, _, b) in items {
                if remaining <= MAX_PDF_EMBED_CACHE
                    && (pdf_bytes <= MAX_PDF_EMBED_CACHE_BYTES || remaining <= 1)
                {
                    break;
                }
                self.pdf_embeds.remove(&k);
                remaining -= 1;
                pdf_bytes = pdf_bytes.saturating_sub(b);
            }
        }
        if self.transclusions.len() > MAX_TRANSCLUSION_CACHE {
            let mut items: Vec<(TransclusionKey, u64)> = self
                .transclusions
                .iter()
                .map(|(k, v)| (k.clone(), v.last_used))
                .collect();
            items.sort_by_key(|(_, lu)| *lu);
            let remove_n = self.transclusions.len() - MAX_TRANSCLUSION_CACHE;
            for (k, _) in items.into_iter().take(remove_n) {
                self.transclusions.remove(&k);
            }
        }
        if self.resolve_cache.len() > MAX_RESOLVE_CACHE {
            let mut items: Vec<(ResolveKey, u64)> = self
                .resolve_cache
                .iter()
                .map(|(k, (_, lu))| (k.clone(), *lu))
                .collect();
            items.sort_by_key(|(_, lu)| *lu);
            let remove_n = self.resolve_cache.len() - MAX_RESOLVE_CACHE;
            for (k, _) in items.into_iter().take(remove_n) {
                self.resolve_cache.remove(&k);
            }
        }
    }

    pub fn get_image_async(&mut self, ctx: &Context, path: &Path) -> ImageSnapshot {
        let inside_vault = self.is_inside_vault(path);
        let now = Instant::now();
        let mut stale = false;
        if let Some(entry) = self.images.get_mut(path) {
            let (cached_mtime, last_check) = match entry {
                ImageEntry::Ready(c) => (c.mtime, &mut c.last_mtime_check),
                ImageEntry::Failed {
                    mtime,
                    last_mtime_check,
                    ..
                } => (*mtime, last_mtime_check),
            };
            if !inside_vault && now.duration_since(*last_check) >= EXTERNAL_MTIME_POLL_INTERVAL {
                *last_check = now;
                let disk_mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
                if disk_mtime != cached_mtime {
                    stale = true;
                }
            }
            if !stale {
                return match entry {
                    ImageEntry::Ready(cached) => {
                        cached.last_used = self.frame;
                        ImageSnapshot::Ready {
                            texture: cached.texture.clone(),
                            size_px: cached.size_px,
                        }
                    }
                    ImageEntry::Failed { error, last_used, .. } => {
                        *last_used = self.frame;
                        ImageSnapshot::Failed(error.clone())
                    }
                };
            }
        }
        if stale {
            self.images.remove(path);
            let entry = self.path_gen.entry(path.to_path_buf()).or_insert(0);
            *entry = (*entry).max(self.global_gen).wrapping_add(1);
        }

        if !self.image_in_flight.contains(path) {
            if let Some(tx) = &self.img_job_tx {
                let generation = self.current_gen(path);
                self.image_in_flight.insert(path.to_path_buf());
                let _ = tx.send(ImageDecodeJob {
                    path: path.to_path_buf(),
                    generation,
                    ctx: ctx.clone(),
                    viewport_id: ctx.viewport_id(),
                });
            }
        }
        ImageSnapshot::Loading
    }

    pub fn get_note_transclusion(
        &mut self,
        path: &Path,
        anchor: Option<&str>,
    ) -> Option<(&str, &[String])> {
        let inside_vault = self.is_inside_vault(path);
        let now = Instant::now();
        let key = TransclusionKey {
            path: path.to_path_buf(),
            anchor: anchor.map(str::to_string),
        };
        let mut stale = false;
        if let Some(entry) = self.transclusions.get_mut(&key) {
            if !inside_vault
                && now.duration_since(entry.last_mtime_check) >= EXTERNAL_MTIME_POLL_INTERVAL
            {
                entry.last_mtime_check = now;
                let disk_mtime = std::fs::metadata(path).ok().and_then(|m| m.modified().ok());
                if disk_mtime != entry.mtime {
                    stale = true;
                }
            }
            if !stale {
                entry.last_used = self.frame;
            }
        } else {
            stale = true;
        }
        if stale {
            let mtime = if inside_vault {
                None
            } else {
                std::fs::metadata(path).ok().and_then(|m| m.modified().ok())
            };
            let value = load_note_transclusion(path, anchor);
            self.transclusions.insert(
                key.clone(),
                TransclusionEntry {
                    value,
                    mtime,
                    last_mtime_check: now,
                    last_used: self.frame,
                },
            );
        }
        self.transclusions
            .get(&key)
            .and_then(|e| e.value.as_ref())
            .map(|(title, lines)| (title.as_str(), lines.as_slice()))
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
                    ..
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
                let generation = self.current_gen(&key.path);
                self.pdf_in_flight.insert(key.clone());
                let _ = tx.send(PdfEmbedJob {
                    key,
                    generation,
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
    type CFDictionaryRef = *const c_void;
    type CGImageSourceRef = *mut c_void;
    type CGImageRef = *mut c_void;
    type CGColorSpaceRef = *mut c_void;
    type CGContextRef = *mut c_void;

    const K_CF_NUMBER_SINT32_TYPE: isize = 3;

    #[link(name = "ImageIO", kind = "framework")]
    unsafe extern "C" {
        static kCGImageSourceShouldCache: *const c_void;
        static kCGImageSourceShouldCacheImmediately: *const c_void;
        static kCGImageSourceCreateThumbnailFromImageAlways: *const c_void;
        static kCGImageSourceThumbnailMaxPixelSize: *const c_void;
        static kCGImageSourceCreateThumbnailWithTransform: *const c_void;

        fn CGImageSourceCreateWithURL(url: CFURLRef, options: CFDictionaryRef) -> CGImageSourceRef;
        fn CGImageSourceCreateThumbnailAtIndex(
            isrc: CGImageSourceRef,
            index: usize,
            options: CFDictionaryRef,
        ) -> CGImageRef;
        fn CGImageSourceCreateImageAtIndex(
            isrc: CGImageSourceRef,
            index: usize,
            options: CFDictionaryRef,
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
        static kCFBooleanTrue: *const c_void;
        static kCFBooleanFalse: *const c_void;
        static kCFTypeDictionaryKeyCallBacks: c_void;
        static kCFTypeDictionaryValueCallBacks: c_void;

        fn CFURLCreateFromFileSystemRepresentation(
            alloc: *const c_void,
            buf: *const u8,
            len: isize,
            is_dir: u8,
        ) -> CFURLRef;
        fn CFNumberCreate(
            alloc: *const c_void,
            the_type: isize,
            value_ptr: *const c_void,
        ) -> *const c_void;
        fn CFDictionaryCreate(
            alloc: *const c_void,
            keys: *const *const c_void,
            values: *const *const c_void,
            num_values: isize,
            key_callbacks: *const c_void,
            value_callbacks: *const c_void,
        ) -> CFDictionaryRef;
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

        let src_keys = [kCGImageSourceShouldCache];
        let src_vals = [kCFBooleanFalse];
        let src_opts = CFDictionaryCreate(
            std::ptr::null(),
            src_keys.as_ptr(),
            src_vals.as_ptr(),
            src_keys.len() as isize,
            &raw const kCFTypeDictionaryKeyCallBacks,
            &raw const kCFTypeDictionaryValueCallBacks,
        );
        let src = CGImageSourceCreateWithURL(url, src_opts);
        if !src_opts.is_null() {
            CFRelease(src_opts);
        }
        CFRelease(url);
        if src.is_null() {
            return Err("ImageIO 无法识别图片格式".to_string());
        }

        // Prefer subsampled thumbnail decoding so huge photos/PNGs never materialize
        // a full-resolution RGBA bitmap before downscaling to `max_dim`.
        let max_px_i32 = max_dim.min(i32::MAX as u32) as i32;
        let max_px_num = CFNumberCreate(
            std::ptr::null(),
            K_CF_NUMBER_SINT32_TYPE,
            (&max_px_i32 as *const i32).cast::<c_void>(),
        );
        let mut img: CGImageRef = std::ptr::null_mut();
        if !max_px_num.is_null() {
            let thumb_keys = [
                kCGImageSourceCreateThumbnailFromImageAlways,
                kCGImageSourceThumbnailMaxPixelSize,
                kCGImageSourceCreateThumbnailWithTransform,
                kCGImageSourceShouldCache,
                kCGImageSourceShouldCacheImmediately,
            ];
            let thumb_vals = [
                kCFBooleanTrue,
                max_px_num,
                kCFBooleanTrue,
                kCFBooleanFalse,
                kCFBooleanFalse,
            ];
            let thumb_opts = CFDictionaryCreate(
                std::ptr::null(),
                thumb_keys.as_ptr(),
                thumb_vals.as_ptr(),
                thumb_keys.len() as isize,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            );
            if !thumb_opts.is_null() {
                img = CGImageSourceCreateThumbnailAtIndex(src, 0, thumb_opts);
                CFRelease(thumb_opts);
            }
            CFRelease(max_px_num);
        }
        if img.is_null() {
            let img_keys = [kCGImageSourceShouldCache];
            let img_vals = [kCFBooleanFalse];
            let img_opts = CFDictionaryCreate(
                std::ptr::null(),
                img_keys.as_ptr(),
                img_vals.as_ptr(),
                img_keys.len() as isize,
                &raw const kCFTypeDictionaryKeyCallBacks,
                &raw const kCFTypeDictionaryValueCallBacks,
            );
            img = CGImageSourceCreateImageAtIndex(src, 0, img_opts);
            if !img_opts.is_null() {
                CFRelease(img_opts);
            }
        }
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn caches_embed_resolution_and_transclusions_with_invalidation() {
        let dir = std::env::temp_dir().join(format!("obsidian_rs_media_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let note = dir.join("embed.md");
        std::fs::write(&note, "# Title\nfirst line\n").unwrap();

        let mut media = MediaRenderer::new();
        media.set_vault_root(Some(dir.clone()));

        // Negative resolution is cached until invalidated.
        assert!(media.resolve_embed_path_cached("later.md", Some(&note), Some(&dir)).is_none());
        let later = dir.join("later.md");
        std::fs::write(&later, "# Later\nhello\n").unwrap();
        assert!(media.resolve_embed_path_cached("later.md", Some(&note), Some(&dir)).is_none());
        media.invalidate_resolved_paths();
        assert_eq!(
            media.resolve_embed_path_cached("later.md", Some(&note), Some(&dir)),
            Some(later.clone())
        );

        // Transclusion is cached until the file path is invalidated.
        let (t0, lines0) = media.get_note_transclusion(&note, None).unwrap();
        assert_eq!(t0, "embed");
        assert!(lines0.iter().any(|l| l == "first line"));

        std::fs::write(&note, "# Title\nupdated line\n").unwrap();
        let (_, lines_cached) = media.get_note_transclusion(&note, None).unwrap();
        assert!(lines_cached.iter().any(|l| l == "first line"));

        media.invalidate_paths(std::slice::from_ref(&note));
        let (_, lines_new) = media.get_note_transclusion(&note, None).unwrap();
        assert!(lines_new.iter().any(|l| l == "updated line"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn downscales_large_images_and_preserves_small_images() {
        let dir = std::env::temp_dir().join(format!("obsidian_rs_img_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let write_png = |path: &Path, w: u32, h: u32| {
            let file = std::fs::File::create(path).unwrap();
            let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w, h);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header().unwrap();
            let data = vec![128u8; (w * h * 4) as usize];
            writer.write_image_data(&data).unwrap();
        };

        let small = dir.join("small.png");
        write_png(&small, 120, 80);
        let (sw, sh, srgba) = decode_image_rgba(&small, 2000).unwrap();
        assert_eq!((sw, sh), (120, 80));
        assert_eq!(srgba.len(), 120 * 80 * 4);

        let large = dir.join("large.png");
        write_png(&large, 3000, 1500);
        let (lw, lh, lrgba) = decode_image_rgba(&large, 1000).unwrap();
        assert!(lw <= 1000 && lh <= 1000, "got {lw}x{lh}");
        assert_eq!(lw, 1000);
        assert_eq!(lh, 500);
        assert_eq!(lrgba.len(), (lw * lh * 4) as usize);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn evicts_image_cache_by_byte_budget() {
        let ctx = egui::Context::default();
        let mut media = MediaRenderer::new();
        let img = ColorImage::filled([1, 1], egui::Color32::WHITE);
        let tex = ctx.load_texture("dummy_img", img, TextureOptions::LINEAR);
        let now = Instant::now();
        // Insert 3 entries totaling 120 MB (> 96 MB budget, << 64 count limit).
        for i in 0..3u64 {
            media.images.insert(
                PathBuf::from(format!("/tmp/img_{i}.png")),
                ImageEntry::Ready(CachedImage {
                    texture: tex.clone(),
                    size_px: Vec2::new(1.0, 1.0),
                    bytes: 40 * 1024 * 1024,
                    mtime: None,
                    last_mtime_check: now,
                    last_used: i,
                }),
            );
        }
        media.evict_if_needed();
        assert_eq!(media.images.len(), 2);
        assert!(!media.images.contains_key(Path::new("/tmp/img_0.png")));
        assert!(media.images.contains_key(Path::new("/tmp/img_1.png")));
        assert!(media.images.contains_key(Path::new("/tmp/img_2.png")));
    }

    #[test]
    fn resolves_images_with_spaces_and_percent_encoding() {
        let dir = std::env::temp_dir().join(format!(
            "obsidian_rs_resolve_test_{}",
            std::process::id()
        ));
        let assets = dir.join("assets");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&assets).unwrap();
        let note = dir.join("test.md");
        std::fs::write(&note, "hello").unwrap();
        let img = assets.join("Pasted image 20261230-124812.png");
        std::fs::write(&img, b"fake").unwrap();

        assert!(is_image_target("assets/Pasted image 20261230-124812.png"));
        assert!(is_image_target("assets/Pasted%20image%2020261230-124812.png"));
        assert!(!is_image_target("https://example.com/a.png"));
        assert!(!is_image_target("paper.pdf#page=2"));

        let r1 = resolve_embed_path(
            "assets/Pasted image 20261230-124812.png",
            Some(&note),
            Some(&dir),
        );
        let r2 = resolve_embed_path(
            "assets/Pasted%20image%2020261230-124812.png",
            Some(&note),
            Some(&dir),
        );
        let r3 = resolve_embed_path(
            "Pasted image 20261230-124812.png",
            Some(&note),
            Some(&dir),
        );
        assert_eq!(r1.as_deref(), Some(img.as_path()));
        assert_eq!(r2.as_deref(), Some(img.as_path()));
        assert_eq!(r3.as_deref(), Some(img.as_path()));
        assert_eq!(
            resolve_embed_path("https://example.com/a.png", Some(&note), Some(&dir)),
            None
        );

        let _ = std::fs::remove_dir_all(&dir);
    }
}
