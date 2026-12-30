// SPDX-License-Identifier: GPL-3.0-or-later
//! Item rules beyond loot: prices, equip requirements and item sets (ITEM-01).
//!
//! The item table (chunk 2003) carries the two merchant prices and the set an item belongs to;
//! chunk 2017 the skills an item asks of its wearer; chunk 2072 the effect a set gives.
//!
//! - ITEM-01-1: the two prices of an item row ([`ItemRow::paid`] and [`ItemRow::asked`]).
//! - ITEM-01-5: [`ItemCatalog::requirements_met`], the engine's equip check.
//! - ITEM-01-6/-7: [`ItemCatalog::set_bonus`], the one set effect a figure wears.

use std::collections::BTreeMap;

use sf_data::Database;

/// Item flag bits of chunk 2003 `Flags` that rules beyond loot read.
pub mod flags {
    /// Stacks in the backpack (0x0064F1C0; no row of the shipped table has it).
    pub const STACKABLE: u8 = 0x01;
    /// Only one may be owned (0x00625550 refuses a second; no row has it).
    pub const LORE: u8 = 0x02;
    /// Every skill row of the requirements must be met, not just one (`CDbLocal` slot +0xC0,
    /// 0x00649890: bit 4 of the flags byte).
    pub const ALL_REQUIREMENTS: u8 = 0x10;
    /// A quest item: the memorise handler refuses a spell item that has it (`CDbLocal` slot
    /// +0xC8, 0x00649950: bit 2 of the flags byte; no spell row has it).
    pub const QUEST: u8 = 0x04;
}

/// One row of the item table, as far as the item rules need it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ItemRow {
    /// `ItemType1`, the category.
    pub kind: u8,
    /// `ItemType2`, the sub-category.
    pub kind2: u8,
    pub flags: u8,
    /// `MerchantPurchasePrice`: copper a merchant pays for the item before his rate (record bytes
    /// 13..17; the price the player is paid, 0x00625550's twin 0x0062A610 reads it).
    pub paid: u32,
    /// `MerchantSalesPrice`: copper a merchant asks before his rate (record bytes 17..21).
    pub asked: u32,
    /// `SetID`: the set the item belongs to, 0 for none (record byte 21).
    pub set: u8,
    /// `CreoID` (record byte 6): the creature a rune or its board item stands for, 0 for none.
    pub creo: u16,
}

/// Whether a character whose creature has this `EquipMode` (chunk 2005 byte 0x2E, 0x00668760)
/// may use an item of `ItemType2` `kind2` at all: the class gate the hero path of the item check
/// 0x009BCC30 runs before the requirement rows (ITEM-01-5). Mode 3 refuses everything, mode 2 the
/// armour it cannot wear (the table 0x009BCFCC: 1 helm, 2 shirt, 3 trousers, 9 shield, 10 robe,
/// 11 whole body); every other mode passes. The avatar is not asked.
pub fn creature_may_use(equip_mode: u8, kind2: u8) -> bool {
    match equip_mode {
        3 => false,
        2 => !matches!(kind2, 1..=3 | 9..=11),
        _ => true,
    }
}

/// One requirement row of an item (chunk 2017): `skill == 0` with `sub == 0` is a hero level.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Requirement {
    pub skill: u8,
    pub sub: u8,
    pub level: u8,
}

/// The ability slots a hero has: ten `{skill, specialisation, level}` triples.
pub const ABILITY_SLOTS: usize = 10;

/// `ItemType1` of an item that can be worn (the equip command 0x0062AB90 requires it for every
/// worn page).
pub const EQUIPMENT_CATEGORY: u8 = 1;

/// The item tables the item rules read.
#[derive(Clone, Debug, Default)]
pub struct ItemCatalog {
    rows: BTreeMap<u16, ItemRow>,
    requirements: BTreeMap<u16, Vec<Requirement>>,
    /// Set id -> effect id (chunk 2072).
    set_effects: BTreeMap<u8, u8>,
    /// Item -> the item it becomes when installed (chunk 2013: a spell scroll's spell).
    changes: BTreeMap<u16, u16>,
}

impl ItemCatalog {
    /// Read chunks 2003 (items), 2017 (requirements), 2072 (sets) and 2013 (item changes).
    pub fn from_database(db: &Database) -> Self {
        let mut c = ItemCatalog::default();
        if let Some(t) = db.table(2003) {
            for r in t.iter() {
                let Some(id) = r.u16("ItemID") else { continue };
                c.rows.insert(
                    id,
                    ItemRow {
                        kind: r.u8("ItemType1").unwrap_or(0),
                        kind2: r.u8("ItemType2").unwrap_or(0),
                        flags: r.u8("Flags").unwrap_or(0),
                        paid: r.u32("MerchantPurchasePrice").unwrap_or(0),
                        asked: r.u32("MerchantSalesPrice").unwrap_or(0),
                        set: r.u8("SetID").unwrap_or(0),
                        creo: r.u16("CreoID").unwrap_or(0),
                    },
                );
            }
        }
        if let Some(t) = db.table(2017) {
            for r in t.iter() {
                let Some(id) = r.u16("ItemID") else { continue };
                c.requirements.entry(id).or_default().push(Requirement {
                    skill: r.u8("SkillMajorID").unwrap_or(0),
                    sub: r.u8("SkillMinorID").unwrap_or(0),
                    level: r.u8("SkillLevel").unwrap_or(0),
                });
            }
        }
        if let Some(t) = db.table(2072) {
            for r in t.iter() {
                if let (Some(set), Some(effect)) = (r.u8("SetID"), r.u8("Effect")) {
                    c.set_effects.insert(set, effect);
                }
            }
        }
        if let Some(t) = db.table(2013) {
            for r in t.iter() {
                if let (Some(from), Some(to)) = (r.u16("ItemID"), r.u16("NewItemID")) {
                    c.changes.insert(from, to);
                }
            }
        }
        c
    }

    pub fn insert_item(&mut self, id: u16, row: ItemRow) {
        self.rows.insert(id, row);
    }

    pub fn insert_requirement(&mut self, item: u16, req: Requirement) {
        self.requirements.entry(item).or_default().push(req);
    }

    pub fn insert_set(&mut self, set: u8, effect: u8) {
        self.set_effects.insert(set, effect);
    }

    pub fn insert_change(&mut self, from: u16, to: u16) {
        self.changes.insert(from, to);
    }

    pub fn row(&self, item: u16) -> Option<&ItemRow> {
        self.rows.get(&item)
    }

    /// The creature an item stands for (`CreoID`, chunk 2003); `None` for a plain item.
    pub fn creature(&self, item: u16) -> Option<u16> {
        self.rows.get(&item).map(|r| r.creo).filter(|c| *c != 0)
    }

    /// The requirement rows of an item (empty: it asks nothing).
    pub fn requirements(&self, item: u16) -> &[Requirement] {
        self.requirements.get(&item).map_or(&[], Vec::as_slice)
    }

    /// The item an item becomes when installed or converted (chunk 2013).
    pub fn changed(&self, item: u16) -> Option<u16> {
        self.changes.get(&item).copied()
    }

    /// The effect a set gives (chunk 2072), 0 for an unknown set.
    pub fn set_effect(&self, set: u8) -> u8 {
        self.set_effects.get(&set).copied().unwrap_or(0)
    }

    /// Whether a drop of `item` on the worn slot `at` (the character window's seven: 0 helm,
    /// 1 right weapon, 2 chest, 3 left weapon, 4 ring, 5 legs, 6 ring) is a legal equip: the equip
    /// command 0x0062AB90's inner switch (r63, item 9). The page is a worn page (2..8) and the
    /// item's category (`ItemType1`, category 1 = equipment) must be equipment; then the
    /// sub-category (`ItemType2`) must be one the destination slot takes:
    ///
    /// | slot | takes |
    /// |---|---|
    /// | 0 helm | 1 |
    /// | 1 right hand | 7, 8 (one- and two-handed weapons) |
    /// | 2 chest | 2 (shirt), 10 (robe) - **not** 11 (whole body) |
    /// | 3 left hand | 7, 9, 12 (one-handed weapon, shield, ranged weapon) |
    /// | 4 and 6 rings | 6 |
    /// | 5 legs | 3 |
    ///
    /// So a second one-handed weapon goes into the left hand (dual wielding), while a shield in
    /// the right hand is refused (slot 1 does not take 9), and a shirt and trousers fit together
    /// (slots 2 and 5). Alliance items (13) fit no slot. The engine answers a mismatch with no
    /// move (the answer 0x1F4D, reason 13). An item the tables do not know is not checked (it
    /// cannot be drawn or worn either).
    pub fn equip_slot_accepts(&self, item: u16, at: u8) -> bool {
        let Some(row) = self.rows.get(&item) else {
            return true;
        };
        if row.kind != EQUIPMENT_CATEGORY {
            return false;
        }
        match at {
            0 => row.kind2 == 1,
            1 => matches!(row.kind2, 7 | 8),
            2 => matches!(row.kind2, 2 | 10),
            3 => matches!(row.kind2, 7 | 9 | 12),
            4 | 6 => row.kind2 == 6,
            5 => row.kind2 == 3,
            _ => false,
        }
    }

    /// The other worn slot an equip of `item` on slot `at` empties (the equip command
    /// 0x0062AB90's knock-on moves; the taken item goes to the backpack): a two-hander (sub-category
    /// 8) on the right hand takes the left-hand item off; an item on the left hand takes a
    /// two-hander off the right; a robe (10) on the chest takes the legs' item off and trousers (3)
    /// on the legs take a robe off the chest. `worn` is the figure's worn set (16 words). Returns
    /// the slot and the item it holds, only when that slot is occupied.
    pub fn equip_knock_on(&self, item: u16, at: u8, worn: &[u16]) -> Option<(u8, u16)> {
        let kind2 = |i: u16| self.rows.get(&i).map(|r| r.kind2);
        let held = |slot: u8| worn.get(usize::from(slot)).copied().filter(|i| *i != 0);
        let other = match (at, kind2(item)?) {
            (1, 8) => 3,
            (3, _) if held(1).and_then(kind2) == Some(8) => 1,
            (2, 10) => 5,
            (5, _) if held(2).and_then(kind2) == Some(10) => 2,
            _ => return None,
        };
        held(other).map(|i| (other, i))
    }

    /// Whether a hero of `level` with the ability `slots` may use `item` (the equip check,
    /// `Eng_figure_EquipCheck` 0x00624230; ITEM-01-5).
    ///
    /// An item without requirement rows is free for all. With rows, two modes by the item's
    /// flag bit 4 ([`flags::ALL_REQUIREMENTS`]): without it **one** row is enough (a skill row
    /// needs a slot of the same skill and specialisation at the row's level or more; a level row
    /// `{0, 0, n}` needs `level >= n`), with it **every** skill row must be met by the first slot
    /// of its skill and specialisation, and level rows are not asked.
    pub fn requirements_met(&self, item: u16, level: u8, slots: &[[u8; 3]]) -> bool {
        let rows = self.requirements(item);
        if rows.is_empty() {
            return true;
        }
        let slots = slots.get(..ABILITY_SLOTS).unwrap_or(slots);
        let slot_of = |r: &Requirement| {
            slots
                .iter()
                .find(|s| s[0] == r.skill && s[1] == r.sub)
                .copied()
        };
        let all = self
            .rows
            .get(&item)
            .is_some_and(|i| i.flags & flags::ALL_REQUIREMENTS != 0);
        if all {
            rows.iter()
                .filter(|r| r.skill != 0)
                .all(|r| slot_of(r).is_some_and(|s| s[2] >= r.level))
        } else {
            rows.iter().any(|r| {
                if r.skill != 0 {
                    slots
                        .iter()
                        .any(|s| s[0] == r.skill && s[1] == r.sub && s[2] >= r.level)
                } else {
                    r.sub == 0 && r.level != 0 && level >= r.level
                }
            })
        }
    }

    /// The set effect a figure wearing `equipment` (sixteen item words) has: the effect of the
    /// highest-numbered set of which at least three pieces are worn, 0 when no set qualifies
    /// (`Eng_figure_RefreshItemSetBonus` 0x006FA1A7; ITEM-01-6).
    pub fn set_bonus(&self, equipment: &[u16]) -> u8 {
        let mut count: BTreeMap<u8, u8> = BTreeMap::new();
        for item in equipment.iter().take(16).filter(|i| **i != 0) {
            if let Some(set) = self.rows.get(item).map(|r| r.set).filter(|s| *s != 0) {
                *count.entry(set).or_default() += 1;
            }
        }
        let mut bonus = 0;
        for (set, n) in count {
            if n > 2 {
                bonus = self.set_effect(set);
            }
        }
        bonus
    }
}

/// The effects of item sets (chunk 2072 `Effect`; ITEM-01-7).
pub mod set_effect {
    /// "Rune magic": the stat words of the worn set's items count +50 % instead of the +25 %
    /// every set of three or more pieces gives (0x0062D250, HERO-01-11).
    pub const RUNE_MAGIC: u8 = 1;
    /// Life and Mana regeneration +50 % (0x00701642, 0x0070174D).
    pub const REGENERATION: u8 = 2;
    /// An enemy melee attacker hits himself (`Eng_figure_OnHit` 0x006E0B00, read at 0x006E0C86).
    pub const COUNTERATTACK: u8 = 3;
    /// A melee blow does triple damage (0x006E0B00, read at 0x006E134F).
    pub const MELEE_CRITICAL: u8 = 4;
    /// A ranged blow does quadruple damage (0x006E0B00, read at 0x006E194E).
    pub const RANGED_CRITICAL: u8 = 5;
    /// Spells except auras cost 20 % less mana (0x006E7170).
    pub const SPELL_COST: u8 = 6;
    /// Auras cost 33 % less mana (0x006E7170).
    pub const AURA_COST: u8 = 7;
    /// A damage spell does double damage (the damage handlers, 0x0072E8FB and 24 more).
    pub const SPELL_CRITICAL: u8 = 8;
    /// A healing spell heals double (0x0073C1E9, 0x0073C377, 0x00746E0E, 0x00749941).
    pub const HEALING: u8 = 9;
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

    /// The table of 0x009BCFCC, and the modes that never reach it.
    #[test]
    fn a_creatures_equip_mode_gates_the_item() {
        let refused: Vec<u8> = (0..=20).filter(|k| !creature_may_use(2, *k)).collect();
        assert_eq!(refused, [1, 2, 3, 9, 10, 11]);
        assert!((0..=20).all(|k| creature_may_use(0, k) && creature_may_use(1, k)));
        assert!((0..=20).all(|k| !creature_may_use(3, k)));
    }

    /// Item 9: the equip command's slot table (0x0062AB90). A shield on the right hand is
    /// refused, on the left it is taken; a one-handed weapon goes into either hand (dual
    /// wielding); shirt and trousers fit together; a whole-body robe (11) fits no slot; a
    /// non-equipment item fits none.
    #[test]
    fn the_equip_command_takes_only_its_own_sub_categories_per_slot() {
        let mut c = ItemCatalog::default();
        let mut worn = |id: u16, kind: u8, kind2: u8| {
            c.insert_item(
                id,
                ItemRow {
                    kind,
                    kind2,
                    ..ItemRow::default()
                },
            );
        };
        worn(1, 1, 1); // helm
        worn(2, 1, 2); // shirt
        worn(3, 1, 3); // trousers
        worn(4, 1, 6); // ring
        worn(5, 1, 7); // one-handed weapon
        worn(6, 1, 8); // two-handed weapon
        worn(7, 1, 9); // shield
        worn(8, 1, 10); // robe
        worn(9, 1, 11); // whole body
        worn(10, 1, 12); // ranged weapon
        worn(11, 1, 13); // alliance
        worn(12, 2, 0); // a hero rune (category 2 Creo), not equipment
        assert!(c.equip_slot_accepts(1, 0));
        assert!(!c.equip_slot_accepts(1, 1));
        assert!(c.equip_slot_accepts(2, 2) && c.equip_slot_accepts(3, 5));
        assert!(c.equip_slot_accepts(4, 4) && c.equip_slot_accepts(4, 6));
        assert!(!c.equip_slot_accepts(4, 5));
        // Either hand takes a one-handed weapon; the right hand refuses a shield, the left takes
        // both a shield and a ranged weapon, and a two-handed weapon only the right.
        assert!(c.equip_slot_accepts(5, 1) && c.equip_slot_accepts(5, 3));
        assert!(!c.equip_slot_accepts(7, 1) && c.equip_slot_accepts(7, 3));
        assert!(c.equip_slot_accepts(10, 3) && !c.equip_slot_accepts(10, 1));
        assert!(c.equip_slot_accepts(6, 1) && !c.equip_slot_accepts(6, 3));
        assert!(c.equip_slot_accepts(8, 2));
        assert!(!c.equip_slot_accepts(9, 2), "whole body fits no slot");
        for at in 0..=6 {
            assert!(!c.equip_slot_accepts(11, at), "alliance fits no slot");
            assert!(!c.equip_slot_accepts(12, at), "a rune is not equipment");
        }
        assert!(!c.equip_slot_accepts(2, 7), "seven slots, no eighth");
    }

    fn catalog() -> ItemCatalog {
        let mut c = ItemCatalog::default();
        let item = |flags, set| ItemRow {
            flags,
            set,
            ..ItemRow::default()
        };
        // 1: a level 8 item; 2: three schools as alternatives; 3: all of two skills; 4..6: set 3.
        c.insert_item(1, item(0, 0));
        c.insert_requirement(
            1,
            Requirement {
                skill: 0,
                sub: 0,
                level: 8,
            },
        );
        c.insert_item(2, item(0, 0));
        for school in 4..=6 {
            c.insert_requirement(
                2,
                Requirement {
                    skill: school,
                    sub: 0,
                    level: 5,
                },
            );
        }
        c.insert_item(3, item(flags::ALL_REQUIREMENTS, 0));
        for (skill, level) in [(1, 10), (2, 8)] {
            c.insert_requirement(
                3,
                Requirement {
                    skill,
                    sub: 0,
                    level,
                },
            );
        }
        for id in 4..=6 {
            c.insert_item(id, item(0, 3));
        }
        c.insert_item(7, item(0, 9));
        c.insert_set(3, 6);
        c.insert_set(9, 2);
        c
    }

    #[test]
    fn an_item_without_rows_is_free() {
        assert!(catalog().requirements_met(99, 1, &[]));
    }

    #[test]
    fn a_level_row_asks_the_hero_level() {
        let c = catalog();
        assert!(!c.requirements_met(1, 7, &[]));
        assert!(c.requirements_met(1, 8, &[]));
    }

    #[test]
    fn any_one_row_is_enough_without_the_all_flag() {
        let c = catalog();
        let slots = [[5, 0, 5], [255, 255, 255]];
        assert!(c.requirements_met(2, 1, &slots));
        let low = [[5, 0, 4]];
        assert!(!c.requirements_met(2, 1, &low));
        assert!(!c.requirements_met(2, 1, &[[1, 0, 9]]));
    }

    #[test]
    fn the_all_flag_asks_every_skill_row_and_none_of_the_levels() {
        let c = catalog();
        let both = [[1, 0, 10], [2, 0, 9]];
        assert!(c.requirements_met(3, 1, &both));
        assert!(!c.requirements_met(3, 1, &[[1, 0, 10]]));
        assert!(!c.requirements_met(3, 1, &[[1, 0, 10], [2, 0, 7]]));
    }

    #[test]
    fn three_pieces_of_a_set_give_its_effect_and_two_do_not() {
        let c = catalog();
        let mut worn = [0u16; 16];
        worn[0] = 4;
        worn[2] = 5;
        assert_eq!(c.set_bonus(&worn), 0);
        worn[5] = 6;
        assert_eq!(c.set_bonus(&worn), 6);
        // The highest qualifying set wins when two do.
        worn[1] = 7;
        worn[3] = 7;
        worn[4] = 7;
        assert_eq!(c.set_bonus(&worn), 2);
    }
}
