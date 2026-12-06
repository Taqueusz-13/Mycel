use arrow_array::{BooleanArray, UInt32Array};
use arrow_select::{filter::filter_record_batch, take::take_record_batch};
use mycel_core::{Ctx, Node, NodeError, Outputs, Packet, ParamSpec, Params, Rng, outputs};
use rayon::prelude::*;

use crate::basics;
use crate::util::*;

/// Keeps a fraction of rows, at random or evenly spaced.
pub struct Sample {
    p: Params,
}

impl Sample {
    pub fn new() -> Sample {
        Sample {
            p: Params::new(vec![
                ParamSpec::float("fraction", "keep", 1e-7, 1.0, 0.01).log(),
                ParamSpec::choice("mode", "how", &["at random", "every nth"], 0),
            ]),
        }
    }
}

impl Node for Sample {
    basics!(ROWS_IN, ROWS_OUT);

    fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        let f = self.p.f("fraction");
        for p in &inp[0] {
            let n = p.rows();
            let rb = if self.p.c("mode") == 0 {
                let mut mask = vec![false; n];
                mask.par_chunks_mut(chunk_len(n)).for_each(|m| {
                    let mut r = Rng::new();
                    m.iter_mut().for_each(|m| *m = r.f64() < f);
                });
                filter_record_batch(&p.data, &BooleanArray::from(mask))?
            } else {
                let step = (1.0 / f).round().max(1.0) as usize;
                let idx: Vec<u32> = (0..n).step_by(step).map(|i| i as u32).collect();
                take_record_batch(&p.data, &UInt32Array::from(idx))?
            };
            if rb.num_rows() > 0 {
                out[0].extend(ctx.batch(p.kind, rb));
            }
        }
        Ok(out)
    }
}
