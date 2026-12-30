// SPDX-License-Identifier: GPL-3.0-or-later
//! Figures built from the game data (FIG-STAT-04..07, FIG-STAT-T2).
//!
//! A unit id names a row of the unit table (chunk 2024); the row names a creature-parameter row
//! (chunk 2005) that carries level, race and the base attributes, the unit-equipment rows
//! (chunk 2025) name the worn items, and the item chunks (2004 stats, 2015 weapon) give the bonuses
//! and the weapon block. [`UnitCatalog::from_database`] reads all of that once;
//! [`UnitCatalog::build_figure`] makes the figure the engine makes at creation.

use std::collections::{BTreeMap, BTreeSet};

use sf_data::Database;

use crate::figure::{figure_flags, Cell, Figure, Weapon};
use crate::stats::{Attribute, AttributeId, Stats};
use crate::world::World;

/// The equipment slot that holds the melee weapon (record +150).
pub const MELEE_SLOT: usize = 1;
/// The equipment slot that holds the ranged weapon (record +154).
pub const RANGED_SLOT: usize = 3;

/// The equipment slots an item of category 1 (equipment) and sub-category `kind2` (chunk 2003
/// `ItemType2`) is worn in, in the order a free one is looked for. Slots: 0 head, 1 right hand,
/// 2 chest, 3 left hand, 4 and 6 rings, 5 legs (exact for the slot numbers: the doll's seven
/// slot backgrounds at `0x009BD0A0`, the starter kit and T-001's item 625 in slot 0; the
/// sub-category per slot is read from the item table's comments, draft for "range weapon in
/// slot 3" and "alliance items are not worn").
pub fn equip_slots(kind2: u8) -> &'static [u8] {
    match kind2 {
        1 => &[0],
        2 | 10 | 11 => &[2],
        3 => &[5],
        6 => &[4, 6],
        7 | 8 => &[1],
        9 | 12 => &[3],
        _ => &[],
    }
}

/// One row of the experience table (chunk 2048) as far as figure creation needs it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct LevelRow {
    pub health_factor: u16,
    pub mana_factor: u16,
    /// Percent of a weapon's damage range that applies at this level.
    pub weapon_factor: u16,
    /// `ArmorFactor`: percent of the unit row's armour that applies at this level (0x0066EF00).
    pub armor_factor: u16,
    /// `BaseStatMax`: the highest a base attribute may be trained to at this level.
    pub stat_max: u8,
}

/// The creature parameters of one unit (chunk 2005) plus the armor base of its unit row.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct UnitDef {
    pub unit_id: u16,
    pub creo_id: u16,
    pub level: u8,
    pub race: u8,
    /// The creature row's `Flags` byte (chunk 2005, record +0x2B): bit 0 makes the figure
    /// FEMALE, bit 1 UNKILLABLE (creation routine 0x006F6082).
    pub flags: u8,
    /// The creature row's `Scaling` word (percent): the engine stores it in the figure record at
    /// +0x205 at creation (0x006F6082 -> 0x006B6FD0); the draw reads it through 0x007DA4B0
    /// (FIG-STAT-T4 rule 6). 0 for a row without the field.
    pub scaling: u16,
    /// The creature row's `Head` word (chunk 2005): the engine stores it in the figure record at
    /// +180 at creation (0x006F6082 -> 0x006B6B30) and the drawn head mesh is built from it
    /// (FIG-STAT-437). 0 = none (the head table's ids are 1..32).
    pub head: u16,
    /// `Units.ACBase`: the base of the Armor block.
    pub armor_base: u16,
    /// `Units.Type` (record byte 18, "Rangedness"): the class byte the formation's slot pool
    /// sorts by (FORMATION-01-04: most units carry 100, the archers 40; 51 and above is the melee class).
    pub unit_type: u8,
    /// Base words of the attribute blocks the creature row sets, indexed by [`AttributeId`].
    pub bases: [u16; 17],
    /// `(slot, item id)` from the unit-equipment rows, in table order.
    pub equipment: Vec<(u8, u16)>,
}

/// An item's stat words (chunk 2004) in [`AttributeId`] order and its weapon row (chunk 2015).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ItemDef {
    pub stats: [i16; 17],
    pub weapon: Option<Weapon>,
    /// Item subcategory 12 (`ItemType2`, chunk 2003): a bow, crossbow or thrown weapon. Worn in
    /// slot 3 it gives the figure the ranged action (0x006FF9F5; COMBAT-01-09).
    pub ranged_class: bool,
    /// Item subcategory 7: a one-handed weapon. Worn in slot 3 it gives the figure the second
    /// blow, action 0x2711 (0x006FF9F5; COMBAT-01-11).
    pub one_handed: bool,
}

/// Everything figure creation reads from the game data.
#[derive(Clone, Debug, Default)]
pub struct UnitCatalog {
    units: BTreeMap<u16, UnitDef>,
    items: BTreeMap<u16, ItemDef>,
    levels: BTreeMap<u8, LevelRow>,
    /// Weapon-type id -> `Sharpness` (chunk 2063 byte 4, 0x0066EDF0): the share of a physical
    /// blow that is slashing rather than blunt (COMBAT-01-04, RACE-01-02).
    sharpness: BTreeMap<u16, u8>,
    /// Race id -> the race row's `Flags` byte (chunk 2022 byte 9). Bit 0 sets the figure's UNDEAD
    /// flag at creation (0x0066D650 read by 0x006F6082 / 0x0070002E, RACE-01-17).
    race_flags: BTreeMap<u8, u8>,
    /// Mod race -> the shipped race whose engine tables it plays (`EngineRace` of the race
    /// extension table, FACTION-01). A shipped race has no entry.
    engine_races: BTreeMap<u8, u8>,
    /// Prices, requirements and sets of the items (ITEM-01).
    rules: crate::items::ItemCatalog,
    /// The units the merchant table (2041) names: the creation routine marks those with
    /// [`crate::figure::KIND_MERCHANT`] and every other unit with `KIND_UNIT` (FIG-STAT-T5).
    merchants: BTreeSet<u16>,
}

/// Where a chunk-2004 stat word goes: the field name and the block it adds to.
const ITEM_STAT_FIELDS: [(&str, AttributeId); 17] = [
    ("Strength", AttributeId::Strength),
    ("Stamina", AttributeId::Stamina),
    ("Agility", AttributeId::Agility),
    ("Dexterity", AttributeId::Dexterity),
    ("Life", AttributeId::Life),
    ("Charisma", AttributeId::Charisma),
    ("Intelligence", AttributeId::Intelligence),
    ("Wisdom", AttributeId::Wisdom),
    ("Mana", AttributeId::Mana),
    ("AC", AttributeId::Armor),
    ("ResistFire", AttributeId::ResistFire),
    ("ResistIce", AttributeId::ResistIce),
    ("ResistBlackMagic", AttributeId::ResistBlack),
    ("ResistMindMagic", AttributeId::ResistMind),
    ("WalkSpeed", AttributeId::WalkSpeed),
    ("FightSpeed", AttributeId::FightSpeed),
    ("CastSpeed", AttributeId::CastSpeed),
];

/// The chunk-2005 columns that set a block's base at creation, in the creature row's order.
const CREO_FIELDS: [(&str, AttributeId); 14] = [
    ("Agility", AttributeId::Agility),
    ("Charisma", AttributeId::Charisma),
    ("Dexterity", AttributeId::Dexterity),
    ("Intelligence", AttributeId::Intelligence),
    ("Stamina", AttributeId::Stamina),
    ("Strength", AttributeId::Strength),
    ("Wisdom", AttributeId::Wisdom),
    ("ResistFire", AttributeId::ResistFire),
    ("ResistIce", AttributeId::ResistIce),
    ("ResistBlackMagic", AttributeId::ResistBlack),
    ("ResistMindMagic", AttributeId::ResistMind),
    ("WalkSpeed", AttributeId::WalkSpeed),
    ("FightSpeed", AttributeId::FightSpeed),
    ("CastSpeed", AttributeId::CastSpeed),
];

fn slot(id: AttributeId) -> usize {
    id as usize
}

/// The Life base from Stamina (FIG-STAT-04). `hero` is "main character or hero".
pub fn life_base(health_factor: u16, stamina_max: u16, level: u8, hero: bool) -> u16 {
    let f = u32::from(health_factor);
    let sta = u32::from(stamina_max);
    let lvl = u32::from(level);
    if !hero || level < 31 {
        return (f.wrapping_mul(sta) / 100) as u16;
    }
    let off = (lvl * 30).wrapping_sub(900);
    let scale = (lvl - 30) * 14 / 20 + 50;
    let t1 = f.wrapping_sub(1390).wrapping_mul(scale) / 100;
    let t2 = t1.wrapping_sub(off).wrapping_mul(100) / scale;
    (t2.wrapping_add(1390).wrapping_mul(sta) / 100).wrapping_add(off) as u16
}

/// The Mana base from Wisdom (FIG-STAT-04).
pub fn mana_base(mana_factor: u16, wisdom_max: u16) -> u16 {
    (u32::from(mana_factor) * u32::from(wisdom_max) / 100) as u16
}

/// Add an item stat word to a block's Equip, saturating (FIG-STAT-07).
fn add_equip(block: &mut Attribute, delta: i16) {
    block.equip = block.equip.saturating_add(delta);
}

impl UnitCatalog {
    /// A unit row for a test (the catalog is otherwise read from the game data).
    #[cfg(test)]
    pub(crate) fn insert_unit_for_test(&mut self, def: UnitDef) {
        self.units.insert(def.unit_id, def);
    }

    /// Read the unit, creature, equipment, item and experience tables.
    pub fn from_database(db: &Database) -> Self {
        let mut catalog = UnitCatalog {
            rules: crate::items::ItemCatalog::from_database(db),
            ..UnitCatalog::default()
        };
        if let Some(t) = db.table(2048) {
            for r in t.iter() {
                let Some(level) = r.u8("Level") else { continue };
                catalog.levels.insert(
                    level,
                    LevelRow {
                        health_factor: r.u16("HealthFactor").unwrap_or(0),
                        mana_factor: r.u16("ManaFactor").unwrap_or(0),
                        weapon_factor: r.u16("WeaponFactor").unwrap_or(0),
                        armor_factor: r.u16("ArmorFactor").unwrap_or(0),
                        stat_max: r.u8("BaseStatMax").unwrap_or(0),
                    },
                );
            }
        }
        if let Some(t) = db.table(2003) {
            for r in t.iter() {
                let Some(id) = r.u16("ItemID") else { continue };
                let item = catalog.items.entry(id).or_default();
                item.ranged_class = r.u8("ItemType2") == Some(12);
                item.one_handed = r.u8("ItemType2") == Some(7);
            }
        }
        if let Some(t) = db.table(2004) {
            for r in t.iter() {
                let Some(id) = r.u16("ItemID") else { continue };
                let item = catalog.items.entry(id).or_default();
                for (name, block) in ITEM_STAT_FIELDS {
                    if let Some(word) = item.stats.get_mut(slot(block)) {
                        *word = r.i16(name).unwrap_or(0);
                    }
                }
            }
        }
        if let Some(t) = db.table(2015) {
            for r in t.iter() {
                let Some(id) = r.u16("ItemID") else { continue };
                catalog.items.entry(id).or_default().weapon = Some(Weapon {
                    min_damage: r.u16("DamageMin").unwrap_or(0),
                    max_damage: r.u16("DamageMax").unwrap_or(0),
                    min_range: r.u16("RangeMin").unwrap_or(0),
                    max_range: r.u16("RangeMax").unwrap_or(0),
                    speed: r.u16("Speed").unwrap_or(0),
                    kind: r.u16("WeaponType").unwrap_or(0),
                    material: r.u16("WeaponMaterial").unwrap_or(0),
                });
            }
        }
        if let Some(t) = db.table(2063) {
            for r in t.iter() {
                let Some(id) = r.u16("ID") else { continue };
                catalog.sharpness.insert(id, r.u8("Sharpness").unwrap_or(0));
            }
        }
        if let Some(t) = db.table(2022) {
            for r in t.iter() {
                let Some(race) = r.u8("CreoID") else { continue };
                catalog.race_flags.insert(race, r.u8("Flags").unwrap_or(0));
            }
        }
        // The legacy table first, as `RtsCatalog` reads them: the current table's row wins.
        for chunk in [
            crate::rts::catalog::RACE_EXTENSION_LEGACY,
            crate::rts::catalog::RACE_EXTENSION,
        ] {
            let Some(t) = db.table(chunk) else { continue };
            for r in t.iter() {
                let Some(race) = r.u8("Race").filter(|n| !(0..=6).contains(n)) else {
                    continue;
                };
                match r.u8("EngineRace").filter(|e| (1..=6).contains(e)) {
                    Some(engine) => catalog.engine_races.insert(race, engine),
                    None => catalog.engine_races.remove(&race),
                };
            }
        }
        let mut creos: BTreeMap<u16, UnitDef> = BTreeMap::new();
        if let Some(t) = db.table(2005) {
            for r in t.iter() {
                let Some(id) = r.u16("CreoID") else { continue };
                let mut def = UnitDef {
                    creo_id: id,
                    level: r.u16("Level").unwrap_or(0).min(255) as u8,
                    race: r.u8("Race").unwrap_or(0),
                    flags: r.u8("Flags").unwrap_or(0),
                    scaling: r.u16("Scaling").unwrap_or(0),
                    head: r.u16("Head").unwrap_or(0),
                    ..UnitDef::default()
                };
                for (name, block) in CREO_FIELDS {
                    if let Some(base) = def.bases.get_mut(slot(block)) {
                        *base = r.i16(name).unwrap_or(0) as u16;
                    }
                }
                creos.insert(id, def);
            }
        }
        if let Some(t) = db.table(2024) {
            for r in t.iter() {
                let (Some(unit_id), Some(creo_id)) = (r.u16("UnitID"), r.u16("CreoID")) else {
                    continue;
                };
                // A unit with CreoID 0 is a monument production's: its body is the creature
                // the production carries (the race's rune creature, 0x00624FE0), its armour and
                // equipment are the unit's own (`dress_army_unit`).
                let creo = match creos.get(&creo_id) {
                    Some(c) => c.clone(),
                    None if creo_id == 0 => UnitDef::default(),
                    None => continue,
                };
                let mut def = creo;
                def.unit_id = unit_id;
                def.armor_base = r.u16("ACBase").unwrap_or(0);
                def.unit_type = r.u8("Type").unwrap_or(0);
                catalog.units.insert(unit_id, def);
            }
        }
        if let Some(t) = db.table(2025) {
            for r in t.iter() {
                let (Some(unit), Some(slot), Some(item)) =
                    (r.u16("UnitID"), r.u8("SlotType"), r.u16("ItemID"))
                else {
                    continue;
                };
                if let Some(def) = catalog.units.get_mut(&unit) {
                    def.equipment.push((slot, item));
                }
            }
        }
        // The merchant table (2041): the creation routine marks a merchant with kind 17 and every
        // other unit-table figure with 11 (the T-001 trace's first record of every figure,
        // FIG-STAT-T5). The world's rules read the mark (targeting, idle jobs, the HUD).
        if let Some(t) = db.table(2041) {
            for r in t.iter() {
                if let Some(unit) = r.u16("UnitID") {
                    catalog.merchants.insert(unit);
                }
            }
        }
        catalog
    }

    /// The engine's figure kind for a unit-table figure: 17 for a merchant, 11 otherwise
    /// (FIG-STAT-T5). `build_figure` writes it into the new figure's job byte (COMBAT-01-32).
    pub fn kind_of(&self, unit_id: u16) -> u8 {
        if self.merchants.contains(&unit_id) {
            crate::figure::KIND_MERCHANT
        } else {
            crate::figure::KIND_UNIT
        }
    }

    /// FIG-JOB-47: the armour base the place step 0x00700C45 writes through 0x0066EF00 for the
    /// unit row's `ACBase` of `unit` at `level` for a figure of race `race`: the row's armour
    /// times the level's `ArmorFactor` percent (truncated) for the races 0..=6; the row's armour
    /// itself for the others. A mod race counts as the shipped race whose tables it plays
    /// (FACTION-01), so every creator scales a faction's unit alike. A level without a row gives
    /// factor 0. `None` when the unit table has no row for `unit`.
    ///
    /// The kind-12 test of the place step (0x00679F10, a pet or summoned creature) is always
    /// false there: the same step has just written the kind 11 (17 for a merchant) through
    /// 0x006B7110 before it reads the level's factor.
    pub fn placed_armor_base(&self, unit: u16, level: u8, race: u8) -> Option<u16> {
        let def = self.units.get(&unit)?;
        if self.engine_races.get(&race).copied().unwrap_or(race) >= 7 {
            return Some(def.armor_base);
        }
        let share = u32::from(self.level_row(level).armor_factor);
        Some(u16::try_from(u32::from(def.armor_base) * share / 100).unwrap_or(u16::MAX))
    }

    pub fn unit(&self, unit_id: u16) -> Option<&UnitDef> {
        self.units.get(&unit_id)
    }

    /// Every unit row id, ascending.
    pub fn unit_ids(&self) -> impl Iterator<Item = u16> + '_ {
        self.units.keys().copied()
    }

    /// Whether the engine builds a figure for this unit ([`UnitCatalog::build_figure`]): a row
    /// that names a creature (`CreoID != 0`). A unit with `CreoID 0` is a monument production's
    /// body ([`UnitCatalog::dress_army_unit`]) and cannot be spawned on its own, so a spawn
    /// catalogue leaves it out.
    pub fn is_spawnable(&self, unit_id: u16) -> bool {
        self.units.get(&unit_id).is_some_and(|d| d.creo_id != 0)
    }

    pub fn item(&self, item_id: u16) -> Option<&ItemDef> {
        self.items.get(&item_id)
    }

    /// The sharpness of a weapon type (chunk 2063 byte 4, 0x0066EDF0): 0..=100, the share of a
    /// physical blow that is slashing rather than blunt. 0 for a type with no row (RACE-01-02).
    pub fn weapon_sharpness(&self, kind: u16) -> u8 {
        self.sharpness.get(&kind).copied().unwrap_or(0)
    }

    /// A race's `Flags` byte (chunk 2022 byte 9, 0x0066D650). Bit 0 makes its figures UNDEAD
    /// (RACE-01-17). 0 for a race with no row.
    pub fn race_flags(&self, race: u8) -> u8 {
        self.race_flags.get(&race).copied().unwrap_or(0)
    }

    pub fn level_row(&self, level: u8) -> LevelRow {
        self.levels.get(&level).copied().unwrap_or_default()
    }

    pub fn unit_count(&self) -> usize {
        self.units.len()
    }

    /// Re-derive Life and Mana bases from Stamina and Wisdom as they stand (FIG-STAT-04).
    pub fn derive_life_mana(&self, figure: &mut Figure, hero: bool) {
        let row = self.level_row(figure.level);
        let sta = figure.stats.stamina.max();
        let wis = figure.stats.wisdom.max();
        figure.stats.life.base = life_base(row.health_factor, sta, figure.level, hero);
        figure.stats.mana.base = mana_base(row.mana_factor, wis);
    }

    /// The figure the engine creates for `unit_id` (FIG-STAT-06): bases from the creature row, the
    /// armor base from the unit row, worn items applied, Life and Mana derived, weapon block set.
    /// `None` for a unit id that is not in the tables.
    pub fn build_figure(
        &self,
        unit_id: u16,
        cell: Cell,
        owner: u16,
        npc_id: u32,
    ) -> Option<Figure> {
        let level = self.units.get(&unit_id)?.level;
        self.build_figure_at_level(unit_id, level, cell, owner, npc_id)
    }

    /// [`UnitCatalog::build_figure`] with `level` in place of the creature row's own level. The
    /// three upgrade summoners put the player's figure's level into their copy of the creature row
    /// before the figure is made (0x006F6DC9, 0x006F6781, 0x006F7599; RTS-01-37), so life, mana
    /// and the weapon range come from that level's row. Level 0 has no row: all three are 0.
    pub fn build_figure_at_level(
        &self,
        unit_id: u16,
        level: u8,
        cell: Cell,
        owner: u16,
        npc_id: u32,
    ) -> Option<Figure> {
        let def = self.units.get(&unit_id).filter(|d| d.creo_id != 0)?;
        let mut stats = Stats::default();
        for id in AttributeId::ALL {
            if let Some(&base) = def.bases.get(slot(id)) {
                stats.get_mut(id).base = base;
            }
        }
        // FIG-JOB-47 (0x00700C45 with 0x0066EF00): the row's ACBase times the level's
        // ArmorFactor percent for the races 0..=6, the row's ACBase for the others. The race
        // here is the creature row's, the figure's race byte at creation.
        stats.armor.base = self
            .placed_armor_base(unit_id, level, def.race)
            .unwrap_or(def.armor_base);
        // The creature row's Flags byte (chunk 2005 +0x2B): bit 0 is FEMALE, bit 1 UNKILLABLE
        // (creation routine 0x006F6082).
        let mut flags = 0;
        if def.flags & 1 != 0 {
            flags |= figure_flags::FEMALE;
        }
        if def.flags & 2 != 0 {
            flags |= figure_flags::UNKILLABLE;
        }
        // The race row's Flags byte (chunk 2022 byte 9): bit 0 makes the figure UNDEAD
        // (0x0066D650 read by the creation routine 0x006F6082 / 0x0070002E, RACE-01-17).
        if self.race_flags.get(&def.race).is_some_and(|f| f & 1 != 0) {
            flags |= figure_flags::UNDEAD;
        }
        let mut figure = Figure {
            cell,
            destination: cell,
            race: def.race,
            level,
            owner,
            npc_id,
            unit_id,
            // The body's creature row (chunk 2005), the creation's +0x208 (0x006B68D0).
            creature: def.creo_id,
            flags,
            scale: def.scaling,
            head: def.head,
            stats,
            ..Figure::default()
        };
        for &(at, item) in &def.equipment {
            self.wear(&mut figure, at, item);
        }
        self.refresh_set_bonus(&mut figure);
        self.derive_life_mana(&mut figure, false);
        self.arm(&mut figure, true);
        // The creation routine writes the figure kind into the current job's byte +2 (FIG-STAT-T5,
        // COMBAT-01-32): 11 for an ordinary unit-table figure, 17 for a merchant.
        figure.job.task = self.kind_of(unit_id);
        Some(figure)
    }

    /// Dress a monument production's body as the unit `unit_id` whose row names no creature
    /// (CreoID 0): the unit's armour base, type and equipment, then life, mana and weapons from
    /// the body's level. `false` when the table has no such unit.
    pub fn dress_army_unit(&self, figure: &mut Figure, unit_id: u16) -> bool {
        let Some(def) = self.units.get(&unit_id).filter(|d| d.creo_id == 0) else {
            return false;
        };
        figure.unit_id = unit_id;
        figure.scale = def.scaling;
        figure.stats.armor.base = def.armor_base;
        for &(at, item) in &def.equipment {
            self.wear(figure, at, item);
        }
        figure.head = self.units.get(&unit_id).map_or(figure.head, |def| def.head);
        self.refresh_set_bonus(figure);
        self.derive_life_mana(figure, false);
        self.arm(figure, true);
        true
    }

    /// The worn-set stat bonus of `equipment` (0x0062D250, HERO-01-11): the smallest set id of
    /// which at least three pieces are worn, with its percent - 25, or 50 when the set's effect
    /// (chunk 2072) is 1, rune magic. `None` when no set qualifies.
    fn worn_set_stat_bonus(&self, equipment: &[u16; 16]) -> Option<(u8, i32)> {
        let mut count: BTreeMap<u8, u8> = BTreeMap::new();
        for item in equipment.iter().filter(|i| **i != 0) {
            if let Some(set) = self.rules.row(*item).map(|r| r.set).filter(|s| *s != 0) {
                *count.entry(set).or_default() += 1;
            }
        }
        let set = count
            .into_iter()
            .find(|(_, n)| *n > 2)
            .map(|(set, _)| set)?;
        let percent = if self.rules.set_effect(set) == crate::items::set_effect::RUNE_MAGIC {
            50
        } else {
            25
        };
        Some((set, percent))
    }

    /// Add (or, with a negative percent, remove) the set stat bonus of `set` to the Equip words
    /// of the worn items of that set (0x0062D250): each word grows by `word * percent / 100`,
    /// truncating toward zero, on top of the plain word its wear already added.
    fn apply_set_stat_delta(&self, figure: &mut Figure, set: u8, percent: i32) {
        for item in figure.equipment.iter().filter(|i| **i != 0) {
            if self.rules.row(*item).map_or(0, |r| r.set) != set {
                continue;
            }
            let Some(def) = self.items.get(item) else {
                continue;
            };
            for id in AttributeId::ALL {
                let word = i32::from(def.stats.get(slot(id)).copied().unwrap_or(0));
                let delta = i16::try_from(word * percent / 100).unwrap_or(i16::MAX);
                add_equip(figure.stats.get_mut(id), delta);
            }
        }
    }

    /// Put `item` into equipment slot `at` and add its stat words to the Equip of the blocks of
    /// the same name (FIG-STAT-07). A slot outside the table is ignored. The set stat bonus the
    /// change makes or breaks is re-applied around the plain word (0x0062D250, HERO-01-11).
    pub(crate) fn wear(&self, figure: &mut Figure, at: u8, item: u16) {
        if figure.equipment.get(usize::from(at)).is_none() {
            return;
        }
        if let Some((set, percent)) = self.worn_set_stat_bonus(&figure.equipment) {
            self.apply_set_stat_delta(figure, set, -percent);
        }
        if let Some(held) = figure.equipment.get_mut(usize::from(at)) {
            *held = item;
        }
        if let Some(def) = self.items.get(&item) {
            for id in AttributeId::ALL {
                let word = def.stats.get(slot(id)).copied().unwrap_or(0);
                add_equip(figure.stats.get_mut(id), word);
            }
        }
        if let Some((set, percent)) = self.worn_set_stat_bonus(&figure.equipment) {
            self.apply_set_stat_delta(figure, set, percent);
        }
    }

    /// Take the item off equipment slot `at`: its stat words leave the Equip of the blocks they
    /// were added to (FIG-STAT-07). Returns the item (0 when the slot was empty). The set stat
    /// bonus the change breaks is taken off first and a still-qualifying one put back
    /// (0x0062D250, HERO-01-11).
    pub(crate) fn unwear(&self, figure: &mut Figure, at: u8) -> u16 {
        if figure.equipment.get(usize::from(at)).is_none() {
            return 0;
        }
        if let Some((set, percent)) = self.worn_set_stat_bonus(&figure.equipment) {
            self.apply_set_stat_delta(figure, set, -percent);
        }
        let item = figure
            .equipment
            .get_mut(usize::from(at))
            .map_or(0, std::mem::take);
        if let Some(def) = self.items.get(&item) {
            for id in AttributeId::ALL {
                let word = def.stats.get(slot(id)).copied().unwrap_or(0);
                add_equip(figure.stats.get_mut(id), word.saturating_neg());
            }
        }
        if let Some((set, percent)) = self.worn_set_stat_bonus(&figure.equipment) {
            self.apply_set_stat_delta(figure, set, percent);
        }
        item
    }

    /// The hero puts `item` on in slot `at`: the item worn there comes off first (returned, 0
    /// when the slot was empty), the new one's words are added, then Life and Mana are derived
    /// again and the weapon blocks set (FIG-STAT-07: "the caller re-derives life/mana"; the
    /// avatar's damage is not scaled, FIG-STAT-T3). Draft: the engine's equip order of
    /// operations is not read; the result matches creation with the same kit.
    pub fn equip(&self, figure: &mut Figure, at: u8, item: u16) -> u16 {
        let life_max = figure.stats.life.max();
        let mana_max = figure.stats.mana.max();
        let old = self.unwear(figure, at);
        self.wear(figure, at, item);
        self.refresh_set_bonus(figure);
        self.derive_life_mana(figure, true);
        // FIG-STAT-03 (SPELL-01-32): the engine reads the bars' old maxima before the swap and
        // keeps their fraction afterwards (0x006FD5CB calls 0x006B5CD0/0x006B5D50), so a
        // +Stamina item raises the life left by the same percentage, not by the whole maximum.
        figure.stats.life.rescale_used(life_max);
        figure.stats.mana.rescale_used(mana_max);
        self.arm(figure, false);
        old
    }

    /// The item rules (prices, requirements, sets) of the install.
    pub fn item_rules(&self) -> &crate::items::ItemCatalog {
        &self.rules
    }

    /// Work out the set effect the worn items give and keep it on the figure (the engine does it
    /// when a figure is created and when an item is put on or taken off, 0x006FA1A7; ITEM-01-6).
    pub fn refresh_set_bonus(&self, figure: &mut Figure) {
        figure.set_bonus = self.rules.set_bonus(&figure.equipment);
    }

    /// The hero takes off the item in slot `at` (returned; 0 when the slot was empty).
    pub fn unequip(&self, figure: &mut Figure, at: u8) -> u16 {
        let life_max = figure.stats.life.max();
        let mana_max = figure.stats.mana.max();
        let old = self.unwear(figure, at);
        self.refresh_set_bonus(figure);
        self.derive_life_mana(figure, true);
        figure.stats.life.rescale_used(life_max);
        figure.stats.mana.rescale_used(mana_max);
        self.arm(figure, false);
        old
    }

    /// Set the two weapon blocks from the items in the two weapon slots (0x006FF9F5, the refresh
    /// the equip path runs). A unit's damage range is scaled by its level's weapon factor; the
    /// avatar's (`scaled` false) is the item row as it stands [trace T-001: dagger 684 is 2..4 on
    /// the hero, 1..2 scaled].
    ///
    /// **Block 0** is the item in slot 1 (0x006FF9F5): its weapon row copied as it stands. An item
    /// with no damage row - a shield, say - gives a figure of kind 9 (hero) or 10 (avatar) the
    /// bare-hands block 1..=4, and **zeroes** block 0 of every other figure (the block-0 store is
    /// unconditional for a non-zero item id). An **empty** slot 1 leaves the block at what this
    /// refresh starts with - both blocks are cleared first (`0x006AE9C0` at the top of
    /// `0x006FF9F5`), so an empty slot leaves **zeros** for every other kind and the bare-hands
    /// block for the hero/avatar. (r63d melee digest, refuted reading; the clear read r26.)
    ///
    /// **Block 1** is the item in slot 3, but only a one-handed (sub-category 7) or ranged (12)
    /// weapon with a damage row. Anything else there (a shield, a two-handed item, nothing) leaves
    /// block 1 at the zeros of the clear.
    pub(crate) fn arm(&self, figure: &mut Figure, scaled: bool) {
        use crate::figure::{KIND_AVATAR, KIND_HERO};
        // The refresh clears both blocks before it writes them (0x006AE9C0 at the top of
        // 0x006FF9F5): a figure stripped of its weapon loses the band, and the order validator
        // (0x006F85B2) then refuses its attack orders, as the original does.
        figure.melee = Weapon::default();
        figure.ranged = Weapon::default();
        let mut row = self.level_row(figure.level);
        if !scaled {
            row.weapon_factor = 100;
        }
        let melee = self.weapon_in(figure, MELEE_SLOT, row);
        let armed = melee.min_damage != 0 || melee.max_damage != 0;
        if armed {
            figure.melee = melee;
        } else if matches!(figure.job.task, KIND_HERO | KIND_AVATAR) {
            figure.melee = crate::heroes::BARE_HANDS;
        }
        let left = figure
            .equipment
            .get(RANGED_SLOT)
            .and_then(|i| self.items.get(i));
        let has_damage = left.is_some_and(|item| {
            item.weapon
                .is_some_and(|w| w.min_damage != 0 || w.max_damage != 0)
        });
        let one_handed = left.is_some_and(|item| item.one_handed) && has_damage;
        let ranged_class = left.is_some_and(|item| item.ranged_class) && has_damage;
        if one_handed || ranged_class {
            figure.ranged = self.weapon_in(figure, RANGED_SLOT, row);
        }
        figure.dual_wields = one_handed;
        figure.shoots = ranged_class;
    }

    /// Re-arm both weapon blocks at the figure's own level (0x006F7CEE through 0x00700C45): the
    /// `ChangeUnit` rebuild keeps a figure's level when its `ChangeLevel` flag is clear, so the
    /// blocks `build_figure` set at the new row's level must be rebuilt for the kept one. The
    /// engine reads the level (`0x006792B0`), looks the factor up in the experience table
    /// (`0x0066F170`, [`LevelRow::weapon_factor`]) and scales both stat blocks' first two shorts;
    /// ours re-derives both blocks from the worn items, which is the same range (0x006FF9F5 plus
    /// the rescale) and keeps a stale block from surviving a changed kit.
    pub fn rearm(&self, figure: &mut Figure) {
        self.arm(figure, true);
    }

    /// The weapon block of the item in `slot`, its damage range scaled by the level's weapon
    /// factor (percent, truncated). Empty when the slot holds no weapon.
    fn weapon_in(&self, figure: &Figure, at: usize, row: LevelRow) -> Weapon {
        let Some(item) = figure.equipment.get(at).and_then(|i| self.items.get(i)) else {
            return Weapon::default();
        };
        let Some(w) = item.weapon else {
            return Weapon::default();
        };
        let scale = |v: u16| (u32::from(v) * u32::from(row.weapon_factor) / 100) as u16;
        Weapon {
            min_damage: scale(w.min_damage),
            max_damage: scale(w.max_damage),
            ..w
        }
    }
}

impl World {
    /// Create the figure of `unit_id` at `cell` in the lowest free slot (FIG-STAT-T2).
    pub fn spawn_unit(
        &mut self,
        catalog: &UnitCatalog,
        unit_id: u16,
        cell: Cell,
        owner: u16,
        npc_id: u32,
    ) -> Option<u16> {
        let figure = catalog.build_figure(unit_id, cell, owner, npc_id)?;
        let slot = self.free_slot()?;
        self.insert(slot, figure);
        self.start_idle(slot);
        Some(slot)
    }

    /// Place the map's unit placements (chunk 0x0C) as figures, in file order (FIG-STAT-T2).
    /// Placements the engine's loader refuses, outside the map or naming an unknown unit are
    /// skipped. The figure's owner is 0 and its NPC id is the placement's `+8` word; the
    /// placement's clan byte is not the figure owner and is returned beside the slot.
    pub fn populate_from_map(
        &mut self,
        doc: &sf_map::MapDocument,
        catalog: &UnitCatalog,
    ) -> Vec<Placed> {
        self.populate_from_map_with_creatures(doc, catalog, true)
    }

    /// [`World::populate_from_map`] with the map loader's creatures option (0x006FEE78's second
    /// argument, from `0x006FEE78(..., flag +0x74)`): when `creatures` is false the loader
    /// creates a placement only when its unit row is unknown or its race carries the prey bit
    /// (`0x0066DB10`, race Flags bit 2 0x04); every other creature is skipped. In a single free
    /// game the panel hides the Creatures row and uses the created-hero start that passes all
    /// creatures (0x005832D0 writes 1 to GameInfo +0x22C -> 0x00678637 stores 0 at +0xC4A0 ->
    /// flag +0x74 clear); OpenForce builds no Creatures control, so its caller passes true.
    pub fn populate_from_map_with_creatures(
        &mut self,
        doc: &sf_map::MapDocument,
        catalog: &UnitCatalog,
        creatures: bool,
    ) -> Vec<Placed> {
        // The map-object table is a property of the map, not of the unit catalogue, so a world
        // built without one still lets the scripts find its gates and monuments (SCRIPT-02-06).
        if self.map_objects.is_empty() {
            self.map_objects = crate::objects::MapObjectTable::from_map(doc);
        }
        let size = self.grid.size();
        let mut placed = Vec::new();
        for p in &doc.views.objects {
            if p.is_loader_skipped() || p.w0 >= size || p.w1 >= size {
                continue;
            }
            let unit = p.unit_id();
            if !creatures
                && catalog.units.get(&unit).is_some_and(|def| {
                    catalog
                        .race_flags
                        .get(&def.race)
                        .is_some_and(|f| f & crate::race::flags::PREY == 0)
                })
            {
                continue;
            }
            let cell = Cell::new(p.w0, p.w1);
            if let Some(slot) = self.spawn_unit(catalog, unit, cell, 0, u32::from(p.w4)) {
                let clan = p.owner_clan().unwrap_or(0);
                // [trace T-001] the clan byte is the record's +509 on all 164 placements.
                if let Some(f) = self.figure_mut(slot) {
                    f.clan = clan;
                }
                placed.push(Placed { slot, clan });
            }
        }
        // The map's towers stand complete and each has its crew from the first tick (RTS-01-40,
        // trace T-001: the start save holds two tower crews). The crews come after the map's
        // figures so those keep their slots; the records exist by now (init_rts runs first, as the
        // app loads a map). r66: the crews used to be made inside init_rts before its records
        // existed, so no map tower had one.
        self.crew_map_towers();
        // And the same completion pass starts a map mindbreaker's eye (EFFECT-02-10).
        self.start_standing_effects();
        placed
    }
}

/// A figure created from a map placement.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Placed {
    pub slot: u16,
    /// The placement's clan byte (0 = none): an id of the map's clan list (chunk 0x2E).
    pub clan: u8,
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

    /// The refresh clears both weapon blocks before it writes them (0x006AE9C0 at the top of
    /// 0x006FF9F5): a non-hero unit stripped of its weapon loses the band, so the order validator
    /// refuses its attack orders (0x006F85B2) - the original's state, not a stale block.
    #[test]
    fn an_empty_weapon_slot_clears_the_block_instead_of_keeping_it() {
        let mut catalog = UnitCatalog::default();
        catalog.items.insert(
            900,
            ItemDef {
                weapon: Some(Weapon {
                    min_damage: 4,
                    max_damage: 6,
                    min_range: 1,
                    max_range: 1,
                    ..Weapon::default()
                }),
                ..ItemDef::default()
            },
        );
        let mut soldier = Figure {
            job: crate::job::JobRecord {
                task: crate::figure::KIND_UNIT,
                ..crate::job::JobRecord::default()
            },
            ..Figure::default()
        };
        catalog.equip(&mut soldier, MELEE_SLOT as u8, 900);
        assert_eq!((soldier.melee.min_range, soldier.melee.max_range), (1, 1));
        // The item comes off: the block is cleared with the rest of the refresh.
        catalog.unequip(&mut soldier, MELEE_SLOT as u8);
        assert_eq!(soldier.melee, Weapon::default());
        // A hero keeps its fists (0x00679DA0 / 0x005BE500's bare-hands arm).
        let mut hero = Figure {
            job: crate::job::JobRecord {
                task: crate::figure::KIND_HERO,
                ..crate::job::JobRecord::default()
            },
            ..Figure::default()
        };
        catalog.equip(&mut hero, MELEE_SLOT as u8, 900);
        catalog.unequip(&mut hero, MELEE_SLOT as u8);
        assert_eq!(hero.melee, crate::heroes::BARE_HANDS);
    }

    #[test]
    fn wearing_and_taking_off_moves_the_stat_words_and_the_slot() {
        let mut catalog = UnitCatalog::default();
        let mut helmet = ItemDef::default();
        helmet.stats[AttributeId::Armor as usize] = 3;
        let mut cap = ItemDef::default();
        cap.stats[AttributeId::Armor as usize] = 1;
        catalog.items.insert(625, helmet);
        catalog.items.insert(700, cap);
        let mut figure = Figure::default();
        assert_eq!(catalog.equip(&mut figure, 0, 625), 0);
        assert_eq!(figure.equipment[0], 625);
        assert_eq!(figure.stats.armor.equip, 3);
        // A second helmet replaces the first and hands it back.
        assert_eq!(catalog.equip(&mut figure, 0, 700), 625);
        assert_eq!(figure.stats.armor.equip, 1);
        assert_eq!(catalog.unequip(&mut figure, 0), 700);
        assert_eq!((figure.equipment[0], figure.stats.armor.equip), (0, 0));
        assert_eq!(catalog.unequip(&mut figure, 0), 0);
    }

    #[test]
    fn a_three_piece_set_adds_a_quarter_to_its_items_words() {
        // 0x0062D250 (HERO-01-11): the items of a worn set of three or more contribute each
        // word plus a quarter of it; taking a piece off takes the bonus with it.
        let mut catalog = UnitCatalog::default();
        for id in [1001u16, 1002, 1003] {
            let mut def = ItemDef::default();
            def.stats[AttributeId::Armor as usize] = 4;
            def.stats[AttributeId::Strength as usize] = 8;
            catalog.items.insert(id, def);
            catalog.rules.insert_item(
                id,
                crate::items::ItemRow {
                    set: 5,
                    ..crate::items::ItemRow::default()
                },
            );
        }
        catalog
            .rules
            .insert_set(5, crate::items::set_effect::REGENERATION);
        let mut figure = Figure::default();
        catalog.equip(&mut figure, 0, 1001);
        assert_eq!(figure.stats.armor.equip, 4);
        catalog.equip(&mut figure, 2, 1002);
        assert_eq!(figure.stats.armor.equip, 8);
        catalog.equip(&mut figure, 5, 1003);
        // Three pieces: 12 armor plain plus 3, 24 strength plain plus 6.
        assert_eq!(figure.stats.armor.equip, 15);
        assert_eq!(figure.stats.strength.equip, 30);
        catalog.unequip(&mut figure, 5);
        assert_eq!(figure.stats.armor.equip, 8);
        assert_eq!(figure.stats.strength.equip, 16);
        catalog.unequip(&mut figure, 2);
        catalog.unequip(&mut figure, 0);
        assert_eq!(
            (figure.stats.armor.equip, figure.stats.strength.equip),
            (0, 0)
        );
    }

    #[test]
    fn the_rune_magic_set_adds_a_half_and_the_smallest_qualifying_set_wins() {
        // 0x0062D250: effect 1 (rune magic, CDbLocal_vt51 = chunk 2072 `Effect`) doubles the
        // percent to 50, and the count map's first set past two pieces - the smallest id -
        // is the one that grows.
        let mut catalog = UnitCatalog::default();
        let piece = |catalog: &mut UnitCatalog, id: u16, set: u8, armor: i16| {
            let mut def = ItemDef::default();
            def.stats[AttributeId::Armor as usize] = armor;
            catalog.items.insert(id, def);
            catalog.rules.insert_item(
                id,
                crate::items::ItemRow {
                    set,
                    ..crate::items::ItemRow::default()
                },
            );
        };
        for id in [2001u16, 2002, 2003] {
            piece(&mut catalog, id, 9, 10);
        }
        catalog
            .rules
            .insert_set(9, crate::items::set_effect::RUNE_MAGIC);
        let mut figure = Figure::default();
        for (at, id) in [(0u8, 2001u16), (2, 2002), (5, 2003)] {
            catalog.equip(&mut figure, at, id);
        }
        assert_eq!(figure.stats.armor.equip, 45);
        // A smaller qualifying set beside it takes the bonus instead: set 3 (armor 8s) grows
        // by a quarter, the rune-magic pieces fall back to their plain words.
        for id in [3001u16, 3002, 3003] {
            piece(&mut catalog, id, 3, 8);
        }
        catalog
            .rules
            .insert_set(3, crate::items::set_effect::REGENERATION);
        catalog.equip(&mut figure, 4, 3001);
        catalog.equip(&mut figure, 6, 3002);
        catalog.equip(&mut figure, 7, 3003);
        assert_eq!(figure.stats.armor.equip, 30 + 30);
        // A cursed word's quarter truncates toward zero: -7 grows by -1, not -2.
        let mut cursed = UnitCatalog::default();
        for id in [4001u16, 4002, 4003] {
            piece(&mut cursed, id, 4, -7);
        }
        cursed
            .rules
            .insert_set(4, crate::items::set_effect::REGENERATION);
        let mut figure = Figure::default();
        for (at, id) in [(0u8, 4001u16), (2, 4002), (5, 4003)] {
            cursed.equip(&mut figure, at, id);
        }
        assert_eq!(figure.stats.armor.equip, -24);
    }

    #[test]
    fn a_production_unit_without_a_creature_is_dressed_on_the_rune_body() {
        // Units 554..561 (orc, dark elf productions) name CreoID 0: their body is the rune's
        // creature, their armour and weapon the unit's own rows.
        let mut catalog = UnitCatalog::default();
        let sword = ItemDef {
            weapon: Some(Weapon {
                min_damage: 10,
                max_damage: 20,
                speed: 100,
                ..Weapon::default()
            }),
            ..ItemDef::default()
        };
        catalog.items.insert(900, sword);
        catalog.levels.insert(
            15,
            LevelRow {
                weapon_factor: 150,
                ..LevelRow::default()
            },
        );
        catalog.units.insert(
            557,
            UnitDef {
                unit_id: 557,
                armor_base: 7,
                equipment: vec![(MELEE_SLOT as u8, 900)],
                ..UnitDef::default()
            },
        );
        assert!(catalog.build_figure(557, Cell::default(), 1, 0).is_none());
        let mut body = Figure {
            level: 15,
            ..Figure::default()
        };
        assert!(catalog.dress_army_unit(&mut body, 557));
        assert_eq!(body.unit_id, 557);
        assert_eq!(body.stats.armor.base, 7);
        assert_eq!((body.melee.min_damage, body.melee.max_damage), (15, 30));
        assert!(!catalog.dress_army_unit(&mut body, 558));
    }

    #[test]
    fn rearming_both_weapon_blocks_uses_the_figures_own_level() {
        // The `ChangeUnit` rebuild settles the level after `build_figure` armed the blocks, then
        // re-arms (0x00700C45 -> 0x006F7CEE): both blocks carry the kept level's WeaponFactor.
        let mut catalog = UnitCatalog::default();
        let sword = ItemDef {
            weapon: Some(Weapon {
                min_damage: 10,
                max_damage: 20,
                min_range: 1,
                max_range: 1,
                speed: 100,
                kind: 2,
                material: 1,
            }),
            ..ItemDef::default()
        };
        let dagger = ItemDef {
            weapon: Some(Weapon {
                min_damage: 4,
                max_damage: 8,
                min_range: 1,
                max_range: 1,
                speed: 100,
                kind: 2,
                material: 1,
            }),
            one_handed: true,
            ..ItemDef::default()
        };
        catalog.items.insert(900, sword);
        catalog.items.insert(901, dagger);
        catalog.levels.insert(
            1,
            LevelRow {
                health_factor: 100,
                mana_factor: 100,
                weapon_factor: 50,
                ..LevelRow::default()
            },
        );
        catalog.levels.insert(
            10,
            LevelRow {
                health_factor: 100,
                mana_factor: 100,
                weapon_factor: 83,
                ..LevelRow::default()
            },
        );
        catalog.units.insert(
            900,
            UnitDef {
                unit_id: 900,
                creo_id: 5,
                level: 1,
                equipment: vec![(MELEE_SLOT as u8, 900), (RANGED_SLOT as u8, 901)],
                ..UnitDef::default()
            },
        );
        let mut figure = catalog
            .build_figure(900, Cell::default(), 1, 0)
            .expect("the row makes a figure");
        // The row's level 1 (50 %): 10..20 is 5..10, 4..8 is 2..4.
        assert_eq!((figure.melee.min_damage, figure.melee.max_damage), (5, 10));
        assert_eq!((figure.ranged.min_damage, figure.ranged.max_damage), (2, 4));
        // The kept level 10 (83 %): both blocks are rebuilt for it, the row's other words stay.
        figure.level = 10;
        catalog.rearm(&mut figure);
        assert_eq!((figure.melee.min_damage, figure.melee.max_damage), (8, 16));
        assert_eq!((figure.ranged.min_damage, figure.ranged.max_damage), (3, 6));
        assert_eq!(
            figure.melee.min_range, 1,
            "the rest of the weapon row is copied"
        );
        assert_eq!(figure.melee.kind, 2);
    }

    #[test]
    fn the_slot_of_an_item_follows_its_sub_category() {
        assert_eq!(equip_slots(1), &[0]);
        assert_eq!(equip_slots(6), &[4, 6]);
        assert_eq!(equip_slots(7), &[1]);
        assert_eq!(equip_slots(9), &[3]);
        assert!(equip_slots(13).is_empty());
    }

    #[test]
    fn life_and_mana_follow_the_level_factors() {
        // FIG-STAT-04 vectors: level 1 (100, 100), level 2 (128, 108).
        assert_eq!(life_base(100, 25, 1, false), 25);
        assert_eq!(mana_base(100, 40), 40);
        assert_eq!(life_base(128, 25, 2, false), 32);
        assert_eq!(mana_base(108, 40), 43);
        // The hero curve below level 31 is the plain product; at 31 it bends.
        assert_eq!(life_base(356, 100, 10, true), 356);
        assert_eq!(life_base(1467, 100, 31, true), 1436);
        assert_eq!(life_base(1467, 100, 31, false), 1467);
    }

    /// FIG-JOB-47 (0x00700C45's tail with 0x0066EF00): the races 0..=6 take the row's armour
    /// times the level's ArmorFactor percent, the others the row's armour; build_figure and
    /// build_figure_at_level apply it with the creature row's race at the level asked for.
    #[test]
    fn the_placed_armour_base_is_the_rows_armour_times_the_levels_share() {
        let mut catalog = UnitCatalog::default();
        for (level, armor_factor) in [(1u8, 20u16), (5, 40), (10, 70), (20, 135)] {
            catalog.levels.insert(
                level,
                LevelRow {
                    armor_factor,
                    ..LevelRow::default()
                },
            );
        }
        catalog.units.insert(
            100,
            UnitDef {
                unit_id: 100,
                creo_id: 5,
                level: 10,
                race: 1,
                armor_base: 100,
                ..UnitDef::default()
            },
        );
        catalog.units.insert(
            101,
            UnitDef {
                unit_id: 101,
                creo_id: 6,
                level: 10,
                race: 8,
                armor_base: 100,
                ..UnitDef::default()
            },
        );
        assert_eq!(catalog.placed_armor_base(100, 1, 1), Some(20));
        assert_eq!(catalog.placed_armor_base(100, 5, 1), Some(40));
        assert_eq!(catalog.placed_armor_base(100, 10, 1), Some(70));
        assert_eq!(catalog.placed_armor_base(100, 20, 1), Some(135));
        // A level without a row: ArmorFactor 0 (0x0066EF00 answers 0).
        assert_eq!(catalog.placed_armor_base(100, 2, 1), Some(0));
        // Race 7 and above: the row's armour itself.
        assert_eq!(catalog.placed_armor_base(100, 10, 7), Some(100));
        assert_eq!(catalog.placed_armor_base(101, 10, 8), Some(100));
        assert_eq!(catalog.placed_armor_base(999, 10, 1), None);
        // A mod race takes the share of the shipped race whose tables it plays.
        assert_eq!(catalog.placed_armor_base(100, 10, 200), Some(100));
        catalog.engine_races.insert(200, 1);
        assert_eq!(catalog.placed_armor_base(100, 10, 200), Some(70));
        // build_figure scales by the unit row's creature race at the figure's level.
        let f = catalog.build_figure(100, Cell::default(), 0, 0).unwrap();
        assert_eq!((f.level, f.stats.armor.base), (10, 70));
        let wolf = catalog.build_figure(101, Cell::default(), 0, 0).unwrap();
        assert_eq!(wolf.stats.armor.base, 100);
        // Another level (a tower crew at its owner's avatar level) takes that level's share.
        let f20 = catalog
            .build_figure_at_level(100, 20, Cell::default(), 0, 0)
            .unwrap();
        assert_eq!(f20.stats.armor.base, 135);
    }

    /// RACE-01-20 with FIG-JOB-47: a rank-up raises level and rank and re-derives Life and
    /// Mana at the full level; armour and weapon stay at the creation level. Unit 1238 at
    /// creation level 7 has armour 200 * 55 / 100 = 110; at level 12 (rank 5) it keeps 110
    /// while Life follows level 12.
    #[test]
    fn a_dwarf_rank_up_leaves_armour_and_weapon_at_the_creation_level() {
        let mut w = World::new(
            crate::map::MapGrid::flat(16),
            crate::JobTable::from_millis(&[]),
        );
        let mut catalog = UnitCatalog::default();
        for (level, health_factor, armor_factor) in [(7u8, 300u16, 55u16), (12, 500, 80)] {
            catalog.levels.insert(
                level,
                LevelRow {
                    health_factor,
                    armor_factor,
                    ..LevelRow::default()
                },
            );
        }
        catalog.units.insert(
            1238,
            UnitDef {
                unit_id: 1238,
                level: 7,
                race: 2,
                armor_base: 200,
                ..UnitDef::default()
            },
        );
        let armour = catalog.placed_armor_base(1238, 7, 2).unwrap();
        assert_eq!(armour, 110);
        w.units = Some(std::sync::Arc::new(catalog));
        let mut killer = Figure {
            race: 2,
            unit_id: 1238,
            owner: 1,
            level: 7,
            cell: Cell::new(4, 4),
            ..Figure::default()
        };
        killer.job.task = 11;
        killer.stats.get_mut(AttributeId::Stamina).base = 25;
        killer.stats.get_mut(AttributeId::Wisdom).base = 25;
        killer.stats.armor.base = armour;
        killer.melee.max_damage = 7;
        let victim = Figure {
            race: 5,
            unit_id: 200,
            owner: 0,
            level: 5,
            cell: Cell::new(6, 4),
            ..Figure::default()
        };
        w.insert(1, killer);
        w.insert(2, victim);
        for _ in 0..5 {
            w.race_kill_rewards(2, 1);
        }
        let f = w.figure(1).unwrap();
        assert_eq!((f.level, f.dwarf_rank), (12, 5));
        assert_eq!(f.stats.armor.base, 110, "armour at the creation level");
        assert_eq!(f.melee.max_damage, 7, "weapon at the creation level");
        // Life at the full level 12: 500 * (25 + 0) / 100 = 125.
        assert_eq!(f.stats.life.base, 125);
    }

    /// The map loader's creatures option (0x006FEE78 flag +0x74): with the flag set only a
    /// placement whose race carries the prey bit stays (0x0066DB10 = race Flags bit 2, 0x04),
    /// besides an unknown unit row; with the flag clear every placement is created.
    #[test]
    fn creatures_off_keeps_only_prey_races_and_unknown_unit_rows() {
        let mut catalog = UnitCatalog::default();
        catalog.race_flags.insert(5, 0);
        catalog.race_flags.insert(6, crate::race::flags::PREY);
        for (unit, race) in [(10u16, 5u8), (11, 6)] {
            catalog.units.insert(
                unit,
                UnitDef {
                    unit_id: unit,
                    creo_id: u16::from(race),
                    race,
                    ..UnitDef::default()
                },
            );
        }
        let mut doc = sf_map::MapDocument::default();
        let placement = |x: u16, unit: u16| sf_map::ObjectPlacement {
            w0: x,
            w1: 5,
            w2: 0,
            w3: unit,
            w4: 0,
            w5: 0,
            tail: vec![0],
        };
        doc.views.objects.push(placement(5, 10));
        doc.views.objects.push(placement(6, 11));
        doc.views.objects.push(placement(7, 12));
        let world = || {
            World::new(
                crate::map::MapGrid::flat(32),
                crate::job::JobTable::from_millis(&[]),
            )
        };
        let mut all = world();
        let placed = all.populate_from_map_with_creatures(&doc, &catalog, true);
        assert_eq!(
            placed.len(),
            2,
            "the known units are created, the unknown skipped"
        );
        let mut filtered = world();
        let placed = filtered.populate_from_map_with_creatures(&doc, &catalog, false);
        assert_eq!(
            placed.len(),
            1,
            "only the prey race survives the creatures-off flag"
        );
        assert_eq!(placed[0].slot, 1);
        assert_eq!(filtered.figure(1).unwrap().unit_id, 11);
    }
}
