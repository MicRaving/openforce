// SPDX-License-Identifier: GPL-3.0-or-later
//! The melee command family of the figure-action switch (`SF2-RULES-E-MELEE`) and the two
//! commands of the same switch that are not a plain blow (Evisceration, Salvo).
//!
//! The start routine `0x0083E980` switches on the command id (figure action `+0x40`) and sends a
//! handful of ids to their own starts. They all share one skeleton:
//!
//! 1. take the caster's **first melee attack entry**, with no requirement that it carry damage
//!    (`src: 0x00830C50` with the "need damage" flag 0, `0x0083DD80`, `0x0083E340`,
//!    `0x0083E480`, `0x0083DFC0`, `0x0083E0F0`);
//! 2. some commands raise that entry: Frozen Blood (347) adds the `(9, 0x17, 0x1f)` power bonus to
//!    every physical entry (the Mighty Blow rule), Bleed (291) sets every physical entry's lower
//!    bound to its upper one (maximum damage), the rest keep it as it is;
//! 3. the payment runs — the special pay of `0x0081AF50` (cooldown and mana, no memory and no
//!    sufficiency test) for Mighty Blow, Evisceration and Salvo; the full cast payment of
//!    `0x0081C2F0` (memory, cooldown, mana for a player-class figure, then the command's effect
//!    class through the dispatch) for the effect-carrying commands;
//! 4. the **melee hit job** (id 28, `0x0088ED20`) is created over the raised entry with the
//!    ignore-hit-chance flag and the command id stored at job `+0x6C`;
//! 5. when that job's blow lands, its follow-up handler `0x0088E510` reaches the figures it hit
//!    and the command's effect class is applied to each (`src: 0x0088E4B0`, `spells::melee_fx`:
//!    Stun, Thunderstrike, Bleed, Scythe, BloodFreeze, Frailty — a chain freeze, a damage raise,
//!    an over-time or a follow-up spell, see `SF2-RULES-E-MELEE-FX`).
//!
//! Command 125 (Evisceration, `src: 0x0083D280`) is its own shape: the special pay, then a direct
//! health change on the target (`eval(9, power, level 1)`, bypassing armour, hooks and the resist
//! check, `src: 0x0088DEE0`) and a `CGdJobEvisceration` that lasts the job table's 1000 ms
//! (`src: 0x0088DFB0`, `gdbasevalues.xml` job 23). The ranged specials 136 and 298 (Salvo,
//! `src: 0x0083E800`) pay the same special pay and then start the ranged draw job (id 6) with the
//! figure's ranged entry; the command's follow-up record is 139 (for 136) or 299 (for 298) and
//! both build no effect object.

use crate::chain::{ChainKind, FigureJobs};
use crate::combat::{melee_special_bonus, AttackEntry, PHYSICAL};
use crate::job::{speed_factor, Job, JobKind, JobResult};
use crate::spellmem::{pay, Refusal, SpellRecord, PARAM_BOUND_A};
use crate::spells::{simple, CastTarget, SpellEvent, SpellRefusal};
use crate::world::{EntityId, World};

/// The job id of `CGdJobEvisceration` (`SFSF` `kGdJobEvisceration`; `src: 0x0088DFB0`).
pub const EVISCERATION_JOB: u32 = 23;

/// The two statuses that make a figure un-eviscerable (`src: 0x0088DEE0`).
pub const EVISCERATION_IMMUNE: [u16; 2] = [6, 0x1ba];

/// The follow-up record of Salvo 136 (`src: 0x0083E800`: the literal 0x8B).
pub const SALVO_136_FOLLOW_UP: u32 = 0x8B;
/// The follow-up record of Salvo 298 (`src: 0x0083E800`: 0x12A switches it to the literal 0x12B).
pub const SALVO_298_FOLLOW_UP: u32 = 0x12B;

/// The command ids whose start the figure-action switch routes away from the ordinary cast chain
/// (`src: 0x0083E980`: the switch cases `0x43`, `0x47`, `0x7D`, `0x88`, `0x103`, `0x119`, `0x123`,
/// `0x126`, `0x12A`, `0x15B`, `0x163`; Mighty Blow `0x44` is the same family and already read in
/// `SF2-RULES-E-SPECIAL`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Command {
    /// 68 Mighty Blow, `src: 0x0083E0F0`: the special pay, the power bonus, the blow.
    MightyBlow,
    /// 347 Frozen Blood, `src: 0x0083DD80`: the power bonus, the full payment, the blow.
    FrozenBlood,
    /// 291 Bleed, `src: 0x0083E480`: every physical entry's lower bound becomes its upper one.
    MaxDamage,
    /// 67 / 71 Stun, 259 / 281 Thunderstrike, 294 Scythe, 355 Frailty: `src: 0x0083E340` /
    /// `0x0083DFC0`, the entry unchanged, the full payment.
    Plain,
    /// 125 Evisceration, `src: 0x0083D280`: the special pay, direct health damage, a 10-tick job.
    Evisceration,
    /// 136 / 298 Salvo, `src: 0x0083E800`: the special pay, the ranged draw job, a follow-up
    /// record that builds no object.
    Salvo {
        /// The command's follow-up record (139 for 136, 299 for 298).
        follow_up: u32,
    },
}

/// The command a spell id is, when it is one of the melee starts.
#[must_use]
pub fn command_of(spell: u32) -> Option<Command> {
    match spell {
        0x44 => Some(Command::MightyBlow),
        0x15B => Some(Command::FrozenBlood),
        0x123 => Some(Command::MaxDamage),
        0x43 | 0x47 | 0x103 | 0x119 | 0x126 | 0x163 => Some(Command::Plain),
        0x7D => Some(Command::Evisceration),
        0x88 => Some(Command::Salvo {
            follow_up: SALVO_136_FOLLOW_UP,
        }),
        0x12A => Some(Command::Salvo {
            follow_up: SALVO_298_FOLLOW_UP,
        }),
        _ => None,
    }
}

/// The follow-up record a command's melee job carries at `+0x6C` (`src: 0x0083DD80`,
/// `0x0083E340`, `0x0083E480`, `0x0083DFC0` store the command id; Mighty Blow's start stores
/// none, `src: 0x0083E0F0`).
#[must_use]
pub fn follow_up_of(spell: u32) -> Option<u32> {
    match command_of(spell)? {
        Command::MightyBlow | Command::Evisceration => None,
        Command::Salvo { follow_up } => Some(follow_up),
        _ => Some(spell),
    }
}

impl Command {
    /// Does the start create a ranged draw job instead of a melee hit job?
    #[must_use]
    pub fn is_ranged(self) -> bool {
        matches!(self, Self::Salvo { .. })
    }

    /// Raise the caster's melee entry as this command says (`src: 0x0083DD80`: Frozen Blood's
    /// `(9, 0x17, 0x1f)` bonus; `src: 0x0083E480`: Bleed's maximum damage).
    pub fn raise(self, entry: &mut AttackEntry, record: &SpellRecord, power: f32) {
        match self {
            Self::MightyBlow | Self::FrozenBlood => {
                melee_special_bonus(&mut entry.damage, record, power, 0);
            }
            Self::MaxDamage => {
                for range in entry.damage.iter_mut().filter(|r| r.kind == PHYSICAL) {
                    range.min = range.max;
                }
            }
            _ => {}
        }
    }
}

fn refusal_reason(refusal: Refusal) -> SpellRefusal {
    match refusal {
        Refusal::NotInMemory => SpellRefusal::NotInMemory,
        Refusal::NotEnoughMana { .. } => SpellRefusal::NotEnoughMana,
        Refusal::OnCooldown { .. } => SpellRefusal::OnCooldown,
    }
}

impl World {
    /// Start a melee command or a command of the same switch that is not a blow (`src: 0x0083E980`
    /// [decomp]). The chain is the cast chain; a command whose start fails ends it here.
    pub(crate) fn start_melee_command(
        &mut self,
        id: EntityId,
        fj: &mut FigureJobs,
        record: &SpellRecord,
        power: f32,
        target: CastTarget,
    ) {
        let Some(command) = command_of(record.id) else {
            self.finish_front(id, fj, JobResult::Done, 0);
            return;
        };
        match command {
            Command::Evisceration => self.start_evisceration(id, fj, record, power, target),
            Command::Salvo { .. } => self.start_salvo(id, fj, record, power, target),
            _ => self.start_melee_blow(id, fj, record, power, target, command),
        }
    }

    /// Steps 1-4 of the melee family: the entry, its raise, the payment and the hit job.
    fn start_melee_blow(
        &mut self,
        id: EntityId,
        fj: &mut FigureJobs,
        record: &SpellRecord,
        power: f32,
        target: CastTarget,
        command: Command,
    ) {
        self.spells.specials.remove(&id.0);
        let Some(mut entry) = self.jobs.attacks.get(&id.0).cloned() else {
            self.refuse_cast(id, record.id, SpellRefusal::NoMeleeAttack);
            self.finish_front(id, fj, JobResult::Done, 0);
            return;
        };
        // Only Mighty Blow's start refuses a long-reach target (`src: 0x0083E0F0`); the other
        // starts have no such test (`src: 0x0083DD80`, `0x0083E340`, `0x0083E480`, `0x0083DFC0`).
        if command == Command::MightyBlow {
            if let CastTarget::Figure(t) = target {
                if self.params_of(t).long_reach {
                    self.refuse_cast(id, record.id, SpellRefusal::WrongTarget);
                    self.finish_front(id, fj, JobResult::Done, 0);
                    return;
                }
            }
        }
        command.raise(&mut entry, record, power);
        let now = self.tick;
        self.pay_melee_command(id, record, power, command, now);
        let params = self.params_of(id);
        let factor = self
            .entity(id)
            .and_then(|e| e.stats.as_ref())
            .map_or(1.0, |stats| speed_factor(stats, params.riding, params.slow));
        let duration = entry.duration_ms;
        self.spells.specials.insert(
            id.0,
            simple::Special {
                spell: record.id,
                entry,
            },
        );
        self.set_job(fj, Job::melee(now, duration, factor));
    }

    /// The payment: `0x0081AF50` for the specials that carry no effect object of their own,
    /// `0x0081C2F0` (which also starts the effect) for the effect-carrying commands.
    fn pay_melee_command(
        &mut self,
        id: EntityId,
        record: &SpellRecord,
        power: f32,
        command: Command,
        now: u64,
    ) {
        if matches!(command, Command::MightyBlow) {
            let Some(stats) = self.entity_mut(id).and_then(|e| e.stats.as_mut()) else {
                return;
            };
            let (mana, ready_tick) = simple::pay_special(stats, record, power, now);
            self.spells.events.push(SpellEvent::Paid {
                tick: now,
                caster: id,
                spell: record.id,
                mana,
                ready_tick,
            });
            return;
        }
        let outcome = {
            let Some(stats) = self.entity_mut(id).and_then(|e| e.stats.as_mut()) else {
                return;
            };
            pay(stats, record, power, power != 0.0, now)
        };
        match outcome {
            Ok(paid) => {
                self.spells.events.push(SpellEvent::Paid {
                    tick: now,
                    caster: id,
                    spell: record.id,
                    mana: paid.mana,
                    ready_tick: paid.ready_tick,
                });
                // The class object is built here (the full cast payment reaches the dispatch,
                // `src: 0x0081C2F0`), but its effect is applied to the figures the **blow**
                // reaches (`src: 0x0088F500` starts the class per hit figure and `0x0088E4B0`
                // calls its apply entry), so the hit step applies it and a miss applies nothing
                // (`SF2-RULES-E-MELEE`).
            }
            Err(refusal) => self.refuse_cast(id, record.id, refusal_reason(refusal)),
        }
    }

    /// Command 125, Evisceration (`src: 0x0083D280`): the special pay, a direct health change on
    /// the target (`src: 0x0088DEE0`, no armour, no hooks, no resist roll, no random draw) and a
    /// job that lasts the table duration of job 23 (1000 ms = 10 ticks, `src: 0x0088DFB0`).
    fn start_evisceration(
        &mut self,
        id: EntityId,
        fj: &mut FigureJobs,
        record: &SpellRecord,
        power: f32,
        target: CastTarget,
    ) {
        let now = self.tick;
        let Some(stats) = self.entity_mut(id).and_then(|e| e.stats.as_mut()) else {
            self.finish_front(id, fj, JobResult::Done, 0);
            return;
        };
        let (mana, ready_tick) = simple::pay_special(stats, record, power, now);
        self.spells.events.push(SpellEvent::Paid {
            tick: now,
            caster: id,
            spell: record.id,
            mana,
            ready_tick,
        });
        if let CastTarget::Figure(victim) = target {
            self.eviscerate(id, record, power, victim);
        }
        let ticks = (u64::from(self.jobs.values.job_ms(EVISCERATION_JOB)) * 10 / 1000).max(1);
        self.set_job(fj, Job::timed(JobKind::Evisceration, now, ticks));
    }

    /// The direct health change of Evisceration (`src: 0x0088DEE0`): `eval(9, power, 1)` taken off
    /// the target's health when it is alive, not of a player class and carries neither status 6
    /// nor 0x1ba.
    fn eviscerate(&mut self, caster: EntityId, record: &SpellRecord, power: f32, victim: EntityId) {
        let Some(victim_stats) = self
            .entity(victim)
            .filter(|e| e.alive)
            .and_then(|e| e.stats.clone())
        else {
            return;
        };
        if victim_stats.player_class
            || EVISCERATION_IMMUNE
                .iter()
                .any(|s| victim_stats.statuses.contains(s))
        {
            return;
        }
        let amount = record.eval(PARAM_BOUND_A, power, 1);
        let Some(change) = self.change_health(victim, -amount) else {
            return;
        };
        let tick = self.tick;
        let killed = self.entity(victim).is_some_and(|e| !e.alive);
        self.spells.events.push(SpellEvent::Damaged {
            tick,
            caster,
            spell: record.id,
            target: victim,
            amount: -change,
            killed,
        });
    }

    /// Command 136 / 298, Salvo (`src: 0x0083E800`): the special pay, then the ranged draw job over
    /// the figure's ranged entry. Without a ranged entry the chain ends (`src: 0x0083E800` tells
    /// the AI and finishes).
    fn start_salvo(
        &mut self,
        id: EntityId,
        fj: &mut FigureJobs,
        record: &SpellRecord,
        power: f32,
        target: CastTarget,
    ) {
        let now = self.tick;
        let Some(stats) = self.entity_mut(id).and_then(|e| e.stats.as_mut()) else {
            self.finish_front(id, fj, JobResult::Done, 0);
            return;
        };
        let (mana, ready_tick) = simple::pay_special(stats, record, power, now);
        self.spells.events.push(SpellEvent::Paid {
            tick: now,
            caster: id,
            spell: record.id,
            mana,
            ready_tick,
        });
        let CastTarget::Figure(target) = target else {
            self.finish_front(id, fj, JobResult::TargetLost, 3);
            return;
        };
        let Some(ranged) = self.jobs.ranged.get(&id.0).cloned() else {
            self.finish_front(id, fj, JobResult::TargetLost, 3);
            return;
        };
        if let Some(front) = fj.chains.first_mut() {
            front.kind = ChainKind::RangedSpecial {
                spell: record.id,
                target,
            };
        }
        self.start_ranged_draw(id, fj, &ranged);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn the_switch_table_maps_the_command_ids() {
        // `src: 0x0083E980` [decomp]: the cases of the command switch.
        assert_eq!(command_of(0x44), Some(Command::MightyBlow));
        assert_eq!(command_of(0x15B), Some(Command::FrozenBlood));
        assert_eq!(command_of(0x123), Some(Command::MaxDamage));
        for id in [0x43, 0x47, 0x103, 0x119, 0x126, 0x163] {
            assert_eq!(command_of(id), Some(Command::Plain), "{id:#x}");
        }
        assert_eq!(command_of(0x7D), Some(Command::Evisceration));
        assert_eq!(
            command_of(0x88),
            Some(Command::Salvo {
                follow_up: SALVO_136_FOLLOW_UP
            })
        );
        assert_eq!(
            command_of(0x12A),
            Some(Command::Salvo {
                follow_up: SALVO_298_FOLLOW_UP
            })
        );
        // A spell of the ordinary cast chain is not a command.
        assert_eq!(command_of(13), None);
        assert_eq!(command_of(0x2E), None);
    }

    #[test]
    fn the_follow_up_is_the_command_id_except_where_the_original_stores_none() {
        assert_eq!(follow_up_of(0x44), None, "Mighty Blow stores no +0x6C");
        assert_eq!(follow_up_of(0x7D), None, "Evisceration has no hit job");
        assert_eq!(follow_up_of(0x43), Some(0x43));
        assert_eq!(follow_up_of(0x15B), Some(0x15B));
        assert_eq!(follow_up_of(0x123), Some(0x123));
        assert_eq!(follow_up_of(0x88), Some(0x8B));
        assert_eq!(follow_up_of(0x12A), Some(0x12B));
    }
}
