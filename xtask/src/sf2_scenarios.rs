// SPDX-License-Identifier: GPL-3.0-or-later
//! `cargo xtask sf2-scenarios`: play the SF2 scenarios (`apps/openforce-sf2/scenarios/*.scn`) in the
//! real window (`docs/TESTING.md`, "The SF2 scenarios"). It builds `openforce-sf2` once, runs each
//! scenario as its own process with its own run directory under `target/sf2-scenario-runs/<stamp>/`,
//! holds the shared machine slots while a window plays, and prints a summary table.
//!
//! The slot cap is this runner's own: one slot per window and **never more than [`MAX_SLOTS`] of
//! the machine's four**, so a running SF1 suite still finishes (the SF2 lane rule). No golden
//! captures before milestone M5: a scenario passes by its probe and its exit code.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use crate::scenarios::{in_lane_worktree, Profile};

/// The most of the machine's slots the SF2 runner holds at once.
pub const MAX_SLOTS: usize = 2;

/// The app's scenario folder, from the Rust root.
const SCENARIO_DIR: &str = "apps/openforce-sf2/scenarios";

/// The window a scenario that sets none runs at (its slot cost).
const DEFAULT_WIDTH: u32 = 1280;

/// What the command line asked for.
pub struct Options<'a> {
    /// Comma-separated scenario names; none is refused from a lane worktree.
    pub only: Option<&'a str>,
    /// The build the run uses: release (the lead's) or dev (a lane's, the M3 default here).
    pub profile: Profile,
    /// The most windows at once (1 to [`MAX_SLOTS`]).
    pub max_slots: usize,
    /// Print the selection and play nothing.
    pub list: bool,
    /// Take the machine's slots from a stuck run.
    pub force: bool,
}

/// One scenario's outcome.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Verdict {
    /// Passed.
    Pass,
    /// Not played (the machine lacks something).
    Skip,
    /// Failed, but its `set known_failure` marks it: reported, does not fail the run.
    KnownFailure,
    /// Marked `known_failure` and passing: the mark must go, so the run fails.
    Fixed,
    /// Failed.
    Fail,
}

impl Verdict {
    fn word(self) -> &'static str {
        match self {
            Self::Pass => "PASS ",
            Self::Skip => "SKIP ",
            Self::KnownFailure => "XFAIL",
            Self::Fixed => "FIXED",
            Self::Fail => "FAIL ",
        }
    }

    /// Whether this verdict fails the run.
    fn fails(self) -> bool {
        matches!(self, Self::Fail | Self::Fixed)
    }
}

/// What one scenario did.
#[derive(Clone, Debug)]
struct Record {
    name: String,
    verdict: Verdict,
    seconds: f64,
    run_dir: PathBuf,
    /// The scenario's own verdict line, or why it never ran.
    reason: String,
}

/// Play the selected scenarios.
pub fn run(root: &Path, options: Options<'_>) -> i32 {
    let dir = root.join(SCENARIO_DIR);
    let all = scenario_names(&dir);
    if all.is_empty() {
        println!(
            "[sf2-scenarios] FAIL no `*.scn` in {} (run `git status` there)",
            dir.display()
        );
        return 1;
    }
    let selected = match select(&all, options.only) {
        Ok(selected) => selected,
        Err(words) => {
            println!("[sf2-scenarios] FAIL {words}");
            return 2;
        }
    };
    if options.list {
        println!(
            "[sf2-scenarios] {} scenario(s) would play ({}): {}",
            selected.len(),
            match options.profile {
                Profile::Release => "release",
                Profile::Dev => "dev",
            },
            selected.join(", ")
        );
        return 0;
    }
    if options.only.is_none()
        && in_lane_worktree(root)
        && std::env::var_os("OPENFORCE_FULL_SUITE").is_none()
    {
        println!(
            "[sf2-scenarios] FAIL a lane plays only its own scenarios: pass --only <names>. The \
             full set belongs to the lead on `main`; set OPENFORCE_FULL_SUITE=1 to override."
        );
        return 1;
    }
    if !installed() {
        println!(
            "[sf2-scenarios] SKIPPED SPELLFORCE2_INSTALL is not set (or not a folder): no \
             SpellForce 2 window can boot"
        );
        return 0;
    }
    let profile_dir = match options.profile {
        Profile::Release => "release",
        Profile::Dev => "debug",
    };
    println!(
        "[sf2-scenarios] building openforce-sf2 ({profile_dir}); {} scenario(s) selected",
        selected.len()
    );
    let mut build = Command::new("cargo");
    build.arg("build");
    if matches!(options.profile, Profile::Release) {
        build.arg("--release");
    }
    build.args(["-p", "openforce-sf2"]).current_dir(root);
    if !build.status().is_ok_and(|s| s.success()) {
        println!("[sf2-scenarios] FAIL cannot build -p openforce-sf2");
        return 1;
    }
    let target = target_dir(root);
    let exe = target
        .join(profile_dir)
        .join(format!("openforce-sf2{}", std::env::consts::EXE_SUFFIX));
    if !exe.is_file() {
        println!("[sf2-scenarios] FAIL no {} after the build", exe.display());
        return 1;
    }
    let run_root = fresh_run_root(root);
    if let Err(e) = std::fs::create_dir_all(&run_root) {
        println!(
            "[sf2-scenarios] FAIL cannot make {}: {e}",
            run_root.display()
        );
        return 1;
    }

    let cap = options.max_slots.clamp(1, MAX_SLOTS);
    if options.max_slots > MAX_SLOTS {
        println!(
            "[sf2-scenarios] --max-slots {} capped at {MAX_SLOTS}: the SF2 runner never holds \
             more than {MAX_SLOTS} of the machine's slots",
            options.max_slots
        );
    }
    let widest = selected
        .iter()
        .map(|name| slots_wanted(&dir, name).min(cap))
        .max()
        .unwrap_or(1)
        .max(1);
    let jobs = (cap / widest)
        .max(1)
        .min(selected.len())
        .min(sf_testkit::slots::slot_count());
    println!(
        "[sf2-scenarios] playing {} at most {jobs} window(s) at a time (cap {cap} slot(s))\n\
         [sf2-scenarios] run directory {}",
        selected.len(),
        run_root.display()
    );

    let next = AtomicUsize::new(0);
    let records: Mutex<Vec<(usize, Record)>> = Mutex::new(Vec::with_capacity(selected.len()));
    std::thread::scope(|scope| {
        for _ in 0..jobs {
            scope.spawn(|| loop {
                let k = next.fetch_add(1, Ordering::SeqCst);
                let Some(name) = selected.get(k) else {
                    break;
                };
                let want = slots_wanted(&dir, name).min(cap);
                let slots = sf_testkit::slots::take(
                    &sf_testkit::slots::slot_home(root),
                    want,
                    options.force,
                );
                println!("[sf2-scenarios] running {name} ...");
                let record = play_one(&exe, name, &dir, &run_root);
                println!(
                    "[sf2-scenarios] {} {name} ({:.1} s)",
                    record.verdict.word(),
                    record.seconds
                );
                drop(slots);
                if let Ok(mut out) = records.lock() {
                    out.push((k, record));
                }
            });
        }
    });
    let mut rows = records.into_inner().unwrap_or_default();
    rows.sort_by_key(|(k, _)| *k);
    let rows: Vec<Record> = rows.into_iter().map(|(_, record)| record).collect();

    println!();
    for record in &rows {
        println!(
            "[sf2-scenarios] {} {:28} {:6.1} s  {}",
            record.verdict.word(),
            record.name,
            record.seconds,
            record.run_dir.display()
        );
        if !record.reason.is_empty() && record.verdict != Verdict::Pass {
            println!("  {}", record.reason);
        }
    }
    let passed = rows.iter().filter(|r| r.verdict == Verdict::Pass).count();
    let failed = rows.iter().filter(|r| r.verdict.fails()).count();
    let skipped = rows.iter().filter(|r| r.verdict == Verdict::Skip).count();
    let marked = rows
        .iter()
        .filter(|r| r.verdict == Verdict::KnownFailure)
        .count();
    let total: f64 = rows.iter().map(|r| r.seconds).sum();
    println!(
        "[sf2-scenarios] {} scenario(s): {passed} passed, {failed} failed, {skipped} skipped, \
         {marked} known failure(s), {total:.1} s",
        rows.len()
    );
    for record in rows.iter().filter(|r| r.verdict == Verdict::Fixed) {
        println!(
            "  {} passes but is marked known_failure: drop the mark (its `set known_failure` line)",
            record.name
        );
    }
    if failed > 0 {
        1
    } else {
        0
    }
}

/// Whether a SpellForce 2 install is named (the app reads the same variables).
fn installed() -> bool {
    [
        "SPELLFORCE2_INSTALL",
        "SPELLFORCE2_FID_INSTALL",
        "SPELLFORCE2_DOTP_INSTALL",
    ]
    .iter()
    .any(|name| {
        std::env::var_os(name)
            .map(PathBuf::from)
            .is_some_and(|p| p.is_dir())
    })
}

/// The cargo target directory of this checkout: the lane's own, else `target/`.
fn target_dir(root: &Path) -> PathBuf {
    std::env::var_os("CARGO_TARGET_DIR")
        .filter(|v| !v.is_empty())
        .map_or_else(|| root.join("target"), PathBuf::from)
}

/// The scenario files in `dir`, by stem, sorted.
fn scenario_names(dir: &Path) -> Vec<String> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut names: Vec<String> = entries
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if !path.is_file() {
                return None;
            }
            let name = path.file_stem()?.to_str()?;
            (path.extension()?.to_str()? == "scn").then(|| name.to_string())
        })
        .collect();
    names.sort();
    names
}

/// The scenarios `only` names (comma-separated), or all of them.
fn select(all: &[String], only: Option<&str>) -> Result<Vec<String>, String> {
    let Some(list) = only else {
        return Ok(all.to_vec());
    };
    let mut picked = Vec::new();
    for word in list.split(',').map(str::trim).filter(|w| !w.is_empty()) {
        if !all.iter().any(|name| name == word) {
            return Err(format!("no scenario `{word}` (have: {})", all.join(", ")));
        }
        if !picked.iter().any(|name| name == word) {
            picked.push(word.to_string());
        }
    }
    if picked.is_empty() {
        return Err(format!("`--only {list}` names no scenario"));
    }
    Ok(picked)
}

/// The width a scenario's `set window W H` asks for, pixels.
fn window_width(dir: &Path, name: &str) -> u32 {
    let Ok(text) = std::fs::read_to_string(dir.join(format!("{name}.scn"))) else {
        return DEFAULT_WIDTH;
    };
    for raw in text.lines() {
        let line = raw.split('#').next().unwrap_or("").trim();
        let mut words = line.split_whitespace();
        if words.next() == Some("set") && words.next() == Some("window") {
            if let Some(width) = words.next().and_then(|w| w.parse::<u32>().ok()) {
                return width;
            }
        }
    }
    DEFAULT_WIDTH
}

/// How many machine slots a scenario's window takes.
fn slots_wanted(dir: &Path, name: &str) -> usize {
    sf_testkit::slots::slots_for_width(window_width(dir, name)).clamp(1, MAX_SLOTS)
}

/// A stamp for this run: the unix time in seconds, with a `-N` suffix if two runs start in one
/// second.
fn fresh_run_root(root: &Path) -> PathBuf {
    let base = root.join("target").join("sf2-scenario-runs");
    let stamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    for n in 0..100 {
        let candidate = if n == 0 {
            base.join(format!("{stamp}"))
        } else {
            base.join(format!("{stamp}-{n}"))
        };
        if !candidate.exists() {
            return candidate;
        }
    }
    base.join(format!("{stamp}-full"))
}

/// Play one scenario in its own run directory.
fn play_one(exe: &Path, name: &str, dir: &Path, run_root: &Path) -> Record {
    let run_dir = run_root.join(name);
    let _ = std::fs::remove_dir_all(&run_dir);
    let start_error = std::fs::create_dir_all(&run_dir).err();
    if let Some(e) = start_error {
        return Record {
            name: name.to_string(),
            verdict: Verdict::Fail,
            seconds: 0.0,
            run_dir,
            reason: format!("cannot make the run directory: {e}"),
        };
    }
    let scenario = dir.join(format!("{name}.scn"));
    let started = Instant::now();
    let output = Command::new(exe)
        .arg("--scenario")
        .arg(&scenario)
        .arg("--run-dir")
        .arg(&run_dir)
        // An unattended run: a `handover` ends the run instead of waiting for the player.
        .env("OPENFORCE_HANDOVER", "end")
        .stdin(Stdio::null())
        .output();
    let seconds = started.elapsed().as_secs_f64();
    match output {
        Ok(output) => {
            let mut text = String::from_utf8_lossy(&output.stdout).into_owned();
            text.push_str(&String::from_utf8_lossy(&output.stderr));
            let _ = std::fs::write(run_dir.join("app.log"), &text);
            let verdict = verdict_for(output.status.success(), &text);
            Record {
                name: name.to_string(),
                verdict,
                seconds,
                run_dir,
                reason: reason_line(&text),
            }
        }
        Err(e) => Record {
            name: name.to_string(),
            verdict: Verdict::Fail,
            seconds,
            run_dir,
            reason: format!("cannot start {}: {e}", exe.display()),
        },
    }
}

/// The verdict from a process's exit code and its log, worded as SF1's harness words them
/// (`xtask/src/scenarios.rs::verdict`).
fn verdict_for(success: bool, log: &str) -> Verdict {
    // A stated skip is the scenario's own line (`scenario <name>: SKIP: <why>`), never a word in a
    // note or a step's text (SF1's rule, worded the same).
    let skipped = log
        .lines()
        .any(|line| line.contains(": SKIP:") && line.contains("scenario "));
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

/// The scenario's own verdict line (the last one), or the last non-empty line.
fn reason_line(log: &str) -> String {
    log.lines()
        .rev()
        .find(|line| line.starts_with("scenario ") && line.contains(": "))
        .or_else(|| log.lines().rev().find(|line| !line.trim().is_empty()))
        .unwrap_or("")
        .trim()
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sf2-scenarios-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap_or_default();
        dir
    }

    #[test]
    fn a_lane_scenario_is_found_and_selected() {
        let dir = temp("names");
        for name in ["b_second", "a_first"] {
            std::fs::write(dir.join(format!("{name}.scn")), "wait 1s\n").unwrap_or_default();
        }
        std::fs::write(dir.join("notes.txt"), "").unwrap_or_default();
        std::fs::create_dir_all(dir.join("sub.scn")).unwrap_or_default();
        let all = scenario_names(&dir);
        assert_eq!(all, vec!["a_first".to_string(), "b_second".to_string()]);
        assert_eq!(select(&all, None).ok(), Some(all.clone()));
        assert_eq!(
            select(&all, Some("b_second,a_first,b_second")).ok(),
            Some(vec!["b_second".to_string(), "a_first".to_string()])
        );
        let err = select(&all, Some("a_first,nope")).err().unwrap_or_default();
        assert!(err.contains("nope"), "{err}");
        assert!(select(&all, Some(" , ")).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_window_width_comes_from_the_set_line() {
        let dir = temp("width");
        std::fs::write(
            dir.join("wide.scn"),
            "# a comment\nset campaign shadowwars\nset window 3840 2160\n",
        )
        .unwrap_or_default();
        std::fs::write(dir.join("plain.scn"), "wait 1s\n").unwrap_or_default();
        assert_eq!(window_width(&dir, "wide"), 3840);
        assert_eq!(window_width(&dir, "plain"), DEFAULT_WIDTH);
        assert_eq!(window_width(&dir, "missing"), DEFAULT_WIDTH);
        assert_eq!(slots_wanted(&dir, "plain"), 1);
        assert!(slots_wanted(&dir, "wide") <= MAX_SLOTS);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_verdict_words_are_sf1s() {
        assert_eq!(
            verdict_for(true, "scenario a: PASS (3 frames)"),
            Verdict::Pass
        );
        assert_eq!(
            verdict_for(true, "scenario a: KNOWN FAILURE (why): line 2: x"),
            Verdict::KnownFailure
        );
        assert_eq!(
            verdict_for(true, "scenario a: FIXED: it passes"),
            Verdict::Fixed
        );
        assert_eq!(
            verdict_for(true, "note: SKIP: nothing\nscenario a: PASS"),
            Verdict::Pass
        );
        assert_eq!(
            verdict_for(false, "scenario a: FAIL at line 3: x"),
            Verdict::Fail
        );
        assert!(Verdict::Fail.fails());
        assert!(Verdict::Fixed.fails());
        assert!(!Verdict::Pass.fails());
        assert!(!Verdict::Skip.fails());
        assert!(!Verdict::KnownFailure.fails());
    }

    #[test]
    fn the_run_stamp_is_fresh() {
        let root = temp("stamp");
        let first = fresh_run_root(&root);
        std::fs::create_dir_all(&first).unwrap_or_default();
        let second = fresh_run_root(&root);
        assert_ne!(first, second);
        assert!(second.to_string_lossy().contains(&format!(
            "{}",
            first.file_name().unwrap_or_default().to_string_lossy()
        )));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_reason_is_the_last_verdict_line() {
        let log = "openforce-sf2: map x\nscenario a: PASS (3 frames, 3 ticks)\n";
        assert!(reason_line(log).starts_with("scenario a: PASS"));
        let crash = "thread panicked\n\n";
        assert_eq!(reason_line(crash), "thread panicked");
    }
}
