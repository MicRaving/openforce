// SPDX-License-Identifier: GPL-3.0-or-later
//! The six per-point verbs of `evidence/wave-ak-11-rea-verbs.md` (ledger `WAK-11-r1`), against
//! the engine's rules — including the two traps the evidence marks as "a careless implementation
//! will look plausible and be wrong":
//!
//! * **the 0.1 s look-ahead** — `ScriptSplineLookAtSpline` looks at the camera's **own path**
//!   sampled at `elapsed + 0.1 s` (`0x8BC14E` + `0xBBAB80`). The tests below assert the direction
//!   is that point, and show a 0.0 s and a 0.2 s look-ahead both fail: 0.0 s puts the target on
//!   the eye (no direction at all) and 0.2 s is measurably off, as is the per-point-step model.
//! * **the per-frame blend** — `ScriptSplineLookAtApproachingModifier(v)` applies
//!   `new = old + (target - old)·v` **per frame** (`0x8BC27A`, `0x8BC364`), and the first frame
//!   after a reset does not blend. The tests state 30 fps and 60 fps and show the answer moves
//!   with the rate, while reading `v` as per **second** is off by the frame rate.
//!
//! The rest of the file tests the other four rules: the cursor speed ramp (`A` target, `B` per
//! **second**, not per frame), the cut-scene records running back-to-back against a **seconds**
//! clock, and the cut scene's per-frame position/forward blend.
//!
//! The chain under test is the real one: file **text** -> `sf_script::motion_spline::parse` ->
//! `sf_render::SplineBuilder` -> `CameraProgram::push_spline` -> `sample`. `sf-script` is a
//! dev-dependency only (both crates are layer 4).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::{CameraProgram, NoAnchors, SplineBuilder, SplinePath, Vec3};
use sf_script::motion_spline::{self, MotionSpline};

/// Read a spline file and build the path the renderer takes.
fn path_of(text: &str) -> SplinePath {
    let spline: MotionSpline = motion_spline::parse(text).expect("the spline file parses");
    let mut builder = SplineBuilder::new();
    if let Some(length) = spline.movement_length() {
        builder
            .movement_length(length)
            .expect("the movement length");
    }
    for point in spline.points() {
        let position = point.position().expect("the point has a position");
        let script = point
            .established_calls()
            .expect("the point's script is in the established grammar");
        builder
            .point(position, &script)
            .expect("the point is accepted");
    }
    builder.build().expect("the path is built")
}

/// A flight along `path` over `[0, duration]` at `frames_per_second`.
fn flight(path: &SplinePath, duration: f64, frames_per_second: f64) -> CameraProgram {
    let mut program = CameraProgram::new()
        .with_frame_rate(frames_per_second)
        .expect("the frame rate is usable");
    program
        .push_spline(0.0, duration, 1.0, path)
        .expect("the spline flight is accepted");
    program
        .push_verb("ScriptStart", &[])
        .expect("the flight starts");
    program
}

/// The unit direction from `eye` to `look`.
fn direction(eye: Vec3, look: Vec3) -> Vec3 {
    (look - eye).normalize_or(Vec3::Y)
}

/// The angle between two unit vectors, in radians.
fn angle(a: Vec3, b: Vec3) -> f32 {
    a.dot(b).clamp(-1.0, 1.0).acos()
}

/// A zig-zag with uneven geometry, so a look-ahead sample is not a straight line.
fn zigzag() -> SplinePath {
    path_of(
        "   Camera:MotionSpline_AddSplinePoint( 0.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtSpline();]] )\n\
            Camera:MotionSpline_AddSplinePoint( 10.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 10.000000 , 10.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 0.000000 , 10.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 0.000000 , 20.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_SetMovementLength( 4.000000 )\n",
    )
}

/// Five collinear points `x = 0 … 40`: fractions `0, ¼, ½, ¾, 1`, so a point's event time is a
/// quarter of the window and the path position is `40 × elapsed / duration`.
fn straight() -> SplinePath {
    path_of(
        "   Camera:MotionSpline_AddSplinePoint( 0.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtPosition(0,100,0);]] )\n\
            Camera:MotionSpline_AddSplinePoint( 10.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 20.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 30.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 40.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_SetMovementLength( 10.000000 )\n",
    )
}

// ---------------------------------------------------------------------------------------------
// Trap 1: the 0.1 s look-ahead.
// ---------------------------------------------------------------------------------------------

#[test]
fn look_at_spline_looks_at_the_own_path_point_one_tenth_of_a_second_ahead() {
    let path = zigzag();
    let duration = 4.0;
    let program = flight(&path, duration, 30.0);
    let at = 1.0;

    let sample = program.sample(at, &NoAnchors).expect("the flight samples");
    let eye = path.position_at(at, duration);
    assert_eq!(sample.eye, eye, "the eye is on the path");

    // The rule: the target is the path at `elapsed + 0.1 s`, and the aim point is the eye plus
    // the normalised direction to it (`0x8BC5C6`).
    let ahead = path.position_at(at + 0.1, duration);
    let expected = direction(eye, ahead);
    let landed = direction(sample.eye, sample.look);
    assert!(
        angle(landed, expected) < 1e-4,
        "the look is the 0.1 s look-ahead: landed {landed:?}, expected {expected:?}"
    );
}

#[test]
fn a_zero_look_ahead_has_no_direction_and_a_point_two_is_measurably_off() {
    let path = zigzag();
    let duration = 4.0;
    let program = flight(&path, duration, 30.0);
    let at = 1.0;
    let sample = program.sample(at, &NoAnchors).expect("the flight samples");
    let eye = path.position_at(at, duration);
    let landed = direction(sample.eye, sample.look);

    // Reading `elapsed + 0` would aim at the eye itself: the target distance collapses to zero,
    // so there is no direction at all. That is the failure the 0.1 s constant prevents.
    let at_zero = path.position_at(at, duration);
    assert!(
        (at_zero - eye).length() < 1e-6,
        "a 0.0 s look-ahead puts the target on the eye"
    );

    // Reading `elapsed + 0.2` is a real point, and its direction is measurably different on a
    // curve of this shape.
    let at_twice = path.position_at(at + 0.2, duration);
    let twice = direction(eye, at_twice);
    assert!(
        angle(landed, twice) > 0.01,
        "a 0.2 s look-ahead must differ: 0.1 {landed:?}, 0.2 {twice:?}, angle {}",
        angle(landed, twice)
    );

    // And the per-point-step model (aim at the next waypoint) is a different direction again.
    let next = path
        .waypoints()
        .iter()
        .find(|waypoint| waypoint.fraction > 0.25 + 1e-6)
        .map(|waypoint| waypoint.position)
        .expect("a waypoint lies ahead");
    let step_model = direction(eye, next);
    assert!(
        angle(landed, step_model) > 0.01,
        "the look-ahead is continuous, not the next waypoint {next:?}: {landed:?} vs \
         {step_model:?}"
    );
}

// ---------------------------------------------------------------------------------------------
// Trap 2: the per-frame blend.
// ---------------------------------------------------------------------------------------------

/// The mode-3 flight used by the first-frame test: a blend factor of 0.05 per frame.
fn blended_own_path(frames_per_second: f64) -> (SplinePath, CameraProgram) {
    let path = path_of(
        "   Camera:MotionSpline_AddSplinePoint( 0.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtSpline();\n\
            Camera:ScriptSplineLookAtApproachingModifier(0.05);]] )\n\
            Camera:MotionSpline_AddSplinePoint( 10.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 10.000000 , 10.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 0.000000 , 10.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 0.000000 , 20.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_SetMovementLength( 4.000000 )\n",
    );
    let program = flight(&path, 4.0, frames_per_second);
    (path, program)
}

#[test]
fn the_first_frame_does_not_blend_and_the_second_frame_applies_v_once() {
    let fps = 30.0f64;
    let dt = 1.0 / fps;
    let (path, program) = blended_own_path(fps);
    let duration = 4.0;

    // Frame 1: the look is the raw 0.1 s look-ahead direction, exactly — the first frame after
    // a reset initialises the descriptor instead of blending (`0x8BBFD7`).
    let first = program.sample(dt, &NoAnchors).expect("frame 1 samples");
    let eye1 = path.position_at(dt, duration);
    let raw1 = direction(eye1, path.position_at(dt + 0.1, duration));
    let landed1 = direction(first.eye, first.look);
    assert!(
        angle(landed1, raw1) < 1e-4,
        "the first frame does not blend: {landed1:?} vs raw {raw1:?}"
    );

    // Frame 2: `new = old + (target - old) * 0.05`, applied ONCE for this frame, then
    // renormalised (`0x8BC2AF`).
    let second = program
        .sample(2.0 * dt, &NoAnchors)
        .expect("frame 2 samples");
    let eye2 = path.position_at(2.0 * dt, duration);
    let raw2 = direction(eye2, path.position_at(2.0 * dt + 0.1, duration));
    let expected2 = (landed1 + (raw2 - landed1).scale(0.05)).normalize_or(landed1);
    let landed2 = direction(second.eye, second.look);
    assert!(
        angle(landed2, expected2) < 1e-4,
        "one frame applies v once: {landed2:?} vs {expected2:?}"
    );
    assert!(
        angle(landed2, raw2) > 1e-3,
        "a blended frame is not the raw target"
    );

    // The control: reading `v` as per SECOND would advance `0.05 * dt` in this frame, not
    // `0.05`. The per-frame reading moves the direction about 30x further at 30 fps.
    let per_second = angle(landed1, raw2) * 0.05 * dt as f32;
    let per_frame = angle(landed1, landed2);
    assert!(
        per_frame > 10.0 * per_second,
        "per-frame {per_frame} vs per-second {per_second}: the unit is per FRAME"
    );
}

#[test]
fn the_blend_is_per_frame_so_a_stated_frame_rate_moves_the_answer() {
    let duration = 8.0;
    // Point 0 looks at `(0,100,0)` with a 0.05 per-frame blend; point 1 (at a quarter of the
    // path, `t = 2 s`) switches the target to `(100,100,0)`.
    let text = "   Camera:MotionSpline_AddSplinePoint( 0.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtPosition(0,100,0);\n\
        Camera:ScriptSplineLookAtApproachingModifier(0.05);]] )\n\
        Camera:MotionSpline_AddSplinePoint( 10.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtPosition(100,100,0);]] )\n\
        Camera:MotionSpline_AddSplinePoint( 20.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
        Camera:MotionSpline_AddSplinePoint( 30.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
        Camera:MotionSpline_AddSplinePoint( 40.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
        Camera:MotionSpline_SetMovementLength( 8.000000 )\n";
    let path = path_of(text);

    let at = 2.5;
    let thirty = flight(&path, duration, 30.0)
        .sample(at, &NoAnchors)
        .expect("the 30 fps flight samples")
        .look;
    let sixty = flight(&path, duration, 60.0)
        .sample(at, &NoAnchors)
        .expect("the 60 fps flight samples")
        .look;

    // The target blend is the x of the smoothed point, from 0 towards 100. Around `t = 2.5`
    // there are ~15 frames since the switch at 30 fps (`1 - 0.95^15 = 0.54`) and ~30 at 60 fps
    // (`1 - 0.95^30 = 0.79`). One frame either side stays inside these bands.
    assert!(
        (45.0..=62.0).contains(&thirty.x),
        "30 fps: the per-frame blend has moved about 54 % of the way, got {}",
        thirty.x
    );
    assert!(
        (70.0..=85.0).contains(&sixty.x),
        "60 fps: twice the frames have moved about 79 % of the way, got {}",
        sixty.x
    );
    assert!(
        sixty.x - thirty.x > 10.0,
        "the answer depends on the stated frame rate: 30 fps {} vs 60 fps {}",
        thirty.x,
        sixty.x
    );

    // The control: a per-SECOND reading of the same 0.05 over the 0.5 s since the switch moves
    // 0.025 of the way (x = 2.5), an order of magnitude below the per-frame answer.
    let per_second = (100.0 * 0.05 * (at - 2.0)) as f32;
    assert!(
        thirty.x > 10.0 * per_second,
        "per frame {} vs per second {per_second}: the unit is per FRAME",
        thirty.x
    );
}

// ---------------------------------------------------------------------------------------------
// The cursor speed ramp.
// ---------------------------------------------------------------------------------------------

/// The straight path with a cursor speed target and ramp rate set at the first point.
fn ramped(target: f64, ramp: f64) -> SplinePath {
    let text = format!(
        "   Camera:MotionSpline_AddSplinePoint( 0.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtPosition(0,100,0);\n\
            Camera:ScriptSplineModifyCursorSpeed({target});\n\
            Camera:ScriptSplineModifyCursorSpeedModifier({ramp});]] )\n\
            Camera:MotionSpline_AddSplinePoint( 10.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 20.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 30.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 40.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_SetMovementLength( 10.000000 )\n"
    );
    path_of(&text)
}

#[test]
fn a_cursor_speed_target_slows_the_flight_clock_and_the_ramp_is_per_second() {
    let duration = 10.0;
    let at = 5.0;

    // No speed verb: the flight is halfway, x = 20.
    let plain = flight(&straight(), duration, 30.0)
        .sample(at, &NoAnchors)
        .expect("the plain flight samples");
    assert!((plain.eye.x - 20.0).abs() < 0.2, "plain x {}", plain.eye.x);

    // A = 0.5, B = 1.0/s: the factor falls from 1 to 0.5 in half a second, then the clock
    // advances at half speed. `tau = 0.5*0.75 + 4.5*0.5 = 2.625`, so x = 4 * 2.625 = 10.5.
    let fast_ramp = flight(&ramped(0.5, 1.0), duration, 30.0)
        .sample(at, &NoAnchors)
        .expect("the ramped flight samples");
    assert!(
        (9.0..12.0).contains(&fast_ramp.eye.x),
        "the slowed clock puts the camera near x = 10.5, got {}",
        fast_ramp.eye.x
    );
    assert!(
        plain.eye.x - fast_ramp.eye.x > 8.0,
        "the speed multiplier moves the flight clock: {} vs {}",
        plain.eye.x,
        fast_ramp.eye.x
    );

    // B = 0.1/s: the same target takes 5 s to reach, so the clock is far less slowed.
    // `tau = 5 * 0.75 = 3.75`, x = 15. A per-FRAME reading of B = 0.1 would reach the target in
    // 5 frames and give x ≈ 19.6.
    let slow_ramp = flight(&ramped(0.5, 0.1), duration, 30.0)
        .sample(at, &NoAnchors)
        .expect("the slow-ramp flight samples");
    assert!(
        (13.5..16.5).contains(&slow_ramp.eye.x),
        "B is per SECOND: expected x ≈ 15, got {}",
        slow_ramp.eye.x
    );
    assert!(
        slow_ramp.eye.x > fast_ramp.eye.x,
        "a slower ramp slows the clock less"
    );

    // And the modifier alone changes nothing: A stays at its default 1.0, so the factor never
    // leaves 1.0 and the flight is the plain one.
    let modifier_only = path_of(
        "   Camera:MotionSpline_AddSplinePoint( 0.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtPosition(0,100,0);\n\
            Camera:ScriptSplineModifyCursorSpeedModifier(0.3);]] )\n\
            Camera:MotionSpline_AddSplinePoint( 10.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 20.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 30.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 40.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_SetMovementLength( 10.000000 )\n",
    );
    let modifier = flight(&modifier_only, duration, 30.0)
        .sample(at, &NoAnchors)
        .expect("the modifier-only flight samples");
    assert!(
        (modifier.eye.x - 20.0).abs() < 0.2,
        "a ramp rate with no target change does nothing, got x = {}",
        modifier.eye.x
    );
}

// ---------------------------------------------------------------------------------------------
// The cut scene.
// ---------------------------------------------------------------------------------------------

/// The straight path with two one-second cut-scene records appended at the first point.
fn cut_scene(extra: &str) -> SplinePath {
    let text = format!(
        "   Camera:MotionSpline_AddSplinePoint( 0.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtPosition(0,100,0);\n\
            Camera:ScriptSplineCreateCutScene(5,0,0,5,10,0,1);\n\
            Camera:ScriptSplineCreateCutScene(15,0,0,15,10,0,1);{extra}]] )\n\
            Camera:MotionSpline_AddSplinePoint( 10.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 20.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 30.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 40.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_SetMovementLength( 10.000000 )\n"
    );
    path_of(&text)
}

#[test]
fn cut_scene_records_run_back_to_back_in_seconds_and_then_the_flight_resumes() {
    let path = cut_scene("");
    let program = flight(&path, 10.0, 30.0);

    let first = program
        .sample(0.5, &NoAnchors)
        .expect("the first shot samples");
    assert!(
        (first.eye - Vec3::new(5.0, 0.0, 0.0)).length() < 1e-4,
        "the cut camera is at the first record, got {:?}",
        first.eye
    );
    // The engine aims at `currentPosition + currentForward`, and `currentForward` is the
    // **normalised** direction from the record's position to its look-at point (`0x8BBEE1`), so
    // the aim point is one unit ahead — `(5, 1, 0)`, not the look-at point `(5, 10, 0)`.
    assert!(
        (first.look - Vec3::new(5.0, 1.0, 0.0)).length() < 1e-4,
        "the cut camera aims one unit along the record's direction, got {:?}",
        first.look
    );

    let second = program
        .sample(1.5, &NoAnchors)
        .expect("the second shot samples");
    assert!(
        (second.eye - Vec3::new(15.0, 0.0, 0.0)).length() < 1e-4,
        "the second record begins at 1 s, so `d` is SECONDS - a GD step reading (x10) would \
         still be on the first record; got {:?}",
        second.eye
    );
    assert!(
        (second.look - Vec3::new(15.0, 1.0, 0.0)).length() < 1e-4,
        "the second shot aims one unit along its own direction, got {:?}",
        second.look
    );

    // Two one-second records are exhausted at 2 s: the flight camera resumes at x = 10 and
    // keeps its own look target.
    let resumed = program.sample(2.5, &NoAnchors).expect("the flight resumes");
    assert!(
        (resumed.eye.x - 10.0).abs() < 0.2,
        "the flight resumes at x = 10, got {}",
        resumed.eye.x
    );
    assert_eq!(resumed.look, Vec3::new(0.0, 100.0, 0.0));
}

#[test]
fn the_cut_scene_blend_is_per_frame_on_the_cut_camera_position() {
    let path = cut_scene("Camera:ScriptSplineCutSceneApproachingModifier(0.5);");
    let fps = 30.0f64;
    let dt = 1.0 / fps;
    let program = flight(&path, 10.0, fps);

    // Frame 1: the pose is captured at the flight eye, then the record is blended once with
    // v = 0.5 — so the cut camera is halfway from the flight eye to the record position.
    let eye = path.position_at(dt, 10.0);
    let first = program.sample(dt, &NoAnchors).expect("frame 1 samples");
    let expected = eye + (Vec3::new(5.0, 0.0, 0.0) - eye).scale(0.5);
    assert!(
        (first.eye - expected).length() < 0.05,
        "the cut-scene position blends per frame: got {:?}, expected {expected:?}",
        first.eye
    );
    assert!(
        (first.eye - Vec3::new(5.0, 0.0, 0.0)).length() > 1.0,
        "a 0.5 blend does not jump to the record in one frame"
    );
}

#[test]
fn a_cut_scene_duration_that_is_not_positive_seconds_is_refused() {
    let text = "   Camera:MotionSpline_AddSplinePoint( 0.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineCreateCutScene(5,0,0,5,10,0,0);]] )\n\
        Camera:MotionSpline_AddSplinePoint( 10.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
        Camera:MotionSpline_AddSplinePoint( 20.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
        Camera:MotionSpline_AddSplinePoint( 30.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n";
    let spline = motion_spline::parse(text).expect("the file parses");
    let script = spline.points()[0]
        .established_calls()
        .expect("the verb is established");
    let mut builder = SplineBuilder::new();
    let error = builder
        .point([0.0, 0.0, 0.0], &script)
        .expect_err("a zero-second shot is refused");
    assert!(error.to_string().contains("positive seconds"), "{error}");
}
