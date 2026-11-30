// SPDX-License-Identifier: GPL-3.0-or-later
//! RTS-01-10 / RTS-01-41: a building's level, and the life its level gives (round 23, lane
//! rts-p1-23).
//!
//! The add `0x006D6A80` takes a level argument and hands it to `0x006DABB0`, which writes the
//! record's level byte (`+0x33`) and sets `life_max = LifePoints * HealthFactor(level) / 100`
//! (2029's `LifePoints`, chunk 2048's `HealthFactor` through `0x0066F0B0`, both 16-bit). A placed
//! building takes the level of the first figure of the player's selection list (`0x006FBE11`
//! reads `0x006A29E0`'s list's first entry and its level byte `0x006792B0`). A map's starting
//! building takes it from chunk `0x0B` (`0x006DA6E0`: versions 2 and 3 carry it at `+9`, version
//! 1 places level 1). The add's complete-and-unpaid branch (a map placement) sets the life and
//! its current maximum to that scaled `life_max`; a site still starts at life 1 and reaches
//! `life_max + 1` on completion (RTS-01-11).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::{corpus_map, install_root, job_table};
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::catalog::RtsCatalog;
use sf_game::{Cell, Figure, JobTable, MapGrid, World};

/// A player's idle worker at `cell` at `level`.
fn spawn_worker(world: &mut World, cell: Cell, level: u8) -> u16 {
    let mut f = Figure {
        owner: 1,
        race: 1,
        cell,
        ..Figure::default()
    };
    f.level = level;
    f.job.id = sf_game::job::JobId::NOTHING;
    f.job.task = sf_game::rts::task::WORKER;
    let slot = world.free_slot().unwrap();
    world.insert(slot, f);
    slot
}

/// One hut of 200 life (2029 `LifePoints`) and the level table's factors the tests use
/// (chunk 2048: level 1 100, 3 154, 6 234; FIG-STAT-05).
fn test_catalog() -> RtsCatalog {
    let mut catalog = RtsCatalog::default();
    for (level, factor) in [(1u8, 100u16), (3, 154), (6, 234)] {
        catalog.health_factor.insert(level, factor);
    }
    catalog.buildings.insert(
        4,
        sf_game::rts::BuildingDef {
            id: 4,
            race: 1,
            life: 200,
            max_workers: 1,
            cost: Vec::new(),
            ..sf_game::rts::BuildingDef::default()
        },
    );
    catalog
}

/// The life of `LifePoints` points at `level`: `LifePoints * HealthFactor / 100`, truncated.
#[test]
fn the_level_table_scales_a_buildings_life() {
    let catalog = test_catalog();
    assert_eq!(catalog.health_factor(1), 100);
    assert_eq!(catalog.health_factor(3), 154);
    assert_eq!(catalog.health_factor(6), 234);
    assert_eq!(catalog.building_life(2029, 1), 2029);
    // 2029 * 154 = 312_466; / 100 = 3124 (the engine's 32-bit divide truncates).
    assert_eq!(catalog.building_life(2029, 3), 3124);
    // 2029 * 234 = 474_786; / 100 = 4747.
    assert_eq!(catalog.building_life(2029, 6), 4747);
    // A level without a row reads as level 1 in ours (the engine's lookup yields 0; no map in
    // the corpus places a level outside 1..=40).
    assert_eq!(catalog.building_life(200, 0), 200);
    assert_eq!(catalog.building_life(200, 60), 200);
}

/// 0x006FBE11: the add's level argument is the level of the **first** figure of the player's
/// selection list, not the best builder's and not level 1.
#[test]
fn a_building_takes_the_level_of_the_first_figure_in_the_selection() {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.rts.catalog = Some(Arc::new(test_catalog()));
    let veteran = spawn_worker(&mut world, Cell::new(10, 10), 6);
    let novice = spawn_worker(&mut world, Cell::new(12, 10), 1);

    let site = Cell::new(20, 20);
    let a = world
        .place_building(1, 4, site, 0, &[veteran, novice])
        .expect("the site is free");
    let r = &world.rts.records[&a];
    assert_eq!(r.level, 6, "the selection's first figure is the veteran");
    assert_eq!(r.life_max, 468, "200 * 234 / 100");
    assert_eq!(r.health, 1, "a site starts at life 1 (RTS-01-11)");
    assert_eq!(r.life_current_max, 1);
    world.complete_building(a);
    assert_eq!(
        world.rts.records[&a].health, 469,
        "completion gives life_max + 1 (0x006E4020)"
    );

    let b = world
        .place_building(1, 4, Cell::new(30, 30), 0, &[novice, veteran])
        .expect("the site is free");
    let r = &world.rts.records[&b];
    assert_eq!(r.level, 1);
    assert_eq!(r.life_max, 200, "level 1's factor 100 gives the row's life");

    // A selected **hero** at the head of the list counts like any figure: the add reads the list's
    // first entry, not its first worker (0x006FBE11 -> `(*list)[0]`); only the workers build.
    let mut hero = Figure {
        owner: 1,
        race: 1,
        cell: Cell::new(14, 10),
        ..Figure::default()
    };
    hero.level = 6;
    hero.job.task = 9;
    let hero_slot = world.free_slot().unwrap();
    world.insert(hero_slot, hero);
    let d = world
        .place_building(1, 4, Cell::new(50, 50), 0, &[hero_slot, novice])
        .expect("the site is free");
    let r = &world.rts.records[&d];
    assert_eq!(r.level, 6, "the hero's level, not the worker's");
    assert_eq!(r.life_max, 468, "200 * 234 / 100");
    assert_eq!(
        world.figure(hero_slot).map(|f| f.building),
        Some(0),
        "the hero takes no builder job; only the worker walks to the site"
    );

    // No selection (a script or a tool): the add places level 1.
    let c = world
        .place_building(1, 4, Cell::new(40, 40), 0, &[])
        .expect("the site is free");
    assert_eq!(world.rts.records[&c].level, 1);
    assert_eq!(world.rts.records[&c].life_max, 200);
}

/// RTS-01-41: a map's starting buildings take the chunk-0x0B level byte (`+9`) and the life it
/// gives. Leafshade's 35 placements are 34 at level 3 and one at level 6 (measured over the
/// corpus, `map/campaign/003_leafshade.map`).
#[test]
fn a_maps_buildings_take_their_chunk_0b_level_and_life() {
    let Some(install) = install_root() else {
        println!("skip: install absent");
        return;
    };
    let Some(path) = corpus_map("map/campaign/003_leafshade.map") else {
        println!("skip: corpus absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let doc = sf_map::MapDocument::load(&path).unwrap();
    let catalog = Arc::new(RtsCatalog::from_database(&db));
    let footprints = Arc::new(FootprintCatalog::from_database(&db));
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.init_rts(&doc, Some(catalog.clone()), Some(footprints.clone()));
    assert_eq!(world.buildings.len(), 35, "chunk 0x0B's records");

    let levels: BTreeMap<u8, usize> =
        world
            .rts
            .records
            .values()
            .fold(BTreeMap::new(), |mut m, r| {
                *m.entry(r.level).or_default() += 1;
                m
            });
    assert_eq!(levels.get(&3), Some(&34), "{levels:?}");
    assert_eq!(levels.get(&6), Some(&1), "{levels:?}");
    assert_eq!(catalog.health_factor(3), 154);
    assert_eq!(catalog.health_factor(6), 234);

    for (index, r) in &world.rts.records {
        let def = catalog
            .buildings
            .get(&r.kind)
            .expect("every map type has a 2029 row");
        assert_eq!(
            r.life_max,
            catalog.building_life(def.life, r.level),
            "building {index} kind {} level {}: the row's {} times the level's factor",
            r.kind,
            r.level,
            def.life
        );
        assert_eq!(
            r.health, r.life_max,
            "the map add sets the life to the scaled life_max (0x006D6A80's unpaid branch)"
        );
        assert_eq!(r.life_current_max, r.life_max);
    }
    // The scaled life is the level's, not the row's: every above-level building stands with
    // more than its type's LifePoints.
    let above: Vec<(u16, u8, u16)> = world
        .rts
        .records
        .iter()
        .filter(|(_, r)| r.level > 1)
        .map(|(i, r)| {
            (
                *i,
                r.level,
                catalog.buildings.get(&r.kind).map_or(0, |d| d.life),
            )
        })
        .collect();
    assert_eq!(above.len(), 35);
    for (index, level, row_life) in above {
        assert!(
            world.rts.records[&index].life_max > row_life,
            "building {index} level {level}: {} vs the row's {row_life}",
            world.rts.records[&index].life_max
        );
    }
    // The one level-6 placement and a level-3 one pin the two numbers the add multiplies: the
    // type row's LifePoints and the level's factor.
    assert_eq!(world.rts.records[&28].kind, 147);
    assert_eq!(world.rts.records[&28].level, 6);
    assert_eq!(world.rts.records[&28].life_max, 234, "147: 100 * 234 / 100");
    assert_eq!(world.rts.records[&1].kind, 108);
    assert_eq!(world.rts.records[&1].level, 3);
    assert_eq!(world.rts.records[&1].life_max, 308, "108: 200 * 154 / 100");
}

/// A version-1 chunk 0x0B record has no level byte: 0x006DA6E0 passes 1 to the add.
#[test]
fn a_version_1_map_places_level_1() {
    let mut doc = sf_map::MapDocument::default();
    let mut payload = Vec::new();
    payload.extend_from_slice(&20u16.to_le_bytes()); // x
    payload.extend_from_slice(&20u16.to_le_bytes()); // y
    payload.extend_from_slice(&0u16.to_le_bytes()); // angle
    payload.extend_from_slice(&0u16.to_le_bytes()); // owner
    payload.push(4); // type
    doc.chunks.push(sf_map::MapChunk {
        id: 0x0B,
        slot: 0,
        base_id: 0x0B,
        version: 1,
        flags: 0,
        payload,
    });
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.init_rts(&doc, Some(Arc::new(test_catalog())), None);
    let r = &world.rts.records[&1];
    assert_eq!(r.level, 1);
    assert_eq!(r.life_max, 200, "level 1's factor 100");
    assert_eq!(r.health, 200, "the map add starts at the scaled life_max");
    assert_eq!(r.life_current_max, 200);
}
