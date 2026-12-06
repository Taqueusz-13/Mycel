use std::sync::Arc;

use arrow_array::{ArrayRef, UInt32Array};
use mycel_core::{Ctx, Kind, Node, NodeError, Outputs, Packet, ParamSpec, Params, Rng, outputs};
use rayon::prelude::*;

use crate::basics;
use crate::util::*;

/// Random walks: many series, each wandering from where it was.
pub struct Walk {
    p: Params,
    state: Vec<f64>,
    rngs: Vec<Rng>,
    acc: Accum,
}

impl Walk {
    pub fn new() -> Walk {
        Walk {
            p: Params::new(vec![
                ParamSpec::float("rate", "rows / s", 10.0, 1e10, 1e6).log().help("Rows made per second across all series"),
                ParamSpec::int("series", "series", 1, 1_000_000, 64).log(),
                ParamSpec::float("step", "step size", 0.0, 10.0, 1.0),
                ParamSpec::float("pull", "pull to zero", 0.0, 1.0, 0.001).log(),
            ]),
            state: Vec::new(),
            rngs: Vec::new(),
            acc: Accum::default(),
        }
    }
}

impl Node for Walk {
    basics!(&[], STREAM_OUT);

    fn process(&mut self, ctx: &mut Ctx, _: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        let series = self.p.i("series").max(1) as usize;
        if self.state.len() != series {
            self.state.resize(series, 0.0);
            self.rngs.resize_with(series, Rng::new);
        }
        let n = self.acc.take(self.p.f("rate") * ctx.dt);
        if n == 0 {
            return Ok(out);
        }
        let bytes = n as u64 * 20 + 64 * 3;
        let Some(ticket) = ctx.reserve(bytes) else {
            ctx.note_capped(n as u64, bytes);
            ctx.status = Some("capped: no room for this tick's rows".into());
            return Ok(out);
        };
        let (step, pull) = (self.p.f("step"), self.p.f("pull"));
        let (t0, dt) = (ctx.t - ctx.dt, ctx.dt);
        let mut ts = vec![0f64; n];
        let mut ids = vec![0u32; n];
        let mut vals = vec![0f64; n];
        // Hand each series its own contiguous slice of the output.
        let base = n / series;
        let extra = n % series;
        let mut jobs = Vec::with_capacity(series);
        let (mut rt, mut ri, mut rv) = (&mut ts[..], &mut ids[..], &mut vals[..]);
        for (s, (st, rng)) in self.state.iter_mut().zip(self.rngs.iter_mut()).enumerate() {
            let len = base + usize::from(s < extra);
            let (a, b) = std::mem::take(&mut rt).split_at_mut(len);
            let (c, d) = std::mem::take(&mut ri).split_at_mut(len);
            let (e, f) = std::mem::take(&mut rv).split_at_mut(len);
            rt = b;
            ri = d;
            rv = f;
            jobs.push((s as u32, st, rng, a, c, e));
        }
        jobs.into_par_iter().for_each(|(s, st, rng, t, id, v)| {
            let len = t.len();
            for k in 0..len {
                *st += rng.normal() * step - *st * pull;
                t[k] = t0 + dt * (k + 1) as f64 / len as f64;
                id[k] = s;
                v[k] = *st;
            }
        });
        let rb = table(vec![
            ("t", arr_f64(ts)),
            ("series", Arc::new(UInt32Array::from(ids)) as ArrayRef),
            ("value", arr_f64(vals)),
        ]);
        out[0].push(ctx.batch_with(ticket, Kind::Stream, rb));
        Ok(out)
    }
}
