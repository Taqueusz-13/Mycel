use std::collections::{HashMap, VecDeque};
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use arc_swap::ArcSwap;
use crossbeam_channel::{Receiver, Sender, unbounded};
use parking_lot::Mutex;
use rayon::prelude::*;

use crate::stats::rss_bytes;
use crate::{
    Budget, Ctx, EdgeDesc, GpuDevice, GraphDesc, Node, NodeDesc, NodeStat, Packet, ParamValue, Power, Registry, Stats,
    Taps,
};

/// Writes a snapshot: (name, packets) per node that holds data. Returns a message.
pub type SnapshotFn = Arc<dyn Fn(Vec<(String, Vec<Packet>)>) -> Result<String, String> + Send + Sync>;

#[derive(Clone)]
pub struct EngineConfig {
    pub ram_cap: u64,
    pub vram_cap: u64,
    pub power: Power,
    pub tick_hz: f64,
    pub gpu: Option<Arc<dyn GpuDevice>>,
    pub budget: Option<Arc<Budget>>,
    pub snapshot: Option<SnapshotFn>,
}

impl Default for EngineConfig {
    fn default() -> Self {
        EngineConfig {
            ram_cap: 20 * crate::GIB,
            vram_cap: 10 * crate::GIB,
            power: Power::Full,
            tick_hz: 60.0,
            gpu: None,
            budget: None,
            snapshot: None,
        }
    }
}

/// Everything the outside world can ask of a running engine. Applied between ticks.
#[derive(Clone, Debug)]
pub enum Command {
    AddNode { type_name: String, pos: [f32; 2] },
    /// Add a node and set parameters on it in one go (the Import tab uses this).
    AddNodeWith { type_name: String, pos: [f32; 2], params: Vec<(String, ParamValue)> },
    RemoveNode(u32),
    Connect(EdgeDesc),
    Disconnect(EdgeDesc),
    SetParam { id: u32, name: String, value: ParamValue },
    MoveNode { id: u32, pos: [f32; 2] },
    LoadGraph(GraphDesc),
    /// Add a small graph next to what's there. Its node ids are only local to it: each node
    /// gets a fresh id and its edges are rewired to match.
    MergeGraph(GraphDesc),
    Clear,
    Pause(bool),
    SetPower(Power),
    SetCaps { ram: u64, vram: u64 },
    SetTickHz(f64),
    Snapshot,
    Shutdown,
}

struct Slot {
    id: u32,
    type_name: String,
    pos: [f32; 2],
    node: Box<dyn Node>,
    level: usize,
    stat: NodeStat,
}

/// Owns a graph of nodes and ticks it. Use [`Engine::spawn`] to run it on its own thread,
/// or call [`Engine::step`] directly (tests and the benchmark do).
pub struct Engine {
    registry: Arc<Registry>,
    slots: Vec<Slot>,
    edges: Vec<EdgeDesc>,
    next_id: u32,
    budget: Arc<Budget>,
    taps: Arc<Taps>,
    pool: rayon::ThreadPool,
    power: Power,
    tick_hz: f64,
    paused: bool,
    t: f64,
    tick: u64,
    gpu: Option<Arc<dyn GpuDevice>>,
    snapshot: Option<SnapshotFn>,
    levels_dirty: bool,
    graph_dirty: bool,
    tick_times: VecDeque<f64>,
    rows_gen_rate: f64,
    rows_proc_rate: f64,
    bytes_rate: f64,
    /// Bytes a recent tick produced, decaying slowly. Eviction leaves room for this much.
    tick_bytes_peak: f64,
    total_gen: u64,
    total_proc: u64,
    message: Arc<Mutex<String>>,
    stats: Arc<ArcSwap<Stats>>,
    graph_pub: Arc<ArcSwap<GraphDesc>>,
}

impl Engine {
    pub fn new(registry: Arc<Registry>, cfg: EngineConfig) -> Engine {
        let budget = cfg.budget.clone().unwrap_or_else(|| Budget::new(cfg.ram_cap, cfg.vram_cap));
        if let Some(g) = &cfg.gpu {
            g.set_polite(cfg.power == Power::Polite);
        }
        Engine {
            registry,
            slots: Vec::new(),
            edges: Vec::new(),
            next_id: 1,
            budget,
            taps: Arc::new(Taps::default()),
            pool: cfg.power.pool(),
            power: cfg.power,
            tick_hz: cfg.tick_hz,
            paused: false,
            t: 0.0,
            tick: 0,
            gpu: cfg.gpu,
            snapshot: cfg.snapshot,
            levels_dirty: true,
            graph_dirty: true,
            tick_times: VecDeque::with_capacity(512),
            rows_gen_rate: 0.0,
            rows_proc_rate: 0.0,
            bytes_rate: 0.0,
            tick_bytes_peak: 0.0,
            total_gen: 0,
            total_proc: 0,
            message: Arc::new(Mutex::new(String::new())),
            stats: Arc::new(ArcSwap::from_pointee(Stats::default())),
            graph_pub: Arc::new(ArcSwap::from_pointee(GraphDesc::default())),
        }
    }

    pub fn budget(&self) -> &Arc<Budget> {
        &self.budget
    }
    pub fn taps(&self) -> &Arc<Taps> {
        &self.taps
    }
    pub fn stats(&self) -> Arc<Stats> {
        self.stats.load_full()
    }
    pub fn tick_hz(&self) -> f64 {
        self.tick_hz.min(self.power.max_tick_hz())
    }

    pub fn add_node(&mut self, type_name: &str, pos: [f32; 2]) -> Result<u32, String> {
        let id = self.next_id;
        self.add_node_with_id(id, type_name, pos)?;
        Ok(id)
    }

    fn add_node_with_id(&mut self, id: u32, type_name: &str, pos: [f32; 2]) -> Result<(), String> {
        let node = self.registry.create(type_name).ok_or_else(|| format!("no node type called {type_name}"))?;
        if self.slots.iter().any(|s| s.id == id) {
            return Err(format!("node {id} already exists"));
        }
        self.slots.push(Slot {
            id,
            type_name: type_name.into(),
            pos,
            node,
            level: 0,
            stat: NodeStat { id, ..Default::default() },
        });
        self.next_id = self.next_id.max(id + 1);
        self.levels_dirty = true;
        self.graph_dirty = true;
        Ok(())
    }

    pub fn remove_node(&mut self, id: u32) {
        if let Some(i) = self.slots.iter().position(|s| s.id == id) {
            let mut s = self.slots.remove(i);
            s.node.shutdown();
        }
        self.edges.retain(|e| e.from != id && e.to != id);
        self.taps.remove(id);
        self.levels_dirty = true;
        self.graph_dirty = true;
    }

    fn slot(&self, id: u32) -> Option<&Slot> {
        self.slots.iter().find(|s| s.id == id)
    }

    /// Wire an output to an input. Refuses unknown ports, mismatched kinds and cycles.
    pub fn connect(&mut self, e: EdgeDesc) -> Result<(), String> {
        let from = self.slot(e.from).ok_or("unknown source node")?;
        let to = self.slot(e.to).ok_or("unknown target node")?;
        let out = from.node.outputs().get(e.from_port).ok_or("no such output")?;
        let inp = to.node.inputs().get(e.to_port).ok_or("no such input")?;
        if !out.kinds.intersects(inp.kinds) {
            return Err(format!(
                "{} gives {} but {} takes {}",
                out.name,
                out.kinds.names(),
                inp.name,
                inp.kinds.names()
            ));
        }
        if e.from == e.to || self.reaches(e.to, e.from) {
            return Err("that would make a loop".into());
        }
        if !self.edges.contains(&e) {
            self.edges.push(e);
        }
        self.levels_dirty = true;
        self.graph_dirty = true;
        Ok(())
    }

    pub fn disconnect(&mut self, e: EdgeDesc) {
        self.edges.retain(|x| *x != e);
        self.levels_dirty = true;
        self.graph_dirty = true;
    }

    /// Is `target` downstream of `start`?
    fn reaches(&self, start: u32, target: u32) -> bool {
        let mut stack = vec![start];
        let mut seen = vec![start];
        while let Some(n) = stack.pop() {
            if n == target {
                return true;
            }
            for e in self.edges.iter().filter(|e| e.from == n) {
                if !seen.contains(&e.to) {
                    seen.push(e.to);
                    stack.push(e.to);
                }
            }
        }
        false
    }

    pub fn set_param(&mut self, id: u32, name: &str, v: ParamValue) -> Result<(), String> {
        let s = self.slots.iter_mut().find(|s| s.id == id).ok_or("unknown node")?;
        if !s.node.params_mut().set(name, v) {
            return Err(format!("{} has no parameter {name} of that type", s.type_name));
        }
        self.graph_dirty = true;
        Ok(())
    }

    pub fn clear(&mut self) {
        let ids: Vec<u32> = self.slots.iter().map(|s| s.id).collect();
        for id in ids {
            self.remove_node(id);
        }
        self.next_id = 1;
    }

    /// Replace the graph. Bad edges or params are skipped and reported in the message.
    pub fn load(&mut self, g: &GraphDesc) {
        self.clear();
        let mut problems = Vec::new();
        for n in &g.nodes {
            if let Err(e) = self.add_node_with_id(n.id, &n.type_name, n.pos) {
                problems.push(e);
                continue;
            }
            for (k, v) in &n.params {
                let _ = self.set_param(n.id, k, v.clone());
            }
        }
        for e in &g.edges {
            if let Err(err) = self.connect(*e) {
                problems.push(err);
            }
        }
        if !problems.is_empty() {
            *self.message.lock() = format!("loaded with problems: {}", problems.join("; "));
        }
    }

    /// Add `g` alongside the current graph. Returns the new ids in `g`'s node order.
    pub fn merge(&mut self, g: &GraphDesc) -> Result<Vec<u32>, String> {
        let mut map = HashMap::new();
        let mut ids = Vec::new();
        for n in &g.nodes {
            let id = self.add_node(&n.type_name, n.pos)?;
            for (k, v) in &n.params {
                self.set_param(id, k, v.clone())?;
            }
            map.insert(n.id, id);
            ids.push(id);
        }
        for e in &g.edges {
            let (Some(&from), Some(&to)) = (map.get(&e.from), map.get(&e.to)) else { return Err("edge to a node not in the graph".into()) };
            self.connect(EdgeDesc::new(from, e.from_port, to, e.to_port))?;
        }
        Ok(ids)
    }

    pub fn graph_desc(&self) -> GraphDesc {
        GraphDesc {
            nodes: self
                .slots
                .iter()
                .map(|s| NodeDesc { id: s.id, type_name: s.type_name.clone(), pos: s.pos, params: s.node.params().saved() })
                .collect(),
            edges: self.edges.clone(),
        }
    }

    pub fn set_power(&mut self, p: Power) {
        if p != self.power {
            self.power = p;
            self.pool = p.pool();
        }
        if let Some(g) = &self.gpu {
            g.set_polite(p == Power::Polite);
        }
    }

    /// Apply a command. Errors are also put in the stats message.
    pub fn apply(&mut self, cmd: Command) -> Result<(), String> {
        let r = match cmd {
            Command::AddNode { type_name, pos } => self.add_node(&type_name, pos).map(|_| ()),
            Command::AddNodeWith { type_name, pos, params } => self.add_node(&type_name, pos).and_then(|id| {
                params.into_iter().try_for_each(|(k, v)| self.set_param(id, &k, v))
            }),
            Command::RemoveNode(id) => {
                self.remove_node(id);
                Ok(())
            }
            Command::Connect(e) => self.connect(e),
            Command::Disconnect(e) => {
                self.disconnect(e);
                Ok(())
            }
            Command::SetParam { id, name, value } => self.set_param(id, &name, value),
            Command::MoveNode { id, pos } => {
                if let Some(s) = self.slots.iter_mut().find(|s| s.id == id) {
                    s.pos = pos;
                    self.graph_dirty = true;
                }
                Ok(())
            }
            Command::LoadGraph(g) => {
                self.load(&g);
                Ok(())
            }
            Command::MergeGraph(g) => self.merge(&g).map(|_| ()),
            Command::Clear => {
                self.clear();
                Ok(())
            }
            Command::Pause(p) => {
                self.paused = p;
                Ok(())
            }
            Command::SetPower(p) => {
                self.set_power(p);
                Ok(())
            }
            Command::SetCaps { ram, vram } => {
                self.budget.set_caps(ram, vram);
                Ok(())
            }
            Command::SetTickHz(hz) => {
                self.tick_hz = hz.clamp(1.0, 1000.0);
                Ok(())
            }
            Command::Snapshot => self.take_snapshot(),
            Command::Shutdown => Ok(()),
        };
        if let Err(e) = &r {
            *self.message.lock() = e.clone();
        }
        r
    }

    fn take_snapshot(&mut self) -> Result<(), String> {
        let f = self.snapshot.clone().ok_or("snapshots aren't set up")?;
        let parts: Vec<(String, Vec<Packet>)> = self
            .slots
            .iter()
            .map(|s| (format!("{}-{}", s.type_name, s.id), s.node.snapshot()))
            .filter(|(_, p)| !p.is_empty())
            .collect();
        if parts.is_empty() {
            return Err("nothing to save: add a store node".into());
        }
        let msg = self.message.clone();
        *msg.lock() = "saving snapshot…".into();
        std::thread::spawn(move || {
            let r = f(parts);
            *msg.lock() = match r {
                Ok(m) | Err(m) => m,
            };
        });
        Ok(())
    }

    fn compute_levels(&mut self) {
        let ids: Vec<u32> = self.slots.iter().map(|s| s.id).collect();
        let mut level: HashMap<u32, usize> = ids.iter().map(|&i| (i, 0)).collect();
        // Longest path from a source. The graph is acyclic, so this settles in at most n passes.
        for _ in 0..ids.len() {
            let mut changed = false;
            for e in &self.edges {
                let want = level[&e.from] + 1;
                if level[&e.to] < want {
                    level.insert(e.to, want);
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        for s in &mut self.slots {
            s.level = level[&s.id];
        }
        self.slots.sort_by_key(|s| (s.level, s.id));
        self.levels_dirty = false;
    }

    /// Run one tick of `dt` seconds.
    pub fn step(&mut self, dt: f64) {
        if self.levels_dirty {
            self.compute_levels();
        }
        let start = Instant::now();
        self.t += dt;
        self.tick += 1;
        let max_level = self.slots.iter().map(|s| s.level).max().unwrap_or(0);
        let mut produced: HashMap<(u32, usize), Vec<Packet>> = HashMap::new();
        let (mut gen_rows, mut proc_rows, mut bytes_out) = (0u64, 0u64, 0u64);

        {
            let Engine { slots, edges, budget, taps, pool, gpu, t, tick, .. } = self;
            let (t, tick) = (*t, *tick);
            for level in 0..=max_level {
                let produced_ref = &produced;
                let edges = &*edges;
                let results: Vec<(u32, Vec<Vec<Packet>>)> = pool.install(|| {
                    slots
                        .par_iter_mut()
                        .filter(|s| s.level == level)
                        .map(|s| {
                            let n_in = s.node.inputs().len();
                            let mut inputs: Vec<Vec<Packet>> = vec![Vec::new(); n_in];
                            for e in edges.iter().filter(|e| e.to == s.id && e.to_port < n_in) {
                                if let Some(p) = produced_ref.get(&(e.from, e.from_port)) {
                                    inputs[e.to_port].extend(p.iter().cloned());
                                }
                            }
                            let rows_in: u64 = inputs.iter().flatten().map(|p| p.rows() as u64).sum();
                            let mut ctx = Ctx {
                                budget,
                                dt,
                                t,
                                tick,
                                gpu: gpu.as_ref(),
                                taps,
                                node_id: s.id,
                                dropped_rows: 0,
                                status: None,
                            };
                            let t0 = Instant::now();
                            let r = catch_unwind(AssertUnwindSafe(|| s.node.process(&mut ctx, &inputs)));
                            let ms = t0.elapsed().as_secs_f64() * 1000.0;
                            let n_out = s.node.outputs().len();
                            let outs = match r {
                                Ok(Ok(mut o)) => {
                                    o.resize(n_out, Vec::new());
                                    s.stat.error = None;
                                    o
                                }
                                Ok(Err(e)) => {
                                    s.stat.error = Some(e.0);
                                    vec![Vec::new(); n_out]
                                }
                                Err(p) => {
                                    let msg = p
                                        .downcast_ref::<String>()
                                        .cloned()
                                        .or_else(|| p.downcast_ref::<&str>().map(|s| s.to_string()))
                                        .unwrap_or_else(|| "panicked".into());
                                    s.stat.error = Some(format!("crashed: {msg}"));
                                    vec![Vec::new(); n_out]
                                }
                            };
                            let st = &mut s.stat;
                            st.rows_in = rows_in;
                            st.rows_out = outs.iter().flatten().map(|p| p.rows() as u64).sum();
                            st.bytes_out = outs.iter().flatten().map(|p| p.bytes()).sum();
                            st.dropped = ctx.dropped_rows;
                            st.ms = if st.ms == 0.0 { ms } else { st.ms * 0.9 + ms * 0.1 };
                            st.status = ctx.status;
                            st.held = s.node.held_bytes();
                            (s.id, outs)
                        })
                        .collect()
                });
                for (id, outs) in results {
                    for (port, packets) in outs.into_iter().enumerate() {
                        if !packets.is_empty() {
                            produced.insert((id, port), packets);
                        }
                    }
                }
            }
        }

        for s in &self.slots {
            if s.node.inputs().is_empty() {
                gen_rows += s.stat.rows_out;
            } else {
                proc_rows += s.stat.rows_in;
            }
            bytes_out += s.stat.bytes_out;
        }
        drop(produced);
        self.tick_bytes_peak = (self.tick_bytes_peak * 0.99).max(bytes_out as f64);
        self.evict();

        let tick_ms = start.elapsed().as_secs_f64() * 1000.0;
        if self.tick_times.len() >= 512 {
            self.tick_times.pop_front();
        }
        self.tick_times.push_back(tick_ms);
        self.total_gen += gen_rows;
        self.total_proc += proc_rows;
        let a = (dt * 2.0).clamp(0.02, 1.0);
        let per = |x: u64| if dt > 0.0 { x as f64 / dt } else { 0.0 };
        self.rows_gen_rate += (per(gen_rows) - self.rows_gen_rate) * a;
        self.rows_proc_rate += (per(proc_rows) - self.rows_proc_rate) * a;
        self.bytes_rate += (per(bytes_out) - self.bytes_rate) * a;
        self.publish(tick_ms);
    }

    /// Drop the oldest held data across all nodes until usage is under the cap minus headroom.
    /// The headroom fits what a tick produces, so new data is never refused while old data
    /// is still held.
    fn evict(&mut self) {
        let cap = self.budget.ram_cap();
        let fixed = (cap / 20).min(256 * crate::MIB);
        let headroom = fixed.max((self.tick_bytes_peak * 1.25) as u64).min(cap / 2);
        let target = cap.saturating_sub(headroom);
        for _ in 0..1_000_000 {
            if self.budget.ram_used() <= target {
                break;
            }
            let Some(slot) = self
                .slots
                .iter_mut()
                .filter_map(|s| s.node.oldest_seq().map(|q| (q, s)))
                .min_by_key(|(q, _)| *q)
                .map(|(_, s)| s)
            else {
                break;
            };
            match slot.node.evict_oldest() {
                Some((rows, bytes)) => self.budget.note_dropped(rows, bytes),
                None => break,
            }
        }
        for s in &mut self.slots {
            s.stat.held = s.node.held_bytes();
        }
    }

    fn publish(&mut self, tick_ms: f64) {
        let mut sorted: Vec<f64> = self.tick_times.iter().copied().collect();
        sorted.sort_by(|a, b| a.total_cmp(b));
        let pct = |p: f64| sorted.get(((sorted.len() as f64 - 1.0) * p).round() as usize).copied().unwrap_or(0.0);
        let stats = Stats {
            tick: self.tick,
            t: self.t,
            tick_ms,
            tick_p50: pct(0.5),
            tick_p99: pct(0.99),
            tick_hz: self.tick_hz(),
            rows_gen_per_s: self.rows_gen_rate,
            rows_proc_per_s: self.rows_proc_rate,
            mb_per_s: self.bytes_rate / crate::MIB as f64,
            total_rows_gen: self.total_gen,
            total_rows_proc: self.total_proc,
            ram_used: self.budget.ram_used(),
            ram_peak: self.budget.ram_peak(),
            ram_cap: self.budget.ram_cap(),
            vram_used: self.budget.vram_used(),
            vram_cap: self.budget.vram_cap(),
            rss: if self.tick.is_multiple_of(10) || self.tick < 3 { rss_bytes() } else { self.stats.load().rss },
            dropped_rows: self.budget.dropped_rows(),
            dropped_bytes: self.budget.dropped_bytes(),
            threads: self.power.threads(),
            power: self.power,
            paused: self.paused,
            gpu: self.gpu.as_ref().map(|g| g.name()),
            nodes: self.slots.iter().map(|s| s.stat.clone()).collect(),
            message: self.message.lock().clone(),
        };
        self.stats.store(Arc::new(stats));
        if self.graph_dirty {
            self.graph_pub.store(Arc::new(self.graph_desc()));
            self.graph_dirty = false;
        }
    }

    /// Publish stats and the graph without ticking (used while paused).
    pub fn publish_idle(&mut self) {
        if self.levels_dirty {
            self.compute_levels();
        }
        let last = self.tick_times.back().copied().unwrap_or(0.0);
        self.publish(last);
    }

    /// Run on a dedicated thread at the configured tick rate.
    pub fn spawn(mut self) -> EngineHandle {
        let (tx, rx): (Sender<Command>, Receiver<Command>) = unbounded();
        let stats = self.stats.clone();
        let graph = self.graph_pub.clone();
        let taps = self.taps.clone();
        let budget = self.budget.clone();
        let join = std::thread::Builder::new()
            .name("mycel-engine".into())
            .spawn(move || {
                let mut last = Instant::now();
                'run: loop {
                    while let Ok(cmd) = rx.try_recv() {
                        if matches!(cmd, Command::Shutdown) {
                            break 'run;
                        }
                        let _ = self.apply(cmd);
                    }
                    let period = Duration::from_secs_f64(1.0 / self.tick_hz());
                    if self.paused {
                        self.publish_idle();
                        if let Ok(cmd) = rx.recv_timeout(Duration::from_millis(30)) {
                            if matches!(cmd, Command::Shutdown) {
                                break 'run;
                            }
                            let _ = self.apply(cmd);
                        }
                        last = Instant::now();
                        continue;
                    }
                    let now = Instant::now();
                    let dt = now.duration_since(last).as_secs_f64().min(0.1);
                    last = now;
                    self.step(dt);
                    let spent = now.elapsed();
                    if spent < period {
                        // Wake early for commands instead of sleeping blind.
                        if let Ok(cmd) = rx.recv_timeout(period - spent) {
                            if matches!(cmd, Command::Shutdown) {
                                break 'run;
                            }
                            let _ = self.apply(cmd);
                            let left = period.saturating_sub(now.elapsed());
                            std::thread::sleep(left);
                        }
                    }
                }
                for s in &mut self.slots {
                    s.node.shutdown();
                }
            })
            .expect("engine thread");
        EngineHandle { tx, stats, graph, taps, budget, join: Some(join) }
    }
}

/// The app's grip on a running engine.
pub struct EngineHandle {
    tx: Sender<Command>,
    stats: Arc<ArcSwap<Stats>>,
    graph: Arc<ArcSwap<GraphDesc>>,
    taps: Arc<Taps>,
    budget: Arc<Budget>,
    join: Option<JoinHandle<()>>,
}

impl EngineHandle {
    pub fn send(&self, cmd: Command) {
        let _ = self.tx.send(cmd);
    }
    pub fn stats(&self) -> Arc<Stats> {
        self.stats.load_full()
    }
    pub fn graph(&self) -> Arc<GraphDesc> {
        self.graph.load_full()
    }
    pub fn taps(&self) -> &Arc<Taps> {
        &self.taps
    }
    pub fn budget(&self) -> &Arc<Budget> {
        &self.budget
    }
}

impl Drop for EngineHandle {
    fn drop(&mut self) {
        let _ = self.tx.send(Command::Shutdown);
        if let Some(j) = self.join.take() {
            let _ = j.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{Kind, KindSet, Node, NodeDesc, NodeError, Outputs, ParamSpec, Params, PortSpec, outputs};
    use arrow_array::{Array, ArrayRef, Float64Array, RecordBatch};
    use std::collections::VecDeque;

    const ROWS_OUT: &[PortSpec] = &[PortSpec::new("out", KindSet::ROWS)];
    const ROWS_IN: &[PortSpec] = &[PortSpec::new("in", KindSet::ROWS)];
    const GRID_IN: &[PortSpec] = &[PortSpec::new("in", KindSet::of(&[Kind::Grid]))];

    fn col(v: Vec<f64>) -> RecordBatch {
        let a: ArrayRef = Arc::new(Float64Array::from(v));
        RecordBatch::try_from_iter([("v", a)]).unwrap()
    }

    /// Emits [1,2,3] every tick.
    struct Src(Params);
    impl Node for Src {
        fn inputs(&self) -> &[PortSpec] {
            &[]
        }
        fn outputs(&self) -> &[PortSpec] {
            ROWS_OUT
        }
        fn params(&self) -> &Params {
            &self.0
        }
        fn params_mut(&mut self) -> &mut Params {
            &mut self.0
        }
        fn process(&mut self, ctx: &mut Ctx, _: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
            let mut o = outputs(1);
            o[0].extend(ctx.batch(Kind::Table, col(vec![1.0, 2.0, 3.0])));
            Ok(o)
        }
    }

    /// Doubles the `v` column; errors when `fail` is set.
    struct Double(Params);
    impl Node for Double {
        fn inputs(&self) -> &[PortSpec] {
            ROWS_IN
        }
        fn outputs(&self) -> &[PortSpec] {
            ROWS_OUT
        }
        fn params(&self) -> &Params {
            &self.0
        }
        fn params_mut(&mut self) -> &mut Params {
            &mut self.0
        }
        fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
            if self.0.b("fail") {
                return Err(NodeError("asked to fail".into()));
            }
            let mut o = outputs(1);
            for p in &inp[0] {
                let a = p.data.column(0).as_any().downcast_ref::<Float64Array>().unwrap();
                let v: Vec<f64> = a.values().iter().map(|x| x * 2.0).collect();
                o[0].extend(ctx.batch(Kind::Table, col(v)));
            }
            Ok(o)
        }
    }

    /// Keeps everything, publishing the last values it saw as text.
    struct Hoard(Params, VecDeque<Packet>);
    impl Node for Hoard {
        fn inputs(&self) -> &[PortSpec] {
            ROWS_IN
        }
        fn outputs(&self) -> &[PortSpec] {
            &[]
        }
        fn params(&self) -> &Params {
            &self.0
        }
        fn params_mut(&mut self) -> &mut Params {
            &mut self.0
        }
        fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
            for p in &inp[0] {
                let a = p.data.column(0).as_any().downcast_ref::<Float64Array>().unwrap();
                ctx.publish(crate::Tap::Text(format!("{:?}", a.values().to_vec())));
                self.1.push_back(p.clone());
            }
            Ok(vec![])
        }
        fn held_bytes(&self) -> u64 {
            self.1.iter().map(|p| p.bytes()).sum()
        }
        fn oldest_seq(&self) -> Option<u64> {
            self.1.front().map(|p| p.seq)
        }
        fn evict_oldest(&mut self) -> Option<(u64, u64)> {
            self.1.pop_front().map(|p| (p.rows() as u64, p.bytes()))
        }
    }

    /// Emits ~80 KB every tick.
    struct Big(Params);
    impl Node for Big {
        fn inputs(&self) -> &[PortSpec] {
            &[]
        }
        fn outputs(&self) -> &[PortSpec] {
            ROWS_OUT
        }
        fn params(&self) -> &Params {
            &self.0
        }
        fn params_mut(&mut self) -> &mut Params {
            &mut self.0
        }
        fn process(&mut self, ctx: &mut Ctx, _: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
            let n = self.0.i("n") as usize;
            Ok(vec![ctx.batch(Kind::Table, col(vec![0.5; n])).into_iter().collect()])
        }
    }

    struct GridSink(Params);
    impl Node for GridSink {
        fn inputs(&self) -> &[PortSpec] {
            GRID_IN
        }
        fn outputs(&self) -> &[PortSpec] {
            &[]
        }
        fn params(&self) -> &Params {
            &self.0
        }
        fn params_mut(&mut self) -> &mut Params {
            &mut self.0
        }
        fn process(&mut self, _: &mut Ctx, _: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
            Ok(vec![])
        }
    }

    fn engine(ram: u64) -> Engine {
        let mut r = Registry::new();
        r.register("src", "test", "", || Box::new(Src(Params::new(vec![]))));
        r.register("double", "test", "", || {
            Box::new(Double(Params::new(vec![ParamSpec::boolean("fail", "Fail", false)])))
        });
        r.register("hoard", "test", "", || Box::new(Hoard(Params::new(vec![]), VecDeque::new())));
        r.register("big", "test", "", || Box::new(Big(Params::new(vec![ParamSpec::int("n", "n", 1, 1 << 30, 10_000)]))));
        r.register("gridsink", "test", "", || Box::new(GridSink(Params::new(vec![]))));
        let cfg = EngineConfig { ram_cap: ram, power: Power::Polite, ..Default::default() };
        Engine::new(Arc::new(r), cfg)
    }

    #[test]
    fn connect_refuses_cycle() {
        let mut e = engine(1 << 30);
        let a = e.add_node("double", [0.0; 2]).unwrap();
        let b = e.add_node("double", [0.0; 2]).unwrap();
        e.connect(EdgeDesc::new(a, 0, b, 0)).unwrap();
        assert!(e.connect(EdgeDesc::new(b, 0, a, 0)).is_err());
        assert!(e.connect(EdgeDesc::new(a, 0, a, 0)).is_err());
        assert_eq!(e.graph_desc().edges.len(), 1);
    }

    #[test]
    fn connect_refuses_wrong_kind() {
        let mut e = engine(1 << 30);
        let a = e.add_node("src", [0.0; 2]).unwrap();
        let b = e.add_node("gridsink", [0.0; 2]).unwrap();
        assert!(e.connect(EdgeDesc::new(a, 0, b, 0)).is_err());
        assert!(e.connect(EdgeDesc::new(a, 3, b, 0)).is_err());
    }

    #[test]
    fn levels_run_in_order() {
        let mut e = engine(1 << 30);
        let h = e.add_node("hoard", [0.0; 2]).unwrap();
        let d = e.add_node("double", [0.0; 2]).unwrap();
        let s = e.add_node("src", [0.0; 2]).unwrap();
        e.connect(EdgeDesc::new(d, 0, h, 0)).unwrap();
        e.connect(EdgeDesc::new(s, 0, d, 0)).unwrap();
        e.step(0.016);
        match e.taps().get(h).as_deref() {
            Some(crate::Tap::Text(t)) => assert_eq!(t, "[2.0, 4.0, 6.0]"),
            other => panic!("{other:?}"),
        }
        let st = e.stats();
        assert_eq!(st.total_rows_gen, 3);
        assert_eq!(st.total_rows_proc, 6);
    }

    #[test]
    fn eviction_brings_usage_under_cap() {
        let cap = 1024 * 1024;
        let mut e = engine(cap);
        let b = e.add_node("big", [0.0; 2]).unwrap();
        let h = e.add_node("hoard", [0.0; 2]).unwrap();
        e.connect(EdgeDesc::new(b, 0, h, 0)).unwrap();
        for _ in 0..50 {
            e.step(0.016);
            assert!(e.budget().ram_used() <= cap);
        }
        assert!(e.budget().dropped_rows() > 0);
    }

    #[test]
    fn full_cap_drops_old_data_not_new() {
        let cap = 1024 * 1024;
        let mut e = engine(cap);
        let b = e.add_node("big", [0.0; 2]).unwrap();
        // 240 KB a tick against a 1 MB cap: more than the fixed headroom.
        e.set_param(b, "n", ParamValue::I(30_000)).unwrap();
        let h = e.add_node("hoard", [0.0; 2]).unwrap();
        e.connect(EdgeDesc::new(b, 0, h, 0)).unwrap();
        for i in 0..60 {
            e.step(0.016);
            if i > 2 {
                assert_eq!(e.stats().node(b).unwrap().dropped, 0, "tick {i}: the source was refused while old data was held");
            }
        }
    }

    #[test]
    fn lowering_cap_evicts_next_tick() {
        let mut e = engine(64 * 1024 * 1024);
        let b = e.add_node("big", [0.0; 2]).unwrap();
        let h = e.add_node("hoard", [0.0; 2]).unwrap();
        e.connect(EdgeDesc::new(b, 0, h, 0)).unwrap();
        for _ in 0..40 {
            e.step(0.016);
        }
        assert!(e.budget().ram_used() > 2 * 1024 * 1024);
        e.apply(Command::SetCaps { ram: 1024 * 1024, vram: 0 }).unwrap();
        e.step(0.016);
        assert!(e.budget().ram_used() <= 1024 * 1024);
    }

    #[test]
    fn node_error_is_reported_not_fatal() {
        let mut e = engine(1 << 30);
        let s = e.add_node("src", [0.0; 2]).unwrap();
        let d = e.add_node("double", [0.0; 2]).unwrap();
        e.connect(EdgeDesc::new(s, 0, d, 0)).unwrap();
        e.set_param(d, "fail", ParamValue::B(true)).unwrap();
        e.step(0.016);
        e.step(0.016);
        let st = e.stats();
        assert_eq!(st.node(d).unwrap().error.as_deref(), Some("asked to fail"));
        assert_eq!(st.tick, 2);
    }

    #[test]
    fn add_node_with_sets_params() {
        let mut e = engine(1 << 30);
        e.apply(Command::AddNodeWith {
            type_name: "big".into(),
            pos: [5.0, 6.0],
            params: vec![("n".into(), ParamValue::I(77))],
        })
        .unwrap();
        let g = e.graph_desc();
        assert_eq!(g.nodes.len(), 1);
        assert!(g.nodes[0].params.iter().any(|(k, v)| k == "n" && *v == ParamValue::I(77)));
        assert!(e.apply(Command::AddNodeWith { type_name: "big".into(), pos: [0.0; 2], params: vec![("nope".into(), ParamValue::I(1))] }).is_err());
    }

    #[test]
    fn merge_adds_beside_with_fresh_ids() {
        let mut e = engine(1 << 30);
        let s = e.add_node("src", [0.0; 2]).unwrap();
        let mut g = GraphDesc::default();
        g.nodes.push(NodeDesc { id: s, type_name: "src".into(), pos: [1.0, 1.0], params: vec![] });
        g.nodes.push(NodeDesc { id: 99, type_name: "hoard".into(), pos: [2.0, 2.0], params: vec![] });
        g.edges.push(EdgeDesc::new(s, 0, 99, 0));
        let ids = e.merge(&g).unwrap();
        assert_eq!(ids.len(), 2);
        assert!(!ids.contains(&s));
        let d = e.graph_desc();
        assert_eq!(d.nodes.len(), 3);
        assert_eq!(d.edges, vec![EdgeDesc::new(ids[0], 0, ids[1], 0)]);
    }

    #[test]
    fn graph_round_trips_through_load() {
        let mut e = engine(1 << 30);
        let s = e.add_node("src", [1.0, 2.0]).unwrap();
        let d = e.add_node("double", [3.0, 4.0]).unwrap();
        e.connect(EdgeDesc::new(s, 0, d, 0)).unwrap();
        e.set_param(d, "fail", ParamValue::B(true)).unwrap();
        let g = e.graph_desc();
        let mut e2 = engine(1 << 30);
        e2.load(&g);
        assert_eq!(e2.graph_desc(), g);
    }

    #[test]
    fn spawned_engine_ticks_and_shuts_down() {
        let mut e = engine(1 << 30);
        let s = e.add_node("src", [0.0; 2]).unwrap();
        let h = e.add_node("hoard", [0.0; 2]).unwrap();
        e.connect(EdgeDesc::new(s, 0, h, 0)).unwrap();
        let handle = e.spawn();
        std::thread::sleep(Duration::from_millis(150));
        assert!(handle.stats().tick > 1);
        assert_eq!(handle.graph().nodes.len(), 2);
        drop(handle);
    }
}
