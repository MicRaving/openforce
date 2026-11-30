// SPDX-License-Identifier: GPL-3.0-or-later
//! The map writer: re-emit a `.map` byte for byte, and apply cell edits to it.
//!
//! # Why the writer is a *container* writer plus a *payload* writer
//!
//! A `.map` is a ChunkFile v3 container (`docs/FORMATS.md` §3.3, §6). Two layers of bytes can
//! change when a map is written:
//!
//! * the **container** — the 20-byte header, the 16-byte descriptors and the stored payloads;
//! * a **payload** — the decoded bytes of one chunk (a height row, the tile layer).
//!
//! [`MapWriter::write_verbatim`] touches only the container: every descriptor and every stored
//! payload (original zlib streams included) is copied from the source, so the result is the
//! source byte for byte. [`MapWriter::write_edited`] re-encodes exactly the chunks whose
//! payload changed and copies every other chunk's stored bytes, so the difference between the
//! source and the result is confined to the edited chunks' payload spans.
//!
//! # The edit surface
//!
//! [`MapEdit`] names a cell and what to change there:
//!
//! * [`MapEdit::Height`] — the cell's ground height, which lives in the cell's **row chunk**
//!   `(y << 16) | 6` as one `u16` at `2 * x` (`docs/spec/MAP-01.md`: the `(row<<16)|6` columns are
//!   the heights; chunk `0x2` is the tile type);
//! * [`MapEdit::Tile`] — the cell's **tile type**, which lives in chunk `0x2` at `3 + y * side + x`.
//!
//! Each edit names the chunks it touches ([`MapEdit::touched_chunks`]); the writer refuses a
//! map that does not carry them instead of inventing a chunk.
//!
//! [`ChunkEdit`] is the whole-chunk form: it replaces one chunk's decoded payload and version
//! word ([`ChunkEdit::Replace`]) or appends a chunk the map lacks ([`ChunkEdit::Add`]). It is a
//! separate type rather than a [`MapEdit`] variant so the cell edits stay `Copy` and a payload
//! never travels by value in the cell surface. [`MapWriter::write_with_chunks`] takes both; a
//! chunk edit that names the source's own bytes and version is *not* re-encoded, so it writes
//! nothing and the stored payload (original zlib stream included) is copied.
//!
//! A new chunk is stored **compressed** by default, the way every chunk of every shipped map is
//! (`flags` = 1 on all 94,066 chunks of the 189-map corpus), with `decompressedSize` = the
//! decoded length (`docs/FORMATS.md` §3.3). [`ChunkEdit::Replace`] keeps the source chunk's
//! `flags` word and only writes the compression bit the caller asks for.
//!
//! # Validation
//!
//! [`MapWriter::write_edited`] refuses (typed [`WriteError`]) a document that would not load:
//! a header that is not a v3 map container, a chunk order that puts chunk `0x2` after the height
//! rows, a cell outside the map, a height row that is not `side` samples long, or an edited
//! payload that cannot be re-read.
//!
//! **Height bounds.** A ground height is a `u16` in the engine's height units (0.01 world units
//! each, `docs/spec/MAP-01.md`) and the writer checks exactly that: the type is the bound the
//! format states. The corpus does not narrow it — over the 181 maps, 43,712,512 height cells
//! span **0..=24,766** and the per-map maxima run from 2,263 to 24,766 with no cluster at a
//! round ceiling (`cargo run -p sf-map --example height_range`). A tighter "playable" ceiling
//! would be invented, so the editor's brush limits belong to the editor, not here. A tile type is
//! one byte and the corpus uses **0..=254**.

use std::fmt;

use crate::document::{MapChunk, MapDocument};
use crate::ids;
use crate::payload::le_u16;
use sf_io::chunkfile::{ChunkFile, FLAG_COMPRESSED, HEADER_LEN, MAGIC, V3_DESCRIPTOR_LEN};

/// Why a write was refused. Every variant names the thing that is wrong; none of them is a
/// panic, and none of them can be produced by a map the reader accepted and the writer copied.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WriteError {
    /// The document has no header (it was not parsed from a container).
    MissingHeader,
    /// The header's magic is not the ChunkFile magic.
    BadMagic(u32),
    /// The header's container version is not 3 (maps are v3 only, `docs/FORMATS.md` §6).
    BadContainerVersion(u32),
    /// The header's `fileType` word is not 1.
    BadFileType(u32),
    /// The map carries no tile layer (`0x2`), so its side is unknown.
    MissingTileLayer,
    /// The tile layer's payload does not close on `3 + side²`.
    TileLayerLength {
        /// The side the payload's `u16` declares.
        side: u16,
        /// The payload length.
        have: usize,
        /// The length the side requires.
        need: usize,
    },
    /// A chunk appears before the tile layer that the loader needs the map size for (the height
    /// rows are `side` samples long).
    ChunkBeforeTileLayer {
        /// The offending chunk's id word.
        id: u32,
    },
    /// A height row's payload is not `side` samples long.
    HeightRowLength {
        /// The row the chunk carries (`(row << 16) | 6`).
        row: u16,
        /// The payload length in bytes.
        have: usize,
        /// The length the side requires.
        need: usize,
    },
    /// An edit names a cell outside the map.
    CellOutsideMap {
        /// The cell's column.
        x: u16,
        /// The cell's row.
        y: u16,
        /// The map's side.
        side: u16,
    },
    /// A height edit names a row the map does not carry as a chunk of its own.
    MissingHeightRow(u16),
    /// A [`ChunkEdit::Replace`] names an id and version the map does not carry.
    MissingChunk {
        /// The chunk's id word.
        id: u32,
        /// The version the edit expected to replace.
        version: u16,
    },
    /// Two chunk edits name the same chunk.
    DuplicateChunkEdit(u32),
    /// A [`ChunkEdit::Add`] names an id the map already carries.
    ChunkAlreadyPresent(u32),
    /// A cell edit and a chunk edit touch the same chunk.
    ChunkEditConflict(u32),
    /// The edited payload does not re-read as the map it was written from.
    RoundTrip(String),
}

impl fmt::Display for WriteError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::MissingHeader => write!(f, "the document has no container header"),
            Self::BadMagic(m) => write!(f, "header magic 0x{m:08x} is not 0x{MAGIC:08x}"),
            Self::BadContainerVersion(v) => {
                write!(
                    f,
                    "container version {v} is not {} (maps are v3)",
                    ids::MAP_CONTAINER_VERSION
                )
            }
            Self::BadFileType(t) => write!(f, "header fileType {t} is not {}", ids::MAP_FILE_TYPE),
            Self::MissingTileLayer => write!(f, "the map carries no tile layer (chunk 0x2)"),
            Self::TileLayerLength { side, have, need } => write!(
                f,
                "tile layer declares side {side}: payload is {have} bytes, needs {need}"
            ),
            Self::ChunkBeforeTileLayer { id } => write!(
                f,
                "chunk 0x{id:08x} precedes the tile layer; its size depends on the map side"
            ),
            Self::HeightRowLength { row, have, need } => write!(
                f,
                "height row {row} is {have} bytes, needs {need} (side samples of u16)"
            ),
            Self::CellOutsideMap { x, y, side } => {
                write!(f, "cell ({x}, {y}) is outside the {side}-cell map")
            }
            Self::MissingHeightRow(row) => {
                write!(
                    f,
                    "the map carries no height row {row} (chunk 0x{row:x}0006)"
                )
            }
            Self::MissingChunk { id, version } => {
                write!(f, "the map carries no chunk 0x{id:08x} version {version}")
            }
            Self::DuplicateChunkEdit(id) => {
                write!(f, "two chunk edits name chunk 0x{id:08x}")
            }
            Self::ChunkAlreadyPresent(id) => write!(
                f,
                "chunk 0x{id:08x} is already in the map; replace it instead of adding it"
            ),
            Self::ChunkEditConflict(id) => write!(
                f,
                "chunk 0x{id:08x} is named by a cell edit and a chunk edit"
            ),
            Self::RoundTrip(why) => write!(f, "the written map does not re-read: {why}"),
        }
    }
}

impl std::error::Error for WriteError {}

/// One cell edit. The writer applies a list of edits in order; each edit touches exactly the
/// chunks [`MapEdit::touched_chunks`] names.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MapEdit {
    /// Set the ground height of cell `(x, y)` — one `u16` in the row chunk `(y << 16) | 6`.
    Height {
        /// The cell's column.
        x: u16,
        /// The cell's row.
        y: u16,
        /// The new height, in the engine's height units (0.01 world units each).
        height: u16,
    },
    /// Set the tile type of cell `(x, y)` — one byte in chunk `0x2` at `3 + y * side + x`.
    Tile {
        /// The cell's column.
        x: u16,
        /// The cell's row.
        y: u16,
        /// The new tile-type byte (an index into the map's tile table).
        tile: u8,
    },
}

impl MapEdit {
    /// The cell the edit names, as `(x, y)`.
    pub fn cell(&self) -> (u16, u16) {
        match *self {
            Self::Height { x, y, .. } | Self::Tile { x, y, .. } => (x, y),
        }
    }

    /// The id words of the chunks this edit changes: the height row for a height edit, the
    /// tile layer for a tile edit.
    pub fn touched_chunks(&self) -> Vec<u32> {
        match *self {
            Self::Height { y, .. } => vec![(u32::from(y) << 16) | u32::from(ids::CHUNK_SLOT)],
            Self::Tile { .. } => vec![u32::from(ids::CHUNK_TILE_LAYER)],
        }
    }
}

/// One whole-chunk write: a chunk's decoded payload and the version word its records are in.
///
/// * [`ChunkEdit::Replace`] rewrites the chunk the map already carries under `(id, from_version)`.
///   Its `flags` keep every bit of the source descriptor except the compression bit, which
///   `compressed` sets. Naming the source's own payload and version writes nothing.
/// * [`ChunkEdit::Add`] appends a chunk the map does not carry. The engine reads a chunk's
///   descriptor and payload in file order (`docs/FORMATS.md` §3.3), so the chunk is appended
///   after the last one; a chunk whose position is load-bearing (a height row before the tile
///   layer) is still refused by [`MapWriter::validate`].
///
/// `compressed` follows the corpus: every chunk of every shipped map carries `flags` bit 0, the
/// zlib stream `sf_io::chunkfile` writes at its default level.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ChunkEdit {
    /// Replace the payload and version of a chunk the map carries.
    Replace {
        /// The chunk's id word.
        id: u32,
        /// The version word the chunk carries now (the chunk the edit means).
        from_version: u16,
        /// The version word to write.
        version: u16,
        /// The chunk's decoded payload.
        payload: Vec<u8>,
        /// Whether to store the payload as a zlib stream.
        compressed: bool,
    },
    /// Append a chunk the map does not carry.
    Add {
        /// The chunk's id word.
        id: u32,
        /// The version word to write.
        version: u16,
        /// The chunk's decoded payload.
        payload: Vec<u8>,
        /// Whether to store the payload as a zlib stream.
        compressed: bool,
    },
}

impl ChunkEdit {
    /// The chunk's id word.
    pub fn id(&self) -> u32 {
        match self {
            Self::Replace { id, .. } | Self::Add { id, .. } => *id,
        }
    }

    /// The version word the edit writes.
    pub fn version(&self) -> u16 {
        match self {
            Self::Replace { version, .. } | Self::Add { version, .. } => *version,
        }
    }

    /// The decoded payload.
    pub fn payload(&self) -> &[u8] {
        match self {
            Self::Replace { payload, .. } | Self::Add { payload, .. } => payload,
        }
    }

    /// Whether the edit stores the payload compressed.
    pub fn compressed(&self) -> bool {
        match self {
            Self::Replace { compressed, .. } | Self::Add { compressed, .. } => *compressed,
        }
    }

    /// A compressed [`ChunkEdit::Add`] (the corpus's form for every chunk).
    pub fn add_compressed(id: u32, version: u16, payload: Vec<u8>) -> Self {
        Self::Add {
            id,
            version,
            payload,
            compressed: true,
        }
    }
}

/// What one write changed: the chunk ids whose payload was re-encoded, in file order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct WriteReport {
    /// The id words of the chunks whose stored payload is not the source's.
    pub reencoded: Vec<u32>,
    /// The number of bytes of the file that differ from the source.
    pub differing_bytes: usize,
}

/// The writer over one parsed map.
///
/// A writer is built from a [`MapDocument`]; it does not own the source bytes, because the
/// verbatim path needs nothing but the descriptors and the payloads the document already
/// keeps. The one thing the document does not keep is the *stored* (still zlib) form of a
/// flagged chunk — the edit path recompresses the chunks it changed and copies the rest, which
/// is why [`MapWriter::write_edited`] needs the source file bytes.
#[derive(Clone, Copy, Debug)]
pub struct MapWriter<'a> {
    doc: &'a MapDocument,
}

impl<'a> MapWriter<'a> {
    /// A writer over `doc`.
    pub fn new(doc: &'a MapDocument) -> Self {
        Self { doc }
    }

    /// The map's side in cells, from the tile layer's `u16`.
    pub fn side(&self) -> Result<u16, WriteError> {
        let chunk = self
            .doc
            .tile_layer_chunk()
            .ok_or(WriteError::MissingTileLayer)?;
        let side = le_u16(&chunk.payload, 0).ok_or(WriteError::MissingTileLayer)?;
        Ok(side)
    }

    /// Every check [`MapWriter::write_edited`] runs before it touches a byte.
    pub fn validate(&self) -> Result<(), WriteError> {
        let header = self.doc.header.as_ref().ok_or(WriteError::MissingHeader)?;
        if header.magic != MAGIC {
            return Err(WriteError::BadMagic(header.magic));
        }
        if header.version != ids::MAP_CONTAINER_VERSION {
            return Err(WriteError::BadContainerVersion(header.version));
        }
        if header.x != ids::MAP_FILE_TYPE {
            return Err(WriteError::BadFileType(header.x));
        }
        let side = self.side()?;
        let side_usize = usize::from(side);
        let need = side_usize
            .checked_mul(side_usize)
            .and_then(|n| n.checked_add(3))
            .ok_or(WriteError::TileLayerLength {
                side,
                have: 0,
                need: usize::MAX,
            })?;
        let mut saw_tile_layer = false;
        for chunk in &self.doc.chunks {
            if chunk.base_id == ids::CHUNK_TILE_LAYER {
                saw_tile_layer = true;
                if chunk.payload.len() != need {
                    return Err(WriteError::TileLayerLength {
                        side,
                        have: chunk.payload.len(),
                        need,
                    });
                }
                continue;
            }
            if !saw_tile_layer && chunk.base_id == ids::CHUNK_SLOT {
                // A height row before the tile layer: the loader sizes the row from the map
                // side, so it cannot be read before the side is known.
                return Err(WriteError::ChunkBeforeTileLayer { id: chunk.id });
            }
            if chunk.base_id == ids::CHUNK_SLOT {
                let row_need = side_usize.saturating_mul(2);
                if chunk.payload.len() != row_need {
                    return Err(WriteError::HeightRowLength {
                        row: chunk.slot,
                        have: chunk.payload.len(),
                        need: row_need,
                    });
                }
            }
        }
        if !saw_tile_layer {
            return Err(WriteError::MissingTileLayer);
        }
        Ok(())
    }

    /// Re-emit the container exactly as it was read: the header, every descriptor (id, flags,
    /// both size words, version) and every stored payload, in file order. `source` is the file
    /// the document was parsed from; the result equals it byte for byte.
    pub fn write_verbatim(&self, source: &[u8]) -> Result<Vec<u8>, WriteError> {
        let file = ChunkFile::parse(source)
            .map_err(|e| WriteError::RoundTrip(format!("the source does not parse: {e}")))?;
        if file.len() != self.doc.chunks.len() {
            return Err(WriteError::RoundTrip(format!(
                "the source has {} chunks, the document {}",
                file.len(),
                self.doc.chunks.len()
            )));
        }
        let mut out = Vec::with_capacity(source.len());
        let header = file.header();
        out.extend_from_slice(&header.magic.to_le_bytes());
        out.extend_from_slice(&header.version.to_le_bytes());
        out.extend_from_slice(&header.x.to_le_bytes());
        out.extend_from_slice(&header.y.to_le_bytes());
        out.extend_from_slice(&header.pad.to_le_bytes());
        for (descriptor, chunk) in file.chunks().iter().zip(&self.doc.chunks) {
            let stored = file
                .stored_payload(descriptor, source)
                .map_err(|e| WriteError::RoundTrip(e.to_string()))?;
            write_descriptor(
                &mut out,
                chunk.id,
                descriptor.flags,
                stored.len(),
                chunk.version,
                descriptor.decompressed_size,
            )?;
            out.extend_from_slice(&stored);
        }
        Ok(out)
    }

    /// Apply `edits` to `source` and return the new container.
    ///
    /// Only the chunks an edit touches are re-encoded; every other chunk's stored payload is
    /// copied from `source` verbatim, so the bytes that differ between `source` and the result
    /// lie inside the touched chunks' payload spans (and, for a compressed chunk, its size
    /// words). The result is re-read and checked before it is returned: the edited cells must
    /// carry the new values and every other chunk's decoded payload must equal the source's.
    pub fn write_edited(
        &self,
        source: &[u8],
        edits: &[MapEdit],
    ) -> Result<(Vec<u8>, WriteReport), WriteError> {
        self.write_with_chunks(source, edits, &[])
    }

    /// Apply cell edits and whole-chunk edits to `source` and return the new container.
    ///
    /// The cell edits work exactly as [`MapWriter::write_edited`] describes. Each [`ChunkEdit`]
    /// replaces one chunk the map carries or appends one it lacks. A replacement that names the
    /// source's own payload and version is not re-encoded at all, so an identity edit leaves the
    /// file byte for byte (original zlib streams included). An appended chunk goes after the last
    /// chunk, compressed unless the caller says otherwise.
    ///
    /// The result is re-read and checked before it is returned: the edited cells carry the new
    /// values, every edited chunk carries its new payload and version, an appended chunk is at
    /// the end, and every chunk nobody edited decodes to the source's bytes.
    pub fn write_with_chunks(
        &self,
        source: &[u8],
        edits: &[MapEdit],
        chunks: &[ChunkEdit],
    ) -> Result<(Vec<u8>, WriteReport), WriteError> {
        self.validate()?;
        let side = self.side()?;
        let file = ChunkFile::parse(source)
            .map_err(|e| WriteError::RoundTrip(format!("the source does not parse: {e}")))?;
        if file.len() != self.doc.chunks.len() {
            return Err(WriteError::RoundTrip(format!(
                "the source has {} chunks, the document {}",
                file.len(),
                self.doc.chunks.len()
            )));
        }

        // The payloads to re-encode, keyed by file position.
        let mut changed: Vec<(usize, Vec<u8>)> = Vec::new();
        for edit in edits {
            let (x, y) = edit.cell();
            if x >= side || y >= side {
                return Err(WriteError::CellOutsideMap { x, y, side });
            }
            let (wanted, missing) = match *edit {
                MapEdit::Height { y, .. } => (
                    (u32::from(y) << 16) | u32::from(ids::CHUNK_SLOT),
                    WriteError::MissingHeightRow(y),
                ),
                MapEdit::Tile { .. } => (
                    u32::from(ids::CHUNK_TILE_LAYER),
                    WriteError::MissingTileLayer,
                ),
            };
            let index = self
                .doc
                .chunks
                .iter()
                .position(|c| c.id == wanted)
                .ok_or(missing)?;
            let chunk = self
                .doc
                .chunks
                .get(index)
                .ok_or(WriteError::MissingTileLayer)?;
            let payload = match changed.iter_mut().find(|(i, _)| *i == index) {
                Some((_, payload)) => payload,
                None => {
                    changed.push((index, chunk.payload.clone()));
                    let (_, payload) = changed.last_mut().ok_or(WriteError::MissingTileLayer)?;
                    payload
                }
            };
            let have = payload.len();
            match *edit {
                MapEdit::Height { x, height, .. } => {
                    let at = usize::from(x).saturating_mul(2);
                    let slot = payload.get_mut(at..at.saturating_add(2)).ok_or(
                        WriteError::HeightRowLength {
                            row: y,
                            have,
                            need: usize::from(side).saturating_mul(2),
                        },
                    )?;
                    slot.copy_from_slice(&height.to_le_bytes());
                }
                MapEdit::Tile { x, tile, .. } => {
                    let at = 3usize
                        .saturating_add(usize::from(y).saturating_mul(usize::from(side)))
                        .saturating_add(usize::from(x));
                    let cell = payload.get_mut(at).ok_or(WriteError::TileLayerLength {
                        side,
                        have,
                        need: at.saturating_add(1),
                    })?;
                    *cell = tile;
                }
            }
        }

        // The chunk edits, resolved to a file position (`None` appends), in the caller's order.
        let mut plans: Vec<(Option<usize>, &ChunkEdit)> = Vec::with_capacity(chunks.len());
        for (n, edit) in chunks.iter().enumerate() {
            let duplicate =
                chunks
                    .get(..n)
                    .unwrap_or(&[])
                    .iter()
                    .any(|earlier| match (earlier, edit) {
                        (
                            ChunkEdit::Replace {
                                id: a,
                                from_version: av,
                                ..
                            },
                            ChunkEdit::Replace {
                                id: b,
                                from_version: bv,
                                ..
                            },
                        ) => a == b && av == bv,
                        (ChunkEdit::Add { id: a, .. }, ChunkEdit::Add { id: b, .. }) => a == b,
                        _ => false,
                    });
            if duplicate {
                return Err(WriteError::DuplicateChunkEdit(edit.id()));
            }
            match *edit {
                ChunkEdit::Replace {
                    id, from_version, ..
                } => {
                    let index = self
                        .doc
                        .chunks
                        .iter()
                        .position(|c| c.id == id && c.version == from_version)
                        .ok_or(WriteError::MissingChunk {
                            id,
                            version: from_version,
                        })?;
                    if changed.iter().any(|(i, _)| *i == index) {
                        return Err(WriteError::ChunkEditConflict(id));
                    }
                    plans.push((Some(index), edit));
                }
                ChunkEdit::Add { id, .. } => {
                    if self.doc.chunks.iter().any(|c| c.id == id) {
                        return Err(WriteError::ChunkAlreadyPresent(id));
                    }
                    plans.push((None, edit));
                }
            }
        }

        let mut mutable = file.clone();
        let mut out = Vec::with_capacity(source.len());
        let header = file.header();
        out.extend_from_slice(&header.magic.to_le_bytes());
        out.extend_from_slice(&header.version.to_le_bytes());
        out.extend_from_slice(&header.x.to_le_bytes());
        out.extend_from_slice(&header.y.to_le_bytes());
        out.extend_from_slice(&header.pad.to_le_bytes());
        let mut reencoded = Vec::new();
        for (index, descriptor) in file.chunks().iter().enumerate() {
            let plan = plans
                .iter()
                .find(|(at, _)| *at == Some(index))
                .map(|(_, edit)| *edit);
            let (stored, flags, version, decompressed_size) = if let Some(plan) = plan {
                let payload = plan.payload();
                let compressed = plan.compressed();
                let source_chunk = self.doc.chunks.get(index);
                let unchanged = compressed == descriptor.is_compressed()
                    && plan.version() == descriptor.version
                    && source_chunk.is_some_and(|c| c.payload == payload);
                if unchanged {
                    let stored = file
                        .stored_payload(descriptor, source)
                        .map_err(|e| WriteError::RoundTrip(e.to_string()))?;
                    (
                        stored,
                        descriptor.flags,
                        descriptor.version,
                        descriptor.decompressed_size,
                    )
                } else {
                    let stored = encode_stored(payload, compressed)?;
                    let flags = (descriptor.flags & !COMPRESSED_FLAG)
                        | if compressed { COMPRESSED_FLAG } else { 0 };
                    reencoded.push(descriptor.id);
                    (
                        stored,
                        flags,
                        plan.version(),
                        if compressed {
                            payload_len_word(payload)?
                        } else {
                            0
                        },
                    )
                }
            } else {
                match changed.iter().find(|(i, _)| *i == index) {
                    Some((_, payload)) => {
                        let stored = mutable
                            .set_payload(index, payload)
                            .map_err(|e| WriteError::RoundTrip(e.to_string()))?;
                        reencoded.push(descriptor.id);
                        let after = mutable
                            .descriptor(index)
                            .copied()
                            .ok_or(WriteError::MissingHeader)?;
                        (stored, after.flags, after.version, after.decompressed_size)
                    }
                    None => {
                        let stored = file
                            .stored_payload(descriptor, source)
                            .map_err(|e| WriteError::RoundTrip(e.to_string()))?;
                        (
                            stored,
                            descriptor.flags,
                            descriptor.version,
                            descriptor.decompressed_size,
                        )
                    }
                }
            };
            write_descriptor(
                &mut out,
                descriptor.id,
                flags,
                stored.len(),
                version,
                decompressed_size,
            )?;
            out.extend_from_slice(&stored);
        }
        // The appended chunks, after the last chunk of the source.
        for (at, edit) in &plans {
            if at.is_some() {
                continue;
            }
            let payload = edit.payload();
            let compressed = edit.compressed();
            let stored = encode_stored(payload, compressed)?;
            let flags = if compressed { COMPRESSED_FLAG } else { 0 };
            write_descriptor(
                &mut out,
                edit.id(),
                flags,
                stored.len(),
                edit.version(),
                if compressed {
                    payload_len_word(payload)?
                } else {
                    0
                },
            )?;
            out.extend_from_slice(&stored);
            reencoded.push(edit.id());
        }

        let differing_bytes = source
            .iter()
            .zip(&out)
            .filter(|(a, b)| a != b)
            .count()
            .saturating_add(source.len().abs_diff(out.len()));
        let report = WriteReport {
            reencoded,
            differing_bytes,
        };
        self.verify(&out, edits, chunks, side)?;
        Ok((out, report))
    }

    /// Re-read a written map and check it against the source: the edited cells and chunks carry
    /// the new values, an appended chunk is at the end, and every chunk that was not edited
    /// decodes to the source's bytes.
    fn verify(
        &self,
        written: &[u8],
        edits: &[MapEdit],
        chunks: &[ChunkEdit],
        side: u16,
    ) -> Result<(), WriteError> {
        let re = MapDocument::parse(written)
            .map_err(|e| WriteError::RoundTrip(format!("the written map does not parse: {e}")))?;
        let added = chunks
            .iter()
            .filter(|e| matches!(e, ChunkEdit::Add { .. }))
            .count();
        let expected = self.doc.chunks.len().saturating_add(added);
        if re.chunks.len() != expected {
            return Err(WriteError::RoundTrip(format!(
                "the written map has {} chunks, the source {} plus {added} added",
                re.chunks.len(),
                self.doc.chunks.len()
            )));
        }
        let touched: Vec<u32> = edits.iter().flat_map(|e| e.touched_chunks()).collect();
        for (index, b) in self.doc.chunks.iter().enumerate() {
            let a = re.chunks.get(index).ok_or_else(|| {
                WriteError::RoundTrip(format!("the written map ends before chunk 0x{:08x}", b.id))
            })?;
            let replaced = chunks.iter().find(|edit| {
                matches!(
                    edit,
                    ChunkEdit::Replace { id, from_version, .. }
                        if *id == b.id && *from_version == b.version
                )
            });
            if let Some(edit) = replaced {
                if a.id != edit.id() || a.version != edit.version() || a.payload != edit.payload() {
                    return Err(WriteError::RoundTrip(format!(
                        "chunk 0x{:08x} reads v{} with {} byte(s), wrote v{} with {}",
                        a.id,
                        a.version,
                        a.payload.len(),
                        edit.version(),
                        edit.payload().len()
                    )));
                }
                continue;
            }
            if a.id != b.id || a.version != b.version {
                return Err(WriteError::RoundTrip(format!(
                    "chunk 0x{:08x} became 0x{:08x} v{}",
                    b.id, a.id, a.version
                )));
            }
            if !touched.contains(&a.id) && a.payload != b.payload {
                return Err(WriteError::RoundTrip(format!(
                    "chunk 0x{:08x} changed although no edit touched it",
                    a.id
                )));
            }
        }
        let mut at = self.doc.chunks.len();
        for edit in chunks {
            if !matches!(edit, ChunkEdit::Add { .. }) {
                continue;
            }
            let a = re.chunks.get(at).ok_or_else(|| {
                WriteError::RoundTrip(format!("the added chunk 0x{:08x} is missing", edit.id()))
            })?;
            if a.id != edit.id() || a.version != edit.version() || a.payload != edit.payload() {
                return Err(WriteError::RoundTrip(format!(
                    "the added chunk 0x{:08x} reads 0x{:08x} v{}",
                    edit.id(),
                    a.id,
                    a.version
                )));
            }
            at = at.saturating_add(1);
        }
        for edit in edits {
            let (x, y) = edit.cell();
            match *edit {
                MapEdit::Height { height, .. } => {
                    let row = re
                        .chunks
                        .iter()
                        .find(|c| c.id == (u32::from(y) << 16) | u32::from(ids::CHUNK_SLOT))
                        .ok_or(WriteError::MissingHeightRow(y))?;
                    let at = usize::from(x).saturating_mul(2);
                    let got = le_u16(&row.payload, at);
                    if got != Some(height) {
                        return Err(WriteError::RoundTrip(format!(
                            "height ({x}, {y}) reads {got:?}, wrote {height}"
                        )));
                    }
                }
                MapEdit::Tile { tile, .. } => {
                    let layer = re
                        .views
                        .tile_layer
                        .as_ref()
                        .ok_or(WriteError::MissingTileLayer)?;
                    let got = layer.tile_at(usize::from(x), usize::from(y));
                    if got != Some(tile) {
                        return Err(WriteError::RoundTrip(format!(
                            "tile ({x}, {y}) reads {got:?}, wrote {tile}"
                        )));
                    }
                    if usize::from(side) != usize::from(layer.map_size) {
                        return Err(WriteError::RoundTrip("the side changed".into()));
                    }
                }
            }
        }
        Ok(())
    }
}

/// The stored bytes of a payload: a zlib stream when `compressed`, the bytes themselves
/// otherwise.
///
/// The stream is the one the container's compressed path writes (`sf_io::chunkfile::set_payload`:
/// flate2 at its default level, the `78 9c` header); the writer's tests prove the two byte
/// sequences equal for the same payload.
fn encode_stored(payload: &[u8], compressed: bool) -> Result<Vec<u8>, WriteError> {
    if !compressed {
        return Ok(payload.to_vec());
    }
    use std::io::Write;
    let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    encoder
        .write_all(payload)
        .map_err(|e| WriteError::RoundTrip(format!("could not build a zlib stream: {e}")))?;
    encoder
        .finish()
        .map_err(|e| WriteError::RoundTrip(format!("could not finish a zlib stream: {e}")))
}

/// A decoded payload's length as a descriptor's `decompressedSize` word.
fn payload_len_word(payload: &[u8]) -> Result<u32, WriteError> {
    u32::try_from(payload.len()).map_err(|_| {
        WriteError::RoundTrip("a payload is larger than a descriptor can record".into())
    })
}

/// One v3 descriptor, at the layout `docs/FORMATS.md` §3.3 states.
///
/// `pub(crate)` so the `.sfmap` project codec ([`crate::project`]) writes the descriptor through
/// this one function instead of a second copy.
pub(crate) fn write_descriptor(
    out: &mut Vec<u8>,
    id: u32,
    flags: u16,
    data_size: usize,
    version: u16,
    decompressed_size: u32,
) -> Result<(), WriteError> {
    let data_size = u32::try_from(data_size).map_err(|_| {
        WriteError::RoundTrip("a payload is larger than a descriptor can record".into())
    })?;
    out.extend_from_slice(&id.to_le_bytes());
    out.extend_from_slice(&flags.to_le_bytes());
    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes());
    out.extend_from_slice(&decompressed_size.to_le_bytes());
    Ok(())
}

/// The width of the descriptor this module writes (maps are v3 only).
const _: () = assert!(V3_DESCRIPTOR_LEN == 16 && HEADER_LEN == 20);

/// The flags bit the container uses for a zlib payload, re-exported for callers that build a
/// document by hand.
pub const COMPRESSED_FLAG: u16 = FLAG_COMPRESSED;

/// Whether a chunk of the document is stored compressed (its flags bit 0).
pub fn is_compressed(chunk: &MapChunk) -> bool {
    chunk.flags & COMPRESSED_FLAG != 0
}
