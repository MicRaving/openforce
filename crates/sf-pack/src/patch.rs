// SPDX-License-Identifier: GPL-3.0-or-later
//! Patching an archive without unpacking it (`docs/spec/ASSETS-04-PACK.md`, ASSETS-04-PACK-12).
//!
//! The archive has no free space and its index is written once, so a change is a **rewrite**:
//! the entries that stay are copied from the old file to the new one, the dropped ones are left
//! out, the replacement files are framed as the packer frames them, and the new index and header
//! are written last. Every payload byte of a kept entry moves as a byte **range** - nothing is
//! inflated to change it, so a 4.5 GB pack of stored KTX2 files costs one read and one write.
//!
//! # The order of a patch
//!
//! 1. Read the old index, decide the final entry list; a name that is not in the archive is
//!    refused (or reported, with [`PatchPlan::allow_missing`]).
//! 2. Write the new file beside the target: header and index reserved, the name pool, then each
//!    payload in name order. A kept **stored** entry is hashed while it is copied and its crc32
//!    is compared with the record: a payload that no longer matches its hash is not copied into
//!    a new pack.
//! 3. Write the index and the header, flush and `sync_all`.
//! 4. Read the new file back through [`crate::Archive`]: every entry must have the size, the
//!    compression and the crc32 it was written with, every **compressed** entry is inflated and
//!    checked against its crc32, and the payloads with their ZIP local headers and the ZIP
//!    trailer must end exactly at the file's length, the trailer findable by a ZIP reader.
//! 5. Rename the temporary over the target - the one step that changes anything the caller can
//!    see. A stop (the progress callback returns `false`), an I/O error or a failed verification
//!    removes the temporary and leaves the target exactly as it was.

use std::collections::{BTreeMap, BTreeSet};
use std::fs::File;
use std::io::{BufWriter, Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};

use crate::archive::Archive;
use crate::format::{
    normalise_name, Compression, Crc32, EntryRecord, Header, PackError, FLAG_SORTED, HEADER_SIZE,
    MAX_ENTRIES, MAX_ENTRY_BYTES, MAX_NAME_BYTES, PACK_VERSION, RECORD_SIZE,
};
use crate::stream::stored_by_extension;
use crate::writer::{MIN_COMPRESS_BYTES, ZSTD_LEVEL};

/// The bytes one copy between the old archive and the new one moves at a time: one buffer per
/// patch, whatever the archive's size.
const COPY_CHUNK: usize = 1 << 20;

/// One entry a patch writes from a file on disk.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PatchFile {
    /// The archive name (normalised by the patch: forward slashes, lower case).
    pub name: String,
    /// The file the entry's bytes come from.
    pub path: PathBuf,
}

impl PatchFile {
    /// The file at `path` as the entry `name`.
    pub fn new(name: impl Into<String>, path: impl Into<PathBuf>) -> PatchFile {
        PatchFile {
            name: name.into(),
            path: path.into(),
        }
    }
}

/// What a patch changes: the entries it drops and the entries it writes from files.
///
/// A `replace` name the archive already holds replaces that entry in place; one it does not hold
/// is added. A `remove` name must exist unless [`PatchPlan::allow_missing`] is set - a caller
/// that cleans up "whatever of these is still there" sets it and reads the names it did not find
/// from [`PatchReport::missing`].
#[derive(Clone, Debug, Default)]
pub struct PatchPlan {
    removals: Vec<String>,
    replacements: Vec<PatchFile>,
    /// Ignore a removal of an entry the archive does not hold (report it instead).
    pub allow_missing: bool,
}

impl PatchPlan {
    /// An empty plan.
    pub fn new() -> PatchPlan {
        PatchPlan::default()
    }

    /// Drop the entry `name`.
    pub fn remove(&mut self, name: impl Into<String>) -> &mut PatchPlan {
        self.removals.push(name.into());
        self
    }

    /// Write the entry `name` from the file at `path`, replacing it or adding it.
    pub fn replace(&mut self, name: impl Into<String>, path: impl Into<PathBuf>) -> &mut PatchPlan {
        self.replacements.push(PatchFile::new(name, path));
        self
    }

    /// Whether the plan asks for nothing (a patch would rewrite the archive unchanged).
    pub fn is_empty(&self) -> bool {
        self.removals.is_empty() && self.replacements.is_empty()
    }

    /// How many entries the plan drops.
    pub fn removals(&self) -> usize {
        self.removals.len()
    }

    /// How many entries the plan writes from a file.
    pub fn replacements(&self) -> usize {
        self.replacements.len()
    }
}

/// What a patch did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PatchReport {
    /// The entries in the new archive.
    pub entries: usize,
    /// Entries the plan dropped.
    pub removed: usize,
    /// Entries the plan wrote from a file that the archive already held.
    pub replaced: usize,
    /// Entries the plan wrote from a file that the archive did not hold.
    pub added: usize,
    /// Removals [`PatchPlan::allow_missing`] let through: names the archive did not hold.
    pub missing: Vec<String>,
    /// The archive's size after the patch.
    pub archive_bytes: u64,
    /// Payload bytes the kept entries contributed, copied as ranges from the old file.
    pub copied_bytes: u64,
    /// Payload bytes the new entries contributed.
    pub written_bytes: u64,
    /// Entries whose size and crc32 were checked in the written file (all of them).
    pub verified_entries: usize,
    /// Bytes inflated to check a compressed entry's crc32 (stored entries were hashed while
    /// their payload was copied, so they cost no second read).
    pub verified_bytes: u64,
}

/// One entry of the new archive, before it is written.
struct PlannedEntry {
    name: String,
    name_offset: u32,
    name_length: u16,
    payload: Payload,
}

/// Where a planned entry's payload comes from.
enum Payload {
    /// An entry of an existing archive, copied by its byte range; `source` indexes the
    /// archives the writer was given (a patch has one: the old archive).
    Kept {
        source: usize,
        offset: u64,
        stored_size: u64,
        compression: Compression,
        original_size: u64,
        crc32: u32,
    },
    /// A file the patch frames when it writes the entry.
    File(PathBuf),
}

/// The final entry list and the layout facts that need no payload: the pool, the reserved word
/// of the old header, and the counts the report names.
struct Prepared {
    entries: Vec<PlannedEntry>,
    pool: Vec<u8>,
    reserved: u64,
    removed: usize,
    replaced: usize,
    added: usize,
    missing: Vec<String>,
}

/// What the writer produced, for the verifier.
struct Written {
    names: Vec<String>,
    records: Vec<EntryRecord>,
    /// The entries' ZIP facts (`crate::polyglot`): the verifier recomputes the trailer's
    /// length from them rather than trusting the written bytes' own account of it.
    heads: Vec<crate::polyglot::Head>,
    report: PatchReport,
}

fn io(what: &str, path: &Path, e: std::io::Error) -> PackError {
    PackError::Io(format!("{what} {}: {e}", path.display()))
}

/// The archive name a plan names, normalised the way the packer stores it.
fn checked_name(raw: &str) -> Result<String, PackError> {
    let name =
        normalise_name(raw).ok_or_else(|| PackError::BadName(format!("'{raw}' names no entry")))?;
    if name.len() > MAX_NAME_BYTES {
        return Err(PackError::BadName(format!(
            "'{name}' is {} bytes, the ceiling is {MAX_NAME_BYTES}",
            name.len()
        )));
    }
    Ok(name)
}

/// The temporary a patch writes beside its target: a half-written archive is never the target.
fn temp_beside(target: &Path) -> PathBuf {
    target.with_extension(format!("{}.tmp", crate::PACK_EXTENSION))
}

/// Patch the archive at `pack`: apply `plan`, write the result to `out` (the pack itself when
/// `None`), verify every entry, and only then rename the temporary over the target. `progress`
/// is called with the payload bytes copied or written and then with the bytes inflated for a
/// compressed entry's check; it returns `false` to stop, which is an error and leaves the target
/// untouched.
pub fn patch_archive(
    pack: &Path,
    plan: &PatchPlan,
    out: Option<&Path>,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<PatchReport, PackError> {
    let archive = Archive::open(pack)?;
    let prepared = prepare(&archive, plan)?;
    let target = out.unwrap_or(pack);
    let temp = temp_beside(target);
    let _ = std::fs::remove_file(&temp);
    let sources = [pack.to_path_buf()];
    let written = match write_archive(&sources, &prepared, &temp, progress) {
        Ok(written) => written,
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            return Err(e);
        }
    };
    drop(archive);
    finish(written, &temp, target, progress)
}

/// Verify the written temporary and only then rename it over `target`.
fn finish(
    written: Written,
    temp: &Path,
    target: &Path,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<PatchReport, PackError> {
    let mut report = written.report.clone();
    if let Err(e) = verify_written(&written, temp, &mut report, progress) {
        let _ = std::fs::remove_file(temp);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(temp, target) {
        let _ = std::fs::remove_file(temp);
        return Err(io("replace", target, e));
    }
    report.archive_bytes = std::fs::metadata(target).map_or(report.archive_bytes, |m| m.len());
    Ok(report)
}

/// One entry of a composed archive: where its payload comes from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ComposeEntry {
    /// The entry `name` of the archive at `pack`, copied as it is stored (no re-encode).
    Copy { name: String, pack: PathBuf },
    /// A file on disk, framed as the packer frames it.
    File(PatchFile),
}

/// Build a new archive at `out` from entries of other archives and from files: the same
/// range copy, crc32 checks, verification and temporary-then-rename as [`patch_archive`]`.
/// `out` may be one of the source archives; it is replaced only after the new one verified.
/// An entry named twice, or one its archive lacks, is refused before anything is written.
pub fn compose_archive(
    entries: &[ComposeEntry],
    out: &Path,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<PatchReport, PackError> {
    let mut sources: Vec<PathBuf> = Vec::new();
    let mut open: Vec<Archive> = Vec::new();
    let mut seen: BTreeSet<String> = BTreeSet::new();
    let mut planned: Vec<PlannedEntry> = Vec::with_capacity(entries.len());
    for item in entries {
        let (name, payload) = match item {
            ComposeEntry::Copy { name, pack } => {
                let name = checked_name(name)?;
                let source = match sources.iter().position(|s| s == pack) {
                    Some(at) => at,
                    None => {
                        open.push(Archive::open(pack)?);
                        sources.push(pack.clone());
                        sources.len() - 1
                    }
                };
                let entry = open
                    .get(source)
                    .and_then(|a| a.entry(&name))
                    .ok_or_else(|| PackError::Missing(name.clone()))?;
                if entry.stored_size > MAX_ENTRY_BYTES || entry.original_size > MAX_ENTRY_BYTES {
                    return Err(PackError::Limit(format!(
                        "entry '{name}' is larger than {MAX_ENTRY_BYTES} bytes"
                    )));
                }
                let payload = Payload::Kept {
                    source,
                    offset: entry.payload_offset,
                    stored_size: entry.stored_size,
                    compression: entry.compression,
                    original_size: entry.original_size,
                    crc32: entry.crc32,
                };
                (name, payload)
            }
            ComposeEntry::File(file) => {
                (checked_name(&file.name)?, Payload::File(file.path.clone()))
            }
        };
        if !seen.insert(name.clone()) {
            return Err(PackError::Malformed(format!("'{name}' is composed twice")));
        }
        planned.push(PlannedEntry {
            name,
            name_offset: 0,
            name_length: 0,
            payload,
        });
    }
    let added = planned.len();
    let (entries, pool) = lay_out(planned)?;
    let prepared = Prepared {
        entries,
        pool,
        reserved: 0,
        removed: 0,
        replaced: 0,
        added,
        missing: Vec::new(),
    };
    drop(open);
    let temp = temp_beside(out);
    let _ = std::fs::remove_file(&temp);
    let written = match write_archive(&sources, &prepared, &temp, progress) {
        Ok(written) => written,
        Err(e) => {
            let _ = std::fs::remove_file(&temp);
            return Err(e);
        }
    };
    finish(written, &temp, out, progress)
}

/// Decide the final entry list, the name pool and the payload slots (no payload is read here).
fn prepare(archive: &Archive, plan: &PatchPlan) -> Result<Prepared, PackError> {
    let mut remove: BTreeSet<String> = BTreeSet::new();
    for raw in &plan.removals {
        remove.insert(checked_name(raw)?);
    }
    let mut replace: BTreeMap<String, PathBuf> = BTreeMap::new();
    for file in &plan.replacements {
        let name = checked_name(&file.name)?;
        if replace.insert(name.clone(), file.path.clone()).is_some() {
            return Err(PackError::Malformed(format!(
                "'{name}' is replaced twice in one patch"
            )));
        }
    }
    let mut missing: Vec<String> = Vec::new();
    for name in &remove {
        if !archive.contains(name) {
            if plan.allow_missing {
                missing.push(name.clone());
            } else {
                return Err(PackError::Missing(name.clone()));
            }
        }
        if replace.contains_key(name) {
            return Err(PackError::Malformed(format!(
                "'{name}' is removed and replaced in one patch"
            )));
        }
    }

    // The kept entries: everything the plan neither drops nor replaces, in index order.
    let mut entries: Vec<PlannedEntry> = Vec::new();
    let mut removed = 0usize;
    for entry in archive.entries() {
        if remove.contains(&entry.name) {
            removed += 1;
            continue;
        }
        if replace.contains_key(&entry.name) {
            continue;
        }
        if entry.stored_size > MAX_ENTRY_BYTES || entry.original_size > MAX_ENTRY_BYTES {
            return Err(PackError::Limit(format!(
                "entry '{}' is larger than {MAX_ENTRY_BYTES} bytes",
                entry.name
            )));
        }
        entries.push(PlannedEntry {
            name: entry.name.clone(),
            name_offset: 0,
            name_length: 0,
            payload: Payload::Kept {
                source: 0,
                offset: entry.payload_offset,
                stored_size: entry.stored_size,
                compression: entry.compression,
                original_size: entry.original_size,
                crc32: entry.crc32,
            },
        });
    }

    // The new entries: their files must be there and fit before anything is written.
    let mut added = 0usize;
    let mut replaced = 0usize;
    for (name, path) in &replace {
        let meta = std::fs::metadata(path).map_err(|e| io("stat", path, e))?;
        if !meta.is_file() {
            return Err(PackError::Io(format!("{} is not a file", path.display())));
        }
        if meta.len() > MAX_ENTRY_BYTES {
            return Err(PackError::Limit(format!(
                "{} is {} bytes, the ceiling is {MAX_ENTRY_BYTES}",
                path.display(),
                meta.len()
            )));
        }
        if archive.contains(name) {
            replaced += 1;
        } else {
            added += 1;
        }
        entries.push(PlannedEntry {
            name: name.clone(),
            name_offset: 0,
            name_length: 0,
            payload: Payload::File(path.clone()),
        });
    }
    let (entries, pool) = lay_out(entries)?;
    Ok(Prepared {
        entries,
        pool,
        reserved: archive.header().reserved,
        removed,
        replaced,
        added,
        missing,
    })
}

/// Sort the planned entries by name, refuse too many, and give every name its pool slot.
fn lay_out(mut entries: Vec<PlannedEntry>) -> Result<(Vec<PlannedEntry>, Vec<u8>), PackError> {
    entries.sort_by(|a, b| a.name.cmp(&b.name));
    if entries.len() as u64 > MAX_ENTRIES {
        return Err(PackError::Limit(format!(
            "{} entries, the ceiling is {MAX_ENTRIES}",
            entries.len()
        )));
    }

    // The pool and every name's slot: the payload area starts right after it.
    let mut pool: Vec<u8> = Vec::new();
    for entry in &mut entries {
        let offset = u32::try_from(pool.len())
            .map_err(|_| PackError::Limit("the name pool is over 4 GiB".to_string()))?;
        let length = u16::try_from(entry.name.len()).map_err(|_| {
            PackError::BadName(format!("'{}' is longer than 65535 bytes", entry.name))
        })?;
        entry.name_offset = offset;
        entry.name_length = length;
        pool.extend_from_slice(entry.name.as_bytes());
    }
    Ok((entries, pool))
}

/// Write the new archive to `temp`: reserved header and index, the pool, then every payload.
fn write_archive(
    sources: &[PathBuf],
    prepared: &Prepared,
    temp: &Path,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<Written, PackError> {
    let index_offset = HEADER_SIZE as u64;
    let index_length = (prepared.entries.len() as u64)
        .checked_mul(RECORD_SIZE as u64)
        .ok_or_else(|| PackError::Limit("the index length overflows".to_string()))?;
    let name_pool_offset = index_offset
        .checked_add(index_length)
        .ok_or_else(|| PackError::Limit("the index does not fit".to_string()))?;
    let payload_offset = name_pool_offset
        .checked_add(prepared.pool.len() as u64)
        .ok_or_else(|| PackError::Limit("the name pool does not fit".to_string()))?;
    let reserved = usize::try_from(name_pool_offset)
        .map_err(|_| PackError::Limit("the index does not fit in memory".to_string()))?;

    let file = File::create(temp).map_err(|e| io("create", temp, e))?;
    let mut writer = BufWriter::with_capacity(COPY_CHUNK, file);
    let werr = |e: std::io::Error| io("write", temp, e);
    writer.write_all(&vec![0u8; reserved]).map_err(werr)?;
    writer.write_all(&prepared.pool).map_err(werr)?;

    let mut copiers: Vec<Copier> = sources
        .iter()
        .map(|source| Copier::open(source))
        .collect::<Result<_, _>>()?;
    let mut records: Vec<EntryRecord> = Vec::with_capacity(prepared.entries.len());
    let mut heads: Vec<crate::polyglot::Head> = Vec::with_capacity(prepared.entries.len());
    let mut names: Vec<String> = Vec::with_capacity(prepared.entries.len());
    let mut at = payload_offset;
    let mut copied_bytes = 0u64;
    let mut written_bytes = 0u64;
    for entry in &prepared.entries {
        match &entry.payload {
            Payload::Kept {
                source,
                offset,
                stored_size,
                compression,
                original_size,
                crc32,
            } => {
                let copier = copiers.get_mut(*source).ok_or_else(|| {
                    PackError::Malformed(format!("'{}' names no source archive", entry.name))
                })?;
                // The entry's ZIP local header stands before its payload (`crate::polyglot`);
                // the record names the data behind it, as the packer writes them.
                let head = crate::polyglot::Head::new(
                    entry.name.clone(),
                    *compression,
                    *crc32,
                    *stored_size,
                    *original_size,
                    at,
                );
                let header = crate::polyglot::local_header(&head);
                writer.write_all(&header).map_err(werr)?;
                heads.push(head);
                let data_at = at
                    .checked_add(header.len() as u64)
                    .ok_or_else(|| PackError::Limit("the payload area overflows".to_string()))?;
                // A stored payload is the entry's bytes: hash it while it is copied and refuse a
                // pack whose record no longer matches them.
                let mut hasher = (*compression == Compression::Stored).then(Crc32::new);
                copier.copy(
                    *offset,
                    *stored_size,
                    &mut writer,
                    &entry.name,
                    hasher.as_mut(),
                    progress,
                )?;
                if let Some(hasher) = hasher {
                    if hasher.finish() != *crc32 {
                        return Err(PackError::Corrupt(format!(
                            "entry '{}': its payload does not match the stored crc32; the pack \
                             was not rewritten",
                            entry.name
                        )));
                    }
                }
                copied_bytes = copied_bytes.saturating_add(*stored_size);
                records.push(EntryRecord {
                    name_offset: entry.name_offset,
                    name_length: entry.name_length,
                    compression: *compression,
                    payload_offset: data_at,
                    stored_size: *stored_size,
                    original_size: *original_size,
                    crc32: *crc32,
                });
                at = data_at
                    .checked_add(*stored_size)
                    .ok_or_else(|| PackError::Limit("the payload area overflows".to_string()))?;
            }
            Payload::File(path) => {
                let (compression, payload, original_size, crc32) = framed(&entry.name, path)?;
                let head = crate::polyglot::Head::new(
                    entry.name.clone(),
                    compression,
                    crc32,
                    payload.len() as u64,
                    original_size,
                    at,
                );
                let header = crate::polyglot::local_header(&head);
                writer.write_all(&header).map_err(werr)?;
                heads.push(head);
                let data_at = at
                    .checked_add(header.len() as u64)
                    .ok_or_else(|| PackError::Limit("the payload area overflows".to_string()))?;
                writer.write_all(&payload).map_err(werr)?;
                written_bytes = written_bytes.saturating_add(payload.len() as u64);
                records.push(EntryRecord {
                    name_offset: entry.name_offset,
                    name_length: entry.name_length,
                    compression,
                    payload_offset: data_at,
                    stored_size: payload.len() as u64,
                    original_size,
                    crc32,
                });
                at = data_at
                    .checked_add(payload.len() as u64)
                    .ok_or_else(|| PackError::Limit("the payload area overflows".to_string()))?;
                if !progress(payload.len() as u64) {
                    return Err(PackError::Io("cancelled".to_string()));
                }
            }
        }
        names.push(entry.name.clone());
    }
    // The ZIP central directory and end record follow the last payload (`crate::polyglot`).
    let trailer = crate::polyglot::trailer(&heads, at);
    let trailer_len = trailer.len() as u64;
    writer.write_all(&trailer).map_err(werr)?;
    at = at
        .checked_add(trailer_len)
        .ok_or_else(|| PackError::Limit("the payload area overflows".to_string()))?;
    debug_assert_eq!(
        trailer_len,
        crate::polyglot::trailer_len(&heads, at - trailer_len)
    );

    let header = Header {
        version: PACK_VERSION,
        flags: FLAG_SORTED,
        entry_count: prepared.entries.len() as u64,
        index_offset,
        index_length,
        payload_offset,
        name_pool_offset,
        name_pool_length: prepared.pool.len() as u64,
        reserved: prepared.reserved,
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
        .map_err(|e| io("flush", temp, e.into_error()))?;
    file.sync_all().map_err(werr)?;

    let report = PatchReport {
        entries: records.len(),
        removed: prepared.removed,
        replaced: prepared.replaced,
        added: prepared.added,
        missing: prepared.missing.clone(),
        archive_bytes: at,
        copied_bytes,
        written_bytes,
        verified_entries: 0,
        verified_bytes: 0,
    };
    Ok(Written {
        names,
        records,
        heads,
        report,
    })
}

/// Moves the kept payloads out of the old archive: one file handle and one buffer for the whole
/// patch, whatever the archive's size.
struct Copier {
    file: File,
    buffer: Vec<u8>,
}

impl Copier {
    /// The old archive, opened for the copy (the new file is a different handle).
    fn open(pack: &Path) -> Result<Copier, PackError> {
        Ok(Copier {
            file: File::open(pack).map_err(|e| io("open", pack, e))?,
            buffer: vec![0u8; COPY_CHUNK],
        })
    }

    /// Copy `len` bytes at `offset` of the old archive into `to`, hashing them when `hasher` is
    /// given (the stored entry's crc32 check), and stop when `progress` returns `false`.
    fn copy(
        &mut self,
        offset: u64,
        len: u64,
        to: &mut impl Write,
        name: &str,
        mut hasher: Option<&mut Crc32>,
        progress: &mut dyn FnMut(u64) -> bool,
    ) -> Result<(), PackError> {
        if len == 0 {
            return Ok(());
        }
        self.file
            .seek(SeekFrom::Start(offset))
            .map_err(|e| PackError::Corrupt(format!("entry '{name}': {e}")))?;
        let mut left = len;
        while left > 0 {
            let want = usize::try_from(left.min(COPY_CHUNK as u64))
                .map_err(|_| PackError::Limit(format!("entry '{name}' is too large")))?;
            let slice = self
                .buffer
                .get_mut(..want)
                .ok_or_else(|| PackError::Limit(format!("entry '{name}' is too large")))?;
            self.file
                .read_exact(slice)
                .map_err(|e| PackError::Corrupt(format!("entry '{name}': {e}")))?;
            to.write_all(slice)
                .map_err(|e| PackError::Io(format!("entry '{name}': {e}")))?;
            if let Some(hasher) = hasher.as_mut() {
                hasher.update(slice);
            }
            left -= want as u64;
            if !progress(want as u64) {
                return Err(PackError::Io("cancelled".to_string()));
            }
        }
        Ok(())
    }
}

/// The entry a file becomes, framed by the packer's rule: stored when its format is already
/// compressed or it is tiny, one zstd frame when that is smaller, and the crc32 of the original.
fn framed(name: &str, path: &Path) -> Result<(Compression, Vec<u8>, u64, u32), PackError> {
    let bytes = std::fs::read(path).map_err(|e| io("read", path, e))?;
    if bytes.len() as u64 > MAX_ENTRY_BYTES {
        return Err(PackError::Limit(format!(
            "'{name}' is {} bytes, the ceiling is {MAX_ENTRY_BYTES}",
            bytes.len()
        )));
    }
    let mut hasher = Crc32::new();
    hasher.update(&bytes);
    let original_size = bytes.len() as u64;
    let try_frame = bytes.len() >= MIN_COMPRESS_BYTES && !stored_by_extension(name);
    let frame = if try_frame {
        Some(
            zstd::bulk::compress(&bytes, ZSTD_LEVEL)
                .map_err(|e| PackError::Malformed(format!("'{name}': zstd: {e}")))?,
        )
    } else {
        None
    };
    match frame {
        // A frame that does not pay is not kept: the entry is stored instead.
        Some(frame) if frame.len() < bytes.len() => {
            Ok((Compression::Zstd, frame, original_size, hasher.finish()))
        }
        _ => Ok((Compression::Stored, bytes, original_size, hasher.finish())),
    }
}

/// Read the written file back: every entry's record (compression, stored size, original size,
/// crc32), every compressed entry's bytes through its frame, and that the payloads end exactly
/// at the file's length.
fn verify_written(
    written: &Written,
    temp: &Path,
    report: &mut PatchReport,
    progress: &mut dyn FnMut(u64) -> bool,
) -> Result<(), PackError> {
    let archive = Archive::open(temp)?;
    if archive.entries().len() != written.names.len() {
        return Err(PackError::Malformed(format!(
            "the new archive holds {} entries, {} were written",
            archive.entries().len(),
            written.names.len()
        )));
    }
    let mut inflated = 0u64;
    for (name, record) in written.names.iter().zip(&written.records) {
        let entry = archive.entry(name).ok_or_else(|| {
            PackError::Corrupt(format!(
                "'{name}' is missing from the archive it was written to"
            ))
        })?;
        if entry.compression != record.compression
            || entry.stored_size != record.stored_size
            || entry.original_size != record.original_size
            || entry.crc32 != record.crc32
        {
            return Err(PackError::Corrupt(format!(
                "'{name}' does not read back as it was written"
            )));
        }
        if entry.compression == Compression::Zstd {
            // Inflates the frame and checks the crc32 over the original bytes.
            archive.read_entry(entry)?;
            inflated = inflated.saturating_add(entry.original_size);
            if !progress(entry.original_size) {
                return Err(PackError::Io("cancelled".to_string()));
            }
        }
    }
    // The payload area holds each entry's ZIP local header before its data, and the ZIP
    // trailer after the last one (`crate::polyglot`): the three together are the file, and
    // the trailer must be there for a ZIP reader to find.
    let end = written
        .records
        .iter()
        .try_fold(archive.header().payload_offset, |at, record| {
            at.checked_add(crate::polyglot::local_header_len(
                usize::from(record.name_length),
                record.stored_size,
                record.original_size,
            ) as u64)?
                .checked_add(record.stored_size)
        })
        .ok_or_else(|| PackError::Malformed("the payload area overflows".to_string()))?;
    let want = end
        .checked_add(crate::polyglot::trailer_len(&written.heads, end))
        .ok_or_else(|| PackError::Malformed("the payload area overflows".to_string()))?;
    if archive.file_len() != want {
        return Err(PackError::Corrupt(format!(
            "the new archive is {} bytes, its payloads and ZIP directory end at {want}",
            archive.file_len()
        )));
    }
    if !crate::polyglot::file_has_zip_directory(temp) {
        return Err(PackError::Corrupt(
            "the new archive has no ZIP directory a ZIP reader can find".to_string(),
        ));
    }
    report.verified_entries = written.names.len();
    report.verified_bytes = inflated;
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::format::crc32;
    use crate::writer::{EntryInput, PackWriter};

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sf-pack-patch-{}-{tag}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A pack with a stored entry, a compressed one, and a small one.
    fn sample(dir: &Path) -> PathBuf {
        let text = b"a line of a record that zstd makes small. ".repeat(64);
        let pattern: Vec<u8> = (0..=255u8).cycle().take(4096).collect();
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new("keep/stored.ktx2", pattern));
        writer.add(EntryInput::new("keep/text.txt", text));
        writer.add(EntryInput::new("toss/one.bin", vec![1u8; 512]));
        writer.add(EntryInput::new("toss/two.txt", b"gone".to_vec()));
        writer.add(EntryInput::stored("keep/tiny.bin", b"hi".to_vec()));
        let pack = dir.join("sample.ofpak");
        std::fs::write(&pack, writer.finish().unwrap()).unwrap();
        pack
    }

    #[test]
    fn a_patch_drops_and_replaces_and_copies_the_rest_by_range() {
        let dir = scratch("basic");
        let pack = sample(&dir);
        let before = Archive::open(&pack).unwrap();
        let kept_stored = before.entry("keep/stored.ktx2").unwrap().clone();
        let kept_text = before.entry("keep/text.txt").unwrap().clone();
        let replacement = vec![9u8; 256];
        std::fs::write(dir.join("new.ktx2"), &replacement).unwrap();
        std::fs::write(dir.join("added.txt"), b"an added entry ".repeat(40)).unwrap();
        let mut plan = PatchPlan::new();
        plan.remove("toss/one.bin")
            .remove("TOSS\\Two.TXT")
            .replace("keep/stored.ktx2", dir.join("new.ktx2"))
            .replace("new/added.txt", dir.join("added.txt"));
        let report = patch_archive(&pack, &plan, None, &mut |_| true).unwrap();
        assert_eq!(report.removed, 2);
        assert_eq!(report.replaced, 1);
        assert_eq!(report.added, 1);
        assert_eq!(report.entries, 4);
        assert_eq!(report.verified_entries, 4);
        assert!(report.copied_bytes > 0 && report.written_bytes > 0);

        let archive = Archive::open(&pack).unwrap();
        let names: Vec<&str> = archive.entries().iter().map(|e| e.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "keep/stored.ktx2",
                "keep/text.txt",
                "keep/tiny.bin",
                "new/added.txt"
            ]
        );
        assert_eq!(archive.read("keep/stored.ktx2").unwrap(), replacement);
        assert_eq!(
            archive.read("keep/text.txt").unwrap(),
            b"a line of a record that zstd makes small. ".repeat(64)
        );
        assert_eq!(archive.read("keep/tiny.bin").unwrap(), b"hi");
        assert_eq!(
            archive.read("new/added.txt").unwrap(),
            b"an added entry ".repeat(40)
        );
        assert!(!archive.contains("toss/one.bin"));
        assert!(!archive.contains("toss/two.txt"));
        // The kept entries were copied, not re-framed: their compression and crc are the old ones.
        let text = archive.entry("keep/text.txt").unwrap();
        assert_eq!(text.compression, kept_text.compression);
        assert_eq!(text.crc32, kept_text.crc32);
        assert_eq!(text.original_size, kept_text.original_size);
        assert_eq!(text.stored_size, kept_text.stored_size);
        let stored = archive.entry("keep/stored.ktx2").unwrap();
        assert_eq!(stored.compression, Compression::Stored);
        assert_ne!(stored.crc32, kept_stored.crc32);
        assert_eq!(stored.crc32, crc32(&replacement));
        assert_eq!(archive.entries().len(), 4);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_header_reserved_word_survives_a_rewrite() {
        let dir = scratch("reserved");
        let pack = sample(&dir);
        // An archive whose header carries a value this version does not use.
        let mut bytes = std::fs::read(&pack).unwrap();
        bytes[0x40..0x48].copy_from_slice(&7u64.to_le_bytes());
        let hash = crc32(&bytes[0..0x48]);
        bytes[0x48..0x4C].copy_from_slice(&hash.to_le_bytes());
        std::fs::write(&pack, &bytes).unwrap();
        let mut plan = PatchPlan::new();
        plan.remove("toss/one.bin");
        patch_archive(&pack, &plan, None, &mut |_| true).unwrap();
        assert_eq!(Archive::open(&pack).unwrap().header().reserved, 7);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_cancelled_patch_leaves_the_pack_untouched() {
        let dir = scratch("cancel");
        let pack = sample(&dir);
        let before = std::fs::read(&pack).unwrap();
        std::fs::write(dir.join("new.ktx2"), vec![9u8; 256]).unwrap();
        let mut plan = PatchPlan::new();
        plan.remove("toss/one.bin")
            .replace("keep/stored.ktx2", dir.join("new.ktx2"));
        let mut calls = 0;
        let result = patch_archive(&pack, &plan, None, &mut |_| {
            calls += 1;
            // Stop at the second progress report, with part of the new file already written.
            calls < 2
        });
        assert!(matches!(result, Err(PackError::Io(ref m)) if m == "cancelled"));
        assert_eq!(
            std::fs::read(&pack).unwrap(),
            before,
            "the pack is as it was"
        );
        assert!(!temp_beside(&pack).exists(), "the temporary is gone");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_kept_payload_stops_the_rewrite() {
        let dir = scratch("damaged");
        let pack = sample(&dir);
        // Damage the stored entry's payload: the record still names the old crc32.
        let archive = Archive::open(&pack).unwrap();
        let entry = archive.entry("keep/stored.ktx2").unwrap().clone();
        drop(archive);
        let mut bytes = std::fs::read(&pack).unwrap();
        bytes[entry.payload_offset as usize] ^= 0xFF;
        std::fs::write(&pack, &bytes).unwrap();
        let mut plan = PatchPlan::new();
        plan.remove("toss/one.bin");
        let result = patch_archive(&pack, &plan, None, &mut |_| true);
        assert!(matches!(result, Err(PackError::Corrupt(_))));
        assert_eq!(
            std::fs::read(&pack).unwrap(),
            bytes,
            "the pack is as it was"
        );
        assert!(!temp_beside(&pack).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_damaged_compressed_payload_is_caught_by_the_verification() {
        let dir = scratch("framed");
        let pack = sample(&dir);
        let archive = Archive::open(&pack).unwrap();
        let entry = archive.entry("keep/text.txt").unwrap().clone();
        assert_eq!(entry.compression, Compression::Zstd);
        drop(archive);
        let mut bytes = std::fs::read(&pack).unwrap();
        // The frame still parses; the crc32 over the original bytes catches the change.
        let at = entry.payload_offset as usize + entry.stored_size as usize / 2;
        bytes[at] ^= 0x01;
        std::fs::write(&pack, &bytes).unwrap();
        let mut plan = PatchPlan::new();
        plan.remove("toss/one.bin");
        let result = patch_archive(&pack, &plan, None, &mut |_| true);
        assert!(matches!(result, Err(PackError::Corrupt(_))));
        assert_eq!(std::fs::read(&pack).unwrap(), bytes);
        assert!(!temp_beside(&pack).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_removal_is_refused_unless_the_plan_allows_it() {
        let dir = scratch("missing");
        let pack = sample(&dir);
        let before = std::fs::read(&pack).unwrap();
        let mut plan = PatchPlan::new();
        plan.remove("absent.bin");
        assert!(matches!(
            patch_archive(&pack, &plan, None, &mut |_| true),
            Err(PackError::Missing(_))
        ));
        assert_eq!(std::fs::read(&pack).unwrap(), before);
        plan.allow_missing = true;
        let report = patch_archive(&pack, &plan, None, &mut |_| true).unwrap();
        assert_eq!(report.missing, ["absent.bin"]);
        assert_eq!(report.removed, 0);
        assert_eq!(report.entries, 5);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_removed_and_replaced_name_or_an_escape_is_refused() {
        let dir = scratch("refuse");
        let pack = sample(&dir);
        std::fs::write(dir.join("x.bin"), b"x").unwrap();
        let mut both = PatchPlan::new();
        both.remove("keep/text.txt")
            .replace("keep/text.txt", dir.join("x.bin"));
        assert!(matches!(
            patch_archive(&pack, &both, None, &mut |_| true),
            Err(PackError::Malformed(_))
        ));
        let mut twice = PatchPlan::new();
        twice
            .replace("keep/text.txt", dir.join("x.bin"))
            .replace("KEEP/TEXT.TXT", dir.join("x.bin"));
        assert!(matches!(
            patch_archive(&pack, &twice, None, &mut |_| true),
            Err(PackError::Malformed(_))
        ));
        let mut escape = PatchPlan::new();
        escape.remove("../outside");
        assert!(matches!(
            patch_archive(&pack, &escape, None, &mut |_| true),
            Err(PackError::BadName(_))
        ));
        // A replacement that is not there refuses before anything is written.
        let before = std::fs::read(&pack).unwrap();
        let mut absent = PatchPlan::new();
        absent.replace("keep/text.txt", dir.join("absent.bin"));
        assert!(patch_archive(&pack, &absent, None, &mut |_| true).is_err());
        assert_eq!(std::fs::read(&pack).unwrap(), before);
        assert!(!temp_beside(&pack).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_patch_to_another_file_leaves_the_source_untouched() {
        let dir = scratch("copy");
        let pack = sample(&dir);
        let before = std::fs::read(&pack).unwrap();
        let out = dir.join("patched.ofpak");
        let mut plan = PatchPlan::new();
        plan.remove("toss/one.bin");
        let report = patch_archive(&pack, &plan, Some(&out), &mut |_| true).unwrap();
        assert_eq!(report.entries, 4);
        assert_eq!(std::fs::read(&pack).unwrap(), before);
        let archive = Archive::open(&out).unwrap();
        assert!(!archive.contains("toss/one.bin"));
        assert!(archive.contains("toss/two.txt"));
        assert!(!temp_beside(&out).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_every_entry_leaves_a_valid_empty_archive() {
        let dir = scratch("empty");
        let pack = sample(&dir);
        let archive = Archive::open(&pack).unwrap();
        let mut plan = PatchPlan::new();
        for entry in archive.entries() {
            plan.remove(entry.name.clone());
        }
        drop(archive);
        let report = patch_archive(&pack, &plan, None, &mut |_| true).unwrap();
        assert_eq!(report.entries, 0);
        assert_eq!(report.removed, 5);
        let archive = Archive::open(&pack).unwrap();
        assert!(archive.entries().is_empty());
        assert!(archive.read("keep/text.txt").is_err());
        // The empty pack is the header plus an empty ZIP directory's end record (22 bytes).
        assert_eq!(archive.file_len(), HEADER_SIZE as u64 + 22);
        assert!(crate::polyglot::has_zip_directory(
            &std::fs::read(&pack).unwrap()
        ));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_composed_archive_copies_from_two_packs_and_files_and_may_replace_a_source() {
        let dir = scratch("compose");
        let first = sample(&dir);
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new("other/b.ktx2", vec![5u8; 128]));
        let second = dir.join("second.ofpak");
        std::fs::write(&second, writer.finish().unwrap()).unwrap();
        std::fs::write(dir.join("f.json"), b"{}").unwrap();
        let copy = |name: &str, pack: &PathBuf| ComposeEntry::Copy {
            name: name.to_string(),
            pack: pack.clone(),
        };
        let items = [
            copy("keep/text.txt", &first),
            copy("other/b.ktx2", &second),
            ComposeEntry::File(PatchFile::new("new/f.json", dir.join("f.json"))),
        ];
        let twice = [copy("keep/text.txt", &first), copy("keep/text.txt", &first)];
        assert!(compose_archive(&twice, &first, &mut |_| true).is_err());
        assert!(compose_archive(&[copy("absent", &first)], &first, &mut |_| true).is_err());
        let report = compose_archive(&items, &first, &mut |_| true).unwrap();
        assert_eq!((report.entries, report.verified_entries), (3, 3));
        let archive = Archive::open(&first).unwrap();
        assert_eq!(archive.read("other/b.ktx2").unwrap(), vec![5u8; 128]);
        assert_eq!(archive.read("new/f.json").unwrap(), b"{}");
        assert!(!archive.contains("toss/one.bin"));
        assert!(!temp_beside(&first).exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_patched_pack_stays_a_zip_archive() {
        let dir = scratch("zip");
        let pack = sample(&dir);
        std::fs::write(dir.join("new.txt"), b"a fresh entry ".repeat(40)).unwrap();
        let mut plan = PatchPlan::new();
        plan.remove("toss/one.bin")
            .replace("new/added.txt", dir.join("new.txt"));
        patch_archive(&pack, &plan, None, &mut |_| true).unwrap();
        assert!(crate::polyglot::file_has_zip_directory(&pack));
        let mut zip = crate::zip::Zip::open(&pack).unwrap();
        let names: Vec<&str> = zip.members.iter().map(|m| m.name.as_str()).collect();
        assert_eq!(
            names,
            [
                "keep/stored.ktx2",
                "keep/text.txt",
                "keep/tiny.bin",
                "new/added.txt",
                "toss/two.txt"
            ]
        );
        let members = zip.members.clone();
        for member in &members {
            let archive = Archive::open(&pack).unwrap();
            assert_eq!(
                zip.read(member).unwrap(),
                archive.read(&member.name).unwrap(),
                "{} reads the same through both readers",
                member.name
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_plan_rewrites_the_archive_unchanged() {
        let dir = scratch("noop");
        let pack = sample(&dir);
        let before = std::fs::read(&pack).unwrap();
        let plan = PatchPlan::new();
        assert!(plan.is_empty());
        let report = patch_archive(&pack, &plan, None, &mut |_| true).unwrap();
        assert_eq!(report.entries, 5);
        assert_eq!(
            std::fs::read(&pack).unwrap(),
            before,
            "same bytes, same order"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
