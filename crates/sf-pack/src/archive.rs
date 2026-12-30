// SPDX-License-Identifier: GPL-3.0-or-later
//! The archive reader: open, look up, read (`docs/spec/ASSETS-04-PACK.md`).
//!
//! Opening reads the header, the index and the name pool — never a payload — so an archive of
//! any size costs one small read and its index in memory. A lookup is a binary search over
//! the sorted names; a read is one positioned read of the entry's stored bytes, its zstd frame
//! when it has one, and the entry's crc32 over the result.
//!
//! # Threads
//!
//! [`Archive`] is `Send + Sync`: it holds the parsed index and nothing mutable. Every read
//! opens its own file handle at the entry's offset, so parallel reads never share a cursor —
//! the shape a parallel scene build needs (`crates/sf-render`'s builders read through it).
//!
//! # Memory mapping
//!
//! Deliberately not used. The measured load (ASSETS-04-PACK-4) spends its time in the zstd
//! frames, not in the system calls, and a mapping of a 12 GB archive costs address space and a
//! page fault per touched page for a read that is one `read_at` anyway. The reader keeps the
//! option open: [`Archive::open_bytes`] takes any in-memory image.

use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;

use crate::format::{
    crc32, name_of, Compression, EntryRecord, Header, PackError, HEADER_SIZE, MAX_ENTRY_BYTES,
    RECORD_SIZE,
};

/// Bytes this process's archive reader has transferred so far: headers, indexes, name pools and
/// payloads. A measurement, not a budget: a report can show that opening a package reads its
/// index only (few bytes per entry) and that the end-to-end check is what reads the payload
/// (`sf_mod::package::open` against `verify`, lane modboot19). Relaxed: a counter, no ordering.
static BYTES_READ: AtomicU64 = AtomicU64::new(0);

/// How many bytes the archive reader has transferred in this process (see [`BYTES_READ`]).
pub fn bytes_read() -> u64 {
    BYTES_READ.load(Ordering::Relaxed)
}

type ReadHook = fn(&str, usize, std::time::Duration);
static READ_HOOK: std::sync::OnceLock<ReadHook> = std::sync::OnceLock::new();

/// Report every verified entry read to `hook`: its name, its size and the time it took. A
/// measurement (the memory attribution build, mem27); set once, unset in a normal run.
pub fn set_read_hook(hook: ReadHook) {
    let _ = READ_HOOK.set(hook);
}

/// Count a completed read of `bytes` (memory images transfer nothing and do not call this).
fn note_read(bytes: u64) {
    BYTES_READ.fetch_add(bytes, Ordering::Relaxed);
}

/// Where an archive's bytes come from.
#[derive(Clone, Debug)]
pub enum Source {
    /// A file on disk: every read opens it and seeks.
    File(PathBuf),
    /// An image already in memory (a test, a small archive, a tool).
    Memory(Arc<[u8]>),
}

/// One entry of an opened archive.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ArchiveEntry {
    /// The entry's key: forward slashes, lower case, relative to the archive's root.
    pub name: String,
    /// How the payload is stored.
    pub compression: Compression,
    /// The payload's size in the file.
    pub stored_size: u64,
    /// The entry's size once read.
    pub original_size: u64,
    /// crc32 of the original bytes.
    pub crc32: u32,
    /// The payload's absolute offset in the file.
    pub payload_offset: u64,
}

/// An opened archive.
#[derive(Clone, Debug)]
pub struct Archive {
    source: Source,
    header: Header,
    /// The entries, sorted by name (the header's flag says so).
    entries: Vec<ArchiveEntry>,
    file_len: u64,
}

impl Archive {
    /// Open the archive at `path`: reads the header, the index and the names.
    pub fn open(path: impl AsRef<Path>) -> Result<Archive, PackError> {
        let path = path.as_ref().to_path_buf();
        let mut file = std::fs::File::open(&path)
            .map_err(|e| PackError::Missing(format!("{}: {e}", path.display())))?;
        let file_len = file
            .metadata()
            .map_err(|e| PackError::Missing(format!("{}: {e}", path.display())))?
            .len();
        // The regions the header names are checked against the file's length before a byte of
        // them is read: a truncated file says so instead of failing on a short read.
        let head = read_region(&mut file, 0, HEADER_SIZE as u64)?;
        let header = Header::parse(&head)?;
        header.validate(file_len)?;
        let index = read_region(&mut file, header.index_offset, header.index_length)?;
        let pool = read_region(&mut file, header.name_pool_offset, header.name_pool_length)?;
        let entries = parse_index(&header, &index, &pool, file_len)?;
        Ok(Archive {
            source: Source::File(path),
            header,
            entries,
            file_len,
        })
    }

    /// Open an archive already in memory.
    pub fn open_bytes(bytes: impl Into<Arc<[u8]>>) -> Result<Archive, PackError> {
        let bytes: Arc<[u8]> = bytes.into();
        let file_len = bytes.len() as u64;
        let header = Header::parse(&bytes)?;
        header.validate(file_len)?;
        let index = region(&bytes, header.index_offset, header.index_length)?;
        let pool = region(&bytes, header.name_pool_offset, header.name_pool_length)?;
        let entries = parse_index(&header, index, pool, file_len)?;
        Ok(Archive {
            source: Source::Memory(bytes),
            header,
            entries,
            file_len,
        })
    }

    /// The header as parsed.
    pub fn header(&self) -> &Header {
        &self.header
    }

    /// Where the bytes come from.
    pub fn source(&self) -> &Source {
        &self.source
    }

    /// The file the archive was opened from, when it is a file.
    pub fn path(&self) -> Option<&Path> {
        match &self.source {
            Source::File(p) => Some(p),
            Source::Memory(_) => None,
        }
    }

    /// The entries, sorted by name.
    pub fn entries(&self) -> &[ArchiveEntry] {
        &self.entries
    }

    /// The archive's size on disk (or in memory).
    pub fn file_len(&self) -> u64 {
        self.file_len
    }

    /// The sum of the entries' original sizes.
    pub fn original_bytes(&self) -> u64 {
        self.entries.iter().map(|e| e.original_size).sum()
    }

    /// The sum of the entries' stored sizes.
    pub fn stored_bytes(&self) -> u64 {
        self.entries.iter().map(|e| e.stored_size).sum()
    }

    /// The entry named `name` (normalised the way the packer stores it).
    pub fn entry(&self, name: &str) -> Option<&ArchiveEntry> {
        let key = crate::format::normalise_name(name)?;
        self.entries
            .binary_search_by(|e| e.name.as_str().cmp(key.as_str()))
            .ok()
            .and_then(|i| self.entries.get(i))
    }

    /// Whether the archive holds `name`.
    pub fn contains(&self, name: &str) -> bool {
        self.entry(name).is_some()
    }

    /// Read the entry named `name`, verified against its stored crc32.
    pub fn read(&self, name: &str) -> Result<Vec<u8>, PackError> {
        let entry = self
            .entry(name)
            .ok_or_else(|| PackError::Missing(name.to_string()))?;
        self.read_entry(entry)
    }

    /// The first `len` bytes (or all, if it has fewer) of the **stored** entry `name`, for a
    /// caller that reads a file's header only (PERF-01-109). `None` for a missing or a
    /// compressed entry. The bytes are **not** verified: the entry's crc32 covers the whole of
    /// it, so whoever uses the entry reads it whole with [`Archive::read`].
    pub fn read_prefix(&self, name: &str, len: usize) -> Option<Vec<u8>> {
        let entry = self.entry(name)?;
        if entry.compression != Compression::Stored {
            return None;
        }
        let len = len.min(usize::try_from(entry.stored_size).ok()?);
        match &self.source {
            Source::Memory(bytes) => {
                let start = usize::try_from(entry.payload_offset).ok()?;
                bytes
                    .get(start..start.checked_add(len)?)
                    .map(<[u8]>::to_vec)
            }
            Source::File(path) => {
                let mut file = std::fs::File::open(path).ok()?;
                file.seek(SeekFrom::Start(entry.payload_offset)).ok()?;
                let mut out = vec![0u8; len];
                file.read_exact(&mut out).ok()?;
                note_read(len as u64);
                Some(out)
            }
        }
    }

    /// A reader over this archive with **one** file handle of its own: a caller that reads many
    /// entries (a folder's textures, a loader's batch) pays one open, and a seek between two
    /// entries of the same folder is cheap. The handle belongs to the [`EntryReader`], so any
    /// number of readers — one per thread — may read at once.
    pub fn open_reader(&self) -> Result<EntryReader<'_>, PackError> {
        let file = match &self.source {
            Source::File(path) => Some(
                std::fs::File::open(path)
                    .map_err(|e| PackError::Missing(format!("{}: {e}", path.display())))?,
            ),
            Source::Memory(_) => None,
        };
        Ok(EntryReader {
            archive: self,
            file,
        })
    }

    /// Read one entry, verified against its stored crc32.
    pub fn read_entry(&self, entry: &ArchiveEntry) -> Result<Vec<u8>, PackError> {
        self.read_entry_with(entry, None)
    }

    /// A seekable reader over the entry named `name`, which must be **stored** (uncompressed):
    /// the payload's own bytes in the archive file, no inflate and no temporary copy. The video
    /// player's streams are packed this way (`videos.ofpak`) so a cutscene opens straight from the
    /// archive. `Compression::Zstd` is refused by name - a seek into an inflated stream would
    /// decode from its start anyway, so a caller that needs random access cannot use it.
    pub fn open_stored(&self, name: &str) -> Result<StoredEntry, PackError> {
        let entry = self
            .entry(name)
            .ok_or_else(|| PackError::Missing(name.to_string()))?;
        if entry.compression != Compression::Stored {
            return Err(PackError::Malformed(format!(
                "'{}' is compressed; a seekable read needs a stored entry",
                entry.name
            )));
        }
        if entry.stored_size > MAX_ENTRY_BYTES {
            return Err(PackError::Limit(format!(
                "entry '{}' stores {} bytes, the ceiling is {MAX_ENTRY_BYTES}",
                entry.name, entry.stored_size
            )));
        }
        let inner = match &self.source {
            Source::File(path) => {
                let file = std::fs::File::open(path)
                    .map_err(|e| PackError::Missing(format!("{}: {e}", path.display())))?;
                StoredInner::File {
                    file,
                    start: entry.payload_offset,
                    pos: 0,
                }
            }
            Source::Memory(bytes) => {
                let start = usize::try_from(entry.payload_offset).map_err(|_| {
                    PackError::Malformed(
                        "the entry's payload is too far into the image".to_string(),
                    )
                })?;
                StoredInner::Memory {
                    bytes: Arc::clone(bytes),
                    start,
                    pos: 0,
                }
            }
        };
        Ok(StoredEntry {
            inner,
            len: entry.stored_size,
        })
    }

    /// Read one entry through `reader` when the caller has one (a batch), else its own handle.
    fn read_entry_with(
        &self,
        entry: &ArchiveEntry,
        reader: Option<&mut std::fs::File>,
    ) -> Result<Vec<u8>, PackError> {
        let began = READ_HOOK
            .get()
            .map(|hook| (hook, std::time::Instant::now()));
        let stored = match reader {
            Some(file) => read_payload(file, entry)?,
            None => self.read_stored(entry)?,
        };
        let original = match entry.compression {
            Compression::Stored => stored,
            Compression::Zstd => {
                let want = usize::try_from(entry.original_size).map_err(|_| {
                    PackError::Limit(format!("entry '{}' is too large", entry.name))
                })?;
                zstd::bulk::decompress(&stored, want)
                    .map_err(|e| PackError::Corrupt(format!("entry '{}': zstd: {e}", entry.name)))?
            }
        };
        if original.len() as u64 != entry.original_size {
            return Err(PackError::Corrupt(format!(
                "entry '{}': {} bytes read, {} recorded",
                entry.name,
                original.len(),
                entry.original_size
            )));
        }
        let hash = crc32(&original);
        if hash != entry.crc32 {
            return Err(PackError::Corrupt(format!(
                "entry '{}': hash {hash:#010x}, stored {:#010x}",
                entry.name, entry.crc32
            )));
        }
        if let Some((hook, began)) = began {
            hook(&entry.name, original.len(), began.elapsed());
        }
        Ok(original)
    }

    /// The entry's bytes exactly as stored (still compressed when it is), unverified: the
    /// path a tool uses to copy a payload without inflating it.
    pub fn read_stored(&self, entry: &ArchiveEntry) -> Result<Vec<u8>, PackError> {
        if entry.stored_size > MAX_ENTRY_BYTES {
            return Err(PackError::Limit(format!(
                "entry '{}' stores {} bytes, the ceiling is {MAX_ENTRY_BYTES}",
                entry.name, entry.stored_size
            )));
        }
        let len = usize::try_from(entry.stored_size)
            .map_err(|_| PackError::Limit(format!("entry '{}' is too large", entry.name)))?;
        match &self.source {
            Source::Memory(bytes) => {
                let start = usize::try_from(entry.payload_offset)
                    .map_err(|_| PackError::Malformed(format!("entry '{}' offset", entry.name)))?;
                let end = start.checked_add(len).ok_or_else(|| {
                    PackError::Malformed(format!("entry '{}' offset overflows", entry.name))
                })?;
                bytes.get(start..end).map(<[u8]>::to_vec).ok_or_else(|| {
                    PackError::Corrupt(format!(
                        "entry '{}' lies past the archive's end",
                        entry.name
                    ))
                })
            }
            Source::File(path) => {
                // Its own handle: a read never shares a cursor with another thread's read.
                let mut file = std::fs::File::open(path)
                    .map_err(|e| PackError::Missing(format!("{}: {e}", path.display())))?;
                read_payload(&mut file, entry)
            }
        }
    }
}

/// The entry's stored payload through `file`, positioned at the entry's offset.
fn read_payload(file: &mut std::fs::File, entry: &ArchiveEntry) -> Result<Vec<u8>, PackError> {
    if entry.stored_size > MAX_ENTRY_BYTES {
        return Err(PackError::Limit(format!(
            "entry '{}' stores {} bytes, the ceiling is {MAX_ENTRY_BYTES}",
            entry.name, entry.stored_size
        )));
    }
    let len = usize::try_from(entry.stored_size)
        .map_err(|_| PackError::Limit(format!("entry '{}' is too large", entry.name)))?;
    file.seek(SeekFrom::Start(entry.payload_offset))
        .map_err(|e| PackError::Corrupt(format!("entry '{}': {e}", entry.name)))?;
    let mut out = vec![0u8; len];
    file.read_exact(&mut out)
        .map_err(|e| PackError::Corrupt(format!("entry '{}': {e}", entry.name)))?;
    note_read(len as u64);
    Ok(out)
}

/// A seekable reader over a **stored** (uncompressed) entry: the payload's bytes inside the
/// archive file, from its first byte to its last, with a position of its own.
///
/// The video player opens a cutscene's AV1 and Opus streams this way (`videos.ofpak`): the entry
/// is read straight out of the archive, no temporary file is extracted, and a reader may seek
/// anywhere in the stream. The decoder itself takes the whole stream in memory (the largest
/// cutscene is 26 MB), so the player reads it through this reader rather than copying the region
/// itself; a caller that decodes incrementally can seek between reads.
///
/// A zstd entry has no such read: [`Archive::open_stored`] refuses it by name, and a seek into an
/// inflated stream would have to decode from the start anyway.
#[derive(Debug)]
pub struct StoredEntry {
    inner: StoredInner,
    len: u64,
}

#[derive(Debug)]
enum StoredInner {
    /// A window `[start, start + len)` of the archive file.
    File {
        file: std::fs::File,
        start: u64,
        pos: u64,
    },
    /// A window of an in-memory archive.
    Memory {
        bytes: Arc<[u8]>,
        start: usize,
        pos: u64,
    },
}

impl StoredEntry {
    /// The entry's length in bytes.
    pub fn len(&self) -> u64 {
        self.len
    }

    /// Whether the entry is empty.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }

    /// Read the whole entry after seeking to its first byte.
    pub fn read_all(&mut self) -> Result<Vec<u8>, PackError> {
        self.seek(SeekFrom::Start(0))
            .map_err(|e| PackError::Corrupt(format!("stored entry: {e}")))?;
        let len = usize::try_from(self.len)
            .map_err(|_| PackError::Limit("stored entry is too large".to_string()))?;
        let mut out = vec![0u8; len];
        self.read_exact(&mut out)
            .map_err(|e| PackError::Corrupt(format!("stored entry: {e}")))?;
        Ok(out)
    }
}

impl Read for StoredEntry {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        let remaining = self.len.saturating_sub(match &self.inner {
            StoredInner::File { pos, .. } => *pos,
            StoredInner::Memory { pos, .. } => *pos,
        });
        let want = (buf.len() as u64).min(remaining) as usize;
        if want == 0 {
            return Ok(0);
        }
        let n = match &mut self.inner {
            StoredInner::File { file, start, pos } => {
                let at = start.saturating_add(*pos);
                file.seek(SeekFrom::Start(at))?;
                let slice = buf
                    .get_mut(..want)
                    .ok_or_else(|| std::io::Error::other("stored entry: buffer too small"))?;
                let n = file.read(slice)?;
                note_read(n as u64);
                *pos = pos.saturating_add(n as u64);
                n
            }
            StoredInner::Memory { bytes, start, pos } => {
                let from = start.saturating_add(usize::try_from(*pos).unwrap_or(usize::MAX));
                let end = from.saturating_add(want).min(bytes.len());
                let slice = bytes.get(from..end).unwrap_or(&[]);
                let n = slice.len();
                buf.get_mut(..n)
                    .ok_or_else(|| std::io::Error::other("stored entry: buffer too small"))?
                    .copy_from_slice(slice);
                *pos = pos.saturating_add(n as u64);
                n
            }
        };
        Ok(n)
    }
}

impl Seek for StoredEntry {
    fn seek(&mut self, pos: SeekFrom) -> std::io::Result<u64> {
        let len = self.len;
        let current = match &self.inner {
            StoredInner::File { pos, .. } => *pos,
            StoredInner::Memory { pos, .. } => *pos,
        };
        let target = match pos {
            SeekFrom::Start(n) => i128::from(n),
            SeekFrom::Current(n) => i128::from(current) + i128::from(n),
            SeekFrom::End(n) => i128::from(len) + i128::from(n),
        };
        let target = target.clamp(0, i128::from(len)) as u64;
        match &mut self.inner {
            StoredInner::File { pos, .. } | StoredInner::Memory { pos, .. } => *pos = target,
        }
        Ok(target)
    }
}

/// Reads entries through one file handle ([`Archive::open_reader`]).
#[derive(Debug)]
pub struct EntryReader<'a> {
    archive: &'a Archive,
    file: Option<std::fs::File>,
}

impl EntryReader<'_> {
    /// Read the entry named `name`, verified against its stored crc32.
    pub fn read(&mut self, name: &str) -> Result<Vec<u8>, PackError> {
        let entry = self
            .archive
            .entry(name)
            .ok_or_else(|| PackError::Missing(name.to_string()))?;
        self.archive.read_entry_with(entry, self.file.as_mut())
    }

    /// Read one entry of this archive, verified against its stored crc32.
    pub fn read_entry(&mut self, entry: &ArchiveEntry) -> Result<Vec<u8>, PackError> {
        self.archive.read_entry_with(entry, self.file.as_mut())
    }
}

fn region(bytes: &[u8], offset: u64, length: u64) -> Result<&[u8], PackError> {
    let start = usize::try_from(offset)
        .map_err(|_| PackError::Malformed(format!("region at {offset} is too far")))?;
    let len = usize::try_from(length)
        .map_err(|_| PackError::Malformed(format!("region of {length} bytes is too large")))?;
    let end = start
        .checked_add(len)
        .ok_or_else(|| PackError::Malformed(format!("region at {offset} overflows")))?;
    bytes
        .get(start..end)
        .ok_or_else(|| PackError::Malformed(format!("region {start}..{end} is past the end")))
}

fn read_region(file: &mut std::fs::File, offset: u64, length: u64) -> Result<Vec<u8>, PackError> {
    let len = usize::try_from(length)
        .map_err(|_| PackError::Limit(format!("index of {length} bytes is too large")))?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| PackError::Missing(e.to_string()))?;
    let mut out = vec![0u8; len];
    file.read_exact(&mut out)
        .map_err(|e| PackError::Malformed(format!("index at {offset}: {e}")))?;
    note_read(len as u64);
    Ok(out)
}

/// Parse the index records and resolve their names; the names must be strictly ascending.
fn parse_index(
    header: &Header,
    index: &[u8],
    pool: &[u8],
    file_len: u64,
) -> Result<Vec<ArchiveEntry>, PackError> {
    let count = usize::try_from(header.entry_count)
        .map_err(|_| PackError::Limit("entry count".to_string()))?;
    let mut entries: Vec<ArchiveEntry> = Vec::with_capacity(count.min(1 << 20));
    let mut previous: Option<String> = None;
    for i in 0..count {
        let at = i
            .checked_mul(RECORD_SIZE)
            .ok_or_else(|| PackError::Malformed("record offset overflows".to_string()))?;
        let record = EntryRecord::parse(index, at)?;
        let name = name_of(pool, &record)?.to_string();
        if previous.as_deref().is_some_and(|p| p >= name.as_str()) {
            return Err(PackError::Malformed(format!(
                "the index is not sorted at '{name}'"
            )));
        }
        if record.original_size > MAX_ENTRY_BYTES {
            return Err(PackError::Limit(format!(
                "entry '{name}' is {} bytes, the ceiling is {MAX_ENTRY_BYTES}",
                record.original_size
            )));
        }
        let end = record
            .payload_offset
            .checked_add(record.stored_size)
            .ok_or_else(|| PackError::Malformed(format!("entry '{name}' overflows")))?;
        if end > file_len {
            return Err(PackError::Malformed(format!(
                "entry '{name}' ends at {end}, the file is {file_len} bytes"
            )));
        }
        if record.compression == Compression::Stored && record.stored_size != record.original_size {
            return Err(PackError::Malformed(format!(
                "stored entry '{name}' is {} bytes for {} recorded",
                record.stored_size, record.original_size
            )));
        }
        previous = Some(name.clone());
        entries.push(ArchiveEntry {
            name,
            compression: record.compression,
            stored_size: record.stored_size,
            original_size: record.original_size,
            crc32: record.crc32,
            payload_offset: record.payload_offset,
        });
    }
    Ok(entries)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing, clippy::unwrap_used)]

    use super::*;
    use crate::writer::{EntryInput, PackWriter};

    fn sample() -> Vec<u8> {
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new("b/second.txt", b"second".to_vec()));
        writer.add(EntryInput::new("a/first.txt", vec![7u8; 4096]));
        writer.finish().unwrap()
    }

    #[test]
    fn an_archive_opens_by_name_and_reads_back() {
        let archive = Archive::open_bytes(sample()).unwrap();
        let names: Vec<&str> = archive.entries().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(names, ["a/first.txt", "b/second.txt"]);
        assert_eq!(archive.read("A\\First.TXT").unwrap(), vec![7u8; 4096]);
        assert_eq!(archive.read("b/second.txt").unwrap(), b"second");
        assert!(matches!(archive.read("nope"), Err(PackError::Missing(_))));
        assert!(archive.contains("b/second.txt"));
        assert!(!archive.contains(""));
    }

    #[test]
    fn a_stored_entrys_prefix_is_its_first_bytes_and_a_compressed_one_gives_none() {
        let payload: Vec<u8> = (0..=255u8).cycle().take(4096).collect();
        let mut writer = PackWriter::new();
        writer.add(EntryInput::stored("t/a.ktx2", payload.clone()));
        writer.add(EntryInput::new("t/b.txt", vec![3u8; 4096]));
        let archive = Archive::open_bytes(writer.finish().unwrap()).unwrap();
        assert_eq!(
            archive.read_prefix("t/a.ktx2", 100).unwrap(),
            payload[..100]
        );
        assert_eq!(archive.read_prefix("t/a.ktx2", 1 << 20).unwrap(), payload);
        assert!(archive.read_prefix("t/b.txt", 100).is_none());
        assert!(archive.read_prefix("t/none", 100).is_none());
    }

    #[test]
    fn a_stored_entry_can_be_seeked_and_read_without_inflating() {
        let payload: Vec<u8> = (0..=255u8).cycle().take(4096).collect();
        let mut writer = PackWriter::new();
        writer.add(EntryInput::stored("videos/intro.av1", payload.clone()));
        writer.add(EntryInput::new("videos/z.txt", vec![3u8; 4096]));
        let path =
            std::env::temp_dir().join(format!("of-pack-stored-{}.ofpak", std::process::id()));
        std::fs::write(&path, writer.finish().unwrap()).unwrap();
        for archive in [
            Archive::open(&path).unwrap(),
            Archive::open_bytes(std::fs::read(&path).unwrap()).unwrap(),
        ] {
            let mut stored = archive.open_stored("videos/intro.av1").unwrap();
            assert_eq!(stored.len(), 4096);
            assert_eq!(stored.read_all().unwrap(), payload);
            // A seek is honoured: the last 16 bytes, then back to the start.
            stored.seek(SeekFrom::End(-16)).unwrap();
            let mut tail = Vec::new();
            stored.read_to_end(&mut tail).unwrap();
            assert_eq!(tail, payload[4080..]);
            assert!(stored.read_all().unwrap() == payload);
            // A compressed entry has no seekable window: refused by name.
            assert!(archive.open_stored("videos/z.txt").is_err());
            assert!(matches!(
                archive.open_stored("absent"),
                Err(PackError::Missing(_))
            ));
        }
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn a_damaged_payload_fails_its_hash() {
        let mut bytes = sample();
        let archive = Archive::open_bytes(bytes.clone()).unwrap();
        let entry = archive.entry("b/second.txt").unwrap().clone();
        let at = entry.payload_offset as usize;
        bytes[at] ^= 0xFF;
        let damaged = Archive::open_bytes(bytes).unwrap();
        assert!(matches!(
            damaged.read("b/second.txt"),
            Err(PackError::Corrupt(_))
        ));
    }

    #[test]
    fn a_truncated_archive_is_refused() {
        let bytes = sample();
        assert!(Archive::open_bytes(bytes[..10].to_vec()).is_err());
        // Cutting into the payloads is refused. Cutting only the ZIP trailer that follows
        // them (`crate::polyglot`) is not an OFPACK truncation: the entries are whole, the
        // pack opens, and only its ZIP side is gone.
        let archive = Archive::open_bytes(bytes.clone()).unwrap();
        let last = archive.entries().last().unwrap();
        let payload_end = (last.payload_offset + last.stored_size) as usize;
        assert!(Archive::open_bytes(bytes[..payload_end - 1].to_vec()).is_err());
        let without_trailer = Archive::open_bytes(bytes[..payload_end].to_vec()).unwrap();
        assert_eq!(without_trailer.entries().len(), 2);
        assert!(!crate::polyglot::has_zip_directory(&bytes[..payload_end]));
    }

    #[test]
    fn a_reader_reads_every_entry_through_one_handle() {
        let path = std::env::temp_dir().join(format!("of-pack-batch-{}.ofpak", std::process::id()));
        let bytes = sample();
        std::fs::write(&path, &bytes).unwrap();
        let archive = Archive::open(&path).unwrap();
        let mut reader = archive.open_reader().unwrap();
        assert_eq!(reader.read("a/first.txt").unwrap(), vec![7u8; 4096]);
        assert_eq!(reader.read("b/second.txt").unwrap(), b"second");
        assert!(matches!(reader.read("absent"), Err(PackError::Missing(_))));
        // Reading on after a miss still works: the handle is positioned per entry.
        assert_eq!(reader.read("a/first.txt").unwrap(), vec![7u8; 4096]);
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn reads_from_several_threads_agree() {
        let path =
            std::env::temp_dir().join(format!("of-pack-threads-{}.ofpak", std::process::id()));
        let bytes = sample();
        std::fs::write(&path, &bytes).unwrap();
        // The file on disk is the archive, not a later test's overwrite of the same name.
        assert_eq!(std::fs::read(&path).unwrap().len(), bytes.len());
        let archive = Archive::open(&path).unwrap();
        let handles: Vec<_> = (0..8)
            .map(|_| {
                let a = archive.clone();
                std::thread::spawn(move || {
                    let mut sum = 0usize;
                    for _ in 0..20 {
                        sum += a.read("a/first.txt").map(|v| v.len()).unwrap_or(0);
                        sum += a.read("b/second.txt").map(|v| v.len()).unwrap_or(0);
                    }
                    sum
                })
            })
            .collect();
        for h in handles {
            assert_eq!(h.join().unwrap(), 20 * (4096 + 6));
        }
        let _ = std::fs::remove_file(&path);
    }
}
