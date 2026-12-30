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

#[path = "bytecode.rs"]
mod bytecode;
#[path = "bytecode50.rs"]
mod bytecode50;
#[path = "call_cost.rs"]
mod call_cost;
#[path = "corpus.rs"]
mod corpus;
#[path = "corpus50.rs"]
mod corpus50;
#[path = "differential55.rs"]
mod differential55;
#[path = "dlc50.rs"]
mod dlc50;
#[path = "gds50.rs"]
mod gds50;
#[path = "lexer.rs"]
mod lexer;
#[path = "lua50.rs"]
mod lua50;
#[path = "lua55.rs"]
mod lua55;
#[path = "semantics.rs"]
mod semantics;
#[path = "stdlib40.rs"]
mod stdlib40;
#[path = "traceback.rs"]
mod traceback;
