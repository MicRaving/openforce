// SPDX-License-Identifier: GPL-3.0-or-later
//! The on-disk layout of the repository under the mount root (MODREPO-01-75, -76, -81): where
//! every file the setup writes lives, and the atomic "generation" write that keeps a verified
//! index complete or keeps the old one. **Ours**: the original has no mod repository.
//!
//! The layout is fixed by the spec: `mods.json`, `mods/<id>.ofpak`, `mods/<name>/` and
//! `.repo/` with `state.json`, `trust.json`, `indexes/<repo>/`, `cache/`, `rollback/<id>/`,
//! `profiles/`, `journal.json`, `lock`, `pending-apply.json`, `handover.json`.
//!
//! The setup canonicalises the mount root to an absolute path before writing any `.repo`
//! file (MODREPO-01-76): a relative root would make the load list's relative paths resolve
//! twice (the L0 double-join fix). [`absolute_root`] is that one call.

use crate::limits::{INDEX_META_MAX_BYTES, MAX_JSON_DEPTH, ROOT_MAX_BYTES, ROOT_SIG_MAX_BYTES};
use crate::text;
use sf_mod::loadorder::{LoadList, LOAD_LIST_NAME};
use sf_mod::repo_state::repo_dir;
use sf_mod::txn::{write_bytes_atomic, JOURNAL_NAME, LOCK_NAME};
use sf_mod::Handover;
use std::path::{Path, PathBuf};

/// The mods folder's name under the mount root (MODREPO-01-75).
pub const MODS_DIR_NAME: &str = "mods";
/// The apply marker's name (MODREPO-01-89).
pub const PENDING_NAME: &str = sf_mod::apply::PENDING_NAME;
/// The handover file's name (MODREPO-01-143).
pub const HANDOVER_NAME: &str = sf_mod::handover::HANDOVER_NAME;
/// The verified-index folder (MODREPO-01-81).
pub const INDEXES_DIR_NAME: &str = "indexes";
/// The download cache folder (MODREPO-01-82).
pub const CACHE_DIR_NAME: &str = "cache";
/// The rollback slots' folder (MODREPO-01-83).
pub const ROLLBACK_DIR_NAME: &str = "rollback";
/// The restore points' folder (MODREPO-01-84).
pub const PROFILES_DIR_NAME: &str = "profiles";
/// The index metadata's name (MODREPO-01-81).
pub const INDEX_META_NAME: &str = "index.meta.json";
/// The restore point's name (MODREPO-01-84).
pub const PROFILE_NAME: &str = "before-handover.json";

/// The paths of one mount root.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoLayout {
    root: PathBuf,
}

impl RepoLayout {
    /// The layout of `root` (the mount root; see [`absolute_root`]).
    pub fn new(root: &Path) -> RepoLayout {
        RepoLayout {
            root: root.to_path_buf(),
        }
    }

    /// The mount root.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// The `.repo` folder.
    pub fn repo_dir(&self) -> PathBuf {
        repo_dir(&self.root)
    }

    /// `mods/`.
    pub fn mods_dir(&self) -> PathBuf {
        self.root.join(MODS_DIR_NAME)
    }

    /// `mods/<id>.ofpak`.
    pub fn package_path(&self, id: &str) -> PathBuf {
        self.mods_dir()
            .join(format!("{id}.{}", sf_mod::package::PACKAGE_EXTENSION))
    }

    /// `mods.json`.
    pub fn load_list_path(&self) -> PathBuf {
        self.root.join(LOAD_LIST_NAME)
    }

    /// `.repo/state.json`.
    pub fn state_path(&self) -> PathBuf {
        sf_mod::RepoState::path_for(&self.root)
    }

    /// `.repo/trust.json`.
    pub fn trust_path(&self) -> PathBuf {
        crate::trust::TrustStore::path_for(&self.root)
    }

    /// `.repo/cache/`.
    pub fn cache_dir(&self) -> PathBuf {
        self.repo_dir().join(CACHE_DIR_NAME)
    }

    /// `.repo/rollback/`.
    pub fn rollback_dir(&self) -> PathBuf {
        self.repo_dir().join(ROLLBACK_DIR_NAME)
    }

    /// `.repo/rollback/<id>/`.
    pub fn rollback_slot(&self, id: &str) -> PathBuf {
        self.rollback_dir().join(id)
    }

    /// `.repo/profiles/`.
    pub fn profiles_dir(&self) -> PathBuf {
        self.repo_dir().join(PROFILES_DIR_NAME)
    }

    /// `.repo/profiles/before-handover.json`.
    pub fn profile_path(&self) -> PathBuf {
        self.profiles_dir().join(PROFILE_NAME)
    }

    /// `.repo/indexes/`.
    pub fn indexes_dir(&self) -> PathBuf {
        self.repo_dir().join(INDEXES_DIR_NAME)
    }

    /// `.repo/indexes/<repo>/`.
    pub fn index_dir(&self, repo: &str) -> PathBuf {
        self.indexes_dir().join(repo)
    }

    /// `.repo/journal.json`.
    pub fn journal_path(&self) -> PathBuf {
        self.repo_dir().join(JOURNAL_NAME)
    }

    /// `.repo/lock`.
    pub fn lock_path(&self) -> PathBuf {
        self.repo_dir().join(LOCK_NAME)
    }

    /// `.repo/pending-apply.json`.
    pub fn pending_path(&self) -> PathBuf {
        self.repo_dir().join(PENDING_NAME)
    }

    /// `.repo/handover.json`.
    pub fn handover_path(&self) -> PathBuf {
        self.repo_dir().join(HANDOVER_NAME)
    }

    /// The load list, when there is one (bounded, MODREPO-01-119).
    pub fn load_list(&self) -> Result<Option<LoadList>, String> {
        LoadList::load(&self.root)
    }

    /// The handover, when there is one (bounded, MODREPO-01-144).
    pub fn handover(&self) -> Result<Option<Handover>, String> {
        match Handover::load_from(&self.handover_path()) {
            Ok(handover) => Ok(Some(handover)),
            Err(e) if e.contains("does not exist") => Ok(None),
            Err(e) => Err(e),
        }
    }
}

/// The mount root as an absolute path (MODREPO-01-76): made absolute against the current
/// directory without resolving links or touching the disk (no path is created here).
pub fn absolute_root(root: &Path) -> Result<PathBuf, String> {
    std::path::absolute(root).map_err(|e| format!("cannot make {} absolute: {e}", root.display()))
}

/// The HTTP facts stored beside a verified index (MODREPO-01-81): the ETag and
/// Last-Modified for a conditional GET, and when it was fetched.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct IndexMeta {
    pub etag: Option<String>,
    pub last_modified: Option<String>,
    /// RFC 3339, when the fetch happened.
    pub fetched: Option<String>,
}

impl IndexMeta {
    /// Parse `index.meta.json` (bounded to 4 KiB, MODREPO-01-81).
    pub fn parse(bytes: &[u8]) -> Result<IndexMeta, String> {
        if bytes.len() as u64 > INDEX_META_MAX_BYTES {
            return Err(format!(
                "index.meta.json is {} bytes; the maximum is {INDEX_META_MAX_BYTES}",
                bytes.len()
            ));
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        if !text::json_depth_ok(&value, MAX_JSON_DEPTH) {
            return Err("index.meta.json nests deeper than 32".to_string());
        }
        let object = value
            .as_object()
            .ok_or_else(|| "index.meta.json must be an object".to_string())?;
        let field = |key: &str| -> Result<Option<String>, String> {
            match object.get(key) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::String(text)) => Ok(Some(text.clone())),
                Some(other) => Err(format!("\"{key}\" must be a string, got {other}")),
            }
        };
        Ok(IndexMeta {
            etag: field("etag")?,
            last_modified: field("last_modified")?,
            fetched: field("fetched")?,
        })
    }

    /// The document text.
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(&serde_json::json!({
            "etag": self.etag,
            "last_modified": self.last_modified,
            "fetched": self.fetched,
        }))
        .unwrap_or_else(|_| "{}".to_string());
        text.push('\n');
        text
    }
}

/// A verified index generation staged in memory: every file is written only after all
/// checks passed (MODREPO-01-81).
#[derive(Clone, Debug, Default)]
pub struct StagedGeneration {
    files: Vec<(String, Vec<u8>)>,
}

impl StagedGeneration {
    /// An empty stage.
    pub fn new() -> StagedGeneration {
        StagedGeneration::default()
    }

    /// Add (or replace) one file, named relative to the repository's index folder.
    pub fn push(&mut self, name: &str, bytes: Vec<u8>) {
        if let Some(slot) = self.files.iter_mut().find(|(seen, _)| seen == name) {
            slot.1 = bytes;
        } else {
            self.files.push((name.to_string(), bytes));
        }
    }

    /// The staged file, if present.
    pub fn get(&self, name: &str) -> Option<&[u8]> {
        self.files
            .iter()
            .find(|(seen, _)| seen == name)
            .map(|(_, bytes)| bytes.as_slice())
    }

    /// How many files are staged.
    pub fn len(&self) -> usize {
        self.files.len()
    }

    /// Whether nothing is staged.
    pub fn is_empty(&self) -> bool {
        self.files.is_empty()
    }

    /// Write every staged file under `indexes/<repo>/` atomically (temp, fsync, rename).
    /// A path that is not a plain relative name is refused before anything is written.
    pub fn commit(self, layout: &RepoLayout, repo: &str) -> Result<(), String> {
        if !text::is_id(repo) {
            return Err(format!("{repo:?} is not a plain repository id"));
        }
        let base = layout.index_dir(repo);
        for (name, _bytes) in &self.files {
            if !plain_relative(name) {
                return Err(format!("{name:?} is not a plain relative file name"));
            }
        }
        for (name, bytes) in self.files {
            let path = base.join(&name);
            if let Some(parent) = path.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
            }
            write_bytes_atomic(&path, &bytes)?;
        }
        Ok(())
    }
}

/// Whether `name` is a plain `/`-separated relative path with no empty, `.` or `..` part
/// (the same rule the package reader uses, applied to the staged generation).
pub fn plain_relative(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('/')
        && !name.contains(['\\', ':'])
        && !name.chars().any(char::is_control)
        && name
            .split('/')
            .all(|part| !part.is_empty() && part != "." && part != "..")
}

/// Read the pinned root of a repository (the exact bytes the player added, MODREPO-01-99):
/// `indexes/<repo>/root.json`.
pub fn load_pinned_root(
    layout: &RepoLayout,
    repo: &str,
) -> Result<Option<crate::root::RootDoc>, String> {
    let path = layout.index_dir(repo).join(crate::root::ROOT_NAME);
    match text::read_bounded(&path, ROOT_MAX_BYTES)? {
        None => Ok(None),
        Some(bytes) => crate::root::RootDoc::parse(&bytes)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display())),
    }
}

/// The latest root of the stored chain: the pinned root, then `root/<n+1>.json` for as long
/// as the chain has it (MODREPO-01-10).
pub fn load_latest_root(
    layout: &RepoLayout,
    repo: &str,
) -> Result<Option<crate::root::RootDoc>, String> {
    let Some(mut latest) = load_pinned_root(layout, repo)? else {
        return Ok(None);
    };
    loop {
        let next_version = latest.version.saturating_add(1);
        let path = layout
            .index_dir(repo)
            .join("root")
            .join(format!("{next_version}.json"));
        let Some(bytes) = text::read_bounded(&path, ROOT_MAX_BYTES)? else {
            return Ok(Some(latest));
        };
        let next =
            crate::root::RootDoc::parse(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        latest = next;
    }
}

/// Read a stored root signature file (bounded, MODREPO-01-69).
pub fn read_root_signatures(path: &Path) -> Result<Option<crate::minisig::SignatureSet>, String> {
    match text::read_bounded(path, ROOT_SIG_MAX_BYTES)? {
        None => Ok(None),
        Some(bytes) => crate::minisig::SignatureSet::from_bytes(&bytes)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display())),
    }
}

/// Read the stored `index.json` bytes (bounded, MODREPO-01-39).
pub fn read_stored_index(layout: &RepoLayout, repo: &str) -> Result<Option<Vec<u8>>, String> {
    text::read_bounded(
        &layout.index_dir(repo).join(crate::index::INDEX_NAME),
        crate::limits::INDEX_MAX_RAW,
    )
}

/// Read and parse the stored index of a repository: `Ok(None)` when it was never
/// refreshed, `Err` for a bad stored document.
pub fn load_index(
    layout: &RepoLayout,
    repo: &str,
) -> Result<Option<(crate::index::IndexDoc, Vec<String>)>, String> {
    match read_stored_index(layout, repo)? {
        None => Ok(None),
        Some(bytes) => crate::index::IndexDoc::parse(&bytes)
            .map(|parsed| Some((parsed.value, parsed.notes)))
            .map_err(|e| {
                format!(
                    "{}: {e}",
                    layout
                        .index_dir(repo)
                        .join(crate::index::INDEX_NAME)
                        .display()
                )
            }),
    }
}

/// Read and parse the stored `revoked.json` of a repository (bounded, MODREPO-01-34).
pub fn load_revoked(
    layout: &RepoLayout,
    repo: &str,
) -> Result<Option<crate::index::RevokedDoc>, String> {
    let path = layout.index_dir(repo).join(crate::index::REVOKED_NAME);
    match text::read_bounded(&path, crate::limits::REVOKED_MAX_BYTES)? {
        None => Ok(None),
        Some(bytes) => crate::index::RevokedDoc::parse(&bytes)
            .map(|parsed| Some(parsed.value))
            .map_err(|e| format!("{}: {e}", path.display())),
    }
}

/// Every verified index the trust store has, with its repository id, in trust order.
/// A repository never refreshed is skipped; a stored document that no longer parses is an
/// error (it must be refreshed again).
pub fn stored_indexes(
    layout: &RepoLayout,
    trust: &crate::trust::TrustStore,
) -> Result<Vec<(String, crate::index::IndexDoc)>, String> {
    let mut out = Vec::new();
    for repo in &trust.repositories {
        if let Some((index, _notes)) = load_index(layout, &repo.id)? {
            out.push((repo.id.clone(), index));
        }
    }
    Ok(out)
}

/// Read the stored index metadata.
pub fn load_meta(layout: &RepoLayout, repo: &str) -> Result<IndexMeta, String> {
    let path = layout.index_dir(repo).join(INDEX_META_NAME);
    match text::read_bounded(&path, INDEX_META_MAX_BYTES)? {
        None => Ok(IndexMeta::default()),
        Some(bytes) => IndexMeta::parse(&bytes).map_err(|e| format!("{}: {e}", path.display())),
    }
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

    /// MODREPO-01-76: a relative root becomes absolute without touching the disk; an
    /// absolute one is kept.
    #[test]
    fn absolute_root_resolves_relative_paths() {
        let dir = std::env::temp_dir();
        let absolute = absolute_root(&dir).unwrap();
        assert!(absolute.is_absolute());
        let joined = absolute_root(Path::new("some/relative")).unwrap();
        assert!(joined.is_absolute());
        assert!(joined.ends_with("some/relative"));
    }

    /// MODREPO-01-81: a staged generation commits every file atomically under
    /// `indexes/<repo>/`, and a traversal name is refused.
    #[test]
    fn staged_generations_commit_safely() {
        let root = std::env::temp_dir().join(format!("sfmodrepo-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = RepoLayout::new(&root);
        let mut stage = StagedGeneration::new();
        stage.push("index.json", b"{}".to_vec());
        stage.push("root/1.json", b"{}".to_vec());
        stage.commit(&layout, "demo").unwrap();
        assert!(layout.index_dir("demo").join("index.json").is_file());
        assert!(layout
            .index_dir("demo")
            .join("root")
            .join("1.json")
            .is_file());
        let mut bad = StagedGeneration::new();
        bad.push("../escape.json", b"x".to_vec());
        assert!(bad.commit(&layout, "demo").is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// MODREPO-01-81: the metadata is bounded and round-trips.
    #[test]
    fn index_meta_round_trips() {
        let meta = IndexMeta {
            etag: Some("\"abc\"".to_string()),
            last_modified: Some("Wed, 21 Oct 2015 07:28:00 GMT".to_string()),
            fetched: Some("2026-12-19T10:00:00Z".to_string()),
        };
        assert_eq!(IndexMeta::parse(meta.to_json().as_bytes()).unwrap(), meta);
        assert!(IndexMeta::parse(&vec![b'x'; INDEX_META_MAX_BYTES as usize + 1]).is_err());
    }
}
