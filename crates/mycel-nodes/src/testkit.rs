use std::sync::Arc;

use arrow_array::ArrayRef;
use mycel_core::{Batch, Budget, Ctx, Kind, Node, NodeError, Outputs, Packet, Taps};

use crate::util::table;

/// Runs single nodes outside an engine.
pub struct Kit {
    pub budget: Arc<Budget>,
    pub taps: Taps,
    pub t: std::cell::Cell<f64>,
}

impl Kit {
    pub fn new(cap: u64) -> Kit {
        Kit { budget: Budget::new(cap, cap), taps: Taps::default(), t: std::cell::Cell::new(0.0) }
    }

    pub fn packet(&self, cols: Vec<(&str, ArrayRef)>) -> Packet {
        self.packet_of(Kind::Table, cols)
    }

    pub fn packet_of(&self, kind: Kind, cols: Vec<(&str, ArrayRef)>) -> Packet {
        Arc::new(Batch::forced(&self.budget, kind, table(cols)))
    }

    pub fn run(&self, n: &mut dyn Node, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        self.run_dt(n, inp, 0.1).map(|(o, _)| o)
    }

    /// Returns the outputs and the node's status line.
    pub fn run_dt(&self, n: &mut dyn Node, inp: &[Vec<Packet>], dt: f64) -> Result<(Outputs, Option<String>), NodeError> {
        self.t.set(self.t.get() + dt);
        let mut ctx = Ctx {
            budget: &self.budget,
            dt,
            t: self.t.get(),
            tick: 0,
            gpu: None,
            taps: &self.taps,
            node_id: 1,
            dropped_rows: 0,
            status: None,
        };
        let o = n.process(&mut ctx, inp)?;
        Ok((o, ctx.status))
    }
}
