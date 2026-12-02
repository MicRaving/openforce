// SPDX-License-Identifier: GPL-3.0-or-later
//! The compiled sound scripts (qa-reveal-r48). A retail install ships `script/SndTracks.lua` and
//! `script/SndTrackTransitions.lua` **only inside its paks**, as Lua 4.0 bytecode — the loose
//! `script/` folder carries just `DrwFiles.lua` and `DrwSound.lua`. The stream library must come
//! out of the install exactly as it does from the declarative text (the corpus), and a sound
//! system must be created from the install alone (no corpus): before the fix `load_stream_library`
//! failed on the missing loose file, `start_sound` returned `None`, and the player had no sound.
//!
//! Both tests skip without `SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_audio::ScriptFlags;
use sf_io::vfs::Vfs;
use sf_sound::{load_stream_library, SoundConfig, SoundSystem, VfsLoader};
use std::path::{Path, PathBuf};

fn env_dir(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// The install's own sound scripts: the loose `script/` folder, then its paks — the mount order
/// `Shell::start_sound` uses.
fn install_vfs(install: &Path) -> Option<Vfs> {
    let mut vfs = Vfs::new();
    vfs.add_directory("script", &install.join("script")).ok()?;
    let mut paks: Vec<PathBuf> = std::fs::read_dir(install.join("pak"))
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .collect();
    paks.retain(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")));
    sf_io::pak::sort_mount_order(&mut paks);
    for pak in paks {
        vfs.add_pak("", &pak).ok()?;
    }
    Some(vfs)
}

/// The install's compiled scripts and the corpus's declarative text give the same library, entry
/// by entry (tracks, types, map plains, location regions and the transition table).
#[test]
fn the_compiled_install_scripts_match_the_declarative_text() {
    let (Some(install), Some(corpus)) =
        (env_dir("SPELLFORCE_INSTALL"), env_dir("SPELLFORCE_CORPUS"))
    else {
        eprintln!("skip: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    let install_vfs = install_vfs(&install).expect("the install mounts");
    let compiled = load_stream_library(&install_vfs, ScriptFlags::platinum())
        .expect("the install's compiled scripts load");
    let mut corpus_vfs = Vfs::new();
    corpus_vfs
        .add_directory("", &corpus)
        .expect("the corpus mounts");
    let text =
        load_stream_library(&corpus_vfs, ScriptFlags::platinum()).expect("the corpus text loads");

    // The install alone gives the library (the compiled path), not an empty one ...
    assert!(
        compiled.track_count() > 0,
        "the install's compiled scripts gave no tracks"
    );
    assert!(
        compiled.type_count() > 0,
        "the install's compiled scripts gave no track types"
    );
    // ... and it is exactly the declarative text's library, entry by entry.
    assert_eq!(compiled.track_ids(), text.track_ids(), "track ids");
    for id in compiled.track_ids() {
        assert_eq!(compiled.track(id), text.track(id), "track {id}");
    }
    assert_eq!(compiled.type_names(), text.type_names(), "track-type names");
    for name in compiled.type_names() {
        assert_eq!(
            compiled.track_type(&name),
            text.track_type(&name),
            "track type {name}"
        );
    }
    assert_eq!(compiled.plain_maps(), text.plain_maps(), "map-plain keys");
    for map in compiled.plain_maps() {
        assert_eq!(
            compiled.plain_for(&map),
            text.plain_for(&map),
            "map plain {map}"
        );
    }
    assert_eq!(
        compiled.region_maps(),
        text.region_maps(),
        "location-region keys"
    );
    for map in compiled.region_maps() {
        assert_eq!(
            compiled.regions_for(&map),
            text.regions_for(&map),
            "location region {map}"
        );
    }
    assert_eq!(
        compiled.transitions().len(),
        text.transitions().len(),
        "transition count"
    );
    for (index, (left, right)) in compiled
        .transitions()
        .iter()
        .zip(text.transitions())
        .enumerate()
    {
        assert_eq!(left, right, "transition {index}");
    }
}

/// The music and cutscene-speech threads decode through a fork of the game's loader: what a fork
/// serves is in the original loader's record, which is what the `sound.sources` / `opus_loads`
/// probes read (`audio_opus_r48`).
#[test]
fn a_forked_loaders_loads_are_in_the_record() {
    use sf_audio::CueKind;
    use sf_sound::CueLoader;
    let Some(install) = env_dir("SPELLFORCE_INSTALL") else {
        eprintln!("skip: SPELLFORCE_INSTALL absent");
        return;
    };
    let vfs = install_vfs(&install).expect("the install mounts");
    let library = load_stream_library(&vfs, ScriptFlags::platinum()).expect("the scripts load");
    let first = library.track_ids().into_iter().next().expect("a track");
    let file = library.track(first).expect("the track").file.clone();
    let stem = file.rsplit(['/', '\\']).next().unwrap();
    let stem = stem.rsplit_once('.').map_or(stem, |(s, _)| s);
    let loader = VfsLoader::new(vfs);
    let mut fork = (loader.forker().expect("the loader forks"))();
    fork.load(CueKind::Stream, stem).expect("the track decodes");
    assert_eq!(loader.sources().len(), 1, "{:?}", loader.sources());
    assert!(loader.sources()[0].starts_with("stream:"));
}

/// Bug A's regression: with **no corpus**, a sound system is created from an install whose sound
/// scripts live only in the paks.
#[test]
fn a_sound_system_is_created_from_the_install_alone() {
    let Some(install) = env_dir("SPELLFORCE_INSTALL") else {
        eprintln!("skip: SPELLFORCE_INSTALL absent");
        return;
    };
    let vfs = install_vfs(&install).expect("the install mounts");
    let library = load_stream_library(&vfs, ScriptFlags::platinum())
        .expect("the install's compiled scripts load without a corpus");
    assert!(library.track_count() > 0, "the library is empty");
    // The player's own backend is the device (exercised by the window scenario); what the
    // regression is about is that `start_sound` reaches a SoundSystem at all.
    let system = SoundSystem::offline(
        SoundConfig::default(),
        Box::new(VfsLoader::new(vfs)),
        library,
    );
    if let Err(e) = system {
        panic!("a SoundSystem must be created from the install alone: {e:?}");
    }
}
