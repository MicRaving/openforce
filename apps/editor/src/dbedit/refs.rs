// SPDX-License-Identifier: GPL-3.0-or-later
//! Which fields hold another table's id, and what that table is.
//!
//! The grid names a reference's target row and offers to jump to it; a picker lists the target's
//! rows by their display names. The map is deliberately small: only links the field map and
//! `docs/FORMATS.md` §4 establish, so a name the editor shows is a real row of a real table.
//!
//! | field | target | why |
//! |---|---|---|
//! | `Units.CreoID` | 2005 `creature_parameters` | the unit's stats row; FORMATS §4, the 14,871/14,871 placement join |
//! | `Units.StringID` | 2016 `text` | the name; FORMATS §4 (`*ID` fields index the text chunk) |
//! | `UnitSpells.UnitID` / `UnitEquipment.UnitID` / `UnitLoot.UnitID` | 2024 `units` | the child's parent (`docs/FORMATS.md` §4 record map, 5-B `UnitSpells`/`UnitEquipment`) |
//! | `UnitSpells.SpellID`, `ItemEffects.SpellID`, `ItemSpellReference.SpellID` | 2002 `spells` | the same 16-bit `SpellID` every spell row is keyed by |
//! | `UnitEquipment.ItemID`, `ItemLoot.ItemID1..3`, `ItemEffects.ItemID`, `ItemRequirements.ItemID`, `ItemStats.ItemID`, `ItemUi.ItemID`, `ItemWeapon.ItemID` | 2003 `items` | an item is a `items` row; the weapon/stat/UI rows are keyed by its id (FORMATS §4, Wave S) |
//! | `Items.CreoID` | 2005 `creature_parameters` | the creature an item summons/was made for (`ItemStats` alias `UnitStatsID`) |
//! | `Items.UnitID` | 2024 `units` | the army unit an item belongs to |
//! | `Items.BuildingID`, `BuildingRequirements.BuildingID`, `BuildingPolygon.BuildingID`, `Upgrades.BuildingID` | 2029 `buildings` | costs, outline and research hang off the building |
//! | `Items.StringID`, `Buildings.StringID`, `RaceValues.StringID`, `SpellLines.StringID`, `Upgrades.StringID` | 2016 `text` | the display name |
//! | `Buildings.RaceID` | 2022 `racevalues` | a building belongs to a race; the race table is keyed by `CreoID` (FORMATS §4) |
//! | `CreatureParameters.CreoID` | 2005 `creature_parameters` | the race value row names a creature class |
//! | `Spells.SpellLine` | 2054 `spell_lines` | the line a spell belongs to (and its name) |
//! | `SpellLineEffects.SpellLine` | 2054 `spell_lines` | the line's effect list |
//! | `ItemWeapon.WeaponType` / `WeaponMaterial` | 2063 `weapon_types` / 2064 `weapon_materials` | the two vocabulary tables are keyed by the same id |
//! | `ArmyUnitResource.Good`, `BuildingRequirements.GoodID` | 2044 `goods` | the resource rows (`Goods` ids 1..19, FORMATS §4) |
//! | `Items.SetID` | 2072 `item_sets` | an item set's id |

/// One reference: the field of `chunk` that holds a `target` row's id.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Reference {
    pub chunk: u16,
    pub field: &'static str,
    pub target: u16,
}

/// Every reference the editor knows.
pub const REFERENCES: &[Reference] = &[
    Reference {
        chunk: 2024,
        field: "CreoID",
        target: 2005,
    },
    Reference {
        chunk: 2024,
        field: "StringID",
        target: 2016,
    },
    Reference {
        chunk: 2026,
        field: "UnitID",
        target: 2024,
    },
    Reference {
        chunk: 2026,
        field: "SpellID",
        target: 2002,
    },
    Reference {
        chunk: 2025,
        field: "UnitID",
        target: 2024,
    },
    Reference {
        chunk: 2025,
        field: "ItemID",
        target: 2003,
    },
    Reference {
        chunk: 2040,
        field: "UnitID",
        target: 2024,
    },
    Reference {
        chunk: 2040,
        field: "ItemID1",
        target: 2003,
    },
    Reference {
        chunk: 2040,
        field: "ItemID2",
        target: 2003,
    },
    Reference {
        chunk: 2040,
        field: "ItemID3",
        target: 2003,
    },
    Reference {
        chunk: 2028,
        field: "UnitID",
        target: 2024,
    },
    Reference {
        chunk: 2028,
        field: "Good",
        target: 2044,
    },
    Reference {
        chunk: 2004,
        field: "ItemID",
        target: 2003,
    },
    Reference {
        chunk: 2012,
        field: "ItemID",
        target: 2003,
    },
    Reference {
        chunk: 2015,
        field: "ItemID",
        target: 2003,
    },
    Reference {
        chunk: 2015,
        field: "WeaponType",
        target: 2063,
    },
    Reference {
        chunk: 2015,
        field: "WeaponMaterial",
        target: 2064,
    },
    Reference {
        chunk: 2014,
        field: "ItemID",
        target: 2003,
    },
    Reference {
        chunk: 2014,
        field: "SpellID",
        target: 2002,
    },
    Reference {
        chunk: 2017,
        field: "ItemID",
        target: 2003,
    },
    Reference {
        chunk: 2018,
        field: "ItemID",
        target: 2003,
    },
    Reference {
        chunk: 2018,
        field: "SpellID",
        target: 2002,
    },
    Reference {
        chunk: 2013,
        field: "ItemID",
        target: 2003,
    },
    Reference {
        chunk: 2013,
        field: "NewItemID",
        target: 2003,
    },
    Reference {
        chunk: 2003,
        field: "StringID",
        target: 2016,
    },
    Reference {
        chunk: 2003,
        field: "CreoID",
        target: 2005,
    },
    Reference {
        chunk: 2003,
        field: "UnitID",
        target: 2024,
    },
    Reference {
        chunk: 2003,
        field: "BuildingID",
        target: 2029,
    },
    Reference {
        chunk: 2003,
        field: "SetID",
        target: 2072,
    },
    Reference {
        chunk: 2029,
        field: "StringID",
        target: 2016,
    },
    Reference {
        chunk: 2029,
        field: "RaceID",
        target: 2022,
    },
    Reference {
        chunk: 2031,
        field: "BuildingID",
        target: 2029,
    },
    Reference {
        chunk: 2031,
        field: "GoodID",
        target: 2044,
    },
    Reference {
        chunk: 2042,
        field: "ItemID",
        target: 2003,
    },
    Reference {
        chunk: 2041,
        field: "UnitID",
        target: 2024,
    },
    Reference {
        chunk: 2030,
        field: "BuildingID",
        target: 2029,
    },
    Reference {
        chunk: 2036,
        field: "BuildingID",
        target: 2029,
    },
    Reference {
        chunk: 2036,
        field: "StringID",
        target: 2016,
    },
    Reference {
        chunk: 2022,
        field: "StringID",
        target: 2016,
    },
    // `RaceValues.CreoID` is **not** a reference to 2005: the column is the race number (0-6 player
    // races, 100+ creature races, RACE-01-01) and the row's key, not a creature row id. The corpus
    // test used to "resolve" it only because some race row's number happens to exist as a creature.
    Reference {
        chunk: 2005,
        field: "CreoID",
        target: 2005,
    },
    Reference {
        chunk: 2054,
        field: "StringID",
        target: 2016,
    },
    Reference {
        chunk: 2056,
        field: "SpellLine",
        target: 2054,
    },
    Reference {
        chunk: 2056,
        field: "Effect",
        target: 2055,
    },
    Reference {
        chunk: 2002,
        field: "SpellLine",
        target: 2054,
    },
];

/// The target chunk of `chunk`'s `field`, when it holds another table's id.
pub fn target(chunk: u16, field: &str) -> Option<u16> {
    REFERENCES
        .iter()
        .find(|r| r.chunk == chunk && r.field.eq_ignore_ascii_case(field))
        .map(|r| r.target)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::dbedit::model::TableDoc;
    use std::path::Path;

    /// Every reference names a real table and a real field of it, and the target has an integer
    /// identity (so a referenced row can be found). Skipped fields that a table does not carry
    /// would be a silent no-op in the grid.
    #[test]
    fn every_reference_is_a_real_field_of_a_real_table() {
        for r in REFERENCES {
            let spec = sf_data::fields::spec(r.chunk)
                .unwrap_or_else(|| panic!("no field map for chunk {}", r.chunk));
            assert!(
                spec.fields
                    .iter()
                    .chain(spec.alt_fields.iter())
                    .any(|f| f.name == r.field),
                "chunk {} ({}) has no field {:?}",
                r.chunk,
                spec.name,
                r.field
            );
            let target = sf_data::fields::spec(r.target)
                .unwrap_or_else(|| panic!("no field map for target {}", r.target));
            assert!(
                sf_mod::identity_key(r.target).is_some(),
                "target {} ({}) has no integer identity",
                r.target,
                target.name
            );
        }
    }

    #[test]
    fn the_lookup_is_by_canonical_field_name() {
        assert_eq!(target(2024, "CreoID"), Some(2005));
        assert_eq!(target(2024, "StatsID"), None, "an alias is not canonical");
        assert_eq!(target(2026, "spellid"), Some(2002), "case is ignored");
        assert_eq!(target(2024, "XP"), None);
    }

    /// The real database: every reference names a row of its target table. A field that is all
    /// zero in the baseline names nothing (and is reported), every other one must resolve.
    #[test]
    fn corpus_every_reference_finds_a_real_target_row() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(doc) = TableDoc::load_install(Path::new(&install)) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let mut found = 0usize;
        let mut empty: Vec<(u16, &str)> = Vec::new();
        for r in REFERENCES {
            let mut hit = None;
            for key in doc.keys(r.chunk) {
                let Some(id) = doc.value_of(r.chunk, key, r.field).and_then(|v| v.as_i64()) else {
                    continue;
                };
                if id == 0 {
                    continue;
                }
                if doc.has_baseline_row(r.target, id) {
                    hit = Some((key, id));
                    break;
                }
            }
            match hit {
                Some((key, id)) => {
                    found += 1;
                    let name = doc.display_name(r.target, id);
                    println!(
                        "{} ({}) key {key} field {} -> {} row {id} {name:?}",
                        sf_data::fields::spec(r.chunk).map_or("?", |s| s.name),
                        r.chunk,
                        r.field,
                        r.target
                    );
                }
                None => empty.push((r.chunk, r.field)),
            }
        }
        println!(
            "{found} of {} references resolve; all-zero: {empty:?}",
            REFERENCES.len()
        );
        // The shipped database has a non-zero target for every reference.
        assert_eq!(
            found,
            REFERENCES.len(),
            "all-zero reference fields: {empty:?}"
        );
    }
}
