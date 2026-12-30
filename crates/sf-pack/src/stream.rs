// SPDX-License-Identifier: GPL-3.0-or-later
//! The streaming packer: files on disk in, one archive file out, one file in memory at a time.
//!
//! [`crate::writer::PackWriter`] holds every payload in memory, which suits a mod (megabytes)
//! and not an install folder (hundreds of megabytes to gigabytes). The layout allows a stream:
//! the entry count, the names and so the index and name-pool sizes are known before any payload,
//! so the writer reserves the header and the index, writes the pool, streams the payloads one
//! file at a time, then seeks back and fills the index and the header. The bytes are the same
//! ones [`crate::writer::PackWriter::finish`] produces for the same entries (a test proves it).
//!
//! [`verify_files`] is the check the installer runs before it removes a loose folder: every
//! source file has an entry of its size whose stored crc32 equals the file's own crc32, and every
//! entry reads back through its payload hash.

use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::archive::Archive;
use crate::format::{
    normalise_name, Compression, Crc32, EntryRecord, Header, PackError, FLAG_SORTED, HEADER_SIZE,
    MAX_ENTRIES, MAX_ENTRY_BYTES, MAX_NAME_BYTES, PACK_VERSION, RECORD_SIZE,
};
use crate::writer::{PackedEntry, MIN_COMPRESS_BYTES, ZSTD_LEVEL};

/// File extensions whose bytes are already compressed: they are stored without a trial frame
/// (the trial costs time and never pays). `av1`/`h264`/`aac` are the converted cutscene streams,
/// which a player reads with random access: stored, so a reader can seek without inflating.
const ALREADY_COMPRESSED: [&str; 15] = [
    "ktx2", "opus", "ogg", "mp3", "png", "jpg", "jpeg", "bik", "mp4", "webm", "zip", "ofpak",
    "av1", "h264", "aac",
];

/// One file to pack.
///
/// The bytes are normally the whole file. A **range** names a run inside a container that is
/// itself a payload store (the installer's base pack takes every entry of the original's PAK
/// archives out of the archive files, without unpacking them to disk first): `offset`/`len` are
/// then the entry's payload in `path`, and `size` is the entry's size (the file's own length is
/// not it, so [`crate::verify_files`] and the setup's up-to-date check use `size`).
#[derive(Clone, Debug)]
pub struct StreamInput {
    /// The entry's name (normalised by the packer).
    pub name: String,
    /// The file on disk.
    pub path: PathBuf,
    /// The payload inside `path`, when the entry is not the whole file.
    pub range: Option<(u64, u64)>,
    /// The entry's size, when it is known without a `stat` (a range's length).
    pub size: Option<u64>,
}

impl StreamInput {
    /// The whole file at `path` as the entry `name`.
    pub fn new(name: impl Into<String>, path: impl Into<PathBuf>) -> StreamInput {
        StreamInput {
            name: name.into(),
            path: path.into(),
            range: None,
            size: None,
        }
    }

    /// The `len` bytes at `offset` inside `path` as the entry `name`.
    pub fn range(
        name: impl Into<String>,
        path: impl Into<PathBuf>,
        offset: u64,
        len: u64,
    ) -> StreamInput {
        StreamInput {
            name: name.into(),
            path: path.into(),
            range: Some((offset, len)),
            size: Some(len),
        }
    }

    /// The bytes the entry holds.
    fn read(&self) -> Result<Vec<u8>, PackError> {
        match self.range {
            None => std::fs::read(&self.path).map_err(|e| io("read", &self.path, e)),
            Some((offset, len)) => {
                let len_usize = usize::try_from(len)
                    .map_err(|_| PackError::Limit(format!("'{}' is {len} bytes", self.name)))?;
                let mut file = File::open(&self.path).map_err(|e| io("open", &self.path, e))?;
                file.seek(SeekFrom::Start(offset))
                    .map_err(|e| io("seek", &self.path, e))?;
                let mut out = vec![0u8; len_usize];
                file.read_exact(&mut out)
                    .map_err(|e| io("read", &self.path, e))?;
                Ok(out)
            }
        }
    }

    /// The crc32 and length of the entry's bytes.
    fn crc(&self) -> Result<(u32, u64), PackError> {
        match self.range {
            None => file_crc(&self.path),
            Some((offset, len)) => {
                let len_usize = usize::try_from(len)
                    .map_err(|_| PackError::Limit(format!("'{}' is {len} bytes", self.name)))?;
                let mut file = File::open(&self.path).map_err(|e| io("open", &self.path, e))?;
                file.seek(SeekFrom::Start(offset))
                    .map_err(|e| io("seek", &self.path, e))?;
                let mut buf = vec![0u8; len_usize];
                file.read_exact(&mut buf)
                    .map_err(|e| io("read", &self.path, e))?;
                let mut hasher = Crc32::new();
                hasher.update(&buf);
                Ok((hasher.finish(), len))
            }
        }
    }

    /// The entry's size: the range's length, else the file's.
    pub fn entry_size(&self) -> Result<u64, PackError> {
        if let Some(size) = self.size {
            return Ok(size);
        }
        std::fs::metadata(&self.path)
            .map(|m| m.len())
            .map_err(|e| io("stat", &self.path, e))
    }
}

/// What the packer wrote.
#[derive(Clone, Debug)]
pub struct StreamReport {
    /// One row per entry, in index order.
    pub entries: Vec<PackedEntry>,
    /// The archive file's length.
    pub file_len: u64,
}

fn io(what: &str, path: &Path, e: std::io::Error) -> PackError {
    PackError::Io(format!("{what} {}: {e}", path.display()))
}

/// Whether an entry's format is already compressed and is therefore stored without a trial frame.
pub(crate) fn stored_by_extension(name: &str) -> bool {
    name.rsplit_once('.')
        .is_some_and(|(_, ext)| ALREADY_COMPRESSED.contains(&ext))
}

/// Pack `inputs` into the new file `out`. `progress` is called with the bytes of each file as it
/// is packed; it returns alse to stop (the pack then fails with Io("cancelled")
/// and the partial file is the caller's to delete). The file is written in place: a caller that must never leave half an archive packs
/// to a temporary name and renames.
pub fn pack_files(
    out: &Path,
    inputs: Vec<StreamInput>,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<StreamReport, PackError> {
    if inputs.len() as u64 > MAX_ENTRIES {
        return Err(PackError::Limit(format!(
            "{} entries, the ceiling is {MAX_ENTRIES}",
            inputs.len()
        )));
    }
    let mut named: Vec<(String, StreamInput)> = Vec::with_capacity(inputs.len());
    for input in inputs {
        let name = normalise_name(&input.name)
            .ok_or_else(|| PackError::BadName(format!("'{}' names no file", input.name)))?;
        if name.len() > MAX_NAME_BYTES {
            return Err(PackError::BadName(format!(
                "'{name}' is {} bytes, the ceiling is {MAX_NAME_BYTES}",
                name.len()
            )));
        }
        named.push((name, input));
    }
    named.sort_by(|a, b| a.0.cmp(&b.0));
    if let Some(pair) = named
        .windows(2)
        .find(|w| w.first().zip(w.get(1)).is_some_and(|(a, b)| a.0 == b.0))
    {
        let name = pair.first().map(|p| p.0.as_str()).unwrap_or_default();
        return Err(PackError::Malformed(format!(
            "'{name}' is in the archive twice"
        )));
    }

    let mut pool: Vec<u8> = Vec::new();
    let mut name_slots: Vec<(u32, u16)> = Vec::with_capacity(named.len());
    for (name, _) in &named {
        let offset = u32::try_from(pool.len())
            .map_err(|_| PackError::Limit("the name pool is over 4 GiB".to_string()))?;
        let length = u16::try_from(name.len())
            .map_err(|_| PackError::BadName(format!("'{name}' is longer than 65535 bytes")))?;
        name_slots.push((offset, length));
        pool.extend_from_slice(name.as_bytes());
    }
    let index_offset = HEADER_SIZE as u64;
    let index_length = (named.len() as u64) * RECORD_SIZE as u64;
    let name_pool_offset = index_offset + index_length;
    let payload_offset = name_pool_offset + pool.len() as u64;

    let file = File::create(out).map_err(|e| io("create", out, e))?;
    let mut writer = BufWriter::with_capacity(1 << 20, file);
    let werr = |e: std::io::Error| io("write", out, e);
    // The header and the index are filled in at the end.
    let reserved = usize::try_from(index_offset + index_length)
        .map_err(|_| PackError::Limit("the index does not fit in memory".to_string()))?;
    writer.write_all(&vec![0u8; reserved]).map_err(werr)?;
    writer.write_all(&pool).map_err(werr)?;

    let mut records: Vec<EntryRecord> = Vec::with_capacity(named.len());
    let mut heads: Vec<crate::polyglot::Head> = Vec::with_capacity(named.len());
    let mut report: Vec<PackedEntry> = Vec::with_capacity(named.len());
    let mut at = payload_offset;
    for ((name, input), (name_offset, name_length)) in named.iter().zip(name_slots) {
        let bytes = input.read()?;
        if bytes.len() as u64 > MAX_ENTRY_BYTES {
            return Err(PackError::Limit(format!(
                "'{name}' is {} bytes, the ceiling is {MAX_ENTRY_BYTES}",
                bytes.len()
            )));
        }
        let mut hasher = Crc32::new();
        hasher.update(&bytes);
        let crc = hasher.finish();
        let try_frame = bytes.len() >= MIN_COMPRESS_BYTES && !stored_by_extension(name);
        let frame = if try_frame {
            Some(
                zstd::bulk::compress(&bytes, ZSTD_LEVEL)
                    .map_err(|e| PackError::Malformed(format!("'{name}': zstd: {e}")))?,
            )
        } else {
            None
        };
        let (compression, payload): (Compression, &[u8]) = match &frame {
            Some(frame) if frame.len() < bytes.len() => (Compression::Zstd, frame),
            _ => (Compression::Stored, &bytes),
        };
        // The ZIP local header stands before the payload; the record names the data
        // (`crate::polyglot`), the same bytes `PackWriter` writes for the same entry.
        let head = crate::polyglot::Head::new(
            name.clone(),
            compression,
            crc,
            payload.len() as u64,
            bytes.len() as u64,
            at,
        );
        let header = crate::polyglot::local_header(&head);
        writer.write_all(&header).map_err(werr)?;
        at += header.len() as u64;
        writer.write_all(payload).map_err(werr)?;
        records.push(EntryRecord {
            name_offset,
            name_length,
            compression,
            payload_offset: at,
            stored_size: payload.len() as u64,
            original_size: bytes.len() as u64,
            crc32: crc,
        });
        heads.push(head);
        report.push(PackedEntry {
            name: name.clone(),
            compression,
            original_size: bytes.len() as u64,
            stored_size: payload.len() as u64,
        });
        at += payload.len() as u64;
        if !progress(bytes.len() as u64) {
            return Err(PackError::Io("cancelled".to_string()));
        }
    }
    // The ZIP central directory and end record follow the last payload (`crate::polyglot`).
    let trailer = crate::polyglot::trailer(&heads, at);
    writer.write_all(&trailer).map_err(werr)?;
    at += trailer.len() as u64;

    let header = Header {
        version: PACK_VERSION,
        flags: FLAG_SORTED,
        entry_count: named.len() as u64,
        index_offset,
        index_length,
        payload_offset,
        name_pool_offset,
        name_pool_length: pool.len() as u64,
        reserved: 0,
        crc32: 0,
    };
    writer.seek(SeekFrom::Start(0)).map_err(werr)?;
    writer.write_all(&header.to_bytes()).map_err(werr)?;
    for record in &records {
        writer.write_all(&record.to_bytes()).map_err(werr)?;
    }
    writer.flush().map_err(werr)?;
    let file = writer
        .into_inner()
        .map_err(|e| io("flush", out, e.into_error()))?;
    file.sync_all().map_err(werr)?;
    Ok(StreamReport {
        entries: report,
        file_len: at,
    })
}

/// The crc32 of a file, streamed.
fn file_crc(path: &Path) -> Result<(u32, u64), PackError> {
    let mut file = File::open(path).map_err(|e| io("open", path, e))?;
    let mut hasher = Crc32::new();
    let mut buffer = vec![0u8; 1 << 20];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buffer).map_err(|e| io("read", path, e))?;
        if n == 0 {
            break;
        }
        hasher.update(buffer.get(..n).unwrap_or(&[]));
        total += n as u64;
    }
    Ok((hasher.finish(), total))
}

/// Check the archive at `archive_path` against the files it was packed from: the entry count,
/// each file's size and crc32 against its record, and each entry's payload through the reader
/// (which checks the stored hash). Returns the number of entries verified.
pub fn verify_files(
    archive_path: &Path,
    inputs: &[StreamInput],
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<usize, PackError> {
    let archive = Archive::open(archive_path)?;
    if archive.entries().len() != inputs.len() {
        return Err(PackError::Malformed(format!(
            "the archive holds {} entries, {} files were packed",
            archive.entries().len(),
            inputs.len()
        )));
    }
    for input in inputs {
        let name = normalise_name(&input.name)
            .ok_or_else(|| PackError::BadName(format!("'{}' names no file", input.name)))?;
        let entry = archive
            .entry(&name)
            .ok_or_else(|| PackError::Missing(name.clone()))?;
        let (crc, len) = input.crc()?;
        if entry.original_size != len || entry.crc32 != crc {
            return Err(PackError::Corrupt(format!(
                "'{name}' differs from its source file"
            )));
        }
        archive.read_entry(entry)?;
        if !progress(len) {
            return Err(PackError::Io("cancelled".to_string()));
        }
    }
    Ok(inputs.len())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::indexing_slicing)]

    use super::*;
    use crate::writer::{EntryInput, PackWriter};

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sf-pack-stream-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn the_stream_writes_the_bytes_the_in_memory_writer_writes() {
        let dir = scratch("same");
        let text = b"the quick brown fox ".repeat(100);
        let noisy: Vec<u8> = (0..3000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        std::fs::write(dir.join("b.txt"), &text).unwrap();
        std::fs::write(dir.join("a.bin"), &noisy).unwrap();
        std::fs::write(dir.join("tiny.txt"), b"hi").unwrap();
        let inputs = vec![
            StreamInput::new("z/b.txt", dir.join("b.txt")),
            StreamInput::new("a.bin", dir.join("a.bin")),
            StreamInput::new("tiny.txt", dir.join("tiny.txt")),
        ];
        let out = dir.join("out.ofpak");
        let mut seen = 0u64;
        let report = pack_files(&out, inputs.clone(), &mut |n| {
            seen += n;
            true
        })
        .unwrap();
        assert_eq!(seen, (text.len() + noisy.len() + 2) as u64);
        assert_eq!(report.entries.len(), 3);

        let mut memory = PackWriter::new();
        memory.add(EntryInput::new("z/b.txt", text.clone()));
        memory.add(EntryInput::new("a.bin", noisy.clone()));
        memory.add(EntryInput::new("tiny.txt", b"hi".to_vec()));
        assert_eq!(std::fs::read(&out).unwrap(), memory.finish().unwrap());
        assert_eq!(report.file_len, std::fs::metadata(&out).unwrap().len());

        assert_eq!(verify_files(&out, &inputs, &mut |_| true).unwrap(), 3);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_range_entry_is_packed_and_verified_from_inside_its_container() {
        let dir = scratch("range");
        // A container whose payloads are the runs [4,8) and [12,20).
        std::fs::write(dir.join("container.bin"), b"HEADaaaaHEADbbbbbbbb").unwrap();
        let inputs = vec![
            StreamInput::range("base/first.txt", dir.join("container.bin"), 4, 4),
            StreamInput::range("base/second.txt", dir.join("container.bin"), 12, 8),
        ];
        assert_eq!(inputs[1].entry_size().unwrap(), 8);
        let out = dir.join("out.ofpak");
        let report = pack_files(&out, inputs.clone(), &mut |_| true).unwrap();
        assert_eq!(report.entries.len(), 2);
        let archive = Archive::open(&out).unwrap();
        assert_eq!(archive.read("base/first.txt").unwrap(), b"aaaa");
        assert_eq!(archive.read("base/second.txt").unwrap(), b"bbbbbbbb");
        assert_eq!(verify_files(&out, &inputs, &mut |_| true).unwrap(), 2);
        // A range that runs past the container is refused, not read as a short entry.
        let past = vec![StreamInput::range(
            "base/past.txt",
            dir.join("container.bin"),
            16,
            8,
        )];
        assert!(pack_files(&dir.join("past.ofpak"), past, &mut |_| true).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn verify_catches_a_changed_source_and_a_missing_entry() {
        let dir = scratch("verify");
        std::fs::write(dir.join("a.txt"), b"alpha alpha alpha alpha").unwrap();
        let inputs = vec![StreamInput::new("a.txt", dir.join("a.txt"))];
        let out = dir.join("out.ofpak");
        pack_files(&out, inputs.clone(), &mut |_| true).unwrap();
        std::fs::write(dir.join("a.txt"), b"alpha alpha alpha alphA").unwrap();
        assert!(matches!(
            verify_files(&out, &inputs, &mut |_| true),
            Err(PackError::Corrupt(_))
        ));
        let extra = vec![inputs[0].clone(), inputs[0].clone()];
        assert!(verify_files(&out, &extra, &mut |_| true).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_duplicate_name_and_an_escape_are_refused() {
        let dir = scratch("names");
        std::fs::write(dir.join("a.txt"), b"1").unwrap();
        let one = |name: &str| StreamInput::new(name, dir.join("a.txt"));
        let out = dir.join("out.ofpak");
        assert!(matches!(
            pack_files(&out, vec![one("a.txt"), one("A.TXT")], &mut |_| true),
            Err(PackError::Malformed(_))
        ));
        assert!(matches!(
            pack_files(&out, vec![one("../x")], &mut |_| true),
            Err(PackError::BadName(_))
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_incremental_crc_matches_the_one_shot() {
        let mut h = Crc32::new();
        h.update(b"1234");
        h.update(b"56789");
        assert_eq!(h.finish(), 0xCBF4_3926);
    }
}
