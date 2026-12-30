// SPDX-License-Identifier: GPL-3.0-or-later
//! A mod's files, read the same way whether the mod is a folder or an `.ofpak` package
//! (`docs/MODS.md` 8).
//!
//! The load path asks a mod five things: its manifest, the files directly under a folder (the
//! `data/` overlays), one file by its relative path (`tuning.conf`), the files under a folder with
//! a suffix (the scripts), and the canonical hash of all its files. A folder answers from the disk
//! (the hash is [`crate::hash_dir`]'s); a package answers from its index and its archive. For the
//! same content the answers are the same, so a mod's merged rows, tuning and mod-set hash do not
//! depend on how the mod is packed. The test module checks that for each question.
//!
//! The package's index file (`CONTENTS.txt`) is never one of a mod's files.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::discover::{fnv_continue, hash_dir};
use crate::manifest::ModManifest;
use crate::package::{self, IndexFile, Package};

/// A mod as the loader reads it: a folder, or one `.ofpak` package.
#[derive(Debug)]
pub enum ModFiles {
    /// A mod folder: its files are read from the disk.
    Folder(PathBuf),
    /// A package file: its files are read from the archive. Shared, because the open is kept for
    /// the process ([`package::open`]).
    Package(Arc<Package>),
}

impl ModFiles {
    /// Open the mod at `path`. A path ending in `.ofpak` is a package and is opened (and checked)
    /// by [`package::open`], which reads its index and manifest only — the game's boot opens
    /// every package in `mods/` this way, so no payload is read here; the end-to-end check is
    /// [`package::verify`] and belongs to the places that create or import a package. Any other
    /// path is a folder.
    pub fn open(path: &Path) -> Result<ModFiles, String> {
        if Self::is_package_path(path) {
            package::open(path).map(ModFiles::Package)
        } else {
            Ok(ModFiles::Folder(path.to_path_buf()))
        }
    }

    /// Whether a mod path names a package (by its `.ofpak` extension, without reading it).
    pub fn is_package_path(path: &Path) -> bool {
        path.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case(package::PACKAGE_EXTENSION))
    }

    /// Whether the mod is a package.
    pub fn is_package(&self) -> bool {
        matches!(self, ModFiles::Package(_))
    }

    /// The mod's manifest: `None` for a folder without `sfmod.json`. A package always has one (the
    /// check requires it).
    pub fn manifest(&self) -> Result<Option<ModManifest>, String> {
        match self {
            ModFiles::Folder(dir) => ModManifest::load(dir),
            ModFiles::Package(p) => Ok(Some(p.manifest.clone())),
        }
    }

    /// One file by its relative path (`/`-separated), `None` when the mod does not carry it. A
    /// file larger than `max` is an error, not a read.
    pub fn read_limited(&self, rel: &str, max: u64) -> Result<Option<Vec<u8>>, String> {
        match self {
            ModFiles::Folder(dir) => {
                let mut path = dir.clone();
                for part in rel.split('/') {
                    path.push(part);
                }
                let meta = match std::fs::metadata(&path) {
                    Ok(meta) => meta,
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
                    Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
                };
                if !meta.is_file() {
                    return Ok(None);
                }
                if meta.len() > max {
                    return Err(format!(
                        "{} is {} bytes; the maximum is {max}",
                        path.display(),
                        meta.len()
                    ));
                }
                std::fs::read(&path)
                    .map(Some)
                    .map_err(|e| format!("cannot read {}: {e}", path.display()))
            }
            ModFiles::Package(p) => {
                let Some(file) = index_file(p, rel) else {
                    return Ok(None);
                };
                if file.bytes > max {
                    return Err(format!(
                        "{} is {} bytes in {}; the maximum is {max}",
                        file.rel,
                        file.bytes,
                        p.path.display()
                    ));
                }
                p.archive
                    .read(&file.rel)
                    .map(Some)
                    .map_err(|e| format!("{}: {e}", file.rel))
            }
        }
    }

    /// The names of the files directly under `dir` (no sub-folders), sorted by name. A folder
    /// that does not exist has none.
    pub fn list_dir(&self, dir: &str) -> Result<Vec<String>, String> {
        match self {
            ModFiles::Folder(root) => {
                let mut path = root.clone();
                for part in dir.split('/') {
                    path.push(part);
                }
                if !path.is_dir() {
                    return Ok(Vec::new());
                }
                let entries = std::fs::read_dir(&path)
                    .map_err(|e| format!("cannot list {}: {e}", path.display()))?;
                let mut names: Vec<String> = Vec::new();
                for entry in entries.flatten() {
                    if entry.path().is_file() {
                        names.push(entry.file_name().to_string_lossy().into_owned());
                    }
                }
                names.sort();
                Ok(names)
            }
            ModFiles::Package(p) => {
                let prefix = format!("{}/", dir.trim_end_matches('/').to_lowercase());
                let mut names: Vec<String> = p
                    .index
                    .files
                    .iter()
                    .filter(|f| f.rel.to_lowercase().starts_with(&prefix))
                    .filter_map(|f| {
                        let rest = f.rel.get(prefix.len()..)?;
                        (!rest.contains('/')).then(|| rest.to_string())
                    })
                    .collect();
                names.sort();
                Ok(names)
            }
        }
    }

    /// The relative paths of every file under `dir` whose name ends in `suffix` (case-insensitive
    /// on the suffix), sorted by their lower-case key, so a folder and a package list alike.
    pub fn files_under(&self, dir: &str, suffix: &str) -> Result<Vec<String>, String> {
        let suffix = suffix.to_lowercase();
        let mut rels: Vec<String> = match self {
            ModFiles::Folder(root) => {
                let mut base = root.clone();
                for part in dir.split('/') {
                    base.push(part);
                }
                let mut found: Vec<PathBuf> = Vec::new();
                collect(&base, &mut found, 0);
                found
                    .iter()
                    .filter_map(|p| p.strip_prefix(root).ok())
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .collect()
            }
            ModFiles::Package(p) => {
                let prefix = format!("{}/", dir.trim_end_matches('/').to_lowercase());
                p.index
                    .files
                    .iter()
                    .filter(|f| f.rel.to_lowercase().starts_with(&prefix))
                    .map(|f| f.rel.clone())
                    .collect()
            }
        };
        rels.retain(|r| r.to_lowercase().ends_with(&suffix));
        rels.sort_by_key(|r| r.to_lowercase());
        Ok(rels)
    }

    /// The relative path of every file of the mod (`/` separators, the package's own index file
    /// left out), sorted by their lower-case key, so a folder and a package list alike.
    pub fn all_files(&self) -> Result<Vec<String>, String> {
        let mut rels: Vec<String> = match self {
            ModFiles::Folder(root) => {
                let mut found: Vec<PathBuf> = Vec::new();
                collect(root, &mut found, 0);
                found
                    .iter()
                    .filter_map(|p| p.strip_prefix(root).ok())
                    .map(|p| p.to_string_lossy().replace('\\', "/"))
                    .collect()
            }
            ModFiles::Package(p) => p.index.files.iter().map(|f| f.rel.clone()).collect(),
        };
        rels.sort_by_key(|r| r.to_lowercase());
        Ok(rels)
    }
    /// The canonical hash of the mod's files: the count, the total size and the FNV-1a 64 over
    /// every file in path order, each fed as `relative path NUL size(le64) bytes`. For a folder
    /// this is [`hash_dir`]; a package answers from the index's `stream` line, which
    /// [`package::build`] writes from the same stream — an entry is read only when a package
    /// predates that line (one read per process, the package being kept).
    pub fn hash(&self) -> Result<(u64, usize, String), String> {
        match self {
            ModFiles::Folder(dir) => hash_dir(dir).map_err(|e| e.to_string()),
            ModFiles::Package(p) => {
                let bytes = p.index.files.iter().map(|f| f.bytes).sum::<u64>();
                if let Some(stream) = &p.index.stream {
                    return Ok((bytes, p.index.files.len(), stream.clone()));
                }
                let mut files: Vec<&IndexFile> = p.index.files.iter().collect();
                // Path order by component, as a folder's `PathBuf` sort is.
                files.sort_by(|a, b| a.rel.split('/').cmp(b.rel.split('/')));
                let mut h: u64 = 0xcbf2_9ce4_8422_2325;
                let mut bytes = 0u64;
                for file in &files {
                    let data = p
                        .archive
                        .read(&file.rel)
                        .map_err(|e| format!("{}: {e}", file.rel))?;
                    h = fnv_continue(h, file.rel.as_bytes());
                    h = fnv_continue(h, &[0]);
                    h = fnv_continue(h, &(data.len() as u64).to_le_bytes());
                    h = fnv_continue(h, &data);
                    bytes = bytes.saturating_add(data.len() as u64);
                }
                Ok((bytes, files.len(), format!("{h:016x}")))
            }
        }
    }
}

/// The index entry for a relative path, matched the way the archive matches names (no case).
fn index_file<'a>(p: &'a Package, rel: &str) -> Option<&'a IndexFile> {
    let key = sf_pack::format::normalise_name(rel)?;
    p.index
        .files
        .iter()
        .find(|f| sf_pack::format::normalise_name(&f.rel).is_some_and(|k| k == key))
}

/// Every regular file under `dir`, depth-bounded like [`hash_dir`]'s walk.
fn collect(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth >= 8 || out.len() >= 100_000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if entry.file_type().is_ok_and(|t| t.is_dir()) {
            collect(&path, out, depth + 1);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// The same mod content as a folder and as a package.
    fn content() -> Vec<(String, Vec<u8>)> {
        vec![
            (
                crate::MANIFEST_NAME.to_string(),
                br#"{"id":"demo","name":"Demo","version":"1.0.0"}"#.to_vec(),
            ),
            ("data/12.json".to_string(), b"[]".to_vec()),
            ("data/Notes.txt".to_string(), b"x".to_vec()),
            ("tuning.conf".to_string(), b"[camera]\nzoom = 2\n".to_vec()),
            ("script/a.lua".to_string(), b"x = 1\n".to_vec()),
            ("script/sub/B.LUA".to_string(), b"y = 2\n".to_vec()),
            ("texture/a.dds".to_string(), vec![1u8, 2, 3]),
        ]
    }

    /// Writes the content as a folder and as a package under a fresh temp folder.
    fn both(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("sfmod-files-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let folder = root.join("demo");
        for (rel, bytes) in content() {
            let mut path = folder.clone();
            for part in rel.split('/') {
                path.push(part);
            }
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &bytes).unwrap();
        }
        let packed = root.join("demo.ofpak");
        let bytes = package::build("demo", "1.0.0", None, content()).unwrap();
        std::fs::write(&packed, bytes).unwrap();
        (root, folder, packed)
    }

    #[test]
    fn a_folder_and_its_package_answer_every_question_alike() {
        let (root, folder, packed) = both("alike");
        let as_folder = ModFiles::open(&folder).unwrap();
        let as_package = ModFiles::open(&packed).unwrap();
        assert!(!as_folder.is_package());
        assert!(as_package.is_package());

        assert_eq!(
            as_folder.manifest().unwrap(),
            as_package.manifest().unwrap()
        );
        assert_eq!(
            as_folder.list_dir("data").unwrap(),
            as_package.list_dir("data").unwrap()
        );
        assert_eq!(
            as_package.list_dir("data").unwrap(),
            ["12.json", "Notes.txt"]
        );
        assert_eq!(
            as_folder.read_limited("tuning.conf", 1024).unwrap(),
            as_package.read_limited("tuning.conf", 1024).unwrap()
        );
        assert_eq!(as_package.read_limited("absent.txt", 1024).unwrap(), None);
        assert_eq!(as_folder.read_limited("absent.txt", 1024).unwrap(), None);
        assert_eq!(
            as_folder.files_under("script", ".lua").unwrap(),
            as_package.files_under("script", ".lua").unwrap()
        );
        assert_eq!(
            as_package.files_under("script", ".lua").unwrap(),
            ["script/a.lua", "script/sub/B.LUA"]
        );
        for rel in as_package.files_under("script", ".lua").unwrap() {
            assert_eq!(
                as_folder.read_limited(&rel, 1024).unwrap(),
                as_package.read_limited(&rel, 1024).unwrap(),
                "{rel}"
            );
        }
        assert_eq!(as_folder.hash().unwrap(), as_package.hash().unwrap());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn an_oversized_file_is_refused_in_both_forms() {
        let (root, folder, packed) = both("big");
        assert!(ModFiles::open(&folder)
            .unwrap()
            .read_limited("tuning.conf", 4)
            .is_err());
        assert!(ModFiles::open(&packed)
            .unwrap()
            .read_limited("tuning.conf", 4)
            .is_err());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_damaged_package_does_not_open_as_a_mod() {
        let (root, _folder, packed) = both("damaged");
        let archive = sf_pack::Archive::open(&packed).unwrap();
        let last = archive.entries().last().unwrap();
        let payload_end = (last.payload_offset + last.stored_size) as usize;
        drop(archive);
        let bytes = std::fs::read(&packed).unwrap();
        // Cutting into the payloads is damage a mod must refuse. Cutting only the ZIP
        // trailer after them is not (ASSETS-04-PACK-14): the entries are whole and the
        // pack opens as an OFPACK with no ZIP side, as a pack written before the ZIP
        // side existed always has.
        let cut = bytes.get(..payload_end - 1).unwrap_or_default();
        std::fs::write(&packed, cut).unwrap();
        assert!(ModFiles::open(&packed).is_err());
        let cut = bytes.get(..payload_end).unwrap_or_default();
        std::fs::write(&packed, cut).unwrap();
        assert!(ModFiles::open(&packed).is_ok());
        let _ = std::fs::remove_dir_all(root);
    }
}
