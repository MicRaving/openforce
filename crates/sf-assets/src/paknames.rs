// SPDX-License-Identifier: GPL-3.0-or-later
//! The animation family's **names** in a PAK set's name tables.
//!
//! The corpus's loose `animation` tree is the *unpacked* view of the release; the release
//! itself ships the animation family inside its PAK archives. A question like "is this
//! figure's rig in the release?" must therefore look at the archives too, and the cheap way
//! to do that is the **name table**: every archive's entry table and packed names sit at the
//! front of the file, and the payload area starts after them.
//!
//! Reading the whole archive to learn its names would cost gigabytes (the corpus's 23
//! archives are 3.17 GB); reading the name-table prefix costs about **3 MB** in total. This
//! module reads the prefix and hands the names over — it never reads a payload, so it can
//! answer "does the release ship a file with this name?" without claiming anything about
//! the file's content.
//!
//! The parser is `sf_io::pak::PakArchive`, the same one the VFS mounts, so the names this
//! module reports are the names the game would resolve. The archive is parsed **without** the
//! CRC mount gate: the gate covers the whole name list, which a prefix read does cover, but
//! this module is a census, and a gate failure is reported rather than hidden.

use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use sf_io::pak::PakArchive;

/// The PAK header length — where the entry table starts (`sf_io::pak`'s `HEADER_LEN`).
const HEADER_LEN: u64 = 0x5C;
/// `0x4C`: the entry count.
const OFF_COUNT: usize = 0x4C;
/// `0x54`: the data-area offset — the end of the packed name table.
const OFF_DATA_AREA: usize = 0x54;
/// The bytes one entry-table row costs.
const ENTRY_LEN: u64 = 16;
/// The most bytes one archive's name-table prefix may cost.
///
/// `sf33.pak`'s name table ends at 285,034 B and it is the largest in the corpus, so the
/// bound is ~200× headroom; a damaged `data_area` field is refused before it drives an
/// allocation (`AGENTS.md`, rule "No panics on input").
pub const MAX_NAME_TABLE_BYTES: u64 = 64 * 1024 * 1024;

/// The animation names a PAK set carries.
#[derive(Clone, Debug, Default)]
pub struct PakAnimationNames {
    /// The archives whose name table was read.
    pub archives: usize,
    /// The entries the archives name in total.
    pub entries: usize,
    /// The bytes read — the name-table prefixes, never a payload.
    pub bytes_read: u64,
    /// The `.bor` entries: the archive's logical path.
    pub skeletons: Vec<String>,
    /// The `.bob` entries: the archive's logical path.
    pub clips: Vec<String>,
    /// The archives that could not be indexed, with the reason. A scan never aborts on one.
    pub skipped: Vec<(String, String)>,
}

impl PakAnimationNames {
    /// The skeleton file names, without the archive path.
    pub fn skeleton_stems(&self) -> Vec<String> {
        self.skeletons
            .iter()
            .filter_map(|path| stem_of(path))
            .collect()
    }

    /// The clip file names, without the archive path.
    pub fn clip_stems(&self) -> Vec<String> {
        self.clips.iter().filter_map(|path| stem_of(path)).collect()
    }
}

/// The file stem of an archive path (`animation\figure_human.bor` -> `figure_human`).
fn stem_of(path: &str) -> Option<String> {
    let name = path.rsplit('\\').next().unwrap_or(path);
    let stem = match name.rsplit_once('.') {
        Some((stem, _extension)) => stem,
        None => name,
    };
    if stem.is_empty() {
        None
    } else {
        Some(stem.to_string())
    }
}

/// The `.pak` files directly under `dir`, sorted by name. `dir` may also be one `.pak`.
///
/// Sub-directories are not searched: the corpus mirrors the archives under
/// `gamefiles_shard\pak\` *and* `gamefiles_shard\shard0\pak\`, and recursing would index the
/// same archives twice.
pub fn pak_files(dir: &Path) -> Vec<PathBuf> {
    if dir.is_file() {
        return vec![dir.to_path_buf()];
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut files: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_file()
                && p.extension()
                    .map(|e| e.eq_ignore_ascii_case("pak"))
                    .unwrap_or(false)
        })
        .collect();
    sf_io::pak::sort_mount_order(&mut files);
    files
}

/// Read the animation names out of every PAK under `dir`.
///
/// A scan never aborts: an archive that cannot be read or parsed is recorded in
/// [`PakAnimationNames::skipped`].
pub fn pak_animation_names(dir: &Path) -> PakAnimationNames {
    let mut names = PakAnimationNames::default();
    for path in pak_files(dir) {
        match index_one(&path) {
            Ok(found) => {
                names.archives = names.archives.saturating_add(1);
                names.entries = names.entries.saturating_add(found.entries);
                names.bytes_read = names.bytes_read.saturating_add(found.bytes_read);
                names.skeletons.extend(found.skeletons);
                names.clips.extend(found.clips);
            }
            Err(reason) => names
                .skipped
                .push((path.to_string_lossy().into_owned(), reason)),
        }
    }
    names
}

/// What one archive's name table holds.
struct ArchiveNames {
    /// The `.bor` entries.
    skeletons: Vec<String>,
    /// The `.bob` entries.
    clips: Vec<String>,
    /// The entries the archive names in total.
    entries: usize,
    /// The bytes read for the name table.
    bytes_read: u64,
}

/// Read one archive's name table and collect the animation names it carries.
fn index_one(path: &Path) -> Result<ArchiveNames, String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("stat: {e}"))?;
    let file_len = meta.len();
    let header = read_prefix(path, 0, HEADER_LEN)?;
    let count = le32(&header, OFF_COUNT).ok_or_else(|| "no entry count".to_string())?;
    let declared = u64::from(le32(&header, OFF_DATA_AREA).unwrap_or(0));
    let table_end = HEADER_LEN.saturating_add(u64::from(count).saturating_mul(ENTRY_LEN));
    let need = table_end.max(declared).min(file_len);
    if need > MAX_NAME_TABLE_BYTES {
        return Err(format!(
            "the name table needs {need} bytes, over the {MAX_NAME_TABLE_BYTES} bound"
        ));
    }
    let prefix = read_prefix(path, 0, need)?;
    let archive = PakArchive::parse(&prefix).map_err(|e| format!("parse: {e}"))?;
    let mut skeletons = Vec::new();
    let mut clips = Vec::new();
    let entries = archive.entries();
    for entry in &entries {
        let logical = entry.full_path();
        let lower = logical.to_ascii_lowercase();
        if lower.ends_with(".bor") {
            skeletons.push(logical);
        } else if lower.ends_with(".bob") {
            clips.push(logical);
        }
    }
    Ok(ArchiveNames {
        skeletons,
        clips,
        entries: entries.len(),
        bytes_read: need,
    })
}

/// Read the first `len` bytes of a file.
fn read_prefix(path: &Path, offset: u64, len: u64) -> Result<Vec<u8>, String> {
    let mut file = File::open(path).map_err(|e| format!("open: {e}"))?;
    file.seek(SeekFrom::Start(offset))
        .map_err(|e| format!("seek: {e}"))?;
    let mut buffer = vec![0u8; usize::try_from(len).unwrap_or(usize::MAX)];
    file.read_exact(&mut buffer)
        .map_err(|e| format!("read: {e}"))?;
    Ok(buffer)
}

/// The little-endian `u32` at `offset`, when the buffer holds it.
fn le32(bytes: &[u8], offset: usize) -> Option<u32> {
    let slice = bytes.get(offset..offset + 4)?;
    let mut word = [0u8; 4];
    word.copy_from_slice(slice);
    Some(u32::from_le_bytes(word))
}
