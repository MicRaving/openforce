// SPDX-License-Identifier: GPL-3.0-or-later
//! The script host's clock is game time, not the machine's (AGENTS rule 5). `GdsDefines.lua` seeds
//! the scripts' random stream from `date("%H%M%S")` for chunks without an NPC id, so the clock
//! decides the stream: it must be the same in every run of the same map, and a reloaded save must
//! draw on from the same point.
//!
//! Corpus test: skips when the install is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use sf_game::{GridPlanner, MapGrid, World};
use sf_scriptapi::ScriptApi;

const MAP: &str = "map/campaign/005_wildland_pass.map";
const TICKS: u32 = 100;

/// The map's world and its table-2052 platform (as `campaign_maps.rs` builds it).
fn world_of(install: &Path, map: &Path) -> (World, u32) {
    let doc = sf_map::MapDocument::load(map).expect("the map loads");
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).expect("the grid");
    let mut world = World::new(grid, common::job_table(install));
    let platform = sf_game::CampaignTables::from_database(&db)
        .platform_of_map(&map.to_string_lossy())
        .unwrap_or(0);
    world.platform = platform;
    world.place_campaign_objects(&doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.init_rts(
        &doc,
        Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&db))),
        None,
    );
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    (world, platform)
}

/// A host with the platform's scripts loaded and pumped for `TICKS` ticks.
fn run_map(install: &Path, map: &Path) -> (ScriptApi, World, u32) {
    let (mut world, platform) = world_of(install, map);
    let mut api = ScriptApi::new(install, platform).expect("script host");
    let figures: Vec<sf_scriptapi::loader::FigureScript> = api
        .script_npcs()
        .into_iter()
        .filter(|&n| n > 22)
        .map(|npc_id| sf_scriptapi::loader::FigureScript {
            npc_id,
            x: 100,
            y: 100,
        })
        .collect();
    api.load(&figures);
    for _ in 0..TICKS {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    (api, world, platform)
}

/// Four draws from the scripts' own random stream.
fn draws(api: &mut ScriptApi) -> Vec<f64> {
    let out = api
        .eval("return random(1000000), random(1000000), random(1000000), random(1000000)")
        .expect("the scripts draw");
    let values: Vec<f64> = out.iter().filter_map(|v| v.as_number()).collect();
    assert_eq!(values.len(), 4, "four numbers back");
    values
}

#[test]
fn the_script_clock_is_game_time_and_the_stream_survives_a_reload() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(map) = common::corpus_map(MAP) else {
        eprintln!("skipped: {MAP} not in the corpus");
        return;
    };
    // Nothing from the environment may pin the clock: the host's own clock must be what counts.
    std::env::remove_var("OPENFORCE_LUA_FIXED_TIME");

    let (mut api, world, platform) = run_map(&install, &map);

    // `date()` reads the world tick as seconds since the epoch (UTC, `%H%M%S`).
    let t = world.tick;
    let want = format!("{:02}{:02}{:02}", t / 3600, t / 60 % 60, t % 60);
    let got = api
        .eval("return date('%H%M%S')")
        .expect("date runs")
        .first()
        .and_then(|v| v.to_bytes())
        .map(|s| String::from_utf8_lossy(&s).into_owned())
        .unwrap_or_default();
    assert_eq!(got, want, "date() reads the world tick");

    let first = draws(&mut api);

    // A second run in a later wall-clock second. A host that seeded from the wall clock would
    // seed differently and draw differently; the same game time must give the same draws.
    std::thread::sleep(Duration::from_millis(1100));
    let (mut again, _, _) = run_map(&install, &map);
    assert_eq!(
        draws(&mut again),
        first,
        "the same map, a later run: same draws"
    );

    // A reload: the save carries the stream and the clock, so the restored host draws on from
    // the same point as the run it came from.
    let chunks = api.export_chunks().expect("the save exports");
    let mut restored = ScriptApi::new(&install, platform).expect("a fresh host");
    restored.import_chunks(&chunks).expect("the save imports");
    let continued = draws(&mut api);
    assert_eq!(
        draws(&mut restored),
        continued,
        "after a reload: same draws"
    );
}
