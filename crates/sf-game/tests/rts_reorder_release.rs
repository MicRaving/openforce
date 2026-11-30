// SPDX-License-Identifier: GPL-3.0-or-later
//! A gatherer that is re-ordered gives its chosen deposit back (RTS-01-06, reserve-r42).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::{ProductionItem, Resource, RtsCatalog, RtsState};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, StarterKit, World};

const CLAIM_SPOT: Cell = Cell::new(193, 285);
const MONUMENT: Cell = Cell::new(194, 293);

fn greyfell() -> Option<(World, u16)> {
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
    world.rts = RtsState::from_map(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(Arc::new(FootprintCatalog::from_database(&db))),
        60,
    );
    let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), CLAIM_SPOT);
    hero.cell = CLAIM_SPOT;
    hero.destination = CLAIM_SPOT;
    hero.owner = 1;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    Some((world, slot))
}

fn run(world: &mut World, ticks: u64) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
    }
}

#[test]
fn a_re_ordered_gatherer_gives_its_deposit_back() {
    let Some((mut world, _hero)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let monument = world.rts.monument_at(MONUMENT).expect("the human monument");
    world.claim_monument(1, monument).expect("claim");
    world.tick = 6514;
    let worker = world
        .queue_production(1, monument, ProductionItem::Worker)
        .expect("a worker is queued");
    run(&mut world, 150);
    let tree = world
        .rts
        .objects
        .resources
        .iter()
        .filter(|(_, o)| Resource::of_type(o.kind) == Some(Resource::Tree))
        .min_by_key(|(_, o)| sf_game::buildings::engine_distance(o.cell, MONUMENT))
        .map(|(i, _)| *i)
        .unwrap();

    assert!(world.order_gather(worker, tree));
    run(&mut world, 5);
    assert!(
        world.rts.reserved.contains(&tree),
        "the worker chose the tree"
    );

    // Walking is a new order: the job changes and the tree is choosable again.
    world.order_walk(worker, Cell::new(188, 290), false);
    run(&mut world, 5);
    assert!(
        !world.rts.reserved.contains(&tree),
        "a re-ordered gatherer leaves its deposit"
    );
}
