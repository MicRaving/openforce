// SPDX-License-Identifier: GPL-3.0-or-later
//! Where a texture's bytes come from, read ahead of the build (PERF-01, perf-r44).
//!
//! A map's textures are independent files, and the curated folder ships them as zstd KTX2: the
//! bytes are not in RAM until they are read and inflated, and the scene build used to do both
//! one file at a time, inside the object and figure loops (Greyfell: 2.3 GiB of HD textures,
//! 4.6-5.0 s of `decode`; PERF-01-VRAM-4). This module reads a list of names **ahead of the
//! build**, on several threads, and hands the results back in the list's order, so
//!
//! * the build's own texture loads find their bytes already here ([`TextureSource::take`]) and
//!   pay neither the read nor the inflate,
//! * the work is bounded: at most [`DEFAULT_THREADS`] files are in flight and the bytes waiting
//!   for the build are capped at [`DEFAULT_BUDGET`] (the build consumes them as it goes, so the
//!   cap is a ceiling on the look-ahead, not on the map),
//! * the order is the list's: a texture that arrives early waits for the ones before it, so
//!   nothing the build does depends on which thread finished first.
//!
//! What a source is, is a function of a name: the curated folder's KTX2 file
//! ([`crate::curated`]) or the install's own file through the virtual file system
//! ([`crate::art::Art`]). A different container (a packed archive, `pack-r44`) plugs in by
//! answering the same name -> bytes question; nothing here knows a file system.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex};

/// How many files are read at once when `OPENFORCE_TEXTURE_THREADS` is not set.
pub const DEFAULT_THREADS: usize = 8;

/// The bytes a prefetch keeps waiting for the build when `OPENFORCE_TEXTURE_BUDGET_MIB` is not
/// set. The build takes a texture (and its bytes) as soon as it asks for it, so this bounds the
/// look-ahead only; a map larger than it is read in as many waves as it needs.
pub const DEFAULT_BUDGET: usize = 256 << 20;

/// The environment switch that turns the read-ahead off (the A/B switch the measurements use).
pub const DISABLE_ENV: &str = "OPENFORCE_NO_TEXTURE_PREFETCH";

/// The threads the environment asks for, bounded to `1..=32`; [`DEFAULT_THREADS`] when unset.
pub fn threads_from_env() -> usize {
    std::env::var("OPENFORCE_TEXTURE_THREADS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .unwrap_or(DEFAULT_THREADS)
        .clamp(1, 32)
}

/// The budget the environment asks for, in bytes; [`DEFAULT_BUDGET`] when unset.
pub fn budget_from_env() -> usize {
    std::env::var("OPENFORCE_TEXTURE_BUDGET_MIB")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map(|mib| mib.saturating_mul(1 << 20))
        .unwrap_or(DEFAULT_BUDGET)
}

/// What a source read for one name.
#[derive(Debug, PartialEq, Eq)]
pub enum Fetched {
    /// The file's bytes as stored (the build parses them).
    Raw(Vec<u8>),
    /// A curated KTX2 file already inflated into the GPU's blocks: the reader paid the zstd
    /// inflate, so the build thread pays none.
    Blocks(sf_image::BlockImage),
}

impl Fetched {
    /// The bytes this holds in RAM (what the budget counts).
    pub fn len(&self) -> usize {
        match self {
            Fetched::Raw(bytes) => bytes.len(),
            Fetched::Blocks(blocks) => blocks.bytes(),
        }
    }

    /// Whether it holds nothing.
    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

impl From<Vec<u8>> for Fetched {
    fn from(bytes: Vec<u8>) -> Fetched {
        Fetched::Raw(bytes)
    }
}

/// What a source answered for one name: what it read, or why there is nothing.
pub type Answer = Result<Fetched, String>;

/// The bytes of the names a build asked for, read ahead of it.
///
/// One slot per distinct name, in the list's order. The readers run beside the build (on their
/// own threads), so a slot is claimed by whoever reaches it first: a reader marks it `Reading`,
/// a build that gets there before any reader marks it `Gone` and reads the file itself, and a
/// build that finds it `Reading` waits for the reader (never reads it twice).
#[derive(Default)]
pub struct Prefetched {
    slots: Mutex<Vec<Slot>>,
    /// Woken when a slot is filled (a waiter), taken (a reader that was over its budget), wanted
    /// (the same reader) or the table is cancelled.
    ready: Condvar,
    /// Bytes filled but not yet taken.
    waiting: AtomicUsize,
    /// Set by [`Prefetched::cancel`]: the readers stop and drop what they hold.
    cancelled: AtomicBool,
    /// The name -> slot table, built once by [`Prefetched::new`].
    index: HashMap<String, usize>,
    budget: usize,
}

struct Slot {
    name: String,
    state: State,
    /// The build is waiting for this slot: its reader must not wait for budget any more (the
    /// budget is drained by the build taking, and the build is blocked on this very slot).
    wanted: bool,
}

enum State {
    /// Not claimed yet.
    Empty,
    /// A reader has it in flight.
    Reading,
    /// Read, waiting for the build.
    Ready(Answer),
    /// Taken by the build (or claimed by it before any reader got there).
    Gone,
}

impl std::fmt::Debug for Prefetched {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let slots = self.slots.lock().map(|s| s.len()).unwrap_or(0);
        f.debug_struct("Prefetched")
            .field("slots", &slots)
            .field("waiting", &self.waiting.load(Ordering::Relaxed))
            .finish()
    }
}

impl Prefetched {
    /// The slots for `names` (duplicates folded, first occurrence keeps the place), nothing read
    /// yet.
    pub fn new(names: Vec<String>, budget: usize) -> Prefetched {
        let mut index: HashMap<String, usize> = HashMap::with_capacity(names.len());
        let mut slots: Vec<Slot> = Vec::with_capacity(names.len());
        for name in names {
            if index.contains_key(&name) {
                continue;
            }
            index.insert(name.clone(), slots.len());
            slots.push(Slot {
                name,
                state: State::Empty,
                wanted: false,
            });
        }
        Prefetched {
            slots: Mutex::new(slots),
            ready: Condvar::new(),
            waiting: AtomicUsize::new(0),
            cancelled: AtomicBool::new(false),
            index,
            budget,
        }
    }

    /// How many names are held.
    pub fn len(&self) -> usize {
        self.index.len()
    }

    /// Whether nothing is held.
    pub fn is_empty(&self) -> bool {
        self.index.is_empty()
    }

    /// The names, in slot order.
    pub fn names(&self) -> Vec<String> {
        self.slots
            .lock()
            .map(|s| s.iter().map(|slot| slot.name.clone()).collect())
            .unwrap_or_default()
    }

    /// Stop the readers and drop every byte held. A later [`Prefetched::take`] answers `None`
    /// (the build reads the file itself).
    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        let mut slots = self.slots.lock().unwrap_or_else(|p| p.into_inner());
        for slot in slots.iter_mut() {
            if matches!(slot.state, State::Ready(_)) {
                slot.state = State::Gone;
            }
        }
        self.waiting.store(0, Ordering::Release);
        drop(slots);
        self.ready.notify_all();
    }

    /// Read every name with `read`, on up to `threads` threads, until each slot is read, claimed
    /// by the build or the table is cancelled. Blocks until then; the build runs beside it and
    /// takes as it goes (that is what drains the budget).
    ///
    /// `read` must answer the same bytes for the same name on any thread: it is the source's
    /// own lookup, and the build's fallback uses it too.
    pub fn fill<F>(&self, threads: usize, read: F)
    where
        F: Fn(&str) -> Answer + Sync,
    {
        let threads = threads.clamp(1, 32);
        let total = self.len();
        if total == 0 {
            return;
        }
        let next = AtomicUsize::new(0);
        let work = |at: usize| {
            // Claim the slot, unless the build already did.
            let Some(name) = ({
                let mut slots = self.slots.lock().unwrap_or_else(|p| p.into_inner());
                slots
                    .get_mut(at)
                    .filter(|s| matches!(s.state, State::Empty))
                    .map(|s| {
                        s.state = State::Reading;
                        s.name.clone()
                    })
            }) else {
                return;
            };
            let answer = read(&name);
            let size = answer.as_ref().map(|b| b.len()).unwrap_or(0);
            // The budget: a reader that would push the waiting bytes over it waits for the
            // build to take some, unless the build is waiting for this very slot. An answer at
            // least as large as the whole budget is let through at once.
            let mut guard = self.slots.lock().unwrap_or_else(|p| p.into_inner());
            if size < self.budget {
                while !self.cancelled.load(Ordering::Acquire)
                    && self.waiting.load(Ordering::Acquire).saturating_add(size) > self.budget
                    && !guard.get(at).is_some_and(|s| s.wanted)
                {
                    guard = self.ready.wait(guard).unwrap_or_else(|p| p.into_inner());
                }
            }
            if self.cancelled.load(Ordering::Acquire) {
                drop(guard);
                self.ready.notify_all();
                return;
            }
            if let Some(slot) = guard.get_mut(at) {
                slot.state = State::Ready(answer);
                self.waiting.fetch_add(size, Ordering::AcqRel);
            }
            drop(guard);
            self.ready.notify_all();
        };
        std::thread::scope(|scope| {
            for _ in 0..threads {
                scope.spawn(|| loop {
                    let at = next.fetch_add(1, Ordering::Relaxed);
                    if at >= total || self.cancelled.load(Ordering::Acquire) {
                        break;
                    }
                    work(at);
                });
            }
        });
    }

    /// The bytes of `name` if they were read ahead: the source's answer, taken out of the
    /// table (a second ask falls back to the source). Waits for a reader that has the file in
    /// flight. `None` when the name was not listed, was not reached yet (it is the build's to
    /// read, and no reader will) or the table was cancelled.
    pub fn take(&self, name: &str) -> Option<Answer> {
        let at = *self.index.get(name)?;
        let mut slots = self.slots.lock().unwrap_or_else(|p| p.into_inner());
        loop {
            let slot = slots.get_mut(at)?;
            match std::mem::replace(&mut slot.state, State::Gone) {
                State::Ready(answer) => {
                    let size = answer.as_ref().map(|b| b.len()).unwrap_or(0);
                    self.waiting.fetch_sub(size, Ordering::AcqRel);
                    drop(slots);
                    self.ready.notify_all();
                    return Some(answer);
                }
                State::Reading => {
                    if self.cancelled.load(Ordering::Acquire) {
                        return None;
                    }
                    slot.state = State::Reading;
                    slot.wanted = true;
                    self.ready.notify_all();
                    slots = self.ready.wait(slots).unwrap_or_else(|p| p.into_inner());
                }
                // Empty: now claimed by the build, no reader will read it. Gone: taken before.
                State::Empty | State::Gone => return None,
            }
        }
    }

    /// The bytes of `name` when a reader has them **now**: never waits, and a slot a reader has
    /// in flight or no reader reached yet answers `None` (the caller reads the file itself).
    /// The streaming upload reads through this (PERF-01-RAM).
    pub fn take_if_ready(&self, name: &str) -> Option<Answer> {
        let at = *self.index.get(name)?;
        let mut slots = self.slots.lock().unwrap_or_else(|p| p.into_inner());
        let slot = slots.get_mut(at)?;
        let State::Ready(_) = slot.state else {
            return None;
        };
        let State::Ready(answer) = std::mem::replace(&mut slot.state, State::Gone) else {
            return None;
        };
        let size = answer.as_ref().map(|b| b.len()).unwrap_or(0);
        self.waiting.fetch_sub(size, Ordering::AcqRel);
        drop(slots);
        self.ready.notify_all();
        Some(answer)
    }

    /// Whether `name` is listed (whether or not its bytes were read).
    pub fn contains(&self, name: &str) -> bool {
        self.index.contains_key(name)
    }

    /// The bytes filled and not yet taken.
    pub fn waiting_bytes(&self) -> usize {
        self.waiting.load(Ordering::Acquire)
    }
}

/// The prefetch of a build: the table, and whether it was asked for.
pub type Shared = Arc<Prefetched>;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn names(n: usize) -> Vec<String> {
        (0..n).map(|i| format!("t{i}")).collect()
    }

    #[test]
    fn every_listed_name_comes_back_once_in_any_thread_count() {
        for threads in [1usize, 3, 8] {
            let table = Prefetched::new(names(40), usize::MAX);
            table.fill(threads, |name| Ok(name.as_bytes().to_vec().into()));
            assert_eq!(table.len(), 40);
            for i in 0..40 {
                let got = table.take(&format!("t{i}")).unwrap().unwrap();
                assert_eq!(got, Fetched::Raw(format!("t{i}").into_bytes()));
                assert!(table.take(&format!("t{i}")).is_none(), "taken once");
            }
            assert_eq!(table.waiting_bytes(), 0);
        }
    }

    #[test]
    fn a_duplicate_name_is_read_once_and_a_miss_keeps_its_reason() {
        let table = Prefetched::new(
            vec!["a".into(), "b".into(), "a".into(), "c".into()],
            usize::MAX,
        );
        assert_eq!(table.len(), 3);
        assert_eq!(table.names(), vec!["a", "b", "c"]);
        table.fill(2, |name| {
            if name == "b" {
                Err("absent".into())
            } else {
                Ok(vec![1u8, 2, 3].into())
            }
        });
        assert_eq!(
            table.take("a").unwrap().unwrap(),
            Fetched::Raw(vec![1, 2, 3])
        );
        assert_eq!(table.take("b").unwrap(), Err("absent".into()));
        assert!(table.take("zzz").is_none(), "not listed");
    }

    #[test]
    fn the_budget_holds_the_look_ahead_and_the_build_drains_it() {
        let table = Prefetched::new(names(8), 10);
        assert_eq!(table.waiting_bytes(), 0);
        std::thread::scope(|s| {
            s.spawn(|| table.fill(4, |_| Ok(vec![0u8; 4].into())));
            // Take as the build would; the readers must never hold more than the budget.
            for i in 0..8 {
                let _ = table.take(&format!("t{i}"));
                assert!(table.waiting_bytes() <= 10, "{}", table.waiting_bytes());
            }
        });
        assert_eq!(table.waiting_bytes(), 0);
    }

    /// The load stall of perf-r44: more bytes than the budget, a build that takes from the far
    /// end first. Every reader of a slot the build waits for must be let through.
    #[test]
    fn a_build_that_takes_out_of_order_never_deadlocks_on_the_budget() {
        let table = Prefetched::new(names(40), 10);
        std::thread::scope(|s| {
            s.spawn(|| {
                table.fill(4, |name| {
                    std::thread::sleep(std::time::Duration::from_millis(1));
                    Ok(name.as_bytes().repeat(2).into())
                })
            });
            for i in (0..40).rev() {
                let name = format!("t{i}");
                if let Some(got) = table.take(&name) {
                    assert_eq!(got.unwrap(), Fetched::Raw(name.as_bytes().repeat(2)));
                }
            }
        });
    }

    /// Bytes the build never takes must not hold the readers for ever: cancelling frees them.
    #[test]
    fn cancelling_releases_blocked_readers_and_drops_the_bytes() {
        let table = Prefetched::new(names(6), 4);
        std::thread::scope(|s| {
            let reader = s.spawn(|| table.fill(2, |_| Ok(vec![1u8; 3].into())));
            std::thread::sleep(std::time::Duration::from_millis(100));
            assert!(table.waiting_bytes() <= 4);
            table.cancel();
            reader.join().unwrap();
        });
        assert_eq!(table.waiting_bytes(), 0);
        assert!(table.take("t0").is_none());
    }

    /// A build ahead of the readers claims the slot; the reader then leaves it alone.
    #[test]
    fn a_slot_the_build_claimed_is_not_read_again() {
        let table = Prefetched::new(names(2), usize::MAX);
        assert!(table.take("t1").is_none(), "unread: the build's to read");
        let reads = AtomicUsize::new(0);
        table.fill(1, |name| {
            reads.fetch_add(1, Ordering::Relaxed);
            Ok(name.as_bytes().to_vec().into())
        });
        assert_eq!(reads.load(Ordering::Relaxed), 1);
        assert!(table.take("t1").is_none());
        assert!(table.take("t0").is_some());
    }

    #[test]
    fn an_answer_larger_than_the_budget_is_still_delivered() {
        let table = Prefetched::new(vec!["big".into()], 4);
        table.fill(1, |_| Ok(vec![9u8; 64].into()));
        assert_eq!(table.take("big").unwrap().unwrap().len(), 64);
        assert_eq!(table.waiting_bytes(), 0);
    }

    #[test]
    fn a_name_the_build_never_asks_for_is_still_read_and_kept() {
        let table = Prefetched::new(names(3), usize::MAX);
        table.fill(2, |name| Ok(name.as_bytes().to_vec().into()));
        assert_eq!(table.waiting_bytes(), 3 * 2);
        assert!(table.contains("t2"));
    }
}
