// SPDX-License-Identifier: GPL-3.0-or-later
//! The global build menu's crew: a site takes the placement's workers and then its owner's idle
//! workers **up to its worker places**.
//!
//! The owner's finding (WP-r46 buildq-r46, re-reported r63 and r64): "The global build menu
//! queues successfully but still doesn't delegate the maximum number of workers; only one per
//! building." The r63/r64 defect was the old `max_workers.max(1)` belt, which capped a menu
//! placement at one worker for the 136 of 207 kinds whose 2029 `MaxWorkers` is 0 (every
//! headquarters, every tower). The original caps nothing for an unfinished site by *selection*
//! (RTS-01-37: 0x006FBE11 sends job 17 to every worker of the player's selection), so the menu's
//! crew is the selected workers plus the **idle** ones (`World::nearest_idle_workers`) - and the
//! site cannot take more than its worker places: the record's `+0x32`, stamped at placement with
//! the type's `MaxWorkers` (0x006D6A80 -> 0x006C8660 -> 0x006684E0), which the engine's own count
//! stops at (0x006C6A80) and which `building_has_free_capacity` (0x006C76D0) reads. The r64 build
//! filled with every idle worker, so a hut whose five places were full kept taking more (the
//! owner's r65 report: "workers get send to a building under construction that cannot take more
//! workers, only fill until the maximum amount"). A kind with `MaxWorkers` 0 has no places at all
//! (the validator 0x006F9CB3 tests capacity only for a complete building), so its site stays
//! uncapped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::panic
)]

mod common;

use std::collections::VecDeque;
use std::sync::Arc;

use sf_game::rts::RtsCatalog;
use sf_game::{Cell, Figure, World};

/// A worker of the player, idle, standing at `cell`.
fn spawn_idle_worker(world: &mut World, cell: Cell) -> u16 {
    let mut f = Figure {
        owner: 1,
        race: 1,
        cell,
        ..Figure::default()
    };
    f.job.id = sf_game::job::JobId::NOTHING;
    f.job.task = sf_game::rts::task::WORKER;
    let slot = world.free_slot().unwrap();
    world.insert(slot, f);
    slot
}

/// A Greyfell world with the RTS catalog, full stock, and `n` idle workers in a row.
fn world_with_idle_workers(n: u16) -> Option<(World, Vec<u16>)> {
    let install = common::install_root()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = RtsCatalog::from_database(&db);
    let mut world = World::new(common::greyfell_grid()?, common::job_table(&install));
    world.rts.catalog = Some(Arc::new(catalog));
    // The footprints give a site its entry cells = its builder places (O5-21).
    world.rts.footprints = Some(Arc::new(
        sf_game::footprint::FootprintCatalog::from_database(&db),
    ));
    let side = sf_game::rts::goods::side_of_race(1);
    let stock = world.rts.stocks.get_mut(1);
    for g in 0..8u8 {
        stock.add(side, g, 100_000);
    }
    let mut workers = Vec::new();
    for k in 0..n {
        let at = Cell::new(180 + k, 275);
        workers.push(spawn_idle_worker(&mut world, at));
    }
    Some((world, workers))
}

/// The builders of `building`: the figures attached to it that walk to build or build.
fn builders_of(world: &World, building: u16) -> Vec<u16> {
    world
        .figures()
        .filter(|(_, f)| {
            f.building == building
                && (f.job.id == sf_game::rts::workers::jobs::BUILDER_WALK
                    || f.job.id == sf_game::rts::workers::jobs::BUILDER_BUILD)
        })
        .map(|(i, _)| i)
        .collect()
}

/// The first cell near the test's base where a building of `kind` fits (the footprints are loaded,
/// so a placement must stand on free ground).
fn free_site(world: &World, kind: u8) -> Cell {
    for r in 0..30u16 {
        for dy in 0..=2 * r {
            for dx in 0..=2 * r {
                let at = Cell::new(200 + dx - r, 280 + dy - r);
                if world.site_free(kind, at, 0) {
                    return at;
                }
            }
        }
    }
    panic!("no site for building {kind}");
}

/// The whole menu crew, as the app forms it (`Game::site_workers` with nothing selected): the
/// player's idle workers nearest the site first, up to the kind's worker places
/// (`World::kind_max_workers`; 0 means the kind has no place to fill and the site is not capped).
fn menu_crew(world: &World, kind: u8, site: Cell) -> Vec<u16> {
    let room = sf_game::rts::construction::site_room(0, world.kind_crew(kind));
    world.nearest_idle_workers(1, site, room)
}

/// O5-21 (owner 2026-11-22, rtsfix13-final): the original's builder places are the site's entry
/// cells (0x006E4240 / 0x006D9EC0), a per-footprint number: the crossbow tower (kind 13) has 6,
/// where the data's `WorkerPlaces` 1 (rtsfix12's reading) gave 1 builder - the owner counts 4 to 6
/// at a tower. The menu offers 6 of the nine idle workers.
#[test]
fn a_tower_site_takes_its_entry_cells_not_every_idle_worker() {
    let Some((mut world, workers)) = world_with_idle_workers(9) else {
        println!("skip: install or corpus absent");
        return;
    };
    let def = world
        .rts
        .catalog
        .as_ref()
        .and_then(|c| c.buildings.get(&13))
        .expect("the crossbow tower's row");
    assert_eq!(
        def.max_workers, 0,
        "the tower's MaxWorkers is 0 in the data"
    );

    // The owner's state: the workers stand idle, nothing selected.
    let site = Cell::new(200, 280);
    let crew = menu_crew(&world, 13, site);
    assert_eq!(
        world.kind_crew(13),
        6,
        "the tower's crew is its entry cells"
    );
    assert_eq!(crew.len(), 6, "six workers are offered, not all nine");
    let placed = world.place_building(1, 13, site, 0, &crew).expect("place");
    assert_eq!(builders_of(&world, placed).len(), 6);
    assert_eq!(workers.len(), 9);
    assert_eq!(world.site_crew(placed, 13), 6, "the placed site agrees");
}

/// The top-up is **continuous**: a worker that goes idle after the placement joins the unfinished
/// site, and the site takes every idle one until it is done (RTS-01-37, ours - the owner asked
/// for the fill).
#[test]
fn a_worker_that_idles_later_joins_the_site() {
    let Some((mut world, workers)) = world_with_idle_workers(1) else {
        println!("skip: install or corpus absent");
        return;
    };
    // A site with a crew of five (the hut), placed with the one idle worker.
    let site = free_site(&world, 4);
    let placed = world
        .place_building(1, 4, site, 0, &menu_crew(&world, 4, site))
        .expect("place");
    assert_eq!(builders_of(&world, placed).len(), 1, "one worker builds");
    // Three more workers go idle later; the top-up sends them to the running site.
    for k in 0..3u16 {
        let w = spawn_idle_worker(&mut world, Cell::new(181 + k, 275));
        assert!(!workers.contains(&w));
    }
    let mut planner = sf_game::GridPlanner;
    for _ in 0..5 {
        world.step(&mut planner);
    }
    assert_eq!(
        builders_of(&world, placed).len(),
        4,
        "every worker that went idle joined the unfinished site"
    );
}

/// A waiting shift-queued plan holds the top-up back (orders12): the worker that goes idle stays
/// free for the plan instead of joining the unfinished site in the same tick; with the hold
/// released the site takes it.
#[test]
fn a_queued_plan_holds_the_top_up_back() {
    let Some((mut world, _)) = world_with_idle_workers(1) else {
        println!("skip: install or corpus absent");
        return;
    };
    let site = free_site(&world, 4);
    let placed = world
        .place_building(1, 4, site, 0, &menu_crew(&world, 4, site))
        .expect("place");
    let late = spawn_idle_worker(&mut world, Cell::new(181, 275));
    world.rts.top_up_hold = true;
    let mut planner = sf_game::GridPlanner;
    for _ in 0..5 {
        world.step(&mut planner);
    }
    assert!(
        !builders_of(&world, placed).contains(&late),
        "the held worker stays free for the queue"
    );
    world.rts.top_up_hold = false;
    for _ in 0..5 {
        world.step(&mut planner);
    }
    assert!(builders_of(&world, placed).contains(&late));
}

/// A site fills up to its builder places = its entry cells (O5-21): the hut (kind 4) has 16, more
/// than the eight idle workers, so all eight build - not the five of its 2029 `MaxWorkers`, which
/// is a finished building's worker count (0x006C6A80), not the site's.
#[test]
fn a_site_fills_up_to_its_entry_cells() {
    let Some((mut world, workers)) = world_with_idle_workers(8) else {
        println!("skip: install or corpus absent");
        return;
    };
    let def = world
        .rts
        .catalog
        .as_ref()
        .and_then(|c| c.buildings.get(&4))
        .expect("the woodcutter's hut row");
    assert_eq!(def.max_workers, 5, "the hut's five places in the data");
    assert_eq!(world.kind_crew(4), 16, "the hut's sixteen entry cells");
    let site = free_site(&world, 4);
    let one = world.nearest_idle_workers(1, site, 1);
    assert_eq!(one, vec![workers[7]], "the nearest idle worker walks");
    let placed = world.place_building(1, 4, site, 0, &one).expect("place");
    assert_eq!(builders_of(&world, placed).len(), 1);
    // The top-up fills the site's remaining four places and stops there.
    let mut planner = sf_game::GridPlanner;
    for _ in 0..20 {
        world.step(&mut planner);
    }
    assert_eq!(
        builders_of(&world, placed).len(),
        8,
        "every idle worker joins: the hut's sixteen entry cells are not full"
    );
}

/// The top-up respects the tower's crew too: idle workers that appear later do not join a
/// tower whose six entry cells are taken (O5-21).
#[test]
fn a_tower_site_does_not_keep_filling() {
    let Some((mut world, _workers)) = world_with_idle_workers(1) else {
        println!("skip: install or corpus absent");
        return;
    };
    let site = Cell::new(200, 280);
    let placed = world
        .place_building(1, 13, site, 0, &menu_crew(&world, 13, site))
        .expect("place");
    assert_eq!(builders_of(&world, placed).len(), 1, "one worker builds");
    for k in 0..9u16 {
        spawn_idle_worker(&mut world, Cell::new(181 + k, 275));
    }
    let mut planner = sf_game::GridPlanner;
    for _ in 0..20 {
        world.step(&mut planner);
    }
    assert_eq!(
        builders_of(&world, placed).len(),
        6,
        "the top-up fills the tower's six entry cells and stops"
    );
}

/// The owner's r63 rule, headless: the menu takes **only idle** workers and never pulls a busy
/// one off its job. Four of five workers gather, one stands idle; the placement takes the idle
/// one and leaves the gathering four on their trees.
#[test]
fn a_placement_takes_only_idle_workers() {
    use sf_game::rts::objects::Resource;
    let Some((mut world, workers)) = world_with_idle_workers(5) else {
        println!("skip: install or corpus absent");
        return;
    };
    // Four of the five walk off to gather wood east of the base; one stays idle.
    for &w in workers.iter().take(4) {
        assert!(
            world.order_gather_area(w, Cell::new(196, 300), Resource::Tree),
            "the worker takes the gather order"
        );
        assert_eq!(
            world.figure(w).unwrap().job.id.0,
            23,
            "the woodcutter's search job (RTS-01-06)"
        );
    }
    let site = free_site(&world, 4);
    let crew = menu_crew(&world, 4, site);
    assert_eq!(crew, vec![workers[4]], "the one idle worker is the crew");
    let placed = world.place_building(1, 4, site, 0, &crew).expect("place");
    assert_eq!(
        builders_of(&world, placed).len(),
        1,
        "one idle worker walks"
    );
    // The four gatherers keep their trees: a busy worker is never pulled off its job.
    for &w in workers.iter().take(4) {
        let f = world.figure(w).unwrap();
        assert_eq!(f.job.id.0, 23, "worker {w} still searches for wood");
        assert_eq!(f.building, 0, "worker {w} is not on the site");
    }
}

/// The owner's second half (r63): a worker at a workplace that has nothing to do is idle too.
/// Its job is 1 Nothing like a plain worker's - only its place in the world differs - so it is
/// offered to a site (before r63 only a plain worker with no workplace counted).
#[test]
fn an_idle_worker_at_a_workplace_is_idle() {
    let Some((mut world, workers)) = world_with_idle_workers(2) else {
        println!("skip: install or corpus absent");
        return;
    };
    // A completed woodcutter's hut (kind 4, the woodcutter kind 3's workplace) and the two
    // workers employed there with nothing to do (job 1 Nothing).
    let mill = 500u16;
    world.rts.records.insert(
        mill,
        sf_game::rts::construction::BuildingRecord {
            kind: 4,
            owner: 1,
            flags: sf_game::rts::construction::building_flags::COMPLETE
                | sf_game::rts::construction::building_flags::STANDING,
            workers: 2,
            max_workers: 5,
            ..Default::default()
        },
    );
    for &w in &workers {
        let f = world.figure_mut(w).unwrap();
        f.building = mill;
        f.job.task = 3;
        f.job.id = sf_game::job::JobId::NOTHING;
    }
    let site = free_site(&world, 4);
    let mut offered = world.nearest_idle_workers(1, site, usize::MAX);
    offered.sort_unstable();
    assert_eq!(
        offered, workers,
        "both idle workers stand at a workplace and both are offered"
    );
    let placed = world
        .place_building(1, 4, site, 0, &workers)
        .expect("place");
    for &w in &workers {
        let f = world.figure(w).unwrap();
        assert_eq!(f.building, placed, "worker {w} left the mill for the site");
        assert_eq!(f.job.id.0, 17, "job 17 BuilderWalk");
        assert_eq!(f.job.task, 2, "a builder is a plain worker again");
    }
}

/// The queued placement follows the same rule: the front site takes every idle worker as they
/// free up, and the ones behind wait (RTS-01-37, ours).
#[test]
fn queued_sites_take_every_worker_as_they_free_up() {
    let Some(install) = common::install_root() else {
        println!("skip: no install");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = Arc::new(sf_game::rts::RtsCatalog::from_database(&db));
    let mut world = World::new(
        common::greyfell_grid().unwrap(),
        common::job_table(&install),
    );
    world.rts.catalog = Some(Arc::clone(&catalog));
    {
        let side = sf_game::rts::goods::side_of_race(1);
        let stock = world.rts.stocks.get_mut(1);
        for g in 0..8u8 {
            stock.add(side, g, 100_000);
        }
    }
    // One idle worker at the start; five more idle over the run.
    spawn_idle_worker(&mut world, Cell::new(180, 275));
    let sites = [
        Cell::new(200, 280),
        Cell::new(210, 280),
        Cell::new(220, 280),
    ];
    let mut queue: VecDeque<(u8, Cell)> = sites.iter().map(|&c| (4u8, c)).collect();
    let mut placed: Vec<u16> = Vec::new();
    let mut planner = sf_game::GridPlanner;
    for t in 0..1500u64 {
        if t > 0 && t % 200 == 0 {
            spawn_idle_worker(&mut world, Cell::new(180 + (t / 200) as u16, 275));
        }
        while let Some(&(kind, cell)) = queue.front() {
            let workers = menu_crew(&world, kind, cell);
            if workers.is_empty() {
                break;
            }
            match world.place_building_with_backlog(1, kind, cell, 0, &workers, &[]) {
                Ok(index) => {
                    placed.push(index);
                    queue.pop_front();
                }
                Err(_) => break,
            }
        }
        world.step(&mut planner);
    }
    assert_eq!(placed.len(), 3, "all three queued placements started");
    assert!(queue.is_empty(), "the queue drained");
    for &site in &placed {
        assert!(
            world.rts.records.contains_key(&site),
            "site {site} is placed"
        );
    }
}

/// The order a placement sends its crew in: the site's own sector first, then the nearest, then
/// the lowest slot - so a replay and a save/reload pick the same workers.
#[test]
fn the_crew_order_is_total() {
    let Some((world, workers)) = world_with_idle_workers(4) else {
        println!("skip: install or corpus absent");
        return;
    };
    let site = Cell::new(200, 280);
    let crew = world.nearest_idle_workers(1, site, 4);
    assert_eq!(crew.len(), 4, "every worker is offered");
    // The workers stand in a row at x 180..184, so the site is nearest the last one: the order
    // is nearest first, and a tie falls to the lowest slot (the sort key is total).
    assert_eq!(
        crew,
        vec![workers[3], workers[2], workers[1], workers[0]],
        "nearest first, then the lowest slot"
    );
    assert_eq!(
        world.nearest_idle_workers(1, site, 2).len(),
        2,
        "the count caps it"
    );
    assert_eq!(
        world.nearest_idle_workers(1, site, 2),
        crew[..2].to_vec(),
        "a smaller crew is the front of the same order"
    );
}

/// O5-21: a kind whose `MaxWorkers` is 1 (kind 6) builds with its footprint's entry cells, not
/// with one worker (rtsfix12's data reading) - the builder places are not a data column.
#[test]
fn a_kind_with_one_data_place_takes_its_entry_cells() {
    let Some((mut world, _workers)) = world_with_idle_workers(6) else {
        println!("skip: install or corpus absent");
        return;
    };
    let site = free_site(&world, 6);
    assert_eq!(
        world.kind_max_workers(6),
        1,
        "kind 6 has one place in the data"
    );
    let crew = menu_crew(&world, 6, site);
    // Rewritten by rtsfix13-final (O5-21): the one `MaxWorkers` place is the finished building's
    // worker count; the site's builders are its 18 entry cells, so all six idle workers build.
    assert_eq!(world.kind_crew(6), 18, "kind 6 has 18 entry cells");
    assert_eq!(crew.len(), 6, "the menu offers every idle worker");
    let placed = world.place_building(1, 6, site, 0, &crew).expect("place");
    assert_eq!(builders_of(&world, placed).len(), 6);
}

/// The placement is a command (MP-01-17): the site, the crew and the worker row's mark are the
/// world's answer to `Command::PlaceBuilding`, so every peer that applies the same click raises
/// the same site. The row's flag (`keep_selection`) keeps the construction top-up off its site
/// (RTS-01-103) while the menu's own site is topped up.
#[test]
fn a_placement_command_places_the_site_and_the_rows_mark_keeps_the_top_up_off() {
    let Some((mut world, workers)) = world_with_idle_workers(3) else {
        println!("skip: install or corpus absent");
        return;
    };
    let kind = 4u8;
    let row_site = free_site(&world, kind);
    let answer = sf_game::Command::PlaceBuilding {
        player: 1,
        kind,
        cell: row_site,
        angle: 0,
        ready: vec![workers[0]],
        later: vec![],
        keep_selection: true,
    }
    .apply(&mut world);
    let sf_game::CommandResult::Placed(placed) = answer else {
        panic!("a placement answers with its site");
    };
    let row = placed.site.expect("the row's site is placed");
    assert!(
        builders_of(&world, row).contains(&workers[0]),
        "the command's worker walks to build"
    );
    assert!(
        world.rts.selection_sites.contains(&row),
        "the row's mark arrives with the command, not as a second write"
    );
    // The menu's own site beside it, without the mark: the top-up may fill it.
    let menu_site = free_site(&world, kind);
    let answer = sf_game::Command::PlaceBuilding {
        player: 1,
        kind,
        cell: menu_site,
        angle: 0,
        ready: vec![workers[1]],
        later: vec![],
        keep_selection: false,
    }
    .apply(&mut world);
    let sf_game::CommandResult::Placed(placed) = answer else {
        panic!("a placement answers with its site");
    };
    let menu = placed.site.expect("the menu's site is placed");
    assert!(!world.rts.selection_sites.contains(&menu));
    // The third worker goes idle by itself: the top-up sends it to the menu's site, never the
    // row's.
    let mut planner = sf_game::GridPlanner;
    for _ in 0..10 {
        world.step(&mut planner);
    }
    assert!(
        builders_of(&world, menu).contains(&workers[2]),
        "the idle worker joins the menu's unfinished site"
    );
    assert!(
        !builders_of(&world, row).contains(&workers[2]),
        "the row's site keeps the crew the command sent"
    );
}

/// The builders stand against the building, each on an entry cell of its own (0x006E4240 claims
/// the nearest free one): no rows behind each other, nobody hammering from afar (owner
/// 2026-12-25, RTS-01-37).
#[test]
fn every_builder_stands_on_an_entry_cell_of_its_own() {
    let Some((mut world, workers)) = world_with_idle_workers(8) else {
        println!("skip: install or corpus absent");
        return;
    };
    let site = free_site(&world, 4);
    let placed = world
        .place_building(1, 4, site, 0, &workers)
        .expect("place");
    // Work for longer than the slowest one's way there.
    let rec = world.rts.records.get_mut(&placed).expect("the site");
    rec.build_up = 60_000;
    rec.build_max = 60_000;
    let solid: Vec<(i32, i32)> = world
        .building_cells(4, 0)
        .iter()
        .map(|(x, y, _)| (i32::from(site.x) + x, i32::from(site.y) + y))
        .collect();
    let mut planner = sf_game::GridPlanner;
    let mut most = 0;
    // The bare test figures walk slowly: about sixty ticks a cell.
    for _ in 0..3000 {
        world.step(&mut planner);
        let at: Vec<Cell> = workers
            .iter()
            .filter_map(|w| world.figure(*w))
            .filter(|f| f.building == placed && f.job.id.0 == 18)
            .map(|f| f.cell)
            .collect();
        let own: std::collections::BTreeSet<Cell> = at.iter().copied().collect();
        assert_eq!(own.len(), at.len(), "two builders on one cell: {at:?}");
        for c in &at {
            let gap = solid
                .iter()
                .map(|(x, y)| (x - i32::from(c.x)).abs().max((y - i32::from(c.y)).abs()))
                .min();
            assert!(
                gap.is_some_and(|g| g <= 1),
                "builder at {c:?} is {gap:?} cells away"
            );
        }
        most = most.max(at.len());
        if most == 8 {
            break;
        }
    }
    assert_eq!(most, 8, "the whole crew builds at the same time");
}
