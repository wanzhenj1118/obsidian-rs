# Obsidian-RS

**English** | [简体中文](./README.zh-CN.md)

A **pure-Rust**, native, math-focused Markdown + LaTeX **Live Preview** editor inspired by Obsidian — built with **zero Electron, zero WebView, and zero Node.js**.

Designed from the ground up for mathematicians, researchers, engineers, and students writing theorem-heavy notes, lecture handouts, and proofs. Compiles to a **12 MB macOS `.app`** powered directly by `eframe`/`egui` (`wgpu`/Metal), `ratex`, CoreText, CoreGraphics, and ImageIO.

---

## Why Obsidian-RS?

- **Pure Rust, Truly Native**: No Chromium, no WebView, no JS runtime, no external LaTeX/Chrome/Pandoc installation required for editing or PDF export.
- **Built for Mathematics**: Instant Live Preview LaTeX equations, custom macro definitions, academic Callouts (`Definition`, `Theorem`, `Lemma`, `Corollary`, `Proposition`, `Axiom`, `Proof`, `Example`, `Remark`), heading & `^block-id` anchors for theorem jumping, and bidirectional Backlinks.
- **Tiny & Fast**: **12 MB** `.app` bundle (11 MB stripped release binary), **0.22 ms** incremental reparsing on 8,001-line documents, sub-millisecond cached math rendering, and **0%** idle CPU with event-driven repainting.

---

## Core Features

### Math & LaTeX
- **Obsidian-Style Live Preview**: Single unified-cursor editor. Move the cursor into `$...$` or `$$...$$` to reveal syntax-highlighted LaTeX source; leave it to render crisp Retina math textures aligned to the text baseline (including mixed CJK + math).
- **Rich LaTeX Support** (via pure-Rust `ratex-parser` / `ratex-layout` / `ratex-render`, embedded KaTeX font metrics):
  - Inline `$...$` and display `$$...$$` math
  - `aligned`, `cases`, `pmatrix` / `bmatrix` / `Bmatrix` / `vmatrix` / `Vmatrix` / `matrix`, `array`, `gathered`, and more
- **Custom Macros**: Supports `\newcommand`, `\renewcommand`, `\providecommand`, `\def`, and `\DeclareMathOperator` (arguments, optional arguments, bounded recursion & cycle guard). Vault-wide `<vault>/.obsidian-rs/macros.tex` (editable via the `∑` modal) plus document-local definitions.

### Structured Math Notes
- **Academic Callouts**: `> [!type][+-] Title` with semantic color palettes across all themes — `definition`, `theorem`, `lemma`, `corollary`, `proposition`, `axiom`, `proof` (with automatic `∎`), `example`, `exercise`, `remark`, `note`, `tip`, `warning`, `danger`, `abstract`, `question`, `quote` (plus Chinese aliases). Callout bodies support rich inline formatting, inline & display LaTeX math, lists, highlighted code blocks, and non-dirtying collapsible fold toggles.
- **GFM Pipe Tables**: Column alignment (`:---`, `:---:`, `---:`), escaped pipes, bold/italic/code/links, and inline `$...$` math inside cells.
- **Mermaid Diagrams**: Pure-Rust parser and vector renderer (zero WebView/Node) for `flowchart` / `graph` (`TD`/`TB`/`LR`/`RL`/`BT`, subgraphs, node shapes, edge labels, backward edge routing, basic `style`), `sequenceDiagram`, and `stateDiagram-v2`.
- **Syntax Highlighting**: Pure-Rust cross-line lexical highlighter for **Python, R, Julia, and Rust** (plus C/C++, LaTeX, Shell, JSON, TOML, SQL, JS/TS, YAML) with theme-adaptive colors and one-click copy.

### Knowledge Graph & Navigation
- **WikiLinks `[[ ]]` & Anchors**: Jump across notes and theorems via `[[Note]]`, `[[Note|Alias]]`, `[[Note#Heading]]`, `[[#Heading]]`, and Obsidian block IDs `[[Note#^theorem-1]]`. Hover headings in the editor (or right-click in Outline) to copy anchor links.
- **Backlinks**: Right sidebar `Outline | Backlinks` tab switcher listing incoming citations, line numbers, `#heading` anchor context, embed badges, and collapsible unlinked mentions — with live unsaved-buffer overlay.
- **Full-Text Search & In-File Find**: Left sidebar `Files | Search` (`Cmd+Shift+F`) for vault-wide multi-term AND search across prose, formulas, and code with case-sensitivity toggle and highlighted snippets. In-document find bar (`Cmd+F`) with match counter and `Enter`/`Shift+Enter` navigation.
- **Image, PDF & Note Embedding**: Embed textbook screenshots, figures, papers, and excerpts via `![[fig.png|480]]`, `![alt](path)`, `![[paper.pdf#page=3]]`, or `![[other-note#heading]]`. Images decode natively via macOS ImageIO (PNG/JPEG/WebP/GIF/BMP/TIFF/HEIC with mtime auto-reload; PNG fallback elsewhere). Embedded PDFs render asynchronously on a background thread with inline page flipping, dark-invert, and one-click full-tab viewing.
- **File Tree, Outline & Built-In PDF Viewer**: Recursive directory tree with filtering and CRUD, heading outline + document statistics, and a native CoreGraphics PDF reader with TOC bookmarks, internal/external links, jump history, dark paper inversion, and persisted reading positions.

### Native Vector Markdown → PDF Export
- Export directly via the toolbar `PDF` button, `Cmd+Shift+E`, or Command Palette (`Cmd+P`).
- Powered by native macOS **CoreGraphics + CoreText** (zero headless browser, zero Pandoc/TeX dependency):
  - **A4 / Letter** paper, **Sans** (PingFang SC / Helvetica) or **Serif** (Songti SC / Georgia) typography, running headers/page numbers, orphan-heading prevention
  - Clickable external URLs and internal `#heading` anchor links
  - High-DPI (4×) inline & display LaTeX math with custom vault/document macros expanded
  - Academic Callouts, GFM tables, vector Mermaid diagrams, syntax-highlighted code blocks, embedded images, and **lossless vector-embedded PDF pages** via `CGContextDrawPDFPage`

### Native Editing Experience
- **Incremental Engine**: `ropey::Rope` + block-hash resync incremental parsing and viewport virtualization; GPU LRU cache for rendered formulas.
- **Live File Sync**: `notify 9.0.1` (macOS FSEvents) with 80 ms debounce; clean tabs reload automatically, dirty tabs display a non-blocking conflict banner.
- **Themes & CJK IME**: 4 built-in themes (Obsidian Night, Nordic Paper, Everforest Slate, Sepia Atelier), local font picker, Zen mode, and native macOS CoreText + exact `IMEOutput` caret tracking for Chinese/CJK input methods.

---

## Benchmarks (macOS arm64, Release)

Measured on the bundled executable (`/Applications/Obsidian-RS.app/Contents/MacOS/obsidian-rs --bench`):

| Metric | Measured |
| --- | --- |
| Release binary size | **11 MB** (`.app` bundle: **12 MB**) |
| Init time | **0.09 ms** |
| Macro expansion (19 macros) | **0.129 ms** |
| Math rendering (inline / `aligned` / `cases` / `matrix`) | **3.60 ms / 0.58 ms / 1.06 ms / 0.90 ms** |
| Full parse (8,001 lines / 8,001 blocks) | **11.30 ms** |
| Incremental edit (4 / 8,001 blocks reparsed) | **0.220 ms** |
| Linked runtime | Pure Rust + macOS system frameworks (no Electron / WebView) |

> Earlier v1 GUI measurements also recorded ~84 MB idle physical footprint, 157–221 ms cold start to first frame, and 0.0% idle CPU.

---

## Build, Run & Package (macOS)

```bash
# Run unit tests
cargo test

# Build release binary
cargo build --release

# Run headless benchmark
./target/release/obsidian-rs --bench

# Launch with default demo vault (~/Documents/Obsidian-RS Demo)
./target/release/obsidian-rs

# Launch with a specific vault
./target/release/obsidian-rs /path/to/your/vault
```

### Package & Install `Obsidian-RS.app`

```bash
# Build release binary, generate AppIcon.icns, assemble & ad-hoc sign into /Applications
./packaging/macos/bundle.sh /Applications
```

> Regenerating `AppIcon.icns` from `packaging/macos/AppIcon.svg` uses `rsvg-convert` (`brew install librsvg`). If `AppIcon.icns` is already present, the script falls back to the prebuilt icon automatically.

---

## Keyboard Shortcuts

| Shortcut | Action |
| --- | --- |
| `Cmd + P` | Quick Switcher & Command Palette (notes, PDFs, themes, fonts, templates) |
| `Cmd + F` | Find in current document |
| `Cmd + Shift + F` | Vault-wide full-text search |
| `Cmd + Shift + E` | Export current note to PDF |
| `Cmd + S` | Save current note |
| `Cmd + N` / `Cmd + T` | New note |
| `Cmd + W` | Close tab |
| `Cmd + O` | Open vault folder |
| `Cmd + \` | Toggle left sidebar (Files / Search) |
| `Cmd + Shift + O` | Toggle right sidebar (Outline / Backlinks) |
| `Cmd + E` / `Cmd + /` | Toggle Live Preview / Source mode |
| `Cmd + Shift + L` | Toggle dark / light theme polarity |
| `Cmd + Shift + Enter` | Toggle Zen writing mode |
| `Cmd + Shift + ] / [` | Next / previous tab |
| `Cmd + = / -` | Increase / decrease font size (or PDF zoom) |
| `Cmd + Z` / `Cmd + Shift + Z` | Undo / redo |

---

## Architecture Overview

| Module | Responsibility |
| --- | --- |
| `src/document.rs` | `ropey::Rope` document store, incremental block parser, tables, callouts, embeds, heading/`^block-id` anchors |
| `src/editor.rs` | Unified-cursor Live Preview editor, CJK IME handling, syntax-highlighted code, Mermaid/Callout/Embed cards |
| `src/math_renderer.rs` / `src/macros.rs` | `ratex` LaTeX renderer with GPU LRU cache and bounded macro expander |
| `src/code_highlight.rs` | Pure-Rust cross-line lexer for Python, R, Julia, Rust, and common languages |
| `src/mermaid.rs` | Pure-Rust Mermaid parser and shared vector primitive layout (`egui` + PDF) |
| `src/media_renderer.rs` | Native ImageIO / PNG image cache, async PDF page preview cache, note transclusion |
| `src/vault_index.rs` | Unified vault index for Backlinks, unlinked mentions, and full-text search |
| `src/pdf_viewer.rs` | Native macOS CoreGraphics PDF viewer with TOC bookmarks, links, and reading state |
| `src/pdf_export.rs` | Native macOS CoreGraphics + CoreText vector Markdown-to-PDF exporter |
| `src/app.rs` / `src/file_tree.rs` / `src/watcher.rs` | App shell, tabs, panels, Quick Switcher, FSEvents watcher |
| `src/theme.rs` / `src/icons.rs` / `src/config.rs` | Themes, local fonts, Callout/code palettes, vector icons, persisted state |

## Platform Support

- **macOS (arm64)** is the primary target with full native support (Metal/wgpu, CoreText, CoreGraphics PDF viewer & exporter, ImageIO image decoding, FSEvents).
- Non-macOS targets keep PNG image decoding fallback and compile-safe stubs for native macOS PDF viewer/exporter modules.

## License

Licensed under the [MIT + NO CLAUDE License (MITNC-1.0)](./LICENSE) (`LicenseRef-MITNC-1.0`) — permissive MIT-style rights for everyone except Anthropic, PBC and its affiliates, personnel, and automated systems (source-available, not OSI-approved open source).
