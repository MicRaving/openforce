// SPDX-License-Identifier: GPL-3.0-or-later
//! The elves' gatherer and the shrine worker (RTS-01-28): the woodcutter's shape on other
//! deposits. A gatherer (building 0x21, kind 25) picks a berry bush's fruit and carries it to
//! the elves' food store or home, where it is delivered as food; a shrine worker (buildings
//! 0x10, 0x1B, 0x45, 99, kind 21) takes Aria or Lenya and brings it home as itself.
//!
//! Read from the handlers: gatherer search 0x006EABD0 (51), check 0x006EAA60 (59), work
//! 0x006EAFF0 (60), the walk to deliver 0x006DFC70, drop 0x006EA8D0 (67); shrine search
//! 0x006ED060 (52), check 0x006ECEF0 (94), take 0x006ED420 (54), drop 0x006ECDB0 (4).

use crate::buildings::engine_distance;
use crate::figure::Cell;
use crate::job::JobTarget;
use crate::rts::economy::jobs;
use crate::rts::goods::good;
use crate::rts::objects::Deposit;
use crate::rts::workers::{object_target, stroke_work, DELIVERY, TAKE};
use crate::world::World;

/// The gatherer and the shrine worker look within this distance of their building
/// (0x006EABD0, 0x006ED060: the area query with 0x1E).
pub const DEPOSIT_RADIUS: u16 = 30;
/// A gatherer's stroke is the kind's work times 14 / 10 (0x006EAFF0).
pub const GATHER_FACTOR: (u16, u16) = (14, 10);
/// With nothing to gather a gatherer farther than this from its building walks back
/// (0x006EABD0: `8 <`), to a standing place in the rings 1..=5 (0x0074EAE0 with 0x50001).
pub const HOME_RANGE: u16 = 8;
pub const HOME_RINGS: u16 = 5;
/// The shrine worker takes its load on the sixth run of the take (0x006ED420: x-data 5 `< 6`
/// waits).
pub const MANA_STROKES: u8 = 6;
/// The tool columns: the gatherer's basket 0xB (0x006EABD0), the shrine worker's 0xF for the
/// humans and dark elves (0x006EDA00).
const BASKET_TOOL: usize = 0x0B;

/// The deposit a shrine worker of `race` takes (0x006ED060): Aria for the humans and dark elves,
/// Lenya for the elves and orcs, none for the others.
pub fn shrine_deposit(race: u8) -> Option<Deposit> {
    match race {
        1 | 6 => Some(Deposit::AriaSpring),
        3 | 5 => Some(Deposit::LenyaHerb),
        _ => None,
    }
}

impl World {
    /// The nearest deposit of `kind` to `centre` within [`DEPOSIT_RADIUS`] that holds a take,
    /// no worker chose, and has a standing place on the ring around it (0x0074EAE0 with ring
    /// 1, lenient); with that place. Draft: the engine also wants the place's path estimate from
    /// the worker under 600 (0x006CF558 `< 0x259`), not modelled (as the stone search).
    fn nearest_deposit(&self, index: u16, centre: Cell, kind: Deposit) -> Option<(u16, Cell)> {
        let mut best: Option<(u16, u16)> = None;
        for (&id, o) in &self.rts.objects.resources {
            if o.deposit() != Some(kind)
                || o.amount < TAKE
                || self.rts.reserved.contains(&id)
                || engine_distance(o.cell, centre) > DEPOSIT_RADIUS
            {
                continue;
            }
            let d = engine_distance(centre, o.cell);
            if best.is_some_and(|(bd, _)| bd <= d) {
                continue;
            }
            if self
                .standing_place_from(index, o.cell, 1, 1, false)
                .is_none()
            {
                continue;
            }
            best = Some((d, id));
        }
        let (_, id) = best?;
        let at = self.rts.objects.resources.get(&id)?.cell;
        Some((id, self.standing_place_from(index, at, 1, 1, false)?))
    }

    /// The gatherer's search (51, 0x006EABD0, every 2000 ms): an elf's gatherer whose building
    /// stands takes the nearest berry bush to its building ([`World::nearest_deposit`]) and
    /// walks to it (58, the basket in hand). Else one farther than [`HOME_RANGE`] walks back
    /// (61), one nearer waits again.
    pub(crate) fn gatherer_search(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let (building, race, me) = (f.building, f.race, f.cell);
        let Some(home) = self.rts.records.get(&building).map(|r| r.cell) else {
            self.civilian_idle(index);
            return;
        };
        let found = if self.building_stands(building) && self.engine_race(race) == 3 {
            self.nearest_deposit(index, home, Deposit::BerryBush)
        } else {
            None
        };
        if let Some((bush, spot)) = found {
            self.rts.reserved.insert(bush);
            self.rts.workers.entry(index).or_default().target = bush;
            let flags = self.walk_flags(index);
            self.enter(
                index,
                jobs::GATHERER_WALK,
                flags,
                object_target(bush),
                spot,
                0,
                0,
            );
            self.hold_tools(index, BASKET_TOOL, 0);
            return;
        }
        if engine_distance(me, home) > HOME_RANGE {
            if let Some(to) = self.standing_place_from(index, home, 1, HOME_RINGS, true) {
                let flags = self.walk_flags(index);
                self.enter(
                    index,
                    jobs::GATHERER_WALK_HOME,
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

    /// The arrival at the bush (59, 0x006EAA60): with the bush there the work starts (60, its
    /// count and work at 0, facing it, the basket put down), else the search again.
    pub(crate) fn gatherer_check(&mut self, index: u16) {
        let bush = self.rts.workers.get(&index).map_or(0, |d| d.target);
        let at = self
            .rts
            .objects
            .resources
            .get(&bush)
            .filter(|o| o.deposit() == Some(Deposit::BerryBush))
            .map(|o| o.cell);
        let Some(at) = at else {
            self.rts.reserved.remove(&bush);
            self.enter_search(index, jobs::GATHERER_SEARCH);
            return;
        };
        let d = self.rts.workers.entry(index).or_default();
        d.phase = 0;
        d.work = 0;
        self.enter_timed(index, jobs::GATHERER_WORK, object_target(bush));
        self.face_cell(index, at);
        self.hold_tools(index, 0, 0);
    }

    /// One stroke (60, 0x006EAFF0, every 4200 ms): the kind's work ([`stroke_work`]) times
    /// [`GATHER_FACTOR`] is added; once the sum reaches `rts.work_needed` the next stroke takes
    /// 10 from the bush, frees it, and the gatherer carries fruit (6) to the elves' food store
    /// (0x1A within 25 of its building, 66) or home (61).
    pub(crate) fn gatherer_work(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let (kind, race, owner, building) = (f.job.task, f.race, f.owner, f.building);
        let data = self.rts.workers.get(&index).copied().unwrap_or_default();
        if data.phase == 0 {
            let add = stroke_work(kind) * GATHER_FACTOR.0 / GATHER_FACTOR.1;
            let d = self.rts.workers.entry(index).or_default();
            d.work = d.work.saturating_add(add);
            if d.work >= self.rules.work_needed {
                d.phase = 1;
            }
            self.rearm(index);
            return;
        }
        let bush = data.target;
        self.rts.objects.take(bush, TAKE);
        self.rts.reserved.remove(&bush);
        if let Some(d) = self.rts.workers.get_mut(&index) {
            d.phase = 0;
            d.work = 0;
        }
        if let Some(f) = self.figure_mut(index) {
            f.good = good::FRUIT;
        }
        let home = self.rts.records.get(&building).map(|r| r.cell);
        let store = home
            .filter(|_| self.engine_race(race) == 3)
            .and_then(|c| self.store_near(c, self.faction_building(race, 0x1A), owner));
        if let Some(store) = store {
            if self.walk_to_building(index, jobs::GATHERER_WALK_TO_STORE, store) {
                self.rts.workers.entry(index).or_default().deliver_to = store;
                return;
            }
        }
        let alive = self
            .rts
            .records
            .get(&building)
            .is_some_and(|r| r.health != 0);
        if alive && self.walk_to_building(index, jobs::GATHERER_WALK_HOME, building) {
            self.rts.workers.entry(index).or_default().deliver_to = building;
            return;
        }
        self.rts.workers.entry(index).or_default().deliver_to = 0;
        self.civilian_idle(index);
    }

    /// The drop (67, 0x006EA8D0): the fruit is delivered as 10 food (the store or home gets a
    /// load); then the search (51).
    pub(crate) fn gatherer_drop(&mut self, index: u16) {
        self.food_drop(index);
        self.enter_search(index, jobs::GATHERER_SEARCH);
    }

    /// The shrine worker's search (52, 0x006ED060, every 2000 ms): while its shrine stands, the
    /// nearest deposit of its race's kind ([`shrine_deposit`]) to the shrine
    /// ([`World::nearest_deposit`]); it walks there (53). Else it waits again.
    pub(crate) fn shrine_search(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let (building, race) = (f.building, f.race);
        let Some(home) = self.rts.records.get(&building).map(|r| r.cell) else {
            self.civilian_idle(index);
            return;
        };
        let found = shrine_deposit(self.engine_race(race))
            .filter(|_| self.building_stands(building))
            .and_then(|kind| self.nearest_deposit(index, home, kind));
        let Some((deposit, spot)) = found else {
            self.rearm(index);
            return;
        };
        self.rts.reserved.insert(deposit);
        self.rts.workers.entry(index).or_default().target = deposit;
        let flags = self.walk_flags(index);
        self.enter(
            index,
            jobs::SHRINE_WALK,
            flags,
            object_target(deposit),
            spot,
            0,
            0,
        );
    }

    /// The arrival (94, 0x006ECEF0): at an Aria or Lenya deposit the take starts (54, its count
    /// at 0, facing it), else the search again.
    pub(crate) fn shrine_check(&mut self, index: u16) {
        let id = self.rts.workers.get(&index).map_or(0, |d| d.target);
        let at = self
            .rts
            .objects
            .resources
            .get(&id)
            .filter(|o| matches!(o.deposit(), Some(Deposit::AriaSpring | Deposit::LenyaHerb)))
            .map(|o| o.cell);
        let Some(at) = at else {
            self.rts.reserved.remove(&id);
            self.enter_search(index, jobs::SHRINE_SEARCH);
            return;
        };
        self.rts.workers.entry(index).or_default().phase = 0;
        self.enter_timed(index, jobs::SHRINE_TAKE, object_target(id));
        self.face_cell(index, at);
    }

    /// The take (54, 0x006ED420, every 4200 ms): on the [`MANA_STROKES`]th run the worker
    /// carries aria (18) or lenya (19) by the deposit's kind, the deposit loses a take and is
    /// free again, and the worker walks home (55).
    pub(crate) fn shrine_take(&mut self, index: u16) {
        let d = self.rts.workers.entry(index).or_default();
        d.phase = d.phase.saturating_add(1);
        if d.phase < MANA_STROKES {
            self.rearm(index);
            return;
        }
        d.phase = 0;
        let id = d.target;
        let carried = match self
            .rts
            .objects
            .resources
            .get(&id)
            .and_then(|o| o.deposit())
        {
            Some(Deposit::AriaSpring) => good::ARIA,
            Some(Deposit::LenyaHerb) => good::LENYA,
            _ => 0,
        };
        if let Some(f) = self.figure_mut(index) {
            if carried != 0 {
                f.good = carried;
            }
        }
        self.rts.objects.take(id, TAKE);
        self.rts.reserved.remove(&id);
        let building = self.figure(index).map_or(0, |f| f.building);
        if !self.walk_to_building(index, jobs::SHRINE_WALK_HOME, building) {
            self.civilian_idle(index);
        }
    }

    /// The drop at the shrine (4, 0x006ECDB0): the carried aria or lenya goes to the owner
    /// (+10 of it); an elf's or orc's worker puts its tools down; then the search (52).
    pub(crate) fn shrine_drop(&mut self, index: u16) {
        let Some(f) = self.figure(index) else { return };
        let (carried, owner, race) = (f.good, f.owner, f.race);
        if carried != 0 {
            self.add_good(owner, race, carried, DELIVERY);
            if let Some(f) = self.figure_mut(index) {
                f.good = 0;
            }
            if matches!(self.engine_race(race), 3 | 5) {
                self.hold_tools(index, 0, 0);
            }
        }
        self.enter_search(index, jobs::SHRINE_SEARCH);
    }
}
