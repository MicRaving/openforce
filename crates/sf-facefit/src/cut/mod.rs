// SPDX-License-Identifier: GPL-3.0-or-later
//! A head made of its own model (`docs/spec/FACE-02.md` FACE-02-70, FACE-02-72; ours): the
//! converted model's skin is cut finer round the mouth and the eyes and opened along the painted
//! lips and lids, and moves as the fitted face does. At rest it is the model the game draws.
//!
//! `tools/headmesh` is where its rules were found; both read the same lines.

pub mod front;
pub mod gate;
pub mod head;
pub mod lines;
pub mod maths;
pub mod parts;
pub mod skin;

pub use head::{as_primitives, make, make_with, CutOptions, Picture, RefineMode};
pub use lines::{lines_hash, spec, stems, Spec};

#[cfg(test)]
mod tests;
