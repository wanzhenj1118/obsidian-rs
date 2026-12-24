use egui::{Color32, CornerRadius, Pos2, Rect, Response, Sense, Stroke, StrokeKind, Ui, Vec2};

#[allow(dead_code)]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Icon {
    Sidebar,
    Search,
    NewNote,
    NewFolder,
    FolderOpen,
    FolderClosed,
    File,
    Pdf,
    CollapseAll,
    Outline,
    Sigma,
    Sun,
    Moon,
    Plus,
    Close,
    LiveEye,
    CodeSource,
    Palette,
    FocusZen,
    ChevronRight,
    ChevronDown,
    Vault,
    Save,
    Typography,
    Command,
    Backlink,
    ExportPdf,
    Copy,
    Check,
    ChevronLeft,
    Info,
    Lightbulb,
    Warning,
    Flame,
    Book,
    Quote,
    Image,
}

pub fn paint_icon(painter: &egui::Painter, rect: Rect, icon: Icon, color: Color32) {
    let c = rect.center();
    let s = rect.width().min(rect.height());
    let stroke = Stroke::new((s * 0.095).clamp(1.15, 1.8), color);
    let thin = Stroke::new((s * 0.08).clamp(1.0, 1.4), color);
    let r = s * 0.36;

    match icon {
        Icon::Sidebar => {
            let box_rect = Rect::from_center_size(c, Vec2::new(s * 0.78, s * 0.66));
            painter.rect_stroke(box_rect, CornerRadius::same(2), stroke, StrokeKind::Middle);
            let split_x = box_rect.left() + box_rect.width() * 0.34;
            painter.line_segment(
                [Pos2::new(split_x, box_rect.top()), Pos2::new(split_x, box_rect.bottom())],
                stroke,
            );
        }
        Icon::Search => {
            let center = Pos2::new(c.x - s * 0.08, c.y - s * 0.08);
            painter.circle_stroke(center, s * 0.25, stroke);
            let dir = Vec2::new(0.707, 0.707);
            painter.line_segment(
                [center + dir * (s * 0.24), center + dir * (s * 0.48)],
                stroke,
            );
        }
        Icon::NewNote => {
            let w = s * 0.60;
            let h = s * 0.72;
            let b = Rect::from_center_size(c, Vec2::new(w, h));
            let fold = s * 0.18;
            let pts = [
                Pos2::new(b.left(), b.top()),
                Pos2::new(b.right() - fold, b.top()),
                Pos2::new(b.right(), b.top() + fold),
                Pos2::new(b.right(), b.bottom()),
                Pos2::new(b.left(), b.bottom()),
                Pos2::new(b.left(), b.top()),
            ];
            for pair in pts.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
            // Small plus inside
            let pc = Pos2::new(c.x, c.y + s * 0.08);
            let pr = s * 0.14;
            painter.line_segment([Pos2::new(pc.x - pr, pc.y), Pos2::new(pc.x + pr, pc.y)], thin);
            painter.line_segment([Pos2::new(pc.x, pc.y - pr), Pos2::new(pc.x, pc.y + pr)], thin);
        }
        Icon::NewFolder => {
            let b = Rect::from_center_size(c + Vec2::new(0.0, s * 0.04), Vec2::new(s * 0.76, s * 0.56));
            painter.rect_stroke(b, CornerRadius::same(2), stroke, StrokeKind::Middle);
            // Folder tab
            let tab_pts = [
                Pos2::new(b.left(), b.top()),
                Pos2::new(b.left() + s * 0.06, b.top() - s * 0.12),
                Pos2::new(b.left() + s * 0.32, b.top() - s * 0.12),
                Pos2::new(b.left() + s * 0.38, b.top()),
            ];
            for pair in tab_pts.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
            let pc = b.center();
            let pr = s * 0.13;
            painter.line_segment([Pos2::new(pc.x - pr, pc.y), Pos2::new(pc.x + pr, pc.y)], thin);
            painter.line_segment([Pos2::new(pc.x, pc.y - pr), Pos2::new(pc.x, pc.y + pr)], thin);
        }
        Icon::FolderClosed | Icon::Vault => {
            let b = Rect::from_center_size(c + Vec2::new(0.0, s * 0.05), Vec2::new(s * 0.76, s * 0.54));
            painter.rect_stroke(b, CornerRadius::same(2), stroke, StrokeKind::Middle);
            let tab_pts = [
                Pos2::new(b.left(), b.top()),
                Pos2::new(b.left() + s * 0.06, b.top() - s * 0.12),
                Pos2::new(b.left() + s * 0.32, b.top() - s * 0.12),
                Pos2::new(b.left() + s * 0.38, b.top()),
            ];
            for pair in tab_pts.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
        }
        Icon::FolderOpen => {
            let b = Rect::from_center_size(c + Vec2::new(0.0, s * 0.05), Vec2::new(s * 0.76, s * 0.54));
            let pts = [
                Pos2::new(b.left(), b.bottom()),
                Pos2::new(b.left(), b.top() - s * 0.10),
                Pos2::new(b.left() + s * 0.28, b.top() - s * 0.10),
                Pos2::new(b.left() + s * 0.36, b.top()),
                Pos2::new(b.right() - s * 0.06, b.top()),
                Pos2::new(b.right() - s * 0.06, b.top() + s * 0.14),
            ];
            for pair in pts.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
            let front = [
                Pos2::new(b.left(), b.bottom()),
                Pos2::new(b.left() + s * 0.10, b.top() + s * 0.14),
                Pos2::new(b.right(), b.top() + s * 0.14),
                Pos2::new(b.right() - s * 0.09, b.bottom()),
                Pos2::new(b.left(), b.bottom()),
            ];
            for pair in front.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
        }
        Icon::File => {
            let b = Rect::from_center_size(c, Vec2::new(s * 0.58, s * 0.72));
            let fold = s * 0.17;
            let pts = [
                Pos2::new(b.left(), b.top()),
                Pos2::new(b.right() - fold, b.top()),
                Pos2::new(b.right(), b.top() + fold),
                Pos2::new(b.right(), b.bottom()),
                Pos2::new(b.left(), b.bottom()),
                Pos2::new(b.left(), b.top()),
            ];
            for pair in pts.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
            // Tiny text lines
            painter.line_segment(
                [Pos2::new(b.left() + s * 0.12, c.y + s * 0.02), Pos2::new(b.right() - s * 0.12, c.y + s * 0.02)],
                thin,
            );
            painter.line_segment(
                [Pos2::new(b.left() + s * 0.12, c.y + s * 0.16), Pos2::new(b.right() - s * 0.20, c.y + s * 0.16)],
                thin,
            );
        }
        Icon::Pdf => {
            let b = Rect::from_center_size(c, Vec2::new(s * 0.62, s * 0.74));
            let fold = s * 0.17;
            let pts = [
                Pos2::new(b.left(), b.top()),
                Pos2::new(b.right() - fold, b.top()),
                Pos2::new(b.right(), b.top() + fold),
                Pos2::new(b.right(), b.bottom()),
                Pos2::new(b.left(), b.bottom()),
                Pos2::new(b.left(), b.top()),
            ];
            for pair in pts.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
            // Small horizontal band inside representing PDF page header/block
            let band = Rect::from_min_max(
                Pos2::new(b.left() + s * 0.11, c.y - s * 0.02),
                Pos2::new(b.right() - s * 0.11, c.y + s * 0.19),
            );
            painter.rect_stroke(band, CornerRadius::same(1), thin, StrokeKind::Middle);
        }
        Icon::CollapseAll => {
            let w = s * 0.24;
            let gap = s * 0.16;
            // Top chevron pointing down
            painter.line_segment([Pos2::new(c.x - w, c.y - gap - w * 0.5), Pos2::new(c.x, c.y - gap + w * 0.4)], stroke);
            painter.line_segment([Pos2::new(c.x, c.y - gap + w * 0.4), Pos2::new(c.x + w, c.y - gap - w * 0.5)], stroke);
            // Bottom chevron pointing up
            painter.line_segment([Pos2::new(c.x - w, c.y + gap + w * 0.5), Pos2::new(c.x, c.y + gap - w * 0.4)], stroke);
            painter.line_segment([Pos2::new(c.x, c.y + gap - w * 0.4), Pos2::new(c.x + w, c.y + gap + w * 0.5)], stroke);
        }
        Icon::Outline => {
            let lx = c.x - s * 0.34;
            let rx = c.x + s * 0.34;
            let ys = [c.y - s * 0.24, c.y, c.y + s * 0.24];
            painter.line_segment([Pos2::new(lx, ys[0]), Pos2::new(rx, ys[0])], stroke);
            painter.line_segment([Pos2::new(lx + s * 0.14, ys[1]), Pos2::new(rx, ys[1])], stroke);
            painter.line_segment([Pos2::new(lx + s * 0.14, ys[2]), Pos2::new(rx - s * 0.12, ys[2])], stroke);
        }
        Icon::Sigma => {
            let lx = c.x - s * 0.28;
            let rx = c.x + s * 0.28;
            let ty = c.y - s * 0.32;
            let by = c.y + s * 0.32;
            let pts = [
                Pos2::new(rx, ty + s * 0.08),
                Pos2::new(rx, ty),
                Pos2::new(lx, ty),
                Pos2::new(c.x + s * 0.02, c.y),
                Pos2::new(lx, by),
                Pos2::new(rx, by),
                Pos2::new(rx, by - s * 0.08),
            ];
            for pair in pts.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
        }
        Icon::Sun => {
            painter.circle_stroke(c, s * 0.18, stroke);
            for i in 0..8 {
                let ang = (i as f32) * std::f32::consts::FRAC_PI_4;
                let dir = Vec2::new(ang.cos(), ang.sin());
                painter.line_segment([c + dir * (s * 0.28), c + dir * (s * 0.39)], stroke);
            }
        }
        Icon::Moon => {
            // Crisp crescent using segments
            let steps = 14;
            let r_out = s * 0.32;
            let mut prev = None;
            for i in 0..=steps {
                let t = -0.35 + (i as f32 / steps as f32) * 1.45;
                let ang = t * std::f32::consts::PI;
                let p = c + Vec2::new(ang.cos() * r_out, ang.sin() * r_out);
                if let Some(pp) = prev {
                    painter.line_segment([pp, p], stroke);
                }
                prev = Some(p);
            }
            let c2 = c + Vec2::new(s * 0.14, -s * 0.10);
            let r_in = s * 0.24;
            let p_start = c + Vec2::new((-0.35 * std::f32::consts::PI).cos() * r_out, (-0.35 * std::f32::consts::PI).sin() * r_out);
            let p_end = c + Vec2::new((1.10 * std::f32::consts::PI).cos() * r_out, (1.10 * std::f32::consts::PI).sin() * r_out);
            let a0 = (p_start.y - c2.y).atan2(p_start.x - c2.x);
            let mut a1 = (p_end.y - c2.y).atan2(p_end.x - c2.x);
            if a1 < a0 {
                a1 += std::f32::consts::TAU;
            }
            let mut prev2 = Some(p_start);
            for i in 1..=10 {
                let frac = i as f32 / 10.0;
                let ang = a0 + (a1 - a0) * frac;
                let p = c2 + Vec2::new(ang.cos() * r_in, ang.sin() * r_in);
                if let Some(pp) = prev2 {
                    painter.line_segment([pp, p], stroke);
                }
                prev2 = Some(p);
            }
            if let Some(pp) = prev2 {
                painter.line_segment([pp, p_end], stroke);
            }
        }
        Icon::Plus => {
            let d = s * 0.30;
            painter.line_segment([Pos2::new(c.x - d, c.y), Pos2::new(c.x + d, c.y)], stroke);
            painter.line_segment([Pos2::new(c.x, c.y - d), Pos2::new(c.x, c.y + d)], stroke);
        }
        Icon::Close => {
            let d = s * 0.24;
            painter.line_segment([Pos2::new(c.x - d, c.y - d), Pos2::new(c.x + d, c.y + d)], stroke);
            painter.line_segment([Pos2::new(c.x + d, c.y - d), Pos2::new(c.x - d, c.y + d)], stroke);
        }
        Icon::LiveEye => {
            let rx = s * 0.38;
            let ry = s * 0.22;
            let pts_top = [
                Pos2::new(c.x - rx, c.y),
                Pos2::new(c.x - rx * 0.45, c.y - ry),
                Pos2::new(c.x + rx * 0.45, c.y - ry),
                Pos2::new(c.x + rx, c.y),
            ];
            let pts_bot = [
                Pos2::new(c.x - rx, c.y),
                Pos2::new(c.x - rx * 0.45, c.y + ry),
                Pos2::new(c.x + rx * 0.45, c.y + ry),
                Pos2::new(c.x + rx, c.y),
            ];
            for pair in pts_top.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
            for pair in pts_bot.windows(2) {
                painter.line_segment([pair[0], pair[1]], stroke);
            }
            painter.circle_filled(c, s * 0.11, color);
        }
        Icon::CodeSource => {
            let w = s * 0.40;
            let h = s * 0.22;
            // <
            painter.line_segment([Pos2::new(c.x - w * 0.48, c.y - h), Pos2::new(c.x - w, c.y)], stroke);
            painter.line_segment([Pos2::new(c.x - w, c.y), Pos2::new(c.x - w * 0.48, c.y + h)], stroke);
            // >
            painter.line_segment([Pos2::new(c.x + w * 0.48, c.y - h), Pos2::new(c.x + w, c.y)], stroke);
            painter.line_segment([Pos2::new(c.x + w, c.y), Pos2::new(c.x + w * 0.48, c.y + h)], stroke);
            // /
            painter.line_segment([Pos2::new(c.x + w * 0.16, c.y - h * 1.15), Pos2::new(c.x - w * 0.16, c.y + h * 1.15)], stroke);
        }
        Icon::Palette => {
            painter.circle_stroke(c, r, stroke);
            painter.circle_filled(Pos2::new(c.x - r * 0.35, c.y - r * 0.2), s * 0.06, color);
            painter.circle_filled(Pos2::new(c.x + r * 0.15, c.y - r * 0.38), s * 0.06, color);
            painter.circle_filled(Pos2::new(c.x + r * 0.38, c.y + r * 0.10), s * 0.06, color);
        }
        Icon::FocusZen => {
            let d = s * 0.34;
            let arm = s * 0.16;
            // 4 corner brackets
            painter.line_segment([Pos2::new(c.x - d, c.y - d + arm), Pos2::new(c.x - d, c.y - d)], stroke);
            painter.line_segment([Pos2::new(c.x - d, c.y - d), Pos2::new(c.x - d + arm, c.y - d)], stroke);

            painter.line_segment([Pos2::new(c.x + d - arm, c.y - d), Pos2::new(c.x + d, c.y - d)], stroke);
            painter.line_segment([Pos2::new(c.x + d, c.y - d), Pos2::new(c.x + d, c.y - d + arm)], stroke);

            painter.line_segment([Pos2::new(c.x - d, c.y + d - arm), Pos2::new(c.x - d, c.y + d)], stroke);
            painter.line_segment([Pos2::new(c.x - d, c.y + d), Pos2::new(c.x - d + arm, c.y + d)], stroke);

            painter.line_segment([Pos2::new(c.x + d - arm, c.y + d), Pos2::new(c.x + d, c.y + d)], stroke);
            painter.line_segment([Pos2::new(c.x + d, c.y + d), Pos2::new(c.x + d, c.y + d - arm)], stroke);
        }
        Icon::ChevronRight => {
            let d = s * 0.22;
            painter.line_segment([Pos2::new(c.x - d * 0.5, c.y - d), Pos2::new(c.x + d * 0.6, c.y)], stroke);
            painter.line_segment([Pos2::new(c.x + d * 0.6, c.y), Pos2::new(c.x - d * 0.5, c.y + d)], stroke);
        }
        Icon::ChevronDown => {
            let d = s * 0.22;
            painter.line_segment([Pos2::new(c.x - d, c.y - d * 0.45), Pos2::new(c.x, c.y + d * 0.6)], stroke);
            painter.line_segment([Pos2::new(c.x, c.y + d * 0.6), Pos2::new(c.x + d, c.y - d * 0.45)], stroke);
        }
        Icon::Save => {
            let b = Rect::from_center_size(c, Vec2::splat(s * 0.68));
            painter.rect_stroke(b, CornerRadius::same(2), stroke, StrokeKind::Middle);
            let top_slot = Rect::from_min_size(
                Pos2::new(b.left() + s * 0.14, b.top()),
                Vec2::new(s * 0.34, s * 0.22),
            );
            painter.rect_stroke(top_slot, CornerRadius::ZERO, thin, StrokeKind::Middle);
            let bot_slot = Rect::from_min_size(
                Pos2::new(b.left() + s * 0.14, b.bottom() - s * 0.24),
                Vec2::new(s * 0.40, s * 0.24),
            );
            painter.rect_stroke(bot_slot, CornerRadius::ZERO, thin, StrokeKind::Middle);
        }
        Icon::Typography => {
            painter.text(
                c,
                egui::Align2::CENTER_CENTER,
                "Aa",
                egui::FontId::proportional(s * 0.72),
                color,
            );
        }
        Icon::Command => {
            let d = s * 0.18;
            let lr = s * 0.12;
            let inner = Rect::from_center_size(c, Vec2::splat(d * 2.0));
            painter.rect_stroke(inner, CornerRadius::ZERO, thin, StrokeKind::Middle);
            for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (-1.0, 1.0), (1.0, 1.0)] {
                painter.circle_stroke(
                    Pos2::new(c.x + dx * (d + lr * 0.65), c.y + dy * (d + lr * 0.65)),
                    lr,
                    thin,
                );
            }
        }
        Icon::Backlink => {
            // Curved return arrow into a link node
            let y1 = c.y - s * 0.16;
            let y2 = c.y + s * 0.16;
            let x_l = c.x - s * 0.30;
            let x_r = c.x + s * 0.28;
            painter.line_segment([Pos2::new(x_r, y1), Pos2::new(x_r, y2)], stroke);
            painter.line_segment([Pos2::new(x_r, y2), Pos2::new(x_l, y2)], stroke);
            painter.line_segment(
                [Pos2::new(x_l, y2), Pos2::new(x_l + s * 0.18, y2 - s * 0.16)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(x_l, y2), Pos2::new(x_l + s * 0.18, y2 + s * 0.16)],
                stroke,
            );
            painter.circle_stroke(Pos2::new(x_l + s * 0.14, y1), s * 0.11, thin);
        }
        Icon::ExportPdf => {
            // Page outline + upward/outward arrow
            let x0 = c.x - s * 0.30;
            let x1 = c.x + s * 0.30;
            let y0 = c.y - s * 0.34;
            let y1 = c.y + s * 0.34;
            painter.line_segment([Pos2::new(x0, y1 - s * 0.18), Pos2::new(x0, y1)], stroke);
            painter.line_segment([Pos2::new(x0, y1), Pos2::new(x1, y1)], stroke);
            painter.line_segment([Pos2::new(x1, y1), Pos2::new(x1, y1 - s * 0.18)], stroke);
            // Down arrow
            painter.line_segment([Pos2::new(c.x, y0), Pos2::new(c.x, c.y + s * 0.14)], stroke);
            painter.line_segment(
                [Pos2::new(c.x - s * 0.18, c.y - s * 0.04), Pos2::new(c.x, c.y + s * 0.14)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x + s * 0.18, c.y - s * 0.04), Pos2::new(c.x, c.y + s * 0.14)],
                stroke,
            );
        }
        Icon::Copy => {
            let back = Rect::from_min_size(
                Pos2::new(c.x - s * 0.14, c.y - s * 0.34),
                Vec2::new(s * 0.46, s * 0.52),
            );
            let front = Rect::from_min_size(
                Pos2::new(c.x - s * 0.32, c.y - s * 0.16),
                Vec2::new(s * 0.46, s * 0.52),
            );
            painter.rect_stroke(back, CornerRadius::same(2), thin, StrokeKind::Middle);
            painter.rect_stroke(front, CornerRadius::same(2), stroke, StrokeKind::Middle);
        }
        Icon::Check => {
            let p1 = Pos2::new(c.x - s * 0.28, c.y + s * 0.02);
            let p2 = Pos2::new(c.x - s * 0.06, c.y + s * 0.24);
            let p3 = Pos2::new(c.x + s * 0.30, c.y - s * 0.22);
            painter.line_segment([p1, p2], stroke);
            painter.line_segment([p2, p3], stroke);
        }
        Icon::ChevronLeft => {
            let p1 = Pos2::new(c.x + s * 0.12, c.y - s * 0.24);
            let p2 = Pos2::new(c.x - s * 0.14, c.y);
            let p3 = Pos2::new(c.x + s * 0.12, c.y + s * 0.24);
            painter.line_segment([p1, p2], stroke);
            painter.line_segment([p2, p3], stroke);
        }
        Icon::Info => {
            painter.circle_stroke(c, r, stroke);
            painter.circle_filled(Pos2::new(c.x, c.y - s * 0.14), (s * 0.06).max(1.0), color);
            painter.line_segment(
                [Pos2::new(c.x, c.y - s * 0.02), Pos2::new(c.x, c.y + s * 0.20)],
                stroke,
            );
        }
        Icon::Lightbulb => {
            painter.circle_stroke(Pos2::new(c.x, c.y - s * 0.08), s * 0.24, stroke);
            painter.line_segment(
                [Pos2::new(c.x - s * 0.12, c.y + s * 0.22), Pos2::new(c.x + s * 0.12, c.y + s * 0.22)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x - s * 0.08, c.y + s * 0.33), Pos2::new(c.x + s * 0.08, c.y + s * 0.33)],
                thin,
            );
        }
        Icon::Warning => {
            let top = Pos2::new(c.x, c.y - s * 0.34);
            let bl = Pos2::new(c.x - s * 0.34, c.y + s * 0.30);
            let br = Pos2::new(c.x + s * 0.34, c.y + s * 0.30);
            painter.line_segment([top, bl], stroke);
            painter.line_segment([bl, br], stroke);
            painter.line_segment([br, top], stroke);
            painter.line_segment(
                [Pos2::new(c.x, c.y - s * 0.10), Pos2::new(c.x, c.y + s * 0.10)],
                stroke,
            );
            painter.circle_filled(Pos2::new(c.x, c.y + s * 0.21), (s * 0.05).max(0.9), color);
        }
        Icon::Flame => {
            let pts = vec![
                Pos2::new(c.x, c.y - s * 0.34),
                Pos2::new(c.x + s * 0.26, c.y + s * 0.02),
                Pos2::new(c.x + s * 0.20, c.y + s * 0.28),
                Pos2::new(c.x, c.y + s * 0.34),
                Pos2::new(c.x - s * 0.20, c.y + s * 0.28),
                Pos2::new(c.x - s * 0.26, c.y + s * 0.02),
            ];
            painter.add(egui::Shape::closed_line(pts, stroke));
        }
        Icon::Book => {
            let b = Rect::from_center_size(c, Vec2::new(s * 0.64, s * 0.72));
            painter.rect_stroke(b, CornerRadius::same(2), stroke, StrokeKind::Middle);
            painter.line_segment(
                [Pos2::new(b.left() + s * 0.15, b.top()), Pos2::new(b.left() + s * 0.15, b.bottom())],
                thin,
            );
            painter.line_segment(
                [Pos2::new(b.left() + s * 0.26, c.y - s * 0.12), Pos2::new(b.right() - s * 0.12, c.y - s * 0.12)],
                thin,
            );
            painter.line_segment(
                [Pos2::new(b.left() + s * 0.26, c.y + s * 0.06), Pos2::new(b.right() - s * 0.16, c.y + s * 0.06)],
                thin,
            );
        }
        Icon::Quote => {
            painter.line_segment(
                [Pos2::new(c.x - s * 0.16, c.y - s * 0.22), Pos2::new(c.x - s * 0.24, c.y + s * 0.18)],
                stroke,
            );
            painter.line_segment(
                [Pos2::new(c.x + s * 0.16, c.y - s * 0.22), Pos2::new(c.x + s * 0.08, c.y + s * 0.18)],
                stroke,
            );
        }
        Icon::Image => {
            let b = Rect::from_center_size(c, Vec2::new(s * 0.76, s * 0.62));
            painter.rect_stroke(b, CornerRadius::same(2), stroke, StrokeKind::Middle);
            painter.circle_filled(
                Pos2::new(b.left() + b.width() * 0.28, b.top() + b.height() * 0.32),
                (s * 0.075).max(1.2),
                color,
            );
            let m1 = Pos2::new(b.left() + b.width() * 0.14, b.bottom() - b.height() * 0.16);
            let m2 = Pos2::new(b.left() + b.width() * 0.44, b.bottom() - b.height() * 0.50);
            let m3 = Pos2::new(b.left() + b.width() * 0.62, b.bottom() - b.height() * 0.30);
            let m4 = Pos2::new(b.left() + b.width() * 0.76, b.bottom() - b.height() * 0.44);
            let m5 = Pos2::new(b.right() - b.width() * 0.12, b.bottom() - b.height() * 0.16);
            painter.line_segment([m1, m2], thin);
            painter.line_segment([m2, m3], thin);
            painter.line_segment([m3, m4], thin);
            painter.line_segment([m4, m5], thin);
        }
    }
}

#[allow(clippy::too_many_arguments)]
pub fn icon_button(
    ui: &mut Ui,
    icon: Icon,
    size: f32,
    icon_size: f32,
    active: bool,
    fg_default: Color32,
    fg_active: Color32,
    bg_hover: Color32,
    bg_active: Color32,
    tooltip: &str,
) -> Response {
    let (rect, resp) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    if ui.is_rect_visible(rect) {
        let bg = if active {
            bg_active
        } else if resp.hovered() {
            bg_hover
        } else {
            Color32::TRANSPARENT
        };
        if bg != Color32::TRANSPARENT {
            ui.painter().rect_filled(rect, CornerRadius::same(7), bg);
        }
        let fg = if active || resp.hovered() {
            if active { fg_active } else { fg_default.linear_multiply(1.15) }
        } else {
            fg_default
        };
        let icon_rect = Rect::from_center_size(rect.center(), Vec2::splat(icon_size));
        paint_icon(ui.painter(), icon_rect, icon, fg);
    }
    if resp.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    if !tooltip.is_empty() {
        resp.on_hover_text(tooltip)
    } else {
        resp
    }
}
