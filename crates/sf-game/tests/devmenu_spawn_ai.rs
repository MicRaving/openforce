// SPDX-License-Identifier: GPL-3.0-or-later
//! The dev menu's spawn (`World::spawn_figure` plus `World::assign_ai_clan`) on Greyfell: a
//! hostile figure the tool spawns notices the avatar and fights, and joins a strategy clan like a
//! map placement (OWNER-FINDINGS round 40, J2 item 2). Skips without the install or the corpus.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, JobId, StarterKit, World};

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
    world.units = Some(std::sync::Arc::new(catalog.clone()));
    world.enable_creature_ai();
    let mut hero =
        catalog.build_avatar(&AvatarChoice::default(), &StarterKit::default(), HERO_START);
    hero.cell = HERO_START;
    hero.destination = HERO_START;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    Some((world, slot))
}

/// A hostile unit id from the map's own placements.
fn hostile_unit(world: &World, hero: u16) -> u16 {
    let rules = world.battle.as_ref().unwrap();
    let me = world.figure(hero).unwrap();
    world
        .figures()
        .find(|(_, f)| {
            f.owner == 0
                && f.npc_id == 0
                && f.unit_id != 0
                && rules.hostile(f, me, |m| world.master_race(m), |o| world.clan_of(o))
        })
        .map(|(_, f)| f.unit_id)
        .unwrap()
}

/// A spawned hostile next to the avatar arms the battle check and attacks it.
#[test]
fn a_spawned_enemy_fights_the_avatar() {
    let Some((mut world, hero)) = greyfell() else {
        println!("skip: no install or corpus");
        return;
    };
    let unit = hostile_unit(&world, hero);
    let at = world.spawn_cell(HERO_START, &[]).unwrap();
    let spawned = world.spawn_figure(unit, at, 0).unwrap();
    // The engine's clan rule for a spawn without one (the dev menu calls this).
    let clan = world.assign_ai_clan(spawned).unwrap();
    assert!((1..=27).contains(&clan), "a hostile spawn joins an AI clan");
    assert_eq!(world.figure(spawned).unwrap().clan, clan);
    let mut fought = None;
    for t in 0..300 {
        world.step(&mut GridPlanner);
        let f = world.figure(spawned).unwrap();
        if matches!(f.job.id, JobId::HUNT_TARGET | JobId::HIT_TARGET)
            && f.job.target.kind == 1
            && f.job.target.index == hero
        {
            fought = Some(t);
            break;
        }
    }
    assert!(fought.is_some(), "the spawned enemy never fought");
}

/// A clanless spawn that nobody assigns a clan to (a script spawn's shape: unowned, no npc
/// id, clan byte 0) takes the race arm of the auto clan (0x006CD2B0) at the next strategy
/// pass and gets its clan's goal, as a map placement's does. Before the race arm was
/// modelled it stood without a clan and without goals.
#[test]
fn a_clanless_spawn_takes_the_race_clan_and_its_goal() {
    let Some((mut world, hero)) = greyfell() else {
        println!("skip: no install or corpus");
        return;
    };
    let unit = hostile_unit(&world, hero);
    let at = world.spawn_cell(HERO_START, &[]).unwrap();
    let spawned = world.spawn_figure(unit, at, 0).unwrap();
    let race = world.figure(spawned).unwrap().race;
    for _ in 0..40 {
        world.step(&mut GridPlanner);
        if world.ai.member_of.contains_key(&spawned) {
            break;
        }
    }
    let clan = *world
        .ai
        .member_of
        .get(&spawned)
        .expect("the spawn joined a strategy clan at the pass");
    assert!((1..=27).contains(&clan), "a race clan, not clan 0: {clan}");
    let strategy = &world.ai.clans[&clan];
    assert_eq!(strategy.race, race, "the clan of its race");
    assert!(
        strategy.goal.initialized,
        "its clan's goal was triggered (AI figures take goals)"
    );
}

/// The clan the spawn gets makes the strategy AI take it in like a map placement: after an AI
/// pass it is a member of its clan and has a group activity.
#[test]
fn a_spawned_enemy_joins_the_strategy_ai() {
    let Some((mut world, hero)) = greyfell() else {
        println!("skip: no install or corpus");
        return;
    };
    let unit = hostile_unit(&world, hero);
    let at = world.spawn_cell(HERO_START, &[]).unwrap();
    let spawned = world.spawn_figure(unit, at, 0).unwrap();
    let clan = world.assign_ai_clan(spawned).unwrap();
    // Run to the next strategy pass (tick % 10 == 1).
    for _ in 0..40 {
        world.step(&mut GridPlanner);
        if world.ai.member_of.contains_key(&spawned) {
            break;
        }
    }
    assert_eq!(
        world.ai.member_of.get(&spawned),
        Some(&clan),
        "the spawned enemy joined its clan"
    );
}
