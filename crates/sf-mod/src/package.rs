// SPDX-License-Identifier: GPL-3.0-or-later
//! A mod as one `.ofpak` file (M-E9, `docs/MODS.md` 8): the mod folder packed by `sf_pack`,
//! compressed per entry and readable in place.
//!
//! # The archive
//!
//! ```text
//! CONTENTS.txt              the index (below)
//! sfmod.json                the manifest
//! data/12.json              … every other file of the mod folder, at the same relative path
//! ```
//!
//! Each entry is its own zstd frame where that pays and is stored verbatim where it does not
//! ([`sf_pack`]'s writer decides), so a reader opens the file, reads the index, and reads one
//! entry at a time. No package is unpacked to read it.
//!
//! # The index
//!
//! `CONTENTS.txt` starts with the schema tag, then `mod`, `version` and `mod set` lines, then
//! `files <n>`, then one `<fnv1a-64 hex> <bytes> <relative path>` line per file, sorted by path,
//! and finally an optional `stream <fnv1a-64 hex>` line — the canonical mod-file hash a folder
//! would give ([`crate::hash_dir`]'s stream), so a reader can answer [`crate::ModFiles::hash`]
//! without reading an entry. A package written before that line existed has none and is read
//! once; a reader that predates it ignores the line (the file lines end the parse).
//! The relative path keeps its case; the archive's own key for the entry is lower case
//! ([`sf_pack::format::normalise_name`]), which is why [`open`] compares the two by key.
//!
//! # What [`open`] checks, and what [`verify`] adds
//!
//! [`open`] is the cheap check the game's boot runs; it reads the index and the manifest and
//! nothing else, so opening a 4 GB package costs its index:
//!
//! 1. The archive reads ([`Archive::open`]): the header, the index and the names.
//! 2. Every entry name and every index path is a plain relative path ([`is_plain_path`]): no
//!    absolute name, no drive letter, no backslash, no empty part, no `.` or `..`.
//! 3. The index parses, names a plain mod id, and lists exactly the files the archive holds
//!    (keys compared case-insensitively, the index itself excluded).
//! 4. `sfmod.json` is among the files and names the index's mod id.
//!
//! An opened package is kept for the process (keyed by path, length and modification time), so
//! one start opens a package once however many times the plan, the variant scan and the mount ask
//! for it.
//!
//! [`verify`] is the end-to-end check: [`open`], then every listed file read, its size compared
//! with the index and its FNV-1a hash recomputed (the archive's own crc32 is checked by the read
//! itself). Only the places that create or take in a package run it — the setup's import, the
//! editor's export/install/unpack, `sfkit verify.package` — because it reads the whole package.
//!
//! The reader is the one the game uses, so an archive that passes here mounts the same way.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_io::vfs::{PackageSource, Vfs};
use sf_pack::format::normalise_name;
use sf_pack::{Archive, EntryInput, PackWriter};

use crate::manifest::{is_plain_id, ModManifest, MANIFEST_NAME};

/// The package file's extension, without the dot (`ofpak`).
pub const PACKAGE_EXTENSION: &str = sf_pack::PACK_EXTENSION;
/// The index's file name at the archive root.
pub const INDEX_NAME: &str = "CONTENTS.txt";
/// The index's schema tag (its first line). Version 2: the package is an `.ofpak`, not a ZIP.
pub const INDEX_SCHEMA: &str = "openforce.package.v2";
/// The most files one index may list.
pub const MAX_INDEX_FILES: usize = 50_000;

/// One file line of the index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct IndexFile {
    /// The path inside the mod folder (`/`-separated, case kept).
    pub rel: String,
    /// The FNV-1a 64 hash of the file's bytes, as 16 lower-case hex digits.
    pub hash: String,
    /// The file's size in bytes.
    pub bytes: u64,
}

/// A parsed index.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Index {
    pub mod_id: String,
    pub version: String,
    /// The mod-set hash line (`None` when the package named none).
    pub mod_set: Option<String>,
    /// The files, in the order the index lists them.
    pub files: Vec<IndexFile>,
    /// The canonical stream hash of the files (`stream <hex>`), when the writer recorded it:
    /// [`crate::ModFiles::hash`] answers from this line instead of reading every entry.
    pub stream: Option<String>,
}

/// An opened package: the cheap check's answers ([`open`]).
#[derive(Debug)]
pub struct Package {
    /// The file the package was opened from.
    pub path: PathBuf,
    /// The archive, ready to read entries from.
    pub archive: Archive,
    /// The index, as the package carries it.
    pub index: Index,
    /// The manifest, parsed.
    pub manifest: ModManifest,
}

/// The FNV-1a 64 hash of a file's bytes, as 16 lower-case hex digits.
pub fn file_hash(bytes: &[u8]) -> String {
    format!("{:016x}", sf_core::hash::fnv1a64(bytes))
}

/// The package file name a mod id gets (`<id>.ofpak`).
pub fn file_name_for(mod_id: &str) -> String {
    format!("{mod_id}.{PACKAGE_EXTENSION}")
}

/// Whether `rel` is a plain relative path: non-empty, at most the archive's name ceiling, no
/// leading slash, no backslash, no colon (a drive letter), no control character, and no empty,
/// `.` or `..` part.
pub fn is_plain_path(rel: &str) -> bool {
    !rel.is_empty()
        && rel.len() <= sf_pack::MAX_NAME_BYTES
        && !rel.starts_with('/')
        && !rel.contains(['\\', ':'])
        && !rel.chars().any(char::is_control)
        && rel
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// The text of `CONTENTS.txt`. `files` must already be sorted by path.
pub fn index_text(
    mod_id: &str,
    version: &str,
    mod_set: Option<(&str, &[String])>,
    files: &[IndexFile],
) -> String {
    let mut text = String::new();
    text.push_str(INDEX_SCHEMA);
    text.push('\n');
    text.push_str(&format!("mod {mod_id}\n"));
    text.push_str(&format!("version {version}\n"));
    match mod_set {
        None => text.push_str("mod set none\n"),
        Some((hash, ids)) => {
            let listed = if ids.is_empty() {
                "-".to_string()
            } else {
                ids.join(",")
            };
            text.push_str(&format!("mod set {hash} {listed}\n"));
        }
    }
    text.push_str(&format!("files {}\n", files.len()));
    for file in files {
        text.push_str(&format!("{} {} {}\n", file.hash, file.bytes, file.rel));
    }
    text
}

/// Parse the index text. Every line is checked; a wrong schema or count is an error.
pub fn parse_index(text: &str) -> Result<Index, String> {
    let mut lines = text.lines();
    if lines.next() != Some(INDEX_SCHEMA) {
        return Err(format!(
            "{INDEX_NAME} does not carry the schema {INDEX_SCHEMA}"
        ));
    }
    let mod_id = field(lines.next(), "mod ")?;
    let version = field(lines.next(), "version ")?;
    let set_line = field(lines.next(), "mod set ")?;
    let mod_set = if set_line == "none" {
        None
    } else {
        set_line.split(' ').next().map(str::to_string)
    };
    let count: usize = field(lines.next(), "files ")?
        .parse()
        .map_err(|_| format!("{INDEX_NAME}: the file count is not a number"))?;
    if count > MAX_INDEX_FILES {
        return Err(format!(
            "{INDEX_NAME} lists {count} files; the maximum is {MAX_INDEX_FILES}"
        ));
    }
    let mut files = Vec::with_capacity(count);
    for _ in 0..count {
        let line = lines
            .next()
            .ok_or_else(|| format!("{INDEX_NAME} lists fewer files than it counts"))?;
        let mut parts = line.splitn(3, ' ');
        let hash = parts.next().unwrap_or_default().to_string();
        let bytes: u64 = parts
            .next()
            .unwrap_or_default()
            .parse()
            .map_err(|_| format!("{INDEX_NAME}: a size is not a number: {line}"))?;
        let rel = parts.next().unwrap_or_default().to_string();
        if hash.len() != 16 || !hash.bytes().all(|b| b.is_ascii_hexdigit()) || rel.is_empty() {
            return Err(format!("{INDEX_NAME}: a file line is malformed: {line}"));
        }
        files.push(IndexFile { rel, hash, bytes });
    }
    // The optional trailing line: the canonical stream hash (see the module doc). A package that
    // predates it has none, and a line that is not sixteen hex digits is ignored like any other
    // trailing text.
    let stream = lines
        .find_map(|line| line.strip_prefix("stream "))
        .map(str::trim)
        .filter(|v| v.len() == 16 && v.bytes().all(|b| b.is_ascii_hexdigit()))
        .map(str::to_string);
    Ok(Index {
        mod_id,
        version,
        mod_set,
        files,
        stream,
    })
}

fn field(line: Option<&str>, key: &str) -> Result<String, String> {
    line.and_then(|l| l.strip_prefix(key))
        .map(str::to_string)
        .ok_or_else(|| format!("{INDEX_NAME}: expected a \"{}\" line", key.trim_end()))
}

/// Pack a mod's files into the bytes of a package. `files` is `(relative path, bytes)`; the
/// index is written in path order, and the archive is deterministic for the same input. The index
/// carries the canonical stream hash of the files (the line [`crate::ModFiles::hash`] answers
/// from), so a package built here is hashed without reading an entry.
pub fn build(
    mod_id: &str,
    version: &str,
    mod_set: Option<(&str, &[String])>,
    mut files: Vec<(String, Vec<u8>)>,
) -> Result<Vec<u8>, String> {
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let stream = stream_hash(&files);
    let index_files: Vec<IndexFile> = files
        .iter()
        .map(|(rel, bytes)| IndexFile {
            rel: rel.clone(),
            hash: file_hash(bytes),
            bytes: bytes.len() as u64,
        })
        .collect();
    let mut index = index_text(mod_id, version, mod_set, &index_files);
    index.push_str(&format!("stream {stream}\n"));
    let mut writer = PackWriter::new();
    writer.add(EntryInput::new(INDEX_NAME, index.into_bytes()));
    for (rel, bytes) in files {
        writer.add(EntryInput::new(rel, bytes));
    }
    writer.finish().map_err(|e| e.to_string())
}

/// The canonical mod-file stream hash of `files`: the value [`crate::hash_dir`] gives a folder
/// holding the same content — FNV-1a 64 over `relative path`, NUL, the size as le64 and the bytes,
/// file after file in path order (by component, as a `PathBuf` sorts).
pub fn stream_hash(files: &[(String, Vec<u8>)]) -> String {
    let mut ordered: Vec<&(String, Vec<u8>)> = files.iter().collect();
    ordered.sort_by(|a, b| a.0.split('/').cmp(b.0.split('/')));
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for (rel, bytes) in ordered {
        h = crate::discover::fnv_continue(h, rel.as_bytes());
        h = crate::discover::fnv_continue(h, &[0]);
        h = crate::discover::fnv_continue(h, &(bytes.len() as u64).to_le_bytes());
        h = crate::discover::fnv_continue(h, bytes);
    }
    format!("{h:016x}")
}

/// The most opened packages a process keeps. An index is tens of bytes per entry (a 100,000-file
/// overhaul is a few megabytes), and a tool that walks a folder of packages must not hold them
/// all: past this many the cache starts over.
const MAX_OPEN_PACKAGES: usize = 48;

/// A package this process has opened.
#[derive(Debug)]
struct Cached {
    /// The file's path, canonicalised so two spellings of one package share the entry.
    key: PathBuf,
    /// Its length and modification time: a package replaced on disk is opened again.
    stamp: (u64, u128),
    package: Arc<Package>,
}

fn open_cache() -> &'static std::sync::Mutex<Vec<Cached>> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<Vec<Cached>>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(Vec::new()))
}

/// A file's length and modification time (nanoseconds since the epoch), when it can be read.
fn stamp_of(path: &Path) -> Option<(u64, u128)> {
    let meta = std::fs::metadata(path).ok()?;
    let nanos = meta
        .modified()
        .ok()?
        .duration_since(std::time::UNIX_EPOCH)
        .ok()?
        .as_nanos();
    Some((meta.len(), nanos))
}

/// Open a package and check what the index and the archive's own listing can prove (the module
/// doc lists the checks). **No entry's bytes are read**: opening a 4 GB package costs its index.
/// An opened package is kept for the process — keyed by path, length and modification time — so a
/// start opens a package once, however many times the plan, the scan and the mount ask for it.
pub fn open(path: &Path) -> Result<Arc<Package>, String> {
    open_with_cache(path)
}

/// [`open`], then every listed file read and compared with the index: size and FNV-1a hash, with
/// the archive's own crc32 checked by the read. This is the end-to-end check of a package that is
/// created or taken in; it reads the whole package, so the game's boot never calls it.
pub fn verify(path: &Path) -> Result<Arc<Package>, String> {
    let package = open_with_cache(path)?;
    let mut reader = package
        .archive
        .open_reader()
        .map_err(|e| format!("{}: {e}", path.display()))?;
    for file in &package.index.files {
        let data = reader
            .read(&file.rel)
            .map_err(|e| format!("\"{}\": {e}", file.rel))?;
        if data.len() as u64 != file.bytes {
            return Err(format!(
                "\"{}\" is {} bytes; the index says {}",
                file.rel,
                data.len(),
                file.bytes
            ));
        }
        if file_hash(&data) != file.hash {
            return Err(format!("\"{}\" fails its hash in the index", file.rel));
        }
    }
    Ok(package)
}

/// The one open: the cache first, else [`open_checked`] and a cache insert.
fn open_with_cache(path: &Path) -> Result<Arc<Package>, String> {
    let key = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let stamp = stamp_of(path);
    if let (Some(stamp), Ok(cache)) = (stamp, open_cache().lock()) {
        if let Some(hit) = cache.iter().find(|c| c.key == key && c.stamp == stamp) {
            return Ok(Arc::clone(&hit.package));
        }
    }
    let package = Arc::new(open_checked(path)?);
    if let (Some(stamp), Ok(mut cache)) = (stamp, open_cache().lock()) {
        cache.retain(|c| c.key != key);
        if cache.len() >= MAX_OPEN_PACKAGES {
            cache.clear();
        }
        cache.push(Cached {
            key,
            stamp,
            package: Arc::clone(&package),
        });
    }
    Ok(package)
}

/// Read and check a package from disk, uncached (`open`).
fn open_checked(path: &Path) -> Result<Package, String> {
    let archive = Archive::open(path).map_err(|e| format!("{}: {e}", path.display()))?;
    for entry in archive.entries() {
        if !is_plain_path(&entry.name) {
            return Err(format!(
                "the package holds \"{}\", which is not a plain relative path",
                entry.name
            ));
        }
    }

    let index_bytes = archive
        .read(INDEX_NAME)
        .map_err(|_| format!("the package has no {INDEX_NAME}"))?;
    let index_text =
        String::from_utf8(index_bytes).map_err(|_| format!("{INDEX_NAME} is not UTF-8"))?;
    let index = parse_index(&index_text)?;
    if !is_plain_id(&index.mod_id) {
        return Err(format!(
            "the package names mod \"{}\", which is not a plain id",
            index.mod_id
        ));
    }

    // The index's paths, keyed the way the archive keys them. Two paths that differ only in
    // case would be one entry in the archive, so they are refused here.
    let mut listed: BTreeMap<String, &IndexFile> = BTreeMap::new();
    for file in &index.files {
        if !is_plain_path(&file.rel) {
            return Err(format!(
                "{INDEX_NAME} lists \"{}\", which is not a plain relative path",
                file.rel
            ));
        }
        let key = normalise_name(&file.rel)
            .ok_or_else(|| format!("{INDEX_NAME} lists \"{}\", which names no file", file.rel))?;
        if listed.insert(key, file).is_some() {
            return Err(format!(
                "{INDEX_NAME} lists \"{}\" twice (names are compared without case)",
                file.rel
            ));
        }
    }
    let index_key = normalise_name(INDEX_NAME).unwrap_or_default();
    let on_disk: BTreeSet<&str> = archive
        .entries()
        .iter()
        .map(|e| e.name.as_str())
        .filter(|name| *name != index_key)
        .collect();
    if on_disk.len() != listed.len() || listed.keys().any(|k| !on_disk.contains(k.as_str())) {
        return Err(format!(
            "the index lists {} files and the archive holds {}; they must list the same files",
            listed.len(),
            on_disk.len()
        ));
    }

    let manifest_bytes = archive
        .read(MANIFEST_NAME)
        .map_err(|_| format!("the package has no {MANIFEST_NAME}"))?;
    let manifest = ModManifest::parse(&manifest_bytes)?;
    if manifest.id != index.mod_id {
        return Err(format!(
            "{MANIFEST_NAME} names \"{}\", the index \"{}\"",
            manifest.id, index.mod_id
        ));
    }

    Ok(Package {
        path: path.to_path_buf(),
        archive,
        index,
        manifest,
    })
}

/// The package's archive as the VFS's [`PackageSource`]: the entries but the index, each read
/// through `sf_pack`'s checked reader. `sf-io` cannot name `sf-pack` (both are layer 1), so the
/// adapter sits here, above both. The opened package is shared, not copied.
#[derive(Debug)]
struct ArchiveSource {
    package: Arc<Package>,
}

impl PackageSource for ArchiveSource {
    fn entries(&self) -> Vec<(String, u64)> {
        let index_key = normalise_name(INDEX_NAME).unwrap_or_default();
        self.package
            .archive
            .entries()
            .iter()
            .filter(|e| e.name != index_key)
            .map(|e| (e.name.clone(), e.original_size))
            .collect()
    }

    fn read(&self, name: &str) -> sf_core::error::R<Vec<u8>> {
        self.package
            .archive
            .read(name)
            .map_err(sf_core::error::Error::from)
    }
}

/// Mount the package at `path` into `vfs` under `prefix`: [`open`] checks it (the index and the
/// manifest, not the payload), then its entries are served as keys (the index file is not an
/// entry). A later mount shadows an earlier one, as for any VFS source.
pub fn mount(vfs: &mut Vfs, prefix: &str, path: &Path) -> sf_core::error::R<u32> {
    let package = open(path).map_err(|e| {
        sf_core::error::Error::new(sf_core::error::ErrorKind::Parse)
            .context(format!("package {}", path.display()))
            .context(e)
    })?;
    vfs.add_package(prefix, path, Arc::new(ArchiveSource { package }))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    #[test]
    fn a_checked_package_mounts_into_the_vfs_and_its_entries_read_back() {
        let bytes = build(
            "demo",
            "1.0.0",
            None,
            vec![
                (
                    MANIFEST_NAME.to_string(),
                    br#"{"id":"demo","name":"Demo","version":"1.0.0"}"#.to_vec(),
                ),
                ("data/12.json".to_string(), b"[]".to_vec()),
            ],
        )
        .expect("build");
        let path = write_temp("mount", &bytes);
        let mut vfs = Vfs::new();
        mount(&mut vfs, "mods/demo", &path).expect("mount");
        assert_eq!(
            vfs.read_virtual("mods/demo/data/12.json").expect("read"),
            b"[]"
        );
        assert!(
            vfs.resolve("mods/demo/contents.txt").is_none(),
            "the index is not an entry"
        );
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn a_damaged_package_does_not_mount() {
        let bytes = build(
            "demo",
            "1.0.0",
            None,
            vec![(MANIFEST_NAME.to_string(), b"{}".to_vec())],
        )
        .expect("build");
        let truncated = bytes
            .get(..bytes.len().saturating_sub(4))
            .unwrap_or_default();
        let path = write_temp("mount-bad", truncated);
        let mut vfs = Vfs::new();
        assert!(mount(&mut vfs, "mods/demo", &path).is_err());
        assert_eq!(vfs.key_count(), 0);
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    fn sample_files() -> Vec<(String, Vec<u8>)> {
        vec![
            (
                MANIFEST_NAME.to_string(),
                br#"{"id":"demo","name":"Demo","version":"1.0.0"}"#.to_vec(),
            ),
            ("data/12.json".to_string(), b"[]".to_vec()),
            ("Texture/My File.dds".to_string(), vec![1u8, 2, 3, 255]),
        ]
    }

    fn write_temp(name: &str, bytes: &[u8]) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sfmod-pkg-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("dir");
        let path = dir.join(file_name_for("demo"));
        std::fs::write(&path, bytes).expect("write");
        path
    }

    #[test]
    fn index_round_trips_and_keeps_the_case_of_a_path() {
        let files = vec![IndexFile {
            rel: "Texture/My File.dds".to_string(),
            hash: file_hash(b"x"),
            bytes: 1,
        }];
        let ids = vec!["core".to_string(), "extra".to_string()];
        let text = index_text("demo", "1.2.0", Some(("0123456789abcdef", &ids)), &files);
        let back = parse_index(&text).expect("parse");
        assert_eq!(back.mod_id, "demo");
        assert_eq!(back.version, "1.2.0");
        assert_eq!(back.mod_set.as_deref(), Some("0123456789abcdef"));
        assert_eq!(back.files, files);
        let none = index_text("demo", "1.0.0", None, &[]);
        assert_eq!(parse_index(&none).expect("parse").mod_set, None);
        assert!(parse_index("something else\n").is_err());
    }

    #[test]
    fn a_count_above_the_ceiling_is_refused_before_anything_is_read() {
        let text = format!("{INDEX_SCHEMA}\nmod a\nversion 1\nmod set none\nfiles 999999999\n");
        assert!(parse_index(&text).is_err());
    }

    #[test]
    fn plain_paths_are_the_only_paths() {
        assert!(is_plain_path("data/12.json"));
        assert!(is_plain_path("texture/my file.dds"));
        for bad in [
            "", "/abs", "../evil", "a/../b", "a//b", "./a", "C:/x", "a\\b", "a\nb",
        ] {
            assert!(!is_plain_path(bad), "{bad:?} must be refused");
        }
    }

    #[test]
    fn build_then_verify_checks_every_file_and_the_manifest() {
        let bytes = build("demo", "1.0.0", None, sample_files()).expect("build");
        let path = write_temp("ok", &bytes);
        let package = verify(&path).expect("verify");
        assert_eq!(package.manifest.id, "demo");
        assert_eq!(package.index.files.len(), 3);
        for file in &package.index.files {
            let data = package.archive.read(&file.rel).expect("read");
            assert_eq!(file_hash(&data), file.hash, "{}", file.rel);
            assert_eq!(data.len() as u64, file.bytes, "{}", file.rel);
        }
        // The build records the canonical stream, and it is the value a folder with the same
        // files gives ([`crate::hash_dir`]), so a package's hash equals its folder's.
        let stream = package.index.stream.clone().expect("the stream line");
        let folder = path.parent().expect("parent").join("demo-folder");
        for (rel, bytes) in sample_files() {
            let file = rel.split('/').fold(folder.clone(), |p, part| p.join(part));
            std::fs::create_dir_all(file.parent().expect("parent")).expect("dir");
            std::fs::write(&file, &bytes).expect("write");
        }
        let (_bytes, _files, folder_hash) = crate::hash_dir(&folder).expect("hash");
        assert_eq!(stream, folder_hash);
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    /// `open` proves the index and the archive's listing agree and reads no payload; `verify`
    /// reads every entry, so a payload changed under an unchanged index passes `open` and fails
    /// `verify`. That split is what keeps the boot off a package's bytes.
    #[test]
    fn open_reads_the_index_only_and_verify_reads_the_entries() {
        let bytes = build("demo", "1.0.0", None, sample_files()).expect("build");
        let path = write_temp("payload", &bytes);
        let at = open(&path)
            .expect("open")
            .archive
            .entry("data/12.json")
            .expect("entry")
            .payload_offset as usize;
        let mut damaged = bytes.clone();
        if let Some(byte) = damaged.get_mut(at) {
            *byte ^= 0xFF;
        }
        std::fs::write(&path, &damaged).expect("write");
        assert!(
            open(&path).is_ok(),
            "open does not read the payload; the index and the listing still agree"
        );
        let err = verify(&path).expect_err("verify reads the entry");
        assert!(err.contains("12.json"), "{err}");
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn a_manifest_that_names_another_mod_is_refused() {
        let files = vec![(
            MANIFEST_NAME.to_string(),
            br#"{"id":"other","name":"O","version":"1.0.0"}"#.to_vec(),
        )];
        let bytes = build("demo", "1.0.0", None, files).expect("build");
        let path = write_temp("foreign", &bytes);
        let err = open(&path).expect_err("must refuse");
        assert!(err.contains("other"), "{err}");
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn an_index_that_disagrees_with_the_bytes_is_refused() {
        // The index claims the wrong bytes for data/12.json.
        let files = sample_files();
        let index_files: Vec<IndexFile> = files
            .iter()
            .map(|(rel, bytes)| IndexFile {
                rel: rel.clone(),
                hash: if rel == "data/12.json" {
                    file_hash(b"[1]")
                } else {
                    file_hash(bytes)
                },
                bytes: bytes.len() as u64,
            })
            .collect();
        let index = index_text("demo", "1.0.0", None, &index_files);
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new(INDEX_NAME, index.into_bytes()));
        for (rel, bytes) in sample_files() {
            writer.add(EntryInput::new(rel, bytes));
        }
        let bytes = writer.finish().expect("write");
        let path = write_temp("tamper", &bytes);
        // The index and the archive agree on *which* files exist, so `open` accepts the package;
        // the hash of the bytes is what `verify` checks.
        assert!(open(&path).is_ok());
        let err = verify(&path).expect_err("must refuse");
        assert!(err.contains("12.json"), "{err}");
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }

    #[test]
    fn an_index_that_lists_a_file_the_archive_lacks_is_refused() {
        let index = index_text(
            "demo",
            "1.0.0",
            None,
            &[
                IndexFile {
                    rel: "sfmod.json".to_string(),
                    hash: file_hash(b"{}"),
                    bytes: 2,
                },
                IndexFile {
                    rel: "data/none.json".to_string(),
                    hash: file_hash(b"[]"),
                    bytes: 2,
                },
            ],
        );
        let mut writer = PackWriter::new();
        writer.add(EntryInput::new(INDEX_NAME, index.into_bytes()));
        writer.add(EntryInput::new(MANIFEST_NAME, b"{}".to_vec()));
        let path = write_temp("missing", &writer.finish().expect("write"));
        assert!(open(&path).is_err());
        let _ = std::fs::remove_dir_all(path.parent().expect("parent"));
    }
}
