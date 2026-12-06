// SPDX-License-Identifier: GPL-3.0-or-later
//! Chunk 9005, `CResUnitNPC`: the NPC units the campaigns place (`docs/spec/SF2-DB.md`).
//!
//! The record is the [`UnitShare`] and then the part this class adds — a version byte, 12 bytes and
//! the attack list (`SF2-DB-UNITLAYOUT`, `src: 0x0071dfb0`). Offsets of that part are counted from
//! its own first byte, because the share's strings put it at a different record offset in every
//! record.

use crate::plan::Record;

use super::unit::{AttackList, UnitShare};
use super::{blob_at, blob_u32, group_at, u8_at};

/// The part 9005 reads after the share: `u8 version (1)`, 12 B, the attack list.
#[derive(Debug, Clone, Copy)]
pub struct NpcUnit<'a> {
    share: UnitShare<'a>,
    tail: &'a [crate::plan::Value],
}

impl<'a> NpcUnit<'a> {
    /// The NPC view of a decoded 9005 record, or `None` when it does not carry this shape.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        let share = UnitShare::of(record)?;
        let tail = record.fields.get(1..)?;
        // `u8 version, 12 B, attack group`: the shape 9005's loader reads.
        match (tail.first(), blob_at(tail, 1), group_at(tail, 2)) {
            (Some(crate::plan::Value::U8(_)), Some(_), Some(_)) => Some(Self { share, tail }),
            _ => None,
        }
    }

    /// The record's unit base share.
    #[must_use]
    pub fn share(&self) -> UnitShare<'a> {
        self.share
    }

    /// The version byte this class checks (`+0x00` of its part; 1 in every shipped record).
    #[must_use]
    pub fn version(&self) -> Option<u8> {
        u8_at(self.tail, 0)
    }

    /// The first word of the 12 bytes that follow the version byte (`+0x01`); unnamed.
    #[must_use]
    pub fn unknown_0x01(&self) -> Option<u32> {
        blob_u32(blob_at(self.tail, 1)?, 0)
    }

    /// The second word of those 12 bytes (`+0x05`); unnamed.
    #[must_use]
    pub fn unknown_0x05(&self) -> Option<u32> {
        blob_u32(blob_at(self.tail, 1)?, 1)
    }

    /// The third word of those 12 bytes (`+0x09`); unnamed.
    #[must_use]
    pub fn unknown_0x09(&self) -> Option<u32> {
        blob_u32(blob_at(self.tail, 1)?, 2)
    }

    /// The NPC's attack list (`+0x0d`).
    #[must_use]
    pub fn attacks(&self) -> Option<AttackList<'a>> {
        group_at(self.tail, 2).and_then(AttackList::of)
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
    use super::NpcUnit;
    use crate::plan::{Record, Value};
    use crate::tables::unit::tests_support::share;

    fn record() -> Record {
        let mut fields = vec![Value::Group(share(1))];
        fields.push(Value::U8(1));
        fields.push(Value::Blob(vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]));
        fields.push(Value::Group(vec![
            Value::U8(1),
            Value::List(vec![vec![
                Value::U8(2),
                Value::U32(1500),
                Value::U8(1),
                Value::U8(15),
                Value::U32(0),
                Value::U32(0),
                Value::U32(0),
                Value::U16(0),
                Value::U32(1.0_f32.to_bits()),
                Value::U32(0),
                Value::U32(0),
                Value::U32(1),
                Value::List(vec![vec![
                    Value::U8(1),
                    Value::U32(6.0_f32.to_bits()),
                    Value::U32(24.0_f32.to_bits()),
                ]]),
            ]]),
        ]));
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: None,
            fields,
        }
    }

    #[test]
    fn decodes_the_share_and_the_npc_part() {
        let record = record();
        let npc = NpcUnit::of(&record).expect("an NPC record");
        assert_eq!(npc.share().id(), Some(72));
        assert_eq!(npc.share().health(), Some(180));
        assert_eq!(npc.version(), Some(1));
        assert_eq!(npc.unknown_0x01(), Some(0));
        assert_eq!(npc.unknown_0x05(), Some(0));
        assert_eq!(npc.unknown_0x09(), Some(0));
        let attacks = npc.attacks().expect("an attack list");
        assert_eq!(attacks.entries().len(), 1);
    }

    #[test]
    fn refuses_a_record_without_the_npc_part() {
        let fields = vec![Value::Group(share(1)), Value::U8(1)];
        let record = Record {
            index: 0,
            offset: 0,
            len: 0,
            version: None,
            fields,
        };
        assert!(NpcUnit::of(&record).is_none());
    }
}
