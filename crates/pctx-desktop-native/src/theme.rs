//! Clean, airy, macOS/LanAPP-inspired visual system for egui.
//! Light mode by default (matching LanAPP's `#eef3fb` frosted look),
//! with a crisp Dark mode toggle (`#0b1120`).

use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, Frame, Margin, Pos2, Rect, Response, RichText, Sense,
    Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2,
};

#[inline]
pub fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

#[derive(Debug, Clone, Copy)]
pub struct Palette {
    pub dark: bool,
    pub bg_base: Color32,
    pub surface: Color32,
    pub surface_alt: Color32,
    pub seg_track: Color32,
    pub seg_active: Color32,
    pub border: Color32,
    pub divider: Color32,
    pub text: Color32,
    pub muted: Color32,
    pub shadow: Color32,
    pub track_bg: Color32,
    pub accent_rust: Color32,
    pub accent_blue: Color32,
    pub accent_green: Color32,
    pub accent_amber: Color32,
    pub accent_red: Color32,
    pub accent_indigo: Color32,
}

impl Palette {
    pub fn light() -> Self {
        Self {
            dark: false,
            bg_base: Color32::from_rgb(238, 243, 251), // #eef3fb (LanAPP)
            surface: Color32::from_rgb(255, 255, 255),
            surface_alt: Color32::from_rgb(248, 250, 252),
            seg_track: Color32::from_rgb(235, 239, 246),
            seg_active: Color32::from_rgb(255, 255, 255),
            border: rgba(15, 23, 42, 22),
            divider: rgba(15, 23, 42, 16),
            text: Color32::from_rgb(15, 23, 42), // #0f172a
            muted: Color32::from_rgb(100, 116, 139), // #64748b
            shadow: rgba(15, 23, 42, 14),
            track_bg: Color32::from_rgb(226, 232, 240),
            accent_rust: Color32::from_rgb(234, 88, 12), // #ea580c
            accent_blue: Color32::from_rgb(0, 122, 255), // #007aff
            accent_green: Color32::from_rgb(52, 199, 89), // #34c759
            accent_amber: Color32::from_rgb(217, 119, 6),
            accent_red: Color32::from_rgb(255, 59, 48), // #ff3b30
            accent_indigo: Color32::from_rgb(99, 102, 241),
        }
    }

    pub fn dark() -> Self {
        Self {
            dark: true,
            bg_base: Color32::from_rgb(11, 17, 32), // #0b1120 (LanAPP dark)
            surface: Color32::from_rgb(22, 30, 48),
            surface_alt: Color32::from_rgb(15, 23, 42),
            seg_track: Color32::from_rgb(15, 22, 38),
            seg_active: Color32::from_rgb(36, 48, 74),
            border: rgba(255, 255, 255, 24),
            divider: rgba(255, 255, 255, 16),
            text: Color32::from_rgb(248, 250, 252), // #f8fafc
            muted: Color32::from_rgb(148, 163, 184), // #94a3b8
            shadow: rgba(0, 0, 0, 68),
            track_bg: rgba(255, 255, 255, 28),
            accent_rust: Color32::from_rgb(249, 115, 22),
            accent_blue: Color32::from_rgb(10, 132, 255),
            accent_green: Color32::from_rgb(48, 209, 88),
            accent_amber: Color32::from_rgb(251, 191, 36),
            accent_red: Color32::from_rgb(255, 69, 58),
            accent_indigo: Color32::from_rgb(129, 140, 248),
        }
    }
}

pub fn load_brand_icon(ctx: &egui::Context) -> TextureHandle {
    let bytes = include_bytes!("../assets/brand_96.png");
    let img = image::load_from_memory(bytes)
        .expect("brand_96.png decode failed")
        .to_rgba8();
    let size = [img.width() as usize, img.height() as usize];
    let color_image = ColorImage::from_rgba_unmultiplied(size, img.as_raw());
    ctx.load_texture("pctx_brand_icon", color_image, TextureOptions::LINEAR)
}

pub fn install_theme(ctx: &egui::Context, pal: &Palette) {
    let mut visuals = if pal.dark {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };

    visuals.window_fill = pal.bg_base;
    visuals.panel_fill = Color32::TRANSPARENT;
    visuals.override_text_color = Some(pal.text);
    visuals.faint_bg_color = pal.surface_alt;
    visuals.extreme_bg_color = pal.surface;
    visuals.hyperlink_color = pal.accent_blue;
    visuals.popup_shadow = egui::epaint::Shadow {
        offset: [0, 6],
        blur: 16,
        spread: 0,
        color: pal.shadow,
    };

    // Ensure ComboBox / buttons / TextEdit ALWAYS have crisp high-contrast colors
    visuals.widgets.noninteractive.bg_fill = pal.surface;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(10);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.text);

    visuals.widgets.inactive.bg_fill = pal.surface;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(10);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.text);

    visuals.widgets.hovered.bg_fill = pal.surface_alt;
    visuals.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.hovered.corner_radius = CornerRadius::same(10);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, pal.text);

    visuals.widgets.active.bg_fill = pal.seg_active;
    visuals.widgets.active.bg_stroke = Stroke::new(1.0_f32, pal.accent_rust);
    visuals.widgets.active.corner_radius = CornerRadius::same(10);
    visuals.widgets.active.fg_stroke = Stroke::new(1.0_f32, pal.text);

    visuals.widgets.open.bg_fill = pal.surface;
    visuals.widgets.open.bg_stroke = Stroke::new(1.0_f32, pal.accent_rust);
    visuals.widgets.open.corner_radius = CornerRadius::same(10);
    visuals.widgets.open.fg_stroke = Stroke::new(1.0_f32, pal.text);

    visuals.selection.bg_fill = rgba(pal.accent_blue.r(), pal.accent_blue.g(), pal.accent_blue.b(), 40);
    visuals.selection.stroke = Stroke::new(1.0_f32, pal.accent_blue);

    ctx.set_visuals(visuals);

    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = Vec2::new(10.0, 10.0);
    style.spacing.button_padding = Vec2::new(12.0, 6.0);
    style.spacing.window_margin = Margin::same(0);
    style.spacing.scroll.floating = false;
    style.spacing.scroll.bar_width = 6.0;
    ctx.set_style(style);
}

/// Paints the subtle, airy LanAPP background gradient washes.
pub fn paint_backdrop(ui: &egui::Ui, rect: Rect, pal: &Palette) {
    let p = ui.painter();
    p.rect_filled(rect, 0.0, pal.bg_base);

    let glows = if pal.dark {
        [
            (Pos2::new(rect.left() + rect.width() * 0.12, rect.top() + rect.height() * 0.10), rect.width() * 0.38, (37, 99, 235, 22_u8)),
            (Pos2::new(rect.left() + rect.width() * 0.88, rect.top() + rect.height() * 0.88), rect.width() * 0.38, (139, 92, 246, 18_u8)),
            (Pos2::new(rect.left() + rect.width() * 0.50, rect.top() + rect.height() * 0.45), rect.width() * 0.34, (234, 88, 12, 10_u8)),
        ]
    } else {
        [
            (Pos2::new(rect.left() + rect.width() * 0.10, rect.top() + rect.height() * 0.10), rect.width() * 0.40, (59, 130, 246, 18_u8)),
            (Pos2::new(rect.left() + rect.width() * 0.90, rect.top() + rect.height() * 0.90), rect.width() * 0.40, (168, 85, 247, 14_u8)),
            (Pos2::new(rect.left() + rect.width() * 0.50, rect.top() + rect.height() * 0.45), rect.width() * 0.36, (20, 184, 166, 10_u8)),
        ]
    };
    for (center, radius, (r, g, b, a)) in glows {
        for (s, w) in [(1.0_f32, 0.30_f32), (0.72, 0.38), (0.45, 0.48)] {
            let alpha = (a as f32 * w).round().clamp(1.0, 255.0) as u8;
            p.circle_filled(center, radius * s, rgba(r, g, b, alpha));
        }
    }
}

/// Full-width crisp white/dark card matching LanAPP `.glass-card`.
pub fn card<R>(
    ui: &mut egui::Ui,
    pal: &Palette,
    radius: u8,
    margin: Margin,
    add_contents: impl FnOnce(&mut egui::Ui) -> R,
) -> R {
    let target_w = ui.available_width().max(120.0);
    let bg_idx = ui.painter().add(egui::Shape::Noop);
    let inner = Frame::new()
        .fill(Color32::TRANSPARENT)
        .inner_margin(margin)
        .show(ui, |ui| {
            ui.set_min_width((target_w - (margin.left + margin.right) as f32).max(80.0));
            add_contents(ui)
        });

    let r = inner.response.rect;
    let cr = CornerRadius::same(radius);
    let shapes = vec![
        egui::Shape::rect_filled(
            r.translate(Vec2::new(0.0, 3.0)),
            cr,
            pal.shadow,
        ),
        egui::Shape::rect_filled(r, cr, pal.surface),
        egui::Shape::rect_stroke(r, cr, Stroke::new(1.0_f32, pal.border), StrokeKind::Inside),
    ];
    ui.painter().set(bg_idx, egui::Shape::Vec(shapes));
    inner.inner
}

/// Clean horizontal hairline divider inside cards (LanAPP settings rows).
pub fn row_divider(ui: &mut egui::Ui, pal: &Palette) {
    let w = ui.available_width().max(40.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
    ui.painter().line_segment(
        [Pos2::new(rect.left(), rect.center().y), Pos2::new(rect.right(), rect.center().y)],
        Stroke::new(1.0_f32, pal.divider),
    );
}

/// LanAPP segmented tab button inside `.seg-nav`.
pub fn seg_tab(ui: &mut egui::Ui, label: &str, selected: bool, pal: &Palette) -> Response {
    let font = egui::FontId::proportional(12.5);
    let text_w = ui.fonts(|f| f.layout_no_wrap(label.to_string(), font.clone(), pal.text).size().x);
    let w = (text_w + 28.0).max(74.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());

    let p = ui.painter();
    let cr = CornerRadius::same(10);
    if selected {
        p.rect_filled(rect.translate(Vec2::new(0.0, 1.5)), cr, pal.shadow);
        p.rect_filled(rect, cr, pal.seg_active);
        p.rect_stroke(rect, cr, Stroke::new(1.0_f32, pal.border), StrokeKind::Inside);
    } else if resp.hovered() {
        p.rect_filled(rect, cr, rgba(120, 120, 128, 22));
    }

    p.text(
        rect.center(),
        egui::Align2::CENTER_CENTER,
        label,
        font,
        if selected { pal.text } else { pal.muted },
    );
    resp
}

/// Full-width LanAPP segmented preset bar (just like `Mini-Popup Flutuante | Modo Silencioso | Desligado`).
pub fn segmented_bar<const N: usize>(
    ui: &mut egui::Ui,
    options: [(&str, &str); N],
    active_idx: Option<usize>,
    pal: &Palette,
) -> Option<usize> {
    let mut clicked = None;
    let total_w = ui.available_width().max(240.0);
    let pad = 4.0;
    let seg_w = (total_w - pad * 2.0) / N as f32;
    let h = 40.0;
    let (bar_rect, _) = ui.allocate_exact_size(Vec2::new(total_w, h), Sense::hover());

    let p = ui.painter();
    let outer_cr = CornerRadius::same(12);
    p.rect_filled(bar_rect, outer_cr, pal.seg_track);
    p.rect_stroke(bar_rect, outer_cr, Stroke::new(1.0_f32, pal.border), StrokeKind::Inside);

    for (i, (label, _sub)) in options.iter().enumerate() {
        let seg_rect = Rect::from_min_size(
            Pos2::new(bar_rect.left() + pad + seg_w * i as f32, bar_rect.top() + pad),
            Vec2::new(seg_w, h - pad * 2.0),
        );
        let resp = ui.interact(seg_rect, ui.id().with(("seg_bar", i)), Sense::click());
        let is_active = active_idx == Some(i);
        let seg_cr = CornerRadius::same(9);

        if is_active {
            p.rect_filled(seg_rect.translate(Vec2::new(0.0, 1.5)), seg_cr, pal.shadow);
            p.rect_filled(seg_rect, seg_cr, pal.seg_active);
            p.rect_stroke(seg_rect, seg_cr, Stroke::new(1.0_f32, pal.border), StrokeKind::Inside);
            // Crisp painted dot indicator (never a missing Unicode glyph!)
            let dot_pos = Pos2::new(seg_rect.left() + 14.0, seg_rect.center().y);
            p.circle_filled(dot_pos, 3.6, pal.accent_rust);
        } else if resp.hovered() {
            p.rect_filled(seg_rect, seg_cr, rgba(120, 120, 128, 22));
        }

        p.text(
            seg_rect.center(),
            egui::Align2::CENTER_CENTER,
            *label,
            egui::FontId::proportional(12.6),
            if is_active { pal.text } else { pal.muted },
        );

        if resp.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

/// Apple iOS-style pill toggle switch (matches LanAPP green switch!).
pub fn ios_toggle(ui: &mut egui::Ui, on: bool, pal: &Palette) -> Response {
    let size = Vec2::new(42.0, 24.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let p = ui.painter();
    let track_col = if on { pal.accent_green } else { pal.track_bg };
    p.rect_filled(rect, CornerRadius::same(12), track_col);
    let knob_x = if on {
        rect.right() - 12.0
    } else {
        rect.left() + 12.0
    };
    let knob_c = Pos2::new(knob_x, rect.center().y);
    p.circle_filled(knob_c + Vec2::new(0.0, 1.0), 9.5, rgba(0, 0, 0, 32));
    p.circle_filled(knob_c, 9.5, Color32::WHITE);
    resp
}

/// Clean rounded pill button matching LanAPP `.pill-btn`.
pub fn pill_button(
    ui: &mut egui::Ui,
    label: &str,
    accent: Option<Color32>,
    pal: &Palette,
) -> Response {
    let (fill, stroke, text_col) = match accent {
        Some(c) => (
            rgba(c.r(), c.g(), c.b(), if pal.dark { 36 } else { 22 }),
            Stroke::new(1.0_f32, rgba(c.r(), c.g(), c.b(), 100)),
            if pal.dark { pal.text } else { c },
        ),
        None => (pal.surface, Stroke::new(1.0_f32, pal.border), pal.text),
    };
    ui.add(
        egui::Button::new(RichText::new(label).size(12.0).strong().color(text_col))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(10)),
    )
}

/// Crisp status pill with painted circle dot.
pub fn status_pill(ui: &mut egui::Ui, label: &str, color: Color32, pal: &Palette) {
    let fill = rgba(color.r(), color.g(), color.b(), if pal.dark { 34 } else { 24 });
    let border = rgba(color.r(), color.g(), color.b(), if pal.dark { 96 } else { 78 });
    let text_col = if pal.dark { pal.text } else { color };
    Frame::new()
        .fill(fill)
        .stroke(Stroke::new(1.0_f32, border))
        .corner_radius(CornerRadius::same(20))
        .inner_margin(Margin::symmetric(10, 5))
        .show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.spacing_mut().item_spacing.x = 6.0;
                let (dot_rect, _) = ui.allocate_exact_size(Vec2::splat(7.0), Sense::hover());
                ui.painter().circle_filled(dot_rect.center(), 3.2, color);
                ui.label(RichText::new(label).size(11.6).strong().color(text_col));
            });
        });
}
