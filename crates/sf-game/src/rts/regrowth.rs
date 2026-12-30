// SPDX-License-Identifier: GPL-3.0-or-later
//! Deposits over time (RTS-01-16): the regrowth of stones, ore, berry bushes and the other
//! regrowing kinds, the tree list (cut trees grow back, young trees grow up), a cut tree leaving
//! the world, and what coming back to a map restores.
//!
//! The object tool box's trigger (0x006BE720) runs, every step, the slot timers (0x006BE750), the
//! farm fields (0x006BE810), the regrowth (0x006BE8C0), the tree list (0x006BEA50) and then the
//! production (0x006BEC60), in that order; [`World::monument_pass`] keeps it.

use crate::figure::Cell;
use crate::map::cell_flags as cf;
use crate::rts::objects::{
    Deposit, MapObjects, ResourceObject, TreeRegrowth, TREE_COUNTDOWN_STEP, TREE_GROWN, TREE_PERIOD,
};
use crate::world::World;

/// The anchor of a new tree must have none of these (0x0074DB70: `& 0x132`).
const ANCHOR_TAKEN: u16 = cf::BUILDING_FIELD | cf::FIGURE | cf::OBJECT | cf::WORK;
/// The cells around it (ring 1, 0x0074DD60 with 1) none of these (`& 7`, `& 0x110`, the object
/// bit), and no figure on them.
const RING_TAKEN: u16 =
    cf::BUILDING | cf::BUILDING_FIELD | cf::BLOCKED | cf::FIGURE | cf::WORK | cf::OBJECT;
/// The chance a cut tree's place gets a tree again when the player comes back to the map
/// (0x006BC680: `Random(100) < 0x4C`).
const RETURN_REGROW_BELOW: u16 = 76;

impl World {
    /// The deposits' part of the object tool box (0x006BE8C0, 0x006BEA50), each step between the
    /// slot timers and the production.
    pub(crate) fn resource_pass(&mut self) {
        // The fields grow before the regrowth (0x006BE810, RTS-01-23).
        self.field_pass();
        self.rts.objects.regrowth_step();
        if self.tick.is_multiple_of(TREE_PERIOD) {
            self.tree_pass();
        }
    }

    /// The tree list (0x006BEA50), every [`TREE_PERIOD`] steps, in list order. A cut tree's
    /// countdown loses [`TREE_COUNTDOWN_STEP`] (not below 0); at 0 a tree of its type grows on the
    /// cell if the cell and the eight around it are free (angle `Random(359)`, size 1, the row's
    /// flag bit 0), else it tries again next time. A young tree grows one percent; at
    /// [`TREE_GROWN`] it leaves the list; its amount is `max * size / 100` in tens, at least 10.
    /// A growing tree the work stroke has touched is no longer in the list: 0x006EF1B0 unlists
    /// it and clears its flag at its first stroke (RTS-01-16).
    fn tree_pass(&mut self) {
        let mut i = 0;
        while i < self.rts.objects.trees.len() {
            let Some(mut t) = self.rts.objects.trees.get(i).copied() else {
                break;
            };
            if t.object == 0 {
                t.countdown = t.countdown.saturating_sub(TREE_COUNTDOWN_STEP);
                if t.countdown == 0 && self.tree_fits(t.cell) {
                    let angle = self.rng.draw(359);
                    if let Some(id) = self.grow_tree(t.kind, t.cell, angle, 1) {
                        if let Some(o) = self.rts.objects.resources.get_mut(&id) {
                            o.flags |= 1;
                        }
                        t.object = id;
                    }
                }
                if let Some(slot) = self.rts.objects.trees.get_mut(i) {
                    *slot = t;
                }
                i += 1;
                continue;
            }
            let grown = match self.rts.objects.resources.get_mut(&t.object) {
                Some(o) => {
                    o.size = o.size.saturating_add(1);
                    o.amount = MapObjects::growing_amount(o.max, o.size);
                    o.size >= TREE_GROWN
                }
                // The object is gone without its entry going (a script's removal): the removal
                // 0x006BFC50 does not touch the list, the entry stays and nothing grows. A tree
                // the work stroke cuts was unlisted there at its first stroke.
                None => false,
            };
            if grown {
                self.rts.objects.trees.remove(i);
            } else {
                i += 1;
            }
        }
    }

    /// Whether a tree can grow on `cell` (0x0074DB70 and 0x0074DD60 with ring 1).
    fn tree_fits(&self, cell: Cell) -> bool {
        if self.grid.cell(cell).is_none() || self.grid.flags(cell) & ANCHOR_TAKEN != 0 {
            return false;
        }
        let side = self.grid.size();
        for dy in -1i32..=1 {
            for dx in -1i32..=1 {
                let (x, y) = (i32::from(cell.x) + dx, i32::from(cell.y) + dy);
                let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
                    continue;
                };
                if x >= side || y >= side {
                    continue;
                }
                let n = Cell::new(x, y);
                if self.grid.flags(n) & RING_TAKEN != 0 || self.figure_stands_on(n) {
                    return false;
                }
            }
        }
        true
    }

    fn figure_stands_on(&self, cell: Cell) -> bool {
        self.figures().any(|(_, f)| {
            !f.is_free()
                && !f.has_flag(crate::figure::figure_flags::RESERVED_ONLY)
                && f.cell == cell
        })
    }

    /// Add a tree (0x006C0560): an object at the allocator's next id with its type's full
    /// amount and the given size; a young one (size below 100) is entered into the tree list
    /// (0x0071D920, which keeps an existing entry of the cell) with its row's flag bit 0 set
    /// when it adds the entry; the callers whose cell already has the entry (the list's own
    /// grow, 0x006BEA50, and the return regrow, 0x006BC680) set the bit themselves.
    pub fn grow_tree(&mut self, kind: u16, cell: Cell, angle: u16, size: u8) -> Option<u16> {
        if Deposit::of_type(kind) != Some(Deposit::Tree) || self.grid.flags(cell) & cf::OBJECT != 0
        {
            return None;
        }
        let id = self.rts.objects.allocate()?;
        let amount = self
            .rts
            .catalog
            .as_ref()
            .and_then(|c| c.object_amount.get(&kind).copied())
            .unwrap_or(0);
        let mut tree = ResourceObject::placed(kind, cell, angle, amount);
        tree.size = size;
        self.rts.objects.resources.insert(id, tree);
        // The grown tree is one object in the engine's table: 0x006C0560 adds it through
        // 0x006C0260 at the allocator's id, so its row stands with the deposit (a save writes
        // both, and a script finds it by its cell).
        self.map_objects.place_at(
            id,
            crate::objects::MapObject {
                id,
                kind,
                cell,
                angle,
                script_id: 0,
                xdata: std::collections::BTreeMap::new(),
                dialog: false,
            },
        );
        if let Some(catalog) = self.rts.footprints.clone() {
            crate::footprint::add_object(&mut self.grid, &catalog, cell, kind, angle);
        } else {
            self.grid.or_flags(cell, cf::OBJECT);
        }
        self.blocking_changed(cell, cell);
        if size < TREE_GROWN {
            self.rts.objects.list_tree(id, kind, cell, None);
        }
        Some(id)
    }

    /// A tree cut down to less than one take (0x006BFFB0 -> 0x006BFF50): unless its row has flag
    /// `0x40`, it is entered into the tree list with a countdown of `(Random(100) + 40) * 600`
    /// (0x0071D920; nothing when the cell has an entry already, the draw is made anyway); then it
    /// leaves the table and its anchor is free (0x006BFC50).
    pub fn cut_down(&mut self, object: u16) {
        let Some(o) = self.rts.objects.resources.get(&object).copied() else {
            return;
        };
        if Deposit::of_type(o.kind) == Some(Deposit::Tree) && o.flags & 0x40 == 0 {
            let delay = self.rng.draw(100);
            self.rts
                .objects
                .list_tree(object, o.kind, o.cell, Some(delay));
        }
        self.rts.objects.remove(object);
        // It leaves the object table whole (0x006BFF50 -> 0x006BFC50: the row, its resource
        // data and its tile-list rows go; the live count drops by one), so its anchor is free
        // for scripts and for the save's table too.
        self.map_objects.remove_row(object);
        self.rts.reserved.remove(&object);
        let cell = o.cell;
        if let Some(c) = self.grid.cell(cell).copied() {
            let flags = c.flags & !(cf::OBJECT | cf::BLOCKED);
            self.grid.set_dynamic(cell, flags, c.sector, c.path_bits);
            self.blocking_changed(cell, cell);
        }
    }

    /// Coming back to a map whose state was kept (0x006BC680, `CAppSession::LoadGame` for a map
    /// dump): deposits below 75 % are raised to 75 % ([`MapObjects::restore_on_return`]); then
    /// for every cut tree in the list (object 0), in list order: `Random(100) < 76`, the cell
    /// free, then a tree of size `Random(99) + 1` at angle `Random(359)` grows there and the
    /// entry takes it.
    pub fn return_to_map(&mut self) {
        self.rts.objects.restore_on_return();
        for i in 0..self.rts.objects.trees.len() {
            let Some(t) = self.rts.objects.trees.get(i).copied() else {
                break;
            };
            if t.object != 0 || self.rng.draw(100) >= RETURN_REGROW_BELOW || !self.tree_fits(t.cell)
            {
                continue;
            }
            let size = (self.rng.draw(99) as u8).wrapping_add(1);
            let angle = self.rng.draw(359);
            if let Some(id) = self.grow_tree(t.kind, t.cell, angle, size) {
                if let Some(o) = self.rts.objects.resources.get_mut(&id) {
                    o.flags |= 1;
                }
                if let Some(slot) = self.rts.objects.trees.get_mut(i) {
                    *slot = TreeRegrowth { object: id, ..t };
                }
            }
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
    use crate::job::JobTable;
    use crate::map::MapGrid;

    fn world() -> World {
        let mut w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        let mut catalog = crate::rts::RtsCatalog::default();
        catalog.object_amount.insert(0x205, 80);
        w.rts.catalog = Some(std::sync::Arc::new(catalog));
        w.rts.objects.used.extend(1..=3);
        w.rts.objects.last_id = 3;
        let tree = ResourceObject::placed(0x205, Cell::new(10, 10), 0, 80);
        w.rts.objects.resources.insert(2, tree);
        w.map_objects.place_at(
            2,
            crate::objects::MapObject {
                id: 2,
                kind: 0x205,
                cell: Cell::new(10, 10),
                angle: 0,
                script_id: 0,
                xdata: Default::default(),
                dialog: false,
            },
        );
        w.grid.or_flags(Cell::new(10, 10), cf::OBJECT);
        w
    }

    #[test]
    fn a_cut_tree_leaves_the_object_table_and_a_regrown_one_stands_in_it() {
        // 0x006BFF50 -> 0x006BFC50: the tree leaves the object table whole (the row, its
        // resource data and its anchor) - a save writes the table, so a felled tree is not in
        // the file, and a script's ObjectExistXY at its cell is false.
        let mut w = world();
        assert!(w.map_objects.exists(Cell::new(10, 10), 0x205));
        w.cut_down(2);
        assert!(w.map_objects.object(2).is_none(), "the row left the table");
        assert!(
            w.map_objects.at(Cell::new(10, 10)).is_none(),
            "the anchor is free"
        );
        assert_eq!(w.map_objects.len(), 0);
        // And the tree that grows back (0x006C0560 -> 0x006C0260) is one object again: the
        // deposit and its row at the allocator's id.
        let entry = w.rts.objects.trees[0];
        for _ in 0..entry.countdown / TREE_COUNTDOWN_STEP {
            w.tree_pass();
        }
        let id = w.rts.objects.trees[0].object;
        assert_ne!(id, 0, "a tree grew");
        let row = w.map_objects.object(id).unwrap();
        assert_eq!((row.kind, row.cell), (0x205, Cell::new(10, 10)));
        assert!(w.map_objects.exists(Cell::new(10, 10), 0x205));
        assert!(w.rts.objects.resources.contains_key(&id));
    }

    #[test]
    fn a_cut_tree_is_listed_and_grows_back_after_its_countdown() {
        let mut w = world();
        w.cut_down(2);
        assert!(!w.rts.objects.resources.contains_key(&2));
        assert_eq!(w.grid.flags(Cell::new(10, 10)) & cf::OBJECT, 0);
        let entry = w.rts.objects.trees[0];
        assert_eq!((entry.object, entry.kind), (0, 0x205));
        assert_eq!(entry.countdown % 600, 0);
        assert!((24_000..=84_000).contains(&entry.countdown));
        // Run the list until the countdown is out: (d + 40) * 10 runs.
        let runs = entry.countdown / TREE_COUNTDOWN_STEP;
        for _ in 0..runs {
            w.tree_pass();
        }
        let entry = w.rts.objects.trees[0];
        assert_ne!(entry.object, 0, "a tree grew on the free cell");
        let young = w.rts.objects.resources[&entry.object];
        assert_eq!((young.size, young.amount, young.flags & 1), (1, 80, 1));
        assert_eq!(entry.object, 4, "the allocator's next id");
        w.tree_pass();
        let young = w.rts.objects.resources[&entry.object];
        assert_eq!((young.size, young.amount), (2, 10));
        for _ in 0..98 {
            w.tree_pass();
        }
        assert!(w.rts.objects.trees.is_empty(), "grown up, out of the list");
        let grown = w.rts.objects.resources[&entry.object];
        assert_eq!((grown.size, grown.amount), (100, 80));
    }

    #[test]
    fn the_return_regrowth_follows_the_random_stream_alone() {
        // Which cut trees stand again on a map's return is a draw per entry (RTS-01-16): the
        // same stream state gives the same trees, so a scenario that pins the stream pins the
        // picture; some state leaves the entry unregrown, another grows it.
        let outcome = |words: (u16, u16, u16)| {
            let mut w = world();
            w.cut_down(2);
            w.rng = crate::rng::GameRng::from_words(words.0, words.1, words.2);
            w.return_to_map();
            let entry = w.rts.objects.trees[0];
            (
                entry.object,
                w.rts.objects.resources.get(&entry.object).map(|t| t.size),
            )
        };
        assert_eq!(
            outcome((43821, 44821, 45821)),
            outcome((43821, 44821, 45821))
        );
        let results: Vec<_> = (1..200u16)
            .map(|n| {
                outcome((
                    n.wrapping_mul(7919),
                    n.wrapping_mul(40_503),
                    n.wrapping_mul(1_299),
                ))
            })
            .collect();
        assert!(results.iter().any(|(object, _)| *object == 0), "left cut");
        assert!(results.iter().any(|(object, _)| *object != 0), "grown back");
    }

    /// RTS-01-16 (0x006EF1B0 -> 0x0071D9C0): the first work stroke on a growing tree takes its
    /// entry out of the tree list and clears its row's flag bit 0, before any work accrues. The
    /// tree stays the size it had and stops growing; the takes only lower its amount; once it is
    /// cut down, 0x006BFF50 finds no entry on the cell and lists a fresh cut-tree entry.
    #[test]
    fn the_first_stroke_unlists_a_growing_tree_and_it_stops_growing() {
        use crate::figure::Figure;
        use crate::rts::workers::{WorkerData, WOOD};
        let mut w = world();
        let cell = Cell::new(10, 10);
        // The map's tree is cut down and grows back young (size 1, flag bit 0, listed).
        w.cut_down(2);
        let entry = w.rts.objects.trees[0];
        for _ in 0..entry.countdown / TREE_COUNTDOWN_STEP {
            w.tree_pass();
        }
        let young = w.rts.objects.trees[0].object;
        assert_ne!(young, 0, "a young tree grew on the cell");
        {
            let o = w.rts.objects.resources.get_mut(&young).unwrap();
            o.size = 40;
            o.amount = MapObjects::growing_amount(o.max, o.size);
            assert_eq!((o.size, o.amount, o.flags & 1), (40, 30, 1));
        }
        // A woodcutter at the tree with its x-data 0x1A on it, not yet at the take phase.
        let mut f = Figure {
            owner: 1,
            race: 1,
            cell: Cell::new(11, 10),
            ..Figure::default()
        };
        f.job.task = 26;
        w.insert(9, f);
        w.rts.workers.insert(
            9,
            WorkerData {
                target: young,
                ..WorkerData::default()
            },
        );
        w.work_stroke(9, WOOD);
        assert!(
            w.rts.objects.tree_entry(cell).is_none(),
            "unlisted at the first stroke, before the take"
        );
        let o = w.rts.objects.resources[&young];
        assert_eq!(o.flags & 1, 0, "the growing bit is cleared");
        assert_eq!((o.size, o.amount), (40, 30), "the stroke took nothing yet");
        assert_eq!(
            w.rts.workers.get(&9).map(|d| (d.phase, d.work)),
            Some((0, 65)),
            "only the work grew"
        );
        // The list no longer touches it: five runs leave its size and amount alone.
        for _ in 0..5 {
            w.tree_pass();
        }
        let o = w.rts.objects.resources[&young];
        assert_eq!((o.size, o.amount), (40, 30), "it stops at its size");
        // A take leaves 10; the next one cuts it down and lists a fresh cut-tree entry.
        w.rts.objects.resources.get_mut(&young).unwrap().amount = 20;
        w.rts.workers.get_mut(&9).unwrap().phase = 1;
        w.work_stroke(9, WOOD);
        let o = w.rts.objects.resources[&young];
        assert_eq!(o.amount, 10, "one take of 10, still standing");
        assert!(
            w.rts.objects.tree_entry(cell).is_none(),
            "no entry while it stands"
        );
        w.rts.workers.get_mut(&9).unwrap().phase = 1;
        w.work_stroke(9, WOOD);
        assert!(!w.rts.objects.resources.contains_key(&young), "cut down");
        let fresh = w
            .rts
            .objects
            .tree_entry(cell)
            .expect("a fresh cut-tree entry");
        let e = w.rts.objects.trees[fresh];
        assert_eq!((e.object, e.kind), (0, 0x205));
        assert!((24_000..=84_000).contains(&e.countdown));
        assert_eq!(e.countdown % 600, 0);
    }
}
