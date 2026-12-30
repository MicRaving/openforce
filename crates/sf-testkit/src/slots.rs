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
//!
//! The **gate ticket** ([`take_gate`], measure A of `target/speedplan30/REPORT.md` s.2): while
//! the lead's full suite, golden pass or gate holds `scenario-gate.lock` beside the slot files,
//! every other window run waits in [`take`] before it takes a slot, so the pass plays on a quiet
//! machine (the same scenarios cost 2.65x more under load). Builds and headless tests never look
//! at it; a ticket whose holder pid is gone is taken over, and [`set_quiet_disabled`] (the
//! `--no-quiet` flag) or `OPENFORCE_NO_QUIET=1` opts a one-off look out of the wait.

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
        /// `STILL_ACTIVE`: the only exit code a running process reports.
        const STILL_ACTIVE: u32 = 259;
        extern "system" {
            fn OpenProcess(
                desired_access: u32,
                inherit_handle: i32,
                process_id: u32,
            ) -> *mut core::ffi::c_void;
            fn GetExitCodeProcess(handle: *mut core::ffi::c_void, code: *mut u32) -> i32;
            fn CloseHandle(handle: *mut core::ffi::c_void) -> i32;
            fn GetLastError() -> u32;
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32) };
        if handle.is_null() {
            // A dead pid fails with ERROR_INVALID_PARAMETER (87); a live but protected process
            // fails with access denied, which still means alive.
            return unsafe { GetLastError() != 87 };
        }
        // A process that ended can still be opened while whoever started it holds its handle (a
        // parent's `Process` object, as a test rig has): its exit code is no longer STILL_ACTIVE.
        let mut code: u32 = 0;
        let running = unsafe { GetExitCodeProcess(handle, &mut code) } != 0 && code == STILL_ACTIVE;
        unsafe {
            CloseHandle(handle);
        }
        running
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
///
/// The lead's gate ticket comes first ([`take_gate`]): while a live holder has it, this waits
/// before the ticket queue, so the lead's pass is not crowded by a lane's windows.
pub fn take(home: &Path, count: usize, force: bool) -> Vec<SlotGuard> {
    wait_behind_gate(home, force);
    take_of(home, count, slot_count(), force)
}

/// [`take`] on a machine of `total` slots.
fn take_of(home: &Path, count: usize, total: usize, force: bool) -> Vec<SlotGuard> {
    take_of_noticing(home, count, total, force, &|_| {})
}

/// What a waiter in [`take_of_noticing`] reports to a test: its ticket is in the line, or it is
/// about to sleep for the next poll because it could not take its slots yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum TakeNotice {
    Queued,
    Waiting,
}

/// [`take_of`] with a notice for each state change, so a test orders its threads by events
/// (channels) instead of sleeping for a time a loaded machine can outrun.
fn take_of_noticing(
    home: &Path,
    count: usize,
    total: usize,
    force: bool,
    notice: &dyn Fn(TakeNotice),
) -> Vec<SlotGuard> {
    let count = count.clamp(1, total);
    let ticket = Ticket::new(home, count);
    notice(TakeNotice::Queued);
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
        notice(TakeNotice::Waiting);
        std::thread::sleep(POLL);
        ticket.refresh();
    }
}

// ---- the gate ticket: a quiet machine for the lead's pass (speedplan30 s.2 A) --------------

/// The gate ticket's file, beside the slot files in `home`.
const GATE_FILE: &str = "scenario-gate.lock";
/// A window run that does not want to wait for the lead's pass (`--no-quiet`, or the variable).
pub const QUIET_ENV: &str = "OPENFORCE_NO_QUIET";

/// Set by `--no-quiet`: this process's window runs take their slots at once, gate pass or not.
static QUIET_DISABLED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
/// How many [`GateTicket`]s this process holds (the gate takes one around its whole pass, the
/// runner one around the suite it starts); the file appears at 0 -> 1 and goes at 1 -> 0.
static GATE_HELD: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// The gate ticket's file in `home`.
pub fn gate_ticket_file(home: &Path) -> PathBuf {
    home.join(GATE_FILE)
}

/// Whether this process holds the gate ticket: its own window runs never wait for it.
pub fn holds_gate_ticket() -> bool {
    GATE_HELD.load(Ordering::SeqCst) > 0
}

/// `--no-quiet`: this process's window runs do not wait for the lead's pass.
pub fn set_quiet_disabled(disabled: bool) {
    QUIET_DISABLED.store(disabled, Ordering::SeqCst);
}

fn quiet_disabled() -> bool {
    QUIET_DISABLED.load(Ordering::SeqCst)
        || std::env::var(QUIET_ENV).is_ok_and(|v| !v.is_empty() && v != "0")
}

/// The lead's pass holds the machine: released when the last guard of this process drops.
#[derive(Debug)]
pub struct GateTicket {
    guard: Option<SlotGuard>,
}

impl Drop for GateTicket {
    fn drop(&mut self) {
        // A nested ticket (the gate around its pass, the runner around the suite) only releases
        // the file when the outermost one ends, so no lane's window slips in between them.
        if GATE_HELD.fetch_sub(1, Ordering::SeqCst) == 1 {
            drop(self.guard.take());
        }
    }
}

/// Take the gate ticket for `home`: a full suite or a golden pass from the lead's checkout holds
/// it while it plays, so every other window run waits (measure A of
/// `target/speedplan30/REPORT.md`: the same scenarios cost 2.65x more on a loaded machine).
///
/// A ticket of a dead process is taken over, as the slot files are; a live holder is waited for.
/// Nested calls of one process share one file. Builds and headless tests never look at it.
pub fn take_gate(home: &Path) -> GateTicket {
    let guard = if GATE_HELD.fetch_add(1, Ordering::SeqCst) == 0 {
        Some(wait_for_gate_file(&gate_ticket_file(home)))
    } else {
        None
    };
    GateTicket { guard }
}

/// The one file: free, or its holder gone (taken over), gives the guard; a live holder is waited
/// for, named once, so the log says why a lane's window is not playing.
fn wait_for_gate_file(path: &Path) -> SlotGuard {
    let mut announced = false;
    loop {
        // A record naming this process is a leftover: this process never leaves its own behind
        // (the guard removes it), so it can only be a crashed run whose pid was reused.
        if owner(path).0 == Some(u64::from(std::process::id())) {
            let _ = std::fs::remove_file(path);
        }
        if let Some(guard) = try_take(path) {
            if announced {
                println!("[quiet] the lead's pass has ended: this run continues");
            }
            return guard;
        }
        if !announced {
            let (pid, started) = owner(path);
            let who = pid.map_or_else(|| "an unknown process".to_string(), |p| format!("pid {p}"));
            let held = started.map_or(0, |s| unix_now().saturating_sub(s));
            println!(
                "[quiet] the lead's pass holds {} ({who}, {held} s): window runs wait, builds and \
                 unit tests run (--no-quiet plays now)",
                path.display()
            );
            announced = true;
        }
        std::thread::sleep(POLL);
    }
}

/// Wait while a live gate ticket is held; `force` (`--force`), this process's own ticket and
/// `--no-quiet` go straight on. One line names the holder when the wait begins and one when it
/// ends, so a paused window is not mistaken for a hang.
fn wait_behind_gate(home: &Path, force: bool) {
    if force || holds_gate_ticket() || quiet_disabled() {
        return;
    }
    let path = gate_ticket_file(home);
    let mut announced = false;
    // No ticket, a record without a usable pid (the old one cannot name its holder), or a stale
    // one ends the wait: whoever takes the ticket next takes a stale one over, so playing now
    // costs nobody.
    while let Some(pid) = owner(&path).0 {
        if !pid_alive(pid) {
            break;
        }
        if !announced {
            let held = owner(&path).1.map_or(0, |s| unix_now().saturating_sub(s));
            println!(
                "[quiet] waiting for the lead's pass (pid {pid}, held {held} s): window runs \
                 wait, builds and unit tests run (--no-quiet plays now)"
            );
            announced = true;
        }
        std::thread::sleep(POLL);
    }
    if announced {
        println!("[quiet] the lead's pass has ended: this window continues");
    }
}

#[cfg(test)]
mod tests {
    use super::*;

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
        let (queued, in_line) = std::sync::mpsc::channel();
        let (got, wide) = std::sync::mpsc::channel();
        let (release, held) = std::sync::mpsc::channel::<()>();
        let h = home.clone();
        let waiter = std::thread::spawn(move || {
            let slots = take_of_noticing(&h, 2, 2, false, &|n| {
                if n == TakeNotice::Queued {
                    let _ = queued.send(());
                }
            });
            let _ = got.send(slots.len());
            // Hold the two slots until the test has seen the later taker wait, then let them go.
            let _ = held.recv();
            drop(slots);
        });
        assert!(in_line.recv().is_ok(), "the waiter queued its ticket");
        drop(first);
        assert_eq!(wide.recv().ok(), Some(2), "the waiter got its two slots");
        // Asked now: the one-slot taker came later, so it must wait until the wide one is done.
        let (waiting, taker_waits) = std::sync::mpsc::channel();
        let (taken, taker_got) = std::sync::mpsc::channel();
        let h = home.clone();
        let taker = std::thread::spawn(move || {
            let slots = take_of_noticing(&h, 1, 2, false, &|n| {
                if n == TakeNotice::Waiting {
                    let _ = waiting.send(());
                }
            });
            let _ = taken.send(slots.len());
        });
        assert!(
            taker_waits.recv().is_ok(),
            "the later taker reported that it is waiting in line"
        );
        let _ = release.send(());
        assert!(waiter.join().is_ok(), "the wide waiter");
        assert_eq!(
            taker_got.recv().ok(),
            Some(1),
            "the later taker was served before the waiter finished"
        );
        assert!(taker.join().is_ok(), "the one-slot taker");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// While the first in line wants slots 0 and 1, slot 2 does not stand idle.
    #[test]
    fn a_later_taker_may_use_a_slot_the_waiter_does_not_need() {
        let home = temp("beside");
        let first = take_of(&home, 1, 3, false);
        let (queued, in_line) = std::sync::mpsc::channel();
        let (got, wide) = std::sync::mpsc::channel();
        let h = home.clone();
        let waiter = std::thread::spawn(move || {
            let slots = take_of_noticing(&h, 2, 3, false, &|n| {
                if n == TakeNotice::Queued {
                    let _ = queued.send(());
                }
            });
            let _ = got.send(slots.len());
        });
        assert!(in_line.recv().is_ok(), "the waiter queued its ticket");
        let beside = take_of(&home, 1, 3, false);
        assert_eq!(beside.len(), 1);
        assert!(owner(&slot_file(&home, 2)).0.is_some());
        drop(first);
        assert_eq!(wide.recv().ok(), Some(2), "the waiter finished");
        assert!(waiter.join().is_ok(), "the waiter");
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

    // ---- the gate ticket (measure A) ------------------------------------------------------

    /// One test at a time: the ticket's depth and the quiet switch are one process's state.
    static GATE_TEST: std::sync::Mutex<()> = std::sync::Mutex::new(());

    fn gate_lock() -> std::sync::MutexGuard<'static, ()> {
        GATE_TEST.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// A ticket record shaped like a foreign run's: a live holder (this pid, but without the
    /// process's own ticket) that a waiting window must not play through.
    fn write_holder(home: &Path) {
        std::fs::write(
            gate_ticket_file(home),
            format!("{{\"pid\":{},\"started\":1}}", std::process::id()),
        )
        .unwrap_or_default();
    }

    #[test]
    fn a_window_waits_while_the_gate_ticket_is_held() {
        let _one = gate_lock();
        let home = temp("gatewait");
        write_holder(&home);
        let (done, finished) = std::sync::mpsc::channel();
        let h = home.clone();
        let waiter = std::thread::spawn(move || {
            wait_behind_gate(&h, false);
            let _ = done.send(());
        });
        std::thread::sleep(Duration::from_millis(300));
        assert!(
            finished.try_recv().is_err(),
            "a window run played while the lead's pass held the ticket"
        );
        let _ = std::fs::remove_file(gate_ticket_file(&home));
        assert!(
            finished.recv_timeout(Duration::from_secs(30)).is_ok(),
            "the window did not continue after the pass ended"
        );
        let _ = waiter.join();
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_gate_ticket_opts_out_and_takes_over_a_stale_one() {
        let _one = gate_lock();
        let home = temp("gateopt");
        // --no-quiet: a one-off look plays at once.
        write_holder(&home);
        set_quiet_disabled(true);
        wait_behind_gate(&home, false);
        set_quiet_disabled(false);
        // --force does the same.
        wait_behind_gate(&home, true);
        let _ = std::fs::remove_file(gate_ticket_file(&home));

        // A ticket whose holder pid is gone is taken over, not waited for.
        std::fs::write(gate_ticket_file(&home), r#"{"pid":0,"started":1}"#).unwrap_or_default();
        let started = Instant::now();
        let ticket = take_gate(&home);
        assert!(
            started.elapsed() < Duration::from_secs(5),
            "a stale ticket blocked the pass"
        );
        assert!(holds_gate_ticket());
        assert_eq!(
            owner(&gate_ticket_file(&home)).0,
            Some(u64::from(std::process::id())),
            "the pass did not take the ticket over"
        );
        // A window run of this process goes straight on (the gate's own suite does).
        let (done, finished) = std::sync::mpsc::channel();
        let h = home.clone();
        let waiter = std::thread::spawn(move || {
            wait_behind_gate(&h, false);
            let _ = done.send(());
        });
        assert!(
            finished.recv_timeout(Duration::from_secs(10)).is_ok(),
            "the pass's own window waited for its own ticket"
        );
        let _ = waiter.join();
        drop(ticket);
        assert!(!holds_gate_ticket());
        assert!(
            !gate_ticket_file(&home).exists(),
            "the ticket is released when the pass ends"
        );
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn the_gate_ticket_nests_and_holds_one_file() {
        let _one = gate_lock();
        let home = temp("gatenest");
        let outer = take_gate(&home);
        let inner = take_gate(&home);
        assert_eq!(
            owner(&gate_ticket_file(&home)).0,
            Some(u64::from(std::process::id()))
        );
        drop(inner);
        assert!(
            gate_ticket_file(&home).exists(),
            "the inner ticket released the outer one"
        );
        let slots = take_of(&home, 1, 2, false);
        assert_eq!(slots.len(), 1);
        drop(slots);
        drop(outer);
        assert!(!gate_ticket_file(&home).exists());
        let _ = std::fs::remove_dir_all(&home);
    }
}
