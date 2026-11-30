// SPDX-License-Identifier: GPL-3.0-or-later
//! The selected row → the figure the preview draws.
//!
//! # The chain (written down before the code, `docs/spec/FIG-STAT.md` §FIG-STAT-T4)
//!
//! A figure's model is not named by one column; it is dressed:
//!
//! 1. **The row.** `units` chunk 2024 (`UnitID`, `CreoID`); the unit's stats are the
//!    `creature_parameters` row chunk 2005 whose `CreoID` matches (`Race`, `Flags` bit 0 = female,
//!    `Head`, `Scaling` percent).
//! 2. **The slots.** `unit_equipment` chunk 2025: `(UnitID, SlotType → ItemID)`, 16 slots
//!    (`SLOT_HEAD 0`, `SLOT_RIGHT 1`, `SLOT_CHEST 2`, `SLOT_LEFT 3`, `SLOT_LEGS 5`, FIG-STAT-T2).
//! 3. **The meshes.** Each item's figure mesh is the `sql_item.lua` row's `meshmalecold` /
//!    `meshfemalecold` (not a CFF column): `figure_*` is a skinned body part, `equipment_*` a rigid
//!    mesh hung on a bone. `sf_render::Art::dress` applies that rule (art.rs:1179), and
//!    `FigureModel::load` reads the meshes, rigs, clips and textures (figure_model.rs:143).
//! 4. **The animation** is the item's/unit's `animset` idle movie, played looped
//!    (`kDrwPlayLooped`, `object/object_figure_init.lua`).
//!
//! The row is read through the editor's [`TableDoc`], so an overlay edit that changes the worn
//! items, the race or the size shows in the preview without reopening anything.

use crate::dbedit::model::TableDoc;
use sf_game::Figure;
use sf_render::{Art, ClipKind, FigureModel, HeroLook};

/// `units` (64-byte rows, identity `UnitID`).
pub const UNITS: u16 = 2024;
/// `creature_parameters` (47-byte rows, identity `CreoID`).
pub const CREATURES: u16 = 2005;
/// `unit_equipment` (5-byte rows, identity `UnitID`: a row set).
pub const UNIT_EQUIPMENT: u16 = 2025;
/// `items` (22-byte rows, identity `ItemID`).
pub const ITEMS: u16 = 2003;
/// `item_stats` (36-byte rows, identity `ItemID`).
pub const ITEM_STATS: u16 = 2004;
/// `item_ui` (69-byte rows, identity `ItemID`).
pub const ITEM_UI: u16 = 2012;
/// `item_weapon` (identity `ItemID`).
pub const ITEM_WEAPON: u16 = 2015;
/// `buildings` (23-byte rows, identity `BuildingID`).
pub const BUILDINGS: u16 = 2029;
/// `objects` (54-byte rows, identity `ObjectID`).
pub const OBJECTS: u16 = 2050;

/// The equipment slots a figure has (FIG-STAT-T2/T3).
pub const SLOTS: usize = 16;

/// What the preview shows: a dressed unit, an item as the unit that wears it wears it, or a
/// building or map object's static model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Subject {
    /// A `units` row.
    Unit { unit: u16 },
    /// An item row, shown on a unit whose equipment carries it.
    Item { item: u16, unit: u16 },
    /// A `buildings` row, drawn from the building library's meshes.
    Building { building: u16 },
    /// An `objects` row, drawn from the object library's meshes.
    Object { object: u16 },
}

/// What the preview draws for a row: a dressable figure, or a static building/object model.
#[derive(Clone, Debug, PartialEq)]
pub enum Model {
    Figure(Dressing),
    Static(StaticSpec),
}

/// A building's or object's model: what to read from the install's library.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StaticSpec {
    pub subject: Subject,
    /// What the panel calls it.
    pub label: String,
    /// The row's table (2029 or 2050) and id.
    pub chunk: u16,
    pub id: i64,
}

/// A resolved dressing: everything the model needs, read from the document.
#[derive(Clone, Debug, PartialEq)]
pub struct Dressing {
    /// The row the preview was asked for.
    pub subject: Subject,
    /// What to call it in the panel.
    pub label: String,
    /// The unit whose body is drawn (the item's own unit for an item).
    pub unit: u16,
    /// The unit's race (`creature_parameters.Race`), 0 when the row has none.
    pub race: u8,
    /// The 16 equipment slots the unit wears.
    pub slots: [u16; SLOTS],
    /// The record scale as a factor (the `Scaling` percent clamped to [50, 200] / 100,
    /// FIG-STAT-T4 rule 6), 0 when the row has no size (the preview then uses
    /// [`Art::unit_scale`]).
    pub scale: f32,
}

/// Whether a chunk of the database editor shows something the preview can draw.
pub fn previews(chunk: u16) -> bool {
    matches!(
        chunk,
        UNITS | CREATURES | ITEMS | ITEM_STATS | ITEM_UI | ITEM_WEAPON | BUILDINGS | OBJECTS
    )
}

/// Resolve the selected row of `chunk` to what the preview draws: a dressed figure, or a static
/// building/object model.
pub fn resolve_model(doc: &TableDoc, chunk: u16, key: i64) -> Result<Model, String> {
    match chunk {
        BUILDINGS => {
            let building =
                u16::try_from(key).map_err(|_| format!("building {key} is not a building id"))?;
            let label = doc_name(doc, BUILDINGS, key, "building");
            Ok(Model::Static(StaticSpec {
                subject: Subject::Building { building },
                label,
                chunk: BUILDINGS,
                id: key,
            }))
        }
        OBJECTS => {
            let object =
                u16::try_from(key).map_err(|_| format!("object {key} is not an object id"))?;
            let label = doc_name(doc, OBJECTS, key, "object");
            Ok(Model::Static(StaticSpec {
                subject: Subject::Object { object },
                label,
                chunk: OBJECTS,
                id: key,
            }))
        }
        _ => resolve(doc, chunk, key).map(Model::Figure),
    }
}

/// A row's name, with the kind's own fallback.
fn doc_name(doc: &TableDoc, chunk: u16, key: i64, word: &str) -> String {
    let name = doc.display_name(chunk, key);
    if name.is_empty() {
        format!("{word} {key}")
    } else {
        name
    }
}

/// Resolve the selected row of `chunk` (the table the editor shows) to a dressing.
///
/// The Units section's tables are `units` (2024) and `creature_parameters` (2005: the row is a
/// creature, and its first unit is shown); the Equipment tables are items (2003) and the item
/// child rows (2004, 2012, 2015), which are keyed by the item's id as well.
pub fn resolve(doc: &TableDoc, chunk: u16, key: i64) -> Result<Dressing, String> {
    let unit = match chunk {
        UNITS => key,
        CREATURES => unit_of_creature(doc, key),
        ITEMS | ITEM_STATS | ITEM_UI | ITEM_WEAPON => {
            let item = u16::try_from(key).map_err(|_| format!("item {key} is not an item id"))?;
            let unit = unit_wearing(doc, item)
                .ok_or_else(|| format!("no unit wears item {item}: there is nothing to dress"))?;
            let mut dressing = dress_unit(doc, unit)?;
            dressing.subject = Subject::Item {
                item,
                unit: u16::try_from(unit).map_err(|_| format!("unit {unit} is not a unit id"))?,
            };
            dressing.label = format!(
                "{} — worn by {}",
                doc.display_name(ITEMS, i64::from(item)),
                doc.display_name(UNITS, unit)
            );
            return Ok(dressing);
        }
        _ => return Err(format!("table {chunk} has no 3-D preview")),
    };
    dress_unit(doc, unit)
}

/// The dressing of a `units` row.
fn dress_unit(doc: &TableDoc, unit: i64) -> Result<Dressing, String> {
    let unit_id = u16::try_from(unit).map_err(|_| format!("unit {unit} is not a unit id"))?;
    let label = doc.display_name(UNITS, unit);
    let creo = doc.value_of(UNITS, unit, "CreoID").and_then(|v| v.as_i64());
    let race = creo
        .and_then(|creo| doc.value_of(CREATURES, creo, "Race"))
        .and_then(|v| v.as_i64())
        .and_then(|race| u8::try_from(race).ok())
        .unwrap_or(0);
    let scale = creo
        .and_then(|creo| doc.value_of(CREATURES, creo, "Scaling"))
        .and_then(|v| v.as_i64())
        .filter(|percent| *percent != 0)
        .map(|percent| (percent.clamp(50, 200) as f32) / 100.0)
        .unwrap_or(0.0);
    Ok(Dressing {
        subject: Subject::Unit { unit: unit_id },
        label,
        unit: unit_id,
        race,
        slots: worn_slots(doc, unit),
        scale,
    })
}

/// The 16 slots a unit wears, from `unit_equipment` as the document has it (row-set edits
/// included).
fn worn_slots(doc: &TableDoc, unit: i64) -> [u16; SLOTS] {
    let mut slots = [0u16; SLOTS];
    for row in doc.child_rows(UNIT_EQUIPMENT, unit) {
        let Some(slot) = field(&row, "SlotType").and_then(|v| usize::try_from(v).ok()) else {
            continue;
        };
        let Some(item) = field(&row, "ItemID").and_then(|v| u16::try_from(v).ok()) else {
            continue;
        };
        if let Some(at) = slots.get_mut(slot) {
            *at = item;
        }
    }
    slots
}

/// The first unit a creature row belongs to (`units.CreoID`), or the creature id itself.
fn unit_of_creature(doc: &TableDoc, creo: i64) -> i64 {
    doc.keys(UNITS)
        .into_iter()
        .find(|unit| {
            doc.value_of(UNITS, *unit, "CreoID")
                .and_then(|v| v.as_i64())
                == Some(creo)
        })
        .unwrap_or(creo)
}

/// The first unit whose equipment carries `item`, in table order.
fn unit_wearing(doc: &TableDoc, item: u16) -> Option<i64> {
    let mut keys = doc.keys(UNIT_EQUIPMENT);
    // A key an overlay adds has no baseline row, so it is not in `keys` yet.
    for (chunk, key) in doc.row_sets().keys() {
        if *chunk == UNIT_EQUIPMENT && !keys.contains(key) {
            keys.push(*key);
        }
    }
    keys.into_iter().find(|unit| {
        doc.child_rows(UNIT_EQUIPMENT, *unit)
            .iter()
            .any(|row| field(row, "ItemID").and_then(|v| u16::try_from(v).ok()) == Some(item))
    })
}

/// One field of a child row, as a number.
fn field(row: &crate::dbedit::model::ChildRowView, name: &str) -> Option<i64> {
    row.fields
        .iter()
        .find(|f| f.name == name)
        .and_then(|f| f.value.as_i64())
}

/// Load the model a dressing names, or say why there is none.
pub fn load(art: &Art, dressing: &Dressing) -> Result<FigureModel, String> {
    let figure = Figure {
        unit_id: dressing.unit,
        race: dressing.race,
        equipment: dressing.slots,
        ..Figure::default()
    };
    let recipe = art.dress(&figure, HeroLook::default()).ok_or_else(|| {
        format!(
            "unit {} wears no figure mesh (its items' sql_item rows name no body)",
            dressing.unit
        )
    })?;
    let scale = if dressing.scale > 0.0 {
        dressing.scale
    } else {
        art.unit_scale(dressing.unit)
    };
    let model = FigureModel::load(art, &recipe).map_err(|e| e.to_string())?;
    Ok(model.with_scale(scale))
}

/// Whether the model ships an idle movie (the preview's clip).
pub fn has_idle(model: &FigureModel) -> bool {
    model.clip(ClipKind::Idle).is_some()
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::dbedit::model::testutil::cff;
    use serde_json::json;
    use sf_data::Database;
    use std::path::Path;

    fn record(size: usize, writes: &[(usize, &[u8])]) -> Vec<u8> {
        let mut row = vec![0u8; size];
        for (at, bytes) in writes {
            if let Some(dst) = row.get_mut(*at..at + bytes.len()) {
                dst.copy_from_slice(bytes);
            }
        }
        row
    }

    fn be16(value: u16) -> [u8; 2] {
        value.to_le_bytes()
    }

    /// One `unit_equipment` row: `UnitID` @0, `SlotType` @2, `ItemID` @3.
    fn equipment_row(unit: u16, slot: u8, item: u16) -> Vec<u8> {
        record(5, &[(0, &be16(unit)), (2, &[slot]), (3, &be16(item))])
    }

    /// A unit 1 (creo 10) of race 3 and size 75 %, wearing item 200 in slot 1 and item 100 in
    /// slot 2; item 100 lives in the item table.
    fn doc() -> TableDoc {
        // units: UnitID @0, StringID @2, CreoID @4.
        let unit = record(64, &[(0, &be16(1)), (4, &be16(10))]);
        // creature_parameters: CreoID @0, Race @4, Scaling @35.
        let creature = record(47, &[(0, &be16(10)), (4, &[3]), (35, &be16(75))]);
        let equipment = [equipment_row(1, 1, 200), equipment_row(1, 2, 100)].concat();
        let item = record(22, &[(0, &be16(100))]);
        let db = Database::parse(&cff(&[
            (UNITS, 1, unit),
            (CREATURES, 1, creature),
            (UNIT_EQUIPMENT, 1, equipment),
            (ITEMS, 1, item),
        ]))
        .unwrap();
        TableDoc::new(db)
    }

    #[test]
    fn a_unit_row_resolves_to_its_race_slots_and_size() {
        let doc = doc();
        let dressing = resolve(&doc, UNITS, 1).unwrap();
        assert_eq!(dressing.subject, Subject::Unit { unit: 1 });
        assert_eq!(dressing.race, 3);
        assert_eq!(dressing.slots[1], 200);
        assert_eq!(dressing.slots[2], 100);
        assert!((dressing.scale - 0.75).abs() < 1e-6);
    }

    /// An overlay edit that changes an item in a slot is what the preview dresses from.
    #[test]
    fn an_edited_slot_is_what_the_preview_dresses() {
        let mut doc = doc();
        // The rows of unit 1 are edited as a row set: replace slot 1's item with 300.
        let rows = doc.child_rows(UNIT_EQUIPMENT, 1);
        assert_eq!(rows.len(), 2);
        doc.set_child_field(UNIT_EQUIPMENT, 1, 0, "ItemID", json!(300))
            .unwrap();
        let dressing = resolve(&doc, UNITS, 1).unwrap();
        assert_eq!(dressing.slots[1], 300, "the edited item is worn");
        assert_eq!(dressing.slots[2], 100, "the other slot is untouched");
    }

    /// An edit to the creature row's size reaches the dressing.
    #[test]
    fn an_edited_size_reaches_the_dressing() {
        let mut doc = doc();
        doc.set_field(CREATURES, 10, "Scaling", json!(120)).unwrap();
        assert!((resolve(&doc, UNITS, 1).unwrap().scale - 1.2).abs() < 1e-6);
    }

    #[test]
    fn an_item_resolves_to_the_unit_that_wears_it() {
        let dressing = resolve(&doc(), ITEMS, 100).unwrap();
        assert_eq!(dressing.subject, Subject::Item { item: 100, unit: 1 });
        assert_eq!(dressing.unit, 1);
        assert_eq!(dressing.slots[2], 100);
    }

    #[test]
    fn an_item_no_unit_wears_says_so() {
        let error = resolve(&doc(), ITEMS, 999).unwrap_err();
        assert!(error.contains("no unit wears item 999"), "{error}");
    }

    #[test]
    fn a_table_without_a_preview_says_so() {
        assert!(!previews(2002));
        assert!(resolve(&doc(), 2002, 1).is_err());
    }

    /// The real database: five units of five races each resolve to a model with an idle movie.
    /// Corpus-skipped (`SPELLFORCE_INSTALL`).
    #[test]
    fn corpus_five_races_resolve_to_an_animated_model() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(doc) = TableDoc::load_install(Path::new(&install)) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let Ok(art) = Art::open(Path::new(&install), doc.baseline()) else {
            println!("skip: the install's paks do not open");
            return;
        };
        let mut found: Vec<(i64, u8)> = Vec::new();
        for unit in doc.keys(UNITS) {
            if found.len() >= 5 {
                break;
            }
            let Ok(dressing) = resolve(&doc, UNITS, unit) else {
                continue;
            };
            if dressing.race == 0 || found.iter().any(|(_, race)| *race == dressing.race) {
                continue;
            }
            let Ok(model) = load(&art, &dressing) else {
                continue;
            };
            assert!(
                !model.mesh.vertices.is_empty(),
                "unit {unit} (race {}) loaded no vertices",
                dressing.race
            );
            assert!(has_idle(&model), "unit {unit} ships no idle clip");
            // The idle plays: the posed vertices move between two moments of the clip.
            let start =
                model.pose_looped(Some(ClipKind::Idle), 0.0, crate::preview::camera::FACING);
            let later =
                model.pose_looped(Some(ClipKind::Idle), 1.0, crate::preview::camera::FACING);
            assert_eq!(
                start.len(),
                later.len(),
                "unit {unit}: the pose changed size"
            );
            assert!(
                start
                    .iter()
                    .zip(&later)
                    .any(|(a, b)| a.position != b.position),
                "unit {unit}: the idle clip does not move any vertex over a second"
            );
            found.push((unit, dressing.race));
        }
        assert_eq!(
            found.len(),
            5,
            "only {} of five distinct races resolved to a model: {found:?}",
            found.len()
        );
    }
}
