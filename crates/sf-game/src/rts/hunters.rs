// SPDX-License-Identifier: GPL-3.0-or-later
//! The hunters (RTS-01-19): a hunting lodge's workers shoot animals, cut up the corpses and
//! carry the meat to their race's food store, or home, where it is delivered as food.
//!
//! The chain is T-001's (FIG-JOB-13): 126 search -> 127 walk to the prey -> 128 shoot until it
//! dies -> 129 walk to the corpse -> 122 cut (seven strokes) -> 133 walk to the store or 132
//! walk home -> 123 drop -> 126, and back to the same corpse while it holds meat. The rules are
//! read from the handlers: search 0x006EBB70, check target 0x006EB6D0, hit 0x006EB970, cut
//! 0x006EB800, the walk with the meat 0x006E1D00, drop 0x006EB540.

use crate::buildings::engine_distance;
use crate::collision::Walked;
use crate::combat::reduced_damage;
use crate::figure::{figure_flags, Cell};
use crate::job::{JobId, JobTarget};
use crate::rts::gathering::HOME_RINGS;
use crate::rts::goods::good;
use crate::rts::workers::building_target;
use crate::world::{Planner, World};

/// The hunters' job ids (FIG-JOB-03).
pub mod jobs {
    use crate::job::JobId;
    pub const CHECK_TARGET: JobId = JobId(70);
    pub const CUT_CORPSE: JobId = JobId(122);
    pub const CHECK_DROP: JobId = JobId(123);
    pub const SEARCH: JobId = JobId(126);
    pub const WALK_TO_TARGET: JobId = JobId(127);
    pub const HIT_TARGET: JobId = JobId(128);
    pub const WALK_TO_CORPSE: JobId = JobId(129);
    pub const WALK_HOME: JobId = JobId(132);
    pub const WALK_TO_STORE: JobId = JobId(133);
    pub const ALL: [JobId; 9] = [
        CHECK_TARGET,
        CUT_CORPSE,
        CHECK_DROP,
        SEARCH,
        WALK_TO_TARGET,
        HIT_TARGET,
        WALK_TO_CORPSE,
        WALK_HOME,
        WALK_TO_STORE,
    ];
}

/// The food store a hunter of `race` takes its meat to (0x006E1D00): the humans' 8, the
/// elves' 0x1A, the trolls' 0x4F, the orcs' 0x3F; a dwarf's or dark elf's hunter goes home.
pub fn hunter_store(race: u8) -> Option<u8> {
    match race {
        1 => Some(8),
        3 => Some(0x1A),
        4 => Some(0x4F),
        5 => Some(0x3F),
        _ => None,
    }
}

/// The search looks for prey within this distance of the hunting lodge (0x006EBB70: the area
/// query 0x007195D0 with 60).
pub const HUNT_RADIUS: u16 = 60;
/// A hunter that finds nothing walks home when it is farther than this from its lodge
/// (0x006EBB70: the estimate `long + short * 13 / 32` against 8).
pub const HOME_RANGE: u16 = 8;
/// The longest route the search accepts to its chosen prey, in steps (0x006EBB70: 0x006CF558
/// `< 0x4B1`).
pub const HUNT_ROUTE_STEPS: u32 = 1200;
/// The cut is done after this many strokes' worth (0x006EB800: x-data 5 above 6).
pub const CUT_STROKES: u8 = 6;
/// One cut takes this much meat off the corpse (0x006EB800: 0x006FAD27 with 10); a corpse
/// with less is used up.
pub const MEAT_TAKE: u16 = 10;
/// The figure kind of the master hunter (building 31), whose stroke counts 4 (0x006EB800).
pub const MASTER_HUNTER: u8 = 13;

impl World {
    /// Whether a figure is prey for a hunter: alive, in the world and of a prey race (0x006EBB70:
    /// owner word set, flags without `RESERVED_ONLY | DEAD`, race test 0x0066DB10).
    fn is_prey(&self, index: u16) -> bool {
        let Some(catalog) = self.rts.catalog.as_ref() else {
            return false;
        };
        self.figure(index).is_some_and(|f| {
            !f.is_free()
                && !f.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                && catalog.prey_races.contains(&f.race)
        })
    }

    /// The meat a corpse holds: what is left, or its unit's full amount when it was not cut yet
    /// (2024 `MeatAmount`, set at the death by 0x006FF7E3).
    pub fn corpse_meat(&self, corpse: u16) -> u16 {
        if let Some(&m) = self.rts.meat.get(&corpse) {
            return m;
        }
        let unit = self.figure(corpse).map_or(0, |f| f.unit_id);
        self.rts
            .catalog
            .as_ref()
            .and_then(|c| c.meat.get(&unit).copied())
            .unwrap_or(0)
    }

    /// After a load: each hunter's prey from its job target, for the hunters the save did not key
    /// (the save's prey map, extras version 25, was applied before this and wins); a corpse's
    /// meat left comes from its x-data key `0x32` (SAVE-01-T54) and only a corpse the save did
    /// not key starts from its unit's full amount.
    pub fn adopt_loaded_hunters(&mut self) {
        let found: Vec<(u16, u16)> = self
            .figures()
            .filter(|(_, f)| {
                !f.is_free() && jobs::ALL.contains(&f.job.id) && f.job.target.kind == 1
            })
            .map(|(i, f)| (i, f.job.target.index))
            .collect();
        for (hunter, prey) in found {
            self.rts.hunts.entry(hunter).or_insert(prey);
        }
    }

    /// Run a hunter's job; `false` when `id` is not one of the chain.
    pub(crate) fn hunter_job(&mut self, index: u16, id: JobId, planner: &mut dyn Planner) -> bool {
        if !jobs::ALL.contains(&id) {
            return false;
        }
        match id {
            jobs::SEARCH => self.hunter_search(index),
            // The hunters' walks are ordinary walks: the step check (wait, swap, step aside) runs
            // for every one of them (PATH-01-08, FIG-JOB-07).
            jobs::WALK_TO_TARGET => match self.walk_step(index, planner) {
                Walked::Moving => {}
                Walked::Arrived => self.hunter_check_target(index),
                Walked::NoWay => self.walk_failed(index),
            },
            jobs::CHECK_TARGET => self.hunter_check_target(index),
            jobs::HIT_TARGET => self.hunter_hit(index),
            jobs::WALK_TO_CORPSE => match self.walk_step(index, planner) {
                Walked::Moving => {}
                Walked::Arrived => {
                    let dwell = self.jobs.dwell(jobs::CUT_CORPSE).max(1);
                    let target = self
                        .figure(index)
                        .map_or(JobTarget::default(), |f| f.job.target);
                    let at = self.figure(index).map_or(Cell::default(), |f| f.cell);
                    self.enter(index, jobs::CUT_CORPSE, 0, target, at, 0, dwell);
                }
                Walked::NoWay => self.walk_failed(index),
            },
            jobs::CUT_CORPSE => self.hunter_cut(index),
            jobs::WALK_HOME | jobs::WALK_TO_STORE => match self.walk_step(index, planner) {
                Walked::Moving => {}
                Walked::Arrived => self.hunter_drop(index),
                Walked::NoWay => self.walk_failed(index),
            },
            jobs::CHECK_DROP => self.hunter_drop(index),
            _ => return false,
        }
        true
    }

    /// The search (0x006EBB70). A hunter that remembers a corpse walks back to it (129). Else
    /// the nearest prey (by the engine's estimate from the hunter) within [`HUNT_RADIUS`] of the
    /// lodge, in the hunter's sector, that no other hunter chose. Only that one is then tested: it
    /// needs a standing place beside it and a route there of at most [`HUNT_ROUTE_STEPS`]; else
    /// the search found nothing, and no second prey is tried. The hunter walks up to it within its
    /// bow's reach (127, pathing mode 2 with the ranged block's range, target `{1, prey}`)
    /// [trace T-001: range 2..10 on the walk]. Nothing found: a hunter farther than
    /// [`HOME_RANGE`] from its lodge walks to a place no figure holds in the rings
    /// 1..=[`HOME_RINGS`] around it (132), else, or with no such place, it waits in the search for
    /// the job's time (5000 ms).
    fn hunter_search(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let (me, building) = (f.cell, f.building);
        let Some(lodge) = self.rts.records.get(&building).map(|r| r.cell) else {
            self.civilian_idle(index);
            return;
        };
        if let Some(&prey) = self.rts.hunts.get(&index) {
            let alive = self.is_prey(prey);
            let corpse_left = !alive
                && self
                    .figure(prey)
                    .is_some_and(|p| !p.is_free() && p.has_flag(figure_flags::DEAD))
                && self.corpse_meat(prey) >= MEAT_TAKE;
            if alive {
                self.hunter_walk_to_prey(index, prey);
                return;
            }
            if corpse_left {
                self.hunter_walk_to_corpse(index, prey);
                return;
            }
            self.rts.hunts.remove(&index);
        }
        let sector = self.grid.sector(me);
        let chosen: std::collections::BTreeSet<u16> = self.rts.hunts.values().copied().collect();
        let mut best: Option<(u16, u16)> = None;
        let candidates: Vec<(u16, Cell)> = self
            .figures()
            .map(|(i, f)| (i, f.cell))
            .filter(|(i, c)| {
                engine_distance(*c, lodge) <= HUNT_RADIUS
                    && !chosen.contains(i)
                    && self.grid.sector(*c) == sector
            })
            .collect();
        for (i, cell) in candidates {
            if !self.is_prey(i) {
                continue;
            }
            let d = engine_distance(me, cell);
            if best.is_some_and(|(bd, _)| bd <= d) {
                continue;
            }
            best = Some((d, i));
        }
        let reachable = best.map(|(_, prey)| prey).filter(|&prey| {
            self.figure(prey)
                .map(|p| p.cell)
                .and_then(|at| self.standing_place_from(index, at, 1, 1, false))
                .is_some_and(|place| self.route_within(me, place, HUNT_ROUTE_STEPS))
        });
        if let Some(prey) = reachable {
            self.rts.hunts.insert(index, prey);
            self.hunter_walk_to_prey(index, prey);
            return;
        }
        if engine_distance(me, lodge) > HOME_RANGE {
            if let Some(to) = self.standing_place_from(index, lodge, 1, HOME_RINGS, true) {
                self.enter(
                    index,
                    jobs::WALK_HOME,
                    0,
                    building_target(building),
                    to,
                    0,
                    0,
                );
                return;
            }
        }
        let dwell = self.jobs.dwell(jobs::SEARCH).max(1);
        if let Some(f) = self.figure_mut(index) {
            f.countdown = dwell;
            f.anim_length = dwell;
        }
    }

    /// The bow's reach: the ranged block's range, else the melee block's, at least 1.
    fn hunter_reach(&self, index: u16) -> (u8, u8) {
        let Some(f) = self.figure(index) else {
            return (1, 1);
        };
        let w = if f.ranged.max_range > 0 {
            f.ranged
        } else {
            f.melee
        };
        let max = u8::try_from(w.max_range.max(1)).unwrap_or(u8::MAX);
        let min = u8::try_from(w.min_range.min(w.max_range)).unwrap_or(1);
        (min.max(1), max)
    }

    fn hunter_walk_to_prey(&mut self, index: u16, prey: u16) {
        let to = self.figure(prey).map_or(Cell::default(), |p| p.cell);
        let (min, max) = self.hunter_reach(index);
        self.enter(
            index,
            jobs::WALK_TO_TARGET,
            0,
            figure_target(prey),
            to,
            max,
            0,
        );
        if let Some(f) = self.figure_mut(index) {
            f.range_min = min;
        }
    }

    fn hunter_walk_to_corpse(&mut self, index: u16, corpse: u16) {
        let at = self.figure(corpse).map_or(Cell::default(), |c| c.cell);
        let spot = self.stand_by(index, at).unwrap_or(at);
        self.enter(
            index,
            jobs::WALK_TO_CORPSE,
            0,
            figure_target(corpse),
            spot,
            0,
            0,
        );
    }

    /// The prey is gone or out of reach: forget it and search again on the next tick.
    fn hunter_lose_prey(&mut self, index: u16) {
        self.rts.hunts.remove(&index);
        let at = self.figure(index).map_or(Cell::default(), |f| f.cell);
        self.enter(index, jobs::SEARCH, 0, JobTarget::default(), at, 0, 1);
    }

    /// The arrival at the prey (job 70, 0x006EB6D0): a living prey is shot at (128, the job's
    /// time to the first shot), a dead one sends the hunter back to the search.
    fn hunter_check_target(&mut self, index: u16) {
        let prey = self.rts.hunts.get(&index).copied().unwrap_or(0);
        if !self.is_prey(prey) {
            let at = self.figure(index).map_or(Cell::default(), |f| f.cell);
            self.enter(index, jobs::SEARCH, 0, JobTarget::default(), at, 0, 1);
            return;
        }
        let dwell = self.jobs.dwell(jobs::HIT_TARGET).max(1);
        let at = self.figure(index).map_or(Cell::default(), |f| f.cell);
        self.enter(
            index,
            jobs::HIT_TARGET,
            0,
            figure_target(prey),
            at,
            0,
            dwell,
        );
        self.face(index, prey);
    }

    /// One shot (0x006EB970): damage drawn from the bow's range (`min + Random(max - min)`),
    /// reduced by the prey's armour (0x007177D0), dealt to it. A prey still alive is shot again
    /// after the job's time (1700 ms) [trace T-001: shots 17 ticks apart]; a dead one leaves a
    /// corpse with its meat and the hunter walks to it (129).
    fn hunter_hit(&mut self, index: u16) {
        let prey = self.rts.hunts.get(&index).copied().unwrap_or(0);
        if self.is_prey(prey) {
            if let (Some(me), Some(target)) =
                (self.figure(index).cloned(), self.figure(prey).cloned())
            {
                let w = if me.ranged.max_damage > 0 {
                    me.ranged
                } else {
                    me.melee
                };
                let spread = w.max_damage.saturating_sub(w.min_damage);
                let raw = w.min_damage.saturating_add(self.rng.draw(spread));
                let modifiers = self.damage_modifiers(&me, target.race, me.ranged.max_damage > 0);
                let monster_bonus = self.monster_damage_bonus(&me);
                // The engine passes the reduced roll as it is, 0 included (0x006EB970 at
                // 0x6EBA47 calls deal_damage unguarded; the zero branch wakes the prey and posts
                // the miss event on it).
                let damage = reduced_damage(&me, &target, raw, modifiers, monster_bonus);
                self.deal_damage(index, prey, damage);
            }
        }
        let alive = self.is_prey(prey);
        if alive {
            let dwell = self.jobs.dwell(jobs::HIT_TARGET).max(1);
            if let Some(f) = self.figure_mut(index) {
                f.countdown = dwell;
                f.anim_length = dwell;
            }
            self.face(index, prey);
            return;
        }
        let corpse = self
            .figure(prey)
            .is_some_and(|p| !p.is_free() && p.has_flag(figure_flags::DEAD));
        if !corpse {
            self.hunter_lose_prey(index);
            return;
        }
        self.keep_corpse(prey);
        self.hunter_walk_to_corpse(index, prey);
    }

    /// A corpse with meat is kept while meat is left (the corpse rot re-arms while the corpse's
    /// keep flag, record `+0x20F & 8`, is set: 0x006E8680) [trace T-001: an old deer's corpse
    /// (50 meat) lay 1,473 ticks until its fifth load].
    fn keep_corpse(&mut self, corpse: u16) {
        let meat = self.corpse_meat(corpse);
        self.rts.meat.insert(corpse, meat);
        if meat >= MEAT_TAKE {
            if let Some(c) = self.figure_mut(corpse) {
                c.job.flags |= crate::loot::KEEP_CORPSE;
            }
        }
    }

    /// One cutting stroke (0x006EB800): the count (x-data 5) rises by 1 (4 for the master
    /// hunter); past [`CUT_STROKES`] the hunter takes [`MEAT_TAKE`] off the corpse, carries meat
    /// and walks home. A corpse left with less than a take goes to the release delay (105) and
    /// is forgotten [trace T-001: 7 strokes of 35 ticks = 245; a young deer's 10 meat is one load].
    fn hunter_cut(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let step = if f.job.task == MASTER_HUNTER { 4 } else { 1 };
        let count = self
            .rts
            .workers
            .get(&index)
            .map_or(0, |d| d.phase)
            .saturating_add(step);
        if count <= CUT_STROKES {
            self.rts.workers.entry(index).or_default().phase = count;
            let dwell = self.jobs.dwell(jobs::CUT_CORPSE).max(1);
            if let Some(f) = self.figure_mut(index) {
                f.countdown = dwell;
                f.anim_length = dwell;
            }
            return;
        }
        self.rts.workers.entry(index).or_default().phase = 0;
        let corpse = self.rts.hunts.get(&index).copied().unwrap_or(0);
        let meat = self.corpse_meat(corpse);
        if meat < MEAT_TAKE {
            self.hunter_lose_prey(index);
            return;
        }
        let left = meat - MEAT_TAKE;
        self.rts.meat.insert(corpse, left);
        if left < MEAT_TAKE {
            self.release_corpse(corpse);
            self.rts.hunts.remove(&index);
        }
        if let Some(f) = self.figure_mut(index) {
            f.good = good::MEAT;
        }
        if !self.hunter_carry_meat(index) {
            self.civilian_idle(index);
        }
    }

    /// The walk with the meat (0x006E1D00): to the race's food store ([`hunter_store`]) within
    /// [`STORE_RADIUS`](crate::rts::economy::STORE_RADIUS) of the lodge (0x006D97D0, job 133),
    /// else home to the lodge while it has life (132). The building walked to is remembered
    /// (x-data `0x10`) for the drop. `false` when neither is reachable (the engine: the lodge has
    /// no life left; the cut then sets job 3).
    pub(crate) fn hunter_carry_meat(&mut self, index: u16) -> bool {
        let Some(f) = self.figure(index) else {
            return false;
        };
        let (building, owner, race) = (f.building, f.owner, f.race);
        let lodge = self.rts.records.get(&building).map(|r| (r.cell, r.health));
        let store = lodge.and_then(|(cell, _)| {
            hunter_store(self.engine_race(race))
                .and_then(|kind| self.store_near(cell, self.faction_building(race, kind), owner))
        });
        if let Some(store) = store {
            if self.walk_to_building(index, jobs::WALK_TO_STORE, store) {
                self.rts.workers.entry(index).or_default().deliver_to = store;
                return true;
            }
        }
        let alive = lodge.is_some_and(|(_, health)| health != 0);
        if alive && self.walk_to_building(index, jobs::WALK_HOME, building) {
            self.rts.workers.entry(index).or_default().deliver_to = building;
            return true;
        }
        self.rts.workers.entry(index).or_default().deliver_to = 0;
        false
    }

    /// A used-up corpse: no longer kept, it waits out the release delay (0x006EB800 sets job
    /// 105 on it) [trace T-001: the young deer's corpse 124 -> 105 at its only take]. Its meat
    /// stays at what is left (the engine's x-data `0x32`), so no collector takes it again.
    pub(crate) fn release_corpse(&mut self, corpse: u16) {
        self.rts.meat.insert(corpse, 0);
        let dwell = self.death_dwell(crate::loot::RELEASE_DELAY);
        let rotting = self.figure_mut(corpse).is_some_and(|c| {
            c.job.flags &= !crate::loot::KEEP_CORPSE;
            c.has_flag(figure_flags::DEAD) && !c.has_flag(figure_flags::HAS_LOOT)
        });
        if rotting {
            self.enter_corpse_job(corpse, crate::loot::RELEASE_DELAY, dwell);
        }
    }

    /// The drop at the store or the lodge (0x006EB540, on arrival from 132 or 133): the
    /// building walked to (x-data `0x10`) gets a load (0x006DA230 with `0x28`, 1) and the meat
    /// is delivered as 10 food to the owner's goods (0x006A2A80 with good 5 and 10), then the
    /// search again [trace T-001: 20 such deliveries at the lodge, 132 -> 126 on the arrival
    /// tick, the next search one tick later].
    fn hunter_drop(&mut self, index: u16) {
        self.food_drop(index);
        let at = self.figure(index).map_or(Cell::default(), |f| f.cell);
        self.enter(index, jobs::SEARCH, 0, JobTarget::default(), at, 0, 1);
    }

    /// Turn a figure towards another.
    pub(crate) fn face(&mut self, index: u16, other: u16) {
        let (Some(me), Some(them)) = (
            self.figure(index).map(|f| f.cell),
            self.figure(other).map(|f| f.cell),
        ) else {
            return;
        };
        if let Some(d) = crate::handlers::direction_toward(me, them) {
            if let Some(f) = self.figure_mut(index) {
                f.direction = d;
            }
        }
    }
}

/// A job target naming a figure.
pub(crate) fn figure_target(figure: u16) -> JobTarget {
    JobTarget {
        kind: 1,
        index: figure,
        x: 0,
        y: 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::figure::Figure;
    use crate::job::JobTable;
    use crate::map::{cell_flags as cf, MapGrid};
    use crate::rts::construction::BuildingRecord;
    use crate::rts::RtsCatalog;
    use std::sync::Arc;

    const HUNTER: u16 = 1;
    const DEER: u8 = 131;

    /// A lodge at `lodge`, its hunter at `at`, walls on every second row of a 64 x 64 map with
    /// their gaps at alternating ends (about 60 steps a corridor).
    fn hunt(walls: u16, lodge: Cell, at: Cell) -> World {
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        for row in 1..=walls {
            let gap = if row % 2 == 0 { 1 } else { 62 };
            for x in (1..63u16).filter(|x| *x != gap) {
                let c = Cell::new(x, row * 2);
                let sector = w.grid.sector(c);
                let flags = w.grid.flags(c) | cf::BLOCKED;
                w.grid.set_dynamic(c, flags, sector, 0);
            }
        }
        w.grid.recompute_path_bits();
        w.grid.label_sectors();
        w.rts.catalog = Some(Arc::new(RtsCatalog {
            prey_races: [DEER].into_iter().collect(),
            ..RtsCatalog::default()
        }));
        w.rts.records.insert(
            5,
            BuildingRecord {
                owner: 1,
                kind: 9,
                race: 1,
                cell: lodge,
                health: 100,
                ..BuildingRecord::default()
            },
        );
        let mut hunter = Figure {
            owner: 1,
            race: 1,
            cell: at,
            building: 5,
            ..Figure::default()
        };
        hunter.job.id = jobs::SEARCH;
        w.insert(HUNTER, hunter);
        w
    }

    fn deer(w: &mut World, slot: u16, at: Cell) {
        w.insert(
            slot,
            Figure {
                race: DEER,
                cell: at,
                ..Figure::default()
            },
        );
    }

    /// RTS-01-19 (0x006EBB70): only the nearest prey is tested for its way. With it behind more
    /// than 1200 steps the hunter finds nothing, though a farther deer stands in the open.
    #[test]
    fn a_hunter_tests_only_the_nearest_prey_for_its_way() {
        let home = Cell::new(30, 1);
        let mut w = hunt(24, home, home);
        deer(&mut w, 7, Cell::new(30, 49));
        deer(&mut w, 8, Cell::new(30, 9));
        w.hunter_search(HUNTER);
        assert_eq!(w.rts.hunts.get(&HUNTER), Some(&8), "four corridors off");

        // The same deer behind the maze as the nearest one: a second in the top corridor, farther
        // off by the estimate, is not tried.
        let mut w = hunt(24, home, home);
        deer(&mut w, 7, Cell::new(30, 49));
        w.hunter_search(HUNTER);
        assert_eq!(w.rts.hunts.get(&HUNTER), None, "over 1200 steps");
        let at = Cell::new(1, 1);
        let mut w = hunt(24, home, at);
        deer(&mut w, 7, Cell::new(1, 49));
        deer(&mut w, 8, Cell::new(60, 1));
        w.hunter_search(HUNTER);
        assert_eq!(w.rts.hunts.get(&HUNTER), None, "no second prey is tried");
    }

    /// Nothing to hunt: farther than 8 from the lodge the hunter walks to a free place in the five
    /// rings around it, nearer it waits.
    #[test]
    fn a_hunter_with_nothing_to_hunt_goes_back_to_its_lodge() {
        let lodge = Cell::new(30, 30);
        let mut w = hunt(0, lodge, Cell::new(39, 30));
        w.hunter_search(HUNTER);
        let job = w.figure(HUNTER).map(|f| f.job).unwrap_or_default();
        assert_eq!(job.id, jobs::WALK_HOME);
        let to = Cell::new(job.walk_to.0, job.walk_to.1);
        assert_ne!(to, lodge);
        assert!(engine_distance(to, lodge) <= HOME_RINGS);

        let mut w = hunt(0, lodge, Cell::new(38, 30));
        w.hunter_search(HUNTER);
        assert_eq!(w.figure(HUNTER).map(|f| f.job.id), Some(jobs::SEARCH));
    }
}
