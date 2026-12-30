// SPDX-License-Identifier: GPL-3.0-or-later
//! Text database overlays — the per-row, per-field merge the editor writes
//! (`docs/EDITOR-PLAN.md` §2 A2/A3, §7 decision 1: "text tables + Lua only where behaviour
//! needs it").
//!
//! # Why a text form at all
//!
//! The baseline stays the original `GameData.cff` (A3): a mod does not re-ship the database, it
//! ships **the rows it changes**. A row is addressed by the chunk's declared identity field
//! ([`crate::identity_key`] — the same key the binary overlay merges by), and a change is
//! addressed by the field's own name from `sf-data`'s field map (`crates/sf-data/src/fields.rs`,
//! the official tool's names). So an overlay says *which row, which field, which value* and
//! nothing else; every field it does not name keeps the baseline's bytes.
//!
//! # The file, and where a mod puts it
//!
//! A mod folder carries `data/<chunk id>.json` — e.g. `data/2002.json` for `spells`,
//! `data/2024.json` for `units`. The id is the chunk id, so a file never has to name a chunk
//! twice. The schema:
//!
//! ```json
//! {
//!   "chunk": 2002,
//!   "rows": [
//!     { "key": 1234, "fields": { "ManaCost": 30, "TargetType": 2 } },
//!     { "key": 4321, "fields": { "Name": "New name" } }
//!   ]
//! }
//! ```
//!
//! * `chunk` — optional; when present it must equal the file's id (a file that disagrees with
//!   its own name is refused rather than guessed at).
//! * `rows[].key` — **required**: the row's identity value, an integer in the identity field's
//!   range (`u8`/`u16`/`u32`). A row is **replaced** when the baseline has that key, and
//!   **added** when it does not.
//! * `rows[].fields` — **required**, at least one entry: field name → value. A name may be a
//!   canonical field name or one of its aliases (`sf-data` keeps both). The value's JSON type
//!   must match the field's kind: an integer in range for `U8`/`I8`/`U16`/`I16`/`U32`/`I32`, a
//!   number for `F32`, a string for `Str` (CP1252, refused when it does not fit the field), and
//!   a hex string of exactly the field's length for `Raw`. A field the chunk's schema does not
//!   declare is refused: an unknown name would otherwise be a silent no-op.
//!
//! # The row-set form: a key whose several rows are replaced as a set
//!
//! Several chunks have a **repeating** identity — one key owns several rows (a unit's spells,
//! its equipment, its loot; an item's effects and requirements; a building's costs; a spell
//! line's effects). A per-row overlay can only reach the first of those rows, so the same file
//! also accepts a `row_sets` array:
//!
//! ```json
//! {
//!   "chunk": 2026,
//!   "row_sets": [
//!     {
//!       "key": 42,
//!       "rows": [
//!         { "fields": { "Count": 0, "SpellID": 3553 } },
//!         { "fields": { "Count": 1, "SpellID": 3600 } }
//!       ]
//!     }
//!   ]
//! }
//! ```
//!
//! * `row_sets[].key` — **required**: the identity value every row of the set carries.
//! * `row_sets[].rows` — **required** (may be empty): the rows the key has after the overlay, in
//!   order. An empty list **removes** every row of that key. A row's `fields` may be empty (a
//!   row whose only content is the key), but an object the reader does not recognise is refused
//!   like any other. A row may name the identity field; when it does, the value must equal the
//!   set's key — a row that disagreed would have to be addressed by another key.
//! * Applying a row set replaces **every** record of the chunk whose identity equals the key,
//!   baseline and earlier mods alike, with the listed rows at the position of the first of them.
//!   A field a set row does not name is zero: a set replaces rows, it does not patch them.
//!   A key the baseline does not have appends the rows. Rows of other keys keep their bytes and
//!   their position.
//! * A file may carry both forms; `rows` applies first, then `row_sets`. One file may not
//!   address the same key both ways (the order would have to be guessed, so it is refused).
//! * The form needs a fixed-size record. A variable-length outline chunk (2030, 2057) uses
//!   `outline_sets` instead, described below; the fixed-row forms are refused there.
//!
//! # The append form: a row added to a key's rows
//!
//! A repeating key (a merchant's stock) often needs **one more** row, and a row set would have to
//! restate every row it keeps - which a mod that adds to the install's data cannot do without
//! copying that data. `append_rows` takes the same shape as `rows` (`{ "key", "fields" }`) and
//! inserts one new record after the key's last one (at the end of the chunk when the key has none),
//! leaving every other record as it is. A field the row does not name is zero. Appends apply after
//! `rows` and `row_sets`, so a mod's row set and a later mod's append compose.
//!
//! # The install text reference: a `Str` field that names the install's text row
//!
//! A mod that names a thing the game already names - a restored item whose name is the game's
//! own spell-line name with a level suffix - would otherwise ship the game's words. A `Str`
//! field's value may instead be an object naming the install's text row (RESTORE-02-35):
//!
//! ```json
//! {
//!   "chunk": 2016,
//!   "row_sets": [
//!     { "key": 55001, "rows": [
//!       { "fields": { "Language": 1,
//!                     "String": { "install_text": 468, "suffix": " Level 1" } } }
//!     ] }
//!   ]
//! }
//! ```
//!
//! * `install_text` — **required**: the text row's `ID` in the baseline's chunk 2016.
//! * `language` — optional: take the install row's text in this language when the overlay row's
//!   own `Language` is not the one to read (a language the install row lacks, whose name is
//!   written in English).
//! * `prefix`, `suffix` — optional, the mod's own words around the resolved text: the level
//!   suffix or the scroll prefix, so the file carries none of the install's words.
//! * `lower_first` — optional, ours: lower-case the resolved text's first character (the Polish
//!   scroll pattern reads the name lower-cased; the genitive the game's own scrolls use is not
//!   derivable).
//!
//! The reference resolves **when the overlay is applied**, against the baseline database's text
//! table - never against an earlier mod's change of it - and is encoded in the overlay row's own
//! language exactly like a literal string. A language the install lacks reads the row's English
//! text, then the German one, then any it has (an install with fewer languages still starts). A
//! row the install lacks altogether is an error that names the mod, the file, the row and the
//! field, never a silent empty string. A literal `String` reads exactly as before: old files load
//! unchanged.
//!
//! # The outline-set form: a key whose complete polygons are replaced
//!
//! Chunks 2030 (`building_polygon`) and 2057 (`object_outlines`) are variable-length: each record
//! is a five-byte header followed by its own signed point pairs. They accept:
//!
//! ```json
//! {
//!   "chunk": 2030,
//!   "outline_sets": [
//!     { "key": 42, "rows": [
//!       { "fields": { "OutlineID": 1, "bCastShadow": 1 },
//!         "points": [[-140, -70], [140, -70], [140, 210], [-140, 210]] }
//!     ] }
//!   ]
//! }
//! ```
//!
//! `Count` is derived from `points`; it is not a field an author may set. Outline ids are 1..=5,
//! each polygon has 3..=255 signed 16-bit points, and a set may not repeat an outline id. An empty
//! `rows` removes every outline of the key. The set replaces all records of that key at the first
//! one's position, in load order, with the same precedence as [`RowSet`].
//!
//! # The merge, stated
//!
//! 1. The baseline is the base database (install → corpus/curated), already composed.
//! 2. Overlays apply **in load order**; the later mod wins. Within one mod, file order.
//! 3. A field a later overlay names **replaces** the earlier value; a field it does not name
//!    keeps the earlier overlay's value (the per-field half). A row's bytes are the baseline
//!    record with exactly the named fields written in.
//! 4. A row whose key is absent from the baseline is **appended** at the end of the chunk, in
//!    load order.
//! 5. A key a later overlay writes as a **row set** or **outline set** replaces every row of that
//!    key, whichever form an earlier mod used. A set conflicts with every other writer of its key,
//!    because it decides the whole set rather than a field.
//! 6. A chunk with no integer identity field (or no field map at all) cannot be addressed by a
//!    row, so an overlay for it is refused with that reason; a whole-file replacement is the
//!    binary path ([`crate::overlay`]) or the VFS, not this one.
//!
//! # The conflict record
//!
//! Every time a row is written for a key an **earlier** mod already wrote, the merge records a
//! [`RowConflict`]: the chunk, the key, the mods and the fields both of them set. For two per-row
//! writes that is the exact set of fields where the later mod's value overwrote the earlier
//! one's; when either writer is a row set, every field of the earlier writers is listed, because
//! the whole row was replaced. That is what [`crate::loadorder`] hands to the UI; this module
//! renders nothing.

use sf_core::error::{Error, ErrorKind, R};
use sf_data::fields::{self, Kind, TableSpec};
use sf_data::{Database, Record, Table};
use std::collections::{BTreeMap, BTreeSet};

/// The directory inside a mod folder that holds the text overlays.
pub const OVERLAY_DIR: &str = "data";
/// The largest overlay file this reader loads. A row overlay names changed fields only; the
/// bound keeps a corrupt path from driving an allocation (`AGENTS.md`, rule "No panics on input").
pub const OVERLAY_MAX_BYTES: u64 = 32 * 1024 * 1024;
/// The most rows one overlay file may carry.
pub const MAX_OVERLAY_ROWS: usize = 1_000_000;
/// The engine keeps five outline slots per object or building (`0x006D74A0`).
pub const MAX_OUTLINES: usize = 5;
/// A CFF outline's `Count` is one byte; three points are the engine's validity minimum
/// (`0x00669590`, `0x0066CD70`).
pub const MAX_OUTLINE_POINTS: usize = u8::MAX as usize;

/// One field a row sets: its canonical name and the new value.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldSet {
    /// The canonical field name (an alias is resolved to it on read).
    pub field: &'static str,
    /// The value, already validated against the field's kind.
    pub value: FieldValue,
}

/// A validated field value.
#[derive(Clone, Debug, PartialEq)]
pub enum FieldValue {
    /// An integer field, in its own range.
    Int(i64),
    /// `F32`.
    Float(f32),
    /// `Str(n)`, already NUL-padded to `n` bytes (CP1252).
    Text(Vec<u8>),
    /// `Raw(n)`, exactly `n` bytes.
    Bytes(Vec<u8>),
    /// A `Str` field that names a row of the install's text table (chunk 2016) instead of
    /// holding the string, so a mod never ships the game's own words (RESTORE-02-35). The
    /// reference is resolved when the overlay is applied, against the **baseline** database's
    /// text table - never against an earlier mod's change of it - and encoded in the overlay
    /// row's own language like a literal.
    InstallText {
        /// The install text row's `ID`.
        id: u16,
        /// The language whose text is taken, when it differs from the overlay row's own
        /// `Language` (a language the install row lacks falls back to none: naming it is how a
        /// row keeps the English name it shows).
        language: Option<u8>,
        /// The mod's own text written before the resolved text (a scroll's word for "scroll").
        prefix: Option<String>,
        /// The mod's own text written after the resolved text (a level suffix like
        /// `, 12 level` in the table's languages).
        suffix: Option<String>,
        /// Lower-case the resolved text's first character (ours: the Polish scroll pattern
        /// reads "Zwój <name lower-cased>, poziom n", and the genitive the game's own scrolls
        /// use is not derivable from the line's nominative).
        lower_first: bool,
    },
}

/// One row an overlay sets.
#[derive(Clone, Debug, PartialEq)]
pub struct OverlayRow {
    /// The row's identity value.
    pub key: u64,
    /// The fields it sets, in file order.
    pub fields: Vec<FieldSet>,
}

/// A key whose several rows an overlay replaces as a set.
#[derive(Clone, Debug, PartialEq)]
pub struct RowSet {
    /// The identity value every row of the set carries.
    pub key: u64,
    /// The rows the key has after the overlay, in order. Empty removes every row of the key.
    pub rows: Vec<OverlayRow>,
}

/// One variable-length outline record: its validated header fields and complete point list.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineRow {
    /// Header fields (`BuildingID`/`ObjectID`, `OutlineID`, `bCastShadow`); never `Count`.
    pub header: OverlayRow,
    /// Signed `(X, Y)` pairs in the chunk's own units, in polygon order.
    pub points: Vec<(i16, i16)>,
}

/// A key whose complete variable-length outline records an overlay replaces as a set.
#[derive(Clone, Debug, PartialEq)]
pub struct OutlineSet {
    /// The identity value every outline of the set carries.
    pub key: u64,
    /// The outlines after the overlay, in order. Empty removes every outline of the key.
    pub rows: Vec<OutlineRow>,
}

/// One parsed overlay file: a chunk id and the rows it sets.
#[derive(Clone, Debug, PartialEq)]
pub struct TextOverlay {
    /// The chunk this overlay addresses.
    pub chunk: u16,
    /// The rows, in file order.
    pub rows: Vec<OverlayRow>,
    /// The keys replaced as a set, in file order.
    pub row_sets: Vec<RowSet>,
    /// The rows added after their key's last one (`append_rows`), in file order.
    pub append_rows: Vec<OverlayRow>,
    /// The variable-length outline keys replaced as complete sets, in file order.
    pub outline_sets: Vec<OutlineSet>,
}

impl TextOverlay {
    /// The file name an overlay for `chunk` has inside a mod's `data/` folder.
    pub fn file_name(chunk: u16) -> String {
        format!("{chunk}.json")
    }

    /// Whether the overlay writes a key as a row set.
    pub fn row_set_for(&self, key: u64) -> Option<&RowSet> {
        self.row_sets.iter().find(|s| s.key == key)
    }

    /// Parse an overlay for `chunk` (the id the file name states). Every error names the chunk
    /// and, where it applies, the row.
    pub fn parse(chunk: u16, bytes: &[u8]) -> Result<TextOverlay, String> {
        let value: serde_json::Value = serde_json::from_slice(bytes)
            .map_err(|e| format!("chunk {chunk}: not valid JSON: {e}"))?;
        let object = value
            .as_object()
            .ok_or_else(|| format!("chunk {chunk}: the overlay must be a single JSON object"))?;
        if let Some(declared) = object.get("chunk") {
            let declared = declared
                .as_u64()
                .ok_or_else(|| format!("chunk {chunk}: \"chunk\" must be an integer"))?;
            if declared != u64::from(chunk) {
                return Err(format!(
                    "chunk {chunk}: the file declares \"chunk\": {declared}, which is not its own id"
                ));
            }
        }
        let spec = fields::spec(chunk).ok_or_else(|| {
            format!("chunk {chunk}: no field map, so no row of it can be addressed by name")
        })?;
        let Some((_, width)) = crate::identity_key(chunk) else {
            return Err(format!(
                "chunk {chunk} ({}): its first field is not an integer, so it has no row key",
                spec.name
            ));
        };
        let rows_json = object.get("rows").and_then(serde_json::Value::as_array);
        let sets_json = object.get("row_sets").and_then(serde_json::Value::as_array);
        let appends_json = object
            .get("append_rows")
            .and_then(serde_json::Value::as_array);
        let outlines_json = object
            .get("outline_sets")
            .and_then(serde_json::Value::as_array);
        if object.get("rows").is_some() && rows_json.is_none() {
            return Err(format!("chunk {chunk}: \"rows\" is not an array"));
        }
        if object.get("row_sets").is_some() && sets_json.is_none() {
            return Err(format!("chunk {chunk}: \"row_sets\" is not an array"));
        }
        if object.get("append_rows").is_some() && appends_json.is_none() {
            return Err(format!("chunk {chunk}: \"append_rows\" is not an array"));
        }
        if object.get("outline_sets").is_some() && outlines_json.is_none() {
            return Err(format!("chunk {chunk}: \"outline_sets\" is not an array"));
        }
        if rows_json.is_none()
            && sets_json.is_none()
            && appends_json.is_none()
            && outlines_json.is_none()
        {
            return Err(format!(
                "chunk {chunk}: the overlay has no \"rows\", \"row_sets\" or \"outline_sets\" array"
            ));
        }
        let variable = spec.layout == fields::Layout::OutlinePoints;
        if variable && (object.get("rows").is_some() || appends_json.is_some()) {
            return Err(format!(
                "chunk {chunk} ({}) has variable-length records; use \"outline_sets\" so every \
                 record carries its points",
                spec.name
            ));
        }
        if !variable && object.get("outline_sets").is_some() {
            return Err(format!(
                "chunk {chunk} ({}) has fixed-size records; \"outline_sets\" is only for an \
                 outline chunk",
                spec.name
            ));
        }
        let rows_json: Vec<serde_json::Value> = rows_json.cloned().unwrap_or_default();
        let sets_json: Vec<serde_json::Value> = sets_json.cloned().unwrap_or_default();
        let appends_json: Vec<serde_json::Value> = appends_json.cloned().unwrap_or_default();
        let outlines_json: Vec<serde_json::Value> = outlines_json.cloned().unwrap_or_default();
        let total = rows_json
            .len()
            .saturating_add(appends_json.len())
            .saturating_add(sets_json.len())
            .saturating_add(outlines_json.len());
        if total > MAX_OVERLAY_ROWS {
            return Err(format!(
                "chunk {chunk}: {total} rows; the maximum is {MAX_OVERLAY_ROWS}"
            ));
        }
        let mut rows = Vec::with_capacity(rows_json.len());
        for (i, row) in rows_json.iter().enumerate() {
            rows.push(
                parse_row(spec, i, row, width, None)
                    .map_err(|e| format!("chunk {chunk} row {i}: {e}"))?,
            );
        }
        let mut row_sets: Vec<RowSet> = Vec::with_capacity(sets_json.len());
        for (i, set) in sets_json.iter().enumerate() {
            let (set, key) = parse_row_set(spec, spec.id, i, set, width)
                .map_err(|e| format!("chunk {chunk} row_set {i}: {e}"))?;
            if rows.iter().any(|r| r.key == key) {
                return Err(format!(
                    "chunk {chunk}: key {key} is addressed by both \"rows\" and \"row_sets\""
                ));
            }
            if row_sets.iter().any(|s| s.key == key) {
                return Err(format!(
                    "chunk {chunk}: key {key} appears in \"row_sets\" twice"
                ));
            }
            row_sets.push(set);
        }
        let mut append_rows = Vec::with_capacity(appends_json.len());
        for (i, row) in appends_json.iter().enumerate() {
            append_rows.push(
                parse_row(spec, i, row, width, None)
                    .map_err(|e| format!("chunk {chunk} append row {i}: {e}"))?,
            );
        }
        let mut outline_sets: Vec<OutlineSet> = Vec::with_capacity(outlines_json.len());
        for (i, set) in outlines_json.iter().enumerate() {
            let (set, key) = parse_outline_set(spec, spec.id, i, set, width)
                .map_err(|e| format!("chunk {chunk} outline_set {i}: {e}"))?;
            if rows.iter().any(|r| r.key == key) || row_sets.iter().any(|s| s.key == key) {
                return Err(format!(
                    "chunk {chunk}: key {key} is addressed by both a fixed-row form and \
                     \"outline_sets\""
                ));
            }
            if outline_sets.iter().any(|s| s.key == key) {
                return Err(format!(
                    "chunk {chunk}: key {key} appears in \"outline_sets\" twice"
                ));
            }
            outline_sets.push(set);
        }
        Ok(TextOverlay {
            chunk,
            rows,
            row_sets,
            append_rows,
            outline_sets,
        })
    }
}

/// Parse one `row_sets` entry; returns the set and its key.
fn parse_row_set(
    spec: &TableSpec,
    chunk: u16,
    index: usize,
    set: &serde_json::Value,
    width: crate::KeyWidth,
) -> Result<(RowSet, u64), String> {
    let _ = index;
    if spec.layout != fields::Layout::Fixed {
        return Err(format!(
            "chunk {chunk} ({}) has variable-length records; a row set would drop the points it \
             does not describe",
            spec.name
        ));
    }
    let object = set
        .as_object()
        .ok_or_else(|| "a row set must be an object".to_string())?;
    let key = object
        .get("key")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "the row set has no integer \"key\"".to_string())?;
    check_key_range(chunk, key, width)?;
    let rows_json = object
        .get("rows")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "the row set has no \"rows\" array".to_string())?;
    if rows_json.len() > MAX_OVERLAY_ROWS {
        return Err(format!(
            "the row set has {} rows; the maximum is {MAX_OVERLAY_ROWS}",
            rows_json.len()
        ));
    }
    let mut rows = Vec::with_capacity(rows_json.len());
    for (i, row) in rows_json.iter().enumerate() {
        rows.push(parse_row(spec, i, row, width, Some(key)).map_err(|e| format!("row {i}: {e}"))?);
    }
    Ok((RowSet { key, rows }, key))
}

/// Parse one `outline_sets` entry. The header goes through the ordinary field validator; the
/// points are validated separately because their count is the variable record's length.
fn parse_outline_set(
    spec: &TableSpec,
    chunk: u16,
    index: usize,
    set: &serde_json::Value,
    width: crate::KeyWidth,
) -> Result<(OutlineSet, u64), String> {
    let _ = index;
    if spec.layout != fields::Layout::OutlinePoints {
        return Err(format!(
            "chunk {chunk} ({}) has fixed-size records; it has no outline points",
            spec.name
        ));
    }
    let object = set
        .as_object()
        .ok_or_else(|| "an outline set must be an object".to_string())?;
    let key = object
        .get("key")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "the outline set has no integer \"key\"".to_string())?;
    check_key_range(chunk, key, width)?;
    let rows_json = object
        .get("rows")
        .and_then(serde_json::Value::as_array)
        .ok_or_else(|| "the outline set has no \"rows\" array".to_string())?;
    if rows_json.len() > MAX_OUTLINES {
        return Err(format!(
            "the outline set has {} polygons; the maximum is {MAX_OUTLINES}",
            rows_json.len()
        ));
    }
    let mut rows = Vec::with_capacity(rows_json.len());
    let mut seen = [false; MAX_OUTLINES];
    for (i, row) in rows_json.iter().enumerate() {
        let header =
            parse_row(spec, i, row, width, Some(key)).map_err(|e| format!("row {i}: {e}"))?;
        if header.fields.iter().any(|f| f.field == "Count") {
            return Err(format!(
                "row {i}: \"Count\" is derived from points and may not be set"
            ));
        }
        let outline = header
            .fields
            .iter()
            .find(|f| f.field == "OutlineID")
            .and_then(|f| match f.value {
                FieldValue::Int(n) => u8::try_from(n).ok(),
                _ => None,
            })
            .ok_or_else(|| {
                format!("row {i}: \"OutlineID\" must be an integer in 1..={MAX_OUTLINES}")
            })?;
        let slot = usize::from(outline.wrapping_sub(1));
        if slot >= MAX_OUTLINES {
            return Err(format!(
                "row {i}: OutlineID {outline} is outside 1..={MAX_OUTLINES}"
            ));
        }
        if seen.get(slot).copied().unwrap_or(true) {
            return Err(format!("row {i}: OutlineID {outline} appears twice"));
        }
        if let Some(flag) = seen.get_mut(slot) {
            *flag = true;
        }
        if let Some(shadow) = header.fields.iter().find(|f| f.field == "bCastShadow") {
            let valid = matches!(shadow.value, FieldValue::Int(0 | 1));
            if !valid {
                return Err(format!("row {i}: \"bCastShadow\" must be 0 or 1"));
            }
        }
        let points_json = row
            .get("points")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| format!("row {i}: \"points\" must be an array"))?;
        if points_json.len() < 3 || points_json.len() > MAX_OUTLINE_POINTS {
            return Err(format!(
                "row {i}: {} points; the range is 3..={MAX_OUTLINE_POINTS}",
                points_json.len()
            ));
        }
        let mut points = Vec::with_capacity(points_json.len());
        for (p, point) in points_json.iter().enumerate() {
            let pair = point
                .as_array()
                .ok_or_else(|| format!("row {i} point {p}: expected [x, y]"))?;
            if pair.len() != 2 {
                return Err(format!("row {i} point {p}: expected exactly [x, y]"));
            }
            let coordinate = |axis: usize| -> Result<i16, String> {
                let n = pair
                    .get(axis)
                    .and_then(serde_json::Value::as_i64)
                    .ok_or_else(|| {
                        format!("row {i} point {p}: coordinate {axis} is not an integer")
                    })?;
                i16::try_from(n).map_err(|_| {
                    format!("row {i} point {p}: coordinate {n} is outside -32768..=32767")
                })
            };
            points.push((coordinate(0)?, coordinate(1)?));
        }
        rows.push(OutlineRow { header, points });
    }
    Ok((OutlineSet { key, rows }, key))
}

/// Check a row key against the chunk's identity width.
fn check_key_range(chunk: u16, key: u64, width: crate::KeyWidth) -> Result<(), String> {
    let max = match width {
        crate::KeyWidth::U8 => u64::from(u8::MAX),
        crate::KeyWidth::U16 => u64::from(u16::MAX),
        crate::KeyWidth::U32 => u64::from(u32::MAX),
    };
    if key > max {
        return Err(format!(
            "key {key} is outside the chunk's {} key range 0..={max}",
            width_name(width)
        ));
    }
    let _ = chunk;
    Ok(())
}

fn parse_row(
    spec: &TableSpec,
    index: usize,
    row: &serde_json::Value,
    width: crate::KeyWidth,
    set_key: Option<u64>,
) -> Result<OverlayRow, String> {
    let _ = index;
    let object = row
        .as_object()
        .ok_or_else(|| "a row must be an object".to_string())?;
    let key = match (object.get("key"), set_key) {
        (Some(value), _) => {
            let key = value
                .as_u64()
                .ok_or_else(|| "the row has no integer \"key\"".to_string())?;
            check_key_range(spec.id, key, width)?;
            if let Some(set_key) = set_key {
                if key != set_key {
                    return Err(format!(
                        "the row names key {key}, but its set's key is {set_key}"
                    ));
                }
            }
            key
        }
        (None, Some(set_key)) => set_key,
        (None, None) => return Err("the row has no integer \"key\"".to_string()),
    };
    let fields_json = object
        .get("fields")
        .and_then(serde_json::Value::as_object)
        .ok_or_else(|| "the row has no \"fields\" object".to_string())?;
    // A per-row write must name a field (an empty row would have nothing to say); a row of a
    // row set may be empty, because the row's existence under the key is the content.
    if fields_json.is_empty() && set_key.is_none() {
        return Err("the row sets no field".to_string());
    }
    // A text row's strings are stored in its language's code page (`sf_data::language`): the
    // row names its language. A row that names none, or holds a character its page lacks (the
    // editor before 0.2.1 read every language's bytes as Windows-1252 and wrote them back so), is
    // written as Windows-1252, a character that page lacks too as its numeric reference: a mod
    // made before this rule loads as it did, and its letters come out right.
    let language = fields_json
        .iter()
        .find(|(name, _)| {
            name.eq_ignore_ascii_case("Language") || name.eq_ignore_ascii_case("LanguageID")
        })
        .and_then(|(_, value)| value.as_u64())
        .and_then(|l| u8::try_from(l).ok());
    let mut sets: Vec<FieldSet> = Vec::with_capacity(fields_json.len());
    for (name, value) in fields_json {
        let declared = spec
            .fields
            .iter()
            .chain(spec.alt_fields.iter())
            .find(|f| {
                f.name.eq_ignore_ascii_case(name)
                    || f.aliases.iter().any(|a| a.eq_ignore_ascii_case(name))
            })
            .ok_or_else(|| format!("chunk {} ({}) has no field {name:?}", spec.id, spec.name))?;
        if sets.iter().any(|s| s.field == declared.name) {
            return Err(format!("field {:?} is set twice", declared.name));
        }
        let value = parse_value(declared.kind, value, language)
            .map_err(|e| format!("field {:?}: {e}", declared.name))?;
        sets.push(FieldSet {
            field: declared.name,
            value,
        });
    }
    Ok(OverlayRow { key, fields: sets })
}

fn width_name(width: crate::KeyWidth) -> &'static str {
    match width {
        crate::KeyWidth::U8 => "u8",
        crate::KeyWidth::U16 => "u16",
        crate::KeyWidth::U32 => "u32",
    }
}

/// Validate a JSON value against a field's kind and encode it.
fn parse_value(
    kind: Kind,
    value: &serde_json::Value,
    language: Option<u8>,
) -> Result<FieldValue, String> {
    let int_in = |min: i64, max: i64| -> Result<i64, String> {
        let n = value
            .as_i64()
            .ok_or_else(|| format!("expected an integer, got {value}"))?;
        if n < min || n > max {
            return Err(format!("{n} is outside {min}..={max}"));
        }
        Ok(n)
    };
    match kind {
        Kind::U8 => int_in(0, i64::from(u8::MAX)).map(FieldValue::Int),
        Kind::I8 => int_in(i64::from(i8::MIN), i64::from(i8::MAX)).map(FieldValue::Int),
        Kind::U16 => int_in(0, i64::from(u16::MAX)).map(FieldValue::Int),
        Kind::I16 => int_in(i64::from(i16::MIN), i64::from(i16::MAX)).map(FieldValue::Int),
        Kind::U32 => int_in(0, i64::from(u32::MAX)).map(FieldValue::Int),
        Kind::I32 => int_in(i64::from(i32::MIN), i64::from(i32::MAX)).map(FieldValue::Int),
        Kind::F32 => {
            let n = value
                .as_f64()
                .ok_or_else(|| format!("expected a number, got {value}"))?;
            let narrowed = n as f32;
            if !narrowed.is_finite() {
                return Err(format!("{n} is not a finite f32"));
            }
            Ok(FieldValue::Float(narrowed))
        }
        Kind::Str(len) => parse_str_value(len, value, language),
        Kind::Raw(len) => {
            let text = value
                .as_str()
                .ok_or_else(|| format!("expected a hex string, got {value}"))?;
            let bytes = unhex(text)?;
            if bytes.len() != len {
                return Err(format!(
                    "{} bytes of hex; the field holds exactly {len}",
                    bytes.len()
                ));
            }
            Ok(FieldValue::Bytes(bytes))
        }
    }
}

/// A `Str` field's value: a literal string, or an object naming a row of the install's text
/// table (RESTORE-02-35). Both are validated here; the reference is *resolved* only when the
/// overlay is applied, against the baseline database - parse has no database.
fn parse_str_value(
    len: usize,
    value: &serde_json::Value,
    language: Option<u8>,
) -> Result<FieldValue, String> {
    if let Some(object) = value.as_object() {
        let mut id = None;
        let mut override_language = None;
        let mut prefix = None;
        let mut suffix = None;
        let mut lower_first = false;
        for (key, entry) in object {
            match key.as_str() {
                "install_text" => {
                    let n = entry.as_u64().ok_or_else(|| {
                        format!("\"install_text\" is not an integer, got {entry}")
                    })?;
                    id = Some(u16::try_from(n).map_err(|_| {
                        format!(
                            "\"install_text\" {n} is outside the text table's id range 0..={}",
                            u16::MAX
                        )
                    })?);
                }
                "language" => {
                    let n = entry
                        .as_u64()
                        .ok_or_else(|| format!("\"language\" is not an integer, got {entry}"))?;
                    let n = u8::try_from(n)
                        .map_err(|_| format!("\"language\" {n} is outside 0..={}", u8::MAX))?;
                    if sf_data::language::language(n).is_none() {
                        return Err(format!(
                            "\"language\" {n} is not a language of the text table"
                        ));
                    }
                    override_language = Some(n);
                }
                "prefix" | "suffix" => {
                    let text = entry
                        .as_str()
                        .ok_or_else(|| format!("expected a string for \"{key}\", got {entry}"))?;
                    if text.is_empty() {
                        return Err(format!("\"{key}\" is empty; leave it out instead"));
                    }
                    if key == "prefix" {
                        prefix = Some(text.to_string());
                    } else {
                        suffix = Some(text.to_string());
                    }
                }
                "lower_first" => {
                    lower_first = entry
                        .as_bool()
                        .ok_or_else(|| format!("\"lower_first\" is not a bool, got {entry}"))?;
                }
                other => {
                    return Err(format!(
                        "unknown key {other:?}; an install text reference \
                    holds \"install_text\", and optionally \"language\", \"prefix\", \"suffix\", \
                    \"lower_first\""
                    ))
                }
            }
        }
        let id = id.ok_or_else(|| {
            "an install text reference holds \"install_text\": the text row's id".to_string()
        })?;
        return Ok(FieldValue::InstallText {
            id,
            language: override_language,
            prefix,
            suffix,
            lower_first,
        });
    }
    let text = value
        .as_str()
        .ok_or_else(|| format!("expected a string, got {value}"))?;
    encode_text_value(text, len, language).map(FieldValue::Text)
}

/// Encode a Unicode text into `language`'s code page (the row's own language, else Windows-1252,
/// the page the pre-LANG-01 mods were written in) and pad it to the field's width.
fn encode_text_value(text: &str, len: usize, language: Option<u8>) -> Result<Vec<u8>, String> {
    let code_page =
        sf_data::language::encoding(language.unwrap_or(sf_data::language::ENGLISH)).name();
    let encoded = language
        .and_then(|language| sf_data::language::encode_text(text, language))
        .unwrap_or_else(|| encoding_rs::WINDOWS_1252.encode(text).0.into_owned());
    if encoded.len() > len {
        return Err(format!(
            "{text:?} is {} bytes in {code_page}; the field holds {len}",
            encoded.len()
        ));
    }
    let mut bytes = vec![0u8; len];
    for (dst, src) in bytes.iter_mut().zip(encoded.iter()) {
        *dst = *src;
    }
    Ok(bytes)
}

fn unhex(text: &str) -> Result<Vec<u8>, String> {
    let bytes = text.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err("odd-length hex".to_string());
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks(2) {
        let hi = pair
            .first()
            .and_then(|b| (*b as char).to_digit(16))
            .ok_or_else(|| "bad hex digit".to_string())?;
        let lo = pair
            .get(1)
            .and_then(|b| (*b as char).to_digit(16))
            .ok_or_else(|| "bad hex digit".to_string())?;
        out.push((hi * 16 + lo) as u8);
    }
    Ok(out)
}

/// Where a declared field sits in a record, from the chunk's schema in byte order.
fn field_span(chunk: u16, field: &str) -> Option<(usize, Kind)> {
    let spec = fields::spec(chunk)?;
    let mut off = 0usize;
    for decl in spec.fields {
        if decl.name == field {
            return Some((off, decl.kind));
        }
        off = off.saturating_add(decl.kind.size());
    }
    None
}

/// Write one validated value into a record at `off`, in the field's own width. An
/// `install_text` reference never reaches here: the merge resolves every reference into a
/// concrete text before it applies an overlay.
fn write_value(raw: &mut [u8], off: usize, kind: Kind, value: &FieldValue) -> R<()> {
    let bytes: Vec<u8> = match value {
        FieldValue::Int(n) => {
            let le = n.to_le_bytes();
            le.get(..kind.size())
                .map(<[u8]>::to_vec)
                .unwrap_or_default()
        }
        FieldValue::Float(f) => f.to_le_bytes().to_vec(),
        FieldValue::Text(b) | FieldValue::Bytes(b) => b.clone(),
        FieldValue::InstallText { id, .. } => {
            return Err(Error::new(ErrorKind::Internal).context(format!(
                "install text row {id} was not resolved before the overlay was applied"
            )));
        }
    };
    let end = off
        .checked_add(bytes.len())
        .ok_or_else(|| Error::new(ErrorKind::Internal).context("field offset overflow"))?;
    let dst = raw
        .get_mut(off..end)
        .ok_or_else(|| Error::new(ErrorKind::Schema).context("field outside the record"))?;
    for (d, s) in dst.iter_mut().zip(bytes.iter()) {
        *d = *s;
    }
    Ok(())
}

/// One mod that wrote a row, and the fields it set.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowWriter {
    /// The mod's id.
    pub mod_id: String,
    /// The fields that mod set on the row, sorted.
    pub fields: Vec<String>,
    /// Whether the mod replaced the key's rows as a set rather than naming fields on one row.
    /// Both fixed `row_sets` and variable `outline_sets` set this.
    pub row_set: bool,
}

/// One row two or more enabled mods write: the later one's values are the ones that survive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RowConflict {
    /// The chunk, and its name.
    pub chunk: u16,
    pub chunk_name: String,
    /// The row's identity value.
    pub key: u64,
    /// Whether the baseline had this row (a field override) or not (the mods added it).
    pub base_row: bool,
    /// Every mod that wrote the row, in load order; the last one wins.
    pub writers: Vec<RowWriter>,
    /// The fields more than one mod set — the ones the winner's value replaced.
    pub contested_fields: Vec<String>,
}

impl RowConflict {
    /// The mod whose values survive.
    pub fn winner(&self) -> Option<&str> {
        self.writers.last().map(|w| w.mod_id.as_str())
    }
}

/// One mod's text overlay contribution.
#[derive(Clone, Debug, PartialEq)]
pub struct ModOverlay {
    /// The mod's id (the manifest's).
    pub mod_id: String,
    /// The overlays it carries, in file order.
    pub overlays: Vec<TextOverlay>,
}

/// What the text merge did, per chunk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OverlayChunkDelta {
    pub chunk: u16,
    pub chunk_name: String,
    /// Rows the baseline had, before any overlay.
    pub base_rows: usize,
    /// Distinct rows at least one overlay wrote.
    pub rows_written: usize,
    /// Baseline rows no overlay wrote (their bytes are the baseline's).
    pub rows_untouched: usize,
    /// Rows no overlay wrote and the baseline did not have either.
    pub rows_added: usize,
    /// Distinct fields at least one overlay set, across all rows.
    pub fields_written: usize,
}

/// The merged text database plus what the merge did.
#[derive(Clone, Debug)]
pub struct TextMergeReport {
    /// The merged database, ready for the binary overlay or the game.
    pub database: Database,
    /// One row per chunk an overlay touched, ascending by chunk id.
    pub chunks: Vec<OverlayChunkDelta>,
    /// Every row more than one mod wrote, in chunk then key order.
    pub conflicts: Vec<RowConflict>,
    /// Distinct rows written, across all chunks.
    pub rows_written: usize,
    /// Rows appended because the baseline had no such key.
    pub rows_added: usize,
    /// The rule in one line, so a report never travels without it.
    pub rule: &'static str,
}

/// The rule string carried on every text merge report.
pub const TEXT_MERGE_RULE: &str = "text overlays apply in load order, the later mod wins; a row is addressed by the \
chunk's declared integer identity field and a change by the field's name from sf-data's field map; a field a later \
overlay names replaces the earlier value, a field it does not name keeps it (per-row, per-field); a row the baseline \
does not have is appended; the baseline is the install/corpus database, and no list means no mods";

/// What one row's writers recorded.
struct RowState {
    /// The mods that wrote this row, in load order, with the fields each set and whether it
    /// wrote the key as a row set.
    writers: Vec<(String, Vec<String>, bool)>,
    /// The distinct fields written into the record.
    fields: BTreeMap<String, ()>,
}

/// The install's text rows a merge's references read: `(text id, language) -> text`, lifted from
/// the baseline database before the first overlay applies. Only the referenced ids are lifted
/// (the table has tens of thousands of rows); the map is empty when no overlay refers.
struct InstallTexts(BTreeMap<(u16, u8), String>);

/// Lift the texts every `install_text` reference of `mods` reads, from `database`'s own chunk
/// 2016 - the baseline, before any overlay of any mod is applied, so a reference never reads a
/// mod's change of the install's table (RESTORE-02-35).
fn install_texts(database: &Database, mods: &[ModOverlay]) -> R<InstallTexts> {
    let mut ids: BTreeSet<u16> = BTreeSet::new();
    for overlay_mod in mods {
        for overlay in &overlay_mod.overlays {
            for row in overlay.rows.iter().chain(&overlay.append_rows) {
                collect_refs(std::slice::from_ref(row), &mut ids);
            }
            for set in &overlay.row_sets {
                collect_refs(&set.rows, &mut ids);
            }
            for set in &overlay.outline_sets {
                for row in &set.rows {
                    collect_refs(std::slice::from_ref(&row.header), &mut ids);
                }
            }
        }
    }
    if ids.is_empty() {
        return Ok(InstallTexts(BTreeMap::new()));
    }
    let Some(table) = database.table(2016) else {
        return Err(Error::new(ErrorKind::Schema).context(
            "an overlay names an install text row, but the database has no text table (chunk 2016)",
        ));
    };
    let mut out = BTreeMap::new();
    for record in table.iter() {
        let Some(id) = record.u16("ID") else {
            continue;
        };
        if !ids.contains(&id) {
            continue;
        }
        let language = record.u8("Language").unwrap_or(sf_data::language::ENGLISH);
        if let Some(text) = record.text_in("String", language) {
            out.entry((id, language)).or_insert(text);
        }
    }
    Ok(InstallTexts(out))
}

impl InstallTexts {
    /// Row `id`'s text in `language`; a language the install lacks reads English, then German,
    /// then any other it has, so an install with fewer languages still loads.
    fn get(&self, id: u16, language: u8) -> Option<&String> {
        [language, sf_data::language::ENGLISH, GERMAN]
            .iter()
            .find_map(|l| self.0.get(&(id, *l)))
            .or_else(|| {
                self.0
                    .range((id, 0)..=(id, u8::MAX))
                    .next()
                    .map(|(_, text)| text)
            })
    }
}

/// The text table's German rows, the most complete set after English (LANG-01).
const GERMAN: u8 = 0;

/// Every install text row a set's rows' `Str` fields name.
fn collect_refs(rows: &[OverlayRow], ids: &mut BTreeSet<u16>) {
    for row in rows {
        for set in &row.fields {
            if let FieldValue::InstallText { id, .. } = &set.value {
                ids.insert(*id);
            }
        }
    }
}

/// The language one overlay row's text fields are written in (its `Language` field, else
/// English - the same default the literal form reads).
fn row_language(row: &OverlayRow) -> Option<u8> {
    row.fields
        .iter()
        .find(|set| set.field == "Language")
        .and_then(|set| match set.value {
            FieldValue::Int(n) => u8::try_from(n).ok(),
            _ => None,
        })
}

/// Resolve every `install_text` reference of `rows` into the concrete text, against `texts`.
/// The value a player sees is the install row's text in the named language - the overlay row's
/// own when the reference names none - with the reference's own prefix and suffix around it,
/// encoded in the row's language like a literal string. A row the install lacks is an error that
/// names the mod, the file, the row and the field - never a silent empty string.
fn resolve_rows<'a>(
    rows: impl IntoIterator<Item = &'a mut OverlayRow>,
    chunk: u16,
    mod_id: &str,
    texts: &InstallTexts,
) -> R<()> {
    let file = TextOverlay::file_name(chunk);
    let spec = fields::spec(chunk).ok_or_else(|| {
        Error::new(ErrorKind::Schema).context(format!("chunk {chunk}: no field map"))
    })?;
    for row in rows {
        let language = row_language(row);
        for set in &mut row.fields {
            let FieldValue::InstallText {
                id,
                language: override_language,
                prefix,
                suffix,
                lower_first,
            } = &set.value
            else {
                continue;
            };
            let (id, override_language, prefix, suffix, lower_first) = (
                *id,
                *override_language,
                prefix.clone(),
                suffix.clone(),
                *lower_first,
            );
            let length = match spec
                .fields
                .iter()
                .chain(spec.alt_fields.iter())
                .find(|f| f.name == set.field)
                .map(|declared| declared.kind)
            {
                Some(Kind::Str(len)) => len,
                _ => 0,
            };
            let lookup = override_language
                .or(language)
                .unwrap_or(sf_data::language::ENGLISH);
            let resolved = texts.get(id, lookup).ok_or_else(|| {
                Error::new(ErrorKind::Schema).context(format!(
                    "{mod_id}/{file}: key {}: field {}: the install's text table has no row {id}",
                    row.key, set.field
                ))
            })?;
            let mut composed = String::with_capacity(resolved.len() + 16);
            if lower_first {
                let mut chars = resolved.chars();
                if let Some(first) = chars.next() {
                    composed.extend(first.to_lowercase());
                }
                composed.push_str(chars.as_str());
            } else {
                composed.push_str(resolved);
            }
            if let Some(prefix) = &prefix {
                composed.insert_str(0, prefix);
            }
            if let Some(suffix) = &suffix {
                composed.push_str(suffix);
            }
            let encoded = encode_text_value(&composed, length, language).map_err(|e| {
                Error::new(ErrorKind::Schema).context(format!(
                    "{mod_id}/{file}: key {}: field {}: {e}",
                    row.key, set.field
                ))
            })?;
            set.value = FieldValue::Text(encoded);
        }
    }
    Ok(())
}

/// Compose the text overlays over `base` in load order and return the merged database.
///
/// `base` is consumed and returned merged. An overlay that names a chunk with no field map, a
/// field the schema does not declare, or a value out of its field's range is an error naming
/// the chunk, the row and the field — never a silent no-op.
pub fn merge_text_overlays(base: Database, mods: &[ModOverlay]) -> R<TextMergeReport> {
    let mut database = base;
    // The references resolve against the baseline, before any overlay is applied; the pass
    // replaces them with the concrete text in place, so the apply steps stay as they were.
    let texts = install_texts(&database, mods)?;
    let mut mods = mods.to_vec();
    for overlay_mod in &mut mods {
        for overlay in &mut overlay_mod.overlays {
            resolve_rows(
                &mut overlay.rows,
                overlay.chunk,
                &overlay_mod.mod_id,
                &texts,
            )?;
            for set in &mut overlay.row_sets {
                resolve_rows(&mut set.rows, overlay.chunk, &overlay_mod.mod_id, &texts)?;
            }
            resolve_rows(
                &mut overlay.append_rows,
                overlay.chunk,
                &overlay_mod.mod_id,
                &texts,
            )?;
            for set in &mut overlay.outline_sets {
                let headers = set.rows.iter_mut().map(|row| &mut row.header);
                resolve_rows(headers, overlay.chunk, &overlay_mod.mod_id, &texts)?;
            }
        }
    }
    let mut written: BTreeMap<(u16, u64), RowState> = BTreeMap::new();
    let mut base_rows: BTreeMap<u16, usize> = BTreeMap::new();
    for table in &database.tables {
        base_rows.insert(table.id, table.len());
    }
    let mut touched: BTreeMap<u16, ()> = BTreeMap::new();

    for overlay_mod in mods {
        for overlay in &overlay_mod.overlays {
            let chunk = overlay.chunk;
            let spec = fields::spec(chunk).ok_or_else(|| {
                Error::new(ErrorKind::Schema).context(format!("chunk {chunk}: no field map"))
            })?;
            let Some((_, width)) = crate::identity_key(chunk) else {
                return Err(Error::new(ErrorKind::Schema)
                    .context(format!("chunk {chunk}: no integer identity field")));
            };
            touched.insert(chunk, ());
            let position = database.tables.iter().position(|t| t.id == chunk);
            let mut table = match position {
                Some(i) => database.tables.remove(i),
                None => empty_table(spec),
            };
            apply_rows(
                &mut table,
                overlay,
                width,
                &overlay_mod.mod_id,
                &mut written,
            )?;
            apply_row_sets(
                &mut table,
                overlay,
                width,
                &overlay_mod.mod_id,
                &mut written,
            )?;
            apply_append_rows(&mut table, overlay, width)?;
            apply_outline_sets(
                &mut table,
                overlay,
                width,
                &overlay_mod.mod_id,
                &mut written,
            )?;
            match position {
                Some(i) => database.tables.insert(i, table),
                None => database.tables.push(table),
            }
        }
    }

    let mut chunks = Vec::with_capacity(touched.len());
    for chunk in touched.keys().copied() {
        let chunk_name = fields::spec(chunk)
            .map(|s| s.name.to_string())
            .unwrap_or_default();
        let base_count = base_rows.get(&chunk).copied().unwrap_or(0);
        let mut rows = 0usize;
        let mut fields: BTreeMap<String, ()> = BTreeMap::new();
        for ((c, _), state) in written.range((chunk, 0)..=(chunk, u64::MAX)) {
            if *c != chunk {
                continue;
            }
            rows = rows.saturating_add(1);
            for f in state.fields.keys() {
                fields.insert(f.clone(), ());
            }
        }
        let merged_len = database.table(chunk).map(Table::len).unwrap_or(0);
        let added = merged_len.saturating_sub(base_count);
        chunks.push(OverlayChunkDelta {
            chunk,
            chunk_name,
            base_rows: base_count,
            rows_written: rows,
            rows_untouched: base_count.saturating_sub(rows),
            rows_added: added,
            fields_written: fields.len(),
        });
    }

    let mut conflicts: Vec<RowConflict> = Vec::new();
    for ((chunk, key), state) in &written {
        if state.writers.len() < 2 {
            continue;
        }
        let any_row_set = state.writers.iter().any(|w| w.2);
        let mut contested: Vec<String> = Vec::new();
        for (i, (_, fields, _)) in state.writers.iter().enumerate() {
            for later in state.writers.iter().skip(i + 1) {
                for f in fields {
                    // A row set replaces the whole set, so every field an earlier writer set
                    // was overwritten, not only the ones both named.
                    if (any_row_set || later.1.contains(f)) && !contested.contains(f) {
                        contested.push(f.clone());
                    }
                }
            }
        }
        contested.sort();
        conflicts.push(RowConflict {
            chunk: *chunk,
            chunk_name: fields::spec(*chunk)
                .map(|s| s.name.to_string())
                .unwrap_or_default(),
            key: *key,
            base_row: base_rows.get(chunk).copied().unwrap_or(0) > 0,
            writers: state
                .writers
                .iter()
                .map(|(id, fields, row_set)| RowWriter {
                    mod_id: id.clone(),
                    fields: fields.clone(),
                    row_set: *row_set,
                })
                .collect(),
            contested_fields: contested,
        });
    }

    let rows_written = written.len();
    let rows_added = chunks.iter().map(|c| c.rows_added).sum::<usize>();

    Ok(TextMergeReport {
        database,
        chunks,
        conflicts,
        rows_written,
        rows_added,
        rule: TEXT_MERGE_RULE,
    })
}

fn empty_table(spec: &TableSpec) -> Table {
    Table {
        id: spec.id,
        name: spec.name.to_string(),
        chunk_version: 0,
        chunk_flags: 0,
        record_size: spec.record_size as usize,
        variant: 0,
        records: Vec::new(),
        trailing: Vec::new(),
    }
}

fn apply_rows(
    table: &mut Table,
    overlay: &TextOverlay,
    width: crate::KeyWidth,
    mod_id: &str,
    written: &mut BTreeMap<(u16, u64), RowState>,
) -> R<()> {
    let chunk = overlay.chunk;
    for row in &overlay.rows {
        let mut names: Vec<String> = row.fields.iter().map(|f| f.field.to_string()).collect();
        names.sort();
        names.dedup();
        let entry = written.entry((chunk, row.key)).or_insert_with(|| RowState {
            writers: Vec::new(),
            fields: BTreeMap::new(),
        });
        entry.writers.push((mod_id.to_string(), names, false));
        for f in &row.fields {
            entry.fields.insert(f.field.to_string(), ());
        }

        let found = table
            .records
            .iter()
            .position(|r| r.bytes().get(..width.bytes()).map(le_u64) == Some(row.key));
        let index = match found {
            Some(i) => i,
            None => {
                let mut raw = vec![0u8; table.record_size.max(width.bytes())];
                let le = row.key.to_le_bytes();
                let key_bytes = le.get(..width.bytes()).unwrap_or(&le);
                for (d, s) in raw.iter_mut().zip(key_bytes.iter()) {
                    *d = *s;
                }
                let decl = fields::spec(chunk).map(|s| s.fields).unwrap_or(&[]);
                table
                    .records
                    .push(Record::from_raw(table.records.len(), raw, decl));
                table.records.len().saturating_sub(1)
            }
        };
        let Some(record) = table.records.get_mut(index) else {
            continue;
        };
        let raw = record.bytes_mut();
        for set in &row.fields {
            let (off, kind) = field_span(chunk, set.field).ok_or_else(|| {
                Error::new(ErrorKind::Schema)
                    .context(format!("chunk {chunk}: no field {:?}", set.field))
            })?;
            write_value(raw, off, kind, &set.value).map_err(|e| {
                e.context(format!("chunk {chunk} key {} field {}", row.key, set.field))
            })?;
        }
    }
    Ok(())
}

/// Apply the overlay's row sets: every record of a key is replaced by the set's rows, at the
/// position of the first one removed. An empty set removes every row of the key.
fn apply_row_sets(
    table: &mut Table,
    overlay: &TextOverlay,
    width: crate::KeyWidth,
    mod_id: &str,
    written: &mut BTreeMap<(u16, u64), RowState>,
) -> R<()> {
    let chunk = overlay.chunk;
    let decl = fields::spec(chunk).map(|s| s.fields).unwrap_or(&[]);
    for set in &overlay.row_sets {
        let mut names: Vec<String> = set
            .rows
            .iter()
            .flat_map(|row| row.fields.iter().map(|f| f.field.to_string()))
            .collect();
        names.sort();
        names.dedup();
        let entry = written.entry((chunk, set.key)).or_insert_with(|| RowState {
            writers: Vec::new(),
            fields: BTreeMap::new(),
        });
        entry
            .writers
            .push((mod_id.to_string(), names.clone(), true));
        for name in names {
            entry.fields.insert(name, ());
        }

        let mut replaced: Vec<usize> = table
            .records
            .iter()
            .enumerate()
            .filter(|(_, r)| r.bytes().get(..width.bytes()).map(le_u64) == Some(set.key))
            .map(|(i, _)| i)
            .collect();
        let start = replaced.first().copied().unwrap_or(table.records.len());
        for at in replaced.drain(..).rev() {
            table.records.remove(at);
        }

        let mut fresh: Vec<Record> = Vec::with_capacity(set.rows.len());
        for row in &set.rows {
            let mut raw = vec![0u8; table.record_size.max(width.bytes())];
            let le = set.key.to_le_bytes();
            let key_bytes = le.get(..width.bytes()).unwrap_or(&le);
            for (d, s) in raw.iter_mut().zip(key_bytes.iter()) {
                *d = *s;
            }
            for field in &row.fields {
                let (off, kind) = field_span(chunk, field.field).ok_or_else(|| {
                    Error::new(ErrorKind::Schema)
                        .context(format!("chunk {chunk}: no field {:?}", field.field))
                })?;
                write_value(&mut raw, off, kind, &field.value).map_err(|e| {
                    e.context(format!(
                        "chunk {chunk} key {} row field {}",
                        set.key, field.field
                    ))
                })?;
            }
            fresh.push(Record::from_raw(0, raw, decl));
        }
        let start = start.min(table.records.len());
        for (offset, record) in fresh.into_iter().enumerate() {
            table.records.insert(start + offset, record);
        }
        renumber(table);
    }
    Ok(())
}

/// Apply the overlay's appended rows: each goes after its key's last record (the module doc).
fn apply_append_rows(table: &mut Table, overlay: &TextOverlay, width: crate::KeyWidth) -> R<()> {
    let chunk = overlay.chunk;
    let decl = fields::spec(chunk).map(|s| s.fields).unwrap_or(&[]);
    for row in &overlay.append_rows {
        let mut raw = vec![0u8; table.record_size.max(width.bytes())];
        let le = row.key.to_le_bytes();
        let key_bytes = le.get(..width.bytes()).unwrap_or(&le);
        for (d, s) in raw.iter_mut().zip(key_bytes.iter()) {
            *d = *s;
        }
        for field in &row.fields {
            let (off, kind) = field_span(chunk, field.field).ok_or_else(|| {
                Error::new(ErrorKind::Schema)
                    .context(format!("chunk {chunk}: no field {:?}", field.field))
            })?;
            write_value(&mut raw, off, kind, &field.value).map_err(|e| {
                e.context(format!(
                    "chunk {chunk} key {} appended field {}",
                    row.key, field.field
                ))
            })?;
        }
        let at = table
            .records
            .iter()
            .rposition(|r| r.bytes().get(..width.bytes()).map(le_u64) == Some(row.key))
            .map_or(table.records.len(), |i| i.saturating_add(1))
            .min(table.records.len());
        table.records.insert(at, Record::from_raw(0, raw, decl));
    }
    if !overlay.append_rows.is_empty() {
        renumber(table);
    }
    Ok(())
}

/// Apply the overlay's complete outline sets. A set replaces every variable-length record of its
/// key; the fresh records are decoded through `sf-data` so their `Coords2D` binding has the right
/// per-record length (a plain `Record::from_raw` only binds the fixed header).
fn apply_outline_sets(
    table: &mut Table,
    overlay: &TextOverlay,
    width: crate::KeyWidth,
    mod_id: &str,
    written: &mut BTreeMap<(u16, u64), RowState>,
) -> R<()> {
    let chunk = overlay.chunk;
    for set in &overlay.outline_sets {
        let mut names: Vec<String> = set
            .rows
            .iter()
            .flat_map(|row| row.header.fields.iter().map(|f| f.field.to_string()))
            .collect();
        names.push("points".to_string());
        names.sort();
        names.dedup();
        let entry = written.entry((chunk, set.key)).or_insert_with(|| RowState {
            writers: Vec::new(),
            fields: BTreeMap::new(),
        });
        entry
            .writers
            .push((mod_id.to_string(), names.clone(), true));
        for name in names {
            entry.fields.insert(name, ());
        }

        let mut replaced: Vec<usize> = table
            .records
            .iter()
            .enumerate()
            .filter(|(_, r)| r.bytes().get(..width.bytes()).map(le_u64) == Some(set.key))
            .map(|(i, _)| i)
            .collect();
        let start = replaced.first().copied().unwrap_or(table.records.len());
        for at in replaced.drain(..).rev() {
            table.records.remove(at);
        }

        let mut payload = Vec::new();
        for row in &set.rows {
            let mut raw = vec![0u8; table.record_size.max(width.bytes())];
            let le = set.key.to_le_bytes();
            let key_bytes = le.get(..width.bytes()).unwrap_or(&le);
            for (d, s) in raw.iter_mut().zip(key_bytes.iter()) {
                *d = *s;
            }
            for field in &row.header.fields {
                let (off, kind) = field_span(chunk, field.field).ok_or_else(|| {
                    Error::new(ErrorKind::Schema)
                        .context(format!("chunk {chunk}: no field {:?}", field.field))
                })?;
                write_value(&mut raw, off, kind, &field.value).map_err(|e| {
                    e.context(format!(
                        "chunk {chunk} key {} outline field {}",
                        set.key, field.field
                    ))
                })?;
            }
            let count = u8::try_from(row.points.len()).map_err(|_| {
                Error::new(ErrorKind::Limit).context("outline point count exceeds one byte")
            })?;
            if let Some(slot) = raw.get_mut(4) {
                *slot = count;
            }
            payload.extend_from_slice(&raw);
            for &(x, y) in &row.points {
                payload.extend_from_slice(&x.to_le_bytes());
                payload.extend_from_slice(&y.to_le_bytes());
            }
        }
        let fresh = outline_records(chunk, &payload)?;
        let start = start.min(table.records.len());
        for (offset, record) in fresh.into_iter().enumerate() {
            table.records.insert(start + offset, record);
        }
        renumber(table);
    }
    Ok(())
}

/// Decode complete outline records through the database reader, preserving its variable-length
/// `Coords2D` field binding. The synthetic container has one chunk and no game data.
fn outline_records(chunk: u16, payload: &[u8]) -> R<Vec<Record>> {
    if payload.is_empty() {
        return Ok(Vec::new());
    }
    let mut image = Vec::with_capacity(payload.len().saturating_add(32));
    image.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
    image.extend_from_slice(&2u32.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    image.extend_from_slice(&chunk.to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    image.extend_from_slice(&0u16.to_le_bytes());
    let len = u32::try_from(payload.len())
        .map_err(|_| Error::new(ErrorKind::Limit).context("outline payload exceeds 4 GiB"))?;
    image.extend_from_slice(&len.to_le_bytes());
    image.extend_from_slice(&1u16.to_le_bytes());
    image.extend_from_slice(payload);
    let database = Database::parse(&image)
        .map_err(|e| Error::new(ErrorKind::Schema).context(format!("outline records: {e}")))?;
    Ok(database
        .table(chunk)
        .map(|table| table.records.clone())
        .unwrap_or_default())
}

/// Give every record its position as its index again (a row set inserts and removes records).
fn renumber(table: &mut Table) {
    for (i, record) in table.records.iter_mut().enumerate() {
        record.index = i;
    }
}

fn le_u64(bytes: &[u8]) -> u64 {
    let mut key = 0u64;
    for (i, b) in bytes.iter().enumerate() {
        key |= u64::from(*b) << (8 * i);
    }
    key
}

#[cfg(test)]
mod tests {
    //! The row-set form and the per-row form over one authored database.

    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;

    const UNIT_SPELLS: u16 = 2026;
    const SPELL_LINE_EFFECTS: u16 = 2056;

    /// A ChunkFile v2 image (`GameData.cff`'s container).
    fn cff(chunks: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
        out.extend_from_slice(&2u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        for (id, version, payload) in chunks {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&version.to_le_bytes());
            out.extend_from_slice(payload);
        }
        out
    }

    /// A 5-byte `unit_spells` record: `UnitID u16 @0, Count u8 @2, SpellID u16 @3`.
    fn unit_spell(unit: u16, count: u8, spell: u16) -> Vec<u8> {
        let mut r = vec![0u8; 5];
        r[0..2].copy_from_slice(&unit.to_le_bytes());
        r[2] = count;
        r[3..5].copy_from_slice(&spell.to_le_bytes());
        r
    }

    /// Unit 1 has two spells, unit 2 one.
    fn base_db() -> Database {
        let payload = [
            unit_spell(1, 0, 100),
            unit_spell(1, 1, 200),
            unit_spell(2, 0, 300),
        ]
        .concat();
        Database::parse(&cff(&[(UNIT_SPELLS, 1, payload)])).expect("fixture parses")
    }

    fn merge(base: Database, mod_id: &str, json: &str) -> TextMergeReport {
        let overlay = TextOverlay::parse(UNIT_SPELLS, json.as_bytes()).expect("overlay parses");
        merge_text_overlays(
            base,
            &[ModOverlay {
                mod_id: mod_id.to_string(),
                overlays: vec![overlay],
            }],
        )
        .expect("merge")
    }

    /// The `(Count, SpellID)` pairs of one unit, in record order.
    fn spells_of(db: &Database, unit: u16) -> Vec<(u8, u16)> {
        db.table(UNIT_SPELLS)
            .map(|t| {
                t.iter()
                    .filter(|r| r.u16("UnitID") == Some(unit))
                    .map(|r| (r.u8("Count").unwrap_or(0), r.u16("SpellID").unwrap_or(0)))
                    .collect()
            })
            .unwrap_or_default()
    }

    #[test]
    fn a_row_set_replaces_every_row_of_its_key() {
        let json = r#"{
            "chunk": 2026,
            "row_sets": [
                { "key": 1, "rows": [
                    { "fields": { "Count": 0, "SpellID": 3553 } },
                    { "fields": { "Count": 1, "SpellID": 3600 } },
                    { "fields": { "SpellID": 3601 } }
                ] }
            ]
        }"#;
        let report = merge(base_db(), "new-spells", json);
        assert_eq!(spells_of(&report.database, 1).len(), 3);
        assert_eq!(
            spells_of(&report.database, 1),
            vec![(0, 3553), (1, 3600), (0, 3601)]
        );
        // Unit 2's rows are untouched and keep their position after unit 1's set.
        assert_eq!(spells_of(&report.database, 2), vec![(0, 300)]);
        let records = &report.database.table(UNIT_SPELLS).expect("table").records;
        assert_eq!(records.len(), 4);
        for (i, record) in records.iter().enumerate() {
            assert_eq!(record.index, i);
        }
        assert_eq!(report.rows_written, 1);
        assert!(report.conflicts.is_empty());
        // The baseline is not changed by the merge of a clone.
        assert_eq!(spells_of(&base_db(), 1), vec![(0, 100), (1, 200)]);
    }

    /// LANG-01-3: a row is written in its language's code page; a mod of an older editor, which read
    /// the Russian bytes as Windows-1252, still loads and gets the very bytes it was made from.
    #[test]
    fn a_text_row_is_written_in_its_code_page_and_an_older_mods_row_loads_as_before() {
        let bytes_of = |string: &str| -> Vec<u8> {
            let json = format!(
                r#"{{ "chunk": 2016, "row_sets": [ {{ "key": 9, "rows": [
                    {{ "fields": {{ "Language": 5, "String": "{string}" }} }} ] }} ] }}"#
            );
            let overlay = TextOverlay::parse(2016, json.as_bytes()).expect("overlay parses");
            let row = overlay.row_sets.first().and_then(|s| s.rows.first());
            row.and_then(|r| r.fields.iter().find(|f| f.field == "String"))
                .map(|f| match &f.value {
                    FieldValue::Text(bytes) => bytes.iter().copied().take(4).collect(),
                    other => panic!("{other:?}"),
                })
                .expect("the string")
        };
        let cp1251 = vec![0xd0, 0xe0, 0xf1, 0xe0];
        assert_eq!(bytes_of("\u{420}\u{430}\u{441}\u{430}"), cp1251);
        assert_eq!(bytes_of("\u{d0}\u{e0}\u{f1}\u{e0}"), cp1251);
    }

    #[test]
    fn an_empty_row_set_removes_every_row_of_the_key() {
        let json = r#"{ "chunk": 2026, "row_sets": [ { "key": 1, "rows": [] } ] }"#;
        let report = merge(base_db(), "no-spells", json);
        assert!(spells_of(&report.database, 1).is_empty());
        assert_eq!(spells_of(&report.database, 2), vec![(0, 300)]);
        assert_eq!(report.database.table(UNIT_SPELLS).map(Table::len), Some(1));
    }

    #[test]
    fn an_appended_row_follows_its_keys_last_row_and_leaves_the_others() {
        let set = r#"{ "chunk": 2026, "row_sets": [ { "key": 5000, "rows": [
            { "fields": { "SpellID": 1 } } ] } ] }"#;
        let base = merge(base_db(), "a", set).database;
        let add = r#"{ "chunk": 2026, "append_rows": [
            { "key": 5000, "fields": { "SpellID": 2 } },
            { "key": 7000, "fields": { "SpellID": 3 } },
            { "key": 5000, "fields": { "SpellID": 4 } } ] }"#;
        let merged = merge(base, "b", add);
        let rows: Vec<(u16, u16)> = merged
            .database
            .table(2026)
            .unwrap()
            .iter()
            .map(|r| (r.u16("UnitID").unwrap(), r.u16("SpellID").unwrap()))
            .filter(|(unit, _)| *unit >= 5000)
            .collect();
        assert_eq!(rows, vec![(5000, 1), (5000, 2), (5000, 4), (7000, 3)]);
        assert!(merged.conflicts.is_empty());
    }

    #[test]
    fn a_row_set_appends_a_key_the_baseline_lacks() {
        let json = r#"{ "chunk": 2026, "row_sets": [
            { "key": 9, "rows": [ { "fields": { "SpellID": 42 } } ] }
        ] }"#;
        let report = merge(base_db(), "unit-nine", json);
        assert_eq!(spells_of(&report.database, 9), vec![(0, 42)]);
        assert_eq!(report.rows_added, 1);
    }

    /// A set row may name the identity field; it may also repeat the key.
    #[test]
    fn a_set_row_may_name_the_identity_it_must_match() {
        let ok = r#"{ "chunk": 2026, "row_sets": [
            { "key": 1, "rows": [ { "key": 1, "fields": { "UnitID": 1, "SpellID": 7 } } ] }
        ] }"#;
        let report = merge(base_db(), "ok", ok);
        assert_eq!(spells_of(&report.database, 1), vec![(0, 7)]);

        let bad = r#"{ "chunk": 2026, "row_sets": [
            { "key": 1, "rows": [ { "key": 2, "fields": { "SpellID": 7 } } ] }
        ] }"#;
        let err = TextOverlay::parse(UNIT_SPELLS, bad.as_bytes()).unwrap_err();
        assert!(err.contains("set's key is 1"), "{err}");
    }

    #[test]
    fn a_key_cannot_be_addressed_by_both_forms() {
        let json = r#"{
            "chunk": 2026,
            "rows": [ { "key": 1, "fields": { "SpellID": 5 } } ],
            "row_sets": [ { "key": 1, "rows": [] } ]
        }"#;
        let err = TextOverlay::parse(UNIT_SPELLS, json.as_bytes()).unwrap_err();
        assert!(err.contains("both"), "{err}");
    }

    /// The form the editor wrote before row sets: no `row_sets` member at all.
    #[test]
    fn the_single_row_form_parses_unchanged() {
        let json = br#"{
            "chunk": 2026,
            "rows": [
                { "key": 1, "fields": { "SpellID": 900 } },
                { "key": 3, "fields": { "Count": 0, "SpellID": 901 } }
            ]
        }"#;
        let overlay = TextOverlay::parse(UNIT_SPELLS, json).expect("old form parses");
        assert!(overlay.row_sets.is_empty());
        assert_eq!(overlay.rows.len(), 2);
        let report = merge_text_overlays(
            base_db(),
            &[ModOverlay {
                mod_id: "old".to_string(),
                overlays: vec![overlay],
            }],
        )
        .expect("merge");
        // The per-row write reaches only the first row of the key, as it always did.
        assert_eq!(spells_of(&report.database, 1), vec![(0, 900), (1, 200)]);
        assert_eq!(spells_of(&report.database, 3), vec![(0, 901)]);
    }

    #[test]
    fn a_row_set_conflicts_with_every_other_writer_of_its_key() {
        let first = r#"{ "chunk": 2026, "rows": [ { "key": 1, "fields": { "SpellID": 777 } } ] }"#;
        let second = r#"{ "chunk": 2026, "row_sets": [ { "key": 1, "rows": [ { "fields": { "SpellID": 888 } } ] } ] }"#;
        let a = TextOverlay::parse(UNIT_SPELLS, first.as_bytes()).expect("parse a");
        let b = TextOverlay::parse(UNIT_SPELLS, second.as_bytes()).expect("parse b");
        let report = merge_text_overlays(
            base_db(),
            &[
                ModOverlay {
                    mod_id: "a".to_string(),
                    overlays: vec![a],
                },
                ModOverlay {
                    mod_id: "b".to_string(),
                    overlays: vec![b],
                },
            ],
        )
        .expect("merge");
        assert_eq!(report.conflicts.len(), 1);
        let conflict = &report.conflicts[0];
        assert_eq!(conflict.chunk, UNIT_SPELLS);
        assert_eq!(conflict.key, 1);
        assert_eq!(conflict.winner(), Some("b"));
        assert_eq!(conflict.writers.len(), 2);
        assert!(!conflict.writers[0].row_set);
        assert!(conflict.writers[1].row_set);
        assert_eq!(conflict.contested_fields, vec!["SpellID".to_string()]);
        // The set is the whole truth now: one row, the later mod's spell.
        assert_eq!(spells_of(&report.database, 1), vec![(0, 888)]);
    }

    #[test]
    fn a_row_set_needs_a_fixed_record_layout() {
        // 2030 building_polygon is header + points: a set row would drop the points.
        let json = r#"{ "chunk": 2030, "row_sets": [ { "key": 1, "rows": [] } ] }"#;
        let err = TextOverlay::parse(2030, json.as_bytes()).unwrap_err();
        assert!(err.contains("variable-length"), "{err}");
        let rows = r#"{ "chunk": 2030, "rows": [ { "key": 1, "fields": { "Count": 3 } } ] }"#;
        let err = TextOverlay::parse(2030, rows.as_bytes()).unwrap_err();
        assert!(err.contains("outline_sets"), "{err}");
    }

    fn outline(building: u16, id: u8, shadow: u8, points: &[(i16, i16)]) -> Vec<u8> {
        let mut raw = vec![
            building as u8,
            (building >> 8) as u8,
            id,
            shadow,
            points.len() as u8,
        ];
        for &(x, y) in points {
            raw.extend_from_slice(&x.to_le_bytes());
            raw.extend_from_slice(&y.to_le_bytes());
        }
        raw
    }

    #[test]
    fn an_outline_set_replaces_complete_variable_records_and_keeps_the_points() {
        let triangle = [(-140, -70), (140, -70), (0, 210)];
        let base = Database::parse(&cff(&[(
            2030,
            2,
            [
                outline(1, 1, 0, &triangle),
                outline(1, 2, 1, &triangle),
                outline(2, 1, 0, &triangle),
            ]
            .concat(),
        )]))
        .unwrap();
        let json = r#"{
            "chunk": 2030,
            "outline_sets": [
                { "key": 1, "rows": [
                    { "fields": { "OutlineID": 1, "bCastShadow": 1 },
                      "points": [[-210, -140], [210, -140], [210, 140], [-210, 140]] }
                ] }
            ]
        }"#;
        let overlay = TextOverlay::parse(2030, json.as_bytes()).unwrap();
        assert_eq!(overlay.outline_sets.len(), 1);
        let report = merge_text_overlays(
            base,
            &[ModOverlay {
                mod_id: "hut".into(),
                overlays: vec![overlay],
            }],
        )
        .unwrap();
        let table = report.database.table(2030).unwrap();
        assert_eq!(table.len(), 2, "building 1's two old outlines became one");
        let first = table
            .iter()
            .find(|r| r.u16("BuildingID") == Some(1))
            .unwrap();
        assert_eq!(first.u8("Count"), Some(4));
        assert_eq!(first.u8("bCastShadow"), Some(1));
        assert_eq!(
            first.points(),
            vec![(-210, -140), (210, -140), (210, 140), (-210, 140)]
        );
        assert_eq!(
            table
                .iter()
                .find(|r| r.u16("BuildingID") == Some(2))
                .unwrap()
                .points(),
            triangle.to_vec(),
            "the other building keeps its bytes and point binding"
        );
        assert_eq!(report.rows_written, 1);
        assert!(report.conflicts.is_empty());
    }

    #[test]
    fn an_empty_outline_set_removes_every_polygon_of_its_key() {
        let triangle = [(-140, -70), (140, -70), (0, 210)];
        let base = Database::parse(&cff(&[(2030, 2, outline(7, 1, 0, &triangle))])).unwrap();
        let overlay =
            TextOverlay::parse(2030, br#"{ "outline_sets": [ { "key": 7, "rows": [] } ] }"#)
                .unwrap();
        let report = merge_text_overlays(
            base,
            &[ModOverlay {
                mod_id: "none".into(),
                overlays: vec![overlay],
            }],
        )
        .unwrap();
        assert_eq!(report.database.table(2030).map(Table::len), Some(0));
    }

    #[test]
    fn malformed_outline_sets_are_refused_without_guessing() {
        let cases: &[(&str, &str)] = &[
            (r#"{ "outline_sets": {} }"#, "not an array"),
            (r#"{ "outline_sets": [ { "rows": [] } ] }"#, "no integer"),
            (r#"{ "outline_sets": [ { "key": 1 } ] }"#, "no \"rows\""),
            (
                r#"{ "outline_sets": [ { "key": 1, "rows": [ { "fields": {}, "points": [[0,0],[1,0],[0,1]] } ] } ] }"#,
                "OutlineID",
            ),
            (
                r#"{ "outline_sets": [ { "key": 1, "rows": [ { "fields": { "OutlineID": 0 }, "points": [[0,0],[1,0],[0,1]] } ] } ] }"#,
                "outside",
            ),
            (
                r#"{ "outline_sets": [ { "key": 1, "rows": [ { "fields": { "OutlineID": 1, "Count": 3 }, "points": [[0,0],[1,0],[0,1]] } ] } ] }"#,
                "Count",
            ),
            (
                r#"{ "outline_sets": [ { "key": 1, "rows": [ { "fields": { "OutlineID": 1 }, "points": [[0,0],[1,0]] } ] } ] }"#,
                "range is 3",
            ),
            (
                r#"{ "outline_sets": [ { "key": 1, "rows": [ { "fields": { "OutlineID": 1 }, "points": [[32768,0],[1,0],[0,1]] } ] } ] }"#,
                "outside -32768",
            ),
            (
                r#"{ "outline_sets": [ { "key": 1, "rows": [
                    { "fields": { "OutlineID": 1 }, "points": [[0,0],[1,0],[0,1]] },
                    { "fields": { "OutlineID": 1 }, "points": [[0,0],[1,0],[0,1]] }
                ] } ] }"#,
                "twice",
            ),
        ];
        for (json, want) in cases {
            let err = TextOverlay::parse(2030, json.as_bytes())
                .map(|_| String::new())
                .unwrap_or_else(|e| e);
            assert!(err.contains(want), "{json}: want {want:?}, got {err}");
        }
        let fixed = br#"{
            "chunk": 2029,
            "outline_sets": [ { "key": 1, "rows": [] } ]
        }"#;
        assert!(TextOverlay::parse(2029, fixed)
            .unwrap_err()
            .contains("fixed-size"));
    }

    #[test]
    fn malformed_row_sets_are_refused_with_a_reason() {
        let cases: &[(&str, &str)] = &[
            (r#"{ "chunk": 2026, "row_sets": {} }"#, "not an array"),
            (
                r#"{ "chunk": 2026, "row_sets": [ { "rows": [] } ] }"#,
                "no integer",
            ),
            (
                r#"{ "chunk": 2026, "row_sets": [ { "key": 1 } ] }"#,
                "no \"rows\"",
            ),
            (
                r#"{ "chunk": 2026, "row_sets": [ { "key": 1, "rows": [ { "fields": { "Nope": 1 } } ] } ] }"#,
                "has no field",
            ),
            (
                r#"{ "chunk": 2026, "row_sets": [ { "key": 70000, "rows": [] } ] }"#,
                "key range",
            ),
            (
                r#"{ "chunk": 2026, "row_sets": [ { "key": 1, "rows": [] }, { "key": 1, "rows": [] } ] }"#,
                "twice",
            ),
        ];
        for (json, want) in cases {
            let err = TextOverlay::parse(UNIT_SPELLS, json.as_bytes())
                .map(|_| String::new())
                .unwrap_or_else(|e| e);
            assert!(err.contains(want), "{json}: want {want:?}, got {err}");
        }
        // A file with neither array.
        let err = TextOverlay::parse(UNIT_SPELLS, br#"{ "chunk": 2026 }"#).unwrap_err();
        assert!(err.contains("row_sets"), "{err}");
    }

    /// The spell-line effects chunk is the other shape this serves: several effects per line.
    #[test]
    fn a_spell_line_keeps_its_effects_as_an_ordered_set() {
        let mut row = vec![0u8; 6];
        row[0..2].copy_from_slice(&7u16.to_le_bytes());
        row[2] = 1;
        row[3] = 0;
        row[4..6].copy_from_slice(&500u16.to_le_bytes());
        let mut second = row.clone();
        second[2] = 2;
        second[4..6].copy_from_slice(&501u16.to_le_bytes());
        let db = Database::parse(&cff(&[(SPELL_LINE_EFFECTS, 1, [row, second].concat())]))
            .expect("fixture parses");
        let overlay = TextOverlay::parse(
            SPELL_LINE_EFFECTS,
            br#"{ "chunk": 2056, "row_sets": [
                { "key": 7, "rows": [ { "fields": { "Type": 3, "Count": 0, "Effect": 900 } } ] }
            ] }"#,
        )
        .expect("parses");
        let report = merge_text_overlays(
            db,
            &[ModOverlay {
                mod_id: "line".to_string(),
                overlays: vec![overlay],
            }],
        )
        .expect("merge");
        let effects: Vec<(u8, u16)> = report
            .database
            .table(SPELL_LINE_EFFECTS)
            .expect("table")
            .iter()
            .filter(|r| r.u16("SpellLine") == Some(7))
            .map(|r| (r.u8("Type").unwrap_or(0), r.u16("Effect").unwrap_or(0)))
            .collect();
        assert_eq!(effects, vec![(3, 900)]);
    }

    // --- the install text reference (RESTORE-02-35) ------------------------------------------

    const TEXT: u16 = 2016;

    /// A chunk 2016 record: `ID u16 @0, Language u8 @2, Dialog u8 @3, Tag Str(50) @4,
    /// String Str(512) @54`.
    fn text_record(id: u16, language: u8, text: &str) -> Vec<u8> {
        let mut r = vec![0u8; 566];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2] = language;
        r[3] = 1;
        let encoded = sf_data::language::encode_text(text, language).unwrap_or_default();
        r[54..54 + encoded.len()].copy_from_slice(&encoded);
        r
    }

    /// The install's row 468: German and English (the German column holds the game's own
    /// English line name, as row 468 does), Russian in its CP1251 bytes, Polish in its CP1250
    /// bytes; French missing.
    fn text_db() -> Database {
        let payload = [
            text_record(468, 0, "Spell Area Slowness"),
            text_record(468, 1, "Spell Area Slowness"),
            text_record(468, 5, "\u{417}\u{430}\u{43A}\u{43B}\u{451}"), // CP1251 bytes on the wire
            text_record(468, 6, "Zaklecie"),
        ]
        .concat();
        Database::parse(&cff(&[(TEXT, 1, payload)])).expect("fixture parses")
    }

    fn merge_two(
        base: Database,
        first: (&str, &str),
        second: Option<(&str, &str)>,
    ) -> TextMergeReport {
        merge_res(base, first, second).expect("merge")
    }

    /// The merge's error text, for the tests that assert a refusal.
    fn merge_err(base: Database, first: (&str, &str)) -> String {
        merge_res(base, first, None)
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default()
    }

    fn merge_res(
        base: Database,
        first: (&str, &str),
        second: Option<(&str, &str)>,
    ) -> Result<TextMergeReport, Error> {
        let mut mods = vec![ModOverlay {
            mod_id: first.0.to_string(),
            overlays: vec![TextOverlay::parse(TEXT, first.1.as_bytes()).expect("overlay parses")],
        }];
        if let Some((id, json)) = second {
            mods.push(ModOverlay {
                mod_id: id.to_string(),
                overlays: vec![TextOverlay::parse(TEXT, json.as_bytes()).expect("overlay parses")],
            });
        }
        merge_text_overlays(base, &mods)
    }

    fn merged_text(db: &Database, id: u16, language: u8) -> String {
        db.table(TEXT)
            .expect("table")
            .iter()
            .find(|r| r.u16("ID") == Some(id) && r.u8("Language") == Some(language))
            .map(|r| r.text_in("String", language).unwrap_or_default())
            .unwrap_or_default()
    }

    /// The reference resolves against the baseline's own row: the text is the install row's,
    /// with the reference's own suffix, encoded in the row's language.
    #[test]
    fn an_install_text_reference_resolves_against_the_baseline() {
        let json = r#"{ "chunk": 2016, "row_sets": [
            { "key": 55001, "rows": [
                { "fields": { "Language": 1,
                              "String": { "install_text": 468, "suffix": " Level 1" } } }
            ] }
        ] }"#;
        let report = merge_two(text_db(), ("restored-wares", json), None);
        assert_eq!(
            merged_text(&report.database, 55001, 1),
            "Spell Area Slowness Level 1"
        );
    }

    /// The reference reads the baseline, never an earlier mod's change of the install's row:
    /// a mod that rewrites row 468 does not move the reference's text.
    #[test]
    fn a_reference_does_not_read_another_mods_change_of_the_row() {
        let ours = r#"{ "chunk": 2016, "row_sets": [
            { "key": 55001, "rows": [
                { "fields": { "Language": 1,
                              "String": { "install_text": 468, "suffix": " Level 1" } } }
            ] }
        ] }"#;
        let overwriter = r#"{ "chunk": 2016, "rows": [
            { "key": 468, "fields": { "Language": 1, "String": "Changed" } }
        ] }"#;
        let report = merge_two(
            text_db(),
            ("rewriter", overwriter),
            Some(("restored-wares", ours)),
        );
        assert_eq!(merged_text(&report.database, 468, 1), "Changed");
        assert_eq!(
            merged_text(&report.database, 55001, 1),
            "Spell Area Slowness Level 1"
        );
    }

    /// A language the overlay names overrides the row's own language: the English line name
    /// lands in the French row, exactly what the pre-reference file carried as a literal.
    #[test]
    fn a_reference_may_name_a_language_other_than_the_rows() {
        let json = r#"{ "chunk": 2016, "row_sets": [
            { "key": 55001, "rows": [
                { "fields": { "Language": 2,
                              "String": { "install_text": 468, "language": 1,
                                          "prefix": "Parchemin ", "suffix": " niveau 1" } } }
            ] }
        ] }"#;
        let report = merge_two(text_db(), ("restored-wares", json), None);
        assert_eq!(
            merged_text(&report.database, 55001, 2),
            "Parchemin Spell Area Slowness niveau 1"
        );
    }

    /// The prefix, suffix and lower-case knob of a composed name (the Polish scroll shape).
    #[test]
    fn a_reference_composes_prefix_suffix_and_lower_case() {
        let json = r#"{ "chunk": 2016, "row_sets": [
            { "key": 55001, "rows": [
                { "fields": { "Language": 6,
                              "String": { "install_text": 468, "language": 6,
                                          "prefix": "Zw\u00f3j ", "suffix": ", poziom 1",
                                          "lower_first": true } } }
            ] }
        ] }"#;
        let report = merge_two(text_db(), ("restored-wares", json), None);
        let text = merged_text(&report.database, 55001, 6);
        assert!(text.starts_with("Zw\u{00f3}j "), "{text:?}");
        assert!(text.ends_with(", poziom 1"), "{text:?}");
        // The lower-case knob folded the line name's first letter only.
        assert!(text.contains("zaklecie"), "{text:?}");
    }

    /// A row the install lacks is an error that names the mod, the file, the row and the field -
    /// never a silent empty string. A language it lacks is none: the game must start on an
    /// install with fewer languages, so the row reads English.
    #[test]
    fn a_missing_install_row_is_a_named_error_and_a_missing_language_reads_english() {
        let missing_row = r#"{ "chunk": 2016, "row_sets": [
            { "key": 55001, "rows": [
                { "fields": { "Language": 1, "String": { "install_text": 9999 } } }
            ] }
        ] }"#;
        let error = merge_err(text_db(), ("restored-wares", missing_row));
        assert!(
            error.contains("restored-wares/2016.json") && error.contains("key 55001"),
            "{error}"
        );
        assert!(error.contains("no row 9999"), "{error}");
        let missing_language = r#"{ "chunk": 2016, "row_sets": [
            { "key": 55001, "rows": [
                { "fields": { "Language": 2, "String": { "install_text": 468 } } }
            ] }
        ] }"#;
        let report = merge_two(text_db(), ("restored-wares", missing_language), None);
        assert_eq!(
            merged_text(&report.database, 55001, 2),
            "Spell Area Slowness",
            "the French row the install lacks"
        );
    }

    /// The reference's shape is validated: no unknown keys, no missing id, no empty prefix.
    #[test]
    fn a_malformed_reference_is_refused_at_parse() {
        for json in [
            r#"{ "chunk": 2016, "rows": [ { "key": 1, "fields": { "Language": 1,
                "String": { "install_text": 468, "typo": 1 } } } ] }"#,
            r#"{ "chunk": 2016, "rows": [ { "key": 1, "fields": { "Language": 1,
                "String": { "prefix": "P" } } } ] }"#,
            r#"{ "chunk": 2016, "rows": [ { "key": 1, "fields": { "Language": 1,
                "String": { "install_text": 468, "prefix": "" } } } ] }"#,
            r#"{ "chunk": 2016, "rows": [ { "key": 1, "fields": { "Language": 1,
                "String": { "install_text": "468" } } } ] }"#,
        ] {
            let error = TextOverlay::parse(TEXT, json.as_bytes()).expect_err(json);
            assert!(!error.is_empty(), "{json}");
        }
    }

    /// The Russian row resolves through the install row's own code page into the overlay row's
    /// (both CP1251): the bytes written are the row's language bytes, like a literal's.
    #[test]
    fn a_reference_encodes_in_the_overlay_rows_language() {
        let json = r#"{ "chunk": 2016, "row_sets": [
            { "key": 55001, "rows": [
                { "fields": { "Language": 5,
                              "String": { "install_text": 468, "suffix": ", 1 \u0443" } } }
            ] }
        ] }"#;
        let report = merge_two(text_db(), ("restored-wares", json), None);
        let row = report
            .database
            .table(TEXT)
            .expect("table")
            .iter()
            .find(|r| r.u16("ID") == Some(55001) && r.u8("Language") == Some(5))
            .expect("row");
        let bytes: Vec<u8> = row
            .raw_field("String")
            .expect("string")
            .iter()
            .copied()
            .take_while(|b| *b != 0)
            .collect();
        // The install row's CP1251 bytes (0xc7 0xe0 0xea 0xeb 0xb8) plus our suffix's bytes.
        assert_eq!(
            bytes,
            vec![0xc7, 0xe0, 0xea, 0xeb, 0xb8, 0x2c, 0x20, 0x31, 0x20, 0xf3]
        );
    }
}
