// SPDX-License-Identifier: GPL-3.0-or-later
//! A script action that kills an npc (SCRIPT-02-03): `Kill{NpcId}` (`CGdsKillNpc`, command
//! 0xFFE) takes the figure through the death path — the DEAD flag, the Die job — and the next
//! pump raises its `FigureDeadEvent`. A vanished figure is not a death (CUTSCENE-01-11).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::figure::{figure_flags, Cell, Figure};
use sf_game::{GridPlanner, JobTable, MapGrid, World};

fn host(install: &std::path::Path) -> sf_scriptapi::ScriptApi {
    sf_scriptapi::ScriptApi::new(install, 63).expect("script host")
}

#[test]
fn kill_reaches_the_death_path_and_vanishes_do_not() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let mut api = host(&install);
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let victim = world.free_slot().expect("a free slot");
    world.insert(
        victim,
        Figure {
            npc_id: 500,
            cell: Cell::new(20, 20),
            ..Figure::default()
        },
    );
    let other = world.free_slot().expect("a free slot");
    world.insert(
        other,
        Figure {
            npc_id: 501,
            cell: Cell::new(22, 20),
            ..Figure::default()
        },
    );
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert!(api.errors().is_empty(), "{:?}", api.errors());

    // A machine whose first state fires once with the action: the Lua helpers build the same
    // nodes a map script's `Kill{NpcId = ...}` does.
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_500", 1, 500, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("kill", a)"#).unwrap();
    api.eval(r#"t:AddAction(Kill{NpcId = 500})"#).unwrap();
    // A second machine only watches: its current state holds a `FigureDying` condition
    // (`CGdsFigureDeadEvent`, 0x008E5460) that the death event latches, without a transition of
    // its own to fire.
    api.eval(r#"watch = GdsMain:CreateStateMachine("_NPC_500_watch", 1, 500, 0, 0)"#)
        .unwrap();
    api.eval(r#"w = watch:CreateState(0, "w")"#).unwrap();
    api.eval(r#"tw = w:CreateTransition("dead", w)"#).unwrap();
    api.eval(r#"tw:AddCondition(FigureDying{NpcId = 500})"#)
        .unwrap();
    for _ in 0..8 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let dead = world.figure(victim).expect("the victim");
    assert!(dead.has_flag(figure_flags::DEAD), "KillNpc set the flag");
    assert_eq!(dead.job.id.0, sf_game::JobId::DIE.0, "and the death job");
    assert!(
        !world
            .figure(other)
            .is_some_and(|f| f.has_flag(figure_flags::DEAD)),
        "only the named npc dies"
    );
    assert!(
        api.fired()
            .iter()
            .any(|f| f.npc == 500 && f.transition == "dead"),
        "the death raised FigureDeadEvent for npc 500: {:?}",
        api.fired()
    );

    // The vanish action is not a kill (CUTSCENE-01-11): the record keeps its npc id gone but it
    // never enters the Die job.
    api.eval(r#"m2 = GdsMain:CreateStateMachine("_NPC_501", 1, 501, 0, 0)"#)
        .unwrap();
    api.eval(r#"b = m2:CreateState(0, "b")"#).unwrap();
    api.eval(r#"t2 = b:CreateTransition("vanish", b)"#).unwrap();
    api.eval(r#"t2:AddAction(Vanish{NpcId = 501})"#).unwrap();
    for _ in 0..8 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let gone = world.figure(other).expect("the vanished figure");
    assert_eq!(gone.npc_id, 0, "the vanish clears the npc id");
    assert_eq!(
        gone.job.id,
        sf_game::loot::RELEASE_DELAY,
        "and enters the release delay, not the Die job"
    );
    assert_ne!(gone.job.id, sf_game::JobId::DIE);
}

#[test]
fn kill_npc_leaves_an_unkillable_figure_alive() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let mut api = host(&install);
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let victim = world.free_slot().expect("a free slot");
    let mut unkillable = Figure {
        npc_id: 502,
        cell: Cell::new(20, 20),
        ..Figure::default()
    };
    unkillable.stats.life.base = 100;
    unkillable.flags |= figure_flags::UNKILLABLE;
    world.insert(victim, unkillable);
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert!(api.errors().is_empty(), "{:?}", api.errors());

    // The same `Kill{NpcId}` the scripts build: 0x7FFF damage through the deal-damage path.
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_502", 1, 502, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("kill", a)"#).unwrap();
    api.eval(r#"t:AddAction(Kill{NpcId = 502})"#).unwrap();
    // A watcher whose condition is the death event (CGdsFigureDeadEvent, 0x008E5460).
    api.eval(r#"watch = GdsMain:CreateStateMachine("_NPC_502_watch", 1, 502, 0, 0)"#)
        .unwrap();
    api.eval(r#"w = watch:CreateState(0, "w")"#).unwrap();
    api.eval(r#"tw = w:CreateTransition("dead", w)"#).unwrap();
    api.eval(r#"tw:AddCondition(FigureDying{NpcId = 502})"#)
        .unwrap();
    for _ in 0..8 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let survivor = world.figure(victim).expect("the victim");
    assert!(
        !survivor.has_flag(figure_flags::DEAD),
        "the UNKILLABLE record keeps KillNpc from killing it"
    );
    assert_eq!(
        survivor.stats.life.percent_left(),
        90,
        "the damage path restored it to 90 %"
    );
    assert!(
        survivor
            .hate
            .iter()
            .all(|e| e.figure != 0 || (e.aggro == 0 && e.hate == 0)),
        "a blow from nobody leaves no hate entry: {:?}",
        survivor.hate
    );
    assert!(
        !api.fired()
            .iter()
            .any(|f| f.npc == 502 && f.transition == "dead"),
        "no death event fired: {:?}",
        api.fired()
    );
}
