// SPDX-License-Identifier: GPL-3.0-or-later
//! The essences and almightinesses, and Mutation (SPELL-01-T2 "Essences").

use super::{alive, key, ms_to_ticks, slot_flags, HAS_SPELLS, REMEDILESS_LINE};
use crate::combat::{reduced_damage, DamageModifiers};
use crate::effects::kind as fx;
use crate::stats::AttributeId;
use crate::world::World;

/// The job of the almightiness's mental part (0x0072F050) and of its burn (0x0072ECA0); the
/// essences' are 138 and 140.
const MENTAL_ALMIGHTINESS: u16 = 139;
const ELEMENTAL_ALMIGHTINESS: u16 = 141;

/// The four keys Mutation keeps its factors under (0x0A, 0x27, 0x2B, 0x2C).
const MUTATION_KEYS: [u8; 4] = [
    key::STAT_MODIFIER,
    key::STAT_MODIFIER_2,
    key::STAT_MODIFIER_3,
    key::STAT_MODIFIER_4,
];

/// The attributes each Mutation factor scales (0x00740E60, in the order it changes them).
const MUTATION_GROUPS: [&[AttributeId]; 4] = [
    &[
        AttributeId::ResistFire,
        AttributeId::FightSpeed,
        AttributeId::Intelligence,
        AttributeId::Stamina,
    ],
    &[
        AttributeId::ResistIce,
        AttributeId::CastSpeed,
        AttributeId::Wisdom,
    ],
    &[
        AttributeId::ResistBlack,
        AttributeId::WalkSpeed,
        AttributeId::Charisma,
        AttributeId::Dexterity,
    ],
    &[
        AttributeId::ResistMind,
        AttributeId::Strength,
        AttributeId::Agility,
    ],
];

/// The byte change of one attribute under a factor (0x00740E60): `(base * factor / 100) -
/// base`, both as the engine's bytes.
fn mutation_delta(base: u16, factor: u32) -> i32 {
    let scaled = ((u32::from(base) * factor / 100) & 0xFF) as u8 as i8;
    let own = (base & 0xFF) as u8 as i8;
    i32::from(scaled.wrapping_sub(own))
}

impl World {
    /// Black essence / almightiness (0x00737450, 0x0072E730): the first run provokes and rolls;
    /// a hit lasts another `Params[4]` ms (a hit record as long), deals `Params[0]`, heals the
    /// caster `Params[1]` % of what it dealt and lowers agility by `Params[2]` and fight speed by `Params[3]`;
    /// a resist ends the spell without a record. The second run restores the two.
    pub(super) fn leech(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        if slot.get(key::AUX_TICKS) != 0 {
            self.undo_leech(&row, target);
            self.spell_done(index);
            return;
        }
        self.spell_aggro(caster, target);
        if self.resist_roll(&slot, target) {
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_done(index);
            return;
        }
        let lasts = u16::try_from(ms_to_ticks(row.param(4))).unwrap_or(u16::MAX);
        let to_do = self.set_to_do(index, lasts, true);
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, u32::from(to_do));
        self.add_key(index, key::AUX_TICKS, 1);
        let damage = row.param16(0);
        self.push_resolved(caster, target, slot.spell, false, damage);
        let damage = self.deal_cast_damage(index, caster, target, damage);
        let gain = (u32::from(damage) * row.param(1) / 100) as u16;
        if self.figure(caster).is_some_and(alive) {
            self.heal(caster, caster, gain);
        }
        let (agi, fight) = (byte(row.param(2)), byte(row.param(3)));
        self.buff(target, AttributeId::Agility, -agi);
        self.buff(target, AttributeId::FightSpeed, -fight);
    }

    pub(super) fn undo_leech(&mut self, row: &super::SpellRow, target: u16) {
        self.buff(target, AttributeId::Agility, byte(row.param(2)));
        self.buff(target, AttributeId::FightSpeed, byte(row.param(3)));
    }

    /// White essence / almightiness (0x00738000, 0x0072F330): the first run (after Refresh) lasts
    /// another `Params[4]` ms (shown as long), marks the target (flags 0x60, slot flags 6), heals
    /// it by the caster's power of `Params[0]` unless it is under Remediless, and raises dexterity
    /// by `Params[2]` and fight speed by `Params[3]`; a blow on it fires the thorn spell
    /// `Params[1]` back (the damage phase). The second run takes it all back.
    pub(super) fn sanctify(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        if slot.get(key::AUX_TICKS) != 0 {
            self.let_go(
                index,
                target,
                slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE | slot_flags::CHECK_SPELLS_BEFORE_JOB2,
            );
            self.undo_sanctify(&row, target);
            self.spell_done(index);
            return;
        }
        if !self.refresh(index) {
            self.spell_done(index);
            return;
        }
        let lasts = u16::try_from(ms_to_ticks(row.param(4))).unwrap_or(u16::MAX);
        let to_do = self.set_to_do(index, lasts, true);
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, u32::from(to_do));
        self.or_figure_flags(target, super::SHIELDED | HAS_SPELLS);
        self.or_slot_flags(
            index,
            slot_flags::CHECK_SPELLS_BEFORE_JOB2 | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
        );
        if !self.has_spell_line(target, REMEDILESS_LINE) {
            let amount = self.power(caster, &row, 0);
            self.heal(caster, target, amount);
        }
        self.buff(target, AttributeId::Dexterity, byte(row.param(2)));
        self.buff(target, AttributeId::FightSpeed, byte(row.param(3)));
        self.add_key(index, key::AUX_TICKS, 1);
        self.push_resolved(caster, target, slot.spell, false, 0);
    }

    pub(super) fn undo_sanctify(&mut self, row: &super::SpellRow, target: u16) {
        self.buff(target, AttributeId::Dexterity, -byte(row.param(2)));
        self.buff(target, AttributeId::FightSpeed, -byte(row.param(3)));
    }

    /// Mental essence / almightiness (0x00737D20, 0x0072F050): provoke, roll; a hit shows a
    /// record, deals the Shock-like curve of the target's intelligence (`Params[0]` below
    /// `Params[2]`, `Params[1]` above `Params[3]`, linear between), moves the caster's power of
    /// `Params[4]` mana (at most the target's) to the caster, and a target below level
    /// `Params[5]` (the almightiness `Params[0]`) that is not UNKILLABLE forgets the caster.
    pub(super) fn mind_essence(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        self.spell_aggro(caster, target);
        if self.resist_roll(&slot, target) {
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_done(index);
            return;
        }
        let to_do = self.handlers.spell_table.get(index).map_or(0, |s| s.to_do);
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, u32::from(to_do));
        let int = self
            .figure(target)
            .map_or(0, |f| u32::from(f.stats.intelligence.max()));
        let (low, high, bottom, top) = (row.param(0), row.param(1), row.param(2), row.param(3));
        let damage = if int > top {
            high
        } else if int < bottom {
            low
        } else {
            let span = top.saturating_sub(bottom).max(1);
            ((int - bottom) * 1000 / span) * high.saturating_sub(low) / 1000 + low
        };
        let damage = (damage & 0xFFFF) as u16;
        self.push_resolved(caster, target, slot.spell, false, damage);
        self.deal_cast_damage(index, caster, target, damage);
        let drained = (self.power(caster, &row, 4)).min(self.mana_now(target));
        self.change_mana_used(target, i32::from(drained));
        if caster != 0 && self.figure(caster).is_some_and(alive) {
            self.change_mana_used(caster, -i32::from(drained));
        }
        // The almightiness (0x0072F050) reads the level out of the parameter of the low damage.
        let below = row.param(if slot.job == MENTAL_ALMIGHTINESS {
            0
        } else {
            5
        });
        let forgets = self
            .figure(target)
            .is_some_and(|t| u32::from(t.level) < below && t.flags & super::mind::UNKILLABLE == 0);
        if forgets {
            self.drop_hate(target, caster);
        }
        self.spell_done(index);
    }

    /// The elemental essences' burn (0x007379C0, 0x0072ECA0): the first run provokes and rolls;
    /// a hit lasts another `Params[6]` ms (shown as long) and deals `Params[2] + Params[0]` plus the
    /// caster's physical damage of `Params[4]` (0x007177D0); then every `Params[6]` ms
    /// `Params[3] + Params[1]` while the count is below `Params[5]` (the last one ends it). A
    /// resist shows for 10 ticks, and so does each later burn of the almightiness.
    pub(super) fn elemental_essence(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let every = u16::try_from(ms_to_ticks(row.param(6))).unwrap_or(u16::MAX);
        let n = self.add_key(index, key::AUX_TICKS, 1);
        if n == 1 {
            self.spell_aggro(caster, target);
            if self.resist_roll(&slot, target) {
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
                self.push_resolved(caster, target, slot.spell, true, 0);
                self.spell_done(index);
                return;
            }
            let to_do = self.set_to_do(index, every, true);
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, u32::from(to_do));
            let base = (row.param(2).wrapping_add(row.param(0)) & 0xFFFF) as u16;
            let physical = match (self.figure(caster), self.figure(target)) {
                (Some(c), Some(t)) => reduced_damage(
                    c,
                    t,
                    row.param16(4),
                    DamageModifiers {
                        sharpness: 0,
                        blunt: 100,
                        slash: 100,
                    },
                    false,
                ),
                _ => 0,
            };
            // The set's roll doubles the magic alone; the physical part comes on top.
            let damage = self.cast_double(index, caster, base).wrapping_add(physical);
            self.push_resolved(caster, target, slot.spell, false, damage);
            self.deal_spell_damage(caster, target, damage, false);
            return;
        }
        let mut damage = (row.param(3).wrapping_add(row.param(1)) & 0xFFFF) as u16;
        if slot.get(key::DOUBLE_DAMAGE) == 1 {
            damage = damage.wrapping_mul(2);
        }
        let last = n >= row.param(5);
        if !last {
            self.set_to_do(index, every, false);
        }
        if slot.job == ELEMENTAL_ALMIGHTINESS {
            self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, target, 10);
        }
        self.deal_spell_damage(caster, target, damage, true);
        if last {
            self.spell_done(index);
        }
    }

    /// Mutation (0x00740E60): the first run draws four factors `Params[1] + roll(Params[2] -
    /// Params[1])`, rolls the resist (a resist shows for 25 ticks); a hit (after Refresh) lasts
    /// another `Params[0]` ms (shown as long), provokes, keeps the factors and moves each
    /// attribute of [`MUTATION_GROUPS`] to its base times its factor. The second run moves them
    /// back.
    pub(super) fn mutation(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        if slot.get(key::AUX_TICKS) != 0 {
            self.undo_mutation(&slot, target);
            self.spell_done(index);
            return;
        }
        let span = u16::try_from(row.param(2).saturating_sub(row.param(1))).unwrap_or(u16::MAX);
        let mut factors = [0u32; 4];
        for f in &mut factors {
            *f = u32::from(self.rng.draw(span)) + row.param(1);
        }
        if self.resist_roll(&slot, target) {
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 25);
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_done(index);
            return;
        }
        if !self.refresh(index) {
            self.spell_done(index);
            return;
        }
        let lasts = u16::try_from(ms_to_ticks(row.param(0))).unwrap_or(u16::MAX);
        let to_do = self.set_to_do(index, lasts, true);
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, u32::from(to_do));
        self.add_key(index, key::AUX_TICKS, 1);
        self.spell_aggro(caster, target);
        for (k, f) in MUTATION_KEYS.iter().zip(factors) {
            self.set_key(index, *k, f & 0xFFFF);
        }
        for (group, factor) in MUTATION_GROUPS.iter().zip(factors) {
            for stat in group.iter() {
                let base = self.figure(target).map_or(0, |t| t.stats.get(*stat).base);
                self.buff(target, *stat, mutation_delta(base, factor));
            }
        }
        self.note(
            &slot,
            target,
            "first factor %",
            i64::from(factors[0]),
            "Params[1] + roll(Params[2] - Params[1])",
        );
        self.push_resolved(caster, target, slot.spell, false, 0);
    }

    pub(super) fn undo_mutation(&mut self, slot: &super::SpellSlot, target: u16) {
        for (group, k) in MUTATION_GROUPS.iter().zip(MUTATION_KEYS) {
            let factor = slot.get(k);
            for stat in group.iter() {
                let base = self.figure(target).map_or(0, |t| t.stats.get(*stat).base);
                self.buff(target, *stat, -mutation_delta(base, factor));
            }
        }
    }
}

/// A row number as the engine's signed byte.
fn byte(v: u32) -> i32 {
    i32::from((v & 0xFF) as u8 as i8)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mutation_moves_an_attribute_to_its_scaled_base() {
        // Base 20 at 57 %: 11 - 20 = -9; at 117 %: 23 - 20 = +3.
        assert_eq!(mutation_delta(20, 57), -9);
        assert_eq!(mutation_delta(20, 117), 3);
    }
}
