// SPDX-License-Identifier: GPL-3.0-or-later
//! The economy chains on Greyfell (RTS-01-23..-28), headless: farmers sow and harvest, fishers
//! fish the lake, a food store's worker works the loads delivered to it, the woodcutters and
//! miners take their goods to a sawmill and a smelter and their workers refine them, the cattle
//! breeder feeds, the elves' gatherer picks berries, the shrine worker takes Aria, and a forge
//! has work while an army unit that needs it is trained. Every time and amount is the
//! handlers' (the job table's dwell, the strokes counted, ten per take and delivery).
//! T-001 staffed none of these buildings (`rts_t001_economy.rs`).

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
use sf_game::map::cell_flags;
use sf_game::rts::{good, ProductionItem, ResourceObject, RtsCatalog, RtsEvent, RtsState};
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
/// fast-build).
fn building(world: &mut World, kind: u8, near: Cell) -> u16 {
    world.rts.fast_build = true;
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

/// The lengths of each stay in job `id` (entry to exit).
fn stays(changes: &[(u16, u64, u16, u16)], id: u16) -> Vec<u64> {
    let mut since: BTreeMap<u16, u64> = BTreeMap::new();
    let mut out = Vec::new();
    for &(w, t, old, new) in changes {
        if new == id {
            since.insert(w, t);
        }
        if old == id {
            if let Some(s) = since.remove(&w) {
                out.push(t - s);
            }
        }
    }
    out
}

fn food(world: &World) -> u32 {
    world.rts.stocks.get(1).amount(0, good::FOOD)
}

#[test]
fn farmers_sow_harvest_and_bring_in_food() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    // Greyfell's tile table gives every tile the cultivation bit (its byte 11 is 0xFF, and the
    // terrain rows of chunk 2032 carry 3 or 7).
    let tile = world.grid.cell(MONUMENT).unwrap().tile;
    assert_eq!(world.cultivation(tile) & 1, 1);
    let ws = workers(&mut world, 5);
    // The farm (12) needs a small headquarters (2029 DependentBuildingID 2).
    let hq = building(&mut world, 2, Cell::new(206, 300));
    let farm = building(&mut world, 12, Cell::new(206, 280));
    let farm_cell = world.rts.records[&farm].cell;
    println!(
        "hq at {:?}, farm at {farm_cell:?}",
        world.rts.records[&hq].cell
    );
    for &w in &ws {
        assert!(world.employ(w, farm), "worker {w} goes to the farm");
    }
    let changes = watch(&mut world, &ws, 900);
    for &w in &ws {
        assert_eq!(world.figure(w).unwrap().job.task, 26, "a farmer is kind 26");
    }
    // The first wait is the job's 5400 ms; a sowing is two strokes of 5400 ms.
    let sow = stays(&changes, 85);
    println!("sowings {}: {:?}", sow.len(), &sow[..sow.len().min(8)]);
    assert!(sow.len() >= 5, "every farmer sows");
    assert!(
        sow.iter().all(|&n| n == 108),
        "a sowing is 2 x 54 ticks: {sow:?}"
    );
    // The fields lie where the offset table puts them around the farm, from entry 0x18 on.
    let fields: Vec<(u16, ResourceObject)> = world
        .rts
        .objects
        .fields
        .iter()
        .map(|id| (*id, world.rts.objects.resources[id]))
        .collect();
    println!(
        "fields {:?}",
        fields
            .iter()
            .map(|(_, o)| (o.cell, o.size))
            .collect::<Vec<_>>()
    );
    assert!(fields.len() >= 5);
    let spiral = sf_game::spells::spiral();
    for (_, o) in &fields {
        assert_eq!(o.kind, 0x300, "humans sow wheat");
        let (dx, dy) = (
            i32::from(o.cell.x) - i32::from(farm_cell.x),
            i32::from(o.cell.y) - i32::from(farm_cell.y),
        );
        let k = spiral
            .iter()
            .position(|&(a, b)| (i32::from(a), i32::from(b)) == (dx, dy))
            .unwrap();
        assert!(k >= 0x18, "sown from the table's entry 0x18 on: {k}");
        assert_ne!(world.grid.flags(o.cell) & cell_flags::OBJECT, 0);
    }
    // A field grows one size every 60 steps; ripe at 75, so the harvest starts some 4,440
    // steps after the sowing.
    let first = fields[0].0;
    let size = world.rts.objects.resources[&first].size;
    run(&mut world, 120);
    assert_eq!(world.rts.objects.resources[&first].size, size + 2);
    let food0 = food(&world);
    let changes = watch(&mut world, &ws, 5200);
    let harvests = stays(&changes, 90);
    let deliveries = changes.iter().filter(|c| c.3 == 82 && c.2 == 91).count();
    println!(
        "harvests {} {:?}, deliveries {deliveries}, food {} -> {}",
        harvests.len(),
        &harvests[..harvests.len().min(6)],
        food0,
        food(&world)
    );
    assert!(!harvests.is_empty(), "the ripe fields are harvested");
    assert!(
        harvests.iter().all(|&n| n == 96),
        "a harvest is 2 x 48 ticks"
    );
    assert!(deliveries > 0);
    assert_eq!(
        food(&world) - food0,
        10 * deliveries as u32,
        "10 food per harvest delivered at the farm (no food store)"
    );
    assert_eq!(
        world.building_data(farm).loads,
        deliveries as u16,
        "the farm counts the loads"
    );
    // A harvested field stays and grows on; at 121 it is gone.
    assert!(world.rts.objects.resources.contains_key(&first));
    let left = 121 - world.rts.objects.resources[&first].size;
    run(&mut world, u64::from(left) * 60 + 60);
    assert!(
        !world.rts.objects.resources.contains_key(&first),
        "a field of 121 goes"
    );
    assert!(!world.rts.objects.fields.contains(&first));
}

#[test]
fn a_food_store_takes_the_harvest_and_its_worker_makes_food_of_it() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 3);
    building(&mut world, 2, Cell::new(206, 300));
    let farm = building(&mut world, 12, Cell::new(206, 280));
    let store = building(&mut world, 8, Cell::new(214, 290));
    let d = sf_game::buildings::engine_distance(
        world.rts.records[&farm].cell,
        world.rts.records[&store].cell,
    );
    assert!(d <= 25, "the store is within 25 of the farm: {d}");
    // Ripe fields by the farm (a fixture, so the test need not wait 74 minutes of growth).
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
    assert!(world.employ(ws[0], farm));
    assert!(world.employ(ws[1], farm));
    assert!(world.employ(ws[2], store), "the store's worker");
    let all = ws.clone();
    let changes = watch(&mut world, &all, 1500);
    assert_eq!(
        world.figure(ws[2]).unwrap().job.task,
        24,
        "a food worker is kind 24"
    );
    let to_store = changes.iter().filter(|c| c.2 == 90 && c.3 == 22).count();
    let drops = changes.iter().filter(|c| c.2 == 22 && c.3 == 82).count();
    let works = stays(&changes, 57);
    println!(
        "to the store {to_store}, drops {drops}, works {works:?}, food {}",
        food(&world)
    );
    assert!(drops > 0, "the farmers carry the harvest to the store (22)");
    assert!(
        works.iter().all(|&n| n == 100),
        "the store's work is 10000 ms"
    );
    assert!(!works.is_empty(), "the store's worker works the loads");
    let worked = works.len() as u32;
    let waiting = u32::from(world.building_data(store).loads);
    assert_eq!(
        drops as u32,
        worked + waiting + u32::from(world.figure(ws[2]).unwrap().job.id.0 == 57),
        "each drop is one load"
    );
    assert_eq!(
        food(&world),
        10 * drops as u32 + 10 * worked,
        "10 food at the drop and 10 more for each load worked"
    );
}

/// The storekeeper's work start writes the building's work-animation phase: key `0x25` takes the
/// step counter (CGdMain `+0xC`, our `World::tick`) and key `0x20` the worker's countdown
/// (0x006E9EA0, food worker's search 56; the same pair is written again when the work re-arms,
/// 0x006E9F90). The draw reads `0x25` as the animation's phase - `now - 0x25 / 10` (0x0089D330) -
/// so the store's box starts its movie with the stroke. The r64 build set only the working flag
/// (`WORKING`), so a store that had been working for a while still animated as if it had just
/// started. Base value: `anim_start` read 0 here.
#[test]
fn the_storekeepers_work_start_records_its_animation_phase() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 1);
    building(&mut world, 2, Cell::new(206, 300));
    let store = building(&mut world, 8, Cell::new(214, 290));
    assert!(world.employ(ws[0], store), "the store's worker");
    // One load waits in the store (the carriers' drop, key 0x28; a fixture, as the harvest above).
    world.rts.building_data.entry(store).or_default().loads = 1;
    let mut entered = None;
    for _ in 0..600 {
        world.step(&mut GridPlanner);
        if world.figure(ws[0]).unwrap().job.id.0 == 57 {
            entered = Some(world.tick as u32);
            break;
        }
    }
    let step = entered.expect("the storekeeper starts the work (job 57)");
    let d = world.building_data(store);
    assert_eq!(
        d.anim_start, step,
        "key 0x25 is the step the work started at"
    );
    assert_eq!(
        d.anim_length, 100,
        "key 0x20 is the worker's countdown (10000 ms)"
    );
    assert!(
        world.rts.records[&store].flags & sf_game::rts::construction::building_flags::WORKING != 0,
        "the store shows it works while the load is being worked"
    );
}

/// The store plays one work cycle per load, and the cycles stack (owner 2026-11-15; r66): three
/// loads delivered while the keeper is busy are worked one after the other - the building's work
/// flag (`WORKING`, the draw's animation condition, 0x0089D5D0) rises three times, each time with
/// a fresh `anim_start`, and falls between them (0x006C6170) - and the owner gets ten food per
/// load. A single shared "working" state would show one long cycle. Base value: this is what the
/// sim did already; the render side used to ignore the flag (`building_anim_plays`), so the
/// animation did not follow it.
#[test]
fn the_store_plays_one_cycle_per_load_and_the_cycles_stack() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 1);
    building(&mut world, 2, Cell::new(206, 300));
    let store = building(&mut world, 8, Cell::new(214, 290));
    assert!(world.employ(ws[0], store), "the store's worker");
    world.rts.building_data.entry(store).or_default().loads = 3;
    let before = food(&world);
    let (mut rises, mut starts) = (0u32, Vec::new());
    let mut was = false;
    for _ in 0..4000 {
        world.step(&mut GridPlanner);
        let working = world.rts.records[&store].flags
            & sf_game::rts::construction::building_flags::WORKING
            != 0;
        if working && !was {
            rises += 1;
            starts.push(world.building_data(store).anim_start);
        }
        was = working;
        if world.building_data(store).loads == 0 && !working {
            break;
        }
    }
    assert_eq!(rises, 3, "one animation cycle per delivered load");
    assert!(
        starts.windows(2).all(|w| w[1] > w[0]),
        "each cycle starts afresh: {starts:?}"
    );
    assert_eq!(food(&world) - before, 30, "ten food per load");
}
/// A fish deposit (2050 `ResourceAmount`) in the lake north-west of the monument.
fn put_fish(world: &mut World, near: Cell) -> Option<u16> {
    let amount = world.rts.catalog.as_ref().unwrap().object_amount[&0x700];
    for &(dx, dy) in sf_game::spells::spiral().iter().take(400) {
        let c = Cell::new(
            (i32::from(near.x) + i32::from(dx)) as u16,
            (i32::from(near.y) + i32::from(dy)) as u16,
        );
        if world.grid.flags(c) & cell_flags::WATER != 0 {
            let id = world.rts.objects.allocate()?;
            world
                .rts
                .objects
                .resources
                .insert(id, ResourceObject::placed(0x700, c, 0, amount));
            return Some(id);
        }
    }
    None
}

#[test]
fn fishers_fish_the_lake() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 3);
    let hut = building(&mut world, 10, Cell::new(186, 282));
    let master = building(&mut world, 11, Cell::new(196, 276));
    // Greyfell carries no fish; the deposit is placed in its lake (fixture).
    let fish = put_fish(&mut world, Cell::new(182, 270)).expect("water in the lake");
    let fish_cell = world.rts.objects.resources[&fish].cell;
    assert!(world.employ(ws[0], hut));
    assert!(world.employ(ws[1], hut));
    assert!(world.employ(ws[2], master));
    let start = world.rts.objects.resources[&fish].amount;
    let changes = watch(&mut world, &ws, 2400);
    assert_eq!(world.figure(ws[0]).unwrap().job.task, 16);
    assert_eq!(
        world.figure(ws[2]).unwrap().job.task,
        32,
        "the advanced hut's fisher"
    );
    let plain: Vec<u64> = stays(
        &changes
            .iter()
            .copied()
            .filter(|c| c.0 != ws[2])
            .collect::<Vec<_>>(),
        98,
    );
    let masters: Vec<u64> = stays(
        &changes
            .iter()
            .copied()
            .filter(|c| c.0 == ws[2])
            .collect::<Vec<_>>(),
        98,
    );
    let drops = changes.iter().filter(|c| c.3 == 95 && c.2 == 99).count();
    println!(
        "fish at {fish_cell:?}: fishing {plain:?}, master {masters:?}, drops {drops}, food {}, fish {} -> {}",
        food(&world),
        start,
        world.rts.objects.resources[&fish].amount
    );
    assert!(
        !plain.is_empty() && plain.iter().all(|&n| n == 8 * 80),
        "8 strokes of 8000 ms"
    );
    assert!(
        !masters.is_empty() && masters.iter().all(|&n| n == 2 * 80),
        "the master fisher's strokes count 4: two of them"
    );
    // Each catch takes 10; the fish regrows 1 % of 50 (with the carried fraction) every 600
    // steps meanwhile (RTS-01-16).
    let catches = (plain.len() + masters.len()) as u16;
    let left = world.rts.objects.resources[&fish].amount;
    assert!(
        left >= start - 10 * catches && left <= start - 10 * catches + 4,
        "each catch takes 10 from the fish: {left}"
    );
    assert!(drops > 0);
    assert_eq!(
        food(&world),
        10 * drops as u32,
        "a catch is delivered as 10 food"
    );
}

#[test]
fn the_sawmill_and_the_smelter_refine_what_is_brought_to_them() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 6);
    building(&mut world, 2, Cell::new(206, 300));
    let hut = building(&mut world, 4, Cell::new(186, 300));
    let sawmill = building(&mut world, 5, Cell::new(192, 310));
    // The mine by Greyfell's iron veins nearest the monument, the smelter beside it.
    let vein = world
        .rts
        .objects
        .resources
        .values()
        .filter(|o| (0x600..0x680).contains(&o.kind))
        .min_by_key(|o| sf_game::buildings::engine_distance(o.cell, MONUMENT))
        .map(|o| o.cell)
        .unwrap();
    let mine = building(&mut world, 14, Cell::new(vein.x + 5, vein.y + 5));
    let mine_cell = world.rts.records[&mine].cell;
    let smelter = building(&mut world, 15, Cell::new(mine_cell.x + 10, mine_cell.y + 4));
    println!("vein {vein:?}, mine {mine_cell:?}");
    for (a, b) in [(hut, sawmill), (mine, smelter)] {
        let d = sf_game::buildings::engine_distance(
            world.rts.records[&a].cell,
            world.rts.records[&b].cell,
        );
        assert!(d <= 25, "within 25: {d}");
    }
    assert!(world.employ(ws[0], hut));
    assert!(world.employ(ws[1], hut));
    assert!(world.employ(ws[2], sawmill));
    assert!(world.employ(ws[3], mine));
    assert!(world.employ(ws[4], mine));
    assert!(world.employ(ws[5], smelter));
    let mut delivered: BTreeMap<u8, u32> = BTreeMap::new();
    let mut changes = Vec::new();
    for _ in 0..30 {
        changes.extend(watch(&mut world, &ws, 100));
        for e in world.rts.take_events() {
            if let RtsEvent::Delivered {
                good: g, amount, ..
            } = e
            {
                *delivered.entry(g).or_default() += amount;
            }
        }
    }
    assert_eq!(
        world.figure(ws[2]).unwrap().job.task,
        7,
        "the sawmill's worker is kind 7"
    );
    assert_eq!(
        world.figure(ws[5]).unwrap().job.task,
        23,
        "the smelter is kind 23"
    );
    let to_sawmill = changes.iter().filter(|c| c.3 == 93).count();
    let to_smelter = changes.iter().filter(|c| c.3 == 49).count();
    let home = changes.iter().filter(|c| c.3 == 27 || c.3 == 45).count();
    let sawing = stays(&changes, 5);
    let smelting = stays(&changes, 48);
    println!(
        "to sawmill {to_sawmill}, to smelter {to_smelter}, home {home}, sawing {sawing:?}, smelting {smelting:?}, goods {delivered:?}"
    );
    assert!(to_sawmill > 0, "the woodcutters carry to the sawmill (93)");
    assert!(to_smelter > 0, "the miners carry to the smelter (49)");
    assert_eq!(home, 0, "a refinery within 25 takes every load");
    assert!(sawing.iter().all(|&n| n == 100) && !sawing.is_empty());
    assert!(smelting.iter().all(|&n| n == 100) && !smelting.is_empty());
    let wood_drops = changes.iter().filter(|c| c.2 == 10).count() as u32;
    let iron_drops = changes.iter().filter(|c| c.2 == 49).count() as u32;
    assert_eq!(
        delivered.get(&good::WOOD).copied().unwrap_or(0),
        10 * wood_drops + 10 * sawing.len() as u32,
        "10 wood at the drop, 10 more per load sawn"
    );
    assert_eq!(
        delivered.get(&good::IRON).copied().unwrap_or(0),
        10 * iron_drops + 10 * smelting.len() as u32,
        "10 iron at the drop, 10 more per load smelted"
    );
}

#[test]
fn the_cattle_breeder_feeds_three_times_and_brings_meat() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 1);
    let farm = building(&mut world, 6, Cell::new(206, 280));
    assert!(world.employ(ws[0], farm));
    let changes = watch(&mut world, &ws, 1300);
    // The search after the last feed carries the meat on the next tick.
    run(&mut world, 2);
    assert_eq!(world.figure(ws[0]).unwrap().job.task, 15);
    let feeds = stays(&changes, 135);
    println!("feeds {feeds:?}, food {}", food(&world));
    assert!(feeds.iter().all(|&n| n == 100), "a feed is 10000 ms");
    assert!(feeds.len() >= 9);
    // No food store: the meat is food at once after every third feed.
    assert_eq!(food(&world), 10 * (feeds.len() as u32 / 3));
}

#[test]
fn the_elves_gatherer_picks_berries() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 2);
    // Greyfell's berry bushes are the elves' (RTS-01-16); an elf's collector (0x21) and its
    // gatherers as a fixture: the workers made elves.
    for &w in &ws {
        world.figure_mut(w).unwrap().race = 3;
    }
    let bush = world
        .rts
        .objects
        .resources
        .values()
        .filter(|o| (0x80..0x100).contains(&o.kind))
        .min_by_key(|o| sf_game::buildings::engine_distance(o.cell, MONUMENT))
        .map(|o| o.cell)
        .unwrap();
    let collector = building(&mut world, 0x21, Cell::new(bush.x + 6, bush.y));
    // They stand by the collector (fixture: the walk from the monument is long).
    let door = world.rts.records[&collector].cell;
    for (k, &w) in ws.iter().enumerate() {
        let at = world.stand_near(w, Cell::new(door.x + 4 + k as u16, door.y + 4));
        let f = world.figure_mut(w).unwrap();
        f.cell = at;
        f.destination = at;
        assert!(world.employ(w, collector));
    }
    let changes = watch(&mut world, &ws, 2400);
    assert_eq!(world.figure(ws[0]).unwrap().job.task, 25);
    let picks = stays(&changes, 60);
    let drops = changes.iter().filter(|c| c.2 == 61 && c.3 == 51).count();
    println!(
        "collector by {bush:?}: picks {picks:?}, drops {drops}, food {}",
        food(&world)
    );
    // Kind 25's stroke is 65 * 14 / 10 = 91: eleven strokes reach 1000, the twelfth takes.
    assert!(
        !picks.is_empty() && picks.iter().all(|&n| n == 12 * 42),
        "{picks:?}"
    );
    assert!(drops > 0);
    assert_eq!(
        food(&world),
        10 * drops as u32,
        "fruit is delivered as 10 food"
    );
}

#[test]
fn the_shrine_worker_takes_aria() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 1);
    building(&mut world, 2, Cell::new(206, 300));
    let shrine = building(&mut world, 16, Cell::new(206, 280));
    let at = world.rts.records[&shrine].cell;
    // Greyfell has no Aria; one spring placed near the shrine (fixture).
    let amount = world.rts.catalog.as_ref().unwrap().object_amount[&0x500];
    let spring = Cell::new(at.x + 8, at.y + 4);
    let id = world.rts.objects.allocate().unwrap();
    world
        .rts
        .objects
        .resources
        .insert(id, ResourceObject::placed(0x500, spring, 0, amount));
    assert!(world.employ(ws[0], shrine));
    let changes = watch(&mut world, &ws, 1200);
    assert_eq!(world.figure(ws[0]).unwrap().job.task, 21);
    let takes = stays(&changes, 54);
    let aria = world.rts.stocks.get(1).amount(0, good::ARIA);
    println!("spring {amount} at {spring:?}: takes {takes:?}, aria {aria}");
    assert!(
        !takes.is_empty() && takes.iter().all(|&n| n == 6 * 42),
        "six runs of 4200 ms"
    );
    let drops = changes.iter().filter(|c| c.2 == 55).count() as u32;
    assert_eq!(aria, 10 * drops, "10 aria per load");
    // Aria regrows 1 % of 300 every 600 steps meanwhile.
    let left = world.rts.objects.resources[&id].amount;
    let taken = amount - 10 * takes.len() as u16;
    assert!(left >= taken && left <= taken + 6, "10 per take: {left}");
}

#[test]
fn a_forge_has_work_while_a_unit_that_needs_it_is_trained() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 1);
    let monument = world.rts.monument_at(MONUMENT).unwrap();
    let forge = building(&mut world, 75, Cell::new(206, 280));
    assert!(world.employ(ws[0], forge));
    run(&mut world, 400);
    assert_eq!(
        world.figure(ws[0]).unwrap().job.id.0,
        119,
        "the smith waits for work"
    );
    assert!(!world.production_demand(forge));
    // The recruit (543) costs iron: its production sets the forge's flag (0x007028E5) and its
    // release clears it (0x00702A12).
    world.rts.stocks.get_mut(1).add(0, good::IRON, 50);
    let slot = world
        .queue_production(1, monument, ProductionItem::Unit(543))
        .unwrap();
    run(&mut world, 2);
    assert!(world.production_demand(forge), "the forge has work");
    let mut worked = false;
    let mut working_seen = false;
    let mut phase = (0u32, 0u16);
    for _ in 0..200 {
        run(&mut world, 1);
        if world.figure(ws[0]).unwrap().job.id.0 == 120 {
            worked = true;
            let d = world.building_data(forge);
            phase = (d.anim_start, d.anim_length);
            working_seen |= world.rts.records[&forge].flags
                & sf_game::rts::construction::building_flags::WORKING
                != 0;
        }
        if world
            .figure(slot)
            .is_some_and(|f| !f.has_flag(sf_game::figure::figure_flags::RESERVED_ONLY))
        {
            break;
        }
    }
    assert!(worked, "the smith works (120) while the flag is set");
    // The smith's work start writes **no** building phase: the x-data `0x25` / `0x20` pair
    // (0x006DACA0) is written by the carpenter, food and smelter searches only, so a forge's
    // movie runs on the clock (RACE-01-39); the food store's keeper writes it (the test above).
    assert_eq!(phase, (0, 0), "the smith leaves x-data 0x25/0x20 at 0");
    assert!(
        working_seen,
        "the forge shows its work while the smith works"
    );
    assert!(!world.production_demand(forge), "released: no work");
}

/// Ticks in which two of `ws` hold the same resource object (walking to it or working it).
fn shared_object_ticks(world: &mut World, ws: &[u16], ticks: u64) -> u32 {
    let mut n = 0;
    for _ in 0..ticks {
        run(world, 1);
        let mut held: Vec<u16> = ws
            .iter()
            .filter(|w| matches!(world.figure(**w).unwrap().job.id.0, 24 | 26 | 33 | 35 | 36))
            .map(|w| world.rts.workers[w].target)
            .filter(|t| *t != 0)
            .collect();
        held.sort_unstable();
        n += held.windows(2).filter(|p| p[0] == p[1]).count() as u32;
    }
    n
}

/// The nearest `count` resource objects of `kind` to `from` that hold a take or more.
fn blocks_near(world: &World, kind: sf_game::rts::Resource, from: Cell, count: usize) -> Vec<u16> {
    let mut blocks: Vec<(u16, u16)> = world
        .rts
        .objects
        .resources
        .iter()
        .filter(|(_, o)| sf_game::rts::Resource::of_type(o.kind) == Some(kind) && o.amount >= 10)
        .map(|(id, o)| (sf_game::buildings::engine_distance(o.cell, from), *id))
        .collect();
    blocks.sort_unstable();
    blocks.into_iter().take(count).map(|(_, id)| id).collect()
}

/// The owner's report (2026-11-15, r66 rts-r66 (a)): "five workers sent to different blocks end up
/// queueing at one block, especially right after a gathering building is built". The engine's
/// claim rule is one gatherer per object: an order or the search marks the chosen object
/// (x-data, 0x006EF320's "chosen by another gatherer" test) and the search skips marked ones.
/// Headless, no two workers ever hold the same object here - five single orders to five trees
/// and to five stone blocks, the click's "one object, the others the kind around it", and five
/// workers employed by a woodcutter's hut the moment it is finished. This pins that; the report
/// found no sim cause (it passes on the base).
#[test]
fn workers_sent_to_different_blocks_never_share_one() {
    use sf_game::rts::Resource;
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 5);
    // Five orders, five trees (every third nearest, so some stand side by side).
    let trees = blocks_near(&world, Resource::Tree, Cell::new(200, 295), 15);
    for (k, w) in ws.iter().enumerate() {
        assert!(world.order_gather(*w, trees[k * 3]));
    }
    assert_eq!(shared_object_ticks(&mut world, &ws, 900), 0, "five trees");
    // Five orders, five stone blocks.
    let stones = blocks_near(&world, Resource::Stone, Cell::new(194, 293), 5);
    for (w, id) in ws.iter().zip(&stones) {
        assert!(world.order_gather(*w, *id));
    }
    assert_eq!(shared_object_ticks(&mut world, &ws, 900), 0, "five stones");
    // The click: the first worker the object, the others the kind around its cell.
    let tree = blocks_near(&world, Resource::Tree, Cell::new(200, 293), 1)[0];
    let cell = world.rts.objects.resources[&tree].cell;
    for (k, w) in ws.iter().enumerate() {
        if k == 0 {
            world.order_gather(*w, tree);
        } else {
            world.order_gather_area(*w, cell, Resource::Tree);
        }
    }
    assert_eq!(
        shared_object_ticks(&mut world, &ws, 900),
        0,
        "the area click"
    );
}

#[test]
fn the_workers_of_a_finished_gathering_hut_never_share_a_block() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 5);
    world.rts.fast_build = false;
    let def = world.rts.catalog.as_ref().unwrap().buildings[&4].clone();
    for (g, n) in &def.cost {
        world.rts.stocks.get_mut(1).add(
            sf_game::rts::goods::side_of_race(def.race),
            *g,
            u32::from(*n) * 4,
        );
    }
    let at = (0..30u16)
        .flat_map(|r| (0..=2 * r).flat_map(move |dy| (0..=2 * r).map(move |dx| (r, dx, dy))))
        .map(|(r, dx, dy)| Cell::new(200 + dx - r, 290 + dy - r))
        .find(|c| world.site_free(4, *c, 0))
        .expect("a site for the woodcutter's hut");
    world.place_building(1, 4, at, 0, &ws).unwrap();
    assert_eq!(shared_object_ticks(&mut world, &ws, 3000), 0);
}

/// F3-15 / G2-5 (lane freefix2-final): a killed worker's place at its building is free at once,
/// so the building's count is its **living** workers and a replacement can take the place; a
/// staffed mine still delivers iron. Before: the count stayed at 4/5 with the miners dead, the
/// mine took no replacement and delivered nothing (pt-free3 F3-12/F3-15).
///
/// The engine's count is only ever lowered by the leave path (0x006E5370 -> 0x006C6280,
/// RTS-01-20; `assault`'s crew-out uses the same), and our death path never ran it.
#[test]
fn a_killed_miners_place_is_free_for_a_replacement() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 6);
    let vein = world
        .rts
        .objects
        .resources
        .values()
        .filter(|o| (0x600..0x680).contains(&o.kind))
        .min_by_key(|o| sf_game::buildings::engine_distance(o.cell, MONUMENT))
        .map(|o| o.cell)
        .unwrap();
    let mine = building(&mut world, 14, Cell::new(vein.x + 5, vein.y + 5));
    for w in &ws[..4] {
        assert!(world.employ(*w, mine), "the miner {w} works the mine");
    }
    assert_eq!(world.rts.records[&mine].workers, 4, "four miners staffed");
    // Two of the miners are killed in the field.
    world.deal_damage(0, ws[0], 0x7FFF);
    world.deal_damage(0, ws[1], 0x7FFF);
    assert!(
        world
            .figure(ws[0])
            .is_some_and(|f| f.has_flag(sf_game::figure::figure_flags::DEAD)),
        "the miner died"
    );
    assert_eq!(
        world.rts.records[&mine].workers, 2,
        "a dead miner's place is free again (the count is its living workers)"
    );
    assert_eq!(
        world.figure(ws[0]).map(|f| f.building),
        Some(0),
        "the dead figure holds no workplace"
    );
    // The two left deliver iron to the monument.
    let mut iron = 0u32;
    for _ in 0..40 {
        watch(&mut world, &ws[2..4], 100);
        for e in world.rts.take_events() {
            if let RtsEvent::Delivered {
                good: g, amount, ..
            } = e
            {
                if g == good::IRON {
                    iron += amount;
                }
            }
        }
    }
    assert!(
        iron > 0,
        "a staffed mine delivers iron even after two of its miners were killed: {iron}"
    );
    // An idle worker takes the freed place through the player's own order, and the good keeps
    // coming.
    assert!(
        world.employ(ws[4], mine),
        "the replacement takes a free place"
    );
    assert_eq!(world.rts.records[&mine].workers, 3);
    let mut more = 0u32;
    for _ in 0..20 {
        watch(&mut world, &ws[2..5], 100);
        for e in world.rts.take_events() {
            if let RtsEvent::Delivered {
                good: g, amount, ..
            } = e
            {
                if g == good::IRON {
                    more += amount;
                }
            }
        }
    }
    assert!(more > 0, "the replacement mines on: {more}");
}

/// RTS-01-68: the go-to-work command's validator (0x006F9CB3) answers before the command cancels
/// the worker's activity (0x006FD4C7), so an order onto a full building changes nothing: the
/// worker keeps its workplace and both crews stay as they were. Through the command path.
#[test]
fn an_order_onto_a_full_building_leaves_the_worker_at_its_workplace() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 4);
    building(&mut world, 2, Cell::new(206, 300));
    let farm = building(&mut world, 12, Cell::new(206, 280));
    let store = building(&mut world, 8, Cell::new(214, 290));
    let max = world.rts.records[&store].max_workers;
    assert!(max >= 1, "the store takes workers");
    // The crew of the store is filled by worker 0 (and any others) up to its maximum.
    assert!(
        usize::from(max) < ws.len(),
        "the store's crew fits the spare workers"
    );
    for &w in ws[1..].iter().take(usize::from(max)) {
        assert!(world.employ(w, store));
    }
    assert!(world.employ(ws[0], farm));
    let farm_crew = world.rts.records[&farm].workers;
    let store_crew = world.rts.records[&store].workers;
    assert_eq!(store_crew, max, "the store is full");
    // The player right-clicks the full store with worker 1 selected.
    let answer = sf_game::Command::Employ {
        figure: ws[0],
        building: store,
    }
    .apply(&mut world);
    assert!(matches!(answer, sf_game::CommandResult::Issued(false)));
    assert_eq!(world.figure(ws[0]).unwrap().building, farm);
    assert_eq!(world.rts.records[&farm].workers, farm_crew);
    assert_eq!(world.rts.records[&store].workers, store_crew);
}

/// econ12 (b): the queue, the artisan and the work animation are per building. Two food stores
/// stand by the farm and each holds two loads (a fixture, as above); only one has a keeper.
/// The keeper works **its own** store's loads, that store shows it works (flag 4, its own phase
/// key `0x25`) and pays ten a load; the other store keeps both its loads untouched, never shows
/// work and its phase stays 0 - one staffed store neither animates another nor empties its
/// queue. src: 0x006E9EA0 / 0x006E9F90 read the *figure's* building, 0x006C85A0 / 0x006C6170
/// set and clear flag 4 on it, and the draw reads that record's own `0x25` (0x0089D5D0).
#[test]
fn two_food_stores_keep_their_queue_and_work_apart() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let ws = workers(&mut world, 2);
    building(&mut world, 2, Cell::new(206, 300));
    let farm = building(&mut world, 12, Cell::new(206, 280));
    let staffed = building(&mut world, 8, Cell::new(214, 290));
    let idle = building(&mut world, 8, Cell::new(196, 296));
    for store in [staffed, idle] {
        let d = sf_game::buildings::engine_distance(
            world.rts.records[&farm].cell,
            world.rts.records[&store].cell,
        );
        assert!(d <= 25, "a store stands within 25 of the farm: {d}");
        world.rts.building_data.entry(store).or_default().loads = 2;
    }
    assert!(world.employ(ws[0], staffed));
    let working = |w: &World, b: u16| {
        w.rts.records[&b].flags & sf_game::rts::construction::building_flags::WORKING != 0
    };
    let (mut rises, mut idle_worked, mut idle_loads_low) = (0u32, false, u16::MAX);
    let mut was = false;
    let food0 = food(&world);
    for _ in 0..1500 {
        run(&mut world, 1);
        let now = working(&world, staffed);
        if now && !was {
            rises += 1;
        }
        was = now;
        if working(&world, idle) {
            idle_worked = true;
        }
        idle_loads_low = idle_loads_low.min(world.building_data(idle).loads);
    }
    println!(
        "staffed {:?} loads {} food {}, idle {:?} loads {} phase {}; rises {rises}",
        world.rts.records[&staffed].cell,
        world.building_data(staffed).loads,
        food(&world),
        world.rts.records[&idle].cell,
        world.building_data(idle).loads,
        world.building_data(idle).anim_start,
    );
    assert!(rises >= 2, "the staffed store works each of its loads");
    assert_eq!(world.building_data(staffed).loads, 0, "its queue empties");
    assert!(
        world.building_data(staffed).anim_start > 0,
        "the staffed store's own work phase is written"
    );
    assert_eq!(
        food(&world) - food0,
        20,
        "ten food a load, all at the staffed store"
    );
    assert!(!idle_worked, "the unstaffed store never shows it works");
    assert_eq!(world.building_data(idle).loads, 2, "its queue is untouched");
    assert_eq!(idle_loads_low, 2, "not one load left it");
    assert_eq!(
        world.building_data(idle).anim_start,
        0,
        "its phase is never written"
    );
}
