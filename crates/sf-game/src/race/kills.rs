// SPDX-License-Identifier: GPL-3.0-or-later
//! What a kill gives the killer's race (RACE-01-20, RACE-01-21).
//!
//! The kill path of the deal-damage routine (`0x006F4A57`), after the victim has entered its
//! death job and the experience and loot are paid, asks two questions of the killer's race:
//!
//! - a **dwarf** (race 2) of a player's army gains a level, up to a ceiling of five gained levels
//!   (`0x006FEDA6`);
//! - a **dark elf** (race 6) of a player kills at night, and the victim rises as a skeleton of the
//!   killer's owner (`0x006FF8A9` with 60 percent, `0x006ACEF0` for the night).

use crate::figure::{figure_flags, Figure};
use crate::world::World;

/// The dwarf player race row (`CreoID` 2).
pub const DWARF_RACE: u8 = 2;
/// The dark elf player race row (`CreoID` 6).
pub const DARK_ELF_RACE: u8 = 6;

/// How many levels a kill may give a dwarf over its life (`0x006FEDA6`: the per-race ceiling
/// table reads 5 for race 2 and 0 for races 1, 3, 4, 5 and 6; any other race reads 0).
pub fn rank_ceiling(race: u8) -> u8 {
    if race == DWARF_RACE {
        5
    } else {
        0
    }
}

/// The power with which a dark elf's kill raises its victim: 60 percent of the victim's level
/// (`0x006F4A57` passes `0x3C` to `0x006FF8A9`).
pub const SKELETON_POWER: u32 = 60;

/// The units that never gain a level from a kill (`0x006B3590`): the ids 0x417, 0x437,
/// 0x44A..=0x44D (the troll Titan among them) and 0x8E9..=0x8EE (the great cyclops among them).
pub fn kill_level_excluded(unit: u16) -> bool {
    matches!(unit, 0x417 | 0x437 | 0x44A..=0x44D | 0x8E9..=0x8EE)
}

/// Whether the game's clock reads night for the dark elf's kill (`0x006ACEF0`): the time of day
/// in ticks (a day is 14 400, tick 0 is 07:00) is at or before 04:00 or at or after 20:00.
pub fn is_night(tick: u64) -> bool {
    let t = (tick + crate::daytime::DAY_OFFSET) % crate::daytime::DAY_TICKS;
    t <= 2_400 || t >= 12_000
}

/// Whether the dwarf rule applies to `killer` (`0x006F4A57` then `0x006FEDA6`): a dwarf whose job
/// kind is 9 to 12 (an army unit or a hero), not one of the excluded units, below its ceiling.
pub fn dwarf_levels_up(killer: &Figure) -> bool {
    killer.race == DWARF_RACE
        && (9..=12).contains(&killer.job.task)
        && !kill_level_excluded(killer.unit_id)
        && killer.dwarf_rank < rank_ceiling(killer.race)
}

impl World {
    /// The race rewards of a kill, run once when `victim` has died to `killer` (0 = nobody).
    pub(crate) fn race_kill_rewards(&mut self, victim: u16, killer: u16) {
        if killer == 0 || killer == victim {
            return;
        }
        self.dwarf_kill_level(killer);
        self.dark_elf_skeleton(victim, killer);
    }

    /// RACE-01-20: the dwarf gains one level and one rank, and its Life and Mana are derived
    /// again from the new level (`0x006FFF48`).
    fn dwarf_kill_level(&mut self, killer: u16) {
        let Some(k) = self.figure(killer) else {
            return;
        };
        if !dwarf_levels_up(k) {
            return;
        }
        let hero = k.job.task == 10;
        let units = self.units.clone();
        if let Some(f) = self.figure_mut(killer) {
            f.level = f.level.saturating_add(1);
            f.dwarf_rank = f.dwarf_rank.saturating_add(1);
            if let Some(units) = units {
                units.derive_life_mana(f, hero);
            }
        }
    }

    /// RACE-01-21: a living dark elf of a player kills at night - the victim, a dead figure that
    /// is not a hero, rises beside its body as the undead of the summon table at 60 percent of
    /// its level, owned by the killer's owner, and is marked as raised.
    fn dark_elf_skeleton(&mut self, victim: u16, killer: u16) {
        let (Some(k), Some(v)) = (self.figure(killer), self.figure(victim)) else {
            return;
        };
        let killer_fits = k.race == DARK_ELF_RACE
            && k.owner != 0
            && !k.is_free()
            && !k.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
            && !k.has_flag(figure_flags::TOWER);
        let victim_fits = !v.is_free() && v.has_flag(figure_flags::DEAD) && v.job.task != 10;
        if !killer_fits || !victim_fits || !is_night(self.tick) {
            return;
        }
        let (owner, body, level) = (k.owner, v.cell, v.level);
        let Some(cell) = self.spawn_cell(body, &[]) else {
            return;
        };
        let level = crate::spells::necro::raised_level(level, SKELETON_POWER);
        let unit = crate::spells::necro::raised_unit(level);
        let Some(risen) = self.spawn_figure(unit, cell, owner) else {
            return;
        };
        if let Some(f) = self.figure_mut(risen) {
            f.flags &= !crate::spawn::SPAWN_FLAG;
            f.raised = true;
        }
        self.handlers.spell_table.raised.insert(risen);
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
    use crate::figure::Cell;

    fn world() -> World {
        World::new(crate::MapGrid::flat(32), crate::JobTable::from_millis(&[]))
    }

    fn fighter(race: u8, unit: u16, owner: u16, task: u8) -> Figure {
        let mut f = Figure {
            race,
            unit_id: unit,
            owner,
            level: 5,
            cell: Cell::new(10, 10),
            ..Figure::default()
        };
        f.job.task = task;
        f
    }

    #[test]
    fn only_the_dwarf_has_a_ceiling() {
        assert_eq!(rank_ceiling(2), 5);
        for race in [0, 1, 3, 4, 5, 6, 7] {
            assert_eq!(rank_ceiling(race), 0);
        }
    }

    #[test]
    fn the_night_is_before_four_and_from_twenty() {
        // Tick 0 is 07:00: noon is 3 000 ticks on, 20:00 is 7 800, midnight 10 200.
        assert!(!is_night(0));
        assert!(!is_night(3_000));
        assert!(!is_night(7_799));
        assert!(is_night(7_800 + 1_800)); // 20:00 + 3 h: 23:00
        assert!(is_night(10_200));
        assert!(is_night(10_200 + 2_400)); // 04:00 exactly
        assert!(!is_night(10_200 + 2_401));
    }

    #[test]
    fn a_dwarf_gains_a_level_per_kill_up_to_five() {
        let mut w = world();
        w.insert(1, fighter(DWARF_RACE, 100, 1, 11));
        w.insert(2, fighter(5, 200, 0, 11));
        for n in 1..=5u8 {
            w.race_kill_rewards(2, 1);
            let f = w.figure(1).unwrap();
            assert_eq!((f.level, f.dwarf_rank), (5 + n, n));
        }
        w.race_kill_rewards(2, 1);
        let f = w.figure(1).unwrap();
        assert_eq!(
            (f.level, f.dwarf_rank),
            (10, 5),
            "five gained levels is the ceiling"
        );
    }

    #[test]
    fn the_dwarf_rule_has_its_conditions() {
        let mut w = world();
        w.insert(2, fighter(5, 200, 0, 11));
        // A worker (kind 2), a human, an excluded unit and nobody gain nothing.
        w.insert(1, fighter(DWARF_RACE, 100, 1, 2));
        w.insert(3, fighter(1, 100, 1, 11));
        w.insert(4, fighter(DWARF_RACE, 0x44A, 1, 11));
        for killer in [1, 3, 4, 0] {
            w.race_kill_rewards(2, killer);
        }
        for i in [1, 3, 4] {
            assert_eq!(w.figure(i).unwrap().level, 5);
        }
        // A hero (kind 10) does gain.
        w.insert(5, fighter(DWARF_RACE, 100, 1, 10));
        w.race_kill_rewards(2, 5);
        assert_eq!(w.figure(5).unwrap().level, 6);
    }

    fn dead_monster(level: u8) -> Figure {
        let mut m = fighter(5, 200, 0, 11);
        m.level = level;
        m.flags |= figure_flags::DEAD;
        m
    }

    #[test]
    fn a_dark_elf_kill_at_night_raises_a_skeleton_of_the_killers_owner() {
        let mut w = world();
        w.tick = 10_200; // midnight
        w.insert(1, fighter(DARK_ELF_RACE, 100, 1, 11));
        w.insert(2, dead_monster(10));
        let before = w.figures().count();
        w.race_kill_rewards(2, 1);
        assert_eq!(w.figures().count(), before + 1);
        let (_, risen) = w
            .figures()
            .find(|(i, _)| *i != 1 && *i != 2)
            .expect("a risen figure");
        // Level 10 at 60 percent: (10 * 100 + 50) * 60 / 10000 = 6; the summon table's unit.
        assert_eq!(risen.unit_id, 0x4E3 + 6);
        assert_eq!(risen.owner, 1);
        assert_eq!(w.figure(1).unwrap().level, 5, "a dark elf gains no level");
    }

    #[test]
    fn a_dark_elf_kill_needs_night_a_player_a_body_and_a_non_hero() {
        let rises = |tick: u64, killer: Figure, victim: Figure| {
            let mut w = world();
            w.tick = tick;
            w.insert(1, killer);
            w.insert(2, victim);
            w.race_kill_rewards(2, 1);
            w.figures().count() == 3
        };
        let night = 10_200;
        let elf = || fighter(DARK_ELF_RACE, 100, 1, 11);
        assert!(rises(night, elf(), dead_monster(10)));
        assert!(!rises(3_000, elf(), dead_monster(10)), "noon");
        assert!(
            !rises(night, fighter(1, 100, 1, 11), dead_monster(10)),
            "a human"
        );
        assert!(
            !rises(night, fighter(DARK_ELF_RACE, 100, 0, 11), dead_monster(10)),
            "a monster"
        );
        let mut alive = dead_monster(10);
        alive.flags &= !figure_flags::DEAD;
        assert!(!rises(night, elf(), alive), "not dead");
        let mut hero = dead_monster(10);
        hero.job.task = 10;
        assert!(!rises(night, elf(), hero), "a hero");
        let mut tower = elf();
        tower.flags |= figure_flags::TOWER;
        assert!(!rises(night, tower, dead_monster(10)), "a tower");
    }
}
