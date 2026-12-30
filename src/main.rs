mod app;
mod clipboard;
mod code_highlight;
mod config;
mod document;
mod editor;
mod file_tree;
mod icons;
mod link_rewrite;
mod macos_ime;
mod macos_open;
mod macros;
mod math_renderer;
mod math_symbols;
mod media_renderer;
mod mermaid;
mod pdf_export;
mod pdf_viewer;
mod sample_vault;
mod theme;
mod vault_index;
mod watcher;

use std::path::PathBuf;
use std::time::Instant;

use app::ObsidianApp;
use config::AppConfig;

fn main() -> eframe::Result<()> {
    let launch_instant = Instant::now();
    let args: Vec<String> = std::env::args().collect();

    // Quick CLI self-test / benchmark mode (no window)
    if args.iter().any(|a| a == "--bench") {
        run_headless_benchmark(launch_instant);
        return Ok(());
    }

    // Install macOS NSApplicationDelegate open-URL handlers before eframe/winit
    // creates the event loop and calls setDelegate:/finishLaunching.
    macos_open::install();
    macos_ime::install();

    let (cli_vaults, cli_files) = app::classify_cli_args(&args[1..]);
    let mut cli_vault_iter = cli_vaults.into_iter();
    let cli_vault = cli_vault_iter.next();
    let cli_extra_vaults: Vec<PathBuf> = cli_vault_iter.collect();
    let cfg = AppConfig::load();
    let initial_vaults = app::resolve_initial_vaults(cli_vault.clone(), &cfg);
    let root_title = initial_vaults
        .first()
        .map(|p| app::vault_window_title(p))
        .unwrap_or_else(|| "Obsidian-RS".to_string());

    let viewport = egui::ViewportBuilder::default()
        .with_title(root_title)
        .with_inner_size([cfg.window_width.max(960.0), cfg.window_height.max(620.0)])
        .with_min_inner_size([760.0, 500.0]);

    let native_options = eframe::NativeOptions {
        viewport,
        ..Default::default()
    };

    eframe::run_native(
        "Obsidian-RS",
        native_options,
        Box::new(move |cc| {
            Ok(Box::new(ObsidianApp::new(
                cc,
                cli_vault,
                cli_extra_vaults,
                cli_files,
                launch_instant,
            )))
        }),
    )
}

fn run_headless_benchmark(launch_instant: Instant) {
    use document::Document;
    use macros::{MacroRegistry, DEFAULT_MACROS_TEX};
    use ratex_layout::{layout, to_display_list, validate_layout, LayoutOptions};
    use ratex_parser::parse;
    use ratex_render::{render_to_png, RenderOptions};
    use ratex_types::{Color, MathStyle};

    let init_ms = launch_instant.elapsed().as_secs_f32() * 1000.0;

    // 1. Macro expansion benchmark
    let mut reg = MacroRegistry::new();
    reg.load_tex_str(DEFAULT_MACROS_TEX);
    let t_macro = Instant::now();
    let expr = r"\hat{\theta} = \argmax_{\theta \in \R^d} \E\left[\norm{\theta - x}^2\right] + \inner{u}{v}";
    let expanded = reg.expand_formula(expr);
    let macro_us = t_macro.elapsed().as_secs_f32() * 1000.0;

    // 2. LaTeX render benchmark (aligned, cases, matrix, custom macro)
    let samples = [
        ("inline", expanded.as_str(), false),
        (
            "aligned",
            r"\begin{aligned} \nabla \cdot \mathbf{E} &= \frac{\rho}{\varepsilon_0} \\ \nabla \times \mathbf{B} &= \mu_0 \mathbf{J} \end{aligned}",
            true,
        ),
        (
            "cases",
            r"f(x) = \begin{cases} \frac{\sin x}{x}, & x \neq 0 \\ 1, & x = 0 \end{cases}",
            true,
        ),
        (
            "matrix",
            r"A = \begin{pmatrix} \lambda_1 & 1 & 0 \\ 0 & \lambda_1 & 1 \\ 0 & 0 & \lambda_2 \end{pmatrix}",
            true,
        ),
    ];

    println!("=== Obsidian-RS Headless Benchmark ===");
    println!("Init time: {init_ms:.2} ms");
    println!("Macro expand ({} macros): {macro_us:.3} ms", reg.len());
    for (name, tex, display) in samples {
        let t0 = Instant::now();
        let nodes = parse(tex).expect("parse ok");
        let opts = LayoutOptions::default()
            .with_style(if display {
                MathStyle::Display
            } else {
                MathStyle::Text
            })
            .with_color(Color::new(0.9, 0.91, 0.94, 1.0));
        let lbox = layout(&nodes, &opts);
        validate_layout(&lbox).expect("layout valid");
        let dlist = to_display_list(&lbox);
        let png = render_to_png(
            &dlist,
            &RenderOptions {
                font_size: 18.0,
                padding: if display { 6.0 } else { 2.0 },
                background_color: Color::new(0.0, 0.0, 0.0, 0.0),
                font_dir: String::new(),
                device_pixel_ratio: 2.0,
            },
        )
        .expect("render ok");
        let ms = t0.elapsed().as_secs_f32() * 1000.0;
        println!("Math [{name}]: {ms:.2} ms ({} bytes PNG)", png.len());
    }

    // 3. Incremental document parsing benchmark (2,000 paragraphs)
    let mut big = String::new();
    for i in 0..2000 {
        big.push_str(&format!(
            "## Section {i}\n\n这是一个包含行内公式 $x_{i}^2 + y_{i}^2 = r^2$ 的中文段落。\n\n"
        ));
    }
    let t_full = Instant::now();
    let mut doc = Document::new(&big);
    let full_ms = t_full.elapsed().as_secs_f32() * 1000.0;
    let total_blocks = doc.blocks.len();

    let mid = doc.rope.line_to_byte(doc.len_lines() / 2);
    doc.set_cursor(mid, false);
    let t_inc = Instant::now();
    doc.insert_text("增量编辑测试 ");
    let inc_ms = t_inc.elapsed().as_secs_f32() * 1000.0;
    println!(
        "Full parse ({total_blocks} blocks, {} lines): {full_ms:.2} ms",
        doc.len_lines()
    );
    println!(
        "Incremental edit ({}/{} blocks reparsed): {inc_ms:.3} ms",
        doc.last_reparsed_blocks,
        doc.blocks.len()
    );
}
