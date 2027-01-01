use ropey::Rope;
use std::hash::{Hash, Hasher};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableAlign {
    Left,
    Center,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CalloutFold {
    None,
    Open,
    Closed,
}

#[derive(Debug, Clone, PartialEq)]
pub enum InlineSpanKind {
    Math {
        inner_start: usize, // relative to block start
        inner_end: usize,
    },
    Code {
        inner_start: usize,
        inner_end: usize,
    },
    BoldItalic {
        inner_start: usize,
        inner_end: usize,
    },
    Bold {
        inner_start: usize,
        inner_end: usize,
    },
    Italic {
        inner_start: usize,
        inner_end: usize,
    },
    Strikethrough {
        inner_start: usize,
        inner_end: usize,
    },
    Highlight {
        inner_start: usize,
        inner_end: usize,
    },
    Comment {
        inner_start: usize,
        inner_end: usize,
    },
    FootnoteRef {
        label: String,
        inner_start: usize,
        inner_end: usize,
    },
    Link {
        label_start: usize,
        label_end: usize,
        url: String,
    },
    WikiLink {
        target: String,
        display_start: usize,
        display_end: usize,
    },
    Image {
        alt_start: usize,
        alt_end: usize,
        target: String,
        is_wiki: bool,
        width: Option<f32>,
    },
}

#[derive(Debug, Clone, PartialEq)]
pub struct InlineSpan {
    /// Byte offsets relative to block start.
    pub start: usize,
    pub end: usize,
    pub kind: InlineSpanKind,
}

#[derive(Debug, Clone, PartialEq)]
pub enum BlockKind {
    Empty,
    Frontmatter {
        entries: Vec<(String, String)>,
        closed: bool,
    },
    Heading {
        level: u8,
        marker_len: usize, // length of "### "
    },
    MathBlock {
        /// Raw TeX inside `$$...$$`.
        tex: String,
        closed: bool,
    },
    CodeBlock {
        lang: String,
        closed: bool,
    },
    Table {
        headers: Vec<String>,
        alignments: Vec<TableAlign>,
        rows: Vec<Vec<String>>,
    },
    Callout {
        callout_type: String,
        title: String,
        fold: CalloutFold,
    },
    Embed {
        target: String,
        alt: String,
        width: Option<f32>,
        page: Option<usize>,
        is_wiki: bool,
    },
    Quote {
        marker_len: usize, // length of "> "
    },
    ListItem {
        indent: usize,
        marker_len: usize,
        ordered: bool,
        task: Option<bool>,
    },
    FootnoteDef {
        label: String,
        marker_len: usize,
    },
    HorizontalRule,
    Paragraph,
}

#[derive(Debug, Clone)]
pub struct Block {
    pub start_line: usize,
    pub end_line: usize, // exclusive
    pub byte_start: usize,
    pub byte_end: usize, // excludes trailing newline of last line except when needed
    pub raw_end: usize,  // includes trailing newline if present
    pub hash: u64,
    pub kind: BlockKind,
    pub inlines: Vec<InlineSpan>,
}

impl Block {
    pub fn contains_cursor(&self, cursor_byte: usize, selection_range: Option<(usize, usize)>) -> bool {
        if let Some((s, e)) = selection_range {
            if s != e {
                return s < self.raw_end && e > self.byte_start;
            }
        }
        cursor_byte >= self.byte_start && cursor_byte <= self.byte_end
    }
}

#[derive(Debug, Clone)]
struct EditOp {
    byte_start: usize,
    old_text: String,
    new_text: String,
    cursor_before: usize,
    cursor_after: usize,
    timestamp: Instant,
    coalesce_kind: CoalesceKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum CoalesceKind {
    None,
    InsertText,
    DeleteText,
}

pub struct Document {
    pub rope: Rope,
    pub blocks: Vec<Block>,
    pub cursor_byte: usize,
    pub selection_anchor: Option<usize>,
    pub preferred_x: Option<f32>,
    undo_stack: Vec<EditOp>,
    redo_stack: Vec<EditOp>,
    pub content_hash: u64,
    pub last_saved_hash: u64,
    pub last_parse_ms: f32,
    pub last_reparsed_blocks: usize,
    pub last_edit_at: Option<Instant>,
    pub doc_macros: crate::macros::MacroRegistry,
    macros_dirty: bool,
}

impl Document {
    pub fn new(text: &str) -> Self {
        let normalized = text.replace("\r\n", "\n");
        let rope = Rope::from_str(&normalized);
        let h = hash_str(&normalized);
        let mut doc = Self {
            rope,
            blocks: Vec::new(),
            cursor_byte: 0,
            selection_anchor: None,
            preferred_x: None,
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            content_hash: h,
            last_saved_hash: h,
            last_parse_ms: 0.0,
            last_reparsed_blocks: 0,
            last_edit_at: None,
            doc_macros: crate::macros::MacroRegistry::new(),
            macros_dirty: true,
        };
        doc.full_reparse();
        doc.refresh_doc_macros_if_needed();
        doc
    }

    pub fn is_dirty(&self) -> bool {
        self.content_hash != self.last_saved_hash
    }

    pub fn mark_saved(&mut self) {
        self.last_saved_hash = self.content_hash;
        self.last_edit_at = None;
    }

    pub fn len_bytes(&self) -> usize {
        self.rope.len_bytes()
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn len_lines(&self) -> usize {
        self.rope.len_lines()
    }

    pub fn full_text(&self) -> String {
        self.rope.to_string()
    }

    pub fn replace_all_from_disk(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n");
        let new_hash = hash_str(&normalized);
        self.rope = Rope::from_str(&normalized);
        self.cursor_byte = clamp_char_boundary(&self.rope, self.cursor_byte);
        self.selection_anchor = self
            .selection_anchor
            .map(|a| clamp_char_boundary(&self.rope, a));
        self.content_hash = new_hash;
        self.last_saved_hash = new_hash;
        self.last_edit_at = None;
        self.undo_stack.clear();
        self.redo_stack.clear();
        self.macros_dirty = true;
        self.full_reparse();
        self.refresh_doc_macros_if_needed();
    }

    pub fn selection_range(&self) -> Option<(usize, usize)> {
        let anchor = self.selection_anchor?;
        if anchor == self.cursor_byte {
            None
        } else if anchor < self.cursor_byte {
            Some((anchor, self.cursor_byte))
        } else {
            Some((self.cursor_byte, anchor))
        }
    }

    #[allow(dead_code)]
    pub fn clear_selection(&mut self) {
        self.selection_anchor = None;
    }

    pub fn set_cursor(&mut self, pos: usize, extend_selection: bool) {
        let clamped = clamp_char_boundary(&self.rope, pos);
        if extend_selection {
            if self.selection_anchor.is_none() {
                self.selection_anchor = Some(self.cursor_byte);
            }
        } else {
            self.selection_anchor = None;
        }
        self.cursor_byte = clamped;
    }

    pub fn selected_text(&self) -> Option<String> {
        let (s, e) = self.selection_range()?;
        Some(self.rope.byte_slice(s..e).to_string())
    }

    pub fn slice_string(&self, byte_start: usize, byte_end: usize) -> String {
        let s = byte_start.min(self.rope.len_bytes());
        let e = byte_end.min(self.rope.len_bytes()).max(s);
        self.rope.byte_slice(s..e).to_string()
    }

    pub fn line_col(&self, byte_pos: usize) -> (usize, usize) {
        let b = clamp_char_boundary(&self.rope, byte_pos);
        let line = self.rope.byte_to_line(b);
        let line_start = self.rope.line_to_byte(line);
        let col = self.rope.byte_slice(line_start..b).chars().count();
        (line + 1, col + 1)
    }

    /// Resolve a Markdown/Obsidian heading anchor (e.g. `#3.2 标题`, `#my-section`,
    /// or percent-encoded `#%E6%A0%87%E9%A2%98`) to the target heading's `byte_start`.
    pub fn find_heading_byte(&self, raw_anchor: &str) -> Option<usize> {
        let stripped = raw_anchor.trim().trim_start_matches('#');
        let decoded = percent_decode(stripped);
        let query = decoded.trim();
        if query.is_empty() {
            return None;
        }
        // Obsidian block-id anchor: `^theorem-1`
        if let Some(block_id) = query.strip_prefix('^') {
            let id_clean = block_id.trim().to_lowercase();
            if !id_clean.is_empty() {
                let needle = format!("^{id_clean}");
                for b in &self.blocks {
                    let raw = self.slice_string(b.byte_start, b.byte_end);
                    if let Some(last_tok) = raw.split_whitespace().last() {
                        if last_tok.to_lowercase() == needle {
                            return Some(b.byte_start);
                        }
                    }
                    if b.end_line > b.start_line + 1 {
                        for line_idx in b.start_line..b.end_line {
                            let l = line_content_no_nl(&self.rope, line_idx);
                            if let Some(last_tok) = l.split_whitespace().last() {
                                if last_tok.to_lowercase() == needle {
                                    return Some(self.rope.line_to_byte(line_idx));
                                }
                            }
                        }
                    }
                }
            }
            return None;
        }
        let query_clean = clean_heading_text(query).to_lowercase();
        let query_slug = slugify_heading(query);

        let headings: Vec<(usize, String, String)> = self
            .blocks
            .iter()
            .filter_map(|b| {
                if let BlockKind::Heading { marker_len, .. } = b.kind {
                    let text_start = (b.byte_start + marker_len).min(b.byte_end);
                    let raw = self.slice_string(text_start, b.byte_end);
                    let clean = clean_heading_text(&raw).to_lowercase();
                    let slug = slugify_heading(&raw);
                    Some((b.byte_start, clean, slug))
                } else {
                    None
                }
            })
            .collect();

        // 1. Exact case-insensitive match on cleaned heading text
        if let Some((pos, _, _)) = headings.iter().find(|(_, clean, _)| clean == &query_clean) {
            return Some(*pos);
        }

        // 2. Exact match on GitHub/Obsidian slugified heading
        if !query_slug.is_empty() {
            if let Some((pos, _, _)) = headings.iter().find(|(_, _, slug)| slug == &query_slug) {
                return Some(*pos);
            }
            // GitHub duplicate-heading suffix like `section-1`, `section-2`
            if let Some((base, num_str)) = query_slug.rsplit_once('-') {
                if !base.is_empty() && !num_str.is_empty() && num_str.bytes().all(|b| b.is_ascii_digit()) {
                    if let Ok(idx) = num_str.parse::<usize>() {
                        let matches: Vec<usize> = headings
                            .iter()
                            .filter(|(_, _, slug)| slug == base)
                            .map(|(pos, _, _)| *pos)
                            .collect();
                        if let Some(&pos) = matches.get(idx) {
                            return Some(pos);
                        }
                    }
                }
            }
        }

        // 3. Prefix match (cleaned or slugified)
        if let Some((pos, _, _)) = headings.iter().find(|(_, clean, slug)| {
            clean.starts_with(&query_clean)
                || (!query_slug.is_empty() && slug.starts_with(&query_slug))
        }) {
            return Some(*pos);
        }

        // 4. Substring match (cleaned or slugified)
        headings
            .iter()
            .find(|(_, clean, slug)| {
                clean.contains(&query_clean)
                    || (!query_slug.is_empty() && slug.contains(&query_slug))
            })
            .map(|(pos, _, _)| *pos)
    }

    pub fn insert_text(&mut self, text: &str) {
        let normalized = text.replace("\r\n", "\n");
        let (s, e) = self
            .selection_range()
            .unwrap_or((self.cursor_byte, self.cursor_byte));
        let coalesce = if s == e && normalized.chars().count() == 1 && normalized != "\n" {
            CoalesceKind::InsertText
        } else {
            CoalesceKind::None
        };
        self.apply_edit(s, e, &normalized, s + normalized.len(), coalesce, true);
    }

    pub fn delete_backward(&mut self) {
        if let Some((s, e)) = self.selection_range() {
            self.apply_edit(s, e, "", s, CoalesceKind::None, true);
            return;
        }
        if self.cursor_byte == 0 {
            return;
        }
        let ch_idx = self.rope.byte_to_char(self.cursor_byte);
        let prev_byte = self.rope.char_to_byte(ch_idx - 1);
        self.apply_edit(
            prev_byte,
            self.cursor_byte,
            "",
            prev_byte,
            CoalesceKind::DeleteText,
            true,
        );
    }

    pub fn delete_forward(&mut self) {
        if let Some((s, e)) = self.selection_range() {
            self.apply_edit(s, e, "", s, CoalesceKind::None, true);
            return;
        }
        if self.cursor_byte >= self.rope.len_bytes() {
            return;
        }
        let ch_idx = self.rope.byte_to_char(self.cursor_byte);
        let next_byte = self.rope.char_to_byte(ch_idx + 1);
        self.apply_edit(
            self.cursor_byte,
            next_byte,
            "",
            self.cursor_byte,
            CoalesceKind::DeleteText,
            true,
        );
    }

    pub fn delete_word_backward(&mut self) {
        if let Some((s, e)) = self.selection_range() {
            self.apply_edit(s, e, "", s, CoalesceKind::None, true);
            return;
        }
        let prev = self.prev_word_boundary(self.cursor_byte);
        if prev < self.cursor_byte {
            self.apply_edit(prev, self.cursor_byte, "", prev, CoalesceKind::None, true);
        }
    }

    pub fn delete_word_forward(&mut self) {
        if let Some((s, e)) = self.selection_range() {
            self.apply_edit(s, e, "", s, CoalesceKind::None, true);
            return;
        }
        let next = self.next_word_boundary(self.cursor_byte);
        if next > self.cursor_byte {
            self.apply_edit(
                self.cursor_byte,
                next,
                "",
                self.cursor_byte,
                CoalesceKind::None,
                true,
            );
        }
    }

    pub fn delete_to_line_start(&mut self) {
        if let Some((s, e)) = self.selection_range() {
            self.apply_edit(s, e, "", s, CoalesceKind::None, true);
            return;
        }
        let line = self.rope.byte_to_line(self.cursor_byte);
        let line_start = self.rope.line_to_byte(line);
        if line_start < self.cursor_byte {
            self.apply_edit(
                line_start,
                self.cursor_byte,
                "",
                line_start,
                CoalesceKind::None,
                true,
            );
        }
    }

    pub fn char_before_cursor(&self) -> Option<char> {
        let b = clamp_char_boundary(&self.rope, self.cursor_byte);
        if b == 0 {
            return None;
        }
        let ch_idx = self.rope.byte_to_char(b);
        Some(self.rope.char(ch_idx - 1))
    }

    pub fn char_after_cursor(&self) -> Option<char> {
        let b = clamp_char_boundary(&self.rope, self.cursor_byte);
        if b >= self.rope.len_bytes() {
            return None;
        }
        let ch_idx = self.rope.byte_to_char(b);
        Some(self.rope.char(ch_idx))
    }

    pub fn is_cursor_in_code_block(&self) -> bool {
        let bi = self.block_index_at_byte(self.cursor_byte);
        matches!(
            self.blocks.get(bi).map(|b| &b.kind),
            Some(BlockKind::CodeBlock { .. })
        )
    }

    pub fn is_cursor_in_math(&self) -> bool {
        let bi = self.block_index_at_byte(self.cursor_byte);
        let Some(block) = self.blocks.get(bi) else {
            return false;
        };
        if matches!(block.kind, BlockKind::MathBlock { .. }) {
            return true;
        }
        let rel = self.cursor_byte.saturating_sub(block.byte_start);
        block.inlines.iter().any(|sp| {
            matches!(sp.kind, InlineSpanKind::Math { .. }) && rel > sp.start && rel < sp.end
        })
    }

    pub fn replace_range(&mut self, byte_start: usize, byte_end: usize, new_text: &str) {
        let s = clamp_char_boundary(&self.rope, byte_start);
        let e = clamp_char_boundary(&self.rope, byte_end).max(s);
        let cursor_after = s + new_text.len();
        self.apply_edit(s, e, new_text, cursor_after, CoalesceKind::None, true);
    }

    pub fn replace_all_matches(
        &mut self,
        query: &str,
        replacement: &str,
        case_sensitive: bool,
    ) -> usize {
        if query.is_empty() {
            return 0;
        }
        let full = self.full_text();
        let hits = crate::vault_index::find_all_in_text(&full, query, case_sensitive);
        if hits.is_empty() {
            return 0;
        }
        let first_s = hits[0].0;
        let last_e = hits[hits.len() - 1].1;
        let mut out = String::with_capacity((last_e - first_s) + hits.len() * replacement.len());
        let mut cur = first_s;
        for (s, e) in &hits {
            out.push_str(&full[cur..*s]);
            out.push_str(replacement);
            cur = *e;
        }
        let cursor_after = first_s + out.len();
        self.apply_edit(first_s, last_e, &out, cursor_after, CoalesceKind::None, true);
        hits.len()
    }

    /// Replace full text via an undoable edit while keeping the cursor safely clamped.
    pub fn rewrite_buffer_preserve_cursor(&mut self, new_text: &str) {
        let old_len = self.len_bytes();
        let cur = self.cursor_byte.min(new_text.len());
        self.apply_edit(0, old_len, new_text, cur, CoalesceKind::None, true);
        self.cursor_byte = clamp_char_boundary(&self.rope, self.cursor_byte);
        self.selection_anchor = None;
    }

    /// Toggle `- [ ] ` ↔ `- [x] ` on a task list block without disturbing cursor if elsewhere.
    pub fn toggle_task_item(&mut self, block_byte_start: usize) -> bool {
        let line_idx = self
            .rope
            .byte_to_line(clamp_char_boundary(&self.rope, block_byte_start));
        let (line_start, _line_end, _) = line_byte_bounds(&self.rope, line_idx);
        let line = line_content_no_nl(&self.rope, line_idx);
        let Some((indent, _marker_len, false, Some(checked))) = parse_list_prefix(&line) else {
            return false;
        };
        // "- [ ] " -> checkbox char is at indent + 3
        let check_rel = indent + 3;
        if check_rel >= line.len() {
            return false;
        }
        let abs_s = line_start + check_rel;
        let abs_e = abs_s + 1;
        let new_ch = if checked { " " } else { "x" };
        let keep_cursor = self.cursor_byte;
        self.apply_edit(abs_s, abs_e, new_ch, keep_cursor, CoalesceKind::None, true);
        true
    }

    /// Smart pair backspace: delete matching empty pair `(|)`, `[|]`, `{|}`, `"|"`, `'|'`, `` `|` ``, `$|$`.
    pub fn delete_pair_at_cursor(&mut self) -> bool {
        if self.selection_range().is_some() {
            return false;
        }
        let prev = self.char_before_cursor();
        let next = self.char_after_cursor();
        let is_pair = matches!(
            (prev, next),
            (Some('('), Some(')'))
                | (Some('['), Some(']'))
                | (Some('{'), Some('}'))
                | (Some('"'), Some('"'))
                | (Some('\''), Some('\''))
                | (Some('`'), Some('`'))
                | (Some('$'), Some('$'))
        );
        if !is_pair {
            return false;
        }
        let cur = self.cursor_byte;
        let prev_b = self.prev_char_pos(cur);
        // Avoid treating escaped opener like `\(` as an auto-pair.
        if prev_b > 0 && self.rope.char(self.rope.byte_to_char(prev_b) - 1) == '\\' {
            return false;
        }
        let next_b = self.next_char_pos(cur);
        self.apply_edit(prev_b, next_b, "", prev_b, CoalesceKind::None, true);
        true
    }

    /// Indent or dedent selected lines (or current list item line) by 2 spaces.
    /// Returns true if handled as a block indent/dedent; false if caller should insert plain spaces.
    pub fn indent_selection_or_line(&mut self, dedent: bool) -> bool {
        let sel = self.selection_range();
        let (start_line, end_line) = if let Some((s, e)) = sel {
            let sl = self.rope.byte_to_line(s);
            let el_raw = self.rope.byte_to_line(e);
            let el_start = self.rope.line_to_byte(el_raw);
            let el = if e == el_start && el_raw > sl {
                el_raw - 1
            } else {
                el_raw
            };
            (sl, el)
        } else {
            let l = self.rope.byte_to_line(self.cursor_byte);
            let text = line_content_no_nl(&self.rope, l);
            let is_list = parse_list_prefix(&text).is_some();
            if !dedent && !is_list {
                return false;
            }
            (l, l)
        };

        let is_multiline = end_line > start_line;
        if !dedent && !is_multiline {
            let l_text = line_content_no_nl(&self.rope, start_line);
            if parse_list_prefix(&l_text).is_none() {
                return false;
            }
        }

        let region_start = self.rope.line_to_byte(start_line);
        let (_, region_end, _) = line_byte_bounds(&self.rope, end_line);
        let region_text = self.rope.byte_slice(region_start..region_end).to_string();
        let mut new_lines = Vec::new();
        let mut first_delta: isize = 0;
        let mut total_delta: isize = 0;

        for (idx, line) in region_text.split('\n').enumerate() {
            let (updated, delta) = if dedent {
                if let Some(rest) = line.strip_prefix("  ") {
                    (rest.to_string(), -2isize)
                } else if let Some(rest) = line.strip_prefix('\t') {
                    (rest.to_string(), -1isize)
                } else if let Some(rest) = line.strip_prefix(' ') {
                    (rest.to_string(), -1isize)
                } else {
                    (line.to_string(), 0isize)
                }
            } else {
                (format!("  {line}"), 2isize)
            };
            if idx == 0 {
                first_delta = delta;
            }
            total_delta += delta;
            new_lines.push(updated);
        }

        if total_delta == 0 {
            return true;
        }
        let replacement = new_lines.join("\n");
        let new_cursor = if sel.is_some() {
            (self.cursor_byte as isize + if self.cursor_byte >= region_end { total_delta } else if self.cursor_byte > region_start { first_delta } else { 0 })
                .max(region_start as isize) as usize
        } else {
            (self.cursor_byte as isize + first_delta).max(region_start as isize) as usize
        };
        let new_anchor = sel.map(|_| {
            let anc = self.selection_anchor.unwrap_or(self.cursor_byte);
            (anc as isize + if anc >= region_end { total_delta } else if anc > region_start { first_delta } else { 0 })
                .max(region_start as isize) as usize
        });

        self.apply_edit(
            region_start,
            region_end,
            &replacement,
            new_cursor.min(region_start + replacement.len()),
            CoalesceKind::None,
            true,
        );
        self.selection_anchor = new_anchor.map(|a| clamp_char_boundary(&self.rope, a));
        true
    }

    pub fn find_footnote_def_byte(&self, label: &str) -> Option<usize> {
        let needle = label.trim().to_lowercase();
        if needle.is_empty() {
            return None;
        }
        self.blocks.iter().find_map(|b| match &b.kind {
            BlockKind::FootnoteDef { label: def_lbl, .. }
                if def_lbl.to_lowercase() == needle =>
            {
                Some(b.byte_start)
            }
            _ => None,
        })
    }

    pub fn find_footnote_ref_byte(&self, label: &str) -> Option<usize> {
        let needle = label.trim().to_lowercase();
        if needle.is_empty() {
            return None;
        }
        for b in &self.blocks {
            if matches!(b.kind, BlockKind::FootnoteDef { .. }) {
                continue;
            }
            for sp in &b.inlines {
                if let InlineSpanKind::FootnoteRef { label: r_lbl, .. } = &sp.kind {
                    if r_lbl.to_lowercase() == needle {
                        return Some(b.byte_start + sp.start);
                    }
                }
            }
        }
        None
    }

    pub fn prev_char_pos(&self, byte_pos: usize) -> usize {
        if byte_pos == 0 {
            return 0;
        }
        let ch = self.rope.byte_to_char(clamp_char_boundary(&self.rope, byte_pos));
        if ch == 0 { 0 } else { self.rope.char_to_byte(ch - 1) }
    }

    pub fn next_char_pos(&self, byte_pos: usize) -> usize {
        let b = clamp_char_boundary(&self.rope, byte_pos);
        if b >= self.rope.len_bytes() {
            return self.rope.len_bytes();
        }
        let ch = self.rope.byte_to_char(b);
        self.rope.char_to_byte(ch + 1)
    }

    pub fn prev_word_boundary(&self, byte_pos: usize) -> usize {
        let b = clamp_char_boundary(&self.rope, byte_pos);
        let mut ch_idx = self.rope.byte_to_char(b);
        while ch_idx > 0
            && matches!(
                classify_word_char(self.rope.char(ch_idx - 1)),
                WordClass::Whitespace | WordClass::Punct
            )
        {
            ch_idx -= 1;
        }
        if ch_idx == 0 {
            return 0;
        }
        let target = classify_word_char(self.rope.char(ch_idx - 1));
        while ch_idx > 0 && classify_word_char(self.rope.char(ch_idx - 1)) == target {
            ch_idx -= 1;
        }
        self.rope.char_to_byte(ch_idx)
    }

    pub fn next_word_boundary(&self, byte_pos: usize) -> usize {
        let b = clamp_char_boundary(&self.rope, byte_pos);
        let total = self.rope.len_chars();
        let mut ch_idx = self.rope.byte_to_char(b);
        while ch_idx < total
            && matches!(
                classify_word_char(self.rope.char(ch_idx)),
                WordClass::Whitespace | WordClass::Punct
            )
        {
            ch_idx += 1;
        }
        if ch_idx >= total {
            return self.rope.len_bytes();
        }
        let target = classify_word_char(self.rope.char(ch_idx));
        while ch_idx < total && classify_word_char(self.rope.char(ch_idx)) == target {
            ch_idx += 1;
        }
        self.rope.char_to_byte(ch_idx)
    }

    /// Returns the contiguous same-class token range around `byte_pos` (used by double-click).
    pub fn word_range_at(&self, byte_pos: usize) -> (usize, usize) {
        let total = self.rope.len_chars();
        if total == 0 {
            return (0, 0);
        }
        let b = clamp_char_boundary(&self.rope, byte_pos);
        let mut anchor = self.rope.byte_to_char(b);
        if anchor >= total {
            anchor = total - 1;
        }
        let cls = classify_word_char(self.rope.char(anchor));
        let mut start = anchor;
        while start > 0 && classify_word_char(self.rope.char(start - 1)) == cls {
            start -= 1;
        }
        let mut end = anchor + 1;
        while end < total && classify_word_char(self.rope.char(end)) == cls {
            end += 1;
        }
        (self.rope.char_to_byte(start), self.rope.char_to_byte(end))
    }

    pub fn undo(&mut self) -> bool {
        let Some(op) = self.undo_stack.pop() else {
            return false;
        };
        let end = op.byte_start + op.new_text.len();
        self.apply_edit_raw(op.byte_start, end, &op.old_text, op.cursor_before);
        self.redo_stack.push(op);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(op) = self.redo_stack.pop() else {
            return false;
        };
        let end = op.byte_start + op.old_text.len();
        self.apply_edit_raw(op.byte_start, end, &op.new_text, op.cursor_after);
        self.undo_stack.push(op);
        true
    }

    fn apply_edit(
        &mut self,
        byte_start: usize,
        byte_end: usize,
        new_text: &str,
        cursor_after: usize,
        coalesce: CoalesceKind,
        record_undo: bool,
    ) {
        let old_text = self.rope.byte_slice(byte_start..byte_end).to_string();
        let cursor_before = self.cursor_byte;
        let now = Instant::now();

        self.apply_edit_raw(byte_start, byte_end, new_text, cursor_after);
        self.last_edit_at = Some(now);

        if record_undo {
            let merged = if let Some(last) = self.undo_stack.last_mut() {
                if coalesce != CoalesceKind::None
                    && last.coalesce_kind == coalesce
                    && now.duration_since(last.timestamp) < Duration::from_millis(450)
                {
                    if coalesce == CoalesceKind::InsertText
                        && last.byte_start + last.new_text.len() == byte_start
                    {
                        last.new_text.push_str(new_text);
                        last.cursor_after = cursor_after;
                        last.timestamp = now;
                        true
                    } else if coalesce == CoalesceKind::DeleteText && byte_end == last.byte_start {
                        let mut combined = old_text.clone();
                        combined.push_str(&last.old_text);
                        last.byte_start = byte_start;
                        last.old_text = combined;
                        last.cursor_after = cursor_after;
                        last.timestamp = now;
                        true
                    } else {
                        false
                    }
                } else {
                    false
                }
            } else {
                false
            };

            if !merged {
                self.undo_stack.push(EditOp {
                    byte_start,
                    old_text,
                    new_text: new_text.to_string(),
                    cursor_before,
                    cursor_after,
                    timestamp: now,
                    coalesce_kind: coalesce,
                });
                if self.undo_stack.len() > 256 {
                    self.undo_stack.remove(0);
                }
            }
            self.redo_stack.clear();
        }
    }

    fn apply_edit_raw(
        &mut self,
        byte_start: usize,
        byte_end: usize,
        new_text: &str,
        cursor_after: usize,
    ) {
        let t0 = Instant::now();
        let old_len_lines = self.rope.len_lines();
        let old_text_affected = self.rope.byte_slice(byte_start..byte_end).to_string();
        let dirty_start_line = self.rope.byte_to_line(byte_start);
        let dirty_end_line_old = self.rope.byte_to_line(byte_end);

        let char_start = self.rope.byte_to_char(byte_start);
        let char_end = self.rope.byte_to_char(byte_end);
        self.rope.remove(char_start..char_end);
        self.rope.insert(char_start, new_text);

        let new_len_lines = self.rope.len_lines();
        let line_delta = new_len_lines as isize - old_len_lines as isize;
        let byte_delta = new_text.len() as isize - (byte_end - byte_start) as isize;
        let dirty_end_line_new = (dirty_end_line_old as isize + line_delta).max(dirty_start_line as isize) as usize;

        self.cursor_byte = clamp_char_boundary(&self.rope, cursor_after);
        self.selection_anchor = None;
        self.preferred_x = None;

        if may_affect_macros(&old_text_affected) || may_affect_macros(new_text) {
            self.macros_dirty = true;
        }

        // Incremental block re-parse
        self.incremental_reparse(dirty_start_line, dirty_end_line_old, dirty_end_line_new, line_delta, byte_delta);
        self.content_hash = hash_rope(&self.rope);
        self.last_parse_ms = t0.elapsed().as_secs_f32() * 1000.0;
        self.refresh_doc_macros_if_needed();
    }

    pub fn refresh_doc_macros_if_needed(&mut self) {
        if self.macros_dirty {
            let text = self.rope.to_string();
            self.doc_macros = crate::macros::MacroRegistry::extract_from_markdown(&text);
            self.macros_dirty = false;
        }
    }

    pub fn full_reparse(&mut self) {
        let t0 = Instant::now();
        let total_lines = self.rope.len_lines();
        let mut line = 0;
        let mut blocks = Vec::new();
        while line < total_lines {
            let block = parse_block_at(&self.rope, line);
            line = block.end_line;
            blocks.push(block);
        }
        self.last_reparsed_blocks = blocks.len();
        self.blocks = blocks;
        self.last_parse_ms = t0.elapsed().as_secs_f32() * 1000.0;
    }

    fn incremental_reparse(
        &mut self,
        dirty_start_line: usize,
        _dirty_end_line_old: usize,
        dirty_end_line_new: usize,
        line_delta: isize,
        byte_delta: isize,
    ) {
        if self.blocks.is_empty() {
            self.full_reparse();
            return;
        }

        // Find the first old block that might be affected (start 1 block earlier to catch boundary merges).
        let mut start_block_idx = self
            .blocks
            .partition_point(|b| b.end_line <= dirty_start_line);
        if start_block_idx > 0 {
            start_block_idx -= 1;
        }
        // If we land inside or right after a multi-line delimiter block that could merge upwards, step back safely.
        let mut cur_line = self.blocks[start_block_idx].start_line;
        let total_lines = self.rope.len_lines();

        // Build shifted suffix index lookup starting from blocks strictly after dirty region.
        let suffix_search_start = start_block_idx;
        let mut new_blocks: Vec<Block> = Vec::new();
        let mut suffix_match_idx: Option<usize> = None;

        while cur_line < total_lines {
            let block = parse_block_at(&self.rope, cur_line);
            cur_line = block.end_line;
            let is_past_dirty = block.start_line > dirty_end_line_new + 1;
            let block_hash = block.hash;
            let block_start_line = block.start_line;
            let block_byte_start = block.byte_start;
            let is_delimited = matches!(
                block.kind,
                BlockKind::Frontmatter { .. }
                    | BlockKind::MathBlock { .. }
                    | BlockKind::CodeBlock { .. }
                    | BlockKind::Table { .. }
                    | BlockKind::Callout { .. }
            );
            new_blocks.push(block);

            // Try to re-sync with an unchanged old block in the suffix.
            if is_past_dirty && !is_delimited {
                // Find an old block whose shifted start_line matches `block_start_line`.
                let mut idx = suffix_search_start;
                while idx < self.blocks.len() {
                    let old_shifted_line = self.blocks[idx].start_line as isize + line_delta;
                    if old_shifted_line > block_start_line as isize {
                        break;
                    }
                    if old_shifted_line == block_start_line as isize {
                        let old_shifted_byte = self.blocks[idx].byte_start as isize + byte_delta;
                        if old_shifted_byte == block_byte_start as isize
                            && self.blocks[idx].hash == block_hash
                        {
                            suffix_match_idx = Some(idx + 1);
                        }
                        break;
                    }
                    idx += 1;
                }
                if suffix_match_idx.is_some() {
                    break;
                }
            }
        }

        self.last_reparsed_blocks = new_blocks.len();

        let mut merged = Vec::with_capacity(
            start_block_idx + new_blocks.len() + self.blocks.len().saturating_sub(suffix_match_idx.unwrap_or(self.blocks.len())),
        );
        merged.extend(self.blocks.drain(..start_block_idx));
        merged.extend(new_blocks);

        if let Some(after_idx_global) = suffix_match_idx {
            let local_after = after_idx_global.saturating_sub(start_block_idx);
            if local_after < self.blocks.len() {
                for mut b in self.blocks.drain(local_after..) {
                    shift_block(&mut b, line_delta, byte_delta);
                    merged.push(b);
                }
            }
        }

        self.blocks = merged;
    }

    #[allow(dead_code)]
    pub fn block_index_at_byte(&self, byte_pos: usize) -> usize {
        if self.blocks.is_empty() {
            return 0;
        }
        let idx = self.blocks.partition_point(|b| b.raw_end <= byte_pos);
        idx.min(self.blocks.len() - 1)
    }
}

fn shift_block(b: &mut Block, line_delta: isize, byte_delta: isize) {
    b.start_line = (b.start_line as isize + line_delta) as usize;
    b.end_line = (b.end_line as isize + line_delta) as usize;
    b.byte_start = (b.byte_start as isize + byte_delta) as usize;
    b.byte_end = (b.byte_end as isize + byte_delta) as usize;
    b.raw_end = (b.raw_end as isize + byte_delta) as usize;
}

fn may_affect_macros(s: &str) -> bool {
    s.contains("\\newcommand")
        || s.contains("\\renewcommand")
        || s.contains("\\providecommand")
        || s.contains("\\def")
        || s.contains("\\DeclareMathOperator")
}

pub fn clamp_char_boundary(rope: &Rope, byte_pos: usize) -> usize {
    let total_bytes = rope.len_bytes();
    let b = byte_pos.min(total_bytes);
    if b == total_bytes {
        return total_bytes;
    }
    let (chunk, chunk_byte_start, _, _) = rope.chunk_at_byte(b);
    let mut rel = b - chunk_byte_start;
    while rel > 0 && !chunk.is_char_boundary(rel) {
        rel -= 1;
    }
    chunk_byte_start + rel
}

/// Advance past a backslash at `i` and the full UTF-8 character following it (if any).
fn advance_escaped(s: &str, i: usize) -> usize {
    if i + 1 < s.len() {
        let ch = s[i + 1..].chars().next().unwrap();
        i + 1 + ch.len_utf8()
    } else {
        i + 1
    }
}

fn hash_str(s: &str) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish()
}

fn hash_rope(rope: &Rope) -> u64 {
    let mut h = std::collections::hash_map::DefaultHasher::new();
    for chunk in rope.chunks() {
        h.write(chunk.as_bytes());
    }
    h.finish()
}

fn line_content_no_nl(rope: &Rope, line_idx: usize) -> String {
    let s = rope.line(line_idx).to_string();
    s.strip_suffix('\n').unwrap_or(&s).to_string()
}

fn line_byte_bounds(rope: &Rope, line_idx: usize) -> (usize, usize, usize) {
    let start = rope.line_to_byte(line_idx);
    let line_slice = rope.line(line_idx);
    let raw_len = line_slice.len_bytes();
    let raw_end = start + raw_len;
    let byte_end = if raw_len > 0 && line_slice.byte(raw_len - 1) == b'\n' {
        raw_end - 1
    } else {
        raw_end
    };
    (start, byte_end, raw_end)
}

fn parse_block_at(rope: &Rope, start_line: usize) -> Block {
    let total_lines = rope.len_lines();
    let (byte_start, line_byte_end, line_raw_end) = line_byte_bounds(rope, start_line);
    let line = line_content_no_nl(rope, start_line);
    let trimmed = line.trim();

    // 1. Empty line
    if trimmed.is_empty() {
        return Block {
            start_line,
            end_line: start_line + 1,
            byte_start,
            byte_end: line_byte_end,
            raw_end: line_raw_end,
            hash: hash_str(&line),
            kind: BlockKind::Empty,
            inlines: Vec::new(),
        };
    }

    // 1b. YAML Frontmatter (`---\n...\n---` strictly at line 0)
    if start_line == 0 {
        if let Some(fm_block) = try_parse_frontmatter(rope) {
            return fm_block;
        }
    }

    // 2. Display math block `$$...$$`
    if let Some(after_open) = trimmed.strip_prefix("$$") {
        // Single-line `$$...$$` (only when nothing non-whitespace follows the closing `$$`)
        if let Some(end_idx) = find_closing_double_dollar(after_open) {
            if after_open[end_idx + 2..].trim().is_empty() {
                let tex = after_open[..end_idx].trim().to_string();
                return Block {
                    start_line,
                    end_line: start_line + 1,
                    byte_start,
                    byte_end: line_byte_end,
                    raw_end: line_raw_end,
                    hash: hash_str(&line),
                    kind: BlockKind::MathBlock { tex, closed: true },
                    inlines: Vec::new(),
                };
            }
        } else {
            // Multi-line `$$\n...\n$$`
            let mut tex = String::new();
            if !after_open.trim().is_empty() {
                tex.push_str(after_open.trim_start());
                tex.push('\n');
            }
            let mut cur = start_line + 1;
            let mut closed = false;
            let mut end_byte = line_byte_end;
            let mut raw_end = line_raw_end;

            while cur < total_lines {
                let (_, cb_end, cr_end) = line_byte_bounds(rope, cur);
                let l = line_content_no_nl(rope, cur);
                end_byte = cb_end;
                raw_end = cr_end;
                if let Some(close_pos) = find_closing_double_dollar(&l) {
                    let before = l[..close_pos].trim_end();
                    if !before.is_empty() {
                        tex.push_str(before);
                    }
                    cur += 1;
                    closed = true;
                    break;
                } else {
                    tex.push_str(&l);
                    tex.push('\n');
                    cur += 1;
                }
            }

            let full = rope.byte_slice(byte_start..end_byte).to_string();
            return Block {
                start_line,
                end_line: cur,
                byte_start,
                byte_end: end_byte,
                raw_end,
                hash: hash_str(&full),
                kind: BlockKind::MathBlock {
                    tex: tex.trim().to_string(),
                    closed,
                },
                inlines: Vec::new(),
            };
        }
    }

    // 3. Fenced code block ```...```
    if let Some(after_fence) = trimmed.strip_prefix("```") {
        let lang = after_fence.trim().to_string();
        let mut cur = start_line + 1;
        let mut closed = false;
        let mut end_byte = line_byte_end;
        let mut raw_end = line_raw_end;
        while cur < total_lines {
            let (_, cb_end, cr_end) = line_byte_bounds(rope, cur);
            let l = line_content_no_nl(rope, cur);
            end_byte = cb_end;
            raw_end = cr_end;
            if l.trim_start().starts_with("```") {
                cur += 1;
                closed = true;
                break;
            }
            cur += 1;
        }
        let full = rope.byte_slice(byte_start..end_byte).to_string();
        return Block {
            start_line,
            end_line: cur,
            byte_start,
            byte_end: end_byte,
            raw_end,
            hash: hash_str(&full),
            kind: BlockKind::CodeBlock { lang, closed },
            inlines: Vec::new(),
        };
    }

    // 4. Horizontal rule
    if is_horizontal_rule(trimmed) {
        return Block {
            start_line,
            end_line: start_line + 1,
            byte_start,
            byte_end: line_byte_end,
            raw_end: line_raw_end,
            hash: hash_str(&line),
            kind: BlockKind::HorizontalRule,
            inlines: Vec::new(),
        };
    }

    // 4b. GFM Pipe Table
    if let Some(table_block) = try_parse_table(rope, start_line) {
        return table_block;
    }

    // 4c. Standalone image / PDF / note embed: `![[...]]` or `![alt](url)`
    if let Some(embed_block) = try_parse_embed_block(&line, start_line, byte_start, line_byte_end, line_raw_end) {
        return embed_block;
    }

    // 5. Heading
    if let Some((level, marker_len)) = parse_heading_prefix(&line) {
        let inlines = parse_inlines(&line, marker_len);
        return Block {
            start_line,
            end_line: start_line + 1,
            byte_start,
            byte_end: line_byte_end,
            raw_end: line_raw_end,
            hash: hash_str(&line),
            kind: BlockKind::Heading { level, marker_len },
            inlines,
        };
    }

    // 6. Obsidian Callout (`> [!type][+-] Optional title`)
    if let Some(callout_block) = try_parse_callout(rope, start_line) {
        return callout_block;
    }

    // 6b. Blockquote
    if let Some(marker_len) = parse_quote_prefix(&line) {
        let inlines = parse_inlines(&line, marker_len);
        return Block {
            start_line,
            end_line: start_line + 1,
            byte_start,
            byte_end: line_byte_end,
            raw_end: line_raw_end,
            hash: hash_str(&line),
            kind: BlockKind::Quote { marker_len },
            inlines,
        };
    }

    // 6c. Footnote definition (`[^label]: content`)
    if let Some((label, marker_len)) = parse_footnote_def_prefix(&line) {
        let inlines = parse_inlines(&line, marker_len);
        return Block {
            start_line,
            end_line: start_line + 1,
            byte_start,
            byte_end: line_byte_end,
            raw_end: line_raw_end,
            hash: hash_str(&line),
            kind: BlockKind::FootnoteDef { label, marker_len },
            inlines,
        };
    }

    // 7. List item (including task list `- [ ] ` / `- [x] `)
    if let Some((indent, marker_len, ordered, task)) = parse_list_prefix(&line) {
        let inlines = parse_inlines(&line, indent + marker_len);
        return Block {
            start_line,
            end_line: start_line + 1,
            byte_start,
            byte_end: line_byte_end,
            raw_end: line_raw_end,
            hash: hash_str(&line),
            kind: BlockKind::ListItem {
                indent,
                marker_len,
                ordered,
                task,
            },
            inlines,
        };
    }

    // 8. Normal paragraph line
    let inlines = parse_inlines(&line, 0);
    Block {
        start_line,
        end_line: start_line + 1,
        byte_start,
        byte_end: line_byte_end,
        raw_end: line_raw_end,
        hash: hash_str(&line),
        kind: BlockKind::Paragraph,
        inlines,
    }
}

pub fn strip_quote_marker(line: &str) -> &str {
    if let Some(m) = parse_quote_prefix(line) {
        &line[m..]
    } else {
        line
    }
}

pub fn parse_page_fragment(target: &str) -> (String, Option<usize>) {
    if let Some((path, frag)) = target.split_once('#') {
        let low = frag.trim().to_ascii_lowercase();
        let page = low
            .strip_prefix("page=")
            .or_else(|| low.strip_prefix("p="))
            .or_else(|| low.strip_prefix('p'))
            .and_then(|s| s.trim().split(&['&', '#'][..]).next()?.parse::<usize>().ok())
            .filter(|&p| p >= 1);
        (path.trim().to_string(), page)
    } else {
        (target.trim().to_string(), None)
    }
}

pub fn parse_alt_and_width(alt_raw: &str) -> (String, Option<f32>) {
    let trimmed = alt_raw.trim();
    if let Some((left, right)) = trimmed.rsplit_once('|') {
        if let Some(w) = parse_embed_width(right) {
            return (left.trim().to_string(), Some(w));
        }
    }
    if let Some(w) = parse_embed_width(trimmed) {
        return (String::new(), Some(w));
    }
    (trimmed.to_string(), None)
}

fn parse_embed_width(s: &str) -> Option<f32> {
    let t = s.trim();
    let num_part = t.split('x').next().unwrap_or(t).trim();
    if !num_part.is_empty() && num_part.bytes().all(|b| b.is_ascii_digit()) {
        num_part.parse::<f32>().ok().filter(|&v| v >= 32.0 && v <= 2400.0)
    } else {
        None
    }
}

fn parse_wiki_embed_inner(inner: &str, inner_start: usize) -> (String, usize, usize, Option<f32>, Option<usize>) {
    let parts: Vec<&str> = inner.split('|').collect();
    let raw_target = parts[0].trim();
    let target = raw_target.to_string();
    let (_path, page) = parse_page_fragment(raw_target);
    let mut width = None;
    let mut alt_s = inner_start;
    let mut alt_e = inner_start + parts[0].len();
    if parts.len() >= 2 {
        let mut cursor = inner_start + parts[0].len() + 1;
        for part in &parts[1..] {
            if let Some(w) = parse_embed_width(part) {
                width = Some(w);
            } else {
                alt_s = cursor;
                alt_e = cursor + part.len();
            }
            cursor += part.len() + 1;
        }
    }
    (target, alt_s, alt_e, width, page)
}

fn try_parse_embed_block(
    line: &str,
    start_line: usize,
    byte_start: usize,
    line_byte_end: usize,
    line_raw_end: usize,
) -> Option<Block> {
    let trimmed = line.trim();
    if let Some(after) = trimmed.strip_prefix("![[") {
        if let Some(inner) = after.strip_suffix("]]") {
            if !inner.is_empty() && !inner.contains("]]") {
                let (target, alt_s, alt_e, width, page) = parse_wiki_embed_inner(inner, 0);
                let alt = if alt_e > alt_s && alt_s > 0 {
                    inner[alt_s..alt_e].trim().to_string()
                } else {
                    String::new()
                };
                return Some(Block {
                    start_line,
                    end_line: start_line + 1,
                    byte_start,
                    byte_end: line_byte_end,
                    raw_end: line_raw_end,
                    hash: hash_str(line),
                    kind: BlockKind::Embed {
                        target,
                        alt,
                        width,
                        page,
                        is_wiki: true,
                    },
                    inlines: Vec::new(),
                });
            }
        }
    }
    if trimmed.starts_with("![") {
        if let Some((ls, le, url, end_idx)) = parse_markdown_link(trimmed, 1) {
            if end_idx == trimmed.len() && !url.is_empty() {
                let alt_raw = &trimmed[ls..le];
                let (alt, width) = parse_alt_and_width(alt_raw);
                let decoded_url = percent_decode(url.trim());
                let (_, page) = parse_page_fragment(&decoded_url);
                return Some(Block {
                    start_line,
                    end_line: start_line + 1,
                    byte_start,
                    byte_end: line_byte_end,
                    raw_end: line_raw_end,
                    hash: hash_str(line),
                    kind: BlockKind::Embed {
                        target: decoded_url,
                        alt,
                        width,
                        page,
                        is_wiki: false,
                    },
                    inlines: Vec::new(),
                });
            }
        }
    }
    None
}

fn try_parse_callout(rope: &Rope, start_line: usize) -> Option<Block> {
    let first_line = line_content_no_nl(rope, start_line);
    let marker_len = parse_quote_prefix(&first_line)?;
    let after_q = first_line[marker_len..].trim_start();
    let after_open = after_q.strip_prefix("[!")?;
    let close_rel = after_open.find(']')?;
    let callout_type = after_open[..close_rel].trim().to_string();
    if callout_type.is_empty() || callout_type.contains(' ') {
        return None;
    }
    let after_close = &after_open[close_rel + 1..];
    let (fold, title_raw) = if let Some(rest) = after_close.strip_prefix('+') {
        (CalloutFold::Open, rest.trim())
    } else if let Some(rest) = after_close.strip_prefix('-') {
        (CalloutFold::Closed, rest.trim())
    } else {
        (CalloutFold::None, after_close.trim())
    };
    let title = title_raw.to_string();

    let (byte_start, mut end_byte, mut raw_end) = line_byte_bounds(rope, start_line);
    let total_lines = rope.len_lines();
    let mut cur = start_line + 1;
    while cur < total_lines {
        let l = line_content_no_nl(rope, cur);
        if parse_quote_prefix(&l).is_none() {
            break;
        }
        let (_, cb_end, cr_end) = line_byte_bounds(rope, cur);
        end_byte = cb_end;
        raw_end = cr_end;
        cur += 1;
    }

    let full = rope.byte_slice(byte_start..end_byte).to_string();
    Some(Block {
        start_line,
        end_line: cur,
        byte_start,
        byte_end: end_byte,
        raw_end,
        hash: hash_str(&full),
        kind: BlockKind::Callout {
            callout_type,
            title,
            fold,
        },
        inlines: Vec::new(),
    })
}

#[derive(Debug, Clone)]
pub enum CalloutBodyItem {
    Paragraph(String),
    ListItem {
        ordered: bool,
        marker: String,
        text: String,
        task: Option<bool>,
    },
    MathBlock(String),
    CodeBlock { lang: String, code: String },
    Spacer,
}

pub fn parse_callout_body(doc: &Document, block: &Block) -> Vec<CalloutBodyItem> {
    let mut raw_lines: Vec<String> = Vec::new();
    for line_idx in (block.start_line + 1)..block.end_line {
        if line_idx >= doc.len_lines() {
            break;
        }
        let l = line_content_no_nl(&doc.rope, line_idx);
        raw_lines.push(strip_quote_marker(&l).to_string());
    }
    parse_callout_body_lines(&raw_lines)
}

pub fn parse_callout_body_lines(lines: &[String]) -> Vec<CalloutBodyItem> {
    let mut items = Vec::new();
    let mut i = 0;
    while i < lines.len() {
        let l = &lines[i];
        let t = l.trim();
        if t.is_empty() {
            items.push(CalloutBodyItem::Spacer);
            i += 1;
            continue;
        }
        if let Some(after) = t.strip_prefix("$$") {
            if let Some(close) = find_closing_double_dollar(after) {
                if after[close + 2..].trim().is_empty() {
                    items.push(CalloutBodyItem::MathBlock(after[..close].trim().to_string()));
                    i += 1;
                    continue;
                }
                items.push(CalloutBodyItem::Paragraph(l.to_string()));
                i += 1;
                continue;
            }
            let mut tex = String::new();
            if !after.trim().is_empty() {
                tex.push_str(after.trim());
                tex.push('\n');
            }
            i += 1;
            while i < lines.len() {
                let ml = &lines[i];
                if let Some(close) = find_closing_double_dollar(ml) {
                    let before = ml[..close].trim_end();
                    if !before.is_empty() {
                        tex.push_str(before);
                    }
                    i += 1;
                    break;
                }
                tex.push_str(ml);
                tex.push('\n');
                i += 1;
            }
            items.push(CalloutBodyItem::MathBlock(tex.trim().to_string()));
            continue;
        }
        if let Some(after) = t.strip_prefix("```") {
            let lang = after.trim().to_string();
            let mut code = Vec::new();
            i += 1;
            while i < lines.len() {
                if lines[i].trim_start().starts_with("```") {
                    i += 1;
                    break;
                }
                code.push(lines[i].as_str());
                i += 1;
            }
            items.push(CalloutBodyItem::CodeBlock {
                lang,
                code: code.join("\n"),
            });
            continue;
        }
        if let Some((indent, marker_len, ordered, task)) = parse_list_prefix(l) {
            let marker = l[indent..indent + marker_len].trim().to_string();
            let text = l[indent + marker_len..].to_string();
            items.push(CalloutBodyItem::ListItem {
                ordered,
                marker,
                text,
                task,
            });
            i += 1;
            continue;
        }
        items.push(CalloutBodyItem::Paragraph(l.to_string()));
        i += 1;
    }
    items
}

#[derive(Copy, Clone, PartialEq, Eq)]
enum WordClass {
    Whitespace,
    Word,
    Cjk,
    Punct,
}

fn is_cjk_word_char(c: char) -> bool {
    matches!(
        c as u32,
        0x2E80..=0x2EFF
            | 0x3040..=0x30FF
            | 0x31F0..=0x31FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xAC00..=0xD7AF
            | 0xF900..=0xFAFF
            | 0x20000..=0x2CEAF
    )
}

fn classify_word_char(c: char) -> WordClass {
    if c.is_whitespace() {
        WordClass::Whitespace
    } else if is_cjk_word_char(c) {
        WordClass::Cjk
    } else if c.is_alphanumeric() || c == '_' {
        WordClass::Word
    } else {
        WordClass::Punct
    }
}

pub(crate) fn find_closing_double_dollar(s: &str) -> Option<usize> {
    let bytes = s.as_bytes();
    let mut i = 0;
    while i + 1 < bytes.len() {
        if bytes[i] == b'\\' {
            i = advance_escaped(s, i);
            continue;
        }
        if bytes[i] == b'$' && bytes[i + 1] == b'$' {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn is_horizontal_rule(trimmed: &str) -> bool {
    if trimmed.len() < 3 {
        return false;
    }
    let ch = trimmed.chars().next().unwrap();
    if ch != '-' && ch != '*' && ch != '_' {
        return false;
    }
    let mut count = 0;
    for c in trimmed.chars() {
        if c == ch {
            count += 1;
        } else if !c.is_whitespace() {
            return false;
        }
    }
    count >= 3
}

fn parse_heading_prefix(line: &str) -> Option<(u8, usize)> {
    let bytes = line.as_bytes();
    let mut level = 0;
    while level < bytes.len() && level < 6 && bytes[level] == b'#' {
        level += 1;
    }
    if level > 0 && level < bytes.len() && bytes[level] == b' ' {
        Some((level as u8, level + 1))
    } else {
        None
    }
}

pub(crate) fn parse_quote_prefix(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() && bytes[i] == b' ' && i < 3 {
        i += 1;
    }
    if i < bytes.len() && bytes[i] == b'>' {
        if i + 1 < bytes.len() && bytes[i + 1] == b' ' {
            Some(i + 2)
        } else {
            Some(i + 1)
        }
    } else {
        None
    }
}

fn try_parse_frontmatter(rope: &Rope) -> Option<Block> {
    let total_lines = rope.len_lines();
    if total_lines < 2 {
        return None;
    }
    let first = line_content_no_nl(rope, 0);
    if first.trim() != "---" {
        return None;
    }
    let (byte_start, _, _) = line_byte_bounds(rope, 0);
    let max_scan = total_lines.min(200);
    let mut entries: Vec<(String, String)> = Vec::new();
    let mut saw_yaml_hint = false;
    let mut cur = 1usize;
    let mut cur_key: Option<String> = None;

    while cur < max_scan {
        let l = line_content_no_nl(rope, cur);
        let t = l.trim();
        if t == "---" || t == "..." {
            if entries.is_empty() && !saw_yaml_hint && cur > 1 {
                return None;
            }
            let (_, end_byte, raw_end) = line_byte_bounds(rope, cur);
            let full = rope.byte_slice(byte_start..end_byte).to_string();
            return Some(Block {
                start_line: 0,
                end_line: cur + 1,
                byte_start,
                byte_end: end_byte,
                raw_end,
                hash: hash_str(&full),
                kind: BlockKind::Frontmatter {
                    entries,
                    closed: true,
                },
                inlines: Vec::new(),
            });
        }
        if t.is_empty() || t.starts_with('#') {
            saw_yaml_hint = true;
            cur += 1;
            continue;
        }
        if let Some((k, v)) = t.split_once(':') {
            let key = k.trim();
            if !key.is_empty()
                && !key.contains(' ')
                && !l.starts_with(' ')
                && !l.starts_with('\t')
                && !l.starts_with('-')
            {
                saw_yaml_hint = true;
                entries.push((key.to_string(), v.trim().to_string()));
                cur_key = Some(key.to_string());
                cur += 1;
                continue;
            }
        }
        if let Some(item) = t.strip_prefix("- ") {
            if let Some(last_key) = &cur_key {
                if let Some((k, v)) = entries.last_mut() {
                    if k == last_key {
                        if v.is_empty() {
                            v.push_str(item.trim());
                        } else {
                            v.push_str(", ");
                            v.push_str(item.trim());
                        }
                    }
                }
                saw_yaml_hint = true;
                cur += 1;
                continue;
            }
        }
        // Not valid simple YAML frontmatter -> fall back to HorizontalRule.
        return None;
    }
    None
}

fn parse_footnote_def_prefix(line: &str) -> Option<(String, usize)> {
    let rest = line.strip_prefix("[^")?;
    let close = rest.find("]:")?;
    let label = &rest[..close];
    if label.is_empty() || label.chars().any(|c| c.is_whitespace() || c == ']') {
        return None;
    }
    let after_colon = &rest[close + 2..];
    let ws = after_colon
        .bytes()
        .take_while(|&b| b == b' ' || b == b'\t')
        .count();
    let marker_len = 2 + close + 2 + ws;
    Some((label.to_string(), marker_len))
}

pub(crate) fn parse_list_prefix(line: &str) -> Option<(usize, usize, bool, Option<bool>)> {
    let bytes = line.as_bytes();
    let mut indent = 0;
    while indent < bytes.len() && (bytes[indent] == b' ' || bytes[indent] == b'\t') {
        indent += 1;
    }
    if indent + 2 <= bytes.len()
        && matches!(bytes[indent], b'-' | b'*' | b'+')
        && bytes[indent + 1] == b' '
    {
        // Task list checkbox: "- [ ] ", "- [x] ", "- [X] "
        if indent + 5 <= bytes.len()
            && bytes[indent + 2] == b'['
            && matches!(bytes[indent + 3], b' ' | b'x' | b'X')
            && bytes[indent + 4] == b']'
            && (indent + 5 == bytes.len() || bytes[indent + 5] == b' ')
        {
            let checked = bytes[indent + 3] != b' ';
            let extra = if indent + 6 <= bytes.len() && bytes[indent + 5] == b' ' {
                6
            } else {
                5
            };
            return Some((indent, extra, false, Some(checked)));
        }
        return Some((indent, 2, false, None));
    }
    // Ordered list: digits followed by ". " or ") "
    let mut j = indent;
    while j < bytes.len() && bytes[j].is_ascii_digit() && j - indent < 9 {
        j += 1;
    }
    if j > indent
        && j + 1 < bytes.len()
        && matches!(bytes[j], b'.' | b')')
        && bytes[j + 1] == b' '
    {
        return Some((indent, j + 2 - indent, true, None));
    }
    None
}

pub(crate) fn parse_inlines(line: &str, start_offset: usize) -> Vec<InlineSpan> {
    let mut spans = Vec::new();
    let bytes = line.as_bytes();
    let mut i = start_offset;

    while i < bytes.len() {
        match bytes[i] {
            b'\\' => {
                i = advance_escaped(line, i);
                continue;
            }
            // Inline code `...`
            b'`' => {
                if let Some(close_rel) = line[i + 1..].find('`') {
                    let end = i + 1 + close_rel + 1;
                    spans.push(InlineSpan {
                        start: i,
                        end,
                        kind: InlineSpanKind::Code {
                            inner_start: i + 1,
                            inner_end: i + 1 + close_rel,
                        },
                    });
                    i = end;
                    continue;
                }
            }
            // `$$...$$` within a non-math block line (e.g. `设 $$x$$`, `- $$x$$`, `> $$x$$`),
            // and never let the second `$` of a `$$` run masquerade as an inline `$...$` opener.
            b'$' if i + 1 < bytes.len() && bytes[i + 1] == b'$' => {
                if i + 2 < bytes.len() && bytes[i + 2] == b'$' {
                    while i < bytes.len() && bytes[i] == b'$' {
                        i += 1;
                    }
                    continue;
                }
                if let Some(rel_close) = find_closing_double_dollar(&line[i + 2..]) {
                    let inner_start = i + 2;
                    let inner_end = inner_start + rel_close;
                    if !line[inner_start..inner_end].trim().is_empty() {
                        spans.push(InlineSpan {
                            start: i,
                            end: inner_end + 2,
                            kind: InlineSpanKind::Math {
                                inner_start,
                                inner_end,
                            },
                        });
                        i = inner_end + 2;
                        continue;
                    }
                }
                i += 2;
                continue;
            }
            // Inline math $...$
            b'$' => {
                if let Some(inner_end) = find_inline_math_close(line, i + 1) {
                    let inner = &line[i + 1..inner_end];
                    // Avoid matching lone currency like "$10 and $20" where inner starts with space.
                    if !inner.is_empty()
                        && !inner.starts_with(' ')
                        && !inner.ends_with(' ')
                    {
                        spans.push(InlineSpan {
                            start: i,
                            end: inner_end + 1,
                            kind: InlineSpanKind::Math {
                                inner_start: i + 1,
                                inner_end,
                            },
                        });
                        i = inner_end + 1;
                        continue;
                    }
                }
            }
            // Strikethrough ~~...~~
            b'~' if i + 1 < bytes.len() && bytes[i + 1] == b'~' => {
                if let Some(inner_end) = find_closing_delim(line, i + 2, b"~~") {
                    let inner = &line[i + 2..inner_end];
                    if !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                        spans.push(InlineSpan {
                            start: i,
                            end: inner_end + 2,
                            kind: InlineSpanKind::Strikethrough {
                                inner_start: i + 2,
                                inner_end,
                            },
                        });
                        i = inner_end + 2;
                        continue;
                    }
                }
            }
            // Highlight ==...==
            b'=' if i + 1 < bytes.len() && bytes[i + 1] == b'=' => {
                if let Some(inner_end) = find_closing_delim(line, i + 2, b"==") {
                    let inner = &line[i + 2..inner_end];
                    if !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                        spans.push(InlineSpan {
                            start: i,
                            end: inner_end + 2,
                            kind: InlineSpanKind::Highlight {
                                inner_start: i + 2,
                                inner_end,
                            },
                        });
                        i = inner_end + 2;
                        continue;
                    }
                }
            }
            // Obsidian inline comment %%...%%
            b'%' if i + 1 < bytes.len() && bytes[i + 1] == b'%' => {
                if let Some(inner_end) = find_closing_delim(line, i + 2, b"%%") {
                    spans.push(InlineSpan {
                        start: i,
                        end: inner_end + 2,
                        kind: InlineSpanKind::Comment {
                            inner_start: i + 2,
                            inner_end,
                        },
                    });
                    i = inner_end + 2;
                    continue;
                }
            }
            // Bold+Italic ***...***
            b'*' if i + 2 < bytes.len() && bytes[i + 1] == b'*' && bytes[i + 2] == b'*' => {
                if let Some(inner_end) = find_closing_delim(line, i + 3, b"***") {
                    let inner = &line[i + 3..inner_end];
                    if !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                        spans.push(InlineSpan {
                            start: i,
                            end: inner_end + 3,
                            kind: InlineSpanKind::BoldItalic {
                                inner_start: i + 3,
                                inner_end,
                            },
                        });
                        i = inner_end + 3;
                        continue;
                    }
                }
            }
            // Bold **...**
            b'*' if i + 1 < bytes.len() && bytes[i + 1] == b'*' => {
                if let Some(inner_end) = find_closing_delim(line, i + 2, b"**") {
                    let inner = &line[i + 2..inner_end];
                    if !inner.is_empty() && !inner.starts_with(' ') && !inner.ends_with(' ') {
                        spans.push(InlineSpan {
                            start: i,
                            end: inner_end + 2,
                            kind: InlineSpanKind::Bold {
                                inner_start: i + 2,
                                inner_end,
                            },
                        });
                        i = inner_end + 2;
                        continue;
                    }
                }
            }
            // Italic *...*
            b'*' => {
                if i + 1 < bytes.len() && bytes[i + 1] != b' ' && bytes[i + 1] != b'*' {
                    if let Some(inner_end) = find_closing_single_emphasis(line, i + 1, b'*') {
                        let inner = &line[i + 1..inner_end];
                        if !inner.is_empty() && !inner.ends_with(' ') {
                            spans.push(InlineSpan {
                                start: i,
                                end: inner_end + 1,
                                kind: InlineSpanKind::Italic {
                                    inner_start: i + 1,
                                    inner_end,
                                },
                            });
                            i = inner_end + 1;
                            continue;
                        }
                    }
                }
            }
            // Underscore emphasis ___...___, __...__, _..._ (respect ASCII word boundaries)
            b'_' if i == start_offset || !bytes[i - 1].is_ascii_alphanumeric() => {
                if i + 2 < bytes.len() && bytes[i + 1] == b'_' && bytes[i + 2] == b'_' {
                    if let Some(inner_end) = find_closing_delim(line, i + 3, b"___") {
                        let after = inner_end + 3;
                        let inner = &line[i + 3..inner_end];
                        if !inner.is_empty()
                            && !inner.starts_with(' ')
                            && !inner.ends_with(' ')
                            && (after >= bytes.len() || !bytes[after].is_ascii_alphanumeric())
                        {
                            spans.push(InlineSpan {
                                start: i,
                                end: after,
                                kind: InlineSpanKind::BoldItalic {
                                    inner_start: i + 3,
                                    inner_end,
                                },
                            });
                            i = after;
                            continue;
                        }
                    }
                } else if i + 1 < bytes.len() && bytes[i + 1] == b'_' {
                    if let Some(inner_end) = find_closing_delim(line, i + 2, b"__") {
                        let after = inner_end + 2;
                        let inner = &line[i + 2..inner_end];
                        if !inner.is_empty()
                            && !inner.starts_with(' ')
                            && !inner.ends_with(' ')
                            && (after >= bytes.len() || !bytes[after].is_ascii_alphanumeric())
                        {
                            spans.push(InlineSpan {
                                start: i,
                                end: after,
                                kind: InlineSpanKind::Bold {
                                    inner_start: i + 2,
                                    inner_end,
                                },
                            });
                            i = after;
                            continue;
                        }
                    }
                } else if i + 1 < bytes.len() && bytes[i + 1] != b' ' && bytes[i + 1] != b'_' {
                    if let Some(inner_end) = find_closing_single_emphasis(line, i + 1, b'_') {
                        let after = inner_end + 1;
                        let inner = &line[i + 1..inner_end];
                        if !inner.is_empty()
                            && !inner.ends_with(' ')
                            && (after >= bytes.len() || !bytes[after].is_ascii_alphanumeric())
                        {
                            spans.push(InlineSpan {
                                start: i,
                                end: after,
                                kind: InlineSpanKind::Italic {
                                    inner_start: i + 1,
                                    inner_end,
                                },
                            });
                            i = after;
                            continue;
                        }
                    }
                }
            }
            // Embed / Image: `![[target|...]]` or `![alt](url)`
            b'!' if i + 2 < bytes.len() && bytes[i + 1] == b'[' && bytes[i + 2] == b'[' => {
                if let Some(rel) = line[i + 3..].find("]]") {
                    let inner_start = i + 3;
                    let inner_end = inner_start + rel;
                    let inner = &line[inner_start..inner_end];
                    if !inner.is_empty() {
                        let (target, alt_s, alt_e, width, _page) =
                            parse_wiki_embed_inner(inner, inner_start);
                        spans.push(InlineSpan {
                            start: i,
                            end: inner_end + 2,
                            kind: InlineSpanKind::Image {
                                alt_start: alt_s,
                                alt_end: alt_e,
                                target,
                                is_wiki: true,
                                width,
                            },
                        });
                        i = inner_end + 2;
                        continue;
                    }
                }
            }
            b'!' if i + 1 < bytes.len() && bytes[i + 1] == b'[' => {
                if let Some((label_start, label_end, url, end_idx)) =
                    parse_markdown_link(line, i + 1)
                {
                    let alt_raw = &line[label_start..label_end];
                    let (_, width) = parse_alt_and_width(alt_raw);
                    spans.push(InlineSpan {
                        start: i,
                        end: end_idx,
                        kind: InlineSpanKind::Image {
                            alt_start: label_start,
                            alt_end: label_end,
                            target: url,
                            is_wiki: false,
                            width,
                        },
                    });
                    i = end_idx;
                    continue;
                }
            }
            // Footnote reference [^label]
            b'[' if i + 1 < bytes.len() && bytes[i + 1] == b'^' => {
                if let Some(rel) = line[i + 2..].find(']') {
                    let inner_start = i + 2;
                    let inner_end = inner_start + rel;
                    let label = &line[inner_start..inner_end];
                    if !label.is_empty()
                        && !label.chars().any(|c| c.is_whitespace())
                    {
                        spans.push(InlineSpan {
                            start: i,
                            end: inner_end + 1,
                            kind: InlineSpanKind::FootnoteRef {
                                label: label.to_string(),
                                inner_start,
                                inner_end,
                            },
                        });
                        i = inner_end + 1;
                        continue;
                    }
                }
            }
            // WikiLink [[target]] or [[target|display]]
            b'[' if i + 1 < bytes.len() && bytes[i + 1] == b'[' => {
                if let Some(rel) = line[i + 2..].find("]]") {
                    let inner_start = i + 2;
                    let inner_end = inner_start + rel;
                    let inner = &line[inner_start..inner_end];
                    if !inner.is_empty() {
                        let (target, display_start, display_end) =
                            if let Some(pipe) = inner.find('|') {
                                (
                                    inner[..pipe].trim().to_string(),
                                    inner_start + pipe + 1,
                                    inner_end,
                                )
                            } else {
                                (inner.trim().to_string(), inner_start, inner_end)
                            };
                        spans.push(InlineSpan {
                            start: i,
                            end: inner_end + 2,
                            kind: InlineSpanKind::WikiLink {
                                target,
                                display_start,
                                display_end,
                            },
                        });
                        i = inner_end + 2;
                        continue;
                    }
                }
            }
            // Markdown link [label](url)
            b'[' => {
                if let Some((label_start, label_end, url, end_idx)) = parse_markdown_link(line, i) {
                    spans.push(InlineSpan {
                        start: i,
                        end: end_idx,
                        kind: InlineSpanKind::Link {
                            label_start,
                            label_end,
                            url,
                        },
                    });
                    i = end_idx;
                    continue;
                }
            }
            _ => {}
        }

        let ch = line[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }

    spans
}

fn find_closing_delim(line: &str, start: usize, delim: &[u8]) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = start;
    let dlen = delim.len();
    while i + dlen <= bytes.len() {
        if bytes[i] == b'\\' {
            i = advance_escaped(line, i);
            continue;
        }
        if bytes[i] == b'`' {
            if let Some(close) = line[i + 1..].find('`') {
                i = i + 1 + close + 1;
                continue;
            }
        }
        if &bytes[i..i + dlen] == delim {
            return Some(i);
        }
        let ch = line[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    None
}

fn find_closing_single_emphasis(line: &str, start: usize, marker: u8) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = advance_escaped(line, i);
            continue;
        }
        if bytes[i] == b'`' {
            if let Some(close) = line[i + 1..].find('`') {
                i = i + 1 + close + 1;
                continue;
            }
        }
        if bytes[i] == marker {
            // Skip doubled markers (e.g. `**` inside `*...*`)
            if i + 1 < bytes.len() && bytes[i + 1] == marker {
                i += 2;
                continue;
            }
            return Some(i);
        }
        let ch = line[i..].chars().next().unwrap();
        i += ch.len_utf8();
    }
    None
}

fn try_parse_table(rope: &Rope, start_line: usize) -> Option<Block> {
    let total_lines = rope.len_lines();
    if start_line + 1 >= total_lines {
        return None;
    }

    let header_line = line_content_no_nl(rope, start_line);
    let sep_line = line_content_no_nl(rope, start_line + 1);

    if !header_line.contains('|') || !sep_line.contains('|') {
        return None;
    }

    let alignments = parse_table_separator(&sep_line)?;
    let mut headers = split_table_cells(&header_line);
    if headers.is_empty() || alignments.is_empty() {
        return None;
    }

    let num_cols = headers.len().max(alignments.len());
    headers.resize(num_cols, String::new());
    let mut alignments = alignments;
    alignments.resize(num_cols, TableAlign::Left);

    let (byte_start, _, _) = line_byte_bounds(rope, start_line);
    let (_, mut end_byte, mut raw_end) = line_byte_bounds(rope, start_line + 1);
    let mut cur = start_line + 2;
    let mut rows: Vec<Vec<String>> = Vec::new();

    while cur < total_lines {
        let l = line_content_no_nl(rope, cur);
        let t = l.trim();
        if t.is_empty()
            || !l.contains('|')
            || t.starts_with("$$")
            || t.starts_with("```")
            || parse_heading_prefix(&l).is_some()
            || parse_quote_prefix(&l).is_some()
        {
            break;
        }
        let mut cells = split_table_cells(&l);
        cells.resize(num_cols, String::new());
        cells.truncate(num_cols);
        rows.push(cells);
        let (_, cb_end, cr_end) = line_byte_bounds(rope, cur);
        end_byte = cb_end;
        raw_end = cr_end;
        cur += 1;
    }

    let full = rope.byte_slice(byte_start..end_byte).to_string();
    Some(Block {
        start_line,
        end_line: cur,
        byte_start,
        byte_end: end_byte,
        raw_end,
        hash: hash_str(&full),
        kind: BlockKind::Table {
            headers,
            alignments,
            rows,
        },
        inlines: Vec::new(),
    })
}

fn split_table_cells(line: &str) -> Vec<String> {
    let trimmed = line.trim();
    let stripped = trimmed.strip_prefix('|').unwrap_or(trimmed);
    let stripped = if stripped.ends_with('|') && !stripped.ends_with("\\|") {
        &stripped[..stripped.len() - 1]
    } else {
        stripped
    };

    let mut cells = Vec::new();
    let mut cur = String::new();
    let bytes = stripped.as_bytes();
    let mut i = 0;
    let mut in_code = false;
    let mut in_math = false;
    let mut wiki_depth = 0usize;

    while i < bytes.len() {
        let b = bytes[i];
        if b == b'\\' && i + 1 < bytes.len() {
            if bytes[i + 1] == b'|' && !in_code && !in_math {
                cur.push('|');
                i += 2;
                continue;
            }
            let ch = stripped[i + 1..].chars().next().unwrap();
            cur.push('\\');
            cur.push(ch);
            i += 1 + ch.len_utf8();
            continue;
        }
        if b == b'`' && !in_math {
            in_code = !in_code;
            cur.push('`');
            i += 1;
            continue;
        }
        if b == b'$' && !in_code {
            in_math = !in_math;
            cur.push('$');
            i += 1;
            continue;
        }
        if !in_code && !in_math && b == b'[' && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            wiki_depth += 1;
            cur.push_str("[[");
            i += 2;
            continue;
        }
        if !in_code
            && !in_math
            && wiki_depth > 0
            && b == b']'
            && i + 1 < bytes.len()
            && bytes[i + 1] == b']'
        {
            wiki_depth -= 1;
            cur.push_str("]]");
            i += 2;
            continue;
        }
        if b == b'|' && !in_code && !in_math && wiki_depth == 0 {
            cells.push(cur.trim().to_string());
            cur.clear();
            i += 1;
            continue;
        }
        let ch = stripped[i..].chars().next().unwrap();
        cur.push(ch);
        i += ch.len_utf8();
    }
    cells.push(cur.trim().to_string());
    cells
}

fn parse_table_separator(line: &str) -> Option<Vec<TableAlign>> {
    let cells = split_table_cells(line);
    if cells.is_empty() {
        return None;
    }
    let mut aligns = Vec::with_capacity(cells.len());
    for cell in cells {
        let t = cell.trim();
        if t.is_empty() {
            return None;
        }
        let left_colon = t.starts_with(':');
        let right_colon = t.ends_with(':');
        let core = t.trim_start_matches(':').trim_end_matches(':');
        if core.is_empty() || !core.bytes().all(|b| b == b'-') {
            return None;
        }
        let align = match (left_colon, right_colon) {
            (true, true) => TableAlign::Center,
            (false, true) => TableAlign::Right,
            _ => TableAlign::Left,
        };
        aligns.push(align);
    }
    Some(aligns)
}

fn find_inline_math_close(line: &str, start: usize) -> Option<usize> {
    let bytes = line.as_bytes();
    let mut i = start;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            i = advance_escaped(line, i);
            continue;
        }
        if bytes[i] == b'$' {
            return Some(i);
        }
        i += 1;
    }
    None
}

/// Parse a Markdown inline link `[label](destination "optional title")` starting at `i` (`line[i] == '['`).
/// Supports `<destination with spaces>` and balanced parentheses inside destinations.
fn parse_markdown_link(line: &str, start: usize) -> Option<(usize, usize, String, usize)> {
    let bytes = line.as_bytes();
    if start >= bytes.len() || bytes[start] != b'[' {
        return None;
    }
    // Find matching `]` without crossing unescaped nested `[` or `]`
    let label_start = start + 1;
    let mut j = label_start;
    while j < bytes.len() {
        match bytes[j] {
            b'\\' if j + 1 < bytes.len() => {
                j = advance_escaped(line, j);
                continue;
            }
            b'[' => return None,
            b']' => break,
            _ => {
                let ch = line[j..].chars().next().unwrap();
                j += ch.len_utf8();
            }
        }
    }
    if j + 1 >= bytes.len() || bytes[j] != b']' || bytes[j + 1] != b'(' {
        return None;
    }
    let label_end = j;
    let url_start = j + 2;

    // Parse destination inside `(...)`: handle `<...>` and balanced parentheses
    let mut k = url_start;
    while k < bytes.len() && bytes[k].is_ascii_whitespace() {
        k += 1;
    }
    if k < bytes.len() && bytes[k] == b'<' {
        let angle_start = k + 1;
        let close_angle_rel = line[angle_start..].find('>')?;
        let angle_end = angle_start + close_angle_rel;
        let close_paren_rel = line[angle_end + 1..].find(')')?;
        let end_idx = angle_end + 1 + close_paren_rel + 1;
        let url = line[angle_start..angle_end].trim().to_string();
        return Some((label_start, label_end, url, end_idx));
    }

    let mut depth = 0usize;
    let mut in_quote: Option<u8> = None;
    let mut p = url_start;
    let mut close_paren = None;
    while p < bytes.len() {
        let b = bytes[p];
        if b == b'\\' && p + 1 < bytes.len() {
            p = advance_escaped(line, p);
            continue;
        }
        if let Some(q) = in_quote {
            if b == q {
                in_quote = None;
            }
            p += 1;
            continue;
        }
        match b {
            b'"' | b'\'' => {
                in_quote = Some(b);
                p += 1;
            }
            b'(' => {
                depth += 1;
                p += 1;
            }
            b')' => {
                if depth == 0 {
                    close_paren = Some(p);
                    break;
                }
                depth -= 1;
                p += 1;
            }
            _ => {
                let ch = line[p..].chars().next().unwrap();
                p += ch.len_utf8();
            }
        }
    }
    let url_end = close_paren?;
    let raw_inner = line[url_start..url_end].trim();
    // Strip optional trailing title `"title"` or `'title'` separated by whitespace
    let url = strip_markdown_link_title(raw_inner).to_string();
    Some((label_start, label_end, url, url_end + 1))
}

fn strip_markdown_link_title(s: &str) -> &str {
    let bytes = s.as_bytes();
    for (idx, &b) in bytes.iter().enumerate() {
        if b.is_ascii_whitespace() {
            let rest = s[idx..].trim_start();
            if (rest.starts_with('"') && rest.ends_with('"') && rest.len() >= 2)
                || (rest.starts_with('\'') && rest.ends_with('\'') && rest.len() >= 2)
            {
                return s[..idx].trim_end();
            }
        }
    }
    s
}

/// Decode UTF-8 percent-encoded sequences (e.g. `%20`, `%E4%B8%AD%E6%96%87`).
/// Leaves invalid `%` sequences untouched.
pub fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h1), Some(h2)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2])) {
                out.push((h1 << 4) | h2);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn clean_heading_text(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.trim().chars() {
        if matches!(ch, '*' | '`' | '~' | '$') {
            continue;
        }
        out.push(ch);
    }
    out.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// GitHub/Obsidian-compatible heading slugifier (preserves Unicode alphanumerics & CJK).
pub fn slugify_heading(s: &str) -> String {
    let cleaned = clean_heading_text(s).to_lowercase();
    let mut slug = String::with_capacity(cleaned.len());
    let mut pending_dash = false;
    for ch in cleaned.chars() {
        if ch.is_alphanumeric() {
            if pending_dash && !slug.is_empty() {
                slug.push('-');
            }
            pending_dash = false;
            slug.push(ch);
        } else if ch.is_whitespace() || ch == '-' || ch == '_' {
            pending_dash = true;
        }
        // Other punctuation (`.`, `，`, `「`, `」`, `:`, etc.) is dropped
    }
    slug
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_math_blocks_and_inline_math() {
        let md = "# 标题\n\n行内公式 $E = mc^2$ 和 $\\norm{x}$。\n\n$$\n\\begin{aligned}\na &= b + c \\\\\nd &= e\n\\end{aligned}\n$$\n";
        let doc = Document::new(md);
        assert!(doc.blocks.iter().any(|b| matches!(b.kind, BlockKind::Heading { level: 1, .. })));
        assert!(doc.blocks.iter().any(|b| matches!(b.kind, BlockKind::MathBlock { closed: true, .. })));
        let para = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Paragraph))
            .unwrap();
        let math_count = para
            .inlines
            .iter()
            .filter(|s| matches!(s.kind, InlineSpanKind::Math { .. }))
            .count();
        assert_eq!(math_count, 2);
    }

    #[test]
    fn incremental_edit_preserves_other_blocks() {
        let mut md = String::new();
        for i in 0..100 {
            md.push_str(&format!("Paragraph number {i} with $x_{i}^2$.\n\n"));
        }
        let mut doc = Document::new(&md);
        let initial_total = doc.blocks.len();
        let mid_pos = doc.rope.line_to_byte(100);
        doc.set_cursor(mid_pos, false);
        doc.insert_text("hello ");
        assert_eq!(doc.blocks.len(), initial_total);
        assert!(doc.last_reparsed_blocks < 10);
    }

    #[test]
    fn resolves_heading_anchors_and_markdown_links() {
        let md = concat!(
            "# 总览\n\n",
            "参见 [第 3.2 节](#32-找到主导零点无需假设存在最右的零点) 和 [其它笔记](./notes/demo_(2026).md \"说明\")。\n\n",
            "也有带空格的 [PDF](<../papers/my paper.pdf#page=5>) 与 [未闭合] 和 [正确链接](#overview-1)。\n\n",
            "## Overview\n\n",
            "## 3.2 找到主导零点，无需假设存在「最右的零点」\n\n",
            "## Overview\n",
        );
        let doc = Document::new(md);

        // Verify Markdown link parsing edge cases
        let p1 = &doc.blocks[2];
        let links1: Vec<&str> = p1
            .inlines
            .iter()
            .filter_map(|s| match &s.kind {
                InlineSpanKind::Link { url, .. } => Some(url.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(
            links1,
            vec![
                "#32-找到主导零点无需假设存在最右的零点",
                "./notes/demo_(2026).md"
            ]
        );

        let p2 = &doc.blocks[4];
        let links2: Vec<&str> = p2
            .inlines
            .iter()
            .filter_map(|s| match &s.kind {
                InlineSpanKind::Link { url, .. } => Some(url.as_str()),
                _ => None,
            })
            .collect();
        assert_eq!(links2, vec!["../papers/my paper.pdf#page=5", "#overview-1"]);

        // Verify heading anchor lookup: exact, slug, percent-encoded Chinese, prefix, duplicate `-1`
        let h_target = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Heading { level: 2, .. }) && doc.slice_string(b.byte_start, b.byte_end).contains("3.2"))
            .unwrap()
            .byte_start;
        assert_eq!(
            doc.find_heading_byte("#3.2 找到主导零点，无需假设存在「最右的零点」"),
            Some(h_target)
        );
        assert_eq!(
            doc.find_heading_byte("#32-找到主导零点无需假设存在最右的零点"),
            Some(h_target)
        );
        assert_eq!(
            doc.find_heading_byte("#3.2%20%E6%89%BE%E5%88%B0%E4%B8%BB%E5%AF%BC%E9%9B%B6%E7%82%B9"),
            Some(h_target)
        );
        assert_eq!(doc.find_heading_byte("找到主导零点"), Some(h_target));

        let overview_positions: Vec<usize> = doc
            .blocks
            .iter()
            .filter(|b| matches!(b.kind, BlockKind::Heading { level: 2, .. }) && doc.slice_string(b.byte_start, b.byte_end).contains("Overview"))
            .map(|b| b.byte_start)
            .collect();
        assert_eq!(overview_positions.len(), 2);
        assert_eq!(doc.find_heading_byte("#overview"), Some(overview_positions[0]));
        assert_eq!(doc.find_heading_byte("#overview-1"), Some(overview_positions[1]));
        assert_eq!(doc.find_heading_byte("不存在的标题"), None);
    }

    #[test]
    fn parses_callouts_embeds_and_block_ids() {
        let md = concat!(
            "> [!theorem]+ 巴拿赫不动点定理\n",
            "> 设 $(X, d)$ 是完备度量空间，$T: X \\to X$ 为压缩映射。 ^banach-thm\n",
            "> $$\n",
            "> d(Tx, Ty) \\le k \\cdot d(x, y), \\quad k \\in [0, 1)\n",
            "> $$\n\n",
            "![[textbook_fig1.png|480]]\n\n",
            "![论文第3页](<../papers/banach paper.pdf#page=3>)\n\n",
            "正文引用内联图 ![示意](fig.png) 与 [[#overview|总览]]。\n",
        );
        let doc = Document::new(md);
        let callout = doc
            .blocks
            .iter()
            .find(|b| matches!(b.kind, BlockKind::Callout { .. }))
            .expect("callout parsed");
        match &callout.kind {
            BlockKind::Callout {
                callout_type,
                title,
                fold,
            } => {
                assert_eq!(callout_type, "theorem");
                assert_eq!(title, "巴拿赫不动点定理");
                assert_eq!(*fold, CalloutFold::Open);
            }
            _ => unreachable!(),
        }
        let body = parse_callout_body(&doc, callout);
        assert!(body.iter().any(|x| matches!(x, CalloutBodyItem::MathBlock(_))));

        assert_eq!(
            doc.find_heading_byte("#^banach-thm"),
            Some(doc.rope.line_to_byte(1))
        );

        let embeds: Vec<_> = doc
            .blocks
            .iter()
            .filter_map(|b| match &b.kind {
                BlockKind::Embed {
                    target,
                    width,
                    page,
                    is_wiki,
                    ..
                } => Some((target.as_str(), *width, *page, *is_wiki)),
                _ => None,
            })
            .collect();
        assert_eq!(
            embeds,
            vec![
                ("textbook_fig1.png", Some(480.0), None, true),
                ("../papers/banach paper.pdf#page=3", None, Some(3), false),
            ]
        );

        let last_p = doc
            .blocks
            .iter()
            .rev()
            .find(|b| matches!(b.kind, BlockKind::Paragraph))
            .unwrap();
        assert!(last_p
            .inlines
            .iter()
            .any(|s| matches!(&s.kind, InlineSpanKind::Image { target, .. } if target == "fig.png")));
        assert!(last_p
            .inlines
            .iter()
            .any(|s| matches!(&s.kind, InlineSpanKind::WikiLink { .. })));
    }

    #[test]
    fn handles_backslash_before_multibyte_chars_in_inline_delimiters() {
        let base = "**每个截断值都小于 $1$，为什么整个小数却等于 $1$？** 截断值是集合里的元素，上确界不必属于集合。";
        let char_boundaries: Vec<usize> = base.char_indices().map(|(i, _)| i).collect();
        for pos in char_boundaries {
            let mut mutated = String::with_capacity(base.len() + 1);
            mutated.push_str(&base[..pos]);
            mutated.push('\\');
            mutated.push_str(&base[pos..]);
            let _ = Document::new(&mutated);
        }

        let cases = [
            "**\\每**",
            "***\\斜粗***",
            "*\\斜*",
            "__\\粗__",
            "_\\斜_",
            "~~\\删~~",
            "[\\中文](https://example.com/\\中)",
            "$\\中$",
            "$$\\中$$",
            "**结尾\\",
            "*结尾\\",
            "[结尾\\",
        ];
        for case in cases {
            let _ = Document::new(case);
        }
    }

    #[test]
    fn clamp_char_boundary_snaps_mid_utf8_bytes_and_line_col_survives() {
        let text = "前缀\n上确界不必属于集合。😀\n";
        let doc = Document::new(text);
        let yu_start = text.find('于').unwrap();
        let emoji_start = text.find('😀').unwrap();

        assert_eq!(clamp_char_boundary(&doc.rope, yu_start), yu_start);
        assert_eq!(clamp_char_boundary(&doc.rope, yu_start + 1), yu_start);
        assert_eq!(clamp_char_boundary(&doc.rope, yu_start + 2), yu_start);
        assert_eq!(clamp_char_boundary(&doc.rope, yu_start + 3), yu_start + 3);
        assert_eq!(clamp_char_boundary(&doc.rope, emoji_start + 1), emoji_start);
        assert_eq!(clamp_char_boundary(&doc.rope, emoji_start + 3), emoji_start);
        assert_eq!(clamp_char_boundary(&doc.rope, doc.len_bytes() + 10), doc.len_bytes());
        assert_eq!(doc.line_col(yu_start + 1), (2, 7));
        assert_eq!(clamp_char_boundary(&Rope::new(), 5), 0);
    }

    #[test]
    fn double_dollar_never_parses_as_dollar_wrapped_inline_math() {
        // Non-standalone `$$x$$` parses as a single math span covering both `$$` delimiters
        for line in ["设 $$x$$", "- $$x$$", "> $$x$$", "foo $$ x + 1 $$ bar"] {
            let doc = Document::new(line);
            assert_eq!(doc.blocks[0].inlines.len(), 1, "expected 1 span for `{line}`");
            let sp = &doc.blocks[0].inlines[0];
            assert!(matches!(sp.kind, InlineSpanKind::Math { .. }));
            assert!(line[sp.start..sp.end].starts_with("$$"));
            assert!(line[sp.start..sp.end].ends_with("$$"));
        }

        // Unclosed, empty, or 3+ `$` runs never let the second `$` open inline `$...$`
        for line in ["foo $$x$", "foo $$$$", "foo $$$x$$$", "foo $$ $$"] {
            let doc = Document::new(line);
            assert!(
                !doc.blocks[0]
                    .inlines
                    .iter()
                    .any(|sp| matches!(sp.kind, InlineSpanKind::Math { .. })),
                "unexpected math span in `{line}`: {:?}",
                doc.blocks[0].inlines
            );
        }

        // Leading `$$x$$` with trailing text does not silently swallow the trailing text
        let doc = Document::new("$$x$$ bar");
        assert!(matches!(doc.blocks[0].kind, BlockKind::Paragraph));
        assert_eq!(doc.blocks[0].inlines.len(), 1);
        assert_eq!(&doc.full_text()[doc.blocks[0].inlines[0].start..doc.blocks[0].inlines[0].end], "$$x$$");

        // Callout body with trailing text after `$$x$$` stays a paragraph
        let body = parse_callout_body_lines(&["$$x$$ extra".to_string()]);
        assert_eq!(body.len(), 1);
        assert!(matches!(body[0], CalloutBodyItem::Paragraph(_)));

        // Standalone single-line `$$x$$` (with optional trailing spaces) remains a MathBlock
        let doc = Document::new("$$x$$   ");
        assert!(matches!(
            doc.blocks[0].kind,
            BlockKind::MathBlock { ref tex, closed: true } if tex == "x"
        ));
    }

    #[test]
    fn word_boundaries_skip_punctuation_and_handle_cjk_and_latex() {
        let doc = Document::new("foo(bar_1).baz $$E[u\\mid X]$$ 你好world，世界");

        // Backward from end must step cleanly through every word and never stall on punctuation.
        let full = doc.full_text();
        let mut positions = Vec::new();
        let mut cur = doc.len_bytes();
        while cur > 0 {
            let next = doc.prev_word_boundary(cur);
            assert!(next < cur, "prev_word_boundary stalled at byte {cur}");
            positions.push(&full[next..cur]);
            cur = next;
        }
        assert_eq!(positions[0], "世界");
        assert_eq!(positions[1], "world，");
        assert_eq!(positions[2], "你好");
        assert!(positions.iter().any(|s| s.starts_with("baz")));
        assert!(positions.iter().any(|s| s.starts_with("bar_1")));
        assert!(positions.last().is_some_and(|s| s.starts_with("foo")));

        // Forward from start must step cleanly through every word and never stall on punctuation.
        let mut fwd_cur = 0;
        let mut steps = 0;
        while fwd_cur < doc.len_bytes() {
            let next = doc.next_word_boundary(fwd_cur);
            assert!(next > fwd_cur, "next_word_boundary stalled at byte {fwd_cur}");
            fwd_cur = next;
            steps += 1;
            assert!(steps < 64);
        }

        // Exact macOS-style Option+Right stops at end of each word.
        let d2 = Document::new("foo(bar) baz");
        assert_eq!(d2.next_word_boundary(0), 3); // foo|
        assert_eq!(d2.next_word_boundary(3), 7); // foo(bar|
        assert_eq!(d2.next_word_boundary(7), 12); // foo(bar) baz|

        // Exact macOS-style Option+Left stops at start of each word.
        assert_eq!(d2.prev_word_boundary(12), 9); // |baz
        assert_eq!(d2.prev_word_boundary(9), 4); // |bar)
        assert_eq!(d2.prev_word_boundary(4), 0); // |foo

        // Pure punctuation moves cleanly to boundary instead of stalling.
        let punct = Document::new("$$$");
        assert_eq!(punct.prev_word_boundary(3), 0);
        assert_eq!(punct.next_word_boundary(0), 3);

        // Double-click word_range_at isolates tokens inside punctuation.
        let (ws, we) = d2.word_range_at(5);
        assert_eq!(&d2.full_text()[ws..we], "bar");
        let (ps, pe) = d2.word_range_at(3);
        assert_eq!(&d2.full_text()[ps..pe], "(");

        // Forward word delete (`Option+Delete`).
        let mut d3 = Document::new("alpha, beta gamma");
        d3.set_cursor(0, false);
        d3.delete_word_forward();
        assert_eq!(d3.full_text(), ", beta gamma");
        d3.delete_word_forward();
        assert_eq!(d3.full_text(), " gamma");
    }
}
