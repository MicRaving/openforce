// SPDX-License-Identifier: GPL-3.0-or-later
//! The unit family's shared head, and the attack list every unit carries
//! (`docs/spec/SF2-DB.md` SF2-DB-UNITID, SF2-DB-UNITLAYOUT, SF2-DB-FIELD, SF2-DB-LIST).
//!
//! Every unit record — 9005 NPC, 9006 RTS, 9028 avatar, 9049 hero — opens with one
//! [`Op::UnitBase`](crate::plan::Op::UnitBase) group, which is a `CResUnitID`, the class's version
//! byte, ten fixed fields, seven strings and three containers. This module names the whole share:
//! [`crate::units::UnitBase`] already reads the ten fixed fields and the first four strings, and
//! [`UnitShare`] adds what that earlier view left out — the category, subgroup and note strings, the
//! figure's attachment list and the two container lists — without a second implementation of the
//! fields it already names.
//!
//! Offsets in this file are the **object** offsets of `SF2-DB-UNITLAYOUT`'s table (`+0x04` id …),
//! because the class stores each read straight into its object, so the stream order is the object's
//! field order.

use crate::plan::{Record, Value};
use crate::units::UnitBase;

use super::{f32_at, group_at, list_at, str_at, u16_at, u32_at, u8_at};

/// The `CResUnitID` category: the unit's class, constant per chunk (`SF2-DB-UNITID`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UnitCategory {
    /// 1 — `CResUnitNPC` (chunk 9005).
    Npc,
    /// 2 — `CResUnitRTS` (chunk 9006).
    Rts,
    /// 3 — `CResUnitHero` (chunk 9049).
    Hero,
    /// 4 — `CResUnitAvatar` (chunk 9028).
    Avatar,
    /// A category the shipped data does not carry.
    Other(u32),
}

impl UnitCategory {
    /// The category word as the record carries it.
    #[must_use]
    pub fn from_number(number: u32) -> Self {
        match number {
            1 => Self::Npc,
            2 => Self::Rts,
            3 => Self::Hero,
            4 => Self::Avatar,
            other => Self::Other(other),
        }
    }

    /// The number the record writes.
    #[must_use]
    pub fn number(self) -> u32 {
        match self {
            Self::Npc => 1,
            Self::Rts => 2,
            Self::Hero => 3,
            Self::Avatar => 4,
            Self::Other(other) => other,
        }
    }
}

/// Index of the category string (`+0xd4`, `str[4]`).
const CATEGORY_TEXT: usize = 17;
/// Index of the subgroup label (`+0xf0`, `str[5]`).
const SUBGROUP: usize = 18;
/// Index of the free-text note (`+0x10c`, `str[6]`).
const NOTES: usize = 19;
/// Index of the `0x00720000` list: the figure's attached models (`vec64`).
const ATTACHMENTS: usize = 20;
/// Index of the `0x00727a30` list: the spell manager (`spellmgr`).
const SPELLS: usize = 21;
/// Index of the `0x00727b80` list: pairs whose second word the loader discards (`vec8`).
const PAIRS: usize = 22;

/// The unit base share of one record, with every field the sources name.
#[derive(Debug, Clone, Copy)]
pub struct UnitShare<'a> {
    base: UnitBase<'a>,
    inner: &'a [Value],
}

impl<'a> UnitShare<'a> {
    /// The share of a decoded unit record, or `None` when the record does not open with one.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        let base = UnitBase::of(record)?;
        let inner = group_at(&record.fields, 0)?;
        Some(Self { base, inner })
    }

    /// The earlier, partial view (`crate::units::UnitBase`).
    #[must_use]
    pub fn base(&self) -> UnitBase<'a> {
        self.base
    }

    /// The record's id (`+0x04`); unique within its class, not across classes.
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        self.base.id()
    }

    /// The unit's class (`+0x08`).
    #[must_use]
    pub fn category(&self) -> Option<UnitCategory> {
        self.base.category().map(UnitCategory::from_number)
    }

    /// The version byte the base's loader checks (1 in every shipped record).
    #[must_use]
    pub fn version(&self) -> Option<u8> {
        self.base.version()
    }

    /// Base health (`+0x4c`).
    #[must_use]
    pub fn health(&self) -> Option<u16> {
        self.base.health()
    }

    /// Base mana (`+0x4e`).
    #[must_use]
    pub fn mana(&self) -> Option<u16> {
        self.base.mana()
    }

    /// The armour class (`+0x50`), the value the damage pipeline subtracts as the target's armour
    /// aspect (id 10; `sf2rules` REPORT 2.2).
    #[must_use]
    pub fn armor_class(&self) -> Option<u16> {
        self.base.armor_class()
    }

    /// The race id (`+0x58`) handed to `CResMain::RaceGet`.
    #[must_use]
    pub fn race(&self) -> Option<u8> {
        self.base.race()
    }

    /// The flag byte (`+0x59`); the figure builder tests bits 0 and 1.
    #[must_use]
    pub fn flags(&self) -> Option<u8> {
        self.base.flags()
    }

    /// The figure box's second dimension (`+0x5a`; 2 or 6 in the shipped records).
    #[must_use]
    pub fn body_dimension(&self) -> Option<u16> {
        self.base.body_dimension()
    }

    /// The size class (`+0x5c`; 1, 2, 3 → a half-extent of 0.6, 1.2, 1.6).
    #[must_use]
    pub fn size_class(&self) -> Option<u8> {
        self.base.size_class()
    }

    /// The angle in degrees (`+0x5e`; 100, 300 or 600), multiplied by π/180 by the figure builder.
    #[must_use]
    pub fn angle_degrees(&self) -> Option<u16> {
        self.base.angle_degrees()
    }

    /// The figure path (`+0x64`, `str[0]`; every non-empty value starts `base/gfx/figures/`).
    #[must_use]
    pub fn figure_path(&self) -> Option<&'a str> {
        self.base.figure_path()
    }

    /// The sound set (`+0x80`, `str[1]`; `base/sound/*.xml`).
    #[must_use]
    pub fn sound_set(&self) -> Option<&'a str> {
        self.base.sound_set()
    }

    /// The display name (`+0x9c`, `str[2]`). Some records keep a trailing CRLF; avatars and heroes
    /// carry the literal `name` here and their display name comes from the language file
    /// (`SF2-DB-FIELD`).
    #[must_use]
    pub fn display_name(&self) -> Option<&'a str> {
        self.base.display_name()
    }

    /// The unit icon (`+0xb8`, `str[3]`; `base/gfx/ui/icon/units/...`, empty in most records).
    #[must_use]
    pub fn icon_path(&self) -> Option<&'a str> {
        self.base.icon_path()
    }

    /// The category string (`+0xd4`, `str[4]`): `Realm - Dwarf`, `Animal - Wolf`, `!DO NOT PLACE` …
    #[must_use]
    pub fn category_text(&self) -> Option<&'a str> {
        str_at(self.inner, CATEGORY_TEXT)
    }

    /// The subgroup label (`+0xf0`, `str[5]`): `<no subgroup>`, `Boss`, `Summoned`, `COOP Cultists` …
    #[must_use]
    pub fn subgroup(&self) -> Option<&'a str> {
        str_at(self.inner, SUBGROUP)
    }

    /// The free text (`+0x10c`, `str[6]`): an editor note, `<no desc>`, or the plain name.
    #[must_use]
    pub fn notes(&self) -> Option<&'a str> {
        str_at(self.inner, NOTES)
    }

    /// The share's only float (`+0x54`): 0.3…5.0 over the NPC records and exactly 1.0 for every
    /// avatar and hero. Three consumers read it and none names it, so it stays unnamed
    /// (`SF2-DB-UNITLAYOUT`).
    #[must_use]
    pub fn unknown_0x54(&self) -> Option<f32> {
        self.base.scale()
    }

    /// The last fixed word (`+0x60`): unnamed (`SF2-DB-UNITLAYOUT`).
    #[must_use]
    pub fn unknown_0x60(&self) -> Option<u32> {
        self.base.open_word()
    }

    /// Every attached model or effect of the figure, in database order (`vec64`, `0x00720000`).
    #[must_use]
    pub fn attachments(&self) -> Vec<UnitAttachment> {
        let Some(entries) = list_at(self.inner, ATTACHMENTS) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| UnitAttachment {
                owner: u32_at(entry, 0).unwrap_or(0),
                slot: u8_at(entry, 1).unwrap_or(0),
                gender: u8_at(entry, 2).unwrap_or(0),
                path: str_at(entry, 3).unwrap_or("").to_string(),
                unknown_second_string: str_at(entry, 4).unwrap_or("").to_string(),
            })
            .collect()
    }

    /// The entries of the share's spell manager (`0x00727a30`): version byte 1, a count, then three
    /// words per entry.
    #[must_use]
    pub fn listed(&self) -> Vec<Listing> {
        let Some(group) = group_at(self.inner, SPELLS) else {
            return Vec::new();
        };
        // The group is `[version, count, list]`; the count is the list's own length.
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

    /// The `0x00727b80` pairs (`vec8`): the loader stores the first word and discards the second.
    #[must_use]
    pub fn pairs(&self) -> Vec<(u32, u32)> {
        let Some(entries) = list_at(self.inner, PAIRS) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| (u32_at(entry, 0).unwrap_or(0), u32_at(entry, 1).unwrap_or(0)))
            .collect()
    }
}

/// One entry of the unit share's spell-manager list. The id space is not resolved.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Listing {
    /// The entry's first word (2…448 in the shipped unit records).
    pub id: u32,
    /// The second word: unnamed.
    pub unknown_0x04: u32,
    /// The third word: unnamed.
    pub unknown_0x08: u32,
}

/// One model or effect the figure carries.
///
/// `0x00720000` reads `u32, u8, u8, str, str` per entry, the same shape as an item's model list.
/// Every entry of a unit's list carries that unit's own id in the leading word (`[data]`), and the
/// slot numbers are the figure's attachment slots — 5 the body, 7/8 the hands, 9 the head, 10 the
/// shield (the same table `sf2_data::items` documents for item models).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnitAttachment {
    /// The leading word: the record's own unit id in every shipped entry.
    pub owner: u32,
    /// The figure's attachment slot.
    pub slot: u8,
    /// 0 male, 1 female; only the body carries both in the shipped data.
    pub gender: u8,
    /// The model path (`base/gfx/figures/...`) or the effect it spawns (`base/gfx/effects/*.xml`).
    pub path: String,
    /// The second string the reader takes: empty in every shipped entry.
    pub unknown_second_string: String,
}

/// The attack manager every unit subclass appends: version byte 1, a `u32` count, then its entries
/// (`0x00723c10` → `0x007233b0`).
#[derive(Debug, Clone, Copy)]
pub struct AttackList<'a> {
    group: &'a [Value],
}

impl<'a> AttackList<'a> {
    /// The attack list of a decoded record body, or `None` when it is not one.
    #[must_use]
    pub fn of(group: &'a [Value]) -> Option<Self> {
        match group.first() {
            Some(Value::U8(_)) => Some(Self { group }),
            _ => None,
        }
    }

    /// The list's own version byte (1 in every shipped record).
    #[must_use]
    pub fn version(&self) -> Option<u8> {
        u8_at(self.group, 0)
    }

    /// Every attack entry, in database order.
    #[must_use]
    pub fn entries(&self) -> Vec<AttackEntry<'a>> {
        let Some(entries) = list_at(self.group, 1) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| AttackEntry { fields: entry })
            .collect()
    }
}

/// One `CGtAttack`: the blow of a unit or weapon (`0x007233b0`).
///
/// The two accepted versions read the same first nine fields; version 2 adds two `u32` before the
/// damage list (`0x00723400`, `SF2-DB-LIST`). `sf2rules` REPORT 2.2 measures what the first two are
/// for: the duration of the blow in milliseconds and the attack kind — 1, 2, 5, 6, 7 fight in melee,
/// 3, 4, 10 at range, 9 is special.
#[derive(Debug, Clone, Copy)]
pub struct AttackEntry<'a> {
    fields: &'a [Value],
}

impl<'a> AttackEntry<'a> {
    /// The entry's own version byte (1 or 2).
    #[must_use]
    pub fn version(&self) -> Option<u8> {
        u8_at(self.fields, 0)
    }

    /// The blow's duration in milliseconds (`+0x01`). The load rounds it to 100 ms, and one tick is
    /// 100 ms (`sf2rules` REPORT 2.1).
    #[must_use]
    pub fn duration_ms(&self) -> Option<u32> {
        u32_at(self.fields, 1)
    }

    /// The attack kind (`+0x05`): 1, 2, 5, 6, 7 melee-like, 3, 4, 10 ranged-like, 9 special.
    #[must_use]
    pub fn kind(&self) -> Option<u8> {
        u8_at(self.fields, 2)
    }

    /// The byte after the kind (`+0x06`): unnamed.
    #[must_use]
    pub fn unknown_0x06(&self) -> Option<u8> {
        u8_at(self.fields, 3)
    }

    /// `+0x07`: a word that holds a float in some records; unnamed.
    #[must_use]
    pub fn unknown_0x07(&self) -> Option<u32> {
        u32_at(self.fields, 4)
    }

    /// `+0x0b`: a word that holds a float in some records; unnamed.
    #[must_use]
    pub fn unknown_0x0b(&self) -> Option<u32> {
        u32_at(self.fields, 5)
    }

    /// `+0x0f`: unnamed.
    #[must_use]
    pub fn unknown_0x0f(&self) -> Option<u32> {
        u32_at(self.fields, 6)
    }

    /// `+0x13`: unnamed.
    #[must_use]
    pub fn unknown_0x13(&self) -> Option<u16> {
        u16_at(self.fields, 7)
    }

    /// `+0x15`: a word that holds a float in some records; unnamed.
    #[must_use]
    pub fn unknown_0x15(&self) -> Option<u32> {
        u32_at(self.fields, 8)
    }

    /// `+0x19`: unnamed.
    #[must_use]
    pub fn unknown_0x19(&self) -> Option<u32> {
        u32_at(self.fields, 9)
    }

    /// `+0x1d`: version 2 only; unnamed.
    #[must_use]
    pub fn unknown_0x1d(&self) -> Option<u32> {
        u32_at(self.fields, 10)
    }

    /// `+0x21`: version 2 only; unnamed.
    #[must_use]
    pub fn unknown_0x21(&self) -> Option<u32> {
        u32_at(self.fields, 11)
    }

    /// The damage list: one `(kind, min, max)` triple per entry, at `+0x25` (version 2) or `+0x1d`
    /// (version 1).
    #[must_use]
    pub fn damage(&self) -> Vec<Damage> {
        let at = if self.unknown_0x1d().is_some() {
            12
        } else {
            10
        };
        let Some(entries) = list_at(self.fields, at) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| Damage {
                kind: u8_at(entry, 0).unwrap_or(0),
                min: f32_at(entry, 1).unwrap_or(0.0),
                max: f32_at(entry, 2).unwrap_or(0.0),
            })
            .collect()
    }
}

/// One entry of an attack's damage list (`0x0088ef20`).
///
/// The roll is `rand(0..trunc(max - min)) + min`; for kind 1 (physical) the armour value is
/// subtracted and floored at 0, and every other kind ignores armour (`sf2rules` REPORT 2.2).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Damage {
    /// The damage type; 1 is physical — the one kind armour applies to.
    pub kind: u8,
    /// The roll's lower bound, read as a float.
    pub min: f32,
    /// The roll's upper bound, read as a float.
    pub max: f32,
}
#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::tests_support::share;
    use super::{AttackList, UnitCategory, UnitShare};
    use crate::plan::{Record, Value};

    fn record(fields: Vec<Value>) -> Record {
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: None,
            fields,
        }
    }

    fn attack(version: u8) -> Vec<Value> {
        let mut entry = vec![
            Value::U8(version),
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
        ];
        if version == 1 {
            entry.truncate(10);
        }
        entry.push(Value::List(vec![vec![
            Value::U8(1),
            Value::U32(6.0_f32.to_bits()),
            Value::U32(24.0_f32.to_bits()),
        ]]));
        vec![Value::U8(1), Value::List(vec![entry])]
    }

    #[test]
    fn names_every_field_of_the_share() {
        let record = record(vec![Value::Group(share(1))]);
        let share = UnitShare::of(&record).expect("a unit record");
        assert_eq!(share.id(), Some(72));
        assert_eq!(share.category(), Some(UnitCategory::Npc));
        assert_eq!(share.version(), Some(1));
        assert_eq!(share.health(), Some(180));
        assert_eq!(share.mana(), Some(220));
        assert_eq!(share.armor_class(), Some(7));
        assert_eq!(share.unknown_0x54(), Some(1.5));
        assert_eq!(share.race(), Some(4));
        assert_eq!(share.flags(), Some(4));
        assert_eq!(share.body_dimension(), Some(2));
        assert_eq!(share.size_class(), Some(1));
        assert_eq!(share.angle_degrees(), Some(600));
        assert_eq!(share.unknown_0x60(), Some(47));
        assert_eq!(
            share.figure_path(),
            Some("base/gfx/figures/npc/figure_shadowblade")
        );
        assert_eq!(share.sound_set(), Some("base/sound/figure_shadowblade.xml"));
        assert_eq!(share.display_name(), Some("Nightfall Scout"));
        assert_eq!(share.icon_path(), Some(""));
        assert_eq!(share.category_text(), Some("Pact - Darkelf"));
        assert_eq!(share.subgroup(), Some("Generic - Base"));
        assert_eq!(share.notes(), Some(""));
        assert!(share.listed().is_empty());
        assert!(share.pairs().is_empty());
    }

    #[test]
    fn names_the_attachment_list_and_its_slots() {
        let record = record(vec![Value::Group(share(1))]);
        let share = UnitShare::of(&record).expect("a unit record");
        let attachments = share.attachments();
        assert_eq!(attachments.len(), 2);
        assert_eq!(attachments[0].owner, 72);
        assert_eq!(attachments[0].slot, 5);
        assert!(attachments[0].path.ends_with("figure_shadowblade"));
        assert_eq!(attachments[1].slot, 7);
        assert_eq!(attachments[1].unknown_second_string, "");
    }

    #[test]
    fn the_unit_categories_are_the_classes() {
        assert_eq!(UnitCategory::from_number(1), UnitCategory::Npc);
        assert_eq!(UnitCategory::from_number(2), UnitCategory::Rts);
        assert_eq!(UnitCategory::from_number(3), UnitCategory::Hero);
        assert_eq!(UnitCategory::from_number(4), UnitCategory::Avatar);
        assert_eq!(UnitCategory::from_number(9), UnitCategory::Other(9));
        assert_eq!(UnitCategory::Other(9).number(), 9);
        assert_eq!(UnitCategory::Avatar.number(), 4);
    }

    #[test]
    fn an_attack_entry_names_its_duration_kind_and_damage() {
        let group = attack(2);
        let list = AttackList::of(&group).expect("an attack list");
        assert_eq!(list.version(), Some(1));
        let entries = list.entries();
        assert_eq!(entries.len(), 1);
        let entry = entries[0];
        assert_eq!(entry.version(), Some(2));
        assert_eq!(entry.duration_ms(), Some(1500));
        assert_eq!(entry.kind(), Some(1));
        assert_eq!(entry.unknown_0x06(), Some(15));
        assert_eq!(entry.unknown_0x07(), Some(0));
        assert_eq!(entry.unknown_0x13(), Some(0));
        assert_eq!(entry.unknown_0x15(), Some(1.0_f32.to_bits()));
        assert_eq!(entry.unknown_0x1d(), Some(0));
        assert_eq!(entry.unknown_0x21(), Some(1));
        let damage = entry.damage();
        assert_eq!(damage.len(), 1);
        assert_eq!(damage[0].kind, 1);
        assert_eq!(damage[0].min, 6.0);
        assert_eq!(damage[0].max, 24.0);
    }

    #[test]
    fn a_version_one_attack_has_no_two_trailing_words() {
        let group = attack(1);
        let list = AttackList::of(&group).expect("an attack list");
        let entries = list.entries();
        let entry = entries[0];
        assert_eq!(entry.version(), Some(1));
        assert_eq!(entry.duration_ms(), Some(1500));
        assert_eq!(entry.unknown_0x1d(), None);
        assert_eq!(entry.damage().len(), 1);
    }
}

/// Synthetic record bodies the table tests build on (a unit base share the four unit classes read).
#[cfg(test)]
pub(crate) mod tests_support {
    use crate::plan::Value;

    pub(crate) fn share(category: u32) -> Vec<Value> {
        vec![
            Value::U32(72),
            Value::U32(category),
            Value::U8(1),
            Value::U16(180),
            Value::U16(220),
            Value::U16(7),
            Value::U32(1.5_f32.to_bits()),
            Value::U8(4),
            Value::U8(4),
            Value::U16(2),
            Value::U8(1),
            Value::U16(600),
            Value::U32(47),
            Value::Str("base/gfx/figures/npc/figure_shadowblade".into()),
            Value::Str("base/sound/figure_shadowblade.xml".into()),
            Value::Str("Nightfall Scout".into()),
            Value::Str(String::new()),
            Value::Str("Pact - Darkelf".into()),
            Value::Str("Generic - Base".into()),
            Value::Str(String::new()),
            Value::List(vec![
                vec![
                    Value::U32(72),
                    Value::U8(5),
                    Value::U8(0),
                    Value::Str("base/gfx/figures/npc/figure_shadowblade".into()),
                    Value::Str(String::new()),
                ],
                vec![
                    Value::U32(72),
                    Value::U8(7),
                    Value::U8(0),
                    Value::Str("base/gfx/figures/npc/weapon_dagger".into()),
                    Value::Str(String::new()),
                ],
            ]),
            Value::Group(vec![Value::U8(1), Value::U32(0), Value::List(Vec::new())]),
            Value::List(Vec::new()),
        ]
    }
}
