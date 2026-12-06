// SPDX-License-Identifier: GPL-3.0-or-later
//! The Hero Hall's revival: a hall of the player sells a dead avatar or hero back for lenya
//! (`SF2-HEROES-C-HALL`).
//!
//! The player-facing path is the action button `CGUIActionAvatHeroResurrect` (`src: 0x006E48C0`
//! [decomp]): it tests the hall (`src: 0x006E4E20`, `0x00809F50`, `0x0080A020` [decomp]) and posts
//! the player command `0xFC1` for the avatar (`src: 0x007A55F0` [decomp]) or `0xFA8` for a hero
//! (`src: 0x007A5680` [decomp]); the handler re-tests and spawns the member at the hall
//! (`src: 0x0080A3B0`, `0x0080A4A0` [decomp]). The computer player uses the same pair.
//!
//! What is the original's:
//! - the five hall building ids 122, 140, 156, 185, 196 and the built flag (`+0xC4` bit 0);
//! - the price: 500 of goods kind 5 (lenya) for the avatar, 250 for a hero;
//! - the avatar's window: in a single player game the hall refuses once `now > stamp + 1800`,
//!   where `stamp` is the avatar's death clock; the other game modes ignore it;
//! - the hero's gate: the roster entry exists and its figure is not in the world;
//! - the pools of the revived figure: the death was running, so a tenth of the health and no mana
//!   (`SF2-HEROES-C-SPAWN`).
//!
//! OpenForce's own, stated where used: the figure is put on the hall's position (the original
//! searches a free spot within 10 of a point the hall's record names); the figure's job
//! registration (attack entry, radius) is copied from its corpse, so a member whose corpse has
//! already rotted cannot be rebuilt yet (the original reads the player's record instead); the
//! `+0xC4` flag is read as "the building is finished" (the port's
//! [`World::building_complete`], `SF2-WORLD-ECONOMY`).

use crate::codec::{Codec, CodecError, Reader, Writer};
use crate::goods::LENYA;
use crate::heroes::Who;
use crate::stats::{FigureClass, FigureStats};
use crate::world::{Entity, EntityClass, EntityId, World, AVATAR_SUFFIX};

/// The building ids the engine's two hall tests accept (`src: 0x00809F50`, `0x0080A020`
/// [decomp]: `0x7A` 122, `0x8C` 140, `0x9C` 156, `0xB9` 185, `0xC4` 196; `[data 9008]`).
pub const HALL_BUILDINGS: [u32; 5] = [122, 140, 156, 185, 196];

/// The save encoding of the member a [`crate::Command::HallRevive`] names: 0 the avatar, 1 the
/// hero at a party position (`SF2-SAVE-CODEC`).
impl Codec for Who {
    fn put(&self, w: &mut Writer) {
        match self {
            Who::Avatar => w.put(&0u8),
            Who::Hero(at) => {
                w.put(&1u8);
                w.put(at);
            }
        }
    }

    fn get(r: &mut Reader<'_>) -> Result<Self, CodecError> {
        Ok(match r.get::<u8>()? {
            0 => Who::Avatar,
            1 => Who::Hero(r.get()?),
            _ => return Err(CodecError::Invalid("a party member")),
        })
    }
}

/// The lenya an avatar's revival costs (`src: 0x00809F50`, `0x0080A3B0` [decomp]).
pub const AVATAR_REVIVE_GOODS: i64 = 500;

/// The lenya a hero's revival costs (`src: 0x0080A020`, `0x0080A4A0` [decomp]).
pub const HERO_REVIVE_GOODS: i64 = 250;

/// The goods kind the halls charge: 5 is lenya (`src: 0x00666520 [decomp]`, `SF2-RTS-GOODS`;
/// the resource word is the script enum's `kiResourceLenya`).
pub const REVIVE_GOODS: i32 = LENYA as i32;

/// Why a Hero Hall does not revive a member.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HallRefusal {
    /// The entity is not a living building of a hall id.
    NotHall,
    /// The hall is still under construction (`+0xC4` bit 0 clear).
    NotBuilt,
    /// The hall's team belongs to no player.
    NoOwner,
    /// The player's roster holds no such member.
    NotInRoster,
    /// The member's figure is still in the world.
    StillAlive,
    /// The avatar has no running death (the engine tests its stamp for 0).
    NoDeath,
    /// A single player game's avatar stayed dead past the 1800-tick window.
    WindowOver,
    /// The corpse is gone, so the port cannot rebuild the job registration yet.
    CorpseGone,
    /// The player has less lenya than the price.
    NoGoods {
        /// The price.
        cost: i64,
        /// What the player holds.
        have: i64,
    },
    /// The world's entity table cannot hold another figure.
    NoRoom,
}

impl World {
    /// The player a hall belongs to, after checking that the entity is a finished hall.
    fn hall_owner(&self, hall: EntityId) -> Result<String, HallRefusal> {
        let entity = self
            .entity(hall)
            .filter(|e| e.alive && e.class == EntityClass::Building)
            .ok_or(HallRefusal::NotHall)?;
        if !HALL_BUILDINGS.contains(&entity.kind) {
            return Err(HallRefusal::NotHall);
        }
        if !self.building_complete(hall) {
            return Err(HallRefusal::NotBuilt);
        }
        entity.owner.clone().ok_or(HallRefusal::NoOwner)
    }

    /// The lenya a revival of `who` costs.
    #[must_use]
    pub fn hall_revive_cost(who: Who) -> i64 {
        match who {
            Who::Avatar => AVATAR_REVIVE_GOODS,
            Who::Hero(_) => HERO_REVIVE_GOODS,
        }
    }

    /// The halls of `player` that are finished, in id order.
    #[must_use]
    pub fn hero_halls(&self, player: &str) -> Vec<EntityId> {
        self.entities()
            .iter()
            .filter(|e| {
                e.alive
                    && e.class == EntityClass::Building
                    && e.owner.as_deref() == Some(player)
                    && HALL_BUILDINGS.contains(&e.kind)
                    && self.building_complete(e.id)
            })
            .map(|e| e.id)
            .collect()
    }

    /// The test behind a hall's revival button for one member (`src: 0x00809F50` for the avatar,
    /// `0x0080A020` for a hero [decomp]). The hero branch has no window; the avatar's is the
    /// single player skull window.
    ///
    /// # Errors
    ///
    /// The reason the button is not offered.
    pub fn hall_revive_possible(&self, hall: EntityId, who: Who) -> Result<(), HallRefusal> {
        let player = self.hall_owner(hall)?;
        let sheet = self.sheet(&player, who).ok_or(HallRefusal::NotInRoster)?;
        if self.figure_of(&player, sheet.unit).is_some() {
            return Err(HallRefusal::StillAlive);
        }
        if who == Who::Avatar {
            let clock = self
                .death_clock(&player, who)
                .filter(|clock| clock.stamp != 0)
                .ok_or(HallRefusal::NoDeath)?;
            if self.single_player() && clock.expired(self.tick()) {
                return Err(HallRefusal::WindowOver);
            }
        }
        if self.corpse_of(&player, who).is_none() {
            return Err(HallRefusal::CorpseGone);
        }
        let cost = Self::hall_revive_cost(who);
        let have = self.inventory().good(&player, REVIVE_GOODS);
        if have < cost {
            return Err(HallRefusal::NoGoods { cost, have });
        }
        Ok(())
    }

    /// Revive the member at a Hero Hall and take the price in lenya. The corpse leaves the world
    /// and the member's figure is built again at the hall with its sheet; a running death ends and
    /// gives the tenth of a health and no mana the spawn rule states (`SF2-HEROES-C-SPAWN`).
    ///
    /// # Errors
    ///
    /// [`HallRefusal`]; nothing changes.
    pub fn hall_revive(&mut self, hall: EntityId, who: Who) -> Result<EntityId, HallRefusal> {
        self.hall_revive_possible(hall, who)?;
        let player = self.hall_owner(hall)?;
        let at = self
            .entity(hall)
            .map(|e| [e.position[0], e.position[2]])
            .ok_or(HallRefusal::NotHall)?;
        let sheet = self
            .sheet(&player, who)
            .cloned()
            .ok_or(HallRefusal::NotInRoster)?;
        let corpse = self
            .corpse_of(&player, who)
            .ok_or(HallRefusal::CorpseGone)?;
        let level = match who {
            Who::Avatar => self.avatar_xp(&player).map_or(1, |a| a.level),
            Who::Hero(at) => self
                .player_rpg(&player)
                .and_then(|rpg| rpg.heroes.get(&at))
                .map_or(1, |hero| hero.level),
        };
        let tag = match who {
            Who::Avatar => format!("{player}{AVATAR_SUFFIX}"),
            Who::Hero(at) => {
                let template = self
                    .player_rpg(&player)
                    .and_then(|rpg| rpg.heroes.get(&at))
                    .map(|hero| hero.template.clone())
                    .ok_or(HallRefusal::NotInRoster)?;
                format!("{player}{template}")
            }
        };
        let cost = Self::hall_revive_cost(who);
        self.inventory_mut().transfer_good(
            &player,
            REVIVE_GOODS,
            -i32::try_from(cost).unwrap_or(i32::MAX),
        );
        self.release_corpses_of(&player, sheet.unit);
        let id = EntityId(u32::try_from(self.entities.len()).map_err(|_| HallRefusal::NoRoom)?);
        let ground = self
            .terrain()
            .and_then(|terrain| terrain.height_at(at[0], at[1]));
        let stats = FigureStats::from_values(
            u16::try_from(sheet.record.health).unwrap_or(u16::MAX),
            u16::try_from(sheet.record.mana).unwrap_or(u16::MAX),
            u16::try_from(sheet.record.armour).unwrap_or(u16::MAX),
            level,
            FigureClass::of_category(sheet.unit.category),
        );
        let team = self.player_team(&player);
        self.entities.push(Entity {
            id,
            class: EntityClass::Figure,
            kind: sheet.unit.id,
            position: [at[0], ground.unwrap_or(0.0), at[1]],
            ground,
            offset: 0.0,
            rotation: [0.0; 3],
            tag: None,
            rts: false,
            alive: true,
            owner: Some(player.clone()),
            team,
            unit: Some(sheet.unit),
            level,
            stats: Some(stats),
        });
        self.set_tag(id, Some(tag));
        self.copy_job_registration(corpse, id);
        self.apply_sheet(&player, who, true);
        self.party_spawned(&player, who, id);
        Ok(id)
    }

    /// The dead members of `player` a finished hall of that player would revive now, with the
    /// halls in id order: what a hall's own menu offers.
    #[must_use]
    pub fn hall_revivable(&self, player: &str) -> Vec<(EntityId, Who)> {
        let Some(rpg) = self.player_rpg(player) else {
            return Vec::new();
        };
        let members: Vec<Who> = rpg
            .deaths
            .keys()
            .map(|slot| match slot.checked_sub(1) {
                None => Who::Avatar,
                Some(at) => Who::Hero(at),
            })
            .collect();
        let halls = self.hero_halls(player);
        halls
            .iter()
            .flat_map(|hall| {
                members
                    .iter()
                    .filter(|who| self.hall_revive_possible(*hall, **who).is_ok())
                    .map(|who| (*hall, *who))
            })
            .collect()
    }
}
