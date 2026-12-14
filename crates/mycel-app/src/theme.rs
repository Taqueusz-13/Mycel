//! Colours and type. Royal Velvet violets with amber for whatever is active and green as the
//! second hue, set in JetBrains Mono throughout. References: btop for panels, a terminal rice
//! for the palette.

use egui::{Color32, FontData, FontDefinitions, FontFamily, FontId, TextStyle};
use mycel_view::palette::{self as pal, Rgb};

const fn c(rgb: Rgb) -> Color32 {
    Color32::from_rgb((rgb[0] * 255.0 + 0.5) as u8, (rgb[1] * 255.0 + 0.5) as u8, (rgb[2] * 255.0 + 0.5) as u8)
}

pub const BG: Color32 = c(pal::PAGE);
pub const PANEL: Color32 = c(pal::PANEL);
pub const RULE: Color32 = c(pal::LINE);
pub const DEEP: Color32 = c(pal::DEEP);
pub const GRID_DOT: Color32 = Color32::from_rgb(0x22, 0x0A, 0x3E);
pub const TEXT: Color32 = c(pal::TEXT);
pub const DIM: Color32 = c(pal::DIM);
pub const ACCENT: Color32 = c(pal::VIOLET);
pub const AMBER: Color32 = c(pal::AMBER);
pub const GREEN: Color32 = c(pal::GREEN);
pub const PORT: Color32 = c(pal::LILAC);
pub const WIRE: Color32 = Color32::from_rgb(0x5A, 0x3D, 0x8A);
pub const WARN: Color32 = Color32::from_rgb(0xE0, 0x6C, 0x5A);

pub fn fonts(ctx: &egui::Context) {
    let mut f = FontDefinitions::default();
    f.font_data.insert("jbm".into(), FontData::from_static(include_bytes!("../assets/JetBrainsMono-Regular.ttf")).into());
    f.font_data.insert("jbm-medium".into(), FontData::from_static(include_bytes!("../assets/JetBrainsMono-Medium.ttf")).into());
    for fam in [FontFamily::Proportional, FontFamily::Monospace] {
        f.families.entry(fam).or_default().insert(0, "jbm".into());
    }
    f.families.insert(FontFamily::Name("medium".into()), vec!["jbm-medium".into(), "jbm".into()]);
    ctx.set_fonts(f);
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Small, FontId::monospace(10.0)),
            (TextStyle::Body, FontId::monospace(12.0)),
            (TextStyle::Monospace, FontId::monospace(12.0)),
            (TextStyle::Button, FontId::monospace(12.0)),
            (TextStyle::Heading, FontId::new(14.0, FontFamily::Name("medium".into()))),
        ]
        .into();
        s.spacing.item_spacing = egui::vec2(8.0, 5.0);
        s.spacing.button_padding = egui::vec2(8.0, 3.0);
        s.spacing.interact_size.y = 22.0;
    });
}

pub fn apply(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.window_stroke = egui::Stroke::new(1.0, RULE);
    v.extreme_bg_color = BG;
    v.faint_bg_color = DEEP;
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = Color32::from_rgb(0x4A, 0x16, 0x82);
    v.selection.stroke.color = AMBER;
    v.hyperlink_color = AMBER;
    v.warn_fg_color = AMBER;
    v.error_fg_color = WARN;
    v.window_shadow = egui::Shadow::NONE;
    v.popup_shadow = egui::Shadow::NONE;
    v.window_corner_radius = egui::CornerRadius::same(3);
    v.menu_corner_radius = egui::CornerRadius::same(3);
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = egui::CornerRadius::same(3);
        w.expansion = 0.0;
    }
    v.widgets.noninteractive.bg_stroke = egui::Stroke::new(1.0, RULE);
    v.widgets.noninteractive.bg_fill = PANEL;
    v.widgets.inactive.bg_fill = DEEP;
    v.widgets.inactive.weak_bg_fill = DEEP;
    v.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, RULE);
    v.widgets.hovered.bg_fill = Color32::from_rgb(0x30, 0x0A, 0x58);
    v.widgets.hovered.weak_bg_fill = Color32::from_rgb(0x30, 0x0A, 0x58);
    v.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, ACCENT);
    v.widgets.active.bg_fill = Color32::from_rgb(0x3C, 0x09, 0x6C);
    v.widgets.active.weak_bg_fill = Color32::from_rgb(0x3C, 0x09, 0x6C);
    v.widgets.active.bg_stroke = egui::Stroke::new(1.0, AMBER);
    v.widgets.open.bg_fill = Color32::from_rgb(0x30, 0x0A, 0x58);
    ctx.set_visuals(v);
}

/// A btop-style box: a 1px frame with the title sitting on the top border.
pub fn titled_frame(painter: &egui::Painter, rect: egui::Rect, title: &str, title_color: Color32, stroke: Color32) {
    let r = rect.shrink(0.5);
    painter.rect_stroke(r, 3.0, egui::Stroke::new(1.0, stroke), egui::StrokeKind::Middle);
    if title.is_empty() {
        return;
    }
    let galley = painter.layout_no_wrap(title.to_string(), FontId::monospace(11.5), title_color);
    let pos = egui::pos2(r.left() + 12.0, r.top() - galley.size().y * 0.5);
    let bg = egui::Rect::from_min_size(pos - egui::vec2(5.0, 0.0), galley.size() + egui::vec2(10.0, 0.0));
    painter.rect_filled(bg, 0.0, PANEL);
    painter.galley(pos, galley, title_color);
}
