use std::sync::Arc;

use mycel_core::{Batch, Ctx, Kind, Node, NodeError, Outputs, Packet, ParamSpec, Params, outputs};
use rayon::prelude::*;

use crate::basics;
use crate::util::*;

pub const AGGS: &[&str] = &["mean", "sum", "max", "min"];

fn grid_of(p: &Packet) -> Result<(&[f32], usize, usize), NodeError> {
    let [w, h] = p.shape.ok_or_else(|| NodeError("expected a grid with a size".into()))?;
    let v = col(&p.data, "value")?;
    let v = v
        .as_any()
        .downcast_ref::<arrow_array::Float32Array>()
        .ok_or_else(|| NodeError("grid values should be 32-bit floats".into()))?;
    if v.len() != w * h {
        return Err(NodeError(format!("grid says {w}×{h} but has {} cells", v.len())));
    }
    Ok((v.values(), w, h))
}

fn agg(xs: impl Iterator<Item = f32>, how: usize) -> f64 {
    let (mut s, mut n, mut lo, mut hi) = (0f64, 0usize, f32::INFINITY, f32::NEG_INFINITY);
    for x in xs {
        s += x as f64;
        n += 1;
        lo = lo.min(x);
        hi = hi.max(x);
    }
    match how {
        0 => s / n.max(1) as f64,
        1 => s,
        2 => hi as f64,
        _ => lo as f64,
    }
}

/// Collapses a grid to one value per row or column.
pub struct GridReduce {
    p: Params,
}

impl GridReduce {
    pub fn new() -> GridReduce {
        GridReduce {
            p: Params::new(vec![
                ParamSpec::choice("axis", "one value per", &["row", "column"], 0),
                ParamSpec::choice("agg", "aggregate", AGGS, 0),
            ]),
        }
    }
}

/// Per-row or per-column aggregate of a `w`×`h` grid.
pub fn reduce(v: &[f32], w: usize, h: usize, per_column: bool, how: usize) -> Vec<f64> {
    if per_column {
        (0..w).into_par_iter().map(|c| agg((0..h).map(|r| v[r * w + c]), how)).collect()
    } else {
        v.par_chunks(w).map(|row| agg(row.iter().copied(), how)).collect()
    }
}

impl Node for GridReduce {
    basics!(GRID_IN, TABLE_OUT);

    fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        for p in &inp[0] {
            let (v, w, h) = grid_of(p)?;
            let r = reduce(v, w, h, self.p.c("axis") == 1, self.p.c("agg"));
            let rb = table(vec![("index", arr_f64((0..r.len()).map(|i| i as f64).collect())), ("value", arr_f64(r))]);
            out[0].extend(ctx.batch(Kind::Table, rb));
        }
        Ok(out)
    }
}

/// Shrinks a grid by a whole factor, aggregating each block.
pub struct GridPool {
    p: Params,
}

impl GridPool {
    pub fn new() -> GridPool {
        GridPool {
            p: Params::new(vec![ParamSpec::int("factor", "shrink by", 2, 256, 4), ParamSpec::choice("agg", "aggregate", AGGS, 0)]),
        }
    }
}

impl Node for GridPool {
    basics!(GRID_IN, GRID_OUT);

    fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        let (k, how) = (self.p.i("factor") as usize, self.p.c("agg"));
        for p in &inp[0] {
            let (v, w, h) = grid_of(p)?;
            let (ow, oh) = (w.div_ceil(k), h.div_ceil(k));
            let mut o = vec![0f32; ow * oh];
            o.par_chunks_mut(ow).enumerate().for_each(|(oy, line)| {
                for (ox, cell) in line.iter_mut().enumerate() {
                    let ys = oy * k..((oy + 1) * k).min(h);
                    let xs = ox * k..((ox + 1) * k).min(w);
                    *cell = agg(ys.flat_map(|y| xs.clone().map(move |x| v[y * w + x])), how) as f32;
                }
            });
            let rb = table(vec![("value", arr_f32(o))]);
            if let Some(t) = ctx.reserve(rb.get_array_memory_size() as u64) {
                out[0].push(Arc::new(Batch::with_ticket(t, Kind::Grid, rb).shaped(ow, oh)));
            }
        }
        Ok(out)
    }
}
