// SPDX-License-Identifier: GPL-3.0-or-later
//! Ranged combat: the shot chain of jobs 71 and 74 and the arrow in flight (COMBAT-01-09..12).
//!
//! A figure whose slot-3 item is a ranged weapon (item subcategory 12) has the action 0x2712 in
//! its action list. The chain, read from the engine:
//!
//! - **Choosing the action.** The battle AI scores every candidate with each action the figure
//!   has: the melee blow weighs 10, the shot 8 (`battle::AttackKind`), both times
//!   `(gap + 1) * (dist / 5 + 1)` with the gap measured against the action's own reach. A manual
//!   attack order uses the shot when the target is two or more steps away (engine distance) and
//!   the figure has the ranged action; adjacent targets get the melee blow (0x006E2A50, case 125).
//! - **Reach.** `d²` between `min² - 1` and `max² + 1` of the ranged weapon block
//!   (0x0075B550); so a bow with range 2..13 cannot shoot at an adjacent cell.
//! - **Aim (job 71).** Entered through 0x006E2740, which loads the cycle `J40 * 100 / weapon
//!   speed * 100 / fight speed * race FightSpeed / 100` (16.16 ticks); the handler (0x006EB130)
//!   at its end rolls the shot and enters job 74.
//! - **The shot.** The same hit roll and damage roll as a blow (0x006E0B00 with the ranged
//!   block): a miss ends there (aggro, the glance rule); a hit sends an arrow (effect 24) that
//!   carries the reduced damage and flies `distance * 1400 / 3000` ticks (at least 1); the
//!   damage arrives when the effect runs out, as a ranged blow (0x006DCBA0).
//! - **Recovery (job 74).** 7 ticks (the job table); the handler (0x006EB400) enters idle with a
//!   second round, where the battle check starts the next shot. An ordered attack keeps shooting
//!   at its target (the "manual hit target" battle check) and closes in when it moved away.
//!
//! What is modelled: the shot's own damage multiplier (spell line 0x9C on an attacker with flag
//! 0x20), the trueshot set (set 5), the six siege units' tenth, the arrow's sub-spell (unit
//! 0x508/0x505/0x4CD -> a levelled 0x6DE/0x6EA/0x6D2), and the **salvo** (job 71: a spell of line
//! 0x9E or unit 0x4C7 fires extra shots at the figures `0x006DFDD0` gathers around the target,
//! COMBAT-01-16). The dual-wield action 0x2711 is a blow, not a shot: the hand alternation lives in
//! `battle::choose_blow_hand` (COMBAT-01-15).

use crate::battle::out_of_reach;
use crate::buildings::engine_distance;
use crate::combat::{hit_chance_ctx, reduced_damage};
use crate::effects::{kind as fx, EffectAt};
use crate::figure::{figure_flags, Cell, Figure, RANGED_ACTION};
use crate::handlers::{distance_squared, GameEvent, IdleExit, SwingContext};
use crate::job::{job_flags, JobId, JobTarget};
use crate::spells::damage::ARROW_SUB_SPELL_UNITS;
use crate::spells::{Delivery, Payload, HAS_SPELLS};
use crate::world::{enter_job_flags, World};

/// HitTargetRange1: the aim, whose end releases the shot.
pub const AIM: JobId = JobId(71);
/// HitTargetRange2: the recovery after the release.
pub const RECOVER: JobId = JobId(74);

/// The six siege units whose shot keeps a tenth of the rolled damage (0x006E0B00's ranged arm).
pub const SHOT_TENTH_UNITS: [u16; 6] = [0x8BC, 0x8BE, 0x8BF, 0x8C4, 0x8C5, 0x8C9];

/// The salvo's spell line (SFSF `kGdSpellLineAbilitySalvo`, 0x006EB130): a shooter with the
/// spell-check flag 0x20 and a lasting spell of this line fires `Params[1] - 1` extra shots.
pub const SALVO_LINE: u16 = 0x9E;
/// The unit that always fires a salvo, one extra shot (0x006EB130).
pub const SALVO_UNIT: u16 = 0x4C7;
/// The salvo's half-angle in degrees (0x006EB130: 0x2D; the same value the Salvo spell carries).
pub const SALVO_UNIT_ANGLE_DEG: u32 = 0x2D;
/// The engine's angle conversion divisor: the half-angle is `degrees * 0x10000 / 0x2D` in the
/// 0x80000-per-circle unit of `facing_angle` (0x006DFE2C, the `0xB60B60B7` reciprocal of 0x2D).
const SALVO_ANGLE_DIVISOR: u32 = 0x2D;

/// The engine's integer direction angle from `from` to `to` (0x00699F00): a full circle is
/// 0x80000, east is 0, and the angle falls as the y coordinate rises. `(0, 0)` returns 0.
pub fn facing_angle(from: Cell, to: Cell) -> u32 {
    let dx = i64::from(to.x) - i64::from(from.x);
    let dy = i64::from(to.y) - i64::from(from.y);
    let ax = dx.unsigned_abs() as u32;
    let ay = dy.unsigned_abs() as u32;
    if ax == 0 && ay == 0 {
        return 0;
    }
    let a = if dx < 0 {
        if dy < 0 {
            if ay < ax {
                0x40000 - (ay * 0x10000) / ax
            } else {
                (ax * 0x10000) / ay + 0x20000
            }
        } else if ay < ax {
            (ay * 0x10000) / ax + 0x40000
        } else {
            0x60000 - (ax * 0x10000) / ay
        }
    } else if dy < 0 {
        if ay < ax {
            (ay * 0x10000) / ax
        } else {
            0x20000 - (ax * 0x10000) / ay
        }
    } else if ay < ax {
        0x80000 - (ay * 0x10000) / ax
    } else {
        (ax * 0x10000) / ay + 0x60000
    };
    if a >= 0x80000 {
        a - 0x80000
    } else {
        a
    }
}

/// The engine's salvo angle test (0x006DFDD0, 0x006E0008..0x006E001C): with `base` the shooter's
/// angle to its target, `lo = base - half`, `hi = base + half` (both mod 0x80000), a candidate at
/// `cand` passes when `hi > lo` and `lo <= cand <= hi`, or (the wrapped case `hi <= lo`) when
/// `hi <= cand <= lo`. **As assembled the wrapped branch selects the complement of the cone**
/// (it excludes a target direction within `half` of angle 0); ours reproduces the engine exactly.
pub fn in_salvo_cone(base: u32, cand: u32, half: u32) -> bool {
    const N: u32 = 0x80000;
    let mut hi = base + half;
    if hi >= N {
        hi -= N;
    }
    let lo = if base > half {
        base - half
    } else {
        base + N - half
    };
    if hi <= lo {
        cand <= lo && cand >= hi
    } else {
        cand >= lo && cand <= hi
    }
}

// An arrow flies `distance * 1400 / 3000` ticks (0x006E0B00, COMBAT-01-09) and a manual attack from
// at least two engine distance uses the shot (0x006E2A50): the `combat.missile_flight_numerator`,
// `combat.missile_flight_denominator` and `combat.shoot_from` rules.

/// Which hand a weapon row of the unit tooltip belongs to (COMBAT-01-13).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hand {
    /// The only weapon: no label.
    Only,
    /// Slot 1 of a figure that carries two weapons (text 0x12C1).
    Right,
    /// Slot 3 of a figure that carries two weapons (text 0x12C0).
    Left,
}

/// One weapon row of the unit tooltip: "Damage min-max every s, Range r". The damage is the
/// combat number against an armour-0 target ([`World::weapon_rows`]), not the raw block.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct WeaponRow {
    pub hand: Hand,
    pub min_damage: u16,
    pub max_damage: u16,
    pub min_range: u16,
    pub max_range: u16,
    /// The whole ticks of one cycle (a tenth of a second each).
    pub cycle_ticks: u32,
}

/// How many ticks an arrow from `from` to `to` flies.
pub fn flight_ticks(from: Cell, to: Cell, rules: &crate::rules::Rules) -> u32 {
    let d = u32::from(engine_distance(from, to));
    (d * rules.missile_flight_numerator / rules.missile_flight_denominator.max(1)).max(1)
}

/// Whether `d2` (the squared distance) lies inside a reach `min..=max` (0x0075B550).
pub fn within_reach(d2: u32, min: u32, max: u32) -> bool {
    out_of_reach(d2, min, max) == 0
}

impl World {
    /// The reach of the figure's ranged weapon, when it has the ranged action: the block's
    /// range, each end at least 1 (the engine asserts both are non-zero).
    pub fn ranged_reach(&self, f: &Figure) -> Option<(u32, u32)> {
        if !f.shoots || f.ranged.max_range == 0 || f.ranged.min_range == 0 {
            return None;
        }
        let min = u32::from(f.ranged.min_range);
        let max = u32::from(f.ranged.max_range).max(min);
        Some((min, max))
    }

    /// Whether a shot from `from` at `to` is outside the reach `min..=max`.
    pub(crate) fn out_of_ranged_reach(&self, from: Cell, to: Cell, min: u32, max: u32) -> bool {
        !within_reach(distance_squared(from, to), min, max)
    }

    /// Which action a manual attack order uses against `target` (0x006E2A50, case 125): the shot
    /// when the figure has it and the target is two or more steps away, else the blow.
    pub(crate) fn orders_shot(&self, f: &Figure, target: &Figure) -> bool {
        self.ranged_reach(f).is_some()
            && engine_distance(f.cell, target.cell) >= self.rules.shoot_from
    }

    /// The cycle a blow or an aim takes, in 1/65536 ticks (0x006E2740): the job table's row for
    /// job 40 stretched by the weapon speed, the fight speed and the race's `FightSpeed`.
    pub fn attack_cycle(&self, f: &Figure, weapon_speed: u16) -> u32 {
        let mut cycle = u64::from(self.jobs.row(JobId::HIT_TARGET));
        if weapon_speed != 0 {
            cycle = cycle * 100 / u64::from(weapon_speed);
        }
        // A fight speed of 0 skips the step (0x006E2740).
        cycle = (cycle * 100)
            .checked_div(u64::from(f.stats.fight_speed.max()))
            .unwrap_or(cycle);
        let race = self
            .battle
            .as_ref()
            .and_then(|b| b.race(f.race))
            .map_or(100, |r| u64::from(r.fight_speed));
        // A race row without the column reads as 100 (the data's smallest value is 71).
        let race = if race == 0 { 100 } else { race };
        u32::try_from(cycle * race / 100).unwrap_or(u32::MAX)
    }

    /// The weapon rows the unit tooltip shows (COMBAT-01-13, 0x009D0070): the blow's block
    /// (slot 1) and the second block (slot 3, a bow or a second one-handed weapon). One row,
    /// unlabelled, when only one of them has damage; with both, the right hand first and then
    /// the left.
    ///
    /// The damage a row shows is the **combat number** (`crate::combat::physical_damage` against
    /// an armour-0, race-neutral target), not the raw block: the engine's builder reduces the
    /// block by the attacker's strength and level (`block * strength * 3 * (level+9) / 1000`),
    /// which is COMBAT-01-04 with armour 0. So the number a player reads moves with the same
    /// terms combat uses (strength, level and the block), and raising them changes it.
    pub fn weapon_rows(&self, f: &Figure) -> Vec<WeaponRow> {
        let blocks = [(f.melee, false), (f.ranged, f.shoots)];
        let armed: Vec<(crate::figure::Weapon, bool, usize)> = blocks
            .iter()
            .enumerate()
            .filter(|(_, (w, _))| w.max_damage > 0)
            .map(|(i, (w, shot))| (*w, *shot, i))
            .collect();
        let both = armed.len() == 2;
        let shown = |raw: u16| {
            crate::combat::physical_damage(
                f.stats.strength.max(),
                f.level,
                raw,
                0,
                crate::combat::DamageModifiers {
                    sharpness: 100,
                    blunt: 100,
                    slash: 100,
                },
                false,
            )
        };
        armed
            .into_iter()
            .map(|(w, shot, slot)| {
                // A figure with two one-handed weapons swings 25 % faster; a shot adds the
                // recovery of job 74 (0x007175C0).
                let speed = if f.dual_wields && both {
                    u16::try_from(u32::from(w.speed) * 125 / 100).unwrap_or(u16::MAX)
                } else {
                    w.speed
                };
                let mut cycle = u64::from(self.attack_cycle(f, speed));
                if shot {
                    cycle += u64::from(self.jobs.row(RECOVER));
                }
                WeaponRow {
                    hand: match (both, slot) {
                        (false, _) => Hand::Only,
                        (true, 0) => Hand::Right,
                        (true, _) => Hand::Left,
                    },
                    min_damage: shown(w.min_damage),
                    max_damage: shown(w.max_damage),
                    min_range: w.min_range,
                    max_range: w.max_range,
                    cycle_ticks: u32::try_from(cycle >> 16).unwrap_or(u32::MAX).max(1),
                }
            })
            .collect()
    }

    /// Start the aim at `target` (job 71): the action becomes the shot, the cycle is loaded
    /// with the step carry added, and the figure faces its target.
    pub fn begin_ranged(&mut self, index: u16, target: u16) {
        let Some(f) = self.figure(index) else { return };
        let cycle = self.attack_cycle(f, f.ranged.speed);
        let there = self.figure(target).map(|t| t.cell);
        let Some(f) = self.figure_mut(index) else {
            return;
        };
        f.job.id = AIM;
        f.job.target = JobTarget {
            kind: 1,
            index: target,
            x: 0,
            y: 0,
        };
        f.job.walking_mode = 0;
        f.job.action_type = RANGED_ACTION;
        f.job.action_sub = 1;
        enter_job_flags(f, AIM);
        f.path_code = crate::direction::PathCode::default();
        if let Some(cell) = there {
            if let Some(d) = crate::handlers::direction_toward(f.cell, cell) {
                f.direction = d;
            }
        }
        // The cycle adds the carry the figure arrived with (0x006E2740).
        let total = cycle.saturating_add(u32::from(f.countdown_carry));
        let whole = u16::try_from(total >> 16).unwrap_or(u16::MAX).max(1);
        f.countdown = whole;
        f.anim_length = whole;
        f.countdown_carry = (total & 0xFFFF) as u16;
        f.anim_carry = (cycle & 0xFFFF) as u16;
        f.flags &= !figure_flags::REDO;
        // The aim's entry goes through the same reload as a blow's (0x006E2740 with 1).
        self.mark_blow(index);
    }

    /// Run after an enemy within the reach of the figure's ranged weapon (job 39 with the shot's
    /// range; the AI hands it out when the pick is out of reach).
    pub fn begin_auto_hunt_ranged(&mut self, index: u16, target: u16, cell: Cell) {
        self.begin_auto_hunt(index, target, cell);
        self.set_ranged_range(index);
    }

    /// The walk toward a target is aimed at the reach of the shot, and the shot is the action.
    pub(crate) fn set_ranged_range(&mut self, index: u16) {
        let Some((min, max)) = self.figure(index).and_then(|f| self.ranged_reach(f)) else {
            return;
        };
        if let Some(f) = self.figure_mut(index) {
            f.range_min = u8::try_from(min).unwrap_or(u8::MAX);
            f.range_max = u8::try_from(max).unwrap_or(u8::MAX);
            f.job.action_type = RANGED_ACTION;
            f.job.action_sub = 1;
        }
    }

    /// Whether `f`, on an attack walk with its current action, is in reach of `target` and may
    /// stop: the blow needs the adjacent cell, the shot the weapon's reach.
    pub(crate) fn attack_in_reach(&self, f: &Figure, target: &Figure) -> bool {
        if f.job.action_type == RANGED_ACTION {
            if let Some((min, max)) = self.ranged_reach(f) {
                return within_reach(distance_squared(f.cell, target.cell), min, max);
            }
        }
        crate::battle::in_blow_reach(f, distance_squared(f.cell, target.cell))
    }

    /// Job 71 at the end of the aim (0x006EB130): the shot is released and the recovery begins.
    pub(crate) fn aim_done(&mut self, index: u16) {
        let Some(f) = self.figure(index).cloned() else {
            return;
        };
        if f.countdown != 0 {
            // The AI started the aim in this very pass; the handler waits for the cycle.
            return;
        }
        let live = (f.job.target.kind == 1)
            .then(|| self.figure(f.job.target.index).cloned())
            .flatten()
            .filter(|t| {
                !t.is_free() && !t.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
            });
        if live.is_none() {
            self.set_idle(index, IdleExit::Finished);
            return;
        }
        self.release_shot(index, f.job.target.index);
        let dwell = self.jobs.dwell(RECOVER);
        if let Some(f) = self.figure_mut(index) {
            f.job.id = RECOVER;
            enter_job_flags(f, RECOVER);
            f.countdown = dwell;
            f.anim_length = dwell;
        }
    }

    /// Job 74 at the end of the recovery (0x006EB400): idle with a second round, so the battle
    /// check starts the next shot. An ordered attack goes on at once: the shot again when the
    /// target is still in reach, else the walk after it.
    pub(crate) fn recover_done(&mut self, index: u16) {
        let Some(f) = self.figure(index).cloned() else {
            return;
        };
        if f.countdown != 0 {
            return;
        }
        let manual = f.job.flags & job_flags::MANUAL_HIT_TARGET != 0;
        let live = (f.job.target.kind == 1)
            .then(|| self.figure(f.job.target.index).cloned())
            .flatten()
            .is_some_and(|t| {
                !t.is_free() && !t.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
            });
        if manual && live {
            self.engage_manual(index);
            return;
        }
        self.set_idle(index, IdleExit::Finished);
        if let Some(me) = self.figure_mut(index) {
            me.flags |= figure_flags::REDO;
        }
    }

    /// An ordered attack goes on against its target (the manual-hit-target mode of the battle
    /// check, 0x0075AECF): the action is chosen again by the distance, as the order chose it
    /// (0x006E2A50): the shot from two steps away or more, in reach at once or after a walk of the
    /// shot's reach; the blow from beside the target.
    pub(crate) fn engage_manual(&mut self, index: u16) {
        let Some(f) = self.figure(index).cloned() else {
            return;
        };
        let at = f.job.target.index;
        let Some(t) = self.figure(at).cloned() else {
            return;
        };
        let manual = f.job.flags & job_flags::MANUAL_HIT_TARGET;
        if self.orders_shot(&f, &t) {
            let mut aiming = f.clone();
            aiming.job.action_type = RANGED_ACTION;
            if self.attack_in_reach(&aiming, &t) {
                self.begin_ranged(index, at);
            } else {
                self.start_hunt(index, t.cell);
                self.set_ranged_range(index);
                if let Some(me) = self.figure_mut(index) {
                    me.job.target = f.job.target;
                }
            }
        } else if crate::battle::in_blow_reach(&f, distance_squared(f.cell, t.cell)) {
            self.begin_auto_attack(index, at);
            self.handlers.fresh_attack.insert(index);
        } else {
            self.start_hunt(index, t.cell);
            if let Some(me) = self.figure_mut(index) {
                me.job.target = f.job.target;
            }
        }
        if let Some(me) = self.figure_mut(index) {
            me.job.flags |= manual;
        }
    }

    /// The release (0x006EB130): the shot at the aim's target, then the shooter's **salvo** - the
    /// extra `OnHit` calls at the figures the gather around the target picks (0x006DFDD0). The
    /// salvo's shots are `OnHit` calls, not further job-71 cycles, so they do not volley again.
    fn release_shot(&mut self, index: u16, target_index: u16) {
        let (Some(shooter), Some(target)) = (
            self.figure(index).cloned(),
            self.figure(target_index).cloned(),
        ) else {
            return;
        };
        self.fire_shot(index, target_index, &shooter, &target);
        let Some((count, angle_deg)) = self.salvo_spec(index) else {
            return;
        };
        for cand in self.salvo_targets(index, target_index, count, angle_deg) {
            let (Some(s), Some(t)) = (self.figure(index).cloned(), self.figure(cand).cloned())
            else {
                continue;
            };
            self.fire_shot(index, cand, &s, &t);
        }
    }

    /// The salvo's rule for `index` (0x006EB130): `(extra targets, half-angle in degrees)`. Unit
    /// 0x4C7 always fires one extra shot into a 45 degree half-angle; a shooter with the
    /// spell-check flag 0x20 and a lasting spell of line 0x9E (AbilitySalvo) uses that spell's
    /// `Params[1] - 1` extra targets and `Params[2]` degrees.
    fn salvo_spec(&self, index: u16) -> Option<(u16, u32)> {
        let f = self.figure(index)?;
        if f.unit_id == SALVO_UNIT {
            return Some((1, SALVO_UNIT_ANGLE_DEG));
        }
        if !f.has_flag(HAS_SPELLS) {
            return None;
        }
        let (_, spell) = self.slot_of_line(index, SALVO_LINE)?;
        let count = self.param_of(spell, 1);
        if count <= 1 {
            return None;
        }
        Some(((count - 1) as u16, self.param_of(spell, 2)))
    }

    /// The figures the salvo gathers (0x006DFDD0): an enemy of the shooter (`0x006FE7B9`),
    /// alive (not `owner == 0xFFFF`, `flags & 0xA == 0`), not the original target, at an engine
    /// distance inside the shot's own reach band (the spatial query's radius is `max_range`, the
    /// explicit test drops below `min_range`), and past the angle test, at most `count` of them.
    ///
    /// The engine walks the area iterator (0x007195D0 / 0x00718F50 -> 0x00719230/0x00719340: the
    /// query box in 8x8-cell blocks, block row outermost, a block's figures in its list's order);
    /// ours sorts the gathered figures by `(cell.y >> 3, cell.x >> 3, id)`, the id breaking a
    /// same-block tie (the engine keeps that block list's insertion order there).
    fn salvo_targets(&self, index: u16, target: u16, count: u16, angle_deg: u32) -> Vec<u16> {
        if count == 0 {
            return Vec::new();
        }
        let Some(shooter) = self.figure(index) else {
            return Vec::new();
        };
        let Some(t) = self.figure(target) else {
            return Vec::new();
        };
        let Some((min_rng, max_rng)) = self.ranged_reach(shooter) else {
            return Vec::new();
        };
        let half = (u64::from(angle_deg) * 0x1_0000 / u64::from(SALVO_ANGLE_DIVISOR)) as u32;
        let base = facing_angle(shooter.cell, t.cell);
        let mut out: Vec<(u32, u32, u16)> = Vec::new();
        for (id, cand) in self.figures() {
            if id == target {
                continue;
            }
            let d = u32::from(engine_distance(shooter.cell, cand.cell));
            if d < min_rng || d > max_rng {
                continue;
            }
            if cand.is_free() || cand.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY) {
                continue;
            }
            if !self.enemies(shooter, cand) {
                continue;
            }
            if !in_salvo_cone(base, facing_angle(shooter.cell, cand.cell), half) {
                continue;
            }
            // The area iterator's order (0x007195D0 / 0x00718F50: 8x8-cell blocks, block row
            // outermost; the id breaks a same-block tie), so the count keeps the figures the
            // engine would visit first.
            out.push((u32::from(cand.cell.y >> 3), u32::from(cand.cell.x >> 3), id));
        }
        out.sort_unstable();
        out.truncate(usize::from(count));
        out.into_iter().map(|(_, _, id)| id).collect()
    }

    /// The release (0x006E0B00 with action 0x2712): the hit roll and the damage roll of the
    /// ranged block. The arrow's record is made before the hit roll, so a miss still shows it
    /// flying (damage 0); a hit carries the reduced damage and the shooter's sub-spell.
    fn fire_shot(&mut self, index: u16, target_index: u16, shooter: &Figure, target: &Figure) {
        // The counterattack set's word stands before the hit roll here too (0x006E0B00). A turned
        // shot still flies at its target; only the bow's enchants fall on the shooter.
        let turned = self.counterattack_word(target);
        let chance = hit_chance_ctx(shooter, target, self.hit_context(index));
        let ctx = SwingContext {
            attacker: index,
            target: target_index,
            chance,
            min_damage: shooter.ranged.min_damage,
            max_damage: shooter.ranged.max_damage,
        };
        let roll = self.handlers.rolls.swing(&mut self.rng, &ctx);
        self.handlers
            .script
            .note_roll(self.handlers.rolls.last_hit_roll());
        let answer = self.handlers.script.attack(
            index,
            target_index,
            crate::script_events::BLOW_RANGED,
            chance,
            roll.raw,
            roll.hit,
        );
        let roll = crate::handlers::SwingRoll {
            raw: answer.amount.unwrap_or(roll.raw),
            hit: answer.hit.unwrap_or(roll.hit),
        };
        let mut damage = 0;
        if roll.hit {
            // The bow's sharpness and the target race's blunt/slash sensitivities (0x00717070;
            // COMBAT-01-04, RACE-01-02) and the difficulty-2 owner-0 bonus (RACE-01-18).
            let modifiers = self.damage_modifiers(shooter, target.race, true);
            let monster_bonus = self.monster_damage_bonus(shooter);
            damage = reduced_damage(shooter, target, roll.raw, modifiers, monster_bonus);
            // The shot stops a cast when it is released, not when the arrow lands: the engine's
            // roll stands in the hit routine, before it splits into blow and shot (0x6E10BE;
            // FIG-JOB-31).
            if damage > 0 {
                self.break_cast(index, target_index);
            }
            // The attacker's on-hit phase, the shot's arm: the line-0x9C multiplier and nothing
            // of the melee-only abilities or Critical Hits (`spells::damage::on_hit_phase`).
            if damage > 0 {
                damage = self.on_hit_phase(index, target_index, damage, false);
            }
            // The trueshot set (0x006E0B00: set 5 quadruples a shot with chance 11 in 101;
            // ITEM-01-7) and the six siege units' tenth (0x006E0B00: unit 0x8BC, 0x8BE, 0x8BF,
            // 0x8C4, 0x8C5 or 0x8C9 keeps a tenth of the rolled shot, `(d*100 mod 0x10000 + 0x32)
            // / 1000`).
            if damage > 0 {
                damage = self.ranged_set_damage(index, damage);
            }
            if damage > 0 && damage < 0x7FFF && SHOT_TENTH_UNITS.contains(&shooter.unit_id) {
                let scaled = ((u32::from(damage) * 100) & 0xFFFF) + 0x32;
                damage = u16::try_from(scaled / 1000).unwrap_or(u16::MAX);
            }
        }
        let flight = flight_ticks(shooter.cell, target.cell, &self.rules);
        self.handlers.shots += 1;
        self.handlers.events.push(GameEvent::Shot {
            shooter: index,
            target: target_index,
            chance,
            hit: roll.hit,
            damage,
            flight,
        });
        // The shot record is created before the hit roll (0x006E0B00: the kind-0x18 record is
        // made with its damage x-data 0x1E at 0, then only the hit path writes the damage), so
        // a miss or a glance still shows the arrow or stone in flight, landing for nothing
        // (COMBAT-01-09 rule 3).
        self.add_visual_effect(
            fx::PROJECTILE,
            0,
            EffectAt::Figure(index),
            EffectAt::Figure(target_index),
            flight,
        );
        if !roll.hit {
            self.report_miss(index, target_index);
        }
        if damage == 0 {
            // A miss or a glance still provokes the target (COMBAT-01-03), and the record just
            // made runs out its flight with damage 0.
            self.provoke(index, target_index, 0);
            if roll.hit {
                self.weapon_enchants(index, target_index, turned);
            }
            return;
        }
        self.handlers.spell_table.deliveries.push(Delivery {
            due: self.tick + u64::from(flight),
            source: index,
            target: target_index,
            at: target.cell,
            spell: 0,
            payload: Payload::Physical(damage),
            direct: true,
            follow_up: None,
            spell_damage: false,
        });
        // The arrow carries the shooter's unit sub-spell (0x006E0B00: 0x508 -> 0x6DE,
        // 0x505 -> 0x6EA, 0x4CD -> 0x6D2, at the shooter's rank through 0x0066DE20). It
        // lands with the arrow, after the physical damage.
        if let Some((_, base)) = ARROW_SUB_SPELL_UNITS
            .iter()
            .find(|(unit, _)| *unit == shooter.unit_id)
        {
            if let Some(spell) = self.best_spell_of_line(*base, shooter.level) {
                self.handlers.spell_table.deliveries.push(Delivery {
                    due: self.tick + u64::from(flight),
                    source: index,
                    target: target_index,
                    at: target.cell,
                    spell: 0,
                    payload: Payload::SubSpell(spell),
                    direct: true,
                    follow_up: None,
                    spell_damage: false,
                });
            }
        }
        // The bow's enchants are rolled at the release, for every shot that hits.
        self.weapon_enchants(index, target_index, turned);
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
    use crate::figure::Weapon;
    use crate::handlers::{RollSource, SwingRoll};
    use crate::job::JobTable;
    use crate::map::MapGrid;
    use crate::rng::GameRng;
    use crate::spells::SpellTarget;
    use crate::world::GridPlanner;

    /// Every shot hits and rolls the weapon's top damage.
    struct TopHit;
    impl RollSource for TopHit {
        fn swing(&mut self, _rng: &mut GameRng, ctx: &SwingContext) -> SwingRoll {
            SwingRoll {
                raw: ctx.max_damage,
                hit: true,
            }
        }
        fn resisted(&mut self, _rng: &mut GameRng, _ctx: &crate::handlers::ResistContext) -> bool {
            false
        }
    }

    fn world() -> World {
        let jobs = JobTable::from_millis(&[
            (JobId::WARRIOR_NOTHING, 500),
            (JobId::HIT_TARGET, 1300),
            (AIM, 700),
            (RECOVER, 700),
            (JobId::MANUAL_WALK_TO_TARGET, 790),
            (JobId::HUNT_TARGET, 790),
        ]);
        let mut w = World::new(MapGrid::flat(64), jobs);
        w.handlers.rolls = Box::new(TopHit);
        w
    }

    fn archer(x: u16, y: u16) -> Figure {
        let mut f = Figure {
            owner: 1,
            race: 1,
            level: 1,
            cell: Cell::new(x, y),
            shoots: true,
            ranged: Weapon {
                min_damage: 5,
                max_damage: 10,
                min_range: 2,
                max_range: 10,
                speed: 100,
                kind: 16,
                material: 1,
            },
            ..Figure::default()
        };
        f.stats.life.base = 100;
        f.stats.stamina.base = 25;
        f.stats.walk_speed.base = 100;
        f.stats.strength.base = 25;
        f.stats.dexterity.base = 25;
        f.stats.agility.base = 25;
        f.job.id = JobId::WARRIOR_NOTHING;
        f.job.flags = job_flags::CHECK_BATTLE;
        f
    }

    /// Every roll misses, or hits for nothing.
    struct Fixed(bool);
    impl RollSource for Fixed {
        fn swing(&mut self, _rng: &mut GameRng, _ctx: &SwingContext) -> SwingRoll {
            SwingRoll {
                raw: 0,
                hit: self.0,
            }
        }
        fn resisted(&mut self, _rng: &mut GameRng, _ctx: &crate::handlers::ResistContext) -> bool {
            false
        }
    }

    #[test]
    fn a_missed_shot_tells_its_target_at_the_release_and_a_glance_does_not() {
        use crate::handlers::GameEvent;
        for hit in [false, true] {
            let mut w = world();
            w.handlers.rolls = Box::new(Fixed(hit));
            let (shooter, target) = (archer(5, 5), beast(9, 5));
            w.insert(1, shooter.clone());
            w.insert(2, target.clone());
            w.fire_shot(1, 2, &shooter, &target);
            let told = w.handlers.events.contains(&GameEvent::FigureHurt {
                attacker: 1,
                figure: 2,
                damage: 0,
                lasting: false,
            });
            assert_eq!(told, !hit);
        }
    }

    /// A shot that lands posts one hurt event for its target and none for its shooter: the
    /// Riposte block of 0x006E0B00 is the melee arm's and the shot path has no riposte call
    /// (parity210).
    #[test]
    fn a_shot_that_lands_reports_only_its_target() {
        use crate::handlers::GameEvent;
        use crate::world::GridPlanner;
        let mut w = world();
        let (shooter, target) = (archer(5, 5), beast(9, 5));
        let flight = flight_ticks(shooter.cell, target.cell, &w.rules);
        w.insert(1, shooter);
        w.insert(2, target);
        w.release_shot(1, 2);
        let mut planner = GridPlanner;
        // The arrow lands `flight + 1` ticks after the release.
        for _ in 0..flight + 2 {
            w.step(&mut planner);
        }
        let hits: Vec<GameEvent> = w
            .take_events()
            .into_iter()
            .filter(|e| matches!(e, GameEvent::FigureHurt { .. }))
            .collect();
        assert_eq!(hits.len(), 1, "one hurt event for the landed shot");
        let GameEvent::FigureHurt {
            attacker,
            figure,
            damage,
            lasting,
        } = &hits[0]
        else {
            panic!("the filtered event is a FigureHurt")
        };
        assert_eq!((*attacker, *figure, *lasting), (1, 2, false));
        assert!(*damage > 0);
        assert!(
            !hits
                .iter()
                .any(|e| matches!(e, GameEvent::FigureHurt { figure: 1, .. })),
            "the shooter takes no riposte from a shot"
        );
    }

    #[test]
    fn a_figure_with_two_weapons_shows_a_row_for_each_hand() {
        let w = world();
        // A bow alone is one unlabelled row: the cycle 13 ticks and the recovery 7 (0x007175C0).
        let rows = w.weapon_rows(&archer(5, 5));
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].hand, Hand::Only);
        assert_eq!((rows[0].min_range, rows[0].max_range), (2, 10));
        assert_eq!(rows[0].cycle_ticks, 20);
        // With a blow in slot 1 as well: the right hand is the blow (13 ticks), the left the bow.
        let mut f = archer(5, 5);
        f.melee = Weapon {
            min_damage: 2,
            max_damage: 3,
            min_range: 1,
            max_range: 1,
            speed: 100,
            kind: 2,
            material: 1,
        };
        let rows = w.weapon_rows(&f);
        assert_eq!(rows.len(), 2);
        assert_eq!((rows[0].hand, rows[0].cycle_ticks), (Hand::Right, 13));
        assert_eq!((rows[1].hand, rows[1].cycle_ticks), (Hand::Left, 20));
        // Two one-handed weapons swing 25 % faster: 13 * 100 / 125 = 10.4 ticks.
        f.shoots = false;
        f.dual_wields = true;
        let rows = w.weapon_rows(&f);
        assert_eq!(
            rows.iter().map(|r| r.cycle_ticks).collect::<Vec<_>>(),
            [10, 10]
        );
    }

    #[test]
    fn the_tooltip_damage_is_the_combat_number() {
        let w = world();
        // The archer's bow 5..10 with strength 25 at level 1: the engine's builder reduces it by
        // strength * 3 * (level + 9) / 1000 (COMBAT-01-04 with armour 0): 5 -> 3.75 -> 4,
        // 10 -> 7.5 -> 8. The raw block would read 5..10.
        let rows = w.weapon_rows(&archer(5, 5));
        assert_eq!((rows[0].min_damage, rows[0].max_damage), (4, 8));
        // Raising the strength moves the shown number by the same formula combat uses.
        let mut strong = archer(5, 5);
        strong.stats.strength.base = 30; // P 750 -> 900, K 7500 -> 9000
        let rows = w.weapon_rows(&strong);
        assert_eq!((rows[0].min_damage, rows[0].max_damage), (5, 9));
        // Raising the level moves it too ((level + 9)).
        let mut veteran = archer(5, 5);
        veteran.level = 10; // P 750 -> 1425
        let rows = w.weapon_rows(&veteran);
        assert_eq!((rows[0].min_damage, rows[0].max_damage), (7, 14));
        // It is the same function combat reduces with.
        assert_eq!(
            crate::combat::physical_damage(
                25,
                1,
                10,
                0,
                crate::combat::DamageModifiers {
                    sharpness: 100,
                    blunt: 100,
                    slash: 100,
                },
                false,
            ),
            8
        );
    }

    fn beast(x: u16, y: u16) -> Figure {
        let mut f = Figure {
            owner: 0,
            race: 2,
            level: 1,
            cell: Cell::new(x, y),
            ..Figure::default()
        };
        f.stats.life.base = 1000;
        f.stats.agility.base = 25;
        f.job.id = JobId::WARRIOR_NOTHING;
        f
    }

    /// FIG-JOB-31: a shot stops the target's cast at its release, while the arrow still flies.
    #[test]
    fn a_shot_stops_a_cast_when_it_is_released() {
        let mut w = world();
        let mut a = archer(5, 5);
        a.level = 30; // 29 above the target: 100 percent
        a.job.action_type = RANGED_ACTION;
        w.insert(1, a);
        let mut b = beast(9, 5);
        b.job.id = JobId::CAST;
        b.job.action_type = 18;
        b.job.action_sub = 14;
        w.insert(2, b);
        w.release_shot(1, 2);
        assert_eq!(w.handlers.cast_breaks.stopped, 1);
        assert_eq!(w.figure(2).unwrap().job.id, JobId::WARRIOR_NOTHING);
        assert_eq!(
            w.figure(2).unwrap().stats.life.used,
            0,
            "the arrow is still flying"
        );
    }

    #[test]
    fn the_reach_is_the_squared_band_of_the_weapon() {
        // A bow of range 2..13: nothing beside it, everything from two steps to 13 and a bit.
        assert!(!within_reach(1, 2, 13));
        assert!(!within_reach(2, 2, 13));
        assert!(within_reach(3, 2, 13));
        assert!(within_reach(4, 2, 13));
        assert!(within_reach(170, 2, 13));
        assert!(!within_reach(171, 2, 13));
        // A blow: the cell itself and its eight neighbours.
        assert!(within_reach(2, 1, 1) && !within_reach(3, 1, 1));
    }

    #[test]
    fn an_arrow_flies_distance_times_1400_over_3000_ticks() {
        let at = Cell::new(10, 10);
        assert_eq!(
            flight_ticks(at, Cell::new(10, 11), &crate::rules::Rules::default()),
            1,
            "at least one tick"
        );
        assert_eq!(
            flight_ticks(at, Cell::new(10, 20), &crate::rules::Rules::default()),
            4,
            "10 * 1400 / 3000"
        );
        assert_eq!(
            flight_ticks(at, Cell::new(18, 18), &crate::rules::Rules::default()),
            5,
            "8 + 8 * 13 / 32 = 11 steps"
        );
        assert_eq!(
            flight_ticks(at, Cell::new(10, 40), &crate::rules::Rules::default()),
            14
        );
    }

    #[test]
    fn an_order_to_attack_from_afar_shoots_from_the_edge_of_the_reach() {
        let mut w = world();
        w.insert(1, archer(10, 10));
        w.insert(2, beast(10, 22));
        w.order_attack(1, 2);
        let mut planner = GridPlanner;
        let mut shot_at = None;
        let mut aim_from = None;
        for _ in 0..80 {
            w.step(&mut planner);
            let f = w.figure(1).unwrap();
            if f.job.id == AIM && aim_from.is_none() {
                aim_from = Some((w.tick, f.cell, f.countdown));
            }
            for e in w.take_events() {
                if let GameEvent::Shot {
                    hit,
                    damage,
                    flight,
                    ..
                } = e
                {
                    shot_at = Some((w.tick, hit, damage, flight));
                }
            }
            if shot_at.is_some() {
                break;
            }
        }
        let (aim_tick, cell, countdown) = aim_from.expect("the archer aims");
        // It stopped at the reach: 10 steps from the beast at (10, 22).
        assert_eq!(cell.y, 12, "d = 10 is inside 2..10");
        // The aim is the 13-tick cycle at weapon speed 100.
        assert_eq!(countdown, 13);
        let (tick, hit, damage, flight) = shot_at.expect("a shot is released");
        assert_eq!(tick, aim_tick + 13, "released when the aim cycle ends");
        assert!(hit);
        assert!(damage > 0);
        assert_eq!(flight, 4);
        // Recovery: 7 ticks of job 74, then the ordered attack aims again.
        assert_eq!(w.figure(1).unwrap().job.id, RECOVER);
        for _ in 0..7 {
            w.step(&mut planner);
        }
        assert_eq!(w.figure(1).unwrap().job.id, AIM, "the order goes on");
        // The arrow landed `flight + 1` ticks after the release (the effects stage runs when the
        // effect's time is behind the tick): the beast's life word rose by the reduced damage.
        assert_eq!(w.figure(2).unwrap().stats.life.used, damage);
    }

    #[test]
    fn an_ordered_archer_chases_a_target_that_leaves_the_range() {
        // Before 5527d994e the first shot was released at tick 14 and the next shot at the new
        // position came at tick 94 from (10, 25), inside the bow's 2..10 reach.
        let mut w = world();
        w.insert(1, archer(10, 10));
        w.insert(2, beast(10, 18));
        w.order_attack(1, 2);
        let mut planner = GridPlanner;
        let mut first_shot = None;
        for _ in 0..80 {
            w.step(&mut planner);
            for e in w.take_events() {
                if let GameEvent::Shot { shooter: 1, .. } = e {
                    if first_shot.is_none() {
                        first_shot = Some(w.tick);
                    }
                }
            }
            if first_shot.is_some() {
                break;
            }
        }
        let first = first_shot.expect("the first shot is released");
        assert!(first <= 14, "no later first shot: {first}");
        // The target leaves the bow's 2..10 range while the archer recovers.
        w.figure_mut(2).unwrap().cell = Cell::new(10, 35);
        let mut chased = false;
        let mut second = None;
        let mut idle_while_alive = false;
        for _ in 0..500 {
            w.step(&mut planner);
            let f = w.figure(1).unwrap().clone();
            if f.job.id == JobId::HUNT_TARGET {
                chased = true;
            }
            if f.job.id == JobId::WARRIOR_NOTHING {
                idle_while_alive = true;
            }
            for e in w.take_events() {
                if let GameEvent::Shot { shooter: 1, .. } = e {
                    second = Some((w.tick, f.job.id, f.cell));
                }
            }
            if second.is_some() {
                break;
            }
        }
        assert!(chased, "the archer chases the target that left its range");
        let (second_tick, job, cell) = second.expect("it shoots again once back in range");
        assert!(
            second_tick <= 94,
            "no later second shot than tick 94 before the fix: {second_tick}"
        );
        assert!(second_tick > first);
        assert_eq!(job, RECOVER);
        assert!(
            crate::ranged::within_reach(distance_squared(cell, Cell::new(10, 35)), 2, 10),
            "it shot from within the bow's reach of the new cell; at {cell:?}"
        );
        assert!(
            !idle_while_alive,
            "it never stands idle while the target lives"
        );
    }

    /// Every shot misses.
    struct AlwaysMiss;
    impl RollSource for AlwaysMiss {
        fn swing(&mut self, _rng: &mut GameRng, ctx: &SwingContext) -> SwingRoll {
            SwingRoll {
                raw: ctx.min_damage,
                hit: false,
            }
        }
        fn resisted(&mut self, _rng: &mut GameRng, _ctx: &crate::handlers::ResistContext) -> bool {
            false
        }
    }

    #[test]
    fn a_missed_shot_still_makes_the_arrow_record_and_deals_nothing() {
        let mut w = world();
        w.handlers.rolls = Box::new(AlwaysMiss);
        w.insert(1, archer(10, 10));
        w.insert(2, beast(10, 22));
        w.order_attack(1, 2);
        let mut planner = GridPlanner;
        let mut fired = None;
        for _ in 0..80 {
            w.step(&mut planner);
            for e in w.take_events() {
                if let GameEvent::Shot {
                    hit,
                    damage,
                    flight,
                    ..
                } = e
                {
                    fired = Some((hit, damage, flight));
                }
            }
            if fired.is_some() {
                break;
            }
        }
        let (hit, damage, flight) = fired.expect("a shot is released");
        assert!(!hit, "this shooter never hits");
        assert_eq!(damage, 0);
        // 0x006E0B00 makes the kind-0x18 record before the hit roll, so the miss still flies.
        let record = w
            .visual_effects
            .iter()
            .find_map(|(_, r)| (r.kind == fx::PROJECTILE && r.spell == 0).then_some(*r))
            .expect("the arrow record is made before the hit roll");
        assert_eq!(record.source, EffectAt::Figure(1));
        assert_eq!(record.target, EffectAt::Figure(2));
        assert_eq!(record.length, flight);
        // It lands for nothing: no damage is delivered and the target's life is untouched.
        for _ in 0..flight + 4 {
            w.step(&mut planner);
        }
        assert_eq!(w.figure(2).unwrap().stats.life.used, 0);
    }

    fn feud() -> crate::battle::BattleRules {
        let row = |faction| crate::battle::RaceBattle {
            faction,
            vis_day: 20,
            vis_night: 8,
            hear_range: 3,
            aggro_range: 50,
            ..crate::battle::RaceBattle::default()
        };
        crate::battle::BattleRules::from_rows(
            &[(1, row(1)), (2, row(2))],
            &[((1, 2), -100), ((2, 1), -100), ((1, 1), 100), ((2, 2), 100)],
        )
    }

    /// A monster archer that has been provoked by figure 2. It carries a blade beside its bow:
    /// only a figure with a melee weapon has the blow among its action slots (0x006FF9F5).
    fn monster_archer() -> Figure {
        let mut bow = archer(10, 10);
        bow.melee = Weapon {
            min_damage: 1,
            max_damage: 2,
            ..Weapon::default()
        };
        bow.owner = 0;
        bow.race = 2;
        bow.destination = Cell::new(10, 10);
        crate::combat::record_attack(&mut bow, 1, 2, 10, &crate::rules::Rules::default());
        bow
    }

    fn player_at(x: u16, y: u16) -> Figure {
        let mut f = beast(x, y);
        f.race = 1;
        f.owner = 1;
        f
    }

    #[test]
    fn the_battle_check_shoots_in_the_band_and_strikes_beside_it() {
        use crate::battle::AttackKind;
        let mut w = world();
        w.set_battle_rules(feud());
        w.insert(1, monster_archer());
        w.insert(2, player_at(10, 16));
        assert_eq!(w.battle_pick_action(1), Some((2, AttackKind::Ranged)));
        // Beside it the blow is cheaper: the shot's reach starts at two.
        w.insert(2, player_at(11, 10));
        assert_eq!(w.battle_pick_action(1), Some((2, AttackKind::Melee)));
        // Far away, the shot is scored against its own reach and still beats the blow.
        w.insert(2, player_at(10, 22));
        assert_eq!(w.battle_pick_action(1), Some((2, AttackKind::Ranged)));
    }

    #[test]
    fn a_monster_archer_aims_in_range_and_walks_up_when_not() {
        let mut w = world();
        w.set_battle_rules(feud());
        w.insert(1, monster_archer());
        w.insert(2, player_at(10, 17));
        assert_eq!(w.battle_check(1), crate::battle::BattleOutcome::Attack(2));
        let f = w.figure(1).unwrap();
        assert_eq!(f.job.id, AIM);
        assert_eq!(f.job.action_type, RANGED_ACTION);
        assert_eq!(f.countdown, 13, "J40 * 100 / 100 at the neutral race");
        // Out of the band: the monster hunts, with the shot's range as its goal set.
        let mut w = world();
        w.set_battle_rules(feud());
        w.insert(1, monster_archer());
        w.insert(2, player_at(10, 25));
        // The may-move word is the engine's kinds 9..=12 (0x0075BB20), so the archer that walks up
        // is a kind-11 warrior; a kind-0 creature stands down (COMBAT-01-40).
        w.figure_mut(1).unwrap().job.task = 11;
        assert_eq!(w.battle_check(1), crate::battle::BattleOutcome::Hunt(2));
        let f = w.figure(1).unwrap();
        assert_eq!(f.job.id, JobId::HUNT_TARGET);
        assert_eq!((f.range_min, f.range_max), (2, 10));
        // And it shoots as soon as it is in reach.
        let mut planner = GridPlanner;
        for _ in 0..200 {
            w.step(&mut planner);
            if w.figure(1).unwrap().job.id == AIM {
                break;
            }
        }
        let f = w.figure(1).unwrap();
        assert_eq!(f.job.id, AIM);
        assert!(
            f.cell.y >= 15,
            "it stopped at the edge of its reach, at {:?}",
            f.cell
        );
    }

    #[test]
    fn an_order_against_a_neighbour_uses_the_blow() {
        let mut w = world();
        w.insert(1, archer(10, 10));
        w.insert(2, beast(11, 11));
        w.order_attack(1, 2);
        let mut planner = GridPlanner;
        for _ in 0..4 {
            w.step(&mut planner);
        }
        let f = w.figure(1).unwrap();
        assert_ne!(f.job.action_type, RANGED_ACTION);
        assert_eq!(f.job.id, JobId::HIT_TARGET);
    }

    /// Release one shot from figure 1 at figure 2 without running the whole cycle.
    fn release_once(w: &mut World) {
        w.begin_ranged(1, 2);
        w.figure_mut(1).unwrap().countdown = 0;
        w.aim_done(1);
    }

    #[test]
    fn a_throwers_arrow_carries_its_sub_spell() {
        let mut w = world();
        // The level table's AbilityMax (0x0066DE20): level 5 reaches rank 5.
        let mut table = crate::experience::XpCatalog::default();
        table.insert_ability_max(5, 5);
        w.xp.catalog = Some(std::sync::Arc::new(table));
        let row = |id: u16, req: u8| crate::spells::SpellRow {
            id,
            line: 0x50,
            requirements: [[0, 0, req], [0; 3], [0; 3]],
            ..crate::spells::SpellRow::default()
        };
        w.handlers.spells.insert_row(row(0x6DE, 1));
        w.handlers.spells.insert_row(row(0x6E0, 5));
        let mut f = archer(10, 10);
        f.unit_id = 0x508;
        f.level = 5;
        w.insert(1, f);
        w.insert(2, beast(10, 20));
        release_once(&mut w);
        let subs: Vec<u16> = w
            .handlers
            .spell_table
            .deliveries
            .iter()
            .filter_map(|d| match d.payload {
                Payload::SubSpell(s) => Some(s),
                Payload::Physical(_) => None,
            })
            .collect();
        // The shooter's level 5 picks the family's level-5 row, not the base 0x6DE (0x0066DE20).
        assert_eq!(subs, vec![0x6E0]);
        // An ordinary archer's arrow carries no sub-spell.
        let mut w = world();
        w.insert(1, archer(10, 10));
        w.insert(2, beast(10, 20));
        release_once(&mut w);
        assert!(w
            .handlers
            .spell_table
            .deliveries
            .iter()
            .all(|d| !matches!(d.payload, Payload::SubSpell(_))));
    }

    /// The shot's damage as the shot event reports it.
    fn shot_damage(w: &mut World) -> u16 {
        w.take_events()
            .into_iter()
            .find_map(|e| match e {
                GameEvent::Shot { damage, .. } => Some(damage),
                _ => None,
            })
            .expect("a shot is released")
    }

    /// The ranged critical set (byte 5) quadruples a landed shot with chance 11 in 101
    /// (`Eng_figure_OnHit` 0x006E0B00: the byte test at 0x006E194E guards the `Random(100)
    /// < 11` draw and the `* 4`; ITEM-01-7). The roll sits before the 0x7FFF gate, which is why
    /// `ranged_set_damage` runs before the siege tenth in `fire_shot`.
    #[test]
    fn the_ranged_critical_set_quadruples_a_shot_once_in_eleven() {
        // A plain archer pins the damage every stream rolls before the set's own draw.
        let mut plain = world();
        plain.insert(1, archer(10, 10));
        plain.insert(2, beast(10, 20));
        release_once(&mut plain);
        let base = shot_damage(&mut plain);
        assert!(base > 0);
        let (mut quadrupled, mut plain_hits) = (0, 0);
        // Streams whose first `Random(100)` lands below 11 (the word scales to 0 for the low
        // values) and streams that land well above it.
        for k in 0..64u16 {
            for (word, crit) in [(k, true), (0x9C40 + k, false)] {
                let mut w = world();
                w.rng = GameRng::from_words(0, 0, word);
                let mut f = archer(10, 10);
                f.set_bonus = crate::items::set_effect::RANGED_CRITICAL;
                w.insert(1, f);
                w.insert(2, beast(10, 20));
                release_once(&mut w);
                let damage = shot_damage(&mut w);
                if crit {
                    assert_eq!(
                        damage,
                        base.wrapping_mul(4),
                        "a set blow is four times the shot"
                    );
                    quadrupled += 1;
                } else {
                    assert_eq!(damage, base, "a plain shot keeps its damage");
                    plain_hits += 1;
                }
            }
        }
        assert_eq!((quadrupled, plain_hits), (64, 64));
    }

    #[test]
    fn the_engine_cone_arithmetic_keeps_and_drops_the_right_candidates() {
        // East is 0, and the angle falls as y rises (0x00699F00).
        assert_eq!(facing_angle(Cell::new(5, 5), Cell::new(15, 5)), 0);
        assert_eq!(facing_angle(Cell::new(5, 5), Cell::new(5, 15)), 0x60000);
        assert_eq!(facing_angle(Cell::new(5, 5), Cell::new(5, 5)), 0);
        // The non-wrapped case, a target due west (base 0x40000) and half 45 degrees: [135, 225].
        assert!(in_salvo_cone(0x40000, 0x40000, 0x10000));
        assert!(in_salvo_cone(0x40000, 0x30000, 0x10000));
        assert!(!in_salvo_cone(0x40000, 0x20000, 0x10000));
        assert!(!in_salvo_cone(0x40000, 0x60000, 0x10000));
        // The wrapped case (a target due east, base 0): as assembled the engine selects the
        // *complement* of the cone - the target's own direction is excluded.
        assert!(!in_salvo_cone(0, 0, 0x10000), "the engine's wrapped branch");
        assert!(in_salvo_cone(0, 0x20000, 0x10000));
        assert!(in_salvo_cone(0, 0x70000, 0x10000));
    }

    #[test]
    fn the_salvo_gathers_enemies_inside_the_engine_cone() {
        let mut w = world();
        w.set_battle_rules(feud());
        let mut shooter = archer(10, 10);
        shooter.unit_id = SALVO_UNIT;
        w.insert(1, shooter);
        // The original target due east (base angle 0).
        w.insert(2, beast(20, 10));
        // North (90 degrees) and southeast (315 degrees) pass the engine's wrapped branch; a
        // figure in the target's own direction (east, 0) does not.
        w.insert(3, beast(10, 5));
        w.insert(4, beast(14, 10));
        w.insert(5, beast(14, 14));
        let mut ids = w.salvo_targets(1, 2, 10, 45);
        ids.sort_unstable();
        assert_eq!(ids, vec![3, 5]);
    }

    #[test]
    fn the_salvo_count_keeps_the_engine_cell_order() {
        let mut w = world();
        w.set_battle_rules(feud());
        let mut shooter = archer(10, 10);
        shooter.unit_id = SALVO_UNIT;
        w.insert(1, shooter);
        w.insert(2, beast(20, 10)); // the target, due east
                                    // Two figures that both pass the cone; the engine visits the y=6 row before y=14.
        w.insert(3, beast(10, 6));
        w.insert(4, beast(10, 14));
        assert_eq!(w.salvo_targets(1, 2, 1, 45), vec![3]);
    }

    #[test]
    fn the_salvo_count_visits_eight_by_eight_blocks_not_single_cells() {
        let mut w = world();
        w.set_battle_rules(feud());
        let mut shooter = archer(10, 10);
        shooter.unit_id = SALVO_UNIT;
        w.insert(1, shooter);
        w.insert(2, beast(20, 10)); // the target, due east
                                    // Both in block row 1; (10,14) sits in block column 1, (6,15) in column 0. Per cell
                                    // (y first) figure 3 would come first, the block walk visits figure 4's block first.
        w.insert(3, beast(10, 14));
        w.insert(4, beast(6, 15));
        assert_eq!(w.salvo_targets(1, 2, 1, 45), vec![4]);
    }

    #[test]
    fn a_4c7_shooter_fires_one_extra_shot_at_the_gathered_figure() {
        let mut w = world();
        w.set_battle_rules(feud());
        let mut shooter = archer(10, 10);
        shooter.unit_id = SALVO_UNIT;
        w.insert(1, shooter);
        w.insert(2, beast(20, 10));
        w.insert(3, beast(10, 5));
        w.insert(4, beast(14, 10));
        w.begin_ranged(1, 2);
        w.figure_mut(1).unwrap().countdown = 0;
        w.aim_done(1);
        let shots: Vec<u16> = w
            .handlers
            .events
            .iter()
            .filter_map(|e| match e {
                GameEvent::Shot { target, .. } => Some(*target),
                _ => None,
            })
            .collect();
        // The aim's shot at figure 2, then the salvo's one extra shot at figure 3 (unit 0x4C7:
        // count 1); figure 4 is in the excluded direction.
        assert_eq!(shots, vec![2, 3]);
        assert_eq!(w.handlers.shots, 2);
    }

    #[test]
    fn a_salvo_spell_gives_params_minus_one_targets_and_its_angle() {
        let mut w = world();
        w.handlers.spells.insert_row(crate::spells::SpellRow {
            id: 1594,
            line: SALVO_LINE,
            requirements: [[5, 2, 10], [0; 3], [0; 3]],
            params: [15000, 5, 45, 0, 0, 0, 0, 0, 0, 0],
            ..crate::spells::SpellRow::default()
        });
        let mut shooter = archer(10, 10);
        shooter.level = 10;
        w.insert(1, shooter);
        // A shooter without the Salvo spell fires no salvo.
        assert_eq!(w.salvo_spec(1), None);
        w.add_spell(1594, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        // Params[1] = 5 -> four extra targets; Params[2] = 45 degrees (the shipped row 1594).
        assert_eq!(w.salvo_spec(1), Some((4, 45)));
    }
}
