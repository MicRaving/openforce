// SPDX-License-Identifier: GPL-3.0-or-later
//! A script finds, changes and removes the map's objects (SCRIPT-02-06): p101's "the tree
//! blockade to portal rune 2 is cleared" event (`ChangeObject` x14 and `RemoveObject` x7) runs
//! against the map-object table, and `ObjectExists` answers from the same table.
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

fn world_of(install: &std::path::Path, map: &std::path::Path) -> Option<World> {
    let doc = sf_map::MapDocument::load(map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(install));
    world.platform = 101;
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
fn a_script_changes_a_gate_and_removes_a_prop() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(map) = common::corpus_map("map/campaign2/P101_Mirraw_Thur.map") else {
        eprintln!("skipped: P101_Mirraw_Thur.map not found");
        return;
    };
    let Some(mut world) = world_of(&install, &map) else {
        eprintln!("skipped: the map or its catalogues do not read");
        return;
    };
    // The gate's closed and open types at the first scripted cell (p101/n0.lua): the original
    // object is the block, and 803 is the first change's target.
    let gate = Cell::new(123, 449);
    let before = world
        .map_objects
        .at(gate)
        .map(|o| o.kind)
        .expect("the map places an object at (123,449)");
    assert_ne!(before, 803, "the blockade is closed before the event");

    let mut api = sf_scriptapi::ScriptApi::new(&install, 101).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert!(api.errors().is_empty(), "load errors: {:?}", api.errors());
    // `IsItemFlagTrue{Name = "PlayerHasItemRune01"}` polls the item flag `giPlayerHasItemRune01`.
    api.set_global_flag("giPlayerHasItemRune01", true);
    for _ in 0..200 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    assert!(api.errors().is_empty(), "pump errors: {:?}", api.errors());

    assert_eq!(
        world.map_objects.at(gate).map(|o| o.kind),
        Some(803),
        "ChangeObject reached the table"
    );
    assert!(world.map_objects.exists(gate, 803));
    assert!(!world.map_objects.exists(gate, before));
    // `RemoveObject{X = 124, Y = 459, Object = 2574}` takes the prop out.
    assert!(
        world.map_objects.at(Cell::new(124, 459)).is_none(),
        "RemoveObject left no prop"
    );
    // The script changed what `ObjectExists` sees: the changed gate reports true, the old false.
    assert!(world.map_objects.exists(gate, 803));

    // The condition, not only the table: two machines poll `ObjectExists` at the gate, one for
    // the new type and one for the old. The first transition fires, the second never does.
    let objects = [(803u16, "now"), (before, "before")];
    for (kind, name) in objects {
        let machine = format!("_OBJ_{name}");
        api.eval(&format!(
            "{machine} = GdsMain:CreateStateMachine(\"{machine}\", 0, 0, 0, 0)"
        ))
        .unwrap();
        api.eval(&format!("{machine}_s = {machine}:CreateState(0, \"s\")"))
            .unwrap();
        api.eval(&format!(
            "{machine}_t = {machine}_s:CreateTransition(\"{name}\", {machine}_s)"
        ))
        .unwrap();
        api.eval(&format!(
            "{machine}_t:AddCondition(ObjectExists{{X = 123, Y = 449, ObjectId = {kind}}})"
        ))
        .unwrap();
    }
    for _ in 0..75 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let fired: Vec<&str> = api
        .fired()
        .iter()
        .filter(|f| f.transition == "now" || f.transition == "before")
        .map(|f| f.transition.as_str())
        .collect();
    assert!(fired.contains(&"now"), "{fired:?}");
    assert!(!fired.contains(&"before"), "{fired:?}");
}
