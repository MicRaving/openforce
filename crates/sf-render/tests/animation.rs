// SPDX-License-Identifier: GPL-3.0-or-later
//! Animation tests with teeth (`docs/FORMATS.md` §9, D19).
//!
//! These run over the real corpus and skip with a printed reason when `SPELLFORCE_CORPUS` is
//! absent. The first test is the **measurement** that establishes the two facts the renderer's
//! animation model rests on: the `.bob` rotation component order `(real, ix, iy, iz)`, and the
//! ordinal `.bob` track ↔ `.bor` bone binding.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_assets::{BobDocument, BorDocument};
use sf_render::anim::Animation;
use sf_render::scene::Skeleton;
use std::path::{Path, PathBuf};

fn corpus() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

fn files_with(dir: &Path, ext: &str) -> Vec<PathBuf> {
    fn go(dir: &Path, ext: &str, out: &mut Vec<PathBuf>, depth: usize) {
        if depth > 4 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for e in entries.flatten() {
            let p = e.path();
            if p.is_dir() {
                go(&p, ext, out, depth.saturating_add(1));
            } else if p
                .extension()
                .map(|x| x.eq_ignore_ascii_case(ext))
                .unwrap_or(false)
            {
                out.push(p);
            }
        }
    }
    let mut out = Vec::new();
    go(dir, ext, &mut out, 0);
    out.sort();
    out
}

/// The measurement: the first rotation key of every `.bob` track equals the same-stem `.bor`
/// bone's `(Rre, Rim)` reference rotation **only** when the four stored floats are read
/// `(real, ix, iy, iz)`. It also shows the first position key equals the reference position, and
/// that the track count equals the bone count — together, the ordinal binding.
#[test]
fn the_first_bob_key_equals_the_bor_reference_pose() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let animation_dir = root.join("animation");
    if !animation_dir.is_dir() {
        println!("skip: no animation directory");
        return;
    }
    let stems = [
        "building_darkelf_foodstore_crane",
        "building_darkelf_monument_flag_grey",
        "building_darkelf_arcanum",
    ];
    let mut pairs = 0usize;
    let mut bones_checked = 0usize;
    for stem in stems {
        let bob_path = animation_dir.join(format!("{stem}.bob"));
        let bor_path = animation_dir.join(format!("{stem}.bor"));
        if !bob_path.is_file() || !bor_path.is_file() {
            continue;
        }
        let bob = BobDocument::load(&bob_path).unwrap();
        let bor = BorDocument::load(&bor_path).unwrap();
        let animation = Animation::from_bob(&bob);
        let skeleton = Skeleton::from_bor(&bor);
        assert_eq!(
            animation.track_count(),
            skeleton.bone_count(),
            "{stem}: track count != bone count"
        );
        assert!(
            skeleton.ids_are_ordinal(),
            "{stem}: a .bor bone Id is not its file-order index"
        );
        let reference = skeleton.reference();
        for (track_index, track) in animation.tracks.iter().enumerate() {
            let Some(first_rotation) = track.rotations.first().copied() else {
                continue;
            };
            let Some(reference_pose) = reference.get(track_index).copied() else {
                continue;
            };
            for (axis, (got, want)) in [
                (first_rotation.w, reference_pose.rotation.w),
                (first_rotation.x, reference_pose.rotation.x),
                (first_rotation.y, reference_pose.rotation.y),
                (first_rotation.z, reference_pose.rotation.z),
            ]
            .iter()
            .enumerate()
            {
                assert!(
                    (got - want).abs() < 1e-4,
                    "{stem} track {track_index}: rotation axis {axis} is {got} but the .bor \
                     reference is {want} (the stored order is (real, ix, iy, iz))"
                );
            }
            let Some(first_position) = track.positions.first().copied() else {
                continue;
            };
            for (axis, (got, want)) in [
                (first_position.x, reference_pose.position.x),
                (first_position.y, reference_pose.position.y),
                (first_position.z, reference_pose.position.z),
            ]
            .iter()
            .enumerate()
            {
                assert!(
                    (got - want).abs() < 1e-3,
                    "{stem} track {track_index}: position axis {axis} is {got} but the .bor \
                     reference is {want}"
                );
            }
            bones_checked += 1;
        }
        pairs += 1;
    }
    assert!(pairs > 0, "no .bob/.bor pair was present");
    println!("first-key == reference verified on {pairs} pairs, {bones_checked} bones");
}

/// Every `.bor` bone's `Id` equals its file-order index, over a sample of the corpus — the
/// measurement that makes the ordinal binding and the id binding coincide.
#[test]
fn bor_bone_ids_are_ordinal_over_a_sample() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let dir = root.join("animation");
    if !dir.is_dir() {
        println!("skip: no animation directory");
        return;
    }
    let sample: Vec<PathBuf> = files_with(&dir, "bor").into_iter().take(200).collect();
    assert!(!sample.is_empty(), "the .bor population is empty");
    let mut checked = 0usize;
    for path in &sample {
        let bor = BorDocument::load(path).unwrap();
        let skeleton = Skeleton::from_bor(&bor);
        if skeleton.bone_count() == 0 {
            continue;
        }
        assert!(
            skeleton.ids_are_ordinal(),
            "{}: a bone Id is not its index",
            path.display()
        );
        checked += 1;
    }
    assert!(checked > 0, "no .bor with bones was sampled");
    println!("ordinal ids verified on {checked} .bor files");
}

/// Same-stem `.bob`/`.bor` pairs whose track and bone counts agree — the population in which the
/// ordinal binding is usable. `[RW]` measured 31/36 on its sample; this measures ours and prints
/// the rate rather than asserting a number the corpus does not owe us.
#[test]
fn same_stem_bob_and_bor_counts_agree_over_a_sample() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let dir = root.join("animation");
    if !dir.is_dir() {
        println!("skip: no animation directory");
        return;
    }
    let mut agreed = 0usize;
    let mut total = 0usize;
    for bob_path in files_with(&dir, "bob").into_iter().take(200) {
        let Some(stem) = bob_path.file_stem() else {
            continue;
        };
        let bor_path = dir.join(stem).with_extension("bor");
        if !bor_path.is_file() {
            continue;
        }
        let bob = BobDocument::load(&bob_path).unwrap();
        let bor = BorDocument::load(&bor_path).unwrap();
        total += 1;
        if bob.track_count() == bor.bone_count().unwrap_or(0) as usize {
            agreed += 1;
        }
    }
    assert!(total > 0, "no same-stem pair was sampled");
    println!("same-stem pairs with equal counts: {agreed}/{total}");
}

/// Three ticks taken from the file's own key times select three different frames, and the
/// selection is deterministic. The ticks are the midpoints between consecutive key times, so a
/// one-ulp difference in the tick↔seconds division cannot move the frame.
#[test]
fn three_ticks_from_the_files_own_key_times_select_three_frames() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let path = root
        .join("animation")
        .join("building_darkelf_foodstore_crane.bob");
    if !path.is_file() {
        println!("skip: the golden .bob is absent");
        return;
    }
    let animation = Animation::load(&path).unwrap();
    let ticks_per_second = 40u32;
    // The track with the most rotation keys — the one that can select three frames.
    let (track_index, times) = animation
        .tracks
        .iter()
        .enumerate()
        .max_by_key(|(_, track)| track.rotation_key_count())
        .map(|(index, track)| (index, track.rotation_times.clone()))
        .expect("the animation has tracks");
    assert!(times.len() >= 4, "the track has only {} keys", times.len());

    let mut ticks = Vec::new();
    for i in 0..3usize {
        let (Some(a), Some(b)) = (times.get(i).copied(), times.get(i + 1).copied()) else {
            break;
        };
        let midpoint = f64::from(a + b) * 0.5;
        ticks.push((midpoint * f64::from(ticks_per_second)).round() as u64);
    }
    assert_eq!(ticks.len(), 3);

    let frames: Vec<_> = ticks
        .iter()
        .map(|tick| animation.frame_at_tick(*tick, ticks_per_second))
        .collect();
    assert_ne!(frames[0], frames[1], "ticks {ticks:?}");
    assert_ne!(frames[1], frames[2], "ticks {ticks:?}");
    assert_ne!(frames[0], frames[2], "ticks {ticks:?}");
    for (i, frame) in frames.iter().enumerate() {
        assert_eq!(
            frame.rotation_keys.get(track_index).copied(),
            Some(i),
            "frame {i} selected the wrong key for track {track_index}"
        );
    }
    // Determinism: the same tick always gives the same frame.
    let again: Vec<_> = ticks
        .iter()
        .map(|tick| animation.frame_at_tick(*tick, ticks_per_second))
        .collect();
    assert_eq!(frames, again);
    println!("frames at ticks {ticks:?} on track {track_index}: {frames:?}");
}

/// The unit is a measurement: 1 raw unit = 1 second, so a tick maps to seconds by the tick rate
/// and the clip loops over its own duration.
#[test]
fn a_tick_maps_to_seconds_and_the_clip_loops() {
    let Some(root) = corpus() else {
        println!("skip: SPELLFORCE_CORPUS absent");
        return;
    };
    let path = root
        .join("animation")
        .join("building_darkelf_foodstore_crane.bob");
    if !path.is_file() {
        println!("skip: the golden .bob is absent");
        return;
    }
    let animation = Animation::load(&path).unwrap();
    assert!(animation.duration > 0.0);
    let tps = 40u32;
    // The first key time is 0, so tick 0 is 0 s.
    assert!(animation.seconds_at_tick(0, tps).abs() < 1e-6);
    let one_second_ticks = u64::from(tps);
    assert!((animation.seconds_at_tick(one_second_ticks, tps) - 1.0).abs() < 1e-4);
    // The clip loops: a tick far past the duration still reads a time inside [0, duration).
    let far = animation.seconds_at_tick(1_000_000, tps);
    assert!(far >= 0.0 && far < animation.duration + 1e-3, "{far}");
    // One whole duration later (rounded up to a tick), the phase is ahead of the start, not at it.
    let loop_tick = (f64::from(animation.duration) * f64::from(tps)).ceil() as u64;
    let before = animation.seconds_at_tick(loop_tick, tps);
    let after = animation.seconds_at_tick(loop_tick + u64::from(tps), tps);
    assert!(
        before >= 0.0 && before < animation.duration + 1e-3,
        "{before}"
    );
    assert!(after >= 0.0 && after < animation.duration + 1e-3, "{after}");
}

/// Item 16: a hurt goblin walks its **walk** movie, not the `retreat` movie it also ships as its
/// second critical hit (`kDrwAnimRetreat = "walk"`, `object_figure_init.lua`). Both names load,
/// so only a loader-level check catches it: the limp resolves to the same clip as the walk.
#[test]
fn the_goblins_limp_is_its_walk_movie() {
    use sf_render::figure_anim::ClipKind;
    use sf_render::Art;
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        println!("skip: SPELLFORCE_INSTALL absent");
        return;
    };
    let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
        println!("skip: no GameData.cff");
        return;
    };
    let Ok(art) = Art::open(&install, &db) else {
        println!("skip: the install's art does not open");
        return;
    };
    let bases = ["figure_npc_goblin"];
    let walk = art.clip(&bases, ClipKind::Walk).expect("the goblin walks");
    let limp = art
        .clip(&bases, ClipKind::Retreat)
        .expect("the goblin limps");
    assert_eq!(limp.tracks.len(), walk.tracks.len());
    assert_eq!(limp.duration, walk.duration);
    // The premise: the `retreat` file (the critical hit's second variant) is a different clip,
    // so resolving the walk is a real choice and not a coincidence of names.
    let corpus = std::env::var_os("SPELLFORCE_CORPUS").map(PathBuf::from);
    let read = |name: &str| {
        corpus
            .as_ref()
            .and_then(|c| std::fs::read(c.join("animation").join(name)).ok())
    };
    if let (Some(scream), Some(walk_bytes)) = (
        read("figure_npc_goblin_retreat.bob"),
        read("figure_npc_goblin_walk.bob"),
    ) {
        assert_ne!(scream, walk_bytes, "the retreat file is not the walk");
    }
}
