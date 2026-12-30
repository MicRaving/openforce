// SPDX-License-Identifier: GPL-3.0-or-later
//! The engine's figure class methods that read the world through the script state:
//! `CGdFigure:IsCivilian(id)` (the tolua wrapper 0x006842B4 -> 0x00679CC0, true exactly for the
//! plain worker kind 2). `UiDebugInfo.lua:110` calls it as `Figure:IsCivilian(id)`, so the first
//! argument is the class table and the second the figure id.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::Path;

use sf_game::figure::{Figure, KIND_UNIT};
use sf_game::rts::task;
use sf_game::{JobTable, MapGrid, World};
use sf_scriptapi::ScriptApi;

#[test]
fn the_figure_class_is_civilian_reads_the_worlds_kind() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
        eprintln!("skipped: SPELLFORCE_INSTALL absent");
        return;
    };
    let mut api = ScriptApi::new(Path::new(&install), 63).expect("the script host");
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.insert(
        1,
        Figure {
            owner: 1,
            job: sf_game::JobRecord {
                task: task::WORKER,
                ..sf_game::JobRecord::default()
            },
            ..Figure::default()
        },
    );
    world.insert(
        2,
        Figure {
            owner: 1,
            job: sf_game::JobRecord {
                task: KIND_UNIT,
                ..sf_game::JobRecord::default()
            },
            ..Figure::default()
        },
    );
    // The read families see the world of the step in flight; no step runs here.
    let guard = sf_game::script_events::set_step_world(&world);
    let values = api
        .eval("return CGdFigure:IsCivilian(1), CGdFigure:IsCivilian(2), CGdFigure:IsCivilian(9)")
        .expect("eval");
    drop(guard);
    // Kind 2 (the plain worker) is the engine's civilian; a unit is not, and a missing figure
    // answers false.
    let number = |v: Option<&sf_lua::Value>| match v {
        Some(sf_lua::Value::Number(n)) => Some(*n),
        _ => None,
    };
    assert_eq!(number(values.first()), Some(1.0));
    assert_eq!(number(values.get(1)), Some(0.0));
    assert_eq!(number(values.get(2)), Some(0.0));
}

/// SPELL-01-50: `CGdFigure:AddAction(id, {iType, iID})` (0x0067C955 -> 0x006AE0B0) puts an
/// action into the first empty slot of the figure's fifteen, materialising a unit's bar first and
/// returning whether it fit; `CGdFigure:GetAction(id, slot)` (0x0067CECF -> 0x006B19C0) returns
/// the slot as `{iType, iID}`. The queued edit reaches the world when the host applies it.
#[test]
fn the_figure_class_add_and_get_action_bind_the_slots() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
        eprintln!("skipped: SPELLFORCE_INSTALL absent");
        return;
    };
    let mut api = ScriptApi::new(Path::new(&install), 63).expect("the script host");
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.handlers.spells = sf_game::spells::SpellCatalog::default();
    world.handlers.spells.insert_row(sf_game::spells::SpellRow {
        id: 2461,
        line: 9,
        ..sf_game::spells::SpellRow::default()
    });
    world.insert(
        1,
        Figure {
            owner: 1,
            unit_id: 833,
            job: sf_game::JobRecord {
                task: KIND_UNIT,
                ..sf_game::JobRecord::default()
            },
            ..Figure::default()
        },
    );
    world.set_spellbook(1, vec![2461]);
    let guard = sf_game::script_events::set_step_world(&world);
    let values = api
        .eval(
            "local r1 = CGdFigure:AddAction(1, {iType = 25, iID = 249})\n\
             local r2 = CGdFigure:AddAction(1, {iType = 0, iID = 13})\n\
             local a = CGdFigure:GetAction(1, 0)\n\
             local b = CGdFigure:GetAction(1, 1)\n\
             return r1, r2, a.iType, a.iID, b.iType, b.iID",
        )
        .expect("eval");
    drop(guard);
    let number = |v: Option<&sf_lua::Value>| match v {
        Some(sf_lua::Value::Number(n)) => Some(*n),
        _ => None,
    };
    assert_eq!(number(values.first()), Some(1.0), "the first action fits");
    assert_eq!(number(values.get(1)), Some(1.0), "the second action fits");
    assert_eq!(
        number(values.get(2)),
        Some(9.0),
        "slot 0 is the bar's spell"
    );
    assert_eq!(number(values.get(3)), Some(2461.0));
    assert_eq!(
        number(values.get(4)),
        Some(25.0),
        "slot 1 is the added action"
    );
    assert_eq!(number(values.get(5)), Some(249.0));
    assert_eq!(api.apply_pending_figure_actions(&mut world), 1);
    let slots = world.figure(1).unwrap().actions;
    assert_eq!((slots[0].kind, slots[0].id), (9, 2461));
    assert_eq!((slots[1].kind, slots[1].id), (25, 249));
    assert_eq!((slots[2].kind, slots[2].id), (0, 13));
    assert_eq!(world.spellbook(1), &[2461, 249]);
}
