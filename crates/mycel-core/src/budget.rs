use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering::*};

/// Which memory a ticket counts against.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Pool {
    Ram,
    Vram,
}

/// The hard caps on memory and the live counters against them.
///
/// Bulk producers call [`Budget::try_reserve`] before allocating, so accounted memory never
/// crosses the cap through them. Everything alive holds a [`Ticket`] and releases its bytes
/// when dropped.
#[derive(Debug)]
pub struct Budget {
    ram_cap: AtomicU64,
    ram_used: AtomicU64,
    ram_peak: AtomicU64,
    vram_cap: AtomicU64,
    vram_used: AtomicU64,
    dropped_rows: AtomicU64,
    dropped_bytes: AtomicU64,
    refused: AtomicU64,
}

impl Budget {
    pub fn new(ram_cap: u64, vram_cap: u64) -> Arc<Budget> {
        Arc::new(Budget {
            ram_cap: AtomicU64::new(ram_cap),
            ram_used: AtomicU64::new(0),
            ram_peak: AtomicU64::new(0),
            vram_cap: AtomicU64::new(vram_cap),
            vram_used: AtomicU64::new(0),
            dropped_rows: AtomicU64::new(0),
            dropped_bytes: AtomicU64::new(0),
            refused: AtomicU64::new(0),
        })
    }

    fn counters(&self, pool: Pool) -> (&AtomicU64, &AtomicU64) {
        match pool {
            Pool::Ram => (&self.ram_used, &self.ram_cap),
            Pool::Vram => (&self.vram_used, &self.vram_cap),
        }
    }

    /// Reserve `bytes` of RAM, or `None` if that would cross the cap.
    pub fn try_reserve(self: &Arc<Self>, bytes: u64) -> Option<Ticket> {
        self.try_reserve_in(Pool::Ram, bytes)
    }

    pub fn try_reserve_in(self: &Arc<Self>, pool: Pool, bytes: u64) -> Option<Ticket> {
        let (used, cap) = self.counters(pool);
        let cap = cap.load(Relaxed);
        let mut cur = used.load(Relaxed);
        loop {
            let new = cur.checked_add(bytes)?;
            if new > cap {
                self.refused.fetch_add(1, Relaxed);
                return None;
            }
            match used.compare_exchange_weak(cur, new, AcqRel, Relaxed) {
                Ok(_) => {
                    if pool == Pool::Ram {
                        self.ram_peak.fetch_max(new, Relaxed);
                    }
                    return Some(Ticket { budget: self.clone(), pool, bytes });
                }
                Err(c) => cur = c,
            }
        }
    }

    /// Count `bytes` whatever the cap says. Used for small derived data; eviction
    /// between ticks brings usage back under the cap.
    pub fn force(self: &Arc<Self>, bytes: u64) -> Ticket {
        let new = self.ram_used.fetch_add(bytes, AcqRel) + bytes;
        self.ram_peak.fetch_max(new, Relaxed);
        Ticket { budget: self.clone(), pool: Pool::Ram, bytes }
    }

    pub fn empty_ticket(self: &Arc<Self>) -> Ticket {
        Ticket { budget: self.clone(), pool: Pool::Ram, bytes: 0 }
    }

    pub fn ram_used(&self) -> u64 {
        self.ram_used.load(Relaxed)
    }
    pub fn ram_cap(&self) -> u64 {
        self.ram_cap.load(Relaxed)
    }
    pub fn ram_peak(&self) -> u64 {
        self.ram_peak.load(Relaxed)
    }
    pub fn reset_peak(&self) {
        self.ram_peak.store(self.ram_used(), Relaxed);
    }
    pub fn vram_used(&self) -> u64 {
        self.vram_used.load(Relaxed)
    }
    pub fn vram_cap(&self) -> u64 {
        self.vram_cap.load(Relaxed)
    }
    pub fn set_caps(&self, ram: u64, vram: u64) {
        self.ram_cap.store(ram, Relaxed);
        self.vram_cap.store(vram, Relaxed);
    }
    pub fn note_dropped(&self, rows: u64, bytes: u64) {
        self.dropped_rows.fetch_add(rows, Relaxed);
        self.dropped_bytes.fetch_add(bytes, Relaxed);
    }
    pub fn dropped_rows(&self) -> u64 {
        self.dropped_rows.load(Relaxed)
    }
    pub fn dropped_bytes(&self) -> u64 {
        self.dropped_bytes.load(Relaxed)
    }
    pub fn refused(&self) -> u64 {
        self.refused.load(Relaxed)
    }
}

/// Bytes held against the budget. Released on drop.
#[derive(Debug)]
pub struct Ticket {
    budget: Arc<Budget>,
    pool: Pool,
    bytes: u64,
}

impl Ticket {
    pub fn bytes(&self) -> u64 {
        self.bytes
    }

    /// Change the size of the ticket. Growing is forced; it never fails.
    pub fn resize(&mut self, bytes: u64) {
        let (used, _) = self.budget.counters(self.pool);
        if bytes > self.bytes {
            used.fetch_add(bytes - self.bytes, AcqRel);
        } else {
            used.fetch_sub(self.bytes - bytes, AcqRel);
        }
        self.bytes = bytes;
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let (used, _) = self.budget.counters(self.pool);
        used.fetch_sub(self.bytes, AcqRel);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reserve_refuses_past_cap() {
        let b = Budget::new(1000, 0);
        let first = b.try_reserve(600);
        assert!(first.is_some());
        assert!(b.try_reserve(600).is_none());
        assert_eq!(b.ram_used(), 600);
        assert!(b.try_reserve(u64::MAX).is_none());
    }

    #[test]
    fn ticket_releases_on_drop() {
        let b = Budget::new(1000, 0);
        {
            let mut t = b.try_reserve(400).unwrap();
            t.resize(100);
            assert_eq!(b.ram_used(), 100);
        }
        assert_eq!(b.ram_used(), 0);
    }
}
