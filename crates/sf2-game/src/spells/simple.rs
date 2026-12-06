// SPDX-License-Identifier: GPL-3.0-or-later
//! The plain damage spell (`CGdSpellSimpleDamage`) and the melee special Mighty Blow.
//!
//! **Simple damage** (`SF2-RULES-E-SIMPLE`; effect routine `src: 0x008A9E10` [decomp]). The
//! record's fifth head byte is a damage-type mask. For a physical blow (type 1) a number between
//! parameter 9 and parameter 0x17, both read with the spell's power, is drawn and the victim's
//! armour is taken off it; for any other type the amount is parameter 9 alone and armour does not
//! count. Before it lands, the victim must be one that spells can hurt, its immunities to the type
//! are asked, and a resist roll on the two levels is made (`src: 0x0089A7D0`, `0x00814890`,
//! `0x008C95D0`).
//!
//! **Melee special** (`SF2-RULES-E-SPECIAL`, `SF2-RULES-E-MELEE`; command start
//! `src: 0x0083E0F0` [decomp]). Mighty Blow builds no spell object (its case is `0x6C`). The
//! command start raises the physical entries of the caster's melee attack (`SF2-RULES-B-POWER`),
//! pays mana and cooldown, and creates the melee hit job with the raised entry and no hit roll:
//! the "bonus of the next blow" is the blow of that job, and only that one. The command starts
//! themselves (Mighty Blow and its siblings) live in [`crate::melee`].

use crate::chain::ChainKind;
use crate::combat::{roll_damage, AttackEntry, PHYSICAL};
use crate::spellmem::{SpellRecord, PARAM_BOUND_A, PARAM_BOUND_B, PARAM_MANA_COST};
use crate::spells::{CastTarget, SpellDef, SpellEvent};
use crate::stats::FigureStats;
use crate::world::{EntityId, World};

/// The class of the plain damage spell (case `0x01` and `0x4D` of the dispatch).
pub const CLASS: &str = "CGdSpellSimpleDamage";

/// The command id the command start routes to the melee special of Mighty Blow
/// (`src: 0x0083E980` [decomp], the switch on the command id: `0x44` -> `0x0083E0F0`).
pub const MIGHTY_BLOW_COMMAND: u32 = 0x44;

/// Statuses under which no damage spell touches a figure (`src: 0x007EBDB0` [decomp]).
const UNTOUCHABLE: [u16; 2] = [0x5f, 0x55];

/// The damage type a record's mask byte names (`src: 0x0089A210` [decomp]): exactly one of the
/// eight bits, bit `n` giving type `n + 1`. A mask with no bit or several does no damage.
#[must_use]
pub fn damage_type(mask: u8) -> Option<u8> {
    mask.is_power_of_two()
        .then(|| mask.trailing_zeros() as u8 + 1)
}

/// The statuses that make a figure immune to a damage type (`src: 0x00814890` [decomp]).
#[must_use]
pub fn immunity_statuses(kind: u8) -> &'static [u16] {
    match kind {
        2 => &[0x55, 0x1ba],
        4 => &[0x53],
        5 => &[0x54],
        7 => &[0x52],
        _ => &[],
    }
}

/// The chance in percent that a target of level `target` resists a spell of a caster of level
/// `caster` (`src: 0x008C95D0` [decomp]): by the ratio of the two levels.
#[must_use]
pub fn resist_chance(caster: u16, target: u16) -> u8 {
    let c = f32::from(caster);
    let t = f32::from(target);
    if t <= c * 0.5 {
        0
    } else if t <= c * 0.75 {
        3
    } else if t <= c {
        10
    } else if t <= c * 1.25 {
        20
    } else if t <= c * 1.5 {
        35
    } else if t <= c * 1.75 {
        50
    } else if t <= c * 2.0 {
        70
    } else if t <= c * 2.25 {
        85
    } else {
        100
    }
}

pub(crate) fn has_any(stats: &FigureStats, ids: &[u16]) -> bool {
    ids.iter().any(|id| stats.statuses.contains(id))
}

pub(crate) fn resisted(
    world: &mut World,
    caster: EntityId,
    spell: u32,
    victim: EntityId,
    immune: bool,
) {
    let tick = world.tick;
    world.spells.events.push(SpellEvent::Resisted {
        tick,
        caster,
        spell,
        target: victim,
        immune,
    });
}
/// Start the plain damage spell on the cast's figure target.
pub(crate) fn start(
    world: &mut World,
    caster: EntityId,
    def: &SpellDef,
    power: f32,
    target: CastTarget,
) {
    let CastTarget::Figure(victim) = target else {
        return;
    };
    let spell = def.record.id;
    let Some(victim_stats) = world
        .entity(victim)
        .filter(|e| e.alive)
        .and_then(|e| e.stats.clone())
    else {
        return;
    };
    if has_any(&victim_stats, &UNTOUCHABLE) {
        resisted(world, caster, spell, victim, true);
        return;
    }
    let Some(kind) = damage_type(def.damage_mask) else {
        return;
    };
    // The physical number is drawn, and the armour taken off, before immunity and resist are
    // asked (the packet is built first, `src: 0x008A9E10`).
    let amount = if kind == PHYSICAL {
        let min = def.record.eval(PARAM_BOUND_A, power, 0);
        let max = def.record.eval(PARAM_BOUND_B, power, 0);
        (roll_damage(world.rng_mut(), min, max) - victim_stats.armour).max(0.0)
    } else {
        def.record.eval(PARAM_BOUND_A, power, 0)
    };
    if has_any(&victim_stats, immunity_statuses(kind)) {
        resisted(world, caster, spell, victim, true);
        return;
    }
    let level = world
        .entity(caster)
        .and_then(|e| e.stats.as_ref())
        .map_or(victim_stats.level, |s| s.level);
    let chance = resist_chance(level, victim_stats.level);
    if world.rng_mut().draw(100) < u16::from(chance) {
        resisted(world, caster, spell, victim, false);
        return;
    }
    let Some((taken, killed)) =
        world.spell_damage_prepared(caster, victim, kind, amount, kind == PHYSICAL)
    else {
        return;
    };
    let tick = world.tick;
    world.spells.events.push(SpellEvent::Damaged {
        tick,
        caster,
        spell,
        target: victim,
        amount: taken,
        killed,
    });
}

/// Is this record's command one the command start turns into the boosted melee blow? The record
/// must also carry the head word that sends it through the command start at all
/// (`SF2-RULES-E-SPECIAL`, `src: 0x0083ED80`).
#[must_use]
pub fn is_melee_special(def: &SpellDef) -> bool {
    def.record.id == MIGHTY_BLOW_COMMAND && def.command_start != 0
}

/// A melee special waiting for its blow: the spell and the raised attack entry the hit job holds.
#[derive(Debug, Clone, PartialEq)]
pub struct Special {
    /// The command id.
    pub spell: u32,
    /// The caster's melee entry with the bonus applied.
    pub entry: AttackEntry,
}

/// The melee special's payment (`src: 0x0081AF50` [decomp]): the cooldown is stored, then every
/// figure without the free-cast condition loses `eval(3, level)` mana, clamped at 0. Unlike
/// [`crate::spellmem::pay`] it asks for no player class and tests no sufficiency (the command's
/// check did that). Returns the mana taken and the ready tick.
pub(crate) fn pay_special(
    stats: &mut FigureStats,
    record: &SpellRecord,
    power: f32,
    now: u64,
) -> (f32, u64) {
    if stats.free_cast {
        return (0.0, now);
    }
    let recast = record.recast_ticks(power, 0);
    let ready_tick = stats
        .spells
        .start_cooldown(record.id, recast, stats.cooldown_modifier, now);
    let cost = record.eval(PARAM_MANA_COST, 0.0, stats.level);
    let before = stats.mana;
    stats.change_mana(-cost);
    (before - stats.mana, ready_tick)
}

impl World {
    /// The raised entry the running special's blow uses, taken once.
    pub(crate) fn take_special(&mut self, caster: EntityId, spell: u32) -> Option<AttackEntry> {
        let special = self.spells.specials.remove(&caster.0)?;
        (special.spell == spell).then_some(special.entry)
    }
}

/// Forget the specials whose cast chain is gone (cancelled before the blow, or the caster died).
pub(crate) fn step(world: &mut World) {
    let stale: Vec<u32> = world
        .spells
        .specials
        .iter()
        .filter(|(caster, special)| {
            !matches!(
                world.running_chain(EntityId(**caster)).map(|c| c.kind),
                Some(ChainKind::Cast { spell, .. }) if spell == special.spell
            )
        })
        .map(|(caster, _)| *caster)
        .collect();
    for caster in stale {
        world.spells.specials.remove(&caster);
    }
}

// The save format's encodings (`SF2-SAVE-CODEC`).
crate::codec::codec_struct!(Special { spell, entry });

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;
    use crate::stats::FigureClass;

    #[test]
    fn the_mask_names_the_damage_type() {
        for (bit, kind) in (0..8).zip(1..=8) {
            assert_eq!(damage_type(1 << bit), Some(kind));
        }
        assert_eq!(damage_type(0), None);
        assert_eq!(damage_type(25), None, "several bits do nothing");
    }

    #[test]
    fn resist_steps_with_the_level_ratio() {
        let expected = [
            (2, 0),
            (3, 3),
            (4, 10),
            (5, 20),
            (6, 35),
            (7, 50),
            (8, 70),
            (9, 85),
            (10, 100),
        ];
        for (target, chance) in expected {
            assert_eq!(resist_chance(4, target), chance, "level 4 on {target}");
        }
        assert_eq!(resist_chance(3, 1), 0);
        assert_eq!(resist_chance(3, 3), 10);
    }

    #[test]
    fn immunities_follow_the_type() {
        assert_eq!(immunity_statuses(7), [0x52]);
        assert_eq!(immunity_statuses(4), [0x53]);
        assert!(immunity_statuses(3).is_empty());
    }

    #[test]
    fn a_special_pays_mana_whatever_the_class_and_never_below_zero() {
        let record = SpellRecord::new(68, &[(3, 160, 4), (7, 10000, 3)]);
        let mut npc = FigureStats::from_values(100, 1000, 0, 3, FigureClass::ClassTwo);
        npc.mana = 1000.0;
        npc.spells.learn(68, 1.0);
        assert_eq!(pay_special(&mut npc, &record, 3.0, 5), (480.0, 105));
        assert_eq!(npc.mana, 520.0);
        npc.mana = 100.0;
        assert_eq!(pay_special(&mut npc, &record, 3.0, 5).0, 100.0);
        assert_eq!(npc.mana, 0.0);
        npc.free_cast = true;
        npc.mana = 900.0;
        assert_eq!(pay_special(&mut npc, &record, 3.0, 5).0, 0.0);
        assert!(!npc.spells.is_ready(68, 104) && npc.spells.is_ready(68, 105));
    }
}
