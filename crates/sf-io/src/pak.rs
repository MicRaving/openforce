// SPDX-License-Identifier: GPL-3.0-or-later
//! WP-02b — the PAK archive (`MASSIVE PAKFILE V 4.0`). Owned by the WP-02b work package.
//!
//! The spec this module implements is `docs/FORMATS.md` §7. That section is the authority;
//! its `0x5C` entry-table layout was **re-verified byte-for-byte here on `sf27.pak`** and the
//! whole native v4 corpus (23 archives, 59,587 entries, `D:\spellforce_reconstruction\
//! game_data\gamefiles_shard\pak\*.pak`). The parent document's `0x60` layout is **refuted**
//! and is deliberately not implemented.
//!
//! # Layout (little-endian, recovered and byte-verified)
//!
//! ```text
//! +0x00 u32 version (=4)            +0x04 "MASSIVE PAKFILE V 4.0\r\n" (23 B)   +0x1B 5 B zero
//! +0x20 .. 0x5B  header metadata
//! +0x44 u32 mount-gate kind selector (0xFFFFFFFF = wildcard in every shipped archive)
//! +0x48 u32 CRC-32 mount gate        (reflected 0xEDB88320, seed 0xFFFFFFFF, NO final xor,
//!                                     stored; covers header[0x00..0x5C) with 0x48 forced to
//!                                     0xFFFFFFFF, then the entry table, then the name list)
//! +0x4C u32 entryCount
//! +0x50 u32 binary-search seed       (consumed by the original's lookup; stored here)
//! +0x54 u32 data-area offset         (== name-table end; recovered here, 23/23 vs a scan)
//! +0x58 u32 totalFileSize
//! +0x5C entry table, entryCount × 16 B:
//!         { u32 fileSize, u32 relativeDataOffset, u32 filenameOffset, u32 directoryOffset }
//!         the two name offsets are RELATIVE to the name-table base; the top byte is a
//!         per-directory tag / "open" flag (kept visible, masked off with 0x00FFFFFF).
//!
//! name-table base = 0x5C + entryCount·16   (== data-area offset at end of the packed names)
//!   file-name entry  = [u16 stored hash, BIG-ENDIAN] + REVERSED, NUL-terminated name
//!   directory entry  = REVERSED, NUL-terminated name (NO hash prefix; may contain '\' and
//!                      bytes ≥ 0x80 — Windows-1252)
//! a file's logical path = dir + '\' + name
//! data follows the name list; file bytes at data-area offset + relativeDataOffset, fileSize bytes
//! ```
//!
//! # Facts fixed by this module (see `evidence/wave-02b-report.md`)
//!
//! * **Stored name hash.** For each entry `h = 0; for byte in (dir + '\' + name) in natural
//!   byte order { h = h·0x1F + (u16)(i8)byte }; h &= 0xFFFF`. The packer widened a *signed*
//!   char, so a byte ≥ 0x80 contributes `0xFF00|byte`. The stored two bytes hold `h`
//!   **big-endian**. This reproduces **59,587/59,587** corpus entries; the unsigned form gives
//!   59,575/59,587 (the 12 German filenames such as `…fußball.lua`).
//! * **Compression.** every corpus entry is **raw**; this reader never inflates.
//! * **Determinism.** the archive borrows its input; nothing is reordered or rewritten, so
//!   unknown header bytes (`docs/FORMATS.md` §7 "Open": metadata `0x40`, the offset tag byte,
//!   `field 0x54` semantics) are preserved verbatim for a future writer (§4.3).

use sf_core::error::{Error, ErrorKind, R};

// --- fixed offsets and sizes (byte-verified on sf27.pak and the 23-archive corpus) ------------
const OFF_VERSION: usize = 0x00;
const OFF_MAGIC: usize = 0x04;
const MAGIC_LEN: usize = 23;
const OFF_GATE_KIND: usize = 0x44;
const OFF_CRC: usize = 0x48;
const OFF_COUNT: usize = 0x4C;
const OFF_SEED: usize = 0x50;
const OFF_DATA_AREA: usize = 0x54; // name-table end / data-area start (recovered meaning)
const OFF_TOTAL: usize = 0x58;
const OFF_ENTRY_TABLE: usize = 0x5C; // == HEADER_LEN; where the entry table begins
const HEADER_LEN: usize = 0x5C; // == entry-table start
const ENTRY_LEN: usize = 16;
const OFFSET_MASK: u32 = 0x00FF_FFFF; // low 24 bits = name offset; top byte = dir tag (kept)
const GATE_WILDCARD: u32 = 0xFFFF_FFFF;
const PATH_SEP: u8 = b'\\';
const EXPECTED_VERSION: u32 = 4;

/// The 23-byte container signature.
const MAGIC: &[u8; MAGIC_LEN] = b"MASSIVE PAKFILE V 4.0\r\n";

// --- little non-panicking primitive readers --------------------------------------------------
// The crate lint policy (`AGENTS.md`, rule "No panics on input") forbids indexing and unwrapping in shipped
// code, so every read goes through `slice::get` and returns `Option`/`Result`.

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..at.checked_add(4)?)?;
    let mut arr = [0u8; 4];
    for (dst, src) in arr.iter_mut().zip(four.iter()) {
        *dst = *src;
    }
    Some(u32::from_le_bytes(arr))
}

fn be16(bytes: &[u8], at: usize) -> Option<u16> {
    let two = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_be_bytes([
        two.first().copied()?,
        two.get(1).copied()?,
    ]))
}

/// Saturating `u64 -> usize`. Offsets are `u32`-derived and always fit `usize`, but a damaged
/// field must still yield a finite index a `get` can reject rather than an overflow.
fn truncate(v: u64) -> usize {
    usize::try_from(v).unwrap_or(usize::MAX)
}

fn header_err(what: &str, have: usize) -> Error {
    Error::new(ErrorKind::Parse)
        .context(format!("PAK header field '{what}' is out of range"))
        .context(format!("archive is {have} bytes"))
}

fn content_at(bytes: &[u8], start: usize, limit: usize) -> Option<&[u8]> {
    // bytes of the name/directory content in [start, limit) up to (excluding) the NUL.
    let region = bytes.get(start..limit)?;
    let nul = region.iter().position(|&b| b == 0)?;
    bytes.get(start..start + nul)
}

/// Reverse the stored (reversed) bytes into logical order and decode as Windows-1252.
fn decode_reversed(stored: &[u8]) -> String {
    let mut logical = Vec::with_capacity(stored.len());
    for &b in stored.iter().rev() {
        logical.push(b);
    }
    let (cow, _malformed, _unmapped) = encoding_rs::WINDOWS_1252.decode(&logical);
    cow.into_owned()
}

/// One byte of the signed-char hash: `(u16)(i8)byte`. A byte ≥ 0x80 becomes `0xFF00|byte`.
#[inline]
fn signed_byte(byte: u8) -> u32 {
    if byte & 0x80 != 0 {
        0xFF00 | u32::from(byte)
    } else {
        u32::from(byte)
    }
}

/// The recovered stored-name hash: over `dir + '\' + name` in natural byte order, `h·0x1F +
/// (u16)(i8)byte`, low 16 bits. `stored_dir`/`stored_name` are the on-disk reversed byte runs.
fn path_hash(stored_dir: &[u8], stored_name: &[u8]) -> u16 {
    let mut h: u32 = 0;
    for &b in stored_dir.iter().rev() {
        h = h.wrapping_mul(0x1F).wrapping_add(signed_byte(b));
    }
    h = h.wrapping_mul(0x1F).wrapping_add(u32::from(PATH_SEP));
    for &b in stored_name.iter().rev() {
        h = h.wrapping_mul(0x1F).wrapping_add(signed_byte(b));
    }
    (h & 0xFFFF) as u16
}

// --- public model -----------------------------------------------------------------------------

/// One resolved archive entry — a stored file, viewed in place over the input bytes.
///
/// `name`/`dir` are the logical, Windows-1252 decoded strings; `stored_name`/`stored_dir`
/// keep the exact on-disk (reversed) bytes that the hash is verified against, so a high-byte
/// filename still verifies.
#[derive(Clone, Debug)]
pub struct PakEntry<'a> {
    /// Stored payload size in bytes.
    pub file_size: u32,
    /// Payload offset relative to the data area (the `relativeDataOffset` field, as stored).
    pub data_offset: u32,
    /// Logical file name (reversed on disk, decoded here).
    pub name: String,
    /// Logical directory prefix (reversed on disk, decoded here). May itself contain `\`
    /// (e.g. `script\p101`) for nested lookups.
    pub dir: String,
    /// The exact reversed name bytes (no hash prefix, no NUL) — the hash input.
    stored_name: &'a [u8],
    /// The exact reversed directory bytes (no NUL) — the hash input.
    stored_dir: &'a [u8],
    /// The stored hash, read big-endian from the two bytes before the name.
    stored_hash: u16,
    /// The raw `directoryOffset` field exactly as stored (flag / tag byte preserved).
    dir_offset_field: u32,
}

impl<'a> PakEntry<'a> {
    /// The logical lookup path `dir\name` (or just `name` when the directory is empty).
    pub fn full_path(&self) -> String {
        if self.dir.is_empty() {
            self.name.clone()
        } else {
            format!("{}\\{}", self.dir, self.name)
        }
    }

    /// The raw stored `directoryOffset` field. The low 24 bits are the name-table offset that
    /// produced [`dir`](Self::dir); the top byte is the per-directory tag / "open" flag the spec
    /// keeps visible. Exposed verbatim so a future writer can preserve it (§4.3).
    pub fn dir_offset_field(&self) -> u32 {
        self.dir_offset_field
    }

    /// The stored name hash, read big-endian from the two bytes before the reversed name.
    pub fn stored_hash(&self) -> u16 {
        self.stored_hash
    }
}

/// A mounted PAK archive. Zero-copy: it borrows the input and reorders nothing.
#[derive(Debug)]
pub struct PakArchive<'a> {
    bytes: &'a [u8],
    entries: Vec<PakEntry<'a>>,
    name_base: usize, // first byte of the name table
    data_base: usize, // first byte of the data area (scanned name-list end)
    version: u32,
    gate_kind: u32,
    stored_crc: u32,
    count: u32,
    seed: u32,
    data_area_declared: u32, // the @0x54 field, cross-checked against data_base
    total_file_size: u32,
}

impl<'a> PakArchive<'a> {
    /// Parse one archive structurally. This does **not** enforce the CRC mount gate — use
    /// [`with_crc_check`](Self::with_crc_check) when a mismatch must refuse to mount.
    ///
    /// A file shorter than the header, a bad magic/version, an entry table that overruns the
    /// buffer, or a name whose NUL terminator runs off the end is a `Parse` error naming the
    /// offset — never a panic.
    pub fn parse(bytes: &'a [u8]) -> R<PakArchive<'a>> {
        let total_len = bytes.len();
        if total_len < HEADER_LEN {
            return Err(header_err("header (0x5C bytes)", total_len));
        }

        let version = le32(bytes, OFF_VERSION).ok_or_else(|| header_err("version", total_len))?;
        if version != EXPECTED_VERSION {
            return Err(Error::new(ErrorKind::Parse).context(format!(
                "unsupported PAK version {version} (expected {EXPECTED_VERSION})"
            )));
        }
        let magic = bytes
            .get(OFF_MAGIC..OFF_MAGIC + MAGIC_LEN)
            .ok_or_else(|| header_err("magic", total_len))?;
        if magic != MAGIC.as_slice() {
            return Err(Error::new(ErrorKind::Parse)
                .context("bad container signature (expected 'MASSIVE PAKFILE V 4.0\\r\\n')"));
        }

        let gate_kind =
            le32(bytes, OFF_GATE_KIND).ok_or_else(|| header_err("mount-gate kind", total_len))?;
        let stored_crc =
            le32(bytes, OFF_CRC).ok_or_else(|| header_err("mount-gate crc", total_len))?;
        let count = le32(bytes, OFF_COUNT).ok_or_else(|| header_err("entry count", total_len))?;
        let seed = le32(bytes, OFF_SEED).ok_or_else(|| header_err("lookup seed", total_len))?;
        let data_area_declared =
            le32(bytes, OFF_DATA_AREA).ok_or_else(|| header_err("data-area offset", total_len))?;
        let total_file_size =
            le32(bytes, OFF_TOTAL).ok_or_else(|| header_err("total size", total_len))?;

        // Bound the entry table before touching a single entry.
        let table_end = u64::from(HEADER_LEN as u32) + u64::from(count) * ENTRY_LEN as u64;
        if table_end > total_len as u64 {
            return Err(Error::new(ErrorKind::Parse)
                .context(format!(
                    "entry table overruns file: {count} entries need {table_end} bytes"
                ))
                .context(format!("file is {total_len} bytes")));
        }
        let name_base = HEADER_LEN + count as usize * ENTRY_LEN;

        let entries = Self::parse_entries(bytes, count, name_base)?;
        // The data area begins where the packed names end. We derive it by scanning so it is
        // robust to a damaged @0x54 field; on every corpus archive this equals that field.
        let data_base = Self::scan_data_base(bytes, count, name_base)?;

        Ok(PakArchive {
            bytes,
            entries,
            name_base,
            data_base,
            version,
            gate_kind,
            stored_crc,
            count,
            seed,
            data_area_declared,
            total_file_size,
        })
    }

    /// Parse and then enforce the `0x48` CRC mount gate: a mismatch means the archive is not
    /// mounted and returns a `Parse` error naming the stored/computed values.
    pub fn with_crc_check(bytes: &'a [u8]) -> R<PakArchive<'a>> {
        let archive = PakArchive::parse(bytes)?;
        let computed = archive.compute_mount_gate_crc();
        if computed != archive.stored_crc {
            return Err(Error::new(ErrorKind::Parse)
                .context("PAK mount-gate CRC mismatch")
                .context(format!(
                    "stored 0x{:08x}, computed 0x{:08x}",
                    archive.stored_crc, computed
                )));
        }
        Ok(archive)
    }

    fn parse_entries(bytes: &'a [u8], count: u32, name_base: usize) -> R<Vec<PakEntry<'a>>> {
        let table = bytes
            .get(HEADER_LEN..name_base)
            .ok_or_else(|| header_err("entry table", bytes.len()))?;
        let mut entries = Vec::with_capacity(count as usize);
        for (i, chunk) in table.as_chunks::<ENTRY_LEN>().0.iter().enumerate() {
            let file_size = le32(chunk, 0).ok_or_else(|| entry_field_err(i, "fileSize"))?;
            let rel = le32(chunk, 4).ok_or_else(|| entry_field_err(i, "relativeDataOffset"))?;
            let foff_raw = le32(chunk, 8).ok_or_else(|| entry_field_err(i, "filenameOffset"))?;
            let doff_raw = le32(chunk, 12).ok_or_else(|| entry_field_err(i, "directoryOffset"))?;
            let foff = u64::from(foff_raw & OFFSET_MASK);
            let doff = u64::from(doff_raw & OFFSET_MASK);

            // directory name first (no hash prefix)
            let dir_start = name_base as u64 + doff;
            let dir_at = truncate(dir_start);
            let stored_dir = content_at(bytes, dir_at, bytes.len())
                .ok_or_else(|| unterminated(i, "directory", dir_at))?;

            // file name: [u16 big-endian hash] + reversed content
            let name_at = truncate(name_base as u64 + foff);
            let hash_at = name_at.saturating_add(2);
            let stored_hash =
                be16(bytes, name_at).ok_or_else(|| entry_field_err(i, "name hash"))?;
            let stored_name = content_at(bytes, hash_at, bytes.len())
                .ok_or_else(|| unterminated(i, "file", hash_at))?;

            entries.push(PakEntry {
                file_size,
                data_offset: rel,
                name: decode_reversed(stored_name),
                dir: decode_reversed(stored_dir),
                stored_name,
                stored_dir,
                stored_hash,
                dir_offset_field: doff_raw,
            });
        }
        Ok(entries)
    }

    /// The data area starts one past the last NUL terminator of any referenced name.
    fn scan_data_base(bytes: &[u8], count: u32, name_base: usize) -> R<usize> {
        let table = bytes
            .get(HEADER_LEN..HEADER_LEN + count as usize * ENTRY_LEN)
            .ok_or_else(|| header_err("entry table", bytes.len()))?;
        let mut data_base = name_base;
        for chunk in table.as_chunks::<ENTRY_LEN>().0 {
            let foff = u64::from(le32(chunk, 8).unwrap_or(0) & OFFSET_MASK);
            let doff = u64::from(le32(chunk, 12).unwrap_or(0) & OFFSET_MASK);
            // File name content begins after the two hash bytes; directory content at doff.
            let file_content = name_base as u64 + foff + 2;
            let dir_content = name_base as u64 + doff;
            let end = [
                end_of_name(bytes, truncate(file_content)),
                end_of_name(bytes, truncate(dir_content)),
            ]
            .into_iter()
            .max()
            .unwrap_or(name_base);
            if end > data_base {
                data_base = end;
            }
        }
        Ok(data_base)
    }

    /// Number of entries in the archive.
    pub fn entry_count(&self) -> usize {
        self.entries.len()
    }

    /// Every entry, fully resolved. Cloned out so the caller owns a snapshot.
    pub fn entries(&self) -> Vec<PakEntry<'a>> {
        self.entries.clone()
    }

    /// Resolve a path to an entry. Accepts either `\` or `/` separators and matches against
    /// the logical `dir\name`. Linear scan (the sanctioned positive control; the stored
    /// `lookup_seed` is kept for the future binary-search index — WP-08).
    pub fn find(&self, path: &str) -> Option<PakEntry<'a>> {
        let want = path.replace('/', "\\");
        self.entries.iter().find(|e| e.full_path() == want).cloned()
    }

    /// Borrow the exact payload bytes for an entry. Out-of-range spans (a truncated file, or a
    /// corrupt offset) are a `Parse` error naming the span, never a panic.
    pub fn read(&self, entry: &PakEntry<'a>) -> R<&'a [u8]> {
        let start = self
            .data_base
            .checked_add(entry.data_offset as usize)
            .ok_or_else(|| Error::new(ErrorKind::Internal).context("data offset overflow"))?;
        let end = start
            .checked_add(entry.file_size as usize)
            .ok_or_else(|| Error::new(ErrorKind::Internal).context("data extent overflow"))?;
        self.bytes.get(start..end).ok_or_else(|| {
            Error::new(ErrorKind::Parse)
                .context(format!(
                    "entry '{}' data span 0x{start:x}..0x{end:x} is out of range",
                    entry.full_path()
                ))
                .context(format!("archive is {} bytes", self.bytes.len()))
        })
    }

    /// Whether the stored name hash reproduces under `h·0x1F + (u16)(i8)byte` over `dir\name`.
    pub fn stored_hash_matches(&self, entry: &PakEntry<'a>) -> bool {
        path_hash(entry.stored_dir, entry.stored_name) == entry.stored_hash
    }

    /// Whether the archive passes the `0x48` CRC-32 mount gate (computed vs stored).
    pub fn mounted(&self) -> bool {
        self.compute_mount_gate_crc() == self.stored_crc
    }

    /// Bounded raw-vs-deflate probe: reports whether an entry's first bytes look like a zlib
    /// header (`0x78` + `(0x78·256+FLG) % 31 == 0`). The corpus is all raw; this **never**
    /// inflates — it only lets tooling flag an unexpected compressed stream.
    pub fn looks_zlib(&self, entry: &PakEntry<'a>) -> bool {
        let Ok(data) = self.read(entry) else {
            return false;
        };
        let cmf = data.first().copied().unwrap_or(0);
        let flg = data.get(1).copied().unwrap_or(0);
        cmf == 0x78 && ((u32::from(cmf) * 256 + u32::from(flg)) % 31 == 0)
    }

    fn compute_mount_gate_crc(&self) -> u32 {
        let mut crc = MountGateCrc::new();
        // header[0x00..0x5C) with the 0x48 field forced to 0xFFFFFFFF, then the entry table,
        // then the name list. The payload area is excluded.
        crc.push(self.bytes.get(0..OFF_CRC).unwrap_or(&[]));
        crc.push(&[0xFF, 0xFF, 0xFF, 0xFF]);
        crc.push(self.bytes.get(OFF_CRC + 4..HEADER_LEN).unwrap_or(&[]));
        crc.push(
            self.bytes
                .get(OFF_ENTRY_TABLE..self.name_base)
                .unwrap_or(&[]),
        );
        crc.push(
            self.bytes
                .get(self.name_base..self.data_base)
                .unwrap_or(&[]),
        );
        crc.finish()
    }

    // --- header accessors (kept available for the fs-scoped census and tooling) ---------------

    /// Container version read from the header (== 4).
    pub fn version(&self) -> u32 {
        self.version
    }

    /// The `0x44` mount-gate kind selector (0xFFFFFFFF = wildcard in every shipped archive).
    pub fn gate_kind(&self) -> u32 {
        self.gate_kind
    }

    /// The raw stored CRC-32 mount-gate value at `0x48`.
    pub fn stored_crc(&self) -> u32 {
        self.stored_crc
    }

    /// The count field at `0x4C` (== the number of entry-table descriptors).
    pub fn count_field(&self) -> u32 {
        self.count
    }

    /// The binary-search seed at `0x50`, consumed by the original's lookup and stored here.
    pub fn lookup_seed(&self) -> u32 {
        self.seed
    }

    /// The `0x54` field. Recovered meaning: the data-area offset (== the scanned name-table
    /// [`data_base`](Self::data_base)); exposed so a caller can cross-check it.
    pub fn data_area_declared(&self) -> u32 {
        self.data_area_declared
    }

    /// The `0x58` totalFileSize field.
    pub fn total_file_size(&self) -> u32 {
        self.total_file_size
    }

    /// First byte offset of the name table.
    pub fn name_base(&self) -> usize {
        self.name_base
    }

    /// First byte offset of the data area (one past the packed names).
    pub fn data_base(&self) -> usize {
        self.data_base
    }

    /// Whether the `0x44` kind selector is the shipped wildcard.
    pub fn gate_is_wildcard(&self) -> bool {
        self.gate_kind == GATE_WILDCARD
    }
}

/// Offset just past the NUL terminator of the name starting at `start` (or `start` if empty).
fn end_of_name(bytes: &[u8], start: usize) -> usize {
    let mut i = start;
    let n = bytes.len();
    while i < n {
        match bytes.get(i) {
            Some(0) | None => break,
            Some(_) => i += 1,
        }
    }
    i.saturating_add(1)
}

fn entry_field_err(index: usize, field: &str) -> Error {
    Error::new(ErrorKind::Parse).context(format!("entry {index} field '{field}' out of range"))
}

fn unterminated(index: usize, kind: &str, at: usize) -> Error {
    Error::new(ErrorKind::Parse)
        .context(format!(
            "entry {index}: {kind} name-table run at 0x{at:x} has no NUL terminator"
        ))
        .context("the name table runs off the end of the archive".to_string())
}

/// The reflected CRC-32 the mount gate uses: polynomial `0xEDB88320`, seed `0xFFFFFFFF`,
/// **no final inversion**.
struct MountGateCrc {
    crc: u32,
}

impl MountGateCrc {
    fn new() -> Self {
        Self { crc: 0xFFFF_FFFF }
    }

    fn push(&mut self, data: &[u8]) {
        for &byte in data {
            self.crc ^= u32::from(byte);
            for _ in 0..8 {
                // mask is all-ones when the low bit is set, all-zeros otherwise (branch-free).
                let mask = (self.crc & 1).wrapping_neg();
                self.crc = (self.crc >> 1) ^ (0xEDB8_8320 & mask);
            }
        }
    }

    fn finish(&self) -> u32 {
        self.crc
    }
}

// --- census (the `sfkit verify containers` data path) ----------------------------------------

/// Aggregate result of mounting one archive.
#[derive(Clone, Debug)]
pub struct PakArchiveStats {
    /// File basename of the archive.
    pub name: String,
    /// Whether the structural parse succeeded.
    pub parse_ok: bool,
    /// Whether the CRC mount gate passed.
    pub crc_ok: bool,
    /// Number of entries resolved.
    pub entry_count: usize,
    /// How many entries reproduced their stored name hash.
    pub hash_matches: usize,
    /// Sum of stored payload sizes (readable asset bytes).
    pub data_bytes: u64,
}

/// One census row across many archives — the shape `sfkit verify containers` prints.
#[derive(Clone, Debug)]
pub struct PakCensus {
    /// Number of archive files examined.
    pub archives: usize,
    /// Total entries across all archives.
    pub entries: usize,
    /// Entries whose names resolved (== entries on a clean mount).
    pub names_resolved: usize,
    /// Entries whose stored name hash reproduced.
    pub hash_matches: usize,
    /// Sum of stored payload sizes across all archives.
    pub bytes: u64,
    /// True when every archive parsed, passed the CRC gate, and reproduced every name hash.
    pub zero_failure: bool,
    /// Per-archive detail.
    pub per_archive: Vec<PakArchiveStats>,
}

/// Mount every PAK under `path` (a single file, or every `*.pak` in a directory, sorted by
/// name) and report the census. A file that cannot be read is an `Io` error; an archive that
/// fails to parse or fails the CRC gate is *recorded* (in its stats and in `zero_failure`),
/// not surfaced as an error, so the report can show the whole inventory at once.
pub fn census(path: &std::path::Path) -> R<PakCensus> {
    let files = collect_pak_files(path)?;
    let mut result = PakCensus {
        archives: 0,
        entries: 0,
        names_resolved: 0,
        hash_matches: 0,
        bytes: 0,
        zero_failure: true,
        per_archive: Vec::with_capacity(files.len()),
    };

    for file in &files {
        let name = file
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default();
        let data = std::fs::read(file).map_err(|e| {
            Error::new(ErrorKind::Io).context(format!("read {}: {e}", file.display()))
        })?;
        let mut stat = PakArchiveStats {
            name,
            parse_ok: false,
            crc_ok: false,
            entry_count: 0,
            hash_matches: 0,
            data_bytes: 0,
        };
        if let Ok(archive) = PakArchive::parse(&data) {
            stat.parse_ok = true;
            stat.crc_ok = archive.mounted();
            stat.entry_count = archive.entry_count();
            let mut hash_matches = 0usize;
            let mut data_bytes = 0u64;
            for entry in &archive.entries {
                data_bytes = data_bytes.saturating_add(u64::from(entry.file_size));
                if archive.stored_hash_matches(entry) {
                    hash_matches += 1;
                }
            }
            stat.hash_matches = hash_matches;
            stat.data_bytes = data_bytes;
            result.entries += stat.entry_count;
            result.names_resolved += stat.entry_count;
            result.hash_matches += hash_matches;
            result.bytes = result.bytes.saturating_add(data_bytes);
        }
        if !(stat.parse_ok && stat.crc_ok && stat.hash_matches == stat.entry_count) {
            result.zero_failure = false;
        }
        result.archives += 1;
        result.per_archive.push(stat);
    }

    Ok(result)
}

fn collect_pak_files(path: &std::path::Path) -> R<Vec<std::path::PathBuf>> {
    let mut files = Vec::new();
    if path.is_dir() {
        let mut dir = std::fs::read_dir(path).map_err(|e| {
            Error::new(ErrorKind::Io).context(format!("read_dir {}: {e}", path.display()))
        })?;
        for entry in dir.by_ref() {
            let entry = entry.map_err(|e| Error::new(ErrorKind::Io).context(e.to_string()))?;
            let p = entry.path();
            let is_pak = p
                .extension()
                .map(|ext| ext.eq_ignore_ascii_case("pak"))
                .unwrap_or(false);
            if is_pak && p.is_file() {
                files.push(p);
            }
        }
        sort_mount_order(&mut files);
    } else {
        files.push(path.to_path_buf());
    }
    Ok(files)
}

/// Sort archive paths into the engine's mount order: `sf<N>.pak` by the number `N`, ascending,
/// then names without a number, by path. The engine mounts `pak\sf%d.pak` in numeric order
/// (0x00577B20) and a later archive's file shadows an earlier one, so `sf2` mounts before
/// `sf10`. A plain text sort would put `sf10`..`sf39` before `sf2`..`sf9` and let the wrong
/// archive win.
pub fn sort_mount_order(paks: &mut [std::path::PathBuf]) {
    paks.sort_by_cached_key(|p| {
        let number = mount_number(p);
        (number.is_none(), number, p.clone())
    });
}

/// The `N` of an `sf<N>` archive stem (case-insensitive), or `None` for any other name.
fn mount_number(path: &std::path::Path) -> Option<u32> {
    path.file_stem()?
        .to_str()?
        .to_ascii_lowercase()
        .strip_prefix("sf")?
        .parse::<u32>()
        .ok()
}

#[cfg(test)]
mod mount_order_tests {
    use super::sort_mount_order;
    use std::path::PathBuf;

    #[test]
    fn mount_order_is_numeric_and_plain_names_last() {
        let mut paks: Vec<PathBuf> = ["sf32.pak", "sf10.pak", "extra.pak", "sf2.pak", "SF9.pak"]
            .into_iter()
            .map(PathBuf::from)
            .collect();
        sort_mount_order(&mut paks);
        let names: Vec<String> = paks.iter().map(|p| p.display().to_string()).collect();
        assert_eq!(
            names,
            ["sf2.pak", "SF9.pak", "sf10.pak", "sf32.pak", "extra.pak"]
        );
    }
}
