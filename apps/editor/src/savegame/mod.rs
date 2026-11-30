// SPDX-License-Identifier: GPL-3.0-or-later
//! The save-game quest editor (M-E5, r53): the player's quest book inside a save.
//!
//! A save is the only place a quest's *progress* lives: the definitions are static data (table
//! 2061 + text 2016) and the state is per player, in the live player database the save carries
//! (`QUEST-01-2`, `SAVE-01-15`). This section opens a save, lists the book as a tree with the
//! game's own titles, lets a quest's state and solved counter be changed, and writes the save to
//! a **new** file — never over the one it read.
//!
//! * [`book`] — the model: find chunk `0x0812` version 2 in the save's `DB.sav`, decode it with
//!   `sf-gamesave`'s codec, edit the rows, and write back through `sf_save::SaveFile`'s
//!   chunk-edit writer, which keeps every other byte. It also holds the tree helpers (a dump name
//!   -> table 2052 platform).
//! * [`rules`] — what a state change does to the other quests (`QUEST-01-4`): the first step
//!   chain, the parents, the solved counter and the following step, as a plan computed before it
//!   is applied.
//! * [`view`] — the egui panel; the entry points are [`show`] and [`open`] (the `savegame:PATH`
//!   script step).
//!
//! Nothing here is invented: the row layout, the states, the running index and the fact that a
//! step is a *child quest row* rather than a field all come from `docs/spec/QUEST-01.md` and
//! `SAVE-01-15`. The scope filter by map or campaign reads the quests a map's scripts name
//! (`campaign::scripts`), because the book stores no map per quest.

#![allow(dead_code)]

pub mod book;
pub mod rules;
pub mod view;

#[allow(unused_imports)]
pub use book::{
    is_human, platform_of_dump, platform_of_map_path, platform_of_stem, row_state, ApplyReport,
    QuestSave, QuestState, WriteReport, UNDO_LIMIT,
};
#[allow(unused_imports)]
pub use rules::{Counter, Edit, Flags, Plan, QuestTree, Why, Write};
#[allow(unused_imports)]
pub use view::{open, show, SaveQuestState, Scope};
