// SPDX-License-Identifier: GPL-3.0-or-later
//! The race values (GameData chunk 2022) and the race-specific rules they drive (RACE-01).
//!
//! The engine keeps one 27-byte **race row** per creature race, keyed by `CreoID`, in a tree
//! inside `CGdResource`; every rule walks it by the figure's race byte (record +0x18). The
//! accessor block `0x0066d600`..`0x0066db60` returns one field each; `0x0066d520` is the faction
//! relation lookup and `0x0066d470` the blunt/slash sensitivity lookup. `docs/spec/RACE-01.md`
//! lists every field, its accessor and whether the rule it drives is implemented.
//!
//! This module holds the two rules that were still missing from the sim:
//!
//! - **RACE-01-02**, the physical damage sensitivity (blunt/slash) and the weapon sharpness: the
//!   target race's `SensitivityVSBlunt`/`SensitivityVSSlash` (chunk 2022 bytes 12/13) and the
//!   attacker's weapon-type `Sharpness` (chunk 2063) split the pre-armour quotient, `0x00717070`.
//!   The data side lives in [`crate::battle::BattleRules`] (sensitivities) and
//!   [`crate::units::UnitCatalog`] (sharpness); [`World::damage_modifiers`] joins them.
//! - **RACE-01-03**, the human daylight hit-chance scale: a race-1 (Player Race Human) attacker's
//!   hit chance is multiplied by `((daylight * 30) >> 8) + 70` percent (`0x00717860`), 100 in full
//!   day and 70 at night. [`daylight_hit_scale`] states the rule; `combat::hit_chance_light`
//!   applies it.

pub mod kills;

use std::collections::BTreeMap;

use crate::combat::DamageModifiers;
use crate::figure::{Cell, Figure};
use crate::world::World;

/// The human player race row (`CreoID` 1, "Player Race Human"): the one race whose hit chance the
/// daylight scales (`0x00717860`, RACE-01-03).
pub const HUMAN_RACE: u8 = 1;
/// The elf player race row (`CreoID` 3, "Player Race Elf"): the race that replants trees and whose
/// Ghost of the Forest the tree count feeds (RACE-01-19).
pub const ELF_RACE: u8 = 3;

/// Trees within this many cells of an elf are counted for the Ghost of the Forest (`0x0070116A`:
/// the area query `0x007195D0` with radius `0xF`).
pub const FOREST_SPIRIT_RADIUS: u16 = 15;
/// At this many trees the elf carries `FOREST_SPIRIT` (`0x0070116A`: set when the count is `>= 10`,
/// cleared below).
pub const FOREST_SPIRIT_TREES: u32 = 10;
/// The units whose spells cost less under `FOREST_SPIRIT` (`0x006E7170`, the cast: the unit ids
/// `0x222/0x223/0x224/0x4D7/0x4D8/0x59B` - Druide 546, Heilerin 547/1239, Eismagierin 548/1435;
/// `spells::mana_cost`). They have no part in the damage.
pub const FOREST_SPIRIT_UNITS: [u16; 6] = [546, 547, 548, 1239, 1240, 1435];
/// The share of any damage a figure under `FOREST_SPIRIT` takes (`0x006F4A57`: `* 0x4B / 100`).
pub const FOREST_SPIRIT_DAMAGE: u16 = 75;

/// The race `Flags` bits (chunk 2022 byte 9) the engine reads as predicates (RACE-01-10).
pub mod flags {
    /// Prey: a hunter's game (bit 2, `0x0066db10`; RTS-01-19).
    pub const PREY: u8 = 0x04;
    /// Animal (bit 3, `0x0066da20`): the minimap leaves animals out unless hostile.
    pub const ANIMAL: u8 = 0x08;
    /// Bit 4 (`0x0066db60`): read by `0x00743ac0`; the meaning is not established.
    pub const UNKNOWN_10: u8 = 0x10;
    /// Bit 5 (`0x0066dac0`): a melee race that also scores the enemy buildings it perceives as
    /// battle targets (RACE-01-10). The battle's target search and the spell AI read it.
    pub const ATTACKS_BUILDINGS: u8 = 0x20;
    /// Bit 6 (`0x0066da70`): **red blood**. `0x007D9660` reads it for the figure that took a
    /// blow and sprays `BloodRed` (2002) when the bit is set, `BloodBlack` (2006) when it is clear
    /// (EFFECT-02-09). No sim rule reads it.
    pub const RED_BLOOD: u8 = 0x40;
}

/// The square of cells a tree bucket covers: [`FOREST_SPIRIT_RADIUS`] on a side, so a tree within
/// the radius of a cell lies in that cell's bucket or one of the eight around it.
fn bucket_of(cell: Cell) -> (u16, u16) {
    (cell.x / FOREST_SPIRIT_RADIUS, cell.y / FOREST_SPIRIT_RADIUS)
}

/// The trees of one Ghost of the Forest pass, bucketed by [`bucket_of`] in a sorted map, so a
/// count reads nine buckets rather than every resource object (RACE-01-19). Counts equal
/// [`World::trees_near`] exactly (the same square window and the same tree test).
#[derive(Debug, Default)]
struct TreeIndex {
    buckets: BTreeMap<(u16, u16), Vec<Cell>>,
}

impl TreeIndex {
    fn new(world: &World) -> Self {
        let mut buckets: BTreeMap<(u16, u16), Vec<Cell>> = BTreeMap::new();
        for o in world.rts.objects.resources.values() {
            if crate::rts::objects::Deposit::of_type(o.kind)
                == Some(crate::rts::objects::Deposit::Tree)
            {
                buckets.entry(bucket_of(o.cell)).or_default().push(o.cell);
            }
        }
        TreeIndex { buckets }
    }

    /// The trees within [`FOREST_SPIRIT_RADIUS`] of `cell`.
    fn count_near(&self, cell: Cell) -> u32 {
        let r = FOREST_SPIRIT_RADIUS;
        let (bx, by) = bucket_of(cell);
        let mut n = 0u32;
        for dx in -1i32..=1 {
            for dy in -1i32..=1 {
                let (Ok(x), Ok(y)) = (
                    u16::try_from(i32::from(bx) + dx),
                    u16::try_from(i32::from(by) + dy),
                ) else {
                    continue;
                };
                if let Some(trees) = self.buckets.get(&(x, y)) {
                    n += trees
                        .iter()
                        .filter(|t| t.x.abs_diff(cell.x) <= r && t.y.abs_diff(cell.y) <= r)
                        .count() as u32;
                }
            }
        }
        n
    }
}

/// The percent factor the daylight puts on a race-1 (human) attacker's hit chance (`0x00717860`):
/// `((daylight * 30) >> 8) + 70`, i.e. 100 in full day (daylight 256) and 70 at night (0). Every
/// other race reads 100, so the scale is the identity for them (RACE-01-03).
pub fn daylight_hit_scale(race: u8, daylight: u16) -> u32 {
    if race != HUMAN_RACE {
        return 100;
    }
    let light = u32::from(daylight.min(256));
    ((light * 30) >> 8) + 70
}

impl World {
    /// The blunt and slash sensitivities of `race` (chunk 2022 bytes 12/13), in percent. Reads
    /// `(100, 100)` without battle rules or for a race with no row (the engine's lookup returns 0
    /// and writes nothing; neutral is the same arithmetic, RACE-01-02).
    pub fn race_sensitivity(&self, race: u8) -> (u8, u8) {
        self.battle
            .as_ref()
            .map_or((100, 100), |rules| rules.sensitivity(race))
    }

    /// The weapon-type sharpness of `kind` (chunk 2063 byte 4, `0x0066edf0`); 0 without a unit
    /// catalogue or for an unknown weapon type (RACE-01-02).
    pub fn weapon_sharpness(&self, kind: u16) -> u8 {
        self.units
            .as_deref()
            .map_or(0, |catalog| catalog.weapon_sharpness(kind))
    }

    /// The physical-damage modifiers of an attack: the attacker's weapon sharpness and the target
    /// race's sensitivities (RACE-01-02). `ranged` selects the ranged weapon block (a shot), else
    /// the melee block.
    pub fn damage_modifiers(
        &self,
        attacker: &Figure,
        target_race: u8,
        ranged: bool,
    ) -> DamageModifiers {
        let weapon = if ranged && attacker.ranged.max_damage > 0 {
            attacker.ranged
        } else {
            attacker.melee
        };
        let (blunt, slash) = self.race_sensitivity(target_race);
        DamageModifiers {
            sharpness: self.weapon_sharpness(weapon.kind),
            blunt,
            slash,
        }
    }

    /// The trees within [`FOREST_SPIRIT_RADIUS`] of `cell` (RACE-01-19): the resource objects of
    /// the tree deposit kinds. The engine's count is over the object table with the area query
    /// `0x007195D0`/`0x007190C0` and the kind test `0x00679F90` (object kinds `0x200..=0x2FF`).
    pub fn trees_near(&self, cell: Cell) -> u32 {
        let r = u32::from(FOREST_SPIRIT_RADIUS);
        self.rts
            .objects
            .resources
            .values()
            .filter(|o| {
                crate::rts::objects::Deposit::of_type(o.kind)
                    == Some(crate::rts::objects::Deposit::Tree)
                    && u32::from(o.cell.x.abs_diff(cell.x)) <= r
                    && u32::from(o.cell.y.abs_diff(cell.y)) <= r
            })
            .count() as u32
    }

    /// The Ghost of the Forest pass (`0x0070116A`): a race-3 (elf) figure whose job kind is
    /// hero-like (9..=12, `0x005C1510`) with at least [`FOREST_SPIRIT_TREES`] trees within
    /// [`FOREST_SPIRIT_RADIUS`] carries `FOREST_SPIRIT`, otherwise it does not. The engine
    /// refreshes each elf at its 64-tick regeneration phase; ours re-counts every tick (the same
    /// rule, the flag can move a phase earlier or later).
    pub fn forest_spirit_pass(&mut self) {
        let elves: Vec<u16> = self
            .figures()
            .filter(|(_, f)| f.race == ELF_RACE && !f.is_free() && (9..=12).contains(&f.job.task))
            .map(|(i, _)| i)
            .collect();
        if elves.is_empty() {
            return;
        }
        // One index of the trees per pass (the same count as `trees_near`, without a scan of
        // every resource object for every elf).
        let trees = TreeIndex::new(self);
        for index in elves {
            let Some(cell) = self.figure(index).map(|f| f.cell) else {
                continue;
            };
            let in_forest = trees.count_near(cell) >= FOREST_SPIRIT_TREES;
            if let Some(f) = self.figure_mut(index) {
                if in_forest {
                    f.flags |= crate::figure::figure_flags::FOREST_SPIRIT;
                } else {
                    f.flags &= !crate::figure::figure_flags::FOREST_SPIRIT;
                }
            }
        }
    }

    /// The Ghost of the Forest reduction (deal_damage `0x006F4A57`): a figure under
    /// `FOREST_SPIRIT`, whatever its unit, takes [`FOREST_SPIRIT_DAMAGE`] percent of every damage,
    /// a spell's included (RACE-01-19).
    pub fn forest_spirit_damage(&self, target: &Figure, damage: u16) -> u16 {
        if target.has_flag(crate::figure::figure_flags::FOREST_SPIRIT) {
            u16::try_from(u32::from(damage) * u32::from(FOREST_SPIRIT_DAMAGE) / 100)
                .unwrap_or(damage)
        } else {
            damage
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn only_the_human_race_scales_its_hit_chance_by_the_daylight() {
        // Full day is the identity for every race.
        assert_eq!(daylight_hit_scale(HUMAN_RACE, 256), 100);
        assert_eq!(daylight_hit_scale(0, 256), 100);
        assert_eq!(daylight_hit_scale(130, 0), 100, "an animal is never scaled");
        // The human at night: ((0 * 30) >> 8) + 70 = 70.
        assert_eq!(daylight_hit_scale(HUMAN_RACE, 0), 70);
        // Half light: ((128 * 30) >> 8) + 70 = 15 + 70 = 85.
        assert_eq!(daylight_hit_scale(HUMAN_RACE, 128), 85);
        // The scale is monotone and clamps above 256.
        assert!(daylight_hit_scale(HUMAN_RACE, 200) > daylight_hit_scale(HUMAN_RACE, 100));
        assert_eq!(daylight_hit_scale(HUMAN_RACE, 400), 100);
    }

    #[test]
    fn the_tree_index_counts_exactly_what_the_brute_force_scan_counts() {
        // A xorshift, the same sequence on every run (no external RNG, RACE-01-19 determinism).
        let mut state = 0x2545_F491_4F6C_DD1Du64;
        let mut next = |bound: u16| -> u16 {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state % u64::from(bound)) as u16
        };
        let mut counted_any = false;
        for side in [40u16, 100, 160, 220] {
            let mut world = World::new(
                crate::map::MapGrid::flat(256),
                crate::job::JobTable::from_millis(&[]),
            );
            // 600 resource objects, every fourth one a non-tree deposit (kind 0x300) that the
            // count must leave out. Some sit on the very edge of the layout.
            for i in 0..600u16 {
                let cell = Cell::new(next(side), next(side));
                let kind = if i % 4 == 0 { 0x300 } else { 0x205 };
                world.rts.objects.resources.insert(
                    i,
                    crate::rts::objects::ResourceObject::placed(kind, cell, 0, 80),
                );
            }
            let index = TreeIndex::new(&world);
            for probe in 0..120u16 {
                let at = if probe < 4 {
                    // The corners: the bucket neighbours below zero and past the far edge.
                    Cell::new(
                        if probe % 2 == 0 { 0 } else { side - 1 },
                        if probe < 2 { 0 } else { side - 1 },
                    )
                } else {
                    Cell::new(next(side), next(side))
                };
                let brute = world.trees_near(at);
                counted_any |= brute >= FOREST_SPIRIT_TREES;
                assert_eq!(index.count_near(at), brute, "side {side}, probe at {at:?}");
            }
        }
        assert!(
            counted_any,
            "some probe must reach the Ghost's ten-tree threshold"
        );
    }
}
