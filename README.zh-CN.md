# Obsidian-RS

[English](./README.md) | **简体中文**

一款**纯 Rust 原生打造**、**专注于数学写作**的轻量级 Obsidian 风格 Markdown + LaTeX **Live Preview** 编辑器——**无 Electron、无 WebView、无 Node.js**。

专为数学学习、论文笔记、课程讲义与定理证明场景设计，直接基于 `eframe`/`egui`（`wgpu`/Metal）、`ratex`、CoreText、CoreGraphics 与 ImageIO 构建，打包为 macOS `.app` 仅 **12 MB**。

---

## 为什么选择 Obsidian-RS？

- **纯 Rust，真正原生**：不依赖 Chromium、WebView 或 Node.js；编辑与导出 PDF 均无需额外安装 TeX、Chrome 或 Pandoc。
- **为数学笔记而生**：所见即所得 LaTeX 实时预览、仓库级/文档级自定义宏、数学语义 Callout（`Definition`、`Theorem`、`Lemma`、`Corollary`、`Proposition`、`Axiom`、`Proof`、`Example`、`Remark`）、标题与 `^block-id` 定理锚点跳转、双向反链（Backlinks）。
- **极致轻快**：`.app` 成品仅 **12 MB**（剥离符号后的 Release 二进制 11 MB）；8,001 行文档增量重解析仅 **0.22 ms**；事件驱动重绘实现空闲 **0%** CPU。

---

## 核心特性

### 数学与 LaTeX
- **Obsidian 式 Live Preview**：单编辑器统一光标模型；光标进入 `$...$` / `$$...$$` 自动展开为语法高亮的 LaTeX 源码，离开后渲染为与中文基线对齐的高清 Retina 公式纹理。
- **完整数学语法**（基于纯 Rust `ratex-parser` / `ratex-layout` / `ratex-render`，内置 KaTeX 字体 Metrics）：
  - 行内公式 `$...$` 与块级公式 `$$...$$`
  - `aligned`、`cases`、`pmatrix` / `bmatrix` / `Bmatrix` / `vmatrix` / `Vmatrix` / `matrix`、`array`、`gathered` 等
- **自定义宏**：支持 `\newcommand`、`\renewcommand`、`\providecommand`、`\def`、`\DeclareMathOperator`（含参数、可选参数、有界递归展开与防死循环）。支持仓库级 `<vault>/.obsidian-rs/macros.tex`（左下角 `∑` 弹窗编辑）及文档内局部定义。

### 结构化数学笔记
- **学术 Callout**：支持 `> [!type][+-] 标题` 与语义化配色——`definition`、`theorem`、`lemma`、`corollary`、`proposition`、`axiom`、`proof`（自动带 `∎`）、`example`、`exercise`、`remark`、`note`、`tip`、`warning`、`danger`、`abstract`、`question`、`quote`（含中文别名）。内部支持富文本、行内/块级 LaTeX 公式、列表与高亮代码块，折叠状态不污染文件脏标记。
- **GFM 表格**：支持左/中/右对齐、转义竖线、单元格内加粗/斜体/代码/链接及行内 `$...$` 公式。
- **Mermaid 矢量图表**：纯 Rust 解析与矢量渲染（无 WebView/Node），支持 `flowchart` / `graph`（`TD`/`TB`/`LR`/`RL`/`BT`、子图 `subgraph`、多种节点形状、标签边、回边绕行与基础 `style`）、`sequenceDiagram`、`stateDiagram-v2`。
- **代码语法高亮**：纯 Rust 跨行词法高亮，覆盖 **Python、R、Julia、Rust**（并支持 C/C++、LaTeX、Shell、JSON、TOML、SQL、JS/TS、YAML），主题自适应配色并支持右上角一键复制。

### 知识关联与高效导航
- **WikiLink `[[ ]]` 与锚点跳转**：支持 `[[笔记]]`、`[[笔记|别名]]`、`[[笔记#标题]]`、`[[#标题]]` 以及块锚点 `[[笔记#^theorem-1]]`。编辑器标题悬停 `#` 或大纲右键可快速复制锚点链接。
- **反向链接（Backlinks）**：右侧栏 `大纲 | 反链` 切换，展示引用来源、行号、`#heading` 锚点标签、嵌入标记与可折叠「未链接提及」，并实时叠加未保存编辑内容。
- **全文搜索与文档内查找**：左侧栏 `文件树 | 全文搜索`（`Cmd+Shift+F`）支持多词 AND、大小写切换、公式与代码内容搜索及上下文高亮；文档内查找条（`Cmd+F`）支持匹配计数与 `Enter`/`Shift+Enter` 跳转。
- **图片、PDF 与笔记嵌入**：支持 `![[fig.png|480]]`、`![alt](path)`、`![[paper.pdf#page=3]]`、`![[other-note#heading]]`。图片经 macOS ImageIO 原生解码（PNG/JPEG/WebP/GIF/BMP/TIFF/HEIC，带 mtime 自动热重载，非 macOS 回退 PNG 解码）；PDF 嵌入走后台线程异步渲染，支持翻页、夜间反色与一键在独立标签页打开。
- **文件树、大纲与内置 PDF 阅读器**：递归目录树（筛选、新建/重命名/删除）、文档大纲与统计卡片，以及基于 CoreGraphics 的原生 PDF 阅读器（目录书签、内外链跳转、前进/后退历史、夜间反色与阅读进度记忆）。

### 原生矢量 Markdown → PDF 导出
- 通过顶栏 `PDF` 按钮、`Cmd+Shift+E` 或命令面板（`Cmd+P`）一键导出。
- 基于 macOS 原生 **CoreGraphics + CoreText** 渲染（零无头浏览器、零 Pandoc/TeX 依赖）：
  - **A4 / Letter** 纸张、**无衬线（PingFang SC / Helvetica）** 与 **学术衬线（Songti SC / Georgia）**、页眉页码、孤立标题防断页
  - 外部 URL 与内部 `#heading` 锚点可点击跳转
  - 4× 高 DPI 行内/块级 LaTeX 公式（自动展开仓库级与文档级自定义宏）
  - 完整导出学术 Callout、GFM 表格、矢量 Mermaid 图、语法高亮代码块、嵌入图片，并通过 `CGContextDrawPDFPage` **无损矢量直绘嵌入 PDF 页面**

### 原生编辑体验
- **增量引擎**：基于 `ropey::Rope` 与块级哈希重同步增量解析、视口虚拟化绘制、公式纹理 GPU LRU 缓存。
- **外部文件热同步**：`notify 9.0.1`（macOS FSEvents）+ 80 ms 防抖；未修改标签页自动重载，有未保存改动时弹出非阻塞冲突横幅。
- **多主题与中文输入法**：内置 4 套主题（Obsidian Night / Nordic Paper / Everforest Slate / Sepia Atelier）、本机字体切换、专注写作模式，并精确汇报 `IMEOutput` 位置以原生支持中文/CJK 输入法。

---

## 性能实测（macOS arm64, Release）

基于打包后的 `/Applications/Obsidian-RS.app/Contents/MacOS/obsidian-rs --bench` 实测：

| 指标 | 实测结果 |
| --- | --- |
| Release 二进制 / `.app` 成品体积 | **11 MB**（`.app`：**12 MB**） |
| 初始化耗时 | **0.09 ms** |
| 宏展开（19 个自定义宏） | **0.129 ms** |
| 单公式渲染（行内 / `aligned` / `cases` / `matrix`） | **3.60 ms / 0.58 ms / 1.06 ms / 0.90 ms** |
| 全量解析（8,001 行 / 8,001 块） | **11.30 ms** |
| 增量编辑（重解析 4 / 8,001 块） | **0.220 ms** |
| 运行依赖 | 纯 Rust + macOS 系统 Framework（无 Electron / WebView） |

> 此前 v1 GUI 实测空闲内存约 84 MB、冷启动首帧 157–221 ms、空闲 CPU 0.0%。

---

## 构建、运行与打包（macOS）

```bash
# 运行单元测试
cargo test

# 编译 Release 版本
cargo build --release

# 无窗口基准测试
./target/release/obsidian-rs --bench

# 启动（默认打开/创建 ~/Documents/Obsidian-RS Demo 演示仓库）
./target/release/obsidian-rs

# 指定本地仓库目录启动
./target/release/obsidian-rs /path/to/your/vault
```

### 打包并安装 `Obsidian-RS.app` 到 `/Applications`

```bash
# 自动完成 Release 编译、生成 AppIcon.icns、组装并 ad-hoc 签名到 /Applications
./packaging/macos/bundle.sh /Applications
```

> 从 `packaging/macos/AppIcon.svg` 重新生成 `AppIcon.icns` 需要 `rsvg-convert`（`brew install librsvg`）；若仓库内已存在 `AppIcon.icns`，脚本会自动回退复用。

---

## 常用快捷键

| 快捷键 | 功能 |
| --- | --- |
| `Cmd + P` | 快速切换与命令面板（笔记、PDF、主题、字体、模板插入） |
| `Cmd + F` | 当前文档内查找 |
| `Cmd + Shift + F` | 全仓库全文搜索 |
| `Cmd + Shift + E` | 导出当前笔记为 PDF |
| `Cmd + S` | 保存当前标签页 |
| `Cmd + N` / `Cmd + T` | 新建笔记 |
| `Cmd + W` | 关闭标签页 |
| `Cmd + O` | 打开仓库文件夹 |
| `Cmd + \` | 展开 / 折叠左侧栏（文件树 / 全文搜索） |
| `Cmd + Shift + O` | 展开 / 折叠右侧栏（大纲 / 反向链接） |
| `Cmd + E` / `Cmd + /` | 切换 Live Preview / 纯源码模式 |
| `Cmd + Shift + L` | 切换深色 / 浅色模式 |
| `Cmd + Shift + Enter` | 切换专注写作模式 |
| `Cmd + Shift + ] / [` | 切换标签页 |
| `Cmd + = / -` | 缩放字号（或 PDF 缩放） |
| `Cmd + Z` / `Cmd + Shift + Z` | 撤销 / 重做 |

---

## 模块结构

| 模块 | 职责 |
| --- | --- |
| `src/document.rs` | `ropey::Rope` 文档存储、增量块解析、表格、Callout、嵌入、标题与 `^block-id` 锚点 |
| `src/editor.rs` | 统一光标 Live Preview 编辑器、中文 IME、高亮代码块、Mermaid/Callout/Embed 卡片渲染 |
| `src/math_renderer.rs` / `src/macros.rs` | `ratex` LaTeX 渲染与 GPU LRU 缓存、有界递归宏展开 |
| `src/code_highlight.rs` | 纯 Rust 跨行词法高亮（Python、R、Julia、Rust 等） |
| `src/mermaid.rs` | 纯 Rust Mermaid 解析与共享矢量图元布局（编辑区与 PDF 共用） |
| `src/media_renderer.rs` | 原生 ImageIO / PNG 图片缓存、后台异步 PDF 页面预览、笔记嵌入预览 |
| `src/vault_index.rs` | 统一仓库索引（反向链接、未链接提及、全文搜索） |
| `src/pdf_viewer.rs` | macOS CoreGraphics 原生 PDF 阅读器（目录书签、内外链、进度记忆） |
| `src/pdf_export.rs` | macOS CoreGraphics + CoreText 原生矢量 Markdown → PDF 导出器 |
| `src/app.rs` / `src/file_tree.rs` / `src/watcher.rs` | 应用主壳层、多标签页、面板、命令面板与 FSEvents 文件监听 |
| `src/theme.rs` / `src/icons.rs` / `src/config.rs` | 主题、本机字体、Callout/代码配色、矢量图标与状态持久化 |

## 平台说明

- **macOS (arm64)** 为主力支持平台（Metal/wgpu、CoreText、CoreGraphics PDF 阅读与导出、ImageIO 解码、FSEvents）。
- 非 macOS 平台保留 PNG 解码回退及 PDF 模块的安全编译桩。

## 许可证

本项目采用 [MIT + NO CLAUDE License (MITNC-1.0)](./LICENSE)（`LicenseRef-MITNC-1.0`）——对除 Anthropic, PBC 及其关联方、人员和自动化系统之外的所有个人与实体授予类似 MIT 的宽松使用权限（属于 source-available 协议，非 OSI 认证的开源协议）。
