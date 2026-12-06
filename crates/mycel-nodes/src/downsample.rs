
use arrow_array::UInt32Array;
use arrow_select::take::take_record_batch;
use mycel_core::{Ctx, Node, NodeError, Outputs, Packet, ParamSpec, Params, outputs};

use crate::basics;
use crate::util::*;

/// Shrinks rows to a few per bucket while keeping each bucket's first, last, lowest and
/// highest point, so peaks survive (the M4 method used for plotting huge series).
pub struct Downsample {
    p: Params,
}

impl Downsample {
    pub fn new() -> Downsample {
        Downsample {
            p: Params::new(vec![
                ParamSpec::text("x", "x column (blank: row order)", "t"),
                ParamSpec::text("y", "y column", "value"),
                ParamSpec::int("buckets", "buckets", 4, 1_000_000, 1000).log(),
            ]),
        }
    }
}

/// Row indices to keep: first, last, min and max of every bucket, in order.
pub fn m4(xs: Option<&[f64]>, ys: &[f64], buckets: usize) -> Vec<u32> {
    let n = ys.len();
    if n <= buckets * 4 {
        return (0..n as u32).collect();
    }
    let (lo, hi) = match xs {
        Some(x) => x.iter().fold((f64::INFINITY, f64::NEG_INFINITY), |(a, b), &v| (a.min(v), b.max(v))),
        None => (0.0, n as f64),
    };
    let span = if hi > lo { hi - lo } else { 1.0 };
    // first, last, min, max per bucket
    let mut b: Vec<[u32; 4]> = vec![[u32::MAX; 4]; buckets];
    for i in 0..n {
        let x = xs.map_or(i as f64, |x| x[i]);
        let k = (((x - lo) / span * buckets as f64) as usize).min(buckets - 1);
        let e = &mut b[k];
        let i32 = i as u32;
        if e[0] == u32::MAX {
            *e = [i32; 4];
            continue;
        }
        e[1] = i32;
        if ys[i] < ys[e[2] as usize] {
            e[2] = i32;
        }
        if ys[i] > ys[e[3] as usize] {
            e[3] = i32;
        }
    }
    let mut keep: Vec<u32> = b.into_iter().filter(|e| e[0] != u32::MAX).flatten().collect();
    keep.sort_unstable();
    keep.dedup();
    keep
}

impl Node for Downsample {
    basics!(ROWS_IN, ROWS_OUT);

    fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        let buckets = self.p.i("buckets") as usize;
        for p in &inp[0] {
            let ys = f64s(&p.data, self.p.t("y"))?;
            let xs = match self.p.t("x").trim() {
                "" => None,
                n => Some(f64s(&p.data, n)?),
            };
            let keep = m4(xs.as_ref().map(|x| &x.values()[..]), ys.values(), buckets);
            let rb = take_record_batch(&p.data, &UInt32Array::from(keep))?;
            out[0].extend(ctx.batch(p.kind, rb));
        }
        Ok(out)
    }
}
