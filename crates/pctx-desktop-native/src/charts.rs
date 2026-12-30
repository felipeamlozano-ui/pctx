//! Native 2D charts painted directly with `egui::Painter` at 60 FPS.

use crate::theme::{
    ACCENT_CYAN, ACCENT_EMERALD, ACCENT_INDIGO, GLASS_BORDER_SOFT, TEXT_MUTED, TEXT_PRIMARY,
    TEXT_SECONDARY,
};
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2};
use std::f32::consts::TAU;

/// Apple Health-style circular ring gauge for session health N*.
pub fn health_ring(ui: &mut egui::Ui, size: f32, ratio: f32, center_text: &str, sub_text: &str, color: Color32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    let center = rect.center();
    let radius = size * 0.40;
    let thickness = size * 0.095;

    // Background glass track
    painter.circle_stroke(center, radius, Stroke::new(thickness, Color32::from_rgba_premultiplied(255, 255, 255, 22)));

    // Active arc
    let clamped = ratio.clamp(0.02, 1.0);
    let steps = 48;
    let start_angle = -std::f32::consts::FRAC_PI_2;
    let sweep = TAU * clamped;
    let mut pts = Vec::with_capacity(steps + 1);
    for i in 0..=steps {
        let t = i as f32 / steps as f32;
        let a = start_angle + sweep * t;
        pts.push(Pos2::new(center.x + a.cos() * radius, center.y + a.sin() * radius));
    }
    painter.add(Shape::line(pts, Stroke::new(thickness, color)));

    // Glow dot at arc tip
    let tip_a = start_angle + sweep;
    let tip = Pos2::new(center.x + tip_a.cos() * radius, center.y + tip_a.sin() * radius);
    painter.circle_filled(tip, thickness * 0.56, Color32::from_rgba_premultiplied(255, 255, 255, 210));

    // Center typography
    painter.text(
        Pos2::new(center.x, center.y - 6.0),
        egui::Align2::CENTER_CENTER,
        center_text,
        egui::FontId::proportional(size * 0.21),
        TEXT_PRIMARY,
    );
    painter.text(
        Pos2::new(center.x, center.y + size * 0.14),
        egui::Align2::CENTER_CENTER,
        sub_text,
        egui::FontId::proportional(10.5),
        TEXT_SECONDARY,
    );
}

/// Smooth 2D area + line chart for real-time telemetry history.
pub fn area_line_chart(ui: &mut egui::Ui, values: &[f32], height: f32, line_color: Color32, unit: &str) {
    let width = ui.available_width().max(180.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter();

    painter.rect(
        rect,
        CornerRadius::same(12),
        Color32::from_rgba_premultiplied(0, 0, 0, 38),
        Stroke::new(1.0, GLASS_BORDER_SOFT),
        StrokeKind::Inside,
    );

    let inner = rect.shrink2(Vec2::new(14.0, 14.0));
    // Horizontal subtle grid
    for i in 0..=3 {
        let y = inner.top() + inner.height() * (i as f32 / 3.0);
        painter.line_segment(
            [Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)],
            Stroke::new(1.0, Color32::from_rgba_premultiplied(255, 255, 255, 14)),
        );
    }

    if values.len() < 2 {
        painter.text(
            inner.center(),
            egui::Align2::CENTER_CENTER,
            "Coletando amostras em tempo real...",
            egui::FontId::proportional(11.5),
            TEXT_MUTED,
        );
        return;
    }

    let min_v = values.iter().copied().fold(f32::INFINITY, f32::min).min(0.0);
    let max_v = values.iter().copied().fold(f32::NEG_INFINITY, f32::max).max(min_v + 1.0);
    let span = (max_v - min_v).max(1.0);

    let mut line_pts = Vec::with_capacity(values.len());
    for (i, v) in values.iter().enumerate() {
        let tx = i as f32 / (values.len() - 1) as f32;
        let ty = (*v - min_v) / span;
        line_pts.push(Pos2::new(
            inner.left() + tx * inner.width(),
            inner.bottom() - ty * inner.height(),
        ));
    }

    // Translucent area polygon
    let mut area_pts = Vec::with_capacity(line_pts.len() + 2);
    area_pts.push(Pos2::new(inner.left(), inner.bottom()));
    area_pts.extend_from_slice(&line_pts);
    area_pts.push(Pos2::new(inner.right(), inner.bottom()));
    let area_fill = Color32::from_rgba_premultiplied(line_color.r(), line_color.g(), line_color.b(), 36);
    painter.add(Shape::convex_polygon(area_pts, area_fill, Stroke::NONE));

    // Crisp stroke line
    painter.add(Shape::line(line_pts.clone(), Stroke::new(2.2, line_color)));

    // Last point highlight
    if let Some(&last) = line_pts.last() {
        painter.circle_filled(last, 4.5, line_color);
        painter.circle_filled(last, 2.0, Color32::WHITE);
    }

    // Min/Max labels
    painter.text(
        Pos2::new(inner.left() + 2.0, inner.top() - 1.0),
        egui::Align2::LEFT_TOP,
        format!("{max_v:.0}{unit}"),
        egui::FontId::monospace(10.0),
        TEXT_MUTED,
    );
    painter.text(
        Pos2::new(inner.left() + 2.0, inner.bottom() + 2.0),
        egui::Align2::LEFT_BOTTOM,
        format!("{min_v:.0}{unit}"),
        egui::FontId::monospace(10.0),
        TEXT_MUTED,
    );
}

/// Compact horizontal Liquid Glass bar for RAM / VRAM / budget visualization.
pub fn glass_bar(ui: &mut egui::Ui, label: &str, value_text: &str, ratio: f32, color: Color32) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).size(11.5).color(TEXT_SECONDARY));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(egui::RichText::new(value_text).monospace().size(11.0).color(TEXT_PRIMARY));
        });
    });
    let width = ui.available_width().max(80.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 7.0), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(4), Color32::from_rgba_premultiplied(255, 255, 255, 22));
    let fill_w = (rect.width() * ratio.clamp(0.0, 1.0)).max(if ratio > 0.0 { 6.0 } else { 0.0 });
    let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
    painter.rect_filled(fill_rect, CornerRadius::same(4), color);
}

/// Two-bar comparison chart (e.g. Cosine similar vs unrelated).
pub fn compare_bars(ui: &mut egui::Ui, a_label: &str, a_val: f32, b_label: &str, b_val: f32) {
    let max_v = a_val.max(b_val).max(0.01);
    glass_bar(ui, a_label, &format!("{a_val:.4}"), a_val / max_v, ACCENT_EMERALD);
    ui.add_space(4.0);
    glass_bar(ui, b_label, &format!("{b_val:.4}"), b_val / max_v, ACCENT_INDIGO);
    let _ = ACCENT_CYAN;
}
