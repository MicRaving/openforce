// SPDX-License-Identifier: GPL-3.0-or-later
//! The `.map` document: parse, typed views, JSON round-trip, and two encoders.
//!
//! The container comes from [`sf_io::chunkfile::ChunkFile`]; this crate adds the map
//! projections ([`crate::views`]) and the writers. Two writers, on purpose:
//!
//! * [`MapDocument::encode`] — re-encodes the **decoded** payloads as raw chunks (a semantic
//!   round-trip: same payloads, smaller or larger file, no zlib);
//! * [`MapDocument::encode_from_source`] — re-emits the original containers, descriptor for
//!   descriptor, copying every **stored** payload verbatim, original zlib streams included
//!   (a byte-identical round-trip — the proof that nothing was lost on the way through).

use crate::base64;
use crate::ids;
use crate::views::{
    ByteList, CellPatch, CountedBytes, CreoPlacement, FlaggedCell, Lightmap, MapSettings, MapViews,
    ObjectPlacement, OpaqueBlock, PortalPlacement, RegionSeed, ScatterGrid, ScatterTable,
    SpecialPlacement, StartPoint, TileLayer, UndecodedChunk, WorldObjectPlacement,
};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sf_core::error::{Error, ErrorKind, R};
use sf_io::chunkfile::ChunkFile;

/// The 20-byte container header, stored verbatim.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MapHeader {
    pub magic: u32,
    pub version: u32,
    pub x: u32,
    pub y: u32,
    pub pad: u32,
}

/// One chunk: id (with the slot in the high word), version, flags and its **decoded**
/// payload. Raw stored bytes are not kept — [`MapDocument::encode_from_source`] reads those
/// from the source file directly.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MapChunk {
    pub id: u32,
    pub slot: u16,
    pub base_id: u16,
    pub version: u16,
    pub flags: u16,
    pub payload: Vec<u8>,
}

/// A note attached to the document (why something is opaque, what was tolerated).
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct MapNote {
    pub chunk_id: u32,
    pub note: String,
}

/// A parsed map: header, chunks, the typed views, and every note worth recording.
#[derive(Clone, Debug, Default)]
pub struct MapDocument {
    pub header: Option<MapHeader>,
    pub chunks: Vec<MapChunk>,
    pub views: MapViews,
    pub notes: Vec<MapNote>,
    pub path: String,
}

impl MapDocument {
    /// Parse a map from memory.
    pub fn parse(bytes: &[u8]) -> R<MapDocument> {
        let file = ChunkFile::parse(bytes)?;
        let h = file.header();
        let mut doc = MapDocument {
            header: Some(MapHeader {
                magic: h.magic,
                version: h.version,
                x: h.x,
                y: h.y,
                pad: h.pad,
            }),
            chunks: Vec::with_capacity(file.chunks().len()),
            views: MapViews::default(),
            notes: Vec::new(),
            path: String::new(),
        };
        for d in file.chunks() {
            let payload = file.payload(d, bytes)?;
            let base_id = d.id as u16;
            let slot = (d.id >> 16) as u16;
            doc.chunks.push(MapChunk {
                id: d.id,
                slot,
                base_id,
                version: d.version,
                flags: d.flags,
                payload,
            });
        }
        let (views, notes) = Self::project(&doc.chunks);
        doc.views = views;
        doc.notes = notes;
        Ok(doc)
    }

    /// Parse from disk.
    pub fn load(path: &std::path::Path) -> R<MapDocument> {
        let bytes = std::fs::read(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read {}", path.display()))
                .context(e.to_string())
        })?;
        let mut doc = MapDocument::parse(&bytes)?;
        doc.path = path.to_string_lossy().into_owned();
        Ok(doc)
    }

    /// The header chunk count (`informational` per the container spec).
    pub fn header_count(&self) -> u32 {
        self.header.as_ref().map(|h| h.y).unwrap_or(0)
    }

    /// All chunks with a base id, in file order.
    pub fn chunks_with(&self, base_id: u16) -> Vec<&MapChunk> {
        self.chunks
            .iter()
            .filter(|c| c.base_id == base_id)
            .collect()
    }

    /// The tile-type chunk (`0x2`), if present.
    pub fn tile_layer_chunk(&self) -> Option<&MapChunk> {
        self.chunks
            .iter()
            .find(|c| c.base_id == ids::CHUNK_TILE_LAYER)
    }

    /// The height field, row-major (`height[y * size + x]`), assembled from the `(row<<16)|6`
    /// rows, in the engine's height units (docs/spec/MAP-01.md). `None` without a map size;
    /// a row the map does not carry stays 0.
    pub fn height_field(&self) -> Option<Vec<u16>> {
        let size = self.map_size()? as usize;
        let mut field = vec![0u16; size.checked_mul(size)?];
        for row in &self.views.slots {
            let y = row.slot as usize;
            if y >= size {
                continue;
            }
            for (x, &h) in row.samples.iter().take(size).enumerate() {
                if let Some(cell) = field.get_mut(y * size + x) {
                    *cell = h;
                }
            }
        }
        Some(field)
    }

    /// Map size from the tile layer, else `None`.
    pub fn map_size(&self) -> Option<u16> {
        self.views.tile_layer.as_ref().map(|h| h.map_size)
    }

    /// Project every chunk into the views, recording what stays opaque and what fails.
    /// Project every chunk into typed views; returns them plus the notes worth recording.
    /// An associated function so the chunk borrows and the target view are independent.
    fn project(chunks: &[MapChunk]) -> (MapViews, Vec<MapNote>) {
        let mut views = MapViews::default();
        let mut notes = Vec::new();
        let slots = chunks
            .iter()
            .filter(|c| c.base_id == ids::CHUNK_SLOT)
            .count();
        for chunk in chunks {
            let p = chunk.payload.clone();
            let id = chunk.id;
            let base = chunk.base_id;
            match ids::kind_of(base) {
                Some(ids::ChunkKind::TileLayer) => match TileLayer::parse(id, &p) {
                    Ok(h) => views.tile_layer = Some(h),
                    Err(e) => push_undecoded(&mut views, id, e.to_string(), &p),
                },
                Some(ids::ChunkKind::SlotColumn) => {
                    let map_size = views
                        .tile_layer
                        .as_ref()
                        .map(|h| h.map_size as usize)
                        .unwrap_or_else(|| p.len() / 2);
                    match crate::views::SlotColumn::parse(id, chunk.slot, map_size, &p) {
                        Ok(s) => views.slots.push(s),
                        Err(e) => push_undecoded(&mut views, id, e.to_string(), &p),
                    }
                }
                Some(ids::ChunkKind::Creo) => {
                    // The record size is the chunk's own version (v1 = 9 B, v2 = 10 B, v3 = 11 B,
                    // the sizes the engine divides the chunk by at 0x006DA6E0); the payload length
                    // cannot decide it (a v3 payload can also be a multiple of 9). A trailing run
                    // shorter than one record is preserved, not mis-sliced.
                    let size = creo_record_size(chunk.version);
                    let mut at = 0usize;
                    while at + size <= p.len() {
                        match CreoPlacement::parse(id, p.get(at..at + size).unwrap_or(&[])) {
                            Ok(c) => views.creos.push(c),
                            Err(e) => {
                                push_undecoded(&mut views, id, e.to_string(), &p);
                                break;
                            }
                        }
                        at += size;
                    }
                    let tail = p.get(at..).unwrap_or(&[]);
                    if !tail.is_empty() {
                        push_undecoded_remainder(&mut views, id, size, tail);
                    }
                }
                Some(ids::ChunkKind::Object) => {
                    // The record size is the chunk's own version (v4 = 13 B, v5 = 14 B). A v4
                    // payload can also be a multiple of 14, so the old "divisible by 14" test
                    // mis-read version-4 payloads; the version is the evidence, the
                    // divisibility is not. A trailing run shorter than one record is preserved.
                    let size = object_record_size(chunk.version);
                    let mut at = 0usize;
                    while at + size <= p.len() {
                        match ObjectPlacement::parse_at(id, &p, at, size) {
                            Ok(o) => views.objects.push(o),
                            Err(e) => {
                                push_undecoded(&mut views, id, e.to_string(), &p);
                                break;
                            }
                        }
                        at += size;
                    }
                    let tail = p.get(at..).unwrap_or(&[]);
                    if !tail.is_empty() {
                        push_undecoded_remainder(&mut views, id, size, tail);
                    }
                }
                Some(ids::ChunkKind::WorldObject) => {
                    // The record size is the chunk's own version (v1–v3 = 8 B, v4 = 12, v5 = 14,
                    // v6 = 16); the payload length cannot decide it (a v4 payload can also be a
                    // multiple of 16, and the old "divisible by 16" rule read the 15 non-v6 chunks
                    // at a 16-byte stride — `evidence/wave-q-04-placement.md` §5.3, ledger
                    // `WP-Q-2`). A trailing run shorter than one record is preserved, not
                    // mis-sliced.
                    let size = crate::views::world_object_record_size(chunk.version);
                    let mut at = 0usize;
                    while at + size <= p.len() {
                        match WorldObjectPlacement::parse_at(id, &p, at, size, chunk.version) {
                            Ok(w) => views.world_objects.push(w),
                            Err(e) => {
                                push_undecoded(&mut views, id, e.to_string(), &p);
                                break;
                            }
                        }
                        at += size;
                    }
                    let tail = p.get(at..).unwrap_or(&[]);
                    if !tail.is_empty() {
                        push_undecoded_remainder(&mut views, id, size, tail);
                    }
                }
                Some(ids::ChunkKind::Special) => {
                    let mut at = 0usize;
                    while at + 9 <= p.len() {
                        match SpecialPlacement::parse(id, p.get(at..at + 9).unwrap_or(&[])) {
                            Ok(s) => views.specials.push(s),
                            Err(e) => {
                                push_undecoded(&mut views, id, e.to_string(), &p);
                                break;
                            }
                        }
                        at += 9;
                    }
                }
                Some(ids::ChunkKind::ScatterGrid) => match ScatterGrid::parse_dense(id, &p) {
                    Ok(g) => views.scatter_grid = Some(g),
                    Err(e) => push_undecoded(&mut views, id, e.to_string(), &p),
                },
                Some(ids::ChunkKind::ScatterTable) => match ScatterTable::parse(id, &p) {
                    Ok(t) => views.scatter_table = Some(t),
                    Err(e) => push_undecoded(&mut views, id, e.to_string(), &p),
                },
                Some(ids::ChunkKind::Portal) => {
                    let mut at = 0usize;
                    while at + 8 <= p.len() {
                        match PortalPlacement::parse(id, p.get(at..at + 8).unwrap_or(&[])) {
                            Ok(x) => views.portals.push(x),
                            Err(e) => {
                                push_undecoded(&mut views, id, e.to_string(), &p);
                                break;
                            }
                        }
                        at += 8;
                    }
                }
                Some(ids::ChunkKind::FlaggedCells) => {
                    let mut at = 0usize;
                    while at + 4 <= p.len() {
                        let cell = FlaggedCell {
                            x: crate::payload::le_u16(&p, at).unwrap_or(0),
                            y: crate::payload::le_u16(&p, at + 2).unwrap_or(0),
                        };
                        if base == ids::CHUNK_BRIDGE_CELLS {
                            views.bridge_cells.push(cell);
                        } else {
                            views.flagged_cells.push(cell);
                        }
                        at += 4;
                    }
                }
                Some(ids::ChunkKind::CountedBytes) => {
                    // Two chunks share the framing, not the meaning: `0x2E` is the clan id
                    // list and `0x2C` is the map's byte list. The byte list gets its own
                    // view because its framing is attested by a shipped reader and its
                    // values carry a measured invariant (`evidence/wave-al-04-2c.md`).
                    if base == ids::CHUNK_BYTE_LIST {
                        match ByteList::parse(id, &p) {
                            Ok(b) => views.byte_list = Some(b),
                            Err(e) => push_undecoded(&mut views, id, e.to_string(), &p),
                        }
                    } else {
                        match CountedBytes::parse(id, ids::chunk_label(base).as_str(), &p) {
                            Ok(c) => views.clan_ids = Some(c),
                            Err(e) => push_undecoded(&mut views, id, e.to_string(), &p),
                        }
                    }
                }
                Some(ids::ChunkKind::RegionSeeds) => {
                    let count = p.first().copied().unwrap_or(0) as usize;
                    let mut at = 1usize;
                    for _ in 0..count {
                        if at + 7 > p.len() {
                            break;
                        }
                        let rec = p.get(at..at + 7).unwrap_or(&[]);
                        views.region_seeds.push(RegionSeed {
                            w0: crate::payload::le_u16(rec, 0).unwrap_or(0),
                            w1: crate::payload::le_u16(rec, 2).unwrap_or(0),
                            w2: crate::payload::le_u16(rec, 4).unwrap_or(0),
                            b0: rec.get(6).copied().unwrap_or(0),
                        });
                        at += 7;
                    }
                }
                Some(ids::ChunkKind::StartPoints) => {
                    let count = crate::payload::le_u32(&p, 0).unwrap_or(0) as usize;
                    let mut at = 4usize;
                    for _ in 0..count {
                        if at + 8 > p.len() {
                            break;
                        }
                        views.start_points.push(StartPoint {
                            w0: crate::payload::le_u16(&p, at).unwrap_or(0),
                            w1: crate::payload::le_u16(&p, at + 2).unwrap_or(0),
                            w2: crate::payload::le_u32(&p, at + 4).unwrap_or(0),
                        });
                        at += 8;
                    }
                }
                Some(ids::ChunkKind::CellPatches) => {
                    // The payload is `{u32 count}` + `count x {u8, u16, u16}` (5 B); reading it
                    // from offset 0 at a 5-byte stride put 3 % of the records in grid, the
                    // count-prefixed read puts 100 % (`evidence/wave-aa-09-water.md` §2).
                    match CellPatch::parse_payload(id, &p) {
                        Ok(patches) => views.cell_patches.extend(patches),
                        Err(e) => push_undecoded(&mut views, id, e.to_string(), &p),
                    }
                }
                Some(ids::ChunkKind::Settings) => match MapSettings::parse(id, &p) {
                    Ok(s) => views.settings = Some(s),
                    Err(e) => push_undecoded(&mut views, id, e.to_string(), &p),
                },
                Some(ids::ChunkKind::Lightmap) => {
                    match Lightmap::parse_versioned(id, chunk.version, &p) {
                        Ok(l) => views.lightmap = Some(l),
                        // The framing did not close: the chunk is kept verbatim, never re-sliced.
                        Err(_) => push_opaque(
                            &mut views,
                            id,
                            "lightmap (no unique width/height tuple closed the payload)",
                            &p,
                        ),
                    }
                }
                Some(ids::ChunkKind::Opaque) => {
                    push_opaque(&mut views, id, ids::chunk_label(base).as_str(), &p)
                }
                None => push_opaque(
                    &mut views,
                    id,
                    "chunk id outside the documented inventory",
                    &p,
                ),
            }
        }
        if slots > 0 {
            notes.push(MapNote {
                chunk_id: 0x6,
                note: format!("{slots} slot columns projected"),
            });
        }
        (views, notes)
    }
    pub fn to_json(&self) -> Value {
        let header = self.header.as_ref().map(|h| {
            serde_json::json!({
                "magic": format!("0x{:08x}", h.magic),
                "version": h.version,
                "x": h.x,
                "y": h.y,
                "pad": h.pad,
            })
        });
        let chunks: Vec<Value> = self
            .chunks
            .iter()
            .map(|c| {
                serde_json::json!({
                    "id": format!("0x{c:08x}", c = c.id),
                    "base_id": format!("0x{:04x}", c.base_id),
                    "slot": c.slot,
                    "version": c.version,
                    "flags": c.flags,
                    "payload_b64": base64::encode(&c.payload),
                    "len": c.payload.len(),
                })
            })
            .collect();
        serde_json::json!({
            "schema": crate::json::JSON_SCHEMA,
            "path": self.path,
            "header": header,
            "chunks": chunks,
            "views": serde_json::to_value(&self.views).unwrap_or(Value::Null),
            "notes": self.notes,
        })
    }

    /// Reload a document from its JSON dump (the conversion path's other half).
    pub fn from_json(v: &Value) -> R<MapDocument> {
        let mut doc = MapDocument::default();
        if let Some(h) = v.get("header") {
            let parse_hex = |k: &str| -> u32 {
                h.get(k)
                    .and_then(|x| x.as_str())
                    .and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok())
                    .unwrap_or(0)
            };
            doc.header = Some(MapHeader {
                magic: parse_hex("magic"),
                version: h.get("version").and_then(|x| x.as_u64()).unwrap_or(0) as u32,
                x: parse_hex("x"),
                y: parse_hex("y"),
                pad: parse_hex("pad"),
            });
        }
        if let Some(cs) = v.get("chunks").and_then(|c| c.as_array()) {
            for c in cs {
                let id = c
                    .get("id")
                    .and_then(|x| x.as_str())
                    .and_then(|s| u32::from_str_radix(s.trim_start_matches("0x"), 16).ok())
                    .unwrap_or(0);
                let payload = c
                    .get("payload_b64")
                    .and_then(|x| x.as_str())
                    .and_then(|s| base64::decode(s).ok())
                    .unwrap_or_default();
                doc.chunks.push(MapChunk {
                    id,
                    slot: c.get("slot").and_then(|x| x.as_u64()).unwrap_or(0) as u16,
                    base_id: id as u16,
                    version: c.get("version").and_then(|x| x.as_u64()).unwrap_or(0) as u16,
                    flags: c.get("flags").and_then(|x| x.as_u64()).unwrap_or(0) as u16,
                    payload,
                });
            }
        }
        doc.path = v
            .get("path")
            .and_then(|x| x.as_str())
            .unwrap_or("")
            .to_string();
        // The dump carries the projections as data; re-projecting from the chunk bytes is
        // the stronger check (the two must agree).
        let (views, notes) = Self::project(&doc.chunks);
        doc.views = views;
        doc.notes = notes;
        if let Some(views) = v.get("views") {
            if let Ok(dumped) = serde_json::from_value::<MapViews>(views.clone()) {
                let re = serde_json::to_value(&doc.views).unwrap_or(Value::Null);
                if re != serde_json::to_value(&dumped).unwrap_or(Value::Null) {
                    return Err(Error::new(ErrorKind::Schema)
                        .context("the re-projected views disagree with the dumped views"));
                }
            }
        }
        Ok(doc)
    }

    /// Encode a ChunkFile v3 container from the decoded payloads (all chunks raw).
    pub fn encode(&self) -> Vec<u8> {
        let mut out = Vec::new();
        let h = self.header.clone().unwrap_or(MapHeader {
            magic: sf_io::chunkfile::MAGIC,
            version: ids::MAP_CONTAINER_VERSION,
            x: ids::MAP_FILE_TYPE,
            y: self.header_count(),
            pad: 0,
        });
        out.extend_from_slice(&h.magic.to_le_bytes());
        out.extend_from_slice(&h.version.to_le_bytes());
        out.extend_from_slice(&h.x.to_le_bytes());
        out.extend_from_slice(&h.y.to_le_bytes());
        out.extend_from_slice(&h.pad.to_le_bytes());
        for c in &self.chunks {
            let size = c.payload.len().min(u32::MAX as usize) as u32;
            out.extend_from_slice(&c.id.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes()); // flags: raw
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&c.version.to_le_bytes());
            out.extend_from_slice(&size.to_le_bytes());
            out.extend_from_slice(&c.payload);
        }
        out
    }

    /// Re-emit the source container byte-for-byte: the original header, descriptors and
    /// stored payloads. `source` is the original file bytes; `None` errors with the reason.
    pub fn encode_from_source(source: &[u8]) -> R<Vec<u8>> {
        let file = ChunkFile::parse(source)?;
        let h = file.header();
        let mut out = Vec::with_capacity(source.len());
        out.extend_from_slice(&h.magic.to_le_bytes());
        out.extend_from_slice(&h.version.to_le_bytes());
        out.extend_from_slice(&h.x.to_le_bytes());
        out.extend_from_slice(&h.y.to_le_bytes());
        out.extend_from_slice(&h.pad.to_le_bytes());
        for d in file.chunks() {
            let stored = file.stored_payload(d, source)?;
            out.extend_from_slice(&d.id.to_le_bytes());
            out.extend_from_slice(&d.flags.to_le_bytes());
            out.extend_from_slice(&d.data_size.to_le_bytes());
            out.extend_from_slice(&d.version.to_le_bytes());
            out.extend_from_slice(&d.decompressed_size.to_le_bytes());
            out.extend_from_slice(&stored);
        }
        if out.len() != source.len() {
            return Err(Error::new(ErrorKind::Parse)
                .context("encode_from_source: the re-emitted size differs from the source")
                .context(format!("{} bytes vs {}", out.len(), source.len())));
        }
        Ok(out)
    }
}

/// Record the bytes left after the last complete record of a version-sized family (a
/// malformed payload whose length is not a multiple of the record size). The remainder is
/// kept verbatim; nothing is sliced past the last complete record.
fn push_undecoded_remainder(views: &mut MapViews, id: u32, size: usize, tail: &[u8]) {
    views.undecoded.push(UndecodedChunk {
        chunk_id: id,
        label: ids::chunk_label(id as u16),
        reason: format!(
            "payload does not close on {size} B records; {} trailing bytes preserved",
            tail.len()
        ),
        bytes: tail.to_vec(),
    });
}

/// The `0x0B` creo record size the chunk's version selects: 11 B on v3, 10 B on v2, 9 B on v1 —
/// the three sizes the engine itself divides the chunk's remaining size by at `0x006DA6E0`
/// (0xb / 10 / 9) before reading one building record of that size. An unrecognised version
/// resolves to the smallest, so no record is over-read.
fn creo_record_size(version: u16) -> usize {
    match version {
        3 => 11,
        2 => 10,
        _ => 9,
    }
}

/// The `0x0C` object record size the chunk's version selects: 14 B on v5, 13 B otherwise (v4).
/// An unrecognised version resolves to the smaller size, so no record is over-read.
fn object_record_size(version: u16) -> usize {
    if version == 5 {
        14
    } else {
        13
    }
}

/// Record an opaque chunk (payload preserved verbatim in the views).
fn push_opaque(views: &mut MapViews, id: u32, label: &str, p: &[u8]) {
    views.opaque.push(OpaqueBlock {
        chunk_id: id,
        label: label.to_string(),
        bytes: p.to_vec(),
    });
}

/// Record a chunk that stayed undecoded (its payload is still preserved).
fn push_undecoded(views: &mut MapViews, id: u32, reason: String, p: &[u8]) {
    views.undecoded.push(UndecodedChunk {
        chunk_id: id,
        label: ids::chunk_label(id as u16),
        reason,
        bytes: p.to_vec(),
    });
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

    /// One synthetic chunk with `version` and `payload`.
    fn chunk(base_id: u16, version: u16, payload: Vec<u8>) -> MapChunk {
        MapChunk {
            id: u32::from(base_id),
            slot: 0,
            base_id,
            version,
            flags: 0,
            payload,
        }
    }

    /// A payload of `n` records of `size` bytes with the leading word `i`, `0xA0`.
    fn records(n: usize, size: usize) -> Vec<u8> {
        let mut v = vec![0u8; n * size];
        for i in 0..n {
            let at = i * size;
            v[at] = (i & 0xff) as u8;
            v[at + 1] = 0xA0;
        }
        v
    }

    /// The leading-word value a record `i` of `records` carries.
    fn marker(i: usize) -> u16 {
        0xA000 + i as u16
    }

    fn lead_words(views: &MapViews) -> Vec<u16> {
        views.objects.iter().map(|o| o.w0).collect()
    }

    /// The defect, at the document level: a **v4** (13 B) payload whose length is a multiple
    /// of 14 must decode to every record. The old rule read 14-byte slices at a 13-byte
    /// stride and mis-read the chunk; this asserts the version decides.
    #[test]
    fn a_v4_payload_that_is_a_multiple_of_14_decodes_every_record() {
        for n in 1..=12usize {
            let p = records(n, 13);
            assert_eq!(
                p.len().is_multiple_of(14),
                (n * 13).is_multiple_of(14),
                "the case is real"
            );
            let ch = chunk(ids::CHUNK_OBJECT, 4, p);
            let (views, _) = MapDocument::project(&[ch]);
            assert_eq!(
                lead_words(&views),
                (0..n).map(marker).collect::<Vec<_>>(),
                "v4, {n} records ({})",
                n * 13
            );
            assert!(
                views.undecoded.is_empty(),
                "no remainder for a clean v4 payload"
            );
        }
    }

    /// The same records at version 5 are 14-byte records; the version, not the length, decides.
    #[test]
    fn a_v5_payload_decodes_at_14_byte_records() {
        let p = records(5, 14);
        let (views, _) = MapDocument::project(&[chunk(ids::CHUNK_OBJECT, 5, p)]);
        assert_eq!(lead_words(&views), (0..5).map(marker).collect::<Vec<_>>());
        assert!(views.undecoded.is_empty());
    }

    /// A v3 creo payload with more than one record must be read at 11 B, not 10 B.
    #[test]
    fn a_v3_creo_payload_reads_at_11_bytes() {
        let p = records(3, 11);
        let (views, _) = MapDocument::project(&[chunk(ids::CHUNK_CREO, 3, p)]);
        // The leading word of each 11-byte record is the id_low in the record's layout.
        let lows: Vec<u16> = views.creos.iter().map(|c| c.id_low).collect();
        assert_eq!(lows, (0..3).map(marker).collect::<Vec<_>>());
        assert_eq!(views.creos.len(), 3, "three records, not mis-aligned");
        assert!(views.undecoded.is_empty());
    }

    /// A malformed payload that does not close on the record size: the complete records are
    /// projected and the trailing run is classified as preserved (undecoded), never mis-sliced.
    #[test]
    fn a_remainder_is_preserved_and_not_read_as_a_record() {
        let mut p = records(3, 13);
        p.extend_from_slice(&[0xEE, 0xFF, 0x11]); // 3 bytes, not a record
        let (views, _) = MapDocument::project(&[chunk(ids::CHUNK_OBJECT, 4, p)]);
        assert_eq!(lead_words(&views), (0..3).map(marker).collect::<Vec<_>>());
        assert_eq!(views.undecoded.len(), 1);
        assert_eq!(views.undecoded.first().map(|u| u.bytes.len()), Some(3));
    }

    /// An empty payload yields no records and no remainder.
    #[test]
    fn an_empty_payload_is_empty_and_not_a_remainder() {
        let (views, _) = MapDocument::project(&[chunk(ids::CHUNK_OBJECT, 4, Vec::new())]);
        assert!(views.objects.is_empty());
        assert!(views.undecoded.is_empty());
    }

    /// The `0x0B` version resolution: 9 B on v1, 10 B on v2, 11 B on v3, as the engine divides by
    /// them at 0x006DA6E0; unknown -> the smaller, never over-read.
    #[test]
    fn creo_record_size_follows_the_version() {
        assert_eq!(creo_record_size(1), 9);
        assert_eq!(creo_record_size(2), 10);
        assert_eq!(creo_record_size(3), 11);
        assert_eq!(
            creo_record_size(0),
            9,
            "unknown -> smaller, never over-read"
        );
        assert_eq!(creo_record_size(0xFFFF), 9);
    }

    /// The `0x0C` version resolution: 14 B on v5, 13 B otherwise; conservative on unknown.
    #[test]
    fn object_record_size_follows_the_version() {
        assert_eq!(object_record_size(4), 13);
        assert_eq!(object_record_size(5), 14);
        assert_eq!(
            object_record_size(0),
            13,
            "unknown -> smaller, never over-read"
        );
        assert_eq!(object_record_size(0xFFFF), 13);
    }

    /// The `0x1D` defect, at the document level: a **v4** (12 B) payload whose length is also a
    /// multiple of 16 must decode to every record. The old rule read 16-byte slices at a 12-byte
    /// stride and swallowed records; this asserts the version decides.
    #[test]
    fn a_v4_world_object_payload_that_is_a_multiple_of_16_decodes_every_record() {
        // Four v4 records of 12 B = 48 B, a multiple of 16.
        let mut p = vec![0u8; 4 * 12];
        for i in 0..4usize {
            let at = i * 12;
            p[at] = (i & 0xff) as u8;
            p[at + 1] = 0xA0;
            p[at + 4] = (i as u8) | 0x10; // object_type low byte
        }
        assert!(p.len().is_multiple_of(16));
        let (views, _) = MapDocument::project(&[chunk(ids::CHUNK_WORLD_OBJECT, 4, p)]);
        assert_eq!(
            views
                .world_objects
                .iter()
                .map(|w| w.object_type)
                .collect::<Vec<_>>(),
            (0..4).map(|i| (i as u16) | 0x10).collect::<Vec<_>>(),
            "four v4 records at a 12-byte stride"
        );
        assert!(
            views.undecoded.is_empty(),
            "a clean v4 payload leaves no remainder"
        );
        assert!(views.world_objects.iter().all(|w| w.version == 4));
    }

    /// The same family at v6 is 16-byte records, and a v5 payload is 14-byte records — the
    /// version, not the length, decides.
    #[test]
    fn world_object_versions_select_the_record_size() {
        let v6 = records(4, 16);
        let (views, _) = MapDocument::project(&[chunk(ids::CHUNK_WORLD_OBJECT, 6, v6)]);
        assert_eq!(views.world_objects.len(), 4);
        assert!(views.world_objects.iter().all(|w| w.version == 6));
        let v5 = records(3, 14);
        let (views, _) = MapDocument::project(&[chunk(ids::CHUNK_WORLD_OBJECT, 5, v5)]);
        assert_eq!(views.world_objects.len(), 3);
        assert!(views.world_objects.iter().all(|w| w.version == 5));
        assert_eq!(
            views.world_objects.first().map(|w| (w.v17, w.v34, w.v35)),
            Some((Some(0), Some(0), None)),
            "a v5 record carries bytes 8..14, not 14..16"
        );
    }

    /// A `0x1D` payload that does not close on the version's record size: the complete records
    /// are projected and the trailing run is preserved (undecoded), never mis-sliced.
    #[test]
    fn a_world_object_remainder_is_preserved() {
        let mut p = records(3, 12);
        p.extend_from_slice(&[0xEE, 0xFF, 0x11]); // 3 bytes, not a record
        let (views, _) = MapDocument::project(&[chunk(ids::CHUNK_WORLD_OBJECT, 4, p)]);
        assert_eq!(views.world_objects.len(), 3);
        assert_eq!(views.undecoded.len(), 1);
        assert_eq!(views.undecoded.first().map(|u| u.bytes.len()), Some(3));
    }
}
