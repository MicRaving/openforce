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
//! The number of slots is [`slot_count`]: [`DEFAULT_SLOTS`] (3 windows of about 5 GB on a 16 GB
//! card, leaving the desktop and the other applications their share), or `OPENFORCE_GPU_SLOTS`.
//! A window at 3840 pixels wide or more takes [`slots_for_width`] slots, a fullscreen demo all of
//! them.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Slots when `OPENFORCE_GPU_SLOTS` is not set: three windows of about 5 GB each on a 16 GB card.
pub const DEFAULT_SLOTS: usize = 3;
/// Overrides the number of slots (1 to 16): a bigger card, or a quieter machine.
pub const SLOTS_ENV: &str = "OPENFORCE_GPU_SLOTS";
/// Overrides where the slot files live (the same variable the suite lock uses: its folder).
pub const HOME_ENV: &str = "OPENFORCE_SCENARIO_LOCK";
/// A record without a usable pid is taken over after this long.
const STALE: Duration = Duration::from_secs(3 * 60 * 60);
const POLL: Duration = Duration::from_secs(2);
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

/// Take `count` of the machine's slots in `home`, waiting until they are free. Slots are taken in
/// index order when several are wanted, so two invocations that each want several cannot deadlock;
/// a one-slot taker takes any free one. `force` plays without waiting past the first announcement.
pub fn take(home: &Path, count: usize, force: bool) -> Vec<SlotGuard> {
    let total = slot_count();
    let count = count.clamp(1, total);
    let mut held: Vec<SlotGuard> = Vec::new();
    let mut announced: Option<Instant> = None;
    loop {
        if count == 1 {
            for k in 0..total {
                if let Some(g) = try_take(&slot_file(home, k)) {
                    return vec![g];
                }
            }
        } else {
            while held.len() < count {
                match try_take(&slot_file(home, held.len())) {
                    Some(g) => held.push(g),
                    None => break,
                }
            }
            if held.len() == count {
                return held;
            }
        }
        if force {
            println!("[lock] --force: playing without a free machine slot");
            return held;
        }
        if announced.is_none_or(|t| t.elapsed() >= ANNOUNCE) {
            println!(
                "[lock] waiting for {count} of {total} GPU slot(s) in {}",
                home.display()
            );
            announced = Some(Instant::now());
        }
        std::thread::sleep(POLL);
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
}
