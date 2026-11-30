// SPDX-License-Identifier: GPL-3.0-or-later
//! The three camera residuals the verb wave left labelled OURS, against the golden binary
//! (`evidence/wave-am-11-camera.md`, ledger `WAM-11-c1`).
//!
//! * **the end-of-flight envelope** — the engine multiplies the advance by an ease
//!   (`0x8BC4E6`): over the last `slowdown` seconds of the flight the clock advances by
//!   `factor * ((D - elapsed) / slowdown)³ * dt`. The slowdown is `cursor+0x44`, written by
//!   `MotionSpline_SetSlowDown` (`0x8BBBB0` -> `0x8B8870`) and **zeroed by the flight's reset**
//!   (`0x8B87CC`) after the file has been read — so every retail flight flies with the ease off
//!   and the clock advances by `factor * dt`.
//! * **the mode-3 double `Advance`** — `LookAtSpline` samples the camera's own path 0.1 s ahead
//!   by running the cursor's `Advance` a **second** time in the same frame (`0x8BC15D`), and
//!   `Advance` opens with the speed ramp (`0x8B80F8`), so in mode 3 the ramp runs twice per frame.
//! * **the per-point firing instant** — a point's script runs when the camera's walk *passes* it:
//!   the cursor's segment index advances (`0x8B8219`) and the camera's point-reached handler runs
//!   that point's script (`0x7E9D70`). The comparison is strict, only the **last** point passed in
//!   a frame runs, and in mode 3 the walk that crosses is the **look-ahead** one — so the scripts
//!   run 0.1 s of flight time early.
//!
//! Every test carries a control: the reading that would pass if the rule were wrong has to fail.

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
    build(text, None)
}

/// Read a spline file and build the path, with the end-of-flight slowdown the file states.
fn build(text: &str, slowdown: Option<f64>) -> SplinePath {
    let spline: MotionSpline = motion_spline::parse(text).expect("the spline file parses");
    let mut builder = SplineBuilder::new();
    if let Some(seconds) = slowdown {
        builder
            .slowdown(seconds)
            .expect("the end-of-flight slowdown is usable");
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

/// Five collinear points at `x = 0 … 40`: the waypoints are at a quarter of the curve each, so
/// over a 10 s flight they are reached at 0 s, 2.5 s, 5 s, 7.5 s and 10 s, and the camera's
/// position is `x = 4 × t`. The first point states a look target, so the flight has one.
const STRAIGHT: &str = "   Camera:MotionSpline_AddSplinePoint( 0.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtPosition(0,100,0);]] )\n\
    Camera:MotionSpline_AddSplinePoint( 10.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
    Camera:MotionSpline_AddSplinePoint( 20.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
    Camera:MotionSpline_AddSplinePoint( 30.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
    Camera:MotionSpline_AddSplinePoint( 40.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
    Camera:MotionSpline_SetMovementLength( 10.000000 )\n";

// ---------------------------------------------------------------------------------------------
// Residual 1: the end-of-flight envelope.
// ---------------------------------------------------------------------------------------------

#[test]
fn the_end_of_flight_envelope_is_the_cube_of_the_remaining_fraction() {
    let duration = 10.0;
    let plain = path_of(STRAIGHT);
    let eased = build(STRAIGHT, Some(2.0));

    // The control the brief asks for: an envelope of 1.0 — the value the engine's flight reset
    // leaves behind (`0x8B87CC`) — reproduces the current path bit for bit.
    let off = build(STRAIGHT, Some(0.0));
    for at in [0.0, 1.0, 2.5, 5.0, 7.5, 9.0, 10.0] {
        let without = flight(&plain, duration, 30.0)
            .sample(at, &NoAnchors)
            .expect("the plain flight samples")
            .eye;
        let with = flight(&off, duration, 30.0)
            .sample(at, &NoAnchors)
            .expect("the flight with the ease off samples")
            .eye;
        assert_eq!(
            without.to_array(),
            with.to_array(),
            "an envelope of 1.0 reproduces the path at {at} s"
        );
    }

    // The rule: the ease covers the last `slowdown` seconds of the flight, and it is the cube of
    // the fraction of that window still to run.
    let at = |path: &SplinePath, seconds: f64| {
        flight(path, duration, 30.0)
            .sample(seconds, &NoAnchors)
            .expect("the flight samples")
            .eye
            .x
    };
    assert!(
        (at(&plain, 10.0) - 40.0).abs() < 1e-3,
        "the plain flight ends at the last point, got {}",
        at(&plain, 10.0)
    );
    assert!(
        (at(&eased, 8.0) - 32.0).abs() < 1e-3,
        "the ease starts at D - slowdown = 8 s, so the camera is still at x = 32 there, got {}",
        at(&eased, 8.0)
    );
    // From 8 s the clock slows: the cube of the remaining window is integrated once per frame, so
    // the camera covers about 0.59 s of curve in the ninth second instead of 1 s — x ≈ 34.37 at
    // 30 fps (the continuous limit of `d tau/dt = ((10 - tau)/2)³` gives 10 − 2/√2 = 8.586 s).
    assert!(
        (at(&eased, 9.0) - 34.37).abs() < 0.1,
        "the cube of the remaining window, got x = {}",
        at(&eased, 9.0)
    );
    // And the flight ends short of the last point: the clock never reaches D.
    assert!(
        at(&eased, 10.0) < 39.0,
        "the eased flight arrives short of the last point, got x = {}",
        at(&eased, 10.0)
    );
    assert!(
        at(&eased, 10.0) > 30.0,
        "but it still moves: x = {}",
        at(&eased, 10.0)
    );
}

#[test]
fn a_negative_or_non_finite_slowdown_is_refused() {
    let mut builder = SplineBuilder::new();
    let error = builder
        .slowdown(-1.0)
        .expect_err("a negative slowdown is refused");
    assert!(error.to_string().contains("negative"), "{error}");
    let error = builder
        .slowdown(f64::NAN)
        .expect_err("a non-finite slowdown is refused");
    assert!(error.to_string().contains("finite"), "{error}");
}

// ---------------------------------------------------------------------------------------------
// Residual 2: the mode-3 double `Advance`.
// ---------------------------------------------------------------------------------------------

/// A flight whose first point slows the cursor down: the target multiplier and the ramp rate.
fn slowed(look: &str) -> SplinePath {
    let text = format!(
        "   Camera:MotionSpline_AddSplinePoint( 0.000000 , 0.000000 , 0.000000 , 0.0 , [[{look}\n\
        Camera:ScriptSplineModifyCursorSpeed(0.1);\n\
        Camera:ScriptSplineModifyCursorSpeedModifier(0.5);]] )\n\
        Camera:MotionSpline_AddSplinePoint( 10.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
        Camera:MotionSpline_AddSplinePoint( 20.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
        Camera:MotionSpline_AddSplinePoint( 30.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
        Camera:MotionSpline_AddSplinePoint( 40.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
        Camera:MotionSpline_SetMovementLength( 10.000000 )\n"
    );
    path_of(&text)
}

/// The same flight without the look at the camera's own path: the ramp runs once per frame.
const SLOWED_PLAIN: &str = "   Camera:MotionSpline_AddSplinePoint( 0.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtPosition(0,100,0);\n\
    Camera:ScriptSplineModifyCursorSpeed(0.1);\n\
    Camera:ScriptSplineModifyCursorSpeedModifier(0.5);]] )\n\
    Camera:MotionSpline_AddSplinePoint( 10.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
    Camera:MotionSpline_AddSplinePoint( 20.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
    Camera:MotionSpline_AddSplinePoint( 30.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
    Camera:MotionSpline_AddSplinePoint( 40.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
    Camera:MotionSpline_SetMovementLength( 10.000000 )\n";

#[test]
fn the_mode_three_look_ahead_runs_the_cursor_ramp_a_second_time() {
    let duration = 10.0;
    let own_path = slowed("Camera:ScriptSplineLookAtSpline();");
    let fixed = slowed("Camera:ScriptSplineLookAtPosition(0,100,0);");

    let at = |path: &SplinePath, seconds: f64| {
        flight(path, duration, 30.0)
            .sample(seconds, &NoAnchors)
            .expect("the flight samples")
            .eye
            .x
    };

    // The same speed verbs in both flights: only the look differs, so only the *number of ramps*
    // differs. One ramp per frame reaches the target multiplier in 1.8 s; two reach it in 0.9 s.
    let doubled = at(&own_path, 5.0);
    let single = at(&fixed, 5.0);
    assert!(
        doubled < single - 0.5,
        "the mode-3 look-ahead ramps a second time, so the clock lags: {doubled} vs {single}"
    );
    assert!(single > 1.0, "the control flight still moves: {single}");
    // The control: without the second ramp the two flights agree to the bit — the difference is
    // the double `Advance` and nothing else.
    let plain = build(SLOWED_PLAIN, None);
    assert_eq!(
        at(&plain, 5.0),
        single,
        "a flight that does not look at its own path ramps once, like the control"
    );
}

// ---------------------------------------------------------------------------------------------
// Residual 3: the per-point firing instant.
// ---------------------------------------------------------------------------------------------

/// Five collinear points, each stating its own look target, so an off-by-one is visible.
const SWITCHING: &str = "   Camera:MotionSpline_AddSplinePoint( 0.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtPosition(0,100,0);]] )\n\
    Camera:MotionSpline_AddSplinePoint( 10.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtPosition(100,100,0);]] )\n\
    Camera:MotionSpline_AddSplinePoint( 20.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtPosition(200,100,0);]] )\n\
    Camera:MotionSpline_AddSplinePoint( 30.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtPosition(300,100,0);]] )\n\
    Camera:MotionSpline_AddSplinePoint( 40.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineLookAtPosition(400,100,0);]] )\n\
    Camera:MotionSpline_SetMovementLength( 10.000000 )\n";

#[test]
fn a_points_script_runs_when_the_camera_leaves_the_waypoint_not_when_it_arrives() {
    let path = path_of(SWITCHING);
    let program = flight(&path, 10.0, 30.0);
    let look_at = |seconds: f64| {
        program
            .sample(seconds, &NoAnchors)
            .expect("the flight samples")
            .look
    };

    // The second waypoint is at a quarter of the curve: the camera reaches it at 2.5 s. The
    // engine's walk passes it *strictly* (`comiss`/`jbe`, `0x8B81C5`), so at that instant the
    // first point's target is still in force.
    assert_eq!(
        look_at(2.5),
        Vec3::new(0.0, 100.0, 0.0),
        "the point's script runs when the camera leaves the waypoint"
    );
    // One step later it has run.
    assert_eq!(
        look_at(2.5 + 1e-6),
        Vec3::new(100.0, 100.0, 0.0),
        "the second point's script runs as soon as the camera is past it"
    );
    // The controls: an "arrival" reading (fire when the camera reaches the point) would have
    // switched at exactly 2.5 s, and an off-by-one (fire a point later) would name the third
    // point's target. Both differ from what the engine does.
    assert_ne!(
        look_at(2.5),
        Vec3::new(100.0, 100.0, 0.0),
        "the arrival reading must fail this assertion"
    );
    assert_ne!(
        look_at(2.5 + 1e-6),
        Vec3::new(200.0, 100.0, 0.0),
        "the off-by-one reading must fail this assertion"
    );
}

#[test]
fn the_last_waypoints_script_never_runs_because_it_has_no_segment_behind_it() {
    let path = path_of(SWITCHING);
    let program = flight(&path, 10.0, 30.0);
    // The engine's walk fails at the end of the curve (`0x8B81EF`), so the final waypoint is
    // never entered as a segment and its script never runs: the state in force at the end is the
    // one before it.
    let at_end = program
        .sample(10.0, &NoAnchors)
        .expect("the flight samples")
        .look;
    assert_eq!(
        at_end,
        Vec3::new(300.0, 100.0, 0.0),
        "the last waypoint's script never runs"
    );
}

#[test]
fn in_a_mode_three_flight_the_look_ahead_walk_crosses_the_waypoint_early() {
    // A cut scene at the second waypoint: it overrides the flight camera, so the instant its
    // record is appended is visible in the eye.
    let cut = |look: &str| {
        let text = format!(
            "   Camera:MotionSpline_AddSplinePoint( 0.000000 , 0.000000 , 0.000000 , 0.0 , [[{look}]] )\n\
            Camera:MotionSpline_AddSplinePoint( 10.000000 , 0.000000 , 0.000000 , 0.0 , [[Camera:ScriptSplineCreateCutScene(100,0,0,100,10,0,5);]] )\n\
            Camera:MotionSpline_AddSplinePoint( 20.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 30.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_AddSplinePoint( 40.000000 , 0.000000 , 0.000000 , 0.0 , [[]] )\n\
            Camera:MotionSpline_SetMovementLength( 10.000000 )\n"
        );
        path_of(&text)
    };
    let own_path = cut("Camera:ScriptSplineLookAtSpline();");
    let fixed = cut("Camera:ScriptSplineLookAtPosition(0,100,0);");

    /// The first frame at which the flight's camera is the cut scene's.
    fn cut_scene_starts(path: &SplinePath) -> f64 {
        let record = Vec3::new(100.0, 0.0, 0.0);
        let mut at = 0.0;
        while at <= 4.0 {
            let eye = flight(path, 10.0, 30.0)
                .sample(at, &NoAnchors)
                .expect("the flight samples")
                .eye;
            if (eye - record).length() < 1.0 {
                return at;
            }
            at += 1.0 / 30.0;
        }
        f64::NAN
    }

    // The second waypoint is at 2.5 s. The look-ahead walk is 0.1 s ahead, so in a mode-3 flight
    // the record is appended at 2.4 s — three frames earlier at 30 fps.
    let early = cut_scene_starts(&own_path);
    let late = cut_scene_starts(&fixed);
    assert!(
        early.is_finite() && late.is_finite(),
        "both flights reach the cut scene"
    );
    let frames = (late - early) * 30.0;
    assert!(
        (2.0..=5.0).contains(&frames),
        "the mode-3 flight enters the cut scene about three frames earlier: {early} vs {late} \
         ({frames} frames)"
    );
    // The control: at the instant the mode-3 flight is already in the cut scene, the control
    // flight is still on its own path.
    let eye = flight(&fixed, 10.0, 30.0)
        .sample(early, &NoAnchors)
        .expect("the flight samples")
        .eye;
    assert!(
        (eye - Vec3::new(100.0, 0.0, 0.0)).length() > 10.0,
        "the control flight is still on its path, got {eye:?}"
    );
}
