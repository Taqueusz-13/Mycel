//! One tile per chart node.

use std::collections::HashMap;
use std::sync::Arc;

use egui::{ColorImage, TextureHandle, TextureOptions, load::SizedTexture, vec2};
use egui_plot::{Bar, BarChart, Line, Plot, PlotPoints, Points};
use mycel_core::{GraphDesc, Tap, Taps};

use crate::theme::*;

#[derive(Default)]
pub struct Charts {
    textures: HashMap<u32, (TextureHandle, usize)>,
    log: HashMap<u32, bool>,
    last: HashMap<u32, Arc<Tap>>,
}

/// Grids bigger than this are shrunk before upload.
const MAX_SIDE: usize = 1024;

fn grid_image(w: usize, h: usize, values: &[f32], min: f32, max: f32, log: bool) -> ColorImage {
    let step = w.max(h).div_ceil(MAX_SIDE).max(1);
    let (ow, oh) = (w.div_ceil(step), h.div_ceil(step));
    let f = |x: f32| if log { (x - min).max(0.0).ln_1p() } else { x - min };
    let span = f(max).max(1e-12);
    let mut px = Vec::with_capacity(ow * oh);
    // Rows go bottom-up so y grows upwards, like the charts.
    for oy in (0..oh).rev() {
        for ox in 0..ow {
            let v = values[(oy * step).min(h - 1) * w + (ox * step).min(w - 1)];
            px.push(ramp(f(v) / span));
        }
    }
    ColorImage::new([ow, oh], px)
}

impl Charts {
    pub fn ui(&mut self, ui: &mut egui::Ui, graph: &GraphDesc, taps: &Taps) {
        let ids: Vec<u32> = graph.nodes.iter().filter(|n| n.type_name == "chart").map(|n| n.id).collect();
        if ids.is_empty() {
            ui.weak("add a chart node to see data here");
            return;
        }
        self.textures.retain(|id, _| ids.contains(id));
        let cols = match ids.len() {
            1 => 1,
            2..=4 => 2,
            _ => 3,
        };
        let gap = 6.0;
        let avail = ui.available_size();
        let rows = ids.len().div_ceil(cols);
        let tile = vec2((avail.x - gap * (cols as f32 - 1.0)) / cols as f32, ((avail.y - gap * (rows as f32 - 1.0)) / rows as f32).max(120.0));
        egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
            egui::Grid::new("charts").spacing(vec2(gap, gap)).show(ui, |ui| {
                for (i, id) in ids.iter().enumerate() {
                    ui.allocate_ui(tile, |ui| {
                        ui.set_min_size(tile);
                        ui.set_max_size(tile);
                        self.tile(ui, *id, taps);
                    });
                    if (i + 1) % cols == 0 {
                        ui.end_row();
                    }
                }
            });
        });
    }

    fn tile(&mut self, ui: &mut egui::Ui, id: u32, taps: &Taps) {
        let tap = taps.get(id);
        let fresh = match (&tap, self.last.get(&id)) {
            (Some(a), Some(b)) => !Arc::ptr_eq(a, b),
            (Some(_), None) => true,
            _ => false,
        };
        if let Some(t) = &tap {
            self.last.insert(id, t.clone());
        }
        egui::Frame::new().stroke(egui::Stroke::new(1.0, RULE)).inner_margin(4.0).show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("chart {id}")).monospace().color(DIM).size(11.0));
                if let Some(Tap::Grid { w, h, min, max, .. }) = tap.as_deref() {
                    ui.label(egui::RichText::new(format!("{w}×{h}  {min:.3} … {max:.3}")).monospace().color(DIM).size(11.0));
                    let mut log = *self.log.get(&id).unwrap_or(&false);
                    if ui.checkbox(&mut log, "log").changed() {
                        self.log.insert(id, log);
                        self.textures.remove(&id);
                    }
                }
            });
            match tap.as_deref() {
                None => {
                    ui.weak("waiting for data");
                }
                Some(Tap::Text(t)) => {
                    ui.monospace(t);
                }
                Some(Tap::Grid { w, h, values, min, max }) => {
                    let log = *self.log.get(&id).unwrap_or(&false);
                    let needs = fresh || !self.textures.contains_key(&id);
                    if needs {
                        let img = grid_image(*w, *h, values, *min, *max, log);
                        match self.textures.get_mut(&id) {
                            Some((t, _)) => t.set(img, TextureOptions::NEAREST),
                            None => {
                                let t = ui.ctx().load_texture(format!("grid-{id}"), img, TextureOptions::NEAREST);
                                self.textures.insert(id, (t, 0));
                            }
                        }
                    }
                    if let Some((t, _)) = self.textures.get(&id) {
                        let avail = ui.available_size();
                        let aspect = *w as f32 / *h as f32;
                        let size = if avail.x / avail.y > aspect { vec2(avail.y * aspect, avail.y) } else { vec2(avail.x, avail.x / aspect) };
                        ui.add(egui::Image::new(SizedTexture::new(t.id(), size)));
                    }
                }
                Some(Tap::Lines { lines, style }) => {
                    Plot::new(("plot", id)).allow_scroll(false).show_background(false).show(ui, |p| {
                        for (i, (name, pts)) in lines.iter().enumerate() {
                            let c = series(i);
                            match style {
                                2 => p.points(Points::new(name.as_str(), PlotPoints::from(pts.clone())).radius(1.2).color(c)),
                                3 => {
                                    let stride = (pts.len() / 2000).max(1);
                                    let width = pts.get(stride).zip(pts.first()).map_or(1.0, |(b, a)| (b[0] - a[0]).abs().max(1e-9) * 0.9);
                                    let bars = pts.iter().step_by(stride).map(|q| Bar::new(q[0], q[1]).width(width).fill(c)).collect();
                                    p.bar_chart(BarChart::new(name.as_str(), bars).color(c));
                                }
                                _ => p.line(Line::new(name.as_str(), PlotPoints::from(pts.clone())).color(c).width(1.2)),
                            }
                        }
                    });
                }
            }
        });
    }
}
