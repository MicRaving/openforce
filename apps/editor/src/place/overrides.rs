// SPDX-License-Identifier: GPL-3.0-or-later
//! Per-instance overrides of a placed unit's stats, stored as an **instance variant**.
//!
//! # Why a variant (EDITOR-PLACE-02, `docs/spec/EDITOR-PLACE.md`)
//!
//! A unit placement (chunk `0xC`, MAP-01-P1, `docs/EDITOR-FORMATS.md` 5) stores the cell, the
//! angle, the unit id, the NPC script id, the clan and one unestablished byte - **no stat**. The
//! engine builds a placed figure from the unit's rows: chunk 2024 (`units`: armour, experience,
//! coins), its creature row 2005 (`creature_parameters`: level, the six attributes, resistances,
//! speeds, size) and the rows keyed by the unit id (2025 equipment, 2026 spells, 2040 loot)
//! (`sf_game::units::UnitCatalog::build_figure`). So the only form a single placed unit's
//! "different stats" can take that the game honours is **another unit row**: the placement names
//! a copy of its type whose overridden fields differ. The copy is written to the project mod's
//! data overlays (`<mod>/data/<chunk>.json`, `docs/MODS.md` 3a), which the game folds into
//! `GameData.cff` at every load (`sf_mod::ModSet::load_database`).
//!
//! A copy:
//!
//! * a new 2024 row (the next free `UnitID`) with every field of the source row - the name text
//!   and the `Description` handle stay the base type's, which is how the editor finds the base
//!   again when the project is reopened ([`base_of`]);
//! * the source's child rows keyed by the unit (the editable unit children of
//!   `dbedit::presets::CHILDREN`) as row sets of the new key - **except the army costs (2028)**:
//!   a 2028 row lists a unit as trainable (EDITOR-CATALOG-03), and a placed instance is not;
//! * a creature row (the next free `CreoID`, with its skills 2006) **only when a creature field
//!   is overridden** - a copy that changes only armour shares the base's creature.
//!
//! Copy-on-write: a variant two placements name (a duplicated unit) is copied again before one of
//! them is changed, so an override never reaches another placement. A variant whose every field
//! is the base's again is dropped and the placement names the base type.
//!
//! Buildings and objects get **no** stat override: a building's footprint is chunk 2030 and an
//! object's model and outline come from `sql_object.lua`/2057, keyed by the type id, and a copy
//! would lose them (2030 and 2057 are variable-length chunks the overlay refuses, `docs/MODS.md`
//! 3a). Their instance fields are the record's own (owner, level, angle).

use serde_json::Value;
use sf_data::fields::Kind;

use crate::dbedit::model::{DocEdits, FieldEdits, TableDoc};

/// Chunk 2024, `units`.
pub const UNITS: u16 = 2024;
/// Chunk 2005, `creature_parameters`.
pub const CREATURES: u16 = 2005;
/// Chunk 2006, `creature_skills` (keyed by `CreoID`, repeating).
pub const CREATURE_SKILLS: u16 = 2006;
/// Chunk 2028, `army_unit_resource`: the training costs that make a unit trainable.
pub const ARMY_COSTS: u16 = 2028;

/// One overridable stat: a numeric, non-identity, non-reference field of a unit's row or of its
/// creature row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StatField {
    pub chunk: u16,
    pub name: &'static str,
    pub kind: Kind,
}

impl StatField {
    /// The human label (`dbedit::display`).
    pub fn label(&self) -> String {
        crate::dbedit::display::name(self.chunk, self.name)
    }
}

/// The stats a placed unit can override, from the table schemas: the creature row's fields
/// first (level, attributes, resistances, speeds, size), then the unit row's (armour, experience,
/// coins). Identity fields, text and handle fields and references (`dbedit::refs`) are left out:
/// they are the type's identity, not a stat.
pub fn stat_fields(doc: &TableDoc) -> Vec<StatField> {
    let mut out = Vec::new();
    for chunk in [CREATURES, UNITS] {
        let identity = sf_mod::identity_field(chunk);
        for field in doc.fields(chunk) {
            if Some(field.name) == identity
                || crate::dbedit::model::int_range(field.kind).is_none()
                || doc.reference(chunk, field.name).is_some()
            {
                continue;
            }
            out.push(StatField {
                chunk,
                name: field.name,
                kind: field.kind,
            });
        }
    }
    out
}

/// The child chunks a unit variant copies: the editable unit children of the Data tab's
/// presets, without the army costs (a placed instance is not trainable).
pub fn unit_children() -> Vec<u16> {
    crate::dbedit::presets::children_of(UNITS)
        .filter(|child| child.editable && child.chunk != ARMY_COSTS)
        .map(|child| child.chunk)
        .collect()
}

fn as_u16(value: Option<Value>) -> Option<u16> {
    value
        .and_then(|v| v.as_i64())
        .and_then(|v| u16::try_from(v).ok())
}

/// The creature row a unit names (`CreoID`).
pub fn creature_of(doc: &TableDoc, unit: u16) -> Option<u16> {
    as_u16(doc.value_of(UNITS, i64::from(unit), "CreoID"))
}

/// Whether a unit id is an added row (no baseline row): a variant or a modder's own new unit.
pub fn is_added(doc: &TableDoc, unit: u16) -> bool {
    doc.row_exists(UNITS, i64::from(unit)) && !doc.has_baseline_row(UNITS, i64::from(unit))
}

/// The base type of an instance variant: the baseline unit row with the same name text and the
/// same `Description` handle (the copy keeps both), the lowest id on a tie. `None` for a baseline
/// unit or an added unit that copies none.
pub fn base_of(doc: &TableDoc, unit: u16) -> Option<u16> {
    if !is_added(doc, unit) {
        return None;
    }
    let key = i64::from(unit);
    let handle = doc.value_of(UNITS, key, "Description")?;
    let name = doc.value_of(UNITS, key, "StringID")?;
    if handle.as_str().is_none_or(|h| h.trim().is_empty()) {
        return None;
    }
    doc.keys(UNITS)
        .into_iter()
        .filter(|k| doc.has_baseline_row(UNITS, *k))
        .filter(|k| {
            doc.value_of(UNITS, *k, "Description").as_ref() == Some(&handle)
                && doc.value_of(UNITS, *k, "StringID").as_ref() == Some(&name)
        })
        .min()
        .and_then(|k| u16::try_from(k).ok())
}

/// A stat's value for a unit (through its creature row for a creature field).
pub fn value(doc: &TableDoc, unit: u16, field: &StatField) -> Option<Value> {
    let key = if field.chunk == CREATURES {
        i64::from(creature_of(doc, unit)?)
    } else {
        i64::from(unit)
    };
    doc.value_of(field.chunk, key, field.name)
}

/// One stat of a placed unit as the left bar shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct StatRow {
    pub field: StatField,
    /// The type's (global) value.
    pub global: Value,
    /// The value this placement gets.
    pub instance: Value,
}

impl StatRow {
    /// Whether this placement's value differs from its type's.
    pub fn overridden(&self) -> bool {
        self.global != self.instance
    }
}

/// Every stat of a placed unit: the base type's value and the instance's.
pub fn stat_rows(doc: &TableDoc, unit: u16) -> Vec<StatRow> {
    let base = base_of(doc, unit).unwrap_or(unit);
    stat_fields(doc)
        .into_iter()
        .filter_map(|field| {
            let global = value(doc, base, &field)?;
            let instance = value(doc, unit, &field).unwrap_or_else(|| global.clone());
            Some(StatRow {
                field,
                global,
                instance,
            })
        })
        .collect()
}

/// Every field of a row as an overlay row (identity included): what a copy starts from.
fn full_row(doc: &TableDoc, chunk: u16, key: i64) -> Option<FieldEdits> {
    let view = doc.view_row(chunk, key)?;
    Some(
        view.into_iter()
            .map(|field| (field.name.to_string(), field.value))
            .collect(),
    )
}

/// The rows a key owns in a repeating chunk, each fully specified but for the identity (the set's
/// new key is every row's key).
fn full_set(doc: &TableDoc, chunk: u16, key: i64) -> Vec<FieldEdits> {
    let identity = sf_mod::identity_field(chunk);
    doc.child_rows(chunk, key)
        .into_iter()
        .map(|row| {
            row.fields
                .into_iter()
                .filter(|field| Some(field.name) != identity)
                .map(|field| (field.name.to_string(), field.value))
                .collect()
        })
        .collect()
}

/// Copy `unit` (with its children; and its creature with its skills when `own_creature`) into
/// new rows, as one undo step of the document. Returns the new unit id.
fn copy_unit(doc: &mut TableDoc, unit: u16, own_creature: bool) -> Result<u16, String> {
    let source = i64::from(unit);
    let mut row = full_row(doc, UNITS, source).ok_or_else(|| format!("unit {unit} has no row"))?;
    let new_unit = doc
        .next_free_key(UNITS)
        .ok_or("the units table has no free id")?;
    row.insert("UnitID".to_string(), Value::from(new_unit));
    let mut edits = DocEdits::default();
    if own_creature {
        let creature =
            creature_of(doc, unit).ok_or_else(|| format!("unit {unit} has no creature"))?;
        let mut creature_row = full_row(doc, CREATURES, i64::from(creature))
            .ok_or_else(|| format!("creature {creature} has no row"))?;
        let new_creature = doc
            .next_free_key(CREATURES)
            .ok_or("the creature table has no free id")?;
        creature_row.insert("CreoID".to_string(), Value::from(new_creature));
        edits.rows.insert((CREATURES, new_creature), creature_row);
        let skills = full_set(doc, CREATURE_SKILLS, i64::from(creature));
        if !skills.is_empty() {
            edits
                .row_sets
                .insert((CREATURE_SKILLS, new_creature), skills);
        }
        row.insert("CreoID".to_string(), Value::from(new_creature));
    }
    edits.rows.insert((UNITS, new_unit), row);
    for chunk in unit_children() {
        let set = full_set(doc, chunk, source);
        if !set.is_empty() {
            edits.row_sets.insert((chunk, new_unit), set);
        }
    }
    doc.merge_doc_edits(&edits).map_err(|e| e.to_string())?;
    let new_unit = u16::try_from(new_unit).map_err(|_| "the new unit id is not a u16")?;
    Ok(new_unit)
}

/// Whether a unit's creature row is its own: an added creature row no other unit names.
fn owns_creature(doc: &TableDoc, unit: u16) -> bool {
    let Some(creature) = creature_of(doc, unit) else {
        return false;
    };
    if doc.has_baseline_row(CREATURES, i64::from(creature)) {
        return false;
    }
    !doc.keys(UNITS)
        .into_iter()
        .any(|k| k != i64::from(unit) && as_u16(doc.value_of(UNITS, k, "CreoID")) == Some(creature))
}

/// Override one stat of a placed unit. `unit` is the id the placement names now; `shared` says
/// whether another placement names it too. Returns the unit id the placement must name from now
/// on (a new variant, or the same one when it was already this placement's own).
pub fn set_override(
    doc: &mut TableDoc,
    unit: u16,
    shared: bool,
    field: &StatField,
    value: Value,
) -> Result<u16, String> {
    let creature_field = field.chunk == CREATURES;
    let own_variant = base_of(doc, unit).is_some() && !shared;
    let target = if own_variant {
        if creature_field && !owns_creature(doc, unit) {
            // The variant shared its base's creature so far: give it its own.
            give_own_creature(doc, unit)?;
        }
        unit
    } else {
        // A base type, or a variant another placement names too: copy it first.
        let keeps_own = base_of(doc, unit).is_some() && owns_creature(doc, unit);
        copy_unit(doc, unit, creature_field || keeps_own)?
    };
    let key = if creature_field {
        i64::from(creature_of(doc, target).ok_or("the variant has no creature")?)
    } else {
        i64::from(target)
    };
    doc.set_field(field.chunk, key, field.name, value)
        .map_err(|e| e.to_string())?;
    Ok(target)
}

/// Copy a variant's (shared) creature into a creature row of its own.
fn give_own_creature(doc: &mut TableDoc, unit: u16) -> Result<(), String> {
    let creature = creature_of(doc, unit).ok_or("the unit has no creature")?;
    let mut row = full_row(doc, CREATURES, i64::from(creature)).ok_or("no creature row")?;
    let new_creature = doc
        .next_free_key(CREATURES)
        .ok_or("the creature table has no free id")?;
    row.insert("CreoID".to_string(), Value::from(new_creature));
    let mut edits = DocEdits::default();
    edits.rows.insert((CREATURES, new_creature), row);
    let skills = full_set(doc, CREATURE_SKILLS, i64::from(creature));
    if !skills.is_empty() {
        edits
            .row_sets
            .insert((CREATURE_SKILLS, new_creature), skills);
    }
    let mut unit_row = FieldEdits::new();
    unit_row.insert("CreoID".to_string(), Value::from(new_creature));
    edits.rows.insert((UNITS, i64::from(unit)), unit_row);
    doc.merge_doc_edits(&edits).map_err(|e| e.to_string())
}

/// What a reset leaves the placement naming.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AfterReset {
    /// The variant still differs from its base: keep naming it.
    Keep(u16),
    /// The variant equals its base now: name the base type (the variant's rows are dropped when
    /// no other placement names them).
    Base(u16),
}

/// Reset one stat of a variant to its base's value.
pub fn reset_field(
    doc: &mut TableDoc,
    unit: u16,
    shared: bool,
    field: &StatField,
) -> Result<AfterReset, String> {
    let Some(base) = base_of(doc, unit) else {
        return Ok(AfterReset::Keep(unit));
    };
    let global = value(doc, base, field).ok_or("the base has no such field")?;
    if value(doc, unit, field).as_ref() != Some(&global) {
        if shared {
            // Never change a variant another placement names: copy, then reset the copy.
            let copy = copy_unit(doc, unit, owns_creature(doc, unit))?;
            return reset_field(doc, copy, false, field);
        }
        let key = if field.chunk == CREATURES {
            i64::from(creature_of(doc, unit).ok_or("the variant has no creature")?)
        } else {
            i64::from(unit)
        };
        doc.set_field(field.chunk, key, field.name, global)
            .map_err(|e| e.to_string())?;
    }
    if stat_rows(doc, unit).iter().any(StatRow::overridden) {
        Ok(AfterReset::Keep(unit))
    } else {
        Ok(AfterReset::Base(base))
    }
}

/// Drop a variant's rows (unit, own creature, children). Call it only when no placement names
/// the variant any more.
pub fn drop_variant(doc: &mut TableDoc, unit: u16) {
    if base_of(doc, unit).is_none() {
        return;
    }
    let own = owns_creature(doc, unit)
        .then(|| creature_of(doc, unit))
        .flatten();
    if let Some(creature) = own {
        doc.reset_row(CREATURES, i64::from(creature));
        doc.reset_row(CREATURE_SKILLS, i64::from(creature));
    }
    for chunk in unit_children() {
        doc.reset_row(chunk, i64::from(unit));
    }
    doc.reset_row(UNITS, i64::from(unit));
}

/// The chunks a variant writes: the overlay files a save must write.
pub fn variant_chunks() -> Vec<u16> {
    let mut out = vec![UNITS, CREATURES, CREATURE_SKILLS];
    out.extend(unit_children());
    out
}

/// Write the overlay files of the variant chunks into the mod folder (`<mod>/data/<chunk>.json`,
/// `dbedit::overlay`'s writer, the form `sf_mod::TextOverlay::parse` reads). A chunk without any
/// edit is left alone. Returns the files written.
pub fn write_variant_overlays(
    doc: &TableDoc,
    mod_dir: &std::path::Path,
) -> Result<Vec<std::path::PathBuf>, String> {
    let edits = doc.doc_edits();
    let mut wanted = DocEdits::default();
    for chunk in variant_chunks() {
        for (key, row) in edits.rows.iter().filter(|((c, _), _)| *c == chunk) {
            wanted.rows.insert(*key, row.clone());
        }
        for (key, rows) in edits.row_sets.iter().filter(|((c, _), _)| *c == chunk) {
            wanted.row_sets.insert(*key, rows.clone());
        }
    }
    // A variant chunk with no edit left (its last copy was dropped) must not keep the stale rows
    // on disk: the document read the file's rows when the map opened (`adopt`), so "no edit" now
    // means none of them is wanted any more.
    for chunk in variant_chunks() {
        let has = wanted.rows.keys().any(|(c, _)| *c == chunk)
            || wanted.row_sets.keys().any(|(c, _)| *c == chunk);
        let path = overlay_path(mod_dir, chunk);
        if !has && crate::staged::is_file(&path) {
            crate::staged::remove(&path)?;
        }
    }
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    crate::dbedit::overlay::write_overlay(&wanted, mod_dir)
}

/// Where a chunk's overlay file lives in a mod folder.
fn overlay_path(mod_dir: &std::path::Path, chunk: u16) -> std::path::PathBuf {
    mod_dir
        .join(sf_mod::OVERLAY_DIR)
        .join(sf_mod::TextOverlay::file_name(chunk))
}

/// The instance variants the document holds (added unit rows that copy a base type).
pub fn variants_in(doc: &TableDoc) -> Vec<u16> {
    doc.doc_edits()
        .rows
        .keys()
        .filter(|(chunk, _)| *chunk == UNITS)
        .filter_map(|(_, key)| u16::try_from(*key).ok())
        .filter(|unit| base_of(doc, *unit).is_some())
        .collect()
}

/// The unit ids every map file under the mod folder places (chunk `0xC`), except `skip` (the map
/// being saved, whose records the caller has in hand). An unreadable map names nothing.
fn units_of_mod_maps(
    mod_dir: &std::path::Path,
    skip: Option<&std::path::Path>,
) -> std::collections::BTreeSet<u16> {
    let mut out = std::collections::BTreeSet::new();
    let mut stack = vec![mod_dir.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            let is_map = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("map"));
            let skipped = skip.is_some_and(|s| same_file(s, &path));
            if !is_map || skipped {
                continue;
            }
            if let Ok(doc) = sf_map::MapDocument::load(&path) {
                out.extend(doc.views.objects.iter().map(|p| p.unit_id()));
            }
        }
    }
    out
}

fn same_file(a: &std::path::Path, b: &std::path::Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(a), Ok(b)) => a == b,
        _ => a == b,
    }
}

/// Read the mod's variant rows into the data document, once per opened map (the instance variants
/// a previous session wrote, for this map and the mod's others). Rows
/// the document already edits are kept as they are. Then the variant -> base aliases are rebuilt.
pub fn adopt(place: &mut super::PlaceState, doc: &mut TableDoc) {
    if !place.variants_adopted {
        place.variants_adopted = true;
        // Every variant row of the mod is read, not only the ones this map names: a save rewrites
        // the chunk files from the document, and the other maps' variants must survive it.
        if let Some(dir) = place.mod_dir().map(std::path::Path::to_path_buf) {
            let mut incoming = DocEdits::default();
            for chunk in variant_chunks() {
                let path = dir
                    .join(sf_mod::OVERLAY_DIR)
                    .join(sf_mod::TextOverlay::file_name(chunk));
                let Some(bytes) = crate::staged::read(&path) else {
                    continue;
                };
                let Ok(edits) = crate::dbedit::overlay::import_overlay(chunk, &bytes) else {
                    continue;
                };
                let have = doc.doc_edits();
                for (key, row) in edits.rows {
                    if !have.rows.contains_key(&key) && !have.row_sets.contains_key(&key) {
                        incoming.rows.insert(key, row);
                    }
                }
                for (key, rows) in edits.row_sets {
                    if !have.rows.contains_key(&key) && !have.row_sets.contains_key(&key) {
                        incoming.row_sets.insert(key, rows);
                    }
                }
            }
            if !incoming.is_empty() {
                if let Err(e) = doc.merge_doc_edits(&incoming) {
                    place.status = Some(format!("the mod's unit variants do not read: {e}"));
                }
            }
        }
    }
    refresh_alias(place, doc);
}

/// Rebuild the variant -> base aliases of the units the map places.
pub fn refresh_alias(place: &mut super::PlaceState, doc: &TableDoc) {
    let ids: std::collections::BTreeSet<u16> =
        place.unit_records().iter().map(|r| r.unit).collect();
    place.art_alias = ids
        .into_iter()
        .filter_map(|unit| base_of(doc, unit).map(|base| (unit, base)))
        .collect();
}

/// The save's part (EDITOR-PLACE-02): garbage-collect every instance variant no placed unit
/// names - not this map's records, not any other map file in the mod folder - then write the
/// overlay files of the variant chunks into the project's mod folder, removing a chunk's file
/// once nothing is left in it. `saved` is the map file just written (its records are `place`'s).
/// Returns how many files were written.
pub fn save(
    place: &mut super::PlaceState,
    doc: Option<&mut TableDoc>,
    saved: Option<&std::path::Path>,
) -> Result<usize, String> {
    let Some(doc) = doc else {
        return if place.variants_dirty {
            Err("the game data is not loaded".to_string())
        } else {
            Ok(0)
        };
    };
    let Some(dir) = place.mod_dir().map(std::path::Path::to_path_buf) else {
        return if place.variants_dirty {
            Err("the project has no mod folder for the unit overrides".to_string())
        } else {
            Ok(0)
        };
    };
    adopt(place, doc);
    let variants = variants_in(doc);
    // Nothing of ours in the document, and nothing changed: the mod's files are left alone.
    if variants.is_empty() && !place.variants_dirty {
        return Ok(0);
    }
    let mut named: std::collections::BTreeSet<u16> =
        place.unit_records().iter().map(|r| r.unit).collect();
    if variants.iter().any(|v| !named.contains(v)) {
        named.extend(units_of_mod_maps(&dir, saved));
    }
    let mut dropped = 0;
    for unit in variants {
        if !named.contains(&unit) {
            drop_variant(doc, unit);
            place.created_variants.remove(&unit);
            dropped += 1;
        }
    }
    if dropped == 0 && !place.variants_dirty {
        return Ok(0);
    }
    let written = write_variant_overlays(doc, &dir)?;
    place.variants_dirty = false;
    Ok(written.len())
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use crate::dbedit::model::testutil::cff;

    /// A 64-byte `units` record.
    pub(crate) fn unit_row(
        id: u16,
        name: u16,
        creature: u16,
        armour: u16,
        handle: &str,
    ) -> Vec<u8> {
        let mut r = vec![0u8; 64];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2..4].copy_from_slice(&name.to_le_bytes());
        r[4..6].copy_from_slice(&creature.to_le_bytes());
        r[6..10].copy_from_slice(&50u32.to_le_bytes());
        r[21..23].copy_from_slice(&armour.to_le_bytes());
        let bytes = handle.as_bytes();
        r[23..23 + bytes.len()].copy_from_slice(bytes);
        r
    }

    /// A 47-byte `creature_parameters` record.
    pub(crate) fn creature_row(id: u16, level: u16, strength: i16) -> Vec<u8> {
        let mut r = vec![0u8; 47];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2..4].copy_from_slice(&level.to_le_bytes());
        r[4] = 2;
        r[15..17].copy_from_slice(&strength.to_le_bytes());
        r[35..37].copy_from_slice(&100u16.to_le_bytes());
        r
    }

    /// A 5-byte `unit_equipment` record.
    fn equipment(unit: u16, slot: u8, item: u16) -> Vec<u8> {
        let mut r = vec![0u8; 5];
        r[0..2].copy_from_slice(&unit.to_le_bytes());
        r[2] = slot;
        r[3..5].copy_from_slice(&item.to_le_bytes());
        r
    }

    /// Two units (10 and 11) on creatures 7 and 8; unit 10 wears item 500 in slot 1.
    pub(crate) fn doc() -> TableDoc {
        let db = sf_data::Database::parse(&cff(&[
            (
                CREATURES,
                1,
                [creature_row(7, 5, 20), creature_row(8, 9, 30)].concat(),
            ),
            (
                UNITS,
                1,
                [
                    unit_row(10, 900, 7, 3, "orc_warrior"),
                    unit_row(11, 901, 8, 4, "orc_shaman"),
                ]
                .concat(),
            ),
            (2025, 1, equipment(10, 1, 500)),
        ]))
        .expect("fixture parses");
        TableDoc::new(db)
    }

    fn field(doc: &TableDoc, chunk: u16, name: &str) -> StatField {
        stat_fields(doc)
            .into_iter()
            .find(|f| f.chunk == chunk && f.name == name)
            .unwrap_or_else(|| panic!("{name} is a stat"))
    }

    /// The owner's round trip (corpus-skipped): place a unit on a real map, override its level and
    /// its armour, save the map and the mod's data files, then load both the way the game does -
    /// `sf_mod::ModSet` over the scratch mount root the editor's Play writes, the map through
    /// `MapDocument::load`, the figures through `World::populate_from_map` - and the placed figure
    /// has the overridden values while every other figure of its type keeps the type's.
    #[test]
    fn corpus_an_override_survives_save_and_the_games_load() {
        let (Ok(install), Some(corpus)) = (
            std::env::var("SPELLFORCE_INSTALL"),
            std::env::var_os("SPELLFORCE_CORPUS"),
        ) else {
            eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
            return;
        };
        let install = std::path::PathBuf::from(install);
        let source = std::path::PathBuf::from(corpus)
            .join("map")
            .join("lan")
            .join("Ashvale.map");
        if !source.is_file() {
            eprintln!("skipped: Ashvale absent");
            return;
        }
        let work = std::env::temp_dir().join("openforce-place-override-roundtrip");
        let _ = std::fs::remove_dir_all(&work);
        let mod_dir = work.join("roundtrip");
        std::fs::create_dir_all(&mod_dir).unwrap();
        let map_path = work.join("Ashvale.map");
        std::fs::copy(&source, &map_path).unwrap();
        let mut map = crate::terrain::map::OpenMap::open(&map_path).unwrap();
        let mut place = super::super::PlaceState::new();
        place.set_install(Some(&install), Some(&mod_dir));
        place.load(&map);
        let mut doc = TableDoc::load_install(&install).unwrap();
        overrides_adopt_noop(&mut place, &mut doc);

        // A type the map already places (so it has a figure), put on an open cell.
        let unit = place.unit_records().first().map(|r| r.unit).expect("units");
        let grid = crate::terrain::passability::PassabilityGrid::analyse(map.document(), None)
            .expect("judged");
        let side = map.side();
        let cell = (2..side - 2)
            .flat_map(|y| (2..side - 2).map(move |x| (x, y)))
            .find(|(x, y)| {
                grid.reason(*x, *y).is_open()
                    && !place.unit_records().iter().any(|r| (r.x, r.y) == (*x, *y))
            })
            .expect("an open cell");
        let pick = super::super::Pick::new(super::super::Family::Unit, unit, "unit");
        assert!(
            place.place_pick(&mut map, &pick, cell),
            "{:?}",
            place.status
        );
        let index = place.unit_records().len() - 1;

        let level = stat_fields(&doc)
            .into_iter()
            .find(|f| f.chunk == CREATURES && f.name == "Level")
            .unwrap();
        let armour = stat_fields(&doc)
            .into_iter()
            .find(|f| f.chunk == UNITS && f.name == "ACBase")
            .unwrap();
        let shared = place.units_naming(unit) > 1;
        let variant = set_override(&mut doc, unit, shared, &level, Value::from(37)).unwrap();
        let variant = set_override(&mut doc, variant, false, &armour, Value::from(55)).unwrap();
        assert!(place.set_unit_type(&mut map, index, variant));
        place.created_variants.insert(variant);
        place.variants_dirty = true;

        let saved = work.join("Ashvale-saved.map");
        map.save_to(&saved).unwrap();
        place.mark_saved();
        let written = save(&mut place, Some(&mut doc), Some(&saved)).unwrap();
        assert!(written > 0, "the overlay files are written");

        // The game's side.
        let root = crate::terrain::play::Play::mount_root_for(&mod_dir).unwrap();
        let mods = sf_mod::ModSet::resolve(&root);
        assert!(!mods.is_empty(), "{:?}", mods.notes());
        let cff = ["shard0/data/GameData.cff", "data/GameData.cff"]
            .iter()
            .map(|p| install.join(p))
            .find(|p| p.is_file())
            .unwrap();
        let database = mods.load_database(&cff).unwrap();
        let catalog = sf_game::units::UnitCatalog::from_database(&database);
        let reloaded = sf_map::MapDocument::load(&saved).unwrap();
        let grid = sf_game::MapGrid::from_map(&reloaded).unwrap();
        let mut world = sf_game::World::new(grid, sf_game::job::JobTable::default());
        world.populate_from_map(&reloaded, &catalog);
        let ours = world
            .figures()
            .find(|(_, f)| !f.is_free() && (f.cell.x, f.cell.y) == cell)
            .map(|(_, f)| f.clone())
            .expect("the placed unit is a figure of the loaded map");
        assert_eq!(ours.unit_id, variant);
        assert_eq!(ours.level, 37);
        // The row's 55, times the level's share for the six races (FIG-JOB-47).
        let share = match ours.race {
            0..=6 => catalog.level_row(37).armor_factor,
            _ => 100,
        };
        assert!(share > 0, "level 37 has a row");
        assert_eq!(ours.stats.armor.base, 55 * share / 100);
        // The type itself is untouched: its other figures keep the type's values.
        let typed = catalog
            .build_figure(unit, sf_game::Cell::new(1, 1), 0, 0)
            .expect("the type builds");
        assert_ne!((typed.level, typed.stats.armor.base), (37, 55));
        // Reopening the project finds the variant's base again (the alias the viewport draws).
        let reopened = crate::terrain::map::OpenMap::open(&saved).unwrap();
        let mut again = super::super::PlaceState::new();
        again.set_install(Some(&install), Some(&mod_dir));
        again.load(&reopened);
        let mut fresh = TableDoc::load_install(&install).unwrap();
        adopt(&mut again, &mut fresh);
        assert_eq!(again.display_unit(variant), unit);
        let _ = std::fs::remove_dir_all(&work);
    }

    /// `adopt` on a fresh map with no variants does nothing but build the (empty) aliases.
    fn overrides_adopt_noop(place: &mut super::super::PlaceState, doc: &mut TableDoc) {
        adopt(place, doc);
        assert!(place.art_alias.is_empty());
    }

    #[test]
    fn the_stats_are_the_numeric_fields_without_identity_or_references() {
        let doc = doc();
        let fields = stat_fields(&doc);
        let names: Vec<&str> = fields.iter().map(|f| f.name).collect();
        assert!(names.contains(&"Level") && names.contains(&"Strength"));
        assert!(names.contains(&"ACBase") && names.contains(&"XP"));
        assert!(!names.contains(&"UnitID"), "identity");
        assert!(!names.contains(&"CreoID"), "identity and reference");
        assert!(!names.contains(&"Description"), "a handle is no stat");
        assert!(!names.contains(&"StringID"), "the name text is a reference");
        // The creature's fields come first.
        assert_eq!(fields.first().map(|f| f.chunk), Some(CREATURES));
    }

    #[test]
    fn a_unit_field_override_copies_the_unit_and_shares_the_creature() {
        let mut doc = doc();
        let armour = field(&doc, UNITS, "ACBase");
        let variant = set_override(&mut doc, 10, false, &armour, Value::from(9)).unwrap();
        assert_ne!(variant, 10);
        assert_eq!(base_of(&doc, variant), Some(10));
        assert_eq!(value(&doc, variant, &armour), Some(Value::from(9)));
        assert_eq!(
            value(&doc, 10, &armour),
            Some(Value::from(3)),
            "the type is untouched"
        );
        assert_eq!(
            creature_of(&doc, variant),
            Some(7),
            "no creature field changed"
        );
        // The equipment travels with the copy, keyed by the new id.
        let worn = doc.child_rows(2025, i64::from(variant));
        assert_eq!(worn.len(), 1);
        let rows = stat_rows(&doc, variant);
        let changed: Vec<&str> = rows
            .iter()
            .filter(|r| r.overridden())
            .map(|r| r.field.name)
            .collect();
        assert_eq!(changed, vec!["ACBase"]);
    }

    #[test]
    fn a_creature_field_override_gives_the_variant_its_own_creature() {
        let mut doc = doc();
        let strength = field(&doc, CREATURES, "Strength");
        let variant = set_override(&mut doc, 10, false, &strength, Value::from(77)).unwrap();
        let creature = creature_of(&doc, variant).unwrap();
        assert_ne!(creature, 7);
        assert_eq!(value(&doc, variant, &strength), Some(Value::from(77)));
        assert_eq!(value(&doc, 10, &strength), Some(Value::from(20)));
        // A second override of the same variant changes it in place.
        let level = field(&doc, CREATURES, "Level");
        let again = set_override(&mut doc, variant, false, &level, Value::from(12)).unwrap();
        assert_eq!(again, variant);
        assert_eq!(creature_of(&doc, again), Some(creature));
    }

    #[test]
    fn a_shared_variant_is_copied_before_it_changes() {
        let mut doc = doc();
        let armour = field(&doc, UNITS, "ACBase");
        let first = set_override(&mut doc, 10, false, &armour, Value::from(9)).unwrap();
        // A duplicate names `first` too: changing one copies it.
        let second = set_override(&mut doc, first, true, &armour, Value::from(11)).unwrap();
        assert_ne!(first, second);
        assert_eq!(value(&doc, first, &armour), Some(Value::from(9)));
        assert_eq!(value(&doc, second, &armour), Some(Value::from(11)));
        assert_eq!(base_of(&doc, second), Some(10));
    }

    /// The save garbage-collects: a copy no placed unit names leaves the mod's data, and a chunk
    /// file with nothing left in it is removed - unless another map of the mod still names it.
    #[test]
    fn a_save_drops_the_copies_no_unit_names_and_their_stale_files() {
        let work =
            std::env::temp_dir().join(format!("openforce-variant-gc-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&work);
        let mod_dir = work.join("gcmod");
        std::fs::create_dir_all(&mod_dir).unwrap();
        let path = work.join("gc.map");
        std::fs::write(&path, super::super::model::tests_support::sample_map()).unwrap();
        let mut map = crate::terrain::map::OpenMap::open(&path).unwrap();
        let mut place = super::super::PlaceState::new();
        place.set_install(None, Some(&mod_dir));
        place.load(&map);
        let mut doc = doc();
        let pick = super::super::Pick::new(super::super::Family::Unit, 10, "orc");
        assert!(place.place_pick(&mut map, &pick, (2, 2)));
        let level = field(&doc, CREATURES, "Level");
        let variant = set_override(&mut doc, 10, false, &level, Value::from(20)).unwrap();
        assert!(place.set_unit_type(&mut map, 0, variant));
        place.variants_dirty = true;
        let units_file = mod_dir.join("data").join("2024.json");
        assert!(save(&mut place, Some(&mut doc), None).unwrap() > 0);
        assert!(units_file.is_file());

        // Another map of the mod names the copy: it survives this map's letting go of it.
        let other = mod_dir.join("maps").join("other.map");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        map.save_to(&other).unwrap();
        assert!(place.set_unit_type(&mut map, 0, 10));
        save(&mut place, Some(&mut doc), None).unwrap();
        assert!(
            doc.row_exists(UNITS, i64::from(variant)),
            "the other map names it"
        );

        // Once no map names it, the save removes the copy and the stale file.
        std::fs::remove_file(&other).unwrap();
        save(&mut place, Some(&mut doc), None).unwrap();
        assert!(!doc.row_exists(UNITS, i64::from(variant)));
        assert!(
            !units_file.is_file(),
            "no stale copy is left in the mod's data"
        );
        assert!(!mod_dir.join("data").join("2005.json").is_file());
        let _ = std::fs::remove_dir_all(&work);
    }

    #[test]
    fn resetting_the_last_override_goes_back_to_the_base_and_drops_the_rows() {
        let mut doc = doc();
        let armour = field(&doc, UNITS, "ACBase");
        let strength = field(&doc, CREATURES, "Strength");
        let variant = set_override(&mut doc, 10, false, &armour, Value::from(9)).unwrap();
        let variant = set_override(&mut doc, variant, false, &strength, Value::from(1)).unwrap();
        assert_eq!(
            reset_field(&mut doc, variant, false, &armour).unwrap(),
            AfterReset::Keep(variant)
        );
        assert_eq!(
            reset_field(&mut doc, variant, false, &strength).unwrap(),
            AfterReset::Base(10)
        );
        drop_variant(&mut doc, variant);
        assert!(!doc.row_exists(UNITS, i64::from(variant)));
        assert!(doc.doc_edits().is_empty(), "{:?}", doc.doc_edits());
    }

    #[test]
    fn the_variant_overlays_read_back_through_the_games_merge() {
        let mut doc = doc();
        let level = field(&doc, CREATURES, "Level");
        let variant = set_override(&mut doc, 10, false, &level, Value::from(14)).unwrap();
        let dir = std::env::temp_dir().join("openforce-place-variant-overlay");
        let _ = std::fs::remove_dir_all(&dir);
        let written = write_variant_overlays(&doc, &dir).unwrap();
        assert!(!written.is_empty());
        let mut overlays = Vec::new();
        for path in &written {
            let chunk: u16 = path
                .file_stem()
                .and_then(|s| s.to_str())
                .and_then(|s| s.parse().ok())
                .unwrap();
            let bytes = std::fs::read(path).unwrap();
            overlays.push(sf_mod::TextOverlay::parse(chunk, &bytes).unwrap());
        }
        let base = doc.baseline().clone();
        let mods = [sf_mod::ModOverlay {
            mod_id: "test".to_string(),
            overlays,
        }];
        let merged = sf_mod::merge_text_overlays(base, &mods).unwrap().database;
        let catalog = sf_game::units::UnitCatalog::from_database(&merged);
        let figure = catalog
            .build_figure(variant, sf_game::Cell::new(3, 3), 0, 0)
            .expect("the variant builds a figure");
        assert_eq!(figure.level, 14);
        let base_figure = catalog
            .build_figure(10, sf_game::Cell::new(3, 3), 0, 0)
            .unwrap();
        assert_eq!(base_figure.level, 5);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
