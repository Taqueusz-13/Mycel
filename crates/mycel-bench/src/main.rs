//! `mycel-bench [--seconds N] [--out-of-core GB] [--sort-items N] [--rate R] [--no-gpu] [--no-save]`

use mycel_bench::{SuiteOpts, record, run_suite};

fn main() {
    let mut opts = SuiteOpts::default();
    let mut gpu = true;
    let mut save = true;
    let mut args = std::env::args().skip(1);
    while let Some(a) = args.next() {
        let mut num = |what: &str| -> f64 {
            args.next().and_then(|v| v.parse().ok()).unwrap_or_else(|| {
                eprintln!("{a} needs a number of {what}");
                std::process::exit(2)
            })
        };
        match a.as_str() {
            "--seconds" => opts.seconds = num("seconds"),
            "--out-of-core" => opts.out_of_core_gb = num("gigabytes"),
            "--sort-items" => opts.sort_items = num("items") as usize,
            "--rate" => opts.rate = num("rows per second"),
            "--no-gpu" => gpu = false,
            "--no-save" => save = false,
            _ => {
                eprintln!("usage: mycel-bench [--seconds N] [--out-of-core GB] [--sort-items N] [--rate R] [--no-gpu] [--no-save]");
                std::process::exit(2);
            }
        }
    }
    if gpu {
        let budget = mycel_core::Budget::new(u64::MAX, 10 * mycel_core::GIB);
        match mycel_gpu::GpuContext::new(budget) {
            Ok(g) => opts.gpu = Some(g),
            Err(e) => eprintln!("no GPU suites: {e}"),
        }
    }
    opts.progress = Some(Box::new(|m| eprintln!("running {m}…")));
    let report = run_suite(opts);
    println!("\n{}", report.table());
    if save {
        let (lines, saved) = record(&report);
        if let Err(e) = saved {
            eprintln!("couldn't save history: {e}");
        }
        if !lines.is_empty() {
            println!("against the previous version:");
            for l in lines {
                println!("  {l}");
            }
        }
        println!("saved to {}", mycel_bench::history_path().display());
    }
}
