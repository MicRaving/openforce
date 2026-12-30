// SPDX-License-Identifier: GPL-3.0-or-later
//! Experience and level-up (FIG-STAT-T6).
//!
//! A kill pays experience to the player it is credited to (the same handler that pays the coins,
//! 0x00625CA0): the victim's unit row gives a base amount and a falloff, every member of the
//! credited player's group (the human players with a hero record of the same type word) gets its
//! own kill counter and its own falloff, and in the friendly group (type 1) the base is divided
//! among the members first. The player database then adds it to the member's hero (0x0064F620):
//! when the total reaches the next level's row of the level table the hero gains one level, 5
//! attribute points and 2 ability points.

use std::collections::BTreeMap;
use std::sync::Arc;

use sf_data::Database;

use crate::avatar::HERO_OWNER;
use crate::figure::{Figure, KIND_AVATAR};
use crate::loot::credited_owner;
use crate::stats::AttributeId;
use crate::world::World;

/// The highest level a hero reaches by experience; at it the total is held just below the cap
/// row's requirement.
pub const MAX_LEVEL: u8 = 50;
/// Attribute points a level-up grants: an engine immediate (0x0064F620), in no data table.
pub const STAT_POINTS_PER_LEVEL: u16 = 5;
/// Ability points a level-up grants: an engine immediate (0x0064F620), in no data table.
pub const ABILITY_POINTS_PER_LEVEL: u16 = 2;

/// One unit's experience columns (chunk 2024).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnitXp {
    /// `XP`: the base amount for a kill.
    pub gain: u32,
    /// `XPThreshold`: how many kills of the type it takes to halve the amount; 0 pays nothing.
    pub falloff: u16,
}

/// The base attributes a hero needs to raise an ability to a level (chunk 2062,
/// `skill_point_requirements`; the engine's `AbilityConditions`, loader 0x00649A90). The order is
/// the record's: strength, stamina, agility, dexterity, charisma, intelligence, wisdom.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct AbilityCondition {
    pub strength: u8,
    pub stamina: u8,
    pub agility: u8,
    pub dexterity: u8,
    pub charisma: u8,
    pub intelligence: u8,
    pub wisdom: u8,
}

impl AbilityCondition {
    /// The minimum for `id`, or 0 for an attribute the condition does not ask for.
    pub fn get(&self, id: AttributeId) -> u8 {
        match id {
            AttributeId::Strength => self.strength,
            AttributeId::Stamina => self.stamina,
            AttributeId::Agility => self.agility,
            AttributeId::Dexterity => self.dexterity,
            AttributeId::Charisma => self.charisma,
            AttributeId::Intelligence => self.intelligence,
            AttributeId::Wisdom => self.wisdom,
            _ => 0,
        }
    }
}

/// The tables experience reads: the units' columns and the level table (chunk 2048).
#[derive(Clone, Debug, Default)]
pub struct XpCatalog {
    units: BTreeMap<u16, UnitXp>,
    /// Level -> total experience needed to reach it.
    levels: BTreeMap<u8, u32>,
    /// Level -> `BaseStatMax`, the cap of a trained attribute.
    stat_max: BTreeMap<u8, u8>,
    /// Level -> `AbilityMax`, the cap of an ability rank.
    ability_max: BTreeMap<u8, u8>,
    /// `(ability, level)` -> the base attributes a hero needs (chunk 2062).
    ability_conditions: BTreeMap<(u8, u8), AbilityCondition>,
}

impl XpCatalog {
    /// Read chunks 2024 and 2048.
    pub fn from_database(db: &Database) -> Self {
        let mut c = XpCatalog::default();
        if let Some(t) = db.table(2024) {
            for r in t.iter() {
                let Some(id) = r.u16("UnitID") else { continue };
                c.units.insert(
                    id,
                    UnitXp {
                        gain: r.u32("XP").unwrap_or(0),
                        falloff: r.u16("XPThreshold").unwrap_or(0),
                    },
                );
            }
        }
        if let Some(t) = db.table(2048) {
            for r in t.iter() {
                let Some(level) = r.u8("Level") else { continue };
                c.levels.insert(level, r.u32("XP").unwrap_or(0));
                c.stat_max.insert(level, r.u8("BaseStatMax").unwrap_or(0));
                c.ability_max.insert(level, r.u8("AbilityMax").unwrap_or(0));
            }
        }
        if let Some(t) = db.table(2062) {
            for r in t.iter() {
                let (Some(ability), Some(level)) = (r.u8("Ability"), r.u8("Level")) else {
                    continue;
                };
                c.ability_conditions.insert(
                    (ability, level),
                    AbilityCondition {
                        strength: r.u8("Strength").unwrap_or(0),
                        stamina: r.u8("Stamina").unwrap_or(0),
                        agility: r.u8("Agility").unwrap_or(0),
                        dexterity: r.u8("Dexterity").unwrap_or(0),
                        charisma: r.u8("Charisma").unwrap_or(0),
                        intelligence: r.u8("Intelligence").unwrap_or(0),
                        wisdom: r.u8("Wisdom").unwrap_or(0),
                    },
                );
            }
        }
        c
    }

    pub fn insert_unit(&mut self, unit: u16, xp: UnitXp) {
        self.units.insert(unit, xp);
    }

    pub fn insert_level(&mut self, level: u8, xp: u32) {
        self.levels.insert(level, xp);
    }

    pub fn unit(&self, unit: u16) -> Option<UnitXp> {
        self.units.get(&unit).copied()
    }

    /// Total experience needed to reach `level`.
    pub fn required(&self, level: u8) -> Option<u32> {
        self.levels.get(&level).copied()
    }

    /// `BaseStatMax` of a level (the highest a base attribute may be trained to).
    pub fn stat_max(&self, level: u8) -> u8 {
        self.stat_max.get(&level).copied().unwrap_or(0)
    }

    /// The `BaseStatMax` row of a level, when the table has one (the sheet check asks).
    pub fn stat_max_row(&self, level: u8) -> Option<u8> {
        self.stat_max.get(&level).copied()
    }

    /// `AbilityMax` of a level (the highest rank of an ability).
    pub fn ability_max(&self, level: u8) -> u8 {
        self.ability_max.get(&level).copied().unwrap_or(0)
    }

    /// The `AbilityMax` row of a level, when the table has one (the sheet check asks).
    pub fn ability_max_row(&self, level: u8) -> Option<u8> {
        self.ability_max.get(&level).copied()
    }

    /// Total experience needed to reach `level`, when the table has the row (the sheet
    /// check brackets the hero's total between two rows).
    pub fn xp_at(&self, level: u8) -> Option<u32> {
        self.levels.get(&level).copied()
    }

    /// The engine's level-table lookup (0x0066EF60): `AbilityMax` of the **largest** row level at
    /// or below `level`, 0 when the table has no such row (the dispel's aura-less band).
    pub fn ability_max_at_most(&self, level: u8) -> u8 {
        self.ability_max
            .range(..=level)
            .next_back()
            .map_or(0, |(_, max)| *max)
    }

    /// The base attributes a hero needs to raise `school` to `level` (chunk 2062), when the data
    /// has the row. The engine's lookup returns nothing for an absent row and refuses the raise.
    pub fn ability_condition(&self, school: u8, level: u8) -> Option<AbilityCondition> {
        self.ability_conditions.get(&(school, level)).copied()
    }

    /// Set a condition row (tests, a save with its own data).
    pub fn insert_ability_condition(&mut self, school: u8, level: u8, condition: AbilityCondition) {
        self.ability_conditions.insert((school, level), condition);
    }

    /// Set a level's `AbilityMax` (tests).
    pub fn insert_ability_max(&mut self, level: u8, max: u8) {
        self.ability_max.insert(level, max);
    }

    /// Set a level's `BaseStatMax` (tests).
    pub fn insert_stat_max(&mut self, level: u8, max: u8) {
        self.stat_max.insert(level, max);
    }
}

/// What a kill of a unit is worth to one group member (LOOT-01 handler 0x00625CA0).
///
/// `base`/`falloff` are the victim's columns, `party` the group's member count when the group is
/// group 1 (the friendly co-op group: the base is divided among them, rounded to nearest), else
/// 1, and `kills` the number of kills of that unit type the member has made, this one included.
pub fn kill_xp(base: u32, falloff: u16, party: u32, kills: u32) -> u32 {
    let mut xp = base;
    if party > 1 {
        xp = ((u64::from(xp) * 100 / u64::from(party) + 50) / 100) as u32;
    }
    let falloff = u32::from(falloff);
    // A falloff of 0 is below every kill count: such a unit pays nothing.
    if falloff.saturating_mul(10) < kills {
        return 0;
    }
    let divisor = u64::from((kills.saturating_mul(100).wrapping_sub(100)) / falloff + 100);
    (u64::from(xp) * 10_000 / divisor / 100) as u32
}

/// The share of a level's experience span the death penalty takes (0x00628630: the amount is
/// `(row[level] - row[level - 1]) * 5 / 100`).
pub const RESPAWN_XP_PERCENT: u64 = 5;

/// What the avatar loses when it comes back from the dead (0x00628630, the death command
/// 0x1F94's handler; the manual: "a slight loss of experience ... deducted from the current
/// level"): 5% of the span between the current level's requirement row and the one before it,
/// never taking the total below the current level's own row (the engine clamps in its campaign
/// modes; OpenForce clamps always).
pub fn respawn_xp_penalty(catalog: &XpCatalog, progress: &HeroProgress) -> u32 {
    let Some(row) = catalog.required(progress.level) else {
        return 0;
    };
    let previous = progress
        .level
        .checked_sub(1)
        .and_then(|l| catalog.required(l))
        .unwrap_or(0);
    let penalty = (u64::from(row.saturating_sub(previous)) * RESPAWN_XP_PERCENT / 100)
        .try_into()
        .unwrap_or(u32::MAX);
    if progress.xp.saturating_sub(penalty) < row {
        progress.xp.saturating_sub(row)
    } else {
        penalty
    }
}

/// A hero's progress: the player database's hero block (`+0x04` level, `+0xB9` experience,
/// `+0xBD` ability points, `+0xBF` attribute points).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct HeroProgress {
    pub level: u8,
    pub xp: u32,
    pub stat_points: u16,
    pub ability_points: u16,
}

/// What an award did.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum XpEvent {
    /// Experience was added (`amount` after the falloff and the party share).
    Gained { owner: u16, amount: u32 },
    /// The hero reached `level`.
    LevelUp { owner: u16, level: u8 },
    /// The death penalty took `amount` away (the avatar respawned, 0x00628630).
    Lost { owner: u16, amount: u32 },
}

/// The seven base attributes an ability condition asks about, in the character sheet's order.
pub const ABILITY_ATTRIBUTES: [AttributeId; 7] = [
    AttributeId::Strength,
    AttributeId::Stamina,
    AttributeId::Dexterity,
    AttributeId::Agility,
    AttributeId::Intelligence,
    AttributeId::Wisdom,
    AttributeId::Charisma,
];

/// What raising an ability slot needs, and whether it may be raised now (0x0062FFD0
/// `CanLearnAbility` -> 0x0062FF70 `CheckStatRequirements`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AbilityRaise {
    /// The level the slot would reach (`current + 1`).
    pub target_level: u8,
    /// A specialisation waits for its school to lead: `(the school level it needs, the school's
    /// level)`. `None` for a school slot or when the school is already ahead.
    pub school: Option<(u8, u8)>,
    /// The base attributes still below the ability's condition: `(id, needed, have)`.
    pub missing: Vec<(AttributeId, u16, u16)>,
    /// Whether the data has the school/level row at all (an absent row refuses the raise).
    pub condition_known: bool,
    /// Whether an ability point is free.
    pub points: bool,
    /// Whether the slot already sits at the hero level's `AbilityMax`.
    pub capped: bool,
    /// Whether an unused ability slot is left for a new line. Always true for a raise, which
    /// writes a slot the hero already has; a learn needs one.
    pub slot_free: bool,
    /// Whether the raise is allowed (points, cap, school and attributes all fine).
    pub allowed: bool,
}

impl HeroProgress {
    /// Add experience (0x0064F620): the total grows; when it reaches the next level's
    /// requirement the level rises by one (one level per award) and the points are granted;
    /// at the cap the total is held below the cap row. Returns whether a level was gained.
    pub fn add(&mut self, catalog: &XpCatalog, amount: u32) -> bool {
        let Some(next) = self.level.checked_add(1).and_then(|l| catalog.required(l)) else {
            return false;
        };
        self.xp = self.xp.saturating_add(amount);
        if self.xp < next {
            return false;
        }
        if self.level < MAX_LEVEL {
            self.level += 1;
            self.ability_points = self.ability_points.saturating_add(ABILITY_POINTS_PER_LEVEL);
            self.stat_points = self.stat_points.saturating_add(STAT_POINTS_PER_LEVEL);
            true
        } else {
            self.xp = next.saturating_sub(1);
            false
        }
    }

    /// Progress through the current level as a fraction `(done, span)` for the experience bar:
    /// the total above this level's requirement over the distance to the next level's.
    pub fn bar(&self, catalog: &XpCatalog) -> (u32, u32) {
        let from = catalog.required(self.level).unwrap_or(0);
        let to = self
            .level
            .checked_add(1)
            .and_then(|l| catalog.required(l))
            .unwrap_or(from);
        (self.xp.saturating_sub(from), to.saturating_sub(from).max(1))
    }
}

/// A hero sheet as the ability level-limit check reads it (0x006249A0, FIG-STAT-11): the
/// player-database hero record's fields (`GdAvatarInternal`): level at +4, the seven base
/// attributes at +0x65, the four resistances at +0x73, walk/fight/cast speed at +0x7B, the ten
/// ability slots at +0x81, the experience total at +0xB9, the unspent ability/stat points at
/// +0xBD/+0xBF and the avatar-type word at +0xD2.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HeroSheet<'a> {
    pub level: u8,
    pub xp: u32,
    pub ability_points: u16,
    pub stat_points: u16,
    /// The seven base attributes in record order (agility, charisma, dexterity, intelligence,
    /// stamina, strength, wisdom); the check reads only their cap and their sum.
    pub attributes: [u16; 7],
    /// The four resistance bases (fire, ice, black, mind).
    pub resistances: [i16; 4],
    /// Walk, fight and cast speed bases (percent).
    pub speeds: [i16; 3],
    /// The ten ability slots `{school, specialisation, level}`.
    pub slots: &'a [[u8; 3]],
    /// The record's avatar-type word (+0xD2); type 5 is exempt from the speed mask.
    pub avatar_type: i16,
}

/// The whole-sheet check behind the new-ability message (0x006249A0
/// `Eng_figure_Hero_CheckAbilityLevelLimit`, FIG-STAT-11): a sheet is inside its level's
/// budget only when the experience total sits between this level's and the next level's XP
/// rows (chunk 2048 through the catalog's +0x220 getter), no slot level passes the level's
/// `AbilityMax` (+0x218), the slot levels plus the unspent ability points fit `level * 2 + 2`,
/// the seven attributes reach at most `BaseStatMax` (+0x21C; a missing row asks nothing) and
/// with the unspent stat points fit `(level + 40) * 5`, the four resistances stand at their
/// creation 30, and - unless the avatar type is 5 - the three speeds stand at their creation
/// 100. A level above 50 never passes.
pub fn check_ability_level_limit(catalog: &XpCatalog, sheet: &HeroSheet) -> bool {
    let level = sheet.level;
    if level > 50 {
        return false;
    }
    let (Some(lo), Some(hi)) = (catalog.xp_at(level), catalog.xp_at(level + 1)) else {
        return false;
    };
    if sheet.xp < lo || sheet.xp > hi {
        return false;
    }
    let Some(cap) = catalog.ability_max_row(level) else {
        return false;
    };
    let mut slot_sum: u16 = 0;
    for slot in sheet.slots.iter().take(10) {
        if slot[0] != 0xFF {
            if slot[2] > cap {
                return false;
            }
            slot_sum = slot_sum.wrapping_add(u16::from(slot[2]));
        }
    }
    if sheet.ability_points.wrapping_add(slot_sum) > u16::from(level) * 2 + 2 {
        return false;
    }
    if let Some(attr_cap) = catalog.stat_max_row(level) {
        if sheet.attributes.iter().any(|a| *a > u16::from(attr_cap)) {
            return false;
        }
    }
    let attr_sum = sheet
        .attributes
        .iter()
        .fold(sheet.stat_points, |acc, a| acc.wrapping_add(*a));
    if attr_sum > (u16::from(level) + 40) * 5 {
        return false;
    }
    if sheet.resistances.iter().any(|r| *r != 30) {
        return false;
    }
    if sheet.avatar_type != 5 && sheet.speeds.iter().any(|s| *s != 100) {
        return false;
    }
    true
}

/// The experience side of a world.
#[derive(Clone, Debug, Default)]
pub struct XpState {
    /// The tables; without them nothing is awarded.
    pub catalog: Option<Arc<XpCatalog>>,
    heroes: BTreeMap<u16, HeroProgress>,
    /// Kills of each unit type per player (the database's counter behind the falloff, saved in
    /// the player-DB chunk 0x07FD).
    kills: BTreeMap<(u16, u16), u32>,
    /// A hero's ability slots `{school, specialisation, level}` (`FF FF FF` empty).
    abilities: BTreeMap<u16, Vec<[u8; 3]>>,
    events: Vec<XpEvent>,
}

impl crate::sync::SyncHash for XpState {
    fn sync_hash(&self, h: &mut crate::sync::SyncHasher) {
        let XpState {
            // The experience tables of the install.
            catalog: _catalog,
            heroes,
            kills,
            abilities,
            // Output buffer (Subsystem::Outputs).
            events: _events,
        } = self;
        h.debug(heroes);
        h.debug(kills);
        h.debug(abilities);
    }

    fn sync_outputs(&self, h: &mut crate::sync::SyncHasher) {
        h.debug(&self.events);
    }
}

impl XpState {
    /// The progress of a player's hero.
    pub fn hero(&self, owner: u16) -> Option<HeroProgress> {
        self.heroes.get(&owner).copied()
    }

    /// Set a player's progress (loading a save, a starting hero).
    pub fn set_hero(&mut self, owner: u16, progress: HeroProgress) {
        self.heroes.insert(owner, progress);
    }

    /// Every hero's progress in owner order (for saving).
    pub fn heroes(&self) -> impl Iterator<Item = (u16, HeroProgress)> + '_ {
        self.heroes.iter().map(|(o, p)| (*o, *p))
    }

    /// A hero's ability slots, when they are known.
    pub fn abilities(&self, owner: u16) -> Option<&[[u8; 3]]> {
        self.abilities.get(&owner).map(Vec::as_slice)
    }

    /// Set a hero's ability slots (a save, the creation sheet).
    pub fn set_abilities(&mut self, owner: u16, slots: Vec<[u8; 3]>) {
        self.abilities.insert(owner, slots);
    }

    /// How many kills of `unit` the player has made.
    pub fn kills_of(&self, owner: u16, unit: u16) -> u32 {
        self.kills.get(&(owner, unit)).copied().unwrap_or(0)
    }

    /// Set a player's kill counter (loading a save).
    pub fn set_kills(&mut self, owner: u16, unit: u16, count: u32) {
        self.kills.insert((owner, unit), count);
    }

    /// A player's kill counters in unit order (for saving).
    pub fn kill_counts(&self, owner: u16) -> impl Iterator<Item = (u16, u32)> + '_ {
        self.kills
            .iter()
            .filter(move |((o, _), _)| *o == owner)
            .map(|((_, u), n)| (*u, *n))
    }

    pub fn take_events(&mut self) -> Vec<XpEvent> {
        std::mem::take(&mut self.events)
    }

    /// The death penalty (0x00628630): take [`respawn_xp_penalty`]'s amount off a hero's total
    /// and record the loss. Returns what was taken (0 without the tables or the hero).
    pub fn lose_death_penalty(&mut self, owner: u16) -> u32 {
        let Some(catalog) = self.catalog.as_ref() else {
            return 0;
        };
        let Some(progress) = self.heroes.get(&owner).copied() else {
            return 0;
        };
        let taken = respawn_xp_penalty(catalog, &progress).min(progress.xp);
        if taken == 0 {
            return 0;
        }
        if let Some(p) = self.heroes.get_mut(&owner) {
            p.xp -= taken;
        }
        self.events.push(XpEvent::Lost {
            owner,
            amount: taken,
        });
        taken
    }
}

/// Whether a figure is a player's avatar: owned, built without a unit row and of race 0 (the
/// player's workers are race 1 and also have no unit id [trace T-001]), and not a rune hero
/// (kind 9, HERO-01: also unit-less and of race 0).
pub(crate) fn is_avatar(f: &Figure) -> bool {
    !f.is_free()
        && f.owner != 0
        && f.unit_id == 0
        && f.race == 0
        && f.job.task != crate::heroes::KIND_HERO
}

/// The avatar of a player: the figure of kind [`KIND_AVATAR`] the engine marks it with, else the
/// lowest-numbered avatar-shaped figure ([`is_avatar`]), for a world without the kind.
pub(crate) fn avatar_of(world: &World, owner: u16) -> Option<u16> {
    let owned = || {
        world
            .figures()
            .filter(move |(_, f)| !f.is_free() && f.owner == owner)
    };
    owned()
        .find(|(_, f)| f.job.task == KIND_AVATAR)
        .or_else(|| owned().find(|(_, f)| is_avatar(f)))
        .map(|(i, _)| i)
}

impl World {
    /// The avatar of the human player ([`HERO_OWNER`]): the figure the scripts and the HUD
    /// address as the hero (see [`avatar_of`]).
    pub fn avatar(&self) -> Option<u16> {
        avatar_of(self, HERO_OWNER)
    }

    /// The hero's progress, started from the avatar's level when the world has none yet.
    fn hero_progress(&self, owner: u16, avatar: &Figure) -> HeroProgress {
        self.xp.hero(owner).unwrap_or_else(|| {
            let xp = self
                .xp
                .catalog
                .as_ref()
                .and_then(|c| c.required(avatar.level))
                .unwrap_or(0);
            HeroProgress {
                level: avatar.level,
                xp,
                ..HeroProgress::default()
            }
        })
    }

    /// A hero figure's progress: the player's record, or the level the figure stands at with
    /// the experience that level asks for. `None` for a figure that is not an avatar.
    pub fn hero_progress_of(&self, index: u16) -> Option<HeroProgress> {
        let f = self.figure(index).filter(|f| is_avatar(f))?;
        Some(self.hero_progress(f.owner, f))
    }

    /// The experience bar of a hero figure: (done, span) inside its level (see
    /// [`HeroProgress::bar`]); `None` without the tables or for a non-avatar.
    pub fn hero_xp_bar(&self, index: u16) -> Option<(u32, u32)> {
        let catalog = self.xp.catalog.as_ref()?;
        Some(self.hero_progress_of(index)?.bar(catalog))
    }

    /// Pay the experience of a kill (0x00625CA0, after the coins; FIG-STAT-T6 rules 1 and 2).
    /// The credit is the owner of the last player-owned hate entry - any owned figure of the
    /// player, not only the avatar (0x006F7E04) - and a prey race never reaches here
    /// ([`credited_owner`] is 0). The handler pays the credited player's **group**: every human
    /// seat with an avatar figure (one joined hero record each; a computer seat has no hero
    /// record and is no member, the credited player is always paid), in owner order. Each
    /// member gets its own kill counter (0x0064F440) and its own falloff and level-up; group 1
    /// (the hero record's type word [`World::avatar_type`] == 1, the co-op lobby) divides the
    /// base among the members when there is more than one, `(xp * 100 / n + 50) / 100`, every
    /// other group word (2 versus, 5, 3/4/7) pays each member the full base. Coins stay with
    /// the credited player alone (LOOT-01-3).
    pub(crate) fn award_kill_xp(&mut self, victim: u16, killer: u16) {
        let Some(dead) = self.figure(victim) else {
            return;
        };
        if dead.owner != 0 || self.xp.catalog.is_none() {
            return;
        }
        let unit = dead.unit_id;
        let credited = credited_owner(self, dead, killer);
        if credited == 0 {
            return;
        }
        let Some(row) = self.xp.catalog.as_ref().and_then(|c| c.unit(unit)) else {
            return;
        };
        // The group's members: the human seats with an avatar figure; a computer seat is not
        // one (it takes no share of a human's kill), while the credited player is always paid
        // in its own right.
        let mut owners: BTreeMap<u16, ()> = self
            .figures()
            .filter(|(_, f)| !f.is_free() && f.owner != 0 && f.owner != u16::MAX)
            .map(|(_, f)| (f.owner, ()))
            .collect();
        owners.insert(credited, ());
        let members: Vec<u16> = owners
            .into_keys()
            .filter(|owner| {
                *owner == credited
                    || (!self.computer_seats().contains_key(owner)
                        && avatar_of(self, *owner).is_some())
            })
            .collect();
        let share = if self.avatar_type == 1 {
            u32::try_from(members.len()).unwrap_or(u32::MAX)
        } else {
            1
        };
        for member in members {
            let count = self.xp.kills.entry((member, unit)).or_default();
            *count += 1;
            let amount = kill_xp(row.gain, row.falloff, share, *count);
            self.award_xp(member, amount);
        }
    }

    /// Whether `owner`'s hero sheet is inside its level's budget (0x006249A0,
    /// [`check_ability_level_limit`]): the progress, the slots and the avatar figure's bases
    /// as one sheet. The avatar-type word is the world's (`World::avatar_type`, the hero
    /// block's `+0xD2`), so type 5 is exempt from the speed mask as in the engine. No hero,
    /// no slots or no avatar figure: false.
    pub fn hero_sheet_valid(&self, owner: u16) -> bool {
        let Some(catalog) = self.xp.catalog.clone() else {
            return false;
        };
        let (Some(progress), Some(slots)) = (self.xp.hero(owner), self.xp.abilities(owner)) else {
            return false;
        };
        let Some(figure) = avatar_of(self, owner).and_then(|i| self.figure(i)) else {
            return false;
        };
        let base = |id: AttributeId| figure.stats.get(id).base;
        let sheet = HeroSheet {
            level: progress.level,
            xp: progress.xp,
            ability_points: progress.ability_points,
            stat_points: progress.stat_points,
            attributes: [
                base(AttributeId::Agility),
                base(AttributeId::Charisma),
                base(AttributeId::Dexterity),
                base(AttributeId::Intelligence),
                base(AttributeId::Stamina),
                base(AttributeId::Strength),
                base(AttributeId::Wisdom),
            ],
            resistances: [
                base(AttributeId::ResistFire) as i16,
                base(AttributeId::ResistIce) as i16,
                base(AttributeId::ResistBlack) as i16,
                base(AttributeId::ResistMind) as i16,
            ],
            speeds: [
                base(AttributeId::WalkSpeed) as i16,
                base(AttributeId::FightSpeed) as i16,
                base(AttributeId::CastSpeed) as i16,
            ],
            slots,
            avatar_type: self.avatar_type,
        };
        check_ability_level_limit(&catalog, &sheet)
    }

    /// Give a player's hero experience: a script's `TransferXP` or a kill. Levels the avatar's
    /// figure up when the total crosses a threshold.
    pub fn award_xp(&mut self, owner: u16, amount: u32) {
        let Some(catalog) = self.xp.catalog.clone() else {
            return;
        };
        let Some(avatar) = avatar_of(self, owner) else {
            return;
        };
        let Some(figure) = self.figure(avatar) else {
            return;
        };
        let mut progress = self.hero_progress(owner, figure);
        let leveled = progress.add(&catalog, amount);
        self.xp.heroes.insert(owner, progress);
        self.xp.events.push(XpEvent::Gained { owner, amount });
        if leveled {
            self.hero_levelled(owner, avatar, progress.level);
        }
    }

    /// The avatar's figure follows a level-up: the level byte rises and Life and Mana are
    /// re-derived from the new row without rescaling the used amounts (FIG-STAT-04).
    fn hero_levelled(&mut self, owner: u16, avatar: u16, level: u8) {
        let units = self.units.clone();
        if let Some(f) = self.figure_mut(avatar) {
            f.level = level;
            if let Some(units) = units {
                units.derive_life_mana(f, true);
            }
        }
        // The character sheet the level-up opens syncs the combat arts the trained abilities
        // have unlocked into the spell book (0x00630340 -> 0x00624630).
        self.learn_ability_spells(owner);
        self.xp.events.push(XpEvent::LevelUp { owner, level });
    }

    /// What raising the ability slot `slot` needs, and whether it may be raised now
    /// (0x0062FFD0 `CanLearnAbility` -> 0x0062FF70 `CheckStatRequirements`).
    ///
    /// The slot's level must be below the hero level's `AbilityMax`, an ability point must be
    /// free, a specialisation's level must stay below its school's level, and the hero's **base**
    /// attributes must meet the ability-condition row of the school at the level the raise would
    /// reach (chunk 2062). `None` for an empty or unknown slot. A slot whose school/level row is
    /// absent from the data is refused, as the engine's lookup returns nothing.
    pub fn ability_raise(&self, owner: u16, slot: usize) -> Option<AbilityRaise> {
        let catalog = self.xp.catalog.as_ref()?;
        let progress = self.xp.hero(owner)?;
        let slots = self.xp.abilities(owner)?;
        let entry = *slots.get(slot)?;
        if entry == [0xFF; 3] {
            return None;
        }
        let (school, spec, level) = (entry[0], entry[1], entry[2]);
        let target_level = level.saturating_add(1);
        // A specialisation waits for its school: the school slot (spec 0, same school) must lead
        // (0x0062FFD0's `main_school_level <= spec_level` refusal).
        let school_level = slots
            .iter()
            .find(|s| s[0] == school && s[1] == 0 && s[0] != 0xFF)
            .map(|s| s[2])
            .unwrap_or(0);
        let school_wait =
            (spec != 0 && school_level < target_level).then_some((target_level, school_level));
        let condition = catalog.ability_condition(school, target_level);
        let mut missing = Vec::new();
        if let Some(cond) = condition {
            if let Some(f) = avatar_of(self, owner).and_then(|i| self.figure(i)) {
                for id in ABILITY_ATTRIBUTES {
                    let need = u16::from(cond.get(id));
                    let have = f.stats.get(id).base;
                    if have < need {
                        missing.push((id, need, have));
                    }
                }
            }
        }
        let capped = level >= catalog.ability_max(progress.level);
        let points = progress.ability_points > 0;
        let allowed =
            points && !capped && school_wait.is_none() && condition.is_some() && missing.is_empty();
        Some(AbilityRaise {
            target_level,
            school: school_wait,
            missing,
            condition_known: condition.is_some(),
            points,
            capped,
            slot_free: true,
            allowed,
        })
    }

    /// What **learning** a line the hero has not begun needs (0x0062FFD0
    /// `Eng_figure_Hero_CanLearnAbility`, the branch the character window's school list takes).
    ///
    /// The ten slots hold `{school, spec, level}` from `+0x81` on, three bytes each; a slot never
    /// used holds `0xFF` in its school byte, and the engine counts those slots before it agrees to
    /// a new line. `spec == 0` is a school line, a non-zero `spec` one of its specialisations.
    /// - A line the hero already has is a **raise**, not a learn: `None` here.
    /// - A specialisation needs its school line first (the engine reaches its level-1 row through
    ///   the school slot it already found).
    /// - The row looked up is the school's **level 1** row of chunk 2062, not a slot's next level;
    ///   the seven base attributes are compared exactly as a raise compares them.
    /// - A learn spends nothing when the check fails; the level cap is the raise's business (a new
    ///   line starts at 1, which no `AbilityMax` refuses).
    pub fn learn_ability(&self, owner: u16, school: u8, spec: u8) -> Option<AbilityRaise> {
        let catalog = self.xp.catalog.as_ref()?;
        let progress = self.xp.hero(owner)?;
        let slots = self.xp.abilities(owner)?;
        if school == 0 || school == 0xFF {
            return None;
        }
        let has = |s: u8, p: u8| slots.iter().any(|slot| slot[0] == s && slot[1] == p);
        if has(school, spec) || (spec != 0 && !has(school, 0)) {
            return None;
        }
        let slot_free = slots.iter().any(|slot| slot[0] == 0xFF);
        let condition = catalog.ability_condition(school, 1);
        let mut missing = Vec::new();
        if let Some(cond) = condition {
            if let Some(f) = avatar_of(self, owner).and_then(|i| self.figure(i)) {
                for id in ABILITY_ATTRIBUTES {
                    let need = u16::from(cond.get(id));
                    let have = f.stats.get(id).base;
                    if have < need {
                        missing.push((id, need, have));
                    }
                }
            }
        }
        let points = progress.ability_points > 0;
        let allowed = points && slot_free && condition.is_some() && missing.is_empty();
        Some(AbilityRaise {
            target_level: 1,
            school: None,
            missing,
            condition_known: condition.is_some(),
            points,
            capped: false,
            slot_free,
            allowed,
        })
    }

    /// Spend an ability point (the character window's `+` on an ability line): the slot's level
    /// rises by one when [`World::ability_raise`] allows it. Returns whether it did.
    pub fn spend_ability_point(&mut self, owner: u16, slot: usize) -> bool {
        let Some(raise) = self.ability_raise(owner, slot) else {
            return false;
        };
        if !raise.allowed {
            return false;
        }
        let Some(mut progress) = self.xp.hero(owner) else {
            return false;
        };
        let Some(entry) = self
            .xp
            .abilities
            .get_mut(&owner)
            .and_then(|slots| slots.get_mut(slot))
        else {
            return false;
        };
        entry[2] += 1;
        progress.ability_points -= 1;
        self.xp.heroes.insert(owner, progress);
        // Training a combat ability installs its new combat art in the spell book **and** on the
        // bar: the trainer 0x00626770 calls the auto-learn 0x00624630 with the flag 1, while the
        // character-sheet sync passes 0 (the book alone).
        self.learn_ability_spells(owner);
        true
    }

    /// Spend an ability point on a line the hero has not begun: the first unused slot takes
    /// `{school, spec, 1}` when [`World::learn_ability`] allows it (0x0062FFD0 -> the controller's
    /// learn, 0x00626770 `Eng_figure_Hero_LearnAbilityAction`, which hands the line on as
    /// level 0 and then installs its combat art). Returns whether it learned.
    pub fn spend_ability_point_learning(&mut self, owner: u16, school: u8, spec: u8) -> bool {
        let Some(learn) = self.learn_ability(owner, school, spec) else {
            return false;
        };
        if !learn.allowed {
            return false;
        }
        let Some(mut progress) = self.xp.hero(owner) else {
            return false;
        };
        let Some(slots) = self.xp.abilities.get_mut(&owner) else {
            return false;
        };
        let Some(free) = slots.iter_mut().find(|slot| slot[0] == 0xFF) else {
            return false;
        };
        *free = [school, spec, 1];
        progress.ability_points -= 1;
        self.xp.heroes.insert(owner, progress);
        // The trainer's own pass (0x00626770 -> 0x00624630 with the flag 1): book and bar.
        self.learn_ability_spells(owner);
        true
    }

    /// Spend an attribute point (the character window's `+`): raises the base of a trained
    /// attribute by one while the level's `BaseStatMax` allows it. Returns whether it did.
    pub fn spend_stat_point(&mut self, owner: u16, id: AttributeId) -> bool {
        let Some(catalog) = self.xp.catalog.clone() else {
            return false;
        };
        let Some(avatar) = avatar_of(self, owner) else {
            return false;
        };
        let Some(mut progress) = self.xp.hero(owner) else {
            return false;
        };
        let trainable = matches!(
            id,
            AttributeId::Strength
                | AttributeId::Stamina
                | AttributeId::Agility
                | AttributeId::Dexterity
                | AttributeId::Intelligence
                | AttributeId::Wisdom
                | AttributeId::Charisma
        );
        if !trainable || progress.stat_points == 0 {
            return false;
        }
        let cap = u16::from(catalog.stat_max(progress.level));
        let units = self.units.clone();
        let Some(f) = self.figure_mut(avatar) else {
            return false;
        };
        let block = f.stats.get_mut(id);
        if block.base >= cap {
            return false;
        }
        block.base += 1;
        if matches!(id, AttributeId::Stamina | AttributeId::Wisdom) {
            if let Some(units) = units {
                units.derive_life_mana(f, true);
            }
        }
        progress.stat_points -= 1;
        self.xp.heroes.insert(owner, progress);
        true
    }

    /// The base every attribute starts at: the creation sheet's minimum and the floor a point
    /// cannot be taken below (FIG-STAT-T3 rule 2; the owner's respec rule, r63 item 10).
    pub const BASE_ATTRIBUTE: u16 = 25;

    /// Take an ability point back (the stats screen's `-`, r63 item 10): the slot's level drops by
    /// one and the point returns; a slot that reaches 0 is **unlearned** (free again), the same
    /// `0xFF` school byte a learn needs. A free slot or a level-0 line has nothing to take, and a
    /// school line cannot drop below a specialisation that leans on it (the raise's school-lead
    /// rule of 0x0062FFD0, mirrored; the engine's `-` handler is not read yet).
    pub fn lower_ability(&mut self, owner: u16, slot: usize) -> bool {
        let Some(slots) = self.xp.abilities.get(&owner) else {
            return false;
        };
        let Some(current) = slots.get(slot).copied() else {
            return false;
        };
        if current[0] == 0xFF || current[2] == 0 {
            return false;
        }
        if current[1] == 0 {
            let after = current[2] - 1;
            let leans = slots
                .iter()
                .any(|s| s[0] == current[0] && s[1] != 0 && s[2] > after);
            if leans {
                return false;
            }
        }
        let Some(slots) = self.xp.abilities.get_mut(&owner) else {
            return false;
        };
        let Some(entry) = slots.get_mut(slot) else {
            return false;
        };
        entry[2] -= 1;
        if entry[2] == 0 {
            *entry = [0xFF; 3];
        }
        let learned = self.xp.hero(owner).is_some();
        if !learned {
            return false;
        }
        if let Some(mut progress) = self.xp.hero(owner) {
            progress.ability_points = progress.ability_points.saturating_add(1);
            self.xp.heroes.insert(owner, progress);
        }
        true
    }

    /// Take an attribute point back (r63 item 10): the base drops by one and the point returns.
    /// A base never goes below [`World::BASE_ATTRIBUTE`] (25), so no character can be respec'd
    /// under its creation stats; Life and Mana follow stamina and wisdom as they do on a raise.
    pub fn lower_stat(&mut self, owner: u16, id: AttributeId) -> bool {
        let trainable = matches!(
            id,
            AttributeId::Strength
                | AttributeId::Stamina
                | AttributeId::Agility
                | AttributeId::Dexterity
                | AttributeId::Intelligence
                | AttributeId::Wisdom
                | AttributeId::Charisma
        );
        if !trainable {
            return false;
        }
        let Some(avatar) = avatar_of(self, owner) else {
            return false;
        };
        let units = self.units.clone();
        let Some(f) = self.figure_mut(avatar) else {
            return false;
        };
        let block = f.stats.get_mut(id);
        if block.base <= Self::BASE_ATTRIBUTE {
            return false;
        }
        block.base -= 1;
        if matches!(id, AttributeId::Stamina | AttributeId::Wisdom) {
            if let Some(units) = units {
                units.derive_life_mana(f, true);
            }
        }
        let Some(mut progress) = self.xp.hero(owner) else {
            return false;
        };
        progress.stat_points = progress.stat_points.saturating_add(1);
        self.xp.heroes.insert(owner, progress);
        true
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
    use crate::figure::Cell;

    fn catalog() -> XpCatalog {
        let mut c = XpCatalog::default();
        for (l, xp) in [
            (1, 0),
            (2, 30),
            (3, 165),
            (4, 400),
            (50, 3_070_000),
            (51, 9_999_999),
        ] {
            c.insert_level(l, xp);
        }
        c
    }

    #[test]
    fn falloff_halves_at_the_threshold() {
        // First kill: full. After `falloff` more kills: half. Past ten thresholds: nothing.
        assert_eq!(kill_xp(100, 20, 1, 1), 100);
        assert_eq!(kill_xp(100, 20, 1, 21), 50);
        assert_eq!(kill_xp(100, 20, 1, 201), 0);
        assert_eq!(kill_xp(100, 0, 1, 1), 0);
    }

    #[test]
    fn the_party_shares_rounded() {
        assert_eq!(kill_xp(10, 20, 3, 1), 3);
        assert_eq!(kill_xp(10, 20, 4, 1), 3);
    }

    #[test]
    fn a_level_comes_with_points_one_at_a_time() {
        let c = catalog();
        let mut p = HeroProgress {
            level: 1,
            ..HeroProgress::default()
        };
        assert!(!p.add(&c, 29));
        assert!(p.add(&c, 1));
        assert_eq!((p.level, p.stat_points, p.ability_points), (2, 5, 2));
        // 500 xp crosses two thresholds but grants one level per award.
        assert!(p.add(&c, 470));
        assert_eq!(p.level, 3);
        assert!(p.add(&c, 0));
        assert_eq!(p.level, 4);
    }

    #[test]
    fn the_cap_holds_the_total_below_the_cap_row() {
        let c = catalog();
        let mut p = HeroProgress {
            level: 50,
            xp: 3_070_000,
            ..HeroProgress::default()
        };
        assert!(!p.add(&c, 20_000_000));
        assert_eq!(p.xp, 9_999_998);
    }

    #[test]
    fn the_bar_measures_progress_inside_the_level() {
        let c = catalog();
        let p = HeroProgress {
            level: 2,
            xp: 97,
            ..HeroProgress::default()
        };
        assert_eq!(p.bar(&c), (67, 135));
    }

    #[test]
    fn the_death_penalty_is_five_percent_of_the_level_span() {
        // 0x00628630: (row[level] - row[level-1]) * 5 / 100. Level 2 spans 30 (row 2 - row 1,
        // row 1 asks 0), level 3 spans 165 - 30 = 135.
        let c = catalog();
        let p = |level: u8, xp: u32| HeroProgress {
            level,
            xp,
            ..HeroProgress::default()
        };
        assert_eq!(respawn_xp_penalty(&c, &p(2, 40)), 1);
        assert_eq!(respawn_xp_penalty(&c, &p(3, 400)), 6);
        // Level 1's span is row 1 alone (0): nothing to lose there.
        assert_eq!(respawn_xp_penalty(&c, &p(1, 0)), 0);
        // The clamp: the total never drops below the level's own row (at level 3 that is 165;
        // the engine clamps in its campaign modes, OpenForce clamps always).
        assert_eq!(respawn_xp_penalty(&c, &p(3, 168)), 3);
        assert_eq!(respawn_xp_penalty(&c, &p(3, 165)), 0);
    }

    #[test]
    fn a_respawn_takes_the_penalty_and_records_the_loss() {
        let mut w = world();
        w.award_xp(1, 30); // level 2, xp 30
        w.award_xp(1, 20); // xp 50, still level 2
        assert_eq!(w.xp.hero(1).map(|p| (p.level, p.xp)), Some((2, 50)));
        // The avatar dies and comes back: the span of level 2 is 30, so 1 comes off.
        // (`respawn_player` calls this once the avatar stands again; see the campaign test.)
        assert_eq!(w.xp.lose_death_penalty(1), 1);
        assert_eq!(w.xp.hero(1).map(|p| (p.level, p.xp)), Some((2, 49)));
        assert!(w.xp.take_events().contains(&XpEvent::Lost {
            owner: 1,
            amount: 1
        }));
    }

    fn world() -> World {
        let mut cat = catalog();
        cat.insert_unit(
            1148,
            UnitXp {
                gain: 12,
                falloff: 50,
            },
        );
        let mut w = World::new(
            crate::map::MapGrid::flat(32),
            crate::job::JobTable::from_millis(&[]),
        );
        w.xp.catalog = Some(Arc::new(cat));
        let monster = |cell| Figure {
            owner: 0,
            unit_id: 1148,
            cell,
            ..Figure::default()
        };
        w.insert(17, monster(Cell::new(10, 10)));
        w.insert(18, monster(Cell::new(10, 12)));
        let hero = Figure {
            owner: 1,
            level: 1,
            cell: Cell::new(11, 10),
            ..Figure::default()
        };
        w.insert(167, hero);
        // A worker: owned, no unit row, race 1: credited like any owned figure.
        let worker = Figure {
            owner: 1,
            race: 1,
            cell: Cell::new(11, 12),
            ..Figure::default()
        };
        w.insert(20, worker);
        w
    }

    #[test]
    fn the_heros_kills_pay_with_falloff_and_a_level_up_follows() {
        let mut w = world();
        w.deal_damage(167, 17, 10);
        assert_eq!(w.xp.hero(1).map(|p| p.xp), Some(12));
        assert_eq!(w.xp.kills_of(1, 1148), 1);
        // A second kill of the type pays 12 * 100 / (100 + 100 / 50) = 11, the total 23.
        w.deal_damage(167, 18, 10);
        assert_eq!(w.xp.hero(1).map(|p| p.xp), Some(23));
        // 7 more from a script's award reaches level 2 (30) and the figure follows.
        w.award_xp(1, 7);
        let p = w.xp.hero(1).unwrap();
        assert_eq!((p.level, p.stat_points, p.ability_points), (2, 5, 2));
        assert_eq!(w.figure(167).unwrap().level, 2);
        assert!(w
            .xp
            .take_events()
            .contains(&XpEvent::LevelUp { owner: 1, level: 2 }));
    }

    /// **Retired openly** (FIG-STAT-T6 rule 1 / HERO-01-08, parity212):
    /// `a_rune_heros_kill_pays_nothing` and `a_workers_kill_pays_nothing` pinned the rule "only
    /// an avatar's own kill pays". That rule was an inference from trace T-001's 12 unpaid
    /// kills, which are all prey animals (deer, moose) shot by hunters - the race flag bit 2
    /// skips the credit broadcast 0x006F7E04 altogether (0x006F4A57 -> 0x0066DB10). The credit
    /// is the last player-owned hate entry whoever its figure is, and the handler pays the
    /// credited player's group. `a_workers_or_rune_heros_kill_pays_the_credited_players_group`
    /// and `a_prey_animals_death_pays_no_experience` below pin the engine's rule. The parity210
    /// test `an_animals_kill_pays_no_experience` (catalog.prey_races) is retired with its rule:
    /// the race Flags copy in the spell catalog is the one rule, and it covers both the chunk-
    /// 2022 flags and runtime overrides (`set_race_flags`).
    #[test]
    fn a_workers_or_rune_heros_kill_pays_the_credited_players_group() {
        let mut w = world();
        // The worker's hate entry credits player 1 though the worker is no avatar.
        crate::combat::add_hate(w.figure_mut(17).unwrap(), 20, 100);
        w.deal_damage(0, 17, 10);
        assert!(w
            .figure(17)
            .unwrap()
            .has_flag(crate::figure::figure_flags::DEAD));
        assert_eq!(
            w.xp.hero(1).map(|p| p.xp),
            Some(12),
            "the worker's kill pays the group"
        );
        assert_eq!(w.xp.kills_of(1, 1148), 1);
        // A rune hero (kind 9, unit-less, race 0) is no avatar either: its hate credits player 1
        // and the second kill of the type pays 11 (falloff 50).
        let rune_hero = Figure {
            owner: 1,
            job: crate::job::JobRecord {
                task: crate::heroes::KIND_HERO,
                ..crate::job::JobRecord::default()
            },
            cell: Cell::new(10, 11),
            ..Figure::default()
        };
        w.insert(168, rune_hero);
        crate::combat::add_hate(w.figure_mut(18).unwrap(), 168, 100);
        w.deal_damage(0, 18, 10);
        assert!(w
            .figure(18)
            .unwrap()
            .has_flag(crate::figure::figure_flags::DEAD));
        assert_eq!(w.xp.hero(1).map(|p| p.xp), Some(23));
        assert_eq!(w.xp.kills_of(1, 1148), 2);
    }

    /// FIG-STAT-T6 rule 1 / RACE-01-10: a victim of a prey race (race Flags bit 2, 0x0066DB10)
    /// never sends the credit event 0xD (0x006F4A57 skips 0x006F7E04): no experience and no
    /// counter, though the avatar itself dealt the blow.
    #[test]
    fn a_prey_animals_death_pays_no_experience() {
        let mut w = world();
        w.handlers
            .spells
            .set_race_flags(131, crate::race::flags::PREY);
        w.figure_mut(17).unwrap().race = 131;
        w.deal_damage(167, 17, 10);
        assert!(w
            .figure(17)
            .unwrap()
            .has_flag(crate::figure::figure_flags::DEAD));
        assert_eq!(w.xp.hero(1), None, "a prey race pays no experience");
        assert_eq!(w.xp.kills_of(1, 1148), 0);
    }

    /// FIG-STAT-T6 rule 2 (0x00625CA0): in group 1 (the hero block's type word 1, the co-op
    /// lobby) every member's own kill counter moves and the base is divided among the members,
    /// `(xp * 100 / n + 50) / 100` (12 / 2 = 6), with each member's own falloff on top (the
    /// second kill of the type: 6 * 100 / (100 + 100 / 50) = 5).
    #[test]
    fn a_coop_kill_pays_every_group_member_its_own_counter_and_a_share_of_the_base() {
        let mut w = world();
        w.avatar_type = 1;
        let hero2 = Figure {
            owner: 2,
            level: 1,
            cell: Cell::new(9, 10),
            ..Figure::default()
        };
        w.insert(200, hero2);
        w.deal_damage(167, 17, 10);
        assert_eq!(w.xp.hero(1).map(|p| p.xp), Some(6));
        assert_eq!(w.xp.hero(2).map(|p| p.xp), Some(6));
        assert_eq!((w.xp.kills_of(1, 1148), w.xp.kills_of(2, 1148)), (1, 1));
        w.deal_damage(167, 18, 10);
        assert_eq!(w.xp.hero(1).map(|p| p.xp), Some(11));
        assert_eq!(w.xp.hero(2).map(|p| p.xp), Some(11));
        assert_eq!((w.xp.kills_of(1, 1148), w.xp.kills_of(2, 1148)), (2, 2));
    }

    /// FIG-STAT-T6 rule 2: every group word but 1 pays each member the full base - the versus
    /// lobby's type 2 here; each member still has its own falloff counter.
    #[test]
    fn a_versus_kill_pays_every_group_member_the_full_amount() {
        let mut w = world();
        w.avatar_type = 2;
        let hero2 = Figure {
            owner: 2,
            level: 1,
            cell: Cell::new(9, 10),
            ..Figure::default()
        };
        w.insert(200, hero2);
        w.deal_damage(167, 17, 10);
        assert_eq!(w.xp.hero(1).map(|p| p.xp), Some(12));
        assert_eq!(w.xp.hero(2).map(|p| p.xp), Some(12));
        assert_eq!((w.xp.kills_of(1, 1148), w.xp.kills_of(2, 1148)), (1, 1));
        w.deal_damage(167, 18, 10);
        assert_eq!(w.xp.hero(1).map(|p| p.xp), Some(23));
        assert_eq!(w.xp.hero(2).map(|p| p.xp), Some(23));
    }

    /// FIG-STAT-T6 rule 2: the members are the human seats with a hero record and an avatar;
    /// a computer seat is no member and takes no share of a human's kill (two humans + one
    /// computer in group 1: n = 2, 12 / 2 = 6 each to the humans, nothing to the computer).
    #[test]
    fn a_computer_seat_takes_no_share_of_a_humans_kill() {
        let mut w = world();
        w.avatar_type = 1;
        w.set_free_game(true);
        assert!(w.add_computer_seat(3, 1, Cell::new(5, 5), 0));
        let hero2 = Figure {
            owner: 2,
            level: 1,
            cell: Cell::new(9, 10),
            ..Figure::default()
        };
        w.insert(200, hero2);
        // The seat's own avatar figure (the app gives a computer seat its avatar and plan board).
        let computer_avatar = Figure {
            owner: 3,
            level: 1,
            cell: Cell::new(5, 5),
            ..Figure::default()
        };
        w.insert(201, computer_avatar);
        w.deal_damage(167, 17, 10);
        assert_eq!(w.xp.hero(1).map(|p| p.xp), Some(6));
        assert_eq!(w.xp.hero(2).map(|p| p.xp), Some(6));
        assert_eq!(w.xp.hero(3), None, "the computer seat gets nothing");
        assert_eq!(w.xp.kills_of(3, 1148), 0);
    }

    #[test]
    fn spent_points_raise_the_stat_within_the_cap() {
        let mut c = catalog();
        c.stat_max.insert(2, 26);
        let mut w = world();
        w.xp.catalog = Some(Arc::new(c));
        w.figure_mut(167).unwrap().stats.strength.base = 25;
        w.award_xp(1, 30);
        assert!(w.spend_stat_point(1, AttributeId::Strength));
        assert!(
            !w.spend_stat_point(1, AttributeId::Strength),
            "the cap is 26"
        );
        assert_eq!(w.figure(167).unwrap().stats.strength.base, 26);
        assert_eq!(w.xp.hero(1).unwrap().stat_points, 4);
        assert!(!w.spend_stat_point(1, AttributeId::Life));
    }

    #[test]
    fn an_ability_raise_needs_its_condition_and_its_school() {
        let mut c = catalog();
        c.insert_ability_max(2, 2);
        c.insert_ability_condition(
            1,
            1,
            AbilityCondition {
                agility: 25,
                dexterity: 25,
                ..AbilityCondition::default()
            },
        );
        c.insert_ability_condition(
            1,
            2,
            AbilityCondition {
                agility: 26,
                dexterity: 26,
                ..AbilityCondition::default()
            },
        );
        let mut w = world();
        w.xp.catalog = Some(Arc::new(c));
        w.award_xp(1, 30); // level 2: 2 ability points, 5 attribute points
        for id in ABILITY_ATTRIBUTES {
            w.figure_mut(167).unwrap().stats.get_mut(id).base = 25;
        }
        // A light-combat school slot at level 1 and its specialisation at level 1.
        w.xp.set_abilities(1, vec![[1, 0, 1], [1, 1, 1], [0xFF; 3]]);
        // The attributes are 25: the level-2 condition (26) is not met; the point stays.
        let r = w.ability_raise(1, 0).unwrap();
        assert!(!r.allowed);
        assert_eq!(r.target_level, 2);
        assert_eq!(
            r.missing
                .iter()
                .map(|(id, need, have)| (*id, *need, *have))
                .collect::<Vec<_>>(),
            vec![
                (AttributeId::Dexterity, 26, 25),
                (AttributeId::Agility, 26, 25)
            ]
        );
        assert!(!w.spend_ability_point(1, 0));
        assert_eq!(w.xp.abilities(1).unwrap()[0], [1, 0, 1]);
        assert_eq!(w.xp.hero(1).unwrap().ability_points, 2);
        // Meet the condition, then the school rises and the specialisation may follow it.
        w.figure_mut(167).unwrap().stats.agility.base = 26;
        w.figure_mut(167).unwrap().stats.dexterity.base = 26;
        assert!(w.ability_raise(1, 0).unwrap().allowed);
        assert!(w.spend_ability_point(1, 0));
        assert_eq!(w.xp.abilities(1).unwrap()[0], [1, 0, 2]);
        assert_eq!(w.ability_raise(1, 1).unwrap().school, None);
        assert!(w.spend_ability_point(1, 1));
        assert_eq!(w.xp.abilities(1).unwrap()[1], [1, 1, 2]);
        // The level's AbilityMax (2) stops both at 2.
        assert!(w.ability_raise(1, 0).unwrap().capped);
        assert!(!w.spend_ability_point(1, 0));
    }

    #[test]
    fn a_new_line_needs_a_free_slot_and_its_level_1_row() {
        let mut c = catalog();
        c.insert_ability_condition(
            2,
            1,
            AbilityCondition {
                strength: 26,
                stamina: 26,
                ..AbilityCondition::default()
            },
        );
        c.insert_ability_condition(
            1,
            1,
            AbilityCondition {
                agility: 25,
                dexterity: 25,
                ..AbilityCondition::default()
            },
        );
        let mut w = world();
        w.xp.catalog = Some(Arc::new(c));
        w.award_xp(1, 30);
        for id in ABILITY_ATTRIBUTES {
            w.figure_mut(167).unwrap().stats.get_mut(id).base = 25;
        }
        // Light combat is trained; heavy combat is not.
        w.xp.set_abilities(1, vec![[1, 0, 1], [0xFF; 3], [0xFF; 3]]);
        // The line the hero has is a raise, not a learn.
        assert!(w.learn_ability(1, 1, 0).is_none());
        // A specialisation of a school the hero does not have is not a learn either.
        assert!(w.learn_ability(1, 2, 1).is_none());
        // Heavy combat asks strength and stamina 26 and the hero has 25: refused, nothing spent.
        let r = w.learn_ability(1, 2, 0).unwrap();
        assert_eq!(r.target_level, 1);
        assert_eq!(
            r.missing
                .iter()
                .map(|(id, need, have)| (*id, *need, *have))
                .collect::<Vec<_>>(),
            vec![
                (AttributeId::Strength, 26, 25),
                (AttributeId::Stamina, 26, 25)
            ]
        );
        assert!(!r.allowed);
        assert!(!w.spend_ability_point_learning(1, 2, 0));
        assert_eq!(w.xp.hero(1).unwrap().ability_points, 2);
        // Meet the level-1 row: the first unused slot takes the line at level 1.
        w.figure_mut(167).unwrap().stats.strength.base = 26;
        w.figure_mut(167).unwrap().stats.stamina.base = 26;
        assert!(w.spend_ability_point_learning(1, 2, 0));
        assert_eq!(
            w.xp.abilities(1).unwrap(),
            [[1, 0, 1], [2, 0, 1], [0xFF; 3]]
        );
        assert_eq!(w.xp.hero(1).unwrap().ability_points, 1);
        // Its specialisation now has a school to lean on, and takes light combat's level-1 row.
        assert!(w.spend_ability_point_learning(1, 2, 1));
        assert_eq!(
            w.xp.abilities(1).unwrap(),
            [[1, 0, 1], [2, 0, 1], [2, 1, 1]]
        );
        assert_eq!(w.xp.hero(1).unwrap().ability_points, 0);
    }

    #[test]
    fn a_respec_takes_the_points_back_to_the_creation_base() {
        let mut c = catalog();
        c.stat_max.insert(2, 26);
        let mut w = world();
        w.xp.catalog = Some(Arc::new(c));
        w.figure_mut(167).unwrap().stats.strength.base = 25;
        w.award_xp(1, 30);
        assert!(w.spend_stat_point(1, AttributeId::Strength));
        assert_eq!(w.xp.hero(1).unwrap().stat_points, 4);
        assert_eq!(w.figure(167).unwrap().stats.strength.base, 26);
        // Back down to 25, and 25 is the floor.
        assert!(w.lower_stat(1, AttributeId::Strength));
        assert_eq!(w.xp.hero(1).unwrap().stat_points, 5);
        assert_eq!(w.figure(167).unwrap().stats.strength.base, 25);
        assert!(!w.lower_stat(1, AttributeId::Strength));
        assert!(!w.lower_stat(1, AttributeId::Life));
        assert_eq!(w.xp.hero(1).unwrap().stat_points, 5);
    }

    #[test]
    fn an_ability_drops_to_zero_and_returns_its_point() {
        let mut c = catalog();
        c.insert_ability_condition(1, 1, AbilityCondition::default());
        let mut w = world();
        w.xp.catalog = Some(Arc::new(c));
        w.award_xp(1, 30);
        // Light combat at 1 and its specialisation at 1: the school cannot drop under the spec
        // (the raise's rule `school_level < target_level` refuses, so spec <= school must hold).
        w.xp.set_abilities(1, vec![[1, 0, 1], [1, 1, 1], [0xFF; 3]]);
        let before = w.xp.hero(1).unwrap().ability_points;
        assert!(!w.lower_ability(1, 0), "the specialisation leans on it");
        assert!(w.lower_ability(1, 1));
        assert_eq!(w.xp.abilities(1).unwrap()[1], [0xFF; 3], "unlearned at 0");
        assert_eq!(
            w.xp.hero(1).unwrap().ability_points,
            before + 1,
            "the point returns"
        );
        assert!(w.lower_ability(1, 0));
        assert_eq!(w.xp.abilities(1).unwrap()[0], [0xFF; 3]);
        assert!(!w.lower_ability(1, 0), "a free slot has nothing to take");
    }

    #[test]
    fn a_new_line_without_a_free_slot_is_refused() {
        let mut c = catalog();
        c.insert_ability_condition(2, 1, AbilityCondition::default());
        let mut w = world();
        w.xp.catalog = Some(Arc::new(c));
        w.award_xp(1, 30);
        // Every slot is taken (ten different lines), the attributes are irrelevant here.
        let full: Vec<[u8; 3]> = (0..10).map(|s| [5, s, 1]).collect();
        w.xp.set_abilities(1, full.clone());
        let r = w.learn_ability(1, 2, 0).unwrap();
        assert!(!r.slot_free);
        assert!(!r.allowed);
        assert!(!w.spend_ability_point_learning(1, 2, 0));
        assert_eq!(w.xp.abilities(1).unwrap(), full.as_slice());
    }

    /// 0x006249A0 (FIG-STAT-11): the whole-sheet budget - XP bracketed by the level rows,
    /// slot caps and point budgets, attribute cap and sum, the resistances at 30 and (off
    /// type 5) the speeds at 100.
    #[test]
    fn the_sheet_check_brackets_every_budget_of_the_level() {
        let mut c = catalog();
        c.insert_ability_max(2, 2);
        c.insert_ability_max(3, 2);
        c.insert_stat_max(2, 42);
        let slots: [[u8; 3]; 10] = [
            [1, 0, 2],
            [2, 0, 1],
            [0xFF; 3],
            [0xFF; 3],
            [0xFF; 3],
            [0xFF; 3],
            [0xFF; 3],
            [0xFF; 3],
            [0xFF; 3],
            [0xFF; 3],
        ];
        fn sheet(slots: &[[u8; 3]]) -> HeroSheet<'_> {
            HeroSheet {
                level: 2,
                xp: 35,
                ability_points: 2,
                stat_points: 5,
                attributes: [20; 7],
                resistances: [30; 4],
                speeds: [100; 3],
                slots,
                avatar_type: 0,
            }
        }
        let ok = sheet(&slots);
        assert!(check_ability_level_limit(&c, &ok));
        // The XP bracket: [row 2, row 3] = [30, 165], both ends in.
        assert!(!check_ability_level_limit(
            &c,
            &HeroSheet {
                xp: 29,
                ..ok.clone()
            }
        ));
        assert!(check_ability_level_limit(
            &c,
            &HeroSheet {
                xp: 165,
                ..ok.clone()
            }
        ));
        assert!(!check_ability_level_limit(
            &c,
            &HeroSheet {
                xp: 166,
                ..ok.clone()
            }
        ));
        // A missing next row refuses, and so does a level past 50.
        let mut short = XpCatalog::default();
        short.insert_level(1, 0);
        short.insert_level(2, 30);
        short.insert_ability_max(2, 2);
        short.insert_stat_max(2, 42);
        assert!(!check_ability_level_limit(&short, &ok));
        assert!(!check_ability_level_limit(
            &c,
            &HeroSheet {
                level: 51,
                ..ok.clone()
            }
        ));
        // Slot cap (AbilityMax 2) and the ability budget (2 * 2 + 2 = 6).
        let over_cap: [[u8; 3]; 10] = [
            [1, 0, 3],
            [0xFF; 3],
            [0xFF; 3],
            [0xFF; 3],
            [0xFF; 3],
            [0xFF; 3],
            [0xFF; 3],
            [0xFF; 3],
            [0xFF; 3],
            [0xFF; 3],
        ];
        assert!(!check_ability_level_limit(&c, &sheet(&over_cap)));
        assert!(!check_ability_level_limit(
            &c,
            &HeroSheet {
                ability_points: 4,
                ..ok.clone()
            }
        ));
        // Attribute cap (BaseStatMax 42) and budget ((2 + 40) * 5 = 210).
        assert!(!check_ability_level_limit(
            &c,
            &HeroSheet {
                attributes: [43, 20, 20, 20, 20, 20, 20],
                ..ok.clone()
            }
        ));
        assert!(!check_ability_level_limit(
            &c,
            &HeroSheet {
                attributes: [42; 7],
                stat_points: 0,
                ..ok.clone()
            }
        ));
        // A missing BaseStatMax row asks no cap (the +0x21C getter's zero arm).
        let mut no_cap = c.clone();
        no_cap.stat_max.remove(&2);
        assert!(check_ability_level_limit(
            &no_cap,
            &HeroSheet {
                attributes: [100, 10, 10, 10, 10, 10, 10],
                stat_points: 0,
                ..ok.clone()
            }
        ));
        // Resistances at their creation 30, speeds at 100 unless the type is 5.
        assert!(!check_ability_level_limit(
            &c,
            &HeroSheet {
                resistances: [30, 30, 29, 30],
                ..ok.clone()
            }
        ));
        assert!(!check_ability_level_limit(
            &c,
            &HeroSheet {
                speeds: [100, 99, 100],
                ..ok.clone()
            }
        ));
        assert!(check_ability_level_limit(
            &c,
            &HeroSheet {
                speeds: [100, 99, 100],
                avatar_type: 5,
                ..ok.clone()
            }
        ));
    }
}
