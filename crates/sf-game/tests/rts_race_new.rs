// SPDX-License-Identifier: GPL-3.0-or-later
//! A new race plays (RACE-NEW): a mod race kit — race row, buildings, a worker rune whose
//! creature is of the race, and a 2037 race-extension row naming its monument — claims a
//! monument of its own object kind, the monument builds a worker of the race, and the worker
//! raises the race's first building. Greyfell's grid and job table stand in for the map; the
//! catalogue is the synthetic kit, so no shipped row answers to the race. Skips without the
//! install (the grid and jobs come from it).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, install_root, job_table};
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::monument::ProductionItem;
use sf_game::rts::{objects::SpecialObject, RtsCatalog, RtsState};
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, StarterKit, UnitCatalog, World};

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

/// A 23-byte 2029 building: `{BuildingID u16, RaceID u8, WorkerPlaces @3, MaxWorkers @4,
/// LifePoints u16 @5, DependentBuildingID u16 @16}`.
fn building(id: u16, race: u8, life: u16, workers: u8, requires: u16) -> Vec<u8> {
    let mut r = vec![0u8; 23];
    r[0..2].copy_from_slice(&id.to_le_bytes());
    r[2] = race;
    r[3] = 2;
    r[4] = workers;
    r[5..7].copy_from_slice(&life.to_le_bytes());
    r[16..18].copy_from_slice(&requires.to_le_bytes());
    r
}

/// A 5-byte 2031 cost row: `{BuildingID u16, GoodID u8, Amount u16}`.
fn cost(building: u16, good: u8, amount: u16) -> Vec<u8> {
    let mut r = vec![0u8; 5];
    r[0..2].copy_from_slice(&building.to_le_bytes());
    r[2] = good;
    r[3..5].copy_from_slice(&amount.to_le_bytes());
    r
}

/// A 47-byte 2005 creature: `{CreoID u16, Level u16, Race @4, CastTime u32 @39}`.
fn creature(id: u16, level: u16, race: u8, spawn_ms: u32) -> Vec<u8> {
    let mut r = vec![0u8; 47];
    r[0..2].copy_from_slice(&id.to_le_bytes());
    r[2..4].copy_from_slice(&level.to_le_bytes());
    r[4] = race;
    // WalkSpeed i16 @29: a worker with the human's pace, so the build order is walked.
    r[29..31].copy_from_slice(&150i16.to_le_bytes());
    r[39..43].copy_from_slice(&spawn_ms.to_le_bytes());
    r
}

/// A 64-byte 2024 unit: `{UnitID u16, StringID @2, CreoID @4}`.
fn unit(id: u16, creo: u16) -> Vec<u8> {
    let mut r = vec![0u8; 64];
    r[0..2].copy_from_slice(&id.to_le_bytes());
    r[4..6].copy_from_slice(&creo.to_le_bytes());
    r
}

/// A 22-byte 2003 item: `{ItemID u16, ItemType1 @2, ItemType2 @3, CreoID @6}`.
fn item(id: u16, kind1: u8, kind2: u8, creo: u16) -> Vec<u8> {
    let mut r = vec![0u8; 22];
    r[0..2].copy_from_slice(&id.to_le_bytes());
    r[2] = kind1;
    r[3] = kind2;
    r[6..8].copy_from_slice(&creo.to_le_bytes());
    r
}

/// A 27-byte 2022 race row: `{CreoID u16, …, StringID u16 @7, Faction u16 @10}`.
fn race_row(race: u16) -> Vec<u8> {
    let mut r = vec![0u8; 27];
    r[0..2].copy_from_slice(&race.to_le_bytes());
    r[7..9].copy_from_slice(&9000u16.to_le_bytes());
    r[10..12].copy_from_slice(&13u16.to_le_bytes());
    r
}

/// An 8-byte 2037 race-extension row: `{Race u8, HeadSmall, HeadMedium, HeadLarge,
/// MonumentObject u16, RuneRace u8}`.
fn race_def_row(race: u8, small: u8, medium: u8, large: u8, monument: u16, rune: u8) -> Vec<u8> {
    let mut r = vec![0u8; 8];
    r[0] = race;
    r[1] = small;
    r[2] = medium;
    r[3] = large;
    r[4..6].copy_from_slice(&monument.to_le_bytes());
    r[6] = rune;
    r
}

/// The kit of a mod race 7: three headquarters buildings (small `201` first), their costs, its
/// worker creature `601` and unit `800`, the rune `6030` (rune race 7), the race row, and the
/// 2037 row that names monument object `0x309`.
fn race_kit_database(race: u8, kind: u16) -> sf_data::Database {
    // Race 7 keeps the original ids; a later race shifts every id by its distance from 7, so
    // several mod races can stand in one catalogue (the faction limit is the table, not 7).
    let n = u16::from(race - 7);
    let (b, creo) = (201 + 20 * n, 601 + 10 * n);
    let chunks = [
        (2022u16, 1u16, race_row(u16::from(race))),
        (
            2029,
            1,
            [
                building(b, race, 900, 6, 0),
                building(b + 1, race, 1300, 8, b),
                building(b + 2, race, 1800, 10, b + 1),
            ]
            .concat(),
        ),
        (2031, 1, [cost(b, 1, 30), cost(b + 1, 1, 50)].concat()),
        (2024, 1, unit(800 + n, creo)),
        (2005, 1, creature(creo, 1, race, 3000)),
        (2003, 1, item(6030 + n, 2, race, creo)),
        (
            sf_game::rts::catalog::RACE_EXTENSION,
            1,
            race_def_row(race, b as u8, (b + 1) as u8, (b + 2) as u8, kind, race),
        ),
    ];
    sf_data::Database::parse(&cff(&chunks)).expect("the kit parses")
}

/// The world: Greyfell's grid and jobs, the race 7 kit as the catalogue, and a monument of the
/// new race's own object kind `0x309` near the claim spot.
fn new_race_world(race: u8, kind: u16) -> Option<(World, u16)> {
    let install = install_root()?;
    let map = corpus_map("map/campaign/000_Greyfell.map")?;
    let grid = common::greyfell_grid()?;
    let shipped = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = Arc::new(UnitCatalog::from_database(&shipped));
    let doc = sf_map::MapDocument::load(&map).unwrap();

    let mut world = World::new(grid, job_table(&install));
    world.set_battle_rules(BattleRules::from_database(&shipped));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    // The catalogue is the kit's (plus the shipped footprints, whose plans the shipped buildings
    // use; the new race's buildings have none, which a placement without a plan tolerates).
    world.rts = RtsState::from_map(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&race_kit_database(
            race, kind,
        )))),
        Some(Arc::new(FootprintCatalog::from_database(&shipped))),
        60,
    );

    // A monument of the new race, on walkable ground near where Greyfell's hero claims (the
    // test scans for a cell with a sector: the engine's map has the walkable start region
    // around (193, 285), and a monument on a blocked cell cannot release its workers).
    let hero_at = Cell::new(193, 285);
    let cell = (-7i32..=7)
        .flat_map(|dx| (-7i32..=7).map(move |dy| (dx, dy)))
        .filter(|&(dx, dy)| dx.abs() + dy.abs() > 2)
        .filter_map(|(dx, dy)| {
            let c = Cell::new(
                u16::try_from(i32::from(hero_at.x) + dx).ok()?,
                u16::try_from(i32::from(hero_at.y) + dy).ok()?,
            );
            Some((
                dx.abs() + dy.abs(),
                c,
                world.grid.sector(c) != 0
                    && world
                        .grid
                        .cell(c)
                        .is_some_and(|s| s.flags & sf_game::map::cell_flags::BLOCKED == 0),
            ))
        })
        .find(|(_, _, ok)| *ok)
        .map(|(_, c, _)| c)
        .expect("a walkable cell for the new race's monument");
    let special = SpecialObject {
        id: 9000,
        kind,
        cell,
        angle: 0,
        capacity: 6,
    };
    let monument = sf_game::rts::monument::Monument::placed(&special);
    let id = monument.object;
    world.rts.monuments.insert(id, monument);

    // The claiming avatar (the race is the claimer's, not the monument's).
    let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), hero_at);
    hero.cell = hero_at;
    hero.owner = 1;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    Some((world, id))
}

/// The race-7 regression on the engine's seventh kind `0x309`.
#[test]
fn a_new_races_monument_builds_a_worker_and_the_worker_raises_its_first_building() {
    run_new_race(7, 0x309);
}

/// The faction limit is the race table, not seven: races 7, 8 and 9 each build, produce and raise.
#[test]
fn races_seven_eight_and_nine_build_and_produce_on_mod_monument_kinds() {
    for (race, kind) in [(7u8, 0x1000u16), (8, 0x1001), (9, 0x1002)] {
        run_new_race(race, kind);
    }
}

/// The dev menu's switches (docs/DEVMENU.md): fast production ends within a few ticks, and a
/// building whose requirement stands unmet can be placed while the requirements are waived.
#[test]
fn the_dev_switches_make_production_instant_and_waive_requirements() {
    let Some((mut world, monument)) = new_race_world(7, 0x1000) else {
        println!("skip: install or corpus absent");
        return;
    };
    world.claim_monument(1, monument).expect("claim");
    world
        .rts
        .stocks
        .get_mut(1)
        .add(sf_game::rts::goods::side_of_race(7), 1, 100_000);
    // Building 202 needs the small headquarters 201, which does not stand.
    assert_eq!(
        world.can_afford_building(1, 202),
        Err(sf_game::rts::PlaceError::MissingBuilding)
    );
    world.rts.dev_ignore_requirements.insert(1);
    assert_eq!(world.can_afford_building(1, 202), Ok(()));
    world.rts.dev_ignore_requirements.clear();
    // An army unit that needs the large headquarters and a wood producer.
    let mut catalog = (**world.rts.catalog.as_ref().unwrap()).clone();
    catalog.army.insert(
        800,
        sf_game::rts::catalog::ArmyUnitDef {
            unit_id: 800,
            creo_id: 601,
            cost: vec![(1, 10)],
            requires: vec![203],
            ..Default::default()
        },
    );
    world.rts.catalog = Some(Arc::new(catalog));
    let unit = ProductionItem::Unit(800);
    assert_eq!(
        world.queue_production(1, monument, unit),
        Err(sf_game::rts::monument::QueueError::MissingBuilding)
    );
    assert!(
        world.queue_production(1, monument, unit).is_err(),
        "still refused"
    );
    world.rts.dev_ignore_requirements.insert(1);
    assert!(
        world.queue_production(1, monument, unit).is_ok(),
        "the waived requirements let the unit through (costs still apply)"
    );
    world.rts.dev_ignore_requirements.clear();

    world.rts.dev_fast_build.insert(1);
    let figure = world
        .queue_production(1, monument, ProductionItem::Worker)
        .expect("queue a worker");
    let mut planner = GridPlanner;
    let mut produced_at = None;
    for tick in 0..12 {
        world.step(&mut planner);
        for e in world.rts.take_events() {
            if matches!(e, sf_game::rts::RtsEvent::Produced { figure: f, .. } if f == figure) {
                produced_at = Some(tick);
            }
        }
    }
    assert!(
        produced_at.is_some(),
        "the worker was produced within 12 ticks"
    );
}

fn run_new_race(race: u8, kind: u16) {
    let first = 201 + 20 * u16::from(race - 7);
    let Some((mut world, monument)) = new_race_world(race, kind) else {
        println!("skip: install or corpus absent");
        return;
    };
    // The monument is the race's: the claim reads its power from the race's headquarters row.
    world.claim_monument(1, monument).expect("claim");
    assert_eq!(
        world.rts.monuments[&monument].owner, 1,
        "the claim took the monument"
    );

    // The worker: the race's rune creature (601), so the figure is of the new race.
    let figure = world
        .queue_production(1, monument, ProductionItem::Worker)
        .expect("queue a worker");
    let mut out_race = None;
    let mut planner = GridPlanner;
    for _ in 0..200 {
        world.step(&mut planner);
        for e in world.rts.take_events() {
            if let sf_game::rts::RtsEvent::Produced { figure: f, .. } = e {
                let race = world.figure(f).map(|x| x.race);
                if f == figure {
                    out_race = race;
                }
            }
        }
        if out_race.is_some() {
            break;
        }
    }
    assert_eq!(
        out_race,
        Some(race),
        "the monument produced a worker of the new race"
    );

    // The released worker walks out and settles into job 1 (Nothing); give it the ticks.
    for _ in 0..600 {
        world.step(&mut planner);
        if world
            .figure(figure)
            .is_some_and(|f| f.job.id.0 <= sf_game::collision::STEP_ASIDE.0)
        {
            break;
        }
    }

    // The worker raises the race's first building: enough wood in the race's goods side, the
    // placement, the order, and the work (twice the 30-wood cost sum) runs to completion. The
    // site is the first free ground around the worker (its own sector, as the placement checks).
    let side = sf_game::rts::goods::side_of_race(race);
    world.rts.stocks.get_mut(1).add(side, 1, 100_000);
    let at = world
        .figure(figure)
        .map(|f| f.cell)
        .expect("the worker stands");
    println!(
        "worker stands at {:?} sector {}",
        (at.x, at.y),
        world.grid.sector(at)
    );
    let site = (-40i32..=40)
        .flat_map(|dx| (-40i32..=40).map(move |dy| (dx, dy)))
        .filter(|&(dx, dy)| dx.abs() + dy.abs() <= 40)
        .filter_map(|(dx, dy)| {
            let c = Cell::new(
                u16::try_from(i32::from(at.x) + dx).ok()?,
                u16::try_from(i32::from(at.y) + dy).ok()?,
            );
            world.site_free(first as u8, c, 0).then_some(c)
        })
        .find(|&c| world.grid.sector(c) == world.grid.sector(at))
        .expect("a free site in the worker's sector");
    let crew = world.nearest_idle_workers(1, site, 1);
    if crew.is_empty() {
        for (i, f) in world.figures() {
            println!(
                "figure {i} owner {} race {} job {} task {} building {} flags {:#x} cell {:?}",
                f.owner,
                f.race,
                f.job.id.0,
                f.job.task,
                f.building,
                f.flags,
                (f.cell.x, f.cell.y)
            );
        }
    }
    assert!(!crew.is_empty(), "the produced worker is idle to build");
    let placed = world
        .place_building(1, first as u8, site, 0, &crew)
        .expect("place the small headquarters");
    world.order_build(&crew, placed);
    let mut complete = false;
    for _ in 0..2000 {
        world.step(&mut planner);
        if world
            .rts
            .records
            .get(&placed)
            .is_some_and(|r| r.is_complete())
        {
            complete = true;
            break;
        }
    }
    if !complete {
        for (i, f) in world.figures() {
            if f.owner == 1 {
                println!(
                    "figure {i} race {} job {} building {} cell {:?}",
                    f.race,
                    f.job.id.0,
                    f.building,
                    (f.cell.x, f.cell.y)
                );
            }
        }
        println!("record: {:?}", world.rts.records.get(&placed));
    }
    assert!(
        complete,
        "the worker raised building 201 (the kit's small HQ)"
    );
    assert_eq!(
        world.rts.records[&placed].race, race,
        "the building belongs to the new race"
    );
}
