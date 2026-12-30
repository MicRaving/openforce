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

#[path = "boot_reads.rs"]
mod boot_reads;
#[path = "campaign.rs"]
mod campaign;
#[path = "discovery.rs"]
mod discovery;
#[path = "handover.rs"]
mod handover;
#[path = "included_guard.rs"]
mod included_guard;
#[path = "loadorder.rs"]
mod loadorder;
#[path = "original_export.rs"]
mod original_export;
#[path = "overlay.rs"]
mod overlay;
#[path = "overlay_option.rs"]
mod overlay_option;
#[path = "package_mods.rs"]
mod package_mods;
#[path = "real_mount.rs"]
mod real_mount;
#[path = "real_overhaul_scripts.rs"]
mod real_overhaul_scripts;
#[path = "repo_txn.rs"]
mod repo_txn;
#[path = "restored_wares.rs"]
mod restored_wares;
#[path = "scripts.rs"]
mod scripts;
#[path = "sfsf.rs"]
mod sfsf;
#[path = "tuning.rs"]
mod tuning;
