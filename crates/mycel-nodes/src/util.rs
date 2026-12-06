use std::sync::Arc;

use arrow_array::cast::AsArray;
use arrow_array::types::{Float32Type, Float64Type};
use arrow_array::{ArrayRef, Float32Array, Float64Array, RecordBatch};
use arrow_cast::cast;
use arrow_schema::DataType;
use mycel_core::{Kind, KindSet, NodeError, PortSpec};

pub const ROWS_IN: &[PortSpec] = &[PortSpec::new("in", KindSet::ROWS)];
pub const ROWS_OUT: &[PortSpec] = &[PortSpec::new("out", KindSet::ROWS)];
pub const ANY_IN: &[PortSpec] = &[PortSpec::new("in", KindSet::ANY)];
pub const ANY_OUT: &[PortSpec] = &[PortSpec::new("out", KindSet::ANY)];
pub const TABLE_OUT: &[PortSpec] = &[PortSpec::new("out", KindSet::of(&[Kind::Table]))];
pub const STREAM_OUT: &[PortSpec] = &[PortSpec::new("out", KindSet::of(&[Kind::Stream]))];
pub const GRID_IN: &[PortSpec] = &[PortSpec::new("in", KindSet::of(&[Kind::Grid]))];
pub const GRID_OUT: &[PortSpec] = &[PortSpec::new("out", KindSet::of(&[Kind::Grid]))];

/// Fill in the four boilerplate `Node` methods for a struct with a `p: Params` field.
#[macro_export]
macro_rules! basics {
    ($ins:expr, $outs:expr) => {
        fn inputs(&self) -> &[mycel_core::PortSpec] {
            $ins
        }
        fn outputs(&self) -> &[mycel_core::PortSpec] {
            $outs
        }
        fn params(&self) -> &mycel_core::Params {
            &self.p
        }
        fn params_mut(&mut self) -> &mut mycel_core::Params {
            &mut self.p
        }
    };
}

pub fn names(rb: &RecordBatch) -> String {
    rb.schema().fields().iter().map(|f| f.name().as_str()).collect::<Vec<_>>().join(", ")
}

pub fn col<'a>(rb: &'a RecordBatch, name: &str) -> Result<&'a ArrayRef, NodeError> {
    rb.column_by_name(name)
        .ok_or_else(|| NodeError(format!("no column '{name}' (this data has: {})", names(rb))))
}

/// A column as f64, casting if it's another number type.
pub fn f64s(rb: &RecordBatch, name: &str) -> Result<Float64Array, NodeError> {
    let a = col(rb, name)?;
    if a.data_type() == &DataType::Float64 {
        return Ok(a.as_primitive::<Float64Type>().clone());
    }
    let c = cast(a, &DataType::Float64).map_err(|_| NodeError(format!("column '{name}' isn't numbers")))?;
    Ok(c.as_primitive::<Float64Type>().clone())
}

/// A column as f32, casting if needed.
pub fn f32s(rb: &RecordBatch, name: &str) -> Result<Float32Array, NodeError> {
    let a = col(rb, name)?;
    if a.data_type() == &DataType::Float32 {
        return Ok(a.as_primitive::<Float32Type>().clone());
    }
    let c = cast(a, &DataType::Float32).map_err(|_| NodeError(format!("column '{name}' isn't numbers")))?;
    Ok(c.as_primitive::<Float32Type>().clone())
}

pub fn is_numeric(t: &DataType) -> bool {
    t.is_numeric()
}

pub fn numeric_names(rb: &RecordBatch) -> Vec<String> {
    rb.schema().fields().iter().filter(|f| is_numeric(f.data_type())).map(|f| f.name().clone()).collect()
}

pub fn table(cols: Vec<(&str, ArrayRef)>) -> RecordBatch {
    RecordBatch::try_from_iter(cols).expect("columns of equal length")
}

pub fn arr_f64(v: Vec<f64>) -> ArrayRef {
    Arc::new(Float64Array::from(v))
}

pub fn arr_f32(v: Vec<f32>) -> ArrayRef {
    Arc::new(Float32Array::from(v))
}

/// A chunk size that gives every worker a few pieces of a job of `n` items.
pub fn chunk_len(n: usize) -> usize {
    let parts = rayon::current_num_threads() * 4;
    n.div_ceil(parts).max(16 * 1024)
}

/// "1.4 GB"
pub fn human_bytes(b: u64) -> String {
    let b = b as f64;
    if b >= 1e9 {
        format!("{:.1} GB", b / 1e9)
    } else if b >= 1e6 {
        format!("{:.1} MB", b / 1e6)
    } else {
        format!("{:.0} KB", b / 1e3)
    }
}

/// "12.3M"
pub fn human_count(n: f64) -> String {
    if n >= 1e9 {
        format!("{:.2}B", n / 1e9)
    } else if n >= 1e6 {
        format!("{:.1}M", n / 1e6)
    } else if n >= 1e3 {
        format!("{:.1}k", n / 1e3)
    } else {
        format!("{n:.0}")
    }
}

/// Carries the fractional part of rate × dt between ticks so slow rates still produce rows.
#[derive(Default)]
pub struct Accum(f64);

impl Accum {
    pub fn take(&mut self, amount: f64) -> usize {
        self.0 += amount.max(0.0);
        let n = self.0.floor();
        self.0 -= n;
        n as usize
    }
}
