// SPDX-License-Identifier: GPL-3.0-or-later
//! The peer-oracle parity runner — T17.7 (`docs/PLAN.md` §7 WP-17).
//!
//! *"our readers vs the rewrite's CLIs (`sfvfs`, `sfchunk`, `sfconv`) and the official tools on
//! the same corpus, JSON byte-compare, build hashes recorded, skip when absent — a break is a
//! defect on either side, diagnosed, never papered over."*
//!
//! The peer is the `sfreslo` rewrite under `..\rewrite\` (`docs/archive/REWRITE_INGESTION.md`, archived, local only): a live,
//! read-only, evidence-governed second implementation whose format work is the strongest
//! evidence in the tree. This module does **not** translate it and never writes under it; it
//! runs the peer's own CLIs as an oracle and compares their reported fields with ours.
//!
//! # Why not a byte-compare of the JSON
//!
//! The plan says "JSON byte-compare"; the peer's schema is **not ours**, so a byte-compare
//! compares *syntax*, not *measurement*. What the plan means, and what this file does, is an
//! explicit, documented **field mapping**: each peer field is paired with the field of ours it
//! measures, and the two values are compared one by one. A disagreement is reported with both
//! values, the file and the field — never normalised away, never silently skipped.
//!
//! ## The mapping (peer field → our field)
//!
//! `sfchunk walk <file> --json` against [`OurChunkFile`]:
//!
//! | peer | ours |
//! |---|---|
//! | `magic` (`"0xdd72dd12"`) | the container magic, formatted the same way |
//! | `version` | the container version (2 or 3) |
//! | `x`, `y`, `pad` | the header words (stored verbatim, uninterpreted) |
//! | `chunkCount` | the descriptor count |
//! | `chunks[i].index` | the descriptor's file position |
//! | `chunks[i].packedId` | the 32-bit id word: v3 as stored, v2 rebuilt as `subtype<<16 \| id` |
//! | `chunks[i].id` | the low 16 bits of that word |
//! | `chunks[i].subtype` | the high 16 bits of that word |
//! | `chunks[i].flags` | the raw flags word |
//! | `chunks[i].compressed` | flags bit 0 |
//! | `chunks[i].dataSize` | stored payload length |
//! | `chunks[i].version` | the chunk format version |
//! | `chunks[i].decompressedSize` | the inflated length word (0 in a v2 container, which has none) |
//!
//! `sfchunk roundtrip <file>` against the same container: `roundtrip ok: <bytes> bytes, <n> chunks`
//! — its two numbers are compared with our file size and descriptor count.
//!
//! `sfvfs ls <pak> --json` against [`OurPakList`]: `entry_count`, and per entry `index`, `name`
//! (our `dir\name`), `file_name`, `directory`, `size`, `stored_name_hash`, `hash_matches`,
//! `compression` (`"raw"` unless the payload looks like a zlib stream).
//!
//! `sfvfs mount-info <pak> --json` against [`OurPakInfo`]: `layout`, `version`, `entry_count`,
//! `raw_entry_count`, `root_index` (our stored lookup seed), `data_start` (our data-area base),
//! `declared_size` (our total-size field), `kind` (our mount-gate kind selector),
//! `zlib_entry_count`, and `checksum.verified` / `checksum.stored` (our mount-gate CRC).
//!
//! `sfvfs vfs mounts pak=… --query … --json` against [`OurMountLeg`]: `mounts[].ordinal`,
//! `mounts[].entry_count`, `visible_entries`, and per query `path`, `found`, `owner.ordinal`,
//! `size`, `shadowed_ordinals` — the mount-winner rule ("the last mount that holds a path wins").
//!
//! `sfconv mesh info <file> --json` against [`OurMesh`]: `submesh_count`, `vertex_count`,
//! `triangle_count`, `bounds.minimum[0..2]` / `bounds.maximum[0..2]`, and per submesh `index`,
//! `vertex_count`, `triangle_count`, `material_block_bytes` and `material_name` (our decoded
//! name at byte 18 of the block — the heuristic first-printable-run read is deliberately not
//! compared, because it starts one byte early on the `1.0f` at `+0x10`; a name absent on both
//! sides is an agreement). This leg exists because geometry is the one format
//! family whose **only** independent witness so far is the official FBX converter, and that tool
//! has **no witness for skinning geometry** (`docs/PARITY.md` §6.2, Wave Q): `sfconv` reads the
//! same `.msb` bytes we do, including `skinning\`, so raw vertex and triangle counts are
//! comparable here (the converter's quantise-and-dedupe caveat does not apply to this leg).
//!
//! # What a green run means — and does not
//!
//! Green means: **the two implementations agree, field by field, on the sampled files, with the
//! peer revision pinned by path + size + SHA-256 and the sample size stated in the report.** It
//! does **not** prove format fidelity, and it is not evidence that either side is right: two
//! implementations can share a mistake. A disagreement is a **defect on either side**
//! (`docs/PARITY.md` B.9): the report states both values and the file, and the command fails.
//!
//! # Bounds
//!
//! The sample is deterministic — containers and PAKs by walk, sort by path, take the first N
//! (20 ChunkFiles + 10 PAKs by default); meshes by walk, sort by path, then an **even stride**
//! across the whole list (120 by default), because the lexicographic head of the mesh corpus is
//! a few directories and would never reach `skinning\`. The peer search is bounded by
//! construction: the well-known CMake layouts under each build directory are probed first
//! (cheap), and only if that finds nothing does a depth- and directory-capped walk run. Every
//! sampled file's size is stated in the report, and a file above [`MAX_SAMPLE_BYTES`] is skipped
//! with its reason rather than read.

use crate::commands::{self, Context};
use crate::digest::sha256_hex;
use serde_json::{json, Value};
use sf_core::error::{Error, ErrorKind, R};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::UNIX_EPOCH;

/// ChunkFile sample size when the caller does not choose one.
pub const DEFAULT_CHUNK_FILES: usize = 20;
/// PAK sample size when the caller does not choose one.
pub const DEFAULT_PAKS: usize = 10;
/// Mesh sample size when the caller does not choose one (about 12 ms per peer process).
pub const DEFAULT_MESHES: usize = 120;
/// How many of the sampled PAKs the mount-winner leg mounts (bounded I/O).
pub const DEFAULT_MOUNT_PAKS: usize = 3;
/// How many virtual paths the mount-winner leg resolves.
pub const DEFAULT_MOUNT_QUERIES: usize = 4;
/// A ceiling on either sample, so a caller cannot turn the gate into a soak.
pub const MAX_SAMPLE: usize = 200;
/// The largest sampled file this runner will read into memory.
pub const MAX_SAMPLE_BYTES: u64 = 1 << 30;
/// How many bytes of a peer CLI's stdout will be accepted before it is refused as malformed.
const MAX_PEER_STDOUT_BYTES: usize = 256 * 1024 * 1024;
/// Directory cap for the fallback peer search (the layout probe covers the real tree).
const PEER_SEARCH_MAX_DIRS: usize = 8_000;
/// Depth cap for the fallback peer search.
const PEER_SEARCH_MAX_DEPTH: usize = 6;
/// The peer tools this runner drives.
const TOOLS: [&str; 3] = ["sfchunk", "sfvfs", "sfconv"];

// ---------------------------------------------------------------------------
// the comparison record
// ---------------------------------------------------------------------------

/// One field that did not agree, with both values and the file it was about.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub file: String,
    pub field: String,
    pub ours: String,
    pub peer: String,
}

impl Finding {
    fn new(
        file: &str,
        field: impl Into<String>,
        ours: impl Into<String>,
        peer: impl Into<String>,
    ) -> Self {
        Self {
            file: file.to_string(),
            field: field.into(),
            ours: ours.into(),
            peer: peer.into(),
        }
    }

    pub fn to_json(&self) -> Value {
        json!({ "file": self.file, "field": self.field, "ours": self.ours, "peer": self.peer })
    }
}

/// How one comparison went: how many fields were compared and which disagree.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Comparison {
    pub fields: usize,
    pub findings: Vec<Finding>,
}

impl Comparison {
    /// Fields that agreed.
    pub fn agreements(&self) -> usize {
        self.fields.saturating_sub(self.findings.len())
    }

    pub fn ok(&self) -> bool {
        self.findings.is_empty()
    }
}

/// A field the peer did not report at all (`<missing>`) or reported in a shape we cannot read.
fn note_missing(comparison: &mut Comparison, file: &str, field: &str, ours: impl Into<String>) {
    comparison.fields = comparison.fields.saturating_add(1);
    comparison
        .findings
        .push(Finding::new(file, field, ours, "<missing>"));
}

/// A failure on **our** side: the sample could not be read or parsed, so nothing was compared.
/// The finding says which side failed rather than dressing it up as a peer difference.
fn note_local(comparison: &mut Comparison, file: &str, field: &str, detail: impl Into<String>) {
    comparison.fields = comparison.fields.saturating_add(1);
    comparison.findings.push(Finding {
        file: file.to_string(),
        field: field.to_string(),
        ours: detail.into(),
        peer: "<not compared>".to_string(),
    });
}

/// Compare one numeric field.
fn cmp_u64(comparison: &mut Comparison, file: &str, field: &str, ours: u64, peer: Option<u64>) {
    comparison.fields = comparison.fields.saturating_add(1);
    match peer {
        Some(value) if value == ours => {}
        Some(value) => comparison.findings.push(Finding::new(
            file,
            field,
            ours.to_string(),
            value.to_string(),
        )),
        None => comparison
            .findings
            .push(Finding::new(file, field, ours.to_string(), "<missing>")),
    }
}

/// Compare one boolean field.
fn cmp_bool(comparison: &mut Comparison, file: &str, field: &str, ours: bool, peer: Option<bool>) {
    comparison.fields = comparison.fields.saturating_add(1);
    match peer {
        Some(value) if value == ours => {}
        Some(value) => comparison.findings.push(Finding::new(
            file,
            field,
            ours.to_string(),
            value.to_string(),
        )),
        None => comparison
            .findings
            .push(Finding::new(file, field, ours.to_string(), "<missing>")),
    }
}

/// Compare one string field. Case is preserved; the peer prints its magic lowercase and we
/// format ours the same way, so no folding is applied that could hide a difference.
fn cmp_str(comparison: &mut Comparison, file: &str, field: &str, ours: &str, peer: Option<&str>) {
    comparison.fields = comparison.fields.saturating_add(1);
    match peer {
        Some(value) if value == ours => {}
        Some(value) => comparison
            .findings
            .push(Finding::new(file, field, ours, value)),
        None => comparison
            .findings
            .push(Finding::new(file, field, ours, "<missing>")),
    }
}

/// Compare one `f32` field. The peer prints nine significant digits, so a decimal from it lands
/// back on the identical `f32`; the comparison is therefore exact in the source's own precision,
/// not a tolerance that could hide a real disagreement. Two NaNs are **not** treated as agreeing:
/// a non-finite bound is a defect on both sides and is reported.
fn cmp_f32(comparison: &mut Comparison, file: &str, field: &str, ours: f32, peer: Option<f64>) {
    comparison.fields = comparison.fields.saturating_add(1);
    match peer {
        Some(value) => {
            let peer_value = value as f32;
            if peer_value == ours {
                return;
            }
            comparison.findings.push(Finding::new(
                file,
                field,
                format!("{ours:.9}"),
                format!("{peer_value:.9}"),
            ));
        }
        None => {
            comparison
                .findings
                .push(Finding::new(file, field, format!("{ours:.9}"), "<missing>"))
        }
    }
}

/// Read a peer hex literal (`"0x00044000"` or `"00044000"`) as a number.
fn parse_hex(value: &Value) -> Option<u64> {
    let text = value.as_str()?;
    let digits = text
        .strip_prefix("0x")
        .or_else(|| text.strip_prefix("0X"))
        .unwrap_or(text);
    u64::from_str_radix(digits, 16).ok()
}

/// Compare one hex-literal field by value, not by spelling.
fn cmp_hex(comparison: &mut Comparison, file: &str, field: &str, ours: u64, peer: Option<&Value>) {
    comparison.fields = comparison.fields.saturating_add(1);
    match peer.map(parse_hex) {
        Some(Some(value)) if value == ours => {}
        Some(Some(value)) => comparison.findings.push(Finding::new(
            file,
            field,
            format!("0x{ours:08x}"),
            format!("0x{value:08x}"),
        )),
        _ => comparison.findings.push(Finding::new(
            file,
            field,
            format!("0x{ours:08x}"),
            peer.map(Value::to_string)
                .unwrap_or_else(|| "<missing>".to_string()),
        )),
    }
}

fn peer_u64(peer: &Value, key: &str) -> Option<u64> {
    peer.get(key).and_then(Value::as_u64)
}

fn peer_bool(peer: &Value, key: &str) -> Option<bool> {
    peer.get(key).and_then(Value::as_bool)
}

// ---------------------------------------------------------------------------
// our side of the comparison (built from the real readers, and constructible in tests)
// ---------------------------------------------------------------------------

/// One descriptor as the comparison sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OurChunk {
    pub index: usize,
    /// The 32-bit id word the peer calls `packedId`: for a v3 container as stored, for a v2
    /// container rebuilt as `subtype<<16 | id` (v2 stores the two halves separately).
    pub packed_id: u32,
    pub id: u16,
    pub subtype: u16,
    pub flags: u16,
    pub data_size: u32,
    pub version: u16,
    pub decompressed_size: u32,
    pub compressed: bool,
}

/// A container as our reader sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OurChunkFile {
    pub file: String,
    pub file_bytes: u64,
    pub magic: u32,
    pub version: u32,
    pub x: u32,
    pub y: u32,
    pub pad: u32,
    pub chunks: Vec<OurChunk>,
}

impl OurChunkFile {
    /// Parse `bytes` with `sf_io::chunkfile` and project it into the comparison view.
    pub fn from_bytes(file: impl Into<String>, bytes: &[u8]) -> R<Self> {
        let file = file.into();
        let container = sf_io::chunkfile::ChunkFile::parse(bytes)?;
        let header = container.header();
        let chunks = container
            .chunks()
            .iter()
            .enumerate()
            .map(|(index, d)| {
                // A v3 descriptor carries the whole id word; a v2 one carries the id and the
                // subtype side by side, so the "packed" word is rebuilt for comparison.
                let packed_id = if header.version == 2 {
                    (u32::from(d.subtype) << 16) | u32::from(d.base_id())
                } else {
                    d.id
                };
                OurChunk {
                    index,
                    packed_id,
                    id: (packed_id & 0xFFFF) as u16,
                    subtype: (packed_id >> 16) as u16,
                    flags: d.flags,
                    data_size: d.data_size,
                    version: d.version,
                    decompressed_size: d.decompressed_size,
                    compressed: d.is_compressed(),
                }
            })
            .collect();
        Ok(Self {
            file,
            file_bytes: bytes.len() as u64,
            magic: header.magic,
            version: header.version,
            x: header.x,
            y: header.y,
            pad: header.pad,
            chunks,
        })
    }
}

/// One PAK entry as the comparison sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OurPakEntry {
    pub index: usize,
    pub name: String,
    pub file_name: String,
    pub directory: String,
    pub size: u32,
    pub stored_hash: u16,
    pub hash_matches: bool,
    pub looks_zlib: bool,
}

/// A PAK archive listing as our reader sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OurPakList {
    pub file: String,
    pub file_bytes: u64,
    pub entry_count: usize,
    pub entries: Vec<OurPakEntry>,
}

impl OurPakList {
    /// Mount `bytes` with `sf_io::pak` and project every entry into the comparison view.
    pub fn from_bytes(file: impl Into<String>, bytes: &[u8]) -> R<Self> {
        let file = file.into();
        let archive = sf_io::pak::PakArchive::parse(bytes)?;
        let entries = archive
            .entries()
            .into_iter()
            .enumerate()
            .map(|(index, entry)| OurPakEntry {
                index,
                name: entry.full_path(),
                file_name: entry.name.clone(),
                directory: entry.dir.clone(),
                size: entry.file_size,
                stored_hash: entry.stored_hash(),
                hash_matches: archive.stored_hash_matches(&entry),
                looks_zlib: archive.looks_zlib(&entry),
            })
            .collect();
        Ok(Self {
            file,
            file_bytes: bytes.len() as u64,
            entry_count: archive.entry_count(),
            entries,
        })
    }
}

/// A PAK's header facts as our reader sees them (`sfvfs mount-info`'s peers).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OurPakInfo {
    pub file: String,
    pub version: u32,
    pub entry_count: usize,
    pub lookup_seed: u32,
    pub data_base: u64,
    pub total_file_size: u64,
    pub stored_crc: u32,
    pub mounted: bool,
    pub gate_kind: u32,
    pub zlib_entries: usize,
}

impl OurPakInfo {
    /// Mount `bytes` with `sf_io::pak` and project its header facts.
    pub fn from_bytes(file: impl Into<String>, bytes: &[u8]) -> R<Self> {
        let file = file.into();
        let archive = sf_io::pak::PakArchive::parse(bytes)?;
        let entries = archive.entries();
        let zlib_entries = entries
            .iter()
            .filter(|entry| archive.looks_zlib(entry))
            .count();
        Ok(Self {
            file,
            version: archive.version(),
            entry_count: archive.entry_count(),
            lookup_seed: archive.lookup_seed(),
            data_base: archive.data_base() as u64,
            total_file_size: u64::from(archive.total_file_size()),
            stored_crc: archive.stored_crc(),
            mounted: archive.mounted(),
            gate_kind: archive.gate_kind(),
            zlib_entries,
        })
    }
}

/// One mount in a mount-winner comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OurMount {
    pub ordinal: usize,
    pub path: String,
    pub entry_count: usize,
}

/// One resolved virtual path in a mount-winner comparison.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OurQuery {
    pub path: String,
    pub found: bool,
    pub owner_ordinal: Option<usize>,
    pub size: Option<u64>,
    /// Mount ordinals that also hold the path but do not serve it (the shadowed ones).
    pub shadowed: Vec<usize>,
}

/// A mount list plus the paths resolved through it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OurMountLeg {
    pub label: String,
    pub mounts: Vec<OurMount>,
    pub visible_entries: usize,
    pub queries: Vec<OurQuery>,
}

/// One submesh as the comparison sees it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OurSubMesh {
    pub index: usize,
    pub vertex_count: u64,
    pub triangle_count: u64,
    /// The material name recovered from the 206-byte material block, if any.
    pub material_name: Option<String>,
    pub material_block_bytes: u64,
}

/// A mesh as our `.msb` reader sees it.
#[derive(Clone, Debug, PartialEq)]
pub struct OurMesh {
    pub file: String,
    pub file_bytes: u64,
    pub submesh_count: usize,
    pub vertex_count: u64,
    pub triangle_count: u64,
    pub bounds_min: [f32; 3],
    pub bounds_max: [f32; 3],
    pub submeshes: Vec<OurSubMesh>,
}

impl OurMesh {
    /// Parse `bytes` with `sf_assets::msb` and project it into the comparison view.
    pub fn from_bytes(file: impl Into<String>, bytes: &[u8]) -> R<Self> {
        let file = file.into();
        let document = sf_assets::msb::MsbDocument::parse(bytes)?;
        let submeshes = document
            .submeshes
            .iter()
            .enumerate()
            .map(|(index, submesh)| OurSubMesh {
                index,
                vertex_count: submesh.vertices.len() as u64,
                triangle_count: submesh.triangles.len() as u64,
                // The peer's `material_name` is the NUL-terminated name at byte 18 of the block,
                // which is our decoded `material_texture_name` — not the documented heuristic
                // `material_name()`, whose first printable run starts one byte early on the low
                // byte of the `1.0f` at `+0x10` (`?glow`). Comparing the heuristic here reported
                // 18 disagreements on the first 12-file sample; all were that mapping, not a
                // difference in the bytes.
                material_name: submesh.material_texture_name(),
                material_block_bytes: submesh.material_raw.len() as u64,
            })
            .collect();
        Ok(Self {
            file,
            file_bytes: bytes.len() as u64,
            submesh_count: document.submesh_count(),
            vertex_count: document.vertex_count() as u64,
            triangle_count: document.triangle_count() as u64,
            bounds_min: document.bbox_min(),
            bounds_max: document.bbox_max(),
            submeshes,
        })
    }
}

// ---------------------------------------------------------------------------
// the comparisons (pure: peer JSON in, findings out)
// ---------------------------------------------------------------------------

/// A peer that answered nothing comparable: one finding naming what we have and that nothing
/// arrived, plus — when the process also failed — its exit text clipped into a second finding.
fn note_peer_failure(
    comparison: &mut Comparison,
    file: &str,
    field: &str,
    ours: &str,
    ok: bool,
    text: &str,
) {
    note_missing(comparison, file, field, ours);
    if !ok {
        comparison.fields = comparison.fields.saturating_add(1);
        comparison.findings.push(Finding::new(
            file,
            format!("{field}.exit"),
            "0",
            summarize_peer_failure(text),
        ));
    }
}

/// Compare our container with the peer's `sfchunk walk --json` object.
pub fn compare_chunk_walk(our: &OurChunkFile, peer: &Value) -> Comparison {
    let mut comparison = Comparison::default();
    let file = our.file.as_str();
    cmp_str(
        &mut comparison,
        file,
        "magic",
        &format!("0x{:08x}", our.magic),
        peer.get("magic").and_then(Value::as_str),
    );
    cmp_u64(
        &mut comparison,
        file,
        "version",
        u64::from(our.version),
        peer_u64(peer, "version"),
    );
    cmp_u64(
        &mut comparison,
        file,
        "x",
        u64::from(our.x),
        peer_u64(peer, "x"),
    );
    cmp_u64(
        &mut comparison,
        file,
        "y",
        u64::from(our.y),
        peer_u64(peer, "y"),
    );
    cmp_u64(
        &mut comparison,
        file,
        "pad",
        u64::from(our.pad),
        peer_u64(peer, "pad"),
    );
    cmp_u64(
        &mut comparison,
        file,
        "chunkCount",
        our.chunks.len() as u64,
        peer_u64(peer, "chunkCount"),
    );

    let peer_chunks = peer.get("chunks").and_then(Value::as_array);
    match peer_chunks {
        None => note_missing(
            &mut comparison,
            file,
            "chunks",
            format!("{} descriptors", our.chunks.len()),
        ),
        Some(list) => {
            for chunk in &our.chunks {
                let field = format!("chunks[{}]", chunk.index);
                let Some(peer_chunk) = list.get(chunk.index) else {
                    note_missing(&mut comparison, file, &field, "present");
                    continue;
                };
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.index"),
                    chunk.index as u64,
                    peer_u64(peer_chunk, "index"),
                );
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.packedId"),
                    u64::from(chunk.packed_id),
                    peer_u64(peer_chunk, "packedId"),
                );
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.id"),
                    u64::from(chunk.id),
                    peer_u64(peer_chunk, "id"),
                );
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.subtype"),
                    u64::from(chunk.subtype),
                    peer_u64(peer_chunk, "subtype"),
                );
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.flags"),
                    u64::from(chunk.flags),
                    peer_u64(peer_chunk, "flags"),
                );
                cmp_bool(
                    &mut comparison,
                    file,
                    &format!("{field}.compressed"),
                    chunk.compressed,
                    peer_bool(peer_chunk, "compressed"),
                );
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.dataSize"),
                    u64::from(chunk.data_size),
                    peer_u64(peer_chunk, "dataSize"),
                );
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.version"),
                    u64::from(chunk.version),
                    peer_u64(peer_chunk, "version"),
                );
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.decompressedSize"),
                    u64::from(chunk.decompressed_size),
                    peer_u64(peer_chunk, "decompressedSize"),
                );
            }
            if list.len() > our.chunks.len() {
                for index in our.chunks.len()..list.len() {
                    note_missing(
                        &mut comparison,
                        file,
                        &format!("chunks[{index}]"),
                        "absent from our read",
                    );
                }
            }
        }
    }
    comparison
}

/// Compare our container's size and descriptor count with the peer's `sfchunk roundtrip` line.
pub fn compare_roundtrip(our: &OurChunkFile, stdout: &str) -> Comparison {
    let mut comparison = Comparison::default();
    let file = our.file.as_str();
    let line = stdout.trim();
    let Some(rest) = line.strip_prefix("roundtrip ok:") else {
        note_missing(&mut comparison, file, "roundtrip", line);
        return comparison;
    };
    let mut parts = rest.splitn(2, " bytes, ");
    let bytes = parts.next().and_then(|s| s.trim().parse::<u64>().ok());
    let chunks = parts
        .next()
        .map(|tail| {
            tail.trim()
                .trim_end_matches(" chunks")
                .trim_end_matches(" chunk")
                .trim()
                .to_string()
        })
        .and_then(|s| s.parse::<u64>().ok());
    cmp_u64(
        &mut comparison,
        file,
        "roundtrip.bytes",
        our.file_bytes,
        bytes,
    );
    cmp_u64(
        &mut comparison,
        file,
        "roundtrip.chunks",
        our.chunks.len() as u64,
        chunks,
    );
    comparison
}

/// Compare our PAK listing with the peer's `sfvfs ls --json` object.
pub fn compare_pak_ls(our: &OurPakList, peer: &Value) -> Comparison {
    let mut comparison = Comparison::default();
    let file = our.file.as_str();
    cmp_u64(
        &mut comparison,
        file,
        "entry_count",
        our.entry_count as u64,
        peer_u64(peer, "entry_count"),
    );
    let peer_entries = peer.get("entries").and_then(Value::as_array);
    match peer_entries {
        None => note_missing(
            &mut comparison,
            file,
            "entries",
            format!("{} entries", our.entries.len()),
        ),
        Some(list) => {
            for entry in &our.entries {
                let field = format!("entries[{}]", entry.index);
                let Some(peer_entry) = list.get(entry.index) else {
                    note_missing(&mut comparison, file, &field, "present");
                    continue;
                };
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.index"),
                    entry.index as u64,
                    peer_u64(peer_entry, "index"),
                );
                cmp_str(
                    &mut comparison,
                    file,
                    &format!("{field}.name"),
                    &entry.name,
                    peer_entry.get("name").and_then(Value::as_str),
                );
                cmp_str(
                    &mut comparison,
                    file,
                    &format!("{field}.file_name"),
                    &entry.file_name,
                    peer_entry.get("file_name").and_then(Value::as_str),
                );
                cmp_str(
                    &mut comparison,
                    file,
                    &format!("{field}.directory"),
                    &entry.directory,
                    peer_entry.get("directory").and_then(Value::as_str),
                );
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.size"),
                    u64::from(entry.size),
                    peer_u64(peer_entry, "size"),
                );
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.stored_name_hash"),
                    u64::from(entry.stored_hash),
                    peer_u64(peer_entry, "stored_name_hash"),
                );
                cmp_bool(
                    &mut comparison,
                    file,
                    &format!("{field}.hash_matches"),
                    entry.hash_matches,
                    peer_bool(peer_entry, "hash_matches"),
                );
                // The corpus is all-raw; a payload that looks like a zlib stream is the one
                // thing that would make `compression` differ, so the comparison is exact.
                cmp_str(
                    &mut comparison,
                    file,
                    &format!("{field}.compression"),
                    if entry.looks_zlib { "deflate" } else { "raw" },
                    peer_entry.get("compression").and_then(Value::as_str),
                );
            }
            if list.len() > our.entries.len() {
                for index in our.entries.len()..list.len() {
                    note_missing(
                        &mut comparison,
                        file,
                        &format!("entries[{index}]"),
                        "absent from our read",
                    );
                }
            }
        }
    }
    comparison
}

/// Compare our PAK header facts with the peer's `sfvfs mount-info --json` object.
pub fn compare_pak_mount_info(our: &OurPakInfo, peer: &Value) -> Comparison {
    let mut comparison = Comparison::default();
    let file = our.file.as_str();
    cmp_str(
        &mut comparison,
        file,
        "layout",
        &format!("native-v{}", our.version),
        peer.get("layout").and_then(Value::as_str),
    );
    cmp_u64(
        &mut comparison,
        file,
        "version",
        u64::from(our.version),
        peer_u64(peer, "version"),
    );
    cmp_u64(
        &mut comparison,
        file,
        "entry_count",
        our.entry_count as u64,
        peer_u64(peer, "entry_count"),
    );
    cmp_u64(
        &mut comparison,
        file,
        "raw_entry_count",
        our.entry_count as u64,
        peer_u64(peer, "raw_entry_count"),
    );
    cmp_u64(
        &mut comparison,
        file,
        "root_index",
        u64::from(our.lookup_seed),
        peer_u64(peer, "root_index"),
    );
    cmp_hex(
        &mut comparison,
        file,
        "data_start",
        our.data_base,
        peer.get("data_start"),
    );
    cmp_hex(
        &mut comparison,
        file,
        "declared_size",
        our.total_file_size,
        peer.get("declared_size"),
    );
    cmp_hex(
        &mut comparison,
        file,
        "kind",
        u64::from(our.gate_kind),
        peer.get("kind"),
    );
    cmp_u64(
        &mut comparison,
        file,
        "zlib_entry_count",
        our.zlib_entries as u64,
        peer_u64(peer, "zlib_entry_count"),
    );
    cmp_bool(
        &mut comparison,
        file,
        "checksum.verified",
        our.mounted,
        peer.pointer("/checksum/verified").and_then(Value::as_bool),
    );
    cmp_hex(
        &mut comparison,
        file,
        "checksum.stored",
        u64::from(our.stored_crc),
        peer.pointer("/checksum/stored"),
    );
    comparison
}

/// Compare our mount table with the peer's `sfvfs vfs mounts … --json` object.
pub fn compare_vfs_mounts(our: &OurMountLeg, peer: &Value) -> Comparison {
    let mut comparison = Comparison::default();
    let file = our.label.as_str();
    let peer_mounts = peer.get("mounts").and_then(Value::as_array);
    match peer_mounts {
        None => note_missing(
            &mut comparison,
            file,
            "mounts",
            format!("{} mounts", our.mounts.len()),
        ),
        Some(list) => {
            for mount in &our.mounts {
                let field = format!("mounts[{}]", mount.ordinal);
                let Some(peer_mount) = list.get(mount.ordinal) else {
                    note_missing(&mut comparison, file, &field, "present");
                    continue;
                };
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.ordinal"),
                    mount.ordinal as u64,
                    peer_u64(peer_mount, "ordinal"),
                );
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.entry_count"),
                    mount.entry_count as u64,
                    peer_u64(peer_mount, "entry_count"),
                );
            }
            if list.len() > our.mounts.len() {
                for ordinal in our.mounts.len()..list.len() {
                    note_missing(
                        &mut comparison,
                        file,
                        &format!("mounts[{ordinal}]"),
                        "absent from our mount list",
                    );
                }
            }
        }
    }
    cmp_u64(
        &mut comparison,
        file,
        "visible_entries",
        our.visible_entries as u64,
        peer_u64(peer, "visible_entries"),
    );

    let peer_paths = peer.get("paths").and_then(Value::as_array);
    match peer_paths {
        None => note_missing(
            &mut comparison,
            file,
            "paths",
            format!("{} queries", our.queries.len()),
        ),
        Some(list) => {
            for query in &our.queries {
                let field = format!("paths[{}]", query.path);
                let Some(peer_path) = list
                    .iter()
                    .find(|p| p.get("path").and_then(Value::as_str) == Some(query.path.as_str()))
                else {
                    note_missing(&mut comparison, file, &field, "present");
                    continue;
                };
                cmp_bool(
                    &mut comparison,
                    file,
                    &format!("{field}.found"),
                    query.found,
                    peer_bool(peer_path, "found"),
                );
                if !query.found {
                    continue;
                }
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.owner.ordinal"),
                    query.owner_ordinal.unwrap_or(usize::MAX) as u64,
                    peer_path.pointer("/owner/ordinal").and_then(Value::as_u64),
                );
                match query.size {
                    Some(size) => cmp_u64(
                        &mut comparison,
                        file,
                        &format!("{field}.size"),
                        size,
                        peer_u64(peer_path, "size"),
                    ),
                    None => {
                        note_missing(&mut comparison, file, &format!("{field}.size"), "<unknown>")
                    }
                }
                let ours_shadowed: Vec<u64> = query.shadowed.iter().map(|o| *o as u64).collect();
                let peer_shadowed: Option<Vec<u64>> = peer_path
                    .get("shadowed_ordinals")
                    .and_then(Value::as_array)
                    .map(|list| list.iter().filter_map(Value::as_u64).collect());
                comparison.fields = comparison.fields.saturating_add(1);
                match peer_shadowed {
                    Some(values) if values == ours_shadowed => {}
                    Some(values) => comparison.findings.push(Finding::new(
                        file,
                        format!("{field}.shadowed_ordinals"),
                        render_list(&ours_shadowed),
                        render_list(&values),
                    )),
                    None => comparison.findings.push(Finding::new(
                        file,
                        format!("{field}.shadowed_ordinals"),
                        render_list(&ours_shadowed),
                        "<missing>",
                    )),
                }
            }
        }
    }
    comparison
}

/// Compare our `.msb` geometry with the peer's `sfconv mesh info --json` object.
///
/// The peer's `vertex_count` is the source vertex count (it does not dedupe, unlike the FBX
/// converter), so it is compared as a raw number. Material blocks are fixed at 206 bytes in the
/// format we both read; the byte count is compared as well as the name, so a block read from the
/// wrong offset is caught even when the name happens to survive.
pub fn compare_mesh_info(our: &OurMesh, peer: &Value) -> Comparison {
    let mut comparison = Comparison::default();
    let file = our.file.as_str();
    cmp_u64(
        &mut comparison,
        file,
        "submesh_count",
        our.submesh_count as u64,
        peer_u64(peer, "submesh_count"),
    );
    cmp_u64(
        &mut comparison,
        file,
        "vertex_count",
        our.vertex_count,
        peer_u64(peer, "vertex_count"),
    );
    cmp_u64(
        &mut comparison,
        file,
        "triangle_count",
        our.triangle_count,
        peer_u64(peer, "triangle_count"),
    );
    for axis in 0..3usize {
        let field = format!("bounds.minimum[{axis}]");
        cmp_f32(
            &mut comparison,
            file,
            &field,
            our.bounds_min.get(axis).copied().unwrap_or(f32::NAN),
            peer.pointer(&format!("/bounds/minimum/{axis}"))
                .and_then(Value::as_f64),
        );
        let field = format!("bounds.maximum[{axis}]");
        cmp_f32(
            &mut comparison,
            file,
            &field,
            our.bounds_max.get(axis).copied().unwrap_or(f32::NAN),
            peer.pointer(&format!("/bounds/maximum/{axis}"))
                .and_then(Value::as_f64),
        );
    }

    let peer_submeshes = peer.get("submeshes").and_then(Value::as_array);
    match peer_submeshes {
        None => note_missing(
            &mut comparison,
            file,
            "submeshes",
            format!("{} submesh(es)", our.submeshes.len()),
        ),
        Some(list) => {
            for submesh in &our.submeshes {
                let field = format!("submeshes[{}]", submesh.index);
                let Some(peer_submesh) = list.get(submesh.index) else {
                    note_missing(&mut comparison, file, &field, "present");
                    continue;
                };
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.index"),
                    submesh.index as u64,
                    peer_u64(peer_submesh, "index"),
                );
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.vertex_count"),
                    submesh.vertex_count,
                    peer_u64(peer_submesh, "vertex_count"),
                );
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.triangle_count"),
                    submesh.triangle_count,
                    peer_u64(peer_submesh, "triangle_count"),
                );
                cmp_u64(
                    &mut comparison,
                    file,
                    &format!("{field}.material_block_bytes"),
                    submesh.material_block_bytes,
                    peer_u64(peer_submesh, "material_block_bytes"),
                );
                // A name on neither side is an agreement about the bytes (the block carried no
                // extractable name); a name on one side only is a real difference.
                let ours_name = submesh.material_name.as_deref();
                let peer_name = peer_submesh
                    .get("material_name")
                    .and_then(Value::as_str)
                    .filter(|name| !name.is_empty());
                comparison.fields = comparison.fields.saturating_add(1);
                match (ours_name, peer_name) {
                    (Some(ours), Some(theirs)) if ours == theirs => {}
                    (Some(ours), Some(theirs)) => comparison.findings.push(Finding::new(
                        file,
                        format!("{field}.material_name"),
                        ours,
                        theirs,
                    )),
                    (None, None) => {}
                    (Some(ours), None) => comparison.findings.push(Finding::new(
                        file,
                        format!("{field}.material_name"),
                        ours,
                        "<none>",
                    )),
                    (None, Some(theirs)) => comparison.findings.push(Finding::new(
                        file,
                        format!("{field}.material_name"),
                        "<none>",
                        theirs,
                    )),
                }
            }
            if list.len() > our.submeshes.len() {
                for index in our.submeshes.len()..list.len() {
                    note_missing(
                        &mut comparison,
                        file,
                        &format!("submeshes[{index}]"),
                        "absent from our read",
                    );
                }
            }
        }
    }
    comparison
}

fn render_list(values: &[u64]) -> String {
    let inner: Vec<String> = values.iter().map(u64::to_string).collect();
    format!("[{}]", inner.join(","))
}

// ---------------------------------------------------------------------------
// peer discovery (bounded, revision-pinning)
// ---------------------------------------------------------------------------

/// One peer binary with its revision pin.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PeerPin {
    pub tool: &'static str,
    pub path: PathBuf,
    pub size: u64,
    pub sha256: String,
    pub modified_unix: Option<u64>,
}

impl PeerPin {
    pub fn to_json(&self) -> Value {
        json!({
            "tool": self.tool,
            "path": self.path.to_string_lossy(),
            "size": self.size,
            "sha256": self.sha256,
            "modified_unix": self.modified_unix,
        })
    }
}

/// The result of a peer search.
#[derive(Clone, Debug)]
pub struct PeerSearch {
    pub root: PathBuf,
    pub strategy: &'static str,
    pub directories_visited: usize,
    pub candidates: BTreeMap<&'static str, usize>,
    pub peers: BTreeMap<&'static str, PeerPin>,
}

impl PeerSearch {
    pub fn get(&self, tool: &str) -> Option<&PeerPin> {
        self.peers.get(tool)
    }

    pub fn to_json(&self) -> Value {
        let peers: BTreeMap<&str, Value> = TOOLS
            .iter()
            .map(|tool| {
                (
                    *tool,
                    self.peers
                        .get(tool)
                        .map(PeerPin::to_json)
                        .unwrap_or(Value::Null),
                )
            })
            .collect();
        let candidates: BTreeMap<&str, Value> = TOOLS
            .iter()
            .map(|tool| {
                (
                    *tool,
                    json!(self.candidates.get(tool).copied().unwrap_or(0)),
                )
            })
            .collect();
        json!({
            "root": self.root.to_string_lossy(),
            "strategy": self.strategy,
            "directories_visited": self.directories_visited,
            "candidates": candidates,
            "peers": peers,
        })
    }
}

/// The well-known build layouts, relative to a build directory or to one of its children.
fn layout_suffixes(tool: &str) -> Vec<PathBuf> {
    let exe = format!("{tool}.exe");
    vec![
        Path::new("tools")
            .join("cpp")
            .join(tool)
            .join("Release")
            .join(&exe),
        Path::new("tools").join("cpp").join(tool).join(&exe),
        Path::new(tool).join("Release").join(&exe),
        Path::new(tool).join(&exe),
        PathBuf::from(&exe),
        Path::new("Release").join(&exe),
    ]
}

/// Probe the CMake layouts under `root` and each of its immediate children.
fn layout_candidates(root: &Path, tool: &str, out: &mut Vec<PathBuf>) {
    let mut bases: Vec<PathBuf> = vec![root.to_path_buf()];
    if let Ok(entries) = std::fs::read_dir(root) {
        let mut children: Vec<PathBuf> = entries
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.is_dir())
            .collect();
        children.sort();
        bases.extend(children);
    }
    for base in bases {
        for suffix in layout_suffixes(tool) {
            let candidate = base.join(&suffix);
            if candidate.is_file() {
                out.push(candidate);
            }
        }
    }
}

/// A bounded recursive search, used only when the layout probe finds nothing. Directory names
/// that never hold a tool build are pruned so the scan cannot spend its budget on `CMakeFiles`.
fn recursive_candidates(root: &Path, tool: &str, out: &mut Vec<PathBuf>) -> usize {
    const SKIP: [&str; 5] = ["CMakeFiles", ".git", "node_modules", "tests", "third_party"];
    let wanted = format!("{tool}.exe");
    let mut visited = 0usize;
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        if visited >= PEER_SEARCH_MAX_DIRS {
            break;
        }
        visited = visited.saturating_add(1);
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut children: Vec<PathBuf> = Vec::new();
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                if depth < PEER_SEARCH_MAX_DEPTH && !SKIP.contains(&name.as_ref()) {
                    children.push(path);
                }
            } else if kind.is_file() && entry.file_name().to_string_lossy() == wanted {
                out.push(path);
            }
        }
        children.sort();
        for child in children {
            stack.push((child, depth.saturating_add(1)));
        }
    }
    visited
}

fn modified_unix(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    modified
        .duration_since(UNIX_EPOCH)
        .ok()
        .map(|d| d.as_secs())
}

/// Search `root` for the peer CLIs and pin the newest of each by path, size and SHA-256.
pub fn find_peers(root: &Path) -> R<PeerSearch> {
    let mut result = PeerSearch {
        root: root.to_path_buf(),
        strategy: "none",
        directories_visited: 0,
        candidates: BTreeMap::new(),
        peers: BTreeMap::new(),
    };
    if !root.is_dir() {
        return Ok(result);
    }
    let mut strategy = "layout";
    for tool in TOOLS {
        let mut found: Vec<PathBuf> = Vec::new();
        layout_candidates(root, tool, &mut found);
        if found.is_empty() {
            strategy = "layout+recursive";
            result.directories_visited += recursive_candidates(root, tool, &mut found);
        }
        found.sort();
        found.dedup();
        result.candidates.insert(tool, found.len());
        // Newest build wins; ties fall back to the (sorted) path so a run is reproducible.
        found.sort_by_key(|path| (modified_unix(path).unwrap_or(0), path.clone()));
        if let Some(path) = found.last() {
            let size = std::fs::metadata(path).map(|m| m.len()).unwrap_or(0);
            let sha256 = match std::fs::read(path) {
                Ok(bytes) => sha256_hex(&bytes),
                Err(e) => {
                    return Err(Error::new(ErrorKind::Io)
                        .context(format!("parity: read peer {}", path.display()))
                        .context(e.to_string()))
                }
            };
            result.peers.insert(
                tool,
                PeerPin {
                    tool,
                    path: path.clone(),
                    size,
                    sha256,
                    modified_unix: modified_unix(path),
                },
            );
        }
    }
    result.strategy = strategy;
    Ok(result)
}

// ---------------------------------------------------------------------------
// running a peer CLI
// ---------------------------------------------------------------------------

/// Run one peer CLI and return its stdout. A non-zero exit is not an error here: it is a defect
/// the report must carry, so the caller records it as a finding.
fn run_peer(peer: &PeerPin, args: &[String]) -> R<(bool, String)> {
    let output = Command::new(&peer.path).args(args).output().map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!(
                "parity: run {} {}",
                peer.path.display(),
                args.join(" ")
            ))
            .context(e.to_string())
    })?;
    if output.stdout.len() > MAX_PEER_STDOUT_BYTES {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "parity: {} printed {} bytes of stdout; the ceiling is {MAX_PEER_STDOUT_BYTES}",
            peer.tool,
            output.stdout.len()
        )));
    }
    let text = String::from_utf8_lossy(&output.stdout).into_owned();
    Ok((output.status.success(), text))
}

fn peer_json(peer: &PeerPin, args: &[String]) -> R<(bool, String, Option<Value>)> {
    let (ok, text) = run_peer(peer, args)?;
    let parsed = serde_json::from_str::<Value>(text.trim()).ok();
    Ok((ok, text, parsed))
}

// ---------------------------------------------------------------------------
// the runner
// ---------------------------------------------------------------------------

/// Read a bounded sample size parameter.
fn sample_size(params: &Value, key: &str, default: usize) -> R<usize> {
    match params.get(key) {
        None | Some(Value::Null) => Ok(default),
        Some(value) => match value.as_u64() {
            Some(n) if n as usize <= MAX_SAMPLE => Ok(n as usize),
            Some(n) => Err(Error::new(ErrorKind::Limit).context(format!(
                "parity.run: '{key}' is {n}; the ceiling is {MAX_SAMPLE}"
            ))),
            None => Err(Error::new(ErrorKind::Schema).context(format!(
                "parity.run: '{key}' must be a non-negative integer"
            ))),
        },
    }
}

fn default_peer_root(params: &Value) -> PathBuf {
    if let Some(path) = params.get("peer_root").and_then(Value::as_str) {
        return PathBuf::from(path);
    }
    if let Some(path) = commands::env_path("SPELLFORCE_REWRITE_BUILD") {
        return path;
    }
    commands::tree_root()
        .map(|root| root.join("rewrite").join("build"))
        .unwrap_or_else(|| PathBuf::from("rewrite").join("build"))
}

/// Collect files with any of `exts` under a root (bounded depth, read-only).
fn collect(root: &Path, exts: &[&str], out: &mut Vec<PathBuf>) {
    if root.is_dir() {
        commands::collect_by_ext(root, exts, out, 0);
    }
}

/// Deterministic mesh sample: sort by path, then take `limit` entries at an even stride.
///
/// The mesh corpus is grouped by directory (`mesh\`, `object\`, `skinning\`, …), so "the first N"
/// would sample one directory and never the skinning meshes whose format the official FBX
/// converter cannot read (`docs/PARITY.md` §6.2). The stride is `ceil(len / limit)`, so the
/// sample spans the whole sorted list and two runs select the same files.
fn stride_sample(mut paths: Vec<PathBuf>, limit: usize) -> Vec<PathBuf> {
    paths.sort();
    paths.dedup();
    if limit == 0 || paths.is_empty() {
        return Vec::new();
    }
    if paths.len() <= limit {
        return paths;
    }
    let stride = paths.len().div_ceil(limit);
    paths.iter().step_by(stride).take(limit).cloned().collect()
}

/// Read a sampled file, refusing anything above [`MAX_SAMPLE_BYTES`].
fn read_sample(path: &Path) -> R<Vec<u8>> {
    let meta = std::fs::metadata(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("parity: stat {}", path.display()))
            .context(e.to_string())
    })?;
    if meta.len() > MAX_SAMPLE_BYTES {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "parity: {} is {} bytes; the sample ceiling is {MAX_SAMPLE_BYTES}",
            path.display(),
            meta.len()
        )));
    }
    std::fs::read(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("parity: read {}", path.display()))
            .context(e.to_string())
    })
}

/// Run the peer-oracle parity comparison and return its report.
pub fn run(ctx: &Context, params: &Value) -> R<Value> {
    let install = commands::default_path(
        params.get("install"),
        commands::env_path("SPELLFORCE_INSTALL"),
        |root| root.join("game_data").join("gamefiles_shard"),
    );
    let corpus = commands::default_path(
        params.get("corpus"),
        commands::env_path("SPELLFORCE_CORPUS"),
        |root| root.join("game_data").join("unpacked"),
    );
    let peer_root = default_peer_root(params);
    let chunk_limit = sample_size(params, "chunk_files", DEFAULT_CHUNK_FILES)?;
    let pak_limit = sample_size(params, "paks", DEFAULT_PAKS)?;
    let mesh_limit = sample_size(params, "meshes", DEFAULT_MESHES)?;
    let require = params.get("require").and_then(Value::as_bool) == Some(true);

    // A parameterless probe is a reach, not a job (`crate::probe`): with neither root present
    // there is nothing to compare, so the answer is a stated skip instead of a walk of the tree
    // root's own `game_data` (and a search for the peer CLIs) in a parameterless call.
    if !install.is_dir() && !corpus.is_dir() {
        let reason = format!(
            "neither {} nor {} is present; pass install or corpus",
            install.display(),
            corpus.display()
        );
        if require {
            return Err(
                Error::new(ErrorKind::Io).context(format!("parity.run --require: {reason}"))
            );
        }
        return Ok(json!({
            "status": "skipped",
            "reason": reason,
            "read_semantics": READ_SEMANTICS,
            "comparisons": [],
            "totals": {
                "files_compared": 0, "fields": 0, "agreements": 0, "disagreements": 0,
            },
            "disagreements": [],
        }));
    }

    // A parameterless probe is a reach, not a job (`crate::probe`): with a root present but
    // nothing named - no sample size and no root - the sample is taken by walking the whole
    // install and corpus and the peer CLIs are read and run: the work itself. The answer is a
    // refusal that names the parameters, the shape `perf.run` uses, before the walk.
    if ["chunk_files", "paks", "meshes", "install", "corpus"]
        .iter()
        .all(|key| params.get(*key).is_none_or(Value::is_null))
    {
        return Err(Error::new(ErrorKind::Schema)
            .context(
                "parity.run: name the sample (chunk_files, paks, meshes) or a root (install, \
                 corpus); a parameterless call would walk the whole corpus for a sample",
            )
            .context("see: sfkit command schema parity.run"));
    }

    let search = find_peers(&peer_root)?;

    // A missing peer is loud under --require and a stated skip without it.
    let mut skipped: Vec<Value> = Vec::new();
    for tool in TOOLS {
        if search.get(tool).is_none() {
            let reason = format!(
                "the peer '{tool}.exe' was not found under {} ({} candidates; search {})",
                peer_root.display(),
                search.candidates.get(tool).copied().unwrap_or(0),
                search.strategy
            );
            if require {
                return Err(
                    Error::new(ErrorKind::Io).context(format!("parity.run --require: {reason}"))
                );
            }
            skipped.push(json!({ "leg": format!("peer.{tool}"), "reason": reason }));
        }
    }

    // The deterministic sample: containers and PAKs sorted by path, first N.
    let mut chunk_files: Vec<PathBuf> = Vec::new();
    collect(&install, CHUNK_EXTS, &mut chunk_files);
    collect(&corpus, CHUNK_EXTS, &mut chunk_files);
    chunk_files.sort();
    chunk_files.dedup();
    chunk_files.truncate(chunk_limit);
    let mut paks: Vec<PathBuf> = Vec::new();
    collect(&install, &["pak"], &mut paks);
    collect(&corpus, &["pak"], &mut paks);
    paks.sort();
    paks.dedup();
    paks.truncate(pak_limit);
    // Meshes take an even stride across the sorted list: the head of the corpus is a handful of
    // directories, so "first N" would never reach the skinning meshes, which are the reason this
    // leg exists.
    let mut meshes: Vec<PathBuf> = Vec::new();
    collect(&install, &["msb"], &mut meshes);
    collect(&corpus, &["msb"], &mut meshes);
    let meshes = stride_sample(meshes, mesh_limit);

    if chunk_files.is_empty() && paks.is_empty() && meshes.is_empty() {
        let reason = format!(
            "no ChunkFile, PAK or mesh under {} or {}",
            install.display(),
            corpus.display()
        );
        if require {
            return Err(
                Error::new(ErrorKind::Io).context(format!("parity.run --require: {reason}"))
            );
        }
        let report = json!({
            "status": "skipped",
            "reason": reason,
            "read_semantics": READ_SEMANTICS,
            "peer_search": search.to_json(),
            "sample": {
                "chunk_files": [], "paks": [], "meshes": [],
                "chunk_files_n": 0, "paks_n": 0, "meshes_n": 0,
            },
            "comparisons": [],
            "totals": {
                "files_compared": 0, "fields": 0, "agreements": 0, "disagreements": 0,
            },
            "disagreements": [],
            "skipped": skipped,
        });
        write_report(ctx, params, &report)?;
        return Ok(report);
    }

    let mut comparisons: Vec<Value> = Vec::new();

    // A parameterless probe is a reach, not a job (`crate::probe`): with no peer CLI found and
    // no sample count named, every leg would only report the same missing peer after walking
    // the whole corpus for its sample. The answer is that report, without the walk.
    if search.peers.is_empty()
        && params.get("chunk_files").is_none()
        && params.get("paks").is_none()
        && params.get("meshes").is_none()
    {
        let report = json!({
            "status": "skipped",
            "reason": "no peer CLI was found and no sample size was named; nothing was compared",
            "read_semantics": READ_SEMANTICS,
            "peer_search": search.to_json(),
            "comparisons": [],
            "totals": {
                "files_compared": 0, "fields": 0, "agreements": 0, "disagreements": 0,
            },
            "disagreements": [],
            "skipped": skipped,
        });
        write_report(ctx, params, &report)?;
        return Ok(report);
    }

    // --- ChunkFiles vs `sfchunk walk` and `sfchunk roundtrip` ---
    if let Some(peer) = search.get("sfchunk") {
        for path in &chunk_files {
            let label = path.to_string_lossy().into_owned();
            let row = match read_sample(path) {
                Ok(bytes) => match OurChunkFile::from_bytes(label.clone(), &bytes) {
                    Ok(our) => {
                        let args = vec!["walk".to_string(), label.clone(), "--json".to_string()];
                        let (ok, text, parsed) = peer_json(peer, &args)?;
                        let mut comparison = Comparison::default();
                        if let Some(value) = &parsed {
                            comparison = compare_chunk_walk(&our, value);
                        } else {
                            note_peer_failure(
                                &mut comparison,
                                &label,
                                "sfchunk walk",
                                "a JSON report",
                                ok,
                                &text,
                            );
                        }
                        let rt_args = vec!["roundtrip".to_string(), label.clone()];
                        let (rt_ok, rt_text) = run_peer(peer, &rt_args)?;
                        if rt_ok {
                            let rt = compare_roundtrip(&our, &rt_text);
                            comparison.fields = comparison.fields.saturating_add(rt.fields);
                            comparison.findings.extend(rt.findings);
                        } else {
                            comparison.fields = comparison.fields.saturating_add(1);
                            comparison.findings.push(Finding::new(
                                &label,
                                "sfchunk roundtrip.exit",
                                "0",
                                summarize_peer_failure(&rt_text),
                            ));
                        }
                        comparison_row("chunkfile", &label, comparison)
                    }
                    Err(e) => comparison_row(
                        "chunkfile",
                        &label,
                        Comparison {
                            fields: 1,
                            findings: vec![Finding::new(
                                &label,
                                "our.parse",
                                e.to_string(),
                                "<not compared>",
                            )],
                        },
                    ),
                },
                Err(e) => comparison_row(
                    "chunkfile",
                    &label,
                    Comparison {
                        fields: 1,
                        findings: vec![Finding::new(
                            &label,
                            "sample.read",
                            e.to_string(),
                            "<not compared>",
                        )],
                    },
                ),
            };
            comparisons.push(row);
        }
    } else {
        comparisons.push(json!({
            "leg": "chunkfile", "status": "skipped",
            "reason": "the peer 'sfchunk.exe' is absent", "disagreements": [],
        }));
    }

    // --- PAKs vs `sfvfs ls` and `sfvfs mount-info` ---
    if let Some(peer) = search.get("sfvfs") {
        for path in &paks {
            let label = path.to_string_lossy().into_owned();
            let row = match read_sample(path) {
                Ok(bytes) => {
                    // `ls` (the entry table) and `mount-info` (the header) are compared together:
                    // both describe the same archive, read once here.
                    let mut comparison = Comparison::default();
                    match OurPakList::from_bytes(label.clone(), &bytes) {
                        Ok(our) => {
                            let args = vec!["ls".to_string(), label.clone(), "--json".to_string()];
                            let (ok, text, parsed) = peer_json(peer, &args)?;
                            if let Some(value) = &parsed {
                                let c = compare_pak_ls(&our, value);
                                comparison.fields = comparison.fields.saturating_add(c.fields);
                                comparison.findings.extend(c.findings);
                            } else {
                                note_peer_failure(
                                    &mut comparison,
                                    &label,
                                    "sfvfs ls",
                                    "a JSON listing",
                                    ok,
                                    &text,
                                );
                            }
                        }
                        Err(e) => {
                            note_local(&mut comparison, &label, "our.parse", e.to_string());
                        }
                    }
                    match OurPakInfo::from_bytes(label.clone(), &bytes) {
                        Ok(our) => {
                            let args = vec![
                                "mount-info".to_string(),
                                label.clone(),
                                "--json".to_string(),
                            ];
                            let (ok, text, parsed) = peer_json(peer, &args)?;
                            if let Some(value) = &parsed {
                                let c = compare_pak_mount_info(&our, value);
                                comparison.fields = comparison.fields.saturating_add(c.fields);
                                comparison.findings.extend(c.findings);
                            } else {
                                note_peer_failure(
                                    &mut comparison,
                                    &label,
                                    "sfvfs mount-info",
                                    "a JSON header",
                                    ok,
                                    &text,
                                );
                            }
                        }
                        Err(e) => {
                            note_local(&mut comparison, &label, "our.parse", e.to_string());
                        }
                    }
                    comparison_row("pak", &label, comparison)
                }
                Err(e) => comparison_row(
                    "pak",
                    &label,
                    Comparison {
                        fields: 1,
                        findings: vec![Finding::new(
                            &label,
                            "sample.read",
                            e.to_string(),
                            "<not compared>",
                        )],
                    },
                ),
            };
            comparisons.push(row);
        }

        // --- the mount-winner rule, on a bounded subset of the same sample ---
        match build_mount_leg(&paks, DEFAULT_MOUNT_PAKS, DEFAULT_MOUNT_QUERIES) {
            Ok(Some(leg)) => {
                let mut args: Vec<String> = Vec::new();
                args.push("vfs".to_string());
                args.push("mounts".to_string());
                for path in &leg.pak_paths {
                    args.push(format!("pak={}", path.to_string_lossy()));
                }
                for query in &leg.leg.queries {
                    args.push("--query".to_string());
                    args.push(query.path.clone());
                }
                args.push("--json".to_string());
                let (ok, text, parsed) = peer_json(peer, &args)?;
                let comparison = match &parsed {
                    Some(value) => compare_vfs_mounts(&leg.leg, value),
                    None => {
                        let mut comparison = Comparison::default();
                        note_peer_failure(
                            &mut comparison,
                            &leg.leg.label,
                            "sfvfs vfs mounts",
                            "a JSON mount table",
                            ok,
                            &text,
                        );
                        comparison
                    }
                };
                comparisons.push(comparison_row(
                    "vfs.mounts",
                    &leg.leg.label,
                    comparison.clone(),
                ));
                // Record exactly what the mount leg compared, so the report is checkable: which
                // archives were mounted, which paths were resolved, and who won each one.
                if let Some(object) = comparisons
                    .last_mut()
                    .and_then(serde_json::Value::as_object_mut)
                {
                    object.insert(
                        "mounts".to_string(),
                        json!(leg
                            .leg
                            .mounts
                            .iter()
                            .map(|m| json!({
                                "ordinal": m.ordinal,
                                "path": m.path,
                                "entry_count": m.entry_count,
                            }))
                            .collect::<Vec<Value>>()),
                    );
                    object.insert(
                        "queries".to_string(),
                        json!(leg
                            .leg
                            .queries
                            .iter()
                            .map(|q| json!({
                                "path": q.path,
                                "found": q.found,
                                "owner_ordinal": q.owner_ordinal,
                                "size": q.size,
                                "shadowed_ordinals": q.shadowed,
                            }))
                            .collect::<Vec<Value>>()),
                    );
                }
            }
            Ok(None) => comparisons.push(json!({
                "leg": "vfs.mounts", "status": "skipped",
                "reason": "no PAK in the sample to mount", "disagreements": [],
            })),
            Err(e) => comparisons.push(json!({
                "leg": "vfs.mounts", "status": "skipped",
                "reason": e.to_string(), "disagreements": [],
            })),
        }
    } else {
        comparisons.push(json!({
            "leg": "pak", "status": "skipped",
            "reason": "the peer 'sfvfs.exe' is absent", "disagreements": [],
        }));
        comparisons.push(json!({
            "leg": "vfs.mounts", "status": "skipped",
            "reason": "the peer 'sfvfs.exe' is absent", "disagreements": [],
        }));
    }

    // --- meshes vs `sfconv mesh info` ---
    if let Some(peer) = search.get("sfconv") {
        if meshes.is_empty() {
            comparisons.push(json!({
                "leg": "mesh", "status": "skipped",
                "reason": "no .msb in the sample", "disagreements": [],
            }));
        } else {
            for path in &meshes {
                let label = path.to_string_lossy().into_owned();
                let row = match read_sample(path) {
                    Ok(bytes) => match OurMesh::from_bytes(label.clone(), &bytes) {
                        Ok(our) => {
                            let args = vec![
                                "mesh".to_string(),
                                "info".to_string(),
                                label.clone(),
                                "--json".to_string(),
                            ];
                            let (ok, text, parsed) = peer_json(peer, &args)?;
                            let comparison = match &parsed {
                                Some(value) => compare_mesh_info(&our, value),
                                None => {
                                    let mut comparison = Comparison::default();
                                    note_peer_failure(
                                        &mut comparison,
                                        &label,
                                        "sfconv mesh info",
                                        "a JSON mesh report",
                                        ok,
                                        &text,
                                    );
                                    comparison
                                }
                            };
                            comparison_row("mesh", &label, comparison)
                        }
                        Err(e) => comparison_row(
                            "mesh",
                            &label,
                            Comparison {
                                fields: 1,
                                findings: vec![Finding::new(
                                    &label,
                                    "our.parse",
                                    e.to_string(),
                                    "<not compared>",
                                )],
                            },
                        ),
                    },
                    Err(e) => comparison_row(
                        "mesh",
                        &label,
                        Comparison {
                            fields: 1,
                            findings: vec![Finding::new(
                                &label,
                                "sample.read",
                                e.to_string(),
                                "<not compared>",
                            )],
                        },
                    ),
                };
                comparisons.push(row);
            }
        }
    } else {
        comparisons.push(json!({
            "leg": "mesh", "status": "skipped",
            "reason": "the peer 'sfconv.exe' is absent", "disagreements": [],
        }));
    }

    let mut fields = 0usize;
    let mut agreements = 0usize;
    let mut disagreements: Vec<Value> = Vec::new();
    let mut files_compared = 0usize;
    for row in &comparisons {
        let compared = row.get("fields").and_then(Value::as_u64).unwrap_or(0) as usize;
        let agreed = row.get("agreements").and_then(Value::as_u64).unwrap_or(0) as usize;
        fields = fields.saturating_add(compared);
        agreements = agreements.saturating_add(agreed);
        match row.get("status").and_then(Value::as_str) {
            Some("ok") | Some("FAIL") => {
                files_compared = files_compared.saturating_add(1);
                if let Some(list) = row.get("disagreements").and_then(Value::as_array) {
                    disagreements.extend(list.iter().cloned());
                }
            }
            _ => {
                if let Some(reason) = row.get("reason").and_then(Value::as_str) {
                    skipped.push(json!({
                        "leg": row.get("leg").cloned().unwrap_or(Value::Null),
                        "reason": reason,
                    }));
                }
            }
        }
    }

    // Nothing compared is not a pass: with both peers absent, or a sample that produced no leg,
    // the status says `skipped` and the reasons are on the report.
    let status = if !disagreements.is_empty() {
        "FAIL"
    } else if files_compared == 0 {
        "skipped"
    } else {
        "ok"
    };
    let report = json!({
        "status": status,
        "read_semantics": READ_SEMANTICS,
        "peer_search": search.to_json(),
        "sample": {
            "chunk_files": chunk_files.iter().map(|p| describe_file(p)).collect::<Vec<Value>>(),
            "paks": paks.iter().map(|p| describe_file(p)).collect::<Vec<Value>>(),
            "meshes": meshes.iter().map(|p| describe_file(p)).collect::<Vec<Value>>(),
            "chunk_files_n": chunk_files.len(),
            "paks_n": paks.len(),
            "meshes_n": meshes.len(),
        },
        "comparisons": comparisons,
        "totals": {
            "files_compared": files_compared,
            "fields": fields,
            "agreements": agreements,
            "disagreements": disagreements.len(),
        },
        "disagreements": disagreements,
        "skipped": skipped,
    });
    let path = write_report(ctx, params, &report)?;
    if disagreements.is_empty() {
        Ok(report)
    } else {
        let first = disagreements
            .first()
            .map(|d| d.to_string())
            .unwrap_or_else(|| "<none>".to_string());
        Err(Error::new(ErrorKind::Schema)
            .context(format!(
                "parity.run: {} field(s) disagree with the peer across {} compared leg(s); a break is a \
                 defect on either side",
                disagreements.len(),
                files_compared
            ))
            .context(format!("first disagreement: {first}"))
            .context(format!("report: {}", path.display())))
    }
}

/// The read rule every number in a parity report is measured under (`AGENTS.md` section 3, "Every number comes from the game data or an engine address").
const READ_SEMANTICS: &str = "our readers on a deterministic sample (containers and PAKs: walk, \
    sort by path, first N; meshes: walk, sort by path, even stride N) against the pinned peer \
    CLIs' own JSON, compared field by field under the mapping in apps/sfkit/src/parity.rs; one \
    peer process per sampled file, our side read once";

fn describe_file(path: &Path) -> Value {
    json!({
        "path": path.to_string_lossy(),
        "bytes": std::fs::metadata(path).map(|m| m.len()).unwrap_or(0),
    })
}

/// Keep a peer's failure text useful without letting it flood the report.
fn summarize_peer_failure(text: &str) -> String {
    let trimmed = text.trim();
    let clipped: String = trimmed.chars().take(400).collect();
    if trimmed.chars().count() > 400 {
        format!("{clipped}…")
    } else if clipped.is_empty() {
        "<no output>".to_string()
    } else {
        clipped
    }
}

fn comparison_row(leg: &str, file: &str, comparison: Comparison) -> Value {
    let disagreements: Vec<Value> = comparison.findings.iter().map(Finding::to_json).collect();
    json!({
        "leg": leg,
        "file": file,
        "status": if comparison.ok() { "ok" } else { "FAIL" },
        "fields": comparison.fields,
        "agreements": comparison.agreements(),
        "disagreement_count": comparison.findings.len(),
        "disagreements": disagreements,
    })
}

/// Write the report under the run directory (never the repository root) and return its path.
fn write_report(ctx: &Context, params: &Value, report: &Value) -> R<PathBuf> {
    let out = params
        .get("out")
        .and_then(Value::as_str)
        .unwrap_or("reports/parity.json");
    let text = serde_json::to_string_pretty(report).map_err(|e| {
        Error::new(ErrorKind::Internal)
            .context("serialise parity report")
            .context(e.to_string())
    })?;
    let run = crate::commands::run_dir_for(ctx, params, "parity")?;
    run.write(out, text.as_bytes())
}

/// A built mount-winner leg: the comparison view plus the archive paths it was built from (the
/// paths the peer is asked to mount, in the same order).
struct MountLeg {
    leg: OurMountLeg,
    pak_paths: Vec<PathBuf>,
}

/// Mount up to `max_mounts` of `paks` (the smallest by size, so the leg is bounded) and resolve
/// up to `max_queries` paths through them.
///
/// The sample's own shadowing is used when it exists: a path that two mounts both hold is
/// preferred as a query, so `shadowed_ordinals` is exercised rather than assumed empty. Query
/// paths are restricted to ASCII-lowercase ones, because path case handling is a separate
/// question this leg does not test (see the "what is not proven" list in the evidence file).
fn build_mount_leg(paks: &[PathBuf], max_mounts: usize, max_queries: usize) -> R<Option<MountLeg>> {
    let mut sized: Vec<(u64, PathBuf)> = paks
        .iter()
        .map(|path| {
            (
                std::fs::metadata(path).map(|m| m.len()).unwrap_or(u64::MAX),
                path.clone(),
            )
        })
        .collect();
    sized.sort();
    sized.truncate(max_mounts);
    if sized.is_empty() {
        return Ok(None);
    }

    let mut vfs = sf_io::vfs::Vfs::new();
    let mut pak_paths: Vec<PathBuf> = Vec::new();
    for (_, path) in &sized {
        let bytes = read_sample(path)?;
        let archive = sf_io::pak::PakArchive::parse(&bytes).map_err(|e| {
            Error::new(ErrorKind::Parse)
                .context(format!("parity: mount leg parse {}", path.display()))
                .context(e.to_string())
        })?;
        let data_base = archive.data_base() as u64;
        // The entry table is handed to the VFS directly so the archive is read once, not twice.
        let entries: Vec<(String, u64, u32, bool)> = archive
            .entries()
            .into_iter()
            .map(|entry| {
                let zlib = archive.looks_zlib(&entry);
                (
                    entry.full_path(),
                    data_base + u64::from(entry.data_offset),
                    entry.file_size,
                    zlib,
                )
            })
            .collect();
        vfs.add_pak_index("", path, entries)?;
        pak_paths.push(path.clone());
    }

    // The peer reports a mount's *ordinal*: the position in the mount list, which is what our
    // mount ids are assigned from in order.
    let positions: BTreeMap<u32, usize> = vfs
        .mounts()
        .iter()
        .enumerate()
        .map(|(index, mount)| (mount.id, index))
        .collect();
    let mounts: Vec<OurMount> = vfs
        .mounts()
        .iter()
        .enumerate()
        .map(|(index, mount)| OurMount {
            ordinal: index,
            path: mount.path().to_string_lossy().into_owned(),
            entry_count: mount.own_entries(),
        })
        .collect();
    let keys_per_mount: Vec<Vec<String>> = vfs.mounts().iter().map(|m| m.keys.clone()).collect();

    let queryable = |name: &str| -> bool {
        name.is_ascii() && name == name.to_ascii_lowercase() && !name.is_empty()
    };
    let mut chosen: Vec<String> = Vec::new();
    if keys_per_mount.len() > 1 {
        if let Some(first) = keys_per_mount.first() {
            for key in first {
                if chosen.len() >= max_queries {
                    break;
                }
                if !queryable(key) {
                    continue;
                }
                let holders = keys_per_mount
                    .iter()
                    .filter(|keys| keys.iter().any(|k| k == key))
                    .count();
                if holders > 1 {
                    chosen.push(key.clone());
                }
            }
        }
    }
    if let Some(last) = keys_per_mount.last() {
        for key in last {
            if chosen.len() >= max_queries {
                break;
            }
            if queryable(key) && !chosen.iter().any(|c| c == key) {
                chosen.push(key.clone());
            }
        }
    }
    chosen.truncate(max_queries);

    let queries: Vec<OurQuery> = chosen
        .iter()
        .map(|path| {
            let resolved = vfs.resolve(path);
            let owner = resolved
                .as_ref()
                .and_then(|r| positions.get(&r.mount_id).copied());
            let shadowed: Vec<usize> = keys_per_mount
                .iter()
                .enumerate()
                .filter(|(_, keys)| keys.iter().any(|k| k == path))
                .map(|(index, _)| index)
                .filter(|index| Some(*index) != owner)
                .collect();
            OurQuery {
                path: path.clone(),
                found: resolved.is_some(),
                owner_ordinal: owner,
                size: resolved.as_ref().and_then(|r| r.stored_len),
                shadowed,
            }
        })
        .collect();

    let label = format!(
        "{} PAK(s) mounted in order; {} query path(s)",
        pak_paths.len(),
        queries.len()
    );
    Ok(Some(MountLeg {
        leg: OurMountLeg {
            label,
            mounts,
            visible_entries: vfs.key_count(),
            queries,
        },
        pak_paths,
    }))
}

/// The ChunkFile extensions the parity sample walks.
const CHUNK_EXTS: &[&str] = &["sav", "map", "set", "atm", "bin", "cff"];

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    // The mesh fixture carries the peer's own nine-digit f32 rendering verbatim, so the values
    // are the bytes under test rather than a hand-trimmed decimal.
    clippy::excessive_precision
)]
mod tests {
    use super::*;

    fn chunk(index: usize, packed_id: u32) -> OurChunk {
        OurChunk {
            index,
            packed_id,
            id: (packed_id & 0xFFFF) as u16,
            subtype: (packed_id >> 16) as u16,
            flags: 1,
            data_size: 100,
            version: 6,
            decompressed_size: 1024,
            compressed: true,
        }
    }

    fn container() -> OurChunkFile {
        OurChunkFile {
            file: "sample.map".to_string(),
            file_bytes: 239_472,
            magic: sf_io::chunkfile::MAGIC,
            version: 3,
            x: 1,
            y: 205,
            pad: 0,
            chunks: vec![chunk(0, 2), chunk(1, 0x1_0006)],
        }
    }

    /// Synthetic peer JSON with the identical numbers is a clean comparison: the positive
    /// control for the comparison itself.
    #[test]
    fn a_matching_peer_report_has_no_findings() {
        let peer = json!({
            "magic": "0xdd72dd12",
            "version": 3,
            "x": 1,
            "y": 205,
            "pad": 0,
            "chunkCount": 2,
            "chunks": [
                {"index":0,"id":2,"packedId":2,"subtype":0,"flags":1,"dataSize":100,
                 "version":6,"decompressedSize":1024,"compressed":true},
                {"index":1,"id":6,"packedId":65542,"subtype":1,"flags":1,"dataSize":100,
                 "version":6,"decompressedSize":1024,"compressed":true}
            ]
        });
        let comparison = compare_chunk_walk(&container(), &peer);
        assert!(comparison.ok(), "{:?}", comparison.findings);
        assert!(comparison.fields > 0);
        assert_eq!(comparison.agreements(), comparison.fields);

        let roundtrip = compare_roundtrip(&container(), "roundtrip ok: 239472 bytes, 2 chunks\n");
        assert!(roundtrip.ok(), "{:?}", roundtrip.findings);
    }

    /// The negative control the task asks for: one field is wrong, and it must be reported with
    /// both values, the field and the file — never normalised away.
    #[test]
    fn a_wrong_peer_field_is_reported_with_both_values() {
        let peer = json!({
            "magic": "0xdd72dd12",
            "version": 3,
            "x": 1,
            "y": 205,
            "pad": 0,
            "chunkCount": 2,
            "chunks": [
                {"index":0,"id":2,"packedId":2,"subtype":0,"flags":1,"dataSize":101,
                 "version":6,"decompressedSize":1024,"compressed":true},
                {"index":1,"id":6,"packedId":65542,"subtype":1,"flags":1,"dataSize":100,
                 "version":6,"decompressedSize":1024,"compressed":true}
            ]
        });
        let comparison = compare_chunk_walk(&container(), &peer);
        assert!(!comparison.ok());
        assert_eq!(comparison.findings.len(), 1, "{:?}", comparison.findings);
        let finding = &comparison.findings[0];
        assert_eq!(finding.field, "chunks[0].dataSize");
        assert_eq!(finding.ours, "100");
        assert_eq!(finding.peer, "101");
        assert_eq!(finding.file, "sample.map");
        assert_eq!(comparison.fields, comparison.agreements() + 1);
    }

    /// A peer that reports a different chunk count and omits the extra rows is caught, not
    /// silently accepted, and the count field itself names the difference.
    #[test]
    fn a_chunk_count_mismatch_and_a_missing_row_are_both_reported() {
        let peer = json!({
            "magic": "0xdd72dd12", "version": 3, "x": 1, "y": 205, "pad": 0,
            "chunkCount": 3,
            "chunks": [
                {"index":0,"id":2,"packedId":2,"subtype":0,"flags":1,"dataSize":100,
                 "version":6,"decompressedSize":1024,"compressed":true},
                {"index":1,"id":6,"packedId":65542,"subtype":1,"flags":1,"dataSize":100,
                 "version":6,"decompressedSize":1024,"compressed":true},
                {"index":2,"id":7,"packedId":7,"subtype":0,"flags":1,"dataSize":1,
                 "version":1,"decompressedSize":1,"compressed":true}
            ]
        });
        let comparison = compare_chunk_walk(&container(), &peer);
        assert!(!comparison.ok());
        let count = comparison
            .findings
            .iter()
            .find(|f| f.field == "chunkCount")
            .expect("the count disagreement must be named");
        assert_eq!(count.ours, "2");
        assert_eq!(count.peer, "3");
    }

    /// A peer that reports a field we do not publish as `<missing>` — the map is explicit, so an
    /// absent field is a finding rather than a pass.
    #[test]
    fn a_missing_peer_field_is_a_finding() {
        let peer = json!({
            "magic": "0xdd72dd12", "version": 3, "x": 1, "y": 205, "pad": 0, "chunkCount": 2,
            "chunks": [
                {"index":0,"id":2,"packedId":2,"subtype":0,"flags":1,
                 "version":6,"decompressedSize":1024,"compressed":true},
                {"index":1,"id":6,"packedId":65542,"subtype":1,"flags":1,"dataSize":100,
                 "version":6,"decompressedSize":1024,"compressed":true}
            ]
        });
        let comparison = compare_chunk_walk(&container(), &peer);
        let finding = comparison
            .findings
            .iter()
            .find(|f| f.field == "chunks[0].dataSize")
            .expect("the missing field must be named");
        assert_eq!(finding.peer, "<missing>");
        assert_eq!(finding.ours, "100");
    }

    #[test]
    fn a_roundtrip_line_of_another_shape_is_a_finding() {
        let roundtrip = compare_roundtrip(&container(), "not a roundtrip line");
        assert!(!roundtrip.ok());
        assert_eq!(roundtrip.findings[0].field, "roundtrip");
    }

    fn pak_entry(index: usize, name: &str) -> OurPakEntry {
        OurPakEntry {
            index,
            name: name.to_string(),
            file_name: name.rsplit('\\').next().unwrap_or(name).to_string(),
            directory: "mesh".to_string(),
            size: 1172,
            stored_hash: 1165,
            hash_matches: true,
            looks_zlib: false,
        }
    }

    #[test]
    fn pak_listing_and_mount_info_compare_by_value() {
        let our = OurPakList {
            file: "sf9.pak".to_string(),
            file_bytes: 278_528,
            entry_count: 2,
            entries: vec![
                pak_entry(0, "mesh\\test_water.msh"),
                pak_entry(1, "mesh\\building_generic_flag.msh"),
            ],
        };
        let peer = json!({
            "entry_count": 2,
            "entries": [
                {"index":0,"name":"mesh\\test_water.msh","file_name":"test_water.msh",
                 "directory":"mesh","size":1172,"stored_name_hash":1165,"hash_matches":true,
                 "compression":"raw"},
                {"index":1,"name":"mesh\\building_generic_flag.msh",
                 "file_name":"building_generic_flag.msh","directory":"mesh","size":1172,
                 "stored_name_hash":1165,"hash_matches":true,"compression":"raw"}
            ]
        });
        assert!(compare_pak_ls(&our, &peer).ok());

        // One name swapped is caught, and the field names the entry.
        let broken = json!({
            "entry_count": 2,
            "entries": [
                {"index":0,"name":"mesh\\other.msh","file_name":"test_water.msh",
                 "directory":"mesh","size":1172,"stored_name_hash":1165,"hash_matches":true,
                 "compression":"raw"},
                {"index":1,"name":"mesh\\building_generic_flag.msh",
                 "file_name":"building_generic_flag.msh","directory":"mesh","size":1172,
                 "stored_name_hash":1165,"hash_matches":true,"compression":"raw"}
            ]
        });
        let comparison = compare_pak_ls(&our, &broken);
        assert_eq!(comparison.findings.len(), 1);
        assert_eq!(comparison.findings[0].field, "entries[0].name");

        let info = OurPakInfo {
            file: "sf9.pak".to_string(),
            version: 4,
            entry_count: 32,
            lookup_seed: 1,
            data_base: 0x5d6,
            total_file_size: 278_528,
            stored_crc: 0x55b7_e564,
            mounted: true,
            gate_kind: 0xFFFF_FFFF,
            zlib_entries: 0,
        };
        let peer_info = json!({
            "layout": "native-v4", "version": 4, "entry_count": 32, "raw_entry_count": 32,
            "root_index": 1, "data_start": "0x000005d6", "declared_size": "0x00044000",
            "zlib_entry_count": 0, "kind": "0xffffffff",
            "checksum": {"verified": true, "stored": "0x55b7e564"}
        });
        assert!(
            compare_pak_mount_info(&info, &peer_info).ok(),
            "{:?}",
            compare_pak_mount_info(&info, &peer_info).findings
        );
        // The hex fields compare by value: a different spelling of the same number is not a
        // finding, a different number is.
        let same_value = json!({
            "layout": "native-v4", "version": 4, "entry_count": 32, "raw_entry_count": 32,
            "root_index": 1, "data_start": "0x5D6", "declared_size": "0x44000",
            "zlib_entry_count": 0, "kind": "0xFFFFFFFF",
            "checksum": {"verified": true, "stored": "0x55B7E564"}
        });
        assert!(compare_pak_mount_info(&info, &same_value).ok());
        let wrong_crc = json!({
            "layout": "native-v4", "version": 4, "entry_count": 32, "raw_entry_count": 32,
            "root_index": 1, "data_start": "0x000005d6", "declared_size": "0x00044000",
            "zlib_entry_count": 0, "kind": "0xffffffff",
            "checksum": {"verified": false, "stored": "0x55b7e565"}
        });
        let comparison = compare_pak_mount_info(&info, &wrong_crc);
        let fields: Vec<&str> = comparison
            .findings
            .iter()
            .map(|f| f.field.as_str())
            .collect();
        assert!(fields.contains(&"checksum.verified"), "{fields:?}");
        assert!(fields.contains(&"checksum.stored"), "{fields:?}");
    }

    /// The mount-winner comparison, including the shadowed-ordinal list: the peer's "last mount
    /// wins" rule is the one our VFS implements, and both values are compared.
    #[test]
    fn mount_winners_and_shadowing_are_compared() {
        let leg = OurMountLeg {
            label: "2 PAK(s) mounted in order; 1 query path(s)".to_string(),
            mounts: vec![
                OurMount {
                    ordinal: 0,
                    path: "sf26.pak".to_string(),
                    entry_count: 20,
                },
                OurMount {
                    ordinal: 1,
                    path: "sf36.pak".to_string(),
                    entry_count: 20,
                },
            ],
            visible_entries: 20,
            queries: vec![OurQuery {
                path: "sound\\speech\\cutmechlangodw001.mp3".to_string(),
                found: true,
                owner_ordinal: Some(1),
                size: Some(76487),
                shadowed: vec![0],
            }],
        };
        let peer = json!({
            "mounts": [
                {"ordinal":0,"kind":"pak","source":"sf26.pak","entry_count":20},
                {"ordinal":1,"kind":"pak","source":"sf36.pak","entry_count":20}
            ],
            "visible_entries": 20,
            "paths": [
                {"path":"sound\\speech\\cutmechlangodw001.mp3","found":true,"size":76487,
                 "owner":{"ordinal":1,"stored_path":"sound/speech/cutmechlangodw001.mp3"},
                 "shadowed_ordinals":[0]}
            ]
        });
        assert!(compare_vfs_mounts(&leg, &peer).ok());

        // Our VFS claiming the first mount wins is a defect and must be named.
        let mut ours = leg.clone();
        ours.queries[0].owner_ordinal = Some(0);
        ours.queries[0].shadowed = vec![1];
        let comparison = compare_vfs_mounts(&ours, &peer);
        let fields: Vec<&str> = comparison
            .findings
            .iter()
            .map(|f| f.field.as_str())
            .collect();
        assert!(
            fields.iter().any(|f| f.ends_with(".owner.ordinal")),
            "{fields:?}"
        );
        assert!(
            fields.iter().any(|f| f.ends_with(".shadowed_ordinals")),
            "{fields:?}"
        );
    }

    /// A mesh view built by hand, with the numbers `sfconv mesh info` reports for
    /// `mesh\ball.msb` at the pinned revision.
    fn mesh() -> OurMesh {
        OurMesh {
            file: "mesh/ball.msb".to_string(),
            file_bytes: 422,
            submesh_count: 1,
            vertex_count: 102,
            triangle_count: 80,
            bounds_min: [-0.955_856_979, -0.988_116_98, -1.0],
            bounds_max: [0.946_255_982, 1.011_883_02, 1.0],
            submeshes: vec![OurSubMesh {
                index: 0,
                vertex_count: 102,
                triangle_count: 80,
                material_name: Some("glow".to_string()),
                material_block_bytes: 206,
            }],
        }
    }

    fn mesh_peer() -> Value {
        json!({
            "submesh_count": 1,
            "vertex_count": 102,
            "triangle_count": 80,
            "bounds": {
                "minimum": [-0.955856979, -0.98811698, -1],
                "maximum": [0.946255982, 1.01188302, 1]
            },
            "submeshes": [
                {"index":0,"vertex_count":102,"triangle_count":80,
                 "material_name":"glow","material_name_status":"extracted",
                 "material_block_bytes":206}
            ]
        })
    }

    /// The mesh leg's positive control: identical numbers are a clean comparison, and the field
    /// count is the declared mapping (3 totals + 6 bounds + 5 per submesh).
    #[test]
    fn a_matching_mesh_report_has_no_findings() {
        let comparison = compare_mesh_info(&mesh(), &mesh_peer());
        assert!(comparison.ok(), "{:?}", comparison.findings);
        assert_eq!(comparison.fields, 14);
        assert_eq!(comparison.agreements(), comparison.fields);
    }

    /// The mesh leg's seeded difference: one triangle count and one material name are wrong, and
    /// both must be reported with the file, the field and both values.
    #[test]
    fn a_seeded_mesh_difference_is_reported_with_both_values() {
        let mut peer = mesh_peer();
        peer["submeshes"][0]["triangle_count"] = json!(81);
        peer["submeshes"][0]["material_name"] = json!("water");
        let comparison = compare_mesh_info(&mesh(), &peer);
        assert!(!comparison.ok());
        assert_eq!(comparison.findings.len(), 2, "{:?}", comparison.findings);
        let triangles = comparison
            .findings
            .iter()
            .find(|f| f.field == "submeshes[0].triangle_count")
            .expect("the triangle-count difference must be named");
        assert_eq!(triangles.file, "mesh/ball.msb");
        assert_eq!(triangles.ours, "80");
        assert_eq!(triangles.peer, "81");
        let material = comparison
            .findings
            .iter()
            .find(|f| f.field == "submeshes[0].material_name")
            .expect("the material-name difference must be named");
        assert_eq!(material.ours, "glow");
        assert_eq!(material.peer, "water");
    }

    /// A bound that differs in the last f32 digit is still a difference: the comparison is exact
    /// in the source's own precision, not a tolerance that could hide a wrong trailer read.
    #[test]
    fn a_mesh_bounds_difference_is_reported_by_axis() {
        let mut peer = mesh_peer();
        peer["bounds"]["maximum"][1] = json!(1.011_884_0);
        let comparison = compare_mesh_info(&mesh(), &peer);
        assert_eq!(comparison.findings.len(), 1, "{:?}", comparison.findings);
        assert_eq!(comparison.findings[0].field, "bounds.maximum[1]");
        assert_eq!(comparison.findings[0].peer, "1.011883974");
    }

    /// A peer that reports more submeshes than we read is a finding, not an ignored tail.
    #[test]
    fn an_extra_peer_submesh_is_reported() {
        let mut peer = mesh_peer();
        peer["submeshes"]
            .as_array_mut()
            .expect("array")
            .push(json!({"index":1,"vertex_count":1,"triangle_count":1,
                         "material_name":"glow","material_block_bytes":206}));
        let comparison = compare_mesh_info(&mesh(), &peer);
        assert_eq!(comparison.findings.len(), 1, "{:?}", comparison.findings);
        assert_eq!(comparison.findings[0].field, "submeshes[1]");
        assert_eq!(comparison.findings[0].peer, "<missing>");
    }

    /// The mesh sample spans the sorted list instead of taking one directory: the first and the
    /// last are reachable at a stride, and a repeated run selects the same files.
    #[test]
    fn the_mesh_sample_is_strided_and_reproducible() {
        let paths: Vec<PathBuf> = (0..100)
            .map(|i| PathBuf::from(format!("m{i:03}.msb")))
            .collect();
        let sample = stride_sample(paths.clone(), 10);
        assert_eq!(sample.len(), 10);
        assert_eq!(sample.first(), paths.first());
        assert_eq!(sample.last(), paths.get(90));
        assert_eq!(sample, stride_sample(paths.clone(), 10));

        // A limit at or above the population is the whole list; zero is nothing.
        assert_eq!(stride_sample(paths.clone(), 100).len(), 100);
        assert!(stride_sample(paths, 0).is_empty());
    }

    /// Peer discovery prefers the newest build, and the pin is the binary's own bytes.
    #[test]
    fn peer_discovery_prefers_the_newest_build_and_pins_it() {
        let root = std::env::temp_dir().join(format!("sf-parity-peers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let now = std::time::SystemTime::now();
        for (build, tool, content, age_secs) in [
            ("older", "sfchunk", "old", 600u64),
            ("newer", "sfchunk", "new", 0u64),
            ("older", "sfvfs", "vfs-old", 600u64),
            ("newer", "sfvfs", "vfs-new", 0u64),
            ("older", "sfconv", "conv-old", 600u64),
            ("newer", "sfconv", "conv-new", 0u64),
        ] {
            let dir = root
                .join(build)
                .join("tools")
                .join("cpp")
                .join(tool)
                .join("Release");
            std::fs::create_dir_all(&dir).expect("create layout");
            let peer = dir.join(format!("{tool}.exe"));
            std::fs::write(&peer, content).expect("write peer");
            // Distinct mtimes, so "newest wins" is a measurement and not a coincidence of
            // filesystem granularity; the tie-break by path still keeps a run reproducible.
            let stamp = now
                .checked_sub(std::time::Duration::from_secs(age_secs))
                .unwrap_or(now);
            let file = std::fs::OpenOptions::new()
                .write(true)
                .open(&peer)
                .expect("open peer");
            file.set_modified(stamp).expect("set mtime");
        }

        let search = find_peers(&root).expect("search");
        assert_eq!(search.strategy, "layout");
        assert_eq!(search.candidates.get("sfchunk").copied(), Some(2));
        assert_eq!(search.candidates.get("sfvfs").copied(), Some(2));
        let sfchunk = search.get("sfchunk").expect("sfchunk found");
        assert!(
            sfchunk.path.to_string_lossy().contains("newer"),
            "the newest build must win: {}",
            sfchunk.path.display()
        );
        assert_eq!(
            sfchunk.size,
            std::fs::metadata(&sfchunk.path).unwrap().len()
        );
        assert_eq!(sfchunk.sha256.len(), 64);
        // The pin is the file's real digest, not a placeholder.
        let bytes = std::fs::read(&sfchunk.path).unwrap();
        assert_eq!(sfchunk.sha256, sha256_hex(&bytes));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_missing_peer_root_is_an_empty_search_not_an_error() {
        let root = std::env::temp_dir().join(format!("sf-parity-absent-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let search = find_peers(&root).expect("an absent root is not an Io failure");
        assert_eq!(search.strategy, "none");
        assert!(search.get("sfchunk").is_none());
        assert!(search.get("sfvfs").is_none());
    }
}
