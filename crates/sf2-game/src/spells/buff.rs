// SPDX-License-Identifier: GPL-3.0-or-later
//! Simple buffs: a strength for a duration.
//!
//! Rule (`SF2-RULES-E-BUFF`): the buff classes below read parameter 9 (the strength) and parameter
//! 21 (the duration in milliseconds) when they are made, store the strength on the effect and
//! schedule its end `round(21 x 10 x 0.001)` ticks later (`src: 0x008B5FB0` Rage, and the
//! constructors of `SF2-SPELLS-CLASSES` that read exactly 9 and 21 [decomp]). What each class does
//! with the strength (an attack bonus, an armour bonus, ...) is read by other code and **not read
//! here**: the buff is recorded with its strength and expires, and a consumer reads it from
//! [`World::buffs_of`]. A second buff of the same spell on the same figure replaces the first
//! (**OpenForce's own**: the original's stacking was not read).

use crate::spellmem::{SpellRecord, PARAM_BOUND_A};
use crate::spells::{CastTarget, SpellEvent};
use crate::world::{EntityId, World};

/// The classes whose constructor reads parameters 9 and 21 and nothing more (`SF2-SPELLS-CLASSES`,
/// rows marked `H`).
pub const CLASSES: [&str; 6] = [
    "CGdSpellRage",
    "CGdSpellEdgedArmor",
    "CGdSpellCombatShooting",
    "CGdSpellBerserk",
    "CGdSpellPenetrate",
    "CGdSpellRapidFire",
];
/// Parameter id of the duration in milliseconds.
pub const PARAM_DURATION: u32 = 21;

/// One buff on a figure.
#[derive(Debug, Clone, PartialEq)]
pub struct Buff {
    /// The spell record.
    pub spell: u32,
    /// Who cast it.
    pub caster: EntityId,
    /// Who carries it.
    pub target: EntityId,
    /// Parameter 9 read with the spell's power (0 when the record has none).
    pub strength: f32,
    /// The tick it was applied.
    pub start: u64,
    /// The tick it ends.
    pub end: u64,
}

/// Put the buff on the cast's figure target (the caster when there is none).
pub(crate) fn start(
    world: &mut World,
    caster: EntityId,
    record: &SpellRecord,
    power: f32,
    target: CastTarget,
) {
    let target = match target {
        CastTarget::Figure(t) => t,
        _ => caster,
    };
    if !world.is_live_figure(target) {
        return;
    }
    let now = world.tick;
    let ticks = (record.eval(PARAM_DURATION, power, 0) * 10.0 * 0.001)
        .round()
        .max(1.0) as u64;
    let buff = Buff {
        spell: record.id,
        caster,
        target,
        strength: record.eval(PARAM_BOUND_A, power, 0),
        start: now,
        end: now + ticks,
    };
    world
        .spells
        .buffs
        .retain(|b| !(b.spell == buff.spell && b.target == buff.target));
    world.spells.events.push(SpellEvent::BuffApplied {
        tick: now,
        spell: buff.spell,
        target,
        ends: buff.end,
    });
    world.spells.buffs.push(buff);
}

/// One tick: a buff whose end has come, or whose carrier has died, is removed.
pub(crate) fn step(world: &mut World) {
    let now = world.tick;
    let all = std::mem::take(&mut world.spells.buffs);
    let mut keep = Vec::with_capacity(all.len());
    for buff in all {
        if now >= buff.end || !world.is_live_figure(buff.target) {
            world.spells.events.push(SpellEvent::BuffEnded {
                tick: now,
                spell: buff.spell,
                target: buff.target,
            });
        } else {
            keep.push(buff);
        }
    }
    keep.append(&mut world.spells.buffs);
    world.spells.buffs = keep;
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Buff {
    spell,
    caster,
    target,
    strength,
    start,
    end
});
