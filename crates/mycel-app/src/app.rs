use std::collections::VecDeque;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use egui::{RichText, vec2};
use mycel_core::{
    Budget, Command, Engine, EngineConfig, EngineHandle, GIB, GpuDevice, GraphDesc, ParamKind, ParamValue, Power, Registry,
};

use crate::editor::Editor;
use crate::examples;
use crate::import::Importer;
use crate::settings::{Settings, graphs_dir};
use crate::theme::{self, *};
use crate::views::{ViewOpts, Views};

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tab {
    Graph,
    Import,
}

enum Bench {
    Idle,
    Running(Arc<Mutex<String>>, std::thread::JoinHandle<mycel_bench::BenchReport>),
    Done(String),
}

pub struct MycelApp {
    engine: EngineHandle,
    reg: Arc<Registry>,
    settings: Settings,
    editor: Editor,
    views: Views,
    importer: Importer,
    tab: Tab,
    watch: bool,
    watch_since: Instant,
    gpu: Option<Arc<dyn GpuDevice>>,
    gpu_note: String,
    shared_device: bool,
    texts: std::collections::HashMap<(u32, String), String>,
    frame_ms: f64,
    frame_times: VecDeque<f64>,
    frame_p99: f64,
    frame_count: u64,
    last_frame: Instant,
    import_slot: u32,
    bench: Bench,
    save_name: String,
    show_keys: bool,
}

fn last_graph_path() -> std::path::PathBuf {
    graphs_dir().join("last.ron")
}

fn load_graph(path: &std::path::Path) -> Option<GraphDesc> {
    ron::from_str(&std::fs::read_to_string(path).ok()?).ok()
}

fn save_graph(path: &std::path::Path, g: &GraphDesc) -> Result<(), String> {
    std::fs::create_dir_all(graphs_dir()).map_err(|e| e.to_string())?;
    let s = ron::ser::to_string_pretty(g, ron::ser::PrettyConfig::default()).map_err(|e| e.to_string())?;
    std::fs::write(path, s).map_err(|e| e.to_string())
}

fn gb(b: u64) -> String {
    format!("{:.2}", b as f64 / GIB as f64)
}

impl MycelApp {
    pub fn new(cc: &eframe::CreationContext) -> MycelApp {
        theme::fonts(&cc.egui_ctx);
        theme::apply(&cc.egui_ctx);
        let settings = Settings::load_from(&Settings::path());
        let budget = Budget::new((settings.ram_gb * GIB as f64) as u64, (settings.vram_gb * GIB as f64) as u64);
        // Draw views and run compute on the window's own device when we can: one context, one
        // pool of graphics memory. Otherwise open a separate one for compute.
        let mut shared_device = false;
        let shared = cc.wgpu_render_state.as_ref().map(|rs| {
            rs.renderer.write().callback_resources.insert(mycel_view::ViewRenderer::new(&rs.device, rs.target_format));
            mycel_gpu::GpuContext::from_device(rs.device.clone(), rs.queue.clone(), &rs.adapter.get_info(), budget.clone())
        });
        let made = match shared {
            Some(Ok(g)) => {
                shared_device = true;
                Ok(g)
            }
            _ => mycel_gpu::GpuContext::new(budget.clone()),
        };
        let (gpu, gpu_note): (Option<Arc<dyn GpuDevice>>, String) = match made {
            Ok(g) => {
                let name = g.adapter_name();
                (Some(g), name)
            }
            Err(e) => (None, e),
        };
        let reg = Arc::new(mycel_nodes::registry());
        let engine = Engine::new(
            reg.clone(),
            EngineConfig {
                power: settings.power,
                tick_hz: settings.tick_hz,
                gpu: gpu.clone(),
                budget: Some(budget),
                snapshot: Some(mycel_io::snapshot_fn()),
                ..Default::default()
            },
        );
        let handle = engine.spawn();
        let start = load_graph(&last_graph_path()).unwrap_or_else(|| examples::example(0));
        handle.send(Command::LoadGraph(start));
        MycelApp {
            engine: handle,
            reg,
            settings,
            editor: Editor::default(),
            views: Views::default(),
            importer: Importer::default(),
            tab: Tab::Graph,
            watch: false,
            watch_since: Instant::now(),
            gpu,
            gpu_note,
            shared_device,
            texts: Default::default(),
            frame_ms: 0.0,
            frame_times: VecDeque::with_capacity(600),
            frame_p99: 0.0,
            frame_count: 0,
            last_frame: Instant::now(),
            import_slot: 0,
            bench: Bench::Idle,
            save_name: "my graph".into(),
            show_keys: false,
        }
    }

    fn save_settings(&self) {
        let _ = self.settings.save_to(&Settings::path());
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, send: &mut Vec<Command>) {
        let stats = self.engine.stats();
        ui.horizontal(|ui| {
            ui.label(RichText::new("mycel").monospace().strong().color(ACCENT));
            ui.separator();
            if ui.button(if stats.paused { "run" } else { "pause" }).clicked() {
                send.push(Command::Pause(!stats.paused));
            }
            let mut power = self.settings.power;
            ui.selectable_value(&mut power, Power::Full, "full").on_hover_text("Every thread");
            ui.selectable_value(&mut power, Power::Polite, "polite").on_hover_text("A quarter of the threads at low priority, 30 ticks a second");
            if power != self.settings.power {
                self.settings.power = power;
                send.push(Command::SetPower(power));
                self.save_settings();
            }
            ui.separator();
            ui.label("RAM cap");
            let r = ui.add(egui::DragValue::new(&mut self.settings.ram_gb).range(0.25..=512.0).speed(0.1).suffix(" GB"));
            ui.label("VRAM cap");
            let v = ui.add(egui::DragValue::new(&mut self.settings.vram_gb).range(0.25..=96.0).speed(0.1).suffix(" GB"));
            if r.changed() || v.changed() {
                send.push(Command::SetCaps { ram: (self.settings.ram_gb * GIB as f64) as u64, vram: (self.settings.vram_gb * GIB as f64) as u64 });
                self.save_settings();
            }
            ui.label("ticks/s");
            if ui.add(egui::DragValue::new(&mut self.settings.tick_hz).range(1.0..=1000.0).speed(1.0)).changed() {
                send.push(Command::SetTickHz(self.settings.tick_hz));
                self.save_settings();
            }
            ui.separator();
            if ui.button("snapshot").on_hover_text("Save every store node's data to ~/.local/share/mycel/snapshots").clicked() {
                send.push(Command::Snapshot);
            }
            let running = matches!(self.bench, Bench::Running(..));
            if ui.add_enabled(!running, egui::Button::new("benchmark")).on_hover_text("Pauses the graph and runs the fixed suites (about two minutes)").clicked() {
                self.start_bench(send);
            }
            ui.separator();
            ui.menu_button("examples", |ui| {
                for (i, name) in examples::NAMES.iter().enumerate() {
                    if ui.button(*name).clicked() {
                        send.push(Command::LoadGraph(examples::example(i)));
                        ui.close();
                    }
                }
            });
            ui.menu_button("graph", |ui| {
                if ui.button("clear").clicked() {
                    send.push(Command::Clear);
                    ui.close();
                }
                ui.separator();
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut self.save_name).desired_width(140.0));
                    if ui.button("save").clicked() {
                        let path = graphs_dir().join(format!("{}.ron", self.save_name.trim()));
                        if let Err(e) = save_graph(&path, &self.engine.graph()) {
                            self.bench = Bench::Done(format!("couldn't save: {e}"));
                        }
                        ui.close();
                    }
                });
                ui.separator();
                let mut files: Vec<_> = std::fs::read_dir(graphs_dir()).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "ron")).collect();
                files.sort();
                if files.is_empty() {
                    ui.weak("no saved graphs yet");
                }
                for f in files {
                    let name = f.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                    if ui.button(format!("load {name}")).clicked() {
                        match load_graph(&f) {
                            Some(g) => send.push(Command::LoadGraph(g)),
                            None => self.bench = Bench::Done(format!("couldn't read {}", f.display())),
                        }
                        ui.close();
                    }
                }
            });
            ui.separator();
            if ui.checkbox(&mut self.settings.effects, "effects").on_hover_text("Bloom, glow and vignette on the views").changed() {
                self.save_settings();
            }
            if ui.checkbox(&mut self.settings.hud, "HUD").on_hover_text("Corner brackets and readouts in watch mode").changed() {
                self.save_settings();
            }
            if ui.button(RichText::new("watch").color(AMBER)).on_hover_text("Views only (F). Esc to come back, F11 for fullscreen").clicked() {
                self.set_watch(ui.ctx(), true);
            }
            if ui.button("?").clicked() {
                self.show_keys = !self.show_keys;
            }
        });
    }

    fn set_watch(&mut self, ctx: &egui::Context, on: bool) {
        self.watch = on;
        self.watch_since = Instant::now();
        if !on {
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(false));
        }
    }

    fn start_bench(&mut self, send: &mut Vec<Command>) {
        send.push(Command::Pause(true));
        let progress = Arc::new(Mutex::new("starting".to_string()));
        let p2 = progress.clone();
        let gpu = self.gpu.clone();
        let h = std::thread::spawn(move || {
            let report = mycel_bench::run_suite(mycel_bench::SuiteOpts {
                gpu,
                progress: Some(Box::new(move |m| *p2.lock().unwrap() = m.to_string())),
                ..Default::default()
            });
            let _ = mycel_bench::record(&report);
            report
        });
        self.bench = Bench::Running(progress, h);
    }

    fn readout(&self, ui: &mut egui::Ui) {
        let s = self.engine.stats();
        let mono = |t: String| RichText::new(t).monospace().size(12.0);
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 18.0;
            ui.label(mono(format!("made {}/s", mycel_bench::human(s.rows_gen_per_s))));
            ui.label(mono(format!("processed {}/s", mycel_bench::human(s.rows_proc_per_s))));
            ui.label(mono(format!("{:.0} MB/s", s.mb_per_s)));
            ui.label(mono(format!("tick {:.2} ms (p50 {:.2}, p99 {:.2})", s.tick_ms, s.tick_p50, s.tick_p99)));
            ui.label(mono(format!("frame {:.1} ms (p99 {:.1})", self.frame_ms, self.frame_p99)).color(if self.frame_p99 > 6.5 { AMBER } else { TEXT }))
                .on_hover_text("Time between frames. The 0.2 target is a p99 under 6.5 ms at 165 Hz.");
            let frac = s.ram_used as f32 / s.ram_cap.max(1) as f32;
            ui.add(egui::ProgressBar::new(frac).desired_width(190.0).fill(if frac > 0.9 { WARN } else { ACCENT }).text(mono(format!("RAM {} / {} GB", gb(s.ram_used), gb(s.ram_cap)))));
            ui.label(mono(format!("process {} GB", gb(s.rss)))).on_hover_text("What the system says the whole process uses, including the GPU driver and the allocator's spare room");
            ui.label(mono(format!("VRAM {} / {} GB", gb(s.vram_used), gb(s.vram_cap))));
            ui.label(mono(format!("dropped {} rows", mycel_bench::human(s.dropped_rows as f64))).color(if s.dropped_rows > 0 { WARN } else { TEXT }));
            ui.label(mono(format!("{} threads, {}", s.threads, if s.paused { "paused" } else { "running" })));
            ui.label(mono(match &self.gpu {
                Some(_) => format!("GPU {}{}", self.gpu_note, if self.shared_device { " (shared)" } else { "" }),
                None => "no GPU".into(),
            }))
            .on_hover_text(&self.gpu_note);
            if !s.message.is_empty() {
                ui.label(mono(s.message.clone()).color(DIM));
            }
        });
    }

    fn inspector(&mut self, ui: &mut egui::Ui, graph: &GraphDesc, send: &mut Vec<Command>) {
        let Some(id) = self.editor.selected else {
            ui.weak("select a node to change its settings");
            ui.add_space(8.0);
            ui.weak("right-click the canvas to add nodes; drag from an output dot to an input dot to wire them; click a wire's middle dot to cut it; Delete removes the selected node");
            return;
        };
        let Some(node) = graph.nodes.iter().find(|n| n.id == id) else { return };
        let Some(info) = self.reg.get(&node.type_name) else { return };
        ui.label(RichText::new(format!("{} {}", info.type_name, id)).monospace().strong());
        ui.weak(info.help);
        ui.separator();
        egui::Grid::new("params").num_columns(2).spacing(vec2(8.0, 6.0)).show(ui, |ui| {
            for spec in &info.params {
                let current = node.params.iter().find(|(k, _)| k == spec.name).map(|(_, v)| v.clone()).unwrap_or(spec.default.clone());
                ui.label(spec.label).on_hover_text(spec.help);
                let mut set = |v: ParamValue| send.push(Command::SetParam { id, name: spec.name.into(), value: v });
                match (&spec.kind, current) {
                    (ParamKind::Float { min, max, log }, ParamValue::F(mut v)) => {
                        if ui.add(egui::Slider::new(&mut v, *min..=*max).logarithmic(*log).max_decimals(4)).changed() {
                            set(ParamValue::F(v));
                        }
                    }
                    (ParamKind::Int { min, max, log }, ParamValue::I(mut v)) => {
                        if ui.add(egui::Slider::new(&mut v, *min..=*max).logarithmic(*log)).changed() {
                            set(ParamValue::I(v));
                        }
                    }
                    (ParamKind::Choice(opts), ParamValue::C(mut c)) => {
                        let before = c;
                        egui::ComboBox::from_id_salt((id, spec.name)).selected_text(opts.get(c).copied().unwrap_or("")).show_ui(ui, |ui| {
                            for (i, o) in opts.iter().enumerate() {
                                ui.selectable_value(&mut c, i, *o);
                            }
                        });
                        if c != before {
                            set(ParamValue::C(c));
                        }
                    }
                    (ParamKind::Bool, ParamValue::B(mut b)) => {
                        if ui.checkbox(&mut b, "").changed() {
                            set(ParamValue::B(b));
                        }
                    }
                    (ParamKind::Text, ParamValue::T(t)) => {
                        let buf = self.texts.entry((id, spec.name.to_string())).or_insert(t.clone());
                        let r = ui.add(egui::TextEdit::singleline(buf).desired_width(180.0));
                        if r.lost_focus() && *buf != t {
                            set(ParamValue::T(buf.clone()));
                        }
                        if !r.has_focus() && *buf != t && !r.lost_focus() {
                            *buf = t;
                        }
                    }
                    (ParamKind::Button, _) => {
                        if ui.button(spec.label).clicked() {
                            set(ParamValue::B(true));
                        }
                    }
                    _ => {
                        ui.weak("?");
                    }
                }
                ui.end_row();
            }
        });
        let stats = self.engine.stats();
        if let Some(s) = stats.node(id) {
            ui.separator();
            let mono = |t: String| RichText::new(t).monospace().size(12.0);
            ui.label(mono(format!("in   {} rows/tick", mycel_bench::human(s.rows_in as f64))));
            ui.label(mono(format!("out  {} rows/tick", mycel_bench::human(s.rows_out as f64))));
            ui.label(mono(format!("time {:.3} ms/tick", s.ms)));
            ui.label(mono(format!("held {:.1} MB", s.held as f64 / 1e6)));
            if s.dropped > 0 {
                ui.label(mono(format!("capped {} rows this tick", mycel_bench::human(s.dropped as f64))).color(WARN));
            }
            if let Some(st) = &s.status {
                ui.label(mono(st.clone()).color(DIM));
            }
            if let Some(e) = &s.error {
                ui.label(mono(e.clone()).color(WARN));
            }
        }
        ui.separator();
        if ui.button("remove node").clicked() {
            send.push(Command::RemoveNode(id));
            self.editor.selected = None;
        }
    }

    fn bench_window(&mut self, ctx: &egui::Context, send: &mut Vec<Command>) {
        if let Bench::Running(_, h) = &self.bench
            && h.is_finished()
        {
            let Bench::Running(_, h) = std::mem::replace(&mut self.bench, Bench::Idle) else { unreachable!() };
            let text = match h.join() {
                Ok(r) => {
                    let path = mycel_bench::history_path();
                    let h = mycel_bench::History::load(&path);
                    let prev = h.runs.iter().rev().nth(1).filter(|p| p.version != r.version).or(h.runs.iter().rev().nth(1));
                    let cmp = prev.map(|p| r.compare(p).join("\n")).unwrap_or_default();
                    format!("{}\n{}\nsaved to {}", r.table(), cmp, path.display())
                }
                Err(_) => "the benchmark crashed".into(),
            };
            self.bench = Bench::Done(text);
            send.push(Command::Pause(false));
        }
        let mut open = true;
        match &self.bench {
            Bench::Idle => return,
            Bench::Running(p, _) => {
                egui::Window::new("benchmark").collapsible(false).show(ctx, |ui| {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(format!("running {}", p.lock().unwrap()));
                    });
                    ui.weak("the live graph is paused until this finishes");
                });
                return;
            }
            Bench::Done(t) => {
                let t = t.clone();
                egui::Window::new("results").open(&mut open).default_width(980.0).show(ctx, |ui| {
                    egui::ScrollArea::both().show(ui, |ui| {
                        ui.label(RichText::new(t).monospace().size(12.0));
                    });
                });
            }
        }
        if !open {
            self.bench = Bench::Idle;
        }
    }
}

impl eframe::App for MycelApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let now = Instant::now();
        let dt = now.duration_since(self.last_frame).as_secs_f64() * 1000.0;
        self.frame_ms = if self.frame_ms == 0.0 { dt } else { self.frame_ms * 0.9 + dt * 0.1 };
        self.last_frame = now;
        if self.frame_times.len() >= 600 {
            self.frame_times.pop_front();
        }
        self.frame_times.push_back(dt);
        self.frame_count += 1;
        if self.frame_count.is_multiple_of(30) || self.frame_times.len() < 30 {
            let mut v: Vec<f64> = self.frame_times.iter().copied().collect();
            v.sort_by(|a, b| a.total_cmp(b));
            self.frame_p99 = v[((v.len() - 1) as f64 * 0.99) as usize];
        }
        let ctx = ui.ctx().clone();
        let graph = self.engine.graph();
        let stats = self.engine.stats();
        let mut send = Vec::new();

        // Keys: F for watch mode, Esc to leave it, F11 for fullscreen.
        let typing = ctx.memory(|m| m.focused().is_some());
        if !typing {
            if ctx.input(|i| i.key_pressed(egui::Key::F)) {
                let on = !self.watch;
                self.set_watch(&ctx, on);
            }
            if self.watch && ctx.input(|i| i.key_pressed(egui::Key::Escape)) {
                self.set_watch(&ctx, false);
            }
        }
        if ctx.input(|i| i.key_pressed(egui::Key::F11)) {
            let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
            ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
        }
        if self.importer.take_drops(&ctx, &mut self.settings) {
            self.tab = Tab::Import;
            self.watch = false;
            self.save_settings();
        }
        {
            let mut slot = self.import_slot;
            let right = graph.nodes.iter().map(|n| n.pos[0]).fold(0.0f32, f32::max);
            let mut next = || {
                slot += 1;
                [right + 280.0, 40.0 + (slot % 5) as f32 * 90.0]
            };
            self.importer.scan(&self.settings, &graph, &mut send, &mut next);
            self.import_slot = slot;
        }
        let fps = 1000.0 / self.frame_ms.max(0.1);
        let opts = ViewOpts { effects: self.settings.effects, bloom: self.settings.bloom, hud: self.settings.hud, watch: self.watch, fps, frame_p99: self.frame_p99 };

        if self.watch {
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(BG).inner_margin(18.0)).show(ui, |ui| {
                self.views.ui(ui, &graph, self.engine.taps(), &stats, opts);
            });
            // A quiet hint that fades after a few seconds.
            let age = self.watch_since.elapsed().as_secs_f32();
            if age < 4.0 {
                let a = ((4.0 - age).min(1.0) * 200.0) as u8;
                let r = ctx.content_rect();
                ctx.layer_painter(egui::LayerId::new(egui::Order::Foreground, egui::Id::NULL.with("watch-hint"))).text(
                    r.center_bottom() - egui::vec2(0.0, 14.0),
                    egui::Align2::CENTER_BOTTOM,
                    "esc to leave  ·  f11 fullscreen",
                    egui::FontId::monospace(11.0),
                    egui::Color32::from_rgba_unmultiplied(0x8F, 0x78, 0xBC, a),
                );
            }
        } else {
            egui::Panel::top("toolbar").show(ui, |ui| {
                ui.add_space(4.0);
                self.toolbar(ui, &mut send);
                ui.add_space(3.0);
            });
            egui::Panel::bottom("readout").show(ui, |ui| {
                ui.add_space(3.0);
                self.readout(ui);
                ui.add_space(2.0);
            });
            let views_h = egui::Panel::bottom("views")
                .resizable(true)
                .default_size(self.settings.charts_height)
                .frame(egui::Frame::NONE.fill(BG).inner_margin(egui::Margin::symmetric(12, 8)))
                .show(ui, |ui| {
                    self.views.ui(ui, &graph, self.engine.taps(), &stats, opts);
                    ui.min_rect().height()
                })
                .response
                .rect
                .height();
            if (views_h - self.settings.charts_height).abs() > 2.0 && !ctx.input(|i| i.pointer.any_down()) {
                self.settings.charts_height = views_h;
                self.save_settings();
            }
            if self.tab == Tab::Graph {
                egui::Panel::right("inspector").default_size(320.0).show(ui, |ui| {
                    egui::ScrollArea::vertical().show(ui, |ui| self.inspector(ui, &graph, &mut send));
                });
            }
            egui::CentralPanel::default().frame(egui::Frame::NONE.fill(PANEL)).show(ui, |ui| {
                ui.add_space(4.0);
                ui.horizontal(|ui| {
                    ui.add_space(8.0);
                    for (t, name) in [(Tab::Graph, "graph"), (Tab::Import, "import")] {
                        let on = self.tab == t;
                        if ui.selectable_label(on, RichText::new(name).color(if on { AMBER } else { DIM })).clicked() {
                            self.tab = t;
                        }
                    }
                });
                match self.tab {
                    Tab::Graph => self.editor.ui(ui, &graph, &self.reg, &stats, &mut send),
                    Tab::Import => {
                        egui::Frame::NONE.inner_margin(egui::Margin::symmetric(14, 4)).show(ui, |ui| {
                            let cap = stats.ram_cap;
                            let mut slot = self.import_slot;
                            let right = graph.nodes.iter().map(|n| n.pos[0]).fold(0.0f32, f32::max);
                            let mut next = || {
                                slot += 1;
                                [right + 280.0, 40.0 + (slot % 5) as f32 * 90.0]
                            };
                            let before = self.settings.clone();
                            self.importer.ui(ui, &mut self.settings, cap, &mut send, &mut next);
                            self.import_slot = slot;
                            if self.settings != before {
                                self.save_settings();
                            }
                        });
                    }
                }
            });
        }

        if self.show_keys {
            egui::Window::new("how to").open(&mut self.show_keys).show(&ctx, |ui| {
                for l in [
                    "F: watch mode (views only); Esc: back; F11: fullscreen",
                    "drop .arrow files anywhere to import them",
                    "right-click the canvas: add a node",
                    "drag a node's title: move it",
                    "drag from an output dot to an input dot: connect",
                    "click the dot in the middle of a wire: disconnect",
                    "Delete: remove the selected node",
                    "drag empty canvas: pan",
                    "store nodes keep history; snapshot saves it as Arrow files",
                ] {
                    ui.label(l);
                }
            });
        }
        self.bench_window(&ctx, &mut send);
        for c in send {
            self.engine.send(c);
        }
        ctx.request_repaint();
    }

    fn on_exit(&mut self) {
        let _ = save_graph(&last_graph_path(), &self.engine.graph());
        self.save_settings();
    }
}
