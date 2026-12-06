use arrow_array::BooleanArray;
use arrow_select::filter::filter_record_batch;
use mycel_core::{Ctx, Node, NodeError, Outputs, Packet, ParamSpec, Params, outputs};
use rayon::prelude::*;

use crate::basics;
use crate::util::*;

pub const OPS: &[&str] = &[">", "<", ">=", "<=", "==", "!="];

/// Keeps rows whose column passes a comparison.
pub struct Filter {
    p: Params,
}

impl Filter {
    pub fn new() -> Filter {
        Filter {
            p: Params::new(vec![
                ParamSpec::text("column", "column", "value"),
                ParamSpec::choice("op", "keep if", OPS, 0),
                ParamSpec::float("value", "than", -1e12, 1e12, 0.0),
            ]),
        }
    }
}

impl Node for Filter {
    basics!(ROWS_IN, ROWS_OUT);

    fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        let (name, op, v) = (self.p.t("column").to_string(), self.p.c("op"), self.p.f("value"));
        for p in &inp[0] {
            let col = f64s(&p.data, &name)?;
            let xs = col.values();
            let mut mask = vec![false; xs.len()];
            let cl = chunk_len(xs.len());
            mask.par_chunks_mut(cl).zip(xs.par_chunks(cl)).for_each(|(m, x)| {
                for (m, &x) in m.iter_mut().zip(x) {
                    *m = match op {
                        0 => x > v,
                        1 => x < v,
                        2 => x >= v,
                        3 => x <= v,
                        4 => x == v,
                        _ => x != v,
                    };
                }
            });
            let rb = filter_record_batch(&p.data, &BooleanArray::from(mask))?;
            if rb.num_rows() == 0 {
                continue;
            }
            out[0].extend(ctx.batch(p.kind, rb));
        }
        Ok(out)
    }
}
