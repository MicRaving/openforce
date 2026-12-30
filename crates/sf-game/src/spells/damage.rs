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

/// `kGdEffectSpellVoodooHitFigure` / `kGdEffectSpellManaShieldHitFigure` /
/// `kGdEffectSpellAssistanceHitFigure`.
const VOODOO_HIT: u16 = 37;
const MANA_SHIELD_HIT: u16 = 38;
const ASSISTANCE_HIT: u16 = 35;

/// The lines (SFSF `kGdSpellLine*`).
pub(crate) mod line {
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
    #[cfg(test)]
    pub const DOMINATE_BREAK: u16 = 0xA5;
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

/// What the target's spells made of a damage ([`World::damage_phase`]).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Phase {
    /// The amount left.
    pub amount: u16,
    /// Death Grasp's chance to keep one life, when the target carries it.
    pub grasp: Option<u32>,
    /// What Feedback sends back to the source.
    pub returned: Option<Returned>,
}

/// Feedback's share and the spell it belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Returned {
    pub amount: u16,
    pub spell: u16,
}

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

    /// The damage phase (0x006F4A57, COMBAT-01-06 step 3): when the target carries the spell-check
    /// flag, one walk over its spell list changes the amount line by line, in the list's order:
    /// Invulnerability leaves 0, Endurance and Durability `Params[1]` % of a melee blow, Steel Skin
    /// takes any ranged blow, the shields fire their thorn spell `Params[1]` back at a melee
    /// attacker, Conservation's pool takes what it can of a blow that is no spell, a Mana Shield's
    /// mana of anything (record 38), and Feedback keeps `Params[0]` % of a spell for its source
    /// unless the source has Feedback itself. A figure feigning death gets up, which ends the walk.
    /// After it every hypnosis breaks, unless this damage is `quiet` (line 0xA5 on either side).
    /// Death Grasp and Feedback's return only leave word here; [`World::hurt`] settles them later.
    pub(crate) fn damage_phase(
        &mut self,
        source: u16,
        target: u16,
        amount: u16,
        blow: Blow,
        quiet: bool,
    ) -> Phase {
        let mut out = Phase {
            amount,
            grasp: None,
            returned: None,
        };
        if !self.figure(target).is_some_and(|f| f.has_flag(HAS_SPELLS)) {
            return out;
        }
        let list: Vec<(u16, u16, u16)> = {
            let table = &self.handlers.spell_table;
            table
                .on_figure(target)
                .iter()
                .filter_map(|i| table.get(*i).map(|s| (*i, s.line, s.spell)))
                .collect()
        };
        let melee = blow.is_melee();
        let mut conserve_spent = false;
        for &(slot, l, spell) in &list {
            match l {
                line::INVULNERABILITY => out.amount = 0,
                line::ENDURANCE | line::DURABILITY if melee => {
                    out.amount = (u32::from(out.amount) * self.param_of(spell, 1) / 100) as u16;
                }
                line::STEEL_SKIN if blow.is_ranged() => out.amount = 0,
                line::DEATH_GRASP => {
                    out.grasp = Some(self.param_of(spell, 2)).filter(|c| *c != 0);
                }
                line::FEIGN_DEATH => {
                    if self
                        .figure(target)
                        .is_some_and(|f| f.job.id == super::illusion::FEIGN_DEATH_JOB)
                    {
                        self.set_idle(target, crate::handlers::IdleExit::Finished);
                    }
                    break;
                }
                line::CONSERVATION if !blow.is_spell() => {
                    let (left, spent) = self.conserve(slot, out.amount);
                    out.amount = left;
                    conserve_spent |= spent;
                }
                line::FEEDBACK if blow.is_spell() && !self.has_spell_line(source, l) => {
                    let share = u32::from(out.amount) * self.param_of(spell, 0) / 100;
                    let back = u16::try_from(share).map_or(out.amount, |s| s.min(out.amount));
                    out.amount -= back;
                    out.returned = Some(Returned {
                        amount: back,
                        spell,
                    });
                }
                line::MANA_SHIELD => {
                    let taken = self.mana_now(target).min(out.amount);
                    self.change_mana_used(target, i32::from(taken));
                    out.amount -= taken;
                    self.add_visual_effect(
                        MANA_SHIELD_HIT,
                        spell,
                        EffectAt::Nothing,
                        EffectAt::Figure(target),
                        20,
                    );
                }
                _ if REFLECTING_LINES.contains(&l) && melee && source != 0 => {
                    let thorn = self.handlers.spells.row(spell).map_or(0, |r| r.param16(1));
                    if thorn != 0 {
                        self.add_spell(
                            thorn,
                            SpellTarget::figure(target),
                            SpellTarget::figure(source),
                        );
                    }
                }
                _ => {}
            }
        }
        // The conservation spell that absorbed its last point lets go after the walk
        // (`local_2b0` -> the slot clean-up at lines 242-249).
        if conserve_spent {
            if let Some((slot, _)) = self.slot_of_line(target, line::CONSERVATION) {
                self.end_conservation(slot);
            }
        }
        if !quiet {
            self.break_hypnosis(target, line::HYPNOTIZE);
            while let Some((s, _)) = self.slot_of_line(target, line::HYPNOTIZE_AREA) {
                self.handlers.spell_table.unlink(target, s);
                let clear = figure_flags::FREEZED | super::SHIELDED;
                if let Some(f) = self.figure_mut(target) {
                    f.flags &= !clear;
                }
            }
            self.break_hypnosis(target, line::HYPNOTIZE_TOWER);
            self.break_hypnosis(target, line::HYPNOTIZE_TWO);
        }
        out
    }

    /// The record a returned share of Feedback flies as (0x006F4A57's tail: kind 37 for 10 ticks).
    pub(crate) fn feedback_effect(&mut self, from: u16, to: u16, spell: u16) {
        self.add_visual_effect(
            VOODOO_HIT,
            spell,
            EffectAt::Figure(from),
            EffectAt::Figure(to),
            10,
        );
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

    /// Conservation takes a blow from its shield (SFSF `conservation_dmg_handler`). Returns the
    /// damage left and whether the shield was **strictly** smaller than the blow (`local_2b0`:
    /// 0x006F4A57 compares `shield < amount` and sets `local_2b0` only there; the slot is cleaned
    /// up after the walk when `local_2b0` is set - an exact match leaves the slot at 0 for its
    /// next periodic tick, as the body does).
    fn conserve(&mut self, slot: u16, amount: u16) -> (u16, bool) {
        let shield = self
            .handlers
            .spell_table
            .get(slot)
            .map_or(0, |s| s.get(super::magic::CONSERVATION_SHIELD));
        let spent = shield < u32::from(amount);
        let (left, rest) = if spent {
            (amount - shield as u16, 0)
        } else {
            (0, shield - u32::from(amount))
        };
        // A pool that is used up exactly stays until the next blow breaks it (0x006F4A57's 0x8C).
        self.set_key(slot, super::magic::CONSERVATION_SHIELD, rest);
        (left, spent)
    }

    /// The on-hit phase of a weapon hit that deals damage (0x006E0B00). A blow is scaled by the
    /// `Params[1]` % of the first ability its maker carries of War Cry, Berserk, Endurance and
    /// Durability; only a maker with none of them may have Critical Hits make it a one-shot. The
    /// critical set may then triple it (`rand(100) < 11`, below 0x7FFF only; ITEM-01-7), and the
    /// target's Assistance shares it among up to `Params[1]` friends within `Params[0]`. A shot is
    /// scaled by its own line 0x9C alone; its critical set follows in the caller
    /// ([`World::ranged_set_damage`]).
    pub(crate) fn on_hit_phase(
        &mut self,
        source: u16,
        target: u16,
        damage: u16,
        melee: bool,
    ) -> u16 {
        let mut damage = damage;
        let marked = self.figure(source).is_some_and(|t| t.has_flag(HAS_SPELLS));
        if !melee {
            if let Some((_, spell)) = self
                .slot_of_line(source, line::SHOT_MULTIPLIER)
                .filter(|_| marked)
            {
                damage = (u32::from(damage) * self.param_of(spell, 1) / 100) as u16;
            }
            return damage;
        }
        if marked {
            let ability = [
                line::WAR_CRY,
                line::BERSERK,
                line::ENDURANCE,
                line::DURABILITY,
            ]
            .into_iter()
            .find_map(|l| self.slot_of_line(source, l));
            if let Some((_, spell)) = ability {
                damage = (u32::from(damage) * self.param_of(spell, 1) / 100) as u16;
            } else if let Some((_, spell)) = self.slot_of_line(source, line::CRITICAL_HITS) {
                damage = self.critical_hit_roll(source, target, damage, spell);
            }
        }
        let critical_set = self.figure(source).is_some_and(|s| {
            !s.is_free() && s.set_bonus == crate::items::set_effect::MELEE_CRITICAL
        });
        if damage < ONE_SHOT && critical_set && self.rng.draw(100) < crate::handlers::SET_CHANCE {
            damage = damage.wrapping_mul(3);
        }
        if let Some((_, spell)) = self.slot_of_line(target, line::ASSISTANCE) {
            damage = self.assist(source, target, damage, spell);
        }
        damage
    }

    /// The part of a blow the target's Riposte sends back (0x006E0B00's 0xDD block): `Params[0]` %
    /// of what Assistance left. The target takes the rest, and the attacker the share.
    pub(crate) fn riposte_share(&self, target: u16, damage: u16) -> u16 {
        if !self.figure(target).is_some_and(|t| t.has_flag(HAS_SPELLS)) {
            return 0;
        }
        self.slot_of_line(target, line::RIPOSTE)
            .map_or(0, |(_, spell)| {
                (u32::from(damage) * self.param_of(spell, 0) / 100) as u16
            })
    }

    /// The weapon's enchant (effect) procs (0x006E0B00's tail, both arms): the weapon the action
    /// uses - `equipment[(action != 10000) * 2 + 1]`, slot 1 for the right-hand blow, slot 3 for
    /// the left-hand blow and the shot - carries up to three effect spells (chunk 2014, slots 1..3,
    /// `CGdResource+0x28`). For each in order: nothing past the first 0; the chance is
    /// [`crate::combat::enchant_chance`] of the attacker's total dexterity and intelligence and the
    /// effect's line; on `rand(10000) <= chance` the effect is added (attacker -> target), first
    /// levelled (`0x0066DE20`) when the attacker's race is 1..6 and its owner is not 0.
    ///
    /// What a melee blow lands (0x006E0B00's melee arm after the scaling): the target takes the
    /// blow less its Riposte's `Params[0]` %, a target of unit 0x510 or 0x513 curses the attacker,
    /// and then the Riposte's share hits the attacker, from nobody (source 0).
    #[cfg(test)]
    pub(crate) fn land_blow(&mut self, source: u16, target: u16, damage: u16) {
        let back = self.riposte_share(target, damage);
        self.deal_damage(source, target, damage.saturating_sub(back));
        self.blow_answers(source, target);
        if back != 0 {
            self.deal_damage(0, source, back);
        }
    }

    /// The common tail of a blow or a shot that hit, a glance of 0 included (0x006E0B00): while
    /// the target lives, the weapon's enchants roll. They fall on the target, or on the attacker
    /// itself when the target's counterattack set turned the blow round.
    #[cfg(test)]
    pub(crate) fn on_hit_tail(&mut self, source: u16, target: u16, turned: bool) {
        self.weapon_enchants(source, target, turned);
    }

    /// Every hit rolls them, one that dealt no damage included, while the hit's target lives. A hit
    /// the counterattack set turned (`countered`) lays them on its maker, from its maker.
    pub(crate) fn weapon_enchants(&mut self, source: u16, target: u16, countered: bool) {
        let lives = self.figure(target).is_some_and(|t| {
            !t.is_free() && !t.has_flag(figure_flags::DEAD | figure_flags::RESERVED_ONLY)
        });
        if !lives {
            return;
        }
        let bearer = if countered { source } else { target };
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
                    SpellTarget::figure(bearer),
                );
            }
        }
    }

    /// The blow's target answers with a curse on the attacker (0x006E0B00's melee arm): a target
    /// whose unit id is 0x510 or 0x513 casts the level-appropriate spell of the 0x167 family on the
    /// attacker, levelled by the attacker's level (0x0066DE20).
    pub(crate) fn blow_answers(&mut self, source: u16, target: u16) {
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

    /// Critical Hits (0x006E0B00's 0xDE block): `damage * Params[1]` must reach the target's life
    /// first (0 and a short reach never kill); then no effect on a target more than 5 levels above,
    /// a target more than 15 levels below dies, and any other dies on
    /// `roll(10000) <= 5 * over% * (5 + level difference)`.
    fn critical_hit_roll(&mut self, source: u16, target: u16, damage: u16, spell: u16) -> u16 {
        let (Some(s), Some(t)) = (self.figure(source), self.figure(target)) else {
            return damage;
        };
        let (sl, tl) = (i32::from(s.level), i32::from(t.level));
        // The reach against the target's life comes first, whatever the levels (0x006E0B00's
        // 0xDE block: `reach == 0 || reach < life` jumps past the whole block).
        let reach = u32::from(damage).wrapping_mul(self.param_of(spell, 1));
        let life = t.stats.life.current().max(0) as u32;
        if reach == 0 || reach < life || sl + 5 < tl {
            return damage;
        }
        if tl < sl - 15 {
            return ONE_SHOT;
        }
        let over = u32::try_from(u64::from(reach - life) * 100 / u64::from(reach)).unwrap_or(0);
        let chance = 5 * over * u32::try_from(5 + sl - tl).unwrap_or(0);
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
    pub(super) fn assist(&mut self, source: u16, target: u16, damage: u16, spell: u16) -> u16 {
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
        ranks(&mut w, &(1..=20).map(|l| (l, l)).collect::<Vec<_>>());
        w
    }

    /// Give the world a level table: `(level, AbilityMax)` rows (chunk 2048).
    fn ranks(w: &mut World, rows: &[(u8, u8)]) {
        let mut table = crate::experience::XpCatalog::default();
        for &(level, rank) in rows {
            table.insert_ability_max(level, rank);
        }
        w.xp.catalog = Some(std::sync::Arc::new(table));
    }

    fn put(w: &mut World, id: u16, l: u16, on: u16, params: &[u32]) {
        w.handlers.spells.insert_row(spell(id, l, 1, params));
        w.add_spell(id, SpellTarget::figure(on), SpellTarget::figure(on))
            .unwrap();
    }

    fn lost(w: &World, f: u16) -> u16 {
        w.figure(f).unwrap().stats.life.used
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
        w.blow_answers(1, 2);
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
        w.blow_answers(1, 2);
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
        w.weapon_enchants(1, 2, false);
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
        w.weapon_enchants(1, 2, false);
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
        w.weapon_enchants(1, 2, false);
        assert!(w.has_spell_line(2, 0x20), "the first effect lands");
        assert!(
            !w.has_spell_line(2, 0x22),
            "the walk stops at the first zero effect"
        );
        // An item with no effect row draws nothing.
        let mut w = enchanter(998);
        w.handlers.spells.insert_row(spell(0x400, 0x20, 1, &[0]));
        w.weapon_enchants(1, 2, false);
        assert!(!w.has_spell_line(2, 0x20));
        // Turned by the counterattack set, the effect falls on the weapon's own bearer; a target
        // the hit killed takes none and draws nothing.
        let mut w = enchanter(999);
        w.handlers.spells.insert_row(spell(0x400, 0x20, 1, &[0]));
        w.handlers.spells.insert_item_effects(999, [0x400, 0, 0]);
        w.weapon_enchants(1, 2, true);
        assert!(w.has_spell_line(1, 0x20) && !w.has_spell_line(2, 0x20));
        let mut w = enchanter(999);
        w.handlers.spells.insert_row(spell(0x400, 0x20, 1, &[0]));
        w.handlers.spells.insert_item_effects(999, [0x400, 0, 0]);
        w.figure_mut(2).unwrap().flags |= figure_flags::DEAD;
        let before = w.rng;
        w.weapon_enchants(1, 2, false);
        assert!(w.rng == before && !w.has_spell_line(2, 0x20));
    }

    /// 0x0066DE20: the rank is the level table's `AbilityMax` of the largest row at or below the
    /// figure's level, never the level itself, and nothing in reach is no spell at all.
    #[test]
    fn an_enchant_goes_by_the_level_tables_rank() {
        let mut w = world();
        // The shipped table's rows at 1, 5, 10, 20, 30 and 48 (chunk 2048 of GameData.cff).
        ranks(
            &mut w,
            &[(1, 1), (5, 3), (10, 5), (20, 9), (30, 12), (48, 20)],
        );
        for rank in 1..=20u8 {
            let id = 600 + u16::from(rank);
            w.handlers.spells.insert_row(spell(id, 0x20, rank, &[0]));
        }
        for (level, want) in [
            (5, 603),
            (10, 605),
            (20, 609),
            (30, 612),
            (50, 620),
            (9, 603),
        ] {
            assert_eq!(
                w.best_spell_of_line(601, level),
                Some(want),
                "level {level}"
            );
        }
        assert_eq!(w.best_spell_of_line(601, 0), None, "no row for the level");
        // Every requirement of a row counts, the fourth included.
        let mut late = spell(700, 0x20, 0, &[0]);
        late.requirements[0] = [9, 9, 1];
        late.spare = [0, 0, 5];
        w.handlers.spells.insert_row(late);
        w.handlers.spells.insert_row(spell(605, 0x20, 1, &[0]));
        assert_eq!(w.best_spell_of_line(601, 10), Some(700));
        // A base row of rank 100 or more lifts the limit.
        w.handlers.spells.insert_row(spell(701, 0x20, 100, &[0]));
        assert_eq!(w.best_spell_of_line(701, 1), Some(701));
        // A tie on the rank picks the first row in spell-id order (the engine's tree walk is
        // in-order): base 811 (rank 101) finds 810 (rank 101) before 811 itself.
        w.handlers.spells.insert_row(spell(809, 0x22, 1, &[0]));
        w.handlers.spells.insert_row(spell(810, 0x22, 101, &[0]));
        w.handlers.spells.insert_row(spell(811, 0x22, 101, &[0]));
        assert_eq!(w.best_spell_of_line(810, 1), Some(810));
        assert_eq!(w.best_spell_of_line(811, 1), Some(810));
    }

    /// 0x006E0B00: War Cry, Berserk, Endurance, Durability - the first one carried scales the blow
    /// alone, and Critical Hits is asked only without any of them.
    #[test]
    fn the_first_art_in_the_bodys_order_scales_the_blow() {
        let arts = [
            (0x601, line::DURABILITY, 110u32),
            (0x602, line::ENDURANCE, 120),
            (0x603, line::BERSERK, 300),
            (0x604, line::WAR_CRY, 150),
        ];
        let mut w = world();
        w.figure_mut(1).unwrap().level = 20;
        put(&mut w, 0xDE, line::CRITICAL_HITS, 1, &[0, 100]);
        assert_eq!(w.on_hit_phase(1, 2, 10, true), ONE_SHOT);
        for (id, l, percent) in arts {
            // The later the art, the earlier the body asks for it.
            put(&mut w, id, l, 1, &[0, percent]);
            assert_eq!(w.on_hit_phase(1, 2, 10, true), 10 * percent as u16 / 100);
        }
    }

    /// 0x006E0B00's 0xDE block: the reach against the target's life comes first, whatever the
    /// levels; a target exactly 5 levels above can still be struck.
    #[test]
    fn critical_hits_need_the_reach_before_the_levels() {
        let mut w = world();
        put(&mut w, 0xDE, line::CRITICAL_HITS, 1, &[0, 3]);
        w.figure_mut(1).unwrap().level = 30;
        assert_eq!(w.on_hit_phase(1, 2, 33, true), 33, "99 does not reach 100");
        assert_eq!(w.on_hit_phase(1, 2, 34, true), ONE_SHOT);
        w.figure_mut(1).unwrap().level = 1;
        w.figure_mut(2).unwrap().level = 7;
        assert_eq!(w.on_hit_phase(1, 2, 99, true), 99, "6 levels above: never");
    }

    /// 0x006E0B00: the target takes the blow less the Riposte's share, then the attacker takes
    /// the share from nobody, so it holds no grudge for it.
    #[test]
    fn riposte_hits_after_the_blow_and_from_nobody() {
        let mut w = world();
        put(&mut w, 0xDD, line::RIPOSTE, 2, &[30, 0]);
        w.land_blow(1, 2, 20);
        assert_eq!((lost(&w, 2), lost(&w, 1)), (14, 6));
        // The attacker's own 14-point blow records a tenth of the target's bar against it
        // (parity210's record_damage: 14 * 10000 / 100 / 10 = 140); the Riposte share from
        // nobody adds no entry, and the target records no source for it.
        let hate = &w.figure(1).unwrap().hate;
        let recorded: Vec<_> = hate.iter().filter(|h| h.hate != 0).collect();
        assert_eq!(recorded.len(), 1);
        assert_eq!((recorded[0].figure, recorded[0].hate), (2, 140));
        // A blow the share takes whole still comes back.
        let whole = spell(0xDD, line::RIPOSTE, 1, &[100, 0]);
        w.handlers.spells.insert_row(whole);
        w.land_blow(1, 2, 20);
        assert_eq!((lost(&w, 2), lost(&w, 1)), (14, 26));
    }

    /// 0x006F4A57: Feedback sends its share back after the target's own, never to a source that
    /// carries Feedback itself.
    #[test]
    fn feedback_spares_a_source_with_feedback() {
        let mut w = world();
        put(&mut w, 0xD5, line::FEEDBACK, 2, &[40]);
        w.deal_spell_damage(1, 2, 10, false);
        assert_eq!((lost(&w, 2), lost(&w, 1)), (6, 4));
        put(&mut w, 0xD5, line::FEEDBACK, 1, &[40]);
        w.deal_spell_damage(1, 2, 10, false);
        assert_eq!((lost(&w, 2), lost(&w, 1)), (16, 4));
    }

    /// 0x006F4A57 (spells219 point 6): line 0xA5 (Dominate's break) suppresses the hypnosis break
    /// and the hate record of a damage, from a living source carrying it or from the target.
    #[test]
    fn dominate_break_line_keeps_a_blow_from_breaking_hypnosis_or_recording_hate() {
        let mut w = world();
        w.handlers
            .spells
            .insert_row(spell(0x15, line::HYPNOTIZE, 1, &[2000, 9, 4]));
        w.handlers
            .spells
            .insert_row(spell(0x69D, line::DOMINATE_BREAK, 1, &[2000]));
        w.add_spell(0x15, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        w.add_spell(0x69D, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        w.deal_damage(1, 2, 3);
        assert!(
            w.has_spell_line(2, line::HYPNOTIZE),
            "the target's line 0xA5 keeps the hypnosis"
        );
        assert!(
            w.figure(2).unwrap().hate.iter().all(|h| h.figure != 1),
            "and no hate is recorded"
        );
        let (slot, _) = w.slot_of_line(2, line::DOMINATE_BREAK).unwrap();
        w.handlers.spell_table.unlink(2, slot);
        w.deal_damage(1, 2, 3);
        assert!(!w.has_spell_line(2, line::HYPNOTIZE));
        assert!(w.figure(2).unwrap().hate.iter().any(|h| h.figure == 1));
        // A living source carrying line 0xA5 suppresses it too (source side of local_29c).
        let mut w = world();
        w.handlers
            .spells
            .insert_row(spell(0x15, line::HYPNOTIZE, 1, &[2000, 9, 4]));
        w.handlers
            .spells
            .insert_row(spell(0x69D, line::DOMINATE_BREAK, 1, &[2000]));
        w.add_spell(0x15, SpellTarget::figure(2), SpellTarget::figure(2))
            .unwrap();
        w.add_spell(0x69D, SpellTarget::figure(1), SpellTarget::figure(1))
            .unwrap();
        w.deal_damage(1, 2, 3);
        assert!(w.has_spell_line(2, line::HYPNOTIZE));
        assert!(w.figure(2).unwrap().hate.iter().all(|h| h.figure != 1));
    }

    /// 0x006F4A57 (spells219 point 6): Death Grasp's roll(100) happens at the damage tail only
    /// when the chance byte is non-zero and the amount reaches the target's life; below that no
    /// random number is drawn and the amount is unchanged.
    #[test]
    fn death_grasp_rolls_only_when_the_blow_reaches_the_targets_life() {
        let mut w = world();
        w.handlers
            .spells
            .insert_row(spell(0x700, line::DEATH_GRASP, 1, &[0, 0, 100]));
        w.add_spell(0x700, SpellTarget::figure(1), SpellTarget::figure(2))
            .unwrap();
        // The stagger roll (SPELL-01-35) also draws one rand(100) on a spell hit; a tower's
        // shooter skips it, so the stream proves the Death Grasp draw alone below the life.
        w.figure_mut(1).unwrap().flags |= figure_flags::TOWER;
        let before = w.rng.words();
        w.deal_spell_damage(1, 2, 10, false);
        assert_eq!(w.rng.words(), before, "no roll below the life");
        assert_eq!(lost(&w, 2), 10);
        // Now 100 of 90 life left: the roll is made and 100 % leaves the target at one life.
        w.deal_spell_damage(1, 2, 100, false);
        assert_ne!(w.rng.words(), before, "the roll at the tail");
        assert_eq!(w.figure(2).unwrap().stats.life.current(), 1);
    }

    /// 0x006F4A57 (spells219 round 2): the target's spells are walked **once** in list (slot)
    /// order, each line at its own place, not in three modifier/shield/consumer rounds. The
    /// shipped line spells (Conservation 0x8C, Endurance 0x97, Mana Shield 0xDA, Feedback 0xD5,
    /// the shields, Feign Death, Fate's Death Grasp) can stack on one figure, so the two orders
    /// give different numbers:
    /// - Conservation (shield 30) in slot 1 and Endurance (P1 50) in slot 2, a melee blow of
    ///   100: the walk takes 30 off first (amount 70), then scales to 70 * 50 / 100 = 35. The
    ///   old three rounds scaled first (50) and took the shield off after (20).
    /// - Mana Shield (50 mana) in slot 1 and Feedback (40 %) in slot 2, a spell of 100: mana
    ///   takes 50 first (amount 50), Feedback returns 40 % of 50 = 20, target takes 30 and the
    ///   source takes 20. The old rounds returned 40 % of 100 (40) and the target took 10.
    ///
    /// The reverse slot order agrees with the old rounds (20; and 10/40), so slot order is the
    /// rule. `conserve_spent` reproduces `local_2b0` (the shield is cleaned up after the walk
    /// only when it was strictly smaller than the blow; an exact match leaves the 0-key slot
    /// for its next periodic tick).
    #[test]
    fn the_damage_phase_is_one_walk_in_slot_order() {
        // Conservation before Endurance: 100 -> 70 -> 35 (old three rounds: 20).
        let mut w = world();
        put(&mut w, 0x8C, line::CONSERVATION, 2, &[30, 15000]);
        let (slot, _) = w.slot_of_line(2, line::CONSERVATION).unwrap();
        w.set_key(slot, crate::spells::magic::CONSERVATION_SHIELD, 30);
        put(&mut w, 0x97, line::ENDURANCE, 2, &[0, 50]);
        w.deal_damage(1, 2, 100);
        assert_eq!(
            lost(&w, 2),
            35,
            "(100 - 30) * 50 / 100, the body's slot order"
        );
        assert!(
            !w.has_spell_line(2, line::CONSERVATION),
            "spent shield ends"
        );
        // Endurance before Conservation: 100 -> 50 -> 20 (both orders agree here).
        let mut w = world();
        put(&mut w, 0x97, line::ENDURANCE, 2, &[0, 50]);
        put(&mut w, 0x8C, line::CONSERVATION, 2, &[30, 15000]);
        let (slot, _) = w.slot_of_line(2, line::CONSERVATION).unwrap();
        w.set_key(slot, crate::spells::magic::CONSERVATION_SHIELD, 30);
        w.deal_damage(1, 2, 100);
        assert_eq!(lost(&w, 2), 20, "100 * 50 / 100 - 30");
        // Mana Shield before Feedback: mana 50 takes 50 off 100, Feedback returns 40 % of 50.
        let mut w = world();
        {
            let t = w.figure_mut(2).unwrap();
            t.stats.mana.base = 50;
            t.stats.mana.used = 0;
        }
        put(&mut w, 0xDA, line::MANA_SHIELD, 2, &[15000]);
        put(&mut w, 0xD5, line::FEEDBACK, 2, &[40]);
        w.deal_spell_damage(1, 2, 100, false);
        assert_eq!((lost(&w, 2), lost(&w, 1)), (30, 20));
        assert_eq!(w.mana_now(2), 0);
        // Feedback before Mana Shield: 40 % of 100 returns 40, then mana 50 takes 50 of 60.
        let mut w = world();
        {
            let t = w.figure_mut(2).unwrap();
            t.stats.mana.base = 50;
            t.stats.mana.used = 0;
        }
        put(&mut w, 0xD5, line::FEEDBACK, 2, &[40]);
        put(&mut w, 0xDA, line::MANA_SHIELD, 2, &[15000]);
        w.deal_spell_damage(1, 2, 100, false);
        assert_eq!((lost(&w, 2), lost(&w, 1)), (10, 40));
        assert_eq!(w.mana_now(2), 0);
    }

    /// 0x006E0B00's tail: a turned blow's enchant falls on the attacker, a dead target takes none.
    #[test]
    fn a_turned_blows_enchant_falls_on_its_maker() {
        let mut w = enchanter(999);
        w.handlers.spells.insert_row(spell(0x400, 0x20, 1, &[0]));
        w.handlers.spells.insert_item_effects(999, [0x400, 0, 0]);
        w.on_hit_tail(1, 2, true);
        assert!(w.has_spell_line(1, 0x20) && !w.has_spell_line(2, 0x20));
        let mut w = enchanter(999);
        w.handlers.spells.insert_row(spell(0x400, 0x20, 1, &[0]));
        w.handlers.spells.insert_item_effects(999, [0x400, 0, 0]);
        w.figure_mut(2).unwrap().flags |= figure_flags::DEAD;
        w.on_hit_tail(1, 2, false);
        assert!(!w.has_spell_line(1, 0x20) && !w.has_spell_line(2, 0x20));
    }
}
