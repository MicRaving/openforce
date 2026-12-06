// SPDX-License-Identifier: GPL-3.0-or-later
//! Chunk 9038, `CResAbility`: an ability's two names (`docs/spec/SF2-DB.md`).
//!
//! A record is version 2, the id, one byte, then the display name and the internal name — the
//! record 0 example of `SF2-DB.md`: `02 | 2a 00 00 00 | 00 | "Walkspeed Slow" | "WalkspeedSlow"`.
//! The display name is the tooltip text (German in the German database, `+10% Nahkampfschaden`),
//! the internal name the key the ability tables and the XML rows use (`DamageVSBuilding100`,
//! `EquipmentFiredamage1`).

use crate::plan::{Record, Value};

use super::{str_at, u32_at, u8_at};

/// One decoded 9038 record.
#[derive(Debug, Clone, Copy)]
pub struct Ability<'a> {
    fields: &'a [Value],
}

impl<'a> Ability<'a> {
    /// The view of a decoded 9038 record.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        let fields = record.fields.as_slice();
        match (fields.first(), fields.get(2), fields.get(3)) {
            (Some(Value::U32(_)), Some(Value::Str(_)), Some(Value::Str(_))) => {
                Some(Self { fields })
            }
            _ => None,
        }
    }

    /// The ability's id (`+0x01`), unique within the table (42…460 in the base database).
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        u32_at(self.fields, 0)
    }

    /// `+0x05`: unnamed; 0 in 392 of the 400 base records and 1 in the other 8.
    #[must_use]
    pub fn unknown_0x05(&self) -> Option<u8> {
        u8_at(self.fields, 1)
    }

    /// The display name (`+0x06`), the text a tooltip shows.
    #[must_use]
    pub fn display_name(&self) -> Option<&'a str> {
        str_at(self.fields, 2)
    }

    /// The internal name: the key the ability XML rows and the code use.
    #[must_use]
    pub fn internal_name(&self) -> Option<&'a str> {
        str_at(self.fields, 3)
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
    use super::Ability;
    use crate::plan::{Record, Value};

    #[test]
    fn names_the_two_names_and_keeps_the_byte() {
        let record = Record {
            index: 0,
            offset: 0,
            len: 0,
            version: Some(2),
            fields: vec![
                Value::U32(0x2a),
                Value::U8(0),
                Value::Str("Walkspeed Slow".into()),
                Value::Str("WalkspeedSlow".into()),
            ],
        };
        let ability = Ability::of(&record).expect("an ability record");
        assert_eq!(ability.id(), Some(42));
        assert_eq!(ability.unknown_0x05(), Some(0));
        assert_eq!(ability.display_name(), Some("Walkspeed Slow"));
        assert_eq!(ability.internal_name(), Some("WalkspeedSlow"));
    }
}
