// SPDX-License-Identifier: GPL-3.0-or-later
//! march46 (owner 2026-12-09): "Hero/avatar auto-attack interrupts direct march orders." A plain
//! move order is the walk job with walking mode 1, which carries no battle-check flag, so the
//! figure does not fight on the way (INPUT-01-03, FIG-JOB-05, `docs/spec/INPUT-01.md`); only
//! once it is idle again does the idle check answer an enemy. This runs the real map (Mirraw
//! Thur, the hostile camp of `attack_far_g1`) with the avatar and a hero walking right past
//! hostiles, in every auto-attack setting. Corpus test: skips without the install or the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, install_root, job_table};
use sf_game::figure::figure_flags;
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, JobId, MapGrid, StarterKit, World};

const START: Cell = Cell::new(34, 154);
const GOAL: Cell = Cell::new(64, 152);

fn mirraw(kind: u8, mode: u8) -> Option<(World, u16)> {
    let (install, map) = (
        install_root()?,
        corpus_map("map/campaign2/P101_Mirraw_Thur.map")?,
    );
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.set_battle_rules(BattleRules::from_database(&db));
    world.units = Some(catalog.clone());
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    world.populate_from_map(&doc, &catalog);
    world.set_auto_attack(mode, mode);
    world.set_avatar_chase(mode >= 1);
    let mut hero = catalog.build_avatar(&AvatarChoice::default(), &StarterKit::default(), START);
    hero.cell = START;
    hero.destination = START;
    hero.owner = 1;
    hero.job.task = kind;
    // The question is whether the walk is left for a fight, not whether a first-level figure
    // survives a camp of seven: it is given the life to arrive.
    hero.stats.life.base = 30_000;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    Some((world, slot))
}

fn walk_past_the_camp(kind: u8, mode: u8) {
    let Some((mut world, me)) = mirraw(kind, mode) else {
        eprintln!("skipped: install or corpus absent");
        return;
    };
    world.order_walk_near(me, GOAL, true);
    let mut seen = Vec::new();
    for tick in 0..6000 {
        world.step(&mut GridPlanner);
        let f = world.figure(me).unwrap();
        if matches!(
            f.job.id,
            JobId::HIT_TARGET | JobId::HUNT_TARGET | JobId::HIT_TARGET_RANGE2
        ) {
            seen.push((tick, f.cell, f.job.id.0, f.job.target.index));
            break;
        }
        // Arrived: on the goal, or idle beside it while someone else stands on it.
        let beside = f.cell.x.abs_diff(GOAL.x) <= 1 && f.cell.y.abs_diff(GOAL.y) <= 1;
        let taken = world
            .figures()
            .any(|(i, g)| i != me && g.cell == GOAL && !g.has_flag(figure_flags::DEAD));
        if f.cell == GOAL || (f.job.id == JobId::WARRIOR_NOTHING && beside && taken) {
            return;
        }
        if f.job.id != JobId::GOTO && tick > 5 {
            seen.push((tick, f.cell, f.job.id.0, 0));
            break;
        }
    }
    assert!(
        seen.is_empty(),
        "kind {kind} mode {mode}: the walk was left before it ended: {seen:?}"
    );
}

#[test]
fn the_avatar_walks_past_hostiles_in_every_auto_attack_setting() {
    for mode in 0..=2 {
        walk_past_the_camp(sf_game::figure::KIND_AVATAR, mode);
    }
}

#[test]
fn a_hero_walks_past_hostiles_in_every_auto_attack_setting() {
    for mode in 0..=2 {
        walk_past_the_camp(sf_game::heroes::KIND_HERO, mode);
    }
}
