// SPDX-License-Identifier: GPL-3.0-or-later
//! The fishers (RTS-01-24): a fisher's hut's workers walk to the shore by the nearest fish
//! deposit, fish until they hold a catch, and carry it to a food store or home, where it is
//! delivered as food.
//!
//! Read from the handlers: search 0x006E98F0 (95), check 0x006E9790 (97), work 0x006E9D70 (98),
//! the walk to deliver 0x006DFB00, drop 0x006E95D0 (101).

use crate::buildings::engine_distance;
use crate::figure::Cell;
use crate::job::JobTarget;
use crate::map::cell_flags as cf;
use crate::rts::economy::jobs;
use crate::rts::goods::good;
use crate::rts::objects::Deposit;
use crate::rts::task;
use crate::rts::workers::{object_target, TAKE};
use crate::world::World;

/// A fisher looks for fish within this distance of its hut (0x006E98F0: the area query with
/// 0x28).
pub const FISH_RADIUS: u16 = 40;
/// The cells of the offset table a fisher tries around the fish for a place on the shore
/// (0x006E98F0: up to 4999).
pub const SHORE_TRIES: usize = 5000;
/// With no fish a fisher farther than this from its hut walks back (0x006E98F0: `8 <`).
pub const HOME_RANGE: u16 = 8;
/// ... to a standing place in the rings 1..=5 around the hut (0x0074EAE0 with 0x50001).
pub const HOME_RINGS: u16 = 5;
/// The catch is made once the strokes pass 7 (0x006E9D70: x-data 5 `7 <`); a stroke counts 1,
/// 4 for the master fisher (kind 32).
pub const CATCH_STROKES: u8 = 7;
/// The tool columns of the fisher: 3 the empty net (0x006EDA00, again at the drop
/// 0x006E95D0), 4 the full one (0x006E9D70).
const NET_TOOL: usize = 3;
const FULL_NET_TOOL: usize = 4;

/// The food store a fisher of `race` delivers to (0x006DFB00): the humans' 8, the orcs' 0x3F.
pub fn fisher_store(race: u8) -> Option<u8> {
    match race {
        1 => Some(8),
        5 => Some(0x3F),
        _ => None,
    }
}

impl World {
    /// The fisher's search (95, 0x006E98F0, every 3000 ms). While its hut stands: the fish
    /// deposit nearest the fisher (the engine's estimate) within [`FISH_RADIUS`] of the hut with
    /// at least one take that no fisher chose; then from the fish, in the offset table's order,
    /// the first shore cell (flag `0x800`) with path bits, without a work mark, in the fisher's
    /// sector. Found: the fish is chosen and the fisher walks to that cell (96). Else a fisher
    /// farther than [`HOME_RANGE`] from the hut walks back (99), one nearer waits again.
    pub(crate) fn fisher_search(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let (building, me) = (f.building, f.cell);
        let Some(hut) = self.rts.records.get(&building).map(|r| r.cell) else {
            self.civilian_idle(index);
            return;
        };
        if self.building_stands(building) {
            let mut best: Option<(u16, u16, Cell)> = None;
            for (&id, o) in &self.rts.objects.resources {
                if o.deposit() != Some(Deposit::Fish)
                    || o.amount < TAKE
                    || self.rts.reserved.contains(&id)
                    || engine_distance(o.cell, hut) > FISH_RADIUS
                {
                    continue;
                }
                let d = engine_distance(me, o.cell);
                if best.is_none_or(|(bd, _, _)| d < bd) {
                    best = Some((d, id, o.cell));
                }
            }
            if let Some((_, fish, at)) = best {
                if let Some(spot) = self.shore_by(index, at) {
                    self.rts.reserved.insert(fish);
                    let d = self.rts.workers.entry(index).or_default();
                    d.target = fish;
                    d.area = spot;
                    let flags = self.walk_flags(index);
                    self.enter(
                        index,
                        jobs::FISHER_WALK,
                        flags,
                        object_target(fish),
                        spot,
                        0,
                        0,
                    );
                    return;
                }
            }
        }
        if engine_distance(me, hut) > HOME_RANGE {
            if let Some(to) = self.standing_place_from(index, hut, 1, HOME_RINGS, true) {
                let flags = self.walk_flags(index);
                self.enter(
                    index,
                    jobs::FISHER_WALK_HOME,
                    flags,
                    JobTarget::default(),
                    to,
                    0,
                    0,
                );
                return;
            }
        }
        self.rearm(index);
    }

    /// The first shore cell by `fish` a fisher can stand on (0x006E98F0).
    fn shore_by(&self, index: u16, fish: Cell) -> Option<Cell> {
        let sector = self.grid.sector(self.figure(index)?.cell);
        let side = i32::from(self.grid.size());
        crate::spells::spiral()
            .iter()
            .take(SHORE_TRIES)
            .find_map(|&(dx, dy)| {
                let (x, y) = (
                    i32::from(fish.x) + i32::from(dx),
                    i32::from(fish.y) + i32::from(dy),
                );
                if !(0..side).contains(&x) || !(0..side).contains(&y) {
                    return None;
                }
                let cell = Cell::new(x as u16, y as u16);
                let c = self.grid.cell(cell)?;
                (c.flags & cf::SHORE != 0
                    && c.flags & cf::WORK == 0
                    && !self.rts.marked.contains(&cell)
                    && c.path_bits != 0
                    && c.sector == sector)
                    .then_some(cell)
            })
    }

    /// The check (97, 0x006E9790): with its fish still there the fisher fishes (98), else it
    /// walks home (99). The walk's arrival goes to the work directly (96 -> 98, 0x007693A0);
    /// this is for a fisher loaded in the job.
    pub(crate) fn fisher_check(&mut self, index: u16) {
        let fish = self.rts.workers.get(&index).map_or(0, |d| d.target);
        let there = self
            .rts
            .objects
            .resources
            .get(&fish)
            .is_some_and(|o| o.deposit() == Some(Deposit::Fish));
        if there {
            self.rts.workers.entry(index).or_default().phase = 0;
            self.enter_timed(index, jobs::FISHER_WORK, object_target(fish));
            return;
        }
        let building = self.figure(index).map_or(0, |f| f.building);
        if !self.walk_to_building(index, jobs::FISHER_WALK_HOME, building) {
            self.civilian_idle(index);
        }
    }

    /// One stroke of fishing (98, 0x006E9D70, every 8000 ms): the count (x-data 5) rises by 1
    /// (4 for the master fisher); past [`CATCH_STROKES`] the fish loses a take (10, 0x006B9C50),
    /// is free again, and the fisher carries fish (11) with the full net to a food store
    /// ([`fisher_store`] within 25 of the hut, 100) or home (99).
    pub(crate) fn fisher_work(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let kind = f.job.task;
        let step = if kind == task::MASTER_FISHER { 4 } else { 1 };
        let d = self.rts.workers.entry(index).or_default();
        d.phase = d.phase.saturating_add(step);
        if d.phase <= CATCH_STROKES {
            self.rearm(index);
            return;
        }
        d.phase = 0;
        let fish = d.target;
        self.rts.objects.take(fish, TAKE);
        self.rts.reserved.remove(&fish);
        if let Some(f) = self.figure_mut(index) {
            f.good = good::FISH;
        }
        self.hold_tools(index, FULL_NET_TOOL, 0);
        if !self.fisher_carry(index) {
            // Draft: the engine drops the job here (0x006F0EF0).
            self.civilian_idle(index);
        }
    }

    /// The fisher's walk with its catch (0x006DFB00): a store of its race ([`fisher_store`])
    /// within 25 of the hut (100), else home (99) while the hut has life; `false` when there is
    /// nowhere to go.
    pub(crate) fn fisher_carry(&mut self, index: u16) -> bool {
        let Some(f) = self.figure(index) else {
            return false;
        };
        let (race, owner, building) = (f.race, f.owner, f.building);
        let hut = self.rts.records.get(&building).map(|r| r.cell);
        let store = hut.and_then(|c| {
            fisher_store(self.engine_race(race))
                .and_then(|k| self.store_near(c, self.faction_building(race, k), owner))
        });
        if let Some(store) = store {
            if self.walk_to_building(index, jobs::FISHER_WALK_TO_STORE, store) {
                self.rts.workers.entry(index).or_default().deliver_to = store;
                return true;
            }
        }
        let alive = self
            .rts
            .records
            .get(&building)
            .is_some_and(|r| r.health != 0);
        if alive && self.walk_to_building(index, jobs::FISHER_WALK_HOME, building) {
            self.rts.workers.entry(index).or_default().deliver_to = building;
            return true;
        }
        self.rts.workers.entry(index).or_default().deliver_to = 0;
        false
    }

    /// The drop (101, 0x006E95D0): a catch is delivered (the store or hut gets a load, the
    /// owner 10 food) and the empty net taken up again; then the search (95).
    pub(crate) fn fisher_drop(&mut self, index: u16) {
        if self.figure(index).is_some_and(|f| f.good != 0) {
            self.food_drop(index);
            self.hold_tools(index, NET_TOOL, 0);
        }
        self.enter_timed(index, jobs::FISHER_SEARCH, JobTarget::default());
    }
}
