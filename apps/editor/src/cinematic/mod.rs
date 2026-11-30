// SPDX-License-Identifier: GPL-3.0-or-later
//! The cinematic editor, first slice (`docs/EDITOR-PLAN.md` §4.8, M-E6).
//!
//! A cutscene is not a data file of its own: it is a `CreateCutScene{…}` table inside a platform
//! script (`docs/spec/CUTSCENE-01.md` CUTSCENE-01-01, `script/GdsCameraHelper.lua`). The table
//! names the scene, its trigger (`BeginConditions`), its begin actions and its `TimedActions`:
//! one keyed entry per step, the key in GD steps (`seconds x 10`, the comment in the shipped
//! scripts says so), each holding the actions that fire together. A step waits
//! `(key - previous key) / 10` seconds after the previous one, and a `WaitForEndOfSpeech` entry
//! additionally waits for the running line to end (`CGdsIsSpeechPlaying`).
//!
//! * [`parse`] — the script scan. It finds every cutscene in a file, its steps and their actions,
//!   and the camera programs the steps name (a global holding a string of `Camera:` calls). Every
//!   record carries the byte range it came from, because an edit patches those bytes and leaves
//!   the rest of the file alone (`docs/MODS.md` §4: a mod shadows the platform script).
//! * [`model`] — the timeline: one track for the camera, one per actor, one for the text and
//!   speech lines, one for the script effects, one for the UI sounds and one for the remaining
//!   script events (flags, quests, spawns). Items sit at their step's time.
//! * [`edit`] — the narrow edits: a step's time, a line's text tag and fallback string, and a
//!   camera program's flight (its spline file and its window). The mod gets a copy of the script
//!   with only those bytes changed, checked with [`sf_lua::check`] first.
//! * [`player`] — the scene view: the cutscene's map drawn through `sf_render` from the engine's own
//!   camera flight at the playhead, the actors as their dressed figures (their clips on the
//!   playhead), the line as a subtitle, a transport, a free-fly camera and "add camera point here"
//!   (CUTSCENE-01-23/-24).
//! * [`audio`] — the line's speech file, played while the transport runs forward at speed 1
//!   (CUTSCENE-01-05).
//! * [`view`] — the egui panel; the one entry point is [`show`].
//!
//! The text of a line is the text table's row behind its tag in the game's language
//! (`campaign::data::CampaignData::tag_text`, DIALOG-01-15); the speech file is the one
//! `sf_audio::speech` resolves for it (CUTSCENE-01-05).

#![allow(dead_code)]

pub mod audio;
mod census;
pub mod edit;
pub mod model;
pub mod palette;
pub mod parse;
pub mod player;
pub mod spline;
pub mod timeline;
pub mod view;
pub mod writer;

#[allow(unused_imports)]
pub use edit::{CinematicEdit, CinematicWrite};
#[allow(unused_imports)]
pub use model::{Item as TimelineItem, Timeline, Track, TrackKind};
#[allow(unused_imports)]
pub use parse::{Arg, Cutscene, Flight, Item as ScriptItem, Program, Step, Value};
#[allow(unused_imports)]
pub use player::{Action as PlayerAction, PlayerState};
#[allow(unused_imports)]
pub use spline::{Edit as SplineEdit, Look as SplineLook, Point as SplinePoint, Spline};
#[allow(unused_imports)]
pub use view::{open_cutscene, open_from_install, show, CinematicState};
