// SPDX-License-Identifier: GPL-3.0-or-later
//! The player's avatar sheet and hero roster (`SF2-HEROES-A-HEROADD`, `-A-PARTY`, `-A-STATS`).
//!
//! The roster is the player's data, apart from the figures: `PlayerHeroAdd` makes an entry and no
//! figure, `SpawnHero` builds the figure of an entry, `PlayerHeroRemove` drops both
//! (`src: 0x00863C10`, `0x00863700`, `0x00863C70 [decomp]`). A hero is named by the template
//! string of its record, compared without regard to case (`src: 0x007C8CB0`, `0x0048CA90`), and
//! its figure is tagged with the player's name before it (`[trace 2026-12-02-s1]`
//! `pl_HumanHeroBor`).

use std::collections::{BTreeMap, BTreeSet};

use sf2_data::tables::Hero;
use sf2_data::LayerStack;

use crate::equipment::{stat_block, Equipment, ItemRow, Pools, StatBlock};
use crate::inventory::item_type;
use crate::resurrect::DeathClock;
use crate::skills::{self, SkillRefusal};
use crate::spellmem::SpellStores;
use crate::world::{EntityClass, EntityId, Spawn, UnitRef, World};
use crate::xp::HERO_CATEGORY;

/// The chunk of the hero records.
pub const HERO_CHUNK: u16 = 9049;

/// The party positions of heroes: at most five (`src: 0x007CCAA0 [decomp]`).
pub const PARTY_SLOTS: std::ops::Range<u8> = 0..5;

/// The positions of the heroes whose record is marked as a companion (`Nightsong`, `Kor`, `Ur`;
/// `src: 0x007CCAA0`, `0x0071E1C0 [decomp]`, `[data 9049]`).
pub const COMPANION_SLOTS: std::ops::Range<u8> = 5..7;

/// The pools of an avatar or hero: what they are computed from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Sheet {
    /// The unit record (table 9028 or 9049).
    pub unit: UnitRef,
    /// The record's own health, mana and armour, without any level factor.
    pub record: Pools,
    /// The learned skill nodes.
    pub learned: BTreeSet<u32>,
    /// What is worn.
    pub equipment: Equipment,
    /// The spell book and the spell bar.
    pub spells: SpellStores,
    /// The armour last written into the figure, so that a change keeps what buffs added.
    pub(crate) applied_armour: u32,
}

impl Sheet {
    /// A sheet with nothing learned or worn.
    #[must_use]
    pub fn new(unit: UnitRef, record: Pools) -> Self {
        Self {
            unit,
            record,
            learned: BTreeSet::new(),
            equipment: Equipment::default(),
            spells: SpellStores::default(),
            applied_armour: 0,
        }
    }
}

/// One hero of a roster.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeroEntry {
    /// Pools, skills and equipment.
    pub sheet: Sheet,
    /// The record's template name (`HeroBor`).
    pub template: String,
    /// The level.
    pub level: u16,
    /// Skill points free.
    pub skill_points: u32,
    /// The nodes the hero learns by itself, in the record's order.
    pub auto_skills: Vec<u32>,
}

/// One player's avatar sheet and roster.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PlayerRpg {
    /// The avatar.
    pub avatar: Option<Sheet>,
    /// Party position -> hero.
    pub heroes: BTreeMap<u8, HeroEntry>,
    /// The death clocks: slot 0 the avatar, a hero's party position plus one
    /// (`SF2-HEROES-C-CLOCK`).
    pub deaths: BTreeMap<u8, DeathClock>,
    /// A skull of this player filled.
    pub fallen: bool,
}

impl PlayerRpg {
    /// The position of the hero of this template name.
    #[must_use]
    pub fn position_of(&self, template: &str) -> Option<u8> {
        self.heroes
            .iter()
            .find(|(_, hero)| hero.template.eq_ignore_ascii_case(template))
            .map(|(at, _)| *at)
    }

    /// Is the hero of this record in the roster?
    #[must_use]
    pub fn has_record(&self, record: u32) -> bool {
        self.heroes.values().any(|h| h.sheet.unit.id == record)
    }
}

/// Whose sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Who {
    /// The avatar.
    Avatar,
    /// The hero at this party position.
    Hero(u8),
}

/// Why a hero was not added or spawned.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HeroRefusal {
    /// The map has no such player.
    NoPlayer,
    /// The stack holds no such hero record.
    NoRecord,
    /// The hero is in the roster already.
    Present,
    /// No free position.
    Full,
    /// The roster holds no hero of this name.
    NotInRoster,
    /// The hero's figure is in the world.
    Spawned,
}

/// Why an item was not equipped from the store.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EquipRefusal {
    /// The player has no such sheet (avatar or party position).
    NoSheet,
    /// The stack holds no chunk-9001 row for the item.
    UnknownItem,
    /// The item's class byte names no equipment slot.
    NoSlot,
    /// The player's item store does not hold the item.
    NotHeld,
}

impl World {
    /// The avatar sheet and roster of a player.
    #[must_use]
    pub fn player_rpg(&self, player: &str) -> Option<&PlayerRpg> {
        self.rpg.get(player)
    }

    /// The living figure of a hero or avatar sheet of `player`.
    #[must_use]
    pub fn figure_of(&self, player: &str, unit: UnitRef) -> Option<EntityId> {
        self.entities()
            .iter()
            .find(|e| {
                e.alive
                    && e.class == EntityClass::Figure
                    && e.owner.as_deref() == Some(player)
                    && e.unit == Some(unit)
            })
            .map(|e| e.id)
    }

    /// `PlayerHeroAdd`: the entry of hero record `record` in the first free position, no figure.
    /// The level is `(avatar level x 4 + 3) / 5`, the free points that level plus the record's own
    /// byte, which the hero then spends on its automatic skills; the equipment is the record's
    /// (`src: 0x00863C10`, `0x007CCAA0 [decomp]`).
    ///
    /// # Errors
    ///
    /// [`HeroRefusal`]; nothing changes.
    pub fn add_hero(
        &mut self,
        stack: &LayerStack,
        player: &str,
        record: u32,
    ) -> Result<u8, HeroRefusal> {
        self.add_hero_at(stack, player, record, None)
    }

    /// [`World::add_hero`] at a position the player template names (`src: 0x007CD090`).
    pub(crate) fn add_hero_at(
        &mut self,
        stack: &LayerStack,
        player: &str,
        record: u32,
        position: Option<u8>,
    ) -> Result<u8, HeroRefusal> {
        if !self.has_player(player) {
            return Err(HeroRefusal::NoPlayer);
        }
        let resolved = stack.get(HERO_CHUNK, record).ok_or(HeroRefusal::NoRecord)?;
        let hero = Hero::of(resolved.record).ok_or(HeroRefusal::NoRecord)?;
        let share = sf2_data::UnitBase::of(resolved.record).ok_or(HeroRefusal::NoRecord)?;
        let roster = self.rpg.get(player);
        if roster.is_some_and(|r| r.has_record(record)) {
            return Err(HeroRefusal::Present);
        }
        // `+0x04` of the hero's own part: non-zero for the companions.
        let companion = hero.companion_mark().unwrap_or(0) != 0;
        let taken = |at: &u8| roster.is_some_and(|r| r.heroes.contains_key(at));
        let position = match position {
            Some(at) => (!taken(&at)).then_some(at),
            None if companion => COMPANION_SLOTS.into_iter().find(|at| !taken(at)),
            None => PARTY_SLOTS.into_iter().find(|at| !taken(at)),
        }
        .ok_or(HeroRefusal::Full)?;

        let avatar_level = self.avatar_xp(player).map_or(1, |a| a.level);
        let level = crate::xp::hero_level_for(avatar_level);
        // `+0x03` of the hero's own part: the points the record adds.
        let mut points = u32::from(level) + u32::from(hero.starting_skill_points().unwrap_or(0));
        // The record's `(order, skill, automatic)` rows (`src: 0x007CB8F0`).
        let order: BTreeMap<u32, (u32, u32)> = hero
            .skill_rows()
            .into_iter()
            .map(|row| (row.order, (row.skill, row.automatic)))
            .collect();
        let auto_skills: Vec<u32> = order
            .values()
            .filter(|(_, auto)| *auto != 0)
            .map(|(skill, _)| *skill)
            .collect();
        let mut sheet = Sheet::new(
            UnitRef {
                id: record,
                category: HERO_CATEGORY,
            },
            Pools {
                health: u32::from(share.health().unwrap_or(0)),
                mana: u32::from(share.mana().unwrap_or(0)),
                armour: u32::from(share.armor_class().unwrap_or(0)),
            },
        );
        for skill in skills::auto_learn(&self.skills, &auto_skills, &mut sheet.learned, &mut points)
        {
            sheet.spells.apply_skill(self.skills.spells_of(skill));
        }
        sheet.equipment = Equipment::starting(&hero.starting_equipment());
        let entry = HeroEntry {
            sheet,
            template: hero.template().unwrap_or_default().to_owned(),
            level,
            skill_points: points,
            auto_skills,
        };
        self.rpg
            .entry(player.to_owned())
            .or_default()
            .heroes
            .insert(position, entry);
        Ok(position)
    }

    /// `SpawnHero(player, name, x, y, ..)`: the figure of a hero already in the roster, tagged
    /// `<player><template>` (`src: 0x00863700`, `0x007E3000 [decomp]`). The engine looks for a free
    /// spot near the point; the port puts the figure on the point (**stand-in**). A corpse the
    /// hero left is removed, and spawning a dead hero revives it (`SF2-HEROES-C-SPAWN`).
    ///
    /// # Errors
    ///
    /// [`HeroRefusal`]; nothing is created.
    pub fn spawn_hero(
        &mut self,
        stack: &LayerStack,
        player: &str,
        name: &str,
        at: [f32; 2],
    ) -> Result<EntityId, HeroRefusal> {
        let roster = self.rpg.get(player).ok_or(HeroRefusal::NotInRoster)?;
        let position = roster.position_of(name).ok_or(HeroRefusal::NotInRoster)?;
        let hero = roster
            .heroes
            .get(&position)
            .ok_or(HeroRefusal::NotInRoster)?;
        let (unit, level) = (hero.sheet.unit, hero.level);
        let tag = format!("{player}{}", hero.template);
        if self.figure_of(player, unit).is_some() {
            return Err(HeroRefusal::Spawned);
        }
        if stack.get(HERO_CHUNK, unit.id).is_some() {
            self.release_corpses_of(player, unit);
        }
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
        self.apply_sheet(player, Who::Hero(position), true);
        self.party_spawned(player, Who::Hero(position), id);
        Ok(id)
    }

    /// `PlayerHeroRemove`: the living figure leaves the world and the entry the roster; the
    /// player's running death of that slot is dropped, a corpse stays to rot
    /// (`src: 0x00863C70 [decomp]`). `false` when no hero has that name.
    pub fn remove_hero(&mut self, player: &str, name: &str) -> bool {
        let Some(position) = self.rpg.get(player).and_then(|r| r.position_of(name)) else {
            return false;
        };
        let Some(entry) = self
            .rpg
            .get_mut(player)
            .and_then(|r| r.heroes.remove(&position))
        else {
            return false;
        };
        if let Some(id) = self.figure_of(player, entry.sheet.unit) {
            self.order_stop(id);
            self.remove_entity(id);
        }
        if let Some(clock) = self
            .rpg
            .get_mut(player)
            .and_then(|r| r.deaths.get_mut(&(position + 1)))
        {
            clock.clear();
        }
        true
    }

    /// The sheet of an avatar or hero.
    #[must_use]
    pub fn sheet(&self, player: &str, who: Who) -> Option<&Sheet> {
        let rpg = self.rpg.get(player)?;
        match who {
            Who::Avatar => rpg.avatar.as_ref(),
            Who::Hero(at) => rpg.heroes.get(&at).map(|h| &h.sheet),
        }
    }

    pub(crate) fn sheet_mut(&mut self, player: &str, who: Who) -> Option<&mut Sheet> {
        let rpg = self.rpg.get_mut(player)?;
        match who {
            Who::Avatar => rpg.avatar.as_mut(),
            Who::Hero(at) => rpg.heroes.get_mut(&at).map(|h| &mut h.sheet),
        }
    }

    /// The chunk-9001 row of an equipment item: its class byte and the three pool values
    /// (`SF2-DB-FIELD-9001`). `None` for an id the stack does not hold.
    #[must_use]
    pub fn item(&self, id: u32) -> Option<ItemRow> {
        self.items.get(id)
    }

    /// The pool block of a sheet.
    #[must_use]
    pub fn stat_block(&self, player: &str, who: Who) -> Option<StatBlock> {
        let sheet = self.sheet(player, who)?;
        Some(stat_block(
            sheet.record,
            &self.skills,
            &sheet.learned,
            &self.items,
            &sheet.equipment,
        ))
    }

    /// Skill points free.
    #[must_use]
    pub fn skill_points(&self, player: &str, who: Who) -> Option<u32> {
        match who {
            Who::Avatar => self.avatar_xp(player).map(|a| a.skill_points),
            Who::Hero(at) => self
                .rpg
                .get(player)?
                .heroes
                .get(&at)
                .map(|h| h.skill_points),
        }
    }

    /// Learn a skill node for one point; the figure's pools follow.
    ///
    /// # Errors
    ///
    /// [`SkillRefusal`]; nothing changes.
    pub fn learn_skill(&mut self, player: &str, who: Who, skill: u32) -> Result<(), SkillRefusal> {
        let mut points = self
            .skill_points(player, who)
            .ok_or(SkillRefusal::Unknown)?;
        let mut learned = self
            .sheet(player, who)
            .ok_or(SkillRefusal::Unknown)?
            .learned
            .clone();
        skills::learn(&self.skills, &mut learned, &mut points, skill)?;
        let mut new = vec![skill];
        match who {
            Who::Avatar => {
                if let Some(avatar) = self.xp.get_mut(player) {
                    avatar.skill_points = points;
                }
            }
            Who::Hero(at) => {
                if let Some(hero) = self.rpg.get_mut(player).and_then(|r| r.heroes.get_mut(&at)) {
                    // A learn call of a hero re-enters the automatic walk.
                    new.extend(skills::auto_learn(
                        &self.skills,
                        &hero.auto_skills,
                        &mut learned,
                        &mut points,
                    ));
                    hero.skill_points = points;
                }
            }
        }
        let rows: Vec<_> = new
            .iter()
            .flat_map(|id| self.skills.spells_of(*id).iter().copied())
            .collect();
        let mut left = Vec::new();
        if let Some(sheet) = self.sheet_mut(player, who) {
            sheet.learned = learned;
            left = sheet.spells.apply_skill(&rows);
        }
        self.apply_sheet(player, who, false);
        self.sync_spells(player, who, false, &left);
        Ok(())
    }

    /// Wear `item` (a chunk-9001 id) in `slot`; gives back what was there. The figure's pools
    /// follow. This is the slot setter of the record's own starting equipment and of a recipe: it
    /// neither reads nor writes the player's item store. The player-facing path is
    /// [`World::equip_item`], which takes the item out of the store.
    pub fn equip(&mut self, player: &str, who: Who, slot: u8, item: u32) -> Option<u32> {
        let before = self.sheet_mut(player, who)?.equipment.put(slot, item);
        self.apply_sheet(player, who, false);
        before
    }

    /// Take off what is in `slot` without touching the store; the raw pair of [`World::equip`].
    pub fn unequip(&mut self, player: &str, who: Who, slot: u8) -> Option<u32> {
        let before = self.sheet_mut(player, who)?.equipment.take(slot);
        self.apply_sheet(player, who, false);
        before
    }

    /// Equip the equipment item `item` the player's item store holds: the item's class byte names
    /// its slot (`SF2-DB-ITEM`), one is taken out of the store, whatever it displaces goes back
    /// into the store, and the pools are recomputed (`SF2-HEROES-A-EQUIP`, `-A-STATS`). The
    /// engine's inventory panel performs this move; the store link is the port's rule from the
    /// backlog item "store and worn equipment are not linked".
    ///
    /// # Errors
    ///
    /// [`EquipRefusal`]; nothing changes.
    pub fn equip_item(&mut self, player: &str, who: Who, item: u32) -> Result<u8, EquipRefusal> {
        let row = self.items.get(item).ok_or(EquipRefusal::UnknownItem)?;
        let sheet = self.sheet(player, who).ok_or(EquipRefusal::NoSheet)?;
        let slot = sheet.equipment.slot_for(&row).ok_or(EquipRefusal::NoSlot)?;
        if self.inventory_mut().take_item(
            player,
            item_type::EQUIPMENT,
            i32::try_from(item).unwrap_or(0),
            1,
        ) == 0
        {
            return Err(EquipRefusal::NotHeld);
        }
        let displaced = self
            .sheet_mut(player, who)
            .ok_or(EquipRefusal::NoSheet)?
            .equipment
            .put(slot, item);
        if let Some(old) = displaced {
            self.inventory_mut().give_item(
                player,
                item_type::EQUIPMENT,
                i32::try_from(old).unwrap_or(0),
                1,
            );
        }
        self.apply_sheet(player, who, false);
        Ok(slot)
    }

    /// Take off what is in `slot` and put the item back into the player's item store; the pools
    /// follow. `None` when the sheet or the slot does not exist.
    pub fn unequip_item(&mut self, player: &str, who: Who, slot: u8) -> Option<u32> {
        let item = self.sheet_mut(player, who)?.equipment.take(slot)?;
        self.inventory_mut().give_item(
            player,
            item_type::EQUIPMENT,
            i32::try_from(item).unwrap_or(0),
            1,
        );
        self.apply_sheet(player, who, false);
        Some(item)
    }

    /// Write a sheet's block into its figure (`src: 0x00854550 [decomp]`: base and equip of the
    /// three pools). A `fresh` figure starts full; otherwise every pool keeps its fill ratio
    /// (`src: 0x00854CD0`) and armour keeps what buffs added. When the original recomputes after a
    /// learned skill was not traced: the port does at once (**stand-in**).
    pub(crate) fn apply_sheet(&mut self, player: &str, who: Who, fresh: bool) {
        let Some(block) = self.stat_block(player, who) else {
            return;
        };
        let Some(sheet) = self.sheet(player, who) else {
            return;
        };
        let (unit, old_armour) = (sheet.unit, sheet.applied_armour);
        let Some(id) = self.figure_of(player, unit) else {
            return;
        };
        let new_armour = block.base.armour.saturating_add(block.equip.armour);
        if let Some(stats) = self.entity_mut(id).and_then(|e| e.stats.as_mut()) {
            let ratio = |current: f32, old: f32, new: f32| {
                if fresh || old <= 0.0 {
                    new
                } else {
                    (current / old * new).min(new)
                }
            };
            let (old_health, old_mana) = (stats.max_health(), stats.max_mana());
            stats.health_aspect.base = block.base.health as f32;
            stats.health_aspect.bonus = block.equip.health as f32;
            stats.mana_aspect.base = block.base.mana as f32;
            stats.mana_aspect.bonus = block.equip.mana as f32;
            stats.health = ratio(stats.health, old_health, stats.max_health());
            stats.mana = ratio(stats.mana, old_mana, stats.max_mana());
            if fresh {
                stats.armour = new_armour as f32;
            } else {
                stats.armour += new_armour as f32 - old_armour as f32;
            }
        }
        if let Some(sheet) = self.sheet_mut(player, who) {
            sheet.applied_armour = new_armour;
        }
        if fresh {
            self.sync_spells(player, who, true, &[]);
        }
    }

    /// A level-up of the avatar raises every hero of the roster below `target`: the level, one
    /// point, the automatic skills (`src: 0x007CBA20 [decomp]`). Returns the positions raised.
    pub(crate) fn raise_roster(&mut self, player: &str, target: u16) -> Vec<u8> {
        let Some(rpg) = self.rpg.get_mut(player) else {
            return Vec::new();
        };
        let mut raised = Vec::new();
        let mut revoked = Vec::new();
        for (at, hero) in &mut rpg.heroes {
            if hero.level >= target {
                continue;
            }
            hero.level = target;
            hero.skill_points = hero.skill_points.saturating_add(1);
            let new = skills::auto_learn(
                &self.skills,
                &hero.auto_skills,
                &mut hero.sheet.learned,
                &mut hero.skill_points,
            );
            let mut left = Vec::new();
            for skill in new {
                left.extend(hero.sheet.spells.apply_skill(self.skills.spells_of(skill)));
            }
            revoked.push((*at, left));
            raised.push(*at);
        }
        for at in &raised {
            let Some(unit) = self.sheet(player, Who::Hero(*at)).map(|s| s.unit) else {
                continue;
            };
            if let Some(id) = self.figure_of(player, unit) {
                if let Some(entity) = self.entity_mut(id) {
                    entity.level = target;
                    if let Some(stats) = entity.stats.as_mut() {
                        stats.level = target;
                    }
                }
            }
            self.apply_sheet(player, Who::Hero(*at), false);
        }
        for (at, left) in revoked {
            self.sync_spells(player, Who::Hero(at), false, &left);
        }
        raised
    }
}

crate::codec::codec_struct!(Sheet {
    unit,
    record,
    learned,
    equipment,
    spells,
    applied_armour,
});
crate::codec::codec_struct!(HeroEntry {
    sheet,
    template,
    level,
    skill_points,
    auto_skills,
});
crate::codec::codec_struct!(PlayerRpg {
    avatar,
    heroes,
    deaths,
    fallen,
});
