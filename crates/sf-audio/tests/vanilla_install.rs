// SPDX-License-Identifier: GPL-3.0-or-later
//! A vanilla install without any conversion plays every shipped `.wav`/`.mp3` (audio-r59 item 1).
//!
//! The install's own archives are mounted and nothing else - no `gamedata/audio` folder, so no
//! `.opus` twin exists for any cue. Resolution must fall back to the original file, and the
//! original must decode. Samples are spread over the four families the player hears: music,
//! speech, UI sounds, ambience/effects. Skips when the install is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_audio::cues::{load_cue_mounted, resolve_cue, BattleSounds, CueKind};
use sf_io::vfs::Vfs;

fn install_root() -> Option<PathBuf> {
    let env = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    if env.is_some() {
        return env;
    }
    let known = std::path::Path::new(r"D:\spellforce_reconstruction\game_data\gamefiles_shard");
    known.is_dir().then(|| known.to_path_buf())
}

/// Keys under `dir` ending in `ext`, every `step`-th, at most `max`.
fn pick(
    keys: &[&str],
    dir: &str,
    pred: impl Fn(&str) -> bool,
    step: usize,
    max: usize,
) -> Vec<String> {
    keys.iter()
        .filter(|k| k.starts_with(dir) && pred(k))
        .step_by(step.max(1))
        .take(max)
        .map(|k| (*k).to_string())
        .collect()
}

#[test]
fn every_sampled_original_resolves_without_a_twin_and_decodes() {
    let Some(install) = install_root() else {
        println!("skip: install absent");
        return;
    };
    assert!(
        !install.join("gamedata").join("audio").exists(),
        "the install under test must have no converted audio folder"
    );
    let mut vfs = Vfs::new();
    vfs.scan_root("", &install).expect("mount the install");
    let keys = vfs.keys();
    let battle = BattleSounds::from_mount(&vfs);

    // (family, kind, keys): the cue name is the file stem (speech: the file name).
    let music = pick(
        &keys,
        "sound/",
        |k| k.matches('/').count() == 1 && k.ends_with(".mp3") && !k.contains("/atmo_"),
        1,
        60,
    );
    let speech = pick(
        &keys,
        "sound/speech/",
        |k| k.matches('/').count() == 2 && k.ends_with(".mp3"),
        97,
        60,
    );
    let ui = pick(
        &keys,
        "sound/",
        |k| k.matches('/').count() == 1 && k.contains("/ui_") && k.ends_with(".wav"),
        1,
        60,
    );
    let ambience = pick(
        &keys,
        "sound/",
        |k| k.matches('/').count() == 1 && k.contains("/atmo_") && k.ends_with(".wav"),
        1,
        60,
    );
    println!(
        "sampled: music {} speech {} ui {} ambience {}",
        music.len(),
        speech.len(),
        ui.len(),
        ambience.len()
    );
    assert!(!music.is_empty() && !speech.is_empty() && !ui.is_empty() && !ambience.is_empty());

    let mut decoded = 0usize;
    for (kind, list) in [
        (CueKind::Stream, &music),
        (CueKind::Speech, &speech),
        (CueKind::Ui, &ui),
        (CueKind::Environment, &ambience),
    ] {
        for key in list {
            let file = key.rsplit('/').next().unwrap();
            let name = if matches!(kind, CueKind::Ui) {
                file.to_string()
            } else {
                file.rsplit_once('.').map_or(file, |(s, _)| s).to_string()
            };
            let resolved = resolve_cue(&vfs, kind, &name, &battle)
                .unwrap_or_else(|e| panic!("{} {name}: {e}", kind.label()));
            assert!(
                resolved.virtual_path.ends_with(".mp3") || resolved.virtual_path.ends_with(".wav"),
                "no twin exists, so the original serves {name}: {}",
                resolved.virtual_path
            );
            let audio = load_cue_mounted(&vfs, kind, &name, &battle)
                .unwrap_or_else(|e| panic!("{} {name} does not decode: {e}", kind.label()));
            assert!(audio.frames > 0, "{name} decoded to silence-length 0");
            decoded += 1;
        }
    }
    println!("decoded {decoded} originals with no gamedata/audio folder");
}
