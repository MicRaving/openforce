// SPDX-License-Identifier: GPL-3.0-or-later
//! The elves' forester and the trolls' corpse collector (RTS-01-29, -30) on Greyfell,
//! headless: the forester plants young trees on the farmable cells around its hut and the tree
//! list grows them; the corpse collector takes a corpse in its hut's sector, cuts it six times
//! and brings 20 food per load. Every number is the handlers' (the job table's dwell, the
//! strokes and amounts at 0x006EA220 / 0x006E8140 / 0x006E7FB0).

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
use sf_game::figure::{figure_flags, Figure};
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::objects::{Deposit, TREE_GROWN};
use sf_game::rts::{forester, good, ProductionItem, RtsCatalog, RtsState};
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

/// The fixture's worker takes the race of the building it will serve: the Greyfell monument
/// makes humans, the engine refuses a worker at another race's building (RTS-01-35).
fn own_race(world: &mut World, w: u16, building: u16) {
    let race = world.rts.records[&building].race;
    world.figure_mut(w).unwrap().race = race;
}

fn run(world: &mut World, ticks: u64) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
    }
}

/// Claim the monument and bring out `n` workers.
fn workers(world: &mut World, n: usize) -> Vec<u16> {
    let monument = world.rts.monument_at(MONUMENT).unwrap();
    world.claim_monument(1, monument).unwrap();
    let mut out = Vec::new();
    for _ in 0..n {
        out.push(
            world
                .queue_production(1, monument, ProductionItem::Worker)
                .unwrap(),
        );
    }
    run(world, 40 * n as u64 + 60);
    out
}

/// A complete building of `kind` for player 1 on the free site nearest `near` (its cost given,
/// fast-build). The plan requirement is the command's (`0xFB3`), not the world's: a fixture that
/// places an elf or troll building gives it no plan here.
fn building(world: &mut World, kind: u8, near: Cell) -> u16 {
    world.rts.fast_build = true;
    if let Some(c) = world.rts.catalog.as_ref() {
        let mut cat = (**c).clone();
        if let Some(def) = cat.buildings.get_mut(&kind) {
            def.requires = 0;
        }
        world.rts.catalog = Some(Arc::new(cat));
    }
    let def = world.rts.catalog.as_ref().unwrap().buildings[&kind].clone();
    for (g, n) in &def.cost {
        world.rts.stocks.get_mut(1).add(
            sf_game::rts::goods::side_of_race(def.race),
            *g,
            u32::from(*n),
        );
    }
    for r in 0..30u16 {
        for dy in 0..=2 * r {
            for dx in 0..=2 * r {
                let at = Cell::new(near.x + dx - r, near.y + dy - r);
                if world.site_free(kind, at, 0) {
                    let b = world.place_building(1, kind, at, 0, &[]).unwrap();
                    world.complete_building(b);
                    return b;
                }
            }
        }
    }
    panic!("no site for building {kind} near {near:?}");
}

/// Every job change of the watched figures: `(figure, tick, old, new)`.
fn watch(world: &mut World, figures: &[u16], ticks: u64) -> Vec<(u16, u64, u16, u16)> {
    let mut out = Vec::new();
    for _ in 0..ticks {
        let before: Vec<(u16, u16)> = figures
            .iter()
            .map(|w| (*w, world.figure(*w).map_or(0, |f| f.job.id.0)))
            .collect();
        run(world, 1);
        for (w, old) in before {
            let now = world.figure(w).map_or(0, |f| f.job.id.0);
            if now != old {
                out.push((w, world.tick, old, now));
            }
        }
    }
    out
}

#[test]
fn the_forester_plants_a_sapling_the_tree_list_grows() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let hut = building(&mut world, 0x17, Cell::new(210, 300));
    let w = workers(&mut world, 1)[0];
    own_race(&mut world, w, hut);
    assert!(
        world.employ(w, hut),
        "the worker goes to the forester's hut"
    );
    assert_eq!(world.figure(w).unwrap().job.task, 27, "kind 27");
    // The hut's cell sets the search's area and sector.
    let anchor = world.rts.records[&hut].cell;
    assert_eq!(world.figure(w).unwrap().job.target.kind, 2);

    let before: Vec<u16> = world.rts.objects.resources.keys().copied().collect();
    // Watch the first plant only: the sapling appears inside the plant job's fifth run, before
    // the tree list grows it.
    let mut changes = Vec::new();
    let mut planted_id = None;
    for _ in 0..1200 {
        let old = world.figure(w).map_or(0, |f| f.job.id.0);
        run(&mut world, 1);
        let now = world.figure(w).map_or(0, |f| f.job.id.0);
        if now != old {
            changes.push((w, world.tick, old, now));
        }
        planted_id = world
            .rts
            .objects
            .resources
            .iter()
            .find(|(id, o)| {
                !before.contains(id)
                    && forester::PLANT_TREE_KINDS.contains(&o.kind)
                    && o.flags & forester::PLANTED_TREE_FLAG != 0
            })
            .map(|(id, _)| *id);
        if planted_id.is_some() {
            break;
        }
    }
    let planted_id = planted_id.expect("a sapling");
    let first = changes.iter().position(|c| c.3 == 78).expect("a plant");
    let plant_at = changes[first].1;
    let jobs: Vec<u16> = changes.iter().map(|c| c.3).collect();
    println!("hut {hut} at {anchor:?}, forester jobs {jobs:?}, plant at {plant_at}");
    assert!(jobs.contains(&76), "the search runs: {jobs:?}");
    assert!(jobs.contains(&77), "the walk to the cell: {jobs:?}");
    assert!(jobs.contains(&78), "the plant: {jobs:?}");
    assert!(
        world.tick - plant_at >= 5 * 70 - 1,
        "five runs of 70 ticks: {}",
        world.tick - plant_at
    );

    // The planted tree: a type of the engine's table, one percent, its row flag 0x40, in the
    // tree list with its id, and the cell cleared of its work mark.
    let id = planted_id;
    let tree = world.rts.objects.resources[&id];
    assert_eq!(tree.flags & forester::PLANTED_TREE_FLAG, 0x40);
    assert_eq!(tree.size, forester::PLANTED_TREE_SIZE, "a sapling");
    assert!(
        !world.rts.marked.contains(&tree.cell),
        "the mark is cleared"
    );
    let entry = world.rts.objects.tree_entry(tree.cell).expect("listed");
    assert_eq!(world.rts.objects.trees[entry].object, id);
    assert!(world.forestable(tree.cell), "a cultivation bit 2 cell");

    // The tree list grows it: one size per 150 steps (RTS-01-16), and the walk home ends in the
    // search again.
    run(&mut world, 150);
    assert_eq!(
        world.rts.objects.resources[&id].size,
        forester::PLANTED_TREE_SIZE + 1
    );
    assert!(world.rts.objects.resources[&id].size < TREE_GROWN);
    assert!(world.figure(w).is_some_and(|f| f.job.id.0 == 76
        || f.job.id.0 == 77
        || f.job.id.0 == 78
        || f.job.id.0 == 79));
}

/// A dead non-prey figure of 50 meat (unit 543's `MeatAmount`, RTS-01-19) placed at `cell`.
fn corpse(world: &mut World, cell: Cell) -> u16 {
    let mut f = Figure {
        cell,
        destination: cell,
        owner: 0,
        race: 1,
        unit_id: 543,
        ..Figure::default()
    };
    f.flags |= figure_flags::DEAD;
    let slot = world.free_slot().unwrap();
    world.insert(slot, f);
    slot
}

#[test]
fn the_corpse_collector_cuts_a_corpse_and_brings_twenty_food() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let hut = building(&mut world, 0x52, Cell::new(210, 296));
    let w = workers(&mut world, 1)[0];
    own_race(&mut world, w, hut);
    assert!(
        world.employ(w, hut),
        "the worker goes to the collector's hut"
    );
    assert_eq!(world.figure(w).unwrap().job.task, 29, "kind 29");
    // A corpse in the hut's sector, six cells off its anchor.
    let at = world.rts.records[&hut].cell;
    let corpse = corpse(&mut world, Cell::new(at.x + 4, at.y + 4));
    let meat = world.corpse_meat(corpse);
    assert_eq!(meat, 50, "unit 543 carries 50 meat");

    let changes = watch(&mut world, &[w], 4000);
    let jobs: Vec<u16> = changes.iter().map(|c| c.3).collect();
    println!("hut {hut} at {at:?}, collector jobs {jobs:?}");
    assert!(jobs.contains(&19), "the search: {jobs:?}");
    assert!(jobs.contains(&16), "the walk to the corpse: {jobs:?}");
    assert!(jobs.contains(&87), "the cut: {jobs:?}");
    assert!(jobs.contains(&80), "the walk home: {jobs:?}");

    // Six runs of 100 ticks each: the corpse loses 10, the collector carries meat and the owner
    // gets 20 food per load; the 50-meat corpse gives five loads.
    let starts: Vec<u64> = changes.iter().filter(|c| c.3 == 87).map(|c| c.1).collect();
    println!("cut starts {starts:?}");
    assert_eq!(starts.len(), 5, "five cuts of one load each");
    // The collector is a troll now (RTS-01-35), so the food goes to the dark bank.
    assert_eq!(world.rts.stocks.get(1).amount(1, good::FOOD), 100);
    assert_eq!(world.corpse_meat(corpse), 0);
    assert_eq!(world.rts.building_data[&hut].loads, 5, "a load per cut");
}

/// A figure of the player's standing beside the corpse (the hero fighting there, a squad) holds its
/// cell: the collector's walk (16) goes to a neighbour of the corpse that nobody stands on, not to
/// the nearest one, where the walk ended short and the collector fell idle (scenfix-b,
/// `rts_corpse_collector`: the avatar beside the corpse). Every neighbour but the one farthest from
/// the collector is held here.
#[test]
fn a_figure_beside_the_corpse_does_not_stop_the_collector() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let hut = building(&mut world, 0x52, Cell::new(210, 296));
    let w = workers(&mut world, 1)[0];
    own_race(&mut world, w, hut);
    assert!(
        world.employ(w, hut),
        "the worker goes to the collector's hut"
    );
    let at = world.rts.records[&hut].cell;
    let spot = Cell::new(at.x + 4, at.y + 4);
    corpse(&mut world, spot);
    let me = world.figure(w).unwrap().cell;
    // The neighbours of the corpse that a figure can stand on, farthest from the collector last.
    let mut sides: Vec<Cell> = (0..8)
        .filter_map(|d| spot.step(sf_game::Direction::new(d)))
        .filter(|n| world.grid.passable(*n) && world.grid.sector(*n) == world.grid.sector(me))
        .collect();
    sides.sort_by_key(|n| {
        let (dx, dy) = (
            i32::from(n.x) - i32::from(me.x),
            i32::from(n.y) - i32::from(me.y),
        );
        std::cmp::Reverse(dx * dx + dy * dy)
    });
    assert!(sides.len() >= 3, "the corpse has open sides: {sides:?}");
    let free_side = sides[0];
    for held in &sides[1..] {
        let mut f = Figure {
            cell: *held,
            destination: *held,
            owner: 1,
            race: 1,
            unit_id: 543,
            ..Figure::default()
        };
        f.flags &= !figure_flags::DEAD;
        let slot = world.free_slot().unwrap();
        world.insert(slot, f);
    }
    let changes = watch(&mut world, &[w], 4000);
    let jobs: Vec<u16> = changes.iter().map(|c| c.3).collect();
    println!("free side {free_side:?}, collector jobs {jobs:?}");
    assert!(jobs.contains(&16), "the walk to the corpse: {jobs:?}");
    assert!(
        jobs.contains(&87),
        "the cut, though neighbours are held: {jobs:?}"
    );
}

/// The cut's six runs are 600 ticks: the first take lands exactly 600 ticks after the cut job
/// starts (6 x the job's 10000 ms).
#[test]
fn a_cut_is_six_runs_of_a_hundred_ticks() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let hut = building(&mut world, 0x52, Cell::new(210, 296));
    let w = workers(&mut world, 1)[0];
    own_race(&mut world, w, hut);
    assert!(world.employ(w, hut));
    let at = world.rts.records[&hut].cell;
    let corpse = corpse(&mut world, Cell::new(at.x + 4, at.y + 4));
    let mut start = None;
    let mut drop = None;
    for _ in 0..1500 {
        let before = world.figure(w).map_or(0, |f| f.job.id.0);
        run(&mut world, 1);
        let now = world.figure(w).map_or(0, |f| f.job.id.0);
        if before != 87 && now == 87 {
            start = Some(world.tick);
            let meat_before = world.corpse_meat(corpse);
            // The take is the tick the corpse's meat falls.
            while world.corpse_meat(corpse) == meat_before && world.tick < start.unwrap() + 2000 {
                run(&mut world, 1);
            }
            drop = Some(world.tick);
            break;
        }
    }
    let (start, drop) = (start.expect("the collector cuts"), drop.expect("the take"));
    println!("cut start {start}, take {drop}, {} ticks", drop - start);
    assert_eq!(drop - start, 600, "six runs of 100 ticks");
}

#[test]
fn a_corpse_with_loot_or_a_prey_race_is_left_alone() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let hut = building(&mut world, 0x52, Cell::new(210, 296));
    let w = workers(&mut world, 1)[0];
    own_race(&mut world, w, hut);
    assert!(world.employ(w, hut));
    let at = world.rts.records[&hut].cell;
    // A prey corpse (a deer race) and a corpse that still carries loot are no targets.
    let deer = corpse(&mut world, Cell::new(at.x + 3, at.y + 3));
    if let Some(f) = world.figure_mut(deer) {
        f.race = 131;
        f.unit_id = 354;
    }
    let looted = corpse(&mut world, Cell::new(at.x - 3, at.y - 3));
    if let Some(f) = world.figure_mut(looted) {
        f.flags |= figure_flags::HAS_LOOT;
    }
    let changes = watch(&mut world, &[w], 600);
    let jobs: Vec<u16> = changes.iter().map(|c| c.3).collect();
    println!("collector jobs without a target {jobs:?}");
    assert!(!jobs.contains(&16), "no corpse is walked to: {jobs:?}");
    assert!(!jobs.contains(&87), "nothing is cut: {jobs:?}");
    assert_eq!(world.rts.stocks.get(1).amount(0, good::FOOD), 0);
}

#[test]
fn the_collector_and_the_corpse_races_decide_the_store_and_the_food_side() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let hut = building(&mut world, 0x52, Cell::new(206, 280));
    let store = building(&mut world, 0x4F, Cell::new(210, 284));
    let w = workers(&mut world, 1)[0];
    own_race(&mut world, w, hut);
    assert!(world.employ(w, hut));
    let at = world.rts.records[&hut].cell;

    // A human collector (race 1) takes a dead troll (race 4, non-prey) and walks home: the troll
    // store 0x4F is only for a troll collector (0x006DF3D0 tests the worker's race byte).
    let first = corpse(&mut world, Cell::new(at.x + 4, at.y + 4));
    if let Some(f) = world.figure_mut(first) {
        f.race = 4;
    }
    // The handler's race branch is the thing under test: after the employment (which needs the
    // worker's race to match, RTS-01-35) the collector is made a human again.
    world.figure_mut(w).unwrap().race = 1;
    let changes = watch(&mut world, &[w], 4000);
    let jobs: Vec<u16> = changes.iter().map(|c| c.3).collect();
    assert!(
        jobs.contains(&87),
        "the human cuts the troll corpse: {jobs:?}"
    );
    assert!(jobs.contains(&80), "a human walks home: {jobs:?}");
    assert!(!jobs.contains(&88), "a human does not use the troll store");
    assert_eq!(world.rts.stocks.get(1).amount(0, good::FOOD), 100);
    assert_eq!(world.rts.stocks.get(1).amount(1, good::FOOD), 0);

    // Make the collector a troll (race 4). The same store now takes the meat (88) and the food
    // goes to the dark bank (side 1).
    if let Some(f) = world.figure_mut(w) {
        f.race = 4;
    }
    let second = corpse(&mut world, Cell::new(at.x - 4, at.y - 4));
    if let Some(f) = world.figure_mut(second) {
        f.race = 4;
    }
    let changes = watch(&mut world, &[w], 4000);
    let jobs: Vec<u16> = changes.iter().map(|c| c.3).collect();
    assert!(
        jobs.contains(&88),
        "a troll walks to the troll store: {jobs:?}"
    );
    assert!(world.rts.stocks.get(1).amount(1, good::FOOD) >= 20);
    assert_eq!(world.rts.stocks.get(1).amount(0, good::FOOD), 100);
    assert!(world.rts.records.contains_key(&store));
}

#[test]
fn the_work_places_name_the_two_chains() {
    assert_eq!(
        sf_game::rts::construction::workplace(0x17).map(|w| (w.kind, w.first_job.0)),
        Some((27, 76))
    );
    assert_eq!(
        sf_game::rts::construction::workplace(0x52).map(|w| (w.kind, w.first_job.0)),
        Some((29, 19))
    );
    // The planted kinds are trees; the collector's food is 20 a corpse.
    let kinds: BTreeMap<u16, Option<Deposit>> = forester::PLANT_TREE_KINDS
        .iter()
        .map(|k| (*k, Deposit::of_type(*k)))
        .collect();
    assert!(kinds.values().all(|d| *d == Some(Deposit::Tree)));
}
