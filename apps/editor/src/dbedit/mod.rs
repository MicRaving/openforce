// SPDX-License-Identifier: GPL-3.0-or-later
//! The database table editor (`docs/EDITOR-PLAN.md` M-E3): one generic editor for every decoded
//! `GameData.cff` table. Units, spells, equipment, buildings and factions are
//! [`presets`] of it, not separate editors.
//!
//! * [`model`] — the baseline database, the edit set over it (per-field rows and row sets),
//!   validation, undo/redo and the diff;
//! * [`overlay`] — the edit set as `data/<chunk id>.json` text overlays, and back;
//! * [`presets`] — which tables the preset tabs show, their list columns and their child tables;
//! * [`buildtree`] — a race's build tree from the building, cost, army-unit and upgrade rows (the
//!   Factions editor's Buildings tab);
//! * [`factions`] — the race-kit reading and validation `crate::faction` builds on;
//! * [`refs`] — which fields hold another table's id (the grid names the target and jumps to it);
//! * [`usedby`] — the same map walked backwards: which rows name one row (the catalogue's
//!   **Used by**);
//! * [`display`] — the human-readable name of every column the details show;
//! * [`details`] — one entity's details: the summary, the loot, the bottom-bar actions and every
//!   other field (the left bar and the catalogue's centre pane);
//! * [`data`] — the Game data tab's state (the one catalogue's chip, selection, bulk editor and
//!   steps) and [`catalogue`] — its panes (one search, kind chips, filters, list, Used by, My
//!   changes, Compare);
//! * [`loot`] — the drop tables (units 2040, objects 2065) as the rule rolls them;
//! * [`icon`] — a row's icon quad and Replace… (a picture of its own in the mod);
//! * [`view`] — the raw tables mode's egui panel; the one entry point is [`view::show`].
//!
//! The section is wired into the shell (`mod dbedit;`, the Game data tab's two modes,
//! [`crate::dbedit::show`]); some helpers are only reached from tests.

#![allow(dead_code)]

pub mod buildtree;
pub mod catalogue;
pub mod data;
pub mod details;
pub mod display;
pub mod factions;
pub mod groups;
pub mod icon;
pub mod loot;
pub mod model;
pub mod overlay;
pub mod presets;
pub mod refs;
pub mod simple;
pub mod usedby;
pub mod view;

#[allow(unused_imports)]
pub use data::{data_tab, Chip, DataState};
#[allow(unused_imports)]
pub use details::entity_details;
pub use view::{show, DbEditState};
