// SPDX-License-Identifier: GPL-3.0-or-later
//! The mod add-on scripts (`docs/spec/RESTORE-01.md`): the `restored-content` mod's layer
//! `fixed-flags` runs as one more machine on platform 111, and with no add-on named the load is
//! the plain one.
//!
//! A restored save (`RESTORE-01-2`, `EVENTS-01` §4.6) runs the add-on files again after its
//! machines: a machine the restored table holds is not built twice, a layer the table has no
//! machine for is built, and the file's own top level runs once in the fresh Lua state.
//!
//! The tests mount the repository's own `assets/mods/restored-content` folder as the overlay, so
//! they prove the file the mod ships, not a copy. They skip when the install or the corpus map is
//! absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::{Path, PathBuf};

use sf_game::{GridPlanner, World};
use sf_gamesave::scripts::ScriptChunks;
use sf_scriptapi::loader::ADDON_NPC_BASE;
use sf_scriptapi::ScriptApi;

const ADDON: &str = "script/p111/restore_flag_aliases.lua";
/// The flag the platform's own scripts set when the four camps are out.
const ASCII_FLAG: &str = "gfSpawnCampsZerstoertP111";

fn mod_folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/mods/restored-content")
}

/// Every global flag whose name is the misspelled one: the umlaut byte reads as one non-ASCII
/// character, so it is the key that has the same head and tail as the ASCII flag but not its
/// letters.
fn umlaut_flags(api: &ScriptApi) -> Vec<String> {
    api.global_vars()
        .into_iter()
        .filter(|(k, v)| {
            *v != 0
                && k.starts_with("gfSpawnCampsZerst")
                && k.ends_with("rtP111")
                && k.as_str() != ASCII_FLAG
        })
        .map(|(k, _)| k)
        .collect()
}

fn run(api: &mut ScriptApi, world: &mut World, ticks: u32) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
        api.pump(world);
    }
}

/// A host for platform 111 with the mod folder mounted, the add-on named or not.
fn host(install: &Path, addons: bool) -> Option<(ScriptApi, World)> {
    let grid = common::greyfell_grid(install)?;
    let mut world = World::new(grid, common::job_table(install));
    let overlay = mod_folder();
    let mut api = ScriptApi::new_overlaid(install, Some(&overlay), 111).ok()?;
    if addons {
        api.set_addon_scripts(vec![(0, ADDON.to_string())]);
    }
    api.load_with(&[], &[]);
    api.pump(&mut world);
    Some((api, world))
}

/// A host over `overlay` whose scripts come back from `chunks`, the way the loading screen loads a
/// save (`apps/openforce/src/shell/loading.rs`): the machines first, then the mod code that is not
/// saved (`EVENTS-01` §4.6, `RESTORE-01-2`). `addons` are the definition files this platform would
/// run; `tick` is the map clock the save was written at (a load carries it, and a condition's
/// `UpdateInterval` is measured from its saved stamp).
fn restored_host(
    install: &Path,
    overlay: &Path,
    addons: &[&str],
    chunks: &ScriptChunks,
    tick: u64,
) -> Option<(ScriptApi, World)> {
    let grid = common::greyfell_grid(install)?;
    let mut world = World::new(grid, common::job_table(install));
    world.tick = tick;
    let mut api = ScriptApi::new_overlaid(install, Some(overlay), 111).ok()?;
    api.set_addon_scripts(
        addons
            .iter()
            .enumerate()
            .map(|(i, k)| (u32::try_from(i).unwrap_or(0), (*k).to_string()))
            .collect(),
    );
    api.import_chunks(chunks)
        .expect("the saved script state imports");
    api.prepare_restore();
    api.run_event_scripts();
    api.run_addon_scripts();
    api.pump(&mut world);
    Some((api, world))
}

/// The add-on machines the host holds: one per definition file that is built.
fn addon_machines(api: &ScriptApi) -> usize {
    api.model()
        .machines
        .iter()
        .filter(|m| m.npc_id == ADDON_NPC_BASE)
        .count()
}

#[test]
fn the_flag_alias_runs_as_one_more_machine_and_raises_the_umlaut_spelling() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut on, mut world_on)) = host(&install, true) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    assert!(
        on.has_machine(ADDON_NPC_BASE),
        "the add-on is the machine of the private npc id"
    );
    assert!(on.errors().is_empty(), "script errors: {:?}", on.errors());
    assert!(on.warnings().is_empty(), "warnings: {:?}", on.warnings());

    run(&mut on, &mut world_on, 40);
    assert!(
        umlaut_flags(&on).is_empty(),
        "nothing raises the alias before the camps are out"
    );
    on.set_global_flag(ASCII_FLAG, true);
    run(&mut on, &mut world_on, 40);
    assert_eq!(
        umlaut_flags(&on).len(),
        1,
        "the umlaut spelling comes on with the ASCII one: {:?}",
        on.global_vars()
            .keys()
            .filter(|k| k.contains("SpawnCampsZerst"))
            .collect::<Vec<_>>()
    );
    assert!(on.errors().is_empty(), "script errors: {:?}", on.errors());
}

#[test]
fn with_no_add_on_named_the_load_is_the_plain_one() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let (Some((mut plain, mut world_plain)), Some((mut off, mut world_off))) =
        (host(&install, false), host(&install, false))
    else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let Some((mut on, mut world_on)) = host(&install, true) else {
        return;
    };
    assert!(
        !off.has_machine(ADDON_NPC_BASE),
        "no add-on, no machine of the private id"
    );
    for (api, world) in [
        (&mut plain, &mut world_plain),
        (&mut off, &mut world_off),
        (&mut on, &mut world_on),
    ] {
        run(api, world, 30);
        api.set_global_flag(ASCII_FLAG, true);
        run(api, world, 30);
    }
    // Off is the plain game: the same variables and the same saved script state.
    assert_eq!(plain.global_vars(), off.global_vars());
    assert_eq!(
        plain.export_chunks().unwrap(),
        off.export_chunks().unwrap(),
        "the saved script state of a load with the mod off is the plain one"
    );
    assert!(umlaut_flags(&off).is_empty());
    // On adds exactly the alias flag and one machine, and nothing else.
    let mut with_alias = plain.global_vars();
    let extra: Vec<String> = on
        .global_vars()
        .keys()
        .filter(|k| !with_alias.contains_key(*k))
        .cloned()
        .collect();
    assert_eq!(extra.len(), 1, "one new variable: {extra:?}");
    with_alias.insert(extra[0].clone(), 1);
    assert_eq!(on.global_vars(), with_alias);
}

#[test]
fn a_restored_save_keeps_one_machine_and_it_still_reacts() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    // A save whose add-on never fired: the machine is in the table, the umlaut spelling is not.
    let Some((mut live, mut world_live)) = host(&install, true) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    run(&mut live, &mut world_live, 40);
    assert!(umlaut_flags(&live).is_empty());
    let saved = live.export_chunks().expect("the live host exports");
    let saved_tick = world_live.tick;
    assert_eq!(
        addon_machines(&live),
        1,
        "the first load builds the one add-on machine"
    );
    let in_table = saved
        .machines
        .entries
        .iter()
        .filter(|e| e.machine.words[1] == ADDON_NPC_BASE)
        .count();
    assert_eq!(
        in_table, 1,
        "the add-on's machine is part of the saved table"
    );
    drop(live);
    drop(world_live);

    let Some((mut restored, mut world_restored)) =
        restored_host(&install, &mod_folder(), &[ADDON], &saved, saved_tick)
    else {
        return;
    };
    assert!(
        restored.errors().is_empty(),
        "script errors: {:?}",
        restored.errors()
    );
    assert_eq!(
        addon_machines(&restored),
        1,
        "the definition file runs, but the restored machine is not built a second time"
    );
    // The restored machine is the saved one and goes on answering.
    restored.set_global_flag(ASCII_FLAG, true);
    run(&mut restored, &mut world_restored, 40);
    assert_eq!(
        umlaut_flags(&restored).len(),
        1,
        "the restored machine raises the alias: {:?}",
        restored.global_vars()
    );
    assert!(
        restored.errors().is_empty(),
        "script errors: {:?}",
        restored.errors()
    );
}

#[test]
fn a_layer_switched_on_since_the_save_is_built_on_the_restored_platform() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    // A save made with the layer off: its table holds no add-on machine.
    let Some((mut plain, mut world_plain)) = host(&install, false) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    run(&mut plain, &mut world_plain, 30);
    assert_eq!(addon_machines(&plain), 0);
    let saved = plain.export_chunks().expect("the plain host exports");
    let saved_tick = world_plain.tick;
    drop(plain);
    drop(world_plain);

    let Some((mut restored, mut world_restored)) =
        restored_host(&install, &mod_folder(), &[ADDON], &saved, saved_tick)
    else {
        return;
    };
    assert_eq!(
        addon_machines(&restored),
        1,
        "a layer the restored table has no machine for is built over the restored flags"
    );
    assert!(
        restored.errors().is_empty(),
        "script errors: {:?}",
        restored.errors()
    );
    restored.set_global_flag(ASCII_FLAG, true);
    run(&mut restored, &mut world_restored, 40);
    assert_eq!(
        umlaut_flags(&restored).len(),
        1,
        "the new machine answers the restored flag: {:?}",
        restored.global_vars()
    );
}

/// A temporary overlay with one probe definition file: its top level counts its runs in a Lua
/// global, which the machine cannot see, so it proves the file itself ran in the restored state.
fn probe_overlay() -> (PathBuf, &'static str) {
    const PROBE: &str = "script/p111/probe_load_count.lua";
    let dir = std::env::temp_dir().join(format!("openforce-addons14-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("script/p111")).expect("the probe overlay is created");
    std::fs::write(
        dir.join(PROBE),
        "-- SPDX-License-Identifier: GPL-3.0-or-later\n\
         -- The lane's test probe: the top level counts the file's runs, the machine raises a\n\
         -- flag when the test sets its condition.\n\
         PROBE_LOADS = (PROBE_LOADS or 0) + 1\n\
         \n\
         function CreateStateMachine(_Type, _PlatformId, _NpcId, _X, _Y)\n\
         \tBeginDefinition(_Type, _PlatformId, _NpcId, _X, _Y)\n\
         \tOnOneTimeEvent\n\
         \t{\n\
         \t\tConditions = { IsGlobalFlagTrue { Name = \"PROBE_CONDITION\", UpdateInterval = 10 } },\n\
         \t\tActions = { SetGlobalFlagTrue { Name = \"PROBE_FIRED\" } },\n\
         \t}\n\
         \tEndDefinition()\n\
         end\n",
    )
    .expect("the probe file is written");
    (dir, PROBE)
}

#[test]
fn a_restored_load_runs_the_add_on_file_once_even_with_its_machine_in_the_table() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let (overlay, probe) = probe_overlay();
    let grid = common::greyfell_grid(&install).expect("the corpus map");
    let mut world = World::new(grid, common::job_table(&install));
    let mut live = ScriptApi::new_overlaid(&install, Some(&overlay), 111).expect("the probe host");
    live.set_addon_scripts(vec![(0, probe.to_string())]);
    live.load_with(&[], &[]);
    live.pump(&mut world);
    run(&mut live, &mut world, 30);
    let loads = live.eval("return PROBE_LOADS").expect("the probe reads");
    assert_eq!(
        loads[0].as_number(),
        Some(1.0),
        "the first load runs it once"
    );
    assert_eq!(addon_machines(&live), 1);
    let saved = live.export_chunks().expect("the probe host exports");
    let saved_tick = world.tick;
    drop(live);

    let Some((mut restored, mut world_restored)) =
        restored_host(&install, &overlay, &[probe], &saved, saved_tick)
    else {
        return;
    };
    // The restored host is a fresh Lua state: the file's top level is not saved with the machine.
    let loads = restored
        .eval("return PROBE_LOADS")
        .expect("the probe reads");
    assert_eq!(
        loads[0].as_number(),
        Some(1.0),
        "the restore runs the file again, exactly once"
    );
    assert_eq!(
        addon_machines(&restored),
        1,
        "the machine came back with the table and is not built again"
    );
    assert!(
        !restored
            .log()
            .iter()
            .any(|l| l.contains("Cannot locate function CreateStateMachine")),
        "the definition is found: {:?}",
        restored.log()
    );
    // The list is consumed: a second call runs nothing.
    restored.run_addon_scripts();
    let loads = restored
        .eval("return PROBE_LOADS")
        .expect("the probe reads");
    assert_eq!(
        loads[0].as_number(),
        Some(1.0),
        "one run per load, not one per call"
    );
    // The restored machine is the saved one and goes on answering. The variable's name carries
    // the helper's `gf` head (`IsGlobalFlagTrue{Name = "PROBE_CONDITION"}`).
    restored.set_global_flag("gfPROBE_CONDITION", true);
    run(&mut restored, &mut world_restored, 40);
    assert!(
        restored
            .global_flag("gfPROBE_FIRED")
            .is_some_and(|v| v != 0),
        "the restored machine answers the condition"
    );
    assert!(
        restored.errors().is_empty(),
        "script errors: {:?}",
        restored.errors()
    );
}
