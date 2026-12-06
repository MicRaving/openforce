// SPDX-License-Identifier: GPL-3.0-or-later
//! Chunk 9027, `CResSkill`: the skill tree's nodes (`docs/spec/SF2-DB.md`).
//!
//! A record opens with a version byte (3), the skill's id, the id of the skill one tier below it in
//! the same line (0 for a line's first node), four `u16`s, an icon and a name, then the skill's
//! ability list and its spell manager (`src: 0x0071acc0`).
//!
//! The four `u16`s are the node's three pool bonuses and the number of other nodes a learner needs:
//! armour, health and mana (`+0x60`, `+0x62`, `+0x64` of the object; the stat block adds them to
//! the base pools, `src: 0x007c6850`) and `required_learned_nodes` (`+0x66`; the learn test
//! `src: 0x007c5160` compares it with the learned set's size minus one, and the FiD/DotP addon2
//! layer raises it 3 → 6 for 119 skills - `sf2addons` REPORT 2.2, `[data]`).
//!
//! The old `unknown_0x..` readers stay for `sf2-game`/`sf2-render`, which still call them.

use crate::plan::{Record, Value};

use super::unit::Listing;
use super::{group_at, list_at, str_at, u16_at, u32_at};

/// One decoded 9027 record.
#[derive(Debug, Clone, Copy)]
pub struct Skill<'a> {
    fields: &'a [Value],
}

impl<'a> Skill<'a> {
    /// The view of a decoded 9027 record.
    #[must_use]
    pub fn of(record: &'a Record) -> Option<Self> {
        let fields = record.fields.as_slice();
        match (fields.first(), fields.get(6), fields.get(7)) {
            (Some(Value::U32(_)), Some(Value::Str(_)), Some(Value::Str(_))) => {
                Some(Self { fields })
            }
            _ => None,
        }
    }

    /// The skill's id (`+0x01`), unique within the table.
    #[must_use]
    pub fn id(&self) -> Option<u32> {
        u32_at(self.fields, 0)
    }

    /// The id of the skill below this one in its line (`+0x05`), 0 for a line's first node.
    ///
    /// Measured on the data: every non-zero value is the id of another 9027 record and the record it
    /// names is the tier below it in the same skill line (`[data]`; e.g. "Combat Advanced" names
    /// "Combat"'s id).
    #[must_use]
    pub fn prerequisite_id(&self) -> Option<u32> {
        u32_at(self.fields, 1)
    }

    /// The armour the node adds to the base pool (`+0x09`; object `+0x60`; getter `0x0071ab80`).
    #[must_use]
    pub fn armour(&self) -> Option<u16> {
        u16_at(self.fields, 2)
    }

    /// The health the node adds to the base pool (`+0x0b`; object `+0x62`; getter `0x0071ab90`).
    #[must_use]
    pub fn health(&self) -> Option<u16> {
        u16_at(self.fields, 3)
    }

    /// The mana the node adds to the base pool (`+0x0d`; object `+0x64`; getter `0x0071abb0`).
    #[must_use]
    pub fn mana(&self) -> Option<u16> {
        u16_at(self.fields, 4)
    }

    /// How many other learned nodes the learner needs (`+0x0f`; object `+0x66`).
    ///
    /// The learn test (`src: 0x007c5160`) refuses a node while this value is above the learned set's
    /// size minus one, so it counts the nodes beyond the set's first entry (`Basic Character`); the
    /// tooltip `0x006d0c30` asks the same (`SF2-HEROES-A-SKILLS`). The lines run 0, 1, 2, 3, 5, 7,
    /// 9, 12, 15, 18, 22, 26, and `Basic Character` is 0.
    #[must_use]
    pub fn required_learned_nodes(&self) -> Option<u16> {
        u16_at(self.fields, 5)
    }

    /// The skill tree icon (`+0x11`; `base/gfx/ui/icon/skilltree/...`).
    #[must_use]
    pub fn icon_path(&self) -> Option<&'a str> {
        str_at(self.fields, 6)
    }

    /// The skill's display name (`Combat`, `Heavy Combat Arts Apprentice`, `Basic Character` …).
    #[must_use]
    pub fn name(&self) -> Option<&'a str> {
        str_at(self.fields, 7)
    }

    /// The abilities the skill grants (`0x00727b80`): the list's stored first words, every one of
    /// them an id of chunk 9038 (`[data]`).
    #[must_use]
    pub fn ability_ids(&self) -> Vec<u32> {
        let Some(entries) = list_at(self.fields, 8) else {
            return Vec::new();
        };
        entries
            .iter()
            .filter_map(|entry| u32_at(entry, 0))
            .collect()
    }

    /// The skill's spell manager (`0x00727a30`): three words per entry, the id space unresolved.
    #[must_use]
    pub fn listed(&self) -> Vec<Listing> {
        let Some(group) = group_at(self.fields, 9) else {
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
}
#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::Skill;
    use crate::plan::{Record, Value};

    fn record() -> Record {
        Record {
            index: 0,
            offset: 0,
            len: 0,
            version: Some(3),
            fields: vec![
                Value::U32(9),
                Value::U32(8),
                Value::U16(0),
                Value::U16(240),
                Value::U16(160),
                Value::U16(3),
                Value::Str("base/gfx/ui/icon/skilltree/icon_skill_heavy_combat_1_up".into()),
                Value::Str("Heavy Combat Arts Apprentice".into()),
                Value::List(Vec::new()),
                Value::Group(vec![Value::U8(1), Value::U32(0), Value::List(Vec::new())]),
            ],
        }
    }

    #[test]
    fn names_the_id_prerequisite_icon_and_name() {
        let record = record();
        let skill = Skill::of(&record).expect("a skill record");
        assert_eq!(skill.id(), Some(9));
        assert_eq!(skill.prerequisite_id(), Some(8));
        assert_eq!(skill.armour(), Some(0));
        assert_eq!(skill.health(), Some(240));
        assert_eq!(skill.mana(), Some(160));
        assert_eq!(skill.required_learned_nodes(), Some(3));
        assert!(skill.icon_path().unwrap().contains("skilltree"));
        assert_eq!(skill.name(), Some("Heavy Combat Arts Apprentice"));
        assert!(skill.ability_ids().is_empty());
        assert!(skill.listed().is_empty());
    }
}
