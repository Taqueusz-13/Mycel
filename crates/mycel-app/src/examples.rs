//! Ready-made graphs to start from.

use mycel_core::{EdgeDesc, GraphDesc, NodeDesc, ParamValue};

struct B(GraphDesc);

impl B {
    fn node(&mut self, id: u32, t: &str, x: f32, y: f32, params: &[(&str, ParamValue)]) -> &mut Self {
        self.0.nodes.push(NodeDesc {
            id,
            type_name: t.into(),
            pos: [x, y],
            params: params.iter().map(|(k, v)| (k.to_string(), v.clone())).collect(),
        });
        self
    }
    fn edge(&mut self, from: u32, fp: usize, to: u32, tp: usize) -> &mut Self {
        self.0.edges.push(EdgeDesc::new(from, fp, to, tp));
        self
    }
}

fn t(s: &str) -> ParamValue {
    ParamValue::T(s.into())
}

pub const NAMES: &[&str] = &["Streams", "Point density", "Sorting", "Grid", "Everything at once"];

pub fn example(i: usize) -> GraphDesc {
    let mut b = B(GraphDesc::default());
    match i {
        0 => {
            b.node(1, "walk", 40.0, 60.0, &[("rate", ParamValue::F(2e6)), ("series", ParamValue::I(16))])
                .node(2, "chart", 320.0, 20.0, &[])
                .node(3, "window", 320.0, 150.0, &[])
                .node(4, "chart", 560.0, 150.0, &[("x", t("group")), ("y", t("mean")), ("style", ParamValue::C(3))])
                .node(5, "histogram", 320.0, 300.0, &[])
                .node(6, "chart", 560.0, 300.0, &[("x", t("center")), ("y", t("count")), ("style", ParamValue::C(3))])
                .node(7, "store", 320.0, 450.0, &[("seconds", ParamValue::F(60.0))])
                .edge(1, 0, 2, 0)
                .edge(1, 0, 3, 0)
                .edge(3, 0, 4, 0)
                .edge(1, 0, 5, 0)
                .edge(5, 0, 6, 0)
                .edge(1, 0, 7, 0);
        }
        1 => {
            b.node(1, "blobs", 40.0, 60.0, &[("rate", ParamValue::F(2e7))])
                .node(2, "density", 300.0, 40.0, &[])
                .node(3, "chart", 560.0, 40.0, &[])
                .node(4, "sample", 300.0, 260.0, &[("fraction", ParamValue::F(0.001))])
                .node(5, "chart", 560.0, 260.0, &[("x", t("x")), ("y", t("y")), ("style", ParamValue::C(2))])
                // A second, looser set: pair it with chart 3 from the view's "+ chart 8" switch.
                .node(6, "blobs", 40.0, 460.0, &[("rate", ParamValue::F(1e7)), ("clusters", ParamValue::I(3)), ("spread", ParamValue::F(0.14)), ("speed", ParamValue::F(0.7))])
                .node(7, "density", 300.0, 440.0, &[])
                .node(8, "chart", 560.0, 440.0, &[])
                .edge(1, 0, 2, 0)
                .edge(2, 0, 3, 0)
                .edge(1, 0, 4, 0)
                .edge(4, 0, 5, 0)
                .edge(6, 0, 7, 0)
                .edge(7, 0, 8, 0);
        }
        2 => {
            // The sorter draws its own view; the chart follows how sorted it is.
            b.node(1, "sorter", 40.0, 60.0, &[("size", ParamValue::I(2_000_000)), ("speed", ParamValue::F(8e6))])
                .node(3, "chart", 320.0, 200.0, &[("y", t("sorted")), ("window", ParamValue::F(30.0))])
                .edge(1, 1, 3, 0);
        }
        3 => {
            b.node(1, "field", 40.0, 60.0, &[])
                .node(2, "chart", 320.0, 20.0, &[])
                .node(3, "grid_reduce", 320.0, 150.0, &[])
                .node(4, "chart", 560.0, 150.0, &[("x", t("index"))])
                .node(5, "grid_pool", 320.0, 290.0, &[("factor", ParamValue::I(16)), ("agg", ParamValue::C(2))])
                .node(6, "chart", 560.0, 290.0, &[])
                .edge(1, 0, 2, 0)
                .edge(1, 0, 3, 0)
                .edge(3, 0, 4, 0)
                .edge(1, 0, 5, 0)
                .edge(5, 0, 6, 0);
        }
        _ => {
            b.node(1, "walk", 40.0, 40.0, &[("rate", ParamValue::F(5e7)), ("series", ParamValue::I(1024))])
                .node(2, "groupby", 300.0, 20.0, &[])
                .node(3, "chart", 540.0, 20.0, &[("x", t("key")), ("y", t("mean")), ("style", ParamValue::C(3))])
                .node(4, "blobs", 40.0, 220.0, &[("rate", ParamValue::F(5e7))])
                .node(5, "density", 300.0, 200.0, &[("width", ParamValue::I(1024)), ("height", ParamValue::I(1024))])
                .node(6, "chart", 540.0, 200.0, &[])
                .node(7, "sorter", 40.0, 420.0, &[("size", ParamValue::I(10_000_000)), ("speed", ParamValue::F(2e8))])
                .node(9, "field", 40.0, 600.0, &[("width", ParamValue::I(1024)), ("height", ParamValue::I(1024))])
                .node(10, "chart", 300.0, 600.0, &[])
                .edge(1, 0, 2, 0)
                .edge(2, 0, 3, 0)
                .edge(4, 0, 5, 0)
                .edge(5, 0, 6, 0)
                .edge(9, 0, 10, 0);
        }
    }
    b.0
}

#[cfg(test)]
mod tests {
    use super::*;
    use mycel_core::{Engine, EngineConfig, Power};
    use std::sync::Arc;

    #[test]
    fn every_example_loads_cleanly_and_runs() {
        let reg = Arc::new(mycel_nodes::registry());
        for i in 0..NAMES.len() {
            let mut e = Engine::new(reg.clone(), EngineConfig { power: Power::Polite, ..Default::default() });
            e.load(&example(i));
            let g = e.graph_desc();
            assert_eq!(g.edges.len(), example(i).edges.len(), "{} lost edges", NAMES[i]);
            for _ in 0..3 {
                e.step(0.01);
            }
            let s = e.stats();
            assert!(s.message.is_empty(), "{}: {}", NAMES[i], s.message);
            for n in &s.nodes {
                assert!(n.error.is_none(), "{} node {}: {:?}", NAMES[i], n.id, n.error);
            }
        }
    }
}
