use std::collections::{BTreeMap, VecDeque};

use mycel_core::{Ctx, Kind, Node, NodeError, Outputs, Packet, ParamSpec, Params, Ticket, outputs};
use rayon::prelude::*;

use crate::basics;
use crate::util::*;

/// Keeps the last N values per group and reports mean, min, max and last for each.
pub struct Window {
    p: Params,
    groups: BTreeMap<u64, VecDeque<f64>>,
    ticket: Option<Ticket>,
}

impl Window {
    pub fn new() -> Window {
        Window {
            p: Params::new(vec![
                ParamSpec::text("value", "value column", "value"),
                ParamSpec::text("group", "group column (blank: none)", "series"),
                ParamSpec::int("length", "window (rows)", 2, 10_000_000, 256).log(),
                ParamSpec::int("max_groups", "max groups", 1, 10_000_000, 100_000).log(),
            ]),
            groups: BTreeMap::new(),
            ticket: None,
        }
    }
}

impl Node for Window {
    basics!(ROWS_IN, TABLE_OUT);

    fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        if inp[0].is_empty() {
            return Ok(out);
        }
        let len = self.p.i("length") as usize;
        let max_groups = self.p.i("max_groups") as usize;
        let mut skipped = 0u64;
        for p in &inp[0] {
            let v = f64s(&p.data, self.p.t("value"))?;
            let g = match self.p.t("group").trim() {
                "" => None,
                n => Some(f64s(&p.data, n)?),
            };
            for (i, &x) in v.values().iter().enumerate() {
                let key = g.as_ref().map_or(0, |g| g.values()[i].to_bits());
                let full = self.groups.len() >= max_groups;
                let ring = match self.groups.get_mut(&key) {
                    Some(r) => r,
                    None if full => {
                        skipped += 1;
                        continue;
                    }
                    None => self.groups.entry(key).or_default(),
                };
                if ring.len() >= len {
                    ring.pop_front();
                }
                ring.push_back(x);
            }
        }
        for ring in self.groups.values_mut() {
            while ring.len() > len {
                ring.pop_front();
            }
        }
        let held = self.held_bytes();
        self.ticket.get_or_insert_with(|| ctx.budget.empty_ticket()).resize(held);
        let rows: Vec<(f64, f64, f64, f64, f64, f64)> = self
            .groups
            .par_iter()
            .map(|(k, r)| {
                let (mut s, mut lo, mut hi) = (0.0, f64::INFINITY, f64::NEG_INFINITY);
                for &x in r {
                    s += x;
                    lo = lo.min(x);
                    hi = hi.max(x);
                }
                (f64::from_bits(*k), s / r.len() as f64, lo, hi, *r.back().unwrap_or(&0.0), r.len() as f64)
            })
            .collect();
        let col = |f: fn(&(f64, f64, f64, f64, f64, f64)) -> f64| arr_f64(rows.iter().map(f).collect());
        let rb = table(vec![
            ("group", col(|r| r.0)),
            ("mean", col(|r| r.1)),
            ("min", col(|r| r.2)),
            ("max", col(|r| r.3)),
            ("last", col(|r| r.4)),
            ("count", col(|r| r.5)),
        ]);
        out[0].extend(ctx.batch(Kind::Table, rb));
        if skipped > 0 {
            ctx.status = Some(format!("{} groups (limit reached, {skipped} rows ignored)", self.groups.len()));
        } else {
            ctx.status = Some(format!("{} groups", self.groups.len()));
        }
        Ok(out)
    }

    fn held_bytes(&self) -> u64 {
        self.groups.values().map(|r| r.capacity() as u64 * 8 + 48).sum()
    }
}
