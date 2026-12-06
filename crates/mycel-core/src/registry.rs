use crate::{Node, ParamSpec, PortSpec};

pub type Factory = fn() -> Box<dyn Node>;

/// What the UI and the engine need to know about a node type without making one.
#[derive(Clone)]
pub struct NodeInfo {
    pub type_name: &'static str,
    pub category: &'static str,
    pub help: &'static str,
    pub inputs: Vec<PortSpec>,
    pub outputs: Vec<PortSpec>,
    pub params: Vec<ParamSpec>,
    pub factory: Factory,
}

/// Every node type the build knows about.
#[derive(Default, Clone)]
pub struct Registry {
    infos: Vec<NodeInfo>,
}

impl Registry {
    pub fn new() -> Registry {
        Registry::default()
    }

    pub fn register(&mut self, type_name: &'static str, category: &'static str, help: &'static str, factory: Factory) {
        let mut n = factory();
        let info = NodeInfo {
            type_name,
            category,
            help,
            inputs: n.inputs().to_vec(),
            outputs: n.outputs().to_vec(),
            params: n.params().specs().to_vec(),
            factory,
        };
        n.shutdown();
        self.infos.retain(|i| i.type_name != type_name);
        self.infos.push(info);
    }

    pub fn create(&self, type_name: &str) -> Option<Box<dyn Node>> {
        self.get(type_name).map(|i| (i.factory)())
    }

    pub fn get(&self, type_name: &str) -> Option<&NodeInfo> {
        self.infos.iter().find(|i| i.type_name == type_name)
    }

    pub fn types(&self) -> &[NodeInfo] {
        &self.infos
    }
}
