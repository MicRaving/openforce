// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua data writer (M-E3/M-E4, `docs/EDITOR-PLAN.md` §4.3/§4.6): the game's data tables as
//! typed values, a text patch that changes only what the editor changed, and the two places a
//! mod needs one — a new mesh name and a spell line's effect cue.
//!
//! Everything here writes a **mod's own copy** of a shipped Lua file, which shadows the base
//! copy when the mod's loose tree is mounted (`docs/MODS.md` §3a/§4). The rules this module was
//! built to are in `docs/spec/ASSETS-05-IMPORT.md` §9.
//!
//! * [`value`] — the value tree (`nil`, booleans, numbers, byte strings, tables) and the writer
//!   that renders it `return`-able; the reader runs the project's Lua 4.0 runtime.
//! * [`patch`] — byte spans for a table's fields and rows, and the splice that changes one region
//!   and nothing else.
//! * [`sources`] — where the official source text of a table is (the install's
//!   `modding/Original Scripts`), and where the mod's copy goes.
//! * [`mesh`] — a new mesh name in `script/sql_item|head|object|building.lua` (ASSETS-05-8).
//! * [`cue`] — a spell line's `SpellEffect{...}` cue in `object/object_effect_register.lua`
//!   (EFFECT-01-01/-02).

// The shell and the panels call part of this; the rest is reached from tests and the report.
#![allow(dead_code)]

pub mod cue;
pub mod mesh;
pub mod patch;
pub mod sources;
pub mod value;

#[allow(unused_imports)]
pub use value::{Key, Table, Value};
