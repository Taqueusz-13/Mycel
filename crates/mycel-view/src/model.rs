//! What each view remembers between frames, and how it turns into shapes. Everything here
//! runs on the CPU at the screen's rate and costs about one pass over the visible columns.

use std::sync::Arc;

use mycel_core::{LiveArray, Tap};

use crate::frame::{GridRef, HeatDraw, Shape, ViewFrame, WaterfallDraw};
use crate::palette::{self as pal, lin};

/// A value that glides toward its target instead of jumping. `rate` is how quickly, per second.
#[derive(Clone, Copy, Debug)]
pub struct Smooth {
    pub value: f32,
    pub target: f32,
    pub rate: f32,
    primed: bool,
}

impl Smooth {
    pub fn new(rate: f32) -> Smooth {
        Smooth { value: 0.0, target: 0.0, rate, primed: false }
    }
    /// Move toward `target`. The first call jumps straight there.
    pub fn update(&mut self, target: f32, dt: f32) -> f32 {
        self.target = target;
        if !self.primed || !self.value.is_finite() {
            self.value = target;
            self.primed = true;
        } else {
            self.value += (target - self.value) * (1.0 - (-self.rate * dt.max(0.0)).exp());
        }
        self.value
    }
}

/// Keep the lowest and highest point in each of `cols` x buckets, in x order. Peaks survive,
/// and the result is never more than `2 * cols` points however long the input is.
pub fn lod_minmax(pts: &[[f64; 2]], x0: f64, x1: f64, cols: usize) -> Vec<[f64; 2]> {
    if pts.len() <= cols * 2 || cols == 0 || x1 <= x0 {
        return pts.to_vec();
    }
    let mut out = Vec::with_capacity(cols * 2);
    let scale = cols as f64 / (x1 - x0);
    let mut i = 0;
    while i < pts.len() {
        let b = ((pts[i][0] - x0) * scale).floor();
        let (mut lo, mut hi) = (i, i);
        let mut j = i + 1;
        while j < pts.len() && ((pts[j][0] - x0) * scale).floor() == b {
            if pts[j][1] < pts[lo][1] {
                lo = j;
            }
            if pts[j][1] > pts[hi][1] {
                hi = j;
            }
            j += 1;
        }
        let (a, c) = if lo <= hi { (lo, hi) } else { (hi, lo) };
        out.push(pts[a]);
        if c != a {
            out.push(pts[c]);
        }
        i = j;
    }
    out
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SortStyle {
    Bars,
    Dots,
}

/// The sorter view: samples the live array once per pixel column, remembers where values
/// changed (write heat) and keeps a waterfall of past states.
pub struct SorterModel {
    generation: u64,
    n: usize,
    pub positions: Vec<usize>,
    pub values: Vec<f32>,
    prev: Vec<f32>,
    pub heat: Vec<f32>,
    pub active: [Option<usize>; 2],
    pub sweep: f32,
    pub done: bool,
    // Waterfall ring, one row per step.
    rows: usize,
    head: usize,
    row_clock: f32,
    dirty: Vec<(u32, Vec<f32>)>,
    reset: bool,
    pub label: String,
    pub counters: Vec<(&'static str, u64)>,
}

/// Rows kept in the waterfall, and how many are added each second while sorting.
pub const WATERFALL_ROWS: usize = 96;
pub const WATERFALL_HZ: f32 = 36.0;

impl Default for SorterModel {
    fn default() -> Self {
        SorterModel {
            generation: u64::MAX,
            n: 0,
            positions: Vec::new(),
            values: Vec::new(),
            prev: Vec::new(),
            heat: Vec::new(),
            active: [None; 2],
            sweep: 0.0,
            done: false,
            rows: WATERFALL_ROWS,
            head: 0,
            row_clock: 0.0,
            dirty: Vec::new(),
            reset: true,
            label: String::new(),
            counters: Vec::new(),
        }
    }
}

impl SorterModel {
    pub fn cols(&self) -> usize {
        self.positions.len()
    }

    /// Read the array for this frame. `max_cols` is the view's width in pixels.
    pub fn update(&mut self, live: &dyn LiveArray, max_cols: usize, dt: f32) {
        let n = live.len();
        let cols = n.min(max_cols.max(1));
        if live.generation() != self.generation || cols != self.cols() || n != self.n {
            self.generation = live.generation();
            self.n = n;
            // The middle of each bucket, so a 2e9 array costs the same as a small one.
            self.positions = (0..cols).map(|k| ((2 * k + 1) as u128 * n as u128 / (2 * cols) as u128) as usize).collect();
            self.values = vec![0.0; cols];
            self.prev.clear();
            self.heat = vec![0.0; cols];
            self.sweep = 0.0;
            self.head = 0;
            self.row_clock = 0.0;
            self.dirty.clear();
            self.reset = true;
        }
        if cols == 0 || !live.sample_into(&self.positions, &mut self.values) {
            return;
        }
        let fade = (-5.0 * dt).exp();
        if self.prev.len() == cols {
            for i in 0..cols {
                let changed = (self.values[i] - self.prev[i]).abs() > 1e-7;
                self.heat[i] = if changed { 1.0 } else { self.heat[i] * fade };
            }
        }
        self.prev.clone_from(&self.values);
        let to_col = |i: usize| ((i as u128 * cols as u128) / n.max(1) as u128) as usize;
        self.active = match live.touched() {
            Some([r, w]) if !live.done() => [Some(to_col(r).min(cols - 1)), Some(to_col(w).min(cols - 1))],
            _ => [None; 2],
        };
        self.done = live.done();
        self.sweep = if self.done { (self.sweep + dt * 0.8).min(1.3) } else { 0.0 };
        self.label = live.label();
        self.counters = live.counters();
        if !self.done || self.reset {
            self.row_clock += dt;
            if self.row_clock >= 1.0 / WATERFALL_HZ || self.reset {
                self.row_clock = 0.0;
                self.head = (self.head + 1) % self.rows;
                self.dirty.push((self.head as u32, self.values.clone()));
                if self.dirty.len() > self.rows {
                    self.dirty.remove(0);
                }
            }
        }
    }

    /// Shapes for the bars (or dots) and the waterfall below them.
    pub fn scene(&mut self, frame: &mut ViewFrame, style: SortStyle) {
        let [w, h] = [frame.size[0] as f32, frame.size[1] as f32];
        let cols = self.cols();
        if cols == 0 {
            return;
        }
        let fx = frame.effects;
        // Hundreds of tall bars side by side bloom a lot more than a few lines do.
        frame.bloom *= 0.6;
        let wf_h = (h * 0.22).round().clamp(24.0, 160.0);
        let gap = 10.0;
        let (top, bot) = (8.0, h - wf_h - gap);
        let bw = w / cols as f32;
        let inset = if bw >= 3.0 { 1.0 } else { 0.0 };
        frame.shapes.reserve(cols * 2 + 12);
        // Base line and ticks.
        let rule = lin(pal::LINE, 1.0, 1.0);
        frame.shapes.push(Shape::rect(0.0, bot, w, bot + 1.0, rule));
        for k in 0..=8 {
            let x = (w * k as f32 / 8.0).min(w - 1.0);
            frame.shapes.push(Shape::rect(x, bot, x + 1.0, bot + 4.0, rule));
        }
        let sweep_x = self.sweep * w * 1.15;
        for i in 0..cols {
            let v = self.values[i];
            let x0 = i as f32 * bw;
            let x = x0 + inset;
            let x1 = (x0 + bw).max(x + 1.0);
            let y = bot - (v * (bot - top)).max(1.5);
            let swept = self.done && x0 < sweep_x;
            let base = if swept { pal::ramp(&pal::RAMP_GREEN, v) } else { pal::ramp(&pal::RAMP_VIOLET, v) };
            let heat = if fx { self.heat[i] } else { 0.0 };
            let is_active = self.active.contains(&Some(i));
            let (c, gain) = if is_active {
                (pal::AMBER, if fx { 1.6 } else { 1.0 })
            } else if heat > 0.02 {
                (pal::mix(base, pal::AMBER, heat * 0.6), 1.0 + heat * 0.3)
            } else {
                (base, 1.0)
            };
            match style {
                SortStyle::Bars => {
                    frame.shapes.push(Shape::rect(x, y, x1, bot, lin(c, 1.0, gain)));
                    if bw >= 2.0 {
                        let cap = pal::mix(c, [1.0; 3], 0.35);
                        frame.shapes.push(Shape::rect(x, y, x1, y + 2.0, lin(cap, 1.0, if fx { gain * 1.15 } else { 1.0 })));
                    }
                }
                SortStyle::Dots => {
                    let r = (bw * 0.5).clamp(1.2, 3.0);
                    frame.shapes.push(Shape::disc([x0 + bw * 0.5, y], r, lin(c, 1.0, if fx { gain * 1.3 } else { 1.0 })));
                }
            }
        }
        // The front of the green sweep, a thin bright line.
        if fx && self.done && self.sweep < 1.15 {
            frame.shapes.push(Shape::rect(sweep_x - 1.0, top, sweep_x + 1.0, bot, lin(pal::MINT, 0.9, 2.0)));
        }
        let wf_top = h - wf_h;
        frame.waterfall = Some(WaterfallDraw {
            rect: [0.0, wf_top, w, h],
            cols: cols as u32,
            rows: self.rows as u32,
            head: self.head as u32,
            rows_dirty: std::mem::take(&mut self.dirty),
            reset: std::mem::take(&mut self.reset),
        });
    }
}

/// Line, point and bar views of a `Tap::Lines`. Axis ranges glide, so a fast stream scrolls
/// smoothly instead of jittering every tick.
pub struct StreamModel {
    /// Keep zero as the lowest value shown (sizes, counts, memory).
    pub floor_zero: bool,
    x0: Smooth,
    x1: Smooth,
    y0: Smooth,
    y1: Smooth,
}

impl Default for StreamModel {
    fn default() -> Self {
        StreamModel { floor_zero: false, x0: Smooth::new(10.0), x1: Smooth::new(10.0), y0: Smooth::new(4.0), y1: Smooth::new(4.0) }
    }
}

/// Space kept around the plot inside a view, for axis labels drawn by the app.
pub const PLOT_PAD: [f32; 4] = [8.0, 8.0, 8.0, 18.0];

impl StreamModel {
    /// The ranges currently shown: x0, x1, y0, y1.
    pub fn ranges(&self) -> [f32; 4] {
        [self.x0.value, self.x1.value, self.y0.value, self.y1.value]
    }

    pub fn scene(&mut self, frame: &mut ViewFrame, lines: &[(String, Vec<[f64; 2]>)], style: u8, dt: f32) {
        let (mut xa, mut xb, mut ya, mut yb) = (f64::INFINITY, f64::NEG_INFINITY, f64::INFINITY, f64::NEG_INFINITY);
        for (_, pts) in lines {
            for p in pts {
                if p[0].is_finite() && p[1].is_finite() {
                    xa = xa.min(p[0]);
                    xb = xb.max(p[0]);
                    ya = ya.min(p[1]);
                    yb = yb.max(p[1]);
                }
            }
        }
        if !xa.is_finite() {
            return;
        }
        if style == 3 {
            ya = ya.min(0.0);
            yb = yb.max(0.0);
        }
        if self.floor_zero {
            ya = 0.0;
        }
        let pad = ((yb - ya) * 0.08).max(1e-9);
        let lo = if self.floor_zero { 0.0 } else { ya - pad };
        let (x0, x1) = (self.x0.update(xa as f32, dt), self.x1.update(xb.max(xa + 1e-9) as f32, dt));
        let (y0, y1) = (self.y0.update(lo as f32, dt), self.y1.update((yb + pad) as f32, dt));
        let [w, h] = [frame.size[0] as f32, frame.size[1] as f32];
        let [pl, pt, pr, pb] = PLOT_PAD;
        let (pw, ph) = ((w - pl - pr).max(1.0), (h - pt - pb).max(1.0));
        let sx = |x: f64| pl + ((x as f32 - x0) / (x1 - x0).max(1e-12)) * pw;
        let sy = |y: f64| pt + ph - ((y as f32 - y0) / (y1 - y0).max(1e-12)) * ph;
        let rule = lin(pal::LINE, 0.55, 1.0);
        for k in 0..=4 {
            let y = (pt + ph * k as f32 / 4.0).round();
            frame.shapes.push(Shape::rect(pl, y, pl + pw, y + 1.0, rule));
        }
        let fx = frame.effects;
        let cols = pw as usize;
        // Many overlapping lines would add up to white: thin them out as the count grows.
        let alpha = (1.6 / (lines.len() as f32).sqrt()).clamp(0.3, 1.0);
        for (si, (_, pts)) in lines.iter().enumerate() {
            let c = pal::SERIES[si % pal::SERIES.len()];
            let thin = lod_minmax(pts, x0 as f64, x1 as f64, cols);
            match style {
                2 => {
                    let stride = (thin.len() / 6000).max(1);
                    for p in thin.iter().step_by(stride) {
                        frame.shapes.push(Shape::disc([sx(p[0]), sy(p[1])], 1.4, lin(c, 0.85, if fx { 1.3 } else { 1.0 })));
                    }
                }
                3 => {
                    let n = thin.len().max(1) as f32;
                    let bw = (pw / n).max(1.0);
                    let zero = sy(0.0);
                    for p in &thin {
                        let x = sx(p[0]);
                        let y = sy(p[1]);
                        frame.shapes.push(Shape::rect(x - bw * 0.45, y.min(zero), x + bw * 0.45, y.max(zero), lin(c, 1.0, 1.0)));
                    }
                }
                _ => {
                    for s in thin.windows(2) {
                        frame.shapes.push(Shape::segment([sx(s[0][0]), sy(s[0][1])], [sx(s[1][0]), sy(s[1][1])], if alpha < 0.6 { 1.1 } else { 1.5 }, lin(c, alpha, 1.0)));
                    }
                    if let Some(p) = thin.last() {
                        frame.shapes.push(Shape::disc([sx(p[0]), sy(p[1])], 2.6, lin(pal::mix(c, [1.0; 3], 0.3), 1.0, if fx { 2.2 } else { 1.0 })));
                    }
                }
            }
        }
    }
}

/// A density view: one field in violet, optionally a second in green on top.
pub struct HeatModel {
    last_a: Option<GridRef>,
    last_b: Option<GridRef>,
    lo_a: Smooth,
    hi_a: Smooth,
    lo_b: Smooth,
    hi_b: Smooth,
}

impl Default for HeatModel {
    fn default() -> Self {
        HeatModel {
            last_a: None,
            last_b: None,
            lo_a: Smooth::new(3.0),
            hi_a: Smooth::new(3.0),
            lo_b: Smooth::new(3.0),
            hi_b: Smooth::new(3.0),
        }
    }
}

impl HeatModel {
    pub fn size(&self) -> Option<[u32; 2]> {
        self.last_a.as_ref().map(|g| g.size())
    }

    pub fn scene(&mut self, frame: &mut ViewFrame, a: Arc<Tap>, b: Option<Arc<Tap>>, log: bool, dt: f32) {
        let Some(a) = GridRef::new(a) else { return };
        let b = b.and_then(GridRef::new);
        let fresh_a = !self.last_a.as_ref().is_some_and(|l| l.same(&a));
        let fresh_b = match (&b, &self.last_b) {
            (Some(n), Some(o)) => !n.same(o),
            (Some(_), None) => true,
            _ => false,
        };
        let [la, ha] = a.range();
        let range_a = [self.lo_a.update(la, dt), self.hi_a.update(ha, dt)];
        let range_b = match &b {
            Some(g) => {
                let [l, h] = g.range();
                [self.lo_b.update(l, dt), self.hi_b.update(h, dt)]
            }
            None => [0.0, 1.0],
        };
        let [gw, gh] = a.size();
        let [w, h] = [frame.size[0] as f32, frame.size[1] as f32];
        // Fit the grid's aspect inside the view, centred.
        let aspect = gw as f32 / gh.max(1) as f32;
        let (dw, dh) = if w / h > aspect { (h * aspect, h) } else { (w, w / aspect) };
        let (x0, y0) = ((w - dw) * 0.5, (h - dh) * 0.5);
        frame.heat = Some(HeatDraw {
            rect: [x0, y0, x0 + dw, y0 + dh],
            log,
            range_a,
            range_b,
            has_b: b.is_some(),
            upload_a: fresh_a.then(|| a.clone()),
            upload_b: if fresh_b { b.clone() } else { None },
            ease: if frame.effects { 1.0 - (-14.0 * dt).exp() } else { 1.0 },
        });
        let rule = lin(pal::DIM, 0.28, 1.0);
        for k in 1..4 {
            let x = (x0 + dw * k as f32 / 4.0).round();
            let y = (y0 + dh * k as f32 / 4.0).round();
            frame.shapes.push(Shape::rect(x, y0, x + 1.0, y0 + dh, rule));
            frame.shapes.push(Shape::rect(x0, y, x0 + dw, y + 1.0, rule));
        }
        self.last_a = Some(a);
        self.last_b = b;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

    #[test]
    fn smooth_glides_and_settles() {
        let mut s = Smooth::new(10.0);
        assert_eq!(s.update(5.0, 0.016), 5.0);
        let v = s.update(10.0, 0.016);
        assert!(v > 5.0 && v < 10.0);
        for _ in 0..200 {
            s.update(10.0, 0.016);
        }
        assert!((s.value - 10.0).abs() < 1e-3);
    }

    #[test]
    fn lod_keeps_peaks_and_bounds_size() {
        let mut pts: Vec<[f64; 2]> = (0..100_000).map(|i| [i as f64, (i as f64 * 0.01).sin()]).collect();
        pts[31_337][1] = 50.0;
        pts[77_777][1] = -50.0;
        let out = lod_minmax(&pts, 0.0, 100_000.0, 500);
        assert!(out.len() <= 1000, "{}", out.len());
        assert!(out.iter().any(|p| p[1] == 50.0) && out.iter().any(|p| p[1] == -50.0));
        assert!(out.windows(2).all(|w| w[0][0] <= w[1][0]));
        let small = lod_minmax(&pts[..10], 0.0, 10.0, 500);
        assert_eq!(small.len(), 10);
    }

    struct Fake {
        v: Vec<AtomicU64>,
        done: bool,
    }
    impl LiveArray for Fake {
        fn len(&self) -> usize {
            self.v.len()
        }
        fn value(&self, i: usize) -> f32 {
            self.v[i].load(Relaxed) as f32 / self.v.len() as f32
        }
        fn done(&self) -> bool {
            self.done
        }
        fn touched(&self) -> Option<[usize; 2]> {
            Some([0, self.v.len() - 1])
        }
    }

    #[test]
    fn sorter_samples_one_value_per_column_and_tracks_heat() {
        let f = Fake { v: (0..10_000).map(AtomicU64::new).collect(), done: false };
        let mut m = SorterModel::default();
        m.update(&f, 400, 0.016);
        assert_eq!(m.cols(), 400);
        assert!(m.positions.iter().all(|&p| p < 10_000));
        assert!(m.values.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(m.active, [Some(0), Some(399)]);
        // Change one sampled value: only its column heats up.
        f.v[m.positions[7]].store(0, Relaxed);
        m.update(&f, 400, 0.016);
        assert_eq!(m.heat[7], 1.0);
        assert_eq!(m.heat[8], 0.0);
        let mut frame = ViewFrame::new(1, [400, 300], pal::PANEL, true);
        m.scene(&mut frame, SortStyle::Bars);
        assert!(frame.shapes.len() >= 400);
        let wf = frame.waterfall.unwrap();
        assert!(wf.reset && !wf.rows_dirty.is_empty() && wf.cols == 400);
    }

    #[test]
    fn huge_array_costs_the_same() {
        struct Huge;
        impl LiveArray for Huge {
            fn len(&self) -> usize {
                2_000_000_000
            }
            fn value(&self, i: usize) -> f32 {
                i as f32 / 2e9
            }
        }
        let mut m = SorterModel::default();
        let t = std::time::Instant::now();
        for _ in 0..100 {
            m.update(&Huge, 2560, 0.006);
        }
        assert_eq!(m.cols(), 2560);
        assert!(*m.positions.last().unwrap() < 2_000_000_000);
        assert!(t.elapsed().as_millis() < 500, "{:?}", t.elapsed());
    }

    #[test]
    fn stream_scene_has_lines_inside_the_view() {
        let lines = vec![("a".to_string(), (0..5000).map(|i| [i as f64 * 0.01, (i as f64 * 0.05).sin()]).collect::<Vec<_>>())];
        let mut m = StreamModel::default();
        let mut frame = ViewFrame::new(2, [600, 200], pal::PANEL, true);
        m.scene(&mut frame, &lines, 1, 0.016);
        let segs: Vec<_> = frame.shapes.iter().filter(|s| s.kind == crate::frame::SEGMENT).collect();
        assert!(!segs.is_empty() && segs.len() <= 2 * 600);
        assert!(segs.iter().all(|s| s.a[0] >= 0.0 && s.a[0] <= 600.0 && s.a[1] >= 0.0 && s.a[1] <= 200.0));
    }

    #[test]
    fn heat_uploads_only_when_the_tap_changes() {
        let tap = Arc::new(Tap::Grid { w: 4, h: 2, values: vec![1.0; 8], min: 0.0, max: 1.0 });
        let mut m = HeatModel::default();
        let mut f = ViewFrame::new(3, [200, 100], pal::PANEL, true);
        m.scene(&mut f, tap.clone(), None, true, 0.016);
        assert!(f.heat.as_ref().unwrap().upload_a.is_some());
        let mut f = ViewFrame::new(3, [200, 100], pal::PANEL, true);
        m.scene(&mut f, tap, None, true, 0.016);
        let h = f.heat.unwrap();
        assert!(h.upload_a.is_none());
        // 4:2 grid in a 200x100 view fills it exactly.
        assert_eq!(h.rect, [0.0, 0.0, 200.0, 100.0]);
    }
}
