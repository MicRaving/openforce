// SPDX-License-Identifier: GPL-3.0-or-later
//! Machine-wide build admission and the shared compile cache (`cargo xtask slot -- <command>`).
//!
//! Twelve parallel lanes compile the whole workspace in twelve `CARGO_TARGET_DIR`s at once, each
//! with its own dependency build, and the machine (6 cores, 12 hardware threads) spends its time
//! out of memory bandwidth and linkers rather than on progress. Two settings bound it, and both
//! live here so every worktree gets them from one place:
//!
//! - **Build slots.** A command run as `cargo xtask slot -- cargo test -p sf-ui` holds one of the
//!   machine's [`slot_count`] slots (three by default, `OPENFORCE_BUILD_SLOTS`) while it runs: a
//!   lock file `build-slot-<k>.lock` in the **main checkout's** `target/`, created exclusively and
//!   holding the holder's pid - the same shape as the GPU slots (`sf_testkit::slots`,
//!   `scenario-slot-<k>.lock`), because every lane has its own `CARGO_TARGET_DIR` and the main
//!   checkout's `target/` is the one folder they all share. A slot whose holder is gone is taken
//!   over, so a killed lane never blocks the machine.
//! - **The shared compile cache.** `sccache` (a prebuilt binary under the main checkout's
//!   `target/tools/sccache`) caches rustc's outputs for the whole machine, and `rust-lld` (the
//!   linker inside the rust toolchain, `.cargo/config.toml`) replaces `link.exe`. `slot` sets
//!   `RUSTC_WRAPPER`, `SCCACHE_DIR`, `SCCACHE_CACHE_SIZE` and `SCCACHE_BASEDIRS` (the tree's root:
//!   without it every lane's absolute source paths make different cache keys) for the command when
//!   they are unset; a machine without the sccache binary simply compiles without a cache (nothing
//!   requires it).
//!
//! `slot` also hands the command [`DEFAULT_JOBS`] build jobs (`CARGO_BUILD_JOBS`) when the caller
//! set none, so three slots fill twelve hardware threads instead of twelve lanes oversubscribing
//! them, and turns incremental compilation off for a **cold** target directory (no
//! `.rustc_info.json`): a fresh directory has no incremental state to reuse, and rustc's
//! incremental crates are the one thing sccache refuses to cache. See `docs/TESTING.md`, "Build
//! slots" and "The shared compile cache".

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// Slots when `OPENFORCE_BUILD_SLOTS` is not set: three builds of four jobs fill this machine.
pub const DEFAULT_SLOTS: usize = 3;
/// Overrides the number of build slots (1 to 32).
pub const SLOTS_ENV: &str = "OPENFORCE_BUILD_SLOTS";
/// Build jobs one slot gets when the caller names none: three slots of four = twelve threads.
pub const DEFAULT_JOBS: usize = 4;
/// How often a waiting invocation retries a slot.
const POLL: Duration = Duration::from_secs(2);
/// How often a waiting invocation says it is still waiting.
const ANNOUNCE: Duration = Duration::from_secs(15);
/// A record without a usable pid is taken over after this long (a cold build of the workspace
/// takes about half an hour; a crashed slot must not block the machine for ever).
const STALE: Duration = Duration::from_secs(3 * 60 * 60);
/// The cache size the shared sccache keeps on disk (the cache evicts least recently used first).
pub const CACHE_SIZE: &str = "40G";

/// How many builds the machine runs at once.
pub fn slot_count() -> usize {
    std::env::var(SLOTS_ENV)
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .map_or(DEFAULT_SLOTS, |n| n.clamp(1, 32))
}

fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

/// The file of build slot `k` in `home` (the main checkout's `target/`).
fn slot_file(home: &Path, k: usize) -> PathBuf {
    home.join(format!("build-slot-{k}.lock"))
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

fn write_slot(path: &Path, now: u64) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let body = serde_json::json!({"pid": std::process::id(), "started": now}).to_string();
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

/// A held build slot; released (its file removed, also from a Ctrl+C handler) when dropped, also
/// on an early return or a failing command.
#[derive(Debug)]
pub struct SlotGuard {
    path: PathBuf,
    pid: u32,
    /// The slot's index, for the report line (`[slot] 2 of 3`).
    index: usize,
}

impl Drop for SlotGuard {
    fn drop(&mut self) {
        if owner(&self.path).0 == Some(u64::from(self.pid)) {
            let _ = std::fs::remove_file(&self.path);
        }
        if let Some(held) = HELD.lock().ok().as_mut() {
            held.retain(|p| p != &self.path);
        }
    }
}

/// The slot files this process holds, so the console handler can remove them when Ctrl+C ends the
/// process before the guards are dropped.
static HELD: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());

#[cfg(windows)]
unsafe extern "system" fn on_console_ctrl(_code: u32) -> i32 {
    if let Ok(mut held) = HELD.lock() {
        for path in held.drain(..) {
            let _ = std::fs::remove_file(path);
        }
    }
    // Not handled: the default (process ends) still runs after this.
    0
}

/// Give Ctrl+C back the slot: the handler runs on its own thread, so it may touch the files.
#[cfg(windows)]
fn install_ctrl_handler() {
    #[link(name = "kernel32")]
    extern "system" {
        fn SetConsoleCtrlHandler(
            handler: Option<unsafe extern "system" fn(u32) -> i32>,
            add: i32,
        ) -> i32;
    }
    unsafe {
        SetConsoleCtrlHandler(Some(on_console_ctrl), 1);
    }
}

#[cfg(not(windows))]
fn install_ctrl_handler() {}

/// One attempt at slot `path`: free, or held by a dead process, gives the guard.
fn try_take(path: &Path, index: usize, now: u64) -> Option<SlotGuard> {
    let guard = || SlotGuard {
        path: path.to_path_buf(),
        pid: std::process::id(),
        index,
    };
    match write_slot(path, now) {
        Ok(()) => return Some(guard()),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(_) => return None,
    }
    let before = owner(path);
    let stale = match before.0 {
        Some(pid) => !super::scenarios::pid_alive(pid),
        // A record without a usable pid falls back to the age rule.
        None => before
            .1
            .is_none_or(|s| now.saturating_sub(s) >= STALE.as_secs()),
    };
    // Re-read before removing: another waiter may have taken it in between.
    if !stale || owner(path) != before {
        return None;
    }
    println!(
        "[slot] taking the stale slot {} (holder pid is gone)",
        path.display()
    );
    let _ = std::fs::remove_file(path);
    write_slot(path, now).ok().map(|()| guard())
}

/// Take one of the machine's `count` slots in `home`, waiting until one is free, and announce the
/// wait every [`ANNOUNCE`] - a lane can see that it is queued and who is ahead of it.
fn take(home: &Path, count: usize) -> SlotGuard {
    let count = count.clamp(1, 32);
    let mut announced: Option<Instant> = None;
    loop {
        let now = unix_now();
        for k in 0..count {
            if let Some(guard) = try_take(&slot_file(home, k), k, now) {
                if let Ok(mut held) = HELD.lock() {
                    held.push(guard.path.clone());
                }
                return guard;
            }
        }
        if announced.is_none_or(|t| t.elapsed() >= ANNOUNCE) {
            println!(
                "[slot] waiting for one of {count} build slot(s) in {} (other lanes are compiling)",
                home.display()
            );
            announced = Some(Instant::now());
        }
        std::thread::sleep(POLL);
    }
}

/// The compile cache: sccache when the main checkout has it, nothing when it does not. Returns the
/// line to print.
fn cache_env(command: &mut Command, target: &Path, root: &Path) -> String {
    let wrapper = target.join("tools").join("sccache").join("sccache.exe");
    let have_wrapper = wrapper.is_file();
    let sccache = have_wrapper && std::env::var_os("RUSTC_WRAPPER").is_none_or(|v| v.is_empty());
    if sccache {
        command.env("RUSTC_WRAPPER", &wrapper);
        if std::env::var_os("SCCACHE_DIR").is_none_or(|v| v.is_empty()) {
            command.env("SCCACHE_DIR", target.join("sccache-cache"));
        }
        if std::env::var_os("SCCACHE_CACHE_SIZE").is_none_or(|v| v.is_empty()) {
            command.env("SCCACHE_CACHE_SIZE", CACHE_SIZE);
        }
        // Every lane's sources live under its own worktree root, so absolute source paths would
        // make every crate a different cache key and lanes could never share an object (measured:
        // 0.9 % hits from a second worktree). With that root as the base, paths become relative
        // (`crates/sf-ui/src/lib.rs`) and identical in every worktree (measured: 82.4 % hits).
        if std::env::var_os("SCCACHE_BASEDIRS").is_none_or(|v| v.is_empty()) {
            command.env("SCCACHE_BASEDIRS", root);
        }
    }
    let dir = std::env::var("SCCACHE_DIR")
        .unwrap_or_else(|_| target.join("sccache-cache").display().to_string());
    if sccache {
        format!(
            "sccache {} -> {dir} (paths relative to {})",
            wrapper.display(),
            root.display()
        )
    } else if have_wrapper {
        "none (RUSTC_WRAPPER is set by the caller)".to_string()
    } else {
        format!(
            "none (no {}: compiling without a shared cache)",
            wrapper.display()
        )
    }
}

/// `cargo xtask slot -- <command...>`: hold one build slot while `command` runs.
pub fn run(root: &Path, command: &[String]) -> i32 {
    let Some(program) = command.first() else {
        println!("[slot] usage: cargo xtask slot -- <command...>");
        println!("       e.g. cargo xtask slot -- cargo test -p sf-ui");
        return 2;
    };
    // The main checkout's `target/`: every worktree of this checkout resolves to it, so the slot
    // files, the sccache binary and its cache are the same for all of them.
    let target = sf_testkit::slots::slot_home(root);
    let count = slot_count();
    install_ctrl_handler();
    let slot = take(&target, count);
    println!(
        "[slot] slot {} of {count} held (pid {}); slot files in {}",
        slot.index + 1,
        std::process::id(),
        target.display()
    );

    let mut child = Command::new(program);
    child.args(command.get(1..).unwrap_or_default());
    let cache = cache_env(&mut child, &target, root);
    // The target directory the command will use: `CARGO_TARGET_DIR`, else this checkout's own.
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| root.join("target"), PathBuf::from);
    let cold = !target_dir.join(".rustc_info.json").is_file();
    let mut jobs = None;
    if std::env::var_os("CARGO_BUILD_JOBS").is_none_or(|v| v.is_empty()) {
        child.env("CARGO_BUILD_JOBS", DEFAULT_JOBS.to_string());
        jobs = Some(DEFAULT_JOBS);
    }
    if cold && std::env::var_os("CARGO_INCREMENTAL").is_none_or(|v| v.is_empty()) {
        child.env("CARGO_INCREMENTAL", "0");
    }
    // Keep the compiler's and linker's temporaries inside the tree (owner 2026-11-27: Windows
    // Defender still spent ~30 % of a build at the user's TEMP, which the tree's exclusion does not
    // cover; Temp held 5.2 GB in 55k files). A directory *inside* the excluded checkout is not
    // scanned per write, and a dedicated one keeps `%TEMP%` out of the build's cost.
    let tmp = target_dir.join("tmp");
    if std::fs::create_dir_all(&tmp).is_ok() {
        child.env("TMP", &tmp);
        child.env("TEMP", &tmp);
        println!("[slot] temp: {}", tmp.display());
    }
    println!("[slot] cache: {cache}");
    if cold {
        println!(
            "[slot] cold target dir {}: CARGO_INCREMENTAL=0 so the shared cache is used",
            target_dir.display()
        );
    }
    if let Some(jobs) = jobs {
        println!("[slot] jobs: {jobs} (CARGO_BUILD_JOBS)");
    }
    println!("[slot] running: {}", command.join(" "));

    match child.status() {
        Ok(status) => match status.code() {
            Some(code) => code,
            None => {
                println!("[slot] the command ended without an exit code");
                1
            }
        },
        Err(e) => {
            println!("[slot] could not start {program}: {e}");
            1
        }
    }
    // `slot` is dropped here: the next waiting lane may build immediately.
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("of-buildslot-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        dir
    }

    #[test]
    fn a_build_slot_is_exclusive_until_the_guard_drops() {
        let home = temp("excl");
        let path = slot_file(&home, 0);
        let first = try_take(&path, 0, unix_now());
        assert!(first.is_some());
        // Our own pid is alive: the slot is not given twice.
        assert!(try_take(&path, 0, unix_now()).is_none());
        drop(first);
        assert!(try_take(&path, 0, unix_now()).is_some());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn a_slot_of_a_dead_process_is_taken_over() {
        let home = temp("stale");
        let path = slot_file(&home, 1);
        std::fs::write(&path, r#"{"pid":0,"started":1}"#).unwrap_or_default();
        assert!(try_take(&path, 1, unix_now()).is_some());
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn slot_files_are_named_apart_from_the_gpu_slots() {
        let home = temp("names");
        assert_eq!(slot_file(&home, 2), home.join("build-slot-2.lock"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn slots_are_bounded() {
        // The default is the documented three; the environment may only narrow or widen it to 32.
        assert!(slot_count() >= 1);
        assert!(slot_count() <= 32);
    }
}
