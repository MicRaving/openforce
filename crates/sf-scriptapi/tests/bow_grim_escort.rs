// SPDX-License-Identifier: GPL-3.0-or-later
//! Breath of Winter, Mirraw Thur (p101): after the opening scene Grim (npc 5536) runs ahead to
//! (31,135) (`n5536.lua`, "Goto bis zum zweiten Gegner", `P101GrimLäuftVoraus`, `GotoContinuous`)
//! while the avatar stays near the start, and then follows the avatar (SCRIPT-01-B1). The goblins
//! on the road make him stand down on the way; the original's order cancel (0x006FA3CE) has emptied
//! his base point, so there is no post to walk back to. Skips when the install or the corpus is
//! absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::{GridPlanner, World};
use sf_scriptapi::ScriptApi;

struct Run {
    world: World,
    api: ScriptApi,
    avatar: u16,
}

fn start() -> Option<Run> {
    let install = common::install_root()?;
    let map = common::corpus_map("map/campaign2/P101_Mirraw_Thur.map")?;
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = sf_game::MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    let mut world = World::new(grid, common::job_table(&install));
    world.set_battle_rules(common::battle_rules(&install)?);
    world.platform = 101;
    world.place_campaign_objects(&doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.populate_from_map(&doc, &units);
    let at = sf_game::campaign_start_cell(&doc, world.grid.size())?;
    let mut hero = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        at,
    );
    hero.cell = at;
    hero.destination = at;
    let avatar = world.free_slot()?;
    world.insert(avatar, hero);
    world.start_idle(avatar);
    world.units = Some(units);
    let mut api = ScriptApi::new(&install, 101).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    Some(Run { world, api, avatar })
}

fn dist(a: (u16, u16), b: (u16, u16)) -> i32 {
    (i32::from(a.0) - i32::from(b.0))
        .abs()
        .max((i32::from(a.1) - i32::from(b.1)).abs())
}

#[test]
fn grim_runs_ahead_to_the_second_enemy_and_then_follows_the_avatar() {
    let Some(mut run) = start() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    let mut arrived_at = None;
    let mut master_after = None;
    let mut deepest = false;
    for _ in 0..4500u64 {
        run.world.step(&mut GridPlanner);
        run.api.pump(&mut run.world);
        run.api.take_cutscene_events();
        let grim = run
            .world
            .find_npc(5536)
            .and_then(|s| run.world.figure(s))
            .map(|f| ((f.cell.x, f.cell.y), f.master));
        if let Some((cell, _)) = grim {
            // Once on the road south he never turns back towards his start (38,68): the order's
            // cancel emptied his base point.
            if cell.1 >= 110 {
                deepest = true;
            }
            assert!(
                !(deepest && cell.1 < 100),
                "Grim walked back towards the start at tick {}: {cell:?}",
                run.world.tick
            );
        }
        if let Some((cell, master)) = grim {
            if arrived_at.is_none() && dist(cell, (31, 135)) <= 7 {
                arrived_at = Some(run.world.tick);
            }
            if arrived_at.is_some() && master_after.is_none() && master == run.avatar {
                master_after = Some(run.world.tick);
            }
        }
    }
    assert!(
        arrived_at.is_some(),
        "Grim never came within 7 cells of (31,135)"
    );
    assert!(
        master_after.is_some(),
        "Grim did not follow the avatar after arriving"
    );
}

/// F7/F10: after the avatar's death and rebirth both companions follow him again (`n5536.lua` and
/// `n5537.lua`: `Umspawn` with `Follow{Target = 0}` while the rebirth-follow flags are set).
#[test]
fn both_companions_follow_the_avatar_after_its_rebirth() {
    let Some(mut run) = start() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    // The rebirth point lies far from the start (the playtest: (34,431) from (38,68)).
    run.world.map_start = Some(sf_game::Cell::new(34, 431));
    for _ in 0..900u64 {
        run.world.step(&mut GridPlanner);
        run.api.pump(&mut run.world);
        run.api.take_cutscene_events();
    }
    // The player dies where the road leads; the screen is closed at once.
    let avatar = run.avatar;
    run.world.deal_damage(0, avatar, 0x7FFF);
    for _ in 0..40 {
        run.world.step(&mut GridPlanner);
        run.api.pump(&mut run.world);
    }
    assert!(run.world.request_respawn(1));
    for _ in 0..1500u64 {
        run.world.step(&mut GridPlanner);
        run.api.pump(&mut run.world);
        run.api.take_cutscene_events();
    }
    // The avatar walks on along the road (in his sector); the companions have to keep up.
    let here = run.world.figure(avatar).map(|f| f.cell).unwrap();
    run.world
        .order_walk(avatar, sf_game::Cell::new(here.x + 14, here.y), false);
    // The companions fight what is near the rebirth point, and when it is over they keep by him.
    for _ in 0..1800u64 {
        // The avatar of this test is a level-one hero walking into the road's wolves: with the
        // traced condition timing the companions arrive a few ticks after it and the fight kills
        // it, which ends the follow (the master is gone with the figure). The test is about the
        // companions' rebirth follow, so the avatar is kept at full life.
        if let Some(f) = run.world.figure_mut(avatar) {
            f.stats.life.used = 0;
        }
        run.world.step(&mut GridPlanner);
        run.api.pump(&mut run.world);
        run.api.take_cutscene_events();
    }
    let me = run
        .world
        .figure(avatar)
        .map(|f| (f.cell.x, f.cell.y))
        .unwrap();
    for (npc, name) in [(5537u32, "Lena"), (5536, "Grim")] {
        let f = run
            .world
            .find_npc(npc)
            .and_then(|s| run.world.figure(s))
            .unwrap_or_else(|| panic!("{name} is gone"));
        assert_eq!(f.master, avatar, "{name} lost his master");
        assert!(
            dist((f.cell.x, f.cell.y), me) <= 8,
            "{name} did not keep up with the avatar: {:?} (job {}) against {me:?}",
            f.cell,
            f.job.id.0
        );
    }
}
