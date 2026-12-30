// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign editor, first slice (`docs/EDITOR-PLAN.md` §4.7, M-E5).
//!
//! The campaign is not one file: it is a set of *data rows* and a set of *script facts*
//! (`docs/spec/CAMPAIGN-CHAIN.md`, `CAMPAIGN-01.md`, `DIALOG-01.md`, `QUEST-01.md`).
//!
//! * [`data`] — reads `GameData.cff` once and keeps only what a campaign view needs: the platform
//!   table (2052), the portal table (2053), the quest definitions (2061) and the text table (2016,
//!   by text id and by dialog tag). The database itself is dropped after the extraction, so the
//!   section never holds a second copy of the ~300 MiB database beside the table editor's.
//! * [`chain`] — the chain's map nodes (table 2052's row order, filtered by the campaign folder in
//!   the map path) and its edges: a map's `0x23` portal records, each resolved through table 2053
//!   to the destination platform and arrival cell (`CAMPAIGN-01-01`, `-03`). A map is read on
//!   demand, because reading all 47 campaign maps costs seconds and most views need one. The
//!   tutorial is the campaign's hidden start slot, not a chain node (`PLAY-01-06`).
//! * [`scripts`] — the platform's Lua (`script/p<platform>/`): the quests its scripts name, the
//!   dialogs they declare (`OnBeginDialog`/`OnAnswer`/`Say`/`OfferAnswer`/`Answer`/`EndDialog`),
//!   the reward flags they set and the rewards `GdsQuestRewards.lua` pays for them.
//! * [`edit`] — the edits the format allows, as a mod's text overlays (`docs/MODS.md` §3a): a
//!   dialogue or quest text (a row set on the text chunk, because its key repeats per language),
//!   a map added to the chain (a platform row + a portal row) and a quest definition row (table
//!   2061: a `rows` entry to change or add one, an empty `row_sets` entry to drop one). What the
//!   format does not let an overlay reach — the portal record inside the map — is reported, never
//!   hand-written.
//! * [`view`] — the egui panel; the one entry point is [`show`].
//!
//! Everything here is read-only over `sf-data`, `sf-map`, `sf-mod` and `sf-game`'s table reader.

#![allow(dead_code)]

pub mod chain;
pub mod data;
pub mod dialog;
pub mod edit;
pub mod link;
pub mod manifest;
pub mod progress;
pub mod proof;
pub mod quest;
pub mod quest_view;
pub mod scripts;
pub mod view;

// The shell's entry point (wired into `app.rs`/`sections.rs` by the lead).
#[allow(unused_imports)]
pub use view::{show, CampaignEditState, PickTarget};
