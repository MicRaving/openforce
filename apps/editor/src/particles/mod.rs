// SPDX-License-Identifier: GPL-3.0-or-later
//! The particle editor (M-E4, `docs/EDITOR-PLAN.md` §4.3): an effect object tree edited on its own
//! and played in a small 3-D view.
//!
//! The shipped spell visuals are **data**: `object/object_effect_*.lua` builds effect objects out
//! of particle movies and elements, registered per `(effect type, magic line)` (EFFECT-01-01,
//! EFFECT-01-02). `sf_render::effects` loads them into `EffectLibrary` and evaluates them per
//! frame. This module edits that same structure:
//!
//! * [`doc`] - the document: an effect's objects, its movies and their tracks, copied from a
//!   shipped effect or grown from scratch; the effect's length; the structural comparison the save
//!   round trip proves itself with.
//! * [`lua`] - the writer: the document as a Lua block in the shipped effect scripts' own shape,
//!   appended to the mod's copy of `object/object_effect_tests.lua`, and reloaded through
//!   `EffectLibrary::load` before it is trusted (EFFECT-01-EDITOR-1).
//! * [`graph`] - the track curves: a track's parameter plotted over the effect's clock, its
//!   keyframes dragged, its timing handles moved.
//! * [`tree`], [`params`] - the tree on the left and the selected node's parameters.
//! * [`preview`] - the effect playing offscreen through the renderer's own effect pass, drawn as
//!   an egui texture: play/pause/restart, a point or a stand-in figure, an orbit camera, and
//!   "Frame effect" (the camera moves until the effect's reach fills most of the view).
//! * [`bounds`] - the effect's reach from its own numbers (spawn area, travel, size) and the
//!   camera distance that frames it.
//! * [`history`] - the undo journal: the document before each edit; a drag or a typed name is one
//!   step.
//! * [`mod_effects`] - what the mod itself defines and changes beside the game's.
//! * [`assign`] - the dialog that gives a spell line's cue an effect.
//! * [`state`] - the panel's state, its undo and redo, and its scripted steps (for captures).
//!
//! Only editing happens here. What a record type means and when a spell produces it stays the
//! spell handler's rule (SPELL-01-10); the drawing of an element stays the renderer's
//! (RENDER-01); nothing here writes game data outside the mod folder.
//!
//! Every number in the panels is the engine's: world units for a radius, a translation or a
//! light's reach, seconds for a track's range, `0..=1` for a colour and a scale. The units are in
//! the labels, so a value typed reads as what the game does with it.

#![allow(dead_code)]

pub mod assign;
pub mod bounds;
pub mod doc;
pub mod graph;
pub mod history;
pub mod lua;
pub mod mod_effects;
pub mod params;
pub mod preview;
pub mod state;
pub mod tree;

#[allow(unused_imports)]
pub use state::{show, ParticlesState};
