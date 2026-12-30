// SPDX-License-Identifier: GPL-3.0-or-later
//! The race-extension table (chunk 2037, RACE-NEW): the headquarters, monument object and rune
//! race the engine hard-codes for the six shipped races, read from a race table when one is
//! present. The shipped database carries no 2037, so its catalogue's values are the hard-coded
//! ones byte for byte.
//!
//! Fixture-only tests run everywhere; the last pins the shipped `GameData.cff` and skips when
//! the install is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::Path;
use std::sync::Arc;

use common::install_root;
use sf_data::Database;
use sf_game::heroes::{rune_race_of, HeroCatalog, RuneBoard, HERO_SLOTS};
use sf_game::rts::catalog::{
    RaceDef, RtsCatalog, BUILDING_EXTENSION, DEFAULT_RACE_DEFS, RACE_BODY_EXTENSION,
    RACE_EXTENSION, UNIT_EXTENSION, UPGRADE_EXTENSION,
};
use sf_game::rts::monument::{Monument, ProductionItem, HEADQUARTERS};
use sf_game::rts::objects::{monument_race, SpecialObject};
use sf_game::{Cell, World};

/// A ChunkFile **v2** image — the schema `GameData.cff` uses (12-byte descriptors).
fn cff(chunks: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    for (id, version, payload) in chunks {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(payload);
    }
    out
}

/// An 8-byte 2037 record: `{Race u8, HeadSmall u8, HeadMedium u8, HeadLarge u8,
/// MonumentObject u16, RuneRace u8}`.
fn race_row(race: u8, small: u8, medium: u8, large: u8, monument: u16, rune: u8) -> Vec<u8> {
    let mut r = vec![0u8; 8];
    r[0] = race;
    r[1] = small;
    r[2] = medium;
    r[3] = large;
    r[4..6].copy_from_slice(&monument.to_le_bytes());
    r[6] = rune;
    r
}

/// A 22-byte 2003 item: `{ItemID u16, ItemType1 u8, ItemType2 u8, StringID u16, CreoID u16, …}`.
fn item(id: u16, kind1: u8, kind2: u8, creo: u16) -> Vec<u8> {
    let mut r = vec![0u8; 22];
    r[0..2].copy_from_slice(&id.to_le_bytes());
    r[2] = kind1;
    r[3] = kind2;
    r[6..8].copy_from_slice(&creo.to_le_bytes());
    r
}

/// A 47-byte 2005 creature: `{CreoID u16, Level u16, Race u8, …, CastTime u32 @39}`.
fn creature(id: u16, level: u16, race: u8, spawn_ms: u32) -> Vec<u8> {
    let mut r = vec![0u8; 47];
    r[0..2].copy_from_slice(&id.to_le_bytes());
    r[2..4].copy_from_slice(&level.to_le_bytes());
    r[4] = race;
    r[39..43].copy_from_slice(&spawn_ms.to_le_bytes());
    r
}

/// The catalogue over a synthetic database.
fn catalog_of(chunks: &[(u16, u16, Vec<u8>)]) -> RtsCatalog {
    RtsCatalog::from_database(&Database::parse(&cff(chunks)).expect("fixture parses"))
}

#[test]
fn the_shipped_defaults_are_the_engine_tables_byte_for_byte() {
    let catalog = catalog_of(&[]);
    for def in DEFAULT_RACE_DEFS {
        assert_eq!(catalog.race_def(def.race), Some(def));
        let (small, medium, large) = def.headquarters;
        assert_eq!(
            HEADQUARTERS.get(usize::from(def.race) - 1),
            Some(&(small, medium, large)),
            "race {}: the default headquarters are the hard-coded ones",
            def.race
        );
        assert_eq!(
            catalog.race_of_monument(def.monument),
            monument_race(def.monument),
            "race {}: the default monument mapping is the hard-coded one",
            def.race
        );
        assert_eq!(
            monument_race(def.monument),
            Some(def.race),
            "race {}'s monument object",
            def.race
        );
    }
    // The six shipped monument kinds are exactly 0x303..=0x308; the seventh is free for a mod.
    for kind in 0x303..=0x308u16 {
        assert!(monument_race(kind).is_some());
    }
    assert!(monument_race(0x309).is_none());
    assert!(catalog.race_of_monument(0x309).is_none());
}

#[test]
fn a_race_row_overrides_its_race_and_adds_new_ones() {
    // A mod race 7 with its own headquarters, monument object and rune race; and a re-pointed
    // shipped race (the human headquarters become another trio, its monument stays the human one).
    let catalog = catalog_of(&[(
        RACE_EXTENSION,
        2,
        [
            race_row(7, 201, 202, 203, 0x309, 7),
            race_row(1, 5, 6, 7, 0x303, 2),
        ]
        .concat(),
    )]);
    assert_eq!(
        catalog.race_def(7),
        Some(RaceDef {
            race: 7,
            headquarters: (201, 202, 203),
            monument: 0x309,
            rune_race: 7,
            engine_race: 0,
        })
    );
    assert_eq!(catalog.headquarters(7), Some((201, 202, 203)));
    assert_eq!(catalog.race_of_monument(0x309), Some(7));
    assert_eq!(
        catalog.race_def(1).map(|d| d.headquarters),
        Some((5, 6, 7)),
        "the shipped race's re-pointed headquarters are read"
    );
    // The shipped races without a row keep their defaults (only race 1 was re-pointed).
    assert_eq!(catalog.race_def(2), Some(DEFAULT_RACE_DEFS[1]));
    assert_eq!(catalog.race_of_monument(0x304), Some(2));
    assert_eq!(catalog.race_of_monument(0x305), Some(3));
}

#[test]
fn a_seventh_runes_worker_comes_from_its_own_rune_race() {
    // A mod rune of rune race 7 whose creature is of race 7: the vote matches it, so the race's
    // worker is that creature. The shipped human rune keeps the human worker.
    let catalog = catalog_of(&[
        (
            2003,
            2,
            [item(6030, 2, 7, 601), item(781, 2, 1, 137)].concat(),
        ),
        (
            2005,
            2,
            [creature(601, 1, 7, 3000), creature(137, 1, 1, 3000)].concat(),
        ),
    ]);
    assert_eq!(catalog.worker_creature(7), 601);
    assert_eq!(catalog.worker_creature(1), 137);
    // A race with no rune falls back to the human worker creature, as without the table.
    assert_eq!(
        catalog.worker_creature(8),
        sf_game::rts::catalog::HUMAN_WORKER_CREATURE
    );
}

/// The shipped database carries no race-extension chunk (2037 is a gap id, 2037 the original's
/// unit-action chunk), so its catalogue's race rows are exactly the hard-coded tables.
#[test]
fn corpus_the_shipped_databases_races_are_the_defaults() {
    let Some(install) = install_root() else {
        println!("skip: install absent");
        return;
    };
    let cff_path = install.join("data").join("GameData.cff");
    if !cff_path.is_file() {
        println!("skip: no GameData.cff under {}", install.display());
        return;
    }
    let db = Database::load(Path::new(&cff_path)).expect("the database parses");
    assert!(
        db.table(RACE_EXTENSION).is_none(),
        "the shipped database grew chunk {RACE_EXTENSION}: the defaults' source needs a re-read"
    );
    assert!(
        db.table(sf_game::rts::catalog::RACE_EXTENSION_LEGACY)
            .is_none(),
        "the shipped database grew chunk 2027, which the original reads as unit actions"
    );
    let catalog = RtsCatalog::from_database(&db);
    for def in DEFAULT_RACE_DEFS {
        assert_eq!(catalog.race_def(def.race), Some(def));
    }
}

/// DATA-01-15's migration: a mod written before round 25 carries its race rows in 2027. The
/// catalogue still reads them (so an old mod's races keep their headquarters, monument and rune
/// race), and a race the current table (2037) also names takes the current row.
#[test]
fn a_legacy_2027_race_row_is_read_and_the_current_table_wins() {
    let legacy = race_row(9, 200, 201, 202, 0x1000, 7);
    // Legacy alone: read.
    let catalog = catalog_of(&[(
        sf_game::rts::catalog::RACE_EXTENSION_LEGACY,
        1,
        legacy.clone(),
    )]);
    assert_eq!(
        catalog.race_def(9).map(|d| d.headquarters),
        Some((200, 201, 202)),
        "the legacy row is the race's own"
    );
    // Both tables name race 9: the current table's row is the one that plays.
    let current = race_row(9, 210, 211, 212, 0x1001, 8);
    let catalog = catalog_of(&[
        (sf_game::rts::catalog::RACE_EXTENSION_LEGACY, 1, legacy),
        (RACE_EXTENSION, 1, current),
    ]);
    assert_eq!(
        catalog.race_def(9).map(|d| d.headquarters),
        Some((210, 211, 212)),
        "2037 wins over the legacy 2027 row"
    );
    // A race only the legacy table names still reads beside a current row for another race.
    let other = race_row(10, 220, 221, 222, 0x1002, 9);
    let legacy9 = race_row(9, 200, 201, 202, 0x1000, 7);
    let catalog = catalog_of(&[
        (sf_game::rts::catalog::RACE_EXTENSION_LEGACY, 1, legacy9),
        (RACE_EXTENSION, 1, other),
    ]);
    assert_eq!(catalog.race_def(9).map(|d| d.monument), Some(0x1000));
    assert_eq!(catalog.race_def(10).map(|d| d.monument), Some(0x1002));
}

/// A faction's row names its engine race in the record's last byte (FACTION-01); the building
/// extension (chunk 2033) names the shipped building each of its own plays. A shipped race stays
/// its own engine race whatever its row says.
#[test]
fn a_factions_engine_race_and_engine_buildings_are_read() {
    let mut copy = race_row(9, 200, 201, 202, 0x1000, 7);
    copy[7] = 1;
    let mut shipped = race_row(2, 41, 42, 43, 0x304, 3);
    shipped[7] = 5;
    let ext: Vec<u8> = [(210u16, 4u16), (211, 5)]
        .iter()
        .flat_map(|(id, engine)| [id.to_le_bytes(), engine.to_le_bytes()].concat())
        .collect();
    let catalog = catalog_of(&[
        (RACE_EXTENSION, 2, [copy, shipped].concat()),
        (BUILDING_EXTENSION, 2, ext),
    ]);
    assert_eq!(catalog.engine_race(9), 1);
    assert_eq!(
        catalog.engine_race(2),
        2,
        "a shipped race is its own engine race"
    );
    assert_eq!(catalog.engine_building(210), 4);
    assert_eq!(catalog.engine_building(211), 5);
    assert_eq!(catalog.engine_building(4), 4);
    assert_eq!(catalog.engine_monument(0x1000), 0x303);
    assert_eq!(catalog.engine_rune_race(7), 1);
}

/// The unit- and upgrade-extension rows (chunks 2034/2035, FACTION-01): a faction's unit and
/// upgrade name the shipped rows whose art and family they play, in both directions.
#[test]
fn a_factions_units_and_upgrades_name_their_engine_rows() {
    let unit = |id: u16, race: u8, engine: u16| {
        let mut r = vec![0u8; 5];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2] = race;
        r[3..5].copy_from_slice(&engine.to_le_bytes());
        r
    };
    let upgrade = |id: u16, engine: u16| {
        let mut r = vec![0u8; 4];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2..4].copy_from_slice(&engine.to_le_bytes());
        r
    };
    // A 23-byte 2029 building: `{BuildingID u16, RaceID u8, WorkerPlaces, MaxWorkers,
    // LifePoints u16, ..}`.
    let building = |id: u16, race: u8, life: u16| {
        let mut r = vec![0u8; 23];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2] = race;
        r[4..6].copy_from_slice(&life.to_le_bytes());
        r
    };
    // The copied upgrades are hosted by the copied large headquarters (2029 54, race 7), and a
    // 2036 row of 90 bytes carries `{UpgradeID u16, BuildingID u16, .., ProductionTime u32}`.
    let upgrade_row = |id: u16, building: u16| {
        let mut r = vec![0u8; 90];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2..4].copy_from_slice(&building.to_le_bytes());
        r[86..90].copy_from_slice(&100u32.to_le_bytes());
        r
    };
    // The race row makes race 7 a faction (a race the table names); its engine race is 1.
    let mut copy = race_row(7, 50, 51, 54, 0x1000, 7);
    copy[7] = 1;
    let catalog = catalog_of(&[
        (RACE_EXTENSION, 1, copy),
        (2029, 1, building(54, 7, 1800)),
        (2036, 2, [upgrade_row(55, 54), upgrade_row(62, 54)].concat()),
        (
            UNIT_EXTENSION,
            2,
            [unit(11, 7, 1099), unit(7, 7, 543)].concat(),
        ),
        (
            UPGRADE_EXTENSION,
            2,
            [upgrade(55, 1), upgrade(62, 43)].concat(),
        ),
    ]);
    assert_eq!(catalog.engine_unit(11), 1099);
    assert_eq!(catalog.own_unit(7, 1099), 11);
    assert_eq!(catalog.engine_unit(7), 543);
    assert_eq!(catalog.own_unit(7, 543), 7);
    assert_eq!(catalog.engine_upgrade(55), 1);
    assert_eq!(catalog.own_upgrade(7, 43), 62);
    // A row for another race does not answer, and a shipped race owns no copy.
    assert_eq!(catalog.own_unit(8, 1099), 1099);
    assert_eq!(catalog.own_upgrade(8, 43), 43);
    assert_eq!(catalog.engine_unit(12), 12);
    assert_eq!(catalog.engine_upgrade(56), 56);
}

/// The shipped database carries no chunk 2033 either: every translation of the faction layer is
/// the identity there, which keeps the six races byte-identical (FACTION-01).
#[test]
fn corpus_the_shipped_database_translates_every_race_and_building_to_itself() {
    let Some(install) = install_root() else {
        println!("skip: install absent");
        return;
    };
    let cff_path = install.join("data").join("GameData.cff");
    if !cff_path.is_file() {
        println!("skip: no GameData.cff under {}", install.display());
        return;
    }
    let db = Database::load(Path::new(&cff_path)).expect("the database parses");
    for chunk in [BUILDING_EXTENSION, UNIT_EXTENSION, UPGRADE_EXTENSION] {
        assert!(db.table(chunk).is_none(), "chunk {chunk}");
    }
    let catalog = RtsCatalog::from_database(&db);
    for race in 0..=u8::MAX {
        assert_eq!(catalog.engine_race(race), race);
        assert!(!catalog.is_mod_faction(race));
    }
    for kind in 0..=u8::MAX {
        assert_eq!(catalog.engine_building(kind), kind);
        for race in 1..=6 {
            assert_eq!(catalog.own_building(race, kind), kind);
        }
    }
    for unit in 0..=u16::MAX {
        assert_eq!(catalog.engine_unit(unit), unit);
        assert_eq!(catalog.own_unit(7, unit), unit);
        assert_eq!(catalog.engine_upgrade(unit), unit);
        assert_eq!(catalog.own_upgrade(7, unit), unit);
    }
    assert!(catalog.unit_engine.is_empty());
    assert!(catalog.unit_race.is_empty());
    assert!(catalog.upgrade_engine.is_empty());
    for kind in 0x300..=0x30Au16 {
        assert_eq!(catalog.engine_monument(kind), kind);
    }
    for rune in 0..=u8::MAX {
        assert_eq!(catalog.engine_rune_race(rune), rune);
    }
    assert_eq!(catalog.factions().len(), 6);
    // The six races' worker runes keep the engine's own numbering (RTS-01-02): the rune-race
    // read is the identity on the shipped data, so the board and the monument take the same item
    // as before chunk 2037 (AI-PLAN D11).
    for race in 1..=6 {
        assert_eq!(catalog.rune_race(race), rune_race_of(race), "race {race}");
    }
}

/// RACE-NEW 33 / AI-PLAN D11: a race's worker runes carry its row's `RuneRace`. A copied faction
/// names its own (a free value above 6) whatever its `EngineRace` is; the six shipped races keep
/// the engine's numbering; a race neither the table nor the engine names has none.
#[test]
fn a_races_rune_race_is_its_rows_else_the_engine_numbering() {
    let mut copy = race_row(9, 200, 201, 202, 0x1000, 8);
    copy[7] = 1;
    let catalog = catalog_of(&[(RACE_EXTENSION, 1, copy)]);
    for race in 1..=6u8 {
        assert_eq!(
            catalog.rune_race(race),
            rune_race_of(race),
            "the shipped race {race} keeps the engine's rune numbering"
        );
    }
    assert_eq!(
        catalog.rune_race(9),
        Some(8),
        "the row's RuneRace, not the race number (9) nor its engine race's (1)"
    );
    assert_eq!(catalog.rune_race(7), None, "no row, not an engine race");
    assert_eq!(catalog.rune_race(0), None);
}

/// A copied faction whose `RuneRace` (8) differs from its `EngineRace`'s numbering (1): its
/// monument makes the worker of the **board's** rune of rune race 8, not of the item table's
/// lowest worker rune (the fallback of HERO-01-03; AI-PLAN D11). The board item names the level-3
/// creature, the item table's vote the level-1 one, so the figure tells them apart.
#[test]
fn a_copied_factions_monument_makes_the_workers_of_its_boards_rune() {
    let mut copy = race_row(9, 200, 201, 202, 0x1000, 8);
    copy[7] = 1;
    let db = Database::parse(&cff(&[
        (RACE_EXTENSION, 1, copy),
        (
            2005,
            2,
            [creature(601, 1, 9, 3000), creature(602, 3, 9, 3000)].concat(),
        ),
        (
            2003,
            4,
            [
                item(6030, 2, 8, 601),
                item(6031, 2, 8, 602),
                item(6130, 3, 8, 601),
                item(6131, 3, 8, 602),
            ]
            .concat(),
        ),
    ]))
    .expect("the kit parses");
    let mut world = World::new(
        sf_game::MapGrid::flat(16),
        sf_game::JobTable::from_millis(&[]),
    );
    world.rts.catalog = Some(Arc::new(RtsCatalog::from_database(&db)));
    world.heroes.catalog = Some(Arc::new(HeroCatalog::from_database(&db)));
    assert_eq!(world.rune_race(9), Some(8), "the row's rune race");
    let special = SpecialObject {
        id: 9000,
        kind: 0x1000,
        cell: Cell::new(8, 8),
        angle: 0,
        capacity: 6,
    };
    let mut monument = Monument::placed(&special);
    monument.owner = 1;
    world.rts.monuments.insert(special.id, monument);

    // No board item: the race's lowest worker rune of the item table (creature 601, level 1).
    let fallback = world
        .queue_production(1, special.id, ProductionItem::Worker)
        .expect("a worker without a board rune");
    assert_eq!(
        world.figure(fallback).map(|f| (f.race, f.level)),
        Some((9, 1)),
        "the item table's fallback"
    );

    // The board carries the race's level-3 worker rune: its creature is the worker's.
    world.heroes.boards.insert(
        1,
        RuneBoard {
            heroes: [0; HERO_SLOTS],
            workers: [0, 0, 6131, 0, 0, 0],
        },
    );
    assert_eq!(world.worker_item(1, 9), Some(6131));
    let from_board = world
        .queue_production(1, special.id, ProductionItem::Worker)
        .expect("a worker from the board's rune");
    assert_eq!(
        world.figure(from_board).map(|f| (f.race, f.level)),
        Some((9, 3)),
        "the board's rune creature, not the fallback"
    );
}

/// A race's own chunk-2038 worker body pair overrides the engine race's hard-coded one; a race
/// without a row (and every shipped race) keeps the engine pair byte for byte.
#[test]
fn a_race_body_row_overrides_the_engine_worker_body() {
    let mut copy = race_row(7, 200, 201, 202, 0x1000, 7);
    copy[7] = 6;
    let mut body = vec![0u8; 5];
    body[0] = 7;
    body[1..3].copy_from_slice(&453u16.to_le_bytes());
    body[3..5].copy_from_slice(&499u16.to_le_bytes());
    let catalog = catalog_of(&[(RACE_EXTENSION, 1, copy), (RACE_BODY_EXTENSION, 1, body)]);
    assert_eq!(catalog.worker_body(7), Some((453, 499)));
    assert_eq!(
        catalog.worker_body(6),
        Some((476, 477)),
        "the shipped dark elf keeps its engine bodies"
    );
}

/// An orphan shipped board item for building 105 (`ui_oth_dummy`, race 1) must not claim the
/// board slot of the mod's own building 105 (race 7): the later real row wins, so the copied
/// faction's build button draws its own picture instead of the red-cross dummy.
#[test]
fn a_mods_board_item_wins_over_an_orphan_shipped_row() {
    let mut orphan = vec![0u8; 22];
    orphan[0..2].copy_from_slice(&2321u16.to_le_bytes());
    orphan[2] = 9; // BUILDING_BOARD
    orphan[3] = 1; // item race 1
    orphan[10..12].copy_from_slice(&105u16.to_le_bytes());
    let mut real = vec![0u8; 22];
    real[0..2].copy_from_slice(&20u16.to_le_bytes());
    real[2] = 9;
    real[3] = 7; // the mod race's rune race
    real[10..12].copy_from_slice(&105u16.to_le_bytes());
    let mut building = vec![0u8; 23];
    building[0..2].copy_from_slice(&105u16.to_le_bytes());
    building[2] = 7; // RaceID
    let catalog = catalog_of(&[(2003, 2, [orphan, real].concat()), (2029, 0, building)]);
    assert_eq!(
        catalog.plans.building_board(105),
        Some(20),
        "the mod's real board item, not the orphan 2321"
    );
}
