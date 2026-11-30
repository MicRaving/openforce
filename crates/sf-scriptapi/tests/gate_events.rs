// SPDX-License-Identifier: GPL-3.0-or-later
//! A portal script's open event (SCRIPT-02-06): `OnPortalEvent` (`script/GdsGlobalEventSystem.lua`
//! `:1264`) changes the gate's object type and swaps its door-leaf effect, `ChangeObject` to the
//! open type, `StopEffect` of the close leaf, `SetEffect` of the open one. The stopped effect is
//! **removed** (0x008DA400's client command 0xFD9 clears the slot), so exactly one leaf is drawn
//! after the event; a fade would leave the closed leaf over the opening one for 3 s.
//!
//! Greyfell's Liannon gate is `script/P63/n3773.lua`: a `StadtTor` at (461,320), closed object
//! 2114, open 2014, `GateLargeOpen`/`GateLargeClose`.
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

fn greyfell(install: &std::path::Path, map: &std::path::Path) -> Option<World> {
    let doc = sf_map::MapDocument::load(map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(install));
    world.platform = 63;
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
    Some(world)
}

#[test]
fn a_portal_event_swaps_the_gate_and_its_single_leaf() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/000_Greyfell.map") else {
        eprintln!("skipped: Greyfell not found");
        return;
    };
    let Some(mut world) = greyfell(&install, &map) else {
        eprintln!("skipped: the map or its catalogues do not read");
        return;
    };
    let gate = Cell::new(461, 320);
    assert_eq!(
        world.map_objects.at(gate).map(|o| o.kind),
        Some(2114),
        "the closed StadtTor"
    );

    let mut api = sf_scriptapi::ScriptApi::new(&install, 63).expect("script host");
    api.load_with(
        &sf_scriptapi::loader::figures_of(&world),
        &sf_scriptapi::loader::object_scripts_of(&world),
    );
    assert!(api.errors().is_empty(), "load errors: {:?}", api.errors());
    // The init action: the closed object and the closed leaf (`OneTimeInitAction`).
    for _ in 0..40 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let leaves = |api: &sf_scriptapi::ScriptApi| -> Vec<String> {
        api.cutscene()
            .object_effects
            .get(&3773)
            .map(|list| list.iter().map(|e| e.name.clone()).collect())
            .unwrap_or_default()
    };
    assert_eq!(leaves(&api), ["GateLargeClose"], "the closed leaf draws");
    assert_eq!(world.map_objects.at(gate).map(|o| o.kind), Some(2114));

    // The guard's pass sets the flag (`P63/n3080.lua:74`); the event opens the gate.
    api.set_global_flag("gfGreyfellLiannonGateOpen", true);
    for _ in 0..40 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    assert!(api.errors().is_empty(), "pump errors: {:?}", api.errors());
    assert_eq!(
        world.map_objects.at(gate).map(|o| o.kind),
        Some(2014),
        "ChangeObject reached the open type"
    );
    assert_eq!(
        leaves(&api),
        ["GateLargeOpen"],
        "the close leaf is removed, not faded: one leaf after the event"
    );
}
