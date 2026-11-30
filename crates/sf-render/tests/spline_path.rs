// SPDX-License-Identifier: GPL-3.0-or-later
//! The motion-spline path (`crates/sf-render/src/motion_spline.rs`) against the engine's rule.
//!
//! **The rule** (`evidence/wave-ah-rea-spline.md`, ledger `WAH-11-R1`): the camera walks the
//! Catmull-Rom curve at **constant speed** over the script's window `[since, until]`; the
//! per-point times are dead data and no evaluator reads them. The teeth below, one per claim:
//!
//! * **arrival** - the camera is at the last point exactly at `t = D`, and the dead `D/n` cursor
//!   would have arrived a point-step early;
//! * **constant speed** - equal time steps cover equal arc length on a curve whose segments are
//!   uneven, where the equal-step reading does not;
//! * **the curve** - the position at a measured arc fraction is the Catmull-Rom cubic of tension
//!   1/2, and a straight line at the same fraction is measurably elsewhere;
//! * **the times are ignored** - files with the same positions and different times (or all-zero
//!   times, or no times at all) produce bit-identical paths; changing a position does not;
//! * **the window is the clock, the speed is not** - two windows move the camera differently,
//!   two speeds do not move it at all;
//! * **the refusals** - a per-point verb whose meaning is not established is refused by name;
//! * **no guessing** - a figure with no position is an error rather than a default.
//!
//! The chain under test is the real one: file **text** -> `sf_script::motion_spline::parse` ->
//! `sf_render::SplineBuilder` -> `CameraProgram::push_spline` -> `sample`. `sf-script` is a
//! dev-dependency only; the shipped edge does not exist (both crates are layer 4).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    // The numbers below are the shipped file's own, written with the six decimals the file
    // uses; rounding them would stop the test from being about the data.
    clippy::excessive_precision
)]

use sf_render::{
    CameraProgram, NoAnchors, SplineBuilder, SplineLook, SplinePath, Vec3, ARC_CHORDS,
};
use sf_script::motion_spline::{self, MotionSpline};

/// `script/p102/n5635_CameraArenaII.lua`, verbatim.
///
/// Four points: the first carries a look-at event, the other three are the same spot. The stated
/// times are `19.600039`, `15.500023`, `19.500038`, `0.000000` and the movement length is
/// `20.000000` — under the superseded model they were read forward and wrapped; under the
/// engine's rule none of them is read.
const ARENA_II: &str = "-- Motion Spline Script:\n\
    \n\
    --<Preparing>------------------------------\n\
       Camera:MotionSpline_Reset()\n\
       Camera:MotionSpline_SetBehaviour( 0 )\n\
    --<Setup Spline>---------------------------\n\
       Camera:MotionSpline_AddSplinePoint( 251.723114 , 512.573059 , 12.094138 , 19.600039 , [[Camera:ScriptSplineLookAtNpc(5635);\n\
    \n\
    Camera:ScriptSplineAddTargetLookAtOffset(0,0,1.5);]] )\n\
       Camera:MotionSpline_AddSplinePoint( 252.492416 , 514.418030 , 12.094138 , 15.500023 , [[]] )\n\
       Camera:MotionSpline_AddSplinePoint( 252.492416 , 514.418030 , 12.094138 , 19.500038 , [[]] )\n\
       Camera:MotionSpline_AddSplinePoint( 252.492416 , 514.418030 , 12.094138 , 0.000000 , [[]] )\n\
    --<Setup Cursor>---------------------------\n\
       Camera:MotionSpline_SetMovementLength( 20.000000 )\n\
       Camera:MotionSpline_SetCorrection( 0.039063 )\n\
       Camera:MotionSpline_SetSlowDown( 0.000000 )\n";

/// The flight that rides it (`script/P102/n32007_CutsceneArena.lua`).
const ARENA_II_FLIGHT: &str = "\tCamera:ScriptReset()\n\
     \tCamera:ScriptAddSpline(0,20,1,\"script\\\\p102\\\\n5635_CameraArenaII.lua\")\n\
     \tCamera:ScriptStart()\n";

/// The figure `ScriptSplineLookAtNpc(5635)` names, at a known place.
fn figure_5635(npc_id: i32) -> Option<Vec3> {
    (npc_id == 5635).then_some(Vec3::new(100.0, 200.0, 10.0))
}

/// Read a spline file and build the path the renderer takes.
fn path_of(text: &str) -> SplinePath {
    let spline: MotionSpline = motion_spline::parse(text).expect("the spline file parses");
    build(&spline)
}

/// The renderer side of the seam: the file's points become a path.
///
/// The point's time is deliberately not handed over: the engine never reads it, so it is not
/// part of the seam (`WAH-11-R1`).
fn build(spline: &MotionSpline) -> SplinePath {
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

/// The flight of the shipped program, with the path handed over.
fn flight(text: &str) -> CameraProgram {
    let spline: MotionSpline = motion_spline::parse(text).expect("the spline file parses");
    let path = build(&spline);
    let mut program = CameraProgram::new();
    program
        .push_spline(0.0, 20.0, 1.0, &path)
        .expect("the spline flight is accepted");
    program
        .push_verb("ScriptStart", &[])
        .expect("the flight starts");
    program
}

/// A path with uneven segments, so equal parameter steps are not equal distance steps.
///
/// `(0,0,0) -> (1,0,0) -> (2,1,0) -> (3,1,0)`: the middle step is `sqrt(2)` long, its
/// neighbours are `1`. The Catmull-Rom curve through them bends away from the chords.
const UNEVEN: &str = "   Camera:MotionSpline_AddSplinePoint( 0.0 , 0.0 , 0.0 )\n\
                      Camera:MotionSpline_AddSplinePoint( 1.0 , 0.0 , 0.0 )\n\
                      Camera:MotionSpline_AddSplinePoint( 2.0 , 1.0 , 0.0 )\n\
                      Camera:MotionSpline_AddSplinePoint( 3.0 , 1.0 , 0.0 )\n\
                      Camera:MotionSpline_SetMovementLength( 12.000000 )\n";

/// Points on one line, unevenly spaced: the Catmull-Rom curve stays on the line, so the distance
/// between two samples **is** the arc length between them, while equal steps in the curve's
/// parameter are `1, 2, 3` units long. The equal-step reading therefore covers unequal distance.
const STRAIGHT_UNEVEN: &str = "   Camera:MotionSpline_AddSplinePoint( 0.0 , 0.0 , 0.0 )\n\
                               Camera:MotionSpline_AddSplinePoint( 1.0 , 0.0 , 0.0 )\n\
                               Camera:MotionSpline_AddSplinePoint( 3.0 , 0.0 , 0.0 )\n\
                               Camera:MotionSpline_AddSplinePoint( 6.0 , 0.0 , 0.0 )\n\
                               Camera:MotionSpline_SetMovementLength( 12.000000 )\n";

/// The Catmull-Rom cubic of tension 1/2, written out in the test — the specification from
/// `CDrwSpline::Evaluate` (`0x8B9380`), not a call into the code under test.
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

fn distance(a: [f64; 3], b: [f64; 3]) -> f64 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// The control points of a segment, clamped to the ends as `Evaluate` does.
fn control_points(
    positions: &[[f64; 3]],
    segment: usize,
) -> ([f64; 3], [f64; 3], [f64; 3], [f64; 3]) {
    let last = positions.len() - 1;
    (
        positions[segment.saturating_sub(1)],
        positions[segment],
        positions[segment + 1],
        positions[(segment + 2).min(last)],
    )
}

/// The chord length of one segment at the engine's resolution, independent of the code under
/// test.
fn segment_length(positions: &[[f64; 3]], segment: usize) -> f64 {
    let (previous, current, next, following) = control_points(positions, segment);
    let mut walked = 0.0;
    let mut at = current;
    for chord in 1..=ARC_CHORDS {
        let point = catmull_rom(
            previous,
            current,
            next,
            following,
            chord as f64 / ARC_CHORDS as f64,
        );
        walked += distance(at, point);
        at = point;
    }
    walked
}

fn total_length(positions: &[[f64; 3]]) -> f64 {
    (0..positions.len() - 1)
        .map(|segment| segment_length(positions, segment))
        .sum()
}

#[test]
fn the_flight_arrives_at_the_last_point_exactly_at_the_windows_end() {
    let program = flight(ARENA_II);
    let last = Vec3::new(252.492416, 514.418030, 12.094138);
    // At `t = D` the camera is at the file's last point, to its own six decimals.
    let at_end = program
        .sample(20.0, &figure_5635)
        .expect("the flight samples");
    assert_eq!(at_end.eye, last);
    // Just short of the end it is still on the curve, so the equality above is the arrival and
    // not a clamp applied early.
    let almost = program
        .sample(19.99, &figure_5635)
        .expect("the flight samples");
    assert_ne!(almost.eye, last);

    // NEGATIVE CONTROL: the dead equal-step cursor (`0x8B7FF0`) advances `D / n` per point, so
    // with four points it would stand on the last point at `3D / 4 = 15 s`. The engine's
    // constant-speed cursor is still travelling there.
    let equal_step = program
        .sample(15.0, &figure_5635)
        .expect("the flight samples");
    assert_ne!(
        equal_step.eye, last,
        "the discarded `D/n` cursor would have arrived at 15 s"
    );
}

#[test]
fn equal_time_steps_cover_equal_arc_length() {
    let path = path_of(STRAIGHT_UNEVEN);
    let duration = 12.0;
    let samples: Vec<Vec3> = (0..=4)
        .map(|step| path.position_at(step as f64 * duration / 4.0, duration))
        .collect();
    let steps: Vec<f64> = samples
        .windows(2)
        .map(|pair| {
            let [a, b] = pair else { return 0.0 };
            (*b - *a).length() as f64
        })
        .collect();
    let smallest = steps.iter().copied().fold(f64::INFINITY, f64::min);
    let largest = steps.iter().copied().fold(0.0f64, f64::max);
    assert!(smallest > 0.0, "the camera must move, steps {steps:?}");
    assert!(
        largest / smallest < 1.005,
        "equal time steps must cover equal arc length, steps {steps:?}"
    );

    // NEGATIVE CONTROL: the discarded reading advances one *point* per equal step (the `D/n`
    // cursor), so its steps are the segments' chords — `1`, `2` and `3` on this line. The same
    // equal-time sampling would then cover unequal distance.
    let positions = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [3.0, 0.0, 0.0],
        [6.0, 0.0, 0.0],
    ];
    let naive: Vec<f64> = positions
        .windows(2)
        .map(|pair| distance(pair[0], pair[1]))
        .collect();
    let naive_smallest = naive.iter().copied().fold(f64::INFINITY, f64::min);
    let naive_largest = naive.iter().copied().fold(0.0f64, f64::max);
    assert!(
        naive_largest / naive_smallest > 1.2,
        "the control geometry must make the equal-step reading unequal, steps {naive:?}"
    );
}

#[test]
fn the_curve_is_the_catmull_rom_of_tension_one_half() {
    let positions = [
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [2.0, 1.0, 0.0],
        [3.0, 1.0, 0.0],
    ];
    let path = path_of(UNEVEN);
    let total = total_length(&positions);
    assert!(
        (path.arc_length() - total).abs() < 1e-3,
        "the table is integrated at {ARC_CHORDS} chords: {} vs {total}",
        path.arc_length()
    );

    // The arc length up to `t = 0.5` in the first segment, and the cubic's value there.
    let (previous, current, next, following) = control_points(&positions, 0);
    let mut partial = 0.0;
    let mut at = current;
    let half = ARC_CHORDS / 2;
    for chord in 1..=half {
        let point = catmull_rom(
            previous,
            current,
            next,
            following,
            chord as f64 / ARC_CHORDS as f64,
        );
        partial += distance(at, point);
        at = point;
    }
    let expected = catmull_rom(previous, current, next, following, 0.5);
    let fraction = partial / total;
    let sampled = path.position_at(fraction * 12.0, 12.0);
    let error = ((sampled.x as f64 - expected[0]).powi(2)
        + (sampled.y as f64 - expected[1]).powi(2)
        + (sampled.z as f64 - expected[2]).powi(2))
    .sqrt();
    assert!(
        error < 1e-3,
        "expected the cubic at t=0.5 ({expected:?}), sampled {sampled:?}, error {error}"
    );

    // NEGATIVE CONTROL: the straight line between the segment's two waypoints is measurably
    // elsewhere at the same arc fraction, so the test can tell the curve from linear
    // interpolation.
    let linear = [0.5, 0.0, 0.0];
    let difference = distance(expected, linear);
    assert!(
        difference > 0.05,
        "the linear midpoint must differ from the curve, difference {difference}"
    );
}

#[test]
fn the_per_point_times_are_ignored() {
    // The same four positions, three files: authored times, every time zero, and the
    // three-argument form with no time at all.
    let authored = "   Camera:MotionSpline_AddSplinePoint( 0.0 , 0.0 , 0.0 , 0.0 , [[]] )\n\
                    Camera:MotionSpline_AddSplinePoint( 1.0 , 0.0 , 0.0 , 6.0 , [[]] )\n\
                    Camera:MotionSpline_AddSplinePoint( 2.0 , 1.0 , 0.0 , 9.9 , [[]] )\n\
                    Camera:MotionSpline_AddSplinePoint( 3.0 , 1.0 , 0.0 , 10.1 , [[]] )\n\
                    Camera:MotionSpline_SetMovementLength( 10.000000 )\n";
    let zeros = "   Camera:MotionSpline_AddSplinePoint( 0.0 , 0.0 , 0.0 , 0.0 , [[]] )\n\
                  Camera:MotionSpline_AddSplinePoint( 1.0 , 0.0 , 0.0 , 0.0 , [[]] )\n\
                  Camera:MotionSpline_AddSplinePoint( 2.0 , 1.0 , 0.0 , 0.0 , [[]] )\n\
                  Camera:MotionSpline_AddSplinePoint( 3.0 , 1.0 , 0.0 , 0.0 , [[]] )\n\
                  Camera:MotionSpline_SetMovementLength( 10.000000 )\n";
    let untimed = "   Camera:MotionSpline_AddSplinePoint( 0.0 , 0.0 , 0.0 )\n\
                    Camera:MotionSpline_AddSplinePoint( 1.0 , 0.0 , 0.0 )\n\
                    Camera:MotionSpline_AddSplinePoint( 2.0 , 1.0 , 0.0 )\n\
                    Camera:MotionSpline_AddSplinePoint( 3.0 , 1.0 , 0.0 )\n\
                    Camera:MotionSpline_SetMovementLength( 10.000000 )\n";

    let a = motion_spline::parse(authored).expect("the authored file parses");
    let b = motion_spline::parse(zeros).expect("the zero-time file parses");
    let c = motion_spline::parse(untimed).expect("the untimed file parses");
    // NEGATIVE CONTROL, part 1: the inputs really do differ — the parser keeps the dead field,
    // so the test is not comparing a file with itself.
    let times_a: Vec<Option<f64>> = a.points().iter().map(|point| point.time()).collect();
    let times_b: Vec<Option<f64>> = b.points().iter().map(|point| point.time()).collect();
    let times_c: Vec<Option<f64>> = c.points().iter().map(|point| point.time()).collect();
    assert_ne!(times_a, times_b);
    assert_ne!(times_b, times_c);

    let path_a = build(&a);
    let path_b = build(&b);
    let path_c = build(&c);
    // The arrival fractions are the same to the bit.
    let fractions = |path: &SplinePath| -> Vec<u64> {
        path.waypoints()
            .iter()
            .map(|point| point.fraction.to_bits())
            .collect()
    };
    assert_eq!(fractions(&path_a), fractions(&path_b));
    assert_eq!(fractions(&path_a), fractions(&path_c));
    // And so is every sampled position.
    for step in 0..=20 {
        let elapsed = step as f64 * 0.5;
        let one = path_a.position_at(elapsed, 10.0);
        let two = path_b.position_at(elapsed, 10.0);
        let three = path_c.position_at(elapsed, 10.0);
        assert_eq!(one.to_array(), two.to_array(), "at {elapsed} s");
        assert_eq!(one.to_array(), three.to_array(), "at {elapsed} s");
    }

    // NEGATIVE CONTROL, part 2: a different position does move the path, so "the same path" is
    // not an artefact of a path that ignores its input.
    let moved = "   Camera:MotionSpline_AddSplinePoint( 0.0 , 0.0 , 0.0 )\n\
                 Camera:MotionSpline_AddSplinePoint( 1.0 , 0.0 , 0.0 )\n\
                 Camera:MotionSpline_AddSplinePoint( 2.0 , 1.0 , 5.0 )\n\
                 Camera:MotionSpline_AddSplinePoint( 3.0 , 1.0 , 0.0 )\n\
                 Camera:MotionSpline_SetMovementLength( 10.000000 )\n";
    let moved = build(&motion_spline::parse(moved).expect("the moved file parses"));
    assert_ne!(
        path_a.position_at(5.0, 10.0).to_array(),
        moved.position_at(5.0, 10.0).to_array()
    );
}

#[test]
fn the_window_is_the_clock_and_the_stated_speed_is_not_stored() {
    let path = path_of(ARENA_II);
    let mut twenty = CameraProgram::new();
    twenty.push_spline(0.0, 20.0, 1.0, &path).expect("accepted");
    twenty.push_verb("ScriptStart", &[]).expect("starts");
    let mut ten = CameraProgram::new();
    ten.push_spline(0.0, 10.0, 1.0, &path).expect("accepted");
    ten.push_verb("ScriptStart", &[]).expect("starts");

    // The window is the duration: the same path, half the window, twice the speed at a given
    // instant.
    let at_five_twenty = twenty.sample(5.0, &figure_5635).expect("samples");
    let at_five_ten = ten.sample(5.0, &figure_5635).expect("samples");
    assert_ne!(at_five_twenty.eye, at_five_ten.eye);
    // Both still arrive at the last point at their own end, so the difference is the clock.
    assert_eq!(
        twenty.sample(20.0, &figure_5635).expect("samples").eye,
        ten.sample(10.0, &figure_5635).expect("samples").eye
    );

    // The script's `speed` is never stored (`0x7E4060`): a flight that states `0` - and the
    // shipped `script/p59/n1363.lua` does - flies exactly like one that states `1`.
    let mut zero = CameraProgram::new();
    zero.push_spline(0.0, 20.0, 0.0, &path).expect("accepted");
    zero.push_verb("ScriptStart", &[]).expect("starts");
    let mut three = CameraProgram::new();
    three.push_spline(0.0, 20.0, 3.0, &path).expect("accepted");
    three.push_verb("ScriptStart", &[]).expect("starts");
    for step in 0..=8 {
        let seconds = step as f64 * 2.5;
        let one = zero.sample(seconds, &figure_5635).expect("samples");
        let other = three.sample(seconds, &figure_5635).expect("samples");
        assert_eq!(one.eye.to_array(), other.eye.to_array(), "at {seconds} s");
    }
    // NEGATIVE CONTROL: the window does move the camera, so the equality above is about `speed`
    // alone and not about a sampler that ignores its cue.
    assert_ne!(
        zero.sample(5.0, &figure_5635).expect("samples").eye,
        ten.sample(5.0, &figure_5635).expect("samples").eye
    );
}

#[test]
fn the_flight_names_a_file_and_its_window_is_seconds() {
    let spline = motion_spline::parse(ARENA_II).expect("the spline file parses");
    assert_eq!(spline.movement_length(), Some(20.0));
    assert_eq!(build(&spline).movement_length(), Some(20.0));
    let script = sf_script::camera_program::parse(ARENA_II_FLIGHT).expect("the flight lexes");
    let call = script
        .calls()
        .iter()
        .find(|call| call.verb == "ScriptAddSpline")
        .expect("the flight names a spline");
    let numbers: Vec<f64> = call
        .args
        .iter()
        .filter_map(|arg| match arg {
            sf_script::camera_program::CameraArg::Number(value) => Some(*value),
            _ => None,
        })
        .collect();
    assert_eq!(&numbers[..2], &[0.0, 20.0]);
    assert_eq!(
        call.text_arg(),
        Some(r"script\\p102\\n5635_CameraArenaII.lua")
    );
}

#[test]
fn the_look_is_the_event_target_the_file_states() {
    let program = flight(ARENA_II);
    // `ScriptSplineLookAtNpc(5635)` followed by `ScriptSplineAddTargetLookAtOffset(0,0,1.5)`:
    // the figure's position plus the offset.
    let sample = program
        .sample(0.0, &figure_5635)
        .expect("the flight samples");
    assert_eq!(sample.look, Vec3::new(100.0, 200.0, 11.5));
    // The event is in force for the whole movement: the later waypoints inherit it.
    let later = program
        .sample(19.0, &figure_5635)
        .expect("the flight samples");
    assert_eq!(later.look, Vec3::new(100.0, 200.0, 11.5));
    // A figure the caller has no position for is an error, not a default.
    let err = program
        .sample(0.0, &NoAnchors)
        .expect_err("no figure position");
    assert!(err.to_string().contains("does not guess"), "{err}");
}

#[test]
fn a_look_at_a_stated_point_is_the_point_itself() {
    // `script/P102/n5462_CameraPoisonIV.lua:7-11`: the first two points look at stated
    // positions, the rest carry no event. The times are present in the file and ignored.
    let text = "   Camera:MotionSpline_AddSplinePoint( 220.762000 , 400.270000 , 34.422000 , 14.900021 , [[Camera:ScriptSplineLookAtPosition(153.433,449.764,9.000);]] )\n\
                Camera:MotionSpline_AddSplinePoint( 236.600000 , 394.748000 , 35.086000 , 5.799997 , [[Camera:ScriptSplineLookAtPosition(229.152,423.698,15.667);]] )\n\
                Camera:MotionSpline_AddSplinePoint( 246.326000 , 398.265000 , 32.341000 , 8.799997 , [[]] )\n\
                Camera:MotionSpline_AddSplinePoint( 250.901000 , 410.938000 , 29.791000 , 14.800020 , [[]] )\n\
                Camera:MotionSpline_AddSplinePoint( 277.498000 , 422.064000 , 26.523000 , 0.000000 , [[]] )\n\
                Camera:MotionSpline_SetMovementLength( 15.000000 )\n";
    let path = path_of(text);
    assert_eq!(
        path.waypoints()[0].look,
        Some(SplineLook::Point(Vec3::new(153.433, 449.764, 9.0)))
    );
    // The second point's event replaces the first one's.
    assert_eq!(
        path.waypoints()[1].look,
        Some(SplineLook::Point(Vec3::new(229.152, 423.698, 15.667)))
    );
    // And the points after it carry the event forward.
    assert_eq!(path.waypoints()[4].look, path.waypoints()[1].look);
}

#[test]
fn a_spline_whose_verbs_are_not_established_is_refused_by_name() {
    // The six verbs of `evidence/wave-ak-11-rea-verbs.md` are established and are evaluated
    // (`tests/spline_verbs.rs`). These four are not: the npc cut scene needs a live npc position,
    // and the three clock verbs' units are unestablished.
    for (verb, args) in [
        (
            "ScriptSplineCreateNpcCutScene",
            vec![1.0, 2.0, 3.0, 4.0, 5.0],
        ),
        ("ScriptSplinePause", vec![12.0]),
        ("ScriptSplineSkipTime", vec![1.0]),
        ("ScriptSplineCursorGoto", vec![1.0]),
    ] {
        let mut builder = SplineBuilder::new();
        builder.movement_length(20.0).expect("the movement length");
        let err = builder
            .point([1.0, 2.0, 3.0], &[(verb, args.as_slice())])
            .expect_err("the verb is refused");
        let message = err.to_string();
        assert!(message.contains(verb), "{message}");
        assert!(message.contains("refused"), "{message}");
        // And the verb has a row of its own, so a report can group it.
        assert!(
            sf_render::REFUSED_SPLINE_VERBS
                .iter()
                .any(|(name, _)| *name == verb),
            "`{verb}` has a row of its own"
        );
    }
}

#[test]
fn a_spline_with_no_points_or_too_few_is_refused_not_guessed() {
    let err = SplineBuilder::new()
        .build()
        .expect_err("the empty spline is refused");
    assert!(err.to_string().contains("no points"), "{err}");

    // The engine's own validity bound (`CDrwSpline::IsValid`, `0x8B98C0`): four points.
    let mut builder = SplineBuilder::new();
    for index in 0..3 {
        builder
            .point([index as f64, 0.0, 0.0], &[])
            .expect("the point is accepted");
    }
    let err = builder.build().expect_err("three points are refused");
    assert!(err.to_string().contains("at least 4"), "{err}");
}

#[test]
fn the_spline_verb_is_still_refused_in_the_verb_and_numbers_path() {
    // `ScriptAddSpline` names a *file*, so a `(verb, numbers)` call cannot carry the path: the
    // verb stays in the refusal table, and the path arrives through `push_spline`.
    let script = sf_script::camera_program::parse(ARENA_II_FLIGHT).expect("the flight lexes");
    let mut program = CameraProgram::new();
    let err = program
        .push_call("ScriptAddSpline", Some(&[0.0, 20.0, 1.0]))
        .expect_err("the verb is refused");
    let message = err.to_string();
    assert!(message.contains("`ScriptAddSpline`"), "{message}");
    assert!(message.contains("push_spline"), "{message}");
    assert_eq!(program.cues().len(), 0);
    // The call itself lexes; only the meaning is refused.
    assert_eq!(script.len(), 3);
}

#[test]
fn a_spline_flight_is_deterministic_bit_for_bit() {
    let program = flight(ARENA_II);
    let first = program
        .sample(7.25, &figure_5635)
        .expect("the flight samples");
    for _ in 0..8 {
        let again = program
            .sample(7.25, &figure_5635)
            .expect("the flight samples");
        assert_eq!(first.eye.to_array(), again.eye.to_array());
        assert_eq!(first.look.to_array(), again.look.to_array());
        assert_eq!(first.time.to_bits(), again.time.to_bits());
    }
    // The order the samples are asked for does not matter.
    let later = program
        .sample(19.0, &figure_5635)
        .expect("the flight samples");
    let back = program
        .sample(7.25, &figure_5635)
        .expect("the flight samples");
    assert_eq!(first, back);
    assert_ne!(first, later);
}

#[test]
fn a_spline_flight_with_a_bad_window_or_speed_is_refused() {
    let path = path_of(ARENA_II);
    let mut program = CameraProgram::new();
    let err = program
        .push_spline(5.0, 1.0, 1.0, &path)
        .expect_err("the window is refused");
    assert!(err.to_string().contains("before it starts"), "{err}");
    let err = program
        .push_spline(5.0, 5.0, 1.0, &path)
        .expect_err("the empty window is refused");
    assert!(err.to_string().contains("zero-length window"), "{err}");
    let err = program
        .push_spline(0.0, 20.0, -1.0, &path)
        .expect_err("the speed is refused");
    assert!(err.to_string().contains("negative speed"), "{err}");
    let err = program
        .push_spline(0.0, 20.0, f64::NAN, &path)
        .expect_err("the speed is refused");
    assert!(err.to_string().contains("non-finite"), "{err}");
}
