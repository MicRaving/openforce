// SPDX-License-Identifier: GPL-3.0-or-later
//! r70 followjob: a figure ordered to follow its master from far away (28 cells) walks back to
//! it (0x006FBBA0 sets the master and the FOLLOW flag; the idle turn 0x006DF040 starts the walk
//! to the master). Skips without the install and the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, StarterKit, World};

const START: Cell = Cell::new(193, 285);

fn run(world: &mut World, ticks: u64) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
    }
}

fn setup() -> Option<(World, u16, Arc<UnitCatalog>)> {
    let (grid, install, map) = (
        greyfell_grid()?,
        install_root()?,
        corpus_map("map/campaign/000_Greyfell.map")?,
    );
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.set_battle_rules(BattleRules::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), START);
    hero.cell = START;
    hero.destination = START;
    hero.owner = 1;
    hero.job.task = sf_game::figure::KIND_AVATAR;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    Some((world, slot, units))
}

/// A follow order ends the order in force (0x006FBBA0 -> 0x006FA3CE): a figure walking away
/// to a far spot turns round to its master instead of finishing that walk first.
#[test]
fn a_follow_order_cancels_the_walk_in_force() {
    let Some((mut world, avatar, units)) = setup() else {
        println!("skip: install or corpus absent");
        return;
    };
    let f = follower_near(&mut world, &units, avatar, Cell::new(START.x + 2, START.y));
    let far = world.stand_near(avatar, Cell::new(START.x + 28, START.y));
    world.order_walk(f, far, true);
    run(&mut world, 60);
    let walking = world.figure(f).unwrap().cell;
    assert!(dist(walking, START) > 8, "it walks away, at {walking:?}");
    let before = dist(walking, START);
    world.set_follow(f, Some(avatar));
    run(&mut world, 60);
    let turned = world.figure(f).unwrap().cell;
    assert!(
        dist(turned, START) < before,
        "it turned round at once: {before} -> {turned:?}"
    );
    run(&mut world, 900);
    let now = world.figure(f).unwrap().cell;
    assert!(
        dist(now, START) <= 10,
        "the follower came back to its master (now {now:?}, walk target {far:?})"
    );
}

fn dist(a: Cell, b: Cell) -> i32 {
    i32::from(a.x.abs_diff(b.x).max(a.y.abs_diff(b.y)))
}

/// A follower of the avatar's own side for the walk-back tests. Unit 750 is a wild predator
/// (race 109), and the follow validity test (0x006F9215, SCRIPT-01-101) refuses an
/// order given to a figure hostile to its target, as the original does. These tests measure the
/// walk home, not the test, so the follower takes the avatar's own race - what a map unit of the
/// player's side carries, and what makes the pair friendly at 0x006FE953.
fn follower_near(world: &mut World, units: &Arc<UnitCatalog>, avatar: u16, cell: Cell) -> u16 {
    let spot = world.stand_near(avatar, cell);
    let f = world
        .spawn_unit(units, 750, spot, 0, 0)
        .expect("a follower");
    let mine = world.figure(avatar).map(|a| a.race);
    if let Some(x) = world.figure_mut(f) {
        x.owner = 1;
        if let Some(race) = mine {
            x.race = race;
        }
    }
    world.start_idle(f);
    f
}

#[test]
fn a_far_follow_order_walks_back_to_the_master() {
    let Some((mut world, avatar, units)) = setup() else {
        println!("skip: install or corpus absent");
        return;
    };
    for (dx, dy) in [(0i32, -28i32), (-28, 0), (28, 0), (20, -20)] {
        let at = Cell::new(
            (i32::from(START.x) + dx) as u16,
            (i32::from(START.y) + dy) as u16,
        );
        let spot = world.stand_near(avatar, at);
        let f = follower_near(&mut world, &units, avatar, at);
        world.set_follow(f, Some(avatar));
        let mut jobs = Vec::new();
        for _ in 0..1800 {
            run(&mut world, 1);
            let j = world.figure(f).map(|x| x.job.id.0);
            if jobs.last() != j.as_ref() {
                jobs.extend(j);
            }
        }
        let fc = world.figure(f).unwrap().cell;
        let d = dist(fc, START);
        println!(
            "from {spot:?} d0 {}: now {fc:?} d {d} jobs {jobs:?} master {}",
            dist(spot, START),
            world.figure(f).unwrap().master
        );
        assert!(
            d <= 10,
            "the follower came back (from {spot:?}, now {fc:?}, jobs {jobs:?})"
        );
    }
}
