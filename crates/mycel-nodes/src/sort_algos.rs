#![allow(clippy::needless_range_loop, clippy::len_without_is_empty)]
//! Sorting algorithms that run on a shared array of atomics, so the node can read the array
//! while it's being sorted. Every compare and write is counted and paced by an allowance.

use std::sync::atomic::{AtomicBool, AtomicI64, AtomicU32, AtomicU64, Ordering::Relaxed};
use std::time::Duration;

pub const ALGOS: &[&str] = &["quicksort", "merge sort", "heapsort", "shellsort", "radix (LSD)", "insertion", "bubble"];
pub const STARTS: &[&str] = &["random", "nearly sorted", "reversed", "few unique"];

pub struct Shared {
    pub data: Vec<AtomicU32>,
    pub compares: AtomicU64,
    pub writes: AtomicU64,
    /// Operations the sort may still do before it waits. Topped up by the node every tick.
    pub allowance: AtomicI64,
    pub unlimited: AtomicBool,
    pub stop: AtomicBool,
    pub done: AtomicBool,
    /// The last index read and written, refreshed every few thousand operations. Views use
    /// them to light up where the sort is working.
    pub last_read: AtomicU64,
    pub last_write: AtomicU64,
}

impl Shared {
    pub fn new(data: Vec<AtomicU32>) -> Shared {
        Shared {
            data,
            compares: AtomicU64::new(0),
            writes: AtomicU64::new(0),
            allowance: AtomicI64::new(0),
            unlimited: AtomicBool::new(false),
            stop: AtomicBool::new(false),
            done: AtomicBool::new(false),
            last_read: AtomicU64::new(0),
            last_write: AtomicU64::new(0),
        }
    }
}

/// Unwinds out of a sort when it's told to stop.
pub struct Stopped;

/// A view of the shared array that counts what it does.
pub struct Arr<'a> {
    s: &'a Shared,
    cmp: u64,
    wr: u64,
    ops: u64,
    read_at: usize,
    write_at: usize,
}

const FLUSH: u64 = 4096;

impl<'a> Arr<'a> {
    pub fn new(s: &'a Shared) -> Arr<'a> {
        Arr { s, cmp: 0, wr: 0, ops: 0, read_at: 0, write_at: 0 }
    }

    pub fn len(&self) -> usize {
        self.s.data.len()
    }

    #[inline]
    fn op(&mut self) {
        self.ops += 1;
        if self.ops >= FLUSH {
            self.flush();
        }
    }

    pub fn flush(&mut self) {
        self.s.compares.fetch_add(self.cmp, Relaxed);
        self.s.writes.fetch_add(self.wr, Relaxed);
        self.s.last_read.store(self.read_at as u64, Relaxed);
        self.s.last_write.store(self.write_at as u64, Relaxed);
        let spent = self.ops as i64;
        self.cmp = 0;
        self.wr = 0;
        self.ops = 0;
        if self.s.stop.load(Relaxed) {
            std::panic::resume_unwind(Box::new(Stopped));
        }
        if self.s.unlimited.load(Relaxed) {
            return;
        }
        self.s.allowance.fetch_sub(spent, Relaxed);
        while self.s.allowance.load(Relaxed) <= 0 {
            if self.s.stop.load(Relaxed) {
                std::panic::resume_unwind(Box::new(Stopped));
            }
            if self.s.unlimited.load(Relaxed) {
                return;
            }
            std::thread::sleep(Duration::from_micros(500));
        }
    }

    #[inline]
    pub fn get(&mut self, i: usize) -> u32 {
        self.read_at = i;
        self.s.data[i].load(Relaxed)
    }

    #[inline]
    pub fn set(&mut self, i: usize, v: u32) {
        self.wr += 1;
        self.write_at = i;
        self.op();
        self.s.data[i].store(v, Relaxed);
    }

    #[inline]
    pub fn less(&mut self, a: u32, b: u32) -> bool {
        self.cmp += 1;
        self.op();
        a < b
    }

    #[inline]
    pub fn swap(&mut self, i: usize, j: usize) {
        let (a, b) = (self.get(i), self.get(j));
        self.set(i, b);
        self.set(j, a);
    }
}

pub fn run(algo: usize, a: &mut Arr) {
    let n = a.len();
    if n > 1 {
        match algo {
            0 => quicksort(a, 0, n - 1),
            1 => merge_sort(a),
            2 => heapsort(a),
            3 => shellsort(a),
            4 => radix(a),
            5 => insertion(a, 0, n - 1),
            _ => bubble(a),
        }
    }
    a.flush();
}

fn insertion(a: &mut Arr, lo: usize, hi: usize) {
    for i in lo + 1..=hi {
        let v = a.get(i);
        let mut j = i;
        while j > lo {
            let u = a.get(j - 1);
            if !a.less(v, u) {
                break;
            }
            a.set(j, u);
            j -= 1;
        }
        a.set(j, v);
    }
}

fn bubble(a: &mut Arr) {
    let mut end = a.len();
    while end > 1 {
        let mut last = 0;
        for i in 1..end {
            let (x, y) = (a.get(i - 1), a.get(i));
            if a.less(y, x) {
                a.set(i - 1, y);
                a.set(i, x);
                last = i;
            }
        }
        end = last;
    }
}

fn shellsort(a: &mut Arr) {
    let n = a.len();
    let mut gaps = vec![1usize, 4, 10, 23, 57, 132, 301, 701];
    while *gaps.last().unwrap() * 9 / 4 < n {
        let g = *gaps.last().unwrap() * 9 / 4;
        gaps.push(g);
    }
    for &g in gaps.iter().rev().filter(|&&g| g < n) {
        for i in g..n {
            let v = a.get(i);
            let mut j = i;
            while j >= g {
                let u = a.get(j - g);
                if !a.less(v, u) {
                    break;
                }
                a.set(j, u);
                j -= g;
            }
            a.set(j, v);
        }
    }
}

fn heapsort(a: &mut Arr) {
    let n = a.len();
    let sift = |a: &mut Arr, mut root: usize, end: usize| {
        loop {
            let mut child = 2 * root + 1;
            if child >= end {
                break;
            }
            if child + 1 < end {
                let (l, r) = (a.get(child), a.get(child + 1));
                if a.less(l, r) {
                    child += 1;
                }
            }
            let (rv, cv) = (a.get(root), a.get(child));
            if !a.less(rv, cv) {
                break;
            }
            a.swap(root, child);
            root = child;
        }
    };
    for start in (0..n / 2).rev() {
        sift(a, start, n);
    }
    for end in (1..n).rev() {
        a.swap(0, end);
        sift(a, 0, end);
    }
}

fn quicksort(a: &mut Arr, lo: usize, hi: usize) {
    let mut stack = vec![(lo, hi)];
    while let Some((lo, hi)) = stack.pop() {
        if hi <= lo {
            continue;
        }
        if hi - lo < 16 {
            insertion(a, lo, hi);
            continue;
        }
        // Median of three into `hi`, then Hoare partition around it.
        let mid = lo + (hi - lo) / 2;
        let (x, y) = (a.get(mid), a.get(lo));
        if a.less(x, y) {
            a.swap(mid, lo);
        }
        let (x, y) = (a.get(hi), a.get(lo));
        if a.less(x, y) {
            a.swap(hi, lo);
        }
        let (x, y) = (a.get(mid), a.get(hi));
        if a.less(x, y) {
            a.swap(mid, hi);
        }
        let pivot = a.get(hi);
        let (mut i, mut j) = (lo, hi);
        loop {
            loop {
                let v = a.get(i);
                if !a.less(v, pivot) {
                    break;
                }
                i += 1;
            }
            while j > lo {
                j -= 1;
                let v = a.get(j);
                if !a.less(pivot, v) {
                    break;
                }
            }
            if i >= j {
                break;
            }
            a.swap(i, j);
            i += 1;
        }
        a.swap(i, hi);
        // Smaller side last so it's popped first; keeps the stack short.
        let (left, right) = ((lo, i.saturating_sub(1)), (i + 1, hi));
        if i.saturating_sub(lo) < hi - i {
            stack.push(right);
            if i > lo {
                stack.push(left);
            }
        } else {
            if i > lo {
                stack.push(left);
            }
            stack.push(right);
        }
    }
}

fn merge_sort(a: &mut Arr) {
    let n = a.len();
    let mut aux = vec![0u32; n];
    let mut width = 1;
    while width < n {
        let mut lo = 0;
        while lo < n - width {
            let mid = lo + width;
            let hi = (lo + 2 * width).min(n);
            for k in lo..hi {
                aux[k] = a.get(k);
            }
            let (mut i, mut j) = (lo, mid);
            for k in lo..hi {
                let v = if i >= mid {
                    j += 1;
                    aux[j - 1]
                } else if j >= hi {
                    i += 1;
                    aux[i - 1]
                } else if a.less(aux[j], aux[i]) {
                    j += 1;
                    aux[j - 1]
                } else {
                    i += 1;
                    aux[i - 1]
                };
                a.set(k, v);
            }
            lo += 2 * width;
        }
        width *= 2;
    }
}

fn radix(a: &mut Arr) {
    let n = a.len();
    let mut aux = vec![0u32; n];
    for shift in [0, 8, 16, 24] {
        let mut count = [0usize; 257];
        for i in 0..n {
            let v = a.get(i);
            aux[i] = v;
            count[((v >> shift) & 0xff) as usize + 1] += 1;
        }
        if count[1..].contains(&n) {
            continue; // every value has the same byte here
        }
        for b in 0..256 {
            count[b + 1] += count[b];
        }
        for &v in aux.iter() {
            let b = ((v >> shift) & 0xff) as usize;
            a.set(count[b], v);
            count[b] += 1;
        }
    }
}

/// Starting data for `n` items.
pub fn fill(start: usize, n: usize, seed: u64) -> Vec<AtomicU32> {
    use rayon::prelude::*;
    let h = |i: u64| {
        let mut z = seed ^ i.wrapping_mul(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    };
    let nn = n as u64;
    (0..nn)
        .into_par_iter()
        .map(|i| {
            AtomicU32::new(match start {
                1 => {
                    // About one in a hundred items nudged out of place.
                    if h(i) % 100 == 0 { (h(i + nn) % nn) as u32 } else { i as u32 }
                }
                2 => (nn - 1 - i) as u32,
                3 => ((h(i) % 16) * (nn / 16).max(1)) as u32,
                _ => (h(i) % nn) as u32,
            })
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sorted(s: &Shared) -> bool {
        s.data.windows(2).all(|w| w[0].load(Relaxed) <= w[1].load(Relaxed))
    }

    #[test]
    fn every_algorithm_sorts_every_start() {
        for (ai, name) in ALGOS.iter().enumerate() {
            for start in 0..STARTS.len() {
                let n = if ai >= 5 { 1500 } else { 20_000 };
                let s = Shared::new(fill(start, n, 42 + start as u64));
                s.unlimited.store(true, Relaxed);
                run(ai, &mut Arr::new(&s));
                assert!(sorted(&s), "{name} failed on {}", STARTS[start]);
                assert!(s.writes.load(Relaxed) > 0 || start == 1 || ai == 4, "{name} counted no writes");
            }
        }
    }

    #[test]
    fn stop_unwinds_out_of_a_paced_sort() {
        let s = std::sync::Arc::new(Shared::new(fill(0, 100_000, 1)));
        let s2 = s.clone();
        let h = std::thread::spawn(move || {
            std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(6, &mut Arr::new(&s2)))).is_err()
        });
        std::thread::sleep(Duration::from_millis(20));
        s.stop.store(true, Relaxed);
        assert!(h.join().unwrap());
    }
}
