// SPDX-License-Identifier: GPL-3.0-or-later
//! The mixer and the footstep rule read the tuning file (round 47, `docs/MODS.md` 6).
//!
//! Its own test binary: the installed set is process-wide, so the two states are checked in one
//! test rather than in threads that would overwrite each other's install.

#![allow(clippy::expect_used, clippy::panic)]

use sf_config::Layer;
use std::path::Path;

fn install(text: &str) {
    let resolution =
        sf_config::resolve(&[Layer::of_user(Path::new("tuning.conf"), text.to_string())]);
    assert!(
        resolution.diagnostics.is_empty(),
        "{:?}",
        resolution.diagnostics
    );
    sf_config::install(resolution.config);
}

#[test]
fn the_mixer_takes_the_files_rate_and_cap() {
    install("audio.sample_rate = 22050\naudio.max_voices = 24\naudio.footstep_stride = 2.0\n");
    let config = sf_sound::MixerConfig::default();
    assert_eq!(config.sample_rate, 22_050);
    assert_eq!(config.max_voices, 24);
    // The mixer accepts them (its own bounds are 8000..=384000 and 1..=1024).
    let mixer = sf_sound::Mixer::new(config);
    assert!(mixer.is_ok(), "{mixer:?}");
    assert!((sf_sound::stride() - 2.0).abs() < 1e-6);

    // An out-of-range value is clamped to the mixer's own bounds instead of failing the sound
    // system.
    install("audio.sample_rate = 1\naudio.max_voices = 1\n");
    let clamped = sf_sound::MixerConfig::default();
    assert_eq!(clamped.sample_rate, 8_000);
    assert_eq!(clamped.max_voices, 1);
    assert!(sf_sound::Mixer::new(clamped).is_ok());

    // With nothing installed, every read is the registry default again.
    sf_config::clear();
    let defaults = sf_sound::MixerConfig::default();
    assert_eq!(defaults.sample_rate, 44_100);
    assert_eq!(defaults.max_voices, 64);
    assert!((sf_sound::stride() - 1.25).abs() < 1e-6);
}
