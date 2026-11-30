// SPDX-License-Identifier: GPL-3.0-or-later
//! The group walk orders of T-001 against the engine's spread (FORMATION-01-01): each traced
//! group takes exactly the first free cells of the offset spiral around one click.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use common::greyfell_grid;
use sf_game::formation::spread_cells;
use sf_game::Cell;

/// The `walk_to` cells of the owner-1 figures that got a new walk order in one tick of T-001
/// (`tests/scratch` listing of ticks 7279, 7796/7797, 8443, 8455 and 8637; the click is one of
/// the cells, the selection order is not recorded).
const GROUPS: [(u64, &[(u16, u16)]); 5] = [
    (7279, &[(192, 277), (193, 278), (193, 277), (194, 277)]),
    (7796, &[(222, 289), (221, 289), (223, 289), (222, 288)]),
    (
        8443,
        &[(218, 286), (219, 286), (218, 285), (217, 286), (218, 287)],
    ),
    (8455, &[(235, 278), (235, 277), (235, 279)]),
    (8637, &[(180, 285), (181, 285), (181, 286), (182, 285)]),
];

#[test]
fn the_traced_group_walks_take_the_spiral_cells_around_their_click() {
    let Some(grid) = greyfell_grid() else {
        println!("skip: install or corpus absent");
        return;
    };
    let mut explained = 0;
    for (tick, cells) in GROUPS {
        let traced: Vec<Cell> = cells.iter().map(|&(x, y)| Cell::new(x, y)).collect();
        // Some figure of the group stood on the click, so the click is one of the cells; the
        // group is explained when the spread around it covers every traced cell within the
        // first few spiral entries.
        let hit = traced.iter().any(|&click| {
            let spread = spread_cells(&grid, click, traced.len() + 2);
            traced.iter().all(|c| spread.contains(c))
        });
        println!("tick {tick}: {} cells, explained {hit}", traced.len());
        if hit {
            explained += 1;
        }
    }
    assert_eq!(explained, GROUPS.len());
}
