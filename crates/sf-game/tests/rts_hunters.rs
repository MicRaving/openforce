// SPDX-License-Identifier: GPL-3.0-or-later
//! The hunters of a hunting lodge on Greyfell (RTS-01-19), headless: five workers employed at a
//! human hunting lodge (type 9) shoot the deer east of the monument, cut up the corpses and
//! deliver the meat as food. T-001's lodge (building 15, its door at (195, 270)) had five
//! hunters from tick 9383..9421 and 20 food deliveries (200 food) by tick 11484; the chain's
//! timings are the handlers' (FIG-JOB-13): shots 17 ticks apart, the cut 7 x 35 = 245 ticks.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;
use std::sync::Arc;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::{good, ProductionItem, RtsCatalog, RtsEvent, RtsState};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, StarterKit, World};

const MONUMENT: Cell = Cell::new(194, 293);

fn greyfell() -> Option<World> {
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
    let at = Cell::new(193, 285);
    let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), at);
    hero.cell = at;
    hero.destination = at;
    hero.owner = 1;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    Some(world)
}

fn run(world: &mut World, ticks: u64) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
    }
}

#[test]
fn the_hunting_lodge_brings_in_food() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let catalog = world.rts.catalog.clone().unwrap();
    // The deer of Greyfell are prey (2022 Flags bit 2) and carry 10 (young, unit 353) and 50
    // (old, 354) meat (2024 `MeatAmount`) [trace T-001: one load from a young deer, five from
    // an old one].
    assert_eq!(catalog.meat.get(&353), Some(&10));
    assert_eq!(catalog.meat.get(&354), Some(&50));
    let monument = world.rts.monument_at(MONUMENT).unwrap();
    world.claim_monument(1, monument).unwrap();
    let mut workers = Vec::new();
    for _ in 0..5 {
        workers.push(
            world
                .queue_production(1, monument, ProductionItem::Worker)
                .unwrap(),
        );
    }
    run(&mut world, 300);
    // A complete lodge where T-001's stood (its hunters' door was (195, 270)).
    world.rts.fast_build = true;
    world.rts.stocks.get_mut(1).add(0, good::WOOD, 500);
    world.rts.stocks.get_mut(1).add(0, good::STONE, 500);
    let mut lodge = None;
    'find: for r in 0..12u16 {
        for dy in 0..=2 * r {
            for dx in 0..=2 * r {
                let at = Cell::new(197 + dx - r, 268 + dy - r);
                if world.site_free(9, at, 0) {
                    lodge = Some(world.place_building(1, 9, at, 0, &[]).unwrap());
                    break 'find;
                }
            }
        }
    }
    let lodge = lodge.expect("a free site for the lodge");
    world.complete_building(lodge);
    for &w in &workers {
        assert!(world.employ(w, lodge), "worker {w} goes to the lodge");
    }
    // Greyfell's deer come from a script spawn (T-001 figures 199..207: young deer 353 and old
    // deer 354 east of the monument from tick 59); the headless world runs no scripts, so they
    // are placed where T-001 had them.
    let units = world.units.clone().unwrap();
    for (unit, x, y) in [
        (353, 227, 277),
        (354, 222, 282),
        (354, 228, 288),
        (353, 221, 276),
        (353, 227, 276),
        (354, 223, 277),
        (353, 222, 273),
        (355, 217, 266),
    ] {
        world.spawn_unit(&units, unit, Cell::new(x, y), 0, 0);
    }
    let prey_at_start = world
        .figures()
        .filter(|(_, f)| catalog.prey_races.contains(&f.race) && !f.is_free())
        .count();
    println!(
        "lodge {lodge} at {:?}, prey {prey_at_start}",
        world.rts.records[&lodge].cell
    );
    assert!(prey_at_start > 0, "Greyfell has deer");

    let mut deliveries = 0;
    let mut shots: BTreeMap<u16, Vec<u64>> = BTreeMap::new();
    let mut cuts: BTreeMap<u16, u64> = BTreeMap::new();
    let mut cut_lengths = Vec::new();
    for _ in 0..2100 {
        let before: Vec<(u16, u16)> = workers
            .iter()
            .map(|w| (*w, world.figure(*w).map_or(0, |f| f.job.id.0)))
            .collect();
        run(&mut world, 1);
        for e in world.rts.take_events() {
            if let RtsEvent::Delivered { good: g, .. } = e {
                assert_eq!(g, good::FOOD, "meat is delivered as food");
                deliveries += 1;
            }
        }
        for (w, old) in before {
            let f = world.figure(w).unwrap();
            if f.job.id.0 == 122 && old != 122 {
                cuts.insert(w, world.tick);
            }
            if old == 122 && f.job.id.0 != 122 {
                if let Some(t) = cuts.remove(&w) {
                    cut_lengths.push(world.tick - t);
                }
            }
            if f.job.id.0 == 128 && f.countdown == 17 {
                shots.entry(w).or_default().push(world.tick);
            }
        }
    }
    let food = world.rts.stocks.get(1).amount(0, good::FOOD);
    // T-001: 20 deliveries in the 2,100 ticks after its hunters started; here the deer stand
    // still where T-001 first had them (no script, no deer AI walking up to the hunters).
    println!("deliveries {deliveries} (T-001: 20), food {food}, cuts {cut_lengths:?}");
    assert!(deliveries > 0, "the hunters deliver meat");
    assert_eq!(food, deliveries * 10, "10 food per delivery");
    assert!(
        cut_lengths.iter().all(|&n| n == 245),
        "a cut is 7 strokes of 35 ticks: {cut_lengths:?}"
    );
    for (w, ticks) in &shots {
        let gaps: Vec<u64> = ticks.windows(2).map(|p| p[1] - p[0]).collect();
        println!("hunter {w} shot gaps {gaps:?}");
    }
}
