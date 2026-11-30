// SPDX-License-Identifier: GPL-3.0-or-later
//! SCRIPT-002: the engine loads `script/p<P>/n<id>.lua` for an npc that appears with no machine
//! (SCRIPT-01-06, event 0x0F). The host loads only the scripts of what the map places at the
//! start. This test is the census that decides whether a shipped map needs the late path: of all
//! the `Spawn{NpcId = N}` calls in the campaign's Lua (the scan of `script/p*/n*.lua` for a
//! literal id other than the file's own that has a script file of its own) only platform 9's
//! `n0.lua` spawns scripted npcs (2086-2096, `OneTimeInitAction(Vanish{...})` then a spawn), and
//! the map places every one of them, so each already has its machine from the load. A map that
//! did not place them would need `loader::load_script` at the spawn.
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

use sf_game::World;

/// SIM-20 / SCRIPT-01-48: an npc whose figure appears and that has no machine gets its script
/// loaded. The engine's figure event (0x006C37F0, type 0x0F kind 1) carries the npc id; the
/// pre-pass (0x008D0FD0) looks for a machine (0x008CF640) and, when there is none, calls
/// `LoadScript(type 1, npc id, pos)` (0x008D0750; SCRIPT-01-04 step 4, -06), which runs
/// `script/p<P>/n<id>.lua` and its `CreateStateMachine`. The load follows the **figure**, so a
/// script that spawns another script's npc, a world-side spawn and a mod's event all reach it.
///
/// Before this the host scanned only the pump's own `Spawn` effects of the tick
/// (`loader::load_late_scripts`), so an npc whose figure arrived any other way stayed
/// machine-less while the engine would have run its script. `PumpState::appeared` is the pump's
/// request list now, drained by `ScriptApi::pump` through `load_script`.
///
/// Greyfell: `script/p63/n3769.lua` exists (Begin/End only), nothing places npc 3769 as a figure
/// and the platform load brings no machine for it.
#[test]
fn an_appeared_npc_with_no_machine_gets_its_script_loaded() {
    let (Some(install), Some(map)) = (
        common::install_root(),
        common::corpus_map("map/campaign/000_greyfell.map"),
    ) else {
        eprintln!("skipped: install or corpus map not found");
        return;
    };
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    let mut world = World::new(grid, common::job_table(&install));
    world.platform = 63;
    world.place_campaign_objects(&doc);
    world.populate_from_map(&doc, &units);
    world.units = Some(units);
    let mut api = sf_scriptapi::ScriptApi::new(&install, 63).expect("script host");
    // The platform load: `n0`, `n2..n22` and one script per placed figure/object.
    api.pump(&mut world);
    api.pump(&mut world);
    const NPC: u32 = 3769;
    assert!(
        world.find_npc(NPC).is_none(),
        "nothing places npc {NPC} on Greyfell"
    );
    assert!(
        !api.has_machine(NPC),
        "the platform load brings no machine for npc {NPC}"
    );
    // A figure appears carrying the npc id, built from Greyfell's wolf (unit 1002) so the world
    // has a real figure, on a free standing cell next to one the map walks on.
    let anchor = world
        .figures()
        .find(|(_, f)| !f.is_free())
        .map(|(_, f)| f.cell)
        .unwrap_or(sf_game::Cell::new(69, 265));
    let cell = world.spawn_cell(anchor, &[]).expect("a free standing cell");
    let slot = world
        .spawn_figure(1002, cell, 0)
        .expect("the figure appears");
    if let Some(f) = world.figure_mut(slot) {
        f.npc_id = NPC;
    }
    // The appearance is seen by the next pump, which hands the npc to the loader; the machine the
    // file builds enters `_IDLE` on the pump after that, like a machine the platform load made.
    for _ in 0..4 {
        world.step(&mut sf_game::GridPlanner);
        api.pump(&mut world);
        if api.has_machine(NPC) {
            break;
        }
    }
    assert!(
        api.has_machine(NPC),
        "the appeared npc got its script's machine"
    );
    for _ in 0..3 {
        world.step(&mut sf_game::GridPlanner);
        api.pump(&mut world);
    }
    let state = {
        let model = api.model();
        model
            .machines
            .iter()
            .find(|m| m.kind == 1 && m.npc_id == NPC)
            .and_then(|m| m.current)
            .map(|s| model.state_name(s).to_string())
            .unwrap_or_default()
    };
    assert_eq!(
        state, "_IDLE",
        "the late-loaded machine ran its _INIT transition"
    );
    assert!(
        world.find_npc(NPC).is_some(),
        "the appeared figure still carries the npc id"
    );
}

#[test]
fn the_scripted_spawns_of_platform_9_are_placed_on_its_map() {
    let (Some(install), Some(map)) = (
        common::install_root(),
        common::corpus_map("map/campaign/007_northern_windwalls.map"),
    ) else {
        eprintln!("skipped: install or corpus map not found");
        return;
    };
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    let mut world = World::new(grid, common::job_table(&install));
    world.platform = 9;
    world.place_campaign_objects(&doc);
    world.populate_from_map(&doc, &units);
    let placed: std::collections::BTreeSet<u32> = sf_scriptapi::loader::figures_of(&world)
        .iter()
        .map(|f| f.npc_id)
        .collect();
    for npc in [2086u32, 2087, 2088, 2089, 2090, 2091, 2095, 2096] {
        assert!(
            placed.contains(&npc),
            "npc {npc} (spawned by P9/n0.lua, has n{npc}.lua) is placed on the map"
        );
    }
}
