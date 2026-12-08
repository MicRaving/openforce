// SPDX-License-Identifier: GPL-3.0-or-later
//! The `.bsi` reader — the **local bone-palette sidecar** of `skinning\*.msb`
//! (`docs/FORMATS.md` §9). It is what turns the four local bone-index bytes at vertex `+0x24`
//! into skeleton bone ids.
//!
//! ```text
//! file    [u32 submeshCount][u32 unknown_1][u32 firstPaletteLen][firstPaletteLen × u32]
//!         for submesh 1 .. submeshCount-1:
//!             [u32 prefix][u32 mapLen][mapLen × u32]
//! ```
//!
//! # What is established, and by what
//!
//! The `[RW]` description gives the shape but not the byte positions, and it describes a record as
//! `{unknown prefix, local-index map, unknown suffix}`. Re-derived from the corpus bytes, the
//! closure arithmetic has room for only **two** words of overhead per later record, not three:
//!
//! ```text
//! 12 + 4·firstPaletteLen + Σ(8 + 4·mapLen)      == the file size, in 781 / 781 pairs
//! ```
//!
//! Under that reading the whole corpus closes, and every `mapLen` equals `1 + (the maximum local
//! bone index across all four `+0x24` bytes of the paired submesh, zero-weight slots included)` —
//! the rule `[RW]` states, here reproduced by this project's own measurement. The **prefix** word is
//! opaque: it is `0` for the first palette (the word the `[RW]` reading calls `unknown_1`) and takes
//! the values 0..7 for later submeshes, with no relationship to the submesh ordinal this
//! workpackage could find. Both are carried, never interpreted.
//!
//! # The two equivalent readings, and why we keep the `[RW]` one
//!
//! The bytes admit two descriptions that consume exactly the same span:
//!
//! * this module's: a three-word file header `{submeshCount, unknown_1, firstPaletteLen}`, then the
//!   first palette, then `{prefix, mapLen, map}` per remaining submesh;
//! * a uniform one: a one-word file header, then `{prefix, mapLen, map}` for *every* submesh, in
//!   which `unknown_1` is simply the first record's prefix (always `0`).
//!
//! They cannot be told apart from the bytes, because the first prefix is `0` in all 781 files. We
//! keep the first shape because it is the one the knowledge base documents.
//!
//! # Measured populations (781 paired files)
//!
//! | measurement | value |
//! |---|---:|
//! | paired `.bsi` / `.msb` stems | 781 |
//! | submeshes | 3,102 |
//! | paired-mesh vertices | 626,663 |
//! | influences (non-zero weight slots) | 934,488 |
//! | map entries across every palette | 47,111 |
//!
//! The first four are the knowledge base's own numbers and are re-measured here; the fifth is this
//! workpackage's own arithmetic.

use serde::{Deserialize, Serialize};
use sf_core::error::{Error, ErrorKind, R};
use sf_io::Cursor;
use std::path::{Path, PathBuf};

use crate::msb::MsbDocument;

/// The engine's own bone limit. The only bone-related string the game binary carries is
/// `Error: Maximal 256 bones allowed for animated mesh computation`, so a palette longer than this
/// is refused rather than trimmed.
pub const MAX_BONES: usize = 256;

/// `[u32 submeshCount][u32 unknown_1][u32 firstPaletteLen]`.
pub const BSI_HEADER_SIZE: usize = 12;
/// `[u32 prefix][u32 mapLen]`.
pub const BSI_RECORD_HEADER_SIZE: usize = 8;
/// One word of a palette or a map.
pub const BSI_WORD_SIZE: usize = 4;

/// A parsed `.bsi` sidecar.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BsiDocument {
    /// How many submeshes the paired `.msb` has.
    pub submesh_count: u32,
    /// The word that follows the count. `0` in all 781 files; unknown.
    pub unknown_1: u32,
    /// The first palette — submesh 0's local-index map. Its length is header-counted and equals
    /// `1 + (the maximum local bone index of submesh 0)`.
    pub first_palette: Vec<u32>,
    /// One record per remaining submesh, in submesh order.
    pub records: Vec<BsiRecord>,
}

impl BsiDocument {
    /// Parse a `.bsi` image. Every failure names the offset and the reason.
    pub fn parse(bytes: &[u8]) -> R<BsiDocument> {
        let mut cur = Cursor::new(bytes);
        let submesh_count = cur
            .u32()
            .map_err(|e| e.context("bsi submesh count").context(file_size(bytes)))?;
        let unknown_1 = cur.u32().map_err(|e| {
            e.context("bsi unknown_1")
                .context("after the submesh count")
        })?;
        let first_len = cur.u32().map_err(|e| {
            e.context("bsi first palette length")
                .context("after unknown_1")
        })?;

        // Every submesh costs at least its record header, so the file cannot hold more than this.
        let room = bytes
            .len()
            .saturating_sub(BSI_HEADER_SIZE)
            .saturating_div(BSI_RECORD_HEADER_SIZE);
        if submesh_count as usize > room {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "bsi declares {submesh_count} submeshes but a {}-byte file cannot hold more than \
                 {room} (a later record costs at least {BSI_RECORD_HEADER_SIZE} bytes)",
                bytes.len()
            )));
        }

        let first_palette = read_words(&mut cur, first_len as usize, "first palette")?;
        // The first palette is submesh 0's map, so it obeys the same bone limit.
        if first_palette.len() > MAX_BONES {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "bsi first palette has {} entries, over the {MAX_BONES} bones the engine allows for \
                 animated mesh computation",
                first_palette.len()
            )));
        }

        let mut records: Vec<BsiRecord> = Vec::new();
        let later = (submesh_count as usize).saturating_sub(1);
        for r in 0..later {
            let at = cur.position();
            let prefix = cur.u32().map_err(|e| {
                e.context(format!(
                    "bsi submesh {} prefix at offset 0x{at:x}",
                    r.saturating_add(1)
                ))
            })?;
            let map_len = cur.u32().map_err(|e| {
                e.context(format!(
                    "bsi submesh {} map length at offset 0x{at:x}",
                    r.saturating_add(1)
                ))
            })?;
            if map_len as usize > MAX_BONES {
                return Err(Error::new(ErrorKind::Limit).context(format!(
                    "bsi submesh {} declares a {map_len}-entry palette, over the {MAX_BONES} bones \
                     the engine allows for animated mesh computation",
                    r.saturating_add(1)
                )));
            }
            let map = read_words(&mut cur, map_len as usize, "local-index map")?;
            records.push(BsiRecord { prefix, map });
        }
        if !cur.at_end() {
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "bsi has {} trailing bytes after the last record",
                cur.remaining()
            )));
        }
        Ok(BsiDocument {
            submesh_count,
            unknown_1,
            first_palette,
            records,
        })
    }

    /// Parse from disk.
    pub fn load(path: &std::path::Path) -> R<BsiDocument> {
        let bytes = std::fs::read(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read {}", path.display()))
                .context(e.to_string())
        })?;
        Self::parse(&bytes)
    }

    /// Re-encode the document. Byte-stable: `write(parse(file)) == file`.
    pub fn write(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.encoded_len());
        out.extend_from_slice(&self.submesh_count.to_le_bytes());
        out.extend_from_slice(&self.unknown_1.to_le_bytes());
        put_u32(&mut out, self.first_palette.len());
        for w in &self.first_palette {
            out.extend_from_slice(&w.to_le_bytes());
        }
        for record in &self.records {
            out.extend_from_slice(&record.prefix.to_le_bytes());
            put_u32(&mut out, record.map.len());
            for w in &record.map {
                out.extend_from_slice(&w.to_le_bytes());
            }
        }
        out
    }

    /// The byte length [`BsiDocument::write`] will produce — the closure arithmetic.
    pub fn encoded_len(&self) -> usize {
        let mut n = BSI_HEADER_SIZE.saturating_add(self.first_palette.len() * BSI_WORD_SIZE);
        for record in &self.records {
            n = n.saturating_add(BSI_RECORD_HEADER_SIZE);
            n = n.saturating_add(record.map.len() * BSI_WORD_SIZE);
        }
        n
    }

    /// The number of submeshes this sidecar describes.
    pub fn submesh_count(&self) -> usize {
        self.submesh_count as usize
    }

    /// The map length of one submesh (`0` for an out-of-range index).
    pub fn map_len(&self, submesh: usize) -> usize {
        if submesh == 0 {
            return self.first_palette.len();
        }
        self.records
            .get(submesh.saturating_sub(1))
            .map(|r| r.map.len())
            .unwrap_or(0)
    }

    /// Every submesh's map length, in submesh order.
    pub fn map_lengths(&self) -> Vec<usize> {
        (0..self.submesh_count()).map(|s| self.map_len(s)).collect()
    }

    /// Every bone id the palette names, sorted and deduplicated.
    ///
    /// The palette is a **local-index map**: local index → bone id. The ids are the *rig
    /// file's own* bone indices — measured over the corpus's 781 paired `.bor` / `.bsi`
    /// files, every id is an index of the rig's bone list (see
    /// [`crate::census::bone_palette_census`]). The ids are therefore not an arbitrary
    /// numbering: they say which bone of the model the mesh's influences point at.
    pub fn bone_ids(&self) -> Vec<u32> {
        let mut ids: Vec<u32> = self.first_palette.clone();
        for record in &self.records {
            ids.extend(record.map.iter().copied());
        }
        ids.sort_unstable();
        ids.dedup();
        ids
    }

    /// One submesh's local-index map.
    pub fn map(&self, submesh: usize) -> Option<&[u32]> {
        if submesh == 0 {
            return Some(&self.first_palette);
        }
        self.records
            .get(submesh.saturating_sub(1))
            .map(|r| r.map.as_slice())
    }

    /// The number of map entries across every palette.
    pub fn total_map_entries(&self) -> usize {
        self.first_palette.len() + self.records.iter().map(|r| r.map.len()).sum::<usize>()
    }

    /// The hard invariants, as messages. An empty `Vec` means [`BsiDocument::validate`] passes.
    pub fn audit(&self) -> Vec<String> {
        let mut errors = Vec::new();
        if self.submesh_count() == 0 {
            errors.push("submesh count is 0".to_string());
        }
        if self.submesh_count() != self.records.len().saturating_add(1) {
            errors.push(format!(
                "submesh count {} does not match {} later records plus the first palette",
                self.submesh_count(),
                self.records.len()
            ));
        }
        for (s, &len) in self.map_lengths().iter().enumerate() {
            if len > MAX_BONES {
                errors.push(format!(
                    "submesh {s}: a {len}-entry palette exceeds the {MAX_BONES}-bone limit"
                ));
            }
            if self.map(s).is_none() {
                errors.push(format!("submesh {s}: no map"));
            }
        }
        errors
    }

    /// The hard invariants.
    pub fn validate(&self) -> Result<(), Vec<String>> {
        let errors = self.audit();
        if errors.is_empty() {
            Ok(())
        } else {
            Err(errors)
        }
    }
}

/// One later submesh's record: the opaque prefix and its local-index map.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct BsiRecord {
    /// Opaque. `0..7` over the corpus; its meaning is unknown (`[RW]` calls it the prefix).
    pub prefix: u32,
    /// The local-index map: local index → skeleton bone id.
    pub map: Vec<u32>,
}

/// Read `count` little-endian `u32`s, bounding the count against the payload before allocating.
fn read_words(cur: &mut Cursor<'_>, count: usize, what: &str) -> R<Vec<u32>> {
    let need = count.saturating_mul(BSI_WORD_SIZE);
    if need > cur.remaining() {
        return Err(Error::new(ErrorKind::Parse).context(format!(
            "bsi {what} declares {count} entries, needing {need} bytes, but only {} remain",
            cur.remaining()
        )));
    }
    let mut out: Vec<u32> = Vec::with_capacity(count);
    for _ in 0..count {
        out.push(cur.u32()?);
    }
    Ok(out)
}

fn file_size(bytes: &[u8]) -> String {
    format!("{}-byte file", bytes.len())
}

fn put_u32(out: &mut Vec<u8>, n: usize) {
    let v = u32::try_from(n).unwrap_or(u32::MAX);
    out.extend_from_slice(&v.to_le_bytes());
}

// ---------------------------------------------------------------------------
// Pairing with `skinning\*.msb`
// ---------------------------------------------------------------------------

/// Every `.bsi` in `dir` paired with the same-stem `.msb`, with the closure measured per pair.
///
/// The walk matches by **stem**, which is the only identity a `.bsi` has: it stores no name and no
/// id of its own. A `.bsi` with no same-stem `.msb` — or the reverse — is reported, never silently
/// dropped.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct SkinPairing {
    /// The pairs, in stem order.
    pub pairs: Vec<SkinPair>,
    /// `.bsi` files with no same-stem `.msb`.
    pub unpaired_bsi: Vec<PathBuf>,
    /// `.msb` files with no same-stem `.bsi`.
    pub unpaired_msb: Vec<PathBuf>,
    /// Stems that appear more than once — an ambiguity, reported rather than resolved.
    pub duplicate_stems: Vec<String>,
}

impl SkinPairing {
    /// Walk a `skinning` directory (or a single `.bsi` file) and pair by stem.
    pub fn walk(dir: &Path) -> SkinPairing {
        let mut bsi: Vec<(String, PathBuf)> = Vec::new();
        let mut msb: Vec<(String, PathBuf)> = Vec::new();
        collect(dir, "bsi", &mut bsi);
        collect(dir, "msb", &mut msb);
        bsi.sort();
        msb.sort();

        let mut out = SkinPairing::default();
        for (stem, path) in &bsi {
            let matches: Vec<&PathBuf> = msb
                .iter()
                .filter(|(s, _)| s == stem)
                .map(|(_, p)| p)
                .collect();
            match matches.as_slice() {
                [] => out.unpaired_bsi.push(path.clone()),
                [msb_path] => out.pairs.push(measure_pair(stem, path, msb_path)),
                _ => out.duplicate_stems.push(stem.clone()),
            }
        }
        for (stem, path) in &msb {
            if !bsi.iter().any(|(s, _)| s == stem) {
                out.unpaired_msb.push(path.clone());
            }
        }
        out.duplicate_stems.sort();
        out.duplicate_stems.dedup();
        out.pairs.sort_by(|a, b| a.stem.cmp(&b.stem));
        out
    }

    /// The number of pairs.
    pub fn paired(&self) -> usize {
        self.pairs.len()
    }

    /// The number of pairs whose closure holds.
    pub fn closed(&self) -> usize {
        self.pairs.iter().filter(|p| p.closure_ok).count()
    }

    /// No unpaired file, no duplicate stem, no failed pair.
    pub fn ok(&self) -> bool {
        self.unpaired_bsi.is_empty()
            && self.unpaired_msb.is_empty()
            && self.duplicate_stems.is_empty()
            && self.pairs.iter().all(|p| p.failure.is_none())
    }

    /// Submeshes across every pair.
    pub fn submeshes(&self) -> usize {
        self.pairs.iter().map(|p| p.submesh_count).sum()
    }

    /// Mesh vertices across every pair.
    pub fn vertices(&self) -> usize {
        self.pairs.iter().map(|p| p.vertex_count).sum()
    }

    /// Map entries across every pair.
    pub fn map_entries(&self) -> usize {
        self.pairs
            .iter()
            .map(|p| p.map_lengths.iter().sum::<usize>())
            .sum()
    }

    /// Non-zero weight slots across every pair — the influence count.
    pub fn influences(&self) -> usize {
        self.pairs.iter().map(|p| p.influences).sum()
    }

    /// Every pair's failure message.
    pub fn failures(&self) -> Vec<String> {
        self.pairs
            .iter()
            .filter_map(|p| p.failure.clone())
            .collect()
    }
}

/// A paired `.bsi` sidecar and `.msb` mesh, with the closure measured.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct SkinPair {
    /// The stem the pair shares.
    pub stem: String,
    /// Where the sidecar came from.
    pub bsi_path: PathBuf,
    /// Where the mesh came from.
    pub msb_path: PathBuf,
    /// How many submeshes the mesh has.
    pub submesh_count: usize,
    /// How many vertices the mesh has, across every submesh.
    pub vertex_count: usize,
    /// The sidecar's map lengths, one per submesh, in order.
    pub map_lengths: Vec<usize>,
    /// `1 + (the maximum local bone index the mesh uses)`, recomputed per submesh from `+0x24`.
    pub required_lengths: Vec<usize>,
    /// Every local bone index byte of the mesh is below its submesh's map length.
    pub indices_in_range: bool,
    /// Non-zero skin-weight slots over the whole mesh — the influence count.
    pub influences: usize,
    /// Non-zero local bone-index slots over the whole mesh.
    pub used_local_indices: usize,
    /// `true` when every submesh closes.
    pub closure_ok: bool,
    /// Why the pair failed; `None` when clean.
    pub failure: Option<String>,
}

/// Measure one pair. A parse failure on either side is recorded, not swallowed.
fn measure_pair(stem: &str, bsi_path: &Path, msb_path: &Path) -> SkinPair {
    let bsi = match read_bsi(bsi_path) {
        Ok(doc) => doc,
        Err(msg) => return failed_pair(stem, bsi_path, msb_path, msg),
    };
    let mesh = match read_msb(msb_path) {
        Ok(doc) => doc,
        Err(msg) => return failed_pair(stem, bsi_path, msb_path, msg),
    };

    let submesh_count = mesh.submesh_count();
    let vertex_count = mesh.vertex_count();
    let mut required_lengths = Vec::with_capacity(submesh_count);
    let mut indices_in_range = true;
    let mut influences = 0usize;
    let mut used_local_indices = 0usize;
    for submesh in &mesh.submeshes {
        let mut max_local = 0u8;
        for vertex in &submesh.vertices {
            for (slot, &bone) in vertex.bone_indices.iter().enumerate() {
                if vertex.weights.get(slot).copied().unwrap_or(0) != 0 {
                    influences = influences.saturating_add(1);
                }
                if bone != 0 {
                    used_local_indices = used_local_indices.saturating_add(1);
                }
                max_local = max_local.max(bone);
            }
        }
        required_lengths.push(usize::from(max_local).saturating_add(1));
    }

    let map_lengths = bsi.map_lengths();
    let mut failure = None;
    if map_lengths.len() != submesh_count {
        failure = Some(format!(
            "{stem}: the sidecar describes {} submeshes but the mesh has {submesh_count}",
            map_lengths.len()
        ));
    } else {
        for (s, (&have, &need)) in map_lengths.iter().zip(required_lengths.iter()).enumerate() {
            if have != need {
                failure = Some(format!(
                    "{stem}: submesh {s} palette has {have} entries but the mesh's local bone \
                     indices need {need}"
                ));
                break;
            }
            if have > MAX_BONES {
                failure = Some(format!(
                    "{stem}: submesh {s} palette has {have} entries, over the {MAX_BONES}-bone \
                     limit"
                ));
                break;
            }
            // With the closure holding this is guaranteed, but it is checked rather than assumed:
            // a local index at or past its palette length cannot be resolved.
            if let Some(submesh) = mesh.submeshes.get(s) {
                for vertex in &submesh.vertices {
                    for &bone in &vertex.bone_indices {
                        if usize::from(bone) >= have {
                            indices_in_range = false;
                        }
                    }
                }
            }
        }
    }
    if !indices_in_range && failure.is_none() {
        failure = Some(format!(
            "{stem}: a local bone index is at or past its submesh's palette length"
        ));
    }
    SkinPair {
        stem: stem.to_string(),
        bsi_path: bsi_path.to_path_buf(),
        msb_path: msb_path.to_path_buf(),
        submesh_count,
        vertex_count,
        map_lengths,
        required_lengths,
        indices_in_range,
        influences,
        used_local_indices,
        closure_ok: failure.is_none(),
        failure,
    }
}

fn failed_pair(stem: &str, bsi_path: &Path, msb_path: &Path, msg: String) -> SkinPair {
    SkinPair {
        stem: stem.to_string(),
        bsi_path: bsi_path.to_path_buf(),
        msb_path: msb_path.to_path_buf(),
        submesh_count: 0,
        vertex_count: 0,
        map_lengths: Vec::new(),
        required_lengths: Vec::new(),
        indices_in_range: false,
        influences: 0,
        used_local_indices: 0,
        closure_ok: false,
        failure: Some(msg),
    }
}

fn read_bsi(path: &Path) -> Result<BsiDocument, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    BsiDocument::parse(&bytes).map_err(|e| format!("parse {}: {e}", path.display()))
}

fn read_msb(path: &Path) -> Result<MsbDocument, String> {
    let bytes = std::fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    MsbDocument::parse(&bytes).map_err(|e| format!("parse {}: {e}", path.display()))
}

/// Recursively collect `dir`'s files with `ext`, as `(stem, path)`.
fn collect(dir: &Path, ext: &str, out: &mut Vec<(String, PathBuf)>) {
    if dir.is_file() {
        if has_extension(dir, ext) {
            out.push((stem_of(dir), dir.to_path_buf()));
        }
        return;
    }
    walk(dir, ext, out, 0);
}

fn walk(dir: &Path, ext: &str, out: &mut Vec<(String, PathBuf)>, depth: usize) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else {
            continue;
        };
        if ft.is_dir() {
            walk(&path, ext, out, depth.saturating_add(1));
        } else if ft.is_file() && has_extension(&path, ext) {
            out.push((stem_of(&path), path));
        }
    }
}

fn has_extension(path: &Path, ext: &str) -> bool {
    path.extension()
        .map(|e| e.eq_ignore_ascii_case(ext))
        .unwrap_or(false)
}

/// The file stem, lower-cased because Windows paths are case-insensitive.
fn stem_of(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default()
}
