// SPDX-License-Identifier: GPL-3.0-or-later
//! The crossbow tower's garrison shooter (RTS-01-13, COMBAT-01-14): a completed tower creates
//! exactly one shooter figure (unit 833, flag `TOWER`, job 142) and takes no worker crew; the
//! shooter is not part of the player's worker population. Needs the install and `000_Greyfell.map`
//! (`SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS`); skips when either is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{greyfell_grid, install_root, job_table};
use sf_game::figure::figure_flags;
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::workers::jobs;
use sf_game::rts::{RtsCatalog, RtsState};
use sf_game::units::UnitCatalog;
use sf_game::{BattleRules, Cell, Figure, GridPlanner, World};

/// The unit the crossbow tower (kind 13) puts on its top (0x006D8DE0 case 0x0D).
const TOWER_SHOOTER: u16 = 833;

fn greyfell() -> Option<(World, u16)> {
    let (grid, install, map) = (
        greyfell_grid()?,
        install_root()?,
        common::corpus_map("map/campaign/000_Greyfell.map")?,
    );
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.set_battle_rules(BattleRules::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    world.rts = RtsState::from_map(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(Arc::new(FootprintCatalog::from_database(&db))),
        60,
    );
    let mut hero = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        Cell::new(193, 285),
    );
    hero.cell = Cell::new(193, 285);
    hero.destination = Cell::new(193, 285);
    hero.owner = 1;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    Some((world, slot))
}

fn afford(world: &mut World) {
    let side = sf_game::rts::goods::side_of_race(1);
    let stock = world.rts.stocks.get_mut(1);
    for g in 0..8u8 {
        stock.add(side, g, 100_000);
    }
}

/// A plain worker of the player's race (task 2) at `cell`.
fn worker(world: &mut World, cell: Cell) -> u16 {
    let mut f = Figure {
        owner: 1,
        race: 1,
        cell,
        ..Figure::default()
    };
    f.job.task = sf_game::rts::task::WORKER;
    f.job.id = sf_game::job::JobId::NOTHING;
    let slot = world.free_slot().unwrap();
    world.insert(slot, f);
    slot
}

#[test]
fn a_completed_crossbow_tower_adds_exactly_its_shooter() {
    let Some((mut world, _hero)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    afford(&mut world);
    let worker = worker(&mut world, Cell::new(176, 282));
    let workers_before = world.worker_count(1, 1);
    assert_eq!(workers_before, 1, "the one plain worker");

    let tower = world
        .place_building(1, 13, Cell::new(180, 286), 0, &[])
        .unwrap();
    world.complete_building(tower);

    // Exactly one new figure, the tower's shooter: unit 833, the TOWER flag, job 142, task 28,
    // assigned to the building (0x006D9290).
    let shooters: Vec<u16> = world
        .figures()
        .filter(|(_, f)| f.unit_id == TOWER_SHOOTER)
        .map(|(i, _)| i)
        .collect();
    assert_eq!(shooters.len(), 1, "one shooter, not a worker and a soldier");
    let shooter = world.figure(shooters[0]).unwrap();
    assert_eq!(shooter.job.id, jobs::WAR_TOWER_IDLE);
    assert_eq!(shooter.job.task, sf_game::rts::task::WAR_TOWER);
    assert_ne!(shooter.flags & figure_flags::TOWER, 0, "flag 0x20000");
    assert_eq!(shooter.building, tower);
    assert_eq!(shooter.owner, 1);

    // The tower takes no worker as its crew (workplace(13) is none).
    assert_eq!(world.rts.records[&tower].workers, 0);

    // The shooter is the building's, not a unit of the player's population: the worker count is
    // unchanged (its creation path skips 0x00727F20, the counter's own step).
    assert_eq!(
        world.worker_count(1, 1),
        workers_before,
        "a tower does not spend a worker slot"
    );
    assert_eq!(world.army_count(1, 0), 0, "and it is not an army figure");
    assert!(world.is_worker(worker), "the plain worker still counts");

    // Stepping does not spawn a second shooter.
    let mut planner = GridPlanner;
    for _ in 0..200 {
        world.step(&mut planner);
    }
    let n = world
        .figures()
        .filter(|(_, f)| f.unit_id == TOWER_SHOOTER)
        .count();
    assert_eq!(n, 1, "still one shooter after 200 ticks");
}
