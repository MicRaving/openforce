// SPDX-License-Identifier: GPL-3.0-or-later
//! Single-target damage: `CGdSpellDeath`.
//!
//! Rule (`SF2-RULES-E-DAMAGE`): the amount is parameter 9 read with the spell's power; it becomes
//! one damage entry of type 7 and goes to the target through the damage pipeline
//! (`src: 0x008AF020` [decomp]: the entry is built by the packet constructor `0x0080AC80` with the
//! type argument 7 and handed to the victim by `0x0089B1A0`). The pipeline's armour step reduces
//! only type 1 (`SF2-RULES-A-ROLL`), so a type 7 entry ignores armour; there is no hit roll.

use crate::spellmem::{SpellRecord, PARAM_BOUND_A};
use crate::spells::{CastTarget, SpellEvent};
use crate::world::{EntityId, World};

/// The damage type byte of the Death spell's entry (`src: 0x008AF020` [decomp]).
pub const DEATH_TYPE: u8 = 7;

/// Start the blow on the cast's figure target.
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
    let amount = record.eval(PARAM_BOUND_A, power, 0);
    let Some((taken, killed)) =
        world.spell_damage_checked(caster, record.id, victim, DEATH_TYPE, amount)
    else {
        return;
    };
    let tick = world.tick;
    world.spells.events.push(SpellEvent::Damaged {
        tick,
        caster,
        spell: record.id,
        target: victim,
        amount: taken,
        killed,
    });
}
