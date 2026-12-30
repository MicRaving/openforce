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

#[path = "aisave_t001.rs"]
mod aisave_t001;
#[path = "campaign_liannon.rs"]
mod campaign_liannon;
#[path = "depositsave_t001.rs"]
mod depositsave_t001;
#[path = "export_f013.rs"]
mod export_f013;
#[path = "formationsave.rs"]
mod formationsave;
#[path = "fresh.rs"]
mod fresh;
#[path = "gate_kinds_every_map.rs"]
mod gate_kinds_every_map;
#[path = "herosave.rs"]
mod herosave;
#[path = "leafshade_gates_o211.rs"]
mod leafshade_gates_o211;
#[path = "lootsave.rs"]
mod lootsave;
#[path = "meatsave.rs"]
mod meatsave;
#[path = "mod_race.rs"]
mod mod_race;
#[path = "modstate.rs"]
mod modstate;
#[path = "objsave_t001.rs"]
mod objsave_t001;
#[path = "platform.rs"]
mod platform;
#[path = "race_byte_r26.rs"]
mod race_byte_r26;
#[path = "retail_dumps_o54.rs"]
mod retail_dumps_o54;
#[path = "retail_fog_t40.rs"]
mod retail_fog_t40;
#[path = "retail_fog_t52.rs"]
mod retail_fog_t52;
#[path = "retail_t60.rs"]
mod retail_t60;
#[path = "retail_units_o24.rs"]
mod retail_units_o24;
#[path = "rts_roundtrip.rs"]
mod rts_roundtrip;
#[path = "rtssave_t001.rs"]
mod rtssave_t001;
#[path = "spellsave.rs"]
mod spellsave;
#[path = "statssave.rs"]
mod statssave;
#[path = "sync_roundtrip.rs"]
mod sync_roundtrip;
#[path = "t001.rs"]
mod t001;
#[path = "tuning_record.rs"]
mod tuning_record;
#[path = "xpsave.rs"]
mod xpsave;
