//! Liquid Glass (iOS 26 inspired) visual system for egui.

use eframe::egui::{
    self, Color32, CornerRadius, Frame, Margin, Pos2, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, Vec2,
};

pub const BG_DEEP: Color32 = Color32::from_rgb(8, 11, 20);
pub const GLASS_FILL: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 14);
pub const GLASS_FILL_STRONG: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 24);
pub const GLASS_BORDER_TOP: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 58);
pub const GLASS_BORDER_SOFT: Color32 = Color32::from_rgba_premultiplied(255, 255, 255, 26);

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(245, 248, 255);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgba_premultiplied(200, 212, 232, 180);
pub const TEXT_MUTED: Color32 = Color32::from_rgba_premultiplied(160, 174, 198, 140);

pub const ACCENT_CYAN: Color32 = Color32::from_rgb(56, 210, 245);
pub const ACCENT_EMERALD: Color32 = Color32::from_rgb(52, 211, 153);
pub const ACCENT_INDIGO: Color32 = Color32::from_rgb(129, 140, 248);
pub const ACCENT_AMBER: Color32 = Color32::from_rgb(251, 191, 36);
pub const ACCENT_ROSE: Color32 = Color32::from_rgb(251, 113, 133);

pub fn install_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = BG_DEEP;
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.widgets.noninteractive.bg_fill = GLASS_FILL;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, GLASS_BORDER_SOFT);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(12);
    visuals.widgets.inactive.bg_fill = GLASS_FILL;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0, GLASS_BORDER_SOFT);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(10);
    visuals.widgets.hovered.bg_fill = GLASS_FILL_STRONG;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0, GLASS_BORDER_TOP);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(10);
    visuals.widgets.active.bg_fill = Color32::from_rgba_premultiplied(56, 210, 245, 55);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0, ACCENT_CYAN);
    visuals.widgets.active.corner_radius = CornerRadius::same(10);
    visuals.selection.bg_fill = Color32::from_rgba_premultiplied(56, 210, 245, 65);
    visuals.selection.stroke = Stroke::new(1.0, ACCENT_CYAN);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(10.0, 10.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.window_margin = Margin::same(16);
    ctx.set_style(style);
}

/// Paints the layered ambient aurora behind the Liquid Glass surfaces.
pub fn paint_aurora_backdrop(ui: &egui::Ui, rect: Rect) {
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, BG_DEEP);

    // Soft layered radial glow discs (zero shader overhead, silky 60 FPS)
    let blobs = [
        (
            Pos2::new(rect.left() + rect.width() * 0.14, rect.top() + rect.height() * 0.12),
            rect.width() * 0.34,
            Color32::from_rgba_premultiplied(6, 182, 212, 28),
        ),
        (
            Pos2::new(rect.left() + rect.width() * 0.86, rect.top() + rect.height() * 0.18),
            rect.width() * 0.30,
            Color32::from_rgba_premultiplied(99, 102, 241, 30),
        ),
        (
            Pos2::new(rect.left() + rect.width() * 0.56, rect.top() + rect.height() * 0.92),
            rect.width() * 0.36,
            Color32::from_rgba_premultiplied(16, 185, 129, 22),
        ),
    ];

    for (center, radius, color) in blobs {
        for ring in [1.0_f32, 0.72, 0.48, 0.28] {
            let alpha = (color.a() as f32 * (1.08 - ring * 0.55)) as u8;
            let c = Color32::from_rgba_premultiplied(color.r(), color.g(), color.b(), alpha);
            painter.circle_filled(center, radius * ring, c);
        }
    }
}

/// Draws a frosted Liquid Glass card with specular top highlight.
pub fn glass_card<R>(ui: &mut egui::Ui, add_contents: impl FnOnce(&mut egui::Ui) -> R) -> R {
    let inner = Frame::new()
        .fill(GLASS_FILL)
        .stroke(Stroke::new(1.0, GLASS_BORDER_SOFT))
        .corner_radius(CornerRadius::same(18))
        .inner_margin(Margin::same(16))
        .show(ui, add_contents);

    let r = inner.response.rect;
    // Top specular glass highlight edge
    let painter = ui.painter();
    painter.line_segment(
        [Pos2::new(r.left() + 18.0, r.top() + 0.8), Pos2::new(r.right() - 18.0, r.top() + 0.8)],
        Stroke::new(1.0, GLASS_BORDER_TOP),
    );
    inner.inner
}

/// Draws a compact Liquid Glass status pill.
pub fn status_pill(ui: &mut egui::Ui, label: &str, color: Color32) {
    let fill = Color32::from_rgba_premultiplied(color.r(), color.g(), color.b(), 28);
    let border = Color32::from_rgba_premultiplied(color.r(), color.g(), color.b(), 90);
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0, border))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 3.2, color);
                ui.label(RichText::new(label).size(11.5).strong().color(TEXT_PRIMARY));
            });
        });
}

/// iOS-style Liquid Glass segmented pill button.
pub fn pill_tab(ui: &mut egui::Ui, label: &str, selected: bool) -> Response {
    let desired = Vec2::new(ui.fonts(|f| f.glyph_width(&egui::FontId::proportional(12.5), 'a')) * (label.len() as f32 * 1.15 + 3.2), 28.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(desired.x.max(66.0), 28.0), Sense::click());

    let fill = if selected {
        Color32::from_rgba_premultiplied(255, 255, 255, 34)
    } else if resp.hovered() {
        Color32::from_rgba_premultiplied(255, 255, 255, 16)
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if selected {
        Stroke::new(1.0, GLASS_BORDER_TOP)
    } else {
        Stroke::NONE
    };
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(14), fill, stroke, StrokeKind::Inside);
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        egui::FontId::proportional(12.0),
        if selected { TEXT_PRIMARY } else { TEXT_SECONDARY },
    );
    resp
}

pub fn glass_button(ui: &mut egui::Ui, label: &str, accent: Option<Color32>) -> Response {
    let (fill, stroke, text_col) = match accent {
        Some(c) => (
            Color32::from_rgba_premultiplied(c.r(), c.g(), c.b(), 44),
            Stroke::new(1.0, Color32::from_rgba_premultiplied(c.r(), c.g(), c.b(), 140)),
            TEXT_PRIMARY,
        ),
        None => (GLASS_FILL, Stroke::new(1.0, GLASS_BORDER_SOFT), TEXT_PRIMARY),
    };
    let btn = egui::Button::new(RichText::new(label).size(12.0).strong().color(text_col))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(12));
    ui.add(btn)
}
