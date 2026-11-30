// SPDX-License-Identifier: GPL-3.0-or-later
//! The speech language overlay (LANG-01): a line is read from the chosen language's files, and a
//! line that language lacks plays from the install's own recording, logged once.
//! Corpus test: skipped without `SPELLFORCE_CORPUS`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
use std::path::PathBuf;

use sf_audio::CueKind;
use sf_io::vfs::Vfs;
use sf_sound::system::{CueLoader, VfsLoader};

#[test]
fn a_missing_overlay_file_falls_back_to_the_install_language() {
    let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS").map(PathBuf::from) else {
        return;
    };
    let speech = corpus.join("sound").join("speech");
    if !speech.join("adhira001.mp3").is_file() {
        return;
    }
    // The install's mount, and a "German" overlay under target\ that holds one of the two lines.
    let mut base = Vfs::new();
    base.add_directory("", &corpus).expect("mount the corpus");
    let overlay_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("lang_overlay_ger");
    let overlay_speech = overlay_dir.join("sound").join("speech");
    std::fs::create_dir_all(&overlay_speech).expect("overlay folder");
    std::fs::copy(
        speech.join("adhira001.mp3"),
        overlay_speech.join("adhira001.mp3"),
    )
    .expect("copy one line");
    let mut overlay = Vfs::new();
    overlay
        .add_directory("", &overlay_dir)
        .expect("mount the overlay");

    let mut loader = VfsLoader::new(base);
    loader.set_speech_overlay(Some(("ger".to_string(), overlay)));
    loader
        .load(CueKind::Speech, "adhira001")
        .expect("the overlay holds this line");
    loader
        .load(CueKind::Speech, "adhira002")
        .expect("the install's recording plays when the overlay lacks the line");
    loader
        .load(CueKind::Speech, "adhira003")
        .expect("a second miss");
    let choices = loader.speech_choices();
    assert_eq!(
        choices,
        vec![
            "ger adhira001: overlay".to_string(),
            "ger adhira002: install".to_string(),
            "ger adhira003: install".to_string(),
        ]
    );
    // Back to the install language: no overlay, no log lines.
    loader.set_speech_overlay(None);
    loader
        .load(CueKind::Speech, "adhira001")
        .expect("install line");
    assert_eq!(loader.speech_choices().len(), 3);
}
