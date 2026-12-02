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
use sf_scriptapi::dialog::{DialogEvent, DialogOut};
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

/// A host for `platform` with the mod folder mounted, `addons` named or not. The world is the
/// Greyfell grid with no figures: the add-on rules read only flags and quests, as the ones this
/// lane ships (RESTORE-02-20..-4).
fn host_on(install: &Path, platform: u32, addons: &[&str]) -> Option<(ScriptApi, World)> {
    let grid = common::greyfell_grid(install)?;
    let mut world = World::new(grid, common::job_table(install));
    let overlay = mod_folder();
    let mut api = ScriptApi::new_overlaid(install, Some(&overlay), platform).ok()?;
    api.set_addon_scripts(
        addons
            .iter()
            .enumerate()
            .map(|(i, k)| (u32::try_from(i).unwrap_or(0), (*k).to_string()))
            .collect(),
    );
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

/// RESTORE-02-1 / RESTORE-02-20: the epilogue's flag is read by Hirin's own machine
/// (`script/P202/n11083.lua:79`) and set by no file; the layer raises it from the Bone Temple's
/// finale. Off, the platform's script state is the plain one; on and untriggered, nothing changes;
/// on and triggered, exactly the one flag comes on.
#[test]
fn the_hirin_layer_raises_the_epilogue_flag_only_after_the_finale() {
    const HIRIN: &str = "script/p202/restore_hirin.lua";
    // `SetGlobalFlagTrue{Name = "X"}` writes the variable `gfX` (CAMPAIGN-CHAIN).
    const FINALE: &str = "gfg_P213_DariusFrei";
    const EPILOGUE: &str = "gfg_213EreonFree";
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let (Some((mut plain, mut world_plain)), Some((mut off, mut world_off))) =
        (host_on(&install, 202, &[]), host_on(&install, 202, &[]))
    else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let Some((mut on, mut world_on)) = host_on(&install, 202, &[HIRIN]) else {
        return;
    };
    assert!(
        on.has_machine(ADDON_NPC_BASE),
        "the layer is the machine of the private npc id"
    );
    assert!(
        !off.has_machine(ADDON_NPC_BASE),
        "no layer named, no machine of the private id"
    );
    run(&mut plain, &mut world_plain, 40);
    run(&mut off, &mut world_off, 40);
    assert_eq!(
        plain.export_chunks().expect("the plain host exports"),
        off.export_chunks()
            .expect("the host without the layer exports"),
        "with the layer off the platform's saved script state is the plain one"
    );
    // Untriggered: the layer changes no variable (its condition is false on a fresh P202 load).
    run(&mut on, &mut world_on, 40);
    assert_eq!(
        on.global_vars(),
        plain.global_vars(),
        "the layer does nothing before the Bone Temple finale"
    );
    // The finale's own setter; the layer raises the epilogue's flag once.
    on.set_global_flag(FINALE, true);
    run(&mut on, &mut world_on, 40);
    assert_eq!(
        on.global_flag(EPILOGUE),
        Some(1),
        "the epilogue's flag comes on with the finale's: {:?}",
        on.global_vars()
            .iter()
            .filter(|(k, _)| k.contains("Ereon"))
            .collect::<Vec<_>>()
    );
    assert!(on.errors().is_empty(), "script errors: {:?}", on.errors());
    // The plain platform at the same tick as `on` after its trigger: the layer's only difference
    // is the epilogue's flag (`set_global_flag` adds the harness row for FINALE; both sides drop
    // it). A later-tick plain host keeps the comparison free of the platform's own later events.
    let Some((mut later, mut world_later)) = host_on(&install, 202, &[]) else {
        return;
    };
    run(&mut later, &mut world_later, 80);
    let mut expected = later.global_vars();
    expected.insert(EPILOGUE.to_string(), 1);
    let mut got = on.global_vars();
    got.remove(FINALE);
    expected.remove(FINALE);
    assert_eq!(got, expected, "the layer adds exactly the epilogue's flag");
}

/// A world built from the City of Souls map (its figures and objects placed) with platform 202's
/// scripts; the first pump loads them. Used to drive Hirin's real dialog headless.
fn p202_rig(install: &Path, addons: &[&str]) -> Option<(ScriptApi, World)> {
    let map = common::corpus_map("map/campaign3/P202_City_Of_Souls.map")?;
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let units = std::sync::Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    let mut world = World::new(grid, common::job_table(install));
    world.platform = 202;
    world.place_campaign_objects(&doc);
    world.populate_from_map(&doc, &units);
    world.units = Some(units);
    let mut api = ScriptApi::new_overlaid(install, Some(&mod_folder()), 202).ok()?;
    api.set_addon_scripts(
        addons
            .iter()
            .enumerate()
            .map(|(i, k)| (u32::try_from(i).unwrap_or(0), (*k).to_string()))
            .collect(),
    );
    Some((api, world))
}

/// Walk Hirin's opening conversation: the begin offer, the forced lines 4-6 (the recognition) and
/// the lore tree's offers; returns the offered answers' tags at the recognition.
fn hirin_offers_after_recognition(api: &mut ScriptApi, world: &mut World) -> Vec<String> {
    api.dialog_event(11083, DialogEvent::Begin);
    for _ in 0..3000 {
        world.step(&mut GridPlanner);
        api.pump(world);
        for out in api.take_dialog() {
            match out {
                DialogOut::End { .. } => return Vec::new(),
                DialogOut::Talk { talk, .. } => {
                    let forced: Vec<u32> = talk
                        .answers
                        .iter()
                        .filter(|a| a.forced)
                        .map(|a| a.id)
                        .collect();
                    if !forced.is_empty() {
                        api.dialog_event(11083, DialogEvent::Answer(forced[0]));
                    } else if !talk.answers.is_empty() {
                        let tags = talk.answers.iter().map(|a| a.line.tag.clone()).collect();
                        api.dialog_event(11083, DialogEvent::End);
                        return tags;
                    }
                }
            }
        }
    }
    Vec::new()
}

/// RESTORE-02-1: the element itself - with the flag, Hirin's recognition offers the epilogue's
/// fourth line (`hirinP202_032PC`, AnswerId 33); without it, the offer list has three lines.
#[test]
fn the_hirin_layer_puts_the_epilogue_answer_in_hirins_offer() {
    const HIRIN: &str = "script/p202/restore_hirin.lua";
    const LINE: &str = "hirinP202_032PC";
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut off, mut world_off)) = p202_rig(&install, &[]) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let Some((mut on, mut world_on)) = p202_rig(&install, &[HIRIN]) else {
        return;
    };
    // The first pump builds the platform: run out the load before the dialog.
    run(&mut off, &mut world_off, 60);
    run(&mut on, &mut world_on, 60);
    assert!(on.errors().is_empty(), "script errors: {:?}", on.errors());
    let without = hirin_offers_after_recognition(&mut off, &mut world_off);
    assert!(
        !without.iter().any(|t| t == LINE),
        "without the layer the epilogue's line is not offered: {without:?}"
    );
    // The finale's flag, as its own P213 event sets it; the layer raises the epilogue's.
    on.set_global_flag("gfg_P213_DariusFrei", true);
    run(&mut on, &mut world_on, 40);
    let with = hirin_offers_after_recognition(&mut on, &mut world_on);
    assert!(
        with.iter().any(|t| t == LINE),
        "with the layer the epilogue's line is offered: {with:?}"
    );
}

/// A world built from the Kathai map with platform 209's scripts (the first pump loads them).
fn p209_rig(install: &Path, addons: &[&str]) -> Option<(ScriptApi, World)> {
    let map = common::corpus_map("map/campaign3/P209_Kathai.map")?;
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let units = std::sync::Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    let mut world = World::new(grid, common::job_table(install));
    world.platform = 209;
    world.place_campaign_objects(&doc);
    world.populate_from_map(&doc, &units);
    world.units = Some(units);
    let mut api = ScriptApi::new_overlaid(install, Some(&mod_folder()), 209).ok()?;
    api.set_addon_scripts(
        addons
            .iter()
            .enumerate()
            .map(|(i, k)| (u32::try_from(i).unwrap_or(0), (*k).to_string()))
            .collect(),
    );
    Some((api, world))
}

/// The answers Uru's answer-51 node offers. The story chain (answers 1-51) is not walked: the
/// begin starts the conversation so the machine's dialog state is live, its first talk is
/// discarded, and the answer-51 id is posted directly - the node whose conditions are the gate.
fn uru_offers_at_answer_51(api: &mut ScriptApi, world: &mut World) -> Vec<String> {
    api.dialog_event(8588, DialogEvent::Begin);
    for _ in 0..40 {
        world.step(&mut GridPlanner);
        api.pump(world);
        api.take_dialog();
    }
    api.dialog_event(8588, DialogEvent::Answer(51));
    for _ in 0..600 {
        world.step(&mut GridPlanner);
        api.pump(world);
        for out in api.take_dialog() {
            match out {
                DialogOut::End { .. } => return Vec::new(),
                DialogOut::Talk { talk, .. } => {
                    if !talk.answers.is_empty() {
                        let tags = talk.answers.iter().map(|a| a.line.tag.clone()).collect();
                        api.dialog_event(8588, DialogEvent::End);
                        return tags;
                    }
                }
            }
        }
    }
    Vec::new()
}

/// RESTORE-02-2: with the flag, Uru's answer-51 node offers the Ereon answer (`uru209_101PC`,
/// AnswerId 105); without it, the four other lore lines remain and the Ereon one does not appear.
#[test]
fn the_uru_layer_puts_the_ereon_answer_in_urus_offer() {
    const URU: &str = "script/p209/restore_uru.lua";
    const LINE: &str = "uru209_101PC";
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut off, mut world_off)) = p209_rig(&install, &[]) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let Some((mut on, mut world_on)) = p209_rig(&install, &[URU]) else {
        return;
    };
    run(&mut off, &mut world_off, 60);
    run(&mut on, &mut world_on, 60);
    assert!(on.errors().is_empty(), "script errors: {:?}", on.errors());
    assert!(
        on.global_flag("gfg_sP209EreonTold").is_none_or(|v| v == 0),
        "the layer does nothing before the Bone Temple finale"
    );
    let without = uru_offers_at_answer_51(&mut off, &mut world_off);
    assert!(
        !without.iter().any(|t| t == LINE),
        "without the layer the Ereon answer is not offered: {without:?}"
    );
    on.set_global_flag("gfg_P213_DariusFrei", true);
    run(&mut on, &mut world_on, 200);
    assert_eq!(
        on.global_flag("gfg_sP209EreonTold"),
        Some(1),
        "the layer raises the Ereon flag with the finale's"
    );
    let with = uru_offers_at_answer_51(&mut on, &mut world_on);
    assert!(
        with.iter().any(|t| t == LINE),
        "with the layer the Ereon answer is offered: {with:?}"
    );
}

/// A world built from the Southern Windwalls map with platform 10's scripts.
fn p10_rig(install: &Path, addons: &[&str]) -> Option<(ScriptApi, World)> {
    let map = common::corpus_map("map/campaign/008_southern_windwalls.map")?;
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let units = std::sync::Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    let mut world = World::new(grid, common::job_table(install));
    world.platform = 10;
    world.place_campaign_objects(&doc);
    world.populate_from_map(&doc, &units);
    world.units = Some(units);
    let mut api = ScriptApi::new_overlaid(install, Some(&mod_folder()), 10).ok()?;
    api.set_addon_scripts(
        addons
            .iter()
            .enumerate()
            .map(|(i, k)| (u32::try_from(i).unwrap_or(0), (*k).to_string()))
            .collect(),
    );
    Some((api, world))
}

/// The answers at the first non-forced node of an npc's dialog (forced lines are taken).
fn dialog_offers(api: &mut ScriptApi, world: &mut World, npc: u32) -> Vec<String> {
    api.dialog_event(npc, DialogEvent::Begin);
    for _ in 0..3000 {
        world.step(&mut GridPlanner);
        api.pump(world);
        for out in api.take_dialog() {
            match out {
                DialogOut::End { .. } => return Vec::new(),
                DialogOut::Talk { talk, .. } => {
                    let forced: Vec<u32> = talk
                        .answers
                        .iter()
                        .filter(|a| a.forced)
                        .map(|a| a.id)
                        .collect();
                    if !forced.is_empty() {
                        api.dialog_event(npc, DialogEvent::Answer(forced[0]));
                    } else if !talk.answers.is_empty() {
                        let tags = talk.answers.iter().map(|a| a.line.tag.clone()).collect();
                        api.dialog_event(npc, DialogEvent::End);
                        return tags;
                    }
                }
            }
        }
    }
    Vec::new()
}

/// RESTORE-02-3: quest 139 is begun by the platform's own script on a fresh Southern Windwalls
/// (`script/P10/n0.lua:10-19`); the layer raises the player flag from that, and Skarvig's offer
/// gains "Was ist die Kaltmark?" (`skarvig016PC`). Without the layer the offer has four lines.
#[test]
fn the_coldmark_layer_puts_skarvigs_answer_in_his_offer() {
    const COLD: &str = "script/p10/restore_coldmark.lua";
    const LINE: &str = "skarvig016PC";
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut off, mut world_off)) = p10_rig(&install, &[]) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    let Some((mut on, mut world_on)) = p10_rig(&install, &[COLD]) else {
        return;
    };
    run(&mut off, &mut world_off, 200);
    run(&mut on, &mut world_on, 200);
    assert!(on.errors().is_empty(), "script errors: {:?}", on.errors());
    assert!(
        on.quest_rows()
            .iter()
            .any(|r| r.quest == 139 && r.state == 3),
        "quest 139 is begun by the platform's own script (kDbQuestStateActive = 3): {:?}",
        on.quest_rows()
            .iter()
            .filter(|r| r.quest == 139)
            .collect::<Vec<_>>()
    );
    let without = dialog_offers(&mut off, &mut world_off, 2177);
    assert!(
        !without.iter().any(|t| t == LINE),
        "without the layer the Coldmark answer is not offered: {without:?}"
    );
    let with = dialog_offers(&mut on, &mut world_on, 2177);
    assert!(
        with.iter().any(|t| t == LINE),
        "with the layer the Coldmark answer is offered: {with:?}"
    );
}

/// A world built from the Howling Mounds map with platform 15's scripts.
fn p15_rig(install: &Path, addons: &[&str]) -> Option<(ScriptApi, World)> {
    let map = common::corpus_map("map/campaign/012_howling_mounds.map")?;
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let units = std::sync::Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    let mut world = World::new(grid, common::job_table(install));
    world.platform = 15;
    world.place_campaign_objects(&doc);
    world.populate_from_map(&doc, &units);
    world.units = Some(units);
    let mut api = ScriptApi::new_overlaid(install, Some(&mod_folder()), 15).ok()?;
    api.set_addon_scripts(
        addons
            .iter()
            .enumerate()
            .map(|(i, k)| (u32::try_from(i).unwrap_or(0), (*k).to_string()))
            .collect(),
    );
    Some((api, world))
}

/// Run one action through a probe machine's transition (an action called from `eval` alone would
/// only be built, not executed).
fn run_action(api: &mut ScriptApi, world: &mut World, name: &str, action: &str) {
    for line in [
        format!(r#"{name}m = GdsMain:CreateStateMachine("_NPC_{name}", 15, 4900, 0, 0)"#),
        format!(r#"{name}a = {name}m:CreateState("a")"#),
        format!(r#"{name}b = {name}m:CreateState("b")"#),
        format!(r#"{name}t = {name}a:CreateTransition("t", {name}b)"#),
        format!(r#"{name}t:AddAction({action})"#),
    ] {
        api.eval(&line)
            .expect("the probe machine's action is built");
    }
    run(api, world, 40);
}

/// RESTORE-02-4: the four gaps the files leave, each as the layer's own rule - the name pair
/// (`Q183HomunculusAlive` -> `Q183HomunculusAwake`), 233 begun from 232 Solved, one Dream Thief
/// (unit 720) spawned when 233 is Active, and 234 solved on the homunculus' reward flag.
#[test]
fn the_homunculus_layer_opens_233_spawns_the_dream_thief_and_closes_234() {
    const HOM: &str = "script/p15/restore_homunculus.lua";
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = p15_rig(&install, &[HOM]) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    run(&mut api, &mut world, 120);
    assert!(api.errors().is_empty(), "script errors: {:?}", api.errors());
    // The name pair: the creature's dialog sets Alive; the platform waits for Awake.
    api.set_global_flag("gfQ183HomunculusAlive", true);
    run(&mut api, &mut world, 120);
    assert_eq!(
        api.global_flag("gfQ183HomunculusAwake"),
        Some(1),
        "the layer raises the awake flag from the alive one"
    );
    // 232 solved (as n3316.lua:87 does) opens 233.
    run_action(&mut api, &mut world, "hm232", "QuestSolve{QuestId = 232}");
    run(&mut api, &mut world, 200);
    assert!(
        api.quest_rows()
            .iter()
            .any(|r| r.quest == 233 && r.state == 3),
        "233 is begun once 232 is solved: {:?}",
        api.quest_rows()
            .iter()
            .filter(|r| (232..=234).contains(&r.quest))
            .collect::<Vec<_>>()
    );
    // The data's only source of the Humming Obsidian: a Dream Thief (unit 720).
    let thieves = world.figures().filter(|(_, f)| f.unit_id == 720).count();
    assert_eq!(thieves, 1, "one Dream Thief appears with 233");
    // 234 closes on the reward the awakened creature pays.
    run_action(&mut api, &mut world, "hm234", "QuestBegin{QuestId = 234}");
    api.set_global_flag("grHomunculus", true);
    run(&mut api, &mut world, 400);
    assert!(
        api.quest_rows()
            .iter()
            .any(|r| r.quest == 234 && r.state == 4),
        "234 is solved on the Homunculus reward: {:?}",
        api.quest_rows()
            .iter()
            .filter(|r| (232..=234).contains(&r.quest))
            .collect::<Vec<_>>()
    );
    assert!(api.errors().is_empty(), "script errors: {:?}", api.errors());
}

/// A world on `map` with `platform`'s scripts, its merchants' tables installed.
fn map_rig(
    install: &Path,
    map: &str,
    platform: u32,
    addons: &[&str],
) -> Option<(ScriptApi, World)> {
    let map = common::corpus_map(map)?;
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let units = std::sync::Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    let mut world = World::new(grid, common::job_table(install));
    world.platform = platform;
    world.place_campaign_objects(&doc);
    world.populate_from_map(&doc, &units);
    world.units = Some(units);
    world.trade.install(std::sync::Arc::new(
        sf_game::trade::TradeCatalog::from_database(&db),
    ));
    let mut api = ScriptApi::new_overlaid(install, Some(&mod_folder()), platform).ok()?;
    api.set_addon_scripts(
        addons
            .iter()
            .enumerate()
            .map(|(i, k)| (u32::try_from(i).unwrap_or(0), (*k).to_string()))
            .collect(),
    );
    Some((api, world))
}

/// RESTORE-02-29: each dwarf trader the layer places stands on the map once, is a
/// merchant with stock, and a save taken afterwards does not place him again. Without the layer
/// none of them is there.
#[test]
fn the_dwarf_trader_layer_places_five_merchants_with_stock_once() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let cases: [(&str, u32, &str, &[u16]); 3] = [
        (
            "map/campaign/008_southern_windwalls.map",
            10,
            "script/p10/restore_traders.lua",
            &[918, 919],
        ),
        (
            "map/campaign/018_farlorns_hope.map",
            21,
            "script/p21/restore_traders.lua",
            &[990, 991],
        ),
        (
            "map/campaign/005_wildland_pass.map",
            6,
            "script/p6/restore_traders.lua",
            &[1032],
        ),
    ];
    for (map, platform, layer, wanted) in cases {
        let Some((mut api, mut world)) = map_rig(&install, map, platform, &[layer]) else {
            eprintln!("skipped: no corpus map {map}");
            continue;
        };
        let Some((mut off, mut world_off)) = map_rig(&install, map, platform, &[]) else {
            continue;
        };
        run(&mut api, &mut world, 300);
        run(&mut off, &mut world_off, 300);
        assert!(api.errors().is_empty(), "script errors: {:?}", api.errors());
        for &unit in wanted {
            let slots: Vec<u16> = world
                .figures()
                .filter(|(_, f)| f.unit_id == unit)
                .map(|(i, _)| i)
                .collect();
            assert_eq!(slots.len(), 1, "unit {unit} on platform {platform}");
            let merchant = world
                .merchant_of_figure(slots[0])
                .unwrap_or_else(|| panic!("unit {unit} is no merchant"));
            assert!(world.trade.goods(merchant).count() > 5, "unit {unit} stock");
            assert_eq!(
                world_off
                    .figures()
                    .filter(|(_, f)| f.unit_id == unit)
                    .count(),
                0,
                "without the layer unit {unit} is not placed"
            );
        }
        // A save in the middle: the flag says the traders are placed, so the load adds none.
        let saved = api.export_chunks().expect("the host exports");
        let mut again = ScriptApi::new_overlaid(&install, Some(&mod_folder()), platform).unwrap();
        again.set_addon_scripts(vec![(0, layer.to_string())]);
        again
            .import_chunks(&saved)
            .expect("the saved state imports");
        again.prepare_restore();
        again.run_event_scripts();
        again.run_addon_scripts();
        run(&mut again, &mut world, 120);
        for &unit in wanted {
            assert_eq!(
                world.figures().filter(|(_, f)| f.unit_id == unit).count(),
                1,
                "unit {unit} is not placed a second time after a load"
            );
        }
        assert!(
            again.errors().is_empty(),
            "script errors: {:?}",
            again.errors()
        );
    }
}

/// RESTORE-02-30: the real conversation to its end - the epilogue's offer, answers
/// 33 to 37 - pays the layer's thanks once; a save written before the conversation keeps the
/// layer's end state reachable.
#[test]
fn hirins_farewell_pays_the_thanks_once() {
    const HIRIN: &str = "script/p202/restore_hirin.lua";
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = p202_rig(&install, &[HIRIN]) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    run(&mut api, &mut world, 60);
    api.set_global_flag("gfg_P213_DariusFrei", true);
    run(&mut api, &mut world, 40);
    assert!(api
        .global_flag("gfRestoredHirinThanks")
        .is_none_or(|v| v == 0));
    let paid_before = api.experience();
    api.dialog_event(11083, DialogEvent::Begin);
    let mut asked = false;
    for _ in 0..4000 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
        for out in api.take_dialog() {
            if let DialogOut::Talk { talk, .. } = out {
                let forced = talk.answers.iter().find(|a| a.forced).map(|a| a.id);
                if let Some(id) = forced {
                    api.dialog_event(11083, DialogEvent::Answer(id));
                } else if !asked && talk.answers.iter().any(|a| a.id == 33) {
                    asked = true;
                    api.dialog_event(11083, DialogEvent::Answer(33));
                }
            }
        }
        if api.global_flag("gfRestoredHirinThanks") == Some(1) {
            break;
        }
    }
    assert!(asked, "the epilogue's answer was offered and taken");
    assert_eq!(
        api.global_flag("gfRestoredHirinThanks"),
        Some(1),
        "the farewell pays the thanks: {:?}",
        api.global_vars()
            .keys()
            .filter(|k| k.contains("Hirin"))
            .collect::<Vec<_>>()
    );
    run(&mut api, &mut world, 400);
    assert_eq!(
        api.experience() - paid_before,
        500,
        "the thanks are 500 experience, paid once"
    );
    assert!(api.errors().is_empty(), "script errors: {:?}", api.errors());
}

/// RESTORE-02-23: the homunculus chain saved in the middle (233 open, the Dream
/// Thief out) loads and closes 234, and spawns no second thief.
#[test]
fn the_homunculus_chain_finishes_after_a_save_in_the_middle() {
    const HOM: &str = "script/p15/restore_homunculus.lua";
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = p15_rig(&install, &[HOM]) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    run(&mut api, &mut world, 120);
    run_action(&mut api, &mut world, "ha232", "QuestSolve{QuestId = 232}");
    run(&mut api, &mut world, 200);
    assert!(api
        .quest_rows()
        .iter()
        .any(|r| r.quest == 233 && r.state == 3));
    let saved = api.export_chunks().expect("the host exports");
    let mut again = ScriptApi::new_overlaid(&install, Some(&mod_folder()), 15).unwrap();
    again.set_addon_scripts(vec![(0, HOM.to_string())]);
    again
        .import_chunks(&saved)
        .expect("the saved state imports");
    again.prepare_restore();
    again.run_event_scripts();
    again.run_addon_scripts();
    run(&mut again, &mut world, 200);
    assert_eq!(
        world.figures().filter(|(_, f)| f.unit_id == 720).count(),
        1,
        "no second Dream Thief"
    );
    run_action(&mut again, &mut world, "ha234", "QuestBegin{QuestId = 234}");
    again.set_global_flag("grHomunculus", true);
    run(&mut again, &mut world, 400);
    assert!(
        again
            .quest_rows()
            .iter()
            .any(|r| r.quest == 234 && r.state == 4),
        "234 closes after the load"
    );
    assert!(
        again.errors().is_empty(),
        "script errors: {:?}",
        again.errors()
    );
}

fn quest_state(api: &ScriptApi, quest: u32) -> Option<u32> {
    api.quest_rows()
        .iter()
        .find(|r| r.quest == quest)
        .map(|r| r.state)
}

/// RESTORE-02-31: quest 740 "Try to defend the mage" begins when the fetish is
/// given (643 solved) and is solved by the platform's own win flag; the mage's death closes it
/// as unsolvable instead.
#[test]
fn the_mage_war_layer_records_quest_740_to_its_end() {
    const WAR: &str = "script/p102/restore_mage_war.lua";
    const MAP: &str = "map/campaign2/P102_Stormcleaver_Rocks.map";
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    for lost in [false, true] {
        let Some((mut api, mut world)) = map_rig(&install, MAP, 102, &[WAR]) else {
            eprintln!("skipped: no corpus map");
            return;
        };
        run(&mut api, &mut world, 120);
        assert!(quest_state(&api, 740).is_none_or(|s| s <= 1));
        run_action(&mut api, &mut world, "mw643", "QuestSolve{QuestId = 643}");
        run(&mut api, &mut world, 100);
        assert_eq!(
            quest_state(&api, 740),
            Some(3),
            "begun with the fetish given"
        );
        if lost {
            api.set_global_flag("gfP102_PlayerJoinsMage2", true);
            run_action(&mut api, &mut world, "mwkill", "Kill{NpcId = 6969}");
            run(&mut api, &mut world, 200);
            let state = quest_state(&api, 740);
            assert!(
                state.is_some_and(|s| s != 3 && s != 4),
                "the mage's death ends it unsolved: {state:?}"
            );
        } else {
            api.set_global_flag("gfP102_Mage1WonWar", true);
            run(&mut api, &mut world, 200);
            assert_eq!(quest_state(&api, 740), Some(4), "solved by the win");
        }
        assert!(api.errors().is_empty(), "script errors: {:?}", api.errors());
    }
}

/// RESTORE-02-32: quest 984 begins when Skerg appears (two deaths in the maze
/// while 983 is open), survives a save, and is solved by his help.
#[test]
fn the_skerg_path_layer_records_quest_984_through_a_save() {
    const SKERG: &str = "script/p207/restore_skerg_path.lua";
    const MAP: &str = "map/campaign3/P207_Raven_Pass.map";
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = map_rig(&install, MAP, 207, &[SKERG]) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    run(&mut api, &mut world, 120);
    run_action(&mut api, &mut world, "sk983", "QuestBegin{QuestId = 983}");
    run(&mut api, &mut world, 60);
    assert!(
        quest_state(&api, 984).is_none_or(|s| s <= 1),
        "nothing before Skerg"
    );
    for name in ["skd1", "skd2"] {
        run_action(
            &mut api,
            &mut world,
            name,
            "IncreaseGlobalCounter{Name = \"g_p207_Avatar_Tot\"}",
        );
    }
    run(&mut api, &mut world, 100);
    assert_eq!(quest_state(&api, 984), Some(3), "begun when Skerg appears");
    let saved = api.export_chunks().expect("the host exports");
    let mut again = ScriptApi::new_overlaid(&install, Some(&mod_folder()), 207).unwrap();
    again.set_addon_scripts(vec![(0, SKERG.to_string())]);
    again
        .import_chunks(&saved)
        .expect("the saved state imports");
    again.prepare_restore();
    again.run_event_scripts();
    again.run_addon_scripts();
    again.set_global_flag("gfg_p207_Skerg_Hilf_Avatar", true);
    run(&mut again, &mut world, 200);
    assert_eq!(quest_state(&again, 984), Some(4), "solved by Skerg's help");
    assert!(
        again.errors().is_empty(),
        "script errors: {:?}",
        again.errors()
    );
}

/// A save made with a layer on loads with every layer off: the flags, quests and the layer's
/// saved machine come back, nothing errors and nothing the layer did is lost.
#[test]
fn a_save_with_a_layer_on_loads_with_the_layers_off() {
    const HOM: &str = "script/p15/restore_homunculus.lua";
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some((mut api, mut world)) = p15_rig(&install, &[HOM]) else {
        eprintln!("skipped: no corpus map");
        return;
    };
    run(&mut api, &mut world, 120);
    run_action(&mut api, &mut world, "of232", "QuestSolve{QuestId = 232}");
    run(&mut api, &mut world, 200);
    assert_eq!(quest_state(&api, 233), Some(3));
    let saved = api.export_chunks().expect("the host exports");
    let mut off = ScriptApi::new_overlaid(&install, Some(&mod_folder()), 15).unwrap();
    off.import_chunks(&saved).expect("the saved state imports");
    off.prepare_restore();
    off.run_event_scripts();
    off.run_addon_scripts();
    run(&mut off, &mut world, 200);
    assert_eq!(
        quest_state(&off, 233),
        Some(3),
        "the quest the layer opened stays"
    );
    assert_eq!(
        off.global_flag("gfTraumdiebP15Spawned"),
        Some(1),
        "the layer's flag stays"
    );
    assert_eq!(
        world.figures().filter(|(_, f)| f.unit_id == 720).count(),
        1,
        "the figure it spawned stays, once"
    );
    assert!(off.errors().is_empty(), "script errors: {:?}", off.errors());
}
