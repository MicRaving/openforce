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
/// The longest route a deposit search accepts to its chosen deposit's standing place, in steps
/// (0x006CF558 `< 0x259`; RTS-01-130).
pub const ROUTE_STEPS: u32 = 600;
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
    /// 1, lenient); with that place. The one chosen must also be reachable from `from` by a
    /// route to that place ([`World::deposit_route`]); no second deposit is tried.
    fn nearest_deposit(
        &self,
        index: u16,
        centre: Cell,
        from: Cell,
        kind: Deposit,
    ) -> Option<(u16, Cell)> {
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
        let place = self.standing_place_from(index, at, 1, 1, false)?;
        self.deposit_route(from, place).then_some((id, place))
    }

    /// A deposit search's last test (RTS-01-130): the route from `from` to the chosen
    /// deposit's standing place, figures ignored (0x006CF558), has at most [`ROUTE_STEPS`] steps.
    /// No route is the engine's -1, which fails the same unsigned test.
    pub(crate) fn deposit_route(&self, from: Cell, place: Cell) -> bool {
        self.route_within(from, place, ROUTE_STEPS)
    }

    /// Whether a route from `from` to `place`, figures ignored (0x006CF558), has at most `steps`
    /// steps.
    pub(crate) fn route_within(&self, from: Cell, place: Cell, steps: u32) -> bool {
        crate::path::Search::new(&self.grid, |_| None)
            .steps(from, place)
            .is_some_and(|n| n <= steps)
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
            // Ranked from the building, but the route is the gatherer's own (0x006EABD0).
            self.nearest_deposit(index, home, me, Deposit::BerryBush)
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
        let kind = f.job.task;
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
        if !self.gatherer_carry(index) {
            self.civilian_idle(index);
        }
    }

    /// The gatherer's walk with its fruit (0x006DFC70): the elves' food store within 25 of its
    /// building (66), else home (61) while the building has life; `false` when there is nowhere
    /// to go.
    pub(crate) fn gatherer_carry(&mut self, index: u16) -> bool {
        let Some(f) = self.figure(index) else {
            return false;
        };
        let (race, owner, building) = (f.race, f.owner, f.building);
        let home = self.rts.records.get(&building).map(|r| r.cell);
        let store = home
            .filter(|_| self.engine_race(race) == 3)
            .and_then(|c| self.store_near(c, self.faction_building(race, 0x1A), owner));
        if let Some(store) = store {
            if self.walk_to_building(index, jobs::GATHERER_WALK_TO_STORE, store) {
                self.rts.workers.entry(index).or_default().deliver_to = store;
                return true;
            }
        }
        let alive = self
            .rts
            .records
            .get(&building)
            .is_some_and(|r| r.health != 0);
        if alive && self.walk_to_building(index, jobs::GATHERER_WALK_HOME, building) {
            self.rts.workers.entry(index).or_default().deliver_to = building;
            return true;
        }
        self.rts.workers.entry(index).or_default().deliver_to = 0;
        false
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
            .and_then(|kind| self.nearest_deposit(index, home, home, kind));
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
            self.add_good(index, owner, race, carried, DELIVERY);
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

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::job::JobTable;
    use crate::map::{cell_flags as cf, MapGrid};
    use crate::rts::objects::ResourceObject;

    /// Walls on every second row of a 64 x 64 map, their gaps at alternating ends: from the top
    /// corridor to row `2 * walls + 1` the way is about 60 steps a corridor.
    fn maze(walls: u16) -> World {
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        for row in 1..=walls {
            let y = row * 2;
            let gap = if row % 2 == 0 { 1 } else { 62 };
            for x in (1..63u16).filter(|x| *x != gap) {
                let c = Cell::new(x, y);
                let state = *w.grid.cell(c).unwrap();
                w.grid
                    .set_dynamic(c, state.flags | cf::BLOCKED, state.sector, 0);
            }
        }
        w.grid.recompute_path_bits();
        w.grid.label_sectors();
        w.insert(
            1,
            crate::figure::Figure {
                cell: Cell::new(30, 1),
                ..crate::figure::Figure::default()
            },
        );
        w
    }

    /// RTS-01-130: a route of at most 600 steps passes, a longer one and no route do
    /// not (0x006CF558 `< 0x259`), however near the goal is in a straight line.
    #[test]
    fn a_deposit_route_ends_at_600_steps() {
        let w = maze(20);
        let from = Cell::new(30, 1);
        assert!(w.deposit_route(from, Cell::new(30, 7)), "three corridors");
        assert!(
            !w.deposit_route(from, Cell::new(30, 41)),
            "twenty corridors"
        );
        let mut shut = maze(1);
        for x in 1..63u16 {
            let c = Cell::new(x, 2);
            shut.grid.set_dynamic(c, cf::BLOCKED, 0, 0);
        }
        shut.grid.recompute_path_bits();
        assert!(!shut.deposit_route(from, Cell::new(30, 3)), "no route");
    }

    /// Only the nearest deposit is tested: with it behind the long way, a farther one in easy
    /// reach is not tried instead.
    #[test]
    fn only_the_chosen_deposit_is_tested_for_a_route() {
        let mut w = maze(12);
        let home = Cell::new(30, 1);
        let bush = |at| ResourceObject::placed(0x80, at, 0, 100);
        // 24 cells off in a straight line, twelve corridors away on foot.
        w.rts.objects.resources.insert(1, bush(Cell::new(30, 25)));
        assert_eq!(w.nearest_deposit(1, home, home, Deposit::BerryBush), None);
        // A farther one in the top corridor changes nothing while the first is nearer...
        w.rts.objects.resources.insert(2, bush(Cell::new(57, 1)));
        assert_eq!(w.nearest_deposit(1, home, home, Deposit::BerryBush), None);
        // ... and is taken once it is the only one.
        w.rts.objects.resources.remove(&1);
        let got = w.nearest_deposit(1, home, home, Deposit::BerryBush);
        assert_eq!(got.map(|(id, _)| id), Some(2));
    }
}
