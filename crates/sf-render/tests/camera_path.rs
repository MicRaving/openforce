// SPDX-License-Identifier: GPL-3.0-or-later
//! The camera path evaluator (`crates/sf-render/src/camera_path.rs`) against the program's own
//! numbers (D20: T1 — the path and its timing are faithful, the visuals are free).
//!
//! Four kinds of teeth, one per claim:
//!
//! * **per verb** — the cue's window and target are the arguments the program states, and the
//!   sample at the window's end is the stated target;
//! * **the refusal** — a verb outside the established grammar is refused **by name**, with the
//!   reason, and never evaluated approximately (`ScriptAddSpline`, which 831 of the 834 shipped
//!   `Camera:ScriptAdd*` sites use);
//! * **the negative controls** — the same assertions under a planted wrong unit must fail:
//!   seconds read as GD steps, and `speed` read as a divisor instead of a time multiplier;
//! * **no guessing** — a travel from an origin the string does not state, and a figure with no
//!   position, are errors rather than defaults.
//!
//! The chain under test is the real one: program **text** -> `sf_script::camera_program::parse`
//! -> `CameraProgram::push_verb` -> `sample`. `sf-script` is a dev-dependency only; the shipped
//! edge does not exist (both crates are layer 4).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::{CameraProgram, CameraWindow, CueBody, NoAnchors, Target, Vec3};
use sf_script::camera_program::{parse, CameraScript};

/// Lex a program and push every call, expecting each to be accepted.
fn program(text: &str) -> CameraProgram {
    let script: CameraScript = parse(text).expect("the program lexes");
    let mut program = CameraProgram::new();
    for call in script.calls() {
        program
            .push_call(call.verb.as_str(), call.numeric_args())
            .unwrap_or_else(|e| panic!("`{}` was refused: {e}", call.verb.as_str()));
    }
    program
}

/// Push every call, keeping the first refusal by name.
fn push_until_refused(text: &str) -> (CameraProgram, Option<String>) {
    let script = parse(text).expect("the program lexes");
    let mut program = CameraProgram::new();
    for call in script.calls() {
        if let Err(e) = program.push_call(call.verb.as_str(), call.numeric_args()) {
            return (program, Some(e.to_string()));
        }
    }
    (program, None)
}

/// The `CreateCameraScript` example from the shipped helper's own documentation
/// (`script/GdsCameraHelper.lua:252`): `CameraReset(), AddLookAt(22,1,111,222,16),
/// AddMoveTo(22,1,111,234,22), CameraStart()` — emitted as `:216`, `:48`, `:106`, `:225` do.
const DOC_EXAMPLE: &str = "\tCamera:ScriptReset()\n\
     \tCamera:ScriptAddLookAt(0,22,1,111,222,16)\n\
     \tCamera:ScriptAddMoveTo(0,22,1,111,234,22)\n\
     \tCamera:ScriptStart()\n";

#[test]
fn the_documented_example_reproduces_its_own_numbers() {
    let path = program(DOC_EXAMPLE).with_initial(Vec3::new(10.0, 20.0, 30.0), Vec3::ZERO);

    // The two channels carry their own clocks: `AddLookAt` and `AddMoveTo` each start from
    // their *own* accumulator (`GdsCameraHelper.lua:44`, `:102`), so both windows are [0, 22].
    assert_eq!(path.cues().len(), 2);
    assert_eq!(
        path.cues()[0].window,
        CameraWindow {
            since: 0.0,
            until: 22.0
        }
    );
    assert_eq!(
        path.cues()[1].window,
        CameraWindow {
            since: 0.0,
            until: 22.0
        }
    );
    assert_eq!(
        path.cues()[0].body,
        CueBody::LookAt {
            speed: 1.0,
            target: Target::Point(Vec3::new(111.0, 222.0, 16.0)),
        }
    );
    assert_eq!(
        path.cues()[1].body,
        CueBody::MoveTo {
            speed: 1.0,
            target: Target::Point(Vec3::new(111.0, 234.0, 22.0)),
        }
    );
    assert!(path.is_started());
    assert_eq!(path.duration(), 22.0);

    // Speed 1 means "arrived exactly after `duration` seconds" (`:109`), so the end of the
    // window is the stated point itself.
    let at_end = path.sample(22.0, &NoAnchors).unwrap();
    assert_eq!(at_end.eye, Vec3::new(111.0, 234.0, 22.0));
    assert_eq!(at_end.look, Vec3::new(111.0, 222.0, 16.0));

    // And halfway along, halfway between the supplied origin and the stated target.
    let middle = path.sample(11.0, &NoAnchors).unwrap();
    assert_eq!(middle.eye, Vec3::new(60.5, 127.0, 26.0));
    assert_eq!(middle.look, Vec3::new(55.5, 111.0, 8.0));
}

#[test]
fn script_reset_clears_and_script_start_arms_the_flight() {
    let mut path = program("Camera:ScriptReset(); Camera:ScriptAddDeploy(0,1,1,2,3,4,5,6)");
    assert_eq!(path.cues().len(), 1);
    assert!(!path.is_started());
    // Without `ScriptStart()` nothing plays: it is "the actual command that starts the flight"
    // (`GdsCameraHelper.lua:228`).
    assert!(path
        .sample(0.5, &NoAnchors)
        .unwrap_err()
        .to_string()
        .contains("no `ScriptStart()`"));

    let reset = path.push_verb("ScriptReset", &[]).unwrap();
    assert_eq!(reset, sf_render::Accepted::Reset);
    assert_eq!(path.cues().len(), 0);
    assert_eq!(
        path.push_verb("ScriptStart", &[]).unwrap(),
        sf_render::Accepted::Start
    );
    assert!(path.is_started());
}

#[test]
fn script_add_deploy_is_the_hard_cut_at_its_stated_numbers() {
    // The first two lines of `script/p59/n1363.lua:3-4`.
    let path = program(
        "Camera:ScriptReset()\n\
         Camera:ScriptAddDeploy(0,0.2, 300,100,44, 150,150, 20)\n\
         Camera:ScriptAddDeploy(0.2,1, 250,120,44, 150,150, 20)\n\
         Camera:ScriptStart()",
    );
    assert_eq!(
        path.cues()[0].window,
        CameraWindow {
            since: 0.0,
            until: 0.2
        }
    );
    assert_eq!(
        path.cues()[0].body,
        CueBody::Deploy {
            eye: Vec3::new(300.0, 100.0, 44.0),
            look: Vec3::new(150.0, 150.0, 20.0),
        }
    );
    // A hard cut holds rigidly for its window (`:191`) — no interpolation anywhere inside it.
    for t in [0.0, 0.05, 0.199] {
        let sample = path.sample(t, &NoAnchors).unwrap();
        assert_eq!(sample.eye, Vec3::new(300.0, 100.0, 44.0), "at {t} s");
        assert_eq!(sample.look, Vec3::new(150.0, 150.0, 20.0), "at {t} s");
    }
    // The next cue starts exactly at 0.2 s and is a cut of its own.
    let next = path.sample(0.2, &NoAnchors).unwrap();
    assert_eq!(next.eye, Vec3::new(250.0, 120.0, 44.0));
    assert_eq!(next.look, Vec3::new(150.0, 150.0, 20.0));
}

#[test]
fn script_add_move_to_arrives_at_the_stated_point() {
    let path = program(
        "Camera:ScriptReset()\n\
         Camera:ScriptAddDeploy(0,0, 0,0,0, 0,0,1)\n\
         Camera:ScriptAddMoveTo(2,12,1, 400,600,50)\n\
         Camera:ScriptStart()",
    )
    .with_initial(Vec3::ZERO, Vec3::ZERO);
    assert_eq!(
        path.cues()[1].window,
        CameraWindow {
            since: 2.0,
            until: 12.0
        }
    );
    assert_eq!(
        path.cues()[1].body,
        CueBody::MoveTo {
            speed: 1.0,
            target: Target::Point(Vec3::new(400.0, 600.0, 50.0)),
        }
    );
    // Before its window the camera stays where the cut put it.
    assert_eq!(path.sample(1.0, &NoAnchors).unwrap().eye, Vec3::ZERO);
    // The window opens at the cut's position and closes on the stated point.
    assert_eq!(path.sample(2.0, &NoAnchors).unwrap().eye, Vec3::ZERO);
    assert_eq!(
        path.sample(12.0, &NoAnchors).unwrap().eye,
        Vec3::new(400.0, 600.0, 50.0)
    );
    // Halfway through, halfway there.
    assert_eq!(
        path.sample(7.0, &NoAnchors).unwrap().eye,
        Vec3::new(200.0, 300.0, 25.0)
    );
}

#[test]
fn script_add_look_at_turns_to_the_stated_point() {
    let path = program(
        "Camera:ScriptReset()\n\
         Camera:ScriptAddDeploy(0,20, 100,100,50, 0,0,0)\n\
         Camera:ScriptAddLookAt(0,20,1, 500,500,10)\n\
         Camera:ScriptStart()",
    );
    assert_eq!(
        path.cues()[1].window,
        CameraWindow {
            since: 0.0,
            until: 20.0
        }
    );
    assert_eq!(
        path.cues()[1].body,
        CueBody::LookAt {
            speed: 1.0,
            target: Target::Point(Vec3::new(500.0, 500.0, 10.0)),
        }
    );
    // The look channel moves and the eye channel does not (they are separate accumulators).
    let sample = path.sample(20.0, &NoAnchors).unwrap();
    assert_eq!(sample.look, Vec3::new(500.0, 500.0, 10.0));
    assert_eq!(sample.eye, Vec3::new(100.0, 100.0, 50.0));
}

#[test]
fn script_add_move_to_relative_targets_figure_plus_offset() {
    let path = program(
        "Camera:ScriptReset()\n\
         Camera:ScriptAddMoveToRelative(0,10,1, 1928, 0,0,8)\n\
         Camera:ScriptStart()",
    )
    .with_initial(Vec3::ZERO, Vec3::ZERO);
    assert_eq!(
        path.cues()[0].body,
        CueBody::MoveTo {
            speed: 1.0,
            target: Target::Figure {
                npc_id: 1928,
                offset: Vec3::new(0.0, 0.0, 8.0),
            },
        }
    );
    let figure = |npc_id: i32| (npc_id == 1928).then_some(Vec3::new(300.0, 400.0, 2.0));
    // The target is the figure's position plus the stated offset — `RotateCameraAroundNpc`
    // builds exactly this shape (`GdsCameraHelper.lua:336`).
    assert_eq!(
        path.sample(10.0, &figure).unwrap().eye,
        Vec3::new(300.0, 400.0, 10.0)
    );
}

#[test]
fn script_add_look_at_relative_targets_figure_plus_offset() {
    let path = program(
        "Camera:ScriptReset()\n\
         Camera:ScriptAddDeploy(0,30, 10,10,40, 0,0,0)\n\
         Camera:ScriptAddLookAtRelative(0,30,1, 6743, 0,0,2)\n\
         Camera:ScriptStart()",
    );
    assert_eq!(
        path.cues()[1].body,
        CueBody::LookAt {
            speed: 1.0,
            target: Target::Figure {
                npc_id: 6743,
                offset: Vec3::new(0.0, 0.0, 2.0),
            },
        }
    );
    let figure = |npc_id: i32| (npc_id == 6743).then_some(Vec3::new(120.0, 340.0, 5.0));
    assert_eq!(
        path.sample(30.0, &figure).unwrap().look,
        Vec3::new(120.0, 340.0, 7.0)
    );
}

#[test]
fn script_add_spline_is_refused_by_name() {
    // The shipped form: `ScriptReset(); ScriptAddSpline(0, 25, 1, "<path>"); ScriptStart()`
    // (`script/p104/n32014_cutsceneStartFlee.lua:8-13`, and 831 such sites).
    let (path, refusal) = push_until_refused(
        "\tCamera:ScriptReset()\n\
         \tCamera:ScriptAddSpline(0,25,1,\"script\\\\p104\\\\n5428_CameraStartFleeVII.lua\")\n\
         \tCamera:ScriptStart()\n",
    );
    let refusal = refusal.expect("`ScriptAddSpline` is refused");
    assert!(refusal.contains("`ScriptAddSpline`"), "{refusal}");
    assert!(refusal.contains("refused"), "{refusal}");
    // The refusal is the table's own sentence, not a paraphrase.
    let (_, reason) = sf_render::REFUSED_VERBS
        .iter()
        .find(|(verb, _)| *verb == "ScriptAddSpline")
        .expect("ScriptAddSpline is in REFUSED_VERBS");
    assert!(refusal.contains(reason), "{refusal}");
    // Nothing was invented for it: the cue list stops at the reset.
    assert_eq!(path.cues().len(), 0);
}

#[test]
fn the_control_verbs_of_a_cutscene_end_and_restore_are_accepted() {
    // STUBS-006 / SCRIPT-02-32. `CutSceneEnd_StopAnyCamera` (`script/GdsCameraHelper.lua:356`),
    // sent as the last timed action of every cutscene (`:468`): `ScriptDeactivateControllers`
    // (0x007E8E00) ends the scripted mode, `SetViewAngles` (0x007E9CC0) sets the lens pair, and
    // `Restore` (0x007E8600, two shipped flights) is an empty function in the engine.
    let mut program = CameraProgram::new();
    assert_eq!(
        program.push_verb("ScriptStart", &[]).unwrap(),
        sf_render::Accepted::Start
    );
    assert_eq!(
        program
            .push_verb("ScriptDeactivateControllers", &[])
            .unwrap(),
        sf_render::Accepted::Stop
    );
    assert_eq!(
        program.push_verb("SetViewAngles", &[0.8, 0.8]).unwrap(),
        sf_render::Accepted::ViewAngles(0.8, 0.8)
    );
    assert_eq!(
        program.push_verb("Restore", &[]).unwrap(),
        sf_render::Accepted::NoEffect
    );
    // Only the spline family is still refused by name.
    assert!(sf_render::REFUSED_VERBS
        .iter()
        .all(|(name, _)| *name == "ScriptAddSpline"));
}

#[test]
fn a_verb_outside_the_established_grammar_is_refused_by_name() {
    // `ScriptSpline*` verbs are per-point verbs of the motion-spline file, not `ScriptAdd*`
    // program elements; the six established ones are evaluated in the spline path
    // (`tests/spline_verbs.rs`), and this one is outside the program grammar entirely.
    let (_, refusal) = push_until_refused("Camera:ScriptSplinePause(1)");
    let refusal = refusal.expect("refused");
    assert!(refusal.contains("`ScriptSplinePause`"), "{refusal}");
    assert!(refusal.contains("not in the established"), "{refusal}");
}

#[test]
fn an_argument_count_that_does_not_match_is_refused_with_it() {
    // `ScriptAddLookAt` is emitted with six numbers (`GdsCameraHelper.lua:48`).
    let err = CameraProgram::new()
        .push_verb("ScriptAddLookAt", &[0.0, 22.0, 1.0])
        .unwrap_err();
    assert!(err.to_string().contains("takes 6 numbers"), "{err}");
    assert!(err.to_string().contains("the call states 3"), "{err}");
}

#[test]
fn the_speed_law_is_the_one_the_source_states() {
    // `GdsCameraHelper.lua:109`: speed 1 arrives exactly at `until`; *smaller* moves faster and
    // waits at the target; *larger* is slower and is still short of it at `until`.
    let window = CameraWindow {
        since: 0.0,
        until: 10.0,
    };
    assert_eq!(sf_render::progress(window, 1.0, 0.0), 0.0);
    assert_eq!(sf_render::progress(window, 1.0, 10.0), 1.0);

    let mut fast = CameraProgram::new().with_initial(Vec3::ZERO, Vec3::ZERO);
    fast.push_verb("ScriptAddMoveTo", &[0.0, 10.0, 0.5, 100.0, 0.0, 0.0])
        .unwrap();
    fast.push_verb("ScriptStart", &[]).unwrap();
    // travel = 10 × 0.5 = 5 s: arrived at 5 s, then waits out the window.
    assert_eq!(fast.sample(5.0, &NoAnchors).unwrap().eye.x, 100.0);
    assert_eq!(fast.sample(10.0, &NoAnchors).unwrap().eye.x, 100.0);

    let mut slow = CameraProgram::new().with_initial(Vec3::ZERO, Vec3::ZERO);
    slow.push_verb("ScriptAddMoveTo", &[0.0, 10.0, 2.0, 100.0, 0.0, 0.0])
        .unwrap();
    slow.push_verb("ScriptStart", &[]).unwrap();
    // travel = 20 s: at `until` it is halfway, and it never reaches the target in this window.
    assert_eq!(slow.sample(5.0, &NoAnchors).unwrap().eye.x, 25.0);
    assert_eq!(slow.sample(10.0, &NoAnchors).unwrap().eye.x, 50.0);
}

#[test]
fn a_speed_read_as_a_divisor_fails_the_same_assertion() {
    // NEGATIVE CONTROL (1 of 2): the planted misreading is `travel = duration / speed`.
    let mut path = CameraProgram::new().with_initial(Vec3::ZERO, Vec3::ZERO);
    path.push_verb("ScriptAddMoveTo", &[0.0, 10.0, 2.0, 100.0, 0.0, 0.0])
        .unwrap();
    path.push_verb("ScriptStart", &[]).unwrap();
    let stated = path.sample(10.0, &NoAnchors).unwrap().eye.x;
    assert_eq!(stated, 50.0, "the source's law: half-way at `until`");

    let window = CameraWindow {
        since: 0.0,
        until: 10.0,
    };
    let planted = {
        let travel = window.duration() / 2.0; // speed as a divisor: the planted error
        ((10.0 - window.since) / travel).clamp(0.0, 1.0) as f32
    };
    let planted_x = 100.0 * planted;
    assert_ne!(
        planted_x, stated,
        "a divisor law would have to pass this test to be indistinguishable"
    );
    assert_eq!(planted_x, 100.0);
}

#[test]
fn a_window_read_as_gd_steps_fails_the_same_assertion() {
    // NEGATIVE CONTROL (2 of 2): a cutscene's `TimedActions` keys are GD steps = seconds × 10
    // (`GdsCameraHelper.lua:430`, `:500`), so reading a *program's* window as steps divides every
    // stated second by ten. Equivalently: the same instant sits ten times further along the
    // program. The planted evaluator's answer at 0.3 s must then be the correct evaluator's
    // answer at 3.0 s - and the same assertion must be able to tell them apart.
    let path = program(
        "Camera:ScriptReset()\n\
         Camera:ScriptAddDeploy(0,0.2, 300,100,44, 150,150, 20)\n\
         Camera:ScriptAddMoveTo(0.2,1,1, 100,100,44)\n\
         Camera:ScriptStart()",
    );
    let truth = path.sample(0.3, &NoAnchors).unwrap();
    assert_eq!(truth.eye, Vec3::new(275.0, 100.0, 44.0));

    let planted = path.sample(3.0, &NoAnchors).unwrap();
    assert_ne!(
        planted.eye, truth.eye,
        "a step-based clock would have to agree with the second-based one"
    );
    // And the planted clock is wrong in the way the source says: at 3 s the move is long over.
    assert_eq!(planted.eye, Vec3::new(100.0, 100.0, 44.0));
}

#[test]
fn a_travel_from_an_unstated_origin_is_refused_not_guessed() {
    // The string carries the destination, not where the camera was (`GdsCameraHelper.lua:106`).
    let mut path = CameraProgram::new();
    path.push_verb("ScriptAddMoveTo", &[0.0, 5.0, 1.0, 10.0, 0.0, 0.0])
        .unwrap();
    path.push_verb("ScriptStart", &[]).unwrap();
    let err = path.sample(1.0, &NoAnchors).unwrap_err();
    assert!(err.to_string().contains("with_initial"), "{err}");
    assert_eq!(path.cues().len(), 1, "the cue itself is kept");
}

#[test]
fn a_figure_with_no_known_position_is_refused_not_guessed() {
    let mut path = CameraProgram::new().with_initial(Vec3::ZERO, Vec3::ZERO);
    path.push_verb(
        "ScriptAddMoveToRelative",
        &[0.0, 5.0, 1.0, 4242.0, 0.0, 0.0, 2.0],
    )
    .unwrap();
    path.push_verb("ScriptStart", &[]).unwrap();
    let err = path.sample(1.0, &NoAnchors).unwrap_err();
    assert!(err.to_string().contains("does not guess"), "{err}");
    // A different id is just as unknown: no default figure.
    let err = path.sample(1.0, &|_id: i32| None).unwrap_err();
    assert!(err.to_string().contains("cue 0"), "{err}");
}

#[test]
fn sampling_is_deterministic_bit_for_bit() {
    let path = program(DOC_EXAMPLE).with_initial(Vec3::new(1.5, -2.5, 0.25), Vec3::ZERO);
    let first = path.sample(7.125, &NoAnchors).unwrap();
    for _ in 0..8 {
        let again = path.sample(7.125, &NoAnchors).unwrap();
        assert_eq!(first.eye.to_array(), again.eye.to_array());
        assert_eq!(first.look.to_array(), again.look.to_array());
        assert_eq!(first.time.to_bits(), again.time.to_bits());
    }
    // Sampling does not depend on the order it is asked for.
    let later = path.sample(19.0, &NoAnchors).unwrap();
    let back = path.sample(7.125, &NoAnchors).unwrap();
    assert_eq!(first, back);
    assert_ne!(first, later);
}

#[test]
fn a_window_that_ends_before_it_starts_is_refused() {
    let err = CameraProgram::new()
        .push_verb("ScriptAddDeploy", &[5.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0])
        .unwrap_err();
    assert!(err.to_string().contains("ends (1 s) before"), "{err}");
}

#[test]
fn a_negative_speed_and_a_non_finite_number_are_refused() {
    let err = CameraProgram::new()
        .push_verb("ScriptAddMoveTo", &[0.0, 1.0, -1.0, 0.0, 0.0, 0.0])
        .unwrap_err();
    assert!(err.to_string().contains("negative speed"), "{err}");
    let err = CameraProgram::new()
        .push_verb("ScriptAddMoveTo", &[0.0, f64::NAN, 1.0, 0.0, 0.0, 0.0])
        .unwrap_err();
    assert!(err.to_string().contains("non-finite"), "{err}");
}

#[test]
fn a_cue_count_over_the_bound_is_refused_before_it_grows() {
    let mut path = CameraProgram::new();
    let args = [0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0];
    for index in 0..sf_render::MAX_CUES {
        path.push_verb("ScriptAddDeploy", &args)
            .unwrap_or_else(|e| panic!("cue {index}: {e}"));
    }
    let err = path.push_verb("ScriptAddDeploy", &args).unwrap_err();
    assert!(err.to_string().contains("at most"), "{err}");
}

#[test]
fn the_shipped_p59_program_is_refused_at_its_spline_and_keeps_the_cues_before_it() {
    // The shape of `script/p59/n1363.lua:2-14`: reset, its cuts, the spline, a look-at, start.
    // This copy keeps the first three of that file's nine cuts (the rest are the same verb with
    // later windows) and quotes the one path as shipped.
    let text = "\tCamera:ScriptReset()\n\
         \tCamera:ScriptAddDeploy(0,0.2, 300,100,44, 150,150, 20)\n\
         \tCamera:ScriptAddDeploy(0.2,1, 250,120,44, 150,150, 20)\n\
         \tCamera:ScriptAddDeploy(1,2, 200,200,44, 150,250, 20)\n\
         \tCamera:ScriptAddSpline(10,25,0,\"script\\\\p1\\\\003spline.lua\")\n\
         \tCamera:ScriptAddLookAt(10,25,1, 256, 256, 30)\n\
         \tCamera:ScriptStart()\n";
    let (path, refusal) = push_until_refused(text);
    let refusal = refusal.expect("refused at the spline");
    assert!(refusal.contains("`ScriptAddSpline`"), "{refusal}");
    // Three cuts were parsed before the refusal and are kept: the window [1, 2) is exact.
    assert_eq!(path.cues().len(), 3);
    assert_eq!(
        path.cues()[2].body,
        CueBody::Deploy {
            eye: Vec3::new(200.0, 200.0, 44.0),
            look: Vec3::new(150.0, 250.0, 20.0),
        }
    );
}
