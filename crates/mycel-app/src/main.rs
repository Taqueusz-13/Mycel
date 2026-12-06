#![allow(clippy::needless_range_loop)]

mod app;
mod charts;
mod editor;
mod examples;
mod settings;
mod theme;

fn main() -> eframe::Result {
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Mycel").with_app_id("mycel").with_inner_size([1600.0, 960.0]),
        ..Default::default()
    };
    eframe::run_native("Mycel", options, Box::new(|cc| Ok(Box::new(app::MycelApp::new(cc)))))
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use mycel_core::{Command, Engine, EngineConfig, Power};

    /// Draw the editor and the chart tiles for every example without a window, to catch
    /// panics in the UI code. Nothing here needs a graphics card.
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
            crate::theme::apply(&ctx);
            let mut editor = crate::editor::Editor::default();
            let mut charts = crate::charts::Charts::default();
            let mut sent: Vec<Command> = Vec::new();
            for _ in 0..3 {
                let input = egui::RawInput {
                    screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1600.0, 960.0))),
                    ..Default::default()
                };
                let mut out = ctx.run_ui(input, |ui| {
                    egui::Panel::bottom("charts").default_size(360.0).show(ui, |ui| charts.ui(ui, &graph, e.taps()));
                    egui::CentralPanel::default().show(ui, |ui| editor.ui(ui, &graph, &reg, &stats, &mut sent));
                });
                // A real window uploads these; here we just throw them away.
                out.textures_delta.clear();
            }
            assert!(sent.is_empty(), "drawing alone sent commands: {sent:?}");
        }
    }
}
