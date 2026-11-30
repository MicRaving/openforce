// SPDX-License-Identifier: GPL-3.0-or-later
//! Camera programs of campaign maps other than Greyfell (CUTSCENE-01-04/-06): Leafshade's
//! lookout goblin, Kathai's opening flights and the Shiel's Tynar scene. Each program must load
//! its shipped spline, start at the spline's first point, hold its end point at the window's
//! end, look at a finite direction and move between the two.
//!
//! The programs are the strings the maps' scripts hand `ExecuteCameraScript`; the script tests
//! `cutscene_campaign` prove those strings reach the client on p4 and p209. Skips without the
//! corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_render::cutscene_camera::CutsceneCamera;
use sf_script::motion_spline;

fn corpus() -> PathBuf {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"))
}

fn program(path: &str, window: f64) -> String {
    format!(
        "Camera:ScriptReset()\nCamera:ScriptAddSpline(0,{window},1,\"{path}\")\nCamera:ScriptStart()"
    )
}

struct Case {
    map: &'static str,
    path: &'static str,
    window: f64,
}

const CASES: [Case; 3] = [
    Case {
        map: "Leafshade (p4)",
        path: r"script\\p4\\n0_CameraLookOutGoblinI.lua",
        window: 12.0,
    },
    Case {
        map: "Kathai (p209)",
        path: r"script\\P209\\n32471_CameraStart2.lua",
        window: 5.0,
    },
    Case {
        map: "The Shiel (p5)",
        path: r"script\\p5\\n1956_CameraTyrnarI.lua",
        window: 20.0,
    },
];

#[test]
fn campaign_camera_programs_start_and_end_on_their_splines() {
    let corpus = corpus();
    if !corpus.is_dir() {
        eprintln!("skipped: no corpus");
        return;
    }
    let read = |path: &str| {
        let unified = path.replace('\\', "/").to_ascii_lowercase();
        std::fs::read_to_string(corpus.join(unified)).ok()
    };
    for case in &CASES {
        let unified = case.path.replace('\\', "/").to_ascii_lowercase();
        let text =
            read(&unified).unwrap_or_else(|| panic!("{}: {unified} not in the corpus", case.map));
        let spline =
            motion_spline::parse(&text).unwrap_or_else(|e| panic!("{}: {unified}: {e}", case.map));
        let points: Vec<[f64; 3]> = spline
            .points()
            .iter()
            .filter_map(|p| p.position())
            .collect();
        assert!(points.len() >= 2, "{}: {unified}", case.map);

        let mut cam = CutsceneCamera::new();
        cam.run_program(&program(case.path, case.window), &read);
        assert!(cam.notes.is_empty(), "{}: {:?}", case.map, cam.notes);
        assert!(cam.active(), "{}: not scripted", case.map);

        let anchors = |_id: i32| Some([100.0, 100.0, 10.0]);
        cam.advance_to(0.1, &anchors);
        let (eye, fwd) = cam.view().expect("a view after the first step");
        let first = points[0];
        let d0 = ((f64::from(eye.x) - first[0]).powi(2)
            + (f64::from(eye.y) - first[1]).powi(2)
            + (f64::from(eye.z) - first[2]).powi(2))
        .sqrt();
        assert!(
            d0 < 1.0,
            "{}: starts {d0:.3} from its first point",
            case.map
        );
        assert!(
            fwd.x.is_finite() && fwd.y.is_finite() && fwd.z.is_finite(),
            "{}: non-finite look",
            case.map
        );
        assert!(
            (fwd.x * fwd.x + fwd.y * fwd.y + fwd.z * fwd.z - 1.0).abs() < 1e-3,
            "{}: the look is not a direction",
            case.map
        );

        let mut moved = 0;
        let mut previous = [f64::from(eye.x), f64::from(eye.y), f64::from(eye.z)];
        let mut previous_look = [f64::from(fwd.x), f64::from(fwd.y), f64::from(fwd.z)];
        for _ in 0..60 {
            cam.advance_to(cam.clock() + 1.0 / 60.0, &anchors);
            if let Some((e, f)) = cam.view() {
                let now = [f64::from(e.x), f64::from(e.y), f64::from(e.z)];
                let look = [f64::from(f.x), f64::from(f.y), f64::from(f.z)];
                // A flight may move the eye or hold it and pan the look (the Bone Temple's
                // intro IV: four identical spline points, the per-point look scripts swing
                // the view across the temple gate).
                let eye_moved = (now[0] - previous[0]).abs()
                    + (now[1] - previous[1]).abs()
                    + (now[2] - previous[2]).abs()
                    > 1e-4;
                let look_moved = (look[0] - previous_look[0]).abs()
                    + (look[1] - previous_look[1]).abs()
                    + (look[2] - previous_look[2]).abs()
                    > 1e-4;
                if eye_moved || look_moved {
                    moved += 1;
                }
                previous = now;
                previous_look = look;
            }
        }
        // The last point is held at the window's end (the flight walks it).
        cam.advance_to(case.window + 1.0, &anchors);
        let (eye, _) = cam.view().expect("the end view");
        let last = *points.last().unwrap();
        let d1 = ((f64::from(eye.x) - last[0]).powi(2)
            + (f64::from(eye.y) - last[1]).powi(2)
            + (f64::from(eye.z) - last[2]).powi(2))
        .sqrt();
        assert!(d1 < 0.5, "{}: ends {d1:.3} from its last point", case.map);
        // A flight whose waypoints are one position (the Bone Temple's intro IV, authored as
        // a "Dummy Kamerafahrt": four identical points) has no arc length to walk, and the
        // engine fires a point's script only when the walk's arc length is *past* the point
        // (motion_spline.rs's per-point firing instant) - so such a flight holds the eye and
        // the look, and the move requirement does not apply to it.
        let polyline: f64 = points
            .windows(2)
            .map(|p| {
                ((p[1][0] - p[0][0]).powi(2)
                    + (p[1][1] - p[0][1]).powi(2)
                    + (p[1][2] - p[0][2]).powi(2))
                .sqrt()
            })
            .sum();
        if polyline > 0.5 {
            assert!(moved > 10, "{}: the flight moved {moved} samples", case.map);
        }
        println!(
            "{}: {unified} {}, first {first:?}, last {last:?}, start error {d0:.3}, end error {d1:.3}",
            case.map,
            case.window
        );
    }
}

const ADDON_CASES: [Case; 4] = [
    Case {
        map: "Bone Temple intro I (p213)",
        path: r"script\P213\n32590_CameraIntroI.lua",
        window: 14.0,
    },
    Case {
        map: "Bone Temple intro IV (p213)",
        path: r"script\P213\n32590_CameraIntroIV.lua",
        window: 14.0,
    },
    Case {
        map: "Bone Temple extro I (p213)",
        path: r"script\P213\n32592_CameraExtroI.lua",
        window: 30.0,
    },
    Case {
        map: "Mirraw Thur prison I (p101)",
        path: r"script\P101\n5536_CameraGefaengnisI.lua",
        window: 110.0,
    },
];

/// The add-on maps' own camera programs (CUTSCENE-01-13's add-on half): the Bone Temple's
/// intro and extro flights and Mirraw Thur's prison flight. The programs are the same
/// `ScriptAddSpline` file references the first campaign's cutscenes send - the add-on maps'
/// spline files are the composite `MotionSpline_*` chunks (Mirraw Thur's prison flight alone
/// runs 110 s) - so the same start/end/move holds must pass on them.
#[test]
fn addon_camera_programs_start_and_end_on_their_splines() {
    let corpus = corpus();
    if !corpus.is_dir() {
        eprintln!("skipped: no corpus");
        return;
    }
    let read = |path: &str| {
        let unified = path.replace('\\', "/").to_ascii_lowercase();
        std::fs::read_to_string(corpus.join(unified)).ok()
    };
    for case in &ADDON_CASES {
        let unified = case.path.replace('\\', "/").to_ascii_lowercase();
        let text =
            read(&unified).unwrap_or_else(|| panic!("{}: {unified} not in the corpus", case.map));
        let spline =
            motion_spline::parse(&text).unwrap_or_else(|e| panic!("{}: {unified}: {e}", case.map));
        let points: Vec<[f64; 3]> = spline
            .points()
            .iter()
            .filter_map(|p| p.position())
            .collect();
        assert!(points.len() >= 2, "{}: {unified}", case.map);

        let mut cam = CutsceneCamera::new();
        cam.run_program(&program(case.path, case.window), &read);
        assert!(cam.notes.is_empty(), "{}: {:?}", case.map, cam.notes);
        assert!(cam.active(), "{}: not scripted", case.map);

        let anchors = |_id: i32| Some([100.0, 100.0, 10.0]);
        cam.advance_to(0.1, &anchors);
        let (eye, fwd) = cam.view().expect("a view after the first step");
        let first = points[0];
        let d0 = ((f64::from(eye.x) - first[0]).powi(2)
            + (f64::from(eye.y) - first[1]).powi(2)
            + (f64::from(eye.z) - first[2]).powi(2))
        .sqrt();
        assert!(
            d0 < 1.0,
            "{}: starts {d0:.3} from its first point",
            case.map
        );
        assert!(
            fwd.x.is_finite() && fwd.y.is_finite() && fwd.z.is_finite(),
            "{}: non-finite look",
            case.map
        );

        let mut moved = 0;
        let mut previous = [f64::from(eye.x), f64::from(eye.y), f64::from(eye.z)];
        let mut previous_look = [f64::from(fwd.x), f64::from(fwd.y), f64::from(fwd.z)];
        for _ in 0..60 {
            cam.advance_to(cam.clock() + 1.0 / 60.0, &anchors);
            if let Some((e, f)) = cam.view() {
                let now = [f64::from(e.x), f64::from(e.y), f64::from(e.z)];
                let look = [f64::from(f.x), f64::from(f.y), f64::from(f.z)];
                let eye_moved = (now[0] - previous[0]).abs()
                    + (now[1] - previous[1]).abs()
                    + (now[2] - previous[2]).abs()
                    > 1e-4;
                let look_moved = (look[0] - previous_look[0]).abs()
                    + (look[1] - previous_look[1]).abs()
                    + (look[2] - previous_look[2]).abs()
                    > 1e-4;
                if eye_moved || look_moved {
                    moved += 1;
                }
                previous = now;
                previous_look = look;
            }
        }
        // The last point is held at the window's end (the flight walks it).
        cam.advance_to(case.window + 1.0, &anchors);
        let (eye, _) = cam.view().expect("the end view");
        let last = *points.last().unwrap();
        let d1 = ((f64::from(eye.x) - last[0]).powi(2)
            + (f64::from(eye.y) - last[1]).powi(2)
            + (f64::from(eye.z) - last[2]).powi(2))
        .sqrt();
        assert!(d1 < 0.5, "{}: ends {d1:.3} from its last point", case.map);
        // A flight whose waypoints are one position (the Bone Temple's intro IV, authored as
        // a "Dummy Kamerafahrt": four identical points) has no arc length to walk, and the
        // engine fires a point's script only when the walk's arc length is *past* the point
        // (motion_spline.rs's per-point firing instant) - so such a flight holds the eye and
        // the look, and the move requirement does not apply to it.
        let polyline: f64 = points
            .windows(2)
            .map(|p| {
                ((p[1][0] - p[0][0]).powi(2)
                    + (p[1][1] - p[0][1]).powi(2)
                    + (p[1][2] - p[0][2]).powi(2))
                .sqrt()
            })
            .sum();
        if polyline > 0.5 {
            assert!(moved > 10, "{}: the flight moved {moved} samples", case.map);
        }
        println!(
            "{}: {unified} {}, first {first:?}, last {last:?}, start error {d0:.3}, end error {d1:.3}",
            case.map,
            case.window
        );
    }
}
