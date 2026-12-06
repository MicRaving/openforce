// SPDX-License-Identifier: GPL-3.0-or-later
//! The players' per-unit kill counters (`PlayerNPCKillCountIncrease`,
//! `PlayerRTSKillCountIncrease`): `SF2-SCRIPT-CMD-KILLCOUNT`.
//!
//! The engine keeps these counters inside the same purse object the money lives in
//! (`entity + 0x168`): a tree of statistic rows, one per unit, each holding the count at `+0x1a`
//! and its maximum at `+0x18` (unsigned 16-bit words, `src: 0x007CAA20 [decomp]`). A call walks
//! the rows, finds the one whose unit the argument names, and
//!
//! - does nothing when the row is already at its maximum (`count < max` is the guard),
//! - else adds **one** to the count and tells the purse's observers (`0x007C9D30` with the event
//!   table `0x007C87F0`) what was counted - that notification is what a quest's kill condition
//!   listens to.
//!
//! Execute `0x00A20EF0 [decomp]` hands the action's player string and its unit id to
//! `0x00863D10 [decomp]`, which resolves the player and repeats the increment for every player
//! entity of kind 7 (player) or `0xB` (clan) the name reaches. The action's third constructor
//! argument is the NPC/RTS constant (`ktUnitTypeNpcConstant` 1, `ktUnitTypeRtsConstant` 2,
//! `gdsactionshealthmanaitemsmoneyresourcesxp.lua`): the handler never reads it, so the port keeps
//! the count per player and unit only.
//!
//! **Open:** what supplies a row's maximum (the port saw the compare but not the row's builder)
//! and whether an increment for a unit whose row does not exist creates one. The port keeps every
//! counted unit, starts at 0 and clamps at `u16::MAX`, the word the engine stores its count in.

use std::collections::BTreeMap;

/// The kill counters, per player and unit id. Ordered so iteration and the save are deterministic.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct KillCounts {
    /// `player -> unit id -> count`.
    counts: BTreeMap<String, BTreeMap<u32, u16>>,
}

impl KillCounts {
    /// An empty store: nothing counted yet.
    #[must_use]
    pub fn new() -> KillCounts {
        KillCounts::default()
    }

    /// `PlayerNPCKillCountIncrease{Player, UnitId}` / `PlayerRTSKillCountIncrease`: add one to the
    /// player's counter for that unit (`src: 0x00A20EF0`, `0x00863D10`, `0x007CAA20 [decomp]`),
    /// clamped at the 16-bit word the count lives in. Returns the new count.
    pub fn increment(&mut self, player: &str, unit: u32) -> u16 {
        let per_unit = self.counts.entry(player.to_string()).or_default();
        let count = per_unit.entry(unit).or_insert(0);
        *count = count.saturating_add(1);
        *count
    }

    /// The count one player's unit has (`0` for a pair nothing counted).
    #[must_use]
    pub fn count(&self, player: &str, unit: u32) -> u16 {
        self.counts
            .get(player)
            .and_then(|per_unit| per_unit.get(&unit))
            .copied()
            .unwrap_or(0)
    }

    /// Every counted unit of one player, unit order.
    pub fn units(&self, player: &str) -> impl Iterator<Item = (u32, u16)> + '_ {
        self.counts
            .get(player)
            .into_iter()
            .flat_map(|per_unit| per_unit.iter().map(|(unit, count)| (*unit, *count)))
    }

    /// How many players the store holds.
    #[must_use]
    pub fn len(&self) -> usize {
        self.counts.len()
    }

    /// Does the store hold no counter at all?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.counts.is_empty()
    }
}

// The save format's encoding (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(KillCounts { counts });

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

    use super::*;

    /// One call is one kill: the handler adds exactly one, whatever the action's amount word is
    /// (there is none - the constructor is `(string, unsigned unit id, unsigned type)`).
    #[test]
    fn one_call_counts_one() {
        let mut kills = KillCounts::new();
        assert_eq!(kills.count("pl_Human", 71), 0);
        assert_eq!(kills.increment("pl_Human", 71), 1);
        assert_eq!(kills.increment("pl_Human", 71), 2);
        assert_eq!(kills.count("pl_Human", 71), 2);
        // Another unit and another player are separate counters.
        assert_eq!(kills.count("pl_Human", 72), 0);
        assert_eq!(kills.count("pl_Orcs", 71), 0);
        let units: Vec<(u32, u16)> = kills.units("pl_Human").collect();
        assert_eq!(units, vec![(71, 2)]);
    }

    /// The count is a 16-bit word: it stops at `u16::MAX` instead of wrapping (the engine's own
    /// guard is a maximum per row; the port has no row maximum and states this clamp).
    #[test]
    fn the_count_clamps() {
        let mut kills = KillCounts::new();
        for _ in 0..u32::from(u16::MAX) + 3 {
            kills.increment("pl_Human", 1);
        }
        assert_eq!(kills.count("pl_Human", 1), u16::MAX);
    }

    #[test]
    fn the_store_round_trips() {
        let mut kills = KillCounts::new();
        kills.increment("pl_Human", 71);
        kills.increment("pl_Orcs", 9);
        let mut writer = crate::codec::Writer::new();
        writer.put(&kills);
        let bytes = writer.finish();
        let mut reader = crate::codec::Reader::new(&bytes);
        assert_eq!(reader.get::<KillCounts>().unwrap(), kills);
    }
}
