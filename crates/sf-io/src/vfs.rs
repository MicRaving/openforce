// SPDX-License-Identifier: GPL-3.0-or-later
//! The virtual file system: one resolved view over the install tree, the PAK archives and
//! the ChunkFile containers (`docs/FORMATS.md` §3, §7; `docs/ARCHITECTURE.md` §5).
//!
//! Shape and the choices behind it:
//!
//! * **A mount is a prefix bound to a source.** Directory, PAK archive, or ChunkFile
//!   container. Every accessible byte is reached through a *key*: the mount prefix plus the
//!   path inside the source, normalised (lower-case, forward slashes) so `MESH\X.msb`,
//!   `mesh/x.msb` and `./mesh//x.msb` are one key.
//! * **Mount-time work is index-only.** A PAK contributes its entry table (name → absolute
//!   data offset and size) and a ChunkFile its descriptor table; neither is kept in memory,
//!   so mounting a 9 GB archive costs one read of the entry table, not of the data. This is
//!   what keeps a corpus scan over 22,858 files cheap (`VfsCensus` measures it).
//! * **Precedence: the later mount wins.** Mod content is mounted on top and must shadow the
//!   base game; within one mount the first occurrence of a key wins. Both rules are measured
//!   in the tests, not assumed.
//! * **Reads are seek-shaped.** A PAK entry is read at its data offset (O(entry), not
//!   O(archive)); a container chunk is read as its whole file then inflated, which is
//!   O(file) and fine for the containers this project reads (the largest, `GameData.cff`, is
//!   101 MB and is read once per process). There is deliberately **no read cache**: the VFS
//!   holds indices, never file bytes, so a session's memory is bounded by the index, and the
//!   renderer's own allocator is where caching belongs.

use std::collections::HashMap;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::chunkfile::ChunkFile;
use crate::pak::PakArchive;
use sf_core::error::{Error, ErrorKind, R};

/// A mount's source. The path is the file (or directory root) that was indexed; the index
/// itself lives in [`Vfs`].
#[derive(Clone, Debug)]
pub enum MountSource {
    /// A directory tree: every file below the root is an entry.
    Directory(PathBuf),
    /// A PAK archive: every archive entry is an entry.
    Pak(PathBuf),
    /// A ChunkFile container: every chunk is an entry.
    ChunkFile(PathBuf),
    /// A mod package (`.ofpak`): every entry of the package is an entry. The package is read
    /// through a [`PackageSource`] the caller supplies (see [`Vfs::add_package`]).
    Package(PathBuf),
}

/// A source of named entries that the VFS can index and read without knowing the container
/// format. The container is supplied by a crate above this one (`sf-mod` reads `.ofpak` files
/// with `sf-pack`): `sf-io` and `sf-pack` are both layer 1, so this crate cannot name that
/// reader itself.
///
/// [`PackageSource::read`] returns the entry's **original** bytes: a container's own
/// compression is undone by the source, so the VFS's `read_stored` and `read_virtual` return the
/// same bytes for a package entry, and a package entry is never reported as compressed.
pub trait PackageSource: std::fmt::Debug + Send + Sync {
    /// Every entry as `(name, size in bytes)`, in the order the source lists them. A name is
    /// a path inside the package; the VFS normalises it into a key.
    fn entries(&self) -> Vec<(String, u64)>;
    /// The original bytes of the entry named `name`, verified by the source.
    fn read(&self, name: &str) -> R<Vec<u8>>;
}

/// Where an indexed entry's bytes live.
#[derive(Clone, Debug)]
enum EntryKind {
    /// A file in a directory mount.
    Directory(PathBuf),
    /// A PAK entry: the archive and the absolute offset/size of the stored payload.
    Pak {
        path: PathBuf,
        data_offset: u64,
        file_size: u32,
    },
    /// A chunk of a container: the file and the descriptor's index.
    Chunk { path: PathBuf, index: usize },
    /// An entry of a mod package, read by name through its source.
    Package {
        source: Arc<dyn PackageSource>,
        name: String,
    },
}

/// One indexed entry.
#[derive(Clone, Debug)]
struct IndexedEntry {
    /// The normalised virtual key (see [`normalise`]).
    key: String,
    /// The mount that contributed it (the mount that *currently serves* the key).
    mount_id: u32,
    kind: EntryKind,
    /// Whether the bytes are stored compressed (`false` for directories).
    compressed: bool,
    /// Stored size in bytes — `0` for a directory entry is not used (size is unknown).
    stored_len: u64,
}

/// A mount: a prefix bound to a source, plus the keys it contributes.
#[derive(Clone, Debug)]
pub struct Mount {
    /// Stable mount id, assigned in mount order.
    pub id: u32,
    /// The normalised prefix, e.g. `install`.
    pub prefix: String,
    /// What was indexed.
    pub source: MountSource,
    /// Keys this mount contributes, in mount order (later duplicates already shadowed).
    pub keys: Vec<String>,
}

impl Mount {
    /// The file or directory this mount was built from.
    pub fn path(&self) -> &Path {
        match &self.source {
            MountSource::Directory(p)
            | MountSource::Pak(p)
            | MountSource::ChunkFile(p)
            | MountSource::Package(p) => p,
        }
    }

    /// How many keys this mount contributed (before shadowing by a later mount).
    pub fn own_entries(&self) -> usize {
        self.keys.len()
    }
}

/// What a lookup found: the serving mount, the stored size and compression.
#[derive(Clone, Debug)]
pub struct Resolved {
    /// The mount that serves this key (the last one to contribute it).
    pub mount_id: u32,
    /// The normalised key that matched.
    pub key: String,
    /// Stored size in bytes (`None` when the source cannot know it without a read).
    pub stored_len: Option<u64>,
    /// Whether the stored bytes are compressed.
    pub compressed: bool,
}

/// A mount scan: what was found while walking a root.
#[derive(Clone, Debug, Default)]
pub struct MountScan {
    /// The mount id the scanned sources were added under.
    pub mount_id: u32,
    /// PAK archives found and mounted.
    pub archives: Vec<PathBuf>,
    /// ChunkFile containers found and mounted.
    pub containers: Vec<PathBuf>,
    /// Directories descended into.
    pub dirs: Vec<PathBuf>,
    /// Files that are neither (recorded, not errors).
    pub other_files: usize,
    /// Every source that failed to index, with its reason. A scan never aborts on one.
    pub skipped: Vec<(String, String)>,
}

/// The whole-corpus census of a root.
#[derive(Clone, Debug)]
pub struct VfsCensus {
    pub root: String,
    pub mounts: usize,
    pub paks: usize,
    pub containers: usize,
    pub directory_files: usize,
    pub pak_entries: usize,
    pub container_chunks: usize,
    pub keys: usize,
    pub skipped: Vec<(String, String)>,
    pub walk_ms: u128,
}

impl VfsCensus {
    /// Total indexed entries across all mounts.
    pub fn entries(&self) -> usize {
        self.directory_files + self.pak_entries + self.container_chunks
    }

    /// Whether every discovered source indexed cleanly.
    pub fn ok(&self) -> bool {
        self.skipped.is_empty()
    }
}

/// Maximum directory depth a scan descends.
pub const MAX_SCAN_DEPTH: usize = 8;
/// Maximum entries one VFS will index (a bounded allocation, per `AGENTS.md`, rule "No panics on input").
pub const MAX_INDEXED_ENTRIES: usize = 200_000;

/// Reads `len` bytes at `offset` of an archive file: what [`Vfs::read_virtual_with`] asks a
/// caller for instead of opening the archive itself.
pub trait ArchiveReader {
    fn read(&mut self, path: &Path, offset: u64, len: u32) -> R<Vec<u8>>;
}

/// The virtual file system.
#[derive(Debug)]
pub struct Vfs {
    mounts: Vec<Mount>,
    index: HashMap<String, IndexedEntry>,
    next_id: u32,
}

impl Default for Vfs {
    fn default() -> Self {
        Self::new()
    }
}

impl Vfs {
    /// An empty VFS.
    pub fn new() -> Self {
        Self {
            mounts: Vec::new(),
            index: HashMap::new(),
            next_id: 1,
        }
    }

    /// The mounts, in mount order.
    pub fn mounts(&self) -> &[Mount] {
        &self.mounts
    }

    /// How many distinct keys resolve.
    pub fn key_count(&self) -> usize {
        self.index.len()
    }

    /// Every key, sorted (deterministic order for tooling and tests).
    pub fn keys(&self) -> Vec<&str> {
        let mut out: Vec<&str> = self.index.keys().map(String::as_str).collect();
        out.sort_unstable();
        out
    }

    // --- mounting -------------------------------------------------------------------------

    /// Mount a directory tree under `prefix`. Every regular file below `root` becomes an
    /// entry; symlinks are not followed.
    pub fn add_directory(&mut self, prefix: &str, root: &Path) -> R<u32> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let mut out = Mount {
            id,
            prefix: normalise(prefix.trim_end_matches('/')),
            source: MountSource::Directory(root.to_path_buf()),
            keys: Vec::new(),
        };
        let mut files: Vec<PathBuf> = Vec::new();
        collect_files(root, &mut files, 0);
        files.sort();
        for f in files {
            let rel = match f.strip_prefix(root) {
                Ok(r) => r,
                Err(_) => continue,
            };
            let key = join_key(&out.prefix, &rel.to_string_lossy().replace('\\', "/"));
            if self.index.len() >= MAX_INDEXED_ENTRIES {
                return Err(Error::new(ErrorKind::Limit).context(format!(
                    "vfs: refusing to index more than {MAX_INDEXED_ENTRIES} entries"
                )));
            }
            // A duplicate *inside this mount* keeps the first occurrence; a later mount
            // overwrites the key (precedence), so the insert is unconditional.
            if self
                .index
                .get(&key)
                .map(|e| e.mount_id == id)
                .unwrap_or(false)
            {
                continue;
            }
            self.index.insert(
                key.clone(),
                IndexedEntry {
                    key: key.clone(),
                    mount_id: id,
                    kind: EntryKind::Directory(f),
                    compressed: false,
                    stored_len: 0,
                },
            );
            out.keys.push(key);
        }
        self.mounts.push(out);
        Ok(id)
    }

    /// Mount one PAK archive under `prefix`: read its entry table, keep the offsets.
    pub fn add_pak(&mut self, prefix: &str, path: &Path) -> R<u32> {
        let io_err = |e: std::io::Error| {
            Error::new(ErrorKind::Io)
                .context(format!("vfs: read pak {}", path.display()))
                .context(e.to_string())
        };
        let parse_err = |e: Error| {
            Error::new(ErrorKind::Parse)
                .context(format!("vfs: parse pak {}", path.display()))
                .context(e.to_string())
        };
        // Indexing needs only the header, entry table and name list; the payloads are read on
        // demand by `read_at`. Reading a whole multi-hundred-megabyte archive for that (the
        // install is ~3 GB) made several processes exhaust memory at once. A prefix that does
        // not parse cleanly (damaged header) falls back to the whole file, so the result is
        // the same either way.
        let (head, complete) = read_pak_prefix(path).map_err(io_err)?;
        let entries = match pak_entry_list(&head) {
            Ok((entries, data_base)) if complete || data_base <= head.len() => entries,
            Err(e) if complete => return Err(parse_err(e)),
            _ => {
                let all = std::fs::read(path).map_err(io_err)?;
                pak_entry_list(&all).map_err(parse_err)?.0
            }
        };
        self.add_pak_index(prefix, path, entries)
    }

    /// Register an already-read PAK entry table under a path. Split out so a caller that has
    /// the bytes (or a synthetic table, as the tests do) does not re-read the file.
    pub fn add_pak_index(
        &mut self,
        prefix: &str,
        path: &Path,
        entries: Vec<(String, u64, u32, bool)>,
    ) -> R<u32> {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let mut out = Mount {
            id,
            prefix: normalise(prefix.trim_end_matches('/')),
            source: MountSource::Pak(path.to_path_buf()),
            keys: Vec::with_capacity(entries.len()),
        };
        // The entry table is data: a corrupt or hostile archive can declare a span past the
        // end of the file (an entry of `u32::MAX` bytes), and a read of it would reserve the
        // whole declared size before finding nothing (audit 2026-12-12, P1). Stat the archive
        // once and index only the entries it can hold; the rest are skipped with a note,
        // never a panic.
        let archive_len = std::fs::metadata(path).map(|m| m.len()).ok();
        let mut skipped = 0usize;
        for (full_path, data_offset, file_size, compressed) in entries {
            // A sum that overflows `u64` cannot fit in any file either.
            let fits = match (archive_len, data_offset.checked_add(u64::from(file_size))) {
                (Some(len), Some(end)) => end <= len,
                (Some(_), None) => false,
                (None, _) => true,
            };
            if !fits {
                skipped += 1;
                continue;
            }
            let key = join_key(&out.prefix, &full_path);
            if self.index.len() >= MAX_INDEXED_ENTRIES {
                return Err(Error::new(ErrorKind::Limit).context(format!(
                    "vfs: refusing to index more than {MAX_INDEXED_ENTRIES} entries"
                )));
            }
            // A duplicate inside this mount keeps the first occurrence; a later mount
            // overwrites the key (precedence), so the insert is unconditional.
            if self
                .index
                .get(&key)
                .map(|e| e.mount_id == id)
                .unwrap_or(false)
            {
                continue;
            }
            self.index.insert(
                key.clone(),
                IndexedEntry {
                    key: key.clone(),
                    mount_id: id,
                    kind: EntryKind::Pak {
                        path: path.to_path_buf(),
                        data_offset,
                        file_size,
                    },
                    compressed,
                    stored_len: u64::from(file_size),
                },
            );
            out.keys.push(key);
        }
        if skipped > 0 {
            eprintln!(
                "vfs: {}: {skipped} PAK entries past the archive's length are not indexed",
                path.display()
            );
        }
        self.mounts.push(out);
        Ok(id)
    }

    /// Mount one ChunkFile container under `prefix`: every chunk becomes an entry named
    /// `<prefix>/<slot>-<base id>-v<version>`, with `#n` appended when that name repeats.
    pub fn add_chunk_file(&mut self, prefix: &str, path: &Path) -> R<u32> {
        let bytes = std::fs::read(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("vfs: read container {}", path.display()))
                .context(e.to_string())
        })?;
        let file = ChunkFile::parse(&bytes).map_err(|e| {
            Error::new(ErrorKind::Parse)
                .context(format!("vfs: parse container {}", path.display()))
                .context(e.to_string())
        })?;
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        let mut out = Mount {
            id,
            prefix: normalise(prefix.trim_end_matches('/')),
            source: MountSource::ChunkFile(path.to_path_buf()),
            keys: Vec::with_capacity(file.len()),
        };
        let mut seen: HashMap<String, u32> = HashMap::new();
        for (i, d) in file.chunks().iter().enumerate() {
            let slot = d.slot();
            let base = d.base_id();
            let stem = format!("{slot:04x}-{base:04x}-v{}", d.version);
            let key = join_key(&out.prefix, &dedupe(&stem, &mut seen));
            if self.index.len() >= MAX_INDEXED_ENTRIES {
                return Err(Error::new(ErrorKind::Limit).context(format!(
                    "vfs: refusing to index more than {MAX_INDEXED_ENTRIES} entries"
                )));
            }
            // A duplicate inside this mount keeps the first occurrence; a later mount
            // overwrites the key (precedence), so the insert is unconditional.
            if self
                .index
                .get(&key)
                .map(|e| e.mount_id == id)
                .unwrap_or(false)
            {
                continue;
            }
            self.index.insert(
                key.clone(),
                IndexedEntry {
                    key: key.clone(),
                    mount_id: id,
                    kind: EntryKind::Chunk {
                        path: path.to_path_buf(),
                        index: i,
                    },
                    compressed: d.is_compressed(),
                    stored_len: u64::from(d.data_size),
                },
            );
            out.keys.push(key);
        }
        self.mounts.push(out);
        Ok(id)
    }

    /// Mount a mod package under `prefix`. `path` is the package file (for the mount's record
    /// and its error messages); `source` reads its entries. Every entry becomes a key; a
    /// duplicate inside the package keeps its first occurrence, and a later mount shadows it.
    /// Indexing reads the entry list only; entry bytes are read on demand.
    pub fn add_package(
        &mut self,
        prefix: &str,
        path: &Path,
        source: Arc<dyn PackageSource>,
    ) -> R<u32> {
        let listed = source.entries();
        let id = self.next_mount_id();
        let mut out = Mount {
            id,
            prefix: normalise(prefix.trim_end_matches('/')),
            source: MountSource::Package(path.to_path_buf()),
            keys: Vec::with_capacity(listed.len()),
        };
        for (name, size) in listed {
            let key = join_key(&out.prefix, &name);
            if self.index.len() >= MAX_INDEXED_ENTRIES {
                return Err(Error::new(ErrorKind::Limit).context(format!(
                    "vfs: refusing to index more than {MAX_INDEXED_ENTRIES} entries"
                )));
            }
            if self
                .index
                .get(&key)
                .map(|e| e.mount_id == id)
                .unwrap_or(false)
            {
                continue;
            }
            self.index.insert(
                key.clone(),
                IndexedEntry {
                    key: key.clone(),
                    mount_id: id,
                    kind: EntryKind::Package {
                        source: Arc::clone(&source),
                        name,
                    },
                    compressed: false,
                    stored_len: size,
                },
            );
            out.keys.push(key);
        }
        self.mounts.push(out);
        Ok(id)
    }

    /// Walk a root and mount what the format inventory says is a resource source: `.pak`
    /// archives and the ChunkFile families (`.cff/.map/.sav/.atm/.bin/.set`). Other files are
    /// counted in `other_files`. One unreadable source never aborts the scan.
    pub fn scan_root(&mut self, prefix: &str, root: &Path) -> R<MountScan> {
        let mount_id = self.next_mount_id();
        let mut scan = MountScan {
            mount_id,
            ..Default::default()
        };
        let mut depth_queue: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
        while let Some((dir, depth)) = depth_queue.pop() {
            if depth >= MAX_SCAN_DEPTH {
                continue;
            }
            scan.dirs.push(dir.clone());
            let Ok(entries) = std::fs::read_dir(&dir) else {
                scan.skipped.push((
                    dir.to_string_lossy().into_owned(),
                    "unreadable directory".to_string(),
                ));
                continue;
            };
            let mut children: Vec<PathBuf> = Vec::new();
            for entry in entries.flatten() {
                let path = entry.path();
                let Ok(ft) = entry.file_type() else { continue };
                if ft.is_dir() {
                    children.push(path);
                }
            }
            children.sort();
            for c in children {
                depth_queue.push((c, depth.saturating_add(1)));
            }
        }
        // Files: a second, separate walk so directory ordering never interleaves with it.
        let mut files: Vec<(PathBuf, PathBuf)> = Vec::new();
        collect_files_by_dir(root, &mut files, 0);
        files.sort();
        let mut other = 0usize;
        let mut found_archives: Vec<PathBuf> = Vec::new();
        let mut found_containers: Vec<PathBuf> = Vec::new();
        for (path, _dir) in files {
            let ext = path
                .extension()
                .map(|e| e.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            let ext = ext.as_str();
            if ext == "pak" {
                found_archives.push(path);
            } else if matches!(ext, "cff" | "map" | "sav" | "atm" | "bin" | "set") {
                found_containers.push(path);
            } else {
                other = other.saturating_add(1);
            }
        }
        scan.other_files = other;
        // A source is listed in `archives` / `containers` only once it is mounted; a source
        // that fails is listed in `skipped`. So `found = mounted + skipped` always holds.
        for path in &found_archives {
            match self.add_pak(prefix, path) {
                Ok(_) => scan.archives.push(path.clone()),
                Err(e) => scan
                    .skipped
                    .push((path.to_string_lossy().into_owned(), e.to_string())),
            }
        }
        for path in &found_containers {
            match self.add_chunk_file(prefix, path) {
                Ok(_) => scan.containers.push(path.clone()),
                Err(e) => scan
                    .skipped
                    .push((path.to_string_lossy().into_owned(), e.to_string())),
            }
        }
        Ok(scan)
    }

    // --- lookup --------------------------------------------------------------------------

    /// Resolve a virtual path. `None` when no mount serves it.
    pub fn resolve(&self, virtual_path: &str) -> Option<Resolved> {
        let found = self.resolve_probe(virtual_path);
        self.audit(virtual_path, found.as_ref().map(|r| r.mount_id));
        found
    }

    /// [`Vfs::resolve`] that the read audit does not log: a caller that tries a **candidate** it
    /// expects to miss (the `.opus` twin of an `.mp3`, tried before the original) asks with this
    /// one and reports the lookup's final answer itself.
    pub fn resolve_probe(&self, virtual_path: &str) -> Option<Resolved> {
        let entry = self.index.get(&normalise(virtual_path))?;
        Some(Resolved {
            mount_id: entry.mount_id,
            key: entry.key.clone(),
            stored_len: (entry.stored_len > 0).then_some(entry.stored_len),
            compressed: entry.compressed,
        })
    }

    /// Log a lookup to the read audit (`OPENFORCE_READ_AUDIT`): the layer that answered it is
    /// the serving mount's file or folder name.
    pub fn audit(&self, virtual_path: &str, served_by: Option<u32>) {
        if !sf_core::audit::enabled() {
            return;
        }
        let layer = served_by.and_then(|id| {
            self.mounts.iter().find(|m| m.id == id).map(|m| {
                m.path()
                    .file_name()
                    .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
            })
        });
        sf_core::audit::record("vfs", virtual_path, layer.as_deref());
    }

    /// Which mount serves a key (the last one that contributed it).
    pub fn serving_mount(&self, virtual_path: &str) -> Option<&Mount> {
        let entry = self.index.get(&normalise(virtual_path))?;
        self.mounts.iter().find(|m| m.id == entry.mount_id)
    }

    /// Read an entry's bytes, inflating a compressed container chunk. The PAK payloads are
    /// stored as-is, so for an archive entry this equals [`Vfs::read_stored`] and the caller
    /// is told through [`Resolved::compressed`] whether it looks like a zlib stream.
    pub fn read_virtual(&self, virtual_path: &str) -> R<Vec<u8>> {
        /// The VFS's own reader: a fresh handle per entry.
        struct Own;
        impl ArchiveReader for Own {
            fn read(&mut self, path: &Path, offset: u64, len: u32) -> R<Vec<u8>> {
                read_at(path, offset, len)
            }
        }
        self.read_virtual_with(virtual_path, &mut Own)
    }

    /// [`Vfs::read_virtual`] with the archive bytes read by `read_at(path, offset, len)`: a
    /// caller that reads several entries at once (a texture read-ahead; PERF-01, perf-r44)
    /// brings its own reader, which may keep the archive's handle open across the reads. The
    /// answer is the same bytes, whichever reader made it.
    pub fn read_virtual_with(
        &self,
        virtual_path: &str,
        read_at: &mut dyn ArchiveReader,
    ) -> R<Vec<u8>> {
        let key = normalise(virtual_path);
        let entry = self.index.get(&key);
        self.audit(virtual_path, entry.map(|e| e.mount_id));
        let entry = entry.ok_or_else(|| {
            Error::new(ErrorKind::Io).context(format!("vfs: no entry for {virtual_path}"))
        })?;
        match &entry.kind {
            EntryKind::Directory(p) => std::fs::read(p).map_err(|e| {
                Error::new(ErrorKind::Io)
                    .context(format!("vfs: read {}", p.display()))
                    .context(e.to_string())
            }),
            EntryKind::Pak {
                path,
                data_offset,
                file_size,
            } => read_at.read(path, *data_offset, *file_size),
            EntryKind::Package { source, name } => source.read(name),
            EntryKind::Chunk { path, index } => {
                let bytes = std::fs::read(path).map_err(|e| {
                    Error::new(ErrorKind::Io)
                        .context(format!("vfs: read {}", path.display()))
                        .context(e.to_string())
                })?;
                let file = ChunkFile::parse(&bytes).map_err(|e| {
                    Error::new(ErrorKind::Parse)
                        .context(format!("vfs: parse {}", path.display()))
                        .context(e.to_string())
                })?;
                let d = file.chunks().get(*index).ok_or_else(|| {
                    Error::new(ErrorKind::Io)
                        .context(format!("vfs: chunk index {index} of {}", path.display()))
                })?;
                file.payload(d, &bytes).map_err(|e| {
                    e.context(format!("vfs: chunk index {index} of {}", path.display()))
                })
            }
        }
    }

    /// Read the bytes exactly as stored: a PAK entry's payload, a container's raw chunk bytes
    /// (still compressed when flagged), or the file itself.
    pub fn read_stored(&self, virtual_path: &str) -> R<Vec<u8>> {
        let key = normalise(virtual_path);
        let entry = self.index.get(&key);
        self.audit(virtual_path, entry.map(|e| e.mount_id));
        let entry = entry.ok_or_else(|| {
            Error::new(ErrorKind::Io).context(format!("vfs: no entry for {virtual_path}"))
        })?;
        match &entry.kind {
            EntryKind::Directory(p) => std::fs::read(p).map_err(|e| {
                Error::new(ErrorKind::Io)
                    .context(format!("vfs: read {}", p.display()))
                    .context(e.to_string())
            }),
            EntryKind::Pak {
                path,
                data_offset,
                file_size,
            } => read_at(path, *data_offset, *file_size),
            EntryKind::Package { source, name } => source.read(name),
            EntryKind::Chunk { path, index } => {
                let bytes = std::fs::read(path).map_err(|e| {
                    Error::new(ErrorKind::Io)
                        .context(format!("vfs: read {}", path.display()))
                        .context(e.to_string())
                })?;
                let file = ChunkFile::parse(&bytes).map_err(|e| {
                    Error::new(ErrorKind::Parse)
                        .context(format!("vfs: parse {}", path.display()))
                        .context(e.to_string())
                })?;
                let d = file.chunks().get(*index).ok_or_else(|| {
                    Error::new(ErrorKind::Io)
                        .context(format!("vfs: chunk index {index} of {}", path.display()))
                })?;
                file.stored_payload(d, &bytes).map_err(|e| {
                    e.context(format!("vfs: chunk index {index} of {}", path.display()))
                })
            }
        }
    }
}

impl Vfs {
    fn next_mount_id(&mut self) -> u32 {
        let id = self.next_id;
        self.next_id = self.next_id.saturating_add(1);
        id
    }
}

/// Census a corpus root: mount every PAK and container found plus the tree itself, and
/// report the counts. The walk is measured so a slow root is visible, not hidden.
pub fn census(root: &Path) -> R<VfsCensus> {
    if !root.exists() {
        return Err(Error::new(ErrorKind::Io)
            .context(format!("vfs census: {} does not exist", root.display())));
    }
    let started = std::time::Instant::now();
    let mut vfs = Vfs::new();
    let scan = vfs.scan_root("", root)?;
    let dir_files = vfs.add_directory("", root).map(|id| {
        vfs.mounts()
            .iter()
            .find(|m| m.id == id)
            .map(Mount::own_entries)
            .unwrap_or(0)
    })?;
    let pak_entries: usize = vfs
        .mounts()
        .iter()
        .filter(|m| matches!(m.source, MountSource::Pak(_)))
        .map(Mount::own_entries)
        .sum();
    let container_chunks: usize = vfs
        .mounts()
        .iter()
        .filter(|m| matches!(m.source, MountSource::ChunkFile(_)))
        .map(Mount::own_entries)
        .sum();
    let paks = scan.archives.len();
    let containers = scan.containers.len();
    let skipped = scan.skipped.clone();
    Ok(VfsCensus {
        root: root.to_string_lossy().into_owned(),
        mounts: vfs.mounts().len(),
        paks,
        containers,
        directory_files: dir_files,
        pak_entries,
        container_chunks,
        keys: vfs.key_count(),
        skipped,
        walk_ms: started.elapsed().as_millis(),
    })
}

// --- helpers ----------------------------------------------------------------------------------

/// Append `name` to `prefix` on a normalised path.
fn join_key(prefix: &str, name: &str) -> String {
    let n = normalise(name);
    if prefix.is_empty() {
        n
    } else if n.is_empty() {
        prefix.to_string()
    } else {
        format!("{prefix}/{n}")
    }
}

/// `#n`-suffix a repeated chunk stem so keys stay unique inside a container. The suffix is
/// the occurrence number: the second chunk with a stem is `{stem}#2`, the third `#3`, and the
/// first keeps the bare stem.
fn dedupe(stem: &str, seen: &mut HashMap<String, u32>) -> String {
    let n = seen.entry(stem.to_string()).or_insert(0);
    *n = n.saturating_add(1);
    if *n == 1 {
        stem.to_string()
    } else {
        format!("{stem}#{n}")
    }
}

/// Normalise a virtual path: lower-case, `\` → `/`, collapse runs of `/`, drop a leading
/// `./` or `/`. Bytes are only ever compared in this normalised form.
pub fn normalise(path: &str) -> String {
    let lowered = path.replace('\\', "/").to_ascii_lowercase();
    let mut out: Vec<&str> = Vec::new();
    for part in lowered.split('/') {
        if part.is_empty() || part == "." {
            continue;
        }
        out.push(part);
    }
    out.join("/")
}

/// The entry table of a PAK image as `(path, absolute data offset, size, looks zlib)`, plus the
/// data-area start.
type PakEntryList = (Vec<(String, u64, u32, bool)>, usize);

fn pak_entry_list(bytes: &[u8]) -> R<PakEntryList> {
    let archive = PakArchive::parse(bytes)?;
    let data_base = archive.data_base();
    let entries = archive
        .entries()
        .into_iter()
        .map(|e| {
            (
                e.full_path(),
                data_base as u64 + u64::from(e.data_offset),
                e.file_size,
                archive.looks_zlib(&e),
            )
        })
        .collect();
    Ok((entries, data_base))
}

/// Read the front of a PAK: through the declared data-area start (header, entry table and name
/// list). The flag is true when that is the whole file or the header could not say better.
fn read_pak_prefix(path: &Path) -> std::io::Result<(Vec<u8>, bool)> {
    const HEADER: usize = 0x5C;
    const OFF_DATA_AREA: usize = 0x54;
    let mut file = std::fs::File::open(path)?;
    let file_len = file.metadata()?.len();
    let mut head = vec![0u8; HEADER];
    let got = read_up_to(&mut file, &mut head)?;
    head.truncate(got);
    let declared = head
        .get(OFF_DATA_AREA..OFF_DATA_AREA + 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(u32::from_le_bytes)
        .map(u64::from);
    let want = match declared {
        Some(d) if d >= HEADER as u64 && d <= file_len => d,
        // No usable declaration: let the caller read everything.
        _ => return Ok((head, got as u64 >= file_len)),
    };
    file.seek(SeekFrom::Start(0))?;
    let mut buf = vec![0u8; want as usize];
    let got = read_up_to(&mut file, &mut buf)?;
    buf.truncate(got);
    Ok((buf, want >= file_len))
}

fn read_up_to(file: &mut std::fs::File, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        let Some(rest) = buf.get_mut(n..) else { break };
        match file.read(rest)? {
            0 => break,
            k => n += k,
        }
    }
    Ok(n)
}

/// Read exactly `len` bytes at `offset` from `path`.
fn read_at(path: &Path, offset: u64, len: u32) -> R<Vec<u8>> {
    let mut file = std::fs::File::open(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("vfs: open {}", path.display()))
            .context(e.to_string())
    })?;
    // Refuse a span the file cannot hold before reserving it: `len` comes from an archive's
    // entry table, so `u32::MAX` here would reserve 4 GiB and commit whatever the read gets
    // before failing (audit 2026-12-12, P1: allocation before span validation). The index
    // check is a snapshot of the mount, so the file is measured again here.
    let file_len = file
        .metadata()
        .map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("vfs: stat {}", path.display()))
                .context(e.to_string())
        })?
        .len();
    if offset
        .checked_add(u64::from(len))
        .is_none_or(|end| end > file_len)
    {
        return Err(Error::new(ErrorKind::Io).context(format!(
            "vfs: read {len} bytes at {offset} of {}: past the end ({file_len} bytes)",
            path.display()
        )));
    }
    file.seek(SeekFrom::Start(offset)).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("vfs: seek {} to {offset}", path.display()))
            .context(e.to_string())
    })?;
    let mut buf = vec![0u8; len as usize];
    file.read_exact(&mut buf).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!(
                "vfs: read {} bytes at {offset} of {}",
                len,
                path.display()
            ))
            .context(e.to_string())
    })?;
    Ok(buf)
}

/// Collect regular files under `dir` (depth-bounded, depth-first, deterministic).
fn collect_files(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth >= MAX_SCAN_DEPTH || out.len() >= MAX_INDEXED_ENTRIES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        // Symlinks are not followed: a link into a loop must not hang a scan.
        if ft.is_dir() {
            children.push(path);
        } else if ft.is_file() {
            out.push(path);
        }
    }
    children.sort();
    for c in children {
        collect_files(&c, out, depth.saturating_add(1));
    }
}

/// Collect `(file, parent dir)` pairs under `dir` (depth-bounded).
fn collect_files_by_dir(dir: &Path, out: &mut Vec<(PathBuf, PathBuf)>, depth: usize) {
    if depth >= MAX_SCAN_DEPTH || out.len() >= MAX_INDEXED_ENTRIES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            children.push(path);
        } else if ft.is_file() {
            out.push((path, dir.to_path_buf()));
        }
    }
    children.sort();
    for c in children {
        collect_files_by_dir(&c, out, depth.saturating_add(1));
    }
}
