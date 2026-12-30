// SPDX-License-Identifier: GPL-3.0-or-later
//! The trolls' corpse collector (RTS-01-30): a corpse collector's workers carry dead figures to
//! a troll food store (or their own building), where a corpse is worth 20 food.
//!
//! Read from the handlers: search 0x006E8290 (19), check 0x006E7EC0 (31), cut 0x006E8140 (87),
//! drop 0x006E7FB0 (92); the walks 16, 88 and 80 are the walk-step handler's (0x007693A0:
//! 16 -> 31, 80 / 88 -> 92); the corpse map at the figure manager `+700` (0x006DF5C0 sets a
//! worker's corpse, 0x006DF620 forgets it, 0x006DF680 reads it, 0x006DF530 finds the worker that
//! chose a corpse) and the delivery walk 0x006DF3D0.

use crate::buildings::engine_distance;
use crate::figure::{figure_flags, Cell};
use crate::job::{JobId, JobTarget};
use crate::rts::goods::good;
use crate::rts::hunters::figure_target;
use crate::rts::workers::{building_target, jobs, Walked};
use crate::rts::{task, RtsEvent};
use crate::world::{Planner, World};

/// The search looks for corpses within this distance of the collector's building
/// (0x006E8290: the area query 0x007195D0 with 0x3C).
pub const SEARCH_RADIUS: u16 = 60;
/// A collector that finds nothing walks home when it is farther than this from its building
/// (0x006E8290: the estimate `long + short * 13 / 32` against 8).
pub const HOME_RANGE: u16 = 8;
/// The standing rings at the building it walks back to (0x0074EAE0 with 0x50001, lenient).
pub const HOME_RINGS: u16 = 5;
/// The cut has this many runs (0x006E8140: the count x-data 5 below 6 waits).
pub const CUT_STROKES: u8 = 6;
/// One cut takes this much meat off the corpse (0x006E8140: 0x006FAD27 with 10); a corpse with
/// less than this left is released (job 105).
pub const MEAT_TAKE: u16 = 10;
/// A corpse must hold at least this to be chosen (0x006E8290: x-data `0x32` `9 <`).
pub const MIN_MEAT: u16 = 10;
/// A cut corpse is delivered as this much food to its owner (0x006E7FB0: 0x006A2A80 with good 5
/// and 0x14).
pub const FOOD_DELIVERED: u32 = 20;
/// The troll food store a troll collector takes its meat to, and the radius (0x006DF3D0:
/// 0x006D97D0 with 0x4F and 0x19).
pub const TROLL_STORE: u8 = 0x4F;
pub const STORE_RADIUS: u16 = 25;

impl World {
    /// Whether a corpse is a collector's target (0x006E8290): the engine takes a figure whose
    /// record `+28` is -1 or whose flags hold `0x0A` (the dead bit among them), that carries no
    /// loot (`HAS_LOOT`), is not prey (the race test 0x0066DB10 is 0, the opposite of the
    /// hunter's) and holds at least [`MIN_MEAT`] (x-data `0x32` above 9). Ours needs the `DEAD` flag too:
    /// a reserved production figure (flags `0x02`) is no corpse (draft).
    fn is_corpse(&self, corpse: u16) -> bool {
        let Some(catalog) = self.rts.catalog.as_ref() else {
            return false;
        };
        self.figure(corpse).is_some_and(|f| {
            !f.is_free()
                && f.has_flag(figure_flags::DEAD)
                && !f.has_flag(figure_flags::HAS_LOOT)
                && !f.has_flag(figure_flags::RESERVED_ONLY)
                && !catalog.prey_races.contains(&f.race)
                && self.corpse_meat(corpse) >= MIN_MEAT
        })
    }

    /// After a load: each collector's corpse from its job target (the corpse map `+700` is not
    /// read, as the hunters' prey map is not, RTS-01-14).
    pub fn adopt_loaded_collectors(&mut self) {
        let found: Vec<(u16, u16)> = self
            .figures()
            .filter(|(_, f)| {
                !f.is_free()
                    && f.job.target.kind == 1
                    && matches!(
                        f.job.id,
                        jobs::CORPSE_WALK | jobs::CORPSE_CHECK | jobs::CORPSE_CUT
                    )
            })
            .map(|(i, f)| (i, f.job.target.index))
            .collect();
        for (worker, corpse) in found {
            self.rts.corpses.insert(worker, corpse);
        }
    }

    /// The collector's search (19, 0x006E8290, every 2000 ms): a collector that remembers a
    /// corpse walks back to it (16). Else the nearest corpse in the sector the collector stands in within
    /// [`SEARCH_RADIUS`] of the building's anchor that no other collector chose, nearest the
    /// building by the engine's estimate; the corpse's cell is marked (`0x100`) and the
    /// collector walks to it (16). Nothing: farther than [`HOME_RANGE`] from the building it
    /// walks to a standing place in the rings [`HOME_RINGS`] around it (80), else it waits.
    pub(crate) fn corpse_search(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let (me, building) = (f.cell, f.building);
        let Some(home) = self.rts.records.get(&building).map(|r| r.cell) else {
            self.civilian_idle(index);
            return;
        };
        if let Some(&corpse) = self.rts.corpses.get(&index) {
            if self.is_corpse(corpse) {
                self.corpse_walk(index, corpse);
                return;
            }
            self.rts.corpses.remove(&index);
        }
        let sector = self.grid.sector(me);
        let taken: std::collections::BTreeSet<u16> = self.rts.corpses.values().copied().collect();
        let mut best: Option<(u16, u16)> = None;
        let candidates: Vec<(u16, Cell)> = self.figures().map(|(i, f)| (i, f.cell)).collect();
        for (i, cell) in candidates {
            if taken.contains(&i)
                || self.grid.sector(cell) != sector
                || engine_distance(cell, home) > SEARCH_RADIUS
                || !self.is_corpse(i)
            {
                continue;
            }
            let d = engine_distance(home, cell);
            if best.is_some_and(|(bd, _)| bd <= d) {
                continue;
            }
            best = Some((d, i));
        }
        if let Some((_, corpse)) = best {
            self.rts.corpses.insert(index, corpse);
            let cell = self.figure(corpse).map_or(me, |c| c.cell);
            self.mark_work(cell);
            self.corpse_walk(index, corpse);
            return;
        }
        if engine_distance(me, home) > HOME_RANGE {
            if let Some(to) = self.standing_place_from(index, home, 1, HOME_RINGS, true) {
                let flags = self.walk_flags(index);
                self.enter(
                    index,
                    jobs::CORPSE_WALK_HOME,
                    flags,
                    building_target(building),
                    to,
                    0,
                    0,
                );
                return;
            }
        }
        self.rearm(index);
    }

    /// The walk to the corpse (16): to the free cell nearest it in the collector's sector; the
    /// job's target is the figure.
    fn corpse_walk(&mut self, index: u16, corpse: u16) {
        let at = self.figure(corpse).map_or(Cell::default(), |c| c.cell);
        let spot = self.stand_by(index, at).unwrap_or(at);
        let flags = self.walk_flags(index);
        self.enter(
            index,
            jobs::CORPSE_WALK,
            flags,
            figure_target(corpse),
            spot,
            0,
            0,
        );
    }

    /// The arrival at a corpse (31, 0x006E7EC0): the collector turns to it, puts its tools down
    /// and cuts (87, its 10000 ms).
    pub(crate) fn corpse_check(&mut self, index: u16) {
        let corpse = self.rts.corpses.get(&index).copied().unwrap_or(0);
        if !self.is_corpse(corpse) {
            self.rts.corpses.remove(&index);
            self.enter_search(index, jobs::CORPSE_SEARCH);
            return;
        }
        let at = self.figure(corpse).map_or(Cell::default(), |c| c.cell);
        self.face_cell(index, at);
        self.hold_tools(index, 0, 0);
        self.rts.workers.entry(index).or_default().phase = 0;
        self.enter_timed(index, jobs::CORPSE_CUT, figure_target(corpse));
    }

    /// One run of the cut (87, 0x006E8140, every 10000 ms): the count (x-data 5) rises; before
    /// the [`CUT_STROKES`]th the job runs again. On the sixth the corpse loses [`MEAT_TAKE`];
    /// with less than a take left it goes to the release delay and is forgotten. The collector
    /// carries meat and walks to (88) a troll food store within [`STORE_RADIUS`] of its
    /// building if it is a troll, else home (80) to its building while it has life; with no way
    /// it idles.
    pub(crate) fn corpse_cut(&mut self, index: u16) {
        let d = self.rts.workers.entry(index).or_default();
        d.phase = d.phase.saturating_add(1);
        if d.phase < CUT_STROKES {
            self.rearm(index);
            return;
        }
        d.phase = 0;
        let corpse = self.rts.corpses.get(&index).copied().unwrap_or(0);
        let meat = self.corpse_meat(corpse);
        if meat < MEAT_TAKE {
            self.rts.corpses.remove(&index);
            self.enter_search(index, jobs::CORPSE_SEARCH);
            return;
        }
        let left = meat - MEAT_TAKE;
        self.rts.meat.insert(corpse, left);
        self.rts
            .marked
            .remove(&self.figure(corpse).map_or(Cell::default(), |c| c.cell));
        if left < MEAT_TAKE {
            self.release_corpse(corpse);
            self.rts.corpses.remove(&index);
        }
        if let Some(f) = self.figure_mut(index) {
            f.good = good::MEAT;
        }
        self.hold_tools(index, 0, 0);
        if !self.collector_carry(index) {
            self.civilian_idle(index);
        }
    }

    /// The collector's walk with its meat (0x006DF3D0, [`World::collector_drop_target`]);
    /// `false` when there is nowhere to go.
    pub(crate) fn collector_carry(&mut self, index: u16) -> bool {
        let Some(f) = self.figure(index) else {
            return false;
        };
        let (race, owner, building) = (f.race, f.owner, f.building);
        if let Some(to) = self.collector_drop_target(index, race, owner, building) {
            self.rts.workers.entry(index).or_default().deliver_to = to.1;
            self.enter(
                index,
                to.0,
                self.walk_flags(index),
                building_target(to.1),
                to.2,
                0,
                0,
            );
            return true;
        }
        false
    }

    /// Where a cut corpse goes (0x006DF3D0): a troll collector takes it to a troll food store
    /// within [`STORE_RADIUS`] of its building (88); any other, or a troll with no store, walks
    /// home with it (80) while its building has life. The walk's standing cell is the door.
    fn collector_drop_target(
        &self,
        index: u16,
        race: u8,
        owner: u16,
        building: u16,
    ) -> Option<(JobId, u16, Cell)> {
        if race == 4 {
            let home = self.rts.records.get(&building).map(|r| r.cell);
            if let Some(store) = home.and_then(|cell| self.store_near(cell, TROLL_STORE, owner)) {
                if let Some(door) = self.door_of(index, store) {
                    return Some((jobs::CORPSE_WALK_TO_STORE, store, door));
                }
            }
        }
        let alive = self
            .rts
            .records
            .get(&building)
            .is_some_and(|r| r.health != 0);
        if alive {
            if let Some(door) = self.door_of(index, building) {
                return Some((jobs::CORPSE_WALK_HOME, building, door));
            }
        }
        None
    }

    /// The drop (92, 0x006E7FB0): the building walked to (x-data `0x10`) gets a load, the owner
    /// [`FOOD_DELIVERED`] food (0x006A2A80 with good 5), and the meat is put down; then the
    /// search (19).
    pub(crate) fn corpse_drop(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let (carried, owner, race) = (f.good, f.owner, f.race);
        if carried != 0 {
            let to = self.rts.workers.get(&index).map_or(0, |d| d.deliver_to);
            if self.rts.records.contains_key(&to) {
                let d = self.rts.building_data.entry(to).or_default();
                d.loads = d.loads.saturating_add(1);
            }
            self.rts.stocks.get_mut(owner).add(
                crate::rts::goods::side_of_race(race),
                good::FOOD,
                FOOD_DELIVERED,
            );
            self.rts.events.push(RtsEvent::Delivered {
                figure: index,
                player: owner,
                good: good::FOOD,
                amount: FOOD_DELIVERED,
            });
            self.stat_resource(owner, good::FOOD, FOOD_DELIVERED);
            if let Some(f) = self.figure_mut(index) {
                f.good = 0;
            }
        }
        self.enter_search(index, jobs::CORPSE_SEARCH);
    }

    /// The corpse collector's jobs; `false` when `id` is not one of them.
    pub(crate) fn corpse_job(&mut self, index: u16, id: JobId, planner: &mut dyn Planner) -> bool {
        match id {
            jobs::CORPSE_SEARCH => self.corpse_search(index),
            jobs::CORPSE_WALK => match self.rts_walk(index, planner) {
                Walked::Stepped => {}
                Walked::Arrived => {
                    let target = self
                        .figure(index)
                        .map_or(JobTarget::default(), |f| f.job.target);
                    let at = self.figure(index).map_or(Cell::default(), |f| f.cell);
                    self.enter(index, jobs::CORPSE_CHECK, 0, target, at, 0, 0);
                }
                Walked::NoWay => self.walk_failed(index),
            },
            jobs::CORPSE_CHECK => self.corpse_check(index),
            jobs::CORPSE_CUT => self.corpse_cut(index),
            jobs::CORPSE_WALK_TO_STORE | jobs::CORPSE_WALK_HOME => {
                match self.rts_walk(index, planner) {
                    Walked::Stepped => {}
                    Walked::Arrived => self.corpse_drop(index),
                    // No way on: the engine dispatches job 3 (0x007693A0 -> 0x006F0EF0), not the
                    // drop (92), so no food is paid and the walk is cancelled.
                    Walked::NoWay => self.walk_failed(index),
                }
            }
            jobs::CORPSE_DROP => self.corpse_drop(index),
            _ => return false,
        }
        true
    }
}

/// The figure kind of the corpse collector (0x006EDA00 building 0x52); kept here so the tests
/// can name it.
pub const TASK: u8 = task::CORPSE_COLLECTOR;

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::figure::Figure;
    use crate::job::JobTable;
    use crate::map::MapGrid;
    use crate::path::SearchResult;

    #[test]
    fn the_corpse_collector_numbers_are_the_engine_s() {
        assert_eq!(SEARCH_RADIUS, 60);
        assert_eq!(HOME_RANGE, 8);
        assert_eq!(CUT_STROKES, 6);
        assert_eq!(MEAT_TAKE, 10);
        assert_eq!(FOOD_DELIVERED, 20);
        assert_eq!(TROLL_STORE, 0x4F);
        assert_eq!(STORE_RADIUS, 25);
        assert_eq!(TASK, 29);
    }

    /// A planner that finds no route anywhere.
    struct NoRoute;

    impl Planner for NoRoute {
        fn plan(&mut self, _: &World, _: u16, _: Cell, _: Cell) -> Option<SearchResult> {
            None
        }
    }

    #[test]
    fn a_carrier_with_no_way_to_its_store_pays_no_food() {
        // 0x007693A0's no-way branch dispatches job 3, not the drop (92): the walk home or to the
        // store that finds no way credits nothing (the drop's 20 food stays with the arrival).
        let jobs = JobTable::from_millis(&[
            (JobId::NOTHING, 500),
            (JobId::GOTO, 790),
            (jobs::CORPSE_WALK_HOME, 790),
            (jobs::CORPSE_WALK_TO_STORE, 790),
        ]);
        let mut world = World::new(MapGrid::flat(64), jobs);
        let owner = 1;
        let mut carrier = Figure {
            owner,
            race: 4,
            cell: Cell::new(10, 10),
            good: good::MEAT,
            ..Figure::default()
        };
        carrier.job.id = jobs::CORPSE_WALK_HOME;
        carrier.job.target = building_target(5);
        world.insert(40, carrier);
        let side = crate::rts::goods::side_of_race(4);
        let before = world.rts.stocks.get(owner).amount(side, good::FOOD);
        world.corpse_job(40, jobs::CORPSE_WALK_HOME, &mut NoRoute);
        assert_eq!(
            world.rts.stocks.get(owner).amount(side, good::FOOD),
            before,
            "no food is paid on a walk with no way on"
        );
        assert!(
            world
                .figure(40)
                .is_some_and(|f| f.job.id != jobs::CORPSE_DROP),
            "the figure does not run the drop"
        );
    }
}
