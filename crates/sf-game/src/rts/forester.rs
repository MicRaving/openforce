// SPDX-License-Identifier: GPL-3.0-or-later
//! The elves' forester (RTS-01-29): a forester's hut's workers plant young trees on the
//! farmable cells around it, so the elves' wood never runs out.
//!
//! Read from the handlers: search 0x006EA3F0 (76), check 0x006EA150 (75), plant 0x006EA220 (78);
//! the walk jobs 77 and 79 are the walk-step handler's (0x007693A0: 77 -> 75, 79 -> 76). The
//! free test 0x0074DD60, the tree-list test 0x0071DAA0, the tree adder 0x006C0560 and the
//! cultivation byte 0x0074F780 are the same helpers the map loader and the farmers use.

use crate::figure::{figure_flags, Cell};
use crate::job::JobTarget;
use crate::rts::workers::{jobs, Walked};
use crate::world::{Planner, World};

/// The number of offset-table cells one search tries (0x006EA3F0: 0x32).
pub const PLANT_TRIES: u16 = 50;
/// A search restarts at the table's first ring when the entry it reached lies this many rings
/// out (0x006EA3F0: the last entry tried's ring `< 0x10` keeps the walk, else the next search
/// starts at entry 1).
pub const RESTART_RING: u16 = 16;
/// The plant job runs this many times before a tree stands there (0x006EA220: the count
/// x-data `0x0B` below 5 runs again; the fifth plants).
pub const PLANT_STROKES: u8 = 5;
/// The five tree types a forester plants, in the engine's table order (0x006EA220: the words at
/// the stack table, picked by `Random(4)`). All are trees (0x200..0x2FF).
pub const PLANT_TREE_KINDS: [u16; 5] = [0x201, 0x205, 0x208, 0x206, 0x202];
/// The object row flag a planted tree carries (0x006EA220 sets bit `0x40` at the row's `+10`):
/// when it is cut, the cut does not draw a regrowth delay (0x006BFF50).
pub const PLANTED_TREE_FLAG: u8 = 0x40;
/// A tree planted by a forester starts at this size (0x006C0560 with 1), a sapling that the tree
/// list grows one percent every 150 steps (RTS-01-16).
pub const PLANTED_TREE_SIZE: u8 = 1;

impl World {
    /// The forester's search (76, 0x006EA3F0, every 5000 ms): while the hut stands, from the
    /// worker's place in the offset table (x-data `0x0F`, 0 when unset) it tries
    /// [`PLANT_TRIES`] cells around the hut's anchor for one in the hut's sector that is free
    /// with its eight neighbours (0x0074DD60 ring 1), whose tile's cultivation bit 2 is set
    /// (0x0074F780) and whose cell has no tree-list entry (0x0071DAA0). Found: the cell is
    /// marked (0x100), x-data 3/4 take it and the forester walks to a standing cell of the
    /// hut's sector beside it (77). Nothing: the search runs again after its time.
    pub(crate) fn forester_search(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let building = f.building;
        let Some(home) = self.rts.records.get(&building).map(|r| r.cell) else {
            self.civilian_idle(index);
            return;
        };
        if !self.building_stands(building) {
            self.rearm(index);
            return;
        }
        let sector = self.grid.sector(home);
        let start = self.rts.workers.get(&index).map_or(0, |d| d.ring);
        let spiral = crate::spells::spiral();
        let entry = |k: u16| spiral.get(usize::from(k)).copied().unwrap_or((0, 0));
        let side = i32::from(self.grid.size());
        let mut found = None;
        let mut tried = 0u16;
        while tried < PLANT_TRIES {
            let (dx, dy) = entry(start.wrapping_add(tried));
            let (x, y) = (
                i32::from(home.x) + i32::from(dx),
                i32::from(home.y) + i32::from(dy),
            );
            if (0..side).contains(&x) && (0..side).contains(&y) {
                let cell = Cell::new(x as u16, y as u16);
                if self.grid.sector(cell) == sector
                    && self.plant_cell_free(cell)
                    && self.forestable(cell)
                    && self.rts.objects.tree_entry(cell).is_none()
                {
                    found = Some(cell);
                    break;
                }
            }
            tried += 1;
        }
        let (dx, dy) = entry(start.wrapping_add(tried));
        let ring = dx.unsigned_abs().max(dy.unsigned_abs());
        let next = if u32::from(ring) >= u32::from(RESTART_RING) {
            1
        } else if tried == 0 {
            start.wrapping_add(1)
        } else {
            start.wrapping_add(tried)
        };
        let Some(cell) = found else {
            self.rts.workers.entry(index).or_default().ring = next;
            self.rearm(index);
            return;
        };
        let Some(spot) = self.standing_in_sector(cell, sector) else {
            return;
        };
        let d = self.rts.workers.entry(index).or_default();
        d.ring = next;
        d.area = cell;
        d.target = 0;
        d.work = 0;
        d.phase = 0;
        self.mark_work(cell);
        self.enter(
            index,
            jobs::FORESTER_WALK,
            self.walk_flags(index),
            JobTarget::default(),
            spot,
            0,
            0,
        );
    }

    /// The cell's free test with its eight neighbours (0x0074DD60 with ring 1): in the map, no
    /// building, building field, block, figure, work mark or object on it or beside it, and no
    /// figure standing there.
    fn plant_cell_free(&self, cell: Cell) -> bool {
        use crate::map::cell_flags as cf;
        let taken =
            cf::BUILDING | cf::BUILDING_FIELD | cf::BLOCKED | cf::FIGURE | cf::WORK | cf::OBJECT;
        let free = |c: Cell| {
            self.grid.cell(c).is_some_and(|s| s.flags & taken == 0)
                && !self.rts.marked.contains(&c)
                && !self.rts.objects.resources.values().any(|o| o.cell == c)
                && !self.figures().any(|(_, f)| {
                    !f.is_free() && !f.has_flag(figure_flags::RESERVED_ONLY) && f.cell == c
                })
        };
        let side = i32::from(self.grid.size());
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let (x, y) = (i32::from(cell.x) + dx, i32::from(cell.y) + dy);
                if !(0..side).contains(&x) || !(0..side).contains(&y) {
                    continue;
                }
                if !free(Cell::new(x as u16, y as u16)) {
                    return false;
                }
            }
        }
        true
    }

    /// Whether a forester may plant on a cell: its tile's cultivation bit 2 (0x0074F780, the
    /// forester's; 0x006EA3F0 tests `& 4`).
    pub fn forestable(&self, cell: Cell) -> bool {
        self.grid
            .cell(cell)
            .is_some_and(|c| self.cultivation(c.tile) & 4 != 0)
    }

    /// A cell to stand on beside `centre` in `sector`: the first free neighbour in the offset
    /// table's ring 1 order (0x0074EC80 with ring 1 keeps the first offset of each sector; the
    /// search takes the group of the hut's sector).
    fn standing_in_sector(&self, centre: Cell, sector: u16) -> Option<Cell> {
        let spiral = crate::spells::spiral();
        spiral
            .iter()
            .skip(1)
            .take(8)
            .filter_map(|&(dx, dy)| {
                let x = i32::from(centre.x) + i32::from(dx);
                let y = i32::from(centre.y) + i32::from(dy);
                let (x, y) = (u16::try_from(x).ok()?, u16::try_from(y).ok()?);
                Some(Cell::new(x, y))
            })
            .find(|c| self.grid.passable(*c) && self.grid.sector(*c) == sector)
    }

    /// The arrival at the chosen cell (75, 0x006EA150): the forester turns to it and plants
    /// (78, the job's 7000 ms); the plant count starts at 0 for the new cell.
    pub(crate) fn forester_check(&mut self, index: u16) {
        let cell = self
            .rts
            .workers
            .get(&index)
            .map_or_else(|| self.cell_of_public(index), |d| d.area);
        self.face_cell(index, cell);
        self.rts.workers.entry(index).or_default().plants = 0;
        self.enter_timed(index, jobs::FORESTER_PLANT, JobTarget::default());
    }

    fn cell_of_public(&self, index: u16) -> Cell {
        self.figure(index).map_or(Cell::default(), |f| f.cell)
    }

    /// One run of the plant job (78, 0x006EA220, every 7000 ms): the count (x-data `0x0B`)
    /// rises; before the [`PLANT_STROKES`]th the job runs again. On the fifth a tree of a
    /// [`PLANT_TREE_KINDS`] type (drawn with `Random(4)`) is added at the cell at
    /// `Random(359)` degrees, size [`PLANTED_TREE_SIZE`], its row flag
    /// [`PLANTED_TREE_FLAG`] set; the cell's mark is cleared and the forester walks home (79).
    pub(crate) fn forester_plant(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let building = f.building;
        let d = self.rts.workers.entry(index).or_default();
        d.plants = d.plants.saturating_add(1);
        if d.plants < PLANT_STROKES {
            self.rearm(index);
            return;
        }
        d.plants = 0;
        let cell = d.area;
        let kind = PLANT_TREE_KINDS
            .get(usize::from(self.rng.draw(4).min(4)))
            .copied()
            .or_else(|| PLANT_TREE_KINDS.first().copied())
            .unwrap_or(0x201);
        let angle = self.rng.draw(359);
        self.unmark_work(cell);
        if let Some(id) = self.grow_tree(kind, cell, angle, PLANTED_TREE_SIZE) {
            if let Some(o) = self.rts.objects.resources.get_mut(&id) {
                o.flags |= PLANTED_TREE_FLAG;
            }
        }
        if !self.walk_to_building(index, jobs::FORESTER_WALK_HOME, building) {
            self.civilian_idle(index);
        }
    }

    /// The forester's jobs; `false` when `id` is not one of them.
    pub(crate) fn forester_job(
        &mut self,
        index: u16,
        id: crate::job::JobId,
        planner: &mut dyn Planner,
    ) -> bool {
        match id {
            jobs::FORESTER_SEARCH => self.forester_search(index),
            jobs::FORESTER_WALK => match self.rts_walk(index, planner) {
                Walked::Stepped => {}
                Walked::Arrived => self.forester_check(index),
                Walked::NoWay => {
                    let cell = self
                        .rts
                        .workers
                        .get(&index)
                        .map_or_else(|| self.cell_of_public(index), |d| d.area);
                    self.unmark_work(cell);
                    self.civilian_idle(index);
                }
            },
            jobs::FORESTER_CHECK => self.forester_check(index),
            jobs::FORESTER_PLANT => self.forester_plant(index),
            jobs::FORESTER_WALK_HOME => match self.rts_walk(index, planner) {
                Walked::Stepped => {}
                Walked::Arrived => self.enter_search(index, jobs::FORESTER_SEARCH),
                Walked::NoWay => self.civilian_idle(index),
            },
            _ => return false,
        }
        true
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn the_plant_table_is_the_engine_s() {
        assert_eq!(PLANT_TREE_KINDS, [0x201, 0x205, 0x208, 0x206, 0x202]);
        assert!(PLANT_TREE_KINDS
            .iter()
            .all(|k| crate::rts::objects::Deposit::of_type(*k)
                == Some(crate::rts::objects::Deposit::Tree)));
        assert_eq!(PLANT_STROKES, 5);
        assert_eq!(RESTART_RING, 16);
        assert_eq!(PLANT_TRIES, 50);
    }
}
