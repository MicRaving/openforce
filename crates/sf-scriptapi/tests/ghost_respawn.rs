// SPDX-License-Identifier: GPL-3.0-or-later
//! A script's `Umspawn`/`Respawn` puts a vanished figure back where the map placed it, not at the
//! map's corner (SCRIPT-02-03, `CGdsFigureSpawn::CGdsFigureSpawn` 0x008D3E00): when the action's
//! X or Y is 0 the constructor reads the npc's own cell from the figure table, and its unit from
//! the same record. The finding: Liannon's ghost (Udwin, npc 1398) despawns and respawns through
//! `Respawn` (`script/p1/n1398.lua`), and today it "teleports" to nowhere instead of back to its
//! post.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::figure::{Cell, Figure};
use sf_game::{GridPlanner, JobTable, MapGrid, World};

const GHOST: u32 = 1398;
/// The ghost's placed cell (`script/p1/n1398.lua`'s `SpawnOnlyWhen{X = 209, Y = 115}`).
const POST: Cell = Cell { x: 209, y: 115 };

#[test]
fn the_ghost_comes_back_to_its_post() {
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
            npc_id: GHOST,
            unit_id: 1002,
            cell: POST,
            destination: POST,
            ..Figure::default()
        },
    );
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert!(api.errors().is_empty(), "{:?}", api.errors());

    // The two actions the respawn system's Umspawn transition carries (GdsRespawnSystem.lua):
    // vanish, then `Spawn{NpcId, X = 0, Y = 0, UnitId = 0}` (the helper's `UnitId = self`).
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_1398", 1, 1398, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("umspawn", a)"#).unwrap();
    api.eval(r#"t:AddAction(Vanish{NpcId = 1398})"#).unwrap();
    api.eval(
        r#"t:AddAction(Spawn{NpcId = 1398, UnitId = 0, X = 0, Y = 0, Target = -1, Range = 0, Clan = 0})"#,
    )
    .unwrap();
    for _ in 0..3 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let back = world
        .find_npc(GHOST)
        .and_then(|i| world.figure(i))
        .expect("the ghost respawns");
    println!("ghost back at {:?}", back.cell);
    assert_eq!(back.cell, POST, "the respawn uses the npc's placed cell");
    assert_eq!(back.unit_id, 1002, "the respawn keeps the npc's unit");
}

#[test]
fn the_respawn_keeps_the_state_the_scripts_changed() {
    // Liannon's Terror from the Deep (npc 1420, unit 637): the map's script changes its race
    // while it fights (`ChangeRace{Race = 152}`, script/p1/n1420.lua), and a respawn after a
    // death must bring that state back - the respawn's `Spawn{UnitId = self}` reads the npc's
    // own record (0x008D3E00), not the map placement's defaults (WP-r62, owner row).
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
            npc_id: 1420,
            unit_id: 637,
            // The map's clan differs from the one the setter writes below, so the clan 3 that
            // comes back can only be the live record's byte (base: 7 came back).
            clan: 7,
            cell: POST,
            destination: POST,
            ..Figure::default()
        },
    );
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert!(api.errors().is_empty(), "{:?}", api.errors());

    // The pump sees the npc alive once (the snapshot reads figures as they die).
    world.step(&mut GridPlanner);
    api.pump(&mut world);
    // The fight changes the npc's race (the script's ChangeRace), then the figure dies.
    world.change_race(slot, 152);
    // The API's faction setter writes the record's +0x1FF byte (0x006F834F); it survives the
    // death the same way, because the npc's record is the live figure's (SCRIPT-01-43).
    world.set_faction(slot, 3);
    world.deal_damage(0, slot, 0x7FFF);
    for _ in 0..3 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    assert!(
        world
            .find_npc(1420)
            .and_then(|i| world.figure(i))
            .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::DEAD)),
        "the npc is dead (its corpse holds the id until the respawn takes it)"
    );

    // The respawn the system builds: `Spawn{NpcId, UnitId = 0, X = 0, Y = 0, Clan = 0}`.
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_1420r", 1, 1420, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("respawn", a)"#).unwrap();
    api.eval(
        r#"t:AddAction(Spawn{NpcId = 1420, UnitId = 0, X = 0, Y = 0, Target = -1, Range = 0, Clan = 0})"#,
    )
    .unwrap();
    for _ in 0..3 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let back = world
        .find_npc(1420)
        .and_then(|i| world.figure(i))
        .expect("the terror respawns");
    // The spawn constructor copies cell, unit and the +0x1FF byte (the clan); not the race
    // (0x008D3E00): the neutral ghost is hostile again (race from the unit), r66.
    assert_ne!(
        back.race, 152,
        "the respawn takes its race from the unit, not the script's ChangeRace"
    );
    assert_eq!(
        back.clan, 3,
        "the faction setter's byte (the clan) survives"
    );
}

#[test]
fn a_despawned_terror_comes_back_hostile() {
    // The owner's case (WP-7, r68): Liannon's Terror from the Deep (npc 1420, unit 637) turns
    // neutral when it has aggro near the shore (`ChangeRace{Race = 152}`, script/p1/n1420.lua)
    // and then *despawns* - the helper's `Despawn` ends in `Vanish{}` (GdsRespawnSystem.lua) -
    // and its `Respawn` spawns it back with `Spawn{UnitId = self}`. The engine builds that
    // figure from the npc's unit (0x008D3E00 copies unit, cell and clan, never the race), so it
    // is hostile again. Base (r67): the vanish snapshot came back whole, race 152 (neutral).
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let cff = install.join("data").join("GameData.cff");
    let Ok(database) = sf_data::Database::load(&cff) else {
        eprintln!("skipped: no GameData.cff");
        return;
    };
    let units = std::sync::Arc::new(sf_game::units::UnitCatalog::from_database(&database));
    let unit_race = units
        .build_figure(637, POST, 0, 0)
        .expect("unit 637 is in GameData.cff")
        .race;
    assert_ne!(unit_race, 152, "the unit itself is not the neutral race");
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).expect("script host");
    let mut world = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
    world.units = Some(units);
    let slot = world.spawn_figure(637, POST, 0).expect("a free slot");
    world.figure_mut(slot).expect("placed").npc_id = 1420;
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert!(api.errors().is_empty(), "{:?}", api.errors());
    world.step(&mut GridPlanner);
    api.pump(&mut world);
    world.change_race(slot, 152);

    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_1420d", 1, 1420, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("despawn", a)"#).unwrap();
    api.eval(r#"t:AddAction(Vanish{NpcId = 1420})"#).unwrap();
    api.eval(
        r#"t:AddAction(Spawn{NpcId = 1420, UnitId = 0, X = 0, Y = 0, Target = -1, Range = 0, Clan = 0})"#,
    )
    .unwrap();
    for _ in 0..3 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    let back = world
        .find_npc(1420)
        .and_then(|i| world.figure(i))
        .expect("the terror respawns");
    assert_eq!(back.unit_id, 637);
    assert_eq!(
        back.race, unit_race,
        "the respawn of a vanished npc takes its race from the unit (was {})",
        back.race
    );
}
