// SPDX-License-Identifier: GPL-3.0-or-later
//! Factions as one model and one creation command (UX-10) and one editor (UX-11).
//!
//! The old Data panel exposed two different copies: a four-table faction copy and a fuller race
//! copy beside the build graph. Both now call [`wizard::create_faction`]. The model reads the
//! effective document (base game data plus the project's overlays), while the wizard writes one
//! undo step and one ordinary overlay set.
//!
//! [`view`] is the Factions rail item: the faction list, the Overview / Roster / Buildings & tech
//! / Economy / Relations / AI & start tabs and the live completeness column.

pub mod ai;
pub mod ai_view;
pub mod artifacts;
pub mod balance;
pub mod economy;
pub mod edits;
pub mod look;
pub mod model;
pub mod relations;
pub mod repair;
pub mod roster;
pub mod rules;
pub mod tech;
pub mod try_map;
pub mod undead_example;
pub mod view;
pub mod wizard;

pub use model::Faction;
// The registry and its severities are the faction editor's own now (UX-14 removed the Data tab's
// Factions panel, which was their last non-test reader outside `faction::`); the tech graph's
// tests and a later AI lane still name them through this re-export.
#[allow(unused_imports)]
pub use rules::{RuleSet, Severity};
pub use view::FactionView;
pub use wizard::{CreateFaction, FactionTemplate};
