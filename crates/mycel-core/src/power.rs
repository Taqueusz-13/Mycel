use serde::{Deserialize, Serialize};

/// How much of the machine Mycel takes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, Default)]
pub enum Power {
    /// Every hardware thread, normal priority.
    #[default]
    Full,
    /// A quarter of the threads at nice 10 and at most 30 ticks a second, for gaming alongside.
    Polite,
}

impl Power {
    pub fn threads(self) -> usize {
        let n = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4);
        match self {
            Power::Full => n,
            Power::Polite => (n / 4).max(2),
        }
    }

    pub fn max_tick_hz(self) -> f64 {
        match self {
            Power::Full => 1000.0,
            Power::Polite => 30.0,
        }
    }

    pub fn pool(self) -> rayon::ThreadPool {
        let polite = self == Power::Polite;
        rayon::ThreadPoolBuilder::new()
            .num_threads(self.threads())
            .thread_name(|i| format!("mycel-worker-{i}"))
            .start_handler(move |_| {
                if polite {
                    lower_this_thread();
                }
            })
            .build()
            .expect("thread pool")
    }
}

/// Nice the calling thread to 10. On Linux, setpriority with the thread id affects one thread.
pub fn lower_this_thread() {
    #[cfg(target_os = "linux")]
    unsafe {
        let tid = libc::syscall(libc::SYS_gettid) as libc::id_t;
        libc::setpriority(libc::PRIO_PROCESS, tid, 10);
    }
}
