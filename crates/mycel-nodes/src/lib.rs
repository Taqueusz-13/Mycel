#![allow(clippy::new_without_default, clippy::manual_range_contains, clippy::type_complexity)]
//! The built-in nodes. Each module is one node type; [`register_all`] adds them to a registry.

pub mod util;

pub mod blobs;
pub mod chart;
pub mod density;
pub mod downsample;
pub mod field;
pub mod file_source;
pub mod filter;
pub mod grid_ops;
pub mod groupby;
pub mod histogram;
pub mod math;
pub mod merge;
pub mod sample;
pub mod sort_algos;
pub mod sorter;
pub mod stats;
pub mod store;
pub mod walk;
pub mod window;

#[cfg(test)]
mod testkit;
#[cfg(test)]
mod tests;

use mycel_core::Registry;

/// Add every built-in node type.
pub fn register_all(r: &mut Registry) {
    r.register("walk", "source", "Random walks: many series wandering over time", || Box::new(walk::Walk::new()));
    r.register("blobs", "source", "Points around moving clusters", || Box::new(blobs::Blobs::new()));
    r.register("field", "source", "An animated noise grid", || Box::new(field::Field::new()));
    r.register("sorter", "source", "A huge array being sorted, step by step", || Box::new(sorter::Sorter::new()));
    r.register("file", "source", "Stream an Arrow file, any size", || Box::new(file_source::FileSource::new()));
    r.register("filter", "transform", "Keep rows that pass a test", || Box::new(filter::Filter::new()));
    r.register("math", "transform", "Add a computed column", || Box::new(math::Math::new()));
    r.register("window", "transform", "Rolling window per group", || Box::new(window::Window::new()));
    r.register("groupby", "transform", "Group and aggregate", || Box::new(groupby::GroupBy::new()));
    r.register("histogram", "transform", "Count values into bins", || Box::new(histogram::Histogram::new()));
    r.register("density", "transform", "Bin x/y points into a grid", || Box::new(density::Density::new()));
    r.register("downsample", "transform", "Thin rows but keep the peaks", || Box::new(downsample::Downsample::new()));
    r.register("stats", "transform", "Count, mean, std, min, max", || Box::new(stats::Stats::new()));
    r.register("merge", "transform", "Join up to four inputs into one", || Box::new(merge::Merge::new()));
    r.register("sample", "transform", "Keep a fraction of rows", || Box::new(sample::Sample::new()));
    r.register("grid_reduce", "transform", "One value per grid row or column", || Box::new(grid_ops::GridReduce::new()));
    r.register("grid_pool", "transform", "Shrink a grid", || Box::new(grid_ops::GridPool::new()));
    r.register("store", "sink", "Keep history (snapshots save this)", || Box::new(store::Store::new()));
    r.register("chart", "sink", "Show data in a chart panel", || Box::new(chart::Chart::new()));
}

/// A registry with every built-in node.
pub fn registry() -> Registry {
    let mut r = Registry::new();
    register_all(&mut r);
    r
}
