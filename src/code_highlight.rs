use egui::Color32;

use crate::theme::CodeTheme;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    Plain,
    Keyword,
    TypeName,
    String,
    Number,
    Comment,
    Function,
    MacroOrAttr,
    Operator,
    Builtin,
    Punctuation,
}

impl TokenKind {
    pub fn color(self, theme: &CodeTheme) -> Color32 {
        match self {
            TokenKind::Plain => theme.plain,
            TokenKind::Keyword => theme.keyword,
            TokenKind::TypeName => theme.type_name,
            TokenKind::String => theme.string,
            TokenKind::Number => theme.number,
            TokenKind::Comment => theme.comment,
            TokenKind::Function => theme.function,
            TokenKind::MacroOrAttr => theme.macro_or_attr,
            TokenKind::Operator => theme.operator,
            TokenKind::Builtin => theme.builtin,
            TokenKind::Punctuation => theme.punctuation,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LangId {
    Python,
    R,
    Julia,
    Rust,
    Cpp,
    Latex,
    Shell,
    Json,
    Toml,
    Sql,
    Js,
    Yaml,
    Plain,
}

impl LangId {
    pub fn from_info(lang: &str) -> Self {
        let key = lang
            .split(|c: char| c.is_whitespace() || c == '{' || c == ',')
            .next()
            .unwrap_or("")
            .trim()
            .to_ascii_lowercase();
        match key.as_str() {
            "python" | "py" | "py3" | "python3" => Self::Python,
            "r" | "rlang" | "rmd" => Self::R,
            "julia" | "jl" => Self::Julia,
            "rust" | "rs" => Self::Rust,
            "c" | "cpp" | "c++" | "cc" | "cxx" | "h" | "hpp" => Self::Cpp,
            "tex" | "latex" | "tikz" | "bib" => Self::Latex,
            "sh" | "bash" | "zsh" | "shell" | "console" => Self::Shell,
            "json" | "jsonc" => Self::Json,
            "toml" => Self::Toml,
            "sql" | "sqlite" | "postgres" | "mysql" => Self::Sql,
            "js" | "javascript" | "ts" | "typescript" | "jsx" | "tsx" => Self::Js,
            "yaml" | "yml" => Self::Yaml,
            _ => Self::Plain,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HighlightSpan {
    pub start: usize,
    pub end: usize,
    pub kind: TokenKind,
}

/// Tokenize multi-line code into per-line non-overlapping UTF-8 byte spans.
/// Tracks block comments and multi-line strings accurately across lines.
pub fn highlight_code_lines(code: &str, lang_info: &str) -> Vec<Vec<HighlightSpan>> {
    let lang = LangId::from_info(lang_info);
    let lines: Vec<&str> = code.split('\n').collect();
    if lang == LangId::Plain {
        return lines.into_iter().map(|_| Vec::new()).collect();
    }

    let mut state = LexState::Normal;
    let mut out = Vec::with_capacity(lines.len());
    for line in lines {
        out.push(lex_line(line, lang, &mut state));
    }
    out
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum LexState {
    Normal,
    BlockComment { depth: usize, julia: bool },
    TripleString { quote: u8 },
    RustRawString { hashes: usize },
}

fn push_span(spans: &mut Vec<HighlightSpan>, start: usize, end: usize, kind: TokenKind) {
    if start >= end {
        return;
    }
    if let Some(last) = spans.last_mut() {
        if last.end == start && last.kind == kind {
            last.end = end;
            return;
        }
    }
    spans.push(HighlightSpan { start, end, kind });
}

fn lex_line(line: &str, lang: LangId, state: &mut LexState) -> Vec<HighlightSpan> {
    let mut spans = Vec::new();
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut i = 0;

    while i < n {
        // Continue multi-line states first
        match *state {
            LexState::BlockComment { depth, julia } => {
                let start = i;
                let mut d = depth;
                while i < n {
                    if julia {
                        if i + 1 < n && bytes[i] == b'#' && bytes[i + 1] == b'=' {
                            d += 1;
                            i += 2;
                            continue;
                        }
                        if i + 1 < n && bytes[i] == b'=' && bytes[i + 1] == b'#' {
                            d -= 1;
                            i += 2;
                            if d == 0 {
                                *state = LexState::Normal;
                                break;
                            }
                            continue;
                        }
                    } else {
                        if lang == LangId::Rust && i + 1 < n && bytes[i] == b'/' && bytes[i + 1] == b'*' {
                            d += 1;
                            i += 2;
                            continue;
                        }
                        if i + 1 < n && bytes[i] == b'*' && bytes[i + 1] == b'/' {
                            d -= 1;
                            i += 2;
                            if d == 0 {
                                *state = LexState::Normal;
                                break;
                            }
                            continue;
                        }
                    }
                    i += next_char_len(line, i);
                }
                push_span(&mut spans, start, i, TokenKind::Comment);
                continue;
            }
            LexState::TripleString { quote } => {
                let start = i;
                while i < n {
                    if bytes[i] == b'\\' && i + 1 < n {
                        i += 1 + next_char_len(line, i + 1);
                        continue;
                    }
                    if i + 2 < n && bytes[i] == quote && bytes[i + 1] == quote && bytes[i + 2] == quote {
                        i += 3;
                        *state = LexState::Normal;
                        break;
                    }
                    i += next_char_len(line, i);
                }
                push_span(&mut spans, start, i, TokenKind::String);
                continue;
            }
            LexState::RustRawString { hashes } => {
                let start = i;
                while i < n {
                    if bytes[i] == b'"' && matches_hashes(bytes, i + 1, hashes) {
                        i += 1 + hashes;
                        *state = LexState::Normal;
                        break;
                    }
                    i += next_char_len(line, i);
                }
                push_span(&mut spans, start, i, TokenKind::String);
                continue;
            }
            LexState::Normal => {}
        }

        let b = bytes[i];
        if b.is_ascii_whitespace() {
            i += 1;
            continue;
        }

        // Comments
        match lang {
            LangId::Julia => {
                if b == b'#' && i + 1 < n && bytes[i + 1] == b'=' {
                    *state = LexState::BlockComment { depth: 1, julia: true };
                    let start = i;
                    i += 2;
                    push_span(&mut spans, start, i, TokenKind::Comment);
                    continue;
                }
                if b == b'#' {
                    push_span(&mut spans, i, n, TokenKind::Comment);
                    break;
                }
            }
            LangId::Python | LangId::R | LangId::Shell | LangId::Toml | LangId::Yaml => {
                if b == b'#' {
                    push_span(&mut spans, i, n, TokenKind::Comment);
                    break;
                }
            }
            LangId::Latex => {
                if b == b'%' {
                    push_span(&mut spans, i, n, TokenKind::Comment);
                    break;
                }
            }
            LangId::Sql => {
                if b == b'-' && i + 1 < n && bytes[i + 1] == b'-' {
                    push_span(&mut spans, i, n, TokenKind::Comment);
                    break;
                }
                if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
                    *state = LexState::BlockComment { depth: 1, julia: false };
                    let start = i;
                    i += 2;
                    push_span(&mut spans, start, i, TokenKind::Comment);
                    continue;
                }
            }
            LangId::Rust | LangId::Cpp | LangId::Js | LangId::Json => {
                if b == b'/' && i + 1 < n && bytes[i + 1] == b'/' {
                    push_span(&mut spans, i, n, TokenKind::Comment);
                    break;
                }
                if b == b'/' && i + 1 < n && bytes[i + 1] == b'*' {
                    *state = LexState::BlockComment { depth: 1, julia: false };
                    let start = i;
                    i += 2;
                    push_span(&mut spans, start, i, TokenKind::Comment);
                    continue;
                }
            }
            LangId::Plain => {}
        }

        // LaTeX commands
        if lang == LangId::Latex && b == b'\\' {
            let start = i;
            i += 1;
            if i < n && bytes[i].is_ascii_alphabetic() {
                while i < n && (bytes[i].is_ascii_alphabetic() || bytes[i] == b'@') {
                    i += 1;
                }
                push_span(&mut spans, start, i, TokenKind::Keyword);
            } else if i < n {
                i += next_char_len(line, i);
                push_span(&mut spans, start, i, TokenKind::MacroOrAttr);
            }
            continue;
        }

        // Rust raw strings r#"..."# and byte strings b"..."
        if lang == LangId::Rust && (b == b'r' || (b == b'b' && i + 1 < n && bytes[i + 1] == b'r')) {
            let mut j = if b == b'b' { i + 2 } else { i + 1 };
            let mut hashes = 0usize;
            while j < n && bytes[j] == b'#' {
                hashes += 1;
                j += 1;
            }
            if j < n && bytes[j] == b'"' && (hashes > 0 || (i == 0 || !is_ident_cont(bytes[i - 1]))) {
                let start = i;
                i = j + 1;
                let mut closed = false;
                while i < n {
                    if bytes[i] == b'"' && matches_hashes(bytes, i + 1, hashes) {
                        i += 1 + hashes;
                        closed = true;
                        break;
                    }
                    i += next_char_len(line, i);
                }
                if !closed {
                    *state = LexState::RustRawString { hashes };
                }
                push_span(&mut spans, start, i, TokenKind::String);
                continue;
            }
        }

        // Rust lifetimes ('a, 'static) vs char literals ('x')
        if lang == LangId::Rust && b == b'\'' {
            if i + 1 < n && (bytes[i + 1].is_ascii_alphabetic() || bytes[i + 1] == b'_') {
                let mut j = i + 2;
                while j < n && is_ident_cont(bytes[j]) {
                    j += 1;
                }
                if j >= n || bytes[j] != b'\'' {
                    push_span(&mut spans, i, j, TokenKind::TypeName);
                    i = j;
                    continue;
                }
            }
        }

        // Decorators / attributes / Julia macros
        if matches!(lang, LangId::Python | LangId::Julia) && b == b'@' {
            let start = i;
            i += 1;
            while i < n && (is_ident_cont(bytes[i]) || bytes[i] == b'.' || bytes[i] == b'!') {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::MacroOrAttr);
            continue;
        }
        if lang == LangId::Rust && b == b'#' && i + 1 < n && (bytes[i + 1] == b'[' || (bytes[i + 1] == b'!' && i + 2 < n && bytes[i + 2] == b'[')) {
            let start = i;
            while i < n && bytes[i] != b']' {
                i += next_char_len(line, i);
            }
            if i < n {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::MacroOrAttr);
            continue;
        }
        if lang == LangId::Cpp && b == b'#' && line[..i].trim().is_empty() {
            let start = i;
            i += 1;
            while i < n && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            while i < n && is_ident_cont(bytes[i]) {
                i += 1;
            }
            push_span(&mut spans, start, i, TokenKind::MacroOrAttr);
            continue;
        }

        // Python string prefixes f"...", r"...", b"..."
        if lang == LangId::Python
            && matches!(b, b'f' | b'r' | b'b' | b'u' | b'F' | b'R' | b'B' | b'U')
            && i + 1 < n
            && (bytes[i + 1] == b'"' || bytes[i + 1] == b'\'' || matches!(bytes[i + 1], b'f' | b'r' | b'b' | b'F' | b'R' | b'B'))
        {
            let mut j = i + 1;
            if matches!(bytes[j], b'f' | b'r' | b'b' | b'F' | b'R' | b'B') && j + 1 < n {
                j += 1;
            }
            if bytes[j] == b'"' || bytes[j] == b'\'' {
                let q = bytes[j];
                let start = i;
                if j + 2 < n && bytes[j + 1] == q && bytes[j + 2] == q {
                    i = j + 3;
                    let mut closed = false;
                    while i < n {
                        if bytes[i] == b'\\' && i + 1 < n {
                            i += 1 + next_char_len(line, i + 1);
                            continue;
                        }
                        if i + 2 < n && bytes[i] == q && bytes[i + 1] == q && bytes[i + 2] == q {
                            i += 3;
                            closed = true;
                            break;
                        }
                        i += next_char_len(line, i);
                    }
                    if !closed {
                        *state = LexState::TripleString { quote: q };
                    }
                    push_span(&mut spans, start, i, TokenKind::String);
                    continue;
                } else {
                    i = lex_quoted_string(line, j, q);
                    push_span(&mut spans, start, i, TokenKind::String);
                    continue;
                }
            }
        }

        // Strings (including triple-quoted for Python / Julia / TOML)
        if b == b'"' || b == b'\'' || (b == b'`' && matches!(lang, LangId::Js | LangId::R | LangId::Shell | LangId::Julia)) {
            let start = i;
            if (b == b'"' || b == b'\'')
                && matches!(lang, LangId::Python | LangId::Julia | LangId::Toml)
                && i + 2 < n
                && bytes[i + 1] == b
                && bytes[i + 2] == b
            {
                i += 3;
                let mut closed = false;
                while i < n {
                    if bytes[i] == b'\\' && i + 1 < n {
                        i += 1 + next_char_len(line, i + 1);
                        continue;
                    }
                    if i + 2 < n && bytes[i] == b && bytes[i + 1] == b && bytes[i + 2] == b {
                        i += 3;
                        closed = true;
                        break;
                    }
                    i += next_char_len(line, i);
                }
                if !closed {
                    *state = LexState::TripleString { quote: b };
                }
                push_span(&mut spans, start, i, TokenKind::String);
                continue;
            }
            // In Julia `'` after an identifier / `)` / `]` is the adjoint (transpose) operator!
            if lang == LangId::Julia && b == b'\'' && i > 0 {
                let prev = bytes[i - 1];
                if is_ident_cont(prev) || matches!(prev, b')' | b']' | b'}' | b'\'') {
                    push_span(&mut spans, i, i + 1, TokenKind::Operator);
                    i += 1;
                    continue;
                }
            }
            i = lex_quoted_string(line, i, b);
            push_span(&mut spans, start, i, TokenKind::String);
            continue;
        }

        // Numbers (decimal, hex, binary, octal, floats, scientific, Julia/Python imaginary)
        if b.is_ascii_digit() || (b == b'.' && i + 1 < n && bytes[i + 1].is_ascii_digit()) {
            let start = i;
            if b == b'0' && i + 1 < n && matches!(bytes[i + 1], b'x' | b'X' | b'b' | b'B' | b'o' | b'O') {
                i += 2;
                while i < n && (bytes[i].is_ascii_hexdigit() || bytes[i] == b'_') {
                    i += 1;
                }
            } else {
                while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                    i += 1;
                }
                if i < n && bytes[i] == b'.' && (i + 1 >= n || bytes[i + 1] != b'.') {
                    i += 1;
                    while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                        i += 1;
                    }
                }
                if i < n && matches!(bytes[i], b'e' | b'E') {
                    let mut j = i + 1;
                    if j < n && matches!(bytes[j], b'+' | b'-') {
                        j += 1;
                    }
                    if j < n && bytes[j].is_ascii_digit() {
                        i = j;
                        while i < n && (bytes[i].is_ascii_digit() || bytes[i] == b'_') {
                            i += 1;
                        }
                    }
                }
                // Suffixes: i32, f64, u8, usize, j, im, L
                while i < n && is_ident_cont(bytes[i]) {
                    i += 1;
                }
            }
            push_span(&mut spans, start, i, TokenKind::Number);
            continue;
        }

        // Julia symbols `:sym`
        if lang == LangId::Julia && b == b':' && i + 1 < n && is_ident_start(bytes[i + 1]) {
            let prev_is_ident = i > 0 && is_ident_cont(bytes[i - 1]);
            if !prev_is_ident {
                let start = i;
                i += 1;
                while i < n && is_ident_cont(bytes[i]) {
                    i += 1;
                }
                push_span(&mut spans, start, i, TokenKind::Builtin);
                continue;
            }
        }

        // Identifiers, keywords, types, builtins, macros (`foo!`), function calls (`foo(`)
        if is_ident_start(b) {
            let start = i;
            i += 1;
            while i < n && (is_ident_cont(bytes[i]) || (lang == LangId::R && bytes[i] == b'.')) {
                i += 1;
            }
            // Rust / Julia bang macro or mutating call (`println!`, `push!`)
            let has_bang = i < n && bytes[i] == b'!' && matches!(lang, LangId::Rust | LangId::Julia);
            if has_bang {
                i += 1;
            }
            let word = &line[start..i];
            let next_non_ws = skip_ws_byte(bytes, i);
            let is_call = next_non_ws < n && bytes[next_non_ws] == b'(';
            let kind = classify_word(word, lang, is_call, has_bang, bytes, start, next_non_ws);
            push_span(&mut spans, start, i, kind);
            continue;
        }

        // Operators vs punctuation
        if matches!(
            b,
            b'+' | b'-' | b'*' | b'/' | b'%' | b'=' | b'<' | b'>' | b'!' | b'&' | b'|' | b'^' | b'~' | b'?' | b'$'
        ) {
            push_span(&mut spans, i, i + 1, TokenKind::Operator);
            i += 1;
            continue;
        }
        if matches!(b, b'(' | b')' | b'[' | b']' | b'{' | b'}' | b',' | b';' | b':' | b'.') {
            push_span(&mut spans, i, i + 1, TokenKind::Punctuation);
            i += 1;
            continue;
        }

        let step = next_char_len(line, i);
        push_span(&mut spans, i, i + step, TokenKind::Plain);
        i += step;
    }

    spans
}

fn lex_quoted_string(line: &str, start: usize, quote: u8) -> usize {
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut i = start + 1;
    while i < n {
        if bytes[i] == b'\\' && i + 1 < n {
            i += 1 + next_char_len(line, i + 1);
            continue;
        }
        if bytes[i] == quote {
            return i + 1;
        }
        i += next_char_len(line, i);
    }
    n
}

fn matches_hashes(bytes: &[u8], start: usize, hashes: usize) -> bool {
    if start + hashes > bytes.len() {
        return false;
    }
    bytes[start..start + hashes].iter().all(|&b| b == b'#')
}

fn is_ident_start(b: u8) -> bool {
    b.is_ascii_alphabetic() || b == b'_'
}

fn is_ident_cont(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
}

fn skip_ws_byte(bytes: &[u8], mut i: usize) -> usize {
    while i < bytes.len() && bytes[i].is_ascii_whitespace() {
        i += 1;
    }
    i
}

fn next_char_len(s: &str, i: usize) -> usize {
    s[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1)
}

fn classify_word(
    word: &str,
    lang: LangId,
    is_call: bool,
    has_bang: bool,
    bytes: &[u8],
    start: usize,
    next_non_ws: usize,
) -> TokenKind {
    if has_bang {
        return if lang == LangId::Rust {
            TokenKind::MacroOrAttr
        } else {
            TokenKind::Function
        };
    }

    let key = match lang {
        LangId::Sql => word.to_ascii_lowercase(),
        _ => String::new(),
    };
    let w = if lang == LangId::Sql {
        key.as_str()
    } else {
        word
    };

    let (is_kw, is_type, is_builtin) = match lang {
        LangId::Python => (
            matches!(
                w,
                "and" | "as" | "assert" | "async" | "await" | "break" | "class" | "continue"
                    | "def" | "del" | "elif" | "else" | "except" | "finally" | "for" | "from"
                    | "global" | "if" | "import" | "in" | "is" | "lambda" | "match" | "case"
                    | "nonlocal" | "not" | "or" | "pass" | "raise" | "return" | "try" | "while"
                    | "with" | "yield"
            ),
            matches!(
                w,
                "int" | "float" | "str" | "bool" | "bytes" | "list" | "dict" | "set" | "tuple"
                    | "object" | "Any" | "Optional" | "Union" | "List" | "Dict" | "Set" | "Tuple"
                    | "Callable" | "ndarray" | "Tensor" | "DataFrame" | "Series"
            ),
            matches!(
                w,
                "True" | "False" | "None" | "self" | "cls" | "print" | "len" | "range"
                    | "enumerate" | "zip" | "map" | "filter" | "sum" | "min" | "max" | "abs"
                    | "round" | "sorted" | "reversed" | "isinstance" | "type" | "open" | "super"
                    | "all" | "any" | "np" | "sp" | "pd" | "plt" | "torch"
            ),
        ),
        LangId::R => (
            matches!(
                w,
                "if" | "else" | "repeat" | "while" | "function" | "for" | "in" | "next"
                    | "break" | "return" | "library" | "require" | "source" | "switch"
            ),
            matches!(
                w,
                "numeric" | "integer" | "character" | "logical" | "complex" | "raw"
                    | "list" | "data.frame" | "matrix" | "array" | "factor" | "tibble" | "ggplot"
            ),
            matches!(
                w,
                "TRUE" | "FALSE" | "T" | "F" | "NULL" | "NA" | "NA_integer_" | "NA_real_"
                    | "NA_character_" | "NaN" | "Inf" | "c" | "seq" | "rep" | "length" | "dim"
                    | "nrow" | "ncol" | "mean" | "sd" | "var" | "median" | "sum" | "min" | "max"
                    | "lm" | "glm" | "summary" | "print" | "cat" | "paste" | "paste0" | "apply"
                    | "lapply" | "sapply" | "plot" | "hist" | "rnorm" | "runif" | "dnorm"
            ),
        ),
        LangId::Julia => (
            matches!(
                w,
                "baremodule" | "begin" | "break" | "catch" | "const" | "continue" | "do" | "else"
                    | "elseif" | "end" | "export" | "finally" | "for" | "function" | "global"
                    | "if" | "import" | "in" | "isa" | "let" | "local" | "macro" | "module"
                    | "mutable" | "outer" | "primitive" | "quote" | "return" | "struct" | "try"
                    | "type" | "using" | "where" | "while" | "abstract"
            ),
            matches!(
                w,
                "Int" | "Int8" | "Int16" | "Int32" | "Int64" | "Int128" | "UInt" | "UInt8"
                    | "UInt64" | "Float16" | "Float32" | "Float64" | "BigFloat" | "BigInt"
                    | "Complex" | "ComplexF64" | "Rational" | "Bool" | "Char" | "String"
                    | "Symbol" | "Number" | "Real" | "Integer" | "AbstractFloat" | "Any"
                    | "Nothing" | "Missing" | "Vector" | "Matrix" | "Array" | "AbstractArray"
                    | "Dict" | "Set" | "Tuple" | "NamedTuple" | "Pair" | "Union" | "Type"
            ),
            matches!(
                w,
                "true" | "false" | "nothing" | "missing" | "Inf" | "NaN" | "pi" | "im"
                    | "println" | "print" | "display" | "show" | "size" | "length" | "eltype"
                    | "typeof" | "zeros" | "ones" | "randn" | "rand" | "norm" | "dot" | "det"
                    | "inv" | "eigen" | "svd" | "qr" | "sum" | "mean" | "std" | "map" | "filter"
                    | "collect" | "enumerate" | "zip" | "range" | "linspace"
            ),
        ),
        LangId::Rust => (
            matches!(
                w,
                "as" | "async" | "await" | "break" | "const" | "continue" | "crate" | "dyn"
                    | "else" | "enum" | "extern" | "fn" | "for" | "if" | "impl" | "in" | "let"
                    | "loop" | "match" | "mod" | "move" | "mut" | "pub" | "ref" | "return"
                    | "static" | "struct" | "super" | "trait" | "type" | "unsafe" | "use"
                    | "where" | "while"
            ),
            matches!(
                w,
                "i8" | "i16" | "i32" | "i64" | "i128" | "isize" | "u8" | "u16" | "u32" | "u64"
                    | "u128" | "usize" | "f32" | "f64" | "bool" | "char" | "str" | "String"
                    | "Vec" | "Option" | "Result" | "Box" | "Arc" | "Rc" | "HashMap" | "HashSet"
                    | "BTreeMap" | "BTreeSet" | "Path" | "PathBuf" | "Self" | "Slice"
            ),
            matches!(
                w,
                "true" | "false" | "self" | "Some" | "None" | "Ok" | "Err"
            ),
        ),
        LangId::Cpp => (
            matches!(
                w,
                "alignas" | "auto" | "break" | "case" | "catch" | "class" | "const" | "constexpr"
                    | "continue" | "default" | "delete" | "do" | "else" | "enum" | "explicit"
                    | "extern" | "for" | "friend" | "if" | "inline" | "namespace" | "new"
                    | "noexcept" | "operator" | "override" | "private" | "protected" | "public"
                    | "return" | "sizeof" | "static" | "struct" | "switch" | "template" | "this"
                    | "throw" | "try" | "typedef" | "typename" | "using" | "virtual" | "while"
            ),
            matches!(
                w,
                "void" | "bool" | "char" | "short" | "int" | "long" | "float" | "double"
                    | "signed" | "unsigned" | "size_t" | "int32_t" | "int64_t" | "uint32_t"
                    | "uint64_t" | "string" | "vector" | "map" | "unordered_map" | "pair"
            ),
            matches!(w, "true" | "false" | "nullptr" | "NULL" | "std"),
        ),
        LangId::Js => (
            matches!(
                w,
                "async" | "await" | "break" | "case" | "catch" | "class" | "const" | "continue"
                    | "default" | "delete" | "else" | "export" | "extends" | "finally" | "for"
                    | "from" | "function" | "if" | "import" | "in" | "instanceof" | "interface"
                    | "let" | "new" | "of" | "return" | "static" | "switch" | "this" | "throw"
                    | "try" | "type" | "typeof" | "var" | "while" | "yield"
            ),
            matches!(w, "number" | "string" | "boolean" | "void" | "any" | "unknown" | "Array" | "Promise" | "Map" | "Set"),
            matches!(w, "true" | "false" | "null" | "undefined" | "console" | "Math" | "JSON"),
        ),
        LangId::Shell => (
            matches!(
                w,
                "if" | "then" | "else" | "elif" | "fi" | "for" | "while" | "do" | "done" | "case"
                    | "esac" | "in" | "function" | "export" | "local" | "return" | "exit" | "source"
            ),
            false,
            matches!(w, "echo" | "cd" | "ls" | "grep" | "sed" | "awk" | "cat" | "find" | "cargo" | "git" | "python3" | "true" | "false"),
        ),
        LangId::Sql => (
            matches!(
                w,
                "select" | "from" | "where" | "insert" | "into" | "values" | "update" | "set"
                    | "delete" | "create" | "table" | "alter" | "drop" | "join" | "left" | "right"
                    | "inner" | "on" | "group" | "by" | "order" | "asc" | "desc" | "limit" | "and"
                    | "or" | "not" | "as" | "distinct" | "having" | "union" | "index"
            ),
            matches!(w, "int" | "integer" | "text" | "varchar" | "real" | "float" | "boolean" | "blob"),
            matches!(w, "null" | "true" | "false" | "count" | "sum" | "avg" | "min" | "max"),
        ),
        LangId::Json => (false, false, matches!(w, "true" | "false" | "null")),
        LangId::Toml | LangId::Yaml => (
            false,
            false,
            matches!(w, "true" | "false" | "null" | "yes" | "no"),
        ),
        LangId::Latex => (false, false, false),
        LangId::Plain => (false, false, false),
    };

    if is_kw {
        TokenKind::Keyword
    } else if is_type {
        TokenKind::TypeName
    } else if is_builtin {
        TokenKind::Builtin
    } else if lang == LangId::Json && next_non_ws < bytes.len() && bytes[next_non_ws] == b':' {
        TokenKind::Function
    } else if (lang == LangId::Toml || lang == LangId::Yaml)
        && start == 0
        && next_non_ws < bytes.len()
        && (bytes[next_non_ws] == b'=' || bytes[next_non_ws] == b':')
    {
        TokenKind::Function
    } else if is_call {
        TokenKind::Function
    } else if matches!(lang, LangId::Rust | LangId::Julia | LangId::Python | LangId::Cpp)
        && word.bytes().next().is_some_and(|c| c.is_ascii_uppercase())
        && word.bytes().any(|c| c.is_ascii_lowercase())
    {
        TokenKind::TypeName
    } else {
        TokenKind::Plain
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn highlights_python_r_julia_rust() {
        let py = "def grad(x: float) -> float:\n    # derivative\n    return 2.0 * x\n";
        let py_lines = highlight_code_lines(py, "python");
        assert!(py_lines[0].iter().any(|s| s.kind == TokenKind::Keyword && &py[s.start..s.end] == "def"));
        assert!(py_lines[0].iter().any(|s| s.kind == TokenKind::Function && &py[s.start..s.end] == "grad"));
        assert!(py_lines[1].iter().any(|s| s.kind == TokenKind::Comment));

        let r_src = "f <- function(x) { return(mean(x) + TRUE) } # stats";
        let r_lines = highlight_code_lines(r_src, "r");
        assert!(r_lines[0].iter().any(|s| s.kind == TokenKind::Keyword && &r_src[s.start..s.end] == "function"));
        assert!(r_lines[0].iter().any(|s| s.kind == TokenKind::Builtin && &r_src[s.start..s.end] == "TRUE"));

        let jl = "#= multi\nline =#\nfunction norm2(v::Vector{Float64})\n    sum(v.^2) + v'[1]\nend";
        let jl_lines = highlight_code_lines(jl, "julia");
        assert!(jl_lines[0].iter().all(|s| s.kind == TokenKind::Comment));
        assert!(jl_lines[1].iter().all(|s| s.kind == TokenKind::Comment));
        assert!(jl_lines[2].iter().any(|s| s.kind == TokenKind::TypeName));
        assert!(jl_lines[3].iter().any(|s| s.kind == TokenKind::Operator));

        let rs = "pub fn solve(x: f64) -> Option<f64> { println!(\"{x}\"); Some(x) }";
        let rs_lines = highlight_code_lines(rs, "rust");
        assert!(rs_lines[0].iter().any(|s| s.kind == TokenKind::Keyword && &rs[s.start..s.end] == "pub"));
        assert!(rs_lines[0].iter().any(|s| s.kind == TokenKind::MacroOrAttr && &rs[s.start..s.end] == "println!"));
        assert!(rs_lines[0].iter().any(|s| s.kind == TokenKind::TypeName && &rs[s.start..s.end] == "Option"));
    }
}
