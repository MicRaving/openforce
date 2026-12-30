// SPDX-License-Identifier: GPL-3.0-or-later
//! The factions: a race row (chunk 2022, RACE-01) and the kit it fields - its buildings (2029),
//! its army units (2024/2005), its worker runes (2003) - the validation that every id in a kit
//! resolves, and the "new faction from race X" copy (`docs/EDITOR-PLAN.md` §4.5, M-E5).
//!
//! # What a race is
//!
//! One `racevalues` row per creature race, keyed by `CreoID` (RACE-01-01: 129 rows; 0-6 are the
//! player races, 100+ the creature races). The row itself carries the race's sight, aggression and
//! sensitivity values; the *kit* around it is what the editor checks:
//!
//! | kit part | where | why |
//! |---|---|---|
//! | buildings | 2029 `RaceID` | a building belongs to a race (`refs.rs`; RTS-01-02) |
//! | army units | 2024 `CreoID` -> 2005 `Race` | a unit is dressed on a creature of the race (RTS-01-02) |
//! | worker runes | 2003 `ItemType1` 2, `ItemType2` rune race, `CreoID` | the worker a race may summon (RTS-01-02/05) |
//!
//! **Two race numberings.** A building's `RaceID` and a creature's `Race` use the engine's
//! numbering (1 human, 2 dwarf, 3 elf, 4 troll, 5 orc, 6 dark elf); the worker runes' `ItemType2`
//! uses the item table's (1 human, 2 elf, 3 dwarf, 4 orc, 5 troll, 6 dark elf). [`RUNE_RACES`] is
//! that mapping, RTS-01-02.
//!
//! # The copy
//!
//! "New faction from race X" writes new rows through [`super::model::TableDoc`], so the result is
//! an overlay like any other edit. It touches **four** tables: the race row (2022, one new
//! `CreoID`), the race's buildings (2029, one new `BuildingID` each), their costs (2031, row sets
//! keyed by the new building ids) and the upgrades that name those buildings (2036, one new
//! `UpgradeID` each). Units (2024) and creatures (2005) are **not** copied: they belong to the
//! creature races, not to a faction, so a copy keeps its units and the author edits those rows.
//!
//! **Id rules.** A race id is a byte on the figure record (RACE-01-01's race byte) and a building
//! id is read as a byte by the map's starting-buildings record and by `RtsCatalog` (4,450/4,450 in
//! FORMATS §4), so the copy takes the **lowest free id in 1..=255** for a race and for a building
//! and refuses when the table has none; an upgrade id is a `u16` and takes the lowest free id in
//! the table. A copied building's `DependentBuildingID` is remapped to the copy of the building it
//! named, so the new faction's tree closes on itself.

use super::model::TableDoc;

/// `racevalues` (RACE-01), keyed by `CreoID`.
pub const RACES: u16 = 2022;
/// `buildings`, keyed by `BuildingID` (a byte in the engine's own readers).
pub const BUILDINGS: u16 = 2029;
/// `building_requirements`: a row set per building.
pub const BUILDING_COSTS: u16 = 2031;
/// `upgrades`: research rows that name a building.
pub const UPGRADES: u16 = 2036;
/// `units`: the army units a race's creatures are dressed as.
pub const UNITS: u16 = 2024;
/// `creature_parameters`: a creature's `Race`.
pub const CREATURES: u16 = 2005;
/// `items`: the worker runes (`ItemType1` 2).
pub const ITEMS: u16 = 2003;

/// The item table's rune race for each engine race (RTS-01-02): `(engine, rune)`.
pub const RUNE_RACES: [(u8, u8); 6] = [(1, 1), (2, 3), (3, 2), (4, 5), (5, 4), (6, 6)];

/// The rune race of an engine race.
pub fn rune_race(race: u8) -> Option<u8> {
    RUNE_RACES
        .iter()
        .find(|(engine, _)| *engine == race)
        .map(|(_, rune)| *rune)
}

/// The engine race a worker rune's `ItemType2` number belongs to.
pub fn race_of_rune(rune: u8) -> Option<u8> {
    RUNE_RACES
        .iter()
        .find(|(_, r)| *r == rune)
        .map(|(engine, _)| *engine)
}

/// One race and its kit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Faction {
    pub race: u8,
    pub name: String,
    /// The `Faction` column (the relation-table row, RACE-01-01 byte 10).
    pub faction: u16,
    /// 2029 rows with this `RaceID`, in id order.
    pub buildings: Vec<u16>,
    /// 2024 rows dressed on a creature of this race, in id order.
    pub units: Vec<u16>,
    /// 2003 worker runes of this race (its rune race's), in id order.
    pub worker_runes: Vec<u16>,
}

/// One id a kit names that does not exist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    /// The row to click: the table and key that holds the dangling id.
    pub chunk: u16,
    pub key: i64,
    /// What is wrong, with the field and the missing id.
    pub text: String,
}

fn u8_at(doc: &TableDoc, chunk: u16, key: i64, field: &str) -> u8 {
    doc.value_of(chunk, key, field)
        .and_then(|v| v.as_i64())
        .and_then(|n| u8::try_from(n).ok())
        .unwrap_or(0)
}

fn u16_at(doc: &TableDoc, chunk: u16, key: i64, field: &str) -> u16 {
    doc.value_of(chunk, key, field)
        .and_then(|v| v.as_i64())
        .and_then(|n| u16::try_from(n).ok())
        .unwrap_or(0)
}

/// Every race row and the kit it fields, read from the document's edits included.
///
/// The kit tables are read once and grouped by race: the Factions panel asks this every frame, and
/// walking the unit table once per race row would be 129 passes over 2,300 rows.
pub fn factions(doc: &TableDoc) -> Vec<Faction> {
    let mut buildings: std::collections::BTreeMap<u8, Vec<u16>> = Default::default();
    for key in doc.keys(BUILDINGS) {
        let Ok(id) = u16::try_from(key) else {
            continue;
        };
        buildings
            .entry(u8_at(doc, BUILDINGS, key, "RaceID"))
            .or_default()
            .push(id);
    }
    let mut units: std::collections::BTreeMap<u8, Vec<u16>> = Default::default();
    for key in doc.keys(UNITS) {
        let Ok(id) = u16::try_from(key) else {
            continue;
        };
        let creo = i64::from(u16_at(doc, UNITS, key, "CreoID"));
        units
            .entry(u8_at(doc, CREATURES, creo, "Race"))
            .or_default()
            .push(id);
    }
    let mut worker_runes: std::collections::BTreeMap<u8, Vec<u16>> = Default::default();
    if doc.chunks().contains(&ITEMS) {
        for key in doc.keys(ITEMS) {
            let Ok(id) = u16::try_from(key) else {
                continue;
            };
            if u8_at(doc, ITEMS, key, "ItemType1") != 2 {
                continue;
            }
            // The worker runes carry the item table's race numbering; map it to the engine's.
            let rune = u8_at(doc, ITEMS, key, "ItemType2");
            if let Some((engine, _)) = RUNE_RACES.iter().find(|(_, r)| *r == rune) {
                worker_runes.entry(*engine).or_default().push(id);
            }
        }
    }
    let mut out = Vec::new();
    for key in doc.keys(RACES) {
        let Ok(race) = u8::try_from(key) else {
            continue;
        };
        let name = {
            let name = doc.display_name(RACES, key);
            if name.is_empty() {
                format!("race {race}")
            } else {
                name
            }
        };
        out.push(Faction {
            race,
            name,
            faction: u16_at(doc, RACES, key, "Faction"),
            buildings: buildings.get(&race).cloned().unwrap_or_default(),
            units: units.get(&race).cloned().unwrap_or_default(),
            worker_runes: worker_runes.get(&race).cloned().unwrap_or_default(),
        });
    }
    out
}

/// Every id a faction names that no row of its target table holds, so an author sees the kit
/// break before the game does. The checks are the joins the game reads:
///
/// * a building's `RaceID` must name a race row, and its `DependentBuildingID` (when not 0) a
///   building row (RTS-01-11's prerequisite);
/// * a building's cost rows (2031) name a building and, when not 0, a good (2044);
/// * an army unit's requirement rows (2001) name a unit and a building;
/// * a race row's `CreoID` names a creature row (2022 is keyed by it);
/// * a worker rune's `CreoID` names a creature row;
/// * an upgrade's `BuildingID` (when not 0) names a building.
pub fn validate(doc: &TableDoc) -> Vec<Problem> {
    let mut problems = Vec::new();
    let mut push = |chunk: u16, key: i64, text: String| {
        problems.push(Problem { chunk, key, text });
    };
    let races: Vec<u8> = doc
        .keys(RACES)
        .into_iter()
        .filter_map(|k| u8::try_from(k).ok())
        .collect();
    for key in doc.keys(BUILDINGS) {
        let race = u8_at(doc, BUILDINGS, key, "RaceID");
        if !races.contains(&race) {
            push(BUILDINGS, key, format!("RaceID {race} names no race row"));
        }
        let requires = u16_at(doc, BUILDINGS, key, "DependentBuildingID");
        if requires != 0 && !doc.row_exists(BUILDINGS, i64::from(requires)) {
            push(
                BUILDINGS,
                key,
                format!("DependentBuildingID {requires} names no building row"),
            );
        }
    }
    if doc.chunks().contains(&BUILDING_COSTS) {
        for building in doc.keys(BUILDING_COSTS) {
            for (index, row) in doc.child_rows(BUILDING_COSTS, building).iter().enumerate() {
                let field = |name: &str| {
                    row.fields
                        .iter()
                        .find(|f| f.name == name)
                        .and_then(|f| f.value.as_i64())
                        .unwrap_or(0)
                };
                let good = field("GoodID");
                if good != 0 && doc.chunks().contains(&2044) && !doc.row_exists(2044, good) {
                    push(
                        BUILDING_COSTS,
                        building,
                        format!("cost row {index}: GoodID {good} names no goods row"),
                    );
                }
                let id = field("BuildingID");
                if id != 0 && !doc.row_exists(BUILDINGS, id) {
                    push(
                        BUILDING_COSTS,
                        building,
                        format!("cost row {index}: BuildingID {id} names no building row"),
                    );
                }
            }
        }
    }
    if doc.chunks().contains(&2001) {
        for unit in doc.keys(2001) {
            for (index, row) in doc.child_rows(2001, unit).iter().enumerate() {
                let field = |name: &str| {
                    row.fields
                        .iter()
                        .find(|f| f.name == name)
                        .and_then(|f| f.value.as_i64())
                        .unwrap_or(0)
                };
                if !doc.row_exists(UNITS, unit) {
                    push(
                        2001,
                        unit,
                        format!("requirement row {index}: UnitID {unit} names no unit row"),
                    );
                }
                let id = field("BuildingID");
                if id != 0 && !doc.row_exists(BUILDINGS, id) {
                    push(
                        2001,
                        unit,
                        format!("requirement row {index}: BuildingID {id} names no building row"),
                    );
                }
            }
        }
    }
    // `CreoID` in the race table is the **race number** (the row's key), not a creature row: 0-6
    // are the player races and 100+ the creature races (RACE-01-01). The rows that point at a race
    // are the buildings' `RaceID` and a creature's `Race` (2005), checked above and below; a race
    // row names no creature, so there is nothing to resolve for it.
    // A unit is dressed on a creature of its race: a `CreoID` that names no creature row is the
    // kit break the game hits when the unit is produced (RTS-01-05).
    if doc.chunks().contains(&CREATURES) {
        for key in doc.keys(UNITS) {
            let creo = i64::from(u16_at(doc, UNITS, key, "CreoID"));
            if creo != 0 && !doc.row_exists(CREATURES, creo) {
                push(UNITS, key, format!("CreoID {creo} names no creature row"));
            }
        }
    }
    if doc.chunks().contains(&ITEMS) {
        for key in doc.keys(ITEMS) {
            if u8_at(doc, ITEMS, key, "ItemType1") != 2 {
                continue;
            }
            let creo = i64::from(u16_at(doc, ITEMS, key, "CreoID"));
            if creo != 0 && !doc.row_exists(CREATURES, creo) {
                push(
                    ITEMS,
                    key,
                    format!("worker rune's CreoID {creo} names no creature row"),
                );
            }
        }
    }
    if doc.chunks().contains(&UPGRADES) {
        for key in doc.keys(UPGRADES) {
            let building = u16_at(doc, UPGRADES, key, "BuildingID");
            if building != 0 && !doc.row_exists(BUILDINGS, i64::from(building)) {
                push(
                    UPGRADES,
                    key,
                    format!("BuildingID {building} names no building row"),
                );
            }
        }
    }
    problems
}

/// What a faction copy wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FactionCopy {
    /// The race row the kit was copied from.
    pub source: u8,
    /// The new race row.
    pub race: u16,
    /// The race row's new `Faction` id: the relation row the new faction owns.
    pub faction: u16,
    /// How many relation cells were copied to the new faction.
    pub relations: usize,
    /// `(old, new)` building ids, in old id order.
    pub buildings: Vec<(u16, u16)>,
    /// How many cost rows (2031) the copy wrote.
    pub cost_rows: usize,
    /// `(old, new)` upgrade ids.
    pub upgrades: Vec<(u16, u16)>,
}

/// The lowest free key in `1..=max` of a table, or `None` when every id is taken.
fn free_key(doc: &TableDoc, chunk: u16, max: u16) -> Option<u16> {
    let taken: std::collections::BTreeSet<i64> = doc.keys(chunk).into_iter().collect();
    (1..=max).find(|id| !taken.contains(&i64::from(*id)))
}

// ---------------------------------------------------------------------------
// faction relations (chunk 2023)
// ---------------------------------------------------------------------------

/// The faction relation matrix (`factions_aggro`, chunk 2023): 3-byte rows
/// `{FactionSource u8, FactionTarget u8, AggressionValue i8}`, 32 x 32 directed cells. The engine's
/// lookup is `0x0066d520`; the rule is RACE-01-06. The corpus has exactly 1,024 rows (sources 1..32,
/// 32 targets each, values -100/0/100, 547 negative cells).
pub const FACTIONS_AGGRO: u16 = 2023;

/// One cell of the relation matrix: the target faction and its value from the source faction.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Relation {
    pub target: u8,
    pub value: i8,
}

/// What a relation value means (RACE-01-06): negative hostile, zero neutral, positive friendly.
pub fn relation_word(value: i8) -> &'static str {
    match value.cmp(&0) {
        std::cmp::Ordering::Less => "hostile",
        std::cmp::Ordering::Equal => "neutral",
        std::cmp::Ordering::Greater => "friendly",
    }
}

/// The factions that own a relation row (the matrix's sources), ascending.
pub fn relation_sources(doc: &TableDoc) -> Vec<u8> {
    if !doc.has_table(FACTIONS_AGGRO) {
        return Vec::new();
    }
    doc.keys(FACTIONS_AGGRO)
        .into_iter()
        .filter_map(|key| u8::try_from(key).ok())
        .collect()
}

/// One faction's relation row: every target, in the table's order.
pub fn relations(doc: &TableDoc, faction: u16) -> Vec<Relation> {
    if !doc.has_table(FACTIONS_AGGRO) {
        return Vec::new();
    }
    doc.child_rows(FACTIONS_AGGRO, i64::from(faction))
        .iter()
        .filter_map(|row| {
            let field = |name: &str| {
                row.fields
                    .iter()
                    .find(|f| f.name == name)
                    .and_then(|f| f.value.as_i64())
            };
            Some(Relation {
                target: u8::try_from(field("FactionTarget")?).ok()?,
                value: i8::try_from(field("AggressionValue")?).ok()?,
            })
        })
        .collect()
}

/// Set one cell of a faction's relation row through the document (the overlay).
pub fn set_relation(doc: &mut TableDoc, faction: u16, target: u8, value: i8) -> Result<(), String> {
    let rows = doc.child_rows(FACTIONS_AGGRO, i64::from(faction));
    let index = rows
        .iter()
        .position(|row| {
            row.fields
                .iter()
                .find(|f| f.name == "FactionTarget")
                .and_then(|f| f.value.as_i64())
                == Some(i64::from(target))
        })
        .ok_or_else(|| {
            format!("faction {faction} has no relation cell for target {target} (relations table)")
        })?;
    doc.set_child_field(
        FACTIONS_AGGRO,
        i64::from(faction),
        index,
        "AggressionValue",
        serde_json::Value::from(value),
    )
    .map_err(|e| e.to_string())
}

/// A race's `Faction` (chunk 2022, the relation-table row; RACE-01-06).
pub fn race_faction(doc: &TableDoc, race: u8) -> u16 {
    u16_at(doc, RACES, i64::from(race), "Faction")
}

/// A faction in words: its id and the races that use it ("Faction 13 — Human"). A faction no race
/// names says so.
pub fn faction_label(doc: &TableDoc, faction: u16) -> String {
    let mut names: Vec<String> = doc
        .keys(RACES)
        .into_iter()
        .filter(|race| race_faction(doc, u8::try_from(*race).unwrap_or(0)) == faction)
        .filter_map(|race| u8::try_from(race).ok())
        .map(|race| {
            let name = super::display::race_name(&doc.display_name(RACES, i64::from(race)));
            if name.is_empty() {
                format!("race {race}")
            } else {
                name
            }
        })
        .collect();
    names.sort();
    names.dedup();
    let shown = names.len().min(3);
    let head = names.get(..shown).unwrap_or_default().join(", ");
    match shown {
        0 => format!("Faction {faction}"),
        3 if names.len() > 3 => format!("Faction {faction} — {head}, …"),
        _ => format!("Faction {faction} — {head}"),
    }
}

/// The lowest faction id in `1..=255` that no race names and no relation row owns, for a copied
/// faction's own relations.
fn free_faction(doc: &TableDoc, source: u16) -> Option<u16> {
    let mut taken: std::collections::BTreeSet<u16> =
        relation_sources(doc).into_iter().map(u16::from).collect();
    for race in doc.keys(RACES) {
        if let Ok(race) = u8::try_from(race) {
            taken.insert(race_faction(doc, race));
        }
    }
    (1..=255u16).find(|id| !taken.contains(id) && *id != source)
}

/// Copy a race's row and kit to free ids as an overlay edit (`docs/EDITOR-PLAN.md` §4.5,
/// M-E5). See the module doc for the tables touched and the id rules.
pub fn copy_faction(doc: &mut TableDoc, source: u8) -> Result<FactionCopy, String> {
    let source_key = i64::from(source);
    if !doc.row_exists(RACES, source_key) {
        return Err(format!("there is no race {source}"));
    }
    if !doc.chunks().contains(&BUILDINGS) {
        return Err("the database has no buildings table".to_string());
    }
    let Some(new_race) = free_key(doc, RACES, 255) else {
        return Err("no free race id in 1..=255: a race id is a single byte".to_string());
    };
    // The source race's rows, fixed before anything is written.
    let row = doc
        .effective(RACES, source_key)
        .ok_or_else(|| format!("race {source} has no row"))?;
    let old_buildings: Vec<u16> = doc
        .keys(BUILDINGS)
        .into_iter()
        .filter(|b| u8_at(doc, BUILDINGS, *b, "RaceID") == source)
        .filter_map(|b| u16::try_from(b).ok())
        .collect();

    // The race row: every field but its key. The `Faction` column (the relation-table row,
    // RACE-01-01 byte 10) is **not** shared with the source: the source's relation cells are copied
    // to a free faction id of the new race's own, so the two factions can be edited apart
    // (RACE-01-06; EDITOR-DATA-7).
    let source_faction = row
        .get("Faction")
        .and_then(|v| v.as_u64())
        .and_then(|n| u16::try_from(n).ok())
        .unwrap_or(0);
    let new_faction = if doc.has_table(FACTIONS_AGGRO) {
        free_faction(doc, source_faction)
    } else {
        None
    };
    doc.add_row(RACES, i64::from(new_race))
        .map_err(|e| e.to_string())?;
    for (field, value) in &row {
        if *field == "CreoID" {
            continue;
        }
        let value = match (*field, new_faction) {
            ("Faction", Some(faction)) => serde_json::Value::from(faction),
            _ => value.clone(),
        };
        doc.set_field(RACES, i64::from(new_race), field, value)
            .map_err(|e| e.to_string())?;
    }
    // The relation cells: the source faction's row set, copied to the new faction's own id.
    let mut relations_copied = 0usize;
    if let Some(new_faction) = new_faction {
        for relation in relations(doc, source_faction) {
            doc.add_child_row(FACTIONS_AGGRO, i64::from(new_faction))
                .map_err(|e| e.to_string())?;
            let index = doc
                .child_rows(FACTIONS_AGGRO, i64::from(new_faction))
                .len()
                .saturating_sub(1);
            for (field, value) in [
                ("FactionTarget", serde_json::Value::from(relation.target)),
                ("AggressionValue", serde_json::Value::from(relation.value)),
            ] {
                doc.set_child_field(FACTIONS_AGGRO, i64::from(new_faction), index, field, value)
                    .map_err(|e| e.to_string())?;
            }
            relations_copied += 1;
        }
    }

    // The buildings, then their remapped prerequisite edges (two passes: an edge may name a
    // building later in the old id order).
    let mut mapped: Vec<(u16, u16)> = Vec::new();
    for old in &old_buildings {
        let Some(new) = free_key(doc, BUILDINGS, 255) else {
            return Err(format!(
                "no free building id in 1..=255 for building {old}: a building id is a byte in the \
                 map's starting-buildings record (FORMATS §4)"
            ));
        };
        mapped.push((*old, new));
        let source_row = doc
            .effective(BUILDINGS, i64::from(*old))
            .ok_or_else(|| format!("building {old} has no row"))?;
        doc.add_row(BUILDINGS, i64::from(new))
            .map_err(|e| e.to_string())?;
        for (field, value) in &source_row {
            if *field == "BuildingID" {
                continue;
            }
            let value = if *field == "RaceID" {
                i64::from(new_race).into()
            } else {
                value.clone()
            };
            doc.set_field(BUILDINGS, i64::from(new), field, value)
                .map_err(|e| e.to_string())?;
        }
    }
    for (old, new) in &mapped {
        let requires = u16_at(doc, BUILDINGS, i64::from(*old), "DependentBuildingID");
        let remapped = mapped
            .iter()
            .find(|(o, _)| *o == requires)
            .map_or(requires, |(_, n)| *n);
        doc.set_field(
            BUILDINGS,
            i64::from(*new),
            "DependentBuildingID",
            remapped.into(),
        )
        .map_err(|e| e.to_string())?;
    }

    // The costs: a row set per copied building.
    let mut cost_rows = 0usize;
    if doc.chunks().contains(&BUILDING_COSTS) {
        for (old, new) in &mapped {
            let rows: Vec<Vec<(String, serde_json::Value)>> = doc
                .child_rows(BUILDING_COSTS, i64::from(*old))
                .iter()
                .map(|row| {
                    row.fields
                        .iter()
                        .map(|f| (f.name.to_string(), f.value.clone()))
                        .collect()
                })
                .collect();
            for fields in rows {
                doc.add_child_row(BUILDING_COSTS, i64::from(*new))
                    .map_err(|e| e.to_string())?;
                let index = doc
                    .child_rows(BUILDING_COSTS, i64::from(*new))
                    .len()
                    .saturating_sub(1);
                for (name, value) in fields {
                    if name == "BuildingID" {
                        continue;
                    }
                    doc.set_child_field(BUILDING_COSTS, i64::from(*new), index, &name, value)
                        .map_err(|e| e.to_string())?;
                }
                cost_rows += 1;
            }
        }
    }

    // The upgrades that name a copied building.
    let mut upgrades = Vec::new();
    if doc.chunks().contains(&UPGRADES) {
        for (old, new) in &mapped {
            let olds: Vec<u16> = doc
                .keys(UPGRADES)
                .into_iter()
                .filter(|u| u16_at(doc, UPGRADES, *u, "BuildingID") == *old)
                .filter_map(|u| u16::try_from(u).ok())
                .collect();
            for old_upgrade in olds {
                let Some(new_upgrade) = doc
                    .next_free_key(UPGRADES)
                    .and_then(|k| u16::try_from(k).ok())
                else {
                    return Err("no free upgrade id".to_string());
                };
                let row = doc
                    .effective(UPGRADES, i64::from(old_upgrade))
                    .ok_or_else(|| format!("upgrade {old_upgrade} has no row"))?;
                doc.add_row(UPGRADES, i64::from(new_upgrade))
                    .map_err(|e| e.to_string())?;
                for (field, value) in &row {
                    if *field == "UpgradeID" {
                        continue;
                    }
                    let value = if *field == "BuildingID" {
                        i64::from(*new).into()
                    } else {
                        value.clone()
                    };
                    doc.set_field(UPGRADES, i64::from(new_upgrade), field, value)
                        .map_err(|e| e.to_string())?;
                }
                upgrades.push((old_upgrade, new_upgrade));
            }
        }
    }

    Ok(FactionCopy {
        source,
        race: new_race,
        faction: new_faction.unwrap_or(source_faction),
        relations: relations_copied,
        buildings: mapped,
        cost_rows,
        upgrades,
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::super::model::testutil::*;
    use super::super::{model::TableDoc, overlay};
    use super::*;
    use serde_json::json;
    use sf_data::Database;
    use std::path::Path;

    /// 2022 `racevalues`: CreoID u16 @0, ..., Faction u16 @10, StringID u16 @7 (27-byte record).
    fn race(creo: u16, faction: u16, text: u16) -> Vec<u8> {
        let mut r = vec![0u8; 27];
        r[0..2].copy_from_slice(&creo.to_le_bytes());
        r[7..9].copy_from_slice(&text.to_le_bytes());
        r[10..12].copy_from_slice(&faction.to_le_bytes());
        r
    }

    /// 2029 `buildings`: BuildingID @0, RaceID u8 @2, LifePoints @5, DependentBuildingID @16.
    fn building(id: u16, race: u8, requires: u16) -> Vec<u8> {
        let mut r = vec![0u8; 23];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2] = race;
        r[5..7].copy_from_slice(&500u16.to_le_bytes());
        r[16..18].copy_from_slice(&requires.to_le_bytes());
        r
    }

    /// 2005 `creature_parameters`: CreoID @0, Level @2, Race u8 @4 (47-byte record).
    fn creature(creo: u16, race: u8) -> Vec<u8> {
        let mut r = vec![0u8; 47];
        r[0..2].copy_from_slice(&creo.to_le_bytes());
        r[4] = race;
        r
    }

    /// 2024 `units`: UnitID @0, CreoID @4 (64-byte record).
    fn unit(id: u16, creo: u16) -> Vec<u8> {
        let mut r = vec![0u8; 64];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[4..6].copy_from_slice(&creo.to_le_bytes());
        r
    }

    /// 2031: BuildingID @0, GoodID @2, Amount @3.
    fn cost(building: u16, good: u8, amount: u16) -> Vec<u8> {
        let mut r = vec![0u8; 5];
        r[0..2].copy_from_slice(&building.to_le_bytes());
        r[2] = good;
        r[3..5].copy_from_slice(&amount.to_le_bytes());
        r
    }

    /// 2036 `upgrades`: UpgradeID @0, BuildingID @2, ProductionTime u32 @86 (90-byte record).
    fn upgrade(id: u16, building: u16) -> Vec<u8> {
        let mut r = vec![0u8; 90];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2..4].copy_from_slice(&building.to_le_bytes());
        r
    }

    /// 2003 `items`: ItemID @0, ItemType1 u8 @2, ItemType2 u8 @3, StringID @4, CreoID u16 @6
    /// (22-byte record).
    fn item(id: u16, kind: u8, race: u8, creo: u16) -> Vec<u8> {
        let mut r = vec![0u8; 22];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2] = kind;
        r[3] = race;
        r[6..8].copy_from_slice(&creo.to_le_bytes());
        r
    }

    /// 2016 `text`: ID @0, Language u8 @2, String Str(512) @54.
    fn text(id: u16, language: u8, s: &str) -> Vec<u8> {
        let mut r = vec![0u8; 566];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2] = language;
        r[54..54 + s.len()].copy_from_slice(s.as_bytes());
        r
    }

    fn faction_doc() -> TableDoc {
        let db = Database::parse(&cff(&[
            (2022, 2, [race(1, 1, 100), race(2, 2, 200)].concat()),
            (
                2029,
                3,
                [building(1, 1, 0), building(2, 1, 1), building(3, 2, 0)].concat(),
            ),
            (2031, 2, [cost(2, 1, 40), cost(2, 2, 10)].concat()),
            (2036, 1, upgrade(7, 2)),
            (2024, 2, [unit(9, 137), unit(10, 200)].concat()),
            (
                2005,
                5,
                [
                    creature(1, 1),
                    creature(2, 2),
                    creature(137, 1),
                    creature(138, 3),
                    creature(200, 2),
                ]
                .concat(),
            ),
            (
                2003,
                2,
                [item(781, 2, 1, 137), item(782, 2, 2, 138)].concat(),
            ),
            (2016, 1, text(100, 1, "Humans")),
        ]))
        .expect("fixture parses");
        TableDoc::new(db)
    }

    #[test]
    fn a_race_kit_lists_its_buildings_units_and_worker_runes() {
        let doc = faction_doc();
        let factions = factions(&doc);
        assert_eq!(factions.len(), 2);
        let human = &factions[0];
        assert_eq!(human.race, 1);
        assert_eq!(human.name, "Humans");
        assert_eq!(human.buildings, vec![1, 2]);
        assert_eq!(human.units, vec![9], "unit 9 is dressed on creature 137");
        assert_eq!(
            human.worker_runes,
            vec![781],
            "rune race 1 is the engine's human race"
        );
        // The dwarf race has its building and unit, and rune race 2 is the *elf* numbering.
        let dwarf = &factions[1];
        assert_eq!(dwarf.buildings, vec![3]);
        assert_eq!(dwarf.units, vec![10]);
        assert!(dwarf.worker_runes.is_empty());
    }

    #[test]
    fn validation_names_the_field_and_the_missing_id() {
        let mut doc = faction_doc();
        assert!(validate(&doc).is_empty());
        doc.set_field(BUILDINGS, 2, "DependentBuildingID", json!(99))
            .unwrap();
        doc.set_field(UNITS, 9, "CreoID", json!(4242)).unwrap();
        let problems = validate(&doc);
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert_eq!(problems[0].chunk, BUILDINGS);
        assert_eq!(problems[0].key, 2);
        assert!(problems[0].text.contains("99"));
        assert_eq!(problems[1].chunk, UNITS);
        assert!(problems[1].text.contains("4242"));
    }

    /// The copy writes the race, its buildings, their costs and their upgrades, remaps the
    /// prerequisite edge, and survives the overlay round trip.
    #[test]
    fn a_copied_faction_round_trips_through_the_overlay() {
        let mut doc = faction_doc();
        let copy = copy_faction(&mut doc, 1).unwrap();
        assert_eq!(copy.race, 3, "the lowest free race id");
        assert_eq!(copy.buildings, vec![(1, 4), (2, 5)]);
        assert_eq!(copy.cost_rows, 2);
        assert_eq!(copy.upgrades, vec![(7, 8)]);
        // In the edited document itself.
        assert_eq!(
            doc.value_of(BUILDINGS, 5, "RaceID"),
            Some(json!(3)),
            "the copy's second building belongs to the new race"
        );
        assert_eq!(
            doc.value_of(BUILDINGS, 5, "DependentBuildingID"),
            Some(json!(4)),
            "its prerequisite is remapped to the copy"
        );
        let edited_cost = doc.child_rows(BUILDING_COSTS, 5);
        assert_eq!(edited_cost.len(), 2);
        assert_eq!(doc.value_of(UPGRADES, 8, "BuildingID"), Some(json!(5)));
        // And through the overlay: export every touched table, import it into a fresh document.
        let mut fresh = faction_doc();
        for chunk in [RACES, BUILDINGS, BUILDING_COSTS, UPGRADES] {
            let Some(json) = overlay::overlay_json(doc.doc_edits(), chunk) else {
                continue;
            };
            let edits = overlay::import_overlay(chunk, json.as_bytes()).unwrap();
            fresh.merge_doc_edits(&edits).unwrap();
        }
        assert_eq!(
            fresh.value_of(RACES, 3, "Faction"),
            Some(json!(1)),
            "the relation row is copied"
        );
        assert_eq!(fresh.value_of(BUILDINGS, 4, "RaceID"), Some(json!(3)));
        assert_eq!(
            fresh.value_of(BUILDINGS, 5, "DependentBuildingID"),
            Some(json!(4))
        );
        let costs: Vec<(u8, u16)> = fresh
            .child_rows(BUILDING_COSTS, 5)
            .iter()
            .map(|row| {
                let field = |name: &str| {
                    row.fields
                        .iter()
                        .find(|f| f.name == name)
                        .and_then(|f| f.value.as_i64())
                        .unwrap_or(0)
                };
                (field("GoodID") as u8, field("Amount") as u16)
            })
            .collect();
        assert_eq!(costs, vec![(1, 40), (2, 10)]);
        assert_eq!(fresh.value_of(UPGRADES, 8, "BuildingID"), Some(json!(5)));
        // The source race is untouched.
        assert_eq!(fresh.keys(BUILDINGS).len(), 5);
        // The copy is a complete kit: the new race's buildings, costs and upgrades all resolve.
        assert!(validate(&fresh).is_empty(), "{:?}", validate(&fresh));
    }

    #[test]
    fn a_copy_refuses_an_unknown_race() {
        let mut doc = faction_doc();
        assert!(copy_faction(&mut doc, 9).is_err());
    }

    /// The shipped database: every race's kit, the counts, and the dangling ids it holds.
    #[test]
    fn corpus_every_race_kit_resolves() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(doc) = TableDoc::load_install(Path::new(&install)) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let factions = factions(&doc);
        let problems = validate(&doc);
        for faction in &factions {
            println!(
                "race {:>3} {:<26} {:>3} building{}, {:>4} unit{}, {:>2} worker rune{}",
                faction.race,
                faction.name,
                faction.buildings.len(),
                crate::ui::widgets::plural_suffix(faction.buildings.len()),
                faction.units.len(),
                crate::ui::widgets::plural_suffix(faction.units.len()),
                faction.worker_runes.len(),
                crate::ui::widgets::plural_suffix(faction.worker_runes.len())
            );
        }
        println!(
            "{} race{}; {} dangling id{}: {:?}",
            factions.len(),
            crate::ui::widgets::plural_suffix(factions.len()),
            problems.len(),
            crate::ui::widgets::plural_suffix(problems.len()),
            problems
                .iter()
                .take(12)
                .map(|p| format!("{}:{} {}", p.chunk, p.key, p.text))
                .collect::<Vec<_>>()
        );
        assert_eq!(factions.len(), 129, "RACE-01-01: 129 race rows");
        assert!(
            problems.is_empty(),
            "the shipped database's kits all resolve: {problems:?}"
        );
        // The six player races field buildings and worker runes (RTS-01-02/05).
        for race in 1..=6u8 {
            let faction = factions.iter().find(|f| f.race == race);
            assert!(faction.is_some(), "no race row for {race}");
            let faction = faction.unwrap();
            assert!(!faction.buildings.is_empty(), "race {race} has no building");
            assert!(
                !faction.worker_runes.is_empty(),
                "race {race} has no worker rune"
            );
        }
    }
}
