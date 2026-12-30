// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-face - facial animation data (`docs/spec/FACE-01.md`).
//!
//! The original game's faces never move: a head is one rigid piece on the skeleton's head bone
//! with the mouth and eyes painted into its texture. This crate holds what OpenForce adds to give
//! speaking characters a moving face, computed offline from the player's install:
//!
//! - [`lipsync`]: speech clip -> [`track::LipTrack`] (articulation channels at 50 Hz),
//! - [`track`]: the `.lip` file format,
//! - [`head`]: the head-bone part of a figure mesh,
//! - [`landmarks`]: finding the facial landmarks from a head mesh and its texture,
//! - [`rig`]: the per-head face rig (`.facerig` JSON),
//! - [`shapes`]: the procedural morph targets a rig defines,
//! - [`overlay`]: the texture-space mouth and eyelid overlays,
//! - [`blend`]: the per-frame face pose (speech, blinks),
//! - [`synth`]: the shape driver (track v3 -> the template's ARKit shape weights),
//! - [`convert`], [`library`]: the offline conversion into `<gamedata>/faces` and runtime access,
//! - [`plot`], [`preview`], [`timeline`]: diagnostic pictures.

pub mod align;
pub mod approvals;
pub mod blend;
pub mod convert;
pub mod coverage;
pub mod dsp;
pub mod features;
pub mod g2p;
pub mod head;
pub mod head_asset;
pub mod landmarks;
pub mod library;
pub mod lipsync;
pub mod overlay;
pub mod overrides;
pub mod plot;
pub mod preview;
pub mod refine;
pub mod rig;
pub mod shapes;
pub mod sheet;
pub mod synth;
pub mod texts;
pub mod timeline;
pub mod track;
pub mod v3;
