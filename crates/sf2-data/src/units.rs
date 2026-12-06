// SPDX-License-Identifier: GPL-3.0-or-later
//! The unit family's shared head, by name (`docs/spec/SF2-DB.md` SF2-DB-UNITLAYOUT).
//!
//! Every unit record — 9005 NPC, 9006 RTS, 9028 avatar, 9049 hero — opens with one
//! [`Op::UnitBase`](crate::plan::Op::UnitBase) group: a `CResUnitID`, the class's version byte, ten
//! fixed fields, seven strings and three lists. The class that reads it stores each field into its
//! own object at a fixed offset, so the stream order is the object's field order; that is what lets
//! a consumer in the original code name a stream field.
//!
//! Eight of the ten fixed fields are named — health, mana, armor class, race, flags, size class,
//! body dimension and an angle — and the rest are exposed by position, never guessed:
//!
//! ```
//! # use sf2_data::units::UnitBase;
//! # use sf2_data::plan::{Record, Value};
//! let record = Record { index: 0, offset: 0, len: 0, version: Some(1), fields: vec![Value::Group(vec![
//!     Value::U32(72), Value::U32(1), Value::U8(1),
//!     Value::U16(400), Value::U16(0), Value::U16(35),
//! ])] };
//! let base = UnitBase::of(&record).expect("a unit record");
//! assert_eq!(base.id(), Some(72));
//! assert_eq!(base.health(), Some(400));
//! ```
//!
//! A record that does not carry the share yields `None` from every accessor, so a caller can never
//! read a value out of a different chunk's record.

use crate::plan::{Record, Value};

/// Index of `id` inside the share's field list. `+0x04` in the class's object.
const ID: usize = 0;
/// Index of `category` (the unit's class: 1 NPC, 2 RTS, 3 hero, 4 avatar).
const CATEGORY: usize = 1;
/// Index of the class's version byte (always 1; checked, not stored in the object).
const VERSION: usize = 2;
/// Index of health. `+0x4c`.
const HEALTH: usize = 3;
/// Index of mana. `+0x4e`.
const MANA: usize = 4;
/// Index of the armor class. `+0x50`.
const ARMOR_CLASS: usize = 5;
/// Index of the share's only float, read here as `f32` bits. `+0x54`; unnamed.
const SCALE: usize = 6;
/// Index of the race id handed to the race table. `+0x58`.
const RACE: usize = 7;
/// Index of the flag byte. `+0x59`.
const FLAGS: usize = 8;
/// Index of the figure box's second dimension. `+0x5a`.
const BODY_DIMENSION: usize = 9;
/// Index of the size class (1, 2, 3 → 0.6, 1.2, 1.6). `+0x5c`.
const SIZE_CLASS: usize = 10;
/// Index of the angle, in degrees. `+0x5e`.
const ANGLE: usize = 11;
/// Index of the last fixed word, unnamed. `+0x60`.
const OPEN_WORD: usize = 12;
/// Index of the first string: the figure path.
const FIGURE_PATH: usize = 13;
/// Index of the sound set.
const SOUND_SET: usize = 14;
/// Index of the display name.
const DISPLAY_NAME: usize = 15;
/// Index of the icon path.
const ICON_PATH: usize = 16;

/// The fields of one unit record's shared head.
#[derive(Debug, Clone, Copy)]
pub struct UnitBase<'a> {
    inner: &'a [Value],
}

impl<'a> UnitBase<'a> {
    /// The share of a decoded unit record, or `None` when the record has a different shape.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        match record.fields.first() {
            Some(Value::Group(inner)) => Some(Self { inner }),
            _ => None,
        }
    }

    fn u32_at(&self, at: usize) -> Option<u32> {
        match self.inner.get(at) {
            Some(Value::U32(v)) => Some(*v),
            _ => None,
        }
    }

    fn u16_at(&self, at: usize) -> Option<u16> {
        match self.inner.get(at) {
            Some(Value::U16(v)) => Some(*v),
            _ => None,
        }
    }

    fn u8_at(&self, at: usize) -> Option<u8> {
        match self.inner.get(at) {
            Some(Value::U8(v)) => Some(*v),
            _ => None,
        }
    }

    fn str_at(&self, at: usize) -> Option<&'a str> {
        match self.inner.get(at) {
            Some(Value::Str(s)) => Some(s.as_str()),
            _ => None,
        }
    }

    /// The record's id.
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        self.u32_at(ID)
    }

    /// The unit's class: 1 NPC, 2 RTS, 3 hero, 4 avatar.
    #[must_use]
    pub fn category(&self) -> Option<u32> {
        self.u32_at(CATEGORY)
    }

    /// The version byte the class checks (1 in every shipped record).
    #[must_use]
    pub fn version(&self) -> Option<u8> {
        self.u8_at(VERSION)
    }

    /// Base health.
    #[must_use]
    pub fn health(&self) -> Option<u16> {
        self.u16_at(HEALTH)
    }

    /// Base mana.
    #[must_use]
    pub fn mana(&self) -> Option<u16> {
        self.u16_at(MANA)
    }

    /// Armor class.
    #[must_use]
    pub fn armor_class(&self) -> Option<u16> {
        self.u16_at(ARMOR_CLASS)
    }

    /// The share's only float, as stored (1.0 for every avatar and hero). Its meaning is open.
    #[must_use]
    pub fn scale(&self) -> Option<f32> {
        self.u32_at(SCALE).map(f32::from_bits)
    }

    /// The race id, as the race table is asked for it.
    #[must_use]
    pub fn race(&self) -> Option<u8> {
        self.u8_at(RACE)
    }

    /// The flag byte; only bits 0 and 1 are used by the figure.
    #[must_use]
    pub fn flags(&self) -> Option<u8> {
        self.u8_at(FLAGS)
    }

    /// The figure box's second dimension (2 or 6 in the shipped records).
    #[must_use]
    pub fn body_dimension(&self) -> Option<u16> {
        self.u16_at(BODY_DIMENSION)
    }

    /// The size class: 1, 2, 3 → a half-extent of 0.6, 1.2, 1.6.
    #[must_use]
    pub fn size_class(&self) -> Option<u8> {
        self.u8_at(SIZE_CLASS)
    }

    /// The angle in degrees (100, 300 or 600 in the shipped records).
    #[must_use]
    pub fn angle_degrees(&self) -> Option<u16> {
        self.u16_at(ANGLE)
    }

    /// The last fixed word, kept unnamed.
    #[must_use]
    pub fn open_word(&self) -> Option<u32> {
        self.u32_at(OPEN_WORD)
    }

    /// The figure path (`base/gfx/figures/...`).
    #[must_use]
    pub fn figure_path(&self) -> Option<&'a str> {
        self.str_at(FIGURE_PATH)
    }

    /// The sound set (`base/sound/...xml`).
    #[must_use]
    pub fn sound_set(&self) -> Option<&'a str> {
        self.str_at(SOUND_SET)
    }

    /// The display name. Some records keep a trailing CRLF.
    #[must_use]
    pub fn display_name(&self) -> Option<&'a str> {
        self.str_at(DISPLAY_NAME)
    }

    /// The unit icon (`base/gfx/ui/icon/units/...`), empty in most records.
    #[must_use]
    pub fn icon_path(&self) -> Option<&'a str> {
        self.str_at(ICON_PATH)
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
    use super::UnitBase;
    use crate::plan::{Record, Value};

    fn share() -> Vec<Value> {
        vec![
            Value::U32(72),
            Value::U32(1),
            Value::U8(1),
            Value::U16(400),
            Value::U16(120),
            Value::U16(35),
            Value::U32(1.5_f32.to_bits()),
            Value::U8(7),
            Value::U8(3),
            Value::U16(2),
            Value::U8(3),
            Value::U16(300),
            Value::U32(0),
            Value::Str("base/gfx/figures/hero".into()),
            Value::Str("base/sound/figure_hero.xml".into()),
            Value::Str("Archon".into()),
            Value::Str(String::new()),
            Value::Str(String::new()),
            Value::Str(String::new()),
            Value::Str(String::new()),
            Value::List(Vec::new()),
            Value::List(Vec::new()),
            Value::List(Vec::new()),
        ]
    }

    fn record(fields: Vec<Value>) -> Record {
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: Some(1),
            fields,
        }
    }

    #[test]
    fn names_every_measured_field() {
        let record = record(vec![Value::Group(share())]);
        let base = UnitBase::of(&record).expect("a unit record");
        assert_eq!(base.id(), Some(72));
        assert_eq!(base.category(), Some(1));
        assert_eq!(base.version(), Some(1));
        assert_eq!(base.health(), Some(400));
        assert_eq!(base.mana(), Some(120));
        assert_eq!(base.armor_class(), Some(35));
        assert_eq!(base.scale(), Some(1.5));
        assert_eq!(base.race(), Some(7));
        assert_eq!(base.flags(), Some(3));
        assert_eq!(base.body_dimension(), Some(2));
        assert_eq!(base.size_class(), Some(3));
        assert_eq!(base.angle_degrees(), Some(300));
        assert_eq!(base.open_word(), Some(0));
        assert_eq!(base.figure_path(), Some("base/gfx/figures/hero"));
        assert_eq!(base.sound_set(), Some("base/sound/figure_hero.xml"));
        assert_eq!(base.display_name(), Some("Archon"));
        assert_eq!(base.icon_path(), Some(""));
    }

    #[test]
    fn refuses_a_record_of_another_shape() {
        let short = record(vec![Value::U32(1), Value::Str("x".into())]);
        assert!(UnitBase::of(&short).is_none());
        let empty = record(Vec::new());
        assert!(UnitBase::of(&empty).is_none());
    }

    #[test]
    fn a_short_share_reads_as_none_rather_than_panicking() {
        let record = record(vec![Value::Group(vec![Value::U32(72)])]);
        let base = UnitBase::of(&record).expect("still a group");
        assert_eq!(base.id(), Some(72));
        assert_eq!(base.health(), None);
        assert_eq!(base.figure_path(), None);
    }
}
