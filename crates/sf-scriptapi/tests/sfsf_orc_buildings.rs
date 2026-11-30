// SPDX-License-Identifier: GPL-3.0-or-later
//! The Lua twins of the SFSF example mods `orc_lumbermill` and `orc_quarry`
//! (`examples/orc_lumbermill/`, `examples/orc_quarry/`).
//!
//! Both register a building (35 and 50) with tags, a done handler and an entry handler. The
//! C++ entry handlers put the worker in its job (carpenter, stone miner), dress it and store
//! building data in XData — the sim's own worker logic does the jobs, so the twins' observable
//! contribution is the entry decision (accept, or refuse the way the engine's F3 check does)
//! and the done notice. The quarry's entry refuses a worker with no goods (`figures[].good`),
//! the lumbermill's accepts.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// examples/orc_lumbermill/orc_lumbermill.cpp, examples/orc_quarry/orc_quarry.cpp: the mod's spell
// logic, translated to Lua (the test's Lua twin).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

#[path = "common/mod.rs"]
mod common;

#[path = "sfsf_common/mod.rs"]
mod sfsf_common;

const LUMBERMILL: &str = r#"
seen = ""
SFSF.Buildings.Register(35, {
    tags = {1, 4, 5},
    on_done = function(e)
        seen = seen .. "mill-done " .. e.building .. ";"
    end,
    on_entry = function(e)
        seen = seen .. "mill-enter " .. e.figure .. ";"
        return 1
    end,
})
"#;

const QUARRY: &str = r#"
seen = ""
SFSF.Buildings.Register(50, {
    tags = {6, 4},
    on_done = function(e)
        seen = seen .. "quarry-done " .. e.building .. ";"
    end,
    on_entry = function(e)
        -- The quarry only takes workers that carry goods (the C++ splits by figures[].good).
        if SFSF.Figure.Stat(e.figure, "armor") == 41 then
            seen = seen .. "quarry-refused " .. e.figure .. ";"
            return 0
        end
        seen = seen .. "quarry-enter " .. e.figure .. ";"
        return 1
    end,
})
"#;

use sf_game::rts::construction::{building_flags, BuildingRecord};
use sf_game::Cell;

fn completed(world: &mut sf_game::World, index: u16, kind: u8, cell: Cell) {
    // The pump dispatches `building.done` on the flag's CHANGE between pumps: the record goes
    // in incomplete, and `finish` raises the flag before the caller's next pump.
    world.rts.records.insert(
        index,
        BuildingRecord {
            cell,
            owner: 1,
            kind,
            health: 100,
            life_max: 100,
            ..BuildingRecord::default()
        },
    );
}

fn finish(world: &mut sf_game::World, index: u16) {
    let mut record = world.rts.records.get(&index).cloned().unwrap_or_default();
    record.flags |= building_flags::COMPLETE;
    world.rts.records.insert(index, record);
}

#[test]
fn the_orc_lumbermill_twin_greets_its_workers() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "orc-lumbermill", LUMBERMILL)
    else {
        eprintln!("skipped: no corpus map");
        return;
    };
    completed(&mut world, 3, 35, Cell { x: 40, y: 40 });
    sfsf_common::step_and_pump(&mut api, &mut world, 0);
    finish(&mut world, 3);
    world.insert(7, sfsf_common::unit(1, Cell::new(41, 40)));
    sfsf_common::step_and_pump(&mut api, &mut world, 0);
    // The done notice (building.done's after dispatch).
    let trace = sfsf_common::seen(&mut api);
    assert!(trace.contains("mill-done 3;"), "{trace}");
    // The entry decision: accepted, so the sim's assign goes on (false = not refused).
    assert!(
        !sfsf_common::worker_enter(&mut world, 3, 7, 1),
        "the mill takes the worker"
    );
    assert!(sfsf_common::seen(&mut api).contains("mill-enter 7;"));
    // The tags landed.
    let v = api
        .eval("return SFSF.Toolbox.HasBuildingTag(35, 1), SFSF.Toolbox.HasBuildingTag(35, 6)")
        .ok()
        .unwrap_or_default();
    let nums: Vec<f64> = v.iter().filter_map(|x| x.as_number()).collect();
    assert_eq!(nums, vec![1.0, 0.0]);
}

#[test]
fn the_orc_quarry_twin_refuses_the_worker_without_goods() {
    let Some(install) = sfsf_common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = sfsf_common::host(&install, "orc-quarry", QUARRY) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    completed(&mut world, 4, 50, Cell { x: 42, y: 40 });
    sfsf_common::step_and_pump(&mut api, &mut world, 0);
    finish(&mut world, 4);
    // The test's stand-in for `figures[].good`: armor 41 marks the worker the quarry refuses.
    let mut worker = sfsf_common::unit(1, Cell::new(43, 40));
    worker.stats.armor.base = 41;
    world.insert(8, worker);
    world.insert(9, sfsf_common::unit(1, Cell::new(43, 41)));
    sfsf_common::step_and_pump(&mut api, &mut world, 0);
    assert!(sfsf_common::seen(&mut api).contains("quarry-done 4;"));
    // The marked worker is refused the way the engine's F3 check refuses: the caller idles it.
    let refused = sfsf_common::worker_enter(&mut world, 4, 8, 1);
    assert!(refused, "the quarry refuses the worker without goods");
    assert!(sfsf_common::seen(&mut api).contains("quarry-refused 8;"));
    assert!(
        !sfsf_common::worker_enter(&mut world, 4, 9, 1),
        "an ordinary worker is taken"
    );
}
