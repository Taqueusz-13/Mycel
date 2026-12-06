use std::sync::Arc;

use mycel_core::{Batch, Ctx, Kind, Node, NodeError, Outputs, Packet, ParamSpec, Params, Ticket, outputs};
use rayon::prelude::*;

use crate::basics;
use crate::util::*;

/// Bins x/y points into a grid on the graphics card (or the CPU), with fading history.
pub struct Density {
    p: Params,
    grid: Vec<f32>,
    ticket: Option<Ticket>,
}

impl Density {
    pub fn new() -> Density {
        Density {
            p: Params::new(vec![
                ParamSpec::text("x", "x column", "x"),
                ParamSpec::text("y", "y column", "y"),
                ParamSpec::int("width", "width", 16, 8192, 512).log(),
                ParamSpec::int("height", "height", 16, 8192, 512).log(),
                ParamSpec::float("xmin", "x from", -1e9, 1e9, -1.0),
                ParamSpec::float("xmax", "x to", -1e9, 1e9, 1.0),
                ParamSpec::float("ymin", "y from", -1e9, 1e9, -1.0),
                ParamSpec::float("ymax", "y to", -1e9, 1e9, 1.0),
                ParamSpec::float("decay", "keep old counts", 0.0, 0.999, 0.85),
                ParamSpec::boolean("gpu", "use graphics card", true),
            ]),
            grid: Vec::new(),
            ticket: None,
        }
    }
}

/// CPU binning, split across the pool. Matches `mycel_gpu::density_cpu` bin for bin.
pub fn bin_cpu(xs: &[f32], ys: &[f32], range: [f32; 4], w: u32, h: u32) -> Vec<u32> {
    let cl = chunk_len(xs.len());
    xs.par_chunks(cl)
        .zip(ys.par_chunks(cl))
        .map(|(xs, ys)| {
            let mut out = vec![0u32; (w * h) as usize];
            let [x0, x1, y0, y1] = range;
            for (&x, &y) in xs.iter().zip(ys) {
                let fx = (x - x0) / (x1 - x0);
                let fy = (y - y0) / (y1 - y0);
                if !(fx >= 0.0 && fx < 1.0 && fy >= 0.0 && fy < 1.0) {
                    continue;
                }
                let bx = ((fx * w as f32) as u32).min(w - 1);
                let by = ((fy * h as f32) as u32).min(h - 1);
                out[(by * w + bx) as usize] += 1;
            }
            out
        })
        .reduce(
            || vec![0u32; (w * h) as usize],
            |mut a, b| {
                a.iter_mut().zip(b).for_each(|(a, b)| *a += b);
                a
            },
        )
}

impl Node for Density {
    basics!(ROWS_IN, GRID_OUT);

    fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        let (w, h) = (self.p.i("width") as u32, self.p.i("height") as u32);
        let cells = (w * h) as usize;
        let range = [self.p.f("xmin") as f32, self.p.f("xmax") as f32, self.p.f("ymin") as f32, self.p.f("ymax") as f32];
        if self.grid.len() != cells {
            self.grid = vec![0.0; cells];
        }
        self.ticket.get_or_insert_with(|| ctx.budget.empty_ticket()).resize(cells as u64 * 4);
        let decay = self.p.f("decay") as f32;
        self.grid.par_iter_mut().for_each(|g| *g *= decay);
        let use_gpu = self.p.b("gpu");
        let mut used = "cpu";
        for p in &inp[0] {
            let xs = f32s(&p.data, self.p.t("x"))?;
            let ys = f32s(&p.data, self.p.t("y"))?;
            let gpu_counts = match ctx.gpu {
                Some(g) if use_gpu => g.density(xs.values(), ys.values(), range, w, h),
                _ => None,
            };
            let counts = match gpu_counts {
                Some(c) => {
                    used = "gpu";
                    c
                }
                None => bin_cpu(xs.values(), ys.values(), range, w, h),
            };
            self.grid.par_iter_mut().zip(counts.par_iter()).for_each(|(g, &c)| *g += c as f32);
        }
        ctx.status = Some(match (use_gpu, ctx.gpu, used) {
            (_, Some(g), "gpu") => format!("on {}", g.name()),
            (true, None, _) => "on the CPU (no graphics card)".into(),
            _ => "on the CPU".into(),
        });
        let rb = table(vec![("value", arr_f32(self.grid.clone()))]);
        if let Some(t) = ctx.reserve(rb.get_array_memory_size() as u64) {
            out[0].push(Arc::new(Batch::with_ticket(t, Kind::Grid, rb).shaped(w as usize, h as usize)));
        }
        Ok(out)
    }

    fn held_bytes(&self) -> u64 {
        self.grid.len() as u64 * 4
    }
}
