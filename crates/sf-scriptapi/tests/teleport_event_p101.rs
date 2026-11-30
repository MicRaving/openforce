// SPDX-License-Identifier: GPL-3.0-or-later
//! Breath of Winter, Mirraw Thur (p101): event 0x33 (`AvatarLocalTeleport`) is raised by the
//! bind-point teleport command and by nothing else (SCRIPT-02-23). The companions' `Umspawn`
//! chains wait on it (`script/p101/n5536.lua`, `n5537.lua`: "Umspawn, wenn Spieler tot /
//! Kartenwechsel / Bindstonereise mit Follow auf Avatar"; 26 shipped scripts in all), so a jump
//! the scripts never reported must not respawn them - only the travel command's answer does.
//! Skips when the install or the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::{Cell, GridPlanner, World};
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

fn dist(a: Cell, b: Cell) -> i32 {
    (i32::from(a.x) - i32::from(b.x))
        .abs()
        .max((i32::from(a.y) - i32::from(b.y)).abs())
}

#[test]
fn only_the_travel_command_respawns_a_companion_on_the_avatar() {
    let Some(mut run) = start() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    for _ in 0..40u64 {
        run.world.step(&mut GridPlanner);
        run.api.pump(&mut run.world);
    }
    let grim = run
        .world
        .find_npc(5536)
        .expect("Grim (npc 5536) is placed on p101");
    let before = run.world.figure(grim).unwrap().cell;
    // A jump the scripts never reported: the avatar is put 100 cells away by hand (a script
    // `AvatarTeleport{}`, a respawn or a long step reach the same state; none of them raises the
    // event, 0x007580B0 sends nothing). The old >2-cell guess called `avatar_teleported()` here.
    let far = Cell::new(
        before.x.saturating_add(60).min(500),
        before.y.saturating_add(60).min(500),
    );
    run.world.figure_mut(run.avatar).unwrap().cell = far;
    for _ in 0..120u64 {
        run.world.step(&mut GridPlanner);
        run.api.pump(&mut run.world);
    }
    let after_jump = run.world.figure(grim).unwrap().cell;
    assert!(
        dist(after_jump, far) > 20,
        "Grim must not be respawned on the avatar by a jump no script reported \
         (before {before:?}, now {after_jump:?}, avatar {far:?})"
    );
    // The travel command's answer: the companions' `Umspawn` fires and Grim appears on the avatar.
    run.api.avatar_teleported();
    for _ in 0..120u64 {
        run.world.step(&mut GridPlanner);
        run.api.pump(&mut run.world);
        if let Some(g) = run.world.find_npc(5536) {
            if dist(run.world.figure(g).unwrap().cell, far) <= 8 {
                return;
            }
        }
    }
    panic!("the travel event did not bring Grim to the avatar ({far:?})");
}
