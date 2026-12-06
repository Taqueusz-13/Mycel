use std::sync::Arc;

use arrow_array::{ArrayRef, UInt32Array};
use mycel_core::{Ctx, Kind, Node, NodeError, Outputs, Packet, ParamSpec, Params, Rng, outputs};
use rayon::prelude::*;

use crate::basics;
use crate::util::*;

/// A cloud of points around moving cluster centres, in [-1, 1]².
pub struct Blobs {
    p: Params,
    acc: Accum,
    phase: Vec<(f64, f64, f64, f64)>,
}

impl Blobs {
    pub fn new() -> Blobs {
        Blobs {
            p: Params::new(vec![
                ParamSpec::float("rate", "points / s", 10.0, 1e10, 5e6).log(),
                ParamSpec::int("clusters", "clusters", 1, 256, 8),
                ParamSpec::float("spread", "spread", 0.001, 1.0, 0.08).log(),
                ParamSpec::float("speed", "orbit speed", 0.0, 5.0, 0.3),
            ]),
            acc: Accum::default(),
            phase: Vec::new(),
        }
    }
}

impl Node for Blobs {
    basics!(&[], TABLE_OUT);

    fn process(&mut self, ctx: &mut Ctx, _: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        let k = self.p.i("clusters").max(1) as usize;
        while self.phase.len() < k {
            let mut r = Rng::new();
            self.phase.push((r.f64() * 6.3, 0.2 + r.f64() * 0.6, 0.5 + r.f64() * 1.5, r.f64() * 2.0 - 1.0));
        }
        let n = self.acc.take(self.p.f("rate") * ctx.dt);
        if n == 0 {
            return Ok(out);
        }
        let bytes = n as u64 * 12 + 192;
        let Some(ticket) = ctx.reserve(bytes) else {
            ctx.note_capped(n as u64, bytes);
            ctx.status = Some("capped: no room for this tick's points".into());
            return Ok(out);
        };
        let (spread, speed, t) = (self.p.f("spread") as f32, self.p.f("speed"), ctx.t);
        let centres: Vec<(f32, f32)> = self.phase[..k]
            .iter()
            .map(|&(ph, rad, w, dir)| {
                let a = ph + t * speed * w * dir.signum();
                ((a.cos() * rad) as f32, ((a * 1.3).sin() * rad) as f32)
            })
            .collect();
        let mut xs = vec![0f32; n];
        let mut ys = vec![0f32; n];
        let mut cs = vec![0u32; n];
        let cl = chunk_len(n);
        xs.par_chunks_mut(cl).zip(ys.par_chunks_mut(cl)).zip(cs.par_chunks_mut(cl)).for_each(|((x, y), c)| {
            let mut r = Rng::new();
            for i in 0..x.len() {
                let ci = r.below(k as u64) as usize;
                let (cx, cy) = centres[ci];
                x[i] = cx + r.normal() as f32 * spread;
                y[i] = cy + r.normal() as f32 * spread;
                c[i] = ci as u32;
            }
        });
        let rb = table(vec![("x", arr_f32(xs)), ("y", arr_f32(ys)), ("cluster", Arc::new(UInt32Array::from(cs)) as ArrayRef)]);
        out[0].push(ctx.batch_with(ticket, Kind::Table, rb));
        Ok(out)
    }
}
