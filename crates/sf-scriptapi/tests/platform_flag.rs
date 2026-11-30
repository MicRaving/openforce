// SPDX-License-Identifier: GPL-3.0-or-later
//! `gfGDS_PlatformLoaded` on a map change into a visited platform (SCRIPT-01-T5, SCRIPT-001).
//!
//! The engine sets the flag when a platform starts fresh and when the player arrives on a platform
//! that has a dump (portal, bindstone, respawn); a user savegame's load leaves it as the save holds
//! it (consumed). The platform machine (`GdsStateSystem.lua`) takes the flag, waits two seconds,
//! runs the `PlatformInitAction`s and clears it again, so the clear is the observable proof that
//! the per-visit chain ran.
//!
//! Skips when the install or the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::{Cell, Figure, GridPlanner, MapGrid, World};
use sf_scriptapi::cutscene::CutsceneEvent;
use sf_scriptapi::ScriptApi;

const FLAG: &str = "gfGDS_PlatformLoaded";

fn greyfell(install: &std::path::Path) -> Option<(World, u32)> {
    let map = common::corpus_map("map/campaign/000_Greyfell.map")?;
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(install));
    let platform = sf_game::CampaignTables::from_database(&db)
        .platform_of_map(&map.to_string_lossy())
        .unwrap_or(0);
    world.platform = platform;
    world.place_campaign_objects(&doc);
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    let slot = world.free_slot()?;
    let mut avatar = Figure {
        owner: 1,
        cell: Cell::new(117, 454),
        ..Figure::default()
    };
    avatar.job.task = sf_game::figure::KIND_AVATAR;
    world.insert(slot, avatar);
    Some((world, platform))
}

fn run(world: &mut World, api: &mut ScriptApi, ticks: u64) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
        api.pump(world);
    }
}

fn timer_stamped(api: &ScriptApi) -> bool {
    api.global_vars()
        .contains_key("gtGDS_PlatformLoadedResetTimer")
}

#[test]
fn a_map_change_into_a_visited_platform_sets_the_flag_and_a_savegame_load_does_not() {
    let (Some(install), Some(_)) = (common::install_root(), common::corpus_root()) else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    let Some((mut world, platform)) = greyfell(&install) else {
        eprintln!("skipped: Greyfell does not build");
        return;
    };
    // A first visit: the platform starts with the flag set. The opening scene runs (the platform
    // machine leaves `_IDLE` for it) and the machine, idle again, consumes the flag.
    let mut api = ScriptApi::new(&install, platform).unwrap();
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert_eq!(api.global_flag(FLAG), Some(1), "a fresh platform sets it");
    let mut ended = false;
    for _ in 0..4000 {
        run(&mut world, &mut api, 1);
        ended |= api
            .take_cutscene_events()
            .iter()
            .any(|e| matches!(e, CutsceneEvent::End { .. }));
        if ended {
            break;
        }
    }
    assert!(ended, "the opening scene ended");
    run(&mut world, &mut api, 300);
    assert_eq!(
        api.global_flag(FLAG),
        Some(0),
        "the first visit consumed it"
    );
    let chunks = api.export_chunks().unwrap();

    // A savegame load: the machines come back, the flag stays as saved, nothing replays.
    let mut loaded = ScriptApi::new(&install, platform).unwrap();
    loaded.import_chunks(&chunks).unwrap();
    assert_eq!(loaded.global_flag(FLAG), Some(0), "a load does not set it");
    let (mut loaded_world, _) = greyfell(&install).unwrap();
    loaded_world.tick = world.tick;
    for _ in 0..300 {
        run(&mut loaded_world, &mut loaded, 1);
        assert!(!timer_stamped(&loaded), "no platform-init timer on a load");
    }
    assert_eq!(loaded.global_flag(FLAG), Some(0));

    // The map change back into the platform: the same chunks, the arrival sets the flag, and the
    // platform machine runs its init chain (timer, actions, flag cleared) once.
    let mut arrived = ScriptApi::new(&install, platform).unwrap();
    arrived.import_chunks(&chunks).unwrap();
    arrived.platform_entered();
    assert_eq!(arrived.global_flag(FLAG), Some(1), "the arrival sets it");
    let (mut arrived_world, _) = greyfell(&install).unwrap();
    arrived_world.tick = world.tick;
    let mut seen_timer = false;
    for _ in 0..600 {
        run(&mut arrived_world, &mut arrived, 1);
        seen_timer |= timer_stamped(&arrived);
        if arrived.global_flag(FLAG) == Some(0) {
            break;
        }
    }
    assert!(seen_timer, "the init chain stamped its reset timer");
    assert_eq!(
        arrived.global_flag(FLAG),
        Some(0),
        "the platform machine ran its init actions and cleared the flag"
    );
}

/// REVISIT-014 (SCRIPT-01-80): the engine's dump holds no poller answer, so the machines of a
/// platform the player returns to by a map change ask afresh; a user savegame written by this
/// host keeps its answers (the world continues as if it never left, SAVE-01-T31).
#[test]
fn a_map_change_starts_the_pollers_cold_and_a_savegame_load_keeps_their_answers() {
    let (Some(install), Some(_)) = (common::install_root(), common::corpus_root()) else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    let Some((mut world, platform)) = greyfell(&install) else {
        eprintln!("skipped: Greyfell does not build");
        return;
    };
    let mut api = ScriptApi::new(&install, platform).unwrap();
    api.load(&sf_scriptapi::loader::figures_of(&world));
    run(&mut world, &mut api, 700);
    let held = api.cached_answers();
    assert!(held > 0, "the opening's pollers hold answers ({held})");
    let chunks = api.export_chunks().unwrap();

    let mut loaded = ScriptApi::new(&install, platform).unwrap();
    loaded.import_chunks(&chunks).unwrap();
    assert!(
        loaded.cached_answers() > 0,
        "a savegame's load continues with its answers"
    );

    let mut arrived = ScriptApi::new(&install, platform).unwrap();
    arrived.import_chunks(&chunks).unwrap();
    arrived.platform_entered();
    assert_eq!(
        arrived.cached_answers(),
        0,
        "a map change into a visited platform asks every poller afresh"
    );
}

/// SCRIPT-01-83: the engine's dump holds no action that fired and was not yet delivered, so a
/// return by a map change finds none; a savegame written by this host keeps them.
#[test]
fn a_map_change_drops_the_actions_queued_when_the_player_left() {
    let (Some(install), Some(_)) = (common::install_root(), common::corpus_root()) else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    let Some((mut world, platform)) = greyfell(&install) else {
        eprintln!("skipped: Greyfell does not build");
        return;
    };
    let mut api = ScriptApi::new(&install, platform).unwrap();
    api.load(&sf_scriptapi::loader::figures_of(&world));
    // Leave in the middle of the opening: the first tick where an action is on the bus.
    let mut waiting = 0;
    for _ in 0..600 {
        run(&mut world, &mut api, 1);
        waiting = api.pending_actions();
        if waiting > 0 {
            break;
        }
    }
    assert!(waiting > 0, "the opening has an action in flight");
    let chunks = api.export_chunks().unwrap();

    let mut loaded = ScriptApi::new(&install, platform).unwrap();
    loaded.import_chunks(&chunks).unwrap();
    assert_eq!(
        loaded.pending_actions(),
        waiting,
        "a savegame's load keeps the queue"
    );

    let mut arrived = ScriptApi::new(&install, platform).unwrap();
    arrived.import_chunks(&chunks).unwrap();
    arrived.platform_entered();
    assert_eq!(
        arrived.pending_actions(),
        0,
        "a map change returns to a platform with an empty bus"
    );
}
