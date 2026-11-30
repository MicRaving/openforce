// SPDX-License-Identifier: GPL-3.0-or-later
//! The last camera refusals: which of them the engine also refuses, and which are ours.
//!
//! `evidence/wave-an-11-lastcamera.md` classifies the 13 flights the census refuses. Two groups
//! are the engine's own behaviour and are asserted here **as refusals**, so a later change that
//! silently accepts them fails:
//!
//! * a spline with fewer than four points — `CDrwSpline::IsValid` (`0x8B98C0`) tests
//!   `(end - begin) >= 0xA0`, and a point is `0x28` bytes, four points; `Update` (`0x8BC478`)
//!   returns `-1` when it fails, so the camera never flies;
//! * a spline **file** whose own text is not valid Lua — the engine loads it through the script VM
//!   (`0x7E76C0`), the load fails, it logs *"Error loading spline definition. Error is safe to
//!   ignore!"* and carries on with **no points at all** (`0x7E7718`), which `IsValid` then
//!   refuses.
//!
//! One group is ours, and this wave closes it: a point's **script** that the engine's Lua cannot
//! compile. The binding stores that text as a string (`0x7BE630`), so the file still loads and
//! every point is added; when the camera crosses the point the handler copies the text, skips it
//! if empty (`0x7E9DCD`) and otherwise runs it and **discards the result** (`0x7E9DE0`). A chunk
//! that does not compile runs nothing, and the flight carries on. Such a flight is evaluable with
//! that point contributing no state — and [`SplinePoint::script_fault`] keeps what was lost.
//!
//! The control for the last claim is in this file: a script that *is* a valid Lua call outside the
//! established grammar still refuses the flight, because the engine would run it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::{SplineBuilder, MIN_POINTS};
use sf_script::motion_spline::{self, MotionSpline};

/// Four collinear points one second apart, with `script` on the second one.
fn flight(script: &str) -> MotionSpline {
    let text = format!(
        "   Camera:MotionSpline_Reset()\n\
         \x20  Camera:MotionSpline_SetBehaviour( 0 )\n\
         \x20  Camera:MotionSpline_AddSplinePoint( 0 , 0 , 0 , 0.000000 , [[]] )\n\
         \x20  Camera:MotionSpline_AddSplinePoint( 10 , 0 , 0 , 0.000000 , [[{script}]] )\n\
         \x20  Camera:MotionSpline_AddSplinePoint( 20 , 0 , 0 , 0.000000 , [[]] )\n\
         \x20  Camera:MotionSpline_AddSplinePoint( 30 , 0 , 0 , 0.000000 , [[]] )\n\
         \x20  Camera:MotionSpline_SetMovementLength( 10.000000 )\n"
    );
    motion_spline::parse(&text).expect("the four-point file is valid")
}

/// The same file with `count` points, for the engine's `IsValid` bound.
fn short_flight(count: usize) -> MotionSpline {
    let mut text = String::new();
    for step in 0..count {
        text.push_str(&format!(
            "   Camera:MotionSpline_AddSplinePoint( {step}.0 , 0.0 , 0.0 , 0.0 , [[]] )\n"
        ));
    }
    motion_spline::parse(&text).expect("the short file is valid Lua")
}

/// Build the path the flight evaluator would fly, or the reason it refuses.
fn evaluate(spline: &MotionSpline) -> Result<sf_render::SplinePath, String> {
    let mut builder = SplineBuilder::new();
    if let Some(length) = spline.movement_length() {
        builder.movement_length(length).map_err(|e| e.to_string())?;
    }
    for point in spline.points() {
        let Some(position) = point.position() else {
            continue;
        };
        // The engine's reader: a script it cannot compile yields no calls (and the flight flies).
        let script = point.runnable_calls().map_err(|e| e.to_string())?;
        builder
            .point(position, &script)
            .map_err(|e| e.to_string())?;
    }
    builder.build().map_err(|e| e.to_string())
}

/// The eye at `seconds` of a 10 s flight.
fn eye_at(path: &sf_render::SplinePath, seconds: f64) -> [f32; 3] {
    path.position_at(seconds, 10.0).to_array()
}

#[test]
fn a_point_script_the_lua_cannot_compile_flies_the_same_path_as_no_script() {
    // The three shipped shapes: a stray `)` inside the long string (`n32491_CameraBote9.lua`,
    // `goblin_battle_004/005.lua`), a malformed number (`CameraSpline_complete2.lua`) and the
    // `<MODIFIER[0..1]>` placeholder (`n32356_CameraDariusBrief.lua`).
    for broken in [
        "Camera:ScriptSplineLookAtPosition(402.952,334.607,15.180););",
        "Camera:ScriptSplineLookAtPosition(162.314,128.653,11););\nCamera:ScriptSplineLookAtApproachingModifier(0.02);",
        "Camera:ScriptSplineLookAtSpline();\nCamera:ScriptSplineLookAtApproachingModifier(0.0.08);",
        "Camera:ScriptSplineLookAtApproachingModifier(<MODIFIER[0..1]>);",
    ] {
        let faulted = flight(broken);
        let point = &faulted.points()[1];
        let fault = point.script_fault().expect("the fault is kept, not dropped");
        assert!(fault.reason.len() > 10, "{}", fault.reason);
        // The engine runs no script for the point ...
        assert!(point
            .runnable_calls()
            .expect("the point does not refuse the flight")
            .is_empty());
        // ... and the strict reader still refuses it, so nothing is silently lost.
        assert!(point.established_calls().is_err());

        // The path is the same one an empty script gives, bit for bit, at seven instants.
        let control = flight("");
        let faulted_path = evaluate(&faulted).expect("the flight is evaluable");
        let control_path = evaluate(&control).expect("the control flight is evaluable");
        for tenth in 0..=10 {
            let seconds = f64::from(tenth);
            assert_eq!(
                eye_at(&faulted_path, seconds),
                eye_at(&control_path, seconds),
                "at {seconds}s"
            );
        }
        // And the faulted point contributes no look target: the state in force is the first
        // point's (none), not a target invented from the unreadable call.
        assert!(faulted_path.waypoints()[1].look.is_none());
    }
}

#[test]
fn a_readable_call_outside_the_established_grammar_still_refuses_the_flight() {
    // The control for the fault rule. These chunks **compile** in Lua, so the engine runs them:
    // refusing is the honest answer, and it must not have become a blanket "ignore bad scripts".
    for script in [
        // An established verb with the wrong arity: valid Lua, and the binding is unmodelled.
        "Camera:ScriptSplineLookAtSpline(1);",
        // An established verb whose meaning is not established.
        "Camera:ScriptSplinePause(1);",
        "Camera:ScriptSplineSkipTime(1);",
        // A quoted string: valid Lua, and no modelled per-point verb takes one.
        "Camera:ScriptSplineLookAtPosition(\"x\");",
    ] {
        let spline = flight(script);
        assert!(
            spline.points()[1].script_fault().is_none(),
            "`{script}` compiles, so it is not a fault"
        );
        let refused = evaluate(&spline).expect_err("an unmodelled call refuses the flight");
        assert!(!refused.is_empty(), "`{script}`: {refused}");
    }
}

#[test]
fn a_spline_with_fewer_than_four_points_is_refused_by_the_engines_own_bound() {
    // The three `!test/BenchCam_*_Still.lua` files: one point each. `CDrwSpline::IsValid`
    // (`0x8B98C0`) compares `(end - begin)` with `0xA0` = four `0x28`-byte points, and
    // `CDrwMotionSpline::Update` returns `-1` when it is false (`0x8BC478`) — the camera does not
    // fly. Our refusal is the engine's, and it must stay one.
    for count in 0..MIN_POINTS {
        let spline = short_flight(count);
        let refused = evaluate(&spline).expect_err("too few points");
        assert!(
            refused.contains("at least 4") || refused.contains("no points"),
            "{count} points: {refused}"
        );
    }
    // The control: four points are enough, so the bound is the engine's and not a blanket one.
    assert!(evaluate(&short_flight(MIN_POINTS)).is_ok());
}

#[test]
fn a_spline_file_that_is_not_valid_lua_is_refused_and_says_where() {
    // `script/P63/n3112_CameraRandolfI.lua:7` and `...III.lua`: the call closes, a commented-out
    // alternative follows, and then a second `)`. That is a syntax error in the **file's own**
    // chunk, so the engine's load fails (`0x7E76C0`), it logs "Error loading spline definition.
    // Error is safe to ignore!" and no point is ever added — the flight does not happen. This is
    // a refusal to assert, not a gap to close.
    for name in [
        "script/P63/n3112_CameraRandolfI.lua",
        "script/P63/n3112_CameraRandolfIII.lua",
    ] {
        let Some(path) = corpus_root().map(|root| root.join(name)) else {
            eprintln!("skip: no Lua corpus");
            return;
        };
        let Ok(bytes) = std::fs::read(&path) else {
            eprintln!("skip: {} is absent", path.display());
            return;
        };
        let text = String::from_utf8_lossy(&bytes);
        let error = motion_spline::parse(&text)
            .expect_err("a stray `)` after a call is not valid Lua, so the file is refused");
        assert!(
            error.reason.contains("stray `)`"),
            "{name}: {}",
            error.reason
        );
    }
}

/// The Lua corpus the shipped scripts live in (`%SPELLFORCE_LUA%`, else this machine's tree).
fn corpus_root() -> Option<std::path::PathBuf> {
    if let Some(dir) = std::env::var_os("SPELLFORCE_LUA") {
        let path = std::path::PathBuf::from(dir);
        if path.is_dir() {
            return Some(path);
        }
    }
    let known = std::path::Path::new(r"D:\spellforce_reconstruction\game_data\lua_sources");
    known.is_dir().then(|| known.to_path_buf())
}
