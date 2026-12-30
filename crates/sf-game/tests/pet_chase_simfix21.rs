// SPDX-License-Identifier: GPL-3.0-or-later
//! simfix21 (owner 11-26, polish21 wave 2 (c), SPELL-01-42): a summon takes up its caster's
//! fight on its own - it runs to the enemy the caster fights and strikes it, not only one within
//! its own reach. Headless. Skips without install/corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::figure::figure_flags;
use sf_game::units::UnitCatalog;
use sf_game::{Cell, GridPlanner, World};

const SUMMON_SKELETON: u16 = 31;

fn world() -> Option<World> {
    let (grid, install, map) = (
        greyfell_grid()?,
        install_root()?,
        corpus_map("map/campaign/000_Greyfell.map")?,
    );
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    world.units = Some(units);
    world.set_battle_rules(sf_game::BattleRules::from_database(&db));
    Some(world)
}

fn summon_for(world: &mut World) -> (u16, u16) {
    let units = world.units.clone().unwrap();
    let at = Cell::new(62, 173);
    let mut caster = units.build_figure(1402, at, 1, 0).expect("builds");
    caster.cell = at;
    caster.destination = at;
    caster.owner = 1;
    let slot = world.free_slot().unwrap();
    world.insert(slot, caster);
    world.start_idle(slot);
    world.set_spellbook(slot, vec![SUMMON_SKELETON]);
    world.figure_mut(slot).unwrap().stats.mana.base = 100;
    world
        .try_order_cast(slot, SUMMON_SKELETON, slot)
        .expect("cast");
    let mut planner = GridPlanner;
    let mut pet = None;
    for _ in 0..120 {
        world.step(&mut planner);
        pet = world
            .figures()
            .find(|(s, f)| *s != slot && f.master == slot)
            .map(|(s, _)| s);
        if pet.is_some() {
            break;
        }
    }
    (slot, pet.expect("the summon spawns"))
}

/// A goblin that stands out of the pet's reach: while the caster has no fight the pet stays by
/// the caster (the original gives it no hate to hunt on); once the goblin has hit the caster the
/// pet - which no order reaches - reads its master's hate table, runs there (job 39) and strikes
/// it (job 40). On 421f5eb76 it stayed in its idle job 106.
#[test]
fn a_summon_joins_its_casters_fight() {
    for gap in [5i32, 8] {
        let Some(mut world) = world() else {
            println!("skip: install or corpus absent");
            return;
        };
        let (caster, pet) = summon_for(&mut world);
        let mut planner = GridPlanner;
        // The summon's cast chain ends first.
        for _ in 0..30 {
            world.step(&mut planner);
        }
        let at = world.figure(pet).unwrap().cell;
        // The map's own creatures would be picked first: only the goblin stays.
        let others: Vec<u16> = world
            .figures()
            .filter(|(_, f)| f.owner == 0 && !f.is_free())
            .map(|(s, _)| s)
            .collect();
        for s in others {
            world.figure_mut(s).unwrap().flags |= figure_flags::DEAD;
        }
        // A free cell `gap` away that the pet can walk to (the same sector).
        let cell = [
            (gap, 0),
            (-gap, 0),
            (0, gap),
            (0, -gap),
            (gap, gap),
            (-gap, -gap),
        ]
        .iter()
        .filter_map(|(dx, dy)| {
            let (x, y) = (i32::from(at.x) + dx, i32::from(at.y) + dy);
            let want = Cell::new(u16::try_from(x).ok()?, u16::try_from(y).ok()?);
            let c = world.spawn_cell(want, &[])?;
            (c == want && world.grid.sector(c) == world.grid.sector(at)).then_some(c)
        })
        .next()
        .expect("a walkable cell the right distance off");
        let goblin = world.spawn_figure(783, cell, 0).unwrap();
        // Both stand where they are: the goblin would walk into the pet, and the caster would
        // shoot the goblin down before the pet gets there (the point is the pet's own walk).
        // The caster is frozen from the start too: a shot is a fight, and the hit's tail gives
        // the attacker a tenth of the share in its own hate table (0x006F4A57, COMBAT-01-06
        // step 7), which the pet would follow before this test gives the caster any hate.
        world.figure_mut(goblin).unwrap().flags |= figure_flags::FREEZED;
        world.figure_mut(caster).unwrap().flags |= figure_flags::FREEZED;
        {
            let life = &mut world
                .figure_mut(goblin)
                .expect("the goblin")
                .stats
                .get_mut(sf_game::AttributeId::Life);
            life.base = 600;
            life.used = 0;
        }
        for _ in 0..100 {
            world.step(&mut planner);
            let f = world.figure(pet).unwrap();
            assert_ne!(
                f.job.id,
                sf_game::JobId::HUNT_TARGET,
                "no fight of the caster's: the pet stays"
            );
        }
        // The caster has taken the goblin up (the chase start's own hate, 0x0075A930's tail ->
        // 0x006B6AE0: hate 1, no aggro yet), so no friend pass adopts it (that one needs aggro
        // above 9999): the pet finds it only in its master's hate table (0x0075E982).
        let master = world.figure_mut(caster).unwrap();
        sf_game::combat::add_hate(master, goblin, 1);
        // The caster stays frozen (a shot would kill the goblin before the pet arrives).
        let (mut hunted, mut struck) = (false, false);
        let mut seen = std::collections::BTreeSet::new();
        for _ in 0..300 {
            world.step(&mut planner);
            let f = world.figure(pet).unwrap();
            seen.insert((f.job.id.0, f.job.target.index));
            if f.job.target.kind == 1 && f.job.target.index == goblin {
                hunted |= f.job.id == sf_game::JobId::HUNT_TARGET;
                struck |= f.job.id == sf_game::JobId::HIT_TARGET;
            }
        }
        assert!(
            hunted,
            "the pet ran at the goblin {gap} cells off: {seen:?}"
        );
        assert!(struck, "and struck it: {seen:?}");
    }
}

/// A pet that a monster attacks fights it back even with no fight of its master's (the area scan
/// of 0x0075E491 and the "hunting me" arm of the pick see the attacker).
#[test]
fn a_attacked_pet_answers_its_attacker() {
    let Some(mut world) = world() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (_caster, pet) = summon_for(&mut world);
    let mut planner = GridPlanner;
    for _ in 0..30 {
        world.step(&mut planner);
    }
    let at = world.figure(pet).unwrap().cell;
    let others: Vec<u16> = world
        .figures()
        .filter(|(_, f)| f.owner == 0 && !f.is_free())
        .map(|(s, _)| s)
        .collect();
    for s in others {
        world.figure_mut(s).unwrap().flags |= figure_flags::DEAD;
    }
    let cell = world.spawn_cell(Cell::new(at.x + 2, at.y), &[]).unwrap();
    let _goblin = world.spawn_figure(783, cell, 0).unwrap();
    let mut fought = false;
    for _ in 0..300 {
        world.step(&mut planner);
        let f = world.figure(pet).unwrap();
        fought |= f.job.id == sf_game::JobId::HIT_TARGET;
    }
    assert!(fought, "the pet never struck its attacker");
}

/// The engine never reads a pet's own hate table into its pick (0x0075E982 reads the master's
/// ten slots in its place, COMBAT-01-39 items 2, 6 and 7): a pet whose own table names an
/// attacker out of its reach, with no fight of its master's, does not walk to it.
#[test]
fn a_pets_own_hate_does_not_send_it_after_an_attacker_out_of_reach() {
    let Some(mut world) = world() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (caster, pet) = summon_for(&mut world);
    let mut planner = GridPlanner;
    for _ in 0..30 {
        world.step(&mut planner);
    }
    let at = world.figure(pet).unwrap().cell;
    let others: Vec<u16> = world
        .figures()
        .filter(|(_, f)| f.owner == 0 && !f.is_free())
        .map(|(s, _)| s)
        .collect();
    for s in others {
        world.figure_mut(s).unwrap().flags |= figure_flags::DEAD;
    }
    world.figure_mut(caster).unwrap().flags |= figure_flags::FREEZED;
    let want = Cell::new(at.x + 8, at.y);
    let cell = world.spawn_cell(want, &[]).unwrap();
    let goblin = world.spawn_figure(783, cell, 0).unwrap();
    world.figure_mut(goblin).unwrap().flags |= figure_flags::FREEZED;
    {
        let f = world.figure_mut(pet).unwrap();
        f.flags |= figure_flags::AGGROED;
        sf_game::combat::add_hate(f, goblin, 10_000);
    }
    for _ in 0..200 {
        world.step(&mut planner);
        let f = world.figure(pet).unwrap();
        assert_ne!(
            f.job.id,
            sf_game::JobId::HUNT_TARGET,
            "the pet's own table ranks nothing"
        );
    }
}
