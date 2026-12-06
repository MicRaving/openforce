// SPDX-License-Identifier: GPL-3.0-or-later
//! A dead party member: the corpse tag, the player's death clock, the party's Resurrect and the
//! game over of a skull that filled (`SF2-HEROES-C-*`).
//!
//! Dying takes nothing from the player: the roster entry and its sheet stay. The dying figure is
//! renamed `<tag>_DEAD` and lies as a corpse until the rot job releases it. The player keeps, per
//! party member, the tick the member's skull timer started. A living avatar or hero casts the
//! Resurrect spell on the corpse; the member is rebuilt where the corpse lies with a tenth of its
//! health and no mana. A member that stays without a figure past the window ends the campaign
//! game for its player.

use sf2_data::layers::LayerStack;

use crate::campaign::AVATAR_CATEGORY;
use crate::heroes::{HeroRefusal, Who};
use crate::spellmem::PARAM_MANA_COST;
use crate::spells::{CastTarget, SpellRefusal};
use crate::world::{Entity, EntityClass, EntityId, Spawn, UnitRef, World, AVATAR_SUFFIX};
use crate::xp::HERO_CATEGORY;

/// The party's Resurrect spell: the one the in-world button casts
/// (`src: 0x0080A5A0`, `0x0080A0E0 [decomp]`).
pub const RESURRECT_SPELL: u32 = 0x26;

/// The class the spell builds (`src: 0x008AA110 [decomp]`).
pub const RESURRECT_CLASS: &str = "CGdSpellResurrectionParty";

/// What the engine appends to the tag of a dying entity (`src: 0x007F15B0 [decomp]`).
pub const DEAD_SUFFIX: &str = "_DEAD";

/// The skull window: a member without a figure for more than this many ticks after its death
/// stamp ends the game (`src: 0x007E2700 [decomp]`).
pub const SKULL_TICKS: u64 = 1800;

/// How often the players' skull timers are looked at: every 2 s (`src: 0x007E5BA0`,
/// `0x007E39B0 [decomp]`). The phase of the timer against the world's tick is a stand-in.
pub const SKULL_CHECK_TICKS: u64 = 20;

/// The health a revived member comes back with, in percent of its maximum
/// (`src: 0x007E3000`, `0x007E4270`, `0x00854BE0 [decomp]`). Its mana is empty.
pub const REVIVED_HEALTH_PERCENT: f32 = 10.0;

/// The slot of the avatar in [`crate::PlayerRpg::deaths`]; a hero's slot is its party position
/// plus one.
pub const AVATAR_SLOT: u8 = 0;

/// The player's record of one party member's deaths (`src: 0x0082C980`, `0x007DD6B0`,
/// `0x007DD6E0`, `0x007E3000 [decomp]`). A stamp of 0 means no death is running.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct DeathClock {
    /// The tick the running skull timer counts from.
    pub stamp: u64,
    /// The stamp before the last change.
    pub previous: u64,
    /// The tick the member's figure was last spawned.
    pub revived: u64,
}

impl DeathClock {
    /// The member dies at `now`. The time it spent dead before, less the time it has lived
    /// since, is carried over: the new stamp is that much in the past when it is more than
    /// nothing and less than the window, else it is `now` (`src: 0x0082CA40..0x0082CB4D`).
    pub fn die(&mut self, now: u64) {
        let signed = |v: u64| i128::from(v);
        let debt = 2 * signed(self.revived) - signed(self.previous) - signed(now);
        let stamp = match u64::try_from(debt) {
            Ok(debt) if debt > 0 && debt < SKULL_TICKS => now.saturating_sub(debt),
            _ => now,
        };
        self.previous = self.stamp;
        self.stamp = stamp;
    }

    /// The member's figure is spawned at `now`; `true` when a death was running, which makes the
    /// spawn a revival (`src: 0x007E31B1..0x007E3202`).
    pub fn spawned(&mut self, now: u64) -> bool {
        let was_dead = self.stamp != 0;
        self.previous = self.stamp;
        self.stamp = 0;
        self.revived = now;
        was_dead
    }

    /// The member leaves the roster: the running death is dropped (`src: 0x00863C70`).
    pub fn clear(&mut self) {
        self.previous = self.stamp;
        self.stamp = 0;
    }

    /// The tick after which the skull is full, while a death is running.
    #[must_use]
    pub fn ends(&self) -> Option<u64> {
        (self.stamp != 0).then(|| self.stamp.saturating_add(SKULL_TICKS))
    }

    /// Is the skull full at `now`?
    #[must_use]
    pub fn expired(&self, now: u64) -> bool {
        self.ends().is_some_and(|end| now > end)
    }
}

fn slot_of(who: Who) -> u8 {
    match who {
        Who::Avatar => AVATAR_SLOT,
        Who::Hero(at) => at.saturating_add(1),
    }
}

fn is_party_unit(unit: Option<UnitRef>) -> bool {
    unit.is_some_and(|u| u.category == HERO_CATEGORY || u.category == AVATAR_CATEGORY)
}

impl World {
    // ---- reading ------------------------------------------------------------------------------

    /// Is the entity a figure that died and still lies in the world (dying or a corpse)? A
    /// figure that vanished, or whose corpse rotted, is not.
    #[must_use]
    pub fn is_corpse(&self, id: EntityId) -> bool {
        self.entity(id)
            .is_some_and(|e| e.class == EntityClass::Figure && !e.alive)
            && (matches!(
                self.figure_phase(id),
                crate::chain::Phase::Dying | crate::chain::Phase::Corpse
            ) || self.death_pending(id))
    }

    /// The death clock of a party member; `None` for a member that never died or spawned.
    #[must_use]
    pub fn death_clock(&self, player: &str, who: Who) -> Option<DeathClock> {
        self.player_rpg(player)?.deaths.get(&slot_of(who)).copied()
    }

    /// The tick after which a dead member's skull is full: what a portrait timer counts to.
    #[must_use]
    pub fn skull_ends(&self, player: &str, who: Who) -> Option<u64> {
        self.death_clock(player, who)?.ends()
    }

    /// Did a skull of this player fill (the campaign game over)?
    #[must_use]
    pub fn party_fallen(&self, player: &str) -> bool {
        self.player_rpg(player).is_some_and(|r| r.fallen)
    }

    /// The players whose skull filled, in name order.
    #[must_use]
    pub fn fallen_players(&self) -> Vec<String> {
        self.rpg
            .iter()
            .filter(|(_, rpg)| rpg.fallen)
            .map(|(player, _)| player.clone())
            .collect()
    }

    /// The corpse of a party member that still lies in the world.
    #[must_use]
    pub fn corpse_of(&self, player: &str, who: Who) -> Option<EntityId> {
        let unit = self.sheet(player, who)?.unit;
        self.corpses_of(player, unit).into_iter().next_back()
    }

    fn corpses_of(&self, player: &str, unit: UnitRef) -> Vec<EntityId> {
        self.entities()
            .iter()
            .filter(|e| {
                !e.alive
                    && e.owner.as_deref() == Some(player)
                    && e.unit == Some(unit)
                    && self.is_corpse(e.id)
            })
            .map(|e| e.id)
            .collect()
    }

    /// The party member a figure is: its owner and which sheet.
    fn member_of(&self, id: EntityId) -> Option<(String, Who)> {
        let entity = self.entity(id)?;
        let (unit, player) = (entity.unit?, entity.owner.as_deref()?);
        if entity.class != EntityClass::Figure || !is_party_unit(Some(unit)) {
            return None;
        }
        let rpg = self.player_rpg(player)?;
        let who = if rpg.avatar.as_ref().is_some_and(|a| a.unit == unit) {
            Who::Avatar
        } else {
            Who::Hero(
                rpg.heroes
                    .iter()
                    .find(|(_, hero)| hero.sheet.unit == unit)
                    .map(|(at, _)| *at)?,
            )
        };
        Some((player.to_owned(), who))
    }

    // ---- dying --------------------------------------------------------------------------------

    /// The death handler's part that is not the die chain (`src: 0x0082C980 [decomp]`): the tag
    /// is renamed and a party member's death clock starts. Called when health reaches 0.
    pub(crate) fn figure_died(&mut self, id: EntityId) {
        self.rename_dead(id);
        if let Some((player, who)) = self.member_of(id) {
            let now = self.tick;
            if let Some(rpg) = self.rpg.get_mut(&player) {
                rpg.deaths.entry(slot_of(who)).or_default().die(now);
            }
        }
    }

    /// `<tag>` becomes `<tag>_DEAD`. When something in the world is called that already, the
    /// dying entity loses its tag instead (`src: 0x0082CB78`, `0x007F15B0 [decomp]`).
    fn rename_dead(&mut self, id: EntityId) {
        let Some(tag) = self.entity(id).and_then(|e| e.tag.clone()) else {
            return;
        };
        if tag.is_empty() {
            return;
        }
        let dead = format!("{tag}{DEAD_SUFFIX}");
        let taken = self
            .entities_tagged(&dead)
            .any(|e| e.id != id && (e.alive || self.is_corpse(e.id)));
        self.set_tag(id, (!taken).then_some(dead));
    }

    /// A dead figure leaves the world: its job state is over and its tag is free again.
    pub(crate) fn release_corpse(&mut self, id: EntityId) {
        self.end_death(id);
        self.set_tag(id, None);
    }

    // ---- coming back --------------------------------------------------------------------------

    /// What a spawn of a party member does to the player's record (`src: 0x007E3000`,
    /// `0x007E4270 [decomp]`): a running death ends and the figure is revived with a tenth of its
    /// health and no mana.
    pub(crate) fn party_spawned(&mut self, player: &str, who: Who, id: EntityId) {
        let now = self.tick;
        let Some(rpg) = self.rpg.get_mut(player) else {
            return;
        };
        if !rpg.deaths.entry(slot_of(who)).or_default().spawned(now) {
            return;
        }
        if let Some(stats) = self.entity_mut(id).and_then(|e| e.stats.as_mut()) {
            stats.health = stats.max_health() * REVIVED_HEALTH_PERCENT * 0.01;
            stats.mana = 0.0;
        }
    }

    /// Take the corpses of a party member out of the world, as a spawn of that member does
    /// (`src: 0x007E3000`, `0x007E4270 [decomp]`).
    pub(crate) fn release_corpses_of(&mut self, player: &str, unit: UnitRef) {
        for id in self.corpses_of(player, unit) {
            self.release_corpse(id);
        }
    }

    /// `SpawnAvatar(player, ..)` (`src: 0x00862450`, `0x007E4270 [decomp]`): the figure of the
    /// player's avatar sheet, tagged `<player>Avatar`, when the player has no living one. A
    /// corpse is removed and the spawn revives a dead avatar. The original looks for a free spot
    /// near the point; the port puts the figure on the point (**stand-in**).
    ///
    /// # Errors
    ///
    /// [`HeroRefusal`]; nothing is created.
    pub fn spawn_avatar(
        &mut self,
        stack: &LayerStack,
        player: &str,
        at: [f32; 2],
    ) -> Result<EntityId, HeroRefusal> {
        let unit = self
            .sheet(player, Who::Avatar)
            .ok_or(HeroRefusal::NotInRoster)?
            .unit;
        if self.figure_of(player, unit).is_some() {
            return Err(HeroRefusal::Spawned);
        }
        let level = self.avatar_xp(player).map_or(1, |a| a.level);
        let tag = format!("{player}{AVATAR_SUFFIX}");
        self.release_corpses_of(player, unit);
        let spawn = Spawn {
            unit,
            level,
            tag: Some(&tag),
            owner: Some(player),
            at,
        };
        let id = self
            .spawn_figure(stack, spawn)
            .ok_or(HeroRefusal::NoRecord)?;
        self.apply_sheet(player, Who::Avatar, true);
        self.party_spawned(player, Who::Avatar, id);
        Ok(id)
    }

    /// The test behind the party's Resurrect button (`src: 0x0080A0E0 [decomp]`): a living avatar
    /// or hero, a dead avatar or hero of the same team still lying there, and the mana for the
    /// spell. The original's gate has no range, enemy or memory test.
    ///
    /// # Errors
    ///
    /// The reason the button is not offered.
    pub fn can_resurrect(&self, caster: EntityId, target: EntityId) -> Result<(), SpellRefusal> {
        let me = self
            .entity(caster)
            .filter(|e| e.alive && e.class == EntityClass::Figure)
            .ok_or(SpellRefusal::CasterGone)?;
        let stats = me.stats.as_ref().ok_or(SpellRefusal::CasterGone)?;
        // A player whose skull filled has lost: its dead stay dead.
        if !self.is_corpse(target)
            || self
                .entity(target)
                .and_then(|e| e.owner.as_deref())
                .is_some_and(|player| self.party_fallen(player))
        {
            return Err(SpellRefusal::TargetGone);
        }
        let dead = self.entity(target).ok_or(SpellRefusal::TargetGone)?;
        if me.team != dead.team || !is_party_unit(me.unit) || self.member_of(target).is_none() {
            return Err(SpellRefusal::WrongTarget);
        }
        let record = &self
            .spells
            .table
            .get(RESURRECT_SPELL)
            .ok_or(SpellRefusal::UnknownSpell)?
            .record;
        let power = stats.spells.power(RESURRECT_SPELL, stats.level);
        if record.eval(PARAM_MANA_COST, power, stats.level) > stats.mana {
            return Err(SpellRefusal::NotEnoughMana);
        }
        Ok(())
    }

    /// The effect of the Resurrect spell (`src: 0x008AA030 [decomp]`): the dead member is built
    /// again where its corpse lies, with its sheet, and the corpse is gone. The new figure is a
    /// new entity under the member's own tag.
    pub(crate) fn resurrect(&mut self, target: EntityId) -> Option<EntityId> {
        if !self.is_corpse(target) {
            return None;
        }
        let (player, who) = self.member_of(target)?;
        let unit = self.sheet(&player, who)?.unit;
        if self.figure_of(&player, unit).is_some() {
            return None;
        }
        let (tag, level) = match who {
            Who::Avatar => (
                format!("{player}{AVATAR_SUFFIX}"),
                self.avatar_xp(&player).map_or(1, |a| a.level),
            ),
            Who::Hero(at) => {
                let hero = self.player_rpg(&player)?.heroes.get(&at)?;
                (format!("{player}{}", hero.template), hero.level)
            }
        };
        let corpse = self.entity(target)?.clone();
        let id = EntityId(u32::try_from(self.entities.len()).ok()?);
        self.release_corpses_of(&player, unit);
        let team = self.player_team(&player).or(corpse.team);
        let mut stats = corpse.stats.clone();
        if let Some(stats) = stats.as_mut() {
            stats.level = level;
        }
        self.entities.push(Entity {
            id,
            alive: true,
            tag: None,
            team,
            level,
            stats,
            ..corpse
        });
        self.set_tag(id, Some(tag));
        self.copy_job_registration(target, id);
        self.apply_sheet(&player, who, true);
        self.party_spawned(&player, who, id);
        Some(id)
    }

    // ---- the skull ----------------------------------------------------------------------------

    /// Every 2 s in a single player game: a player with a party member that has no figure and a
    /// full skull is out (`src: 0x007E2700 [decomp]`).
    pub(crate) fn step_skulls(&mut self) {
        if !self.single_player() || !self.tick.is_multiple_of(SKULL_CHECK_TICKS) {
            return;
        }
        let now = self.tick;
        let mut fallen = Vec::new();
        for (player, rpg) in &self.rpg {
            if rpg.fallen || self.script_flags().player_out(player) {
                continue;
            }
            let full = rpg.deaths.iter().any(|(slot, clock)| {
                let who = match slot.checked_sub(1) {
                    None => Who::Avatar,
                    Some(at) => Who::Hero(at),
                };
                clock.expired(now)
                    && self
                        .sheet(player, who)
                        .is_some_and(|s| self.figure_of(player, s.unit).is_none())
            });
            if full {
                fallen.push(player.clone());
            }
        }
        for player in fallen {
            if let Some(rpg) = self.rpg.get_mut(&player) {
                rpg.fallen = true;
            }
            self.script_flags_mut().set_player_out(&player);
        }
    }
}

/// Start the Resurrect spell's effect.
pub(crate) fn start(world: &mut World, target: CastTarget) {
    if let CastTarget::Figure(corpse) = target {
        world.resurrect(corpse);
    }
}

crate::codec::codec_struct!(DeathClock {
    stamp,
    previous,
    revived
});

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_first_death_counts_from_now() {
        let mut clock = DeathClock::default();
        clock.die(5000);
        assert_eq!(clock.stamp, 5000);
        assert_eq!(clock.ends(), Some(6800));
        assert!(!clock.expired(6800));
        assert!(clock.expired(6801));
    }

    #[test]
    fn time_spent_dead_is_owed_until_it_is_lived_off() {
        let mut clock = DeathClock::default();
        clock.die(5000);
        assert!(clock.spawned(6000), "1000 ticks dead: a revival");
        // 400 ticks lived: 600 of the 1000 are still owed.
        clock.die(6400);
        assert_eq!(clock.stamp, 5800);
        // Lived longer than the death lasted: nothing is owed.
        clock.spawned(6500);
        clock.die(9000);
        assert_eq!(clock.stamp, 9000);
    }

    #[test]
    fn a_debt_of_the_whole_window_is_forgiven() {
        let mut clock = DeathClock {
            stamp: 0,
            previous: 1000,
            revived: 2800,
        };
        clock.die(2800);
        assert_eq!(clock.stamp, 2800, "1800 is outside 1..1800");
        let mut clock = DeathClock {
            stamp: 0,
            previous: 1000,
            revived: 2799,
        };
        clock.die(2799);
        assert_eq!(clock.stamp, 1000);
    }

    #[test]
    fn leaving_the_roster_drops_the_death() {
        let mut clock = DeathClock::default();
        clock.die(10);
        clock.clear();
        assert_eq!((clock.stamp, clock.previous), (0, 10));
        assert!(!clock.expired(u64::MAX));
    }
}
