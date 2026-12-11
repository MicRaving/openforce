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

#[path = "building_portrait.rs"]
mod building_portrait;
#[path = "bust_head.rs"]
mod bust_head;
#[path = "charcreate_body_face.rs"]
mod charcreate_body_face;
#[path = "charcreate_capture.rs"]
mod charcreate_capture;
#[path = "freegame_panel.rs"]
mod freegame_panel;
#[path = "hud_capture.rs"]
mod hud_capture;
#[path = "hud_frames.rs"]
mod hud_frames;
#[path = "hud_press.rs"]
mod hud_press;
#[path = "inventory_capture.rs"]
mod inventory_capture;
#[path = "main_menu_capture.rs"]
mod main_menu_capture;
#[path = "minimap_dot_edge.rs"]
mod minimap_dot_edge;
#[path = "options_capture.rs"]
mod options_capture;
#[path = "options_mods.rs"]
mod options_mods;
#[path = "pregame_empty_list.rs"]
mod pregame_empty_list;
#[path = "questbook_capture.rs"]
mod questbook_capture;
#[path = "resource_icons.rs"]
mod resource_icons;
#[path = "save_load_capture.rs"]
mod save_load_capture;
#[path = "spell_mask.rs"]
mod spell_mask;
#[path = "unit_button_sheets.rs"]
mod unit_button_sheets;
#[path = "widescreen_capture.rs"]
mod widescreen_capture;
#[path = "xpbar_clip.rs"]
mod xpbar_clip;
