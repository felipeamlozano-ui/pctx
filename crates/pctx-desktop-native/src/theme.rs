//! Liquid Glass visual system for egui inspired by LanAPP & iOS 26.
//!
//! IMPORTANT: Always use `Color32::from_rgba_unmultiplied` (via `rgba(...)`)
//! instead of `from_rgba_premultiplied` when RGB > A, otherwise OpenGL glow
//! renders additive blown-out neon/white colors.

use eframe::egui::{
    self, Color32, CornerRadius, Frame, Margin, Pos2, Rect, Response, RichText, Sense, Stroke,
    StrokeKind, Vec2,
};

#[inline]
pub fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg_base: Color32,
    pub glass_panel: Color32,
    pub glass_card: Color32,
    pub glass_strong: Color32,
    pub glass_subtle: Color32,
    pub border: Color32,
    pub border_subtle: Color32,
    pub specular_top: Color32,
    pub text_primary: Color32,
    pub text_secondary: Color32,
    pub text_muted: Color32,
    pub chart_bg: Color32,
    pub chart_grid: Color32,
    pub track_bg: Color32,
    pub shadow: Color32,
}

impl Palette {
    pub fn dark() -> Self {
        Self {
            dark: true,
            bg_base: Color32::from_rgb(11, 17, 32), // #0b1120 (LanAPP dark)
            glass_panel: rgba(20, 28, 46, 224),
            glass_card: rgba(22, 30, 48, 212),
            glass_strong: rgba(34, 46, 72, 240),
            glass_subtle: rgba(255, 255, 255, 14),
            border: rgba(255, 255, 255, 28),
            border_subtle: rgba(255, 255, 255, 18),
            specular_top: rgba(255, 255, 255, 52),
            text_primary: Color32::from_rgb(248, 250, 252), // #f8fafc
            text_secondary: Color32::from_rgb(174, 188, 210),
            text_muted: Color32::from_rgb(122, 138, 164),
            chart_bg: rgba(9, 14, 26, 175),
            chart_grid: rgba(255, 255, 255, 18),
            track_bg: rgba(255, 255, 255, 26),
            shadow: rgba(0, 0, 0, 68),
        }
    }

    pub fn light() -> Self {
        Self {
            dark: false,
            bg_base: Color32::from_rgb(238, 243, 251), // #eef3fb (LanAPP light)
            glass_panel: rgba(255, 255, 255, 232),
            glass_card: rgba(255, 255, 255, 218),
            glass_strong: rgba(248, 250, 252, 248),
            glass_subtle: rgba(15, 23, 42, 12),
            border: rgba(15, 23, 42, 22),
            border_subtle: rgba(15, 23, 42, 14),
            specular_top: rgba(255, 255, 255, 220),
            text_primary: Color32::from_rgb(15, 23, 42), // #0f172a
            text_secondary: Color32::from_rgb(71, 85, 105),
            text_muted: Color32::from_rgb(100, 116, 139),
            chart_bg: rgba(241, 245, 249, 210),
            chart_grid: rgba(15, 23, 42, 16),
            track_bg: rgba(15, 23, 42, 20),
            shadow: rgba(15, 23, 42, 16),
        }
    }
}

// Brand & Semantic Accents (Rust orange + iOS system colors)
pub const ACCENT_RUST: Color32 = Color32::from_rgb(249, 115, 22); // #f97316
pub const ACCENT_BLUE: Color32 = Color32::from_rgb(10, 132, 255); // #0a84ff
pub const ACCENT_CYAN: Color32 = Color32::from_rgb(34, 211, 238); // #22d3ee
pub const ACCENT_EMERALD: Color32 = Color32::from_rgb(48, 209, 88); // #30d158
pub const ACCENT_INDIGO: Color32 = Color32::from_rgb(129, 140, 248); // #818cf8
pub const ACCENT_AMBER: Color32 = Color32::from_rgb(251, 191, 36); // #fbbf24
pub const ACCENT_ROSE: Color32 = Color32::from_rgb(255, 69, 58); // #ff453a

pub fn install_theme(ctx: &egui::Context, pal: &Palette) {
    let mut visuals = if pal.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    visuals.window_fill = pal.bg_base;
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.override_text_color = Some(pal.text_primary);
    visuals.faint_bg_color = pal.glass_subtle;
    visuals.extreme_bg_color = pal.chart_bg;
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 16,
        spread: 0,
        color: pal.shadow,
    };

    visuals.widgets.noninteractive.bg_fill = pal.glass_card;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal.border_subtle);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(12);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);

    visuals.widgets.inactive.bg_fill = pal.glass_subtle;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.border_subtle);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(10);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);

    visuals.widgets.hovered.bg_fill = pal.glass_strong;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(10);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);

    visuals.widgets.active.bg_fill = rgba(ACCENT_RUST.r(), ACCENT_RUST.g(), ACCENT_RUST.b(), 46);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, ACCENT_RUST);
    visuals.widgets.active.corner_radius = CornerRadius::same(10);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, pal.text_primary);

    visuals.selection.bg_fill = rgba(ACCENT_RUST.r(), ACCENT_RUST.g(), ACCENT_RUST.b(), 52);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_RUST);

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(10.0, 10.0);
    style.spacing.button_padding = Vec2::new(11.0, 5.5);
    style.spacing.window_margin = Margin::same(14);
    style.spacing.scroll.floating = true;
    style.spacing.scroll.bar_width = 5.0;
    ctx.set_style(style);
}

/// Paints a soft, restrained ambient glow backdrop (zero shaders, 0% idle CPU).
pub fn paint_ambient_backdrop(ui: &egui::Ui, rect: Rect, pal: &Palette) {
    let painter = ui.painter();
    painter.rect_filled(rect, 0.0, pal.bg_base);

    let (alpha_scale, blobs) = if pal.dark {
        (
            1.0_f32,
            [
                // Subtle Rust orange warmth top-left
                (
                    Pos2::new(rect.left() + rect.width() * 0.12, rect.top() + rect.height() * 0.08),
                    rect.width() * 0.34,
                    (234, 88, 12, 16_u8),
                ),
                // Deep royal blue glow top-right
                (
                    Pos2::new(rect.left() + rect.width() * 0.88, rect.top() + rect.height() * 0.16),
                    rect.width() * 0.36,
                    (37, 99, 235, 18_u8),
                ),
                // Soft indigo/violet glow bottom-center
                (
                    Pos2::new(rect.left() + rect.width() * 0.52, rect.top() + rect.height() * 0.96),
                    rect.width() * 0.40,
                    (99, 102, 241, 14_u8),
                ),
            ],
        )
    } else {
        (
            1.0_f32,
            [
                (
                    Pos2::new(rect.left() + rect.width() * 0.12, rect.top() + rect.height() * 0.08),
                    rect.width() * 0.34,
                    (249, 115, 22, 14_u8),
                ),
                (
                    Pos2::new(rect.left() + rect.width() * 0.88, rect.top() + rect.height() * 0.16),
                    rect.width() * 0.36,
                    (59, 130, 246, 16_u8),
                ),
                (
                    Pos2::new(rect.left() + rect.width() * 0.52, rect.top() + rect.height() * 0.96),
                    rect.width() * 0.40,
                    (139, 92, 246, 12_u8),
                ),
            ],
        )
    };

    // Smooth concentric feathered discs using valid unmultiplied alpha
    for (center, radius, (r, g, b, base_a)) in blobs {
        for (scale, weight) in [
            (1.0_f32, 0.25_f32),
            (0.80, 0.32),
            (0.60, 0.40),
            (0.42, 0.45),
            (0.26, 0.50),
        ] {
            let a = (base_a as f32 * weight * alpha_scale).round().clamp(1.0, 255.0) as u8;
            painter.circle_filled(center, radius * scale, rgba(r, g, b, a));
        }
    }
}

/// Draws a frosted Liquid Glass panel (used for topbar).
pub fn glass_panel<R>(
    ui: &mut egui::Ui,
    pal: &Palette,
    radius: u8,
    margin: Margin,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let inner = Frame::new()
        .fill(pal.glass_panel)
        .stroke(Stroke::new(1.0_f32, pal.border))
        .corner_radius(CornerRadius::same(radius))
        .inner_margin(margin)
        .show(ui, add_contents);

    let r = inner.response.rect;
    let painter = ui.painter();
    let inset = (radius as f32).min(r.width() * 0.25);
    painter.line_segment(
        [
            Pos2::new(r.left() + inset, r.top() + 1.0),
            Pos2::new(r.right() - inset, r.top() + 1.0),
        ],
        Stroke::new(1.0_f32, pal.specular_top),
    );
    inner.inner
}

/// Draws a frosted Liquid Glass card with soft top specular edge.
pub fn glass_card<R>(
    ui: &mut egui::Ui,
    pal: &Palette,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    glass_panel(ui, pal, 16, Margin::same(14), add_contents)
}

/// Draws a compact Liquid Glass status pill with live dot.
pub fn status_pill(ui: &mut egui::Ui, label: &str, color: Color32, pal: &Palette) {
    let fill = rgba(color.r(), color.g(), color.b(), if pal.dark { 34 } else { 28 });
    let border = rgba(color.r(), color.g(), color.b(), if pal.dark { 105 } else { 90 });
    let text_col = if pal.dark {
        pal.text_primary
    } else {
        Color32::from_rgb(
            color.r().saturating_sub(35),
            color.g().saturating_sub(35),
            color.b().saturating_sub(35),
        )
    };
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 3.2, color);
                ui.label(RichText::new(label).size(11.5).strong().color(text_col));
            });
        });
}

/// LanAPP-style segmented tab button inside a pill container.
pub fn seg_tab(ui: &mut egui::Ui, label: &str, selected: bool, pal: &Palette) -> Response {
    let font_id = egui::FontId::proportional(12.2);
    let text_w = ui.fonts(|f| {
        f.layout_no_wrap(label.to_string(), font_id.clone(), pal.text_primary)
            .size()
            .x
    });
    let width = (text_w + 26.0).max(66.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());

    let fill = if selected {
        pal.glass_strong
    } else if resp.hovered() {
        pal.glass_subtle
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if selected {
        Stroke::new(1.0_f32, pal.border)
    } else {
        Stroke::NONE
    };
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(10), fill, stroke, StrokeKind::Inside);
    if selected {
        painter.line_segment(
            [
                Pos2::new(rect.left() + 10.0, rect.top() + 0.8),
                Pos2::new(rect.right() - 10.0, rect.top() + 0.8),
            ],
            Stroke::new(1.0_f32, pal.specular_top),
        );
    }
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        font_id,
        if selected {
            pal.text_primary
        } else {
            pal.text_secondary
        },
    );
    resp
}

/// Clean rounded button with optional accent tint.
pub fn glass_button(
    ui: &mut egui::Ui,
    label: &str,
    accent: Option<Color32>,
    pal: &Palette,
) -> Response {
    let (fill, stroke, text_col) = match accent {
        Some(c) => (
            rgba(c.r(), c.g(), c.b(), if pal.dark { 40 } else { 26 }),
            Stroke::new(1.0_f32, rgba(c.r(), c.g(), c.b(), 125)),
            if pal.dark {
                pal.text_primary
            } else {
                Color32::from_rgb(
                    c.r().saturating_sub(30),
                    c.g().saturating_sub(30),
                    c.b().saturating_sub(30),
                )
            },
        ),
        None => (pal.glass_subtle, Stroke::new(1.0_f32, pal.border), pal.text_primary),
    };
    let btn = egui::Button::new(RichText::new(label).size(11.8).strong().color(text_col))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(10));
    ui.add(btn)
}

/// Draws a tiny brand badge icon matching the Rust-orange Liquid Glass app icon.
pub fn brand_badge(ui: &mut egui::Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(Vec2::splat(size), Sense::hover());
    let painter = ui.painter();
    painter.rect_filled(rect, CornerRadius::same((size * 0.30) as u8), ACCENT_RUST);
    painter.rect_stroke(
        rect,
        CornerRadius::same((size * 0.30) as u8),
        Stroke::new(1.0_f32, rgba(255, 255, 255, 95)),
        StrokeKind::Inside,
    );
    // Crisp specular top sheen
    let gloss = Rect::from_min_max(
        Pos2::new(rect.left() + 3.0, rect.top() + 2.0),
        Pos2::new(rect.right() - 3.0, rect.center().y - 1.0),
    );
    painter.rect_filled(gloss, CornerRadius::same((size * 0.20) as u8), rgba(255, 255, 255, 42));
    // Diamond glyph inside
    let c = rect.center();
    let d = size * 0.22;
    let pts = vec![
        Pos2::new(c.x, c.y - d),
        Pos2::new(c.x + d, c.y),
        Pos2::new(c.x, c.y + d),
        Pos2::new(c.x - d, c.y),
    ];
    painter.add(egui::Shape::convex_polygon(pts, Color32::WHITE, Stroke::NONE));
}
