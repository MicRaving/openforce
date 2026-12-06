// SPDX-License-Identifier: GPL-3.0-or-later
//! Chunk 9029, `CResPlayerTemplate`: a player template's avatar, buildings, rows and heroes
//! (`docs/spec/SF2-DB.md`; `src: 0x0071a200`).
//!
//! A record is version 4, the template's id, the **chunk 9028 avatar record id**, the template's
//! name, a `(u16, u32)` building list, a `u32` list, a row list (`0x00719e40`), a `(u32, u8)` list
//! and the template's hero list (a `u32` list).
//!
//! `CRPGData` (`src: 0x007cd090`, `SF2-HEROES-A-TEMPLATE`) consumes them in this order: the
//! building list through `0x007d4c50` (each pair names a chunk-9008 building, or an upgrade whose
//! parent building is used, and lands in one of the player's four building stores), the avatar id
//! through `0x007a4120` into `0x007cb4d0` (the avatar's stat block), the rows into the item
//! container, and the last `u32` list through `0x007ccaa0` for each hero (its chunk 9049 record).
//! The hero list and the avatar id are named; a direct building id is a 9008 id and an upgrade id a
//! 9008 upgrade, proven by the getters `0x006f1a00` (`CResMain::BuildingGetRTS`) and `0x006f1a50`
//! (`CResMain::BuildingUpgradeGet`).

use crate::plan::{Record, Value};

use super::{list_at, str_at, u16_at, u32_at, u8_at};

/// One hero of a template's roster: the hero's id in chunk 9049.
pub type TemplateHero = u32;

/// One entry of a template's building list.
///
/// Exactly one of the two ids is non-zero in every shipped entry (`[data]`): either the template
/// names a chunk-9008 building directly, or it names a chunk-9008 upgrade and the engine takes the
/// parent building from the upgrade record's `+0x3e` (`src: 0x006f1a00`, `0x006f1a50`,
/// `0x00724cd0`, `0x007d4c50`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemplateBuilding {
    /// The `u16` (`+0x00`): a building's id in chunk 9008, or 0 when `upgrade` names one.
    pub building: u16,
    /// The `u32` (`+0x02`): an upgrade's id in chunk 9008, or 0 when `building` is set.
    pub upgrade: u32,
}

/// One row of the template's row list (`0x00719e40`): `u8, u32, u32, u32, u32, u16, u8`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemplateRow {
    /// `+0x00`: unnamed.
    pub unknown_0x00: u8,
    /// `+0x01`: unnamed.
    pub unknown_0x01: u32,
    /// `+0x05`: unnamed.
    pub unknown_0x05: u32,
    /// `+0x09`: unnamed.
    pub unknown_0x09: u32,
    /// `+0x0d`: unnamed.
    pub unknown_0x0d: u32,
    /// `+0x11`: unnamed.
    pub unknown_0x11: u16,
    /// `+0x13`: unnamed.
    pub unknown_0x13: u8,
}

/// One decoded 9029 record.
#[derive(Debug, Clone, Copy)]
pub struct PlayerTemplate<'a> {
    fields: &'a [Value],
}

impl<'a> PlayerTemplate<'a> {
    /// The view of a decoded 9029 record.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        let fields = record.fields.as_slice();
        match (fields.first(), fields.get(2)) {
            (Some(Value::U32(_)), Some(Value::Str(_))) if fields.len() >= 8 => {
                Some(Self { fields })
            }
            _ => None,
        }
    }

    /// The template's id (`+0x01`), the key `CResMain::PlayerTemplateGet` asks for.
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        u32_at(self.fields, 0)
    }

    /// The chunk 9028 avatar record the template starts the player with (`+0x05`; `0x007cd090` gets
    /// it through `0x007a4120` and builds the avatar's stat block with `0x007cb4d0`).
    #[must_use]
    pub fn avatar_id(&self) -> Option<u32> {
        u32_at(self.fields, 1)
    }

    /// The template's name (`+0x09`), e.g. `Lvl 01_Iron Fields`, `PVP_BERSERKER`.
    #[must_use]
    pub fn name(&self) -> Option<&'a str> {
        str_at(self.fields, 2)
    }

    /// The template's building list: chunk-9008 buildings and upgrades (`0x007d4c50`).
    #[must_use]
    pub fn buildings(&self) -> Vec<TemplateBuilding> {
        let Some(entries) = list_at(self.fields, 3) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| TemplateBuilding {
                building: u16_at(entry, 0).unwrap_or(0),
                upgrade: u32_at(entry, 1).unwrap_or(0),
            })
            .collect()
    }

    /// The first `u32` list: empty in every shipped record.
    #[must_use]
    pub fn unknown_ids(&self) -> Vec<u32> {
        ids(self.fields, 4)
    }

    /// The template's row list (`0x00719e40`): unnamed.
    #[must_use]
    pub fn rows(&self) -> Vec<TemplateRow> {
        let Some(entries) = list_at(self.fields, 5) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| TemplateRow {
                unknown_0x00: u8_at(entry, 0).unwrap_or(0),
                unknown_0x01: u32_at(entry, 1).unwrap_or(0),
                unknown_0x05: u32_at(entry, 2).unwrap_or(0),
                unknown_0x09: u32_at(entry, 3).unwrap_or(0),
                unknown_0x0d: u32_at(entry, 4).unwrap_or(0),
                unknown_0x11: u16_at(entry, 5).unwrap_or(0),
                unknown_0x13: u8_at(entry, 6).unwrap_or(0),
            })
            .collect()
    }

    /// The heroes the template starts with (`0x00663750`'s `u32` list): every id is an id of chunk
    /// 9049 (`[data]`), the hero table the template's roster starts from.
    #[must_use]
    pub fn heroes(&self) -> Vec<TemplateHero> {
        ids(self.fields, 7)
    }

    /// The `0x00719bf0` list (`u32, u8` per entry) before the roster: empty in every shipped record.
    #[must_use]
    pub fn unknown_pairs(&self) -> Vec<(u32, u8)> {
        let Some(entries) = list_at(self.fields, 6) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| (u32_at(entry, 0).unwrap_or(0), u8_at(entry, 1).unwrap_or(0)))
            .collect()
    }
}

fn ids(fields: &[Value], at: usize) -> Vec<u32> {
    let Some(entries) = list_at(fields, at) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| u32_at(entry, 0))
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
    use super::PlayerTemplate;
    use crate::plan::{Record, Value};

    fn record() -> Record {
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: Some(4),
            fields: vec![
                Value::U32(2),
                Value::U32(1),
                Value::Str("TestMatz".into()),
                Value::List(vec![
                    vec![Value::U16(82), Value::U32(0)],
                    vec![Value::U16(0), Value::U32(10)],
                ]),
                Value::List(Vec::new()),
                Value::List(vec![vec![
                    Value::U8(1),
                    Value::U32(4),
                    Value::U32(0),
                    Value::U32(0),
                    Value::U32(0),
                    Value::U16(0),
                    Value::U8(1),
                ]]),
                Value::List(Vec::new()),
                Value::List(vec![
                    vec![Value::U32(6)],
                    vec![Value::U32(8)],
                    vec![Value::U32(9)],
                    vec![Value::U32(10)],
                ]),
            ],
        }
    }

    #[test]
    fn names_the_avatar_the_buildings_and_the_hero_roster() {
        let record = record();
        let template = PlayerTemplate::of(&record).expect("a template record");
        assert_eq!(template.id(), Some(2));
        assert_eq!(template.avatar_id(), Some(1));
        assert_eq!(template.name(), Some("TestMatz"));
        let buildings = template.buildings();
        assert_eq!(
            buildings,
            vec![
                super::TemplateBuilding {
                    building: 82,
                    upgrade: 0
                },
                super::TemplateBuilding {
                    building: 0,
                    upgrade: 10
                },
            ]
        );
        let rows = template.rows();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0].unknown_0x00, 1);
        assert_eq!(rows[0].unknown_0x11, 0);
        let heroes = template.heroes();
        assert_eq!(heroes, vec![6, 8, 9, 10]);
        assert!(template.unknown_ids().is_empty());
        assert!(template.unknown_pairs().is_empty());
    }
}
