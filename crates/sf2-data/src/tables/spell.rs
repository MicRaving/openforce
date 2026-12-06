// SPDX-License-Identifier: GPL-3.0-or-later
//! Chunk 9002, `CResSpell`: a spell and its parameter triple list
//! (`docs/spec/SF2-DB.md`; `sf2rules` REPORT 2.4).
//!
//! Every spell carries a list of `(id, value, kind)` triples — the shared vocabulary of the ~50
//! parameter ids and six kinds the spell, ability and tooltip evaluators read
//! (`0x0071ed20`). The ids a source names are [`PARAM_MANA_COST`],
//! [`PARAM_CAST_TIME_MS`] and [`PARAM_RECAST_MS`] (UI strings); [`PARAM_RANGE`] and
//! [`PARAM_STRENGTH`] are inferred from values only, and the over-time triple names a position;
//! every other id keeps its number.

use crate::plan::{Record, Value};

use super::{list_at, str_at, u32_at, u8_at};

/// Parameter id 3 — the mana a spell costs (`sf2rules` REPORT 2.4; UI strings `SpellTTMana`).
pub const PARAM_MANA_COST: u32 = 3;
/// Parameter id 5 — **inferred from values, no consumer read:** probably the range (20 in 7 of 11
/// sampled spells). The name is a guess, not a fact.
pub const PARAM_RANGE: u32 = 5;
/// Parameter id 6 — the cast time in milliseconds (`TimeSec`).
pub const PARAM_CAST_TIME_MS: u32 = 6;
/// Parameter id 7 — the recast time in milliseconds (`RecastTime`).
pub const PARAM_RECAST_MS: u32 = 7;
/// Parameter id 9 — **inferred from values, no consumer read:** a heal/damage factor from two
/// examples. The name is a guess, not a fact.
pub const PARAM_STRENGTH: u32 = 9;
/// The first id of the over-time triple (11). Which of the three is the interval, the duration and
/// the per-tick amount is the reading of the five DOT classes' shared callers and is not checked
/// per class (`sf2rules` REPORT 2.4).
pub const PARAM_OVER_TIME_FIRST: u32 = 11;
/// The second id of the over-time triple (12).
pub const PARAM_OVER_TIME_SECOND: u32 = 12;
/// The third id of the over-time triple (13).
pub const PARAM_OVER_TIME_THIRD: u32 = 13;

/// What a parameter's value is multiplied by before it is used (`sf2rules` REPORT 2.4).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ParameterKind {
    /// 1 — `value × power`.
    TimesPower,
    /// 2 — `value × sqrt(power)`.
    TimesSqrtPower,
    /// 3 — the value as it stands.
    Constant,
    /// 4 — `value × level`.
    TimesLevel,
    /// 5 — `value < 1000` ? `round(value × power × 0.01 + 0.5)` : `value - 1000`.
    PercentOrFixed,
    /// 6 — `value × (rule 9 or 0x17 of the same container)`.
    TimesRule,
    /// A kind number the shipped data does not carry (1…6).
    Other(u32),
}

impl ParameterKind {
    /// The kind a triple carries.
    #[must_use]
    pub fn from_number(number: u32) -> Self {
        match number {
            1 => Self::TimesPower,
            2 => Self::TimesSqrtPower,
            3 => Self::Constant,
            4 => Self::TimesLevel,
            5 => Self::PercentOrFixed,
            6 => Self::TimesRule,
            other => Self::Other(other),
        }
    }

    /// The number the record writes.
    #[must_use]
    pub fn number(self) -> u32 {
        match self {
            Self::TimesPower => 1,
            Self::TimesSqrtPower => 2,
            Self::Constant => 3,
            Self::TimesLevel => 4,
            Self::PercentOrFixed => 5,
            Self::TimesRule => 6,
            Self::Other(other) => other,
        }
    }
}

/// One `(id, value, kind)` triple of a spell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SpellParameter {
    /// The parameter id (see the `PARAM_*` constants).
    pub id: u32,
    /// The parameter's value; its unit depends on the id.
    pub value: u32,
    /// How the value is turned into an effect.
    pub kind: ParameterKind,
}

/// One effect of a spell, at the stage it belongs to.
///
/// The list is read by `0x00724830` as `u8, narrow string`. The byte numbers the stage and the
/// effect paths in the shipped data name it (`[data]`: `Effect_Amok_Cast`, `_Hit`, `_Overtime`,
/// `_Resolve`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SpellEffect {
    /// The stage the effect belongs to (1…7 in the base database).
    pub stage: u8,
    /// The effect document (`base/gfx/effects/*.xml`).
    pub effect_path: String,
}

/// One decoded 9002 record.
#[derive(Debug, Clone, Copy)]
pub struct Spell<'a> {
    fields: &'a [Value],
}

impl<'a> Spell<'a> {
    /// The view of a decoded 9002 record, or `None` when it does not carry the spell shape.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        let fields = record.fields.as_slice();
        match (fields.first(), fields.get(9)) {
            (Some(Value::U32(_)), Some(Value::Str(_))) => Some(Self { fields }),
            _ => None,
        }
    }

    /// The spell's id (`+0x01`), unique within the table.
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        u32_at(self.fields, 0)
    }

    /// `+0x05`: unnamed (1…3 over the base records).
    #[must_use]
    pub fn unknown_0x05(&self) -> Option<u8> {
        u8_at(self.fields, 1)
    }

    /// `+0x06`: unnamed (0 or 1).
    #[must_use]
    pub fn unknown_0x06(&self) -> Option<u8> {
        u8_at(self.fields, 2)
    }

    /// `+0x07`: unnamed (0…128).
    #[must_use]
    pub fn unknown_0x07(&self) -> Option<u8> {
        u8_at(self.fields, 3)
    }

    /// `+0x08`: unnamed (0…64).
    #[must_use]
    pub fn unknown_0x08(&self) -> Option<u8> {
        u8_at(self.fields, 4)
    }

    /// `+0x09`: unnamed (800…100,000; 1000 in 297 of the 307 base records).
    #[must_use]
    pub fn unknown_0x09(&self) -> Option<u32> {
        u32_at(self.fields, 5)
    }

    /// `+0x0d`: unnamed (0…3).
    #[must_use]
    pub fn unknown_0x0d(&self) -> Option<u8> {
        u8_at(self.fields, 6)
    }

    /// `+0x0e`: unnamed (0 or 1).
    #[must_use]
    pub fn unknown_0x0e(&self) -> Option<u32> {
        u32_at(self.fields, 7)
    }

    /// `+0x12`: unnamed (0…2).
    #[must_use]
    pub fn unknown_0x12(&self) -> Option<u8> {
        u8_at(self.fields, 8)
    }

    /// The spell's icon (`+0x13`). Every non-empty value is a `base/gfx/ui/icon/...` path except
    /// 14 records that carry an effect document instead (`[data]`).
    #[must_use]
    pub fn icon_path(&self) -> Option<&'a str> {
        str_at(self.fields, 9)
    }

    /// The `(id, value, kind)` parameter triples, in database order.
    #[must_use]
    pub fn parameters(&self) -> Vec<SpellParameter> {
        let Some(entries) = list_at(self.fields, 10) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| SpellParameter {
                id: u32_at(entry, 0).unwrap_or(0),
                value: u32_at(entry, 1).unwrap_or(0),
                kind: ParameterKind::from_number(u32_at(entry, 2).unwrap_or(0)),
            })
            .collect()
    }

    /// The value of one parameter id, when the spell carries it.
    #[must_use]
    pub fn parameter(&self, id: u32) -> Option<u32> {
        self.parameters()
            .into_iter()
            .find(|parameter| parameter.id == id)
            .map(|parameter| parameter.value)
    }

    /// The spell's effect list, in database order.
    #[must_use]
    pub fn effects(&self) -> Vec<SpellEffect> {
        let Some(entries) = list_at(self.fields, 11) else {
            return Vec::new();
        };
        entries
            .iter()
            .map(|entry| SpellEffect {
                stage: u8_at(entry, 0).unwrap_or(0),
                effect_path: str_at(entry, 1).unwrap_or("").to_string(),
            })
            .collect()
    }

    /// The `u32` list the record ends with (`0x0071b520`): unnamed (27 entries, values 15…71).
    #[must_use]
    pub fn unknown_ids(&self) -> Vec<u32> {
        let Some(entries) = list_at(self.fields, 12) else {
            return Vec::new();
        };
        entries
            .iter()
            .filter_map(|entry| u32_at(entry, 0))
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
    use super::{
        ParameterKind, Spell, PARAM_CAST_TIME_MS, PARAM_MANA_COST, PARAM_RANGE, PARAM_RECAST_MS,
        PARAM_STRENGTH,
    };
    use crate::plan::{Record, Value};

    fn record() -> Record {
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: Some(5),
            fields: vec![
                Value::U32(23),
                Value::U8(2),
                Value::U8(1),
                Value::U8(128),
                Value::U8(0),
                Value::U32(1000),
                Value::U8(0),
                Value::U32(1),
                Value::U8(0),
                Value::Str("base/gfx/ui/icon/spells/icon_spell_benefactions_up".into()),
                Value::List(vec![
                    vec![Value::U32(3), Value::U32(150), Value::U32(4)],
                    vec![Value::U32(6), Value::U32(1000), Value::U32(3)],
                    vec![Value::U32(7), Value::U32(60000), Value::U32(3)],
                    vec![Value::U32(9), Value::U32(50), Value::U32(1)],
                ]),
                Value::List(vec![vec![
                    Value::U8(1),
                    Value::Str("base/gfx/effects/Effect_Benefactions_Cast.xml".into()),
                ]]),
                Value::List(Vec::new()),
            ],
        }
    }

    #[test]
    fn names_the_id_icon_and_parameter_triples() {
        let record = record();
        let spell = Spell::of(&record).expect("a spell record");
        assert_eq!(spell.id(), Some(23));
        assert_eq!(spell.unknown_0x05(), Some(2));
        assert_eq!(spell.unknown_0x09(), Some(1000));
        assert_eq!(spell.unknown_0x12(), Some(0));
        assert!(spell.icon_path().unwrap().starts_with("base/gfx/ui/icon"));
        let parameters = spell.parameters();
        assert_eq!(parameters.len(), 4);
        assert_eq!(parameters[0].id, PARAM_MANA_COST);
        assert_eq!(parameters[0].value, 150);
        assert_eq!(parameters[0].kind, ParameterKind::TimesLevel);
        assert_eq!(spell.parameter(PARAM_CAST_TIME_MS), Some(1000));
        assert_eq!(spell.parameter(PARAM_RECAST_MS), Some(60000));
        assert_eq!(spell.parameter(PARAM_STRENGTH), Some(50));
        assert_eq!(spell.parameter(PARAM_RANGE), None);
        let _ = PARAM_MANA_COST;
        let effects = spell.effects();
        assert_eq!(effects.len(), 1);
        assert_eq!(effects[0].stage, 1);
        assert!(effects[0].effect_path.ends_with("_Cast.xml"));
        assert!(spell.unknown_ids().is_empty());
    }

    #[test]
    fn the_six_kinds_are_named() {
        let kinds = [
            (1, ParameterKind::TimesPower),
            (2, ParameterKind::TimesSqrtPower),
            (3, ParameterKind::Constant),
            (4, ParameterKind::TimesLevel),
            (5, ParameterKind::PercentOrFixed),
            (6, ParameterKind::TimesRule),
        ];
        for (number, kind) in kinds {
            assert_eq!(ParameterKind::from_number(number), kind);
            assert_eq!(kind.number(), number);
        }
        assert_eq!(ParameterKind::from_number(7), ParameterKind::Other(7));
    }
}
