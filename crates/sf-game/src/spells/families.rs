// SPDX-License-Identifier: GPL-3.0-or-later
//! The handlers by shape (SPELL-01-T2): one function per [`Kind`], each reading the amounts,
//! durations and radii from the row the slot was cast with. The rules and their addresses are in
//! `docs/spec/SPELL-01.md` (T2 and T3).

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// src/internal/registry/spell_data_registries/sf_spellend_registry.cpp: the end arms of the
// hypnosis shapes.

use super::kinds::{
    Amount, AreaModifier, AreaStrike, Bolt, BoltDamage, Burn, CureMatch, Duration, Heal,
    HealAmount, Hold, Kind, ManaMove, Modifier, Provoke, Rain,
};
use super::{
    alive, flight_distance, key, ms_to_ticks, power_amount, shock_damage, slot_flags, spiral,
    valid_spell_target, BuildingHit, Delivery, Payload, SpellRow, SpellSlot, SpellTarget,
    AURA_RUNNING, HAS_SPELLS,
};
use crate::effects::{kind as fx, EffectAt};
use crate::figure::{figure_flags, Cell, Figure};
use crate::handlers::GameEvent;
use crate::job::JobId;
use crate::stats::{Attribute, AttributeId};
use crate::world::World;

/// The largest heal a spell gives at once (0x0073C070: `min(amount, 0x7FFE)`).
const HEAL_CAP: u16 = 0x7FFE;

/// How many ticks a siege aura's damage record flies (0x0072FD40's `0x006DC880` call with
/// `0x14` = 20 ticks): the effects stage lands it afterwards (SPELL-01-33).
const SIEGE_AURA_FLIGHT: u64 = 20;

/// `anchor + (dx, dy)` when that stays on the map.
fn cell_at(anchor: Cell, dx: i32, dy: i32) -> Option<Cell> {
    let x = i32::from(anchor.x).checked_add(dx)?;
    let y = i32::from(anchor.y).checked_add(dy)?;
    Some(Cell::new(u16::try_from(x).ok()?, u16::try_from(y).ok()?))
}

/// The damage that kills a summoned figure whose master has run out of mana (0x007499B0).
pub(crate) const UNSUMMON_DAMAGE: u16 = 0x7FFF;

/// A buff byte as the engine adds to it (0x0075A3E0): the sum is held in `-128..=127`.
pub(crate) fn add_buff(attr: &mut Attribute, delta: i32) {
    attr.buff = (i32::from(attr.buff) + delta).clamp(-128, 127) as i8;
}

/// The part of a blessing that takes hold (0x00729F60): the buff may not pass 100; the amount is
/// the engine's byte (`amount` truncated to 8 bits, read as signed).
pub(crate) fn clamp_gain(buff: i8, amount: u32) -> i8 {
    let sum = i32::from(buff) + amount.min(i32::MAX as u32) as i32;
    if sum > 100 {
        (100 - i32::from(buff)) as i8
    } else {
        (amount & 0xFF) as u8 as i8
    }
}

/// The job of the Charisma blessing (0x00731BF0).
const CHARISMA_JOB: u16 = 89;

/// The story figures (npc ids) and the spell line Tower Extinct spares (0x00738A50).
const EXTINCT_SPARES: [u32; 3] = [0xE12, 0x1051, 0x2B3E];
const EXTINCT_WARD_LINE: u16 = 0xA4;

/// The least ticks a missile's hit record shows (the authored hit cues run 0.5 to 1 s).
const MISSILE_CUE_TICKS: u32 = 10;

impl World {
    /// Run the handler of `kind` for slot `index`.
    pub(super) fn run_kind(&mut self, index: u16, kind: Kind) {
        match kind {
            Kind::Bolt(b) => self.bolt_strike(index, b),
            Kind::Burn(b) => self.burn(index, b),
            Kind::IceStrike => self.ice_strike(index),
            Kind::FrostBolt => self.frost_bolt(index),
            Kind::Heal(h) => self.heal_one(index, h),
            Kind::HealArea => self.heal_area(index),
            Kind::SentinelHealing => self.sentinel_healing(index),
            Kind::Regenerate => self.regenerate(index),
            Kind::ManaMove(m) => self.mana_move(index, m),
            Kind::ManaDrain => self.mana_drain(index),
            Kind::Modifier(m) => self.modifier(index, m),
            Kind::AreaModifier(m) => self.area_modifier(index, m),
            Kind::AreaStrike(s) => self.area_strike(index, s),
            Kind::TowerExtinct => self.tower_extinct(index),
            Kind::FireWard => self.fire_ward(index),
            Kind::AcidCloud => self.acid_cloud(index),
            Kind::Rain(r) => self.rain(index, r),
            Kind::Missile { sub_spell } => self.missile(index, sub_spell),
            Kind::RockBullet => self.rock_bullet(index),
            Kind::Hold(h) | Kind::Ability(h) => self.hold(index, h),
            Kind::Freeze => self.freeze(index),
            Kind::ThornShield => self.thorn_shield(index),
            Kind::Thorns => self.thorns(index),
            Kind::Cure(m) => self.cure(index, m),
            Kind::Summon => self.summon(index),
            Kind::Aura => self.aura(index),
            Kind::Petrify => self.petrify(index),
            Kind::FreezeArea => self.freeze_area(index),
            Kind::Wave => self.wave(index),
            Kind::AreaPulse {
                radius,
                interval,
                runs,
                slot_flag,
            } => self.area_pulse(index, radius, interval, runs, slot_flag),
            Kind::Hypnotize {
                area: false,
                rearm_provokes,
            } => self.hypnotize(index, rearm_provokes),
            Kind::Hypnotize { area: true, .. } => self.hypnotize_area(index),
            Kind::Confuse { area: false } => self.confuse(index),
            Kind::Confuse { area: true } => self.confuse_area(index),
            Kind::Amok => self.amok(index),
            Kind::Control(c) => self.control(index, c),
            Kind::Befriend => self.befriend(index),
            Kind::Forget => self.forget(index),
            Kind::Disrupt => self.disrupt(index),
            Kind::Distract => self.distract(index),
            Kind::Invisibility => self.invisibility(index),
            Kind::FeignDeath => self.feign_death(index),
            Kind::Illusion { mirage } => self.illusion(index, mirage),
            Kind::RaiseDead => self.raise_dead(index),
            Kind::Pestilence => self.pestilence(index),
            Kind::Hallow => self.hallow(index),
            Kind::Revenge => self.revenge(index),
            Kind::Torture => self.torture(index),
            Kind::Roots { area: false } => self.roots(index),
            Kind::Roots { area: true } => self.root_area(index, false),
            Kind::FeetOfClay => self.root_area(index, true),
            Kind::Spark => self.spark(index),
            Kind::TowerArrow => self.tower_arrow(index),
            Kind::Chain => self.chain(index),
            Kind::Dispel { white } => self.dispel(index, white),
            Kind::Disenchant => self.disenchant(index),
            Kind::Meditation => self.meditation(index),
            Kind::Conservation => self.conservation(index),
            Kind::ShiftMana => self.shift(index, false),
            Kind::ShiftLife => self.shift(index, true),
            Kind::Reinforcement => self.reinforcement(index),
            Kind::Detect { metal } => self.detect(index, metal),
            Kind::GroupAbility { line, needs_valid } => {
                self.group_ability(index, line, needs_valid)
            }
            Kind::Benefactions => self.benefactions(index),
            Kind::Boons => self.boons(index),
            Kind::Leech => self.leech(index),
            Kind::Sanctify => self.sanctify(index),
            Kind::MindEssence => self.mind_essence(index),
            Kind::ElementalEssence => self.elemental_essence(index),
            Kind::Mutation => self.mutation(index),
            Kind::FakeHit => self.fake_hit(index),
            // No job (0): the engine stores the spell and never runs a handler for it. Ours ends
            // the slot at once - the cast is accepted (mana, recast) and does nothing, while an
            // unprocessed slot would stay in the table forever (SPELL-01-34).
            Kind::Inert => self.spell_done(index),
        }
    }

    /// The fake spell (0x00738E00): a live figure target shows a hit of 35 ticks.
    fn fake_hit(&mut self, index: u16) {
        if let Some((slot, _row, target)) = self.slot_with_target(index, false) {
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 35);
        }
        self.spell_done(index);
    }

    /// EndSpell's part for the shapes here (0x0074B0A0): a lasting change is undone, a hold lets
    /// go. Called when a lasting spell is replaced, dispelled or its figure dies.
    pub(super) fn end_kind(&mut self, index: u16, kind: Kind) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        match kind {
            Kind::Modifier(_) | Kind::Leech | Kind::Mutation => self.undo_change(index),
            Kind::AreaModifier(m) => {
                if slot.get(key::AUX_TICKS) != 0 {
                    self.undo_area_modifier(index, &slot, &m);
                }
            }
            Kind::Hold(h) | Kind::Ability(h) => self.release_hold(index, &h),
            Kind::Aura => self.stop_aura(index, &slot),
            Kind::Petrify => self.thaw(index),
            Kind::FreezeArea => self.thaw_area(index, true),
            Kind::AreaPulse { .. } => self.thaw_area(index, false),
            Kind::IceStrike | Kind::FrostBolt => self.unfreeze(index),
            Kind::Freeze => self.thaw(index),
            // The end arms of SFSF `sf_spellend_registry` for the new shapes: the hypnoses let
            // go of the hold and the battle check (`common_handler_check_unfreeze2`), Invisibility
            // and Feign Death of their marks, Feet of Clay restores its speeds, the essences and
            // Mutation their attributes; the area hypnosis leaves every holder.
            Kind::Hypnotize { area: false, .. } => self.thaw(index),
            Kind::Hypnotize { area: true, .. } => self.release_area_holders(index, true),
            Kind::Invisibility | Kind::FeignDeath | Kind::Conservation => {
                if let Some(t) = slot.target.figure_index() {
                    self.let_go(
                        index,
                        t,
                        slot_flags::CHECK_SPELLS_BEFORE_JOB2
                            | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
                    );
                }
                self.stop_slot_glow(&slot);
            }
            Kind::FeetOfClay => {
                let amount = self
                    .handlers
                    .spells
                    .row(slot.spell)
                    .map_or(0, |r| r.param(1));
                self.restore_clay(index, amount);
                self.release_area_holders(index, false);
            }
            Kind::Sanctify => {
                self.undo_change(index);
                if let Some(t) = slot.target.figure_index() {
                    self.let_go(
                        index,
                        t,
                        slot_flags::CHECK_SPELLS_BEFORE_JOB2
                            | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
                    );
                }
            }
            Kind::Control(_) | Kind::Illusion { .. } => self.stop_slot_glow(&slot),
            Kind::ThornShield => self.release_hold(
                index,
                &Hold {
                    figure_flags: super::SHIELDED,
                    slot_flags: slot_flags::CHECK_SPELLS_BEFORE_JOB2
                        | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
                    duration: Duration::Param(0),
                    resist: None,
                    provoke: Provoke::Never,
                    refresh: false,
                    additive: false,
                    interrupts: false,
                    record: None,
                    level_below: None,
                    quiet: false,
                },
            ),
            _ => {}
        }
    }

    // ---- shared pieces -------------------------------------------------------------------

    pub(super) fn caster_of(slot: &SpellSlot) -> u16 {
        slot.source.figure_index().unwrap_or(0)
    }

    /// The caster's power for `Params[i]` (0x006B1C30): `(charisma + 15) * Params[i] * 2 / 100`.
    pub(super) fn power(&self, caster: u16, row: &SpellRow, i: u8) -> u16 {
        let charisma = self
            .figure(caster)
            .map_or(0, |f| u32::from(f.stats.charisma.max()));
        power_amount(charisma, row.param(usize::from(i)))
    }

    pub(super) fn duration_ticks(row: &SpellRow, d: Duration) -> u16 {
        let ms = match d {
            Duration::Param(i) => row.param(usize::from(i)),
            Duration::Product(a, b) => row
                .param(usize::from(a))
                .wrapping_mul(row.param(usize::from(b))),
        };
        u16::try_from(ms_to_ticks(ms)).unwrap_or(u16::MAX)
    }

    pub(super) fn set_to_do(&mut self, index: u16, ticks: u16, additive: bool) -> u16 {
        let Some(s) = self.handlers.spell_table.get_mut(index) else {
            return 0;
        };
        s.to_do = if additive {
            s.to_do.saturating_add(ticks)
        } else {
            ticks
        };
        s.to_do
    }

    pub(super) fn set_key(&mut self, index: u16, k: u8, value: u32) {
        if let Some(s) = self.handlers.spell_table.get_mut(index) {
            s.xdata.insert(k, value);
        }
    }

    /// A record of a slot at a map position.
    pub(super) fn cell_effect(&mut self, kind: u16, slot: &SpellSlot, at: Cell, length: u32) {
        let source = slot
            .source
            .figure_index()
            .map_or(EffectAt::Nothing, EffectAt::Figure);
        self.add_visual_effect(kind, slot.spell, source, EffectAt::Cell(at), length);
    }

    /// The map position a slot aims at: its target cell, or its target figure's cell.
    pub(super) fn target_cell(&self, slot: &SpellSlot) -> Option<Cell> {
        match slot.target.kind {
            4 | 5 => Some(Cell::new(slot.target.x, slot.target.y)),
            1 => self.figure(slot.target.figure).map(|f| f.cell),
            _ => None,
        }
    }

    /// Every figure within `radius` of `centre` by the engine's distance (CGdFigureIterator
    /// 0x007195D0 / 0x00718F50: the longer axis plus 13/32 of the shorter), in the engine's visit
    /// order: the query box is cut into 8x8-cell blocks (the corners shifted right by 3,
    /// 0x007195D0) and walked block row by block row, the block's x inner (0x00719230); inside a
    /// block the figures come in the block's list order, which is the order they entered it. The
    /// sim keeps no such lists, so the slot index stands in for that last tie (SPELL-01-40).
    pub(crate) fn figures_within(&self, centre: Cell, radius: u16) -> Vec<u16> {
        let mut found: Vec<(u16, u16, u16)> = self
            .figures()
            .filter(|(_, f)| !f.is_free() && flight_distance(centre, f.cell) <= u32::from(radius))
            .map(|(i, f)| (f.cell.y >> 3, f.cell.x >> 3, i))
            .collect();
        found.sort_unstable();
        found.into_iter().map(|(_, _, i)| i).collect()
    }

    pub(super) fn alive_target(&self, figure: u16, need_valid: bool) -> bool {
        self.figure(figure)
            .is_some_and(|f| alive(f) && (!need_valid || valid_spell_target(f)))
    }

    pub(super) fn heal(&mut self, caster: u16, target: u16, amount: u16) {
        if let Some(t) = self.figure_mut(target) {
            let used = t.stats.life.used.saturating_sub(amount);
            t.stats.life.set_used(used);
        }
        self.handlers.events.push(GameEvent::Healed {
            caster,
            target,
            amount,
        });
    }

    /// Change one attribute's buff of `figure` by `delta` (the 0x006B58xx adders).
    pub(super) fn buff(&mut self, figure: u16, stat: AttributeId, delta: i32) {
        if let Some(f) = self.figure_mut(figure) {
            add_buff(f.stats.get_mut(stat), delta);
        }
    }

    /// Change one attribute's buff as a lasting spell effect does, and keep the bars in step
    /// (SPELL-01-32): a **stamina** change reads the Life maximum first, adds the byte, derives
    /// Life and Mana again from the blocks and rescales Life's `used`; a **wisdom** change does
    /// the same for Mana. The engine's six such handlers (0x00749330 Suffocation, 0x00736E40
    /// Endurance, 0x00731190 Brilliance, 0x00744BB0 Retention, 0x007370F0 Enlightenment,
    /// 0x00742700 Plague Area) and its per-type undo (0x0072B310 cases 99/0x75, 0x40/0x41/0x82)
    /// run exactly this: old maximum, `0x006B5C20`/`0x006B5C90`, `0x006FFF48`, `0x006B5CD0`/
    /// `0x006B5D50`. Mutation is NOT one of them (0x00740E60 and its undo case 199 write the
    /// bytes without the derive), so it keeps the bare [`World::buff`].
    pub(super) fn stat_change(&mut self, figure: u16, stat: AttributeId, delta: i32) {
        let old_max = match stat {
            AttributeId::Stamina => self.figure(figure).map(|f| f.stats.life.max()),
            AttributeId::Wisdom => self.figure(figure).map(|f| f.stats.mana.max()),
            _ => None,
        };
        self.buff(figure, stat, delta);
        let (Some(old_max), Some(units)) = (old_max, self.units.clone()) else {
            return;
        };
        let Some(f) = self.figure_mut(figure) else {
            return;
        };
        let hero = matches!(
            f.job.task,
            crate::figure::KIND_HERO | crate::figure::KIND_AVATAR
        );
        units.derive_life_mana(f, hero);
        match stat {
            AttributeId::Stamina => f.stats.life.rescale_used(old_max),
            _ => f.stats.mana.rescale_used(old_max),
        }
    }

    /// A warrior in an interruptible job lets go of it (0x005C1510 answers kinds 9 to 12,
    /// 0x006E3A40, 0x006F0EF0); a worker is only held.
    pub(super) fn interrupt(&mut self, target: u16) {
        let interrupt = self.figure(target).is_some_and(|f| {
            f.unit_id != 0x785
                && !crate::rts::is_civilian(f.job.task)
                && !matches!(f.job.id.0, 7 | 0x8A | 0x4A | 0x44 | 0x45 | 0x51 | 0x0E)
                && f.job.id != JobId::WARRIOR_NOTHING
        });
        if interrupt {
            self.stop_cast(target);
        }
    }

    /// A hypnosis stops any figure in an interruptible job (0x0073C980, 0x0073D3F0, 0x0073CD90:
    /// no kind test, and the teardown is on): a worker leaves its building with it.
    pub(super) fn stop_hypnotized(&mut self, target: u16) {
        let worker = self.figure(target).is_some_and(|f| {
            crate::rts::is_civilian(f.job.task) && crate::world::stop_job_allowed(f.job.id)
        });
        if worker {
            self.idle_worker(target);
        } else {
            self.interrupt(target);
        }
    }

    // ---- bolts -----------------------------------------------------------------------------

    /// One strike at one figure (Death 0x00733DB0, Pain 0x007418C0, Shock 0x00747310, Life Tap
    /// 0x0073F990, Suicide Death 0x00749570, Fire Shield 2 0x0073A7B0, Tower Pain 0x00741E90,
    /// Fire Bullet 0x00739E00, Life Tap Aura 0x0073FBF0): a resist roll, then a hit record of 25
    /// ticks and the damage, or a resisted record of 10.
    fn bolt_strike(&mut self, index: u16, b: Bolt) {
        let Some((slot, row, target)) = self.slot_with_target(index, b.needs_valid) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let resisted = self.resist_roll(&slot, target);
        if resisted {
            if b.provoke_on_resist {
                self.spell_aggro(caster, target);
            }
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
            self.spell_done(index);
            return;
        }
        let damage = match b.damage {
            BoltDamage::Param(i) => row.param16(usize::from(i)),
            BoltDamage::ShockCurve => {
                let int = self
                    .figure(target)
                    .map_or(0, |f| u32::from(f.stats.intelligence.max()));
                shock_damage(&row, int)
            }
        };
        self.note(
            &slot,
            target,
            "damage",
            i64::from(damage),
            damage_source(b.damage),
        );
        self.push_resolved(caster, target, slot.spell, false, damage);
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 25);
        let life_before = self
            .figure(target)
            .map_or(0, |f| f.stats.life.current().max(0) as u32);
        let damage = if b.set_roll {
            self.deal_cast_damage(index, caster, target, damage)
        } else {
            self.deal_spell_damage(caster, target, damage, false);
            damage
        };
        if let Some(i) = b.self_damage {
            let own = row.param16(usize::from(i));
            self.note(&slot, caster, "self damage", i64::from(own), param_name(i));
            self.deal_spell_damage(caster, caster, own, false);
        }
        if b.drain && caster != 0 && self.figure(caster).is_some_and(alive) {
            let gain = u16::try_from(u32::from(damage).min(life_before)).unwrap_or(u16::MAX);
            self.note(
                &slot,
                caster,
                "life drained",
                i64::from(gain),
                "min(damage dealt, target life)",
            );
            self.heal(caster, caster, gain);
        }
        self.spell_done(index);
    }

    /// Fire Burst (0x00739FC0), Fire Ball's burn (0x00739A20) and Poison (0x00742BE0): a resist
    /// roll; a hit deals `Params[first]` and then `Params[tick]` every `Params[interval]` ms.
    fn burn(&mut self, index: u16, b: Burn) {
        let Some((slot, row, target)) = self.slot_with_target(index, b.needs_valid) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        if b.needs_valid && !self.figure(caster).is_some_and(alive) {
            self.spell_done(index);
            return;
        }
        let interval =
            u16::try_from(ms_to_ticks(row.param(usize::from(b.interval)))).unwrap_or(u16::MAX);
        let count = slot.get(key::TICK_COUNT);
        if count == 0 {
            if self.resist_roll(&slot, target) {
                self.spell_aggro(caster, target);
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
                self.push_resolved(caster, target, slot.spell, true, 0);
                self.spell_done(index);
                return;
            }
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, b.hit_fx);
            if b.past_count {
                self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, target, 25);
            }
            self.set_key(index, key::TICK_COUNT, 1);
            self.set_to_do(index, interval, false);
            let damage = row.param16(usize::from(b.first));
            self.note(
                &slot,
                target,
                "first hit",
                i64::from(damage),
                param_name(b.first),
            );
            self.note(
                &slot,
                target,
                "interval ticks",
                i64::from(interval),
                param_name(b.interval),
            );
            self.push_resolved(caster, target, slot.spell, false, damage);
            self.deal_cast_damage(index, caster, target, damage);
            return;
        }
        self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, target, 25);
        let limit = row.param(usize::from(b.ticks));
        let more = if b.past_count {
            count <= limit
        } else {
            count < limit
        };
        if more {
            self.set_to_do(index, interval, false);
            self.set_key(index, key::TICK_COUNT, count + 1);
        }
        let mut damage = row.param16(usize::from(b.tick));
        if slot.get(key::DOUBLE_DAMAGE) == 1 {
            damage = damage.wrapping_mul(2);
        }
        self.note(&slot, target, "burn", i64::from(damage), param_name(b.tick));
        self.deal_spell_damage(caster, target, damage, true);
        if !more {
            self.spell_done(index);
        }
    }

    /// Ice 1 / Ice 2 (0x0073D7D0, 0x0073DA90): a resist roll; a hit freezes the target for
    /// `Params[0]` ms (FREEZED, slot flags 1 and 2, a warrior drops its job) and deals
    /// `Params[1]`; the second run thaws it.
    fn frost_bolt(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let runs = slot.get(key::AUX_TICKS) + 1;
        self.set_key(index, key::AUX_TICKS, runs);
        if runs != 1 {
            self.unfreeze(index);
            self.spell_done(index);
            return;
        }
        let caster = Self::caster_of(&slot);
        if self.resist_roll(&slot, target) {
            self.spell_aggro(caster, target);
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_done(index);
            return;
        }
        let lasts = Self::duration_ticks(&row, Duration::Param(0));
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, u32::from(lasts));
        self.set_to_do(index, lasts, false);
        let damage = row.param16(1);
        self.note(&slot, target, "damage", i64::from(damage), "Params[1]");
        self.note(
            &slot,
            target,
            "frozen ticks",
            i64::from(lasts),
            "Params[0] ms",
        );
        self.push_resolved(caster, target, slot.spell, false, damage);
        self.deal_spell_damage(caster, target, damage, false);
        if self.figure(target).is_some_and(alive) {
            if let Some(f) = self.figure_mut(target) {
                f.flags |= figure_flags::FREEZED | HAS_SPELLS;
            }
            if let Some(s) = self.handlers.spell_table.get_mut(index) {
                s.flags |= slot_flags::UNFREEZE | slot_flags::CHECK_SPELLS_BEFORE_JOB2;
            }
            self.interrupt(target);
        } else {
            self.spell_done(index);
        }
    }

    // ---- heals -----------------------------------------------------------------------------

    /// Healing (0x0073C070), Suicide Heal (0x007497A0), Healing Aura's heal (0x0073C770), Holy
    /// Touch (0x0073C8C0): unless the target carries Remediless (line 0x29), a hit record of 35
    /// ticks and the heal. The healing set is asked by the two heals of the caster's power only
    /// (one draw for a wearer), and of those only Healing stops at 0x7FFE; the aura's heal and
    /// Holy Touch give their number as it is and draw nothing.
    fn heal_one(&mut self, index: u16, h: Heal) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let allowed = !h.sacrifice
            || (caster != target
                && match (self.figure(caster), self.figure(target)) {
                    (Some(c), Some(t)) => self.friends(c, t),
                    _ => false,
                });
        if allowed && !self.has_spell_line(target, super::REMEDILESS_LINE) {
            let (amount, source) = match h.amount {
                HealAmount::Charisma(i) => (
                    self.power(caster, &row, i),
                    "(caster charisma + 15) * Params[0] * 2 / 100",
                ),
                HealAmount::Param(i) => (row.param16(usize::from(i)), "Params[0]"),
                HealAmount::Full => (
                    self.figure(target).map_or(0, |f| f.stats.life.used),
                    "the target's missing life",
                ),
            };
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 35);
            let amount = match h.amount {
                HealAmount::Charisma(_) => {
                    let power = self.set_double(caster, crate::items::set_effect::HEALING, amount);
                    if h.sacrifice {
                        power
                    } else {
                        power.min(HEAL_CAP)
                    }
                }
                HealAmount::Param(_) | HealAmount::Full => amount,
            };
            self.note(&slot, target, "heal", i64::from(amount), source);
            self.heal(caster, target, amount);
            if h.sacrifice {
                let own = row.param16(1);
                self.note(&slot, caster, "self damage", i64::from(own), "Params[1]");
                self.deal_spell_damage(caster, caster, own, false);
            }
        }
        self.spell_done(index);
    }

    /// Healing Area (0x0073C250): the caster's power (`Params[1]`, at most 0x7FFE) to every
    /// friend of the caster within `Params[0]` of the position; a friend under Remediless shows a
    /// resisted record instead.
    fn heal_area(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let (Some(row), Some(at)) = (
            self.handlers.spells.row(slot.spell).cloned(),
            self.target_cell(&slot),
        ) else {
            self.spell_done(index);
            return;
        };
        let caster = Self::caster_of(&slot);
        // One roll of the healing set for the whole cast, before anyone is healed.
        let power = self.power(caster, &row, 1);
        let amount = self
            .set_double(caster, crate::items::set_effect::HEALING, power)
            .min(HEAL_CAP);
        let radius = row.param16(0);
        self.cell_effect(fx::SPELL_HIT_TARGET, &slot, at, 25);
        for f in self.figures_within(at, radius) {
            let friend = match (self.figure(caster), self.figure(f)) {
                (Some(c), Some(t)) => alive(t) && self.friends(c, t),
                _ => false,
            };
            if !friend {
                continue;
            }
            if self.has_spell_line(f, super::REMEDILESS_LINE) {
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, f, 10);
            } else {
                self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, 25);
                self.note(
                    &slot,
                    f,
                    "heal",
                    i64::from(amount),
                    "(caster charisma + 15) * Params[1] * 2 / 100",
                );
                self.heal(caster, f, amount);
            }
        }
        self.spell_done(index);
    }

    /// Sentinel Healing (0x00746AB0): the hurt friends within `Params[0]` of the position (at
    /// most 50), the **least** hurt first (by life percent), each healed by the caster's power of
    /// `Params[1 + rank]`; one roll of the healing set, made when anyone is hurt, doubles all.
    fn sentinel_healing(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let (Some(row), Some(at)) = (
            self.handlers.spells.row(slot.spell).cloned(),
            self.target_cell(&slot),
        ) else {
            self.spell_done(index);
            return;
        };
        let caster = Self::caster_of(&slot);
        self.cell_effect(fx::SPELL_HIT_TARGET, &slot, at, 25);
        let mut hurt: Vec<(u16, i32)> = Vec::new();
        for f in self.figures_within(at, row.param16(0)) {
            let take = match (self.figure(caster), self.figure(f)) {
                (Some(c), Some(t)) => {
                    alive(t)
                        && self.friends(c, t)
                        && t.stats.life.used != 0
                        && !self.has_spell_line(f, super::REMEDILESS_LINE)
                }
                _ => false,
            };
            if take && hurt.len() < 50 {
                let percent = self.figure(f).map_or(100, |t| t.stats.life.percent_left());
                hurt.push((f, percent));
            }
        }
        // The engine's exchange sort: a later figure trades places with an earlier one whenever
        // its life percent is higher, so the least hurt comes first.
        for i in 0..hurt.len() {
            for j in i + 1..hurt.len() {
                let higher = matches!((hurt.get(i), hurt.get(j)), (Some(a), Some(b)) if b.1 > a.1);
                if higher {
                    hurt.swap(i, j);
                }
            }
        }
        // `set_double` of 1 answers 2 on the roll and 1 otherwise.
        let factor = if hurt.is_empty() {
            1
        } else {
            self.set_double(caster, crate::items::set_effect::HEALING, 1)
        };
        for (rank, (f, _)) in hurt.into_iter().enumerate() {
            let Some(i) = u8::try_from(rank + 1).ok().filter(|i| *i < 10) else {
                break;
            };
            let amount = self.power(caster, &row, i).wrapping_mul(factor);
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, 25);
            self.note(
                &slot,
                f,
                "heal",
                i64::from(amount),
                "(caster charisma + 15) * Params[1 + rank] * 2 / 100",
            );
            self.heal(caster, f, amount);
        }
        self.spell_done(index);
    }

    /// Regenerate (0x00743F60): every `Params[1]` ms the caster's power (`Params[0]`) of life,
    /// `Params[2]` times; a hit record (15 ticks) on the first heal and every fourth.
    fn regenerate(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let runs = slot.get(key::AUX_TICKS) + 1;
        self.set_key(index, key::AUX_TICKS, runs);
        if runs > row.param(2) || (runs == 1 && !self.refresh(index)) {
            self.spell_done(index);
            return;
        }
        if runs & 3 == 0 || runs == 1 {
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 15);
        }
        let caster = Self::caster_of(&slot);
        let amount = self.power(caster, &row, 0);
        self.note(
            &slot,
            target,
            "heal",
            i64::from(amount),
            "(caster charisma + 15) * Params[0] * 2 / 100",
        );
        self.heal(caster, target, amount);
        let interval = Self::duration_ticks(&row, Duration::Param(1));
        self.set_to_do(index, interval, false);
    }

    // ---- mana ------------------------------------------------------------------------------

    pub(super) fn mana_now(&self, figure: u16) -> u16 {
        self.figure(figure).map_or(0, |f| {
            u16::try_from(f.stats.mana.current().max(0)).unwrap_or(0)
        })
    }

    pub(super) fn change_mana_used(&mut self, figure: u16, delta: i32) {
        if let Some(f) = self.figure_mut(figure) {
            let used = (i32::from(f.stats.mana.used) + delta).clamp(0, i32::from(u16::MAX));
            f.stats.mana.set_used(used as u16);
        }
    }

    /// Mana Tap (0x007401A0, 0x007403D0), Sacrifice Mana (0x00746240), Cannibalize
    /// (0x007313A0).
    fn mana_move(&mut self, index: u16, m: ManaMove) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        match m {
            ManaMove::Tap => {
                self.spell_aggro(caster, target);
                if self.resist_roll(&slot, target) {
                    self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
                    self.push_resolved(caster, target, slot.spell, true, 0);
                } else {
                    self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 25);
                    let amount = self.power(caster, &row, 0).min(self.mana_now(target));
                    self.note(
                        &slot,
                        target,
                        "mana taken",
                        i64::from(amount),
                        "min((caster charisma + 15) * Params[0] * 2 / 100, target mana)",
                    );
                    self.change_mana_used(target, i32::from(amount));
                    if caster != 0 && self.figure(caster).is_some_and(alive) {
                        self.change_mana_used(caster, -i32::from(amount));
                    }
                    self.push_resolved(caster, target, slot.spell, false, 0);
                }
            }
            ManaMove::Sacrifice => {
                self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 25);
                let amount = self.power(caster, &row, 0);
                self.note(
                    &slot,
                    target,
                    "mana given",
                    i64::from(amount),
                    "(caster charisma + 15) * Params[0] * 2 / 100",
                );
                self.change_mana_used(target, -i32::from(amount));
                self.change_mana_used(caster, i32::from(amount));
            }
            ManaMove::Cannibalize => {
                if caster == target {
                    self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 25);
                    let gain = row.param(1).min(i32::MAX as u32) as i32;
                    let hurt = row.param16(0);
                    self.note(&slot, target, "mana gained", i64::from(gain), "Params[1]");
                    self.note(&slot, target, "self damage", i64::from(hurt), "Params[0]");
                    self.change_mana_used(target, -gain);
                    self.deal_spell_damage(caster, target, hurt, false);
                }
            }
        }
        self.spell_done(index);
    }

    // ---- lasting changes ------------------------------------------------------------------

    /// Curses (Slowness 0x00747B80, Weaken 0x0074AA10, ...) and blessings (Strength 0x00748DB0,
    /// Guard 0x0073BAD0, ...): the first run takes hold for the duration and changes the
    /// attributes; the second run (or EndSpell) undoes them.
    fn modifier(&mut self, index: u16, m: Modifier) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        // Charisma (0x00731BF0) works only on the caster itself.
        if slot.job == CHARISMA_JOB && caster != target {
            self.spell_done(index);
            return;
        }
        if slot.get(key::AUX_TICKS) != 0 {
            if m.provoke == Provoke::EveryRun {
                self.spell_aggro(caster, target);
            }
            self.undo_modifier(&slot, &row, target, &m);
            self.spell_done(index);
            return;
        }
        if matches!(m.provoke, Provoke::First | Provoke::EveryRun) {
            self.spell_aggro(caster, target);
        }
        if let Some(resisted_fx) = m.resist {
            if self.resist_roll(&slot, target) {
                if resisted_fx != 0 {
                    self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, resisted_fx);
                }
                self.push_resolved(caster, target, slot.spell, true, 0);
                self.spell_done(index);
                return;
            }
        }
        if m.refresh && !self.refresh(index) {
            self.spell_done(index);
            return;
        }
        let lasts = Self::duration_ticks(&row, m.duration);
        let to_do = self.set_to_do(index, lasts, m.additive);
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, u32::from(to_do));
        self.set_key(index, key::AUX_TICKS, 1);
        self.note(
            &slot,
            target,
            "lasts ticks",
            i64::from(lasts),
            duration_name(m.duration),
        );
        for change in m.changes {
            let delta = match change.amount {
                Amount::Param(i) => {
                    let byte = (row.param(usize::from(i)) & 0xFF) as u8 as i8;
                    self.note(
                        &slot,
                        target,
                        stat_name(change.stat),
                        i64::from(if m.lower {
                            -i32::from(byte)
                        } else {
                            i32::from(byte)
                        }),
                        param_name(i),
                    );
                    if m.lower {
                        -i32::from(byte)
                    } else {
                        i32::from(byte)
                    }
                }
                Amount::Charisma(i) => {
                    let power = self.power(caster, &row, i);
                    let buff = self
                        .figure(target)
                        .map_or(0, |f| f.stats.get(change.stat).buff);
                    let gain = clamp_gain(buff, u32::from(power));
                    self.set_key(index, change.key, gain as u8 as u32);
                    self.note(
                        &slot,
                        target,
                        stat_name(change.stat),
                        i64::from(gain),
                        "(caster charisma + 15) * Params[i] * 2 / 100, buff held at 100",
                    );
                    i32::from(gain)
                }
            };
            self.stat_change(target, change.stat, delta);
        }
        self.push_resolved(caster, target, slot.spell, false, 0);
        if m.provoke == Provoke::OnHit {
            self.spell_aggro(caster, target);
        }
    }

    /// The undo of a lasting change by its spell **line** (0x0072B310), for a spell that ends
    /// before its time: replaced by Refresh, or its figure dies. The handlers' own second run does
    /// not come here, and three things differ from it:
    /// - Dark Banishing (0x24) and Guard (0x36) have no case: the change stays on the figure;
    /// - Fast Fighting (0x76) takes back the row's plain `Params[0]`, not the gain it kept;
    /// - nothing asks whether the spell had taken hold: of two curses of one line that arrive in
    ///   the same tick, the first to run takes back what the other never did.
    ///
    /// The engine first asks whether the figure carries the line (0x006FE4EA). Both callers found
    /// the slot on that figure's own list, so the answer is always yes.
    pub(super) fn undo_change(&mut self, index: u16) {
        const DARK_BANISHING: u16 = 0x24;
        const GUARD: u16 = 0x36;
        const FAST_FIGHTING: u16 = 0x76;
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let (Some(t), Some(row)) = (
            slot.target.figure_index(),
            self.handlers.spells.row(slot.spell).cloned(),
        ) else {
            return;
        };
        match super::handler_kind(slot.job) {
            Some(Kind::Modifier(_)) if matches!(slot.line, DARK_BANISHING | GUARD) => {}
            Some(Kind::Modifier(_)) if slot.line == FAST_FIGHTING => {
                let plain = i32::from((row.param(0) & 0xFF) as u8 as i8);
                self.stat_change(t, AttributeId::FightSpeed, -plain);
            }
            Some(Kind::Modifier(m)) => self.undo_modifier(&slot, &row, t, &m),
            Some(Kind::Leech) => self.undo_leech(&row, t),
            Some(Kind::Sanctify) => self.undo_sanctify(&row, t),
            Some(Kind::Mutation) => self.undo_mutation(&slot, t),
            _ => {}
        }
    }

    pub(super) fn undo_modifier(
        &mut self,
        slot: &SpellSlot,
        row: &SpellRow,
        target: u16,
        m: &Modifier,
    ) {
        for change in m.changes {
            let delta = match change.amount {
                Amount::Param(i) => {
                    let byte = i32::from((row.param(usize::from(i)) & 0xFF) as u8 as i8);
                    if m.lower {
                        byte
                    } else {
                        -byte
                    }
                }
                Amount::Charisma(_) => -i32::from((slot.get(change.key) & 0xFF) as u8 as i8),
            };
            self.stat_change(target, change.stat, delta);
        }
    }

    /// The area curses and blessings (Decay 2 0x00734390, Slowness Area 0x00747DD0, Quickness
    /// Area 0x00743400, ...): on the first run every figure within the radius of the position
    /// takes the change (curses: a resist roll each, the figure provoked first) and carries the
    /// spell; on the second run each figure that still carries it is restored.
    fn area_modifier(&mut self, index: u16, m: AreaModifier) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let (Some(row), Some(at)) = (
            self.handlers.spells.row(slot.spell).cloned(),
            self.target_cell(&slot),
        ) else {
            self.spell_done(index);
            return;
        };
        if slot.get(key::AUX_TICKS) != 0 {
            self.undo_area_modifier(index, &slot, &m);
            self.spell_done(index);
            return;
        }
        self.set_key(index, key::AUX_TICKS, 1);
        let lasts = Self::duration_ticks(&row, Duration::Param(m.duration));
        self.set_to_do(index, lasts, false);
        self.cell_effect(fx::SPELL_HIT_TARGET, &slot, at, 25);
        let caster = Self::caster_of(&slot);
        let amount = (row.param(usize::from(m.amount)) & 0xFF) as u8 as i8;
        let radius = row.param16(usize::from(m.radius));
        self.note(&slot, 0, "radius", i64::from(radius), param_name(m.radius));
        self.note(
            &slot,
            0,
            "lasts ticks",
            i64::from(lasts),
            param_name(m.duration),
        );
        for f in self.figures_within(at, radius) {
            if !self.alive_target(f, m.resist) {
                continue;
            }
            if let Some(line) = m.enemies_without {
                let enemy = match (self.figure(caster), self.figure(f)) {
                    (Some(c), Some(t)) => self.enemies(c, t),
                    _ => false,
                };
                if !enemy || self.has_spell_line(f, line) {
                    continue;
                }
            }
            if m.resist {
                self.spell_aggro(caster, f);
                if self.resist_roll(&slot, f) {
                    self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, f, 10);
                    continue;
                }
            }
            let delta = if m.lower {
                -i32::from(amount)
            } else {
                i32::from(amount)
            };
            for stat in m.stats {
                self.stat_change(f, *stat, delta);
                self.note(
                    &slot,
                    f,
                    stat_name(*stat),
                    i64::from(delta),
                    param_name(m.amount),
                );
            }
            self.handlers.spell_table.link(f, index);
            if let Some(t) = self.figure_mut(f) {
                t.flags |= HAS_SPELLS;
            }
            let length = m.hit_fx.unwrap_or(u32::from(lasts));
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, length);
        }
    }

    fn undo_area_modifier(&mut self, index: u16, slot: &SpellSlot, m: &AreaModifier) {
        let Some(row) = self.handlers.spells.row(slot.spell).cloned() else {
            return;
        };
        let amount = i32::from((row.param(usize::from(m.amount)) & 0xFF) as u8 as i8);
        let holders = self.handlers.spell_table.holders(index);
        for f in holders {
            if self.handlers.spell_table.unlink(f, index) {
                for stat in m.stats {
                    self.stat_change(f, *stat, if m.lower { amount } else { -amount });
                }
            }
        }
    }

    // ---- areas -----------------------------------------------------------------------------

    /// Fire Resistance (0x0073A3E0), cast at a position: `Params[0]` fire resistance for every
    /// living figure of the caster's owner, wherever on the map it stands, each with a hit record
    /// of 20 ticks; after another `Params[1]` ms every figure of that owner then living loses it,
    /// a newcomer included. EndSpell has no arm for it, so a dispel takes nothing back.
    fn fire_ward(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let Some(row) = self
            .handlers
            .spells
            .row(slot.spell)
            .filter(|_| slot.target.kind == 5)
            .cloned()
        else {
            self.spell_done(index);
            return;
        };
        let owner = self.figure(Self::caster_of(&slot)).map_or(0, |c| c.owner);
        let side: Vec<u16> = self
            .figures()
            .filter(|(_, f)| alive(f) && f.owner == owner)
            .map(|(i, _)| i)
            .collect();
        let amount = i32::from((row.param(0) & 0xFF) as u8 as i8);
        if slot.get(key::AUX_TICKS) == 0 {
            let lasts = Self::duration_ticks(&row, Duration::Param(1));
            self.set_to_do(index, lasts, true);
            self.set_key(index, key::AUX_TICKS, 1);
            for f in side {
                self.add_slotted_effect(
                    index,
                    fx::SPELL_HIT_TARGET,
                    slot.spell,
                    EffectAt::Figure(Self::caster_of(&slot)),
                    EffectAt::Figure(f),
                    20,
                );
                self.stat_change(f, AttributeId::ResistFire, amount);
            }
            return;
        }
        for f in side {
            self.stat_change(f, AttributeId::ResistFire, -amount);
        }
        self.spell_done(index);
    }

    /// Tower Extinct (0x00738A50): around the caster within `Params[1]`, every enemy whose life is
    /// at most `Params[0]` dies, without a resist roll; one with more is only shown the hit. A
    /// carrier of line 0xA4 and the three figures of [`EXTINCT_SPARES`] resist and are provoked.
    fn tower_extinct(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let (Some(row), Some(centre), 1) = (
            self.handlers.spells.row(slot.spell).cloned(),
            self.figure(caster).map(|f| f.cell),
            slot.target.kind,
        ) else {
            self.spell_done(index);
            return;
        };
        self.cell_effect(fx::SPELL_HIT_TARGET, &slot, centre, 25);
        for f in self.figures_within(centre, row.param16(1)) {
            let Some(t) = self.figure(f) else { continue };
            let enemy = alive(t)
                && valid_spell_target(t)
                && self.figure(caster).is_some_and(|c| self.enemies(c, t));
            if !enemy {
                continue;
            }
            let life = t.stats.life.current().max(0) as u16;
            if EXTINCT_SPARES.contains(&t.npc_id) || self.has_spell_line(f, EXTINCT_WARD_LINE) {
                self.spell_aggro(caster, f);
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, f, 10);
                self.push_resolved(caster, f, slot.spell, true, 0);
                continue;
            }
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, 25);
            if u32::from(life) <= row.param(0) {
                self.push_resolved(caster, f, slot.spell, false, life);
                self.deal_spell_damage(caster, f, life, false);
            }
        }
        self.spell_done(index);
    }

    /// Pain Area (0x00741AF0), Shockwave (0x00747580), Extinct (0x00738670): one
    /// strike at every enemy of the caster around the centre, each with its own resist roll.
    fn area_strike(&mut self, index: u16, s: AreaStrike) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let Some(row) = self.handlers.spells.row(slot.spell).cloned() else {
            self.spell_done(index);
            return;
        };
        let caster = Self::caster_of(&slot);
        let (centre, radius) = match s {
            AreaStrike::Damage => (self.target_cell(&slot), row.param16(1)),
            AreaStrike::Shock => (self.figure(caster).map(|f| f.cell), row.param16(4)),
            AreaStrike::Extinct => (self.figure(caster).map(|f| f.cell), row.param16(1)),
        };
        let Some(centre) = centre else {
            self.spell_done(index);
            return;
        };
        let shown = self.target_cell(&slot).unwrap_or(centre);
        self.cell_effect(fx::SPELL_HIT_TARGET, &slot, shown, 25);
        self.note(
            &slot,
            0,
            "radius",
            i64::from(radius),
            if s == AreaStrike::Shock {
                "Params[4]"
            } else {
                "Params[1]"
            },
        );
        for f in self.figures_within(centre, radius) {
            let hostile = match (self.figure(caster), self.figure(f)) {
                (Some(c), Some(t)) => alive(t) && valid_spell_target(t) && self.enemies(c, t),
                _ => false,
            };
            if !hostile {
                continue;
            }
            if self.resist_roll(&slot, f) {
                self.spell_aggro(caster, f);
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, f, 10);
                self.push_resolved(caster, f, slot.spell, true, 0);
                continue;
            }
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, 25);
            let damage = match s {
                AreaStrike::Damage => row.param16(0),
                AreaStrike::Shock => {
                    let int = self
                        .figure(f)
                        .map_or(0, |t| u32::from(t.stats.intelligence.max()));
                    shock_damage(&row, int)
                }
                AreaStrike::Extinct => {
                    let Some(t) = self.figure(f) else { continue };
                    let life = t.stats.life.current().max(0) as u32;
                    if life <= row.param(0) {
                        life as u16
                    } else if t.stats.life.used == 0 {
                        continue;
                    } else {
                        let missing = (100 - t.stats.life.percent_left()).max(0) as u32;
                        (missing * row.param(0) / 100) as u16
                    }
                }
            };
            self.note(
                &slot,
                f,
                "damage",
                i64::from(damage),
                match s {
                    AreaStrike::Damage => "Params[0]",
                    AreaStrike::Shock => "Shock curve of Params[0..4]",
                    AreaStrike::Extinct => {
                        "the life left at most Params[0], else the missing share of Params[0]"
                    }
                },
            );
            self.push_resolved(caster, f, slot.spell, false, damage);
            // Extinct (0x00738670) makes no roll for the set.
            if s == AreaStrike::Extinct {
                self.deal_spell_damage(caster, f, damage, false);
            } else {
                self.deal_cast_damage(index, caster, f, damage);
            }
        }
        self.spell_done(index);
    }

    /// Acid Cloud (0x0072E370): a cloud on the position for `Params[1] * Params[2]` ms; every
    /// `Params[1]` ms, `Params[2]` times, each figure inside `Params[0]` other than the caster
    /// whose race is marked by the race table (chunk 2022 flag 2, here: every race) rolls the
    /// resist and takes `Params[3]`.
    fn acid_cloud(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let (Some(row), Some(at)) = (
            self.handlers.spells.row(slot.spell).cloned(),
            self.target_cell(&slot)
                .filter(|_| slot.target.kind == 5 || slot.target.kind == 4),
        ) else {
            self.spell_done(index);
            return;
        };
        let caster = Self::caster_of(&slot);
        if slot.get(key::AUX_TICKS) == 0 {
            let lasts = ms_to_ticks(row.param(1).wrapping_mul(row.param(2)));
            self.cell_effect(fx::SPELL_HIT_TARGET, &slot, at, lasts);
        }
        let runs = slot.get(key::AUX_TICKS) + 1;
        self.set_key(index, key::AUX_TICKS, runs);
        if runs >= row.param(2) {
            self.spell_done(index);
            return;
        }
        for f in self.figures_within(at, row.param16(0)) {
            if f == caster || !self.alive_target(f, true) {
                continue;
            }
            // The engine's race test (0x0072E370): only a figure whose race row's Flags byte has
            // bit 1 (0x02) takes the cloud; the bit's meaning is not established (RACE-01-10 names
            // 0x01 undead, 0x04 prey, 0x08 animal, 0x10, 0x20, 0x40 - not this one).
            let race = self
                .figure(f)
                .map_or(0, |t| self.handlers.spells.race_flags(t.race));
            if race & 0x02 == 0 {
                continue;
            }
            if self.resist_roll(&slot, f) {
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, f, 10);
            } else {
                self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, 10);
                let damage = row.param16(3);
                self.note(&slot, f, "damage", i64::from(damage), "Params[3]");
                self.deal_shown_spell_damage(caster, f, damage);
            }
        }
        let interval = Self::duration_ticks(&row, Duration::Param(1));
        self.set_to_do(index, interval, false);
    }

    /// Rain of Fire (0x00743730), Blizzard (0x00730E00), Rain of Stone (0x00748640): a record on
    /// the position, then `Params[1]` waves every `Params[0]` ms of `Params[3]` falls each at a
    /// random cell of the `(Params[2] + 1) * Params[2] * 4` nearest around the position, each
    /// starting after a random part of the wave interval and falling for 20 ticks. A fall that
    /// lands casts the sub-spell `Params[4]` (or deals `Params[4]` physical damage) on the 3x3
    /// cells under it and shows its hit.
    fn rain(&mut self, index: u16, r: Rain) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let Some(row) = self.handlers.spells.row(slot.spell).cloned() else {
            self.spell_done(index);
            return;
        };
        let at = Cell::new(slot.target.x, slot.target.y);
        if !matches!(slot.target.kind, 4 | 5) {
            self.spell_done(index);
            return;
        }
        let source = Self::caster_of(&slot);
        if slot.get(key::AUX_TICKS) == 0 {
            self.cell_effect(fx::SPELL_HIT_TARGET, &slot, at, 25);
        }
        let waves = slot.get(key::AUX_TICKS) + 1;
        self.set_key(index, key::AUX_TICKS, waves);
        if waves > row.param(1) {
            self.spell_done(index);
            return;
        }
        let interval = Self::duration_ticks(&row, Duration::Param(0));
        let ring = row.param(2);
        let cells =
            u16::try_from((ring + 1).wrapping_mul(ring).wrapping_mul(4)).unwrap_or(u16::MAX);
        let edge = i32::from(self.grid.size()) - 1;
        let offsets = spiral();
        if waves == 1 {
            self.note(&slot, 0, "waves", i64::from(row.param(1)), "Params[1]");
            self.note(
                &slot,
                0,
                "wave interval ticks",
                i64::from(interval),
                "Params[0] ms",
            );
            self.note(
                &slot,
                0,
                "falls per wave",
                i64::from(row.param(3)),
                "Params[3]",
            );
            self.note(
                &slot,
                0,
                "cells around",
                i64::from(cells) + 1,
                "(Params[2] + 1) * Params[2] * 4 + 1",
            );
        }
        for _ in 0..row.param(3).min(1000) {
            let cell = loop {
                let pick = usize::from(self.rng.draw(cells));
                let (dx, dy) = offsets.get(pick).copied().unwrap_or((0, 0));
                let x = i32::from(at.x) + i32::from(dx);
                let y = i32::from(at.y) + i32::from(dy);
                if x > 0 && y > 0 && x < edge && y < edge {
                    break Cell::new(x as u16, y as u16);
                }
            };
            let delay = u64::from(self.rng.draw(interval));
            let start = self.tick + delay;
            let source_at = if source != 0 {
                EffectAt::Figure(source)
            } else {
                EffectAt::Nothing
            };
            let line = row.line;
            self.visual_effects.add(crate::effects::VisualEffect {
                kind: r.fall,
                line,
                spell: slot.spell,
                slot: slot.index,
                source: source_at,
                target: EffectAt::Cell(cell),
                start,
                length: 20,
                stopped: None,
            });
            let payload = if r.physical {
                Payload::Physical(row.param16(4))
            } else {
                Payload::SubSpell(row.param16(4))
            };
            self.handlers.spell_table.deliveries.push(Delivery {
                due: start + 20,
                source,
                target: 0,
                at: cell,
                spell: slot.spell,
                payload,
                direct: false,
                follow_up: Some(r.hit),
                spell_damage: false,
            });
        }
        self.set_to_do(index, interval, false);
    }

    /// Fire Ball 1 (0x00739750) and the elemental almightiness (0x007376F0, 0x0072E9D0): a hit
    /// record that flies `distance * 1400 / 5000` ticks (at least 1) from the caster to the
    /// target and then casts the sub-spell `Params[i]` on it (Fire Ball's burn, line 147).
    fn missile(&mut self, index: u16, sub: u8) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let flight = self.flight_ticks(caster, target);
        // The record lasts the flight, but the hit cue it shows (the Fire Ball's burst, 0.5 s)
        // is authored longer than a short flight: the cue plays out (draft, G3), the delivery
        // below still lands at the flight's end.
        self.spell_effect(
            fx::SPELL_HIT_TARGET,
            &slot,
            target,
            flight.max(MISSILE_CUE_TICKS),
        );
        let sub_spell = row.param16(usize::from(sub));
        self.note(
            &slot,
            target,
            "flight ticks",
            i64::from(flight),
            "distance * 1400 / 5000",
        );
        self.note(
            &slot,
            target,
            "sub-spell",
            i64::from(sub_spell),
            param_name(sub),
        );
        let at = self.figure(target).map_or(Cell::default(), |f| f.cell);
        self.handlers.spell_table.deliveries.push(Delivery {
            due: self.tick + u64::from(flight),
            source: caster,
            target,
            at,
            spell: slot.spell,
            payload: Payload::SubSpell(sub_spell),
            direct: true,
            follow_up: None,
            spell_damage: false,
        });
        self.spell_done(index);
    }

    /// A wave (0x0074A5A0): the number of targets is `Params[0]`, plus one for each of
    /// `Params[1]`, `Params[2]` with `roll(100) <= Params[i]`; the enemies of the caster within
    /// `Params[4]` of it that are valid targets, up to that number, each get a projectile record
    /// (24) that flies `distance * 1400 / 1000` ticks (at least 1) and casts the sub-spell
    /// `Params[3]` on it.
    fn wave(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let (Some(row), Some(c)) = (
            self.handlers.spells.row(slot.spell).cloned(),
            self.figure(caster).filter(|f| alive(f)).cloned(),
        ) else {
            self.spell_done(index);
            return;
        };
        let mut count = row.param(0);
        for i in [1usize, 2] {
            if u32::from(self.rng.draw(100)) <= row.param(i) {
                count += 1;
            }
        }
        self.note(
            &slot,
            caster,
            "targets",
            i64::from(count),
            "Params[0] + chances Params[1], Params[2]",
        );
        let sub = row.param16(3);
        for f in self.figures_within(c.cell, row.param16(4)) {
            if count == 0 {
                break;
            }
            let hit = match self.figure(f) {
                Some(t) => alive(t) && valid_spell_target(t) && self.enemies(&c, t),
                None => false,
            };
            if !hit {
                continue;
            }
            let at = self.figure(f).map_or(c.cell, |t| t.cell);
            let flight = (flight_distance(c.cell, at) * 1400 / 1000).max(1);
            self.add_visual_effect(
                fx::PROJECTILE,
                slot.spell,
                EffectAt::Figure(caster),
                EffectAt::Figure(f),
                flight,
            );
            self.handlers.spell_table.deliveries.push(Delivery {
                due: self.tick + u64::from(flight),
                source: caster,
                target: f,
                at,
                spell: slot.spell,
                payload: Payload::SubSpell(sub),
                direct: true,
                follow_up: None,
                spell_damage: false,
            });
            self.note(&slot, f, "wave sub-spell", i64::from(sub), "Params[3]");
            count -= 1;
        }
        self.spell_done(index);
    }

    pub(super) fn flight_ticks(&self, from: u16, to: u16) -> u32 {
        match (self.figure(from), self.figure(to)) {
            (Some(a), Some(b)) => (flight_distance(a.cell, b.cell) * 1400 / 5000).max(1),
            _ => 1,
        }
    }

    // ---- holds -------------------------------------------------------------------------------

    /// Invulnerability (0x0073F7D0), the shields (0x0073A610, 0x0073E210), Ice Shield 3
    /// (0x0073E3B0), Remediless (0x00744750), Death Grasp (0x00733FC0), Cloak of Nor
    /// (0x00743020), job 7 (0x00730BC0): the first run marks the target (figure and slot flags)
    /// for the duration; the second run takes the marks back.
    fn hold(&mut self, index: u16, h: Hold) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        if slot.get(key::AUX_TICKS) != 0 {
            self.release_hold(index, &h);
            self.spell_done(index);
            return;
        }
        let caster = Self::caster_of(&slot);
        if h.provoke == Provoke::First {
            self.spell_aggro(caster, target);
        }
        let too_high = h.level_below.is_some_and(|i| {
            u32::from(self.figure(target).map_or(0, |f| f.level)) >= row.param(usize::from(i))
        });
        if too_high {
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_done(index);
            return;
        }
        if let Some(resisted_fx) = h.resist {
            if self.resist_roll(&slot, target) {
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, resisted_fx);
                self.push_resolved(caster, target, slot.spell, true, 0);
                self.spell_done(index);
                return;
            }
        }
        if h.refresh && !self.refresh(index) {
            self.spell_done(index);
            return;
        }
        self.set_key(index, key::AUX_TICKS, 1);
        let lasts = Self::duration_ticks(&row, h.duration);
        let to_do = self.set_to_do(index, lasts, h.additive);
        if !h.quiet {
            let (kind, length) = h.record.unwrap_or((fx::SPELL_HIT_TARGET, u32::from(to_do)));
            self.spell_effect(kind, &slot, target, length);
        }
        self.note(
            &slot,
            target,
            "lasts ticks",
            i64::from(lasts),
            duration_name(h.duration),
        );
        if let Some(f) = self.figure_mut(target) {
            f.flags |= h.figure_flags | HAS_SPELLS;
        }
        if let Some(s) = self.handlers.spell_table.get_mut(index) {
            s.flags |= h.slot_flags;
        }
        self.push_resolved(caster, target, slot.spell, false, 0);
        if h.interrupts {
            self.interrupt(target);
        }
    }

    /// A hold lets go: each figure flag it set is cleared unless another spell on the figure
    /// still holds the same slot flag (0x0072A5A0 FREEZED, 0x0072A4F0 job-2 check, 0x0072A470
    /// battle check).
    pub(super) fn release_hold(&mut self, index: u16, h: &Hold) {
        let Some(slot) = self.handlers.spell_table.get_mut(index) else {
            return;
        };
        slot.flags &= !h.slot_flags;
        let Some(t) = slot.target.figure_index() else {
            return;
        };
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
            if h.slot_flags & slot_flag == 0 || h.figure_flags & figure_flag == 0 {
                continue;
            }
            let held = table
                .on_figure(t)
                .iter()
                .any(|i| *i != index && table.get(*i).is_some_and(|s| s.flags & slot_flag != 0));
            if !held {
                clear |= figure_flag;
            }
        }
        if let Some(f) = self.figure_mut(t) {
            f.flags &= !clear;
        }
    }

    /// Petrify (0x00742440): a valid spell target; the first run provokes it and rolls against
    /// a chance by its level L (`L <= Params[0]`: 0, `<= Params[1]`: 50, `<= Params[2]`: 75,
    /// else 100 %; it holds when the chance is below `roll(100)`): it is then held as by Freeze
    /// (flags 0x100 and 0x40, slot flags 1 and 4, a warrior drops its job) for
    /// `Params[3] * Params[4]` ms; otherwise a resisted record (10 ticks). The second run lets go
    /// and provokes again.
    fn petrify(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, true) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let runs = slot.get(key::AUX_TICKS) + 1;
        self.set_key(index, key::AUX_TICKS, runs);
        if runs != 1 {
            self.thaw(index);
            self.spell_aggro(caster, target);
            self.spell_done(index);
            return;
        }
        let level = u32::from(self.figure(target).map_or(0, |f| f.level));
        let chance: u16 = if level <= row.param(0) {
            0
        } else if level <= row.param(1) {
            50
        } else if level <= row.param(2) {
            75
        } else {
            100
        };
        self.spell_aggro(caster, target);
        let roll = self.rng.draw(100);
        if chance >= roll || !self.refresh(index) {
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_done(index);
            return;
        }
        let lasts = Self::duration_ticks(&row, Duration::Product(3, 4));
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, u32::from(lasts));
        self.note(
            &slot,
            target,
            "held ticks",
            i64::from(lasts),
            "Params[3] * Params[4] ms",
        );
        self.note(
            &slot,
            target,
            "resist chance %",
            i64::from(chance),
            "the target's level against Params[0..3]",
        );
        if let Some(f) = self.figure_mut(target) {
            f.flags |= figure_flags::FREEZED | super::SHIELDED;
        }
        if let Some(s) = self.handlers.spell_table.get_mut(index) {
            s.flags |= slot_flags::UNFREEZE | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE;
        }
        self.set_to_do(index, lasts, false);
        self.push_resolved(caster, target, slot.spell, false, 0);
        self.interrupt(target);
    }

    /// Freeze Area (0x0073B740): on the first run each enemy of the caster within `Params[1]` of
    /// the position is provoked and rolls the resist; up to `Params[2]` that fail are frozen
    /// (flags 0x100 and 0x40) for `Params[0]` ms and carry the spell; a resist shows for 15
    /// ticks. The second run lets every one of them go.
    fn freeze_area(&mut self, index: u16) {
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
        if slot.get(key::AUX_TICKS) != 0 {
            self.thaw_area(index, true);
            self.spell_done(index);
            return;
        }
        self.set_key(index, key::AUX_TICKS, 1);
        let caster = Self::caster_of(&slot);
        let lasts = Self::duration_ticks(&row, Duration::Param(0));
        let mut frozen = 0u32;
        for f in self.figures_within(at, row.param16(1)) {
            let hostile = f != caster
                && match (self.figure(caster), self.figure(f)) {
                    (Some(c), Some(t)) => alive(t) && self.enemies(c, t),
                    _ => false,
                };
            if !hostile {
                continue;
            }
            self.spell_aggro(caster, f);
            if self.resist_roll(&slot, f) {
                self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, f, 15);
                continue;
            }
            self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, u32::from(lasts));
            if let Some(t) = self.figure_mut(f) {
                t.flags |= figure_flags::FREEZED | super::SHIELDED;
            }
            if let Some(s) = self.handlers.spell_table.get_mut(index) {
                s.flags |= slot_flags::UNFREEZE | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE;
            }
            self.handlers.spell_table.link(f, index);
            self.set_to_do(index, lasts, false);
            self.interrupt(f);
            self.note(&slot, f, "frozen ticks", i64::from(lasts), "Params[0] ms");
            frozen += 1;
            if frozen == row.param(2) {
                break;
            }
        }
        if frozen == 0 {
            self.spell_done(index);
        }
    }

    /// Fog (0x0073AEF0) and Illuminate (0x0073EA50): the first run shows a record on the position
    /// for `Params[interval] * Params[runs]` ms; every run lets the figures it marked go, and while
    /// the count stays below `Params[runs]` marks every live figure within `Params[radius]` of
    /// the position (flag 0x40; Fog also its slot flag 4) and runs again after
    /// `Params[interval]` ms.
    fn area_pulse(&mut self, index: u16, radius: u8, interval: u8, runs: u8, slot_flag: bool) {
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
        let every = Self::duration_ticks(&row, Duration::Param(interval));
        if slot.get(key::AUX_TICKS) == 0 {
            let lasts = Self::duration_ticks(&row, Duration::Product(interval, runs));
            self.cell_effect(fx::SPELL_HIT_TARGET, &slot, at, u32::from(lasts));
            self.note(
                &slot,
                0,
                "lasts ticks",
                i64::from(lasts),
                "Params[interval] * Params[runs] ms",
            );
        } else {
            self.thaw_area(index, false);
        }
        let count = slot.get(key::AUX_TICKS) + 1;
        self.set_key(index, key::AUX_TICKS, count);
        if count >= row.param(usize::from(runs)) {
            self.spell_done(index);
            return;
        }
        for f in self.figures_within(at, row.param16(usize::from(radius))) {
            if !self.figure(f).is_some_and(alive) {
                continue;
            }
            self.handlers.spell_table.link(f, index);
            if let Some(t) = self.figure_mut(f) {
                t.flags |= super::SHIELDED;
            }
            if slot_flag {
                if let Some(s) = self.handlers.spell_table.get_mut(index) {
                    s.flags |= slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE;
                }
            }
        }
        self.set_to_do(index, every, false);
    }

    /// Every figure an area hold carries lets go (0x0072A5A0 and 0x0072A470 per figure).
    pub(super) fn thaw_area(&mut self, index: u16, freeze: bool) {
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
            if !others(slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE) {
                clear |= super::SHIELDED;
            }
            if let Some(t) = self.figure_mut(f) {
                t.flags &= !clear;
            }
        }
    }

    // ---- cures -------------------------------------------------------------------------------

    /// Cure Poison (0x00733560), Cure Disease (0x00733360), Remove Curse (0x007449A0): a hit
    /// record (25 ticks); the first matching spell on the target, of level L (its first
    /// requirement's level): ends when `L <= Params[0]`; when `L <= Params[1]` it ends unless
    /// `roll(100) <= 70`; when `L <= Params[2]` unless `roll(100) <= 90`. The two cures pass over a
    /// spell above that and try the next match; Remove Curse stops at it. The ended spell is freed
    /// without its undo (Done, as the engine does).
    fn cure(&mut self, index: u16, m: CureMatch) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 25);
        let candidates: Vec<u16> = self.handlers.spell_table.on_figure(target).to_vec();
        for other in candidates {
            if other == index {
                continue;
            }
            let Some(s) = self.handlers.spell_table.get(other) else {
                continue;
            };
            let Some(r) = self.handlers.spells.row(s.spell) else {
                continue;
            };
            let matches = match m {
                CureMatch::Line(line) => s.line == line,
                CureMatch::Curse => {
                    r.requirements.iter().any(|q| q[0] == 7 && q[1] == 3)
                        || (r.spare.first() == Some(&7) && r.spare.get(1) == Some(&3))
                }
            };
            if !matches {
                continue;
            }
            let level = u32::from(r.requirements[0][2]);
            if matches!(m, CureMatch::Line(_)) && level > row.param(2) {
                continue;
            }
            let ends = if level <= row.param(0) {
                true
            } else if level <= row.param(1) {
                self.rng.draw(100) > 70
            } else if level <= row.param(2) {
                self.rng.draw(100) > 90
            } else {
                false
            };
            self.note(
                &slot,
                target,
                if ends { "cured spell" } else { "kept spell" },
                i64::from(s.spell),
                "level vs Params[0..3]",
            );
            if ends {
                self.spell_done(other);
            }
            break;
        }
        self.spell_done(index);
    }

    // ---- summons -----------------------------------------------------------------------------

    /// Summon (0x007499B0, creation 0x006F65B0): the first run puts a figure of unit `Params[2]`
    /// on a free cell by the caster, of the caster's owner, following it; the spell then holds
    /// the summoned figure. Every `Params[0]` ms the caster pays `Params[1]` mana (the byte, read
    /// as signed); when it cannot, the figure takes 0x7FFF damage and dies.
    fn summon(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let Some(row) = self.handlers.spells.row(slot.spell).cloned() else {
            self.spell_done(index);
            return;
        };
        let caster = Self::caster_of(&slot);
        let every = Self::duration_ticks(&row, Duration::Param(0));
        if slot.get(key::AUX_TICKS) != 0 {
            let upkeep = (row.param(1) & 0xFF) as u8 as i8;
            // A dead caster pays no upkeep: the summon is held by its spell, and the spell's
            // cycle cannot pay from a caster that is gone (the upkeep reads the caster's
            // current mana, 0x006B29C0). The summon then takes the unsummon damage below.
            let payable = self.figure(caster).is_some_and(alive)
                && u32::from(self.mana_now(caster)) >= row.param(1);
            if payable {
                self.set_to_do(index, every, false);
                self.change_mana_used(caster, i32::from(upkeep));
                self.note(
                    &slot,
                    caster,
                    "upkeep",
                    i64::from(upkeep),
                    "Params[1] every Params[0] ms",
                );
                return;
            }
            if let Some(summoned) = slot.target.figure_index() {
                self.spell_effect(fx::SPELL_HIT_TARGET, &slot, summoned, 25);
                self.note(
                    &slot,
                    summoned,
                    "unsummoned",
                    i64::from(UNSUMMON_DAMAGE),
                    "0x007499B0",
                );
                self.deal_spell_damage(0, summoned, UNSUMMON_DAMAGE, false);
            }
            return;
        }
        let Some(master) = self.figure(caster).filter(|f| alive(f)).cloned() else {
            self.spell_done(index);
            return;
        };
        let unit = row.param16(2);
        let sector = self.grid.sector(master.cell);
        let Some(cell) = self.free_standing_place(master.cell, 1, 4, sector) else {
            self.spell_done(index);
            return;
        };
        let Some(summoned) = self.spawn_figure(unit, cell, master.owner) else {
            self.spell_done(index);
            return;
        };
        // The summon is a pet of its caster: creation task 12, the master link and the pet's own
        // idle job (0x6A, 0x006DEE90) instead of the warrior's. The creation writes the master
        // with the follow switch **off** (0x006F65B0 calls 0x006B6D10 with 0: master word set,
        // flag 0x2000000 cleared), so the hostility test reads the master's race for the pet
        // (0x006DA2C0 / `relation_race_of`): it is of its caster's side - never hostile to the
        // caster or the caster's friends - whatever its own race. The pet idle keeps it by the
        // master; it takes no player order (the command layer refuses its figures) and it
        // fights for the owner's side through the job's battle check.
        let dwell = self.jobs.dwell(JobId::PET_IDLE).max(1);
        if let Some(f) = self.figure_mut(summoned) {
            f.master = caster;
            f.flags &= !crate::figure::figure_flags::FOLLOW;
            f.flags &= !crate::spawn::SPAWN_FLAG;
            f.job.task = crate::figure::KIND_PET;
            f.job.id = JobId::PET_IDLE;
            f.job.flags = crate::job::job_flags::CHECK_BATTLE | crate::job::job_flags::RUN_MODE;
            f.countdown = dwell;
            f.anim_length = dwell;
        }
        self.handlers.spell_table.link(summoned, index);
        if let Some(f) = self.figure_mut(summoned) {
            f.flags |= HAS_SPELLS;
        }
        self.set_key(index, key::AUX_TICKS, 1);
        self.set_to_do(index, every, false);
        if let Some(s) = self.handlers.spell_table.get_mut(index) {
            s.target = SpellTarget::figure(summoned);
        }
        self.add_visual_effect(
            fx::PET_APPEARS,
            slot.spell,
            EffectAt::Figure(caster),
            EffectAt::Figure(summoned),
            25,
        );
        self.note(
            &slot,
            summoned,
            "summoned unit",
            i64::from(unit),
            "Params[2]",
        );
        self.note(
            &slot,
            caster,
            "upkeep interval ticks",
            i64::from(every),
            "Params[0] ms",
        );
        self.handlers.events.push(GameEvent::SpellAdded {
            slot: index,
            spell: slot.spell,
            caster,
            target: summoned,
            origin: self.handlers.spell_origin,
        });
    }

    // ---- auras ------------------------------------------------------------------------------

    /// An aura (0x0072FD40): runs every `Params[0]` ms while its caster lives. The first run
    /// marks the caster (flag 0x8000, the aura running) and puts an endless hit record on it.
    /// Each run with `Params[8]` mana or more picks, among the figures within `Params[2]` of the
    /// caster of the kind `Params[5]` (1: not hostile and of the caster's owner — with
    /// `Rules::allied_auras` also the caster's friends, see below; 2: hostile and
    /// a valid spell target, 3: any) that do not carry the sub-spell's line yet — Healing Aura:
    /// while their carried healing power is less than their missing life; Mana Tap Aura: that
    /// have mana; Aura Light: undead without Hallow; Aura of Hypnotization: under no Hypnotize —
    /// one by `roll(count - 1)`, Healing Aura the one with the least life left in percent and no
    /// draw (0x0072FD40, its final pick), sends it the sub-spell `Params[6]` on an aura record that flies
    /// `distance * 1400 / 4000` ticks (at least 1) and pays `Params[8]` mana.
    ///
    /// **Allied auras** (ours, the AllyAuras mod by Somka; `Rules::allied_auras`, off by
    /// default): the mod patches the kind-1 test of the 1.61 handler so that the friend test
    /// (0x006FE953, [`World::friendly`]) replaces the owner comparison, which lets a team's
    /// other players receive an aura. Ours keeps the owner test and adds the friend test beside
    /// it, so no figure that got an aura before can lose it: a figure of the caster's owner
    /// always qualifies, and so does one the two sides' relation races call friends (a
    /// diplomacy ally, and a team-mate once teams are modelled — each owner is its own clan
    /// today, so between two players the friend test is never true). An enemy is never picked:
    /// the kind-1 branch still drops every hostile figure first.
    fn aura(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let Some(row) = self.handlers.spells.row(slot.spell).cloned() else {
            self.spell_done(index);
            return;
        };
        if slot.source.kind != 1 || !self.figure(caster).is_some_and(alive) {
            self.stop_aura(index, &slot);
            self.spell_done(index);
            return;
        }
        let every = Self::duration_ticks(&row, Duration::Param(0));
        self.set_to_do(index, every, false);
        let runs = slot.get(key::AUX_TICKS) + 1;
        if runs == 1
            && self
                .handlers
                .script
                .aura_apply(index, slot.spell, slot.line, caster, caster, runs)
        {
            self.spell_done(index);
            return;
        }
        self.set_key(index, key::AUX_TICKS, runs);
        if runs == 1 {
            if let Some(f) = self.figure_mut(caster) {
                f.flags |= AURA_RUNNING;
            }
            let glow = self.add_visual_effect(
                fx::SPELL_HIT_TARGET,
                slot.spell,
                EffectAt::Figure(caster),
                EffectAt::Figure(caster),
                0,
            );
            self.set_key(index, key::EFFECT_INDEX, glow);
            self.note(
                &slot,
                caster,
                "pulse ticks",
                i64::from(every),
                "Params[0] ms",
            );
            self.note(
                &slot,
                caster,
                "radius",
                i64::from(row.param(2)),
                "Params[2]",
            );
            self.note(
                &slot,
                caster,
                "mana per pulse",
                i64::from(row.param(8)),
                "Params[8]",
            );
            self.note(
                &slot,
                caster,
                "sub-spell",
                i64::from(row.param(6)),
                "Params[6]",
            );
        }
        let kind = row.param(5);
        if kind == 0 || kind > 3 || u32::from(self.mana_now(caster)) < row.param(8) {
            return;
        }
        // The five siege auras take the handler's other branch: an object walk, no sub-spell
        // (SPELL-01-33, 0x0072FD40's line test).
        if super::magic::SIEGE_AURA_LINES.contains(&slot.line) {
            self.siege_aura_pulse(&row, &slot, caster, kind);
            return;
        }
        let sub = row.param16(6);
        let sub_line = self.handlers.spells.row(sub).map_or(0, |r| r.line);
        let Some(c) = self.figure(caster).cloned() else {
            return;
        };
        let mut picks = Vec::new();
        for f in self.figures_within(c.cell, row.param16(2)) {
            let Some(t) = self.figure(f) else { continue };
            if !alive(t) {
                continue;
            }
            let hostile = self.enemies(&c, t);
            // The AllyAuras mod's rule (`Rules::allied_auras`): a figure the caster's side calls a
            // friend (0x006FE953) counts for a friendly aura beside its own owner's. The owner
            // test stays, so the switch only ever adds candidates.
            let friend = self.rules.allied_auras && t.owner != c.owner && self.friends(&c, t);
            // The mod's civilian filter (SFSF's aura handler, which the mod keeps): a worker or
            // civilian takes no strength/speed aura, while the healing and regeneration auras
            // still reach it (their branches skip the test before it). The engine's own
            // 0x0072FD40 has no such test - ours keeps it on purpose (docs/PARITY.md).
            let civilian_ok = matches!(slot.line, 0x67 | 0x6B) || aura_fighter(t);
            let fits = match kind {
                1 => !hostile && (t.owner == c.owner || friend) && civilian_ok,
                2 => hostile && valid_spell_target(t),
                _ => true,
            };
            if !fits || (sub_line != 0 && self.has_spell_line(f, sub_line)) {
                continue;
            }
            // The per-line conditions of the pick loop (0x0072FD40's line switch).
            let wanted = match slot.line {
                // Healing Aura: a figure stays a candidate while the healing power it already
                // carries (the Params[0] of its Healing-line spells) is less than its missing
                // life.
                0x67 => {
                    let carried: u32 = self
                        .handlers
                        .spell_table
                        .on_figure(f)
                        .iter()
                        .filter_map(|i| {
                            let s = self.handlers.spell_table.get(*i)?;
                            matches!(s.line, 0x02 | 0x90 | 0xA6).then(|| {
                                self.handlers.spells.row(s.spell).map_or(0, |r| r.param(0))
                            })
                        })
                        .sum();
                    t.stats.life.used != 0 && carried < u32::from(t.stats.life.used)
                }
                // Mana Tap Aura: figures with mana.
                0x83 => t.stats.mana.current() > 0,
                // Aura Light: undead figures that carry no Hallow.
                0x72 => t.flags & figure_flags::UNDEAD != 0 && !self.has_spell_line(f, 0x3A),
                // Aura of Hypnotization: figures under no Hypnotize.
                0x7F => {
                    !(self.has_spell_line(f, 0x15)
                        || self.has_spell_line(f, 0xA1)
                        || self.has_spell_line(f, 0xA7))
                }
                _ => true,
            };
            if wanted {
                picks.push(f);
            }
        }
        if picks.is_empty() {
            return;
        }
        // Healing Aura takes the figure with the least life left in percent, the first in visit order
        // on a tie, and draws nothing; every other line draws (0x0072FD40, its final pick,
        // 0x006FDEB0 -> 0x006FDD30).
        let healing = slot.line == 0x67;
        let target = if healing {
            picks
                .iter()
                .copied()
                .min_by_key(|&f| self.figure(f).map(|t| t.stats.life.percent_left()))
        } else {
            let count = u16::try_from(picks.len() - 1).unwrap_or(u16::MAX);
            let pick = usize::from(self.rng.draw(count));
            picks.get(pick).or(picks.first()).copied()
        };
        let Some(target) = target else {
            return;
        };
        let flight = match self.figure(target) {
            Some(t) => (flight_distance(c.cell, t.cell) * 1400 / 4000).max(1),
            None => 1,
        };
        self.add_visual_effect(
            fx::AURA_RESOLVE,
            slot.spell,
            EffectAt::Figure(caster),
            EffectAt::Figure(target),
            flight,
        );
        let at = self.figure(target).map_or(Cell::default(), |f| f.cell);
        self.handlers.spell_table.deliveries.push(Delivery {
            due: self.tick + u64::from(flight),
            source: caster,
            target,
            at,
            spell: slot.spell,
            payload: Payload::SubSpell(sub),
            direct: true,
            follow_up: None,
            spell_damage: false,
        });
        let cost = (row.param(8) & 0xFFFF) as i32;
        self.change_mana_used(caster, cost);
        self.note(
            &slot,
            target,
            "aura target",
            i64::from(target),
            if healing {
                "the least life left of the fitting figures"
            } else {
                "roll(count - 1) of the fitting figures"
            },
        );
    }

    /// The object arm of the aura handler (SPELL-01-33): the lines 0xDF and 0xE1..=0xE4
    /// (`SIEGE_AURA_LINES`) take it instead of the figure walk (0x0072FD40's line test,
    /// `local_60._2_2_ == 0xDF || 0xE0 < line < 0xE5`). Every `Params[0]` ms, once the `Params[5]`
    /// kind is 1..3 and `Params[8]` mana is there (checked by the caller), it takes the **nearest
    /// building** within `Params[2] + 10` cells of the caster's cell (`0x007195D0`, the engine's
    /// `long + 13/32 short` distance to the building's nearest footprint cell) whose current life
    /// word is above 0 (0x34-record `+0x11`, `BuildingRecord::health`; RTS-01) and that passes the
    /// kind: 1 own or friendly (0x006DA420 or the owner word equal), 2 hostile (0x006DA2C0), 3
    /// any. It then creates an effect record with a physical-damage payload of `Params[7]` that
    /// lands 20 ticks later (0x006DC880 with 0x14; the effects stage's object arm) and carries no
    /// sub-spell (their `Params[6]` is 0).
    fn siege_aura_pulse(&mut self, row: &SpellRow, slot: &SpellSlot, caster: u16, kind: u32) {
        let Some(caster_cell) = self.figure(caster).map(|f| f.cell) else {
            return;
        };
        let radius = u32::from(row.param16(2).saturating_add(10));
        let mut best: Option<(u32, u16)> = None;
        for (&building, rec) in self.rts.records.iter() {
            if rec.health == 0 || !self.building_fits(caster, building, kind) {
                continue;
            }
            let Some(distance) = self.building_distance(caster_cell, building) else {
                continue;
            };
            if distance > radius {
                continue;
            }
            if best.is_none_or(|(best, _)| distance < best) {
                best = Some((distance, building));
            }
        }
        let Some((_, building)) = best else {
            return;
        };
        self.handlers.spell_table.building_hits.push(BuildingHit {
            due: self.tick + SIEGE_AURA_FLIGHT,
            caster,
            building,
            damage: row.param16(7),
        });
        let at = self
            .rts
            .records
            .get(&building)
            .map_or(caster_cell, |rec| rec.cell);
        self.add_visual_effect(
            fx::SPELL_HIT_TARGET,
            slot.spell,
            EffectAt::Figure(caster),
            EffectAt::Cell(at),
            u32::try_from(SIEGE_AURA_FLIGHT).unwrap_or(u32::MAX),
        );
        self.note(
            slot,
            caster,
            "siege aura building",
            i64::from(building),
            "nearest with life in Params[2] + 10, damage Params[7]",
        );
    }

    /// Whether a siege aura's `Params[5]` kind takes a building: 1 friendly (the mirror gate
    /// then the relation above 0, `0x006DA420`), 2 hostile (`0x006DA2C0`), 3 any
    /// ([`World::building_sides`], the same tests the area scan uses).
    fn building_fits(&self, caster: u16, building: u16, kind: u32) -> bool {
        if kind >= 3 {
            return true;
        }
        let Some((friendly, hostile)) = self.building_sides(caster, building) else {
            return false;
        };
        if kind == 1 {
            friendly
        } else {
            hostile
        }
    }

    /// The engine's distance from `from` to the building's nearest footprint cell (0x00718CA0
    /// walks the footprint's cells; `0x006D9C40` gives the nearest as `long + 13/32 short`).
    fn building_distance(&self, from: Cell, building: u16) -> Option<u32> {
        let rec = self.rts.records.get(&building)?;
        let mut best: Option<u32> = None;
        for (dx, dy, _) in self.building_cells(rec.kind, rec.angle) {
            let Some(cell) = cell_at(rec.cell, dx, dy) else {
                continue;
            };
            let d = flight_distance(from, cell);
            if best.is_none_or(|b| d < b) {
                best = Some(d);
            }
        }
        best
    }

    fn stop_aura(&mut self, index: u16, slot: &SpellSlot) {
        let caster = Self::caster_of(slot);
        let target = slot.target.figure_index().unwrap_or(0);
        self.handlers
            .script
            .aura_remove(index, slot.spell, slot.line, caster, target);
        if caster != 0 {
            if let Some(f) = self.figure_mut(caster) {
                f.flags &= !AURA_RUNNING;
            }
        }
        let glow = slot.get(key::EFFECT_INDEX);
        if glow != 0 {
            let tick = self.tick;
            self.visual_effects.stop(glow, tick);
        }
    }

    // ---- landing ----------------------------------------------------------------------------

    /// The effects stage's deliveries (CORE-01-06 stage 7, 0x006DE330): an effect whose time has
    /// run out casts its sub-spell (0x006DDD10) or deals its physical damage (0x006DCBA0) and
    /// shows its follow-up hit (0x006DDC70), unless its source figure is gone. A delivery to an
    /// area reaches the figures on the 3x3 cells under it that are enemies of the source, or
    /// any figure a player owns; a direct one its target.
    pub(super) fn land_deliveries(&mut self) {
        let tick = self.tick;
        let (due, later): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.handlers.spell_table.deliveries)
                .into_iter()
                .partition(|d| d.due < tick);
        self.handlers.spell_table.deliveries = later;
        // The building records of the siege auras (0x006DCBA0's object arm -> 0x006D6D80).
        let (hits, pending): (Vec<_>, Vec<_>) =
            std::mem::take(&mut self.handlers.spell_table.building_hits)
                .into_iter()
                .partition(|h| h.due < tick);
        self.handlers.spell_table.building_hits = pending;
        for hit in hits {
            if hit.caster != 0 && !self.figure(hit.caster).is_some_and(|f| !f.is_free()) {
                continue;
            }
            self.hit_building(hit.caster, hit.building, hit.damage);
        }
        for d in due {
            let source_ok = d.source == 0 || self.figure(d.source).is_some_and(|f| !f.is_free());
            if !source_ok {
                continue;
            }
            if let Some(kind) = d.follow_up {
                self.add_visual_effect(kind, d.spell, EffectAt::Nothing, EffectAt::Cell(d.at), 10);
            }
            if d.direct {
                if !self
                    .figure(d.target)
                    .is_some_and(|f| alive(f) && valid_spell_target(f))
                {
                    continue;
                }
                self.deliver_to(&d, d.target);
                continue;
            }
            let offsets = spiral();
            for (dx, dy) in offsets.iter().take(9) {
                let x = i32::from(d.at.x) + i32::from(*dx);
                let y = i32::from(d.at.y) + i32::from(*dy);
                let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
                    continue;
                };
                let cell = Cell::new(x, y);
                let Some(f) = self.figure_on(cell) else {
                    continue;
                };
                let reached = match (self.figure(d.source), self.figure(f)) {
                    (Some(s), Some(t)) => {
                        alive(t) && valid_spell_target(t) && (self.enemies(s, t) || t.owner != 0)
                    }
                    (None, Some(t)) => alive(t) && valid_spell_target(t),
                    _ => false,
                };
                if reached {
                    self.deliver_to(&d, f);
                }
            }
        }
    }

    /// Physical damage a spell's effect record deals to a building (`0x006D6D80`, the object arm
    /// of the effects stage): the amount is the record's `Params[7]` word. A dwarf building whose
    /// owner holds construction mastery (upgrade 18) takes a third of it first (`0x006D6D80`'s
    /// `0x12` gate, RTS-01-38), then the caster's siege multiplier (571/580/1286 x4, 2239 x10,
    /// `buildings::siege_multiplier`). A building without life takes nothing
    /// (`World::damage_building`).
    pub(super) fn hit_building(&mut self, caster: u16, building: u16, amount: u16) {
        let unit = self.figure(caster).map_or(0, |f| f.unit_id);
        let mut damage = amount;
        if let Some(rec) = self.rts.records.get(&building) {
            // The engine's dwarf rule: the race and the upgrade are the engine's keys (FACTION-01).
            if rec.owner != 0
                && self.engine_race(rec.race) == 2
                && self.has_upgrade(
                    rec.owner,
                    self.faction_upgrade(rec.race, crate::rts::upgrades::DWARF_THIRD_UPGRADE),
                )
            {
                damage = crate::rts::upgrades::dwarf_third(damage);
            }
        }
        let damage = damage.saturating_mul(crate::buildings::siege_multiplier(unit));
        self.handlers.events.push(GameEvent::BuildingHit {
            attacker: caster,
            building,
            damage,
        });
        self.damage_building(building, damage);
    }

    fn deliver_to(&mut self, d: &Delivery, target: u16) {
        match d.payload {
            Payload::SubSpell(spell) => {
                self.add_spell(
                    spell,
                    SpellTarget::figure(d.source),
                    SpellTarget::figure(target),
                );
            }
            Payload::Physical(amount) => {
                let mut damage = if d.direct {
                    amount
                } else {
                    self.factor_damage(0x57, d.source, target, u32::from(amount))
                };
                damage = self.landing_damage(d, target, damage);
                // A direct landing is shared out by the target's Assistance, as a blow is.
                if d.direct {
                    if let Some((_, spell)) =
                        self.slot_of_line(target, super::damage::line::ASSISTANCE)
                    {
                        damage = self.assist(d.source, target, damage, spell);
                    }
                }
                if !d.spell_damage {
                    let Some(landed) = self.handlers.script.ranged_hit(d.source, target, damage)
                    else {
                        return;
                    };
                    damage = landed;
                }
                self.handlers.events.push(GameEvent::SpellDamage {
                    caster: d.source,
                    target,
                    damage,
                });
                // An effect's physical damage arrives as a ranged blow; Spark's as spell damage
                // (key 0x24 = 0xA0).
                let blow = if d.spell_damage {
                    super::Blow::Spell
                } else {
                    super::Blow::Ranged
                };
                self.deal_damage_as(d.source, target, damage, false, blow);
            }
        }
    }

    /// What the landing of an effect record adds to its physical damage (0x006DCBA0,
    /// COMBAT-01-43): a source wearing the spell critical set doubles it when
    /// `rand(100) < 11` (drawn for such a source only), and in the 3 x 3 arm a target that is
    /// one of the six siege units takes a hundred times as much. 16-bit, as the engine's.
    fn landing_damage(&mut self, d: &Delivery, target: u16, amount: u16) -> u16 {
        let critical = self.figure(d.source).is_some_and(|s| {
            !s.is_free() && s.set_bonus == crate::items::set_effect::SPELL_CRITICAL
        });
        let mut damage = amount;
        if critical && self.rng.draw(100) < crate::handlers::SET_CHANCE {
            damage = damage.wrapping_mul(2);
        }
        let siege = !d.direct
            && self
                .figure(target)
                .is_some_and(|t| crate::ranged::SHOT_TENTH_UNITS.contains(&t.unit_id));
        if siege {
            damage = damage.wrapping_mul(100);
        }
        damage
    }

    /// The figure standing on `cell` (0x0074F160), the lowest slot.
    pub(super) fn figure_on(&self, cell: Cell) -> Option<u16> {
        self.figures()
            .find(|(_, f)| !f.is_free() && !f.has_flag(figure_flags::DEAD) && f.cell == cell)
            .map(|(i, _)| i)
    }

    // ---- the proof log ------------------------------------------------------------------------

    /// Note a number a handler used and where it came from, when notes are on.
    pub(super) fn note(
        &mut self,
        slot: &SpellSlot,
        figure: u16,
        what: &'static str,
        value: i64,
        source: &'static str,
    ) {
        if !self.handlers.spell_table.notes_on {
            return;
        }
        let tick = self.tick;
        self.handlers.spell_table.notes.push(super::SpellNote {
            tick,
            spell: slot.spell,
            line: slot.line,
            figure,
            what,
            value,
            source,
        });
    }
}

fn damage_source(d: BoltDamage) -> &'static str {
    match d {
        BoltDamage::Param(0) => "Params[0]",
        BoltDamage::Param(_) => "Params[i]",
        BoltDamage::ShockCurve => {
            "Shock curve: Params[0] above Params[2] intelligence, Params[1] below Params[3]"
        }
    }
}

fn param_name(i: u8) -> &'static str {
    match i {
        0 => "Params[0]",
        1 => "Params[1]",
        2 => "Params[2]",
        3 => "Params[3]",
        4 => "Params[4]",
        5 => "Params[5]",
        _ => "Params[i]",
    }
}

fn duration_name(d: Duration) -> &'static str {
    match d {
        Duration::Param(0) => "Params[0] ms",
        Duration::Param(1) => "Params[1] ms",
        Duration::Param(4) => "Params[4] ms",
        Duration::Param(_) => "Params[i] ms",
        Duration::Product(..) => "Params[0] * Params[1] ms",
    }
}

/// Whether `f` counts as a fighter for a friendly aura's pick: the mod (and SFSF's handler it is
/// copied from) asks the engine's `isWarrior` (0x005C1510, read through the kind at 0x006C4DD0):
/// the figure's kind is one of 9..=12 - a hero, the avatar, a unit-table figure or a pet. Every
/// creation writes the kind (COMBAT-01-32), so the test is the engine's own; a worker, a
/// civilian and a merchant (kind 17) are not fighters. The engine's own 0x0072FD40 has no such
/// test; the filter is the mod's (docs/PARITY.md).
fn aura_fighter(f: &Figure) -> bool {
    (crate::figure::KIND_HERO..=crate::figure::KIND_PET).contains(&f.job.task)
}

fn stat_name(s: AttributeId) -> &'static str {
    match s {
        AttributeId::Armor => "armour buff %",
        AttributeId::Agility => "agility buff %",
        AttributeId::Charisma => "charisma buff %",
        AttributeId::Dexterity => "dexterity buff %",
        AttributeId::Life => "life buff %",
        AttributeId::Intelligence => "intelligence buff %",
        AttributeId::Mana => "mana buff %",
        AttributeId::Stamina => "stamina buff %",
        AttributeId::Strength => "strength buff %",
        AttributeId::Wisdom => "wisdom buff %",
        AttributeId::ResistFire => "fire resistance buff %",
        AttributeId::ResistIce => "ice resistance buff %",
        AttributeId::ResistMind => "mind resistance buff %",
        AttributeId::ResistBlack => "black resistance buff %",
        AttributeId::WalkSpeed => "walking speed buff %",
        AttributeId::FightSpeed => "fight speed buff %",
        AttributeId::CastSpeed => "cast speed buff %",
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn buffs_hold_in_a_signed_byte() {
        let mut a = Attribute::default();
        add_buff(&mut a, 100);
        add_buff(&mut a, 100);
        assert_eq!(a.buff, 127);
        add_buff(&mut a, -300);
        assert_eq!(a.buff, -128);
    }

    #[test]
    fn a_blessing_stops_at_one_hundred() {
        assert_eq!(clamp_gain(0, 30), 30);
        assert_eq!(clamp_gain(80, 30), 20);
        assert_eq!(clamp_gain(-20, 100), 100);
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod landing_tests {
    use super::*;
    use crate::items::set_effect::SPELL_CRITICAL;
    use crate::job::JobTable;
    use crate::map::MapGrid;
    use crate::rng::GameRng;

    fn world(set: u8, target_unit: u16) -> World {
        let mut w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
        for (slot, x) in [(1u16, 5u16), (2, 6)] {
            let mut f = Figure {
                cell: Cell::new(x, 5),
                ..Figure::default()
            };
            f.owner = slot;
            f.stats.life.base = 30_000;
            if slot == 1 {
                f.set_bonus = set;
            } else {
                f.unit_id = target_unit;
            }
            w.insert(slot, f);
        }
        w
    }

    fn delivery(direct: bool) -> Delivery {
        Delivery {
            due: 0,
            source: 1,
            target: 2,
            at: Cell::new(6, 5),
            spell: 0,
            payload: Payload::Physical(10),
            direct,
            follow_up: None,
            spell_damage: false,
        }
    }

    /// COMBAT-01-43: the doubling draws only for a source with the spell critical set,
    /// and comes up for a draw below 11.
    #[test]
    fn a_landing_doubles_for_the_spell_critical_set_only() {
        // The stream's first `rand(100)` is below 11 for the low words and above it for these.
        for (word, doubles) in [(0u16, true), (0x9C40, false)] {
            let mut w = world(SPELL_CRITICAL, 0);
            w.rng = GameRng::from_words(0, 0, word);
            let mut probe = w.rng;
            assert_eq!(probe.draw(100) < 11, doubles, "the fixture's stream");
            let got = w.landing_damage(&delivery(true), 2, 10);
            assert_eq!(got, if doubles { 20 } else { 10 });
            assert_eq!(w.rng, probe, "one draw");
        }
        let mut plain = world(0, 0);
        plain.rng = GameRng::from_words(0, 0, 0);
        let before = plain.rng;
        assert_eq!(plain.landing_damage(&delivery(true), 2, 10), 10);
        assert_eq!(plain.rng, before, "no set, no draw");
    }

    /// The hundredfold hits the six siege units in the 3 x 3 arm only, in 16 bits.
    #[test]
    fn an_area_landing_hits_a_siege_unit_a_hundredfold() {
        for unit in crate::ranged::SHOT_TENTH_UNITS {
            let mut w = world(0, unit);
            assert_eq!(w.landing_damage(&delivery(false), 2, 10), 1000);
            assert_eq!(
                w.landing_damage(&delivery(true), 2, 10),
                10,
                "not the direct arm"
            );
        }
        let mut w = world(0, 0x8BD);
        assert_eq!(w.landing_damage(&delivery(false), 2, 10), 10);
        let mut w = world(0, 0x8BC);
        assert_eq!(w.landing_damage(&delivery(false), 2, 700), 70_000u32 as u16);
    }

    /// The doubling reaches the damage dealt.
    #[test]
    fn the_landing_deals_what_it_works_out() {
        let mut w = world(0, 0);
        w.deliver_to(&delivery(true), 2);
        let plain = w.figure(2).unwrap().stats.life.used;
        let mut w = world(SPELL_CRITICAL, 0);
        w.rng = GameRng::from_words(0, 0, 0);
        w.deliver_to(&delivery(true), 2);
        assert_eq!(w.figure(2).unwrap().stats.life.used, plain * 2);
        assert_eq!(plain, 10);
    }
}
