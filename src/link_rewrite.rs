use std::collections::HashSet;
use std::path::{Component, Path, PathBuf};

use crate::document::{parse_inlines, percent_decode, BlockKind, Document, InlineSpanKind};

/// Fast O(1) lookup set used by the editor to detect unresolved/removed links
/// without hitting the filesystem during 60fps painting.
#[derive(Debug, Clone, Default)]
pub struct ValidLinkSet {
    vault_root: Option<PathBuf>,
    canon_root: Option<PathBuf>,
    names_lower: HashSet<String>,
    stems_lower: HashSet<String>,
    paths_norm: HashSet<PathBuf>,
}

impl ValidLinkSet {
    pub fn from_vault_files(vault_root: Option<&Path>, files: &[PathBuf]) -> Self {
        let mut names_lower = HashSet::with_capacity(files.len());
        let mut stems_lower = HashSet::with_capacity(files.len());
        let mut paths_norm = HashSet::with_capacity(files.len() * 2);
        let root_norm = vault_root.map(normalize_lexical);
        let canon_root = vault_root.and_then(|r| std::fs::canonicalize(r).ok());
        for p in files {
            if let Some(name) = p.file_name().and_then(|s| s.to_str()) {
                names_lower.insert(name.to_lowercase());
            }
            if let Some(stem) = p.file_stem().and_then(|s| s.to_str()) {
                stems_lower.insert(stem.to_lowercase());
            }
            let pn = normalize_lexical(p);
            paths_norm.insert(pn.clone());
            if let (Some(rn), Some(cr)) = (&root_norm, &canon_root) {
                if let Ok(rel) = pn.strip_prefix(rn) {
                    paths_norm.insert(cr.join(rel));
                } else if let Ok(rel) = pn.strip_prefix(cr) {
                    paths_norm.insert(rn.join(rel));
                }
            }
        }
        Self {
            vault_root: root_norm,
            canon_root,
            names_lower,
            stems_lower,
            paths_norm,
        }
    }

    pub fn is_valid(&self, raw_target: &str, doc_dir: Option<&Path>) -> bool {
        let trimmed = raw_target.trim();
        if trimmed.is_empty()
            || trimmed.starts_with('#')
            || is_external_url(trimmed)
        {
            return true;
        }
        let decoded = percent_decode(trimmed);
        let (path_raw, _frag) = split_fragment(&decoded);
        let normalized = path_raw.replace('\\', "/");
        let t = normalized.trim();
        if t.is_empty() || is_external_url(t) {
            return true;
        }
        let check_cand = |cand: PathBuf| -> bool {
            let cn = normalize_lexical(&cand);
            if self.paths_norm.contains(&cn) {
                return true;
            }
            if cn.extension().is_none() {
                let mut os = cn.as_os_str().to_os_string();
                os.push(".md");
                if self.paths_norm.contains(&PathBuf::from(os)) {
                    return true;
                }
            }
            false
        };
        if Path::new(t).is_absolute() && check_cand(PathBuf::from(t)) {
            return true;
        }
        if let Some(dir) = doc_dir {
            if check_cand(dir.join(t)) {
                return true;
            }
        }
        let rel_root = t.trim_start_matches('/');
        if let Some(root) = &self.vault_root {
            if check_cand(root.join(rel_root)) {
                return true;
            }
        }
        if let Some(croot) = &self.canon_root {
            if check_cand(croot.join(rel_root)) {
                return true;
            }
        }
        let tl = t.to_lowercase();
        if self.names_lower.contains(&tl)
            || self.stems_lower.contains(&tl)
            || self.names_lower.contains(&format!("{tl}.md"))
        {
            return true;
        }
        false
    }
}

struct ByteEdit {
    start: usize,
    end: usize,
    replacement: String,
}

/// Rewrite WikiLinks (`[[...]]`), embeds (`![[...]]`), and Markdown links/images (`[...](...)`)
/// in `content` when `old_path` is renamed/moved to `new_path`.
///
/// Pass `source_old_path` != `source_new_path` when `content` belongs to the moved file itself
/// so its relative links are also kept accurate.
///
/// Returns `(updated_content, replacement_count)`.
pub fn rewrite_links_for_move(
    content: &str,
    source_old_path: &Path,
    source_new_path: &Path,
    vault_root: Option<&Path>,
    old_path: &Path,
    new_path: &Path,
    is_dir: bool,
) -> (String, usize) {
    let doc = Document::new(content);
    let mut edits: Vec<ByteEdit> = Vec::new();
    let canon_root = vault_root.and_then(|r| std::fs::canonicalize(r).ok());
    let old_norm = normalize_lexical(old_path);
    let new_norm = normalize_lexical(new_path);

    for block in &doc.blocks {
        match &block.kind {
            BlockKind::CodeBlock { .. } | BlockKind::MathBlock { .. } | BlockKind::Frontmatter { .. } => {}
            _ => {
                // Scan each line verbatim so byte offsets into `content` are always exact
                // (including Callout bodies, GFM tables, headings, list items, embeds, etc.).
                for line_idx in block.start_line..block.end_line {
                    if line_idx >= doc.len_lines() {
                        break;
                    }
                    let line_start = doc.rope.line_to_byte(line_idx);
                    let raw_line = doc.rope.line(line_idx).to_string();
                    let line = raw_line.strip_suffix('\n').unwrap_or(&raw_line);
                    if line.is_empty() {
                        continue;
                    }
                    let spans = parse_inlines(line, 0);
                    for sp in spans {
                        match sp.kind {
                            InlineSpanKind::Comment { .. } => continue,
                            InlineSpanKind::WikiLink {
                                target,
                                display_start,
                                display_end,
                            } => {
                                let abs_start = line_start + sp.start;
                                let abs_end = line_start + sp.end;
                                let has_alias = line[sp.start + 2..sp.end - 2].contains('|');
                                let alias = if has_alias {
                                    Some(&line[display_start..display_end])
                                } else {
                                    None
                                };
                                if let Some(new_target) = rewrite_wiki_target(
                                    &target,
                                    source_old_path,
                                    source_new_path,
                                    vault_root,
                                    canon_root.as_deref(),
                                    &old_norm,
                                    &new_norm,
                                    is_dir,
                                ) {
                                    let repl = match alias {
                                        Some(a) => format!("[[{new_target}|{a}]]"),
                                        None => format!("[[{new_target}]]"),
                                    };
                                    edits.push(ByteEdit {
                                        start: abs_start,
                                        end: abs_end,
                                        replacement: repl,
                                    });
                                }
                            }
                            InlineSpanKind::Image {
                                alt_start,
                                alt_end,
                                target,
                                is_wiki,
                                ..
                            } => {
                                let abs_start = line_start + sp.start;
                                let abs_end = line_start + sp.end;
                                if is_wiki {
                                    let inner = &line[sp.start + 3..sp.end - 2];
                                    let suffix = inner.find('|').map(|p| &inner[p..]);
                                    if let Some(new_target) = rewrite_wiki_target(
                                        &target,
                                        source_old_path,
                                        source_new_path,
                                        vault_root,
                                        canon_root.as_deref(),
                                        &old_norm,
                                        &new_norm,
                                        is_dir,
                                    ) {
                                        let repl = match suffix {
                                            Some(s) => format!("![[{new_target}{s}]]"),
                                            None => format!("![[{new_target}]]"),
                                        };
                                        edits.push(ByteEdit {
                                            start: abs_start,
                                            end: abs_end,
                                            replacement: repl,
                                        });
                                    }
                                } else if let Some(new_url) = rewrite_md_url(
                                    &target,
                                    source_old_path,
                                    source_new_path,
                                    vault_root,
                                    canon_root.as_deref(),
                                    &old_norm,
                                    &new_norm,
                                    is_dir,
                                ) {
                                    let alt = &line[alt_start..alt_end];
                                    let title_tail = extract_link_title_tail(&line[sp.start..sp.end]);
                                    let repl = format!("![{alt}]({new_url}{title_tail})");
                                    edits.push(ByteEdit {
                                        start: abs_start,
                                        end: abs_end,
                                        replacement: repl,
                                    });
                                }
                            }
                            InlineSpanKind::Link {
                                label_start,
                                label_end,
                                url,
                            } => {
                                let abs_start = line_start + sp.start;
                                let abs_end = line_start + sp.end;
                                if let Some(new_url) = rewrite_md_url(
                                    &url,
                                    source_old_path,
                                    source_new_path,
                                    vault_root,
                                    canon_root.as_deref(),
                                    &old_norm,
                                    &new_norm,
                                    is_dir,
                                ) {
                                    let label = &line[label_start..label_end];
                                    let title_tail = extract_link_title_tail(&line[sp.start..sp.end]);
                                    let repl = format!("[{label}]({new_url}{title_tail})");
                                    edits.push(ByteEdit {
                                        start: abs_start,
                                        end: abs_end,
                                        replacement: repl,
                                    });
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
    }

    if edits.is_empty() {
        return (content.to_string(), 0);
    }

    edits.sort_by(|a, b| b.start.cmp(&a.start));
    let mut out = content.to_string();
    let mut count = 0usize;
    let mut last_start = usize::MAX;
    for e in edits {
        if e.end > last_start || e.end > out.len() {
            continue;
        }
        if &out[e.start..e.end] != e.replacement {
            out.replace_range(e.start..e.end, &e.replacement);
            count += 1;
        }
        last_start = e.start;
    }
    (out, count)
}

fn rewrite_wiki_target(
    raw_target: &str,
    source_old_path: &Path,
    source_new_path: &Path,
    vault_root: Option<&Path>,
    canon_root: Option<&Path>,
    old_norm: &Path,
    new_norm: &Path,
    is_dir: bool,
) -> Option<String> {
    let (path_raw, frag) = split_fragment(raw_target);
    if path_raw.is_empty() || is_external_url(&path_raw) {
        return None;
    }
    let normalized = path_raw.replace('\\', "/");
    let has_slash = normalized.contains('/');
    let had_ext = Path::new(&normalized).extension().is_some();
    let had_dot_prefix = normalized.starts_with("./") || normalized.starts_with("../");

    let mapped_new = resolve_and_map_moved_target(
        &normalized,
        source_old_path,
        vault_root,
        canon_root,
        old_norm,
        new_norm,
        is_dir,
        true,
    )?;

    let new_path_str = if !has_slash {
        let old_name = old_norm.file_name().and_then(|s| s.to_str()).unwrap_or("");
        let new_name = mapped_new.file_name().and_then(|s| s.to_str()).unwrap_or("");
        if old_name == new_name {
            // Short unique wikilink stayed same filename across folder move: leave untouched.
            return None;
        }
        format_filename_with_ext(&mapped_new, had_ext)?
    } else if had_dot_prefix {
        let rel = relative_path(source_new_path.parent()?, &mapped_new)?;
        let mut s = strip_md_if_omitted(&rel, had_ext);
        if normalized.starts_with("./") && !s.starts_with("./") && !s.starts_with("../") {
            s = format!("./{s}");
        }
        s
    } else if let Some(root) = vault_root.or(canon_root) {
        let root_norm = normalize_lexical(root);
        let rel = mapped_new
            .strip_prefix(&root_norm)
            .ok()
            .map(path_to_slash_string)
            .or_else(|| relative_path(source_new_path.parent()?, &mapped_new))?;
        let mut s = strip_md_if_omitted(&rel, had_ext);
        if normalized.starts_with('/') && !s.starts_with('/') {
            s = format!("/{s}");
        }
        s
    } else {
        let rel = relative_path(source_new_path.parent()?, &mapped_new)?;
        strip_md_if_omitted(&rel, had_ext)
    };

    let full = match frag {
        Some(f) => format!("{new_path_str}#{f}"),
        None => new_path_str,
    };
    if full == raw_target.trim() {
        None
    } else {
        Some(full)
    }
}

fn rewrite_md_url(
    raw_url: &str,
    source_old_path: &Path,
    source_new_path: &Path,
    vault_root: Option<&Path>,
    canon_root: Option<&Path>,
    old_norm: &Path,
    new_norm: &Path,
    is_dir: bool,
) -> Option<String> {
    if is_external_url(raw_url) || raw_url.trim().starts_with('#') {
        return None;
    }
    let decoded = percent_decode(raw_url);
    let (path_raw, frag) = split_fragment(&decoded);
    if path_raw.is_empty() || is_external_url(&path_raw) {
        return None;
    }
    let normalized = path_raw.replace('\\', "/");
    let had_ext = Path::new(&normalized).extension().is_some();
    let had_dot_slash = normalized.starts_with("./");
    let had_pct20 = raw_url.contains("%20");
    let self_moved = normalize_lexical(source_old_path) != normalize_lexical(source_new_path);

    let mapped_new = resolve_and_map_moved_target(
        &normalized,
        source_old_path,
        vault_root,
        canon_root,
        old_norm,
        new_norm,
        is_dir,
        false,
    )
    .or_else(|| {
        if !self_moved {
            return None;
        }
        // Moving the source note itself also shifts its relative links to untouched targets.
        let src_dir = source_old_path.parent()?;
        let abs = normalize_lexical(&src_dir.join(&normalized));
        if abs.exists() {
            Some(abs)
        } else {
            None
        }
    })?;

    let mut rel = relative_path(source_new_path.parent()?, &mapped_new)?;
    rel = strip_md_if_omitted(&rel, had_ext);
    if had_dot_slash && !rel.starts_with("./") && !rel.starts_with("../") {
        rel = format!("./{rel}");
    }
    if had_pct20 {
        rel = rel.replace(' ', "%20");
    }
    let full = match frag {
        Some(f) => format!("{rel}#{f}"),
        None => rel,
    };
    if full == raw_url {
        None
    } else {
        Some(full)
    }
}

fn resolve_and_map_moved_target(
    normalized: &str,
    source_old_path: &Path,
    vault_root: Option<&Path>,
    canon_root: Option<&Path>,
    old_norm: &Path,
    new_norm: &Path,
    is_dir: bool,
    allow_short_wikilink: bool,
) -> Option<PathBuf> {
    let t = normalized.trim();
    if t.is_empty() {
        return None;
    }
    let map_candidate = |cand: PathBuf| -> Option<PathBuf> {
        let c_norm = normalize_lexical(&cand);
        if let Some(m) = map_moved_path(&c_norm, old_norm, new_norm, is_dir) {
            return Some(m);
        }
        if c_norm.extension().is_none() {
            let mut os = c_norm.as_os_str().to_os_string();
            os.push(".md");
            let md = PathBuf::from(os);
            if let Some(m) = map_moved_path(&md, old_norm, new_norm, is_dir) {
                return Some(m);
            }
        }
        None
    };

    if Path::new(t).is_absolute() {
        if let Some(m) = map_candidate(PathBuf::from(t)) {
            return Some(m);
        }
    }
    if let Some(dir) = source_old_path.parent() {
        if let Some(m) = map_candidate(dir.join(t)) {
            return Some(m);
        }
    }
    let rel_root = t.trim_start_matches('/');
    if let Some(root) = vault_root {
        if let Some(m) = map_candidate(root.join(rel_root)) {
            return Some(m);
        }
    }
    if let Some(croot) = canon_root {
        if Some(croot) != vault_root {
            if let Some(m) = map_candidate(croot.join(rel_root)) {
                return Some(m);
            }
        }
    }
    if allow_short_wikilink && !t.contains('/') {
        let tl = t.to_lowercase();
        let old_name_lower = old_norm
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        let old_stem_lower = old_norm
            .file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_lowercase();
        if !is_dir
            && (tl == old_stem_lower
                || tl == old_name_lower
                || format!("{tl}.md") == old_name_lower)
        {
            return Some(new_norm.to_path_buf());
        }
    }
    None
}

fn map_moved_path(candidate: &Path, old_norm: &Path, new_norm: &Path, is_dir: bool) -> Option<PathBuf> {
    if candidate == old_norm {
        return Some(new_norm.to_path_buf());
    }
    if is_dir {
        if let Ok(rel) = candidate.strip_prefix(old_norm) {
            return Some(new_norm.join(rel));
        }
    }
    None
}

fn split_fragment(raw: &str) -> (String, Option<String>) {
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

fn format_filename_with_ext(path: &Path, keep_ext: bool) -> Option<String> {
    let is_md = path
        .extension()
        .and_then(|e| e.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("md"));
    if is_md && !keep_ext {
        path.file_stem().and_then(|s| s.to_str()).map(str::to_string)
    } else {
        path.file_name().and_then(|s| s.to_str()).map(str::to_string)
    }
}

fn strip_md_if_omitted(rel: &str, had_ext: bool) -> String {
    if had_ext {
        rel.to_string()
    } else if let Some(s) = rel.strip_suffix(".md").or_else(|| rel.strip_suffix(".MD")) {
        s.to_string()
    } else {
        rel.to_string()
    }
}

fn extract_link_title_tail(full_md_link: &str) -> String {
    let Some(open_paren) = full_md_link.rfind('(') else {
        return String::new();
    };
    let inner = &full_md_link[open_paren + 1..full_md_link.len().saturating_sub(1)];
    if let Some(q) = inner.find(" \"") {
        inner[q..].to_string()
    } else if let Some(q) = inner.find(" '") {
        inner[q..].to_string()
    } else {
        String::new()
    }
}

fn path_to_slash_string(p: &Path) -> String {
    p.components()
        .filter_map(|c| match c {
            Component::Normal(s) => s.to_str().map(str::to_string),
            Component::ParentDir => Some("..".to_string()),
            _ => None,
        })
        .collect::<Vec<_>>()
        .join("/")
}

fn relative_path(from_dir: &Path, to_path: &Path) -> Option<String> {
    let from = normalize_lexical(from_dir);
    let to = normalize_lexical(to_path);
    let fc: Vec<_> = from.components().collect();
    let tc: Vec<_> = to.components().collect();
    let mut common = 0usize;
    while common < fc.len() && common < tc.len() && fc[common] == tc[common] {
        common += 1;
    }
    let mut parts: Vec<String> = Vec::new();
    for c in &fc[common..] {
        if matches!(c, Component::Normal(_)) {
            parts.push("..".to_string());
        }
    }
    for c in &tc[common..] {
        if let Component::Normal(s) = c {
            parts.push(s.to_str()?.to_string());
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(parts.join("/"))
    }
}

fn normalize_lexical(path: &Path) -> PathBuf {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rewrites_wikilinks_embeds_and_md_links_on_rename() {
        let vault = Path::new("/vault");
        let src = Path::new("/vault/notes/index.md");
        let old = Path::new("/vault/notes/old.md");
        let new = Path::new("/vault/notes/renamed.md");
        let md = concat!(
            "See [[old]], [[old|别名]], [[old#定理一]], [[notes/old#^blk]].\n",
            "And [md](./old.md#sec) plus ![[old#intro]].\n",
            "```md\n[[old]] should stay untouched\n```\n",
            "%%[[old]] commented out%%\n",
        );
        let (out, count) = rewrite_links_for_move(md, src, src, Some(vault), old, new, false);
        assert_eq!(count, 6);
        assert!(out.contains("[[renamed]]"));
        assert!(out.contains("[[renamed|别名]]"));
        assert!(out.contains("[[renamed#定理一]]"));
        assert!(out.contains("[[notes/renamed#^blk]]"));
        assert!(out.contains("[md](./renamed.md#sec)"));
        assert!(out.contains("![[renamed#intro]]"));
        assert!(out.contains("```md\n[[old]] should stay untouched\n```"));
        assert!(out.contains("%%[[old]] commented out%%"));
    }

    #[test]
    fn rewrites_links_on_folder_move() {
        let vault = Path::new("/vault");
        let src = Path::new("/vault/index.md");
        let old_dir = Path::new("/vault/ch1");
        let new_dir = Path::new("/vault/archive/ch1");
        let md = "Img ![[ch1/assets/fig.png|320]] and [lec](ch1/lec.md) and [[ch1/lec]]";
        let (out, count) = rewrite_links_for_move(md, src, src, Some(vault), old_dir, new_dir, true);
        assert_eq!(count, 3);
        assert!(out.contains("![[archive/ch1/assets/fig.png|320]]"));
        assert!(out.contains("[lec](archive/ch1/lec.md)"));
        assert!(out.contains("[[archive/ch1/lec]]"));
    }
}
