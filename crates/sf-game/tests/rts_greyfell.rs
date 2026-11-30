// SPDX-License-Identifier: GPL-3.0-or-later
//! Greyfell's RTS start, headless (RTS-01): the hero claims the human monument at (194, 293),
//! the monument makes workers, the workers cut trees and crush stones into the player's goods,
//! and a woodcutter's hut is placed, built and staffed. Prints the goods over time.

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
use sf_game::rts::{good, ProductionItem, QueueError, Resource, RtsCatalog, RtsState};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, StarterKit, World};

/// Where T-001's hero stood when the monument was claimed (tick 6502).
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
fn the_hero_claims_the_monument_and_the_workers_gather_and_build() {
    let Some((mut world, _hero)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let monument = world.rts.monument_at(MONUMENT).expect("the human monument");
    let m = &world.rts.monuments[&monument];
    println!(
        "monument {monument} kind {:#x} capacity {}",
        m.kind, m.capacity
    );
    world.claim_monument(1, monument).expect("claim");
    let exit = world.rts.monuments[&monument].exit;
    assert_eq!(
        exit,
        Some(Cell::new(188, 287)),
        "T-001: workers walk out to (188, 287)"
    );

    // Seven workers queued in one go, as in T-001 (ticks 6514..6523; the engine's step counter
    // is the trace tick there, and the rune power regains on its multiples of 60).
    world.tick = 6514;
    let mut workers = Vec::new();
    for _ in 0..7 {
        match world.queue_production(1, monument, ProductionItem::Worker) {
            Ok(w) => workers.push(w),
            Err(e) => println!("queue refused: {e:?}"),
        }
    }
    assert!(!workers.is_empty());
    let start = world.tick;
    let mut out_at = Vec::new();
    for _ in 0..300 {
        run(&mut world, 1);
        for e in world.rts.take_events() {
            if let sf_game::rts::RtsEvent::Produced { .. } = e {
                out_at.push(world.tick - start);
            }
        }
    }
    println!("workers out after ticks {out_at:?}");
    assert_eq!(
        out_at.first().copied(),
        Some(30),
        "the first worker 30 ticks after the click"
    );
    let gaps: Vec<u64> = out_at.windows(2).map(|w| w[1] - w[0]).collect();
    println!("gaps {gaps:?}");
    // T-001: 6543, 6573, 6605, 6638, 6672, 6708, 6745.
    assert_eq!(gaps, vec![30, 32, 33, 34, 36, 37]);
    // Each released worker walks to its own standing place by the exit (0x0074EAE0, strict):
    // the idle workers never share a cell [trace T-001: (188, 287), (188, 288), (187, 287), ...].
    run(&mut world, 60);
    let cells: Vec<Cell> = workers
        .iter()
        .filter_map(|w| world.figure(*w).map(|f| f.cell))
        .collect();
    println!("worker cells {cells:?}");
    let mut unique = cells.clone();
    unique.sort_by_key(|c| (c.x, c.y));
    unique.dedup();
    assert_eq!(
        unique.len(),
        cells.len(),
        "no two workers stand on one cell"
    );

    // Half to the trees, half to the stones nearest the monument.
    let nearest = |world: &World, kind: Resource| {
        world
            .rts
            .objects
            .resources
            .iter()
            .filter(|(_, o)| Resource::of_type(o.kind) == Some(kind))
            .min_by_key(|(_, o)| sf_game::buildings::engine_distance(o.cell, MONUMENT))
            .map(|(i, _)| *i)
    };
    let tree = nearest(&world, Resource::Tree).unwrap();
    let stone = nearest(&world, Resource::Stone).unwrap();
    for id in [tree, stone] {
        println!("object {id}: {:?}", world.rts.objects.resources[&id]);
    }
    for (k, w) in workers.iter().enumerate() {
        let object = if k % 2 == 0 { tree } else { stone };
        assert!(world.order_gather(*w, object), "worker {w} takes the order");
    }
    let mut minute = 0;
    while minute < 10 {
        run(&mut world, 600);
        minute += 1;
        let s = world.rts.stocks.get(1);
        println!(
            "minute {minute}: wood {} stone {}",
            s.amount(0, good::WOOD),
            s.amount(0, good::STONE)
        );
    }
    let s = world.rts.stocks.get(1);
    assert!(s.amount(0, good::WOOD) >= 40, "enough wood for a hut");
    assert!(
        s.amount(0, good::STONE) >= 10,
        "the stone gatherers deliver"
    );

    // A woodcutter's hut (type 4) by the monument, built by the gatherers.
    let mut placed = None;
    'find: for dy in 0..20u16 {
        for dx in 0..20u16 {
            let at = Cell::new(200 + dx, 272 + dy);
            if world.site_free(4, at, 0) {
                placed = Some(world.place_building(1, 4, at, 0, &workers).expect("place"));
                break 'find;
            }
        }
    }
    let hut = placed.expect("a free site");
    let rec = &world.rts.records[&hut];
    println!("hut {hut} at {:?}, work {}", rec.cell, rec.build_max);
    assert_eq!(rec.build_max, 80, "twice its cost of 40 wood");
    let mut ticks = 0;
    while !world.rts.records[&hut].is_complete() && ticks < 6000 {
        run(&mut world, 10);
        ticks += 10;
    }
    let rec = &world.rts.records[&hut];
    println!(
        "hut complete after {ticks} ticks: life {}/{} workers {}",
        rec.health, rec.life_max, rec.workers
    );
    assert!(rec.is_complete());
    assert_eq!(rec.health, rec.life_max + 1);
    assert!(rec.workers > 0, "builders stay to work at the hut");
    run(&mut world, 1200);
    let s = world.rts.stocks.get(1);
    println!("two minutes later: wood {}", s.amount(0, good::WOOD));
}

#[test]
fn the_monument_trains_a_recruit_for_its_iron() {
    let Some((mut world, _hero)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let monument = world.rts.monument_at(MONUMENT).unwrap();
    world.claim_monument(1, monument).unwrap();
    // Unit 543 (Human Recruit) costs 50 iron (chunk 2028) and needs no building (2001).
    let def = world.rts.catalog.as_ref().unwrap().army[&543].clone();
    println!("recruit: cost {:?}, needs {:?}", def.cost, def.requires);
    assert_eq!(def.cost, vec![(good::IRON, 50)]);
    // Iron needs a worker at a forge (0x00702310): none, no recruit.
    assert_eq!(
        world.queue_production(1, monument, ProductionItem::Unit(543)),
        Err(QueueError::NoProducer)
    );
    // One production worker (as at the human forge, type 75), but no iron yet.
    world.rts.production_workers.insert((1, 1, 0), 1);
    assert_eq!(
        world.queue_production(1, monument, ProductionItem::Unit(543)),
        Err(QueueError::CannotAfford)
    );
    // With iron it is paid at the click (0x00702B3F) and walks out after the creature's 30
    // ticks plus 10 per 10 iron for one producer.
    world.rts.stocks.get_mut(1).add(0, good::IRON, 60);
    let slot = world
        .queue_production(1, monument, ProductionItem::Unit(543))
        .unwrap();
    assert_eq!(world.rts.stocks.get(1).amount(0, good::IRON), 10);
    run(&mut world, 1);
    let mut out = None;
    for t in 0..2000 {
        run(&mut world, 1);
        if world
            .figure(slot)
            .is_some_and(|f| !f.has_flag(sf_game::figure::figure_flags::RESERVED_ONLY))
        {
            out = Some(t);
            break;
        }
    }
    let f = world.figure(slot).unwrap();
    println!(
        "recruit out after {out:?} ticks: unit {} level {} life {}",
        f.unit_id,
        f.level,
        f.stats.life.max()
    );
    assert_eq!(
        out,
        Some(79 - 1),
        "30 + 50 ticks, the click's tick counting"
    );
    assert_eq!((f.unit_id, f.owner, f.level), (543, 1, 1));
}
