// SPDX-License-Identifier: GPL-3.0-or-later
//! The tick's parallel reads (ours, simcore-r46; `docs/spec/PERF-01.md` PERF-02).
//!
//! The sight pass weighs every looker against every other figure, and the battle check weighs a
//! figure against its hate table and its neighbours: both are pure reads of the world that end
//! in a small answer per figure, applied afterwards in index order. This module runs such a read
//! over the figures on the machine's cores, in contiguous chunks, and returns the answers in the
//! figures' order - exactly the answers of reading them one after another. Nothing in the map
//! draws the RNG or writes the world: the caller applies the answers in index order, so the tick
//! is bit-identical to the serial one (the pool's rule, `apps/openforce/src/play/pool.rs`).
//!
//! The workers are started once and kept; a chunk that panics falls back to reading it in place,
//! so a worker's death can never change a result.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

use crate::figure::Figure;

/// The most workers started (besides the calling thread).
const WORKERS_MAX: usize = 7;
/// The fewest figures in a chunk.
const CHUNK_MIN: usize = 8;
/// Below this many figures the read runs in place (the hand-off costs more than it saves).
/// Measured on the 256-caster bench (600 ticks, 5600X): the sight pass is 1.2 ms serial and
/// 1.2-1.4 ms parallel at 256 casters (≈420 figures), 1.5-2.0 vs 0.85-0.92 ms at 384, 2.3-3.0
/// vs 1.05-1.18 ms at 512 and 6.8 vs 2.2 ms at 1024 (`target/simcore-r46/x_*.txt`,
/// `big_*.txt`). The crossover is between 420 and 550 figures; the gate is set at 512.
pub(crate) const PARALLEL_MIN: usize = 512;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One batch: the figures' slots as a raw pointer (read only through a claimed chunk), the job,
/// and the results by chunk.
struct Batch<F, R> {
    slots: *const u16,
    figures: *const *const Figure,
    len: usize,
    chunk: usize,
    chunks: usize,
    job: F,
    next: AtomicUsize,
    done: Mutex<(usize, Vec<Option<Vec<R>>>)>,
    all_done: Condvar,
}

// The raw pointers only reach a chunk's own slots and figures under the claim protocol of
// `work`; the figures are `Sync` and the answers `Send`. The job itself runs on the workers:
// `Batch` is only `Send` when the job is, and only `Sync` when the job is, so a `Copy` closure
// over a non-`Send`/non-`Sync` capture (a `&Cell`, say) cannot be handed to the pool.
unsafe impl<F: Send, R: Send> Send for Batch<F, R> {}
unsafe impl<F: Sync, R: Send> Sync for Batch<F, R> {}

impl<F: Fn(u16, &Figure) -> R, R> Batch<F, R> {
    fn work(&self) {
        loop {
            let c = self.next.fetch_add(1, Ordering::AcqRel);
            if c >= self.chunks {
                return;
            }
            let lo = c * self.chunk;
            let hi = (lo + self.chunk).min(self.len);
            // SAFETY: chunk `c` is claimed by exactly one thread, `lo..hi` lies inside the
            // caller's slices, and the caller does not return (so they stay alive and unmoved)
            // until every chunk is counted done. A late worker finds `next >= chunks` and
            // returns above without touching them.
            let out = catch_unwind(AssertUnwindSafe(|| {
                (lo..hi)
                    .map(|i| unsafe { (self.job)(*self.slots.add(i), &**self.figures.add(i)) })
                    .collect()
            }));
            let mut done = lock(&self.done);
            if let Some(slot) = done.1.get_mut(c) {
                *slot = out.ok();
            }
            done.0 += 1;
            if done.0 == self.chunks {
                self.all_done.notify_all();
            }
        }
    }
}

trait Work: Send + Sync {
    fn work(&self);
}

impl<F: Fn(u16, &Figure) -> R + Send + Sync, R: Send> Work for Batch<F, R> {
    fn work(&self) {
        Batch::work(self);
    }
}

// The hand-off's premises, asserted (audit 2026-12-12, P2): the workers read the figures
// concurrently, so a figure must be `Sync`; and a batch over a thread-safe job and `Send`
// answers must itself cross threads both ways.
const _: fn() = || {
    fn assert_send<T: Send>() {}
    fn assert_sync<T: Sync>() {}
    assert_sync::<Figure>();
    assert_sync::<crate::world::World>();
    assert_send::<Batch<fn(u16, &Figure) -> u16, u16>>();
    assert_sync::<Batch<fn(u16, &Figure) -> u16, u16>>();
};

struct Pool {
    senders: Vec<Sender<Arc<dyn Work>>>,
}

fn pool() -> &'static Pool {
    static POOL: OnceLock<Pool> = OnceLock::new();
    POOL.get_or_init(|| {
        let cores = std::thread::available_parallelism().map_or(1, std::num::NonZeroUsize::get);
        let workers = cores.saturating_sub(1).min(WORKERS_MAX);
        let mut senders = Vec::with_capacity(workers);
        for i in 0..workers {
            let (tx, rx) = channel::<Arc<dyn Work>>();
            let spawned = std::thread::Builder::new()
                .name(format!("sim-{i}"))
                .spawn(move || {
                    while let Ok(batch) = rx.recv() {
                        batch.work();
                    }
                });
            if spawned.is_ok() {
                senders.push(tx);
            }
        }
        Pool { senders }
    })
}

/// `job(slot, figure)` for every figure of `world`, in the world's index order, shared out among
/// the pool and the calling thread. `job` must only read the world (no RNG, no writes) and be
/// `Send + Sync`, as it runs on the workers; the answers are exactly those of mapping them one
/// after another.
pub(crate) fn map_figures<R, F>(
    world: &crate::world::World,
    wanted: impl Fn(u16) -> bool,
    job: F,
) -> Vec<R>
where
    R: Send,
    F: Fn(u16, &Figure) -> R + Copy + Send + Sync,
{
    let slots: Vec<u16> = world
        .figures()
        .map(|(i, _)| i)
        .filter(|i| wanted(*i))
        .collect();
    let figures: Vec<*const Figure> = slots
        .iter()
        .filter_map(|i| world.figure(*i).map(|f| f as *const Figure))
        .collect();
    let len = slots.len();
    let pool = pool();
    let threads = pool.senders.len() + 1;
    if threads < 2 || len < PARALLEL_MIN {
        return slots
            .iter()
            .zip(&figures)
            .map(|(slot, f)| job(*slot, unsafe { &**f }))
            .collect();
    }
    // The figures are contiguous in the world's tree, but a slice of the tree cannot be taken
    // out of it; the batch reads them through the pointers below while the world is borrowed
    // for the whole call.
    // One chunk per thread: the hand-off (a channel send, a condvar wait) is paid once a
    // batch, and the sight pass is only a few hundred microseconds of work.
    let chunk = len.div_ceil(threads).max(CHUNK_MIN);
    let chunks = len.div_ceil(chunk);
    let batch = Arc::new(Batch {
        slots: slots.as_ptr(),
        figures: figures.as_ptr(),
        len,
        chunk,
        chunks,
        job,
        next: AtomicUsize::new(0),
        done: Mutex::new((0, (0..chunks).map(|_| None).collect())),
        all_done: Condvar::new(),
    });
    let erased: Arc<dyn Work + '_> = batch.clone();
    // SAFETY: the workers only call `work` on this batch, which reads the figures through a
    // claimed chunk, and this function waits below until all chunks are done before the world
    // borrow (and with it the figures) can end.
    let erased: Arc<dyn Work> =
        unsafe { std::mem::transmute::<Arc<dyn Work + '_>, Arc<dyn Work + 'static>>(erased) };
    for tx in pool.senders.iter().take(chunks.saturating_sub(1)) {
        let _ = tx.send(erased.clone());
    }
    drop(erased);
    batch.work();
    let mut done = lock(&batch.done);
    while done.0 < chunks {
        done = batch
            .all_done
            .wait(done)
            .unwrap_or_else(PoisonError::into_inner);
    }
    let results = std::mem::take(&mut done.1);
    drop(done);
    let mut out = Vec::with_capacity(len);
    for (c, result) in results.into_iter().enumerate() {
        match result {
            Some(part) => out.extend(part),
            None => {
                let lo = c * chunk;
                let hi = (lo + chunk).min(len);
                if let (Some(part), Some(keys)) = (figures.get(lo..hi), slots.get(lo..hi)) {
                    out.extend(
                        keys.iter()
                            .zip(part)
                            .map(|(slot, f)| job(*slot, unsafe { &**f })),
                    );
                }
            }
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::figure::Cell;
    use crate::job::JobTable;
    use crate::map::MapGrid;

    fn world(n: u16) -> crate::world::World {
        let mut w = crate::world::World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        for i in 1..=n {
            w.insert(
                i,
                Figure {
                    cell: Cell::new(i, i % 3),
                    owner: i % 3,
                    ..Figure::default()
                },
            );
        }
        w
    }

    #[test]
    fn the_answers_are_the_serial_map_in_index_order() {
        for n in [0u16, 1, 7, 31, 32, 33, 200, 1000] {
            let w = world(n);
            let a = map_figures(&w, |_| true, |slot, f| (slot, f.cell.x, f.cell.y, f.owner));
            let b: Vec<_> = w
                .figures()
                .map(|(i, f)| (i, f.cell.x, f.cell.y, f.owner))
                .collect();
            assert_eq!(a, b, "n = {n}");
        }
    }

    #[test]
    fn the_gate_keeps_a_small_world_in_place_and_a_large_one_shared() {
        // The gate is the measured crossover (PARALLEL_MIN figures); both sides answer the same.
        let small = world(64);
        let large = world(PARALLEL_MIN as u16 + 64);
        for w in [&small, &large] {
            let a = map_figures(w, |_| true, |slot, f| (slot, f.cell.x));
            let b: Vec<_> = w.figures().map(|(i, f)| (i, f.cell.x)).collect();
            assert_eq!(a, b);
        }
        assert!(small.figures().count() < PARALLEL_MIN);
        assert!(large.figures().count() >= PARALLEL_MIN);
    }

    #[test]
    fn only_the_wanted_slots_are_read() {
        let w = world(600);
        let a = map_figures(&w, |slot| slot % 16 == 0, |slot, f| (slot, f.cell.x));
        let b: Vec<_> = w
            .figures()
            .filter(|(i, _)| i % 16 == 0)
            .map(|(i, f)| (i, f.cell.x))
            .collect();
        assert_eq!(a, b);
    }

    /// Audit 2026-12-12 (P2): the `Send + Sync` bounds on the job are the point - a `Copy`
    /// closure over a `&Cell` is rejected at compile time (verified with exactly that job:
    /// E0277 at `map_figures`' bound, where the old bounds accepted and ran it). What must
    /// stay accepted is the production shape (the sight pass's job): captures that only read
    /// the world and a shared set, run above the parallel gate so the workers really take it.
    #[test]
    fn a_job_capturing_shared_reads_is_accepted() {
        let w = world(PARALLEL_MIN as u16 + 8);
        let hidden = std::collections::BTreeSet::from([3u16, 9]);
        let a = map_figures(
            &w,
            |_| true,
            |slot, f| (slot, f.cell.x, w.tick, hidden.contains(&slot)),
        );
        let b: Vec<_> = w
            .figures()
            .map(|(i, f)| (i, f.cell.x, w.tick, hidden.contains(&i)))
            .collect();
        assert_eq!(a, b);
    }

    #[test]
    fn a_panicking_chunk_is_read_again_in_place() {
        use std::sync::atomic::AtomicBool;
        static FIRST: AtomicBool = AtomicBool::new(true);
        // Above the gate, so a worker really reads a chunk (the pool is what panics).
        let w = world(PARALLEL_MIN as u16 + 8);
        let a = map_figures(
            &w,
            |_| true,
            |slot, f| {
                if slot == 77 && FIRST.swap(false, Ordering::SeqCst) {
                    panic!("once");
                }
                f.cell.x
            },
        );
        let b: Vec<_> = w.figures().map(|(_, f)| f.cell.x).collect();
        assert_eq!(a, b);
    }
}
