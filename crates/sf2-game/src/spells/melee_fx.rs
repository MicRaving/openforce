// SPDX-License-Identifier: GPL-3.0-or-later
//! The six effect classes the melee commands start (`SF2-RULES-E-MELEE`, `SF2-SPELLS-MELEE`).
//!
//! A melee command of the effect-carrying family (Stun 67 / 71, Thunderstrike 259 / 281, Bleed 291,
//! Scythe 294, Frozen Blood 347, Frailty 355) runs the shared skeleton of `melee.rs`: the blow, then
//! the class the command's record builds. The original creates the class object at the payment
//! (`0x0081C2F0` reaches the dispatch `0x0085BF60`), but its effect is applied to the figures the
//! **blow reached**: the hit step builds a target descriptor per hit figure and starts the class on
//! it (`src: 0x0088F500`, the block around `0x0085BF60`), then calls each effect object's apply
//! entry with the hit figure and mode 1 (`src: 0x0088E4B0`: `slot 0x44(figure, 1)`), and the
//! follow-up handler finishes the objects it reports (`src: 0x0088E510`). OpenForce applies the
//! class in the hit step ([`World::apply_melee_fx`]) and keeps the lasting part as an
//! [`Effect`] on the world.
//!
//! What each class does, all with its own source:
//! - **Stun** (`CGdSpellStun`, `0x008B7170`; apply `0x008B7230`): the level check
//!   `target.level <= round(eval(22))`, then a **chain freeze** for
//!   `round(eval(16) x 10 x 0.001)` ticks and the attack-speed status `0x40` for the same time
//!   (`CGdSpellStunEffect`, `0x0089B670`, applies `0x40`).
//! - **Frozen Blood** (`CGdSpellBloodFreeze`, `0x0089E770`; apply `0x0089E830`): the same level
//!   check, a chain freeze for `min(150, round((power / level + eval(16) x 0.001) x 10))` ticks
//!   (the clamp is the literal 150 the code adds above `0x95`) and the same status `0x40`.
//! - **Scythe** (`CGdSpellScythe`, `0x008B6980`; apply `0x008B6A40`): like Frozen Blood without the
//!   level check.
//! - **Frailty** (`CGdSpellFrailty`, `0x008A1B70`; apply `0x008A1A90`, damage hook `0x008A1BF0`):
//!   the level check `eval(22) >= target.level`, then for `round(eval(21) x 10 x 0.001)` ticks
//!   every damage entry against the target is raised by `eval(31) %` of itself, the total raise
//!   bounded by `eval(9)` (the class's `DamageShield` field); the effect ends when the budget is
//!   spent.
//! - **Thunderstrike** (`CGdSpellThunderstrike`, `0x008B6140`; apply `0x008B61F0`): starts the
//!   **spell record at parameter 19** on the target with the caster's power for that record
//!   (`0x00856B70` builds its class, `0x008A6A50` = `CGdSpellDivineBolt`; record 21 for 259 and
//!   344 for 281).
//! - **Bleed** (`CGdSpellBleed`, `0x008B7570`; apply `0x008B7630`): starts the record at parameter
//!   19 (209, `CGdSpellBleedEffect`, `0x008BBFA0`), which applies `eval(13)` damage of type **3**
//!   `eval(11)` times, one every `round(eval(12) x 10 x 0.001)` ticks (`0x008BC400`), the first
//!   after one interval.
//!
//! The level check's operand is the figure's level (`figure +0xca`, virtual slot `0x3c`,
//! `src: 0x00812B10`; the same field `SF2-RULES-B-LEVEL` names `R`), so the classes roll no dice:
//! their chance parameter is a **level cap**, not a percent. The only draws an application costs are
//! the ones the damage pipeline itself makes (Bleed's over-time ticks), never the class.

use crate::spellmem::{SpellRecord, PARAM_BOUND_A, PARAM_PERCENT};
use crate::spells::{CastTarget, SpellEvent};
use crate::world::{EntityId, World};

/// The parameter that holds the level cap of a control class (`SF2-SPELLS-CLASSES` parameter 22).
pub const PARAM_LEVEL_CAP: u32 = 22;
/// The parameter of the duration in milliseconds (`SF2-SPELLS-CLASSES` parameter 16).
pub const PARAM_DURATION: u32 = 16;
/// The parameter that holds the record id of the spell/effect the class starts (parameter 19).
pub const PARAM_FOLLOW_UP: u32 = 19;
/// The number of over-time applications (parameter 11).
pub const PARAM_DOT_TICKS: u32 = 11;
/// The over-time interval in milliseconds (parameter 12).
pub const PARAM_DOT_INTERVAL: u32 = 12;
/// The amount of one over-time application (parameter 13).
pub const PARAM_DOT_AMOUNT: u32 = 13;

/// The attack-speed status the freeze classes put on the target (`src: 0x0089B670`: the constructor
/// of `CGdSpellStunEffect` adds `0x40` for the effect's ticks; `SF2-RULES-A-SPEED` reads the ids
/// `0x3d..=0x40`).
pub const FREEZE_STATUS: u16 = 0x40;

/// The largest chain-freeze duration in ticks: `0x008B6A40` and `0x0089E830` replace any value above
/// `0x95` (149) with the literal 150.
pub const FREEZE_TICKS_MAX: u64 = 150;

/// The damage type of Bleed's over-time ticks (`src: 0x008BC400`: the entry is built with type 3).
pub const BLEED_TYPE: u8 = 3;

/// The six effect classes (`SF2-SPELLS-MELEE`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Class {
    /// 67 / 71, `CGdSpellStun`.
    Stun,
    /// 347, `CGdSpellBloodFreeze`.
    BloodFreeze,
    /// 355, `CGdSpellFrailty`.
    Frailty,
    /// 259 / 281, `CGdSpellThunderstrike`.
    Thunderstrike,
    /// 291, `CGdSpellBleed`.
    Bleed,
    /// 294, `CGdSpellScythe`.
    Scythe,
}

/// The class a dispatch class name is, when it is one of the six.
#[must_use]
pub fn of_class(class: &str) -> Option<Class> {
    match class {
        "CGdSpellStun" => Some(Class::Stun),
        "CGdSpellBloodFreeze" => Some(Class::BloodFreeze),
        "CGdSpellFrailty" => Some(Class::Frailty),
        "CGdSpellThunderstrike" => Some(Class::Thunderstrike),
        "CGdSpellBleed" => Some(Class::Bleed),
        "CGdSpellScythe" => Some(Class::Scythe),
        _ => None,
    }
}

/// The class the command id's record builds (`src: 0x0085D378` case table; the ids of the figure
/// action switch, `src: 0x0083E980`).
#[must_use]
pub fn class_of(spell: u32) -> Option<Class> {
    match spell {
        0x43 | 0x47 => Some(Class::Stun),
        0x15B => Some(Class::BloodFreeze),
        0x163 => Some(Class::Frailty),
        0x103 | 0x119 => Some(Class::Thunderstrike),
        0x123 => Some(Class::Bleed),
        0x126 => Some(Class::Scythe),
        _ => None,
    }
}

/// What one lasting effect does.
#[derive(Debug, Clone, PartialEq)]
pub enum Kind {
    /// A chain freeze (`CGdJobChainFreeze`, `src: 0x008C8F10`: job id 0x0E, the duration at
    /// `+0x24`) plus the attack-speed status the class adds for the same ticks.
    Freeze {
        /// The status id the class puts on the target (`0x40`).
        status: u16,
    },
    /// Frailty: every damage entry against the target is raised by `percent` hundredths of itself,
    /// the raise bounded by the `budget` left (`src: 0x008A1BF0`).
    Frail {
        /// `eval(31)`: the percentage (100 = double damage).
        percent: f32,
        /// `eval(9)`: the total extra damage the effect may add before it ends.
        budget: f32,
    },
    /// Bleed: `amount` damage of type 3 every `interval` ticks, `total` times.
    Bleed {
        /// `eval(13)`: the damage of one application.
        amount: f32,
        /// `round(eval(12) x 10 x 0.001)`: the ticks between two applications.
        interval: u64,
        /// `eval(11)`: how many applications.
        total: u32,
        /// How many were made.
        applied: u32,
        /// The tick of the next application.
        next_tick: u64,
    },
}

/// One lasting melee effect on a figure.
#[derive(Debug, Clone, PartialEq)]
pub struct Effect {
    /// The command id (the class instance's record).
    pub spell: u32,
    /// Who applied it.
    pub caster: EntityId,
    /// Who carries it.
    pub target: EntityId,
    /// The tick it started.
    pub start: u64,
    /// The tick it ends (`u64::MAX` for an effect that only ends with its last application).
    pub end: u64,
    /// What it does.
    pub kind: Kind,
}

impl Effect {
    /// The status this effect grants, if any.
    #[must_use]
    pub fn status(&self) -> Option<u16> {
        match self.kind {
            Kind::Freeze { status } => Some(status),
            _ => None,
        }
    }
}

/// `round(value x 10 x 0.001)`: milliseconds to ticks, at least one (`src: 0x008B7230`).
fn ms_ticks(ms: f32) -> u64 {
    (ms * 10.0 * 0.001).round().max(1.0) as u64
}

/// The chain-freeze duration of Frozen Blood and Scythe (`src: 0x0089E830`, `0x008B6A40`):
/// `round((power / level + eval(16) x 0.001) x 10)`, clamped to [`FREEZE_TICKS_MAX`].
#[must_use]
fn freeze_ticks_with_power(record: &SpellRecord, power: f32, level: u16) -> u64 {
    let level = f32::from(level.max(1));
    let ticks = ((power / level + record.eval(PARAM_DURATION, power, 0) * 0.001) * 10.0).round();
    (ticks.max(1.0) as u64).min(FREEZE_TICKS_MAX)
}

/// Does the class's level check pass (`target.level` against `eval(22)`)?
#[must_use]
fn level_passes(record: &SpellRecord, power: f32, target_level: u16) -> bool {
    let cap = record.eval(PARAM_LEVEL_CAP, power, 0).round();
    f32::from(target_level) <= cap
}

impl World {
    /// Apply the melee command `spell`'s effect class to `target` (`src: 0x0088E4B0` step of the
    /// hit job; also the ordinary cast chain's effect, `src: 0x0085BF60`). `false` when the id is
    /// not one of the six classes or the target is not a living figure.
    pub fn apply_melee_fx(&mut self, caster: EntityId, spell: u32, target: EntityId) -> bool {
        let Some(class) =
            class_of(spell).or_else(|| crate::spells::class_of(spell).and_then(of_class))
        else {
            return false;
        };
        let power = self.cast_power(caster, spell);
        apply_class(self, caster, class, spell, power, target);
        true
    }

    /// Is `id` under a chain freeze at the current tick (`SF2-RULES-E-MELEE`)?
    #[must_use]
    pub fn is_frozen(&self, id: EntityId) -> bool {
        self.spells.effects.iter().any(|effect| {
            effect.target == id
                && matches!(effect.kind, Kind::Freeze { .. })
                && effect.end > self.tick
        })
    }

    /// The melee effects on a figure, oldest first.
    #[must_use]
    pub fn melee_effects_of(&self, id: EntityId) -> Vec<&Effect> {
        self.spells
            .effects
            .iter()
            .filter(|effect| effect.target == id)
            .collect()
    }

    /// The Frailty raise on one damage amount against `target` (`src: 0x008A1BF0`): for every
    /// active Frailty effect in application order, `min(remaining budget, amount x percent / 100)`
    /// is added and taken off the budget; an exhausted effect ends. Returns the total raise.
    pub(crate) fn frailty_raise(&mut self, target: EntityId, amount: f32) -> f32 {
        let mut raise = 0.0;
        let mut exhausted = Vec::new();
        for (index, effect) in self.spells.effects.iter_mut().enumerate() {
            if effect.target != target {
                continue;
            }
            let Kind::Frail { percent, budget } = &mut effect.kind else {
                continue;
            };
            let share = (amount * *percent * 0.01).min(*budget).max(0.0);
            *budget -= share;
            raise += share;
            if *budget <= 0.0 {
                exhausted.push(index);
            }
        }
        for index in exhausted.into_iter().rev() {
            self.spells.effects.remove(index);
        }
        raise
    }
}

/// Start the class on a target (the ordinary cast's effect entry, `src: 0x0085BF60`).
pub(crate) fn start(
    world: &mut World,
    caster: EntityId,
    record: &SpellRecord,
    power: f32,
    target: CastTarget,
) {
    let CastTarget::Figure(target) = target else {
        return;
    };
    let Some(class) = crate::spells::class_of(record.id).and_then(of_class) else {
        return;
    };
    apply_class(world, caster, class, record.id, power, target);
}

/// Apply one class the way its apply entry does (`src: 0x008B7230`, `0x0089E830`, `0x008B6A40`,
/// `0x008A1A90`, `0x008B61F0`, `0x008B7630`). The class object checks that the target is a figure
/// that can be hit (`src: 0x007EBDB0`: alive, with health, no 0x5f / 0x55 effect) before anything
/// else.
fn apply_class(
    world: &mut World,
    caster: EntityId,
    class: Class,
    spell: u32,
    power: f32,
    target: EntityId,
) {
    if !world
        .entity(target)
        .is_some_and(|e| e.alive && e.stats.is_some())
    {
        return;
    }
    let Some(def) = world.spells.table.get(spell).cloned() else {
        return;
    };
    let record = &def.record;
    let Some(level) = world
        .entity(target)
        .and_then(|e| e.stats.as_ref())
        .map(|s| s.level)
    else {
        return;
    };
    match class {
        Class::Stun => {
            if !level_passes(record, power, level) {
                return;
            }
            let ticks = ms_ticks(record.eval(PARAM_DURATION, power, 0));
            freeze(world, caster, spell, target, ticks);
        }
        Class::BloodFreeze => {
            if !level_passes(record, power, level) {
                return;
            }
            let ticks = freeze_ticks_with_power(record, power, level);
            freeze(world, caster, spell, target, ticks);
        }
        Class::Scythe => {
            let ticks = freeze_ticks_with_power(record, power, level);
            freeze(world, caster, spell, target, ticks);
        }
        Class::Frailty => {
            if !level_passes(record, power, level) {
                return;
            }
            let now = world.tick;
            let duration = ms_ticks(record.eval(0x15, power, 0));
            let effect = Effect {
                spell,
                caster,
                target,
                start: now,
                end: now + duration,
                kind: Kind::Frail {
                    percent: record.eval(PARAM_PERCENT, power, 0),
                    budget: record.eval(PARAM_BOUND_A, power, 0),
                },
            };
            world.spells.effects.push(effect);
        }
        Class::Thunderstrike => {
            let follow = record.eval(PARAM_FOLLOW_UP, power, 0).round().max(0.0) as u32;
            if follow == 0 {
                return;
            }
            // The class starts the follow-up record on the target with the caster's power for that
            // record (`src: 0x008B61F0` reads the caster's slot 0x2C, `0x00810930`), and the class
            // that record builds is `CGdSpellDivineBolt` (`0x00856B70` builds it directly; 281's
            // record 344 has no dispatch case of its own, case 0x6C). That class has no
            // interpreter, so the start is counted; once one exists the ordinary effect entry runs.
            let follow_power = world.cast_power(caster, follow);
            if crate::spells::class_of(follow)
                .and_then(crate::spells::family_of)
                .is_some()
            {
                world.start_effect(caster, follow, follow_power, CastTarget::Figure(target));
            } else {
                world.refuse_cast(caster, follow, crate::spells::SpellRefusal::ClassNotBuilt);
            }
        }
        Class::Bleed => {
            let follow = record.eval(PARAM_FOLLOW_UP, power, 0).round().max(0.0) as u32;
            let Some(def) = world.spells.table.get(follow).cloned() else {
                return;
            };
            let dot = &def.record;
            let total = dot.eval(PARAM_DOT_TICKS, power, 0).round().max(0.0) as u32;
            if total == 0 {
                return;
            }
            let interval = ms_ticks(dot.eval(PARAM_DOT_INTERVAL, power, 0));
            let now = world.tick;
            let effect = Effect {
                spell,
                caster,
                target,
                start: now,
                end: u64::MAX,
                kind: Kind::Bleed {
                    amount: dot.eval(PARAM_DOT_AMOUNT, power, 0),
                    interval,
                    total,
                    applied: 0,
                    next_tick: now + interval,
                },
            };
            // The class removes the previous effect of the same spell before it adds the new one
            // (`src: 0x008B7630` calls `0x00899E90`).
            world
                .spells
                .effects
                .retain(|e| !(e.spell == spell && e.target == target));
            world.spells.effects.push(effect);
        }
    }
}

/// The chain freeze plus the attack-speed status (`src: 0x008C8F10`, `0x0089B670`): the previous
/// effect of the same spell on the figure is removed first (`src: 0x00899E90`).
fn freeze(world: &mut World, caster: EntityId, spell: u32, target: EntityId, ticks: u64) {
    let now = world.tick;
    world
        .spells
        .effects
        .retain(|e| !(e.spell == spell && e.target == target));
    if let Some(stats) = world.entity_mut(target).and_then(|e| e.stats.as_mut()) {
        stats.statuses.insert(FREEZE_STATUS);
    }
    world.spells.effects.push(Effect {
        spell,
        caster,
        target,
        start: now,
        end: now + ticks,
        kind: Kind::Freeze {
            status: FREEZE_STATUS,
        },
    });
}

/// One tick of the lasting effects: an over-time application that is due, then the expiry of the
/// effects whose end has come (or whose target is gone).
pub(crate) fn step(world: &mut World) {
    let now = world.tick;
    let running = std::mem::take(&mut world.spells.effects);
    let mut keep = Vec::with_capacity(running.len());
    // The statuses of the freeze effects that end this tick (`src: 0x0089B670`: the status lives
    // as long as its effect object).
    let mut ended: Vec<(EntityId, u16)> = Vec::new();
    for mut effect in running {
        let alive = world
            .entity(effect.target)
            .is_some_and(|e| e.alive && e.stats.is_some());
        if !alive {
            if let Some(status) = effect.status() {
                ended.push((effect.target, status));
            }
            continue;
        }
        if let Kind::Bleed {
            amount,
            interval,
            total,
            applied,
            next_tick,
        } = &mut effect.kind
        {
            if now >= *next_tick && *applied < *total {
                let (caster, spell, target) = (effect.caster, effect.spell, effect.target);
                let mut killed = true;
                if let Some((taken, died)) = world.spell_damage(caster, target, BLEED_TYPE, *amount)
                {
                    world.spells.events.push(SpellEvent::Damaged {
                        tick: now,
                        caster,
                        spell,
                        target,
                        amount: taken,
                        killed: died,
                    });
                    killed = died;
                }
                *applied += 1;
                *next_tick = now + *interval;
                if *applied < *total && !killed {
                    keep.push(effect);
                }
                continue;
            }
            if *applied < *total {
                keep.push(effect);
                continue;
            }
            continue;
        }
        if now < effect.end {
            keep.push(effect);
        } else if let Some(status) = effect.status() {
            ended.push((effect.target, status));
        }
    }
    keep.append(&mut world.spells.effects);
    world.spells.effects = keep;
    for (target, status) in ended {
        let still_granted = world.spells.effects.iter().any(|effect| {
            effect.target == target && effect.status() == Some(status) && effect.end > now
        });
        if still_granted {
            continue;
        }
        if let Some(stats) = world.entity_mut(target).and_then(|e| e.stats.as_mut()) {
            stats.statuses.remove(&status);
        }
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_enum!(Kind {
    0 => Freeze { status: status },
    1 => Frail { percent: percent, budget: budget },
    2 => Bleed {
        amount: amount, interval: interval, total: total, applied: applied, next_tick: next_tick
    },
});
crate::codec::codec_struct!(Effect {
    spell,
    caster,
    target,
    start,
    end,
    kind
});

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::spellmem::Param;

    fn record(id: u32, params: &[(u32, u32, u32)]) -> SpellRecord {
        SpellRecord {
            id,
            params: params
                .iter()
                .map(|(id, value, kind)| Param {
                    id: *id,
                    value: *value,
                    kind: *kind,
                })
                .collect(),
        }
    }

    #[test]
    fn each_command_id_is_its_class_and_the_others_are_not() {
        // `src: 0x0083E980` + `SF2-SPELLS-MELEE`.
        assert_eq!(class_of(0x43), Some(Class::Stun));
        assert_eq!(class_of(0x47), Some(Class::Stun));
        assert_eq!(class_of(0x15B), Some(Class::BloodFreeze));
        assert_eq!(class_of(0x163), Some(Class::Frailty));
        assert_eq!(class_of(0x103), Some(Class::Thunderstrike));
        assert_eq!(class_of(0x119), Some(Class::Thunderstrike));
        assert_eq!(class_of(0x123), Some(Class::Bleed));
        assert_eq!(class_of(0x126), Some(Class::Scythe));
        assert_eq!(class_of(0x44), None, "Mighty Blow builds no effect class");
        assert_eq!(class_of(0x7D), None, "Evisceration builds no effect class");
        assert_eq!(of_class("CGdSpellStun"), Some(Class::Stun));
        assert_eq!(of_class("CGdSpellFreeze"), None, "another control class");
    }

    #[test]
    fn the_stun_duration_is_the_record_duration_in_ticks() {
        // `src: 0x008B7230`: `round(eval(16) x 10 x 0.001)`; record 67 is 6000 ms, record 71 2000.
        let stun = record(67, &[(16, 6000, 3), (22, 80, 5)]);
        assert_eq!(ms_ticks(stun.eval(PARAM_DURATION, 1.0, 0)), 60);
        let quick = record(71, &[(16, 2000, 3), (22, 125, 5)]);
        assert_eq!(ms_ticks(quick.eval(PARAM_DURATION, 1.0, 0)), 20);
    }

    #[test]
    fn the_freeze_duration_adds_the_power_share_and_caps_at_150() {
        // `src: 0x0089E830`: `round((power / level + eval(16) x 0.001) x 10)`; record 347 is 10000
        // ms and 294 is 6000 ms.
        let blood = record(347, &[(16, 10000, 3)]);
        assert_eq!(freeze_ticks_with_power(&blood, 10.0, 10), 110);
        let scythe = record(294, &[(16, 6000, 3)]);
        assert_eq!(freeze_ticks_with_power(&scythe, 0.0, 10), 60);
        assert_eq!(
            freeze_ticks_with_power(&scythe, 100_000.0, 1),
            FREEZE_TICKS_MAX,
            "the clamp above 0x95"
        );
    }

    #[test]
    fn the_level_check_compares_the_record_cap_with_the_target_level() {
        // `src: 0x008B7230`: `level <= round(eval(22))`. Parameter 22 is kind 5, so the value is
        // read as `round(v x power x power x 0.01 + 0.5)`: at power 9 record 67's 80 is a cap of
        // 65 and record 71's 125 a cap of 102.
        let stun = record(67, &[(22, 80, 5)]);
        let cap = stun.eval(PARAM_LEVEL_CAP, 9.0, 0).round() as u16;
        assert_eq!(cap, 65);
        assert!(level_passes(&stun, 9.0, cap));
        assert!(!level_passes(&stun, 9.0, cap + 1));
        let bigger = record(71, &[(22, 125, 5)]);
        let cap = bigger.eval(PARAM_LEVEL_CAP, 9.0, 0).round() as u16;
        assert_eq!(cap, 102);
        assert!(level_passes(&bigger, 9.0, cap));
    }

    #[test]
    fn the_frailty_amounts_are_read_with_the_power() {
        // `src: 0x008A1A90`: percent = eval(31) (kind 3), budget = eval(9) (kind 1 = value x power).
        let frailty = record(355, &[(9, 150, 1), (31, 100, 3), (21, 20000, 3)]);
        assert_eq!(frailty.eval(PARAM_PERCENT, 3.0, 0), 100.0);
        assert_eq!(frailty.eval(PARAM_BOUND_A, 3.0, 0), 450.0);
        assert_eq!(ms_ticks(frailty.eval(0x15, 1.0, 0)), 200);
    }
}
