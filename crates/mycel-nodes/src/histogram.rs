use mycel_core::{Ctx, Kind, Node, NodeError, Outputs, Packet, ParamSpec, Params, outputs};
use rayon::prelude::*;

use crate::basics;
use crate::util::*;

/// Counts values into bins. With a fixed range, old counts fade by `decay` each tick.
pub struct Histogram {
    p: Params,
    counts: Vec<f64>,
}

impl Histogram {
    pub fn new() -> Histogram {
        Histogram {
            p: Params::new(vec![
                ParamSpec::text("column", "column", "value"),
                ParamSpec::int("bins", "bins", 2, 1_000_000, 128).log(),
                ParamSpec::boolean("auto", "range from data", true),
                ParamSpec::float("min", "min", -1e12, 1e12, -1.0),
                ParamSpec::float("max", "max", -1e12, 1e12, 1.0),
                ParamSpec::float("decay", "keep old counts", 0.0, 0.999, 0.0).help("Only with a fixed range"),
            ]),
            counts: Vec::new(),
        }
    }
}

impl Node for Histogram {
    basics!(ROWS_IN, TABLE_OUT);

    fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        if inp[0].is_empty() {
            return Ok(out);
        }
        let cols = inp[0].iter().map(|p| f64s(&p.data, self.p.t("column"))).collect::<Result<Vec<_>, _>>()?;
        let bins = self.p.i("bins") as usize;
        let auto = self.p.b("auto");
        let (lo, hi) = if auto {
            cols.par_iter()
                .flat_map(|c| c.values().par_chunks(chunk_len(c.len())))
                .map(|s| s.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &x| if x.is_finite() { (a.min(x), b.max(x)) } else { (a, b) }))
                .reduce(|| (f64::INFINITY, f64::NEG_INFINITY), |a, b| (a.0.min(b.0), a.1.max(b.1)))
        } else {
            (self.p.f("min"), self.p.f("max"))
        };
        if !(lo.is_finite() && hi.is_finite()) {
            return Ok(out);
        }
        let span = if hi > lo { hi - lo } else { 1.0 };
        let fresh: Vec<u64> = cols
            .par_iter()
            .flat_map(|c| c.values().par_chunks(chunk_len(c.len())))
            .map(|s| {
                let mut h = vec![0u64; bins];
                for &x in s {
                    let f = (x - lo) / span;
                    if (0.0..=1.0).contains(&f) {
                        h[((f * bins as f64) as usize).min(bins - 1)] += 1;
                    }
                }
                h
            })
            .reduce(|| vec![0u64; bins], |mut a, b| {
                a.iter_mut().zip(b).for_each(|(a, b)| *a += b);
                a
            });
        let decay = if auto { 0.0 } else { self.p.f("decay") };
        if self.counts.len() != bins {
            self.counts = vec![0.0; bins];
        }
        for (c, f) in self.counts.iter_mut().zip(&fresh) {
            *c = *c * decay + *f as f64;
        }
        let w = span / bins as f64;
        let rb = table(vec![
            ("center", arr_f64((0..bins).map(|i| lo + (i as f64 + 0.5) * w).collect())),
            ("count", arr_f64(self.counts.clone())),
        ]);
        out[0].extend(ctx.batch(Kind::Table, rb));
        Ok(out)
    }
}
