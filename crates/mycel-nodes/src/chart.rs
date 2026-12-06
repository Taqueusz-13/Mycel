use std::collections::{BTreeMap, VecDeque};

use arrow_array::Float32Array;
use mycel_core::{Ctx, Kind, Node, NodeError, Outputs, Packet, ParamSpec, Params, Tap, outputs};

use crate::basics;
use crate::util::*;

pub const STYLES: &[&str] = &["auto", "lines", "points", "bars"];

/// Hands a small, chart-sized view of its input to the UI. Streams build up a rolling
/// history per series; tables and lists show their latest batch; grids show as an image.
pub struct Chart {
    p: Params,
    history: BTreeMap<u64, VecDeque<[f64; 2]>>,
}

impl Chart {
    pub fn new() -> Chart {
        Chart {
            p: Params::new(vec![
                ParamSpec::text("x", "x column", "t"),
                ParamSpec::text("y", "y column", "value"),
                ParamSpec::text("series", "series column", "series"),
                ParamSpec::float("window", "history seconds", 0.5, 3600.0, 10.0).log(),
                ParamSpec::int("points", "max points", 100, 2_000_000, 20_000).log(),
                ParamSpec::int("max_series", "max series", 1, 256, 8),
                ParamSpec::choice("style", "style", STYLES, 0),
            ]),
            history: BTreeMap::new(),
        }
    }
}

impl Node for Chart {
    basics!(ANY_IN, &[]);

    fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let Some(last) = inp[0].last() else { return Ok(outputs(0)) };
        let max_points = self.p.i("points") as usize;
        let style = self.p.c("style") as u8;
        match last.kind {
            Kind::Grid => {
                let [w, h] = last.shape.ok_or_else(|| NodeError("grid without a size".into()))?;
                let v = col(&last.data, "value")?
                    .as_any()
                    .downcast_ref::<Float32Array>()
                    .ok_or_else(|| NodeError("grid values should be f32".into()))?;
                let (mut lo, mut hi) = (f32::INFINITY, f32::NEG_INFINITY);
                for &x in v.values().iter() {
                    lo = lo.min(x);
                    hi = hi.max(x);
                }
                ctx.publish(Tap::Grid { w, h, values: v.values().to_vec(), min: lo, max: hi });
            }
            Kind::Stream => {
                let window = self.p.f("window");
                let per_tick = ((max_points as f64 * ctx.dt / window) as usize).max(64);
                let max_series = self.p.i("max_series") as usize;
                for p in &inp[0] {
                    let x = f64s(&p.data, self.p.t("x"))?;
                    let y = f64s(&p.data, self.p.t("y"))?;
                    let s = p.data.column_by_name(self.p.t("series")).map(|_| f64s(&p.data, self.p.t("series"))).transpose()?;
                    let stride = (p.rows() / per_tick).max(1);
                    for i in (0..p.rows()).step_by(stride) {
                        let key = s.as_ref().map_or(0, |s| s.values()[i].to_bits());
                        if !self.history.contains_key(&key) && self.history.len() >= max_series {
                            continue;
                        }
                        self.history.entry(key).or_default().push_back([x.values()[i], y.values()[i]]);
                    }
                }
                let per_series = (max_points / self.history.len().max(1)).max(16);
                for h in self.history.values_mut() {
                    while h.front().is_some_and(|p| ctx.t - p[0] > window) || h.len() > per_series {
                        h.pop_front();
                    }
                }
                self.history.retain(|_, h| !h.is_empty());
                let lines = self
                    .history
                    .iter()
                    .map(|(k, h)| (format!("{}", f64::from_bits(*k)), h.iter().copied().collect()))
                    .collect();
                ctx.publish(Tap::Lines { lines, style: if style == 0 { 1 } else { style } });
            }
            Kind::List => {
                let y = f64s(&last.data, "value")?;
                let stride = (y.len() / max_points).max(1);
                let pts = (0..y.len()).step_by(stride).map(|i| [i as f64, y.values()[i]]).collect();
                ctx.publish(Tap::Lines { lines: vec![("value".into(), pts)], style: if style == 0 { 3 } else { style } });
            }
            Kind::Table | Kind::Network => {
                let rb = &last.data;
                let ycol = if rb.column_by_name(self.p.t("y")).is_some() {
                    self.p.t("y").to_string()
                } else {
                    numeric_names(rb).into_iter().nth(1).or_else(|| numeric_names(rb).into_iter().next()).unwrap_or_default()
                };
                let y = f64s(rb, &ycol)?;
                let x = match rb.column_by_name(self.p.t("x")) {
                    Some(_) => Some(f64s(rb, self.p.t("x"))?),
                    None => numeric_names(rb).first().filter(|n| **n != ycol).map(|n| f64s(rb, n)).transpose()?,
                };
                let stride = (y.len() / max_points).max(1);
                let mut pts: Vec<[f64; 2]> =
                    (0..y.len()).step_by(stride).map(|i| [x.as_ref().map_or(i as f64, |x| x.values()[i]), y.values()[i]]).collect();
                let scatter = rb.column_by_name("x").is_some() && rb.column_by_name("y").is_some();
                let style = match style {
                    0 if scatter => 2,
                    0 => 1,
                    s => s,
                };
                if style != 2 {
                    pts.sort_by(|a, b| a[0].total_cmp(&b[0]));
                }
                ctx.publish(Tap::Lines { lines: vec![(ycol, pts)], style });
            }
        }
        Ok(outputs(0))
    }
}
