// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-02a — the ChunkFile container (v2 and v3). Owned by the WP-02a work package.
//!
//! The spec this module implements is `docs/FORMATS.md` §1 and §3 (`verified` in §1/§3.2,
//! seeded from the parent knowledge base's `10_FILE_FORMATS.md` §1 and corrected by the
//! `sfreslo` ingestion where the two disagree). Nothing here was translated from any
//! reconstruction: every layout below is quoted from that document and from the corpus
//! bytes the tests measure.
//!
//! # Shape
//!
//! ```text
//! +0x00 u32 magic = 0xDD72DD12      (disk bytes 12 DD 72 DD)
//! +0x04 u32 version ∈ {2, 3}        (selects the descriptor width)
//! +0x08 u32 X                        ┐ informational: stored verbatim,
//! +0x0C u32 Y                        ┘ never interpreted (E-1 is open)
//! +0x10 u32 0                        (pad)
//! +0x14 descriptors, each followed by its payload, to EOF
//! ```
//!
//! v2 descriptor (12 B, `GameData.cff` and the `.bin` family):
//! `{u16 id, u16 subtype, u16 flags, u32 dataSize@6, u16 chunkVersion@0xA}`.
//!
//! v3 descriptor (16 B, saves and maps): `{u32 id (low 16 = id, high 16 = slot),
//! u16 flags@4, u32 dataSize@6, u16 chunkVersion@0xA, u32 decompressedSize@0xC}`.
//! A v3 descriptor carries **no** subtype field, so a v3 chunk always reports `subtype 0`
//! — which is also how `docs/FORMATS.md` §12 describes the `.set` payload chunk
//! (`{id 2, subtype 0, version 1}` in a v3 container).
//!
//! `flags` bit 0 set means the payload is a zlib stream whose inflated length is
//! `decompressedSize`. A v2 descriptor has no `decompressedSize` word, so a flagged v2
//! chunk inflates against the module's allocation bound instead of a declared size.
//!
//! # Error mapping
//!
//! The original loader reported bad magic as error **8** and bad version as error **9**
//! (both historical integer codes, `docs/FORMATS.md` §3.1). This crate has one error type
//! and no numeric code plane, so both map to `sf_core::error::ErrorKind::Parse` and the
//! original number is kept in the message text, where a caller that ever needs it can
//! recover it. A truncated descriptor, a truncated payload and a corrupt or mis-sized zlib
//! stream are `Parse` as well; a size that would drive an absurd allocation is `Limit`.
//!
//! # Preservation
//!
//! The container is deliberately parsed to EOF (`docs/FORMATS.md` §3.1): there is no
//! trailing region, and a file whose bytes remain after the last payload is malformed
//! rather than something to guess at. A corpus walk over 346 containers
//! (`data`, `save`, and both map trees) found 0 files with a trailing remainder.

use std::fmt;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use flate2::read::ZlibDecoder;
use flate2::write::ZlibEncoder;
use flate2::Compression;

use sf_core::error::{Error, ErrorKind, R};

use crate::bytes::Cursor;

/// Container magic; the bytes on disk are `12 DD 72 DD`.
pub const MAGIC: u32 = 0xDD72DD12;
/// Length of the fixed file header; the first descriptor starts at this offset.
pub const HEADER_LEN: usize = 20;
/// Descriptor width for a version-2 container.
pub const V2_DESCRIPTOR_LEN: usize = 12;
/// Descriptor width for a version-3 container.
pub const V3_DESCRIPTOR_LEN: usize = 16;
/// Descriptor width for a version-4 container: the version-3 shape, measured on the three FiD DLC
/// maps - 25 chunks each close to the exact end of the file and all 25 zlib payloads inflate to the
/// declared length, so the descriptor carries `id, flags, stored size, tag, data size`
/// (`docs/spec/SF2-MAP.md`, SF2-MAP-CONTAINER). What v4 adds is in the header and the payloads, not
/// in the descriptor.
pub const V4_DESCRIPTOR_LEN: usize = 16;
/// A `chunkVersion` of `0xFFFF` matches any version in a lookup.
pub const WILDCARD_VERSION: u16 = 0xFFFF;
/// `flags` bit 0: the stored payload is a zlib stream.
pub const FLAG_COMPRESSED: u16 = 0x0001;
/// `flags` bit 2: a version-4 chunk whose inflated bytes carry the per-file transform. Set together
/// with [`FLAG_COMPRESSED`] on every chunk of the three FiD DLC maps (`docs/spec/SF2-MAP.md`,
/// SF2-MAP-CONTAINER-V4); a version-3 chunk never sets it.
pub const FLAG_V4: u16 = 0x0004;
/// The constant the version-4 header word and the payload key are folded with.
pub const V4_KEY_SALT: u32 = 0xC0DE_4D1C;

/// The key a version-4 container's payloads are transformed with, from the header's `+0x10` word:
/// `rol32(word - V4_KEY_SALT, 4) ^ V4_KEY_SALT` (`0x00525B20` of the FiD editor, version > 3 only).
/// The writer stores the inverse, `ror32(key ^ V4_KEY_SALT, 4) + V4_KEY_SALT` (`0x00525660`).
#[must_use]
pub fn v4_key(header_word: u32) -> u32 {
    header_word.wrapping_sub(V4_KEY_SALT).rotate_left(4) ^ V4_KEY_SALT
}

/// The version-4 byte transform, forward (cipher to record) when `decode`, else back.
///
/// `size` is the chunk's declared decompressed size: its low byte is the byte added to every
/// ciphertext byte, `0xAA` when that byte is zero; the key's low three bits give the rotation,
/// 5 when they are zero. `0x004FF210` of the FiD editor is the decoder; the inverse is the
/// encoder the writer must have used.
fn v4_transform(bytes: &mut [u8], size: u32, key: u32, decode: bool) {
    let mut step = (size & 0xFF) as u8;
    if step == 0 {
        step = 0xAA;
    }
    let mut rotation = key & 7;
    if rotation == 0 {
        rotation = 5;
    }
    for byte in bytes {
        if decode {
            let shifted = byte.wrapping_sub(step).rotate_right(rotation);
            *byte = shifted ^ step;
        } else {
            let shifted = (*byte ^ step).rotate_left(rotation);
            *byte = shifted.wrapping_add(step);
        }
    }
}
/// How far into a payload the nested-container probe looks.
pub const NESTED_PROBE_LEN: usize = 4096;

/// Sanity bound on one inflated chunk. It exists so a corrupt `decompressedSize` cannot
/// drive the allocation; the largest payload in the measured corpus is far below it.
const MAX_INFLATED_BYTES: u64 = 256 * 1024 * 1024;

// ---------------------------------------------------------------------------
// header
// ---------------------------------------------------------------------------

/// The 20-byte file header. `X` and `Y` are stored verbatim and never interpreted —
/// their semantics are an open question (`docs/FORMATS.md` §3.1, E-1: the two parent
/// writer documents disagree, and both readings are recorded there).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkHeader {
    /// The magic as read; always `MAGIC`, since the parser gates on it.
    pub magic: u32,
    /// Container version, 2, 3 or 4.
    pub version: u32,
    /// First header word after the version. Informational.
    pub x: u32,
    /// Second header word after the version. Informational.
    pub y: u32,
    /// Fourth header word. 0 in every v2 and v3 sample; the three v4 DLC maps carry a nonzero word
    /// (0xECEC20AF, 0xACEC20B1, 0x6CEC20B0), the header's one measured v4 change.
    pub pad: u32,
}

impl ChunkHeader {
    /// Descriptor width for this version, or `None` for a version we do not implement.
    pub fn descriptor_len(self) -> Option<usize> {
        match self.version {
            2 => Some(V2_DESCRIPTOR_LEN),
            3 => Some(V3_DESCRIPTOR_LEN),
            4 => Some(V4_DESCRIPTOR_LEN),
            _ => None,
        }
    }
}

// ---------------------------------------------------------------------------
// descriptor
// ---------------------------------------------------------------------------

/// One chunk descriptor plus where its payload begins in the file it was parsed from.
///
/// The container is a *view* over the file: the payload bytes stay in the caller's buffer
/// and are reached through [`ChunkFile::payload`]. That keeps a 102 MB database readable
/// without copying it, and it is why the payload offset is carried here rather than the
/// payload itself.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChunkDescriptor {
    /// v2: the 16-bit chunk id. v3: the full 32-bit word, low half the chunk id and high
    /// half the slot (`(slot << 16) | id`, e.g. a map's slot chunks and a save's
    /// `0x{slot}0024` nested-database lanes).
    pub id: u32,
    /// v2 field. Always 0 in a v3 container, which has no such word on disk.
    pub subtype: u16,
    /// Chunk flags; bit 0 means the payload is zlib-compressed.
    pub flags: u16,
    /// Stored payload length in bytes.
    pub data_size: u32,
    /// Chunk format version. `0xFFFF` is the lookup wildcard.
    pub version: u16,
    /// Inflated length for a compressed v3 chunk; 0 when the word is absent (v2) or the
    /// chunk is stored raw.
    pub decompressed_size: u32,
    /// Offset of the payload in the parsed file. Set by the parser, never by hand.
    offset: usize,
}

impl ChunkDescriptor {
    /// Where this chunk's payload starts in the file it was parsed from.
    pub fn payload_offset(&self) -> usize {
        self.offset
    }

    /// Whether the stored payload is a zlib stream (`flags` bit 0).
    pub fn is_compressed(&self) -> bool {
        self.flags & FLAG_COMPRESSED != 0
    }

    /// High half of a v3 id word: the chunk's slot. Always 0 in a v2 container.
    pub fn slot(&self) -> u16 {
        (self.id >> 16) as u16
    }

    /// Low half of the id word: the chunk id proper.
    pub fn base_id(&self) -> u16 {
        (self.id & 0xFFFF) as u16
    }
}

// ---------------------------------------------------------------------------
// container
// ---------------------------------------------------------------------------

/// A parsed ChunkFile: the header and its descriptors in file order.
#[derive(Clone, Debug)]
pub struct ChunkFile {
    header: ChunkHeader,
    descriptors: Vec<ChunkDescriptor>,
}

impl ChunkFile {
    /// Parse a container. Bad magic and bad version are the engine's errors 8 and 9,
    /// reported here as `Parse` with the code kept in the message (see the module docs).
    pub fn parse(bytes: &[u8]) -> R<Self> {
        if bytes.len() < HEADER_LEN {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "chunkfile is {} bytes, a header is {HEADER_LEN}",
                bytes.len()
            )));
        }
        let mut cursor = Cursor::new(bytes);
        let magic = cursor.u32()?;
        if magic != MAGIC {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "chunkfile magic 0x{magic:08x} is not 0x{MAGIC:08x} \
                 (the engine's error 8: bad magic)"
            )));
        }
        let version = cursor.u32()?;
        let x = cursor.u32()?;
        let y = cursor.u32()?;
        let pad = cursor.u32()?;
        let header = ChunkHeader {
            magic,
            version,
            x,
            y,
            pad,
        };
        let Some(width) = header.descriptor_len() else {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "chunkfile version {version} is not 2, 3 or 4 (the engine's error 9: bad version)"
            )));
        };

        let mut descriptors = Vec::new();
        while !cursor.at_end() {
            let descriptor = read_descriptor(&mut cursor, width)?;
            let payload_at = cursor.position();
            let size = usize::try_from(descriptor.data_size).map_err(|_| {
                Error::new(ErrorKind::Limit)
                    .context("descriptor data size does not fit this address space")
            })?;
            cursor.skip(size).map_err(|e| {
                e.context(format!(
                    "chunk 0x{:08x} (version {}) declares {} payload bytes",
                    descriptor.id, descriptor.version, descriptor.data_size
                ))
            })?;
            descriptors.push(ChunkDescriptor {
                offset: payload_at,
                ..descriptor
            });
        }

        Ok(Self {
            header,
            descriptors,
        })
    }

    /// The file header.
    pub fn header(&self) -> ChunkHeader {
        self.header
    }

    /// Descriptors in file order.
    pub fn chunks(&self) -> &[ChunkDescriptor] {
        &self.descriptors
    }

    /// Number of chunks.
    pub fn len(&self) -> usize {
        self.descriptors.len()
    }

    /// Whether the container has no chunks (a header-only file parses to this).
    pub fn is_empty(&self) -> bool {
        self.descriptors.is_empty()
    }

    /// First chunk matching `(id, subtype, chunkVersion)` in file order. A lookup version
    /// of [`WILDCARD_VERSION`] matches any chunk version; anything else must match exactly.
    ///
    /// The id is matched whole: a v3 slot chunk `(slot << 16) | id` is found with its full
    /// 32-bit word, or with [`ChunkFile::slot_chunk`] when the caller has the halves.
    pub fn chunk(&self, id: u32, subtype: u16, version: u16) -> Option<&ChunkDescriptor> {
        self.descriptors.iter().find(|d| {
            d.id == id
                && d.subtype == subtype
                && (version == WILDCARD_VERSION || d.version == version)
        })
    }

    /// First chunk whose id word is exactly `(slot << 16) | base_id`. This is the
    /// map/save-lane lookup form (`docs/FORMATS.md` §5: `0x{slot}0024` nested databases).
    pub fn slot_chunk(&self, base_id: u16, slot: u16, version: u16) -> Option<&ChunkDescriptor> {
        let id = (u32::from(slot) << 16) | u32::from(base_id);
        self.chunk(id, 0, version)
    }

    /// Descriptor by file position, if any.
    pub fn descriptor(&self, index: usize) -> Option<&ChunkDescriptor> {
        self.descriptors.get(index)
    }

    /// The payload bytes exactly as they are stored on disk — still zlib when the chunk is
    /// flagged. This is what [`ChunkFile::write`] takes back.
    pub fn stored_payload(&self, descriptor: &ChunkDescriptor, file: &[u8]) -> R<Vec<u8>> {
        let start = descriptor.offset;
        let end = start
            .checked_add(usize::try_from(descriptor.data_size).unwrap_or(usize::MAX))
            .ok_or_else(|| {
                Error::new(ErrorKind::Parse).context(format!(
                    "chunk 0x{:08x} payload offset overflowed",
                    descriptor.id
                ))
            })?;
        let slice = file.get(start..end).ok_or_else(|| {
            Error::new(ErrorKind::Parse).context(format!(
                "chunk 0x{:08x} payload [0x{start:x}..0x{end:x}) is outside the {} bytes offered",
                descriptor.id,
                file.len()
            ))
        })?;
        Ok(slice.to_vec())
    }

    /// The chunk's payload, inflated when `flags` bit 0 is set and raw otherwise.
    ///
    /// `file` must be the same bytes this container was parsed from; a descriptor carries
    /// an offset, so a foreign buffer yields a `Parse` error naming the out-of-range span
    /// rather than wrong data.
    pub fn payload(&self, descriptor: &ChunkDescriptor, file: &[u8]) -> R<Vec<u8>> {
        let stored = self.stored_payload(descriptor, file)?;
        if descriptor.is_compressed() {
            let mut payload = inflate(&stored, descriptor.decompressed_size).map_err(|e| {
                e.context(format!(
                    "chunk 0x{:08x} (version {}) payload",
                    descriptor.id, descriptor.version
                ))
            })?;
            // Version 4 with both marks: the inflated bytes are the file's byte-wise transform
            // (`docs/spec/SF2-MAP.md`, SF2-MAP-CONTAINER-V4), keyed by the header's `+0x10` word.
            if self.header.version == 4 && descriptor.flags & FLAG_V4 != 0 {
                v4_transform(
                    &mut payload,
                    descriptor.decompressed_size,
                    v4_key(self.header.pad),
                    true,
                );
            }
            Ok(payload)
        } else {
            Ok(stored)
        }
    }

    /// [`ChunkFile::payload`] by file position.
    pub fn payload_at(&self, index: usize, file: &[u8]) -> R<Vec<u8>> {
        let descriptor = self.descriptors.get(index).ok_or_else(|| {
            Error::new(ErrorKind::Parse)
                .context(format!("no chunk at index {index} ({} chunks)", self.len()))
        })?;
        self.payload(descriptor, file)
    }

    /// Replace one chunk's payload with the **decoded** bytes `data`, recompressing when
    /// the chunk is flagged and updating both size words. Returns the stored bytes to hand
    /// back to [`ChunkFile::write`].
    ///
    /// This is the edit path for the save and map writers (`docs/FORMATS.md` §5.3): a
    /// chunk nobody touched is not passed through here at all, so its original zlib
    /// stream survives byte for byte and only the edited chunk is recompressed.
    pub fn set_payload(&mut self, index: usize, data: &[u8]) -> R<Vec<u8>> {
        let decoded_len = u32::try_from(data.len()).map_err(|_| {
            Error::new(ErrorKind::Limit).context("payload is larger than a chunk can record")
        })?;
        let version = self.header.version;
        let key = v4_key(self.header.pad);
        let chunk_count = self.len();
        let descriptor = self.descriptors.get_mut(index).ok_or_else(|| {
            Error::new(ErrorKind::Parse)
                .context(format!("no chunk at index {index} ({chunk_count} chunks)"))
        })?;
        if descriptor.is_compressed() {
            // A version-4 payload is stored encoded, so the write path applies the inverse first
            // (`0x00525660` of the FiD editor sets the flags and the header word that key it).
            let mut encoded;
            let data = if version == 4 && descriptor.flags & FLAG_V4 != 0 {
                encoded = data.to_vec();
                v4_transform(&mut encoded, decoded_len, key, false);
                encoded.as_slice()
            } else {
                data
            };
            let stored = compress(data)?;
            let stored_len = u32::try_from(stored.len()).map_err(|_| {
                Error::new(ErrorKind::Limit)
                    .context("compressed chunk is larger than a descriptor can record")
            })?;
            descriptor.decompressed_size = decoded_len;
            descriptor.data_size = stored_len;
            Ok(stored)
        } else {
            descriptor.data_size = decoded_len;
            Ok(data.to_vec())
        }
    }

    /// Append a new, uncompressed chunk after the existing ones and return its index. Its
    /// payload is supplied to [`ChunkFile::write`] at the same index (the list of stored payloads
    /// must be as long as the descriptors). The id is the full word a v3 container records
    /// (`slot << 16 | id`); a v2 container keeps only the low half.
    pub fn append(&mut self, id: u32, version: u16) -> R<usize> {
        let index = self.descriptors.len();
        self.descriptors.push(ChunkDescriptor {
            id,
            subtype: 0,
            flags: 0,
            data_size: 0,
            version,
            decompressed_size: 0,
            offset: 0,
        });
        Ok(index)
    }

    /// Re-encode the container. `stored_payloads[i]` is the exact on-disk payload for
    /// descriptor `i` — compressed when that chunk is flagged — and it is copied verbatim,
    /// so `parse → write(stored_payload(...))` reproduces the input file byte for byte,
    /// original zlib streams included.
    ///
    /// The emitted `dataSize` always matches the payload it precedes, so a caller that
    /// passes a short or long list can still never produce a malformed file: the shorter
    /// of the two lengths governs.
    pub fn write(&self, stored_payloads: &[Vec<u8>]) -> Vec<u8> {
        let width = self.header.descriptor_len().unwrap_or(V3_DESCRIPTOR_LEN);
        let reserved = HEADER_LEN.saturating_add(self.len().saturating_mul(width));
        let mut out = Vec::with_capacity(reserved);
        out.extend_from_slice(&MAGIC.to_le_bytes());
        out.extend_from_slice(&self.header.version.to_le_bytes());
        out.extend_from_slice(&self.header.x.to_le_bytes());
        out.extend_from_slice(&self.header.y.to_le_bytes());
        out.extend_from_slice(&self.header.pad.to_le_bytes());
        for (descriptor, payload) in self.descriptors.iter().zip(stored_payloads) {
            let data_size = u32::try_from(payload.len()).unwrap_or(u32::MAX);
            let descriptor = ChunkDescriptor {
                data_size,
                ..*descriptor
            };
            write_descriptor(&mut out, &descriptor, width);
            out.extend_from_slice(payload);
        }
        out
    }
}

/// Write one descriptor at the width the container's version calls for.
fn write_descriptor(out: &mut Vec<u8>, descriptor: &ChunkDescriptor, width: usize) {
    if width == V2_DESCRIPTOR_LEN {
        out.extend_from_slice(&descriptor.base_id().to_le_bytes());
        out.extend_from_slice(&descriptor.subtype.to_le_bytes());
    } else {
        out.extend_from_slice(&descriptor.id.to_le_bytes());
    }
    out.extend_from_slice(&descriptor.flags.to_le_bytes());
    out.extend_from_slice(&descriptor.data_size.to_le_bytes());
    out.extend_from_slice(&descriptor.version.to_le_bytes());
    if width != V2_DESCRIPTOR_LEN {
        out.extend_from_slice(&descriptor.decompressed_size.to_le_bytes());
    }
}

/// Read one descriptor of the given width and advance past it. The sequential field order
/// is exactly the packed layout documented in `docs/FORMATS.md` §3.2/§3.3, so reading the
/// words in order lands `dataSize` at `+6` and `chunkVersion` at `+0xA` as specified.
fn read_descriptor(cursor: &mut Cursor<'_>, width: usize) -> R<ChunkDescriptor> {
    let raw_id = cursor.u32()?;
    let raw_flags = cursor.u16()?;
    let data_size = cursor.u32()?;
    let version = cursor.u16()?;
    // v4 measures as the v3 descriptor: only v2 lacks the trailing `data_size` word.
    let (id, subtype, decompressed_size) = if width == V2_DESCRIPTOR_LEN {
        (raw_id & 0xFFFF, (raw_id >> 16) as u16, 0u32)
    } else {
        (raw_id, 0u16, cursor.u32()?)
    };
    Ok(ChunkDescriptor {
        id,
        subtype,
        flags: raw_flags,
        data_size,
        version,
        decompressed_size,
        offset: 0,
    })
}

// ---------------------------------------------------------------------------
// zlib
// ---------------------------------------------------------------------------

/// A reader that stops at a byte budget and says so, so a corrupt size can neither run
/// away with the allocation nor be mistaken for a short read.
struct CappedReader<R> {
    inner: R,
    left: u64,
    exhausted: bool,
}

impl<R: Read> CappedReader<R> {
    fn new(inner: R, budget: u64) -> Self {
        Self {
            inner,
            left: budget,
            exhausted: false,
        }
    }
}

impl<R: Read> Read for CappedReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == 0 {
            self.exhausted = true;
            return Ok(0);
        }
        let wanted = u64::try_from(buf.len()).unwrap_or(u64::MAX);
        let take = usize::try_from(self.left.min(wanted)).unwrap_or(0);
        let read = self.inner.read(buf.get_mut(..take).unwrap_or(&mut []))?;
        self.left = self.left.saturating_sub(read as u64);
        Ok(read)
    }
}

fn io_error(what: &str, source: io::Error) -> Error {
    Error::new(ErrorKind::Parse).context(format!("{what}: {source}"))
}

/// Inflate a zlib payload. `expected` is the descriptor's `decompressedSize`, or 0 when
/// the container has no such word (v2); then only the bound applies.
fn inflate(bytes: &[u8], expected: u32) -> R<Vec<u8>> {
    let budget = if expected != 0 {
        let declared = u64::from(expected);
        if declared > MAX_INFLATED_BYTES {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "declares {declared} inflated bytes, above the {MAX_INFLATED_BYTES}-byte bound"
            )));
        }
        declared
    } else {
        MAX_INFLATED_BYTES
    };
    // One byte over budget: that byte is what tells "exactly this long" from "longer".
    let mut capped = CappedReader::new(ZlibDecoder::new(bytes), budget.saturating_add(1));
    let mut out = Vec::new();
    capped
        .read_to_end(&mut out)
        .map_err(|e| io_error("zlib stream did not inflate", e))?;
    if expected != 0 {
        if out.len() as u64 != u64::from(expected) {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "zlib stream inflated to {} bytes, the descriptor declares {expected}",
                out.len()
            )));
        }
    } else if capped.exhausted {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "zlib stream exceeds the {MAX_INFLATED_BYTES}-byte bound and declares no size"
        )));
    }
    Ok(out)
}

/// Build a zlib stream the engine will accept (default level, `78 9c` header).
fn compress(data: &[u8]) -> R<Vec<u8>> {
    let mut encoder = ZlibEncoder::new(Vec::new(), Compression::default());
    encoder
        .write_all(data)
        .map_err(|e| io_error("could not build a zlib stream", e))?;
    encoder
        .finish()
        .map_err(|e| io_error("could not finish a zlib stream", e))
}

// ---------------------------------------------------------------------------
// nested containers (probe only — see the open item in the module docs of the tests)
// ---------------------------------------------------------------------------

/// Look for a nested ChunkFile inside the first [`NESTED_PROBE_LEN`] bytes of a payload,
/// returning where its magic starts.
///
/// **A probe, not a parser.** A map save's nested database chunks are a whole ChunkFile
/// placed after a UTF-16 name inside the parent payload (`docs/FORMATS.md` §5), and the
/// save work package owns that decode. False positives are possible in principle — the
/// magic can occur in payload data — so a caller must confirm a candidate by round-trip
/// parsing it as a container, and the probe is deliberately bounded so a payload with no
/// nested container near the start costs nothing. The version word after the magic must be
/// 2 or 3, which filters most accidental hits.
pub fn nested_container_offset(payload: &[u8]) -> Option<usize> {
    let limit = payload.len().min(NESTED_PROBE_LEN);
    let window = payload.get(..limit)?;
    let magic = MAGIC.to_le_bytes();
    window
        .windows(magic.len())
        .enumerate()
        .find(|(at, word)| {
            *word == magic.as_slice()
                && matches!(read_u32_at(payload, at + magic.len()), Some(2 | 3))
        })
        .map(|(at, _)| at)
}

/// `u32` at an absolute offset, `None` when it would run off the end.
fn read_u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    let word = bytes.get(at..at.checked_add(4)?)?;
    let mut raw = [0u8; 4];
    for (dst, src) in raw.iter_mut().zip(word) {
        *dst = *src;
    }
    Some(u32::from_le_bytes(raw))
}

// ---------------------------------------------------------------------------
// census
// ---------------------------------------------------------------------------

/// What one container walk found. For `sfkit verify containers`: the structural read plus
/// every flagged chunk inflated, so a stream that does not inflate is a named failure
/// rather than a silent one.
#[derive(Clone, Debug)]
pub struct ChunkCensus {
    /// The file that was walked.
    pub path: PathBuf,
    /// File size in bytes.
    pub file_bytes: u64,
    /// Header version, or 0 when the file did not parse.
    pub version: u32,
    /// Header `X` and `Y`, verbatim and uninterpreted.
    pub header_x: u32,
    /// Header `Y`, verbatim and uninterpreted.
    pub header_y: u32,
    /// Chunk count, 0 when the file did not parse.
    pub chunks: usize,
    /// Distinct chunk ids, ascending.
    pub ids: Vec<u32>,
    /// Distinct chunk versions, ascending.
    pub versions: Vec<u16>,
    /// How many chunks carry `flags` bit 0.
    pub zlib_chunks: usize,
    /// Sum of the stored payload lengths.
    pub stored_payload_bytes: u64,
    /// Sum of the inflated lengths of the flagged chunks.
    pub inflated_bytes: u64,
    /// `None` when the file parsed and every flagged chunk inflated to its declared size.
    pub failure: Option<String>,
}

impl ChunkCensus {
    /// Whether the walk found nothing wrong.
    pub fn is_ok(&self) -> bool {
        self.failure.is_none()
    }
}

impl fmt::Display for ChunkCensus {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let status = if self.is_ok() { "ok  " } else { "FAIL" };
        write!(
            f,
            "{status} {} v{} {} chunks, {} zlib, {} stored B, {} inflated B, {} B file",
            self.path.display(),
            self.version,
            self.chunks,
            self.zlib_chunks,
            self.stored_payload_bytes,
            self.inflated_bytes,
            self.file_bytes
        )?;
        if let Some(failure) = &self.failure {
            write!(f, " — {failure}")?;
        }
        Ok(())
    }
}

/// Walk one container: parse it, then inflate every flagged chunk. A parse failure or a
/// stream that fails to inflate to its declared size is recorded in
/// [`ChunkCensus::failure`] instead of aborting the walk, so a caller censusing a whole
/// directory can still report the zero-failure count.
pub fn census(path: &Path) -> R<ChunkCensus> {
    let bytes = std::fs::read(path)
        .map_err(|e| Error::new(ErrorKind::Io).context(format!("read {}: {e}", path.display())))?;
    let file_bytes = bytes.len() as u64;
    let mut report = ChunkCensus {
        path: path.to_path_buf(),
        file_bytes,
        version: 0,
        header_x: 0,
        header_y: 0,
        chunks: 0,
        ids: Vec::new(),
        versions: Vec::new(),
        zlib_chunks: 0,
        stored_payload_bytes: 0,
        inflated_bytes: 0,
        failure: None,
    };

    let container = match ChunkFile::parse(&bytes) {
        Ok(container) => container,
        Err(e) => {
            report.failure = Some(format!("parse: {e}"));
            return Ok(report);
        }
    };

    let header = container.header();
    report.version = header.version;
    report.header_x = header.x;
    report.header_y = header.y;
    report.chunks = container.len();
    for descriptor in container.chunks() {
        report.stored_payload_bytes = report
            .stored_payload_bytes
            .saturating_add(u64::from(descriptor.data_size));
        if descriptor.is_compressed() {
            report.zlib_chunks = report.zlib_chunks.saturating_add(1);
        }
        match container.payload(descriptor, &bytes) {
            Ok(payload) => {
                report.inflated_bytes = report.inflated_bytes.saturating_add(payload.len() as u64);
            }
            Err(e) => {
                report.failure = Some(format!("chunk 0x{:08x}: {e}", descriptor.id));
                return Ok(report);
            }
        }
    }
    report.ids = container.chunks().iter().map(|d| d.id).collect();
    report.ids.sort_unstable();
    report.ids.dedup();
    report.versions = container.chunks().iter().map(|d| d.version).collect();
    report.versions.sort_unstable();
    report.versions.dedup();
    Ok(report)
}
