// SPDX-License-Identifier: GPL-3.0-or-later
//! A script `Spawn{Effect = ..., Length = ...}` puts the named effect on the new figure
//! (SPAWN-006): the camps' spawns carry `Materialize` for 2000 ms (`GdsRtsSpawnSystem.lua`), the
//! engine's executor 0x006FD399 adds it with 0x006DDB80 after the figure exists.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::{GridPlanner, JobTable, MapGrid, World};

#[test]
fn a_camp_spawn_puts_its_effect_on_the_new_figure() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    let mut world = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert!(api.errors().is_empty(), "{:?}", api.errors());
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_9001", 1, 9001, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("camp", a)"#).unwrap();
    // The arguments the RTS spawn system passes (`Effect = "Materialize", Length = 2000`).
    api.eval(
        r#"t:AddAction(Spawn{NpcId = 0, UnitId = 1002, X = 100, Y = 100, Target = -1, Range = 0, Clan = 0, Effect = "Materialize", Length = 2000})"#,
    )
    .unwrap();
    let number: u32 = {
        let r = api.eval(r#"return EffectList["Materialize"]"#).unwrap();
        format!("{r:?}")
            .chars()
            .filter(|c| c.is_ascii_digit())
            .collect::<String>()
            .parse()
            .expect("the effect's number")
    };
    for _ in 0..3 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let (slot, _) = world
        .figures()
        .find(|(_, f)| f.unit_id == 1002)
        .expect("the camp figure is spawned");
    let list = api
        .cutscene()
        .effects
        .get(&slot)
        .expect("the spawn left an effect on the figure");
    let e = list.first().expect("one effect");
    assert_eq!(e.number, number, "the data's effect number");
    assert_eq!(e.name, "Materialize");
    assert_eq!(e.until.map(|u| u - e.since), Some(20), "2000 ms = 20 ticks");
}

#[test]
fn a_spawn_without_an_effect_leaves_none() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    let mut world = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
    api.load(&sf_scriptapi::loader::figures_of(&world));
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_9002", 1, 9002, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("plain", a)"#).unwrap();
    api.eval(
        r#"t:AddAction(Spawn{NpcId = 0, UnitId = 1002, X = 100, Y = 100, Target = -1, Range = 0, Clan = 0})"#,
    )
    .unwrap();
    for _ in 0..3 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let (slot, _) = world
        .figures()
        .find(|(_, f)| f.unit_id == 1002)
        .expect("spawned");
    assert!(!api.cutscene().effects.contains_key(&slot));
}
