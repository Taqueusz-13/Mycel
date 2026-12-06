use std::sync::Arc;

use arrow_array::RecordBatch;
use arrow_schema::{Field, Schema};
use mycel_core::{Ctx, Node, NodeError, Outputs, Packet, ParamSpec, Params, outputs};
use rayon::prelude::*;

use crate::basics;
use crate::util::*;

pub const OPS: &[&str] = &["a + b", "a − b", "a × b", "a ÷ b", "a ^ b", "min(a, b)", "max(a, b)", "|a|", "√a", "ln a", "eˣ (a)", "−a"];

/// Adds a column computed from one or two others. Leave `b` blank to use the constant.
pub struct Math {
    p: Params,
}

impl Math {
    pub fn new() -> Math {
        Math {
            p: Params::new(vec![
                ParamSpec::text("a", "a", "value"),
                ParamSpec::choice("op", "op", OPS, 2),
                ParamSpec::text("b", "b (blank: constant)", ""),
                ParamSpec::float("k", "constant", -1e9, 1e9, 2.0),
                ParamSpec::text("out", "new column", "result"),
            ]),
        }
    }
}

impl Node for Math {
    basics!(ROWS_IN, ROWS_OUT);

    fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        let (op, k) = (self.p.c("op"), self.p.f("k"));
        let name = match self.p.t("out").trim() {
            "" => "result".to_string(),
            s => s.to_string(),
        };
        for p in &inp[0] {
            let a = f64s(&p.data, self.p.t("a"))?;
            let b = match self.p.t("b").trim() {
                "" => None,
                n => Some(f64s(&p.data, n)?),
            };
            let (av, bv) = (a.values(), b.as_ref().map(|b| b.values()));
            let mut r = vec![0f64; av.len()];
            let cl = chunk_len(av.len());
            r.par_chunks_mut(cl).enumerate().for_each(|(ci, chunk)| {
                let off = ci * cl;
                for (j, o) in chunk.iter_mut().enumerate() {
                    let x = av[off + j];
                    let y = bv.map_or(k, |b| b[off + j]);
                    *o = match op {
                        0 => x + y,
                        1 => x - y,
                        2 => x * y,
                        3 => x / y,
                        4 => x.powf(y),
                        5 => x.min(y),
                        6 => x.max(y),
                        7 => x.abs(),
                        8 => x.sqrt(),
                        9 => x.ln(),
                        10 => x.exp(),
                        _ => -x,
                    };
                }
            });
            let schema = p.data.schema();
            let mut fields: Vec<Arc<Field>> = Vec::new();
            let mut cols = Vec::new();
            for (f, c) in schema.fields().iter().zip(p.data.columns()) {
                if f.name() != &name {
                    fields.push(f.clone());
                    cols.push(c.clone());
                }
            }
            fields.push(Arc::new(Field::new(&name, arrow_schema::DataType::Float64, false)));
            cols.push(arr_f64(r));
            let rb = RecordBatch::try_new(Arc::new(Schema::new(fields)), cols)?;
            out[0].extend(ctx.batch(p.kind, rb));
        }
        Ok(out)
    }
}
