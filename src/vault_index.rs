use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::document::{percent_decode, BlockKind, InlineSpanKind};

#[derive(Debug, Clone)]
struct ExtractedLink {
    raw_target: String,
    fragment: Option<String>,
    line_num: usize, // 1-based
    byte_start: usize,
    snippet: String,
    is_embed: bool,
}

#[derive(Debug, Clone)]
struct IndexedNote {
    path: PathBuf,
    canon_path: PathBuf,
    title: String,
    title_lower: String,
    mtime: Option<SystemTime>,
    len: u64,
    content: String,
    content_lower: String,
    links: Vec<ExtractedLink>,
}

#[derive(Debug, Clone)]
pub struct BacklinkHit {
    pub source_path: PathBuf,
    pub source_title: String,
    pub line_num: usize, // 1-based
    pub byte_start: usize,
    pub snippet: String,
    pub fragment: Option<String>,
    pub is_embed: bool,
}

#[derive(Debug, Clone)]
pub struct UnlinkedMention {
    pub source_path: PathBuf,
    pub source_title: String,
    pub line_num: usize,
    pub byte_start: usize,
    pub snippet: String,
}

#[derive(Debug, Clone)]
pub struct SearchMatch {
    pub line_num: usize, // 1-based
    pub byte_start: usize,
    pub byte_end: usize,
    pub line_text: String,
    pub match_start_in_line: usize,
    pub match_end_in_line: usize,
}

#[derive(Debug, Clone)]
pub struct FileSearchResult {
    pub path: PathBuf,
    pub title: String,
    pub title_matched: bool,
    pub matches: Vec<SearchMatch>,
}

#[derive(Default)]
pub struct VaultIndex {
    root: Option<PathBuf>,
    canon_root: Option<PathBuf>,
    notes: HashMap<PathBuf, IndexedNote>,
    canon_cache: HashMap<PathBuf, Option<PathBuf>>,
    dirty: bool,
    version: u64,
}

impl VaultIndex {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn set_root(&mut self, root: PathBuf) {
        self.canon_root = Some(std::fs::canonicalize(&root).unwrap_or_else(|_| root.clone()));
        self.root = Some(root);
        self.notes.clear();
        self.canon_cache.clear();
        self.dirty = true;
        self.version = self.version.wrapping_add(1);
    }

    pub fn mark_dirty(&mut self) {
        self.dirty = true;
    }

    fn resolve_canon_cached(&mut self, path: &Path) -> Option<PathBuf> {
        if let Some(note) = self.notes.get(path) {
            return Some(note.canon_path.clone());
        }
        if let Some(cached) = self.canon_cache.get(path) {
            return cached.clone();
        }
        let resolved = std::fs::canonicalize(path).ok();
        self.canon_cache.insert(path.to_path_buf(), resolved.clone());
        resolved
    }

    fn index_file(&mut self, path: PathBuf) -> bool {
        let meta = std::fs::metadata(&path).ok();
        let mtime = meta.as_ref().and_then(|m| m.modified().ok());
        let len = meta.as_ref().map(|m| m.len()).unwrap_or(0);
        if let Some(existing) = self.notes.get(&path) {
            if existing.mtime == mtime && existing.len == len {
                return false;
            }
        }
        let Ok(content) = std::fs::read_to_string(&path) else {
            return false;
        };
        let canon_path = self
            .notes
            .get(&path)
            .map(|n| n.canon_path.clone())
            .unwrap_or_else(|| std::fs::canonicalize(&path).unwrap_or_else(|_| path.clone()));
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("未命名")
            .to_string();
        let title_lower = title.to_lowercase();
        let content_lower = content.to_lowercase();
        let links = extract_links_from_text(&content);
        self.notes.insert(
            path.clone(),
            IndexedNote {
                path,
                canon_path,
                title,
                title_lower,
                mtime,
                len,
                content,
                content_lower,
                links,
            },
        );
        true
    }

    /// Incrementally refresh specific paths (e.g. from `WatchEvent::FilesChanged`)
    /// without re-statting the entire vault.
    pub fn invalidate_paths(&mut self, paths: &[PathBuf]) {
        if self.dirty {
            return;
        }
        let mut changed = false;
        for path in paths {
            if !is_indexable_note_path(path) {
                continue;
            }
            if path.is_file() {
                if self.index_file(path.clone()) {
                    changed = true;
                }
            } else if self.notes.remove(path).is_some() {
                changed = true;
            }
            self.canon_cache.remove(path);
        }
        if changed {
            self.canon_cache.clear();
            self.version = self.version.wrapping_add(1);
        }
    }

    pub fn ensure_fresh(&mut self) {
        if !self.dirty {
            return;
        }
        self.dirty = false;
        let Some(root) = self.root.clone() else {
            if !self.notes.is_empty() {
                self.notes.clear();
                self.canon_cache.clear();
                self.version = self.version.wrapping_add(1);
            }
            return;
        };

        let mut discovered = Vec::new();
        collect_indexable_notes(&root, 0, 12, &mut discovered);
        let live_set: std::collections::HashSet<PathBuf> = discovered.iter().cloned().collect();
        let before_len = self.notes.len();
        self.notes.retain(|p, _| live_set.contains(p));
        let mut changed = self.notes.len() != before_len;

        for path in discovered {
            if self.index_file(path) {
                changed = true;
            }
        }
        if changed {
            self.canon_cache.clear();
            self.version = self.version.wrapping_add(1);
        }
    }

    /// Update an in-memory note overlay immediately (e.g. unsaved open tab edits).
    pub fn update_live_content(&mut self, path: &Path, content: &str) {
        let canon_path = self
            .notes
            .get(path)
            .map(|n| n.canon_path.clone())
            .unwrap_or_else(|| std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf()));
        let title = path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("未命名")
            .to_string();
        let title_lower = title.to_lowercase();
        let content_lower = content.to_lowercase();
        let links = extract_links_from_text(content);
        let meta = std::fs::metadata(path).ok();
        self.notes.insert(
            path.to_path_buf(),
            IndexedNote {
                path: path.to_path_buf(),
                canon_path,
                title,
                title_lower,
                mtime: meta.as_ref().and_then(|m| m.modified().ok()),
                len: content.len() as u64,
                content: content.to_string(),
                content_lower,
                links,
            },
        );
        self.version = self.version.wrapping_add(1);
    }

    /// Compute linked backlinks pointing to `target_path`, optionally skipping unlinked mention scanning.
    pub fn backlinks_for_with_options(
        &mut self,
        target_path: &Path,
        open_buffers: &[(PathBuf, String)],
        include_unlinked: bool,
    ) -> (Vec<BacklinkHit>, Vec<UnlinkedMention>) {
        self.ensure_fresh();
        let root = self.root.clone();
        let canon_root = self.canon_root.clone();
        let target_canon = self
            .resolve_canon_cached(target_path)
            .unwrap_or_else(|| target_path.to_path_buf());
        let target_name = target_path
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        let target_stem = target_path
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_string();
        let target_stem_lower = target_stem.to_lowercase();
        let scan_unlinked = include_unlinked && target_stem.chars().count() >= 2;

        let overlay_map: HashMap<&Path, &str> = open_buffers
            .iter()
            .map(|(p, c)| (p.as_path(), c.as_str()))
            .collect();

        let mut linked: Vec<BacklinkHit> = Vec::new();
        let mut unlinked: Vec<UnlinkedMention> = Vec::new();
        let mut lower_buf = String::new();
        let mut byte_map: Vec<usize> = Vec::new();
        let mut canon_lookups: Vec<PathBuf> = Vec::new();

        for note in self.notes.values() {
            if note.canon_path == target_canon {
                continue;
            }

            let live_links;
            let live_lower;
            let (content_str, content_lower_str, links_slice): (&str, &str, &[ExtractedLink]) =
                if let Some(&buf) = overlay_map.get(note.path.as_path()) {
                    live_links = extract_links_from_text(buf);
                    if scan_unlinked {
                        live_lower = buf.to_lowercase();
                        (buf, live_lower.as_str(), &live_links)
                    } else {
                        (buf, "", &live_links)
                    }
                } else {
                    (&note.content, &note.content_lower, &note.links)
                };

            let mut linked_lines = std::collections::HashSet::new();
            for l in links_slice {
                let mut matched = link_targets_file_fast(
                    &l.raw_target,
                    &note.path,
                    root.as_deref(),
                    canon_root.as_deref(),
                    target_path,
                    &target_canon,
                    &target_name,
                    &target_stem_lower,
                );
                if !matched && link_may_use_symlink(&l.raw_target) {
                    collect_link_candidates(
                        &l.raw_target,
                        &note.path,
                        root.as_deref(),
                        &mut canon_lookups,
                    );
                    for cand in canon_lookups.drain(..) {
                        if let Some(cached) = self.canon_cache.get(&cand) {
                            if cached.as_deref() == Some(target_canon.as_path()) {
                                matched = true;
                                break;
                            }
                        } else {
                            let resolved = std::fs::canonicalize(&cand).ok();
                            let hit = resolved.as_deref() == Some(target_canon.as_path());
                            self.canon_cache.insert(cand, resolved);
                            if hit {
                                matched = true;
                                break;
                            }
                        }
                    }
                    canon_lookups.clear();
                }
                if matched {
                    linked_lines.insert(l.line_num);
                    linked.push(BacklinkHit {
                        source_path: note.path.clone(),
                        source_title: note.title.clone(),
                        line_num: l.line_num,
                        byte_start: l.byte_start,
                        snippet: l.snippet.clone(),
                        fragment: l.fragment.clone(),
                        is_embed: l.is_embed,
                    });
                }
            }

            // Unlinked mentions (only for meaningful titles >= 2 chars)
            if scan_unlinked && unlinked.len() < 60 && content_lower_str.contains(target_stem_lower.as_str()) {
                let mut byte_off = 0usize;
                let needle_lower = target_stem_lower.as_str();
                for (idx, line) in content_str.split('\n').enumerate() {
                    let line_num = idx + 1;
                    if !linked_lines.contains(&line_num) {
                        if let Some((ms, _me)) = find_case_insensitive_with_buf(
                            line,
                            needle_lower,
                            &mut lower_buf,
                            &mut byte_map,
                        ) {
                            unlinked.push(UnlinkedMention {
                                source_path: note.path.clone(),
                                source_title: note.title.clone(),
                                line_num,
                                byte_start: byte_off + ms,
                                snippet: trim_snippet(line, 120),
                            });
                            if unlinked.len() >= 60 {
                                break;
                            }
                        }
                    }
                    byte_off += line.len() + 1;
                }
            }
        }

        linked.sort_by(|a, b| {
            a.source_title
                .to_lowercase()
                .cmp(&b.source_title.to_lowercase())
                .then(a.line_num.cmp(&b.line_num))
        });
        unlinked.sort_by(|a, b| {
            a.source_title
                .to_lowercase()
                .cmp(&b.source_title.to_lowercase())
                .then(a.line_num.cmp(&b.line_num))
        });
        (linked, unlinked)
    }

    /// Full-text search across every note in the vault (with unsaved open-tab buffer overlay).
    /// Supports multi-term AND matching (space-separated tokens) and case-sensitive toggle.
    pub fn search(
        &mut self,
        query: &str,
        case_sensitive: bool,
        open_buffers: &[(PathBuf, String)],
        max_files: usize,
        max_matches_per_file: usize,
    ) -> Vec<FileSearchResult> {
        self.ensure_fresh();
        let trimmed = query.trim();
        if trimmed.is_empty() {
            return Vec::new();
        }
        let terms: Vec<String> = trimmed
            .split_whitespace()
            .map(|t| if case_sensitive { t.to_string() } else { t.to_lowercase() })
            .collect();
        let primary_term = &terms[0];

        let overlay_map: HashMap<&Path, &str> = open_buffers
            .iter()
            .map(|(p, c)| (p.as_path(), c.as_str()))
            .collect();

        let mut results = Vec::new();
        let mut lower_buf = String::new();
        let mut byte_map: Vec<usize> = Vec::new();
        for note in self.notes.values() {
            let content_cmp_owned;
            let (content, content_cmp) = if let Some(&buf) = overlay_map.get(note.path.as_path()) {
                if case_sensitive {
                    (buf, buf)
                } else {
                    content_cmp_owned = buf.to_lowercase();
                    (buf, content_cmp_owned.as_str())
                }
            } else if case_sensitive {
                (note.content.as_str(), note.content.as_str())
            } else {
                (note.content.as_str(), note.content_lower.as_str())
            };

            let title_cmp = if case_sensitive {
                note.title.as_str()
            } else {
                note.title_lower.as_str()
            };

            // Every whitespace-separated term must occur in title OR content
            let all_present = terms
                .iter()
                .all(|t| title_cmp.contains(t.as_str()) || content_cmp.contains(t.as_str()));
            if !all_present {
                continue;
            }
            let title_matched = terms.iter().any(|t| title_cmp.contains(t.as_str()));

            let mut matches = Vec::new();
            let mut byte_off = 0usize;
            for (idx, line) in content.split('\n').enumerate() {
                if matches.len() >= max_matches_per_file {
                    break;
                }
                let hit = if case_sensitive {
                    line.find(primary_term.as_str()).map(|s| (s, s + primary_term.len()))
                } else {
                    find_case_insensitive_with_buf(
                        line,
                        primary_term.as_str(),
                        &mut lower_buf,
                        &mut byte_map,
                    )
                };
                if let Some((ms, me)) = hit {
                    matches.push(SearchMatch {
                        line_num: idx + 1,
                        byte_start: byte_off + ms,
                        byte_end: byte_off + me,
                        line_text: line.to_string(),
                        match_start_in_line: ms,
                        match_end_in_line: me,
                    });
                }
                byte_off += line.len() + 1;
            }

            results.push(FileSearchResult {
                path: note.path.clone(),
                title: note.title.clone(),
                title_matched,
                matches,
            });
        }

        // Rank title matches first, then higher hit count, then alphabetical
        results.sort_by(|a, b| {
            b.title_matched
                .cmp(&a.title_matched)
                .then(b.matches.len().cmp(&a.matches.len()))
                .then(a.title.to_lowercase().cmp(&b.title.to_lowercase()))
        });
        results.truncate(max_files);
        results
    }
}

/// Find all literal occurrences of `query` in `text` (returns byte ranges).
pub fn find_all_in_text(text: &str, query: &str, case_sensitive: bool) -> Vec<(usize, usize)> {
    if query.is_empty() {
        return Vec::new();
    }
    let mut hits = Vec::new();
    if case_sensitive {
        let mut off = 0usize;
        while let Some(pos) = text[off..].find(query) {
            let s = off + pos;
            let e = s + query.len();
            hits.push((s, e));
            off = e;
            if hits.len() >= 2000 {
                break;
            }
        }
    } else {
        let needle_lower = query.to_lowercase();
        let mut lower_buf = String::new();
        let mut byte_map = Vec::new();
        let mut off = 0usize;
        while off < text.len() {
            let Some((rel_s, rel_e)) =
                find_case_insensitive_with_buf(&text[off..], &needle_lower, &mut lower_buf, &mut byte_map)
            else {
                break;
            };
            let s = off + rel_s;
            let e = off + rel_e;
            hits.push((s, e));
            off = e.max(off + 1);
            if hits.len() >= 2000 {
                break;
            }
        }
    }
    hits
}

fn find_case_insensitive_with_buf(
    haystack: &str,
    needle_lower: &str,
    lower: &mut String,
    byte_map: &mut Vec<usize>,
) -> Option<(usize, usize)> {
    if needle_lower.is_empty() {
        return None;
    }
    // Fast path for ASCII needles
    if needle_lower.is_ascii() && haystack.is_ascii() {
        let hb = haystack.as_bytes();
        let nb = needle_lower.as_bytes();
        if nb.len() > hb.len() {
            return None;
        }
        for i in 0..=(hb.len() - nb.len()) {
            if hb[i..i + nb.len()]
                .iter()
                .zip(nb.iter())
                .all(|(a, b)| a.to_ascii_lowercase() == *b)
            {
                return Some((i, i + nb.len()));
            }
        }
        return None;
    }
    // Unicode-safe byte offset mapping (reusing caller buffers)
    lower.clear();
    lower.reserve(haystack.len());
    byte_map.clear();
    byte_map.reserve(haystack.len() + 1);
    for (orig_b, ch) in haystack.char_indices() {
        for lc in ch.to_lowercase() {
            for _ in 0..lc.len_utf8() {
                byte_map.push(orig_b);
            }
            lower.push(lc);
        }
    }
    byte_map.push(haystack.len());
    let pos = lower.find(needle_lower)?;
    let end = pos + needle_lower.len();
    let orig_s = *byte_map.get(pos)?;
    let orig_e = *byte_map.get(end).unwrap_or(&haystack.len());
    Some((orig_s, orig_e))
}

fn is_indexable_note_path(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|s| s.to_str()) else {
        return false;
    };
    if name.starts_with('.') {
        return false;
    }
    let lower = name.to_lowercase();
    lower.ends_with(".md")
        || lower.ends_with(".markdown")
        || lower.ends_with(".txt")
        || lower.ends_with(".tex")
}

fn collect_indexable_notes(dir: &Path, depth: usize, max_depth: usize, out: &mut Vec<PathBuf>) {
    if depth > max_depth {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let p = entry.path();
        let name = entry.file_name().to_string_lossy().to_string();
        if name.starts_with('.') || name == "target" || name == "node_modules" {
            continue;
        }
        if p.is_dir() {
            collect_indexable_notes(&p, depth + 1, max_depth, out);
        } else {
            let lower = name.to_lowercase();
            if lower.ends_with(".md")
                || lower.ends_with(".markdown")
                || lower.ends_with(".txt")
                || lower.ends_with(".tex")
            {
                out.push(p);
            }
        }
    }
}

fn extract_links_from_text(content: &str) -> Vec<ExtractedLink> {
    let doc = crate::document::Document::new(content);
    let mut out = Vec::new();
    for b in &doc.blocks {
        match &b.kind {
            BlockKind::Embed { target, .. } => {
                let (path_part, frag) = split_target_fragment(target);
                if !path_part.is_empty() && !is_external_url(&path_part) {
                    let snippet = trim_snippet(&doc.slice_string(b.byte_start, b.byte_end), 120);
                    out.push(ExtractedLink {
                        raw_target: path_part,
                        fragment: frag,
                        line_num: b.start_line + 1,
                        byte_start: b.byte_start,
                        snippet,
                        is_embed: true,
                    });
                }
            }
            BlockKind::Callout { .. } => {
                // Scan callout lines for wiki/markdown links
                for line_idx in b.start_line..b.end_line {
                    if line_idx >= doc.len_lines() {
                        break;
                    }
                    let line = doc.rope.line(line_idx).to_string();
                    let line_no_nl = line.strip_suffix('\n').unwrap_or(&line);
                    let spans = crate::document::parse_inlines(line_no_nl, 0);
                    let byte_start = doc.rope.line_to_byte(line_idx);
                    collect_span_links(&spans, line_no_nl, line_idx + 1, byte_start, &mut out);
                }
            }
            BlockKind::Table { headers, rows, .. } => {
                for cell in headers.iter().chain(rows.iter().flat_map(|r| r.iter())) {
                    let spans = crate::document::parse_inlines(cell, 0);
                    collect_span_links(&spans, cell, b.start_line + 1, b.byte_start, &mut out);
                }
            }
            BlockKind::CodeBlock { .. } | BlockKind::MathBlock { .. } => {}
            _ => {
                let line_text = doc.slice_string(b.byte_start, b.byte_end);
                collect_span_links(&b.inlines, &line_text, b.start_line + 1, b.byte_start, &mut out);
            }
        }
    }
    out
}

fn collect_span_links(
    spans: &[crate::document::InlineSpan],
    line_text: &str,
    line_num: usize,
    line_byte_start: usize,
    out: &mut Vec<ExtractedLink>,
) {
    let snippet = trim_snippet(line_text, 120);
    for s in spans {
        match &s.kind {
            InlineSpanKind::WikiLink { target, .. } => {
                let (path_part, frag) = split_target_fragment(target);
                if !path_part.is_empty() && !is_external_url(&path_part) {
                    out.push(ExtractedLink {
                        raw_target: path_part,
                        fragment: frag,
                        line_num,
                        byte_start: line_byte_start + s.start,
                        snippet: snippet.clone(),
                        is_embed: false,
                    });
                }
            }
            InlineSpanKind::Link { url, .. } => {
                let decoded = percent_decode(url);
                let (path_part, frag) = split_target_fragment(&decoded);
                if !path_part.is_empty() && !is_external_url(&path_part) {
                    out.push(ExtractedLink {
                        raw_target: path_part,
                        fragment: frag,
                        line_num,
                        byte_start: line_byte_start + s.start,
                        snippet: snippet.clone(),
                        is_embed: false,
                    });
                }
            }
            InlineSpanKind::Image { target, .. } => {
                let decoded = percent_decode(target);
                let (path_part, frag) = split_target_fragment(&decoded);
                if !path_part.is_empty() && !is_external_url(&path_part) {
                    out.push(ExtractedLink {
                        raw_target: path_part,
                        fragment: frag,
                        line_num,
                        byte_start: line_byte_start + s.start,
                        snippet: snippet.clone(),
                        is_embed: true,
                    });
                }
            }
            _ => {}
        }
    }
}

fn split_target_fragment(raw: &str) -> (String, Option<String>) {
    match raw.split_once('#') {
        Some((p, f)) => {
            let frag = f.trim();
            (
                p.trim().to_string(),
                if frag.is_empty() {
                    None
                } else {
                    Some(frag.to_string())
                },
            )
        }
        None => (raw.trim().to_string(), None),
    }
}

fn is_external_url(s: &str) -> bool {
    let low = s.to_ascii_lowercase();
    low.starts_with("http://") || low.starts_with("https://") || low.starts_with("mailto:")
}

fn normalize_lexical(path: &Path) -> PathBuf {
    use std::path::Component;
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::Prefix(p) => out.push(p.as_os_str()),
            Component::RootDir => out.push(comp.as_os_str()),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(c) => out.push(c),
        }
    }
    out
}

fn with_md_extension(path: &Path) -> Option<PathBuf> {
    if path.extension().is_some() {
        return None;
    }
    let mut os = path.as_os_str().to_os_string();
    os.push(".md");
    Some(PathBuf::from(os))
}

fn link_targets_file_fast(
    raw_target: &str,
    source_path: &Path,
    vault_root: Option<&Path>,
    canon_root: Option<&Path>,
    target_path: &Path,
    target_canon: &Path,
    target_name_lower: &str,
    target_stem_lower: &str,
) -> bool {
    let normalized = raw_target.replace('\\', "/");
    let t = normalized.trim();
    if t.is_empty() {
        return false;
    }
    let try_lexical = |p: PathBuf| -> bool {
        let norm = normalize_lexical(&p);
        if norm == target_path || norm == target_canon {
            return true;
        }
        if let Some(md) = with_md_extension(&norm) {
            if md == target_path || md == target_canon {
                return true;
            }
        }
        false
    };

    if Path::new(t).is_absolute() && try_lexical(PathBuf::from(t)) {
        return true;
    }
    if let Some(dir) = source_path.parent() {
        if try_lexical(dir.join(t)) {
            return true;
        }
    }
    let trimmed_root_rel = t.trim_start_matches('/');
    if let Some(root) = vault_root {
        if try_lexical(root.join(trimmed_root_rel)) {
            return true;
        }
    }
    if let Some(croot) = canon_root {
        if Some(croot) != vault_root && try_lexical(croot.join(trimmed_root_rel)) {
            return true;
        }
    }
    // Vault-wide WikiLink stem/filename match
    let tl = t.to_lowercase();
    let base = Path::new(t)
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or(t)
        .to_lowercase();
    tl == target_stem_lower
        || tl == target_name_lower
        || format!("{tl}.md") == target_name_lower
        || base == target_name_lower
        || base == target_stem_lower
}

fn link_may_use_symlink(raw_target: &str) -> bool {
    let t = raw_target.trim();
    t.contains('/') || t.contains('\\')
}

fn collect_link_candidates(
    raw_target: &str,
    source_path: &Path,
    vault_root: Option<&Path>,
    out: &mut Vec<PathBuf>,
) {
    out.clear();
    let normalized = raw_target.replace('\\', "/");
    let t = normalized.trim();
    if t.is_empty() {
        return;
    }
    let mut push_pair = |p: PathBuf| {
        if let Some(md) = with_md_extension(&p) {
            out.push(p);
            out.push(md);
        } else {
            out.push(p);
        }
    };
    if Path::new(t).is_absolute() {
        push_pair(PathBuf::from(t));
    }
    if let Some(dir) = source_path.parent() {
        push_pair(dir.join(t));
    }
    if let Some(root) = vault_root {
        push_pair(root.join(t.trim_start_matches('/')));
    }
}

fn trim_snippet(s: &str, max_chars: usize) -> String {
    let t = s.trim();
    if t.chars().count() <= max_chars {
        t.to_string()
    } else {
        let mut out: String = t.chars().take(max_chars).collect();
        out.push('…');
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_backlinks_and_full_text_matches() {
        let dir = std::env::temp_dir().join(format!("obsidian_rs_idx_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let thm = dir.join("巴拿赫不动点定理.md");
        let app = dir.join("常微分方程.md");
        std::fs::write(&thm, "# 巴拿赫不动点定理\n\n## 定理陈述\n压缩映射有唯一不动点。\n").unwrap();
        std::fs::write(
            &app,
            "# Picard 存在唯一性\n\n这里直接应用 [[巴拿赫不动点定理#定理陈述|Banach 定理]]。\n另外提到压缩映射的迭代收敛。\n",
        )
        .unwrap();

        let mut idx = VaultIndex::new();
        idx.set_root(dir.clone());
        let (links, _) = idx.backlinks_for_with_options(&thm, &[], true);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].source_title, "常微分方程");
        assert_eq!(links[0].fragment.as_deref(), Some("定理陈述"));
        assert_eq!(links[0].line_num, 3);

        let hits = idx.search("压缩映射", false, &[], 50, 10);
        assert_eq!(hits.len(), 2);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn tracks_version_and_invalidates_changed_paths() {
        let dir = std::env::temp_dir().join(format!("obsidian_rs_idx_ver_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();

        let target = dir.join("TargetNote.md");
        let src = dir.join("SourceNote.md");
        std::fs::write(&target, "# TargetNote\n").unwrap();
        std::fs::write(&src, "Nothing here yet.\n").unwrap();

        let mut idx = VaultIndex::new();
        idx.set_root(dir.clone());
        let (links0, _) = idx.backlinks_for_with_options(&target, &[], false);
        assert!(links0.is_empty());
        let v0 = idx.version();

        std::fs::write(&src, "Now links [[TargetNote]] and mentions TargetNote.\n").unwrap();
        idx.invalidate_paths(std::slice::from_ref(&src));
        assert!(idx.version() > v0);

        let (links1, unlinked1) = idx.backlinks_for_with_options(&target, &[], false);
        assert_eq!(links1.len(), 1);
        assert!(unlinked1.is_empty());

        let (links2, _) = idx.backlinks_for_with_options(&target, &[], true);
        assert_eq!(links2.len(), 1);

        let _ = std::fs::remove_dir_all(&dir);
    }
}
