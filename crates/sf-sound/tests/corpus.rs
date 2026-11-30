// SPDX-License-Identifier: GPL-3.0-or-later
//! Real cues resolved through the corpus and mixed to a buffer, with no device.
//! Skips without `SPELLFORCE_CORPUS` (the unpacked tree).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::time::Duration;

use sf_audio::cues::census_population;
use sf_audio::ScriptFlags;
use sf_io::vfs::Vfs;
use sf_sound::{
    load_stream_library, CueKind, CueSpatial, SoundConfig, SoundSystem, Vec3, VfsLoader,
};

fn corpus_root() -> Option<PathBuf> {
    let env = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    if env.is_none() {
        eprintln!("SKIP corpus: set SPELLFORCE_CORPUS to the unpacked tree");
    }
    env
}

fn mount(root: &std::path::Path) -> Vfs {
    let mut vfs = Vfs::new();
    vfs.add_directory("", root).unwrap();
    vfs
}

#[test]
fn real_sample_cues_resolve_and_mix_deterministically() {
    let Some(root) = corpus_root() else { return };
    let vfs = mount(&root);
    let population = census_population(&vfs);
    let names: Vec<String> = population
        .refs
        .iter()
        .filter(|p| p.kind == CueKind::Sample)
        .map(|p| p.name.clone())
        .take(40)
        .collect();
    assert!(!names.is_empty(), "the corpus lists sample cues");

    let run = || {
        let vfs = mount(&root);
        let library = load_stream_library(&vfs, ScriptFlags::platinum()).unwrap_or_default();
        let mut sys = SoundSystem::offline(
            SoundConfig::default(),
            Box::new(VfsLoader::new(vfs)),
            library,
        )
        .unwrap();
        sys.set_listener_pose(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0))
            .unwrap();
        let mut played = 0;
        for (i, name) in names.iter().enumerate() {
            let pos = Vec3::new(i as f32 - 5.0, 0.0, 4.0);
            let spatial = CueSpatial::new(1.0, 2.0, 60.0).unwrap();
            if sys
                .play_cue_at_with(CueKind::Sample, name, pos, spatial, false)
                .is_ok()
            {
                played += 1;
            }
            if played >= 6 {
                break;
            }
        }
        let mut out = vec![0i16; 2 * 44_100];
        sys.update(Duration::from_millis(16));
        sys.render_i16(&mut out);
        (played, out)
    };
    let (played, a) = run();
    let (_, b) = run();
    assert!(played >= 3, "at least three real cues played: {played}");
    assert_eq!(a, b, "the mix is repeatable");
    assert!(a.iter().any(|s| s.abs() > 100), "the mix is audible");
}

#[test]
fn the_main_menu_music_streams_from_the_real_track_list() {
    let Some(root) = corpus_root() else { return };
    let vfs = mount(&root);
    let Ok(library) = load_stream_library(&vfs, ScriptFlags::platinum()) else {
        eprintln!("SKIP music: no sndtracks.lua in the corpus");
        return;
    };
    let mut sys = SoundSystem::offline(
        SoundConfig::default(),
        Box::new(VfsLoader::new(vfs)),
        library,
    )
    .unwrap();
    sys.update(Duration::from_millis(16));
    assert!(
        sys.current_track().is_some(),
        "the menu picks a MainMenu track"
    );
    let mut out = vec![0.0f32; 2 * 44_100 * 3];
    sys.render(&mut out);
    assert!(out.iter().any(|s| s.abs() > 0.001), "music is audible");
    assert!(out.iter().all(|s| s.abs() <= 1.0));
}

/// The waves of a minute-long fight, counted against the shipped list (owner 11-24, "still very
/// many fight sounds"; SOUND-01-1/-SCREAM).
///
/// The cue's file is the script's own pick: `SndPlayDrw` draws `random(getn(File))` over the
/// expanded list, and the human war cry's list is 5 audible stems followed by 6 `dummy_silence`
/// entries - so only the non-silent share of swings shouts. A rotation through the same list
/// (ours before) is not the script's rule and its share depended on the counter's stride.
#[test]
fn a_minute_of_human_swings_shouts_on_the_lists_share_and_every_hit_is_heard() {
    let Some(root) = corpus_root() else { return };
    let vfs = mount(&root);
    let Ok(script) = vfs.read_virtual("script/drwsound.lua") else {
        eprintln!("SKIP cues: no DrwSound.lua in the corpus");
        return;
    };
    let text = String::from_utf8_lossy(&script).into_owned();
    let table = sf_sound::CueTable::from_script(&text);
    let cry = table
        .get("battle_race_human_attack")
        .expect("the human war cry");
    let silent = cry.files.iter().filter(|f| f.contains("silence")).count();
    assert_eq!(
        (cry.files.len(), silent),
        (11, 6),
        "the shipped list: 5 stems, 6 dummy_silence entries"
    );
    let hit = table
        .get("battle_hit_1hsword")
        .expect("the sword's hit cue");
    assert_eq!(
        hit.files.iter().filter(|f| f.contains("silence")).count(),
        0,
        "a hit is always heard"
    );
    let library = load_stream_library(&vfs, ScriptFlags::platinum()).unwrap_or_default();
    let mut sys = SoundSystem::offline(
        SoundConfig::default(),
        Box::new(VfsLoader::new(mount(&root))),
        library,
    )
    .unwrap();
    sys.set_listener_pose(Vec3::new(0.0, 0.0, 0.0), Vec3::new(0.0, 0.0, 1.0))
        .unwrap();
    // A blow every 13 ticks (COMBAT-01-05's J40 cycle): 46 swings in 60 s **per fighter**, and
    // every swing is a war cry cue and a hit cue (the fight layer queues both,
    // `FightFx::ingest`). A duel is two such fighters.
    let swings = 46;
    let at = Vec3::new(1.0, 0.0, 1.0);
    let mut cries = [0u32; 2];
    let mut hits = [0u32; 2];
    for fighter in 0..2 {
        for _ in 0..swings {
            if sys
                .play_battle(&table, "battle_race_human_attack", at)
                .unwrap()
                .is_some()
            {
                cries[fighter] += 1;
            }
            if sys
                .play_battle(&table, "battle_hit_1hsword", at)
                .unwrap()
                .is_some()
            {
                hits[fighter] += 1;
            }
        }
    }
    // The list's share is 5/11 (0.455); 46 swings give 21 on average. The window is wide on
    // purpose (a random draw, not a fixed count), but a list that never silences (every swing)
    // or a rotation that sticks on the silent tail both fall outside it.
    for (fighter, cries) in cries.iter().enumerate() {
        assert!(
            (8..=33).contains(cries),
            "fighter {fighter}: the war cry plays on the non-silent share of swings: {cries} of {swings}"
        );
        assert!(
            *cries < swings,
            "fighter {fighter}: a silent entry is a swing without a shout"
        );
        assert_eq!(hits[fighter], swings, "every hit plays its weapon's cue");
    }
}
