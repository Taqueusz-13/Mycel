//! Mycel's views: CPU models that read live data at the screen's rate, and a wgpu renderer
//! that draws them with bloom into the app's window.

pub mod frame;
pub mod gpu;
pub mod model;
pub mod palette;

pub use frame::{GridRef, HeatDraw, Shape, ViewFrame, WaterfallDraw};
pub use gpu::ViewRenderer;
pub use model::{HeatModel, Smooth, SortStyle, SorterModel, StreamModel, lod_minmax};

#[cfg(test)]
mod render_tests;
