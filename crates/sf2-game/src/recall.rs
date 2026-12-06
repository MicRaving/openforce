// SPDX-License-Identifier: GPL-3.0-or-later
//! The avatar's Recall ("Summon Heroes"): a cast on a living hero that brings that hero beside the
//! avatar from anywhere on the map, as long as the hero is not in a fight (`SF2-HEROES-C-RECALL`).
//! Also what a party bar asks about both of its buttons.

use crate::campaign::AVATAR_CATEGORY;
use crate::chain::ChainKind;
use crate::heroes::Who;
use crate::spellmem::PARAM_MANA_COST;
use crate::spells::{CastTarget, SpellRefusal};
use crate::world::{Command, EntityClass, EntityId, World};
use crate::xp::HERO_CATEGORY;

/// The Recall spell the button casts (`src: 0x007A5FF0`, `0x0080CA70 [decomp]`).
pub const RECALL_SPELL: u32 = 0x4c;

/// The class the spell builds (`src: 0x008AAB20 [decomp]`).
pub const RECALL_CLASS: &str = "CGdSpellSummonHero";

/// A hostile figure this close to the hero (or aiming at the party there) holds it in a fight
/// (`src: 0x0080BED0 [decomp]`).
pub const FIGHT_NEAR: f32 = 10.0;

/// A hostile figure this close to the hero holds it when its target is one of the party within
/// [`FIGHT_NEAR`] of the hero.
pub const FIGHT_REACHING: f32 = 30.0;

/// A hero nearer to the avatar than this is not recalled (`src: 0x0080C2B0 [decomp]`).
pub const ALREADY_NEAR: f32 = 25.0;

impl World {
    fn between(&self, a: EntityId, b: EntityId) -> Option<f32> {
        let (a, b) = (self.entity(a)?, self.entity(b)?);
        Some((a.position[0] - b.position[0]).hypot(a.position[2] - b.position[2]))
    }

    /// Is a living hero held in a fight (`src: 0x0080BED0 [decomp]`)? The original measures the
    /// last test along the walk grid and also asks where each enemy is heading; the port measures
    /// straight and leaves the heading out (**stand-in**).
    #[must_use]
    pub fn is_entangled(&self, hero: EntityId) -> bool {
        let Some(player) = self.entity(hero).and_then(|e| e.owner.as_deref()) else {
            return false;
        };
        let near: Vec<EntityId> = self
            .entities()
            .iter()
            .filter(|e| {
                e.alive
                    && e.class == EntityClass::Figure
                    && e.owner.as_deref() == Some(player)
                    && self.between(e.id, hero).is_some_and(|d| d <= FIGHT_NEAR)
            })
            .map(|e| e.id)
            .collect();
        self.entities().iter().any(|enemy| {
            if !enemy.alive
                || enemy.class != EntityClass::Figure
                || !self.is_hostile(hero, enemy.id)
            {
                return false;
            }
            let Some(distance) = self.between(enemy.id, hero) else {
                return false;
            };
            let aims_at_party = match self.running_chain(enemy.id).map(|c| c.kind) {
                Some(ChainKind::AttackMelee { target } | ChainKind::AttackRanged { target }) => {
                    near.contains(&target)
                }
                _ => false,
            };
            distance <= FIGHT_NEAR || (distance <= FIGHT_REACHING && aims_at_party)
        })
    }

    /// The tests of the Recall button that do not look at the mana
    /// (`src: 0x0080C2B0 [decomp]`).
    fn recall_possible(&self, avatar: EntityId, hero: EntityId) -> Result<(), SpellRefusal> {
        let me = self
            .entity(avatar)
            .filter(|e| e.alive && e.class == EntityClass::Figure)
            .ok_or(SpellRefusal::CasterGone)?;
        if me.unit.is_none_or(|u| u.category != AVATAR_CATEGORY) {
            return Err(SpellRefusal::WrongTarget);
        }
        // The engine asks the avatar's combat aspect for two of its bits; the port asks whether
        // it is fighting (`conf: low`).
        if self.is_fighting(avatar) {
            return Err(SpellRefusal::InCombat);
        }
        let it = self
            .entity(hero)
            .filter(|e| e.alive && e.class == EntityClass::Figure)
            .ok_or(SpellRefusal::TargetGone)?;
        if it.unit.is_none_or(|u| u.category != HERO_CATEGORY) || it.owner != me.owner {
            return Err(SpellRefusal::WrongTarget);
        }
        if self.is_entangled(hero) {
            return Err(SpellRefusal::InCombat);
        }
        if self.between(avatar, hero).is_none_or(|d| d < ALREADY_NEAR) {
            return Err(SpellRefusal::TooNear);
        }
        Ok(())
    }

    /// The test behind the avatar's Summon Heroes button for the selected hero: [the position
    /// tests](Self::is_entangled), 25 or more apart, and the mana for the spell.
    ///
    /// # Errors
    ///
    /// The reason the button is not offered.
    pub fn can_recall(&self, avatar: EntityId, hero: EntityId) -> Result<(), SpellRefusal> {
        self.recall_possible(avatar, hero)?;
        let stats = self
            .entity(avatar)
            .and_then(|e| e.stats.as_ref())
            .ok_or(SpellRefusal::CasterGone)?;
        let record = &self
            .spells
            .table
            .get(RECALL_SPELL)
            .ok_or(SpellRefusal::UnknownSpell)?
            .record;
        if record.eval(PARAM_MANA_COST, 0.0, stats.level) > stats.mana {
            return Err(SpellRefusal::NotEnoughMana);
        }
        Ok(())
    }

    /// The player's Recall command for the hero at a party position: the living avatar casts the
    /// spell on that hero's figure with the next step (`src: 0x0080CA70 [decomp]`).
    ///
    /// # Errors
    ///
    /// [`SpellRefusal`]; nothing is queued.
    pub fn recall_hero(&mut self, player: &str, position: u8) -> Result<(), SpellRefusal> {
        let figure = |who| {
            self.sheet(player, who)
                .and_then(|s| self.figure_of(player, s.unit))
        };
        let avatar = figure(Who::Avatar).ok_or(SpellRefusal::CasterGone)?;
        let hero = figure(Who::Hero(position)).ok_or(SpellRefusal::TargetGone)?;
        self.can_recall(avatar, hero)?;
        self.push_command(Command::Cast {
            caster: avatar,
            spell: RECALL_SPELL,
            target: CastTarget::Figure(hero),
        });
        Ok(())
    }

    /// The party positions of the heroes the avatar can recall now.
    #[must_use]
    pub fn recallable_heroes(&self, player: &str) -> Vec<u8> {
        let Some(rpg) = self.player_rpg(player) else {
            return Vec::new();
        };
        let Some(avatar) = rpg
            .avatar
            .as_ref()
            .and_then(|a| self.figure_of(player, a.unit))
        else {
            return Vec::new();
        };
        rpg.heroes
            .iter()
            .filter(|(_, hero)| {
                self.figure_of(player, hero.sheet.unit)
                    .is_some_and(|id| self.can_recall(avatar, id).is_ok())
            })
            .map(|(at, _)| *at)
            .collect()
    }

    /// The living members that are offered the Resurrect button while this corpse is selected.
    #[must_use]
    pub fn revivers(&self, corpse: EntityId) -> Vec<EntityId> {
        self.entities()
            .iter()
            .filter(|e| e.alive && self.can_resurrect(e.id, corpse).is_ok())
            .map(|e| e.id)
            .collect()
    }

    /// The dead members of a player whose skull is running, with the ticks each has left before
    /// the game is lost.
    #[must_use]
    pub fn dead_members(&self, player: &str) -> Vec<(Who, u64)> {
        let Some(rpg) = self.player_rpg(player) else {
            return Vec::new();
        };
        rpg.deaths
            .keys()
            .map(|slot| match slot.checked_sub(1) {
                None => Who::Avatar,
                Some(at) => Who::Hero(at),
            })
            .filter(|who| {
                self.sheet(player, *who)
                    .is_some_and(|s| self.figure_of(player, s.unit).is_none())
            })
            .filter_map(|who| Some((who, self.revive_ticks_left(player, who)?)))
            .collect()
    }

    /// The ticks left on a dead member's skull; `None` for a member whose skull is not running.
    #[must_use]
    pub fn revive_ticks_left(&self, player: &str, who: Who) -> Option<u64> {
        Some(self.skull_ends(player, who)?.saturating_sub(self.tick()))
    }
}

/// Start the Recall spell's effect: the tests again, without the mana, then the hero is put
/// beside the avatar and drops its orders (`src: 0x008AA9B0 [decomp]`). The original searches a
/// free spot within 10 of the avatar; the port takes the first step of the party's arrival ring
/// (**stand-in**).
pub(crate) fn start(world: &mut World, avatar: EntityId, target: CastTarget) {
    let CastTarget::Figure(hero) = target else {
        return;
    };
    if world.recall_possible(avatar, hero).is_err() {
        return;
    }
    let Some(at) = world.entity(avatar).map(|e| [e.position[0], e.position[2]]) else {
        return;
    };
    let spot = world.entry_spot(at, 1);
    world.teleport(hero, spot);
}
