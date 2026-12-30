// SPDX-License-Identifier: GPL-3.0-or-later
//! Cache collection and offline bundles (MODREPO-01-90, plan sections 7.6 and 9.1).
//! **Ours**: the original has no mod repository.
//!
//! The cache is content addressed (`cache/<sha256>.ofpak`). Its budget is 2 GiB by default:
//! when it is exceeded, unreferenced blobs go least-recently-used first; a referenced blob
//! (an installed package's source, a pinned rollback slot) is never removed; `.part` files
//! and their records older than 14 days are removed. A bundle is a folder of cached
//! `.ofpak` files plus the index entries that describe them, for a LAN party without
//! internet: exporting copies verified blobs, importing re-verifies every blob's SHA-256
//! before it enters the cache.

use crate::index::IndexDoc;
use crate::limits::{CACHE_BUDGET_DEFAULT, PART_MAX_AGE_SECS};
use crate::text;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The bundle manifest's name.
pub const BUNDLE_NAME: &str = "bundle.json";
/// The bundle manifest's format.
pub const BUNDLE_FORMAT: &str = "openforce.modbundle.v1";
/// The largest bundle manifest (one bounded index set).
pub const BUNDLE_MAX_BYTES: u64 = crate::limits::INDEX_MAX_RAW + 1024 * 1024;

/// What one collection removed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GcReport {
    /// Removed file names.
    pub removed: Vec<String>,
    /// Blobs kept.
    pub kept: usize,
    /// The cache's size after collection.
    pub bytes_after: u64,
}

/// A file's modification time in unix seconds (0 when unknown).
fn mtime_secs(path: &Path) -> u64 {
    std::fs::metadata(path)
        .and_then(|meta| meta.modified())
        .ok()
        .and_then(|time| time.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// One cache entry: its path, size, age.
struct CacheFile {
    path: PathBuf,
    name: String,
    bytes: u64,
    mtime: u64,
}

/// Collect the cache (MODREPO-01-90): old parts first, then unreferenced blobs over the
/// budget, least recently used first. A `referenced` name is a sha256 hex string.
pub fn gc(
    cache_dir: &Path,
    budget: u64,
    referenced: &BTreeSet<String>,
    now_secs: u64,
) -> Result<GcReport, String> {
    let mut report = GcReport::default();
    let entries = match std::fs::read_dir(cache_dir) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(report),
        Err(e) => return Err(format!("cannot read {}: {e}", cache_dir.display())),
    };
    let mut files: Vec<CacheFile> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name().to_string_lossy().into_owned();
        let meta = match std::fs::metadata(&path) {
            Ok(meta) if meta.is_file() => meta,
            _ => continue,
        };
        files.push(CacheFile {
            mtime: mtime_secs(&path),
            bytes: meta.len(),
            name,
            path,
        });
    }
    // 1. Parts and records older than 14 days.
    for file in &files {
        let is_part = file.name.ends_with(".part") || file.name.ends_with(".part.json");
        if is_part && now_secs.saturating_sub(file.mtime) > PART_MAX_AGE_SECS {
            match std::fs::remove_file(&file.path) {
                Ok(()) => report.removed.push(file.name.clone()),
                Err(e) => return Err(format!("cannot remove {}: {e}", file.path.display())),
            }
        }
    }
    let mut blobs: Vec<&CacheFile> = files
        .iter()
        .filter(|file| file.name.ends_with(".ofpak"))
        .collect();
    // 2. Budget: unreferenced blobs, least recently used first.
    let mut total: u64 = blobs.iter().map(|file| file.bytes).sum();
    if total > budget {
        blobs.sort_by_key(|file| file.mtime);
        for file in &blobs {
            if total <= budget {
                break;
            }
            let sha = file.name.trim_end_matches(".ofpak");
            if referenced.contains(sha) {
                continue;
            }
            match std::fs::remove_file(&file.path) {
                Ok(()) => {
                    total = total.saturating_sub(file.bytes);
                    report.removed.push(file.name.clone());
                }
                Err(e) => return Err(format!("cannot remove {}: {e}", file.path.display())),
            }
        }
    }
    report.kept = blobs.iter().filter(|file| file.path.is_file()).count();
    report.bytes_after = total;
    Ok(report)
}

/// The default budget (2 GiB, MODREPO-01-90).
pub fn default_budget() -> u64 {
    CACHE_BUDGET_DEFAULT
}

/// One exported bundle.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Bundle {
    /// The index documents (their exact text) the blobs belong to.
    pub indexes: Vec<String>,
    /// The blobs that were copied (sha256 hex).
    pub blobs: Vec<String>,
}

impl Bundle {
    /// Parse a bundle manifest (bounded).
    pub fn parse(bytes: &[u8]) -> Result<Bundle, String> {
        if bytes.len() as u64 > BUNDLE_MAX_BYTES {
            return Err(format!(
                "the bundle manifest is {} bytes; the maximum is {BUNDLE_MAX_BYTES}",
                bytes.len()
            ));
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        if !text::json_depth_ok(&value, crate::limits::MAX_JSON_DEPTH) {
            return Err("the bundle manifest nests deeper than 32".to_string());
        }
        let object = value
            .as_object()
            .ok_or_else(|| "the bundle manifest must be an object".to_string())?;
        let format = object
            .get("format")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if format != BUNDLE_FORMAT {
            return Err(format!(
                "the bundle format is {format:?}; this build reads {BUNDLE_FORMAT:?}"
            ));
        }
        let strings = |key: &str| -> Result<Vec<String>, String> {
            match object.get(key) {
                None | Some(serde_json::Value::Null) => Ok(Vec::new()),
                Some(serde_json::Value::Array(items)) => items
                    .iter()
                    .map(|item| {
                        item.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| format!("\"{key}\" holds a non-string"))
                    })
                    .collect(),
                Some(other) => Err(format!("\"{key}\" must be an array, got {other}")),
            }
        };
        let indexes = strings("indexes")?;
        if indexes.len() > crate::limits::MAX_TRUST_REPOS {
            return Err("the bundle holds too many index documents".to_string());
        }
        let blobs = strings("blobs")?;
        if blobs.len() > crate::limits::MAX_BUNDLE_MODS {
            return Err(format!(
                "the bundle holds {} blobs; the maximum is {}",
                blobs.len(),
                crate::limits::MAX_BUNDLE_MODS
            ));
        }
        for blob in &blobs {
            if !text::is_sha256(blob) {
                return Err(format!("bundle blob {blob:?} is not a SHA-256"));
            }
        }
        Ok(Bundle { indexes, blobs })
    }

    /// The manifest text.
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(&serde_json::json!({
            "format": BUNDLE_FORMAT,
            "indexes": self.indexes,
            "blobs": self.blobs,
        }))
        .unwrap_or_else(|_| "{}".to_string());
        text.push('\n');
        text
    }
}

/// Export the blobs of `ids` (and the index documents that describe them) into
/// `bundle_dir` (bounded by [`crate::limits::MAX_BUNDLE_MODS`]).
pub fn export_bundle(
    bundle_dir: &Path,
    cache_dir: &Path,
    indexes: &[IndexDoc],
    ids: &[String],
) -> Result<Bundle, String> {
    if ids.len() > crate::limits::MAX_BUNDLE_MODS {
        return Err(format!(
            "{} mods requested; the maximum is {}",
            ids.len(),
            crate::limits::MAX_BUNDLE_MODS
        ));
    }
    std::fs::create_dir_all(bundle_dir)
        .map_err(|e| format!("cannot create {}: {e}", bundle_dir.display()))?;
    let mut bundle = Bundle {
        indexes: indexes.iter().map(IndexDoc::to_json).collect(),
        blobs: Vec::new(),
    };
    for id in ids {
        let release = indexes
            .iter()
            .find_map(|index| index.mod_by_id(id).and_then(|entry| entry.latest()))
            .ok_or_else(|| format!("{id:?} has no release in the verified indexes"))?;
        let blob = crate::download::cache_blob(cache_dir, &release.sha256);
        if !blob.is_file() {
            continue;
        }
        let dest = bundle_dir.join(format!("{}.ofpak", release.sha256));
        std::fs::copy(&blob, &dest).map_err(|e| format!("cannot copy {}: {e}", blob.display()))?;
        bundle.blobs.push(release.sha256.clone());
    }
    sf_mod::txn::write_bytes_atomic(&bundle_dir.join(BUNDLE_NAME), bundle.to_json().as_bytes())?;
    Ok(bundle)
}

/// What an import verified.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BundleImport {
    /// The parsed index documents.
    pub indexes: Vec<IndexDoc>,
    /// The blobs now in the cache (their sha256).
    pub blobs: Vec<String>,
    /// Dropped-entry notes from the index parse.
    pub notes: Vec<String>,
}

/// Import a bundle (MODREPO-01-90): every index document is parsed under the bounds, and a
/// blob enters the cache only when its SHA-256 matches a release in them.
pub fn import_bundle(bundle_dir: &Path, cache_dir: &Path) -> Result<BundleImport, String> {
    let manifest = text::read_bounded(&bundle_dir.join(BUNDLE_NAME), BUNDLE_MAX_BYTES)?
        .ok_or_else(|| format!("{} has no {BUNDLE_NAME}", bundle_dir.display()))?;
    let bundle = Bundle::parse(&manifest)?;
    std::fs::create_dir_all(cache_dir)
        .map_err(|e| format!("cannot create {}: {e}", cache_dir.display()))?;
    let mut out = BundleImport::default();
    let mut known: BTreeSet<String> = BTreeSet::new();
    for index_text in &bundle.indexes {
        let parsed = IndexDoc::parse(index_text.as_bytes())
            .map_err(|e| format!("a bundle index is bad: {e}"))?;
        out.notes.extend(parsed.notes);
        for entry in &parsed.value.mods {
            for release in &entry.releases {
                known.insert(release.sha256.clone());
            }
        }
        out.indexes.push(parsed.value);
    }
    for sha in &bundle.blobs {
        if !known.contains(sha) {
            return Err(format!(
                "bundle blob {sha} is not in any bundled index entry"
            ));
        }
        let source = bundle_dir.join(format!("{sha}.ofpak"));
        let actual = text::sha256_file(&source)?;
        if actual != *sha {
            return Err(format!(
                "bundle blob {} hashes to {actual}; it is refused",
                source.display()
            ));
        }
        let dest = crate::download::cache_blob(cache_dir, sha);
        std::fs::copy(&source, &dest)
            .map_err(|e| format!("cannot import {}: {e}", source.display()))?;
        out.blobs.push(sha.clone());
    }
    Ok(out)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("sfmodrepo-cache-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// MODREPO-01-90: over the budget, unreferenced blobs go LRU first; referenced ones
    /// stay; old parts are removed.
    #[test]
    fn gc_respects_references_and_age() {
        let dir = scratch("gc");
        let write = |name: &str, bytes: usize, age: u64| {
            let path = dir.join(name);
            std::fs::write(&path, vec![0u8; bytes]).unwrap();
            let time = std::time::SystemTime::now() - std::time::Duration::from_secs(age);
            let file = std::fs::File::options().write(true).open(&path).unwrap();
            file.set_modified(time).unwrap();
        };
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_secs();
        let a = "a".repeat(64);
        let b = "b".repeat(64);
        let c = "c".repeat(64);
        write(&format!("{a}.ofpak"), 100, 5000);
        write(&format!("{b}.ofpak"), 100, 1000);
        write(&format!("{c}.ofpak"), 100, 10);
        write(
            &format!("{}.part", "d".repeat(64)),
            50,
            PART_MAX_AGE_SECS + 1,
        );
        write(
            &format!("{}.part.json", "d".repeat(64)),
            10,
            PART_MAX_AGE_SECS + 1,
        );
        let mut referenced = BTreeSet::new();
        referenced.insert(b.clone());
        let report = gc(&dir, 250, &referenced, now).unwrap();
        // The oldest unreferenced blob (a) goes; the referenced b stays.
        assert!(!dir.join(format!("{a}.ofpak")).exists());
        assert!(dir.join(format!("{b}.ofpak")).exists());
        assert!(dir.join(format!("{c}.ofpak")).exists());
        assert!(!dir.join(format!("{}.part", "d".repeat(64))).exists());
        assert!(report.removed.len() >= 3, "{:?}", report.removed);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// MODREPO-01-90: a bundle round-trips a cached blob and refuses a tampered one.
    #[test]
    fn bundles_export_and_import() {
        let cache = scratch("bundle-cache");
        let bundle = scratch("bundle-dir");
        let bytes = b"pretend package bytes";
        let sha = text::sha256_hex(bytes);
        std::fs::write(cache.join(format!("{sha}.ofpak")), bytes).unwrap();
        let release_text = format!(
            r#"{{ "format": "openforce.modindex.v1", "repo": "demo", "game": "sf1", "serial": 1,
                 "generated": "2026-12-19T10:00:00Z", "expires": "2030-01-01",
                 "mods": [ {{ "id": "demo", "name": "Demo", "summary": "", "description": "",
                   "authors": ["a"], "licence": "CC0-1.0", "redistributable": true, "kind": "overlay",
                   "tags": [], "author_keys": ["0123456789abcdef"],
                   "releases": [ {{ "version": "1.0.0", "size": {size}, "sha256": "{sha}",
                     "mod_hash": "0123456789abcdef",
                     "urls": ["https://example.invalid/x.ofpak"],
                     "signature": "untrusted comment: x\nAAAA\ntrusted comment: y\nBBBB",
                     "requires": {{ "openforce": "*", "package": "openforce.package.v2" }},
                     "published": "2026-12-01", "yanked": null, "hot": false }} ] }} ] }}"#,
            size = bytes.len()
        );
        let index = IndexDoc::parse(release_text.as_bytes()).unwrap().value;
        let exported = export_bundle(&bundle, &cache, &[index], &["demo".to_string()]).unwrap();
        assert_eq!(exported.blobs, vec![sha.clone()]);
        // A fresh cache imports it.
        let cache2 = scratch("bundle-cache2");
        let imported = import_bundle(&bundle, &cache2).unwrap();
        assert_eq!(imported.blobs, vec![sha.clone()]);
        assert!(cache2.join(format!("{sha}.ofpak")).is_file());
        // Tampering is refused.
        std::fs::write(bundle.join(format!("{sha}.ofpak")), b"other bytes").unwrap();
        assert!(import_bundle(&bundle, &cache2).is_err());
        let _ = std::fs::remove_dir_all(&cache);
        let _ = std::fs::remove_dir_all(&cache2);
        let _ = std::fs::remove_dir_all(&bundle);
        let _: Option<BTreeMap<String, String>> = None;
    }
}
