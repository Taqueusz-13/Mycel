//! The Import tab: bring Arrow files in by dropping them on the window, picking them, typing a
//! path or saving them into a watched folder. Each file gets a preview before it's added.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, mpsc};
use std::time::{Instant, SystemTime};

use arrow_array::RecordBatch;
use arrow_cast::display::{ArrayFormatter, FormatOptions};
use arrow_ipc::reader::FileReader;
use egui::{RichText, vec2};
use mycel_core::{Command, EdgeDesc, GIB, GraphDesc, NodeDesc, ParamValue};
use mycel_nodes::file_source::{KINDS, parse_renames, parse_shape};

use crate::settings::Settings;
use crate::theme::*;

const PREVIEW_ROWS: usize = 20;

#[derive(Default, Clone)]
pub struct Preview {
    pub columns: Vec<(String, String)>,
    pub meta_kind: Option<String>,
    pub meta_shape: Option<String>,
    pub batches: usize,
    pub rows: u64,
    /// Bytes once decoded, summed batch by batch.
    pub memory: u64,
    pub disk: u64,
    pub head: Vec<Vec<String>>,
    pub counting: bool,
    pub error: Option<String>,
}

pub fn expand(p: &str) -> PathBuf {
    match (p.trim().strip_prefix("~/"), std::env::var("HOME")) {
        (Some(rest), Ok(home)) => PathBuf::from(home).join(rest),
        _ => PathBuf::from(p.trim()),
    }
}

fn head_rows(rb: &RecordBatch, n: usize) -> Vec<Vec<String>> {
    let opts = FormatOptions::default();
    let fmts: Vec<_> = rb.columns().iter().map(|c| ArrayFormatter::try_new(c.as_ref(), &opts).ok()).collect();
    (0..rb.num_rows().min(n))
        .map(|i| fmts.iter().map(|f| f.as_ref().map_or("?".into(), |f| f.value(i).to_string())).collect())
        .collect()
}

/// Read the schema and the first rows, then count the rest in the background.
fn load_preview(path: PathBuf, out: Arc<Mutex<Preview>>) {
    std::thread::spawn(move || {
        let set_err = |e: String| {
            let mut p = out.lock().unwrap();
            p.error = Some(e);
            p.counting = false;
        };
        let disk = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        let file = match std::fs::File::open(&path) {
            Ok(f) => f,
            Err(e) => return set_err(format!("can't open: {e}")),
        };
        let reader = match FileReader::try_new(std::io::BufReader::with_capacity(1 << 20, file), None) {
            Ok(r) => r,
            Err(e) => return set_err(format!("not an Arrow file: {e}")),
        };
        let schema = reader.schema();
        {
            let mut p = out.lock().unwrap();
            p.columns = schema.fields().iter().map(|f| (f.name().clone(), f.data_type().to_string())).collect();
            p.meta_kind = schema.metadata().get("mycel.kind").cloned();
            p.meta_shape = schema.metadata().get("mycel.shape").cloned();
            p.batches = reader.num_batches();
            p.disk = disk;
            p.counting = true;
        }
        for (i, b) in reader.enumerate() {
            match b {
                Ok(rb) => {
                    let mut p = out.lock().unwrap();
                    if i == 0 {
                        p.head = head_rows(&rb, PREVIEW_ROWS);
                    }
                    p.rows += rb.num_rows() as u64;
                    p.memory += rb.get_array_memory_size() as u64;
                }
                Err(e) => return set_err(format!("batch {i} is broken: {e}")),
            }
            if Arc::strong_count(&out) == 1 {
                return; // nobody is looking any more
            }
        }
        out.lock().unwrap().counting = false;
    });
}

/// What the file probably is, from its metadata or else its column names.
pub fn guess_kind(p: &Preview, renames: &[(String, String)]) -> (usize, &'static str) {
    if let Some(k) = &p.meta_kind
        && let Some(i) = KINDS.iter().position(|n| n == k)
    {
        return (i, "from the file");
    }
    let named = |c: &str| renames.iter().find(|(a, _)| a == c).map_or(c.to_string(), |(_, b)| b.clone());
    let has = |n: &str| p.columns.iter().any(|c| named(&c.0) == n);
    let i = if has("src") && has("dst") {
        5
    } else if has("index") && has("value") {
        4
    } else if has("t") {
        2
    } else if has("value") && p.meta_shape.is_some() {
        3
    } else {
        1
    };
    (i, "guessed from the columns")
}

struct Entry {
    path: PathBuf,
    preview: Arc<Mutex<Preview>>,
    kind: usize,
    kind_set: bool,
    shape: String,
    rename: String,
    rate: f64,
    with_chart: bool,
    from_watch: bool,
}

impl Entry {
    fn new(path: PathBuf, from_watch: bool) -> Entry {
        let preview = Arc::new(Mutex::new(Preview::default()));
        load_preview(path.clone(), preview.clone());
        Entry { path, preview, kind: 0, kind_set: false, shape: String::new(), rename: String::new(), rate: 1e7, with_chart: true, from_watch }
    }
}

pub struct Importer {
    entries: Vec<Entry>,
    selected: Option<usize>,
    typed: String,
    picker: Option<mpsc::Receiver<Vec<PathBuf>>>,
    last_scan: Instant,
    seen: HashMap<PathBuf, SystemTime>,
    pub message: String,
}

impl Default for Importer {
    fn default() -> Self {
        Importer {
            entries: Vec::new(),
            selected: None,
            typed: String::new(),
            picker: None,
            last_scan: Instant::now() - std::time::Duration::from_secs(10),
            seen: HashMap::new(),
            message: String::new(),
        }
    }
}

/// A file node, plus a chart wired to it so the data shows up in a view.
pub fn import_graph(path: &Path, rate: f64, kind: usize, shape: &str, rename: &str, with_chart: bool, at: [f32; 2]) -> GraphDesc {
    let mut g = GraphDesc::default();
    g.nodes.push(NodeDesc {
        id: 1,
        type_name: "file".into(),
        pos: at,
        params: vec![
            ("path".into(), ParamValue::T(path.display().to_string())),
            ("rate".into(), ParamValue::F(rate)),
            ("kind".into(), ParamValue::C(kind)),
            ("shape".into(), ParamValue::T(shape.into())),
            ("rename".into(), ParamValue::T(rename.into())),
        ],
    });
    if with_chart {
        g.nodes.push(NodeDesc { id: 2, type_name: "chart".into(), pos: [at[0] + 260.0, at[1]], params: vec![] });
        g.edges.push(EdgeDesc::new(1, 0, 2, 0));
    }
    g
}

impl Importer {
    pub fn add_path(&mut self, path: PathBuf, from_watch: bool) -> usize {
        if let Some(i) = self.entries.iter().position(|e| e.path == path) {
            return i;
        }
        self.entries.insert(0, Entry::new(path, from_watch));
        self.selected = self.selected.map(|s| s + 1);
        0
    }

    /// Paths dropped on the window. Returns true if any were taken.
    pub fn take_drops(&mut self, ctx: &egui::Context, settings: &mut Settings) -> bool {
        let dropped: Vec<PathBuf> = ctx.input(|i| i.raw.dropped_files.iter().map(|f| f.path().to_path_buf()).filter(|p| !p.as_os_str().is_empty()).collect());
        for p in &dropped {
            let i = self.add_path(p.clone(), false);
            self.selected = Some(i);
            remember(settings, p);
        }
        !dropped.is_empty()
    }

    /// Check the watched folder about once a second: new files are listed (and added to the
    /// graph if auto-add is on); a file a node already reads is reopened when it changes.
    pub fn scan(&mut self, settings: &Settings, graph: &GraphDesc, send: &mut Vec<Command>, next_pos: &mut dyn FnMut() -> [f32; 2]) {
        if self.last_scan.elapsed().as_secs_f32() < 1.0 || settings.watch_dir.trim().is_empty() {
            return;
        }
        self.last_scan = Instant::now();
        let dir = expand(&settings.watch_dir);
        let Ok(rd) = std::fs::read_dir(&dir) else { return };
        let first = self.seen.is_empty();
        for e in rd.flatten() {
            let path = e.path();
            if !path.extension().is_some_and(|x| x == "arrow" || x == "feather" || x == "ipc") {
                continue;
            }
            let Ok(mtime) = e.metadata().and_then(|m| m.modified()) else { continue };
            match self.seen.insert(path.clone(), mtime) {
                None => {
                    self.add_path(path.clone(), true);
                    if settings.watch_auto && !first {
                        send.push(Command::MergeGraph(import_graph(&path, 1e7, 0, "", "", true, next_pos())));
                        self.message = format!("added {}", path.display());
                    }
                }
                Some(old) if old != mtime => {
                    let p = path.display().to_string();
                    for n in graph.nodes.iter().filter(|n| n.type_name == "file") {
                        if n.params.iter().any(|(k, v)| k == "path" && matches!(v, ParamValue::T(t) if expand(t) == path || *t == p)) {
                            send.push(Command::SetParam { id: n.id, name: "reopen".into(), value: ParamValue::B(true) });
                        }
                    }
                    if let Some(e) = self.entries.iter_mut().find(|e| e.path == path) {
                        e.preview = Arc::new(Mutex::new(Preview::default()));
                        load_preview(path.clone(), e.preview.clone());
                    }
                    self.message = format!("{} changed, reopened", path.display());
                }
                _ => {}
            }
        }
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, settings: &mut Settings, ram_cap: u64, send: &mut Vec<Command>, next_pos: &mut dyn FnMut() -> [f32; 2]) {
        if let Some(rx) = &self.picker
            && let Ok(paths) = rx.try_recv()
        {
            self.picker = None;
            for p in paths {
                let i = self.add_path(p.clone(), false);
                self.selected = Some(i);
                remember(settings, &p);
            }
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if ui.add_enabled(self.picker.is_none(), egui::Button::new("pick files…")).clicked() {
                let (tx, rx) = mpsc::channel();
                std::thread::spawn(move || {
                    let picked = rfd::FileDialog::new().add_filter("Arrow", &["arrow", "feather", "ipc"]).pick_files().unwrap_or_default();
                    let _ = tx.send(picked);
                });
                self.picker = Some(rx);
            }
            ui.label(RichText::new("or drop files anywhere on the window, or type a path:").color(DIM));
            let r = ui.add(egui::TextEdit::singleline(&mut self.typed).desired_width(320.0).hint_text("~/data/clicks.arrow"));
            if (r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter))) || ui.button("open").clicked() {
                let p = expand(&self.typed);
                if p.exists() {
                    let i = self.add_path(p.clone(), false);
                    self.selected = Some(i);
                    remember(settings, &p);
                    self.typed.clear();
                } else {
                    self.message = format!("no file at {}", p.display());
                }
            }
        });
        ui.add_space(4.0);
        ui.horizontal(|ui| {
            ui.label(RichText::new("watched folder").color(DIM));
            ui.add(egui::TextEdit::singleline(&mut settings.watch_dir).desired_width(220.0));
            ui.checkbox(&mut settings.watch_auto, "add new files to the graph by themselves");
            let dir = expand(&settings.watch_dir);
            if !settings.watch_dir.trim().is_empty() && !dir.exists() && ui.button("create it").clicked() {
                self.message = match std::fs::create_dir_all(&dir) {
                    Ok(_) => format!("made {}", dir.display()),
                    Err(e) => format!("couldn't make it: {e}"),
                };
            }
        });
        if !self.message.is_empty() {
            ui.label(RichText::new(&self.message).color(DIM));
        }
        ui.add_space(6.0);
        if self.entries.is_empty() {
            for r in settings.recent.clone() {
                let p = PathBuf::from(&r);
                if p.exists() {
                    self.add_path(p, false);
                }
            }
        }
        let avail = ui.available_rect_before_wrap();
        let list_w = 300.0_f32.min(avail.width() * 0.35);
        ui.horizontal_top(|ui| {
            ui.allocate_ui(vec2(list_w, avail.height()), |ui| {
                ui.set_min_size(vec2(list_w, avail.height()));
                egui::ScrollArea::vertical().id_salt("import-list").show(ui, |ui| {
                    if self.entries.is_empty() {
                        ui.label(RichText::new("no files yet").color(DIM));
                    }
                    for (i, e) in self.entries.iter().enumerate() {
                        let name = e.path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                        let label = if e.from_watch { format!("{name}  ·  watched") } else { name };
                        if ui.selectable_label(self.selected == Some(i), label).on_hover_text(e.path.display().to_string()).clicked() {
                            self.selected = Some(i);
                        }
                    }
                });
            });
            ui.separator();
            ui.vertical(|ui| self.detail(ui, ram_cap, send, next_pos, settings));
        });
    }

    fn detail(&mut self, ui: &mut egui::Ui, ram_cap: u64, send: &mut Vec<Command>, next_pos: &mut dyn FnMut() -> [f32; 2], settings: &mut Settings) {
        let Some(e) = self.selected.and_then(|i| self.entries.get_mut(i)) else {
            ui.label(RichText::new("pick a file on the left to see what's in it").color(DIM));
            return;
        };
        let p = e.preview.lock().unwrap().clone();
        ui.label(RichText::new(e.path.display().to_string()).color(TEXT).strong());
        if let Some(err) = &p.error {
            ui.label(RichText::new(err).color(WARN));
            return;
        }
        if p.columns.is_empty() {
            ui.horizontal(|ui| {
                ui.spinner();
                ui.label("reading");
            });
            return;
        }
        let gb = |b: u64| b as f64 / GIB as f64;
        let rows = format!("{}{}", mycel_bench::human(p.rows as f64), if p.counting { " so far" } else { "" });
        ui.label(format!("{} rows  ·  {} batches  ·  {} on disk  ·  {} in memory", rows, p.batches, bytes(p.disk), bytes(p.memory)));
        let fits = p.memory <= ram_cap / 2;
        ui.label(
            RichText::new(if fits {
                format!("fits easily under your {:.0} GB cap", gb(ram_cap))
            } else {
                format!("bigger than half your {:.0} GB cap: it will stream from disk a batch at a time", gb(ram_cap))
            })
            .color(if fits { GREEN } else { AMBER }),
        );
        ui.add_space(6.0);
        let (guess, why) = guess_kind(&p, &parse_renames(&e.rename));
        if !e.kind_set {
            e.kind = guess;
        }
        egui::Grid::new("import-opts").num_columns(2).spacing(vec2(10.0, 6.0)).show(ui, |ui| {
            ui.label("kind");
            ui.horizontal(|ui| {
                let before = e.kind;
                egui::ComboBox::from_id_salt("import-kind").selected_text(if e.kind == 0 { "table" } else { KINDS[e.kind] }).show_ui(ui, |ui| {
                    for (i, k) in KINDS.iter().enumerate().skip(1) {
                        ui.selectable_value(&mut e.kind, i, *k);
                    }
                });
                if e.kind != before {
                    e.kind_set = true;
                }
                ui.label(RichText::new(if e.kind_set { "set by you" } else { why }).color(DIM));
            });
            ui.end_row();
            if KINDS[e.kind] == "grid" {
                ui.label("grid size");
                ui.horizontal(|ui| {
                    ui.add(egui::TextEdit::singleline(&mut e.shape).desired_width(120.0).hint_text(p.meta_shape.clone().unwrap_or("512x512".into())));
                    if !e.shape.is_empty() && parse_shape(&e.shape).is_none() {
                        ui.label(RichText::new("write it as WxH").color(WARN));
                    }
                });
                ui.end_row();
            }
            ui.label("rename columns");
            ui.horizontal(|ui| {
                ui.add(egui::TextEdit::singleline(&mut e.rename).desired_width(260.0).hint_text("time=t, val=value"));
                let n = parse_renames(&e.rename).len();
                if n > 0 {
                    ui.label(RichText::new(format!("{n} renamed")).color(DIM));
                }
            });
            ui.end_row();
            ui.label("rows / s");
            ui.add(egui::Slider::new(&mut e.rate, 1e3..=1e9).logarithmic(true));
            ui.end_row();
            ui.label("");
            ui.checkbox(&mut e.with_chart, "add a chart so it shows in the views");
            ui.end_row();
        });
        ui.add_space(4.0);
        if ui.button(RichText::new("add to graph").color(AMBER)).clicked() {
            // Stored kind index: 0 means "use the file's", so pass 0 when the guess came from it.
            let kind = if !e.kind_set && p.meta_kind.is_some() { 0 } else { e.kind };
            let shape = if e.shape.is_empty() { String::new() } else { e.shape.clone() };
            send.push(Command::MergeGraph(import_graph(&e.path, e.rate, kind, &shape, &e.rename, e.with_chart, next_pos())));
            self.message = format!("added {}", e.path.file_name().map(|s| s.to_string_lossy().to_string()).unwrap_or_default());
            remember(settings, &e.path.clone());
        }
        ui.add_space(8.0);
        ui.label(RichText::new("columns").color(DIM));
        egui::ScrollArea::both().id_salt("import-head").show(ui, |ui| {
            egui::Grid::new("import-table").striped(true).spacing(vec2(14.0, 3.0)).show(ui, |ui| {
                for (name, ty) in &p.columns {
                    ui.vertical(|ui| {
                        ui.label(RichText::new(name).color(TEXT).strong());
                        ui.label(RichText::new(ty).color(DIM).size(10.0));
                    });
                }
                ui.end_row();
                for row in &p.head {
                    for cell in row {
                        ui.label(RichText::new(cell).monospace());
                    }
                    ui.end_row();
                }
            });
        });
    }
}

fn bytes(b: u64) -> String {
    let b = b as f64;
    if b >= GIB as f64 {
        format!("{:.2} GB", b / GIB as f64)
    } else if b >= 1048576.0 {
        format!("{:.1} MB", b / 1048576.0)
    } else {
        format!("{:.0} KB", b / 1024.0)
    }
}

pub fn remember(settings: &mut Settings, p: &Path) {
    let s = p.display().to_string();
    settings.recent.retain(|r| *r != s);
    settings.recent.insert(0, s);
    settings.recent.truncate(12);
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow_array::{ArrayRef, Float64Array};

    #[test]
    fn preview_reads_schema_rows_and_kind() {
        let dir = std::env::temp_dir().join(format!("mycel-import-{}", mycel_io::timestamp()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("s.arrow");
        let t: ArrayRef = Arc::new(Float64Array::from((0..1000).map(|i| i as f64).collect::<Vec<_>>()));
        let v: ArrayRef = Arc::new(Float64Array::from(vec![0.5; 1000]));
        let rb = RecordBatch::try_from_iter([("t", t), ("value", v)]).unwrap();
        let mut w = arrow_ipc::writer::FileWriter::try_new(std::fs::File::create(&path).unwrap(), &rb.schema()).unwrap();
        w.write(&rb).unwrap();
        w.write(&rb).unwrap();
        w.finish().unwrap();
        let out = Arc::new(Mutex::new(Preview::default()));
        load_preview(path.clone(), out.clone());
        for _ in 0..200 {
            if !out.lock().unwrap().counting && !out.lock().unwrap().columns.is_empty() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        let p = out.lock().unwrap().clone();
        assert_eq!(p.rows, 2000);
        assert_eq!(p.batches, 2);
        assert_eq!(p.head.len(), PREVIEW_ROWS);
        assert_eq!(p.columns[0].0, "t");
        assert_eq!(guess_kind(&p, &[]).0, 2);
        let mut q = p.clone();
        q.columns[0].0 = "time".into();
        assert_eq!(guess_kind(&q, &[]).0, 1);
        assert_eq!(guess_kind(&q, &[("time".into(), "t".into())]).0, 2);
        let g = import_graph(&path, 1e6, 2, "", "", true, [0.0, 0.0]);
        assert_eq!(g.nodes.len(), 2);
        assert_eq!(g.edges.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
