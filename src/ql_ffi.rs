use std::ffi::{c_char, c_int, CStr, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::document::Document;
use crate::macros::{MacroRegistry, DEFAULT_MACROS_TEX};
use crate::pdf_export::{export_markdown_to_pdf, PdfExportOptions, PdfFontStyle, PdfPaperSize};

fn write_err(err_buf: *mut c_char, err_buf_len: usize, msg: &str) {
    if err_buf.is_null() || err_buf_len == 0 {
        return;
    }
    let bytes = msg.as_bytes();
    let max_copy = err_buf_len - 1;
    let mut n = bytes.len().min(max_copy);
    while n > 0 && !msg.is_char_boundary(n) {
        n -= 1;
    }
    unsafe {
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), err_buf.cast::<u8>(), n);
        *err_buf.add(n) = 0;
    }
}

fn detect_vault_root(md_path: &Path) -> Option<PathBuf> {
    let mut cur = md_path.parent();
    for _ in 0..6 {
        let dir = cur?;
        if dir.join(".obsidian-rs").is_dir() || dir.join(".obsidian").is_dir() {
            return Some(dir.to_path_buf());
        }
        cur = dir.parent();
    }
    md_path.parent().map(Path::to_path_buf)
}

fn render_markdown_file_to_pdf(
    md_path: &Path,
    pdf_out_path: &Path,
    include_header_footer: bool,
) -> Result<(), String> {
    let raw = std::fs::read_to_string(md_path)
        .map_err(|e| format!("无法读取 Markdown 文件: {e}"))?;
    let vault_root = detect_vault_root(md_path);

    let mut macros = MacroRegistry::new();
    macros.load_tex_str(DEFAULT_MACROS_TEX);
    if let Some(root) = vault_root.as_deref() {
        let macro_file = root.join(".obsidian-rs").join("macros.tex");
        if let Ok(extra_tex) = std::fs::read_to_string(macro_file) {
            macros.load_tex_str(&extra_tex);
        }
    }

    let doc = Document::new(&raw);
    let doc_title = md_path
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("Markdown Preview")
        .to_string();

    let opts = PdfExportOptions {
        paper_size: PdfPaperSize::A4,
        font_style: PdfFontStyle::Sans,
        base_font_size: 10.5,
        include_header_footer,
        doc_title,
    };

    export_markdown_to_pdf(
        &doc,
        Some(md_path),
        vault_root.as_deref(),
        &macros,
        pdf_out_path,
        &opts,
    )
    .map(|_| ())
}

/// C ABI entry point used by the macOS Quick Look Preview Extension.
///
/// Renders `md_path` to a vector PDF written at `pdf_out_path` using Obsidian-RS's
/// native CoreGraphics/CoreText PDF renderer (vector LaTeX math, Mermaid diagrams,
/// syntax-highlighted code blocks, callouts, tables, and embedded images).
///
/// Returns `0` on success; on failure writes a null-terminated UTF-8 message to
/// `err_buf` (if non-null) and returns a non-zero error code.
#[unsafe(no_mangle)]
pub extern "C" fn obsidian_rs_render_markdown_pdf(
    md_path: *const c_char,
    pdf_out_path: *const c_char,
    include_header_footer: c_int,
    err_buf: *mut c_char,
    err_buf_len: usize,
) -> c_int {
    if md_path.is_null() || pdf_out_path.is_null() {
        write_err(err_buf, err_buf_len, "null path pointer");
        return 1;
    }

    let res = std::panic::catch_unwind(|| {
        let md_bytes = unsafe { CStr::from_ptr(md_path) }.to_bytes();
        let pdf_bytes = unsafe { CStr::from_ptr(pdf_out_path) }.to_bytes();
        let md = PathBuf::from(OsStr::from_bytes(md_bytes));
        let out = PathBuf::from(OsStr::from_bytes(pdf_bytes));
        render_markdown_file_to_pdf(&md, &out, include_header_footer != 0)
    });

    match res {
        Ok(Ok(())) => 0,
        Ok(Err(e)) => {
            write_err(err_buf, err_buf_len, &e);
            2
        }
        Err(_) => {
            write_err(err_buf, err_buf_len, "obsidian-rs renderer panicked");
            3
        }
    }
}
