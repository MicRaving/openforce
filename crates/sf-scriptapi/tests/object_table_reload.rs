// SPDX-License-Identifier: GPL-3.0-or-later
//! PP-1a: an object a script changed stays changed through a save and a reload, on the grid
//! as well as in the table (SAVE-01-T9, CAMPAIGN-MAPS 6.2). Mirraw Thur's (p101) event
//! "the tree blockade to portal rune 2 is cleared" is the driver: `ChangeObject` turns the
//! blockade at (123,449) into 803 and `RemoveObject` takes props away.
//!
//! Skips when the install or the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::Path;
use std::sync::Arc;

use sf_game::footprint::FootprintCatalog;
use sf_game::{Cell, GridPlanner, MapGrid, World};
use sf_gamesave::fresh::{build_save, retail_map_path, FreshInputs, FreshSpec, Overrides};
use sf_gamesave::LoadContext;

const MAP: &str = "map/campaign2/P101_Mirraw_Thur.map";

fn build_world(
    install: &Path,
    doc: &sf_map::MapDocument,
    db: &sf_data::Database,
    catalog: &Arc<FootprintCatalog>,
) -> World {
    let grid = MapGrid::from_map_with(doc, Some(catalog)).unwrap();
    let mut world = World::new(grid, common::job_table(install));
    world.platform = 101;
    world.footprints = Some(catalog.clone());
    world.place_campaign_objects(doc);
    world.buildings = sf_game::buildings::Buildings::from_map(doc);
    world.init_rts(
        doc,
        Some(Arc::new(sf_game::rts::RtsCatalog::from_database(db))),
        None,
    );
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(db));
    world.units = Some(units.clone());
    world.populate_from_map(doc, &units);
    world
}

fn flags_around(world: &World, centre: Cell, r: i32) -> Vec<(u16, u16, u8)> {
    let mut out = Vec::new();
    for dy in -r..=r {
        for dx in -r..=r {
            let (Ok(x), Ok(y)) = (
                u16::try_from(i32::from(centre.x) + dx),
                u16::try_from(i32::from(centre.y) + dy),
            ) else {
                continue;
            };
            if let Some(c) = world.grid.cell(Cell::new(x, y)) {
                out.push((c.flags, c.sector, c.path_bits));
            }
        }
    }
    out
}

#[test]
fn an_opened_gate_stays_open_through_save_and_reload() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(map) = common::corpus_map(MAP) else {
        eprintln!("skipped: {MAP} not found");
        return;
    };
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = Arc::new(FootprintCatalog::from_database(&db));
    let mut world = build_world(&install, &doc, &db, &catalog);

    let gate = Cell::new(123, 449);
    let closed = world.map_objects.at(gate).map(|o| o.kind).unwrap();
    let closed_grid = flags_around(&world, gate, 6);

    let mut api = sf_scriptapi::ScriptApi::new(&install, 101).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    api.set_global_flag("giPlayerHasItemRune01", true);
    for _ in 0..200 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    assert_eq!(world.map_objects.at(gate).map(|o| o.kind), Some(803));
    let open_grid = flags_around(&world, gate, 6);
    assert_ne!(open_grid, closed_grid, "the opened gate changed the grid");

    let spec = FreshSpec {
        player: "Test".into(),
        map_path: retail_map_path(&map),
        label: "QUICKSAVE".into(),
        timestamp: 1_000_000_000,
        avatar: world.avatar(),
    };
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&db),
        spec: &spec,
    };
    let bytes = build_save(&inputs, &Overrides::default()).unwrap();

    let corpus = common::corpus_root().unwrap();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = LoadContext {
        jobs: common::job_table(&install),
        footprints: Some(&catalog),
        map_bytes: &read_map,
    };
    let (loaded, session) = sf_gamesave::load(&bytes, &ctx).unwrap();
    assert_eq!(loaded.map_objects.at(gate).map(|o| o.kind), Some(803));
    assert_ne!(loaded.map_objects.at(gate).map(|o| o.kind), Some(closed));
    assert_eq!(
        flags_around(&loaded, gate, 6),
        open_grid,
        "the reloaded grid matches the opened gate"
    );
    assert_eq!(loaded.map_objects.len(), world.map_objects.len());
    // The coarse graph follows the loaded cells, not the map's stamping.
    for dy in -6i32..=6 {
        for dx in -6i32..=6 {
            let cell = Cell::new(
                u16::try_from(i32::from(gate.x) + dx).unwrap(),
                u16::try_from(i32::from(gate.y) + dy).unwrap(),
            );
            assert_eq!(loaded.quads.leaf_at(cell), world.quads.leaf_at(cell));
        }
    }
    let again = session.save(&loaded).unwrap();
    let (loaded2, session2) = sf_gamesave::load(&again, &ctx).unwrap();
    let third = session2.save(&loaded2).unwrap();
    assert_eq!(again, third, "save -> load -> save is stable");
    assert_eq!(flags_around(&loaded2, gate, 6), open_grid);
}
