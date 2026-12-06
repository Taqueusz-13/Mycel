use mycel_core::{Batch, Ctx, Kind, Node, NodeError, Outputs, Packet, ParamSpec, Params, Rng, outputs};
use rayon::prelude::*;
use std::sync::Arc;

use crate::basics;
use crate::util::*;

/// An animated grid of layered value noise.
pub struct Field {
    p: Params,
    since: f64,
    seed: u32,
}

impl Field {
    pub fn new() -> Field {
        Field {
            p: Params::new(vec![
                ParamSpec::int("width", "width", 8, 16384, 512).log(),
                ParamSpec::int("height", "height", 8, 16384, 512).log(),
                ParamSpec::float("hz", "frames / s", 1.0, 1000.0, 30.0).log(),
                ParamSpec::float("speed", "speed", 0.0, 10.0, 0.5),
                ParamSpec::float("scale", "scale", 0.5, 256.0, 8.0).log(),
                ParamSpec::int("octaves", "octaves", 1, 8, 4),
            ]),
            since: f64::MAX,
            seed: Rng::new().next_u64() as u32,
        }
    }
}

#[inline]
fn hash(x: i32, y: i32, z: i32, seed: u32) -> f32 {
    let mut h = (x as u32).wrapping_mul(0x8da6_b343) ^ (y as u32).wrapping_mul(0xd816_3841) ^ (z as u32).wrapping_mul(0xcb1a_b31f) ^ seed;
    h ^= h >> 13;
    h = h.wrapping_mul(0x5bd1_e995);
    h ^= h >> 15;
    (h & 0xff_ffff) as f32 / 0xff_ffff as f32
}

#[inline]
fn smooth(t: f32) -> f32 {
    t * t * (3.0 - 2.0 * t)
}

/// Value noise in 3D (x, y, time), roughly in [0, 1].
fn noise(x: f32, y: f32, z: f32, seed: u32) -> f32 {
    let (xi, yi, zi) = (x.floor() as i32, y.floor() as i32, z.floor() as i32);
    let (xf, yf, zf) = (smooth(x - xi as f32), smooth(y - yi as f32), smooth(z - zi as f32));
    let l = |a: f32, b: f32, t: f32| a + (b - a) * t;
    let layer = |zz: i32| {
        let a = l(hash(xi, yi, zz, seed), hash(xi + 1, yi, zz, seed), xf);
        let b = l(hash(xi, yi + 1, zz, seed), hash(xi + 1, yi + 1, zz, seed), xf);
        l(a, b, yf)
    };
    l(layer(zi), layer(zi + 1), zf)
}

impl Node for Field {
    basics!(&[], GRID_OUT);

    fn process(&mut self, ctx: &mut Ctx, _: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        self.since = if self.since == f64::MAX { f64::MAX } else { self.since + ctx.dt };
        if self.since < 1.0 / self.p.f("hz") {
            return Ok(out);
        }
        self.since = 0.0;
        let (w, h) = (self.p.i("width") as usize, self.p.i("height") as usize);
        let bytes = (w * h * 4) as u64 + 64;
        let Some(ticket) = ctx.reserve(bytes) else {
            ctx.note_capped((w * h) as u64, bytes);
            ctx.status = Some(format!("capped: a {w}×{h} grid needs {}", human_bytes(bytes)));
            return Ok(out);
        };
        let (scale, oct, seed) = (self.p.f("scale") as f32, self.p.i("octaves") as u32, self.seed);
        let z = (ctx.t * self.p.f("speed")) as f32;
        let mut v = vec![0f32; w * h];
        v.par_chunks_mut(w).enumerate().for_each(|(row, line)| {
            let y = row as f32 / h as f32 * scale;
            for (col, cell) in line.iter_mut().enumerate() {
                let x = col as f32 / w as f32 * scale * (w as f32 / h as f32);
                let (mut amp, mut freq, mut sum, mut norm) = (1.0, 1.0, 0.0, 0.0);
                for o in 0..oct {
                    sum += noise(x * freq, y * freq, z * freq + o as f32 * 17.0, seed) * amp;
                    norm += amp;
                    amp *= 0.5;
                    freq *= 2.0;
                }
                *cell = sum / norm;
            }
        });
        let rb = table(vec![("value", arr_f32(v))]);
        out[0].push(Arc::new(Batch::with_ticket(ticket, Kind::Grid, rb).shaped(w, h)));
        Ok(out)
    }
}
