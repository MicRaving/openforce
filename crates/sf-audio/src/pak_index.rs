// SPDX-License-Identifier: GPL-3.0-or-later
//! Mount the PAK archives by their **name table alone** — the affordable form of a shipping-view
//! census (WP-12 T12.3).
//!
//! [`sf_io::vfs::Vfs::add_pak`] reads a whole archive before it indexes it: the index itself is
//! only the header, the entry table and the packed names, but the call has no way to read less
//! than the file. On the shipped main-game corpus that is **3.17 GB** of transient reads
//! (`game_data\gamefiles_shard\pak\*.pak`, 23 archives, largest `sf1.pak` at 675,942,400 B), and
//! on a spinning disk it is minutes. The name table, by contrast, is a few hundred kilobytes per
//! archive: `data_area` in the header is its end, and the whole 23-archive index costs **≈3.0 MB**
//! — a factor of ~1,000.
//!
//! This module reads that prefix, parses it with the same [`PakArchive`] the full reader uses, and
//! registers the entry table through [`Vfs::add_pak_index`]. Reads of individual entries still
//! seek into the real archive (the VFS keeps the file path and absolute offsets), so a mounted
//! index serves bytes exactly as a full mount does — only the *mount* is cheap.
//!
//! # What it is not
//!
//! * It does not verify the `0x48` mount-gate CRC: that gate covers the whole name list, which is
//!   inside the prefix, but [`PakArchive::with_crc_check`] is the full-read path's job. Use
//!   [`crate::census::census_pak`] when the CRC gate itself is the point.
//! * It does not probe for zlib: every corpus entry is raw (`sf_io::pak` module docs, re-measured
//!   over 59,587 entries), and a prefix read cannot see a payload's first two bytes. The flag is
//!   registered as `false`, which is the corpus fact, and a compressed archive would surface as a
//!   decode failure downstream rather than a silent misread.

use std::path::{Path, PathBuf};

use sf_core::error::{Error, ErrorKind, R};
use sf_io::pak::PakArchive;
use sf_io::vfs::Vfs;

/// The most bytes one archive's name-table prefix may cost. `sf33.pak`'s name table ends at
/// 285,034 B and it is the largest in the corpus, so the bound is ~200× headroom and still
/// refuses a damaged `data_area` field before it drives an allocation (`AGENTS.md`, rule "No panics on input").
pub const MAX_INDEX_PREFIX_BYTES: u64 = 64 * 1024 * 1024;

/// The PAK header length — where the entry table starts (`sf_io::pak`'s `HEADER_LEN`).
const HEADER_LEN: usize = 0x5C;
/// `0x4C`: the entry count.
const OFF_COUNT: usize = 0x4C;
/// `0x54`: the data-area offset == the end of the packed name table.
const OFF_DATA_AREA: usize = 0x54;

/// What a name-table mount cost and found.
#[derive(Clone, Debug, Default)]
pub struct PakIndexMount {
    /// Archives whose name table was read and registered.
    pub archives: usize,
    /// Entries registered across those archives.
    pub entries: usize,
    /// Bytes actually read (the name-table prefixes, not the payloads).
    pub bytes_read: u64,
    /// Archives that could not be indexed, with the reason. A scan never aborts on one.
    pub skipped: Vec<(String, String)>,
}

/// Mount every `*.pak` directly under `dir` by reading its name table only.
///
/// `dir` may also be a single `.pak` file. Sub-directories are not searched, matching
/// [`crate::census::census_pak`] and its reason (this machine mirrors the archives under
/// `shard0\pak\`, and recursing would index the same 23 archives twice).
pub fn mount_pak_indices(vfs: &mut Vfs, dir: &Path) -> R<PakIndexMount> {
    let files = pak_files(dir)?;
    let mut mount = PakIndexMount::default();
    for path in files {
        match index_one(vfs, &path) {
            Ok((entries, read)) => {
                mount.archives = mount.archives.saturating_add(1);
                mount.entries = mount.entries.saturating_add(entries);
                mount.bytes_read = mount.bytes_read.saturating_add(read);
            }
            Err(e) => mount
                .skipped
                .push((path.to_string_lossy().into_owned(), e.to_string())),
        }
    }
    Ok(mount)
}

/// Index one archive into `vfs`. Returns `(entries, bytes_read)`.
fn index_one(vfs: &mut Vfs, path: &Path) -> R<(usize, u64)> {
    let meta = std::fs::metadata(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("pak index: stat {}", path.display()))
            .context(e.to_string())
    })?;
    let file_len = meta.len();
    let header = read_prefix(path, 0, HEADER_LEN as u64)?;
    let count = le32(&header, OFF_COUNT).ok_or_else(|| {
        Error::new(ErrorKind::Parse)
            .context(format!("pak index: no entry count in {}", path.display()))
    })?;
    let declared = u64::from(le32(&header, OFF_DATA_AREA).unwrap_or(0));
    let table_end = (HEADER_LEN as u64).saturating_add(u64::from(count).saturating_mul(16));
    let need = table_end.max(declared).min(file_len);
    if need > MAX_INDEX_PREFIX_BYTES {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "pak index: {} needs a {need}-byte name table, over the {MAX_INDEX_PREFIX_BYTES} bound",
            path.display()
        )));
    }
    let prefix = read_prefix(path, 0, need)?;
    let archive = PakArchive::parse(&prefix).map_err(|e| {
        Error::new(ErrorKind::Parse)
            .context(format!("pak index: parse {}", path.display()))
            .context(e.to_string())
    })?;
    let data_base = u64::try_from(archive.data_base()).unwrap_or(u64::MAX);
    let entries: Vec<(String, u64, u32, bool)> = archive
        .entries()
        .into_iter()
        .map(|e| {
            (
                e.full_path(),
                data_base.saturating_add(u64::from(e.data_offset)),
                e.file_size,
                // The corpus is all raw (`sf_io::pak`); a prefix read cannot see a payload.
                false,
            )
        })
        .collect();
    let n = entries.len();
    vfs.add_pak_index("", path, entries)?;
    Ok((n, need))
}

/// Read exactly `len` bytes at `offset`, or an `Io` error naming the file.
fn read_prefix(path: &Path, offset: u64, len: u64) -> R<Vec<u8>> {
    use std::io::{Read, Seek, SeekFrom};
    let len = usize::try_from(len).map_err(|_| {
        Error::new(ErrorKind::Limit)
            .context(format!("pak index: {} is {len} bytes", path.display()))
    })?;
    let mut file = std::fs::File::open(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("pak index: open {}", path.display()))
            .context(e.to_string())
    })?;
    file.seek(SeekFrom::Start(offset)).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("pak index: seek {} to {offset}", path.display()))
            .context(e.to_string())
    })?;
    let mut buf = vec![0u8; len];
    file.read_exact(&mut buf).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!(
                "pak index: read {len} bytes at {offset} of {}",
                path.display()
            ))
            .context(e.to_string())
    })?;
    Ok(buf)
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    let four = bytes.get(at..at.checked_add(4)?)?;
    Some(u32::from_le_bytes([
        four.first().copied()?,
        *four.get(1)?,
        *four.get(2)?,
        *four.get(3)?,
    ]))
}

/// The `.pak` files `dir` names: the single file, or every `*.pak` directly inside it, sorted.
fn pak_files(dir: &Path) -> R<Vec<PathBuf>> {
    if dir.is_file() {
        return Ok(vec![dir.to_path_buf()]);
    }
    let entries = std::fs::read_dir(dir).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("pak index: read_dir {}", dir.display()))
            .context(e.to_string())
    })?;
    let mut files: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let is_pak = path
            .extension()
            .map(|e| e.eq_ignore_ascii_case("pak"))
            .unwrap_or(false);
        if is_pak && path.is_file() {
            files.push(path);
        }
    }
    sf_io::pak::sort_mount_order(&mut files);
    Ok(files)
}
