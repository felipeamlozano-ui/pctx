//! Clean, minimalist 2D charts painted directly with `egui::Painter`.

use crate::theme::{rgba, Palette};
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2};
use std::f32::consts::TAU;

/// Clean Apple-style circular ring gauge for session health N*.
pub fn health_ring(
    ui: &mut egui::Ui,
    size: f32,
    ratio: f32,
    center_text: &str,
    sub_text: &str,
    color: Color32,
    pal: &Palette,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let p = ui.painter();
    let center = rect.center();
    let radius = size * 0.40;
    let thickness = (size * 0.085).max(7.0);

    p.circle_stroke(center, radius, Stroke::new(thickness, pal.track_bg));

    let clamped = ratio.clamp(0.0, 1.0);
    if clamped > 0.01 {
        let steps = 64;
        let start = -std::f32::consts::FRAC_PI_2;
        let sweep = TAU * clamped;
        let mut pts = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let a = start + sweep * (i as f32 / steps as f32);
            pts.push(Pos2::new(center.x + a.cos() * radius, center.y + a.sin() * radius));
        }
        p.add(Shape::line(pts, Stroke::new(thickness, color)));
        let tip_a = start + sweep;
        let tip = Pos2::new(center.x + tip_a.cos() * radius, center.y + tip_a.sin() * radius);
        p.circle_filled(tip, thickness * 0.50, color);
    }

    p.text(
        Pos2::new(center.x, center.y - 6.0),
        egui::Align2::CENTER_CENTER,
        center_text,
        egui::FontId::proportional(size * 0.22),
        pal.text,
    );
    p.text(
        Pos2::new(center.x, center.y + size * 0.16),
        egui::Align2::CENTER_CENTER,
        sub_text,
        egui::FontId::proportional(10.8),
        pal.muted,
    );
}

/// Clean flat 2D area + line chart matching LanAPP's crisp inset style.
pub fn area_line_chart(
    ui: &mut egui::Ui,
    values: &[f32],
    height: f32,
    line_color: Color32,
    unit: &str,
    pal: &Palette,
) {
    let width = ui.available_width().max(180.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let p = ui.painter();

    p.rect(
        rect,
        CornerRadius::same(12),
        pal.surface_alt,
        Stroke::new(1.0_f32, pal.border),
        StrokeKind::Inside,
    );

    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 42.0, rect.top() + 14.0),
        Pos2::new(rect.right() - 14.0, rect.bottom() - 14.0),
    );

    for i in 0..=3 {
        let y = inner.top() + inner.height() * (i as f32 / 3.0);
        p.line_segment(
            [Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)],
            Stroke::new(1.0_f32, pal.divider),
        );
    }

    if values.len() < 2 {
        p.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Coletando amostras em tempo real...",
            egui::FontId::proportional(11.6),
            pal.muted,
        );
        return;
    }

    let min_raw = values.iter().copied().fold(f32::INFINITY, f32::min);
    let max_raw = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
    let (min_v, max_v) = if (max_raw - min_raw).abs() < 1.0 {
        ((min_raw - 5.0).max(0.0), (max_raw + 5.0).min(100.0).max(min_raw + 10.0))
    } else {
        (
            (min_raw - (max_raw - min_raw) * 0.15).max(0.0),
            (max_raw + (max_raw - min_raw) * 0.15).min(100.0),
        )
    };
    let span = (max_v - min_v).max(1.0);

    let mut line_pts = Vec::with_capacity(values.len());
    for (i, v) in values.iter().enumerate() {
        let tx = i as f32 / (values.len() - 1) as f32;
        let ty = ((*v - min_v) / span).clamp(0.0, 1.0);
        line_pts.push(Pos2::new(
            inner.left() + tx * inner.width(),
            inner.bottom() - ty * inner.height(),
        ));
    }

    let mut area_pts = Vec::with_capacity(line_pts.len() + 2);
    area_pts.push(Pos2::new(inner.left(), inner.bottom()));
    area_pts.extend_from_slice(&line_pts);
    area_pts.push(Pos2::new(inner.right(), inner.bottom()));
    p.add(Shape::convex_polygon(
        area_pts,
        rgba(line_color.r(), line_color.g(), line_color.b(), 28),
        Stroke::NONE,
    ));
    p.add(Shape::line(line_pts.clone(), Stroke::new(2.2_f32, line_color)));

    if let Some(&last) = line_pts.last() {
        p.circle_filled(last, 4.2, line_color);
        p.circle_filled(last, 1.9, Color32::WHITE);
    }

    let font = egui::FontId::monospace(9.8);
    p.text(
        Pos2::new(inner.left() - 6.0, inner.top()),
        egui::Align2::RIGHT_CENTER,
        format!("{max_v:.0}{unit}"),
        font.clone(),
        pal.muted,
    );
    p.text(
        Pos2::new(inner.left() - 6.0, inner.bottom()),
        egui::Align2::RIGHT_CENTER,
        format!("{min_v:.0}{unit}"),
        font,
        pal.muted,
    );
}

/// Sleek horizontal meter row (zero overlapping dots or glyphs).
pub fn metric_bar_row(
    ui: &mut egui::Ui,
    title: &str,
    subtitle: &str,
    value_text: &str,
    ratio: f32,
    color: Color32,
    pal: &Palette,
) {
    ui.horizontal(|ui| {
        ui.vertical(|ui| {
            ui.spacing_mut().item_spacing.y = 1.0;
            ui.label(egui::RichText::new(title).size(12.8).strong().color(pal.text));
            ui.label(egui::RichText::new(subtitle).size(11.0).color(pal.muted));
        });
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.spacing_mut().item_spacing.x = 12.0;
            ui.label(
                egui::RichText::new(value_text)
                    .monospace()
                    .size(12.0)
                    .strong()
                    .color(pal.text),
            );
            let bar_w = 180.0_f32;
            let (rect, _) = ui.allocate_exact_size(Vec2::new(bar_w, 8.0), Sense::hover());
            let p = ui.painter();
            p.rect_filled(rect, CornerRadius::same(4), pal.track_bg);
            let clamped = ratio.clamp(0.0, 1.0);
            if clamped > 0.002 {
                let fw = (bar_w * clamped).max(6.0);
                p.rect_filled(
                    Rect::from_min_size(rect.min, Vec2::new(fw, rect.height())),
                    CornerRadius::same(4),
                    color,
                );
            }
        });
    });
}
