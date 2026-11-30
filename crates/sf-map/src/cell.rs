// SPDX-License-Identifier: GPL-3.0-or-later
//! The packed map cell — the leading word pair of the `0x0B`/`0x23` records.
//!
//! `[RW]` decoded the `0x0C` record as `{cellX, cellY, owner}` and the `0x0B`/`0x23` leading
//! pair as a *packed* map cell. The exact bit split is **not** independently verified by this
//! crate — the pair is stored verbatim and the two half-word accessors are the plainest
//! reading (x = low, y = high), labelled so no caller mistakes it for a verified split.

use serde::{Deserialize, Serialize};

/// A packed cell as stored in the file (both halves preserved).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct PackedCell {
    stored: u32,
}

impl PackedCell {
    /// From the on-disk `u32`.
    pub fn from_u32(v: u32) -> Self {
        Self { stored: v }
    }

    /// The stored word, verbatim.
    pub fn stored(&self) -> u32 {
        self.stored
    }

    /// Low half (x under the plainest reading — see the module note).
    pub fn x(&self) -> u16 {
        (self.stored & 0xffff) as u16
    }

    /// High half (y under the plainest reading — see the module note).
    pub fn y(&self) -> u16 {
        ((self.stored >> 16) & 0xffff) as u16
    }
}
