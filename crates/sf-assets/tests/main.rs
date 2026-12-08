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

#[path = "animation.rs"]
mod animation;
#[path = "animation_corpus.rs"]
mod animation_corpus;
#[path = "bob_order.rs"]
mod bob_order;
#[path = "bor_forest.rs"]
mod bor_forest;
#[path = "figure_clip.rs"]
mod figure_clip;
#[path = "gltf_public.rs"]
mod gltf_public;
#[path = "hrt_pack.rs"]
mod hrt_pack;
#[path = "model_import.rs"]
mod model_import;
#[path = "msb.rs"]
mod msb;
#[path = "msb_corpus.rs"]
mod msb_corpus;
#[path = "packed_layout.rs"]
mod packed_layout;
#[path = "scene_clip.rs"]
mod scene_clip;
