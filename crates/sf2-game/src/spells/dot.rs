// SPDX-License-Identifier: GPL-3.0-or-later
//! Damage over time: `CGdSpellFireBallDOT`.
//!
//! Rule (`SF2-RULES-E-DOT`, `SF2-SPELLS-DOT`): parameter 11 is the number of applications, 12 the
//! interval in milliseconds, 13 the amount of each, all read with the spell's power. The effect
//! applies once when it starts, counts the application, and while the count is below 11 schedules
//! the next one `round(12 x 10 x 0.001)` ticks later; at 11 it ends (`src: 0x008A7230`,
//! `0x008A7400` [decomp]). The damage entry's type is 4 for this class (`src: 0x008A7230`: the
//! packet constructor's type argument); a victim that is gone ends the effect.

use crate::spellmem::SpellRecord;
use crate::spells::{CastTarget, SpellEvent};
use crate::world::{EntityId, World};

/// Parameter id of the number of applications.
pub const PARAM_TICKS: u32 = 11;
/// Parameter id of the interval in milliseconds.
pub const PARAM_INTERVAL: u32 = 12;
/// Parameter id of the amount per application.
pub const PARAM_AMOUNT: u32 = 13;
/// The damage type byte of this class's entry (`src: 0x008A7230` [decomp]).
pub const FIRE_TYPE: u8 = 4;

/// One running over-time effect.
#[derive(Debug, Clone, PartialEq)]
pub struct Dot {
    /// The spell record.
    pub spell: u32,
    /// Who cast it.
    pub caster: EntityId,
    /// Who suffers it.
    pub target: EntityId,
    /// The damage type byte.
    pub kind: u8,
    /// The amount of each application.
    pub amount: f32,
    /// How many applications in all.
    pub total: u32,
    /// How many were made.
    pub applied: u32,
    /// The ticks between two applications.
    pub interval: u64,
    /// The tick of the next application.
    pub next_tick: u64,
}

/// Start the effect on the cast's figure target and make its first application.
pub(crate) fn start(
    world: &mut World,
    caster: EntityId,
    record: &SpellRecord,
    power: f32,
    target: CastTarget,
) {
    let CastTarget::Figure(victim) = target else {
        return;
    };
    let total = record.eval(PARAM_TICKS, power, 0).round().max(0.0) as u32;
    let interval = (record.eval(PARAM_INTERVAL, power, 0) * 10.0 * 0.001)
        .round()
        .max(1.0) as u64;
    let dot = Dot {
        spell: record.id,
        caster,
        target: victim,
        kind: FIRE_TYPE,
        amount: record.eval(PARAM_AMOUNT, power, 0),
        total,
        applied: 0,
        interval,
        next_tick: world.tick,
    };
    if total == 0 {
        return;
    }
    let mut dot = dot;
    if apply(world, &mut dot) {
        world.spells.dots.push(dot);
    }
}

/// One application; `true` while the effect goes on.
fn apply(world: &mut World, dot: &mut Dot) -> bool {
    // Every tick runs the class's immunity and resist check again, as the original's shared
    // receive does (`src: 0x008CED70` passes the resist kind 3, `SF2-RULES-E-RESIST`).
    let Some((taken, killed)) =
        world.spell_damage_checked(dot.caster, dot.spell, dot.target, dot.kind, dot.amount)
    else {
        // A resisted tick still counts as an application (the timer moved); a target that is
        // gone ends the effect. `spell_damage_checked` returns `None` for both, and a dead
        // target is the only case that ends it.
        let alive = world
            .entity(dot.target)
            .is_some_and(|e| e.alive && e.stats.is_some());
        if !alive {
            return false;
        }
        dot.applied += 1;
        dot.next_tick = world.tick + dot.interval;
        return dot.applied < dot.total;
    };
    let tick = world.tick;
    world.spells.events.push(SpellEvent::Damaged {
        tick,
        caster: dot.caster,
        spell: dot.spell,
        target: dot.target,
        amount: taken,
        killed,
    });
    dot.applied += 1;
    dot.next_tick = tick + dot.interval;
    dot.applied < dot.total && !killed
}

/// One tick: every effect that is due applies once.
pub(crate) fn step(world: &mut World) {
    let now = world.tick;
    let running = std::mem::take(&mut world.spells.dots);
    let mut keep = Vec::with_capacity(running.len());
    for mut dot in running {
        if now >= dot.next_tick {
            if apply(world, &mut dot) {
                keep.push(dot);
            }
        } else {
            keep.push(dot);
        }
    }
    keep.append(&mut world.spells.dots);
    world.spells.dots = keep;
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Dot {
    spell,
    caster,
    target,
    kind,
    amount,
    total,
    applied,
    interval,
    next_tick,
});
