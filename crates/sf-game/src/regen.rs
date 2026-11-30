// SPDX-License-Identifier: GPL-3.0-or-later
//! Life and mana regeneration (FIG-STAT-09).
//!
//! Each figure is visited once every 64 ticks, at the tick whose low six bits equal its index.
//! A visit lowers the `used` words of Life and Mana by the amounts below. There is no fighting or
//! standing-still term: the trigger reads only the owner, the job kind and the food store
//! (0x0070116A) — a figure heals the same while it walks or fights.
//!
//! Who heals ([`visit`], 0x0070116A): an unowned figure, the avatar (job kind 10) and a rune hero
//! (kind 9) heal free; a pet (kind 12) of the avatar or of a hero heals free; every other owned
//! figure heals only when its *effective* race (its own, or its master's unless [`figure_flags::FOLLOW`])
//! is one of the six player races **and** its owner holds a completed food store of that race
//! (0x00728080), and every pulse then costs food ([`FOOD_PER_PULSE`], 0x006A1B50). An owned figure
//! of any other race heals free (a charmed monster, its master's race being the avatar's 0).
//!
//! The amounts: life `Sta * level / 150 + 1`, mana `(level * 20 + Int * 10) / 100`. Two bonuses
//! sit on the mana amount and one on both, each computed on the base amount and then added
//! (0x00701607 / 0x00701707): the item set effect "regeneration" (`Figure::set_bonus`, +50 percent,
//! ITEM-01-7) and — mana only — the figure flag [`figure_flags::FOREST_SPIRIT`] (+50 percent, the
//! Ghost of the Forest, RACE-01-19; 0x00679D20).

use crate::figure::{figure_flags, Figure, KIND_AVATAR, KIND_HERO, KIND_PET};

// Food one healing pulse costs (0x006A1B50's amount, 16.16): 7281/65536 of a unit, so about one
// food unit every nine pulses. The engine keeps the fraction in a per-owner counter (chunk 0x15's
// two words at player `+0xAB`, one per race side) that converts a whole unit of the food stock
// when it runs short; `World` carries the same counters. The amount is the `sim.food_per_pulse`
// rule (`docs/CONFIG-REFERENCE.md`).

/// The food-store building kind of a player race (0x006C6840): human 8, dwarf 0x2F, elf 0x1A,
/// troll 0x4F, orc 0x3F, dark elf 0x5B. (The trolls' 0x4F is their meat store, RTS-01-30.)
pub fn food_store_kind(race: u8) -> Option<u8> {
    match race {
        1 => Some(8),
        2 => Some(0x2F),
        3 => Some(0x1A),
        4 => Some(0x4F),
        5 => Some(0x3F),
        6 => Some(0x5B),
        _ => None,
    }
}

/// Whether the figure at `index` is visited on `tick` (FIG-STAT-09 schedule).
pub fn regen_due(index: u16, tick: u64) -> bool {
    u64::from(index) % 64 == tick % 64
}

/// Life restored per visit: `Sta * level / 150 + 1`, plus the regeneration set's half again
/// (0x00701607).
pub fn life_regen(fig: &Figure) -> u16 {
    let stamina = u32::from(fig.stats.stamina.max());
    let mut amount = stamina * u32::from(fig.level) / 150 + 1;
    if fig.set_bonus == crate::items::set_effect::REGENERATION {
        amount += amount * 50 / 100;
    }
    u16::try_from(amount).unwrap_or(u16::MAX)
}

/// Mana restored per visit: `(level * 20 + Int * 10) / 100`, plus the regeneration set's and the
/// Ghost of the Forest's halves, each computed on the base (0x00701707: the set bonus is computed
/// first, the flag bonus added to the base, and both summed).
pub fn mana_regen(fig: &Figure) -> u16 {
    let intelligence = u32::from(fig.stats.intelligence.max());
    let base = (u32::from(fig.level) * 20 + intelligence * 10) / 100;
    let mut amount = base;
    if fig.has_flag(figure_flags::FOREST_SPIRIT) {
        amount += (base * 100 + 50) / 200;
    }
    if fig.set_bonus == crate::items::set_effect::REGENERATION {
        amount += base * 50 / 100;
    }
    u16::try_from(amount).unwrap_or(u16::MAX)
}

/// What a figure's pulse does (0x0070116A, after the eligibility chain): heal free, or heal for
/// food. `master` is the figure's master figure, when it has one.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Visit {
    /// Heal outright.
    Free,
    /// Heal only while a completed food store of the race stands and the owner pays
    /// [`FOOD_PER_PULSE`] of food; carries the owner, the effective race and the race side
    /// (0x006ACB70) whose food stock pays.
    Food {
        owner: u16,
        race: u8,
        race_side: usize,
    },
}

/// The pulse decision for `fig`, with its master figure when it has one.
/// `engine_race` names the race whose food-store table a race reads (FACTION-01: a faction
/// plays its engine race's; the shipped races their own).
pub fn visit(fig: &Figure, master: Option<&Figure>, engine_race: &dyn Fn(u8) -> u8) -> Visit {
    let kind = fig.job.task;
    if fig.owner == 0 || kind == KIND_AVATAR || kind == KIND_HERO {
        return Visit::Free;
    }
    // A pet of the avatar or of a rune hero heals free (0x00679F10, then the master's kind).
    if kind == KIND_PET {
        if let Some(m) = master {
            if m.job.task == KIND_AVATAR || m.job.task == KIND_HERO {
                return Visit::Free;
            }
        }
    }
    // The effective race: the master's, unless the figure keeps its own (0x0069B230).
    let race = match master {
        Some(m) if !fig.has_flag(figure_flags::FOLLOW) => m.race,
        _ => fig.race,
    };
    match food_store_kind(engine_race(race)) {
        Some(_) => Visit::Food {
            owner: fig.owner,
            race,
            race_side: crate::rts::goods::side_of_race(race),
        },
        None => Visit::Free,
    }
}

/// Lowers the Life and Mana `used` words by one visit's regeneration, never below 0.
pub fn apply_regen(fig: &mut Figure) {
    let life = life_regen(fig);
    let mana = mana_regen(fig);
    fig.stats.life.used = fig.stats.life.used.saturating_sub(life);
    fig.stats.mana.used = fig.stats.mana.used.saturating_sub(mana);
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

    fn figure(level: u8, stamina: u16, intelligence: u16) -> Figure {
        let mut f = Figure {
            level,
            ..Figure::default()
        };
        f.stats.stamina.base = stamina;
        f.stats.intelligence.base = intelligence;
        f
    }

    #[test]
    fn a_figure_is_visited_once_every_64_ticks() {
        assert!(regen_due(167, 4647));
        assert!(regen_due(167, 4711));
        assert!(!regen_due(167, 4648));
        assert!(regen_due(98, 98));
    }

    /// FIG-STAT-09 test vectors (trace T-001 hero, figure 98).
    #[test]
    fn regen_amounts_match_the_spec_vectors() {
        assert_eq!(life_regen(&figure(1, 25, 0)), 1);
        assert_eq!(life_regen(&figure(1, 15, 0)), 1);
        assert_eq!(life_regen(&figure(20, 100, 0)), 14);
        assert_eq!(mana_regen(&figure(1, 0, 30)), 3);
        assert_eq!(mana_regen(&figure(2, 0, 30)), 3);
    }

    /// ITEM-01-7: the regeneration set adds half again to both amounts.
    #[test]
    fn the_regeneration_set_adds_half_again() {
        let mut f = figure(20, 100, 30);
        f.set_bonus = crate::items::set_effect::REGENERATION;
        // 14 + 14 * 50 / 100 = 21; mana (20 * 20 + 30 * 10) / 100 = 7, + 3 = 10.
        assert_eq!(life_regen(&f), 21);
        assert_eq!(mana_regen(&f), 10);
        f.set_bonus = crate::items::set_effect::SPELL_COST;
        assert_eq!(life_regen(&f), 14, "another set's effect changes nothing");
    }

    /// RACE-01-19 on the mana pulse: the Ghost of the Forest adds half again, computed on the base
    /// beside the set's bonus (0x00701707).
    #[test]
    fn the_forest_spirit_adds_half_again_to_mana_only() {
        let mut f = figure(20, 100, 30);
        f.flags |= figure_flags::FOREST_SPIRIT;
        // base 7: + (7 * 100 + 50) / 200 = +3 -> 10; life unchanged.
        assert_eq!(mana_regen(&f), 10);
        assert_eq!(life_regen(&f), 14);
        f.set_bonus = crate::items::set_effect::REGENERATION;
        // 7 + 3 + 3: both bonuses on the base.
        assert_eq!(mana_regen(&f), 13);
    }

    /// The pulse decision (0x0070116A).
    #[test]
    fn the_pulse_decision_follows_owner_kind_and_race() {
        let mut f = figure(1, 25, 25);
        // An unowned figure and the avatar heal free.
        assert_eq!(visit(&f, None, &|r| r), Visit::Free);
        f.owner = 1;
        assert_eq!(
            visit(&f, None, &|r| r),
            Visit::Free,
            "kind 0 is not a player race"
        );
        f.job.task = KIND_AVATAR;
        assert_eq!(visit(&f, None, &|r| r), Visit::Free);
        // A player's unit of a player race pays food; the race side follows 0x006ACB70.
        f.job.task = 11;
        f.race = 1;
        assert_eq!(
            visit(&f, None, &|r| r),
            Visit::Food {
                owner: 1,
                race: 1,
                race_side: 0
            }
        );
        f.race = 5;
        assert_eq!(
            visit(&f, None, &|r| r),
            Visit::Food {
                owner: 1,
                race: 5,
                race_side: 1
            }
        );
        // An owned figure of a monster race heals free.
        f.race = 109;
        assert_eq!(visit(&f, None, &|r| r), Visit::Free);
        // A pet of the avatar heals free; the same pet of a monster follows the master's race.
        f.race = 109;
        f.job.task = KIND_PET;
        let mut avatar = figure(1, 25, 25);
        avatar.job.task = KIND_AVATAR;
        assert_eq!(visit(&f, Some(&avatar), &|r| r), Visit::Free);
        let mut wolf = figure(1, 25, 25);
        wolf.race = 109;
        assert_eq!(
            visit(&f, Some(&wolf), &|r| r),
            Visit::Free,
            "the master's race 109"
        );
        let mut troll = figure(1, 25, 25);
        troll.race = 4;
        assert_eq!(
            visit(&f, Some(&troll), &|r| r),
            Visit::Food {
                owner: 1,
                race: 4,
                race_side: 1
            }
        );
        // A figure with FOLLOW keeps its own race even with a master.
        f.race = 109;
        f.flags |= figure_flags::FOLLOW;
        assert_eq!(visit(&f, Some(&troll), &|r| r), Visit::Free);
    }

    /// The food-store kinds (0x006C6840).
    #[test]
    fn every_player_race_has_a_food_store_kind() {
        assert_eq!(food_store_kind(1), Some(8));
        assert_eq!(food_store_kind(2), Some(0x2F));
        assert_eq!(food_store_kind(3), Some(0x1A));
        assert_eq!(food_store_kind(4), Some(0x4F));
        assert_eq!(food_store_kind(5), Some(0x3F));
        assert_eq!(food_store_kind(6), Some(0x5B));
        assert_eq!(food_store_kind(0), None);
        assert_eq!(food_store_kind(109), None);
    }

    #[test]
    fn apply_regen_lowers_used_and_stops_at_zero() {
        let mut f = figure(1, 25, 30);
        f.stats.life.used = 10;
        f.stats.mana.used = 2;
        apply_regen(&mut f);
        assert_eq!(f.stats.life.used, 9);
        assert_eq!(f.stats.mana.used, 0);
    }

    /// The engine's eligibility (0x0070116A): an unowned figure, a race-0 owned figure and the
    /// avatar heal free; a player-race unit heals only while a completed food store of its race
    /// stands, and each pulse then eats food. (The earlier draft rule "a player's unit never
    /// heals" is superseded by the food-store gate; the old test protected that draft.)
    #[test]
    fn the_world_heals_free_figures_and_the_food_gate_gates_a_player_race_unit() {
        use crate::figure::{figure_flags, Cell};
        use crate::job::JobTable;
        use crate::map::MapGrid;
        use crate::rts::construction::{building_flags, BuildingRecord};
        use crate::rts::goods::good;
        let mut w = crate::world::World::new(MapGrid::flat(16), JobTable::from_millis(&[]));
        let mut hurt = figure(1, 25, 25);
        hurt.stats.life.used = 5;
        hurt.cell = Cell::new(3, 3);
        let mut dead = hurt.clone();
        dead.flags |= figure_flags::DEAD;
        // An owned figure of the avatar's race 0: not a player race, so it heals free.
        let mut unit = hurt.clone();
        unit.owner = 1;
        unit.unit_id = 7;
        // A player's human worker with no food store: no heal.
        let mut worker = hurt.clone();
        worker.owner = 1;
        worker.race = 1;
        worker.job.task = 11;
        w.insert(65, hurt);
        w.insert(66, dead);
        w.insert(67, unit);
        w.insert(1, worker);
        w.tick = 64; // the step makes it 65: figure 65's pulse
        w.step(&mut crate::world::GridPlanner);
        assert_eq!(w.figure(65).unwrap().stats.life.used, 4);
        w.tick = 65;
        w.step(&mut crate::world::GridPlanner);
        assert_eq!(
            w.figure(66).unwrap().stats.life.used,
            5,
            "the dead do not heal"
        );
        w.tick = 66;
        w.step(&mut crate::world::GridPlanner);
        assert_eq!(
            w.figure(67).unwrap().stats.life.used,
            4,
            "a race-0 owned figure heals free"
        );
        w.tick = 0;
        w.step(&mut crate::world::GridPlanner);
        assert_eq!(
            w.figure(1).unwrap().stats.life.used,
            5,
            "no food store, no heal"
        );
        // With a completed human food store (kind 8) and food, the worker heals and eats.
        w.rts.records.insert(
            2,
            BuildingRecord {
                cell: Cell::new(9, 9),
                owner: 1,
                kind: 8,
                flags: building_flags::COMPLETE,
                // A standing store: the life word the engine's records carry (+0x11).
                health: 100,
                ..BuildingRecord::default()
            },
        );
        w.rts.stocks.get_mut(1).add(0, good::FOOD, 1);
        w.tick = 0;
        w.step(&mut crate::world::GridPlanner);
        assert_eq!(w.figure(1).unwrap().stats.life.used, 4, "the store heals");
        assert_eq!(
            w.rts.stocks.get(1).amount(0, good::FOOD),
            0,
            "the pulse ate"
        );
        // The fraction carries: the next pulse heals without another unit (7281*2 < 65536).
        w.tick = 0;
        w.step(&mut crate::world::GridPlanner);
        assert_eq!(w.figure(1).unwrap().stats.life.used, 3);
        assert_eq!(w.rts.stocks.get(1).amount(0, good::FOOD), 0);
        // A store that fell still feeds while its record waits for the teardown: the gate reads
        // the owner's building list and the complete bit (+0xC bit 1) only, not the life word
        // (0x00728080) - where `PlayerHasBuiltBuilding`'s count does skip a zero-life slot
        // (0x006D72C0, SCRIPT-02-38). Two engine queries, two rules.
        if let Some(record) = w.rts.records.get_mut(&2) {
            record.health = 0;
        }
        w.rts.stocks.get_mut(1).add(0, good::FOOD, 1);
        w.tick = 0;
        w.step(&mut crate::world::GridPlanner);
        assert_eq!(
            w.figure(1).unwrap().stats.life.used,
            2,
            "a fallen store still feeds"
        );
        assert_eq!(
            w.count_player_buildings(1, 8, true),
            0,
            "the count skips the zero-life record"
        );
    }

    /// RTS-01-117 (SIM-11): no proximity heal. A wounded worker of a player race heals nothing
    /// beside a claimed monument of its own player - the monument's slot timer heals the slot's
    /// power (RTS-01-04), not a figure - and with no completed food store of its race it heals
    /// nothing anywhere. Only the food gate's pulse heals it (FIG-STAT-09).
    #[test]
    fn a_figure_beside_a_claimed_monument_with_no_food_store_heals_nothing() {
        use crate::figure::Cell;
        use crate::job::JobTable;
        use crate::map::MapGrid;
        use crate::rts::{Monument, SpecialObject};
        let mut w = crate::world::World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        let mut worker = figure(1, 25, 25);
        worker.owner = 1;
        worker.race = 1;
        worker.job.task = 11;
        worker.cell = Cell::new(10, 10);
        worker.stats.life.used = 5;
        worker.stats.mana.used = 5;
        w.insert(1, worker);
        // A claimed human monument (0x303, the player's own) right beside the worker, at full
        // power - nothing about it heals a figure.
        let special = SpecialObject {
            id: 3,
            kind: 0x303,
            cell: Cell::new(10, 12),
            angle: 0,
            capacity: 4,
        };
        let mut monument = Monument::placed(&special);
        monument.owner = 1;
        w.rts.monuments.insert(3, monument);
        w.tick = 0;
        w.step(&mut crate::world::GridPlanner);
        assert_eq!(
            w.figure(1).unwrap().stats.life.used,
            5,
            "the monument heals no figure, and there is no food store"
        );
        assert_eq!(w.figure(1).unwrap().stats.mana.used, 5);
    }
}
