// SPDX-License-Identifier: GPL-3.0-or-later
//! A script goto with a range walks to the first standing place within it, not to the cell
//! itself (`CGdFigureToolBox::DoCmdScriptGoto`, 0x006FD07C; CUTSCENE-01-18). The walker is the
//! hero at (8, 8); the cell it is sent to is held by a figure that stays put.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::figure::Figure;
use sf_game::map::cell_flags;
use sf_game::stats::AttributeId;
use sf_game::{Cell, JobId, JobTable, MapGrid, World};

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

/// A figure of player 1 on `cell` (index 2) in a job that stands still for the search (list A,
/// PATH-01-08): job 138 is one of them.
fn stand_on(world: &mut World, cell: Cell) {
    let mut f = Figure {
        owner: 1,
        cell,
        destination: cell,
        ..Figure::default()
    };
    f.stats.get_mut(AttributeId::Life).base = 50;
    f.stats.get_mut(AttributeId::Stamina).base = 50;
    f.job.id = JobId(138);
    world.insert(2, f);
}

fn block(world: &mut World, cell: Cell) {
    if let Some(c) = world.grid.cell(cell).copied() {
        world
            .grid
            .set_dynamic(cell, c.flags | cell_flags::BLOCKED, c.sector, 0);
    }
}

#[test]
fn a_range_of_zero_walks_to_the_cell_itself() {
    let mut w = world();
    stand_on(&mut w, Cell::new(12, 8));
    assert_eq!(
        w.script_goto_target(1, Cell::new(12, 8), 0),
        Some(Cell::new(12, 8)),
        "no range, no search: the cell as given"
    );
}

#[test]
fn a_cell_held_by_a_figure_that_stays_put_is_evaded_within_the_range() {
    let mut w = world();
    stand_on(&mut w, Cell::new(12, 8));
    // The offset table's order: the centre, then (1, 0), (0, 1), (-1, 0), (0, -1) ...
    // The first standing place of radius 2 that is free is (13, 8).
    assert_eq!(
        w.script_goto_target(1, Cell::new(12, 8), 2),
        Some(Cell::new(13, 8))
    );
}

#[test]
fn a_blocked_cell_is_evaded_and_no_field_in_range_refuses_the_goto() {
    let mut w = world();
    for x in 11..=13 {
        for y in 7..=9 {
            block(&mut w, Cell::new(x, y));
        }
    }
    w.blocking_changed(Cell::new(11, 7), Cell::new(13, 9));
    assert_eq!(
        w.script_goto_target(1, Cell::new(12, 8), 1),
        None,
        "every field of radius 1 is closed: the goto is refused"
    );
    // The table's next free field of radius 2 is (14, 8): (11..13, 7..9) are closed.
    assert_eq!(
        w.script_goto_target(1, Cell::new(12, 8), 2),
        Some(Cell::new(14, 8)),
        "a field of radius 2 is open at (14, 8)"
    );
}

#[test]
fn a_goto_never_orders_a_walk_onto_a_held_cell() {
    let mut w = world();
    stand_on(&mut w, Cell::new(12, 8));
    let to = w.script_goto_target(1, Cell::new(12, 8), 3).unwrap();
    assert_ne!(to, Cell::new(12, 8), "the held cell is not a walk target");
    assert_eq!(to, Cell::new(13, 8), "the first free field of the table");
}

/// The Shiel's Utran patrol (`lua_sources/script/p5/n3101.lua`, `n3102.lua`, CUTSCENE-01-18):
/// two of its control points stand on cells with no path bits in sector 0, off the guards'
/// sector 22, so a walk to the cell itself fails. The circle's radius 2 (`DefineLocationCircle`)
/// is handed to the Goto, whose search finds the walkable field beside each point.
mod the_shiel {
    use super::{common, Cell, MapGrid, World};
    use sf_game::figure::Figure;

    const POINTS: [(u16, u16); 14] = [
        (82, 380),
        (79, 388),
        (69, 397),
        (64, 400),
        (62, 391),
        (62, 380),
        (61, 366),
        (74, 368),
        (67, 372),
        (68, 379),
        (67, 393),
        (77, 393),
        (83, 386),
        (79, 374),
    ];

    #[test]
    fn the_two_points_off_the_guards_sector_are_evaded_within_the_radius() {
        let (Some(install), Some(map)) = (
            common::install_root(),
            common::corpus_map("map/campaign/004_the_shiel.map"),
        ) else {
            eprintln!("skipped: install or corpus not found");
            return;
        };
        let doc = sf_map::MapDocument::load(&map).unwrap();
        let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
        let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
        let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
        let mut world = World::new(grid, common::job_table(&install));
        // The guard's own cell (npc 3101 stands at (73,376), npc 3102 at (67,371)).
        world.insert(
            1,
            Figure {
                owner: 0,
                cell: Cell::new(73, 376),
                ..Figure::default()
            },
        );
        let sector = world.grid.sector(Cell::new(73, 376));
        let mut evaded = 0;
        for (x, y) in POINTS {
            let centre = Cell::new(x, y);
            if world.grid.cell(centre).is_some_and(|c| c.path_bits != 0)
                && world.grid.sector(centre) == sector
            {
                continue;
            }
            let to = world
                .script_goto_target(1, centre, 2)
                .unwrap_or_else(|| panic!("no field within 2 of ({x},{y})"));
            assert!(
                world.grid.cell(to).is_some_and(|c| c.path_bits != 0),
                "({x},{y}) -> ({},{}) has path bits",
                to.x,
                to.y
            );
            assert_eq!(
                world.grid.sector(to),
                sector,
                "({x},{y}) -> ({},{}) is in the walker's sector",
                to.x,
                to.y
            );
            let reach = i32::from(to.x) - i32::from(x);
            let rise = i32::from(to.y) - i32::from(y);
            assert!(
                reach.abs().max(rise.abs()) <= 2,
                "({x},{y}) -> ({},{}) is within the circle",
                to.x,
                to.y
            );
            evaded += 1;
        }
        assert_eq!(
            evaded, 2,
            "the two control points with no path bits are the ones evaded"
        );
    }
}
