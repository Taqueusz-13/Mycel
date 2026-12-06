use std::sync::Arc;

use arrow_array::{ArrayRef, StringArray};
use mycel_core::{Ctx, Kind, Node, NodeError, Outputs, Packet, ParamSpec, Params, outputs};
use rayon::prelude::*;

use crate::basics;
use crate::util::*;

/// Count, mean, standard deviation, min and max, merged in parallel (Chan's method).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Moments {
    pub n: f64,
    pub mean: f64,
    pub m2: f64,
    pub min: f64,
    pub max: f64,
}

impl Moments {
    pub const EMPTY: Moments = Moments { n: 0.0, mean: 0.0, m2: 0.0, min: f64::INFINITY, max: f64::NEG_INFINITY };

    pub fn of(xs: &[f64]) -> Moments {
        let mut m = Moments::EMPTY;
        for &x in xs {
            if !x.is_finite() {
                continue;
            }
            m.n += 1.0;
            let d = x - m.mean;
            m.mean += d / m.n;
            m.m2 += d * (x - m.mean);
            m.min = m.min.min(x);
            m.max = m.max.max(x);
        }
        m
    }

    pub fn merge(a: Moments, b: Moments) -> Moments {
        if a.n == 0.0 {
            return b;
        }
        if b.n == 0.0 {
            return a;
        }
        let n = a.n + b.n;
        let d = b.mean - a.mean;
        Moments {
            n,
            mean: a.mean + d * b.n / n,
            m2: a.m2 + b.m2 + d * d * a.n * b.n / n,
            min: a.min.min(b.min),
            max: a.max.max(b.max),
        }
    }

    pub fn std(&self) -> f64 {
        if self.n > 1.0 { (self.m2 / (self.n - 1.0)).sqrt() } else { 0.0 }
    }
}

/// Summary numbers for each numeric column, per tick or over the whole run.
pub struct Stats {
    p: Params,
    running: Vec<(String, Moments)>,
    was_running: bool,
}

impl Stats {
    pub fn new() -> Stats {
        Stats {
            p: Params::new(vec![
                ParamSpec::text("columns", "columns (blank: all numbers)", ""),
                ParamSpec::boolean("running", "over the whole run", false),
                ParamSpec::button("reset", "reset"),
            ]),
            running: Vec::new(),
            was_running: false,
        }
    }
}

impl Node for Stats {
    basics!(ROWS_IN, TABLE_OUT);

    fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        let running = self.p.b("running");
        if self.p.take_button("reset") || !running || !self.was_running {
            self.running.clear();
        }
        self.was_running = running;
        if inp[0].is_empty() {
            return Ok(out);
        }
        let wanted: Vec<String> = self.p.t("columns").split(',').map(|s| s.trim().to_string()).filter(|s| !s.is_empty()).collect();
        for p in &inp[0] {
            let names = if wanted.is_empty() { numeric_names(&p.data) } else { wanted.clone() };
            for name in names {
                let c = f64s(&p.data, &name)?;
                let m = c
                    .values()
                    .par_chunks(chunk_len(c.len()))
                    .map(Moments::of)
                    .reduce(|| Moments::EMPTY, Moments::merge);
                match self.running.iter_mut().find(|(n, _)| *n == name) {
                    Some((_, r)) => *r = Moments::merge(*r, m),
                    None => self.running.push((name, m)),
                }
            }
        }
        let r = &self.running;
        let col = |f: fn(&Moments) -> f64| arr_f64(r.iter().map(|(_, m)| f(m)).collect());
        let rb = table(vec![
            ("column", Arc::new(StringArray::from_iter_values(r.iter().map(|(n, _)| n.as_str()))) as ArrayRef),
            ("count", col(|m| m.n)),
            ("mean", col(|m| m.mean)),
            ("std", col(|m| m.std())),
            ("min", col(|m| m.min)),
            ("max", col(|m| m.max)),
        ]);
        out[0].extend(ctx.batch(Kind::Table, rb));
        Ok(out)
    }
}
