// SPDX-License-Identifier: GPL-3.0-or-later
//! The typed database: `GameData.cff` decoded into tables of records, with every raw chunk
//! payload retained (`docs/FORMATS.md` §4–§5).
//!
//! Design commitments:
//! * **preservation-first** — the raw chunk payload is kept, and every record keeps its raw
//!   bytes, so an edit path re-encodes what it does not understand verbatim;
//! * **never invent** — a chunk with no attested field map is carried as `Undecoded`, and an
//!   unattested span inside a record stays `Raw`;
//! * **closure or remainder** — a fixed-size chunk whose size does not divide by its record size
//!   is not rejected: full records are split and the remainder is kept as `trailing`;
//! * **read the length, do not choose it** — the two variable-length outline chunks (2030, 2057)
//!   carry their own record length in a `Count` byte, so the split follows the bytes
//!   ([`fields::Layout::OutlinePoints`]). A record whose `Count` overruns the payload, or a
//!   truncated header, is a **refusal** that names the chunk, the record and the byte offset —
//!   never a panic and never a silently partial record.

use crate::fields::{self, Field, Kind, Layout, TableSpec};
use sf_core::error::{Error, ErrorKind, R};
use sf_io::chunkfile::ChunkFile;

/// The header width of a [`Layout::OutlinePoints`] record: `{ID u16, OutlineID u8,
/// bCastShadow u8, Count u8}`.
pub(crate) const OUTLINE_HEADER: usize = 5;
/// The name the points of an outline record carry, in the header's own vocabulary (the official
/// tool emits them as `Coords2D` children; we keep the same span flat).
pub(crate) const OUTLINE_POINTS: &str = "Coords2D";

/// A declared field bound to its byte offset inside one record.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Bound {
    pub name: &'static str,
    pub off: usize,
    pub kind: Kind,
    /// Earlier names for the same span (see [`crate::fields::Field::aliases`]).
    pub aliases: &'static [&'static str],
}

/// One decoded record: the raw bytes plus pre-resolved field offsets.
///
/// The field offsets are **shared** across a table's records (`Arc`), because every record of a
/// fixed-size chunk has the same schema: cloning the `Vec` per record wasted ~1 KiB per record on
/// the biggest tables for identical data. An outline record (2030/2057), whose `Coords2D` span
/// length is its own, still owns its own binding list.
#[derive(Clone, Debug)]
pub struct Record {
    pub index: usize,
    pub(crate) raw: Vec<u8>,
    pub(crate) fields: std::sync::Arc<[Bound]>,
}

impl Record {
    pub fn bytes(&self) -> &[u8] {
        &self.raw
    }

    /// Mutable access to the record's bytes (an overlay writes a field in place; nothing else
    /// about the record changes).
    pub fn bytes_mut(&mut self) -> &mut [u8] {
        &mut self.raw
    }

    /// A record built from raw bytes, for a row an overlay **adds** to a chunk the baseline did
    /// not have. The fields are bound from the chunk's declared schema, exactly as a parsed
    /// record's are, so the added row is read like any other.
    pub fn from_raw(index: usize, raw: Vec<u8>, decl: &[Field]) -> Record {
        Record {
            index,
            raw,
            fields: bound_fields(decl, None).into(),
        }
    }

    /// The field a name refers to. A **canonical** name always wins over an alias, so an alias
    /// can never shadow the field the oracle names.
    fn field(&self, name: &str) -> Option<Bound> {
        if let Some(b) = self
            .fields
            .iter()
            .find(|b| b.name.eq_ignore_ascii_case(name))
        {
            return Some(*b);
        }
        self.fields
            .iter()
            .find(|b| b.aliases.iter().any(|a| a.eq_ignore_ascii_case(name)))
            .copied()
    }

    fn slice_of(&self, off: usize, len: usize) -> Option<&[u8]> {
        self.raw.get(off..off.checked_add(len)?)
    }

    pub fn u8(&self, name: &str) -> Option<u8> {
        let b = self.field(name)?;
        self.slice_of(b.off, 1)
            .map(|b| b.first().copied().unwrap_or(0))
    }

    pub fn i8(&self, name: &str) -> Option<i8> {
        self.u8(name).map(|v| v as i8)
    }

    pub fn u16(&self, name: &str) -> Option<u16> {
        let b = self.field(name)?;
        let s = self.slice_of(b.off, 2)?;
        Some(u16::from_le_bytes([
            s.first().copied().unwrap_or(0),
            s.get(1).copied().unwrap_or(0),
        ]))
    }

    pub fn i16(&self, name: &str) -> Option<i16> {
        self.u16(name).map(|v| v as i16)
    }

    pub fn u32(&self, name: &str) -> Option<u32> {
        let b = self.field(name)?;
        let s = self.slice_of(b.off, 4)?;
        let mut a = [0u8; 4];
        for (dst, src) in a.iter_mut().zip(s) {
            *dst = *src;
        }
        Some(u32::from_le_bytes(a))
    }

    pub fn i32(&self, name: &str) -> Option<i32> {
        self.u32(name).map(|v| v as i32)
    }

    pub fn f32(&self, name: &str) -> Option<f32> {
        self.u32(name).map(f32::from_bits)
    }

    /// A fixed string field: the **whole span** decoded as Windows-1252 — *not* cut at the
    /// first NUL, because the dump must round-trip the bytes exactly. Use
    /// [`Record::string_display`] for UI.
    pub fn string(&self, name: &str) -> Option<String> {
        let b = self.field(name)?;
        match b.kind {
            Kind::Str(len) => {
                let bytes = self.slice_of(b.off, len)?;
                let (cow, _malformed, _unmapped) = encoding_rs::WINDOWS_1252.decode(bytes);
                Some(cow.into_owned())
            }
            _ => None,
        }
    }

    /// The NUL-cut form of a fixed string, for display.
    pub fn string_display(&self, name: &str) -> Option<String> {
        let full = self.string(name)?;
        Some(full.split('\0').next().unwrap_or_default().to_string())
    }

    /// [`Record::string_display`] in the row's own language: a text row (it has a
    /// `LanguageID`) is decoded in that language's code page, any other row as Windows-1252.
    pub fn display_text(&self, name: &str) -> Option<String> {
        match self.u8("LanguageID") {
            Some(language) => self.text_in(name, language),
            None => self.string_display(name),
        }
    }

    /// A fixed string field of a text row, NUL-cut and decoded in `language`'s own code page
    /// (Windows-1251 for language 5, 1250 for language 6, else 1252; `crate::language`).
    pub fn text_in(&self, name: &str, language: u8) -> Option<String> {
        let b = self.field(name)?;
        match b.kind {
            Kind::Str(len) => {
                let bytes = self.slice_of(b.off, len)?;
                Some(crate::language::decode_text(bytes, language))
            }
            _ => None,
        }
    }

    /// The raw span of any field, decoded or opaque.
    pub fn raw_field(&self, name: &str) -> Option<&[u8]> {
        let b = self.field(name)?;
        self.slice_of(b.off, b.kind.size())
    }

    /// The `Coords2D` points of a variable-length outline record (chunks 2030 `building_polygon`
    /// and 2057 `object_outlines`), as signed `(X, Y)` pairs. Empty for every fixed-size record.
    ///
    /// The record is `5 + 4·Count` bytes, so the span is exactly `Count` whole pairs; a stray
    /// byte is dropped by `as_chunks` rather than guessed at.
    pub fn points(&self) -> Vec<(i16, i16)> {
        let Some(bytes) = self.raw_field(OUTLINE_POINTS) else {
            return Vec::new();
        };
        let mut out = Vec::with_capacity(bytes.len() / 4);
        for pair in bytes.as_chunks::<4>().0 {
            let x = i16::from_le_bytes([
                pair.first().copied().unwrap_or(0),
                pair.get(1).copied().unwrap_or(0),
            ]);
            let y = i16::from_le_bytes([
                pair.get(2).copied().unwrap_or(0),
                pair.get(3).copied().unwrap_or(0),
            ]);
            out.push((x, y));
        }
        out
    }

    /// The declared field names in byte order.
    pub fn field_names(&self) -> Vec<&'static str> {
        self.fields.iter().map(|b| b.name).collect()
    }

    /// The end offset of the last declared field — for the fields-cover-the-record test.
    pub fn covered_len(&self) -> usize {
        self.fields
            .iter()
            .map(|b| b.off.saturating_add(b.kind.size()))
            .max()
            .unwrap_or(0)
    }

    /// The JSON value of a field (the dump representation).
    pub fn value(&self, name: &str) -> Option<serde_json::Value> {
        let b = self.field(name)?;
        let v = match b.kind {
            Kind::U8 => serde_json::json!(self.u8(name)?),
            Kind::I8 => serde_json::json!(self.i8(name)?),
            Kind::U16 => serde_json::json!(self.u16(name)?),
            Kind::I16 => serde_json::json!(self.i16(name)?),
            Kind::U32 => serde_json::json!(self.u32(name)?),
            Kind::I32 => serde_json::json!(self.i32(name)?),
            Kind::F32 => serde_json::json!(self.f32(name)?),
            Kind::Str(_) => serde_json::json!(self.string(name)?),
            Kind::Raw(n) => serde_json::json!(hex(self.slice_of(b.off, n)?)),
        };
        Some(v)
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

/// One chunk decoded into records, or carried undecoded.
#[derive(Clone, Debug)]
pub struct Table {
    pub id: u16,
    pub name: String,
    pub chunk_version: u16,
    pub chunk_flags: u16,
    /// Record size actually used (primary or alternate schema), or the 5-byte **header** for a
    /// variable-length outline chunk (2030, 2057), whose full records are `record_size + 4·Count`.
    pub record_size: usize,
    /// 0 = primary fields, 1 = alternate fields (chunk 2016's 66-B `Strings` schema).
    pub variant: u8,
    pub records: Vec<Record>,
    /// Bytes that did not fill a whole record — preserved, never dropped. Always empty for the
    /// variable-length outline chunks, which refuse a partial record instead of trailing one.
    pub trailing: Vec<u8>,
}

impl Table {
    pub fn len(&self) -> usize {
        self.records.len()
    }

    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// The chunk's whole payload, byte for byte: the records' own bytes, then any `trailing`.
    ///
    /// It is **rebuilt on demand** rather than stored (PERF-01-RAM): the load path used to keep a
    /// second copy of every chunk beside the records' bytes, which doubled the database's raw
    /// bytes (~100 MiB of the owner's ~292 MiB resident) for a payload the game never reads -
    /// only a dump/edit round-trip does. The reconstruction is exact: `from_payload` slices the
    /// records out of the payload in order and keeps the remainder as `trailing`.
    pub fn raw_payload(&self) -> Vec<u8> {
        let capacity = self
            .records
            .iter()
            .map(|r| r.raw.len())
            .sum::<usize>()
            .saturating_add(self.trailing.len());
        let mut out = Vec::with_capacity(capacity);
        for record in &self.records {
            out.extend_from_slice(&record.raw);
        }
        out.extend_from_slice(&self.trailing);
        out
    }

    pub fn record(&self, i: usize) -> Option<&Record> {
        self.records.get(i)
    }

    pub fn iter(&self) -> impl Iterator<Item = &Record> {
        self.records.iter()
    }

    /// Decode a raw chunk payload by chunk id. Public for tests and tooling; the loader
    /// itself goes through [`Database::parse`], which resolves the schema first.
    pub fn from_chunk_payload(
        id: u16,
        variant: u8,
        payload: &[u8],
        chunk_version: u16,
        chunk_flags: u16,
    ) -> R<Table> {
        let spec = fields::spec(id).ok_or_else(|| {
            Error::new(ErrorKind::Schema).context(format!("no field map for chunk {id}"))
        })?;
        Table::from_payload(spec, variant, payload, chunk_version, chunk_flags)
    }

    /// All records where `field` equals `value` (linear; the game's tables are small enough
    /// that indexes are built by the consumers that need them).
    pub fn find_u16(&self, field: &str, value: u16) -> Vec<&Record> {
        self.iter()
            .filter(|r| r.u16(field) == Some(value))
            .collect()
    }

    /// Build a table from a raw chunk payload using the given spec/variant.
    ///
    /// Fallible only for the variable-length outline chunks (2030, 2057), whose record length is
    /// read from the bytes: a record that overruns the payload is refused, not truncated.
    fn from_payload(
        spec: &TableSpec,
        variant: u8,
        payload: &[u8],
        chunk_version: u16,
        chunk_flags: u16,
    ) -> R<Table> {
        if spec.layout == Layout::OutlinePoints {
            return from_outline_payload(spec, payload, chunk_version, chunk_flags);
        }
        let want = if variant == 1 {
            spec.alt_sizes
                .first()
                .map(|s| *s as usize)
                .unwrap_or(spec.record_size as usize)
        } else {
            spec.record_size as usize
        }
        .max(1);
        let decl: &[Field] = if variant == 1 {
            spec.alt_fields
        } else {
            spec.fields
        };
        let fields: std::sync::Arc<[Bound]> = bound_fields(decl, None).into();
        let n = payload.len() / want;
        let mut records = Vec::with_capacity(n.min(4096));
        for i in 0..n {
            let start = i.saturating_mul(want);
            let end = start.saturating_add(want);
            if let Some(slice) = payload.get(start..end) {
                records.push(Record {
                    index: i,
                    raw: slice.to_vec(),
                    fields: std::sync::Arc::clone(&fields),
                });
            }
        }
        let consumed = n.saturating_mul(want);
        let trailing = payload.get(consumed..).unwrap_or(&[]).to_vec();
        Ok(Table {
            id: spec.id,
            name: spec.name.to_string(),
            chunk_version,
            chunk_flags,
            record_size: want,
            variant,
            records,
            trailing,
        })
    }
}

/// The declared fields bound to byte offsets, with the variable-length `Coords2D` span appended
/// when the record is an outline (`points_bytes = Some(4·Count)`).
pub(crate) fn bound_fields(decl: &[Field], points_bytes: Option<usize>) -> Vec<Bound> {
    let mut fields: Vec<Bound> = Vec::with_capacity(decl.len().saturating_add(1));
    let mut off = 0usize;
    for decl_field in decl {
        fields.push(Bound {
            name: decl_field.name,
            off,
            kind: decl_field.kind,
            aliases: decl_field.aliases,
        });
        off = off.saturating_add(decl_field.kind.size());
    }
    if let Some(bytes) = points_bytes {
        fields.push(Bound {
            name: OUTLINE_POINTS,
            off,
            kind: Kind::Raw(bytes),
            aliases: &[],
        });
    }
    fields
}

/// The refusal for a malformed outline record: it names the chunk, the record index, the byte
/// offset the record starts at, the declared `Count` (when it was read) and what was wrong.
fn outline_error(id: u16, index: usize, off: usize, count: Option<usize>, why: &str) -> Error {
    let count = count
        .map(|c| format!("Count {c}"))
        .unwrap_or_else(|| "no Count read".to_string());
    Error::new(ErrorKind::Parse).context(format!(
        "chunk {id} record {index} at byte {off}: {why} ({count}); the payload is not a whole \
         number of outline records"
    ))
}

/// Decode a variable-length outline chunk (2030 `building_polygon`, 2057 `object_outlines`).
///
/// Every record is a 5-byte header `{ID u16, OutlineID u8, bCastShadow u8, Count u8}` followed by
/// `Count × {X i16, Y i16}` (the official tool's own note: *"Coordinates may be negative; they are
/// signed 16bit integers."*). The `Count` byte is the record's own length, so the split is read
/// from the bytes, not chosen. `Count` is a `u8`, so a record is at most 1,025 bytes and the loop
/// consumes at least the 5-byte header each turn: nothing is allocated from the count alone, and a
/// `Count` that overruns the payload — or a truncated header — is a refusal (`outline_error`),
/// never a partial record.
fn from_outline_payload(
    spec: &TableSpec,
    payload: &[u8],
    chunk_version: u16,
    chunk_flags: u16,
) -> R<Table> {
    let mut records: Vec<Record> = Vec::new();
    let mut off = 0usize;
    while off < payload.len() {
        let index = records.len();
        let header_end = off
            .checked_add(OUTLINE_HEADER)
            .ok_or_else(|| outline_error(spec.id, index, off, None, "header offset overflow"))?;
        let header = payload
            .get(off..header_end)
            .ok_or_else(|| outline_error(spec.id, index, off, None, "truncated 5-byte header"))?;
        let count = usize::from(header.get(4).copied().unwrap_or(0));
        let points = count.saturating_mul(4);
        let end = header_end.checked_add(points).ok_or_else(|| {
            outline_error(spec.id, index, off, Some(count), "record length overflow")
        })?;
        let raw = payload.get(off..end).ok_or_else(|| {
            outline_error(
                spec.id,
                index,
                off,
                Some(count),
                "Count overruns the payload",
            )
        })?;
        records.push(Record {
            index,
            raw: raw.to_vec(),
            fields: bound_fields(spec.fields, Some(points)).into(),
        });
        off = end;
    }
    Ok(Table {
        id: spec.id,
        name: spec.name.to_string(),
        chunk_version,
        chunk_flags,
        record_size: OUTLINE_HEADER,
        variant: 0,
        records,
        trailing: Vec::new(),
    })
}

/// A chunk we deliberately did not decode (no attested field map). Raw payload retained.
#[derive(Clone, Debug)]
pub struct Undecoded {
    pub id: u16,
    pub version: u16,
    pub flags: u16,
    pub stored_size: u32,
    pub payload: Vec<u8>,
}

/// A loaded database.
#[derive(Clone, Debug)]
pub struct Database {
    pub path: String,
    /// Header `X`/`Y` verbatim (uninterpreted — `docs/FORMATS.md` §3.1).
    pub header_x: u32,
    pub header_y: u32,
    pub tables: Vec<Table>,
    pub undecoded: Vec<Undecoded>,
    /// Chunk ids seen in file order.
    pub chunk_order: Vec<u16>,
    /// `TextID` -> positions in the text table's records (file order), built on first use.
    pub(crate) text_index: std::sync::OnceLock<std::collections::HashMap<u16, Vec<usize>>>,
}

impl Database {
    /// Load and decode a CFF database.
    pub fn load(path: &std::path::Path) -> R<Database> {
        let bytes = std::fs::read(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read {}", path.display()))
                .context(e.to_string())
        })?;
        Self::parse(&bytes).map(|mut db| {
            db.path = path.to_string_lossy().into_owned();
            db
        })
    }

    /// Parse an in-memory CFF image.
    pub fn parse(bytes: &[u8]) -> R<Database> {
        let file = ChunkFile::parse(bytes)?;
        let header = file.header();
        let mut tables = Vec::new();
        let mut undecoded = Vec::new();
        let mut chunk_order = Vec::with_capacity(file.chunks().len());
        for d in file.chunks() {
            chunk_order.push(d.id as u16);
            let payload = file.payload(d, bytes)?;
            let id = d.id as u16;
            let Some(spec) = fields::spec(id) else {
                undecoded.push(Undecoded {
                    id,
                    version: d.version,
                    flags: d.flags,
                    stored_size: d.data_size,
                    payload,
                });
                continue;
            };
            // Resolve the schema: primary size when it divides exactly, else an alternate,
            // else primary size with a preserved remainder. Never silently re-interpret. The
            // variable-length outline chunks (2030, 2057) take their own path and are fallible:
            // a record that overruns the payload is refused (see `from_outline_payload`).
            let variant = schema_variant(spec, payload.len());
            tables.push(Table::from_payload(
                spec, variant, &payload, d.version, d.flags,
            )?);
        }
        Ok(Database {
            path: String::new(),
            header_x: header.x,
            header_y: header.y,
            tables,
            undecoded,
            chunk_order,
            text_index: Default::default(),
        })
    }

    pub fn table(&self, id: u16) -> Option<&Table> {
        self.tables.iter().find(|t| t.id == id)
    }

    pub fn table_named(&self, name: &str) -> Option<&Table> {
        self.tables.iter().find(|t| t.name == name)
    }

    pub fn total_records(&self) -> usize {
        self.tables.iter().map(Table::len).sum()
    }
}

/// 0 = primary schema, 1 = first alternate schema that divides the payload exactly.
fn schema_variant(spec: &TableSpec, payload_len: usize) -> u8 {
    if payload_len.is_multiple_of(spec.record_size as usize) {
        return 0;
    }
    for (i, alt) in spec.alt_sizes.iter().enumerate() {
        if payload_len.is_multiple_of(*alt as usize) {
            return i as u8 + 1;
        }
    }
    0
}

/// Public schema resolution for a chunk id and a payload length (tests and tooling).
pub fn resolve_variant(id: u16, payload_len: usize) -> Option<u8> {
    fields::spec(id).map(|spec| schema_variant(spec, payload_len))
}
