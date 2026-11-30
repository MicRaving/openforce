// SPDX-License-Identifier: GPL-3.0-or-later
//! Prey that flees (FIG-JOB-T6, 0x0075DD11), called from the battle check of an unowned figure.
//! The roaming of animals and idle monsters is the strategy AI's idle goal ([`crate::ai`],
//! AI-01-07/08).
//!
//! A race with `Flee` > 0 counts the figures with `GOT_AGGRO` within twenty cells; two or more
//! make it run to the mirror point of their centre (a `Flee` below 100 runs only when its level
//! outweighs theirs).

use crate::figure::{figure_flags, Cell};
use crate::path::heuristic;
use crate::world::World;

// The flee search's two numbers are the `combat.flee_view` and `combat.flee_nudge` rules
// (0x0075DD11 for the radius, the flight target's standing-place search for the nudge).

impl World {
    /// Prey flees (0x0075DD11). Returns whether the figure ran.
    pub fn flee_check(&mut self, index: u16) -> bool {
        let Some(me) = self.figure(index) else {
            return false;
        };
        let flee = self
            .battle
            .as_ref()
            .and_then(|r| r.race(me.race))
            .map_or(0, |r| r.flee);
        if flee == 0 || me.owner != 0 {
            return false;
        }
        let (mine, level) = (me.cell, u32::from(me.level));
        let mut count = 0u32;
        let (mut sum_level, mut sx, mut sy) = (0u32, 0u32, 0u32);
        for (_, f) in self.figures() {
            if f.is_free() || f.flags & figure_flags::GOT_AGGRO == 0 {
                continue;
            }
            if heuristic(mine, f.cell) > self.rules.flee_view {
                continue;
            }
            count += 1;
            sum_level += u32::from(f.level);
            sx += u32::from(f.cell.x);
            sy += u32::from(f.cell.y);
        }
        if count < 2 {
            return false;
        }
        if flee != 100 && level * 100 / u32::from(flee) < sum_level {
            return false;
        }
        let (cx, cy) = (sx / count, sy / count);
        if cx == u32::from(mine.x) && cy == u32::from(mine.y) {
            return false;
        }
        let size = i32::from(self.grid.size());
        let tx = (2 * i32::from(mine.x) - cx as i32).clamp(0, size - 1);
        let ty = (2 * i32::from(mine.y) - cy as i32).clamp(0, size - 1);
        let Some(goal) = self.ai_nudge(
            index,
            Cell::new(tx as u16, ty as u16),
            0,
            self.rules.flee_nudge,
            true,
        ) else {
            return false;
        };
        self.ai_order_walk(index, goal, 0, false)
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
    use crate::ai::ANIMAL_FACTION;
    use crate::battle::{BattleRules, RaceBattle};
    use crate::figure::{figure_flags, Cell, Figure};
    use crate::job::{JobId, JobTable};
    use crate::map::MapGrid;
    use crate::world::World;

    const DEER: u8 = 131;

    fn world() -> World {
        let jobs = JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500), (JobId::GOTO, 790)]);
        let mut w = World::new(MapGrid::flat(64), jobs);
        let deer = RaceBattle {
            faction: ANIMAL_FACTION,
            group_size_max: 3,
            group_chance: 10,
            flee: 100,
            ..RaceBattle::default()
        };
        w.set_battle_rules(BattleRules::from_rows(&[(DEER, deer)], &[]));
        w.enable_creature_ai();
        w
    }

    fn deer(x: u16, y: u16) -> Figure {
        let mut f = Figure {
            race: DEER,
            cell: Cell::new(x, y),
            level: 2,
            ..Figure::default()
        };
        f.job.id = JobId::WARRIOR_NOTHING;
        f
    }

    #[test]
    fn prey_runs_from_two_fighters_and_stays_for_one() {
        let mut w = world();
        w.insert(5, deer(30, 30));
        let mut a = deer(26, 30);
        a.flags |= figure_flags::GOT_AGGRO;
        a.race = 0;
        w.insert(6, a.clone());
        assert!(!w.flee_check(5));
        w.insert(7, a);
        w.figure_mut(7).unwrap().cell = Cell::new(26, 32);
        assert!(w.flee_check(5));
        let (gx, _) = w.figure(5).unwrap().next_job.walk_to;
        assert!(gx > 30, "away from the threats in the west");
    }
}
