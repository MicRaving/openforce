// SPDX-License-Identifier: GPL-3.0-or-later
//! The worker's dwell at a building's door (RACE-009, RACE-01-37): the arrival handler of job 13
//! (0x007693A0) sends a worker into a completed building of the door types (0x006C7530) with job
//! 68, whose setup (0x006E25A0) counts `SpecialWalkJobDuration * 10 / 1000` ticks; any other
//! building starts the work at once. Corpus test: skips without the install.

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
use sf_game::rts::{ProductionItem, RtsCatalog, RtsState};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, StarterKit, World};

const MONUMENT: Cell = Cell::new(194, 293);

/// The building types the engine's door test accepts (0x006C7530's case list).
const DOOR_TYPES: [u8; 29] = [
    0x05, 0x06, 0x08, 0x0f, 0x11, 0x1a, 0x22, 0x24, 0x2e, 0x2f, 0x30, 0x34, 0x35, 0x37, 0x3e, 0x3f,
    0x42, 0x44, 0x46, 0x4b, 0x4f, 0x53, 0x5a, 0x5b, 0x5d, 0x5e, 0x60, 100, 0x89,
];

fn catalog() -> Option<RtsCatalog> {
    let install = install_root()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Some(RtsCatalog::from_database(&db))
}

/// The data's duration is non-zero for exactly the building types of the engine's door test, in
/// the three durations the data has (3000, 4000 and 5000 / 5500 ms).
#[test]
fn the_duration_is_set_for_exactly_the_door_types() {
    let Some(cat) = catalog() else {
        println!("skip: install absent");
        return;
    };
    for id in DOOR_TYPES {
        let def = &cat.buildings[&id];
        assert!(def.door_ms > 0, "door type {id} has no duration");
    }
    // The data names one more building with a duration (type 18, 4000 ms) that the door test
    // does not accept: its duration is never read at a door.
    let extra: Vec<u8> = cat
        .buildings
        .iter()
        .filter(|(id, d)| d.door_ms > 0 && !DOOR_TYPES.contains(id))
        .map(|(id, _)| *id)
        .collect();
    assert_eq!(extra, vec![18]);
}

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

fn building(world: &mut World, kind: u8, near: Cell) -> Option<u16> {
    place_kind(world, kind, near, true)
}

/// A building site: the footprint, the cost paid, no strokes done (kind 2's site is a build
/// order's target).
fn site(world: &mut World, kind: u8, near: Cell) -> Option<u16> {
    place_kind(world, kind, near, false)
}

fn place_kind(world: &mut World, kind: u8, near: Cell, complete: bool) -> Option<u16> {
    world.rts.fast_build = true;
    world.rts.dev_ignore_requirements.insert(1);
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
                    let b = match world.place_building(1, kind, at, 0, &[]) {
                        Ok(b) => b,
                        Err(e) => {
                            println!("place {kind}: {e:?}");
                            return None;
                        }
                    };
                    if complete {
                        world.complete_building(b);
                    }
                    return Some(b);
                }
            }
        }
    }
    None
}

/// The ticks a worker spends in job 68 on its way to a building of `kind` (`None`: it never
/// entered job 68).
fn dwell_at(kind: u8, near: Cell) -> Option<u64> {
    let mut world = greyfell()?;
    let monument = world.rts.monument_at(MONUMENT).unwrap();
    world.claim_monument(1, monument).unwrap();
    let worker = world
        .queue_production(1, monument, ProductionItem::Worker)
        .unwrap();
    for _ in 0..100 {
        world.step(&mut GridPlanner);
    }
    building(&mut world, 2, Cell::new(206, 300)).unwrap();
    let target = building(&mut world, kind, near).unwrap();
    assert!(world.employ(worker, target), "the worker goes to {kind}");
    let (mut since, mut spent) = (None, None);
    for _ in 0..1500 {
        world.step(&mut GridPlanner);
        let job = world.figure(worker).unwrap().job.id.0;
        match (job, since) {
            (68, None) => since = Some(world.tick),
            (j, Some(s)) if j != 68 => {
                spent = Some(world.tick - s);
                break;
            }
            _ => {}
        }
    }
    spent
}

/// FIG-JOB-58 (0x007693A0 case 15 -> 68): a cattle breeder that carried meat to
/// the food store walks home (15) and goes in at its farm's door (68) before feeding again —
/// on Greyfell with the real catalog, the store within the search radius of the farm.
#[test]
fn a_breeder_walking_home_goes_in_at_the_farm_door() {
    if greyfell().is_none() {
        println!("skip: install or corpus absent");
        return;
    }
    let mut world = greyfell().unwrap();
    let monument = world.rts.monument_at(MONUMENT).unwrap();
    world.claim_monument(1, monument).unwrap();
    let worker = world
        .queue_production(1, monument, ProductionItem::Worker)
        .unwrap();
    for _ in 0..100 {
        world.step(&mut GridPlanner);
    }
    let farm = building(&mut world, 6, Cell::new(186, 300)).unwrap();
    // The store must stand within the breeder's search radius (25) of the farm's actual
    // cell, wherever the placement search put the farm.
    let farm_cell = world.rts.records[&farm].cell;
    let store = building(&mut world, 8, farm_cell).unwrap();
    let store_cell = world.rts.records[&store].cell;
    assert!(
        sf_game::buildings::engine_distance(farm_cell, store_cell) <= 25,
        "farm {farm_cell:?} store {store_cell:?} out of the breeder's radius"
    );
    assert!(world.employ(worker, farm), "the worker breeds at the farm");

    // Record the job-id transitions until the breeder, having fed and carried meat to the
    // store (9 -> 11), walked home (15), went in (68) and feeds again (135). The hire's own
    // door entry (13 -> 68) comes first and does not count.
    let mut seen: Vec<u16> = Vec::new();
    let mut last = 0u16;
    let (mut walked_home, mut went_in) = (false, false);
    for _ in 0..60_000u32 {
        world.step(&mut GridPlanner);
        let f = world.figure(worker).unwrap();
        let job = f.job.id.0;
        if job != last {
            seen.push(job);
            last = job;
        }
        if job == 15 {
            walked_home = true;
        } else if walked_home && job == 68 {
            went_in = true;
        } else if went_in && job == 135 {
            break;
        }
    }
    assert!(
        went_in,
        "the breeder went in at the farm door after walking home; transitions: {seen:?} (store {store})"
    );
    assert_eq!(
        world.figure(worker).unwrap().building,
        farm,
        "still the farm's breeder"
    );
}

/// A food store (type 8: 3000 ms) takes 30 ticks at its door; a farm (type 12) has no door and
/// no job 68.
#[test]
fn a_worker_goes_in_for_the_data_duration_at_a_door_building_only() {
    if greyfell().is_none() {
        println!("skip: install or corpus absent");
        return;
    }
    assert_eq!(dwell_at(8, Cell::new(214, 290)), Some(30), "food store");
    assert_eq!(dwell_at(12, Cell::new(206, 280)), None, "farm");
}

/// Every door type that takes a worker spends exactly its data duration (`SpecialWalkJobDuration *
/// 10 / 1000` ticks) in job 68; type 18, which has a duration the door test does not accept, has
/// no dwell (the review of RACE-009).
#[test]
fn every_door_type_dwells_for_its_data_duration_and_type_18_not_at_all() {
    if greyfell().is_none() {
        println!("skip: install or corpus absent");
        return;
    }
    let cat = catalog().unwrap();
    let near = Cell::new(214, 290);
    let mut checked = 0;
    for kind in DOOR_TYPES {
        let want = u64::from(cat.buildings[&kind].door_ms) * 10 / 1000;
        let Some(mut world) = greyfell() else { return };
        let monument = world.rts.monument_at(MONUMENT).unwrap();
        world.claim_monument(1, monument).unwrap();
        let worker = world
            .queue_production(1, monument, ProductionItem::Worker)
            .unwrap();
        for _ in 0..100 {
            world.step(&mut GridPlanner);
        }
        let Some(target) = building(&mut world, kind, near) else {
            println!("type {kind}: not placeable here");
            continue;
        };
        if !world.employ(worker, target) {
            println!("type {kind}: no worker takes it");
            continue;
        }
        let mut spent = None;
        let mut since = None;
        for _ in 0..1500 {
            world.step(&mut GridPlanner);
            let job = world.figure(worker).unwrap().job.id.0;
            match (job, since) {
                (68, None) => since = Some(world.tick),
                (j, Some(s)) if j != 68 => {
                    spent = Some(world.tick - s);
                    break;
                }
                _ => {}
            }
        }
        assert_eq!(spent, Some(want), "type {kind}");
        checked += 1;
    }
    println!("{checked} door types checked");
    assert!(checked > 0);
    // Type 18 (a duration in the data, no door in the engine) is not taken by this race's worker at\n    // all; the gate itself is the engine's list.\n    assert_eq!(sf_game::rts::workers::DOOR_TYPES, DOOR_TYPES);\n    assert!(!sf_game::rts::workers::DOOR_TYPES.contains(&18));\n    assert!(cat.buildings[&18].door_ms > 0);
}

/// The keeper of a food store ordered away comes out of the door first (RACE-01-38): job 69 with
/// the store as its target for the store's door dwell (0x006E4440 starts it, 0x006E2640 counts
/// the same `SpecialWalkJobDuration`), already a plain worker that no longer counts at the store;
/// the walk it was given waits for the dwell's last tick (`may_switch`) and then starts. A
/// worker ordered away on its walk to the store (job 13, not inside) walks at once.
#[test]
fn a_keeper_ordered_away_comes_out_of_the_door_before_it_walks() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let monument = world.rts.monument_at(MONUMENT).unwrap();
    world.claim_monument(1, monument).unwrap();
    let worker = world
        .queue_production(1, monument, ProductionItem::Worker)
        .unwrap();
    for _ in 0..100 {
        world.step(&mut GridPlanner);
    }
    let store = building(&mut world, 8, Cell::new(214, 290)).unwrap();
    // Back where it came from: a cell the worker has walked from.
    let away = world.figure(worker).unwrap().cell;
    assert!(world.employ(worker, store));
    let anchor = world.rts.records[&store].cell;
    let mut prev = world.figure(worker).unwrap().cell;
    let mut seen = None;
    for _ in 0..1500 {
        world.step(&mut GridPlanner);
        let f = world.figure(worker).unwrap();
        if seen.is_none() && f.job.id.0 == 68 {
            // The engine's job-68 setup also writes the figure's cell onto the building's anchor
            // (0x006E25A0 -> 0x00702CD6 -> 0x00700560); ours keeps it where it walked to, the start
            // of the drawn way in (RTS-01-97, our deviation: the free game's fights shifted when a
            // worker was moved off its walk cell there, and the drawn walk is the same).
            assert_eq!(f.cell, prev, "no teleport onto the anchor at the door");
            seen = Some(f.cell);
        }
        prev = f.cell;
        if f.job.id.0 == 56 {
            break;
        }
    }
    let door = seen.expect("the way in was entered");
    assert!(door.x.abs_diff(anchor.x) <= 2 && door.y.abs_diff(anchor.y) <= 2);
    assert_eq!(
        world.figure(worker).unwrap().job.id.0,
        56,
        "the keeper is inside"
    );
    assert!(world.issue(
        worker,
        sf_game::Order::Walk {
            to: away,
            run: false
        },
        sf_game::OrderMode::Now
    ));
    let f = world.figure(worker).unwrap();
    assert_eq!(f.job.id.0, 69, "out through the door");
    assert_eq!((f.job.target.kind, f.job.target.index), (2, store));
    assert_eq!(f.building, 0, "a plain worker at once");
    assert_eq!(world.rts.records[&store].workers, 0);
    let (mut out, start) = (None, world.tick);
    for _ in 0..200 {
        world.step(&mut GridPlanner);
        if world.figure(worker).unwrap().job.id.0 != 69 {
            out = Some(world.tick - start);
            break;
        }
    }
    // The dwell is 30 ticks. The engine's gate refuses 69 at every countdown, so the order
    // waits out the dwell: 69's handler ends into job 1 and the walk switches in next pass.
    assert_eq!(out, Some(30), "the order waited for the door");
    let from = world.figure(worker).unwrap().cell;
    for _ in 0..40 {
        world.step(&mut GridPlanner);
    }
    let f = world.figure(worker).unwrap();
    assert_ne!(f.cell, from, "and then it walks (job {})", f.job.id.0);
}

/// A keeper whose building is at 0 life (falling, destroyed) does not walk out (the leave
/// handlers' `+0x11 != 0` test, 0x006E4440): it is put on the free place at the door at once
/// (0x0074E9A0 / 0x00702CD6) and the order starts in the same tick - job 69 never runs.
#[test]
fn a_keeper_leaves_a_falling_store_at_once() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let monument = world.rts.monument_at(MONUMENT).unwrap();
    world.claim_monument(1, monument).unwrap();
    let worker = world
        .queue_production(1, monument, ProductionItem::Worker)
        .unwrap();
    for _ in 0..100 {
        world.step(&mut GridPlanner);
    }
    let store = building(&mut world, 8, Cell::new(214, 290)).unwrap();
    let away = world.figure(worker).unwrap().cell;
    assert!(world.employ(worker, store));
    for _ in 0..1500 {
        world.step(&mut GridPlanner);
        if world.figure(worker).unwrap().job.id.0 == 56 {
            break;
        }
    }
    assert_eq!(
        world.figure(worker).unwrap().job.id.0,
        56,
        "the keeper is inside"
    );
    let anchor = world.rts.records[&store].cell;
    let old = world.figure(worker).unwrap().cell;
    // The building's life word (engine +0x11) goes to 0: it is falling.
    world.rts.records.get_mut(&store).unwrap().health = 0;
    assert!(world.issue(
        worker,
        sf_game::Order::Walk {
            to: away,
            run: false
        },
        sf_game::OrderMode::Now
    ));
    let f = world.figure(worker).unwrap();
    assert_ne!(f.job.id.0, 69, "no walk out of a dead building");
    assert_eq!(f.building, 0);
    let cell = f.cell;
    assert_ne!(cell, old, "off the work bone cell");
    assert!(cell.x.abs_diff(anchor.x) <= 10 && cell.y.abs_diff(anchor.y) <= 10);
    let c = world.grid.cell(cell).unwrap();
    assert!(c.path_bits != 0 && c.sector == world.grid.sector(anchor));
    // No other figure stands there.
    assert!(!world
        .figures()
        .any(|(i, g)| i != worker && !g.is_free() && g.cell == cell));
    world.step(&mut GridPlanner);
    assert_eq!(
        world.figure(worker).unwrap().job.id.0,
        38,
        "the order starts at once"
    );
}

/// A keeper whose store is destroyed through the owner's button (the fall, RTS-01-98) is thrown
/// out at once: the building's life goes to 0 first (0x006C6240, so the leave's `+0x11 != 0` test
/// fails) and the crew is put on the free place at the door (0x0074E9A0 / 0x00702CD6) - no job
/// 69.
#[test]
fn a_store_that_falls_throws_its_keeper_out_at_the_door() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let monument = world.rts.monument_at(MONUMENT).unwrap();
    world.claim_monument(1, monument).unwrap();
    let worker = world
        .queue_production(1, monument, ProductionItem::Worker)
        .unwrap();
    for _ in 0..100 {
        world.step(&mut GridPlanner);
    }
    let store = building(&mut world, 8, Cell::new(214, 290)).unwrap();
    assert!(world.employ(worker, store));
    for _ in 0..1500 {
        world.step(&mut GridPlanner);
        if world.figure(worker).unwrap().job.id.0 == 56 {
            break;
        }
    }
    assert_eq!(
        world.figure(worker).unwrap().job.id.0,
        56,
        "the keeper is inside"
    );
    let anchor = world.rts.records[&store].cell;
    let old = world.figure(worker).unwrap().cell;
    assert!(
        world.destroy_own_building(1, store),
        "the owner may raze it"
    );
    let f = world.figure(worker).unwrap();
    assert_ne!(f.job.id.0, 69, "no walk out of a falling building");
    assert_eq!(f.building, 0);
    let cell = f.cell;
    assert_ne!(cell, old, "off the work bone cell");
    let c = world.grid.cell(cell).unwrap();
    assert!(c.path_bits != 0);
    assert!(c.sector == world.grid.sector(anchor));
    assert!(cell.x.abs_diff(anchor.x) <= 10 && cell.y.abs_diff(anchor.y) <= 10);
    assert!(!world
        .figures()
        .any(|(i, g)| i != worker && !g.is_free() && g.cell == cell));
}

/// A keeper ordered to build walks out of its store first (RACE-01-38): the leave starts job 69,
/// and the build walk (job 17) waits in the pending record - the same slot a player's walk uses -
/// so it starts only in the turn that finds job 69's countdown below 2 (`may_switch`). Before,
/// the build order cancelled the leave in the same tick and the worker was never seen walking out.
#[test]
fn a_keeper_ordered_to_build_walks_out_of_the_store_first() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let monument = world.rts.monument_at(MONUMENT).unwrap();
    world.claim_monument(1, monument).unwrap();
    let worker = world
        .queue_production(1, monument, ProductionItem::Worker)
        .unwrap();
    for _ in 0..100 {
        world.step(&mut GridPlanner);
    }
    let store = building(&mut world, 8, Cell::new(214, 290)).unwrap();
    assert!(world.employ(worker, store));
    for _ in 0..1500 {
        world.step(&mut GridPlanner);
        if world.figure(worker).unwrap().job.id.0 == 56 {
            break;
        }
    }
    assert_eq!(
        world.figure(worker).unwrap().job.id.0,
        56,
        "the keeper is inside"
    );
    let before = world.figure(worker).unwrap().cell;
    let target = site(&mut world, 2, Cell::new(206, 300)).unwrap();
    world.order_build(&[worker], target);
    let f = world.figure(worker).unwrap();
    assert_eq!(f.job.id.0, 69, "out of the store first");
    assert_eq!((f.job.target.kind, f.job.target.index), (2, store));
    assert_eq!(f.next_job.id.0, 17, "the build walk waits");
    assert_eq!(f.building, target);
    assert_ne!(f.cell, before, "off the work bone cell");
    let start = world.tick;
    let mut switched = None;
    for _ in 0..150 {
        world.step(&mut GridPlanner);
        let job = world.figure(worker).unwrap().job.id.0;
        if job != 69 {
            switched = Some((world.tick - start, job));
            break;
        }
    }
    let (after, job) = switched.expect("the build walk starts");
    assert!(
        (28..=31).contains(&after),
        "the way out held the build order {after} ticks"
    );
    assert_eq!(job, 17, "then the builder walks to the site");
    assert_eq!(world.figure(worker).unwrap().job.target.index, target);
}

/// A keeper sent to work at another building walks out of the old one first: job 69 for the old
/// building, its walk to the new door (job 13) in the pending record, the new place already
/// counted. Before, the employment cancelled the leave and the worker walked off from the work
/// bone without the way-out clip.
#[test]
fn a_keeper_sent_to_work_elsewhere_walks_out_of_the_old_store_first() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let monument = world.rts.monument_at(MONUMENT).unwrap();
    world.claim_monument(1, monument).unwrap();
    let worker = world
        .queue_production(1, monument, ProductionItem::Worker)
        .unwrap();
    for _ in 0..100 {
        world.step(&mut GridPlanner);
    }
    let store = building(&mut world, 8, Cell::new(214, 290)).unwrap();
    assert!(world.employ(worker, store));
    for _ in 0..1500 {
        world.step(&mut GridPlanner);
        if world.figure(worker).unwrap().job.id.0 == 56 {
            break;
        }
    }
    assert_eq!(
        world.figure(worker).unwrap().job.id.0,
        56,
        "the keeper is inside"
    );
    let sawmill = building(&mut world, 5, Cell::new(204, 300)).unwrap();
    assert!(
        world.employ(worker, sawmill),
        "the sawmill takes the keeper"
    );
    let f = world.figure(worker).unwrap();
    assert_eq!(f.job.id.0, 69, "out of the store first");
    assert_eq!(
        f.job.target.index, store,
        "the way out names the old building"
    );
    assert_eq!(f.next_job.id.0, 13, "the walk to the new door waits");
    assert_eq!(f.next_job.target.index, sawmill);
    assert_eq!(f.building, sawmill, "the new place is counted");
    assert_eq!(world.rts.records[&store].workers, 0);
    assert_eq!(world.rts.records[&sawmill].workers, 1);
    let start = world.tick;
    let mut switched = None;
    for _ in 0..150 {
        world.step(&mut GridPlanner);
        let job = world.figure(worker).unwrap().job.id.0;
        if job != 69 {
            switched = Some((world.tick - start, job));
            break;
        }
    }
    let (after, job) = switched.expect("the way out ends");
    assert!(
        (28..=31).contains(&after),
        "the way out held the employment {after} ticks"
    );
    // The engine's gate refuses job 69 at every countdown (0x006E2A50), so the waiting walk
    // to work cannot switch out of it directly: 69's handler ends into the idle (job 1,
    // 0x006E8AE0) and the pending 13 applies on the next pass.
    assert_eq!(
        job, 1,
        "69 ends in the idle, the switch gate refusing 69 itself"
    );
    for _ in 0..10 {
        world.step(&mut GridPlanner);
        if world.figure(worker).unwrap().job.id.0 == 13 {
            break;
        }
    }
    assert_eq!(world.figure(worker).unwrap().job.id.0, 13);
    assert_eq!(world.figure(worker).unwrap().job.target.index, sawmill);
}
