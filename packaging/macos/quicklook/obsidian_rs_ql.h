#ifndef OBSIDIAN_RS_QL_H
#define OBSIDIAN_RS_QL_H

#include <stddef.h>

#ifdef __cplusplus
extern "C" {
#endif

/// Renders a Markdown file to a vector PDF using Obsidian-RS's native PDF engine.
/// Returns 0 on success; on failure writes a UTF-8 error message to err_buf.
int obsidian_rs_render_markdown_pdf(
    const char *md_path,
    const char *pdf_out_path,
    int include_header_footer,
    char *err_buf,
    size_t err_buf_len
);

#ifdef __cplusplus
}
#endif

#endif
