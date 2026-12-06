// SPDX-License-Identifier: GPL-3.0-or-later
//! Chunk 9006, `CResUnitRTS`: the RTS units (`docs/spec/SF2-DB.md`).
//!
//! The record is the [`UnitShare`] and then the part this class adds — a version byte, five fixed
//! reads, 12 bytes, two bytes, the attack list, one `0x00728400` list and two `u16` lists
//! (`src: 0x0071e250`). Offsets of that part count from its own first byte.

use crate::plan::Record;

use super::unit::{AttackList, UnitShare};
use super::{blob_at, blob_u32, group_at, list_at, u16_at, u32_at, u8_at};

/// The part 9006 reads after the share.
#[derive(Debug, Clone, Copy)]
pub struct RtsUnit<'a> {
    share: UnitShare<'a>,
    tail: &'a [crate::plan::Value],
}

impl<'a> RtsUnit<'a> {
    /// The RTS view of a decoded 9006 record, or `None` when it does not carry this shape.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        let share = UnitShare::of(record)?;
        let tail = record.fields.get(1..)?;
        // `u8 version, u8, u32, u8, 12 B, u8, u8, attack list, three lists`.
        match (tail.first(), blob_at(tail, 4), group_at(tail, 7)) {
            (Some(crate::plan::Value::U8(_)), Some(_), Some(_)) if tail.len() >= 11 => {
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

    /// The version byte this class checks (`+0x00`; 1 in every shipped record).
    #[must_use]
    pub fn version(&self) -> Option<u8> {
        u8_at(self.tail, 0)
    }

    /// `+0x01`: the population cost, 0…5 (`src: 0x0071e1b0 [decomp]` getter of object `+0x158`;
    /// the production gate adds it to the owner's counters, `SF2-RTS-CANPRODUCE`).
    #[must_use]
    pub fn pop_cost(&self) -> Option<u8> {
        u8_at(self.tail, 1)
    }

    /// `+0x02`: the production time in milliseconds, 0…75,000 (`src: 0x0071e1c0 [decomp]` getter
    /// of object `+0x15c`; `SF2-RTS-PRODUCE`).
    #[must_use]
    pub fn build_time_ms(&self) -> Option<u32> {
        u32_at(self.tail, 2)
    }

    /// `+0x06`: unnamed (1…7 over the shipped records).
    #[must_use]
    pub fn unknown_0x06(&self) -> Option<u8> {
        u8_at(self.tail, 3)
    }

    /// The first word of the 12 bytes at `+0x07`; unnamed.
    #[must_use]
    pub fn unknown_0x07(&self) -> Option<u32> {
        blob_u32(blob_at(self.tail, 4)?, 0)
    }

    /// The second word of those 12 bytes (`+0x0b`); unnamed.
    #[must_use]
    pub fn unknown_0x0b(&self) -> Option<u32> {
        blob_u32(blob_at(self.tail, 4)?, 1)
    }

    /// The third word of those 12 bytes (`+0x0f`); unnamed.
    #[must_use]
    pub fn unknown_0x0f(&self) -> Option<u32> {
        blob_u32(blob_at(self.tail, 4)?, 2)
    }

    /// `+0x13`: unnamed.
    #[must_use]
    pub fn unknown_0x13(&self) -> Option<u8> {
        u8_at(self.tail, 5)
    }

    /// `+0x14`: unnamed (0…4 over the shipped records).
    #[must_use]
    pub fn unknown_0x14(&self) -> Option<u8> {
        u8_at(self.tail, 6)
    }

    /// The RTS unit's attack list (`+0x15`).
    #[must_use]
    pub fn attacks(&self) -> Option<AttackList<'a>> {
        group_at(self.tail, 7).and_then(AttackList::of)
    }

    /// The production cost list (`u8 goods kind, u16 amount` per entry; `src: 0x0071e190
    /// [decomp]` getter of object `+0x174`, read entry by entry by the gate,
    /// `SF2-RTS-CANPRODUCE`). Kind 4 is silver and 5 lenya (`SF2-RTS-GOODS`).
    #[must_use]
    pub fn costs(&self) -> Vec<(u8, u16)> {
        let Some(entries) = list_at(self.tail, 8) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| (u8_at(entry, 0).unwrap_or(0), u16_at(entry, 1).unwrap_or(0)))
            .collect()
    }

    /// The buildings this unit requires: ids of chunk 9008 (`src: 0x0071e1d0 [decomp]` getter of
    /// object `+0x170`, tested by `src: 0x007e1ea0 [decomp]`; `SF2-RTS-PRODUCE`). A **requirement**
    /// only: the unit's trainer is the producing building row's `trained_units` list, and at least
    /// one of these ids must be a finished building of the player (every shipped row names one
    /// distinct id).
    #[must_use]
    pub fn building_ids(&self) -> Vec<u16> {
        let Some(entries) = list_at(self.tail, 9) else {
            return Vec::new();
        };
        entries
            .iter()
            .filter_map(|entry| u16_at(entry, 0))
            .collect()
    }

    /// The building upgrade ids the unit needs (`src: 0x0071e1e0 [decomp]` getter of object
    /// `+0x184`, tested per id by `src: 0x007e1ea0 [decomp]`; `SF2-RTS-PRODUCE`).
    #[must_use]
    pub fn unit_upgrade_ids(&self) -> Vec<u16> {
        let Some(entries) = list_at(self.tail, 10) else {
            return Vec::new();
        };
        entries
            .iter()
            .filter_map(|entry| u16_at(entry, 0))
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
    use super::RtsUnit;
    use crate::plan::{Record, Value};
    use crate::tables::unit::tests_support::share;

    fn record() -> Record {
        let fields = vec![
            Value::Group(share(2)),
            Value::U8(1),
            Value::U8(2),
            Value::U32(5000),
            Value::U8(3),
            Value::Blob(vec![0; 12]),
            Value::U8(1),
            Value::U8(2),
            Value::Group(vec![Value::U8(1), Value::List(Vec::new())]),
            Value::List(vec![vec![Value::U8(4), Value::U16(20)]]),
            Value::List(vec![vec![Value::U16(124)], vec![Value::U16(189)]]),
            Value::List(vec![vec![Value::U16(10)]]),
        ];
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: None,
            fields,
        }
    }

    #[test]
    fn decodes_the_share_and_the_rts_part() {
        let record = record();
        let unit = RtsUnit::of(&record).expect("an RTS record");
        assert_eq!(
            unit.share().category(),
            Some(crate::tables::UnitCategory::Rts)
        );
        assert_eq!(unit.version(), Some(1));
        assert_eq!(unit.pop_cost(), Some(2));
        assert_eq!(unit.build_time_ms(), Some(5000));
        assert_eq!(unit.unknown_0x06(), Some(3));
        assert_eq!(unit.unknown_0x07(), Some(0));
        assert_eq!(unit.unknown_0x13(), Some(1));
        assert_eq!(unit.unknown_0x14(), Some(2));
        assert!(unit.attacks().is_some());
        assert_eq!(unit.costs(), vec![(4, 20)]);
        assert_eq!(unit.building_ids(), vec![124, 189]);
        assert_eq!(unit.unit_upgrade_ids(), vec![10]);
    }
}
