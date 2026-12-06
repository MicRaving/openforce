// SPDX-License-Identifier: GPL-3.0-or-later
//! sf2-pak — the PAK archives of *SpellForce 2: Gold Edition*.
//!
//! The layout below was measured over the whole retail corpus: 24 archives, 47,108 entries, and
//! every directory closing exactly on its declared size with no entry outside its file and no
//! overlapping payloads. The reference rig that produced the measurement is `tools/sf2/census.py`
//! in the OpenForce tree (`Rust/`), which writes `target/sf2/sf2_pak_index.json`.
//!
//! ```text
//! +0x00  u32  magic                 0x014B_4150  ("PAK\x01")
//! +0x04  u32  dir_offset            absolute file offset of the zlib stream
//! +0x08  u32  dir_size              decompressed directory length
//! +0x0C  u32  dir_compressed_size   length of the zlib stream
//! -- dir_offset, a zlib stream decoded to exactly dir_size bytes:
//!        u32 count
//!        count x { u32 name_len,
//!                  name_len bytes of name (cp1252; two of the 47,108 carry a high byte),
//!                  u32 start, u32 end }        absolute offsets; size = end - start
//! ```
//!
//! Two measured facts decide the API. Names repeat across archives (1,451 of the 47,108), and a
//! later archive overrides an earlier one — `sf2_base29.pak` is a one-entry patch pak, so mount
//! order is content, not convenience. [`Mount`] keeps that order and resolves a name to the last
//! archive that carries it.
//!
//! **A loose file wins over every archive.** The engine opens the real file first and falls back to
//! the pak system only when that open fails (`docs/spec/SF2-PAK.md`, SF2-PAK-MOUNT): the archive
//! list it builds (`base/pak/sf2_base00.pak` through `sf2_base98.pak`, ascending) is never consulted for
//! a path that exists on disk. [`Mount::mount_loose`] adds that install root, and [`Mount::read`]
//! then tries the loose file before the overlay - the order the game uses. Eleven paths of the Gold
//! install exist both ways and nine of them differ (the inventory is in the spec).
//!
//! Every count is bounded before it is allocated, every range is checked against the file, and
//! every read is fallible: a lying archive yields a [`PakError`], never a panic or an over-read.

pub mod products;
pub mod profile;

pub use products::{Campaign, Layer, LayerMask, Product};
pub use profile::{Installs, ProductMount, ProfileError};

use std::collections::{BTreeSet, HashMap};
use std::error::Error;
use std::fmt;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// `"PAK\x01"` read little-endian.
pub const PAK_MAGIC: u32 = 0x014B_4150;
/// Fixed header: magic, `dir_offset`, `dir_size`, `dir_compressed_size`.
pub const HEADER_BYTES: usize = 16;
/// Refuse a declared directory larger than this before allocating anything for it.
pub const MAX_DIRECTORY_BYTES: usize = 64 << 20;
/// Refuse a declared entry count above this (the retail maximum is 12,498).
pub const MAX_ENTRIES: usize = 1 << 20;
/// Every directory entry costs at least this much: name length plus the two offsets.
const MIN_ENTRY_BYTES: usize = 12;
/// A name longer than this is not content, it is a corrupt length.
const MAX_NAME_BYTES: usize = 4096;

/// Everything that can go wrong while opening, resolving or reading an archive.
#[derive(Debug)]
pub enum PakError {
    /// The file could not be opened, read or seeked.
    Io(std::io::Error),
    /// The first four bytes are not `"PAK\x01"`.
    NotAPak { path: PathBuf, magic: u32 },
    /// The declared decompressed directory is larger than [`MAX_DIRECTORY_BYTES`].
    DirectoryTooLarge {
        path: PathBuf,
        declared: u32,
        limit: usize,
    },
    /// The directory decoded to a different length than the header declares.
    DirectorySize {
        path: PathBuf,
        declared: u32,
        actual: usize,
    },
    /// The zlib stream did not decode.
    DirectoryStream { path: PathBuf, source: String },
    /// The directory ended in the middle of a record.
    TruncatedDirectory { path: PathBuf, at: usize },
    /// The declared entry count cannot fit in the directory it came from.
    EntryCount {
        path: PathBuf,
        count: u32,
        directory: usize,
    },
    /// A name length is zero, absurd, or runs past the directory.
    NameLength { path: PathBuf, len: u32, at: usize },
    /// An entry's `end` is before its `start`.
    EntryReversed {
        path: PathBuf,
        name: String,
        start: u32,
        end: u32,
    },
    /// An entry's payload is not inside the archive.
    EntryOutOfBounds {
        path: PathBuf,
        name: String,
        start: u64,
        size: u64,
        file_len: u64,
    },
    /// The archive is shorter than the entry claims (changed under us since the directory was read).
    ShortRead {
        path: PathBuf,
        name: String,
        expected: u64,
        actual: u64,
    },
    /// No mounted archive carries that name.
    NotFound { name: String },
}

impl fmt::Display for PakError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(e) => write!(f, "i/o error: {e}"),
            Self::NotAPak { path, magic } => {
                write!(
                    f,
                    "{}: not an SF2 PAK (magic {magic:#010x})",
                    path.display()
                )
            }
            Self::DirectoryTooLarge {
                path,
                declared,
                limit,
            } => write!(
                f,
                "{}: directory declares {declared} bytes, above the {limit} byte limit",
                path.display()
            ),
            Self::DirectorySize {
                path,
                declared,
                actual,
            } => write!(
                f,
                "{}: directory decoded to {actual} bytes, header says {declared}",
                path.display()
            ),
            Self::DirectoryStream { path, source } => {
                write!(
                    f,
                    "{}: directory stream did not decode: {source}",
                    path.display()
                )
            }
            Self::TruncatedDirectory { path, at } => {
                write!(f, "{}: directory ends at byte {at}", path.display())
            }
            Self::EntryCount {
                path,
                count,
                directory,
            } => write!(
                f,
                "{}: {count} entries cannot fit in a {directory} byte directory",
                path.display()
            ),
            Self::NameLength { path, len, at } => write!(
                f,
                "{}: name length {len} at directory byte {at} is not a name",
                path.display()
            ),
            Self::EntryReversed {
                path,
                name,
                start,
                end,
            } => write!(
                f,
                "{}: entry {name} ends ({end}) before it starts ({start})",
                path.display()
            ),
            Self::EntryOutOfBounds {
                path,
                name,
                start,
                size,
                file_len,
            } => write!(
                f,
                "{}: entry {name} spans {start}..{}, past the {file_len} byte file",
                path.display(),
                start.saturating_add(*size)
            ),
            Self::ShortRead {
                path,
                name,
                expected,
                actual,
            } => write!(
                f,
                "{}: entry {name} read {actual} of {expected} bytes",
                path.display()
            ),
            Self::NotFound { name } => write!(f, "no mounted archive carries {name}"),
        }
    }
}

impl Error for PakError {
    fn source(&self) -> Option<&(dyn Error + 'static)> {
        match self {
            Self::Io(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for PakError {
    fn from(e: std::io::Error) -> Self {
        Self::Io(e)
    }
}

/// One record of an archive's directory. Offsets are absolute in the archive.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    name: String,
    key: String,
    start: u64,
    size: u64,
}

impl Entry {
    /// The name as the archive spells it (backslash-separated, as the installs do).
    pub fn name(&self) -> &str {
        &self.name
    }

    /// The same name lower-cased: the lookup key, since the corpus mixes case across archives.
    pub fn key(&self) -> &str {
        &self.key
    }

    /// Absolute offset of the payload in its archive.
    pub fn start(&self) -> u64 {
        self.start
    }

    /// Payload length in bytes.
    pub fn size(&self) -> u64 {
        self.size
    }
}

/// A read-only view of one PAK file: its directory, already validated against the file length.
#[derive(Debug)]
pub struct Archive {
    path: PathBuf,
    file_len: u64,
    entries: Vec<Entry>,
    by_key: HashMap<String, usize>,
}

impl Archive {
    /// Read and validate one archive's directory. Touches only the header and the directory.
    pub fn open(path: impl AsRef<Path>) -> Result<Self, PakError> {
        let path = path.as_ref().to_path_buf();
        let mut file = File::open(&path)?;
        let file_len = file.metadata()?.len();
        if file_len < HEADER_BYTES as u64 {
            return Err(PakError::TruncatedDirectory {
                path,
                at: HEADER_BYTES,
            });
        }

        let magic = read_u32(&mut file)?;
        if magic != PAK_MAGIC {
            return Err(PakError::NotAPak { path, magic });
        }
        let dir_offset = read_u32(&mut file)?;
        let dir_size = read_u32(&mut file)?;
        let dir_compressed = read_u32(&mut file)?;

        if dir_size as usize > MAX_DIRECTORY_BYTES {
            return Err(PakError::DirectoryTooLarge {
                path,
                declared: dir_size,
                limit: MAX_DIRECTORY_BYTES,
            });
        }
        let stream_end = u64::from(dir_offset).saturating_add(u64::from(dir_compressed));
        if stream_end > file_len {
            return Err(PakError::EntryOutOfBounds {
                path,
                name: "<directory>".to_string(),
                start: u64::from(dir_offset),
                size: u64::from(dir_compressed),
                file_len,
            });
        }

        file.seek(SeekFrom::Start(u64::from(dir_offset)))?;
        let mut compressed = vec![0u8; dir_compressed as usize];
        file.read_exact(&mut compressed)?;

        let declared = u64::from(dir_size);
        let mut directory = Vec::with_capacity(dir_size as usize);
        let mut decoder = flate2::read::ZlibDecoder::new(compressed.as_slice());
        (&mut decoder)
            .take(declared + 1)
            .read_to_end(&mut directory)
            .map_err(|e| PakError::DirectoryStream {
                path: path.clone(),
                source: e.to_string(),
            })?;
        if directory.len() as u64 != declared {
            return Err(PakError::DirectorySize {
                path,
                declared: dir_size,
                actual: directory.len(),
            });
        }

        let entries = parse_directory(&path, &directory, file_len)?;
        let mut by_key = HashMap::with_capacity(entries.len());
        for (index, entry) in entries.iter().enumerate() {
            // A duplicate inside one archive keeps the later record, the same rule the mount
            // overlay applies between archives.
            by_key.insert(entry.key().to_string(), index);
        }

        Ok(Self {
            path,
            file_len,
            entries,
            by_key,
        })
    }

    /// Path this archive was opened from.
    pub fn path(&self) -> &Path {
        &self.path
    }

    /// Length of the archive file in bytes.
    pub fn file_len(&self) -> u64 {
        self.file_len
    }

    /// Every record in directory order, duplicates included.
    pub fn entries(&self) -> &[Entry] {
        &self.entries
    }

    /// Resolve a name, case-insensitively.
    pub fn get(&self, name: &str) -> Option<&Entry> {
        self.by_key
            .get(&lookup_key(name))
            .and_then(|i| self.entries.get(*i))
    }

    /// Read one payload by name.
    pub fn read(&self, name: &str) -> Result<Vec<u8>, PakError> {
        let entry = self.get(name).ok_or_else(|| PakError::NotFound {
            name: name.to_string(),
        })?;
        self.read_entry(entry)
    }

    /// Read the payload of an entry this archive produced.
    pub fn read_entry(&self, entry: &Entry) -> Result<Vec<u8>, PakError> {
        let mut file = File::open(&self.path)?;
        file.seek(SeekFrom::Start(entry.start()))?;
        let mut out = Vec::new();
        (&mut file).take(entry.size()).read_to_end(&mut out)?;
        if out.len() as u64 != entry.size() {
            return Err(PakError::ShortRead {
                path: self.path.clone(),
                name: entry.name().to_string(),
                expected: entry.size(),
                actual: out.len() as u64,
            });
        }
        Ok(out)
    }
}

/// Where a name resolves under the engine's rule: a loose file first, then the archives.
#[derive(Debug)]
pub enum Source<'a> {
    /// A real file under the install root the mount was given.
    Loose(PathBuf),
    /// An entry of the last archive that carries the name.
    Pak(&'a Archive, &'a Entry),
}

/// The archives an install offers, in mount order, and the install's loose tree under them. The
/// last archive to carry a name wins; any loose file beats both.
#[derive(Debug, Default)]
pub struct Mount {
    archives: Vec<Archive>,
    loose: Option<PathBuf>,
}

impl Mount {
    /// An empty mount.
    pub fn new() -> Self {
        Self::default()
    }

    /// Mount one archive on top of what is already there.
    pub fn mount(&mut self, archive: Archive) {
        self.archives.push(archive);
    }

    /// Give the mount the install root whose loose tree the engine searches **before** the
    /// archives. `read` then returns a real file whenever one exists at the path.
    pub fn mount_loose(&mut self, dir: impl AsRef<Path>) {
        self.loose = Some(dir.as_ref().to_path_buf());
    }

    /// The install root, when one was given.
    pub fn loose_root(&self) -> Option<&Path> {
        self.loose.as_deref()
    }

    /// The real file a name names, when the loose tree under the root carries it.
    ///
    /// Windows paths are case-insensitive, so a name from a pak (lower-cased) opens the file the
    /// install spells with any case. `None` also covers a path that would leave the root: an empty
    /// component, `.`, `..` or a drive/stream colon is refused, never joined.
    pub fn loose_path(&self, name: &str) -> Option<PathBuf> {
        let mut path = self.loose.clone()?;
        let mut any = false;
        for part in name.split(['/', '\\']) {
            if part.is_empty() || part == "." || part == ".." || part.contains(':') {
                return None;
            }
            path.push(part);
            any = true;
        }
        if !any {
            return None;
        }
        path.is_file().then_some(path)
    }

    /// Resolve a name the way the engine does: the loose file first, then the last archive.
    pub fn source(&self, name: &str) -> Option<Source<'_>> {
        if let Some(path) = self.loose_path(name) {
            return Some(Source::Loose(path));
        }
        self.resolve(name).map(|(a, e)| Source::Pak(a, e))
    }

    /// Open and mount every `*.pak` of a directory in ascending file-name order — the order that
    /// makes the numbered patch paks (`sf2_base29.pak`) override the archives they patch.
    pub fn mount_dir(&mut self, dir: impl AsRef<Path>) -> Result<usize, PakError> {
        let mut paths = Vec::new();
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let path = entry.path();
            let is_pak = path
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("pak"));
            if is_pak && path.is_file() {
                paths.push(path);
            }
        }
        paths.sort();
        let count = paths.len();
        for path in paths {
            self.mount(Archive::open(path)?);
        }
        Ok(count)
    }

    /// Mounted archives, in order.
    pub fn archives(&self) -> &[Archive] {
        &self.archives
    }

    /// Total records across all archives, duplicates included.
    pub fn records(&self) -> usize {
        self.archives.iter().map(|a| a.entries().len()).sum()
    }

    /// Distinct names the mount resolves.
    pub fn key_count(&self) -> usize {
        self.keys().len()
    }

    /// The distinct lookup keys, lower-cased.
    pub fn keys(&self) -> BTreeSet<&str> {
        self.archives
            .iter()
            .flat_map(|a| a.by_key.keys().map(String::as_str))
            .collect()
    }

    /// Resolve a name to the last archive that carries it.
    pub fn resolve(&self, name: &str) -> Option<(&Archive, &Entry)> {
        let key = lookup_key(name);
        self.archives.iter().rev().find_map(|a| {
            a.by_key
                .get(&key)
                .and_then(|i| a.entries.get(*i))
                .map(|e| (a, e))
        })
    }

    /// Read a payload by name: the loose file when the install has one, else the overlay.
    pub fn read(&self, name: &str) -> Result<Vec<u8>, PakError> {
        match self.source(name) {
            Some(Source::Loose(path)) => Ok(std::fs::read(path)?),
            Some(Source::Pak(archive, entry)) => archive.read_entry(entry),
            None => Err(PakError::NotFound {
                name: name.to_string(),
            }),
        }
    }
}

fn lookup_key(name: &str) -> String {
    name.replace('/', "\\").to_ascii_lowercase()
}

fn read_u32(file: &mut File) -> Result<u32, PakError> {
    let mut bytes = [0u8; 4];
    file.read_exact(&mut bytes)?;
    Ok(u32::from_le_bytes(bytes))
}

fn parse_directory(path: &Path, directory: &[u8], file_len: u64) -> Result<Vec<Entry>, PakError> {
    let mut cursor = Cursor::new(directory);

    let count = cursor.u32(path)?;
    let fits = (directory.len() / MIN_ENTRY_BYTES).min(MAX_ENTRIES);
    if count as usize > fits {
        return Err(PakError::EntryCount {
            path: path.to_path_buf(),
            count,
            directory: directory.len(),
        });
    }

    let mut entries = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let name_len = cursor.u32(path)?;
        if name_len == 0 || name_len as usize > MAX_NAME_BYTES {
            return Err(PakError::NameLength {
                path: path.to_path_buf(),
                len: name_len,
                at: cursor.position(),
            });
        }
        let raw = cursor.take(path, name_len as usize)?;
        // Names are cp1252 — two of the 47,108 records use a high byte. Latin-1 preserves every
        // byte as one character, so a census never loses a name to a decode error.
        let name: String = raw.iter().map(|b| char::from(*b)).collect();

        let start = cursor.u32(path)?;
        let end = cursor.u32(path)?;
        let Some(size) = end.checked_sub(start) else {
            return Err(PakError::EntryReversed {
                path: path.to_path_buf(),
                name,
                start,
                end,
            });
        };
        let (start, size) = (u64::from(start), u64::from(size));
        if start.saturating_add(size) > file_len {
            return Err(PakError::EntryOutOfBounds {
                path: path.to_path_buf(),
                name,
                start,
                size,
                file_len,
            });
        }

        let key = name.replace('/', "\\").to_ascii_lowercase();
        entries.push(Entry {
            name,
            key,
            start,
            size,
        });
    }

    if cursor.remaining() != 0 {
        return Err(PakError::TruncatedDirectory {
            path: path.to_path_buf(),
            at: cursor.position(),
        });
    }
    Ok(entries)
}

/// A read position that never indexes: every step is a checked range.
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn new(data: &'a [u8]) -> Self {
        Self { data, pos: 0 }
    }

    fn position(&self) -> usize {
        self.pos
    }

    fn remaining(&self) -> usize {
        self.data.len().saturating_sub(self.pos)
    }

    fn take(&mut self, path: &Path, len: usize) -> Result<&'a [u8], PakError> {
        let end = self
            .pos
            .checked_add(len)
            .ok_or_else(|| PakError::TruncatedDirectory {
                path: path.to_path_buf(),
                at: self.pos,
            })?;
        let slice = self
            .data
            .get(self.pos..end)
            .ok_or_else(|| PakError::TruncatedDirectory {
                path: path.to_path_buf(),
                at: self.pos,
            })?;
        self.pos = end;
        Ok(slice)
    }

    fn u32(&mut self, path: &Path) -> Result<u32, PakError> {
        let bytes = self.take(path, 4)?;
        let array: [u8; 4] = bytes.try_into().map_err(|_| PakError::TruncatedDirectory {
            path: path.to_path_buf(),
            at: self.pos,
        })?;
        Ok(u32::from_le_bytes(array))
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use std::io::Write;

    /// Build an archive image: header, payloads, then a zlib directory.
    fn build_pak(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut payload = Vec::new();
        let mut records = Vec::new();
        let mut offset = HEADER_BYTES as u32;
        for (name, body) in entries {
            records.push((*name, offset, offset + body.len() as u32));
            payload.extend_from_slice(body);
            offset += body.len() as u32;
        }

        let mut directory = Vec::new();
        directory.extend_from_slice(&(entries.len() as u32).to_le_bytes());
        for (name, start, end) in &records {
            directory.extend_from_slice(&(name.len() as u32).to_le_bytes());
            directory.extend_from_slice(name.as_bytes());
            directory.extend_from_slice(&start.to_le_bytes());
            directory.extend_from_slice(&end.to_le_bytes());
        }
        let compressed = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut compressed = compressed;
        compressed.write_all(&directory).unwrap();
        let compressed = compressed.finish().unwrap();

        let mut image = Vec::new();
        image.extend_from_slice(&PAK_MAGIC.to_le_bytes());
        image.extend_from_slice(&offset.to_le_bytes());
        image.extend_from_slice(&(directory.len() as u32).to_le_bytes());
        image.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        image.extend_from_slice(&payload);
        image.extend_from_slice(&compressed);
        image
    }

    fn temp_pak(tag: &str, image: &[u8]) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("sf2-pak-{tag}-{}.pak", std::process::id()));
        std::fs::write(&path, image).unwrap();
        path
    }

    #[test]
    fn reads_payloads_by_name() {
        let image = build_pak(&[
            ("base\\data\\a.txt", b"alpha"),
            ("base\\data\\b.bin", &[0u8, 1, 2, 3, 255]),
        ]);
        let path = temp_pak("read", &image);
        let archive = Archive::open(&path).unwrap();
        assert_eq!(archive.entries().len(), 2);
        assert_eq!(archive.read("base\\data\\a.txt").unwrap(), b"alpha");
        assert_eq!(
            archive.read("BASE/data/b.bin").unwrap(),
            vec![0u8, 1, 2, 3, 255]
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn rejects_a_foreign_magic() {
        let mut image = build_pak(&[]);
        image.splice(0..4, [0xffu8, 0xff, 0xff, 0xff]);
        let path = temp_pak("magic", &image);
        let error = Archive::open(&path).unwrap_err();
        assert!(matches!(error, PakError::NotAPak { .. }), "{error}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn rejects_a_directory_that_lies_about_its_size() {
        let mut image = build_pak(&[("a", b"x")]);
        image.splice(8..12, (1u32 << 20).to_le_bytes());
        let path = temp_pak("size", &image);
        let error = Archive::open(&path).unwrap_err();
        assert!(matches!(error, PakError::DirectorySize { .. }), "{error}");
        let _ = std::fs::remove_file(&path);
    }

    /// An image whose one directory record claims a range past the end of the file.
    fn build_pak_with_bad_range(name: &str, start: u32, end: u32) -> Vec<u8> {
        let payload = b"xy";
        let mut directory = Vec::new();
        directory.extend_from_slice(&1u32.to_le_bytes());
        directory.extend_from_slice(&(name.len() as u32).to_le_bytes());
        directory.extend_from_slice(name.as_bytes());
        directory.extend_from_slice(&start.to_le_bytes());
        directory.extend_from_slice(&end.to_le_bytes());

        let mut encoder = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::fast());
        encoder.write_all(&directory).unwrap();
        let compressed = encoder.finish().unwrap();

        let dir_offset = HEADER_BYTES as u32 + payload.len() as u32;
        let mut image = Vec::new();
        image.extend_from_slice(&PAK_MAGIC.to_le_bytes());
        image.extend_from_slice(&dir_offset.to_le_bytes());
        image.extend_from_slice(&(directory.len() as u32).to_le_bytes());
        image.extend_from_slice(&(compressed.len() as u32).to_le_bytes());
        image.extend_from_slice(payload);
        image.extend_from_slice(&compressed);
        image
    }

    #[test]
    fn rejects_an_entry_past_the_end_of_the_file() {
        let image = build_pak_with_bad_range("base\\huge.bin", 16, 0xFFFF_FFF0);
        let path = temp_pak("bounds", &image);
        let error = Archive::open(&path).unwrap_err();
        assert!(
            matches!(error, PakError::EntryOutOfBounds { .. }),
            "{error}"
        );
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn rejects_a_reversed_entry() {
        let image = build_pak_with_bad_range("base\\rev.bin", 18, 16);
        let path = temp_pak("reversed", &image);
        let error = Archive::open(&path).unwrap_err();
        assert!(matches!(error, PakError::EntryReversed { .. }), "{error}");
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn overlay_prefers_the_last_mount() {
        let first = temp_pak("overlay-a", &build_pak(&[("base\\x.txt", b"old")]));
        let second = temp_pak(
            "overlay-b",
            &build_pak(&[("base\\x.txt", b"new"), ("base\\y.txt", b"y")]),
        );
        let mut mount = Mount::new();
        mount.mount(Archive::open(&first).unwrap());
        mount.mount(Archive::open(&second).unwrap());
        assert_eq!(mount.records(), 3);
        assert_eq!(mount.key_count(), 2);
        assert_eq!(mount.read("base\\x.txt").unwrap(), b"new");
        assert_eq!(mount.read("base\\y.txt").unwrap(), b"y");
        assert!(matches!(
            mount.read("base\\z.txt"),
            Err(PakError::NotFound { .. })
        ));
        let _ = std::fs::remove_file(&first);
        let _ = std::fs::remove_file(&second);
    }

    #[test]
    fn mount_dir_takes_ascending_file_names() {
        let root = std::env::temp_dir().join(format!("sf2-pak-dir-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("sf2_base01.pak"),
            build_pak(&[("d\\x", b"first")]),
        )
        .unwrap();
        std::fs::write(
            root.join("sf2_base29.pak"),
            build_pak(&[("d\\x", b"patched")]),
        )
        .unwrap();
        std::fs::write(root.join("notes.txt"), b"ignored").unwrap();

        let mut mount = Mount::new();
        assert_eq!(mount.mount_dir(&root).unwrap(), 2);
        assert_eq!(mount.read("d\\x").unwrap(), b"patched");
        let _ = std::fs::remove_dir_all(&root);
    }

    fn temp_root(tag: &str) -> PathBuf {
        let mut path = std::env::temp_dir();
        path.push(format!("sf2-pak-{tag}-{}-dir", std::process::id()));
        let _ = std::fs::remove_dir_all(&path);
        std::fs::create_dir_all(path.join("base").join("data")).unwrap();
        path
    }

    #[test]
    fn a_loose_file_wins_over_the_archive() {
        let image = build_pak(&[
            ("base\\data\\a.txt", b"pak-a"),
            ("base\\data\\c.txt", b"pak-c"),
        ]);
        let pak = temp_pak("loose-win", &image);
        let root = temp_root("loose-win");
        std::fs::write(root.join("base").join("data").join("a.txt"), b"loose-a").unwrap();
        std::fs::write(root.join("base").join("data").join("c.txt"), b"loose-c").unwrap();

        let mut mount = Mount::new();
        mount.mount(Archive::open(&pak).unwrap());
        mount.mount_loose(&root);

        // Both carry `a.txt`; the loose file answers, whatever the case of the name.
        assert_eq!(mount.read("base/data/a.txt").unwrap(), b"loose-a");
        assert!(matches!(
            mount.source("base/data/a.txt"),
            Some(Source::Loose(_))
        ));
        #[cfg(windows)]
        assert_eq!(mount.read("BASE\\DATA\\A.TXT").unwrap(), b"loose-a");

        // Remove the loose copy: the same name falls through to the archive.
        std::fs::remove_file(root.join("base").join("data").join("a.txt")).unwrap();
        assert_eq!(mount.read("base/data/a.txt").unwrap(), b"pak-a");
        assert!(matches!(
            mount.source("base/data/a.txt"),
            Some(Source::Pak(_, _))
        ));

        // A name neither carries is still a miss.
        assert!(matches!(
            mount.read("base/data/z.txt"),
            Err(PakError::NotFound { .. })
        ));
        let _ = std::fs::remove_file(&pak);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_loose_path_cannot_leave_the_root() {
        let root = temp_root("loose-escape");
        let mut mount = Mount::new();
        mount.mount_loose(&root);
        for name in [
            "..\\x",
            "base\\..\\x",
            "C:\\Windows\\x",
            "\\\\server\\x",
            "base\\",
            "",
            ".",
        ] {
            assert!(mount.loose_path(name).is_none(), "{name:?}");
        }
        assert!(mount.loose_path("base\\data\\not-there").is_none());
        let _ = std::fs::remove_dir_all(&root);
    }
}
