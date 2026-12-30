// SPDX-License-Identifier: GPL-3.0-or-later
//! The Faction editor's whole-kit edits that the pages and the scripted `faction:` steps share:
//! removing a roster unit, replacing a building's or a unit's costs, setting the building a unit
//! requires (2001), and renaming one referenced table row across every language.
//!
//! Every operation is one named History step under the Faction owner and goes through the same
//! [`TableDoc`] the panels edit, so a scripted run and a click cannot disagree.

use super::model::{
    Faction, BUILDINGS, BUILDING_COSTS, CREATURES, CREATURE_SPELLS, ITEMS, RACES,
    RACE_BODY_EXTENSION, TEXT, UNITS, UNIT_BUILDINGS, UNIT_COSTS, UNIT_EQUIPMENT, UNIT_EXTENSION,
    UNIT_LOOT, UNIT_SPELLS,
};
use super::view::as_step;
use crate::dbedit::buildtree;
use crate::dbedit::model::{DocEdits, EditError, FieldEdits, TableDoc};
use crate::spells::data::{SPELLS as SPELL_ROWS, SPELL_LINES};
use serde_json::Value;

/// A u16 field of one row, 0 when it is missing or out of range.
fn u16_field(doc: &TableDoc, chunk: u16, key: i64, field: &str) -> u16 {
    doc.value_of(chunk, key, field)
        .and_then(|value| value.as_i64())
        .and_then(|value| u16::try_from(value).ok())
        .unwrap_or(0)
}

/// Read `GOOD,AMOUNT[,GOOD,AMOUNT...]` into cost pairs: at least one pair, goods 1..=19 that the
/// goods table holds and positive amounts.
pub fn parse_costs(doc: &TableDoc, text: &str) -> Result<Vec<(u8, u16)>, String> {
    let words: Vec<&str> = text.split(',').map(str::trim).collect();
    if words.is_empty() || !words.len().is_multiple_of(2) {
        return Err("costs need GOOD,AMOUNT pairs".to_string());
    }
    let mut out = Vec::new();
    let (pairs, _) = words.as_chunks::<2>();
    for pair in pairs {
        let (Some(good), Some(amount)) = (pair.first(), pair.get(1)) else {
            continue;
        };
        let good: u8 = good
            .parse()
            .map_err(|_| format!("'{good}' is not a good id"))?;
        let amount: u16 = amount
            .parse()
            .map_err(|_| format!("'{amount}' is not an amount"))?;
        if good == 0 || !doc.row_exists(super::model::GOODS, i64::from(good)) {
            return Err(format!("good {good} is not in the goods table"));
        }
        if amount == 0 {
            return Err(format!("good {good} needs a positive amount"));
        }
        out.push((good, amount));
    }
    Ok(out)
}

/// One table row with its identity and every other field at its default, then the named fields.
fn row(doc: &TableDoc, chunk: u16, key: i64, fields: &[(&str, Value)]) -> FieldEdits {
    let identity = doc.identity(chunk).unwrap_or("").to_string();
    let mut out = FieldEdits::new();
    for field in doc.fields(chunk) {
        out.insert(
            field.name.to_string(),
            if field.name == identity {
                Value::from(key)
            } else {
                crate::dbedit::model::default_value(field.kind)
            },
        );
    }
    for (name, value) in fields {
        out.insert((*name).to_string(), value.clone());
    }
    out
}

fn in_race(doc: &TableDoc, race: u8, building: u16) -> Result<(), String> {
    if !doc.row_exists(BUILDINGS, i64::from(building)) {
        return Err(format!("there is no building {building}"));
    }
    let owner = doc
        .value_of(BUILDINGS, i64::from(building), "RaceID")
        .and_then(|v| v.as_i64())
        .and_then(|v| u8::try_from(v).ok());
    if owner != Some(race) {
        return Err(format!(
            "building {building} is not a building of race {race}"
        ));
    }
    Ok(())
}

fn unit_in_race(doc: &TableDoc, race: u8, unit: u16) -> Result<Faction, String> {
    let model = Faction::load(doc, race)?;
    if !model.units.iter().any(|u| u.id == unit) {
        return Err(format!("unit {unit} is not a unit of race {race}"));
    }
    if !doc.row_exists(UNITS, i64::from(unit)) {
        return Err(format!("there is no unit {unit}"));
    }
    Ok(model)
}

/// Remove a unit from a race's roster and tables as one History step: its monument plan item(s),
/// its required buildings (2001), costs, equipment, spells and loot rows, its unit-extension row
/// and its unit row. The creature row stays (a race's creature without a unit row is not in its
/// kit).
pub fn remove_unit(doc: &mut TableDoc, race: u8, unit: u16) -> Result<String, String> {
    let model = unit_in_race(doc, race, unit)?;
    let worker_body = model.worker_runes.iter().any(|r| {
        r.creature != 0 && {
            doc.value_of(UNITS, i64::from(unit), "CreoID")
                .and_then(|v| v.as_i64())
                .is_some_and(|c| u16::try_from(c).ok() == Some(r.creature))
        }
    });
    if worker_body {
        return Err(format!(
            "unit {unit} is the creature of a worker rune of race {race}"
        ));
    }
    let name = model
        .units
        .iter()
        .find(|u| u.id == unit)
        .map_or_else(|| format!("unit {unit}"), |u| u.name.clone());
    let mut keys: Vec<(u16, i64)> = Vec::new();
    for key in doc.keys(ITEMS) {
        let kind = doc
            .value_of(ITEMS, key, "ItemType1")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let plan_race = doc
            .value_of(ITEMS, key, "ItemType2")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        let planned = doc
            .value_of(ITEMS, key, "UnitID")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if matches!(kind, 6 | 8)
            && plan_race == i64::from(model.rune_race)
            && planned == i64::from(unit)
        {
            keys.push((ITEMS, key));
        }
    }
    let key = i64::from(unit);
    for chunk in [
        UNIT_BUILDINGS,
        UNIT_COSTS,
        UNIT_EQUIPMENT,
        UNIT_SPELLS,
        UNIT_LOOT,
        UNIT_EXTENSION,
    ] {
        if doc.row_exists(chunk, key) || !doc.child_rows(chunk, key).is_empty() {
            keys.push((chunk, key));
        }
    }
    keys.push((UNITS, key));
    let step = format!(
        "{}: unit {name} (#{unit}) removed from the roster",
        model.name
    );
    as_step(doc, step.clone(), |doc| doc.remove_rows(&keys));
    Ok(step)
}

/// Replace a building's costs with `costs` (one 2031 row set) as one History step.
pub fn set_building_costs(
    doc: &mut TableDoc,
    race: u8,
    building: u16,
    costs: &[(u8, u16)],
) -> Result<String, String> {
    in_race(doc, race, building)?;
    if costs.is_empty() {
        return Err("a building needs at least one cost".to_string());
    }
    let name = doc.display_name(BUILDINGS, i64::from(building));
    let step = format!(
        "{}: costs {}",
        if name.trim().is_empty() {
            format!("building #{building}")
        } else {
            name.trim().to_string()
        },
        costs
            .iter()
            .map(|(g, a)| format!("{g}:{a}"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let rows: Vec<FieldEdits> = costs
        .iter()
        .map(|(good, amount)| {
            row(
                doc,
                BUILDING_COSTS,
                i64::from(building),
                &[
                    ("GoodID", Value::from(i64::from(*good))),
                    ("Amount", Value::from(i64::from(*amount))),
                ],
            )
        })
        .collect();
    let mut edits = DocEdits::default();
    edits
        .row_sets
        .insert((BUILDING_COSTS, i64::from(building)), rows);
    as_step(doc, step.clone(), |doc| doc.merge_doc_edits(&edits))
        .map_err(|e: EditError| e.to_string())?;
    Ok(step)
}

/// Replace a roster unit's production costs with `costs` (one 2028 row set) as one History step.
pub fn set_unit_costs(
    doc: &mut TableDoc,
    race: u8,
    unit: u16,
    costs: &[(u8, u16)],
) -> Result<String, String> {
    let model = unit_in_race(doc, race, unit)?;
    if costs.is_empty() {
        return Err("a unit needs at least one cost".to_string());
    }
    let name = model
        .units
        .iter()
        .find(|u| u.id == unit)
        .map_or_else(|| format!("unit {unit}"), |u| u.name.clone());
    let step = format!(
        "{name}: costs {}",
        costs
            .iter()
            .map(|(g, a)| format!("{g}:{a}"))
            .collect::<Vec<_>>()
            .join(" ")
    );
    let rows: Vec<FieldEdits> = costs
        .iter()
        .map(|(good, amount)| {
            row(
                doc,
                UNIT_COSTS,
                i64::from(unit),
                &[
                    ("Good", Value::from(i64::from(*good))),
                    ("Count", Value::from(i64::from(*amount))),
                ],
            )
        })
        .collect();
    let mut edits = DocEdits::default();
    edits.row_sets.insert((UNIT_COSTS, i64::from(unit)), rows);
    as_step(doc, step.clone(), |doc| doc.merge_doc_edits(&edits))
        .map_err(|e: EditError| e.to_string())?;
    Ok(step)
}

/// Set the one building a roster unit requires (2001: replacing its rows with `building` at
/// count 1; `0` clears them). One History step.
pub fn set_unit_building(
    doc: &mut TableDoc,
    race: u8,
    unit: u16,
    building: u16,
) -> Result<String, String> {
    let model = unit_in_race(doc, race, unit)?;
    if building != 0 {
        in_race(doc, race, building)?;
    }
    let name = model
        .units
        .iter()
        .find(|u| u.id == unit)
        .map_or_else(|| format!("unit {unit}"), |u| u.name.clone());
    let step = if building == 0 {
        format!("{name}: requires no building")
    } else {
        format!(
            "{name}: requires {}",
            doc.display_name(BUILDINGS, i64::from(building)).trim()
        )
    };
    let rows = if building == 0 {
        Vec::new()
    } else {
        vec![row(
            doc,
            UNIT_BUILDINGS,
            i64::from(unit),
            &[
                ("BuildingID", Value::from(i64::from(building))),
                ("Count", Value::from(1)),
            ],
        )]
    };
    let mut edits = DocEdits::default();
    edits
        .row_sets
        .insert((UNIT_BUILDINGS, i64::from(unit)), rows);
    as_step(doc, step.clone(), |doc| doc.merge_doc_edits(&edits))
        .map_err(|e: EditError| e.to_string())?;
    Ok(step)
}

/// Replace a roster unit's spells (2026) with `spells`, in order, as one History step (the
/// faction-editor gaps: the Roster tab had no spell picker). The game's spell rows (2002) name
/// the ids; a unit's 2026 rows are the spell list its loader reads in row order (DATA-01-22).
pub fn set_unit_spells(
    doc: &mut TableDoc,
    race: u8,
    unit: u16,
    spells: &[u16],
) -> Result<String, String> {
    unit_in_race(doc, race, unit)?;
    let step = spell_list_step(doc, unit, spells);
    let rows: Vec<FieldEdits> = spells
        .iter()
        .map(|spell| {
            row(
                doc,
                UNIT_SPELLS,
                i64::from(unit),
                &[("SpellID", Value::from(i64::from(*spell)))],
            )
        })
        .collect();
    let mut edits = DocEdits::default();
    edits.row_sets.insert((UNIT_SPELLS, i64::from(unit)), rows);
    as_step(doc, step.clone(), |doc| doc.merge_doc_edits(&edits))
        .map_err(|e: EditError| e.to_string())?;
    Ok(step)
}

/// Replace a unit's creature's spells (2067, keyed by its `CreoID`) with `spells`, in order, as
/// one History step. The creature row is what its spell rows name; a unit without a creature
/// row takes none.
pub fn set_creature_spells(
    doc: &mut TableDoc,
    creature: u16,
    spells: &[u16],
) -> Result<String, String> {
    if !doc.row_exists(CREATURES, i64::from(creature)) {
        return Err(format!("there is no creature row {creature}"));
    }
    let step = format!("creature {creature}: spells {}", spells.len());
    let rows: Vec<FieldEdits> = spells
        .iter()
        .map(|spell| {
            row(
                doc,
                CREATURE_SPELLS,
                i64::from(creature),
                &[("SpellID", Value::from(i64::from(*spell)))],
            )
        })
        .collect();
    let mut edits = DocEdits::default();
    edits
        .row_sets
        .insert((CREATURE_SPELLS, i64::from(creature)), rows);
    as_step(doc, step.clone(), |doc| doc.merge_doc_edits(&edits))
        .map_err(|e: EditError| e.to_string())?;
    Ok(step)
}

/// The History sentence of a spell set: the spell lines' names where the game's text has one.
fn spell_list_step(doc: &TableDoc, unit: u16, spells: &[u16]) -> String {
    let names: Vec<String> = spells
        .iter()
        .map(|spell| {
            let line = u16_field(doc, SPELL_ROWS, i64::from(*spell), "SpellLine");
            let text = doc
                .value_of(SPELL_LINES, i64::from(line), "StringID")
                .and_then(|v| v.as_i64());
            let line_name = text
                .map(|text| doc.display_name(TEXT, text).trim().to_string())
                .unwrap_or_default();
            if line_name.is_empty() {
                format!("spell #{spell}")
            } else {
                line_name
            }
        })
        .collect();
    format!("unit {unit}: spells {}", names.join(", "))
}

fn building_name(doc: &TableDoc, building: u16) -> String {
    let name = doc.display_name(BUILDINGS, i64::from(building));
    if name.trim().is_empty() {
        format!("building #{building}")
    } else {
        name.trim().to_string()
    }
}

/// Set a building's prerequisite (`DependentBuildingID`) as one History step.
pub fn set_building_requires(
    doc: &mut TableDoc,
    race: u8,
    building: u16,
    requires: u16,
) -> Result<String, String> {
    in_race(doc, race, building)?;
    if requires != 0 {
        in_race(doc, race, requires)?;
    }
    let step = if requires == 0 {
        format!("{}: no prerequisite", building_name(doc, building))
    } else {
        format!(
            "{}: needs {}",
            building_name(doc, building),
            building_name(doc, requires)
        )
    };
    as_step(doc, step.clone(), |doc| {
        buildtree::set_requires(doc, building, requires)
    })?;
    Ok(step)
}

/// Set a building's hit points (`LifePoints`) as one History step.
pub fn set_building_life(
    doc: &mut TableDoc,
    race: u8,
    building: u16,
    life: u16,
) -> Result<String, String> {
    in_race(doc, race, building)?;
    let step = format!("{}: hit points {life}", building_name(doc, building));
    as_step(doc, step.clone(), |doc| {
        buildtree::set_life(doc, building, life)
    })?;
    Ok(step)
}

/// Set one plan item's icon mesh (2012 `MeshName`) as one History step. Refuses an empty mesh or
/// the game's dummy `ui_oth_*` placeholder (the red-cross quad of unused shipped items).
pub fn set_plan_icon(
    doc: &mut TableDoc,
    race: u8,
    item: u16,
    mesh: &str,
) -> Result<String, String> {
    let model = Faction::load(doc, race)?;
    if !model.plans.iter().any(|plan| plan.item == item) {
        return Err(format!("item {item} is not a plan of race {race}"));
    }
    let mesh = mesh.trim();
    if mesh.is_empty() || mesh.starts_with("ui_oth_") {
        return Err(format!("'{mesh}' is not a real icon mesh"));
    }
    let step = format!("plan #{item}: icon {mesh}");
    as_step(doc, step.clone(), |doc| {
        crate::dbedit::icon::set_icon_mesh(doc, crate::catalog::Kind::Items, i64::from(item), mesh)
    })
    .map_err(|e| e.to_string())?;
    Ok(step)
}

/// Set a race's own worker body items (plain, employed) in chunk 2038 as one History step: a
/// body item is a `sql_item.lua` figure part (`ItemType1` 1, `ItemType2` 11 or 13, the game's
/// `ItemChestFake*` bodies such as 453 Skeleton Normal).
pub fn set_worker_body(
    doc: &mut TableDoc,
    race: u8,
    plain: u16,
    employed: u16,
) -> Result<String, String> {
    if !doc.row_exists(RACES, i64::from(race)) {
        return Err(format!("there is no race {race}"));
    }
    let employed = if employed == 0 { plain } else { employed };
    for (label, item) in [("plain", plain), ("employed", employed)] {
        if !doc.row_exists(ITEMS, i64::from(item)) {
            return Err(format!(
                "{label} worker body item {item} is not in the item table"
            ));
        }
        let kind = doc
            .value_of(ITEMS, i64::from(item), "ItemType1")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if kind != 1 {
            return Err(format!(
                "{label} worker body item {item} is not a figure part (ItemType1 {kind})"
            ));
        }
        let slot = doc
            .value_of(ITEMS, i64::from(item), "ItemType2")
            .and_then(|v| v.as_i64())
            .unwrap_or(0);
        if !matches!(slot, 11 | 13) {
            return Err(format!(
                "{label} worker body item {item} is not a body figure part (ItemType2 {slot}, \
                 not 11 or 13)"
            ));
        }
    }
    let name = |item: u16| -> String {
        let words = doc.display_name(ITEMS, i64::from(item));
        if words.trim().is_empty() {
            format!("#{item}")
        } else {
            format!("#{item} {}", words.trim())
        }
    };
    let step = format!("worker body: {} / {}", name(plain), name(employed));
    as_step(
        doc,
        step.clone(),
        |doc| -> Result<(), crate::dbedit::model::EditError> {
            let key = i64::from(race);
            if doc.row_exists(RACE_BODY_EXTENSION, key) {
                doc.set_field(
                    RACE_BODY_EXTENSION,
                    key,
                    "BodyPlain",
                    i64::from(plain).into(),
                )?;
                return doc.set_field(
                    RACE_BODY_EXTENSION,
                    key,
                    "BodyEmployed",
                    i64::from(employed).into(),
                );
            }
            let mut edits = DocEdits::default();
            let fields = row(
                doc,
                RACE_BODY_EXTENSION,
                key,
                &[
                    ("Race", Value::from(i64::from(race))),
                    ("BodyPlain", Value::from(i64::from(plain))),
                    ("BodyEmployed", Value::from(i64::from(employed))),
                ],
            );
            edits.rows.insert((RACE_BODY_EXTENSION, key), fields);
            doc.merge_doc_edits(&edits)
        },
    )
    .map_err(|e: EditError| e.to_string())?;
    Ok(step)
}

/// Give a building the shipped model row `source` (`script/sql_building.lua`), its 2030
/// footprint (or the footprint of the building whose engine role it plays when `source` has
/// none) and its 2029 rotation centre/angle: the Lua rows and outlines travel in `artifacts`.
pub fn set_building_model(
    doc: &mut TableDoc,
    artifacts: &mut super::artifacts::ScriptArtifacts,
    race: u8,
    building: u16,
    source: u16,
) -> Result<String, String> {
    in_race(doc, race, building)?;
    if !doc.row_exists(BUILDINGS, i64::from(source)) {
        return Err(format!("there is no building model source {source}"));
    }
    let field = |name: &str| -> i64 {
        doc.value_of(BUILDINGS, i64::from(source), name)
            .and_then(|v| v.as_i64())
            .unwrap_or(0)
    };
    let rot_x = field("CenterOfRotationX");
    let rot_y = field("CenterOfRotationY");
    let angle = field("AngleOffset");
    let outlines = artifacts.set_building_model(doc, building, source)?;
    let name = building_name(doc, building);
    let source_name = doc.display_name(BUILDINGS, i64::from(source));
    let step = format!("{name}: model #{} {}", source, source_name.trim());
    as_step(doc, step.clone(), |doc| -> Result<(), EditError> {
        let key = i64::from(building);
        doc.set_field(BUILDINGS, key, "CenterOfRotationX", rot_x.into())?;
        doc.set_field(BUILDINGS, key, "CenterOfRotationY", rot_y.into())?;
        doc.set_field(BUILDINGS, key, "AngleOffset", angle.into())?;
        if outlines > 0 {
            doc.set_field(
                BUILDINGS,
                key,
                "OutlineCount",
                i64::try_from(outlines).unwrap_or(255).into(),
            )?;
        }
        Ok(())
    })
    .map_err(|e: EditError| e.to_string())?;
    Ok(step)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::faction::wizard::{add_unit_from, create_faction, CreateFaction, FactionTemplate};
    use std::path::{Path, PathBuf};

    fn doc() -> Option<TableDoc> {
        let install = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)?;
        TableDoc::load_install(&install).ok()
    }

    #[test]
    fn an_added_unit_can_take_costs_a_required_building_and_be_removed_again() {
        let Some(mut doc) = doc() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let created = create_faction(
            &mut doc,
            CreateFaction::new(FactionTemplate::Copy(1), "Kit Test", None),
        )
        .unwrap();
        let race = created.faction.race;
        let building = created
            .faction
            .headquarters
            .map(|(small, _, _)| u16::from(small))
            .unwrap();
        let added = add_unit_from(&mut doc, race, 609, None).unwrap();
        set_unit_costs(&mut doc, race, added.unit, &[(2, 25), (18, 15)]).unwrap();
        set_unit_building(&mut doc, race, added.unit, building).unwrap();
        let model = Faction::load(&doc, race).unwrap();
        let unit = model.units.iter().find(|u| u.id == added.unit).unwrap();
        assert_eq!(
            unit.costs
                .iter()
                .map(|c| (c.good, c.amount))
                .collect::<Vec<_>>(),
            vec![(2, 25), (18, 15)]
        );
        assert!(unit.requires.contains(&building));
        assert!(model.roster_units().iter().any(|u| u.id == added.unit));
        remove_unit(&mut doc, race, added.unit).unwrap();
        let model = Faction::load(&doc, race).unwrap();
        assert!(!model.units.iter().any(|u| u.id == added.unit));
        assert!(!doc.row_exists(UNITS, i64::from(added.unit)));
    }

    #[test]
    fn an_added_units_spells_are_set_and_read_back() {
        let Some(mut doc) = doc() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let created = create_faction(
            &mut doc,
            CreateFaction::new(FactionTemplate::Copy(1), "Spell Test", None),
        )
        .unwrap();
        let race = created.faction.race;
        let added = add_unit_from(&mut doc, race, 609, None).unwrap();
        let model = Faction::load(&doc, race).unwrap();
        let unit = model.units.iter().find(|u| u.id == added.unit).unwrap();
        let creature = unit.creature;
        // Two game spells (2002 rows of a real line): the unit's 2026 set and its creature's
        // 2067 set are replaced, in order, each in one History step.
        let spells: Vec<u16> = doc
            .keys(SPELL_ROWS)
            .into_iter()
            .filter_map(|key| u16::try_from(key).ok())
            .take(2)
            .collect();
        assert_eq!(spells.len(), 2, "the install has spell rows");
        set_unit_spells(&mut doc, race, added.unit, &spells).unwrap();
        let read: Vec<u16> = doc
            .child_rows(UNIT_SPELLS, i64::from(added.unit))
            .iter()
            .filter_map(|row| {
                row.fields
                    .iter()
                    .find(|f| f.name == "SpellID")
                    .and_then(|f| f.value.as_i64())
            })
            .filter_map(|v| u16::try_from(v).ok())
            .collect();
        assert_eq!(read, spells);
        set_creature_spells(&mut doc, creature, &spells).unwrap();
        let read: Vec<u16> = doc
            .child_rows(CREATURE_SPELLS, i64::from(creature))
            .iter()
            .filter_map(|row| {
                row.fields
                    .iter()
                    .find(|f| f.name == "SpellID")
                    .and_then(|f| f.value.as_i64())
            })
            .filter_map(|v| u16::try_from(v).ok())
            .collect();
        assert_eq!(read, spells);
        // Clearing: an empty set leaves no rows.
        set_unit_spells(&mut doc, race, added.unit, &[]).unwrap();
        assert!(doc
            .child_rows(UNIT_SPELLS, i64::from(added.unit))
            .is_empty());
    }

    #[test]
    fn building_costs_and_requires_replace_cleanly() {
        let Some(mut doc) = doc() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let created = create_faction(
            &mut doc,
            CreateFaction::new(FactionTemplate::Copy(1), "Cost Test", None),
        )
        .unwrap();
        let race = created.faction.race;
        let building = created.faction.buildings[0].id;
        set_building_costs(&mut doc, race, building, &[(2, 40), (18, 20)]).unwrap();
        set_building_requires(&mut doc, race, building, 0).unwrap();
        set_building_life(&mut doc, race, building, 321).unwrap();
        let model = Faction::load(&doc, race).unwrap();
        let b = model.buildings.iter().find(|b| b.id == building).unwrap();
        assert_eq!(
            b.costs
                .iter()
                .map(|c| (c.good, c.amount))
                .collect::<Vec<_>>(),
            vec![(2, 40), (18, 20)]
        );
        assert_eq!(b.requires, 0);
        assert_eq!(
            doc.value_of(BUILDINGS, i64::from(building), "LifePoints")
                .and_then(|v| v.as_i64()),
            Some(321)
        );
        let _ = Path::new(".");
    }
}
