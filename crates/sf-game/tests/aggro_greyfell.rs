// SPDX-License-Identifier: GPL-3.0-or-later
//! Greyfell as the game builds it, run headless: a monster notices the hero that walks into its
//! view, runs at it and fights (FIG-JOB-T5 sight pass, FIG-JOB-T3 battle check), and gives up
//! and walks home when the hero gets too far from where the fight began.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::path::heuristic;
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, JobId, StarterKit, World};

/// Where T-001's hero stood at the start of Greyfell.
const HERO_START: Cell = Cell::new(62, 173);

fn greyfell() -> Option<(World, u16)> {
    let (grid, install, map) = (
        greyfell_grid()?,
        install_root()?,
        corpus_map("map/campaign/000_Greyfell.map")?,
    );
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = UnitCatalog::from_database(&db);
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.set_battle_rules(BattleRules::from_database(&db));
    world.populate_from_map(&doc, &catalog);
    let mut hero =
        catalog.build_avatar(&AvatarChoice::default(), &StarterKit::default(), HERO_START);
    hero.cell = HERO_START;
    hero.destination = HERO_START;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    Some((world, slot))
}

/// The hostile monster nearest to the hero's start.
fn nearest_enemy(world: &World, hero: u16) -> u16 {
    let rules = world.battle.as_ref().unwrap();
    let me = world.figure(hero).unwrap();
    world
        .figures()
        .filter(|(i, f)| {
            *i != hero
                && !f.is_free()
                && f.owner == 0
                && f.npc_id == 0
                && rules.hostile(f, me, |m| world.master_race(m), |o| world.clan_of(o))
        })
        .min_by_key(|(i, f)| (heuristic(f.cell, me.cell), *i))
        .map(|(i, _)| i)
        .unwrap()
}

/// A walkable cell `distance` steps from `from` toward the hero's start, not taken by anyone.
fn approach_cell(world: &World, from: Cell, distance: u16) -> Cell {
    let occupied = world.occupants(u16::MAX);
    for dy in -(distance as i32)..=distance as i32 {
        for dx in -(distance as i32)..=distance as i32 {
            if dx.abs().max(dy.abs()) != distance as i32 {
                continue;
            }
            let c = Cell::new((from.x as i32 + dx) as u16, (from.y as i32 + dy) as u16);
            let ok = world.grid.cell(c).is_some_and(|s| s.path_bits != 0)
                && world.grid.sector(c) == world.grid.sector(from)
                && !occupied.contains_key(&c);
            if ok {
                return c;
            }
        }
    }
    panic!("no free cell around {from:?}");
}

#[test]
fn a_monster_attacks_the_hero_that_comes_into_range_and_walks_home_when_left() {
    let Some((mut world, hero)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let monster = nearest_enemy(&world, hero);
    let home = world.figure(monster).unwrap().cell;
    println!(
        "monster {monster} (unit {}) at {home:?}",
        world.figure(monster).unwrap().unit_id
    );
    // Far away nothing happens.
    for _ in 0..64 {
        world.step(&mut GridPlanner);
    }
    assert_eq!(
        world.figure(monster).unwrap().job.id,
        JobId::WARRIOR_NOTHING
    );

    // The hero steps up to 2 cells from it (inside the aggression range of 40 % of a vision of
    // 8): within 16 ticks the sight pass engages it and the
    // monster's next idle check sends it at the hero.
    let near = approach_cell(&world, home, 2);
    world.figure_mut(hero).unwrap().cell = near;
    let mut fought_at = None;
    for t in 0..120 {
        world.step(&mut GridPlanner);
        let f = world.figure(monster).unwrap();
        if matches!(f.job.id, JobId::HUNT_TARGET | JobId::HIT_TARGET)
            && f.job.target.kind == 1
            && f.job.target.index == hero
        {
            fought_at = Some(t);
            break;
        }
    }
    let f = world.figure(monster).unwrap();
    let started = fought_at.unwrap_or_else(|| {
        panic!(
            "the monster never went for the hero: job {:?} flags {:x} hate {:?} race {:?} hero at {:?} tick {}",
            f.job,
            f.flags,
            f.hate,
            world.battle.as_ref().unwrap().race(f.race),
            world.figure(hero).unwrap().cell,
            world.tick
        )
    });
    println!("the monster went for the hero after {started} ticks");
    assert!(started < 40, "{started} ticks");
    // It reaches the hero and swings.
    let mut hit = false;
    for _ in 0..200 {
        world.step(&mut GridPlanner);
        if world.figure(monster).unwrap().job.id == JobId::HIT_TARGET {
            hit = true;
            break;
        }
    }
    assert!(hit, "the monster never struck");
    let base = world.figure(monster).unwrap().destination;
    assert_ne!(base, Cell::default(), "the fight marks the base point");

    // The hero runs off: 20 cells away the monster gives chase; once it has followed, the hero
    // stands more than 40 from the base point (within the monster's 35-cell candidate radius),
    // and the monster gives up and walks back.
    let mid = approach_cell(&world, base, 20);
    world.figure_mut(hero).unwrap().cell = mid;
    let mut went_home = false;
    let mut moved_on = false;
    for _ in 0..400 {
        world.step(&mut GridPlanner);
        let f = world.figure(monster).unwrap();
        if f.job.id == JobId::WALK_TO_BASE_POINT {
            went_home = true;
            break;
        }
        if !moved_on && heuristic(f.cell, base) >= 8 {
            let (here, sector) = (f.cell, world.grid.sector(f.cell));
            let occupied = world.occupants(u16::MAX);
            let far = (0..=1023u16)
                .flat_map(|y| (0..=1023u16).map(move |x| Cell::new(x, y)))
                .filter(|c| {
                    let d = heuristic(*c, base);
                    (41..=44).contains(&d)
                        && heuristic(*c, here) <= 30
                        && world.grid.cell(*c).is_some_and(|s| s.path_bits != 0)
                        && world.grid.sector(*c) == sector
                        && !occupied.contains_key(c)
                })
                .min_by_key(|c| heuristic(*c, mid));
            if let Some(far) = far {
                world.figure_mut(hero).unwrap().cell = far;
                moved_on = true;
            }
        }
    }
    assert!(moved_on, "the monster never followed");
    assert!(went_home, "{:?}", world.figure(monster).unwrap().job);
    for _ in 0..600 {
        world.step(&mut GridPlanner);
        if world.figure(monster).unwrap().job.id != JobId::WALK_TO_BASE_POINT {
            break;
        }
    }
    let f = world.figure(monster).unwrap();
    assert_eq!(f.job.id, JobId::WARRIOR_NOTHING);
    assert!(heuristic(f.cell, base) <= 2, "{:?} vs {base:?}", f.cell);
    assert_eq!(
        f.destination,
        Cell::default(),
        "home: the base point is cleared"
    );
}
