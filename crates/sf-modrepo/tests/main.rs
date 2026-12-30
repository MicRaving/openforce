// SPDX-License-Identifier: GPL-3.0-or-later
// A test file keeps its own `mod common;` shape; each helper file is compiled once per
// including module (round 23's one-binary-per-package layout).
#![allow(clippy::duplicate_mod)]
//! This package's integration tests, as one test binary (round 23, `docs/TESTING.md`).

#[path = "fixture.rs"]
mod fixture;
#[path = "fuzz.rs"]
mod fuzz;
#[path = "install.rs"]
mod install;
#[path = "refresh.rs"]
mod refresh;
