// SPDX-License-Identifier: GPL-3.0-or-later
//! The table document: the baseline `GameData.cff` and the edits laid over it
//! (`docs/EDITOR-PLAN.md` M-E3).
//!
//! # What an edit is
//!
//! The baseline [`Database`] is never changed. An edit says *which row, which field, which value*:
//! the edit set maps `(chunk id, row key)` to `field name -> JSON value`, which is exactly the
//! shape of a text overlay (`sf_mod::textoverlay`, `docs/MODS.md` §3a), so exporting is a
//! rewrite of the same data and nothing else.
//!
//! * **Row key.** A row is addressed by the chunk's declared identity field, the same rule the
//!   overlay reader and the binary merge use: `sf_mod::identity_key` (the first schema field,
//!   when it is an integer). A chunk without one cannot be edited here.
//! * **Field name.** The canonical name from `sf_data::fields` (an alias is resolved to it).
//! * **Value.** A JSON value of the field's kind: an integer in range, a finite number, a CP1252
//!   string that fits, or a hex string of exactly the field's length. [`validate_value`] is the
//!   one place that decides; a refused value is a typed [`EditError`] naming the table, the row
//!   and the field.
//! * **Unchanged.** A value equal to the baseline is not an edit: setting it removes the edit.
//!   A row the baseline has with no edited field has no entry.
//! * **Added rows.** A row whose key the baseline lacks carries its identity field as an edit (so
//!   an exported overlay always names at least one field) and zero for everything it does not
//!   set, which is what `merge_text_overlays` appends too.
//!
//! # Row sets
//!
//! A table whose identity **repeats** (a unit's spells, its equipment and loot; an item's
//! effects and requirements; a building's costs; a spell line's effects) cannot be edited a
//! field at a time: a key addresses several rows. Those tables are edited as a **row set**: every
//! row of the key, in order, each fully specified. The set lives in [`DocEdits::row_sets`] and
//! exports as the overlay's `row_sets` array (`sf_mod::textoverlay`, `docs/MODS.md` §3a), so a key
//! whose rows equal the baseline again is not an edit at all.
//!
//! Undo and redo keep snapshots of the whole edit set: an edit set is small (the rows a modder
//! touched), so a snapshot is simpler and safer than inverse commands.
//!
//! # The project History's hook (UX-06)
//!
//! [`TableDoc::commit`] is the one place a new edit reaches the document, so it is also the one
//! place a step is named: the difference between the two edit sets becomes the sentence the
//! History lists ("Human Farm: HitPoints 900 -> 950"). A caller that knows the edit better wraps
//! it in [`TableDoc::as_step`] (the Factions editor names the building it changed and the wizard
//! names the faction it created); the shell drains the queue with [`TableDoc::take_steps`].

use serde_json::Value;
use sf_data::fields::{self, Field, Kind, TableSpec};
use sf_data::{Database, Record, Table};
use sf_mod::KeyWidth;
use std::collections::hash_map::Entry;
use std::collections::{BTreeMap, HashMap};
use std::fmt;
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

use crate::ui::history::{Hook, Owner, Step};

/// Hands each new document a number, so the shell notices a reloaded one (its History steps are
/// gone with the old document).
static NEXT_SERIAL: AtomicU64 = AtomicU64::new(1);

/// `(chunk id, row key)`.
pub type RowKey = (u16, i64);
/// Field name (canonical) -> value.
pub type FieldEdits = BTreeMap<String, Value>;
/// Every edited row.
pub type EditSet = BTreeMap<RowKey, FieldEdits>;
/// A key's rows, replaced as a set: each row is `field name -> value`, every one of them set.
pub type RowSetEdits = BTreeMap<RowKey, Vec<FieldEdits>>;

/// The one changed field, when a commit changed exactly one: its row, its field, and the values
/// before and after (`None` for a value that was not set).
type OneChange = (RowKey, String, Option<Value>, Option<Value>);

/// Everything a document edits: per-field rows and row sets.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DocEdits {
    /// Rows edited field by field (the overlay's `rows`).
    pub rows: EditSet,
    /// Keys whose rows are replaced as a set (the overlay's `row_sets`).
    pub row_sets: RowSetEdits,
}

impl DocEdits {
    /// Whether nothing is edited.
    pub fn is_empty(&self) -> bool {
        self.rows.is_empty() && self.row_sets.is_empty()
    }
}

/// How many undo snapshots are kept.
const HISTORY_LIMIT: usize = 256;
/// The `text` chunk the display names come from.
pub const TEXT: u16 = 2016;
/// The `spells` chunk (76-byte rows, key `SpellID`).
pub const SPELLS: u16 = 2002;
/// The `units` chunk: a unit's rows own a copy of its creature when duplicated.
const UNITS: u16 = 2024;
/// The `creatures` chunk a unit's stats live in.
const CREATURES: u16 = 2005;
/// The `spell_lines` chunk a spell's name comes from (`spells.SpellLine` → `StringID` → text).
pub const SPELL_LINES: u16 = 2054;
/// The display language when none is chosen: **1**, the game's own (`sf_ui::text::
/// LANGUAGE_ENGLISH`; `sf_data::Database::text` defaults to 1 as well).
pub const DEFAULT_LANGUAGE: u8 = 1;

/// Why a value or an operation was refused.
#[derive(Clone, Debug, PartialEq)]
pub enum EditProblem {
    /// The database has no such table, or it has no editable identity field.
    NoTable,
    /// The chunk's first field is not an integer, so a row has no key.
    NoIdentity,
    /// The chunk's schema declares no such field.
    NoField,
    /// The identity field is the row's address; it is not edited.
    IdentityField,
    /// The row exists neither in the baseline nor in the edits.
    NoSuchRow,
    /// A new row's key is taken.
    RowExists,
    /// A key outside the identity field's range.
    KeyOutOfRange { max: i64 },
    /// An integer field was given something that is not an integer.
    NotInteger,
    /// An integer outside the field's range.
    OutOfRange { min: i64, max: i64, got: i64 },
    /// `F32` was given something that is not a number.
    NotNumber,
    /// `F32` must be finite.
    NotFinite,
    /// A string field was given something that is not a string.
    NotString,
    /// The CP1252 form is longer than the field.
    TooLong { bytes: usize, max: usize },
    /// A character CP1252 cannot hold.
    Unencodable,
    /// A raw field wants a string of hex digits.
    NotHex,
    /// A raw field wants exactly its own length.
    HexLength { got: usize, want: usize },
}

impl fmt::Display for EditProblem {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditProblem::NoTable => write!(f, "no such editable table"),
            EditProblem::NoIdentity => write!(f, "the table has no integer identity field"),
            EditProblem::NoField => write!(f, "the table has no such field"),
            EditProblem::IdentityField => write!(f, "the identity field is the row's key"),
            EditProblem::NoSuchRow => write!(f, "no such row"),
            EditProblem::RowExists => write!(f, "a row with that key already exists"),
            EditProblem::KeyOutOfRange { max } => write!(f, "the key must be in 0..={max}"),
            EditProblem::NotInteger => write!(f, "expected an integer"),
            EditProblem::OutOfRange { min, max, got } => {
                write!(f, "{got} is outside {min}..={max}")
            }
            EditProblem::NotNumber => write!(f, "expected a number"),
            EditProblem::NotFinite => write!(f, "the number must be a finite 32-bit float"),
            EditProblem::NotString => write!(f, "expected a string"),
            EditProblem::TooLong { bytes, max } => {
                write!(f, "{bytes} bytes in CP1252; the field holds {max}")
            }
            EditProblem::Unencodable => write!(f, "the text has a character CP1252 cannot hold"),
            EditProblem::NotHex => write!(f, "expected hexadecimal digits"),
            EditProblem::HexLength { got, want } => {
                write!(f, "{got} hex digits; the field holds exactly {want}")
            }
        }
    }
}

/// A refused edit: the table, the row and the field it concerned, and the reason.
#[derive(Clone, Debug, PartialEq)]
pub struct EditError {
    pub chunk: u16,
    /// The table's name from the field map (`?` when the chunk has none).
    pub table: String,
    pub key: Option<i64>,
    pub field: Option<String>,
    pub problem: EditProblem,
}

impl EditError {
    fn new(chunk: u16, key: Option<i64>, field: Option<&str>, problem: EditProblem) -> EditError {
        EditError {
            chunk,
            table: fields::spec(chunk)
                .map(|s| s.name.to_string())
                .unwrap_or_else(|| "?".to_string()),
            key,
            field: field.map(str::to_string),
            problem,
        }
    }
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} ({})", self.table, self.chunk)?;
        if let Some(key) = self.key {
            write!(f, " row {key}")?;
        }
        if let Some(field) = &self.field {
            write!(f, " field {field:?}")?;
        }
        write!(f, ": {}", self.problem)
    }
}

impl std::error::Error for EditError {}

/// The range an integer kind holds.
pub fn int_range(kind: Kind) -> Option<(i64, i64)> {
    match kind {
        Kind::U8 => Some((0, i64::from(u8::MAX))),
        Kind::I8 => Some((i64::from(i8::MIN), i64::from(i8::MAX))),
        Kind::U16 => Some((0, i64::from(u16::MAX))),
        Kind::I16 => Some((i64::from(i16::MIN), i64::from(i16::MAX))),
        Kind::U32 => Some((0, i64::from(u32::MAX))),
        Kind::I32 => Some((i64::from(i32::MIN), i64::from(i32::MAX))),
        Kind::F32 | Kind::Str(_) | Kind::Raw(_) => None,
    }
}

/// The largest key an identity field of this width holds.
pub fn key_max(width: KeyWidth) -> i64 {
    match width {
        KeyWidth::U8 => i64::from(u8::MAX),
        KeyWidth::U16 => i64::from(u16::MAX),
        KeyWidth::U32 => i64::from(u32::MAX),
    }
}

/// An `f32` as the JSON number that reads back to exactly the same `f32`. The shortest decimal
/// text of the `f32` is parsed as an `f64`, so `0.3` stays `0.3` rather than
/// `0.30000001192092896`.
pub fn float_value(n: f32) -> Option<Value> {
    if !n.is_finite() {
        return None;
    }
    let wide = format!("{n}")
        .parse::<f64>()
        .unwrap_or_else(|_| f64::from(n));
    serde_json::Number::from_f64(wide).map(Value::Number)
}

/// Check a value against a field's kind and return its normal form (what an exported overlay
/// carries, and what the baseline's value is compared with).
pub fn validate_value(kind: Kind, value: &Value) -> Result<Value, EditProblem> {
    validate_value_in(kind, value, sf_data::language::ENGLISH)
}

/// [`validate_value`] for a row of `language`: a text row's strings must fit its code page
/// (Windows-1251 Russian, 1250 Polish, 1252 the rest).
pub fn validate_value_in(kind: Kind, value: &Value, language: u8) -> Result<Value, EditProblem> {
    if let Some((min, max)) = int_range(kind) {
        let got = value.as_i64().ok_or(EditProblem::NotInteger)?;
        if got < min || got > max {
            return Err(EditProblem::OutOfRange { min, max, got });
        }
        return Ok(Value::from(got));
    }
    match kind {
        Kind::F32 => {
            let n = value.as_f64().ok_or(EditProblem::NotNumber)?;
            float_value(n as f32).ok_or(EditProblem::NotFinite)
        }
        Kind::Str(max) => {
            let text = value.as_str().ok_or(EditProblem::NotString)?;
            let Some(encoded) = sf_data::language::encode_text(text, language) else {
                return Err(EditProblem::Unencodable);
            };
            if encoded.len() > max {
                return Err(EditProblem::TooLong {
                    bytes: encoded.len(),
                    max,
                });
            }
            Ok(Value::String(text.to_string()))
        }
        Kind::Raw(len) => {
            let text = value.as_str().ok_or(EditProblem::NotString)?;
            if !text.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(EditProblem::NotHex);
            }
            let want = len.saturating_mul(2);
            if text.len() != want {
                return Err(EditProblem::HexLength {
                    got: text.len(),
                    want,
                });
            }
            Ok(Value::String(text.to_ascii_lowercase()))
        }
        // The integer kinds returned above.
        _ => Err(EditProblem::NotInteger),
    }
}

/// What a field holds when nothing has been written to it (a freshly added row).
pub fn default_value(kind: Kind) -> Value {
    match kind {
        Kind::F32 => float_value(0.0).unwrap_or(Value::Null),
        Kind::Str(_) => Value::String(String::new()),
        Kind::Raw(n) => Value::String("0".repeat(n.saturating_mul(2))),
        _ => Value::from(0),
    }
}

/// A record's value for a field, in the normal form of [`validate_value`]. Strings are cut at
/// their first NUL (the display form).
fn record_value(record: &Record, field: &Field) -> Option<Value> {
    match field.kind {
        Kind::Str(_) => record.display_text(field.name).map(Value::String),
        Kind::F32 => record.f32(field.name).and_then(float_value),
        _ => record.value(field.name),
    }
}

/// A record's whole field map (the baseline's own values), for readers outside this module that
/// address one record of a multi-record key (a text row's language records) directly.
pub(crate) fn record_fields(record: &Record, fields: &[Field]) -> FieldEdits {
    fields
        .iter()
        .filter_map(|field| {
            record_value(record, field).map(|value| (field.name.to_string(), value))
        })
        .collect()
}

/// A row's key, read from the front of its record, little-endian.
fn read_key(record: &Record, width: KeyWidth) -> Option<i64> {
    let bytes = record.bytes().get(..width.bytes())?;
    let mut key = 0i64;
    for (i, byte) in bytes.iter().enumerate() {
        key |= i64::from(*byte) << (8 * i);
    }
    Some(key)
}

/// The row keys of one baseline table and where each sits. A key that repeats keeps its first
/// record, the one the overlay merge also addresses.
#[derive(Default)]
struct TableIndex {
    keys: Vec<i64>,
    pos: HashMap<i64, usize>,
}

fn build_index(table: &Table, width: KeyWidth) -> TableIndex {
    let mut index = TableIndex::default();
    for (i, record) in table.records.iter().enumerate() {
        let Some(key) = read_key(record, width) else {
            continue;
        };
        if let Entry::Vacant(slot) = index.pos.entry(key) {
            slot.insert(i);
            index.keys.push(key);
        }
    }
    index
}

/// The field list a table's records are bound to (chunk 2016 has a second schema).
fn field_list(spec: &'static TableSpec, table: Option<&Table>) -> &'static [Field] {
    match table {
        Some(t) if t.variant == 1 && !spec.alt_fields.is_empty() => spec.alt_fields,
        _ => spec.fields,
    }
}

/// One field of one row, as the grid shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct FieldView {
    pub name: &'static str,
    pub kind: Kind,
    /// The baseline's value; `None` on an added row.
    pub baseline: Option<Value>,
    /// The effective value: the edit when there is one, else the baseline, else the default.
    pub value: Value,
    /// An edit is laid over this field (never the identity field).
    pub changed: bool,
    /// The row's identity field: shown, not editable.
    pub identity: bool,
    /// The chunk this field holds an id of (`refs`), so the grid can name and jump to the row.
    pub reference: Option<u16>,
}

/// One child row of a key, as a sub-grid shows it.
#[derive(Clone, Debug, PartialEq)]
pub struct ChildRowView {
    /// The row's fields in byte order.
    pub fields: Vec<FieldView>,
    /// Whether the row exists only as an edit (no baseline record at this position).
    pub added: bool,
}

/// One changed field, for the diff list.
#[derive(Clone, Debug, PartialEq)]
pub struct DiffEntry {
    pub chunk: u16,
    pub key: i64,
    pub field: String,
    /// `None` when the row is new.
    pub baseline: Option<Value>,
    pub new: Value,
    pub row_added: bool,
}

/// The baseline database and the edits over it.
pub struct TableDoc {
    baseline: Database,
    index: BTreeMap<u16, TableIndex>,
    /// Text id -> every language's text (`text`, chunk 2016).
    texts: HashMap<u16, Vec<(u8, String)>>,
    /// The language display names are read in (**1** — the game's, `sf_ui::text` and
    /// `sf_data::Database::text` both default to it).
    language: u8,
    chunk: u16,
    state: DocEdits,
    /// The edits as they are on disk (the project's `data/<chunk>.json` files): a key the
    /// document adopted from the mod's files and has not changed since. One Save writes the
    /// difference (UX-07); a key only this document owns is never lost by a write.
    saved: DocEdits,
    undo: Vec<DocEdits>,
    redo: Vec<DocEdits>,
    /// The project-wide History's hook (UX-06): one named step per commit, drained by the shell.
    steps: Hook,
    /// The name the next commit takes instead of the one it would derive ([`TableDoc::as_step`]).
    pending_step: Option<Step>,
    /// This document's number ([`NEXT_SERIAL`]); a different one is a reload.
    serial: u64,
    /// Bumped on every change of the edits (an edit, an undo, a redo): the Problems service asks
    /// it whether its faction rows are out of date.
    revision: u64,
}

impl TableDoc {
    /// A document over a loaded database. The first table with an identity field is selected.
    pub fn new(baseline: Database) -> TableDoc {
        let mut index = BTreeMap::new();
        for table in &baseline.tables {
            if let Some((_, width)) = sf_mod::identity_key(table.id) {
                index.insert(table.id, build_index(table, width));
            }
        }
        let texts = build_texts(&baseline);
        let chunk = index.keys().next().copied().unwrap_or(2024);
        TableDoc {
            baseline,
            index,
            texts,
            language: DEFAULT_LANGUAGE,
            chunk,
            state: DocEdits::default(),
            saved: DocEdits::default(),
            undo: Vec::new(),
            redo: Vec::new(),
            steps: Hook::new(),
            pending_step: None,
            serial: NEXT_SERIAL.fetch_add(1, Ordering::Relaxed),
            revision: 0,
        }
    }

    /// Load `<install>/data/GameData.cff` (or `<install>/shard0/data/GameData.cff`, the layout
    /// the corpus tests also try first) - the install's own `data/`, or the original it records
    /// when the setup left that folder there (SETUP-01-1).
    pub fn load_install(install: &Path) -> Result<TableDoc, String> {
        let candidates = [
            install.join("shard0").join("data").join("GameData.cff"),
            crate::install::data_dir(install).join("GameData.cff"),
        ];
        let path = candidates
            .iter()
            .find(|p| p.is_file())
            .ok_or_else(|| format!("no GameData.cff under {}", install.display()))?;
        let database = Database::load(path).map_err(|e| format!("{}: {e}", path.display()))?;
        Ok(TableDoc::new(database))
    }

    /// The unmodified database.
    pub fn baseline(&self) -> &Database {
        &self.baseline
    }

    /// The tables that can be edited (decoded, with an integer identity field), ascending.
    pub fn chunks(&self) -> Vec<u16> {
        self.index.keys().copied().collect()
    }

    /// Every table that needs an overlay written or removed on Save: the baseline's tables plus
    /// any table the edits or the saved state name, including an extension chunk (2033/2034/
    /// 2035/2037) the shipped `GameData.cff` has no table for.
    pub fn touched_chunks(&self) -> Vec<u16> {
        let mut chunks: Vec<u16> = self.chunks();
        chunks.extend(
            self.state
                .rows
                .keys()
                .chain(self.state.row_sets.keys())
                .chain(self.saved.rows.keys())
                .chain(self.saved.row_sets.keys())
                .map(|(chunk, _)| *chunk),
        );
        chunks.sort_unstable();
        chunks.dedup();
        chunks
    }

    /// The selected table.
    pub fn chunk(&self) -> u16 {
        self.chunk
    }

    /// Whether the database has a table this id (and it can be edited: an identity field exists).
    pub fn has_table(&self, chunk: u16) -> bool {
        self.index.contains_key(&chunk)
    }

    /// Select a table.
    pub fn select_chunk(&mut self, chunk: u16) -> Result<(), EditError> {
        if !self.index.contains_key(&chunk) {
            return Err(EditError::new(chunk, None, None, EditProblem::NoTable));
        }
        self.chunk = chunk;
        Ok(())
    }

    /// The field map of a table.
    pub fn spec(&self, chunk: u16) -> Option<&'static TableSpec> {
        fields::spec(chunk)
    }

    /// The fields of a table in byte order.
    pub fn fields(&self, chunk: u16) -> &'static [Field] {
        match fields::spec(chunk) {
            Some(spec) => field_list(spec, self.baseline.table(chunk)),
            None => &[],
        }
    }

    /// The name of the identity field of a table.
    pub fn identity(&self, chunk: u16) -> Option<&'static str> {
        sf_mod::identity_field(chunk)
    }

    /// The display language (1 by default: English, the game's `LANGUAGE_ENGLISH`).
    pub fn language(&self) -> u8 {
        self.language
    }

    /// Choose the display language. A language the text table does not carry falls back to the
    /// lowest one it does.
    pub fn set_language(&mut self, language: u8) {
        self.language = language;
    }

    /// The languages the `text` table carries, ascending.
    pub fn languages(&self) -> Vec<u8> {
        let mut out: Vec<u8> = self
            .texts
            .values()
            .flat_map(|rows| rows.iter().map(|(language, _)| *language))
            .collect();
        out.sort_unstable();
        out.dedup();
        out
    }

    /// The display text for a text id (`StringID` columns) in the document's language, else in
    /// the lowest language the id has.
    pub fn text(&self, id: u16) -> Option<&str> {
        // An edited or copied text (a rename) is a row set of the text table: it wins.
        if let Some(rows) = self.state.row_sets.get(&(TEXT, i64::from(id))) {
            let field = self.text_field();
            let chosen = rows
                .iter()
                .find(|r| {
                    r.get("Language").and_then(Value::as_u64) == Some(u64::from(self.language))
                })
                .or_else(|| rows.first());
            return chosen
                .and_then(|r| r.get(field))
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty());
        }
        let rows = self.texts.get(&id)?;
        rows.iter()
            .find(|(language, _)| *language == self.language)
            .or_else(|| rows.first())
            .map(|(_, text)| text.as_str())
    }

    /// A row's display name as the list and a reference show it:
    ///
    /// * a spell has no text id of its own — its name is its **spell line's** (`spells.SpellLine`
    ///   → `spell_lines.StringID` → `text`), else "spell <key>";
    /// * every other table naming a `StringID` shows that text, else its `Description` handle,
    ///   else its key.
    pub fn display_name(&self, chunk: u16, key: i64) -> String {
        if chunk == SPELLS {
            if let Some(line) = self
                .value_of(chunk, key, "SpellLine")
                .and_then(|v| v.as_u64())
                .and_then(|n| u16::try_from(n).ok())
            {
                if let Some(name) = self.text_id_name(SPELL_LINES, i64::from(line)) {
                    return name;
                }
            }
            return format!("spell {key}");
        }
        if chunk == TEXT {
            return self
                .text(key as u16)
                .map(str::to_string)
                .unwrap_or_default();
        }
        if let Some(name) = self.text_id_name(chunk, key) {
            return name;
        }
        if let Some(v) = self.value_of(chunk, key, "Description") {
            if let Some(s) = v.as_str() {
                if !s.is_empty() {
                    return s.to_string();
                }
            }
        }
        String::new()
    }

    /// The text behind a row's `StringID`, when it has one.
    fn text_id_name(&self, chunk: u16, key: i64) -> Option<String> {
        let id = self
            .value_of(chunk, key, "StringID")?
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())?;
        self.text(id).map(str::to_string)
    }

    /// How many baseline records of a table share a key with an earlier one. Those records are
    /// not addressable by a row key (the overlay merge replaces the first match), so the editor
    /// edits them as a row set.
    pub fn duplicate_rows(&self, chunk: u16) -> usize {
        let total = self.baseline.table(chunk).map_or(0, Table::len);
        let unique = self.index.get(&chunk).map_or(0, |i| i.keys.len());
        total.saturating_sub(unique)
    }

    /// Whether the baseline has this row.
    pub fn has_baseline_row(&self, chunk: u16, key: i64) -> bool {
        self.index
            .get(&chunk)
            .is_some_and(|i| i.pos.contains_key(&key))
    }

    fn record(&self, chunk: u16, key: i64) -> Option<&Record> {
        let at = *self.index.get(&chunk)?.pos.get(&key)?;
        self.baseline.table(chunk)?.records.get(at)
    }

    /// Whether the row exists, in the baseline or as an added row.
    pub fn row_exists(&self, chunk: u16, key: i64) -> bool {
        self.has_baseline_row(chunk, key)
            || self.state.rows.contains_key(&(chunk, key))
            || self.state.row_sets.contains_key(&(chunk, key))
    }

    /// Every row key of a table: the baseline's in file order, then added rows ascending.
    pub fn keys(&self, chunk: u16) -> Vec<i64> {
        let mut keys = self
            .index
            .get(&chunk)
            .map(|i| i.keys.clone())
            .unwrap_or_default();
        for (c, key) in self.state.rows.keys().chain(self.state.row_sets.keys()) {
            if *c == chunk && !self.has_baseline_row(chunk, *key) && !keys.contains(key) {
                keys.push(*key);
            }
        }
        keys
    }

    /// The per-field edits (the overlay's `rows`).
    pub fn edits(&self) -> &EditSet {
        &self.state.rows
    }

    /// The row sets (the overlay's `row_sets`).
    pub fn row_sets(&self) -> &RowSetEdits {
        &self.state.row_sets
    }

    /// Everything edited, for the overlay writer.
    pub fn doc_edits(&self) -> &DocEdits {
        &self.state
    }

    /// The document's edits of one table, alone (what one overlay file holds).
    pub fn edits_of(&self, chunk: u16) -> DocEdits {
        let mut out = DocEdits::default();
        for (key, row) in self.state.rows.iter().filter(|((c, _), _)| *c == chunk) {
            out.rows.insert(*key, row.clone());
        }
        for (key, rows) in self.state.row_sets.iter().filter(|((c, _), _)| *c == chunk) {
            out.row_sets.insert(*key, rows.clone());
        }
        out
    }

    /// One table's edits as they are on disk.
    pub fn saved_of(&self, chunk: u16) -> DocEdits {
        let mut out = DocEdits::default();
        for (key, row) in self.saved.rows.iter().filter(|((c, _), _)| *c == chunk) {
            out.rows.insert(*key, row.clone());
        }
        for (key, rows) in self.saved.row_sets.iter().filter(|((c, _), _)| *c == chunk) {
            out.row_sets.insert(*key, rows.clone());
        }
        out
    }

    /// Whether an edit waits for Save: the document differs from what the project's files hold.
    pub fn has_unsaved(&self) -> bool {
        self.state != self.saved
    }

    /// The project's files now hold the document: called by the Save that wrote them.
    pub fn mark_saved(&mut self) {
        self.saved = self.state.clone();
    }

    /// Take the project's saved edits on: every key this document does not edit itself is merged
    /// in, so a project reopened in the editor shows its tables again and the next Save keeps
    /// them. No undo step and no History row: nothing was edited.
    pub fn adopt_saved(&mut self, incoming: &DocEdits) -> Result<usize, EditError> {
        let mut add = DocEdits::default();
        for (key, row) in &incoming.rows {
            if !self.state.rows.contains_key(key) && !self.state.row_sets.contains_key(key) {
                add.rows.insert(*key, row.clone());
            }
        }
        for (key, rows) in &incoming.row_sets {
            if !self.state.rows.contains_key(key) && !self.state.row_sets.contains_key(key) {
                add.row_sets.insert(*key, rows.clone());
            }
        }
        if add.rows.is_empty() && add.row_sets.is_empty() {
            return Ok(0);
        }
        let mut next = self.draft();
        self.merge_rows_into(&mut next, &add.rows)?;
        self.merge_sets_into(&mut next, &add.row_sets)?;
        let adopted: Vec<(u16, i64)> = add
            .rows
            .keys()
            .chain(add.row_sets.keys())
            .copied()
            .collect();
        let count = adopted.len();
        self.state = next;
        for key in adopted {
            if let Some(row) = self.state.rows.get(&key) {
                self.saved.row_sets.remove(&key);
                self.saved.rows.insert(key, row.clone());
            } else if let Some(rows) = self.state.row_sets.get(&key) {
                self.saved.rows.remove(&key);
                self.saved.row_sets.insert(key, rows.clone());
            } else {
                self.saved.rows.remove(&key);
                self.saved.row_sets.remove(&key);
            }
        }
        self.revision = self.revision.wrapping_add(1);
        Ok(count)
    }

    /// Fold a finished operation's edits into the document without an undo step of its own: the
    /// state takes `edits`' keys and drops `dropped`'s, every undo snapshot takes the same fold,
    /// and the keys count as on disk (`saved`). The monument repair's one operation (FACTION-01-6):
    /// its maps, its Lua rows and its data are written together, so no undo state may go back
    /// behind the move — the confirmation says so, and this keeps the document at it.
    pub fn fold_saved(&mut self, edits: &DocEdits, dropped: &[(u16, i64)]) {
        let fold = |set: &mut DocEdits| {
            for key in dropped {
                set.rows.remove(key);
                set.row_sets.remove(key);
            }
            for (key, row) in &edits.rows {
                set.rows.insert(*key, row.clone());
            }
            for (key, rows) in &edits.row_sets {
                set.row_sets.insert(*key, rows.clone());
            }
        };
        let mut next = self.draft();
        fold(&mut next);
        for snapshot in &mut self.undo {
            fold(snapshot);
        }
        for snapshot in &mut self.redo {
            fold(snapshot);
        }
        self.state = next;
        fold(&mut self.saved);
        // A snapshot the fold made equal to the document is no step (the repair's own commits
        // all folded into it): undoing it would do nothing, so it does not wait as one.
        while self.undo.last().is_some_and(|top| *top == self.state) {
            self.undo.pop();
        }
        while self.redo.last().is_some_and(|top| *top == self.state) {
            self.redo.pop();
        }
        self.revision = self.revision.wrapping_add(1);
    }

    /// Whether the row has any edit (or is new).
    pub fn is_changed(&self, chunk: u16, key: i64) -> bool {
        self.state.rows.contains_key(&(chunk, key))
            || self.state.row_sets.contains_key(&(chunk, key))
    }

    /// How many fields are edited in the whole document (new rows' identity fields not counted).
    pub fn changed_fields(&self) -> usize {
        let rows = self
            .state
            .rows
            .iter()
            .map(|((chunk, _), row)| {
                let id = sf_mod::identity_field(*chunk);
                row.keys().filter(|k| Some(k.as_str()) != id).count()
            })
            .sum::<usize>();
        let sets = self
            .state
            .row_sets
            .iter()
            .map(|((chunk, key), rows)| self.row_set_differences(*chunk, *key, rows))
            .sum::<usize>();
        rows.saturating_add(sets)
    }

    /// The effective value of one field without building the whole row (the list columns).
    pub fn value_of(&self, chunk: u16, key: i64, field: &str) -> Option<Value> {
        let f = self.resolve(chunk, field)?;
        if let Some(set) = self.state.row_sets.get(&(chunk, key)) {
            let row = set.first()?;
            return Some(
                row.get(f.name)
                    .cloned()
                    .unwrap_or_else(|| default_value(f.kind)),
            );
        }
        if let Some(v) = self
            .state
            .rows
            .get(&(chunk, key))
            .and_then(|r| r.get(f.name))
        {
            return Some(v.clone());
        }
        match self.record(chunk, key) {
            Some(record) => record_value(record, f),
            None if self.row_exists(chunk, key) => Some(default_value(f.kind)),
            None => None,
        }
    }

    /// The field `name` refers to (canonical name or alias, any case).
    pub fn resolve(&self, chunk: u16, name: &str) -> Option<&'static Field> {
        let list = self.fields(chunk);
        list.iter()
            .find(|f| f.name.eq_ignore_ascii_case(name))
            .or_else(|| {
                list.iter()
                    .find(|f| f.aliases.iter().any(|a| a.eq_ignore_ascii_case(name)))
            })
    }

    /// The chunk a field holds an id of, when the reference map names one (`super::refs`).
    pub fn reference(&self, chunk: u16, field: &str) -> Option<u16> {
        super::refs::target(chunk, field)
    }

    /// Every field of a row for the grid, or `None` when the row does not exist.
    pub fn view_row(&self, chunk: u16, key: i64) -> Option<Vec<FieldView>> {
        let record = self.record(chunk, key);
        let edits = self.state.rows.get(&(chunk, key));
        let set = self
            .state
            .row_sets
            .get(&(chunk, key))
            .and_then(|s| s.first());
        if record.is_none() && edits.is_none() && set.is_none() {
            return None;
        }
        let identity = sf_mod::identity_field(chunk);
        let mut out = Vec::new();
        for field in self.fields(chunk) {
            let baseline = record.and_then(|r| record_value(r, field));
            let edit = set
                .and_then(|row| row.get(field.name))
                .or_else(|| edits.and_then(|e| e.get(field.name)));
            let is_identity = Some(field.name) == identity;
            let value = edit
                .cloned()
                .or_else(|| baseline.clone())
                .unwrap_or_else(|| default_value(field.kind));
            out.push(FieldView {
                name: field.name,
                kind: field.kind,
                baseline,
                value,
                changed: edit.is_some() && !is_identity,
                identity: is_identity,
                reference: self.reference(chunk, field.name),
            });
        }
        Some(out)
    }

    /// Every baseline record whose key is `key`, in file order (a repeating identity has several).
    fn baseline_rows(&self, chunk: u16, key: i64) -> Vec<&Record> {
        let Some(width) = sf_mod::identity_key(chunk).map(|(_, w)| w) else {
            return Vec::new();
        };
        self.baseline
            .table(chunk)
            .map(|table| {
                table
                    .records
                    .iter()
                    .filter(|r| read_key(r, width) == Some(key))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// The rows a key has after the edits: the row set when there is one, else every baseline
    /// row of the key (the first also carrying the per-field edits), else the added row.
    pub fn child_rows(&self, chunk: u16, key: i64) -> Vec<ChildRowView> {
        let baseline = self.baseline_rows(chunk, key);
        if let Some(set) = self.state.row_sets.get(&(chunk, key)) {
            return set
                .iter()
                .enumerate()
                .map(|(i, row)| {
                    let base = baseline.get(i).copied();
                    let fields = self
                        .fields(chunk)
                        .iter()
                        .map(|field| {
                            let baseline_value = base.and_then(|r| record_value(r, field));
                            let value = row
                                .get(field.name)
                                .cloned()
                                .unwrap_or_else(|| default_value(field.kind));
                            let changed = baseline_value.as_ref() != Some(&value);
                            FieldView {
                                name: field.name,
                                kind: field.kind,
                                baseline: baseline_value,
                                value,
                                changed,
                                identity: Some(field.name) == sf_mod::identity_field(chunk),
                                reference: self.reference(chunk, field.name),
                            }
                        })
                        .collect();
                    ChildRowView {
                        fields,
                        added: base.is_none(),
                    }
                })
                .collect();
        }
        let edits = self.state.rows.get(&(chunk, key));
        if baseline.is_empty() {
            return match edits {
                Some(_) => self
                    .view_row(chunk, key)
                    .map(|fields| {
                        vec![ChildRowView {
                            fields,
                            added: true,
                        }]
                    })
                    .unwrap_or_default(),
                None => Vec::new(),
            };
        }
        let identity = sf_mod::identity_field(chunk);
        baseline
            .into_iter()
            .enumerate()
            .map(|(i, record)| {
                let fields = self
                    .fields(chunk)
                    .iter()
                    .map(|field| {
                        let base = record_value(record, field);
                        let edit = if i == 0 {
                            edits.and_then(|e| e.get(field.name))
                        } else {
                            None
                        };
                        let value = edit
                            .cloned()
                            .or_else(|| base.clone())
                            .unwrap_or_else(|| default_value(field.kind));
                        let changed = edit.is_some() && base.as_ref() != Some(&value);
                        FieldView {
                            name: field.name,
                            kind: field.kind,
                            baseline: base,
                            value,
                            changed,
                            identity: Some(field.name) == identity,
                            reference: self.reference(chunk, field.name),
                        }
                    })
                    .collect();
                ChildRowView {
                    fields,
                    added: false,
                }
            })
            .collect()
    }

    /// The row set a key would have from the baseline (the per-field edits of its first row
    /// folded in), as the normal form the editor edits and exports.
    fn row_set_from_baseline(&self, chunk: u16, key: i64) -> Vec<FieldEdits> {
        let identity = sf_mod::identity_field(chunk);
        let edits = self.state.rows.get(&(chunk, key));
        let baseline = self.baseline_rows(chunk, key);
        if baseline.is_empty() {
            // An added key: its one row is the per-field edit (identity plus the fields set).
            let Some(edit) = edits else {
                return Vec::new();
            };
            let mut row = FieldEdits::new();
            for field in self.fields(chunk) {
                let value = if Some(field.name) == identity {
                    Value::from(key)
                } else {
                    edit.get(field.name)
                        .cloned()
                        .unwrap_or_else(|| default_value(field.kind))
                };
                row.insert(field.name.to_string(), value);
            }
            return vec![row];
        }
        baseline
            .into_iter()
            .enumerate()
            .map(|(i, record)| {
                let mut row = FieldEdits::new();
                for field in self.fields(chunk) {
                    let value = if Some(field.name) == identity {
                        Value::from(key)
                    } else if i == 0 {
                        edits
                            .and_then(|e| e.get(field.name))
                            .cloned()
                            .or_else(|| record_value(record, field))
                            .unwrap_or_else(|| default_value(field.kind))
                    } else {
                        record_value(record, field).unwrap_or_else(|| default_value(field.kind))
                    };
                    row.insert(field.name.to_string(), value);
                }
                row
            })
            .collect()
    }

    /// The number of fields (and rows) a row set changes against the baseline.
    fn row_set_differences(&self, chunk: u16, key: i64, rows: &[FieldEdits]) -> usize {
        let baseline = self.row_set_from_baseline(chunk, key);
        let mut count = baseline.len().abs_diff(rows.len());
        for (i, row) in rows.iter().enumerate() {
            match baseline.get(i) {
                Some(base) => {
                    count = count.saturating_add(
                        row.iter()
                            .filter(|(name, value)| base.get(*name) != Some(*value))
                            .count(),
                    );
                }
                None => count = count.saturating_add(row.len()),
            }
        }
        count
    }

    /// The row as `field name -> value`: the baseline merged with the edits.
    pub fn effective(&self, chunk: u16, key: i64) -> Option<BTreeMap<&'static str, Value>> {
        Some(
            self.view_row(chunk, key)?
                .into_iter()
                .map(|v| (v.name, v.value))
                .collect(),
        )
    }

    /// Every changed field with its baseline and new value, in (chunk, key, field) order. A row
    /// set lists each differing field as `rows[i].Field`, and a row's appearance or removal as
    /// `rows[i]` with the row counts.
    pub fn diff(&self) -> Vec<DiffEntry> {
        let mut out = Vec::new();
        for ((chunk, key), row) in &self.state.rows {
            let record = self.record(*chunk, *key);
            for (name, new) in row {
                let baseline = record.and_then(|r| {
                    self.fields(*chunk)
                        .iter()
                        .find(|f| f.name == name.as_str())
                        .and_then(|f| record_value(r, f))
                });
                out.push(DiffEntry {
                    chunk: *chunk,
                    key: *key,
                    field: name.clone(),
                    baseline,
                    new: new.clone(),
                    row_added: record.is_none(),
                });
            }
        }
        for ((chunk, key), rows) in &self.state.row_sets {
            let baseline = self.row_set_from_baseline(*chunk, *key);
            for (i, row) in rows.iter().enumerate() {
                match baseline.get(i) {
                    Some(base) => {
                        for (name, new) in row {
                            if base.get(name) == Some(new) {
                                continue;
                            }
                            out.push(DiffEntry {
                                chunk: *chunk,
                                key: *key,
                                field: format!("rows[{i}].{name}"),
                                baseline: base.get(name).cloned(),
                                new: new.clone(),
                                row_added: false,
                            });
                        }
                    }
                    None => out.push(DiffEntry {
                        chunk: *chunk,
                        key: *key,
                        field: format!("rows[{i}]"),
                        baseline: None,
                        new: Value::from(row.len()),
                        row_added: true,
                    }),
                }
            }
            for i in rows.len()..baseline.len() {
                out.push(DiffEntry {
                    chunk: *chunk,
                    key: *key,
                    field: format!("rows[{i}]"),
                    baseline: baseline.get(i).map(|row| Value::from(row.len())),
                    new: Value::Null,
                    row_added: false,
                });
            }
        }
        out
    }

    /// The smallest key above every key of the table that still fits the identity field.
    pub fn next_free_key(&self, chunk: u16) -> Option<i64> {
        let (_, width) = sf_mod::identity_key(chunk)?;
        let next = self.keys(chunk).into_iter().max().map_or(0, |m| m + 1);
        (next <= key_max(width)).then_some(next)
    }

    // ---- operations ------------------------------------------------------------------------

    /// Record `next` as the edits, remembering the old state for undo. No change, no snapshot.
    fn commit(&mut self, next: DocEdits) {
        if next == self.state {
            return;
        }
        let before = std::mem::replace(&mut self.state, next);
        let step = self.pending_step.take().unwrap_or_else(|| {
            Step::new(Owner::GameData, self.describe_change(&before, &self.state))
        });
        self.undo.push(before);
        if self.undo.len() > HISTORY_LIMIT {
            self.undo.remove(0);
        }
        self.redo.clear();
        self.revision = self.revision.wrapping_add(1);
        self.steps.note(step.owner(), step.name().to_string());
    }
    /// Run one edit's commit under a name of the caller's own: the Factions editor names the
    /// building it changed, the wizard names the faction it created. The name is used only when
    /// this action actually commits an edit; a refused or empty action notes nothing.
    ///
    /// The project History's hook API: an editor that commits through this document wraps its
    /// call here, one wrap per committed step.
    pub fn as_step<R>(&mut self, step: Step, action: impl FnOnce(&mut Self) -> R) -> R {
        let previous = self.pending_step.replace(step);
        let answer = action(self);
        self.pending_step = previous;
        answer
    }

    /// The steps committed since the shell last drained the hook, oldest first.
    pub fn take_steps(&mut self) -> Vec<Step> {
        self.steps.take()
    }

    /// This document's number: the shell forgets the table steps when a different document shows
    /// up under the same editor.
    pub fn serial(&self) -> u64 {
        self.serial
    }

    /// A field's value in the baseline (the game data, before any edit).
    fn baseline_value(&self, chunk: u16, key: i64, field: &str) -> Option<Value> {
        let f = self.resolve(chunk, field)?;
        record_value(self.record(chunk, key)?, f)
    }

    /// A sentence naming one committed edit, from the difference it made.
    fn describe_change(&self, before: &DocEdits, after: &DocEdits) -> String {
        let empty = FieldEdits::new();
        let mut chunks: std::collections::BTreeSet<u16> = std::collections::BTreeSet::new();
        let mut keys = 0usize;
        let mut fields = 0usize;
        let mut single: Option<OneChange> = None;
        let mut row_keys: std::collections::BTreeSet<(u16, i64)> =
            before.rows.keys().copied().collect();
        row_keys.extend(after.rows.keys().copied());
        for key in &row_keys {
            let old = before.rows.get(key).unwrap_or(&empty);
            let new = after.rows.get(key).unwrap_or(&empty);
            let mut names: std::collections::BTreeSet<&String> = old.keys().collect();
            names.extend(new.keys());
            let mut changed = 0usize;
            for field in names {
                // The effective value: the edit, else the baseline (a first edit's old value is
                // the game's, and a reset goes back to it).
                let a = old
                    .get(field)
                    .cloned()
                    .or_else(|| self.baseline_value(key.0, key.1, field));
                let b = new
                    .get(field)
                    .cloned()
                    .or_else(|| self.baseline_value(key.0, key.1, field));
                if a == b {
                    continue;
                }
                changed += 1;
                fields += 1;
                single = Some((*key, field.clone(), a, b));
            }
            if changed > 0 {
                keys += 1;
                chunks.insert(key.0);
            }
        }
        let mut set_keys: std::collections::BTreeSet<(u16, i64)> =
            before.row_sets.keys().copied().collect();
        set_keys.extend(after.row_sets.keys().copied());
        for key in set_keys {
            if before.row_sets.get(&key) == after.row_sets.get(&key) {
                continue;
            }
            keys += 1;
            fields += 1;
            chunks.insert(key.0);
            single = None;
        }
        if keys == 0 {
            return "an edit".to_string();
        }
        let table = |chunk: u16| {
            self.spec(chunk)
                .map_or_else(|| format!("#{chunk}"), |spec| spec.name.to_string())
        };
        match single {
            Some((key, field, a, b)) if keys == 1 && fields == 1 => {
                let row = self.display_name(key.0, key.1);
                let row = if row.trim().is_empty() {
                    format!("#{}", key.1)
                } else {
                    row
                };
                format!(
                    "{row}: {field} {} -> {}",
                    value_words(a.as_ref()),
                    value_words(b.as_ref())
                )
            }
            _ if keys == 1 => {
                let key = chunks.iter().next().copied().unwrap_or_default();
                let name = row_keys.iter().find(|(c, _)| *c == key);
                let row = name
                    .map(|(_, k)| self.display_name(key, *k))
                    .filter(|name| !name.trim().is_empty())
                    .unwrap_or_else(|| "one row".to_string());
                format!(
                    "{row}: {fields} value{}",
                    crate::ui::widgets::plural_suffix(fields)
                )
            }
            _ => {
                let tables: Vec<String> = chunks.iter().map(|chunk| table(*chunk)).collect();
                format!(
                    "{}: {keys} row{}, {fields} value{}",
                    tables.join(" + "),
                    crate::ui::widgets::plural_suffix(keys),
                    crate::ui::widgets::plural_suffix(fields)
                )
            }
        }
    }

    /// A copy of the edits, to lay an operation into.
    fn draft(&self) -> DocEdits {
        self.state.clone()
    }

    /// Lay one validated value into `next`, dropping it when it equals the baseline.
    fn put(&self, next: &mut EditSet, chunk: u16, key: i64, field: &'static Field, value: Value) {
        let baseline = self.record(chunk, key).and_then(|r| record_value(r, field));
        let in_baseline = self.has_baseline_row(chunk, key);
        let row = next.entry((chunk, key)).or_default();
        if baseline.as_ref() == Some(&value) {
            row.remove(field.name);
        } else {
            row.insert(field.name.to_string(), value);
        }
        if row.is_empty() && in_baseline {
            next.remove(&(chunk, key));
        }
    }

    /// The identity field and key range of an editable table.
    fn identity_of(&self, chunk: u16) -> Result<(&'static str, KeyWidth), EditError> {
        // A table the baseline does not carry is still editable when the schema names it: the
        // overlay creates a chunk the game data lacks (`sf_mod`'s merge builds a table absent
        // from the base) - that is how a mod adds a whole table, e.g. the 2037 race extension
        // (docs/spec/RACE-NEW.md).
        if !self.index.contains_key(&chunk) && fields::spec(chunk).is_none() {
            return Err(EditError::new(chunk, None, None, EditProblem::NoTable));
        }
        sf_mod::identity_key(chunk)
            .ok_or_else(|| EditError::new(chunk, None, None, EditProblem::NoIdentity))
    }

    /// Set one field of a row to `value`. The value is validated; a value equal to the baseline
    /// removes the edit. A key with a row set is edited through the set ([`Self::set_child_field`]),
    /// so the two forms never describe the same key.
    pub fn set_field(
        &mut self,
        chunk: u16,
        key: i64,
        field: &str,
        value: Value,
    ) -> Result<(), EditError> {
        let (identity, _) = self.identity_of(chunk)?;
        let f = self
            .resolve(chunk, field)
            .ok_or_else(|| EditError::new(chunk, Some(key), Some(field), EditProblem::NoField))?;
        if f.name == identity {
            return Err(EditError::new(
                chunk,
                Some(key),
                Some(f.name),
                EditProblem::IdentityField,
            ));
        }
        if !self.row_exists(chunk, key) {
            return Err(EditError::new(
                chunk,
                Some(key),
                Some(f.name),
                EditProblem::NoSuchRow,
            ));
        }
        let language = self
            .value_of(chunk, key, "Language")
            .and_then(|v| language_value(&v))
            .unwrap_or(sf_data::language::ENGLISH);
        let value = validate_value_in(f.kind, &value, language)
            .map_err(|p| EditError::new(chunk, Some(key), Some(f.name), p))?;
        // A per-field overlay row does not name its language, so a string of a row in another
        // code page is written as a row set, which does.
        let other_code_page = matches!(f.kind, Kind::Str(_))
            && sf_data::language::encoding(language) != encoding_rs::WINDOWS_1252;
        if self.state.row_sets.contains_key(&(chunk, key)) || other_code_page {
            return self.set_child_field(chunk, key, 0, f.name, value);
        }
        let mut next = self.draft();
        self.put(&mut next.rows, chunk, key, f, value);
        self.commit(next);
        Ok(())
    }

    /// Set one field on several rows in **one** undo step (UX-14's "set for all").
    ///
    /// Every key is validated against the same field and value, so a catalogue kind's whole
    /// selection is edited at once. A key addressed by a row set is skipped (that form is edited
    /// through [`Self::set_child_field`]); the answer is how many rows the value landed on. A
    /// value equal to a row's baseline takes that row's edit away, exactly as [`Self::set_field`].
    pub fn set_field_many(
        &mut self,
        chunk: u16,
        keys: &[i64],
        field: &str,
        value: Value,
    ) -> Result<usize, EditError> {
        let (identity, _) = self.identity_of(chunk)?;
        let f = self
            .resolve(chunk, field)
            .ok_or_else(|| EditError::new(chunk, None, Some(field), EditProblem::NoField))?;
        if f.name == identity {
            return Err(EditError::new(
                chunk,
                None,
                Some(f.name),
                EditProblem::IdentityField,
            ));
        }
        let value = validate_value(f.kind, &value)
            .map_err(|p| EditError::new(chunk, None, Some(f.name), p))?;
        let mut next = self.draft();
        let mut changed = 0usize;
        for &key in keys {
            if !self.row_exists(chunk, key) || self.state.row_sets.contains_key(&(chunk, key)) {
                continue;
            }
            self.put(&mut next.rows, chunk, key, f, value.clone());
            changed += 1;
        }
        self.commit(next);
        Ok(changed)
    }

    /// Put several rows back to the game's values in **one** undo step; the answer is how many of
    /// them carried an edit (a per-field edit or a row set).
    pub fn reset_rows(&mut self, chunk: u16, keys: &[i64]) -> usize {
        let mut next = self.draft();
        let mut reset = 0usize;
        for &key in keys {
            if next.rows.remove(&(chunk, key)).is_some() {
                reset += 1;
            }
            if next.row_sets.remove(&(chunk, key)).is_some() {
                reset += 1;
            }
        }
        self.commit(next);
        reset
    }

    /// Drop the edit of one field (back to the baseline's value).
    pub fn reset_field(&mut self, chunk: u16, key: i64, field: &str) -> Result<(), EditError> {
        let (identity, _) = self.identity_of(chunk)?;
        let f = self
            .resolve(chunk, field)
            .ok_or_else(|| EditError::new(chunk, Some(key), Some(field), EditProblem::NoField))?;
        if f.name == identity {
            return Err(EditError::new(
                chunk,
                Some(key),
                Some(f.name),
                EditProblem::IdentityField,
            ));
        }
        let mut next = self.draft();
        if let Some(row) = next.rows.get_mut(&(chunk, key)) {
            row.remove(f.name);
            if row.is_empty() && self.has_baseline_row(chunk, key) {
                next.rows.remove(&(chunk, key));
            }
        }
        self.commit(next);
        Ok(())
    }

    /// Drop every edit of a row — its per-field edits and its row set; an added row disappears.
    pub fn reset_row(&mut self, chunk: u16, key: i64) {
        let mut next = self.draft();
        next.rows.remove(&(chunk, key));
        next.row_sets.remove(&(chunk, key));
        self.commit(next);
    }

    /// Check that `key` can address a new row of the table.
    fn check_new_key(&self, chunk: u16, key: i64) -> Result<&'static str, EditError> {
        let (identity, width) = self.identity_of(chunk)?;
        let max = key_max(width);
        if key < 0 || key > max {
            return Err(EditError::new(
                chunk,
                Some(key),
                Some(identity),
                EditProblem::KeyOutOfRange { max },
            ));
        }
        if self.row_exists(chunk, key) {
            return Err(EditError::new(
                chunk,
                Some(key),
                Some(identity),
                EditProblem::RowExists,
            ));
        }
        Ok(identity)
    }

    /// Add a row with a new key; every other field starts at zero.
    pub fn add_row(&mut self, chunk: u16, key: i64) -> Result<(), EditError> {
        let identity = self.check_new_key(chunk, key)?;
        let mut next = self.draft();
        let mut row = FieldEdits::new();
        row.insert(identity.to_string(), Value::from(key));
        next.rows.insert((chunk, key), row);
        self.commit(next);
        Ok(())
    }

    /// The column of the text table that holds the words.
    fn text_field(&self) -> &'static str {
        if self.resolve(TEXT, "String").is_some() {
            "String"
        } else {
            "Text"
        }
    }

    /// The smallest key above every key of the table, counting the rows `next` already added.
    fn free_key_in(&self, next: &DocEdits, chunk: u16) -> Result<i64, EditError> {
        let (identity, width) = self.identity_of(chunk)?;
        let top = self
            .keys(chunk)
            .into_iter()
            .chain(
                next.rows
                    .keys()
                    .chain(next.row_sets.keys())
                    .filter(|(c, _)| *c == chunk)
                    .map(|(_, k)| *k),
            )
            .max()
            .map_or(0, |m| m + 1);
        if top > key_max(width) {
            return Err(EditError::new(
                chunk,
                Some(top),
                Some(identity),
                EditProblem::KeyOutOfRange {
                    max: key_max(width),
                },
            ));
        }
        Ok(top)
    }

    /// Lay a copy of `key`'s row, its editable child tables and its name text into `next`;
    /// returns the new key. A unit also gets a copy of its creature row.
    fn duplicate_into(&self, next: &mut DocEdits, chunk: u16, key: i64) -> Result<i64, EditError> {
        let (identity, _) = self.identity_of(chunk)?;
        if !self.row_exists(chunk, key) {
            return Err(EditError::new(
                chunk,
                Some(key),
                Some(identity),
                EditProblem::NoSuchRow,
            ));
        }
        let new = self.free_key_in(next, chunk)?;
        let mut row = FieldEdits::new();
        for field in self.fields(chunk) {
            let value = if field.name == identity {
                Value::from(new)
            } else {
                self.value_of(chunk, key, field.name)
                    .unwrap_or_else(|| default_value(field.kind))
            };
            row.insert(field.name.to_string(), value);
        }
        next.rows.insert((chunk, new), row);
        // The copy gets a name text of its own, so renaming it never renames the original.
        if let Some(old_text) = self
            .value_of(chunk, key, "StringID")
            .and_then(|v| v.as_i64())
            .filter(|id| *id != 0 && self.has_table(TEXT))
        {
            let new_text = self.free_key_in(next, TEXT)?;
            let suffix = self.text_field();
            let rows: Vec<FieldEdits> = self
                .current_row_set(TEXT, old_text)
                .into_iter()
                .map(|mut r| {
                    if let Some(id_field) = sf_mod::identity_field(TEXT) {
                        r.insert(id_field.to_string(), Value::from(new_text));
                    }
                    if let Some(Value::String(s)) = r.get(suffix).cloned() {
                        r.insert(suffix.to_string(), Value::String(format!("{s} (copy)")));
                    }
                    r
                })
                .collect();
            if !rows.is_empty() {
                next.row_sets.insert((TEXT, new_text), rows);
                if let Some(r) = next.rows.get_mut(&(chunk, new)) {
                    r.insert("StringID".to_string(), Value::from(new_text));
                }
            }
        }
        for child in super::presets::children_of(chunk).filter(|c| c.editable) {
            let rows = self.current_row_set(child.chunk, key);
            if rows.is_empty() {
                continue;
            }
            let rows = rows
                .into_iter()
                .map(|mut r| {
                    r.insert(child.key_field.to_string(), Value::from(new));
                    r
                })
                .collect();
            next.row_sets.insert((child.chunk, new), rows);
        }
        if chunk == 2024 && self.has_table(2005) {
            if let Some(creature) = self
                .value_of(chunk, key, "CreoID")
                .and_then(|v| v.as_i64())
                .filter(|c| self.row_exists(2005, *c))
            {
                let copy = self.duplicate_into(next, 2005, creature)?;
                if let Some(r) = next.rows.get_mut(&(chunk, new)) {
                    r.insert("CreoID".to_string(), Value::from(copy));
                }
            }
        }
        Ok(new)
    }

    /// Duplicate a row as a new entry (the unit's creature, loot, equipment, spells and costs, an
    /// item's stats, a building's costs, and the name text are copied too) in one undo step.
    /// Returns the new row's key.
    pub fn duplicate_row(&mut self, chunk: u16, key: i64) -> Result<i64, EditError> {
        let mut next = self.draft();
        let new = self.duplicate_into(&mut next, chunk, key)?;
        self.commit(next);
        Ok(new)
    }

    /// Rename: set the words of a text id in the document's language (the other languages keep
    /// theirs). The text table's row set for the id is the edit, so undo and the overlay follow.
    pub fn set_text(&mut self, id: u16, words: &str) -> Result<(), EditError> {
        let field = self.text_field();
        let f = self
            .resolve(TEXT, field)
            .ok_or_else(|| EditError::new(TEXT, Some(i64::from(id)), None, EditProblem::NoField))?;
        let mut rows = self.current_row_set(TEXT, i64::from(id));
        let language = u64::from(self.language);
        let at = rows
            .iter()
            .position(|r| r.get("Language").and_then(Value::as_u64) == Some(language))
            .or(if rows.is_empty() { None } else { Some(0) });
        let written = at
            .and_then(|i| rows.get(i))
            .and_then(|r| r.get("Language"))
            .and_then(language_value)
            .unwrap_or(self.language);
        let words = validate_value_in(f.kind, &Value::String(words.to_string()), written)
            .map_err(|p| EditError::new(TEXT, Some(i64::from(id)), Some(f.name), p))?;
        match at {
            Some(i) => {
                if let Some(r) = rows.get_mut(i) {
                    r.insert(field.to_string(), words);
                }
            }
            None => {
                let (identity, _) = self.identity_of(TEXT)?;
                let mut row = FieldEdits::new();
                for f in self.fields(TEXT) {
                    let value = if f.name == identity {
                        Value::from(i64::from(id))
                    } else if f.name == "Language" {
                        Value::from(language)
                    } else if f.name == field {
                        words.clone()
                    } else {
                        default_value(f.kind)
                    };
                    row.insert(f.name.to_string(), value);
                }
                rows.push(row);
            }
        }
        let mut next = self.draft();
        self.put_row_set(&mut next, TEXT, i64::from(id), rows);
        self.commit(next);
        Ok(())
    }

    /// Every language's words of a text id, ascending by language: the text table's effective row
    /// set (the project's edit first, else the baseline), so a language a project added shows too.
    pub fn text_languages(&self, id: u16) -> Vec<(u8, String)> {
        // The baseline lookup reads the prebuilt text map: scanning the 176k-row text table per
        // id made the names check and the Look tab take seconds per frame.
        let Some(rows) = self.state.row_sets.get(&(TEXT, i64::from(id))) else {
            let mut out = self.texts.get(&id).cloned().unwrap_or_default();
            out.sort_by_key(|(language, _)| *language);
            out.dedup_by_key(|(language, _)| *language);
            return out;
        };
        let field = self.text_field();
        let mut out: Vec<(u8, String)> = rows
            .iter()
            .filter_map(|row| {
                let language = row
                    .get("Language")
                    .and_then(Value::as_u64)
                    .and_then(|l| u8::try_from(l).ok())
                    .unwrap_or(0);
                let words = row.get(field).and_then(Value::as_str)?;
                Some((language, words.to_string()))
            })
            .collect();
        if out.is_empty() {
            // A text table without a Language column (or an id the table does not carry): the
            // plain words of the id in the document's language.
            if let Some(words) = self.texts.get(&id).and_then(|rows| rows.first()) {
                out.push((self.language, words.1.clone()));
            }
        }
        out.sort_by_key(|(language, _)| *language);
        out.dedup_by_key(|(language, _)| *language);
        out
    }

    /// Set one language's words of a text id (EDITOR-FACTION-9). The edit is the text
    /// table's **whole row set** for the id, so every other language keeps its words, undo takes
    /// the one language back and the overlay carries the set. A language the id lacks gains a row.
    pub fn set_text_in(&mut self, id: u16, language: u8, words: &str) -> Result<(), EditError> {
        let field = self.text_field();
        let f = self
            .resolve(TEXT, field)
            .ok_or_else(|| EditError::new(TEXT, Some(i64::from(id)), None, EditProblem::NoField))?;
        let words = validate_value_in(f.kind, &Value::String(words.to_string()), language)
            .map_err(|p| EditError::new(TEXT, Some(i64::from(id)), Some(f.name), p))?;
        let mut rows = self.current_row_set(TEXT, i64::from(id));
        let wanted = u64::from(language);
        let at = rows
            .iter()
            .position(|r| r.get("Language").and_then(Value::as_u64) == Some(wanted));
        match at {
            Some(i) => {
                if let Some(r) = rows.get_mut(i) {
                    r.insert(field.to_string(), words);
                }
            }
            None => {
                let mut row = FieldEdits::new();
                for f in self.fields(TEXT) {
                    let value = if f.name == field {
                        words.clone()
                    } else if f.name == "Language" {
                        Value::from(i64::from(language))
                    } else if sf_mod::identity_field(TEXT) == Some(f.name) {
                        Value::from(i64::from(id))
                    } else {
                        default_value(f.kind)
                    };
                    row.insert(f.name.to_string(), value);
                }
                rows.push(row);
            }
        }
        let mut next = self.draft();
        self.put_row_set(&mut next, TEXT, i64::from(id), rows);
        self.commit(next);
        Ok(())
    }

    /// Set **every** language's words of a text id in one undo step: every row the id carries
    /// and every language the database carries whose code page can store the words. Returns the
    /// languages written. A language the id lacks gains a row when the database has the column.
    pub fn set_text_all(&mut self, id: u16, words: &str) -> Result<Vec<u8>, EditError> {
        let field = self.text_field();
        let f = self
            .resolve(TEXT, field)
            .ok_or_else(|| EditError::new(TEXT, Some(i64::from(id)), None, EditProblem::NoField))?;
        let mut languages: Vec<u8> = self.languages();
        if languages.is_empty() {
            languages.push(self.language);
        }
        for (language, _) in self.text_languages(id) {
            if !languages.contains(&language) {
                languages.push(language);
            }
        }
        languages.sort_unstable();
        languages.dedup();
        let mut rows = self.current_row_set(TEXT, i64::from(id));
        let mut written = Vec::new();
        for language in languages {
            if sf_data::language::encode_text(words, language).is_none() {
                continue;
            }
            let value = validate_value_in(f.kind, &Value::String(words.to_string()), language)
                .map_err(|p| EditError::new(TEXT, Some(i64::from(id)), Some(f.name), p))?;
            match rows
                .iter_mut()
                .find(|r| r.get("Language").and_then(Value::as_u64) == Some(u64::from(language)))
            {
                Some(row) => {
                    row.insert(field.to_string(), value);
                }
                None => {
                    let mut row = FieldEdits::new();
                    for f in self.fields(TEXT) {
                        let value = if f.name == field {
                            value.clone()
                        } else if f.name == "Language" {
                            Value::from(i64::from(language))
                        } else if sf_mod::identity_field(TEXT) == Some(f.name) {
                            Value::from(i64::from(id))
                        } else {
                            default_value(f.kind)
                        };
                        row.insert(f.name.to_string(), value);
                    }
                    rows.push(row);
                }
            }
            written.push(language);
        }
        if written.is_empty() {
            return Err(EditError::new(
                TEXT,
                Some(i64::from(id)),
                Some(f.name),
                EditProblem::Unencodable,
            ));
        }
        let mut next = self.draft();
        self.put_row_set(&mut next, TEXT, i64::from(id), rows);
        self.commit(next);
        Ok(written)
    }

    /// Delete a keyed row: the edit is an empty row set, which the overlay writes as the key's
    /// rows being replaced by none. A row that exists only in the edits is dropped from them.
    /// The rows that name the deleted key (a reference field elsewhere) are the author's to fix;
    /// the validation reports them.
    pub fn remove_row(&mut self, chunk: u16, key: i64) -> Result<(), EditError> {
        self.identity_of(chunk)?;
        if !self.row_exists(chunk, key) {
            return Err(EditError::new(
                chunk,
                Some(key),
                sf_mod::identity_field(chunk),
                EditProblem::NoSuchRow,
            ));
        }
        let mut next = self.draft();
        self.put_row_set(&mut next, chunk, key, Vec::new());
        // A row that lives only in the edits (a copied or added row) has no baseline to delete:
        // drop its per-field edit so the row is gone.
        if self.baseline_rows(chunk, key).is_empty() {
            next.rows.remove(&(chunk, key));
        }
        self.commit(next);
        Ok(())
    }

    /// Delete a row the mod added (a key with no record in the game's data) in **one** undo
    /// step, together with what creating it wrote: its child tables under the same key, the
    /// name text it made (when that text is new too) and, for a unit, the copy of its creature
    /// no other unit names. A row of the game's own data is left alone (reset it instead) and
    /// `false` is returned.
    pub fn delete_added_row(&mut self, chunk: u16, key: i64) -> bool {
        if self.has_baseline_row(chunk, key) || !self.row_exists(chunk, key) {
            return false;
        }
        let mut next = self.draft();
        self.drop_added_key(&mut next, chunk, key);
        self.commit(next);
        true
    }

    /// Take an added row out of `next` (see [`Self::delete_added_row`]). The row's values are
    /// read from `next` first, then from the document, because `next` is where its edits are.
    fn drop_added_key(&self, next: &mut DocEdits, chunk: u16, key: i64) {
        let value = |name: &str| -> Option<i64> {
            next.rows
                .get(&(chunk, key))
                .and_then(|row| row.get(name))
                .and_then(Value::as_i64)
                .or_else(|| {
                    next.row_sets
                        .get(&(chunk, key))
                        .and_then(|rows| rows.first())
                        .and_then(|row| row.get(name))
                        .and_then(Value::as_i64)
                })
                .or_else(|| self.value_of(chunk, key, name).and_then(|v| v.as_i64()))
        };
        let text = value("StringID").and_then(|t| u16::try_from(t).ok());
        let creature = if chunk == UNITS {
            value("CreoID").filter(|creature| *creature != 0)
        } else {
            None
        };
        next.rows.remove(&(chunk, key));
        next.row_sets.remove(&(chunk, key));
        for child in super::presets::children_of(chunk) {
            next.rows.remove(&(child.chunk, key));
            next.row_sets.remove(&(child.chunk, key));
        }
        // The name text a duplicate made is new; the game's own text is never touched.
        if let Some(id) = text {
            if !self.has_baseline_row(TEXT, i64::from(id)) {
                next.rows.remove(&(TEXT, i64::from(id)));
                next.row_sets.remove(&(TEXT, i64::from(id)));
            }
        }
        // A duplicated unit owns a copy of its creature: it goes when no other unit names it.
        if let Some(creature) = creature {
            let named_elsewhere = self.keys(UNITS).into_iter().any(|other| {
                other != key
                    && self
                        .value_of(UNITS, other, "CreoID")
                        .and_then(|v| v.as_i64())
                        == Some(creature)
            });
            if !named_elsewhere && !self.has_baseline_row(CREATURES, creature) {
                self.drop_added_key(next, CREATURES, creature);
            }
        }
    }

    /// Delete several keyed rows as **one** undo step: a key with baseline rows becomes an empty
    /// row set, a key that lives only in the edits is dropped. Returns how many keys went.
    pub fn remove_rows(&mut self, keys: &[(u16, i64)]) -> usize {
        let mut next = self.draft();
        let mut removed = 0usize;
        for &(chunk, key) in keys {
            if self.identity_of(chunk).is_err() || !self.row_exists(chunk, key) {
                continue;
            }
            self.put_row_set(&mut next, chunk, key, Vec::new());
            if self.baseline_rows(chunk, key).is_empty() {
                next.rows.remove(&(chunk, key));
            }
            removed += 1;
        }
        if removed > 0 {
            self.commit(next);
        }
        removed
    }

    // ---- a key whose rows are a set --------------------------------------------------------

    /// The row set a key shows after the edits (see [`Self::child_rows`]).
    fn current_row_set(&self, chunk: u16, key: i64) -> Vec<FieldEdits> {
        match self.state.row_sets.get(&(chunk, key)) {
            Some(rows) => rows.clone(),
            None => self.row_set_from_baseline(chunk, key),
        }
    }

    /// Lay a key's rows into `next`: the per-field edit of the key is folded into the set and
    /// removed, because the overlay format refuses a key addressed both ways; a set equal to the
    /// baseline again is dropped, so "unchanged" stays "no edit".
    fn put_row_set(&self, next: &mut DocEdits, chunk: u16, key: i64, rows: Vec<FieldEdits>) {
        next.rows.remove(&(chunk, key));
        if rows.is_empty() {
            // An empty set deletes the key's rows. With no baseline row it deletes nothing, so
            // it is not an edit (the merge would leave the chunk as it is).
            if self.baseline_rows(chunk, key).is_empty() {
                next.row_sets.remove(&(chunk, key));
            } else {
                next.row_sets.insert((chunk, key), rows);
            }
            return;
        }
        // A set that equals the baseline row for row is not an edit. Compare without the
        // identity field so an unchanged row's identity does not by itself differ.
        let baseline = self.row_set_from_baseline(chunk, key);
        let identity = sf_mod::identity_field(chunk);
        let same = rows.len() == baseline.len()
            && rows.iter().zip(&baseline).all(|(a, b)| {
                a.iter().all(|(name, value)| {
                    Some(name.as_str()) == identity || b.get(name) == Some(value)
                }) && b
                    .iter()
                    .all(|(name, _)| Some(name.as_str()) == identity || a.contains_key(name))
            });
        if same {
            next.row_sets.remove(&(chunk, key));
        } else {
            next.row_sets.insert((chunk, key), rows);
        }
    }

    /// Set one field of one row of a key's set. The row set is materialised first (from the
    /// baseline and the key's per-field edit, if any). The value is validated.
    pub fn set_child_field(
        &mut self,
        chunk: u16,
        key: i64,
        index: usize,
        field: &str,
        value: Value,
    ) -> Result<(), EditError> {
        let (identity, _) = self.identity_of(chunk)?;
        let f = self
            .resolve(chunk, field)
            .ok_or_else(|| EditError::new(chunk, Some(key), Some(field), EditProblem::NoField))?;
        if f.name == identity {
            return Err(EditError::new(
                chunk,
                Some(key),
                Some(f.name),
                EditProblem::IdentityField,
            ));
        }
        if !self.row_exists(chunk, key) {
            return Err(EditError::new(
                chunk,
                Some(key),
                Some(f.name),
                EditProblem::NoSuchRow,
            ));
        }
        let mut rows = self.current_row_set(chunk, key);
        let language = rows
            .get(index)
            .and_then(row_language)
            .unwrap_or(sf_data::language::ENGLISH);
        let value = validate_value_in(f.kind, &value, language)
            .map_err(|p| EditError::new(chunk, Some(key), Some(f.name), p))?;
        let Some(row) = rows.get_mut(index) else {
            return Err(EditError::new(
                chunk,
                Some(key),
                Some(f.name),
                EditProblem::NoSuchRow,
            ));
        };
        row.insert(f.name.to_string(), value);
        let mut next = self.draft();
        self.put_row_set(&mut next, chunk, key, rows);
        self.commit(next);
        Ok(())
    }

    /// Add a row to a key's set; every field except the identity starts at zero.
    ///
    /// The key needs no row of its own in this table: `2031` is keyed by the building, so a
    /// building whose costs are empty has no row to extend, and adding its first cost is exactly
    /// this case. The key must fit the table's identity width.
    pub fn add_child_row(&mut self, chunk: u16, key: i64) -> Result<(), EditError> {
        let (identity, width) = self.identity_of(chunk)?;
        if !(0..=key_max(width)).contains(&key) {
            return Err(EditError::new(
                chunk,
                Some(key),
                Some(identity),
                EditProblem::KeyOutOfRange {
                    max: key_max(width),
                },
            ));
        }
        let mut rows = self.current_row_set(chunk, key);
        let mut row = FieldEdits::new();
        for field in self.fields(chunk) {
            let value = if field.name == identity {
                Value::from(key)
            } else {
                default_value(field.kind)
            };
            row.insert(field.name.to_string(), value);
        }
        rows.push(row);
        let mut next = self.draft();
        self.put_row_set(&mut next, chunk, key, rows);
        self.commit(next);
        Ok(())
    }

    /// Remove one row of a key's set. Removing the last row leaves a set with no rows, which
    /// deletes every row of the key.
    pub fn remove_child_row(
        &mut self,
        chunk: u16,
        key: i64,
        index: usize,
    ) -> Result<(), EditError> {
        let (identity, _) = self.identity_of(chunk)?;
        let mut rows = self.current_row_set(chunk, key);
        if index >= rows.len() {
            return Err(EditError::new(
                chunk,
                Some(key),
                Some(identity),
                EditProblem::NoSuchRow,
            ));
        }
        rows.remove(index);
        let mut next = self.draft();
        self.put_row_set(&mut next, chunk, key, rows);
        self.commit(next);
        Ok(())
    }

    /// Merge an edit set (an imported overlay) over the current one as a single undo step. Every
    /// field is validated first; nothing is applied when one is refused.
    pub fn merge_edits(&mut self, incoming: &EditSet) -> Result<(), EditError> {
        let mut next = self.draft();
        self.merge_rows_into(&mut next, incoming)?;
        self.commit(next);
        Ok(())
    }

    fn merge_rows_into(&self, next: &mut DocEdits, incoming: &EditSet) -> Result<(), EditError> {
        for ((chunk, key), row) in incoming {
            let (identity, _) = self.identity_of(*chunk)?;
            if !self.row_exists(*chunk, *key) && !next.rows.contains_key(&(*chunk, *key)) {
                let identity = self.check_new_key(*chunk, *key)?;
                let mut fresh = FieldEdits::new();
                fresh.insert(identity.to_string(), Value::from(*key));
                next.rows.insert((*chunk, *key), fresh);
            }
            let language = row_language(row)
                .or_else(|| {
                    self.value_of(*chunk, *key, "Language")
                        .and_then(|v| language_value(&v))
                })
                .unwrap_or(sf_data::language::ENGLISH);
            for (name, value) in row {
                let f = self.resolve(*chunk, name).ok_or_else(|| {
                    EditError::new(
                        *chunk,
                        Some(*key),
                        Some(name.as_str()),
                        EditProblem::NoField,
                    )
                })?;
                let value = validate_value_in(f.kind, value, language)
                    .map_err(|p| EditError::new(*chunk, Some(*key), Some(f.name), p))?;
                if f.name == identity {
                    if value.as_i64() != Some(*key) {
                        return Err(EditError::new(
                            *chunk,
                            Some(*key),
                            Some(f.name),
                            EditProblem::IdentityField,
                        ));
                    }
                    continue;
                }
                self.put(&mut next.rows, *chunk, *key, f, value);
            }
        }
        Ok(())
    }

    /// Merge row sets (an imported overlay's `row_sets`) as one undo step, validated first.
    pub fn merge_row_sets(&mut self, incoming: &RowSetEdits) -> Result<(), EditError> {
        let mut next = self.draft();
        self.merge_sets_into(&mut next, incoming)?;
        self.commit(next);
        Ok(())
    }

    fn merge_sets_into(
        &self,
        next: &mut DocEdits,
        incoming: &RowSetEdits,
    ) -> Result<(), EditError> {
        for ((chunk, key), rows) in incoming {
            let (identity, _) = self.identity_of(*chunk)?;
            let mut normal: Vec<FieldEdits> = Vec::with_capacity(rows.len());
            for row in rows {
                let mut fields = FieldEdits::new();
                let language = row_language(row).unwrap_or(sf_data::language::ENGLISH);
                for (name, value) in row {
                    let f = self.resolve(*chunk, name).ok_or_else(|| {
                        EditError::new(
                            *chunk,
                            Some(*key),
                            Some(name.as_str()),
                            EditProblem::NoField,
                        )
                    })?;
                    let value = validate_value_in(f.kind, value, language)
                        .map_err(|p| EditError::new(*chunk, Some(*key), Some(f.name), p))?;
                    if f.name == identity {
                        if value.as_i64() != Some(*key) {
                            return Err(EditError::new(
                                *chunk,
                                Some(*key),
                                Some(f.name),
                                EditProblem::IdentityField,
                            ));
                        }
                        continue;
                    }
                    fields.insert(f.name.to_string(), value);
                }
                // A row may leave the identity out; the set's key is every row's key.
                fields.insert(identity.to_string(), Value::from(*key));
                for field in self.fields(*chunk) {
                    fields
                        .entry(field.name.to_string())
                        .or_insert_with(|| default_value(field.kind));
                }
                normal.push(fields);
            }
            self.put_row_set(next, *chunk, *key, normal);
        }
        Ok(())
    }

    /// Merge a whole imported overlay (both forms) as **one** undo step: a refused value leaves
    /// the document exactly as it was.
    pub fn merge_doc_edits(&mut self, incoming: &DocEdits) -> Result<(), EditError> {
        let mut next = self.draft();
        self.merge_rows_into(&mut next, &incoming.rows)?;
        self.merge_sets_into(&mut next, &incoming.row_sets)?;
        self.commit(next);
        Ok(())
    }

    /// Step back one edit. `false` when there is nothing to undo.
    pub fn undo(&mut self) -> bool {
        match self.undo.pop() {
            Some(before) => {
                let now = std::mem::replace(&mut self.state, before);
                self.redo.push(now);
                self.revision = self.revision.wrapping_add(1);
                true
            }
            None => false,
        }
    }

    /// Step forward again. `false` when there is nothing to redo.
    pub fn redo(&mut self) -> bool {
        match self.redo.pop() {
            Some(after) => {
                let now = std::mem::replace(&mut self.state, after);
                self.undo.push(now);
                self.revision = self.revision.wrapping_add(1);
                true
            }
            None => false,
        }
    }

    /// A number that changes with every edit, undo and redo (a reader's "is this out of date?").
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }
}

/// A `Language` column's value as a language index.
fn language_value(value: &Value) -> Option<u8> {
    value.as_u64().and_then(|l| u8::try_from(l).ok())
}

/// The language a row of edits names (only the text table has the column).
pub fn row_language(row: &FieldEdits) -> Option<u8> {
    row.iter()
        .find(|(name, _)| {
            name.eq_ignore_ascii_case("Language") || name.eq_ignore_ascii_case("LanguageID")
        })
        .and_then(|(_, value)| language_value(value))
}

/// The text ids: text id -> every `(language, string)` row, in file order. The display reads the
/// chosen language, else the lowest one the id carries.
fn build_texts(db: &Database) -> HashMap<u16, Vec<(u8, String)>> {
    let mut out: HashMap<u16, Vec<(u8, String)>> = HashMap::new();
    let Some(table) = db.table(TEXT) else {
        return out;
    };
    let alt = table.variant == 1;
    for record in table.iter() {
        let (id, language, text) = if alt {
            (
                record.u16("StringID"),
                Some(0u8),
                record.display_text("Text"),
            )
        } else {
            (
                record.u16("ID"),
                record.u8("Language"),
                record.display_text("String"),
            )
        };
        let (Some(id), Some(language), Some(text)) = (id, language, text) else {
            continue;
        };
        if text.is_empty() {
            continue;
        }
        let rows = out.entry(id).or_default();
        rows.push((language, text));
    }
    // A row's own language order is the file's; the lookup wants the lowest first.
    for rows in out.values_mut() {
        rows.sort_by_key(|(language, _)| *language);
    }
    out
}

/// A value as the History's sentence shows it: short, and `(unset)` for a removed edit.
fn value_words(value: Option<&Value>) -> String {
    match value {
        None | Some(Value::Null) => "(unset)".to_string(),
        Some(Value::String(text)) => {
            let mut out: String = text.chars().take(32).collect();
            if text.chars().count() > 32 {
                out.push('…');
            }
            out
        }
        Some(other) => other.to_string(),
    }
}

#[cfg(test)]
pub(crate) mod testutil {
    //! A synthetic database for the dbedit tests: no install needed.

    use super::*;

    /// A ChunkFile v2 image, the schema `GameData.cff` uses (the layout `sf-mod`'s own tests
    /// build).
    pub fn cff(chunks: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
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

    /// A 76-byte `spells` record: `SpellID` (u16 at 0) and `ManaUsage` (u16 at 16).
    pub fn spell(id: u16, mana: u16) -> Vec<u8> {
        let mut r = vec![0u8; 76];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[16..18].copy_from_slice(&mana.to_le_bytes());
        r
    }

    /// A document over a `spells` table with rows 1 (mana 10) and 2 (mana 20).
    pub fn spells_doc() -> TableDoc {
        let db = Database::parse(&cff(&[(2002, 3, [spell(1, 10), spell(2, 20)].concat())]))
            .expect("fixture parses");
        TableDoc::new(db)
    }

    /// A 5-byte `unit_spells` record: `UnitID u16 @0, Count u8 @2, SpellID u16 @3`.
    pub fn unit_spell(unit: u16, count: u8, spell: u16) -> Vec<u8> {
        let mut r = vec![0u8; 5];
        r[0..2].copy_from_slice(&unit.to_le_bytes());
        r[2] = count;
        r[3..5].copy_from_slice(&spell.to_le_bytes());
        r
    }

    /// A document over `unit_spells`: unit 1 owns two rows, unit 2 one.
    pub fn unit_spells_doc() -> TableDoc {
        let payload = [
            unit_spell(1, 0, 100),
            unit_spell(1, 1, 200),
            unit_spell(2, 0, 300),
        ]
        .concat();
        let db = Database::parse(&cff(&[(2026, 1, payload)])).expect("fixture parses");
        TableDoc::new(db)
    }

    /// One record of a table's field map, with the named integer values laid in.
    pub fn row(chunk: u16, values: &[(&str, i64)]) -> Vec<u8> {
        let spec = sf_data::fields::spec(chunk).expect("fixture table has a field map");
        let mut out = vec![0u8; usize::from(spec.record_size)];
        let mut at = 0usize;
        for field in spec.fields {
            if let Some((_, value)) = values.iter().find(|(n, _)| *n == field.name) {
                let size = field.kind.size();
                let bytes = (*value as u64).to_le_bytes();
                if let Some(slot) = out.get_mut(at..at.saturating_add(size)) {
                    for (dst, src) in slot.iter_mut().zip(bytes) {
                        *dst = src;
                    }
                }
            }
            at = at.saturating_add(field.kind.size());
        }
        out
    }
}

#[cfg(test)]
mod tests {
    use super::testutil::*;
    use super::*;
    use serde_json::json;

    const SPELLS: u16 = 2002;

    #[test]
    fn rows_are_keyed_by_the_identity_field() {
        let doc = spells_doc();
        assert_eq!(doc.identity(SPELLS), Some("SpellID"));
        assert_eq!(doc.keys(SPELLS), vec![1, 2]);
        assert_eq!(doc.value_of(SPELLS, 2, "ManaUsage"), Some(json!(20)));
        // An alias resolves to the canonical field.
        assert_eq!(doc.value_of(SPELLS, 2, "ManaCost"), Some(json!(20)));
    }

    #[test]
    fn set_field_edits_and_effective_merges() {
        let mut doc = spells_doc();
        doc.set_field(SPELLS, 1, "ManaUsage", json!(55)).unwrap();
        assert!(doc.is_changed(SPELLS, 1));
        assert!(!doc.is_changed(SPELLS, 2));
        let row = doc.effective(SPELLS, 1).unwrap();
        assert_eq!(row.get("ManaUsage"), Some(&json!(55)));
        assert_eq!(row.get("SpellID"), Some(&json!(1)));
        // The baseline is untouched.
        assert_eq!(
            doc.baseline().table(SPELLS).unwrap().records[0].u16("ManaUsage"),
            Some(10)
        );
        assert_eq!(doc.changed_fields(), 1);
    }

    #[test]
    fn setting_the_baseline_value_is_no_edit() {
        let mut doc = spells_doc();
        doc.set_field(SPELLS, 1, "ManaUsage", json!(55)).unwrap();
        doc.set_field(SPELLS, 1, "ManaUsage", json!(10)).unwrap();
        assert!(doc.edits().is_empty());
    }

    #[test]
    fn reset_field_and_reset_row() {
        let mut doc = spells_doc();
        doc.set_field(SPELLS, 1, "ManaUsage", json!(55)).unwrap();
        doc.set_field(SPELLS, 1, "EffectPower", json!(7)).unwrap();
        doc.reset_field(SPELLS, 1, "ManaUsage").unwrap();
        assert_eq!(doc.edits().get(&(SPELLS, 1)).map(|r| r.len()), Some(1));
        doc.reset_row(SPELLS, 1);
        assert!(doc.edits().is_empty());
    }

    /// A "set for all" over a selection is one commit: one undo step, one History row, and every
    /// chosen row carries the value (UX-14).
    #[test]
    fn a_bulk_set_edits_every_row_in_one_undo_step() {
        let mut doc = spells_doc();
        let changed = doc
            .set_field_many(SPELLS, &[1, 2], "ManaUsage", json!(42))
            .unwrap();
        assert_eq!(changed, 2);
        assert_eq!(doc.value_of(SPELLS, 1, "ManaUsage"), Some(json!(42)));
        assert_eq!(doc.value_of(SPELLS, 2, "ManaUsage"), Some(json!(42)));
        assert_eq!(
            doc.take_steps().len(),
            1,
            "one step for the whole selection"
        );
        assert!(doc.undo());
        assert_eq!(doc.value_of(SPELLS, 1, "ManaUsage"), Some(json!(10)));
        assert_eq!(doc.value_of(SPELLS, 2, "ManaUsage"), Some(json!(20)));
        // A key the table does not have is skipped, the rest still take the value.
        let changed = doc
            .set_field_many(SPELLS, &[1, 99], "ManaUsage", json!(7))
            .unwrap();
        assert_eq!(changed, 1);
        assert_eq!(doc.value_of(SPELLS, 1, "ManaUsage"), Some(json!(7)));
        // The identity field is refused for the whole call.
        assert!(doc
            .set_field_many(SPELLS, &[1, 2], "SpellID", json!(5))
            .is_err());
    }

    /// "Reset selected" is one commit too.
    #[test]
    fn a_bulk_reset_puts_every_row_back_in_one_step() {
        let mut doc = spells_doc();
        doc.set_field(SPELLS, 1, "ManaUsage", json!(55)).unwrap();
        doc.set_field(SPELLS, 2, "ManaUsage", json!(66)).unwrap();
        assert_eq!(doc.reset_rows(SPELLS, &[1, 2]), 2);
        assert!(doc.edits().is_empty());
        assert!(!doc.is_changed(SPELLS, 1));
        assert!(!doc.is_changed(SPELLS, 2));
        assert_eq!(doc.value_of(SPELLS, 1, "ManaUsage"), Some(json!(10)));
        assert!(doc.undo());
        assert_eq!(doc.value_of(SPELLS, 1, "ManaUsage"), Some(json!(55)));
        assert_eq!(doc.value_of(SPELLS, 2, "ManaUsage"), Some(json!(66)));
        assert_eq!(doc.reset_rows(SPELLS, &[1, 2]), 2);
        assert_eq!(doc.reset_rows(SPELLS, &[1, 2]), 0, "nothing left to reset");
    }

    #[test]
    fn undo_and_redo_walk_the_edits() {
        let mut doc = spells_doc();
        assert!(!doc.undo());
        doc.set_field(SPELLS, 1, "ManaUsage", json!(11)).unwrap();
        doc.set_field(SPELLS, 1, "ManaUsage", json!(12)).unwrap();
        assert_eq!(doc.value_of(SPELLS, 1, "ManaUsage"), Some(json!(12)));
        assert!(doc.undo());
        assert_eq!(doc.value_of(SPELLS, 1, "ManaUsage"), Some(json!(11)));
        assert!(doc.undo());
        assert!(doc.edits().is_empty());
        assert!(doc.redo());
        assert_eq!(doc.value_of(SPELLS, 1, "ManaUsage"), Some(json!(11)));
        // A new edit clears the redo stack.
        doc.set_field(SPELLS, 2, "ManaUsage", json!(1)).unwrap();
        assert!(!doc.can_redo());
    }

    #[test]
    fn a_commit_notes_one_named_step_and_undo_or_redo_notes_none() {
        let mut doc = spells_doc();
        assert!(doc.take_steps().is_empty(), "a fresh document has no steps");
        doc.set_field(SPELLS, 1, "ManaUsage", json!(55)).unwrap();
        let steps = doc.take_steps();
        assert_eq!(steps.len(), 1, "one edit, one step");
        assert_eq!(steps[0].owner(), crate::ui::history::Owner::GameData);
        let name = steps[0].name();
        assert!(name.contains("ManaUsage"), "{name}");
        assert!(name.contains("10"), "the value it had: {name}");
        assert!(name.contains("55"), "the value it got: {name}");
        // Taking the edit back and making it again is the same step, not two more.
        assert!(doc.undo());
        assert!(doc.take_steps().is_empty());
        assert!(doc.redo());
        assert!(doc.take_steps().is_empty());
        // Two edits at once are named by their count, not by one field.
        doc.set_field(SPELLS, 1, "ManaUsage", json!(56)).unwrap();
        doc.set_field(SPELLS, 2, "ManaUsage", json!(7)).unwrap();
        let steps = doc.take_steps();
        assert_eq!(steps.len(), 2);
    }

    #[test]
    fn a_caller_names_a_commit_and_a_refused_edit_notes_nothing() {
        use crate::ui::history::{Owner, Step};
        let mut doc = spells_doc();
        let step = Step::new(Owner::Faction, "Human Farm: hit points 900");
        doc.as_step(step.clone(), |doc| {
            doc.set_field(SPELLS, 1, "ManaUsage", json!(66))
        })
        .unwrap();
        assert_eq!(doc.take_steps(), vec![step.clone()]);
        // A refused edit commits nothing, so it notes nothing, and the name does not leak into the
        // next commit.
        let refused = doc.as_step(step, |doc| {
            doc.set_field(SPELLS, 1, "NoSuchField", json!(1))
        });
        assert!(refused.is_err());
        assert!(doc.take_steps().is_empty());
        doc.set_field(SPELLS, 1, "ManaUsage", json!(77)).unwrap();
        let steps = doc.take_steps();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].owner(), Owner::GameData);
        assert!(steps[0].name().contains("ManaUsage"));
    }

    #[test]
    fn every_document_has_its_own_serial() {
        let one = spells_doc();
        let two = spells_doc();
        assert_ne!(
            one.serial(),
            two.serial(),
            "the shell notices a reloaded document by its serial"
        );
    }

    #[test]
    fn diff_lists_baseline_and_new() {
        let mut doc = spells_doc();
        doc.set_field(SPELLS, 2, "ManaUsage", json!(99)).unwrap();
        let diff = doc.diff();
        assert_eq!(diff.len(), 1);
        assert_eq!(diff[0].key, 2);
        assert_eq!(diff[0].field, "ManaUsage");
        assert_eq!(diff[0].baseline, Some(json!(20)));
        assert_eq!(diff[0].new, json!(99));
        assert!(!diff[0].row_added);
    }

    #[test]
    fn add_row_starts_at_zero_and_can_be_edited() {
        let mut doc = spells_doc();
        assert_eq!(doc.next_free_key(SPELLS), Some(3));
        doc.add_row(SPELLS, 3).unwrap();
        assert_eq!(doc.keys(SPELLS), vec![1, 2, 3]);
        assert_eq!(doc.value_of(SPELLS, 3, "ManaUsage"), Some(json!(0)));
        doc.set_field(SPELLS, 3, "ManaUsage", json!(5)).unwrap();
        assert_eq!(
            doc.effective(SPELLS, 3).unwrap().get("ManaUsage"),
            Some(&json!(5))
        );
        // Undoing both steps removes the row again.
        assert!(doc.undo());
        assert!(doc.undo());
        assert_eq!(doc.keys(SPELLS), vec![1, 2]);
        let err = doc.add_row(SPELLS, 2).unwrap_err();
        assert_eq!(err.problem, EditProblem::RowExists);
        let err = doc.add_row(SPELLS, 70_000).unwrap_err();
        assert_eq!(err.problem, EditProblem::KeyOutOfRange { max: 65_535 });
    }

    #[test]
    fn refusals_name_table_row_and_field() {
        let mut doc = spells_doc();
        let err = doc
            .set_field(SPELLS, 1, "ManaUsage", json!(70_000))
            .unwrap_err();
        assert_eq!(err.chunk, SPELLS);
        assert_eq!(err.table, "spells");
        assert_eq!(err.key, Some(1));
        assert_eq!(err.field.as_deref(), Some("ManaUsage"));
        assert_eq!(
            err.problem,
            EditProblem::OutOfRange {
                min: 0,
                max: 65_535,
                got: 70_000
            }
        );
        assert!(err.to_string().contains("spells"));
        assert!(err.to_string().contains("ManaUsage"));
        assert_eq!(
            doc.set_field(SPELLS, 1, "ManaUsage", json!(-1))
                .unwrap_err()
                .problem,
            EditProblem::OutOfRange {
                min: 0,
                max: 65_535,
                got: -1
            }
        );
        assert_eq!(
            doc.set_field(SPELLS, 1, "ManaUsage", json!("x"))
                .unwrap_err()
                .problem,
            EditProblem::NotInteger
        );
        assert_eq!(
            doc.set_field(SPELLS, 1, "NoSuchField", json!(1))
                .unwrap_err()
                .problem,
            EditProblem::NoField
        );
        assert_eq!(
            doc.set_field(SPELLS, 1, "SpellID", json!(9))
                .unwrap_err()
                .problem,
            EditProblem::IdentityField
        );
        assert_eq!(
            doc.set_field(SPELLS, 9, "ManaUsage", json!(1))
                .unwrap_err()
                .problem,
            EditProblem::NoSuchRow
        );
        assert_eq!(
            doc.set_field(1, 1, "X", json!(1)).unwrap_err().problem,
            EditProblem::NoTable
        );
        // Nothing was applied.
        assert!(doc.edits().is_empty());
        assert!(!doc.can_undo());
    }

    #[test]
    fn validation_by_kind() {
        assert_eq!(validate_value(Kind::U8, &json!(255)), Ok(json!(255)));
        assert!(validate_value(Kind::U8, &json!(256)).is_err());
        assert_eq!(validate_value(Kind::I8, &json!(-128)), Ok(json!(-128)));
        assert!(validate_value(Kind::I8, &json!(128)).is_err());
        assert!(validate_value(Kind::I16, &json!(-32_769)).is_err());
        assert_eq!(
            validate_value(Kind::U32, &json!(4_294_967_295u64)),
            Ok(json!(4_294_967_295u64))
        );
        assert!(validate_value(Kind::U32, &json!(4_294_967_296u64)).is_err());
        assert_eq!(
            validate_value(Kind::U16, &json!(1.5)),
            Err(EditProblem::NotInteger)
        );
        // F32 must be finite: 1e300 overflows to infinity when narrowed.
        assert_eq!(
            validate_value(Kind::F32, &json!(1e300)),
            Err(EditProblem::NotFinite)
        );
        assert_eq!(
            validate_value(Kind::F32, &json!("x")),
            Err(EditProblem::NotNumber)
        );
        assert_eq!(validate_value(Kind::F32, &json!(0.3)), Ok(json!(0.3)));
        // Strings: fit and CP1252.
        assert_eq!(
            validate_value(Kind::Str(4), &json!("abcd")),
            Ok(json!("abcd"))
        );
        assert_eq!(
            validate_value(Kind::Str(4), &json!("abcde")),
            Err(EditProblem::TooLong { bytes: 5, max: 4 })
        );
        assert_eq!(
            validate_value(Kind::Str(4), &json!("\u{00e4}")),
            Ok(json!("\u{00e4}"))
        );
        assert_eq!(
            validate_value(Kind::Str(8), &json!("\u{4e2d}")),
            Err(EditProblem::Unencodable)
        );
        assert_eq!(
            validate_value(Kind::Str(4), &json!(3)),
            Err(EditProblem::NotString)
        );
        // Raw: exact hex length.
        assert_eq!(
            validate_value(Kind::Raw(2), &json!("0A0b")),
            Ok(json!("0a0b"))
        );
        assert_eq!(
            validate_value(Kind::Raw(2), &json!("0a")),
            Err(EditProblem::HexLength { got: 2, want: 4 })
        );
        assert_eq!(
            validate_value(Kind::Raw(2), &json!("zzzz")),
            Err(EditProblem::NotHex)
        );
    }

    #[test]
    fn merge_edits_is_one_undo_step_and_all_or_nothing() {
        let mut doc = spells_doc();
        let mut incoming = EditSet::new();
        incoming.insert(
            (SPELLS, 1),
            FieldEdits::from([("ManaUsage".to_string(), json!(31))]),
        );
        incoming.insert(
            (SPELLS, 9),
            FieldEdits::from([("ManaUsage".to_string(), json!(32))]),
        );
        doc.merge_edits(&incoming).unwrap();
        assert_eq!(doc.keys(SPELLS), vec![1, 2, 9]);
        assert_eq!(doc.value_of(SPELLS, 9, "ManaUsage"), Some(json!(32)));
        assert!(doc.undo());
        assert!(doc.edits().is_empty());
        assert!(!doc.can_undo());

        incoming.insert(
            (SPELLS, 2),
            FieldEdits::from([("ManaUsage".to_string(), json!(-5))]),
        );
        assert!(doc.merge_edits(&incoming).is_err());
        assert!(doc.edits().is_empty());
    }

    // ---- a key whose rows are a set --------------------------------------------------------

    const UNIT_SPELLS: u16 = 2026;

    fn child_spells(doc: &TableDoc, unit: i64) -> Vec<(u8, u16)> {
        doc.child_rows(UNIT_SPELLS, unit)
            .iter()
            .map(|row| {
                let mut count = 0u8;
                let mut spell = 0u16;
                for field in &row.fields {
                    if field.name == "Count" {
                        count = field.value.as_u64().unwrap_or(0) as u8;
                    }
                    if field.name == "SpellID" {
                        spell = field.value.as_u64().unwrap_or(0) as u16;
                    }
                }
                (count, spell)
            })
            .collect()
    }

    #[test]
    fn child_rows_show_every_row_of_the_key() {
        let doc = unit_spells_doc();
        assert_eq!(child_spells(&doc, 1), vec![(0, 100), (1, 200)]);
        assert_eq!(child_spells(&doc, 2), vec![(0, 300)]);
        assert!(child_spells(&doc, 9).is_empty());
        // None of them is an edit: the baseline is the truth.
        assert!(!doc.is_changed(UNIT_SPELLS, 1));
    }

    #[test]
    fn a_child_edit_becomes_a_row_set_and_changing_it_back_drops_it() {
        let mut doc = unit_spells_doc();
        doc.set_child_field(UNIT_SPELLS, 1, 1, "SpellID", json!(3553))
            .unwrap();
        assert!(doc.is_changed(UNIT_SPELLS, 1));
        assert!(doc.row_sets().contains_key(&(UNIT_SPELLS, 1)));
        assert!(doc.edits().is_empty(), "the two forms never overlap");
        assert_eq!(child_spells(&doc, 1), vec![(0, 100), (1, 3553)]);
        assert_eq!(doc.changed_fields(), 1);

        doc.set_child_field(UNIT_SPELLS, 1, 1, "SpellID", json!(200))
            .unwrap();
        assert!(!doc.is_changed(UNIT_SPELLS, 1), "back to the baseline");
        assert!(doc.row_sets().is_empty());
        assert!(doc.undo(), "the second write is its own undo step");
        assert!(doc.is_changed(UNIT_SPELLS, 1));
        assert!(doc.undo());
        assert!(!doc.is_changed(UNIT_SPELLS, 1));
    }

    #[test]
    fn a_per_field_edit_is_folded_into_the_set() {
        let mut doc = unit_spells_doc();
        // The first row edited by key (the old path), then a set edit: one form survives.
        doc.set_field(UNIT_SPELLS, 1, "SpellID", json!(7)).unwrap();
        assert_eq!(child_spells(&doc, 1), vec![(0, 7), (1, 200)]);
        doc.set_child_field(UNIT_SPELLS, 1, 0, "Count", json!(4))
            .unwrap();
        assert!(doc.edits().is_empty());
        assert_eq!(child_spells(&doc, 1), vec![(4, 7), (1, 200)]);
    }

    #[test]
    fn child_rows_can_be_added_and_removed() {
        let mut doc = unit_spells_doc();
        doc.add_child_row(UNIT_SPELLS, 1).unwrap();
        assert_eq!(child_spells(&doc, 1), vec![(0, 100), (1, 200), (0, 0)]);
        doc.set_child_field(UNIT_SPELLS, 1, 2, "SpellID", json!(9))
            .unwrap();
        assert_eq!(child_spells(&doc, 1).len(), 3);
        assert_eq!(child_spells(&doc, 1)[2].1, 9);

        doc.remove_child_row(UNIT_SPELLS, 1, 0).unwrap();
        assert_eq!(child_spells(&doc, 1), vec![(1, 200), (0, 9)]);
        // Removing every row deletes the key.
        doc.remove_child_row(UNIT_SPELLS, 1, 1).unwrap();
        doc.remove_child_row(UNIT_SPELLS, 1, 0).unwrap();
        assert!(child_spells(&doc, 1).is_empty());
        assert!(doc.row_sets().contains_key(&(UNIT_SPELLS, 1)));
        // Unit 2 is untouched throughout.
        assert_eq!(child_spells(&doc, 2), vec![(0, 300)]);
        // Out-of-range rows are refused, not silently ignored.
        assert_eq!(
            doc.remove_child_row(UNIT_SPELLS, 1, 0).unwrap_err().problem,
            EditProblem::NoSuchRow
        );
        assert_eq!(
            doc.set_child_field(UNIT_SPELLS, 2, 5, "SpellID", json!(1))
                .unwrap_err()
                .problem,
            EditProblem::NoSuchRow
        );
        // Reset removes the set.
        doc.reset_row(UNIT_SPELLS, 1);
        assert!(!doc.is_changed(UNIT_SPELLS, 1));
        assert_eq!(child_spells(&doc, 1), vec![(0, 100), (1, 200)]);
    }

    #[test]
    fn a_row_set_rejects_an_identity_edit_and_a_bad_value() {
        let mut doc = unit_spells_doc();
        assert_eq!(
            doc.set_child_field(UNIT_SPELLS, 1, 0, "UnitID", json!(2))
                .unwrap_err()
                .problem,
            EditProblem::IdentityField
        );
        assert_eq!(
            doc.set_child_field(UNIT_SPELLS, 1, 0, "SpellID", json!(70_000))
                .unwrap_err()
                .problem,
            EditProblem::OutOfRange {
                min: 0,
                max: 65_535,
                got: 70_000
            }
        );
        assert_eq!(
            doc.set_child_field(UNIT_SPELLS, 9, 0, "SpellID", json!(1))
                .unwrap_err()
                .problem,
            EditProblem::NoSuchRow
        );
        assert!(doc.row_sets().is_empty());
    }

    #[test]
    fn a_new_key_starts_with_its_own_row_and_can_gain_another() {
        let mut doc = unit_spells_doc();
        doc.add_row(UNIT_SPELLS, 9).unwrap();
        assert_eq!(child_spells(&doc, 9), vec![(0, 0)]);
        doc.add_child_row(UNIT_SPELLS, 9).unwrap();
        assert_eq!(child_spells(&doc, 9), vec![(0, 0), (0, 0)]);
        doc.set_child_field(UNIT_SPELLS, 9, 1, "SpellID", json!(5))
            .unwrap();
        assert_eq!(child_spells(&doc, 9), vec![(0, 0), (0, 5)]);
    }

    #[test]
    fn the_diff_names_the_set_rows() {
        let mut doc = unit_spells_doc();
        doc.set_child_field(UNIT_SPELLS, 1, 1, "SpellID", json!(3553))
            .unwrap();
        let diff = doc.diff();
        assert_eq!(diff.len(), 1);
        assert_eq!(diff[0].field, "rows[1].SpellID");
        assert_eq!(diff[0].baseline, Some(json!(200)));
        assert_eq!(diff[0].new, json!(3553));
        assert!(!diff[0].row_added);

        doc.add_child_row(UNIT_SPELLS, 1).unwrap();
        let diff = doc.diff();
        let added = diff.iter().find(|e| e.field == "rows[2]").unwrap();
        assert!(added.row_added);

        // Remove the last row: the diff lists it as gone with its row's field count.
        let mut fresh = unit_spells_doc();
        fresh.remove_child_row(UNIT_SPELLS, 1, 1).unwrap();
        let diff = fresh.diff();
        let removed = diff.iter().find(|e| e.field == "rows[1]").unwrap();
        assert_eq!(removed.new, Value::Null);
        assert!(removed.baseline.is_some());
        assert!(!removed.row_added);
    }

    #[test]
    fn a_row_set_merges_as_one_undo_step_and_nothing_on_refusal() {
        let mut doc = unit_spells_doc();
        let mut incoming = RowSetEdits::new();
        incoming.insert(
            (UNIT_SPELLS, 2),
            vec![FieldEdits::from([
                ("UnitID".to_string(), json!(2)),
                ("SpellID".to_string(), json!(7)),
            ])],
        );
        doc.merge_row_sets(&incoming).unwrap();
        assert_eq!(child_spells(&doc, 2), vec![(0, 7)]);
        assert!(doc.undo());
        assert!(doc.row_sets().is_empty());

        // A row set of the wrong key is refused.
        let mut bad = RowSetEdits::new();
        bad.insert(
            (UNIT_SPELLS, 2),
            vec![FieldEdits::from([("UnitID".to_string(), json!(3))])],
        );
        assert!(doc.merge_row_sets(&bad).is_err());
        assert!(doc.row_sets().is_empty());
    }

    /// EDAUD-11: a row the mod added is deleted with what creating it wrote (its child rows, its
    /// new name text), in one undo step; a row of the game's own data is left alone.
    #[test]
    fn deleting_an_added_row_takes_its_children_and_text_and_undoes() {
        let units = row(2024, &[("UnitID", 7), ("StringID", 5)]);
        let texts = row(2016, &[("ID", 5), ("Language", 1)]);
        let db =
            Database::parse(&cff(&[(2024, 1, units), (2016, 1, texts)])).expect("fixture parses");
        let mut doc = TableDoc::new(db);
        doc.add_row(2024, 9).unwrap();
        doc.set_text_in(100, 1, "Goblin").unwrap();
        doc.set_field(2024, 9, "StringID", json!(100)).unwrap();
        doc.add_child_row(2026, 9).unwrap();
        doc.take_steps();

        assert!(doc.delete_added_row(2024, 9));
        assert!(!doc.row_exists(2024, 9));
        assert!(
            !doc.row_sets().contains_key(&(2026, 9)),
            "its child rows go too"
        );
        assert!(
            doc.text_languages(100).is_empty(),
            "its new name text goes too"
        );
        assert_eq!(doc.take_steps().len(), 1, "one undo step");
        // The game's own row stays, and is never deleted.
        assert!(doc.row_exists(2024, 7));
        assert!(
            !doc.delete_added_row(2024, 7),
            "a game row is reset, not deleted"
        );
        assert!(doc.row_exists(2024, 7));

        assert!(doc.undo());
        assert!(doc.row_exists(2024, 9));
        assert!(doc.row_sets().contains_key(&(2026, 9)));
        assert_eq!(doc.text_languages(100), vec![(1, "Goblin".to_string())]);
    }

    /// EDAUD-10: the Russian and Polish rows of the text table read in their own code page
    /// (Windows-1251, 1250), never as Windows-1252 mojibake, and a write goes back into the
    /// row's page. Corpus test: skipped without the install.
    #[test]
    fn russian_and_polish_text_rows_read_and_write_in_their_code_page() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL") else {
            println!("skip: no install");
            return;
        };
        let Ok(mut doc) = TableDoc::load_install(std::path::Path::new(&install)) else {
            println!("skip: the install's database is not readable");
            return;
        };
        // "Player data is invalid" (30727) has a row in all seven languages of the shipped table.
        let rows: std::collections::BTreeMap<u8, String> =
            doc.text_languages(30727).into_iter().collect();
        let russian = rows.get(&5).cloned().unwrap_or_default();
        let polish = rows.get(&6).cloned().unwrap_or_default();
        assert!(
            russian.contains('Н'),
            "Russian reads as Cyrillic, not Latin-1: {russian:?}"
        );
        assert!(polish.contains('ą'), "Polish reads as CP1250: {polish:?}");
        // A write goes back into the row's own code page and reads the same.
        doc.set_text_in(30727, 5, "Проверка").unwrap();
        let written = doc
            .text_languages(30727)
            .into_iter()
            .find(|(language, _)| *language == 5);
        assert_eq!(written, Some((5, "Проверка".to_string())));
    }
}
