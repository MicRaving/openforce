// SPDX-License-Identifier: GPL-3.0-or-later
//! Every food producer delivers to its race's food store within 25 of its building
//! (RTS-01-19, -23, -24, -25, -27, -28), headless on Greyfell: a hunter (the walk to deliver
//! 0x006E1D00 -> 133 -> drop 0x006EB540), a fisher (0x006DFB00), a cattle breeder (0x006DEC50),
//! an elves' gatherer (0x006DFC70) and a farmer (0x006DF810). The store has no worker here, so
//! every drop stays at the store as one load and pays 10 food: the store's loads count the
//! drops made there and the stock rises by 10 per load.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::buildings::engine_distance;
use sf_game::footprint::FootprintCatalog;
use sf_game::map::cell_flags;
use sf_game::rts::{good, ProductionItem, ResourceObject, RtsCatalog, RtsState};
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

/// Claim the monument and bring out `n` workers.
fn workers(world: &mut World, n: usize) -> Vec<u16> {
    let monument = world.rts.monument_at(MONUMENT).unwrap();
    world.claim_monument(1, monument).unwrap();
    let out: Vec<u16> = (0..n)
        .map(|_| {
            world
                .queue_production(1, monument, ProductionItem::Worker)
                .unwrap()
        })
        .collect();
    run(world, 40 * n as u64 + 60);
    out
}

/// A complete building of `kind` for player 1 on the free site nearest `near` (its cost given,
/// fast-build).
fn building(world: &mut World, kind: u8, near: Cell) -> u16 {
    building_within(world, kind, near, None)
}

/// As [`building`], on a site no farther than `reach.1` from `reach.0` when given (a store stays
/// within the engine's reach of its producer, 25).
fn building_within(world: &mut World, kind: u8, near: Cell, reach: Option<(Cell, u16)>) -> u16 {
    world.rts.fast_build = true;
    // The stores' required buildings (headquarters) are not the point here.
    world.rts.dev_ignore_requirements.insert(1);
    let def = world.rts.catalog.as_ref().unwrap().buildings[&kind].clone();
    for (g, n) in &def.cost {
        world.rts.stocks.get_mut(1).add(
            sf_game::rts::goods::side_of_race(def.race),
            *g,
            u32::from(*n),
        );
    }
    let Some(at) = nearest_site(world, kind, near, reach, 0) else {
        panic!("no site for building {kind} near {near:?}");
    };
    let b = world.place_building(1, kind, at, 0, &[]).unwrap();
    world.complete_building(b);
    b
}

/// The free site nearest `near` by the engine's distance (scan order breaks ties), within 30
/// cells of it, within `reach.1` of `reach.0` and at least `apart` from it: a site a figure
/// stands on does not refuse a placement (RTS-01-91), so the first free cell of a square scan
/// is not the nearest one.
fn nearest_site(
    world: &World,
    kind: u8,
    near: Cell,
    reach: Option<(Cell, u16)>,
    apart: u16,
) -> Option<Cell> {
    let mut best: Option<(u16, Cell)> = None;
    for dy in 0..=60u16 {
        for dx in 0..=60u16 {
            let (Some(x), Some(y)) = ((near.x + dx).checked_sub(30), (near.y + dy).checked_sub(30))
            else {
                continue;
            };
            let at = Cell::new(x, y);
            let d = engine_distance(near, at);
            if best.is_some_and(|(b, _)| b <= d)
                || reach.is_some_and(|(home, r)| {
                    let from = engine_distance(home, at);
                    from > r || from < apart
                })
                || !world.site_free(kind, at, 0)
            {
                continue;
            }
            best = Some((d, at));
        }
    }
    best.map(|(_, at)| at)
}

/// A food store of `kind` within 25 of `home`.
fn store_by(world: &mut World, kind: u8, home: u16, offset: (i32, i32)) -> u16 {
    let at = world.rts.records[&home].cell;
    let near = Cell::new(
        (i32::from(at.x) + offset.0) as u16,
        (i32::from(at.y) + offset.1) as u16,
    );
    let store = building_within(world, kind, near, Some((at, 25)));
    let d = engine_distance(at, world.rts.records[&store].cell);
    assert!(d <= 25, "the store stands within 25 of its producer: {d}");
    store
}

fn food(world: &World, side: usize) -> u32 {
    world.rts.stocks.get(1).amount(side, good::FOOD)
}

/// The store's loads (each one a drop made there) and the food delivered: 10 per drop. The
/// player's delivered-food counter (the statistics panel's Food column) is compared, not the
/// stock: a hurt worker's regeneration pulse buys its food from the stock (0x006A1B50), and a
/// hunted animal - a unit-table figure, kind 11 (COMBAT-01-35) - can hit back.
fn assert_delivered_to_store(world: &World, store: u16, side: usize, what: &str) {
    let loads = u32::from(world.building_data(store).loads);
    let food = food(world, side);
    let delivered = world.player_stats.get(1).map_or(0, |s| s.resources[6]);
    println!("{what}: store loads {loads}, food delivered {delivered}, in stock {food}");
    assert!(
        loads > 0,
        "{what}: the food is carried to the food store (base: 0 loads)"
    );
    assert_eq!(
        delivered,
        10 * loads,
        "{what}: 10 food per drop, all at the store"
    );
    assert!(
        food <= delivered,
        "{what}: the stock holds no food that was not delivered"
    );
}

/// A human hunter takes the meat to the humans' food store (8) within 25 of its lodge
/// (0x006E1D00: race 1 -> 8, job 133), where the drop 0x006EB540 gives the store a load (key
/// `0x28`) and the owner 10 food. Base: the hunter walked home (132) and the store had 0 loads.
#[test]
fn a_hunter_takes_the_meat_to_the_food_store() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 3);
    let lodge = building(&mut world, 9, Cell::new(197, 268));
    let store = store_by(&mut world, 8, lodge, (12, 4));
    for &w in &ws {
        assert!(world.employ(w, lodge));
    }
    let units = world.units.clone().unwrap();
    for (unit, x, y) in [
        (354, 222, 282),
        (354, 228, 288),
        (354, 223, 277),
        (355, 217, 266),
    ] {
        world.spawn_unit(&units, unit, Cell::new(x, y), 0, 0);
    }
    let mut to_store = 0;
    let mut seen = std::collections::BTreeSet::new();
    for _ in 0..2400 {
        for w in &ws {
            seen.insert(world.figure(*w).map_or(0, |f| f.job.id.0));
        }
        let before: Vec<u16> = ws
            .iter()
            .map(|w| world.figure(*w).map_or(0, |f| f.job.id.0))
            .collect();
        run(&mut world, 1);
        for (w, old) in ws.iter().zip(before) {
            if world.figure(*w).unwrap().job.id.0 == 133 && old != 133 {
                to_store += 1;
            }
        }
    }
    println!(
        "hunter walks to the store (133): {to_store}, jobs {seen:?}, lodge {:?}, store {:?}, hunters {:?}",
        world.rts.records[&lodge].cell,
        world.rts.records[&store].cell,
        ws.iter()
            .map(|w| world.figure(*w).map(|f| (f.cell, f.job.id.0, f.job.task)))
            .collect::<Vec<_>>()
    );
    assert!(to_store > 0, "the hunters walk to the store with the meat");
    assert_eq!(world.building_data(lodge).loads, 0, "nothing goes home");
    assert_delivered_to_store(&world, store, 0, "hunter");
}

/// A human fisher takes the catch to the humans' store (0x006DFB00: 8, job 100).
#[test]
fn a_fisher_takes_the_catch_to_the_food_store() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 2);
    let hut = building(&mut world, 10, Cell::new(186, 282));
    let store = store_by(&mut world, 8, hut, (8, 8));
    // Greyfell carries no fish; the deposit is placed in its lake (fixture).
    let amount = world.rts.catalog.as_ref().unwrap().object_amount[&0x700];
    let fish_at = sf_game::spells::spiral()
        .iter()
        .take(400)
        .map(|&(dx, dy)| Cell::new((182 + i32::from(dx)) as u16, (270 + i32::from(dy)) as u16))
        .find(|c| world.grid.flags(*c) & cell_flags::WATER != 0)
        .expect("water in the lake");
    let id = world.rts.objects.allocate().unwrap();
    world
        .rts
        .objects
        .resources
        .insert(id, ResourceObject::placed(0x700, fish_at, 0, amount));
    for &w in &ws {
        assert!(world.employ(w, hut));
    }
    run(&mut world, 2400);
    assert_eq!(world.building_data(hut).loads, 0, "nothing goes home");
    assert_delivered_to_store(&world, store, 0, "fisher");
}

/// A human cattle breeder takes the meat to the humans' store after three feeds (0x006DEC50).
#[test]
fn a_cattle_breeder_takes_the_meat_to_the_food_store() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 1);
    let farm = building(&mut world, 6, Cell::new(206, 280));
    let store = store_by(&mut world, 8, farm, (8, 10));
    assert!(world.employ(ws[0], farm));
    run(&mut world, 1600);
    assert_delivered_to_store(&world, store, 0, "breeder");
}

/// An elves' gatherer takes the fruit to the elves' store 0x1A (0x006DFC70).
#[test]
fn an_elves_gatherer_takes_the_fruit_to_the_food_store() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 2);
    // Greyfell's berry bushes are the elves'; the workers are made elves (fixture).
    for &w in &ws {
        world.figure_mut(w).unwrap().race = 3;
    }
    let mut bushes: Vec<Cell> = world
        .rts
        .objects
        .resources
        .values()
        .filter(|o| (0x80..0x100).contains(&o.kind))
        .map(|o| o.cell)
        .collect();
    bushes.sort_by_key(|&c| engine_distance(c, MONUMENT));
    // The bushes' own cells are crowded, so the store (the big footprint) goes first and the
    // collector takes the site nearest the bush within the store's 25. Both need open ground
    // all round (RTS-01-129): the nearest bush with such ground for the two is taken
    // (the 12 cells keep the second site clear of the first, which is not placed yet).
    let bush = bushes
        .into_iter()
        .find(|b| {
            nearest_site(&world, 0x1A, Cell::new(b.x + 12, b.y + 8), None, 0).is_some_and(|store| {
                let near = Cell::new(b.x + 6, b.y);
                nearest_site(&world, 0x21, near, Some((store, 25)), 12).is_some()
            })
        })
        .expect("a bush with open ground for the store and the collector");
    let store = building(&mut world, 0x1A, Cell::new(bush.x + 12, bush.y + 8));
    let store_at = world.rts.records[&store].cell;
    let collector = building_within(
        &mut world,
        0x21,
        Cell::new(bush.x + 6, bush.y),
        Some((store_at, 25)),
    );
    let d = engine_distance(world.rts.records[&collector].cell, store_at);
    assert!(d <= 25, "the store stands within 25 of its producer: {d}");
    let door = world.rts.records[&collector].cell;
    for (k, &w) in ws.iter().enumerate() {
        let at = world.stand_near(w, Cell::new(door.x + 4 + k as u16, door.y + 4));
        let f = world.figure_mut(w).unwrap();
        f.cell = at;
        f.destination = at;
        assert!(world.employ(w, collector));
    }
    run(&mut world, 2400);
    let side = sf_game::rts::goods::side_of_race(3);
    assert_eq!(world.building_data(collector).loads, 0, "nothing goes home");
    assert_delivered_to_store(&world, store, side, "gatherer");
}

/// A human farmer takes the harvest to the humans' store (0x006DF810).
#[test]
fn a_farmer_takes_the_harvest_to_the_food_store() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 2);
    building(&mut world, 2, Cell::new(206, 300));
    let farm = building(&mut world, 12, Cell::new(206, 280));
    let store = store_by(&mut world, 8, farm, (8, 10));
    let farm_cell = world.rts.records[&farm].cell;
    let mut sown = 0;
    for &(dx, dy) in sf_game::spells::spiral().iter().skip(0x18).take(40) {
        let c = Cell::new(
            (i32::from(farm_cell.x) + i32::from(dx)) as u16,
            (i32::from(farm_cell.y) + i32::from(dy)) as u16,
        );
        if world.grid.passable(c) && sown < 4 {
            if let Some(id) = world.sow_field(0x300, c) {
                world.rts.objects.resources.get_mut(&id).unwrap().size = 80;
                sown += 1;
            }
        }
    }
    assert!(sown > 0);
    for &w in &ws {
        assert!(world.employ(w, farm));
    }
    run(&mut world, 1500);
    assert_eq!(world.building_data(farm).loads, 0, "nothing goes home");
    assert_delivered_to_store(&world, store, 0, "farmer");
}
