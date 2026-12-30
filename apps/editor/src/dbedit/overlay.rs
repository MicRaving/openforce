// SPDX-License-Identifier: GPL-3.0-or-later
//! Export and import of the edits as text overlays (`docs/MODS.md` §3a).
//!
//! An overlay file is `<mod>/data/<chunk id>.json`:
//!
//! ```json
//! {
//!   "chunk": 2026,
//!   "rows": [ { "key": 1234, "fields": { "ManaUsage": 30 } } ],
//!   "row_sets": [
//!     { "key": 42, "rows": [ { "fields": { "Count": 0, "SpellID": 3553 } } ] }
//!   ]
//! }
//! ```
//!
//! Per-field rows are written under `rows`; a key whose rows are edited as a set under
//! `row_sets` (the form `sf_mod::textoverlay` reads and the merge replaces the key with). A row
//! of a set names **every** field except the identity: the merge builds the row from scratch, so
//! a field left out would become zero rather than keep the baseline's byte.
//!
//! The reader is `sf_mod::TextOverlay::parse`; this module writes exactly what it reads and reads
//! back through it, so a field the reader would refuse can never be exported. One file per edited
//! chunk. Files of chunks that no longer have edits are left alone: they may be a modder's own
//! hand-written overlay.

use super::model::{float_value, DocEdits, EditSet, FieldEdits, RowSetEdits};
use serde_json::{json, Map, Value};
use sf_mod::{FieldValue, TextOverlay, OVERLAY_DIR};
use std::path::{Path, PathBuf};

/// One overlay file's swapped-in form: the path and the bytes to write, or `None` to remove it.
pub type OverlayTexts = Vec<(PathBuf, Option<Vec<u8>>)>;

/// One row of a set as JSON: every field but the identity (the set's key carries it).
fn set_row_json(row: &FieldEdits, identity: Option<&str>) -> Value {
    let map: Map<String, Value> = row
        .iter()
        .filter(|(name, _)| Some(name.as_str()) != identity)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    json!({ "fields": map })
}

/// The overlay JSON of one chunk's edits, or `None` when the chunk has none.
pub fn overlay_json(edits: &DocEdits, chunk: u16) -> Option<String> {
    let identity = sf_mod::identity_field(chunk);
    let mut rows = Vec::new();
    for ((c, key), fields) in &edits.rows {
        if *c != chunk || fields.is_empty() {
            continue;
        }
        let map: Map<String, Value> = fields.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        rows.push(json!({ "key": key, "fields": map }));
    }
    let mut row_sets = Vec::new();
    for ((c, key), set) in &edits.row_sets {
        if *c != chunk {
            continue;
        }
        let set_rows: Vec<Value> = set.iter().map(|row| set_row_json(row, identity)).collect();
        row_sets.push(json!({ "key": key, "rows": set_rows }));
    }
    if rows.is_empty() && row_sets.is_empty() {
        return None;
    }
    let mut doc = Map::new();
    doc.insert("chunk".to_string(), json!(chunk));
    if !rows.is_empty() {
        doc.insert("rows".to_string(), Value::Array(rows));
    }
    if !row_sets.is_empty() {
        doc.insert("row_sets".to_string(), Value::Array(row_sets));
    }
    serde_json::to_string_pretty(&Value::Object(doc)).ok()
}

/// Every chunk's overlay JSON, keyed by chunk id.
pub fn overlay_files(edits: &DocEdits) -> std::collections::BTreeMap<u16, String> {
    let mut chunks: Vec<u16> = edits
        .rows
        .keys()
        .chain(edits.row_sets.keys())
        .map(|(c, _)| *c)
        .collect();
    chunks.sort_unstable();
    chunks.dedup();
    chunks
        .into_iter()
        .filter_map(|c| overlay_json(edits, c).map(|json| (c, json)))
        .collect()
}

/// Write the overlays into `<mod_dir>/data/<chunk id>.json` and return the paths written.
pub fn write_overlay(edits: &DocEdits, mod_dir: &Path) -> Result<Vec<PathBuf>, String> {
    let dir = mod_dir.join(OVERLAY_DIR);
    let mut written = Vec::new();
    for (chunk, json) in overlay_files(edits) {
        let path = dir.join(TextOverlay::file_name(chunk));
        // The project's own files wait for Save (UX-07); anything else is written now.
        crate::staged::write(&path, json.as_bytes())?;
        written.push(path);
    }
    Ok(written)
}

/// Read every `<mod_dir>/data/<chunk>.json` of the document's tables into it: the edits the
/// project saved in an earlier session, so the editor shows them and the next Save keeps them.
/// Returns how many keys were taken on.
pub fn read_changes(doc: &mut super::model::TableDoc, mod_dir: &Path) -> Result<usize, String> {
    let dir = mod_dir.join(OVERLAY_DIR);
    let mut incoming = DocEdits::default();
    let mut chunks = doc.chunks();
    if let Ok(entries) = std::fs::read_dir(&dir) {
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            let Some(stem) = name.strip_suffix(".json") else {
                continue;
            };
            if let Ok(chunk) = stem.parse::<u16>() {
                if !chunks.contains(&chunk) && sf_mod::identity_field(chunk).is_some() {
                    chunks.push(chunk);
                }
            }
        }
    }
    chunks.sort_unstable();
    for chunk in chunks {
        let path = dir.join(TextOverlay::file_name(chunk));
        let Some(bytes) = crate::staged::read(&path) else {
            continue;
        };
        let edits = import_overlay(chunk, &bytes)
            .map_err(|e| format!("{}: {e}; the file was left as it was", path.display()))?;
        incoming.rows.extend(edits.rows);
        incoming.row_sets.extend(edits.row_sets);
    }
    doc.adopt_saved(&incoming).map_err(|e| e.to_string())
}

/// The texts the Save would write for `chunks`, without writing or marking: each chunk's file
/// (as the editor sees it) merged with the document's edits of that chunk, `Some` bytes to write
/// or `None` to remove the file. [`save_changes`] writes these and marks the document saved; the
/// monument repair's one operation merges its files the same way and swaps them in itself.
pub fn merged_overlay_texts(
    doc: &super::model::TableDoc,
    mod_dir: &Path,
    chunks: &[u16],
) -> Result<OverlayTexts, String> {
    let dir = mod_dir.join(OVERLAY_DIR);
    let mut out = Vec::new();
    for chunk in chunks {
        let before = doc.saved_of(*chunk);
        let after = doc.edits_of(*chunk);
        if before == after {
            continue;
        }
        let path = dir.join(TextOverlay::file_name(*chunk));
        let mut all = match crate::staged::read(&path) {
            Some(bytes) => import_overlay(*chunk, &bytes).map_err(|e| {
                format!(
                    "{}: {e}; the file was left as it was (fix or remove it first)",
                    path.display()
                )
            })?,
            None => DocEdits::default(),
        };
        let keyed = |edits: &DocEdits| -> std::collections::BTreeSet<(u16, i64)> {
            edits
                .rows
                .keys()
                .chain(edits.row_sets.keys())
                .copied()
                .collect()
        };
        let dropped: Vec<(u16, i64)> = keyed(&before).difference(&keyed(&after)).copied().collect();
        for key in dropped {
            all.rows.remove(&key);
            all.row_sets.remove(&key);
        }
        for (key, row) in &after.rows {
            all.row_sets.remove(key);
            all.rows.insert(*key, row.clone());
        }
        for (key, rows) in &after.row_sets {
            all.rows.remove(key);
            all.row_sets.insert(*key, rows.clone());
        }
        match overlay_json(&all, *chunk) {
            Some(json) => out.push((path, Some(json.into_bytes()))),
            None => out.push((path, None)),
        }
    }
    Ok(out)
}

/// Write the document's changes into the project's `data/<chunk>.json` files: the keys this
/// document owns replace the file's, every other key (a campaign write, a hand edit) stays, and a
/// key the document reset is taken out. One file per table that changed; the document then knows
/// its edits are on disk.
pub fn save_changes(
    doc: &mut super::model::TableDoc,
    mod_dir: &Path,
) -> Result<Vec<PathBuf>, String> {
    let chunks = doc.touched_chunks();
    let texts = merged_overlay_texts(doc, mod_dir, &chunks)?;
    let mut written = Vec::new();
    for (path, text) in texts {
        match text {
            Some(bytes) => crate::staged::write(&path, &bytes)?,
            None => crate::staged::remove(&path)?,
        }
        written.push(path);
    }
    doc.mark_saved();
    Ok(written)
}

/// One parsed field value as the JSON the edit set holds; text reads in `language`'s code page.
/// An install text reference (RESTORE-02-35) round-trips as the object it reads as, so a Save
/// keeps the reference instead of writing the install's words into the file.
fn field_json(value: &FieldValue, language: u8) -> Option<Value> {
    match value {
        FieldValue::Int(n) => Some(Value::from(*n)),
        FieldValue::Float(f) => float_value(*f),
        FieldValue::Text(bytes) => {
            // Padded with NULs to the field's width; the display form stops at the first one.
            Some(Value::String(sf_data::language::decode_text(
                bytes, language,
            )))
        }
        FieldValue::Bytes(bytes) => Some(Value::String(
            bytes.iter().map(|b| format!("{b:02x}")).collect::<String>(),
        )),
        FieldValue::InstallText {
            id,
            language: override_language,
            prefix,
            suffix,
            lower_first,
        } => {
            let mut object = Map::new();
            object.insert("install_text".to_string(), Value::from(*id));
            if let Some(language) = override_language {
                object.insert("language".to_string(), Value::from(*language));
            }
            if let Some(prefix) = prefix {
                object.insert("prefix".to_string(), Value::from(prefix.as_str()));
            }
            if let Some(suffix) = suffix {
                object.insert("suffix".to_string(), Value::from(suffix.as_str()));
            }
            if *lower_first {
                object.insert("lower_first".to_string(), Value::from(true));
            }
            Some(Value::Object(object))
        }
    }
}

/// One overlay row's fields as the edit set's normal form, with `key` as the identity.
fn row_fields(row: &sf_mod::textoverlay::OverlayRow, identity: Option<&'static str>) -> FieldEdits {
    let mut fields = FieldEdits::new();
    if let Some(identity) = identity {
        fields.insert(identity.to_string(), Value::from(row.key));
    }
    // Only the text table has a `Language` column.
    let language = row
        .fields
        .iter()
        .find_map(|set| match set.value {
            FieldValue::Int(n) if set.field == "Language" => u8::try_from(n).ok(),
            _ => None,
        })
        .unwrap_or(sf_data::language::ENGLISH);
    for set in &row.fields {
        if let Some(value) = field_json(&set.value, language) {
            fields.insert(set.field.to_string(), value);
        }
    }
    fields
}

/// Read an overlay file of `chunk` into the edits (lay them over a document with
/// [`super::model::TableDoc::merge_doc_edits`]). The reader is `sf_mod::TextOverlay::parse`, so
/// every refusal it makes is returned here.
pub fn import_overlay(chunk: u16, bytes: &[u8]) -> Result<DocEdits, String> {
    let overlay = TextOverlay::parse(chunk, bytes)?;
    if !overlay.append_rows.is_empty() {
        return Err(format!(
            "chunk {chunk}: \"append_rows\" cannot be edited here yet; the file is left as it is"
        ));
    }
    let identity = sf_mod::identity_field(chunk);
    let mut rows: EditSet = EditSet::new();
    for row in &overlay.rows {
        let key = i64::try_from(row.key)
            .map_err(|_| format!("chunk {chunk}: key {} is too large", row.key))?;
        rows.entry((chunk, key))
            .or_default()
            .extend(row_fields(row, None));
    }
    let mut row_sets: RowSetEdits = RowSetEdits::new();
    for set in &overlay.row_sets {
        let key = i64::try_from(set.key)
            .map_err(|_| format!("chunk {chunk}: key {} is too large", set.key))?;
        let rows: Vec<FieldEdits> = set
            .rows
            .iter()
            .map(|row| row_fields(row, identity))
            .collect();
        row_sets.insert((chunk, key), rows);
    }
    Ok(DocEdits { rows, row_sets })
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::super::model::testutil::*;
    use super::super::model::TableDoc;
    use super::*;
    use serde_json::json;

    const SPELLS: u16 = 2002;
    const UNIT_SPELLS: u16 = 2026;

    fn raw_hex(first: u8) -> String {
        let mut s = format!("{first:02x}");
        s.push_str(&"00".repeat(39));
        s
    }

    /// A `unit_spells` record: `UnitID u16 @0, Count u8 @2, SpellID u16 @3`.
    fn unit_spell(unit: u16, count: u8, spell: u16) -> Vec<u8> {
        let mut r = vec![0u8; 5];
        r[0..2].copy_from_slice(&unit.to_le_bytes());
        r[2] = count;
        r[3..5].copy_from_slice(&spell.to_le_bytes());
        r
    }

    /// A document over `unit_spells` with unit 1 twice and unit 2 once.
    fn child_doc() -> TableDoc {
        let db = sf_data::Database::parse(&cff(&[(
            UNIT_SPELLS,
            1,
            [
                unit_spell(1, 0, 100),
                unit_spell(1, 1, 200),
                unit_spell(2, 0, 300),
            ]
            .concat(),
        )]))
        .unwrap();
        TableDoc::new(db)
    }

    #[test]
    fn a_save_keeps_the_rows_the_document_does_not_own() {
        let dir = std::env::temp_dir().join(format!("sf-overlay-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // The first session edits row 1.
        let mut first = spells_doc();
        first.set_field(SPELLS, 1, "ManaUsage", json!(11)).unwrap();
        assert!(first.has_unsaved());
        save_changes(&mut first, &dir).unwrap();
        assert!(!first.has_unsaved(), "a saved document owes nothing");

        // A reopened project takes the row on, then edits row 2.
        let mut second = spells_doc();
        assert_eq!(read_changes(&mut second, &dir).unwrap(), 1);
        assert_eq!(second.value_of(SPELLS, 1, "ManaUsage"), Some(json!(11)));
        second.set_field(SPELLS, 2, "ManaUsage", json!(22)).unwrap();
        // A key the table document does not own (a campaign row written into the same file).
        let path = dir
            .join(sf_mod::OVERLAY_DIR)
            .join(TextOverlay::file_name(SPELLS));
        let mut all = import_overlay(SPELLS, &std::fs::read(&path).unwrap()).unwrap();
        all.rows
            .insert((SPELLS, 9), [("ManaUsage".to_string(), json!(99))].into());
        write_overlay(&all, &dir).unwrap();
        save_changes(&mut second, &dir).unwrap();

        let on_disk = import_overlay(SPELLS, &std::fs::read(&path).unwrap()).unwrap();
        for key in [1, 2, 9] {
            assert!(
                on_disk.rows.contains_key(&(SPELLS, key)),
                "row {key} is in the file"
            );
        }

        // Resetting a row this document owns takes it out of the file; the foreign row stays.
        second.reset_row(SPELLS, 1);
        save_changes(&mut second, &dir).unwrap();
        let on_disk = import_overlay(SPELLS, &std::fs::read(&path).unwrap()).unwrap();
        assert!(
            !on_disk.rows.contains_key(&(SPELLS, 1)),
            "a reset row is dropped"
        );
        assert!(on_disk.rows.contains_key(&(SPELLS, 2)));
        assert!(on_disk.rows.contains_key(&(SPELLS, 9)));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn export_parses_back_to_the_same_rows_and_values() {
        let mut doc = spells_doc();
        doc.set_field(SPELLS, 1, "ManaUsage", json!(55)).unwrap();
        doc.set_field(SPELLS, 1, "Params", json!(raw_hex(7)))
            .unwrap();
        doc.add_row(SPELLS, 3).unwrap();
        doc.set_field(SPELLS, 3, "ManaUsage", json!(5)).unwrap();

        let text = overlay_json(doc.doc_edits(), SPELLS).unwrap();
        let parsed = TextOverlay::parse(SPELLS, text.as_bytes()).unwrap();
        assert_eq!(parsed.chunk, SPELLS);
        assert_eq!(parsed.rows.len(), 2);
        assert!(parsed.row_sets.is_empty());

        let row1 = parsed.rows.iter().find(|r| r.key == 1).unwrap();
        assert_eq!(row1.fields.len(), 2);
        let mana = row1.fields.iter().find(|f| f.field == "ManaUsage").unwrap();
        assert_eq!(mana.value, FieldValue::Int(55));
        let params = row1.fields.iter().find(|f| f.field == "Params").unwrap();
        let mut want = vec![0u8; 40];
        want[0] = 7;
        assert_eq!(params.value, FieldValue::Bytes(want));

        // The added row names its identity field, so the file is never an empty row.
        let row3 = parsed.rows.iter().find(|r| r.key == 3).unwrap();
        let id = row3.fields.iter().find(|f| f.field == "SpellID").unwrap();
        assert_eq!(id.value, FieldValue::Int(3));
        let mana3 = row3.fields.iter().find(|f| f.field == "ManaUsage").unwrap();
        assert_eq!(mana3.value, FieldValue::Int(5));
    }

    #[test]
    fn import_gives_back_the_edit_set() {
        let mut doc = spells_doc();
        doc.set_field(SPELLS, 2, "ManaUsage", json!(77)).unwrap();
        doc.set_field(SPELLS, 2, "Params", json!(raw_hex(1)))
            .unwrap();
        doc.add_row(SPELLS, 9).unwrap();
        let text = overlay_json(doc.doc_edits(), SPELLS).unwrap();
        let imported = import_overlay(SPELLS, text.as_bytes()).unwrap();
        assert_eq!(&imported.rows, doc.edits());
        assert!(imported.row_sets.is_empty());

        // And it lays over a fresh document as a single undo step.
        let mut fresh = spells_doc();
        fresh.merge_doc_edits(&imported).unwrap();
        assert_eq!(fresh.edits(), doc.edits());
        assert!(fresh.undo());
        assert!(fresh.edits().is_empty());
    }

    /// A child-row edit exports as `row_sets`, parses back, and merges into the same rows.
    #[test]
    fn a_row_set_round_trips_through_the_overlay() {
        let mut doc = child_doc();
        doc.set_child_field(UNIT_SPELLS, 1, 0, "SpellID", json!(3553))
            .unwrap();
        doc.add_child_row(UNIT_SPELLS, 1).unwrap();
        doc.set_child_field(UNIT_SPELLS, 1, 2, "SpellID", json!(3600))
            .unwrap();

        let text = overlay_json(doc.doc_edits(), UNIT_SPELLS).unwrap();
        assert!(text.contains("row_sets"), "{text}");
        // The set's rows name the fields of the record and not the identity.
        assert!(!text.contains("\"UnitID\""), "{text}");
        let parsed = TextOverlay::parse(UNIT_SPELLS, text.as_bytes()).unwrap();
        assert!(parsed.rows.is_empty());
        assert_eq!(parsed.row_sets.len(), 1);
        assert_eq!(parsed.row_sets[0].key, 1);
        assert_eq!(parsed.row_sets[0].rows.len(), 3);

        let imported = import_overlay(UNIT_SPELLS, text.as_bytes()).unwrap();
        let mut fresh = child_doc();
        fresh.merge_doc_edits(&imported).unwrap();
        let rows = fresh.child_rows(UNIT_SPELLS, 1);
        assert_eq!(rows.len(), 3);
        let spell = |row: &super::super::model::ChildRowView| {
            row.fields
                .iter()
                .find(|f| f.name == "SpellID")
                .and_then(|f| f.value.as_u64())
        };
        assert_eq!(spell(&rows[0]), Some(3553));
        assert_eq!(spell(&rows[1]), Some(200));
        assert_eq!(spell(&rows[2]), Some(3600));
        // Unit 2 is untouched.
        assert_eq!(fresh.child_rows(UNIT_SPELLS, 2).len(), 1);
        assert!(fresh.undo());
        assert!(fresh.row_sets().is_empty());
    }

    /// A child-row add and remove exported, then merged by `sf_mod::merge_text_overlays` into a
    /// database: the merged table has exactly the rows the editor showed.
    #[test]
    fn a_child_row_edit_reaches_the_text_merge() {
        let mut doc = child_doc();
        doc.set_child_field(UNIT_SPELLS, 1, 0, "SpellID", json!(3553))
            .unwrap();
        doc.add_child_row(UNIT_SPELLS, 1).unwrap();
        doc.set_child_field(UNIT_SPELLS, 1, 2, "SpellID", json!(3600))
            .unwrap();
        doc.remove_child_row(UNIT_SPELLS, 2, 0).unwrap();

        let text = overlay_json(doc.doc_edits(), UNIT_SPELLS).unwrap();
        let overlay = TextOverlay::parse(UNIT_SPELLS, text.as_bytes()).unwrap();
        let report = sf_mod::merge_text_overlays(
            doc.baseline().clone(),
            &[sf_mod::ModOverlay {
                mod_id: "dbedit".to_string(),
                overlays: vec![overlay],
            }],
        )
        .map_err(|e| e.to_string())
        .unwrap();
        let table = report.database.table(UNIT_SPELLS).unwrap();
        let spells = |unit: u16| -> Vec<u16> {
            table
                .records
                .iter()
                .filter(|r| r.u16("UnitID") == Some(unit))
                .filter_map(|r| r.u16("SpellID"))
                .collect()
        };
        assert_eq!(spells(1), vec![3553, 200, 3600]);
        // Unit 2's only row was removed: the key has no row at all.
        assert!(spells(2).is_empty());
        assert_eq!(table.len(), 3);
        assert_eq!(report.rows_written, 2);
        assert!(report.conflicts.is_empty());
    }

    #[test]
    fn exporting_a_key_with_the_baseline_rows_is_no_file() {
        let mut doc = child_doc();
        // Changing a field and changing it back leaves no set and no file.
        doc.set_child_field(UNIT_SPELLS, 1, 0, "SpellID", json!(7))
            .unwrap();
        doc.set_child_field(UNIT_SPELLS, 1, 0, "SpellID", json!(100))
            .unwrap();
        assert!(doc.row_sets().is_empty());
        assert!(overlay_files(doc.doc_edits()).is_empty());
    }

    /// LANG-01: Russian and Polish rows read in their code pages, and a write to one language of
    /// a shipped text id comes back through the overlay and the merge with every other
    /// language's record byte for byte.
    #[test]
    fn corpus_text_rows_keep_their_code_pages_byte_for_byte() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(mut doc) = TableDoc::load_install(Path::new(&install)) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        const TEXT: u16 = 2016;
        const ID: u16 = 186;
        let words = doc.text_languages(ID);
        let of = |language: u8| {
            words
                .iter()
                .find(|(l, _)| *l == language)
                .map(|(_, w)| w.clone())
                .unwrap_or_default()
        };
        assert!(
            of(5).chars().any(|c| ('\u{410}'..='\u{44f}').contains(&c)),
            "{}",
            of(5)
        );
        assert!(of(6).contains('\u{142}'), "{}", of(6));
        assert!(
            doc.set_text_in(ID, 0, &of(5)).is_err(),
            "1252 has no Cyrillic"
        );

        // Change the Russian and the Polish row.
        doc.set_text_in(ID, 5, "\u{41f}\u{440}\u{438}\u{432}\u{435}\u{442}")
            .unwrap();
        doc.set_text_in(ID, 6, "Du\u{17c}y").unwrap();
        let text = overlay_json(doc.doc_edits(), TEXT).unwrap();
        assert_eq!(
            &import_overlay(TEXT, text.as_bytes()).unwrap(),
            doc.doc_edits()
        );
        let overlay = TextOverlay::parse(TEXT, text.as_bytes()).unwrap();
        let report = sf_mod::merge_text_overlays(
            doc.baseline().clone(),
            &[sf_mod::ModOverlay {
                mod_id: "dbedit-test".to_string(),
                overlays: vec![overlay],
            }],
        )
        .map_err(|e| e.to_string())
        .unwrap();
        let rows = |db: &sf_data::Database| -> Vec<(u8, Vec<u8>)> {
            db.text_by_id(ID)
                .iter()
                .map(|r| (r.u8("Language").unwrap(), r.bytes().to_vec()))
                .collect()
        };
        let before = rows(doc.baseline());
        let merged = sf_data::Database::parse(
            &sf_data::cff_write::rewrite_database(
                &std::fs::read(Path::new(&install).join("data").join("GameData.cff")).unwrap(),
                &report.database,
            )
            .map_err(|e| e.to_string())
            .unwrap()
            .bytes,
        )
        .unwrap();
        let after = rows(&merged);
        assert_eq!(before.len(), after.len());
        for ((language, old), (_, new)) in before.iter().zip(&after) {
            if !matches!(language, 5 | 6) {
                assert_eq!(old, new, "language {language}");
            }
        }
        assert_eq!(merged.text_exact(ID, 6).as_deref(), Some("Du\u{17c}y"));
        let russian = merged.text_by_id(ID);
        let russian = russian
            .iter()
            .find(|r| r.u8("Language") == Some(5))
            .unwrap();
        assert!(russian
            .raw_field("String")
            .unwrap()
            .starts_with(b"\xcf\xf0\xe8\xe2\xe5\xf2\0"));

        // Writing the shipped words back is no edit at all.
        doc.set_text_in(ID, 5, &of(5)).unwrap();
        doc.set_text_in(ID, 6, &of(6)).unwrap();
        assert!(doc.row_sets().is_empty());
    }

    #[test]
    fn a_chunk_without_edits_has_no_file() {
        let mut doc = spells_doc();
        assert!(overlay_files(doc.doc_edits()).is_empty());
        doc.set_field(SPELLS, 1, "ManaUsage", json!(1)).unwrap();
        let files = overlay_files(doc.doc_edits());
        assert_eq!(files.keys().copied().collect::<Vec<_>>(), vec![SPELLS]);
        assert!(overlay_json(doc.doc_edits(), 2003).is_none());
    }

    #[test]
    fn write_overlay_puts_data_chunk_json_in_the_mod_folder() {
        let mut doc = spells_doc();
        doc.set_field(SPELLS, 1, "ManaUsage", json!(42)).unwrap();
        let dir = std::env::temp_dir().join(format!("sf-dbedit-overlay-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let written = write_overlay(doc.doc_edits(), &dir).unwrap();
        assert_eq!(written, vec![dir.join("data").join("2002.json")]);
        let bytes = std::fs::read(&written[0]).unwrap();
        let parsed = TextOverlay::parse(SPELLS, &bytes).unwrap();
        assert_eq!(parsed.rows.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_refuses_what_the_reader_refuses() {
        let bad = br#"{ "rows": [ { "key": 1, "fields": { "ManaUsage": 70000 } } ] }"#;
        assert!(import_overlay(SPELLS, bad).is_err());
        let unknown = br#"{ "rows": [ { "key": 1, "fields": { "Nope": 1 } } ] }"#;
        assert!(import_overlay(SPELLS, unknown).is_err());
        // A row set that names a field the chunk does not have.
        let set = br#"{ "row_sets": [ { "key": 1, "rows": [ { "fields": { "Nope": 1 } } ] } ] }"#;
        assert!(import_overlay(UNIT_SPELLS, set).is_err());
    }

    /// The old single-row file (no `row_sets` member) still imports.
    #[test]
    fn an_old_single_row_overlay_still_imports() {
        let old = br#"{ "chunk": 2002, "rows": [ { "key": 1, "fields": { "ManaUsage": 33 } } ] }"#;
        let imported = import_overlay(SPELLS, old).unwrap();
        assert_eq!(imported.rows.len(), 1);
        assert!(imported.row_sets.is_empty());
        let mut doc = spells_doc();
        doc.merge_doc_edits(&imported).unwrap();
        assert_eq!(doc.value_of(SPELLS, 1, "ManaUsage"), Some(json!(33)));
    }

    #[test]
    fn text_values_stop_at_the_first_nul() {
        let padded = FieldValue::Text(b"Hi\0\0\0\0".to_vec());
        assert_eq!(field_json(&padded, 1), Some(json!("Hi")));
        let latin = FieldValue::Text(vec![0xe4, 0, 0]);
        assert_eq!(field_json(&latin, 1), Some(json!("\u{00e4}")));
        assert_eq!(
            field_json(&FieldValue::Bytes(vec![0x0a, 0xff]), 1),
            Some(json!("0aff"))
        );
        assert_eq!(field_json(&FieldValue::Float(0.3), 1), Some(json!(0.3)));
    }

    /// The real database: change one unit field, export, parse, merge with the text-overlay
    /// merge, and check that exactly that field's bytes changed in exactly that row.
    #[test]
    fn corpus_one_unit_field_changes_nothing_else() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(mut doc) = TableDoc::load_install(Path::new(&install)) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        const UNITS: u16 = 2024;
        let key = *doc.keys(UNITS).first().expect("the units table has rows");
        let before = doc
            .value_of(UNITS, key, "XP")
            .and_then(|v| v.as_i64())
            .unwrap();
        doc.set_field(UNITS, key, "XP", json!(before + 1)).unwrap();

        let text = overlay_json(doc.doc_edits(), UNITS).unwrap();
        let overlay = TextOverlay::parse(UNITS, text.as_bytes()).unwrap();
        let report = sf_mod::merge_text_overlays(
            doc.baseline().clone(),
            &[sf_mod::ModOverlay {
                mod_id: "dbedit-test".to_string(),
                overlays: vec![overlay],
            }],
        )
        .map_err(|e| e.to_string())
        .unwrap();

        // Byte span of XP inside a unit record.
        let mut off = 0usize;
        for f in doc.fields(UNITS) {
            if f.name == "XP" {
                break;
            }
            off += f.kind.size();
        }
        let span = off..off + 4;

        let base_table = doc.baseline().table(UNITS).unwrap();
        let merged_table = report.database.table(UNITS).unwrap();
        assert_eq!(base_table.len(), merged_table.len());
        let mut changed_rows = 0;
        for (i, (a, b)) in base_table
            .records
            .iter()
            .zip(&merged_table.records)
            .enumerate()
        {
            if a.bytes() == b.bytes() {
                continue;
            }
            changed_rows += 1;
            for (at, (x, y)) in a.bytes().iter().zip(b.bytes()).enumerate() {
                if x != y {
                    assert!(span.contains(&at), "row {i}: byte {at} changed outside XP");
                }
            }
            assert_eq!(b.u32("XP"), Some((before + 1) as u32));
        }
        assert_eq!(changed_rows, 1);
        // The other tables are untouched, byte for byte.
        for table in &doc.baseline().tables {
            if table.id == UNITS {
                continue;
            }
            let other = report.database.table(table.id).unwrap();
            assert_eq!(table.len(), other.len());
            assert!(table
                .records
                .iter()
                .zip(&other.records)
                .all(|(a, b)| a.bytes() == b.bytes()));
        }
    }

    /// The real database's multi-row table: the first unit's spell set, changed, exported,
    /// merged with the text merge, and read back as the same set.
    #[test]
    fn corpus_a_unit_spell_set_replaces_its_rows() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(mut doc) = TableDoc::load_install(Path::new(&install)) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        const UNIT_SPELLS: u16 = 2026;
        // The first key that owns at least two rows, so the set has something to replace.
        let mut target = None;
        for key in doc.keys(UNIT_SPELLS) {
            let rows = doc.child_rows(UNIT_SPELLS, key);
            if rows.len() >= 2 {
                target = Some((key, rows.len()));
                break;
            }
        }
        let Some((key, count)) = target else {
            println!("skip: no unit has two spells in this database");
            return;
        };
        doc.remove_child_row(UNIT_SPELLS, key, 0).unwrap();
        let text = overlay_json(doc.doc_edits(), UNIT_SPELLS).unwrap();
        let overlay = TextOverlay::parse(UNIT_SPELLS, text.as_bytes()).unwrap();
        let report = sf_mod::merge_text_overlays(
            doc.baseline().clone(),
            &[sf_mod::ModOverlay {
                mod_id: "dbedit-test".to_string(),
                overlays: vec![overlay],
            }],
        )
        .map_err(|e| e.to_string())
        .unwrap();
        let merged = report.database.table(UNIT_SPELLS).unwrap();
        let unit_rows = merged
            .records
            .iter()
            .filter(|r| r.u16("UnitID") == Some(key as u16))
            .count();
        assert_eq!(unit_rows, count - 1);
        // Every other table is untouched byte for byte.
        for table in &doc.baseline().tables {
            if table.id == UNIT_SPELLS {
                continue;
            }
            let other = report.database.table(table.id).unwrap();
            assert_eq!(table.len(), other.len());
            assert!(table
                .records
                .iter()
                .zip(&other.records)
                .all(|(a, b)| a.bytes() == b.bytes()));
        }
    }
}
