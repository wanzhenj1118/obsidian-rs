use std::collections::{HashMap, HashSet};

use egui::{
    Align2, Color32, CornerRadius, FontId, Painter, Pos2, Rect, Shape, Stroke, StrokeKind, Vec2,
};

use crate::theme::ThemePalette;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NodeShape {
    Rect,
    Rounded,
    Stadium,
    Subroutine,
    Cylinder,
    Circle,
    Diamond,
    Hexagon,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EdgeStyle {
    Solid,
    Dotted,
    Thick,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DiagramKind {
    Flowchart,
    Sequence,
    State,
    Unsupported,
}

#[derive(Debug, Clone)]
pub enum DiagramPrimitive {
    FilledRect {
        rect: Rect,
        radius: f32,
        fill: Color32,
        stroke: Option<(Color32, f32)>,
        dashed: bool,
    },
    FilledPolygon {
        points: Vec<Pos2>,
        fill: Color32,
        stroke: Color32,
        stroke_w: f32,
    },
    FilledCircle {
        center: Pos2,
        radius: f32,
        fill: Color32,
        stroke: Option<(Color32, f32)>,
    },
    Polyline {
        points: Vec<Pos2>,
        color: Color32,
        width: f32,
        dashed: bool,
    },
    Line {
        a: Pos2,
        b: Pos2,
        color: Color32,
        width: f32,
        dashed: bool,
    },
    Text {
        pos: Pos2,
        text: String,
        size: f32,
        color: Color32,
        bold: bool,
        centered: bool,
    },
}

#[derive(Debug, Clone)]
pub struct DiagramLayout {
    pub kind: DiagramKind,
    pub width: f32,
    pub height: f32,
    pub primitives: Vec<DiagramPrimitive>,
    pub error: Option<String>,
}

/// Detect whether a fenced code block language tag represents a Mermaid diagram.
pub fn is_mermaid_lang(lang: &str) -> bool {
    let first = lang
        .split(|c: char| c.is_whitespace() || c == '{' || c == ',')
        .next()
        .unwrap_or("")
        .trim();
    first.eq_ignore_ascii_case("mermaid")
}

/// Parse and lay out a Mermaid source snippet into theme-colored vector primitives.
/// The same `DiagramLayout` powers both the egui Live Preview canvas and native PDF vector export.
pub fn layout_mermaid(src: &str, max_width: f32, palette: &ThemePalette) -> DiagramLayout {
    let first_line = src
        .lines()
        .map(str::trim)
        .find(|l| !l.is_empty() && !l.starts_with("%%"))
        .unwrap_or("");
    let lower = first_line.to_ascii_lowercase();

    if lower.starts_with("flowchart") || lower.starts_with("graph") {
        layout_flowchart(src, first_line, max_width, palette)
    } else if lower.starts_with("sequencediagram") {
        layout_sequence(src, max_width, palette)
    } else if lower.starts_with("statediagram") {
        layout_state_diagram(src, max_width, palette)
    } else {
        let label = if first_line.is_empty() {
            "空白 Mermaid 图表".to_string()
        } else {
            format!("暂不支持的 Mermaid 图表类型: {first_line}")
        };
        DiagramLayout {
            kind: DiagramKind::Unsupported,
            width: max_width.clamp(220.0, 420.0),
            height: 64.0,
            primitives: Vec::new(),
            error: Some(label),
        }
    }
}

/// Render a laid-out Mermaid diagram onto an `egui::Painter` at `origin`, scaled to fit `max_width` if needed.
pub fn paint_diagram_egui(
    painter: &Painter,
    layout: &DiagramLayout,
    origin: Pos2,
    max_width: f32,
) -> Vec2 {
    let scale = if layout.width > max_width && layout.width > 1.0 {
        (max_width / layout.width).clamp(0.45, 1.0)
    } else {
        1.0
    };
    let draw_w = layout.width * scale;
    let draw_h = layout.height * scale;
    let tx = |p: Pos2| Pos2::new(origin.x + p.x * scale, origin.y + p.y * scale);
    let tr = |r: Rect| Rect::from_min_max(tx(r.min), tx(r.max));

    for prim in &layout.primitives {
        match prim {
            DiagramPrimitive::FilledRect {
                rect,
                radius,
                fill,
                stroke,
                dashed,
            } => {
                let r = tr(*rect);
                let cr = CornerRadius::same((*radius * scale).round().clamp(0.0, 255.0) as u8);
                if *fill != Color32::TRANSPARENT {
                    painter.rect_filled(r, cr, *fill);
                }
                if let Some((sc, sw)) = stroke {
                    if *dashed {
                        paint_dashed_rect(painter, r, *sc, (*sw * scale).max(0.8));
                    } else {
                        painter.rect_stroke(
                            r,
                            cr,
                            Stroke::new((*sw * scale).max(0.8), *sc),
                            StrokeKind::Inside,
                        );
                    }
                }
            }
            DiagramPrimitive::FilledPolygon {
                points,
                fill,
                stroke,
                stroke_w,
            } => {
                let pts: Vec<Pos2> = points.iter().map(|&p| tx(p)).collect();
                if *fill != Color32::TRANSPARENT {
                    painter.add(Shape::convex_polygon(pts.clone(), *fill, Stroke::NONE));
                }
                if *stroke != Color32::TRANSPARENT && *stroke_w > 0.0 {
                    painter.add(Shape::closed_line(
                        pts,
                        Stroke::new((*stroke_w * scale).max(0.8), *stroke),
                    ));
                }
            }
            DiagramPrimitive::FilledCircle {
                center,
                radius,
                fill,
                stroke,
            } => {
                let c = tx(*center);
                let rad = (*radius * scale).max(1.0);
                if *fill != Color32::TRANSPARENT {
                    painter.circle_filled(c, rad, *fill);
                }
                if let Some((sc, sw)) = stroke {
                    painter.circle_stroke(c, rad, Stroke::new((*sw * scale).max(0.8), *sc));
                }
            }
            DiagramPrimitive::Polyline {
                points,
                color,
                width,
                dashed,
            } => {
                if points.len() < 2 {
                    continue;
                }
                let sw = (*width * scale).max(0.9);
                for win in points.windows(2) {
                    let a = tx(win[0]);
                    let b = tx(win[1]);
                    if *dashed {
                        paint_dashed_line(painter, a, b, *color, sw);
                    } else {
                        painter.line_segment([a, b], Stroke::new(sw, *color));
                    }
                }
            }
            DiagramPrimitive::Line {
                a,
                b,
                color,
                width,
                dashed,
            } => {
                let pa = tx(*a);
                let pb = tx(*b);
                let sw = (*width * scale).max(0.9);
                if *dashed {
                    paint_dashed_line(painter, pa, pb, *color, sw);
                } else {
                    painter.line_segment([pa, pb], Stroke::new(sw, *color));
                }
            }
            DiagramPrimitive::Text {
                pos,
                text,
                size,
                color,
                bold,
                centered,
            } => {
                let align = if *centered {
                    Align2::CENTER_CENTER
                } else {
                    Align2::LEFT_CENTER
                };
                let fid = FontId::proportional((*size * scale).max(7.5));
                let p = tx(*pos);
                painter.text(p, align, text, fid.clone(), *color);
                if *bold {
                    painter.text(Pos2::new(p.x + 0.35, p.y), align, text, fid, *color);
                }
            }
        }
    }

    Vec2::new(draw_w, draw_h)
}

fn paint_dashed_line(painter: &Painter, a: Pos2, b: Pos2, color: Color32, width: f32) {
    let diff = b - a;
    let len = diff.length();
    if len < 0.5 {
        return;
    }
    let dir = diff / len;
    let dash = 5.0;
    let gap = 3.5;
    let mut t = 0.0;
    while t < len {
        let t_end = (t + dash).min(len);
        painter.line_segment([a + dir * t, a + dir * t_end], Stroke::new(width, color));
        t += dash + gap;
    }
}

fn paint_dashed_rect(painter: &Painter, r: Rect, color: Color32, width: f32) {
    paint_dashed_line(painter, r.left_top(), r.right_top(), color, width);
    paint_dashed_line(painter, r.right_top(), r.right_bottom(), color, width);
    paint_dashed_line(painter, r.right_bottom(), r.left_bottom(), color, width);
    paint_dashed_line(painter, r.left_bottom(), r.left_top(), color, width);
}

// ============================================================================
// Flowchart / Graph parser & layered vector layout
// ============================================================================

#[derive(Debug, Clone)]
struct FlowNode {
    label: String,
    shape: NodeShape,
    subgraph: Option<usize>,
    fill_override: Option<Color32>,
    stroke_override: Option<Color32>,
}

#[derive(Debug, Clone)]
struct FlowEdge {
    from: String,
    to: String,
    label: String,
    style: EdgeStyle,
    arrow_end: bool,
    arrow_start: bool,
}

#[derive(Debug, Clone)]
struct SubgraphDef {
    title: String,
    members: Vec<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FlowDir {
    TB,
    BT,
    LR,
    RL,
}

fn visual_text_width(s: &str, font_size: f32) -> f32 {
    let mut w = 0.0f32;
    for ch in s.chars() {
        if ch.is_ascii() {
            w += font_size * 0.57;
        } else {
            w += font_size * 1.02;
        }
    }
    w
}

fn wrap_label_lines(label: &str) -> Vec<String> {
    let normalized = label
        .replace("<br/>", "\n")
        .replace("<br />", "\n")
        .replace("<br>", "\n")
        .replace("\\n", "\n");
    let lines: Vec<String> = normalized
        .split('\n')
        .map(|l| l.trim().to_string())
        .collect();
    if lines.is_empty() {
        vec![String::new()]
    } else {
        lines
    }
}

fn parse_node_token(raw: &str) -> (String, Option<(String, NodeShape)>) {
    let s = raw.trim();
    if s.is_empty() {
        return (String::new(), None);
    }
    // Strip trailing `:::className` if present (ignore class styling safely here)
    let s = s.split(":::").next().unwrap_or(s).trim();

    // Order matters: check multi-char delimiters first
    let patterns: &[(&str, &str, NodeShape)] = &[
        ("([", "])", NodeShape::Stadium),
        ("[[", "]]", NodeShape::Subroutine),
        ("[(", ")]", NodeShape::Cylinder),
        ("((", "))", NodeShape::Circle),
        ("{{", "}}", NodeShape::Hexagon),
        ("[", "]", NodeShape::Rect),
        ("(", ")", NodeShape::Rounded),
        ("{", "}", NodeShape::Diamond),
        (">", "]", NodeShape::Rect),
    ];

    for &(open, close, shape) in patterns {
        if let Some(open_idx) = s.find(open) {
            let id = s[..open_idx].trim();
            if !id.is_empty() && s.ends_with(close) && s.len() >= open_idx + open.len() + close.len() {
                let inner = &s[open_idx + open.len()..s.len() - close.len()];
                let clean = inner.trim().trim_matches('"').to_string();
                return (id.to_string(), Some((clean, shape)));
            }
        }
    }

    (s.to_string(), None)
}

fn upsert_node(
    nodes: &mut HashMap<String, FlowNode>,
    order: &mut Vec<String>,
    subgraphs: &mut [SubgraphDef],
    current_sg: Option<usize>,
    raw: &str,
) -> Option<String> {
    let (id, spec) = parse_node_token(raw);
    if id.is_empty() {
        return None;
    }
    if let Some(entry) = nodes.get_mut(&id) {
        if let Some((label, shape)) = spec {
            if !label.is_empty() {
                entry.label = label;
            }
            entry.shape = shape;
        }
        if entry.subgraph.is_none() {
            if let Some(sg_idx) = current_sg {
                entry.subgraph = Some(sg_idx);
                subgraphs[sg_idx].members.push(id.clone());
            }
        }
    } else {
        let (label, shape) = spec.unwrap_or_else(|| (id.clone(), NodeShape::Rect));
        nodes.insert(
            id.clone(),
            FlowNode {
                label,
                shape,
                subgraph: current_sg,
                fill_override: None,
                stroke_override: None,
            },
        );
        order.push(id.clone());
        if let Some(sg_idx) = current_sg {
            subgraphs[sg_idx].members.push(id.clone());
        }
    }
    Some(id)
}

struct ParsedArrow {
    start: usize,
    end: usize,
    label: String,
    style: EdgeStyle,
    arrow_end: bool,
    arrow_start: bool,
}

fn find_next_arrow(line: &str, from: usize) -> Option<ParsedArrow> {
    let bytes = line.as_bytes();
    let n = bytes.len();
    let mut i = from;
    let mut bracket_depth = 0i32;
    let mut paren_depth = 0i32;
    let mut brace_depth = 0i32;
    let mut in_quote = false;

    while i < n {
        let b = bytes[i];
        if b == b'"' {
            in_quote = !in_quote;
            i += 1;
            continue;
        }
        if in_quote {
            i += 1;
            continue;
        }
        match b {
            b'[' => { bracket_depth += 1; i += 1; continue; }
            b']' => { bracket_depth = (bracket_depth - 1).max(0); i += 1; continue; }
            b'(' => { paren_depth += 1; i += 1; continue; }
            b')' => { paren_depth = (paren_depth - 1).max(0); i += 1; continue; }
            b'{' => { brace_depth += 1; i += 1; continue; }
            b'}' => { brace_depth = (brace_depth - 1).max(0); i += 1; continue; }
            _ => {}
        }
        if bracket_depth > 0 || paren_depth > 0 || brace_depth > 0 {
            i += 1;
            continue;
        }

        // Labeled arrows: `-- text -->`, `-. text .->`, `== text ==>`
        if i + 2 < n && &bytes[i..i + 2] == b"--" && bytes[i + 2] == b' ' {
            if let Some(rel) = line[i + 3..].find("-->") {
                let lbl = line[i + 3..i + 3 + rel].trim().to_string();
                return Some(ParsedArrow {
                    start: i,
                    end: i + 3 + rel + 3,
                    label: lbl,
                    style: EdgeStyle::Solid,
                    arrow_end: true,
                    arrow_start: false,
                });
            }
            if let Some(rel) = line[i + 3..].find("---") {
                let lbl = line[i + 3..i + 3 + rel].trim().to_string();
                return Some(ParsedArrow {
                    start: i,
                    end: i + 3 + rel + 3,
                    label: lbl,
                    style: EdgeStyle::Solid,
                    arrow_end: false,
                    arrow_start: false,
                });
            }
        }
        if i + 2 < n && &bytes[i..i + 2] == b"-." && bytes[i + 2] == b' ' {
            if let Some(rel) = line[i + 3..].find(".->") {
                let lbl = line[i + 3..i + 3 + rel].trim().to_string();
                return Some(ParsedArrow {
                    start: i,
                    end: i + 3 + rel + 3,
                    label: lbl,
                    style: EdgeStyle::Dotted,
                    arrow_end: true,
                    arrow_start: false,
                });
            }
        }
        if i + 2 < n && &bytes[i..i + 2] == b"==" && bytes[i + 2] == b' ' {
            if let Some(rel) = line[i + 3..].find("==>") {
                let lbl = line[i + 3..i + 3 + rel].trim().to_string();
                return Some(ParsedArrow {
                    start: i,
                    end: i + 3 + rel + 3,
                    label: lbl,
                    style: EdgeStyle::Thick,
                    arrow_end: true,
                    arrow_start: false,
                });
            }
        }

        // Direct arrows (longest first)
        let candidates: &[(&str, EdgeStyle, bool, bool)] = &[
            ("<-->", EdgeStyle::Solid, true, true),
            ("-.->", EdgeStyle::Dotted, true, false),
            ("-.-", EdgeStyle::Dotted, false, false),
            ("==>", EdgeStyle::Thick, true, false),
            ("===", EdgeStyle::Thick, false, false),
            ("-->", EdgeStyle::Solid, true, false),
            ("---", EdgeStyle::Solid, false, false),
            ("->", EdgeStyle::Solid, true, false),
        ];
        for &(tok, style, arrow_end, arrow_start) in candidates {
            if line[i..].starts_with(tok) {
                let mut end = i + tok.len();
                let mut label = String::new();
                // Optional `|label|` right after arrow
                let rest = line[end..].trim_start();
                let ws_skip = line[end..].len() - rest.len();
                if rest.starts_with('|') {
                    if let Some(close_pipe) = rest[1..].find('|') {
                        label = rest[1..1 + close_pipe].trim().to_string();
                        end += ws_skip + 1 + close_pipe + 1;
                    }
                }
                return Some(ParsedArrow {
                    start: i,
                    end,
                    label,
                    style,
                    arrow_end,
                    arrow_start,
                });
            }
        }

        i += line[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
    }
    None
}

fn parse_css_hex_color(s: &str) -> Option<Color32> {
    let hex = s.trim().trim_start_matches('#');
    if hex.len() == 6 {
        let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
        let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
        let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
        Some(Color32::from_rgb(r, g, b))
    } else if hex.len() == 3 {
        let r = u8::from_str_radix(&hex[0..1], 16).ok()? * 17;
        let g = u8::from_str_radix(&hex[1..2], 16).ok()? * 17;
        let b = u8::from_str_radix(&hex[2..3], 16).ok()? * 17;
        Some(Color32::from_rgb(r, g, b))
    } else {
        None
    }
}

fn layout_flowchart(
    src: &str,
    header_line: &str,
    _max_width: f32,
    palette: &ThemePalette,
) -> DiagramLayout {
    let dir_token = header_line
        .split_whitespace()
        .nth(1)
        .unwrap_or("TD")
        .to_ascii_uppercase();
    let dir = match dir_token.as_str() {
        "LR" => FlowDir::LR,
        "RL" => FlowDir::RL,
        "BT" => FlowDir::BT,
        _ => FlowDir::TB,
    };

    let mut nodes: HashMap<String, FlowNode> = HashMap::new();
    let mut order: Vec<String> = Vec::new();
    let mut edges: Vec<FlowEdge> = Vec::new();
    let mut subgraphs: Vec<SubgraphDef> = Vec::new();
    let mut sg_stack: Vec<usize> = Vec::new();
    let mut style_stmts: Vec<(String, Option<Color32>, Option<Color32>)> = Vec::new();
    let mut started = false;

    for raw_line in src.lines() {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        if !started {
            started = true;
            continue;
        }

        // Handle semicolon-separated statements on a single line
        for stmt in line.split(';').map(str::trim).filter(|s| !s.is_empty()) {
            let low = stmt.to_ascii_lowercase();
            if low.starts_with("subgraph ") {
                let rest = stmt["subgraph ".len()..].trim();
                let title = if let Some(b_start) = rest.find('[') {
                    if rest.ends_with(']') {
                        rest[b_start + 1..rest.len() - 1].trim().trim_matches('"').to_string()
                    } else {
                        rest.trim_matches('"').to_string()
                    }
                } else {
                    rest.trim_matches('"').to_string()
                };
                let idx = subgraphs.len();
                subgraphs.push(SubgraphDef {
                    title,
                    members: Vec::new(),
                });
                sg_stack.push(idx);
                continue;
            }
            if low == "end" {
                sg_stack.pop();
                continue;
            }
            if low.starts_with("style ") {
                let parts: Vec<&str> = stmt.splitn(3, char::is_whitespace).collect();
                if parts.len() == 3 {
                    let target = parts[1].trim().to_string();
                    let mut fill = None;
                    let mut stroke = None;
                    for kv in parts[2].split(',') {
                        if let Some((k, v)) = kv.split_once(':') {
                            match k.trim().to_ascii_lowercase().as_str() {
                                "fill" => fill = parse_css_hex_color(v),
                                "stroke" => stroke = parse_css_hex_color(v),
                                _ => {}
                            }
                        }
                    }
                    style_stmts.push((target, fill, stroke));
                }
                continue;
            }
            if low.starts_with("classdef ")
                || low.starts_with("class ")
                || low.starts_with("click ")
                || low.starts_with("linkstyle ")
                || low.starts_with("direction ")
            {
                continue;
            }

            let cur_sg = sg_stack.last().copied();
            // Split chained edges: `A --> B --> C`
            let mut segments: Vec<String> = Vec::new();
            let mut arrows: Vec<ParsedArrow> = Vec::new();
            let mut cursor = 0usize;
            while let Some(arr) = find_next_arrow(stmt, cursor) {
                segments.push(stmt[cursor..arr.start].trim().to_string());
                cursor = arr.end;
                arrows.push(arr);
            }
            segments.push(stmt[cursor..].trim().to_string());

            if arrows.is_empty() {
                upsert_node(&mut nodes, &mut order, &mut subgraphs, cur_sg, &segments[0]);
            } else {
                for idx in 0..arrows.len() {
                    let lhs_ids: Vec<String> = segments[idx]
                        .split('&')
                        .filter_map(|part| {
                            upsert_node(&mut nodes, &mut order, &mut subgraphs, cur_sg, part)
                        })
                        .collect();
                    let rhs_ids: Vec<String> = segments[idx + 1]
                        .split('&')
                        .filter_map(|part| {
                            upsert_node(&mut nodes, &mut order, &mut subgraphs, cur_sg, part)
                        })
                        .collect();
                    let arr = &arrows[idx];
                    for u in &lhs_ids {
                        for v in &rhs_ids {
                            edges.push(FlowEdge {
                                from: u.clone(),
                                to: v.clone(),
                                label: arr.label.clone(),
                                style: arr.style,
                                arrow_end: arr.arrow_end,
                                arrow_start: arr.arrow_start,
                            });
                        }
                    }
                }
            }
        }
    }

    for (id, fill, stroke) in style_stmts {
        if let Some(node) = nodes.get_mut(&id) {
            if fill.is_some() {
                node.fill_override = fill;
            }
            if stroke.is_some() {
                node.stroke_override = stroke;
            }
        }
    }

    if order.is_empty() {
        return DiagramLayout {
            kind: DiagramKind::Flowchart,
            width: 240.0,
            height: 54.0,
            primitives: Vec::new(),
            error: Some("Mermaid 流程图为空".to_string()),
        };
    }

    let horizontal = matches!(dir, FlowDir::LR | FlowDir::RL);
    let reverse = matches!(dir, FlowDir::BT | FlowDir::RL);

    // Measure every node box
    let font_size = 12.5;
    let mut node_sizes: HashMap<String, Vec2> = HashMap::new();
    for id in &order {
        let node = &nodes[id];
        let lines = wrap_label_lines(&node.label);
        let text_w = lines
            .iter()
            .map(|l| visual_text_width(l, font_size))
            .fold(28.0f32, f32::max);
        let text_h = (lines.len() as f32) * (font_size * 1.38);
        let sz = match node.shape {
            NodeShape::Diamond => {
                let w = (text_w * 1.45 + 32.0).max(78.0);
                let h = (text_h * 1.65 + 24.0).max(52.0);
                Vec2::new(w, h)
            }
            NodeShape::Circle => {
                let d = text_w.max(text_h) + 26.0;
                let d = d.max(46.0);
                Vec2::new(d, d)
            }
            NodeShape::Cylinder => Vec2::new((text_w + 34.0).max(72.0), (text_h + 26.0).max(46.0)),
            NodeShape::Subroutine | NodeShape::Hexagon => {
                Vec2::new((text_w + 38.0).max(76.0), (text_h + 20.0).max(38.0))
            }
            _ => Vec2::new((text_w + 28.0).max(66.0), (text_h + 18.0).max(36.0)),
        };
        node_sizes.insert(id.clone(), sz);
    }

    // Cycle-safe rank assignment (longest path on DAG after ignoring DFS back-edges)
    let mut adj: HashMap<String, Vec<String>> = HashMap::new();
    for e in &edges {
        if e.from != e.to {
            adj.entry(e.from.clone()).or_default().push(e.to.clone());
        }
    }
    let mut color: HashMap<String, u8> = HashMap::new();
    let mut dag_edges: Vec<(String, String)> = Vec::new();
    fn dfs_cycle(
        u: &str,
        adj: &HashMap<String, Vec<String>>,
        color: &mut HashMap<String, u8>,
        dag: &mut Vec<(String, String)>,
    ) {
        color.insert(u.to_string(), 1);
        if let Some(nbrs) = adj.get(u) {
            for v in nbrs {
                match color.get(v).copied().unwrap_or(0) {
                    0 => {
                        dag.push((u.to_string(), v.to_string()));
                        dfs_cycle(v, adj, color, dag);
                    }
                    2 => dag.push((u.to_string(), v.to_string())),
                    _ => {} // back-edge ignored for ranking
                }
            }
        }
        color.insert(u.to_string(), 2);
    }
    for id in &order {
        if color.get(id).copied().unwrap_or(0) == 0 {
            dfs_cycle(id, &adj, &mut color, &mut dag_edges);
        }
    }

    let mut rank: HashMap<String, usize> = order.iter().map(|id| (id.clone(), 0)).collect();
    for _ in 0..order.len().max(1) {
        let mut changed = false;
        for (u, v) in &dag_edges {
            let ru = rank[u];
            if rank[v] < ru + 1 {
                rank.insert(v.clone(), ru + 1);
                changed = true;
            }
        }
        if !changed {
            break;
        }
    }
    let max_rank = rank.values().copied().max().unwrap_or(0);
    if reverse {
        for r in rank.values_mut() {
            *r = max_rank - *r;
        }
    }

    // Group into layers preserving declaration order, then 2 barycenter passes to cut crossings
    let mut layers: Vec<Vec<String>> = vec![Vec::new(); max_rank + 1];
    for id in &order {
        layers[rank[id]].push(id.clone());
    }
    let mut preds: HashMap<String, Vec<String>> = HashMap::new();
    for (u, v) in &dag_edges {
        preds.entry(v.clone()).or_default().push(u.clone());
    }
    for _ in 0..2 {
        for l in 1..layers.len() {
            let prev_pos: HashMap<String, f32> = layers[l - 1]
                .iter()
                .enumerate()
                .map(|(i, id)| (id.clone(), i as f32))
                .collect();
            let orig_idx: HashMap<String, usize> = layers[l]
                .iter()
                .enumerate()
                .map(|(i, id)| (id.clone(), i))
                .collect();
            layers[l].sort_by(|a, b| {
                let bary = |id: &str| -> f32 {
                    let Some(ps) = preds.get(id) else {
                        return orig_idx[id] as f32;
                    };
                    let vals: Vec<f32> = ps
                        .iter()
                        .filter_map(|p| prev_pos.get(p).copied())
                        .collect();
                    if vals.is_empty() {
                        orig_idx[id] as f32
                    } else {
                        vals.iter().sum::<f32>() / vals.len() as f32
                    }
                };
                bary(a)
                    .partial_cmp(&bary(b))
                    .unwrap_or(std::cmp::Ordering::Equal)
            });
        }
    }

    // Compute coordinates per layer
    let layer_gap = if horizontal { 64.0 } else { 52.0 };
    let sibling_gap = if horizontal { 28.0 } else { 32.0 };
    let pad = 26.0;

    let mut layer_primary_sizes: Vec<f32> = Vec::with_capacity(layers.len());
    let mut layer_cross_sizes: Vec<f32> = Vec::with_capacity(layers.len());
    for layer in &layers {
        let mut p_max = 0.0f32;
        let mut c_sum = 0.0f32;
        for (idx, id) in layer.iter().enumerate() {
            let sz = node_sizes[id];
            if horizontal {
                p_max = p_max.max(sz.x);
                c_sum += sz.y;
            } else {
                p_max = p_max.max(sz.y);
                c_sum += sz.x;
            }
            if idx + 1 < layer.len() {
                c_sum += sibling_gap;
            }
        }
        layer_primary_sizes.push(p_max);
        layer_cross_sizes.push(c_sum);
    }

    let max_cross = layer_cross_sizes.iter().copied().fold(0.0f32, f32::max);
    let mut rects: HashMap<String, Rect> = HashMap::new();
    let mut primary_pos = pad;
    for (li, layer) in layers.iter().enumerate() {
        let p_size = layer_primary_sizes[li];
        let mut cross_pos = pad + (max_cross - layer_cross_sizes[li]) * 0.5;
        for id in layer {
            let sz = node_sizes[id];
            let center = if horizontal {
                Pos2::new(primary_pos + p_size * 0.5, cross_pos + sz.y * 0.5)
            } else {
                Pos2::new(cross_pos + sz.x * 0.5, primary_pos + p_size * 0.5)
            };
            rects.insert(id.clone(), Rect::from_center_size(center, sz));
            cross_pos += if horizontal { sz.y } else { sz.x } + sibling_gap;
        }
        primary_pos += p_size + layer_gap;
    }

    let mut total_w = if horizontal {
        primary_pos - layer_gap + pad
    } else {
        max_cross + pad * 2.0
    };
    let mut total_h = if horizontal {
        max_cross + pad * 2.0
    } else {
        primary_pos - layer_gap + pad
    };

    let mut primitives = Vec::new();

    // 1. Subgraph containers behind edges & nodes
    let sg_fill = if palette.dark {
        Color32::from_rgba_unmultiplied(0xFF, 0xFF, 0xFF, 9)
    } else {
        Color32::from_rgba_unmultiplied(0x00, 0x00, 0x00, 8)
    };
    let sg_stroke = palette.border_strong;
    for sg in &subgraphs {
        let mut min_x = f32::INFINITY;
        let mut min_y = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut max_y = f32::NEG_INFINITY;
        for m in &sg.members {
            if let Some(r) = rects.get(m) {
                min_x = min_x.min(r.left());
                min_y = min_y.min(r.top());
                max_x = max_x.max(r.right());
                max_y = max_y.max(r.bottom());
            }
        }
        if min_x.is_finite() {
            let sg_rect = Rect::from_min_max(
                Pos2::new(min_x - 14.0, min_y - 26.0),
                Pos2::new(max_x + 14.0, max_y + 14.0),
            );
            total_w = total_w.max(sg_rect.right() + 14.0);
            total_h = total_h.max(sg_rect.bottom() + 14.0);
            primitives.push(DiagramPrimitive::FilledRect {
                rect: sg_rect,
                radius: 8.0,
                fill: sg_fill,
                stroke: Some((sg_stroke, 1.0)),
                dashed: true,
            });
            primitives.push(DiagramPrimitive::Text {
                pos: Pos2::new(sg_rect.left() + 10.0, sg_rect.top() + 12.0),
                text: sg.title.clone(),
                size: 11.0,
                color: palette.text_secondary,
                bold: true,
                centered: false,
            });
        }
    }

    // 2. Edges & arrowheads
    let edge_color = palette.text_secondary;
    let label_bg = palette.bg_elevated;
    for e in &edges {
        let (Some(&r_from), Some(&r_to)) = (rects.get(&e.from), rects.get(&e.to)) else {
            continue;
        };
        let stroke_w = match e.style {
            EdgeStyle::Thick => 2.2,
            _ => 1.35,
        };
        let dashed = e.style == EdgeStyle::Dotted;

        let (pts, label_pos) = if e.from == e.to {
            // Self-loop on right side
            let sx = r_from.right();
            let sy = r_from.center().y;
            let loop_pts = vec![
                Pos2::new(sx, sy - 6.0),
                Pos2::new(sx + 26.0, sy - 14.0),
                Pos2::new(sx + 26.0, sy + 14.0),
                Pos2::new(sx, sy + 6.0),
            ];
            total_w = total_w.max(sx + 44.0);
            (loop_pts, Pos2::new(sx + 34.0, sy))
        } else {
            let (p0, p1) = anchor_pair(r_from, r_to, horizontal);
            let is_backward = if horizontal {
                (p1.x - p0.x).abs() < 4.0 || (r_to.center().x < r_from.center().x && !reverse)
            } else {
                (p1.y - p0.y).abs() < 4.0 || (r_to.center().y < r_from.center().y && !reverse)
            };
            if is_backward {
                // Arc around the side so backward edges stay legible
                let mid_offset = 28.0;
                if horizontal {
                    let y_arc = r_from.bottom().max(r_to.bottom()) + mid_offset;
                    total_h = total_h.max(y_arc + 18.0);
                    let pts = vec![
                        Pos2::new(r_from.center().x, r_from.bottom()),
                        Pos2::new(r_from.center().x, y_arc),
                        Pos2::new(r_to.center().x, y_arc),
                        Pos2::new(r_to.center().x, r_to.bottom()),
                    ];
                    let lp = Pos2::new((r_from.center().x + r_to.center().x) * 0.5, y_arc);
                    (pts, lp)
                } else {
                    let x_arc = r_from.right().max(r_to.right()) + mid_offset;
                    total_w = total_w.max(x_arc + 22.0);
                    let pts = vec![
                        Pos2::new(r_from.right(), r_from.center().y),
                        Pos2::new(x_arc, r_from.center().y),
                        Pos2::new(x_arc, r_to.center().y),
                        Pos2::new(r_to.right(), r_to.center().y),
                    ];
                    let lp = Pos2::new(x_arc, (r_from.center().y + r_to.center().y) * 0.5);
                    (pts, lp)
                }
            } else {
                // Smooth cubic Bezier polyline
                let pts = sample_edge_curve(p0, p1, horizontal);
                let mid = pts[pts.len() / 2];
                (pts, mid)
            }
        };

        primitives.push(DiagramPrimitive::Polyline {
            points: pts.clone(),
            color: edge_color,
            width: stroke_w,
            dashed,
        });
        if e.arrow_end && pts.len() >= 2 {
            let tip = pts[pts.len() - 1];
            let prev = pts[pts.len() - 2];
            primitives.push(arrowhead_primitive(prev, tip, edge_color, 7.5));
        }
        if e.arrow_start && pts.len() >= 2 {
            let tip = pts[0];
            let next = pts[1];
            primitives.push(arrowhead_primitive(next, tip, edge_color, 7.5));
        }
        if !e.label.is_empty() {
            let lw = visual_text_width(&e.label, 10.5) + 10.0;
            let lh = 16.5;
            let lr = Rect::from_center_size(label_pos, Vec2::new(lw, lh));
            primitives.push(DiagramPrimitive::FilledRect {
                rect: lr,
                radius: 4.0,
                fill: label_bg,
                stroke: Some((palette.border, 0.7)),
                dashed: false,
            });
            primitives.push(DiagramPrimitive::Text {
                pos: label_pos,
                text: e.label.clone(),
                size: 10.5,
                color: palette.text_primary,
                bold: false,
                centered: true,
            });
        }
    }

    // 3. Nodes & text labels
    let default_fill = if palette.dark {
        Color32::from_rgb(0x23, 0x29, 0x38)
    } else {
        Color32::from_rgb(0xEE, 0xF2, 0xFF)
    };
    let default_stroke = if palette.dark {
        Color32::from_rgb(0x6D, 0x82, 0xC4)
    } else {
        Color32::from_rgb(0x4F, 0x5D, 0xA8)
    };

    for id in &order {
        let node = &nodes[id];
        let r = rects[id];
        let fill = node.fill_override.unwrap_or(default_fill);
        let stroke = node.stroke_override.unwrap_or(default_stroke);
        let text_col = if node.fill_override.is_some_and(is_light_color) {
            Color32::from_rgb(0x1B, 0x1D, 0x22)
        } else if node.fill_override.is_some() {
            Color32::from_rgb(0xF5, 0xF7, 0xFA)
        } else {
            palette.text_primary
        };

        push_node_shape(&mut primitives, r, node.shape, fill, stroke);

        let lines = wrap_label_lines(&node.label);
        let lh = font_size * 1.32;
        let top_y = r.center().y - ((lines.len() as f32 - 1.0) * lh) * 0.5;
        for (idx, l) in lines.iter().enumerate() {
            primitives.push(DiagramPrimitive::Text {
                pos: Pos2::new(r.center().x, top_y + idx as f32 * lh),
                text: l.clone(),
                size: font_size,
                color: text_col,
                bold: false,
                centered: true,
            });
        }
    }

    // Shift left/top if any backward/subgraph element went negative
    let mut min_x = 0.0f32;
    let mut min_y = 0.0f32;
    for p in &primitives {
        match p {
            DiagramPrimitive::FilledRect { rect, .. } => {
                min_x = min_x.min(rect.left());
                min_y = min_y.min(rect.top());
            }
            DiagramPrimitive::FilledPolygon { points, .. }
            | DiagramPrimitive::Polyline { points, .. } => {
                for pt in points {
                    min_x = min_x.min(pt.x);
                    min_y = min_y.min(pt.y);
                }
            }
            _ => {}
        }
    }
    let dx = if min_x < 6.0 { 6.0 - min_x } else { 0.0 };
    let dy = if min_y < 6.0 { 6.0 - min_y } else { 0.0 };
    if dx > 0.0 || dy > 0.0 {
        shift_primitives(&mut primitives, Vec2::new(dx, dy));
        total_w += dx;
        total_h += dy;
    }

    DiagramLayout {
        kind: DiagramKind::Flowchart,
        width: total_w.max(120.0),
        height: total_h.max(60.0),
        primitives,
        error: None,
    }
}

fn push_node_shape(
    primitives: &mut Vec<DiagramPrimitive>,
    r: Rect,
    shape: NodeShape,
    fill: Color32,
    stroke: Color32,
) {
    match shape {
        NodeShape::Rect => primitives.push(DiagramPrimitive::FilledRect {
            rect: r,
            radius: 4.0,
            fill,
            stroke: Some((stroke, 1.3)),
            dashed: false,
        }),
        NodeShape::Rounded => primitives.push(DiagramPrimitive::FilledRect {
            rect: r,
            radius: 10.0,
            fill,
            stroke: Some((stroke, 1.3)),
            dashed: false,
        }),
        NodeShape::Stadium => primitives.push(DiagramPrimitive::FilledRect {
            rect: r,
            radius: r.height() * 0.5,
            fill,
            stroke: Some((stroke, 1.3)),
            dashed: false,
        }),
        NodeShape::Subroutine => {
            primitives.push(DiagramPrimitive::FilledRect {
                rect: r,
                radius: 3.0,
                fill,
                stroke: Some((stroke, 1.3)),
                dashed: false,
            });
            primitives.push(DiagramPrimitive::Line {
                a: Pos2::new(r.left() + 6.0, r.top()),
                b: Pos2::new(r.left() + 6.0, r.bottom()),
                color: stroke,
                width: 1.1,
                dashed: false,
            });
            primitives.push(DiagramPrimitive::Line {
                a: Pos2::new(r.right() - 6.0, r.top()),
                b: Pos2::new(r.right() - 6.0, r.bottom()),
                color: stroke,
                width: 1.1,
                dashed: false,
            });
        }
        NodeShape::Cylinder => {
            let cap = 7.0;
            let body = Rect::from_min_max(
                Pos2::new(r.left(), r.top() + cap * 0.5),
                Pos2::new(r.right(), r.bottom() - cap * 0.5),
            );
            primitives.push(DiagramPrimitive::FilledRect {
                rect: body,
                radius: 6.0,
                fill,
                stroke: Some((stroke, 1.3)),
                dashed: false,
            });
            primitives.push(DiagramPrimitive::Line {
                a: Pos2::new(r.left() + 4.0, r.top() + cap * 1.4),
                b: Pos2::new(r.right() - 4.0, r.top() + cap * 1.4),
                color: stroke,
                width: 1.0,
                dashed: false,
            });
        }
        NodeShape::Circle => primitives.push(DiagramPrimitive::FilledCircle {
            center: r.center(),
            radius: r.width().min(r.height()) * 0.5,
            fill,
            stroke: Some((stroke, 1.3)),
        }),
        NodeShape::Diamond => {
            let pts = vec![
                Pos2::new(r.center().x, r.top()),
                Pos2::new(r.right(), r.center().y),
                Pos2::new(r.center().x, r.bottom()),
                Pos2::new(r.left(), r.center().y),
            ];
            primitives.push(DiagramPrimitive::FilledPolygon {
                points: pts,
                fill,
                stroke,
                stroke_w: 1.3,
            });
        }
        NodeShape::Hexagon => {
            let inset = 12.0;
            let pts = vec![
                Pos2::new(r.left() + inset, r.top()),
                Pos2::new(r.right() - inset, r.top()),
                Pos2::new(r.right(), r.center().y),
                Pos2::new(r.right() - inset, r.bottom()),
                Pos2::new(r.left() + inset, r.bottom()),
                Pos2::new(r.left(), r.center().y),
            ];
            primitives.push(DiagramPrimitive::FilledPolygon {
                points: pts,
                fill,
                stroke,
                stroke_w: 1.3,
            });
        }
    }
}

fn anchor_pair(a: Rect, b: Rect, horizontal: bool) -> (Pos2, Pos2) {
    if horizontal {
        if b.center().x >= a.center().x {
            (
                Pos2::new(a.right(), a.center().y),
                Pos2::new(b.left(), b.center().y),
            )
        } else {
            (
                Pos2::new(a.left(), a.center().y),
                Pos2::new(b.right(), b.center().y),
            )
        }
    } else if b.center().y >= a.center().y {
        (
            Pos2::new(a.center().x, a.bottom()),
            Pos2::new(b.center().x, b.top()),
        )
    } else {
        (
            Pos2::new(a.center().x, a.top()),
            Pos2::new(b.center().x, b.bottom()),
        )
    }
}

fn sample_edge_curve(p0: Pos2, p3: Pos2, horizontal: bool) -> Vec<Pos2> {
    let (p1, p2) = if horizontal {
        let mid_x = (p0.x + p3.x) * 0.5;
        (Pos2::new(mid_x, p0.y), Pos2::new(mid_x, p3.y))
    } else {
        let mid_y = (p0.y + p3.y) * 0.5;
        (Pos2::new(p0.x, mid_y), Pos2::new(p3.x, mid_y))
    };
    let steps = 16;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let mt = 1.0 - t;
        let x = mt * mt * mt * p0.x
            + 3.0 * mt * mt * t * p1.x
            + 3.0 * mt * t * t * p2.x
            + t * t * t * p3.x;
        let y = mt * mt * mt * p0.y
            + 3.0 * mt * mt * t * p1.y
            + 3.0 * mt * t * t * p2.y
            + t * t * t * p3.y;
        pts.push(Pos2::new(x, y));
    }
    pts
}

fn arrowhead_primitive(from: Pos2, tip: Pos2, color: Color32, size: f32) -> DiagramPrimitive {
    let diff = tip - from;
    let len = diff.length();
    if len < 0.01 {
        return DiagramPrimitive::FilledPolygon {
            points: vec![tip],
            fill: color,
            stroke: Color32::TRANSPARENT,
            stroke_w: 0.0,
        };
    }
    let dir = diff / len;
    let perp = Vec2::new(-dir.y, dir.x);
    let base = tip - dir * size;
    DiagramPrimitive::FilledPolygon {
        points: vec![tip, base + perp * (size * 0.45), base - perp * (size * 0.45)],
        fill: color,
        stroke: Color32::TRANSPARENT,
        stroke_w: 0.0,
    }
}

fn is_light_color(c: Color32) -> bool {
    let lum = 0.299 * c.r() as f32 + 0.587 * c.g() as f32 + 0.114 * c.b() as f32;
    lum > 155.0
}

fn shift_primitives(primitives: &mut [DiagramPrimitive], delta: Vec2) {
    for p in primitives {
        match p {
            DiagramPrimitive::FilledRect { rect, .. } => *rect = rect.translate(delta),
            DiagramPrimitive::FilledPolygon { points, .. }
            | DiagramPrimitive::Polyline { points, .. } => {
                for pt in points {
                    *pt += delta;
                }
            }
            DiagramPrimitive::FilledCircle { center, .. } => *center += delta,
            DiagramPrimitive::Line { a, b, .. } => {
                *a += delta;
                *b += delta;
            }
            DiagramPrimitive::Text { pos, .. } => *pos += delta,
        }
    }
}

// ============================================================================
// Sequence diagram parser & layout
// ============================================================================

struct SeqMsg {
    from: usize,
    to: usize,
    text: String,
    dashed: bool,
}

fn layout_sequence(src: &str, _max_width: f32, palette: &ThemePalette) -> DiagramLayout {
    let mut participants: Vec<(String, String)> = Vec::new();
    let mut idx_by_id: HashMap<String, usize> = HashMap::new();
    let mut messages: Vec<SeqMsg> = Vec::new();

    let ensure_part = |parts: &mut Vec<(String, String)>,
                       map: &mut HashMap<String, usize>,
                       id: &str,
                       alias: Option<&str>|
     -> usize {
        let id = id.trim();
        if let Some(&idx) = map.get(id) {
            if let Some(a) = alias {
                parts[idx].1 = a.trim().to_string();
            }
            idx
        } else {
            let idx = parts.len();
            let label = alias.unwrap_or(id).trim().to_string();
            parts.push((id.to_string(), label));
            map.insert(id.to_string(), idx);
            idx
        }
    };

    for raw_line in src.lines().skip(1) {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        let low = line.to_ascii_lowercase();
        if low.starts_with("participant ") || low.starts_with("actor ") {
            let rest = line.split_once(' ').map(|x| x.1).unwrap_or("").trim();
            if let Some((id, alias)) = rest.split_once(" as ") {
                ensure_part(&mut participants, &mut idx_by_id, id, Some(alias));
            } else {
                ensure_part(&mut participants, &mut idx_by_id, rest, None);
            }
            continue;
        }
        if low.starts_with("note ")
            || low.starts_with("loop ")
            || low.starts_with("alt ")
            || low.starts_with("else")
            || low.starts_with("opt ")
            || low == "end"
            || low.starts_with("activate ")
            || low.starts_with("deactivate ")
        {
            continue;
        }
        // Message arrows
        for &(tok, dashed) in &[
            ("-->>", true),
            ("->>", false),
            ("-->", true),
            ("->", false),
            ("--x", true),
            ("-x", false),
            ("--)", true),
            ("-)", false),
        ] {
            if let Some(pos) = line.find(tok) {
                let lhs = line[..pos].trim();
                let rhs_full = line[pos + tok.len()..].trim();
                let (rhs, msg) = match rhs_full.split_once(':') {
                    Some((r, m)) => (r.trim(), m.trim().to_string()),
                    None => (rhs_full, String::new()),
                };
                if !lhs.is_empty() && !rhs.is_empty() {
                    let from = ensure_part(&mut participants, &mut idx_by_id, lhs, None);
                    let to = ensure_part(&mut participants, &mut idx_by_id, rhs, None);
                    messages.push(SeqMsg { from, to, text: msg, dashed });
                }
                break;
            }
        }
    }

    if participants.is_empty() {
        return DiagramLayout {
            kind: DiagramKind::Sequence,
            width: 240.0,
            height: 54.0,
            primitives: Vec::new(),
            error: Some("Mermaid 时序图为空".to_string()),
        };
    }

    let box_h = 34.0;
    let col_gap = 128.0f32;
    let pad_x = 32.0;
    let pad_y = 22.0;
    let row_h = 40.0;

    let widths: Vec<f32> = participants
        .iter()
        .map(|(_, label)| (visual_text_width(label, 12.5) + 28.0).max(76.0))
        .collect();
    let mut centers_x = Vec::with_capacity(participants.len());
    let mut cx = pad_x + widths[0] * 0.5;
    for i in 0..participants.len() {
        if i > 0 {
            let min_step = (widths[i - 1] + widths[i]) * 0.5 + 42.0;
            cx += min_step.max(col_gap);
        }
        centers_x.push(cx);
    }

    let total_w = centers_x.last().copied().unwrap_or(100.0) + widths.last().copied().unwrap_or(76.0) * 0.5 + pad_x;
    let lifeline_top = pad_y + box_h;
    let lifeline_bot = lifeline_top + 26.0 + messages.len().max(1) as f32 * row_h;
    let total_h = lifeline_bot + box_h + pad_y;

    let node_fill = if palette.dark {
        Color32::from_rgb(0x23, 0x29, 0x38)
    } else {
        Color32::from_rgb(0xEE, 0xF2, 0xFF)
    };
    let node_stroke = if palette.dark {
        Color32::from_rgb(0x6D, 0x82, 0xC4)
    } else {
        Color32::from_rgb(0x4F, 0x5D, 0xA8)
    };

    let mut primitives = Vec::new();
    for (i, (_, label)) in participants.iter().enumerate() {
        let x = centers_x[i];
        let w = widths[i];
        // Lifeline
        primitives.push(DiagramPrimitive::Line {
            a: Pos2::new(x, lifeline_top),
            b: Pos2::new(x, lifeline_bot),
            color: palette.border_strong,
            width: 1.1,
            dashed: true,
        });
        // Top & bottom participant boxes
        for y in [pad_y, lifeline_bot] {
            let r = Rect::from_min_size(Pos2::new(x - w * 0.5, y), Vec2::new(w, box_h));
            primitives.push(DiagramPrimitive::FilledRect {
                rect: r,
                radius: 6.0,
                fill: node_fill,
                stroke: Some((node_stroke, 1.25)),
                dashed: false,
            });
            primitives.push(DiagramPrimitive::Text {
                pos: r.center(),
                text: label.clone(),
                size: 12.5,
                color: palette.text_primary,
                bold: true,
                centered: true,
            });
        }
    }

    for (idx, m) in messages.iter().enumerate() {
        let y = lifeline_top + 28.0 + idx as f32 * row_h;
        let x0 = centers_x[m.from];
        let x1 = centers_x[m.to];
        if m.from == m.to {
            let pts = vec![
                Pos2::new(x0, y - 4.0),
                Pos2::new(x0 + 34.0, y - 4.0),
                Pos2::new(x0 + 34.0, y + 14.0),
                Pos2::new(x0, y + 14.0),
            ];
            primitives.push(DiagramPrimitive::Polyline {
                points: pts,
                color: palette.text_secondary,
                width: 1.3,
                dashed: m.dashed,
            });
            primitives.push(arrowhead_primitive(
                Pos2::new(x0 + 34.0, y + 14.0),
                Pos2::new(x0, y + 14.0),
                palette.text_secondary,
                7.0,
            ));
            if !m.text.is_empty() {
                primitives.push(DiagramPrimitive::Text {
                    pos: Pos2::new(x0 + 40.0, y + 4.0),
                    text: m.text.clone(),
                    size: 11.0,
                    color: palette.text_primary,
                    bold: false,
                    centered: false,
                });
            }
        } else {
            primitives.push(DiagramPrimitive::Line {
                a: Pos2::new(x0, y),
                b: Pos2::new(x1, y),
                color: palette.text_secondary,
                width: 1.3,
                dashed: m.dashed,
            });
            primitives.push(arrowhead_primitive(
                Pos2::new(x0, y),
                Pos2::new(x1, y),
                palette.text_secondary,
                7.5,
            ));
            if !m.text.is_empty() {
                primitives.push(DiagramPrimitive::Text {
                    pos: Pos2::new((x0 + x1) * 0.5, y - 10.0),
                    text: m.text.clone(),
                    size: 11.0,
                    color: palette.text_primary,
                    bold: false,
                    centered: true,
                });
            }
        }
    }

    DiagramLayout {
        kind: DiagramKind::Sequence,
        width: total_w,
        height: total_h,
        primitives,
        error: None,
    }
}

// ============================================================================
// State diagram parser (reuses flowchart layout engine)
// ============================================================================

fn layout_state_diagram(src: &str, max_width: f32, palette: &ThemePalette) -> DiagramLayout {
    let mut converted = String::from("flowchart LR\n");
    let mut end_counter = 0usize;
    let mut seen_ids: HashSet<String> = HashSet::new();

    for raw_line in src.lines().skip(1) {
        let line = raw_line.trim();
        if line.is_empty() || line.starts_with("%%") {
            continue;
        }
        if let Some(pos) = line.find("-->") {
            let lhs = line[..pos].trim();
            let rhs_full = line[pos + 3..].trim();
            let (rhs, label) = match rhs_full.split_once(':') {
                Some((r, l)) => (r.trim(), l.trim()),
                None => (rhs_full, ""),
            };
            let from = if lhs == "[*]" {
                "__start__(( ))".to_string()
            } else {
                seen_ids.insert(lhs.to_string());
                format!("{lhs}({lhs})")
            };
            let to = if rhs == "[*]" {
                end_counter += 1;
                format!("__end{end_counter}((■))")
            } else {
                seen_ids.insert(rhs.to_string());
                format!("{rhs}({rhs})")
            };
            if label.is_empty() {
                converted.push_str(&format!("{from} --> {to}\n"));
            } else {
                converted.push_str(&format!("{from} -->|{label}| {to}\n"));
            }
        }
    }

    let mut out = layout_flowchart(&converted, "flowchart LR", max_width, palette);
    out.kind = DiagramKind::State;
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_flowchart_sequence_and_state() {
        let palette = ThemePalette::obsidian_night();
        let fc = r#"
flowchart TD
    A[公理 Axiom] --> B{引理 Lemma}
    B -->|成立| C([定理 Theorem])
    B -.->|反例| D[注 Remark]
    subgraph Core[核心推导]
        B
        C
    end
"#;
        let layout = layout_mermaid(fc, 680.0, &palette);
        assert_eq!(layout.kind, DiagramKind::Flowchart);
        assert!(layout.error.is_none());
        assert!(layout.width > 100.0 && layout.height > 100.0);
        assert!(!layout.primitives.is_empty());

        let seq = r#"
sequenceDiagram
    participant U as 读者
    participant N as 定理笔记
    U->>N: 点击 [[#定理1]]
    N-->>U: 跳转到公式
"#;
        let sl = layout_mermaid(seq, 680.0, &palette);
        assert_eq!(sl.kind, DiagramKind::Sequence);
        assert!(sl.error.is_none());

        let st = r#"
stateDiagram-v2
    [*] --> Draft
    Draft --> Proved: 严格证明
    Proved --> [*]
"#;
        let stl = layout_mermaid(st, 680.0, &palette);
        assert_eq!(stl.kind, DiagramKind::State);
        assert!(stl.error.is_none());
    }
}
