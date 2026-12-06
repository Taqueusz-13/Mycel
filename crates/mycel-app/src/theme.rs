//! Colours. The reference is Harepin's hidden Taqueusz panel: silver on near-black with
//! purple as the only accent. Plain on purpose; the graphics overhaul comes later.

use egui::Color32;

pub const BG: Color32 = Color32::from_rgb(13, 12, 16);
pub const PANEL: Color32 = Color32::from_rgb(22, 21, 27);
pub const RULE: Color32 = Color32::from_rgb(52, 50, 60);
pub const GRID_DOT: Color32 = Color32::from_rgb(38, 36, 44);
pub const TEXT: Color32 = Color32::from_rgb(208, 208, 214);
pub const DIM: Color32 = Color32::from_rgb(128, 126, 138);
pub const ACCENT: Color32 = Color32::from_rgb(150, 110, 210);
pub const PORT: Color32 = Color32::from_rgb(170, 168, 182);
pub const WIRE: Color32 = Color32::from_rgb(96, 92, 110);
pub const WARN: Color32 = Color32::from_rgb(214, 120, 104);

pub fn apply(ctx: &egui::Context) {
    let mut v = egui::Visuals::dark();
    v.panel_fill = PANEL;
    v.window_fill = PANEL;
    v.extreme_bg_color = BG;
    v.faint_bg_color = Color32::from_rgb(28, 27, 34);
    v.override_text_color = Some(TEXT);
    v.selection.bg_fill = Color32::from_rgb(78, 58, 112);
    v.selection.stroke.color = ACCENT;
    v.hyperlink_color = ACCENT;
    v.window_shadow = egui::Shadow::NONE;
    v.popup_shadow = egui::Shadow::NONE;
    for w in [&mut v.widgets.noninteractive, &mut v.widgets.inactive, &mut v.widgets.hovered, &mut v.widgets.active, &mut v.widgets.open] {
        w.corner_radius = egui::CornerRadius::same(2);
    }
    v.widgets.noninteractive.bg_stroke.color = RULE;
    ctx.set_visuals(v);
}

/// Dark → purple → silver, for grids.
pub fn ramp(t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let stops = [(0.0, [13.0, 12.0, 16.0]), (0.45, [84.0, 52.0, 140.0]), (0.8, [176.0, 140.0, 226.0]), (1.0, [236.0, 236.0, 242.0])];
    for w in stops.windows(2) {
        let ((a, ca), (b, cb)) = (w[0], w[1]);
        if t <= b {
            let f = (t - a) / (b - a);
            let c = |i: usize| (ca[i] + (cb[i] - ca[i]) * f) as u8;
            return Color32::from_rgb(c(0), c(1), c(2));
        }
    }
    Color32::WHITE
}

/// Line colours: silver first, then the accent, then quieter tints.
pub fn series(i: usize) -> Color32 {
    const S: [Color32; 8] = [
        Color32::from_rgb(208, 208, 214),
        Color32::from_rgb(150, 110, 210),
        Color32::from_rgb(120, 150, 170),
        Color32::from_rgb(190, 150, 120),
        Color32::from_rgb(130, 170, 130),
        Color32::from_rgb(200, 130, 170),
        Color32::from_rgb(160, 160, 110),
        Color32::from_rgb(110, 130, 200),
    ];
    S[i % S.len()]
}
