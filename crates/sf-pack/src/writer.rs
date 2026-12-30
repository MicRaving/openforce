// SPDX-License-Identifier: GPL-3.0-or-later
//! The packer: entries in, one archive out (`docs/spec/ASSETS-04-PACK.md`).
//!
//! The writer decides per entry whether compressing pays: a payload that zstd does not make
//! smaller (a KTX2 already holds zstd frames, a `.bik` is its own codec) is stored verbatim,
//! so the archive never grows an entry to "compress" it. The output is deterministic: the
//! entries are sorted by name, the names are pooled in that order, the payloads follow the
//! index in that order, and nothing reads the clock or the environment.

use crate::format::{
    crc32, Compression, EntryRecord, Header, PackError, FLAG_SORTED, HEADER_SIZE, MAX_ENTRIES,
    MAX_ENTRY_BYTES, MAX_NAME_BYTES, PACK_VERSION, RECORD_SIZE,
};

/// The zstd level the packer compresses at: the fastest level that still shrinks text and
/// uncompressed pixels well (a load reads far more than it writes, so the writer may spend
/// more than the reader).
pub const ZSTD_LEVEL: i32 = 3;

/// Entries smaller than this are stored: a zstd frame's own header would cost more than it
/// saves.
pub const MIN_COMPRESS_BYTES: usize = 64;

/// One entry handed to the packer.
#[derive(Clone, Debug)]
pub struct EntryInput {
    /// The entry's name, as given (normalised by the writer).
    pub name: String,
    /// The entry's bytes.
    pub bytes: Vec<u8>,
    /// `Some(false)` forces the entry stored, `Some(true)` forces it compressed, `None` lets
    /// the writer decide by size.
    pub compress: Option<bool>,
}

impl EntryInput {
    /// An entry whose compression the writer decides.
    pub fn new(name: impl Into<String>, bytes: Vec<u8>) -> EntryInput {
        EntryInput {
            name: name.into(),
            bytes,
            compress: None,
        }
    }

    /// An entry stored verbatim (already-compressed data).
    pub fn stored(name: impl Into<String>, bytes: Vec<u8>) -> EntryInput {
        EntryInput {
            name: name.into(),
            bytes,
            compress: Some(false),
        }
    }
}

/// What the packer did with one entry (the report a `sfkit` run prints).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PackedEntry {
    pub name: String,
    pub compression: Compression,
    pub original_size: u64,
    pub stored_size: u64,
}

/// The packer.
#[derive(Debug, Default)]
pub struct PackWriter {
    entries: Vec<EntryInput>,
}

impl PackWriter {
    /// An empty packer.
    pub fn new() -> PackWriter {
        PackWriter::default()
    }

    /// Add one entry.
    pub fn add(&mut self, entry: EntryInput) {
        self.entries.push(entry);
    }

    /// How many entries are queued.
    pub fn len(&self) -> usize {
        self.entries.len()
    }

    /// Whether nothing is queued.
    pub fn is_empty(&self) -> bool {
        self.entries.is_empty()
    }

    /// Build the archive's bytes.
    pub fn finish(mut self) -> Result<Vec<u8>, PackError> {
        if self.entries.len() as u64 > MAX_ENTRIES {
            return Err(PackError::Limit(format!(
                "{} entries, the ceiling is {MAX_ENTRIES}",
                self.entries.len()
            )));
        }
        // Normalise the names, then sort: the index is searched by binary search.
        let mut named: Vec<(String, EntryInput)> = Vec::with_capacity(self.entries.len());
        for entry in self.entries.drain(..) {
            let name = crate::format::normalise_name(&entry.name)
                .ok_or_else(|| PackError::BadName(format!("'{}' names no file", entry.name)))?;
            if name.len() > MAX_NAME_BYTES {
                return Err(PackError::BadName(format!(
                    "'{name}' is {} bytes, the ceiling is {MAX_NAME_BYTES}",
                    name.len()
                )));
            }
            if entry.bytes.len() as u64 > MAX_ENTRY_BYTES {
                return Err(PackError::Limit(format!(
                    "'{name}' is {} bytes, the ceiling is {MAX_ENTRY_BYTES}",
                    entry.bytes.len()
                )));
            }
            named.push((name, entry));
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

        // The name pool, then the payloads: the offsets are known before any byte is written.
        let mut pool: Vec<u8> = Vec::new();
        let mut name_offsets: Vec<(u32, u16)> = Vec::with_capacity(named.len());
        for (name, _) in &named {
            let offset = u32::try_from(pool.len())
                .map_err(|_| PackError::Limit("the name pool is over 4 GiB".to_string()))?;
            let length = u16::try_from(name.len())
                .map_err(|_| PackError::BadName(format!("'{name}' is longer than 65535 bytes")))?;
            name_offsets.push((offset, length));
            pool.extend_from_slice(name.as_bytes());
        }

        let index_offset = HEADER_SIZE as u64;
        let index_length = (named.len() as u64) * RECORD_SIZE as u64;
        let name_pool_offset = index_offset + index_length;
        let payload_offset = name_pool_offset + pool.len() as u64;

        let mut records: Vec<EntryRecord> = Vec::with_capacity(named.len());
        let mut heads: Vec<crate::polyglot::Head> = Vec::with_capacity(named.len());
        let mut payloads: Vec<u8> = Vec::new();
        for ((name, entry), (name_offset, name_length)) in named.iter().zip(name_offsets) {
            let original = &entry.bytes;
            let compress = entry
                .compress
                .unwrap_or(original.len() >= MIN_COMPRESS_BYTES);
            let frame = if compress {
                Some(
                    zstd::bulk::compress(original, ZSTD_LEVEL)
                        .map_err(|e| PackError::Malformed(format!("'{name}': zstd: {e}")))?,
                )
            } else {
                None
            };
            // A frame that does not pay is not kept: the entry is stored instead.
            let (compression, stored) = match frame {
                Some(frame) if frame.len() < original.len() => (Compression::Zstd, frame),
                _ => (Compression::Stored, original.clone()),
            };
            // The payload stands behind its ZIP local header; the record names the data, the
            // header's owner (the pack's ZIP side) names the header (`crate::polyglot`).
            let crc = crc32(original);
            let local_offset = payload_offset + payloads.len() as u64;
            let head = crate::polyglot::Head::new(
                name.clone(),
                compression,
                crc,
                stored.len() as u64,
                original.len() as u64,
                local_offset,
            );
            payloads.extend_from_slice(&crate::polyglot::local_header(&head));
            let at = payload_offset + payloads.len() as u64;
            records.push(EntryRecord {
                name_offset,
                name_length,
                compression,
                payload_offset: at,
                stored_size: stored.len() as u64,
                original_size: original.len() as u64,
                crc32: crc,
            });
            heads.push(head);
            payloads.extend_from_slice(&stored);
        }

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
        let overhead = pool
            .len()
            .saturating_mul(2)
            .saturating_add(records.len().saturating_mul(160));
        let mut out: Vec<u8> = Vec::with_capacity(
            HEADER_SIZE
                .saturating_add(records.len() * RECORD_SIZE)
                .saturating_add(pool.len())
                .saturating_add(payloads.len())
                .saturating_add(overhead),
        );
        out.extend_from_slice(&header.to_bytes());
        for record in &records {
            out.extend_from_slice(&record.to_bytes());
        }
        out.extend_from_slice(&pool);
        out.extend_from_slice(&payloads);
        // The ZIP central directory and end record, after the last payload (`crate::polyglot`).
        let cd_offset = payload_offset + payloads.len() as u64;
        out.extend_from_slice(&crate::polyglot::trailer(&heads, cd_offset));
        Ok(out)
    }

    /// What [`PackWriter::finish`] would store, per entry — the sizes a report prints without
    /// holding the archive.
    pub fn plan(self) -> Result<Vec<PackedEntry>, PackError> {
        let bytes = self.finish()?;
        let archive = crate::archive::Archive::open_bytes(bytes)?;
        Ok(archive
            .entries()
            .iter()
            .map(|e| PackedEntry {
                name: e.name.clone(),
                compression: e.compression,
                original_size: e.original_size,
                stored_size: e.stored_size,
            })
            .collect())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::indexing_slicing, clippy::unwrap_used)]

    use super::*;
    use crate::archive::Archive;

    #[test]
    fn text_compresses_and_a_noisy_payload_is_stored() {
        let text = b"the quick brown fox jumps over the lazy dog. ".repeat(64);
        let noisy: Vec<u8> = (0..4096u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new("text.txt", text.clone()));
        writer.add(EntryInput::new("noise.bin", noisy.clone()));
        writer.add(EntryInput::new("tiny.txt", b"hi".to_vec()));
        let bytes = writer.finish().unwrap();
        let archive = Archive::open_bytes(bytes).unwrap();
        assert_eq!(archive.read("text.txt").unwrap(), text);
        assert_eq!(archive.read("noise.bin").unwrap(), noisy);
        assert_eq!(archive.read("tiny.txt").unwrap(), b"hi");
        let text_entry = archive.entry("text.txt").unwrap();
        assert_eq!(text_entry.compression, Compression::Zstd);
        assert!(text_entry.stored_size < text_entry.original_size / 4);
        assert_eq!(
            archive.entry("tiny.txt").unwrap().compression,
            Compression::Stored
        );
    }

    #[test]
    fn the_output_is_deterministic_and_sorted() {
        let build = || {
            let mut writer = PackWriter::new();
            writer.add(EntryInput::new("z/last", b"z".to_vec()));
            writer.add(EntryInput::new("a/first", b"a".to_vec()));
            writer.finish().unwrap()
        };
        let one = build();
        let two = build();
        assert_eq!(one, two);
        let archive = Archive::open_bytes(one).unwrap();
        assert_eq!(archive.entries()[0].name, "a/first");
    }

    #[test]
    fn a_duplicate_or_an_escaping_name_is_refused() {
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new("a.txt", b"1".to_vec()));
        writer.add(EntryInput::new("A.TXT", b"2".to_vec()));
        assert!(matches!(writer.finish(), Err(PackError::Malformed(_))));

        let mut writer = PackWriter::new();
        writer.add(EntryInput::new("../escape", b"x".to_vec()));
        assert!(matches!(writer.finish(), Err(PackError::BadName(_))));

        let mut writer = PackWriter::new();
        writer.add(EntryInput::new("", b"x".to_vec()));
        assert!(matches!(writer.finish(), Err(PackError::BadName(_))));
    }

    #[test]
    fn a_forced_stored_entry_stays_stored() {
        let mut writer = PackWriter::new();
        writer.add(EntryInput::stored(
            "a.txt",
            b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa"
                .to_vec(),
        ));
        let archive = Archive::open_bytes(writer.finish().unwrap()).unwrap();
        assert_eq!(
            archive.entry("a.txt").unwrap().compression,
            Compression::Stored
        );
    }

    #[test]
    fn a_pack_is_a_zip_archive_too_and_the_ofpak_reader_needs_no_trailer() {
        let text = b"the quick brown fox jumps over the lazy dog. ".repeat(64);
        let noisy: Vec<u8> = (0..4096u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 13) as u8)
            .collect();
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new("text.txt", text.clone()));
        writer.add(EntryInput::stored("noise.bin", noisy.clone()));
        writer.add(EntryInput::new("tiny.txt", b"hi".to_vec()));
        let bytes = writer.finish().unwrap();
        assert!(
            crate::polyglot::has_zip_directory(&bytes),
            "the ZIP directory is there"
        );

        // A ZIP reader lists the same entries and extracts every one: the text as zstd
        // (method 93), the rest stored (method 0).
        let dir = std::env::temp_dir().join(format!("sf-pack-polyglot-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("round.ofpak");
        std::fs::write(&path, &bytes).unwrap();
        assert!(crate::polyglot::file_has_zip_directory(&path));
        let mut zip = crate::zip::Zip::open(&path).unwrap();
        let names: Vec<&str> = zip.members.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(names, ["noise.bin", "text.txt", "tiny.txt"]);
        let members = zip.members.clone();
        assert_eq!(members[0].method, 0, "the noisy payload is stored");
        assert_eq!(members[1].method, 93, "the text is one zstd frame");
        assert_eq!(members[2].method, 0);
        assert_eq!(zip.read(&members[0]).unwrap(), noisy);
        assert_eq!(zip.read(&members[1]).unwrap(), text);
        assert_eq!(zip.read(&members[2]).unwrap(), b"hi");

        // The OFPACK side stands without the trailer: cut it away at the last payload's end
        // and the archive still opens and reads (a reader from before the ZIP side existed
        // sees exactly this file).
        let archive = Archive::open_bytes(bytes.clone()).unwrap();
        let last = archive.entries().last().unwrap();
        let payload_end = (last.payload_offset + last.stored_size) as usize;
        let cut = Archive::open_bytes(bytes[..payload_end].to_vec()).unwrap();
        assert_eq!(cut.read("text.txt").unwrap(), text);
        assert!(!crate::polyglot::has_zip_directory(&bytes[..payload_end]));
        // A trailer cut in half is refused by the ZIP reader, never a panic.
        assert!(crate::zip::Zip::open(&{
            let half = dir.join("half.ofpak");
            std::fs::write(&half, &bytes[..bytes.len() - 10]).unwrap();
            half
        })
        .is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_archive_is_valid() {
        let archive = Archive::open_bytes(PackWriter::new().finish().unwrap()).unwrap();
        assert!(archive.entries().is_empty());
        assert!(archive.read("anything").is_err());
    }
}
