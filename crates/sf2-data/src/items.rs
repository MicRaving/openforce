// SPDX-License-Identifier: GPL-3.0-or-later
//! The item tables: what a hero wears and wields (`docs/spec/SF2-DB.md` SF2-DB-ITEM).
//!
//! Two chunks hold items, each in its own id space and its own `CResMain` map:
//!
//! * chunk `0x2329` = 9001, `CResItemEquipment` (`ItemEquipmentGet`): hand-placed equipment, ids
//!   1…887 in the base database and 888…1229 in the addon, with no id in both (`SF2-DB-OVERLAY`);
//! * chunk `0x2346` = 9030, `CResItemGenericBase` (`ItemGenericBaseGet`): the base of a generated
//!   item, ids 72…320 base and 322…1320 addon - a **different** id space, so id 72 is the
//!   equipment "Starblade" in 9001 and the generic "Knife" in 9030.
//!
//! A hero's starting equipment (chunk 9049, `SF2-DB-HERO`) names an item id per equipment slot;
//! the shipped heroes reference the **equipment** table, and an entry whose id is 0 carries a
//! generated item's spec in its 14 trailing bytes instead (`SF2-DB-ITEM-GENERATED`, open).
//!
//! The model list is what `sf2-assets`' assembly needs: per entry a word, the slot the model hangs
//! on, the gender it is for and the path. Slot 5 is the **body** (the chest armour is the whole
//! body, one per gender); slot 1 is a hand item whose hand comes from the *equipment* slot
//! (5 off hand → left, 6 main hand → right); every other number is an attachment slot of the
//! body's `.ams` (7/8 hands, 9 head, 10 shield, 14/15 shoulders, 30/31 bracers).
//!
//! ```
//! # use sf2_data::items::{EquipmentSlot, Item};
//! # use sf2_data::plan::{Record, Value};
//! let record = Record { index: 0, offset: 0, len: 0, version: Some(3), fields: vec![
//!     Value::U32(9), Value::U8(4), Value::U16(10), Value::U16(72), Value::U16(48),
//!     Value::U32(1.0_f32.to_bits()), Value::U16(1), Value::U32(0), Value::U32(30),
//!     Value::U32(60), Value::U8(0), Value::Str("base/gfx/ui/icon".into()),
//!     Value::Str("Chest".into()), Value::Str("Armour".into()), Value::Str("Cloth".into()),
//!     Value::List(Vec::new()), Value::Group(vec![Value::U8(1), Value::List(Vec::new())]),
//!     Value::List(vec![vec![
//!         Value::U32(33), Value::U8(5), Value::U8(0),
//!         Value::Str("base/gfx/figures/hero/figure_hero_male_body".into()), Value::Str(String::new()),
//!     ]]),
//!     Value::List(Vec::new()),
//! ]};
//! let item = Item::equipment(&record).expect("an equipment record");
//! assert_eq!(item.id(), Some(9));
//! assert_eq!(item.name(), Some("Chest"));
//! assert_eq!(item.models()[0].slot, 5);
//! assert_eq!(EquipmentSlot::from_number(6), Some(EquipmentSlot::MainHand));
//! ```

use crate::plan::{Record, Value};

/// The model slot of the body (the chest armour replaces it).
pub const MODEL_SLOT_BODY: u8 = 5;
/// The model slot of a hand item: the hand is the *equipment* slot's (5 off, 6 main).
pub const MODEL_SLOT_HAND_ITEM: u8 = 1;

/// Which of the two item chunks a record belongs to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Family {
    /// Chunk 9001, `CResItemEquipment`.
    Equipment,
    /// Chunk 9030, `CResItemGenericBase`.
    Generic,
}

/// One model an item puts on the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ItemModel {
    /// The entry's leading word (the same value on both gender models of a body); not named.
    pub word: u32,
    /// The slot the model hangs on (`SF2-DB-ITEM` for the numbers).
    pub slot: u8,
    /// 0 male, 1 female (the two body models of a chest piece are the only pair the shipped data
    /// carries).
    pub gender: u8,
    /// The model path without extension, e.g. `base/gfx/figures/hero/weapon_hero_1h_dagger`.
    pub model: String,
}

impl ItemModel {
    /// Whether the model is the body itself (slot 5), not an attachment.
    #[must_use]
    pub fn is_body(&self) -> bool {
        self.slot == MODEL_SLOT_BODY
    }

    /// The `.ams` attachment this model hangs on when the item is worn in `equipment`.
    ///
    /// A hand item (slot 1) takes its hand from the equipment slot; the body (slot 5) is not an
    /// attachment and returns `None`; every other slot is its own attachment number.
    #[must_use]
    pub fn attachment(&self, equipment: EquipmentSlot) -> Option<u16> {
        match self.slot {
            MODEL_SLOT_BODY => None,
            MODEL_SLOT_HAND_ITEM => equipment.hand_attachment(),
            slot => Some(u16::from(slot)),
        }
    }
}

/// The three pool values of a generated-item base (chunk 9030), before its prefix and suffix are
/// applied.
///
/// The getters that sum a generated item into the equip pool read these three floats
/// (`src: 0x00729d50` armour, `0x00729e60` health, `0x00729ec0` mana, through `0x0071af30`,
/// `0x0071af80`, `0x0072d790`); the exact formula that turns them plus the prefix/suffix into an
/// integer is still open (`SF2-HEROES-A-EQUIP`, `SF2-DB-ITEM-GENERATED`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GenericPools {
    /// The base armour (object `+0x14`, the third `u32` after the class byte).
    pub armour: f32,
    /// The base health (object `+0x0c`, the first `u32` after the class byte).
    pub health: f32,
    /// The base mana (object `+0x10`, the second `u32` after the class byte).
    pub mana: f32,
}

/// The slot a hero wears an item in (chunk 9049's starting-equipment entries, `SF2-DB-HERO`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EquipmentSlot {
    /// 1: the helmet.
    Helmet,
    /// 2: the amulet.
    Amulet,
    /// 3: the first ring.
    Ring1,
    /// 4: the second ring.
    Ring2,
    /// 5: the off hand.
    OffHand,
    /// 6: the main hand.
    MainHand,
    /// 7: the chest (body armour).
    Chest,
}

impl EquipmentSlot {
    /// The slot a starting-equipment entry names, or `None` for a number outside 1…7.
    #[must_use]
    pub fn from_number(number: u16) -> Option<Self> {
        Some(match number {
            1 => Self::Helmet,
            2 => Self::Amulet,
            3 => Self::Ring1,
            4 => Self::Ring2,
            5 => Self::OffHand,
            6 => Self::MainHand,
            7 => Self::Chest,
            _ => return None,
        })
    }

    /// The number the database writes for this slot.
    #[must_use]
    pub fn number(self) -> u8 {
        match self {
            Self::Helmet => 1,
            Self::Amulet => 2,
            Self::Ring1 => 3,
            Self::Ring2 => 4,
            Self::OffHand => 5,
            Self::MainHand => 6,
            Self::Chest => 7,
        }
    }

    /// The `.ams` attachment a hand item (model slot 1) hangs on: the off hand's left palm (7) or
    /// the main hand's right palm (8). `None` for the slots that hold no hand item.
    #[must_use]
    pub fn hand_attachment(self) -> Option<u16> {
        match self {
            Self::OffHand => Some(7),
            Self::MainHand => Some(8),
            _ => None,
        }
    }
}

/// Where a field sits in one family's record (the two plans place the same fields differently).
#[derive(Debug, Clone, Copy)]
struct Layout {
    kind_at: usize,
    icon_at: usize,
    name_at: usize,
    category_at: usize,
    subcategory_at: usize,
    models_at: usize,
}

const EQUIPMENT_V3: Layout = Layout {
    kind_at: 1,
    icon_at: 11,
    name_at: 12,
    category_at: 13,
    subcategory_at: 14,
    models_at: 17,
};

/// The PAK copy's version 2 reads the same fields without the trailing byte, so every string and
/// the model list sits one field earlier (`SF2-DB-ITEM`).
const EQUIPMENT_V2: Layout = Layout {
    kind_at: 1,
    icon_at: 10,
    name_at: 11,
    category_at: 12,
    subcategory_at: 13,
    models_at: 16,
};

const GENERIC_V7: Layout = Layout {
    kind_at: 1,
    icon_at: 14,
    name_at: 15,
    category_at: 16,
    subcategory_at: 17,
    models_at: 19,
};

/// Version 6 reads no trailing byte, so the four strings and the model list are one field earlier.
const GENERIC_V6: Layout = Layout {
    kind_at: 1,
    icon_at: 13,
    name_at: 14,
    category_at: 15,
    subcategory_at: 16,
    models_at: 18,
};

/// The named fields of one item record.
#[derive(Debug, Clone, Copy)]
pub struct Item<'a> {
    inner: &'a [Value],
    family: Family,
    layout: &'static Layout,
}

impl<'a> Item<'a> {
    /// The record as an equipment item (chunk 9001), or `None` when it does not carry that shape.
    #[must_use]
    pub fn equipment(record: &'a Record) -> Option<Self> {
        Self::of(record, Family::Equipment)
    }

    /// The record as a generic-base item (chunk 9030), or `None` when it does not carry that shape.
    #[must_use]
    pub fn generic(record: &'a Record) -> Option<Self> {
        Self::of(record, Family::Generic)
    }

    fn of(record: &'a Record, family: Family) -> Option<Self> {
        // The two item tables each keep an older version that the loaders still accept; the version
        // byte decides where the strings and the model list sit (SF2-DB-ITEM).
        let layout = match (family, record.version) {
            (Family::Equipment, Some(2)) => &EQUIPMENT_V2,
            (Family::Equipment, _) => &EQUIPMENT_V3,
            (Family::Generic, Some(6)) => &GENERIC_V6,
            (Family::Generic, _) => &GENERIC_V7,
        };
        let inner = record.fields.as_slice();
        // The id, the four strings and the model list are the fields this view reads; a record of
        // another chunk would not have them in these places.
        match (
            inner.first(),
            inner.get(layout.icon_at),
            inner.get(layout.models_at),
        ) {
            (Some(Value::U32(_)), Some(Value::Str(_)), Some(Value::List(_))) => {}
            _ => return None,
        }
        Some(Self {
            inner,
            family,
            layout,
        })
    }

    fn u32_at(&self, at: usize) -> Option<u32> {
        match self.inner.get(at) {
            Some(Value::U32(v)) => Some(*v),
            _ => None,
        }
    }

    fn u8_at(&self, at: usize) -> Option<u8> {
        match self.inner.get(at) {
            Some(Value::U8(v)) => Some(*v),
            _ => None,
        }
    }

    fn u16_at(&self, at: usize) -> Option<u16> {
        match self.inner.get(at) {
            Some(Value::U16(v)) => Some(*v),
            _ => None,
        }
    }

    fn str_at(&self, at: usize) -> Option<&'a str> {
        match self.inner.get(at) {
            Some(Value::Str(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    /// Which table the record came from.
    #[must_use]
    pub fn family(&self) -> Family {
        self.family
    }

    /// The item id, unique within its table.
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        self.u32_at(0)
    }

    /// The class word the record opens with, after the version byte.
    ///
    /// The equipment table uses 1 helmet, 2 amulet, 3 ring, 4 body armour, 5 one-handed weapon,
    /// 6 two-handed weapon, 7 ranged weapon, 8 shield, 9 paired weapon, 10 staff - each number
    /// measured against the model slot and the names its records carry. The generic table numbers
    /// its own classes (1 melee one-handed, 2 ranged, 3 armour, 4 robe, 5 helmet, ...).
    #[must_use]
    pub fn kind(&self) -> Option<u32> {
        self.u32_at(self.layout.kind_at)
            .or_else(|| self.u8_at(self.layout.kind_at).map(u32::from))
    }

    /// The icon path (`base/gfx/ui/icon/items/...`).
    #[must_use]
    pub fn icon_path(&self) -> Option<&'a str> {
        self.str_at(self.layout.icon_at)
    }

    /// The item's name.
    #[must_use]
    pub fn name(&self) -> Option<&'a str> {
        self.str_at(self.layout.name_at)
    }

    /// The item's category string (e.g. `Weapon`, `Armour`, `Hero_Start_Equipment`).
    #[must_use]
    pub fn category(&self) -> Option<&'a str> {
        self.str_at(self.layout.category_at)
    }

    /// The item's subcategory string (e.g. `1H Sword`, `Cloth`, `P312 Magnet Stones`).
    #[must_use]
    pub fn subcategory(&self) -> Option<&'a str> {
        self.str_at(self.layout.subcategory_at)
    }

    /// The armour, health and mana a hand-placed (9001) item adds, in that order.
    ///
    /// `CResItemEquipment::Load` (`src: 0x0071b650`) writes the record's first three `u16` after
    /// the id and the class byte to object `+0x44`/`+0x46`/`+0x48`; `0x007c6850` asks
    /// `0x0071b5c0`/`0x0071b5d0`/`0x0071b5e0` for them and sums them into the equip pool
    /// (`SF2-HEROES-A-EQUIP`: item 173 body armour = 10 armour / 100 health / 100 mana, item 172
    /// weapon = 0 / 10 / 10). `None` for a generated-item base - [`Item::generic_pools`] reads that
    /// table's floats.
    #[must_use]
    pub fn pool_values(&self) -> Option<(u16, u16, u16)> {
        if self.family != Family::Equipment {
            return None;
        }
        let armour = self.u16_at(2)?;
        let health = self.u16_at(3)?;
        let mana = self.u16_at(4)?;
        Some((armour, health, mana))
    }

    /// The three float bases of a generated-item base (9030); `None` for a hand-placed item.
    #[must_use]
    pub fn generic_pools(&self) -> Option<GenericPools> {
        if self.family != Family::Generic {
            return None;
        }
        Some(GenericPools {
            armour: self.f32_at(5)?,
            health: self.f32_at(3)?,
            mana: self.f32_at(4)?,
        })
    }

    fn f32_at(&self, at: usize) -> Option<f32> {
        self.u32_at(at).map(f32::from_bits)
    }

    /// Every model the item puts on the body, in database order.
    #[must_use]
    pub fn models(&self) -> Vec<ItemModel> {
        let Some(Value::List(entries)) = self.inner.get(self.layout.models_at) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| ItemModel {
                word: match entry.first() {
                    Some(Value::U32(v)) => *v,
                    _ => 0,
                },
                slot: match entry.get(1) {
                    Some(Value::U8(v)) => *v,
                    _ => 0,
                },
                gender: match entry.get(2) {
                    Some(Value::U8(v)) => *v,
                    _ => 0,
                },
                model: match entry.get(3) {
                    Some(Value::Str(s)) => s.clone(),
                    _ => String::new(),
                },
            })
            .collect()
    }

    /// The model for `slot` and `gender`, when the item carries one.
    #[must_use]
    pub fn model(&self, slot: u8, gender: u8) -> Option<ItemModel> {
        self.models()
            .into_iter()
            .find(|model| model.slot == slot && model.gender == gender)
    }

    /// The body model for `gender` (slot 5), when the item replaces the body.
    #[must_use]
    pub fn body(&self, gender: u8) -> Option<ItemModel> {
        self.model(MODEL_SLOT_BODY, gender)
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
    use super::{EquipmentSlot, Family, Item, MODEL_SLOT_BODY};
    use crate::plan::{Record, Value};

    fn equipment_fields() -> Vec<Value> {
        vec![
            Value::U32(9),
            Value::U8(4),
            Value::U16(10),
            Value::U16(72),
            Value::U16(48),
            Value::U32(1.0_f32.to_bits()),
            Value::U16(1),
            Value::U32(0),
            Value::U32(30),
            Value::U32(60),
            Value::U8(0),
            Value::Str("base/gfx/ui/icon/items/icon_armor".into()),
            Value::Str("Bor_Chest_Cloth_1_Fighter".into()),
            Value::Str("Hero_Start_Equipment".into()),
            Value::Str("Hero_Start_Equipment".into()),
            Value::List(vec![vec![Value::U32(318), Value::U32(0)]]),
            Value::Group(vec![Value::U8(1), Value::List(Vec::new())]),
            Value::List(vec![
                vec![
                    Value::U32(33),
                    Value::U8(5),
                    Value::U8(0),
                    Value::Str("base/gfx/figures/hero/figure_hero_male_body_lightfighter".into()),
                    Value::Str(String::new()),
                ],
                vec![
                    Value::U32(1102),
                    Value::U8(5),
                    Value::U8(1),
                    Value::Str("base/gfx/figures/hero/figure_hero_female_body_lightfighter".into()),
                    Value::Str(String::new()),
                ],
            ]),
            Value::List(vec![vec![Value::U32(5)]]),
        ]
    }

    fn generic_fields() -> Vec<Value> {
        vec![
            Value::U32(72),
            Value::U32(1),
            Value::U8(1),
            Value::U32(10.0_f32.to_bits()),
            Value::U32(10.0_f32.to_bits()),
            Value::U32(0),
            Value::U16(1),
            Value::U32(0),
            Value::U32(10),
            Value::U32(20),
            Value::U16(30),
            Value::U16(1),
            Value::U16(7),
            Value::U8(0),
            Value::Str("base/gfx/ui/icon/items/icon_1h_dagger".into()),
            Value::Str("Knife".into()),
            Value::Str("Melee Weapon 1H".into()),
            Value::Str("Knife".into()),
            Value::Group(vec![Value::U8(1), Value::List(Vec::new())]),
            Value::List(vec![vec![
                Value::U32(401),
                Value::U8(8),
                Value::U8(0),
                Value::Str("base/gfx/figures/hero/weapon_hero_1h_dagger".into()),
                Value::Str(String::new()),
            ]]),
            Value::List(Vec::new()),
        ]
    }

    fn record(fields: Vec<Value>) -> Record {
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: Some(3),
            fields,
        }
    }

    #[test]
    fn names_the_equipment_fields() {
        let record = record(equipment_fields());
        let item = Item::equipment(&record).expect("an equipment record");
        assert_eq!(item.family(), Family::Equipment);
        assert_eq!(item.id(), Some(9));
        assert_eq!(item.kind(), Some(4));
        assert_eq!(item.name(), Some("Bor_Chest_Cloth_1_Fighter"));
        assert_eq!(item.icon_path(), Some("base/gfx/ui/icon/items/icon_armor"));
        assert_eq!(item.category(), Some("Hero_Start_Equipment"));
        assert_eq!(item.subcategory(), Some("Hero_Start_Equipment"));
        assert_eq!(item.pool_values(), Some((10, 72, 48)));
        assert!(item.generic_pools().is_none());
        let models = item.models();
        assert_eq!(models.len(), 2);
        assert_eq!(models[0].slot, MODEL_SLOT_BODY);
        assert_eq!(models[0].gender, 0);
        assert!(models[0].is_body());
        assert_eq!(models[1].gender, 1);
        assert_eq!(models[1].word, 1102);
        assert_eq!(item.body(0).unwrap().model, models[0].model);
        assert!(item.body(2).is_none());
    }

    #[test]
    fn names_the_generic_base_fields() {
        let record = record(generic_fields());
        let item = Item::generic(&record).expect("a generic record");
        assert_eq!(item.family(), Family::Generic);
        assert_eq!(item.id(), Some(72));
        assert_eq!(item.kind(), Some(1));
        assert_eq!(item.name(), Some("Knife"));
        assert_eq!(item.category(), Some("Melee Weapon 1H"));
        assert_eq!(item.subcategory(), Some("Knife"));
        let pools = item.generic_pools().expect("a generic base's pools");
        assert!((pools.health - 10.0).abs() < f32::EPSILON);
        assert!((pools.mana - 10.0).abs() < f32::EPSILON);
        assert!(pools.armour.abs() < f32::EPSILON);
        assert!(item.pool_values().is_none());
        let models = item.models();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].slot, 8);
        assert!(!models[0].is_body());
        assert!(Item::equipment(&record).is_none());
    }

    #[test]
    fn a_hand_item_takes_its_hand_from_the_equipment_slot() {
        let record = record(equipment_fields());
        let item = Item::equipment(&record).expect("an equipment record");
        let body = &item.models()[0];
        assert_eq!(body.attachment(EquipmentSlot::MainHand), None);
        let hand = super::ItemModel {
            word: 846,
            slot: super::MODEL_SLOT_HAND_ITEM,
            gender: 0,
            model: "base/gfx/figures/hero/weapon".into(),
        };
        assert_eq!(hand.attachment(EquipmentSlot::MainHand), Some(8));
        assert_eq!(hand.attachment(EquipmentSlot::OffHand), Some(7));
        assert_eq!(hand.attachment(EquipmentSlot::Chest), None);
    }

    #[test]
    fn the_older_versions_place_the_fields_one_earlier() {
        // Version 2's equipment record: the same reads without the byte version 3 adds.
        let mut older = equipment_fields();
        older.remove(10);
        let mut v2 = record(older);
        v2.version = Some(2);
        let item = Item::equipment(&v2).expect("a version-2 equipment record");
        assert_eq!(item.id(), Some(9));
        assert_eq!(item.kind(), Some(4));
        assert_eq!(item.name(), Some("Bor_Chest_Cloth_1_Fighter"));
        assert_eq!(item.category(), Some("Hero_Start_Equipment"));
        assert_eq!(item.models().len(), 2);

        // Version 6's generic record: version 7 without its trailing byte.
        let mut older = generic_fields();
        older.remove(13);
        let mut v6 = record(older);
        v6.version = Some(6);
        let item = Item::generic(&v6).expect("a version-6 generic record");
        assert_eq!(item.name(), Some("Knife"));
        assert_eq!(item.category(), Some("Melee Weapon 1H"));
        assert_eq!(item.models()[0].slot, 8);
    }

    #[test]
    fn refuses_a_record_of_another_shape() {
        let short = record(vec![Value::U32(1), Value::Str("x".into())]);
        assert!(Item::equipment(&short).is_none());
        assert!(Item::generic(&short).is_none());
        let unit_like = record(vec![Value::Group(vec![Value::U32(72)])]);
        assert!(Item::equipment(&unit_like).is_none());
    }

    #[test]
    fn names_the_equipment_slots() {
        let slots = [
            (1, EquipmentSlot::Helmet),
            (2, EquipmentSlot::Amulet),
            (3, EquipmentSlot::Ring1),
            (4, EquipmentSlot::Ring2),
            (5, EquipmentSlot::OffHand),
            (6, EquipmentSlot::MainHand),
            (7, EquipmentSlot::Chest),
        ];
        for (number, slot) in slots {
            assert_eq!(EquipmentSlot::from_number(number), Some(slot));
            assert_eq!(u16::from(slot.number()), number);
        }
        assert_eq!(EquipmentSlot::from_number(0), None);
        assert_eq!(EquipmentSlot::from_number(8), None);
        assert_eq!(EquipmentSlot::Chest.hand_attachment(), None);
    }
}
