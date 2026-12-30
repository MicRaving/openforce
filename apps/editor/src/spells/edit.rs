// SPDX-License-Identifier: GPL-3.0-or-later
//! Reading and writing the editable fields of one spell row through the database document.
//!
//! Every write goes through `dbedit::TableDoc::set_field`, so a spell edit is the same kind of
//! edit as a unit's or an item's: a value in the overlay (`<mod>/data/2002.json`, MODS §3a),
//! validated against the field's kind, undoable, and written by the existing overlay writer.
//!
//! `Params` is `Raw(40)` in the field map (ten handler parameters; SPELL-01-01 keeps the span
//! opaque because each handler reads its own). The editor edits the ten `u32`s individually and
//! writes the field back as the 40-byte hexadecimal form the overlay carries, so the export is
//! exactly what a hand-written overlay would say.
//!
//! # One edit, one History step
//!
//! Each write names its commit through [`TableDoc::as_step`] with [`Owner::Spells`], so the
//! project History gets one readable step per edit ("Pain: mana 15 -> 17") and Ctrl+Z routes it
//! to this document's own stack (UX-16). A write that changes nothing commits nothing and notes
//! nothing.

use serde_json::{json, Value};

use super::data::{LineMeta, SPELLS, SPELL_LINES};
use crate::dbedit::model::TableDoc;
use crate::ui::history::{Owner, Step};

/// The effective `u16` of a field of a spell row.
pub fn value_u16(doc: &TableDoc, spell: u16, field: &str) -> Option<u16> {
    doc.value_of(SPELLS, i64::from(spell), field)?
        .as_u64()
        .and_then(|v| u16::try_from(v).ok())
}

/// The effective `u32` of a field of a spell row.
pub fn value_u32(doc: &TableDoc, spell: u16, field: &str) -> Option<u32> {
    doc.value_of(SPELLS, i64::from(spell), field)?
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
}

/// The effective `u8` of a field of a spell row.
pub fn value_u8(doc: &TableDoc, spell: u16, field: &str) -> Option<u8> {
    doc.value_of(SPELLS, i64::from(spell), field)?
        .as_u64()
        .and_then(|v| u8::try_from(v).ok())
}

/// The row's name for a History step: its spell line's name, else `spell <id>`.
fn row_name(doc: &TableDoc, spell: u16) -> String {
    let name = doc.display_name(SPELLS, i64::from(spell));
    if name.trim().is_empty() {
        format!("spell {spell}")
    } else {
        name
    }
}

/// A value as a person reads it in a History sentence.
fn value_words(value: &Value) -> String {
    match value {
        Value::String(text) => format!("\"{text}\""),
        other => other.to_string(),
    }
}

/// The plain word for a level stat (`SPELL-01-01`); an unlisted field keeps its column name.
fn field_words(field: &str) -> &str {
    match field {
        "ManaUsage" => "mana",
        "CastTime" => "cast time",
        "RecastTime" => "recast time",
        "RangeMin" => "range from",
        "RangeMax" => "range to",
        "Faction" => "target relation",
        "TargetType" => "target kind",
        "EffectPower" => "effect power",
        "EffectRange" => "effect range",
        other => other,
    }
}

/// Write one field with a step name of the caller's own.
fn write_named(
    doc: &mut TableDoc,
    spell: u16,
    field: &str,
    value: Value,
    name: String,
) -> Result<(), String> {
    let step = Step::new(Owner::Spells, name);
    doc.as_step(step, |doc| write_now(doc, spell, field, value))
}

/// The write itself, away from the step's name.
fn write_now(doc: &mut TableDoc, spell: u16, field: &str, value: Value) -> Result<(), String> {
    doc.set_field(SPELLS, i64::from(spell), field, value)
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Write one field and name the step from the values it changed.
fn write(doc: &mut TableDoc, spell: u16, field: &str, value: Value) -> Result<(), String> {
    let before = doc
        .value_of(SPELLS, i64::from(spell), field)
        .map(|value| value_words(&value))
        .unwrap_or_else(|| "-".to_string());
    let after = value_words(&value);
    let name = format!(
        "{}: {} {before} -> {after}",
        row_name(doc, spell),
        field_words(field)
    );
    write_named(doc, spell, field, value, name)
}

/// Set a `u16` field of a spell row.
pub fn set_u16(doc: &mut TableDoc, spell: u16, field: &str, value: u16) -> Result<(), String> {
    write(doc, spell, field, json!(value))
}

/// Set a `u32` field of a spell row (cast and recast times are milliseconds).
pub fn set_u32(doc: &mut TableDoc, spell: u16, field: &str, value: u32) -> Result<(), String> {
    write(doc, spell, field, json!(value))
}

/// Set a `u8` field of a spell row (`Faction` is `CastType1`, `TargetType` is `CastType2`).
pub fn set_u8(doc: &mut TableDoc, spell: u16, field: &str, value: u8) -> Result<(), String> {
    write(doc, spell, field, json!(value))
}

/// Set a numeric field from a script step or a test: the value is validated by the field's own
/// kind, so `set_number(doc, 14, "ManaUsage", 17)` and a `u16` write are the same edit.
pub fn set_number(doc: &mut TableDoc, spell: u16, field: &str, value: u64) -> Result<(), String> {
    write(doc, spell, field, json!(value))
}

/// The effective ten handler parameters of a spell row.
pub fn params(doc: &TableDoc, spell: u16) -> [u32; 10] {
    let mut out = [0u32; 10];
    let Some(text) = doc
        .value_of(SPELLS, i64::from(spell), "Params")
        .and_then(|value| value.as_str().map(str::to_owned))
    else {
        return out;
    };
    let bytes = hex_bytes(&text);
    for (index, slot) in out.iter_mut().enumerate() {
        let Some(part) = bytes.get(index * 4..index * 4 + 4) else {
            break;
        };
        let Ok(word) = <[u8; 4]>::try_from(part) else {
            break;
        };
        *slot = u32::from_le_bytes(word);
    }
    out
}

/// The 40-byte hexadecimal form the overlay writes for `Params`.
pub fn params_hex(values: &[u32; 10]) -> String {
    let mut bytes = [0u8; 40];
    for (index, value) in values.iter().enumerate() {
        let word = value.to_le_bytes();
        for (offset, byte) in word.iter().enumerate() {
            if let Some(slot) = bytes.get_mut(index * 4 + offset) {
                *slot = *byte;
            }
        }
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn hex_bytes(text: &str) -> Vec<u8> {
    let source = text.as_bytes();
    let (pairs, _) = source.as_chunks::<2>();
    let mut out = Vec::with_capacity(pairs.len());
    for pair in pairs {
        let hi = pair.first().and_then(|b| char::from(*b).to_digit(16));
        let lo = pair.get(1).and_then(|b| char::from(*b).to_digit(16));
        if let (Some(hi), Some(lo)) = (hi, lo) {
            out.push((hi * 16 + lo) as u8);
        }
    }
    out
}

/// Set one handler parameter of a spell row; the other nine keep their effective values.
pub fn set_param(doc: &mut TableDoc, spell: u16, index: usize, value: u32) -> Result<(), String> {
    if index >= 10 {
        return Err(format!("Params[{index}] does not exist (ten parameters)"));
    }
    let mut values = params(doc, spell);
    let before = values.get(index).copied().unwrap_or_default();
    match values.get_mut(index) {
        Some(slot) => *slot = value,
        None => return Err(format!("Params[{index}] does not exist")),
    }
    let name = format!(
        "{}: parameter {index} {before} -> {value}",
        row_name(doc, spell)
    );
    write_named(doc, spell, "Params", json!(params_hex(&values)), name)
}

/// Drop every edit of one spell row.
pub fn reset(doc: &mut TableDoc, spell: u16) {
    let name = format!("{}: reset level", row_name(doc, spell));
    let step = Step::new(Owner::Spells, name);
    doc.as_step(step, |doc| doc.reset_row(SPELLS, i64::from(spell)));
}

/// Drop every edit of every row of one line, in one commit and one History step.
pub fn reset_line(doc: &mut TableDoc, spells: &[u16]) {
    let name = match spells.first() {
        Some(first) => format!("{}: reset line", row_name(doc, *first)),
        None => "reset line".to_string(),
    };
    let keys: Vec<i64> = spells.iter().map(|spell| i64::from(*spell)).collect();
    let step = Step::new(Owner::Spells, name);
    doc.as_step(step, |doc| {
        doc.reset_rows(SPELLS, &keys);
    });
}

/// Duplicate the spell line `line_id` (EDAUD-18): the line row to a free id (with a name text
/// of its own, the copy suffix), and each of the line's spell rows to a free id pointed at the
/// new line — one undo step per row, the same edits the Save writes. `book` takes the copy's
/// meta and rows, so the list and the level grid show it at once. Returns the new line id.
pub fn duplicate_line(
    doc: &mut TableDoc,
    book: &mut super::data::SpellBook,
    line_id: u16,
) -> Result<u16, String> {
    let new_line = doc
        .duplicate_row(SPELL_LINES, i64::from(line_id))
        .map_err(|e| format!("cannot duplicate the line: {e}"))?;
    let new_line =
        u16::try_from(new_line).map_err(|_| "the new line id is not a u16".to_string())?;
    let levels: Vec<u16> = book
        .line(line_id)
        .map(|line| line.levels.clone())
        .unwrap_or_default();
    let mut new_levels = Vec::with_capacity(levels.len());
    for spell in levels {
        let new_spell = doc
            .duplicate_row(SPELLS, i64::from(spell))
            .map_err(|e| format!("cannot duplicate the line's spell row: {e}"))?;
        let new_spell =
            u16::try_from(new_spell).map_err(|_| "the new spell id is not a u16".to_string())?;
        set_u16(doc, new_spell, "SpellLine", new_line)?;
        // The book's row for the copy: the original's (the doc's row is the same fields plus
        // the new ids), so the level grid reads it at once.
        if let Some(mut row) = book.row(spell).cloned() {
            row.id = new_spell;
            row.line = new_line;
            book.insert_row(row);
        }
        new_levels.push(new_spell);
    }
    let meta = line_meta_from(doc, new_line, new_levels);
    book.insert_line(meta);
    Ok(new_line)
}

/// The line's meta as the document's row carries it (a duplicated line has no baseline record,
/// so every field reads through the doc's edits).
pub(crate) fn line_meta_from(doc: &TableDoc, line: u16, levels: Vec<u16>) -> LineMeta {
    let byte = |field: &str| {
        doc.value_of(SPELL_LINES, i64::from(line), field)
            .and_then(|v| v.as_u64())
            .and_then(|v| u8::try_from(v).ok())
            .unwrap_or(0)
    };
    LineMeta {
        id: line,
        text_id: doc
            .value_of(SPELL_LINES, i64::from(line), "StringID")
            .and_then(|v| v.as_u64())
            .and_then(|v| u16::try_from(v).ok())
            .unwrap_or(0),
        school: byte("MagicBase"),
        min_level: byte("MinLevel"),
        max_level: byte("MaxLevel"),
        availability: byte("Availability"),
        flags: byte("Flags"),
        handle: doc
            .value_of(SPELL_LINES, i64::from(line), "MeshName")
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default(),
        levels,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dbedit::model::TableDoc;
    use crate::spells::data::SpellBook;
    use sf_mod::{ModOverlay, TextOverlay};
    use std::path::Path;

    /// The byte span a field occupies in a 76-byte spell record (SPELL-01-01).
    fn span(field: &str) -> (usize, usize) {
        match field {
            "ManaUsage" => (16, 2),
            "CastTime" => (18, 4),
            "RecastTime" => (22, 4),
            "RangeMin" => (26, 2),
            "RangeMax" => (28, 2),
            "Faction" => (30, 1),
            "TargetType" => (31, 1),
            "Params" => (32, 40),
            "EffectPower" => (72, 2),
            "EffectRange" => (74, 2),
            other => panic!("no span for {other}"),
        }
    }

    /// Apply the document's edits through the text overlay and return the merged database.
    fn merged(doc: &TableDoc) -> sf_data::Database {
        let edits = doc.doc_edits();
        let json = crate::dbedit::overlay::overlay_json(edits, SPELLS).expect("an edit");
        let overlay = TextOverlay::parse(SPELLS, json.as_bytes()).expect("the writer's overlay");
        sf_mod::merge_text_overlays(
            doc.baseline().clone(),
            &[ModOverlay {
                mod_id: "spells-test".to_string(),
                overlays: vec![overlay],
            }],
        )
        .map_err(|e| e.to_string())
        .expect("the merge accepts the overlay")
        .database
    }

    /// Only the named field's bytes of the named row change; every other row and table stays
    /// byte for byte.
    fn assert_only_span_changed(
        doc: &TableDoc,
        merged: &sf_data::Database,
        spell: u16,
        field: &str,
    ) {
        let (start, len) = span(field);
        let base = doc.baseline().table(SPELLS).expect("the spell table");
        let after = merged.table(SPELLS).expect("the merged spell table");
        assert_eq!(base.len(), after.len());
        let mut changed_rows = 0;
        for (index, (a, b)) in base.records.iter().zip(&after.records).enumerate() {
            if a.bytes() == b.bytes() {
                continue;
            }
            changed_rows += 1;
            let record_spell = a.u16("SpellID").unwrap_or_default();
            assert_eq!(
                record_spell, spell,
                "row {index} changed, a different spell"
            );
            for (offset, (x, y)) in a.bytes().iter().zip(b.bytes()).enumerate() {
                if x != y {
                    assert!(
                        (start..start + len).contains(&offset),
                        "{field}: byte {offset} changed outside {start}..{}",
                        start + len
                    );
                }
            }
        }
        assert_eq!(changed_rows, 1, "{field}: exactly the one row changes");
        for table in &doc.baseline().tables {
            if table.id == SPELLS {
                continue;
            }
            let other = merged.table(table.id).expect("the table");
            assert_eq!(table.len(), other.len());
            assert!(table
                .records
                .iter()
                .zip(&other.records)
                .all(|(a, b)| a.bytes() == b.bytes()));
        }
    }

    /// Every write is one named step on the Spells owner; an undo of it notes nothing, and a
    /// write that changes nothing commits nothing.
    #[test]
    fn a_level_edit_is_one_spell_history_step_and_an_undo_notes_none() {
        let mut doc = crate::dbedit::model::testutil::spells_doc();
        assert!(doc.take_steps().is_empty(), "a fresh document has no steps");
        set_u16(&mut doc, 1, "ManaUsage", 17).expect("a u16 field");
        let steps = doc.take_steps();
        assert_eq!(steps.len(), 1, "one edit, one History step");
        assert_eq!(steps[0].owner(), Owner::Spells);
        assert!(
            steps[0].name().contains("mana 10 -> 17"),
            "the step names the edit: {}",
            steps[0].name()
        );
        assert!(doc.can_undo());
        assert!(doc.undo(), "the edit is on the document's stack");
        assert!(doc.take_steps().is_empty(), "an undo records no step");
        assert!(doc.redo());
        assert!(doc.take_steps().is_empty(), "a redo records no step");
        // Writing the value it already has is not an edit.
        set_u16(&mut doc, 1, "ManaUsage", 17).expect("the same value");
        assert!(doc.take_steps().is_empty());
        // A parameter write names its index and is its own step.
        set_param(&mut doc, 1, 0, 12).expect("Params[0]");
        let steps = doc.take_steps();
        assert_eq!(steps.len(), 1);
        assert!(
            steps[0].name().contains("parameter 0 0 -> 12"),
            "{}",
            steps[0].name()
        );
        assert_eq!(params(&doc, 1)[0], 12);
        // Reset puts the row back in one step too.
        reset(&mut doc, 1);
        let steps = doc.take_steps();
        assert_eq!(steps.len(), 1);
        assert!(
            steps[0].name().contains("reset level"),
            "{}",
            steps[0].name()
        );
        assert_eq!(value_u16(&doc, 1, "ManaUsage"), Some(10));
    }

    /// Duplicate the line (EDAUD-18): the copy carries the line's levels as new spell rows
    /// pointed at the new line, the book lists it at once, and the Undo takes the copy back.
    #[test]
    fn a_duplicated_line_copies_its_levels_and_the_book_shows_the_copy() {
        use crate::dbedit::model::testutil;
        use sf_data::Database;
        let spell = |id: u16, line: u16| {
            let mut r = vec![0u8; 76];
            r[0..2].copy_from_slice(&id.to_le_bytes());
            r[2..4].copy_from_slice(&line.to_le_bytes());
            r
        };
        let line = testutil::row(SPELL_LINES, &[("SpellLineID", 10), ("StringID", 900)]);
        let db = Database::parse(&testutil::cff(&[
            (2002, 1, [spell(1, 10), spell(2, 10)].concat()),
            (2054, 1, line),
        ]))
        .expect("fixture parses");
        let mut doc = TableDoc::new(db);
        let mut book = SpellBook::load(doc.baseline());
        assert_eq!(
            book.line(10).map(|l| l.levels.as_slice()),
            Some(&[1, 2][..])
        );

        let new_line = duplicate_line(&mut doc, &mut book, 10).expect("the line duplicates");
        assert_ne!(new_line, 10, "the copy takes a free id");
        // The copy is in the book, its levels are the two copied spell rows, and those point
        // at the new line.
        let copy = book
            .line(new_line)
            .expect("the book lists the copy at once");
        assert_eq!(copy.levels.len(), 2, "{:?}", copy.levels);
        assert!(copy.levels.iter().all(|level| !matches!(*level, 1 | 2)));
        for level in &copy.levels {
            assert_eq!(book.row(*level).map(|row| row.line), Some(new_line));
        }
        // The copy's name text is its own — where the document carries the text table (the
        // install's does; this synthetic fixture has no chunk 2016, so the shared text id
        // stays and the row is otherwise complete).
        if doc.baseline().table(crate::dbedit::model::TEXT).is_some() {
            let copy_text = doc
                .value_of(SPELL_LINES, i64::from(new_line), "StringID")
                .and_then(|v| v.as_u64())
                .expect("the copy names its own text");
            assert_ne!(copy_text, 900);
        }
        // One undo step per row: undoing everything takes the copy back, rows and all.
        while doc.undo() {}
        assert!(
            !doc.row_exists(SPELL_LINES, i64::from(new_line)),
            "the copy's line row is undone away"
        );
        for level in &copy.levels {
            assert!(!doc.row_exists(SPELLS, i64::from(*level)));
        }
    }

    /// Reset line is one commit for every level, so one History step for the whole line.
    #[test]
    fn a_line_reset_is_one_step_for_every_level() {
        let mut doc = crate::dbedit::model::testutil::spells_doc();
        set_u16(&mut doc, 1, "ManaUsage", 30).expect("level 1");
        set_u16(&mut doc, 2, "ManaUsage", 40).expect("level 2");
        assert_eq!(doc.take_steps().len(), 2);
        assert_eq!(doc.changed_fields(), 2);
        reset_line(&mut doc, &[1, 2]);
        let steps = doc.take_steps();
        assert_eq!(steps.len(), 1, "the whole line is one step");
        assert!(
            steps[0].name().contains("reset line"),
            "{}",
            steps[0].name()
        );
        assert_eq!(doc.changed_fields(), 0);
    }

    #[test]
    fn a_mana_and_a_param_edit_reach_the_overlay_and_change_their_byte_spans() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(mut doc) = TableDoc::load_install(Path::new(&install)) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        // Pain, line 18 level 1 (spell 14): mana 15, Params[0] 10 (SPELL-01-T2).
        assert_eq!(value_u16(&doc, 14, "ManaUsage"), Some(15));
        set_u16(&mut doc, 14, "ManaUsage", 17).expect("a u16 field");
        assert_eq!(value_u16(&doc, 14, "ManaUsage"), Some(17));
        let merged_mana = merged(&doc);
        assert_eq!(
            merged_mana
                .table(SPELLS)
                .and_then(|t| t.records.iter().find(|r| r.u16("SpellID") == Some(14)))
                .and_then(|r| r.u16("ManaUsage")),
            Some(17)
        );
        assert_only_span_changed(&doc, &merged_mana, 14, "ManaUsage");
        // The History row names the line the row belongs to, not the bare id.
        assert!(
            doc.take_steps()[0]
                .name()
                .starts_with("Pain: mana 15 -> 17"),
            "the line's name names the step"
        );

        // A second document: the damage band (Params[0]) 10 -> 12, only Params' 40 bytes move.
        let Ok(mut doc) = TableDoc::load_install(Path::new(&install)) else {
            return;
        };
        assert_eq!(params(&doc, 14)[0], 10);
        set_param(&mut doc, 14, 0, 12).expect("Params[0]");
        assert_eq!(params(&doc, 14)[0], 12);
        let merged_params = merged(&doc);
        let row = merged_params
            .table(SPELLS)
            .and_then(|t| t.records.iter().find(|r| r.u16("SpellID") == Some(14)))
            .expect("spell 14");
        assert_eq!(row.bytes().get(32..36), Some(&12u32.to_le_bytes()[..]));
        assert_only_span_changed(&doc, &merged_params, 14, "Params");
    }

    /// The hex form is the field's own width and reads back to the same ten words.
    #[test]
    fn the_parameter_hex_round_trips() {
        let values = [1u32, 2000, 5, u32::MAX, 0, 7, 8, 9, 10, 11];
        let hex = params_hex(&values);
        assert_eq!(hex.len(), 80);
        assert_eq!(hex_bytes(&hex).len(), 40);
        assert_eq!(&hex[0..8], "01000000");
        assert_eq!(&hex[8..16], "d0070000");
        assert!(hex_bytes("zz").is_empty());
    }
}
