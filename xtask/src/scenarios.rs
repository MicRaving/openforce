// SPDX-License-Identifier: GPL-3.0-or-later
//! `cargo xtask scenarios`: play every windowed scenario in `apps/openforce/scenarios/` against
//! the real game window and report which pass. Skips (exit 0) without the install and the
//! unpacked corpus: game data is never committed (`docs/TESTING.md`).
//!
//! Each scenario is its own process (its own window, its own run directory under
//! `target/scenario-runs/`). `--jobs N` plays N of them at once; the two-run check (`--twice`)
//! plays the suite twice and compares the sim ticks of every step and the captured pixels
//! byte for byte.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use crate::golden;
use crate::quarantine;
use crate::relevance;

/// How a scenario ended.
#[derive(Debug, PartialEq, Eq)]
enum Verdict {
    Pass,
    /// Not played: the machine lacks a prerequisite (`# requires ...`) or the save fixture. A
    /// stated skip, counted apart from the passes, never a pass.
    Skip,
    /// Failed, as its `set known_failure` says it does.
    KnownFailure,
    /// Passed although it is marked `known_failure`: the mark should go.
    Fixed,
    Fail,
}

/// Whether a verdict fails the run: a stale `known_failure` mark (`Fixed`) does too, so it
/// gets removed.
fn fails_the_run(v: &Verdict) -> bool {
    matches!(v, Verdict::Fail | Verdict::Fixed)
}

fn scenario_names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let p = e.path();
            (p.extension().and_then(|x| x.to_str()) == Some("scn"))
                .then(|| p.file_stem().and_then(|s| s.to_str()).map(str::to_string))
                .flatten()
        })
        .collect();
    names.sort();
    names
}

/// The `.scn` text a scenario's own steps come from: the file of the checkout xtask runs in,
/// never the one the game would find beside its exe.
///
/// The game resolves a bare scenario name through `OPENFORCE_SCENARIOS`, then `scenarios` beside
/// the exe, then the tree above the exe's `target/<profile>` ([`openforce::scenario::load`]). A
/// suite run with `CARGO_TARGET_DIR` outside its checkout (the lead's gate builds into
/// `<main>/target/lead-gate` from a merge worktree) therefore read the **main checkout's** scripts
/// against the lane's code: every new scenario was "not found" and 43 old ones were played from
/// their old text. The runner hands the game the folder it read the plan from
/// (`OPENFORCE_SCENARIOS`, `apps/openforce/scenarios` of `rust_root`), so the plan, the steps and
/// the `# requires` lines the runner parsed are the ones the game plays.
fn scenario_folder(rust_root: &Path) -> PathBuf {
    rust_root.join("apps").join("openforce").join("scenarios")
}

/// The scenario's text, read from the checkout the runner works in.
///
/// `None` when the file cannot be read: a plan the runner built from a folder the game cannot
/// see would play a different file, so the caller reports the failure instead of letting the
/// game resolve the name itself.
fn scenario_text(rust_root: &Path, name: &str) -> Option<String> {
    std::fs::read_to_string(scenario_folder(rust_root).join(format!("{name}.scn"))).ok()
}

/// The verdict from the game's exit status and what it printed.
fn verdict(success: bool, log: &str) -> Verdict {
    // A scenario the game itself declined to play prints `<scenario name>: SKIP: <why>` and exits
    // 0; it is a stated skip, not a pass.
    let skipped = log
        .lines()
        .any(|l| l.contains(": SKIP:") && l.contains("scenario "));
    match (
        success,
        log.contains("KNOWN FAILURE"),
        log.contains(": FIXED:"),
        skipped,
    ) {
        (true, true, _, _) => Verdict::KnownFailure,
        (true, _, true, _) => Verdict::Fixed,
        (true, _, _, true) => Verdict::Skip,
        (true, ..) => Verdict::Pass,
        (false, ..) => Verdict::Fail,
    }
}

/// What to do with the captures besides playing the scenarios.
#[derive(Clone, Copy, Debug, Default)]
pub struct GoldenOptions<'a> {
    /// Compare each passing scenario's captures with the approved references.
    pub compare: bool,
    /// Do not play: use the captures of the last run (`target/scenario-runs`).
    pub no_run: bool,
    /// Approve the last run's captures of these scenarios (comma-separated) as references.
    pub approve: Option<&'a str>,
    /// With `approve` or `no_run`: take the captures from this run folder instead of `target/scenario-runs`.
    pub from: Option<&'a str>,
    /// With `approve`: a CSV file (`scenario,capture,...`); only the captures it names are
    /// approved, every other reference stays untouched.
    pub list: Option<&'a str>,
}

/// How to play the suite.
#[derive(Clone, Copy, Debug)]
pub struct Options<'a> {
    /// Comma-separated scenario names; all when `None`.
    pub only: Option<&'a str>,
    /// `inject` or `os`.
    pub input: &'a str,
    /// Scenarios played at once; `None` picks a third of the cores (at most 4).
    pub jobs: Option<usize>,
    /// Play the suite twice and compare the two runs (`docs/TESTING.md`: the determinism check).
    pub twice: bool,
    /// Take the machine's suite lock even if another live suite holds it.
    pub force: bool,
    pub golden: GoldenOptions<'a>,
    /// Also play the review scenarios (borderless/fullscreen, they cover the monitor).
    pub review: bool,
    /// Play only the scenarios relevant to what changed since this git base (`relevance`).
    pub changed: Option<&'a str>,
    /// Print the plan (tier, covers, last wall time) and play nothing.
    pub list: bool,
    /// **The install path** (`--packed`): play the scratch, ofpak-only install the setup builds
    /// under `target/`, with `SPELLFORCE_INSTALL` only - no `SPELLFORCE_CORPUS`, so the art, sound
    /// and video readers take the path a player's install takes (`docs/TESTING.md`).
    pub packed: bool,
    /// With `--packed`: play against this install instead of the scratch one (read-only).
    pub install: Option<&'a str>,
    /// Which build the captures use: `Release` (the default: perf scenarios and goldens) or `Dev`
    /// (faster to build; a lane's own captures). `Dev` is only used once the profile has been shown
    /// to produce identical pixels for the scene (lane economy, owner 2026-11-27).
    pub profile: Profile,
    /// Share the map load: the scenarios that start from the loaded Greyfell share one warm
    /// process per machine slot (`docs/TESTING.md`, "Warm runner"). Off by default while the
    /// proven list is built (`--warm`, or `OPENFORCE_SCENARIOS_WARM=1`); `--cold` forces one
    /// process per scenario.
    pub warm: bool,
    /// `--no-quiet`: this run's windows do not wait for the lead's gate ticket
    /// (`sf_testkit::slots::take_gate`: a full suite or golden pass holds the machine).
    pub no_quiet: bool,
}

/// The build profile of the game the scenarios play.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Profile {
    /// `cargo build --release`: the perf scenarios and the golden references.
    #[default]
    Release,
    /// `cargo build`: a lane's own captures, when the scene has been proven identical between the
    /// two profiles (`LANE-BRIEF-TEMPLATE.md`, lane economy).
    Dev,
}

impl Profile {
    /// `release` or `dev`; `None` for anything else.
    pub fn parse(text: &str) -> Option<Profile> {
        match text {
            "release" => Some(Profile::Release),
            "dev" | "debug" => Some(Profile::Dev),
            _ => None,
        }
    }

    /// The cargo profile directory (`target/<dir>`).
    fn dir(self) -> &'static str {
        match self {
            Profile::Release => "release",
            Profile::Dev => "debug",
        }
    }

    /// The `cargo build` arguments.
    fn build_args(self) -> &'static [&'static str] {
        match self {
            Profile::Release => &["build", "--release", "-p", "openforce"],
            Profile::Dev => &["build", "-p", "openforce"],
        }
    }
}

/// The scenarios `--packed` plays when none are named: the install-path smoke set (a cutscene
/// from `videos.ofpak`, the menu and campaign start, Eloni's effects). Between them they read
/// every family the scratch install carries. A scenario that needs the faces or the HD models is
/// not here: the scratch install is built without them (`--no-faces --no-models`, an hour each
/// otherwise) - `--packed --only <name>` plays one against an install that has them.
pub const PACKED_SET: &[&str] = &[
    "install_path19",
    "new_game",
    "eloni_effects_guard",
    // The read audit's session pair (ofpakreads19): the menu flow with the movie decoded, and the
    // in-game families (fight, spell, scout cues, the map's ambience) - each counts every lookup
    // of the shared resolvers and asserts the families the loose reference answers.
    "reads_menu19",
    "reads_session19",
];

/// The scenarios `--input os` plays when none are named: they cover the OS path (focus, DPI,
/// winit's key translation, button and wheel delivery) once each and take the real pointer.
pub const OS_INPUT_SET: &[&str] = &[
    "menu",
    "rts_basic",
    "select_group",
    "rpg_walk",
    "dialog_keys",
    "control_groups",
];

fn read_meta(dir: &Path, name: &str) -> relevance::Meta {
    std::fs::read_to_string(dir.join(format!("{name}.scn")))
        .map(|t| relevance::meta_of(&t))
        .unwrap_or_default()
}

/// The names to play: an explicit `--only` list plays exactly what it names (a review or retired
/// scenario by name is a deliberate ask); otherwise the standard tier, plus the review tier with
/// `--review`, narrowed by `--changed`. Returns the names and one line of notes.
fn select(
    dir: &Path,
    all: &[String],
    wanted: Option<&[&str]>,
    options: &Options<'_>,
    impact: Option<&relevance::Impact>,
) -> (Vec<String>, String) {
    if let Some(w) = wanted {
        let names = all
            .iter()
            .filter(|n| w.contains(&n.as_str()))
            .cloned()
            .collect();
        return (names, String::new());
    }
    let os_default = options.input == "os";
    let (mut retired, mut review_skipped, mut unrelated) = (0, 0, 0);
    let mut names = Vec::new();
    for name in all {
        let meta = read_meta(dir, name);
        match meta.tier() {
            relevance::Tier::Retired => {
                retired += 1;
                continue;
            }
            relevance::Tier::Review if !options.review => {
                review_skipped += 1;
                continue;
            }
            _ => {}
        }
        if os_default && !OS_INPUT_SET.contains(&name.as_str()) {
            continue;
        }
        if let Some(i) = impact {
            if !relevance::covered(i, name, &meta) {
                unrelated += 1;
                continue;
            }
        }
        names.push(name.clone());
    }
    let mut note = format!(
        "{} retired, {} review (--review), {} not relevant to the change",
        retired, review_skipped, unrelated
    );
    if os_default {
        note.push_str("; --input os plays the OS-input set only (name others with --only)");
    }
    (names, note)
}

/// The default number of scenarios played at once: a third of the machine's cores, at most 4,
/// at least 1. Each one is a window with a GPU context and a 10 Hz sim, so more than that
/// contends more than it wins.
fn default_jobs() -> usize {
    let cores = std::thread::available_parallelism().map_or(1, |n| n.get());
    (cores / 3).clamp(1, 4)
}

// ---- the machine's suite lock -------------------------------------------------------------

/// How long a suite lock may sit before another invocation takes it over. A whole gate's
/// scenario part (two passes) takes about 20 minutes; a crashed suite must not block the machine
/// for ever.
pub const LOCK_STALE: Duration = Duration::from_secs(45 * 60);
/// How often a waiting invocation retries the lock.
const LOCK_POLL: Duration = Duration::from_secs(2);
/// How often a waiting invocation says it is still waiting.
const LOCK_ANNOUNCE: Duration = Duration::from_secs(15);
fn unix_now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct LockOwner {
    pid: Option<u64>,
    started: Option<u64>,
}

fn read_owner(path: &Path) -> Option<LockOwner> {
    let text = std::fs::read_to_string(path).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some(LockOwner {
        pid: v.get("pid").and_then(serde_json::Value::as_u64),
        started: v.get("started").and_then(serde_json::Value::as_u64),
    })
}

/// How long the current holder has held the lock: from the file's `started` stamp, or from its
/// modification time when the file was written only partly.
fn held_for(path: &Path, now: u64) -> Duration {
    if let Some(started) = read_owner(path).and_then(|o| o.started) {
        return Duration::from_secs(now.saturating_sub(started));
    }
    std::fs::metadata(path)
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map_or(Duration::ZERO, |d| {
            Duration::from_secs(now.saturating_sub(d.as_secs()))
        })
}

fn write_lock(path: &Path, now: u64) -> std::io::Result<()> {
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

/// The lock a running suite holds; dropped when the run ends (also on an early return).
struct SuiteLock {
    path: PathBuf,
    pid: u32,
}

impl Drop for SuiteLock {
    fn drop(&mut self) {
        if read_owner(&self.path).and_then(|o| o.pid) == Some(u64::from(self.pid)) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

/// Whether `pid` names a process that is still alive. A missing/zero pid is treated as dead so
/// an old record without a pid follows the age-based rule. Shared with the build slots
/// (`buildslot`, the same rule for the machine's compile admission).
pub(crate) fn pid_alive(pid: u64) -> bool {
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
        }
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid as u32) };
        if handle.is_null() {
            // OpenProcess fails for a dead pid (ERROR_INVALID_PARAMETER); a live but protected
            // process (e.g. pid 4) fails with ERROR_ACCESS_DENIED instead, so treat that as alive.
            extern "system" {
                fn GetLastError() -> u32;
            }
            let err = unsafe { GetLastError() };
            return err != 87; // ERROR_INVALID_PARAMETER
        }
        // A process that ended can still be opened while whoever started it holds its handle (a
        // test rig's `Process` object): its exit code is then no longer STILL_ACTIVE.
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

/// Take the lock if it is free or stale; `None` when a live suite holds it. One attempt.
fn try_take(path: &Path, force: bool) -> std::io::Result<Option<SuiteLock>> {
    let now = unix_now();
    match write_lock(path, now) {
        Ok(()) => {
            return Ok(Some(SuiteLock {
                path: path.to_path_buf(),
                pid: std::process::id(),
            }))
        }
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let before = read_owner(path);
    let age = held_for(path, now);
    // A dead holder (its pid no longer exists) makes the lock stale regardless of age; a live
    // holder is never stolen by age alone. Records without a usable pid fall back to the age rule.
    let pid_dead = before
        .and_then(|o| o.pid)
        .is_some_and(|pid| !pid_alive(pid));
    let has_pid = before.and_then(|o| o.pid).is_some();
    let stale = if has_pid { pid_dead } else { age >= LOCK_STALE };
    let take = force || stale;
    if !take {
        return Ok(None);
    }
    // Re-read before removing: if another waiter took the lock in between, its fresh stamp is
    // different and we leave it alone (else two suites could both believe they own it).
    let after = read_owner(path);
    if after == before {
        let who = before
            .and_then(|o| o.pid)
            .map_or_else(|| "an unknown process".to_string(), |p| format!("pid {p}"));
        if force && !stale {
            println!("[lock] --force: taking {} from {who}", path.display());
        } else {
            println!(
                "[lock] taking the stale lock {} ({who}, held {} s{})",
                path.display(),
                age.as_secs(),
                if pid_dead { ", holder pid is gone" } else { "" }
            );
        }
        let _ = std::fs::remove_file(path);
    }
    match write_lock(path, unix_now()) {
        Ok(()) => Ok(Some(SuiteLock {
            path: path.to_path_buf(),
            pid: std::process::id(),
        })),
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => Ok(None),
        Err(e) => Err(e),
    }
}

/// Where the slot files live and whether `--force` was given.
static SLOT_HOME: std::sync::OnceLock<(PathBuf, bool)> = std::sync::OnceLock::new();

/// Whether this checkout is a lane's worktree (`.claude/worktrees/<lane>`), not the main tree.
pub(crate) fn in_lane_worktree(rust_root: &Path) -> bool {
    // Both separators count on every host, so a Windows-spelled worktree path is told apart from
    // the main tree on Linux too.
    let text = rust_root.to_string_lossy().to_ascii_lowercase();
    let parts: Vec<&str> = text.split(['/', '\\']).collect();
    parts
        .windows(2)
        .any(|w| matches!(w, [".claude", "worktrees"]))
}

#[cfg(test)]
fn slot_path(lock_file: &Path, k: usize) -> PathBuf {
    lock_file.with_file_name(format!("scenario-slot-{k}.lock"))
}

/// Take `count` of the machine's GPU slots (`sf_testkit::slots`: shared with the game's
/// `shell_smoke` test), waiting until they are free. Without a slot home (tests) nothing is taken.
fn take_machine_slots(count: usize) -> Vec<sf_testkit::slots::SlotGuard> {
    let Some((home, force)) = SLOT_HOME.get() else {
        return Vec::new();
    };
    sf_testkit::slots::take(home, count, *force)
}

/// Wait for the machine's suite lock: one suite at a time, so two cannot lose the Vulkan device.
/// Superseded by the per-scenario machine slots; kept for its tests and for tools that want the
/// whole machine.
#[allow(dead_code)]
fn acquire_suite_lock(path: &Path, force: bool) -> std::io::Result<SuiteLock> {
    let mut announced: Option<Instant> = None;
    let mut forced = false;
    loop {
        let take_force = force && !forced;
        if let Some(lock) = try_take(path, take_force)? {
            println!(
                "[lock] {} held by this run (pid {})",
                path.display(),
                std::process::id()
            );
            return Ok(lock);
        }
        if take_force {
            forced = true;
        }
        if announced.is_none_or(|t| t.elapsed() >= LOCK_ANNOUNCE) {
            let owner = read_owner(path);
            let who = owner
                .and_then(|o| o.pid)
                .map_or_else(|| "pid ?".to_string(), |p| format!("pid {p}"));
            println!(
                "[lock] waiting for {} ({who}, held {} s; one suite at a time keeps the Vulkan device)",
                path.display(),
                held_for(path, unix_now()).as_secs()
            );
            announced = Some(Instant::now());
        }
        std::thread::sleep(LOCK_POLL);
    }
}

/// What one scenario run did.
struct Outcome {
    name: String,
    verdict: Verdict,
    /// The harness's own last line about the scenario (`scenario x: PASS (…)`).
    line: String,
    /// The last lines of its stderr, printed when it failed.
    tail: String,
    seconds: f64,
    /// Set when the run failed because of the machine (`environment: GPU out of memory`), not the
    /// code under test (gpumem-r60).
    environment: Option<&'static str>,
}

/// The install and the unpacked corpus: the environment first, else the sibling `game_data`.
fn corpus_roots(rust_root: &Path) -> (Option<PathBuf>, Option<PathBuf>) {
    let have = |name: &str| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .filter(|p| p.is_dir())
    };
    let tree = rust_root
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    let install = have("SPELLFORCE_INSTALL")
        .or_else(|| Some(tree.join("game_data").join("gamefiles_shard")).filter(|p| p.is_dir()));
    let corpus = have("SPELLFORCE_CORPUS")
        .or_else(|| Some(tree.join("game_data").join("unpacked")).filter(|p| p.is_dir()));
    (install, corpus)
}

/// Whether both corpus roots exist (without them `run` skips the scenarios).
pub fn corpus_present(rust_root: &Path) -> bool {
    let (install, corpus) = corpus_roots(rust_root);
    install.is_some() && corpus.is_some()
}

/// The `--only` names that match no scenario.
fn unknown_names(wanted: &[&str], all: &[String]) -> Vec<String> {
    wanted
        .iter()
        .filter(|w| !all.iter().any(|n| n == *w))
        .map(|w| (*w).to_string())
        .collect()
}

/// The scenarios whose last run passed (`log.json` says `pass`): the set the golden comparison
/// covers, for the gate and for `--golden --no-run` alike. A scenario with no log stays in, so
/// the comparison reports its missing captures instead of dropping it silently.
fn last_passing(runs: &Path, names: &[String]) -> Vec<String> {
    names
        .iter()
        .filter(|n| last_run_passed(&runs.join(n)).unwrap_or(true))
        .cloned()
        .collect()
}

pub fn run(rust_root: &Path, options: Options<'_>) -> i32 {
    let run_root = if options.packed {
        PACKED_RUN_ROOT
    } else {
        "scenario-runs"
    };
    let runs = options
        .golden
        .from
        .map(PathBuf::from)
        .unwrap_or_else(|| rust_root.join("target").join(run_root));
    if let Some(list) = options.golden.approve {
        return approve(rust_root, &runs, list, options.golden.list);
    }
    if options.only.is_none()
        && !options.list
        && !options.packed
        && !options.golden.no_run
        && in_lane_worktree(rust_root)
        && std::env::var_os("OPENFORCE_FULL_SUITE").is_none()
    {
        println!(
            "[scenarios] FAIL a lane plays only its own scenarios: pass --only <names>. The full \
             suite and the gate belong to the lead on main (AGENTS 4); set OPENFORCE_FULL_SUITE=1 \
             to override."
        );
        return 1;
    }
    // --no-quiet (and OPENFORCE_NO_QUIET): this run's windows do not wait for the lead's pass.
    sf_testkit::slots::set_quiet_disabled(options.no_quiet);
    let (install, corpus) = corpus_roots(rust_root);
    let dir = rust_root.join("apps").join("openforce").join("scenarios");
    let wanted: Option<Vec<&str>> = options.only.map(|o| o.split(',').map(str::trim).collect());
    let all = scenario_names(&dir);
    // `--packed` plays the install path: the scratch (or named) install, no unpacked corpus.
    let packed_install = if options.packed && !options.list {
        match options.install {
            Some(dir) => Some(PathBuf::from(dir)),
            None => match crate::packed::ensure(rust_root) {
                Ok(dir) => Some(dir),
                Err(e) => {
                    println!("[scenarios] FAIL --packed: {e}");
                    return 1;
                }
            },
        }
    } else {
        options.install.map(PathBuf::from)
    };
    let mut install = install;
    let mut corpus = corpus;
    let mut only_default: Option<Vec<&str>> = None;
    if options.packed {
        install = packed_install;
        corpus = None;
        if options.only.is_none() {
            only_default = Some(PACKED_SET.to_vec());
        }
    }
    let wanted: Option<Vec<&str>> = wanted.or(only_default);
    let wanted = wanted.as_deref();
    if let Some(w) = wanted {
        let unknown = unknown_names(w, &all);
        if !unknown.is_empty() {
            println!(
                "[scenarios] FAIL unknown scenario name(s) in --only: {}",
                unknown.join(", ")
            );
            return 1;
        }
    }
    if !options.list
        && !options.golden.no_run
        && (install.is_none() || (!options.packed && corpus.is_none()))
    {
        println!(
            "[scenarios] SKIPPED: {}",
            if options.packed {
                "no install for --packed"
            } else {
                "SPELLFORCE_INSTALL / SPELLFORCE_CORPUS not found"
            }
        );
        return 0;
    }
    let impact = match options.changed {
        Some(base) => match relevance::changed_paths(rust_root, base) {
            Ok(paths) => {
                let i = relevance::impact_of(&paths);
                println!(
                    "[scenarios] {} changed path(s) {} {base}: {}",
                    paths.len(),
                    if base.starts_with('@') { "in" } else { "since" },
                    if i.all {
                        "everything".to_string()
                    } else {
                        format!(
                            "areas [{}], scenarios [{}]",
                            i.areas.iter().copied().collect::<Vec<_>>().join(","),
                            i.direct.iter().cloned().collect::<Vec<_>>().join(",")
                        )
                    }
                );
                Some(i)
            }
            Err(e) => {
                println!("[scenarios] FAIL --changed: {e}");
                return 1;
            }
        },
        None => None,
    };
    let (names, note) = select(&dir, &all, wanted, &options, impact.as_ref());
    if !note.is_empty() {
        println!("[scenarios] {note}");
    }
    if options.list {
        let durations = list_durations(rust_root);
        let mut measured = 0.0;
        let mut unmeasured = 0;
        for n in &names {
            let meta = read_meta(&dir, n);
            match durations.get(n.as_str()) {
                Some(s) => measured += s,
                None => unmeasured += 1,
            }
            println!(
                "  {n:<24} {:?} covers [{}] {}",
                meta.tier(),
                meta.covers.iter().cloned().collect::<Vec<_>>().join(","),
                match durations.get(n.as_str()) {
                    Some(s) => format!("{s:.0} s"),
                    None => "-".to_string(),
                }
            );
        }
        let jobs = options.jobs.map_or_else(default_jobs, |n| n.max(1));
        println!(
            "[scenarios] {} scenario(s) would play, {:.0} s of scenario time measured ({} \
             unmeasured), about {:.1} h at {jobs} slot(s)",
            names.len(),
            measured,
            unmeasured,
            measured / jobs as f64 / 3600.0
        );
        return 0;
    }
    if names.is_empty() {
        if impact.is_some() {
            println!("[scenarios] OK nothing relevant to the change: no scenario to play");
            return 0;
        }
        println!("[scenarios] FAIL no scenario matches");
        return 1;
    }
    let golden_root = golden::golden_dir(rust_root);
    if options.golden.no_run {
        // The same set the gate compares: the scenarios whose last run passed.
        let passing = last_passing(&runs, &names);
        return finish_golden(&golden_root, &runs, passing, 0);
    }
    let Some(install) = install else {
        return 0;
    };
    let corpus = corpus.as_deref();
    // The build runs before any machine slot is taken: a lane's compile must not hold the GPU's
    // slots. Then each scenario is its own process (its own window) and takes one of the
    // machine's GPU slots only while it plays (`sf_testkit::slots`: four by default, 4K takes two,
    // a fullscreen demo all of them; `OPENFORCE_GPU_SLOTS` overrides).
    // Concurrent suites lost the Vulkan device when more than that many windows ran at once
    // (`docs/TESTING.md`); the slots bound the whole machine, not one suite, so lanes interleave
    // instead of waiting for each other's suites. `--force` takes over a live slot.
    // A full suite is the quiet machine (measure A of `target/speedplan30/REPORT.md` s.2): it
    // holds the machine's gate ticket while it plays, so every other window run waits for it. A
    // lane's `--only` run and the gate's own determinism subset do not (the gate holds one around
    // its whole scenario part); `--packed` is its own install and never holds it.
    let slot_home = sf_testkit::slots::slot_home(rust_root);
    let _gate_ticket =
        (wanted.is_none() && !options.packed).then(|| sf_testkit::slots::take_gate(&slot_home));
    let _ = SLOT_HOME.set((slot_home, options.force));
    let built = Command::new("cargo")
        .args(options.profile.build_args())
        .current_dir(rust_root)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !built {
        println!("[scenarios] FAIL cannot build the game");
        return 1;
    }
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| rust_root.join("target"));
    let exe = target.join(options.profile.dir()).join(if cfg!(windows) {
        "openforce.exe"
    } else {
        "openforce"
    });

    let jobs = options.jobs.map_or_else(default_jobs, |n| n.max(1));
    let target = Target {
        install: &install,
        corpus,
        input: options.input,
        no_audio: !options.packed,
        run_root,
    };
    let warm = options.warm;
    if options.twice {
        println!(
            "[twice] {} scenario(s) played twice: {}",
            names.len(),
            names.join(", ")
        );
    }
    let mut first = if warm {
        play_suite_warm(&exe, rust_root, target, &names, jobs)
    } else {
        play_suite(&exe, rust_root, target, &names, jobs)
    };
    // A known load-flaky scenario that failed the suite is played once more, right away
    // (`xtask/src/quarantine.rs`): a load flake used to cost a whole CI rerun (speedplan30 §2 B).
    // Only the suite: an `--only` run is a lane's own evidence and reports what it saw.
    if options.only.is_none() {
        first = retry_quarantined(&exe, rust_root, target, warm, first, jobs);
    }
    let second = if options.twice && first.iter().all(|o| o.verdict != Verdict::Fail) {
        // Keep the first run's captures and logs, play again, then compare. Only the scenarios
        // this run played are copied: the whole run root is gigabytes, and the gate's
        // determinism pass is a subset of the suite.
        let snapshot = rust_root.join("target").join(format!("{run_root}-pass1"));
        if let Err(e) = copy_scenarios(&runs, &snapshot, &names) {
            println!("[twice] FAIL cannot keep the first run: {e}");
            return 1;
        }
        println!("[scenarios] second run (the determinism check) ...");
        let second = if warm {
            play_suite_warm(&exe, rust_root, target, &names, jobs)
        } else {
            play_suite(&exe, rust_root, target, &names, jobs)
        };
        Some((snapshot, second))
    } else {
        None
    };
    let rows = &first;
    println!();
    for o in rows {
        let tag = match o.verdict {
            Verdict::Pass => "PASS ",
            Verdict::Skip => "SKIP ",
            Verdict::KnownFailure => "XFAIL",
            Verdict::Fixed => "FIXED",
            Verdict::Fail => "FAIL ",
        };
        if o.verdict == Verdict::Fixed {
            println!(
                "    {} passes but is marked known_failure: drop the mark (its `set known_failure` line)",
                o.name
            );
        }
        if o.verdict == Verdict::Fail {
            for l in o
                .tail
                .lines()
                .rev()
                .take(12)
                .collect::<Vec<_>>()
                .into_iter()
                .rev()
            {
                println!("    {l}");
            }
        }
        let shown: String = o.line.chars().take(150).collect();
        println!(
            "[scenarios] {tag} {name:<20} {:>6.1} s  {shown}",
            o.seconds,
            name = o.name
        );
    }
    let failed: Vec<&str> = rows
        .iter()
        .filter(|o| fails_the_run(&o.verdict))
        .map(|o| o.name.as_str())
        .collect();
    let skipped = rows.iter().filter(|o| o.verdict == Verdict::Skip).count();
    let passed = rows.iter().filter(|o| o.verdict == Verdict::Pass).count();
    let total: f64 = rows.iter().map(|o| o.seconds).sum();
    println!(
        "[scenarios] {} scenario(s): {passed} passed, {skipped} skipped, {jobs} at a time, \
         {:.1} s of scenario time{}",
        rows.len(),
        total,
        if options.twice {
            "; a second run for the determinism check"
        } else {
            ""
        }
    );
    println!(
        "[scenarios] captures and logs: {}",
        rust_root.join("target").join("scenario-runs").display()
    );
    let mut code = if failed.is_empty() {
        println!("[scenarios] OK");
        0
    } else {
        println!("[scenarios] FAIL {}", failed.join(", "));
        1
    };
    if let Some((snapshot, second)) = second {
        let bad = compare_runs(&runs, &snapshot, &second);
        if bad == 0 {
            println!(
                "[twice] OK the two runs are identical (ticks per step, captures byte for byte)"
            );
        } else {
            println!(
                "[twice] FAIL {bad} difference(s) between the two runs (first kept in {})",
                snapshot.display()
            );
            code = 1;
        }
    }
    if options.golden.compare {
        let passing = rows
            .iter()
            .filter(|o| o.verdict == Verdict::Pass)
            .map(|o| o.name.clone())
            .collect();
        return finish_golden(&golden_root, &runs, passing, code);
    }
    code
}

/// Whether a scenario is a fullscreen demo (`windowmode borderless`): these draw at the
/// monitor's own resolution, so two of them sharing the GPU crawl (round 35: `contact_ground`
/// ran 1919 s alongside another fullscreen demo and 61 s alone).
fn is_fullscreen(rust_root: &Path, name: &str) -> bool {
    std::fs::read_to_string(
        rust_root
            .join("apps")
            .join("openforce")
            .join("scenarios")
            .join(format!("{name}.scn")),
    )
    .map(|s| relevance::meta_of(&s).review)
    .unwrap_or(false)
}

/// The window width a scenario asks for (`set window W H`); 1280 when it names none.
fn window_width(rust_root: &Path, name: &str) -> u32 {
    std::fs::read_to_string(
        rust_root
            .join("apps")
            .join("openforce")
            .join("scenarios")
            .join(format!("{name}.scn")),
    )
    .ok()
    .and_then(|text| {
        text.lines().find_map(|l| {
            let mut words = l.split_whitespace();
            (words.next() == Some("set") && words.next() == Some("window"))
                .then(|| words.next().and_then(|w| w.parse::<u32>().ok()))
                .flatten()
        })
    })
    .unwrap_or(1280)
}

/// Where a scenario plays: the install, the unpacked corpus when there is one (the install-path
/// run passes none), how input reaches the window, and whether the mixer runs.
#[derive(Clone, Copy, Debug)]
struct Target<'a> {
    install: &'a Path,
    corpus: Option<&'a Path>,
    input: &'a str,
    no_audio: bool,
    /// The run-dir root under the workspace: the ordinary one, or `scenario-runs-packed` for the
    /// install path, so a packed run's captures never replace the windowed ones the goldens were
    /// approved from.
    run_root: &'static str,
}

/// Play every named scenario: the ordinary ones `jobs` at a time, the fullscreen demos **one at
/// a time** (they are the heaviest and must not share the GPU). The outcomes keep the script's
/// order.
fn play_suite(
    exe: &Path,
    rust_root: &Path,
    target: Target<'_>,
    names: &[String],
    jobs: usize,
) -> Vec<Outcome> {
    let mut normals: Vec<(usize, &String)> = Vec::new();
    let mut demos: Vec<(usize, &String)> = Vec::new();
    for (i, name) in names.iter().enumerate() {
        if is_fullscreen(rust_root, name) {
            demos.push((i, name));
        } else {
            normals.push((i, name));
        }
    }
    let mut rows = play_group(exe, rust_root, target, &normals, jobs);
    rows.extend(play_group(exe, rust_root, target, &demos, 1));
    rows.sort_by_key(|(i, _)| *i);
    rows.into_iter().map(|(_, o)| o).collect()
}

/// Play the known load-flaky scenarios that failed once more, each with its own process, and
/// return the rows with those replaced by the retry's (the retry's run folder is the one the
/// golden comparison and the `--twice` snapshot see).
fn retry_quarantined(
    exe: &Path,
    rust_root: &Path,
    target: Target<'_>,
    warm: bool,
    rows: Vec<Outcome>,
    jobs: usize,
) -> Vec<Outcome> {
    let retry: Vec<String> = rows
        .iter()
        .filter(|o| {
            o.verdict == Verdict::Fail && quarantine::scenario_is_quarantined(&o.name).is_some()
        })
        .map(|o| o.name.clone())
        .collect();
    if retry.is_empty() {
        return rows;
    }
    println!(
        "[quarantine] {} known load-flaky scenario(s) failed; retrying each once: {}",
        retry.len(),
        retry.join(", ")
    );
    let jobs = jobs.min(retry.len()).max(1);
    let again = if warm {
        play_suite_warm(exe, rust_root, target, &retry, jobs)
    } else {
        play_suite(exe, rust_root, target, &retry, jobs)
    };
    let mut rows = rows;
    for outcome in again {
        let reason = quarantine::scenario_is_quarantined(&outcome.name)
            .map(|e| format!("{} (since {})", e.reason, e.since))
            .unwrap_or_default();
        match outcome.verdict {
            Verdict::Pass | Verdict::KnownFailure => println!(
                "[quarantine] {} PASS on its one retry - known load-flaky: {reason}",
                outcome.name
            ),
            _ => println!(
                "[quarantine] {} still FAILS after its one retry - known load-flaky: {reason}",
                outcome.name
            ),
        }
        if let Some(row) = rows.iter_mut().find(|r| r.name == outcome.name) {
            let retried = Outcome {
                line: format!("{} (retried once)", outcome.line),
                ..outcome
            };
            *row = retried;
        }
    }
    rows
}

/// Play the named scenarios `jobs` at a time, returning `(index, outcome)`.
fn play_group(
    exe: &Path,
    rust_root: &Path,
    target: Target<'_>,
    group: &[(usize, &String)],
    jobs: usize,
) -> Vec<(usize, Outcome)> {
    // Longest first (`docs/TESTING.md`, "Slot use"): the long scenarios start while every slot is
    // busy, so the run does not end on one 130 s window with three idle slots. The order is the
    // last measured wall time of each; a scenario never seen keeps its place at the end.
    let known = load_durations(rust_root);
    let ordered = longest_first(group, &known);
    let group = &ordered[..];
    let next = AtomicUsize::new(0);
    let results: Mutex<Vec<(usize, Outcome)>> = Mutex::new(Vec::with_capacity(group.len()));
    let workers = jobs.min(group.len().max(1)).max(1);
    std::thread::scope(|scope| {
        for _ in 0..workers {
            scope.spawn(|| loop {
                let k = next.fetch_add(1, Ordering::SeqCst);
                let Some(&(i, name)) = group.get(k) else {
                    break;
                };
                let wanted = if jobs == 1 && is_fullscreen(rust_root, name) {
                    sf_testkit::slots::slot_count()
                } else {
                    sf_testkit::slots::slots_for_width(window_width(rust_root, name))
                };
                let mut slots = take_machine_slots(wanted);
                println!("[scenarios] running {name} ({}) ...", target.input);
                let mut outcome = play_one(exe, rust_root, target, name);
                if let Some(why) = outcome.environment {
                    // The machine's fault, not the code under test's: give the slots back, wait for
                    // the other windows to settle, take them again and play once more.
                    println!("[scenarios] {name}: {why}; retrying once after re-acquiring a slot");
                    drop(slots);
                    std::thread::sleep(Duration::from_secs(20));
                    slots = take_machine_slots(wanted);
                    let first_seconds = outcome.seconds;
                    outcome = play_one(exe, rust_root, target, name);
                    outcome.seconds += first_seconds;
                }
                drop(slots);
                if let Some(why) = outcome.environment {
                    outcome.line = format!("{why} (twice; not a failure of the code under test)");
                }
                if outcome.environment.is_none() && matches!(outcome.verdict, Verdict::Pass) {
                    record_duration(rust_root, name, outcome.seconds);
                }
                if let Ok(mut out) = results.lock() {
                    out.push((i, outcome));
                }
            });
        }
    });
    results.into_inner().unwrap_or_default()
}

/// Play the suite with **one warm process per machine slot** (`docs/TESTING.md`, "Warm runner"):
/// the scenarios that start from the loaded Greyfell share a process per slot, which boots and
/// loads the map once; a scenario that cannot share a world keeps its own process, exactly as
/// before. The outcomes keep the script's order.
///
/// The split is `sf_testkit::warm` (a slot takes every `slots`-th scenario, a cold scenario cuts
/// the share and plays alone), and `sf_testkit::warm::WarmBatch` owns the restart: a crash, a
/// hang or a failed reset sends the rest of that batch to fresh processes, one scenario each, so
/// a scenario that dies in a warm process is not tried in another one that dies the same way.
/// A scenario that failed its own steps is reported alone, as today.
fn play_suite_warm(
    exe: &Path,
    rust_root: &Path,
    target: Target<'_>,
    names: &[String],
    jobs: usize,
) -> Vec<Outcome> {
    let proven = warm_proven(rust_root);
    let plan: Vec<sf_testkit::warm::Planned> = names
        .iter()
        .map(|name| {
            let text = scenario_text(rust_root, name).unwrap_or_default();
            let warm = sf_testkit::warmrule::can_be_warm(&text, warm_listed_off(rust_root, name))
                .is_ok()
                && !is_fullscreen(rust_root, name)
                && proven.contains(name);
            sf_testkit::warm::Planned::new(name.clone(), warm)
        })
        .collect();
    let shares = sf_testkit::warm::shares(&plan, jobs);
    println!(
        "[warm] the suite shares the map load: {} warm process(es) of {} scenario(s) ({}, {} cold in their own process)",
        shares.len(),
        plan.iter().filter(|p| p.warm).count(),
        names.len(),
        plan.iter().filter(|p| !p.warm).count()
    );
    let results: Mutex<Vec<(usize, Outcome)>> = Mutex::new(Vec::with_capacity(names.len()));
    let index_of: std::collections::BTreeMap<String, usize> = names
        .iter()
        .enumerate()
        .map(|(i, n)| (n.clone(), i))
        .collect();
    std::thread::scope(|scope| {
        for share in &shares {
            let results = &results;
            let index_of = &index_of;
            scope.spawn(move || {
                let plan = sf_testkit::warm::Plan::of(share);
                for (k, batch) in plan.batches.iter().enumerate() {
                    let warm = plan.warm.get(k).copied().unwrap_or(false);
                    let mut outcomes = if warm {
                        play_warm_batch(exe, rust_root, target, batch)
                    } else {
                        play_cold_one(
                            exe,
                            rust_root,
                            target,
                            batch.first().map_or("", String::as_str),
                        )
                    };
                    let mut rows: Vec<(usize, Outcome)> = Vec::new();
                    for outcome in outcomes.drain(..) {
                        if let Some(i) = index_of.get(&outcome.name) {
                            rows.push((*i, outcome));
                        }
                    }
                    // A warm batch's scenarios that never printed a line (the process died
                    // before them) play again, one process each: nothing is silently skipped.
                    let played: std::collections::BTreeSet<String> =
                        rows.iter().map(|(_, o)| o.name.clone()).collect();
                    for name in batch.iter().filter(|n| !played.contains(*n)) {
                        for mut outcome in play_cold_one(exe, rust_root, target, name) {
                            outcome.line = format!(
                                "{} (cold: the warm process ended before it)",
                                outcome.line
                            );
                            if let Some(i) = index_of.get(name) {
                                rows.push((*i, outcome));
                            }
                        }
                    }
                    if let Ok(mut out) = results.lock() {
                        out.extend(rows);
                    }
                }
            });
        }
    });
    let mut rows = results.into_inner().unwrap_or_default();
    rows.sort_by_key(|(i, _)| *i);
    rows.into_iter().map(|(_, o)| o).collect()
}

/// Play one scenario in its own process: the machine slots, the retry after a device error and
/// the duration record a warm batch's process does not take (it holds its slots while it plays).
fn play_cold_one(exe: &Path, rust_root: &Path, target: Target<'_>, name: &str) -> Vec<Outcome> {
    let wanted = if is_fullscreen(rust_root, name) {
        sf_testkit::slots::slot_count()
    } else {
        sf_testkit::slots::slots_for_width(window_width(rust_root, name))
    };
    let mut slots = take_machine_slots(wanted);
    println!("[scenarios] running {name} ({}) ...", target.input);
    let mut outcome = play_one(exe, rust_root, target, name);
    if let Some(why) = outcome.environment {
        println!("[scenarios] {name}: {why}; retrying once after re-acquiring a slot");
        drop(slots);
        std::thread::sleep(Duration::from_secs(20));
        slots = take_machine_slots(wanted);
        let first_seconds = outcome.seconds;
        outcome = play_one(exe, rust_root, target, name);
        outcome.seconds += first_seconds;
    }
    drop(slots);
    if let Some(why) = outcome.environment {
        outcome.line = format!("{why} (twice; not a failure of the code under test)");
    }
    if outcome.environment.is_none() && matches!(outcome.verdict, Verdict::Pass) {
        record_duration(rust_root, name, outcome.seconds);
    }
    vec![outcome]
}

/// Play `batch` in one warm process: the first name is its `--scenario`, the rest come from the
/// batch file. Returns one outcome per scenario the process reported.
fn play_warm_batch(
    exe: &Path,
    rust_root: &Path,
    target: Target<'_>,
    batch: &[String],
) -> Vec<Outcome> {
    let Some(first) = batch.first() else {
        return Vec::new();
    };
    let wanted = sf_testkit::slots::slots_for_width(window_width(rust_root, first));
    let slots = take_machine_slots(wanted);
    println!(
        "[warm] one process, {} scenario(s), {} first ({}) ...",
        batch.len(),
        first,
        target.input
    );
    let batch_file = rust_root
        .join("target")
        .join("scenario-warm")
        .join(format!("{}.txt", safe_file_name(first)));
    if let Some(parent) = batch_file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let mut text = String::new();
    for name in batch {
        text.push_str(name);
        text.push('\n');
    }
    if let Err(e) = std::fs::write(&batch_file, text) {
        drop(slots);
        return vec![Outcome {
            name: first.clone(),
            verdict: Verdict::Fail,
            line: format!("scenario {first}: FAIL: warm batch file: {e}"),
            tail: String::new(),
            seconds: 0.0,
            environment: None,
        }];
    }
    // The limit of the whole chain: every scenario's own limit, so one hang cannot hold the
    // others to the first's budget.
    let limit: Duration = batch
        .iter()
        .map(|n| scenario_limit(rust_root, n))
        .sum::<Duration>()
        .max(Duration::from_secs(60));
    let run = play_one_warm(exe, rust_root, target, first, &batch_file, limit);
    drop(slots);
    let mut outcomes: Vec<Outcome> = run
        .reported
        .into_iter()
        .map(|(name, verdict, line)| Outcome {
            name,
            verdict,
            line,
            tail: run.tail.clone(),
            seconds: run.seconds / batch.len().max(1) as f64,
            environment: run.environment,
        })
        .collect();
    if outcomes.is_empty() {
        // The process printed no result at all: the first scenario is the one that died.
        outcomes.push(Outcome {
            name: first.clone(),
            verdict: run.verdict,
            line: run.line,
            tail: run.tail,
            seconds: run.seconds,
            environment: run.environment,
        });
    }
    for outcome in &outcomes {
        if outcome.environment.is_none() && matches!(outcome.verdict, Verdict::Pass) {
            record_duration(rust_root, &outcome.name, outcome.seconds);
        }
    }
    outcomes
}

/// What one warm process did.
struct WarmOutcome {
    /// Every scenario it reported, in the order it printed them.
    reported: Vec<(String, Verdict, String)>,
    /// The process' own verdict when it printed no scenario line.
    verdict: Verdict,
    line: String,
    tail: String,
    seconds: f64,
    environment: Option<&'static str>,
}

/// Play a warm batch: `exe run --scenario FIRST --warm FILE`, one process and one window for
/// every scenario the file lists. `OPENFORCE_SCENARIOS` names this checkout's folder, as for
/// every other scenario run.
fn play_one_warm(
    exe: &Path,
    rust_root: &Path,
    target: Target<'_>,
    first: &str,
    batch_file: &Path,
    limit: Duration,
) -> WarmOutcome {
    let started = Instant::now();
    let scenarios_dir = scenario_folder(rust_root);
    // The batch can only share the world of the `# env` fixture the first scenario names: a
    // scenario with its own is cold, so the first one's is the run's.
    let extra_env = scenario_env(
        &scenario_text(rust_root, first).unwrap_or_default(),
        &scenarios_dir,
    );
    for (_, path) in &extra_env {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    let mut command = Command::new(exe);
    command
        .envs(extra_env)
        .env("OPENFORCE_SCENARIOS", &scenarios_dir)
        .args(["run", "--scenario", first, "--input", target.input])
        .args(["--run-dir", &format!("target/{}", target.run_root)])
        .args([
            "--save-dir",
            &format!("target/{}/{first}/save", target.run_root),
        ])
        .arg("--warm")
        .arg(batch_file)
        .env("OPENFORCE_HANDOVER", "end")
        .env("SPELLFORCE_INSTALL", target.install)
        .env_remove("SPELLFORCE_CORPUS")
        .current_dir(rust_root)
        .stdin(Stdio::null());
    if let Some(corpus) = target.corpus {
        command.env("SPELLFORCE_CORPUS", corpus);
    }
    // A warm batch is only made of scenarios that start from the install's own Greyfell, so the
    // converted game folder is never one: the plain rule of a cold run without it.
    command
        .env_remove(sf_install::GAMEDATA_ENV)
        .env(sf_install::NO_PER_USER_GAMEDATA_ENV, "1");
    if target.no_audio {
        command.arg("--no-audio");
    }
    let out = run_limited(&mut command, limit);
    let mut environment = None;
    let tail = match out {
        Ok(Ran::Done {
            success,
            code,
            stderr,
        }) => {
            if !success {
                environment = sf_testkit::slots::gpu_environment_failure(code, &stderr);
            }
            stderr
        }
        Ok(Ran::TimedOut { stderr }) => format!(
            "scenario {first}: FAIL: the warm process timed out after {:.0} s (killed)\n{stderr}",
            limit.as_secs_f64()
        ),
        Err(e) => format!("cannot start {}: {e}", exe.display()),
    };
    let reported = warm_reports(&tail);
    let verdict = if reported.is_empty() {
        verdict(false, &tail)
    } else if reported.iter().any(|(_, v, _)| fails_the_run(v)) {
        Verdict::Fail
    } else {
        Verdict::Pass
    };
    WarmOutcome {
        reported,
        verdict,
        line: tail
            .lines()
            .rev()
            .find(|l| l.contains("scenario "))
            .unwrap_or("")
            .to_string(),
        tail,
        seconds: started.elapsed().as_secs_f64(),
        environment,
    }
}

/// The scenario results a warm process printed: one `scenario <name>: PASS|FAIL|KNOWN FAILURE|
/// FIXED|SKIP` line per scenario it played, in order. A name is reported once (its first line).
fn warm_reports(stderr: &str) -> Vec<(String, Verdict, String)> {
    let mut out: Vec<(String, Verdict, String)> = Vec::new();
    for line in stderr.lines() {
        if !line.starts_with("scenario ") {
            continue;
        }
        let Some((name, rest)) = line["scenario ".len()..].split_once(": ") else {
            continue;
        };
        let name = name.trim();
        if name.is_empty() || name.contains(' ') {
            continue;
        }
        if !(rest.starts_with("PASS")
            || rest.starts_with("FAIL")
            || rest.starts_with("SKIP")
            || rest.starts_with("KNOWN FAILURE")
            || rest.starts_with("FIXED"))
        {
            continue;
        }
        if out.iter().any(|(n, _, _)| n == name) {
            continue;
        }
        // The process' own exit status is one for the whole batch; each line's own word says how
        // that scenario ended.
        let v = if line.contains("KNOWN FAILURE") {
            Verdict::KnownFailure
        } else if line.contains(": FIXED:") {
            Verdict::Fixed
        } else if line.contains(": SKIP:") {
            Verdict::Skip
        } else if line.contains(": FAIL:") || line.contains(": FAILED:") {
            Verdict::Fail
        } else {
            Verdict::Pass
        };
        out.push((name.to_string(), v, line.to_string()));
    }
    out
}

/// The scenarios proven to play in a warm process: the names of
/// `apps/openforce/scenarios/warm-proven.txt` (a comment and a trailing `# why` on each line are
/// skipped). Only a scenario whose captures and step ticks are identical warm and cold is there
/// (`docs/TESTING.md`, "Warm runner"); the rest keep their own process, so the suite stays exact.
fn warm_proven(rust_root: &Path) -> std::collections::BTreeSet<String> {
    let path = rust_root
        .join("apps")
        .join("openforce")
        .join("scenarios")
        .join("warm-proven.txt");
    let Ok(text) = std::fs::read_to_string(path) else {
        return std::collections::BTreeSet::new();
    };
    text.lines()
        .map(|l| l.split('#').next().unwrap_or("").trim())
        .filter(|l| !l.is_empty())
        .map(str::to_string)
        .collect()
}

/// `set warm off` in a scenario's own file: it keeps its own process whatever the rule says
/// (`docs/TESTING.md`, the `warm: off` list).
fn warm_listed_off(rust_root: &Path, name: &str) -> bool {
    scenario_text(rust_root, name)
        .map(|t| t.lines().any(|l| l.trim().starts_with("set warm off")))
        .unwrap_or(false)
}

/// A scenario name as a file name for a batch file.
fn safe_file_name(name: &str) -> String {
    name.chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .collect()
}

/// `group` with the scenarios of the longest last wall time first; the unmeasured ones last, in
/// their given order (the sort is stable).
fn longest_first<'a>(
    group: &[(usize, &'a String)],
    known: &std::collections::BTreeMap<String, f64>,
) -> Vec<(usize, &'a String)> {
    let mut ordered = group.to_vec();
    ordered.sort_by(|a, b| {
        let (da, db) = (known.get(a.1.as_str()), known.get(b.1.as_str()));
        db.partial_cmp(&da).unwrap_or(std::cmp::Ordering::Equal)
    });
    ordered
}

/// Where each scenario's last measured wall time is kept (the schedule's order).
fn durations_path(rust_root: &Path) -> PathBuf {
    rust_root.join("target").join("scenario-durations.json")
}

/// The last wall time of each scenario, seconds; empty when nothing was measured yet.
fn load_durations(rust_root: &Path) -> std::collections::BTreeMap<String, f64> {
    std::fs::read_to_string(durations_path(rust_root))
        .ok()
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// The durations a `--list` estimate reads: this tree's own, else the one the build directory
/// carries (a lane's `CARGO_TARGET_DIR` may hold the lead's last run). Empty when neither exists.
fn list_durations(rust_root: &Path) -> std::collections::BTreeMap<String, f64> {
    let own = load_durations(rust_root);
    if !own.is_empty() {
        return own;
    }
    std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .map(|dir| dir.join("scenario-durations.json"))
        .and_then(|path| std::fs::read_to_string(path).ok())
        .and_then(|t| serde_json::from_str(&t).ok())
        .unwrap_or_default()
}

/// Remember `seconds` as `name`'s wall time. Several scenarios finish at once, so the file is
/// re-read and written under one lock; a failed write only costs the next run its order.
fn record_duration(rust_root: &Path, name: &str, seconds: f64) {
    static LOCK: Mutex<()> = Mutex::new(());
    let _guard = LOCK.lock();
    let mut all = load_durations(rust_root);
    all.insert(name.to_string(), (seconds * 10.0).round() / 10.0);
    if let Ok(text) = serde_json::to_string_pretty(&all) {
        let _ = std::fs::write(durations_path(rust_root), text);
    }
}

/// How long a scenario may run beyond its own `set timeout` before it is killed.
const TIMEOUT_MARGIN: Duration = Duration::from_secs(600);
/// The wall-clock limit of a scenario that sets no timeout of its own.
const DEFAULT_LIMIT: Duration = Duration::from_secs(3600);

/// The `set timeout` of a scenario script, in seconds (`600`, `900s`, `1500ms`).
fn script_timeout(text: &str) -> Option<f64> {
    text.lines().find_map(|l| {
        let rest = l.trim().strip_prefix("set timeout")?;
        let token = rest.split_whitespace().next()?;
        if let Some(ms) = token.strip_suffix("ms") {
            return ms.parse::<f64>().ok().map(|v| v / 1000.0);
        }
        token.trim_end_matches('s').parse::<f64>().ok()
    })
}

/// The wall-clock limit for one scenario: its own timeout plus a margin, else the default.
fn limit_for(text: Option<&str>) -> Duration {
    match text.and_then(script_timeout) {
        Some(s) if s.is_finite() && s >= 0.0 => Duration::from_secs_f64(s) + TIMEOUT_MARGIN,
        _ => DEFAULT_LIMIT,
    }
}

fn scenario_limit(rust_root: &Path, name: &str) -> Duration {
    let text = std::fs::read_to_string(
        rust_root
            .join("apps")
            .join("openforce")
            .join("scenarios")
            .join(format!("{name}.scn")),
    )
    .ok();
    limit_for(text.as_deref())
}

/// The environment a scenario file asks for in its header: lines `# env NAME=relative/path`, the
/// path taken from the scenarios folder (`apps/openforce/scenarios`) and made absolute, so a
/// scenario that needs a fixture root (`OPENFORCE_MODS_ROOT`) runs the same in the suite.
fn scenario_env(text: &str, scenarios_dir: &Path) -> Vec<(String, PathBuf)> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("# env "))
        .filter_map(|rest| rest.trim().split_once('='))
        .map(|(k, v)| (k.trim().to_string(), scenarios_dir.join(v.trim())))
        .collect()
}

/// The run-dir root of the install path (`--packed`).
const PACKED_RUN_ROOT: &str = "scenario-runs-packed";

/// The variable that names the converted game folder for the scenarios that need one.
const GOLDEN_GAMEDATA_ENV: &str = "OPENFORCE_GOLDEN_GAMEDATA";

/// Why a scenario needs a converted game folder, or `None`. The references are taken from the
/// install alone, so only a scenario whose own lines say it needs the folder gets one: HD
/// textures or HD models switched on, a `# requires gamedata:` line, or `set gamedata needed`.
fn needs_gamedata(text: &str) -> Option<&str> {
    text.lines().map(str::trim).find(|line| {
        if line.starts_with("# requires gamedata:") {
            return true;
        }
        let mut words = line.split_whitespace();
        words.next() == Some("set")
            && matches!(
                (words.next(), words.next()),
                (Some("hdtextures" | "hdmodels"), Some("on"))
                    | (Some("normalmaps"), Some("generated" | "on"))
                    | (Some("gamedata"), Some("needed"))
            )
    })
}

/// Which converted game folder a scenario run is given.
#[derive(Debug, PartialEq, Eq)]
enum RunGamedata {
    /// The install path (`--packed`): the game's own lookup, as a player's launch has it.
    Lookup,
    /// None: `OPENFORCE_GAMEDATA` and the per-user cache are taken away.
    None,
    /// The folder `OPENFORCE_GOLDEN_GAMEDATA` names.
    Folder(PathBuf),
}

/// The folder rule for one scenario; `Err` is the reason it cannot be played.
fn run_gamedata(text: &str, packed: bool, golden: Option<PathBuf>) -> Result<RunGamedata, String> {
    if packed {
        return Ok(RunGamedata::Lookup);
    }
    let Some(line) = needs_gamedata(text) else {
        return Ok(RunGamedata::None);
    };
    let line = line.split("::").next().unwrap_or(line).trim();
    match golden {
        Some(dir) if dir.is_dir() => Ok(RunGamedata::Folder(dir)),
        Some(dir) => Err(format!(
            "{GOLDEN_GAMEDATA_ENV} names {}, which is not a folder (`{line}`)",
            dir.display()
        )),
        None => Err(format!(
            "needs a converted game folder (`{line}`): name it with {GOLDEN_GAMEDATA_ENV}"
        )),
    }
}

/// The first prerequisite a scenario's header names that this machine lacks, as a reason, or
/// `None` when every one is met. Header lines (the reason after `::` is printed on the SKIP line):
/// - `# requires file:<path from the Rust root> :: <why>` - the path must exist;
/// - `# requires gamedata:<sub folder> :: <why>` - the run's curated game folder
///   ([`run_gamedata`]; for `--packed` the one the game's own lookup picks) must hold that sub
///   folder with a file in it;
/// - `# requires sound :: <why>` - the run keeps the sound (`sound` is false in every run but the
///   `--packed` one, which passes no `--no-audio`).
fn unmet_requirement(
    text: &str,
    rust_root: &Path,
    install: &Path,
    exe: &Path,
    sound: bool,
    gamedata: &RunGamedata,
) -> Option<String> {
    for line in text.lines() {
        let Some(rest) = line.trim().strip_prefix("# requires ") else {
            continue;
        };
        let (what, why) = rest.split_once("::").unwrap_or((rest, ""));
        let (what, why) = (what.trim(), why.trim());
        let missing = if what == "sound" {
            (!sound).then(|| "the run is silent (--no-audio); play it with --packed".to_string())
        } else if let Some(path) = what.strip_prefix("file:") {
            let p = rust_root.join(path.trim());
            (!p.exists()).then(|| format!("{} is absent", p.display()))
        } else if let Some(sub) = what.strip_prefix("gamedata:") {
            let dir = match gamedata {
                RunGamedata::Lookup => {
                    let config = sf_install::default_config_path();
                    sf_install::gamedata(Some(install), exe.parent(), config.as_deref())
                }
                RunGamedata::None => None,
                RunGamedata::Folder(dir) => Some(dir.clone()),
            };
            let sub = sub.trim();
            let has = dir.as_ref().is_some_and(|d| gamedata_has(d, sub));
            (!has).then(|| match dir {
                Some(d) => format!(
                    "the curated game folder {} has no {sub}/ and no {sub}.ofpak",
                    d.display()
                ),
                None => "no curated game folder (OPENFORCE_GAMEDATA, the setup's output)".into(),
            })
        } else {
            Some(format!("unknown requirement `{what}`"))
        };
        if let Some(m) = missing {
            return Some(format!("{m} ({why})"));
        }
    }
    None
}

/// Whether a curated game folder serves a family: a loose `<folder>/` holding a file, or the
/// installer's "Pack data folders" form `<folder>.ofpak` whose entries start with `<folder>/` -
/// the two sources `sf_assets::gamedata::mount_folder_pack` serves.
fn gamedata_has(dir: &Path, folder: &str) -> bool {
    let loose = std::fs::read_dir(dir.join(folder))
        .map(|mut it| it.next().is_some())
        .unwrap_or(false);
    if loose {
        return true;
    }
    let pack = dir.join(format!("{folder}.{}", sf_pack::PACK_EXTENSION));
    let strip = format!("{folder}/");
    sf_pack::Archive::open(&pack)
        .map(|archive| archive.entries().iter().any(|e| e.name.starts_with(&strip)))
        .unwrap_or(false)
}

/// The command a scenario's header asks to run before the play when a folder its `# env` lines
/// name is missing: a line `# prepare <program> <args...>` (whitespace-separated, no quoting). The
/// fixture of `ui_races789` is generated by an ignored test; without this the scenario failed on
/// every machine that had not run the generator by hand.
fn scenario_prepare(text: &str) -> Option<Vec<String>> {
    text.lines()
        .filter_map(|l| l.trim().strip_prefix("# prepare "))
        .map(|rest| {
            rest.split_whitespace()
                .map(str::to_string)
                .collect::<Vec<_>>()
        })
        .find(|v| !v.is_empty())
}

/// Run a scenario's `# prepare` command once when one of its `# env` folders does not exist.
fn prepare_env_fixture(
    scenarios_dir: &Path,
    name: &str,
    rust_root: &Path,
    install: &Path,
    corpus: Option<&Path>,
) -> Result<(), String> {
    let Ok(text) = std::fs::read_to_string(scenarios_dir.join(format!("{name}.scn"))) else {
        return Ok(());
    };
    let Some(command) = scenario_prepare(&text) else {
        return Ok(());
    };
    if scenario_env(&text, scenarios_dir)
        .iter()
        .all(|(_, p)| p.exists())
    {
        return Ok(());
    }
    let Some((program, args)) = command.split_first() else {
        return Ok(());
    };
    let mut fixture = Command::new(program);
    fixture
        .args(args)
        .env("SPELLFORCE_INSTALL", install)
        .env_remove("SPELLFORCE_CORPUS")
        .current_dir(rust_root)
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    if let Some(corpus) = corpus {
        fixture.env("SPELLFORCE_CORPUS", corpus);
    }
    let status = fixture
        .status()
        .map_err(|e| format!("`{}` did not start: {e}", command.join(" ")))?;
    if !status.success() {
        return Err(format!("`{}` failed ({status})", command.join(" ")));
    }
    for (key, path) in scenario_env(&text, scenarios_dir) {
        if !path.exists() {
            return Err(format!(
                "{key}: {} still missing after `{}`",
                path.display(),
                command.join(" ")
            ));
        }
    }
    Ok(())
}

/// How a limited child ended.
enum Ran {
    Done {
        success: bool,
        code: Option<i32>,
        stderr: String,
    },
    TimedOut {
        stderr: String,
    },
}

/// Run a command with its stderr captured and a wall-clock limit; past the limit the whole
/// process tree is killed. Once the command itself has ended, a child it left behind may still
/// hold the inherited stderr pipe open; the reader is given a short grace and then abandoned, so
/// one such orphan cannot hang the whole scenario suite.
fn run_limited(cmd: &mut Command, limit: Duration) -> std::io::Result<Ran> {
    use std::io::Read;
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Mutex};
    let mut child = cmd.stdout(Stdio::null()).stderr(Stdio::piped()).spawn()?;
    let mut pipe = child.stderr.take();
    let collected = Arc::new(Mutex::new(Vec::new()));
    let finished = Arc::new(AtomicBool::new(false));
    let reader_collected = Arc::clone(&collected);
    let reader_finished = Arc::clone(&finished);
    let reader = std::thread::spawn(move || {
        let mut buf = [0u8; 8192];
        if let Some(p) = pipe.as_mut() {
            loop {
                match p.read(&mut buf) {
                    Ok(0) | Err(_) => break,
                    Ok(n) => {
                        let Some(chunk) = buf.get(..n) else {
                            continue;
                        };
                        reader_collected
                            .lock()
                            .unwrap_or_else(|p| p.into_inner())
                            .extend_from_slice(chunk);
                    }
                }
            }
        }
        reader_finished.store(true, Ordering::SeqCst);
    });
    let started = Instant::now();
    let status = loop {
        if let Some(st) = child.try_wait()? {
            break Some(st);
        }
        if started.elapsed() >= limit {
            kill_tree(&mut child);
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    // The reader normally reaches EOF as soon as the child ends; a descendant that inherited
    // stderr can hold it open for minutes. Wait briefly for the complete text, then take what
    // has been read and leave the blocked reader detached.
    let grace = Duration::from_secs(2);
    let until = Instant::now() + grace;
    while !finished.load(Ordering::SeqCst) && Instant::now() < until {
        std::thread::sleep(Duration::from_millis(10));
    }
    if finished.load(Ordering::SeqCst) {
        let _ = reader.join();
    }
    let bytes = collected.lock().unwrap_or_else(|p| p.into_inner()).clone();
    let stderr = String::from_utf8_lossy(&bytes).into_owned();
    Ok(match status {
        Some(st) => Ran::Done {
            success: st.success(),
            code: st.code(),
            stderr,
        },
        None => Ran::TimedOut { stderr },
    })
}

/// What a scenario's save fixture is: ready to read, or skipped because the machine has no retail
/// saves for the recipe (a run without the retail saves then passes, it does not fail).
#[derive(Debug)]
enum Fixture {
    Ready,
    Skipped(String),
}

/// The part of a save file name after the `~` (`<player>~<label>.sav`), extension included.
fn save_suffix(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .and_then(|n| n.split_once('~').map(|(_, label)| label.to_string()))
        .unwrap_or_else(|| "save.sav".to_string())
}

/// A save file's own name.
fn save_file_name(path: &Path) -> String {
    path.file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("save.sav")
        .to_string()
}

/// The base-campaign saves of the local retail folders, grouped by player name (folders the
/// add-ons keep their saves in are skipped: the base list does not show them).
fn retail_saves(roots: &[PathBuf]) -> Vec<(String, Vec<PathBuf>)> {
    let mut heroes: Vec<(String, Vec<PathBuf>)> = Vec::new();
    for root in roots {
        let Ok(read) = std::fs::read_dir(root) else {
            continue;
        };
        for entry in read.flatten() {
            let path = entry.path();
            if !path.is_file()
                || !path
                    .extension()
                    .and_then(|e| e.to_str())
                    .is_some_and(|e| e.eq_ignore_ascii_case("sav"))
            {
                continue;
            }
            let Some((hero, _)) = path
                .file_name()
                .and_then(|n| n.to_str())
                .and_then(|n| n.split_once('~'))
            else {
                continue;
            };
            let hero = hero.to_string();
            match heroes
                .iter_mut()
                .find(|(h, _)| h.eq_ignore_ascii_case(&hero))
            {
                Some((_, files)) => {
                    if !files.contains(&path) {
                        files.push(path);
                    }
                }
                None => heroes.push((hero, vec![path])),
            }
        }
    }
    // A folder's own order is not a rule to depend on: the fixture's first two files are the
    // alphabetically first two.
    for (_, files) in heroes.iter_mut() {
        files.sort();
    }
    heroes.sort_by_key(|(h, _)| h.to_lowercase());
    heroes
}

/// Build the save fixture a scenario reads (`set save_fixture DIR`, kb-r63c item 1) when it is
/// missing: copies of the local retail saves, so the scenario lists the same files in every run
/// and none of the machine's own. The recipe is the fixture folder's name:
///
/// * `loadmenu` - the hero with the most base-campaign saves in the read-only part (two of them,
///   so the hero's list has two rows), the writable part empty;
/// * `delete` - that hero renamed to `ZZDelete` (two game saves, and its character save when the
///   install has one) in the writable part, and one other hero's save as the read-only source
///   the screen refuses to delete.
///
/// Both the fixture and the run's save root lie under `target/`; nothing outside it is written
/// or cleared (the r63b attempt cleared the player's own save folder when `--save-dir` was
/// absent; the run now always passes an explicit root and the app refuses any other).
fn ensure_save_fixture(
    scenarios_dir: &Path,
    name: &str,
    rust_root: &Path,
    install: &Path,
) -> Result<Fixture, String> {
    let roots = retail_roots(install);
    ensure_save_fixture_from(
        scenarios_dir,
        name,
        rust_root,
        &roots,
        &install.join("save").join("CHAR"),
    )
}

/// The `save` folders of the owner's portable install beside the checkout: in its game folder
/// `sf1` (SETUP-01-25), then beside the exe (the older layout).
fn owner_save_folders(rust_root: &Path) -> impl Iterator<Item = PathBuf> + '_ {
    rust_root.ancestors().skip(1).take(6).flat_map(|base| {
        let install = base.join("OpenForce");
        [install.join("sf1").join("save"), install.join("save")]
    })
}

/// The local folders the fixtures copy from: the player's own save folder first, the install's
/// `save\` second.
fn retail_roots(install: &Path) -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME")) {
        roots.push(
            PathBuf::from(home)
                .join("Documents")
                .join("SpellForce")
                .join("SAVE"),
        );
    }
    roots.push(install.join("save"));
    roots
}

/// [`ensure_save_fixture`] over explicit source folders, so a test can hand it a scratch tree.
fn ensure_save_fixture_from(
    scenarios_dir: &Path,
    name: &str,
    rust_root: &Path,
    roots: &[PathBuf],
    char_dir: &Path,
) -> Result<Fixture, String> {
    let text = std::fs::read_to_string(scenarios_dir.join(format!("{name}.scn")))
        .map_err(|e| format!("{name}.scn: {e}"))?;
    let Some(given) = text
        .lines()
        .map(str::trim)
        .find_map(|l| l.strip_prefix("set save_fixture "))
    else {
        return Ok(Fixture::Ready);
    };
    let given = given.trim();
    let target = rust_root.join("target");
    let fixture = if Path::new(given).is_absolute() {
        PathBuf::from(given)
    } else {
        rust_root.join(given)
    };
    // The fixture lives under target/ and nowhere else.
    let relative = fixture.strip_prefix(&target).map_err(|_| {
        format!("save fixture {given}: outside target/ (a fixture lives under target/)")
    })?;
    if relative
        .components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
    {
        return Err(format!("save fixture {given}: '..' leaves target/"));
    }
    if fixture.join("own").is_dir() {
        return Ok(Fixture::Ready);
    }
    let recipe = fixture
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string();
    let heroes = retail_saves(roots);
    let copy = |from: &Path, to: &Path| -> Result<(), String> {
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        std::fs::copy(from, to)
            .map(|_| ())
            .map_err(|e| format!("{} -> {}: {e}", from.display(), to.display()))
    };
    // The first `count` files, under their own names: the file name is what the screen lists
    // (`<player>~<label>.sav`), so a prefix would make a second hero of the same player.
    let numbered = |files: &[PathBuf], count: usize| -> Vec<(PathBuf, String)> {
        files
            .iter()
            .take(count)
            .map(|f| (f.clone(), save_file_name(f)))
            .collect()
    };
    match recipe.as_str() {
        "loadmenu" => {
            let Some((_, files)) = heroes
                .iter()
                .max_by_key(|(_, f)| f.len())
                .filter(|(_, f)| f.len() >= 2)
            else {
                return Ok(Fixture::Skipped(
                    "no local hero has two base-campaign saves to copy".to_string(),
                ));
            };
            std::fs::create_dir_all(fixture.join("own"))
                .map_err(|e| format!("{}: {e}", fixture.display()))?;
            for (from, name) in numbered(files, 2) {
                copy(&from, &fixture.join("readonly").join(name))?;
            }
            Ok(Fixture::Ready)
        }
        "delete" => {
            let Some((hero, files)) = heroes
                .iter()
                .max_by_key(|(_, f)| f.len())
                .filter(|(_, f)| f.len() >= 2)
            else {
                return Ok(Fixture::Skipped(
                    "no local hero has two base-campaign saves to copy".to_string(),
                ));
            };
            std::fs::create_dir_all(fixture.join("own"))
                .map_err(|e| format!("{}: {e}", fixture.display()))?;
            for (from, _) in numbered(files, 2) {
                copy(
                    &from,
                    &fixture
                        .join("own")
                        .join(format!("ZZDelete~{}", save_suffix(&from))),
                )?;
            }
            // Its character save, when the install keeps one: the hero block of the same name.
            if let Ok(read) = std::fs::read_dir(char_dir) {
                if let Some(from) = read.flatten().map(|e| e.path()).find(|p| {
                    p.file_name()
                        .and_then(|n| n.to_str())
                        .and_then(|n| n.split_once('~'))
                        .is_some_and(|(h, _)| h.eq_ignore_ascii_case(hero))
                }) {
                    copy(
                        &from,
                        &fixture
                            .join("own")
                            .join("char")
                            .join(format!("ZZDelete~{}", save_suffix(&from))),
                    )?;
                }
            }
            // One other hero as the read-only source: its saves cannot be deleted (the refusal).
            // It is renamed `ZZReadonly`, so it sorts after `ZZDelete` and the screen still
            // starts on the fixture hero.
            if let Some((_, other)) = heroes.iter().find(|(h, _)| !h.eq_ignore_ascii_case(hero)) {
                if let Some(from) = other.first() {
                    copy(
                        from,
                        &fixture
                            .join("readonly")
                            .join(format!("ZZReadonly~{}", save_suffix(from))),
                    )?;
                }
            }
            Ok(Fixture::Ready)
        }
        // A hero the add-on's import panel offers (triage27a): the panel lists **savegames**
        // of level 25 and up (SAVE-01-64, SAVE-01-75), and the install ships none. The savegame
        // copied is the largest named retail one of the base campaign (a late game, so a high
        // level). `importhero`: the read-only part is the install's shipped `save\` (what a run
        // without a fixture lists) with the savegame in its `campaign2\`, so the base
        // campaign's own list is as without it. `importown`: the savegame lies in the run's own
        // save root, where OpenForce writes a player's heroes. `importboth`: one row of each of the
        // list's two passes - the savegame in the read-only root (the base folder) and, as hero
        // `ZZSecond`, in its `campaign2\`.
        "importhero" | "importown" | "importboth" => {
            let size = |p: &PathBuf| p.metadata().map(|m| m.len()).unwrap_or(0);
            let found = heroes
                .iter()
                .flat_map(|(_, files)| files)
                .filter(|p| {
                    let label = save_suffix(p).to_ascii_uppercase();
                    !label.starts_with("AUTOSAVE") && !label.starts_with("QUICKSAVE")
                })
                .max_by_key(|p| (size(p), (*p).clone()));
            let Some(from) = found else {
                return Ok(Fixture::Skipped(
                    "no local retail savegame of the base campaign to import".to_string(),
                ));
            };
            std::fs::create_dir_all(fixture.join("own"))
                .map_err(|e| format!("{}: {e}", fixture.display()))?;
            if recipe == "importown" {
                copy(from, &fixture.join("own").join(save_file_name(from)))?;
                return Ok(Fixture::Ready);
            }
            if recipe == "importboth" {
                let readonly = fixture.join("readonly");
                copy(from, &readonly.join(save_file_name(from)))?;
                let second = format!("ZZSecond~{}", save_suffix(from));
                copy(from, &readonly.join("campaign2").join(second))?;
                return Ok(Fixture::Ready);
            }
            let shipped = char_dir.parent().unwrap_or(char_dir);
            let mut stack = vec![shipped.to_path_buf()];
            while let Some(dir) = stack.pop() {
                for path in std::fs::read_dir(&dir)
                    .into_iter()
                    .flatten()
                    .flatten()
                    .map(|e| e.path())
                {
                    if path.is_dir() {
                        stack.push(path);
                    } else if let Ok(rel) = path.strip_prefix(shipped) {
                        copy(&path, &fixture.join("readonly").join(rel))?;
                    }
                }
            }
            copy(
                from,
                &fixture
                    .join("readonly")
                    .join("campaign2")
                    .join(save_file_name(from)),
            )?;
            Ok(Fixture::Ready)
        }
        // A retail save on Eloni (perf2-final, `perf_orders_o25b`): the first `*~002_eloni.sav`
        // of the player's own save folder or the install's, copied as `udo~002_eloni.sav`. A
        // machine without one skips the run.
        "perf2-fixture" => {
            let found = roots.iter().find_map(|root| {
                let mut hits: Vec<PathBuf> = std::fs::read_dir(root)
                    .ok()?
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.file_name()
                            .and_then(|n| n.to_str())
                            .is_some_and(|n| n.to_ascii_lowercase().ends_with("~002_eloni.sav"))
                    })
                    .collect();
                // The owner's own `udo~` save first (the one the freeze was reported on).
                hits.sort_by_key(|p| {
                    let udo = p
                        .file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with("udo~"));
                    (!udo, p.clone())
                });
                hits.into_iter().next()
            });
            let Some(from) = found else {
                return Ok(Fixture::Skipped(
                    "no retail save on Eloni (`*~002_eloni.sav`) to copy".to_string(),
                ));
            };
            copy(&from, &fixture.join("own").join("udo~002_eloni.sav"))?;
            Ok(Fixture::Ready)
        }
        // The owner's Greyfell save (r67, `liannon_troops_r67_load`): a copy of
        // `Aaargh~000_Greyfell.sav` from `OPENFORCE_OWNER_GREYFELL`, `target/script-r67/owner/`
        // or the player's OpenForce save folder. Read only; a machine without it skips the run.
        "owner_greyfell" => {
            let file = "Aaargh~000_Greyfell.sav";
            let mut from: Vec<PathBuf> = Vec::new();
            if let Some(p) = std::env::var_os("OPENFORCE_OWNER_GREYFELL") {
                from.push(PathBuf::from(p));
            }
            from.push(
                rust_root
                    .join("target")
                    .join("script-r67")
                    .join("owner")
                    .join(file),
            );
            if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
            {
                from.push(
                    PathBuf::from(home)
                        .join("Documents")
                        .join("OpenForce")
                        .join("SAVE")
                        .join(file),
                );
            }
            let Some(found) = from.into_iter().find(|p| p.is_file()) else {
                return Ok(Fixture::Skipped(format!(
                    "the owner's {file} is not on this machine"
                )));
            };
            copy(&found, &fixture.join("own").join(file))?;
            Ok(Fixture::Ready)
        }
        // The owner's six-race save (races12, `races12_six`): `MicRaving~027_sharrowdale.sav` from
        // `OPENFORCE_OWNER_SIXRACE`, `target/` or the player's OpenForce save folder. Read only.
        "owner_sixrace" => {
            let file = "MicRaving~027_sharrowdale.sav";
            let mut from: Vec<PathBuf> = Vec::new();
            if let Some(p) = std::env::var_os("OPENFORCE_OWNER_SIXRACE") {
                from.push(PathBuf::from(p));
            }
            from.push(rust_root.join("target").join(file));
            if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
            {
                from.push(
                    PathBuf::from(home)
                        .join("Documents")
                        .join("OpenForce")
                        .join("SAVE")
                        .join(file),
                );
            }
            let Some(found) = from.into_iter().find(|p| p.is_file()) else {
                return Ok(Fixture::Skipped(format!(
                    "the owner's {file} is not on this machine"
                )));
            };
            copy(&found, &fixture.join("own").join(file))?;
            Ok(Fixture::Ready)
        }
        // The owner's Eloni and Liannon saves of 2026-11-26 (portalfx20, `portal_effects_guard`):
        // `Mike~002_eloni.sav` (its trailer holds Liannon's dump) and `Mike~001_liannon.sav`, from
        // `OPENFORCE_OWNER_MIKE` (a folder), `target/owner/` or the player's OpenForce save
        // folder. Read only; a machine without them skips the run.
        "owner_mike" => {
            let files = ["Mike~002_eloni.sav", "Mike~001_liannon.sav"];
            let mut roots: Vec<PathBuf> = Vec::new();
            if let Some(p) = std::env::var_os("OPENFORCE_OWNER_MIKE") {
                roots.push(PathBuf::from(p));
            }
            roots.push(rust_root.join("target").join("owner"));
            // The owner's portable install beside the checkout keeps its saves beside the exe.
            roots.extend(owner_save_folders(rust_root));
            if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
            {
                roots.push(
                    PathBuf::from(home)
                        .join("Documents")
                        .join("OpenForce")
                        .join("SAVE"),
                );
            }
            for file in files {
                let Some(found) = roots
                    .iter()
                    .map(|r| r.join(file))
                    .find(|p| p.metadata().is_ok_and(|m| m.len() > 1))
                else {
                    return Ok(Fixture::Skipped(format!(
                        "the owner's {file} is not on this machine"
                    )));
                };
                copy(&found, &fixture.join("own").join(file))?;
            }
            Ok(Fixture::Ready)
        }
        // The owner's Eloni save (settingsload20, `settingsload20`): `Mike~002_eloni.sav` from
        // `OPENFORCE_OWNER_ELONI`, `target/`, the owner's portable install beside the Rust tree
        // (`..\OpenForce\save\`) or the player's OpenForce save folder. Read only.
        "owner_eloni" => {
            let file = "Mike~002_eloni.sav";
            let mut from: Vec<PathBuf> = Vec::new();
            if let Some(p) = std::env::var_os("OPENFORCE_OWNER_ELONI") {
                from.push(PathBuf::from(p));
            }
            from.push(rust_root.join("target").join(file));
            // The owner's install is a portable copy beside the checkout (its saves live beside
            // the exe, not under Documents): `OpenForce\save\` under whichever ancestor holds it
            // (the main checkout and a lane worktree are at different depths).
            from.extend(owner_save_folders(rust_root).map(|dir| dir.join(file)));
            if let Some(home) = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))
            {
                from.push(
                    PathBuf::from(home)
                        .join("Documents")
                        .join("OpenForce")
                        .join("SAVE")
                        .join(file),
                );
            }
            let Some(found) = from.into_iter().find(|p| p.is_file()) else {
                return Ok(Fixture::Skipped(format!(
                    "the owner's {file} is not on this machine"
                )));
            };
            copy(&found, &fixture.join("own").join(file))?;
            Ok(Fixture::Ready)
        }
        other => Err(format!(
            "no recipe for save fixture '{other}' (loadmenu, delete, owner_greyfell, owner_sixrace, owner_mike, owner_eloni)"
        )),
    }
}

/// Kill a child and everything it started (`taskkill /T` on Windows).
fn kill_tree(child: &mut std::process::Child) {
    #[cfg(windows)]
    {
        let _ = Command::new("taskkill")
            .args(["/PID", &child.id().to_string(), "/T", "/F"])
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status();
    }
    let _ = child.kill();
}

/// Play one scenario: its own process, its own window, its own run directory under
/// `target/scenario-runs/<name>/`.
fn play_one(exe: &Path, rust_root: &Path, target: Target<'_>, name: &str) -> Outcome {
    let started = Instant::now();
    let limit = scenario_limit(rust_root, name);
    let install = target.install;
    let corpus = target.corpus;
    let input = target.input;
    let no_audio = target.no_audio;
    let scenarios_dir = rust_root.join("apps").join("openforce").join("scenarios");
    let extra_env = std::fs::read_to_string(scenarios_dir.join(format!("{name}.scn")))
        .map(|t| scenario_env(&t, &scenarios_dir))
        .unwrap_or_default();
    // A scenario's `# env` file (the read audit's log, `OPENFORCE_READ_AUDIT`) lives under
    // `target/`, and a fresh checkout has no such folder: the game cannot create the parent and
    // would silently audit nothing. Make it first.
    for (_, path) in &extra_env {
        if let Some(parent) = path.parent() {
            let _ = std::fs::create_dir_all(parent);
        }
    }
    // A prerequisite the machine lacks is a stated SKIP, never a silent pass and never a failure
    // of the game (`# requires ...` header lines, and the converted game folder).
    let text = std::fs::read_to_string(scenarios_dir.join(format!("{name}.scn"))).ok();
    let golden = std::env::var_os(GOLDEN_GAMEDATA_ENV)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let gamedata = run_gamedata(
        text.as_deref().unwrap_or(""),
        target.run_root == PACKED_RUN_ROOT,
        golden,
    );
    let unmet = match &gamedata {
        Ok(folder) => text
            .as_deref()
            .and_then(|t| unmet_requirement(t, rust_root, install, exe, !target.no_audio, folder)),
        Err(why) => Some(why.clone()),
    };
    if let Some(why) = unmet {
        return Outcome {
            name: name.to_string(),
            verdict: Verdict::Skip,
            line: format!("scenario {name}: SKIP: prerequisite missing: {why}"),
            tail: String::new(),
            seconds: started.elapsed().as_secs_f64(),
            environment: None,
        };
    }
    // A scenario whose `# env` folder is missing builds it first (`# prepare <command>`).
    if let Err(e) = prepare_env_fixture(&scenarios_dir, name, rust_root, install, corpus) {
        return Outcome {
            name: name.to_string(),
            verdict: Verdict::Fail,
            line: format!("scenario {name}: FAIL: fixture: {e}"),
            tail: String::new(),
            seconds: started.elapsed().as_secs_f64(),
            environment: None,
        };
    }
    // A scenario that reads a save fixture (`set save_fixture`, kb-r63c item 1) gets its folder
    // built from the local retail saves the first time; a machine without them skips the run.
    match ensure_save_fixture(&scenarios_dir, name, rust_root, install) {
        Ok(Fixture::Ready) => {}
        Ok(Fixture::Skipped(why)) => {
            return Outcome {
                name: name.to_string(),
                verdict: Verdict::Skip,
                line: format!("scenario {name}: SKIP: save fixture: {why}"),
                tail: String::new(),
                seconds: started.elapsed().as_secs_f64(),
                environment: None,
            };
        }
        Err(e) => {
            return Outcome {
                name: name.to_string(),
                verdict: Verdict::Fail,
                line: format!("scenario {name}: FAIL: save fixture: {e}"),
                tail: String::new(),
                seconds: started.elapsed().as_secs_f64(),
                environment: None,
            }
        }
    }
    let mut command = Command::new(exe);
    command
        .envs(extra_env)
        // The scripts the plan was built from: the checkout xtask runs in, never the one the
        // game would find above its own exe (a suite built into another checkout's target dir
        // played that tree's old scenarios against this code).
        .env("OPENFORCE_SCENARIOS", scenario_folder(rust_root))
        .args(["run", "--scenario", name, "--input", input])
        .args(["--run-dir", &format!("target/{}", target.run_root)])
        // Every save a scenario writes stays inside its run folder (the real save folder
        // is the player's).
        .args([
            "--save-dir",
            &format!("target/{}/{name}/save", target.run_root),
        ])
        // A scenario's `handover` ends the run here: nobody sits at the suite's windows.
        .env("OPENFORCE_HANDOVER", "end")
        .env("SPELLFORCE_INSTALL", install)
        .env_remove("SPELLFORCE_CORPUS")
        .current_dir(rust_root)
        .stdin(Stdio::null());
    match &gamedata {
        Ok(RunGamedata::None) => {
            command
                .env_remove(sf_install::GAMEDATA_ENV)
                .env(sf_install::NO_PER_USER_GAMEDATA_ENV, "1");
        }
        Ok(RunGamedata::Folder(dir)) => {
            command.env(sf_install::GAMEDATA_ENV, dir);
        }
        Ok(RunGamedata::Lookup) | Err(_) => {}
    }
    if no_audio {
        command.arg("--no-audio");
    }
    if let Some(corpus) = corpus {
        command.env("SPELLFORCE_CORPUS", corpus);
    }
    let out = run_limited(&mut command, limit);
    let mut environment = None;
    let (verdict, tail) = match out {
        Ok(Ran::Done {
            success,
            code,
            stderr,
        }) => {
            if !success {
                environment = sf_testkit::slots::gpu_environment_failure(code, &stderr);
            }
            (verdict(success, &stderr), stderr)
        }
        Ok(Ran::TimedOut { stderr }) => (
            Verdict::Fail,
            format!(
                "scenario {name}: FAIL: timed out after {:.0} s (killed)\n{stderr}",
                limit.as_secs_f64()
            ),
        ),
        Err(e) => (
            Verdict::Fail,
            format!("cannot start {}: {e}", exe.display()),
        ),
    };
    let line = tail
        .lines()
        .rev()
        .find(|l| l.contains(&format!("scenario {name}")))
        .unwrap_or("")
        .to_string();
    Outcome {
        name: name.to_string(),
        verdict,
        line,
        tail,
        seconds: started.elapsed().as_secs_f64(),
        environment,
    }
}

/// Compare the second run with the first: every step's sim tick, the verdict, and every capture
/// byte for byte. Returns the number of differences (printed as they are found).
fn compare_runs(runs: &Path, first: &Path, second: &[Outcome]) -> usize {
    let mut bad = 0usize;
    for o in second {
        if o.verdict == Verdict::Fail {
            println!("[twice] FAIL {}: the second run failed", o.name);
            bad += 1;
            continue;
        }
        if o.verdict == Verdict::Skip {
            // A skipped scenario has no run directory to compare.
            continue;
        }
        let a = first.join(&o.name);
        let b = runs.join(&o.name);
        match compare_scenario(&a, &b) {
            Ok(0) => {}
            Ok(n) => {
                bad += n;
            }
            Err(e) => {
                println!("[twice] FAIL {}: {e}", o.name);
                bad += 1;
            }
        }
    }
    bad
}

/// Compare one scenario's two run directories.
fn compare_scenario(first: &Path, second: &Path) -> Result<usize, String> {
    let mut bad = 0usize;
    let a = std::fs::read_to_string(first.join("log.json"))
        .map_err(|e| format!("no log in {}: {e}", first.display()))?;
    let b = std::fs::read_to_string(second.join("log.json"))
        .map_err(|e| format!("no log in {}: {e}", second.display()))?;
    let ja: serde_json::Value = serde_json::from_str(&a).map_err(|e| e.to_string())?;
    let jb: serde_json::Value = serde_json::from_str(&b).map_err(|e| e.to_string())?;
    for key in ["result", "clock", "ticks_per_frame", "input"] {
        if ja.get(key) != jb.get(key) {
            println!(
                "[twice] FAIL {}: {key} {:?} then {:?}",
                second.display(),
                ja.get(key),
                jb.get(key)
            );
            bad += 1;
        }
    }
    let steps = |j: &serde_json::Value| -> Vec<(u64, u64, i64, bool)> {
        j.get("steps")
            .and_then(serde_json::Value::as_array)
            .map(|a| {
                a.iter()
                    .map(|s| {
                        (
                            s.get("n").and_then(serde_json::Value::as_u64).unwrap_or(0),
                            s.get("line")
                                .and_then(serde_json::Value::as_u64)
                                .unwrap_or(0),
                            s.get("tick")
                                .and_then(serde_json::Value::as_u64)
                                .map_or(-1, |t| t as i64),
                            s.get("ok")
                                .and_then(serde_json::Value::as_bool)
                                .unwrap_or(false),
                        )
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    let (sa, sb) = (steps(&ja), steps(&jb));
    if sa.len() != sb.len() {
        println!(
            "[twice] FAIL {}: {} step(s) then {}",
            second.display(),
            sa.len(),
            sb.len()
        );
        bad += 1;
    }
    for (x, y) in sa.iter().zip(sb.iter()) {
        // The sim tick of every step is the run's clock and must match exactly; the frames are
        // not compared because the intro video of `new_game` decodes in real time (and the
        // captures, which are compared byte for byte, are the visible result).
        if x.0 != y.0 || x.1 != y.1 || x.2 != y.2 || x.3 != y.3 {
            println!(
                "[twice] FAIL {}: step {} (line {}) tick {:?} then {:?}, ok {} then {}",
                second.display(),
                x.0,
                x.1,
                x.2,
                y.2,
                x.3,
                y.3
            );
            bad += 1;
        }
    }
    // Captures: the same names, the same bytes.
    let pngs = |dir: &Path| -> Vec<(String, PathBuf)> {
        let mut v: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|e| {
                let p = e.path();
                if p.extension().and_then(|x| x.to_str()) != Some("png") {
                    return None;
                }
                let name = p.file_name()?.to_string_lossy().into_owned();
                Some((name, p))
            })
            .collect();
        v.sort();
        v
    };
    let (pa, pb) = (pngs(first), pngs(second));
    let names_a: Vec<&String> = pa.iter().map(|(n, _)| n).collect();
    let names_b: Vec<&String> = pb.iter().map(|(n, _)| n).collect();
    if names_a != names_b {
        println!(
            "[twice] FAIL {}: captures {:?} then {:?}",
            second.display(),
            names_a,
            names_b
        );
        bad += 1;
    }
    // A capture whose sidecar says it is not deterministic (a wall-clock or async pass) is
    // exempt from the byte comparison, with its reason printed: the golden comparison still
    // marks it ignored.
    let scenario = second
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let golden = second.ancestors().nth(3).map(|root| {
        root.join("apps")
            .join("openforce")
            .join("scenarios")
            .join("golden")
            .join(&scenario)
    });
    let keys = golden::capture_keys(&names_a.iter().map(|n| n.as_str()).collect::<Vec<_>>());
    // The sidecar of a capture: its golden key's, or `final.json` for the run's last frame
    // (which has no golden key but may carry a sidecar of its own).
    let sidecar = |index: usize, name: &str| -> Option<String> {
        let dir = golden.as_ref()?;
        let key = match keys.get(index).cloned().flatten() {
            Some(key) => key,
            None if name.trim_end_matches(".png").ends_with("final") => "final".to_string(),
            None => return None,
        };
        std::fs::read_to_string(dir.join(format!("{key}.json"))).ok()
    };
    for (index, ((name, pa), (_, pb))) in pa.iter().zip(pb.iter()).enumerate() {
        let text = sidecar(index, name);
        let why = text
            .as_deref()
            .and_then(|t| serde_json::from_str::<serde_json::Value>(t).ok())
            .and_then(|v| v.get("nondeterministic")?.as_str().map(str::to_string));
        if let Some(why) = why {
            println!("[twice] EXEMPT {name}: {why}");
            continue;
        }
        let (Ok(a), Ok(b)) = (std::fs::read(pa), std::fs::read(pb)) else {
            println!("[twice] FAIL {}: {name} unreadable", second.display());
            bad += 1;
            continue;
        };
        // A sidecar with regions that are not all exact (a reasoned `ignore` over a wall-clock
        // text, say) compares the two runs by those regions, as the golden check does.
        let regions = text
            .as_deref()
            .and_then(|t| golden::parse_sidecar(t).ok())
            .and_then(|s| s.regions)
            .filter(|r| r.iter().any(|r| r.mode != golden::Mode::Exact));
        if let Some(regions) = regions {
            let same = match (golden::load_png(pa), golden::load_png(pb)) {
                (Ok(x), Ok(y)) => golden::compare(&x, &y, &regions).map(|c| !c.failed()),
                (Err(e), _) | (_, Err(e)) => Err(e),
            };
            match same {
                Ok(true) => {}
                Ok(false) => {
                    println!(
                        "[twice] FAIL {}: {name} differs in its compared regions",
                        second.display()
                    );
                    bad += 1;
                }
                Err(e) => {
                    println!("[twice] FAIL {}: {name}: {e}", second.display());
                    bad += 1;
                }
            }
            continue;
        }
        if a != b {
            println!(
                "[twice] FAIL {}: {name} differs ({} bytes then {})",
                second.display(),
                a.len(),
                b.len()
            );
            bad += 1;
        }
    }
    Ok(bad)
}

/// Copy a run root (its `log.json` and captures per scenario) for the two-run comparison.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    if to.exists() {
        std::fs::remove_dir_all(to)?;
    }
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let path = entry.path();
        let dst = to.join(entry.file_name());
        if path.is_dir() {
            copy_tree(&path, &dst)?;
        } else {
            std::fs::copy(&path, &dst)?;
        }
    }
    Ok(())
}

/// Copy the run directories of `names` only ([`copy_tree`] for a subset): the determinism pass of
/// the gate plays a part of the suite, and the whole run root is gigabytes of captures.
fn copy_scenarios(from: &Path, to: &Path, names: &[String]) -> std::io::Result<()> {
    if to.exists() {
        std::fs::remove_dir_all(to)?;
    }
    std::fs::create_dir_all(to)?;
    for name in names {
        let src = from.join(name);
        if src.is_dir() {
            copy_tree(&src, &to.join(name))?;
        }
    }
    Ok(())
}

/// The determinism set of the merge gate (measure D of `target/speedplan30/REPORT.md` s.2): the
/// gate plays the suite **once**, and plays these scenarios twice (`--twice`) and compares. It is
/// the `direct` set of a changed `.scn` or golden file, plus every standard scenario of the
/// `render` area when a renderer file changed (the only place nondeterminism has ever shown:
/// `nondet28`, `capture29`), measured from `base` (`--base <ref>`; `origin/main` when it exists,
/// else `main~1`). `changed` (the gate's own `--changed <base>`) overrides the base.
///
/// Returns the base and the names; a name whose `.scn` is gone is reported and left out.
pub fn twice_set(
    rust_root: &Path,
    changed: Option<&str>,
    base: Option<&str>,
) -> Result<(String, Vec<String>), String> {
    let base = match changed.or(base) {
        Some(b) => b.to_string(),
        None => default_base(rust_root),
    };
    let paths = relevance::changed_paths(rust_root, &base)?;
    let impact = relevance::impact_of(&paths);
    let dir = scenario_folder(rust_root);
    let mut names: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
    for name in &impact.direct {
        if dir.join(format!("{name}.scn")).is_file() {
            // A retired rig (run by name, a live review or a measuring rig) and a `set wallclock
            // on` scenario declare that two runs differ; the check is for the standard suite.
            let meta = read_meta(&dir, name);
            if meta.retired.is_some() || meta.wallclock {
                continue;
            }
            names.insert(name.clone());
        } else {
            println!("[gate] the determinism set names {name}, which has no .scn any more");
        }
    }
    // A renderer change: every standard scenario that says it covers `render`. An unclassified
    // path (`impact.all`) cannot name its areas, so it takes the same set: the captures are where
    // a determinism loss shows, and playing the whole suite twice is what this measure removes.
    if impact.areas.contains("render") || impact.all {
        for name in scenario_names(&dir) {
            let meta = read_meta(&dir, &name);
            if meta.tier() == relevance::Tier::Standard
                && !meta.wallclock
                && meta.covers.contains("render")
            {
                names.insert(name);
            }
        }
    }
    Ok((base, names.into_iter().collect()))
}

/// The base the determinism set is measured from when the caller names none: `origin/main` when
/// the checkout has it (the lead's merge batch: everything the batch brought in), else the
/// previous commit of `main`.
fn default_base(rust_root: &Path) -> String {
    let has = Command::new("git")
        .args(["rev-parse", "--verify", "--quiet", "origin/main"])
        .current_dir(rust_root)
        .output()
        .is_ok_and(|o| o.status.success());
    if has {
        "origin/main".to_string()
    } else {
        "main~1".to_string()
    }
}

/// Compare the captures of the passing scenarios with the references; `code` is the exit
/// status so far.
fn finish_golden(golden_root: &Path, runs: &Path, scenarios: Vec<String>, code: i32) -> i32 {
    let mut bad = 0usize;
    let (mut ok, mut pending, mut ignored, mut total) = (0usize, 0usize, 0usize, 0usize);
    for name in &scenarios {
        let run_dir = runs.join(name);
        let captures = golden::run_captures(&run_dir);
        if captures.is_empty() {
            // A scenario with no references at all is a live demo (no `capture` steps): it has
            // nothing to compare. One that HAS references but produced no captures is a defect.
            if golden_root.join(name).is_dir() {
                println!("[golden] FAIL {name}: no captures in {}", run_dir.display());
                bad += 1;
            }
            continue;
        }
        for (key, path) in &captures {
            total += 1;
            match golden::check_capture(golden_root, name, key, path, &run_dir) {
                golden::CaptureVerdict::Ok => ok += 1,
                golden::CaptureVerdict::Pending(why) => {
                    pending += 1;
                    let short: String = why.chars().take(90).collect();
                    println!("[golden] PENDING {name}/{key}: {short}...");
                }
                golden::CaptureVerdict::Ignored(why) => {
                    ignored += 1;
                    let short: String = why.chars().take(90).collect();
                    println!("[golden] IGNORED {name}/{key}: {short}");
                }
                golden::CaptureVerdict::Unapproved => {
                    bad += 1;
                    println!(
                        "[golden] FAIL {name}/{key}: no approved reference (look at {}, then `cargo xtask scenarios --approve {name}`)",
                        path.display()
                    );
                }
                golden::CaptureVerdict::Differs(regions, diff) => {
                    bad += 1;
                    let what: Vec<String> =
                        regions.iter().map(golden::RegionResult::describe).collect();
                    println!("[golden] FAIL {name}/{key}: {}", what.join("; "));
                    if let Some(d) = diff {
                        println!(
                            "         diff (reference | current | marked): {}",
                            d.display()
                        );
                    }
                }
                golden::CaptureVerdict::Error(e) => {
                    bad += 1;
                    println!("[golden] FAIL {name}/{key}: {e}");
                }
            }
        }
    }
    let bytes = golden::total_bytes(golden_root);
    if bytes > golden::BUDGET_BYTES {
        bad += 1;
        println!(
            "[golden] FAIL the references take {bytes} bytes, over the {} byte budget",
            golden::BUDGET_BYTES
        );
    }
    let ignored_note = if ignored > 0 {
        format!(", {ignored} ignored with a reason")
    } else {
        String::new()
    };
    if bad == 0 {
        println!(
            "[golden] OK {ok}/{total} captures match exactly ({pending} pending{ignored_note})"
        );
        code
    } else {
        println!(
            "[golden] FAIL {bad} problem(s), {ok}/{total} captures match exactly ({pending} pending{ignored_note})"
        );
        1
    }
}

/// Whether the last run of a scenario passed, from its `log.json`.
fn last_run_passed(run_dir: &Path) -> Result<bool, String> {
    let text = std::fs::read_to_string(run_dir.join("log.json"))
        .map_err(|_| format!("no last run in {}", run_dir.display()))?;
    let doc: serde_json::Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
    Ok(doc.get("result").and_then(serde_json::Value::as_str) == Some("pass"))
}

/// `--approve`: write the references from the last run's captures of each named scenario.
fn approve(rust_root: &Path, runs: &Path, list: &str, only_listed: Option<&str>) -> i32 {
    let golden_root = golden::golden_dir(rust_root);
    let listed = match only_listed.map(std::fs::read_to_string) {
        None => None,
        Some(Ok(text)) => Some(golden::parse_approve_list(&text)),
        Some(Err(e)) => {
            println!(
                "[golden] cannot read --list {}: {e}",
                only_listed.unwrap_or("")
            );
            return 1;
        }
    };
    let names: Vec<String> = if list == "all" {
        scenario_names(&rust_root.join("apps").join("openforce").join("scenarios"))
    } else {
        list.split(',').map(|n| n.trim().to_string()).collect()
    };
    let mut code = 0;
    for name in &names {
        let run_dir = runs.join(name);
        let keys = match &listed {
            Some(map) => match map.get(name) {
                Some(keys) => Some(keys),
                None => continue,
            },
            None => None,
        };
        match last_run_passed(&run_dir) {
            Ok(true) => {}
            Ok(false) => {
                println!("[golden] {name}: the last run did not pass; not approved");
                code = 1;
                continue;
            }
            Err(e) => {
                println!("[golden] {name}: {e}");
                code = 1;
                continue;
            }
        }
        if let Some(keys) = keys {
            match golden::approve_listed(&golden_root, name, &run_dir, keys) {
                Ok((written, missing)) => {
                    println!(
                        "[golden] approved {name}: {} of {} listed reference(s) written",
                        written.len(),
                        keys.len()
                    );
                    for m in missing {
                        println!("[golden]   no capture in the run: {name}/{m}");
                        code = 1;
                    }
                }
                Err(e) => {
                    println!("[golden] {name}: {e}");
                    code = 1;
                }
            }
            continue;
        }
        match golden::approve(&golden_root, name, &run_dir) {
            Ok((written, pending)) => {
                println!(
                    "[golden] approved {name}: {} reference(s) written, {} pending",
                    written.len(),
                    pending.len()
                );
                for p in pending {
                    println!("[golden]   pending, not approved: {name}/{p}");
                }
            }
            Err(e) => {
                println!("[golden] {name}: {e}");
                code = 1;
            }
        }
    }
    println!(
        "[golden] references now take {} bytes (budget {})",
        golden::total_bytes(&golden_root),
        golden::BUDGET_BYTES
    );
    code
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The proven list is names with an optional `# why`; the runner reads exactly those, and a
    /// missing file is an empty list (nothing is warm, nothing breaks).
    #[test]
    fn the_proven_list_names_the_warm_scenarios() {
        let root = crate::rust_root();
        let dir = root.join("target").join("warm-proven-test");
        let scenarios = dir.join("apps/openforce/scenarios");
        std::fs::create_dir_all(&scenarios).unwrap();
        std::fs::write(
            scenarios.join("warm-proven.txt"),
            "# a comment\nrts_basic   # 62 steps\n\nnight_lights#its hour pin\n",
        )
        .unwrap();
        let proven = warm_proven(&dir);
        assert_eq!(
            proven,
            ["rts_basic", "night_lights"]
                .map(String::from)
                .into_iter()
                .collect()
        );
        let _ = std::fs::remove_dir_all(&dir);
        // The shipped list may be empty (owner decision 2026-12-04: warm varies run to run), and
        // holds nothing the rule forbids: a scenario that starts its own world is cold whatever
        // the list says.
        let shipped = warm_proven(&root);
        for name in &shipped {
            let text = scenario_text(&root, name).unwrap_or_default();
            assert!(
                sf_testkit::warmrule::can_be_warm(&text, false).is_ok(),
                "{name} is on the proven list but its own file makes it cold"
            );
        }
    }

    /// A warm process prints one result line per scenario; the runner reads them in order and
    /// names each scenario once (a scenario whose own step failed still prints one line).
    #[test]
    fn a_warm_process_reports_every_scenario_it_played() {
        let stderr = "spellforce: state -> InGame\n\
             scenario: warm batch: spell_cast ended at frame 1191\n\
             scenario spell_cast: PASS (1370 frames, inject); log x\n\
             scenario: warm batch: playing ranged_hero from the freshly built game\n\
             scenario ranged_hero: FAIL: the scenario ended early; log y\n\
             scenario: scenario spell_cast: PASS (warm)\n\
             scenario: [warm] 2 scenario(s) in one process: 1 passed, 1 failed\n\
             scenario: [warm] FAIL ranged_hero\n";
        let reported = warm_reports(stderr);
        let names: Vec<&str> = reported.iter().map(|(n, _, _)| n.as_str()).collect();
        assert_eq!(names, ["spell_cast", "ranged_hero"]);
        // `verdict(true, line)` reads the line itself, so a FAIL line is a fail even when the
        // process' own status is a pass.
        assert!(
            reported
                .iter()
                .map(|(_, v, _)| v)
                .eq([&Verdict::Pass, &Verdict::Fail]),
            "{reported:?}"
        );
        // The summary lines and the driver's notes are not scenario results.
        assert!(warm_reports("scenario: [warm] FAIL x\nscenario: 3 step(s) ok\n").is_empty());
    }

    /// `set warm off` in a scenario's own file keeps it cold; a comment or another setting does
    /// not, and a missing file is not the runner's to guess about.
    #[test]
    fn a_scenario_can_keep_its_own_process() {
        let root = crate::rust_root();
        let dir = root.join("target").join("scenario-warm-test");
        let scenarios = dir.join("apps/openforce/scenarios");
        std::fs::create_dir_all(&scenarios).unwrap();
        std::fs::write(
            scenarios.join("coldprobe.scn"),
            "set autostart on\nset warm off\nwait 1f\n",
        )
        .unwrap();
        std::fs::write(
            scenarios.join("warmprobe.scn"),
            "set autostart on\n# set warm off is a comment here\nwait 1f\n",
        )
        .unwrap();
        assert!(warm_listed_off(&dir, "coldprobe"));
        assert!(!warm_listed_off(&dir, "warmprobe"));
        assert!(!warm_listed_off(&dir, "nosuchfile"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The schedule starts the longest scenario first and keeps unmeasured ones at the end in
    /// their given order.
    #[test]
    fn the_longest_scenario_starts_first() {
        let names: Vec<String> = ["a", "b", "c", "d"].map(String::from).into();
        let group: Vec<(usize, &String)> = names.iter().enumerate().collect();
        let known =
            std::collections::BTreeMap::from([("c".to_string(), 90.0), ("b".to_string(), 12.0)]);
        let order: Vec<&str> = longest_first(&group, &known)
            .iter()
            .map(|(_, n)| n.as_str())
            .collect();
        assert_eq!(order, ["c", "b", "a", "d"]);
    }

    /// kb-r63c item 1: the fixture recipes copy the retail saves they need into a folder under
    /// `target/` and the scenario then reads only those files; a machine without the retail saves
    /// skips (does not fail), and a fixture path outside `target/` is refused.
    #[test]
    fn a_save_fixture_is_copied_from_the_retail_saves() {
        use std::io::Write;
        let root = crate::rust_root()
            .join("target")
            .join("kb-r63c")
            .join("fixture-test");
        let _ = std::fs::remove_dir_all(&root);
        let scenarios = root.join("scenarios");
        let saves = root.join("retail");
        let saves_vec = vec![saves.clone()];
        let chars = saves.join("CHAR");
        for dir in [&scenarios, &saves, &chars] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let write = |path: &Path, text: &str| {
            let mut f = std::fs::File::create(path).unwrap();
            f.write_all(text.as_bytes()).unwrap();
        };
        // Two heroes: Grarg with three base saves and a character save, Fritz with one.
        for label in ["A", "B", "C"] {
            write(&saves.join(format!("Grarg~{label}.sav")), "map");
        }
        write(&saves.join("Fritz~AUTOSAVE.sav"), "map");
        write(&chars.join("Grarg~CHAR.sav"), "char");
        write(
            &scenarios.join("fixtureprobe.scn"),
            "set save_fixture target/kb-r63c/fixture-test/delete\nwait 1f\n",
        );

        let made = ensure_save_fixture_from(&scenarios, "fixtureprobe", &root, &saves_vec, &chars)
            .unwrap();
        assert!(matches!(made, Fixture::Ready));
        let own = root
            .join("target")
            .join("kb-r63c")
            .join("fixture-test")
            .join("delete");
        let names = |dir: &Path| -> Vec<String> {
            let mut out: Vec<String> = std::fs::read_dir(dir)
                .map(|r| {
                    r.flatten()
                        .map(|e| e.file_name().to_string_lossy().into_owned())
                        .filter(|n| n.ends_with(".sav"))
                        .collect()
                })
                .unwrap_or_default();
            out.sort();
            out
        };
        // The fixture keeps the retail file names: a prefix would rename the player.
        assert_eq!(
            names(&own.join("own")),
            vec!["ZZDelete~A.sav".to_string(), "ZZDelete~B.sav".to_string()],
            "the hero with the most saves, renamed to the fixture's own hero"
        );
        assert_eq!(
            names(&own.join("own").join("char")),
            vec!["ZZDelete~CHAR.sav"]
        );
        assert_eq!(
            names(&own.join("readonly")),
            vec!["ZZReadonly~AUTOSAVE.sav"],
            "one other hero stays read-only, sorted after the fixture hero"
        );
        // A second call leaves an existing fixture alone.
        std::fs::write(own.join("own").join("kept.sav"), "x").unwrap();
        let again = ensure_save_fixture_from(&scenarios, "fixtureprobe", &root, &saves_vec, &chars)
            .unwrap();
        assert!(matches!(again, Fixture::Ready));
        assert!(own.join("own").join("kept.sav").is_file());

        // No retail saves: skip, not fail.
        let empty = root.join("empty-retail");
        std::fs::create_dir_all(&empty).unwrap();
        std::fs::write(
            scenarios.join("fixtureprobe2.scn"),
            "set save_fixture target/kb-r63c/fixture-test/loadmenu\nwait 1f\n",
        )
        .unwrap();
        let skipped =
            ensure_save_fixture_from(&scenarios, "fixtureprobe2", &root, &[empty], &chars).unwrap();
        assert!(matches!(skipped, Fixture::Skipped(_)));

        // A fixture outside target/ is refused before anything is written.
        let outside =
            std::env::temp_dir().join(format!("openforce-fixture-outside-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&outside);
        write(
            &scenarios.join("fixtureprobe3.scn"),
            &format!("set save_fixture {}/loadmenu\nwait 1f\n", outside.display()),
        );
        let refused =
            ensure_save_fixture_from(&scenarios, "fixtureprobe3", &root, &saves_vec, &chars)
                .unwrap_err();
        assert!(refused.contains("outside target/"), "{refused}");
        assert!(!outside.exists(), "nothing was made outside target/");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_scenario_header_names_the_command_that_builds_its_fixture() {
        let text = "# note\n# prepare cargo test -p openforce gen -- --ignored\n# env A=b\n";
        assert_eq!(
            scenario_prepare(text),
            Some(
                ["cargo", "test", "-p", "openforce", "gen", "--", "--ignored"]
                    .map(str::to_string)
                    .to_vec()
            )
        );
        assert_eq!(scenario_prepare("set covers ui\n"), None);
        // No `# prepare`, or every env folder present: nothing runs, nothing fails.
        let dir = std::env::temp_dir().join("scen_prepare_probe");
        let _ = std::fs::create_dir_all(&dir);
        std::fs::write(dir.join("p.scn"), "# env A=.\nset covers ui\n").unwrap();
        let root = std::env::temp_dir();
        assert!(prepare_env_fixture(&dir, "p", &root, &root, Some(&root)).is_ok());
        std::fs::write(
            dir.join("q.scn"),
            "# prepare definitely-not-a-program-xyz\n# env A=missing_dir\n",
        )
        .unwrap();
        let err = prepare_env_fixture(&dir, "q", &root, &root, Some(&root)).unwrap_err();
        assert!(err.contains("did not start"), "{err}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_scenario_header_names_its_environment() {
        let text =
            "# note\n# env OPENFORCE_MODS_ROOT=fixtures/mods_r59\nset covers ui\n# env X = y\n";
        let got = scenario_env(text, Path::new("S"));
        assert_eq!(
            got,
            vec![
                (
                    "OPENFORCE_MODS_ROOT".to_string(),
                    Path::new("S").join("fixtures/mods_r59")
                ),
                ("X".to_string(), Path::new("S").join("y")),
            ]
        );
        assert!(scenario_env("set covers ui\n", Path::new("S")).is_empty());
    }

    /// The references come from the install alone: only a scenario whose own lines ask for the
    /// converted folder gets one, and without a named folder it is a stated SKIP.
    #[test]
    fn only_a_scenario_that_needs_it_gets_the_converted_folder() {
        let folder = std::env::temp_dir();
        let golden = || Some(folder.clone());
        for text in [
            "set hdtextures on\n",
            "  set hdmodels on\n",
            "set gamedata needed\n",
            "# requires gamedata:videos :: the movie\n",
        ] {
            assert_eq!(
                run_gamedata(text, false, golden()),
                Ok(RunGamedata::Folder(folder.clone())),
                "{text}"
            );
            let why = run_gamedata(text, false, None).unwrap_err();
            assert!(why.contains(GOLDEN_GAMEDATA_ENV), "{why}");
            assert!(run_gamedata(text, false, Some(folder.join("no-such-folder"))).is_err());
            assert_eq!(run_gamedata(text, true, None), Ok(RunGamedata::Lookup));
        }
        for text in [
            "set covers render\n",
            "set hdtextures off\nset hdmodels off\n",
            "# set hdtextures on\n",
        ] {
            assert_eq!(run_gamedata(text, false, golden()), Ok(RunGamedata::None));
        }
    }

    /// A `# requires` header names a prerequisite; a machine without it gets a reason (a stated
    /// SKIP), a header-free scenario none, and an unknown kind is never a silent pass.
    #[test]
    fn a_missing_prerequisite_is_named_not_ignored() {
        let root = std::env::temp_dir().join("xtask_requires_probe");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let exe = root.join("bin").join("openforce.exe");
        let ask = |t: &str| unmet_requirement(t, &root, &root, &exe, false, &RunGamedata::None);
        let why = ask("# requires sound :: mixer\n").unwrap();
        assert!(why.contains("--packed") && why.contains("mixer"), "{why}");
        assert_eq!(
            unmet_requirement(
                "# requires sound\n",
                &root,
                &root,
                &exe,
                true,
                &RunGamedata::None
            ),
            None
        );
        assert_eq!(ask("set covers ui\n"), None);
        let why = ask("# requires file:proof/x :: build it\n").unwrap();
        assert!(why.contains("proof") && why.contains("build it"), "{why}");
        std::fs::create_dir_all(root.join("proof")).unwrap();
        std::fs::write(root.join("proof").join("x"), b"1").unwrap();
        assert_eq!(ask("# requires file:proof/x :: build it\n"), None);
        assert!(ask("# requires bogus:1 :: ?\n")
            .unwrap()
            .contains("unknown"));
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The determinism check replayed on the last gate's two kept runs (run by hand:
    /// `cargo test -p xtask replay_last_twice -- --ignored --nocapture`).
    #[test]
    #[ignore = "reads the last gate's run folders"]
    fn replay_last_twice() {
        let root = crate::rust_root();
        let (first, second) = (
            root.join("target").join("scenario-runs-pass1"),
            root.join("target").join("scenario-runs"),
        );
        let mut bad = 0;
        for name in [
            "light_day",
            "sun_shading",
            "save_load_menu",
            "weather_kinds",
        ] {
            let n = compare_scenario(&first.join(name), &second.join(name)).unwrap_or(1);
            println!("{name}: {n}");
            bad += n;
        }
        assert_eq!(bad, 0);
    }

    /// The three outcomes are told apart by the exit status and the harness's own wording.
    #[test]
    fn the_verdict_reads_the_exit_status_and_the_log() {
        assert_eq!(verdict(true, "scenario a: PASS (3 frames)"), Verdict::Pass);
        assert_eq!(
            verdict(true, "scenario a: KNOWN FAILURE (why): x"),
            Verdict::KnownFailure
        );
        assert_eq!(
            verdict(true, "scenario a: FIXED: it passes"),
            Verdict::Fixed
        );
        assert_eq!(verdict(false, "scenario a: FAIL: x"), Verdict::Fail);
    }

    /// A stated skip is its own outcome: the harness's word for it, counted apart from the passes
    /// and never a failure.
    #[test]
    fn a_skip_is_not_a_pass_and_does_not_fail_the_run() {
        assert_eq!(
            verdict(
                true,
                "scenario a: SKIP: prerequisite missing: no converted audio"
            ),
            Verdict::Skip
        );
        assert!(!fails_the_run(&Verdict::Skip));
        // A skip word outside the scenario's own line does not turn a pass into a skip.
        assert_eq!(
            verdict(true, "note: SKIP: nothing\nscenario a: PASS (3 frames)"),
            Verdict::Pass
        );
    }

    /// A curated family is served by a loose folder or by the installer's `<folder>.ofpak`
    /// ("Pack data folders"), the two sources the game mounts.
    #[test]
    fn a_curated_family_is_a_loose_folder_or_its_folder_pack() {
        let dir = std::env::temp_dir().join(format!("gamedata-has-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert!(!gamedata_has(&dir, "audio"), "neither a folder nor a pack");
        std::fs::create_dir_all(dir.join("audio")).unwrap();
        std::fs::write(dir.join("audio").join("x.opus"), b"x").unwrap();
        assert!(gamedata_has(&dir, "audio"), "the loose folder");
        std::fs::remove_dir_all(dir.join("audio")).unwrap();
        assert!(!gamedata_has(&dir, "audio"), "the loose folder went");
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "audio/sound/x.opus",
            b"x".to_vec(),
        ));
        std::fs::write(dir.join("audio.ofpak"), writer.finish().unwrap()).unwrap();
        assert!(gamedata_has(&dir, "audio"), "the installer's folder pack");
        // A pack holding nothing under the folder is not that family.
        assert!(!gamedata_has(&dir, "textures"), "an unrelated pack");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The machine's core count decides the default, with a floor of one.
    #[test]
    fn a_scenario_limit_is_its_timeout_plus_a_margin() {
        let limit = |t: &str| limit_for(Some(t));
        assert_eq!(limit("set timeout 600\n"), Duration::from_secs(1200));
        assert_eq!(limit("a\n  set timeout 900s\n"), Duration::from_secs(1500));
        assert_eq!(
            limit("set timeout 1500ms"),
            Duration::from_millis(1500) + TIMEOUT_MARGIN
        );
        assert_eq!(limit("wait 5"), DEFAULT_LIMIT);
        assert_eq!(limit_for(None), DEFAULT_LIMIT);
    }

    #[test]
    fn a_hung_child_is_killed_at_the_limit() {
        let mut cmd = if cfg!(windows) {
            let mut c = Command::new("ping");
            c.args(["-n", "30", "127.0.0.1"]);
            c
        } else {
            let mut c = Command::new("sleep");
            c.arg("30");
            c
        };
        let t = Instant::now();
        let ran = run_limited(&mut cmd, Duration::from_millis(300)).unwrap();
        assert!(matches!(ran, Ran::TimedOut { .. }));
        assert!(t.elapsed() < Duration::from_secs(15));
    }

    #[test]
    fn unknown_only_names_are_listed() {
        let all = vec!["a".to_string(), "b".to_string()];
        assert!(unknown_names(&["a", "b"], &all).is_empty());
        assert_eq!(unknown_names(&["a", "typo", "x"], &all), vec!["typo", "x"]);
    }

    #[test]
    fn a_stale_known_failure_mark_fails_the_run() {
        assert!(fails_the_run(&Verdict::Fixed));
        assert!(fails_the_run(&Verdict::Fail));
        assert!(!fails_the_run(&Verdict::Pass));
        assert!(!fails_the_run(&Verdict::KnownFailure));
    }

    #[test]
    fn the_golden_set_is_the_scenarios_whose_last_run_passed() {
        let runs = std::env::temp_dir().join(format!("last-passing-{}", std::process::id()));
        for (n, result) in [("p", "pass"), ("k", "fail: known")] {
            std::fs::create_dir_all(runs.join(n)).unwrap();
            std::fs::write(
                runs.join(n).join("log.json"),
                format!("{{\"result\": \"{result}\"}}"),
            )
            .unwrap();
        }
        let names: Vec<String> = ["p", "k", "nolog"].map(String::from).to_vec();
        assert_eq!(last_passing(&runs, &names), vec!["p", "nolog"]);
        let _ = std::fs::remove_dir_all(&runs);
    }

    #[test]
    fn a_lane_worktree_is_told_apart_from_the_main_tree() {
        assert!(in_lane_worktree(Path::new(
            r"D:\x\Rust\.claude\worktrees\hud-r44"
        )));
        assert!(in_lane_worktree(Path::new("/x/Rust/.claude/worktrees/a")));
        assert!(!in_lane_worktree(Path::new(r"D:\x\Rust")));
        assert!(!in_lane_worktree(Path::new(r"D:\x\Rust\.claude")));
    }

    #[test]
    fn slots_are_taken_in_order_and_released_on_drop() {
        let dir = std::env::temp_dir().join(format!("of-slots-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let lock = dir.join("scenario-suite.lock");
        let a = try_take(&slot_path(&lock, 0), false).ok().flatten();
        assert!(a.is_some());
        assert!(try_take(&slot_path(&lock, 0), false)
            .ok()
            .flatten()
            .is_none());
        drop(a);
        assert!(try_take(&slot_path(&lock, 0), false)
            .ok()
            .flatten()
            .is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_default_jobs_is_bounded() {
        assert!((1..=4).contains(&default_jobs()));
    }

    fn lock_dir() -> PathBuf {
        std::env::temp_dir().join(format!("sf-suite-lock-{}", std::process::id()))
    }

    /// Two suites cannot hold the machine's lock at once; a stale one is taken over, `--force`
    /// takes a live one, and dropping the holder frees the file.
    #[test]
    fn the_suite_lock_admits_one_holder_and_recovers_a_stale_one() {
        let dir = lock_dir();
        let _ = std::fs::remove_dir_all(&dir);
        let path = dir.join("scenario-suite.lock");

        let Some(first) = try_take(&path, false).expect("a free lock is taken") else {
            panic!("the first suite must get the lock");
        };
        assert!(path.is_file());
        assert!(
            try_take(&path, false)
                .expect("a busy lock is not an error")
                .is_none(),
            "a second suite must not get the lock"
        );
        drop(first);
        assert!(!path.exists(), "the holder removes the lock when it ends");
        assert!(try_take(&path, false).expect("free again").is_some());

        // A lock from a run that died is taken over once it is older than the timeout.
        let dead = serde_json::json!({
            "pid": 999_999,
            "started": unix_now().saturating_sub(LOCK_STALE.as_secs() + 5),
        })
        .to_string();
        std::fs::write(&path, dead).expect("write a stale lock");
        let taken = try_take(&path, false)
            .expect("stale lock is taken")
            .expect("stale lock is taken");
        assert_eq!(
            read_owner(&path).and_then(|o| o.pid),
            Some(u64::from(std::process::id()))
        );
        drop(taken);

        // A live lock is kept unless --force asks for it: this process is certainly alive on
        // every host (a hard-coded pid is not - Linux pid 4 is not the live "System" pid).
        let live = serde_json::json!({"pid": u64::from(std::process::id()), "started": unix_now()})
            .to_string();
        std::fs::write(&path, live).expect("write a live lock");
        assert!(try_take(&path, false).expect("live lock is busy").is_none());
        assert!(
            try_take(&path, true)
                .expect("--force takes the live lock")
                .is_some(),
            "--force must take a live lock"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A lock held by a process that no longer exists is taken over even when it is brand new.
    #[test]
    fn a_dead_holder_pid_makes_the_lock_stale_regardless_of_age() {
        let dir = std::env::temp_dir().join(format!("sf-suite-lock-pid-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("scenario-suite.lock");
        let fresh_dead = serde_json::json!({
            "pid": 999_999u64,
            "started": unix_now(),
        })
        .to_string();
        std::fs::write(&path, fresh_dead).unwrap();
        let taken = try_take(&path, false)
            .expect("a dead holder's lock is taken")
            .expect("a dead holder's lock is taken");
        assert_eq!(
            read_owner(&path).and_then(|o| o.pid),
            Some(u64::from(std::process::id()))
        );
        drop(taken);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A lock held by a live process is never stolen by age alone, even when it looks old.
    #[test]
    fn a_live_holder_pid_is_never_stolen_by_age() {
        let dir = std::env::temp_dir().join(format!("sf-suite-lock-live-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("scenario-suite.lock");
        let old_live = serde_json::json!({
            "pid": std::process::id(),
            "started": unix_now().saturating_sub(LOCK_STALE.as_secs() + 60),
        })
        .to_string();
        std::fs::write(&path, old_live).unwrap();
        assert!(
            try_take(&path, false)
                .expect("a live holder is not an error")
                .is_none(),
            "a live holder must not be stolen without --force"
        );
        assert!(
            try_take(&path, true)
                .expect("--force takes a live lock")
                .is_some(),
            "--force must take a live lock"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
