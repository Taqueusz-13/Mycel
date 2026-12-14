//! The view tiles: each one a btop-style box with the picture drawn by `mycel-view` on the GPU.
//! Data is read at the screen's rate, so views glide instead of jumping with every engine tick.

use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::time::Instant;

use eframe::egui_wgpu::{self, CallbackResources, CallbackTrait, ScreenDescriptor};
use eframe::wgpu;
use egui::{Color32, FontId, Pos2, Rect, Stroke, pos2, vec2};
use mycel_core::{GIB, GraphDesc, LiveArray, Stats, Tap, Taps};
use mycel_view::palette as pal;
use mycel_view::{HeatModel, Shape, SortStyle, SorterModel, StreamModel, ViewFrame, ViewRenderer};

use crate::theme::*;

/// Hands one view's frame to the renderer inside egui's paint.
struct ViewCallback {
    frame: ViewFrame,
}

impl CallbackTrait for ViewCallback {
    fn prepare(
        &self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        _screen: &ScreenDescriptor,
        encoder: &mut wgpu::CommandEncoder,
        resources: &mut CallbackResources,
    ) -> Vec<wgpu::CommandBuffer> {
        if let Some(r) = resources.get_mut::<ViewRenderer>() {
            r.prepare(device, queue, encoder, &self.frame);
        }
        Vec::new()
    }

    fn paint(&self, _info: egui::PaintCallbackInfo, pass: &mut wgpu::RenderPass<'static>, resources: &CallbackResources) {
        if let Some(r) = resources.get::<ViewRenderer>() {
            r.paint(pass, self.frame.id);
        }
    }
}

#[derive(Clone, Copy)]
pub struct ViewOpts {
    pub effects: bool,
    pub bloom: f32,
    /// Corner brackets and readouts. Only drawn in watch mode.
    pub hud: bool,
    pub watch: bool,
    pub fps: f64,
    pub frame_p99: f64,
}

enum Kind {
    Sorter(Arc<dyn LiveArray>),
    Heat(Arc<Tap>),
    Stream(Arc<Tap>),
    Text(String),
    Memory,
}

/// Memory over the last minute, for the eviction view.
struct MemoryHistory {
    start: Instant,
    last: f64,
    pts: VecDeque<(f64, f64, f64, f64, u64)>,
}

impl MemoryHistory {
    fn sample(&mut self, s: &Stats) {
        let t = self.start.elapsed().as_secs_f64();
        if t - self.last < 0.05 {
            return;
        }
        self.last = t;
        let g = |b: u64| b as f64 / GIB as f64;
        self.pts.push_back((t, g(s.ram_used), g(s.rss), g(s.ram_cap), s.dropped_rows));
        while self.pts.front().is_some_and(|p| t - p.0 > 60.0) {
            self.pts.pop_front();
        }
    }
}

pub struct Views {
    sorters: HashMap<u32, SorterModel>,
    streams: HashMap<u32, StreamModel>,
    heats: HashMap<u32, HeatModel>,
    style: HashMap<u32, SortStyle>,
    log: HashMap<u32, bool>,
    /// The second (green) field paired with a heatmap, by chart node id.
    pair: HashMap<u32, u32>,
    memory: MemoryHistory,
    memory_model: StreamModel,
}

impl Default for Views {
    fn default() -> Self {
        Views {
            sorters: HashMap::new(),
            streams: HashMap::new(),
            heats: HashMap::new(),
            style: HashMap::new(),
            log: HashMap::new(),
            pair: HashMap::new(),
            memory: MemoryHistory { start: Instant::now(), last: -1.0, pts: VecDeque::new() },
            memory_model: { let mut m = StreamModel::default(); m.floor_zero = true; m },
        }
    }
}

/// Key for the memory view, kept clear of node ids.
const MEMORY: u32 = u32::MAX;

fn short(n: f64) -> String {
    mycel_bench::human(n)
}

impl Views {
    fn list(&self, graph: &GraphDesc, taps: &Taps) -> Vec<(u32, String, Kind)> {
        let mut out = Vec::new();
        for n in &graph.nodes {
            let Some(tap) = taps.get(n.id) else { continue };
            let kind = match &*tap {
                Tap::Live(l) => Kind::Sorter(l.clone()),
                Tap::Grid { .. } => Kind::Heat(tap.clone()),
                Tap::Lines { .. } => Kind::Stream(tap.clone()),
                Tap::Text(t) => Kind::Text(t.clone()),
            };
            let title = match &kind {
                Kind::Sorter(l) => format!("{} {} · {}", n.type_name, n.id, l.label()),
                Kind::Heat(_) => format!("density · chart {}", n.id),
                _ => format!("{} {}", n.type_name, n.id),
            };
            out.push((n.id, title, kind));
        }
        out.push((MEMORY, "memory · accounted (violet) and process (green), GB".into(), Kind::Memory));
        out
    }

    /// Lay out and draw every view in `ui`'s remaining space.
    pub fn ui(&mut self, ui: &mut egui::Ui, graph: &GraphDesc, taps: &Taps, stats: &Stats, opts: ViewOpts) {
        self.memory.sample(stats);
        let list = self.list(graph, taps);
        let keep: Vec<u32> = list.iter().map(|v| v.0).collect();
        self.sorters.retain(|k, _| keep.contains(k));
        self.streams.retain(|k, _| keep.contains(k));
        self.heats.retain(|k, _| keep.contains(k));
        let grids: Vec<u32> = list.iter().filter(|v| matches!(v.2, Kind::Heat(_))).map(|v| v.0).collect();

        let area = ui.available_rect_before_wrap();
        ui.allocate_rect(area, egui::Sense::hover());
        let n = list.len();
        let aspect = area.width() / area.height().max(1.0);
        let cols = ((n as f32 * aspect / 1.7).sqrt().round() as usize).clamp(1, n);
        let rows = n.div_ceil(cols);
        let gap = if opts.watch { 16.0 } else { 12.0 };
        let top_pad = 8.0;
        let cell_h = (area.height() - top_pad - gap * (rows as f32 - 1.0)) / rows as f32;
        let dt = ui.ctx().input(|i| i.stable_dt).min(0.1);
        for (i, (key, title, kind)) in list.into_iter().enumerate() {
            let (r, c) = (i / cols, i % cols);
            // The last row stretches its tiles across the full width.
            let in_row = if r == rows - 1 { n - r * cols } else { cols };
            let cell_w = (area.width() - gap * (in_row as f32 - 1.0)) / in_row as f32;
            let target = Rect::from_min_size(pos2(area.left() + c as f32 * (cell_w + gap), area.top() + top_pad + r as f32 * (cell_h + gap)), vec2(cell_w, cell_h));
            let rect = self.animate(ui.ctx(), key, target);
            self.tile(ui, rect, key, &title, kind, &grids, taps, stats, opts, dt);
        }
    }

    /// Tiles glide to new places when views come and go.
    fn animate(&self, ctx: &egui::Context, key: u32, target: Rect) -> Rect {
        let id = egui::Id::NULL.with(("view-rect", key));
        let t = 0.22;
        let x0 = ctx.animate_value_with_time(id.with(0), target.left(), t);
        let y0 = ctx.animate_value_with_time(id.with(1), target.top(), t);
        let x1 = ctx.animate_value_with_time(id.with(2), target.right(), t);
        let y1 = ctx.animate_value_with_time(id.with(3), target.bottom(), t);
        Rect::from_min_max(pos2(x0, y0), pos2(x1, y1))
    }

    #[allow(clippy::too_many_arguments)]
    fn tile(&mut self, ui: &mut egui::Ui, rect: Rect, key: u32, title: &str, kind: Kind, grids: &[u32], taps: &Taps, stats: &Stats, opts: ViewOpts, dt: f32) {
        if rect.width() < 40.0 || rect.height() < 40.0 {
            return;
        }
        let painter = ui.painter_at(rect.expand(8.0));
        titled_frame(&painter, rect, title, if opts.watch { PORT } else { ACCENT }, RULE);
        let content = rect.shrink2(vec2(10.0, 12.0));
        self.controls(ui, rect, key, &kind, grids);
        let ppp = ui.ctx().pixels_per_point();
        let size = [(content.width() * ppp).round().max(1.0) as u32, (content.height() * ppp).round().max(1.0) as u32];
        let mut frame = ViewFrame::new(key as u64 + 1, size, pal::PANEL, opts.effects);
        frame.bloom = opts.bloom;
        let mut hud_lines: Vec<String> = Vec::new();
        match &kind {
            Kind::Sorter(live) => {
                let m = self.sorters.entry(key).or_default();
                m.update(live.as_ref(), size[0] as usize, dt);
                m.scene(&mut frame, *self.style.get(&key).unwrap_or(&SortStyle::Bars));
                let mut line = format!("{} items", short(live.len() as f64));
                for (name, v) in &m.counters {
                    line.push_str(&format!("  {name} {}", short(*v as f64)));
                }
                if m.done {
                    line.push_str("  sorted");
                }
                hud_lines.push(line);
            }
            Kind::Heat(tap) => {
                let b = self.pair.get(&key).and_then(|k| taps.get(*k)).filter(|t| matches!(**t, Tap::Grid { .. }));
                let log = *self.log.get(&key).unwrap_or(&true);
                let m = self.heats.entry(key).or_default();
                m.scene(&mut frame, tap.clone(), b, log, dt);
                if let Tap::Grid { w, h, min, max, .. } = &**tap {
                    hud_lines.push(format!("{w}×{h} bins  {} … {}  {}", short(*min as f64), short(*max as f64), if log { "log" } else { "linear" }));
                }
            }
            Kind::Stream(tap) => {
                if let Tap::Lines { lines, style } = &**tap {
                    let m = self.streams.entry(key).or_default();
                    m.scene(&mut frame, lines, *style, dt);
                    hud_lines.push(format!("{} series  {} points", lines.len(), short(lines.iter().map(|l| l.1.len()).sum::<usize>() as f64)));
                }
            }
            Kind::Memory => {
                self.memory_scene(&mut frame, dt);
                hud_lines.push(format!(
                    "accounted {:.2} GB  process {:.2} GB  cap {:.1} GB  dropped {} rows",
                    stats.ram_used as f64 / GIB as f64,
                    stats.rss as f64 / GIB as f64,
                    stats.ram_cap as f64 / GIB as f64,
                    short(stats.dropped_rows as f64)
                ));
            }
            Kind::Text(t) => {
                ui.put(content, egui::Label::new(egui::RichText::new(t).monospace().color(TEXT)));
                return;
            }
        }
        ui.painter().add(egui_wgpu::Callback::new_paint_callback(content, ViewCallback { frame }));
        // Axis labels for line views.
        let ranges = match &kind {
            Kind::Stream(_) => self.streams.get(&key).map(|m| m.ranges()),
            Kind::Memory => Some(self.memory_model.ranges()),
            _ => None,
        };
        if let Some([x0, x1, y0, y1]) = ranges {
            let p = ui.painter_at(content);
            let f = FontId::monospace(10.0);
            p.text(content.left_top() + vec2(4.0, 2.0), egui::Align2::LEFT_TOP, short(y1 as f64), f.clone(), DIM);
            p.text(content.left_bottom() + vec2(4.0, -2.0), egui::Align2::LEFT_BOTTOM, short(y0 as f64), f.clone(), DIM);
            p.text(content.right_bottom() + vec2(-4.0, -2.0), egui::Align2::RIGHT_BOTTOM, format!("{} … {}", short(x0 as f64), short(x1 as f64)), f, DIM);
        }
        if opts.watch && opts.hud {
            hud(ui, content, &hud_lines, opts);
        }
    }

    fn controls(&mut self, ui: &mut egui::Ui, rect: Rect, key: u32, kind: &Kind, grids: &[u32]) {
        let mut items: Vec<(String, bool, u8)> = Vec::new();
        match kind {
            Kind::Sorter(_) => {
                let s = *self.style.get(&key).unwrap_or(&SortStyle::Bars);
                items.push(("bars".into(), s == SortStyle::Bars, 0));
                items.push(("dots".into(), s == SortStyle::Dots, 1));
            }
            Kind::Heat(_) => {
                let log = *self.log.get(&key).unwrap_or(&true);
                items.push(("log".into(), log, 2));
                let pair = self.pair.get(&key).copied();
                for g in grids.iter().filter(|g| **g != key) {
                    items.push((format!("+ chart {g}"), pair == Some(*g), 10));
                }
            }
            _ => {}
        }
        if items.is_empty() {
            return;
        }
        let f = FontId::monospace(10.5);
        let mut x = rect.right() - 12.0;
        let y = rect.top();
        for (i, (label, on, action)) in items.iter().enumerate().rev() {
            let galley = ui.painter().layout_no_wrap(label.clone(), f.clone(), if *on { AMBER } else { DIM });
            let w = galley.size().x + 10.0;
            let r = Rect::from_center_size(pos2(x - w * 0.5, y), vec2(w, galley.size().y + 2.0));
            x -= w + 4.0;
            let resp = ui.interact(r, egui::Id::NULL.with(("view-ctl", key, i)), egui::Sense::click());
            ui.painter().rect_filled(r, 0.0, PANEL);
            let col = if resp.hovered() { TEXT } else if *on { AMBER } else { DIM };
            ui.painter().text(r.center(), egui::Align2::CENTER_CENTER, label, f.clone(), col);
            if resp.clicked() {
                match action {
                    0 => {
                        self.style.insert(key, SortStyle::Bars);
                    }
                    1 => {
                        self.style.insert(key, SortStyle::Dots);
                    }
                    2 => {
                        self.log.insert(key, !on);
                    }
                    _ => {
                        let g: u32 = label.trim_start_matches("+ chart ").parse().unwrap_or(0);
                        if *on {
                            self.pair.remove(&key);
                        } else {
                            self.pair.insert(key, g);
                        }
                    }
                }
            }
        }
    }

    fn memory_scene(&mut self, frame: &mut ViewFrame, dt: f32) {
        let pts = &self.memory.pts;
        if pts.len() < 2 {
            return;
        }
        let lines = vec![
            ("accounted".to_string(), pts.iter().map(|p| [p.0, p.1]).collect::<Vec<_>>()),
            ("process".to_string(), pts.iter().map(|p| [p.0, p.2]).collect()),
        ];
        self.memory_model.scene(frame, &lines, 1, dt);
        // An amber tick under every moment the engine had to drop old data.
        let [x0, x1, _, _] = self.memory_model.ranges();
        let [w, h] = [frame.size[0] as f32, frame.size[1] as f32];
        let [pl, _, pr, pb] = mycel_view::model::PLOT_PAD;
        let pw = (w - pl - pr).max(1.0);
        for win in pts.iter().collect::<Vec<_>>().windows(2) {
            if win[1].4 > win[0].4 {
                let x = pl + ((win[1].0 as f32 - x0) / (x1 - x0).max(1e-9)) * pw;
                frame.shapes.push(Shape::rect(x - 1.0, h - pb - 6.0, x + 1.0, h - pb, pal::lin(pal::AMBER, 0.9, if frame.effects { 1.8 } else { 1.0 })));
            }
        }
    }
}

/// Watch-mode readouts: corner brackets, the view's numbers and the frame rate.
fn hud(ui: &egui::Ui, r: Rect, lines: &[String], opts: ViewOpts) {
    let p = ui.painter_at(r.expand(2.0));
    let s = Stroke::new(1.0, ACCENT);
    let l = 14.0;
    let corners: [(Pos2, f32, f32); 4] =
        [(r.left_top(), 1.0, 1.0), (r.right_top(), -1.0, 1.0), (r.left_bottom(), 1.0, -1.0), (r.right_bottom(), -1.0, -1.0)];
    for (c, dx, dy) in corners {
        p.line_segment([c + vec2(dx * l, 0.0), c], s);
        p.line_segment([c, c + vec2(0.0, dy * l)], s);
    }
    let f = FontId::monospace(11.0);
    let col = Color32::from_rgb(0x8F, 0x78, 0xBC);
    for (i, line) in lines.iter().enumerate() {
        p.text(r.left_top() + vec2(18.0, 10.0 + i as f32 * 14.0), egui::Align2::LEFT_TOP, line, f.clone(), col);
    }
    p.text(r.right_top() + vec2(-18.0, 10.0), egui::Align2::RIGHT_TOP, format!("{:.0} fps  p99 {:.1} ms", opts.fps, opts.frame_p99), f, col);
}
