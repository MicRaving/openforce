// SPDX-License-Identifier: GPL-3.0-or-later
//! Chunk 9049, `CResUnitHero`: the campaign heroes (`docs/spec/SF2-DB.md` SF2-DB-ITEM).
//!
//! The record is the [`UnitShare`] and then the part this class adds — its own version byte, the
//! look (a chunk 9013 id), the free skill points, the companion mark, a narrow and a wide string,
//! the starting-equipment list and two 12-byte lists (`src: 0x00729740`). Offsets of that part
//! count from its own first byte.
//!
//! The starting-equipment list is the one the equipment slots are read from: `u16 slot, u32 item
//! id, 14 B` per entry, slot 1 helmet, 2 amulet, 3/4 the rings, 5 the off hand, 6 the main hand, 7
//! the chest, and an entry whose item id is 0 carries a generated item's spec in its 14 bytes
//! instead (`SF2-DB-ITEM`, `SF2-DB-ITEM-GENERATED`).
//!
//! The first 12-byte list is the hero's `(order, skill, automatic)` rows: the automatic walk
//! `src: 0x007cb8f0` learns every row whose third word is non-zero, in order
//! (`SF2-HEROES-A-HEROADD`). The second list is the spell manager's rows, still unnamed.

use crate::items::EquipmentSlot;
use crate::plan::Record;

use super::unit::UnitShare;
use super::{blob_at, list_at, str_at, u16_at, u32_at, u8_at, wstr_at};

/// One starting-equipment entry: the slot, the item and the 14 bytes after it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StartingEquipment {
    /// The equipment slot (1…7; see [`EquipmentSlot`]).
    pub slot: u16,
    /// The item's id in chunk 9001. 0 means the 14 bytes carry a generated item's spec, whose
    /// meaning is still open (`SF2-DB-ITEM-GENERATED`).
    pub item: u32,
    /// The 14 bytes the loader reads after the id, unchanged.
    pub spec: Vec<u8>,
}

impl StartingEquipment {
    /// The slot as an [`EquipmentSlot`], or `None` for a number outside 1…7.
    #[must_use]
    pub fn equipment_slot(&self) -> Option<EquipmentSlot> {
        EquipmentSlot::from_number(self.slot)
    }

    /// Whether this entry carries a generated item's spec instead of an item id.
    #[must_use]
    pub fn is_generated(&self) -> bool {
        self.item == 0
    }
}

/// One `(order, skill, automatic)` row of a hero record's first 12-byte list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SkillRow {
    /// The order the automatic walk visits the rows in (`0x007cb8f0`).
    pub order: u32,
    /// The skill's id in chunk 9027.
    pub skill: u32,
    /// Non-zero: the automatic walk learns the row as soon as the hero holds a free point; 0: it
    /// waits for a non-zero `+0x90` word the hero's constructor leaves at 0 (`SF2-HEROES-A-HEROADD`).
    pub automatic: u32,
}

pub(crate) fn starting_equipment(entries: &[Vec<crate::plan::Value>]) -> Vec<StartingEquipment> {
    entries
        .iter()
        .map(|entry| StartingEquipment {
            slot: u16_at(entry, 0).unwrap_or(0),
            item: u32_at(entry, 1).unwrap_or(0),
            spec: blob_at(entry, 2).unwrap_or(&[]).to_vec(),
        })
        .collect()
}

/// The part 9049 reads after the share.
#[derive(Debug, Clone, Copy)]
pub struct Hero<'a> {
    share: UnitShare<'a>,
    tail: &'a [crate::plan::Value],
}

impl<'a> Hero<'a> {
    /// The hero view of a decoded 9049 record, or `None` when it does not carry this shape.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        let share = UnitShare::of(record)?;
        let tail = record.fields.get(1..)?;
        // `u8 version, u16, u8, u32, str, wstr, list, list (12 B), list (12 B)`.
        match (
            tail.first(),
            str_at(tail, 4),
            wstr_at(tail, 5),
            list_at(tail, 6),
        ) {
            (Some(crate::plan::Value::U8(_)), Some(_), Some(_), Some(_)) if tail.len() >= 9 => {
                Some(Self { share, tail })
            }
            _ => None,
        }
    }

    /// The record's unit base share.
    #[must_use]
    pub fn share(&self) -> UnitShare<'a> {
        self.share
    }

    /// The version byte this class checks (`+0x00`; 4 in every shipped record).
    #[must_use]
    pub fn version(&self) -> Option<u8> {
        u8_at(self.tail, 0)
    }

    /// The look: the head record's id in chunk 9013 (`+0x01`; object `+0x158`).
    ///
    /// `0x007ccaa0` streams it into the RPG data's head slot (`0x007c5120`) like the avatar's
    /// (`SF2-HEROES-A-HEROADD`, `SF2-HEROES-A-AVATAR`).
    #[must_use]
    pub fn look(&self) -> Option<u16> {
        u16_at(self.tail, 1)
    }

    /// The free skill points the record adds to the new hero's level (`+0x03`; object `+0x15a`;
    /// getter `0x007295a0`, added by `0x007ccaa0`).
    #[must_use]
    pub fn starting_skill_points(&self) -> Option<u8> {
        u8_at(self.tail, 2)
    }

    /// The companion mark (`+0x04`; object `+0x15c`; getter `0x0071e1c0`).
    ///
    /// Non-zero lets `0x007ccaa0` put the hero in party slots 5..6 instead of 0..4
    /// (`SF2-HEROES-A-PARTY`); it is 1 for `Nightsong`, `Kor` and `Ur` and 0 for every other
    /// shipped hero.
    #[must_use]
    pub fn companion_mark(&self) -> Option<u32> {
        u32_at(self.tail, 3)
    }

    /// The character template the hero is built from (`+0x08`; e.g. `HeroBor`, `CoopAdventurer1`).
    #[must_use]
    pub fn template(&self) -> Option<&'a str> {
        str_at(self.tail, 4)
    }

    /// The hero's default name (the wide string after the template; e.g. `Bor`, `Nightsong`).
    #[must_use]
    pub fn name(&self) -> Option<&'a str> {
        wstr_at(self.tail, 5)
    }

    /// The hero's starting equipment, in database order.
    #[must_use]
    pub fn starting_equipment(&self) -> Vec<StartingEquipment> {
        list_at(self.tail, 6)
            .map(starting_equipment)
            .unwrap_or_default()
    }

    /// The `(order, skill, automatic)` rows the automatic walk visits (`0x00729c90`).
    #[must_use]
    pub fn skill_rows(&self) -> Vec<SkillRow> {
        triples(self.tail, 7)
            .into_iter()
            .map(|[order, skill, automatic]| SkillRow {
                order,
                skill,
                automatic,
            })
            .collect()
    }

    /// The spell manager's rows after the skill rows (`0x0072d610`): three words per entry, none
    /// named, and their record offset varies with the equipment list.
    #[must_use]
    pub fn spell_rows(&self) -> Vec<[u32; 3]> {
        triples(self.tail, 8)
    }

    /// The old name of [`Hero::look`], kept for `sf2-render`.
    #[doc(hidden)]
    #[must_use]
    pub fn unknown_0x01(&self) -> Option<u16> {
        self.look()
    }
}

/// The three words of every 12-byte entry (`0x00729c90` / `0x0072d610`).
pub(crate) fn triples(fields: &[crate::plan::Value], at: usize) -> Vec<[u32; 3]> {
    let Some(entries) = list_at(fields, at) else {
        return Vec::new();
    };
    entries
        .iter()
        .map(|entry| {
            [
                u32_at(entry, 0).unwrap_or(0),
                u32_at(entry, 1).unwrap_or(0),
                u32_at(entry, 2).unwrap_or(0),
            ]
        })
        .collect()
}
#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::Hero;
    use crate::items::EquipmentSlot;
    use crate::plan::{Record, Value};
    use crate::tables::unit::tests_support::share;

    fn record() -> Record {
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: None,
            fields: vec![
                Value::Group(share(3)),
                Value::U8(4),
                Value::U16(66),
                Value::U8(0),
                Value::U32(0),
                Value::Str("HeroBor".into()),
                Value::WStr("Bor".into()),
                Value::List(vec![
                    vec![Value::U16(2), Value::U32(7), Value::Blob(vec![0; 14])],
                    vec![Value::U16(6), Value::U32(257), Value::Blob(vec![1; 14])],
                ]),
                Value::List(vec![vec![Value::U32(1), Value::U32(5), Value::U32(1)]]),
                Value::List(Vec::new()),
            ],
        }
    }

    #[test]
    fn names_the_template_name_and_starting_equipment() {
        let record = record();
        let hero = Hero::of(&record).expect("a hero record");
        assert_eq!(hero.share().id(), Some(72));
        assert_eq!(hero.version(), Some(4));
        assert_eq!(hero.look(), Some(66));
        assert_eq!(hero.starting_skill_points(), Some(0));
        assert_eq!(hero.companion_mark(), Some(0));
        assert_eq!(hero.template(), Some("HeroBor"));
        assert_eq!(hero.name(), Some("Bor"));
        let items = hero.starting_equipment();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].slot, 2);
        assert_eq!(items[0].equipment_slot(), Some(EquipmentSlot::Amulet));
        assert_eq!(items[0].item, 7);
        assert!(!items[0].is_generated());
        assert_eq!(items[1].equipment_slot(), Some(EquipmentSlot::MainHand));
        assert_eq!(items[1].spec.len(), 14);
        let rows = hero.skill_rows();
        assert_eq!(
            rows,
            vec![super::SkillRow {
                order: 1,
                skill: 5,
                automatic: 1
            }]
        );
        assert_eq!(hero.spell_rows(), Vec::<[u32; 3]>::new());
    }

    #[test]
    fn an_entry_with_item_zero_carries_the_generated_spec() {
        let mut record = record();
        if let Some(Value::List(entries)) = record.fields.get_mut(7) {
            if let Some(entry) = entries.first_mut() {
                if let Some(item) = entry.get_mut(1) {
                    *item = Value::U32(0);
                }
            }
        }
        let hero = Hero::of(&record).expect("a hero record");
        let items = hero.starting_equipment();
        assert!(items[0].is_generated());
        assert_eq!(items[0].spec.len(), 14);
    }
}
