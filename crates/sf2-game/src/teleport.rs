// SPDX-License-Identifier: GPL-3.0-or-later
//! The position a figure stood at before a script teleported it (`SF2-WORLD-TELEPORTBACK`):
//! `CutsceneFigureTeleportBack{Tag}` (`CScriptActionTeleport2StoredPosition`) puts the figures
//! carrying the tag back where the last `FigureTeleport` took them from.
//!
//! `src: 0x00A35660 [decomp]` (the teleport's execute) resolves the tag to one living figure,
//! hands its `[x, z]` to `0x00A35580 [decomp]` — a store keyed by the tag string — and then moves
//! every figure carrying the tag (`0x008630D0 [decomp]`). `src: 0x00A34980 [decomp]` (the back
//! action's execute) looks that point up (`0x0043B770`) and moves the tag's figures there when one
//! is stored; a tag that never teleported is left alone. The store is not cleared by the back
//! move: every teleport overwrites it, so two teleports in a row lose the first position (the
//! `CutsceneFigureTeleport{,ToEntity}` family is the only writer, `GdsActionsGoto.lua`).

use std::collections::BTreeMap;

/// The stored pre-teleport positions of a world, by script tag.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StoredPositions {
    points: BTreeMap<String, [f32; 2]>,
}

impl StoredPositions {
    /// The point stored under a tag.
    #[must_use]
    pub fn get(&self, tag: &str) -> Option<[f32; 2]> {
        self.points.get(tag).copied()
    }

    /// Store `at` under a tag, replacing the point a previous teleport left.
    pub fn set(&mut self, tag: &str, at: [f32; 2]) {
        self.points.insert(tag.to_string(), at);
    }

    /// Every stored point, tag first, in tag order.
    pub fn iter(&self) -> impl Iterator<Item = (&str, [f32; 2])> + '_ {
        self.points.iter().map(|(tag, at)| (tag.as_str(), *at))
    }

    /// How many tags have a stored point.
    #[must_use]
    pub fn len(&self) -> usize {
        self.points.len()
    }

    /// Is no point stored?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.points.is_empty()
    }
}

impl crate::world::World {
    /// The point the last `FigureTeleport` of this tag took its figure from, if any.
    #[must_use]
    pub fn stored_position(&self, tag: &str) -> Option<[f32; 2]> {
        self.stored.get(tag)
    }

    /// Remember the point of a figure the script is about to teleport, under its tag string.
    pub fn store_position(&mut self, tag: &str, at: [f32; 2]) {
        self.stored.set(tag, at);
    }

    /// Every stored pre-teleport point, tag first.
    #[must_use]
    pub fn stored_positions(&self) -> &StoredPositions {
        &self.stored
    }
}

// The save format's encodings (`SF2-SAVE-WORLD`).
crate::codec::codec_struct!(StoredPositions { points });

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used)]

    use crate::codec::{Reader, Writer};

    use super::*;

    #[test]
    fn a_teleport_back_store_round_trips_and_keeps_one_point_per_tag() {
        let mut stored = StoredPositions::default();
        stored.set("Bor", [10.0, 20.0]);
        stored.set("Bor", [30.0, 40.0]);
        stored.set("Lya", [-1.5, 2.5]);
        assert_eq!(stored.get("Bor"), Some([30.0, 40.0]));
        assert_eq!(stored.len(), 2);
        let mut writer = Writer::new();
        writer.put(&stored);
        let bytes = writer.finish();
        let mut reader = Reader::new(&bytes);
        let back = <StoredPositions as crate::codec::Codec>::get(&mut reader)
            .expect("the store reads back");
        assert_eq!(back, stored);
        assert_eq!(reader.remaining(), 0);
        assert!(StoredPositions::default().get("Bor").is_none());
        assert!(StoredPositions::default().is_empty());
    }
}
