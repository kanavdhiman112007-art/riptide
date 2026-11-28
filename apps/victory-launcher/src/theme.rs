use eframe::egui::{self, Color32, FontId, RichText, Stroke, TextStyle};

pub const CANVAS: Color32 = Color32::from_rgb(21, 21, 22);
pub const RAIL: Color32 = Color32::from_rgb(27, 27, 29);
pub const SURFACE: Color32 = Color32::from_rgb(34, 34, 36);
pub const LINE: Color32 = Color32::from_rgb(61, 61, 66);
pub const TEXT: Color32 = Color32::from_rgb(242, 241, 238);
pub const MUTED: Color32 = Color32::from_rgb(180, 178, 173);
pub const AMBER: Color32 = Color32::from_rgb(255, 196, 107);
pub const AMBER_SURFACE: Color32 = Color32::from_rgb(65, 48, 28);
pub const GREEN: Color32 = Color32::from_rgb(153, 211, 171);
pub const RED: Color32 = Color32::from_rgb(255, 155, 148);

pub fn install(ctx: &egui::Context) {
    let mut style = (*ctx.style()).clone();
    style.spacing.item_spacing = egui::vec2(10.0, 8.0);
    style.spacing.button_padding = egui::vec2(12.0, 7.0);
    style.spacing.interact_size.y = 32.0;
    style.animation_time = 0.0;
    style
        .text_styles
        .insert(TextStyle::Body, FontId::proportional(15.0));
    style
        .text_styles
        .insert(TextStyle::Button, FontId::proportional(15.0));
    style
        .text_styles
        .insert(TextStyle::Heading, FontId::proportional(23.0));
    let mut v = egui::Visuals::dark();
    v.panel_fill = CANVAS;
    v.window_fill = SURFACE;
    v.extreme_bg_color = RAIL;
    v.faint_bg_color = SURFACE;
    v.override_text_color = None;
    v.selection.bg_fill = AMBER_SURFACE;
    v.selection.stroke = Stroke::new(1.0_f32, AMBER);
    v.hyperlink_color = AMBER;
    v.warn_fg_color = AMBER;
    v.error_fg_color = RED;
    v.widgets.noninteractive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.noninteractive.bg_stroke = Stroke::new(1.0_f32, LINE);
    v.widgets.noninteractive.bg_fill = SURFACE;
    v.widgets.inactive.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.inactive.bg_fill = SURFACE;
    v.widgets.inactive.weak_bg_fill = SURFACE;
    v.widgets.inactive.bg_stroke = Stroke::new(1.0_f32, LINE);
    v.widgets.hovered.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.hovered.bg_fill = Color32::from_rgb(50, 50, 54);
    v.widgets.hovered.weak_bg_fill = v.widgets.hovered.bg_fill;
    v.widgets.hovered.bg_stroke = Stroke::new(1.0_f32, AMBER);
    v.widgets.active.fg_stroke = Stroke::new(1.0_f32, TEXT);
    v.widgets.active.bg_fill = AMBER_SURFACE;
    v.widgets.active.weak_bg_fill = AMBER_SURFACE;
    v.widgets.active.bg_stroke = Stroke::new(1.0_f32, AMBER);
    style.visuals = v;
    ctx.set_style(style);
}

pub fn heading(ui: &mut egui::Ui, title: &str, detail: &str) {
    ui.label(RichText::new(title).size(34.0).strong().color(TEXT));
    if !detail.is_empty() {
        ui.label(RichText::new(detail).color(MUTED));
    }
    ui.add_space(17.0);
}

pub fn section(ui: &mut egui::Ui, title: &str) {
    ui.label(RichText::new(title).size(19.0).strong().color(TEXT));
}

pub fn logo(ui: &mut egui::Ui) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(34.0, 34.0), egui::Sense::hover());
    ui.painter().rect_filled(rect, 8, AMBER_SURFACE);
    for y in [0.0, 7.0] {
        let points = [
            [7.0, 14.0],
            [12.0, 11.0],
            [17.0, 11.0],
            [22.0, 14.0],
            [27.0, 11.0],
        ];
        ui.painter().add(egui::Shape::line(
            points
                .into_iter()
                .map(|[x, offset]| rect.min + egui::vec2(x, y + offset))
                .collect(),
            Stroke::new(2.0_f32, AMBER),
        ));
    }
}

pub fn play_button(ui: &mut egui::Ui, enabled: bool, label: &str) -> egui::Response {
    ui.scope(|ui| {
        let widgets = &mut ui.visuals_mut().widgets;
        for (visual, fill) in [
            (&mut widgets.inactive, AMBER),
            (&mut widgets.hovered, Color32::from_rgb(255, 217, 158)),
            (&mut widgets.active, Color32::from_rgb(232, 166, 81)),
        ] {
            visual.weak_bg_fill = fill;
            visual.bg_fill = fill;
            visual.bg_stroke = Stroke::new(1.0_f32, fill);
            visual.fg_stroke = Stroke::new(1.0_f32, Color32::from_rgb(30, 22, 14));
        }
        ui.add_enabled(
            enabled,
            egui::Button::new(RichText::new(label).strong()).min_size(egui::vec2(114.0, 37.0)),
        )
    })
    .inner
}
