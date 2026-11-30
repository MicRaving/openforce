// SPDX-License-Identifier: GPL-3.0-or-later
//! A walk that cannot be planned must not freeze the figure (PATH-01-07/-08, FIG-JOB-07): the
//! engine sets `NO_WAY_TO_TARGET`, cancels the walk and dispatches; with no queued order the
//! figure falls idle. A walled-in order and an unreachable target are the two cases; a new order
//! after the failure walks normally.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::figure::{figure_flags, Figure};
use sf_game::map::cell_flags;
use sf_game::stats::AttributeId;
use sf_game::{Cell, GridPlanner, JobId, JobTable, MapGrid, World};

fn world() -> World {
    let jobs = JobTable::from_millis(&[
        (JobId::WARRIOR_NOTHING, 500),
        (JobId::GOTO, 790),
        (JobId::MANUAL_WALK_TO_TARGET, 790),
    ]);
    let mut world = World::new(MapGrid::flat(48), jobs);
    let mut hero = Figure {
        owner: 1,
        cell: Cell::new(8, 8),
        destination: Cell::new(8, 8),
        ..Figure::default()
    };
    hero.stats.get_mut(AttributeId::WalkSpeed).base = 100;
    hero.stats.get_mut(AttributeId::Life).base = 50;
    hero.stats.get_mut(AttributeId::Stamina).base = 50;
    hero.job.id = JobId::WARRIOR_NOTHING;
    world.insert(1, hero);
    world
}

fn run(world: &mut World, ticks: u32) {
    let mut planner = GridPlanner;
    for _ in 0..ticks {
        world.step(&mut planner);
    }
}

fn block(world: &mut World, cell: Cell) {
    if let Some(c) = world.grid.cell(cell).copied() {
        world
            .grid
            .set_dynamic(cell, c.flags | cell_flags::BLOCKED, c.sector, 0);
    }
}

#[test]
fn a_walled_in_walk_order_falls_idle_with_the_no_way_flag() {
    let mut w = world();
    // A closed ring of blocked cells around the hero: every step is closed.
    for y in 7..=9 {
        for x in 7..=9 {
            if (x, y) != (8, 8) {
                block(&mut w, Cell::new(x, y));
            }
        }
    }
    w.blocking_changed(Cell::new(7, 7), Cell::new(9, 9));
    w.order_walk(1, Cell::new(30, 8), false);
    run(&mut w, 8);
    let f = w.figure(1).unwrap();
    assert_eq!(f.job.id, JobId::WARRIOR_NOTHING, "the walk was cancelled");
    assert_eq!(f.cell, Cell::new(8, 8), "the figure did not move");
    assert!(
        f.has_flag(figure_flags::NO_WAY_TO_TARGET),
        "the no-way flag marks the failure"
    );
    // It is not stuck: opening the ring and ordering again walks off.
    if let Some(c) = w.grid.cell(Cell::new(9, 9)).copied() {
        w.grid
            .set_dynamic(Cell::new(9, 9), c.flags & !cell_flags::BLOCKED, c.sector, 0);
    }
    w.blocking_changed(Cell::new(9, 9), Cell::new(9, 9));
    w.order_walk(1, Cell::new(12, 8), false);
    run(&mut w, 120);
    assert_eq!(w.figure(1).unwrap().cell, Cell::new(12, 8), "walks again");
    assert_eq!(w.figure(1).unwrap().job.id, JobId::WARRIOR_NOTHING);
}

#[test]
fn an_unreachable_target_cell_falls_idle_instead_of_freezing() {
    let mut w = world();
    // The target is inside a blocked block: the search cannot enter it.
    for y in 19..=21 {
        for x in 19..=21 {
            block(&mut w, Cell::new(x, y));
        }
    }
    w.blocking_changed(Cell::new(19, 19), Cell::new(21, 21));
    w.order_walk(1, Cell::new(20, 20), false);
    run(&mut w, 10);
    let f = w.figure(1).unwrap();
    assert_eq!(f.job.id, JobId::WARRIOR_NOTHING);
    assert_eq!(f.cell, Cell::new(8, 8));
    assert!(f.has_flag(figure_flags::NO_WAY_TO_TARGET));
    // A reachable target still works.
    w.order_walk(1, Cell::new(8, 30), false);
    run(&mut w, 260);
    assert_eq!(w.figure(1).unwrap().cell, Cell::new(8, 30));
}

#[test]
fn a_target_behind_a_closed_wall_falls_idle() {
    let mut w = world();
    // A wall across the map splits the sectors; the target is beyond it.
    for y in 0..48 {
        block(&mut w, Cell::new(16, y));
    }
    w.blocking_changed(Cell::new(16, 0), Cell::new(16, 47));
    assert_ne!(
        w.grid.sector(Cell::new(8, 8)),
        w.grid.sector(Cell::new(30, 8))
    );
    w.order_walk(1, Cell::new(30, 8), false);
    run(&mut w, 8);
    let f = w.figure(1).unwrap();
    assert_eq!(f.job.id, JobId::WARRIOR_NOTHING);
    assert_eq!(f.cell, Cell::new(8, 8));
    assert!(f.has_flag(figure_flags::NO_WAY_TO_TARGET));
}
