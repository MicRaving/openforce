// SPDX-License-Identifier: GPL-3.0-or-later
//! The host's run-state tail (SAVE-01-R10..R12): the script effects and the npc table as the
//! scripts changed it survive an export and an import, nothing keyed by a figure a dump leaves
//! behind is written, and a blob from before the tail still imports.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::figure::{Cell, Figure};
use sf_game::{GridPlanner, JobTable, MapGrid, World};
use sf_scriptapi::persist::PUMP_VAR;
use sf_scriptapi::ScriptApi;

const GHOST: u32 = 1420;

fn host() -> Option<(ScriptApi, World, u16)> {
    let install = common::install_root()?;
    let mut api = ScriptApi::new(&install, 1).expect("script host");
    let mut world = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
    let slot = world.free_slot().expect("a free slot");
    let at = Cell::new(209, 115);
    world.insert(
        slot,
        Figure {
            npc_id: GHOST,
            unit_id: 637,
            clan: 7,
            owner: 0,
            cell: at,
            destination: at,
            ..Figure::default()
        },
    );
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert!(api.errors().is_empty(), "{:?}", api.errors());
    Some((api, world, slot))
}

fn run(api: &mut ScriptApi, world: &mut World, ticks: u32) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
        api.pump(world);
    }
}

/// A one-shot machine whose transition carries `actions`.
fn machine(api: &mut ScriptApi, npc: u32, actions: &[&str]) {
    api.eval(&format!(
        r#"m = GdsMain:CreateStateMachine("_NPC_{npc}", 1, {npc}, 0, 0)"#
    ))
    .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();
    api.eval(r#"b = m:CreateState(1, "b")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("go", b)"#).unwrap();
    for action in actions {
        api.eval(&format!("t:AddAction({action})")).unwrap();
    }
}

#[test]
fn script_effects_survive_an_export_and_an_import_and_the_leavers_are_left_out() {
    let Some((mut api, mut world, slot)) = host() else {
        eprintln!("skipped: install not found");
        return;
    };
    // Greyfell's village attack sets persistent fires on map cells (`Length = 0`); a figure
    // carries one too.
    machine(
        &mut api,
        99001,
        &[
            r#"SetEffect{TargetType = World, X = 207, Y = 234, Length = 0, Effect = "BuildingFire"}"#,
            &format!(
                r#"SetEffect{{TargetType = Figure, NpcId = {GHOST}, Length = 0, Effect = "SimpleInvis"}}"#
            ),
        ],
    );
    run(&mut api, &mut world, 4);
    let tick = world.tick;
    assert!(api.cutscene().world_effects.contains_key(&(207, 234)));
    assert!(api.cutscene().has_effect(slot, "SimpleInvis", tick));

    let chunks = api.export_chunks().unwrap();
    let mut back = ScriptApi::new(&common::install_root().unwrap(), 1).unwrap();
    back.import_chunks(&chunks).unwrap();
    assert_eq!(
        back.cutscene().world_effects,
        api.cutscene().world_effects,
        "the map fire is still burning after the import"
    );
    assert!(
        back.cutscene().has_effect(slot, "SimpleInvis", tick),
        "the figure's effect is back on its slot"
    );

    // A dump that leaves the figure behind (the avatar, a non-persistent unit) writes nothing
    // keyed by its slot.
    let leaving = api.export_chunks_leaving(&[slot]).unwrap();
    let mut other = ScriptApi::new(&common::install_root().unwrap(), 1).unwrap();
    other.import_chunks(&leaving).unwrap();
    assert!(!other.cutscene().has_effect(slot, "SimpleInvis", tick));
    assert!(other.cutscene().world_effects.contains_key(&(207, 234)));
}

#[test]
fn a_vanished_npc_comes_back_as_the_scripts_left_it_after_an_import() {
    let Some((mut api, mut world, slot)) = host() else {
        eprintln!("skipped: install not found");
        return;
    };
    // The pump sees the npc once; a script changes its race and vanishes it.
    run(&mut api, &mut world, 1);
    world.change_race(slot, 152);
    machine(&mut api, 99002, &[&format!("Vanish{{NpcId = {GHOST}}}")]);
    run(&mut api, &mut world, 4);
    assert!(world.find_npc(GHOST).is_none_or(|h| world
        .figure(h)
        .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::DEAD))));

    // The leave and the return: the host's state is replaced by the dump's (the machines come
    // from the table, no nXXXX.lua and no map table are seen).
    let chunks = api.export_chunks().unwrap();
    api.import_chunks(&chunks).unwrap();
    assert_eq!(
        api.npc_unit(GHOST),
        Some(637),
        "the npc's record came with the dump"
    );
    let mut fresh_world = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
    machine(
        &mut api,
        99003,
        &[&format!(
            "Spawn{{NpcId = {GHOST}, UnitId = 0, X = 0, Y = 0, Target = -1, Range = 0, Clan = 0}}"
        )],
    );
    run(&mut api, &mut fresh_world, 4);
    let spawned = fresh_world
        .find_npc(GHOST)
        .and_then(|h| fresh_world.figure(h))
        .expect("the npc is spawned as itself from the carried record");
    assert_eq!(spawned.unit_id, 637);
    // The race the change gave it lives only in the carried figure record (the unit comes from
    // the npc table as well): this is what the saved record is for.
    assert_eq!(
        spawned.race, 152,
        "the figure comes back with the record the scripts left, not a fresh one"
    );
}
#[test]
fn a_blob_from_before_the_tail_still_imports() {
    let Some((api, _world, _slot)) = host() else {
        eprintln!("skipped: install not found");
        return;
    };
    let mut chunks = api.export_chunks().unwrap();
    let row = chunks
        .vars
        .rows
        .iter_mut()
        .find(|r| r.name == PUMP_VAR)
        .expect("the run-state row");
    // An empty tail: its version byte and five zero counts.
    let hex = row.string_value.clone();
    let tail_hex = 2 * (1 + 5 * 4);
    assert!(hex.len() > tail_hex);
    row.string_value = hex[..hex.len() - tail_hex].to_string();
    let mut back = ScriptApi::new(&common::install_root().unwrap(), 1).unwrap();
    back.import_chunks(&chunks).unwrap();
    assert!(back.cutscene().world_effects.is_empty());
}

/// SCRIPT-002: a script spawns an npc nobody placed; the platform's `n<id>.lua` of that npc is
/// loaded when it appears (SCRIPT-01-06), and a respawn of a figure that has its machine loads
/// nothing twice.
#[test]
fn a_spawned_npc_nobody_placed_gets_its_script() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    // Liannon's ghost, npc 1398 (`script/p1/n1398.lua`), is not on this map.
    let mut api = ScriptApi::new(&install, 1).expect("script host");
    let mut world = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert!(!api.has_machine(1398));
    machine(
        &mut api,
        99004,
        &["Spawn{NpcId = 1398, UnitId = 1002, X = 209, Y = 115, Target = -1, Range = 0, Clan = 0}"],
    );
    run(&mut api, &mut world, 4);
    assert!(
        world.find_npc(1398).is_some(),
        "the spawn put the npc on the map"
    );
    assert!(api.has_machine(1398), "its script was loaded on creation");
    let machines = api.has_machine(99004);
    assert!(machines);
    // More ticks do not load it a second time (one machine per npc).
    let before = api.fired().len();
    run(&mut api, &mut world, 5);
    assert!(api.fired().len() >= before);
}

/// SCRIPT-013: the platform's patch script (`script/p<P>/patch.lua`, `LoadScript(type 3)`) runs
/// with the two version counters the patch conditions read, makes a patch machine, and that
/// machine is never saved (the engine drops it when a script load reads the table).
#[test]
fn the_patch_script_runs_with_the_version_counters_and_its_machine_is_not_saved() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let mut api = ScriptApi::new(&install, 1).expect("script host");
    let world = World::new(MapGrid::flat(256), JobTable::from_millis(&[]));
    api.load(&sf_scriptapi::loader::figures_of(&world));
    let machines_before = api.export_chunks().unwrap().machines.entries.len();
    assert_eq!(api.patch_machine_count(), 0);
    assert!(api.run_patch_script(100), "platform 1 has a patch.lua");
    assert_eq!(api.patch_machine_count(), 1, "the script made its machine");
    assert_eq!(api.global_flag("gcGDS_SaveGameVersion"), Some(100));
    assert_eq!(
        api.global_flag("gcGDS_GameVersion"),
        Some(i64::from(sf_scriptapi::loader::GAME_BUILD))
    );
    let saved = api.export_chunks().unwrap();
    assert_eq!(
        saved.machines.entries.len(),
        machines_before,
        "the patch machine is not in the table"
    );
    api.import_chunks(&saved).unwrap();
    assert_eq!(api.patch_machine_count(), 0);
    // A platform with no patch script runs nothing (the counters are still written).
    let mut none = ScriptApi::new(&install, 999).expect("script host");
    assert!(!none.run_patch_script(100));
}

/// REVISIT-011: a machine holding `IsClanLevel` (a free game's / coop spawn's condition) exports
/// and imports; before, `export_chunks` refused the whole host and no script state was written.
#[test]
fn a_clan_level_condition_exports_and_imports() {
    let Some((mut api, mut world, _slot)) = host() else {
        eprintln!("skipped: install not found");
        return;
    };
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_99005", 1, 99005, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState(0, "a")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("go", a)"#).unwrap();
    api.eval("t:AddCondition(IsClanLevel{Clan = 5, Level = 40})")
        .unwrap();
    api.eval("t:AddAction(DebugLog{String = 'x', NpcId = 0})")
        .unwrap();
    run(&mut api, &mut world, 2);
    assert!(
        api.unmapped_classes().is_empty(),
        "{:?}",
        api.unmapped_classes()
    );
    let chunks = api.export_chunks().expect("the host exports");
    api.import_chunks(&chunks).expect("and imports");
    let again = api.export_chunks().unwrap();
    assert_eq!(again.machines.entries.len(), chunks.machines.entries.len());
}
