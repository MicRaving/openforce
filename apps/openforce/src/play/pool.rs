// SPDX-License-Identifier: GPL-3.0-or-later
//! A persistent worker pool for the frame's figure poses (ours, perf5-r41; `docs/spec/PERF-01.md`
//! J16-9).
//!
//! The poses used to be shared out by `std::thread::scope`: eight threads created and joined
//! every frame, so one that the scheduler pre-empted held the join (100+ ms outliers on a loaded
//! machine) and the spawn itself cost a few hundred microseconds. Here the workers live for the
//! whole run, the work is cut into small chunks claimed from one atomic counter (a pre-empted
//! worker holds back only the chunk it took, never the whole frame, and the calling thread claims
//! chunks too), and the results are returned in the jobs' order, so the output is exactly that of
//! mapping the jobs one after another.

use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};

/// The most workers the pool starts (besides the calling thread).
const WORKERS_MAX: usize = 7;
/// The fewest jobs in a chunk.
const CHUNK_MIN: usize = 4;

/// One chunk's result: `None` when the mapping panicked (the caller redoes it in place).
type ChunkOut<R> = Option<Vec<R>>;

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(PoisonError::into_inner)
}

/// One `map_ordered` call, shared with the workers.
struct Batch<J, R> {
    /// The jobs' start; read only through a claimed chunk (see the safety note on `work`).
    jobs: *const J,
    len: usize,
    chunk: usize,
    chunks: usize,
    map: fn(&J) -> R,
    next: AtomicUsize,
    /// Chunks finished, and the results by chunk.
    done: Mutex<(usize, Vec<ChunkOut<R>>)>,
    all_done: Condvar,
}

// The raw pointer is only dereferenced under the claim protocol of `work`; the jobs are `Sync`
// and the results `Send`.
unsafe impl<J: Sync, R: Send> Send for Batch<J, R> {}
unsafe impl<J: Sync, R: Send> Sync for Batch<J, R> {}

impl<J, R> Batch<J, R> {
    /// Claim and map chunks until none is left.
    fn work(&self) {
        loop {
            let c = self.next.fetch_add(1, Ordering::AcqRel);
            if c >= self.chunks {
                return;
            }
            let lo = c * self.chunk;
            let hi = (lo + self.chunk).min(self.len);
            // SAFETY: chunk `c` is claimed by exactly one thread, `lo..hi` lies inside the
            // caller's slice, and `map_ordered` does not return (so the slice stays alive and
            // unmoved) until every chunk has been counted done - which happens after this
            // slice's last use. A worker that arrives late finds `next >= chunks` and returns
            // above without touching `jobs`.
            let part = unsafe { std::slice::from_raw_parts(self.jobs.add(lo), hi - lo) };
            let map = self.map;
            let out = catch_unwind(AssertUnwindSafe(|| {
                part.iter().map(map).collect::<Vec<R>>()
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

/// A type-erased handle a worker runs.
trait Work: Send + Sync {
    fn work(&self);
}

impl<J: Sync, R: Send> Work for Batch<J, R> {
    fn work(&self) {
        Batch::work(self);
    }
}

/// Sends a batch to a worker. The worker keeps the batch alive only until it has returned from
/// `work`; the lifetime-erasure is confined to `map_ordered`, which waits for the chunks.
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
                .name(format!("pose-{i}"))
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

/// `jobs.iter().map(map).collect()`, shared out among the pool and the calling thread. The
/// results are in the jobs' order; a chunk whose mapping panicked is mapped again in place.
pub(crate) fn map_ordered<J: Sync, R: Send>(jobs: &[J], map: fn(&J) -> R) -> Vec<R> {
    let pool = pool();
    let threads = pool.senders.len() + 1;
    if threads < 2 || jobs.len() < CHUNK_MIN * 2 {
        return jobs.iter().map(map).collect();
    }
    let chunk = jobs.len().div_ceil(threads * 4).max(CHUNK_MIN);
    let chunks = jobs.len().div_ceil(chunk);
    let batch = Arc::new(Batch {
        jobs: jobs.as_ptr(),
        len: jobs.len(),
        chunk,
        chunks,
        map,
        next: AtomicUsize::new(0),
        done: Mutex::new((0, (0..chunks).map(|_| None).collect())),
        all_done: Condvar::new(),
    });
    // SAFETY (lifetime erasure): the workers only call `work` on this batch, which reads `jobs`
    // solely through claimed chunks, and this function waits below until all chunks are done
    // before the borrowed slice can go away. The `R` and `J` types outlive the pool because
    // they are `'static`-free only through that wait; the erasure is of the pool's channel type.
    let erased: Arc<dyn Work + '_> = batch.clone();
    // SAFETY: see above - the trait object is not used after the wait, except to be dropped by a
    // late worker, and dropping it touches neither `jobs` nor the closures.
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
    let mut out = Vec::with_capacity(jobs.len());
    for (c, result) in results.into_iter().enumerate() {
        match result {
            Some(part) => out.extend(part),
            None => {
                let lo = c * chunk;
                let hi = (lo + chunk).min(jobs.len());
                if let Some(part) = jobs.get(lo..hi) {
                    out.extend(part.iter().map(map));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn matches_the_serial_map_in_order() {
        for n in [0usize, 1, 7, 8, 9, 63, 64, 1000] {
            let jobs: Vec<u64> = (0..n as u64).map(|i| i * 2654435761 % 1013).collect();
            let a = map_ordered(&jobs, |x| x * x + 1);
            let b: Vec<u64> = jobs.iter().map(|x| x * x + 1).collect();
            assert_eq!(a, b, "n = {n}");
        }
    }

    #[test]
    fn a_panicking_chunk_is_mapped_again_in_place() {
        use std::sync::atomic::AtomicBool;
        static FIRST: AtomicBool = AtomicBool::new(true);
        let jobs: Vec<u32> = (0..200).collect();
        let a = map_ordered(&jobs, |x| {
            if *x == 77 && FIRST.swap(false, Ordering::SeqCst) {
                std::panic::resume_unwind(Box::new("once"));
            }
            x + 1
        });
        let b: Vec<u32> = jobs.iter().map(|x| x + 1).collect();
        assert_eq!(a, b);
    }
}
