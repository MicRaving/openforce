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

#[path = "compiled_env.rs"]
mod compiled_env;
#[path = "compiled_stream.rs"]
mod compiled_stream;
#[path = "corpus.rs"]
mod corpus;
#[path = "coverage.rs"]
mod coverage;
#[path = "device_resume.rs"]
mod device_resume;
#[path = "families.rs"]
mod families;
#[path = "offline.rs"]
mod offline;
#[path = "speech_language.rs"]
mod speech_language;
#[path = "tuning.rs"]
mod tuning;
