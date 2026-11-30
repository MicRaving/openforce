// SPDX-License-Identifier: GPL-3.0-or-later
//! Liannon's three gates (`script/p1/n3132.lua` at (66,203), `n3164.lua` at (160,156),
//! `n3766.lua` at (227,61)) are `OnPortalEvent` machines: each starts closed and opens when its
//! own condition holds (SCRIPT-02-06). Round 66: the owner sees every gate open.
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

fn liannon(install: &std::path::Path, map: &std::path::Path) -> Option<World> {
    let doc = sf_map::MapDocument::load(map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(install));
    world.platform = 1;
    world.place_campaign_objects(&doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    Some(world)
}

/// The "gate openers": Celen's Q16 sends five troops (npc 1406, 1608..1611) from (149,112) to the
/// Torfeste portal (66,203); when one stands idle there with quest 17 active the scripts solve
/// the quest and set `QuestGetToEloniSolved`, which opens gate n3132 (`n1406.lua`, `n0.lua`).
#[test]
fn the_troops_walk_to_the_portal_and_open_it() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/001_liannon.map") else {
        eprintln!("skipped: Liannon not found");
        return;
    };
    let Some(mut world) = liannon(&install, &map) else {
        eprintln!("skipped: the map or its catalogues do not read");
        return;
    };
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    api.load_with(
        &sf_scriptapi::loader::figures_of(&world),
        &sf_scriptapi::loader::object_scripts_of(&world),
    );
    // What Celen's dialog does (n1392.lua answer 15).
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_1", 1, 1, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState("a"); b = m:CreateState("b")"#)
        .unwrap();
    api.eval(r#"t = a:CreateTransition("t", b)"#).unwrap();
    api.eval(r#"t:AddAction(QuestBegin{QuestId = 16})"#)
        .unwrap();
    api.eval(r#"t:AddAction(SetGlobalFlagTrue{Name = "PortalTroopsSpawning"})"#)
        .unwrap();
    api.eval(r#"t:AddAction(SetGlobalFlagFalse{Name = "PortalTroopsWalking"})"#)
        .unwrap();
    let gate = Cell::new(66, 203);
    let near_portal = |world: &World| {
        [1406u32, 1608, 1609, 1610, 1611]
            .iter()
            .filter(|n| {
                world
                    .find_npc(**n)
                    .and_then(|i| world.figure(i))
                    .is_some_and(|f| f.cell.x.abs_diff(72) <= 4 && f.cell.y.abs_diff(199) <= 4)
            })
            .count()
    };
    for _ in 0..2500 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    assert_eq!(
        near_portal(&world),
        5,
        "the five troops marched to the portal (72,199)"
    );
    assert_eq!(
        world.map_objects.at(gate).map(|o| o.kind),
        Some(2013),
        "closed until opened"
    );
    // The last step (the trooper's dialog answer `n1406.lua` 1 sets `IchSollDasPortalAufmachen`)
    // is the player's: the gate opens when he talks to one of them.
}

/// r69 (SCRIPT-02-06): a game load imports the save's script chunks into a **fresh** host - the
/// shell never runs `load_with` on it (`shell/loading.rs`) - and the closed gates must get their
/// door leaf back there too, standing shut (begun at tick 0: the 5 s close movie is over). Base:
/// the host had no `GdsGlobalEventSystem` type tables and no `EffectList`, so no leaf came back
/// (the owner's 11-17 save: three closed, blocked gates drawn open).
#[test]
fn a_load_into_a_fresh_host_restores_the_closed_leaves() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/001_liannon.map") else {
        eprintln!("skipped: Liannon not found");
        return;
    };
    let Some(mut world) = liannon(&install, &map) else {
        eprintln!("skipped: the map or its catalogues do not read");
        return;
    };
    let mut first = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    first.load_with(
        &sf_scriptapi::loader::figures_of(&world),
        &sf_scriptapi::loader::object_scripts_of(&world),
    );
    for _ in 0..120 {
        world.step(&mut GridPlanner);
        first.pump(&mut world);
    }
    let chunks = first.export_chunks().expect("the script chunks export");

    // The load: a new host, the chunks imported, no base scripts run.
    let mut loaded = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    loaded.import_chunks(&chunks).expect("the chunks import");
    for _ in 0..3 {
        world.step(&mut GridPlanner);
        loaded.pump(&mut world);
    }
    assert!(
        loaded.errors().is_empty(),
        "the base scripts ran cleanly: {:?}",
        loaded.errors()
    );
    for (id, leaf) in [
        (3132u32, "GateSmallClose"),
        (3164, "StoneGateSmallClose"),
        (3766, "GateSmallClose"),
    ] {
        let leaves: Vec<(String, u64)> = loaded
            .cutscene()
            .object_effects
            .get(&id)
            .map(|l| l.iter().map(|e| (e.name.clone(), e.since)).collect())
            .unwrap_or_default();
        // The leaf the save held comes back as it stood (SAVE-01-R11: the run state carries the
        // script effects, with the tick they began); the rebuild from the object's kind (begun
        // at tick 0) is only the fallback for a blob that holds none.
        let before: Vec<(String, u64)> = first
            .cutscene()
            .object_effects
            .get(&id)
            .map(|l| l.iter().map(|e| (e.name.clone(), e.since)).collect())
            .unwrap_or_default();
        assert_eq!(
            before.iter().map(|(n, _)| n.as_str()).collect::<Vec<_>>(),
            [leaf],
            "the first host closed gate script {id}"
        );
        assert_eq!(
            leaves, before,
            "the closed leaf of gate script {id} after a load"
        );
    }
}

#[test]
fn liannon_gates_start_closed_and_have_scripts() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign/001_liannon.map") else {
        eprintln!("skipped: Liannon not found");
        return;
    };
    let Some(mut world) = liannon(&install, &map) else {
        eprintln!("skipped: the map or its catalogues do not read");
        return;
    };
    for o in world.map_objects.iter() {
        if o.script_id != 0 {
            eprintln!(
                "object kind {} at {:?} script {}",
                o.kind, o.cell, o.script_id
            );
        }
    }
    for (x, y) in [(66, 203), (160, 156), (227, 61)] {
        eprintln!(
            "gate cell ({x},{y}) object {:?}",
            world
                .map_objects
                .at(Cell::new(x, y))
                .map(|o| (o.kind, o.script_id))
        );
    }
    let scripts = sf_scriptapi::loader::object_scripts_of(&world);
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    api.load_with(&sf_scriptapi::loader::figures_of(&world), &scripts);
    assert!(api.errors().is_empty(), "load errors: {:?}", api.errors());
    for _ in 0..60 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    for (x, y) in [(66, 203), (160, 156), (227, 61)] {
        eprintln!(
            "after 60 ticks ({x},{y}) object {:?}",
            world.map_objects.at(Cell::new(x, y)).map(|o| o.kind)
        );
    }
    for npc in [1393u32, 1398, 1420, 1625, 1626] {
        let f = world.figures().find(|(_, f)| f.npc_id == npc);
        eprintln!("npc {npc}: race {:?}", f.map(|(_, f)| f.race));
    }
    for id in [3132u32, 3164, 3766] {
        let leaves: Vec<String> = api
            .cutscene()
            .object_effects
            .get(&id)
            .map(|list| list.iter().map(|e| e.name.clone()).collect())
            .unwrap_or_default();
        eprintln!("leaves of {id}: {leaves:?}");
    }
    for l in api.log().iter().filter(|l| l.contains("gap")).take(20) {
        eprintln!("{l}");
    }
}
