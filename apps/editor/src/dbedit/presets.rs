// SPDX-License-Identifier: GPL-3.0-or-later
//! The presets: which tables the editor's tabs show, and how a row is listed.
//!
//! One generic table editor serves them all; a preset only names the tables of a topic, the field
//! that carries a row's display name and the columns the list shows. The chunk ids and field
//! names are the field map's (`crates/sf-data/src/fields.rs`, the official `SFCFF.exe` names) and
//! `docs/FORMATS.md` §4:
//!
//! | preset | tables (chunk id, name) |
//! |---|---|
//! | Units | 2024 `units`, 2005 `creature_parameters` |
//! | Spells | 2002 `spells`, 2054 `spell_lines` |
//! | Equipment | 2003 `items`, 2004 `item_stats`, 2012 `item_ui`, 2015 `item_weapon` |
//! | Buildings | 2029 `buildings` |
//! | Objects | 2050 `objects` |
//!
//! The **Factions** preset is gone with the old Factions view (UX-14): the races are the Factions
//! rail editor's rows, and the raw tables mode still reaches table 2022 through "Other table".
//!
//! `factions_aggro` (2023) is deliberately absent: its first field is the *source* faction, so
//! 32 rows share each key and a row cannot be addressed by it. The editor's table list still
//! offers every table that has an integer identity field.
//!
//! # Linked tables
//!
//! Each preset also names the **child tables** keyed by its rows' ids: a unit's spells,
//! equipment, loot and army costs; an item's stats, UI, weapon row, effects, requirements,
//! spell reference and change list; a building's costs and outline; a spell line's effects.
//! The ids are the field map's (`crates/sf-data/src/fields.rs`) and `docs/FORMATS.md` §4's
//! record map — the 5-byte `UnitSpells`/`UnitEquipment` rows and the 6-byte
//! `SpellLineEffects` row are named there):
//!
//! | parent | child (chunk, key field) |
//! |---|---|
//! | 2024 `units` | 2026 `unit_spells` (UnitID), 2025 `unit_equipment` (UnitID), 2040 `unit_loot` (UnitID), 2028 `army_unit_resource` (UnitID) |
//! | 2003 `items` | 2004 `item_stats`, 2012 `item_ui`, 2015 `item_weapon`, 2014 `item_effects`, 2017 `item_requirements`, 2018 `item_spell_reference`, 2013 `item_change_list` (all ItemID) |
//! | 2029 `buildings` | 2031 `building_requirements` (BuildingID), 2030 `building_polygon` (BuildingID, read-only: variable-length) |
//! | 2054 `spell_lines` | 2056 `spell_line_effects` (SpellLine) |
//!
//! # Names
//!
//! [`TableDoc::display_name`] resolves them: a unit, item, building or race stores a `StringID`
//! into the `text` table (2016) and shows that text in the document's language (1 = English, the
//! game's); a spell has no text id of its own, so its name is its **spell line's**
//! (`spells.SpellLine` → `spell_lines.StringID` → `text`).

use super::model::TableDoc;
use serde_json::Value;

/// A table keyed by a parent row's id, shown under it.
#[derive(Clone, Copy, Debug)]
pub struct ChildTable {
    /// The parent chunk whose row's id the child carries.
    pub parent: u16,
    /// The child chunk.
    pub chunk: u16,
    /// The child's field that carries the parent's id.
    pub key_field: &'static str,
    /// The sub-grid's heading.
    pub title: &'static str,
    /// The columns to show, by field name; empty shows every field.
    pub columns: &'static [&'static str],
    /// Whether the child's rows can be edited here. A variable-length chunk (2030, 2057) is
    /// shown but not editable as a set: its records carry points the form does not describe.
    pub editable: bool,
}

/// One topic of the editor.
#[derive(Clone, Copy, Debug)]
pub struct Preset {
    pub id: &'static str,
    pub title: &'static str,
    /// The tables of the topic. The first is the primary one: its rows get names and the
    /// `list_columns`; the others list their first fields.
    pub chunks: &'static [u16],
    /// The field of the primary table holding a text id, when it has one.
    pub name_field: Option<&'static str>,
    /// A string field to name a row by when the text lookup finds nothing (a unit's handle).
    pub fallback_field: Option<&'static str>,
    /// The columns of the primary table's list, by field name.
    pub list_columns: &'static [&'static str],
    /// The tables keyed by this preset's rows (shown as sub-grids under the selected row).
    pub children: &'static [ChildTable],
}

/// The child tables, one entry per parent/child pair.
pub const CHILDREN: &[ChildTable] = &[
    ChildTable {
        parent: 2024,
        chunk: 2026,
        key_field: "UnitID",
        title: "Spells",
        columns: &["Count", "SpellID"],
        editable: true,
    },
    ChildTable {
        parent: 2024,
        chunk: 2025,
        key_field: "UnitID",
        title: "Equipment",
        columns: &["SlotType", "ItemID"],
        editable: true,
    },
    ChildTable {
        parent: 2024,
        chunk: 2040,
        key_field: "UnitID",
        title: "Loot",
        columns: &[
            "Count", "ItemID1", "Chance1", "ItemID2", "Chance2", "ItemID3",
        ],
        editable: true,
    },
    ChildTable {
        parent: 2024,
        chunk: 2028,
        key_field: "UnitID",
        title: "Army costs",
        columns: &["Good", "Count"],
        editable: true,
    },
    ChildTable {
        parent: 2003,
        chunk: 2004,
        key_field: "ItemID",
        title: "Stats",
        columns: &[],
        editable: true,
    },
    ChildTable {
        parent: 2003,
        chunk: 2012,
        key_field: "ItemID",
        title: "UI",
        columns: &["Count", "MeshName", "DisplayMode", "UseAlphaMesh"],
        editable: true,
    },
    ChildTable {
        parent: 2003,
        chunk: 2015,
        key_field: "ItemID",
        title: "Weapon",
        columns: &[
            "DamageMin",
            "DamageMax",
            "RangeMin",
            "RangeMax",
            "Speed",
            "WeaponType",
            "WeaponMaterial",
        ],
        editable: true,
    },
    ChildTable {
        parent: 2003,
        chunk: 2014,
        key_field: "ItemID",
        title: "Effects",
        columns: &["Count", "SpellID"],
        editable: true,
    },
    ChildTable {
        parent: 2003,
        chunk: 2017,
        key_field: "ItemID",
        title: "Requirements",
        columns: &["Count", "SkillMajorID", "SkillMinorID", "SkillLevel"],
        editable: true,
    },
    ChildTable {
        parent: 2003,
        chunk: 2018,
        key_field: "ItemID",
        title: "Spell reference",
        columns: &["SpellID"],
        editable: true,
    },
    ChildTable {
        parent: 2003,
        chunk: 2013,
        key_field: "ItemID",
        title: "Changes",
        columns: &["NewItemID"],
        editable: true,
    },
    ChildTable {
        parent: 2029,
        chunk: 2031,
        key_field: "BuildingID",
        title: "Costs",
        columns: &["GoodID", "Amount"],
        editable: true,
    },
    ChildTable {
        parent: 2050,
        chunk: 2065,
        key_field: "ObjectID",
        title: "Loot",
        columns: &[
            "Count", "ItemID1", "Chance1", "ItemID2", "Chance2", "ItemID3",
        ],
        editable: true,
    },
    ChildTable {
        parent: 2029,
        chunk: 2030,
        key_field: "BuildingID",
        title: "Outline (read-only)",
        columns: &["OutlineID", "bCastShadow", "Count"],
        editable: false,
    },
    ChildTable {
        parent: 2054,
        chunk: 2056,
        key_field: "SpellLine",
        title: "Effects",
        columns: &["Type", "Count", "Effect"],
        editable: true,
    },
];

/// The child tables of one parent table.
pub fn children_of(parent: u16) -> impl Iterator<Item = &'static ChildTable> {
    CHILDREN.iter().filter(move |c| c.parent == parent)
}

pub const PRESETS: &[Preset] = &[
    Preset {
        id: "units",
        title: "Units",
        chunks: &[2024, 2005],
        name_field: Some("StringID"),
        fallback_field: Some("Description"),
        list_columns: &["StringID", "CreoID", "XP"],
        children: &[],
    },
    Preset {
        id: "spells",
        title: "Spells",
        chunks: &[2002, 2054],
        name_field: None,
        fallback_field: None,
        list_columns: &["ManaUsage", "RangeMax", "TargetType"],
        children: &[],
    },
    Preset {
        id: "equipment",
        title: "Equipment",
        chunks: &[2003, 2004, 2012, 2015],
        name_field: Some("StringID"),
        fallback_field: None,
        list_columns: &["ItemType1", "ItemType2", "MerchantPurchasePrice"],
        children: &[],
    },
    Preset {
        id: "buildings",
        title: "Buildings",
        chunks: &[2029, 2036],
        name_field: Some("StringID"),
        fallback_field: None,
        list_columns: &["RaceID", "LifePoints", "MaxWorkers"],
        children: &[],
    },
    Preset {
        id: "objects",
        title: "Objects",
        // The map objects (trees, rocks, chests, corpses): the row and its drop table. The Data
        // tab (`dbedit::details`) is the designed home; this preset keeps the plain table editor
        // able to reach the rows until the shell shows the Data tab.
        chunks: &[2050],
        name_field: Some("StringID"),
        fallback_field: None,
        list_columns: &["ResourceAmount", "Height"],
        children: &[],
    },
];

/// The preset with this id.
pub fn find(id: &str) -> Option<&'static Preset> {
    PRESETS.iter().find(|p| p.id == id)
}

/// A JSON value as list text.
fn cell(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

impl Preset {
    /// The primary table.
    pub fn primary(&self) -> Option<u16> {
        self.chunks.first().copied()
    }

    /// The columns the list of `chunk` shows: the preset's for the primary table, the first
    /// non-identity fields for the others.
    pub fn columns(&self, doc: &TableDoc, chunk: u16) -> Vec<&'static str> {
        if self.primary() == Some(chunk) {
            return self
                .list_columns
                .iter()
                .copied()
                .filter(|c| doc.resolve(chunk, c).is_some())
                .collect();
        }
        let identity = doc.identity(chunk);
        doc.fields(chunk)
            .iter()
            .map(|f| f.name)
            .filter(|n| Some(*n) != identity)
            .take(3)
            .collect()
    }

    /// A row's display name: the text behind its `StringID` in the document's language, else a
    /// unit's handle, else a spell's line name, else empty (the list then shows the key alone).
    pub fn row_label(&self, doc: &TableDoc, chunk: u16, key: i64) -> String {
        if self.primary() != Some(chunk) {
            return String::new();
        }
        doc.display_name(chunk, key)
    }

    /// The text of one list cell.
    pub fn cell_text(&self, doc: &TableDoc, chunk: u16, key: i64, column: &str) -> String {
        doc.value_of(chunk, key, column)
            .map(|v| cell(&v))
            .unwrap_or_default()
    }

    /// The tables of the preset that the document can edit.
    pub fn editable_chunks(&self, doc: &TableDoc) -> Vec<u16> {
        let have = doc.chunks();
        self.chunks
            .iter()
            .copied()
            .filter(|c| have.contains(c))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::super::model::testutil::*;
    use super::*;
    use sf_data::Database;

    #[test]
    fn every_preset_names_real_tables_and_fields() {
        for preset in PRESETS {
            assert!(!preset.chunks.is_empty(), "{}", preset.id);
            for chunk in preset.chunks {
                let spec = sf_data::fields::spec(*chunk)
                    .unwrap_or_else(|| panic!("{}: no field map for {chunk}", preset.id));
                assert!(
                    sf_mod::identity_key(*chunk).is_some(),
                    "{}: {} has no integer identity",
                    preset.id,
                    spec.name
                );
            }
            let primary = preset.chunks[0];
            let spec = sf_data::fields::spec(primary).unwrap();
            let has = |name: &str| {
                spec.fields.iter().any(|f| {
                    f.name.eq_ignore_ascii_case(name)
                        || f.aliases.iter().any(|a| a.eq_ignore_ascii_case(name))
                })
            };
            for column in preset.list_columns {
                assert!(
                    has(column),
                    "{}: no column {column} in {}",
                    preset.id,
                    spec.name
                );
            }
            for field in preset.name_field.iter().chain(preset.fallback_field.iter()) {
                assert!(
                    has(field),
                    "{}: no field {field} in {}",
                    preset.id,
                    spec.name
                );
            }
        }
    }

    #[test]
    fn preset_ids_are_unique_and_findable() {
        for preset in PRESETS {
            assert_eq!(find(preset.id).map(|p| p.title), Some(preset.title));
        }
        let mut ids: Vec<_> = PRESETS.iter().map(|p| p.id).collect();
        ids.sort_unstable();
        ids.dedup();
        assert_eq!(ids.len(), PRESETS.len());
        assert!(find("nope").is_none());
    }

    #[test]
    fn spell_rows_are_listed_by_their_line_name() {
        let doc = spells_doc();
        let preset = find("spells").unwrap();
        // No spell line row in the fixture: the id is all there is to show.
        assert_eq!(preset.row_label(&doc, 2002, 1), "spell 1");
        assert_eq!(preset.cell_text(&doc, 2002, 2, "ManaUsage"), "20");
        assert_eq!(
            preset.columns(&doc, 2002),
            vec!["ManaUsage", "RangeMax", "TargetType"]
        );
        assert_eq!(preset.editable_chunks(&doc), vec![2002]);
    }

    /// A spell's name is its spell line's: `spells.SpellLine` -> `spell_lines.StringID` -> text.
    #[test]
    fn a_spell_takes_its_name_from_its_spell_line() {
        // spells: SpellID u16 @0, SpellLine u16 @2 (76-byte rows).
        let spell = |id: u16, line: u16| {
            let mut r = vec![0u8; 76];
            r[0..2].copy_from_slice(&id.to_le_bytes());
            r[2..4].copy_from_slice(&line.to_le_bytes());
            r
        };
        // spell_lines: SpellLineID u16 @0, StringID u16 @2 (75-byte rows).
        let line = |id: u16, text_id: u16| {
            let mut r = vec![0u8; 75];
            r[0..2].copy_from_slice(&id.to_le_bytes());
            r[2..4].copy_from_slice(&text_id.to_le_bytes());
            r
        };
        // text: ID u16 @0, Language u8 @2, String Str(512) @54.
        let text = |id: u16, language: u8, s: &str| {
            let mut r = vec![0u8; 566];
            r[0..2].copy_from_slice(&id.to_le_bytes());
            r[2] = language;
            r[54..54 + s.len()].copy_from_slice(s.as_bytes());
            r
        };
        let db = Database::parse(&cff(&[
            (2002, 3, [spell(1, 7), spell(2, 8)].concat()),
            (2054, 1, [line(7, 500), line(8, 999)].concat()),
            (2016, 1, text(500, 1, "Fireball, Greater")),
        ]))
        .unwrap();
        let doc = TableDoc::new(db);
        let preset = find("spells").unwrap();
        assert_eq!(preset.row_label(&doc, 2002, 1), "Fireball, Greater");
        // A line the baseline lacks: the id is named.
        assert_eq!(preset.row_label(&doc, 2002, 2), "spell 2");
    }

    #[test]
    fn every_preset_child_is_a_real_table_keyed_by_a_real_field() {
        let mut seen = Vec::new();
        for preset in PRESETS {
            for child in children_of(preset.chunks[0])
                .chain(preset.chunks[1..].iter().flat_map(|c| children_of(*c)))
            {
                let spec = sf_data::fields::spec(child.chunk)
                    .unwrap_or_else(|| panic!("no field map for child {}", child.chunk));
                assert!(
                    spec.fields.iter().any(|f| f.name == child.key_field),
                    "child {} ({}) has no field {:?}",
                    child.chunk,
                    spec.name,
                    child.key_field
                );
                assert!(
                    sf_mod::identity_key(child.chunk).is_some(),
                    "child {} has no integer identity",
                    child.chunk
                );
                // A child row set is addressed by the parent's id, so the field the parent's id
                // lands in must be the child's own identity field.
                assert_eq!(
                    sf_mod::identity_field(child.chunk),
                    Some(child.key_field),
                    "child {} is keyed by its first field, which is not {:?}",
                    child.chunk,
                    child.key_field
                );
                for column in child.columns {
                    assert!(
                        spec.fields.iter().any(|f| f.name == *column),
                        "child {} ({}) has no column {column}",
                        child.chunk,
                        spec.name
                    );
                }
                seen.push((child.parent, child.chunk));
            }
        }
        // Every declared child is reachable from some preset's tables.
        assert!(seen.contains(&(2024, 2026)));
        assert!(seen.contains(&(2003, 2004)));
        assert!(seen.contains(&(2029, 2031)));
        assert!(seen.contains(&(2054, 2056)));
        // A preset that lists several tables of another preset visits the same child twice; the
        // declared list has each pair once.
        seen.sort_unstable();
        seen.dedup();
        assert_eq!(seen.len(), CHILDREN.len());
    }

    /// A unit's name comes from the text table behind its `StringID` in the document's language;
    /// the handle is the fallback.
    #[test]
    fn unit_names_resolve_through_the_text_table() {
        // units: UnitID u16 @0, StringID u16 @2, Description Str(40) @23.
        let unit = |id: u16, text_id: u16, handle: &str| {
            let mut r = vec![0u8; 64];
            r[0..2].copy_from_slice(&id.to_le_bytes());
            r[2..4].copy_from_slice(&text_id.to_le_bytes());
            r[23..23 + handle.len()].copy_from_slice(handle.as_bytes());
            r
        };
        // text: ID u16 @0, Language u8 @2, String Str(512) @54.
        let text = |id: u16, language: u8, s: &str| {
            let mut r = vec![0u8; 566];
            r[0..2].copy_from_slice(&id.to_le_bytes());
            r[2] = language;
            r[54..54 + s.len()].copy_from_slice(s.as_bytes());
            r
        };
        let units = [unit(1, 100, "u_one"), unit(2, 999, "u_two")].concat();
        let texts = [text(100, 1, "Stranger"), text(100, 0, "Fremder")].concat();
        let db = Database::parse(&cff(&[(2024, 1, units), (2016, 1, texts)])).unwrap();
        let mut doc = TableDoc::new(db);
        let preset = find("units").unwrap();
        // Language 1 is the game's default (English).
        assert_eq!(doc.text(100), Some("Stranger"));
        assert_eq!(preset.row_label(&doc, 2024, 1), "Stranger");
        // A language the text does not carry falls back to the lowest one it has.
        doc.set_language(4);
        assert_eq!(preset.row_label(&doc, 2024, 1), "Fremder");
        doc.set_language(0);
        assert_eq!(preset.row_label(&doc, 2024, 1), "Fremder");
        // No text entry: the handle.
        assert_eq!(preset.row_label(&doc, 2024, 2), "u_two");
    }
}
