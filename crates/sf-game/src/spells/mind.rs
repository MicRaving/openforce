// SPDX-License-Identifier: GPL-3.0-or-later
//! The mind spells (SPELL-01-T2 "Mind"): hypnosis, confusion, amok, the controlling spells, and
//! the spells that change a figure's hate. Every number is the row's `Params[i]` or an engine
//! constant named with its address; the rules are in `docs/spec/SPELL-01.md`.

use super::kinds::{Control, ControlTest, ControlUpkeep};
use super::{alive, key, ms_to_ticks, slot_flags, valid_spell_target, SpellTarget, HAS_SPELLS};
use crate::effects::kind as fx;
use crate::figure::{figure_flags, HateEntry};
use crate::world::World;

/// The figure flag that keeps a figure from being controlled or slain by a spell (0x1000000,
/// SFSF `UNKILLABLE`).
pub(crate) const UNKILLABLE: u32 = figure_flags::UNKILLABLE;

/// The spell every hypnosis and control adds on its target, from the target to itself: Dominate's
/// break (spell 1693 = 0x69D, job 123).
pub(crate) const DOMINATE_BREAK: u16 = 0x069D;

/// The race-flag bit of an animal (chunk 2022 `Flags` bit 3, read by 0x0066DA20).
pub const RACE_ANIMAL: u8 = 0x08;

impl World {
    // ---- shared pieces ------------------------------------------------------------------------

    /// Add `delta` to a slot's spell-data key and return the new value (0x00754350 adds; key 5
    /// is a byte).
    pub(super) fn add_key(&mut self, index: u16, k: u8, delta: u32) -> u32 {
        let Some(s) = self.handlers.spell_table.get_mut(index) else {
            return 0;
        };
        let mut v = s.get(k).wrapping_add(delta);
        if k == key::AUX_TICKS {
            v &= 0xFF;
        }
        s.xdata.insert(k, v);
        v
    }

    /// Link the slot into `figure`'s list and mark the figure (0x006F673A).
    pub(super) fn link_spell(&mut self, figure: u16, index: u16) {
        self.handlers.spell_table.link(figure, index);
        if let Some(f) = self.figure_mut(figure) {
            f.flags |= HAS_SPELLS;
        }
    }

    pub(super) fn or_figure_flags(&mut self, figure: u16, flags: u32) {
        if let Some(f) = self.figure_mut(figure) {
            f.flags |= flags;
        }
    }

    pub(super) fn or_slot_flags(&mut self, index: u16, flags: u8) {
        if let Some(s) = self.handlers.spell_table.get_mut(index) {
            s.flags |= flags;
        }
    }

    /// Take `slot_flags` off the slot and clear each paired figure flag on `figure` that no other
    /// slot on it still holds (0x0072A5A0 UNFREEZE / FREEZED, 0x0072A4F0 job check / 0x20,
    /// 0x0072A470 battle check / 0x40).
    pub(super) fn let_go(&mut self, index: u16, figure: u16, flags: u8) {
        if let Some(s) = self.handlers.spell_table.get_mut(index) {
            s.flags &= !flags;
        }
        let pairs = [
            (slot_flags::UNFREEZE, figure_flags::FREEZED),
            (slot_flags::CHECK_SPELLS_BEFORE_JOB2, HAS_SPELLS),
            (
                slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
                super::SHIELDED,
            ),
        ];
        let table = &self.handlers.spell_table;
        let mut clear = 0u32;
        for (slot_flag, figure_flag) in pairs {
            if flags & slot_flag == 0 {
                continue;
            }
            let held = table
                .on_figure(figure)
                .iter()
                .any(|i| *i != index && table.get(*i).is_some_and(|s| s.flags & slot_flag != 0));
            if !held {
                clear |= figure_flag;
            }
        }
        if let Some(f) = self.figure_mut(figure) {
            f.flags &= !clear;
        }
    }

    /// The hate `holder` has for `enemy`, 0 when it has none.
    pub(super) fn hate_of(&self, holder: u16, enemy: u16) -> u16 {
        self.figure(holder).map_or(0, |f| {
            f.hate
                .iter()
                .find(|e| e.figure == enemy && enemy != 0)
                .map_or(0, |e| e.hate)
        })
    }

    /// Set the hate `holder` has for `enemy` ([`crate::combat::replace_hate`], 0x006B6AE0 with
    /// mode 0). Forget calls it only for an entry with hate in it; Distract for every enemy that
    /// fails its roll, one without an entry included.
    pub(super) fn set_hate(&mut self, holder: u16, enemy: u16, value: u16) {
        if let Some(f) = self.figure_mut(holder) {
            crate::combat::replace_hate(f, enemy, value);
        }
    }

    /// `holder` forgets `enemy` (0x006AEB30).
    pub(super) fn drop_hate(&mut self, holder: u16, enemy: u16) {
        if let Some(f) = self.figure_mut(holder) {
            for e in f
                .hate
                .iter_mut()
                .filter(|e| e.figure == enemy && enemy != 0)
            {
                *e = HateEntry::default();
            }
        }
    }

    /// Clear the AGGROED flag of a figure whose hate table is empty (0x006AE7B0 with 4).
    fn calm_if_empty(&mut self, figure: u16) {
        if let Some(f) = self.figure_mut(figure) {
            if f.hate.iter().all(|e| e.figure == 0) {
                f.flags &= !figure_flags::AGGROED;
            }
        }
    }

    /// The target forgets every enemy that is no enemy of `side` (0x006FAB90): what a figure
    /// controlled by `side` no longer fights.
    pub(super) fn forget_friends_of(&mut self, target: u16, side: u16) {
        let entries: Vec<u16> = self
            .figure(target)
            .map(|f| {
                f.hate
                    .iter()
                    .filter(|e| e.figure != 0)
                    .map(|e| e.figure)
                    .collect()
            })
            .unwrap_or_default();
        let mut kept = false;
        for enemy in entries {
            let hostile = match (self.figure(side), self.figure(enemy)) {
                (Some(s), Some(e)) => alive(e) && self.enemies(s, e),
                _ => false,
            };
            if hostile {
                kept = true;
            } else {
                self.drop_hate(target, enemy);
            }
        }
        if !kept {
            if let Some(f) = self.figure_mut(target) {
                f.flags &= !figure_flags::AGGROED;
            }
        }
    }

    /// Every figure forgets `target` (0x006FAC2D).
    pub(super) fn everyone_forgets(&mut self, target: u16) {
        let holders: Vec<u16> = self
            .figures()
            .filter(|(_, f)| !f.is_free() && f.hate.iter().any(|e| e.figure == target))
            .map(|(i, _)| i)
            .collect();
        for h in holders {
            self.drop_hate(h, target);
            self.calm_if_empty(h);
        }
    }

    /// Add Dominate's break on `target` (spell 1693 from the target on itself).
    fn add_break(&mut self, target: u16) {
        self.add_spell(
            DOMINATE_BREAK,
            SpellTarget::figure(target),
            SpellTarget::figure(target),
        );
    }

    /// The caster's power of a raw number (0x006B1C30): `(charisma + 15) * value * 2 / 100`.
    pub(super) fn power_of(&self, caster: u16, value: u32) -> u32 {
        let charisma = self
            .figure(caster)
            .map_or(0, |f| u32::from(f.stats.charisma.max()));
        (charisma + 15).wrapping_mul(value).wrapping_mul(2) / 100
    }

    /// A race flag of chunk 2022 (`Flags`, byte 9).
    pub(super) fn race_has(&self, figure: u16, bit: u8) -> bool {
        let race = self.relation_race(figure);
        self.handlers.spells.race_flags(race) & bit != 0
    }

    // ---- hypnosis -----------------------------------------------------------------------------

    /// Hypnotize (0x0073C980, 0x0073D3F0): the first run provokes and rolls; a target below level
    /// `Params[2]` that fails is frozen (figure flags 0x160, slot flags 7), stops a job it may
    /// stop, carries Dominate's break and shows a hit of 10 ticks. Every later run counts a
    /// period: while the count stays below `Params[1]` the hold lasts another caster's power of
    /// `Params[0]` ms (the bare `Params[0]` when the caster is gone, job 15) and shows a damage
    /// tick of 25; then it lets go. A blow on the figure breaks it (the damage phase).
    pub(super) fn hypnotize(&mut self, index: u16, rearm_provokes: bool) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let count = slot.get(key::AUX_TICKS);
        if count == 0 {
            self.spell_aggro(caster, target);
            let resisted = self.resist_roll(&slot, target);
            let level = self.figure(target).map_or(0, |f| u32::from(f.level));
            if !resisted && level < row.param(2) {
                if self.refresh(index) {
                    self.hold_hypnotized(index, &slot, target);
                    return;
                }
            } else {
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
                self.push_resolved(caster, target, slot.spell, true, 0);
            }
            self.spell_done(index);
            return;
        }
        if count < row.param(1) {
            if rearm_provokes {
                self.spell_aggro(caster, target);
            }
            let ms = if rearm_provokes || self.figure(caster).is_some_and(alive) {
                self.power_of(caster, row.param(0))
            } else {
                row.param(0)
            };
            let lasts = ms_to_ticks(ms & 0xFFFF);
            self.set_to_do(index, u16::try_from(lasts).unwrap_or(u16::MAX), false);
            self.add_key(index, key::AUX_TICKS, 1);
            self.or_figure_flags(target, figure_flags::FREEZED | super::SHIELDED | HAS_SPELLS);
            self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, target, 25);
            self.note(
                &slot,
                target,
                "period ticks",
                i64::from(lasts),
                "(caster charisma + 15) * Params[0] * 2 / 100 ms",
            );
            return;
        }
        self.let_go(
            index,
            target,
            slot_flags::UNFREEZE
                | slot_flags::CHECK_SPELLS_BEFORE_JOB2
                | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
        );
        self.spell_done(index);
    }

    /// The hold a hypnosis takes (both single and area): flags 0x160, slot flags 7, a hit of 10
    /// ticks, the stop of an interruptible job and Dominate's break.
    fn hold_hypnotized(&mut self, index: u16, slot: &super::SpellSlot, target: u16) {
        let caster = Self::caster_of(slot);
        self.spell_effect(fx::SPELL_HIT_TARGET, slot, target, 10);
        self.add_key(index, key::AUX_TICKS, 1);
        self.or_figure_flags(target, figure_flags::FREEZED | super::SHIELDED | HAS_SPELLS);
        self.or_slot_flags(
            index,
            slot_flags::UNFREEZE
                | slot_flags::CHECK_SPELLS_BEFORE_JOB2
                | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
        );
        self.stop_hypnotized(target);
        self.add_break(target);
        self.push_resolved(caster, target, slot.spell, false, 0);
    }

    /// Hypnotize Area (0x0073CD90): on the first run a record on the position; each enemy of
    /// the caster within `Params[3]` (a valid target) is provoked and rolls; one below level
    /// `Params[2]` that fails is held as by Hypnotize and carries the spell; after `Params[4] + 1`
    /// figures were tried the search stops. The periods last the caster's power of `Params[0]`
    /// ms; while the count is at most `Params[1]` every holder is held anew with a damage tick;
    /// then every holder is let go.
    pub(super) fn hypnotize_area(&mut self, index: u16) {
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
        let count = self.add_key(index, key::AUX_TICKS, 1);
        let period = u16::try_from(ms_to_ticks(self.power_of(caster, row.param(0)) & 0xFFFF))
            .unwrap_or(u16::MAX);
        if count == 1 {
            self.cell_effect(fx::SPELL_HIT_TARGET, &slot, at, 25);
            let mut tried = 0u32;
            for f in self.figures_within(at, row.param16(3)) {
                let fits = f != caster
                    && match (self.figure(f), self.figure(caster)) {
                        (Some(t), Some(c)) => {
                            alive(t) && self.enemies(t, c) && valid_spell_target(t)
                        }
                        _ => false,
                    };
                if !fits {
                    continue;
                }
                self.spell_aggro(caster, f);
                let resisted = self.resist_roll(&slot, f);
                let level = self.figure(f).map_or(0, |t| u32::from(t.level));
                if !resisted && level < row.param(2) {
                    self.link_spell(f, index);
                    self.hold_hypnotized_member(index, &slot, f);
                } else {
                    self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, f, 10);
                }
                tried += 1;
                if tried > row.param(4) {
                    break;
                }
            }
            self.set_to_do(index, period, false);
            return;
        }
        if count <= row.param(1) {
            self.set_to_do(index, period, false);
            for f in self.handlers.spell_table.holders(index) {
                if !self.figure(f).is_some_and(alive) {
                    continue;
                }
                self.or_figure_flags(f, figure_flags::FREEZED | super::SHIELDED | HAS_SPELLS);
                self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, f, 25);
            }
            return;
        }
        self.release_area_holders(index, true);
        self.spell_done(index);
    }

    fn hold_hypnotized_member(&mut self, index: u16, slot: &super::SpellSlot, target: u16) {
        self.spell_effect(fx::SPELL_HIT_TARGET, slot, target, 10);
        self.or_figure_flags(target, figure_flags::FREEZED | super::SHIELDED | HAS_SPELLS);
        self.or_slot_flags(
            index,
            slot_flags::UNFREEZE
                | slot_flags::CHECK_SPELLS_BEFORE_JOB2
                | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
        );
        self.stop_hypnotized(target);
        // The area's break is cast by the caster on each figure.
        let caster = Self::caster_of(slot);
        self.add_spell(
            DOMINATE_BREAK,
            SpellTarget::figure(caster),
            SpellTarget::figure(target),
        );
    }

    /// Every figure an area spell holds leaves it: the hold (when `freeze`), the job check and
    /// the battle check go when no other slot on the figure keeps them.
    pub(super) fn release_area_holders(&mut self, index: u16, freeze: bool) {
        for f in self.handlers.spell_table.holders(index) {
            if !self.handlers.spell_table.unlink(f, index) {
                continue;
            }
            let table = &self.handlers.spell_table;
            let others = |flag: u8| {
                table
                    .on_figure(f)
                    .iter()
                    .any(|i| table.get(*i).is_some_and(|s| s.flags & flag != 0))
            };
            let mut clear = 0;
            if freeze && !others(slot_flags::UNFREEZE) {
                clear |= figure_flags::FREEZED;
            }
            if !others(slot_flags::CHECK_SPELLS_BEFORE_JOB2) && table.on_figure(f).is_empty() {
                clear |= HAS_SPELLS;
            }
            if !others(slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE) {
                clear |= super::SHIELDED;
            }
            if let Some(t) = self.figure_mut(f) {
                t.flags &= !clear;
            }
        }
    }

    // ---- confusion and amok ---------------------------------------------------------------------

    /// Confuse (0x007329A0): an enemy of the caster; the first run provokes and rolls; a hit
    /// (after Refresh) marks it (flags 0x60, slot flags 6) for another caster's power of
    /// `Params[0]` ms, with a hit record as long; the line keeps it from casting (SPELL-01-04).
    /// The second run takes the marks back.
    pub(super) fn confuse(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let hostile = match (self.figure(caster), self.figure(target)) {
            (Some(c), Some(t)) => self.enemies(c, t),
            _ => false,
        };
        if !hostile {
            self.spell_done(index);
            return;
        }
        if self.add_key(index, key::AUX_TICKS, 1) != 1 {
            self.let_go(
                index,
                target,
                slot_flags::CHECK_SPELLS_BEFORE_JOB2 | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
            );
            self.spell_done(index);
            return;
        }
        self.spell_aggro(caster, target);
        if self.resist_roll(&slot, target) {
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_done(index);
            return;
        }
        if !self.refresh(index) {
            self.spell_done(index);
            return;
        }
        self.or_figure_flags(target, super::SHIELDED | HAS_SPELLS);
        self.or_slot_flags(
            index,
            slot_flags::CHECK_SPELLS_BEFORE_JOB2 | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
        );
        let lasts = ms_to_ticks(self.power_of(caster, row.param(0)) & 0xFFFF);
        let to_do = self.set_to_do(index, u16::try_from(lasts).unwrap_or(u16::MAX), true);
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, u32::from(to_do));
        self.note(
            &slot,
            target,
            "lasts ticks",
            i64::from(lasts),
            "(caster charisma + 15) * Params[0] * 2 / 100 ms",
        );
        self.push_resolved(caster, target, slot.spell, false, 0);
    }

    /// Confuse Area (0x00732C30): on the first run a record on the position and another
    /// caster's power of `Params[0]` ms on the countdown; each enemy of the caster within
    /// `Params[2]` is provoked and rolls; one below level `Params[1]` that fails carries the spell
    /// (flags 0x60, slot flags 6) with a hit of 10 ticks and one for the duration; after
    /// `Params[3] + 1` figures the search stops. The second run lets every holder go.
    pub(super) fn confuse_area(&mut self, index: u16) {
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
        if self.add_key(index, key::AUX_TICKS, 1) != 1 {
            self.release_area_holders(index, false);
            self.spell_done(index);
            return;
        }
        self.cell_effect(fx::SPELL_HIT_TARGET, &slot, at, 25);
        let lasts = ms_to_ticks(self.power_of(caster, row.param(0)) & 0xFFFF);
        let to_do = self.set_to_do(index, u16::try_from(lasts).unwrap_or(u16::MAX), true);
        let mut tried = 0u32;
        for f in self.figures_within(at, row.param16(2)) {
            let fits = f != caster
                && match (self.figure(f), self.figure(caster)) {
                    (Some(t), Some(c)) => alive(t) && self.enemies(t, c) && valid_spell_target(t),
                    _ => false,
                };
            if !fits {
                continue;
            }
            self.spell_aggro(caster, f);
            let resisted = self.resist_roll(&slot, f);
            let level = self.figure(f).map_or(0, |t| u32::from(t.level));
            if !resisted && level < row.param(1) {
                self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, 10);
                self.link_spell(f, index);
                self.or_figure_flags(f, super::SHIELDED | HAS_SPELLS);
                self.or_slot_flags(
                    index,
                    slot_flags::CHECK_SPELLS_BEFORE_JOB2
                        | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
                );
                self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, u32::from(to_do));
            } else {
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, f, 10);
            }
            tried += 1;
            if tried > row.param(3) {
                break;
            }
        }
    }

    /// Amok (0x0072F590): the first run rolls; a target below level `Params[1]` and not
    /// UNKILLABLE that fails (and passes Refresh) is marked (flag 0x40, slot flag 4) for another
    /// caster's power of `Params[0]` ms, shown as long, and forgets its fights (0x006AE7D0); a
    /// resist shows for 10 ticks and provokes. The second run takes the mark back and every figure
    /// forgets those of its enemies that are no enemies of the target (0x006FAA97). While the
    /// mark and the line hold, the battle check takes any figure for an enemy (`battle.rs`).
    pub(super) fn amok(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        if self.add_key(index, key::AUX_TICKS, 1) != 1 {
            self.let_go(index, target, slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE);
            self.forget_non_enemies_of(target);
            self.spell_done(index);
            return;
        }
        let resisted = self.resist_roll(&slot, target);
        let fits = self
            .figure(target)
            .is_some_and(|t| u32::from(t.level) < row.param(1) && t.flags & UNKILLABLE == 0);
        if !resisted && fits {
            if !self.refresh(index) {
                self.spell_done(index);
                return;
            }
            self.or_figure_flags(target, super::SHIELDED);
            self.or_slot_flags(index, slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE);
            let lasts = ms_to_ticks(self.power_of(caster, row.param(0)) & 0xFFFF);
            let to_do = self.set_to_do(index, u16::try_from(lasts).unwrap_or(u16::MAX), true);
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, u32::from(to_do));
            if let Some(f) = self.figure_mut(target) {
                f.hate = Default::default();
                f.flags &= !figure_flags::AGGROED;
            }
            self.push_resolved(caster, target, slot.spell, false, 0);
            return;
        }
        self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
        self.push_resolved(caster, target, slot.spell, true, 0);
        self.spell_aggro(caster, target);
        self.let_go(index, target, slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE);
        self.spell_done(index);
    }

    /// Every figure drops from its hate table the figures that are no enemies of `figure`
    /// (0x006FAA97).
    fn forget_non_enemies_of(&mut self, figure: u16) {
        let holders: Vec<u16> = self
            .figures()
            .filter(|(_, f)| alive(f))
            .map(|(i, _)| i)
            .collect();
        for h in holders {
            let entries: Vec<u16> = self
                .figure(h)
                .map(|f| {
                    f.hate
                        .iter()
                        .filter(|e| e.figure != 0)
                        .map(|e| e.figure)
                        .collect()
                })
                .unwrap_or_default();
            let mut kept = false;
            for e in entries {
                let hostile = match (self.figure(e), self.figure(figure)) {
                    (Some(a), Some(b)) => self.enemies(a, b),
                    _ => false,
                };
                if hostile {
                    kept = true;
                } else {
                    self.drop_hate(h, e);
                }
            }
            if !kept {
                self.calm_if_empty(h);
            }
        }
    }

    /// Whether `figure` runs amok now: the battle-check mark (0x40) and the Amok line (0x4F)
    /// (0x00762EE8).
    pub fn runs_amok(&self, figure: u16) -> bool {
        self.figure(figure)
            .is_some_and(|f| f.has_flag(super::SHIELDED))
            && self.has_spell_line(figure, 0x4F)
    }

    // ---- control ----------------------------------------------------------------------------

    /// Charm (0x00731DC0), Charm Animal (0x00732280), Dominate (0x00736060), Dominate Animal
    /// (0x00736500), Dominate Undead (0x00736A10): see SPELL-01-T2 "Control".
    pub(super) fn control(&mut self, index: u16, c: Control) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let Some(target) = slot
            .target
            .figure_index()
            .filter(|t| self.figure(*t).is_some_and(alive))
        else {
            self.spell_done(index);
            return;
        };
        let caster = Self::caster_of(&slot);
        let Some(row) = self.handlers.spells.row(slot.spell).cloned() else {
            self.release_control(index, target);
            return;
        };
        let undead = self
            .figure(target)
            .is_some_and(|t| t.has_flag(figure_flags::UNDEAD));
        let base_ok = self.figure(caster).is_some_and(alive)
            && self
                .figure(target)
                .is_some_and(|t| t.flags & UNKILLABLE == 0)
            && (c.test != ControlTest::Undead || undead);
        if !base_ok || !self.refresh(index) {
            self.release_control(index, target);
            return;
        }
        let level = u32::from(self.figure(target).map_or(0, |t| t.level));
        let passes_level = match c.test {
            ControlTest::Level { .. } => true,
            ControlTest::Charisma { .. } => {
                let caster_level = u32::from(self.figure(caster).map_or(0, |f| f.level));
                let charisma = self
                    .figure(caster)
                    .map_or(0, |f| u32::from(f.stats.charisma.max()));
                let x = control_strength(charisma, caster_level);
                level * 1000 <= (x * row.param(2)) & 0xFFFF
            }
            ControlTest::Undead => level * 1000 <= (row.param(2) * 1000) & 0xFFFF,
        };
        if !passes_level {
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
            self.release_control(index, target);
            return;
        }
        let runs = self.add_key(index, key::AUX_TICKS, 1);
        let period = u16::try_from(ms_to_ticks(row.param(0))).unwrap_or(u16::MAX);
        if runs == 1 {
            let animal_ok = match c.test {
                ControlTest::Level { animal } | ControlTest::Charisma { animal } => {
                    !animal || self.race_has(target, RACE_ANIMAL)
                }
                ControlTest::Undead => true,
            };
            if !animal_ok {
                self.release_control(index, target);
                return;
            }
            let resisted = self.resist_roll(&slot, target);
            let friends = match (self.figure(caster), self.figure(target)) {
                (Some(a), Some(b)) => self.friends(a, b),
                _ => false,
            };
            let level_ok = match c.test {
                ControlTest::Level { .. } => level < row.param(6),
                _ => true,
            };
            let unkillable = self
                .figure(target)
                .is_some_and(|t| t.flags & UNKILLABLE != 0);
            // The two on animals ask for no friend: Charm Animal (0x00732280) and Dominate Animal
            // (0x00736500) have no 0x006FE953; Charm (0x00731DC0), Dominate (0x00736060) and
            // Dominate Undead (0x00736A10) refuse a friend.
            let checks_friends = !matches!(
                c.test,
                ControlTest::Level { animal: true } | ControlTest::Charisma { animal: true }
            );
            if resisted || (checks_friends && friends) || !level_ok || unkillable {
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
                self.release_control(index, target);
                return;
            }
            let glow = self.add_visual_effect(
                fx::SPELL_HIT_TARGET,
                slot.spell,
                crate::effects::EffectAt::Figure(caster),
                crate::effects::EffectAt::Figure(target),
                c.hit_len,
            );
            self.set_key(index, key::EFFECT_INDEX, glow);
            self.add_break(target);
            self.forget_friends_of(target, caster);
            self.everyone_forgets(target);
            self.link_spell(caster, index);
            if let Some(f) = self.figure_mut(target) {
                f.master = caster;
                f.flags &= !figure_flags::FOLLOW;
            }
            // It leaves its formation (0x006B2770, then the formation's RemoveFigure).
            self.leave_formation(target);
            self.set_to_do(index, period, false);
            self.push_resolved(caster, target, slot.spell, false, 0);
            self.note(
                &slot,
                target,
                "controlled by",
                i64::from(caster),
                "the caster",
            );
            return;
        }
        let keeps = match c.upkeep {
            ControlUpkeep::Mana => {
                let cost = row.param(1);
                if u32::from(self.mana_now(caster)) >= cost {
                    self.change_mana_used(caster, (cost & 0xFFFF) as i32);
                    true
                } else {
                    false
                }
            }
            ControlUpkeep::Chance => self.charm_keeps(caster, target, &row),
        };
        if keeps {
            self.set_to_do(index, period, false);
            if c.odd_record && runs & 1 != 0 {
                self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, target, 25);
            }
            return;
        }
        self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
        self.release_control(index, target);
    }

    /// Charm's period (0x00731DC0, second run): the caster needs `Params[5]` mana; a roll of
    /// `rand(10000)` above `limit / (2 * charisma + 30)` keeps the target, the limit 10,000 for a
    /// level in `Params[1]..=Params[2]`, 30,000 up to `Params[3]`, 100,000 up to `Params[4]`
    /// (none above); then `Params[5]` mana is paid.
    fn charm_keeps(&mut self, caster: u16, target: u16, row: &super::SpellRow) -> bool {
        let cost = row.param(5);
        if u32::from(self.mana_now(caster)) < cost {
            return false;
        }
        let roll = u32::from(self.rng.draw(10_000));
        let level = u32::from(self.figure(target).map_or(0, |t| t.level));
        let limit = if level >= row.param(1) && level <= row.param(2) {
            10_000
        } else if level <= row.param(3) {
            30_000
        } else if level <= row.param(4) {
            100_000
        } else {
            return false;
        };
        let charisma = self
            .figure(caster)
            .map_or(0, |f| u32::from(f.stats.charisma.max()));
        if limit / (charisma * 2 + 30) < roll {
            self.change_mana_used(caster, (cost & 0xFFFF) as i32);
            return true;
        }
        false
    }

    /// A control ends: the target loses its master (0x006B6D10 with 0) and its owner's side
    /// again (0x006CCB20), is provoked by the caster, the slot's lasting records stop
    /// (0x0074B030) and the slot is freed.
    fn release_control(&mut self, index: u16, target: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let caster = Self::caster_of(&slot);
        if let Some(f) = self.figure_mut(target) {
            if f.master == caster {
                f.master = 0;
            }
            f.flags &= !figure_flags::FOLLOW;
        }
        self.spell_aggro(caster, target);
        self.stop_slot_glow(&slot);
        self.spell_done(index);
    }

    /// Stop the lasting record a slot keeps under [`key::EFFECT_INDEX`] (0x0074B030).
    pub(super) fn stop_slot_glow(&mut self, slot: &super::SpellSlot) {
        let glow = slot.get(key::EFFECT_INDEX);
        if glow != 0 {
            let tick = self.tick;
            self.visual_effects.stop(glow, tick);
        }
    }

    /// Befriend (0x007309B0): an enemy of the caster below level `Params[0]`, not UNKILLABLE,
    /// that fails the roll shows a hit and forgets every enemy that is not one of the caster's
    /// (0x006FAB90); otherwise a resist of 10 ticks and the caster provokes it.
    pub(super) fn befriend(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let hostile = match (self.figure(caster), self.figure(target)) {
            (Some(c), Some(t)) => self.enemies(c, t),
            _ => false,
        };
        if !hostile {
            self.spell_done(index);
            return;
        }
        let level = u32::from(self.figure(target).map_or(0, |t| t.level));
        let won = level < row.param(0)
            && !self.resist_roll(&slot, target)
            && self
                .figure(target)
                .is_some_and(|t| t.flags & UNKILLABLE == 0);
        if won {
            let to_do = self.handlers.spell_table.get(index).map_or(0, |s| s.to_do);
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, u32::from(to_do));
            self.forget_friends_of(target, caster);
            self.push_resolved(caster, target, slot.spell, false, 0);
        } else {
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_aggro(caster, target);
        }
        self.spell_done(index);
    }

    // ---- hate ---------------------------------------------------------------------------------

    /// Forget (0x0073B240): unless the target resists (record 11 of 10), a hit of 25 ticks; its
    /// hate for the caster goes on `roll(100) <= Params[0]`, falls to 75 % on `<= Params[1]`, 50 %
    /// on `<= Params[2]`, 25 % on `<= Params[3]`; where hate is left, the aggro is 0.
    pub(super) fn forget(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        if self.resist_roll(&slot, target) {
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_done(index);
            return;
        }
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 25);
        let hate = self.hate_of(target, caster);
        if hate != 0 {
            let roll = u32::from(self.rng.draw(100));
            let kept = if roll <= row.param(0) {
                Some(0)
            } else if roll <= row.param(1) {
                Some(75)
            } else if roll <= row.param(2) {
                Some(50)
            } else if roll <= row.param(3) {
                Some(25)
            } else {
                None
            };
            match kept {
                Some(0) => self.drop_hate(target, caster),
                Some(share) => {
                    let v = (u32::from(hate) * share / 100) as u16;
                    self.set_hate(target, caster, v);
                }
                None => {}
            }
        }
        self.push_resolved(caster, target, slot.spell, false, 0);
        self.spell_done(index);
    }

    /// Disrupt (0x00735930): unless the target resists, a hit of 25 ticks; when it hates the
    /// caster one word is drawn, and when it is occupied with a cast that may stop (0x006E0770,
    /// 0x006E3A40) a target of level up to `Params[0]` stops; up to `Params[1]` on
    /// `roll(100) <= 75`, `Params[2]` on `<= 50`, `Params[3]` on `<= 25`. The body tests neither
    /// the kind nor the unit of the target.
    pub(super) fn disrupt(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        if self.resist_roll(&slot, target) {
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_done(index);
            return;
        }
        let level = u32::from(self.figure(target).map_or(0, |t| t.level));
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 25);
        if self.hate_of(target, caster) != 0 {
            // The word is drawn before the level bands and the two job tests.
            let roll = u32::from(self.rng.draw(100));
            if self.figure(target).is_some_and(|t| cast_may_stop(&t.job)) {
                let stops = if level <= row.param(0) {
                    true
                } else if level <= row.param(1) {
                    roll <= 75
                } else if level <= row.param(2) {
                    roll <= 50
                } else if level <= row.param(3) {
                    roll <= 25
                } else {
                    false
                };
                if stops {
                    self.stop_cast(target);
                }
            }
        }
        self.push_resolved(caster, target, slot.spell, false, 0);
        self.spell_done(index);
    }

    /// Distract (0x00735C30, target kind 5): every enemy of the caster within `Params[0]` of it
    /// (a valid target) rolls; one that fails shows a hit of 25 ticks and its hate for the
    /// caster falls by `Params[1]` % and its aggro to 0 (an enemy that did not know the caster
    /// gets an empty entry for it); one that resists is provoked and shows a resist.
    pub(super) fn distract(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let (Some(row), Some(centre)) = (
            self.handlers.spells.row(slot.spell).cloned(),
            self.figure(caster).map(|f| f.cell),
        ) else {
            self.spell_done(index);
            return;
        };
        if slot.target.kind != 5 {
            self.spell_done(index);
            return;
        }
        for f in self.figures_within(centre, row.param16(0)) {
            let hostile = match (self.figure(caster), self.figure(f)) {
                (Some(c), Some(t)) => alive(t) && self.enemies(c, t) && valid_spell_target(t),
                _ => false,
            };
            if !hostile {
                continue;
            }
            if self.resist_roll(&slot, f) {
                self.spell_aggro(caster, f);
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, f, 10);
                continue;
            }
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, 25);
            let hate = self.hate_of(f, caster);
            let share = u32::from(hate).wrapping_mul(row.param(1)) / 100;
            self.set_hate(f, caster, hate.wrapping_sub(share as u16));
        }
        self.spell_done(index);
    }
}

/// Dominate's strength of a caster (0x00736060): `((charisma / (2 * level + 40)) + 0.1) *
/// 1000`, truncated to 16 bits, held in 600..=1100.
pub fn control_strength(charisma: u32, caster_level: u32) -> u32 {
    let ratio = f64::from(charisma / (caster_level * 2 + 40));
    let x = (((ratio + 0.1) * 1000.0) as i64 & 0xFFFF) as u32;
    x.clamp(600, 1100)
}

/// The engine's `0x006E0770`, the gate of Disrupt (and of the hit's cast interrupt): the figure is
/// occupied with a **cast** - in the cast chain (job 7 CastPreResolve, 43 Cast, 103 PreCast, 138
/// CastResolve) or in WalkToTarget (39) while its target action is a spell (0x006B2F50
/// `GetTargetAction`, 0x00679F40: an action type below 10000). The earlier reading that made this
/// an "is fighting" test (a fight job or IS_IN_FIGHT) does not fit the four cast-chain ids.
fn is_casting(job: u16, action_type: u16) -> bool {
    matches!(job, 7 | 43 | 103 | 138) || (job == 39 && action_type != 0 && action_type < 10000)
}

/// Whether a hit or Disrupt may stop what this job does: a cast (0x006E0770) in a job that lets
/// itself be stopped (0x006E3A40). Of the cast chain the resolve (7) and what follows it (138) do
/// not, so the pre-cast (103), the cast (43) and the walk to a cast (39) remain.
pub(crate) fn cast_may_stop(job: &crate::job::JobRecord) -> bool {
    is_casting(job.id.0, job.action_type) && crate::world::stop_job_allowed(job.id)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// SPELL-01-34 (SPELL-009): the engine's gate (0x006E0770) is "occupied with a cast": the
    /// four cast-chain jobs, or WalkToTarget with a spell action. A fight job is not one.
    #[test]
    fn the_cast_gate_reads_the_cast_chain_and_a_spell_walk() {
        for job in [7u16, 43, 103, 138] {
            assert!(is_casting(job, 0), "job {job} is the cast chain");
        }
        assert!(is_casting(39, 18), "walking to cast Pain (spell action)");
        assert!(!is_casting(39, 10000), "walking to a blow");
        assert!(!is_casting(40, 10000), "in a fight");
        assert!(!is_casting(40, 10001), "in a fight (second weapon)");
        assert!(!is_casting(42, 0), "idle");
    }

    #[test]
    fn dominate_strength_is_held_between_600_and_1100() {
        // Charisma 40, level 1: 40 / 42 = 0 -> 0.1 * 1000 = 100 -> 600.
        assert_eq!(control_strength(40, 1), 600);
        // Charisma 100, level 1: 100 / 42 = 2 -> 2100 -> 1100.
        assert_eq!(control_strength(100, 1), 1100);
        // Charisma 42, level 1: 1 -> 1100.
        assert_eq!(control_strength(42, 1), 1100);
    }
}
