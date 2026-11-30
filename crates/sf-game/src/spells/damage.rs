// SPDX-License-Identifier: GPL-3.0-or-later
//! What spells do to a blow: the damage phase of deal_damage (COMBAT-01-06 step 3, 0x006F4A57;
//! SFSF `sf_damage_hook` and `sf_spelldamage_handlers`) and the on-hit phase of a weapon blow
//! (0x006E0B00; SFSF `sf_onhit_hook` and `sf_onhit_handlers`). Both run only for a figure that
//! carries the spell-check flag (0x20), and each line's handler reads its own spell's row.

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// src/internal/handlers/sf_spelldamage_handlers.cpp, src/internal/handlers/sf_onhit_handlers.cpp:
// the damage and on-hit handler chains (feedback, hypnosis end, conservation, critical hits,
// assistance), which re-implement the engine's switches.

use super::{alive, slot_flags, SpellTarget, HAS_SPELLS, REFLECTING_LINES};
use crate::effects::EffectAt;
use crate::figure::figure_flags;
use crate::world::World;

/// What kind of blow it is (deal_damage's `is_spell` / `is_ranged` arguments, 0x006F4A57): the
/// two flags have four combinations, and spell damage can itself be ranged (SFSF's physical
/// effect damage passes both; Steel Skin zeroes any ranged blow, Feedback returns spell damage).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Blow {
    Melee,
    Ranged,
    Spell,
    /// A spell blow that is also ranged (`is_spell = 1, is_ranged = 1`).
    SpellRanged,
}

impl Blow {
    /// Whether the blow is spell damage (`is_spell`).
    pub fn is_spell(self) -> bool {
        matches!(self, Blow::Spell | Blow::SpellRanged)
    }

    /// Whether the blow is ranged (`is_ranged`).
    pub fn is_ranged(self) -> bool {
        matches!(self, Blow::Ranged | Blow::SpellRanged)
    }

    /// A physical melee blow (`is_spell = 0, is_ranged = 0`) — the only kind the shields fire
    /// back at and Endurance/Durability scale.
    pub fn is_melee(self) -> bool {
        self == Blow::Melee
    }
}

/// The one-shot amount (0x7FFF): a blow of it kills.
pub const ONE_SHOT: u16 = 0x7FFF;

/// The figure flag of a tower (0x20000, SFSF `TOWER`).
const TOWER: u32 = crate::figure::figure_flags::TOWER;

/// `kGdEffectSpellVoodooHitFigure` / `kGdEffectSpellManaShieldHitFigure` /
/// `kGdEffectSpellAssistanceHitFigure`.
const VOODOO_HIT: u16 = 37;
const MANA_SHIELD_HIT: u16 = 38;
const ASSISTANCE_HIT: u16 = 35;

/// The lines (SFSF `kGdSpellLine*`).
mod line {
    pub const INVULNERABILITY: u16 = 0x06;
    pub const HYPNOTIZE: u16 = 0x15;
    pub const DEATH_GRASP: u16 = 0x20;
    pub const FEIGN_DEATH: u16 = 0x5D;
    pub const CONSERVATION: u16 = 0x8C;
    pub const WAR_CRY: u16 = 0x94;
    pub const ENDURANCE: u16 = 0x97;
    pub const BERSERK: u16 = 0x98;
    pub const DURABILITY: u16 = 0x9B;
    pub const STEEL_SKIN: u16 = 0x9D;
    pub const HYPNOTIZE_TOWER: u16 = 0xA1;
    pub const HYPNOTIZE_TWO: u16 = 0xA7;
    pub const ASSISTANCE: u16 = 0xB8;
    pub const FEEDBACK: u16 = 0xD5;
    pub const HYPNOTIZE_AREA: u16 = 0xD7;
    pub const MANA_SHIELD: u16 = 0xDA;
    pub const RIPOSTE: u16 = 0xDD;
    pub const CRITICAL_HITS: u16 = 0xDE;
    /// The shot's damage multiplier (0x006E0B00's ranged arm): an attacker with flag 0x20 and a
    /// spell of this line (the TrueShot combat art, SFSF `kGdSpellLineAbilityTrueShot`) scales a
    /// shot by the spell's `Params[1]` percent; it adds no target.
    pub const SHOT_MULTIPLIER: u16 = 0x9C;
}

/// The unit ids whose arrow carries a sub-spell (0x006E0B00): the troll fire and ice throwers and
/// the elven windarcher, with the spell whose family is levelled by the shooter's level.
pub const ARROW_SUB_SPELL_UNITS: [(u16, u16); 3] = [(0x508, 0x6DE), (0x505, 0x6EA), (0x4CD, 0x6D2)];

/// The unit ids that answer a blow with a curse on the attacker (0x006E0B00), with the spell
/// family (0x167) cast the level-appropriate variant of.
pub const BLOW_CURSE_UNITS: [u16; 2] = [0x510, 0x513];

/// The spell id whose line the blow-answering curse is levelled from (0x006E0B00).
pub const BLOW_CURSE_FAMILY: u16 = 0x167;

impl World {
    /// The first slot of `line` on `figure` and its spell (0x006FE4EA's list walk).
    pub(crate) fn slot_of_line(&self, figure: u16, l: u16) -> Option<(u16, u16)> {
        let table = &self.handlers.spell_table;
        table
            .on_figure(figure)
            .iter()
            .filter_map(|i| table.get(*i).map(|s| (*i, s)))
            .find(|(_, s)| s.line == l)
            .map(|(i, s)| (i, s.spell))
    }

    pub(crate) fn param_of(&self, spell: u16, i: usize) -> u32 {
        self.handlers.spells.row(spell).map_or(0, |r| r.param(i))
    }

    /// The damage phase (COMBAT-01-06 step 3): when the target carries the spell-check flag,
    /// its spells change the amount in three rounds over its list (SFSF `sf_deal_damage`):
    /// first Invulnerability (0), Endurance and Durability (`Params[1]` % of a melee blow),
    /// Steel Skin (no ranged blow) and Feedback (`Params[0]` % of a spell's damage goes back to
    /// a living, non-tower source with record 37); then the shields fire their thorn spell
    /// `Params[1]` back at a melee attacker; last the hypnoses break, Death Grasp leaves one life
    /// on `roll(100) <= Params[2]`, a figure feigning death gets up, Conservation's shield and a
    /// Mana Shield's mana take what they can (record 38).
    pub(crate) fn damage_phase(
        &mut self,
        source: u16,
        target: u16,
        amount: u16,
        blow: Blow,
    ) -> u16 {
        if !self.figure(target).is_some_and(|f| f.has_flag(HAS_SPELLS)) {
            return amount;
        }
        let list: Vec<(u16, u16, u16)> = {
            let table = &self.handlers.spell_table;
            table
                .on_figure(target)
                .iter()
                .filter_map(|i| table.get(*i).map(|s| (*i, s.line, s.spell)))
                .collect()
        };
        let mut amount = amount;
        let melee = blow.is_melee();
        // Round one.
        for &(_, l, spell) in &list {
            amount = match l {
                line::INVULNERABILITY => 0,
                line::ENDURANCE | line::DURABILITY if melee => {
                    (u32::from(amount) * self.param_of(spell, 1) / 100) as u16
                }
                line::STEEL_SKIN if blow.is_ranged() => 0,
                line::FEEDBACK if blow.is_spell() => self.feedback(source, target, amount, spell),
                _ => amount,
            };
        }
        // Round two: the shields.
        for &(_, l, spell) in &list {
            if REFLECTING_LINES.contains(&l) && melee && source != 0 {
                let thorn = self.handlers.spells.row(spell).map_or(0, |r| r.param16(1));
                if thorn != 0 {
                    self.add_spell(
                        thorn,
                        SpellTarget::figure(target),
                        SpellTarget::figure(source),
                    );
                }
            }
        }
        // Round three.
        for &(slot, l, spell) in &list {
            match l {
                line::HYPNOTIZE | line::HYPNOTIZE_TOWER | line::HYPNOTIZE_TWO => {
                    self.break_hypnosis(target, l);
                }
                line::HYPNOTIZE_AREA => {
                    while let Some((s, _)) = self.slot_of_line(target, l) {
                        self.handlers.spell_table.unlink(target, s);
                        let clear = figure_flags::FREEZED | super::SHIELDED;
                        if let Some(f) = self.figure_mut(target) {
                            f.flags &= !clear;
                        }
                    }
                }
                line::DEATH_GRASP => {
                    let roll = u32::from(self.rng.draw(100));
                    let life = self
                        .figure(target)
                        .map_or(0, |f| f.stats.life.current().max(0) as u32);
                    if life <= u32::from(amount) && roll <= self.param_of(spell, 2) {
                        amount = life.saturating_sub(1) as u16;
                    }
                }
                line::FEIGN_DEATH => {
                    if self
                        .figure(target)
                        .is_some_and(|f| f.job.id == super::illusion::FEIGN_DEATH_JOB)
                    {
                        self.set_idle(target, crate::handlers::IdleExit::Finished);
                    }
                }
                line::CONSERVATION if !blow.is_spell() => {
                    amount = self.conserve(slot, amount);
                }
                line::MANA_SHIELD => {
                    let mana = self.mana_now(target);
                    let taken = mana.min(amount);
                    self.change_mana_used(target, i32::from(taken));
                    amount -= taken;
                    self.add_visual_effect(
                        MANA_SHIELD_HIT,
                        spell,
                        EffectAt::Nothing,
                        EffectAt::Figure(target),
                        20,
                    );
                }
                _ => {}
            }
        }
        amount
    }

    /// Feedback's share (SFSF `feedback_dmg_handler`): `Params[0]` % of a spell's damage goes back
    /// to the source.
    fn feedback(&mut self, source: u16, target: u16, amount: u16, spell: u16) -> u16 {
        let back = (u32::from(amount) * self.param_of(spell, 0) / 100) as u16;
        let left = amount.saturating_sub(back);
        let returns = source != 0
            && self
                .figure(source)
                .is_some_and(|f| alive(f) && f.flags & TOWER == 0);
        if returns {
            self.add_visual_effect(
                VOODOO_HIT,
                spell,
                EffectAt::Figure(target),
                EffectAt::Figure(source),
                10,
            );
            self.deal_spell_damage(target, source, back, false);
        }
        left
    }

    /// A blow ends every hypnosis of `l` on the figure (SFSF `hypnotize_dmg_handler`).
    fn break_hypnosis(&mut self, target: u16, l: u16) {
        while let Some((s, _)) = self.slot_of_line(target, l) {
            self.let_go(
                s,
                target,
                slot_flags::UNFREEZE
                    | slot_flags::CHECK_SPELLS_BEFORE_JOB2
                    | slot_flags::CHECK_SPELLS_BEFORE_CHECK_BATTLE,
            );
            self.spell_done(s);
        }
    }

    /// Conservation takes a blow from its shield (SFSF `conservation_dmg_handler`).
    fn conserve(&mut self, slot: u16, amount: u16) -> u16 {
        let shield = self
            .handlers
            .spell_table
            .get(slot)
            .map_or(0, |s| s.get(super::magic::CONSERVATION_SHIELD));
        let (left, rest) = if shield < u32::from(amount) {
            (amount - shield as u16, 0)
        } else {
            (0, shield - u32::from(amount))
        };
        self.set_key(slot, super::magic::CONSERVATION_SHIELD, rest);
        if rest == 0 {
            self.end_conservation(slot);
        }
        left
    }

    /// The on-hit phase of a weapon blow (0x006E0B00; SFSF `sf_onhit_hook`): a melee attacker's
    /// abilities scale the blow by their `Params[1]` % (Durability; else Endurance; else Berserk;
    /// else War Cry) and Critical Hits may make it a one-shot; a shot's own line 0x9C scales it
    /// the same way. Then the target's Assistance shares it among up to `Params[1]` friends within
    /// `Params[0]` and its Riposte sends `Params[0]` % back (both melee only), and a melee target
    /// of unit 0x510 or 0x513 answers with the 0x167 curse on the attacker. Draft: the melee set
    /// bonuses of this phase are applied by the callers (`handlers::melee_swing`'s set 4 and
    /// `World::ranged_set_damage`'s set 5).
    pub(crate) fn on_hit_phase(
        &mut self,
        source: u16,
        target: u16,
        damage: u16,
        melee: bool,
    ) -> u16 {
        let mut damage = damage;
        let marked = |w: &World, f: u16| w.figure(f).is_some_and(|t| t.has_flag(HAS_SPELLS));
        if marked(self, source) {
            if melee {
                let has = |w: &World, l: u16| w.has_spell_line(source, l);
                let scale = if let Some((_, s)) = self.slot_of_line(source, line::DURABILITY) {
                    Some(s)
                } else if let Some((_, s)) = self.slot_of_line(source, line::ENDURANCE) {
                    Some(s)
                } else if let Some((_, s)) = self.slot_of_line(source, line::BERSERK) {
                    Some(s)
                } else if !has(self, line::ENDURANCE)
                    && !has(self, line::DURABILITY)
                    && !has(self, line::BERSERK)
                {
                    self.slot_of_line(source, line::WAR_CRY).map(|(_, s)| s)
                } else {
                    None
                };
                if let Some(spell) = scale {
                    damage = (u32::from(damage) * self.param_of(spell, 1) / 100) as u16;
                }
            } else if let Some((_, spell)) = self.slot_of_line(source, line::SHOT_MULTIPLIER) {
                // The shot's own multiplier (0x006E0B00's ranged arm): a spell of line 0x9C on an
                // attacker with flag 0x20 scales the shot by its Params[1] percent and adds no
                // target (COMBAT-01-12's note: 0x9C, not 0x9E).
                damage = (u32::from(damage) * self.param_of(spell, 1) / 100) as u16;
            }
        }
        if marked(self, source) && melee {
            // Critical Hits belongs to the melee arm: the shot's arm never reads 0xDE
            // (0x006E0B00, the `else` at the action-kind test).
            if let Some((_, spell)) = self.slot_of_line(source, line::CRITICAL_HITS) {
                damage = self.critical_hit_roll(source, target, damage, spell);
            }
        }
        if marked(self, target) && melee {
            if let Some((_, spell)) = self.slot_of_line(target, line::ASSISTANCE) {
                damage = self.assist(source, target, damage, spell);
            }
            if let Some((_, spell)) = self.slot_of_line(target, line::RIPOSTE) {
                let back = (u32::from(damage) * self.param_of(spell, 0) / 100) as u16;
                let rest = damage.saturating_sub(back);
                if rest != 0 {
                    self.deal_damage(target, source, back);
                }
                damage = rest;
            }
        }
        // The blow's target answers with its own unit's curse (0x006E0B00's melee arm; a shot's
        // arm deals its damage through the arrow instead and never reaches this tail).
        if melee {
            self.blow_answers(source, target);
        }
        // The weapon's enchant effects (0x006E0B00's common tail): both arms, while the target
        // lives. (The engine's tail runs after a glance too; ours runs on a damaging hit.)
        if self.figure(target).is_some_and(|t| {
            !t.is_free() && !t.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
        }) {
            self.weapon_enchants(source, target);
        }
        damage
    }

    /// The weapon's enchant (effect) procs (0x006E0B00's tail, both arms): the weapon the action
    /// uses - `equipment[(action != 10000) * 2 + 1]`, slot 1 for the right-hand blow, slot 3 for
    /// the left-hand blow and the shot - carries up to three effect spells (chunk 2014, slots 1..3,
    /// `CGdResource+0x28`). For each in order: nothing past the first 0; the chance is
    /// [`crate::combat::enchant_chance`] of the attacker's total dexterity and intelligence and the
    /// effect's line; on `rand(10000) <= chance` the effect is added (attacker -> target), first
    /// levelled (`0x0066DE20`) when the attacker's race is 1..6 and its owner is not 0.
    fn weapon_enchants(&mut self, source: u16, target: u16) {
        let Some(f) = self.figure(source).cloned() else {
            return;
        };
        let slot = if f.job.action_type == 10000 {
            1usize
        } else {
            3
        };
        let weapon = f.equipment.get(slot).copied().unwrap_or(0);
        if weapon == 0 {
            return;
        }
        let Some(effects) = self.item_effects(weapon).copied() else {
            return;
        };
        let dex = f.stats.dexterity.max();
        let int = f.stats.intelligence.max();
        for effect in effects {
            if effect == 0 {
                break;
            }
            let line = self.handlers.spells.row(effect).map_or(0, |r| r.line);
            let chance = self.handlers.script.enchant_chance(
                source,
                target,
                effect,
                line,
                crate::combat::enchant_chance(dex, int, line).min(10_000) as u16,
            );
            if self.rng.draw(10_000) > chance {
                continue;
            }
            let spell = if f.race != 0 && self.is_player_race(f.race) && f.owner != 0 {
                self.best_spell_of_line(effect, f.level).unwrap_or(effect)
            } else {
                effect
            };
            if spell != 0 {
                self.add_spell(
                    spell,
                    SpellTarget::figure(source),
                    SpellTarget::figure(target),
                );
            }
        }
    }

    /// The blow's target answers with a curse on the attacker (0x006E0B00's melee arm): a target
    /// whose unit id is 0x510 or 0x513 casts the level-appropriate spell of the 0x167 family on the
    /// attacker, levelled by the attacker's level (0x0066DE20).
    fn blow_answers(&mut self, source: u16, target: u16) {
        let Some(t) = self.figure(target) else { return };
        if !BLOW_CURSE_UNITS.contains(&t.unit_id) {
            return;
        }
        let level = self.figure(source).map_or(0, |a| a.level);
        if let Some(spell) = self.best_spell_of_line(BLOW_CURSE_FAMILY, level) {
            self.add_spell(
                spell,
                SpellTarget::figure(target),
                SpellTarget::figure(source),
            );
        }
    }

    /// Critical Hits (SFSF `critical_hits_onhit_handler`): no effect on a target 5 levels above;
    /// a target 15 below dies; else when `damage * Params[1]` reaches the target's life the blow
    /// kills on `roll(10000) <= 5 * over% * (5 + level difference)`.
    fn critical_hit_roll(&mut self, source: u16, target: u16, damage: u16, spell: u16) -> u16 {
        if damage == 0 {
            return 0;
        }
        let (Some(s), Some(t)) = (self.figure(source), self.figure(target)) else {
            return damage;
        };
        let (sl, tl) = (i32::from(s.level), i32::from(t.level));
        if sl + 5 <= tl {
            return damage;
        }
        if sl - 15 > tl {
            return ONE_SHOT;
        }
        let tmp = (u32::from(damage) * self.param_of(spell, 1)) & 0xFFFF;
        let life = t.stats.life.current().max(0) as u32;
        if tmp < life || tmp == 0 {
            return damage;
        }
        let over = (tmp - life) * 100 / tmp;
        let chance = (5 * over as i32 * (5 + sl - tl)).max(0) as u32;
        if u32::from(self.rng.draw(10_000)) > chance {
            return damage;
        }
        ONE_SHOT
    }

    /// Assistance (SFSF `assistance_onhit_handler`; 0x006E0B00's 0xB8 block): the blow is shared
    /// among the target and up to `Params[1]` friends of it within `Params[0]` (the engine's
    /// distance); `share = damage / (n + 1)`, the first `damage % (n + 1)` friends take `share + 1`
    /// and the target keeps `share`. Each friend's share flies to it (record 35) and hits it. The
    /// friend order is the area iterator's (0x007195D0 / 0x00718F50: 8x8-cell blocks, block row
    /// outermost; SPELL-01-40), the slot index breaking a same-block tie.
    fn assist(&mut self, source: u16, target: u16, damage: u16, spell: u16) -> u16 {
        // The engine's own guard (`0x006E0B00`'s 0xB8 block: `(damage - 2) < 0x7FFD`): the blow
        // must be at least 2 and not the one-shot marker.
        if !(2..=0x7FFE).contains(&damage) {
            return damage;
        }
        let Some(t) = self.figure(target).cloned() else {
            return damage;
        };
        let most = self.param_of(spell, 1);
        let mut friends: Vec<u16> = self
            .figures_within(t.cell, (self.param_of(spell, 0) & 0xFFFF) as u16)
            .into_iter()
            .filter(|&f| f != target)
            .filter(|&f| {
                self.figure(f).is_some_and(|o| {
                    alive(o) && super::valid_spell_target(o) && self.friends(&t, o)
                })
            })
            .collect();
        // `figures_within` already lists them in the engine's 8x8-block order (SPELL-01-40);
        // cap the list in that order, so the first `most` friends take the remainder.
        friends.truncate(most as usize);
        if friends.is_empty() {
            return damage;
        }
        let parts = friends.len() as u16 + 1;
        let share = damage / parts;
        let rest = damage % parts;
        // The first `rest` friends take the extra point (`0x006E0B00`'s 0xB8 block: the friends
        // get `share + 1` while the index is below the remainder, `share` after); the target keeps
        // the `share` the caller deals it.
        for (i, f) in friends.into_iter().enumerate() {
            let amount = if (i as u16) < rest { share + 1 } else { share };
            let at = self.figure(f).map_or(t.cell, |o| o.cell);
            let flight = (super::flight_distance(t.cell, at) * 1400 / 1000).max(1);
            self.add_visual_effect(
                ASSISTANCE_HIT,
                spell,
                EffectAt::Figure(target),
                EffectAt::Figure(f),
                flight,
            );
            self.deal_damage(source, f, amount);
        }
        share
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::figure::{Cell, Figure};
    use crate::job::JobId;
    use crate::spells::{relation, SpellRow};

    /// A spell row of `line` with the given first-requirement level and `Params`.
    fn spell(id: u16, line: u16, req_level: u8, params: &[u32]) -> SpellRow {
        let mut p = [0u32; 10];
        p[..params.len()].copy_from_slice(params);
        SpellRow {
            id,
            line,
            requirements: [[0, 0, req_level], [0; 3], [0; 3]],
            params: p,
            target_kind: 1,
            relation: relation::ENEMY,
            ..SpellRow::default()
        }
    }

    /// A level-1 attacker (1, owner 1) and a level-1 target (2, owner 0) side by side.
    fn world() -> World {
        let mut w = World::new(crate::MapGrid::flat(64), crate::JobTable::from_millis(&[]));
        let mut a = Figure {
            cell: Cell::new(10, 10),
            owner: 1,
            race: 1,
            level: 1,
            ..Figure::default()
        };
        a.stats.life.base = 100;
        a.job.id = JobId::WARRIOR_NOTHING;
        let mut b = Figure {
            cell: Cell::new(11, 10),
            owner: 0,
            race: 2,
            level: 1,
            ..Figure::default()
        };
        b.stats.life.base = 100;
        b.job.id = JobId::WARRIOR_NOTHING;
        w.insert(1, a);
        w.insert(2, b);
        w
    }

    #[test]
    fn the_shot_multiplier_is_the_line_0x9c_parameter() {
        let mut w = world();
        w.handlers
            .spells
            .insert_row(spell(0x600, line::SHOT_MULTIPLIER, 1, &[0, 150]));
        w.add_spell(0x600, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        // The shot's arm: 10 * Params[1]=150 / 100 = 15.
        assert_eq!(w.on_hit_phase(1, 2, 10, false), 15);
        // The blow's arm ignores line 0x9C (and the attacker has no melee ability).
        assert_eq!(w.on_hit_phase(1, 2, 10, true), 10);
        // Without the spell-check flag there is no multiplier.
        w.figure_mut(1).unwrap().flags &= !HAS_SPELLS;
        assert_eq!(w.on_hit_phase(1, 2, 10, false), 10);
    }

    #[test]
    fn critical_hits_belong_to_the_blow_not_the_shot() {
        let mut w = world();
        w.handlers
            .spells
            .insert_row(spell(0xDE, line::CRITICAL_HITS, 1, &[0, 100]));
        w.add_spell(0xDE, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        w.figure_mut(1).unwrap().level = 20;
        // A blow 15 levels above the target is the one-shot marker (critical_hit_roll).
        assert_eq!(w.on_hit_phase(1, 2, 5, true), ONE_SHOT);
        // The shot's arm never reads 0xDE.
        assert_eq!(w.on_hit_phase(1, 2, 5, false), 5);
    }

    #[test]
    fn a_510_target_answers_a_blow_with_the_167_curse() {
        let mut w = world();
        w.handlers.spells.insert_row(spell(0x167, 0x40, 1, &[0]));
        w.handlers.spells.insert_row(spell(0x168, 0x40, 5, &[0]));
        w.figure_mut(2).unwrap().unit_id = 0x510;
        // The attacker (level 6) decides the level variant: the engine uses the attacker's level.
        w.figure_mut(1).unwrap().level = 6;
        let _ = w.on_hit_phase(1, 2, 10, true);
        // The curse's target is the attacker (source = the blow's target).
        assert!(w.has_spell_line(1, 0x40), "the curse lands on the attacker");
        assert!(!w.has_spell_line(2, 0x40));
        // A shot's arm deals its damage through the arrow and never reaches the curse.
        let mut w = world();
        w.handlers.spells.insert_row(spell(0x167, 0x40, 1, &[0]));
        w.figure_mut(2).unwrap().unit_id = 0x510;
        let _ = w.on_hit_phase(1, 2, 10, false);
        assert!(!w.has_spell_line(1, 0x40));
    }

    #[test]
    fn an_ordinary_target_takes_no_curse() {
        let mut w = world();
        w.handlers.spells.insert_row(spell(0x167, 0x40, 1, &[0]));
        let _ = w.on_hit_phase(1, 2, 10, true);
        assert!(!w.has_spell_line(1, 0x40));
    }

    #[test]
    fn the_b8_assist_gives_the_remainder_to_the_first_friends() {
        let mut w = world();
        // Figure 2 is the target (owner 1), 3 and 4 its friends beside it.
        let mut t = Figure {
            cell: Cell::new(11, 10),
            owner: 1,
            race: 1,
            level: 1,
            ..Figure::default()
        };
        t.stats.life.base = 100;
        t.job.id = JobId::WARRIOR_NOTHING;
        w.insert(2, t);
        // The attacker must be outside the scan radius, or it is a friend of the target too.
        w.figure_mut(1).unwrap().cell = Cell::new(30, 30);
        for (id, x) in [(3u16, 11u16), (4, 12)] {
            let mut f = Figure {
                cell: Cell::new(x, 10),
                owner: 1,
                race: 1,
                level: 1,
                ..Figure::default()
            };
            f.stats.life.base = 100;
            f.job.id = JobId::WARRIOR_NOTHING;
            w.insert(id, f);
        }
        // Line 0xB8: Params[0] = the scan radius, Params[1] = the friend cap.
        w.handlers
            .spells
            .insert_row(spell(0x300, 0xB8, 1, &[10, 5]));
        // Damage 7, two friends -> parts 3, share 2, remainder 1.
        let returned = w.assist(1, 2, 7, 0x300);
        assert_eq!(returned, 2, "the target keeps the share");
        assert_eq!(
            w.figure(3).unwrap().stats.life.used,
            3,
            "the first friend takes the remainder"
        );
        assert_eq!(w.figure(4).unwrap().stats.life.used, 2);
        // Below 2 or the one-shot marker the blow is not shared.
        assert_eq!(w.assist(1, 2, 1, 0x300), 1);
        assert_eq!(w.assist(1, 2, ONE_SHOT, 0x300), ONE_SHOT);
    }

    #[test]
    fn the_b8_assist_orders_its_friends_by_eight_by_eight_blocks() {
        let mut w = world();
        let mut t = Figure {
            cell: Cell::new(11, 10),
            owner: 1,
            race: 1,
            level: 1,
            ..Figure::default()
        };
        t.stats.life.base = 100;
        t.job.id = JobId::WARRIOR_NOTHING;
        w.insert(2, t);
        w.figure_mut(1).unwrap().cell = Cell::new(30, 30);
        // Block row 1 both; (10,14) is in block column 1, (6,15) in column 0: per cell figure 3
        // would be first, the block walk visits figure 4's block first.
        for (id, x, y) in [(3u16, 10u16, 14u16), (4, 6, 15)] {
            let mut f = Figure {
                cell: Cell::new(x, y),
                owner: 1,
                race: 1,
                level: 1,
                ..Figure::default()
            };
            f.stats.life.base = 100;
            f.job.id = JobId::WARRIOR_NOTHING;
            w.insert(id, f);
        }
        w.handlers
            .spells
            .insert_row(spell(0x300, 0xB8, 1, &[10, 5]));
        w.assist(1, 2, 7, 0x300);
        assert_eq!(
            w.figure(4).unwrap().stats.life.used,
            3,
            "first in block order"
        );
        assert_eq!(w.figure(3).unwrap().stats.life.used, 2);
    }

    /// A world whose figure 1 holds `weapon` in slot 1 (the right-hand blow) with dexterity and
    /// intelligence high enough that both enchant chances exceed the 0..10000 roll.
    fn enchanter(weapon: u16) -> World {
        let mut w = world();
        let a = w.figure_mut(1).unwrap();
        a.stats.dexterity.base = 2000;
        a.stats.intelligence.base = 2000;
        a.job.action_type = 10000; // the right-hand blow -> equipment[1]
        a.equipment[1] = weapon;
        w
    }

    #[test]
    fn the_weapon_enchant_procs_on_both_chance_lines() {
        let mut w = enchanter(999);
        // A normal line and the Poison line (5): both procs with the high stats above.
        w.handlers.spells.insert_row(spell(0x400, 0x20, 1, &[0]));
        w.handlers
            .spells
            .insert_row(spell(0x401, crate::combat::POISON_LINE, 1, &[0]));
        w.handlers
            .spells
            .insert_item_effects(999, [0x400, 0x401, 0]);
        let _ = w.on_hit_phase(1, 2, 10, true);
        assert!(w.has_spell_line(2, 0x20), "the normal-line effect lands");
        assert!(
            w.has_spell_line(2, crate::combat::POISON_LINE),
            "the poison-line effect lands"
        );
    }

    #[test]
    fn a_mod_lines_weapon_enchant_resolves_the_figures_level_row() {
        let mut w = enchanter(999);
        // The mod's own line, one row per level (SPELL-01-41): the proc of a level-7 figure
        // applies row 9,107, not the base row.
        for level in 1..=20u8 {
            w.handlers.spells.insert_row(spell(
                9100 + u16::from(level),
                247,
                level,
                &[u16::from(level) as u32],
            ));
        }
        w.handlers.spells.insert_item_effects(999, [9101, 0, 0]);
        w.figure_mut(1).unwrap().level = 7;
        let _ = w.on_hit_phase(1, 2, 10, true);
        let table = &w.handlers.spell_table;
        let landed: Vec<u16> = table
            .on_figure(2)
            .iter()
            .filter_map(|i| table.get(*i).map(|s| s.spell))
            .collect();
        assert_eq!(landed, vec![9107], "the level-7 row of the mod's own line");
    }

    #[test]
    fn the_weapon_enchant_stops_at_the_first_zero_effect() {
        let mut w = enchanter(999);
        w.handlers.spells.insert_row(spell(0x400, 0x20, 1, &[0]));
        w.handlers.spells.insert_row(spell(0x402, 0x22, 1, &[0]));
        w.handlers
            .spells
            .insert_item_effects(999, [0x400, 0, 0x402]);
        let _ = w.on_hit_phase(1, 2, 10, true);
        assert!(w.has_spell_line(2, 0x20), "the first effect lands");
        assert!(
            !w.has_spell_line(2, 0x22),
            "the walk stops at the first zero effect"
        );
        // An item with no effect row draws nothing.
        let mut w = enchanter(998);
        w.handlers.spells.insert_row(spell(0x400, 0x20, 1, &[0]));
        let _ = w.on_hit_phase(1, 2, 10, true);
        assert!(!w.has_spell_line(2, 0x20));
    }
}
