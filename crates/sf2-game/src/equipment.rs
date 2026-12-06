// SPDX-License-Identifier: GPL-3.0-or-later
//! Equipment (`SF2-HEROES-A-EQUIP`): seven slots, what a chunk-9001 item adds to the pools, and
//! the pool block of an avatar or hero (`SF2-HEROES-A-STATS`).
//!
//! The block is `max = base + equip` (plus the buffs spells add): the base is the unit record's
//! own numbers plus the learned skill nodes, the equip summand the sum of the worn items
//! (`src: 0x007C6850 [decomp]`). Generated items (an entry whose item id is 0) have their values
//! computed from tables that are not reduced: they are **not worn** here.

use std::collections::{BTreeMap, BTreeSet};

use sf2_data::items::Item;
use sf2_data::tables::StartingEquipment;
use sf2_data::LayerStack;

use crate::skills::SkillTable;

/// The chunk of the equipment items.
pub const ITEM_CHUNK: u16 = 9001;

/// The seven slots: 1 helmet, 2 amulet, 3 and 4 rings, 5 off hand, 6 main hand, 7 chest
/// (`SF2-DB-ITEM`).
pub const SLOTS: std::ops::RangeInclusive<u8> = 1..=7;

/// What a pool block holds, one number per pool.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Pools {
    /// Health.
    pub health: u32,
    /// Mana.
    pub mana: u32,
    /// Armour.
    pub armour: u32,
}

impl Pools {
    /// Add another, saturating.
    pub fn add(&mut self, other: Pools) {
        self.health = self.health.saturating_add(other.health);
        self.mana = self.mana.saturating_add(other.mana);
        self.armour = self.armour.saturating_add(other.armour);
    }
}

/// Base and equip summand of the three pools.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct StatBlock {
    /// The record's numbers plus the learned skills.
    pub base: Pools,
    /// The worn items.
    pub equip: Pools,
}

/// The pool numbers and the class byte of one hand-placed equipment item.
///
/// The three values are the first three `u16` after the id and the class byte (`src: 0x0071B650
/// [decomp]`, read through `sf2_data::items::Item::pool_values`, `SF2-DB-FIELD-9001`); the class
/// byte names what the item is (`SF2-DB-ITEM`) and therefore the equipment slots it goes in.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ItemRow {
    /// The class byte: 1 helmet, 2 amulet, 3 ring, 4 body armour, 5 one-handed weapon, 6
    /// two-handed weapon, 7 ranged weapon, 8 shield, 9 paired weapon, 10 staff.
    pub kind: u8,
    /// The armour an item adds (`0x0071BAC0`).
    pub armour: u16,
    /// The health an item adds (`0x0071BBB0`).
    pub health: u16,
    /// The mana an item adds (`0x0071BBE0`).
    pub mana: u16,
}

impl ItemRow {
    /// The three pool summands of the item, as the stat block carries them.
    #[must_use]
    pub fn pools(&self) -> Pools {
        Pools {
            health: u32::from(self.health),
            mana: u32::from(self.mana),
            armour: u32::from(self.armour),
        }
    }

    /// The equipment slots this class may be worn in, the preferred one first (`SF2-DB-ITEM`: the
    /// shipped starting equipment pairs slot 1 with class 1, slot 2 with 2, slots 3/4 with 3,
    /// slot 7 with 4, the off hand with classes 7/8/9 and the main hand with 5/6/9/10). A class
    /// outside that pairing goes in no slot.
    #[must_use]
    pub fn slots(&self) -> &'static [u8] {
        match self.kind {
            1 => &[1],
            2 => &[2],
            3 => &[3, 4],
            4 => &[7],
            5 | 6 | 10 => &[6],
            7 | 8 => &[5],
            // A paired weapon is carried in either hand; the main hand is asked first.
            9 => &[6, 5],
            _ => &[],
        }
    }
}

/// The pool numbers and class of every equipment item: the first three `u16` after the id and the
/// class byte are armour, health and mana (`src: 0x0071B650 [decomp]`, `0x0071BAC0`, `0x0071BBB0`,
/// `0x0071BBE0`).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ItemTable {
    rows: BTreeMap<u32, ItemRow>,
}

impl ItemTable {
    /// Read chunk 9001, naming the fields through `sf2_data`'s item view (`SF2-DB-ITEM`).
    #[must_use]
    pub fn from_stack(stack: &LayerStack) -> Self {
        let mut table = Self::default();
        for resolved in stack.iter_chunk(ITEM_CHUNK) {
            let Some(item) = Item::equipment(resolved.record) else {
                continue;
            };
            let (Some(id), Some(kind), Some((armour, health, mana))) =
                (item.id(), item.kind(), item.pool_values())
            else {
                continue;
            };
            table.insert(
                id,
                ItemRow {
                    kind: u8::try_from(kind).unwrap_or(0),
                    armour,
                    health,
                    mana,
                },
            );
        }
        table
    }

    /// Add or replace a row.
    pub fn insert(&mut self, id: u32, values: ItemRow) {
        self.rows.insert(id, values);
    }

    /// One item's class byte and numbers.
    #[must_use]
    pub fn get(&self, id: u32) -> Option<ItemRow> {
        self.rows.get(&id).copied()
    }

    /// One item's three pool summands.
    #[must_use]
    pub fn pools(&self, id: u32) -> Option<Pools> {
        self.rows.get(&id).map(ItemRow::pools)
    }

    /// How many items there are.
    #[must_use]
    pub fn len(&self) -> usize {
        self.rows.len()
    }

    /// Is the table empty?
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty()
    }
}

/// What one figure wears: slot to equipment item id.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Equipment {
    pub(crate) slots: BTreeMap<u8, u32>,
}

impl Equipment {
    /// The starting equipment of an avatar or hero record. Entries outside the seven slots and
    /// generated items (item id 0) are left out.
    #[must_use]
    pub fn starting(entries: &[StartingEquipment]) -> Self {
        let mut worn = Self::default();
        for entry in entries {
            if let Ok(slot) = u8::try_from(entry.slot) {
                if !entry.is_generated() {
                    worn.put(slot, entry.item);
                }
            }
        }
        worn
    }

    /// Wear `item` in `slot`; gives back what was there. A slot outside 1..7 is refused.
    pub fn put(&mut self, slot: u8, item: u32) -> Option<u32> {
        if !SLOTS.contains(&slot) {
            return None;
        }
        self.slots.insert(slot, item)
    }

    /// Take off what is in `slot`.
    pub fn take(&mut self, slot: u8) -> Option<u32> {
        self.slots.remove(&slot)
    }

    /// The item in `slot`.
    #[must_use]
    pub fn item(&self, slot: u8) -> Option<u32> {
        self.slots.get(&slot).copied()
    }

    /// `(slot, item)` in slot order.
    pub fn worn(&self) -> impl Iterator<Item = (u8, u32)> + '_ {
        self.slots.iter().map(|(slot, item)| (*slot, *item))
    }

    /// How many slots wear this item.
    #[must_use]
    pub fn count_of(&self, item: u32) -> usize {
        self.slots.values().filter(|&&worn| worn == item).count()
    }

    /// The slot to put a class's item in: the first free slot of the class's pairing, else the
    /// preferred one (what it then displaces goes back to the store). `None` for a class with no
    /// slot.
    #[must_use]
    pub fn slot_for(&self, row: &ItemRow) -> Option<u8> {
        let slots = row.slots();
        slots
            .iter()
            .copied()
            .find(|slot| !self.slots.contains_key(slot))
            .or_else(|| slots.first().copied())
    }
}

/// The pool block (`src: 0x007C6850 [decomp]`): the record's numbers without any level factor,
/// plus every learned skill node, as the base; the worn items as the equip summand. The factor the
/// builder applies to a hand item of two descriptor kinds is not settled and not applied.
#[must_use]
pub fn stat_block(
    record: Pools,
    skills: &SkillTable,
    learned: &BTreeSet<u32>,
    items: &ItemTable,
    worn: &Equipment,
) -> StatBlock {
    let mut block = StatBlock {
        base: record,
        equip: Pools::default(),
    };
    for skill in learned {
        if let Some(row) = skills.get(*skill) {
            block.base.add(Pools {
                health: u32::from(row.health),
                mana: u32::from(row.mana),
                armour: u32::from(row.armour),
            });
        }
    }
    for (_, item) in worn.worn() {
        if let Some(values) = items.pools(item) {
            block.equip.add(values);
        }
    }
    block
}

crate::codec::codec_struct!(Pools {
    health,
    mana,
    armour
});
crate::codec::codec_struct!(Equipment { slots });

#[cfg(test)]
mod tests {
    use super::*;
    use crate::skills::SkillRow;

    #[test]
    fn the_block_is_record_and_skills_as_base_and_items_as_equip() {
        let mut skills = SkillTable::default();
        skills.insert(SkillRow {
            id: 5,
            parent: 0,
            armour: 0,
            health: 500,
            mana: 500,
            required: 0,
        });
        let mut items = ItemTable::default();
        items.insert(
            172,
            ItemRow {
                kind: 5,
                armour: 0,
                health: 10,
                mana: 10,
            },
        );
        items.insert(
            173,
            ItemRow {
                kind: 4,
                armour: 10,
                health: 100,
                mana: 100,
            },
        );
        let mut worn = Equipment::default();
        assert_eq!(worn.put(6, 172), None);
        assert_eq!(worn.put(7, 173), None);
        assert_eq!(worn.put(8, 173), None);
        assert_eq!(worn.item(8), None, "there is no eighth slot");
        let block = stat_block(
            Pools::default(),
            &skills,
            &BTreeSet::from([5]),
            &items,
            &worn,
        );
        assert_eq!(
            (block.base.health, block.base.mana, block.base.armour),
            (500, 500, 0)
        );
        assert_eq!(
            (block.equip.health, block.equip.mana, block.equip.armour),
            (110, 110, 10)
        );
    }

    #[test]
    fn the_class_byte_names_the_slots_and_the_first_free_one_is_taken() {
        let row = |kind: u8| ItemRow {
            kind,
            ..ItemRow::default()
        };
        // Every paired class of `SF2-DB-ITEM`, measured over the shipped starting equipment.
        assert_eq!(row(1).slots(), &[1]);
        assert_eq!(row(2).slots(), &[2]);
        assert_eq!(row(3).slots(), &[3, 4]);
        assert_eq!(row(4).slots(), &[7]);
        assert_eq!(row(5).slots(), &[6]);
        assert_eq!(row(6).slots(), &[6]);
        assert_eq!(row(7).slots(), &[5]);
        assert_eq!(row(8).slots(), &[5]);
        assert_eq!(row(9).slots(), &[6, 5]);
        assert_eq!(row(10).slots(), &[6]);
        assert_eq!(row(0).slots(), &[] as &[u8]);
        assert_eq!(row(11).slots(), &[] as &[u8]);

        // A ring takes the free ring slot, then the first one (which it displaces).
        let mut worn = Equipment::default();
        assert_eq!(worn.slot_for(&row(3)), Some(3));
        assert_eq!(worn.put(3, 19), None);
        assert_eq!(worn.slot_for(&row(3)), Some(4));
        assert_eq!(worn.put(4, 20), None);
        assert_eq!(worn.slot_for(&row(3)), Some(3));
        // A paired weapon asks the main hand first, then the off hand.
        assert_eq!(worn.slot_for(&row(9)), Some(6));
        assert_eq!(worn.put(6, 30), None);
        assert_eq!(worn.slot_for(&row(9)), Some(5));
        // A class with no slot has none.
        assert_eq!(worn.slot_for(&row(0)), None);
    }

    #[test]
    fn the_three_pool_values_are_armour_health_mana() {
        let row = ItemRow {
            kind: 4,
            armour: 10,
            health: 100,
            mana: 100,
        };
        let pools = row.pools();
        assert_eq!(
            (pools.armour, pools.health, pools.mana),
            (10, 100, 100),
            "the 9001 order is armour, health, mana (item 173, SF2-DB-FIELD-9001)"
        );
    }
}
