// SPDX-License-Identifier: GPL-3.0-or-later
//! Chunk 9012, `CResXPTable`: the experience table (`docs/spec/SF2-DB.md` SF2-DB-FIELD).
//!
//! 31 records of `(u16 level, u32 xp)` with no version byte: the levels are 1…31 in order and the
//! xp column rises strictly, from 0 at level 1 through 270,000 at level 30 to 430,000,000 at level
//! 31. `CResMain::XPTableGet` takes a **`u16`** key, which is the level the record opens with
//! (`src: 0x006f2306`).

use crate::plan::Record;

use super::{u16_at, u32_at};

/// One row of the experience table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct XpRow {
    /// The level (`+0x00`); the key `CResMain::XPTableGet` asks for.
    pub level: u16,
    /// The experience the level starts at (`+0x02`).
    pub xp: u32,
}

impl XpRow {
    /// The row of a decoded 9012 record, or `None` when it is not one.
    #[must_use]
    pub fn of(record: &Record) -> Option<Self> {
        Some(Self {
            level: u16_at(&record.fields, 0)?,
            xp: u32_at(&record.fields, 1)?,
        })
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
    use super::XpRow;
    use crate::plan::{Record, Value};

    #[test]
    fn names_the_level_and_its_experience() {
        let record = Record {
            index: 0,
            offset: 0,
            len: 6,
            version: None,
            fields: vec![Value::U16(30), Value::U32(270000)],
        };
        let row = XpRow::of(&record).expect("an XP row");
        assert_eq!(row.level, 30);
        assert_eq!(row.xp, 270_000);
    }

    #[test]
    fn refuses_a_record_of_another_shape() {
        let record = Record {
            index: 0,
            offset: 0,
            len: 0,
            version: None,
            fields: vec![Value::U32(1)],
        };
        assert!(XpRow::of(&record).is_none());
    }
}
