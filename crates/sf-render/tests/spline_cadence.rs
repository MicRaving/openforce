// SPDX-License-Identifier: GPL-3.0-or-later
//! The untimed motion splines: what the corpus can say about the file's stated times, and the
//! control that says they are not the engine's clock.
//!
//! **The question, after the binary answered it.** A shipped motion-spline file either states a
//! time on every point or it does not. 381 of the 793 shipped files that parse state **no
//! per-point time at all** — 372 write `0.000000` on every point, 9 use the three-argument form.
//! The superseded model treated those as untimed and refused them; the engine does not read the
//! field at all (`evidence/wave-ah-rea-spline.md`, ledger `WAH-11-R1`), so the question changes:
//! **do the file's stated times describe the engine's arrival times?** If they did, the field
//! would be a schedule; if they do not, the corpus corroborates the binary's "dead data".
//!
//! **The candidates.** A constant per-point step; the movement length divided evenly by the
//! number of points (or of the segments); a fixed 0.1 s grid (which is also the engine's GdStep
//! tick of 10 per second); the camera moving at a constant speed along the polyline; and the
//! same along the Catmull-Rom curve — which is the engine's rule, and therefore *our* model.
//!
//! **The measurement.** Over every shipped spline whose stated times form one traversal — the
//! population where a schedule would be visible — **no candidate reproduces the times the file
//! states**, including the engine's own constant-speed rule (0 of 362). The stored times are
//! therefore authored data that the evaluator ignores, not a clock that could be reproduced.
//!
//! **The paired file.** The corpus contains one path shipped twice, once with times and once
//! without (`script/p101/n5536_CameraHauptquartierIII.lua` and `…IV.lua`). It is the sharpest
//! control available: the timed half's times are reproduced by no candidate, and under the
//! engine's rule the two halves are the same path (the times never enter it).
//!
//! **Read semantics.** The population is the shipped Lua release: every `*.lua` under
//! `%SPELLFORCE_LUA%` (else the tree this machine carries). Files are decoded as UTF-8
//! *lossily* (the shipped scripts are Latin-1); a flight program is a long-string block that
//! begins with `Camera:` and names `Camera:ScriptAdd*`/`Camera:ScriptReset`; a motion-spline
//! file is any `.lua` that names `MotionSpline_`; both are read with the crate's own parsers.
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

use sf_render::{SplineBuilder, Vec3};
use sf_script::camera_program::{parse as parse_program, CameraArg, CameraCall};
use sf_script::motion_spline::{self, MotionSpline};

/// How close a candidate cadence has to be to count as a fit: half the tool's 0.1 s grid, so a
/// fit is not an artefact of the grid's own quantisation.
const TOLERANCE: f64 = 0.05;

/// The sub-samples per segment the smoothed-arc candidate measures the curve with. The peer
/// rewrite discretises the same basis the same way
/// (`rewrite/src/render/include/sfr/render/camera/motion_spline.hpp`: 56 samples per span).
const ARC_SAMPLES: usize = 56;

/// The source corpus: `%SPELLFORCE_LUA%` when it is a directory, else the tree this machine
/// carries.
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

/// The path a `ScriptAddSpline` call names, relative to the corpus root.
///
/// The shipped path is written with doubled backslashes, because the helper builds it that way
/// (`script/GdsCameraHelper.lua:160`). A hand-written program may use single ones.
fn relative_path(text: &str) -> String {
    text.replace("\\\\", "/").replace('\\', "/")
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

/// The text argument of a call, if it has one.
fn text_of(call: &CameraCall) -> Option<String> {
    call.text_arg().map(relative_path)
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
    /// The timing class of a parsed file.
    fn of(spline: &MotionSpline) -> Timing {
        let mut times: Vec<Option<f64>> =
            spline.points().iter().map(|point| point.time()).collect();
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
        times.clear();
        Timing::Stated
    }
}

/// A shipped motion-spline file, as the census sees it.
struct Shipped {
    /// The corpus-relative path, with `/` separators.
    name: String,
    /// The parsed file.
    spline: MotionSpline,
    /// The timing class.
    timing: Timing,
}

impl Shipped {
    /// The points' positions, as the geometry key compares them.
    fn positions(&self) -> Vec<[f64; 3]> {
        self.spline
            .points()
            .iter()
            .map(|point| point.position().unwrap_or([f64::NAN; 3]))
            .collect()
    }
}

/// The geometry key: the points' positions, written with the six decimals the files carry.
///
/// Two files with the same key are the **same path**. The coordinates are written with six
/// decimals by the editor's tool, so the key is exact for a path the tool wrote twice.
fn geometry_key(positions: &[[f64; 3]]) -> String {
    let mut key = String::new();
    for position in positions {
        key.push_str(&format!(
            "{:.6},{:.6},{:.6};",
            position[0], position[1], position[2]
        ));
    }
    key
}

/// The candidate cadences: each turns a file's geometry into the arrival times it predicts.
///
/// Every candidate is a function of the geometry and the movement length alone — that is the
/// point of the control: a rule that needs the answer it is supposed to predict is not a rule.
/// The one exception is [`Cadence::ConstantStep`], whose step is *fitted* to the file: that is
/// the most generous reading of the family, and it is deliberately so, because a family that
/// cannot fit even with a free parameter is refuted for good.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cadence {
    /// A constant step per point. The step is *fitted* to the file, which is the most generous
    /// reading of the family: any constant step is allowed.
    ConstantStep,
    /// The movement length divided evenly by the number of segments.
    MovementOverSegments,
    /// The movement length divided evenly by the number of points.
    MovementOverPoints,
    /// A fixed 0.1 s grid — which is also the engine's GdStep tick of ten per second.
    Grid,
    /// The camera moves at a constant speed along the polyline the points make.
    PolylineArc,
    /// The camera moves at a constant speed along the smoothed (Catmull-Rom) curve.
    SmoothArc,
}

/// The candidate cadences, in the order the report lists them.
const CADENCES: [Cadence; 6] = [
    Cadence::ConstantStep,
    Cadence::MovementOverSegments,
    Cadence::MovementOverPoints,
    Cadence::Grid,
    Cadence::PolylineArc,
    Cadence::SmoothArc,
];

impl Cadence {
    /// The candidate's name, as the report writes it.
    fn name(self) -> &'static str {
        match self {
            Cadence::ConstantStep => "a constant per-point step (the step fitted to the file)",
            Cadence::MovementOverSegments => "the movement length divided by the segments",
            Cadence::MovementOverPoints => "the movement length divided by the points",
            Cadence::Grid => "a fixed 0.1 s grid ( = the GdStep tick, ten per second)",
            Cadence::PolylineArc => "a constant speed along the polyline",
            Cadence::SmoothArc => {
                "a constant speed along the Catmull-Rom curve (the engine's rule)"
            }
        }
    }
}

/// The cumulative length of the polyline the points make.
fn polyline_lengths(positions: &[[f64; 3]]) -> Vec<f64> {
    let mut cumulative = Vec::with_capacity(positions.len());
    cumulative.push(0.0);
    for window in positions.windows(2) {
        let [from, to] = window else { continue };
        let step =
            ((to[0] - from[0]).powi(2) + (to[1] - from[1]).powi(2) + (to[2] - from[2]).powi(2))
                .sqrt();
        cumulative.push(cumulative.last().copied().unwrap_or(0.0) + step);
    }
    cumulative
}

/// One point of a clamped Catmull-Rom curve at `amount` between two control points.
fn catmull_rom(
    previous: [f64; 3],
    current: [f64; 3],
    next: [f64; 3],
    following: [f64; 3],
    amount: f64,
) -> [f64; 3] {
    let squared = amount * amount;
    let cubed = squared * amount;
    let mut out = [0.0; 3];
    for axis in 0..3 {
        out[axis] = 0.5
            * ((2.0 * current[axis])
                + (-previous[axis] + next[axis]) * amount
                + (2.0 * previous[axis] - 5.0 * current[axis] + 4.0 * next[axis]
                    - following[axis])
                    * squared
                + (-previous[axis] + 3.0 * current[axis] - 3.0 * next[axis] + following[axis])
                    * cubed);
    }
    out
}

/// The cumulative length of the smoothed curve the points make.
fn smooth_lengths(positions: &[[f64; 3]]) -> Vec<f64> {
    let last = positions.len().saturating_sub(1);
    let mut cumulative = Vec::with_capacity(positions.len());
    cumulative.push(0.0);
    let mut total = 0.0;
    for segment in 0..last {
        let previous = positions[segment.saturating_sub(1)];
        let current = positions[segment];
        let next = positions[segment + 1];
        let following = positions[(segment + 2).min(last)];
        let mut at = current;
        for sample in 1..=ARC_SAMPLES {
            let amount = sample as f64 / ARC_SAMPLES as f64;
            let point = catmull_rom(previous, current, next, following, amount);
            total += ((point[0] - at[0]).powi(2)
                + (point[1] - at[1]).powi(2)
                + (point[2] - at[2]).powi(2))
            .sqrt();
            at = point;
        }
        cumulative.push(total);
    }
    cumulative
}

/// The arrival times a candidate predicts for a file's points.
fn predict(
    cadence: Cadence,
    positions: &[[f64; 3]],
    movement_length: f64,
    stated: &[f64],
) -> Vec<f64> {
    let count = positions.len();
    match cadence {
        Cadence::ConstantStep => {
            let step = if count > 1 {
                (stated[count - 1] - stated[0]) / (count - 1) as f64
            } else {
                0.0
            };
            (0..count)
                .map(|index| stated.first().copied().unwrap_or(0.0) + index as f64 * step)
                .collect()
        }
        Cadence::MovementOverSegments => {
            let step = if count > 1 {
                movement_length / (count - 1) as f64
            } else {
                0.0
            };
            (0..count).map(|index| index as f64 * step).collect()
        }
        Cadence::MovementOverPoints => {
            let step = movement_length / count as f64;
            (0..count).map(|index| index as f64 * step).collect()
        }
        Cadence::Grid => (0..count).map(|index| 0.1 * index as f64).collect(),
        Cadence::PolylineArc => {
            let lengths = polyline_lengths(positions);
            let total = lengths.last().copied().unwrap_or(0.0);
            if total <= 0.0 {
                return vec![0.0; count];
            }
            lengths
                .iter()
                .map(|length| length / total * movement_length)
                .collect()
        }
        Cadence::SmoothArc => {
            let lengths = smooth_lengths(positions);
            let total = lengths.last().copied().unwrap_or(0.0);
            if total <= 0.0 {
                return vec![0.0; count];
            }
            lengths
                .iter()
                .map(|length| length / total * movement_length)
                .collect()
        }
    }
}

/// How far a candidate cadence is from the times the file states: the largest difference.
fn error_of(cadence: Cadence, positions: &[[f64; 3]], movement_length: f64, stated: &[f64]) -> f64 {
    let predicted = predict(cadence, positions, movement_length, stated);
    predicted
        .iter()
        .zip(stated.iter())
        .map(|(one, other)| (one - other).abs())
        .fold(0.0, f64::max)
}

/// The relative arrival times of a file, read the way the renderer reads them: forward from the
/// first point, wrapping one movement length at every step that goes backwards.
fn relative_times(spline: &MotionSpline, movement_length: f64) -> Option<Vec<f64>> {
    let stored: Vec<f64> = spline
        .points()
        .iter()
        .map(|point| point.time())
        .collect::<Option<Vec<f64>>>()?;
    let mut absolute: Vec<f64> = Vec::with_capacity(stored.len());
    let mut previous = *stored.first()?;
    absolute.push(previous);
    for time in stored.iter().skip(1) {
        let mut value = *time;
        while value < previous {
            value += movement_length;
        }
        previous = value;
        absolute.push(value);
    }
    let first = absolute.first().copied().unwrap_or(0.0);
    Some(absolute.iter().map(|time| time - first).collect())
}

/// The number of movements a file's stated times span.
fn traversal_ratio(spline: &MotionSpline, movement_length: f64) -> Option<f64> {
    let times = relative_times(spline, movement_length)?;
    let last = times.last().copied().unwrap_or(0.0);
    Some(last / movement_length)
}

/// Read every shipped motion-spline file.
fn shipped_splines(root: &Path) -> Vec<Shipped> {
    let mut out = Vec::new();
    for file in lua_files(root) {
        let Ok(bytes) = std::fs::read(&file) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        if !text.contains("MotionSpline_") {
            continue;
        }
        let Ok(spline) = motion_spline::parse(&text) else {
            continue;
        };
        let name = file
            .strip_prefix(root)
            .unwrap_or(&file)
            .to_string_lossy()
            .replace('\\', "/");
        let timing = Timing::of(&spline);
        out.push(Shipped {
            name,
            spline,
            timing,
        });
    }
    out
}

/// One flight program, as the census sees it.
struct Flight {
    /// The path the spline call names.
    path: String,
    /// The flight window's start, in seconds.
    since: f64,
    /// The flight window's end, in seconds.
    until: f64,
}

/// Read every shipped flight program that names a spline.
fn flights(root: &Path) -> Vec<Flight> {
    let mut out = Vec::new();
    for file in lua_files(root) {
        let Ok(bytes) = std::fs::read(&file) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        for block in sf_script::lua_blocks::long_strings(&text) {
            if !is_flight(block) {
                continue;
            }
            let Ok(script) = parse_program(block) else {
                continue;
            };
            let Some(call) = spline_call(&script) else {
                continue;
            };
            let Some(path) = text_of(call) else {
                continue;
            };
            let numbers = numbers_of(call);
            if numbers.len() < 2 {
                continue;
            }
            out.push(Flight {
                path,
                since: numbers[0],
                until: numbers[1],
            });
        }
    }
    out
}

/// The measurements of the untimed group.
#[derive(Default)]
struct Untimed {
    /// The files that state no per-point time.
    files: usize,
    /// The files that state `0.000000` on every point.
    all_zero: usize,
    /// The files with a point that states no time at all.
    no_time: usize,
    /// The point counts, counted.
    point_counts: BTreeMap<usize, usize>,
    /// The movement lengths, counted (in milliseconds).
    movement_lengths: BTreeMap<u64, usize>,
    /// The flights whose window is exactly the movement length.
    window_equals: usize,
    /// The flights whose window is longer than the movement length.
    window_longer: usize,
    /// The flights whose window is shorter than the movement length.
    window_shorter: usize,
    /// The untimed files that carry a look target.
    with_look: usize,
    /// The untimed files that carry two or more *different* look targets.
    with_two_targets: usize,
    /// The flight programs whose spline file states `0.000000` on every point.
    all_zero_programs: usize,
    /// The flight programs whose spline file states no time at all.
    no_time_programs: usize,
    /// The flight programs for which the missing timing was the **first** rule the superseded
    /// census met: the file states its points, their positions and their times, and every
    /// per-point verb is one whose meaning is established. These are the programs the old
    /// model counted as "every point time is 0.000000".
    all_zero_first_rule: usize,
    /// The `SetBehaviour` values of the untimed files, counted.
    untimed_behaviour: BTreeMap<String, usize>,
    /// The `SetBehaviour` values of the files that state times, counted.
    stated_behaviour: BTreeMap<String, usize>,
}

#[test]
fn the_untimed_splines_are_measured_and_their_times_are_dead_data() {
    let Some(root) = corpus_root() else {
        println!("skip: the Lua corpus is absent (set SPELLFORCE_LUA)");
        return;
    };
    let shipped = shipped_splines(&root);
    assert!(
        !shipped.is_empty(),
        "no motion-spline files under {}",
        root.display()
    );

    let mut untimed = Untimed::default();
    let mut untimed_names: Vec<&str> = Vec::new();
    for file in shipped.iter() {
        if file.timing == Timing::Stated {
            *untimed
                .stated_behaviour
                .entry(behaviour_of(&file.spline))
                .or_insert(0) += 1;
            continue;
        }
        untimed.files += 1;
        untimed_names.push(&file.name);
        *untimed
            .untimed_behaviour
            .entry(behaviour_of(&file.spline))
            .or_insert(0) += 1;
        match file.timing {
            Timing::AllZero => untimed.all_zero += 1,
            Timing::NoTime => untimed.no_time += 1,
            Timing::Stated => {}
        }
        *untimed
            .point_counts
            .entry(file.spline.points().len())
            .or_insert(0) += 1;
        if let Some(length) = file.spline.movement_length() {
            let key = (length * 1000.0).round() as u64;
            *untimed.movement_lengths.entry(key).or_insert(0) += 1;
        }
        let targets = look_targets(&file.spline);
        if !targets.is_empty() {
            untimed.with_look += 1;
        }
        if targets.len() >= 2 {
            untimed.with_two_targets += 1;
        }
    }

    // The flights that ride the untimed files, and their windows. The corpus spells the
    // platform directory in either case (`script\\P101\\…` and `script/p101/…` both ship), so
    // the lookup is case-insensitive — the filesystem is, too.
    let by_name: BTreeMap<String, &Shipped> = shipped
        .iter()
        .map(|file| (file.name.to_lowercase(), file))
        .collect();
    let mut untimed_programs = 0usize;
    for flight in flights(&root) {
        let Some(file) = by_name.get(&flight.path.to_lowercase()) else {
            continue;
        };
        if file.timing == Timing::Stated {
            continue;
        }
        untimed_programs += 1;
        match file.timing {
            Timing::AllZero => untimed.all_zero_programs += 1,
            Timing::NoTime => untimed.no_time_programs += 1,
            Timing::Stated => {}
        }
        if file.timing == Timing::AllZero && established_grammar(&file.spline) {
            untimed.all_zero_first_rule += 1;
        }
        let Some(length) = file.spline.movement_length() else {
            continue;
        };
        let duration = flight.until - flight.since;
        if (duration - length).abs() < 1e-6 {
            untimed.window_equals += 1;
        } else if duration > length {
            untimed.window_longer += 1;
        } else {
            untimed.window_shorter += 1;
        }
    }

    let point_counts: Vec<String> = untimed
        .point_counts
        .iter()
        .map(|(points, count)| format!("{points}:{count}"))
        .collect();
    let lengths: Vec<String> = untimed
        .movement_lengths
        .iter()
        .map(|(millis, count)| format!("{:.1}s:{count}", *millis as f64 / 1000.0))
        .collect();
    println!(
        "untimed motion splines: {} of {} shipped files state no per-point time \
         ({untimed_all_zero} write 0.000000 on every point, {untimed_no_time} use the \
         three-argument form); they are ridden by {untimed_programs} flight programs",
        untimed.files,
        shipped.len(),
        untimed_all_zero = untimed.all_zero,
        untimed_no_time = untimed.no_time,
    );
    println!("  point counts (points:files): {}", point_counts.join(" "));
    println!(
        "  movement lengths (seconds:files): {} ({} distinct)",
        lengths.join(" "),
        untimed.movement_lengths.len()
    );
    println!(
        "  the flight window is exactly the movement length in {} of them, longer in {}, \
         shorter in {}",
        untimed.window_equals, untimed.window_longer, untimed.window_shorter
    );
    println!(
        "  {} of them carry a look target, and {} carry two or more different look targets",
        untimed.with_look, untimed.with_two_targets
    );
    println!(
        "  of the {untimed_programs} flight programs that ride them, {} ride a file that writes \
         0.000000 on every point and {} ride a file that states no time at all; for {} of them \
         the dead timing was the only thing the superseded census refused",
        untimed.all_zero_programs, untimed.no_time_programs, untimed.all_zero_first_rule
    );
    println!(
        "  the `SetBehaviour` values do not separate the two groups: the untimed files carry \
         {:?}, the files that state times carry {:?}",
        untimed.untimed_behaviour, untimed.stated_behaviour
    );

    // The population is the shipped one, and the group is the largest one.
    assert!(
        untimed.files >= 300,
        "expected the shipped untimed splines, found {}",
        untimed.files
    );
    assert_eq!(
        untimed.files,
        untimed.all_zero + untimed.no_time,
        "every untimed file is one of the two kinds"
    );
    assert!(
        untimed.window_equals > untimed.window_shorter,
        "the untimed flights' windows are mostly the movement length"
    );
    assert!(
        untimed.with_two_targets > 0,
        "at least one untimed file states more than one look target, so its points cannot all \
         share one instant"
    );
    assert!(
        untimed_names.iter().all(|name| name.ends_with(".lua")),
        "the names are corpus-relative paths"
    );
}

/// The `SetBehaviour` a file states, as the report writes it.
fn behaviour_of(spline: &MotionSpline) -> String {
    match spline.behaviour() {
        Some(value) => format!("{value}"),
        None => "none".to_string(),
    }
}

/// Does the file state everything the census asks of it *except* the timing?
///
/// The census meets its rules in order: points, a movement length, a position on every point,
/// a time on every point, and then the per-point verbs. A file that states all of those but
/// writes `0.000000` on every point is refused for the timing alone — which is the census's
/// "every point time is 0.000000" group.
fn established_grammar(spline: &MotionSpline) -> bool {
    if spline.points().is_empty() || spline.movement_length().is_none() {
        return false;
    }
    for point in spline.points() {
        if point.position().is_none() {
            return false;
        }
        for call in point.script() {
            if sf_render::REFUSED_SPLINE_VERBS
                .iter()
                .any(|(name, _)| *name == call.verb.as_str())
            {
                return false;
            }
        }
    }
    true
}

/// The look targets a file's points state, in the order the points state them.
///
/// A target is the verb and its numbers, so two targets are *different* when they name
/// different things — which is what matters for the flight: two different targets cannot both
/// be in force at one instant.
fn look_targets(spline: &MotionSpline) -> Vec<String> {
    let mut out = Vec::new();
    for point in spline.points() {
        for call in point.script() {
            if call.verb == "ScriptSplineLookAtPosition" || call.verb == "ScriptSplineLookAtNpc" {
                let numbers = call
                    .numeric_args()
                    .map(|args| {
                        args.iter()
                            .map(|value| format!("{value:.6}"))
                            .collect::<Vec<String>>()
                            .join(",")
                    })
                    .unwrap_or_default();
                out.push(format!("{}({numbers})", call.verb));
            }
        }
    }
    out
}

#[test]
fn exactly_one_shipped_path_is_shipped_with_and_without_times() {
    let Some(root) = corpus_root() else {
        println!("skip: the Lua corpus is absent (set SPELLFORCE_LUA)");
        return;
    };
    let shipped = shipped_splines(&root);

    // The same path, shipped twice: group the files by their geometry.
    let mut by_geometry: BTreeMap<String, Vec<&Shipped>> = BTreeMap::new();
    for file in shipped.iter() {
        if file.spline.points().is_empty() {
            continue;
        }
        by_geometry
            .entry(geometry_key(&file.positions()))
            .or_default()
            .push(file);
    }

    let mut mixed: Vec<(&str, Vec<&str>)> = Vec::new();
    for group in by_geometry.values() {
        if group.len() < 2 {
            continue;
        }
        let stated = group
            .iter()
            .filter(|file| file.timing == Timing::Stated)
            .count();
        if stated > 0 && stated < group.len() {
            mixed.push((
                group
                    .first()
                    .map(|file| file.name.as_str())
                    .unwrap_or_default(),
                group.iter().map(|file| file.name.as_str()).collect(),
            ));
        }
    }

    println!(
        "shipped paths that appear with and without times: {} of {} geometry groups",
        mixed.len(),
        by_geometry.len()
    );
    for (_, names) in mixed.iter() {
        println!("  {}", names.join("  <->  "));
    }

    assert_eq!(
        mixed.len(),
        1,
        "the corpus ships exactly one path with and without times"
    );
    let names = &mixed[0].1;
    assert!(
        names
            .iter()
            .any(|name| name.ends_with("n5536_CameraHauptquartierIII.lua")),
        "the pair is the Hauptquartier III/IV path"
    );
    assert!(
        names
            .iter()
            .any(|name| name.ends_with("n5536_CameraHauptquartierIV.lua")),
        "the pair is the Hauptquartier III/IV path"
    );

    // And the timed half is not reproduced by any candidate: the sharpest control the corpus
    // has. Its stated arrival times are 0, 6.0, 9.9 and 10.1 s on a movement of 10 s.
    let timed = shipped
        .iter()
        .find(|file| file.name.ends_with("n5536_CameraHauptquartierIV.lua"))
        .expect("the timed half of the pair is shipped");
    let movement_length = timed
        .spline
        .movement_length()
        .expect("the timed half states a movement length");
    let stated = relative_times(&timed.spline, movement_length).expect("the times are stated");
    let positions = timed.positions();
    println!(
        "  the timed half states the arrival times {:?} on a movement of {movement_length} s",
        stated
            .iter()
            .map(|time| (time * 1000.0).round() / 1000.0)
            .collect::<Vec<f64>>()
    );
    for cadence in CADENCES {
        let error = error_of(cadence, &positions, movement_length, &stated);
        println!("    {:<62} off by {error:.3} s", cadence.name());
        assert!(
            error > TOLERANCE,
            "`{}` reproduces the timed half's own times; the corpus would then carry a schedule \
             the engine reads",
            cadence.name()
        );
    }

    // And under the engine's rule the two halves are the **same path**: the times never enter
    // it. Build both and compare the sampled positions at the same fraction of the flight.
    let untimed = shipped
        .iter()
        .find(|file| file.name.ends_with("n5536_CameraHauptquartierIII.lua"))
        .expect("the untimed half of the pair is shipped");
    let timed_path = build_path(&timed.spline);
    let untimed_path = build_path(&untimed.spline);
    for step in 0..=10 {
        let fraction = step as f64 / 10.0;
        let one = timed_path.position_at(fraction * 10.0, 10.0);
        let other = untimed_path.position_at(fraction * 100.0, 100.0);
        assert_eq!(
            one.to_array(),
            other.to_array(),
            "the same positions must give the same path at {fraction} of the flight"
        );
    }
}

/// The renderer's path for a parsed file: the positions and the per-point scripts, no times.
fn build_path(spline: &MotionSpline) -> sf_render::SplinePath {
    let mut builder = SplineBuilder::new();
    if let Some(length) = spline.movement_length() {
        builder
            .movement_length(length)
            .expect("the movement length");
    }
    for point in spline.points() {
        let position = point.position().expect("the point has a position");
        let script = point
            .script_calls()
            .expect("the point's script has numbers");
        builder
            .point(position, &script)
            .expect("the point is accepted");
    }
    builder.build().expect("the path is built")
}

#[test]
fn no_candidate_cadence_reproduces_a_timed_file_from_its_geometry() {
    let Some(root) = corpus_root() else {
        println!("skip: the Lua corpus is absent (set SPELLFORCE_LUA)");
        return;
    };
    let shipped = shipped_splines(&root);

    // The population: the files that state times and state one traversal of the movement. That
    // is where a cadence would be visible — a file whose times are a countdown or two laps
    // states no schedule at all.
    let mut population = 0usize;
    let mut stated_files = 0usize;
    let mut errors: BTreeMap<&str, Vec<(f64, String)>> =
        CADENCES.iter().map(|c| (c.name(), Vec::new())).collect();
    for file in shipped.iter() {
        if file.timing != Timing::Stated {
            continue;
        }
        stated_files += 1;
        let Some(movement_length) = file.spline.movement_length() else {
            continue;
        };
        if movement_length <= 0.0 {
            continue;
        }
        let Some(ratio) = traversal_ratio(&file.spline, movement_length) else {
            continue;
        };
        if !(0.9..=1.25).contains(&ratio) {
            continue;
        }
        let Some(stated) = relative_times(&file.spline, movement_length) else {
            continue;
        };
        population += 1;
        let positions = file.positions();
        for cadence in CADENCES {
            let error = error_of(cadence, &positions, movement_length, &stated);
            if let Some(slot) = errors.get_mut(cadence.name()) {
                slot.push((error, file.name.clone()));
            }
        }
    }

    println!(
        "cadence control: {stated_files} shipped files state a time, {population} of them state \
         one traversal of the movement (the population where a cadence would be visible)"
    );
    for cadence in CADENCES {
        let mut values = errors.get(cadence.name()).cloned().unwrap_or_default();
        values.sort_by(|a, b| {
            a.0.partial_cmp(&b.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.1.cmp(&b.1))
        });
        let fits = values
            .iter()
            .filter(|(error, _)| *error <= TOLERANCE)
            .count();
        let median = values
            .get(values.len() / 2)
            .map(|(error, _)| *error)
            .unwrap_or(f64::NAN);
        let closest = values.first().map(|(error, name)| (*error, name.clone()));
        println!(
            "  {:<62} fits {fits:>3}/{population}  median error {median:.3} s  closest \
             {:.3} s ({})",
            cadence.name(),
            closest
                .as_ref()
                .map(|(error, _)| *error)
                .unwrap_or(f64::NAN),
            closest.map(|(_, name)| name).unwrap_or_default()
        );
        assert_eq!(
            fits,
            0,
            "`{}` reproduces the corpus's own times in {fits} files; the corpus would carry a \
             cadence",
            cadence.name()
        );
    }

    assert!(
        population >= 300,
        "expected the shipped one-traversal files, found {population}"
    );
}

#[test]
fn the_cadence_instrument_sees_a_fit_when_there_is_one() {
    // The positive control (§4.10): a check that cannot fail is not a check. This file states
    // the times a uniform-by-index cadence predicts, and the instrument must see the fit.
    let text = "   Camera:MotionSpline_AddSplinePoint( 0.0 , 0.0 , 0.0 , 0.0 , [[]] )\n\
                Camera:MotionSpline_AddSplinePoint( 1.0 , 0.0 , 0.0 , 5.0 , [[]] )\n\
                Camera:MotionSpline_AddSplinePoint( 2.0 , 0.0 , 0.0 , 10.0 , [[]] )\n\
                Camera:MotionSpline_AddSplinePoint( 10.0 , 0.0 , 0.0 , 15.0 , [[]] )\n\
                Camera:MotionSpline_SetMovementLength( 15.000000 )\n";
    let spline = motion_spline::parse(text).expect("the file parses");
    let movement_length = spline
        .movement_length()
        .expect("the file states a movement length");
    let stated = relative_times(&spline, movement_length).expect("the times are stated");
    let positions: Vec<[f64; 3]> = spline
        .points()
        .iter()
        .map(|point| point.position().unwrap_or([0.0; 3]))
        .collect();

    // The file's own times are 0, 5, 10 and 15 s on a movement of 15 s: the movement length
    // divided by the segments. The points are spaced unevenly, so the arc candidates cannot
    // fit the file by accident.
    let error = error_of(
        Cadence::MovementOverSegments,
        &positions,
        movement_length,
        &stated,
    );
    assert!(
        error <= TOLERANCE,
        "the instrument must see a uniform-by-segment fit, error {error}"
    );
    // And the other candidates must not fit it: the instrument discriminates.
    for cadence in [
        Cadence::MovementOverPoints,
        Cadence::Grid,
        Cadence::PolylineArc,
    ] {
        let error = error_of(cadence, &positions, movement_length, &stated);
        assert!(
            error > TOLERANCE,
            "`{}` must not fit a uniform-by-segment file, error {error}",
            cadence.name()
        );
    }
    // The builder, the shipped arbiter, accepts the file and lays the engine's clock over it:
    // the times are ignored, and the flight arrives at the last point at 15 s.
    let mut builder = SplineBuilder::new();
    builder
        .movement_length(movement_length)
        .expect("the movement length");
    for point in spline.points() {
        builder
            .point(point.position().unwrap_or([0.0; 3]), &[])
            .expect("the point is accepted");
    }
    let path = builder.build().expect("the path is built");
    let fractions: Vec<f64> = path
        .waypoints()
        .iter()
        .map(|point| point.fraction)
        .collect();
    assert_eq!(fractions.len(), 4);
    assert!((fractions[0] - 0.0).abs() < 1e-9, "{fractions:?}");
    assert!((fractions[3] - 1.0).abs() < 1e-9, "{fractions:?}");
    assert_eq!(
        path.position_at(movement_length, movement_length),
        Vec3::new(10.0, 0.0, 0.0)
    );
}
