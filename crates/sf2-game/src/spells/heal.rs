// SPDX-License-Identifier: GPL-3.0-or-later
//! The heal family: `CGdSpellHeal` (one figure, in range) and `CGdSpellSelfHeal` (the caster).
//!
//! Rule (`SF2-RULES-E-HEAL`): the amount is parameter 9 read with the spell's power
//! (`src: 0x008A9040`, `0x008AF140` [decomp]); it is handed to the apply routine `0x0089A510`,
//! which multiplies it by `1 + the sum of the target's healing modifiers` and changes the health
//! aspect by that, clamped to the pool (`SF2-RULES-A-APPLY`). The healing modifiers (aspects
//! queried by the apply routine) were not read: the sum is stood in by 0, so the factor is 1.

use crate::spellmem::{SpellRecord, PARAM_BOUND_A};
use crate::spells::{CastTarget, SpellEvent};
use crate::world::{EntityId, World};

/// The class that always heals its caster (`src: 0x008AF140` [decomp]: the figure the spell
/// object holds, not the command's target).
pub const SELF_HEAL: &str = "CGdSpellSelfHeal";

/// The factor on a heal: `1 + sum of the healing modifiers`; the modifiers are not read
/// (`conf: low`, `src: 0x0089A510`).
pub const HEAL_FACTOR: f32 = 1.0;

/// The figure a heal lands on.
fn healed(class: &str, caster: EntityId, target: CastTarget) -> EntityId {
    match target {
        CastTarget::Figure(t) if class != SELF_HEAL => t,
        _ => caster,
    }
}

/// Start a heal: the target gains `eval(9, power) x HEAL_FACTOR` health, up to its maximum.
pub(crate) fn start(
    world: &mut World,
    caster: EntityId,
    class: &str,
    record: &SpellRecord,
    power: f32,
    target: CastTarget,
) {
    let target = healed(class, caster, target);
    let amount = record.eval(PARAM_BOUND_A, power, 0) * HEAL_FACTOR;
    let Some(change) = world.change_health(target, amount) else {
        return;
    };
    let tick = world.tick;
    world.spells.events.push(SpellEvent::Healed {
        tick,
        caster,
        spell: record.id,
        target,
        amount: change,
    });
}
