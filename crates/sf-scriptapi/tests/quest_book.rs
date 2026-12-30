// SPDX-License-Identifier: GPL-3.0-or-later
//! The `quest-book` option's platform layer (RESTORE-02-38): on the Bone Temple (platform 213),
//! the campaign's four last quests - 1005 "The Final Battle", its step 1010, 1087 "In the
//! Shadow of the Phoenix" and its step 1096 - are closed once the extro cutscene's last story
//! flag comes on; without the layer they stay open as the shipped game leaves them.
//!
//! The flag-level host (the Greyfell grid, no figures): the layer reads one global flag and
//! writes quest states only. Skips when the install is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;
use std::path::Path;

use sf_game::{GridPlanner, World};
use sf_scriptapi::ScriptApi;

/// The repository's own mod folder.
fn mod_folder() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/mods/restored-content")
}

/// A host for platform 213 with `addons` mounted or not.
fn host(install: &Path, addons: &[&str]) -> Option<(ScriptApi, World)> {
    let grid = common::greyfell_grid(install)?;
    let mut world = World::new(grid, common::job_table(install));
    let overlay = mod_folder();
    let mut api = ScriptApi::new_overlaid(install, Some(&overlay), 213).ok()?;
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

fn pump(api: &mut ScriptApi, world: &mut World, ticks: u64) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
        api.pump(world);
    }
}

fn book(api: &ScriptApi) -> BTreeMap<u32, u32> {
    api.quest_rows()
        .into_iter()
        .map(|r| (r.quest, r.state))
        .collect()
}

/// The extro's last story flag (`script/p213/n32592_CutsceneExtro.lua:106` and `:215`, both
/// extro variants).
const BELIAL_NACH_HAUSE: &str = "gfg_P213_BelialNachHause";

/// Without the layer: the extro flag comes on and the four rows stay open (1005 is begun at
/// the map's start, `script/p213/n0.lua:22`; the other three begin later or not at all - none
/// is ever solved by a shipped script).
#[test]
fn without_the_layer_the_last_quests_stay_open() {
    let Some(install) = common::install_root() else {
        return;
    };
    let Some((mut api, mut world)) = host(&install, &[]) else {
        return;
    };
    pump(&mut api, &mut world, 60);
    api.set_global_flag(BELIAL_NACH_HAUSE, true);
    pump(&mut api, &mut world, 120);
    let quests = book(&api);
    for quest in [1005u32, 1010, 1087, 1096] {
        assert_ne!(
            quests.get(&quest).copied(),
            Some(4),
            "quest {quest}: no shipped script solves it"
        );
    }
    assert!(api.errors().is_empty(), "{:?}", api.errors());
}

/// With the layer: the flag closes all four, and they are still closed at the end - also after
/// the Mantis-camp step 1007 (`script/p213/n0.lua:78`) begins behind the flag and re-opens
/// quest 1005. On this host, without figures, the camps count as fallen and the step begins
/// some ticks into the map.
#[test]
fn the_quest_book_layer_closes_the_last_quests_at_the_extro() {
    let Some(install) = common::install_root() else {
        return;
    };
    let Some((mut api, mut world)) = host(&install, &["script/p213/restore_finale.lua"]) else {
        return;
    };
    pump(&mut api, &mut world, 60);
    api.set_global_flag(BELIAL_NACH_HAUSE, true);
    pump(&mut api, &mut world, 600);
    let quests = book(&api);
    for quest in [1005u32, 1007, 1010, 1087, 1096] {
        assert_eq!(
            quests.get(&quest).copied(),
            Some(4),
            "quest {quest}: solved at the end"
        );
    }
    assert!(api.errors().is_empty(), "{:?}", api.errors());
}
/// A save written after the extro flag keeps the closed rows: the states ride the script
/// chunks, the add-on machine is not saved and runs again on the load (RESTORE-01-2), and the
/// load pays nothing and re-solves nothing - the rows come back as they were saved.
#[test]
fn a_save_after_the_extro_keeps_the_closed_quests_closed() {
    let Some(install) = common::install_root() else {
        return;
    };
    let Some((mut api, mut world)) = host(&install, &["script/p213/restore_finale.lua"]) else {
        return;
    };
    pump(&mut api, &mut world, 60);
    api.set_global_flag(BELIAL_NACH_HAUSE, true);
    pump(&mut api, &mut world, 60);
    let chunks = api.export_chunks().unwrap();

    let mut loaded = ScriptApi::new_overlaid(&install, Some(&mod_folder()), 213).unwrap();
    loaded.set_addon_scripts(vec![(0, "script/p213/restore_finale.lua".to_string())]);
    loaded
        .import_chunks(&chunks)
        .expect("the saved state imports");
    let book_at_load: BTreeMap<u32, u32> = loaded
        .quest_rows()
        .into_iter()
        .map(|r| (r.quest, r.state))
        .collect();
    for quest in [1005u32, 1010, 1087, 1096] {
        assert_eq!(
            book_at_load.get(&quest).copied(),
            Some(4),
            "quest {quest}: the save carries the solved row"
        );
    }
    loaded.run_addon_scripts();
    pump(&mut loaded, &mut world, 600);
    let quests = book(&loaded);
    for quest in [1005u32, 1007, 1010, 1087, 1096] {
        assert_eq!(
            quests.get(&quest).copied(),
            Some(4),
            "quest {quest}: solved at the end, after the load too"
        );
    }
    assert!(loaded.errors().is_empty(), "{:?}", loaded.errors());
}
