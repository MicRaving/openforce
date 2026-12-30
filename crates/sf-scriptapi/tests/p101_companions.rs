// SPDX-License-Identifier: GPL-3.0-or-later
//! Breath of Winter, Mirraw Thur (p101): the companions Lena (npc 5537) and Grim (npc 5536) with
//! the avatar idle at the campaign start. B5's live report (pt-bow2 / pt-bow3 Y4) had Lena run
//! ~60 cells east alone in **job 125** (`ManualWalkToTarget`, FIG-JOB's table) at tick ~6800 while
//! the hero stood at (31,147) - a *player-order* job, not an AI adoption. With the shipped scripts
//! and no order, she stays by the avatar: her script puts her at (37,62) in job 42 and nothing
//! moves her. The bounds that could produce a run like that are the battle check's hate arms -
//! the own table (0x0075E982) and the friend-help pass (0x0075B7CE) - and both now count their 35
//! cells from the figure's base point (COMBAT-01-32, round 4). This test pins the p101 side of it:
//! no script and no AI sends her away; a 60-cell run in this window would have to be an order.
//! Skips when the install or the corpus is absent.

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
fn lena_stays_by_the_idle_avatar_and_takes_no_attack_order_of_her_own() {
    let Some(mut run) = start() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    let start = run.world.figure(run.avatar).unwrap().cell;
    let mut worst = 0;
    for _ in 0..9_000u64 {
        run.world.step(&mut GridPlanner);
        run.api.pump(&mut run.world);
        run.api.take_cutscene_events();
        let hero = run.world.figure(run.avatar).unwrap().cell;
        if let Some(lena) = run.world.find_npc(5537).and_then(|s| run.world.figure(s)) {
            worst = worst.max(dist((lena.cell.x, lena.cell.y), (hero.x, hero.y)));
            // 125 is `ManualWalkToTarget`: only an order (the player's, or the app player's
            // warband step) enters it - no script of p101 does.
            assert_ne!(
                lena.job.id.0,
                125,
                "Lena took a manual attack order at t{} (cell {:?}, target {:?})",
                run.world.tick,
                (lena.cell.x, lena.cell.y),
                lena.job.target
            );
        }
    }
    // She stands 8 cells from the start and never wanders: the 60-cell run of the live report is
    // not a script's or an AI's doing on this platform.
    assert!(
        worst <= 35,
        "Lena left the avatar's 35 cells (worst {worst} cells from {start:?})"
    );
    println!("Lena stayed within {worst} cells of the avatar for 9 000 ticks");
}

/// B5: the hero dies twice and is reborn; Lena (npc 5537) follows again and does not run off.
#[test]
fn lena_stays_with_the_avatar_after_two_rebirths() {
    let Some(mut run) = start() else {
        eprintln!("skipped: install or corpus not found");
        return;
    };
    let step = |run: &mut Run, n: u32| {
        for _ in 0..n {
            run.world.step(&mut GridPlanner);
            run.api.pump(&mut run.world);
            run.api.take_cutscene_events();
        }
    };
    // The campaign's initial bind point: the map's first start cell (CAMPAIGN-01-B3).
    let first = run.world.figure(run.avatar).unwrap().cell;
    run.world.map_start = Some(first);
    step(&mut run, 600);
    for death in 1..=2 {
        let owner = run.world.figure(run.avatar).unwrap().owner;
        run.world.deal_damage(0, run.avatar, u16::MAX);
        step(&mut run, 20);
        assert!(run
            .world
            .figure(run.avatar)
            .unwrap()
            .has_flag(sf_game::figure::figure_flags::DEAD));
        assert!(run.world.request_respawn(owner));
        // The bindstone holds the avatar for at most 1200 ticks (CAMPAIGN-01-16c).
        for _ in 0..1_300 {
            step(&mut run, 1);
            if !run.world.figure(run.avatar).unwrap().has_flag(
                sf_game::figure::figure_flags::DEAD | sf_game::figure::figure_flags::RESERVED_ONLY,
            ) {
                break;
            }
        }
        let hero = run.world.figure(run.avatar).unwrap();
        println!(
            "death {death}: reborn at {:?}, dead {}",
            hero.cell,
            hero.has_flag(sf_game::figure::figure_flags::DEAD)
        );
        let mut worst = 0;
        for t in 0..3_000u32 {
            step(&mut run, 1);
            let hero = run.world.figure(run.avatar).unwrap().cell;
            if let Some(lena) = run.world.find_npc(5537).and_then(|s| run.world.figure(s)) {
                let d = dist((lena.cell.x, lena.cell.y), (hero.x, hero.y));
                worst = worst.max(d);
                if t % 300 == 0 {
                    println!(
                        "  t+{t}: Lena {:?} job {} master {} hero {hero:?} dist {d}",
                        lena.cell, lena.job.id.0, lena.master
                    );
                }
            }
        }
        println!("death {death}: Lena worst distance {worst}");
        assert!(
            worst <= 35,
            "death {death}: Lena ran {worst} cells from the reborn avatar"
        );
    }
}
