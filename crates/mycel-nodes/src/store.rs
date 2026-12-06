use std::collections::VecDeque;

use mycel_core::{Ctx, Node, NodeError, Outputs, Packet, ParamSpec, Params, outputs};

use crate::basics;
use crate::util::*;

/// Keeps history under the memory cap and passes data straight through. Snapshots save
/// what every store holds. The engine evicts the oldest data here first when the cap is hit.
pub struct Store {
    p: Params,
    held: VecDeque<(f64, Packet)>,
    bytes: u64,
    rows: u64,
}

impl Store {
    pub fn new() -> Store {
        Store {
            p: Params::new(vec![
                ParamSpec::float("seconds", "keep seconds (0: until cap)", 0.0, 86_400.0, 0.0),
                ParamSpec::float("max_gb", "keep GB (0: until cap)", 0.0, 1024.0, 0.0),
                ParamSpec::button("clear", "clear"),
            ]),
            held: VecDeque::new(),
            bytes: 0,
            rows: 0,
        }
    }

    fn pop(&mut self) -> Option<(u64, u64)> {
        let (_, p) = self.held.pop_front()?;
        self.bytes -= p.bytes();
        self.rows -= p.rows() as u64;
        Some((p.rows() as u64, p.bytes()))
    }
}

impl Node for Store {
    basics!(ANY_IN, ANY_OUT);

    fn process(&mut self, ctx: &mut Ctx, inp: &[Vec<Packet>]) -> Result<Outputs, NodeError> {
        if self.p.take_button("clear") {
            self.held.clear();
            self.bytes = 0;
            self.rows = 0;
        }
        for p in &inp[0] {
            self.bytes += p.bytes();
            self.rows += p.rows() as u64;
            self.held.push_back((ctx.t, p.clone()));
        }
        let secs = self.p.f("seconds");
        while secs > 0.0 && self.held.front().is_some_and(|(t, _)| ctx.t - t > secs) {
            self.pop();
        }
        let max = (self.p.f("max_gb") * 1e9) as u64;
        while max > 0 && self.bytes > max {
            self.pop();
        }
        ctx.status = Some(format!("holding {} rows, {}", human_count(self.rows as f64), human_bytes(self.bytes)));
        let mut out = outputs(1);
        out[0] = inp[0].clone();
        Ok(out)
    }

    fn held_bytes(&self) -> u64 {
        self.bytes
    }
    fn oldest_seq(&self) -> Option<u64> {
        self.held.front().map(|(_, p)| p.seq)
    }
    fn evict_oldest(&mut self) -> Option<(u64, u64)> {
        self.pop()
    }
    fn snapshot(&self) -> Vec<Packet> {
        self.held.iter().map(|(_, p)| p.clone()).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testkit::*;

    #[test]
    fn store_evicts_oldest() {
        let mut s = Store::new();
        let k = Kit::new(1 << 30);
        let a = k.packet(vec![("value", arr_f64(vec![1.0; 100]))]);
        let b = k.packet(vec![("value", arr_f64(vec![2.0; 100]))]);
        k.run(&mut s, &[vec![a.clone(), b.clone()]]).unwrap();
        assert_eq!(s.oldest_seq(), Some(a.seq));
        assert_eq!(s.evict_oldest(), Some((100, a.bytes())));
        assert_eq!(s.oldest_seq(), Some(b.seq));
        assert_eq!(s.snapshot().len(), 1);
    }
}
