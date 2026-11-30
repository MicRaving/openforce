// SPDX-License-Identifier: GPL-3.0-or-later
// A test file keeps its own `mod common;` (nothing inside a test file changed), so one helper file
// is compiled once per including module - the work the per-file binaries did before, and clippy's
// `duplicate_mod` names exactly that deliberate shape.
#![allow(clippy::duplicate_mod)]
//! This package's integration tests, as one test binary (round 23, `docs/TESTING.md`).
//!
//! Cargo links one binary per top-level `tests/*.rs` file, and every one of them links the
//! package's whole dependency graph. Each file below is a module of this one target, so its
//! tests are named `<file stem>::<name>` and nothing inside the file changes. `autotests =
//! false` and the `[[test]]` targets are in `Cargo.toml`.
//!
//! Regenerate with `python tools/consolidate_tests.py`; `cargo xtask ci` fails when a
//! `tests/*.rs` file is neither declared here nor its own `[[test]]` target.

#[path = "adts_decode.rs"]
mod adts_decode;
#[path = "census.rs"]
mod census;
#[path = "cue_census.rs"]
mod cue_census;
#[path = "cues.rs"]
mod cues;
#[path = "mpeg_framing.rs"]
mod mpeg_framing;
#[path = "ogg_vorbis.rs"]
mod ogg_vorbis;
#[path = "playback.rs"]
mod playback;
#[path = "spatial.rs"]
mod spatial;
#[path = "speech.rs"]
mod speech;
#[path = "stream.rs"]
mod stream;
#[path = "synth.rs"]
mod synth;
#[path = "vanilla_install.rs"]
mod vanilla_install;
#[path = "wav_tags.rs"]
mod wav_tags;
