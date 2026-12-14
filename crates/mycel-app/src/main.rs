#![allow(clippy::needless_range_loop)]

mod app;
mod editor;
mod examples;
mod import;
mod settings;
mod theme;
mod views;

use std::sync::Arc;

use eframe::{egui_wgpu, wgpu};

/// Ask for the fast card and its full limits, so compute can share the window's device.
fn wgpu_options() -> egui_wgpu::WgpuConfiguration {
    let mut cfg = egui_wgpu::WgpuConfiguration::default();
    if let egui_wgpu::WgpuSetup::CreateNew(c) = &mut cfg.wgpu_setup {
        c.power_preference = wgpu::PowerPreference::HighPerformance;
        c.device_descriptor = Arc::new(|adapter| wgpu::DeviceDescriptor {
            label: Some("mycel"),
            required_limits: adapter.limits(),
            ..Default::default()
        });
    }
    cfg
}

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default()
            .with_title("Mycel")
            .with_app_id("mycel")
            .with_inner_size([1600.0, 960.0])
            .with_drag_and_drop(true),
        wgpu_options: wgpu_options(),
        ..Default::default()
    };
    eframe::run_native("Mycel", options, Box::new(|cc| Ok(Box::new(app::MycelApp::new(cc)))))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use mycel_core::{Command, Engine, EngineConfig, Power};

    /// Draw the editor, the views and the import tab for every example without a window, to
    /// catch panics in the UI code. Nothing here needs a graphics card: view pictures are
    /// recorded as paint callbacks and never run.
    #[test]
    fn ui_draws_every_example_headless() {
        let reg = Arc::new(mycel_nodes::registry());
        for i in 0..crate::examples::NAMES.len() {
            let mut e = Engine::new(reg.clone(), EngineConfig { power: Power::Polite, ..Default::default() });
            e.load(&crate::examples::example(i));
            for _ in 0..4 {
                e.step(0.02);
            }
            let graph = e.graph_desc();
            let stats = e.stats();
            let ctx = egui::Context::default();
            crate::theme::fonts(&ctx);
            crate::theme::apply(&ctx);
            let mut editor = crate::editor::Editor::default();
            let mut views = crate::views::Views::default();
            let mut importer = crate::import::Importer::default();
            let mut settings = crate::settings::Settings::default();
            let mut sent: Vec<Command> = Vec::new();
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0))),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    let opts = crate::views::ViewOpts { effects: true, bloom: 0.2, hud: true, watch: i % 2 == 0, fps: 165.0, frame_p99: 6.0 };
                    egui::Panel::bottom("views").default_size(360.0).show(ui, |ui| views.ui(ui, &graph, e.taps(), &stats, opts));
                    egui::Panel::right("import").default_size(500.0).show(ui, |ui| {
                        let mut next = || [0.0, 0.0];
                        importer.ui(ui, &mut settings, 1 << 30, &mut sent, &mut next)
                    });
                    egui::CentralPanel::default().show(ui, |ui| editor.ui(ui, &graph, &reg, &stats, &mut sent));
                });
                // A real window uploads these; here we just throw them away.
                out.textures_delta.clear();
            }
            assert!(sent.is_empty(), "drawing alone sent commands: {sent:?}");
        }
    }
}
