// SPDX-License-Identifier: GPL-3.0-or-later
//! The spell editor (M-E4, data side; its own rail view since UX-16): the install's spell lines
//! by magic school, the per-level stats of a line (mana, cast and recast time, range, target
//! types, effect power and range, the handler parameters), the effect cue each line shows with a
//! live preview and the link into the Effects editor, and the planned spell event hooks.
//!
//! * [`data`] — the baseline spell inventory (chunks 2002 and 2054) and the decoded names;
//! * [`jobinfo`] — which handler a line's job runs and which row parameters it reads
//!   (SPELL-01-T2);
//! * [`edit`] — reads and writes a spell row's stats through `dbedit::TableDoc`, so every edit is
//!   an overlay value like any other table edit (`data/2002.json`; MODS §3a) and one named
//!   project-History step (`Owner::Spells`);
//! * [`cues`] — the effect library the shipped `object/object_effect_*.lua` scripts build, keyed
//!   by `(record type, line)` (EFFECT-01), and the effect names the register table gives them;
//! * [`hooks`] — the spell event hooks of `docs/spec/EVENTS-01.md`, marked planned;
//! * [`view`] — the section; the one entry point is [`view::show`].
//!
//! The section owns its own document: it loads `GameData.cff` itself (the database editor keeps
//! its own), and exports only the chunks it edits. The panel is read-only for the line table, the
//! cue objects and the hooks; a per-level stat is edited in place and written as an overlay, and
//! the effect cue's register field is written into the mod's copy of the register script.
//!
//! # The rail view (UX-16)
//!
//! `sections::Tab::Spells` shows the editor on its own (`Section::Spells.route`); the Game data
//! tab's **Spells** chip and the older `Spells` navigation word still open the same editor as
//! aliases. The view is a list / detail / inspector workspace in the shared pane look: the lines
//! on the left, one row per level in the centre, and the cue panel on the right with **Preview**
//! (the particle editor's own effect preview over a scratch copy of the cue's object) and **Show
//! in Effects** (which copies the effect into that editor). Every level edit is one project
//! History step named after the line; the editor has no private Undo/Redo row.

// The section's own state is reached through the Data tab's spell state (one document, one Save);
// a few helpers are only called from tests or by the shell's scripted steps.
#![allow(dead_code)]

pub mod cues;
pub mod data;
pub mod edit;
pub mod hooks;
pub mod jobinfo;
pub mod params;
pub mod view;

#[allow(unused_imports)]
pub use view::{show, SpellEditState};
