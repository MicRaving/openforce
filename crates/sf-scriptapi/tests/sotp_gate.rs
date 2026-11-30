// SPDX-License-Identifier: GPL-3.0-or-later
//! Shadow of the Phoenix, Blackwater Coast (platform 201): the palisade gate (`script/p201/n8445.lua`,
//! a `PalisadenTor` at (99,84), closed object 2607, open 2608) and the gate guard n8400 at (104,91).
//!
//! Two defects sealed the start of the campaign:
//! - OBJECT-01-14: `ChangeObject` to 2608 was refused (our "misc" range stopped at 2175), so the
//!   gate script fired and nothing changed - the opened gate stayed a wall.
//! - SCRIPT-01-60: the avatar started at the first bindstone in the north-west, behind the closed
//!   gate, 9 cells from a guard it must talk to; the platform's default arrival (table 2053,
//!   `IsDefault`, (161,217)) is on the guard's side, beside the knights the opening cutscene fights.
//!
//! Skips when the install or the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::{Cell, GridPlanner, MapGrid, World};

fn gate() -> Cell {
    Cell::new(99, 84)
}
fn guard_cell() -> Cell {
    Cell::new(104, 91)
}

struct Env {
    install: std::path::PathBuf,
    doc: sf_map::MapDocument,
    db: sf_data::Database,
    footprints: Arc<sf_game::footprint::FootprintCatalog>,
    tables: sf_game::CampaignTables,
}

fn env() -> Option<Env> {
    let install = common::install_root()?;
    let map = common::corpus_map("map/campaign3/P201_Blackwater_Coast.map")?;
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = Arc::new(sf_game::footprint::FootprintCatalog::from_database(&db));
    let tables = sf_game::CampaignTables::from_database(&db);
    Some(Env {
        install,
        doc,
        db,
        footprints,
        tables,
    })
}

/// The world the app builds: footprints set (a world without them never restamps a gate).
fn world_of(env: &Env) -> World {
    let grid = MapGrid::from_map_with(&env.doc, Some(&env.footprints)).unwrap();
    let mut world = World::new(grid, common::job_table(&env.install));
    world.platform = 201;
    world.default_arrival = env.tables.default_arrival(201);
    world.footprints = Some(env.footprints.clone());
    world.place_campaign_objects(&env.doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&env.doc);
    world.init_rts(
        &env.doc,
        Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&env.db))),
        Some(env.footprints.clone()),
    );
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&env.db));
    world.units = Some(units.clone());
    world.populate_from_map(&env.doc, &units);
    world
}

fn run(world: &mut World, api: &mut sf_scriptapi::ScriptApi, ticks: u32) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
        api.pump(world);
    }
}

fn host(env: &Env, world: &World) -> sf_scriptapi::ScriptApi {
    let mut api = sf_scriptapi::ScriptApi::new(&env.install, 201).expect("script host");
    api.load_with(
        &sf_scriptapi::loader::figures_of(world),
        &sf_scriptapi::loader::object_scripts_of(world),
    );
    api
}

/// P7c: the gate script opens the gate for real - the object table, the cells and the sectors.
#[test]
fn the_opened_palisade_gate_joins_the_sectors_it_split() {
    let Some(env) = env() else {
        eprintln!("skipped: install or corpus absent");
        return;
    };
    let mut world = world_of(&env);
    let mut api = host(&env, &world);
    assert!(api.errors().is_empty(), "load errors: {:?}", api.errors());
    run(&mut world, &mut api, 60);

    // Closed: the object is the closed type and the two sides are different sectors.
    let outside = Cell::new(96, 86);
    assert_eq!(world.map_objects.at(gate()).map(|o| o.kind), Some(2607));
    assert_ne!(
        world.grid.sector(outside),
        world.grid.sector(guard_cell()),
        "the closed gate splits the two sides"
    );

    // The guard's dialog sets both flags (n8400.lua OnAnswer 2; the Phoenix Stone flag is the
    // start condition of the campaign). The gate script opens through its OpenConditions.
    api.set_global_flag("gfg_nP201_PhoenixSteinSpieler", true);
    api.set_global_flag("gfg_sP201PalisadentorOeffnen", true);
    run(&mut world, &mut api, 60);

    assert_eq!(
        world.map_objects.at(gate()).map(|o| o.kind),
        Some(2608),
        "ChangeObject reached the open palisade gate"
    );
    assert_ne!(world.grid.sector(outside), 0);
    assert_eq!(
        world.grid.sector(outside),
        world.grid.sector(guard_cell()),
        "the opened gate joins the sectors it split"
    );
    assert_eq!(
        world.grid.sector(Cell::new(91, 77)),
        world.grid.sector(Cell::new(120, 130)),
        "the outpost (91,77) reaches the south: the Outpost cutscene can start"
    );
    // And a route exists for the planner, not only equal labels.
    assert!(
        world
            .quads
            .route(Cell::new(91, 77), Cell::new(104, 91))
            .is_some(),
        "the coarse graph was rebuilt over the opening"
    );
}

/// P7: a new campaign starts on the guard's side of the gate and talks to him with the closed
/// gate in place.
#[test]
fn the_avatar_starts_where_the_guard_can_be_talked_to() {
    let Some(env) = env() else {
        eprintln!("skipped: install or corpus absent");
        return;
    };
    let world = world_of(&env);
    let start = world
        .campaign_start_place(&env.doc)
        .expect("a start place on Blackwater Coast");
    assert!(
        (start.x as i32 - 161).abs() <= 3 && (start.y as i32 - 217).abs() <= 3,
        "the default arrival (161,217) of table 2053, not the bindstone (87,65): {start:?}"
    );
    assert_eq!(
        world.grid.sector(start),
        world.grid.sector(guard_cell()),
        "the start and the guard are one sector with the gate closed"
    );
    assert!(
        world.quads.route(start, guard_cell()).is_some(),
        "a route exists from the start to the guard with the gate closed"
    );
    // The talk order needs the avatar within the talk reach of the guard: some standing cell
    // that close is in the avatar's own sector.
    let reach = i32::try_from(world.rules.talk_reach).unwrap();
    let mut near = Vec::new();
    for dy in -reach..=reach {
        for dx in -reach..=reach {
            let c = Cell::new(
                u16::try_from(i32::from(guard_cell().x) + dx).unwrap(),
                u16::try_from(i32::from(guard_cell().y) + dy).unwrap(),
            );
            if world.grid.passable(c) && world.grid.sector(c) == world.grid.sector(start) {
                near.push(c);
            }
        }
    }
    assert!(
        !near.is_empty(),
        "no cell within {reach} of the guard is in the avatar's sector"
    );
}
