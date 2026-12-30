// SPDX-License-Identifier: GPL-3.0-or-later
//! Death and the dead (SPELL-01-T2 "Necro"): Raise Dead, Pestilence, Hallow, Revenge, Torture.

use super::{alive, key, ms_to_ticks, valid_spell_target, REMEDILESS_LINE};
use crate::effects::kind as fx;
use crate::figure::{figure_flags, Cell};
use crate::world::World;

/// The spell-data key of a growing disease's damage (Pestilence, key 0x0E).
const DISEASE_DAMAGE: u8 = 0x0E;

/// The race-flag bit of a race whose dead may rise (chunk 2022 `Flags` bit 4, 0x0066DB60).
const RACE_RAISABLE: u8 = 0x10;

/// The figure flag of a corpse a Revenge or a Torture has used (0x80000000, SFSF
/// `USED_FOR_REVENGE`).
pub const USED_FOR_REVENGE: u32 = 0x8000_0000;

/// The undead unit of a level (0x0066E9C0): `0x4E3 + level` up to level 30, `0x919 + level`
/// above.
pub fn raised_unit(level: u8) -> u16 {
    let base: u16 = if level > 0x1E { 0x919 } else { 0x4E3 };
    base + u16::from(level)
}

/// The level of the undead a corpse of `level` gives (0x006FF8A9): `((level * 100 + 50) *
/// Params[0]) / 10000`, at least 1.
pub fn raised_level(level: u8, power: u32) -> u8 {
    let v = (u32::from(level) * 100 + 50).wrapping_mul(power) / 10_000;
    (v as u8).max(1)
}

impl World {
    /// Raise Dead (0x00743AC0, a position spell): a record on the position; every corpse within
    /// `Params[2]` of it of the caster's owner, of a kind other than 9, 10 and 12, not raised
    /// before, of a race that is no animal and may rise, gets up as the undead of the summon
    /// table at the level of [`raised_level`] (`Params[0]`) beside it, of the corpse's owner (an
    /// ownerless caster gives it its race), with a hit of 20 ticks; corpse and riser are marked.
    pub(super) fn raise_dead(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let (Some(row), Some(at)) = (
            self.handlers.spells.row(slot.spell).cloned(),
            self.target_cell(&slot)
                .filter(|_| matches!(slot.target.kind, 4 | 5)),
        ) else {
            self.spell_done(index);
            return;
        };
        let caster = Self::caster_of(&slot);
        let Some(owner) = self.figure(caster).map(|f| f.owner) else {
            self.spell_done(index);
            return;
        };
        self.cell_effect(fx::SPELL_HIT_TARGET, &slot, at, 25);
        // Marks of freed slots go with them.
        let marks: Vec<u16> = self.handlers.spell_table.raised.iter().copied().collect();
        for m in marks {
            if self.figure(m).is_none_or(|f| f.is_free()) {
                self.handlers.spell_table.raised.remove(&m);
            }
        }
        let mut corpses = Vec::new();
        for f in self.figures_within(at, row.param16(2)) {
            let Some(c) = self.figure(f) else { continue };
            let race = c.race;
            let fits = c.has_flag(figure_flags::DEAD)
                && c.owner == owner
                && !matches!(c.job.task, 9 | 10 | 12)
                && !self.handlers.spell_table.raised.contains(&f)
                && self.handlers.spells.race_flags(race) & super::mind::RACE_ANIMAL == 0
                && self.handlers.spells.race_flags(race) & RACE_RAISABLE != 0;
            if fits {
                corpses.push(f);
            }
        }
        let race = (owner == 0).then(|| self.figure(caster).map_or(0, |f| f.race));
        for corpse in corpses {
            let Some(c) = self.figure(corpse).cloned() else {
                continue;
            };
            let Some(cell) = self.spawn_cell(c.cell, &[]) else {
                continue;
            };
            let level = raised_level(c.level, row.param(0));
            let unit = raised_unit(level);
            let Some(risen) = self.spawn_figure(unit, cell, c.owner) else {
                continue;
            };
            if let Some(r) = race {
                self.change_race(risen, r);
            }
            if let Some(f) = self.figure_mut(risen) {
                f.flags &= !crate::spawn::SPAWN_FLAG;
                f.raised = true;
            }
            if let Some(f) = self.figure_mut(corpse) {
                f.raised = true;
            }
            self.handlers.spell_table.raised.insert(corpse);
            self.handlers.spell_table.raised.insert(risen);
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, risen, 20);
            self.note(
                &slot,
                risen,
                "risen unit",
                i64::from(unit),
                "0x0066E9C0(level)",
            );
        }
        self.spell_done(index);
    }

    /// Pestilence (0x00742060): a valid target; the first run provokes and rolls; one below
    /// level `Params[4]` that fails shows a hit of 20 ticks and (after Refresh) takes `Params[0]`,
    /// which the disease keeps; every `Params[1]` ms after, the count rises and every
    /// `Params[3]`-th run the disease grows by `Params[2]`; each run deals it again with a
    /// damage tick of 15. It ends with its target (or a cure). A resist shows for 25 ticks.
    pub(super) fn pestilence(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, true) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let every = u16::try_from(ms_to_ticks(row.param(1))).unwrap_or(u16::MAX);
        if slot.get(key::AUX_TICKS) != 0 {
            let n = self.add_key(index, key::AUX_TICKS, 1);
            if row.param(3) != 0 && n.is_multiple_of(row.param(3)) {
                let grown = slot.get(DISEASE_DAMAGE).wrapping_add(row.param(2));
                self.set_key(index, DISEASE_DAMAGE, grown);
            }
            let mut damage = (self
                .handlers
                .spell_table
                .get(index)
                .map_or(0, |s| s.get(DISEASE_DAMAGE))
                & 0xFFFF) as u16;
            if slot.get(key::DOUBLE_DAMAGE) == 1 {
                damage = damage.wrapping_mul(2);
            }
            self.deal_spell_damage(caster, target, damage, true);
            self.set_to_do(index, every, false);
            self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, target, 15);
            return;
        }
        self.spell_aggro(caster, target);
        let resisted = self.resist_roll(&slot, target);
        let level = u32::from(self.figure(target).map_or(0, |f| f.level));
        if resisted || level >= row.param(4) {
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 25);
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_done(index);
            return;
        }
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 20);
        if !self.refresh(index) {
            self.spell_done(index);
            return;
        }
        self.add_key(index, key::AUX_TICKS, 1);
        self.set_key(index, DISEASE_DAMAGE, row.param(0));
        self.set_to_do(index, every, false);
        let damage = row.param16(0);
        self.note(
            &slot,
            target,
            "first damage",
            i64::from(damage),
            "Params[0]",
        );
        self.push_resolved(caster, target, slot.spell, false, damage);
        self.deal_cast_damage(index, caster, target, damage);
    }

    /// Hallow (0x0073BC60): an UNDEAD target only (a living other one shows a resist of 10). The
    /// caster's power of `Params[0]` is the damage; the first run rolls; a hit shows records of
    /// 15 (hit) and 25 (damage tick) and deals it; every `Params[1]` ms after, while the count is
    /// below `Params[2]`, a damage tick and the damage again.
    pub(super) fn hallow(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let undead = self
            .figure(target)
            .is_some_and(|t| t.has_flag(figure_flags::UNDEAD));
        if !undead {
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
            self.spell_done(index);
            return;
        }
        let damage = (self.power_of(caster, row.param(0)) & 0xFFFF) as u16;
        let every = u16::try_from(ms_to_ticks(row.param(1))).unwrap_or(u16::MAX);
        let n = self.add_key(index, key::AUX_TICKS, 1);
        if n != 1 {
            if n < row.param(2) {
                self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, target, 25);
                self.set_to_do(index, every, false);
                let mut d = damage;
                if slot.get(key::DOUBLE_DAMAGE) == 1 {
                    d = d.wrapping_mul(2);
                }
                self.deal_spell_damage(caster, target, d, true);
                return;
            }
            self.spell_done(index);
            return;
        }
        if self.resist_roll(&slot, target) {
            self.spell_aggro(caster, target);
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_done(index);
            return;
        }
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 15);
        self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, target, 25);
        self.set_to_do(index, every, false);
        self.note(
            &slot,
            target,
            "damage",
            i64::from(damage),
            "(caster charisma + 15) * Params[0] * 2 / 100",
        );
        self.push_resolved(caster, target, slot.spell, false, damage);
        self.deal_cast_damage(index, caster, target, damage);
    }

    /// The corpses of a Revenge or a Torture within `radius` of `at`, of the side `pick` takes,
    /// up to `most`, each marked used with an endless hit record; and the living figures of that
    /// side around (0x00744DC0, 0x00749F40).
    fn corpse_harvest(
        &mut self,
        slot: &super::SpellSlot,
        at: Cell,
        radius: u16,
        most: u32,
        pick: impl Fn(&World, u16) -> bool,
    ) -> (u32, Vec<u16>) {
        let mut used = 0u32;
        let mut living = Vec::new();
        for f in self.figures_within(at, radius) {
            if !pick(self, f) {
                continue;
            }
            let Some(t) = self.figure(f) else { continue };
            let dead = t.has_flag(figure_flags::DEAD);
            if dead && t.flags & USED_FOR_REVENGE == 0 {
                if used != most {
                    if let Some(t) = self.figure_mut(f) {
                        t.flags |= USED_FOR_REVENGE;
                    }
                    self.spell_effect(fx::SPELL_HIT_TARGET, slot, f, 0);
                    used += 1;
                }
            } else if !dead {
                living.push(f);
            }
        }
        (used, living)
    }

    /// Revenge (0x00744DC0, a position spell): within `Params[0]` of the position, the figures of
    /// the caster's owner: up to `Params[1]` unused corpses are used (marked, an endless hit);
    /// with `n` of them, every hurt living one not under Remediless is healed by the caster's
    /// power of `Params[2] * n` and every one short of mana gets the power of `Params[3] * n`,
    /// each with a damage-tick record of 20.
    pub(super) fn revenge(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let (Some(row), Some(at)) = (
            self.handlers.spells.row(slot.spell).cloned(),
            self.target_cell(&slot)
                .filter(|_| matches!(slot.target.kind, 4 | 5)),
        ) else {
            self.spell_done(index);
            return;
        };
        let caster = Self::caster_of(&slot);
        let owner = self.figure(caster).map_or(0xFFFF, |f| f.owner);
        let (n, living) = self.corpse_harvest(&slot, at, row.param16(0), row.param(1), |w, f| {
            w.figure(f)
                .is_some_and(|t| !t.is_free() && t.owner == owner)
        });
        let life = self.power_of(caster, row.param(2).wrapping_mul(n));
        let mana = self.power_of(caster, row.param(3).wrapping_mul(n));
        for f in living.iter().copied() {
            let hurt = self.figure(f).is_some_and(|t| t.stats.life.used != 0);
            if hurt && !self.has_spell_line(f, REMEDILESS_LINE) {
                self.heal(caster, f, (life & 0xFFFF) as u16);
                self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, f, 20);
            }
        }
        for f in living {
            if self.figure(f).is_some_and(|t| t.stats.mana.used != 0) {
                self.change_mana_used(f, -((mana & 0xFFFF) as i32));
                self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, f, 20);
            }
        }
        self.note(&slot, 0, "corpses used", i64::from(n), "at most Params[1]");
        self.spell_done(index);
    }

    /// Torture (0x00749F40, a position spell): within `Params[0]` of the position, the enemies of
    /// the caster: up to `Params[1]` unused corpses are used; with `n` of them every living enemy
    /// rolls; one that fails shows a damage tick of 20, loses `Params[3] * n` mana and takes
    /// `Params[2] * n`; one that resists shows a resist and is provoked.
    pub(super) fn torture(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let (Some(row), Some(at)) = (
            self.handlers.spells.row(slot.spell).cloned(),
            self.target_cell(&slot)
                .filter(|_| matches!(slot.target.kind, 4 | 5)),
        ) else {
            self.spell_done(index);
            return;
        };
        let caster = Self::caster_of(&slot);
        let (n, living) =
            self.corpse_harvest(&slot, at, row.param16(0), row.param(1), |w, f| {
                match (w.figure(caster), w.figure(f)) {
                    (Some(c), Some(t)) => !t.is_free() && w.enemies(c, t),
                    _ => false,
                }
            });
        let damage = (row.param(2).wrapping_mul(n) & 0xFFFF) as u16;
        let drain = (row.param(3).wrapping_mul(n) & 0xFFFF) as i32;
        for f in living {
            if !self
                .figure(f)
                .is_some_and(|t| alive(t) && valid_spell_target(t))
            {
                continue;
            }
            if self.resist_roll(&slot, f) {
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, f, 10);
                self.spell_aggro(caster, f);
                continue;
            }
            self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, f, 20);
            self.change_mana_used(f, drain);
            self.deal_spell_damage(caster, f, damage, false);
        }
        self.note(&slot, 0, "corpses used", i64::from(n), "at most Params[1]");
        self.spell_done(index);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_summon_table_and_the_raised_level() {
        assert_eq!(raised_unit(1), 0x4E4);
        assert_eq!(raised_unit(30), 0x4E3 + 30);
        assert_eq!(raised_unit(31), 0x919 + 31);
        // Level 10, Params[0] 40: (1050 * 40) / 10000 = 4.
        assert_eq!(raised_level(10, 40), 4);
        assert_eq!(raised_level(1, 40), 1);
    }
}
