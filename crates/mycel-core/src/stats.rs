use crate::Power;

/// Per-node numbers for the readout.
#[derive(Clone, Debug, Default)]
pub struct NodeStat {
    pub id: u32,
    pub rows_in: u64,
    pub rows_out: u64,
    pub bytes_out: u64,
    pub held: u64,
    pub dropped: u64,
    /// Smoothed milliseconds per tick.
    pub ms: f64,
    pub status: Option<String>,
    pub error: Option<String>,
}

/// Engine totals, published after every tick.
#[derive(Clone, Debug, Default)]
pub struct Stats {
    pub tick: u64,
    pub t: f64,
    pub tick_ms: f64,
    pub tick_p50: f64,
    pub tick_p99: f64,
    pub tick_hz: f64,
    /// Rows made by sources per second (smoothed).
    pub rows_gen_per_s: f64,
    /// Rows taken in by non-source nodes per second (smoothed).
    pub rows_proc_per_s: f64,
    pub mb_per_s: f64,
    pub total_rows_gen: u64,
    pub total_rows_proc: u64,
    pub ram_used: u64,
    pub ram_peak: u64,
    pub ram_cap: u64,
    pub vram_used: u64,
    pub vram_cap: u64,
    /// Real resident memory of the process.
    pub rss: u64,
    pub dropped_rows: u64,
    pub dropped_bytes: u64,
    pub threads: usize,
    pub power: Power,
    pub paused: bool,
    pub gpu: Option<String>,
    pub nodes: Vec<NodeStat>,
    pub message: String,
}

impl Stats {
    pub fn node(&self, id: u32) -> Option<&NodeStat> {
        self.nodes.iter().find(|n| n.id == id)
    }
}

/// Resident set size from /proc.
pub fn rss_bytes() -> u64 {
    let Ok(s) = std::fs::read_to_string("/proc/self/statm") else { return 0 };
    let pages: u64 = s.split_whitespace().nth(1).and_then(|x| x.parse().ok()).unwrap_or(0);
    let page = unsafe { libc::sysconf(libc::_SC_PAGESIZE) };
    pages * page.max(4096) as u64
}
