//! Apple iOS 26 / macOS Tahoe inspired minimalist 2D charts & dotted glass meters.

use crate::theme::{
    rgba, ACCENT_EMERALD, ACCENT_INDIGO, TEXT_MUTED, TEXT_PRIMARY, TEXT_SECONDARY,
};
use eframe::egui::{self, Color32, CornerRadius, Pos2, Rect, Sense, Shape, Stroke, StrokeKind, Vec2};
use std::f32::consts::TAU;

/// Minimal Apple Watch / iOS widget circular progress ring (like reference #4).
pub fn health_ring(
    ui: &mut egui::Ui,
    size: f32,
    ratio: f32,
    center_text: &str,
    sub_text: &str,
    color: Color32,
) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    let center = rect.center();
    let radius = size * 0.40;
    let thickness = (size * 0.082).max(7.0);

    // Subtle frosted track
    painter.circle_stroke(center, radius, Stroke::new(thickness, rgba(255, 255, 255, 26)));

    let clamped = ratio.clamp(0.0, 1.0);
    if clamped > 0.01 {
        let steps = 64;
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
        // Soft optical halo
        painter.add(Shape::line(
            pts.clone(),
            Stroke::new(thickness + 5.0, rgba(color.r(), color.g(), color.b(), 38)),
        ));
        painter.add(Shape::line(pts, Stroke::new(thickness, color)));

        // Glowing rounded end cap
        let tip_a = start_angle + sweep;
        let tip = Pos2::new(
            center.x + tip_a.cos() * radius,
            center.y + tip_a.sin() * radius,
        );
        painter.circle_filled(tip, thickness * 0.56, rgba(color.r(), color.g(), color.b(), 95));
        painter.circle_filled(tip, thickness * 0.36, Color32::WHITE);
    }

    painter.text(
        Pos2::new(center.x, center.y - 6.0),
        egui::Align2::CENTER_CENTER,
        center_text,
        egui::FontId::proportional(size * 0.23),
        TEXT_PRIMARY,
    );
    painter.text(
        Pos2::new(center.x, center.y + size * 0.16),
        egui::Align2::CENTER_CENTER,
        sub_text,
        egui::FontId::proportional(10.5),
        TEXT_SECONDARY,
    );
}

/// Smooth luminous 2D area + line chart over translucent dark glass.
pub fn area_line_chart(
    ui: &mut egui::Ui,
    values: &[f32],
    height: f32,
    line_color: Color32,
    unit: &str,
) {
    let width = ui.available_width().max(160.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter();

    painter.rect(
        rect,
        CornerRadius::same(16),
        rgba(8, 12, 24, 92),
        Stroke::new(1.0_f32, rgba(255, 255, 255, 26)),
        StrokeKind::Inside,
    );

    let inner = Rect::from_min_max(
        Pos2::new(rect.left() + 40.0, rect.top() + 14.0),
        Pos2::new(rect.right() - 14.0, rect.bottom() - 14.0),
    );

    for i in 0..=3 {
        let y = inner.top() + inner.height() * (i as f32 / 3.0);
        painter.line_segment(
            [Pos2::new(inner.left(), y), Pos2::new(inner.right(), y)],
            Stroke::new(1.0_f32, rgba(255, 255, 255, 16)),
        );
    }

    if values.len() < 2 {
        painter.text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            "Coletando telemetria em tempo real...",
            egui::FontId::proportional(11.4),
            TEXT_MUTED,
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
    painter.add(Shape::convex_polygon(
        area_pts,
        rgba(line_color.r(), line_color.g(), line_color.b(), 44),
        Stroke::NONE,
    ));

    painter.add(Shape::line(
        line_pts.clone(),
        Stroke::new(5.0_f32, rgba(line_color.r(), line_color.g(), line_color.b(), 46)),
    ));
    painter.add(Shape::line(line_pts.clone(), Stroke::new(2.0_f32, line_color)));

    if let Some(&last) = line_pts.last() {
        painter.circle_filled(last, 6.0, rgba(line_color.r(), line_color.g(), line_color.b(), 72));
        painter.circle_filled(last, 3.2, Color32::WHITE);
    }

    let font = egui::FontId::monospace(9.6);
    painter.text(
        Pos2::new(inner.left() - 6.0, inner.top()),
        egui::Align2::RIGHT_CENTER,
        format!("{max_v:.0}{unit}"),
        font.clone(),
        TEXT_MUTED,
    );
    painter.text(
        Pos2::new(inner.left() - 6.0, inner.bottom()),
        egui::Align2::RIGHT_CENTER,
        format!("{min_v:.0}{unit}"),
        font,
        TEXT_MUTED,
    );
}

/// iOS 26 dotted glass capsule meter (inspired by reference #3 Volume/Theme bars!).
pub fn glass_meter(
    ui: &mut egui::Ui,
    label: &str,
    value_text: &str,
    ratio: f32,
    color: Color32,
) {
    let width = ui.available_width().max(120.0);
    let height = 34.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(width, height), Sense::hover());
    let painter = ui.painter();

    // Pill capsule housing
    let cr = CornerRadius::same(17);
    painter.rect_filled(rect, cr, rgba(255, 255, 255, 16));
    painter.rect_stroke(rect, cr, Stroke::new(1.0_f32, rgba(255, 255, 255, 36)), StrokeKind::Inside);

    // Subtle dotted tick marks across the middle
    let dots = 7;
    let track_l = rect.left() + 92.0;
    let track_r = rect.right() - 66.0;
    if track_r > track_l + 20.0 {
        for i in 0..dots {
            let t = i as f32 / (dots - 1) as f32;
            let x = track_l + t * (track_r - track_l);
            painter.circle_filled(Pos2::new(x, rect.center().y), 1.6, rgba(255, 255, 255, 58));
        }
    }

    // Active filled capsule thumb overlay
    let clamped = ratio.clamp(0.0, 1.0);
    if clamped > 0.002 {
        let fill_w = (rect.width() * clamped).clamp(32.0, rect.width());
        let fill_rect = Rect::from_min_size(rect.min, Vec2::new(fill_w, rect.height()));
        painter.rect_filled(
            fill_rect,
            cr,
            rgba(color.r(), color.g(), color.b(), 54),
        );
        painter.rect_stroke(
            fill_rect,
            cr,
            Stroke::new(1.0_f32, rgba(255, 255, 255, 78)),
            StrokeKind::Inside,
        );
        // Tiny vertical glass thumb bar
        painter.line_segment(
            [
                Pos2::new(fill_rect.right() - 9.0, fill_rect.center().y - 6.0),
                Pos2::new(fill_rect.right() - 9.0, fill_rect.center().y + 6.0),
            ],
            Stroke::new(2.0_f32, Color32::WHITE),
        );
    }

    // Label left & crisp value right
    painter.text(
        Pos2::new(rect.left() + 14.0, rect.center().y),
        egui::Align2::LEFT_CENTER,
        label,
        egui::FontId::proportional(11.6),
        TEXT_PRIMARY,
    );
    painter.text(
        Pos2::new(rect.right() - 14.0, rect.center().y),
        egui::Align2::RIGHT_CENTER,
        value_text,
        egui::FontId::monospace(11.0),
        TEXT_PRIMARY,
    );
}

/// Two-meter semantic cosine comparison.
pub fn compare_bars(ui: &mut egui::Ui, a_label: &str, a_val: f32, b_label: &str, b_val: f32) {
    let max_v = a_val.max(b_val).max(0.01);
    glass_meter(ui, a_label, &format!("{a_val:.4}"), a_val / max_v, ACCENT_EMERALD);
    ui.add_space(6.0);
    glass_meter(ui, b_label, &format!("{b_val:.4}"), b_val / max_v, ACCENT_INDIGO);
}
