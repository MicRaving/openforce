// SPDX-License-Identifier: GPL-3.0-or-later
//! Chunk 9025, `CResQuest`: the campaign's quests (`docs/spec/SF2-DB.md` SF2-DB-FIELD).
//!
//! A record is version 2, the quest's id, six fixed reads, two narrow strings and four helper lists
//! (`src: 0x00721ca0`). The strings are the quest and chapter tags the scripts use
//! (`SF2_1_Akt`, `NorimarMainPart1ToCastle`); the base database leaves the first of them empty in
//! every record, so `[8]` is the tag and `[7]` is kept unnamed.
//!
//! The chunk fills both quest containers of `CResMain` — the id map at `+0xc4` and the tag index at
//! `+0xd0` (`SF2-DB-CLASSMAP`) — and its last list is a `CResUnitID` reference list
//! (`SF2-DB-UNITID`).

use crate::plan::{Record, Value};

use super::unit::UnitCategory;
use super::{list_at, str_at, u16_at, u32_at, u8_at};

/// One `CResUnitID` reference of a quest's last list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnitReference {
    /// The unit's id.
    pub id: u32,
    /// The unit's class.
    pub category: UnitCategory,
    /// The `u16` after the pair; unnamed.
    pub unknown_0x08: u16,
}

/// One decoded 9025 record.
#[derive(Debug, Clone, Copy)]
pub struct Quest<'a> {
    fields: &'a [Value],
}

impl<'a> Quest<'a> {
    /// The view of a decoded 9025 record.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        let fields = record.fields.as_slice();
        match (fields.first(), fields.get(7), fields.get(8)) {
            (Some(Value::U32(_)), Some(Value::Str(_)), Some(Value::Str(_)))
                if fields.len() >= 14 =>
            {
                Some(Self { fields })
            }
            _ => None,
        }
    }

    /// The quest's id (`+0x01`), the key `CResMain::QuestGet` asks for.
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        u32_at(self.fields, 0)
    }

    /// `+0x05`: unnamed (0…728 over the base records).
    #[must_use]
    pub fn unknown_0x05(&self) -> Option<u32> {
        u32_at(self.fields, 1)
    }

    /// `+0x09`: unnamed.
    #[must_use]
    pub fn unknown_0x09(&self) -> Option<u32> {
        u32_at(self.fields, 2)
    }

    /// `+0x0d`: unnamed (0…15).
    #[must_use]
    pub fn unknown_0x0d(&self) -> Option<u8> {
        u8_at(self.fields, 3)
    }

    /// `+0x0e`: unnamed (0…999,999).
    #[must_use]
    pub fn unknown_0x0e(&self) -> Option<u32> {
        u32_at(self.fields, 4)
    }

    /// `+0x12`: unnamed (0…666,666).
    #[must_use]
    pub fn unknown_0x12(&self) -> Option<u32> {
        u32_at(self.fields, 5)
    }

    /// `+0x16`: unnamed (2…7).
    #[must_use]
    pub fn unknown_0x16(&self) -> Option<u8> {
        u8_at(self.fields, 6)
    }

    /// The first string (`+0x17`): empty in every record of the base database; unnamed.
    #[must_use]
    pub fn unknown_string(&self) -> Option<&'a str> {
        str_at(self.fields, 7)
    }

    /// The quest's script tag, the key `CResMain::QuestGet:[Tag]` asks for.
    #[must_use]
    pub fn tag(&self) -> Option<&'a str> {
        str_at(self.fields, 8)
    }

    /// The first helper list (`0x00720fa0`, `u32, u16` per entry): unnamed.
    #[must_use]
    pub fn unknown_list(&self) -> Vec<(u32, u16)> {
        list_u32_u16(self.fields, 9)
    }

    /// The second helper list (`0x007213b0`, `u32, u16, u32` per entry): unnamed.
    #[must_use]
    pub fn unknown_list_second(&self) -> Vec<(u32, u16, u32)> {
        let Some(entries) = list_at(self.fields, 10) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| {
                (
                    u32_at(entry, 0).unwrap_or(0),
                    u16_at(entry, 1).unwrap_or(0),
                    u32_at(entry, 2).unwrap_or(0),
                )
            })
            .collect()
    }

    /// The third helper list (`0x00721070`, `u32, u16` per entry): unnamed.
    #[must_use]
    pub fn unknown_list_third(&self) -> Vec<(u32, u16)> {
        list_u32_u16(self.fields, 11)
    }

    /// The two-string list (`0x00721430`): unnamed.
    #[must_use]
    pub fn strings(&self) -> Vec<(String, String)> {
        let Some(entries) = list_at(self.fields, 12) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| {
                (
                    str_at(entry, 0).unwrap_or("").to_string(),
                    str_at(entry, 1).unwrap_or("").to_string(),
                )
            })
            .collect()
    }

    /// The quest's unit references (the last list): a `CResUnitID` and a `u16` each.
    #[must_use]
    pub fn unit_references(&self) -> Vec<UnitReference> {
        let Some(entries) = list_at(self.fields, 13) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| UnitReference {
                id: u32_at(entry, 0).unwrap_or(0),
                category: UnitCategory::from_number(u32_at(entry, 1).unwrap_or(0)),
                unknown_0x08: u16_at(entry, 2).unwrap_or(0),
            })
            .collect()
    }
}

fn list_u32_u16(fields: &[Value], at: usize) -> Vec<(u32, u16)> {
    let Some(entries) = list_at(fields, at) else {
        return Vec::new();
    };
    entries
        .iter()
        .map(|entry| (u32_at(entry, 0).unwrap_or(0), u16_at(entry, 1).unwrap_or(0)))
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
    use super::Quest;
    use crate::plan::{Record, Value};
    use crate::tables::UnitCategory;

    fn record() -> Record {
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: Some(2),
            fields: vec![
                Value::U32(15),
                Value::U32(0),
                Value::U32(0),
                Value::U8(0),
                Value::U32(0),
                Value::U32(0),
                Value::U8(7),
                Value::Str(String::new()),
                Value::Str("Prolog".into()),
                Value::List(Vec::new()),
                Value::List(Vec::new()),
                Value::List(Vec::new()),
                Value::List(Vec::new()),
                Value::List(vec![vec![Value::U32(77), Value::U32(1), Value::U16(3)]]),
            ],
        }
    }

    #[test]
    fn names_the_id_tag_and_unit_references() {
        let record = record();
        let quest = Quest::of(&record).expect("a quest record");
        assert_eq!(quest.id(), Some(15));
        assert_eq!(quest.unknown_0x05(), Some(0));
        assert_eq!(quest.unknown_0x16(), Some(7));
        assert_eq!(quest.unknown_string(), Some(""));
        assert_eq!(quest.tag(), Some("Prolog"));
        assert!(quest.unknown_list().is_empty());
        assert!(quest.unknown_list_second().is_empty());
        assert!(quest.unknown_list_third().is_empty());
        assert!(quest.strings().is_empty());
        let references = quest.unit_references();
        assert_eq!(references.len(), 1);
        assert_eq!(references[0].id, 77);
        assert_eq!(references[0].category, UnitCategory::Npc);
        assert_eq!(references[0].unknown_0x08, 3);
    }
}
