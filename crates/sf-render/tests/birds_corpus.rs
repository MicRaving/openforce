// SPDX-License-Identifier: GPL-3.0-or-later
//! The cut bird against the install (BIRDS-01): its mesh, rig, skin binding and fly clip load as
//! one skinned model, the clip beats the wings, and a scene with the switch on gains one node per
//! bird of the map's flocks. Skips without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::birds;
use sf_render::live::LiveScene;
use sf_render::Art;
use std::path::PathBuf;

fn art() -> Option<Art> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Art::open(&install, &db).ok()
}

/// BIRDS-01-2/4: the shipped bird is a whole skinned model with a clip of its own, at the size
/// the unit's row gives (creature 527 `Scaling` 1500, clamped by the engine's record scale to
/// 200 %).
#[test]
fn the_shipped_bird_loads_and_beats_its_wings() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    assert!(
        (art.unit_scale(birds::UNIT) - 2.0).abs() < 1e-6,
        "unit 347's scale"
    );
    let mut live = LiveScene::empty();
    let (size, duration) = live
        .bird_model_size(&art)
        .expect("figure_animal_bird with figure_animal_bird_fly");
    eprintln!("bird size {size} m, fly clip {duration} s");
    assert!(
        size > 0.2 && size < 3.0,
        "a bird's size, not a figure's: {size}"
    );
    assert!(duration > 0.1, "the fly clip has length: {duration}");
    let a = live.bird_pose(&art, 0.0).unwrap();
    let b = live.bird_pose(&art, duration * 0.5).unwrap();
    assert_eq!(a.len(), b.len());
    let moved = a
        .iter()
        .zip(&b)
        .map(|(p, q)| {
            let d = [
                p.position[0] - q.position[0],
                p.position[1] - q.position[1],
                p.position[2] - q.position[2],
            ];
            (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt()
        })
        .fold(0.0f32, f32::max);
    eprintln!("the wings move up to {moved} m over half a beat");
    assert!(moved > 0.05, "the clip moves the wings: {moved}");
}

/// BIRDS-01-4: the bird's load asks for its own files only - its one rig and its one clip of all
/// the movies - and every file it asks for is served, so turning the birds on logs no miss (the
/// figure lookup's work/attack/hit/walk/die names are not asked).
#[test]
fn the_birds_load_asks_only_for_its_own_clip() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let mut live = LiveScene::empty();
    assert!(live.bird_model_size(&art).is_some());
    let asked = art.model_files_asked();
    eprintln!("{asked:?}");
    let missed: Vec<&String> = asked.iter().filter(|(_, ok)| !ok).map(|(p, _)| p).collect();
    assert!(
        missed.is_empty(),
        "files asked for and not served: {missed:?}"
    );
    let movies: Vec<&String> = asked
        .iter()
        .map(|(p, _)| p)
        .filter(|p| p.ends_with(".bob"))
        .collect();
    assert_eq!(movies, vec!["animation/figure_animal_bird_fly.bob"]);
    assert!(
        asked.iter().all(|(p, _)| p.contains("figure_animal_bird")),
        "{asked:?}"
    );
}

/// BIRDS-01-8: off, a scene gains nothing; on, one hidden node per bird of the layout, and the
/// frame's transforms show every bird; off again, every bird is hidden.
#[test]
fn a_scene_gains_the_birds_only_when_they_are_on() {
    let Some(art) = art() else {
        eprintln!("skipped: no install");
        return;
    };
    let mut live = LiveScene::empty();
    birds::set_enabled(false);
    assert!(!live.sync_birds(&art, birds::map_seed("000_Greyfell")));
    assert_eq!(live.birds.count(), 0);
    birds::set_enabled(true);
    let nodes_before = live.scene.nodes.len();
    assert!(live.sync_birds(&art, birds::map_seed("000_Greyfell")));
    let expected: usize = live.birds.flocks().iter().map(|f| f.members.len()).sum();
    assert!(expected > 0);
    assert_eq!(live.birds.count(), expected);
    assert_eq!(live.scene.nodes.len(), nodes_before + expected);
    assert_eq!(live.base_transforms.len(), live.scene.nodes.len());
    // A second sync adds nothing.
    assert!(!live.sync_birds(&art, birds::map_seed("000_Greyfell")));
    let mut transforms = live.base_transforms.clone();
    live.bird_transforms(12.5, &mut transforms);
    assert_eq!(birds::last_stats().shown as usize, expected);
    assert!(!live.bird_updates(12.5).is_empty(), "the wings are posed");
    birds::set_enabled(false);
    live.bird_transforms(12.5, &mut transforms);
    assert_eq!(birds::last_stats().shown, 0);
    assert!(live.bird_updates(13.0).is_empty());
}
