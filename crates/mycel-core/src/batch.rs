use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};

use arrow_array::RecordBatch;

use crate::{Budget, Kind, Ticket};

static SEQ: AtomicU64 = AtomicU64::new(1);

/// One chunk of data flowing through the graph. Immutable once made; shared as a [`Packet`].
#[derive(Debug)]
pub struct Batch {
    pub kind: Kind,
    pub data: RecordBatch,
    /// Width and height for grids.
    pub shape: Option<[usize; 2]>,
    /// Global creation order. Lower is older; eviction drops the lowest first.
    pub seq: u64,
    ticket: Ticket,
}

pub type Packet = Arc<Batch>;

impl Batch {
    /// Wrap data under a ticket, resizing the ticket to the data's real size.
    pub fn with_ticket(mut ticket: Ticket, kind: Kind, data: RecordBatch) -> Batch {
        ticket.resize(data.get_array_memory_size() as u64);
        Batch { kind, data, shape: None, seq: SEQ.fetch_add(1, Relaxed), ticket }
    }

    /// Wrap data and count it whatever the cap says.
    pub fn forced(budget: &Arc<Budget>, kind: Kind, data: RecordBatch) -> Batch {
        let t = budget.force(data.get_array_memory_size() as u64);
        Batch { kind, data, shape: None, seq: SEQ.fetch_add(1, Relaxed), ticket: t }
    }

    pub fn shaped(mut self, w: usize, h: usize) -> Batch {
        self.shape = Some([w, h]);
        self
    }

    pub fn rows(&self) -> usize {
        self.data.num_rows()
    }

    pub fn bytes(&self) -> u64 {
        self.ticket.bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use arrow_array::{ArrayRef, Float64Array};

    #[test]
    fn batch_counts_bytes() {
        let budget = Budget::new(1 << 30, 0);
        let col: ArrayRef = Arc::new(Float64Array::from(vec![1.0; 10_000]));
        let rb = RecordBatch::try_from_iter([("v", col)]).unwrap();
        let t = budget.try_reserve(1).unwrap();
        let b = Batch::with_ticket(t, Kind::Table, rb);
        assert!(b.bytes() >= 80_000);
        assert_eq!(budget.ram_used(), b.bytes());
        drop(b);
        assert_eq!(budget.ram_used(), 0);
    }
}
