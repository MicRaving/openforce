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

#[path = "audio.rs"]
mod audio;
#[path = "cli.rs"]
mod cli;
#[path = "fronts.rs"]
mod fronts;
#[path = "mods.rs"]
mod mods;
#[path = "mods_repo.rs"]
mod mods_repo;
#[path = "parity_perf.rs"]
mod parity_perf;
#[path = "render.rs"]
mod render;
#[path = "ui_hud.rs"]
mod ui_hud;
#[path = "ui_panel.rs"]
mod ui_panel;
#[path = "video_cue.rs"]
mod video_cue;
#[path = "video_play.rs"]
mod video_play;
#[path = "video_present.rs"]
mod video_present;
#[path = "video_totals.rs"]
mod video_totals;
#[path = "video_transcode.rs"]
mod video_transcode;
#[path = "walk_greyfell.rs"]
mod walk_greyfell;
