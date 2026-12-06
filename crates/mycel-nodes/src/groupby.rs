use std::collections::HashMap;

use mycel_core::{Ctx, Kind, Node, NodeError, Outputs, Packet, ParamSpec, Params, Ticket, outputs};
use rayon::prelude::*;

use crate::basics;
use crate::util::*;

pub const AGGS: &[&str] = &["sum", "mean", "count", "min", "max"];

#[derive(Clone, Copy)]
struct Acc {
    sum: f64,
    n: u64,
    lo: f64,
    hi: f64,
}

impl Acc {
    const EMPTY: Acc = Acc { sum: 0.0, n: 0, lo: f64::INFINITY, hi: f64::NEG_INFINITY };
    fn add(&mut self, x: f64) {
        self.sum += x;
        self.n += 1;
        self.lo = self.lo.min(x);
        self.hi = self.hi.max(x);
    }
    fn merge(&mut self, o: &Acc) {
        self.sum += o.sum;
        self.n += o.n;
        self.lo = self.lo.min(o.lo);
        self.hi = self.hi.max(o.hi);
    }
}

/// Groups rows by a key column and aggregates a value column, per tick or as a running total.
pub struct GroupBy {
    p: Params,
    running: HashMap<u64, Acc>,
    was_running: bool,
    ticket: Option<Ticket>,
}

impl GroupBy {
    pub fn new() -> GroupBy {
        GroupBy {
            p: Params::new(vec![
                ParamSpec::text("key", "group by", "series"),
                ParamSpec::text("value", "value", "value"),
                ParamSpec::choice("agg", "aggregate", AGGS, 1),
                ParamSpec::boolean("running", "running total", false),
                ParamSpec::int("max_groups", "max groups", 1, 100_000_000, 1_000_000).log(),
                ParamSpec::button("reset", "reset"),
            ]),
            running: HashMap::new(),
            was_running: false,
            ticket: None,
        }
    }
}

impl Node for GroupBy {
    basics!(ROWS_IN, TABLE_OUT);

    fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        let running = self.p.b("running");
        // Clear every tick when not running, and once when a running total starts.
        if self.p.take_button("reset") || !running || !self.was_running {
            self.running.clear();
        }
        self.was_running = running;
        let max_groups = self.p.i("max_groups") as usize;
        let mut tick: HashMap<u64, Acc> = HashMap::new();
        for p in &inp[0] {
            let k = f64s(&p.data, self.p.t("key"))?;
            let v = f64s(&p.data, self.p.t("value"))?;
            let (ks, vs) = (k.values(), v.values());
            let cl = chunk_len(ks.len());
            let part = ks
                .par_chunks(cl)
                .zip(vs.par_chunks(cl))
                .map(|(ks, vs)| {
                    let mut m: HashMap<u64, Acc> = HashMap::new();
                    for (k, &v) in ks.iter().zip(vs) {
                        m.entry(k.to_bits()).or_insert(Acc::EMPTY).add(v);
                    }
                    m
                })
                .reduce(HashMap::new, |mut a, b| {
                    for (k, x) in b {
                        a.entry(k).or_insert(Acc::EMPTY).merge(&x);
                    }
                    a
                });
            for (k, x) in part {
                tick.entry(k).or_insert(Acc::EMPTY).merge(&x);
            }
        }
        let mut over = false;
        for (k, x) in tick {
            if self.running.len() >= max_groups && !self.running.contains_key(&k) {
                over = true;
                continue;
            }
            self.running.entry(k).or_insert(Acc::EMPTY).merge(&x);
        }
        self.ticket.get_or_insert_with(|| ctx.budget.empty_ticket()).resize(self.running.capacity() as u64 * 48);
        if self.running.is_empty() {
            return Ok(out);
        }
        let mut rows: Vec<(f64, f64)> = self
            .running
            .iter()
            .map(|(k, a)| {
                let v = match self.p.c("agg") {
                    0 => a.sum,
                    1 => a.sum / a.n as f64,
                    2 => a.n as f64,
                    3 => a.lo,
                    _ => a.hi,
                };
                (f64::from_bits(*k), v)
            })
            .collect();
        rows.sort_by(|a, b| a.0.total_cmp(&b.0));
        let rb = table(vec![
            ("key", arr_f64(rows.iter().map(|r| r.0).collect())),
            (AGGS[self.p.c("agg")], arr_f64(rows.iter().map(|r| r.1).collect())),
        ]);
        out[0].extend(ctx.batch(Kind::Table, rb));
        ctx.status = Some(format!("{} groups{}", self.running.len(), if over { ", limit reached" } else { "" }));
        Ok(out)
    }

    fn held_bytes(&self) -> u64 {
        self.running.capacity() as u64 * 48
    }
}
