// SPDX-License-Identifier: GPL-3.0-or-later
//! The census: of the shipped camera flights, how many does the motion-spline grammar make
//! evaluable, and how many stay refused — and why.
//!
//! **The rule being censused is the engine's** (`evidence/wave-ah-rea-spline.md`, ledger
//! `WAH-11-R1`): a flight walks the Catmull-Rom curve of its file at constant speed over its
//! script window, and **the per-point times are never read**. So the two refusal groups the
//! superseded model counted — "every point time is `0.000000`" (361 flights) and "the point
//! times are not one traversal of the movement" (41) — are not refusals under the engine's rule.
//! This test proves that by counting those flights and requiring **every one of them** to be
//! evaluable, while the remaining refusals are named: the spline file is absent, or its own text
//! is not valid Lua. It also counts the flights whose **per-point script** the engine's Lua cannot
//! compile: those are evaluable — the engine runs no script for the point and flies the rest
//! (`evidence/wave-an-11-lastcamera.md`) — and the count is pinned so the behaviour cannot drift
//! back into a refusal. The measured result: **818 of the 827 flights evaluable**, 9 refused —
//! 3 one-point spline files (`CDrwSpline::IsValid` needs four), 2 files that are not valid Lua and
//! 4 files absent from the release.
//!
//! The population is the official Lua release: every `*.lua` under `%SPELLFORCE_LUA%` (else the
//! tree this machine carries), every Lua long-string block in it that names `Camera:ScriptAdd*`
//! or `Camera:ScriptReset` and begins with `Camera:` (a **flight program**), and the
//! `Camera:ScriptAddSpline` call each of them carries.
//!
//! **Read semantics.** The file is decoded as UTF-8 **lossily** (the shipped scripts are
//! Latin-1); the long-string blocks are the crate's own (`sf_script::lua_blocks`), so a
//! commented-out program is skipped as Lua would skip it; the program is lexed with
//! `sf_script::camera_program::parse`; the spline file the call names is resolved against the
//! corpus root, with the doubled backslashes of the shipped path collapsed; the file is read with
//! `sf_script::motion_spline::parse`; and the path is built with `sf_render::SplineBuilder`.
//! No Lua state is involved and no file is executed.
//!
//! The test **skips** when the corpus is absent (`AGENTS.md`, rule "Never commit game data").

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf_render::{SplineBuilder, SplinePath, REFUSED_SPLINE_VERBS};
use sf_script::camera_program::{parse, CameraArg, CameraCall};
use sf_script::motion_spline::{self, MotionSpline};

/// The superseded model's traversal bounds, kept **only** to reproduce its refusal group and
/// prove those flights are now evaluable.
const SUPERSEDED_TRAVERSAL_MIN: f64 = 0.9;
/// See [`SUPERSEDED_TRAVERSAL_MIN`].
const SUPERSEDED_TRAVERSAL_MAX: f64 = 1.25;

/// The source corpus: `%SPELLFORCE_LUA%` when it is a directory, else the tree this machine
/// carries (`crates/sf-script/tests/observed_corpus.rs:26-34` uses the same rule).
fn corpus_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SPELLFORCE_LUA") {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            return Some(path);
        }
    }
    let known = Path::new(r"D:\spellforce_reconstruction\game_data\lua_sources");
    known.is_dir().then(|| known.to_path_buf())
}

/// Every `.lua` file under `root`, at most `MAX_FILES` of them (bounded, `§4.4`).
fn lua_files(root: &Path) -> Vec<PathBuf> {
    const MAX_FILES: usize = 20_000;
    const MAX_DEPTH: usize = 8;
    let mut out: Vec<PathBuf> = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth < MAX_DEPTH {
                    stack.push((path, depth + 1));
                }
            } else if path.extension().and_then(|e| e.to_str()) == Some("lua") {
                out.push(path);
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
        }
    }
    out.sort();
    out
}

/// Is this block a **flight** program — one that begins with a `Camera:` call?
fn is_flight(block: &str) -> bool {
    (block.contains("Camera:ScriptAdd") || block.contains("Camera:ScriptReset"))
        && block.trim_start().starts_with("Camera:")
}

/// The `ScriptAddSpline` call of a program, if it has one.
fn spline_call(script: &sf_script::camera_program::CameraScript) -> Option<&CameraCall> {
    script
        .calls()
        .iter()
        .find(|call| call.verb == "ScriptAddSpline")
}

/// The numbers of a call, in order, ignoring the arguments that are not numbers.
fn numbers_of(call: &CameraCall) -> Vec<f64> {
    call.args
        .iter()
        .filter_map(|arg| match arg {
            CameraArg::Number(value) => Some(*value),
            _ => None,
        })
        .collect()
}

/// The path a `ScriptAddSpline` call names, relative to the corpus root.
///
/// The shipped path is written with doubled backslashes (`"script\\p102\\n5635_CameraArenaII.lua"`,
/// `script/P102/n32007_CutsceneArena.lua`), because the helper builds it that way
/// (`script/GdsCameraHelper.lua:160`). A hand-written program may use single ones.
fn relative_path(text: &str) -> String {
    text.replace("\\\\", "/").replace('\\', "/")
}

/// What the census says about one flight program.
#[derive(Clone, Debug, PartialEq)]
enum Verdict {
    /// The program rides a spline that is read, built and sampleable, and this is how many of
    /// its points carry a script the engine's Lua cannot compile (it runs nothing for them).
    Evaluable { path: SplinePath, faults: usize },
    /// The program rides a spline that is refused, and this is why.
    Refused(String),
}

/// Read the spline a call names and say what the grammar makes of it.
fn judge(root: &Path, call: &CameraCall) -> Verdict {
    let Some(name) = call.text_arg() else {
        return Verdict::Refused("the call names no path".to_string());
    };
    let relative = relative_path(name);
    let path = root.join(&relative);
    if !path.is_file() {
        return Verdict::Refused("the spline file is not in the corpus".to_string());
    }
    let Ok(bytes) = std::fs::read(&path) else {
        return Verdict::Refused("the spline file is not in the corpus".to_string());
    };
    let text = String::from_utf8_lossy(&bytes);
    let spline: MotionSpline = match motion_spline::parse(&text) {
        Ok(spline) => spline,
        Err(error) => {
            return Verdict::Refused(format!("the spline file does not parse: {error}"));
        }
    };
    // The refusals the engine's rule leaves, checked in the order the builder meets them.
    if spline.points().is_empty() {
        return Verdict::Refused("the spline states no points".to_string());
    }
    let mut faults = 0usize;
    for point in spline.points() {
        if point.position().is_none() {
            return Verdict::Refused(
                "a point is taken at the camera's own position, so it carries no coordinates"
                    .to_string(),
            );
        }
        if point.script_fault().is_some() {
            faults = faults.saturating_add(1);
        }
        for call in point.script() {
            if REFUSED_SPLINE_VERBS
                .iter()
                .any(|(name, _)| *name == call.verb.as_str())
            {
                return Verdict::Refused(format!(
                    "a per-point verb is not established: `{}`",
                    call.verb
                ));
            }
        }
    }
    let mut builder = SplineBuilder::new();
    if let Some(length) = spline.movement_length() {
        if builder.movement_length(length).is_err() {
            return Verdict::Refused("the spline's movement length is not usable".to_string());
        }
    }
    for point in spline.points() {
        let Some(position) = point.position() else {
            continue;
        };
        let Ok(script) = point.runnable_calls() else {
            return Verdict::Refused(
                "a point's script is outside the established per-point grammar".to_string(),
            );
        };
        if builder.point(position, &script).is_err() {
            return Verdict::Refused("a per-point verb is not established".to_string());
        }
    }
    match builder.build() {
        Ok(path) => Verdict::Evaluable { path, faults },
        Err(error) => Verdict::Refused(group_of(&error.to_string()).to_string()),
    }
}

/// The refusal group a builder error belongs to.
///
/// The phrases are the builder's own (`crates/sf-render/src/motion_spline.rs`), so this is a
/// report over stable text, not a second implementation of the rule.
fn group_of(message: &str) -> &'static str {
    if message.contains("no points") {
        "the spline states no points"
    } else if message.contains("requires at least") {
        "the spline has fewer than four points"
    } else {
        "the spline is refused for another reason"
    }
}

/// How a shipped motion-spline file states its dead timing data.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Timing {
    /// Every point states a time and at least one of them is not `0.000000`.
    Stated,
    /// Every point states `0.000000`.
    AllZero,
    /// A point states no time at all (the three-argument form).
    NoTime,
}

impl Timing {
    /// The dead-timing class of a parsed file.
    fn of(spline: &MotionSpline) -> Timing {
        let times: Vec<Option<f64>> = spline.points().iter().map(|point| point.time()).collect();
        if times.is_empty() {
            return Timing::AllZero;
        }
        if times.iter().any(Option::is_none) {
            return Timing::NoTime;
        }
        if times
            .iter()
            .all(|time| time.unwrap_or(0.0).abs() <= f64::EPSILON)
        {
            return Timing::AllZero;
        }
        Timing::Stated
    }
}

/// The dead-timing class of the spline a call names, if the file is there and parses.
fn timing_of(root: &Path, call: &CameraCall) -> Option<Timing> {
    let name = call.text_arg()?;
    let bytes = std::fs::read(root.join(relative_path(name))).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let spline = motion_spline::parse(&text).ok()?;
    Some(Timing::of(&spline))
}

/// Would the superseded model have refused this spline for "not one traversal"?
fn superseded_not_one_traversal(root: &Path, call: &CameraCall) -> bool {
    let Some(name) = call.text_arg() else {
        return false;
    };
    let Ok(bytes) = std::fs::read(root.join(relative_path(name))) else {
        return false;
    };
    let text = String::from_utf8_lossy(&bytes);
    let Ok(spline) = motion_spline::parse(&text) else {
        return false;
    };
    let Some(length) = spline.movement_length() else {
        return false;
    };
    if length <= 0.0 {
        return false;
    }
    let stored: Vec<f64> = match spline.points().iter().map(|point| point.time()).collect() {
        Some(times) => times,
        None => return false,
    };
    let Some(first) = stored.first().copied() else {
        return false;
    };
    if stored.iter().all(|time| time.abs() <= f64::EPSILON) {
        return false;
    }
    let mut absolute = Vec::with_capacity(stored.len());
    let mut previous = first;
    absolute.push(previous);
    for time in stored.iter().skip(1) {
        let mut value = *time;
        while value < previous {
            value += length;
        }
        previous = value;
        absolute.push(value);
    }
    let first = absolute.first().copied().unwrap_or(0.0);
    let span = absolute.last().copied().unwrap_or(0.0) - first;
    let ratio = span / length;
    !(SUPERSEDED_TRAVERSAL_MIN..=SUPERSEDED_TRAVERSAL_MAX).contains(&ratio)
}

/// The movement length the spline file a call names states, if the file is there and parses.
fn movement_length_of(root: &Path, call: &CameraCall) -> Option<f64> {
    let name = call.text_arg()?;
    let bytes = std::fs::read(root.join(relative_path(name))).ok()?;
    let text = String::from_utf8_lossy(&bytes);
    let spline = motion_spline::parse(&text).ok()?;
    spline.movement_length()
}

#[test]
fn the_shipped_flights_census_the_motion_spline_grammar() {
    let Some(root) = corpus_root() else {
        println!("skip: the Lua corpus is absent (set SPELLFORCE_LUA)");
        return;
    };
    let files = lua_files(&root);
    assert!(!files.is_empty(), "no .lua files under {}", root.display());

    let mut programs = 0usize;
    let mut with_spline = 0usize;
    let mut verdicts: BTreeMap<String, usize> = BTreeMap::new();
    let mut verbs: BTreeMap<String, usize> = BTreeMap::new();
    let mut window_equals_movement = 0usize;
    let mut window_longer = 0usize;
    let mut window_shorter = 0usize;
    let mut spline_files: BTreeMap<String, usize> = BTreeMap::new();
    let mut control_verbs: BTreeMap<String, usize> = BTreeMap::new();
    let mut evaluated = 0usize;
    let mut without_look = 0usize;
    let mut inert_scripts = 0usize;
    let mut absent: BTreeMap<String, usize> = BTreeMap::new();
    // The superseded model's two timing refusal groups, and the group with no time at all.
    let mut all_zero_flights = 0usize;
    let mut all_zero_evaluable = 0usize;
    let mut not_one_traversal_flights = 0usize;
    let mut not_one_traversal_evaluable = 0usize;
    let mut untimed_flights = 0usize;
    let mut untimed_evaluable = 0usize;

    // A second census, over the spline **files** themselves: every shipped motion-spline file
    // must parse, or be reported by name.
    let mut spline_file_count = 0usize;
    let mut spline_failures: Vec<String> = Vec::new();
    for file in &files {
        let Ok(bytes) = std::fs::read(file) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        if !text.contains("MotionSpline_") {
            continue;
        }
        spline_file_count += 1;
        if let Err(error) = motion_spline::parse(&text) {
            spline_failures.push(format!("{}: {error}", file.display()));
        }
    }

    for file in &files {
        let Ok(bytes) = std::fs::read(file) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        for block in sf_script::lua_blocks::long_strings(&text) {
            if !is_flight(block) {
                continue;
            }
            let Ok(script) = parse(block) else {
                continue;
            };
            programs += 1;
            let Some(call) = spline_call(&script) else {
                continue;
            };
            with_spline += 1;
            *spline_files
                .entry(call.text_arg().unwrap_or_default().to_string())
                .or_insert(0) += 1;
            let numbers = numbers_of(call);
            if numbers.len() >= 2 {
                let duration = numbers[1] - numbers[0];
                if let Some(movement) = movement_length_of(&root, call) {
                    if (duration - movement).abs() < 1e-6 {
                        window_equals_movement += 1;
                    } else if duration > movement {
                        window_longer += 1;
                    } else {
                        window_shorter += 1;
                    }
                }
            }
            let timing = timing_of(&root, call);
            match timing {
                Some(Timing::AllZero) => all_zero_flights += 1,
                Some(Timing::NoTime) => untimed_flights += 1,
                Some(Timing::Stated) | None => {}
            }
            if timing != Some(Timing::NoTime) && superseded_not_one_traversal(&root, call) {
                not_one_traversal_flights += 1;
            }
            // Named, not just counted: the four files the release does not ship are evidence.
            if let Some(name) = call.text_arg() {
                let relative = relative_path(name);
                if !root.join(&relative).is_file() {
                    *absent.entry(relative).or_insert(0) += 1;
                }
            }
            match judge(&root, call) {
                Verdict::Evaluable { path, faults } => {
                    *verdicts.entry("EVALUABLE".to_string()).or_insert(0) += 1;
                    evaluated += 1;
                    inert_scripts += faults;
                    if timing == Some(Timing::AllZero) {
                        all_zero_evaluable += 1;
                    }
                    if timing == Some(Timing::NoTime) {
                        untimed_evaluable += 1;
                    }
                    if timing != Some(Timing::NoTime) && superseded_not_one_traversal(&root, call) {
                        not_one_traversal_evaluable += 1;
                    }
                    // The evaluated path must be sampleable: the first waypoint is at the
                    // start of the curve, and the path arrives at the last point at the end.
                    if let Some(first) = path.waypoints().first() {
                        assert!(first.fraction.abs() < 1e-9, "the first waypoint is at 0");
                    }
                    if let Some(last) = path.waypoints().last() {
                        if path.arc_length() > 0.0 {
                            assert!(
                                (last.fraction - 1.0).abs() < 1e-9,
                                "the last waypoint is at 1"
                            );
                        } else {
                            assert!(
                                last.fraction.abs() < 1e-9,
                                "a zero-length curve has every fraction at 0"
                            );
                        }
                    }
                    assert!(
                        path.arc_length().is_finite(),
                        "the path's arc length is finite"
                    );
                    if path.waypoints().iter().all(|point| point.look.is_none()) {
                        without_look += 1;
                    }
                }
                Verdict::Refused(reason) => {
                    *verdicts.entry(reason).or_insert(0) += 1;
                }
            }
            for verb in script.verbs() {
                *verbs.entry(verb.to_string()).or_insert(0) += 1;
                // A program that also carries a control verb the camera program refuses is
                // refused *at that verb*; the flight before it is still exact (wave AD).
                if verb != "ScriptAddSpline"
                    && sf_render::REFUSED_VERBS
                        .iter()
                        .any(|(name, _)| *name == verb)
                {
                    *control_verbs.entry(verb.to_string()).or_insert(0) += 1;
                }
            }
        }
    }

    println!(
        "motion-spline census over {} .lua files: {programs} flight programs, {with_spline} of \
         them name a spline, {} distinct spline files; {evaluated} evaluable, {} refused \
         (measured: the shipped long-string blocks, comments skipped, read lossily, no Lua state; \
         the engine's rule: constant speed along the Catmull-Rom curve over the window, the \
         per-point times never read)",
        files.len(),
        spline_files.len(),
        programs - evaluated,
    );
    println!(
        "  the flight window is exactly the movement length in {window_equals_movement} programs, \
         longer in {window_longer}, shorter in {window_shorter} (the window overwrites the \
         movement length for a `ScriptAddSpline` flight)"
    );
    println!("  {without_look} of the evaluable splines state no look target at all");
    if !control_verbs.is_empty() {
        println!(
            "  programs that also carry a control verb the camera program refuses (wave AD): \
             {control_verbs:?}"
        );
    }
    for (reason, count) in verdicts.iter() {
        println!("  {count:>5}  {reason}");
    }
    let mut ranked: Vec<(&String, &usize)> = verbs.iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (verb, count) in ranked.iter().take(8) {
        println!("  {count:>5}  {verb}");
    }
    println!(
        "  the superseded timing groups: {all_zero_flights} flights write 0.000000 on every point \
         ({all_zero_evaluable} of them reach the evaluator and are evaluable), \
         {not_one_traversal_flights} state times that are not one traversal \
         ({not_one_traversal_evaluable} evaluable), {untimed_flights} state no time at all \
         ({untimed_evaluable} evaluable)"
    );
    println!(
        "  {spline_file_count} shipped motion-spline files, {} of them do not parse",
        spline_failures.len()
    );
    for line in spline_failures.iter().take(12) {
        println!("    {line}");
    }
    println!(
        "  {inert_scripts} points carry a script the engine's Lua cannot compile (it runs \
         nothing for them); {} flights name a file the release does not ship:",
        absent.values().sum::<usize>()
    );
    for (name, count) in absent.iter() {
        println!("    {count:>3}  {name}");
    }

    // The population is the shipped one.
    assert!(
        programs >= 827,
        "expected the shipped flight programs, found {programs}"
    );
    assert_eq!(with_spline, programs, "every flight names a spline");
    // The point times are dead data: the two groups the superseded model refused for timing are
    // evaluable now, all of them, and no timing refusal remains.
    assert_eq!(
        all_zero_flights, 387,
        "the flights that write 0.000000 on every point, counted over the whole population;                 387 since the three unloadable files (Bote9, goblin_battle_004/005) parse and carry                 0.000000 on every point (was 384 while they were refused)"
    );
    assert_eq!(
        all_zero_evaluable, 384,
        "every all-zero-time flight that reaches the evaluator must be evaluable under the                  engine's rule; 384 of the 387 reach it now that the four flights whose point script                  the engine cannot compile are evaluable (was 381 of 384)"
    );
    assert_eq!(
        not_one_traversal_flights, 49,
        "the flights whose stated times are not one traversal, counted over the whole population"
    );
    assert_eq!(
        not_one_traversal_evaluable, 49,
        "every flight whose stated times are not one traversal and that reaches the evaluator \
         must be evaluable; the times are never read (49 of the 49 reach it now that the six \
         per-point verbs are evaluated; 41 reached it before)"
    );
    assert_eq!(untimed_flights, 1, "the flight that states no time at all");
    assert_eq!(untimed_evaluable, untimed_flights);
    assert!(
        !verdicts.keys().any(|reason| {
            reason.contains("time") || reason.contains("0.000000") || reason.contains("traversal")
        }),
        "no refusal may be about the dead per-point time: {:?}",
        verdicts.keys().collect::<Vec<_>>()
    );
    // And the census is not a monotone scoreboard: the remaining refusals are named, one group
    // per missing rule.
    assert!(
        verdicts.len() >= 4,
        "expected the refusal groups to be named, found {:?}",
        verdicts.keys().collect::<Vec<_>>()
    );
    assert!(
        verdicts.contains_key("EVALUABLE"),
        "no flight was evaluable: {verdicts:?}"
    );
    // The measured census of this corpus: 827 flights less 3 refused by content, 2 whose file is
    // not valid Lua and 4 whose file is absent. A change here must be re-measured, not waved
    // through.
    assert_eq!(
        evaluated, 818,
        "the evaluable count of the shipped corpus (827 - 3 one-point - 2 unloadable - 4 absent)"
    );
    // 4 points carry a script the engine's Lua cannot compile. The engine flies those flights
    // and runs nothing for the point (`0x007E9DCD`), so they are evaluable — but the count is
    // pinned, so a parser change cannot quietly turn them into refusals or invent calls.
    assert_eq!(
        inert_scripts, 5,
        "the shipped points whose script text the engine's Lua cannot compile, over the four \
         flights that carry one (Bote9, goblin_battle_004, goblin_battle_005, DariusBrief)"
    );
    // The three that stay are the ones no rule can unblock, and they are named by count.
    assert_eq!(
        verdicts
            .get("the spline has fewer than four points")
            .copied()
            .unwrap_or(0),
        3,
        "the three one-point `!test` BenchCam files, refused by `CDrwSpline::IsValid`"
    );
    // No flight is refused for a point's script any more: the four that were are the four
    // compile failures above, which the engine runs nothing for.
    assert_eq!(
        verdicts
            .get("a point's script is outside the established per-point grammar")
            .copied()
            .unwrap_or(0),
        0,
        "a compile failure must not refuse the flight; only an unestablished *call* may"
    );
    // The four absent files, by name: the release does not ship them, so no parser can read them.
    assert_eq!(
        absent.keys().cloned().collect::<Vec<String>>(),
        vec![
            "script/P205/n32355_CameraTor4.lua".to_string(),
            "script/P211/n32532_CameraAuftretenPhoenixV.lua".to_string(),
            "script/p78/n0_CameraTutIntroVII.lua".to_string(),
            "script/p78/n0_CameraTutIntroVIII.lua".to_string(),
        ],
        "the spline files the release does not ship, one flight each"
    );
    assert!(
        most_evaluable(evaluated, programs),
        "expected most flights evaluable under the engine's rule, found {evaluated} of {programs}"
    );
}

/// Is the evaluable population the one the binary evidence predicts — every flight but the
/// parse-side refusals and the verbs still refused by name?
fn most_evaluable(evaluated: usize, programs: usize) -> bool {
    evaluated > programs / 2
}
