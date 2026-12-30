// SPDX-License-Identifier: GPL-3.0-or-later
//! sf-facefit - the offline face-insert fitter (`docs/spec/FACE-02.md`, G0/G1/G2).
//!
//! The original game's heads have no mouth opening, teeth, tongue or eyeballs: the lips and the
//! eyes are paint. FACE-02 replaces the narrow face area of a head with a high-quality template
//! face whose topology has all of those parts, fitted to the shipped head, and drives it with
//! ARKit-named expression shapes. Everything here is **ours** (the original has no facial
//! animation); no number in this crate comes from the engine.
//!
//! The template is **ICT-FaceKit Light** (USC Institute for Creative Technologies, MIT licence,
//! `https://github.com/ICT-VGL/ICT-FaceKit`). Nothing of it is committed: [`ict`] reads it from a
//! local checkout (`..\external\ICT-FaceKit` by default) and every derived file this crate writes
//! is game-derived data, kept outside the repository.
//!
//! The chain, per head:
//!
//! - [`ict`]: the template, its parts and its linear shape modes,
//! - [`host`]: the shipped head, its texture and FACE-01's rig,
//! - [`surface`]: welded and PN-smoothed surfaces and the closest-point grid,
//! - [`fit`]: frame, scale, position and identity by least squares, then smooth displacement
//!   fields ([`field`]) for the proportions and the rim,
//! - [`transfer`]: the expression shapes carried through the fit's local linear maps,
//! - [`bake`]: the host texture into the template's UV layout,
//! - [`stitch`]: removing the host face under the insert and zipping the rims,
//! - [`cut`]: the head as the game draws it, cut out of its own model (FACE-02-72),
//! - [`insert`]: the assembled insert and its numbers ([`check`]); [`render`]: its picture.
//!
//! This is an offline tool: it may index its own fixed-topology arrays, and it may be slow.

#![allow(clippy::indexing_slicing)] // fixed-topology template arrays; every index is loop-bounded
#![allow(clippy::needless_range_loop)] // dense 3x3/4x4 and spectral loops read better with indices

pub mod bake;
pub mod census;
pub mod check;
pub mod cut;
pub mod decimate;
pub mod export;
pub mod eyepaint;
pub mod features;
pub mod field;
pub mod fit;
pub mod host;
pub mod ict;
pub mod insert;
pub mod lidblend;
pub mod lidpaint;
pub mod lids;
pub mod lipline;
pub mod mouth;
pub mod mouthpaint;
pub mod orc;
pub mod pack;
pub mod pipeline;
pub mod render;
pub mod rigcheck;
pub mod slant;
pub mod solve;
pub mod stitch;
pub mod surface;
pub mod transfer;

pub use sf_face::v3::{self, V3};
