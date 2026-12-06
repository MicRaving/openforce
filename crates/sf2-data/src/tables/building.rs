// SPDX-License-Identifier: GPL-3.0-or-later
//! Chunks 9007 `CResBuildingNPC` and 9008 `CResBuildingRTS`: the buildings
//! (`docs/spec/SF2-DB.md`, `src: 0x00726b60` and `src: 0x0071da80`).
//!
//! Both classes read the same shared body first — the `CResBuildingCommon` share at `0x00726b60`:
//! **version byte 6**, nine fixed reads, four narrow strings, then the three helper shares every
//! building class owns — and then a version byte of their own. 9007 adds nothing after it; 9008
//! adds its own fields and its upgrade list (`src: 0x00725440`).
//!
//! Only three fields of the shared body have a source: the record's id (the first `u16`, a unique
//! key per record), its name (the first string) and the faction it belongs to (the third string,
//! one of `Beast`/`Clans`/`Demon`/`Pact`/`Realm`/`Undead`/`PlaceHolder` in every record of the
//! shipped data). Everything else is `unknown_<offset>`, counted from the share's first byte.

use crate::plan::{Record, Value};

use super::unit::Listing;
use super::{group_at, list_at, str_at, u16_at, u32_at, u8_at};

/// Index of the string that carries the record's name.
const NAME: usize = 10;
/// Index of the string that carries the faction.
const FACTION: usize = 12;
/// Index of the `0x00720000` list: the building's model parts.
const MODELS: usize = 15;
/// Index of the `0x00727a30` list: the spell manager.
const SPELLS: usize = 14;
/// Index of the `0x00727b80` list: pairs whose second word the loader discards.
const PAIRS: usize = 16;

/// One model part of a building.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuildingModel {
    /// The leading word (`0x00720000`'s first read); unnamed.
    pub unknown_0x00: u32,
    /// The attachment slot (1, 2, 3, 25, 42, 44…51 in the shipped data).
    pub slot: u8,
    /// The second byte, 0 in every shipped record; unnamed.
    pub unknown_0x05: u8,
    /// The model path (`base/gfx/buildings/...`).
    pub path: String,
    /// The addon animation path (`..._animation`), empty where the part has none.
    pub animation: String,
}

/// The `CResBuildingCommon` share of one building record.
#[derive(Debug, Clone, Copy)]
pub struct BuildingShare<'a> {
    inner: &'a [Value],
}

impl<'a> BuildingShare<'a> {
    /// The share of a decoded building record, or `None` when it does not open with one.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        let inner = group_at(&record.fields, 0)?;
        // Version byte 6, then the share's own reads: 17 fields in the shipped records.
        match (inner.first(), inner.get(NAME)) {
            (Some(Value::U8(6)), Some(Value::Str(_))) if inner.len() >= 17 => Some(Self { inner }),
            _ => None,
        }
    }

    /// The version byte of the shared body (`+0x00`; 6 in every shipped record).
    #[must_use]
    pub fn version(&self) -> Option<u8> {
        u8_at(self.inner, 0)
    }

    /// The building's id (`+0x01`): a unique key per record (115…189 in the base database).
    #[must_use]
    pub fn id(&self) -> Option<u16> {
        u16_at(self.inner, 1)
    }

    /// `+0x03`: unnamed.
    #[must_use]
    pub fn unknown_0x03(&self) -> Option<u8> {
        u8_at(self.inner, 2)
    }

    /// `+0x04`: the building's maximum health (`src: 0x00725c30 [decomp]`, `SF2-RTS-BUILD`).
    #[must_use]
    pub fn health_max(&self) -> Option<u16> {
        u16_at(self.inner, 3)
    }

    /// `+0x06`: unnamed.
    #[must_use]
    pub fn unknown_0x06(&self) -> Option<u16> {
        u16_at(self.inner, 4)
    }

    /// `+0x08`: unnamed.
    #[must_use]
    pub fn unknown_0x08(&self) -> Option<u16> {
        u16_at(self.inner, 5)
    }

    /// `+0x0a`: unnamed (73…814 over the base records).
    #[must_use]
    pub fn unknown_0x0a(&self) -> Option<u32> {
        u32_at(self.inner, 6)
    }

    /// `+0x0e` and `+0x12`: the two footprint floats the placement test needs (3.0 and 5.0/6.0
    /// on the RTS records; reads 8 and 9 of the share loader `src: 0x00726b60 [decomp]`,
    /// `SF2-RTS-BUILD-SITE`; the role is that spec entry's reading, `conf: medium`).
    #[must_use]
    pub fn footprint(&self) -> Option<(f32, f32)> {
        Some((
            f32::from_bits(u32_at(self.inner, 7)?),
            f32::from_bits(u32_at(self.inner, 8)?),
        ))
    }

    /// `+0x16`: unnamed.
    #[must_use]
    pub fn unknown_0x16(&self) -> Option<u8> {
        u8_at(self.inner, 9)
    }

    /// The building's name (`+0x17`, the first string).
    #[must_use]
    pub fn name(&self) -> Option<&'a str> {
        str_at(self.inner, NAME)
    }

    /// The second string: the name with an editor suffix in two records, so it stays unnamed.
    #[must_use]
    pub fn unknown_string(&self) -> Option<&'a str> {
        str_at(self.inner, 11)
    }

    /// The faction the building belongs to (the third string).
    #[must_use]
    pub fn faction(&self) -> Option<&'a str> {
        str_at(self.inner, FACTION)
    }

    /// The fourth string: `LAN` in one record, empty in every other.
    #[must_use]
    pub fn unknown_string_last(&self) -> Option<&'a str> {
        str_at(self.inner, 13)
    }

    /// The building's model parts, in database order.
    #[must_use]
    pub fn models(&self) -> Vec<BuildingModel> {
        models(self.inner, MODELS)
    }

    /// The entries of the share's spell manager.
    #[must_use]
    pub fn listed(&self) -> Vec<Listing> {
        listed(self.inner, SPELLS)
    }

    /// The `0x00727b80` pairs (`vec8`): the first word is stored, the second discarded.
    #[must_use]
    pub fn pairs(&self) -> Vec<(u32, u32)> {
        pairs(self.inner, PAIRS)
    }
}

/// Chunk 9007, `CResBuildingNPC`: the shared body and the class's own version byte, nothing else.
#[derive(Debug, Clone, Copy)]
pub struct BuildingNpc<'a> {
    share: BuildingShare<'a>,
    version: Option<u8>,
}

impl<'a> BuildingNpc<'a> {
    /// The NPC-building view of a decoded 9007 record.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        let share = BuildingShare::of(record)?;
        let version = u8_at(&record.fields, 1)?;
        Some(Self {
            share,
            version: Some(version),
        })
    }

    /// The shared body.
    #[must_use]
    pub fn share(&self) -> BuildingShare<'a> {
        self.share
    }

    /// The version byte the class reads after the shared body (1 in every shipped record).
    #[must_use]
    pub fn version(&self) -> Option<u8> {
        self.version
    }
}

/// Chunk 9008, `CResBuildingRTS`: the shared body, a version byte, its own fields and its upgrades.
#[derive(Debug, Clone, Copy)]
pub struct BuildingRts<'a> {
    share: BuildingShare<'a>,
    tail: &'a [Value],
}

impl<'a> BuildingRts<'a> {
    /// The RTS-building view of a decoded 9008 record.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        let share = BuildingShare::of(record)?;
        let tail = record.fields.get(1..)?;
        // `u8 version, u8, u32, u8, u8, u16, str, upgrade list, two u16 lists, res list, u32 list`.
        match (tail.first(), str_at(tail, 6), list_at(tail, 7)) {
            (Some(Value::U8(_)), Some(_), Some(_)) if tail.len() >= 12 => {
                Some(Self { share, tail })
            }
            _ => None,
        }
    }

    /// The shared body.
    #[must_use]
    pub fn share(&self) -> BuildingShare<'a> {
        self.share
    }

    /// The version byte the class reads after the shared body (`+0x00`; 1 in every record).
    #[must_use]
    pub fn version(&self) -> Option<u8> {
        u8_at(self.tail, 0)
    }

    /// `+0x01`: unnamed.
    #[must_use]
    pub fn unknown_0x01(&self) -> Option<u8> {
        u8_at(self.tail, 1)
    }

    /// `+0x02`: the construction time in milliseconds (`src: 0x0071da80 [decomp]`, object
    /// `+0x10c`; `SF2-RTS-BUILDCOST`).
    #[must_use]
    pub fn build_time_ms(&self) -> Option<u32> {
        u32_at(self.tail, 2)
    }

    /// `+0x06`: unnamed.
    #[must_use]
    pub fn unknown_0x06(&self) -> Option<u8> {
        u8_at(self.tail, 3)
    }

    /// `+0x07`: unnamed.
    #[must_use]
    pub fn unknown_0x07(&self) -> Option<u8> {
        u8_at(self.tail, 4)
    }

    /// `+0x08`: the unit limit the building adds to its owner (`src: 0x0071cdf0 [decomp]` getter
    /// of object `+0x116`; the player's limit is the sum, `SF2-RTS-POP`).
    #[must_use]
    pub fn unit_limit(&self) -> Option<u16> {
        u16_at(self.tail, 5)
    }

    /// The icon path (`base/gfx/ui/icon/buildings/...`, `[data]`).
    #[must_use]
    pub fn icon_path(&self) -> Option<&'a str> {
        str_at(self.tail, 6)
    }

    /// The upgrade list (`0x00725440` per entry).
    #[must_use]
    pub fn upgrades(&self) -> Vec<BuildingUpgrade<'a>> {
        let Some(entries) = list_at(self.tail, 7) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| BuildingUpgrade { fields: entry })
            .collect()
    }

    /// The first `u16` list after the upgrades: unnamed.
    #[must_use]
    pub fn unknown_list(&self) -> Vec<u16> {
        u16_list(self.tail, 8)
    }

    /// The second `u16` list: unnamed.
    #[must_use]
    pub fn unknown_list_second(&self) -> Vec<u16> {
        u16_list(self.tail, 9)
    }

    /// The construction cost list (`u8 goods kind, u16 amount`; `src: 0x00728400 [decomp]`
    /// reader; mostly stone, a kind may repeat, `SF2-RTS-BUILDCOST`).
    #[must_use]
    pub fn costs(&self) -> Vec<(u8, u16)> {
        let Some(entries) = list_at(self.tail, 10) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| (u8_at(entry, 0).unwrap_or(0), u16_at(entry, 1).unwrap_or(0)))
            .collect()
    }

    /// The units this building's menu trains: ids of chunk 9006 (the `u32` list the class ends
    /// with). The engine's trainable map is built from the building rows' copies of it
    /// (`src: 0x00A52300 [decomp]`), and the shipped data is coherent: the Realm Castle 119 lists
    /// 70-73 and 81, the headquarter 131 the worker 69, the Titan 80 and the soldier 81, and the
    /// buildings that train nothing leave the list empty (the blacksmith 128, the order stronghold
    /// 124 - both are requirement rows). `SF2-RTS-PRODUCE`, `SF2-AI-BOOK`.
    #[must_use]
    pub fn trained_units(&self) -> Vec<u32> {
        let Some(entries) = list_at(self.tail, 11) else {
            return Vec::new();
        };
        entries
            .iter()
            .filter_map(|entry| u32_at(entry, 0))
            .collect()
    }
}

/// One entry of a building's upgrade list (`0x00725440`, `CResBuildingUpgrade`).
///
/// The entry carries a version byte of its own (1), seven fixed reads, three strings and the same
/// three container shares a building has; no source names any of them, so the fields stay
/// `unknown_<offset>` (counted from the entry's version byte).
#[derive(Debug, Clone, Copy)]
pub struct BuildingUpgrade<'a> {
    fields: &'a [Value],
}

impl<'a> BuildingUpgrade<'a> {
    /// The version byte the entry's loader checks (`+0x00`).
    #[must_use]
    pub fn version(&self) -> Option<u8> {
        u8_at(self.fields, 0)
    }

    /// `+0x01`: the upgrade id (HQ: 11, 12, 13; `src: 0x00725440 [decomp]` loader order; the ids
    /// are the ones the unit records' `unit_upgrade_ids` name, `SF2-RTS-UPGRADE`).
    #[must_use]
    pub fn upgrade_id(&self) -> Option<u16> {
        u16_at(self.fields, 1)
    }

    /// `+0x03`: unnamed.
    #[must_use]
    pub fn unknown_0x03(&self) -> Option<u16> {
        u16_at(self.fields, 2)
    }

    /// `+0x05`: unnamed.
    #[must_use]
    pub fn unknown_0x05(&self) -> Option<u16> {
        u16_at(self.fields, 3)
    }

    /// `+0x07`: the upgrade time in milliseconds (30000 for the HQ levels; `src: 0x00725440
    /// [decomp]` loader, `SF2-RTS-UPGRADE`).
    #[must_use]
    pub fn build_time_ms(&self) -> Option<u32> {
        u32_at(self.fields, 4)
    }

    /// `+0x0b`: the unit-limit bonus a completed upgrade adds (`src: 0x0071b5e0 [decomp]` getter
    /// of object `+0x48`; summed into the owner's limit, `SF2-RTS-POP`).
    #[must_use]
    pub fn unit_limit_bonus(&self) -> Option<u16> {
        u16_at(self.fields, 5)
    }

    /// `+0x0d`: unnamed.
    #[must_use]
    pub fn unknown_0x0d(&self) -> Option<u8> {
        u8_at(self.fields, 6)
    }

    /// `+0x0e`: unnamed.
    #[must_use]
    pub fn unknown_0x0e(&self) -> Option<u8> {
        u8_at(self.fields, 7)
    }

    /// The first of the entry's three strings (`+0x0f`); unnamed.
    #[must_use]
    pub fn unknown_string(&self) -> Option<&'a str> {
        str_at(self.fields, 8)
    }

    /// The second string; unnamed.
    #[must_use]
    pub fn unknown_string_second(&self) -> Option<&'a str> {
        str_at(self.fields, 9)
    }

    /// The third string; unnamed.
    #[must_use]
    pub fn unknown_string_third(&self) -> Option<&'a str> {
        str_at(self.fields, 10)
    }

    /// The `0x00727b80` pairs.
    #[must_use]
    pub fn pairs(&self) -> Vec<(u32, u32)> {
        pairs(self.fields, 11)
    }

    /// The first `u16` list; unnamed.
    #[must_use]
    pub fn unknown_list(&self) -> Vec<u16> {
        u16_list(self.fields, 12)
    }

    /// The second `u16` list; unnamed.
    #[must_use]
    pub fn unknown_list_second(&self) -> Vec<u16> {
        u16_list(self.fields, 13)
    }

    /// The upgrade's cost list (`u8 goods kind, u16 amount`; `src: 0x00725440 [decomp]` reads a
    /// cost list per entry; HQ level 1: 300 stone, `SF2-RTS-UPGRADE`).
    #[must_use]
    pub fn costs(&self) -> Vec<(u8, u16)> {
        let Some(entries) = list_at(self.fields, 14) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| (u8_at(entry, 0).unwrap_or(0), u16_at(entry, 1).unwrap_or(0)))
            .collect()
    }

    /// The first `0x00720000` list; unnamed.
    #[must_use]
    pub fn unknown_models(&self) -> Vec<BuildingModel> {
        models(self.fields, 15)
    }

    /// The second `0x00720000` list; unnamed.
    #[must_use]
    pub fn unknown_models_second(&self) -> Vec<BuildingModel> {
        models(self.fields, 16)
    }

    /// The entry's spell manager.
    #[must_use]
    pub fn listed(&self) -> Vec<Listing> {
        listed(self.fields, 17)
    }
}

fn models(fields: &[Value], at: usize) -> Vec<BuildingModel> {
    let Some(entries) = list_at(fields, at) else {
        return Vec::new();
    };
    entries
        .iter()
        .map(|entry| BuildingModel {
            unknown_0x00: u32_at(entry, 0).unwrap_or(0),
            slot: u8_at(entry, 1).unwrap_or(0),
            unknown_0x05: u8_at(entry, 2).unwrap_or(0),
            path: str_at(entry, 3).unwrap_or("").to_string(),
            animation: str_at(entry, 4).unwrap_or("").to_string(),
        })
        .collect()
}

fn listed(fields: &[Value], at: usize) -> Vec<Listing> {
    let Some(group) = group_at(fields, at) else {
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

fn pairs(fields: &[Value], at: usize) -> Vec<(u32, u32)> {
    let Some(entries) = list_at(fields, at) else {
        return Vec::new();
    };
    entries
        .iter()
        .map(|entry| (u32_at(entry, 0).unwrap_or(0), u32_at(entry, 1).unwrap_or(0)))
        .collect()
}

fn u16_list(fields: &[Value], at: usize) -> Vec<u16> {
    let Some(entries) = list_at(fields, at) else {
        return Vec::new();
    };
    entries
        .iter()
        .filter_map(|entry| u16_at(entry, 0))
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
    use super::{BuildingNpc, BuildingRts, BuildingShare};
    use crate::plan::{Record, Value};

    fn share() -> Vec<Value> {
        vec![
            Value::U8(6),
            Value::U16(115),
            Value::U8(1),
            Value::U16(4000),
            Value::U16(0),
            Value::U16(0),
            Value::U32(73),
            Value::U32(3.0_f32.to_bits()),
            Value::U32(4.0_f32.to_bits()),
            Value::U8(0),
            Value::Str("Realm Castle".into()),
            Value::Str("Realm Castle".into()),
            Value::Str("Realm".into()),
            Value::Str(String::new()),
            Value::Group(vec![Value::U8(1), Value::U32(0), Value::List(Vec::new())]),
            Value::List(vec![vec![
                Value::U32(34),
                Value::U8(1),
                Value::U8(0),
                Value::Str("base/gfx/buildings/realm/castle".into()),
                Value::Str(String::new()),
            ]]),
            Value::List(Vec::new()),
        ]
    }

    fn record(fields: Vec<Value>) -> Record {
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: None,
            fields,
        }
    }

    #[test]
    fn names_the_id_name_and_faction_of_the_shared_body() {
        let npc = record(vec![Value::Group(share()), Value::U8(1)]);
        let building = BuildingNpc::of(&npc).expect("a building record");
        let shared = building.share();
        assert_eq!(shared.version(), Some(6));
        assert_eq!(shared.id(), Some(115));
        assert_eq!(shared.name(), Some("Realm Castle"));
        assert_eq!(shared.faction(), Some("Realm"));
        assert_eq!(shared.unknown_0x03(), Some(1));
        assert_eq!(shared.health_max(), Some(4000));
        assert_eq!(shared.footprint(), Some((3.0, 4.0)));
        let models = shared.models();
        assert_eq!(models.len(), 1);
        assert_eq!(models[0].slot, 1);
        assert!(models[0].path.ends_with("castle"));
        assert_eq!(building.version(), Some(1));

        // The version byte is checked: a record that is not version 6 has no share.
        let mut wrong = vec![Value::Group(share()), Value::U8(1)];
        if let Some(Value::Group(body)) = wrong.first_mut() {
            if let Some(first) = body.first_mut() {
                *first = Value::U8(7);
            }
        }
        assert!(BuildingShare::of(&record(wrong)).is_none());
    }

    #[test]
    fn decodes_the_rts_part_and_its_upgrades() {
        let mut fields = vec![Value::Group(share()), Value::U8(1)];
        fields.push(Value::U8(2));
        fields.push(Value::U32(3));
        fields.push(Value::U8(4));
        fields.push(Value::U8(0));
        fields.push(Value::U16(0));
        fields.push(Value::Str("Realm Castle".into()));
        fields.push(Value::List(vec![vec![
            Value::U8(1),
            Value::U16(10),
            Value::U16(20),
            Value::U16(30),
            Value::U32(40),
            Value::U16(50),
            Value::U8(60),
            Value::U8(0),
            Value::Str("base/gfx/ui/icon/up".into()),
            Value::Str(String::new()),
            Value::Str(String::new()),
            Value::List(Vec::new()),
            Value::List(Vec::new()),
            Value::List(Vec::new()),
            Value::List(Vec::new()),
            Value::List(Vec::new()),
            Value::List(Vec::new()),
            Value::Group(vec![Value::U8(1), Value::U32(0), Value::List(Vec::new())]),
        ]]));
        fields.push(Value::List(vec![vec![Value::U16(1)]]));
        fields.push(Value::List(Vec::new()));
        fields.push(Value::List(vec![vec![Value::U8(5), Value::U16(100)]]));
        fields.push(Value::List(vec![vec![Value::U32(7)]]));
        let record = record(fields);
        let building = BuildingRts::of(&record).expect("an RTS building record");
        assert_eq!(building.version(), Some(1));
        assert_eq!(building.unknown_0x01(), Some(2));
        assert_eq!(building.build_time_ms(), Some(3));
        assert_eq!(building.unit_limit(), Some(0));
        assert_eq!(building.icon_path(), Some("Realm Castle"));
        let upgrades = building.upgrades();
        assert_eq!(upgrades.len(), 1);
        let upgrade = upgrades[0];
        assert_eq!(upgrade.version(), Some(1));
        assert_eq!(upgrade.upgrade_id(), Some(10));
        assert_eq!(upgrade.unknown_0x03(), Some(20));
        assert_eq!(upgrade.build_time_ms(), Some(40));
        assert_eq!(upgrade.unit_limit_bonus(), Some(50));
        assert_eq!(upgrade.costs(), Vec::<(u8, u16)>::new());
        assert_eq!(upgrade.unknown_0x0d(), Some(60));
        assert_eq!(upgrade.unknown_string(), Some("base/gfx/ui/icon/up"));
        assert!(upgrade.listed().is_empty());
        assert_eq!(building.unknown_list(), vec![1]);
        assert!(building.unknown_list_second().is_empty());
        assert_eq!(building.costs(), vec![(5, 100)]);
        assert_eq!(building.trained_units(), vec![7]);
    }
}
