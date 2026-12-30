// SPDX-License-Identifier: GPL-3.0-or-later
//! The Undead example faction as a recipe plus a builder (GAMEDATA-UNDEAD).
//!
//! The example mod (`examples/undead-faction/`) was committed as its built files, and most of
//! what the built files hold is the game's own: an overlay row copied from a shipped row keeps
//! every copied value, a copied Lua model row is the shipped row's table, and the two
//! `script/sql_*.lua` files are the install's text with rows spliced in. Committing them
//! committed game data. The fix is the split this module keeps:
//!
//! * The folder's `recipe.json` holds only what is ours: for every row its new key, the shipped
//!   row (chunk and key, or table and key) it is copied from, and the fields that differ - the
//!   faction's own values, names and texts. Copying is the rule: every source field the row's
//!   own fields do not name comes across, so a copied field's name is never spelled out (the
//!   `only` exception, a strict subset, is not used by this recipe). Ids, keys and file stems
//!   that point into the install are references; a copied text is never spelled out.
//! * [`build`] writes the complete example project from the recipe and the player's install,
//!   with the same writers the editor's Save uses ([`crate::dbedit::overlay`] for the data
//!   overlays, [`crate::faction::artifacts`] for the outlines and the Lua rows). It never
//!   writes into the install, and it refuses a folder that already holds files, so a modder's
//!   own edits can never be overwritten.
//!
//! The recipe is compiled into the crate with [`RECIPE`], so code and data cannot drift apart.

use crate::dbedit::model::{DocEdits, FieldEdits, TableDoc};
use crate::faction::artifacts::{outline_overlays, patch_rows};
use crate::luadata::sources;
use crate::luadata::value::{self, Key, Table, Value};
use serde::{Deserialize, Serialize};
use serde_json::Value as Json;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// The committed recipe (`examples/undead-faction/recipe.json`).
pub const RECIPE: &str = include_str!("../../examples/undead-faction/recipe.json");

/// The project file the built example opens with.
pub const PROJECT_FILE: &str = "undead.sfedit";

/// The recipe's two reference forms.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SourceRef {
    /// The shipped chunk.
    pub chunk: u16,
    /// The shipped row key.
    pub key: i64,
}

/// One copied Lua model row: the new key, the shipped row of the same table, the fields that
/// differ. Copying is the rule: every field of the source row that `fields` does not name comes
/// across; `only` is the exception (a strict subset), empty in a recipe the rule describes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LuaRow {
    /// The row key in the mod's own table.
    pub id: i64,
    /// The shipped row of the same table the row is copied from; `None` when nothing comes
    /// across.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<i64>,
    /// The fields copied when the rule does not hold: the rule (an empty `only`) copies every
    /// field of the source row that `fields` does not name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<String>,
    /// The row's own fields (name, value) in the order the row writes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub fields: Vec<(String, Json)>,
}

/// One copied Lua table file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct LuaFile {
    /// The file's path inside the mod (`script/sql_object.lua`).
    pub file: String,
    /// The rows the mod's copy adds or replaces, ascending.
    pub rows: Vec<LuaRow>,
}

/// One copied overlay row: the new key, the shipped row the values come across from, the fields
/// that differ. Copying is the rule: every field of the source row that `fields` does not name
/// comes across; `only` is the exception (a strict subset), empty in a recipe the rule
/// describes.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OverlayRow {
    /// The row key (a new id, or a shipped row this overlay changes).
    pub key: i64,
    /// The shipped row the values come across from; `None` when every field is the faction's
    /// own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceRef>,
    /// The fields copied when the rule does not hold.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<String>,
    /// The row's own fields.
    #[serde(default, skip_serializing_if = "FieldEdits::is_empty")]
    pub fields: FieldEdits,
}

/// One copied row set (a key whose rows the merge replaces wholesale).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OverlaySet {
    /// The set's key.
    pub key: i64,
    /// The shipped key the rows come across from; `None` when every row is the faction's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<SourceRef>,
    /// The set's rows, in the order the merge writes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<SetRow>,
}

/// One row of a copied set: the shipped row it comes across from (its index among the source
/// key's rows) plus the fields that differ. Copying is the rule, [`SetRow::only`] the exception.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SetRow {
    /// The index of the source row among the shipped key's rows; `None` when the row is the
    /// faction's own.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_index: Option<usize>,
    /// The fields copied when the rule does not hold.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub only: Vec<String>,
    /// The row's own fields.
    #[serde(default, skip_serializing_if = "FieldEdits::is_empty")]
    pub fields: FieldEdits,
}

/// One chunk's copied overlay rows.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OverlayChunk {
    /// The chunk id (`data/<chunk>.json`).
    pub chunk: u16,
    /// The overlay's `rows` form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub rows: Vec<OverlayRow>,
    /// The overlay's `row_sets` form.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub row_sets: Vec<OverlaySet>,
}

/// One copied variable-length outline record (2030 building, 2057 object footprints).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutlineRecord {
    /// The record's key (the new building or object id).
    pub key: u16,
    /// The index of the shipped record the shape comes from, within its chunk's records.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<usize>,
    /// The record's own `OutlineID`, when it differs from the source's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub outline: Option<u8>,
    /// The record's own `bCastShadow`, when it differs from the source's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shadow: Option<u8>,
    /// The record's own points, when they differ from the source's.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub points: Option<Vec<[i16; 2]>>,
}

/// One chunk's copied outline records.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct OutlineChunk {
    /// The chunk id (2030 or 2057).
    pub chunk: u16,
    /// The copied records, in the order the overlay writes them.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub records: Vec<OutlineRecord>,
}

/// The whole recipe: the project's own files, the Lua rows, the overlays and the outlines.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Recipe {
    /// `sfmod.json`, verbatim.
    pub mod_manifest: Json,
    /// The `.sfedit` project file, verbatim.
    pub project: Json,
    /// `layout/factions.json`, verbatim.
    pub layout: Json,
    /// `ai/profiles.json`, verbatim.
    pub ai: Json,
    /// The copied Lua table files.
    #[serde(default)]
    pub lua: Vec<LuaFile>,
    /// The copied data overlays.
    #[serde(default)]
    pub overlays: Vec<OverlayChunk>,
    /// The copied outline overlays.
    #[serde(default)]
    pub outlines: Vec<OutlineChunk>,
}

/// The recipe, parsed once per call site.
pub fn recipe() -> Result<Recipe, String> {
    serde_json::from_str(RECIPE)
        .map_err(|e| format!("the Undead example's recipe does not read: {e}"))
}

/// What one build wrote.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildReport {
    /// The files written, in the order they were written.
    pub files: Vec<PathBuf>,
    /// The rows the overlays carry, per chunk.
    pub rows: BTreeMap<u16, usize>,
}

/// Write the complete Undead example project into `dir`, from the recipe and the install.
///
/// The folder must not hold files yet: the example is built once, and a modder's own edits in an
/// existing project are never overwritten (the callers ask first). Nothing outside `dir` is
/// written; the install is only read.
pub fn build(install: &Path, dir: &Path) -> Result<BuildReport, String> {
    let recipe = recipe()?;
    if folder_holds_files(dir) {
        return Err(format!(
            "{} already holds files; the Undead example is not built over an existing folder",
            dir.display()
        ));
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let doc =
        TableDoc::load_install(install).map_err(|e| format!("the install does not read: {e}"))?;

    let mut written = vec![
        write_json(&dir.join("sfmod.json"), &recipe.mod_manifest)?,
        write_json(&dir.join(PROJECT_FILE), &recipe.project)?,
        write_json(&dir.join("layout").join("factions.json"), &recipe.layout)?,
        write_json(&dir.join("ai").join("profiles.json"), &recipe.ai)?,
    ];

    // The data overlays: the recipe's rows resolved against the install, written with the same
    // writer one Save uses.
    let mut edits = DocEdits::default();
    let mut rows_per_chunk = BTreeMap::new();
    for chunk in &recipe.overlays {
        let mut count = 0usize;
        for row in &chunk.rows {
            let fields = resolve_row(&doc, row)?;
            edits.rows.insert((chunk.chunk, row.key), fields);
            count += 1;
        }
        for set in &chunk.row_sets {
            let rows = resolve_set(&doc, chunk.chunk, set)?;
            edits.row_sets.insert((chunk.chunk, set.key), rows);
            count += 1;
        }
        rows_per_chunk.insert(chunk.chunk, count);
    }
    written.extend(crate::dbedit::overlay::write_overlay(&edits, dir)?);

    // The copied footprints: the shipped record's bytes with the new key, written through the
    // same `outline_sets` writer one Save uses.
    let mut outline_rows = Vec::new();
    for chunk in &recipe.outlines {
        for record in &chunk.records {
            outline_rows.push(outline_bytes(&doc, chunk.chunk, record)?);
        }
    }
    for (chunk, text) in outline_overlays(&outline_rows) {
        let data = dir.join("data");
        std::fs::create_dir_all(&data).map_err(|e| format!("{}: {e}", data.display()))?;
        let path = data.join(format!("{chunk}.json"));
        std::fs::write(&path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
        written.push(path);
    }

    // The Lua model rows: the shipped table's text with the recipe's rows spliced in.
    let lua_root = sources::root(install);
    for file in &recipe.lua {
        let (_, base, _) = sources::read_base(dir, &lua_root, &file.file)?;
        let table = value::read(table_name(&file.file), &base)?;
        let mut rows = Vec::new();
        for row in &file.rows {
            rows.push((row.id, resolve_lua_row(&table, row)?));
        }
        let patched = patch_rows(&file.file, &base, &rows)?;
        written.push(sources::write_patched(dir, &file.file, &patched)?);
    }

    Ok(BuildReport {
        files: written,
        rows: rows_per_chunk,
    })
}

/// Whether `dir` exists and holds any entry.
fn folder_holds_files(dir: &Path) -> bool {
    dir.read_dir()
        .map(|mut entries| entries.next().is_some())
        .unwrap_or(false)
}

/// Pretty JSON with the trailing newline every hand-written file here has.
fn write_json(path: &Path, value: &Json) -> Result<PathBuf, String> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
    }
    let mut text =
        serde_json::to_string_pretty(value).map_err(|e| format!("{}: {e}", path.display()))?;
    text.push('\n');
    std::fs::write(path, text.as_bytes()).map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(path.to_path_buf())
}

/// The table name a relative path's reader is told (`sql_object.lua`).
fn table_name(relative: &str) -> &str {
    relative.rsplit('/').next().unwrap_or(relative)
}

/// The shipped row `source` names, as a field map, when the baseline has it.
fn baseline_row(doc: &TableDoc, chunk: u16, key: i64) -> Result<FieldEdits, String> {
    let mut out = FieldEdits::new();
    if !doc.has_baseline_row(chunk, key) {
        return Err(format!("chunk {chunk} has no shipped row {key}"));
    }
    for field in doc.fields(chunk) {
        if let Some(value) = doc.value_of(chunk, key, field.name) {
            out.insert(field.name.to_string(), value);
        }
    }
    Ok(out)
}

/// One `rows` overlay row: the copied fields from the shipped row, then the row's own. Copying
/// is the rule: every field of the source row that `fields` does not name comes across; `only`
/// copies a strict subset when the rule does not hold.
fn resolve_row(doc: &TableDoc, row: &OverlayRow) -> Result<FieldEdits, String> {
    let mut out = FieldEdits::new();
    if let Some(source) = &row.source {
        let base = baseline_row(doc, source.chunk, source.key)?;
        let names: Vec<String> = if row.only.is_empty() {
            base.keys()
                .filter(|name| !row.fields.contains_key(*name))
                .cloned()
                .collect()
        } else {
            row.only.clone()
        };
        for name in names {
            let value = base.get(&name).ok_or_else(|| {
                format!(
                    "chunk {} row {} has no field {name}",
                    source.chunk, source.key
                )
            })?;
            out.insert(name, value.clone());
        }
    }
    for (name, value) in &row.fields {
        out.insert(name.clone(), value.clone());
    }
    Ok(out)
}

/// The shipped rows of one key, in file order: every record whose identity field carries the
/// key, each as its field map without the identity field itself.
fn baseline_key_rows(doc: &TableDoc, chunk: u16, key: i64) -> Result<Vec<FieldEdits>, String> {
    let Some((identity, width)) = sf_mod::identity_key(chunk) else {
        return Err(format!("chunk {chunk} has no identity field"));
    };
    let Some(table) = doc.baseline().table(chunk) else {
        return Err(format!("the install has no chunk {chunk}"));
    };
    let fields = doc.fields(chunk);
    let mut out = Vec::new();
    for record in table.iter() {
        let bytes = record.bytes();
        let mut record_key = 0i64;
        for (i, byte) in bytes.get(..width.bytes()).unwrap_or(&[]).iter().enumerate() {
            record_key |= i64::from(*byte) << (8 * i);
        }
        if record_key != key {
            continue;
        }
        let mut row = FieldEdits::new();
        for field in fields {
            if field.name == identity {
                continue;
            }
            row.extend(crate::dbedit::model::record_fields(
                record,
                std::slice::from_ref(field),
            ));
        }
        out.push(row);
    }
    Ok(out)
}

/// One `row_sets` set: the copied fields from the shipped key's rows, then each row's own.
/// Copying is the rule, `only` the exception.
fn resolve_set(doc: &TableDoc, chunk: u16, set: &OverlaySet) -> Result<Vec<FieldEdits>, String> {
    let base_rows = match &set.source {
        Some(source) => baseline_key_rows(doc, source.chunk, source.key)?,
        None => Vec::new(),
    };
    let mut out = Vec::new();
    for row in &set.rows {
        let mut fields = FieldEdits::new();
        if let Some(index) = row.source_index {
            let base = base_rows
                .get(index)
                .ok_or_else(|| format!("chunk {chunk} row {} has no row {index}", set.key))?;
            let names: Vec<String> = if row.only.is_empty() {
                base.keys()
                    .filter(|name| !row.fields.contains_key(*name))
                    .cloned()
                    .collect()
            } else {
                row.only.clone()
            };
            for name in names {
                let value = base
                    .get(&name)
                    .ok_or_else(|| format!("chunk {chunk} row {} has no field {name}", set.key))?;
                fields.insert(name, value.clone());
            }
        }
        for (name, value) in &row.fields {
            fields.insert(name.clone(), value.clone());
        }
        out.push(fields);
    }
    Ok(out)
}

/// One copied outline record's bytes: the shipped record with the new key and the record's own
/// fields applied.
fn outline_bytes(
    doc: &TableDoc,
    chunk: u16,
    record: &OutlineRecord,
) -> Result<crate::faction::wizard::OutlineRow, String> {
    let Some(table) = doc.baseline().table(chunk) else {
        return Err(format!("the install has no chunk {chunk}"));
    };
    let index = record
        .source
        .ok_or_else(|| format!("chunk {chunk} outline {} has no shipped record", record.key))?;
    let shipped = table
        .record(index)
        .ok_or_else(|| format!("chunk {chunk} has no record {index}"))?
        .bytes();
    if shipped.len() < 5 {
        return Err(format!("chunk {chunk} record {index} is too short"));
    }
    let source_key = u16::from_le_bytes([
        shipped.first().copied().unwrap_or(0),
        shipped.get(1).copied().unwrap_or(0),
    ]);
    let mut bytes = shipped.to_vec();
    if let Some(head) = bytes.get_mut(..2) {
        head.copy_from_slice(&record.key.to_le_bytes());
    }
    if let Some(outline) = record.outline {
        if let Some(at) = bytes.get_mut(2) {
            *at = outline;
        }
    }
    if let Some(shadow) = record.shadow {
        if let Some(at) = bytes.get_mut(3) {
            *at = shadow;
        }
    }
    if let Some(points) = &record.points {
        let mut tail = vec![points.len() as u8];
        for [x, y] in points {
            tail.extend_from_slice(&x.to_le_bytes());
            tail.extend_from_slice(&y.to_le_bytes());
        }
        bytes.truncate(4);
        bytes.extend_from_slice(&tail);
    }
    Ok((chunk, source_key, record.key, bytes))
}

/// One copied Lua row: the copied fields from the shipped row of the same table, then the row's
/// own fields, in order. Copying is the rule: every field of the source row that `fields` does
/// not name comes across; `only` copies a strict subset when the rule does not hold.
fn resolve_lua_row(table: &Table, row: &LuaRow) -> Result<Value, String> {
    let base = match row.source {
        Some(source) => Some(
            table
                .get_index(source)
                .and_then(|value| value.as_table())
                .cloned()
                .ok_or_else(|| format!("the shipped table has no row {source}"))?,
        ),
        None => None,
    };
    let mut out = Table::new();
    if let Some(base) = &base {
        let names: Vec<String> = if row.only.is_empty() {
            base.entries()
                .iter()
                .filter_map(|(key, _)| match key {
                    Key::Name(name) if !row.fields.iter().any(|(field, _)| field == name) => {
                        Some(name.clone())
                    }
                    _ => None,
                })
                .collect()
        } else {
            row.only.clone()
        };
        for name in names {
            let value = base
                .get(&name)
                .ok_or_else(|| format!("the shipped row {} has no field {name}", row.id))?;
            out.set(Key::Name(name), value.clone());
        }
    } else if !row.only.is_empty() {
        return Err(format!(
            "row {} copies fields with no shipped row to copy from",
            row.id
        ));
    }
    for (name, json) in &row.fields {
        out.set(Key::Name(name.clone()), json_to_lua(json));
    }
    Ok(Value::Table(out))
}

/// A recipe JSON value as Lua data: numbers and strings stay, arrays become indexed tables.
fn json_to_lua(json: &Json) -> Value {
    match json {
        Json::Null => Value::Nil,
        Json::Bool(b) => Value::Bool(*b),
        Json::Number(n) => Value::Num(n.as_f64().unwrap_or(0.0)),
        Json::String(text) => Value::Str(text.clone()),
        Json::Array(items) => {
            let mut table = Table::new();
            for (index, item) in items.iter().enumerate() {
                table.set(Key::Index(index as i64 + 1), json_to_lua(item));
            }
            Value::Table(table)
        }
        Json::Object(fields) => {
            let mut table = Table::new();
            for (name, value) in fields {
                table.set(Key::Name(name.clone()), json_to_lua(value));
            }
            Value::Table(table)
        }
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    fn install() -> Option<PathBuf> {
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    }

    /// The built project's files, pinned (SHA-256, line endings normalised), in the order the
    /// build writes them.
    const PINNED: &[(&str, &str)] = &[
        (
            "ai/profiles.json",
            "a4de4230cdc52080105c96ea14c80bc5b7d406e254756c08f431cd22650c69f2",
        ),
        (
            "data/2001.json",
            "26a39dd9b79b5b3241b03ddd5b36e60dc2ffba4ba5a6f49aa27ed6831503d589",
        ),
        (
            "data/2003.json",
            "13d661cbe5f47e2a7069ea1a5013d8fa65f5e4ef7ca1e122be5bc79b83eef8dd",
        ),
        (
            "data/2005.json",
            "28ee4c9c90461202e052b423a9c3cebd43d65f438c564b39939cb0161452ca40",
        ),
        (
            "data/2006.json",
            "d6467e4e93f94bf46c6f5d39bfd9cea965e815f4ec576b97eedbbd4c9eea5d2a",
        ),
        (
            "data/2012.json",
            "2e30f195aae8760e78dbc161a9c29c9b89abeca9a48631b35dea5a214254893f",
        ),
        (
            "data/2013.json",
            "3711205ca50474ac49e62abf90907575e430fa28337f5a3e1bd4bbd0dc64c31d",
        ),
        (
            "data/2016.json",
            "2dff612073a780179e9505481b6a13a26c794820a60dc7b69d2798d71e034a78",
        ),
        (
            "data/2017.json",
            "b1d890f8565f8b0804bb4743e77e443527cbe8bb3c3186730d63c77d4fc4e506",
        ),
        (
            "data/2022.json",
            "7544e1be836037ff3aa61969bf9ebe200a62b4dfb92dd50332628abfdaca360f",
        ),
        (
            "data/2023.json",
            "1de2e830ab892b4823317cc483ba6490824a54fc61693a1d461d5ea031048b45",
        ),
        (
            "data/2024.json",
            "26a32147066df5ba3f5541d67784ef5396c6a1a743b1912d3b3843497faf6b3e",
        ),
        (
            "data/2025.json",
            "48606ba076ea33e91257ad036967cc43a60937cfd1248e709e3efd6d7199dac2",
        ),
        (
            "data/2026.json",
            "a162b6eb0198ec9c4ebf86ddfaa16965415d70feada9e1d4385a6a0872613469",
        ),
        (
            "data/2028.json",
            "e657d0a2ab4c4599f0fc101b29520a16056ec148302478db95280e0b564dcc23",
        ),
        (
            "data/2029.json",
            "576798a96cf85765fc6b0aeae6a81bd7a0dc84a6897876531389b630cfab228f",
        ),
        (
            "data/2030.json",
            "b4101fbfd809b671e26810839f50ab235f34c9f57897e6ca1618cb52aa003685",
        ),
        (
            "data/2031.json",
            "a4da1cdbb0a9ec702f9fc211de9ec91dca5d3a61e6985be0c544dcb0de404f82",
        ),
        (
            "data/2033.json",
            "fd7ab0b1a68ed69af5681413444da81305bb000fe5c8fd5db2b2b4331a94170d",
        ),
        (
            "data/2034.json",
            "cf66754acd51445697484fff6b6ce18e48ff5ce7ec846453662f6f962eeefec8",
        ),
        (
            "data/2035.json",
            "b0b8257d063622a8531c4aed5bcb24f57b8f4c8a15c4265fd48856f58d43ef07",
        ),
        (
            "data/2036.json",
            "792cac17d69acc8036f73209a9662eff8a0b91cfde8dbe520601f8749e953e52",
        ),
        (
            "data/2037.json",
            "85dd9135477ff5d1b8bf9a228e5a92db9b7f9c0e9544cdbc166d8c4a52b575cf",
        ),
        (
            "data/2038.json",
            "86a64221a23f3a68f1d587862e966d88f3bb8146390a44a1fd9f9326c647fcf7",
        ),
        (
            "data/2040.json",
            "49e5db078e6b6f2b0455656dbbf1abf441b18b0b7a384c6b47a3440b1f19315d",
        ),
        (
            "data/2050.json",
            "13f1c5bb167bc80cd694bd412e4f6d76544b46aa407e7f52c16277cb17dc8b7e",
        ),
        (
            "data/2057.json",
            "2ca14463928ce6eb047e28fecb029c88fcd111afdb2806b2de5b2d3c825ef979",
        ),
        (
            "data/2059.json",
            "0a5642415923313e10815905332907bf45a8b11e836d9a9ca645225ce0e5dcbf",
        ),
        (
            "data/2067.json",
            "6a7bb50343c85844a1ee314056f9199c2bc1c51342d53c9a8242e8d8ca9e7873",
        ),
        (
            "layout/factions.json",
            "69548af7aed00149775a10c449c24d7fac62427427a5be112858db6ce51f7500",
        ),
        (
            "script/sql_building.lua",
            "cce7c3af0258a5df6030c920349d93a446512e88081a8589a62f9d48037a9226",
        ),
        (
            "script/sql_object.lua",
            "24766549b28665c15bfc821fd1c0fef27fff6778341fcb53dede137f03d631a0",
        ),
        (
            "sfmod.json",
            "592a1cf3454cfe145a3de72f8ed9cf006970f91d1cdf1170c219ca9f9ca67d23",
        ),
        (
            "undead.sfedit",
            "a11b7aac233dce4312ef780f507c6b16da543445635e3457148d56e142d0a3b6",
        ),
    ];

    /// The recipe parses and its four own files are objects.
    #[test]
    fn the_recipe_parses() {
        let recipe = recipe().unwrap();
        assert!(recipe.mod_manifest.is_object());
        assert!(recipe.project.is_object());
        assert!(recipe.layout.is_object());
        assert!(recipe.ai.is_object());
        assert!(!recipe.lua.is_empty());
        assert!(!recipe.overlays.is_empty());
    }

    /// Building refuses a folder that already holds files (a modder's edits are never
    /// overwritten) and names a missing install.
    #[test]
    fn the_builder_refuses_an_existing_folder() {
        let dir = std::env::temp_dir().join(format!("undead184-refuse-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("mine.txt"), b"mine").unwrap();
        let error = build(Path::new("Z:/no-install"), &dir).unwrap_err();
        assert!(error.contains("already holds files"), "{error}");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// The built project is pinned: every file's SHA-256, line endings normalised, taken while
    /// the build still equalled the committed files it replaced (the equality proof read them
    /// from the git history, round 27 - the rewrite takes that history away, and the pin is the
    /// proof from here on). A recipe or builder change that moves a hash is a conscious edit to
    /// the pins, taken against the originals first (`print_build_hashes`).
    #[test]
    fn the_built_project_matches_the_pinned_files() {
        let Some(install) = install() else {
            println!("skip: SPELLFORCE_INSTALL is absent");
            return;
        };
        let built = build_example(&install);
        let mut failures = Vec::new();
        for (name, hash) in PINNED {
            match built.get(*name) {
                Some(actual) if actual == hash => {}
                Some(actual) => failures.push(format!("{name}: pinned {hash}, built {actual}")),
                None => failures.push(format!("{name}: pinned, but the build did not write it")),
            }
        }
        for name in built.keys() {
            if !PINNED.iter().any(|(pinned, _)| pinned == name) {
                failures.push(format!("{name}: the build wrote it, no pin holds it"));
            }
        }
        assert!(
            failures.is_empty(),
            "{}",
            failures.join(
                "
"
            )
        );
    }

    /// The built project's files, as name (relative) -> normalised SHA-256.
    fn build_example(install: &Path) -> BTreeMap<String, String> {
        let dir =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/undead184/built-example");
        let _ = std::fs::remove_dir_all(&dir);
        build(install, &dir).unwrap();
        walk_files(&dir)
            .into_iter()
            .map(|(name, bytes)| (name, pinned_hash(&bytes)))
            .collect()
    }

    /// Every file under `dir` (recursively), as its bytes.
    fn walk_files(dir: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut out = BTreeMap::new();
        let mut stack = vec![(dir.to_path_buf(), String::new())];
        while let Some((folder, prefix)) = stack.pop() {
            for entry in std::fs::read_dir(&folder).unwrap().flatten() {
                let path = entry.path();
                let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
                if path.is_dir() {
                    stack.push((path, format!("{name}/")));
                } else {
                    out.insert(name, std::fs::read(&path).unwrap());
                }
            }
        }
        out
    }

    /// The file's SHA-256 with line endings normalised (a CRLF pair reads as one LF):
    /// the pins survive a writer that spells its lines the other way.
    fn pinned_hash(bytes: &[u8]) -> String {
        use sha2::{Digest, Sha256};
        let mut normalised = Vec::with_capacity(bytes.len());
        let mut at = 0;
        while at < bytes.len() {
            if bytes[at] == b'\r' && bytes.get(at + 1) == Some(&b'\n') {
                at += 1;
                continue;
            }
            normalised.push(bytes[at]);
            at += 1;
        }
        Sha256::digest(&normalised)
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect()
    }

    /// Re-take the pins when a recipe or writer change is proven on purpose: prints one
    /// `("name", "hash"),` line per built file, in [`PINNED`]'s shape. The pins were taken while
    /// the build still equalled the committed files it replaced (the equality proof against the
    /// git history, round 27); a change that moves a hash is proven against the originals first.
    #[test]
    #[ignore = "re-takes the pins; run once, paste over PINNED"]
    fn print_build_hashes() {
        let Some(install) = install() else {
            println!("skip: SPELLFORCE_INSTALL is absent");
            return;
        };
        for (name, hash) in build_example(&install) {
            println!("        (\"{name}\", \"{hash}\")");
        }
    }
}
