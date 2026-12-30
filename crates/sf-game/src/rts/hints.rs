// SPDX-License-Identifier: GPL-3.0-or-later
//! Read-only facts for the extra hints (ours, HINTS-01): how long the next worker takes and
//! where a gatherer carries its load. Nothing here writes the world.

use crate::buildings::engine_distance;
use crate::figure::Cell;
use crate::rts::monument::{worker_production_ticks, ProductionItem, DEFAULT_SPAWN_TICKS};
use crate::rts::workers::{Chain, Home};
use crate::world::World;

/// The sim's steps in a second (CORE-01-10).
const TICKS_PER_SECOND: u16 = 10;

/// What the monument's worker production has to say.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WorkerWait {
    /// The worker being produced now is out in this many seconds.
    Running(u16),
    /// Nothing waits: a worker ordered now takes this many seconds at today's rune power.
    New(u16),
    /// Something else is in front (a unit, a hero), so no time can be told.
    Unknown,
}

/// A gatherer's way to its delivery place.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeliveryPlace {
    /// A building of this kind.
    Building(u8),
    /// A monument of this object kind.
    Monument(u16),
}

impl World {
    /// The worker production at `object` for `player`, `None` when the monument is not theirs.
    pub fn worker_wait(&self, player: u16, object: u16) -> Option<WorkerWait> {
        let m = self.rts.monuments.get(&object)?;
        if m.owner != player || m.is_bindstone() {
            return None;
        }
        let seconds = |ticks: u16| ticks.div_ceil(TICKS_PER_SECOND);
        match m.queue.front() {
            Some(p) if p.item != ProductionItem::Worker => Some(WorkerWait::Unknown),
            Some(_) if m.progress > 0 => Some(WorkerWait::Running(seconds(m.progress))),
            front => {
                // No production, or a worker queued for the next tick (progress 0): the wait is
                // what a worker takes at today's power, as start_production reads it before spend.
                let race = self.race_of_kind(m.kind);
                let creo = self.rune_creature(player, race);
                let race = self.race_of_creature(creo, race);
                if front.is_none()
                    && self.worker_count(player, race) >= self.worker_cap_of(player, race)
                {
                    return Some(WorkerWait::Unknown);
                }
                let base = self
                    .rts
                    .catalog
                    .as_ref()
                    .map_or(DEFAULT_SPAWN_TICKS, |c| c.spawn_ticks(creo));
                let (power, _) = self.rts.power_of(player);
                Some(WorkerWait::New(seconds(worker_production_ticks(
                    base, power,
                ))))
            }
        }
    }

    /// Where `player`'s gatherer `index` delivers its load and how many cells that is from the
    /// deposit it works (from itself when it has none). `None` for any other figure, so nothing
    /// of another player's economy (seen or in the fog) is ever told.
    pub fn delivery_of(&self, player: u16, index: u16) -> Option<(DeliveryPlace, u16)> {
        let f = self.figure(index)?;
        if f.is_free() || f.owner != player {
            return None;
        }
        let chain = Chain::of_job(f.job.id)?;
        let from = self
            .rts
            .workers
            .get(&index)
            .and_then(|d| self.rts.objects.resources.get(&d.target))
            .map_or(f.cell, |o| o.cell);
        let (place, at): (DeliveryPlace, Cell) = match self.home_of(index, chain)? {
            Home::Building { to, .. } => {
                let r = self.rts.records.get(&to)?;
                (DeliveryPlace::Building(r.kind), r.cell)
            }
            Home::Monument { id, .. } => {
                let m = self.rts.monuments.get(&id)?;
                (DeliveryPlace::Monument(m.kind), m.cell)
            }
        };
        Some((place, engine_distance(from, at)))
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
    use crate::rts::monument::{Monument, Production, WORKER_POWER};
    use crate::rts::objects::{ResourceObject, SpecialObject};
    use crate::rts::workers::jobs;

    /// One human monument of player 2 at (10, 10).
    fn world() -> World {
        let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
        let mut m = Monument::placed(&SpecialObject {
            id: 7,
            kind: 0x303,
            cell: Cell::new(10, 10),
            angle: 0,
            capacity: 0,
        });
        m.owner = 2;
        w.rts.monuments.insert(7, m);
        w
    }

    #[test]
    fn the_wait_is_the_running_workers_rest_or_a_new_ones_time() {
        let mut w = world();
        assert_eq!(w.worker_wait(1, 7), None, "another player's monument");
        assert_eq!(w.worker_wait(2, 8), None, "no such monument");
        // No worker yet, full rune power: 30 ticks.
        assert_eq!(w.worker_wait(2, 7), Some(WorkerWait::New(3)));
        w.queue_production(2, 7, ProductionItem::Worker).unwrap();
        // Queued, not yet started (progress 0): today's power is what start_production reads.
        assert_eq!(w.worker_wait(2, 7), Some(WorkerWait::New(3)));
        w.monument_pass();
        assert_eq!(w.worker_wait(2, 7), Some(WorkerWait::Running(3)));
        for _ in 0..20 {
            w.monument_pass();
        }
        assert_eq!(w.worker_wait(2, 7), Some(WorkerWait::Running(1)));
    }

    #[test]
    fn many_workers_leave_less_rune_power_and_a_longer_wait() {
        let mut w = world();
        w.rts.power.insert(2, (10_000 - 15 * WORKER_POWER, 10_000));
        assert_eq!(w.worker_wait(2, 7), Some(WorkerWait::New(8)));
        w.rts.power.insert(2, (0, 10_000));
        assert_eq!(w.worker_wait(2, 7), Some(WorkerWait::New(60)));
    }

    #[test]
    fn no_time_is_told_behind_another_production_or_at_the_cap() {
        let mut w = world();
        let m = w.rts.monuments.get_mut(&7).unwrap();
        m.queue.push_back(Production {
            figure: 0,
            item: ProductionItem::Hero(0),
            creo: 0,
            tag: 0,
        });
        assert_eq!(w.worker_wait(2, 7), Some(WorkerWait::Unknown));
        w.rts.monuments.get_mut(&7).unwrap().queue.clear();
        for i in 0..20u16 {
            let slot = w.spawn_figure(0, Cell::new(30 + i, 30), 2).unwrap();
            let f = w.figure_mut(slot).unwrap();
            f.race = 1;
            f.job.task = crate::rts::task::WORKER;
        }
        assert_eq!(w.worker_wait(2, 7), Some(WorkerWait::Unknown));
    }

    #[test]
    fn a_gatherer_tells_its_way_from_the_deposit_to_the_delivery() {
        let mut w = world();
        w.rts
            .objects
            .resources
            .insert(1, ResourceObject::placed(0x200, Cell::new(40, 10), 0, 80));
        let slot = w.spawn_figure(0, Cell::new(20, 10), 2).unwrap();
        let f = w.figure_mut(slot).unwrap();
        f.job.task = crate::rts::task::WORKER;
        f.job.id = jobs::WOOD_WALK;
        w.rts.workers.entry(slot).or_default().target = 1;
        let before = w.state_hash();
        let (place, cells) = w.delivery_of(2, slot).unwrap();
        assert_eq!(place, DeliveryPlace::Monument(0x303));
        assert_eq!(cells, engine_distance(Cell::new(40, 10), Cell::new(10, 10)));
        // Without a deposit the way is counted from the worker.
        w.rts.workers.entry(slot).or_default().target = 0;
        assert_eq!(
            w.delivery_of(2, slot).unwrap().1,
            engine_distance(Cell::new(20, 10), Cell::new(10, 10))
        );
        w.rts.workers.entry(slot).or_default().target = 1;
        let _ = w.worker_wait(2, 7);
        assert_eq!(w.state_hash(), before, "reading changes nothing");
        assert_eq!(w.delivery_of(1, slot), None, "another player's gatherer");
        // Another player's monument takes nothing, and a standing figure carries nothing.
        w.rts.monuments.get_mut(&7).unwrap().owner = 3;
        assert_eq!(w.delivery_of(2, slot), None);
        w.rts.monuments.get_mut(&7).unwrap().owner = 2;
        w.figure_mut(slot).unwrap().job.id = jobs::NOTHING;
        assert_eq!(w.delivery_of(2, slot), None);
    }

    /// RTS-01-145 (0x006BB380): a plain worker delivers at a monument that holds its rune place,
    /// the nearest by the way there, not at a nearer one of another race.
    #[test]
    fn a_worker_goes_home_to_a_monument_of_its_own_place() {
        let mut w = world();
        let stone = |id: u16, kind: u16, x: u16| {
            let mut m = Monument::placed(&SpecialObject {
                id,
                kind,
                cell: Cell::new(x, 10),
                angle: 0,
                capacity: 1,
            });
            m.owner = 2;
            m
        };
        // The hero monument and an elf monument stand nearer than the human one at (10, 10).
        w.rts.monuments.insert(8, stone(8, 0x309, 21));
        w.rts.monuments.insert(9, stone(9, 0x305, 23));
        let human = crate::rts::monument::race_place(0x303).unwrap();
        let elf = crate::rts::monument::race_place(0x305).unwrap();
        w.rts.bound_places.insert(7, vec![human]);
        w.rts.bound_places.insert(9, vec![elf]);
        let slot = w.spawn_figure(0, Cell::new(20, 10), 2).unwrap();
        let f = w.figure_mut(slot).unwrap();
        f.job.task = crate::rts::task::WORKER;
        f.job.id = jobs::WOOD_WALK;
        let home = |w: &mut World, place: u8| {
            w.figure_mut(slot).unwrap().board_place = place;
            w.delivery_of(2, slot).map(|(place, _)| place)
        };
        assert_eq!(home(&mut w, human), Some(DeliveryPlace::Monument(0x303)));
        assert_eq!(home(&mut w, elf), Some(DeliveryPlace::Monument(0x305)));
        // Nobody holds the dwarves' place.
        let dwarf = crate::rts::monument::race_place(0x304).unwrap();
        assert_eq!(home(&mut w, dwarf), None);
        // Ours: a stone claimed without a bind stands for its race's place.
        w.rts.bound_places.clear();
        assert_eq!(home(&mut w, human), Some(DeliveryPlace::Monument(0x303)));
    }
}
