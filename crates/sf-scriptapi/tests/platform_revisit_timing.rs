// SPDX-License-Identifier: GPL-3.0-or-later
//! SCRIPT-02-34 (the GDS-L revisit arrivals): the platform machine's init chain after a map change
//! takes the original's 22 ticks (`GdsStateSystem.lua:154-185`: the flag is seen, the reset timer
//! stamped, `IsGlobalTimeElapsed{2 s}` leaves the deferred state and the init actions clear the
//! flag). The original (records 20983.., a savegame loaded at tick 60706, then a map change to
//! platform 63 at +1645): timer stamp +1647, flag cleared and `DeferredPlatformInit` left at +1667.
//! A savegame load itself starts no chain (nothing happens for the first 1645 ticks).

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
fn the_init_chain_after_a_map_change_takes_twenty_two_ticks_like_the_original() {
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
    for _ in 0..4000 {
        run(&mut world, &mut api, 1);
        if api
            .take_cutscene_events()
            .iter()
            .any(|e| matches!(e, CutsceneEvent::End { .. }))
        {
            break;
        }
    }
    run(&mut world, &mut api, 300);
    let chunks = api.export_chunks().unwrap();
    let mut arrived = ScriptApi::new(&install, platform).unwrap();
    arrived.import_chunks(&chunks).unwrap();
    arrived.platform_entered();
    let (mut arrived_world, _) = greyfell(&install).unwrap();
    arrived_world.tick = world.tick;
    let (mut stamp, mut clear) = (None, None);
    for t in 1..=200u32 {
        run(&mut arrived_world, &mut arrived, 1);
        if stamp.is_none() && timer_stamped(&arrived) {
            stamp = Some(t);
        }
        if clear.is_none() && arrived.global_flag(FLAG) == Some(0) {
            clear = Some(t);
            break;
        }
    }
    let (stamp, clear) = (
        stamp.expect("the timer was stamped"),
        clear.expect("cleared"),
    );
    println!("stamp at +{stamp}, flag cleared at +{clear} after the arrival");
    // The original: the stamp 2 ticks after the flag, the exit 20 after the stamp.
    assert!((1..=6).contains(&stamp), "stamp at +{stamp}");
    assert!(
        (18..=26).contains(&(clear - stamp)),
        "{} ticks from the stamp to the exit (the original's 20)",
        clear - stamp
    );
}
