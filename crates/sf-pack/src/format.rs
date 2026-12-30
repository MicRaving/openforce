// SPDX-License-Identifier: GPL-3.0-or-later
//! The archive container: header, sorted index, payloads (`docs/spec/ASSETS-04-PACK.md`).
//!
//! # Layout (little-endian)
//!
//! ```text
//! 0x00  8  magic "OFPACK\0\x01"      (the last byte is the format's major version)
//! 0x08  4  u32 format version        (= 1)
//! 0x0C  4  u32 flags                 (bit 0: the index is sorted by name; always set by us)
//! 0x10  8  u64 entry count
//! 0x18  8  u64 index offset          (where the entry records start)
//! 0x20  8  u64 index length          (entry count * 56)
//! 0x28  8  u64 payload offset        (where the first payload byte lives)
//! 0x30  8  u64 name pool offset
//! 0x38  8  u64 name pool length
//! 0x40  8  u64 reserved              (0; preserved when an archive is rewritten)
//! 0x48  8  u64 header crc32          (crc32 of 0x00..0x48)
//! 0x50  .. the entry records, then the name pool, then the payloads (any order the writer
//!          chooses; the records say where each payload is)
//! ```
//!
//! Every writer also writes the pack's ZIP side (`crate::polyglot`, `docs/FORMATS.md` §7A): a
//! ZIP local header stands immediately before each payload (the record's payload offset names
//! the data behind it, and the header's `payload_offset` field above names the payload area —
//! the first local header), and a ZIP central directory with the end record follows the last
//! payload. An OFPACK reader never looks at either; a ZIP reader extracts the entries by
//! their local headers. Packs written before the ZIP side existed have neither and read the
//! same.
//!
//! One entry record (56 bytes):
//!
//! ```text
//! +0x00 u32 name offset (into the name pool)     +0x04 u16 name length
//! +0x06 u8  compression (0 stored, 1 zstd)        +0x07 u8  reserved (0)
//! +0x08 u64 payload offset (absolute in the file) +0x10 u64 stored size
//! +0x18 u64 original size                         +0x20 u32 crc32 of the original bytes
//! +0x24 u32 reserved (0)
//! ```
//!
//! The names are UTF-8 without a terminator, sorted by their bytes (a byte-wise order, so a
//! binary search is exact). A name is the entry's key in the game folder: forward slashes,
//! lower case, relative to the archive's root (`textures_hd/grass.ktx2`).
//!
//! # Why the hash is of the original bytes
//!
//! The crc32 is over the **uncompressed** entry, so it proves "what came out is what went in"
//! whether the entry was stored or compressed, and an archive can be verified without
//! trusting the compressor.

// The archive's own error type is [`PackError`]: the format is ours, so its failures are named
// here and only become the workspace's `Error` where a caller reports them.
use sf_core::error::{Error, ErrorKind};

/// The 8-byte magic; the trailing byte is the major version.
pub const PACK_MAGIC: [u8; 8] = *b"OFPACK\0\x01";
/// The format version this crate writes and the only one it reads.
pub const PACK_VERSION: u32 = 1;
/// The extension the packer writes.
pub const PACK_EXTENSION: &str = "ofpak";
/// Header size in bytes (the entry records start here).
pub const HEADER_SIZE: usize = 0x50;
/// One entry record's size.
pub const RECORD_SIZE: usize = 56;
/// Ceiling on the entries an archive may declare (a bounded allocation, `AGENTS.md`, rule "No panics on input").
pub const MAX_ENTRIES: u64 = 4_000_000;
/// Ceiling on one entry's uncompressed size: 1 GiB. A larger entry is refused by the packer
/// and by the reader rather than allocated blind.
pub const MAX_ENTRY_BYTES: u64 = 1 << 30;
/// Ceiling on one name's length.
pub const MAX_NAME_BYTES: usize = 1024;
/// The header flag: the index is sorted by name (the reader's binary search relies on it).
pub const FLAG_SORTED: u32 = 1;

/// How an entry's payload is held in the file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Compression {
    /// The payload is the entry's bytes, verbatim.
    Stored,
    /// The payload is one zstd frame of the entry's bytes.
    Zstd,
}

impl Compression {
    /// The byte the record carries.
    pub fn code(self) -> u8 {
        match self {
            Compression::Stored => 0,
            Compression::Zstd => 1,
        }
    }

    /// The compression a record byte names; `None` for a value this version does not know.
    pub fn from_code(code: u8) -> Option<Compression> {
        match code {
            0 => Some(Compression::Stored),
            1 => Some(Compression::Zstd),
            _ => None,
        }
    }
}

/// The archive's header, as parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Header {
    pub version: u32,
    pub flags: u32,
    pub entry_count: u64,
    pub index_offset: u64,
    pub index_length: u64,
    /// Where the payload area starts: the first entry's ZIP local header when the pack carries
    /// one (`crate::polyglot`), else its first payload byte.
    pub payload_offset: u64,
    pub name_pool_offset: u64,
    pub name_pool_length: u64,
    /// Bytes this version does not use; kept so a rewrite preserves them.
    pub reserved: u64,
    /// The stored header hash.
    pub crc32: u32,
}

/// One index record, as parsed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct EntryRecord {
    pub name_offset: u32,
    pub name_length: u16,
    pub compression: Compression,
    pub payload_offset: u64,
    pub stored_size: u64,
    pub original_size: u64,
    pub crc32: u32,
}

/// What can be wrong with an archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PackError {
    /// The magic or the format version is not this crate's.
    NotAnArchive(String),
    /// A structural field points outside the file or contradicts another.
    Malformed(String),
    /// A payload failed its hash or its frame.
    Corrupt(String),
    /// A name is not UTF-8 or is longer than [`MAX_NAME_BYTES`].
    BadName(String),
    /// The archive holds no entry with that name.
    Missing(String),
    /// A count or a size passed a stated ceiling.
    Limit(String),
    /// The file system refused a read or a write while packing.
    Io(String),
}

impl PackError {
    /// The error as the workspace's error type, so callers report it like any other parse.
    pub fn into_error(self) -> Error {
        let kind = match &self {
            PackError::NotAnArchive(_) => ErrorKind::Schema,
            PackError::Malformed(_) | PackError::BadName(_) => ErrorKind::Parse,
            PackError::Corrupt(_) => ErrorKind::Parse,
            PackError::Missing(_) => ErrorKind::Io,
            PackError::Limit(_) => ErrorKind::Limit,
            PackError::Io(_) => ErrorKind::Io,
        };
        Error::new(kind).context(format!("pack: {self}"))
    }
}

impl std::fmt::Display for PackError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            PackError::NotAnArchive(m) => write!(f, "not an OpenForce archive: {m}"),
            PackError::Malformed(m) => write!(f, "malformed: {m}"),
            PackError::Corrupt(m) => write!(f, "corrupt: {m}"),
            PackError::BadName(m) => write!(f, "bad name: {m}"),
            PackError::Missing(m) => write!(f, "no entry '{m}'"),
            PackError::Limit(m) => write!(f, "limit: {m}"),
            PackError::Io(m) => write!(f, "io: {m}"),
        }
    }
}

impl std::error::Error for PackError {}

impl From<PackError> for Error {
    fn from(e: PackError) -> Error {
        e.into_error()
    }
}

/// The byte-at-a-time table of the reflected polynomial `0xEDB88320`.
/// An incremental crc32: feed the bytes in pieces, read the same value [`crc32`] gives for them
/// joined (the streaming packer and verifier hash a file without holding it). The CPU's
/// carry-less multiply does the work where it has one (PERF-01-86: every entry read is
/// verified, and a byte-at-a-time table took several ms for each 2-4 MiB HD texture).
#[derive(Clone, Debug, Default)]
pub struct Crc32(crc32fast::Hasher);

impl Crc32 {
    /// A fresh hasher.
    pub fn new() -> Crc32 {
        Crc32::default()
    }

    /// Take more bytes.
    pub fn update(&mut self, bytes: &[u8]) {
        self.0.update(bytes);
    }

    /// The hash of everything taken so far.
    pub fn finish(&self) -> u32 {
        self.0.clone().finalize()
    }
}

/// crc32 (the reflected polynomial `0xEDB88320`, seed `0xFFFFFFFF`, final xor), the hash the
/// archive stores and the PAK's own checksum family uses.
pub fn crc32(bytes: &[u8]) -> u32 {
    crc32fast::hash(bytes)
}
fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    let b = bytes.get(at..at.checked_add(2)?)?;
    Some(u16::from_le_bytes([*b.first()?, *b.get(1)?]))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    let b = bytes.get(at..at.checked_add(4)?)?;
    let mut a = [0u8; 4];
    for (dst, src) in a.iter_mut().zip(b) {
        *dst = *src;
    }
    Some(u32::from_le_bytes(a))
}

fn le64(bytes: &[u8], at: usize) -> Option<u64> {
    let b = bytes.get(at..at.checked_add(8)?)?;
    let mut a = [0u8; 8];
    for (dst, src) in a.iter_mut().zip(b) {
        *dst = *src;
    }
    Some(u64::from_le_bytes(a))
}

fn need<T>(v: Option<T>, what: &str) -> Result<T, PackError> {
    v.ok_or_else(|| PackError::Malformed(format!("{what} is past the end of the file")))
}

impl Header {
    /// Parse the header of `bytes` (the whole file or at least its first [`HEADER_SIZE`]).
    pub fn parse(bytes: &[u8]) -> Result<Header, PackError> {
        let magic = bytes
            .get(0..PACK_MAGIC.len())
            .ok_or_else(|| PackError::NotAnArchive("shorter than its magic".to_string()))?;
        if magic != PACK_MAGIC {
            return Err(PackError::NotAnArchive("wrong magic".to_string()));
        }
        let header = Header {
            version: need(le32(bytes, 0x08), "version")?,
            flags: need(le32(bytes, 0x0C), "flags")?,
            entry_count: need(le64(bytes, 0x10), "entry count")?,
            index_offset: need(le64(bytes, 0x18), "index offset")?,
            index_length: need(le64(bytes, 0x20), "index length")?,
            payload_offset: need(le64(bytes, 0x28), "payload offset")?,
            name_pool_offset: need(le64(bytes, 0x30), "name pool offset")?,
            name_pool_length: need(le64(bytes, 0x38), "name pool length")?,
            reserved: need(le64(bytes, 0x40), "reserved")?,
            crc32: need(le32(bytes, 0x48), "header crc")?,
        };
        if header.version != PACK_VERSION {
            return Err(PackError::NotAnArchive(format!(
                "format version {}, this build reads {PACK_VERSION}",
                header.version
            )));
        }
        let stored = crc32(bytes.get(0..0x48).unwrap_or(&[]));
        if stored != header.crc32 {
            return Err(PackError::Corrupt(format!(
                "header hash {:#010x}, stored {:#010x}",
                stored, header.crc32
            )));
        }

        // The regions are checked against the file's length by `validate`, which the callers
        // run once they know it; a header alone is not a file.
        Ok(header)
    }

    /// The structural checks: every region inside the file, the index exactly the records'
    /// size, the payload area after the header.
    pub fn validate(&self, file_len: u64) -> Result<(), PackError> {
        if self.entry_count > MAX_ENTRIES {
            return Err(PackError::Limit(format!(
                "{} entries, the ceiling is {MAX_ENTRIES}",
                self.entry_count
            )));
        }
        let want_index = self
            .entry_count
            .checked_mul(RECORD_SIZE as u64)
            .ok_or_else(|| PackError::Malformed("index length overflows".to_string()))?;
        if self.index_length != want_index {
            return Err(PackError::Malformed(format!(
                "index length {} but {} entries need {want_index}",
                self.index_length, self.entry_count
            )));
        }
        let region = |name: &str, offset: u64, length: u64| -> Result<(), PackError> {
            let end = offset
                .checked_add(length)
                .ok_or_else(|| PackError::Malformed(format!("{name} overflows")))?;
            if end > file_len {
                return Err(PackError::Malformed(format!(
                    "{name} ends at {end}, the file is {file_len} bytes"
                )));
            }
            Ok(())
        };
        if self.index_offset < HEADER_SIZE as u64 {
            return Err(PackError::Malformed(format!(
                "index at {}, inside the header",
                self.index_offset
            )));
        }
        region("index", self.index_offset, self.index_length)?;
        region("name pool", self.name_pool_offset, self.name_pool_length)?;
        if self.payload_offset < HEADER_SIZE as u64 || self.payload_offset > file_len {
            return Err(PackError::Malformed(format!(
                "payload area at {}, the file is {file_len} bytes",
                self.payload_offset
            )));
        }
        Ok(())
    }

    /// The header's bytes: the first [`HEADER_SIZE`] of a file this header describes.
    pub fn to_bytes(&self) -> [u8; HEADER_SIZE] {
        let mut out = [0u8; HEADER_SIZE];
        out[0..8].copy_from_slice(&PACK_MAGIC);
        out[0x08..0x0C].copy_from_slice(&self.version.to_le_bytes());
        out[0x0C..0x10].copy_from_slice(&self.flags.to_le_bytes());
        out[0x10..0x18].copy_from_slice(&self.entry_count.to_le_bytes());
        out[0x18..0x20].copy_from_slice(&self.index_offset.to_le_bytes());
        out[0x20..0x28].copy_from_slice(&self.index_length.to_le_bytes());
        out[0x28..0x30].copy_from_slice(&self.payload_offset.to_le_bytes());
        out[0x30..0x38].copy_from_slice(&self.name_pool_offset.to_le_bytes());
        out[0x38..0x40].copy_from_slice(&self.name_pool_length.to_le_bytes());
        out[0x40..0x48].copy_from_slice(&self.reserved.to_le_bytes());
        let hash = crc32(&out[0..0x48]);
        out[0x48..0x4C].copy_from_slice(&hash.to_le_bytes());
        out
    }
}

impl EntryRecord {
    /// Parse the record at `at` of `bytes`.
    pub fn parse(bytes: &[u8], at: usize) -> Result<EntryRecord, PackError> {
        let code = *bytes
            .get(at.saturating_add(6))
            .ok_or_else(|| PackError::Malformed(format!("entry record at {at} is cut")))?;
        let compression = Compression::from_code(code).ok_or_else(|| {
            PackError::Malformed(format!("entry record at {at}: compression {code} unknown"))
        })?;
        Ok(EntryRecord {
            name_offset: need(le32(bytes, at), "name offset")?,
            name_length: need(le16(bytes, at.saturating_add(4)), "name length")?,
            compression,
            payload_offset: need(le64(bytes, at.saturating_add(8)), "payload offset")?,
            stored_size: need(le64(bytes, at.saturating_add(16)), "stored size")?,
            original_size: need(le64(bytes, at.saturating_add(24)), "original size")?,
            crc32: need(le32(bytes, at.saturating_add(32)), "entry crc")?,
        })
    }

    /// The record's 56 bytes.
    pub fn to_bytes(&self) -> [u8; RECORD_SIZE] {
        let mut out = [0u8; RECORD_SIZE];
        out[0..4].copy_from_slice(&self.name_offset.to_le_bytes());
        out[4..6].copy_from_slice(&self.name_length.to_le_bytes());
        out[6] = self.compression.code();
        out[7] = 0;
        out[8..16].copy_from_slice(&self.payload_offset.to_le_bytes());
        out[16..24].copy_from_slice(&self.stored_size.to_le_bytes());
        out[24..32].copy_from_slice(&self.original_size.to_le_bytes());
        out[32..36].copy_from_slice(&self.crc32.to_le_bytes());
        out
    }
}

/// The name an entry's record points at in the pool.
pub fn name_of<'a>(pool: &'a [u8], record: &EntryRecord) -> Result<&'a str, PackError> {
    let start = record.name_offset as usize;
    let len = usize::from(record.name_length);
    if len == 0 || len > MAX_NAME_BYTES {
        return Err(PackError::BadName(format!("length {len}")));
    }
    let end = start
        .checked_add(len)
        .ok_or_else(|| PackError::BadName("offset overflows".to_string()))?;
    let raw = pool
        .get(start..end)
        .ok_or_else(|| PackError::BadName(format!("{start}..{end} is past the pool")))?;
    std::str::from_utf8(raw).map_err(|e| PackError::BadName(format!("not UTF-8: {e}")))
}

/// The archive key of a name: forward slashes, lower case, no leading or trailing slash and no
/// empty or `.` component. `None` when the name is empty or carries a `..` component (an
/// archive never reaches outside its own namespace).
pub fn normalise_name(name: &str) -> Option<String> {
    let slashed = name.replace('\\', "/");
    let mut parts: Vec<&str> = Vec::new();
    for part in slashed.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        if part == ".." {
            return None;
        }
        parts.push(part);
    }
    if parts.is_empty() {
        return None;
    }
    Some(parts.join("/").to_lowercase())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing, clippy::unwrap_used)]

    use super::*;

    #[test]
    fn crc32_matches_the_reference_vectors() {
        assert_eq!(crc32(b""), 0);
        assert_eq!(crc32(b"123456789"), 0xCBF4_3926);
        assert_eq!(
            crc32(b"The quick brown fox jumps over the lazy dog"),
            0x414F_A339
        );
    }

    #[test]
    fn a_header_round_trips_and_its_hash_catches_a_change() {
        let header = Header {
            version: PACK_VERSION,
            flags: FLAG_SORTED,
            entry_count: 3,
            index_offset: HEADER_SIZE as u64,
            index_length: 3 * RECORD_SIZE as u64,
            payload_offset: 0x100,
            name_pool_offset: 0xF0,
            name_pool_length: 0x10,
            reserved: 0,
            crc32: 0,
        };
        let bytes = header.to_bytes();
        // The regions are checked against the file's length by `validate`; give the header a
        // file long enough to hold what it describes.
        let mut image = bytes.to_vec();
        image.resize(0x200, 0);
        let parsed = Header::parse(&image[..]).unwrap();
        assert_eq!(parsed.entry_count, 3);
        assert_eq!(parsed.crc32, crc32(&bytes[0..0x48]));
        let mut damaged = image;
        damaged[0x10] = 9;
        assert!(matches!(
            Header::parse(&damaged[..]),
            Err(PackError::Corrupt(_))
        ));
    }

    #[test]
    fn a_foreign_file_is_not_an_archive() {
        assert!(matches!(
            Header::parse(b"not an archive at all"),
            Err(PackError::NotAnArchive(_))
        ));
        assert!(matches!(
            Header::parse(b""),
            Err(PackError::NotAnArchive(_))
        ));
    }

    #[test]
    fn an_index_that_does_not_fit_is_malformed() {
        let mut bytes = Header {
            version: PACK_VERSION,
            flags: FLAG_SORTED,
            entry_count: u64::MAX,
            index_offset: HEADER_SIZE as u64,
            index_length: 0,
            payload_offset: HEADER_SIZE as u64,
            name_pool_offset: HEADER_SIZE as u64,
            name_pool_length: 0,
            reserved: 0,
            crc32: 0,
        }
        .to_bytes();
        // A count past the ceiling is refused before any record is read (the index length it
        // implies is checked first, so the header is read with a length that fits).
        let header = Header::parse(&bytes[..]).unwrap();
        assert!(matches!(header.validate(1 << 40), Err(PackError::Limit(_))));
        bytes[0x10..0x18].copy_from_slice(&1u64.to_le_bytes());
        bytes[0x20..0x28].copy_from_slice(&(RECORD_SIZE as u64).to_le_bytes());
        let hash = crc32(&bytes[0..0x48]);
        bytes[0x48..0x4C].copy_from_slice(&hash.to_le_bytes());
        // One record's worth of index is declared but the file is only the header: the
        // header parses (its hash is right) and the file-level check refuses it.
        let header = Header::parse(&bytes[..]).unwrap();
        assert!(matches!(
            header.validate(bytes.len() as u64),
            Err(PackError::Malformed(_))
        ));
        // A count past the ceiling is refused before any record is read, and before the index
        // length it implies is compared with the file.
        let over = Header {
            entry_count: MAX_ENTRIES + 1,
            index_length: (MAX_ENTRIES + 1) * RECORD_SIZE as u64,
            ..header
        };
        assert!(matches!(over.validate(1 << 40), Err(PackError::Limit(_))));
    }

    #[test]
    fn names_normalise_and_never_escape() {
        assert_eq!(
            normalise_name("Textures_HD\\Grass.KTX2").as_deref(),
            Some("textures_hd/grass.ktx2")
        );
        assert_eq!(normalise_name("./a//b/").as_deref(), Some("a/b"));
        assert_eq!(normalise_name(""), None);
        assert_eq!(normalise_name("a/../../b"), None);
    }

    #[test]
    fn a_record_round_trips() {
        let record = EntryRecord {
            name_offset: 7,
            name_length: 12,
            compression: Compression::Zstd,
            payload_offset: 0x1234,
            stored_size: 99,
            original_size: 1000,
            crc32: 0xDEAD_BEEF,
        };
        let bytes = record.to_bytes();
        assert_eq!(EntryRecord::parse(&bytes, 0).unwrap(), record);
        assert!(EntryRecord::parse(&bytes[..10], 0).is_err());
    }
}
