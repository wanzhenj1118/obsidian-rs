use std::collections::HashMap;
use std::path::Path;

pub const DEFAULT_MACROS_TEX: &str = r#"% Obsidian-RS Vault Custom LaTeX Macros
% Changes here are auto-reloaded by the editor.
\newcommand{\R}{\mathbb{R}}
\newcommand{\N}{\mathbb{N}}
\newcommand{\Z}{\mathbb{Z}}
\newcommand{\Q}{\mathbb{Q}}
\newcommand{\C}{\mathbb{C}}
\newcommand{\E}{\mathbb{E}}
\newcommand{\Prob}{\mathbb{P}}
\newcommand{\eps}{\varepsilon}
\newcommand{\dd}{\,\mathrm{d}}
\newcommand{\norm}[1]{\left\lVert #1 \right\rVert}
\newcommand{\abs}[1]{\left\lvert #1 \right\rvert}
\newcommand{\inner}[2]{\left\langle #1, #2 \right\rangle}
\newcommand{\pd}[2]{\frac{\partial #1}{\partial #2}}
\newcommand{\set}[1]{\left\{ #1 \right\}}
\DeclareMathOperator{\Tr}{Tr}
\DeclareMathOperator{\rank}{rank}
\DeclareMathOperator{\diag}{diag}
\DeclareMathOperator*{\argmax}{arg\,max}
\DeclareMathOperator*{\argmin}{arg\,min}
"#;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MacroDef {
    pub name: String, // without leading backslash, e.g. "norm"
    pub num_args: usize,
    pub default_arg: Option<String>,
    pub body: String,
}

#[derive(Debug, Clone, Default)]
pub struct MacroRegistry {
    defs: HashMap<String, MacroDef>,
    order: Vec<String>,
    version: u64,
}

impl MacroRegistry {
    pub fn new() -> Self {
        Self::default()
    }

    #[allow(dead_code)]
    pub fn version(&self) -> u64 {
        self.version
    }

    pub fn len(&self) -> usize {
        self.defs.len()
    }

    pub fn is_empty(&self) -> bool {
        self.defs.is_empty()
    }

    pub fn iter(&self) -> impl Iterator<Item = &MacroDef> {
        self.order.iter().filter_map(|k| self.defs.get(k))
    }

    pub fn set(&mut self, def: MacroDef) {
        if !self.defs.contains_key(&def.name) {
            self.order.push(def.name.clone());
        }
        self.defs.insert(def.name.clone(), def);
        self.version = self.version.wrapping_add(1);
    }

    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.defs.clear();
        self.order.clear();
        self.version = self.version.wrapping_add(1);
    }

    pub fn load_tex_str(&mut self, src: &str) {
        let cleaned = strip_comments(src);
        let bytes = cleaned.as_bytes();
        let mut i = 0;
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                if let Some((def, next_i, provide_only)) = parse_macro_definition(&cleaned, i) {
                    if !provide_only || !self.defs.contains_key(&def.name) {
                        self.set(def);
                    }
                    i = next_i;
                    continue;
                }
            }
            i = next_char_boundary(&cleaned, i);
        }
    }

    /// Merge vault definitions with document-local definitions (document overrides vault).
    pub fn merged_with(&self, doc_macros: &MacroRegistry) -> MacroRegistry {
        if doc_macros.is_empty() {
            return self.clone();
        }
        let mut merged = self.clone();
        for def in doc_macros.iter() {
            merged.set(def.clone());
        }
        merged
    }

    /// Extract inline macro definitions from markdown content (typically inside $$...$$ or $...$).
    pub fn extract_from_markdown(md: &str) -> MacroRegistry {
        let mut reg = MacroRegistry::new();
        // Only scan lines that contain definition commands for speed.
        for line in md.lines() {
            if line.contains("\\newcommand")
                || line.contains("\\renewcommand")
                || line.contains("\\providecommand")
                || line.contains("\\def\\")
                || line.contains("\\def ")
                || line.contains("\\DeclareMathOperator")
            {
                reg.load_tex_str(line);
            }
        }
        reg
    }

    /// Load vault macros from `<vault>/.obsidian-rs/macros.tex`.
    /// Returns the raw text and parsed registry.
    pub fn load_from_vault(vault_root: &Path) -> (String, MacroRegistry) {
        let path = vault_macros_path(vault_root);
        let raw = std::fs::read_to_string(&path).unwrap_or_else(|_| DEFAULT_MACROS_TEX.to_string());
        let mut reg = MacroRegistry::new();
        reg.load_tex_str(&raw);
        (raw, reg)
    }

    pub fn save_to_vault(vault_root: &Path, raw_tex: &str) -> std::io::Result<()> {
        let path = vault_macros_path(vault_root);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)?;
        }
        std::fs::write(path, raw_tex)
    }

    /// Expand custom macros in a LaTeX math expression and strip inline definition directives
    /// so the underlying renderer receives clean standard LaTeX.
    #[allow(dead_code)]
    pub fn expand(&self, input: &str) -> String {
        let stripped = strip_inline_definitions(&strip_comments(input));
        if self.defs.is_empty() {
            return stripped;
        }
        expand_with_limit(&stripped, &self.defs, None, 0, 12, 64 * 1024)
    }

    /// Expand a formula using both vault macros and any inline definitions inside the formula itself.
    pub fn expand_formula(&self, input: &str) -> String {
        self.expand_formula_inner(input, None)
    }

    /// Expand a formula with user macros taking precedence over `fallback` built-in macros.
    pub fn expand_formula_with_fallback(&self, input: &str, fallback: &MacroRegistry) -> String {
        self.expand_formula_inner(input, Some(fallback))
    }

    fn expand_formula_inner(&self, input: &str, fallback: Option<&MacroRegistry>) -> String {
        let fb_defs = fallback.map(|f| &f.defs);
        if input.contains("\\newcommand")
            || input.contains("\\renewcommand")
            || input.contains("\\providecommand")
            || input.contains("\\def\\")
            || input.contains("\\def ")
            || input.contains("\\DeclareMathOperator")
        {
            let mut local = self.clone();
            local.load_tex_str(input);
            let stripped = strip_inline_definitions(&strip_comments(input));
            if local.defs.is_empty() && fb_defs.is_none_or(HashMap::is_empty) {
                return stripped;
            }
            expand_with_limit(&stripped, &local.defs, fb_defs, 0, 12, 64 * 1024)
        } else {
            let stripped = strip_inline_definitions(&strip_comments(input));
            if self.defs.is_empty() && fb_defs.is_none_or(HashMap::is_empty) {
                return stripped;
            }
            expand_with_limit(&stripped, &self.defs, fb_defs, 0, 12, 64 * 1024)
        }
    }

    /// Compute a quick hash of registry contents for cache invalidation.
    pub fn fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let mut h = std::collections::hash_map::DefaultHasher::new();
        for name in &self.order {
            if let Some(def) = self.defs.get(name) {
                def.name.hash(&mut h);
                def.num_args.hash(&mut h);
                def.default_arg.hash(&mut h);
                def.body.hash(&mut h);
            }
        }
        h.finish()
    }
}

pub fn vault_macros_path(vault_root: &Path) -> std::path::PathBuf {
    vault_root.join(".obsidian-rs").join("macros.tex")
}

fn next_char_boundary(s: &str, i: usize) -> usize {
    if i >= s.len() {
        return s.len();
    }
    let ch = s[i..].chars().next().unwrap();
    i + ch.len_utf8()
}

fn skip_ws(s: &str, mut i: usize) -> usize {
    let bytes = s.as_bytes();
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn strip_comments(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    for line in src.split('\n') {
        let bytes = line.as_bytes();
        let mut i = 0;
        let mut cut = line.len();
        while i < bytes.len() {
            if bytes[i] == b'\\' {
                i += 2;
                continue;
            }
            if bytes[i] == b'%' {
                cut = i;
                break;
            }
            i += 1;
        }
        out.push_str(&line[..cut]);
        out.push('\n');
    }
    if !src.ends_with('\n') && out.ends_with('\n') {
        out.pop();
    }
    out
}

fn strip_inline_definitions(src: &str) -> String {
    let mut out = String::with_capacity(src.len());
    let bytes = src.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' {
            if let Some((_def, next_i, _)) = parse_macro_definition(src, i) {
                i = skip_ws(src, next_i);
                continue;
            }
        }
        let next = next_char_boundary(src, i);
        out.push_str(&src[i..next]);
        i = next;
    }
    out.trim().to_string()
}

fn read_command_name(s: &str, start_after_slash: usize) -> Option<(&str, usize)> {
    let bytes = s.as_bytes();
    if start_after_slash >= bytes.len() {
        return None;
    }
    let first = s[start_after_slash..].chars().next()?;
    if first.is_ascii_alphabetic() {
        let mut i = start_after_slash;
        while i < bytes.len() && bytes[i].is_ascii_alphabetic() {
            i += 1;
        }
        Some((&s[start_after_slash..i], i))
    } else {
        let end = start_after_slash + first.len_utf8();
        Some((&s[start_after_slash..end], end))
    }
}

/// Reads a balanced `{...}` group starting at `i`, returning inner content and index after `}`.
fn read_braced_group(s: &str, i: usize) -> Option<(&str, usize)> {
    let bytes = s.as_bytes();
    if i >= bytes.len() || bytes[i] != b'{' {
        return None;
    }
    let mut depth = 0usize;
    let mut j = i;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j = next_char_boundary(s, j + 1);
            continue;
        }
        if bytes[j] == b'{' {
            depth += 1;
        } else if bytes[j] == b'}' {
            depth -= 1;
            if depth == 0 {
                return Some((&s[i + 1..j], j + 1));
            }
        }
        j += 1;
    }
    None
}

fn read_bracket_group(s: &str, i: usize) -> Option<(&str, usize)> {
    let bytes = s.as_bytes();
    if i >= bytes.len() || bytes[i] != b'[' {
        return None;
    }
    let mut depth = 0usize;
    let mut brace_depth = 0usize;
    let mut j = i;
    while j < bytes.len() {
        if bytes[j] == b'\\' {
            j = next_char_boundary(s, j + 1);
            continue;
        }
        match bytes[j] {
            b'{' => brace_depth += 1,
            b'}' => brace_depth = brace_depth.saturating_sub(1),
            b'[' if brace_depth == 0 => depth += 1,
            b']' if brace_depth == 0 => {
                depth -= 1;
                if depth == 0 {
                    return Some((&s[i + 1..j], j + 1));
                }
            }
            _ => {}
        }
        j += 1;
    }
    None
}

fn read_macro_name_arg(s: &str, mut i: usize) -> Option<(String, usize)> {
    i = skip_ws(s, i);
    let bytes = s.as_bytes();
    if i >= bytes.len() {
        return None;
    }
    if bytes[i] == b'{' {
        let (inner, after) = read_braced_group(s, i)?;
        let inner = inner.trim();
        let name = inner.strip_prefix('\\')?.trim();
        if name.is_empty() {
            return None;
        }
        Some((name.to_string(), after))
    } else if bytes[i] == b'\\' {
        let (name, after) = read_command_name(s, i + 1)?;
        Some((name.to_string(), after))
    } else {
        None
    }
}

/// Parses a single macro definition starting at `\` at index `i`.
/// Returns `(MacroDef, next_index, provide_only)`.
fn parse_macro_definition(s: &str, i: usize) -> Option<(MacroDef, usize, bool)> {
    let (cmd, mut pos) = read_command_name(s, i + 1)?;
    let bytes = s.as_bytes();

    match cmd {
        "newcommand" | "renewcommand" | "providecommand" => {
            let provide_only = cmd == "providecommand";
            pos = skip_ws(s, pos);
            if pos < bytes.len() && bytes[pos] == b'*' {
                pos += 1;
            }
            let (name, next_pos) = read_macro_name_arg(s, pos)?;
            pos = skip_ws(s, next_pos);

            let mut num_args = 0usize;
            let mut default_arg = None;

            if let Some((n_str, after_n)) = read_bracket_group(s, pos) {
                if let Ok(n) = n_str.trim().parse::<usize>() {
                    num_args = n.min(9);
                    pos = skip_ws(s, after_n);
                    if let Some((def_str, after_def)) = read_bracket_group(s, pos) {
                        default_arg = Some(def_str.to_string());
                        pos = skip_ws(s, after_def);
                    }
                }
            }

            let (body, after_body) = read_braced_group(s, pos)?;
            Some((
                MacroDef {
                    name,
                    num_args,
                    default_arg,
                    body: body.to_string(),
                },
                after_body,
                provide_only,
            ))
        }
        "def" => {
            pos = skip_ws(s, pos);
            if pos >= bytes.len() || bytes[pos] != b'\\' {
                return None;
            }
            let (name, mut next_pos) = read_command_name(s, pos + 1)?;
            next_pos = skip_ws(s, next_pos);
            let mut num_args = 0usize;
            // Parse parameter text like #1#2
            while next_pos + 1 < bytes.len() && bytes[next_pos] == b'#' {
                if let Some(d) = bytes[next_pos + 1].checked_sub(b'0') {
                    if (1..=9).contains(&d) {
                        num_args = num_args.max(d as usize);
                        next_pos += 2;
                        continue;
                    }
                }
                break;
            }
            next_pos = skip_ws(s, next_pos);
            let (body, after_body) = read_braced_group(s, next_pos)?;
            Some((
                MacroDef {
                    name: name.to_string(),
                    num_args,
                    default_arg: None,
                    body: body.to_string(),
                },
                after_body,
                false,
            ))
        }
        "DeclareMathOperator" => {
            pos = skip_ws(s, pos);
            let starred = if pos < bytes.len() && bytes[pos] == b'*' {
                pos += 1;
                true
            } else {
                false
            };
            let (name, next_pos) = read_macro_name_arg(s, pos)?;
            pos = skip_ws(s, next_pos);
            let (op_text, after_body) = read_braced_group(s, pos)?;
            let body = if starred {
                format!(r"\operatorname*{{{}}}", op_text)
            } else {
                format!(r"\operatorname{{{}}}", op_text)
            };
            Some((
                MacroDef {
                    name,
                    num_args: 0,
                    default_arg: None,
                    body,
                },
                after_body,
                false,
            ))
        }
        _ => None,
    }
}

/// Reads a single TeX macro argument: either `{...}` or a single control sequence or a single char.
fn read_macro_arg(s: &str, mut i: usize) -> Option<(String, usize)> {
    i = skip_ws(s, i);
    let bytes = s.as_bytes();
    if i >= bytes.len() {
        return None;
    }
    if bytes[i] == b'{' {
        let (inner, after) = read_braced_group(s, i)?;
        Some((inner.to_string(), after))
    } else if bytes[i] == b'\\' {
        let (_, after) = read_command_name(s, i + 1)?;
        Some((s[i..after].to_string(), after))
    } else {
        let after = next_char_boundary(s, i);
        Some((s[i..after].to_string(), after))
    }
}

fn substitute_args(body: &str, args: &[String]) -> String {
    let mut out = String::with_capacity(body.len() + 16);
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 1 < bytes.len() && bytes[i + 1] == b'#' {
            out.push_str("\\#");
            i += 2;
            continue;
        }
        if bytes[i] == b'#' && i + 1 < bytes.len() {
            let d = bytes[i + 1];
            if d.is_ascii_digit() && d != b'0' {
                let idx = (d - b'1') as usize;
                if let Some(val) = args.get(idx) {
                    out.push_str(val);
                    i += 2;
                    continue;
                }
            }
            if d == b'#' {
                out.push('#');
                i += 2;
                continue;
            }
        }
        let next = next_char_boundary(body, i);
        out.push_str(&body[i..next]);
        i = next;
    }
    out
}

fn expand_with_limit(
    input: &str,
    defs: &HashMap<String, MacroDef>,
    fallback: Option<&HashMap<String, MacroDef>>,
    depth: usize,
    max_depth: usize,
    max_len: usize,
) -> String {
    if depth >= max_depth {
        return input.to_string();
    }
    let mut out = String::with_capacity(input.len() + 16);
    let bytes = input.as_bytes();
    let mut i = 0;

    while i < bytes.len() {
        if out.len() > max_len {
            out.push_str(&input[i..]);
            break;
        }
        if bytes[i] == b'\\' {
            if let Some((cmd, after_cmd)) = read_command_name(input, i + 1) {
                if let Some(def) = defs.get(cmd).or_else(|| fallback.and_then(|fb| fb.get(cmd))) {
                    let mut pos = after_cmd;
                    let mut args = Vec::with_capacity(def.num_args);
                    let mut ok = true;

                    let mut arg_idx = 0usize;
                    if let Some(default_val) = &def.default_arg {
                        let peek = skip_ws(input, pos);
                        if let Some((opt, after_opt)) = read_bracket_group(input, peek) {
                            args.push(opt.to_string());
                            pos = after_opt;
                        } else {
                            args.push(default_val.clone());
                        }
                        arg_idx = 1;
                    }

                    while arg_idx < def.num_args {
                        if let Some((arg, after_arg)) = read_macro_arg(input, pos) {
                            args.push(arg);
                            pos = after_arg;
                            arg_idx += 1;
                        } else {
                            ok = false;
                            break;
                        }
                    }

                    if ok {
                        let replaced = substitute_args(&def.body, &args);
                        let expanded = expand_with_limit(
                            &replaced,
                            defs,
                            fallback,
                            depth + 1,
                            max_depth,
                            max_len,
                        );
                        // Ensure a space separates a trailing alphabetic command from an immediately following letter.
                        if expanded.ends_with(|c: char| c.is_ascii_alphabetic())
                            && expanded.rfind('\\').is_some_and(|bs| {
                                !expanded[bs + 1..].contains(|c: char| !c.is_ascii_alphabetic())
                            })
                            && pos < bytes.len()
                            && bytes[pos].is_ascii_alphabetic()
                        {
                            out.push_str(&expanded);
                            out.push(' ');
                        } else {
                            out.push_str(&expanded);
                        }
                        i = pos;
                        continue;
                    }
                }
                // Preserve unknown command verbatim
                out.push_str(&input[i..after_cmd]);
                i = after_cmd;
                continue;
            }
        }
        let next = next_char_boundary(input, i);
        out.push_str(&input[i..next]);
        i = next;
    }

    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn expands_simple_and_parameterized_macros() {
        let mut reg = MacroRegistry::new();
        reg.load_tex_str(DEFAULT_MACROS_TEX);
        assert_eq!(reg.expand(r"\R^n"), r"\mathbb{R}^n");
        assert_eq!(reg.expand(r"\norm{x+y}"), r"\left\lVert x+y \right\rVert");
        assert_eq!(reg.expand(r"\inner{u}{v}"), r"\left\langle u, v \right\rangle");
        assert_eq!(reg.expand(r"\argmax_{x}"), r"\operatorname*{arg\,max}_{x}");
        assert_eq!(reg.expand(r"\pd{f}{x}"), r"\frac{\partial f}{\partial x}");
    }

    #[test]
    fn expands_def_and_optional_arg_and_nested() {
        let mut reg = MacroRegistry::new();
        reg.load_tex_str(
            r#"
            \def\vecx{\mathbf{x}}
            \newcommand{\pow}[2][2]{#2^{#1}}
            \newcommand{\myvec}[1]{\vecx_{#1}}
            "#,
        );
        assert_eq!(reg.expand(r"\pow{a}"), r"a^{2}");
        assert_eq!(reg.expand(r"\pow[3]{a}"), r"a^{3}");
        assert_eq!(reg.expand(r"\myvec{i}"), r"\mathbf{x}_{i}");
    }

    #[test]
    fn prevents_infinite_recursion() {
        let mut reg = MacroRegistry::new();
        reg.load_tex_str(r"\def\loop{\loop}");
        let res = reg.expand(r"\loop");
        assert!(res.contains(r"\loop"));
    }

    #[test]
    fn expands_inline_document_macro() {
        let reg = MacroRegistry::new();
        let out = reg.expand_formula(r"\newcommand{\foo}{\alpha + \beta} \foo = 1");
        assert_eq!(out, r"\alpha + \beta = 1");
    }

    #[test]
    fn handles_command_followed_by_letter() {
        let mut reg = MacroRegistry::new();
        reg.load_tex_str(r"\newcommand{\eps}{\varepsilon}");
        assert_eq!(reg.expand(r"\eps x"), r"\varepsilon x");
        assert_eq!(reg.expand(r"\epsx"), r"\epsx");
    }
}
