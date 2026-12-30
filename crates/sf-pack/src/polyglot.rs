// SPDX-License-Identifier: GPL-3.0-or-later
//! The ZIP-readable side of an archive (`docs/spec/ASSETS-04-PACK.md`, ASSETS-04-PACK-14;
//! evaluation in `docs/FORMATS.md` §7A).
//!
//! A pack written by this crate is a ZIP archive as well as an OFPACK archive: every entry's
//! payload is preceded by a ZIP local file header, and a central directory with the end record
//! follows the last payload. OFPACK's own index records name each payload's data offset (just
//! past its local header), so an OFPACK reader — including one built before packs carried the
//! ZIP side — reads the pack exactly as before and never looks at the trailer; a ZIP reader
//! finds the end record at the file's end, reads the central directory, and extracts each entry
//! at its local header offset. The two formats name the same bytes with the same crc32 (the
//! OFPACK crc is over the original bytes; so is ZIP's), so nothing is stored twice.
//!
//! Compression maps one to one onto ZIP methods: an OFPACK stored entry is ZIP method 0 and an
//! OFPACK zstd entry is ZIP method 93 (zstd) carrying the same zstd frame, because the payload
//! is one copy shared by both readers. 7-Zip 26.06 (measured, `docs/FORMATS.md` §7A) lists and
//! extracts both, treats the OFPACK header/index/pool as an embedded stub, and reports the
//! archive as a ZIP. Readers without method 93 list the zstd entries but cannot extract them;
//! `pack.export-zip` (sfkit) writes a plain ZIP with deflate for a pack that must open
//! everywhere.
//!
//! The ZIP64 end records are written only when a count or an offset passes the 32-bit fields
//! (a pack past 4 GiB, or past 65,535 entries); entry sizes never need them here because an
//! entry is at most [`MAX_ENTRY_BYTES`]. Mod times are the DOS epoch constant below, never the
//! clock: the writers are deterministic (`docs/spec/ASSETS-04-PACK.md` rule 7).

use std::io::Write;
use std::path::Path;

use crate::format::{Compression, PackError};

/// ZIP method 0: stored.
pub const METHOD_STORED: u16 = 0;
/// ZIP method 8: deflate (what `pack.export-zip` writes for a zstd entry; never a pack payload).
pub const METHOD_DEFLATE: u16 = 8;
/// ZIP method 93: zstd, the payload is one zstd frame.
pub const METHOD_ZSTD: u16 = 93;

/// The local file header's fixed part.
pub const LOCAL_HEADER_SIZE: usize = 30;
/// The central directory entry's fixed part.
const CENTRAL_HEADER_SIZE: usize = 46;
/// The end-of-central-directory record.
const EOCD_SIZE: usize = 22;
/// The ZIP64 end record and its locator.
const EOCD64_SIZE: usize = 56;
const EOCD64_LOCATOR_SIZE: usize = 20;

/// The DOS date of 1980-01-01 and the midnight time: the one timestamp every entry carries, so
/// the bytes never depend on when the pack was written.
const DOS_TIME: u16 = 0;
const DOS_DATE: u16 = 0x0021;

/// The ZIP method an OFPACK compression is stored under.
pub fn method_of(compression: Compression) -> u16 {
    match compression {
        Compression::Stored => METHOD_STORED,
        Compression::Zstd => METHOD_ZSTD,
    }
}

/// One entry's ZIP facts, collected while its payload is written.
#[derive(Clone, Debug)]
pub(crate) struct Head {
    pub name: String,
    pub method: u16,
    pub crc32: u32,
    /// The payload's size in the file (the zstd frame's length for a zstd entry).
    pub compressed: u64,
    /// The entry's size once read.
    pub size: u64,
    /// Where the entry's local header starts.
    pub local_offset: u64,
}

impl Head {
    pub(crate) fn new(
        name: String,
        compression: Compression,
        crc32: u32,
        compressed: u64,
        size: u64,
        local_offset: u64,
    ) -> Head {
        Head {
            name,
            method: method_of(compression),
            crc32,
            compressed,
            size,
            local_offset,
        }
    }

    /// Whether this entry needs a ZIP64 extra field (a size past the 32-bit slots; an entry
    /// here is at most 1 GiB, so in practice only a local offset can saturate).
    fn needs_zip64_sizes(&self) -> bool {
        self.size > u64::from(u32::MAX) || self.compressed > u64::from(u32::MAX)
    }

    /// The version needed to extract this entry.
    fn version_needed(&self) -> u16 {
        let base = if self.method == METHOD_ZSTD { 63 } else { 20 };
        base.max(if self.needs_zip64_sizes() { 45 } else { 0 })
    }
}

/// The extra field a local header carries: the 64-bit sizes when a size saturates its 32-bit
/// slot, in the order the format fixes (original size, then compressed size).
fn local_extra(head: &Head) -> Vec<u8> {
    let mut values: Vec<u64> = Vec::new();
    if head.size > u64::from(u32::MAX) {
        values.push(head.size);
    }
    if head.compressed > u64::from(u32::MAX) {
        values.push(head.compressed);
    }
    if values.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::with_capacity(4 + values.len() * 8);
    out.extend_from_slice(&0x0001u16.to_le_bytes());
    out.extend_from_slice(&((values.len() * 8) as u16).to_le_bytes());
    for value in values {
        out.extend_from_slice(&value.to_le_bytes());
    }
    out
}

/// The local header's length for an entry of `name_len` bytes with the given sizes.
pub(crate) fn local_header_len(name_len: usize, compressed: u64, size: u64) -> usize {
    let extra = if size > u64::from(u32::MAX) || compressed > u64::from(u32::MAX) {
        4 + 16
    } else {
        0
    };
    LOCAL_HEADER_SIZE + name_len + extra
}

/// One entry's local file header: signature, version, UTF-8 flag, method, the fixed DOS date,
/// crc32 and sizes over the original bytes, then the name.
pub(crate) fn local_header(head: &Head) -> Vec<u8> {
    let extra = local_extra(head);
    let mut out = Vec::with_capacity(LOCAL_HEADER_SIZE + head.name.len() + extra.len());
    out.extend_from_slice(&0x0403_4B50u32.to_le_bytes());
    out.extend_from_slice(&head.version_needed().to_le_bytes());
    out.extend_from_slice(&0x0800u16.to_le_bytes()); // bit 11: the name is UTF-8
    out.extend_from_slice(&head.method.to_le_bytes());
    out.extend_from_slice(&DOS_TIME.to_le_bytes());
    out.extend_from_slice(&DOS_DATE.to_le_bytes());
    out.extend_from_slice(&head.crc32.to_le_bytes());
    out.extend_from_slice(&sat32(head.compressed).to_le_bytes());
    out.extend_from_slice(&sat32(head.size).to_le_bytes());
    out.extend_from_slice(
        &u16::try_from(head.name.len())
            .unwrap_or(u16::MAX)
            .to_le_bytes(),
    );
    out.extend_from_slice(&u16::try_from(extra.len()).unwrap_or(u16::MAX).to_le_bytes());
    out.extend_from_slice(head.name.as_bytes());
    out.extend_from_slice(&extra);
    out
}

fn sat32(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

/// One entry's central directory record, with a ZIP64 extra field for every saturated slot in
/// the format's fixed order (original size, compressed size, local offset).
fn central_record(head: &Head) -> Vec<u8> {
    let mut extra_values: Vec<u64> = Vec::new();
    if head.size > u64::from(u32::MAX) {
        extra_values.push(head.size);
    }
    if head.compressed > u64::from(u32::MAX) {
        extra_values.push(head.compressed);
    }
    if head.local_offset > u64::from(u32::MAX) {
        extra_values.push(head.local_offset);
    }
    let mut extra = Vec::new();
    if !extra_values.is_empty() {
        extra.extend_from_slice(&0x0001u16.to_le_bytes());
        extra.extend_from_slice(&((extra_values.len() * 8) as u16).to_le_bytes());
        for value in &extra_values {
            extra.extend_from_slice(&value.to_le_bytes());
        }
    }
    let version = head.version_needed().max(45);
    let mut out = Vec::with_capacity(CENTRAL_HEADER_SIZE + head.name.len() + extra.len());
    out.extend_from_slice(&0x0201_4B50u32.to_le_bytes());
    out.extend_from_slice(&version.to_le_bytes()); // version made by (45 = ZIP64 capable)
    out.extend_from_slice(&head.version_needed().to_le_bytes());
    out.extend_from_slice(&0x0800u16.to_le_bytes());
    out.extend_from_slice(&head.method.to_le_bytes());
    out.extend_from_slice(&DOS_TIME.to_le_bytes());
    out.extend_from_slice(&DOS_DATE.to_le_bytes());
    out.extend_from_slice(&head.crc32.to_le_bytes());
    out.extend_from_slice(&sat32(head.compressed).to_le_bytes());
    out.extend_from_slice(&sat32(head.size).to_le_bytes());
    out.extend_from_slice(
        &u16::try_from(head.name.len())
            .unwrap_or(u16::MAX)
            .to_le_bytes(),
    );
    out.extend_from_slice(&u16::try_from(extra.len()).unwrap_or(u16::MAX).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes()); // comment length
    out.extend_from_slice(&0u16.to_le_bytes()); // disk number start
    out.extend_from_slice(&0u16.to_le_bytes()); // internal attributes
    out.extend_from_slice(&0u32.to_le_bytes()); // external attributes
    out.extend_from_slice(&sat32(head.local_offset).to_le_bytes());
    out.extend_from_slice(head.name.as_bytes());
    out.extend_from_slice(&extra);
    out
}

/// Whether the end records must be ZIP64: a count past the 16-bit slot, or an offset or size
/// past the 32-bit slots.
fn needs_zip64_end(count: usize, cd_size: u64, cd_offset: u64) -> bool {
    count > usize::from(u16::MAX)
        || cd_size > u64::from(u32::MAX)
        || cd_offset > u64::from(u32::MAX)
}

/// The trailer that follows the last payload: the central directory and the end record(s),
/// for entries whose local headers stand at their recorded offsets in a file whose central
/// directory starts at `cd_offset`.
pub(crate) fn trailer(entries: &[Head], cd_offset: u64) -> Vec<u8> {
    let mut central: Vec<u8> = Vec::new();
    for head in entries {
        central.extend_from_slice(&central_record(head));
    }
    let cd_size = central.len() as u64;
    let mut out = central;
    if needs_zip64_end(entries.len(), cd_size, cd_offset) {
        let zip64_at = cd_offset.saturating_add(cd_size);
        out.extend_from_slice(&0x0606_4B50u32.to_le_bytes());
        out.extend_from_slice(&44u64.to_le_bytes()); // record size past this field
        out.extend_from_slice(&45u16.to_le_bytes()); // version made by
        out.extend_from_slice(&45u16.to_le_bytes()); // version needed
        out.extend_from_slice(&0u32.to_le_bytes()); // this disk
        out.extend_from_slice(&0u32.to_le_bytes()); // disk of the central directory
        out.extend_from_slice(&(entries.len() as u64).to_le_bytes());
        out.extend_from_slice(&(entries.len() as u64).to_le_bytes());
        out.extend_from_slice(&cd_size.to_le_bytes());
        out.extend_from_slice(&cd_offset.to_le_bytes());
        out.extend_from_slice(&0x0706_4B50u32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes()); // disk holding the ZIP64 record
        out.extend_from_slice(&zip64_at.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes()); // total disks
    }
    let count16 = u16::try_from(entries.len()).unwrap_or(u16::MAX);
    out.extend_from_slice(&0x0605_4B50u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&count16.to_le_bytes());
    out.extend_from_slice(&count16.to_le_bytes());
    out.extend_from_slice(&sat32(cd_size).to_le_bytes());
    out.extend_from_slice(&sat32(cd_offset).to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out
}

/// The trailer's length for the same inputs, computed without building it (the patch writer's
/// verification states the file's length from the records alone).
pub(crate) fn trailer_len(entries: &[Head], cd_offset: u64) -> u64 {
    let mut len = EOCD_SIZE as u64;
    let mut cd_size: u64 = 0;
    for head in entries {
        let mut extra = 0u64;
        if head.size > u64::from(u32::MAX) {
            extra += 8;
        }
        if head.compressed > u64::from(u32::MAX) {
            extra += 8;
        }
        if head.local_offset > u64::from(u32::MAX) {
            extra += 8;
        }
        if extra > 0 {
            extra += 4;
        }
        cd_size = cd_size
            .saturating_add(CENTRAL_HEADER_SIZE as u64)
            .saturating_add(head.name.len() as u64)
            .saturating_add(extra);
    }
    if needs_zip64_end(entries.len(), cd_size, cd_offset) {
        len += (EOCD64_SIZE + EOCD64_LOCATOR_SIZE) as u64;
    }
    len.saturating_add(cd_size)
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

/// The end record found in `tail` (the file's last bytes, starting at absolute `base`):
/// `(position, count, cd size, cd offset)`, with the ZIP64 values read when the end record
/// saturates a field. `None` when no end record closes the tail exactly.
fn end_record(tail: &[u8], base: u64, file_len: u64) -> Option<(u64, u64, u64, u64)> {
    let window = tail.len().checked_sub(EOCD_SIZE)?;
    let mut at = window;
    loop {
        if le32(tail, at) == Some(0x0605_4B50) {
            let comment = usize::from(le16(tail, at + 20)?);
            let pos = base.checked_add(at as u64)?;
            if pos
                .checked_add(EOCD_SIZE as u64)?
                .checked_add(comment as u64)?
                == file_len
            {
                let mut count = u64::from(le16(tail, at + 10)?);
                let mut cd_size = u64::from(le32(tail, at + 12)?);
                let mut cd_offset = u64::from(le32(tail, at + 16)?);
                let saturated = count == u64::from(u16::MAX)
                    || cd_size == u64::from(u32::MAX)
                    || cd_offset == u64::from(u32::MAX);
                if saturated && at >= EOCD64_LOCATOR_SIZE {
                    let loc = at - EOCD64_LOCATOR_SIZE;
                    if le32(tail, loc) == Some(0x0706_4B50) {
                        let record_at = le64(tail, loc + 8)?;
                        let rel = usize::try_from(record_at.checked_sub(base)?).ok()?;
                        if le32(tail, rel) == Some(0x0606_4B50) {
                            count = le64(tail, rel + 32).unwrap_or(count);
                            cd_size = le64(tail, rel + 40).unwrap_or(cd_size);
                            cd_offset = le64(tail, rel + 48).unwrap_or(cd_offset);
                        }
                    }
                }
                return Some((pos, count, cd_size, cd_offset));
            }
        }
        if at == 0 {
            return None;
        }
        at -= 1;
    }
}

/// Whether `bytes` (a whole archive image) end in a ZIP central directory that agrees with the
/// entries' local headers: an end record closing the file exactly, its directory inside the
/// file before it, opening with a central record (or empty). Bounded and total: any shape of
/// damaged input answers `false`, never a panic.
pub fn has_zip_directory(bytes: &[u8]) -> bool {
    let Some(end) = end_record(bytes, 0, bytes.len() as u64) else {
        return false;
    };
    let (pos, _count, cd_size, cd_offset) = end;
    let Some(cd_end) = cd_offset.checked_add(cd_size) else {
        return false;
    };
    if cd_end > pos {
        return false;
    }
    if cd_size == 0 {
        return true;
    }
    let at = usize::try_from(cd_offset).unwrap_or(usize::MAX);
    le32(bytes, at) == Some(0x0201_4B50)
}

/// Whether the file at `path` ends in a ZIP central directory (see [`has_zip_directory`]),
/// reading only its tail and the directory's first signature.
pub fn file_has_zip_directory(path: &Path) -> bool {
    use std::io::{Read, Seek, SeekFrom};
    let Ok(mut file) = std::fs::File::open(path) else {
        return false;
    };
    let Ok(len) = file.metadata().map(|m| m.len()) else {
        return false;
    };
    if len < EOCD_SIZE as u64 {
        return false;
    }
    let tail_len = len.min((EOCD_SIZE + 65_535) as u64);
    let base = len - tail_len;
    let mut tail = vec![0u8; usize::try_from(tail_len).unwrap_or(0)];
    if file.seek(SeekFrom::Start(base)).is_err() || file.read_exact(&mut tail).is_err() {
        return false;
    }
    let Some((pos, _count, cd_size, cd_offset)) = end_record(&tail, base, len) else {
        return false;
    };
    let Some(cd_end) = cd_offset.checked_add(cd_size) else {
        return false;
    };
    if cd_end > pos {
        return false;
    }
    if cd_size == 0 {
        return true;
    }
    let mut sig = [0u8; 4];
    file.seek(SeekFrom::Start(cd_offset)).is_ok()
        && file.read_exact(&mut sig).is_ok()
        && u32::from_le_bytes(sig) == 0x0201_4B50
}

/// A streaming plain-ZIP writer over the same local headers and trailer: what `pack.export-zip`
/// writes for a pack that must open in every ZIP reader (a zstd entry leaves as deflate, its
/// payload recompressed by the caller). The caller hands each entry's stored payload, its
/// crc32 over the original bytes and the original size; the writer keeps only the directory
/// facts.
pub struct ZipWriter<W: Write> {
    inner: W,
    pos: u64,
    heads: Vec<Head>,
}

impl<W: Write> ZipWriter<W> {
    /// A writer at offset 0 of its output.
    pub fn new(inner: W) -> ZipWriter<W> {
        ZipWriter {
            inner,
            pos: 0,
            heads: Vec::new(),
        }
    }

    /// Write one entry: its local header, then `payload` (stored bytes for method 0, a deflate
    /// stream for method 8, a zstd frame for method 93).
    pub fn entry(
        &mut self,
        name: &str,
        method: u16,
        crc32: u32,
        size: u64,
        payload: &[u8],
    ) -> Result<(), PackError> {
        if name.is_empty() || name.len() > 65535 {
            return Err(PackError::BadName(format!("'{name}' is no ZIP entry name")));
        }
        let head = Head {
            name: name.to_string(),
            method,
            crc32,
            compressed: payload.len() as u64,
            size,
            local_offset: self.pos,
        };
        let header = local_header(&head);
        self.inner
            .write_all(&header)
            .map_err(|e| PackError::Io(format!("write '{name}': {e}")))?;
        self.inner
            .write_all(payload)
            .map_err(|e| PackError::Io(format!("write '{name}': {e}")))?;
        self.pos = self
            .pos
            .checked_add((header.len() + payload.len()) as u64)
            .ok_or_else(|| PackError::Limit("the ZIP archive overflows".to_string()))?;
        self.heads.push(head);
        Ok(())
    }

    /// Write the central directory and end record, returning the finished writer.
    pub fn finish(mut self) -> Result<W, PackError> {
        let bytes = trailer(&self.heads, self.pos);
        self.inner
            .write_all(&bytes)
            .map_err(|e| PackError::Io(format!("write the ZIP directory: {e}")))?;
        self.inner
            .flush()
            .map_err(|e| PackError::Io(format!("write the ZIP directory: {e}")))?;
        Ok(self.inner)
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;

    fn head(
        name: &str,
        compression: Compression,
        crc: u32,
        stored: u64,
        size: u64,
        at: u64,
    ) -> Head {
        Head::new(name.to_string(), compression, crc, stored, size, at)
    }

    #[test]
    fn a_trailer_agrees_with_its_length_and_zip64_only_when_needed() {
        let heads = vec![
            head("a.txt", Compression::Stored, 1, 3, 3, 80),
            head("dir/b.txt", Compression::Zstd, 2, 9, 100, 200),
        ];
        let plain = trailer(&heads, 400);
        assert_eq!(plain.len() as u64, trailer_len(&heads, 400));
        assert_eq!(le32(&plain, plain.len() - 22), Some(0x0605_4B50));
        // A directory past 4 GiB (or a count past 65,535) takes the ZIP64 end records.
        let big = trailer(&heads, 0x1_0000_0000);
        assert_eq!(big.len() as u64, trailer_len(&heads, 0x1_0000_0000));
        assert_eq!(big.len(), plain.len() + EOCD64_SIZE + EOCD64_LOCATOR_SIZE);
        let cd = big.len() - EOCD_SIZE - EOCD64_LOCATOR_SIZE - EOCD64_SIZE;
        assert_eq!(le32(&big, cd), Some(0x0606_4B50), "the ZIP64 end record");
        assert_eq!(
            le64(&big, cd + 48),
            Some(0x1_0000_0000),
            "its directory offset"
        );
        assert_eq!(
            le32(&big, cd + EOCD64_SIZE),
            Some(0x0706_4B50),
            "the locator"
        );
        assert_eq!(
            le64(&big, cd + EOCD64_SIZE + 8),
            Some(0x1_0000_0000 + 2 * 46 + 5 + 9),
            "the locator names the ZIP64 record at cd_offset + cd_size"
        );
        // An entry past 4 GiB carries its offset in a central ZIP64 extra field.
        let far = vec![head("far.bin", Compression::Stored, 3, 3, 3, 0x1_0000_0010)];
        let bytes = trailer(&far, 500);
        assert_eq!(bytes.len() as u64, trailer_len(&far, 500));
        assert_eq!(le32(&bytes, 0), Some(0x0201_4B50));
        assert_eq!(
            le32(&bytes, 42),
            Some(u32::MAX),
            "the offset slot saturates"
        );
        assert_eq!(
            le16(&bytes, 30),
            Some(12),
            "extra: id, length and the one offset value"
        );
        assert_eq!(le64(&bytes, 46 + 7 + 4), Some(0x1_0000_0010));
    }

    #[test]
    fn a_local_header_is_the_length_it_states() {
        let h = head("a/b.txt", Compression::Zstd, 0xDEAD, 9, 100, 80);
        let bytes = local_header(&h);
        assert_eq!(bytes.len(), local_header_len(7, 9, 100));
        assert_eq!(le32(&bytes, 0), Some(0x0403_4B50));
        assert_eq!(le16(&bytes, 4), Some(63), "zstd needs version 6.3");
        assert_eq!(le16(&bytes, 6), Some(0x0800), "the UTF-8 flag");
        assert_eq!(le16(&bytes, 8), Some(METHOD_ZSTD));
        assert_eq!(le32(&bytes, 14), Some(0xDEAD));
        assert_eq!(le32(&bytes, 18), Some(9));
        assert_eq!(le32(&bytes, 22), Some(100));
        assert_eq!(&bytes[30..], b"a/b.txt");
    }

    #[test]
    fn has_zip_directory_reads_what_the_writers_write_and_refuses_the_rest() {
        let heads = vec![head("a.txt", Compression::Stored, 1, 3, 3, 11)];
        let mut image = vec![0u8; 11];
        image.extend_from_slice(&local_header(&heads[0]));
        image.extend_from_slice(b"abc");
        let cd_at = image.len() as u64;
        image.extend_from_slice(&trailer(&heads, cd_at));
        assert!(has_zip_directory(&image));
        // Truncated, junk and empty images answer false, never panic.
        assert!(!has_zip_directory(&image[..image.len() - 1]));
        assert!(!has_zip_directory(
            b"OFPACK\0\x01 and then nothing at all........"
        ));
        assert!(!has_zip_directory(b""));
        assert!(!has_zip_directory(&[0u8; 21]));
        // A directory offset past the end record is not a directory.
        let mut wrong = trailer(&heads, 0xFFFF_FFF0);
        wrong.extend_from_slice(&[0u8; 32]);
        assert!(!has_zip_directory(&wrong));
    }

    #[test]
    fn a_written_plain_zip_stream_reads_back_through_the_zip_reader() {
        use crate::zip::Zip;
        use std::io::Write as _;
        let stored = b"plain stored bytes".to_vec();
        let mut enc =
            flate2::write::DeflateEncoder::new(Vec::new(), flate2::Compression::default());
        enc.write_all(b"deflate me deflate me deflate me").unwrap();
        let deflated = enc.finish().unwrap();
        let mut out: Vec<u8> = Vec::new();
        {
            let mut w = ZipWriter::new(&mut out);
            w.entry(
                "a.txt",
                METHOD_STORED,
                crc_of(&stored),
                stored.len() as u64,
                &stored,
            )
            .unwrap();
            w.entry(
                "b.txt",
                METHOD_DEFLATE,
                crc_of(b"deflate me deflate me deflate me"),
                33,
                &deflated,
            )
            .unwrap();
            w.finish().unwrap();
        }
        let dir = std::env::temp_dir().join(format!("sf-pack-zipwriter-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("plain.zip");
        std::fs::write(&path, &out).unwrap();
        assert!(file_has_zip_directory(&path));
        let mut zip = Zip::open(&path).unwrap();
        assert_eq!(zip.members.len(), 2);
        let members = zip.members.clone();
        assert_eq!(zip.read(&members[0]).unwrap(), stored);
        assert_eq!(
            zip.read(&members[1]).unwrap(),
            b"deflate me deflate me deflate me"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    fn crc_of(bytes: &[u8]) -> u32 {
        crate::format::crc32(bytes)
    }
}
