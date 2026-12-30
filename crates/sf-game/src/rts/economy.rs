// SPDX-License-Identifier: GPL-3.0-or-later
//! What the economy's buildings keep and the work done inside them (RTS-01-25..-27): the loads
//! a carrier delivers to a food store, a sawmill, a stonemason's hut or a smelter and the worker
//! who turns each into ten of a good; the store a carrier walks to; the cattle breeder; the
//! production buildings' work flag (RTS-01-20).
//!
//! Read from the handlers: food worker 0x006E9EA0 / 0x006E9F90, carpenter 0x006E6950 /
//! 0x006E6A40, smelter 0x006ED590 / 0x006ED680, cattle breeder 0x006E7AC0 / 0x006E7A30 /
//! 0x006E7880 / 0x006DEC50, the store search 0x006D97D0, the work flag 0x007028E5 / 0x00702A12
//! (by 0x006DAD10, 0x006DADB0, 0x006DAE50).

use crate::buildings::engine_distance;
use crate::figure::Cell;
use crate::job::{job_flags, JobId, JobTarget};
use crate::rts::construction::{building_flags, workplace, Work};
use crate::rts::goods::{good, side_of_race};
use crate::rts::objects::Resource;
use crate::rts::workers::{building_target, DELIVERY};
use crate::rts::{task, RtsEvent};
use crate::world::{Planner, World};

/// The economy's job ids (FIG-JOB-03).
pub mod jobs {
    use crate::job::JobId;
    pub const SHRINE_DROP: JobId = JobId(4);
    pub const CARPENTER_WORK: JobId = JobId(5);
    pub const BREEDER_WALK_TO_STORE: JobId = JobId(9);
    pub const BREEDER_DROP: JobId = JobId(11);
    pub const BREEDER_WALK_HOME: JobId = JobId(15);
    pub const FARMER_WALK_TO_STORE: JobId = JobId(22);
    pub const CARPENTER_SEARCH: JobId = JobId(44);
    pub const SMELTER_SEARCH: JobId = JobId(47);
    pub const SMELTER_WORK: JobId = JobId(48);
    pub const MINER_WALK_TO_STORE: JobId = JobId(49);
    pub const GATHERER_SEARCH: JobId = JobId(51);
    pub const SHRINE_SEARCH: JobId = JobId(52);
    pub const SHRINE_WALK: JobId = JobId(53);
    pub const SHRINE_TAKE: JobId = JobId(54);
    pub const SHRINE_WALK_HOME: JobId = JobId(55);
    pub const FOOD_SEARCH: JobId = JobId(56);
    pub const FOOD_WORK: JobId = JobId(57);
    pub const GATHERER_WALK: JobId = JobId(58);
    pub const GATHERER_CHECK: JobId = JobId(59);
    pub const GATHERER_WORK: JobId = JobId(60);
    pub const GATHERER_WALK_HOME: JobId = JobId(61);
    pub const FARMER_DROP: JobId = JobId(64);
    pub const FARMER_CHECK_HARVEST: JobId = JobId(65);
    pub const GATHERER_WALK_TO_STORE: JobId = JobId(66);
    pub const GATHERER_DROP: JobId = JobId(67);
    pub const STONE_WALK_TO_STORE: JobId = JobId(72);
    pub const FARMER_WAIT: JobId = JobId(82);
    pub const FARMER_WALK_TO_SOW: JobId = JobId(84);
    pub const FARMER_SOW: JobId = JobId(85);
    pub const FARMER_WALK_HOME_SOW: JobId = JobId(86);
    pub const FARMER_WALK_TO_HARVEST: JobId = JobId(89);
    pub const FARMER_HARVEST: JobId = JobId(90);
    pub const FARMER_WALK_HOME_HARVEST: JobId = JobId(91);
    pub const WOOD_WALK_TO_STORE: JobId = JobId(93);
    pub const SHRINE_CHECK: JobId = JobId(94);
    pub const FISHER_SEARCH: JobId = JobId(95);
    pub const FISHER_WALK: JobId = JobId(96);
    pub const FISHER_CHECK: JobId = JobId(97);
    pub const FISHER_WORK: JobId = JobId(98);
    pub const FISHER_WALK_HOME: JobId = JobId(99);
    pub const FISHER_WALK_TO_STORE: JobId = JobId(100);
    pub const FISHER_DROP: JobId = JobId(101);
    pub const BREEDER_SEARCH: JobId = JobId(134);
    pub const BREEDER_FEED: JobId = JobId(135);
}

/// A carrier looks for a store within this distance of its own building (0x006D97D0 called
/// with 0x19 by 0x006DF810, 0x006DFB00, 0x006DFC70, 0x006DEC50, 0x006F1EF0, 0x006EFE10,
/// 0x006F0C40).
pub const STORE_RADIUS: u16 = 25;
/// The cattle breeder feeds this many times before it carries meat (0x006E7AC0: building
/// x-data 5 below 3).
pub const FEEDS: u16 = 3;
/// The tool column the cattle breeder feeds with (0x006E7AC0: 0x006FD783 with 0x14).
const FEED_TOOL: usize = 0x14;

/// A building's x-data the economy reads and writes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BuildingData {
    /// Loads delivered and not worked yet (key `0x28`): raised by every carrier's drop
    /// (0x006DA230 with 1), lowered by the worker inside (0x006D89D0 with 1); the store search
    /// weighs the two nearest stores by it.
    pub loads: u16,
    /// A production building has work (key `0x0E`, 0x006DAD10 / 0x006DADB0 / 0x006DAE50).
    pub has_work: bool,
    /// The cattle breeder's feeds since the last meat (key 5).
    pub fed: u16,
    /// The step the current work started at (key `0x25`): written with the step counter
    /// (CGdMain `+0xC`, our `World::tick`) when the food worker's work starts (0x006E9EA0) and
    /// again when the work re-arms (0x006E9F90) - the draw reads it as its animation phase,
    /// `now - 0x25 / 10` (0x0089D330, RENDER-01-31).
    pub anim_start: u32,
    /// The worker's countdown at that moment (key `0x20`), written beside `0x25` (0x006E9EA0).
    /// Both are transient: the engine's save writes only the building keys `0x28`, 5 and `0x0E`
    /// (RTS-01-14), so neither is saved.
    pub anim_length: u16,
}

/// The store a carrier of `race` takes a good of `resource` to, by the worker's own building
/// type: the sawmills for wood (human 5, elf 0x37: 0x006F1EF0), the stonemasons for stone
/// (dwarf 0x2E, dark elf 0x5A: 0x006F0C40), the smelters for ore (human 0xF, dwarf 0x34, orc
/// 0x3E, dark elf 0x5E; not from the dwarves' or dark elves' mithril mines 0x33 / 0x59:
/// 0x006EFE10).
pub fn refinery_for(resource: Resource, race: u8, home: u8) -> Option<u8> {
    match (resource, race) {
        (Resource::Tree, 1) => Some(5),
        (Resource::Tree, 3) => Some(0x37),
        (Resource::Stone, 2) => Some(0x2E),
        (Resource::Stone, 6) => Some(0x5A),
        (Resource::Iron, 1) => Some(0x0F),
        (Resource::Iron, 2) if home != 0x33 => Some(0x34),
        (Resource::Iron, 5) => Some(0x3E),
        (Resource::Iron, 6) if home != 0x59 => Some(0x5E),
        _ => None,
    }
}

/// Whether a building type takes loads of `resource` from the carriers' drop (the stoop
/// 0x006EF7D0 tests the sawmills 0x006C7030, the stone drop 0x006EEAD0 the stonemasons
/// 0x006C70F0, the miner's drop 0x006EBFD0 the smelters 0x006C7060).
pub fn takes_loads(kind: u8, resource: Resource) -> bool {
    match resource {
        Resource::Tree => matches!(kind, 5 | 0x37),
        Resource::Stone => matches!(kind, 0x2E | 0x5A),
        Resource::Iron => matches!(kind, 0x0F | 0x34 | 0x3E | 0x5E),
    }
}

/// The food store of a race (the delivery walks: human 8, dwarf 0x2F, elf 0x1A, orc 0x3F, dark
/// elf 0x5B). The trolls (race 4) have no entry here: their store 0x4F is fed by the corpse
/// collector's meat, which is built in [`super::corpse`] (`TROLL_STORE`, RTS-01-30).
pub fn food_store(race: u8) -> Option<u8> {
    match race {
        1 => Some(8),
        2 => Some(0x2F),
        3 => Some(0x1A),
        5 => Some(0x3F),
        6 => Some(0x5B),
        _ => None,
    }
}

/// The good the worker inside a building makes from one load (+10): a food store food
/// (0x006E9F90), a sawmill wood for the humans and elves and a stonemason's hut stone for the
/// dwarves and dark elves (0x006E6A40, by the worker's race), a smelter iron (0x006ED680).
pub fn refined_good(building: u8, race: u8) -> Option<u8> {
    match workplace(building)?.kind {
        task::FOOD_WORKER => Some(good::FOOD),
        task::SMELTER => Some(good::IRON),
        task::CARPENTER => match race {
            1 | 3 => Some(good::WOOD),
            2 | 6 => Some(good::STONE),
            _ => None,
        },
        _ => None,
    }
}

/// The search and work jobs of the workers inside: `(search, work)`.
fn refine_jobs(kind: u8) -> Option<(JobId, JobId)> {
    match kind {
        task::CARPENTER => Some((jobs::CARPENTER_SEARCH, jobs::CARPENTER_WORK)),
        task::SMELTER => Some((jobs::SMELTER_SEARCH, jobs::SMELTER_WORK)),
        task::FOOD_WORKER => Some((jobs::FOOD_SEARCH, jobs::FOOD_WORK)),
        _ => None,
    }
}

impl World {
    /// A building's economy x-data.
    pub fn building_data(&self, building: u16) -> BuildingData {
        self.rts
            .building_data
            .get(&building)
            .copied()
            .unwrap_or_default()
    }

    /// Whether a building stands (record flag 2, 0x006C6BF0): the workers' searches wait while
    /// it does not.
    pub(crate) fn building_stands(&self, building: u16) -> bool {
        self.rts
            .records
            .get(&building)
            .is_some_and(|r| r.flags & building_flags::STANDING != 0)
    }

    /// The store a carrier from `home` delivers to (0x006D97D0): among the complete buildings
    /// of type `kind` the player owns with life left within [`STORE_RADIUS`] of `home` (the
    /// engine's estimate), the nearest; when a second one was found, it is taken instead if half
    /// its waiting loads are fewer than the nearest's. The second is the nearest of those met
    /// farther than the nearest so far (a nearer one replaces the nearest without moving it to
    /// second). The buildings are met in the engine's area query order
    /// ([`World::area_visit_key`]), so of two equally near the one met later is taken.
    pub fn store_near(&self, home: Cell, kind: u8, owner: u16) -> Option<u16> {
        // `(distance, index)` of the nearest and of the second.
        let mut best: Option<(u16, u16)> = None;
        let mut second: Option<(u16, u16)> = None;
        let mut met: Vec<((u16, u16, u16), u16)> = self
            .rts
            .records
            .iter()
            .filter(|(_, r)| {
                r.kind == kind
                    && r.owner == owner
                    && r.is_complete()
                    && r.health != 0
                    && engine_distance(home, r.cell) <= STORE_RADIUS
            })
            .map(|(&index, r)| {
                let key = self.area_visit_key(home, STORE_RADIUS, index, r.kind, r.cell, r.angle);
                (key, engine_distance(home, r.cell))
            })
            .collect();
        met.sort_unstable_by_key(|(key, _)| *key);
        for ((_, _, index), d) in met {
            match best {
                Some((bd, _)) if bd < d => {
                    if second.is_none_or(|(sd, _)| d <= sd) {
                        second = Some((d, index));
                    }
                }
                _ => best = Some((d, index)),
            }
        }
        let (_, nearest) = best?;
        if let Some((_, other)) = second {
            if self.building_data(other).loads / 2 < self.building_data(nearest).loads {
                return Some(other);
            }
        }
        Some(nearest)
    }

    /// Where a building comes in the engine's area query of `radius` around `centre`
    /// (0x00718CA0 over 0x00719230; RTS-01-132): the query walks the 8 x 8 blocks of
    /// its square row by row, a building is listed in every block its footprint's box touches
    /// (MAP-01-12) and is answered the first time it is met. `(block row, block column,
    /// index)`: within a block the engine's list is in the order the buildings were added, which
    /// ours takes to be the index order.
    pub(crate) fn area_visit_key(
        &self,
        centre: Cell,
        radius: u16,
        index: u16,
        kind: u8,
        anchor: Cell,
        angle: u16,
    ) -> (u16, u16, u16) {
        let (left, top) = self
            .building_cells(kind, angle)
            .into_iter()
            .fold((0, 0), |(x, y): (i32, i32), (dx, dy, _)| {
                (x.min(dx), y.min(dy))
            });
        let block = |at: u16, offset: i32, centre: u16| {
            let edge = (i32::from(at) + offset).clamp(0, i32::from(u16::MAX)) as u16;
            edge.max(centre.saturating_sub(radius)) >> 3
        };
        (
            block(anchor.y, top, centre.y),
            block(anchor.x, left, centre.x),
            index,
        )
    }

    /// Re-arm the figure's job time (0x006F0530): the job runs again after its table dwell.
    pub(crate) fn rearm(&mut self, index: u16) {
        let Some(id) = self.figure(index).map(|f| f.job.id) else {
            return;
        };
        let dwell = self.jobs.dwell(id).max(1);
        if let Some(f) = self.figure_mut(index) {
            f.countdown = dwell;
            f.anim_length = dwell;
        }
    }

    /// Enter a job that waits its table time first (0x006E2180 with the dwell).
    pub(crate) fn enter_timed(&mut self, index: u16, id: JobId, target: JobTarget) {
        let dwell = self.jobs.dwell(id).max(1);
        let at = self.figure(index).map_or(Cell::default(), |f| f.cell);
        self.enter(index, id, 0, target, at, 0, dwell);
    }

    /// Enter a search job, which keeps the figure's time (0x006E2180 leaves the countdown of
    /// the search jobs 19, 23, 28, 32, 44, 47, 51, 52, 56, 112, 119, 126, 134): it runs on the
    /// next tick [trace T-001: the gatherers' and hunters' searches one tick after the drop].
    pub(crate) fn enter_search(&mut self, index: u16, id: JobId) {
        let at = self.figure(index).map_or(Cell::default(), |f| f.cell);
        self.enter(index, id, 0, JobTarget::default(), at, 0, 1);
    }

    /// Walk to a building's door with `id`; the run flag unless a good is carried (0x006E2180:
    /// the walk jobs run, 0x006B2790 clears it for a carrier). `false` when there is no way.
    pub(crate) fn walk_to_building(&mut self, index: u16, id: JobId, building: u16) -> bool {
        let Some(door) = self.door_of(index, building) else {
            return false;
        };
        let flags = self.walk_flags(index);
        self.enter(index, id, flags, building_target(building), door, 0, 0);
        true
    }

    /// The walk flags of a figure: running unless it carries a good.
    pub(crate) fn walk_flags(&self, index: u16) -> u16 {
        if self.figure(index).is_some_and(|f| f.good != 0) {
            0
        } else {
            job_flags::RUN_MODE
        }
    }

    /// A carrier's drop at a food store or its own building (0x006E8B40 farmer, 0x006E95D0
    /// fisher, 0x006E7880 cattle breeder, 0x006EA8D0 gatherer): the building it walked to
    /// (x-data `0x1A` / `0x10`) gets a load (0x006DA230 with `0x28`, 1), the owner 10 food
    /// (0x006A2A80 with 5 and 10), and the good is put down. Nothing when nothing is carried.
    pub(crate) fn food_drop(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        if f.good == 0 {
            return;
        }
        let (owner, race) = (f.owner, f.race);
        let to = self.rts.workers.get(&index).map_or(0, |d| d.deliver_to);
        if self.rts.records.contains_key(&to) {
            let d = self.rts.building_data.entry(to).or_default();
            d.loads = d.loads.saturating_add(1);
        }
        self.add_good(index, owner, race, good::FOOD, DELIVERY);
        if let Some(f) = self.figure_mut(index) {
            f.good = 0;
        }
    }

    /// Add to a player's goods on the side of `race` (0x006A2A80) and tell the UI which worker
    /// `figure` brought them (0x006C3880).
    pub(crate) fn add_good(&mut self, figure: u16, owner: u16, race: u8, g: u8, amount: u32) {
        self.rts
            .stocks
            .get_mut(owner)
            .add(side_of_race(race), g, amount);
        self.rts.events.push(RtsEvent::Delivered {
            figure,
            player: owner,
            good: g,
            amount,
        });
        self.stat_resource(owner, g, amount);
    }

    /// The jobs of the economy (RTS-01-23..-28); `false` when `id` is not one of them.
    pub(crate) fn economy_job(&mut self, index: u16, id: JobId, planner: &mut dyn Planner) -> bool {
        let Some(kind) = self.figure(index).map(|f| f.job.task) else {
            return false;
        };
        match id {
            jobs::FARMER_WAIT => self.farmer_wait(index),
            jobs::FARMER_SOW => self.farmer_sow(index),
            jobs::FARMER_CHECK_HARVEST => self.farmer_check_harvest(index),
            jobs::FARMER_HARVEST => self.farmer_harvest(index),
            jobs::FARMER_DROP => self.farmer_drop(index),
            jobs::FARMER_WALK_TO_SOW
            | jobs::FARMER_WALK_HOME_SOW
            | jobs::FARMER_WALK_TO_HARVEST
            | jobs::FARMER_WALK_TO_STORE
            | jobs::FARMER_WALK_HOME_HARVEST => self.economy_walk(index, id, planner),
            jobs::FISHER_SEARCH => self.fisher_search(index),
            jobs::FISHER_CHECK => self.fisher_check(index),
            jobs::FISHER_WORK => self.fisher_work(index),
            jobs::FISHER_DROP => self.fisher_drop(index),
            jobs::FISHER_WALK | jobs::FISHER_WALK_HOME | jobs::FISHER_WALK_TO_STORE => {
                self.economy_walk(index, id, planner)
            }
            jobs::BREEDER_SEARCH => self.breeder_search(index),
            jobs::BREEDER_FEED => self.breeder_feed(index),
            jobs::BREEDER_DROP => self.breeder_drop(index),
            jobs::BREEDER_WALK_TO_STORE | jobs::BREEDER_WALK_HOME => {
                self.economy_walk(index, id, planner)
            }
            jobs::GATHERER_SEARCH => self.gatherer_search(index),
            jobs::GATHERER_CHECK => self.gatherer_check(index),
            jobs::GATHERER_WORK => self.gatherer_work(index),
            jobs::GATHERER_DROP => self.gatherer_drop(index),
            jobs::GATHERER_WALK | jobs::GATHERER_WALK_HOME | jobs::GATHERER_WALK_TO_STORE => {
                self.economy_walk(index, id, planner)
            }
            jobs::SHRINE_SEARCH => self.shrine_search(index),
            jobs::SHRINE_CHECK => self.shrine_check(index),
            jobs::SHRINE_TAKE => self.shrine_take(index),
            jobs::SHRINE_DROP => self.shrine_drop(index),
            jobs::SHRINE_WALK | jobs::SHRINE_WALK_HOME => self.economy_walk(index, id, planner),
            _ => match refine_jobs(kind) {
                Some((search, work)) if id == search => self.refiner_search(index, search, work),
                Some((search, work)) if id == work => self.refiner_work(index, search),
                _ => return false,
            },
        }
        true
    }

    /// One step of an economy walk; on arrival the job the walk-step handler 0x007693A0 names
    /// (FIG-JOB-07): 84 -> 85, 86 -> 82, 89 -> 65, 22 / 91 -> 64, 96 -> 98, 99 / 100 -> 101,
    /// 9 -> 11, 15 -> 68 (the breeder goes in and starts again, 134), 58 -> 59, 61 / 66 -> 67,
    /// 53 -> 94, 55 -> 4. The steps, waits and swaps are the walk-step handler's
    /// (`crate::collision`). A walk that finds no way ends the job ([`World::walk_failed`]).
    fn economy_walk(&mut self, index: u16, id: JobId, planner: &mut dyn Planner) {
        match self.walk_step(index, planner) {
            crate::collision::Walked::Moving => return,
            crate::collision::Walked::NoWay => {
                self.walk_failed(index);
                return;
            }
            crate::collision::Walked::Arrived => {}
        }
        match id {
            jobs::FARMER_WALK_TO_SOW => {
                self.rts.workers.entry(index).or_default().phase = 0;
                self.enter_timed(index, jobs::FARMER_SOW, JobTarget::default());
            }
            jobs::FARMER_WALK_HOME_SOW => {
                self.enter_timed(index, jobs::FARMER_WAIT, JobTarget::default())
            }
            jobs::FARMER_WALK_TO_HARVEST => self.farmer_check_harvest(index),
            jobs::FARMER_WALK_TO_STORE | jobs::FARMER_WALK_HOME_HARVEST => self.farmer_drop(index),
            jobs::FISHER_WALK => {
                self.rts.workers.entry(index).or_default().phase = 0;
                let fish = self.rts.workers.get(&index).map_or(0, |d| d.target);
                self.enter_timed(
                    index,
                    jobs::FISHER_WORK,
                    crate::rts::workers::object_target(fish),
                );
            }
            jobs::FISHER_WALK_HOME | jobs::FISHER_WALK_TO_STORE => self.fisher_drop(index),
            jobs::BREEDER_WALK_TO_STORE => self.breeder_drop(index),
            // 15 -> 68 (0x007693A0, case 0xF): the breeder goes in at its farm's door — job 68
            // with the building's door dwell (0x006E25A0), no door-type test on this arm —
            // and job 68's end starts the work again (134 for the breeder). Before, it fed
            // from outside at once.
            jobs::BREEDER_WALK_HOME => {
                let building = self.figure(index).map_or(0, |f| f.building);
                let ticks = self.leave_ticks(building);
                let at = self.figure(index).map_or(Cell::default(), |f| f.cell);
                self.enter(
                    index,
                    crate::rts::workers::jobs::ENTER_BUILDING,
                    0,
                    building_target(building),
                    at,
                    0,
                    ticks,
                );
            }
            jobs::GATHERER_WALK => self.gatherer_check(index),
            jobs::GATHERER_WALK_HOME | jobs::GATHERER_WALK_TO_STORE => self.gatherer_drop(index),
            jobs::SHRINE_WALK => self.shrine_check(index),
            jobs::SHRINE_WALK_HOME => self.shrine_drop(index),
            _ => self.civilian_idle(index),
        }
    }

    /// The search of a worker inside (0x006E9EA0 food store, 0x006E6950 sawmill and
    /// stonemason, 0x006ED590 smelter): while its building stands (flag bit 1, 0x006C6BF0) and
    /// holds a load (key `0x28`) it starts the work (the job's 10000 ms), the building shows it
    /// works (flag 4, 0x006C85A0) and its work animation is phased to *now*: key `0x25` takes the
    /// step counter and `0x20` the worker's countdown (the draw's `now - 0x25 / 10`, 0x0089D330);
    /// else it waits the search's time again.
    fn refiner_search(&mut self, index: u16, _search: JobId, work: JobId) {
        let building = self.figure(index).map_or(0, |f| f.building);
        if !self.building_stands(building) || self.building_data(building).loads == 0 {
            self.rearm(index);
            return;
        }
        self.enter_timed(index, work, building_target(building));
        let (step, countdown) = (
            self.tick as u32,
            self.figure(index).map_or(0, |f| f.countdown),
        );
        let d = self.rts.building_data.entry(building).or_default();
        d.anim_start = step;
        d.anim_length = countdown;
        if let Some(r) = self.rts.records.get_mut(&building) {
            r.flags |= building_flags::WORKING;
        }
    }

    /// The work inside (0x006E9F90, 0x006E6A40, 0x006ED680): one load comes off (0x006D89D0)
    /// and the owner gets ten of the building's good ([`refined_good`]); then the search again
    /// and the work flag cleared (0x006C6170). A food store or sawmill that no longer stands
    /// stops without the load (the smelter does not test it).
    ///
    /// The pay follows the load that came off (econ12): a store whose queue is empty at the
    /// work's end - a save that loaded the keeper in the work job with no load left, or another
    /// keeper of the same store having taken the last one - pays nothing and still goes back to
    /// its search. The engine never starts the work without a load (0x006E9EA0 tests `0x28`), so
    /// this only guards a state the save can carry.
    fn refiner_work(&mut self, index: u16, search: JobId) {
        let Some(f) = self.figure(index) else { return };
        let (building, owner, race, kind) = (f.building, f.owner, f.race, f.job.task);
        let stands = kind == task::SMELTER || self.building_stands(building);
        if stands && self.building_data(building).loads > 0 {
            if let Some(d) = self.rts.building_data.get_mut(&building) {
                d.loads = d.loads.saturating_sub(1);
            }
            let made =
                self.rts.records.get(&building).and_then(|r| {
                    refined_good(self.engine_building(r.kind), self.engine_race(race))
                });
            if let Some(g) = made {
                self.add_good(index, owner, race, g, DELIVERY);
            }
        }
        self.enter_search(index, search);
        if let Some(r) = self.rts.records.get_mut(&building) {
            r.flags &= !building_flags::WORKING;
        }
    }

    /// The cattle breeder's search (0x006E7AC0, 134): while its building stands it feeds (135,
    /// the tool column `0x14` in hand) until the building has had [`FEEDS`]; then it carries
    /// meat, the count starts again, and it takes the meat to a food store ([`food_store`]
    /// within [`STORE_RADIUS`], 0x006DEC50: 9 with no tools) or, with none, the owner gets the
    /// 10 food at once and it feeds again.
    fn breeder_search(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let (building, owner, race) = (f.building, f.owner, f.race);
        if !self.building_stands(building) {
            self.rearm(index);
            return;
        }
        if self.building_data(building).fed < FEEDS {
            self.hold_tools(index, FEED_TOOL, 0);
            self.enter_timed(index, jobs::BREEDER_FEED, building_target(building));
            return;
        }
        if let Some(f) = self.figure_mut(index) {
            f.good = good::MEAT;
        }
        self.rts.building_data.entry(building).or_default().fed = 0;
        if self.breeder_carry(index) {
            self.hold_tools(index, 0, 0);
            return;
        }
        self.add_good(index, owner, race, good::FOOD, DELIVERY);
        if let Some(f) = self.figure_mut(index) {
            f.good = 0;
        }
        self.enter_search(index, jobs::BREEDER_SEARCH);
    }

    /// The breeder's walk with its meat (0x006DEC50): a food store of its race within
    /// [`STORE_RADIUS`] of its building (9); `false` without one.
    pub(crate) fn breeder_carry(&mut self, index: u16) -> bool {
        let Some(f) = self.figure(index) else {
            return false;
        };
        let (building, owner, race) = (f.building, f.owner, f.race);
        let home = self.rts.records.get(&building).map(|r| r.cell);
        let store = home.and_then(|h| {
            food_store(self.engine_race(race))
                .and_then(|k| self.store_near(h, self.faction_building(race, k), owner))
        });
        let Some(store) = store else { return false };
        if !self.walk_to_building(index, jobs::BREEDER_WALK_TO_STORE, store) {
            return false;
        }
        self.rts.workers.entry(index).or_default().deliver_to = store;
        true
    }

    /// A feed (0x006E7A30, after the job's 10000 ms): the building counts it (x-data 5 + 1).
    fn breeder_feed(&mut self, index: u16) {
        let building = self.figure(index).map_or(0, |f| f.building);
        let d = self.rts.building_data.entry(building).or_default();
        d.fed = d.fed.saturating_add(1);
        self.enter_search(index, jobs::BREEDER_SEARCH);
    }

    /// The breeder's drop at the store (0x006E7880, 11): the store gets a load and the owner
    /// 10 food; then it walks home (15) and goes in to feed again.
    fn breeder_drop(&mut self, index: u16) {
        self.food_drop(index);
        let building = self.figure(index).map_or(0, |f| f.building);
        if !self.walk_to_building(index, jobs::BREEDER_WALK_HOME, building) {
            self.enter_search(index, jobs::BREEDER_SEARCH);
        }
    }

    /// Set or clear the work flag (x-data `0x0E`) of the production buildings an army unit's
    /// goods need (0x007028E5 when its production starts, 0x00702A12 when it is released or
    /// cancelled): for each of the first four goods of its cost, wood sets the orcs' club
    /// makers (0x89, 0x006DAD10) for an orc unit and the smiths (0x006DADB0) otherwise, stone,
    /// moonsilver and iron the smiths, aria and lenya the priests (0x006DAE50); only the
    /// buildings of the player and the unit's race with life left.
    pub(crate) fn set_work_flags(&mut self, owner: u16, race: u8, cost: &[(u8, u16)], on: bool) {
        for &(g, _) in cost.iter().take(4) {
            let category = match g {
                good::WOOD if self.engine_race(race) == 5 => 2,
                good::WOOD | good::STONE | good::MOONSILVER | good::IRON => 0,
                good::ARIA | good::LENYA => 1,
                _ => continue,
            };
            let hits: Vec<u16> = self
                .rts
                .records
                .iter()
                .filter(|(_, r)| {
                    r.owner == owner
                        && r.race == race
                        && r.health != 0
                        && workplace(self.engine_building(r.kind)).map(|w| w.work)
                            == Some(Work::Produce(category))
                })
                .map(|(i, _)| *i)
                .collect();
            for b in hits {
                self.rts.building_data.entry(b).or_default().has_work = on;
            }
        }
    }

    /// After a load: the production buildings have work again for every army unit in
    /// production. The field list is the save's (chunk `0x29`, read in `sf_gamesave`; a save
    /// without it keeps the map's fields in id order).
    pub fn adopt_loaded_economy(&mut self) {
        let running: Vec<(u16, crate::rts::Production, u8)> = self
            .rts
            .monuments
            .values()
            .filter(|m| m.owner != 0 && m.progress > 0)
            .filter_map(|m| {
                m.queue.front().map(|p| {
                    (m.owner, *p, {
                        let kind = m.kind;
                        self.rts
                            .catalog
                            .as_ref()
                            .and_then(|c| c.race_of_monument(kind))
                            .or_else(|| crate::rts::objects::monument_race(kind))
                            .unwrap_or(1)
                    })
                })
            })
            .collect();
        for (owner, p, fallback) in running {
            if let crate::rts::ProductionItem::Unit(unit) = p.item {
                let cost = self
                    .rts
                    .catalog
                    .as_ref()
                    .and_then(|c| c.army.get(&unit).map(|d| d.cost.clone()))
                    .unwrap_or_default();
                let race = self
                    .rts
                    .catalog
                    .as_ref()
                    .and_then(|c| c.creature_race(p.creo))
                    .filter(|r| *r != 0)
                    .unwrap_or(fallback);
                self.set_work_flags(owner, race, &cost, true);
            }
        }
    }

    /// Turn a figure towards a cell.
    pub(crate) fn face_cell(&mut self, index: u16, cell: Cell) {
        let Some(me) = self.figure(index).map(|f| f.cell) else {
            return;
        };
        if let Some(d) = crate::handlers::direction_toward(me, cell) {
            if let Some(f) = self.figure_mut(index) {
                f.direction = d;
            }
        }
    }
}

/// Whether a job belongs to the economy's chains (for the tests and tools).
pub fn is_economy_job(id: JobId) -> bool {
    matches!(id.0, 4 | 5 | 9 | 11 | 15 | 16 | 19 | 22 | 31 | 44 | 47 | 48 | 51..=61 | 64..=67)
        || matches!(id.0, 75..=80 | 82 | 84..=86 | 87 | 88 | 89..=91 | 92 | 94..=101 | 134 | 135)
}

/// The woodcutter's, stonecutter's and miner's walk to a refinery (93, 72, 49): the chain of a
/// gathering job set.
pub fn refinery_walk(resource: Resource) -> JobId {
    match resource {
        Resource::Tree => jobs::WOOD_WALK_TO_STORE,
        Resource::Stone => jobs::STONE_WALK_TO_STORE,
        Resource::Iron => jobs::MINER_WALK_TO_STORE,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_refineries_follow_race_and_mine() {
        assert_eq!(refinery_for(Resource::Tree, 1, 4), Some(5));
        assert_eq!(refinery_for(Resource::Tree, 3, 0x18), Some(0x37));
        assert_eq!(refinery_for(Resource::Tree, 2, 0x3D), None);
        assert_eq!(refinery_for(Resource::Iron, 2, 0x31), Some(0x34));
        assert_eq!(refinery_for(Resource::Iron, 2, 0x33), None);
        assert_eq!(refinery_for(Resource::Iron, 6, 0x59), None);
        assert_eq!(refinery_for(Resource::Stone, 6, 0x58), Some(0x5A));
        assert_eq!(refined_good(5, 1), Some(good::WOOD));
        assert_eq!(refined_good(0x2E, 2), Some(good::STONE));
        assert_eq!(refined_good(5, 5), None);
        assert_eq!(refined_good(0x0F, 1), Some(good::IRON));
        assert_eq!(refined_good(8, 1), Some(good::FOOD));
        assert!(takes_loads(0x34, Resource::Iron));
        assert!(!takes_loads(4, Resource::Tree));
    }

    /// RTS-01-132: of two stores equally near, the one the engine's area query meets
    /// **later** is taken (0x006D97D0 keeps a candidate unless the best is strictly nearer), and
    /// the query goes by 8 x 8 blocks, row by row, not by building index.
    #[test]
    #[allow(clippy::expect_used, clippy::indexing_slicing)]
    fn a_tie_between_stores_goes_to_the_one_the_area_query_meets_last() {
        use crate::figure::Cell;
        use crate::rts::construction::BuildingRecord;
        let mut w = World::new(
            crate::map::MapGrid::flat(64),
            crate::job::JobTable::from_millis(&[]),
        );
        let home = Cell::new(30, 30);
        let store = |cell| BuildingRecord {
            owner: 1,
            kind: 8,
            cell,
            health: 100,
            flags: building_flags::COMPLETE,
            ..BuildingRecord::default()
        };
        // Index 1 lies south (block row 5), index 2 north (block row 2): met 2 first, then 1.
        w.rts.records.insert(1, store(Cell::new(30, 42)));
        w.rts.records.insert(2, store(Cell::new(30, 18)));
        assert_eq!(w.store_near(home, 8, 1), Some(1));
        // In one block the index order stands: the later index.
        w.rts.records.insert(1, store(Cell::new(25, 30)));
        w.rts.records.insert(2, store(Cell::new(35, 30)));
        assert_eq!(w.store_near(home, 8, 1), Some(2));
        // West is met before east within a block row, whatever the indices.
        w.rts.records.insert(1, store(Cell::new(42, 30)));
        w.rts.records.insert(2, store(Cell::new(18, 30)));
        assert_eq!(w.store_near(home, 8, 1), Some(1));
    }

    /// FIG-JOB-58 (0x007693A0 case 15 -> 68; dispatcher arm 0x006E4820): the
    /// breeder's walk home ends in the enter-building job at the farm door, not straight in
    /// the search — job 68's end starts the work (134) again.
    #[test]
    #[allow(clippy::expect_used, clippy::indexing_slicing)]
    fn a_breeder_walking_home_goes_in_at_the_door() {
        use crate::figure::Cell;
        use crate::job::JobTable;
        use crate::map::MapGrid;
        use crate::rts::construction::building_flags;
        use crate::Figure;

        let mut world = World::new(MapGrid::flat(48), JobTable::from_millis(&[]));
        world.rts.records.insert(
            5,
            crate::rts::construction::BuildingRecord {
                cell: Cell::new(20, 20),
                owner: 1,
                kind: 12,
                race: 1,
                flags: building_flags::COMPLETE | building_flags::STANDING,
                health: 100,
                ..Default::default()
            },
        );
        let mut breeder = Figure {
            owner: 1,
            race: 1,
            cell: Cell::new(21, 20),
            building: 5,
            ..Figure::default()
        };
        breeder.job.id = jobs::BREEDER_WALK_HOME;
        breeder.job.walk_to = (21, 20);
        let slot = world.free_slot().expect("a slot");
        world.insert(slot, breeder);

        world.economy_walk(slot, jobs::BREEDER_WALK_HOME, &mut crate::GridPlanner);

        assert_eq!(
            world.figure(slot).map(|f| f.job.id),
            Some(crate::rts::workers::jobs::ENTER_BUILDING),
            "arriving home enters job 68 at the door"
        );
    }

    /// econ12 (a): a store whose queue is empty pays nothing. The engine starts the work only
    /// with a load waiting (0x006E9EA0 tests x-data `0x28` before the job 0x39), and the ten food
    /// follow the load that comes off (`0x006D89D0` with 1, then `0x006A2A80` with 5 and 10), so
    /// a keeper that is in the work job with nothing in the queue - a save can load it so - must
    /// not work food out of thin air.
    #[test]
    #[allow(clippy::expect_used, clippy::indexing_slicing)]
    fn a_work_without_a_load_pays_nothing() {
        use crate::figure::Cell;
        use crate::job::JobTable;
        use crate::map::MapGrid;
        use crate::rts::construction::building_flags;
        use crate::rts::goods::good;
        use crate::rts::task;
        use crate::Figure;

        let jobs = JobTable::from_millis(&[(jobs::FOOD_WORK, 1000), (jobs::FOOD_SEARCH, 2000)]);
        let mut world = World::new(MapGrid::flat(48), jobs);
        // A complete food store of the player with its keeper in the work job and no load.
        world.rts.records.insert(
            1,
            crate::rts::construction::BuildingRecord {
                cell: Cell::new(20, 20),
                owner: 1,
                kind: 8,
                race: 1,
                flags: building_flags::COMPLETE
                    | building_flags::STANDING
                    | building_flags::WORKING,
                health: 100,
                workers: 1,
                max_workers: 1,
                ..Default::default()
            },
        );
        let mut keeper = Figure {
            owner: 1,
            race: 1,
            cell: Cell::new(21, 20),
            building: 1,
            ..Figure::default()
        };
        keeper.job.id = jobs::FOOD_WORK;
        keeper.job.task = task::FOOD_WORKER;
        keeper.countdown = 2;
        keeper.anim_length = 2;
        let slot = world.free_slot().expect("a slot");
        world.insert(slot, keeper);
        for _ in 0..10 {
            world.step(&mut crate::GridPlanner);
        }
        assert_eq!(
            world.rts.stocks.get(1).amount(0, good::FOOD),
            0,
            "no food without a load"
        );
        assert_eq!(world.building_data(1).loads, 0);
        assert_eq!(
            world.figure(slot).map(|f| f.job.id),
            Some(jobs::FOOD_SEARCH),
            "the keeper goes back to its search"
        );
        assert_eq!(
            world.rts.records[&1].flags & building_flags::WORKING,
            0,
            "the store stops showing it works"
        );
    }
}
