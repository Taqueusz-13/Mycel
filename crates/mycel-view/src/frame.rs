//! What the app hands the renderer each frame for one view. Plain data, no GPU types.

use std::sync::Arc;

use mycel_core::Tap;

use crate::palette::Rgb;

/// One instanced primitive, in the view's pixels with the origin at the top left.
/// `color` is linear RGBA; channels above 1 bloom.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Shape {
    pub a: [f32; 2],
    pub b: [f32; 2],
    pub color: [f32; 4],
    pub width: f32,
    pub kind: u32,
    pub _pad: [f32; 2],
}

pub const RECT: u32 = 0;
pub const DISC: u32 = 1;
pub const SEGMENT: u32 = 2;

impl Shape {
    pub fn rect(x0: f32, y0: f32, x1: f32, y1: f32, color: [f32; 4]) -> Shape {
        Shape { a: [x0, y0], b: [x1, y1], color, width: 0.0, kind: RECT, _pad: [0.0; 2] }
    }
    pub fn disc(c: [f32; 2], r: f32, color: [f32; 4]) -> Shape {
        Shape { a: c, b: c, color, width: r, kind: DISC, _pad: [0.0; 2] }
    }
    pub fn segment(a: [f32; 2], b: [f32; 2], width: f32, color: [f32; 4]) -> Shape {
        Shape { a, b, color, width, kind: SEGMENT, _pad: [0.0; 2] }
    }
}

/// A grid tap, kept as the shared `Arc` the engine published, so nothing is copied until upload.
#[derive(Clone, Debug)]
pub struct GridRef(pub Arc<Tap>);

impl GridRef {
    pub fn new(tap: Arc<Tap>) -> Option<GridRef> {
        matches!(*tap, Tap::Grid { .. }).then_some(GridRef(tap))
    }
    pub fn size(&self) -> [u32; 2] {
        match &*self.0 {
            Tap::Grid { w, h, .. } => [*w as u32, *h as u32],
            _ => [1, 1],
        }
    }
    pub fn values(&self) -> &[f32] {
        match &*self.0 {
            Tap::Grid { values, .. } => values,
            _ => &[],
        }
    }
    pub fn range(&self) -> [f32; 2] {
        match &*self.0 {
            Tap::Grid { min, max, .. } => [*min, *max],
            _ => [0.0, 1.0],
        }
    }
    pub fn same(&self, other: &GridRef) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// A density field, or two drawn on top of each other (violet and green).
#[derive(Clone, Debug)]
pub struct HeatDraw {
    /// Where to draw, in view pixels: x0, y0, x1, y1.
    pub rect: [f32; 4],
    pub log: bool,
    /// Value ranges used to scale each field, already eased.
    pub range_a: [f32; 2],
    pub range_b: [f32; 2],
    pub has_b: bool,
    /// New data, only when a tap changed this frame.
    pub upload_a: Option<GridRef>,
    pub upload_b: Option<GridRef>,
    /// How far the shown field moves toward the newest data this frame (0..1).
    pub ease: f32,
}

/// The sorter's history strip: one row per step, the newest at the bottom.
#[derive(Clone, Debug, Default)]
pub struct WaterfallDraw {
    pub rect: [f32; 4],
    pub cols: u32,
    pub rows: u32,
    /// Index of the newest row in the ring.
    pub head: u32,
    /// Rows to write: (row index, values). Empty when nothing changed.
    pub rows_dirty: Vec<(u32, Vec<f32>)>,
    /// Throw away the texture and start clean (size changed or the array was replaced).
    pub reset: bool,
}

#[derive(Clone, Debug)]
pub struct ViewFrame {
    /// Stable per view, so GPU targets are kept between frames.
    pub id: u64,
    pub size: [u32; 2],
    pub bg: Rgb,
    /// Bloom, vignette and glow; off draws the flat version.
    pub effects: bool,
    pub bloom: f32,
    pub vignette: f32,
    pub heat: Option<HeatDraw>,
    pub waterfall: Option<WaterfallDraw>,
    pub shapes: Vec<Shape>,
}

impl ViewFrame {
    pub fn new(id: u64, size: [u32; 2], bg: Rgb, effects: bool) -> ViewFrame {
        ViewFrame { id, size, bg, effects, bloom: 0.22, vignette: 0.22, heat: None, waterfall: None, shapes: Vec::new() }
    }
}
