// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-scriptapi - the Lua to sf-game binding (`docs/PLAN.md` B.5, M-A lane L3).
//!
//! The shipped scripts run unmodified: this crate gives them the engine's globals (names from
//! `sf-script`'s surface tables), builds the state machines they declare, and pumps those
//! machines once per tick after `World::step` (SCRIPT-01-08).

pub mod ai;
pub mod api;
pub mod client;
pub mod conditions;
pub mod consts;
pub mod coverage;
pub mod cutscene;
pub mod dialog;
pub mod engine_consts;
pub mod events;
pub mod faults;
pub mod figures;
pub mod files;
pub mod loader;
pub mod model;
pub mod objects;
pub mod outputs;
pub mod persist;
mod plap;
pub mod pump;
pub mod questmaps;
pub mod quests;
pub mod runtime;
pub mod sfsf;
pub mod vars;

pub use coverage::Coverage;
pub use loader::ScriptApi;
