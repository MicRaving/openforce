// SPDX-License-Identifier: GPL-3.0-or-later
//! The world-reading conditions the Greyfell machines wait on (SCRIPT-01-T3): buildings in a
//! circle, the size of a clan, the time of day and the player's items.
//!
//! Each function states the engine's rule for one condition class; the pump decides when it is
//! read (SCRIPT-01-13) and applies the negation.

use sf_game::buildings::OwnerFilter;
use sf_game::daytime;
use sf_game::figure::{figure_flags, Cell};
use sf_game::World;

/// `BuildingInRangeCircle{X, Y, Range, Owner, BuildingId}` (0x008E7570): a live building of
/// the accepted owner side, and of type `BuildingId` unless that is 0, stands within `Range` of
/// (X, Y) by the engine's distance estimate. An owner value outside 0..=2 matches nothing.
pub fn building_in_range(world: &World, x: u16, y: u16, range: u16, owner: u32, kind: u8) -> bool {
    let Some(owner) = OwnerFilter::from_script(owner) else {
        return false;
    };
    world
        .buildings
        .any_in_circle(Cell::new(x, y), range, owner, kind)
}

/// `ClanMember{Clan, Size}` (`IsClanSize`, 0x008E78F0): at least `Size` figures of the clan are
/// in the world. A figure counts when its slot is used (owner not 0xFFFF), it is neither dead
/// nor reserved-only (flags 0x08, 0x02) and its clan byte (record +509) equals `Clan`.
pub fn clan_size(world: &World, clan: u8) -> u32 {
    let skip = figure_flags::DEAD | figure_flags::RESERVED_ONLY;
    let count = world
        .figures()
        .filter(|(_, f)| !f.is_free() && f.flags & skip == 0 && f.clan == clan)
        .count();
    u32::try_from(count).unwrap_or(u32::MAX)
}

/// `TimeOfDay{start, frame}` (0x008E43D0): the clock (seconds of the game day) lies in
/// `[start, start + frame)`; a negative frame wraps over midnight. The clock runs with the world
/// tick (`sf_game::daytime`).
pub fn time_of_day(tick: u64, start: f32, frame: f32) -> bool {
    daytime::in_window(daytime::seconds_of_day(tick, None), start, frame)
}

/// `FigureHasHealth{NpcId, Percent}` (slot 3 0x008E7ED0): the figure's current life, as a
/// 16-bit value, is below `Percent` of its maximum (`current < percent * max / 100`, integer
/// division). The Lua helper clamps Percent to 1..=100, so "has health 90" is "at most 90 %".
pub fn has_health(figure: &sf_game::Figure, percent: u8) -> bool {
    let life = figure.stats.life;
    let max = u32::from(life.max());
    let current = u32::from(life.current() as u16);
    current < u32::from(percent) * max / 100
}

/// `FigureHasMana{NpcId, Percent}` (slot 3 0x008E7FD0): the current mana (`max - used`, 16
/// bits) is below `Percent * max / 100`, as [`has_health`] for life.
pub fn has_mana(figure: &sf_game::Figure, percent: u8) -> bool {
    let mana = figure.stats.mana;
    let max = u32::from(mana.max());
    let current = u32::from(mana.current() as u16);
    current < u32::from(percent) * max / 100
}

/// `FigureNotInRangeCircle{NpcId, X, Y, Range}` (slot 3 0x008E8470): the figure is in the
/// table and its cell is *outside* the circle (squared distance greater than `range` squared).
/// A figure that is not there answers false, not true.
pub fn outside_circle(a: Cell, b: Cell, range: u16) -> bool {
    !within_circle(a, b, range)
}

/// `ClanLevel{Clan, Level}` (slot 3 0x008E7750): the levels of the clan's live figures (slot
/// used, neither DEAD nor RESERVED_ONLY, clan byte equal) add up to at least `Level`.
pub fn clan_level(world: &World, clan: u8) -> u32 {
    let skip = figure_flags::DEAD | figure_flags::RESERVED_ONLY;
    world
        .figures()
        .filter(|(_, f)| !f.is_free() && f.flags & skip == 0 && f.clan == clan)
        .map(|(_, f)| u32::from(f.level))
        .sum()
}

/// `EnemyUnitInRangeCircle{X, Y, Range, NpcId, UnitId}` (slot 3 0x008E7BC0): seen from the
/// source figure (the player's avatar for npc 0, else the npc), a live figure that is hostile
/// to it (the battle rules' relation, FIG-JOB-T3) stands within `Range` of (X, Y) by the
/// distance estimate, and has unit `UnitId` unless that is 0. No source, or no battle rules,
/// finds nothing.
pub fn enemy_in_circle(world: &World, source: u16, centre: Cell, range: u16, unit: u16) -> bool {
    let (Some(src), Some(rules)) = (world.figure(source), world.battle.as_ref()) else {
        return false;
    };
    let skip = figure_flags::DEAD | figure_flags::RESERVED_ONLY;
    world.figures().any(|(i, f)| {
        i != source
            && !f.is_free()
            && f.flags & skip == 0
            && sf_game::path::heuristic(f.cell, centre) <= u32::from(range)
            && (unit == 0 || f.unit_id == unit)
            && rules.hostile(src, f, |m| world.master_race(m), |o| world.clan_of(o))
    })
}

/// The attribute `PlayerHasAttrib` names (`Stat` 1..=7, the scripts' `StatAgility` ...): the
/// record order of the seven base attributes (0x008E9580 reads the blocks at +0x2E, +0x34,
/// +0x3A, +0x48, +0x56, +0x5E, +0x64).
pub fn script_stat(stat: u32) -> Option<sf_game::stats::AttributeId> {
    use sf_game::stats::AttributeId as A;
    Some(match stat {
        1 => A::Agility,
        2 => A::Charisma,
        3 => A::Dexterity,
        4 => A::Intelligence,
        5 => A::Stamina,
        6 => A::Strength,
        7 => A::Wisdom,
        _ => return None,
    })
}

/// `PlayerHasAttrib{Stat, Value, BaseStatOnly}` (slot 3 0x008E9580): the avatar's attribute is at
/// least `Value`: its base when `BaseStatOnly` is set, else its maximum with equipment and buffs.
pub fn has_attribute(avatar: &sf_game::Figure, stat: u32, value: u32, base_only: bool) -> bool {
    let Some(id) = script_stat(stat) else {
        return false;
    };
    let block = avatar.stats.get(id);
    let have = if base_only { block.base } else { block.max() };
    u32::from(have) >= value
}

/// The circle test of `FigureInRangeCircle` and `FigureInRangeNpc` (0x008E80D0, 0x008E81F0):
/// the squared distance of the two cells is at most `range` squared.
pub fn within_circle(a: Cell, b: Cell, range: u16) -> bool {
    let dx = u32::from(a.x.abs_diff(b.x));
    let dy = u32::from(a.y.abs_diff(b.y));
    dx * dx + dy * dy <= u32::from(range) * u32::from(range)
}

/// The figure kinds `PlayerUnitInRange` asks for (`FigureAvatar`, `FigureHero`, `FigureRest`,
/// `FigureAll`, SCRIPT-01-20).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FigureKind {
    Avatar,
    Hero,
    Rest,
    All,
}

impl FigureKind {
    pub fn from_script(kind: u32) -> FigureKind {
        match kind {
            0 => FigureKind::Avatar,
            1 => FigureKind::Hero,
            2 => FigureKind::Rest,
            _ => FigureKind::All,
        }
    }
}

/// The job record's creation-task byte of the avatar and of a hero (record +2 of the current
/// job; 0x006C4DD0).
const TASK_AVATAR: u8 = 10;
const TASK_HERO: u8 = 9;

/// `PlayerUnitInRange{X, Y, Range, FigureType}` (`CGdsPlayerFigureInRangeCircle`, slot 3
/// 0x008E9360): the tile iterator in circle mode (the distance estimate `long + short*13/32 <=
/// Range`, as `BuildingInRangeCircle`) finds a figure that has an owner and is of the asked kind:
/// the avatar (creation task 10), a hero (task 9), any other (neither), or any. A rune hero and a
/// worker are built without a unit row as the avatar is, so "no unit" is no mark of the avatar
/// (SCRIPT-02-03: QUEST-005, the seven `FigureAvatar` quest steps). The avatar the sim builds and
/// the one a save restores carry task 10; only a world that has no figure of that task for the
/// player at all (a hand-built test world) falls back to the shape `experience::is_avatar`
/// states: unit-less, race 0, not a hero.
pub fn player_figure_in_range(world: &World, centre: Cell, range: u16, kind: FigureKind) -> bool {
    let marked = world
        .figures()
        .any(|(_, f)| !f.is_free() && f.owner != 0 && f.job.task == TASK_AVATAR);
    world.figures().any(|(_, f)| {
        if f.is_free() || f.owner == 0 {
            return false;
        }
        if sf_game::path::heuristic(f.cell, centre) > u32::from(range) {
            return false;
        }
        let task = f.job.task;
        let avatar =
            task == TASK_AVATAR || (!marked && f.unit_id == 0 && f.race == 0 && task != TASK_HERO);
        let hero = task == TASK_HERO;
        match kind {
            FigureKind::Avatar => avatar,
            FigureKind::Hero => hero,
            FigureKind::Rest => !avatar && !hero,
            FigureKind::All => true,
        }
    })
}

/// `IsMonumentInUse{X, Y, Range}` (`CGdsMonumentOccupied`, slot 3 0x008E9010): one of the
/// monuments a player (1..=199, only players that are in the game) holds stands within `Range`
/// of (X, Y) by the distance estimate `long + short*13/32`. The world's claims are
/// `World::claimed_monuments`.
pub fn monument_occupied(world: &World, centre: Cell, range: u16) -> bool {
    world.claimed_monuments.iter().any(|m| {
        (1..200).contains(&m.player) && sf_game::path::heuristic(m.cell, centre) <= u32::from(range)
    })
}

/// Where `InventoryLookup` searches (`kGt*`, `EquipmentAvatar/Hero/All`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ItemSearch {
    /// The avatar's sixteen equipment slots.
    Avatar,
    /// The equipment of the player's heroes.
    Heroes,
    /// Everything the player owns: the inventory and what avatar and heroes wear.
    All,
}

impl ItemSearch {
    pub fn from_script(mode: u32) -> ItemSearch {
        match mode {
            0 => ItemSearch::Avatar,
            1 => ItemSearch::Heroes,
            _ => ItemSearch::All,
        }
    }
}

/// What `InventoryLookup` asks the game (the request 0x1F7A, answered by 0x00629D30): how many
/// of `item` the player has in the searched places. For `Avatar` and `Heroes` the engine
/// answers 0 or 1 (the item is worn or not); for `All` it counts.
///
/// [`EquippedItems`] answers from what the world models; another source (one that also knows
/// the heroes, say) implements this trait and is handed to [`crate::ScriptApi::set_item_source`].
pub trait ItemSource {
    fn count(&self, world: &World, item: u16, search: ItemSearch) -> u32;
}

/// The items the world knows of: what the avatar wears, the heroes' worn sets (`World::heroes`) and
/// the backpack of the avatar's player (`World::loot`, LOOT-01). `Avatar` answers 0/1 from the
/// avatar's slots, `Heroes` 0/1 from the heroes' sets, `All` counts all three.
#[derive(Clone, Copy, Debug, Default)]
pub struct EquippedItems;

impl ItemSource for EquippedItems {
    fn count(&self, world: &World, item: u16, search: ItemSearch) -> u32 {
        if item == 0 {
            return 0;
        }
        let Some(avatar) = crate::pump::avatar_figure(world) else {
            return 0;
        };
        let worn = avatar.equipment.iter().filter(|&&e| e == item).count();
        let worn = u32::try_from(worn).unwrap_or(u32::MAX);
        // The heroes' worn sets (DB `0x7DA`, characters 1..: `k + 1` is the hero of board place
        // `k`), what a summoned hero wears and what a waiting one carries on the board
        // (HERO-01-11) - the tutorial's `PlayerHasItem{Equipment = EquipmentHero}` gates read
        // this store (SCRIPT-02, state 31).
        let heroes = world
            .heroes
            .equipment
            .iter()
            .filter(|((player, character), _)| *player == avatar.owner && *character != 0)
            .flat_map(|(_, worn)| worn.iter())
            .filter(|&&e| e == item)
            .count();
        let heroes = u32::try_from(heroes).unwrap_or(u32::MAX);
        match search {
            // Modes 0 and 1 answer 0 or 1 (0x00629D30).
            ItemSearch::Avatar => worn.min(1),
            ItemSearch::Heroes => heroes.min(1),
            // Mode 2 counts what the player owns. A hero's worn gear is part of it, as it is for
            // the `TransferItem` take, which runs the same scope-2 find (SCRIPT-02-04; the
            // engine's mode 2 sums the category store and the six worn sets, SCRIPT-01-82).
            ItemSearch::All => {
                let carried = world
                    .loot
                    .inventory(avatar.owner)
                    .map_or(0, |bag| bag.count(item));
                worn.saturating_add(carried).saturating_add(heroes)
            }
        }
    }
}

/// `InventoryLookup{ItemId, _, Equipment, Amount}` (0x008E3DD0): the answer is at least
/// `Amount`. (The second constructor word, 1 for `PlayerHasItem` and 0 for `PlayerHasNotItem`,
/// is stored but not read by the test.)
pub fn inventory_lookup(
    items: &dyn ItemSource,
    world: &World,
    item: u16,
    search: ItemSearch,
    amount: u32,
) -> bool {
    items.count(world, item, search) >= amount
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use sf_game::buildings::Building;
    use sf_game::{Figure, JobTable, MapGrid};

    fn world() -> World {
        World::new(MapGrid::flat(64), JobTable::from_millis(&[]))
    }

    /// QUEST-005 / SCRIPT-004: `PlayerUnitInRange{FigureType = FigureAvatar}` asks for the avatar
    /// (creation task 10) only; a rune hero (task 9) and a worker, both unit-less like the
    /// avatar, are no avatar. Before: every unit-less owned figure was one.
    #[test]
    fn a_hero_or_worker_in_the_circle_is_not_the_avatar() {
        let mut w = world();
        let centre = Cell::new(30, 30);
        let far = Cell::new(2, 2);
        let figure = |cell: Cell, task: u8, race: u8| Figure {
            owner: 1,
            cell,
            race,
            unit_id: 0,
            job: sf_game::job::JobRecord {
                task,
                ..Default::default()
            },
            ..Figure::default()
        };
        // The avatar stands away; a hero and a worker stand in the circle.
        w.insert(1, figure(far, TASK_AVATAR, 0));
        w.insert(2, figure(centre, TASK_HERO, 0));
        w.insert(3, figure(Cell::new(31, 30), 12, 1));
        assert!(!player_figure_in_range(&w, centre, 4, FigureKind::Avatar));
        assert!(player_figure_in_range(&w, centre, 4, FigureKind::Hero));
        assert!(player_figure_in_range(&w, centre, 4, FigureKind::Rest));
        // The avatar steps in.
        w.figure_mut(1).unwrap().cell = Cell::new(29, 30);
        assert!(player_figure_in_range(&w, centre, 4, FigureKind::Avatar));
    }

    /// A hand-built world with no figure of task 10 keeps the shape fallback.
    #[test]
    fn an_unmarked_world_reads_the_unitless_race_zero_figure_as_the_avatar() {
        let mut w = world();
        let centre = Cell::new(30, 30);
        w.insert(
            1,
            Figure {
                owner: 1,
                cell: centre,
                unit_id: 0,
                race: 0,
                ..Figure::default()
            },
        );
        assert!(player_figure_in_range(&w, centre, 2, FigureKind::Avatar));
    }

    #[test]
    fn clan_size_counts_live_members_only() {
        let mut w = world();
        for (i, flags) in [(1u16, 0u32), (2, figure_flags::DEAD), (3, 0)] {
            w.insert(
                i,
                Figure {
                    owner: 0,
                    clan: 27,
                    flags,
                    ..Figure::default()
                },
            );
        }
        w.insert(
            4,
            Figure {
                owner: 0,
                clan: 26,
                ..Figure::default()
            },
        );
        assert_eq!(clan_size(&w, 27), 2);
        assert_eq!(clan_size(&w, 26), 1);
    }

    #[test]
    fn buildings_are_found_by_owner_side() {
        let mut w = world();
        w.buildings.insert(
            1,
            Building {
                cell: Cell::new(192, 166),
                owner: 0,
                kind: 3,
            },
        );
        assert!(building_in_range(&w, 192, 166, 3, 0, 0));
        assert!(!building_in_range(&w, 192, 166, 3, 1, 0));
        assert!(!building_in_range(&w, 192, 166, 3, 7, 0));
    }

    #[test]
    fn the_heroes_search_answers_from_the_heroes_worn_sets() {
        // The tutorial's state-31 gate: `PlayerHasItem{Equipment = EquipmentHero}` reads the
        // heroes' worn sets (DB `0x7DA`, characters 1..), not the avatar's.
        let mut w = world();
        w.insert(
            1,
            Figure {
                owner: 1,
                cell: Cell::new(10, 10),
                equipment: {
                    let mut e = [0; 16];
                    e[0] = 693;
                    e
                },
                ..Figure::default()
            },
        );
        let mut worn = [0; 16];
        worn[1] = 693;
        worn[2] = 2325;
        w.heroes.equipment.insert((1, 1), worn);
        let mut other = [0; 16];
        other[0] = 2325;
        // Another player's hero does not count.
        w.heroes.equipment.insert((2, 1), other);
        assert_eq!(EquippedItems.count(&w, 693, ItemSearch::Heroes), 1);
        assert_eq!(EquippedItems.count(&w, 2325, ItemSearch::Heroes), 1);
        assert_eq!(EquippedItems.count(&w, 3265, ItemSearch::Heroes), 0);
        // The avatar's own worn copy answers the Avatar search, not the Heroes one.
        assert_eq!(EquippedItems.count(&w, 693, ItemSearch::Avatar), 1);
        // QUEST-006: `PlayerHasItem` defaults to the all-scope; a quest item only a hero wears
        // (2325) is found there, as the avatar's own (693 counts the avatar's and the hero's).
        assert_eq!(EquippedItems.count(&w, 2325, ItemSearch::All), 1);
        assert_eq!(EquippedItems.count(&w, 693, ItemSearch::All), 2);
        assert_eq!(EquippedItems.count(&w, 3265, ItemSearch::All), 0);
    }

    #[test]
    fn the_greyfell_torch_window() {
        // TimeOfDay{05:00, 14 h}: day from 05:00 to 19:00. Tick 0 is 07:00, tick 8911 21:51.
        assert!(time_of_day(0, 18_000.0, 50_400.0));
        assert!(!time_of_day(8_911, 18_000.0, 50_400.0));
    }
}
