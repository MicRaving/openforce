// SPDX-License-Identifier: GPL-3.0-or-later
//! `Spawn{NotPersistant = TRUE}` marks the figure it makes (SPAWN-001, SAVE-01-R10); a spawn
//! without it does not.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::{GridPlanner, JobTable, MapGrid, World};

#[test]
fn a_not_persistent_spawn_is_marked_and_a_plain_one_is_not() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    let mut world = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert!(api.errors().is_empty(), "{:?}", api.errors());
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_99001", 1, 99001, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();
    api.eval(r#"b = m:CreateState(1, "b")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("go", b)"#).unwrap();
    api.eval(
        r#"t:AddAction(Spawn{NpcId = 0, X = 100, Y = 100, Target = -1, Range = 0, Clan = 0, UnitId = 121, NotPersistant = TRUE})"#,
    )
    .unwrap();
    api.eval(
        r#"t:AddAction(Spawn{NpcId = 0, X = 130, Y = 130, Target = -1, Range = 0, Clan = 0, UnitId = 117})"#,
    )
    .unwrap();
    for _ in 0..4 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let units: Vec<(u16, u16)> = world
        .figures()
        .filter(|(_, f)| !f.is_free())
        .map(|(h, f)| (h, f.unit_id))
        .collect();
    println!(
        "figures {units:?}; marked {:?}",
        api.non_persistent_figures()
    );
    let np = units
        .iter()
        .find(|(_, u)| *u == 121)
        .expect("the marked spawn");
    let p = units
        .iter()
        .find(|(_, u)| *u == 117)
        .expect("the plain spawn");
    assert_eq!(api.non_persistent_figures(), vec![*np]);
    assert!(!api.non_persistent_figures().iter().any(|(h, _)| *h == p.0));
}
