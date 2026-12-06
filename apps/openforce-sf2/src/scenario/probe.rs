// SPDX-License-Identifier: GPL-3.0-or-later
//! The scenario probe paths: what a `print`, `keep`, `expect` or `wait_until` reads of
//! [`crate::app::Sf2Game::probe`], and how two values compare.
//!
//! The paths are the design's (`target/sf2-effort/sf2appR/DESIGN.md` section 3):
//! `phase`, `map`, `tick`, `paused`, `errors`, `avatar.{x,z,moved,job}`,
//! `world.{figures,entities}`,
//! `render.{figures_drawn,figures_failed,boxes,things_drawn,trees_drawn,water_regions,frames}`,
//! `script.{build_failures,fired,fired_distinct,unknown_classes,unmodelled,cutscene,lines,choices,
//! last_line}` and `camera.{x,z,yaw,distance,step}`, plus the `stats.*` counters the window's own
//! closing report prints. An unknown path is a run failure that names it, never a panic.

use crate::probe::Probe;

use super::script::{Cmp, Value};

/// What a path reads, as a [`Value`].
///
/// # Errors
///
/// A path this harness does not know: the message names it and the known families.
pub fn read(probe: &Probe, path: &str) -> Result<Value, String> {
    let [eye_x, eye_y, eye_z] = probe.camera.eye;
    let [look_x, look_y, look_z] = probe.camera.look;
    let value = match path {
        "phase" => Value::Str(probe.phase.clone()),
        "map" => Value::Str(probe.map.clone()),
        "tick" => Value::Num(probe.tick as f64),
        "paused" => Value::Bool(probe.paused),
        "errors" => Value::Num(probe.errors as f64),
        "avatar.x" => number(probe, |a| a.x)?,
        "avatar.z" => number(probe, |a| a.z)?,
        "avatar.moved" => number(probe, |a| a.moved)?,
        "avatar.job" => match &probe.avatar {
            Some(a) => Value::Str(a.job.clone()),
            None => Value::Null,
        },
        "avatar.present" => Value::Bool(probe.avatar.is_some()),
        "world.figures" => Value::Num(probe.world_figures as f64),
        "world.entities" => Value::Num(probe.world_entities as f64),
        "render.figures_drawn" => Value::Num(probe.render_figures_drawn as f64),
        "render.figures_failed" => Value::Num(probe.render_figures_failed as f64),
        "render.boxes" => Value::Num(probe.render_boxes as f64),
        "render.things_drawn" => Value::Num(probe.render_things_drawn as f64),
        "render.trees_drawn" => Value::Num(probe.render_trees_drawn as f64),
        "render.water_regions" => Value::Num(probe.render_water_regions as f64),
        "render.frames" => Value::Num(probe.render_frames as f64),
        "script.build_failures" => Value::Num(probe.script_build_failures as f64),
        "script.fired" => Value::Num(probe.script_fired as f64),
        "script.fired_distinct" => Value::Num(probe.script_fired_distinct as f64),
        "script.unknown_classes" => Value::Num(probe.script_unknown_classes as f64),
        "script.unmodelled" => Value::Num(probe.script_unmodelled as f64),
        "script.cutscene" => Value::Bool(probe.script_cutscene),
        "script.lines" => Value::Num(probe.script_lines as f64),
        "script.choices" => Value::Num(probe.script_choices as f64),
        "script.last_line" => Value::Str(probe.script_last_line.clone()),
        // The cutscene screen (`SF2-CUT-LETTERBOX`): the bars draw while a scene runs, the
        // status/notice overlay is hidden then, and the subtitle is the line being shown.
        "cutscene.bars" => Value::Bool(probe.cutscene_bars),
        "cutscene.hud" => Value::Bool(probe.cutscene_hud),
        "cutscene.speaker" => Value::Str(probe.cutscene_speaker.clone()),
        "cutscene.text" => Value::Str(probe.cutscene_text.clone()),
        // The camera's target is on the ground: SF2 `(x, z)`. The design lists the second as `y`
        // (the game's own `(x, y, z)` order); both names read the same axis.
        "camera.x" => Value::Num(f64::from(probe.camera.x)),
        "camera.z" | "camera.y" => Value::Num(f64::from(probe.camera.z)),
        "camera.yaw" => Value::Num(f64::from(probe.camera.yaw)),
        "camera.distance" => Value::Num(f64::from(probe.camera.distance)),
        "camera.step" => Value::Num(probe.camera.step as f64),
        "camera.third" => Value::Bool(probe.camera.third),
        // The picture camera: the take's (or still camera's) placement when one draws, the
        // player's rig otherwise (`SF2-CUT-CAMERA`, `SF2-CUT-HANDOVER`).
        "camera.eye.x" => Value::Num(f64::from(eye_x)),
        "camera.eye.y" => Value::Num(f64::from(eye_y)),
        "camera.eye.z" => Value::Num(f64::from(eye_z)),
        "camera.look.x" => Value::Num(f64::from(look_x)),
        "camera.look.y" => Value::Num(f64::from(look_y)),
        "camera.look.z" => Value::Num(f64::from(look_z)),
        "camera.fov" => Value::Num(f64::from(probe.camera.fov)),
        "camera.take" => Value::Str(probe.camera.take.clone()),
        "camera.cutscene" => Value::Bool(probe.camera.cutscene),
        "camera.still" => Value::Bool(probe.camera.still),
        other => {
            return Err(format!(
                "unknown probe path `{other}` (phase, map, tick, paused, errors, avatar.*, \
                 world.*, render.*, script.*, cutscene.*, camera.*)"
            ))
        }
    };
    Ok(value)
}

/// A number an avatar field holds, or `Null` without an avatar.
fn number(
    probe: &Probe,
    field: impl Fn(&crate::probe::AvatarProbe) -> f32,
) -> Result<Value, String> {
    Ok(match &probe.avatar {
        Some(avatar) => Value::Num(f64::from(field(avatar))),
        None => Value::Null,
    })
}

/// `left <cmp> right`. A value that is not there (`Null`) satisfies no comparison, except `!=` and
/// `lacks` against something that is there - a missing value must never pass an `expect`.
#[must_use]
pub fn compare(left: &Value, cmp: Cmp, right: &Value) -> bool {
    if matches!(left, Value::Null) || matches!(right, Value::Null) {
        return matches!(cmp, Cmp::Ne | Cmp::Lacks);
    }
    if let (Some(l), Some(r)) = (numeric(left), numeric(right)) {
        return match cmp {
            Cmp::Eq => (l - r).abs() <= 1e-6 * l.abs().max(r.abs()).max(1.0),
            Cmp::Ne => (l - r).abs() > 1e-6 * l.abs().max(r.abs()).max(1.0),
            Cmp::Lt => l < r,
            Cmp::Le => l <= r,
            Cmp::Gt => l > r,
            Cmp::Ge => l >= r,
            // `contains`/`lacks` on two numbers read the numbers as text.
            Cmp::Contains | Cmp::Lacks => hold(&left.text(), &right.text(), cmp),
        };
    }
    match cmp {
        Cmp::Eq => equal(left, right),
        Cmp::Ne => !equal(left, right),
        Cmp::Contains | Cmp::Lacks => hold(&left.text(), &right.text(), cmp),
        // An order between things that are not numbers: compare their text.
        Cmp::Lt => left.text() < right.text(),
        Cmp::Le => left.text() <= right.text(),
        Cmp::Gt => left.text() > right.text(),
        Cmp::Ge => left.text() >= right.text(),
    }
}

/// Whether `haystack` holds `needle` (`Contains`) or does not (`Lacks`); on any other operator the
/// caller compares numerically or by text.
fn hold(haystack: &str, needle: &str, cmp: Cmp) -> bool {
    let holds = haystack.contains(needle);
    if cmp == Cmp::Lacks {
        !holds
    } else {
        holds
    }
}

/// A value as a number, if it is one.
fn numeric(value: &Value) -> Option<f64> {
    match value {
        Value::Num(v) => Some(*v),
        Value::Bool(true) => Some(1.0),
        Value::Bool(false) => Some(0.0),
        Value::Str(text) => text.trim().parse::<f64>().ok().filter(|v| v.is_finite()),
        Value::Var(_) | Value::Null => None,
    }
}

/// Whole equality: same kind and content, numbers with the same tolerance as [`compare`]'s `==`.
fn equal(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Str(a), Value::Num(b)) | (Value::Num(b), Value::Str(a)) => {
            a.trim().parse::<f64>().is_ok_and(|v| (v - b).abs() <= 1e-6)
        }
        (Value::Num(a), Value::Num(b)) => (a - b).abs() <= 1e-6 * a.abs().max(b.abs()).max(1.0),
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Str(a), Value::Str(b)) => a == b,
        _ => false,
    }
}

/// What a step's probe value is for the log: a whole snapshot as JSON.
#[must_use]
pub fn probe_json(probe: &Probe) -> serde_json::Value {
    let [eye_x, eye_y, eye_z] = probe.camera.eye;
    let [look_x, look_y, look_z] = probe.camera.look;
    let avatar = probe.avatar.as_ref().map(|a| {
        serde_json::json!({
            "x": a.x,
            "z": a.z,
            "job": a.job,
            "moved": a.moved,
        })
    });
    serde_json::json!({
        "phase": probe.phase,
        "map": probe.map,
        "tick": probe.tick,
        "paused": probe.paused,
        "errors": probe.errors,
        "avatar": avatar,
        "world": {
            "figures": probe.world_figures,
            "entities": probe.world_entities,
        },
        "render": {
            "figures_drawn": probe.render_figures_drawn,
            "figures_failed": probe.render_figures_failed,
            "boxes": probe.render_boxes,
            "things_drawn": probe.render_things_drawn,
            "trees_drawn": probe.render_trees_drawn,
            "water_regions": probe.render_water_regions,
            "frames": probe.render_frames,
        },
        "script": {
            "build_failures": probe.script_build_failures,
            "fired": probe.script_fired,
            "fired_distinct": probe.script_fired_distinct,
            "unknown_classes": probe.script_unknown_classes,
            "unmodelled": probe.script_unmodelled,
            "cutscene": probe.script_cutscene,
            "lines": probe.script_lines,
            "choices": probe.script_choices,
            "last_line": probe.script_last_line,
        },
        "cutscene": {
            "bars": probe.cutscene_bars,
            "hud": probe.cutscene_hud,
            "speaker": probe.cutscene_speaker,
            "text": probe.cutscene_text,
        },
        "camera": {
            "x": probe.camera.x,
            "z": probe.camera.z,
            "yaw": probe.camera.yaw,
            "distance": probe.camera.distance,
            "step": probe.camera.step,
            "third": probe.camera.third,
            "eye": {
                "x": eye_x,
                "y": eye_y,
                "z": eye_z,
            },
            "look": {
                "x": look_x,
                "y": look_y,
                "z": look_z,
            },
            "fov": probe.camera.fov,
            "take": probe.camera.take,
            "cutscene": probe.camera.cutscene,
            "still": probe.camera.still,
        },
    })
}

// Tests over a snapshot: every path, the comparisons and the JSON.
#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used)]

    use super::*;

    fn probe() -> Probe {
        Probe {
            phase: "InGame".to_string(),
            map: "maps\\p301_iron_fields.map".to_string(),
            tick: 42,
            paused: true,
            errors: 0,
            world_figures: 175,
            world_entities: 600,
            render_figures_drawn: 170,
            render_figures_failed: 5,
            render_boxes: 300,
            render_things_drawn: 280,
            render_trees_drawn: 2007,
            render_water_regions: 2,
            render_frames: 43,
            script_build_failures: 0,
            script_fired: 494,
            script_fired_distinct: 494,
            script_unknown_classes: 0,
            script_unmodelled: 6,
            script_cutscene: true,
            script_lines: 3,
            script_choices: 0,
            script_last_line: "Bor: [Bor0]".to_string(),
            cutscene_bars: true,
            cutscene_hud: false,
            cutscene_speaker: "Bor".to_string(),
            cutscene_text: "Wohl wahr.".to_string(),
            avatar: Some(crate::probe::AvatarProbe {
                x: 171.311,
                z: 318.192,
                job: "Goto".to_string(),
                moved: 8.0,
            }),
            camera: crate::probe::CameraProbe {
                x: 171.0,
                z: 318.0,
                yaw: 1.25,
                distance: 30.0,
                step: 3,
                third: false,
                eye: [174.554, 20.82, 323.876],
                look: [175.635, 20.392, 326.642],
                fov: 45.84,
                take: "base\\map\\campaign\\p301_iron_fields\\camera\\CS_A_01_Take06.tak"
                    .to_string(),
                cutscene: true,
                still: false,
            },
        }
    }

    fn read_one(path: &str) -> Value {
        read(&probe(), path).unwrap()
    }

    #[test]
    fn every_design_path_reads() {
        for path in [
            "phase",
            "map",
            "tick",
            "paused",
            "errors",
            "avatar.x",
            "avatar.z",
            "avatar.moved",
            "avatar.job",
            "world.figures",
            "world.entities",
            "render.figures_drawn",
            "render.figures_failed",
            "render.boxes",
            "render.things_drawn",
            "render.trees_drawn",
            "render.water_regions",
            "render.frames",
            "script.build_failures",
            "script.fired",
            "script.fired_distinct",
            "script.unknown_classes",
            "script.unmodelled",
            "script.cutscene",
            "script.lines",
            "script.choices",
            "script.last_line",
            "cutscene.bars",
            "cutscene.hud",
            "cutscene.speaker",
            "cutscene.text",
            "camera.x",
            "camera.z",
            "camera.y",
            "camera.yaw",
            "camera.distance",
            "camera.step",
            "camera.third",
            "camera.eye.x",
            "camera.eye.y",
            "camera.eye.z",
            "camera.look.x",
            "camera.look.y",
            "camera.look.z",
            "camera.fov",
            "camera.take",
            "camera.cutscene",
            "camera.still",
        ] {
            assert!(read(&probe(), path).is_ok(), "{path}");
        }
        assert_eq!(read_one("phase"), Value::Str("InGame".to_string()));
        assert_eq!(read_one("tick"), Value::Num(42.0));
        assert_eq!(read_one("paused"), Value::Bool(true));
        assert_eq!(read_one("avatar.job"), Value::Str("Goto".to_string()));
        // The camera's y is the ground's second axis, the probe's z.
        assert_eq!(read_one("camera.y"), read_one("camera.z"));
        // The picture camera is the take's, not the player rig's ground target.
        assert_eq!(read_one("camera.cutscene"), Value::Bool(true));
        assert!(
            matches!(read_one("camera.take"), Value::Str(take) if take.contains("CS_A_01_Take06"))
        );
        assert!(matches!(read_one("camera.eye.x"), Value::Num(v) if (v - 174.554).abs() < 1e-3));
        let err = read(&probe(), "hero.life").unwrap_err();
        assert!(err.contains("hero.life"), "{err}");
    }

    #[test]
    fn a_missing_avatar_reads_null() {
        let mut probe = probe();
        probe.avatar = None;
        for path in ["avatar.x", "avatar.z", "avatar.moved", "avatar.job"] {
            assert_eq!(read(&probe, path).unwrap(), Value::Null, "{path}");
        }
        assert_eq!(read(&probe, "avatar.present").unwrap(), Value::Bool(false));
    }

    #[test]
    fn the_comparisons_hold() {
        let n = |v| Value::Num(v);
        let s = |v: &str| Value::Str(v.to_string());
        assert!(compare(&n(175.0), Cmp::Ge, &n(175.0)));
        assert!(compare(&n(176.0), Cmp::Gt, &n(175.0)));
        assert!(compare(&n(0.0), Cmp::Eq, &n(0.0)));
        assert!(compare(&n(0.0), Cmp::Ne, &n(1.0)));
        assert!(compare(&n(1.5), Cmp::Lt, &n(2.0)));
        assert!(compare(&n(1.5), Cmp::Le, &n(1.5)));
        assert!(compare(&s("P301_Iron_Fields"), Cmp::Contains, &s("Iron")));
        assert!(compare(&s("P301_Iron_Fields"), Cmp::Lacks, &s("Greyfell")));
        assert!(compare(&Value::Bool(false), Cmp::Eq, &Value::Bool(false)));
        assert!(compare(&s("Goto"), Cmp::Eq, &s("Goto")));
        assert!(!compare(&s("Goto"), Cmp::Eq, &s("Idle")));
        assert!(compare(&n(2.0), Cmp::Eq, &s("2")));
        // A missing value passes no comparison but `!=`/`lacks`.
        assert!(!compare(&Value::Null, Cmp::Eq, &n(0.0)));
        assert!(!compare(&Value::Null, Cmp::Ge, &n(0.0)));
        assert!(compare(&Value::Null, Cmp::Ne, &n(0.0)));
        assert!(compare(&Value::Null, Cmp::Lacks, &s("x")));
        // Two numbers compare exactly enough for a measured constant.
        assert!(compare(&n(0.1 + 0.2), Cmp::Eq, &n(0.3)));
    }

    #[test]
    fn the_json_holds_every_family() {
        let json = probe_json(&probe());
        for key in [
            "phase", "map", "tick", "paused", "errors", "avatar", "world",
        ] {
            assert!(json.get(key).is_some(), "{key}");
        }
        for family in ["render", "script", "cutscene", "camera"] {
            assert!(
                json.get(family).and_then(|v| v.as_object()).is_some(),
                "{family}"
            );
        }
        assert_eq!(json.get("tick").and_then(|v| v.as_u64()), Some(42));
        let none = probe_json(&Probe::default());
        assert_eq!(none.get("avatar"), Some(&serde_json::Value::Null));
    }
}
