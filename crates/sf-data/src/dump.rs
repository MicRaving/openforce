// SPDX-License-Identifier: GPL-3.0-or-later
//! The dump/reload contract (`docs/FORMATS.md` §13): the database serialises to JSON and
//! reloads from that JSON into byte-equivalent records — the conversion-path proof that an
//! open-format copy loses nothing.
//!
//! Determinism: the JSON object is a `BTreeMap` (serde_json's default without the
//! `preserve_order` feature), so field order is sorted and two dumps of the same database are
//! byte-identical. That is asserted, not assumed.

use crate::database::{Database, Record, Table};
use sf_core::error::{Error, ErrorKind, R};

/// Dump the database to a JSON value.
pub fn dump_json(db: &Database) -> serde_json::Value {
    let mut chunks = serde_json::Map::new();
    for t in &db.tables {
        let mut records = Vec::with_capacity(t.len());
        for r in t.iter() {
            let mut obj = serde_json::Map::new();
            for b in r.fields.iter() {
                obj.insert(
                    b.name.to_string(),
                    r.value(b.name).unwrap_or(serde_json::Value::Null),
                );
            }
            records.push(serde_json::Value::Object(obj));
        }
        let mut table = serde_json::Map::new();
        table.insert("record_size".into(), serde_json::json!(t.record_size));
        table.insert("variant".into(), serde_json::json!(t.variant));
        table.insert("records".into(), serde_json::Value::Array(records));
        if !t.trailing.is_empty() {
            table.insert("trailing".into(), serde_json::json!(hex(&t.trailing)));
        }
        chunks.insert(t.id.to_string(), serde_json::Value::Object(table));
    }
    let mut out = serde_json::Map::new();
    out.insert("header_x".into(), serde_json::json!(db.header_x));
    out.insert("header_y".into(), serde_json::json!(db.header_y));
    out.insert("chunks".into(), serde_json::Value::Object(chunks));
    serde_json::Value::Object(out)
}

/// Dump to a pretty string (the file form).
pub fn dump_string(db: &Database) -> String {
    serde_json::to_string_pretty(&dump_json(db)).unwrap_or_default()
}

/// Reload a database from a dump. Records are re-encoded from their field values, so
/// `dump(load(from_dump(dump(db)))) == dump(db)` is the fidelity statement.
pub fn from_dump(json: &serde_json::Value) -> R<Database> {
    use crate::fields;
    let chunks = json
        .get("chunks")
        .and_then(|c| c.as_object())
        .ok_or_else(|| Error::new(ErrorKind::Schema).context("dump has no chunks object"))?;
    let mut tables = Vec::new();
    for (id_str, table_json) in chunks {
        let id: u16 = id_str
            .parse()
            .map_err(|_| Error::new(ErrorKind::Schema).context(format!("bad chunk id {id_str}")))?;
        let spec = fields::spec(id).ok_or_else(|| {
            Error::new(ErrorKind::Schema).context(format!("no spec for chunk {id}"))
        })?;
        let record_size = table_json
            .get("record_size")
            .and_then(|v| v.as_u64())
            .unwrap_or(spec.record_size as u64) as usize;
        let variant = table_json
            .get("variant")
            .and_then(|v| v.as_u64())
            .unwrap_or(0) as u8;
        let decl: &[fields::Field] = if variant == 1 {
            spec.alt_fields
        } else {
            spec.fields
        };
        let records_json = table_json
            .get("records")
            .and_then(|v| v.as_array())
            .ok_or_else(|| {
                Error::new(ErrorKind::Schema).context(format!("chunk {id} has no records array"))
            })?;
        // The header fields, in byte order. For a variable-length outline chunk (2030, 2057)
        // `decl` is the 5-byte header and each record's `Coords2D` span is appended from that
        // record's own `Count`; the dump carries the points as their raw hex, so every byte
        // round-trips.
        let header = crate::database::bound_fields(decl, None);
        let header_len = header
            .last()
            .map(|b| b.off.saturating_add(b.kind.size()))
            .unwrap_or(0);
        let mut records = Vec::with_capacity(records_json.len());
        for (i, rec_json) in records_json.iter().enumerate() {
            let (len, fields) = match spec.layout {
                fields::Layout::OutlinePoints => {
                    let count =
                        rec_json.get("Count").and_then(|v| v.as_u64()).unwrap_or(0) as usize;
                    let points = count.saturating_mul(4);
                    (
                        header_len.saturating_add(points),
                        crate::database::bound_fields(decl, Some(points)),
                    )
                }
                fields::Layout::Fixed => (record_size, header.clone()),
            };
            let mut raw = vec![0u8; len];
            for b in &fields {
                let value = rec_json
                    .get(b.name)
                    .cloned()
                    .unwrap_or(serde_json::Value::Null);
                write_field(&mut raw, b.off, b.kind, &value)
                    .map_err(|e| e.context(format!("chunk {id} record {i} field {}", b.name)))?;
            }
            records.push(Record {
                index: i,
                raw,
                fields: fields.into(),
            });
        }
        let trailing = table_json
            .get("trailing")
            .and_then(|v| v.as_str())
            .map(unhex)
            .transpose()?
            .unwrap_or_default();
        tables.push(Table {
            id,
            name: spec.name.to_string(),
            chunk_version: 0,
            chunk_flags: 0,
            record_size,
            variant,
            records,
            trailing,
        });
    }
    Ok(Database {
        path: String::new(),
        header_x: json.get("header_x").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
        header_y: json.get("header_y").and_then(|v| v.as_u64()).unwrap_or(0) as u32,
        tables,
        undecoded: Vec::new(),
        chunk_order: Vec::new(),
        text_index: Default::default(),
    })
}

fn write_field(
    raw: &mut [u8],
    off: usize,
    kind: crate::fields::Kind,
    value: &serde_json::Value,
) -> R<()> {
    use crate::fields::Kind;
    let mut put = |bytes: &[u8]| -> R<()> {
        let end = off
            .checked_add(bytes.len())
            .ok_or_else(|| Error::new(ErrorKind::Internal).context("field offset overflow"))?;
        let dst = raw
            .get_mut(off..end)
            .ok_or_else(|| Error::new(ErrorKind::Schema).context("field outside record"))?;
        for (d, s) in dst.iter_mut().zip(bytes) {
            *d = *s;
        }
        Ok(())
    };
    match kind {
        Kind::U8 => put(&[value.as_u64().unwrap_or(0) as u8]),
        Kind::I8 => put(&[value.as_i64().unwrap_or(0) as u8]),
        Kind::U16 => put(&(value.as_u64().unwrap_or(0) as u16).to_le_bytes()),
        Kind::I16 => put(&(value.as_i64().unwrap_or(0) as i16).to_le_bytes()),
        Kind::U32 => put(&(value.as_u64().unwrap_or(0) as u32).to_le_bytes()),
        Kind::I32 => put(&(value.as_i64().unwrap_or(0) as i32).to_le_bytes()),
        Kind::F32 => put(&(value.as_f64().unwrap_or(0.0) as f32).to_le_bytes()),
        Kind::Str(len) => {
            let s = value.as_str().unwrap_or("");
            let mut bytes = Vec::with_capacity(len);
            // CP1252 is ASCII-superset for everything the game's data contains; unencodable
            // characters become '?' so the re-encode cannot silently grow the field.
            let (cow, _, _) = encoding_rs::WINDOWS_1252.encode(s);
            bytes.extend_from_slice(&cow);
            bytes.resize(len, 0);
            put(&bytes)
        }
        Kind::Raw(n) => {
            let hex = value.as_str().unwrap_or("");
            let bytes = unhex(hex)?;
            let bytes = bytes.get(..n).unwrap_or(&bytes);
            put(bytes)
        }
    }
}

/// The per-table census entry (for `sfkit verify database`).
#[derive(Clone, Debug)]
pub struct TableCensusRow {
    pub id: u16,
    pub name: String,
    pub record_size: usize,
    pub records: usize,
    pub payload_bytes: usize,
    pub remainder: usize,
    pub closure_exact: bool,
}

/// The whole-database census.
#[derive(Clone, Debug)]
pub struct DbCensus {
    pub path: String,
    pub chunks: usize,
    pub tables: usize,
    pub records: usize,
    pub undecoded: usize,
    pub rows: Vec<TableCensusRow>,
    pub failure: Option<String>,
}

impl DbCensus {
    pub fn is_ok(&self) -> bool {
        self.failure.is_none() && self.rows.iter().all(|r| r.closure_exact)
    }
}

pub fn census(db: &Database) -> DbCensus {
    let mut rows = Vec::with_capacity(db.tables.len());
    let mut records = 0usize;
    let mut failure = None;
    for t in &db.tables {
        records = records.saturating_add(t.len());
        let remainder = t.trailing.len();
        rows.push(TableCensusRow {
            id: t.id,
            name: t.name.clone(),
            record_size: t.record_size,
            records: t.len(),
            payload_bytes: t
                .records
                .iter()
                .map(|r| r.bytes().len())
                .sum::<usize>()
                .saturating_add(t.trailing.len()),
            remainder,
            closure_exact: remainder == 0,
        });
        if remainder != 0 && failure.is_none() {
            failure = Some(format!(
                "chunk {} ({}) has {remainder} unaccounted bytes beyond its records",
                t.id, t.name
            ));
        }
    }
    DbCensus {
        path: db.path.clone(),
        chunks: db.tables.len().saturating_add(db.undecoded.len()),
        tables: db.tables.len(),
        records,
        undecoded: db.undecoded.len(),
        rows,
        failure,
    }
}

/// One nibble as its lowercase hex character — match-based so nothing indexes a table.
fn nibble(n: u8) -> char {
    match n {
        0..=9 => (b'0' + n) as char,
        _ => (b'a' + (n - 10)) as char,
    }
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len().saturating_mul(2));
    for b in bytes {
        s.push(nibble(b >> 4));
        s.push(nibble(b & 0x0f));
    }
    s
}

fn unhex(s: &str) -> R<Vec<u8>> {
    let bytes: Vec<u8> = s.bytes().collect();
    if !bytes.len().is_multiple_of(2) {
        return Err(Error::new(ErrorKind::Schema).context("odd-length hex in dump"));
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.chunks(2) {
        let hi = (pair.first().copied().unwrap_or(b'0') as char)
            .to_digit(16)
            .ok_or_else(|| Error::new(ErrorKind::Schema).context("bad hex digit"))?;
        let lo = (pair.get(1).copied().unwrap_or(b'0') as char)
            .to_digit(16)
            .ok_or_else(|| Error::new(ErrorKind::Schema).context("bad hex digit"))?;
        out.push((hi * 16 + lo) as u8);
    }
    Ok(out)
}
