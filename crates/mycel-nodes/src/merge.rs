use mycel_core::{Ctx, KindSet, Node, NodeError, Outputs, Packet, Params, PortSpec, outputs};

use crate::basics;
use crate::util::*;

const INS: &[PortSpec] = &[
    PortSpec::new("a", KindSet::ANY),
    PortSpec::new("b", KindSet::ANY),
    PortSpec::new("c", KindSet::ANY),
    PortSpec::new("d", KindSet::ANY),
];

/// Passes everything from up to four inputs out of one output. Nothing is copied.
pub struct Merge {
    p: Params,
}

impl Merge {
    pub fn new() -> Merge {
        Merge { p: Params::new(vec![]) }
    }
}

impl Node for Merge {
    basics!(INS, ANY_OUT);

    fn process(&mut self, _: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        let mut out = outputs(1);
        out[0] = inp.iter().flatten().cloned().collect();
        Ok(out)
    }
}
