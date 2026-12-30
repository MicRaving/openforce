// SPDX-License-Identifier: GPL-3.0-or-later
//! Roots, Feet of Clay, Spark, the tower's arrow and the chains (SPELL-01-T2 "Nature").

use super::{
    alive, flight_distance, key, ms_to_ticks, slot_flags, valid_spell_target, Delivery, Payload,
    HAS_SPELLS,
};
use crate::effects::{kind as fx, EffectAt};
use crate::figure::Cell;
use crate::stats::AttributeId;
use crate::world::World;

/// The lines that keep a figure from stepping (0x007693A0): Roots 0xBD, Roots Area 0xBB, Feet of
/// Clay 0xD2.
pub const ROOTING_LINES: [u16; 3] = [0xBD, 0xBB, 0xD2];

/// The units a Spark or a tower's arrow does a tenth to (0x007481A0, 0x0072F840).
const SPARK_RESISTANT_UNITS: [u16; 6] = [0x8BC, 0x8BE, 0x8BF, 0x8C4, 0x8C5, 0x8C9];

/// The chain's projectile record (`kGdEffectChainResolve`).
const CHAIN_RESOLVE: u16 = 36;

impl World {
    /// Whether `figure` cannot step: it carries the spell-check flag (0x20) and one of the
    /// [`ROOTING_LINES`] (0x007693A0, the walk step).
    pub fn rooted(&self, figure: u16) -> bool {
        self.figure(figure).is_some_and(|f| f.has_flag(HAS_SPELLS))
            && ROOTING_LINES
                .iter()
                .any(|l| self.has_spell_line(figure, *l))
    }

    /// Roots (0x00745880): the first run marks the slot (flags 6); an enemy (a valid target) that
    /// fails the roll and is below level `Params[4]` is marked (flags 0x60), shows a hit for
    /// `Params[5]` periods of `Params[0]` ms and a damage tick, and takes `Params[1]`; else a
    /// resist. Every later run while the count is at most `Params[5]`: the next period, a tick
    /// and `Params[1]` again; then the marks go.
    pub(super) fn roots(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let Some(row) = self.handlers.spells.row(slot.spell).cloned() else {
            self.spell_done(index);
            return;
        };
        let caster = Self::caster_of(&slot);
        let Some(target) = slot.target.figure_index() else {
            self.spell_done(index);
            return;
        };
        let period = u16::try_from(ms_to_ticks(row.param(0))).unwrap_or(u16::MAX);
        let damage = row.param16(1);
        let n = self.add_key(index, key::AUX_TICKS, 1);
        let live = self.figure(target).is_some_and(alive);
        if n == 1 {
            self.or_slot_flags(
                index,
                slot_flags::CHECK_SPELLS_BEFORE_JOB2 | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
            );
            let fits = live
                && match (self.figure(target), self.figure(caster)) {
                    (Some(t), Some(c)) => self.enemies(t, c) && valid_spell_target(t),
                    _ => false,
                };
            if !fits {
                self.spell_done(index);
                return;
            }
            let level = u32::from(self.figure(target).map_or(0, |f| f.level));
            if !self.resist_roll(&slot, target) && level < row.param(4) {
                self.or_figure_flags(target, super::SHIELDED | HAS_SPELLS);
                self.set_to_do(index, period, false);
                let length = row.param(5).wrapping_mul(u32::from(period));
                self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, length);
                self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, target, 10);
                self.push_resolved(caster, target, slot.spell, false, damage);
                self.deal_spell_damage(caster, target, damage, true);
                return;
            }
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, target, 10);
            self.push_resolved(caster, target, slot.spell, true, 0);
            self.spell_done(index);
            return;
        }
        if n <= row.param(5) {
            self.set_to_do(index, period, false);
            if live {
                self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, target, 10);
                self.deal_spell_damage(caster, target, damage, true);
                return;
            }
            self.spell_done(index);
            return;
        }
        if live {
            self.let_go(
                index,
                target,
                slot_flags::CHECK_SPELLS_BEFORE_JOB2 | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
            );
        }
        self.spell_done(index);
    }

    /// Roots Area (0x00745C60) and Feet of Clay (0x007390E0), position spells: the first run
    /// marks the slot (flags 6); each enemy (a valid target) within `Params[2]` of the position
    /// (Feet of Clay: not carrying it yet) rolls; one below level `Params[4]` that fails carries
    /// the spell (flags 0x60) for `Params[5]` periods of `Params[0]` ms: Roots Area shows a hit
    /// and a damage tick and deals `Params[1]`, Feet of Clay lowers fight and cast speed by
    /// `Params[1]`; after `Params[3] + 1` figures the search stops. Later runs: Roots Area ticks
    /// every holder; when the count passes `Params[5]` every holder is let go (Feet of Clay
    /// restores the speeds).
    pub(super) fn root_area(&mut self, index: u16, clay: bool) {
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
        let period = u16::try_from(ms_to_ticks(row.param(0))).unwrap_or(u16::MAX);
        let amount = row.param16(1);
        let n = self.add_key(index, key::AUX_TICKS, 1);
        if n == 1 {
            self.or_slot_flags(
                index,
                slot_flags::CHECK_SPELLS_BEFORE_JOB2 | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
            );
            if !clay {
                self.cell_effect(fx::SPELL_HIT_TARGET, &slot, at, 25);
            }
            let mut taken = 0u32;
            for f in self.figures_within(at, row.param16(2)) {
                let fits = match (self.figure(f), self.figure(caster)) {
                    (Some(t), Some(c)) => alive(t) && self.enemies(t, c) && valid_spell_target(t),
                    _ => false,
                } && !(clay && self.has_spell_line(f, 0xD2));
                if !fits {
                    continue;
                }
                let level = u32::from(self.figure(f).map_or(0, |t| t.level));
                if self.resist_roll(&slot, f) || level >= row.param(4) {
                    self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, f, 10);
                    continue;
                }
                self.link_spell(f, index);
                self.or_figure_flags(f, super::SHIELDED | HAS_SPELLS);
                let length = row.param(5).wrapping_mul(u32::from(period));
                if clay {
                    let byte = (row.param(1) & 0xFF) as u8 as i8;
                    self.buff(f, AttributeId::FightSpeed, -i32::from(byte));
                    self.buff(f, AttributeId::CastSpeed, -i32::from(byte));
                    self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, length);
                } else {
                    self.spell_effect(fx::SPELL_HIT_TARGET, &slot, f, length);
                    self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, f, 10);
                    self.deal_spell_damage(caster, f, amount, true);
                }
                taken += 1;
                if taken > row.param(3) {
                    break;
                }
            }
            self.set_to_do(index, period, false);
            return;
        }
        if n <= row.param(5) {
            self.set_to_do(index, period, false);
            if !clay {
                for f in self.handlers.spell_table.holders(index) {
                    if self.figure(f).is_some_and(alive) {
                        self.spell_effect(fx::SPELL_DOT_HIT_TARGET, &slot, f, 10);
                        self.deal_spell_damage(caster, f, amount, true);
                    }
                }
            }
            return;
        }
        if clay {
            self.restore_clay(index, row.param(1));
        }
        self.release_area_holders(index, false);
        self.spell_done(index);
    }

    /// Feet of Clay lets its holders go: fight and cast speed back up by `Params[1]`.
    pub(super) fn restore_clay(&mut self, index: u16, amount: u32) {
        let byte = i32::from((amount & 0xFF) as u8 as i8);
        for f in self.handlers.spell_table.holders(index) {
            if self.figure(f).is_some_and(alive) {
                self.buff(f, AttributeId::FightSpeed, byte);
                self.buff(f, AttributeId::CastSpeed, byte);
            }
        }
    }

    /// Spark (0x007481A0): a hit of 25 ticks and `Params[0]` to the target; then (with a caster)
    /// each enemy of the caster on the eight cells around the target gets a 5-tick projectile
    /// from the target that deals `Params[0]` as spell damage (a tenth when the target is one of
    /// the [`SPARK_RESISTANT_UNITS`]).
    pub(super) fn spark(&mut self, index: u16) {
        let Some((slot, row, target)) = self.slot_with_target(index, false) else {
            return;
        };
        let caster = Self::caster_of(&slot);
        let damage = row.param16(0);
        self.spell_effect(fx::SPELL_HIT_TARGET, &slot, target, 25);
        self.push_resolved(caster, target, slot.spell, false, damage);
        let at = self.figure(target).map_or(Cell::default(), |f| f.cell);
        let resistant = self
            .figure(target)
            .is_some_and(|t| SPARK_RESISTANT_UNITS.contains(&t.unit_id));
        self.deal_spell_damage(caster, target, damage, false);
        if caster == 0 {
            self.spell_done(index);
            return;
        }
        let mut jump = damage;
        for (dx, dy) in super::spiral().iter().skip(1).take(8) {
            let x = i32::from(at.x) + i32::from(*dx);
            let y = i32::from(at.y) + i32::from(*dy);
            let (Ok(x), Ok(y)) = (u16::try_from(x), u16::try_from(y)) else {
                continue;
            };
            let Some(f) = self.figure_on(Cell::new(x, y)) else {
                continue;
            };
            let hostile = match (self.figure(caster), self.figure(f)) {
                (Some(c), Some(t)) => self.enemies(c, t),
                _ => false,
            };
            if !hostile {
                continue;
            }
            if resistant {
                jump = ((u32::from(jump) * 100 + 50) / 1000) as u16;
            }
            self.add_visual_effect(
                fx::PROJECTILE,
                slot.spell,
                EffectAt::Figure(target),
                EffectAt::Figure(f),
                5,
            );
            self.handlers.spell_table.deliveries.push(Delivery {
                due: self.tick + 5,
                source: caster,
                target: f,
                at: Cell::new(x, y),
                spell: slot.spell,
                payload: Payload::Physical(jump),
                direct: true,
                follow_up: None,
                spell_damage: true,
            });
        }
        self.spell_done(index);
    }

    /// The tower's arrow (0x0072F840): without a source figure a miss record on the position; from
    /// a figure (the tower's), a hit record that flies `distance * 1400 / 5000` ticks (one at
    /// least) and lands `(factor of line 0x8F * Params[0] + 5000) / 10000` on the target as physical
    /// damage (a tenth on the [`SPARK_RESISTANT_UNITS`]).
    pub(super) fn tower_arrow(&mut self, index: u16) {
        let Some(slot) = self.handlers.spell_table.get(index).cloned() else {
            return;
        };
        let Some(row) = self.handlers.spells.row(slot.spell).cloned() else {
            self.spell_done(index);
            return;
        };
        let source = slot.source.figure_index();
        let target = slot.target.figure_index();
        match (source, target) {
            (Some(tower), Some(t)) if self.figure(tower).is_some_and(|f| !f.is_free()) => {
                if !self.figure(t).is_some_and(alive) {
                    self.spell_done(index);
                    return;
                }
                let flight = self.flight_ticks(tower, t);
                let mut damage = self.factor_damage(0x8F, tower, t, row.param(0));
                if self
                    .figure(t)
                    .is_some_and(|f| SPARK_RESISTANT_UNITS.contains(&f.unit_id))
                {
                    damage = ((((u32::from(damage) * 100) & 0xFFFF) + 50) / 1000) as u16;
                }
                self.spell_effect(fx::SPELL_HIT_TARGET, &slot, t, flight);
                let at = self.figure(t).map_or(Cell::default(), |f| f.cell);
                self.handlers.spell_table.deliveries.push(Delivery {
                    due: self.tick + u64::from(flight),
                    source: tower,
                    target: t,
                    at,
                    spell: slot.spell,
                    payload: Payload::Physical(damage),
                    direct: true,
                    follow_up: None,
                    spell_damage: false,
                });
            }
            _ => {
                if let Some(at) = self.target_cell(&slot) {
                    self.cell_effect(fx::SPELL_MISS_TARGET, &slot, at, 10);
                }
            }
        }
        self.spell_done(index);
    }

    /// A chain (0x00731510): every `Params[0]` ms the sub-spell `Params[3]` jumps. The first jump
    /// goes from the caster to the slot's target; each later one from the last figure reached to
    /// the first figure within `Params[1]` of it, of the kind `Params[2]` (1 not hostile to the
    /// caster, 2 hostile and a valid target, 3 any), that it has not reached (the first in the
    /// engine's 8x8-block visit order, `figures_within`, SPELL-01-40). A figure that fails the caster's roll is reached:
    /// a projectile record flies `distance * 1400 / 4000` ticks (at least 1) and casts the
    /// sub-spell on it; one that resists shows a resist and ends the chain, as does reaching
    /// `Params[4]` figures or finding none. The slot sits on its **first** target's list; when that
    /// figure dies the chain goes on without its list of reached figures ([`super::KEPT_SLOT_LINES`]),
    /// so the next jump starts from the caster and the count begins again.
    pub(super) fn chain(&mut self, index: u16) {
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
        let every = u16::try_from(ms_to_ticks(row.param(0))).unwrap_or(u16::MAX);
        self.set_to_do(index, every, false);
        let kind = row.param(2);
        let reached: Vec<u16> = self
            .handlers
            .spell_table
            .chains
            .get(&index)
            .cloned()
            .unwrap_or_default();
        let n = self.add_key(index, key::AUX_TICKS, 1);
        let (mut from, mut from_cell) = (caster, c.cell);
        let next = if n == 1 {
            slot.target.figure_index()
        } else {
            if let Some(last) = reached.last().copied() {
                if let Some(l) = self.figure(last).filter(|f| !f.is_free()) {
                    from = last;
                    from_cell = l.cell;
                }
            }
            self.figures_within(from_cell, row.param16(1))
                .into_iter()
                .find(|f| {
                    let Some(t) = self.figure(*f) else {
                        return false;
                    };
                    if !alive(t) || reached.contains(f) {
                        return false;
                    }
                    let hostile = self.enemies(&c, t);
                    match kind {
                        1 => !hostile,
                        2 => hostile && valid_spell_target(t),
                        3 => true,
                        _ => false,
                    }
                })
        };
        let Some(next) = next.filter(|_| (1..=3).contains(&kind) || n == 1) else {
            self.spell_done(index);
            return;
        };
        // The first target is not asked whether it still lives: a chain whose target falls in the
        // tick of the cast goes on from the corpse.
        if self.figure(next).is_none_or(|f| f.is_free()) {
            self.spell_done(index);
            return;
        }
        if self.resist_roll(&slot, next) {
            self.spell_effect(fx::SPELL_TARGET_RESISTED, &slot, next, 10);
            self.spell_done(index);
            return;
        }
        let mut list = reached;
        list.push(next);
        let count = list.len() as u32;
        self.handlers.spell_table.chains.insert(index, list);
        let at = self.figure(next).map_or(Cell::default(), |f| f.cell);
        let flight = (flight_distance(from_cell, at) * 1400 / 4000).max(1);
        self.add_visual_effect(
            CHAIN_RESOLVE,
            slot.spell,
            EffectAt::Figure(from),
            EffectAt::Figure(next),
            flight,
        );
        self.handlers.spell_table.deliveries.push(Delivery {
            due: self.tick + u64::from(flight),
            source: caster,
            target: next,
            at,
            spell: slot.spell,
            payload: Payload::SubSpell(row.param16(3)),
            direct: true,
            follow_up: None,
            spell_damage: false,
        });
        self.note(
            &slot,
            next,
            "chain jump",
            i64::from(count),
            "Params[3] on it",
        );
        if count >= row.param(4) {
            self.spell_done(index);
        }
    }
}
