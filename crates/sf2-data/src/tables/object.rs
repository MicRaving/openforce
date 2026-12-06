// SPDX-License-Identifier: GPL-3.0-or-later
//! Chunk 9014, `CResObject`: the objects a map's `1001` chunk names
//! (`docs/spec/SF2-DB.md`, `SF2-DB-FIELD-9014`).
//!
//! A record opens with **version byte 3**, the object's id, two bytes, four narrow strings and the
//! object's model list (`src: 0x00728a20`). The map stores a `CGdObject`'s `kind` at `+0xc4` and
//! resolves it through `CResMain::ObjectGet` (`src: 0x006f1d70`; `SF2-MAP` M25), so this table is
//! the chain from a placed object to its mesh: `kind` → this record → [`ObjectRecord::parts`] →
//! `base/gfx/objects/…` (`.drs`).
//!
//! The names this view carries, and their sources:
//!
//! * `id` is the key `ObjectGet` looks up; a map's object `kind` values are these ids
//!   (`SF2-MAP` M25, `[data]` over all 112 maps).
//! * `flags` (`+0x05`) is the byte `src: 0x0081d030 [decomp]` tests bit by bit before it gives an
//!   entity its behaviour: bit `1` and bit `2` select the class built by `0x00832240`, bit `4`
//!   and bit `0x20` add the components behind `0x007eedd0` and `0x00829fb0`. The other bits are
//!   measured (`0x08`, `0x10` and `0x40` dominate the base rows) and unnamed.
//! * `name` (`+0x07`) is the record's name (`test`, `treasure_crystal_medium`, `palace_arch_01`);
//!   `category` and `subcategory` are the two closed sets its last two strings hold (`prop` →
//!   `treasure_chest`, `architecture_realm` → `palace`, 18 and 101 distinct values over the Gold
//!   layers). `[data]`: the four strings are the name, German editor text (unnamed), the category
//!   and the subcategory, in that order.
//!
//! What stays unnamed: the byte at `+0x06` (1, 2 or 3 on every shipped row and no located
//! consumer), the second string, and the model entry's leading word (`SF2-DB-FIELD-9014`).

use crate::plan::{Record, Value};

use super::{list_at, str_at, u32_at, u8_at};

/// One model part of an object, from the `0x00720000` list (a 64-byte in-memory entry).
///
/// The same reader fills the building, item and resource model lists, so the entry's five reads
/// carry the names `SF2-DB-ITEM` gives them: the leading word, a slot, a second byte, the model
/// path and the trailing string (the item rows' always-empty second string, the building rows'
/// `..._animation` path).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ObjectPart {
    /// The leading word: an editor-assigned id, unique within a layer (the Gold base and addon1
    /// layers carry 2,654 parts with 2,654 distinct values); unnamed.
    pub unknown_0x00: u32,
    /// The part's slot (1, 2, 13, 25 and 41…43 on the object rows; `SF2-DB-ITEM` reads the same
    /// byte as an attachment slot on the figure model lists).
    pub slot: u8,
    /// The second byte: 0 in every shipped part of 9014 and 9015.
    pub unknown_0x05: u8,
    /// The part's model path (`base/gfx/objects/…`, `addon1/gfx/objects/…` in the addon rows).
    pub path: String,
    /// The trailing string: a `..._animation` model path where the part has one, empty
    /// otherwise (275 of 2,654 Gold rows).
    pub animation: String,
}

/// One decoded 9014 record.
#[derive(Debug, Clone, Copy)]
pub struct ObjectRecord<'a> {
    fields: &'a [Value],
    version: u8,
}

impl<'a> ObjectRecord<'a> {
    /// The view of a decoded 9014 record, or `None` when it does not carry the version-3 shape.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        let version = record.version?;
        if version != 3 {
            return None;
        }
        let fields = record.fields.as_slice();
        // `u32 id, u8, u8, four strings, one list` after the version byte.
        match (fields.first(), fields.get(1), fields.get(2), fields.get(7)) {
            (Some(Value::U32(_)), Some(Value::U8(_)), Some(Value::U8(_)), Some(Value::List(_)))
                if fields.len() == 8 =>
            {
                Some(Self { fields, version })
            }
            _ => None,
        }
    }

    /// The version byte the class reads first (`+0x00`; 3 in every shipped record).
    #[must_use]
    pub fn version(&self) -> u8 {
        self.version
    }

    /// The object's id (`+0x01`): the key `CResMain::ObjectGet` reads, and the value a map's
    /// object `kind` holds (`src: 0x006f1d70 [decomp]`; `SF2-MAP` M25).
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        u32_at(self.fields, 0)
    }

    /// The object's flags (`+0x05`): the byte `src: 0x0081d030 [decomp]` tests bits `1`, `2`, `4`
    /// and `0x20` of (`SF2-DB-FIELD-9014`).
    #[must_use]
    pub fn flags(&self) -> Option<u8> {
        u8_at(self.fields, 1)
    }

    /// `+0x06`: unnamed; 1, 2 or 3 on every shipped row.
    #[must_use]
    pub fn unknown_0x06(&self) -> Option<u8> {
        u8_at(self.fields, 2)
    }

    /// The record's four strings, in stream order: name, German editor text, category and
    /// subcategory (`[data]`; see the module documentation).
    #[must_use]
    pub fn strings(&self) -> [Option<&'a str>; 4] {
        [
            str_at(self.fields, 3),
            str_at(self.fields, 4),
            str_at(self.fields, 5),
            str_at(self.fields, 6),
        ]
    }

    /// The record's first string, its name: `test`, `treasure_crystal_medium`, `palace_arch_01`
    /// (`[data]`; it opens at `+0x07`, the fixed fields' last read ends at `+0x06`).
    #[must_use]
    pub fn name(&self) -> Option<&'a str> {
        str_at(self.fields, 3)
    }

    /// The second string: unnamed. Empty in 1,837 of the 2,322 Gold records, the same as the name
    /// in 227, and otherwise German editor text (`animiert`, `Dunkel`, `Labor`).
    #[must_use]
    pub fn unknown_string_second(&self) -> Option<&'a str> {
        str_at(self.fields, 4)
    }

    /// The third string, the record's category: one of 18 values on the Gold rows (`prop`, `rock`,
    /// `architecture_realm`, …; the editor markers `!TEST` and `!DONOTPLACE` are categories too).
    #[must_use]
    pub fn category(&self) -> Option<&'a str> {
        str_at(self.fields, 5)
    }

    /// The fourth string, the record's subcategory: one of 101 values on the Gold rows (`misc`,
    /// `walls`, `buildings`, `palace`, …) inside the record's category.
    #[must_use]
    pub fn subcategory(&self) -> Option<&'a str> {
        str_at(self.fields, 6)
    }

    /// The object's model parts, in database order (`0x00720000`).
    #[must_use]
    pub fn parts(&self) -> Vec<ObjectPart> {
        parts(self.fields, 7)
    }

    /// The model paths of the object's parts (`base/gfx/objects/…`): the input an object box's
    /// bounds in the map scene need (`sf2terrainR` design 2.4). Empty for the one shipped row
    /// whose part list is empty.
    #[must_use]
    pub fn model_paths(&self) -> Vec<&'a str> {
        let Some(entries) = list_at(self.fields, 7) else {
            return Vec::new();
        };
        entries
            .iter()
            .filter_map(|entry| str_at(entry, 3))
            .collect()
    }
}

/// The `0x00720000` entry list at one field index.
pub(crate) fn parts(fields: &[Value], at: usize) -> Vec<ObjectPart> {
    let Some(entries) = list_at(fields, at) else {
        return Vec::new();
    };
    entries
        .iter()
        .map(|entry| ObjectPart {
            unknown_0x00: u32_at(entry, 0).unwrap_or(0),
            slot: u8_at(entry, 1).unwrap_or(0),
            unknown_0x05: u8_at(entry, 2).unwrap_or(0),
            path: str_at(entry, 3).unwrap_or("").to_string(),
            animation: str_at(entry, 4).unwrap_or("").to_string(),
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
    use super::ObjectRecord;
    use crate::plan::{Record, Value};

    fn record() -> Record {
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: Some(3),
            fields: vec![
                Value::U32(8),
                Value::U8(8),
                Value::U8(1),
                Value::Str("treasure_crystal_medium".into()),
                Value::Str("Dunkel".into()),
                Value::Str("prop".into()),
                Value::Str("treasure_chest".into()),
                Value::List(vec![vec![
                    Value::U32(9),
                    Value::U8(1),
                    Value::U8(0),
                    Value::Str(
                        "base/gfx/objects/rock/crystal/object_prop_rock_crystal_loot01".into(),
                    ),
                    Value::Str(String::new()),
                ]]),
            ],
        }
    }

    #[test]
    fn names_the_id_flags_name_and_category() {
        let record = record();
        let object = ObjectRecord::of(&record).expect("an object record");
        assert_eq!(object.version(), 3);
        assert_eq!(object.id(), Some(8));
        assert_eq!(object.flags(), Some(8));
        assert_eq!(object.unknown_0x06(), Some(1));
        assert_eq!(object.name(), Some("treasure_crystal_medium"));
        assert_eq!(object.unknown_string_second(), Some("Dunkel"));
        assert_eq!(object.category(), Some("prop"));
        assert_eq!(object.subcategory(), Some("treasure_chest"));
        let parts = object.parts();
        assert_eq!(parts.len(), 1);
        assert_eq!(parts[0].unknown_0x00, 9);
        assert_eq!(parts[0].slot, 1);
        assert_eq!(parts[0].unknown_0x05, 0);
        assert_eq!(
            object.model_paths(),
            vec!["base/gfx/objects/rock/crystal/object_prop_rock_crystal_loot01"]
        );
    }

    #[test]
    fn a_record_of_another_version_is_refused() {
        let mut record = record();
        record.version = Some(2);
        assert!(ObjectRecord::of(&record).is_none());
    }
}
