// SPDX-License-Identifier: GPL-3.0-or-later
//! The animals of a free-game or Coop map come back (SCRIPT-01-100, 0x008CEA60): a fresh map on
//! platform 6666 calls `RtsMPAnimalSpawning` for every prey figure with an npc id, the campaign
//! never does, and a save neither doubles nor loses the machines.
//!
//! Skips when the install or the corpus map is absent.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::{GridPlanner, MapGrid, World};
use sf_scriptapi::loader::{animals_of, AnimalSpawn, UNLISTED_MAP_PLATFORM};
use sf_scriptapi::ScriptApi;

/// `Seconds = 300` of the script, in ticks of 100 ms.
const RESPAWN_TICKS: u64 = 3000;

fn world_of(map: &str) -> Option<World> {
    let install = common::install_root()?;
    let path = common::corpus_map(map)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let doc = sf_map::MapDocument::load(&path).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(&install));
    world.footprints = Some(Arc::new(footprints));
    world.init_rts(
        &doc,
        Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&db))),
        None,
    );
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    Some(world)
}

fn host(platform: u32) -> Option<ScriptApi> {
    let mut api = ScriptApi::new(&common::install_root()?, platform).ok()?;
    api.load_with(&[], &[]);
    Some(api)
}

/// The shipped Coop_05_dark places 38 animals, each with an npc id of its own (a count over the
/// map file's chunk 0x0C): each gets one machine.
#[test]
fn every_animal_of_a_coop_map_gets_one_machine() {
    let Some(world) = world_of("map/lanfreegame/Coop_05_dark.map") else {
        println!("skip: install or corpus absent");
        return;
    };
    let animals = animals_of(&world);
    assert_eq!(animals.len(), 38);
    let mut api = host(UNLISTED_MAP_PLATFORM).unwrap();
    let before = api.model().machines.len();
    assert_eq!(api.start_animal_spawns(&animals), 38);
    assert_eq!(api.model().machines.len(), before + 38);
    assert!(animals.iter().all(|a| api.has_machine(a.npc_id)));
}

/// A campaign platform never calls the script, whatever animals its map holds.
#[test]
fn the_campaign_starts_none() {
    let Some(mut api) = host(63) else {
        println!("skip: install absent");
        return;
    };
    let before = api.model().machines.len();
    let deer = AnimalSpawn {
        npc_id: 60_001,
        x: 10,
        y: 10,
        unit: 1,
    };
    assert_eq!(api.start_animal_spawns(&[deer]), 0);
    assert_eq!(api.model().machines.len(), before);
}

/// The save holds the machines: a load finds the same ones, once each.
#[test]
fn a_save_keeps_the_machines_once() {
    let Some(world) = world_of("map/lanfreegame/Coop_05_dark.map") else {
        println!("skip: install or corpus absent");
        return;
    };
    let animals = animals_of(&world);
    let mut api = host(UNLISTED_MAP_PLATFORM).unwrap();
    api.start_animal_spawns(&animals);
    let machines = api.model().machines.len();
    let chunks = api
        .export_chunks()
        .expect("the machines have a save layout");
    let mut loaded =
        ScriptApi::new(&common::install_root().unwrap(), UNLISTED_MAP_PLATFORM).unwrap();
    loaded.import_chunks(&chunks).unwrap();
    assert_eq!(loaded.model().machines.len(), machines);
    for a in &animals {
        let own = loaded
            .model()
            .machines
            .iter()
            .filter(|m| m.kind == 1 && m.npc_id == a.npc_id)
            .count();
        assert_eq!(own, 1, "npc {}", a.npc_id);
    }
}

/// A killed animal stands on the map again 300 s later, near its place and of its own unit.
#[test]
fn a_killed_animal_comes_back() {
    let Some(mut world) = world_of("map/lanfreegame/Coop_05_dark.map") else {
        println!("skip: install or corpus absent");
        return;
    };
    let animal = animals_of(&world)[0];
    let mut api = host(UNLISTED_MAP_PLATFORM).unwrap();
    api.start_animal_spawns(&[animal]);
    let run = |world: &mut World, api: &mut ScriptApi, ticks: u64| {
        for _ in 0..ticks {
            world.step(&mut GridPlanner);
            api.pump(world);
        }
    };
    run(&mut world, &mut api, 20);
    let slot = world.find_npc(animal.npc_id).expect("the animal lives");
    world.deal_damage(0, slot, 0x7FFF);
    run(&mut world, &mut api, RESPAWN_TICKS - 100);
    let alive = |world: &World| {
        world
            .figures()
            .find(|(_, f)| {
                f.npc_id == animal.npc_id
                    && !f.is_free()
                    && !f.has_flag(sf_game::figure::figure_flags::DEAD)
            })
            .map(|(_, f)| (f.unit_id, f.cell))
    };
    assert_eq!(alive(&world), None, "not before its time");
    run(&mut world, &mut api, 300);
    let (unit, cell) = alive(&world).expect("the animal is back");
    assert_eq!(unit, animal.unit);
    let away = cell.x.abs_diff(animal.x).max(cell.y.abs_diff(animal.y));
    // The script's `Range = 6`, plus the steps an animal takes in the ticks since.
    assert!(away <= 40, "{away} cells from its place");
}
