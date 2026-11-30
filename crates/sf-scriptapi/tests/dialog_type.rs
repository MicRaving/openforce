// SPDX-License-Identifier: GPL-3.0-or-later
//! `SetDialogType{Type = MainQuest | SideQuest}` (the shipped `GdsActions.lua` wrapper of
//! `CGdsFigureSetDialogFlag`, command 0x0FCB; DIALOG-01-07): both set HAS_DIALOG and the argument
//! sets or clears IS_IMPORTANT_DIALOG, the main-quest mark. Darius (`p1\n1240.lua`) toggles
//! between the two with his `HasMainquest` flag; the same two actions run here.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::figure::{figure_flags, Cell, Figure};
use sf_game::{GridPlanner, JobTable, MapGrid, World};

#[test]
fn the_dialog_type_sets_or_clears_the_main_quest_mark() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    let mut world = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
    let slot = world.free_slot().expect("a free slot");
    world.insert(
        slot,
        Figure {
            npc_id: 1240,
            unit_id: 1002,
            cell: Cell::new(50, 50),
            destination: Cell::new(50, 50),
            flags: figure_flags::HAS_DIALOG | figure_flags::IMPORTANT_DIALOG,
            ..Figure::default()
        },
    );
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert!(api.errors().is_empty(), "{:?}", api.errors());
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_1240", 1, 1240, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("side", a)"#).unwrap();
    api.eval(r#"t:AddAction(SetDialogType{NpcId = 1240, Type = SideQuest})"#)
        .unwrap();
    for _ in 0..3 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let f = world.figure(slot).unwrap();
    assert!(f.has_flag(figure_flags::HAS_DIALOG), "still talkable");
    assert!(
        !f.has_flag(figure_flags::IMPORTANT_DIALOG),
        "SideQuest clears the main-quest mark"
    );
}

#[test]
fn a_main_quest_type_sets_the_mark_again() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    let mut world = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
    let slot = world.free_slot().expect("a free slot");
    world.insert(
        slot,
        Figure {
            npc_id: 1240,
            unit_id: 1002,
            cell: Cell::new(50, 50),
            destination: Cell::new(50, 50),
            flags: figure_flags::HAS_DIALOG,
            ..Figure::default()
        },
    );
    api.load(&sf_scriptapi::loader::figures_of(&world));
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_1240", 1, 1240, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("main", a)"#).unwrap();
    api.eval(r#"t:AddAction(SetDialogType{NpcId = 1240, Type = MainQuest})"#)
        .unwrap();
    for _ in 0..3 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    assert!(world
        .figure(slot)
        .unwrap()
        .has_flag(figure_flags::IMPORTANT_DIALOG));
}
