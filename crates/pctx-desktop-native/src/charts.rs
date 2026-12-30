//! Native 2D charts painted directly with `egui::Painter` at minimal CPU cost.

use crate::theme::{rgba, Palette, ACCENT_EMERALD, ACCENT_INDIGO};
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2};
use std::f32::consts::TAU;

/// Apple Health-style circular ring gauge for session health N*.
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
    let painter = ui.painter();
    let center = rect.center();
    let radius = size * 0.40;
    let thickness = (size * 0.088).max(7.0);

    // Subtle glass background track
    painter.circle_stroke(center, radius, Stroke::new(thickness, pal.track_bg));

    // Active progress arc
    let clamped = ratio.clamp(0.0, 1.0);
    if clamped > 0.01 {
        let steps = 56;
        let start_angle = -std::f32::consts::FRAC_PI_2;
        let sweep = TAU * clamped;
        let mut pts = Vec::with_capacity(steps + 1);
        for i in 0..=steps {
            let t = i as f32 / steps as f32;
            let a = start_angle + sweep * t;
            pts.push(Pos2::new(
                center.x + a.cos() * radius,
                center.y + a.sin() * radius,
            ));
        }
        // Soft halo under arc
        painter.add(Shape::line(
            pts.clone(),
            Stroke::new(thickness + 4.0, rgba(color.r(), color.g(), color.b(), 34)),
        ));
        painter.add(Shape::line(pts, Stroke::new(thickness, color)));

        // Tip cap dot
        let tip_a = start_angle + sweep;
        let tip = Pos2::new(
            center.x + tip_a.cos() * radius,
            center.y + tip_a.sin() * radius,
        );
        painter.circle_filled(tip, thickness * 0.50, color);
        painter.circle_filled(tip, thickness * 0.24, Color32::WHITE);
    }

    // Center typography
    painter.text(
        Pos2::new(center.x, center.y - 6.0),
        egui::Align2::CENTER_CENTER,
        center_text,
        egui::FontId::proportional(size * 0.22),
        pal.text_primary,
    );
    painter.text(
        Pos2::new(center.x, center.y + size * 0.14),
        egui::Align2::CENTER_CENTER,
        sub_text,
        egui::FontId::proportional(10.5),
        pal.text_secondary,
    );
}

/// Smooth 2D area + line chart for real-time telemetry history.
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
    let painter = ui.painter();

    painter.rect(
        rect,
        CornerRadius::same(12),
        pal.chart_bg,
        Stroke::new(1.0_f32, pal.border_subtle),
        StrokeKind::Inside,
    );

    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 40.0, rect.top() + 14.0),
        Pos2::new(rect.right() - 14.0, rect.bottom() - 14.0),
    );

    // Subtle horizontal grid lines
    for i in 0..=3 {
        let y = inner.top() + inner.height() * (i as f32 / 3.0);
        painter.line_segment(
            [Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)],
            Stroke::new(1.0_f32, pal.chart_grid),
        );
    }

    if values.len() < 2 {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Coletando amostras em tempo real...",
            egui::FontId::proportional(11.5),
            pal.text_muted,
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

    // Translucent area polygon (proper unmultiplied alpha!)
    let mut area_pts = Vec::with_capacity(line_pts.len() + 2);
    area_pts.push(Pos2::new(inner.left(), inner.bottom()));
    area_pts.extend_from_slice(&line_pts);
    area_pts.push(Pos2::new(inner.right(), inner.bottom()));
    let area_fill = rgba(
        line_color.r(),
        line_color.g(),
        line_color.b(),
        if pal.dark { 36 } else { 30 },
    );
    painter.add(Shape::convex_polygon(area_pts, area_fill, Stroke::NONE));

    // Soft glow stroke + crisp line
    painter.add(Shape::line(
        line_pts.clone(),
        Stroke::new(4.5_f32, rgba(line_color.r(), line_color.g(), line_color.b(), 40)),
    ));
    painter.add(Shape::line(line_pts.clone(), Stroke::new(2.0_f32, line_color)));

    // Last point marker
    if let Some(&last) = line_pts.last() {
        painter.circle_filled(last, 5.5, rgba(line_color.r(), line_color.g(), line_color.b(), 64));
        painter.circle_filled(last, 3.4, line_color);
        painter.circle_filled(last, 1.5, Color32::WHITE);
    }

    // Y-axis labels in dedicated left gutter
    let label_font = egui::FontId::monospace(9.8);
    painter.text(
        Pos2::new(inner.left() - 6.0, inner.top()),
        egui::Align2::RIGHT_CENTER,
        format!("{max_v:.0}{unit}"),
        label_font.clone(),
        pal.text_muted,
    );
    painter.text(
        Pos2::new(inner.left() - 6.0, inner.bottom()),
        egui::Align2::RIGHT_CENTER,
        format!("{min_v:.0}{unit}"),
        label_font,
        pal.text_muted,
    );
}

/// Compact horizontal Liquid Glass bar for RAM / VRAM / degradation signals.
pub fn glass_bar(
    ui: &mut egui::Ui,
    label: &str,
    value_text: &str,
    ratio: f32,
    color: Color32,
    pal: &Palette,
) {
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(label).size(11.3).color(pal.text_secondary));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new(value_text)
                    .monospace()
                    .size(11.0)
                    .color(pal.text_primary),
            );
        });
    });
    let width = ui.available_width().max(60.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, 6.5), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same(4), pal.track_bg);
    let clamped = ratio.clamp(0.0, 1.0);
    if clamped > 0.001 {
        let fill_w = (rect.width() * clamped).max(5.0);
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        painter.rect_filled(fill_rect, CornerRadius::same(4), color);
    }
}

/// Two-bar comparison chart (e.g. Cosine similar vs unrelated).
pub fn compare_bars(
    ui: &mut egui::Ui,
    a_label: &str,
    a_val: f32,
    b_label: &str,
    b_val: f32,
    pal: &Palette,
) {
    let max_v = a_val.max(b_val).max(0.01);
    glass_bar(
        ui,
        a_label,
        &format!("{a_val:.4}"),
        a_val / max_v,
        ACCENT_EMERALD,
        pal,
    );
    ui.add_space(4.0);
    glass_bar(
        ui,
        b_label,
        &format!("{b_val:.4}"),
        b_val / max_v,
        ACCENT_INDIGO,
        pal,
    );
}
