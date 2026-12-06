// SPDX-License-Identifier: GPL-3.0-or-later
//! The cast chain: a `Cast` order becomes a cast chain that walks into range, runs the cast job,
//! pays at the right moment and starts the spell's effect (`SF2-RULES-E-CAST`).
//!
//! Rules (all `[decomp]`, `docs/spec/SF2-RULES.md` part E):
//! - attach (`0x0083F190`): when the target is out of the spell's range a walk comes first
//!   (`0x0083D510`: range window = parameters 4 and 5; both 0 means melee reach), then the cast
//!   starts (`0x0083ED80`); a target that is gone ends the chain with result 3;
//! - start (`0x0083E980`, default branch): cast time (parameter 6) 0 -> the payment and the effect
//!   happen **at once** and an instant job (id 30) lasts one tick; otherwise the cast job (id 8)
//!   lasts `round(ms x 0.01)` ticks, at least one (`0x00890D30`);
//! - the cast job's end (`0x0083EF00`, job 8): the cast-resolve job (id 9, table duration 1000 ms)
//!   is created and, **if the target is still valid** (`0x0083D120`), the payment and the effect
//!   run then (`0x0083D240` -> `0x0081C2F0`);
//! - the resolve job's end and the instant job's end finish the chain with result 1
//!   (`0x0083D460`).
//!
//! A melee special (Mighty Blow) has no cast job: its command start (`src: 0x0083E0F0`) pays and
//! creates the melee hit job at once (`SF2-RULES-E-SPECIAL`, [`crate::spells::simple`]).
//!
//! A cast that is cancelled before its job ends pays nothing. Where the original's readiness test
//! sits is not known (`SF2-WORLD-COMBAT`): the order refuses a spell that is cooling down.

use crate::chain::{ChainKind, FigureJobs};
use crate::combat::AttackEntry;
use crate::job::{Cancel, Job, JobKind, JobResult};
use crate::melee;
use crate::ranged::RangedAttack;
use crate::resurrect::RESURRECT_CLASS;
use crate::spellmem::{pay, Refusal, SpellRecord, MEMORY_EXEMPT, PARAM_CAST_TIME};
use crate::spells::{
    class_of, family_of, missing_class_refusal, CastTarget, Family, SpellEvent, SpellRefusal,
};
use crate::world::{EntityId, World};

/// Parameter id of the least range.
pub const PARAM_MIN_RANGE: u32 = 4;
/// Parameter id of the greatest range.
pub const PARAM_MAX_RANGE: u32 = 5;

/// How close a spell must be cast from.
#[derive(Debug, Clone, PartialEq)]
enum Reach {
    /// Both range parameters are 0: melee reach (follower mode 3, `src: 0x0083D510`).
    Melee,
    /// A window on the centre distance (follower mode 4).
    Window(RangedAttack),
}

fn reach_of(record: &SpellRecord, power: f32) -> Reach {
    let min = record.eval(PARAM_MIN_RANGE, power, 0);
    let max = record.eval(PARAM_MAX_RANGE, power, 0);
    if min == 0.0 && max == 0.0 {
        return Reach::Melee;
    }
    Reach::Window(RangedAttack {
        entry: AttackEntry {
            duration_ms: 0,
            kind: 0,
            damage: Vec::new(),
        },
        min_range: min,
        max_range: max,
    })
}

impl World {
    /// A figure's power for a spell: level x memory factor (`SF2-RULES-B-POWER`).
    pub(crate) fn cast_power(&self, caster: EntityId, spell: u32) -> f32 {
        self.entity(caster)
            .and_then(|e| e.stats.as_ref())
            .map_or(0.0, |s| s.spells.power(spell, s.level))
    }

    /// The command-time checks (the subset of `CheckCmdCastSpell`, `src: 0x0080ACF0` [decomp], that
    /// the solved families need): caster, spell, class, memory, cooldown, mana, target. Returns the
    /// target the effect will take (a self spell with none takes the caster).
    fn check_cast(
        &self,
        caster: EntityId,
        spell: u32,
        target: CastTarget,
    ) -> Result<CastTarget, SpellRefusal> {
        if !self.is_live_figure(caster) {
            return Err(SpellRefusal::CasterGone);
        }
        let stats = self
            .entity(caster)
            .and_then(|e| e.stats.as_ref())
            .ok_or(SpellRefusal::CasterGone)?;
        let def = self
            .spells
            .table
            .get(spell)
            .ok_or(SpellRefusal::UnknownSpell)?;
        let family = match melee::command_of(spell).filter(|_| def.command_start != 0) {
            Some(command) if command.is_ranged() => Family::RangedSpecial,
            Some(_) => Family::MeleeSpecial,
            None => {
                let class = class_of(spell).ok_or_else(|| missing_class_refusal(spell))?;
                family_of(class).ok_or(SpellRefusal::ClassNotBuilt)?
            }
        };
        if !stats.spells.knows(spell) && !MEMORY_EXEMPT.contains(&spell) {
            return Err(SpellRefusal::NotInMemory);
        }
        if !stats.spells.is_ready(spell, self.tick) {
            return Err(SpellRefusal::OnCooldown);
        }
        if stats.player_class && !stats.free_cast && stats.mana < def.record.mana_cost(stats.level)
        {
            return Err(SpellRefusal::NotEnoughMana);
        }
        let live = |t: EntityId| {
            self.is_live_figure(t) && self.entity(t).is_some_and(|e| e.stats.is_some())
        };
        match (family, target) {
            // A positive spell: a figure that is not an enemy, or none (the caster).
            (Family::Heal | Family::Buff, CastTarget::None) => Ok(CastTarget::Figure(caster)),
            (Family::Heal | Family::Buff, CastTarget::Figure(t)) => {
                if !live(t) {
                    Err(SpellRefusal::TargetGone)
                } else if self.is_hostile(caster, t) {
                    Err(SpellRefusal::WrongTarget)
                } else {
                    Ok(target)
                }
            }
            // A hostile spell: an enemy figure (the fire ball also takes a ground point).
            (
                Family::SingleDamage
                | Family::OverTime
                | Family::FireBall
                | Family::MeleeSpecial
                | Family::RangedSpecial
                | Family::MeleeEffect,
                CastTarget::Figure(t),
            ) => {
                if !live(t) {
                    Err(SpellRefusal::TargetGone)
                } else if !self.is_hostile(caster, t) {
                    Err(SpellRefusal::WrongTarget)
                } else {
                    Ok(target)
                }
            }
            (Family::FireBall, CastTarget::Ground(_)) => Ok(target),
            (
                Family::SingleDamage
                | Family::OverTime
                | Family::FireBall
                | Family::MeleeSpecial
                | Family::RangedSpecial
                | Family::MeleeEffect,
                CastTarget::None,
            ) => Err(SpellRefusal::NoTarget),
            (Family::Resurrect, CastTarget::Figure(t)) => {
                self.can_resurrect(caster, t).map(|()| target)
            }
            (Family::Recall, CastTarget::Figure(t)) => self.can_recall(caster, t).map(|()| target),
            (Family::Resurrect | Family::Recall, CastTarget::None) => Err(SpellRefusal::NoTarget),
            (_, CastTarget::Ground(_)) => Err(SpellRefusal::WrongTarget),
        }
    }

    /// Order a cast: refused with a counted reason, or a cast chain replaces what the figure does.
    pub(crate) fn order_cast(&mut self, caster: EntityId, spell: u32, target: CastTarget) {
        // A frozen figure's chain cannot start a new job (`src: 0x008C9120`,
        // `SF2-RULES-E-MELEE`).
        if self.is_frozen(caster) {
            return;
        }
        let target = match self.check_cast(caster, spell, target) {
            Ok(target) => target,
            Err(reason) => {
                self.refuse_cast(caster, spell, reason);
                return;
            }
        };
        let tick = self.tick;
        self.spells.events.push(SpellEvent::CastStarted {
            tick,
            caster,
            spell,
        });
        self.with_jobs(caster, |world, fj| {
            world.add_chain(caster, fj, ChainKind::Cast { spell, target }, Cancel::Soft);
        });
    }

    /// Is the cast's target still there (`src: 0x0083D120` [decomp])? The Resurrect spell's
    /// target is a corpse that still lies there.
    fn cast_target_valid(&self, spell: u32, target: CastTarget) -> bool {
        match target {
            CastTarget::Figure(t) if class_of(spell) == Some(RESURRECT_CLASS) => self.is_corpse(t),
            CastTarget::Figure(t) => self.is_live_figure(t),
            CastTarget::Ground(_) | CastTarget::None => true,
        }
    }

    /// Is the target within the spell's range from where the caster stands?
    fn cast_in_range(
        &self,
        caster: EntityId,
        record: &SpellRecord,
        power: f32,
        t: CastTarget,
    ) -> bool {
        let reach = reach_of(record, power);
        match t {
            CastTarget::None => true,
            CastTarget::Figure(target) => match &reach {
                Reach::Melee => self.in_reach(caster, target),
                Reach::Window(window) => self.in_ranged_range(caster, target, window),
            },
            CastTarget::Ground(point) => {
                let Some(me) = self.xz(caster) else {
                    return false;
                };
                let d = (me[0] - point[0]).hypot(me[1] - point[1]);
                let radius = self.figure_radius(caster);
                match &reach {
                    Reach::Melee => d - radius <= crate::jobs::MELEE_REACH,
                    Reach::Window(w) => w.min_range <= d && d < w.effective_max(radius, 0.0),
                }
            }
        }
    }

    /// The chain's first job (`attach`, `src: 0x0083F190`): a walk into range, or the cast.
    pub(crate) fn next_cast_job(
        &mut self,
        id: EntityId,
        fj: &mut FigureJobs,
        spell: u32,
        target: CastTarget,
    ) {
        let Some(record) = self.spells.table.get(spell).map(|d| d.record.clone()) else {
            self.finish_front(id, fj, JobResult::TargetLost, 3);
            return;
        };
        if !self.cast_target_valid(spell, target) {
            self.finish_front(id, fj, JobResult::TargetLost, 3);
            return;
        }
        let power = self.cast_power(id, spell);
        if self.cast_in_range(id, &record, power, target) {
            self.start_cast(id, fj, spell, &record, target);
            return;
        }
        let (dest, follow) = match target {
            CastTarget::Figure(t) => (self.xz(t), Some(t)),
            CastTarget::Ground(p) => (Some(p), None),
            CastTarget::None => (None, None),
        };
        let Some(dest) = dest else {
            self.finish_front(id, fj, JobResult::TargetLost, 3);
            return;
        };
        match self.new_motion(id, dest, follow) {
            Some(mut motion) => {
                if let (Some(_), Reach::Window(window)) = (follow, reach_of(&record, power)) {
                    motion.range = Some(window);
                }
                fj.motion = Some(motion);
                let now = self.tick;
                self.set_job(fj, Job::goto(now));
            }
            None => self.finish_front(id, fj, JobResult::TargetLost, 3),
        }
    }

    /// The command start (`src: 0x0083E980` default branch, `0x00890D30`, `0x00890760`).
    fn start_cast(
        &mut self,
        id: EntityId,
        fj: &mut FigureJobs,
        spell: u32,
        record: &SpellRecord,
        target: CastTarget,
    ) {
        let now = self.tick;
        let command = self
            .spells
            .table
            .get(spell)
            .filter(|def| def.command_start != 0)
            .and_then(|_| melee::command_of(spell));
        if command.is_some() {
            let power = self.cast_power(id, spell);
            self.start_melee_command(id, fj, record, power, target);
            return;
        }
        let level = self
            .entity(id)
            .and_then(|e| e.stats.as_ref())
            .map_or(1, |s| s.level);
        let cast_ms = record.eval(PARAM_CAST_TIME, 0.0, level);
        if cast_ms == 0.0 {
            // Pay and start at once; the instant job is one tick.
            self.pay_and_start(id, spell, target);
            self.set_job(fj, Job::timed(JobKind::InstantCast, now, 1));
        } else {
            let ticks = (cast_ms * 0.01).round().max(1.0) as u64;
            self.set_job(fj, Job::timed(JobKind::Cast, now, ticks));
        }
    }

    /// The chain's `jobEnded` for a cast chain (`src: 0x0083EF00` [decomp]).
    pub(crate) fn cast_job_ended(
        &mut self,
        id: EntityId,
        fj: &mut FigureJobs,
        kind: JobKind,
        result: JobResult,
        spell: u32,
        target: CastTarget,
    ) {
        let cancelled = fj.chains.first().is_some_and(|c| c.cancelled);
        if cancelled {
            self.finish_front(id, fj, JobResult::Aborted, 0);
            return;
        }
        match (kind, result) {
            (JobKind::Goto, JobResult::Done) => {
                let record = self.spells.table.get(spell).map(|d| d.record.clone());
                match record {
                    Some(record) if self.cast_target_valid(spell, target) => {
                        self.start_cast(id, fj, spell, &record, target);
                    }
                    _ => self.finish_front(id, fj, JobResult::Done, 0),
                }
            }
            (JobKind::Cast, JobResult::Done) => {
                let now = self.tick;
                let ticks = self.jobs.values.job_ticks(JobKind::CastResolve);
                self.set_job(fj, Job::timed(JobKind::CastResolve, now, ticks));
                if self.cast_target_valid(spell, target) {
                    self.pay_and_start(id, spell, target);
                }
            }
            (
                JobKind::CastResolve
                | JobKind::InstantCast
                | JobKind::HitMelee
                | JobKind::Evisceration,
                JobResult::Done,
            ) => {
                self.finish_front(id, fj, JobResult::Done, 0);
            }
            (_, failure) if failure.is_failure() => {
                self.finish_front(id, fj, JobResult::Aborted, failure.code());
            }
            _ => self.finish_front(id, fj, JobResult::Aborted, 0),
        }
    }

    /// Pay mana and cooldown, then start the effect (`src: 0x0081C2F0` [decomp]); a refused payment
    /// does nothing more (the cooldown of an unpaid-for cast is already stored, as listed in
    /// `SF2-RULES-B-PAY`).
    fn pay_and_start(&mut self, id: EntityId, spell: u32, target: CastTarget) {
        let Some(record) = self.spells.table.get(spell).map(|d| d.record.clone()) else {
            return;
        };
        let now = self.tick;
        let outcome = {
            let Some(stats) = self.entity_mut(id).and_then(|e| e.stats.as_mut()) else {
                return;
            };
            let power = stats.spells.power(spell, stats.level);
            // The memory test applies when the power is not 0 (`src: 0x0081C2F0`: the fifth
            // argument is the power).
            pay(stats, &record, power, power != 0.0, now).map(|p| (p, power))
        };
        match outcome {
            Ok((paid, power)) => {
                self.spells.events.push(SpellEvent::Paid {
                    tick: now,
                    caster: id,
                    spell,
                    mana: paid.mana,
                    ready_tick: paid.ready_tick,
                });
                self.start_effect(id, spell, power, target);
            }
            Err(Refusal::NotInMemory) => self.refuse_cast(id, spell, SpellRefusal::NotInMemory),
            Err(Refusal::NotEnoughMana { .. }) => {
                self.refuse_cast(id, spell, SpellRefusal::NotEnoughMana);
            }
            Err(Refusal::OnCooldown { .. }) => {
                self.refuse_cast(id, spell, SpellRefusal::OnCooldown)
            }
        }
    }
}
