use std::sync::{Arc, Mutex};
use std::time::Instant;

use egui::{RichText, vec2};
use mycel_core::{
    Budget, Command, Engine, EngineConfig, EngineHandle, GIB, GpuDevice, GraphDesc, ParamKind, ParamValue, Power, Registry,
};

use crate::charts::Charts;
use crate::editor::Editor;
use crate::examples;
use crate::settings::{Settings, graphs_dir};
use crate::theme::{self, *};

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
    charts: Charts,
    gpu: Option<Arc<dyn GpuDevice>>,
    gpu_note: String,
    texts: std::collections::HashMap<(u32, String), String>,
    frame_ms: f64,
    last_frame: Instant,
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
        theme::apply(&cc.egui_ctx);
        let settings = Settings::load_from(&Settings::path());
        let budget = Budget::new((settings.ram_gb * GIB as f64) as u64, (settings.vram_gb * GIB as f64) as u64);
        let (gpu, gpu_note): (Option<Arc<dyn GpuDevice>>, String) = match mycel_gpu::GpuContext::new(budget.clone()) {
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
            charts: Charts::default(),
            gpu,
            gpu_note,
            texts: Default::default(),
            frame_ms: 0.0,
            last_frame: Instant::now(),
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
            if ui.button("?").clicked() {
                self.show_keys = !self.show_keys;
            }
        });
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
            ui.label(mono(format!("frame {:.1} ms", self.frame_ms)));
            let frac = s.ram_used as f32 / s.ram_cap.max(1) as f32;
            ui.add(egui::ProgressBar::new(frac).desired_width(120.0).fill(if frac > 0.9 { WARN } else { ACCENT }).text(mono(format!("RAM {} / {} GB", gb(s.ram_used), gb(s.ram_cap)))));
            ui.label(mono(format!("process {} GB", gb(s.rss))));
            ui.label(mono(format!("VRAM {} / {} GB", gb(s.vram_used), gb(s.vram_cap))));
            ui.label(mono(format!("dropped {} rows", mycel_bench::human(s.dropped_rows as f64))).color(if s.dropped_rows > 0 { WARN } else { TEXT }));
            ui.label(mono(format!("{} threads, {}", s.threads, if s.paused { "paused" } else { "running" })));
            ui.label(mono(match &self.gpu {
                Some(_) => format!("GPU {}", self.gpu_note),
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
        let ctx = ui.ctx().clone();
        let graph = self.engine.graph();
        let stats = self.engine.stats();
        let mut send = Vec::new();

        egui::Panel::top("toolbar").show(ui, |ui| {
            ui.add_space(3.0);
            self.toolbar(ui, &mut send);
            ui.add_space(2.0);
        });
        egui::Panel::bottom("readout").show(ui, |ui| {
            ui.add_space(3.0);
            self.readout(ui);
            ui.add_space(2.0);
        });
        egui::Panel::right("inspector").default_size(320.0).show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| self.inspector(ui, &graph, &mut send));
        });
        let charts_h = egui::Panel::bottom("charts")
            .resizable(true)
            .default_size(self.settings.charts_height)
            .show(ui, |ui| {
                self.charts.ui(ui, &graph, self.engine.taps());
                ui.min_rect().height()
            })
            .response
            .rect
            .height();
        if (charts_h - self.settings.charts_height).abs() > 2.0 && !ctx.input(|i| i.pointer.any_down()) {
            self.settings.charts_height = charts_h;
            self.save_settings();
        }
        egui::CentralPanel::default().frame(egui::Frame::NONE).show(ui, |ui| {
            self.editor.ui(ui, &graph, &self.reg, &stats, &mut send);
        });

        if self.show_keys {
            egui::Window::new("how to").open(&mut self.show_keys).show(&ctx, |ui| {
                for l in [
                    "right-click the canvas: add a node",
                    "drag a node's title: move it",
                    "drag from an output dot to an input dot: connect",
                    "click the dot in the middle of a wire: disconnect",
                    "Delete: remove the selected node",
                    "drag empty canvas: pan",
                    "store nodes keep history; snapshot saves it as Arrow files",
                    "a file node can stream a snapshot (or any .arrow file) back in",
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
