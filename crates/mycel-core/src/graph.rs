use serde::{Deserialize, Serialize};

use crate::ParamValue;

/// A saved graph. Written to disk as RON.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct GraphDesc {
    pub nodes: Vec<NodeDesc>,
    pub edges: Vec<EdgeDesc>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct NodeDesc {
    pub id: u32,
    pub type_name: String,
    pub pos: [f32; 2],
    #[serde(default)]
    pub params: Vec<(String, ParamValue)>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EdgeDesc {
    pub from: u32,
    pub from_port: usize,
    pub to: u32,
    pub to_port: usize,
}

impl EdgeDesc {
    pub fn new(from: u32, from_port: usize, to: u32, to_port: usize) -> EdgeDesc {
        EdgeDesc { from, from_port, to, to_port }
    }
}
