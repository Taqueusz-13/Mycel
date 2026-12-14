use std::sync::Arc;
use std::sync::atomic::Ordering::Relaxed;
use std::thread::JoinHandle;
use std::time::Instant;

use arrow_array::{ArrayRef, UInt32Array};
use mycel_core::{
    Ctx, Kind, KindSet, LiveArray, Node, NodeError, Outputs, Packet, ParamSpec, Params, PortSpec, Rng, Tap, Ticket, outputs,
};

use crate::basics;
use crate::sort_algos::{self, ALGOS, Arr, STARTS, Shared, Stopped};
use crate::util::*;

const OUTS: &[PortSpec] = &[
    PortSpec::new("array", KindSet::of(&[Kind::List])),
    PortSpec::new("progress", KindSet::of(&[Kind::Stream])),
];

/// The sorter's array as views see it.
/// Holds the array weakly, so stopping the sort frees its memory even while a view is open.
struct LiveSort {
    s: std::sync::Weak<Shared>,
    n: usize,
    algo: &'static str,
    generation: u64,
}

impl LiveArray for LiveSort {
    fn len(&self) -> usize {
        self.n
    }
    fn value(&self, i: usize) -> f32 {
        self.s.upgrade().map_or(0.0, |s| s.data[i].load(Relaxed) as f32 / self.n.max(1) as f32)
    }
    fn sample_into(&self, positions: &[usize], out: &mut [f32]) -> bool {
        let Some(s) = self.s.upgrade() else { return false };
        let scale = 1.0 / self.n.max(1) as f32;
        for (o, &i) in out.iter_mut().zip(positions) {
            *o = s.data[i].load(Relaxed) as f32 * scale;
        }
        true
    }
    fn touched(&self) -> Option<[usize; 2]> {
        let s = self.s.upgrade()?;
        Some([s.last_read.load(Relaxed) as usize, s.last_write.load(Relaxed) as usize])
    }
    fn done(&self) -> bool {
        self.s.upgrade().is_some_and(|s| s.done.load(Relaxed))
    }
    fn label(&self) -> String {
        self.algo.to_string()
    }
    fn counters(&self) -> Vec<(&'static str, u64)> {
        match self.s.upgrade() {
            Some(s) => vec![("compares", s.compares.load(Relaxed)), ("writes", s.writes.load(Relaxed))],
            None => Vec::new(),
        }
    }
    fn generation(&self) -> u64 {
        self.generation
    }
}

static GENERATION: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(1);

/// Holds a large array and sorts it on its own thread at a set speed.
pub struct Sorter {
    p: Params,
    shared: Option<Arc<Shared>>,
    thread: Option<JoinHandle<()>>,
    ticket: Option<Ticket>,
    cfg: (i64, usize, usize),
    started: Instant,
    finished: Option<(f64, f64)>,
    capped: Option<String>,
}

impl Sorter {
    pub fn new() -> Sorter {
        Sorter {
            p: Params::new(vec![
                ParamSpec::int("size", "items", 16, 2_000_000_000, 1_000_000).log(),
                ParamSpec::choice("algorithm", "algorithm", ALGOS, 0),
                ParamSpec::choice("start", "start from", STARTS, 0),
                ParamSpec::float("speed", "ops / s", 1e3, 1e10, 2e7).log().help("Compares plus writes per second. All the way right is flat out."),
                ParamSpec::int("view", "view samples", 64, 1 << 20, 4096).log(),
                ParamSpec::boolean("again", "start again when done", true),
                ParamSpec::button("restart", "restart"),
            ]),
            shared: None,
            thread: None,
            ticket: None,
            cfg: (0, usize::MAX, 0),
            started: Instant::now(),
            finished: None,
            capped: None,
        }
    }

    fn stop(&mut self) {
        if let Some(s) = &self.shared {
            s.stop.store(true, Relaxed);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
        self.shared = None;
        self.ticket = None;
    }

    fn start(&mut self, ctx: &Ctx) {
        self.stop();
        let (n, algo, start) = self.cfg;
        let n = n as usize;
        let needs_aux = matches!(algo, 1 | 4);
        let bytes = n as u64 * if needs_aux { 8 } else { 4 };
        let Some(ticket) = ctx.reserve(bytes) else {
            let room = ctx.budget.ram_cap().saturating_sub(ctx.budget.ram_used());
            self.capped = Some(format!("capped: {} items need {}, only {} free", human_count(n as f64), human_bytes(bytes), human_bytes(room)));
            return;
        };
        self.capped = None;
        let shared = Arc::new(Shared::new(sort_algos::fill(start, n, Rng::new().next_u64())));
        let s = shared.clone();
        self.thread = Some(
            std::thread::Builder::new()
                .name("mycel-sorter".into())
                .spawn(move || {
                    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sort_algos::run(algo, &mut Arr::new(&s))));
                    if let Err(e) = r
                        && !e.is::<Stopped>()
                    {
                        std::panic::resume_unwind(e);
                    }
                    s.done.store(true, Relaxed);
                })
                .expect("sorter thread"),
        );
        ctx.publish(Tap::Live(Arc::new(LiveSort {
            s: Arc::downgrade(&shared),
            n,
            algo: ALGOS[algo],
            generation: GENERATION.fetch_add(1, Relaxed),
        })));
        self.shared = Some(shared);
        self.ticket = Some(ticket);
        self.started = Instant::now();
        self.finished = None;
    }
}

impl Default for Sorter {
    fn default() -> Self {
        Sorter::new()
    }
}

impl Node for Sorter {
    basics!(&[], OUTS);

    fn process(&mut self, ctx: &mut Ctx, _: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(2);
        let cfg = (self.p.i("size"), self.p.c("algorithm"), self.p.c("start"));
        let again = self.p.b("again") && self.finished.is_some_and(|(_, at)| ctx.t - at > 2.0);
        if self.p.take_button("restart") || cfg != self.cfg || again {
            self.cfg = cfg;
            self.start(ctx);
        }
        if let Some(c) = &self.capped {
            ctx.status = Some(c.clone());
            return Ok(out);
        }
        let Some(s) = self.shared.clone() else { return Ok(out) };
        let speed = self.p.f("speed");
        s.unlimited.store(speed >= 9.9e9, Relaxed);
        let add = (speed * ctx.dt) as i64;
        let cap = (speed * 0.25) as i64;
        let _ = s.allowance.fetch_update(Relaxed, Relaxed, |a| Some((a.max(0) + add).min(cap.max(add))));

        let n = s.data.len();
        let view = (self.p.i("view") as usize).min(n);
        let idx: Vec<u32> = (0..view).map(|k| (k as u64 * n as u64 / view as u64) as u32).collect();
        let vals: Vec<f32> = idx.iter().map(|&i| s.data[i as usize].load(Relaxed) as f32 / n as f32).collect();
        let in_order = vals.windows(2).filter(|w| w[0] <= w[1]).count() as f64 / (view.max(2) - 1) as f64;
        let done = s.done.load(Relaxed);
        if done && self.finished.is_none() {
            self.finished = Some((self.started.elapsed().as_secs_f64(), ctx.t));
        }
        let (cmp, wr) = (s.compares.load(Relaxed), s.writes.load(Relaxed));
        out[0].extend(ctx.batch(Kind::List, table(vec![("index", Arc::new(UInt32Array::from(idx)) as ArrayRef), ("value", arr_f32(vals))])));
        out[1].extend(ctx.batch(
            Kind::Stream,
            table(vec![
                ("t", arr_f64(vec![ctx.t])),
                ("compares", arr_f64(vec![cmp as f64])),
                ("writes", arr_f64(vec![wr as f64])),
                ("sorted", arr_f64(vec![in_order])),
            ]),
        ));
        let algo = ALGOS[self.cfg.1];
        ctx.status = Some(match self.finished {
            Some((secs, _)) => format!("{algo} sorted {} in {secs:.2} s: {} compares, {} writes", human_count(n as f64), human_count(cmp as f64), human_count(wr as f64)),
            None => format!("{algo} on {}: {:.0}% in order, {} compares", human_count(n as f64), in_order * 100.0, human_count(cmp as f64)),
        });
        Ok(out)
    }

    fn held_bytes(&self) -> u64 {
        self.ticket.as_ref().map_or(0, |t| t.bytes())
    }

    fn shutdown(&mut self) {
        self.stop();
    }
}

impl Drop for Sorter {
    fn drop(&mut self) {
        self.stop();
    }
}
