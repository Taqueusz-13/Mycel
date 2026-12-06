#![allow(clippy::type_complexity, clippy::needless_range_loop)]
//! Fixed benchmark suites, so each version of Mycel can be compared with the last.
//! Results are appended to `~/.local/share/mycel/bench/history.toml`.

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::time::Instant;

use arrow_array::{ArrayRef, Float32Array, Float64Array, RecordBatch};
use mycel_core::{EdgeDesc, Engine, EngineConfig, GpuDevice, Kind, ParamValue, Power, Registry, GIB, MIB};
use mycel_nodes::sort_algos::{self, ALGOS, Arr, Shared};
use serde::{Deserialize, Serialize};

pub struct SuiteOpts {
    /// Seconds each graph suite is measured for (after half a second of warm-up).
    pub seconds: f64,
    /// Size of the file written and streamed back. 0 skips the test.
    pub out_of_core_gb: f64,
    pub gpu: Option<Arc<dyn GpuDevice>>,
    /// Items for the fast sorts.
    pub sort_items: usize,
    /// Source rate for the graph suites. Ticks are at most 10 ms, so a tick makes at most
    /// rate / 100 rows; a result near this rate means the machine kept up with the limit.
    pub rate: f64,
    pub progress: Option<Box<dyn Fn(&str) + Send>>,
}

impl Default for SuiteOpts {
    fn default() -> Self {
        SuiteOpts { seconds: 5.0, out_of_core_gb: 4.0, gpu: None, sort_items: 20_000_000, rate: 2e9, progress: None }
    }
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct SuiteResult {
    pub name: String,
    /// The headline number: rows (or items) per second.
    pub rows_per_s: f64,
    pub mb_per_s: f64,
    pub peak_ram_mb: f64,
    pub peak_rss_mb: f64,
    pub tick_p50_ms: f64,
    pub tick_p99_ms: f64,
    #[serde(default)]
    pub note: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct BenchReport {
    pub version: String,
    pub commit: String,
    pub date: String,
    pub threads: usize,
    #[serde(default)]
    pub gpu: String,
    pub suites: Vec<SuiteResult>,
}

#[derive(Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct History {
    #[serde(default)]
    pub runs: Vec<BenchReport>,
}

pub fn history_path() -> PathBuf {
    mycel_io::data_dir().join("bench").join("history.toml")
}

impl History {
    pub fn load(path: &Path) -> History {
        std::fs::read_to_string(path).ok().and_then(|s| toml::from_str(&s).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(d) = path.parent() {
            std::fs::create_dir_all(d)?;
        }
        std::fs::write(path, toml::to_string(self).map_err(std::io::Error::other)?)
    }

    /// The most recent run from a different version, or failing that the last run.
    pub fn previous(&self, version: &str) -> Option<&BenchReport> {
        self.runs.iter().rev().find(|r| r.version != version).or(self.runs.last())
    }
}

/// "1.23B", "45.6M"
pub fn human(n: f64) -> String {
    match n {
        n if n >= 1e9 => format!("{:.2}B", n / 1e9),
        n if n >= 1e6 => format!("{:.1}M", n / 1e6),
        n if n >= 1e3 => format!("{:.1}k", n / 1e3),
        n => format!("{n:.0}"),
    }
}

impl BenchReport {
    /// One line per suite: this run against `prev`.
    pub fn compare(&self, prev: &BenchReport) -> Vec<String> {
        self.suites
            .iter()
            .map(|s| match prev.suites.iter().find(|p| p.name == s.name) {
                Some(p) if p.rows_per_s > 0.0 => {
                    let pct = (s.rows_per_s / p.rows_per_s - 1.0) * 100.0;
                    format!("{:<28} {:>9}/s  was {:>9}/s  {:+.1}%", s.name, human(s.rows_per_s), human(p.rows_per_s), pct)
                }
                _ => format!("{:<28} {:>9}/s  (new)", s.name, human(s.rows_per_s)),
            })
            .collect()
    }

    pub fn table(&self) -> String {
        let mut s = format!(
            "Mycel {} ({}) on {} threads{}\n{:<28} {:>11} {:>9} {:>10} {:>10} {:>8} {:>8}\n",
            self.version,
            self.commit,
            self.threads,
            if self.gpu.is_empty() { String::new() } else { format!(", {}", self.gpu) },
            "suite",
            "rows/s",
            "MB/s",
            "peak MB",
            "rss MB",
            "p50 ms",
            "p99 ms"
        );
        for r in &self.suites {
            s += &format!(
                "{:<28} {:>11} {:>9.0} {:>10.0} {:>10.0} {:>8.2} {:>8.2}  {}\n",
                r.name,
                human(r.rows_per_s),
                r.mb_per_s,
                r.peak_ram_mb,
                r.peak_rss_mb,
                r.tick_p50_ms,
                r.tick_p99_ms,
                r.note
            );
        }
        s
    }
}

type Wire = (&'static str, Vec<(&'static str, ParamValue)>);

/// Build a chain-shaped graph: nodes[0] feeds every node listed in `edges` by index.
fn build(reg: &Arc<Registry>, cfg: EngineConfig, nodes: Vec<Wire>, edges: &[(usize, usize)]) -> (Engine, Vec<u32>) {
    let mut e = Engine::new(reg.clone(), cfg);
    let ids: Vec<u32> = nodes
        .into_iter()
        .map(|(t, params)| {
            let id = e.add_node(t, [0.0; 2]).expect("node type");
            for (k, v) in params {
                e.set_param(id, k, v).expect("param");
            }
            id
        })
        .collect();
    for &(a, b) in edges {
        e.connect(EdgeDesc::new(ids[a], 0, ids[b], 0)).expect("edge");
    }
    (e, ids)
}

/// Tick as fast as possible for `seconds` after a warm-up and measure.
fn measure(name: &str, mut e: Engine, seconds: f64, rate_limit: f64, note: String) -> SuiteResult {
    let warm = Instant::now();
    let mut last = Instant::now();
    let mut tick = |e: &mut Engine| {
        let now = Instant::now();
        let dt = now.duration_since(last).as_secs_f64().clamp(0.0005, 0.01);
        last = now;
        e.step(dt);
    };
    while warm.elapsed().as_secs_f64() < 0.5 {
        tick(&mut e);
    }
    e.budget().reset_peak();
    let s0 = e.stats();
    let start = Instant::now();
    let mut rss_peak = 0;
    let mut mb_sum = 0.0;
    let mut samples = 0.0f64;
    while start.elapsed().as_secs_f64() < seconds {
        tick(&mut e);
        let s = e.stats();
        rss_peak = rss_peak.max(s.rss);
        mb_sum += s.mb_per_s;
        samples += 1.0;
    }
    let secs = start.elapsed().as_secs_f64();
    let s = e.stats();
    let proc = (s.total_rows_proc - s0.total_rows_proc) as f64 / secs;
    let gen_rate = (s.total_rows_gen - s0.total_rows_gen) as f64 / secs;
    let errors: Vec<String> = s.nodes.iter().filter_map(|n| n.error.clone()).collect();
    let note = format!("{note}; {} rows into nodes/s", human(proc));
    let note = if gen_rate >= rate_limit * 0.95 { format!("{note} (hit the rate limit)") } else { note };
    SuiteResult {
        name: name.into(),
        rows_per_s: if gen_rate > 0.0 { gen_rate } else { proc },
        mb_per_s: mb_sum / samples.max(1.0),
        peak_ram_mb: s.ram_peak as f64 / MIB as f64,
        peak_rss_mb: rss_peak as f64 / MIB as f64,
        tick_p50_ms: s.tick_p50,
        tick_p99_ms: s.tick_p99,
        note: if errors.is_empty() { note } else { format!("{note} ERRORS: {}", errors.join("; ")) },
    }
}

fn sort_suite(algo: usize, n: usize) -> SuiteResult {
    let s = Shared::new(sort_algos::fill(0, n, 7));
    s.unlimited.store(true, Relaxed);
    let t = Instant::now();
    sort_algos::run(algo, &mut Arr::new(&s));
    let secs = t.elapsed().as_secs_f64();
    let ok = s.data.windows(2).all(|w| w[0].load(Relaxed) <= w[1].load(Relaxed));
    let ops = s.compares.load(Relaxed) + s.writes.load(Relaxed);
    SuiteResult {
        name: format!("sort: {}", ALGOS[algo]),
        rows_per_s: n as f64 / secs,
        mb_per_s: n as f64 * 4.0 / secs / MIB as f64,
        note: format!("{} items in {secs:.2} s, {} ops/s{}", human(n as f64), human(ops as f64 / secs), if ok { "" } else { " NOT SORTED" }),
        ..Default::default()
    }
}

/// Write a file of `gb` gigabytes, then stream it back through a graph under a cap of a
/// quarter of its size. Returns the read result; the note says how the write went.
fn out_of_core(reg: &Arc<Registry>, gb: f64) -> SuiteResult {
    let path = mycel_io::data_dir().join("bench").join("out-of-core.arrow");
    let rows_per_batch = 1 << 20;
    let target = (gb * GIB as f64) as u64;
    let t = Instant::now();
    let mut rng = mycel_core::Rng::new();
    let schema = {
        let rb = make_ooc_batch(&mut rng, 1);
        rb.schema()
    };
    let mut sink = match mycel_io::IpcSink::create(&path, Kind::Table, None, &schema) {
        Ok(s) => s,
        Err(e) => return SuiteResult { name: "out of core".into(), note: format!("couldn't write: {e}"), ..Default::default() },
    };
    while sink.bytes < target {
        let rb = make_ooc_batch(&mut rng, rows_per_batch);
        if let Err(e) = sink.write(&rb) {
            return SuiteResult { name: "out of core".into(), note: format!("write failed: {e}"), ..Default::default() };
        }
    }
    let (rows, written) = (sink.rows, sink.bytes);
    let _ = sink.finish();
    let write_s = t.elapsed().as_secs_f64();

    let cap = (written / 4).clamp(64 * MIB, GIB);
    let cfg = EngineConfig { ram_cap: cap, ..Default::default() };
    let (mut e, ids) = build(
        reg,
        cfg,
        vec![
            (
                "file",
                vec![
                    ("path", ParamValue::T(path.display().to_string())),
                    ("rate", ParamValue::F(1e10)),
                    ("loop", ParamValue::B(false)),
                ],
            ),
            ("stats", vec![("running", ParamValue::B(true))]),
        ],
        &[(0, 1)],
    );
    let t = Instant::now();
    let mut rss_peak = 0;
    let mut last = Instant::now();
    loop {
        let now = Instant::now();
        e.step(now.duration_since(last).as_secs_f64().clamp(0.001, 0.05));
        last = now;
        let s = e.stats();
        rss_peak = rss_peak.max(s.rss);
        let done = s.node(ids[0]).and_then(|n| n.status.clone()).is_some_and(|st| st.starts_with("finished"));
        if done || s.node(ids[0]).is_some_and(|n| n.error.is_some()) || t.elapsed().as_secs() > 600 {
            break;
        }
    }
    let read_s = t.elapsed().as_secs_f64();
    let s = e.stats();
    let _ = std::fs::remove_file(&path);
    let within = s.ram_peak <= cap;
    SuiteResult {
        name: "out of core (read)".into(),
        rows_per_s: s.total_rows_gen as f64 / read_s,
        mb_per_s: written as f64 / read_s / MIB as f64,
        peak_ram_mb: s.ram_peak as f64 / MIB as f64,
        peak_rss_mb: rss_peak as f64 / MIB as f64,
        tick_p50_ms: s.tick_p50,
        tick_p99_ms: s.tick_p99,
        note: format!(
            "{} rows, {:.1} GB file, cap {} MB {}; wrote at {:.0} MB/s",
            human(rows as f64),
            written as f64 / GIB as f64,
            cap / MIB,
            if within && s.total_rows_gen == rows { "held" } else { "NOT HELD" },
            written as f64 / write_s / MIB as f64
        ),
    }
}

fn make_ooc_batch(rng: &mut mycel_core::Rng, n: usize) -> RecordBatch {
    let x: ArrayRef = Arc::new(Float32Array::from_iter_values((0..n).map(|_| rng.f32())));
    let y: ArrayRef = Arc::new(Float32Array::from_iter_values((0..n).map(|_| rng.f32())));
    let v: ArrayRef = Arc::new(Float64Array::from_iter_values((0..n).map(|_| rng.normal())));
    RecordBatch::try_from_iter([("x", x), ("y", y), ("value", v)]).expect("batch")
}

/// Run every suite.
pub fn run_suite(opts: SuiteOpts) -> BenchReport {
    let reg = Arc::new(mycel_nodes::registry());
    let say = |m: &str| {
        if let Some(p) = &opts.progress {
            p(m)
        }
    };
    let full = || EngineConfig { power: Power::Full, gpu: opts.gpu.clone(), ..Default::default() };
    let f = ParamValue::F;
    let mut suites = Vec::new();

    say("stream pipeline");
    let (e, _) = build(
        &reg,
        full(),
        vec![
            ("walk", vec![("rate", f(opts.rate)), ("series", ParamValue::I(1024))]),
            ("filter", vec![]),
            ("groupby", vec![]),
            ("stats", vec![]),
        ],
        &[(0, 1), (1, 2), (0, 3)],
    );
    suites.push(measure("stream pipeline", e, opts.seconds, opts.rate, "walk → filter → group-by, and stats".into()));

    say("points → density (cpu)");
    let (e, _) = build(
        &reg,
        full(),
        vec![("blobs", vec![("rate", f(opts.rate))]), ("density", vec![("gpu", ParamValue::B(false)), ("width", ParamValue::I(1024)), ("height", ParamValue::I(1024))])],
        &[(0, 1)],
    );
    suites.push(measure("points → density (cpu)", e, opts.seconds, opts.rate, "1024² grid".into()));

    if let Some(g) = &opts.gpu {
        say("points → density (gpu)");
        let (e, _) = build(
            &reg,
            full(),
            vec![("blobs", vec![("rate", f(opts.rate))]), ("density", vec![("width", ParamValue::I(1024)), ("height", ParamValue::I(1024))])],
            &[(0, 1)],
        );
        suites.push(measure("points → density (gpu)", e, opts.seconds, opts.rate, format!("1024² grid on {}", g.name())));
    }

    say("grid");
    let (e, _) = build(
        &reg,
        full(),
        vec![
            ("field", vec![("width", ParamValue::I(2048)), ("height", ParamValue::I(2048)), ("hz", f(1000.0))]),
            ("grid_pool", vec![]),
            ("grid_reduce", vec![]),
        ],
        &[(0, 1), (0, 2)],
    );
    suites.push(measure("grid 2048²", e, opts.seconds, f64::INFINITY, "noise → pool and reduce; rows are cells".into()));

    for algo in 0..ALGOS.len() {
        say(&format!("sort: {}", ALGOS[algo]));
        let n = if algo >= 5 { 30_000 } else { opts.sort_items };
        suites.push(sort_suite(algo, n));
    }

    if opts.out_of_core_gb > 0.0 {
        say("out of core");
        suites.push(out_of_core(&reg, opts.out_of_core_gb));
    }

    BenchReport {
        version: env!("CARGO_PKG_VERSION").into(),
        commit: option_env!("MYCEL_COMMIT").unwrap_or("dev").into(),
        date: mycel_io::timestamp(),
        threads: Power::Full.threads(),
        gpu: opts.gpu.as_ref().map(|g| g.name()).unwrap_or_default(),
        suites,
    }
}

/// Append a report to the history file and return comparison lines against the previous run.
pub fn record(report: &BenchReport) -> (Vec<String>, std::io::Result<()>) {
    let path = history_path();
    let mut h = History::load(&path);
    let lines = h.previous(&report.version).map(|p| report.compare(p)).unwrap_or_default();
    h.runs.push(report.clone());
    (lines, h.save(&path))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn history_round_trip() {
        let r = BenchReport {
            version: "0.1.0".into(),
            commit: "abc".into(),
            date: "2026-12-06_03-00-00".into(),
            threads: 20,
            gpu: String::new(),
            suites: vec![SuiteResult { name: "x".into(), rows_per_s: 100.0, ..Default::default() }],
        };
        let mut h = History::default();
        h.runs.push(r.clone());
        let path = std::env::temp_dir().join(format!("mycel-bench-{}.toml", mycel_io::timestamp()));
        h.save(&path).unwrap();
        let back = History::load(&path);
        assert_eq!(back, h);
        let mut r2 = r.clone();
        r2.version = "0.2.0".into();
        r2.suites[0].rows_per_s = 150.0;
        assert!(r2.compare(back.previous("0.2.0").unwrap())[0].contains("+50.0%"));
        std::fs::remove_file(path).unwrap();
    }
}
