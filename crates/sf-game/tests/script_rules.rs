// SPDX-License-Identifier: GPL-3.0-or-later
//! The rules behind SCRIPT-02-06's conditions and actions: the player's stock, buildings,
//! ability slots and unit caps. They are the world's own, so the pump only reads them.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::buildings::Building;
use sf_game::rts::construction::BuildingRecord;
use sf_game::rts::goods::{good, side_of_race};
use sf_game::{Cell, Figure, JobTable, MapGrid, World};

fn world() -> World {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let mut hero = Figure {
        owner: 1,
        cell: Cell::new(32, 32),
        race: 1,
        ..Figure::default()
    };
    hero.job.task = sf_game::figure::KIND_AVATAR;
    world.insert(1, hero);
    world
}

#[test]
fn player_has_resource_reads_the_side_stock_and_transfer_gives_and_takes() {
    let mut w = world();
    let side = side_of_race(1);
    assert_eq!(w.stock_amount(1, side, good::WOOD), 0);
    assert_eq!(w.transfer_good(1, side, good::WOOD, 40, true), 40);
    assert_eq!(w.stock_amount(1, side, good::WOOD), 40);
    assert_eq!(w.transfer_good(1, side, good::WOOD, 15, false), 15);
    assert_eq!(w.stock_amount(1, side, good::WOOD), 25);
    // Taking more than the purse holds moves only what is there (TransferResource Take).
    assert_eq!(w.transfer_good(1, side, good::WOOD, 100, false), 25);
    assert_eq!(w.stock_amount(1, side, good::WOOD), 0);
}

#[test]
fn player_has_built_building_counts_the_players_buildings_once() {
    let mut w = world();
    w.buildings.insert(
        7,
        Building {
            cell: Cell::new(10, 10),
            owner: 1,
            kind: 13,
        },
    );
    w.rts.records.insert(
        7,
        BuildingRecord {
            cell: Cell::new(10, 10),
            owner: 1,
            kind: 13,
            flags: sf_game::rts::construction::building_flags::COMPLETE,
            // The life word (+0x11) a real record has: the engine skips a slot whose life is 0
            // (0x006D72C0), so a record without one is a ruin, not a building.
            health: 12,
            ..BuildingRecord::default()
        },
    );
    w.rts.records.insert(
        8,
        BuildingRecord {
            cell: Cell::new(20, 20),
            owner: 1,
            kind: 13,
            health: 12,
            ..BuildingRecord::default()
        },
    );
    w.buildings.insert(
        8,
        Building {
            cell: Cell::new(20, 20),
            owner: 1,
            kind: 13,
        },
    );
    // A third, an npc's, and a fourth type.
    w.buildings.insert(
        9,
        Building {
            cell: Cell::new(30, 30),
            owner: 0,
            kind: 13,
        },
    );
    w.buildings.insert(
        10,
        Building {
            cell: Cell::new(40, 40),
            owner: 1,
            kind: 2,
        },
    );
    assert_eq!(
        w.count_player_buildings(1, 13, true),
        1,
        "one complete of 13"
    );
    assert_eq!(w.count_player_buildings(1, 13, false), 2, "two started");
    assert_eq!(w.count_player_buildings(1, 2, false), 1);
    assert_eq!(w.count_player_buildings(2, 13, false), 0);
    // The engine's slot test (0x006D72C0): a record whose life word (+0x11) is 0 is not counted,
    // whether or not its owner word still names the player - a fallen building holds its slot
    // until the teardown, and a save can carry one (`buildings.rs`'s `building_fallen`), so the
    // count must read the life and not the owner alone. Both flags' readings: a complete record
    // and a started one.
    w.rts.records.insert(
        16,
        BuildingRecord {
            cell: Cell::new(50, 50),
            owner: 1,
            kind: 13,
            flags: sf_game::rts::construction::building_flags::COMPLETE,
            health: 0,
            ..BuildingRecord::default()
        },
    );
    w.buildings.insert(
        16,
        Building {
            cell: Cell::new(50, 50),
            owner: 1,
            kind: 13,
        },
    );
    w.rts.records.insert(
        17,
        BuildingRecord {
            cell: Cell::new(51, 51),
            owner: 1,
            kind: 13,
            health: 0,
            ..BuildingRecord::default()
        },
    );
    assert_eq!(
        w.count_player_buildings(1, 13, true),
        1,
        "a complete ruin is not a built building"
    );
    assert_eq!(
        w.count_player_buildings(1, 13, false),
        2,
        "a zero-life record of either state is not counted"
    );
}

#[test]
fn change_building_owner_and_race_reach_both_tables() {
    let mut w = world();
    w.buildings.insert(
        3,
        Building {
            cell: Cell::new(9, 9),
            owner: 0,
            kind: 2,
        },
    );
    w.rts.records.insert(
        3,
        BuildingRecord {
            cell: Cell::new(9, 9),
            owner: 0,
            kind: 2,
            race: 1,
            // The handler (0x006D8B00) refuses a record whose life word (+0x11) is 0; a default
            // record has 0 there, a standing building does not.
            health: 1,
            ..BuildingRecord::default()
        },
    );
    assert!(w.change_building_owner(Cell::new(9, 9), 1));
    assert_eq!(w.buildings.get(3).map(|b| b.owner), Some(1));
    assert_eq!(w.rts.records.get(&3).map(|r| r.owner), Some(1));
    assert!(w.change_building_race(Cell::new(9, 9), 6));
    assert_eq!(w.rts.records.get(&3).map(|r| r.race), Some(6));
    assert!(
        !w.change_building_owner(Cell::new(1, 1), 1),
        "nothing there"
    );
}

#[test]
fn a_handed_over_tower_gives_its_shooter_the_new_owner_and_no_other_worker() {
    // SCRIPT-01-62: 0x006D8B00 walks the building's figure list for the tower flag only.
    use sf_game::figure::{figure_flags, Figure};
    let mut w = world();
    w.buildings.insert(
        3,
        Building {
            cell: Cell::new(9, 9),
            owner: 0,
            kind: 2,
        },
    );
    let mut archer = Figure {
        owner: 0,
        building: 3,
        ..Figure::default()
    };
    archer.flags |= figure_flags::TOWER;
    w.insert(5, archer);
    w.insert(
        6,
        Figure {
            owner: 0,
            building: 3,
            ..Figure::default()
        },
    );
    assert!(w.change_building_owner(Cell::new(9, 9), 1));
    assert_eq!(w.figure(5).unwrap().owner, 1, "the shooter follows");
    assert_eq!(w.figure(6).unwrap().owner, 0, "a plain worker does not");
}

#[test]
fn player_has_skill_reads_the_ten_ability_slots() {
    let mut w = world();
    assert!(!w.has_skill(1, 1, 0, 1));
    w.xp.set_abilities(1, vec![[1, 0, 2], [7, 1, 1], [0xFF; 3]]);
    assert!(w.has_skill(1, 1, 0, 1));
    assert!(w.has_skill(1, 1, 0, 2));
    assert!(!w.has_skill(1, 1, 0, 3));
    assert!(w.has_skill(1, 7, 1, 1));
    assert!(!w.has_skill(1, 7, 0, 1));
    assert!(!w.has_skill(1, 0xFF, 0xFF, 0), "an empty slot is no skill");
}

#[test]
fn is_unit_limit_reads_the_army_and_worker_caps() {
    let mut w = world();
    assert_eq!(w.unit_limit(1, 0), 10, "army level 0");
    assert_eq!(w.unit_limit(1, 1), 20, "no headquarters: 20 workers");
    w.rts.army_level.insert((1, side_of_race(1) as u8), 2);
    assert_eq!(w.unit_limit(1, 0), 20, "army level 2");
    w.buildings.insert(
        1,
        Building {
            cell: Cell::new(5, 5),
            owner: 1,
            kind: 2,
        },
    );
    w.rts.records.insert(
        1,
        BuildingRecord {
            cell: Cell::new(5, 5),
            owner: 1,
            kind: 2,
            race: 1,
            flags: sf_game::rts::construction::building_flags::COMPLETE,
            ..BuildingRecord::default()
        },
    );
    assert_eq!(w.unit_limit(1, 1), 30, "a small headquarters");
    assert_eq!(w.unit_limit(2, 0), 0, "a player without a figure");
}
