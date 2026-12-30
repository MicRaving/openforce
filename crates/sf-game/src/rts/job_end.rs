// SPDX-License-Identifier: GPL-3.0-or-later
//! How a job ends when the figure cannot go on with it: the per-job arms of the job dispatcher
//! 0x006F0EF0 (FIG-JOB-58), as far as a call without a new order reaches them - a walk with no
//! way, a building that falls, a hypnosis. An order's own leave is
//! [`World::leave_through_door`].

use crate::job::{job_flags, JobId, JobTarget};
use crate::rts::economy::jobs as eco;
use crate::rts::hunters::jobs as hunt;
use crate::rts::task;
use crate::rts::workers::{jobs, Chain, INSIDE_JOBS};
use crate::world::World;

/// The jobs of a building's worker the dispatcher has **no** arm for: the drops and checks that
/// run in the arrival tick. The base dispatch idles the figure and it keeps its building.
const NO_ARM: [JobId; 7] = [
    eco::BREEDER_DROP,
    eco::FARMER_DROP,
    eco::FARMER_CHECK_HARVEST,
    hunt::CHECK_TARGET,
    eco::SHRINE_CHECK,
    eco::FISHER_CHECK,
    eco::FISHER_DROP,
];

/// A pet's goto (107).
const PET_GOTO: JobId = JobId(107);

/// Whether the dispatcher takes a worker in job `id` off its building.
fn has_arm(id: JobId) -> bool {
    if NO_ARM.contains(&id) {
        return false;
    }
    crate::rts::economy::is_economy_job(id)
        || hunt::ALL.contains(&id)
        || Chain::of_job(id).is_some()
        || INSIDE_JOBS.contains(&id.0)
        || matches!(
            id,
            jobs::GOTO_WORK
                | jobs::BUILDER_WALK
                | jobs::BUILDER_BUILD
                | jobs::ENTER_BUILDING
                | eco::STONE_WALK_TO_STORE
                | eco::MINER_WALK_TO_STORE
                | eco::WOOD_WALK_TO_STORE
        )
        || matches!(id.0, 16 | 19 | 31 | 80 | 87 | 88 | 92)
}

/// The walks to a store other than the worker's own building.
fn carries_to_store(id: JobId) -> bool {
    matches!(
        id,
        eco::BREEDER_WALK_TO_STORE
            | eco::FARMER_WALK_TO_STORE
            | eco::FISHER_WALK_TO_STORE
            | eco::GATHERER_WALK_TO_STORE
            | hunt::WALK_TO_STORE
            | eco::WOOD_WALK_TO_STORE
            | eco::STONE_WALK_TO_STORE
            | eco::MINER_WALK_TO_STORE
            | jobs::WOOD_DROP
            | jobs::STONE_DROP
    ) || id.0 == 88
}

impl World {
    /// The dispatcher's arm for a worker's job with the teardown on (0x006F0EF0 with job 3):
    /// the worker lets go of what it chose (the work mark, the prey, the corpse), leaves its
    /// building (its place there is free again) and is a plain worker with empty hands. A plain
    /// worker that gathers for a monument only lets go. A worker inside its standing building
    /// comes out of the door first (job 69, [`World::leave_through_door`]) and the dispatcher
    /// then enters no other job: `true`. Otherwise the caller enters the idle.
    pub(crate) fn end_worker_job(&mut self, index: u16) -> bool {
        let Some(id) = self.figure(index).map(|f| f.job.id) else {
            return false;
        };
        if !has_arm(id) {
            return false;
        }
        let builder = matches!(id, jobs::BUILDER_WALK | jobs::BUILDER_BUILD);
        if self.leave_through_door(index) {
            return true;
        }
        if let Some(f) = self.figure_mut(index) {
            f.good = 0;
            if builder {
                f.building = 0;
            }
        }
        false
    }

    /// A worker's job ends and it stands idle (0x006F0EF0 with job 3).
    pub(crate) fn idle_worker(&mut self, index: u16) {
        if !self.end_worker_job(index) {
            self.enter_idle(index);
        }
    }

    /// The carriers on their way to `building` as their store, in index order.
    pub(crate) fn carriers_to(&self, building: u16) -> Vec<u16> {
        self.figures()
            .filter(|(i, f)| {
                carries_to_store(f.job.id)
                    && f.building != building
                    && self
                        .rts
                        .workers
                        .get(i)
                        .is_some_and(|d| d.deliver_to == building)
            })
            .map(|(i, _)| i)
            .collect()
    }

    /// The store a carrier walks to is gone (0x006F0EF0 with job 3 and no teardown, from the
    /// fall 0x006D85E0): while its own building has life it takes its load on - to the next
    /// store, or home - and otherwise its job ends as [`World::end_worker_job`] has it. A
    /// breeder without another store loses its meat and walks home (0x006DEC50).
    pub(crate) fn store_gone(&mut self, index: u16) {
        if let Some(d) = self.rts.workers.get_mut(&index) {
            d.deliver_to = 0;
        }
        if !self.carry_on(index) {
            self.idle_worker(index);
        }
    }

    fn carry_on(&mut self, index: u16) -> bool {
        let Some(f) = self.figure(index) else {
            return false;
        };
        let (id, building, plain) = (f.job.id, f.building, f.job.task == task::WORKER);
        let home = self
            .rts
            .records
            .get(&building)
            .filter(|r| r.health != 0)
            .map(|r| r.cell);
        if home.is_none() && !plain {
            return false;
        }
        match id {
            eco::FARMER_WALK_TO_STORE => self.farmer_carry(index),
            eco::FISHER_WALK_TO_STORE => self.fisher_carry(index),
            eco::GATHERER_WALK_TO_STORE => self.gatherer_carry(index),
            hunt::WALK_TO_STORE => self.hunter_carry_meat(index),
            eco::BREEDER_WALK_TO_STORE => {
                if self.breeder_carry(index) {
                    // The walk to a store starts at the farm's door, also here (0x006DEC50
                    // puts the breeder there first, 0x0074E9A0 -> 0x00702CD6).
                    if let Some(at) = home.and_then(|c| self.door_place(index, c)) {
                        if let Some(f) = self.figure_mut(index) {
                            f.cell = at;
                        }
                    }
                    return true;
                }
                self.drop_carried_good(index);
                self.walk_to_building(index, eco::BREEDER_WALK_HOME, building)
            }
            _ if id.0 == 88 => self.collector_carry(index),
            _ => Chain::of_job(id).is_some_and(|chain| self.walk_home(index, chain)),
        }
    }

    /// The arms of job 141 (a building's attacker, 0x006E64A0) and job 8 (a monument's,
    /// 0x006E6540): the order is emptied, which frees the attack place, the manual-target bit
    /// goes, and the figure is left in a goto (38; a pet's 107) to the cell it stands on, whose
    /// arrival idles it on its next turn. `false` for any other job.
    pub(crate) fn end_building_attack(&mut self, index: u16) -> bool {
        let Some(f) = self.figure_mut(index) else {
            return false;
        };
        if !matches!(
            f.job.id,
            JobId::WALK_TO_ATTACK_BUILDING | JobId::WALK_TO_ATTACK_MONUMENT
        ) {
            return false;
        }
        f.job.id = if f.job.task == crate::figure::KIND_PET {
            PET_GOTO
        } else {
            JobId::GOTO
        };
        f.job.target = JobTarget::default();
        f.job.action_type = 0;
        f.job.action_sub = 0;
        f.job.flags &= !(job_flags::MANUAL_HIT_TARGET | job_flags::ATTACK_ANYTHING);
        f.job.pathing_mode = 1;
        f.job.walk_to = (f.cell.x, f.cell.y);
        f.path_code = crate::direction::PathCode::default();
        f.manual = None;
        f.countdown = 0;
        true
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::figure::{Cell, Figure};
    use crate::job::JobTable;
    use crate::map::MapGrid;
    use crate::rts::catalog::{BuildingDef, RtsCatalog};
    use crate::rts::good;
    use crate::rts::objects::ResourceObject;

    const OWNER: u16 = 1;
    const HOME: Cell = Cell { x: 20, y: 20 };
    const STORE: Cell = Cell { x: 30, y: 20 };

    /// Buildings of the arms' jobs: a hut (4), the human food store (8), a farm (13).
    fn world() -> World {
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let mut catalog = RtsCatalog::default();
        for id in [4u8, 8, 13] {
            let def = BuildingDef {
                id,
                race: 1,
                life: 100,
                ..BuildingDef::default()
            };
            catalog.buildings.insert(id, def);
        }
        w.rts.catalog = Some(std::sync::Arc::new(catalog));
        w
    }

    fn build(w: &mut World, kind: u8, cell: Cell) -> u16 {
        let b = w.place_building(OWNER, kind, cell, 0, &[]).unwrap();
        w.complete_building(b);
        b
    }

    /// An employed worker of `building` in job `id`, carrying `good`.
    fn worker(w: &mut World, building: u16, task: u8, id: JobId, good: u8) -> u16 {
        let mut f = Figure {
            owner: OWNER,
            race: 1,
            cell: Cell::new(25, 25),
            building,
            good,
            ..Figure::default()
        };
        f.job.id = id;
        f.job.task = task;
        let i = w.free_slot().unwrap();
        w.insert(i, f);
        if let Some(r) = w.rts.records.get_mut(&building) {
            r.workers += 1;
        }
        i
    }

    /// The figure is an idle plain worker with empty hands and its place is free again.
    fn assert_let_go(w: &World, i: u16, building: u16, what: JobId) {
        let f = w.figure(i).unwrap();
        assert_eq!(f.job.id, jobs::NOTHING, "{what:?}: idle");
        assert_eq!(f.job.task, task::WORKER, "{what:?}: a plain worker");
        assert_eq!((f.building, f.good), (0, 0), "{what:?}: no work, no good");
        assert_eq!(w.rts.records[&building].workers, 0, "{what:?}: place free");
    }

    fn food(w: &World) -> u32 {
        w.rts
            .stocks
            .get(OWNER)
            .amount(crate::rts::goods::side_of_race(1), good::FOOD)
    }

    /// Arms 0x006E5B20 (iron), the wood and the stone twins, 0x006E5490 (gatherer), 0x006E6270
    /// (fisher), 0x006E5EF0 (shrine): the walk out or the work on an object ends.
    #[test]
    fn a_walk_out_with_no_way_frees_the_object_and_the_workplace() {
        for id in [
            jobs::WOOD_WALK,
            jobs::STONE_WALK,
            jobs::MINER_WALK,
            eco::GATHERER_WALK,
            eco::FISHER_WALK,
            eco::SHRINE_WALK,
            eco::FARMER_WALK_TO_HARVEST,
        ] {
            let mut w = world();
            let hut = build(&mut w, 4, HOME);
            let i = worker(&mut w, hut, 3, id, 0);
            let at = Cell::new(40, 40);
            w.rts
                .objects
                .resources
                .insert(900, ResourceObject::placed(0x205, at, 0, 80));
            w.rts.reserved.insert(900);
            w.mark_work(at);
            w.rts.workers.entry(i).or_default().target = 900;
            w.walk_failed(i);
            assert_let_go(&w, i, hut, id);
            assert!(!w.rts.reserved.contains(&900), "{id:?}: free to choose");
            assert_eq!(w.work_marks().count(), 0, "{id:?}: the mark is gone");
        }
    }

    /// The same arms' first test: a plain worker (kind 2) has no workplace; it keeps its kind
    /// and only its hands are emptied.
    #[test]
    fn a_plain_gatherer_only_lets_go_of_its_object() {
        let mut w = world();
        let i = worker(&mut w, 0, task::WORKER, jobs::WOOD_WALK, good::LOG);
        w.rts.reserved.insert(900);
        w.rts.workers.entry(i).or_default().target = 900;
        w.walk_failed(i);
        let f = w.figure(i).unwrap();
        assert_eq!((f.job.id, f.job.task), (jobs::NOTHING, task::WORKER));
        assert_eq!(f.good, 0);
        assert!(w.rts.reserved.is_empty());
    }

    /// Arms 0x006E4E60 (jobs 84, 89) and 0x006EA3F0's twin for the forester (75, 77, 78): the
    /// cell in x-data 3/4 loses its work mark.
    #[test]
    fn a_sower_and_a_forester_unmark_their_cell() {
        for id in [eco::FARMER_WALK_TO_SOW, jobs::FORESTER_WALK] {
            let mut w = world();
            let farm = build(&mut w, 13, HOME);
            let i = worker(&mut w, farm, 4, id, 0);
            let at = Cell::new(24, 28);
            w.mark_work(at);
            w.rts.workers.entry(i).or_default().area = at;
            w.walk_failed(i);
            assert_let_go(&w, i, farm, id);
            assert_eq!(w.work_marks().count(), 0, "{id:?}");
        }
    }

    /// The carriers' arms (0x006E4F10, 0x006E5100, 0x006E4880, 0x006E5540, 0x006E67B0,
    /// 0x006E6350, 0x006E5BE0, 0x006E4820) with the teardown on: nothing is delivered.
    #[test]
    fn a_carrier_with_no_way_pays_nothing_and_loses_its_place() {
        for id in [
            eco::FARMER_WALK_TO_STORE,
            eco::FARMER_WALK_HOME_HARVEST,
            eco::FISHER_WALK_TO_STORE,
            eco::FISHER_WALK_HOME,
            eco::GATHERER_WALK_TO_STORE,
            eco::GATHERER_WALK_HOME,
            eco::BREEDER_WALK_TO_STORE,
            eco::BREEDER_WALK_HOME,
            jobs::WOOD_HOME,
            jobs::STONE_HOME,
            jobs::MINER_HOME,
        ] {
            let mut w = world();
            let farm = build(&mut w, 13, HOME);
            let store = build(&mut w, 8, STORE);
            let i = worker(&mut w, farm, 4, id, good::MEAT);
            w.rts.workers.entry(i).or_default().deliver_to = store;
            let before = food(&w);
            w.walk_failed(i);
            assert_let_go(&w, i, farm, id);
            assert_eq!(food(&w), before, "{id:?}: nothing is delivered");
        }
    }

    /// The store arms with the teardown off, as the fall 0x006D85E0 calls them: while its own
    /// building lives the carrier takes its load to the next store, without one it goes home.
    #[test]
    fn a_carrier_whose_store_falls_goes_on_with_its_load() {
        for (id, home) in [
            (eco::FARMER_WALK_TO_STORE, eco::FARMER_WALK_HOME_HARVEST),
            (eco::FISHER_WALK_TO_STORE, eco::FISHER_WALK_HOME),
            (hunt::WALK_TO_STORE, hunt::WALK_HOME),
        ] {
            let mut w = world();
            let farm = build(&mut w, 13, HOME);
            let near = build(&mut w, 8, STORE);
            let next = build(&mut w, 8, Cell::new(20, 34));
            let i = worker(&mut w, farm, 4, id, good::MEAT);
            w.rts.workers.entry(i).or_default().deliver_to = near;
            w.crush_building(near);
            let f = w.figure(i).unwrap();
            assert_eq!((f.job.id, f.good), (id, good::MEAT));
            assert_eq!(f.job.target.index, next, "{id:?}: the next store");
            assert_eq!(w.rts.workers[&i].deliver_to, next);
            w.crush_building(next);
            let f = w.figure(i).unwrap();
            assert_eq!((f.job.id, f.good), (home, good::MEAT), "{id:?}: home");
            assert_eq!(f.building, farm, "it keeps its work");
        }
    }

    /// 0x006DEC50: a breeder has no delivery at home; without another store its meat is lost
    /// and it walks home.
    #[test]
    fn a_breeder_without_a_store_loses_its_meat() {
        let mut w = world();
        let farm = build(&mut w, 13, HOME);
        let store = build(&mut w, 8, STORE);
        let i = worker(&mut w, farm, 4, eco::BREEDER_WALK_TO_STORE, good::MEAT);
        w.rts.workers.entry(i).or_default().deliver_to = store;
        w.crush_building(store);
        let f = w.figure(i).unwrap();
        assert_eq!((f.job.id, f.good), (eco::BREEDER_WALK_HOME, 0));
    }

    /// The store arms' first test (the own building's life word `+0x11` is 0): the teardown.
    #[test]
    fn a_carrier_whose_own_building_is_dead_ends_its_job() {
        let mut w = world();
        let farm = build(&mut w, 13, HOME);
        let store = build(&mut w, 8, STORE);
        build(&mut w, 8, Cell::new(20, 34));
        let i = worker(&mut w, farm, 4, eco::FARMER_WALK_TO_STORE, good::MEAT);
        w.rts.workers.entry(i).or_default().deliver_to = store;
        w.rts.records.get_mut(&farm).unwrap().health = 0;
        w.store_gone(i);
        assert_let_go(&w, i, farm, eco::FARMER_WALK_TO_STORE);
    }

    /// Arms 0x006E5870 (hunter) and 0x006E4B10 (corpse collector): the claimed prey or corpse
    /// is free again and no longer kept from rotting.
    #[test]
    fn a_hunter_and_a_collector_release_what_they_claimed() {
        for id in [hunt::WALK_TO_CORPSE, jobs::CORPSE_WALK] {
            let mut w = world();
            let lodge = build(&mut w, 4, HOME);
            let i = worker(&mut w, lodge, 5, id, 0);
            let mut dead = Figure {
                owner: 9,
                cell: Cell::new(40, 40),
                ..Figure::default()
            };
            dead.flags |= crate::figure::figure_flags::DEAD;
            dead.job.flags |= crate::loot::KEEP_CORPSE;
            w.insert(77, dead);
            if id == hunt::WALK_TO_CORPSE {
                w.rts.hunts.insert(i, 77);
            } else {
                w.rts.corpses.insert(i, 77);
            }
            w.walk_failed(i);
            assert_let_go(&w, i, lodge, id);
            assert!(w.rts.hunts.is_empty() && w.rts.corpses.is_empty());
            let kept = w.figure(77).unwrap().job.flags & crate::loot::KEEP_CORPSE;
            assert_eq!(kept, 0, "{id:?}: it may rot");
        }
    }

    /// Arms 0x006E5680 (job 13) and the builder's (17, 18: 0x006DA9C0 frees its place).
    #[test]
    fn a_walk_to_work_or_to_a_site_frees_the_place() {
        for (id, kind) in [
            (jobs::GOTO_WORK, 3),
            (jobs::BUILDER_WALK, task::WORKER),
            (jobs::BUILDER_BUILD, task::WORKER),
        ] {
            let mut w = world();
            let hut = build(&mut w, 4, HOME);
            let i = worker(&mut w, hut, kind, id, 0);
            if kind == task::WORKER {
                w.rts.records.get_mut(&hut).unwrap().workers = 0;
            }
            w.walk_failed(i);
            assert_let_go(&w, i, hut, id);
        }
    }

    /// The inside jobs' leave handlers (0x006E4440, 0x006E46C0, 0x006E49A0, 0x006E5220):
    /// unforced and with life in the building the worker comes out through job 69 and the
    /// requested job is not entered; from a dead building it stands outside at once.
    #[test]
    fn an_inside_worker_comes_out_of_a_standing_building_first() {
        for id in INSIDE_JOBS {
            for alive in [true, false] {
                let mut w = world();
                let hut = build(&mut w, 8, HOME);
                let i = worker(&mut w, hut, 4, JobId(id), 0);
                if !alive {
                    w.rts.records.get_mut(&hut).unwrap().health = 0;
                }
                w.idle_worker(i);
                let f = w.figure(i).unwrap();
                let want = if alive {
                    jobs::EXIT_BUILDING
                } else {
                    jobs::NOTHING
                };
                assert_eq!(f.job.id, want, "job {id}, standing {alive}");
                assert_eq!((f.job.task, f.building), (task::WORKER, 0));
                assert_eq!(w.rts.records[&hut].workers, 0);
            }
        }
    }

    /// The jobs the dispatcher has no arm for keep their workplace.
    #[test]
    fn a_job_without_an_arm_only_idles() {
        for id in NO_ARM {
            let mut w = world();
            let farm = build(&mut w, 13, HOME);
            let i = worker(&mut w, farm, 4, id, 0);
            w.idle_worker(i);
            let f = w.figure(i).unwrap();
            assert_eq!((f.job.id, f.building), (jobs::NOTHING, farm), "{id:?}");
            assert_eq!(w.rts.records[&farm].workers, 1);
        }
    }

    /// Arms 0x006E64A0 (141) and 0x006E6540 (8): the attacker drops its target and is left in
    /// a goto to its own cell, a pet in its own; any other fighter idles.
    #[test]
    fn a_buildings_attacker_ends_in_a_goto_to_its_own_cell() {
        for (id, kind, want) in [
            (JobId::WALK_TO_ATTACK_BUILDING, 10, JobId::GOTO),
            (JobId::WALK_TO_ATTACK_MONUMENT, 10, JobId::GOTO),
            (
                JobId::WALK_TO_ATTACK_BUILDING,
                crate::figure::KIND_PET,
                PET_GOTO,
            ),
            (JobId(39), 10, JobId::WARRIOR_NOTHING),
        ] {
            let mut w = world();
            let hut = build(&mut w, 4, HOME);
            let i = worker(&mut w, 0, kind, id, 0);
            let f = w.figure_mut(i).unwrap();
            f.job.target = crate::rts::workers::building_target(hut);
            f.job.walk_to = (HOME.x, HOME.y);
            f.job.flags |= job_flags::MANUAL_HIT_TARGET;
            w.walk_failed(i);
            let f = w.figure(i).unwrap();
            assert_eq!(f.job.id, want, "{id:?}");
            assert_eq!(f.job.target.kind, 0);
            assert_eq!(f.job.flags & job_flags::MANUAL_HIT_TARGET, 0);
            if want != JobId::WARRIOR_NOTHING {
                assert_eq!(f.job.walk_to, (f.cell.x, f.cell.y));
            }
        }
    }
}
