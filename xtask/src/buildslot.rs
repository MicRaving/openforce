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
//!   requires it). A `RUSTC_WRAPPER` that is set but empty is the caller's opt-out and is left
//!   alone; a sccache that does not answer (a stale server) is probed first, and that run compiles
//!   without the cache, with a warning.
//!
//! `slot` also hands the command [`DEFAULT_JOBS`] build jobs (`CARGO_BUILD_JOBS`) when the caller
//! set none, so three slots fill twelve hardware threads instead of twelve lanes oversubscribing
//! them, and turns incremental compilation off for a **cold** target directory (no
//! `.rustc_info.json`): a fresh directory has no incremental state to reuse, and rustc's
//! incremental crates are the one thing sccache refuses to cache. See `docs/TESTING.md`, "Build
//! slots" and "The shared compile cache".

use std::ffi::OsStr;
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

/// What the caller's `RUSTC_WRAPPER` asks for. `Unset`: the shared sccache is used when the main
/// checkout has it. `OptOut`: the variable is set but empty, an explicit "no wrapper" (cargo reads
/// an empty value the same way), so the slot leaves it alone. `Own`: the caller's own wrapper.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Caller {
    Unset,
    OptOut,
    Own,
}

/// The caller's choice from the value of `RUSTC_WRAPPER` (`None` when it is not set at all).
fn caller_wrapper(value: Option<&OsStr>) -> Caller {
    match value {
        None => Caller::Unset,
        Some(v) if v.is_empty() => Caller::OptOut,
        Some(_) => Caller::Own,
    }
}

/// The sccache settings every sccache run of this slot shares: the server a probe starts must see
/// the same environment the builds later see.
fn sccache_env(command: &mut Command, dir: &Path, root: &Path) {
    if std::env::var_os("SCCACHE_DIR").is_none_or(|v| v.is_empty()) {
        command.env("SCCACHE_DIR", dir);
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

/// The folder one probe compiles in, under the cache folder: the process and the moment, so no two
/// probes (three build slots, or one process's two) share it.
fn probe_folder(pid: u32, nonce: u128) -> String {
    format!("probe-{pid}-{nonce}")
}

/// Whether sccache answers: its cache folder can be made, and a tiny compile through the wrapper
/// succeeds. `--show-stats` is not enough: a live server whose temp folder was deleted still
/// answers it, and fails every compile with `Failed to create temp dir` (measured 2026-11-30 on a
/// server started with its own `TMP` that was then removed). The source is new on every probe, so
/// the request cannot be answered from the cache without the server's temp folder. The temp folder
/// is not created here: a probe that made it would hide the fault. `port` is the server port the
/// probe uses (`None`: the caller's own `SCCACHE_SERVER_PORT`, as the builds see it).
fn sccache_answers(
    wrapper: &Path,
    dir: &Path,
    root: &Path,
    tmp: &Path,
    port: Option<&str>,
) -> Result<(), String> {
    std::fs::create_dir_all(dir)
        .map_err(|e| format!("its cache folder {} cannot be made: {e}", dir.display()))?;
    let nonce = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    // Each probe has its own folder and removes only that one: the build slots share the cache
    // folder and probe at the same time.
    let probe_dir = dir.join(probe_folder(std::process::id(), nonce));
    std::fs::create_dir_all(&probe_dir).map_err(|e| {
        format!(
            "the probe folder {} cannot be made: {e}",
            probe_dir.display()
        )
    })?;
    let name = format!("slot_probe_{nonce}");
    let src = probe_dir.join(format!("{name}.rs"));
    std::fs::write(&src, format!("pub fn probe() -> u64 {{ {nonce} }}\n"))
        .map_err(|e| format!("the probe source cannot be written: {e}"))?;
    let mut probe = Command::new(wrapper);
    probe
        .arg("rustc")
        .args([
            "--crate-name",
            &name,
            "--crate-type",
            "lib",
            "--edition=2021",
        ])
        .arg("--emit=dep-info,metadata,link")
        .arg("-C")
        .arg(format!("metadata={nonce}"))
        .arg("-C")
        .arg(format!("extra-filename=-{nonce}"))
        .arg("--out-dir")
        .arg(&probe_dir)
        .arg(&src)
        .env("TMP", tmp)
        .env("TEMP", tmp);
    if let Some(port) = port {
        probe.env("SCCACHE_SERVER_PORT", port);
    }
    sccache_env(&mut probe, dir, root);
    let out = probe.output().map_err(|e| format!("it did not start: {e}"));
    let _ = std::fs::remove_dir_all(&probe_dir);
    let out = out?;
    if out.status.success() {
        return Ok(());
    }
    // The line that names the error ("sccache: error: Failed to create temp dir ...") says more
    // than the first line ("sccache: encountered fatal error").
    let text = String::from_utf8_lossy(&out.stderr);
    let why = text
        .lines()
        .find(|l| l.contains("error:"))
        .or_else(|| text.lines().find(|l| !l.trim().is_empty()))
        .unwrap_or("no message")
        .trim();
    Err(format!("a test compile exited {}: {why}", out.status))
}

/// Starts the sccache server with `tmp` as its temp folder (a running server stays as it is: the
/// call then fails quietly, and the probe that follows decides).
fn start_server(wrapper: &Path, dir: &Path, root: &Path, tmp: &Path) {
    let mut start = Command::new(wrapper);
    start.arg("--start-server").env("TMP", tmp).env("TEMP", tmp);
    sccache_env(&mut start, dir, root);
    let _ = start.output();
}

/// The compile cache: sccache when the main checkout has it and the caller did not choose
/// otherwise, nothing when it does not. Returns the line to print; a sccache that does not answer
/// prints a warning and this run compiles without the cache.
fn cache_env(command: &mut Command, target: &Path, root: &Path) -> String {
    let wrapper = target.join("tools").join("sccache").join("sccache.exe");
    let have_wrapper = wrapper.is_file();
    let caller = caller_wrapper(std::env::var_os("RUSTC_WRAPPER").as_deref());
    let dir = std::env::var_os("SCCACHE_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| target.join("sccache-cache"), PathBuf::from);
    let mut sccache = have_wrapper && caller == Caller::Unset;
    // The server lives on after the slot that started it, and keeps that process's temp folder.
    // A lane's own temp folder goes when the lane is cleaned up, and the server then fails every
    // compile with `Failed to create temp dir` for all lanes (2026-12-02, twice). So the server is
    // started, and the probe runs, with a temp folder beside the shared cache that no lane owns.
    let server_tmp = target.join("sccache-tmp");
    if sccache {
        let _ = std::fs::create_dir_all(&server_tmp);
        start_server(&wrapper, &dir, root, &server_tmp);
        let mut answer = sccache_answers(&wrapper, &dir, root, &server_tmp, None);
        if answer
            .as_ref()
            .is_err_and(|why| why.contains("Failed to create temp dir"))
        {
            // A server started before this rule, or by hand, with a temp folder that is gone: it
            // fails every compile already, so replacing it costs nothing that still works.
            println!(
                "[slot] sccache server has lost its temp folder: restarting it with {}",
                server_tmp.display()
            );
            let _ = Command::new(&wrapper).arg("--stop-server").output();
            start_server(&wrapper, &dir, root, &server_tmp);
            answer = sccache_answers(&wrapper, &dir, root, &server_tmp, None);
        }
        if let Err(why) = answer {
            println!(
                "[slot] warning: sccache at {} did not answer ({why}); this run compiles without the shared cache. A stale server: `{} --stop-server`.",
                wrapper.display(),
                wrapper.display()
            );
            sccache = false;
        }
    }
    if sccache {
        command.env("RUSTC_WRAPPER", &wrapper);
        sccache_env(command, &dir, root);
        return format!(
            "sccache {} -> {} (paths relative to {})",
            wrapper.display(),
            dir.display(),
            root.display()
        );
    }
    if !have_wrapper {
        format!(
            "none (no {}: compiling without a shared cache)",
            wrapper.display()
        )
    } else if caller == Caller::Own {
        "none (RUSTC_WRAPPER is set by the caller)".to_string()
    } else if caller == Caller::OptOut {
        "none (RUSTC_WRAPPER is set empty: the caller opts out of the shared cache)".to_string()
    } else {
        "none (sccache did not answer: direct rustc for this run)".to_string()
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
    // The target directory the command will use: `CARGO_TARGET_DIR`, else this checkout's own.
    let target_dir = std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| root.join("target"), PathBuf::from);
    // The temp folder exists before the cache is probed: the probe then sees what the build sees.
    let tmp = target_dir.join("tmp");
    let tmp_made = std::fs::create_dir_all(&tmp).is_ok();
    let cache = cache_env(&mut child, &target, root);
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
    if tmp_made {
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
    fn two_probes_never_share_a_folder() {
        // One probe removes its own folder at the end; with a shared one a slot's cleanup took the
        // other slots' source away mid-compile.
        assert_ne!(probe_folder(10, 5), probe_folder(11, 5));
        assert_ne!(probe_folder(10, 5), probe_folder(10, 6));
    }

    #[test]
    fn slot_files_are_named_apart_from_the_gpu_slots() {
        let home = temp("names");
        assert_eq!(slot_file(&home, 2), home.join("build-slot-2.lock"));
        let _ = std::fs::remove_dir_all(&home);
    }

    #[test]
    fn an_explicitly_empty_rustc_wrapper_opts_out_of_the_shared_cache() {
        // Unset: the shared cache may be used. Set but empty: the caller's opt-out, which the slot
        // must not undo by re-enabling sccache. Anything else: the caller's own wrapper.
        assert_eq!(caller_wrapper(None), Caller::Unset);
        assert_eq!(caller_wrapper(Some(OsStr::new(""))), Caller::OptOut);
        assert_eq!(caller_wrapper(Some(OsStr::new("sccache"))), Caller::Own);
    }

    #[test]
    fn a_sccache_that_does_not_answer_is_reported_not_run() {
        // A wrapper that is not there (or a server that will not start) is an `Err` with the
        // reason, so the build falls back to direct rustc instead of failing on its wrapper.
        let home = temp("probe");
        let missing = home.join("no-such-sccache.exe");
        let err = sccache_answers(
            &missing,
            &home.join("cache"),
            &home,
            &home.join("tmp"),
            None,
        );
        assert!(err.is_err(), "a missing wrapper does not answer");
        let _ = std::fs::remove_dir_all(&home);
    }

    /// The fault the lead measured on 2026-11-29: a live server whose temp folder was deleted still
    /// answers `--show-stats` and fails every compile. The probe must report it. The test starts its
    /// own server on a free port of 4250-4300 (never the shared one), stops it by that port, and
    /// skips (printed as SKIP) when the main checkout has no sccache binary.
    #[test]
    fn a_live_server_whose_temp_folder_is_gone_is_reported() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .unwrap_or(Path::new("."));
        let wrapper = sf_testkit::slots::slot_home(root)
            .join("tools")
            .join("sccache")
            .join("sccache.exe");
        if !wrapper.is_file() {
            println!(
                "SKIP: no sccache at {} (the live-server probe is not run)",
                wrapper.display()
            );
            return;
        }
        let Some(port) =
            (4250..=4300u16).find(|p| std::net::TcpListener::bind(("127.0.0.1", *p)).is_ok())
        else {
            println!("SKIP: no free port in 4250-4300 for a test server");
            return;
        };
        let port = port.to_string();
        let home = temp("live-server");
        let tmp = home.join("tmp");
        let dir = home.join("cache");
        std::fs::create_dir_all(&tmp).unwrap_or_default();
        std::fs::create_dir_all(&dir).unwrap_or_default();
        // The server starts with the temp folder it will later lose, as an earlier run's did.
        let started = Command::new(&wrapper)
            .arg("--start-server")
            .env("SCCACHE_SERVER_PORT", &port)
            .env("TMP", &tmp)
            .env("TEMP", &tmp)
            .env("SCCACHE_DIR", &dir)
            .status();
        assert!(started.is_ok_and(|s| s.success()), "the test server starts");
        let intact = sccache_answers(&wrapper, &dir, &home, &tmp, Some(&port));
        let _ = std::fs::remove_dir_all(&tmp);
        let lost = sccache_answers(&wrapper, &dir, &home, &tmp, Some(&port));
        // Stop the test server by its port, whatever the answers were.
        let _ = Command::new(&wrapper)
            .arg("--stop-server")
            .env("SCCACHE_SERVER_PORT", &port)
            .status();
        let _ = std::fs::remove_dir_all(&home);
        assert!(intact.is_ok(), "a healthy server answers: {intact:?}");
        assert!(
            lost.is_err(),
            "a live server whose temp folder is gone is reported"
        );
    }

    #[test]
    fn slots_are_bounded() {
        // The default is the documented three; the environment may only narrow or widen it to 32.
        assert!(slot_count() >= 1);
        assert!(slot_count() <= 32);
    }
}
