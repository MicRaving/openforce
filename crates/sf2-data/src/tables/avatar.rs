// SPDX-License-Identifier: GPL-3.0-or-later
//! Chunk 9028, `CResUnitAvatar`: the RTS player's avatar (`docs/spec/SF2-DB.md`).
//!
//! The record is the [`UnitShare`] and then the part this class adds — a version byte, the look (a
//! chunk 9013 id), the level, the free skill points and the XP counter, a wide string, the
//! starting-equipment list, the learned-skill list and the spell manager (`src: 0x00729300`).
//! Offsets of that part count from its own first byte.
//!
//! The five tail reads are [`Avatar::look`], [`Avatar::level`], [`Avatar::skill_points`],
//! [`Avatar::xp`] and the learned-skill list: the getters `0x00729190`, `0x007291a0`, `0x007291d0`
//! and `0x0071e1a0` hand the first four to the RPG data (`src: 0x007cb4d0`) and `0x007cb4d0` learns
//! every id of the list without paying a point (`SF2-HEROES-A-AVATAR`).

use crate::plan::Record;

use super::hero::{starting_equipment, StartingEquipment};
use super::unit::{Listing, UnitShare};
use super::{group_at, list_at, u16_at, u32_at, u8_at, wstr_at};

/// The part 9028 reads after the share.
#[derive(Debug, Clone, Copy)]
pub struct Avatar<'a> {
    share: UnitShare<'a>,
    tail: &'a [crate::plan::Value],
}

impl<'a> Avatar<'a> {
    /// The avatar view of a decoded 9028 record, or `None` when it does not carry this shape.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        let share = UnitShare::of(record)?;
        let tail = record.fields.get(1..)?;
        // `u8 version, u16, u16, u8, u32 xp, wstr, list, u32 list, spell manager`.
        match (
            tail.first(),
            wstr_at(tail, 5),
            list_at(tail, 6),
            group_at(tail, 8),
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

    /// The version byte this class checks (`+0x00`; 2 in every shipped record).
    #[must_use]
    pub fn version(&self) -> Option<u8> {
        u8_at(self.tail, 0)
    }

    /// The look: the head record's id in chunk 9013 (`+0x01`; object `+0x158`).
    ///
    /// `0x00729190` hands it to the RPG data's head slot (`0x007c5120`), and the figure builder
    /// asks `CResMain::HeadGet` for it (`0x00772e50`, `SF2-HEROES-A-AVATAR`).
    #[must_use]
    pub fn look(&self) -> Option<u16> {
        u16_at(self.tail, 1)
    }

    /// The avatar's level (`+0x03`; object `+0x15a`; getter `0x007291a0`).
    ///
    /// A campaign's chapter level comes from here, not from the player template.
    #[must_use]
    pub fn level(&self) -> Option<u16> {
        u16_at(self.tail, 2)
    }

    /// The free skill points the record starts with (`+0x05`; object `+0x15c`; getter
    /// `0x007291d0`).
    #[must_use]
    pub fn skill_points(&self) -> Option<u8> {
        u8_at(self.tail, 3)
    }

    /// The avatar's experience (`+0x06`; object `+0x160`; getter `0x0071e1a0`).
    ///
    /// It is the XP counter, not a row index: the campaign avatars carry their level's row of chunk
    /// 9012 (0 at level 1, 3,430 at 7, 270,000 at 30), and the editor's test avatars carry other
    /// values (`SF2-HEROES-A-AVATAR`, and the measured range in `SF2-DB-FIELD-9028`).
    #[must_use]
    pub fn xp(&self) -> Option<u32> {
        u32_at(self.tail, 4)
    }

    /// The avatar's template or character name (the wide string after the XP counter).
    #[must_use]
    pub fn name(&self) -> Option<&'a str> {
        wstr_at(self.tail, 5)
    }

    /// The avatar's starting equipment, in database order.
    #[must_use]
    pub fn starting_equipment(&self) -> Vec<StartingEquipment> {
        list_at(self.tail, 6)
            .map(starting_equipment)
            .unwrap_or_default()
    }

    /// The skills the avatar has learned, as ids of chunk 9027 (`0x007cb4d0` inserts every id into
    /// the learned set and registers the node's spells, with no point paid).
    #[must_use]
    pub fn learned_skills(&self) -> Vec<u32> {
        let Some(entries) = list_at(self.tail, 7) else {
            return Vec::new();
        };
        entries
            .iter()
            .filter_map(|entry| u32_at(entry, 0))
            .collect()
    }

    /// The spell manager's entries (version byte 1, a count, three words per entry).
    #[must_use]
    pub fn listed(&self) -> Vec<Listing> {
        let Some(group) = group_at(self.tail, 8) else {
            return Vec::new();
        };
        let Some(entries) = list_at(group, 2) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| Listing {
                id: u32_at(entry, 0).unwrap_or(0),
                unknown_0x04: u32_at(entry, 1).unwrap_or(0),
                unknown_0x08: u32_at(entry, 2).unwrap_or(0),
            })
            .collect()
    }

    /// The old offset name of [`Avatar::look`], kept for `sf2-render`.
    #[doc(hidden)]
    #[must_use]
    pub fn unknown_0x01(&self) -> Option<u16> {
        self.look()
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
    use super::Avatar;
    use crate::plan::{Record, Value};
    use crate::tables::unit::tests_support::share;

    fn record() -> Record {
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: None,
            fields: vec![
                Value::Group(share(4)),
                Value::U8(2),
                Value::U16(66),
                Value::U16(0),
                Value::U8(20),
                Value::U32(270_000),
                Value::WStr("Andurielle".into()),
                Value::List(vec![vec![
                    Value::U16(1),
                    Value::U32(56),
                    Value::Blob(vec![0; 14]),
                ]]),
                Value::List(vec![vec![Value::U32(5)]]),
                Value::Group(vec![
                    Value::U8(1),
                    Value::U32(1),
                    Value::List(vec![vec![
                        Value::U32(2),
                        Value::U32(1.0_f32.to_bits()),
                        Value::U32(8),
                    ]]),
                ]),
            ],
        }
    }

    #[test]
    fn names_the_look_level_points_xp_and_learned_skills() {
        let record = record();
        let avatar = Avatar::of(&record).expect("an avatar record");
        assert_eq!(
            avatar.share().category(),
            Some(crate::tables::UnitCategory::Avatar)
        );
        assert_eq!(avatar.version(), Some(2));
        assert_eq!(avatar.look(), Some(66));
        assert_eq!(avatar.level(), Some(0));
        assert_eq!(avatar.skill_points(), Some(20));
        assert_eq!(avatar.xp(), Some(270_000));
        assert_eq!(avatar.name(), Some("Andurielle"));
        let items = avatar.starting_equipment();
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].item, 56);
        assert_eq!(avatar.learned_skills(), vec![5]);
        let listed = avatar.listed();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].id, 2);
    }
}
