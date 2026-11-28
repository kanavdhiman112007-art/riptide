//! Riptide's look (DESIGN.md): Windows 11 dark layers, Segoe UI, one
//! chartreuse accent for Play and selection. Flat: no gradients, glows or
//! shadows.

use std::sync::Arc;

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Id, Margin, Rect,
    Response, RichText, Sense, Shape, Stroke, StrokeKind, Ui, Vec2, pos2, vec2,
};

pub const RAIL: Color32 = Color32::from_rgb(14, 14, 14);
pub const CANVAS: Color32 = Color32::from_rgb(23, 23, 23);
pub const CARD: Color32 = Color32::from_rgb(35, 35, 35);
pub const CARD_HOVER: Color32 = Color32::from_rgb(43, 43, 43);
pub const STROKE: Color32 = Color32::from_rgb(48, 48, 48);
pub const TEXT: Color32 = Color32::from_rgb(245, 245, 245);
pub const TEXT_2: Color32 = Color32::from_rgb(190, 190, 190);
pub const ACCENT: Color32 = Color32::from_rgb(200, 233, 40);
pub const ACCENT_HOVER: Color32 = Color32::from_rgb(214, 245, 91);
pub const ACCENT_PRESS: Color32 = Color32::from_rgb(178, 209, 15);
pub const ON_ACCENT: Color32 = Color32::from_rgb(16, 19, 5);
pub const SELECTED: Color32 = Color32::from_rgb(43, 48, 28);
pub const SUCCESS: Color32 = Color32::from_rgb(102, 218, 133);
pub const WARNING: Color32 = Color32::from_rgb(253, 190, 69);
pub const ERROR: Color32 = Color32::from_rgb(253, 115, 109);

/// Segoe UI's weights, as font families.
pub fn semibold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semibold".into()))
}

pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}

pub fn install(ctx: &egui::Context) {
    ctx.set_fonts(fonts());
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = vec2(8.0, 6.0);
    style.spacing.button_padding = vec2(12.0, 5.0);
    style.spacing.interact_size.y = 32.0;
    style.spacing.combo_width = 200.0;
    style.animation_time = 0.15;
    style
        .text_styles
        .insert(egui::TextStyle::Body, FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Button, FontId::proportional(14.0));
    style
        .text_styles
        .insert(egui::TextStyle::Small, FontId::proportional(12.0));
    style
        .text_styles
        .insert(egui::TextStyle::Heading, semibold(28.0));
    style
        .text_styles
        .insert(egui::TextStyle::Monospace, FontId::monospace(13.0));

    let mut v = egui::Visuals::dark();
    v.panel_fill = CANVAS;
    v.window_fill = CARD;
    v.window_stroke = Stroke::new(1.0_f32, STROKE);
    v.window_corner_radius = CornerRadius::same(8);
    v.window_shadow = egui::Shadow::NONE;
    v.popup_shadow = egui::Shadow::NONE;
    v.menu_corner_radius = CornerRadius::same(6);
    v.extreme_bg_color = Color32::from_rgb(29, 29, 29);
    v.faint_bg_color = CARD;
    v.code_bg_color = RAIL;
    v.selection.bg_fill = SELECTED;
    v.selection.stroke = Stroke::new(1.0_f32, ACCENT);
    v.hyperlink_color = ACCENT;
    v.warn_fg_color = WARNING;
    v.error_fg_color = ERROR;
    v.slider_trailing_fill = true;
    let r = CornerRadius::same(4);
    let w = &mut v.widgets;
    w.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    w.noninteractive.bg_stroke = Stroke::new(1.0_f32, STROKE);
    w.noninteractive.bg_fill = CARD;
    w.noninteractive.corner_radius = r;
    for (state, fill, stroke) in [
        (&mut w.inactive, CARD_HOVER, STROKE),
        (
            &mut w.hovered,
            Color32::from_rgb(50, 50, 50),
            Color32::from_rgb(62, 62, 62),
        ),
        (&mut w.active, Color32::from_rgb(40, 40, 40), STROKE),
        (&mut w.open, Color32::from_rgb(40, 40, 40), STROKE),
    ] {
        state.bg_fill = fill;
        state.weak_bg_fill = fill;
        state.bg_stroke = Stroke::new(1.0_f32, stroke);
        state.fg_stroke = Stroke::new(1.0_f32, TEXT);
        state.corner_radius = r;
        state.expansion = 0.0;
    }
    style.visuals = v;
    ctx.set_style(style);
}

/// Segoe UI from the system, egui's own fonts after it (and in its place if
/// it is missing).
fn fonts() -> FontDefinitions {
    let mut fonts = FontDefinitions::default();
    let dir = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "C:\\Windows".into())
        .join("Fonts");
    let fallback = fonts
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    if let Ok(data) = std::fs::read(dir.join("segoeui.ttf")) {
        fonts
            .font_data
            .insert("segoe".into(), Arc::new(FontData::from_owned(data)));
        if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
            list.insert(0, "segoe".into());
        }
    }
    for (name, file) in [("semibold", "seguisb.ttf"), ("bold", "segoeuib.ttf")] {
        let mut list = Vec::new();
        if let Ok(data) = std::fs::read(dir.join(file)) {
            fonts
                .font_data
                .insert(name.into(), Arc::new(FontData::from_owned(data)));
            list.push(name.to_string());
        }
        list.extend(fallback.iter().cloned());
        fonts.families.insert(FontFamily::Name(name.into()), list);
    }
    fonts
}

/// A page's title, with what goes on its right (Play).
pub fn page_header(ui: &mut Ui, title: &str, right: impl FnOnce(&mut Ui)) {
    ui.horizontal(|ui| {
        ui.label(RichText::new(title).font(semibold(28.0)).color(TEXT));
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), right);
    });
    ui.add_space(20.0);
}

/// The title of a group of settings.
pub fn group(ui: &mut Ui, title: &str) {
    ui.add_space(8.0);
    ui.label(RichText::new(title).font(semibold(14.0)).color(TEXT));
    ui.add_space(4.0);
}

/// A settings card; with `click`, the whole card is a button (hover fill).
pub fn card<R>(
    ui: &mut Ui,
    click: Option<Id>,
    add: impl FnOnce(&mut Ui) -> R,
) -> (R, Option<Response>) {
    let background = ui.painter().add(Shape::Noop);
    let inner = egui::Frame::new()
        .inner_margin(Margin::symmetric(16, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.set_min_height(40.0);
            add(ui)
        });
    let rect = inner.response.rect;
    let response = click.map(|id| ui.interact(rect, id, Sense::click()));
    let hovered = response.as_ref().is_some_and(Response::hovered);
    ui.painter().set(
        background,
        egui::epaint::RectShape::new(
            rect,
            6,
            if hovered { CARD_HOVER } else { CARD },
            Stroke::new(1.0_f32, STROKE),
            StrokeKind::Inside,
        ),
    );
    if hovered {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    ui.add_space(4.0);
    (inner.inner, response)
}

/// The name and description of a setting, at the left of a card.
fn describe(ui: &mut Ui, icon: Option<Icon>, title: &str, detail: &str, reserve: f32) {
    if let Some(icon) = icon {
        let (r, _) = ui.allocate_exact_size(vec2(20.0, 20.0), Sense::hover());
        draw_icon(ui, r, icon, TEXT);
        ui.add_space(8.0);
    }
    ui.vertical(|ui| {
        ui.set_width((ui.available_width() - reserve).max(140.0));
        ui.spacing_mut().item_spacing.y = 1.0;
        ui.label(RichText::new(title).color(TEXT));
        if !detail.is_empty() {
            ui.label(RichText::new(detail).size(12.0).color(TEXT_2));
        }
    });
}

/// A setting with its control on the right.
pub fn setting<R>(ui: &mut Ui, title: &str, detail: &str, control: impl FnOnce(&mut Ui) -> R) -> R {
    card(ui, None, |ui| {
        ui.horizontal(|ui| {
            describe(ui, None, title, detail, 260.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), control)
                .inner
        })
        .inner
    })
    .0
}

/// An on/off setting: the card is the switch.
pub fn toggle(ui: &mut Ui, title: &str, detail: &str, value: &mut bool) -> Response {
    let id = ui.id().with(("toggle", title));
    let on = *value;
    let (_, response) = card(ui, Some(id), |ui| {
        ui.horizontal(|ui| {
            describe(ui, None, title, detail, 110.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                switch(ui, id, on);
                ui.label(RichText::new(if on { "On" } else { "Off" }).color(TEXT));
            });
        });
    });
    let mut response = response.expect("a clickable card");
    if response.clicked() {
        *value = !*value;
        response.mark_changed();
    }
    response.widget_info(|| {
        egui::WidgetInfo::selected(egui::WidgetType::Checkbox, true, *value, title)
    });
    response
}

/// A card that opens something: a chevron on its right.
pub fn link(ui: &mut Ui, icon: Icon, title: &str, detail: &str) -> Response {
    let id = ui.id().with(("link", title));
    let (_, response) = card(ui, Some(id), |ui| {
        ui.horizontal(|ui| {
            describe(ui, Some(icon), title, detail, 40.0);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let (r, _) = ui.allocate_exact_size(vec2(12.0, 12.0), Sense::hover());
                let s = Stroke::new(1.5_f32, TEXT_2);
                ui.painter().line_segment(
                    [
                        pos2(r.left() + 3.0, r.top()),
                        pos2(r.right() - 2.0, r.center().y),
                    ],
                    s,
                );
                ui.painter().line_segment(
                    [
                        pos2(r.right() - 2.0, r.center().y),
                        pos2(r.left() + 3.0, r.bottom()),
                    ],
                    s,
                );
            });
        });
    });
    let response = response.expect("a clickable card");
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, true, title));
    response
}

/// The Windows 11 switch, painted (its card takes the clicks).
fn switch(ui: &mut Ui, id: Id, on: bool) {
    let (rect, _) = ui.allocate_exact_size(vec2(40.0, 20.0), Sense::hover());
    let t = ui.ctx().animate_bool_with_time(id, on, 0.15);
    let p = ui.painter();
    if on {
        p.rect_filled(rect, 10, ACCENT);
    } else {
        p.rect_stroke(rect, 10, Stroke::new(1.0_f32, TEXT_2), StrokeKind::Inside);
    }
    let x = egui::lerp(rect.left() + 10.0..=rect.right() - 10.0, t);
    let r = egui::lerp(5.0..=6.0, t);
    p.circle_filled(
        pos2(x, rect.center().y),
        r,
        if on { ON_ACCENT } else { TEXT_2 },
    );
}

/// SelectorBar-style segments for a few short options.
pub fn selector<T: Copy + PartialEq>(
    ui: &mut Ui,
    value: &mut T,
    options: &[T],
    name_of: fn(T) -> &'static str,
) {
    let font = FontId::proportional(14.0);
    let widths: Vec<f32> = options
        .iter()
        .map(|o| {
            ui.painter()
                .layout_no_wrap(name_of(*o).to_string(), font.clone(), TEXT)
                .size()
                .x
                + 24.0
        })
        .collect();
    let total = widths.iter().sum::<f32>() + 4.0;
    let (rect, _) = ui.allocate_exact_size(vec2(total, 32.0), Sense::hover());
    ui.painter().rect(
        rect,
        4,
        Color32::from_rgb(29, 29, 29),
        Stroke::new(1.0_f32, STROKE),
        StrokeKind::Inside,
    );
    let mut x = rect.left() + 2.0;
    for (option, w) in options.iter().zip(widths) {
        let seg = Rect::from_min_size(pos2(x, rect.top() + 2.0), vec2(w, 28.0));
        let response = ui.interact(
            seg,
            ui.id().with(("segment", name_of(*option))),
            Sense::click(),
        );
        let selected = *value == *option;
        if selected {
            ui.painter().rect_filled(seg, 3, SELECTED);
        } else if response.hovered() {
            ui.painter().rect_filled(seg, 3, CARD_HOVER);
        }
        ui.painter().text(
            seg.center(),
            egui::Align2::CENTER_CENTER,
            name_of(*option),
            if selected {
                semibold(14.0)
            } else {
                font.clone()
            },
            if selected { ACCENT } else { TEXT_2 },
        );
        if response.clicked() {
            *value = *option;
        }
        response.widget_info(|| {
            egui::WidgetInfo::selected(
                egui::WidgetType::RadioButton,
                true,
                selected,
                name_of(*option),
            )
        });
        x += w;
    }
}

/// The accent button (Play): solid, no effects.
pub fn accent_button(ui: &mut Ui, enabled: bool, label: &str, size: Vec2) -> Response {
    let (rect, response) = ui.allocate_exact_size(
        size,
        if enabled {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let fill = if !enabled {
        CARD
    } else if response.is_pointer_button_down_on() {
        ACCENT_PRESS
    } else if response.hovered() {
        ACCENT_HOVER
    } else {
        ACCENT
    };
    let text = if enabled { ON_ACCENT } else { TEXT_2 };
    let p = ui.painter();
    p.rect(
        rect,
        6,
        fill,
        if enabled {
            Stroke::NONE
        } else {
            Stroke::new(1.0_f32, STROKE)
        },
        StrokeKind::Inside,
    );
    let size_px = (size.y * 0.34).clamp(14.0, 20.0);
    let galley = p.layout_no_wrap(label.to_string(), semibold(size_px), text);
    let tri = size_px * 0.62;
    let width = tri + 10.0 + galley.size().x;
    let x0 = rect.center().x - width / 2.0;
    let cy = rect.center().y;
    p.add(Shape::convex_polygon(
        vec![
            pos2(x0, cy - tri / 2.0),
            pos2(x0 + tri * 0.86, cy),
            pos2(x0, cy + tri / 2.0),
        ],
        text,
        Stroke::NONE,
    ));
    p.galley(
        pos2(x0 + tri + 10.0, cy - galley.size().y / 2.0),
        galley,
        text,
    );
    if response.has_focus() {
        p.rect_stroke(
            rect.expand(3.0),
            8,
            Stroke::new(2.0_f32, TEXT),
            StrokeKind::Outside,
        );
    }
    if enabled && response.hovered() {
        ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
    }
    response.widget_info(|| egui::WidgetInfo::labeled(egui::WidgetType::Button, enabled, label));
    response
}

/// A standard button.
pub fn button(ui: &mut Ui, enabled: bool, label: &str) -> Response {
    ui.add_enabled(
        enabled,
        egui::Button::new(RichText::new(label).color(if enabled { TEXT } else { TEXT_2 }))
            .min_size(vec2(0.0, 32.0)),
    )
}

/// A thin progress line.
pub fn progress(ui: &mut Ui, fraction: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(ui.available_width(), 4.0), Sense::hover());
    ui.painter().rect_filled(rect, 2, STROKE);
    let done = Rect::from_min_size(
        rect.min,
        vec2(rect.width() * fraction.clamp(0.0, 1.0), rect.height()),
    );
    ui.painter().rect_filled(done, 2, ACCENT);
}

/// A message bar; true when dismissed.
pub fn info_bar(ui: &mut Ui, color: Color32, message: &str) -> bool {
    let mut dismissed = false;
    egui::Frame::new()
        .fill(CARD)
        .stroke(Stroke::new(1.0_f32, color.gamma_multiply(0.6)))
        .corner_radius(6)
        .inner_margin(Margin::symmetric(14, 10))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (dot, _) = ui.allocate_exact_size(vec2(10.0, 10.0), Sense::hover());
                ui.painter().circle_filled(dot.center(), 4.0, color);
                ui.add(egui::Label::new(RichText::new(message).color(TEXT)).wrap());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                    if ui
                        .add(
                            egui::Button::new(RichText::new("Dismiss").size(12.0).color(TEXT_2))
                                .frame(false),
                        )
                        .clicked()
                    {
                        dismissed = true;
                    }
                });
            });
        });
    ui.add_space(16.0);
    dismissed
}

#[derive(Clone, Copy)]
pub enum Icon {
    Home,
    Display,
    Bolt,
    Folder,
    Sliders,
}

/// A 1.5 px line icon in `rect`.
pub fn draw_icon(ui: &Ui, rect: Rect, icon: Icon, color: Color32) {
    let p = ui.painter();
    let s = Stroke::new(1.5_f32, color);
    let r = rect.shrink(rect.width() * 0.1);
    let at = |x: f32, y: f32| pos2(r.left() + r.width() * x, r.top() + r.height() * y);
    match icon {
        Icon::Home => {
            p.add(Shape::line(
                vec![at(0.0, 0.48), at(0.5, 0.06), at(1.0, 0.48)],
                s,
            ));
            p.add(Shape::line(
                vec![
                    at(0.16, 0.36),
                    at(0.16, 0.96),
                    at(0.84, 0.96),
                    at(0.84, 0.36),
                ],
                s,
            ));
        }
        Icon::Display => {
            p.rect_stroke(
                Rect::from_min_max(at(0.0, 0.1), at(1.0, 0.74)),
                2,
                s,
                StrokeKind::Middle,
            );
            p.line_segment([at(0.3, 0.94), at(0.7, 0.94)], s);
            p.line_segment([at(0.5, 0.74), at(0.5, 0.94)], s);
        }
        Icon::Bolt => {
            p.add(Shape::closed_line(
                vec![
                    at(0.6, 0.0),
                    at(0.16, 0.56),
                    at(0.47, 0.56),
                    at(0.38, 1.0),
                    at(0.84, 0.42),
                    at(0.53, 0.42),
                ],
                s,
            ));
        }
        Icon::Folder => {
            p.add(Shape::closed_line(
                vec![
                    at(0.0, 0.16),
                    at(0.38, 0.16),
                    at(0.48, 0.28),
                    at(1.0, 0.28),
                    at(1.0, 0.88),
                    at(0.0, 0.88),
                ],
                s,
            ));
        }
        Icon::Sliders => {
            for (y, k) in [(0.18, 0.3), (0.5, 0.7), (0.82, 0.42)] {
                p.line_segment([at(0.0, y), at(1.0, y)], s);
                p.circle(at(k, y), r.width() * 0.1, CANVAS, s);
            }
        }
    }
}

/// Riptide's mark: two waves on the accent, flat.
pub fn mark(ui: &mut Ui, size: f32) {
    let (rect, _) = ui.allocate_exact_size(vec2(size, size), Sense::hover());
    ui.painter().rect_filled(rect, (size * 0.22) as u8, ACCENT);
    for dy in [-0.13_f32, 0.13] {
        let points: Vec<egui::Pos2> = (0..=20)
            .map(|k| {
                let t = k as f32 / 20.0;
                pos2(
                    rect.left() + rect.width() * (0.2 + 0.6 * t),
                    rect.center().y
                        + rect.height() * (dy + 0.06 * (t * std::f32::consts::TAU * 1.5).sin()),
                )
            })
            .collect();
        ui.painter()
            .add(Shape::line(points, Stroke::new(size * 0.07, ON_ACCENT)));
    }
}

/// The window's icon: the mark, in pixels.
pub fn window_icon() -> egui::IconData {
    const N: usize = 64;
    let mut rgba = vec![0u8; N * N * 4];
    let radius = 14.0_f32;
    for y in 0..N {
        for x in 0..N {
            let (fx, fy) = (x as f32 + 0.5, y as f32 + 0.5);
            let dx = (fx - 32.0).abs() - (32.0 - radius);
            let dy = (fy - 32.0).abs() - (32.0 - radius);
            let outside = dx.max(0.0).hypot(dy.max(0.0)) - radius;
            let alpha = (0.5 - outside).clamp(0.0, 1.0);
            let mut c = [
                f32::from(ACCENT.r()),
                f32::from(ACCENT.g()),
                f32::from(ACCENT.b()),
            ];
            for off in [-8.3_f32, 8.3] {
                if (12.0..=52.0).contains(&fx) {
                    let wave =
                        32.0 + off + 3.8 * ((fx - 12.0) / 40.0 * std::f32::consts::TAU * 1.5).sin();
                    let k = (2.6 - (fy - wave).abs()).clamp(0.0, 1.0);
                    let ink = [
                        f32::from(ON_ACCENT.r()),
                        f32::from(ON_ACCENT.g()),
                        f32::from(ON_ACCENT.b()),
                    ];
                    for (ch, i) in c.iter_mut().zip(ink) {
                        *ch += (i - *ch) * k;
                    }
                }
            }
            let i = (y * N + x) * 4;
            rgba[i] = c[0] as u8;
            rgba[i + 1] = c[1] as u8;
            rgba[i + 2] = c[2] as u8;
            rgba[i + 3] = (alpha * 255.0) as u8;
        }
    }
    egui::IconData {
        rgba,
        width: N as u32,
        height: N as u32,
    }
}
