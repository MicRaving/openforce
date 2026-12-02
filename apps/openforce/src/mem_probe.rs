// SPDX-License-Identifier: GPL-3.0-or-later
//! The memory attribution build (`cargo build --features mem-count`, mem27, PERF-01-MEM).
//!
//! A global allocator that counts every live byte and keeps each block of [`TRACKED`] bytes or
//! more with its call stack. [`mark`] writes one dump: the live bytes, the process's private
//! bytes and working set, and the tracked blocks grouped by their first frames. The set at the
//! highest live total is kept too and written by the last mark. The pack reads of the run are
//! counted by entry name ([`sf_pack::set_read_hook`]).
//!
//! A bench instrument only: the feature is off in every shipped build. The dumps go to the
//! folder `OPENFORCE_MEM_DIR` names; without it nothing is written.

use std::alloc::{GlobalAlloc, Layout, System};
use std::backtrace::Backtrace;
use std::cell::Cell;
use std::collections::{BTreeMap, HashMap};
use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub struct Counting;

/// Blocks of at least this many bytes are all kept with their stack.
const TRACKED: usize = 64 * 1024;
/// Of the smaller blocks one in this many is kept, and counted this many times over.
const SAMPLE: usize = 64;

/// Whether the block at `ptr` of `size` bytes is kept, and what it counts as. The choice is the
/// address's own (a hash of it), so a free knows without looking whether it was kept.
fn kept(ptr: *mut u8, size: usize) -> Option<usize> {
    if size >= TRACKED {
        return Some(size);
    }
    let hash = (ptr as u64).wrapping_mul(0x9E37_79B9_7F4A_7C15) >> 58;
    (hash == 0).then(|| size.saturating_mul(SAMPLE))
}

/// The peak set is taken again once the live total passes the last one by this much.
const PEAK_STEP: usize = 256 << 20;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);
static PEAK_TAKEN: AtomicUsize = AtomicUsize::new(0);

type Blocks = HashMap<usize, (usize, Arc<Backtrace>)>;
/// A copy of the tracked blocks: size and stack.
type Traced = Vec<(usize, Arc<Backtrace>)>;
static BLOCKS: Mutex<Option<Blocks>> = Mutex::new(None);
/// The peak's blocks and its live total.
static AT_PEAK: Mutex<Option<(usize, Traced)>> = Mutex::new(None);
/// Pack reads: entry -> (count, bytes, ms).
static READS: Mutex<BTreeMap<String, (u32, u64, f64)>> = Mutex::new(BTreeMap::new());

thread_local! {
    static BUSY: Cell<bool> = const { Cell::new(false) };
}

/// One captured stack per distinct chain of return addresses: resolving a [`Backtrace`] costs
/// far more than taking the addresses, and the small blocks come from few places.
static STACKS: Mutex<Option<HashMap<u64, Arc<Backtrace>>>> = Mutex::new(None);

#[cfg(windows)]
fn stack_key() -> Option<u64> {
    #[link(name = "ntdll")]
    extern "system" {
        fn RtlCaptureStackBackTrace(
            skip: u32,
            capture: u32,
            frames: *mut usize,
            hash: *mut u32,
        ) -> u16;
    }
    let mut frames = [0usize; 40];
    // SAFETY: the buffer holds the 40 addresses asked for; the hash is not asked.
    let n = unsafe { RtlCaptureStackBackTrace(0, 40, frames.as_mut_ptr(), std::ptr::null_mut()) };
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    std::hash::Hash::hash(frames.get(..usize::from(n))?, &mut hasher);
    Some(std::hash::Hasher::finish(&hasher))
}

#[cfg(not(windows))]
fn stack_key() -> Option<u64> {
    None
}

/// The caller's stack, shared with every earlier block of the same chain.
fn stack_here() -> Arc<Backtrace> {
    let Some(key) = stack_key() else {
        return Arc::new(Backtrace::force_capture());
    };
    let known = STACKS
        .lock()
        .ok()
        .and_then(|s| s.as_ref().and_then(|s| s.get(&key).cloned()));
    if let Some(known) = known {
        return known;
    }
    let stack = Arc::new(Backtrace::force_capture());
    if let Ok(mut stacks) = STACKS.lock() {
        stacks
            .get_or_insert_with(HashMap::new)
            .insert(key, Arc::clone(&stack));
    }
    stack
}

/// Run `work` with this thread's own allocations left out of the tracked set.
fn quiet<T>(work: impl FnOnce() -> T) -> Option<T> {
    let entered = BUSY.try_with(|b| !b.replace(true)).unwrap_or(false);
    if !entered {
        return None;
    }
    let out = work();
    let _ = BUSY.try_with(|b| b.set(false));
    Some(out)
}

fn grew(ptr: *mut u8, size: usize) {
    let live = LIVE.fetch_add(size, Ordering::Relaxed) + size;
    PEAK.fetch_max(live, Ordering::Relaxed);
    let Some(counts_as) = kept(ptr, size) else {
        return;
    };
    quiet(|| {
        let stack = stack_here();
        if let Ok(mut blocks) = BLOCKS.lock() {
            let blocks = blocks.get_or_insert_with(HashMap::new);
            blocks.insert(ptr as usize, (counts_as, stack));
            if live > PEAK_TAKEN.load(Ordering::Relaxed) + PEAK_STEP {
                PEAK_TAKEN.store(live, Ordering::Relaxed);
                if let Ok(mut peak) = AT_PEAK.lock() {
                    *peak = Some((live, blocks.values().cloned().collect()));
                }
            }
        }
    });
}

fn shrank(ptr: *mut u8, size: usize) {
    LIVE.fetch_sub(size, Ordering::Relaxed);
    if kept(ptr, size).is_none() {
        return;
    }
    // A free on a thread that is dumping (`BUSY`) removes nothing it tracked itself.
    quiet(|| {
        if let Ok(mut blocks) = BLOCKS.lock() {
            if let Some(blocks) = blocks.as_mut() {
                blocks.remove(&(ptr as usize));
            }
        }
    });
}

unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        let ptr = System.alloc(layout);
        if !ptr.is_null() {
            grew(ptr, layout.size());
        }
        ptr
    }

    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        shrank(ptr, layout.size());
        System.dealloc(ptr, layout);
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        let ptr = System.alloc_zeroed(layout);
        if !ptr.is_null() {
            grew(ptr, layout.size());
        }
        ptr
    }

    unsafe fn realloc(&self, ptr: *mut u8, layout: Layout, new_size: usize) -> *mut u8 {
        shrank(ptr, layout.size());
        let out = System.realloc(ptr, layout, new_size);
        if out.is_null() {
            grew(ptr, layout.size());
        } else {
            grew(out, new_size);
        }
        out
    }
}

fn folder() -> Option<std::path::PathBuf> {
    std::env::var_os("OPENFORCE_MEM_DIR").map(std::path::PathBuf::from)
}

/// Count the pack reads, and dump by the clock (`OPENFORCE_MEM_EVERY` seconds).
pub fn start() {
    sf_pack::set_read_hook(|name, bytes, took: Duration| {
        quiet(|| {
            // `OPENFORCE_MEM_READ_STACK=<part of an entry name>`: who reads it, one line a read.
            static WATCH: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
            let watch = WATCH.get_or_init(|| std::env::var("OPENFORCE_MEM_READ_STACK").ok());
            if watch.as_deref().is_some_and(|w| name.contains(w)) {
                eprintln!("mem: read {name}: {}", frames(&Backtrace::force_capture()));
            }
            if let Ok(mut reads) = READS.lock() {
                let row = reads.entry(name.to_string()).or_insert((0, 0, 0.0));
                row.0 += 1;
                row.1 += bytes as u64;
                row.2 += took.as_secs_f64() * 1000.0;
            }
        });
    });
    let every = std::env::var("OPENFORCE_MEM_EVERY")
        .ok()
        .and_then(|v| v.parse::<u64>().ok());
    if let Some(every) = every {
        std::thread::spawn(move || {
            let began = Instant::now();
            loop {
                std::thread::sleep(Duration::from_secs(every));
                mark(&format!("clock {:.0}s", began.elapsed().as_secs_f64()));
            }
        });
    }
}

/// The functions of a stack, innermost first, without the allocator's and the library's.
fn frames(stack: &Backtrace) -> String {
    let text = stack.to_string();
    let mut out: Vec<String> = Vec::new();
    // Whether the last kept function still takes its `at file:line`.
    let mut open = false;
    for line in text.lines() {
        let line = line.trim_start();
        if let Some(at) = line.strip_prefix("at ") {
            if std::mem::take(&mut open) {
                let at = at.rsplit(['\\', '/']).next().unwrap_or(at);
                if let Some(last) = out.last_mut() {
                    last.push_str(&format!(" ({})", at.rsplit_once(':').map_or(at, |a| a.0)));
                }
            }
            continue;
        }
        let Some((number, name)) = line.split_once(": ") else {
            continue;
        };
        if number.parse::<u32>().is_err() {
            continue;
        }
        open = false;
        let skip = [
            "mem_probe",
            "__rust",
            "__rdl",
            "zstd::",
            "sf_image::ktx2",
            "curated::",
            "sf_pack::",
            "gamedata::",
            "Art::texture",
        ];
        let library = [
            "alloc::",
            "core::",
            "std::",
            "hashbrown",
            "backtrace",
            "<alloc",
            "<core",
            "<std",
        ];
        if skip.iter().any(|s| name.contains(s)) || library.iter().any(|s| name.starts_with(s)) {
            continue;
        }
        out.push(name.to_string());
        open = true;
        if out.len() == 10 {
            break;
        }
    }
    out.join(" < ")
}

fn groups(blocks: &[(usize, Arc<Backtrace>)]) -> Vec<(String, usize, usize)> {
    // Many blocks share a stack: resolve each one once.
    let mut text: HashMap<usize, String> = HashMap::new();
    let mut by: BTreeMap<String, (usize, usize)> = BTreeMap::new();
    for (size, stack) in blocks {
        let key = text
            .entry(Arc::as_ptr(stack) as usize)
            .or_insert_with(|| frames(stack));
        let row = by.entry(key.clone()).or_default();
        row.0 += size;
        row.1 += 1;
    }
    let mut out: Vec<_> = by.into_iter().map(|(k, (b, n))| (k, b, n)).collect();
    out.sort_by_key(|(_, bytes, _)| std::cmp::Reverse(*bytes));
    out
}

fn write_groups(out: &mut String, blocks: &[(usize, Arc<Backtrace>)]) {
    let tracked: usize = blocks.iter().map(|(s, _)| *s).sum();
    out.push_str(&format!(
        "tracked blocks (all >= {} KiB, 1 in {SAMPLE} below, counted {SAMPLE} times): {:.1} MiB in {}\n",
        TRACKED >> 10,
        mib(tracked),
        blocks.len()
    ));
    for (key, bytes, count) in groups(blocks).into_iter().take(400) {
        out.push_str(&format!("{:9.1} MiB x{count:<5} {key}\n", mib(bytes)));
    }
}

fn mib(bytes: usize) -> f64 {
    bytes as f64 / f64::from(1u32 << 20)
}

/// One dump named `label`.
pub fn mark(label: &str) {
    let Some(folder) = folder() else {
        return;
    };
    static COUNT: AtomicUsize = AtomicUsize::new(0);
    static ONE: Mutex<()> = Mutex::new(());
    quiet(|| {
        let Ok(_one) = ONE.lock() else {
            return;
        };
        let live = LIVE.load(Ordering::Relaxed);
        let peak = PEAK.load(Ordering::Relaxed);
        let (ws, private) = process_bytes();
        // Copy under the lock, resolve outside it.
        let blocks: Vec<(usize, Arc<Backtrace>)> = BLOCKS
            .lock()
            .ok()
            .and_then(|b| b.as_ref().map(|b| b.values().cloned().collect()))
            .unwrap_or_default();
        let (bands, band_ms, packed_raw, packed_held, inflated) = sf_ui::band_stats();
        let (raw_now, banded_now) = sf_ui::texture_bytes();
        let line = format!(
            "== {label}: live {:.1} MiB (peak {:.1}), working set {:.1} MiB, private {:.1} MiB; \
             UI textures held compressed {packed_raw:.0} MiB as RGBA8 -> {packed_held:.0} MiB, \
             {bands} bands ({inflated:.0} MiB) inflated in {band_ms:.0} ms; \
             UI textures held now: {raw_now:.0} MiB raw + {banded_now:.0} MiB banded",
            mib(live),
            mib(peak),
            mib(ws),
            mib(private)
        );
        eprintln!("mem: {line}");
        let n = COUNT.fetch_add(1, Ordering::Relaxed);
        let _ = std::fs::create_dir_all(&folder);
        let mut out = line;
        out.push('\n');
        write_groups(&mut out, &blocks);
        let safe: String = label
            .chars()
            .map(|c| if c.is_ascii_alphanumeric() { c } else { '_' })
            .collect();
        let _ = std::fs::write(folder.join(format!("{n:02}_{safe}.txt")), out);
        if let Some((at, blocks)) = AT_PEAK.lock().ok().and_then(|p| p.clone()) {
            let mut out = format!("== at {:.1} MiB live\n", mib(at));
            write_groups(&mut out, &blocks);
            let _ = std::fs::write(folder.join("peak.txt"), out);
        }
        if let Ok(reads) = READS.lock() {
            let file = if label == "state InGame" {
                "reads_load.tsv"
            } else {
                "reads.tsv"
            };
            if let Ok(mut file) = std::fs::File::create(folder.join(file)) {
                for (name, (count, bytes, ms)) in reads.iter() {
                    let _ = writeln!(file, "{count}\t{bytes}\t{ms:.2}\t{name}");
                }
            }
        }
    });
}

/// `(working set, private bytes)` of this process.
#[cfg(windows)]
fn process_bytes() -> (usize, usize) {
    #[repr(C)]
    struct Counters {
        cb: u32,
        faults: u32,
        peak_ws: usize,
        ws: usize,
        quota_peak_paged: usize,
        quota_paged: usize,
        quota_peak_nonpaged: usize,
        quota_nonpaged: usize,
        pagefile: usize,
        peak_pagefile: usize,
    }
    #[link(name = "kernel32")]
    extern "system" {
        fn GetCurrentProcess() -> isize;
        fn K32GetProcessMemoryInfo(process: isize, counters: *mut Counters, cb: u32) -> i32;
    }
    let mut c: Counters = unsafe { std::mem::zeroed() };
    c.cb = std::mem::size_of::<Counters>() as u32;
    // SAFETY: the structure is the documented PROCESS_MEMORY_COUNTERS and `cb` is its size.
    let ok = unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    if ok == 0 {
        (0, 0)
    } else {
        (c.ws, c.pagefile)
    }
}

#[cfg(not(windows))]
fn process_bytes() -> (usize, usize) {
    (0, 0)
}
