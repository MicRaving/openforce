// SPDX-License-Identifier: GPL-3.0-or-later
//! Invisibility, Feign Death and the illusions (SPELL-01-T2 "Illusions").

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// src/internal/handlers/sf_spelleffect_handlers.cpp: the Self Illusion effect (how a copy of the
// caster is made).

use super::{alive, key, ms_to_ticks, slot_flags, SpellTarget, HAS_SPELLS};
use crate::effects::{kind as fx, EffectAt};
use crate::figure::figure_flags;
use crate::job::JobId;
use crate::world::World;

/// The figure flag of an illusion (0x20000000, SFSF `ILLUSION`).
pub const ILLUSION: u32 = 0x2000_0000;

/// The job a figure feigning death lies in (`kGdJobFeignDeath`, 115 = 0x73).
pub const FEIGN_DEATH_JOB: JobId = JobId(0x73);

/// The pet's idle job and task an illusion is given (0x6A = 106, task 12; 0x00740920).
const PET_IDLE: JobId = JobId(0x6A);
const TASK_PET: u8 = 12;

impl World {
    /// A figure that begins a cast (job 103, 0x006EC750) is seen again: its Invisibility (line
    /// 0x56), else its Feign Death (0x5D), ends.
    pub(crate) fn reveal_caster(&mut self, figure: u16) {
        let table = &self.handlers.spell_table;
        let hiding = [0x56u16, 0x5D].iter().find_map(|l| {
            table
                .on_figure(figure)
                .iter()
                .copied()
                .find(|i| table.get(*i).is_some_and(|s| s.line == *l))
        });
        if let Some(slot) = hiding {
            self.end_spell_because(slot, super::end_reason::BROKEN);
            self.spell_done(slot);
        }
    }

    /// Whether the battle AI looks past `figure`: it carries Invisibility (line 0x56) or Feign
    /// Death (0x5D) (the candidate tests of 0x0075E982, 0x0075AECF, 0x0075B7CE).
    pub fn hidden_from_enemies(&self, figure: u16) -> bool {
        self.has_spell_line(figure, 0x56) || self.has_spell_line(figure, 0x5D)
    }

    /// Every figure whose hate table holds `target` forgets it on a roll by its level: `roll(100)
    /// <= pct` for the first band its level falls in (`Params[b0..b3]` as upper bounds), nothing
    /// above the last band.
    fn forgotten_by_level(&mut self, target: u16, bands: [u32; 4], pcts: [u32; 4]) {
        let holders: Vec<u16> = self
            .figures()
            .filter(|(_, f)| !f.is_free() && f.hate.iter().any(|e| e.figure == target))
            .map(|(i, _)| i)
            .collect();
        for h in holders {
            let roll = u32::from(self.rng.draw(100));
            let level = u32::from(self.figure(h).map_or(0, |f| f.level));
            let pct = bands
                .iter()
                .zip(pcts)
                .find(|(b, _)| level <= **b)
                .map(|(_, p)| p);
            if let Some(p) = pct {
                if roll <= p {
                    self.drop_hate(h, target);
                }
            }
        }
    }

    /// Invisibility (0x0073F530): the first run marks the target (flags 0x60, slot flags 6) with
    /// a hit for `Params[0]` ms times `Params[1]`. Each run counts; while the count is at most
    /// `Params[1]` every figure that hates the target forgets it on `roll(100)` at most 100 / 50
    /// / 10 / 1 for a level up to `Params[2]` / `[3]` / `[4]` / `[5]`, and the next run is
    /// `Params[0]` ms later; then the marks go and the slot's records stop.
    pub(super) fn invisibility(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let every = u16::try_from(ms_to_ticks(row.param(0))).unwrap_or(u16::MAX);
        if slot.get(key::AUX_TICKS) == 0 {
            self.or_figure_flags(target, super::SHIELDED | HAS_SPELLS);
            self.or_slot_flags(
                index,
                slot_flags::CHECK_SPELLS_BEFORE_JOB2 | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
            );
            let length = u32::from(every).wrapping_mul(row.param(1));
            let glow = self.add_visual_effect(
                fx::SPELL_HIT_TARGET,
                slot.spell,
                EffectAt::Figure(Self::caster_of(&slot)),
                EffectAt::Figure(target),
                length,
            );
            self.set_key(index, key::EFFECT_INDEX, glow);
        }
        let count = self.add_key(index, key::AUX_TICKS, 1);
        if count <= row.param(1) {
            self.forgotten_by_level(
                target,
                [row.param(2), row.param(3), row.param(4), row.param(5)],
                [100, 50, 10, 1],
            );
            self.set_to_do(index, every, false);
            return;
        }
        self.let_go(
            index,
            target,
            slot_flags::CHECK_SPELLS_BEFORE_JOB2 | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
        );
        if let Some(s) = self.handlers.spell_table.get(index).cloned() {
            self.stop_slot_glow(&s);
        }
        self.spell_done(index);
    }

    /// Feign Death (0x00739590): every run marks the target (flags 0x60, slot flags 6). The first
    /// run lays it down (its job ends, job 115) and every figure that hates it forgets it on
    /// `roll(100)` at most 100 / 90 / 70 / 30 for a level up to `Params[1]` / `[2]` / `[3]` /
    /// `[4]`. **The spell ends as soon as the lying job runs**: job 115's code (dispatcher case
    /// 0x73 -> 0x006DEE90) finds the figure's spell of line 0x56 (Invisibility) or 0x5D (Feign
    /// Death) and calls `EndSpell` - so the marks come off at once and the lying is the job's,
    /// not the spell's (SPELL-01-34). A blow gets it up again (the damage phase).
    pub(super) fn feign_death(&mut self, index: u16) {
        let Some((_, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        self.or_figure_flags(target, super::SHIELDED | HAS_SPELLS);
        self.or_slot_flags(
            index,
            slot_flags::CHECK_SPELLS_BEFORE_JOB2 | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
        );
        let runs = self.add_key(index, key::AUX_TICKS, 1);
        if runs == 1 {
            let dwell = self.jobs.dwell(FEIGN_DEATH_JOB).max(1);
            if let Some(f) = self.figure_mut(target) {
                f.job.id = FEIGN_DEATH_JOB;
                f.job.flags = 0;
                f.job.target = crate::job::JobTarget::default();
                f.countdown = dwell;
                f.anim_length = dwell;
            }
            self.forgotten_by_level(
                target,
                [row.param(1), row.param(2), row.param(3), row.param(4)],
                [100, 90, 70, 30],
            );
            self.let_go(
                index,
                target,
                slot_flags::CHECK_SPELLS_BEFORE_JOB2 | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
            );
            self.spell_done(index);
            return;
        }
        let lying = self
            .figure(target)
            .is_some_and(|f| f.job.id == FEIGN_DEATH_JOB);
        if !lying {
            self.let_go(
                index,
                target,
                slot_flags::CHECK_SPELLS_BEFORE_JOB2 | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
            );
            self.spell_done(index);
            return;
        }
        let every = u16::try_from(ms_to_ticks(row.param(0))).unwrap_or(u16::MAX);
        self.set_to_do(index, every, false);
    }

    /// Self Illusion (0x007463C0) and Mirage (0x00740920).
    ///
    /// Self Illusion's first run makes `Params[0]` copies less the living illusions the caster's
    /// owner already has (none left to make ends the spell), each with `Params[1]` % of the
    /// caster's stamina and no weapon damage. The body never links a copy to the spell, and its
    /// second run, `Params[2]` ms later, looks for copies that carry it: it finds none, takes no
    /// mana and ends. The copies stay until they are killed.
    ///
    /// Mirage makes one copy with `Params[0]` % stamina and the caster's weapon damage, and the
    /// spell then stands on the copy, which is its target from then on. Every `Params[1]` ms the
    /// caster pays `Params[2]` mana; when it cannot, the copy shows a hit and takes 0x7FFF from
    /// nobody (source 0).
    pub(super) fn illusion(&mut self, index: u16, mirage: bool) {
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
        let first = self.add_key(index, key::AUX_TICKS, 1) == 1;
        if mirage {
            let every = u16::try_from(ms_to_ticks(row.param(1))).unwrap_or(u16::MAX);
            if first {
                if self
                    .make_illusion(index, caster, row.param(0), true)
                    .is_none()
                {
                    self.spell_done(index);
                    return;
                }
                self.set_to_do(index, every, false);
                return;
            }
            let cost = row.param(2);
            if u32::from(self.mana_now(caster)) >= cost {
                self.change_mana_used(caster, (cost & 0xFFFF) as i32);
                self.set_to_do(index, every, false);
                return;
            }
            for copy in self.handlers.spell_table.holders(index) {
                if self
                    .figure(copy)
                    .is_some_and(|c| alive(c) && c.flags & ILLUSION != 0)
                {
                    self.spell_effect(fx::SPELL_HIT_TARGET, &slot, copy, 25);
                    self.deal_spell_damage(0, copy, 0x7FFF, false);
                }
            }
            return;
        }
        if !first {
            self.spell_done(index);
            return;
        }
        let owner = self.figure(caster).map_or(0, |c| c.owner);
        let there = self
            .figures()
            .filter(|(i, f)| {
                *i != caster && alive(f) && f.owner == owner && f.flags & ILLUSION != 0
            })
            .count();
        let missing = row
            .param(0)
            .saturating_sub(u32::try_from(there).unwrap_or(u32::MAX));
        for _ in 0..missing.min(64) {
            if self
                .make_illusion(index, caster, row.param(1), false)
                .is_none()
            {
                self.spell_done(index);
                return;
            }
        }
        if missing == 0 {
            self.spell_done(index);
            return;
        }
        let every = u16::try_from(ms_to_ticks(row.param(2))).unwrap_or(u16::MAX);
        self.set_to_do(index, every, false);
        self.note(&slot, caster, "illusions", i64::from(missing), "Params[0]");
    }

    /// One copy of `caster` beside it (0x00740920, 0x007463C0): its base attributes with
    /// `scale` % of the stamina and no armour of its own, its equipment and weapon blocks. A
    /// Mirage's (`mirage`) hits as the caster does and carries the spell; a Self Illusion's has no
    /// weapon damage and carries nothing.
    fn make_illusion(&mut self, index: u16, caster: u16, scale: u32, mirage: bool) -> Option<u16> {
        let source = self.figure(caster)?.clone();
        let cell = self.spawn_cell(source.cell, &[])?;
        let slot_index = self.free_slot()?;
        let mut copy = source.clone();
        copy.cell = cell;
        copy.destination = cell;
        copy.hate = Default::default();
        copy.flags = (source.flags & figure_flags::UNDEAD) | ILLUSION | HAS_SPELLS;
        copy.master = caster;
        copy.npc_id = 0;
        for id in crate::stats::AttributeId::ALL {
            let a = copy.stats.get_mut(id);
            a.used = 0;
            a.buff = 0;
            a.equip = 0;
        }
        copy.stats.stamina.base = (u32::from(source.stats.stamina.base) * scale / 100) as u16;
        // The creation record's armour word stays 0.
        copy.stats.armor.base = 0;
        if !mirage {
            copy.melee.min_damage = 0;
            copy.melee.max_damage = 0;
            copy.ranged.min_damage = 0;
            copy.ranged.max_damage = 0;
        }
        if let Some(units) = self.units.clone() {
            units.derive_life_mana(&mut copy, false);
        }
        copy.job = crate::job::JobRecord::default();
        copy.next_job = crate::job::JobRecord::default();
        copy.previous_job = crate::job::JobRecord::default();
        self.insert(slot_index, copy);
        // Of the caster's fifteen action slots only the weapon actions go over (type 10000 and
        // up, both bodies): a copy casts nothing.
        self.set_spellbook(slot_index, Vec::new());
        let dwell = self.jobs.dwell(PET_IDLE).max(1);
        if let Some(f) = self.figure_mut(slot_index) {
            f.job.id = PET_IDLE;
            f.job.task = TASK_PET;
            f.job.flags = crate::job::job_flags::CHECK_BATTLE | crate::job::job_flags::RUN_MODE;
            f.countdown = dwell;
            f.anim_length = dwell;
        }
        if mirage {
            // The slot's target becomes the copy (0x00740920 writes +0x65, +0x66 and +0x68).
            self.link_spell(slot_index, index);
            if let Some(s) = self.handlers.spell_table.get_mut(index) {
                s.target = SpellTarget::figure(slot_index);
            }
        }
        // Both ends of the hit record are the copy, in both bodies.
        let spell = self.handlers.spell_table.get(index).map_or(0, |s| s.spell);
        self.add_visual_effect(
            fx::SPELL_HIT_TARGET,
            spell,
            EffectAt::Figure(slot_index),
            EffectAt::Figure(slot_index),
            0,
        );
        Some(slot_index)
    }
}
