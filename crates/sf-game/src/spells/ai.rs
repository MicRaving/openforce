// SPDX-License-Identifier: GPL-3.0-or-later
//! The battle AI's spells: which spell a figure that fights casts, and at whom.
//!
//! The engine's choice is CGdAIBattle's action decision (0x0075C5C1): for each of the figure's
//! 15 actions it scores every candidate target and keeps the cheapest; a spell's score is
//! `(the reach gap + 1) * (distance / 5 + 1)`, times a **filter's** weight for the line and the
//! target, then `(10 + roll(5)) / 10`. Two filters are involved: the enemy-list arm scores a
//! hostile figure through `0x00760141`, the friend-list arm a friendly one through `0x007616AE`.
//! Both return a **cost multiplier**: `0` refuses the cast, `2` is neutral (`1` in the friend
//! filter, which is a bonus), `4` doubles the cost, `8`/`10`/`20` more. The scoring keeps the
//! cheapest cost, so a larger weight is a *weaker* preference - the r44 prose's "4 preferred /
//! 2 normal" was inverted (FIG-JOB-T3b; settled in sim-r51, wired here).
//!
//! Here is the spell part of that comparison: which spells a figure's slots hold, the two filters,
//! the radius gates and the arms of an area spell and of a siege aura. The comparison itself, with
//! the weapons in it, is `battle_score.rs`. Per line the weights are the two filters' case arms
//! (FIG-JOB-T3b lists the enemy ones and the friend ones). `ENEMY_EXEMPT` is the enemy filter's
//! re-cast exemption; the friend filter exempts the three healing lines instead
//! (`FRIEND_EXEMPT`).
//!
//! An **area** line (`Eng_spell_IsAoeSpell`, 0x0072AC90) is scored by its own arm instead
//! ([`World::area_spell_score`]): once, against a goal cell, for a weight of 5 (friends) or 10
//! (enemies), and **divided by the number of entries of the list** the goal came from - the more
//! enemies about, the cheaper the area spell. A target that carries a hold or a shield line costs
//! a multiple of its score ([`World::target_line_weight`], 0x007633E6).

use super::{alive, is_position_spell, relation, SpellRow};
use crate::battle_score::BattleList;
use crate::figure::{figure_flags, Cell, Figure, KIND_AVATAR};
use crate::handlers::{begin_pre_cast, distance_squared};
use crate::job::{job_flags, JobId, JobRecord, JobTarget};
use crate::path::heuristic;
use crate::world::{enter_job_flags, World};

/// The enemy filter's exempt set (0x00760141's tail): every other line is passed over when the
/// target already carries it (`0x006FE4EA`). Lines: Fire Burst 1, and 0xD, 0xE, 0x91 (Icestrike),
/// 0x9F (Fireburst), 0x3A (Hallow) - the towers' attack lines and the two curses.
const ENEMY_EXEMPT: [u16; 6] = [1, 0xD, 0xE, 0x91, 0x9F, 0x3A];

/// The friend filter's exempt set (the arms of 0x007616AE that skip the carrier refusal): the
/// three healing lines, the self-cast summons and combat arts of the first mana group, and the
/// four group abilities. Every other line refuses a carrier (SPELL-01-49).
const FRIEND_EXEMPT: [u16; 23] = [
    2, 0x2D, 0x90, 0x14, 0x1D, 0x1F, 0x21, 0x5C, 0x6A, 0x6D, 0x85, 0x88, 0x8D, 0xBC, 0xC6, 0xCB,
    0xCE, 0xD1, 0xD3, 0x94, 0x95, 0x96, 0x97,
];

/// The class test the group abilities count (0x005C1510): kinds 9..=12.
const WARRIOR_KINDS: std::ops::RangeInclusive<u8> = 9..=12;

/// The engine's "not a figure any more" mark (record flag bit 31, set on a corpse).
const GONE: u32 = 0x8000_0000;

/// The lines the engine calls an **area spell** (`Eng_spell_IsAoeSpell`, 0x0072AC90 - a fixed line
/// list). For one of them the scoring's area arm (0x0075C5C1 at 0x75CAC0) replaces the per-figure
/// loop: the action is scored once, against a goal cell.
const AOE_LINES: [u16; 24] = [
    0x94, 0x95, 0x96, 0x97, 0x99, 0x4A, 0x4B, 0x0A, 0x0B, 0x1C, 0x1E, 0x2B, 0x2C, 0x49, 0x4C, 0xBA,
    0xBB, 0xBF, 0xC3, 0xC8, 0xCF, 0xD2, 0xD7, 0xD8,
];

/// The lines the engine calls a **combat ability** (`Eng_spell_IsCombatAbility`, 0x0072AFB0); the
/// area arm passes them over and the per-figure arm scores them.
const COMBAT_ABILITY_LINES: [u16; 14] = [
    0x94, 0x95, 0x96, 0x97, 0x98, 0x99, 0x9A, 0x9B, 0x9C, 0x9D, 0x9E, 0xDC, 0xDD, 0xDE,
];

/// Whether the scoring's area arm handles this row (0x0075C5C1 at 0x75CAC0: the line is an area
/// spell and not a combat ability).
pub(crate) fn is_area_spell(row: &SpellRow) -> bool {
    AOE_LINES.contains(&row.line) && !COMBAT_ABILITY_LINES.contains(&row.line)
}

/// A chosen cast.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct AiCast {
    pub spell: u16,
    pub target: u16,
    pub cost: u64,
    /// A building's entry cell the area spell aims at (the re-stamped goal), else `None`.
    pub at: Option<Cell>,
}

impl World {
    /// The spells a figure fights with: its spell book, else the spells of its unit at its level
    /// and race `figure_unit_spells` (chunk 2026 through 0x006F7C2B -> 0x0066DE20). A book the
    /// figure has - even an empty one, a retail save's unit whose action slots list no spell - is
    /// its answer; the unit row is only for a figure the world never gave a book.
    pub fn combat_spells(&self, figure: u16) -> Vec<u16> {
        // An empty memory slot is spell 0 (SPELL-01-25).
        if let Some(book) = self.handlers.spellbooks.get(&figure) {
            return book.iter().copied().filter(|s| *s != 0).collect();
        }
        self.figure_unit_spells(figure)
    }

    /// The spell part of the figure's action slots, in book order (0x006FF9F5), empty for a figure
    /// that casts nothing on its own. The engine refuses every spell slot of the avatar and of a
    /// rune hero (0x0075ADD5); ours lets them cast in the mode "attack and cast"
    /// (docs/PARITY.md "Auto-attack"; a hero's default).
    pub(crate) fn ai_spell_slots(&self, index: u16) -> Vec<u16> {
        let Some(me) = self.figure(index) else {
            return Vec::new();
        };
        let hero = me.job.task == crate::heroes::KIND_HERO;
        let avatar = me.job.task == KIND_AVATAR;
        match self.auto_mode(me) {
            Some(2) => {}
            Some(_) => return Vec::new(),
            None if avatar || (me.unit_id == 0 && !hero) => return Vec::new(),
            None => {}
        }
        self.combat_spells(index)
    }

    /// The cast the spell slots alone would come to with `enemy` on the list.
    #[cfg(test)]
    pub(crate) fn ai_spell_choice(&mut self, index: u16, enemy: u16) -> Option<AiCast> {
        use crate::battle_score::{Action, Enemy};
        let spells = self.ai_spell_slots(index);
        let mut rng = self.rng;
        let figures = crate::figure_index::FigureIndex::build(self);
        let source = crate::figure_index::CandidateSource::Indexed(&figures);
        let mut list = self.battle_list(index, None, &source);
        if !list.enemies.iter().any(|e| e.figure == enemy) {
            list.enemies.insert(
                0,
                Enemy {
                    figure: enemy,
                    hate: 1,
                },
            );
        }
        let best = self.battle_compare(index, &list, false, &spells, &source, &mut |n| rng.draw(n));
        self.rng = rng;
        match best.choice() {
            Some(Action::Cast(cast)) => Some(cast),
            _ => None,
        }
    }

    /// The area arm of the action scoring (0x0075C5C1 at 0x75CAC0, its scoring label
    /// 0x0075CB4F). An area line is scored **once**, at a goal cell, instead of per figure:
    ///
    /// - The list is the caster's friends for a friend line (`CastType1` 2, `vFriends` `+0x4F04`,
    ///   counted by `0x006CC10A`) and its known enemies otherwise (`vEnemies` `+0xACD0`). The arm
    ///   only runs when the list holds **more than four** entries; the weight is then 5 (friends)
    ///   or 10 (enemies).
    /// - The goal is the list's average cell for a friend line (0x0075F197), the **nearest**
    ///   entry's cell for an enemy line (0x0075B5E2); line 0x1E's gate re-stamps it.
    /// - The score is `weight * (gap + 1) * (distance / 5 + 1)` with the reach gap against the
    ///   1..1 band (0x0075B500), times the action's own gate (`0x0075F5DD` / `0x007612F8`, 0 or
    ///   1), **divided by the list's count** with a lower bound of 1. A gate of 0 scores 0: the
    ///   action draws its jitter and cannot win.
    ///
    /// `None` when the arm does not run (and draws nothing).
    pub(crate) fn area_spell_score(
        &self,
        index: u16,
        row: &SpellRow,
        list: &BattleList,
    ) -> Option<(u32, Cell)> {
        let me = self.figure(index)?;
        let friend = row.relation == relation::FRIEND;
        let (count, picked) = if friend {
            let mut n = 0u32;
            let (mut x, mut y) = (0u32, 0u32);
            for (i, f) in self.figures() {
                if i == index || !alive(f) || !self.friends(me, f) {
                    continue;
                }
                n += 1;
                x += u32::from(f.cell.x);
                y += u32::from(f.cell.y);
            }
            if n <= 4 {
                return None;
            }
            (n, Cell::new((x / n) as u16, (y / n) as u16))
        } else {
            if list.known.len() <= 4 {
                return None;
            }
            let nearest = list
                .known
                .iter()
                .filter_map(|e| self.figure(*e))
                .map(|f| f.cell)
                .min_by_key(|c| heuristic(me.cell, *c))?;
            (u32::try_from(list.known.len()).unwrap_or(u32::MAX), nearest)
        };
        let Some(gate) = self.ai_gate(index, row) else {
            return Some((0, picked));
        };
        let goal = if row.line == 0x1E { gate } else { picked };
        let weight = if friend { 5u32 } else { 10 };
        let gap = crate::battle::out_of_reach(distance_squared(me.cell, picked), 1, 1) + 1;
        let cost = weight
            .wrapping_mul(gap)
            .wrapping_mul(heuristic(me.cell, picked) / 5 + 1);
        Some((if cost < count { 1 } else { cost / count }, goal))
    }

    /// The percentage a target's own spell lines add to its score (0x007633E6): 10 000 (x100 after
    /// the caller's `/ 100`) for one of the hypnoses (0x15, 0xD7, 0xA1, 0xA7), 500 (x5) for Freeze
    /// (9) or Petrify (0x19), 250 (x2) for Invulnerability (6) and 125 (x1) for the four shields
    /// (0x8C, 0xF, 0x2F, 0xC) - a later match overwrites an earlier one, so the last group wins.
    /// The engine calls it only for a target with figure flag 0x40 (its name is unread); the
    /// function reads nothing but the lines, and a target with none returns 100, so the flag is not
    /// modelled.
    pub(crate) fn target_line_weight(&self, target: u16) -> u64 {
        let table = &self.handlers.spell_table;
        let has = |line: u16| {
            table
                .on_figure(target)
                .iter()
                .any(|i| table.get(*i).is_some_and(|s| s.line == line))
        };
        let mut pct = 100u64;
        for line in [0x15u16, 0xD7, 0xA1, 0xA7] {
            if has(line) {
                pct = 10_000;
            }
        }
        for line in [9u16, 0x19] {
            if has(line) {
                pct = 500;
            }
        }
        if has(6) {
            pct = 250;
        }
        for line in [0x8Cu16, 0xF, 0x2F, 0xC] {
            if has(line) {
                pct = 125;
            }
        }
        pct
    }

    /// The building arm of a siege aura (0x0075C5C1's `+0x12A20` pass, RACE-01-10): the lines 0xDF
    /// and 0xE1..=0xE4 are never scored against a figure. For every hostile building in sight the
    /// cost is `(gap + 1) * (distance / 5 + 1)` with the spell's band widened by ten cells, times 10
    /// for a defence and 100 for any other, twice that unless the caster is already on it, times
    /// one more than the way to its nearest entry; a building whose entry is beyond the spell's
    /// range or without a free entry scores nothing. The aura is cast on the caster itself. This arm
    /// draws no jitter and asks no race bit. `None` when no building scores, or the caster carries
    /// the line already.
    pub(crate) fn siege_aura_score(
        &self,
        index: u16,
        row: &SpellRow,
        list: &BattleList,
    ) -> Option<u32> {
        let me = self.figure(index)?;
        let rules = self.battle.as_ref()?;
        // The avatar's check runs no area scan, so its building list is empty.
        if me.job.task == KIND_AVATAR || self.has_spell_line(index, row.line) {
            return None;
        }
        let vis = u32::from(rules.vis_range(me.race, self.daylight()));
        let range = u32::from(row.max_range);
        // What the walk over the figures left behind: its reset, or the check's start value.
        let base: u32 = if list.enemies.is_empty() { 10 } else { 1 };
        let mut best: Option<u32> = None;
        for (&id, r) in &self.rts.records {
            if r.health == 0
                || heuristic(me.cell, r.cell) > vis
                || !self.building_sides(index, id).is_some_and(|s| s.1)
            {
                continue;
            }
            let on_it = me.job.target.kind == 2 && me.job.target.index == id;
            if !on_it && self.nearest_entry_cell(id, index, false) == Some(None) {
                continue;
            }
            let entry = match self.nearest_entry_cell(id, index, true) {
                Some(cell) => cell,
                // No footprints loaded: the anchor stands in.
                None => Some(r.cell),
            };
            let way = entry.map_or(0, |c| heuristic(me.cell, c));
            if way > range {
                continue;
            }
            let weight = if crate::ai::attack_target::is_defence(r.kind) {
                10
            } else {
                100
            };
            let gap = crate::battle::out_of_reach(
                distance_squared(me.cell, r.cell),
                u32::from(row.min_range),
                range + 10,
            );
            let cost = base
                .wrapping_mul(if on_it { 1 } else { 2 })
                .wrapping_mul(weight)
                .wrapping_mul(gap + 1)
                .wrapping_mul(heuristic(me.cell, r.cell) / 5 + 1)
                .wrapping_mul(way + 1);
            if cost != 0 && best.is_none_or(|b| cost < b) {
                best = Some(cost);
            }
        }
        best
    }

    /// Start the cast the battle check chose for `index`: `true` when one was started.
    ///
    /// **In the action's band** (0x0075B550's `min² - 1 <= d² <= max² + 1`, the range band the
    /// decision saved at `+0x3EFC/+0x3EFE`): the battle decision calls the fight starter
    /// 0x0075A930 (mode 0) -> 0x006F4475, which writes the target and action onto the figure and
    /// enters job **103 PreCast** directly through 0x006DEE90 (`0x67`) for a spell action
    /// (0x00679F40). It never goes through the cast order 0x006FB310, job 125 or the mode-2
    /// 0x00750C25/0x0075083D goal walk: a tower's shooter stays in its jobs (142 -> 103 -> 43 ->
    /// 7 -> 138 -> 42 -> 142) and an AI area spell carries its goal cell as a kind-4 target.
    /// Out of the band the cast takes the walk path below (the figure may move only when the
    /// battle check allowed it).
    pub(crate) fn order_ai_cast(&mut self, index: u16, choice: AiCast) -> bool {
        let Some(row) = self.handlers.spells.row(choice.spell).cloned() else {
            return false;
        };
        // A re-stamped goal (0x006CF100/0x006CF170) is where an area spell aims: the group's
        // centroid for line 0x1E, the nearest enemy of a >4 horde, else the caster's own cell.
        let goal = choice.at.or_else(|| self.ai_gate(index, &row));
        let position = choice.at.is_some() || is_position_spell(&row);
        let aim = if position {
            goal.or_else(|| self.figure(choice.target).map(|f| f.cell))
        } else {
            self.figure(choice.target).map(|f| f.cell)
        };
        let valid = if position {
            aim.is_some_and(|cell| self.can_cast_at(index, choice.spell, cell).is_ok())
        } else {
            self.can_cast(index, choice.spell, choice.target).is_ok()
        };
        if !valid {
            return false;
        }
        let direct = match (self.figure(index), aim) {
            (Some(me), Some(cell)) => {
                (1..crate::handlers::MELEE_ACTION).contains(&row.line)
                    && crate::battle::out_of_reach(
                        distance_squared(me.cell, cell),
                        u32::from(row.min_range),
                        u32::from(row.max_range),
                    ) == 0
            }
            _ => false,
        };
        if let (true, Some(cell)) = (direct, aim) {
            let face_cell = if position {
                cell
            } else {
                self.figure(choice.target).map_or(cell, |t| t.cell)
            };
            let target = if position {
                JobTarget {
                    kind: 4,
                    index: 0,
                    x: cell.x,
                    y: cell.y,
                }
            } else {
                JobTarget {
                    kind: 1,
                    index: choice.target,
                    x: 0,
                    y: 0,
                }
            };
            self.end_running_aura(index, choice.spell);
            self.leave_formation(index);
            self.rts.build_backlog.remove(&index);
            if let Some(f) = self.figure_mut(index) {
                f.order_queue.clear();
                f.route = None;
                f.destination = Cell::default();
                f.manual = None;
                f.next_job = JobRecord::default();
                f.job.target = target;
                f.job.action_type = row.line;
                f.job.action_sub = choice.spell;
                f.job.walking_mode = 0;
                f.job.flags &= !(job_flags::MANUAL_HIT_TARGET | job_flags::ATTACK_ANYTHING);
                enter_job_flags(f, JobId::PRE_CAST);
                begin_pre_cast(f, face_cell);
            }
            self.note_ai(index, choice);
            return true;
        }
        let ordered = if position {
            match aim {
                Some(cell) => self.try_order_cast_at(index, choice.spell, cell).is_ok(),
                None => false,
            }
        } else {
            self.try_order_cast(index, choice.spell, choice.target)
                .is_ok()
        };
        if ordered {
            // The battle AI's jobs check for battle (0xA0) and carry no manual-order bit.
            if let Some(f) = self.figure_mut(index) {
                f.next_job.flags |= job_flags::CHECK_BATTLE;
            }
            self.note_ai(index, choice);
        }
        ordered
    }

    /// Order what [`World::ai_spell_choice`] comes to.
    #[cfg(test)]
    pub(crate) fn ai_cast(&mut self, index: u16, enemy: u16) -> bool {
        self.ai_spell_choice(index, enemy)
            .is_some_and(|choice| self.order_ai_cast(index, choice))
    }

    fn note_ai(&mut self, index: u16, choice: AiCast) {
        if !self.handlers.spell_table.notes_on {
            return;
        }
        let line = self.handlers.spells.row(choice.spell).map_or(0, |r| r.line);
        let tick = self.tick;
        self.handlers.spell_table.notes.push(super::SpellNote {
            tick,
            spell: choice.spell,
            line,
            figure: index,
            what: "ai cast at",
            value: i64::from(choice.target),
            source: "CGdAIBattle 0x0075C5C1, cheapest cost",
        });
    }

    /// The factor a spell's score takes at `target` (0x0075C5C1): the line's filter for a spell
    /// aimed at a figure, 0 for any other aim - those are the area arm's - except from a tower,
    /// which scores its area spells per figure (0x00763533: 2, and 1 for line 0x4B). A target the
    /// cast test refuses scores 0 as well; the candidate still draws its jitter.
    pub(crate) fn spell_weight(&self, caster: u16, target: u16, row: &SpellRow) -> u32 {
        if self.can_cast(caster, row.id, target).is_err() {
            return 0;
        }
        if is_position_spell(row) {
            let tower = self
                .figure(caster)
                .is_some_and(|f| f.flags & figure_flags::TOWER != 0);
            return match (tower, self.has_spell_line(target, row.line)) {
                (true, false) if row.line == 0x4B => 1,
                (true, false) => 2,
                _ => 0,
            };
        }
        self.ai_weight(caster, target, row)
    }

    /// The weight a spell line's cast at `target` costs the action: the enemy filter
    /// (`0x00760141`) for a hostile target, the friend filter (`0x007616AE`) for a friendly one.
    /// `0` refuses the cast; larger values are weaker preferences (FIG-JOB-T3b).
    fn ai_weight(&self, caster: u16, target: u16, row: &SpellRow) -> u32 {
        if self.figure(target).is_none() {
            return 0;
        }
        // The filter follows the action's list selector, which GetActionStats writes from the
        // spell's `CastType1` (0x0066DCF0): kind 2 is the friend list, everything else the enemy
        // list (kind 3's neutral warning leaves the selector alone).
        let enemy_arm = row.relation != relation::FRIEND;
        let weight = if enemy_arm {
            self.enemy_filter(caster, target, row)
        } else {
            self.friend_filter(caster, target, row)
        };
        if weight == 0 {
            return 0;
        }
        // Both filters end with the same test: a target that already carries the line is passed
        // over, except for the lines whose case arm marks itself exempt (0x006FE4EA's caller).
        let exempt: &[u16] = if enemy_arm {
            &ENEMY_EXEMPT
        } else {
            &FRIEND_EXEMPT
        };
        if !exempt.contains(&row.line) && self.has_spell_line(target, row.line) {
            return 0;
        }
        weight
    }

    /// The enemy-list filter (0x00760141). 2 is its base weight; the arms below read the target's
    /// level byte (`+0x12A1C` of the AI object, written from the record's `+25`), its life and
    /// unit-row Type byte (`0x006FEB2B`: at most 30 is a small unit) and the spell row's stat
    /// dwords (the 0x4C-byte work record `0x0075E0D4` copies from the row: `+0x20` = `Params[0]`,
    /// `+0x24` = `Params[1]`, `+0x28` = `Params[2]`, `+0x2C` = `Params[3]`, `+0x38` = `Params[6]`).
    fn enemy_filter(&self, caster: u16, target: u16, row: &SpellRow) -> u32 {
        let Some(t) = self.figure(target) else {
            return 0;
        };
        let level = u32::from(t.level);
        let small = self.unit_class(target) <= 30;
        let unkillable = t.flags & figure_flags::UNKILLABLE != 0;
        match row.line {
            // Freeze: a target that is already hurt.
            9 => {
                if t.stats.life.current() < i32::from(t.stats.life.max()) {
                    4
                } else {
                    2
                }
            }
            // Fire Burst, Icestrike, Fireburst, the tower and curse lines: a low level is the
            // better target.
            1 | 0xD | 0xE | 0x91 | 0x9F => {
                if level < 3 {
                    4
                } else {
                    2
                }
            }
            // Poison, Pestilence: a low level target.
            5 | 0x17 => {
                if level < 3 {
                    4
                } else {
                    2
                }
            }
            // Death, Pain: a stronger target is worth twice every five levels.
            3 | 0x12 => {
                if level == 0 {
                    2
                } else {
                    (level / 5 + 1) * 2
                }
            }
            // Mana Tap: the caster's mana is at most 95 % and the target still has 10 %.
            0x43 => {
                let Some(c) = self.figure(caster) else {
                    return 0;
                };
                let cur = c.stats.mana.current();
                let tcur = t.stats.mana.current();
                if f64::from(cur) <= f64::from(c.stats.mana.max()) * 0.95
                    && f64::from(i32::from(t.stats.mana.max())) * 0.1 <= f64::from(tcur)
                {
                    2
                } else {
                    0
                }
            }
            // Life Tap: the caster's life is below 95 % and the target's above 10 %.
            0x13 => {
                let Some(c) = self.figure(caster) else {
                    return 0;
                };
                let cur = c.stats.life.current();
                if f64::from(cur) < f64::from(c.stats.life.max()) * 0.95
                    && f64::from(i32::from(t.stats.life.max())) * 0.1
                        <= f64::from(t.stats.life.current())
                {
                    2
                } else {
                    0
                }
            }
            // Petrify: the spell's level stat word must reach the target's level.
            0x19 => {
                if row.param(2) < level {
                    0
                } else {
                    2
                }
            }
            // Hypnotize and its family: a big unit, and a level the stat word covers.
            0x15 | 0xA1 | 0xA7 | 0xD7 => {
                let weight = if small { 4 } else { 2 };
                if row.param(2) < level {
                    0
                } else {
                    weight
                }
            }
            // The finishing lines: never an unkillable target, never one above the stat word.
            0x2E | 0x7A => {
                if unkillable || row.param(6) < level {
                    0
                } else {
                    2
                }
            }
            0x6C | 0x78 => {
                if unkillable || row.param(2) < level {
                    0
                } else {
                    2
                }
            }
            // Hallow: only the undead (figure flag bit 0x1, 0x00679FC0), and it may be re-cast.
            0x3A => {
                if t.flags & figure_flags::UNDEAD != 0 {
                    2
                } else {
                    0
                }
            }
            // Silence and the like: never a small unit.
            0x48 | 0xD8 => {
                if small {
                    0
                } else {
                    2
                }
            }
            // Demoralization: the stat word `Params[1]` must reach the level.
            0x80 => {
                if row.param(1) < level {
                    0
                } else {
                    2
                }
            }
            // 0x7B/0x7C: the stat word `Params[0]` must reach the level.
            0x7B | 0x7C => {
                if row.param(0) < level {
                    0
                } else {
                    2
                }
            }
            // Amok: at least two enemies known and the stat word reaching the level.
            0x4F => {
                if self.known_enemies(caster).len() < 2 || row.param(2) < level {
                    0
                } else {
                    2
                }
            }
            // The aura dispels (0x00760141, FIG-JOB "the enemy filter"): a target that does not
            // carry spell id 0x49 keeps the default 2; with 0x49 on it the weight stays 2 only
            // while the target carries an aura of the kind being dispelled (line 0x60 = white,
            // 0x70 = black, the slot lines read through 0x0072A980), else 0 (never pick).
            0x60 | 0x70 => {
                if !self.has_spell_id(target, 0x49) || self.carries_aura(target, row.line == 0x60) {
                    2
                } else {
                    0
                }
            }
            // Line 0x4B's arm (0x00763533) stores the target and re-stamps the goal; the cast
            // itself is allowed.
            0x4B => 2,
            _ => 4,
        }
    }

    /// Whether `figure`'s spell list holds the exact spell id `spell` (0x006FE46F, the aura
    /// filter's 0x49 test).
    fn has_spell_id(&self, figure: u16, spell: u16) -> bool {
        let table = &self.handlers.spell_table;
        table
            .on_figure(figure)
            .iter()
            .any(|i| table.get(*i).is_some_and(|s| s.spell == spell))
    }

    /// Whether `figure` carries an aura spell of the white or the black set: every slot's line is
    /// read (0x0072A980) and tested with `Eng_spell_IsWhiteAuraSpell`/`...BlackAuraSpell`
    /// (`spells::magic::{WHITE_AURAS, BLACK_AURAS}`).
    fn carries_aura(&self, figure: u16, white: bool) -> bool {
        let lines: &[u16] = if white {
            &super::magic::WHITE_AURAS
        } else {
            &super::magic::BLACK_AURAS
        };
        let table = &self.handlers.spell_table;
        table
            .on_figure(figure)
            .iter()
            .any(|i| table.get(*i).is_some_and(|s| lines.contains(&s.line)))
    }

    /// The friend-list filter (0x007616AE). Its base weight is **1** (a bonus below the neutral 2
    /// of its default arm). Every arm is built (SPELL-01-49): the enemy list is
    /// [`World::known_enemies`] and the friend list is [`World::battle_friends`], which holds
    /// the checker itself.
    fn friend_filter(&self, caster: u16, target: u16, row: &SpellRow) -> u32 {
        let (Some(c), Some(t)) = (self.figure(caster), self.figure(target)) else {
            return 0;
        };
        let own = target == caster;
        let enemy = || !self.known_enemies(caster).is_empty();
        // The self-cast gate: the current mana is at least one and a half times the cost.
        let spare = i64::from(c.stats.mana.current()) * 2 >= i64::from(row.mana) * 3;
        let life = |f: &Figure| i64::from(f.stats.life.percent_left());
        let one = |ok: bool| u32::from(ok);
        // The group abilities' count: friends of a warrior kind not carrying the line.
        let rest = || 100 - i64::from(row.param(0));
        match row.line {
            // Healing, Greater Healing, Healing Aura: a target below its maximum, but neither
            // nearly whole (above 90 %) nor nearly gone (below 10 %) - those cost twice. Every
            // cast already in flight at the target counts as this heal's power.
            2 | 0x2D | 0x90 => {
                let left = i64::from(t.stats.life.current());
                let max = i64::from(t.stats.life.max());
                let healed =
                    left + i64::from(self.casts_in_flight_at(target)) * i64::from(row.param(0));
                if healed >= max || left <= 0 {
                    0
                } else if healed > max * 9 / 10 || healed < max / 10 {
                    2
                } else {
                    1
                }
            }
            // Cure Poison only when the target is poisoned (line 5); Cure Disease only when it is
            // diseased (line 0x17).
            7 => one(self.has_spell_line(target, 5)),
            0x18 => one(self.has_spell_line(target, 0x17)),
            // The shields (Fire Shield, Ice Shield, Thorn Shield and the two higher ones): only
            // with an enemy known; a small unit costs twice, a hurt caster twice again.
            0xC | 0xF | 0x2F | 0x74 | 0x8C => {
                if !enemy() {
                    return 0;
                }
                let weight = if self.unit_class(target) <= 30 { 4 } else { 2 };
                if c.stats.life.current() < i32::from(c.stats.life.max()) {
                    weight * 2
                } else {
                    weight
                }
            }
            // The summons, combat arts and auras: the caster itself, an enemy known and the mana
            // to spare. The helpful auras (0x66..0x81) also ask for a listed friend; the list
            // holds the checker, so one is always there.
            0x14 | 0x1D | 0x1F | 0x21 | 0x5C | 0x6A | 0x6D | 0x85 | 0x88 | 0x8D | 0xBC | 0xC6
            | 0xCB | 0xCE | 0xD1 | 0xD3 | 0x58 | 0x59 | 0x5B | 0x5E | 0x5F | 0x61 | 0x62 | 0x7F
            | 0x83 | 0x66 | 0x68 | 0x6E | 0x6F | 0x71 | 0x73 | 0x81 => one(own && spare && enemy()),
            // Two of the helpful auras also want somebody of the list hurt.
            0x67 | 0x6B => one(own && spare && enemy() && self.friends_miss_life(caster)),
            // Death Grasp: only a target below half its life; ten times the cost otherwise.
            0x20 => {
                if t.stats.life.percent_left() < 50 {
                    10
                } else {
                    0
                }
            }
            // The engine's quotient `(2 * mana test) / max²` truncates to 0 on every path that
            // reaches it.
            0x42 => 0,
            // Extinct: the caster, with an enemy within 9 cells whose life is at most
            // `Params[0]`.
            0x51 => one(own
                && self.known_enemies(caster).into_iter().any(|e| {
                    self.figure(e).is_some_and(|f| {
                        i64::from(f.stats.life.current()) <= i64::from(row.param(0))
                            && heuristic(c.cell, f.cell) < 10
                    })
                })),
            // An undead caster casting on itself.
            0x72 => one(t.flags & figure_flags::UNDEAD != 0 && own && spare && enemy()),
            // The caster, with two enemies within 9 cells.
            0x77 | 0x7E | 0x86 | 0x89 | 0x8E => one(own
                && self
                    .known_enemies(caster)
                    .into_iter()
                    .filter(|e| {
                        self.figure(*e)
                            .is_some_and(|f| heuristic(c.cell, f.cell) < 10)
                    })
                    .count()
                    >= 2),
            // War Cry, Patronize, Endurance: four friends listed, three of them warriors
            // without the line.
            0x94 | 0x96 | 0x97 => {
                let friends = self.battle_friends(caster);
                one(own
                    && friends.len() >= 4
                    && enemy()
                    && friends
                        .iter()
                        .filter(|f| {
                            !self.has_spell_line(**f, row.line)
                                && self.figure(**f).is_some_and(|f| {
                                    alive(f) && WARRIOR_KINDS.contains(&f.job.task)
                                })
                        })
                        .count()
                        >= 3)
            }
            // Blessing: nobody listed carries it, three warriors below `100 - Params[0]` percent.
            0x95 => {
                let friends = self.battle_friends(caster);
                if !own || friends.len() < 4 || !enemy() || !self.friends_miss_life(caster) {
                    return 0;
                }
                let mut hurt = 0u32;
                for f in friends {
                    let Some(m) = self.figure(f).filter(|m| alive(m)) else {
                        continue;
                    };
                    if self.has_spell_line(f, row.line) {
                        return 0;
                    }
                    if WARRIOR_KINDS.contains(&m.job.task) && life(m) < rest() {
                        hurt += 1;
                        if hurt >= 3 {
                            break;
                        }
                    }
                }
                one(hurt >= 3)
            }
            // Berserk: the caster itself, with an enemy known. The troll's version (requirement
            // level above 100, spell 1627) waits until a quarter of the life is left; the manual's
            // "half" is the troll's fury, the engine's threshold is 25 % (RACE-01-23).
            0x98 => one(own && enemy() && (row.requirements[0][2] <= 100 || life(c) <= 25)),
            0x99 => one(own && enemy() && life(c) <= rest()),
            0x9A | 0x9C | 0x9D | 0x9E => one(own && enemy()),
            0x9B | 0xDD => one(own && enemy() && life(c) <= 80),
            // Never chosen.
            0xA4 | 0xF1 => 0,
            // An enemy known; the engine moves the action's target to the caster, so only the
            // caster's own candidate scores.
            0xAB => one(own && enemy()),
            0xDC => one(own && enemy() && life(c) <= 25),
            // The caster, with a hurt hostile (below half life) within two cells.
            0xDE => one(own
                && enemy()
                && self.figures().any(|(i, f)| {
                    i != caster
                        && alive(f)
                        && self.enemies(c, f)
                        && heuristic(c.cell, f.cell) <= 2
                        && life(f) < 50
                })),
            _ => 2,
        }
    }

    /// The casts in flight at `target`: the list the pre-cast job appends to the target's record
    /// (0x006EC750) and job 7 or a cancel takes off again (0x006AEB80). Ours reads it from the
    /// casters' running jobs.
    fn casts_in_flight_at(&self, target: u16) -> u32 {
        let n = self
            .figures()
            .filter(|(_, f)| {
                alive(f)
                    && matches!(f.job.id, JobId::CAST | JobId::CAST_RESOLVE)
                    && f.job.target.kind == 1
                    && f.job.target.index == target
            })
            .count();
        u32::try_from(n).unwrap_or(u32::MAX)
    }

    /// The friend list's missing life is not 0 (`+0x3F18`, summed by 0x0075E3D8).
    fn friends_miss_life(&self, caster: u16) -> bool {
        self.battle_friends(caster)
            .into_iter()
            .filter_map(|f| self.figure(f))
            .any(|f| alive(f) && f.stats.life.current() < i32::from(f.stats.life.max()))
    }

    /// The enemies the checker knows: the engine's per-figure enemy vector at `+0xACD0`, whose
    /// length the friend filter's `enemy()` test reads (`+0x1FA0`, 0x007616AE). The battle check
    /// fills it from its three candidate arms (0x0075E491's area scan, 0x0075E982's own hate table
    /// and 0x0075B7CE's friends' enemies, FIG-JOB-T3), so it is
    /// [`World::battle_enemy_list`] - the same list the pick scores, one entry per figure.
    fn known_enemies(&self, caster: u16) -> Vec<u16> {
        self.battle_enemy_list(caster)
    }

    /// The radius gate a spell action must pass (0x0075F5DD for an enemy-list line, 0x007612F8
    /// for a friend-list one), `None` when it refuses, else the re-stamped goal cell
    /// (0x006CF100/0x006CF170).
    ///
    /// The engine scores a friend-list spell either through its friend-figure arm (0x7616AE,
    /// no gate) or through this area/self arm, and picks whichever applies; a line neither arm
    /// names simply has no gate. So only the lines the gate names can be refused here - refusing
    /// an unnamed line would drop every buff the friend-figure arm carries.
    pub(crate) fn ai_gate(&self, caster: u16, row: &SpellRow) -> Option<Cell> {
        let me = self.figure(caster)?;
        // The engine's split is the action's `CastType1` (0x0066DCF0): 2 = the friend/area arm,
        // every other kind - including 3, the neutral one - the enemy arm (`cmp eax, 2; jne`).
        if row.relation == relation::FRIEND {
            self.friend_gate(caster, me, row)
        } else {
            self.enemy_gate(caster, row)
        }
    }

    /// 0x0075F5DD's lines: a count of enemies (or of other owners' figures) within a radius field
    /// of the spell row. The goal stays the caster's cell.
    fn enemy_gate(&self, caster: u16, row: &SpellRow) -> Option<Cell> {
        let me = self.figure(caster)?;
        let allowed = match row.line {
            // At least five figures of other owners within `Params[0]`.
            0xC3 => {
                let radius = row.param(0);
                self.figures()
                    .filter(|(i, f)| {
                        *i != caster
                            && alive(f)
                            && f.flags & GONE == 0
                            && f.owner != me.owner
                            && heuristic(me.cell, f.cell) <= radius
                    })
                    .count()
                    >= 5
            }
            // Three known enemies within the line's own radius field that do not already carry
            // the line.
            10 | 0xB | 0xBB | 0xC8 | 0xD2 | 0xD8 | 0xCF | 0xD7 => {
                let radius = match row.line {
                    0xCF => row.param(1),
                    0xD7 => row.param(3),
                    0xB | 0xBB | 0xD8 => row.param(2),
                    _ => row.param(0),
                };
                self.known_enemies(caster)
                    .into_iter()
                    .filter(|e| {
                        self.figure(*e).is_some_and(|f| {
                            heuristic(me.cell, f.cell) <= radius
                                && !self.has_spell_line(*e, row.line)
                        })
                    })
                    .count()
                    >= 3
            }
            // The allies within `Params[2]` must stay below a third of the list plus two
            // (`(count + 2) / 3`).
            0x49..=0x4C => {
                let radius = row.param(2);
                let mut total = 0usize;
                let mut near = 0usize;
                for (i, f) in self.figures() {
                    if i == caster || !alive(f) || !self.friends(me, f) {
                        continue;
                    }
                    total += 1;
                    if heuristic(me.cell, f.cell) <= radius {
                        near += 1;
                    }
                }
                near < total.div_ceil(3)
            }
            // Line 0x1C always passes; every other line has no gate here (see `ai_gate`).
            _ => true,
        };
        allowed.then_some(me.cell)
    }

    /// 0x007612F8's lines: the group sums (`+0x3F18`/`+0x129E8`) and the own-owner count, with
    /// line 0x1E's centroid goal.
    fn friend_gate(&self, caster: u16, me: &Figure, row: &SpellRow) -> Option<Cell> {
        // The (life used, life total) of the friends the caster perceives: the sums the AI object
        // keeps for the group gates.
        let group = || {
            let mut used = 0i64;
            let mut total = 0i64;
            for (i, f) in self.figures() {
                if i == caster || !alive(f) || !self.friends(me, f) {
                    continue;
                }
                used += i64::from(f.stats.life.used);
                total += i64::from(f.stats.life.max());
            }
            (used, total)
        };
        let (used, total) = group();
        match row.line {
            // Three own-owner figures within `Params[2]`; the goal moves to their centroid.
            0x1E => {
                let radius = row.param(2);
                let mut n = 0u32;
                let mut x = 0u32;
                let mut y = 0u32;
                for (_, f) in self.figures() {
                    if !alive(f) || f.owner != me.owner || heuristic(me.cell, f.cell) > radius {
                        continue;
                    }
                    n += 1;
                    x += u32::from(f.cell.x);
                    y += u32::from(f.cell.y);
                }
                if n < 3 {
                    return None;
                }
                let cell = Cell::new((x / n) as u16, (y / n) as u16);
                Some(cell)
            }
            // The group is missing more than 4 % of its life.
            0x2B | 0x2C => {
                if total == 0 {
                    return None;
                }
                (used * 100 / total > 4).then_some(me.cell)
            }
            // The same 5 % gate, then five own-owner figures within `Params[0]`.
            0xBA => {
                if total == 0 || used * 100 / total < 5 {
                    return None;
                }
                let radius = row.param(0);
                let n = self
                    .figures()
                    .filter(|(_, f)| {
                        alive(f)
                            && f.flags & GONE == 0
                            && f.owner == me.owner
                            && heuristic(me.cell, f.cell) <= radius
                    })
                    .count();
                (n >= 5).then_some(me.cell)
            }
            _ => Some(me.cell),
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
    use crate::battle::{BattleRules, RaceBattle};
    use crate::figure::Figure;
    use crate::spells::SpellTarget;

    fn berserk(level: u8) -> SpellRow {
        let mut req = [[0u8; 3]; 3];
        req[0] = [1, 0, level];
        SpellRow {
            id: if level > 100 { 1627 } else { 1588 },
            line: 0x98,
            requirements: req,
            mana: 25,
            cast_ms: 1000,
            recast_ms: 2000,
            min_range: 0,
            max_range: 15,
            relation: crate::spells::relation::FRIEND,
            target_kind: 1,
            ..SpellRow::default()
        }
    }

    /// A troll (race 4) and an enemy (race 5) next to each other, the troll knowing the enemy.
    fn world(life_used: u16) -> World {
        build(life_used, crate::Cell::new(11, 10), true)
    }

    /// The same without the enemy known: no hate entry and the enemy out of the troll's vision.
    fn world_alone(life_used: u16) -> World {
        build(life_used, crate::Cell::new(50, 50), false)
    }

    fn build(life_used: u16, enemy_cell: crate::Cell, know: bool) -> World {
        let mut w = World::new(crate::MapGrid::flat(64), crate::JobTable::from_millis(&[]));
        let race = |faction| RaceBattle {
            faction,
            ..RaceBattle::default()
        };
        w.set_battle_rules(BattleRules::from_rows(
            &[(4, race(1)), (5, race(2))],
            &[((1, 1), 100), ((1, 2), -100), ((2, 1), -100), ((2, 2), 100)],
        ));
        let mut troll = Figure {
            cell: crate::Cell::new(10, 10),
            owner: 1,
            race: 4,
            level: 10,
            ..Figure::default()
        };
        troll.stats.life.base = 100;
        troll.stats.life.used = life_used;
        if know {
            crate::combat::add_hate(&mut troll, 2, 100);
        }
        w.insert(1, troll);
        let mut enemy = Figure {
            cell: enemy_cell,
            owner: 2,
            race: 5,
            level: 10,
            ..Figure::default()
        };
        enemy.stats.life.base = 100;
        w.insert(2, enemy);
        w
    }

    /// The enemy filter's tail (0x00760141): a target that already carries the line is passed
    /// over, except for the six lines the filter exempts. Icestrike (0x91, a tower's line) and
    /// Fireburst (0x9F) are the ones the old two-line list missed; 0x50 is not exempt. The
    /// unlisted line's weight is the filter's default 4.
    #[test]
    fn a_line_the_engine_exempts_may_be_cast_again_on_its_carrier() {
        let row = |line: u16| SpellRow {
            id: 1600,
            line,
            max_range: 15,
            relation: crate::spells::relation::ENEMY,
            target_kind: 1,
            ..SpellRow::default()
        };
        for line in [0x91u16, 0x9F] {
            let mut w = world(0);
            w.handlers.spell_table.fixture_slot(2, 60, line);
            // The line's own weight (the low-level group: 2 at a level-10 target), not the tail's
            // refusal - the target carries the line, so an unexempt line would read 0.
            assert_eq!(w.ai_weight(1, 2, &row(line)), 2, "line {line:#x} re-casts");
        }
        // A line that is not exempt: the same target carrying it is passed over, and the same
        // spell weighs the default 4 while the target does not carry it.
        let mut w = world(0);
        w.handlers.spell_table.fixture_slot(2, 61, 0x50);
        assert_eq!(w.ai_weight(1, 2, &row(0x50)), 0);
        let w = world(0);
        assert_eq!(w.ai_weight(1, 2, &row(0x50)), 4);
    }

    /// RACE-01-23 with 0x007616AE case 0x98: the troll's Berserk (requirement level 101) waits
    /// until a quarter of the life is left; the normal Berserk may run whenever an enemy is
    /// known, and neither without one.
    #[test]
    fn the_troll_berserk_waits_until_a_quarter_life() {
        let troll = berserk(101);
        // Whole: refused.
        let w = world(0);
        assert_eq!(w.ai_weight(1, 1, &troll), 0);
        // A quarter left (75 of 100 used): the friend filter's base weight 1.
        let w = world(75);
        assert_eq!(w.ai_weight(1, 1, &troll), 1);
        // The normal Berserk weighs 1 while whole.
        let normal = berserk(1);
        let w = world(0);
        assert_eq!(w.ai_weight(1, 1, &normal), 1);
        // No enemy known: refused (the filter's `+0x1FA0` gate).
        let w = world_alone(0);
        assert_eq!(w.ai_weight(1, 1, &normal), 0);
        // It never ranks an ally that is not the caster.
        assert_eq!(w.ai_weight(1, 2, &normal), 0);
    }

    /// 0x00760141's per-line weights in the cost-multiplier direction: Death and Pain charge more
    /// at a strong target, Hallow only aims at the undead, and an unlisted line weighs 4.
    #[test]
    fn the_enemy_filter_weights_follow_the_lines() {
        let row = |line: u16| SpellRow {
            id: 1600,
            line,
            relation: crate::spells::relation::ENEMY,
            target_kind: 1,
            ..SpellRow::default()
        };
        let w = world(0);
        // Fire Burst (line 1) at a level-10 target: neutral.
        assert_eq!(w.ai_weight(1, 2, &row(1)), 2);
        // Death (line 3): (10 / 5 + 1) * 2 = 6.
        assert_eq!(w.ai_weight(1, 2, &row(3)), 6);
        // Hallow (line 0x3A) at a living target: refused.
        assert_eq!(w.ai_weight(1, 2, &row(0x3A)), 0);
        // An unlisted enemy line: the filter's default 4.
        assert_eq!(w.ai_weight(1, 2, &row(0x50)), 4);
    }

    /// 0x00760141's two aura-dispel arms: with spell 0x49 on the target, the white dispel weighs
    /// 2 only while a white aura is on it (and 0 without one); the black dispel wants a black
    /// aura. A target without 0x49 keeps the default 2.
    #[test]
    fn the_aura_dispel_weights_need_the_aura_of_their_kind() {
        let row = |line: u16| SpellRow {
            id: 1200 + line,
            line,
            relation: crate::spells::relation::ENEMY,
            target_kind: 1,
            ..SpellRow::default()
        };
        let mut w = world(0);
        // Spell 0x49 is not on the target: both dispels keep the default weight.
        assert_eq!(w.ai_weight(1, 2, &row(0x60)), 2);
        assert_eq!(w.ai_weight(1, 2, &row(0x70)), 2);
        // Spell 0x49 on it, no aura: both are refused.
        w.handlers.spells.insert_row(SpellRow {
            id: 0x49,
            line: 0x50,
            ..SpellRow::default()
        });
        w.add_spell(0x49, SpellTarget::figure(2), SpellTarget::figure(2))
            .expect("slot");
        assert_eq!(w.ai_weight(1, 2, &row(0x60)), 0);
        assert_eq!(w.ai_weight(1, 2, &row(0x70)), 0);
        // A white aura (line 0x66) lets the white dispel through, not the black one.
        w.handlers.spells.insert_row(SpellRow {
            id: 1201,
            line: 0x66,
            ..SpellRow::default()
        });
        w.add_spell(1201, SpellTarget::figure(2), SpellTarget::figure(2))
            .expect("slot");
        assert_eq!(w.ai_weight(1, 2, &row(0x60)), 2, "a white aura is there");
        assert_eq!(w.ai_weight(1, 2, &row(0x70)), 0, "no black aura");
        // A black aura (line 0x62) adds the black arm.
        w.handlers.spells.insert_row(SpellRow {
            id: 1202,
            line: 0x62,
            ..SpellRow::default()
        });
        w.add_spell(1202, SpellTarget::figure(2), SpellTarget::figure(2))
            .expect("slot");
        assert_eq!(w.ai_weight(1, 2, &row(0x70)), 2, "a black aura is there");
    }

    /// 0x007616AE's friend arms: a heal of a properly hurt friend weighs 1, one of a nearly whole
    /// or nearly gone target 2, one of a whole target refuses; a shield needs an enemy seen and
    /// charges a small unit twice.
    #[test]
    fn the_friend_filter_weights_follow_the_lines() {
        let row = |line: u16| SpellRow {
            id: 1600,
            line,
            relation: crate::spells::relation::FRIEND,
            target_kind: 1,
            ..SpellRow::default()
        };
        for (used, want) in [(0u16, 0u32), (50, 1), (95, 2), (5, 2)] {
            let mut w = world(0);
            if let Some(f) = w.figure_mut(1) {
                f.stats.life.used = used;
            }
            assert_eq!(w.ai_weight(1, 1, &row(2)), want, "{used} of 100 used");
        }
        // A shield: the enemy is known, the troll is hurt and a small unit -> 8.
        let mut w = world(0);
        if let Some(f) = w.figure_mut(1) {
            f.stats.life.used = 10;
        }
        assert_eq!(w.ai_weight(1, 1, &row(0x0C)), 8);
        // Without a known enemy the shield is refused.
        let w = world_alone(10);
        assert_eq!(w.ai_weight(1, 1, &row(0x0C)), 0);
    }

    /// SPELL-01-49: the self-cast gates, the life gates and the exempt set of
    /// 0x007616AE. The caster is figure 1, its known enemy figure 2.
    #[test]
    fn the_friend_filters_self_cast_arms_follow_the_engine() {
        let row = |line: u16, params: [u32; 10]| SpellRow {
            id: 1600,
            line,
            mana: 20,
            params,
            relation: crate::spells::relation::FRIEND,
            target_kind: 1,
            ..SpellRow::default()
        };
        let with = |mana: u16, used: u16| {
            let mut w = world(used);
            let f = w.figure_mut(1).unwrap();
            f.stats.mana.base = mana;
            f.job.task = 11;
            w
        };
        let none = [0u32; 10];
        // A summon: 30 mana is one and a half times the cost of 20, 29 is not.
        for line in [0x14, 0x58, 0x66, 0x81, 0xD3] {
            assert_eq!(
                with(30, 0).ai_weight(1, 1, &row(line, none)),
                1,
                "{line:#x}"
            );
            assert_eq!(
                with(29, 0).ai_weight(1, 1, &row(line, none)),
                0,
                "{line:#x}"
            );
            assert_eq!(
                with(30, 0).ai_weight(1, 2, &row(line, none)),
                0,
                "{line:#x}"
            );
        }
        assert_eq!(world_alone(0).ai_weight(1, 1, &row(0x9A, none)), 0);
        assert_eq!(with(0, 0).ai_weight(1, 1, &row(0x9A, none)), 1);
        // 0x67 wants a hurt figure in the friend list.
        assert_eq!(with(30, 0).ai_weight(1, 1, &row(0x67, none)), 0);
        assert_eq!(with(30, 1).ai_weight(1, 1, &row(0x67, none)), 1);
        // The life gates: 0x9B at most 80 percent, 0xDC at most 25, 0x99 at most 100 - P0.
        assert_eq!(with(0, 19).ai_weight(1, 1, &row(0x9B, none)), 0);
        assert_eq!(with(0, 20).ai_weight(1, 1, &row(0x9B, none)), 1);
        assert_eq!(with(0, 74).ai_weight(1, 1, &row(0xDC, none)), 0);
        assert_eq!(with(0, 75).ai_weight(1, 1, &row(0xDC, none)), 1);
        let mut p = none;
        p[0] = 40;
        assert_eq!(with(0, 39).ai_weight(1, 1, &row(0x99, p)), 0);
        assert_eq!(with(0, 40).ai_weight(1, 1, &row(0x99, p)), 1);
        // Never, and the quotient that truncates to 0.
        for line in [0xA4, 0xF1, 0x42] {
            assert_eq!(
                with(200, 50).ai_weight(1, 1, &row(line, none)),
                0,
                "{line:#x}"
            );
        }
        // Extinct: the enemy beside has 100 life; Params[0] must reach it.
        p[0] = 99;
        assert_eq!(with(0, 0).ai_weight(1, 1, &row(0x51, p)), 0);
        p[0] = 100;
        assert_eq!(with(0, 0).ai_weight(1, 1, &row(0x51, p)), 1);
        // One enemy is not two; an undead caster for 0x72.
        assert_eq!(with(30, 0).ai_weight(1, 1, &row(0x77, none)), 0);
        let mut w = with(30, 0);
        assert_eq!(w.ai_weight(1, 1, &row(0x72, none)), 0);
        w.figure_mut(1).unwrap().flags |= figure_flags::UNDEAD;
        assert_eq!(w.ai_weight(1, 1, &row(0x72, none)), 1);
    }

    /// A heal counts every cast already in flight at its target as its own power.
    #[test]
    fn a_heal_counts_the_casts_in_flight_at_its_target() {
        let mut params = [0u32; 10];
        params[0] = 30;
        let heal = SpellRow {
            id: 1600,
            line: 2,
            params,
            relation: crate::spells::relation::FRIEND,
            target_kind: 1,
            ..SpellRow::default()
        };
        let mut w = world(50);
        assert_eq!(w.ai_weight(1, 1, &heal), 1);
        // One cast in flight: 50 + 30 stays below 90 percent; a second one fills the target.
        for caster in [3, 4] {
            let mut f = Figure {
                owner: 1,
                race: 4,
                cell: crate::Cell::new(20, 20),
                ..Figure::default()
            };
            f.stats.life.base = 10;
            f.job.id = crate::job::JobId::CAST;
            f.job.target.kind = 1;
            f.job.target.index = 1;
            w.insert(caster, f);
            let want = if caster == 3 { 1 } else { 0 };
            assert_eq!(w.ai_weight(1, 1, &heal), want, "casters up to {caster}");
        }
    }

    /// 0x007612F8: line 0x1E needs three own-owner figures within `Params[2]` and re-stamps the
    /// goal at their centroid; two are not enough. 0x2B needs the group missing more than 4 % of
    /// its life.
    #[test]
    fn the_friend_gate_counts_the_group_and_moves_the_goal_to_the_centroid() {
        let mut row = SpellRow {
            id: 1600,
            line: 0x1E,
            relation: crate::spells::relation::FRIEND,
            params: [0, 0, 8, 0, 0, 0, 0, 0, 0, 0],
            ..SpellRow::default()
        };
        let mut w = world(0);
        // Only the caster: refused.
        assert!(w.ai_gate(1, &row).is_none());
        for (id, cell) in [
            (3u16, crate::Cell::new(11, 10)),
            (4, crate::Cell::new(13, 10)),
        ] {
            w.insert(
                id,
                Figure {
                    cell,
                    owner: 1,
                    race: 4,
                    ..Figure::default()
                },
            );
        }
        // Three own figures at x 10, 11, 13: the centroid is x 11, y 10.
        assert_eq!(w.ai_gate(1, &row), Some(crate::Cell::new(11, 10)));
        // The same line without the radius reaching the group: refused.
        row.params[2] = 0;
        assert!(w.ai_gate(1, &row).is_none());
        // Two of the caster's friends are missing a fifth of their life: 0x2B passes the 4 % gate.
        row.line = 0x2B;
        row.params[2] = 8;
        let mut w = world(0);
        let mut friend = Figure {
            cell: crate::Cell::new(11, 10),
            owner: 1,
            race: 4,
            ..Figure::default()
        };
        friend.stats.life.base = 100;
        friend.stats.life.used = 20;
        w.insert(3, friend);
        assert_eq!(w.ai_gate(1, &row), Some(crate::Cell::new(10, 10)));
        // A whole group refuses.
        if let Some(f) = w.figure_mut(3) {
            f.stats.life.used = 0;
        }
        assert!(w.ai_gate(1, &row).is_none());
    }

    /// 0x0075F5DD: line 0xA (Illuminate) needs three known enemies within its radius that do not
    /// already carry the line; 0xC3 needs five figures of other owners in its own radius.
    #[test]
    fn the_enemy_gate_needs_three_enemies_in_the_radius() {
        let row = |line: u16, radius: u32| SpellRow {
            id: 1600,
            line,
            relation: crate::spells::relation::ANY,
            params: [radius, radius, radius, radius, 0, 0, 0, 0, 0, 0],
            ..SpellRow::default()
        };
        let mut w = world(0);
        // One enemy known: the gate refuses.
        assert!(w.ai_gate(1, &row(0xA, 8)).is_none());
        for id in [3u16, 4] {
            w.insert(
                id,
                Figure {
                    cell: crate::Cell::new(10 + id, 12),
                    owner: 2,
                    race: 5,
                    ..Figure::default()
                },
            );
        }
        // The checker knows them through its hate table.
        if let Some(me) = w.figure_mut(1) {
            crate::combat::add_hate(me, 3, 100);
            crate::combat::add_hate(me, 4, 100);
        }
        // Three enemies within eight cells: allowed.
        assert!(w.ai_gate(1, &row(0xA, 8)).is_some());
        // Out of the radius: refused again.
        assert!(w.ai_gate(1, &row(0xA, 1)).is_none());
        // An enemy that already carries the line does not count: with all three carrying it the
        // action is refused.
        for id in [2u16, 3, 4] {
            w.handlers.spell_table.fixture_slot(id, 70, 0xA);
        }
        assert!(w.ai_gate(1, &row(0xA, 8)).is_none());
        // 0xC3: five figures of other owners within the radius.
        let mut w = world(0);
        for id in [3u16, 4, 5, 6] {
            w.insert(
                id,
                Figure {
                    cell: crate::Cell::new(10 + id, 11),
                    owner: 2,
                    race: 5,
                    ..Figure::default()
                },
            );
        }
        assert!(w.ai_gate(1, &row(0xC3, 12)).is_some());
        assert!(w.ai_gate(1, &row(0xC3, 1)).is_none());
    }

    /// The arena of the area arm's tests: the troll of [`world`] as a hero caster with spell
    /// `2000` (line 0xA, an area line) in its book, its mana full, and `enemies` hostile figures
    /// known through its hate table (enemy 2 is the first, at (11,10)).
    fn area_world(enemies: &[(u16, Cell)]) -> World {
        let mut w = world(0);
        w.handlers.spells.insert_row(SpellRow {
            id: 2000,
            line: 0xA,
            relation: crate::spells::relation::ANY,
            target_kind: 4,
            max_range: 40,
            params: [30, 0, 30, 0, 0, 0, 0, 0, 0, 0],
            ..SpellRow::default()
        });
        w.set_spellbook(1, vec![2000]);
        {
            let me = w.figure_mut(1).expect("the troll");
            me.job.task = crate::heroes::KIND_HERO;
            me.stats.mana.base = 100;
            me.stats.mana.used = 0;
            crate::combat::add_hate(me, 2, 100);
        }
        for &(id, cell) in enemies {
            w.insert(
                id,
                Figure {
                    cell,
                    owner: 2,
                    race: 5,
                    level: 10,
                    ..Figure::default()
                },
            );
            crate::combat::add_hate(w.figure_mut(1).expect("the troll"), id, 100);
        }
        w
    }

    /// SCR-04, the area arm (0x0075C5C1 at 0x75CAC0, its scoring label 0x0075CB4F): an area line
    /// is scored once, against a goal cell, and only when its list holds **more than four**
    /// entries. Four enemies are not enough; with five the pick is the area spell, aimed at the
    /// **nearest** enemy's cell, and its cost is divided by the list's count - three more enemies
    /// inside the candidate radius make the same cast cheaper. The list is the battle check's own
    /// (0x0075E982's 35-cell arm), so a hate entry beyond it does not count (round 26, ai26).
    #[test]
    fn the_area_spell_scores_a_horde_and_aims_at_its_nearest() {
        let four = [
            (3u16, Cell::new(13, 14)),
            (4, Cell::new(6, 13)),
            (5, Cell::new(14, 6)),
        ];
        let mut w = area_world(&four);
        assert!(
            w.ai_spell_choice(1, 2).is_none(),
            "four enemies: the area arm does not run and no other spell is known"
        );
        let mut w = area_world(&four);
        w.insert(
            6,
            Figure {
                cell: Cell::new(6, 6),
                owner: 2,
                race: 5,
                level: 10,
                ..Figure::default()
            },
        );
        crate::combat::add_hate(w.figure_mut(1).expect("the troll"), 6, 100);
        let five = w.ai_spell_choice(1, 2).expect("five enemies");
        assert_eq!(five.spell, 2000, "the area spell");
        assert_eq!(
            five.at,
            Some(Cell::new(11, 10)),
            "the goal is the nearest enemy's cell, not the picked one's"
        );
        // Three more enemies inside the check's 35-cell reach: the same goal, and the divisor
        // (8 instead of 5) makes the cast cheaper (`if cost < count { 1 } else { cost / count }`).
        let far = [
            (7u16, Cell::new(28, 28)),
            (8, Cell::new(30, 30)),
            (9, Cell::new(32, 32)),
        ];
        let mut w = area_world(&four);
        let mut more = Vec::from(far);
        more.push((6, Cell::new(6, 6)));
        for &(id, cell) in &more {
            w.insert(
                id,
                Figure {
                    cell,
                    owner: 2,
                    race: 5,
                    level: 10,
                    ..Figure::default()
                },
            );
            crate::combat::add_hate(w.figure_mut(1).expect("the troll"), id, 100);
        }
        let eight = w.ai_spell_choice(1, 2).expect("eight enemies");
        assert_eq!(eight.spell, 2000);
        assert_eq!(eight.at, Some(Cell::new(11, 10)));
        assert!(
            eight.cost < five.cost,
            "eight known enemies divide the cost further: {} against {}",
            eight.cost,
            five.cost
        );
        // A hate entry beyond the own table's 35 cells (0x0075E982, engine distance 42) is not on
        // the list: the same five enemies, the same cost.
        let mut w = area_world(&four);
        w.insert(
            6,
            Figure {
                cell: Cell::new(6, 6),
                owner: 2,
                race: 5,
                level: 10,
                ..Figure::default()
            },
        );
        crate::combat::add_hate(w.figure_mut(1).expect("the troll"), 6, 100);
        w.insert(
            7,
            Figure {
                cell: Cell::new(40, 40),
                owner: 2,
                race: 5,
                level: 10,
                ..Figure::default()
            },
        );
        crate::combat::add_hate(w.figure_mut(1).expect("the troll"), 7, 100);
        let beyond = w.ai_spell_choice(1, 2).expect("five enemies");
        assert_eq!(beyond.spell, 2000);
        assert_eq!(
            beyond.cost, five.cost,
            "an entry beyond 35 cells is not on the check's list"
        );
    }

    /// Battle start 0x0075BB20 -> 0x0075A930 (mode 0) -> 0x006F4475: a spell action picked inside
    /// its range band (0x0075B550) enters job 103 PreCast directly (0x006DEE90(0x67) after
    /// 0x00679F40); it takes neither the cast order 0x006FB310, job 125 nor the mode-2
    /// 0x00750C25/0x0075083D goal set. An AI area cast behind a building field that shades the
    /// caster's cell from the target therefore still casts, with its kind-4 goal cell.
    #[test]
    fn an_in_band_ai_cast_starts_pre_cast_without_the_goal_walk() {
        let mut w = area_world(&[
            (3, Cell::new(14, 11)),
            (4, Cell::new(15, 10)),
            (5, Cell::new(16, 10)),
            (6, Cell::new(14, 9)),
        ]);
        w.figure_mut(2).unwrap().cell = Cell::new(14, 10);
        for y in 8..=12u16 {
            w.grid.or_flags(
                Cell::new(12, y),
                crate::map::cell_flags::BLOCKED | crate::map::cell_flags::BUILDING_FIELD,
            );
        }
        let target = Cell::new(14, 10);
        let caster = Cell::new(10, 10);
        let goals =
            crate::path::approach_goals(&w.grid, target, 0, 40, w.grid.sector(caster), |_| false);
        assert!(
            !goals.contains(caster),
            "the wall shades the caster's cell from the target under 0x0075083D"
        );
        let choice = w.ai_spell_choice(1, 2).expect("five enemies");
        assert_eq!(choice.spell, 2000);
        assert_eq!(choice.at, Some(target), "the nearest enemy's cell");
        assert!(w.order_ai_cast(1, choice));
        let f = w.figure(1).unwrap();
        assert_eq!(f.job.id, JobId::PRE_CAST);
        assert_eq!(f.job.action_sub, 2000);
        assert_eq!(f.job.target.kind, 4);
        assert_eq!((f.job.target.x, f.job.target.y), (14, 10));
        assert_eq!(f.next_job.id, JobId::NONE, "no cast order walk was made");
        assert_eq!(f.cell, caster, "the caster stays where it stood");
    }

    /// A tower's shooter (flag 0x20000, job 142) takes the same direct 103; its cast chain is in
    /// the tower's standing jobs, so `hold_immobile` leaves it on the tower (0x006F4475).
    #[test]
    fn a_tower_flagged_figure_starts_pre_cast_directly_and_stays_on_its_tower() {
        let mut w = world(0);
        w.handlers.spells.insert_row(SpellRow {
            id: 2001,
            line: 1,
            relation: crate::spells::relation::ENEMY,
            target_kind: 1,
            min_range: 0,
            max_range: 15,
            mana: 0,
            ..SpellRow::default()
        });
        w.figure_mut(2).unwrap().cell = Cell::new(15, 10);
        {
            let me = w.figure_mut(1).unwrap();
            me.flags |= figure_flags::TOWER;
            me.job.id = JobId::WAR_TOWER_IDLE;
            me.job.task = crate::rts::task::WAR_TOWER;
            me.job.flags |= job_flags::CHECK_BATTLE;
            me.stats.mana.base = 100;
        }
        let choice = AiCast {
            spell: 2001,
            target: 2,
            cost: 1,
            at: None,
        };
        assert!(w.order_ai_cast(1, choice));
        let f = w.figure(1).unwrap();
        assert_eq!(f.job.id, JobId::PRE_CAST);
        assert_eq!(f.job.action_sub, 2001);
        assert_eq!((f.job.target.kind, f.job.target.index), (1, 2));
        assert!(
            !w.hold_immobile(1),
            "PreCast is one of the tower's standing jobs"
        );
        assert_eq!(w.figure(1).unwrap().job.id, JobId::PRE_CAST);
        assert_eq!(w.figure(1).unwrap().cell, Cell::new(10, 10));
    }

    /// AI-03, the target's own lines (0x007633E6): a hold line costs a target a hundredfold, a
    /// shield a fifth (125 / 100 = 1, no change), and a target without one the plain score. The
    /// hold is what makes the AI pick the other enemy of two equal ones.
    #[test]
    fn a_target_under_a_hold_line_costs_a_hundredfold() {
        let mut w = world(0);
        w.handlers.spells.insert_row(SpellRow {
            id: 2001,
            line: 1,
            relation: crate::spells::relation::ENEMY,
            target_kind: 1,
            max_range: 15,
            ..SpellRow::default()
        });
        w.set_spellbook(1, vec![2001]);
        {
            let me = w.figure_mut(1).expect("the troll");
            me.job.task = crate::heroes::KIND_HERO;
            me.stats.mana.base = 100;
        }
        // A second enemy at the other side of the caster, the same distance away.
        w.insert(
            3,
            Figure {
                cell: Cell::new(9, 10),
                owner: 2,
                race: 5,
                level: 10,
                ..Figure::default()
            },
        );
        crate::combat::add_hate(w.figure_mut(1).expect("the troll"), 3, 100);
        assert_eq!(w.target_line_weight(2), 100, "no line on the target");
        // A tie keeps the enemy the check picked (enemy 2, scored first).
        assert_eq!(w.ai_spell_choice(1, 2).expect("a target").target, 2);
        // A hypnosis line on it: 10 000 / 100 = x100, so the other enemy wins.
        w.handlers.spell_table.fixture_slot(2, 60, 0x15);
        assert_eq!(w.target_line_weight(2), 10_000);
        assert_eq!(
            w.ai_spell_choice(1, 2).expect("a target").target,
            3,
            "the held target is the dearer one"
        );
        // A shield line weighs 125, which the caller's `/ 100` turns into 1.
        let mut w = world(0);
        w.handlers.spell_table.fixture_slot(2, 61, 0xF);
        assert_eq!(w.target_line_weight(2), 125);
    }

    /// The blow's two reachability tests (0x0075C5C1 at 0x75D070, AI-01-17): the target must stand in
    /// the figure's own sector (0x006BC930), and one outside the blow's band needs a free cell next
    /// to it (0x00750C25 with 0x0075083D). Read again by sim171: both sit in the melee arm - a spell
    /// crosses a boundary and a ring of figures.
    #[test]
    fn a_blow_needs_the_targets_sector_and_a_free_cell_beside_it() {
        let bolt = |w: &mut World| {
            w.handlers.spells.insert_row(SpellRow {
                id: 2001,
                line: 1,
                relation: crate::spells::relation::ENEMY,
                target_kind: 1,
                max_range: 30,
                ..SpellRow::default()
            });
            w.set_spellbook(1, vec![2001]);
            let me = w.figure_mut(1).expect("the troll");
            me.job.task = crate::heroes::KIND_HERO;
            me.stats.mana.base = 100;
        };
        let mut w = world(0);
        w.figure_mut(1).expect("the troll").flags |= figure_flags::AGGROED;
        assert_eq!(w.battle_pick(1), Some(2), "one sector, in reach");
        // A sector boundary between the goal and the target's cell.
        w.grid.set_dynamic(Cell::new(11, 10), 0, 7, 0);
        assert_eq!(w.battle_pick(1), None, "another sector");
        bolt(&mut w);
        assert!(w.ai_spell_choice(1, 2).is_some(), "a spell crosses it");
        // A target far off, walled in by eight figures: no approach cell.
        let mut w = world(0);
        w.figure_mut(1).expect("the troll").flags |= figure_flags::AGGROED;
        let mut far = w.figure(2).expect("the enemy").clone();
        far.cell = Cell::new(20, 20);
        for (id, (dx, dy)) in [
            (10u16, (-1i32, -1i32)),
            (11, (0, -1)),
            (12, (1, -1)),
            (13, (-1, 0)),
            (14, (1, 0)),
            (15, (-1, 1)),
            (16, (0, 1)),
            (17, (1, 1)),
        ] {
            w.insert(
                id,
                Figure {
                    cell: Cell::new(
                        u16::try_from(20 + dx).expect("cell"),
                        u16::try_from(20 + dy).expect("cell"),
                    ),
                    owner: 1,
                    race: 4,
                    ..Figure::default()
                },
            );
        }
        w.insert(2, far.clone());
        assert_eq!(w.battle_pick(1), None, "walled in");
        bolt(&mut w);
        assert!(w.ai_spell_choice(1, 2).is_some(), "a spell flies over them");
        // One free neighbour is enough.
        if let Some(f) = w.figure_mut(17) {
            f.cell = Cell::new(50, 50);
        }
        assert_eq!(w.battle_pick(1), Some(2), "an approach cell exists");
    }

    /// The area arm's **friend** side (0x0075C5C1's `CastType1` 2 branch): weight 5, the goal at
    /// the friends' mean cell (0x0075F197). Line 0x2B's own gate needs the group missing more than
    /// 4 % of its life, so the five friends are hurt.
    #[test]
    fn the_area_spell_on_friends_costs_five_and_aims_at_their_mean() {
        let mut w = world(0);
        w.handlers.spells.insert_row(SpellRow {
            id: 2003,
            line: 0x2B,
            relation: crate::spells::relation::FRIEND,
            target_kind: 4,
            max_range: 30,
            ..SpellRow::default()
        });
        w.set_spellbook(1, vec![2003]);
        {
            let me = w.figure_mut(1).expect("the troll");
            me.job.task = crate::heroes::KIND_HERO;
            me.stats.mana.base = 100;
        }
        for (id, x) in [(3u16, 12u16), (4, 14), (5, 16), (6, 18), (7, 20)] {
            let mut friend = Figure {
                cell: Cell::new(x, 10),
                owner: 1,
                race: 4,
                ..Figure::default()
            };
            friend.stats.life.base = 100;
            friend.stats.life.used = 20;
            w.insert(id, friend);
        }
        let pick = w.ai_spell_choice(1, 2).expect("five hurt friends");
        assert_eq!(pick.spell, 2003);
        assert_eq!(
            pick.at,
            Some(Cell::new(16, 10)),
            "the mean of the five friends' cells"
        );
    }
}
