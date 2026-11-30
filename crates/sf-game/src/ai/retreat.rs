// SPDX-License-Identifier: GPL-3.0-or-later
//! The battle AI's retreat at low life (AI-01-20; 0x00762726, called from the decision
//! 0x0075BB20 before a fight is started or carried on).
//!
//! A figure that has an enemy to fight first asks whether to fall back:
//! - never a tower (flag 0x20000), a figure running amok, the avatar (kind 10), a kind-12 figure,
//!   or one that follows a master; a demoralized figure (spell line 0x80 on it) always does;
//! - otherwise only a race with `RetreatOnDamage`: below 15 % life a figure not yet falling back
//!   rolls `rand(99) + 1 < RetreatOnDamage`; below 25 % it rolls `RetreatFollow` once for every
//!   friend that fell back beside it (its counter, record +17); below 40 % one already falling
//!   back keeps going.
//!
//! The way back runs from the enemies' centre: `own + (15 / d²) * (own - centre)` where `d²` is
//! the squared distance (0x007633C0 returns the sum of squares), the nearest standing place to it
//! within rings 1..=5 (lenient), in the figure's sector. The figure takes job 38 at once (walking
//! mode 1, no battle check on the way, not running) and the flags RETREATING and GOT_AGGRO; every
//! figure in its candidate list counts one more retreat, and its own counter starts at that one.
//! sf-game takes the perceived friends and the figure itself for that list (the engine's list is
//! its scored battle candidates, whose exact composition is unread). The counter goes back to 0
//! at the next battle check that finds the figure calm (neither GOT_AGGRO nor RETREATING).
//!
//! The engine's arena branch (`bArena`, `+0x4F00`, only `map\test\Arena3.map`) is not modelled:
//! it would use `own + 2 (own - centre) / d²` and stop the 40 % rule.

use super::NOT_TARGETABLE;
use crate::figure::{figure_flags, Cell};
use crate::job::{job_flags, JobId};
use crate::world::World;

/// Life shares, in percent, below which the retreat rolls (0x00762726).
const RETREAT_ON_DAMAGE_BELOW: u32 = 15;
const RETREAT_FOLLOW_BELOW: u32 = 25;
const KEEP_RETREATING_BELOW: u32 = 40;
/// The distance factor of the way back: `15 / d²` cells, `d²` the squared distance (0x007633C0).
const RETREAT_REACH: u32 = 15;
/// The rings searched around the point.
const RETREAT_RINGS: (u16, u16) = (1, 5);
/// The figure kinds that never fall back: the avatar (`bMainChar`) and kind 12 (0x00762EE8).
const KIND_AVATAR: u8 = 10;
const KIND_TWELVE: u8 = 12;
/// The spell line that makes a figure fall back whatever its life (`Demoralization`, 0x80;
/// read when the figure carries spells, 0x00762EE8).
const DEMORALIZED_LINE: u16 = 0x80;
/// The hate-table candidates count within this many cells (0x0075E982).
const ENEMY_RADIUS: u32 = 35;

impl World {
    /// The battle AI's enemy list of `index`: the area scan's hostiles (0x0075E491 — every valid
    /// hostile figure within the checker's blended vision), the entries of its own hate table
    /// (0x0075E982, only while it is AGGROED) that carry hate, or for a warrior (figure kinds
    /// 9..=12, which takes in every monster: kind 11) any aggro; then, for a warrior that is no
    /// tower, the enemies its friends hold at an aggro of 10,000 or more (0x0075B7CE). Hate
    /// candidates must be alive, not VIP, not hidden and within 35 cells of the figure.
    pub(crate) fn battle_enemies(&self, index: u16) -> Vec<u16> {
        let Some(me) = self.figure(index) else {
            return Vec::new();
        };
        let warrior = (9..=12).contains(&me.job.task);
        let tower = me.flags & NOT_TARGETABLE != 0;
        let valid = |o: u16| {
            self.figure(o).is_some_and(|t| {
                !t.is_free()
                    && !t.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
                    && !t.has_flag(figure_flags::VIP)
                    && !self.hidden_from_enemies(o)
            })
        };
        let usable = |o: u16| {
            valid(o)
                && self.figure(o).is_some_and(|t| {
                    crate::handlers::distance_squared(me.cell, t.cell)
                        <= ENEMY_RADIUS * ENEMY_RADIUS + 1
                })
        };
        let mut out: Vec<u16> = Vec::new();
        if me.has_flag(figure_flags::AGGROED) {
            for e in me.hate.iter().filter(|e| e.figure != 0) {
                let counts = e.hate != 0 || (warrior && e.aggro != 0);
                if counts && usable(e.figure) && !out.contains(&e.figure) {
                    out.push(e.figure);
                }
            }
        }
        if warrior && !tower {
            for friend in self.battle_friends(index) {
                let Some(f) = self.figure(friend).filter(|f| !f.is_free()) else {
                    continue;
                };
                for e in f.hate.iter().filter(|e| e.figure != 0) {
                    let Some(t) = self.figure(e.figure) else {
                        continue;
                    };
                    if e.aggro <= 9999
                        || self.friends(me, t)
                        || !usable(e.figure)
                        || t.flags & NOT_TARGETABLE != 0
                        || out.contains(&e.figure)
                    {
                        continue;
                    }
                    out.push(e.figure);
                }
            }
        }
        out
    }

    /// The friend side of the battle AI's candidate list for `index`: the friends it perceived on
    /// its last look that it holds no hate for, then itself. The engine's list also holds enemies
    /// (0x0075E491, 0x0075E982); sf-game raises the counters of this friend subset and of the
    /// figure itself, which reproduces T-001's counter (1 at each retreat start).
    pub(crate) fn battle_friends(&self, index: u16) -> Vec<u16> {
        let Some(me) = self.figure(index) else {
            return Vec::new();
        };
        let mut out: Vec<u16> = Vec::new();
        for &o in self.ai.sight.friends_of(index) {
            if let Some(t) = self.figure(o) {
                if t.has_flag(figure_flags::VIP) || self.hidden_from_enemies(o) {
                    continue;
                }
            }
            let hated = me.hate.iter().any(|e| e.figure == o && e.hate != 0);
            if !hated && !out.contains(&o) {
                out.push(o);
            }
        }
        if !out.contains(&index) {
            out.push(index);
        }
        out
    }

    /// Whether the figure may fall back at all, and whether it must (0x00762726's gates).
    fn retreat_wanted(&mut self, index: u16) -> bool {
        let Some(f) = self.figure(index) else {
            return false;
        };
        if f.flags & NOT_TARGETABLE != 0
            || matches!(f.job.task, KIND_AVATAR | KIND_TWELVE)
            || self.runs_amok(index)
        {
            return false;
        }
        let demoralized =
            f.has_flag(crate::spells::SHIELDED) && self.has_spell_line(index, DEMORALIZED_LINE);
        let Some(f) = self.figure(index) else {
            return false;
        };
        if !demoralized && f.master != 0 {
            return false;
        }
        if demoralized {
            return true;
        }
        let Some(race) = self.battle.as_ref().and_then(|r| r.race(f.race)) else {
            return false;
        };
        if race.retreat_on_damage == 0 {
            return false;
        }
        let max = u32::from(f.stats.life.max());
        if max == 0 {
            return false;
        }
        // The current life is read as an unsigned word (a negative one wraps).
        let share = (u32::from(f.stats.life.current() as u16) * 100 / max) & 0xFFFF;
        let falling_back = f.has_flag(figure_flags::RETREATING);
        let (count, on_damage, follow) =
            (f.retreat_count, race.retreat_on_damage, race.retreat_follow);
        if share < RETREAT_ON_DAMAGE_BELOW && !falling_back {
            let roll = self.rng.draw(99) + 1;
            roll < on_damage
        } else if share < RETREAT_FOLLOW_BELOW && !falling_back {
            for _ in 0..count {
                let roll = self.rng.draw(99) + 1;
                if roll < follow {
                    return true;
                }
            }
            false
        } else {
            // The arena flag (`+0x4F00`, set only on `map\test\Arena3.map`) would stop this; sf-game
            // has no arena and the read branch uses the flag only for the other destination.
            share < KEEP_RETREATING_BELOW && falling_back
        }
    }

    /// The battle AI's retreat (0x00762726). Returns whether the figure decided to fall back:
    /// its job is then the way back (when there is a place to run to) and the decision ends
    /// there.
    pub fn retreat_check(&mut self, index: u16) -> bool {
        if self.battle.is_none() || !self.retreat_wanted(index) {
            return false;
        }
        let friends = self.battle_friends(index);
        if let Some(f) = self.figure_mut(index) {
            f.retreat_count = 0;
        }
        for o in friends {
            if let Some(f) = self.figure_mut(o) {
                f.retreat_count = f.retreat_count.wrapping_add(1);
            }
        }
        // Decided is decided: with no place to run to the figure does nothing this time.
        if let Some(goal) = self.retreat_goal(index) {
            self.begin_retreat(index, goal);
        }
        true
    }

    /// Where a figure falling back runs to now (the second half of 0x00762726): the nearest
    /// standing place within rings 1..=5 of `own + (15 / d^2) * (own - centre)`, in its sector.
    pub fn retreat_goal(&self, index: u16) -> Option<Cell> {
        let own = self.figure(index).map(|f| f.cell)?;
        let size = self.grid.size();
        let enemies = self.battle_enemies(index);
        // The centre of the enemies (0x0075F36A): sums kept in 16 bits, as the engine's are.
        let (mut sx, mut sy) = (0u16, 0u16);
        for &e in &enemies {
            if let Some(t) = self.figure(e) {
                sx = sx.wrapping_add(t.cell.x);
                sy = sy.wrapping_add(t.cell.y);
            }
        }
        let n = enemies.len() as u32;
        let mut centre = match (u32::from(sx).checked_div(n), u32::from(sy).checked_div(n)) {
            (Some(x), Some(y)) => Cell::new(x as u16, y as u16),
            _ => Cell::default(),
        };
        centre = Cell::new(centre.x.min(size), centre.y.min(size));
        if centre.x == own.x || centre.y == own.y {
            centre = Cell::new(centre.x.wrapping_add(1), centre.y.wrapping_add(1));
        }
        let dx = i64::from(own.x) - i64::from(centre.x);
        let dy = i64::from(own.y) - i64::from(centre.y);
        let d2 = ((dx * dx + dy * dy) as u64).max(1);
        let factor = (u64::from(RETREAT_REACH) / d2) as i64;
        let away = |own: u16, d: i64| -> u16 {
            let v = (factor * d + i64::from(own)) as u16;
            v.min(size)
        };
        let point = Cell::new(away(own.x, dx), away(own.y, dy));
        let goal = self.ai_nudge(index, point, RETREAT_RINGS.0, RETREAT_RINGS.1, false)?;
        (self.grid.sector(goal) == self.grid.sector(own)).then_some(goal)
    }

    /// Job 38 to `goal` now, walking mode 1 (no battle check on the way), not running, with the
    /// flags RETREATING and GOT_AGGRO (0x006F0EF0, 0x006E3660, 0x006B6F80, 0x00700590).
    fn begin_retreat(&mut self, index: u16, goal: Cell) {
        self.clear_route(index);
        let Some(f) = self.figure_mut(index) else {
            return;
        };
        f.job.id = JobId::GOTO;
        f.job.walking_mode = 1;
        f.job.pathing_mode = 1;
        f.job.walk_to = (goal.x, goal.y);
        f.job.target = crate::job::JobTarget::default();
        crate::world::enter_job_flags(f, JobId::GOTO);
        f.job.flags &= !job_flags::RUN_MODE;
        f.path_code = crate::direction::PathCode::default();
        f.countdown_carry = 0;
        f.flags |= figure_flags::RETREATING | figure_flags::GOT_AGGRO | figure_flags::REDO;
    }
}
