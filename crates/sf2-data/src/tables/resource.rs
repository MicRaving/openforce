// SPDX-License-Identifier: GPL-3.0-or-later
//! Chunk 9015, `CResResource`: the resource rows a map's `1003` chunk names
//! (`docs/spec/SF2-DB.md`, `SF2-DB-FIELD-9015`).
//!
//! A record has **no version byte** (`src: 0x00728f70`): the object's id, a byte of goods, a
//! `u16` amount, two words the engine reads as floats, four narrow strings and the model list. A
//! `CGdObjectResource`'s `kind` is the id this table answers (`CResMain::ResourceGet`,
//! `src: 0x006f1ef0`; `SF2-MAP` M25), so a map's deposit → this record → its model paths.
//!
//! Named from a source:
//!
//! * `id` (`+0x00`) is the key `ResourceGet` reads (`src: 0x00728da0 [decomp]` accessor).
//! * `goods` (`+0x04`) is the goods kind: 1 stone, 2 wood (the tree rows), 3 moonsilver, 4 silver,
//!   5 lenya on the 302 Gold rows (`[data]`).
//! * `amount` (`+0x05`) is the number in the row's name: `stone 1000`, `moonsilver 500`, trees 200
//!   (`[data]`).
//! * `name`, `category`, `subcategory` are the record's first, third and
//!   fourth strings (`[data]`: the four-string order is 9014's — name, German editor text,
//!   category, subcategory; e.g. `stone 1000`, `Stein 1000`, `stone`, empty, and
//!   `english_oak_01`, empty, `broadleaves`, `scotch_pine`).
//!
//! The two words after the amount stay unnamed: as `f32` the first is `0.5` in every Gold row and
//! the second is `0.0` in 182 and `1.0` in 120, and no consumer names them.

use crate::plan::{Record, Value};

use super::object::ObjectPart;
use super::{list_at, str_at, u16_at, u32_at, u8_at};

/// One decoded 9015 record.
#[derive(Debug, Clone, Copy)]
pub struct ResourceRecord<'a> {
    fields: &'a [Value],
}

impl<'a> ResourceRecord<'a> {
    /// The view of a decoded 9015 record, or `None` when it does not carry this shape.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        if record.version.is_some() {
            return None;
        }
        let fields = record.fields.as_slice();
        // `u32 id, u8 goods, u16 amount, two words, four strings, one list`.
        match (
            fields.first(),
            fields.get(1),
            fields.get(2),
            fields.get(5),
            fields.get(9),
        ) {
            (
                Some(Value::U32(_)),
                Some(Value::U8(_)),
                Some(Value::U16(_)),
                Some(Value::Str(_)),
                Some(Value::List(_)),
            ) if fields.len() == 10 => Some(Self { fields }),
            _ => None,
        }
    }

    /// The resource's id (`+0x00`): the key `CResMain::ResourceGet` reads, and the value a map's
    /// `1003` record holds as its `kind` (`src: 0x006f1ef0 [decomp]`; `SF2-MAP` M25).
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        u32_at(self.fields, 0)
    }

    /// The goods kind (`+0x04`): 1 stone, 2 wood (the tree rows), 3 moonsilver, 4 silver, 5 lenya
    /// (`[data]`, the 302 Gold rows).
    #[must_use]
    pub fn goods(&self) -> Option<u8> {
        u8_at(self.fields, 1)
    }

    /// The amount of goods the row carries (`+0x05`): the number in its name (`stone 1000`,
    /// trees 200; `[data]`).
    #[must_use]
    pub fn amount(&self) -> Option<u16> {
        u16_at(self.fields, 2)
    }

    /// `+0x07`: unnamed; read as `f32` it is `0.5` in every Gold row.
    #[must_use]
    pub fn unknown_0x07(&self) -> Option<f32> {
        u32_at(self.fields, 3).map(f32::from_bits)
    }

    /// `+0x0b`: unnamed; read as `f32` it is `0.0` in 182 Gold rows and `1.0` in 120.
    #[must_use]
    pub fn unknown_0x0b(&self) -> Option<f32> {
        u32_at(self.fields, 4).map(f32::from_bits)
    }

    /// The record's four strings, in stream order: name, German editor text, category and
    /// subcategory (`[data]`).
    #[must_use]
    pub fn strings(&self) -> [Option<&'a str>; 4] {
        [
            str_at(self.fields, 5),
            str_at(self.fields, 6),
            str_at(self.fields, 7),
            str_at(self.fields, 8),
        ]
    }

    /// The row's first string, its name: `stone 1000`, `english_oak_01` … (`[data]`; it opens at
    /// `+0x0f`, after the two unnamed words).
    #[must_use]
    pub fn name(&self) -> Option<&'a str> {
        str_at(self.fields, 5)
    }

    /// The second string: unnamed; empty in 269 of the 302 Gold rows, otherwise the German name
    /// (`Stein 1000` beside `stone 1000`).
    #[must_use]
    pub fn unknown_string_second(&self) -> Option<&'a str> {
        str_at(self.fields, 6)
    }

    /// The third string, the row's category: one of `broadleaves`, `conifers`, `stone`, `silver`,
    /// `lenya` and `moonsilver` on the Gold rows (`[data]`).
    #[must_use]
    pub fn category(&self) -> Option<&'a str> {
        str_at(self.fields, 7)
    }

    /// The fourth string, the row's subcategory: `crystal_trees`, `scotch_pine`, `sugar_maple` …
    /// (`[data]`).
    #[must_use]
    pub fn subcategory(&self) -> Option<&'a str> {
        str_at(self.fields, 8)
    }

    /// The resource's model parts (`0x00720000`), the same entry layout 9014 and the buildings
    /// read.
    #[must_use]
    pub fn parts(&self) -> Vec<ObjectPart> {
        super::object::parts(self.fields, 9)
    }

    /// The model paths of the resource's parts (`base/gfx/objects/object_resource_…`).
    #[must_use]
    pub fn model_paths(&self) -> Vec<&'a str> {
        let Some(entries) = list_at(self.fields, 9) else {
            return Vec::new();
        };
        entries
            .iter()
            .filter_map(|entry| str_at(entry, 3))
            .collect()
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
    use super::ResourceRecord;
    use crate::plan::{Record, Value};

    fn record() -> Record {
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: None,
            fields: vec![
                Value::U32(6),
                Value::U8(1),
                Value::U16(1000),
                Value::U32(0x3f00_0000),
                Value::U32(0x3f80_0000),
                Value::Str("stone 1000".into()),
                Value::Str("Stein 1000".into()),
                Value::Str("stone".into()),
                Value::Str(String::new()),
                Value::List(vec![vec![
                    Value::U32(237),
                    Value::U8(1),
                    Value::U8(0),
                    Value::Str("base/gfx/objects/object_resource_stone1".into()),
                    Value::Str(String::new()),
                ]]),
            ],
        }
    }

    #[test]
    fn names_the_id_goods_amount_and_model() {
        let record = record();
        let resource = ResourceRecord::of(&record).expect("a resource record");
        assert_eq!(resource.id(), Some(6));
        assert_eq!(resource.goods(), Some(1));
        assert_eq!(resource.amount(), Some(1000));
        assert_eq!(resource.unknown_0x07(), Some(0.5));
        assert_eq!(resource.unknown_0x0b(), Some(1.0));
        assert_eq!(resource.name(), Some("stone 1000"));
        assert_eq!(resource.unknown_string_second(), Some("Stein 1000"));
        assert_eq!(resource.category(), Some("stone"));
        assert_eq!(resource.subcategory(), Some(""));
        assert_eq!(
            resource.model_paths(),
            vec!["base/gfx/objects/object_resource_stone1"]
        );
        assert_eq!(resource.parts()[0].slot, 1);
    }

    #[test]
    fn a_record_with_a_version_byte_is_refused() {
        let mut record = record();
        record.version = Some(3);
        assert!(ResourceRecord::of(&record).is_none());
    }
}
