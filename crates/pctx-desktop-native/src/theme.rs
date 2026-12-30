//! Real optical-blur Apple iOS 26 / macOS Tahoe Liquid Glass engine for egui.
//!
//! Uses a pre-baked Gaussian-blurred wallpaper texture mapped screen-space UV
//! inside every rounded glass surface (zero GPU shader cost, 0% idle CPU, genuine
//! frosted refraction matching Apple's `CABackdropLayer`).

use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, Frame, Margin, Pos2, Rect, Response, RichText, Sense,
    Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2,
};

#[inline]
pub fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

pub const TEXT_PRIMARY: Color32 = Color32::from_rgb(248, 250, 255);
pub const TEXT_SECONDARY: Color32 = Color32::from_rgb(194, 204, 224);
pub const TEXT_MUTED: Color32 = Color32::from_rgb(138, 150, 174);

pub const ACCENT_RUST: Color32 = Color32::from_rgb(249, 115, 22);
pub const ACCENT_BLUE: Color32 = Color32::from_rgb(64, 156, 255);
pub const ACCENT_CYAN: Color32 = Color32::from_rgb(90, 200, 250);
pub const ACCENT_EMERALD: Color32 = Color32::from_rgb(48, 209, 88);
pub const ACCENT_INDIGO: Color32 = Color32::from_rgb(139, 148, 255);
pub const ACCENT_AMBER: Color32 = Color32::from_rgb(255, 214, 10);
pub const ACCENT_ROSE: Color32 = Color32::from_rgb(255, 69, 58);

pub struct GlassAssets {
    pub backdrop: TextureHandle,
    pub backdrop_blur: TextureHandle,
    pub brand_icon: TextureHandle,
}

impl GlassAssets {
    pub fn load(ctx: &egui::Context) -> Self {
        let backdrop = decode_texture(ctx, "pctx_backdrop", include_bytes!("../assets/backdrop.jpg"));
        let backdrop_blur = decode_texture(
            ctx,
            "pctx_backdrop_blur",
            include_bytes!("../assets/backdrop_blur.jpg"),
        );
        let brand_icon = decode_texture(
            ctx,
            "pctx_brand_icon",
            include_bytes!("../assets/brand_96.png"),
        );
        Self {
            backdrop,
            backdrop_blur,
            brand_icon,
        }
    }
}

fn decode_texture(ctx: &egui::Context, name: &str, bytes: &[u8]) -> TextureHandle {
    let img = image::load_from_memory(bytes)
        .expect("embedded asset decode failed")
        .to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color_image = ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    ctx.load_texture(name, color_image, TextureOptions::LINEAR)
}

pub fn install_theme(ctx: &egui::Context) {
    let mut visuals = egui::Visuals::dark();
    visuals.window_fill = Color32::from_rgb(6, 7, 11);
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.override_text_color = Some(TEXT_PRIMARY);
    visuals.faint_bg_color = rgba(255, 255, 255, 10);
    visuals.extreme_bg_color = rgba(8, 10, 18, 160);
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 8],
        blur: 22,
        spread: 0,
        color: rgba(0, 0, 0, 130),
    };

    visuals.widgets.noninteractive.bg_fill = rgba(255, 255, 255, 12);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, rgba(255, 255, 255, 28));
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(12);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);

    visuals.widgets.inactive.bg_fill = rgba(255, 255, 255, 14);
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, rgba(255, 255, 255, 30));
    visuals.widgets.inactive.corner_radius = CornerRadius::same(12);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);

    visuals.widgets.hovered.bg_fill = rgba(255, 255, 255, 28);
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, rgba(255, 255, 255, 68));
    visuals.widgets.hovered.corner_radius = CornerRadius::same(12);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);

    visuals.widgets.active.bg_fill = rgba(249, 115, 22, 52);
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, rgba(249, 115, 22, 160));
    visuals.widgets.active.corner_radius = CornerRadius::same(12);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT_PRIMARY);

    visuals.selection.bg_fill = rgba(249, 115, 22, 64);
    visuals.selection.stroke = Stroke::new(1.0_f32, ACCENT_RUST);
    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(10.0, 10.0);
    style.spacing.button_padding = Vec2::new(11.0, 5.5);
    style.spacing.window_margin = Margin::same(0);
    style.spacing.scroll.floating = true;
    style.spacing.scroll.bar_width = 4.0;
    ctx.set_style(style);
}

/// Paints the full-bleed sharp flowing Liquid Glass wallpaper behind everything.
pub fn paint_wallpaper(ui: &egui::Ui, full_rect: Rect, assets: &GlassAssets) {
    let painter = ui.painter();
    painter.rect_filled(full_rect, 0.0, Color32::from_rgb(6, 7, 11));
    painter.image(
        assets.backdrop.id(),
        full_rect,
        Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
        Color32::WHITE,
    );
}

/// Computes normalized screen-space UV coordinates so the blurred texture inside
/// a card lines up optically with the sharp wallpaper behind it.
#[inline]
fn screen_uv(rect: Rect, full_rect: Rect) -> Rect {
    let w = full_rect.width().max(1.0);
    let h = full_rect.height().max(1.0);
    Rect::from_min_max(
        Pos2::new(
            ((rect.left() - full_rect.left()) / w).clamp(0.0, 1.0),
            ((rect.top() - full_rect.top()) / h).clamp(0.0, 1.0),
        ),
        Pos2::new(
            ((rect.right() - full_rect.left()) / w).clamp(0.0, 1.0),
            ((rect.bottom() - full_rect.top()) / h).clamp(0.0, 1.0),
        ),
    )
}

/// Draws the authentic iOS 26 / macOS Tahoe frosted Liquid Glass surface behind a rect.
#[allow(dead_code)]
pub fn paint_liquid_glass(
    ui: &egui::Ui,
    rect: Rect,
    full_rect: Rect,
    radius: u8,
    assets: &GlassAssets,
    tint_alpha: u8,
    accent_rim: Option<Color32>,
) {
    let painter = ui.painter();
    let cr = CornerRadius::same(radius);

    // 1. Soft floating ambient drop shadow
    let shadow_rect = rect.translate(Vec2::new(0.0, 6.0)).expand(1.0);
    painter.rect_filled(shadow_rect, CornerRadius::same(radius.saturating_add(1)), rgba(0, 0, 0, 62));

    // 2. Real Gaussian-blurred backdrop texture mapped to exact screen UV
    let uv = screen_uv(rect, full_rect);
    egui::Image::new(&assets.backdrop_blur)
        .uv(uv)
        .corner_radius(cr)
        .tint(rgba(255, 255, 255, 215))
        .paint_at(ui, rect);

    // 3. Smoked translucent glass veil for crisp readability
    painter.rect_filled(rect, cr, rgba(16, 20, 32, tint_alpha));

    // 4. Delicate white inner frost sheen (upper half only)
    let frost_h = (rect.height() * 0.48).min(64.0);
    let frost_rect = Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.top() + frost_h));
    painter.rect_filled(
        frost_rect,
        CornerRadius {
            nw: radius,
            ne: radius,
            sw: 0,
            se: 0,
        },
        rgba(255, 255, 255, 11),
    );

    // 5. Outer subtle rim border (or tinted active accent rim)
    let outer_rim = match accent_rim {
        Some(c) => rgba(c.r(), c.g(), c.b(), 155),
        None => rgba(255, 255, 255, 44),
    };
    painter.rect_stroke(rect, cr, Stroke::new(1.0_f32, outer_rim), StrokeKind::Inside);

    // 6. Specular refraction highlights (top bright edge + bottom softer edge)
    let inset = (radius as f32 * 0.85).min(rect.width() * 0.25);
    if rect.width() > inset * 2.0 + 4.0 {
        painter.line_segment(
            [
                Pos2::new(rect.left() + inset, rect.top() + 0.9),
                Pos2::new(rect.right() - inset, rect.top() + 0.9),
            ],
            Stroke::new(1.1_f32, rgba(255, 255, 255, 118)),
        );
        painter.line_segment(
            [
                Pos2::new(rect.left() + inset, rect.bottom() - 0.9),
                Pos2::new(rect.right() - inset, rect.bottom() - 0.9),
            ],
            Stroke::new(0.9_f32, rgba(255, 255, 255, 46)),
        );
    }
}

/// Container helper that renders a real frosted Liquid Glass panel around any egui content.
pub fn glass_panel<R>(
    ui: &mut egui::Ui,
    full_rect: Rect,
    assets: &GlassAssets,
    radius: u8,
    margin: Margin,
    tint_alpha: u8,
    accent_rim: Option<Color32>,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> (egui::Response, R) {
    // Allocate a background shape slot BEFORE painting child content so glass sits underneath
    let bg_idx = ui.painter().add(egui::Shape::Noop);
    let inner = Frame::new()
        .fill(Color32::TRANSPARENT)
        .inner_margin(margin)
        .show(ui, add_contents);

    let rect = inner.response.rect;
    // Draw glass layers into a temporary painter shape list, then swap onto background slot
    let mut shapes = Vec::with_capacity(8);
    let cr = CornerRadius::same(radius);

    // Drop shadow
    let shadow_rect = rect.translate(Vec2::new(0.0, 5.0)).expand(1.0);
    shapes.push(egui::Shape::rect_filled(
        shadow_rect,
        CornerRadius::same(radius.saturating_add(1)),
        rgba(0, 0, 0, 68),
    ));

    // Blurred UV-aligned backdrop texture inside rounded rect
    let uv = screen_uv(rect, full_rect);
    let mut rect_shape = egui::epaint::RectShape::filled(rect, cr, rgba(255, 255, 255, 222));
    rect_shape.brush = Some(std::sync::Arc::new(egui::epaint::Brush {
        fill_texture_id: assets.backdrop_blur.id(),
        uv,
    }));
    shapes.push(egui::Shape::Rect(rect_shape));

    // Smoked translucent glass veil
    shapes.push(egui::Shape::rect_filled(rect, cr, rgba(16, 20, 34, tint_alpha)));

    // Delicate top frost sheen
    let frost_h = (rect.height() * 0.42).min(56.0);
    shapes.push(egui::Shape::rect_filled(
        Rect::from_min_max(rect.min, Pos2::new(rect.right(), rect.top() + frost_h)),
        CornerRadius {
            nw: radius,
            ne: radius,
            sw: 0,
            se: 0,
        },
        rgba(255, 255, 255, 10),
    ));

    // Outer glass rim
    let outer_rim = match accent_rim {
        Some(c) => rgba(c.r(), c.g(), c.b(), 155),
        None => rgba(255, 255, 255, 48),
    };
    shapes.push(egui::Shape::rect_stroke(
        rect,
        cr,
        Stroke::new(1.0_f32, outer_rim),
        StrokeKind::Inside,
    ));

    // Top + bottom specular refraction edges
    let inset = (radius as f32 * 0.85).min(rect.width() * 0.25);
    if rect.width() > inset * 2.0 + 4.0 {
        shapes.push(egui::Shape::line_segment(
            [
                Pos2::new(rect.left() + inset, rect.top() + 0.9),
                Pos2::new(rect.right() - inset, rect.top() + 0.9),
            ],
            Stroke::new(1.1_f32, rgba(255, 255, 255, 128)),
        ));
        shapes.push(egui::Shape::line_segment(
            [
                Pos2::new(rect.left() + inset, rect.bottom() - 0.9),
                Pos2::new(rect.right() - inset, rect.bottom() - 0.9),
            ],
            Stroke::new(0.9_f32, rgba(255, 255, 255, 50)),
        ));
    }

    ui.painter().set(bg_idx, egui::Shape::Vec(shapes));
    (inner.response, inner.inner)
}

/// Primary frosted card (Apple iOS 26 squircle 22px radius).
pub fn glass_card<R>(
    ui: &mut egui::Ui,
    full_rect: Rect,
    assets: &GlassAssets,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    glass_panel(ui, full_rect, assets, 22, Margin::same(15), 118, None, add_contents).1
}

/// Compact frosted status pill with live indicator dot.
pub fn status_pill(ui: &mut egui::Ui, label: &str, color: Color32) {
    let fill = rgba(color.r(), color.g(), color.b(), 36);
    let border = rgba(color.r(), color.g(), color.b(), 120);
    let inner = Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(Margin::symmetric(10, 4))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                let c = dot_rect.center();
                ui.painter().circle_filled(c, 4.6, rgba(color.r(), color.g(), color.b(), 65));
                ui.painter().circle_filled(c, 2.8, color);
                ui.label(RichText::new(label).size(11.3).strong().color(TEXT_PRIMARY));
            });
        });
    let r = inner.response.rect;
    ui.painter().line_segment(
        [
            Pos2::new(r.left() + 10.0, r.top() + 0.8),
            Pos2::new(r.right() - 10.0, r.top() + 0.8),
        ],
        Stroke::new(0.8_f32, rgba(255, 255, 255, 76)),
    );
}

/// iOS 26 floating pill segmented tab.
pub fn seg_tab(ui: &mut egui::Ui, label: &str, selected: bool) -> Response {
    let font_id = egui::FontId::proportional(12.2);
    let text_w = ui.fonts(|f| {
        f.layout_no_wrap(label.to_string(), font_id.clone(), TEXT_PRIMARY)
            .size()
            .x
    });
    let width = (text_w + 26.0).max(66.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(width, 28.0), Sense::click());

    let fill = if selected {
        rgba(255, 255, 255, 38)
    } else if resp.hovered() {
        rgba(255, 255, 255, 18)
    } else {
        Color32::TRANSPARENT
    };
    let stroke = if selected {
        Stroke::new(1.0_f32, rgba(255, 255, 255, 92))
    } else {
        Stroke::NONE
    };
    let painter = ui.painter();
    painter.rect(rect, CornerRadius::same(14), fill, stroke, StrokeKind::Inside);
    if selected {
        painter.line_segment(
            [
                Pos2::new(rect.left() + 12.0, rect.top() + 0.8),
                Pos2::new(rect.right() - 12.0, rect.top() + 0.8),
            ],
            Stroke::new(0.9_f32, rgba(255, 255, 255, 150)),
        );
    }
    painter.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        font_id,
        if selected { TEXT_PRIMARY } else { TEXT_SECONDARY },
    );
    resp
}

/// Rounded translucent iOS pill button.
pub fn glass_button(ui: &mut egui::Ui, label: &str, accent: Option<Color32>) -> Response {
    let (fill, stroke) = match accent {
        Some(c) => (
            rgba(c.r(), c.g(), c.b(), 44),
            Stroke::new(1.0_f32, rgba(c.r(), c.g(), c.b(), 140)),
        ),
        None => (rgba(255, 255, 255, 16), Stroke::new(1.0_f32, rgba(255, 255, 255, 48))),
    };
    let btn = egui::Button::new(RichText::new(label).size(11.6).strong().color(TEXT_PRIMARY))
        .fill(fill)
        .stroke(stroke)
        .corner_radius(CornerRadius::same(14));
    ui.add(btn)
}
