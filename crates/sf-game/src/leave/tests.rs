// SPDX-License-Identifier: GPL-3.0-or-later
//! The removal pass (CAMPAIGN-01-24): what leaves the map, what stays, what the player's slot
//! keeps for the next visit.

use super::*;
use crate::campaign::PendingRespawn;
use crate::figure::{figure_flags, KIND_AVATAR};
use crate::job::JobTable;
use crate::map::MapGrid;
use crate::rts::construction::{building_flags, BuildingRecord};
use crate::rts::good;
use crate::rts::monument::Monument;
use crate::rts::objects::SpecialObject;
use crate::world::ClaimedMonument;
use crate::{Cell, World};

const PLAYER: u16 = 1;

fn world() -> World {
    let jobs = JobTable::from_millis(&[]);
    World::new(MapGrid::flat(64), jobs)
}

fn avatar(w: &mut World, owner: u16) -> u16 {
    let slot = w.spawn_figure(0, Cell::new(3, 3), owner).expect("slot");
    w.figure_mut(slot).expect("figure").job.task = KIND_AVATAR;
    slot
}

fn figure(w: &mut World, owner: u16, cell: Cell, npc_id: u32) -> u16 {
    let slot = w.spawn_figure(0, cell, owner).expect("slot");
    let f = w.figure_mut(slot).expect("figure");
    // A plain player figure is not the avatar-shaped kind (`is_avatar`: unit-less, race 0):
    // the player's bare units are race 1, as the trace's workers are.
    f.race = 1;
    f.npc_id = npc_id;
    slot
}

fn stone(w: &mut World, id: u16, kind: u16, owner: u16) -> u16 {
    let mut m = Monument::placed(&SpecialObject {
        id,
        kind,
        cell: Cell::new(10 + id, 10),
        angle: 0,
        capacity: 0,
    });
    m.owner = owner;
    m.power = 300;
    m.power_max = 500;
    m.exit = Some(Cell::new(12, 12));
    w.rts.monuments.insert(id, m);
    id
}

fn building(w: &mut World, id: u16, owner: u16, cell: Cell) {
    w.rts.records.insert(
        id,
        BuildingRecord {
            cell,
            owner,
            kind: 13,
            race: 1,
            flags: building_flags::COMPLETE | building_flags::WORKING,
            health: 100,
            life_current_max: 100,
            life_max: 100,
            ..BuildingRecord::default()
        },
    );
}

/// The carry leaves with the avatar; the stones are freed (power 1/1), the units the last stone
/// of a place made die and count as lost, the base falls without a loss count, and the player's
/// slot starts over.
#[test]
fn leaving_frees_the_stones_fells_the_base_and_resets_the_slot() {
    let mut w = world();
    w.tick = 40;
    let av = avatar(&mut w, PLAYER);
    w.figure_mut(av).expect("avatar").unit_id = 77;
    // A monument with a bound place and the unit the place keeps alive.
    let stone_id = stone(&mut w, 7, 0x303, PLAYER);
    w.rts.bound_places.insert(stone_id, vec![3]);
    let bound = figure(&mut w, PLAYER, Cell::new(6, 6), 0);
    w.figure_mut(bound).expect("bound unit").board_place = 3;
    w.figure_mut(bound).expect("bound unit").stats.life.base = 10;
    // A bindstone of the player, a monument of another player.
    let bindstone = stone(&mut w, 8, 0x301, PLAYER);
    let other = stone(&mut w, 9, 0x303, 2);
    // Buildings: the player's stands, another of the player's falls already, another player's stands.
    building(&mut w, 101, PLAYER, Cell::new(20, 20));
    building(&mut w, 102, PLAYER, Cell::new(22, 20));
    w.rts.falling.insert(102, 900);
    w.figure_mut(av).expect("avatar");
    w.rts.records.get_mut(&102).expect("record").health = 100;
    building(&mut w, 103, 2, Cell::new(24, 20));
    // The slot's state before the leave.
    w.rts.stocks.get_mut(PLAYER).add(0, good::WOOD, 70);
    w.rts.banks.insert(PLAYER, 3);
    w.rts.production_workers.insert((PLAYER, 0, 0), 2);
    w.rts.army_level.insert((PLAYER, 0), 4);
    w.rts.upgrades.entry(PLAYER).or_default().insert(7, 1);
    w.rts.midnight.insert(PLAYER, Vec::new());
    w.rts.power.insert(PLAYER, (3_000, 9_000));
    let mut food = w.regen_food().clone();
    food.insert(PLAYER, [5, 6]);
    w.set_regen_food(food);
    w.heroes.summoned.insert((PLAYER, 0), 7);
    w.claimed_monuments.push(ClaimedMonument {
        cell: Cell::new(5, 5),
        player: PLAYER,
    });
    w.claimed_monuments.push(ClaimedMonument {
        cell: Cell::new(6, 6),
        player: 2,
    });
    w.respawns.push(PendingRespawn {
        player: PLAYER,
        due: 99,
        requested: false,
    });
    w.foreign_bind_points.insert(
        PLAYER,
        vec![crate::campaign::BindPoint::at(1, Cell::new(1, 1))],
    );
    w.rts.selection_sites.insert(101);

    let dep = w.leave_map(PLAYER, &[]).expect("the avatar left");

    // The carry: the avatar's figure and the statistics as they stand after the stone's kills.
    assert_eq!(dep.carry.figure.unit_id, 77);
    assert_eq!(
        dep.carry.stats.as_ref().map(|s| s.lost_units),
        Some(1),
        "the unit killed with its place is a loss"
    );
    assert_eq!(
        dep.carry.stats.as_ref().map(|s| s.buildings_lost),
        Some(0),
        "a leaving base counts no lost building"
    );
    assert!(w.figure(av).is_none(), "the avatar left the table");
    assert!(w.figure(bound).is_none(), "the place's unit died and went");
    assert!(dep.freed.contains(&av) && dep.freed.contains(&bound));
    assert!(dep.freed.windows(2).all(|p| p[0] < p[1]), "{:?}", dep.freed);

    // The stones.
    for id in [stone_id, bindstone] {
        let m = w.rts.monuments.get(&id).expect("monument kept");
        assert_eq!((m.owner, m.power, m.power_max, m.exit), (0, 1, 1, None));
    }
    assert!(
        !w.rts.bound_places.contains_key(&stone_id),
        "the bound list is emptied"
    );
    let m = w.rts.monuments.get(&other).expect("other monument");
    assert_eq!((m.owner, m.power, m.power_max), (2, 300, 500));

    // The buildings.
    let fallen = w.rts.records.get(&101).expect("ruin kept");
    assert_eq!(fallen.health, 0);
    assert_eq!(fallen.flags & building_flags::WORKING, 0);
    assert_eq!(w.rts.falling.get(&101), Some(&(w.tick + 60)));
    assert!(!w.rts.selection_sites.contains(&101));
    assert_eq!(w.rts.records.get(&102).map(|r| r.health), Some(100));
    assert_eq!(
        w.rts.falling.get(&102),
        Some(&900),
        "the fall keeps its countdown"
    );
    assert_eq!(w.rts.records.get(&103).map(|r| r.health), Some(100));
    assert!(!w.rts.falling.contains_key(&103));
    assert_eq!(w.rts.fallen_count, 0);
    assert!(
        !w.rts
            .events
            .iter()
            .any(|e| matches!(e, crate::rts::RtsEvent::Fallen { .. })),
        "no fall notice is queued"
    );
    assert!(w.rts.events.is_empty() && w.handlers.events.is_empty() && w.heroes.events.is_empty());

    // The slot starts over, with the zeroes written.
    assert_eq!(w.rts.stocks.get(PLAYER).amount(0, good::WOOD), 0);
    assert_eq!(w.rts.banks.get(&PLAYER), Some(&0));
    assert!(!w
        .rts
        .production_workers
        .keys()
        .any(|(p, _, _)| *p == PLAYER));
    assert!(!w.rts.army_level.keys().any(|(p, _)| *p == PLAYER));
    assert!(!w.rts.upgrades.contains_key(&PLAYER));
    assert!(!w.rts.midnight.contains_key(&PLAYER));
    assert_eq!(w.rts.power.get(&PLAYER), Some(&(POWER_MAX, POWER_MAX)));
    assert_eq!(w.regen_food().get(&PLAYER), Some(&[0, 0]));
    assert!(!w.heroes.summoned.keys().any(|(p, _)| *p == PLAYER));
    assert_eq!(w.claimed_monuments.len(), 1);
    assert_eq!(w.claimed_monuments[0].player, 2);
    assert!(w.respawns.is_empty());
    assert!(!w.foreign_bind_points.contains_key(&PLAYER));
}

/// The figure loop: a living script unit with an NPC id goes to owner 0, the player's other
/// figures (living without an id, dead, waiting) leave the table, the NotPersistant figures the
/// caller lists leave too, whoever owns them.
#[test]
fn figures_with_an_npc_id_belong_to_nobody_and_the_rest_leave() {
    let mut w = world();
    let av = avatar(&mut w, PLAYER);
    let script_unit = figure(&mut w, PLAYER, Cell::new(4, 4), 42);
    let plain = figure(&mut w, PLAYER, Cell::new(5, 4), 0);
    let dead = figure(&mut w, PLAYER, Cell::new(6, 4), 43);
    w.figure_mut(dead).expect("dead").flags |= figure_flags::DEAD;
    let waiting = figure(&mut w, PLAYER, Cell::new(7, 4), 44);
    w.figure_mut(waiting).expect("waiting").flags |= figure_flags::RESERVED_ONLY;
    // A script spawn's NotPersistant figure (owned by nobody, flagged in the host's list).
    let marked = figure(&mut w, 0, Cell::new(8, 4), 0);
    w.figure_mut(marked).expect("marked").flags |= 0x4000_0000;
    // The player's own marked figure with an npc id is handed over like any other: the engine
    // reads the flag only on figures the player does not own.
    let marked_mine = figure(&mut w, PLAYER, Cell::new(10, 4), 45);
    // A figure that is not the player's and not listed stays.
    let theirs = figure(&mut w, 0, Cell::new(9, 4), 0);

    let dep = w.leave_map(PLAYER, &[marked, marked_mine]).expect("left");
    let unit = w.figure(script_unit).expect("the script unit stays");
    assert_eq!(unit.owner, 0);
    assert_eq!(unit.npc_id, 42);
    for slot in [plain, dead, waiting, marked] {
        assert!(w.figure(slot).is_none(), "slot {slot} left");
        assert!(dep.freed.contains(&slot), "slot {slot} is reported freed");
    }
    assert!(w.figure(av).is_none());
    assert!(!dep.freed.contains(&script_unit));
    assert_eq!(w.figure(marked_mine).map(|f| f.owner), Some(0));
    assert!(w.figure(theirs).is_some());
    let mut expected = vec![av, plain, dead, waiting, marked];
    expected.sort_unstable();
    assert_eq!(dep.freed, expected);
}

/// Without another player's seat the AI strategies stop: the clans of the strategy AI go vacant
/// without a race, the members keep their clan byte, and the next entry rebuilds them. With a
/// second player's avatar present nothing of that happens.
#[test]
fn the_ai_stops_only_when_no_other_seat_is_left() {
    for other_seat in [false, true] {
        let mut w = world();
        avatar(&mut w, PLAYER);
        let unit = figure(&mut w, PLAYER, Cell::new(4, 4), 42);
        w.ai.member_of.insert(unit, 4);
        w.ai.vacant.insert(4, 3);
        w.ai.first_trigger = false;
        w.ai.rebuild_pending = false;
        if other_seat {
            avatar(&mut w, 2);
        }
        let _ = w.leave_map(PLAYER, &[]).expect("left");
        let f = w.figure(unit).expect("script unit stays");
        if other_seat {
            assert_eq!(w.ai.member_of.get(&unit), Some(&4));
            assert_eq!(w.ai.vacant.get(&4), Some(&3));
            assert!(!w.ai.rebuild_pending && !w.ai.first_trigger);
        } else {
            assert_eq!(f.clan, 4, "the member keeps its clan byte for the rebuild");
            assert!(!w.ai.member_of.contains_key(&unit));
            assert_eq!(w.ai.vacant.get(&4), Some(&0), "vacant, no race");
            assert!(w.ai.rebuild_pending && w.ai.first_trigger);
        }
    }
}

/// A world without the player's avatar changes nothing.
#[test]
fn no_avatar_changes_nothing() {
    let mut w = world();
    let unit = figure(&mut w, PLAYER, Cell::new(4, 4), 0);
    building(&mut w, 101, PLAYER, Cell::new(20, 20));
    assert!(w.leave_map(PLAYER, &[]).is_none());
    assert!(w.figure(unit).is_some());
    assert_eq!(w.rts.records.get(&101).map(|r| r.health), Some(100));
    assert!(w.rts.falling.is_empty());
}

/// The same world left twice leaves the same way: the pass is deterministic.
#[test]
fn the_same_world_leaves_the_same_way() {
    let build = || {
        let mut w = world();
        w.tick = 30;
        avatar(&mut w, PLAYER);
        figure(&mut w, PLAYER, Cell::new(4, 4), 42);
        figure(&mut w, PLAYER, Cell::new(5, 4), 0);
        stone(&mut w, 7, 0x303, PLAYER);
        building(&mut w, 101, PLAYER, Cell::new(20, 20));
        w.rts.stocks.get_mut(PLAYER).add(0, good::WOOD, 70);
        w
    };
    let (mut a, mut b) = (build(), build());
    let left = a.leave_map(PLAYER, &[]).expect("a");
    let right = b.leave_map(PLAYER, &[]).expect("b");
    assert_eq!(left.freed, right.freed);
    assert_eq!(a.sync_hash(), b.sync_hash());
    assert_eq!(a.rts.falling, b.rts.falling);
}

/// A standing picture put back for the view (the portal's flight) restores the base and the
/// units without the avatar.
#[test]
fn the_standing_picture_keeps_the_map_for_the_eye() {
    let mut w = world();
    let av = avatar(&mut w, PLAYER);
    let unit = figure(&mut w, PLAYER, Cell::new(4, 4), 42);
    building(&mut w, 101, PLAYER, Cell::new(20, 20));
    let picture = w.standing_picture(PLAYER);
    let _ = w.leave_map(PLAYER, &[]).expect("left");
    w.show_again(picture);
    assert!(w.figure(av).is_none(), "the avatar stepped through");
    assert!(w.figure(unit).is_some(), "the script unit stands again");
    assert_eq!(w.rts.records.get(&101).map(|r| r.health), Some(100));
    assert!(w.rts.falling.is_empty());
}
