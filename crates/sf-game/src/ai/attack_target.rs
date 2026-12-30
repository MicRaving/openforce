// SPDX-License-Identifier: GPL-3.0-or-later
//! Where an attack wave goes (AI-01-17b, AI-02-11): the engine's weighted target map.
//!
//! The Attack activity builds a map from a weight to a cell and draws one of its lighter half
//! (0x0077A9E0). A group whose enemy is a player clan (above 27) fills it from the enemy's
//! holdings: the enemy monuments (0x0077AE60) and buildings (0x0077AB20), each only when it lies
//! in the group's own sector. Every weight counts the defensive buildings within
//! [`GUARD_RADIUS`] of the target. Equal weights share one entry (the later cell wins). Every
//! group, whatever its enemy, then gets the enemy clan's **influence peak** at weight 5000
//! (0x0077AD60). The draw takes entry `max(r, 1) - 1` of `r = rng(size / 2)`.
//!
//! The influence peak is the 8 x 8 block of the enemy clan's layer with the most figures of that
//! clan. The engine keeps that layer incrementally: a figure's cell change moves its id
//! between block lists (0x0071A320 -> 0x00718980 / 0x007187C0) and the influence listener counts
//! one per figure on the block (0x0071AE80 / 0x0071A850, installed at layer 1 by 0x007193F0 and
//! rebuilt from the lists on a load by 0x00719450). The layer is therefore exactly the live
//! figures of the clan on their blocks, so this file reads it from the world's figures - no
//! separate state. A dead figure stays in its block list until its corpse job releases the slot
//! (0x006F0EF0 job 137 -> 105 calls 0x00718980), so corpses still count.

use std::collections::BTreeMap;

use crate::figure::{Cell, Figure};
use crate::world::World;

/// The box round a target in which defensive buildings count (0x0077AB20, 0x0077AE60: 24).
const GUARD_RADIUS: u16 = 24;

/// The weight of the influence peak in the target map (0x0077AD60).
const PEAK_WEIGHT: u32 = 5000;

/// Building types the engine calls headquarters: three levels per race (0x006C6DB0).
const HEADQUARTERS: [u8; 18] = [
    0x01, 0x02, 0x03, 0x14, 0x15, 0x16, 0x29, 0x2A, 0x2B, 0x3A, 0x3B, 0x3C, 0x49, 0x4A, 0x4C, 0x55,
    0x56, 0x57,
];

/// Building types the engine calls defences, the towers and walls (0x006C71B0).
const DEFENCES: [u8; 32] = [
    0x0D, 0x20, 0x26, 0x27, 0x47, 0x54, 0x66, 0x67, 0x78, 0x7B, 0x7C, 0x92, 0x93, 0x95, 0x97, 0xA0,
    0xA1, 0xA3, 0xA4, 0xA5, 0xA6, 0xA7, 0xA8, 0xA9, 0xAA, 0xAC, 0xB2, 0xD1, 0xD2, 0xD3, 0xD4, 0xD5,
];

/// Monument kinds whose weight is multiplied (0x0077AE60: 0x301 by 2, 0x309 by 3).
const fn monument_factor(kind: u16) -> u32 {
    match kind {
        0x301 => 2,
        0x309 => 3,
        _ => 1,
    }
}

/// The weight of a building by its type (0x0077AB20): a headquarters counts once, a defence a
/// hundredfold, any other building four times and two more.
fn building_weight(kind: u8, guards: u32) -> u32 {
    let base = guards * 20 + 1;
    if is_headquarters(kind) {
        base
    } else if is_defence(kind) {
        base * 100
    } else {
        base * 4 + 2
    }
}

/// Is `kind` one of the three headquarters levels of a race?
pub(crate) fn is_headquarters(kind: u8) -> bool {
    HEADQUARTERS.contains(&kind)
}

/// Is `kind` a defensive building?
pub(crate) fn is_defence(kind: u8) -> bool {
    DEFENCES.contains(&kind)
}

impl World {
    /// The clan a figure counts in for the influence layer: an owned figure is in its player's
    /// clan `28 + the player's team byte` (SetClan 0x006CCB20 through 0x00770BF0's
    /// `clan - 0x1C` test; the campaign player defaults to team 0), an unowned one in its own
    /// clan byte.
    fn influence_clan(&self, f: &Figure) -> u8 {
        self.clan_byte(f)
    }

    /// The living defensive buildings within the guard box of `at` (the count both weights use).
    fn guards_near(&self, at: Cell) -> u32 {
        self.rts
            .records
            .values()
            .filter(|r| {
                r.health != 0
                    && is_defence(self.engine_building(r.kind))
                    && r.cell.x.abs_diff(at.x) <= GUARD_RADIUS
                    && r.cell.y.abs_diff(at.y) <= GUARD_RADIUS
            })
            .count()
            .min(255) as u32
    }

    /// The enemy player's monuments (0x0077AE60) and buildings (0x0077AB20) in the group's
    /// sector; empty when there is no enemy player (`player` is `None`).
    fn attack_place_candidates(
        &self,
        enemy: u8,
        player: Option<u16>,
        from: Cell,
    ) -> BTreeMap<u32, Cell> {
        let mut map = BTreeMap::new();
        let _ = enemy;
        let Some(player) = player else {
            return map;
        };
        let sector = self.grid.sector(from);
        for m in self.rts.monuments.values().filter(|m| m.owner == player) {
            if m.cell != Cell::default() && self.grid.sector(m.cell) == sector {
                let weight = (self.guards_near(m.cell) * 10 + 1) * monument_factor(m.kind);
                map.insert(weight, m.cell);
            }
        }
        for r in self.rts.records.values().filter(|r| r.owner == player) {
            if self.grid.sector(r.cell) == sector {
                map.insert(
                    building_weight(self.engine_building(r.kind), self.guards_near(r.cell)),
                    r.cell,
                );
            }
        }
        map
    }

    /// The enemy clan's influence peak (0x0077AD60): the 8 x 8 block of its layer with the most
    /// figures of that clan, scanned x then y, a strictly greater count winning (the first block
    /// on a tie). Its **corner cell** goes into the map at weight 5000 only when it lies in the
    /// sector of the group's position. With an all-zero layer the scan keeps block (0, 0), so a
    /// group in that block's sector gets (0, 0) - which the caller cannot tell from "no target",
    /// exactly as 0x0077A9E0's caller tests the packed cell for zero.
    fn influence_peak(&self, enemy: u8, from: Cell) -> Option<Cell> {
        let blocks = self.grid.size() >> 3;
        let width = usize::from(blocks);
        let mut counts = vec![0u8; width * width];
        for (_, f) in self.figures() {
            // The block lists hold every used slot, corpses included; a free or not yet placed
            // slot is not in them.
            if f.is_free() || f.has_flag(crate::figure::figure_flags::RESERVED_ONLY) {
                continue;
            }
            if self.influence_clan(f) != enemy {
                continue;
            }
            let (bx, by) = (f.cell.x >> 3, f.cell.y >> 3);
            if bx < blocks && by < blocks {
                if let Some(c) = counts.get_mut(usize::from(by) * width + usize::from(bx)) {
                    // The engine's byte wraps only on an assert (0x0071AE80); a real map never
                    // holds 256 figures on one block. Saturate so no input can panic.
                    *c = c.saturating_add(1);
                }
            }
        }
        let mut best = 0u8;
        let mut block = (0u16, 0u16);
        for bx in 0..blocks {
            for by in 0..blocks {
                let count = counts
                    .get(usize::from(by) * width + usize::from(bx))
                    .copied()
                    .unwrap_or(0);
                if best < count {
                    best = count;
                    block = (bx, by);
                }
            }
        }
        let corner = Cell::new(block.0 * 8, block.1 * 8);
        (self.grid.sector(corner) == self.grid.sector(from)).then_some(corner)
    }

    /// The weighted candidate map of a wave against `enemy` standing at `from`: the enemy
    /// player's monuments and buildings first, then every group's influence peak (0x0077A9E0:
    /// the holdings arm is gated on a player clan above 27, the peak on nothing).
    pub(super) fn attack_candidates(
        &self,
        enemy: u8,
        player: Option<u16>,
        from: Cell,
    ) -> BTreeMap<u32, Cell> {
        let mut map = self.attack_place_candidates(enemy, player, from);
        if let Some(corner) = self.influence_peak(enemy, from) {
            map.insert(PEAK_WEIGHT, corner);
        }
        map
    }

    /// The draw over [`World::attack_candidates`]: one of the lighter half. `None` when the map
    /// is empty (the Attack activity then waits for a player clan or goes home for an AI clan).
    pub(super) fn draw_attack_target(
        &mut self,
        enemy: u8,
        player: Option<u16>,
        from: Cell,
    ) -> Option<Cell> {
        let map = self.attack_candidates(enemy, player, from);
        if map.is_empty() {
            return None;
        }
        let r = usize::from(self.rng.draw((map.len() >> 1) as u16));
        map.values().nth(r.saturating_sub(1)).copied()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_headquarters_is_lighter_than_a_house_and_a_tower() {
        assert!(building_weight(0x01, 0) < building_weight(0x05, 0));
        assert!(building_weight(0x05, 0) < building_weight(0x0D, 0));
        assert_eq!(building_weight(0x01, 2), 41);
        assert_eq!(building_weight(0x0D, 0), 100);
        assert_eq!(building_weight(0x05, 1), 86);
    }

    #[test]
    fn monuments_weigh_by_kind() {
        assert_eq!(monument_factor(0x301), 2);
        assert_eq!(monument_factor(0x309), 3);
        assert_eq!(monument_factor(0x305), 1);
    }
}
