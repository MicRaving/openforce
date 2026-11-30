// SPDX-License-Identifier: GPL-3.0-or-later
//! The warrior abilities that act on a group or on life (SPELL-01-T2 "Abilities"): War Cry,
//! Patronize, Endurance, Benefactions, Boons, and the spell items the engine puts into the spell
//! book when a combat ability is trained (SPELL-01-26).

use super::{alive, key, ms_to_ticks, slot_flags, valid_spell_target, HAS_SPELLS, REMEDILESS_LINE};
use crate::effects::kind as fx;
use crate::world::World;

/// The record length of a group ability's marks (0x0072DF90: 100 ticks).
const GROUP_MARK_TICKS: u32 = 100;

/// The combat arts the engine learns by itself: `(ability, ability level, spell item)`.
///
/// A level-up that trains a combat ability installs the art of every level reached into the
/// hero's spell book (page 9); the memory and the spell bar do not change (the player still
/// memorises it). Read from the engine's switch at 0x00624630: ability 1 (light combat) grants
/// items 3211/3212/3213/3214/7315/7316 at levels 1/2/4/6/14/17, ability 2 (heavy combat)
/// 3207/3208/3209/3210/7315/7314 and ability 3 (ranged) 3215/3212/3216/3217/7315/7316. The
/// magic schools (abilities 4..7) have no entry: a spell there must be found or bought.
pub const COMBAT_ART_ITEMS: [(u8, u8, u16); 18] = [
    (1, 1, 3211),
    (1, 2, 3212),
    (1, 4, 3213),
    (1, 6, 3214),
    (1, 14, 7315),
    (1, 17, 7316),
    (2, 1, 3207),
    (2, 2, 3208),
    (2, 4, 3209),
    (2, 6, 3210),
    (2, 14, 7315),
    (2, 17, 7314),
    (3, 1, 3215),
    (3, 2, 3212),
    (3, 4, 3216),
    (3, 6, 3217),
    (3, 14, 7315),
    (3, 17, 7316),
];

/// The spell item the engine adds when a combat ability reaches `level` (0x00624630).
pub fn combat_art_item(ability: u8, level: u8) -> Option<u16> {
    COMBAT_ART_ITEMS
        .iter()
        .find(|(a, l, _)| *a == ability && *l == level)
        .map(|(_, _, item)| *item)
}

impl World {
    /// War Cry (0x0072DF90), Patronize (0x0072CF60), Endurance (0x0072CB90): the first run marks
    /// the slot's target with a record of 100 ticks, the slot (flag 2) and the caster (flag 0x20)
    /// for `Params[0]` ms; up to `Params[2]` friends of the caster within `Params[3]` of the
    /// target that do not carry `line` yet (and, for War Cry and Endurance, are valid targets) get
    /// a record of 100 ticks, flag 0x20 and the spell. The second run lets them all go. What the
    /// marks do to blows is the on-hit phase (`damage.rs`).
    pub(super) fn group_ability(&mut self, index: u16, line: u16, needs_valid: bool) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let Some(row) = self.handlers.spells.row(slot.spell).cloned() else {
            self.spell_done(index);
            return;
        };
        if slot.target.kind != 1 {
            self.spell_done(index);
            return;
        }
        if self.add_key(index, key::AUX_TICKS, 1) != 1 {
            for f in self.handlers.spell_table.holders(index) {
                self.let_go(index, f, slot_flags::CHECK_SPELLS_BEFORE_JOB2);
                self.handlers.spell_table.unlink(f, index);
            }
            self.spell_done(index);
            return;
        }
        let Some(centre_figure) = slot.target.figure_index() else {
            self.spell_done(index);
            return;
        };
        let Some(centre) = self.figure(centre_figure).map(|f| f.cell) else {
            self.spell_done(index);
            return;
        };
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, centre_figure, GROUP_MARK_TICKS);
        self.or_slot_flags(index, slot_flags::CHECK_SPELLS_BEFORE_JOB2);
        let lasts = u16::try_from(ms_to_ticks(row.param(0))).unwrap_or(u16::MAX);
        self.set_to_do(index, lasts, false);
        self.or_figure_flags(caster, HAS_SPELLS);
        let mut count = 0u32;
        for f in self.figures_within(centre, row.param16(3)) {
            if f == caster {
                continue;
            }
            let fits = match (self.figure(f), self.figure(caster)) {
                (Some(t), Some(c)) => {
                    alive(t) && self.friends(t, c) && (!needs_valid || valid_spell_target(t))
                }
                _ => false,
            };
            if !fits || self.has_spell_line(f, line) {
                continue;
            }
            count += 1;
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, GROUP_MARK_TICKS);
            self.link_spell(f, index);
            if count >= row.param(2) {
                break;
            }
        }
        self.note(
            &slot,
            caster,
            "marked friends",
            i64::from(count),
            "at most Params[2]",
        );
    }

    /// Benefactions (0x0072C090): the target, unless under Remediless and when hurt, gets back
    /// `Params[0]` % of its life (at most what it lacks), shown for 10 ticks; then each friend of
    /// it within `Params[2]` that is not under Remediless counts, and a hurt one is healed the
    /// same way, until `Params[1]` have been counted.
    pub(super) fn benefactions(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        self.heal_share(caster, &slot, target, row.param(0));
        let Some(centre) = self.figure(target).cloned() else {
            self.spell_done(index);
            return;
        };
        let mut counted = 0u32;
        for f in self.figures_within(centre.cell, row.param16(2)) {
            if f == target {
                continue;
            }
            let friend = self
                .figure(f)
                .is_some_and(|t| alive(t) && self.friends(t, &centre));
            if !friend {
                continue;
            }
            if !self.has_spell_line(f, REMEDILESS_LINE) {
                counted += 1;
                self.heal_share(caster, &slot, f, row.param(0));
            }
            if counted >= row.param(1) {
                break;
            }
        }
        self.spell_done(index);
    }

    /// Heal `pct` % of the figure's life, at most what it lacks, with a record of 10 ticks
    /// (when it is hurt and not under Remediless).
    fn heal_share(&mut self, caster: u16, slot: &super::SpellSlot, f: u16, pct: u32) {
        if self.has_spell_line(f, REMEDILESS_LINE) {
            return;
        }
        let Some(t) = self.figure(f) else { return };
        if t.stats.life.percent_left() >= 100 {
            return;
        }
        let max = u32::from(t.stats.life.max());
        let lacking = u32::from(t.stats.life.used);
        let amount = (max * pct / 100).min(lacking);
        self.spell_effect(fx::SPELL_HIT_TARGET, slot, f, 10);
        self.heal(caster, f, amount as u16);
    }

    /// Boons (0x0072C670): a hurt target not under Remediless gets back `Params[0]` % of its
    /// life (at most what it lacks), shown for 10 ticks.
    pub(super) fn boons(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        self.heal_share(caster, &slot, target, row.param(0));
        self.spell_done(index);
    }
}
