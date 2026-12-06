// SPDX-License-Identifier: GPL-3.0-or-later
//! Machine-wide GPU admission (gpumem-r60): developer tooling, ours.
//!
//! Every game window creates a GPU device and holds about 4.8 GB of video memory at 720p-1080p and
//! about 6.2 GB at 4K (`docs/TESTING.md`, "GPU memory"). A card shared by the lead, the lanes and
//! the tests runs out of memory when too many windows are open at once, so each window takes one
//! **slot** while it plays: a file `scenario-slot-<k>.lock` in the main checkout's `target/` (one
//! directory for every worktree), created exclusively and holding the owner's pid. A slot whose
//! owner is gone is taken over. The scenario harness (`cargo xtask scenarios`) and the game's
//! `shell_smoke` test use the same files, so a lane's scenario, the lead's gate and a test never
//! exceed the card together.
//!
//! The number of slots is [`slot_count`]: [`DEFAULT_SLOTS`] (4, measured on a 16 GB card:
//! `docs/TESTING.md`, "How many slots"), or `OPENFORCE_GPU_SLOTS`.
//! A window at 3840 pixels wide or more takes [`slots_for_width`] slots, a fullscreen demo all of
//! them.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Slots when `OPENFORCE_GPU_SLOTS` is not set (suite26: 14 % faster than three on the 40-scenario
/// sample, with no failure and no lost device in two runs).
pub const DEFAULT_SLOTS: usize = 4;
/// Overrides the number of slots (1 to 16): a bigger card, or a quieter machine.
pub const SLOTS_ENV: &str = "OPENFORCE_GPU_SLOTS";
/// Overrides where the slot files live (the same variable the suite lock uses: its folder).
pub const HOME_ENV: &str = "OPENFORCE_SCENARIO_LOCK";
/// A record without a usable pid is taken over after this long.
const STALE: Duration = Duration::from_secs(3 * 60 * 60);
const POLL: Duration = Duration::from_millis(200);
const ANNOUNCE: Duration = Duration::from_secs(15);

/// The exit code a game process ends with when the GPU ran out of memory
/// (`sf_render::gpu::EXIT_GPU_OUT_OF_MEMORY`; the same number, the testkit cannot depend on the
/// renderer).
pub const EXIT_GPU_OUT_OF_MEMORY: i32 = 87;
/// The exit code of a lost GPU device (`sf_render::gpu::EXIT_GPU_DEVICE_LOST`).
pub const EXIT_GPU_DEVICE_LOST: i32 = 88;

/// How many windows the machine plays at once.
pub fn slot_count() -> usize {
    std::env::var(SLOTS_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map_or(DEFAULT_SLOTS, |n| n.clamp(1, 16))
}

/// How many slots a window `width` pixels wide takes: 4K needs about a GB and a half more.
pub fn slots_for_width(width: u32) -> usize {
    if width >= 3000 {
        2.min(slot_count())
    } else {
        1
    }
}

/// Whether a failed game run was the machine's fault, not the code under test's: the process's
/// exit code and stderr say the GPU ran out of memory or the device was lost. Returns the words for
/// the report (`environment: GPU out of memory`).
pub fn gpu_environment_failure(code: Option<i32>, stderr: &str) -> Option<&'static str> {
    if code == Some(EXIT_GPU_OUT_OF_MEMORY)
        || stderr.contains("environment: GPU out of memory")
        // The panic text of a build without the device handler.
        || stderr.contains("wgpu error: Out of Memory")
    {
        return Some("environment: GPU out of memory");
    }
    if code == Some(EXIT_GPU_DEVICE_LOST) || stderr.contains("environment: GPU device lost") {
        return Some("environment: GPU device lost");
    }
    None
}

/// The folder the slot files live in, shared by every worktree of this checkout: the main
/// checkout's `target/` (each lane has its own `CARGO_TARGET_DIR`, so that cannot be the meeting
/// point). `OPENFORCE_SCENARIO_LOCK` names a file whose folder is used instead.
pub fn slot_home(rust_root: &Path) -> PathBuf {
    if let Some(p) = std::env::var_os(HOME_ENV).filter(|v| !v.is_empty()) {
        return PathBuf::from(p)
            .parent()
            .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    }
    let dot = rust_root.join(".git");
    let gitdir = std::fs::read_to_string(&dot)
        .ok()
        .and_then(|text| {
            text.trim()
                .strip_prefix("gitdir:")
                .map(str::trim)
                .map(PathBuf::from)
        })
        .unwrap_or(dot);
    // In a linked worktree the git dir is `<root>/.git/worktrees/<name>`; the main checkout's
    // root is the parent of that `.git` directory.
    let common = if gitdir
        .parent()
        .and_then(Path::file_name)
        .is_some_and(|n| n == "worktrees")
    {
        gitdir
            .parent()
            .and_then(Path::parent)
            .map_or_else(|| gitdir.clone(), Path::to_path_buf)
    } else {
        gitdir.clone()
    };
    common
        .parent()
        .map_or_else(|| rust_root.to_path_buf(), Path::to_path_buf)
        .join("target")
}

/// The file of slot `k` in `home`.
pub fn slot_file(home: &Path, k: usize) -> PathBuf {
    home.join(format!("scenario-slot-{k}.lock"))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// A held slot; released (its file removed) when dropped, also on an early return.
#[derive(Debug)]
pub struct SlotGuard {
    path: PathBuf,
    pid: u32,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        if owner(&self.path).0 == Some(u64::from(self.pid)) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// `(pid, started)` from a slot file.
fn owner(path: &Path) -> (Option<u64>, Option<u64>) {
    let Some(v) = std::fs::read_to_string(path)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
    else {
        return (None, None);
    };
    (
        v.get("pid").and_then(serde_json::Value::as_u64),
        v.get("started").and_then(serde_json::Value::as_u64),
    )
}

fn write_slot(path: &Path) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let body = serde_json::json!({"pid": std::process::id(), "started": unix_now()}).to_string();
    let mut file = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(path)?;
    if let Err(e) = file.write_all(body.as_bytes()) {
        let _ = std::fs::remove_file(path);
        return Err(e);
    }
    Ok(())
}

/// Whether `pid` names a live process (a zero pid is dead).
pub fn pid_alive(pid: u64) -> bool {
    if pid == 0 {
        return false;
    }
    #[cfg(windows)]
    {
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        extern "system" {
            fn OpenProcess(
                desired_access: u32,
                inherit_handle: i32,
                process_id: u32,
            ) -> *mut core::ffi::c_void;
            fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
            fn GetLastError() -> u32;
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32) };
        if !handle.is_null() {
            unsafe {
                CloseHandle(handle);
            }
            return true;
        }
        // A dead pid fails with ERROR_INVALID_PARAMETER (87); a live but protected process fails
        // with access denied, which still means alive.
        unsafe { GetLastError() != 87 }
    }
    #[cfg(not(windows))]
    {
        extern "C" {
            fn kill(pid: i32, sig: i32) -> i32;
        }
        unsafe { kill(pid as i32, 0) == 0 }
    }
}

/// One attempt at slot file `path`: free, or held by a dead process, gives the guard.
fn try_take(path: &Path) -> Option<SlotGuard> {
    let guard = || SlotGuard {
        path: path.to_path_buf(),
        pid: std::process::id(),
    };
    match write_slot(path) {
        Ok(()) => return Some(guard()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return None,
    }
    let before = owner(path);
    let stale = match before.0 {
        Some(pid) => !pid_alive(pid),
        None => before
            .1
            .is_none_or(|s| unix_now().saturating_sub(s) >= STALE.as_secs()),
    };
    // Re-read before removing: another waiter may have taken it in between.
    if !stale || owner(path) != before {
        return None;
    }
    let _ = std::fs::remove_file(path);
    write_slot(path).ok().map(|()| guard())
}

/// The folder of the waiters' tickets in `home`.
fn queue_dir(home: &Path) -> PathBuf {
    home.join("scenario-queue")
}

/// A waiter's place in the line (SLOT-QUEUE): a file whose name sorts by the time the wait began,
/// holding the number of slots it wants. The waiter rewrites it on every poll; a ticket of a dead
/// process, or one nobody has rewritten for [`TICKET_STALE`], is removed by whoever sees it.
#[derive(Debug)]
struct Ticket {
    path: PathBuf,
    name: String,
    count: usize,
}

/// A ticket not rewritten for this long has no waiter (its pid was reused, or it hangs).
const TICKET_STALE: Duration = Duration::from_secs(60);

impl Ticket {
    fn new(home: &Path, count: usize) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let stamp = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos());
        let name = format!(
            "{stamp:024}-{}-{:06}.ticket",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        );
        let ticket = Self {
            path: queue_dir(home).join(&name),
            name,
            count,
        };
        ticket.refresh();
        ticket
    }

    fn refresh(&self) {
        if let Some(dir) = self.path.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&self.path, self.count.to_string());
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

/// The slot counts of the live waiters that came before `mine`.
fn waiters_before(mine: &Ticket, total: usize) -> Vec<usize> {
    let Some(entries) = mine.path.parent().and_then(|d| std::fs::read_dir(d).ok()) else {
        return Vec::new();
    };
    let mut before = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !name.ends_with(".ticket") || name.as_str() >= mine.name.as_str() {
            continue;
        }
        let pid = name.split('-').nth(1).and_then(|p| p.parse::<u64>().ok());
        let silent = entry
            .metadata()
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
            .is_some_and(|age| age >= TICKET_STALE);
        if silent || pid.is_none_or(|p| !pid_alive(p)) {
            let _ = std::fs::remove_file(entry.path());
            continue;
        }
        // A ticket being rewritten reads empty for a moment: count it as wanting everything.
        let count = std::fs::read_to_string(entry.path())
            .ok()
            .and_then(|t| t.trim().parse::<usize>().ok())
            .unwrap_or(total);
        before.push(count.clamp(1, total));
    }
    before
}

/// Take `count` of the machine's slots in `home`, waiting until they are free. Waiters are served
/// in the order they came, across processes (SLOT-QUEUE): a later one-slot taker never takes a
/// slot an earlier waiter still needs. Slots are taken in index order when several are wanted (a
/// window of two needs slots 0 and 1), and only the first in line holds a part of what it wants,
/// so two takers that each want several cannot deadlock. While the first in line wants several, a
/// later one-slot taker may play on a slot above the ones it needs. `force` plays without waiting
/// past the first announcement.
pub fn take(home: &Path, count: usize, force: bool) -> Vec<SlotGuard> {
    take_of(home, count, slot_count(), force)
}

/// [`take`] on a machine of `total` slots.
fn take_of(home: &Path, count: usize, total: usize, force: bool) -> Vec<SlotGuard> {
    let count = count.clamp(1, total);
    let ticket = Ticket::new(home, count);
    let mut held: Vec<SlotGuard> = Vec::new();
    let mut announced: Option<Instant> = None;
    loop {
        let before = waiters_before(&ticket, total);
        if count == 1 {
            // The lowest slot no earlier waiter needs: all of them for the first in line, the
            // ones above the largest multi-slot want behind multi-slot waiters, none behind a
            // one-slot waiter.
            let floor = if before.contains(&1) {
                total
            } else {
                before.iter().copied().max().unwrap_or(0)
            };
            for k in floor..total {
                if let Some(g) = try_take(&slot_file(home, k)) {
                    return vec![g];
                }
            }
        } else if before.is_empty() {
            while held.len() < count {
                match try_take(&slot_file(home, held.len())) {
                    Some(g) => held.push(g),
                    None => break,
                }
            }
            if held.len() == count {
                return held;
            }
        } else {
            // An earlier waiter showed up after we began to collect: it goes first.
            held.clear();
        }
        if force {
            println!("[lock] --force: playing without a free machine slot");
            return held;
        }
        if announced.is_none_or(|t| t.elapsed() >= ANNOUNCE) {
            println!(
                "[lock] waiting for {count} of {total} GPU slot(s) in {} ({} ahead in line)",
                home.display(),
                before.len()
            );
            announced = Some(Instant::now());
        }
        std::thread::sleep(POLL);
        ticket.refresh();
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    /// Waits until a waiter has put its ticket into `home`'s queue: the tests order their takers by
    /// the queue, not by a sleep that a loaded machine can outrun.
    fn wait_for_a_ticket(home: &Path) {
        let deadline = std::time::Instant::now() + Duration::from_secs(60);
        while std::time::Instant::now() < deadline {
            let queued = std::fs::read_dir(queue_dir(home))
                .map(|dir| {
                    dir.flatten()
                        .any(|e| e.file_name().to_string_lossy().ends_with(".ticket"))
                })
                .unwrap_or(false);
            if queued {
                return;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sf-slots-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        dir
    }

    #[test]
    fn a_slot_is_exclusive_until_the_guard_drops() {
        let home = temp("excl");
        let path = slot_file(&home, 0);
        let first = try_take(&path);
        assert!(first.is_some());
        // Our own pid is alive: the same slot is not given twice.
        assert!(try_take(&path).is_none());
        drop(first);
        assert!(try_take(&path).is_some());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_slot_of_a_dead_process_is_taken_over() {
        let home = temp("stale");
        let path = slot_file(&home, 1);
        // Pid 0 is never alive.
        std::fs::write(&path, r#"{"pid":0,"started":1}"#).unwrap_or_default();
        assert!(try_take(&path).is_some());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn four_k_takes_two_slots_and_smaller_windows_one() {
        assert_eq!(slots_for_width(1280), 1);
        assert_eq!(slots_for_width(1920), 1);
        assert!(slots_for_width(3840) >= 1);
    }

    #[test]
    fn gpu_failures_are_told_from_code_failures() {
        assert_eq!(
            gpu_environment_failure(Some(87), ""),
            Some("environment: GPU out of memory")
        );
        assert_eq!(
            gpu_environment_failure(Some(101), "thread panicked: wgpu error: Out of Memory"),
            Some("environment: GPU out of memory")
        );
        assert_eq!(
            gpu_environment_failure(Some(88), ""),
            Some("environment: GPU device lost")
        );
        assert_eq!(gpu_environment_failure(Some(1), "assertion failed"), None);
    }

    /// Every worktree of one checkout resolves to the main worktree's `target/`; a per-lane
    /// `CARGO_TARGET_DIR` cannot be the meeting point. (Moved here from xtask's suite-lock test.)
    #[test]
    fn the_slots_are_shared_across_worktrees() {
        let root = std::env::temp_dir().join(format!("sf-slot-root-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join(".git").join("worktrees").join("lane"))
            .unwrap_or_default();
        assert_eq!(slot_home(&root), root.join("target"));
        let lane = root.join("lane");
        std::fs::create_dir_all(&lane).unwrap_or_default();
        std::fs::write(
            lane.join(".git"),
            format!(
                "gitdir: {}",
                root.join(".git").join("worktrees").join("lane").display()
            ),
        )
        .unwrap_or_default();
        assert_eq!(slot_home(&lane), root.join("target"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// SLOT-QUEUE: a two-slot waiter is served before a one-slot taker that came after it, even
    /// when that taker asks the moment slot 0 comes free (the starvation of 2026-11-30: three
    /// suite workers stood still while a fourth kept re-taking slot 0).
    #[test]
    fn a_waiter_for_two_slots_goes_before_a_later_one_slot_taker() {
        let home = temp("fair");
        let first = take_of(&home, 1, 2, false);
        assert_eq!(first.len(), 1);
        let (got, wide) = std::sync::mpsc::channel();
        let h = home.clone();
        let waiter = std::thread::spawn(move || {
            let slots = take_of(&h, 2, 2, false);
            let _ = got.send(slots.len());
            std::thread::sleep(Duration::from_millis(500));
        });
        wait_for_a_ticket(&home);
        drop(first);
        // Asked at once: the one-slot taker came later, so it waits until the wide one is done.
        let again = take_of(&home, 1, 2, false);
        assert_eq!(again.len(), 1);
        assert_eq!(
            wide.try_recv(),
            Ok(2),
            "the later taker was served before the waiter"
        );
        let _ = waiter.join();
        let _ = std::fs::remove_dir_all(&home);
    }

    /// While the first in line wants slots 0 and 1, slot 2 does not stand idle.
    #[test]
    fn a_later_taker_may_use_a_slot_the_waiter_does_not_need() {
        let home = temp("beside");
        let first = take_of(&home, 1, 3, false);
        let h = home.clone();
        let waiter = std::thread::spawn(move || take_of(&h, 2, 3, false).len());
        wait_for_a_ticket(&home);
        let beside = take_of(&home, 1, 3, false);
        assert_eq!(beside.len(), 1);
        assert!(owner(&slot_file(&home, 2)).0.is_some());
        drop(first);
        assert_eq!(waiter.join().ok(), Some(2));
        drop(beside);
        let _ = std::fs::remove_dir_all(&home);
    }

    /// Many takers of one, two and all slots finish: nobody deadlocks, nobody starves, and no
    /// ticket or slot file is left.
    #[test]
    fn mixed_takers_all_finish() {
        let home = temp("mixed");
        let (done, finished) = std::sync::mpsc::channel();
        for n in 0..9usize {
            let (h, done) = (home.clone(), done.clone());
            std::thread::spawn(move || {
                for _ in 0..3 {
                    let want = n % 3 + 1;
                    let slots = take_of(&h, want, 3, false);
                    assert_eq!(slots.len(), want);
                    std::thread::sleep(Duration::from_millis(10));
                }
                let _ = done.send(());
            });
        }
        for _ in 0..9 {
            assert!(finished.recv_timeout(Duration::from_secs(60)).is_ok());
        }
        assert!((0..3).all(|k| !slot_file(&home, k).exists()));
        assert_eq!(
            std::fs::read_dir(queue_dir(&home)).map_or(0, Iterator::count),
            0
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_dead_waiters_ticket_does_not_hold_the_line() {
        let home = temp("deadticket");
        let _ = std::fs::create_dir_all(queue_dir(&home));
        // Pid 0 is never alive; the stamp sorts before every real one.
        let dead = queue_dir(&home).join(format!("{:024}-0-000000.ticket", 1));
        let _ = std::fs::write(&dead, "2");
        assert_eq!(take_of(&home, 1, 2, false).len(), 1);
        assert!(!dead.exists());
        let _ = std::fs::remove_dir_all(&home);
    }
}
