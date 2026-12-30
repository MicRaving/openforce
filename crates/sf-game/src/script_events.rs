// SPDX-License-Identifier: GPL-3.0-or-later
//! The sim-side emission points of the mod event bus (`docs/spec/EVENTS-01.md` §1-3).
//!
//! The engine does thirteen of the twenty-six v1 events somewhere inside the world: a cast starts,
//! a blow's roll is drawn, a building's worker leaves, an aura pulses. The pump in `sf-scriptapi`
//! reads the other thirteen from the finished tick because their datum is in the world anyway; the
//! ones here happen **inside** `World::step` and leave no trace the world reveals afterwards (a
//! roll that missed, a window in which a blow could still be halved, a worker who was refused).
//!
//! Two things happen at each of those points, both one call:
//!
//! - **the record**: a [`SimEvent`] joins [`ScriptEvents::after`] with the exact values the engine
//!   used. The pump drains the queue at the end of the tick and calls the mod's after-handlers.
//! - **the before phase**: if a mod registered a `before` handler for the id it is asked through
//!   [`EventHook::before`], with a [`Query`] that carries the engine's number, and returns an
//!   [`Answer`] that may cancel the step, halve the blow, refuse the refresh, and so on. The
//!   engine's own value stays the default, so with no handler nothing changes (`EVENTS-01` §0.3).
//!
//! The mask (`u32`, one bit per id of §4.1) is set by the pump from the registrations it adopted.
//! With every bit clear no record is built and no hook is asked: the trace-diff stays identical.
//!
//! Determinism: the queue is a `Vec` in emission order, the hook is a boxed trait object the host
//! installs once, and nothing here reads a clock, a thread or the RNG. A hook error is the host's
//! business (it logs and switches the handler off, §4.5); this side only folds what comes back.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// src/internal/core/hooks/sf_onhit_hook.c, src/internal/core/hooks/sf_damage_hook.c,
// src/internal/core/hooks/sf_enchant_hook.c, src/internal/core/hooks/sf_phys_effect_hook.c: the
// before-phase questions (four on-hit phases in a fixed order, the spell-damage phase, the resist
// chance, the physical-effect landing) and the order they are asked in.

use std::collections::BTreeSet;

use crate::figure::figure_flags;
use crate::job::JobTarget;
use crate::spells::Blow;
use crate::World;

/// The ids of `EVENTS-01` §4.1, in the spec's order. `bit` is the index.
pub mod id {
    pub const FIGURE_CAST: u8 = 0;
    pub const SPELL_ADD: u8 = 1;
    pub const SPELL_RESOLVE: u8 = 2;
    pub const SPELL_END: u8 = 3;
    pub const SPELL_REFRESH: u8 = 4;
    pub const FIGURE_ENTER_CELL: u8 = 5;
    pub const FIGURE_STEALTH: u8 = 6;
    pub const FIGURE_ATTACK: u8 = 7;
    pub const FIGURE_MELEE_HIT: u8 = 8;
    pub const FIGURE_RANGED_HIT: u8 = 9;
    pub const FIGURE_DAMAGE: u8 = 10;
    pub const FIGURE_DYING: u8 = 11;
    pub const FIGURE_DEATH: u8 = 12;
    pub const BUILDING_DONE: u8 = 13;
    pub const BUILDING_WORKER_ENTER: u8 = 14;
    pub const BUILDING_WORKER_LEAVE: u8 = 15;
    pub const BUILDING_HIT: u8 = 16;
    pub const BUILDING_DESTROYED: u8 = 17;
    pub const BUILDING_REMOVED: u8 = 18;
    pub const SPELL_TICK: u8 = 19;
    pub const AURA_APPLY: u8 = 20;
    pub const AURA_REMOVE: u8 = 21;
    pub const SPELL_DISPEL: u8 = 22;
    pub const ITEM_EQUIP: u8 = 23;
    pub const ITEM_UNEQUIP: u8 = 24;
    pub const FIGURE_LEVEL_UP: u8 = 25;
    // SFSF-COMPAT B stage 2 (docs/spec/SFSF-COMPAT.md 5): the replace-the-behaviour ids.
    pub const HIT_PHASE1: u8 = 26;
    pub const HIT_PHASE2: u8 = 27;
    pub const HIT_PHASE3: u8 = 28;
    pub const HIT_PHASE4: u8 = 29;
    pub const DAMAGE_PHASE: u8 = 30;
    pub const ENCHANT_CHANCE: u8 = 31;
    pub const PHYS_EFFECT: u8 = 32;
    /// Reserved (no emission point yet: the sim has no area physical delivery).
    pub const PHYS_RAIN: u8 = 33;
}

/// A set of event ids: bit `n` = the id with index `n` (`EVENTS-01` §4.1). `u64` since the
/// SFSF-COMPAT ids joined: 34 ids no longer fit 32 bits.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct EventMask(u64);

impl EventMask {
    pub const NONE: EventMask = EventMask(0);
    pub const ALL: EventMask = EventMask((1u64 << 34) - 1);

    pub fn has(self, id: u8) -> bool {
        self.0 & (1u64 << id) != 0
    }

    pub fn with(self, id: u8) -> EventMask {
        EventMask(self.0 | (1u64 << id))
    }

    pub fn is_empty(self) -> bool {
        self.0 == 0
    }
}

/// Why a lasting spell's slot ended (`spell.end` `reason`; the engine releases the slot from
/// several places, EVENTS-01 section 1). A slot with no recorded reason ran out.
pub mod end_reason {
    pub const EXPIRED: u8 = 0;
    /// The target died (`release_spells_on`, 0x006AE7B0).
    pub const TARGET_DIED: u8 = 1;
    /// A newer spell of the line (or its ability partner) took the target (Refresh, 0x00729F90).
    pub const REPLACED: u8 = 2;
    /// A hiding spell ended because the figure acted (`illusion`).
    pub const BROKEN: u8 = 3;

    pub fn name(reason: u8) -> &'static str {
        match reason {
            TARGET_DIED => "target_died",
            REPLACED => "replaced",
            BROKEN => "broken",
            _ => "expired",
        }
    }
}

/// `spell.refresh` verdicts (`EVENTS-01` §1 `spell.refresh`, the writable `verdict`).
pub const VERDICT_KEEP: u8 = 0;
pub const VERDICT_REFUSE: u8 = 1;
pub const VERDICT_REPLACE: u8 = 2;
pub const VERDICT_STACK: u8 = 3;

/// The refresh rule that produced the verdict.
pub const RULE_NONE: u8 = 0;
pub const RULE_REFUSE_FAMILY: u8 = 1;
pub const RULE_REPLACE_LINE: u8 = 2;
pub const RULE_HIGHER_LEVEL: u8 = 3;

/// `figure.attack`'s `blow` field.
pub const BLOW_MELEE: u8 = 0;
pub const BLOW_RANGED: u8 = 1;
pub const BLOW_BUILDING: u8 = 2;

/// A job target as the cast event carries it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Target {
    pub kind: u8,
    pub figure: u16,
    pub x: u16,
    pub y: u16,
}

impl From<JobTarget> for Target {
    fn from(t: JobTarget) -> Target {
        Target {
            kind: t.kind,
            figure: t.index,
            x: t.x,
            y: t.y,
        }
    }
}

/// The `blow` of `figure.damage`/`figure.dying`. A spell blow that is also ranged keeps the
/// `"spell"` name: the mods' handlers gate on spell versus physical, and SFSF's own payloads
/// carry `is_ranged` separately (the `DealDamage` argument).
pub fn blow_name(blow: Blow) -> &'static str {
    match blow {
        Blow::Melee => "melee",
        Blow::Ranged => "ranged",
        Blow::Spell | Blow::SpellRanged => "spell",
    }
}

/// One record: what happened, with the numbers the engine used. Plain sim integers; the host
/// turns the variant into a Lua table (`EVENTS-01` §4.9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SimEvent {
    Cast {
        caster: u16,
        spell: u16,
        line: u16,
        target: Target,
        windup: u16,
        cancelled: bool,
    },
    Refresh {
        slot: u16,
        spell: u16,
        line: u16,
        target: u16,
        older: Vec<(u16, u16, u16)>,
        verdict: u8,
        rule: u8,
    },
    Stealth {
        figure: u16,
        spell: u16,
        hidden: bool,
    },
    Attack {
        attacker: u16,
        target: u16,
        blow: u8,
        chance: u16,
        raw: u16,
        hit: bool,
        /// The hit roll the source drew (0 for a replay or a building blow).
        roll: u16,
    },
    MeleeHit {
        attacker: u16,
        target: u16,
        damage: u16,
        countered: bool,
    },
    RangedHit {
        attacker: u16,
        target: u16,
        damage: u16,
        landed: bool,
    },
    Dying {
        figure: u16,
        killer: u16,
        amount: u16,
        blow: Blow,
        survived: bool,
    },
    WorkerEnter {
        building: u16,
        figure: u16,
        player: u16,
        cancelled: bool,
    },
    WorkerLeave {
        building: u16,
        figure: u16,
        player: u16,
    },
    BuildingRemoved {
        building: u16,
        player: u16,
        kind: u8,
    },
    AuraApply {
        slot: u16,
        spell: u16,
        line: u16,
        caster: u16,
        target: u16,
        run: u32,
        cancelled: bool,
    },
    AuraRemove {
        slot: u16,
        spell: u16,
        line: u16,
        caster: u16,
        target: u16,
    },
    Dispel {
        slot: u16,
        spell: u16,
        line: u16,
        target: u16,
        white: bool,
        ends: bool,
    },
    HitPhase {
        phase: u8,
        attacker: u16,
        target: u16,
        damage: u16,
        blow: Blow,
    },
    DamagePhase {
        source: u16,
        target: u16,
        amount: u16,
    },
    EnchantChance {
        caster: u16,
        target: u16,
        spell: u16,
        line: u16,
        chance: u16,
    },
    PhysEffect {
        attacker: u16,
        target: u16,
        damage: u16,
    },
}

impl SimEvent {
    pub fn id(&self) -> u8 {
        match self {
            SimEvent::Cast { .. } => id::FIGURE_CAST,
            SimEvent::Refresh { .. } => id::SPELL_REFRESH,
            SimEvent::Stealth { .. } => id::FIGURE_STEALTH,
            SimEvent::Attack { .. } => id::FIGURE_ATTACK,
            SimEvent::MeleeHit { .. } => id::FIGURE_MELEE_HIT,
            SimEvent::RangedHit { .. } => id::FIGURE_RANGED_HIT,
            SimEvent::Dying { .. } => id::FIGURE_DYING,
            SimEvent::WorkerEnter { .. } => id::BUILDING_WORKER_ENTER,
            SimEvent::WorkerLeave { .. } => id::BUILDING_WORKER_LEAVE,
            SimEvent::BuildingRemoved { .. } => id::BUILDING_REMOVED,
            SimEvent::AuraApply { .. } => id::AURA_APPLY,
            SimEvent::AuraRemove { .. } => id::AURA_REMOVE,
            SimEvent::Dispel { .. } => id::SPELL_DISPEL,
            SimEvent::HitPhase { phase, .. } => id::HIT_PHASE1 + *phase - 1,
            SimEvent::DamagePhase { .. } => id::DAMAGE_PHASE,
            SimEvent::EnchantChance { .. } => id::ENCHANT_CHANCE,
            SimEvent::PhysEffect { .. } => id::PHYS_EFFECT,
        }
    }

    /// The figure, slot or building the event is about (the host's filter subject).
    pub fn subject(&self) -> u16 {
        match self {
            SimEvent::Cast { caster, .. } => *caster,
            SimEvent::Refresh { slot, .. } => *slot,
            SimEvent::Stealth { figure, .. } => *figure,
            SimEvent::Attack { attacker, .. } => *attacker,
            SimEvent::MeleeHit { attacker, .. } => *attacker,
            SimEvent::RangedHit { attacker, .. } => *attacker,
            SimEvent::Dying { figure, .. } => *figure,
            SimEvent::WorkerEnter { figure, .. } => *figure,
            SimEvent::WorkerLeave { figure, .. } => *figure,
            SimEvent::BuildingRemoved { building, .. } => *building,
            SimEvent::AuraApply { slot, .. } => *slot,
            SimEvent::AuraRemove { slot, .. } => *slot,
            SimEvent::Dispel { slot, .. } => *slot,
            SimEvent::HitPhase { attacker, .. } => *attacker,
            SimEvent::DamagePhase { source, .. } => *source,
            SimEvent::EnchantChance { caster, .. } => *caster,
            SimEvent::PhysEffect { attacker, .. } => *attacker,
        }
    }

    /// The spell line the filter compares, where the event has one.
    pub fn line(&self) -> Option<u16> {
        match self {
            SimEvent::Cast { line, .. }
            | SimEvent::Refresh { line, .. }
            | SimEvent::AuraApply { line, .. }
            | SimEvent::AuraRemove { line, .. }
            | SimEvent::Dispel { line, .. }
            | SimEvent::EnchantChance { line, .. } => Some(*line),
            _ => None,
        }
    }
}

// The world the current step (or a direct emission call) runs in, for the script layer's read
// families: the Lua natives are closures over the host, not over the call, so the pointer rides
// a thread-local for the call's duration. The sim is single-threaded; the pointer is only read.
thread_local! {
    static STEP_WORLD: std::cell::Cell<*const World> = const { std::cell::Cell::new(std::ptr::null()) };
}

/// The RAII guard [`World::step`] and direct-emission callers set for their duration. A nested
/// guard (an SFSF job handler inside a step) restores the previous pointer on drop, so the
/// outer guard's readers still see their world for the rest of the tick.
pub struct StepGuard {
    previous: *const World,
}

impl Drop for StepGuard {
    fn drop(&mut self) {
        STEP_WORLD.with(|w| w.set(self.previous));
    }
}

/// Set the world the read families see; restore the previous one on drop. Only the sim's own
/// thread does this.
pub fn set_step_world(world: &World) -> StepGuard {
    let previous = STEP_WORLD.with(|w| w.replace(world as *const World));
    StepGuard { previous }
}

/// Run `f` with the world of the step in flight; `None` outside one (the read families error
/// then, naming themselves).
pub fn with_current_world<T>(f: impl FnOnce(&World) -> T) -> Option<T> {
    STEP_WORLD.with(|w| {
        let ptr = w.get();
        if ptr.is_null() {
            None
        } else {
            // SAFETY: the guard only lives for the step (or the direct call), and the world
            // outlives it.
            Some(f(unsafe { &*ptr }))
        }
    })
}

/// The question a before phase asks: the point and the engine's value, as the event's own
/// payload (§1-3 "Payload") with the writable fields carrying the engine's answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Query<'a> {
    Cast {
        caster: u16,
        spell: u16,
        line: u16,
        target: Target,
        windup: u16,
    },
    Refresh {
        slot: u16,
        spell: u16,
        line: u16,
        target: u16,
        older: &'a [(u16, u16, u16)],
        verdict: u8,
        rule: u8,
    },
    Attack {
        attacker: u16,
        target: u16,
        blow: u8,
        chance: u16,
        raw: u16,
        hit: bool,
    },
    MeleeHit {
        attacker: u16,
        target: u16,
        damage: u16,
        countered: bool,
    },
    RangedHit {
        attacker: u16,
        target: u16,
        damage: u16,
    },
    Dying {
        figure: u16,
        killer: u16,
        amount: u16,
        blow: Blow,
    },
    WorkerEnter {
        building: u16,
        figure: u16,
        player: u16,
    },
    AuraApply {
        slot: u16,
        spell: u16,
        line: u16,
        caster: u16,
        target: u16,
        run: u32,
    },
    Dispel {
        slot: u16,
        spell: u16,
        line: u16,
        target: u16,
        white: bool,
        ends: bool,
    },
    /// `hit.phase1..4` (SFSF linkOnHitHandler): a blow's on-hit chain, one question per phase
    /// in the fixed order 1..4; `damage` is what the previous phase left. The four engine
    /// phases are not all modelled here, so all four fire at the same point (SFSF-COMPAT 5).
    HitPhase {
        phase: u8,
        attacker: u16,
        target: u16,
        damage: u16,
        blow: Blow,
    },
    /// `damage.phase` (SFSF linkDealDamageHandler): a spell blow's amount before it is applied.
    DamagePhase {
        source: u16,
        target: u16,
        amount: u16,
    },
    /// `enchant.chance` (SFSF linkEnchantChanceHandler): the weapon-enchant proc's chance, before
    /// the roll. A handler returns the chance it wants on SFSF's 0..10000 scale (`10000` = always
    /// procs); the engine rule is `dex * 5 + int * 5 + 500` (`combat::enchant_chance`, the SFSF
    /// default handler). The line lets a registration answer for its own enchant only.
    EnchantChance {
        caster: u16,
        target: u16,
        spell: u16,
        line: u16,
        chance: u16,
    },
    /// `phys.effect` (SFSF linkPhysEffectHandler): a physical projectile lands.
    PhysEffect {
        attacker: u16,
        target: u16,
        damage: u16,
    },
}

impl Query<'_> {
    /// The event id this question belongs to.
    pub fn id(&self) -> u8 {
        match self {
            Query::Cast { .. } => id::FIGURE_CAST,
            Query::Refresh { .. } => id::SPELL_REFRESH,
            Query::Attack { .. } => id::FIGURE_ATTACK,
            Query::MeleeHit { .. } => id::FIGURE_MELEE_HIT,
            Query::RangedHit { .. } => id::FIGURE_RANGED_HIT,
            Query::Dying { .. } => id::FIGURE_DYING,
            Query::WorkerEnter { .. } => id::BUILDING_WORKER_ENTER,
            Query::AuraApply { .. } => id::AURA_APPLY,
            Query::Dispel { .. } => id::SPELL_DISPEL,
            Query::HitPhase { phase, .. } => id::HIT_PHASE1 + *phase - 1,
            Query::DamagePhase { .. } => id::DAMAGE_PHASE,
            Query::EnchantChance { .. } => id::ENCHANT_CHANCE,
            Query::PhysEffect { .. } => id::PHYS_EFFECT,
        }
    }
}

/// What the before handlers decided (`EVENTS-01` §4.2: each handler sees what the last returned).
/// The default is "no change": every field `None`, both flags false.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    /// `false` from a handler: the step is cancelled where the spec allows it.
    pub cancel: bool,
    /// `figure.attack` `raw`, `figure.melee_hit`/`figure.ranged_hit` `damage`.
    pub amount: Option<u16>,
    /// `figure.attack` `hit`.
    pub hit: Option<bool>,
    /// `spell.refresh` `verdict` ([`VERDICT_KEEP`] and friends).
    pub verdict: Option<u8>,
    /// `spell.dispel` `ends`.
    pub ends: Option<bool>,
    /// `figure.cast` `windup_ticks` (>= 1).
    pub windup: Option<u16>,
    /// `figure.dying` `survive`: the blow is undone and no death runs this tick.
    pub survive: bool,
    /// `figure.dying` `survive = {life = n}`: the life the figure is restored to (0 = the flag form,
    /// one point). Clamped to 1..=life.max where it is applied.
    pub survive_life: u16,
}

impl Answer {
    pub const NONE: Answer = Answer {
        cancel: false,
        amount: None,
        hit: None,
        verdict: None,
        ends: None,
        windup: None,
        survive: false,
        survive_life: 0,
    };
}

/// What the script layer implements: the before phases of the ids inside `sf-game`. Default
/// methods keep a host that only wants the after phase (or a test fixture) trivial.
pub trait EventHook {
    /// The ids that have a `before` handler. A bit clear costs no call.
    fn before_mask(&self) -> EventMask {
        EventMask::NONE
    }

    /// Ask the before handlers. The answer folds their returns; `EVENTS-01` §4.4 makes a before
    /// handler unable to raise events, so this is a pure question.
    fn before(&mut self, query: &Query<'_>) -> Answer {
        let _ = query;
        Answer::NONE
    }
}

/// The emission side of the bus: what rides on [`crate::handlers::Handlers`].
#[derive(Default)]
pub struct ScriptEvents {
    /// Ids with an after handler: their records are built into [`Self::after`].
    watched: EventMask,
    /// Ids with a before handler.
    before: EventMask,
    hook: Option<Box<dyn EventHook>>,
    /// After-phase records since the last drain, in emission order (`EVENTS-01` §4.3).
    after: Vec<SimEvent>,
    /// The life the last `figure.dying` `survive` asked for (0 = one point).
    survive_life: u16,
    /// The hit roll noted for the next `figure.attack` record.
    roll: u16,
    /// The reason each recently ended slot gave, with the tick (read by the pump's diff).
    end_reasons: std::collections::BTreeMap<u16, (u8, u64)>,
    /// Figures a mod kept alive, with the tick: at most one `survive` per figure per tick.
    survive_marks: Vec<(u16, u64)>,
}

impl crate::sync::SyncHash for ScriptEvents {
    fn sync_hash(&self, h: &mut crate::sync::SyncHasher) {
        let ScriptEvents {
            // The host's subscriptions and hook object: configuration of the host (the Lua side
            // hashes with its own state), not world state.
            watched: _watched,
            before: _before,
            hook: _hook,
            // Output buffer (Subsystem::Outputs): the host drains it.
            after: _after,
            survive_life,
            roll,
            end_reasons,
            survive_marks,
        } = self;
        h.u16(*survive_life);
        h.u16(*roll);
        h.debug(end_reasons);
        h.debug(survive_marks);
    }

    fn sync_outputs(&self, h: &mut crate::sync::SyncHasher) {
        h.debug(&self.after);
    }
}

impl ScriptEvents {
    /// Install the host's hook and take its before mask. Called once by the pump; `None` (a world
    /// with no script host, or a mod-free session) leaves every phase off.
    pub fn install(&mut self, hook: Option<Box<dyn EventHook>>) {
        self.before = hook.as_ref().map_or(EventMask::NONE, |h| h.before_mask());
        self.hook = hook;
    }

    /// The ids the pump wants records for (from the handlers it adopted).
    pub fn set_watched(&mut self, watched: EventMask) {
        self.watched = watched;
    }

    /// The ids this bus asks a before handler for.
    pub fn before_mask(&self) -> EventMask {
        self.before
    }

    /// Take the records of the tick, in emission order.
    pub fn take_after(&mut self) -> Vec<SimEvent> {
        std::mem::take(&mut self.after)
    }

    /// Note the hit roll of the swing about to be announced (`SimEvent::Attack` `roll`).
    pub(crate) fn note_roll(&mut self, roll: u16) {
        self.roll = roll;
    }

    /// Record why `slot` is ending (always on: one map insert, no handler needed).
    pub(crate) fn note_end(&mut self, slot: u16, reason: u8, tick: u64) {
        self.end_reasons
            .retain(|_, (_, t)| tick.saturating_sub(*t) <= 20);
        self.end_reasons.insert(slot, (reason, tick));
    }

    /// The reason `slot` ended with, if it ended in the last 20 ticks before `tick`, as its name.
    pub fn end_reason_of(&self, slot: u16, tick: u64) -> &'static str {
        match self.end_reasons.get(&slot) {
            Some((reason, at)) if tick.saturating_sub(*at) <= 20 => end_reason::name(*reason),
            _ => end_reason::name(end_reason::EXPIRED),
        }
    }

    /// Ids with an after handler, for a test.
    pub fn watched(&self) -> EventMask {
        self.watched
    }

    fn record(&mut self, event: SimEvent) {
        if self.watched.has(event.id()) {
            self.after.push(event);
        }
    }

    fn ask(&mut self, query: &Query<'_>) -> Answer {
        if !self.before.has(query.id()) {
            return Answer::NONE;
        }
        match self.hook.as_mut() {
            Some(hook) => hook.before(query),
            None => Answer::NONE,
        }
    }

    // ---- the emission points ------------------------------------------------------------

    /// Job 103 (`pre_cast`): a figure begins a cast.
    pub fn cast(
        &mut self,
        caster: u16,
        spell: u16,
        line: u16,
        target: JobTarget,
        windup: u16,
    ) -> Answer {
        let target = Target::from(target);
        let answer = self.ask(&Query::Cast {
            caster,
            spell,
            line,
            target,
            windup,
        });
        let windup = answer.windup.filter(|w| *w >= 1).unwrap_or(windup);
        self.record(SimEvent::Cast {
            caster,
            spell,
            line,
            target,
            windup,
            cancelled: answer.cancel,
        });
        answer
    }

    /// Refresh (`spells/mod.rs`): a new spell meets an older one on the same target.
    #[allow(clippy::too_many_arguments)]
    pub fn refresh(
        &mut self,
        slot: u16,
        spell: u16,
        line: u16,
        target: u16,
        older: &[(u16, u16, u16)],
        verdict: u8,
        rule: u8,
    ) -> u8 {
        let answer = self.ask(&Query::Refresh {
            slot,
            spell,
            line,
            target,
            older,
            verdict,
            rule,
        });
        let verdict = answer.verdict.unwrap_or(verdict);
        self.record(SimEvent::Refresh {
            slot,
            spell,
            line,
            target,
            older: older.to_vec(),
            verdict,
            rule,
        });
        verdict
    }

    /// The Invisibility (line 0x56) or Feign Death (0x5D) spell went on or came off.
    pub fn stealth(&mut self, figure: u16, spell: u16, hidden: bool) {
        self.record(SimEvent::Stealth {
            figure,
            spell,
            hidden,
        });
    }

    /// A blow is rolled: `figure.attack`, before the damage is derived from the roll.
    pub fn attack(
        &mut self,
        attacker: u16,
        target: u16,
        blow: u8,
        chance: u16,
        raw: u16,
        hit: bool,
    ) -> Answer {
        let answer = self.ask(&Query::Attack {
            attacker,
            target,
            blow,
            chance,
            raw,
            hit,
        });
        let roll = std::mem::take(&mut self.roll);
        self.record(SimEvent::Attack {
            attacker,
            target,
            blow,
            chance,
            raw: answer.amount.unwrap_or(raw),
            hit: answer.hit.unwrap_or(hit),
            roll,
        });
        answer
    }

    /// A melee blow connects: `figure.melee_hit`, before the damage is dealt. After it, the
    /// `hit.phase1..4` chain runs on the (possibly changed) amount, in phase order.
    pub fn melee_hit(&mut self, attacker: u16, target: u16, damage: u16, countered: bool) -> u16 {
        let answer = self.ask(&Query::MeleeHit {
            attacker,
            target,
            damage,
            countered,
        });
        let damage = answer.amount.unwrap_or(damage);
        self.record(SimEvent::MeleeHit {
            attacker,
            target,
            damage,
            countered,
        });
        self.hit_phases(attacker, target, damage, Blow::Melee)
    }

    /// The `hit.phase1..4` chain: one before-question per phase, in the fixed order, each
    /// seeing and possibly changing what the previous phase left. `None` from
    /// [`Self::hit_phases_inner`] means a phase deflected the blow.
    fn hit_phases(&mut self, attacker: u16, target: u16, damage: u16, blow: Blow) -> u16 {
        let mut damage = damage;
        for phase in 1u8..=4 {
            let answer = self.ask(&Query::HitPhase {
                phase,
                attacker,
                target,
                damage,
                blow,
            });
            if let Some(amount) = answer.amount {
                damage = amount;
            }
            self.record(SimEvent::HitPhase {
                phase,
                attacker,
                target,
                damage,
                blow,
            });
        }
        damage
    }

    /// A shot or physical effect lands: `figure.ranged_hit`. `None` = deflected (cancelled).
    pub fn ranged_hit(&mut self, attacker: u16, target: u16, damage: u16) -> Option<u16> {
        let answer = self.ask(&Query::RangedHit {
            attacker,
            target,
            damage,
        });
        let landed = !answer.cancel;
        let damage = answer.amount.filter(|_| landed).unwrap_or(damage);
        self.record(SimEvent::RangedHit {
            attacker,
            target,
            damage: if landed { damage } else { 0 },
            landed,
        });
        if !landed {
            return None;
        }
        // `hit.phase1..4` on the ranged blow (SFSF linkOnHitHandler phase 2 of the examples).
        let damage = self.hit_phases(attacker, target, damage, Blow::Ranged);
        // `phys.effect`: a physical projectile lands (after the phases; a 0 lands as no blow).
        let answer = self.ask(&Query::PhysEffect {
            attacker,
            target,
            damage,
        });
        let damage = answer.amount.unwrap_or(damage);
        self.record(SimEvent::PhysEffect {
            attacker,
            target,
            damage,
        });
        Some(damage)
    }

    /// `damage.phase`: a spell blow's amount, after the engine's damage phase and before it is
    /// applied (SFSF linkDealDamageHandler; the phase name of this point is the pre-mitigation
    /// one the examples use).
    pub fn spell_damage_phase(&mut self, source: u16, target: u16, amount: u16) -> u16 {
        let answer = self.ask(&Query::DamagePhase {
            source,
            target,
            amount,
        });
        let amount = answer.amount.unwrap_or(amount);
        self.record(SimEvent::DamagePhase {
            source,
            target,
            amount,
        });
        amount
    }

    /// `enchant.chance`: the weapon-enchant proc's chance, before the roll (SFSF
    /// linkEnchantChanceHandler). A handler returns the chance to use, 0..10000.
    pub fn enchant_chance(
        &mut self,
        caster: u16,
        target: u16,
        spell: u16,
        line: u16,
        chance: u16,
    ) -> u16 {
        let answer = self.ask(&Query::EnchantChance {
            caster,
            target,
            spell,
            line,
            chance,
        });
        let chance = answer.amount.unwrap_or(chance);
        self.record(SimEvent::EnchantChance {
            caster,
            target,
            spell,
            line,
            chance,
        });
        chance
    }

    /// The blow was fatal: `figure.dying`, before the death rules run. `true` = the mod keeps the
    /// figure alive (the caller restores it with [`World::death_survives`]).
    pub fn dying(&mut self, figure: u16, killer: u16, amount: u16, blow: Blow) -> bool {
        let answer = self.ask(&Query::Dying {
            figure,
            killer,
            amount,
            blow,
        });
        self.record(SimEvent::Dying {
            figure,
            killer,
            amount,
            blow,
            survived: answer.survive,
        });
        self.survive_life = answer.survive_life;
        answer.survive
    }

    /// A worker was assigned to a building: `building.worker_enter`. `true` = refused.
    pub fn worker_enter(&mut self, building: u16, figure: u16, player: u16) -> bool {
        let answer = self.ask(&Query::WorkerEnter {
            building,
            figure,
            player,
        });
        self.record(SimEvent::WorkerEnter {
            building,
            figure,
            player,
            cancelled: answer.cancel,
        });
        answer.cancel
    }

    /// A worker left its building: `building.worker_leave`.
    pub fn worker_leave(&mut self, building: u16, figure: u16, player: u16) {
        self.record(SimEvent::WorkerLeave {
            building,
            figure,
            player,
        });
    }

    /// A fallen building's record left the table: `building.removed`.
    pub fn building_removed(&mut self, building: u16, player: u16, kind: u8) {
        self.record(SimEvent::BuildingRemoved {
            building,
            player,
            kind,
        });
    }

    /// An aura's handler ran for `caster`: `aura.apply`; `true` = the pulse is cancelled.
    pub fn aura_apply(
        &mut self,
        slot: u16,
        spell: u16,
        line: u16,
        caster: u16,
        target: u16,
        run: u32,
    ) -> bool {
        let answer = self.ask(&Query::AuraApply {
            slot,
            spell,
            line,
            caster,
            target,
            run,
        });
        self.record(SimEvent::AuraApply {
            slot,
            spell,
            line,
            caster,
            target,
            run,
            cancelled: answer.cancel,
        });
        answer.cancel
    }

    /// A running aura stopped: `aura.remove`.
    pub fn aura_remove(&mut self, slot: u16, spell: u16, line: u16, caster: u16, target: u16) {
        self.record(SimEvent::AuraRemove {
            slot,
            spell,
            line,
            caster,
            target,
        });
    }

    /// A dispel decided on an aura: `spell.dispel`. `true` = the aura ends.
    pub fn dispel(
        &mut self,
        slot: u16,
        spell: u16,
        line: u16,
        target: u16,
        white: bool,
        ends: bool,
    ) -> bool {
        let answer = self.ask(&Query::Dispel {
            slot,
            spell,
            line,
            target,
            white,
            ends,
        });
        let ends = answer.ends.unwrap_or(ends);
        self.record(SimEvent::Dispel {
            slot,
            spell,
            line,
            target,
            white,
            ends,
        });
        ends
    }
}

impl World {
    /// The slots on `target` (other than `index`) whose line is in `lines`, as the `spell.refresh`
    /// payload's `older` list: (slot, spell, line), in slot order.
    pub(crate) fn older_slots_of(
        &self,
        target: u16,
        index: u16,
        lines: &[u16],
    ) -> Vec<(u16, u16, u16)> {
        self.handlers
            .spell_table
            .on_figure(target)
            .iter()
            .filter(|s| **s != index)
            .filter_map(|s| {
                self.handlers
                    .spell_table
                    .get(*s)
                    .filter(|sl| lines.contains(&sl.line))
                    .map(|sl| (*s, sl.spell, sl.line))
            })
            .collect()
    }

    /// The `survive` verdict of `figure.dying`: undo the blow that would have killed `figure` and
    /// provoke its killer, so the rest of the tick sees a living figure (no `Died`, no XP, no loot
    /// draw, `EVENTS-01` §4.10 item 5).
    pub(crate) fn death_survives(&mut self, figure: u16, killer: u16, life: u16) -> bool {
        let Some(f) = self.figure_mut(figure) else {
            return false;
        };
        let max = f.stats.life.max();
        // survive = {life = n} with 1 <= n <= life.max; the flag form keeps one point.
        let life = life.clamp(1, max.max(1));
        f.stats.life.used = max.saturating_sub(life);
        f.flags &= !figure_flags::DEAD;
        if killer != 0 {
            self.provoke(killer, figure, 0);
        }
        true
    }

    /// `figure.dying` for the two damage paths (EVENTS-01 4.10 item 5): ask the before handlers
    /// and apply survive ourselves. Refused (the handlers are not asked) for a figure already in
    /// the Die job or a corpse, and for a second death of the same figure in one tick. Returns
    /// whether the figure lives on.
    pub(crate) fn dying_verdict(
        &mut self,
        figure: u16,
        killer: u16,
        amount: u16,
        blow: Blow,
    ) -> bool {
        let tick = self.tick;
        let spent = self
            .figure(figure)
            .is_none_or(|f| f.job.id == crate::job::JobId::DIE || f.corpse.is_some());
        let again = self
            .handlers
            .script
            .survive_marks
            .iter()
            .any(|(f, t)| *f == figure && *t == tick);
        if spent || again || !self.handlers.script.dying(figure, killer, amount, blow) {
            return false;
        }
        let life = self.handlers.script.survive_life;
        let marks = &mut self.handlers.script.survive_marks;
        marks.retain(|(_, t)| *t == tick);
        marks.push((figure, tick));
        self.death_survives(figure, killer, life)
    }

    /// The ids a mod handler watches, for a test of the emission mask.
    pub fn event_ids_with_after_handler(&self) -> BTreeSet<u8> {
        (0u8..34)
            .filter(|id| self.handlers.script.watched().has(*id))
            .collect()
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
    use std::cell::RefCell;
    use std::rc::Rc;

    use crate::figure::Cell;
    use crate::job::JobId;
    use crate::spells::{SpellRow, SpellTarget};

    /// A hook with scripted answers, in order, that remembers what it was asked.
    struct Scripted {
        answers: Vec<Answer>,
        asked: Rc<RefCell<Vec<String>>>,
    }

    impl EventHook for Scripted {
        fn before_mask(&self) -> EventMask {
            EventMask::ALL
        }

        fn before(&mut self, q: &Query<'_>) -> Answer {
            self.asked.borrow_mut().push(format!("{q:?}"));
            if self.answers.is_empty() {
                Answer::NONE
            } else {
                self.answers.remove(0)
            }
        }
    }

    fn world() -> World {
        World::new(crate::MapGrid::flat(64), crate::JobTable::from_millis(&[]))
    }

    fn figure(owner: u16, cell: Cell) -> crate::Figure {
        let mut f = crate::Figure {
            cell,
            destination: cell,
            owner,
            unit_id: 100,
            race: 1,
            level: 1,
            ..crate::Figure::default()
        };
        f.stats.life.base = 100;
        f.stats.mana.base = 1000;
        f.stats.strength.base = 20;
        f
    }

    fn install(w: &mut World, answers: Vec<Answer>) -> Rc<RefCell<Vec<String>>> {
        let asked = Rc::new(RefCell::new(Vec::new()));
        w.handlers.script.install(Some(Box::new(Scripted {
            answers,
            asked: Rc::clone(&asked),
        })));
        asked
    }

    fn row(id: u16, line: u16) -> SpellRow {
        SpellRow {
            id,
            line,
            ..SpellRow::default()
        }
    }

    /// A row with handler parameters (`insert_row` in the specs' tests).
    fn spell_row(id: u16, line: u16, params: &[u32]) -> SpellRow {
        let mut row = row(id, line);
        for (i, p) in params.iter().enumerate().take(10) {
            row.params[i] = *p;
        }
        row
    }

    fn tick(w: &mut World, ticks: u32) {
        for _ in 0..ticks {
            w.tick += 1;
            w.step_spells();
        }
    }

    /// Audit 2026-12-12 (P2): a nested guard (an SFSF job handler inside `World::step`'s guard)
    /// must restore the outer step world on drop, not clear it - the rest of the tick's readers
    /// (the event before-handlers among them) still run under the outer guard.
    #[test]
    fn a_nested_step_guard_restores_the_outer_world() {
        let outer_world = world();
        let inner_world = world();
        let outer = set_step_world(&outer_world);
        {
            let _inner = set_step_world(&inner_world);
            let seen_inner = with_current_world(|w| std::ptr::eq(w, &inner_world));
            assert_eq!(seen_inner, Some(true), "the inner guard's world is current");
        }
        let seen_outer = with_current_world(|w| std::ptr::eq(w, &outer_world));
        assert_eq!(
            seen_outer,
            Some(true),
            "dropping the nested guard restores the outer step world"
        );
        drop(outer);
        assert!(
            with_current_world(|_| ()).is_none(),
            "no world is current outside every guard"
        );
    }

    /// Every one of the thirteen points builds its record, with the fields of `EVENTS-01` §1-3.
    #[test]
    fn every_emission_point_builds_its_record() {
        let mut w = world();
        w.handlers.script.set_watched(EventMask::ALL);
        let older = [(3u16, 7u16, 0x34u16)];
        w.handlers.script.cast(1, 2, 0x10, JobTarget::default(), 12);
        w.handlers
            .script
            .refresh(4, 5, 0x34, 6, &older, VERDICT_REPLACE, RULE_REPLACE_LINE);
        w.handlers.script.stealth(7, 8, true);
        w.handlers.script.attack(9, 10, BLOW_MELEE, 80, 21, true);
        w.handlers.script.melee_hit(9, 10, 15, false);
        w.handlers.script.ranged_hit(11, 12, 7);
        w.handlers.script.dying(13, 9, 100, Blow::Melee);
        w.handlers.script.worker_enter(20, 21, 2);
        w.handlers.script.worker_leave(20, 21, 2);
        w.handlers.script.building_removed(20, 2, 7);
        w.handlers.script.aura_apply(30, 31, 0x57, 32, 33, 1);
        w.handlers.script.aura_remove(30, 31, 0x57, 32, 33);
        w.handlers.script.dispel(34, 31, 0x57, 33, true, true);
        let events = w.handlers.script.take_after();
        // The melee and the ranged hit each carry the four `hit.phase` records now, and the
        // ranged one the `phys.effect` record (SFSF-COMPAT stage 2).
        assert_eq!(events.len(), 22, "one record per point plus the chains");
        let ids: Vec<u8> = events.iter().map(SimEvent::id).collect();
        assert_eq!(
            ids,
            [
                id::FIGURE_CAST,
                id::SPELL_REFRESH,
                id::FIGURE_STEALTH,
                id::FIGURE_ATTACK,
                id::FIGURE_MELEE_HIT,
                id::HIT_PHASE1,
                id::HIT_PHASE2,
                id::HIT_PHASE3,
                id::HIT_PHASE4,
                id::FIGURE_RANGED_HIT,
                id::HIT_PHASE1,
                id::HIT_PHASE2,
                id::HIT_PHASE3,
                id::HIT_PHASE4,
                id::PHYS_EFFECT,
                id::FIGURE_DYING,
                id::BUILDING_WORKER_ENTER,
                id::BUILDING_WORKER_LEAVE,
                id::BUILDING_REMOVED,
                id::AURA_APPLY,
                id::AURA_REMOVE,
                id::SPELL_DISPEL,
            ]
        );
        assert!(matches!(
            &events[0],
            SimEvent::Cast {
                caster: 1,
                spell: 2,
                line: 0x10,
                windup: 12,
                ..
            }
        ));
        assert!(matches!(
            &events[1],
            SimEvent::Refresh { slot: 4, spell: 5, older, verdict: VERDICT_REPLACE, .. }
                if older.len() == 1
        ));
        assert!(matches!(
            &events[5],
            SimEvent::HitPhase {
                phase: 1,
                attacker: 9,
                damage: 15,
                blow: Blow::Melee,
                ..
            }
        ));
        assert!(matches!(
            &events[14],
            SimEvent::PhysEffect {
                attacker: 11,
                target: 12,
                damage: 7
            }
        ));
        assert!(matches!(
            &events[3],
            SimEvent::Attack {
                attacker: 9,
                raw: 21,
                hit: true,
                ..
            }
        ));
        assert!(matches!(
            &events[15],
            SimEvent::Dying {
                figure: 13,
                killer: 9,
                blow: Blow::Melee,
                ..
            }
        ));
        assert!(matches!(
            &events[21],
            SimEvent::Dispel {
                ends: true,
                white: true,
                ..
            }
        ));
        assert!(
            w.handlers.script.take_after().is_empty(),
            "the queue drained"
        );
    }

    /// No handler, no record (`EVENTS-01` §0.3): a mod-free world builds nothing and its before
    /// mask is empty.
    #[test]
    fn with_no_handler_nothing_is_recorded() {
        let mut w = world();
        w.handlers.script.set_watched(EventMask::NONE);
        w.handlers.script.cast(1, 2, 0x10, JobTarget::default(), 12);
        w.handlers.script.dying(13, 9, 100, Blow::Melee);
        assert!(w.handlers.script.take_after().is_empty());
        assert_eq!(w.handlers.script.before_mask(), EventMask::NONE);
        assert!(!w.handlers.script.dying(13, 9, 100, Blow::Melee));
    }

    /// The before answers fold into the engine's value (`EVENTS-01` §4.2, §4.10 item 4).
    #[test]
    fn a_before_handler_changes_the_engine_value() {
        let mut w = world();
        w.handlers.script.set_watched(EventMask::ALL);
        let asked = install(
            &mut w,
            vec![
                Answer {
                    windup: Some(30),
                    ..Answer::NONE
                },
                Answer {
                    verdict: Some(VERDICT_STACK),
                    ..Answer::NONE
                },
                Answer {
                    amount: Some(4),
                    hit: Some(false),
                    ..Answer::NONE
                },
                Answer {
                    amount: Some(2),
                    ..Answer::NONE
                },
                Answer::NONE,
                Answer::NONE,
                Answer::NONE,
                Answer::NONE,
                Answer {
                    cancel: true,
                    ..Answer::NONE
                },
                Answer {
                    survive: true,
                    ..Answer::NONE
                },
                Answer {
                    cancel: true,
                    ..Answer::NONE
                },
                Answer {
                    cancel: true,
                    ..Answer::NONE
                },
                Answer {
                    ends: Some(false),
                    ..Answer::NONE
                },
            ],
        );
        let cast = w.handlers.script.cast(1, 2, 0x10, JobTarget::default(), 12);
        assert_eq!(cast.windup, Some(30));
        let older = [(3u16, 7u16, 0x34u16)];
        let verdict =
            w.handlers
                .script
                .refresh(4, 5, 0x34, 6, &older, VERDICT_REPLACE, RULE_REPLACE_LINE);
        assert_eq!(verdict, VERDICT_STACK);
        let attack = w.handlers.script.attack(9, 10, BLOW_MELEE, 80, 21, true);
        assert_eq!(attack.amount, Some(4));
        assert_eq!(attack.hit, Some(false));
        assert_eq!(w.handlers.script.melee_hit(9, 10, 15, false), 2);
        assert_eq!(w.handlers.script.ranged_hit(11, 12, 7), None, "deflected");
        assert!(w.handlers.script.dying(13, 9, 100, Blow::Melee));
        assert!(w.handlers.script.worker_enter(20, 21, 2), "refused");
        assert!(w.handlers.script.aura_apply(30, 31, 0x57, 32, 33, 1));
        assert!(!w.handlers.script.dispel(34, 31, 0x57, 33, true, true));
        assert_eq!(
            asked.borrow().len(),
            13,
            "one question per before point plus the melee hit phases (the deflected ranged              blow asks no phases)"
        );
        assert!(
            asked.borrow()[0].contains("windup: 12"),
            "{:?}",
            asked.borrow()[0]
        );
        assert!(
            asked.borrow()[2].contains("raw: 21"),
            "{:?}",
            asked.borrow()[2]
        );
        // The records carry the folded values.
        let events = w.handlers.script.take_after();
        assert!(matches!(&events[0], SimEvent::Cast { windup: 30, .. }));
        assert!(matches!(
            &events[1],
            SimEvent::Refresh {
                verdict: VERDICT_STACK,
                ..
            }
        ));
        assert!(matches!(
            &events[8],
            SimEvent::RangedHit {
                landed: false,
                damage: 0,
                ..
            }
        ));
        assert!(matches!(&events[12], SimEvent::Dispel { ends: false, .. }));
    }

    /// `figure.cast`: a cancelled cast idles the caster, pays no mana and stamps no recast
    /// (`EVENTS-01` §1 `figure.cast`).
    #[test]
    fn a_cancelled_cast_idles_without_paying() {
        let mut w = world();
        w.handlers.spells.insert_row(row(54, 0x34));
        w.insert(1, figure(1, Cell::new(10, 10)));
        if let Some(f) = w.figure_mut(1) {
            f.job.id = JobId(103);
            f.job.action_sub = 54;
        }
        install(
            &mut w,
            vec![Answer {
                cancel: true,
                ..Answer::NONE
            }],
        );
        w.pre_cast(1);
        let f = w.figure(1).cloned().expect("the caster lives");
        assert_eq!(
            f.job.id,
            JobId::WARRIOR_NOTHING,
            "idles as on a refused cast"
        );
        assert_eq!(f.stats.mana.used, 0, "no mana paid");
        assert!(!w.handlers.recasts.contains_key(&1), "no recast stamp");
        assert!(
            w.handlers
                .events
                .iter()
                .all(|e| !matches!(e, crate::handlers::GameEvent::ManaPaid { .. })),
            "no ManaPaid record"
        );
    }

    /// `spell.end` `reason`: kept for 20 ticks per slot, `expired` otherwise.
    #[test]
    fn an_ended_slots_reason_is_kept_for_twenty_ticks() {
        let mut s = ScriptEvents::default();
        s.note_end(5, end_reason::REPLACED, 100);
        assert_eq!(s.end_reason_of(5, 110), "replaced");
        assert_eq!(s.end_reason_of(5, 130), "expired");
        assert_eq!(s.end_reason_of(6, 100), "expired");
    }

    /// `figure.dying` `survive`: the figure lives, no `Died`, and its killer is provoked.
    #[test]
    fn a_surviving_death_leaves_the_figure_alive() {
        let mut w = world();
        w.insert(1, figure(1, Cell::new(10, 10)));
        w.insert(9, figure(2, Cell::new(11, 10)));
        if let Some(f) = w.figure_mut(1) {
            f.stats.life.used = 99;
        }
        install(
            &mut w,
            vec![Answer {
                survive: true,
                ..Answer::NONE
            }],
        );
        w.deal_damage(9, 1, 100);
        let f = w.figure(1).cloned().expect("still there");
        assert!(!f.has_flag(figure_flags::DEAD), "the blow was undone");
        assert_eq!(f.stats.life.used, 99);
        assert!(
            w.handlers
                .events
                .iter()
                .all(|e| !matches!(e, crate::handlers::GameEvent::Died { .. })),
            "no death record"
        );
        let survivor = w.figure(1).cloned().expect("still there");
        assert!(
            survivor.hate.iter().any(|h| h.figure == 9),
            "the killer is recorded on the survivor"
        );
    }

    /// `figure.stealth`: Invisibility (0x56) raises a hidden record on add and a visible one when
    /// its slot ends.
    #[test]
    fn an_invisibility_spell_raises_the_stealth_records() {
        let mut w = world();
        w.handlers.script.set_watched(EventMask::ALL);
        w.handlers.spells.insert_row(row(60, 0x56));
        w.insert(1, figure(1, Cell::new(10, 10)));
        let slot = w
            .add_spell(60, SpellTarget::figure(2), SpellTarget::figure(1))
            .expect("the spell was added");
        w.spell_done(slot);
        let events = w.handlers.script.take_after();
        assert!(
            matches!(
                &events[0],
                SimEvent::Stealth {
                    figure: 1,
                    hidden: true,
                    spell: 60
                }
            ),
            "{events:?}"
        );
        assert!(
            matches!(
                &events[1],
                SimEvent::Stealth {
                    figure: 1,
                    hidden: false,
                    spell: 60
                }
            ),
            "{events:?}"
        );
    }

    /// `spell.refresh`: the engine's replace rule runs, the record names the older slot, and a
    /// handler's `stack` verdict keeps both (`EVENTS-01` §4.10 item 4).
    #[test]
    fn a_refresh_stacks_when_the_handler_says_so() {
        let mut w = world();
        w.handlers
            .spells
            .insert_row(spell_row(54, 0x34, &[14, 30000]));
        w.insert(1, figure(1, Cell::new(10, 10)));
        w.add_spell(54, SpellTarget::figure(1), SpellTarget::figure(1))
            .expect("first");
        tick(&mut w, 1);
        assert_eq!(w.handlers.spell_table.len(), 1);

        // With no handler the second cast ends the first.
        w.handlers.script.set_watched(EventMask::ALL);
        w.add_spell(54, SpellTarget::figure(1), SpellTarget::figure(1))
            .expect("second");
        tick(&mut w, 1);
        assert_eq!(w.handlers.spell_table.len(), 1, "the engine replaced");
        let events = w.handlers.script.take_after();
        let refresh = events
            .iter()
            .find_map(|e| match e {
                SimEvent::Refresh { verdict, older, .. } => Some((*verdict, older.clone())),
                _ => None,
            })
            .expect("a refresh record");
        assert_eq!(refresh.0, VERDICT_REPLACE);
        assert!(!refresh.1.is_empty(), "the older slot is named");

        // A `stack` verdict keeps the new one and the old one.
        install(
            &mut w,
            vec![Answer {
                verdict: Some(VERDICT_STACK),
                ..Answer::NONE
            }],
        );
        w.add_spell(54, SpellTarget::figure(1), SpellTarget::figure(1))
            .expect("third");
        tick(&mut w, 1);
        assert_eq!(w.handlers.spell_table.len(), 2, "stack kept both slots");
    }
}
