//! Clean multi-theme visual system for egui (inspired by LanAPP & Antigravity).
//! Zero hard concentric circle banding — crisp flat translucent glass surfaces
//! with subtle hairline borders and smooth hover animations.

use eframe::egui::{
    self, Color32, ColorImage, CornerRadius, Frame, Margin, Pos2, Rect, Response, RichText, Sense,
    Stroke, StrokeKind, TextureHandle, TextureOptions, Vec2,
};

#[inline]
pub fn rgba(r: u8, g: u8, b: u8, a: u8) -> Color32 {
    Color32::from_rgba_unmultiplied(r, g, b, a)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeKind {
    Dark,     // Exact LanAPP Dark Mode (#0b1120)
    Light,    // Exact LanAPP Light Mode (#eef3fb)
    Obsidian, // Antigravity / Carbon Glass (#09090b)
    Midnight, // Deep Indigo Glass (#0d1326)
}

impl ThemeKind {
    pub const ALL: [ThemeKind; 4] = [
        ThemeKind::Dark,
        ThemeKind::Light,
        ThemeKind::Obsidian,
        ThemeKind::Midnight,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ThemeKind::Dark => "Escuro",
            ThemeKind::Light => "Claro",
            ThemeKind::Obsidian => "Obsidian",
            ThemeKind::Midnight => "Noite",
        }
    }

    pub fn palette(self) -> Palette {
        match self {
            ThemeKind::Dark => Palette::dark(),
            ThemeKind::Light => Palette::light(),
            ThemeKind::Obsidian => Palette::obsidian(),
            ThemeKind::Midnight => Palette::midnight(),
        }
    }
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
    /// Exact LanAPP Dark Mode palette (matches user's reference screenshot 1:1).
    pub fn dark() -> Self {
        Self {
            dark: true,
            bg_base: Color32::from_rgb(11, 17, 32), // #0b1120
            surface: rgba(20, 29, 49, 232),         // #141d31 subtle glass
            surface_alt: rgba(13, 20, 36, 220),     // inset surface
            seg_track: rgba(13, 20, 36, 235),
            seg_active: Color32::from_rgb(31, 44, 70),
            border: rgba(255, 255, 255, 22),
            divider: rgba(255, 255, 255, 16),
            text: Color32::from_rgb(241, 245, 249), // #f1f5f9
            muted: Color32::from_rgb(148, 163, 184), // #94a3b8
            shadow: rgba(0, 0, 0, 72),
            track_bg: rgba(255, 255, 255, 24),
            accent_rust: Color32::from_rgb(249, 115, 22),
            accent_blue: Color32::from_rgb(10, 132, 255),
            accent_green: Color32::from_rgb(48, 209, 88),
            accent_amber: Color32::from_rgb(251, 191, 36),
            accent_red: Color32::from_rgb(255, 69, 58),
            accent_indigo: Color32::from_rgb(129, 140, 248),
        }
    }

    /// Exact LanAPP Light Mode palette.
    pub fn light() -> Self {
        Self {
            dark: false,
            bg_base: Color32::from_rgb(238, 243, 251), // #eef3fb
            surface: rgba(255, 255, 255, 244),
            surface_alt: Color32::from_rgb(245, 248, 252),
            seg_track: Color32::from_rgb(233, 238, 246),
            seg_active: Color32::from_rgb(255, 255, 255),
            border: rgba(15, 23, 42, 20),
            divider: rgba(15, 23, 42, 14),
            text: Color32::from_rgb(15, 23, 42),
            muted: Color32::from_rgb(100, 116, 139),
            shadow: rgba(15, 23, 42, 14),
            track_bg: Color32::from_rgb(226, 232, 240),
            accent_rust: Color32::from_rgb(234, 88, 12),
            accent_blue: Color32::from_rgb(0, 122, 255),
            accent_green: Color32::from_rgb(52, 199, 89),
            accent_amber: Color32::from_rgb(217, 119, 6),
            accent_red: Color32::from_rgb(255, 59, 48),
            accent_indigo: Color32::from_rgb(99, 102, 241),
        }
    }

    /// Antigravity / Carbon Obsidian frosted glass palette.
    pub fn obsidian() -> Self {
        Self {
            dark: true,
            bg_base: Color32::from_rgb(10, 10, 13), // #0a0a0d
            surface: rgba(24, 24, 29, 234),
            surface_alt: rgba(16, 16, 20, 224),
            seg_track: rgba(16, 16, 20, 240),
            seg_active: Color32::from_rgb(40, 40, 48),
            border: rgba(255, 255, 255, 22),
            divider: rgba(255, 255, 255, 16),
            text: Color32::from_rgb(244, 244, 245),
            muted: Color32::from_rgb(161, 161, 170),
            shadow: rgba(0, 0, 0, 88),
            track_bg: rgba(255, 255, 255, 22),
            accent_rust: Color32::from_rgb(249, 115, 22),
            accent_blue: Color32::from_rgb(56, 189, 248),
            accent_green: Color32::from_rgb(52, 211, 153),
            accent_amber: Color32::from_rgb(251, 191, 36),
            accent_red: Color32::from_rgb(248, 113, 113),
            accent_indigo: Color32::from_rgb(167, 139, 250),
        }
    }

    /// Deep indigo midnight glass palette.
    pub fn midnight() -> Self {
        Self {
            dark: true,
            bg_base: Color32::from_rgb(13, 19, 38), // #0d1326
            surface: rgba(24, 33, 62, 228),
            surface_alt: rgba(16, 23, 46, 220),
            seg_track: rgba(15, 22, 44, 236),
            seg_active: Color32::from_rgb(40, 54, 96),
            border: rgba(165, 180, 252, 34),
            divider: rgba(165, 180, 252, 20),
            text: Color32::from_rgb(238, 242, 255),
            muted: Color32::from_rgb(148, 163, 210),
            shadow: rgba(0, 0, 0, 82),
            track_bg: rgba(165, 180, 252, 28),
            accent_rust: Color32::from_rgb(251, 146, 60),
            accent_blue: Color32::from_rgb(56, 189, 248),
            accent_green: Color32::from_rgb(52, 211, 153),
            accent_amber: Color32::from_rgb(251, 191, 36),
            accent_red: Color32::from_rgb(251, 113, 133),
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
        offset: [0, 8],
        blur: 20,
        spread: 0,
        color: pal.shadow,
    };

    visuals.widgets.noninteractive.bg_fill = pal.surface;
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.noninteractive.corner_radius = CornerRadius::same(10);
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, pal.text);

    visuals.widgets.inactive.bg_fill = pal.surface_alt;
    visuals.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, pal.border);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(10);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, pal.text);

    visuals.widgets.hovered.bg_fill = pal.seg_active;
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

    visuals.selection.bg_fill =
        rgba(pal.accent_blue.r(), pal.accent_blue.g(), pal.accent_blue.b(), 44);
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

/// Paints a smooth, banding-free dark/light canvas (matching LanAPP 1:1).
pub fn paint_backdrop(ui: &egui::Ui, rect: Rect, pal: &Palette) {
    let p = ui.painter();
    p.rect_filled(rect, 0.0, pal.bg_base);
    // Subtle corner mesh gradient using smooth vertex-interpolated quad (ZERO banding rings!)
    let (tl, tr, bl, br) = if pal.dark {
        (
            rgba(37, 99, 235, 18),
            rgba(15, 23, 42, 0),
            rgba(234, 88, 12, 10),
            rgba(139, 92, 246, 16),
        )
    } else {
        (
            rgba(59, 130, 246, 16),
            rgba(255, 255, 255, 0),
            rgba(249, 115, 22, 10),
            rgba(168, 85, 247, 14),
        )
    };
    let mut mesh = egui::epaint::Mesh::default();
    mesh.colored_vertex(rect.left_top(), tl);
    mesh.colored_vertex(rect.right_top(), tr);
    mesh.colored_vertex(rect.right_bottom(), br);
    mesh.colored_vertex(rect.left_bottom(), bl);
    mesh.add_triangle(0, 1, 2);
    mesh.add_triangle(0, 2, 3);
    p.add(egui::Shape::mesh(mesh));
}

/// Full-width crisp glass card matching LanAPP `.glass-card`.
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
    let top_spec = if pal.dark {
        rgba(255, 255, 255, 36)
    } else {
        rgba(255, 255, 255, 180)
    };
    let inset = (radius as f32 * 0.85).min(r.width() * 0.25);
    let shapes = vec![
        egui::Shape::rect_filled(r.translate(Vec2::new(0.0, 3.0)), cr, pal.shadow),
        egui::Shape::rect_filled(r, cr, pal.surface),
        egui::Shape::rect_stroke(r, cr, Stroke::new(1.0_f32, pal.border), StrokeKind::Inside),
        egui::Shape::line_segment(
            [
                Pos2::new(r.left() + inset, r.top() + 0.8),
                Pos2::new(r.right() - inset, r.top() + 0.8),
            ],
            Stroke::new(1.0_f32, top_spec),
        ),
    ];
    ui.painter().set(bg_idx, egui::Shape::Vec(shapes));
    inner.inner
}

pub fn row_divider(ui: &mut egui::Ui, pal: &Palette) {
    let w = ui.available_width().max(40.0);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(w, 1.0), Sense::hover());
    ui.painter().line_segment(
        [
            Pos2::new(rect.left(), rect.center().y),
            Pos2::new(rect.right(), rect.center().y),
        ],
        Stroke::new(1.0_f32, pal.divider),
    );
}

/// Dynamic segmented tab with smooth hover transition.
pub fn seg_tab(ui: &mut egui::Ui, label: &str, selected: bool, pal: &Palette) -> Response {
    let font = egui::FontId::proportional(12.4);
    let text_w = ui.fonts(|f| f.layout_no_wrap(label.to_string(), font.clone(), pal.text).size().x);
    let w = (text_w + 26.0).max(70.0);
    let (rect, resp) = ui.allocate_exact_size(Vec2::new(w, 30.0), Sense::click());

    let hover_t = ui.ctx().animate_bool(resp.id.with("hover"), resp.hovered());
    let p = ui.painter();
    let cr = CornerRadius::same(10);
    if selected {
        p.rect_filled(rect.translate(Vec2::new(0.0, 1.5)), cr, pal.shadow);
        p.rect_filled(rect, cr, pal.seg_active);
        p.rect_stroke(rect, cr, Stroke::new(1.0_f32, pal.border), StrokeKind::Inside);
    } else if hover_t > 0.01 {
        let a = (28.0 * hover_t).round() as u8;
        p.rect_filled(rect, cr, rgba(148, 163, 184, a));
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
    p.rect_stroke(
        bar_rect,
        outer_cr,
        Stroke::new(1.0_f32, pal.border),
        StrokeKind::Inside,
    );

    for (i, (label, _)) in options.iter().enumerate() {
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
            p.rect_stroke(
                seg_rect,
                seg_cr,
                Stroke::new(1.0_f32, pal.border),
                StrokeKind::Inside,
            );
            let dot_pos = Pos2::new(seg_rect.left() + 14.0, seg_rect.center().y);
            p.circle_filled(dot_pos, 3.6, pal.accent_rust);
        } else if resp.hovered() {
            p.rect_filled(seg_rect, seg_cr, rgba(148, 163, 184, 24));
        }

        p.text(
            seg_rect.center(),
            egui::Align2::CENTER_CENTER,
            *label,
            egui::FontId::proportional(12.5),
            if is_active { pal.text } else { pal.muted },
        );

        if resp.clicked() {
            clicked = Some(i);
        }
    }
    clicked
}

pub fn ios_toggle(ui: &mut egui::Ui, on: bool, pal: &Palette) -> Response {
    let size = Vec2::new(44.0, 24.0);
    let (rect, resp) = ui.allocate_exact_size(size, Sense::click());
    let t = ui.ctx().animate_bool(resp.id.with("sw"), on);
    let p = ui.painter();
    let track_col = if on { pal.accent_green } else { pal.track_bg };
    p.rect_filled(rect, CornerRadius::same(12), track_col);
    let knob_x = rect.left() + 12.0 + t * (rect.width() - 24.0);
    let knob_c = Pos2::new(knob_x, rect.center().y);
    p.circle_filled(knob_c + Vec2::new(0.0, 1.0), 9.5, rgba(0, 0, 0, 34));
    p.circle_filled(knob_c, 9.5, Color32::WHITE);
    resp
}

pub fn pill_button(
    ui: &mut egui::Ui,
    label: &str,
    accent: Option<Color32>,
    pal: &Palette,
) -> Response {
    let (fill, stroke, text_col) = match accent {
        Some(c) => (
            rgba(c.r(), c.g(), c.b(), if pal.dark { 36 } else { 22 }),
            Stroke::new(1.0_f32, rgba(c.r(), c.g(), c.b(), 105)),
            if pal.dark { pal.text } else { c },
        ),
        None => (pal.surface_alt, Stroke::new(1.0_f32, pal.border), pal.text),
    };
    ui.add(
        egui::Button::new(RichText::new(label).size(11.8).strong().color(text_col))
            .fill(fill)
            .stroke(stroke)
            .corner_radius(CornerRadius::same(10)),
    )
}

pub fn status_pill(ui: &mut egui::Ui, label: &str, color: Color32, pal: &Palette) {
    let fill = rgba(color.r(), color.g(), color.b(), if pal.dark { 34 } else { 22 });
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
                ui.label(RichText::new(label).size(11.5).strong().color(text_col));
            });
        });
}
