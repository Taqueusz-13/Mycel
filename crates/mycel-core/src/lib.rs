//! The heart of Mycel: the data model, the memory budget, the node API and the engine.
//!
//! Everything that flows through a graph is a [`Packet`]: a shared, immutable Arrow batch
//! with a [`Kind`] and a [`Ticket`] that counts its bytes against the [`Budget`] while it
//! is alive. Nodes are compiled in and registered with a [`Registry`]; the [`Engine`] owns
//! a graph of them and ticks it on a thread pool.

pub mod batch;
pub mod budget;
pub mod engine;
pub mod graph;
pub mod kind;
pub mod node;
pub mod params;
pub mod power;
pub mod registry;
pub mod rng;
pub mod stats;

pub use arrow_array;
pub use arrow_schema;
pub use batch::{Batch, Packet};
pub use budget::{Budget, Pool, Ticket};
pub use engine::{Command, Engine, EngineConfig, EngineHandle, SnapshotFn};
pub use graph::{EdgeDesc, GraphDesc, NodeDesc};
pub use kind::{Kind, KindSet};
pub use node::{Ctx, GpuDevice, LiveArray, Node, NodeError, Outputs, PortSpec, Tap, Taps, outputs};
pub use params::{ParamKind, ParamSpec, ParamValue, Params};
pub use power::Power;
pub use registry::{NodeInfo, Registry};
pub use rng::Rng;
pub use stats::{NodeStat, Stats};

pub const GIB: u64 = 1024 * 1024 * 1024;
pub const MIB: u64 = 1024 * 1024;
