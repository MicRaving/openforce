// SPDX-License-Identifier: GPL-3.0-or-later
//! A tower's crew: the shooter a completed tower carries on its top (RTS-01-13, RTS-01-40).
//!
//! The engine creates the shooter when the tower is complete (0x006D8DE0, [`tower_unit`]) and
//! also for every tower the map places complete, at the start of a new game (trace T-001: the
//! start save holds two tower crews from the first tick). The shooter's reach is the range of the
//! spell its unit carries: the crew record reads range 0..15 at job 142 before anything is fired
//! [trace T-001, unit 833: spell 1520, the arrow]. The tower looks as far as that reach
//! (sight.rs), so an enemy in reach is noticed and its arrow is cast through the battle AI.

use crate::figure::figure_flags;
use crate::rts::construction::{building_flags, tower_unit};
use crate::rts::task;
use crate::rts::workers::jobs;
use crate::world::World;
use crate::JobId;

/// The jobs a tower's shooter runs where it stands: its routine 142 WarTowerIdle, the cast chain
/// it shoots with (103 -> 43 -> 7 -> 138) and the idle 42 that chain ends in before the dispatch
/// takes it back to 142 [trace T-001 tick 11143, INPUT-01-08: 142 -> 43 -> 7 -> 138 -> 42 -> 142].
/// None of them takes a step. The death jobs are outside: a dead figure is not immobile.
const TOWER_JOBS: [JobId; 6] = [
    jobs::WAR_TOWER_IDLE,
    JobId::WARRIOR_NOTHING,
    JobId::PRE_CAST,
    JobId::CAST,
    JobId::CAST_RESOLVE,
    JobId::CAST_POST_RESOLVE,
];

impl World {
    /// The shooter standing on `building`, when it has one.
    pub fn tower_crew(&self, building: u16) -> Option<u16> {
        self.figures()
            .find(|(_, f)| f.flags & figure_flags::TOWER != 0 && f.building == building)
            .map(|(i, _)| i)
    }

    /// The reach of a tower's shot: the **smallest** range among the spells the figure carries
    /// at its level (0x006E29A0, the job-142 entry setup). The engine walks the figure's fifteen
    /// action slots, keeps the lowest `MaxRange` (`0x0066DDC0`, the spell row's word at 28) and
    /// writes the window `{0, that}` into the figure's range bytes; a unit with two spells
    /// therefore shoots at the shorter one's reach, not the longer one's. The spells are the
    /// figure's own (the creation-levelled ones, `combat_spells`: the row's spells replaced by
    /// `best_spell_of_line` at the figure's level for races 0..=6), not the raw unit row's. 0
    /// when it carries no spell, so the tower never looks.
    pub fn tower_reach(&self, figure: u16) -> u8 {
        Self::smallest_reach(
            self.combat_spells(figure)
                .iter()
                .filter_map(|s| self.handlers.spells.row(*s))
                .map(|r| r.max_range),
        )
    }

    /// The smallest of the spells' `MaxRange` words: 0x006E29A0 walks the figure's action slots and
    /// keeps the **lowest** row's `MaxRange` (0x0066DDC0). No row at all reads 0.
    fn smallest_reach(ranges: impl Iterator<Item = u16>) -> u8 {
        ranges
            .map(|r| u8::try_from(r).unwrap_or(u8::MAX))
            .min()
            .unwrap_or(0)
    }

    /// Write the shooter's range window the job-142 entry sets (0x006E29A0): `range_min` 0 and
    /// `range_max` = [`World::tower_reach`] of the figure. A shooter that re-enters its routine job
    /// through the dispatch keeps the reach it was created with.
    pub(crate) fn arm_tower_range(&mut self, index: u16) {
        if self.figure(index).is_none() {
            return;
        }
        let reach = self.tower_reach(index);
        if let Some(f) = self.figure_mut(index) {
            f.range_min = 0;
            f.range_max = reach;
        }
    }

    /// Give the shooter to `building` (0x006D8DE0) when it is a complete tower with none. Returns
    /// the shooter's slot, `None` for any other building or a tower that already has its crew.
    pub fn crew_tower(&mut self, building: u16) -> Option<u16> {
        let rec = self.rts.records.get(&building)?;
        if rec.flags & building_flags::COMPLETE == 0 {
            return None;
        }
        let (owner, kind, cell) = (rec.owner, rec.kind, rec.cell);
        let unit = tower_unit(self.engine_building(kind))?;
        if self.tower_crew(building).is_some() {
            return None;
        }
        let units = self.units.clone()?;
        // 0x006D9290: the creature row the shooter is made from is copied and, for the tower of
        // a player in use, its level word replaced with the level of the player's figure. The
        // attributes stay the row's; life, mana, weapon and armour (0x00700C45) follow that
        // level. It is read once, when the tower is finished: a stored crew does not rise with
        // the avatar later. A player without a figure, or with a dead one, is not settled
        // (RTS-01-40).
        let level = self
            .avatar_of(owner)
            .and_then(|avatar| self.figure(avatar))
            .map(|f| f.level);
        let shooter = match level {
            Some(level) => units.build_figure_at_level(unit, level, cell, owner, 0)?,
            None => units.build_figure(unit, cell, owner, 0)?,
        };
        let slot = self.free_slot()?;
        self.insert(slot, shooter);
        self.start_idle(slot);
        let dwell = self.jobs.dwell(jobs::WAR_TOWER_IDLE).max(1);
        if let Some(f) = self.figure_mut(slot) {
            f.job.id = jobs::WAR_TOWER_IDLE;
            f.job.task = task::WAR_TOWER;
            f.building = building;
            // The shooter is the building's, not a world figure: never a target (AI-01), never
            // selectable, never ordered (the garrison rows are the loader's DO-NOT-PLACE data).
            f.flags |= figure_flags::TOWER;
            f.range_min = 0;
            f.countdown = dwell;
            f.anim_length = dwell;
        }
        // The shooter's spell is its unit's at the level the crew has now.
        self.give_unit_spells(slot);
        // The job-142 entry's range window (0x006E29A0).
        self.arm_tower_range(slot);
        Some(slot)
    }

    /// Keep an immobile figure (a tower's shooter, [`crate::figure::Figure::is_immobile`]) on
    /// its cell for this turn: a job it may not run (one that walks, chases, follows, steps
    /// aside or fights hand to hand) is dropped with any order queued behind it, and the
    /// figure re-enters its routine job through the dispatch (job 3 -> 142 for task 28,
    /// 0x006DF980). Its route, plan, formation, master and base point go with them. Returns
    /// whether it had to step in. Called on every turn of the figure pass, after the pending
    /// order switched and again after the battle check, so no path that writes a job record
    /// can walk the shooter (RTS-01-13, "The shooter never moves").
    pub(crate) fn hold_immobile(&mut self, index: u16) -> bool {
        let Some(f) = self.figure(index) else {
            return false;
        };
        if !f.is_immobile() {
            return false;
        }
        // Ours: a shooter found off its tower's cell (a save written before r68, when several
        // paths still walked it) is put back on it.
        let home = self
            .rts
            .records
            .get(&f.building)
            .map(|r| r.cell)
            .filter(|&c| c != f.cell);
        if let Some(home) = home {
            if let Some(f) = self.figure_mut(index) {
                f.cell = home;
                f.path_code = crate::direction::PathCode::default();
            }
        }
        let Some(f) = self.figure(index) else {
            return false;
        };
        // A pending order is left to the switch: a cast at a target in reach becomes 103 and
        // shoots; anything that would walk becomes a job outside the list and is caught here on
        // the turn it starts.
        let tied = f.master != 0 || f.formation != 0 || f.route.is_some();
        if TOWER_JOBS.contains(&f.job.id) && !tied {
            return false;
        }
        let formation = f.formation;
        if formation != 0 {
            self.leave_formation(index);
        }
        if let Some(f) = self.figure_mut(index) {
            f.next_job = crate::job::JobRecord::default();
            f.master = 0;
            f.flags &= !(figure_flags::FOLLOW | figure_flags::WALK_JOB_WAIT);
            f.destination = crate::Cell::default();
            f.path_wish = 0;
            f.path_wait = 0;
            f.path_direction = crate::direction::Direction::default();
        }
        let job = self.figure(index).map(|f| f.job.id);
        if job.is_some_and(|j| !TOWER_JOBS.contains(&j)) {
            self.dispatch_routine(index);
            // The dispatch re-enters 142, whose entry sets the range window (0x006E29A0).
            self.arm_tower_range(index);
        } else {
            self.clear_route(index);
        }
        true
    }

    /// Crew every complete tower the world holds (a new game's map towers, RTS-01-40).
    pub fn crew_map_towers(&mut self) {
        let towers: Vec<u16> = self
            .rts
            .records
            .iter()
            .filter(|(_, r)| r.flags & building_flags::COMPLETE != 0)
            .map(|(i, _)| *i)
            .collect();
        for building in towers {
            self.crew_tower(building);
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

    /// 0x006E29A0 keeps the **lowest** `MaxRange` of the figure's action slots, so a crew that
    /// carries two spells shoots at the shorter one's reach (the audit's "two-spell tower").
    #[test]
    fn the_reach_is_the_smallest_spell_range() {
        assert_eq!(World::smallest_reach([15u16, 4].into_iter()), 4);
        assert_eq!(World::smallest_reach([4u16, 15].into_iter()), 4);
        assert_eq!(World::smallest_reach([15u16].into_iter()), 15);
        assert_eq!(
            World::smallest_reach(std::iter::empty()),
            0,
            "no spell, no look"
        );
        assert_eq!(
            World::smallest_reach([400u16, 15].into_iter()),
            15,
            "a row past a u8 clamps, it does not wrap"
        );
    }
}
