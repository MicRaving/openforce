// SPDX-License-Identifier: GPL-3.0-or-later
//! Face rigs: the JSON round trip, the shapes' geometry on a hand-made rig, and the landmark
//! finder on shipped heads (skipped without `SPELLFORCE_CORPUS`).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use sf_assets::{BorDocument, BsiDocument, MsbDocument};
use sf_face::blend::{blink_at, pose};
use sf_face::head::HeadMesh;
use sf_face::landmarks::find_rig;
use sf_face::preview::Texture;
use sf_face::rig::{FaceFrame, FaceRig, Landmark, Landmarks, Tuning, RIG_VERSION};
use sf_face::shapes::{displacement, BakedShapes, Shape};
use std::path::PathBuf;

fn lm(p: [f32; 3]) -> Landmark {
    Landmark {
        pos: p,
        uv: None,
        confidence: 1.0,
    }
}

/// A rig for a head at the origin, face toward -y, 0.16 wide.
fn hand_rig() -> FaceRig {
    FaceRig {
        version: RIG_VERSION,
        mesh: "test".into(),
        source_hash: 1,
        face_submesh: 0,
        face_texture: None,
        frame: FaceFrame {
            right: [1.0, 0.0, 0.0],
            up: [0.0, 0.0, 1.0],
            forward: [0.0, -1.0, 0.0],
        },
        head_width: 0.16,
        landmarks: Landmarks {
            nose_tip: lm([0.0, -0.10, 0.02]),
            chin: lm([0.0, -0.08, -0.07]),
            mouth_centre: lm([0.0, -0.085, -0.02]),
            mouth_left: lm([0.025, -0.08, -0.02]),
            mouth_right: lm([-0.025, -0.08, -0.02]),
            upper_lip: lm([0.0, -0.088, -0.014]),
            lower_lip: lm([0.0, -0.088, -0.026]),
            eye_left: lm([0.03, -0.07, 0.06]),
            eye_right: lm([-0.03, -0.07, 0.06]),
            jaw_pivot: lm([0.0, -0.01, 0.03]),
        },
        overlays: None,
        tuning: Tuning::default(),
        finder_version: 1,
    }
}

#[test]
fn a_rig_round_trips_through_json_and_refuses_bad_ones() {
    let rig = hand_rig();
    let back = FaceRig::from_json(&rig.to_json().unwrap()).unwrap();
    assert_eq!(back, rig);
    let mut other = rig.clone();
    other.version = 99;
    assert!(FaceRig::from_json(&other.to_json().unwrap()).is_err());
    assert!(FaceRig::from_json("{").is_err());
    let mut nan = rig;
    nan.head_width = -1.0;
    assert!(FaceRig::from_json(&nan.to_json().unwrap()).is_err());
}

#[test]
fn the_jaw_drops_the_chin_and_leaves_the_upper_face_and_the_back_alone() {
    let rig = hand_rig();
    let chin = displacement(&rig, Shape::JawOpen, [0.0, -0.08, -0.07]);
    assert!(chin[2] < -0.005, "chin moves down: {chin:?}");
    assert!(chin[1] > 0.0, "and back: {chin:?}");
    for p in [[0.0, -0.10, 0.02], [0.03, -0.07, 0.06], [0.0, 0.08, -0.05]] {
        let d = displacement(&rig, Shape::JawOpen, p);
        assert!(d.iter().all(|v| v.abs() < 1e-6), "{p:?} moved {d:?}");
    }
    // Wide pulls the corners apart, round pulls them in.
    let left = [0.025, -0.08, -0.02];
    assert!(displacement(&rig, Shape::LipWide, left)[0] > 0.0);
    assert!(displacement(&rig, Shape::LipRound, left)[0] < 0.0);
    // Brows go up above the eyes only.
    assert!(displacement(&rig, Shape::BrowUp, [0.03, -0.075, 0.078])[2] > 0.0);
    assert_eq!(
        displacement(&rig, Shape::BrowUp, [0.0, -0.085, -0.02])[2],
        0.0
    );
}

#[test]
fn baked_shapes_apply_linearly() {
    let rig = hand_rig();
    let positions = vec![[0.0, -0.08, -0.07], [0.0, 0.08, 0.0], [0.025, -0.08, -0.02]];
    let baked = BakedShapes::bake(&rig, &positions, None);
    assert_eq!(baked.targets.len(), Shape::ALL.len());
    let mut w = [0.0f32; 6];
    w[Shape::JawOpen as usize] = 0.5;
    let half = baked.apply(&positions, &w);
    w[Shape::JawOpen as usize] = 1.0;
    let full = baked.apply(&positions, &w);
    let d_half = half[0][2] - positions[0][2];
    let d_full = full[0][2] - positions[0][2];
    assert!((d_full - 2.0 * d_half).abs() < 1e-6);
    assert_eq!(full[1], positions[1]);
}

#[test]
fn blinks_are_brief_deterministic_and_regular() {
    let a: Vec<f32> = (0..4000).map(|i| blink_at(i as f32 * 0.01, 7)).collect();
    let b: Vec<f32> = (0..4000).map(|i| blink_at(i as f32 * 0.01, 7)).collect();
    assert_eq!(a, b);
    let closed = a.iter().filter(|&&v| v > 0.5).count();
    // 40 s: ten slots, each blink above half closure for half its 0.16 s (8 frames), some double.
    assert!((70..=130).contains(&closed), "{closed} frames closed");
    assert!(a.iter().all(|v| (0.0..=1.0).contains(v)));
    let silent = pose(None, 1.0, 7, 1.0);
    assert_eq!(silent.shapes, [0.0; 6]);
}

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS").map(PathBuf::from)
}

/// The finder on shipped heads: the landmarks lie in face order (eyes above the nose, the lip
/// line between nose and chin, mouth corners either side), and the jaw moves only the lower face.
#[test]
fn the_finder_places_landmarks_in_face_order_on_shipped_heads() {
    let Some(root) = corpus() else {
        eprintln!("SPELLFORCE_CORPUS not set; skipped");
        return;
    };
    for stem in [
        "figure_hero_male_head_bald",
        "figure_hero_female_head_redhair",
        "figure_boss_rohen",
        "figure_npc_darkelf_bard",
    ] {
        let b20 = root.join("skinning").join("b20");
        let Ok(msb_bytes) = std::fs::read(b20.join(format!("{stem}.msb"))) else {
            eprintln!("{stem} missing; skipped");
            continue;
        };
        let msb = MsbDocument::parse(&msb_bytes).unwrap();
        let bsi = BsiDocument::load(&b20.join(format!("{stem}.bsi"))).unwrap();
        let bor = BorDocument::load(&root.join("animation").join(format!("{stem}.bor"))).unwrap();
        let head = HeadMesh::extract(&msb, &bsi, &bor);
        let tex = head.face_texture.as_ref().and_then(|n| {
            let bytes = std::fs::read(root.join("texture").join(format!("{n}.dds"))).ok()?;
            sf_image::decode_dds(&bytes).ok()
        });
        let t = tex.as_ref().map(|d| Texture {
            width: d.width,
            height: d.height,
            rgba: &d.pixels,
        });
        let rig = find_rig(stem, 0, &head, t.as_ref()).unwrap();
        let l = &rig.landmarks;
        let z = |m: &Landmark| m.pos[2];
        assert!(z(&l.eye_left) > z(&l.nose_tip), "{stem}: eyes above nose");
        assert!(
            (z(&l.eye_left) - z(&l.eye_right)).abs() < 0.01,
            "{stem}: eyes level"
        );
        assert!(
            l.eye_left.pos[0] > 0.0 && l.eye_right.pos[0] < 0.0,
            "{stem}: eye sides"
        );
        assert!(
            z(&l.nose_tip) > z(&l.mouth_centre),
            "{stem}: mouth below nose"
        );
        assert!(z(&l.mouth_centre) > z(&l.chin), "{stem}: chin below mouth");
        assert!(
            l.mouth_left.pos[0] > l.mouth_right.pos[0],
            "{stem}: corners"
        );
        assert!(rig.overlays.is_some(), "{stem}: overlays");
        // The lip line sits in the lower half of nose -> chin's upper two thirds.
        let frac = (z(&l.nose_tip) - z(&l.mouth_centre)) / (z(&l.nose_tip) - z(&l.chin));
        assert!((0.2..0.8).contains(&frac), "{stem}: lip line at {frac}");
        let baked = BakedShapes::bake(&rig, &head.positions, Some(&head.head_weight));
        let jaw = &baked.targets[Shape::JawOpen as usize];
        assert!(!jaw.is_empty(), "{stem}: jaw moves something");
        for &(i, _) in jaw {
            let p = head.positions[i as usize];
            assert!(
                p[2] < z(&l.mouth_centre) + 0.02,
                "{stem}: jaw moved a vertex above the mouth"
            );
        }
    }
}
