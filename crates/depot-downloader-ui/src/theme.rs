// This file is subject to the terms and conditions defined
// in file 'LICENSE', which is part of this source code package.

//! Dark, modern desktop theme (Steam-inspired) for the egui port of
//! DepotDownloaderUI.

use eframe::egui::{Color32, CornerRadius, Margin, Stroke, Visuals};

const BG: Color32 = Color32::from_rgb(0x16, 0x18, 0x1f); // window/panel base
const PANEL: Color32 = Color32::from_rgb(0x1b, 0x1e, 0x27);
const CARD: Color32 = Color32::from_rgb(0x22, 0x26, 0x31);
const CARD_BORDER: Color32 = Color32::from_rgb(0x30, 0x35, 0x44);
const TEXT: Color32 = Color32::from_rgb(0xdc, 0xe1, 0xea);
const MUTED: Color32 = Color32::from_rgb(0x8d, 0x94, 0xa4);
const ACCENT: Color32 = Color32::from_rgb(0x66, 0xc0, 0xf4); // steam blue
const ACCENT_DIM: Color32 = Color32::from_rgb(0x2a, 0x5c, 0x7d);
const SUCCESS: Color32 = Color32::from_rgb(0x8b, 0xc3, 0x4a);
const ERROR: Color32 = Color32::from_rgb(0xe0, 0x6c, 0x75);

pub fn accent() -> Color32 {
    ACCENT
}

pub fn success() -> Color32 {
    SUCCESS
}

pub fn error() -> Color32 {
    ERROR
}

pub fn muted() -> Color32 {
    MUTED
}

fn widget_style(visuals: &mut Visuals) {
    visuals.widgets.noninteractive.bg_fill = CARD;
    visuals.widgets.noninteractive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.noninteractive.bg_stroke = Stroke::new(1.0, CARD_BORDER);
    visuals.widgets.inactive.bg_fill = Color32::from_rgb(0x2b, 0x30, 0x3d);
    visuals.widgets.inactive.fg_stroke = Stroke::new(1.0, TEXT);
    visuals.widgets.hovered.bg_fill = Color32::from_rgb(0x35, 0x3c, 0x4d);
    visuals.widgets.hovered.fg_stroke = Stroke::new(1.2, Color32::WHITE);
    visuals.widgets.active.bg_fill = ACCENT_DIM;
    visuals.widgets.active.fg_stroke = Stroke::new(1.2, Color32::WHITE);
}

pub fn apply(ctx: &eframe::egui::Context) {
    ctx.global_style_mut(|style| {
    let visuals = &mut style.visuals;

    visuals.dark_mode = true;
    visuals.panel_fill = PANEL;
    visuals.window_fill = CARD;
    visuals.extreme_bg_color = BG;
    visuals.override_text_color = Some(TEXT);
    visuals.selection.bg_fill = ACCENT_DIM;
    visuals.selection.stroke = Stroke::new(1.0, ACCENT);
    visuals.window_corner_radius = CornerRadius::same(10);
    visuals.widgets.inactive.corner_radius = CornerRadius::same(6);
    widget_style(visuals);

    style.spacing.item_spacing = eframe::egui::vec2(10.0, 8.0);
    style.spacing.button_padding = eframe::egui::vec2(16.0, 9.0);
    style.spacing.window_margin = Margin::same(12);
    style.spacing.menu_margin = Margin::same(8);
    });
}

/// Large, clearly readable action button (Start Download / Submit / Cancel).
pub fn action_button(label: &str, enabled: bool, primary: bool) -> eframe::egui::Button<'static> {
    let text = eframe::egui::RichText::new(label).size(15.5).strong();
    let mut button = eframe::egui::Button::new(text)
        .corner_radius(CornerRadius::same(8))
        .min_size(eframe::egui::vec2(150.0, 38.0));
    if primary {
        button = button
            .fill(ACCENT_DIM)
            .stroke(Stroke::new(1.0, ACCENT));
    } else {
        button = button.fill(eframe::egui::Color32::from_rgb(0x2b, 0x30, 0x3d));
    }
    let _ = enabled;
    button
}

/// Rounded card container used by all views.
pub fn card() -> eframe::egui::Frame {
    eframe::egui::Frame::default()
        .fill(CARD)
        .corner_radius(CornerRadius::same(10))
        .stroke(Stroke::new(1.0, CARD_BORDER))
        .inner_margin(Margin::same(14))
        .outer_margin(Margin::same(0))
}

/// Sidebar navigation button; returns true when clicked.
pub fn nav_button(ui: &mut eframe::egui::Ui, label: &str, icon: &str, selected: bool) -> bool {
    let text = eframe::egui::RichText::new(format!("{icon}  {label}")).size(16.0);
    let button = eframe::egui::Button::new(text)
        .fill(if selected { ACCENT_DIM } else { eframe::egui::Color32::TRANSPARENT })
        .corner_radius(CornerRadius::same(6))
        .min_size(eframe::egui::vec2(ui.available_width(), 36.0));
    ui.add_space(2.0);
    ui.add(button).clicked()
}

pub fn heading(ui: &mut eframe::egui::Ui, text: &str) {
    ui.add(
        eframe::egui::Label::new(
            eframe::egui::RichText::new(text).size(17.0).strong().color(TEXT),
        ),
    );
}
