use std::collections::HashMap;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use arrow_array::RecordBatch;
use parking_lot::RwLock;

use crate::{Batch, Budget, Kind, KindSet, Packet, Params, Ticket};

/// A named input or output with the kinds it accepts.
#[derive(Clone, Debug)]
pub struct PortSpec {
    pub name: &'static str,
    pub kinds: KindSet,
}

impl PortSpec {
    pub const fn new(name: &'static str, kinds: KindSet) -> PortSpec {
        PortSpec { name, kinds }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct NodeError(pub String);

impl<E: std::fmt::Display> From<E> for NodeError {
    fn from(e: E) -> Self {
        NodeError(e.to_string())
    }
}

/// One `Vec<Packet>` per output port.
pub type Outputs = Vec<Vec<Packet>>;

/// Empty outputs for `n` ports.
pub fn outputs(n: usize) -> Outputs {
    vec![Vec::new(); n]
}

/// Compute on the graphics card, provided by `mycel-gpu`. Kept as a trait so the core
/// doesn't depend on wgpu.
pub trait GpuDevice: Send + Sync {
    fn name(&self) -> String;
    /// Bin points into a `w`×`h` grid over `range` = [xmin, xmax, ymin, ymax].
    fn density(&self, xs: &[f32], ys: &[f32], range: [f32; 4], w: u32, h: u32) -> Option<Vec<u32>>;
}

/// What a chart node hands to the UI.
#[derive(Clone, Debug)]
pub enum Tap {
    Lines { lines: Vec<(String, Vec<[f64; 2]>)>, style: u8 },
    Grid { w: usize, h: usize, values: Vec<f32>, min: f32, max: f32 },
    Text(String),
}

/// Latest tap per chart node.
#[derive(Default)]
pub struct Taps {
    map: RwLock<HashMap<u32, Arc<Tap>>>,
    version: AtomicU64,
}

impl Taps {
    pub fn publish(&self, id: u32, tap: Tap) {
        self.map.write().insert(id, Arc::new(tap));
        self.version.fetch_add(1, Relaxed);
    }
    pub fn get(&self, id: u32) -> Option<Arc<Tap>> {
        self.map.read().get(&id).cloned()
    }
    pub fn remove(&self, id: u32) {
        self.map.write().remove(&id);
    }
    pub fn ids(&self) -> Vec<u32> {
        let mut v: Vec<u32> = self.map.read().keys().copied().collect();
        v.sort();
        v
    }
    pub fn version(&self) -> u64 {
        self.version.load(Relaxed)
    }
}

/// Everything a node can reach while it runs.
pub struct Ctx<'a> {
    pub budget: &'a Arc<Budget>,
    /// Seconds since the last tick. Rates are per second, so multiply by this.
    pub dt: f64,
    /// Seconds since the run started.
    pub t: f64,
    pub tick: u64,
    pub gpu: Option<&'a Arc<dyn GpuDevice>>,
    pub taps: &'a Taps,
    pub node_id: u32,
    /// Rows this node lost to the cap this tick.
    pub dropped_rows: u64,
    pub status: Option<String>,
}

impl<'a> Ctx<'a> {
    pub fn reserve(&self, bytes: u64) -> Option<Ticket> {
        self.budget.try_reserve(bytes)
    }

    /// Wrap freshly made data. If it doesn't fit under the cap it's dropped and counted.
    pub fn batch(&mut self, kind: Kind, data: RecordBatch) -> Option<Packet> {
        let bytes = data.get_array_memory_size() as u64;
        match self.budget.try_reserve(bytes) {
            Some(t) => Some(Arc::new(Batch::with_ticket(t, kind, data))),
            None => {
                let rows = data.num_rows() as u64;
                self.dropped_rows += rows;
                self.budget.note_dropped(rows, bytes);
                None
            }
        }
    }

    /// Wrap data made under a ticket reserved earlier with [`Ctx::reserve`].
    pub fn batch_with(&self, ticket: Ticket, kind: Kind, data: RecordBatch) -> Packet {
        Arc::new(Batch::with_ticket(ticket, kind, data))
    }

    pub fn publish(&self, tap: Tap) {
        self.taps.publish(self.node_id, tap);
    }

    /// Note that `rows` rows were refused by the cap before they were even made.
    pub fn note_capped(&mut self, rows: u64, bytes: u64) {
        self.dropped_rows += rows;
        self.budget.note_dropped(rows, bytes);
    }
}

/// A step in the graph. Nodes are compiled in and registered with the [`crate::Registry`].
pub trait Node: Send {
    fn inputs(&self) -> &[PortSpec];
    fn outputs(&self) -> &[PortSpec];
    fn params(&self) -> &Params;
    fn params_mut(&mut self) -> &mut Params;

    /// Turn this tick's inputs (one `Vec` per input port) into outputs (one per output port).
    fn process(&mut self, ctx: &mut Ctx, inputs: &[Vec<Packet>]) -> Result<Outputs, NodeError>;

    /// Bytes this node keeps between ticks.
    fn held_bytes(&self) -> u64 {
        0
    }
    /// Sequence number of the oldest thing this node could give up.
    fn oldest_seq(&self) -> Option<u64> {
        None
    }
    /// Give up the oldest thing held. Returns (rows, bytes) dropped.
    fn evict_oldest(&mut self) -> Option<(u64, u64)> {
        None
    }
    /// Data to write when a snapshot is taken.
    fn snapshot(&self) -> Vec<Packet> {
        Vec::new()
    }
    /// Called when the node is removed or the engine stops.
    fn shutdown(&mut self) {}
}
