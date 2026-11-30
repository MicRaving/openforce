// SPDX-License-Identifier: GPL-3.0-or-later
//! A counting allocator for the window thread (appcpu-r61; `cargo build --features alloc-count`).
//!
//! Counts the allocations and bytes of the threads that called [`enable`] (the window thread),
//! the sizes of the large ones, and samples one allocation in 256 with its call stack, so the
//! frame's allocation sites show up in the `longrun` line (`OPENFORCE_PROFILE=1`). A bench
//! instrument only: the feature is off in every shipped build.

use std::alloc::{GlobalAlloc, Layout, System};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

pub struct Counting;

static ALLOCS: AtomicU64 = AtomicU64::new(0);
static BYTES: AtomicU64 = AtomicU64::new(0);
static BIG: Mutex<Vec<(usize, u64)>> = Mutex::new(Vec::new());
static SAMPLES: Mutex<Option<BTreeMap<String, u64>>> = Mutex::new(None);
const BIG_BYTES: usize = 32 * 1024;
const SAMPLE_EVERY: u64 = 256;

thread_local! {
    static ON: Cell<bool> = const { Cell::new(false) };
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

/// Count this thread's allocations from now on.
pub fn enable() {
    ON.with(|on| on.set(true));
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        note(layout.size());
        System.alloc(layout)
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        System.dealloc(ptr, layout);
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        note(layout.size());
        System.alloc_zeroed(layout)
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        note(new_size);
        System.realloc(ptr, layout, new_size)
    }
}

fn note(size: usize) {
    let counted = ON.try_with(Cell::get).unwrap_or(false);
    if !counted || BUSY.try_with(Cell::get).unwrap_or(true) {
        return;
    }
    let n = ALLOCS.fetch_add(1, Ordering::Relaxed);
    BYTES.fetch_add(size as u64, Ordering::Relaxed);
    let big = size >= BIG_BYTES;
    if !big && !n.is_multiple_of(SAMPLE_EVERY) {
        return;
    }
    let _ = BUSY.try_with(|b| b.set(true));
    let stack = std::backtrace::Backtrace::force_capture().to_string();
    let frames: Vec<&str> = stack
        .lines()
        .filter(|l| l.trim_start().starts_with(|c: char| c.is_ascii_digit()) && l.contains(':'))
        .map(str::trim)
        .filter(|l| {
            !l.contains("alloc_count")
                && !l.contains("alloc::")
                && !l.contains("core::")
                && !l.contains("std::")
                && !l.contains("__rust")
                && !l.contains("hashbrown")
        })
        .take(3)
        .collect();
    let key = frames
        .iter()
        .map(|f| f.split_once(':').map_or(*f, |(_, rest)| rest.trim()))
        .collect::<Vec<_>>()
        .join(" < ");
    if big {
        if let Ok(mut v) = BIG.lock() {
            match v.iter_mut().find(|(s, _)| *s == size) {
                Some(entry) => entry.1 += 1,
                None => {
                    if v.len() < 64 {
                        v.push((size, 1));
                    }
                }
            }
        }
    }
    if let Ok(mut s) = SAMPLES.lock() {
        let key = if big {
            format!("[{size} B] {key}")
        } else {
            key
        };
        *s.get_or_insert_with(BTreeMap::new).entry(key).or_insert(0) += 1;
    }
    let _ = BUSY.try_with(|b| b.set(false));
}

/// The allocations and bytes counted since the last [`report`].
pub fn snapshot() -> (u64, u64) {
    (
        ALLOCS.load(Ordering::Relaxed),
        BYTES.load(Ordering::Relaxed),
    )
}

/// The report of the counts since the last call (and start over).
pub fn report(frames: u32) -> String {
    let frames = f64::from(frames.max(1));
    let allocs = ALLOCS.swap(0, Ordering::Relaxed) as f64;
    let bytes = BYTES.swap(0, Ordering::Relaxed) as f64;
    let mut out = format!(
        "allocs/frame {:.0} bytes/frame {:.0} KiB",
        allocs / frames,
        bytes / frames / 1024.0
    );
    let _ = BUSY.try_with(|b| b.set(true));
    if let Ok(mut v) = BIG.lock() {
        v.sort_by_key(|(s, _)| std::cmp::Reverse(*s as u64));
        let big: Vec<String> = v
            .iter()
            .map(|(s, c)| format!("{s}x{:.1}", *c as f64 / frames))
            .collect();
        out.push_str(&format!(" big[{}]", big.join(" ")));
        v.clear();
    }
    if let Ok(mut s) = SAMPLES.lock() {
        if let Some(map) = s.take() {
            let mut top: Vec<_> = map.into_iter().collect();
            top.sort_by_key(|(_, c)| std::cmp::Reverse(*c));
            for (key, c) in top.into_iter().take(14) {
                out.push_str(&format!(
                    "\n  alloc-site {:.0}/frame: {key}",
                    (c as f64) * (SAMPLE_EVERY as f64) / frames
                ));
            }
        }
    }
    let _ = BUSY.try_with(|b| b.set(false));
    out
}
