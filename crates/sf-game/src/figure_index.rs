// SPDX-License-Identifier: GPL-3.0-or-later
//! A figure-ID bucket index over the map cells (ours; audit P1/P2, REPORT.md "The battle
//! check's candidate scan" and "Sight pass").
//!
//! The battle check (`battle.rs`) and the sight pass (`sight.rs`) used to sweep every figure
//! for every checker/looker and test each one. This index enumerates only the coarse buckets
//! a vision box touches, so a checker pays for its neighbourhood, not the whole table.
//!
//! It is a candidate *source*, not a rule: every caller still applies its own predicates in
//! its own order, and [`FigureIndex::gather`] returns ids in ascending figure order - the
//! order the whole-table sweeps produced - so candidate lists, picks and tie-breaks are
//! unchanged (differential tests in `battle.rs` and `sight.rs`).
//!
//! Positions change without a hook a maintained index could trust (`figure_mut` hands out
//! `&mut Figure`, step-aside moves other figures, spawns insert directly), so the battle
//! check reuses a cached index only after validating it against the world's current
//! (id, cell) snapshot ([`take_for`]); the sight pass builds one per pass, when no cell
//! moves between looks.

use std::cell::RefCell;
use std::rc::Rc;

use crate::figure::Cell;
use crate::world::World;

/// Cells per bucket side. A vision box of the usual radii (20-40 cells) touches a handful
/// of buckets either way; 16 keeps the bucket table small on the largest maps.
const BUCKET: u32 = 16;

/// Every figure's id bucketed by its cell, plus the snapshot the buckets were built from.
pub struct FigureIndex {
    /// The grid side the buckets cover (cells outside it sit in `outside`).
    side: u32,
    /// Buckets per side.
    coarse: u32,
    /// `offsets[b]..offsets[b + 1]` is bucket `b`'s slice of `ids`.
    offsets: Vec<u32>,
    /// Figure ids by bucket; ascending within a bucket (figures are visited in index order).
    ids: Vec<u16>,
    /// Ids of figures outside the grid: in every gather (the caller's predicates filter).
    outside: Vec<u16>,
    /// (id, cell) in index order, for [`FigureIndex::matches`].
    snapshot: Vec<(u16, Cell)>,
}

impl FigureIndex {
    /// Bucket every figure of `world` by its current cell.
    pub fn build(world: &World) -> FigureIndex {
        let side = u32::from(world.grid.size()).max(1);
        let coarse = side.div_ceil(BUCKET).max(1);
        let buckets = (coarse * coarse) as usize;
        let mut counts = vec![0u32; buckets];
        let mut outside: Vec<u16> = Vec::new();
        let mut snapshot: Vec<(u16, Cell)> = Vec::new();
        for (id, f) in world.figures() {
            snapshot.push((id, f.cell));
            match bucket_of(f.cell, side, coarse) {
                Some(b) => {
                    if let Some(c) = counts.get_mut(b as usize) {
                        *c += 1;
                    }
                }
                None => outside.push(id),
            }
        }
        // Prefix sums, then a stable scatter (snapshot order is ascending id, so each
        // bucket's ids come out ascending too).
        let mut offsets = Vec::with_capacity(buckets + 1);
        let mut next = 0u32;
        offsets.push(0);
        for c in &counts {
            next += *c;
            offsets.push(next);
        }
        let inside = (snapshot.len() - outside.len()) as u32;
        debug_assert_eq!(next, inside);
        let mut cursor: Vec<u32> = offsets.iter().take(buckets).copied().collect();
        let mut ids = vec![0u16; inside as usize];
        for &(id, cell) in &snapshot {
            if let Some(b) = bucket_of(cell, side, coarse) {
                if let Some(&at) = cursor.get(b as usize) {
                    if let Some(dst) = ids.get_mut(at as usize) {
                        *dst = id;
                    }
                    if let Some(slot) = cursor.get_mut(b as usize) {
                        *slot = at + 1;
                    }
                }
            }
        }
        FigureIndex {
            side,
            coarse,
            offsets,
            ids,
            outside,
            snapshot,
        }
    }

    /// Whether the buckets still describe `world`: same grid, and every figure's id and
    /// cell exactly as built. One pass over the figure table, integer compares only.
    pub fn matches(&self, world: &World) -> bool {
        if self.side != u32::from(world.grid.size()).max(1) {
            return false;
        }
        let mut it = world.figures();
        let same = self
            .snapshot
            .iter()
            .all(|&(id, cell)| it.next().is_some_and(|(i, f)| i == id && f.cell == cell));
        same && it.next().is_none()
    }

    /// The ids in the Chebyshev box of `radius` cells around `center` (plus every
    /// outside-grid id), sorted ascending - the order a whole-table sweep visits them.
    /// Callers re-apply their full predicates, so a box that covers a few extra cells is
    /// harmless; a box that missed a passing cell would not be.
    pub fn gather(&self, center: Cell, radius: u32, out: &mut Vec<u16>) {
        out.clear();
        let (cx, cy) = (i64::from(center.x), i64::from(center.y));
        let r = i64::from(radius);
        let x0 = (cx - r).max(0);
        let y0 = (cy - r).max(0);
        let x1 = (cx + r).min(i64::from(self.side) - 1);
        let y1 = (cy + r).min(i64::from(self.side) - 1);
        if x0 <= x1 && y0 <= y1 {
            let (bx0, bx1) = (x0 as u32 / BUCKET, x1 as u32 / BUCKET);
            let (by0, by1) = (y0 as u32 / BUCKET, y1 as u32 / BUCKET);
            for by in by0..=by1 {
                for bx in bx0..=bx1 {
                    let b = (by * self.coarse + bx) as usize;
                    let (Some(&lo), Some(&hi)) = (self.offsets.get(b), self.offsets.get(b + 1))
                    else {
                        continue;
                    };
                    out.extend(self.ids.get(lo as usize..hi as usize).unwrap_or(&[]));
                }
            }
        }
        out.extend_from_slice(&self.outside);
        out.sort_unstable();
    }
}

/// The bucket of `cell`, or `None` outside the `side` x `side` grid.
fn bucket_of(cell: Cell, side: u32, coarse: u32) -> Option<u32> {
    let (x, y) = (u32::from(cell.x), u32::from(cell.y));
    (x < side && y < side).then(|| (y / BUCKET) * coarse + x / BUCKET)
}

/// Where a candidate sweep takes its figures from: a [`FigureIndex`] box around the
/// checker (production), or the whole figure table (the test-only reference the
/// differential tests compare against). Both enumerate in ascending figure order - the
/// order the sweeps always had - so candidate lists, scores and tie-breaks are the same
/// either way (audit P1/P2).
pub(crate) enum CandidateSource<'a> {
    Indexed(&'a FigureIndex),
    #[cfg(test)]
    Linear,
}

impl CandidateSource<'_> {
    /// Fill `out` with the sweep's candidate ids around `center` within Chebyshev
    /// `radius` cells, ascending; every figure, in table order, for the linear reference.
    pub fn gather(&self, _world: &World, center: Cell, radius: u32, out: &mut Vec<u16>) {
        match self {
            CandidateSource::Indexed(idx) => idx.gather(center, radius, out),
            #[cfg(test)]
            CandidateSource::Linear => {
                out.clear();
                out.extend(_world.figures().map(|(id, _)| id));
            }
        }
    }
}

thread_local! {
    /// The last index the battle check built, kept for the next checker on this thread
    /// (the sight pass builds its own per pass and never touches this, so the parallel
    /// looks need no shared mutable state). It is shared, not taken: a scan inside a scan (a
    /// spell's gate counts the enemies again) reads the same one.
    static CACHE: RefCell<Option<Rc<FigureIndex>>> = const { RefCell::new(None) };
}

/// The cached index if it still matches `world`, else a fresh build, which is cached.
pub fn take_for(world: &World) -> Rc<FigureIndex> {
    let cached = CACHE.with(|c| c.borrow().clone());
    match cached {
        Some(idx) if idx.matches(world) => idx,
        _ => {
            let idx = Rc::new(FigureIndex::build(world));
            CACHE.with(|c| *c.borrow_mut() = Some(Rc::clone(&idx)));
            idx
        }
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::job::{JobId, JobTable};
    use crate::map::MapGrid;

    fn world() -> World {
        let jobs = JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500)]);
        World::new(MapGrid::flat(64), jobs)
    }

    fn at(w: &mut World, id: u16, x: u16, y: u16) {
        let f = crate::figure::Figure {
            cell: Cell::new(x, y),
            ..crate::figure::Figure::default()
        };
        w.insert(id, f);
    }

    #[test]
    fn gather_returns_the_box_in_index_order_and_always_the_outside() {
        let mut w = world();
        at(&mut w, 9, 32, 32);
        at(&mut w, 3, 30, 33);
        at(&mut w, 7, 60, 32);
        at(&mut w, 12, 33, 30);
        at(&mut w, 5, 100, 100); // outside the 64 grid
        let idx = FigureIndex::build(&w);
        let mut out = Vec::new();
        idx.gather(Cell::new(32, 32), 2, &mut out);
        assert_eq!(
            out,
            [3, 5, 9, 12],
            "the box's figures in id order, plus the outside one; 7 is out"
        );
        idx.gather(Cell::new(0, 0), 0, &mut out);
        assert_eq!(out, [5], "only the outside figure, whatever the box");
    }

    #[test]
    fn matches_notices_a_moved_or_added_figure() {
        let mut w = world();
        at(&mut w, 4, 10, 10);
        let idx = FigureIndex::build(&w);
        assert!(idx.matches(&w));
        w.figure_mut(4).unwrap().cell = Cell::new(11, 10);
        assert!(!idx.matches(&w), "a moved figure invalidates the buckets");
        let idx = FigureIndex::build(&w);
        at(&mut w, 8, 12, 10);
        assert!(!idx.matches(&w), "an inserted figure does too");
    }
}
