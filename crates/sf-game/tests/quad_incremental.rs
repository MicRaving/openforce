// SPDX-License-Identifier: GPL-3.0-or-later
//! The coarse tree's incremental rebuild (placestutter20): a change of blocking lies in one
//! rectangle (a building's footprint, and the sector ids a split or merge relabels), so the
//! blocks outside it keep the answer `uniform` gave them and the map is not read again for
//! them. The tree must be **the one a whole build makes**: same nodes in the same order, same
//! adjacency, same sector ids - routes and the sim hash depend on it.

#![allow(clippy::unwrap_used, clippy::indexing_slicing)]

use sf_game::map::cell_flags as cf;
use sf_game::quad::{QuadTree, UniformCache};
use sf_game::{Cell, MapGrid};

/// The smallest rectangle holding both (the app's change bounds).
fn union(a: (Cell, Cell), b: (Cell, Cell)) -> (Cell, Cell) {
    (
        Cell::new(a.0.x.min(b.0.x), a.0.y.min(b.0.y)),
        Cell::new(a.1.x.max(b.1.x), a.1.y.max(b.1.y)),
    )
}

/// A deterministic stream of numbers (no dependency in a crate test).
struct Roll(u64);

impl Roll {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) as u32
    }

    fn below(&mut self, n: u32) -> u32 {
        self.next() % n.max(1)
    }
}

/// A grid with a few walls, so the tree has blocked borders to split on.
fn field(side: u16, roll: &mut Roll) -> MapGrid {
    let mut grid = MapGrid::flat(side);
    for _ in 0..12 {
        let x = roll.below(u32::from(side - 8)) + 2;
        let y = roll.below(u32::from(side - 8)) + 2;
        let len = roll.below(24) + 3;
        let horizontal = roll.below(2) == 0;
        for i in 0..len {
            let cell = if horizontal {
                Cell::new((x + i) as u16, y as u16)
            } else {
                Cell::new(x as u16, (y + i) as u16)
            };
            let flags = grid.flags(cell) | cf::BLOCKED;
            grid.set_dynamic(cell, flags, grid.sector(cell), 0);
        }
    }
    grid.refresh_region(Cell::new(0, 0), Cell::new(side - 1, side - 1));
    grid
}

/// Block or free a rectangle the way a building's stamp (or its teardown) does.
fn stamp(grid: &mut MapGrid, lo: Cell, hi: Cell, block: bool) -> (Cell, Cell) {
    for y in lo.y..=hi.y {
        for x in lo.x..=hi.x {
            let cell = Cell::new(x, y);
            let sector = grid.sector(cell);
            let flags = grid.flags(cell);
            let bits = grid.cell(cell).map_or(0, |c| c.path_bits);
            if block {
                grid.set_dynamic(cell, flags | cf::BLOCKED, 0, bits);
            } else {
                grid.set_dynamic(
                    cell,
                    flags & !cf::BLOCKED,
                    if sector == 0 { 1 } else { sector },
                    bits,
                );
            }
        }
    }
    let last = grid.size().saturating_sub(1);
    let ring = (
        Cell::new(lo.x.saturating_sub(1), lo.y.saturating_sub(1)),
        Cell::new(
            hi.x.saturating_add(1).min(last),
            hi.y.saturating_add(1).min(last),
        ),
    );
    match grid.refresh_region_changed(lo, hi) {
        Some(bb) => union(ring, bb),
        None => ring,
    }
}

/// Every change leaves the tree a whole build would make, and the routes the same.
#[test]
fn an_incremental_rebuild_is_the_whole_build_node_for_node() {
    let side = 128u16;
    let mut roll = Roll(0x5EED_1234);
    let mut grid = field(side, &mut roll);
    let mut cache = UniformCache::default();
    let mut tree = QuadTree::build_cached(&grid, &mut cache);
    assert_eq!(
        tree,
        QuadTree::build(&grid),
        "the first build is the same tree"
    );
    let mut kept: Vec<(Cell, Cell, bool)> = Vec::new();
    for step in 0..60u32 {
        // A rectangle of a building's size, blocked on even steps and freed later.
        if !kept.is_empty() && roll.below(3) == 0 {
            let (lo, hi, _) = kept.remove(0);
            let changed = stamp(&mut grid, lo, hi, false);
            let reserve = tree.nodes().len();
            tree = QuadTree::build_incremental(&grid, &mut cache, changed, reserve);
        } else {
            let w = (roll.below(5) + 2) as u16;
            let h = (roll.below(5) + 2) as u16;
            let lo = Cell::new(
                roll.below(u32::from(side - w - 2)) as u16 + 1,
                roll.below(u32::from(side - h - 2)) as u16 + 1,
            );
            let hi = Cell::new(lo.x + w, lo.y + h);
            let changed = stamp(&mut grid, lo, hi, true);
            let reserve = tree.nodes().len();
            tree = QuadTree::build_incremental(&grid, &mut cache, changed, reserve);
            kept.push((lo, hi, true));
        }
        let whole = QuadTree::build(&grid);
        assert_eq!(
            tree.nodes().len(),
            whole.nodes().len(),
            "step {step}: node count"
        );
        for (i, (a, b)) in tree.nodes().iter().zip(whole.nodes()).enumerate() {
            assert_eq!(a, b, "step {step}: node {i} differs from the whole build");
        }
        for _ in 0..6 {
            let a = Cell::new(
                roll.below(u32::from(side)) as u16,
                roll.below(u32::from(side)) as u16,
            );
            let b = Cell::new(
                roll.below(u32::from(side)) as u16,
                roll.below(u32::from(side)) as u16,
            );
            assert_eq!(
                tree.route(a, b),
                whole.route(a, b),
                "step {step}: route {a:?} -> {b:?}"
            );
        }
    }
    assert!(!cache.is_empty(), "the cache kept the block answers");
}

/// A change outside a block's reach leaves its answer, and the tree, alone: the cache is what
/// makes the rebuild incremental rather than a re-read of the map.
#[test]
fn a_small_change_keeps_the_answers_of_the_blocks_away_from_it() {
    let side = 128u16;
    let mut roll = Roll(0xC0FF_EE01);
    let mut grid = field(side, &mut roll);
    let mut cache = UniformCache::default();
    let tree = QuadTree::build_cached(&grid, &mut cache);
    let kept = cache.len();
    assert!(kept > 0, "a rebuilt map keeps its block answers");
    let changed = stamp(&mut grid, Cell::new(4, 4), Cell::new(8, 8), true);
    let again = QuadTree::build_incremental(&grid, &mut cache, changed, tree.nodes().len());
    assert_eq!(again, QuadTree::build(&grid));
    // What the change cost the cache (printed: the share is the point of the memo).
    eprintln!("answers kept {}/{} after a 5x5 change", cache.len(), kept);
    assert!(!cache.is_empty());
}
