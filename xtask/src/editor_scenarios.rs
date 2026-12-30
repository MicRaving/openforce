// SPDX-License-Identifier: GPL-3.0-or-later
//! The editor's scenarios (`cargo xtask editor-scenarios`): what a modder clicks in the real
//! editor window, played by the same scripted steps the shell already has.
//!
//! A scenario is `apps/editor/scenarios/<name>.scn`, one step per line, `#` comments. It reuses
//! the game's scenario syntax where it fits (`docs/TESTING.md`):
//!
//! * `set window W H`, `set section NAME`, `set timeout 180s`, `set profile release|dev`,
//!   `set known_failure <why>`;
//! * `capture NAME` - writes `NN_NAME.png` from the run's own folder (the shell's `capture:` step);
//! * `wait 1.5s` / `wait 500ms` - the shell's `wait:` step (the wall clock, held frames);
//! * `expect PROBE OP VALUE` - a state check, through the shell's `probe:KEY` step;
//! * `file PATH exists|absent` - a check on the run's own folder after the run (a saved file);
//! * any other line is an editor step of the shell's own vocabulary: `tab:Spells`,
//!   `scripts:open=PATH`, `quests:new=Name`, `saveproject`, ...
//!
//! `@work` is the scenario's folder under `target/editor-runs/<name>/work` and `@install` is the
//! game folder the run reads (`SPELLFORCE_INSTALL`); both are substituted before the shell sees
//! the step. Every run sets `OPENFORCE_EDITOR_SETTINGS` inside its own run folder: a scenario
//! never reads or writes the owner's settings.
//!
//! The run ends when its script is done and its last capture is written; the shell holds a
//! `wait:` for wall-clock time, so a frame count from the start would end the run early
//! (`EDITOR-PROOF-1`).
//!
//! The captures are compared with the references in `apps/editor/scenarios/golden/<name>/` by the
//! same `golden` module the game's scenarios use, with the whole editor frame exact. A sidecar
//! `{"pending": "why"}` marks a capture nobody has approved yet: it is reported PENDING, never
//! compared, and `--approve` skips it.

use std::collections::BTreeMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use crate::golden;
use crate::scenarios::Profile;

/// What to play or check.
#[derive(Clone, Copy, Debug)]
pub struct Options<'a> {
    /// Comma-separated scenario names; all when `None`.
    pub only: Option<&'a str>,
    /// Approve the last run's captures of these scenarios (`all` for every one).
    pub approve: Option<&'a str>,
    /// Do not play: compare (or approve) the last run.
    pub no_run: bool,
    /// Compare the captures with the references.
    pub compare: bool,
    /// The editor's build profile (release: the references).
    pub profile: Profile,
    /// Print the plan and play nothing.
    pub list: bool,
    /// Take the machine's GPU slots from a stuck run.
    pub force: bool,
}

/// One line of a scenario, in the run's order.
#[derive(Clone, Debug, PartialEq)]
enum Line {
    /// A step of the shell's own vocabulary, passed through as it is.
    Step(String),
    /// `capture NAME`.
    Capture(String),
    /// `expect PROBE OP VALUE`: the runner checks the `probe:PROBE` line the step prints.
    Expect {
        probe: String,
        op: String,
        value: String,
    },
    /// `file PATH exists|absent`, checked after the run (relative to the run's own folder).
    File { path: String, present: bool },
}

/// A scenario file: its settings and its lines in order.
#[derive(Clone, Debug, PartialEq)]
struct Scenario {
    name: String,
    window: Option<(u32, u32)>,
    section: Option<String>,
    timeout: Duration,
    known_failure: Option<String>,
    /// `set gamedata PATH`: the curated game folder of the run (`OPENFORCE_GAMEDATA`), relative
    /// to the repository root - a committed fixture of ours.
    gamedata: Option<String>,
    lines: Vec<Line>,
}

/// Where the editor's scenario files and references live.
fn scenarios_dir(root: &Path) -> PathBuf {
    root.join("apps").join("editor").join("scenarios")
}

/// Where the references live.
fn golden_dir(root: &Path) -> PathBuf {
    scenarios_dir(root).join("golden")
}

/// The run folders (`target/editor-runs/<name>`).
fn runs_dir(root: &Path) -> PathBuf {
    root.join("target").join("editor-runs")
}

/// The default wall-clock limit of a scenario (its `set timeout` overrides it).
const DEFAULT_TIMEOUT: Duration = Duration::from_secs(180);
/// The file in the run folder a scripted Play writes the game's own messages into
/// (`OPENFORCE_EDITOR_PLAY_LOG`).
const PLAY_LOG: &str = "play.log";
/// The margin the limit adds to the scenario's own `set timeout`.
const TIMEOUT_MARGIN: Duration = Duration::from_secs(120);

/// Parse a scenario file. `default_profile` is only used to check the `profile` setting.
fn parse(name: &str, text: &str, _default_profile: Profile) -> Result<Scenario, String> {
    let mut scenario = Scenario {
        name: name.to_string(),
        window: None,
        section: None,
        timeout: DEFAULT_TIMEOUT,
        known_failure: None,
        gamedata: None,
        lines: Vec::new(),
    };
    for (index, raw) in text.lines().enumerate() {
        let line = raw.trim();
        let line_no = index + 1;
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (verb, rest) = line.split_once(' ').unwrap_or((line, ""));
        let rest = rest.trim();
        match verb {
            "set" => {
                let (key, value) = rest
                    .split_once(' ')
                    .map(|(k, v)| (k.trim(), v.trim()))
                    .ok_or_else(|| format!("{name}:{line_no}: `set` needs a key and a value"))?;
                match key {
                    "window" => {
                        let (w, h) = value
                            .split_once(|c: char| c == 'x' || c.is_whitespace())
                            .ok_or_else(|| {
                                format!(
                                    "{name}:{line_no}: set window needs W H or WxH, got '{value}'"
                                )
                            })?;
                        let number = |s: &str| {
                            s.trim().parse::<u32>().map_err(|_| {
                                format!("{name}:{line_no}: set window needs numbers, got '{s}'")
                            })
                        };
                        scenario.window = Some((number(w)?, number(h)?));
                    }
                    "section" => scenario.section = Some(value.to_string()),
                    "timeout" => {
                        scenario.timeout = parse_seconds(value)
                            .map_err(|e| format!("{name}:{line_no}: set timeout: {e}"))?
                    }
                    "known_failure" => scenario.known_failure = Some(value.to_string()),
                    "gamedata" => scenario.gamedata = Some(value.to_string()),
                    other => {
                        return Err(format!(
                            "{name}:{line_no}: unknown setting '{other}' (window, section, \
                             timeout, known_failure, gamedata)"
                        ))
                    }
                }
            }
            "capture" if !rest.is_empty() => {
                scenario.lines.push(Line::Capture(rest.to_string()));
            }
            "probe" if !rest.is_empty() => {
                scenario.lines.push(Line::Step(format!("probe:{rest}")));
            }
            "expect" => {
                let mut parts = rest.splitn(3, ' ');
                let (Some(probe), Some(op), Some(value)) =
                    (parts.next(), parts.next(), parts.next())
                else {
                    return Err(format!(
                        "{name}:{line_no}: expect needs PROBE OP VALUE: '{line}'"
                    ));
                };
                let op = op.trim();
                let known = ["==", "!=", "<", "<=", ">", ">=", "contains"];
                if !known.contains(&op) {
                    return Err(format!(
                        "{name}:{line_no}: unknown operator '{op}' (==, !=, <, <=, >, >=, contains)"
                    ));
                }
                scenario.lines.push(Line::Expect {
                    probe: probe.trim().to_string(),
                    op: op.to_string(),
                    value: value.trim().to_string(),
                });
            }
            "file" => {
                let (path, state) = rest
                    .rsplit_once(' ')
                    .map(|(p, s)| (p.trim(), s.trim()))
                    .ok_or_else(|| {
                        format!("{name}:{line_no}: file needs PATH exists|absent: '{line}'")
                    })?;
                let present = match state {
                    "exists" => true,
                    "absent" => false,
                    other => {
                        return Err(format!(
                            "{name}:{line_no}: file takes exists or absent, got '{other}'"
                        ))
                    }
                };
                scenario.lines.push(Line::File {
                    path: path.to_string(),
                    present,
                });
            }
            "wait" if !rest.is_empty() => {
                let seconds = parse_seconds(rest).map_err(|e| format!("{name}:{line_no}: {e}"))?;
                scenario
                    .lines
                    .push(Line::Step(format!("wait:{}", seconds.as_secs_f32())));
            }
            // Every other line is the shell's own vocabulary, passed through unchanged.
            _ => scenario.lines.push(Line::Step(line.to_string())),
        }
    }
    Ok(scenario)
}

/// `2s`, `500ms`, `1.5` or `0.25s` as a duration.
fn parse_seconds(text: &str) -> Result<Duration, String> {
    let text = text.trim();
    let (number, scale) = if let Some(ms) = text.strip_suffix("ms") {
        (ms, 0.001)
    } else if let Some(s) = text.strip_suffix('s') {
        (s, 1.0)
    } else {
        (text, 1.0)
    };
    let value: f64 = number
        .trim()
        .parse()
        .map_err(|_| format!("expected a time (2s, 500ms, 1.5), got '{text}'"))?;
    Ok(Duration::from_secs_f64((value * scale).max(0.0)))
}

/// The shell's `--script` argument for a scenario, with the run's paths substituted: every step
/// but the post-run `file` checks, the captures as `capture:NAME`, the expectations as the
/// `probe:` whose line they check.
fn script_of(scenario: &Scenario, install: &str, work: &str) -> String {
    let substitute = |text: &str| text.replace("@install", install).replace("@work", work);
    scenario
        .lines
        .iter()
        .filter_map(|line| match line {
            Line::Step(step) => Some(substitute(step)),
            Line::Capture(name) => Some(format!("capture:{name}")),
            Line::Expect { probe, .. } => Some(format!("probe:{probe}")),
            Line::File { .. } => None,
        })
        .collect::<Vec<_>>()
        .join(";")
}

/// One `expect` line and where the value it checks comes from.
#[derive(Clone, Debug)]
struct Expectation {
    probe: String,
    op: String,
    value: String,
}

/// The expectations of a scenario, in file order (one `probe:` step each, in the same order).
fn expectations(scenario: &Scenario) -> Vec<Expectation> {
    scenario
        .lines
        .iter()
        .filter_map(|line| match line {
            Line::Expect { probe, op, value } => Some(Expectation {
                probe: probe.clone(),
                op: op.clone(),
                value: value.clone(),
            }),
            _ => None,
        })
        .collect()
}

/// Whether a probe value satisfies an expectation. Numbers compare as numbers when both sides
/// are numbers; everything else compares as the exact text, or `contains` for a substring.
fn holds(actual: &str, op: &str, wanted: &str) -> bool {
    if let (Ok(a), Ok(b)) = (actual.trim().parse::<f64>(), wanted.trim().parse::<f64>()) {
        return match op {
            "==" => a == b,
            "!=" => a != b,
            "<" => a < b,
            "<=" => a <= b,
            ">" => a > b,
            ">=" => a >= b,
            _ => false,
        };
    }
    match op {
        "==" => actual == wanted,
        "!=" => actual != wanted,
        "contains" => actual.contains(wanted),
        _ => false,
    }
}

/// The probe lines the shell printed, in order: `(key, value)`.
fn probe_lines(stdout: &str) -> Vec<(String, String)> {
    stdout
        .lines()
        .filter_map(|line| line.trim().strip_prefix("editor-probe:"))
        .filter_map(|rest| {
            let (key, value) = rest.split_once('=')?;
            Some((key.trim().to_string(), value.trim().to_string()))
        })
        .collect()
}

/// Check the probe lines against the expectations. Returns the failures, each in words. An
/// expectation whose value starts with `@` compares with the **last** value that probe printed in
/// the run (`expect script.cursor_line == @script.lines`: the caret is on the script's last line
/// without hard-coding the shipped file's line count).
fn check_expectations(expected: &[Expectation], printed: &[(String, String)]) -> Vec<String> {
    let last: BTreeMap<&str, &str> = printed
        .iter()
        .map(|(key, value)| (key.as_str(), value.as_str()))
        .collect();
    let mut failures = Vec::new();
    let mut seen: BTreeMap<&str, usize> = BTreeMap::new();
    for (key, value) in printed {
        let count = seen.entry(key.as_str()).or_insert(0);
        *count += 1;
        let Some(expect) = expected.iter().filter(|e| e.probe == *key).nth(*count - 1) else {
            continue;
        };
        let wanted = match expect.value.strip_prefix('@') {
            Some(other) => match last.get(other) {
                Some(reading) => (*reading).to_string(),
                None => {
                    failures.push(format!(
                        "{} {} @{other}: that probe never ran in this scenario",
                        expect.probe, expect.op
                    ));
                    continue;
                }
            },
            None => expect.value.clone(),
        };
        if !holds(value, &expect.op, &wanted) {
            failures.push(format!(
                "{} {} {} (the run says {value:?})",
                expect.probe, expect.op, expect.value
            ));
        }
    }
    for expect in expected {
        let printed_for_key = printed.iter().filter(|(k, _)| *k == expect.probe).count();
        let expected_for_key = expected.iter().filter(|e| e.probe == expect.probe).count();
        if printed_for_key < expected_for_key && printed_for_key == 0 {
            failures.push(format!(
                "{}: nothing was probed (a step before it failed or never ran)",
                expect.probe
            ));
        }
    }
    failures
}

/// Play one scenario. Returns the failures (empty: it passed) and the run folder.
fn play(
    root: &Path,
    exe: &Path,
    scenario: &Scenario,
    install: &str,
    force: bool,
) -> (Vec<String>, PathBuf) {
    let run_dir = runs_dir(root).join(&scenario.name);
    let work = run_dir.join("work");
    let mut failures = Vec::new();
    if let Err(e) = std::fs::remove_dir_all(&run_dir) {
        if run_dir.exists() {
            return (
                vec![format!("cannot clear {}: {e}", run_dir.display())],
                run_dir,
            );
        }
    }
    for dir in [&run_dir, &work] {
        if let Err(e) = std::fs::create_dir_all(dir) {
            return (
                vec![format!("cannot make {}: {e}", dir.display())],
                run_dir.clone(),
            );
        }
    }
    let settings = run_dir.join("editor-settings.json");
    let work = format!("target/editor-runs/{}/work", scenario.name);
    let script = script_of(scenario, install, &work);
    let mut command = Command::new(exe);
    command
        .current_dir(root)
        .args(["--settings"])
        .arg(&settings)
        .args(["--capture-dir"])
        .arg(&run_dir)
        .env("OPENFORCE_EDITOR_SETTINGS", &settings)
        // The publisher folder (author key) lives in the run's own work folder: a scenario never
        // reads or writes the machine's %APPDATA%/OpenForce/publisher.
        .env(
            "OPENFORCE_PUBLISHER_DIR",
            run_dir.join("work").join("publisher"),
        )
        .env("SPELLFORCE_INSTALL", install)
        .arg("--script")
        .arg(&script)
        .env("OPENFORCE_EDITOR_PLAY_LOG", run_dir.join(PLAY_LOG))
        .stdin(Stdio::null());
    if let Some(folder) = &scenario.gamedata {
        command.env("OPENFORCE_GAMEDATA", root.join(folder));
    }
    if let Some((w, h)) = scenario.window {
        command.args(["--width", &w.to_string(), "--height", &h.to_string()]);
    }
    if let Some(section) = &scenario.section {
        command.args(["--section", section]);
    }
    let limit = scenario.timeout + TIMEOUT_MARGIN;
    let played = {
        let _slot = sf_testkit::slots::take(&sf_testkit::slots::slot_home(root), 1, force);
        run_limited(&mut command, limit)
    };
    let (stdout, stderr, ok) = match played {
        Ok(done) => done,
        Err(e) => {
            return (
                vec![format!("cannot start {}: {e}", exe.display())],
                run_dir,
            )
        }
    };
    let log = format!("{stdout}\n{stderr}");
    let _ = std::fs::write(run_dir.join("run.log"), &log);
    if !ok {
        failures.push(format!(
            "the editor ended with a failure (see {})",
            run_dir.join("run.log").display()
        ));
        // The editor's own last word on a failed run (its `editor: ...` line).
        if let Some(last) = stderr.lines().rev().find(|l| l.starts_with("editor: ")) {
            failures.push(last.to_string());
        }
    }
    failures.extend(check_expectations(
        &expectations(scenario),
        &probe_lines(&stdout),
    ));
    for line in &scenario.lines {
        if let Line::File { path, present } = line {
            let resolved = run_dir.join(path.trim().replace('\\', "/"));
            let exists = resolved.exists();
            if exists != *present {
                failures.push(format!(
                    "file {path} {} but it {}",
                    if *present { "exists" } else { "absent" },
                    if exists { "is there" } else { "is missing" }
                ));
            }
        }
    }
    (failures, run_dir)
}

/// Run a child with both outputs captured and a wall-clock limit; past the limit its process tree
/// is killed (only the process this run started, never one by image name).
fn run_limited(cmd: &mut Command, limit: Duration) -> std::io::Result<(String, String, bool)> {
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()?;
    let mut out_pipe = child.stdout.take();
    let mut err_pipe = child.stderr.take();
    let out_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = out_pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let err_reader = std::thread::spawn(move || {
        let mut buf = Vec::new();
        if let Some(p) = err_pipe.as_mut() {
            let _ = p.read_to_end(&mut buf);
        }
        String::from_utf8_lossy(&buf).into_owned()
    });
    let started = Instant::now();
    let status = loop {
        if let Some(status) = child.try_wait()? {
            break Some(status);
        }
        if started.elapsed() >= limit {
            kill_tree(&mut child);
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    let stdout = out_reader.join().unwrap_or_default();
    let stderr = err_reader.join().unwrap_or_default();
    let ok = status.is_some_and(|s| s.success());
    let stderr = if status.is_none() {
        format!(
            "timed out after {:.0} s (killed)\n{stderr}",
            limit.as_secs_f64()
        )
    } else {
        stderr
    };
    Ok((stdout, stderr, ok))
}

/// Kill a child and everything it started (`taskkill /T` on Windows), by its own pid.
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

/// The scenario names `--only` selects, or every file in the folder.
fn names(root: &Path, only: Option<&str>) -> Vec<String> {
    let dir = scenarios_dir(root);
    let mut all: Vec<String> = std::fs::read_dir(&dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let path = entry.path();
            if path.extension().and_then(|e| e.to_str()) != Some("scn") {
                return None;
            }
            path.file_stem()
                .and_then(|stem| stem.to_str())
                .map(str::to_string)
        })
        .collect();
    all.sort();
    let Some(only) = only else {
        return all;
    };
    let wanted: Vec<&str> = only
        .split(',')
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    all.into_iter()
        .filter(|name| wanted.contains(&name.as_str()))
        .collect()
}

/// The game folder a run reads: `SPELLFORCE_INSTALL`, else the `game_data/gamefiles_shard` folder
/// beside the checkout (a worktree under `.claude\worktrees` finds it a few levels up).
fn install_dir(root: &Path) -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let mut at = Some(root);
    for _ in 0..5 {
        let dir = at?;
        let sibling = dir.parent()?.join("game_data").join("gamefiles_shard");
        if sibling.is_dir() {
            return Some(sibling);
        }
        at = dir.parent();
    }
    None
}

/// The editor binary of a profile under the target dir.
fn editor_exe(root: &Path, profile: Profile) -> PathBuf {
    let target = std::env::var_os("CARGO_TARGET_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| root.join("target"));
    let dir = match profile {
        Profile::Release => "release",
        Profile::Dev => "debug",
    };
    target.join(dir).join(if cfg!(windows) {
        "editor.exe"
    } else {
        "editor"
    })
}

/// Whether a scenario presses Play: the editor then starts the game built beside it, so the run
/// builds the game too.
fn plays_the_game(scenario: &Scenario) -> bool {
    scenario
        .lines
        .iter()
        .any(|line| matches!(line, Line::Step(step) if step == "play"))
}

/// Build the editor (and the game, when a scenario presses Play) and return the editor's path.
fn build(root: &Path, profile: Profile, game: bool) -> Result<PathBuf, String> {
    let mut args: Vec<&str> = match profile {
        Profile::Release => vec!["build", "--release", "-p", "editor"],
        Profile::Dev => vec!["build", "-p", "editor"],
    };
    if game {
        args.extend(["-p", "openforce"]);
    }
    let built = Command::new("cargo")
        .args(args)
        .current_dir(root)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !built {
        return Err("cannot build the editor".to_string());
    }
    let exe = editor_exe(root, profile);
    if !exe.is_file() {
        return Err(format!("the build left no {}", exe.display()));
    }
    Ok(exe)
}

/// Compare (or approve) one scenario's captures. Returns the number of failures.
fn check_captures(root: &Path, name: &str, run_dir: &Path, approve: bool) -> usize {
    let golden_root = golden_dir(root);
    if approve {
        match golden::approve(&golden_root, name, run_dir) {
            Ok((written, pending)) => {
                if written.is_empty() && pending.is_empty() {
                    println!(
                        "[editor-scenarios] FAIL {name}: no capture to approve in {}",
                        run_dir.display()
                    );
                    return 1;
                }
                for key in pending {
                    println!("[editor-scenarios] PENDING {name}/{key}: not approved (its sidecar says why)");
                }
                for key in &written {
                    println!("[editor-scenarios] approved {name}/{key}");
                }
                0
            }
            Err(e) => {
                println!("[editor-scenarios] FAIL {name}: approve: {e}");
                1
            }
        }
    } else {
        let captures = golden::run_captures(run_dir);
        if captures.is_empty() {
            println!(
                "[editor-scenarios] FAIL {name}: the run wrote no capture in {}",
                run_dir.display()
            );
            return 1;
        }
        let fallback = golden::editor_regions();
        let mut bad = 0usize;
        let (mut ok, mut pending) = (0usize, 0usize);
        for (key, path) in &captures {
            match golden::check_capture_with(&golden_root, name, key, path, run_dir, &fallback) {
                golden::CaptureVerdict::Ok => {
                    ok += 1;
                    println!("[editor-scenarios] golden {name}/{key}: OK");
                }
                golden::CaptureVerdict::Pending(why) => {
                    pending += 1;
                    println!("[editor-scenarios] golden {name}/{key}: PENDING ({why})");
                }
                golden::CaptureVerdict::Ignored(why) => {
                    println!("[editor-scenarios] golden {name}/{key}: IGNORED ({why})");
                }
                golden::CaptureVerdict::Unapproved => {
                    bad += 1;
                    println!(
                        "[editor-scenarios] FAIL {name}/{key}: no approved reference (look at {}, \
                         then `cargo xtask editor-scenarios --approve {name}`)",
                        path.display()
                    );
                }
                golden::CaptureVerdict::Differs(regions, diff) => {
                    bad += 1;
                    let what: Vec<String> = regions.iter().map(|r| r.describe()).collect();
                    println!("[editor-scenarios] FAIL {name}/{key}: {}", what.join("; "));
                    if let Some(d) = diff {
                        println!(
                            "         diff (reference | current | marked): {}",
                            d.display()
                        );
                    }
                }
                golden::CaptureVerdict::Error(e) => {
                    bad += 1;
                    println!("[editor-scenarios] FAIL {name}/{key}: {e}");
                }
            }
        }
        if ok > 0 {
            println!("[editor-scenarios] golden {name}: {ok} exact, {pending} pending");
        }
        bad
    }
}

/// `cargo xtask editor-scenarios`: play the editor's scenarios, compare their captures.
pub fn run(root: &Path, options: Options<'_>) -> i32 {
    let selected = names(root, options.only);
    if selected.is_empty() {
        println!("[editor-scenarios] FAIL no scenario matches");
        return 1;
    }
    let install = match install_dir(root) {
        Some(dir) => dir,
        None => {
            println!("[editor-scenarios] SKIPPED: no game folder (SPELLFORCE_INSTALL)");
            return 0;
        }
    };
    let install_text = install.to_string_lossy().to_string();
    let mut scenarios = Vec::new();
    for name in &selected {
        let path = scenarios_dir(root).join(format!("{name}.scn"));
        let text = match std::fs::read_to_string(&path) {
            Ok(text) => text,
            Err(e) => {
                println!(
                    "[editor-scenarios] FAIL {name}: cannot read {}: {e}",
                    path.display()
                );
                return 1;
            }
        };
        match parse(name, &text, options.profile) {
            Ok(scenario) => scenarios.push(scenario),
            Err(e) => {
                println!("[editor-scenarios] FAIL {e}");
                return 1;
            }
        }
    }
    if options.list {
        for scenario in &scenarios {
            let captures = scenario
                .lines
                .iter()
                .filter(|l| matches!(l, Line::Capture(_)))
                .count();
            let expects = expectations(scenario).len();
            let window = scenario
                .window
                .map_or_else(|| "default".to_string(), |(w, h)| format!("{w}x{h}"));
            println!(
                "[editor-scenarios] {:<18} {window:>9}  {captures} capture(s), {expects} expectation(s){}",
                scenario.name,
                scenario
                    .known_failure
                    .as_ref()
                    .map_or(String::new(), |_| "  [known failure]".to_string())
            );
        }
        return 0;
    }
    // Approving reads the last run; it never plays.
    if let Some(approve) = options.approve {
        let mut bad = 0usize;
        for scenario in &scenarios {
            if approve != "all"
                && !approve
                    .split(',')
                    .map(str::trim)
                    .any(|n| n == scenario.name)
            {
                continue;
            }
            let run_dir = runs_dir(root).join(&scenario.name);
            if !run_dir.is_dir() {
                println!(
                    "[editor-scenarios] FAIL {}: no run in {} (play it first)",
                    scenario.name,
                    run_dir.display()
                );
                bad += 1;
                continue;
            }
            bad += check_captures(root, &scenario.name, &run_dir, true);
        }
        return i32::from(bad > 0);
    }
    let mut exe = None;
    if !options.no_run {
        let game = scenarios.iter().any(plays_the_game);
        match build(root, options.profile, game) {
            Ok(path) => exe = Some(path),
            Err(e) => {
                println!("[editor-scenarios] FAIL {e}");
                return 1;
            }
        }
    }
    let mut rows: Vec<(String, bool, bool, f64, Vec<String>)> = Vec::new();
    for scenario in &scenarios {
        let started = Instant::now();
        let (failures, run_dir) = if options.no_run {
            let run_dir = runs_dir(root).join(&scenario.name);
            if !run_dir.is_dir() {
                (
                    vec![format!("no run in {} (play it first)", run_dir.display())],
                    run_dir,
                )
            } else {
                let log = std::fs::read_to_string(run_dir.join("run.log")).unwrap_or_default();
                (
                    check_expectations(&expectations(scenario), &probe_lines(&log)),
                    run_dir,
                )
            }
        } else {
            play(
                root,
                exe.as_deref().unwrap_or(Path::new("editor")),
                scenario,
                &install_text,
                options.force,
            )
        };
        let failed = !failures.is_empty();
        let golden_bad = if options.compare && !failed {
            check_captures(root, &scenario.name, &run_dir, false)
        } else {
            0
        };
        // A known failure is reported, not hidden: it does not break the run, and a scenario that
        // starts to pass fails until its mark goes.
        let (tag, verdict_failed) = match (&scenario.known_failure, failed || golden_bad > 0) {
            (Some(_), true) => ("XFAIL", false),
            (Some(why), false) => {
                println!(
                    "[editor-scenarios] {} passes but is marked known_failure: drop the mark ({why})",
                    scenario.name
                );
                ("FIXED", true)
            }
            (None, true) => ("FAIL ", true),
            (None, false) => ("PASS ", false),
        };
        for line in &failures {
            println!("    {line}");
        }
        println!(
            "[editor-scenarios] {tag} {:<18} {:>6.1} s",
            scenario.name,
            started.elapsed().as_secs_f64()
        );
        rows.push((
            scenario.name.clone(),
            verdict_failed,
            scenario.known_failure.is_some(),
            started.elapsed().as_secs_f64(),
            failures,
        ));
    }
    let failed: Vec<&str> = rows
        .iter()
        .filter(|(_, bad, _, _, _)| *bad)
        .map(|(name, ..)| name.as_str())
        .collect();
    let total: f64 = rows.iter().map(|(_, _, _, s, _)| *s).sum();
    println!(
        "[editor-scenarios] {} scenario(s), {total:.1} s; captures and logs: {}",
        rows.len(),
        runs_dir(root).display()
    );
    for (name, ..) in &rows {
        let dir = runs_dir(root).join(name);
        if dir.is_dir() {
            let captures: Vec<String> = golden::run_captures(&dir)
                .into_iter()
                .map(|(key, path)| format!("{key} ({})", path.display()))
                .collect();
            if !captures.is_empty() {
                println!("[editor-scenarios] {name}: {}", captures.join(", "));
            }
        }
    }
    if failed.is_empty() {
        println!("[editor-scenarios] OK");
        0
    } else {
        println!("[editor-scenarios] FAIL {}", failed.join(", "));
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "\
# a comment
set window 1280 800
set timeout 120s
newproject:Sample,target/editor-runs/sample/work/project
tab:Spells
wait 1.5s
wait 250ms
capture spells_view
expect tab == Spells
expect quests.count >= 1
file work/project/project.sfedit exists
";

    fn sample() -> Scenario {
        parse("sample", SAMPLE, Profile::Release).expect("the sample parses")
    }

    #[test]
    fn a_scenario_keeps_its_settings_and_its_lines_in_order() {
        let scenario = sample();
        assert_eq!(scenario.window, Some((1280, 800)));
        assert_eq!(scenario.timeout, Duration::from_secs(120));
        assert_eq!(
            scenario.lines,
            vec![
                Line::Step("newproject:Sample,target/editor-runs/sample/work/project".into()),
                Line::Step("tab:Spells".into()),
                Line::Step("wait:1.5".into()),
                Line::Step("wait:0.25".into()),
                Line::Capture("spells_view".into()),
                Line::Expect {
                    probe: "tab".into(),
                    op: "==".into(),
                    value: "Spells".into()
                },
                Line::Expect {
                    probe: "quests.count".into(),
                    op: ">=".into(),
                    value: "1".into()
                },
                Line::File {
                    path: "work/project/project.sfedit".into(),
                    present: true
                },
            ]
        );
    }

    #[test]
    fn the_script_substitutes_the_run_paths_and_turns_expects_into_probes() {
        let scenario = sample();
        let script = script_of(&scenario, "D:/game", "target/editor-runs/sample/work");
        assert_eq!(
            script,
            "newproject:Sample,target/editor-runs/sample/work/project;tab:Spells;wait:1.5;wait:0.25;\
             capture:spells_view;probe:tab;probe:quests.count"
        );
        let at_work = parse(
            "work",
            "scripts:open=@work/script/UiLoadSave.lua",
            Profile::Release,
        )
        .expect("parses");
        assert_eq!(
            script_of(&at_work, "D:/game", "W"),
            "scripts:open=W/script/UiLoadSave.lua"
        );
    }

    #[test]
    fn an_expectation_fails_on_a_wrong_value_and_on_a_probe_that_never_ran() {
        let expected = expectations(&sample());
        let printed = vec![
            ("tab".to_string(), "Spells".to_string()),
            ("quests.count".to_string(), "0".to_string()),
        ];
        let failures = check_expectations(&expected, &printed);
        assert_eq!(failures.len(), 1, "{failures:?}");
        assert!(
            failures.first().is_some_and(|f| f.contains("quests.count")),
            "{failures:?}"
        );

        let nothing = check_expectations(&expected, &[]);
        assert!(nothing.len() >= 2, "{nothing:?}");
    }

    #[test]
    fn an_expectation_may_compare_with_another_probes_reading() {
        // `expect script.cursor_line == @script.lines`: no hard-coded line count in the scenario.
        let expected = vec![Expectation {
            probe: "script.cursor_line".into(),
            op: "==".into(),
            value: "@script.lines".into(),
        }];
        let printed = vec![
            ("script.lines".to_string(), "93".to_string()),
            ("script.cursor_line".to_string(), "93".to_string()),
        ];
        assert!(check_expectations(&expected, &printed).is_empty());

        let same_key_twice = vec![
            ("script.lines".to_string(), "93".to_string()),
            ("script.cursor_line".to_string(), "1".to_string()),
        ];
        let failures = check_expectations(&expected, &same_key_twice);
        assert_eq!(failures.len(), 1, "{failures:?}");

        // A @key that never printed is a failure, not a pass.
        let missing = vec![("script.cursor_line".to_string(), "93".to_string())];
        let failures = check_expectations(&expected, &missing);
        assert!(
            failures.iter().any(|f| f.contains("never ran")),
            "{failures:?}"
        );
    }

    #[test]
    fn numbers_compare_as_numbers_and_text_exactly() {
        assert!(holds("1", ">=", "1"));
        assert!(!holds("10", "<", "2"));
        assert!(holds("0", "==", "0"));
        assert!(holds("Spells", "==", "Spells"));
        assert!(!holds("Spells", "==", "spells"));
        assert!(holds("UiLoadSave.lua", "contains", "LoadSave"));
        assert!(!holds("7", "==", "yes"));
    }

    #[test]
    fn the_probe_lines_are_read_in_order() {
        let printed = probe_lines(
            "editor: something\neditor-probe: tab = Spells\neditor-probe: quests.count = 2\n",
        );
        assert_eq!(
            printed,
            vec![
                ("tab".to_string(), "Spells".to_string()),
                ("quests.count".to_string(), "2".to_string())
            ]
        );
    }

    #[test]
    fn a_scenario_with_a_bad_setting_or_operator_is_refused() {
        assert!(parse("bad", "set colour red", Profile::Release).is_err());
        assert!(parse("bad", "expect tab ~ Spells", Profile::Release).is_err());
        assert!(parse("bad", "expect tab ==", Profile::Release).is_err());
        assert!(parse("bad", "file work/x.txt maybe", Profile::Release).is_err());
        assert!(parse("bad", "set window 1280", Profile::Release).is_err());
    }

    #[test]
    fn a_capture_has_a_folder_key_that_the_golden_set_reads() {
        // The shell writes `NN_NAME.png`; the golden set drops the order prefix and groups by name.
        let keys = golden::capture_keys(&["01_spells_view", "02_spells_view", "03_after_undo"]);
        assert_eq!(
            keys,
            vec![
                Some("spells_view".to_string()),
                Some("spells_view#2".to_string()),
                Some("after_undo".to_string())
            ]
        );
    }
}
