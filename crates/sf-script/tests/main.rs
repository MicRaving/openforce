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

#[path = "bridge.rs"]
mod bridge;
#[path = "camera_corpus.rs"]
mod camera_corpus;
#[path = "cutscene_cue.rs"]
mod cutscene_cue;
#[path = "host.rs"]
mod host;
#[path = "host_corpus.rs"]
mod host_corpus;
#[path = "instance.rs"]
mod instance;
#[path = "instance_corpus.rs"]
mod instance_corpus;
#[path = "interproc.rs"]
mod interproc;
#[path = "interproc_corpus.rs"]
mod interproc_corpus;
#[path = "member.rs"]
mod member;
#[path = "member_corpus.rs"]
mod member_corpus;
#[path = "observed.rs"]
mod observed;
#[path = "observed_corpus.rs"]
mod observed_corpus;
#[path = "table.rs"]
mod table;
#[path = "table_corpus.rs"]
mod table_corpus;
