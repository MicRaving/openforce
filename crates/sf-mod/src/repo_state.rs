// SPDX-License-Identifier: GPL-3.0-or-later
//! `.repo/state.json` — what the repository installed, per mod id (MODREPO-01-75, -78, -79).
//! **Ours** (`docs/spec/MOD-REPO.md` section 4): the original game has no repository state.
//!
//! Format `openforce.repostate.v1`: `{ "format", "serial", "mods": [ { "id", "version",
//! "sha256", "mod_hash", "repo"?, "author_key"?, "pinned", "origin", "previous", "hot" } ] }`.
//! `serial` starts at 0 and is incremented by 1 on every committed transaction that changes
//! the file (MODREPO-01-78); the transaction executor ([`crate::txn`]) enforces that step.
//! A mod installed by hand or by the setup's import has **no row** here and is shown
//! "installed locally" (MODREPO-01-79); a row is written when such a mod is adopted.
//!
//! # Bounds and bad entries
//!
//! The file is at most [`STATE_MAX_BYTES`] (4 MiB, MODREPO-01-78), checked before a byte is
//! read or parsed. A bad **document** (wrong format, a document-level field of the wrong type,
//! more than [`MAX_STATE_MODS`] rows, nesting past 32) is refused whole
//! (MODREPO-01-03, -04). A bad **entry** (one mod row) is dropped with a note naming its
//! index and the rest of the document stays (MODREPO-01-04); [`RepoState::parse`] discards
//! those notes, [`RepoState::parse_with_notes`] returns them. Unknown fields of a known
//! major are ignored (MODREPO-01-03).
//!
//! Writes are atomic (temp file, fsync, rename) through [`crate::txn::write_bytes_atomic`],
//! and a write that would not parse back without dropping an entry is refused before
//! anything reaches the disk.

use crate::manifest::{is_plain_id, ModVersion};
use crate::txn::write_bytes_atomic;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// The repository folder's name under the mount root (MODREPO-01-75).
pub const REPO_DIR_NAME: &str = ".repo";
/// The state file's name inside `.repo/`.
pub const STATE_NAME: &str = "state.json";
/// The state document's format string (`openforce.<name>.v1`, MODREPO-01-03).
pub const STATE_FORMAT: &str = "openforce.repostate.v1";
/// The largest `state.json` (4 MiB, MODREPO-01-78).
pub const STATE_MAX_BYTES: u64 = 4 * 1024 * 1024;
/// The most mod rows one state file may list; checked before any row is built.
pub const MAX_STATE_MODS: usize = 4096;
/// The JSON nesting depth every `.repo` document here accepts (MODREPO-01-44's bound,
/// applied to the file formats of section 4 as well, MODREPO-01-159).
pub const MAX_JSON_DEPTH: usize = 32;

/// The `.repo` directory under a mount root.
pub fn repo_dir(root: &Path) -> PathBuf {
    root.join(REPO_DIR_NAME)
}

/// A repository a mod came from, by its identity (MODREPO-01-99): the plain id, the SHA-256
/// fingerprint (64 lower-case hex, MODREPO-01-36) of the exact pinned `root.json` bytes, and
/// the repository's static URL. The same record a handover carries
/// ([`crate::handover::HandoverMod::repo`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoRef {
    pub id: String,
    pub root_fingerprint: String,
    pub url: String,
}

impl RepoRef {
    /// Whether this record obeys MODREPO-01-35, -36 and -48/-49 (`https://`, no user info,
    /// no fragment, at most 2048 bytes).
    pub fn validate(&self) -> Result<(), String> {
        if !is_plain_id(&self.id) {
            return Err(format!("repo id {:?} is not a plain id", self.id));
        }
        if !is_lower_hex(&self.root_fingerprint, 64) {
            return Err("root_fingerprint is not 64 lower-case hex digits".to_string());
        }
        if !https_url_ok(&self.url) {
            return Err(format!("repo url {:?} is not an https URL", self.url));
        }
        Ok(())
    }
}

/// Where a state row came from (the closed list of MODREPO-01-07).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum StateOrigin {
    /// Installed from a verified repository.
    Repo,
    /// Installed from a file the player chose.
    File,
    /// Imported by the setup (its own conversion pipeline).
    #[default]
    SetupImport,
}

impl StateOrigin {
    /// The document's word for the origin.
    pub fn as_str(self) -> &'static str {
        match self {
            StateOrigin::Repo => "repo",
            StateOrigin::File => "file",
            StateOrigin::SetupImport => "setup-import",
        }
    }

    /// Read the document's word; `None` outside the closed list.
    pub fn parse(text: &str) -> Option<StateOrigin> {
        match text {
            "repo" => Some(StateOrigin::Repo),
            "file" => Some(StateOrigin::File),
            "setup-import" => Some(StateOrigin::SetupImport),
            _ => None,
        }
    }
}

/// The previous version a rollback can restore (MODREPO-01-83, -90): its version text parsed
/// as a [`ModVersion`] and the SHA-256 of its package.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PreviousMod {
    pub version: ModVersion,
    pub sha256: String,
}

/// One mod row of `state.json` (MODREPO-01-78).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RepoMod {
    /// The plain mod id (`swap` never creates a dot-starting one, MODREPO-01-77).
    pub id: String,
    /// The installed version.
    pub version: ModVersion,
    /// The package's outer SHA-256 (64 lower-case hex, MODREPO-01-63).
    pub sha256: String,
    /// The package's `stream` hash (16 lower-case hex, MODREPO-01-64).
    pub mod_hash: String,
    /// The repository it came from, when it came from one.
    pub repo: Option<RepoRef>,
    /// The pinned author key id (16 lower-case hex) that signed the installed release.
    pub author_key: Option<String>,
    /// `pinned: true` suppresses update offers for this id (MODREPO-01-90).
    pub pinned: bool,
    /// Where the row came from.
    pub origin: StateOrigin,
    /// The previous version kept for rollback (depth 1), when there is one.
    pub previous: Option<PreviousMod>,
    /// The **local** hot classification when the mod was installed (MODREPO-01-78); the
    /// index's hint is never stored as this (MODREPO-01-132).
    pub hot: bool,
}

impl RepoMod {
    fn parse(value: &serde_json::Value, index: usize) -> Result<RepoMod, String> {
        let bad = |why: &str| format!("mods[{index}]: {why}");
        let object = value
            .as_object()
            .ok_or_else(|| bad(&format!("must be an object, got {value}")))?;
        let text = |key: &str| -> Result<Option<String>, String> {
            match object.get(key) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::String(s)) => Ok(Some(s.clone())),
                Some(other) => Err(bad(&format!("\"{key}\" must be a string, got {other}"))),
            }
        };
        let flag = |key: &str| -> Result<bool, String> {
            match object.get(key) {
                None | Some(serde_json::Value::Null) => Ok(false),
                Some(serde_json::Value::Bool(b)) => Ok(*b),
                Some(other) => Err(bad(&format!("\"{key}\" must be a boolean, got {other}"))),
            }
        };
        let id = text("id")?.ok_or_else(|| bad("has no \"id\""))?;
        if !is_plain_id(&id) || id.starts_with('.') {
            return Err(bad(&format!("\"id\" {id:?} is not a plain id")));
        }
        let version_text = text("version")?.ok_or_else(|| bad("has no \"version\""))?;
        let version = parse_version(&version_text)
            .ok_or_else(|| bad(&format!("\"version\" {version_text:?} does not parse")))?;
        let sha256 = text("sha256")?.ok_or_else(|| bad("has no \"sha256\""))?;
        if !is_sha256_hex(&sha256) {
            return Err(bad("\"sha256\" is not 64 lower-case hex digits"));
        }
        let mod_hash = text("mod_hash")?.ok_or_else(|| bad("has no \"mod_hash\""))?;
        if !is_lower_hex(&mod_hash, 16) {
            return Err(bad("\"mod_hash\" is not 16 lower-case hex digits"));
        }
        let repo = match object.get("repo") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::Object(repo)) => {
                Some(parse_repo_ref(repo).map_err(|e| bad(&e))?)
            }
            Some(other) => return Err(bad(&format!("\"repo\" must be an object, got {other}"))),
        };
        let author_key = match text("author_key")? {
            None => None,
            Some(key) => {
                if !is_lower_hex(&key, 16) {
                    return Err(bad("\"author_key\" is not a 16-hex keyid"));
                }
                Some(key)
            }
        };
        let origin_text = text("origin")?.ok_or_else(|| bad("has no \"origin\""))?;
        let origin = StateOrigin::parse(&origin_text).ok_or_else(|| {
            bad(&format!(
                "\"origin\" {origin_text:?} is outside repo|file|setup-import"
            ))
        })?;
        let previous = match object.get("previous") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::Object(prev)) => {
                let version_text = match prev.get("version").and_then(serde_json::Value::as_str) {
                    Some(v) => v.to_string(),
                    None => return Err(bad("\"previous\" has no \"version\" string")),
                };
                let version = parse_version(&version_text)
                    .ok_or_else(|| bad("\"previous\" \"version\" does not parse"))?;
                let sha = match prev.get("sha256").and_then(serde_json::Value::as_str) {
                    Some(s) => s.to_string(),
                    None => return Err(bad("\"previous\" has no \"sha256\" string")),
                };
                if !is_sha256_hex(&sha) {
                    return Err(bad(
                        "\"previous\" \"sha256\" is not 64 lower-case hex digits",
                    ));
                }
                Some(PreviousMod {
                    version,
                    sha256: sha,
                })
            }
            Some(other) => {
                return Err(bad(&format!(
                    "\"previous\" must be an object or null, got {other}"
                )))
            }
        };
        Ok(RepoMod {
            id,
            version,
            sha256,
            mod_hash,
            repo,
            author_key,
            pinned: flag("pinned")?,
            origin,
            previous,
            hot: flag("hot")?,
        })
    }
}

fn parse_repo_ref(object: &serde_json::Map<String, serde_json::Value>) -> Result<RepoRef, String> {
    let field = |key: &str| -> Result<String, String> {
        object
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| format!("\"repo\" has no \"{key}\" string"))
    };
    let repo = RepoRef {
        id: field("id")?,
        root_fingerprint: field("root_fingerprint")?,
        url: field("url")?,
    };
    repo.validate().map_err(|e| format!("\"repo\": {e}"))?;
    Ok(repo)
}

/// The repository state: a serial and one row per installed-by-a-program mod.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RepoState {
    /// Bumped by 1 on every committed transaction that changes the file (MODREPO-01-78).
    pub serial: u64,
    /// The installed rows, in the order they were installed.
    pub mods: Vec<RepoMod>,
}

impl RepoState {
    /// `state.json`'s path under a mount root.
    pub fn path_for(root: &Path) -> PathBuf {
        repo_dir(root).join(STATE_NAME)
    }

    /// Read `.repo/state.json` under `root`: `Ok(default)` (serial 0, no rows) when there is
    /// no file, `Err` for a bad document (MODREPO-01-78). Bad rows are dropped
    /// (MODREPO-01-04); use [`RepoState::load_with_notes`] to hear about them.
    pub fn load(root: &Path) -> Result<RepoState, String> {
        Ok(Self::load_with_notes(root)?.0)
    }

    /// [`RepoState::load`] with the dropped-entry notes.
    pub fn load_with_notes(root: &Path) -> Result<(RepoState, Vec<String>), String> {
        let path = Self::path_for(root);
        match read_bounded(&path, STATE_MAX_BYTES)? {
            None => Ok((RepoState::default(), Vec::new())),
            Some(bytes) => {
                Self::parse_with_notes(&bytes).map_err(|e| format!("{}: {e}", path.display()))
            }
        }
    }

    /// Parse a state image. Bad rows are dropped (MODREPO-01-04) and their notes discarded.
    pub fn parse(bytes: &[u8]) -> Result<RepoState, String> {
        Ok(Self::parse_with_notes(bytes)?.0)
    }

    /// Parse a state image with the dropped-entry notes (each names the row's index).
    pub fn parse_with_notes(bytes: &[u8]) -> Result<(RepoState, Vec<String>), String> {
        if bytes.len() as u64 > STATE_MAX_BYTES {
            return Err(format!(
                "the state is {} bytes; the maximum is {STATE_MAX_BYTES} (MODREPO-01-78)",
                bytes.len()
            ));
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        if !json_depth_ok(&value, MAX_JSON_DEPTH) {
            return Err("the state nests deeper than 32 (MODREPO-01-44)".to_string());
        }
        let object = value
            .as_object()
            .ok_or_else(|| "the state must be a single JSON object".to_string())?;
        let format = object
            .get("format")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "the state has no \"format\" string".to_string())?;
        if format != STATE_FORMAT {
            return Err(format!(
                "the state format is {format:?}; this build reads {STATE_FORMAT:?} \
                 (MODREPO-01-03)"
            ));
        }
        let serial = object
            .get("serial")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| "the state \"serial\" is not a whole number".to_string())?;
        let rows = object
            .get("mods")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| "the state has no \"mods\" array".to_string())?;
        if rows.len() > MAX_STATE_MODS {
            return Err(format!(
                "the state lists {} mods; the maximum is {MAX_STATE_MODS} (MODREPO-01-04)",
                rows.len()
            ));
        }
        let mut mods: Vec<RepoMod> = Vec::new();
        let mut seen: BTreeSet<String> = BTreeSet::new();
        let mut notes: Vec<String> = Vec::new();
        for (index, row) in rows.iter().enumerate() {
            match RepoMod::parse(row, index) {
                Ok(m) if seen.insert(m.id.clone()) => mods.push(m),
                Ok(m) => notes.push(format!(
                    "mods[{index}]: \"{}\" is listed twice; the first row stays",
                    m.id
                )),
                Err(e) => notes.push(format!("{e}; the row is dropped")),
            }
        }
        Ok((RepoState { serial, mods }, notes))
    }

    /// The state as `state.json` text. [`RepoState::parse`] reads it back unchanged.
    pub fn to_json(&self) -> String {
        let mods: Vec<serde_json::Value> = self
            .mods
            .iter()
            .map(|m| {
                serde_json::json!({
                    "id": m.id,
                    "version": m.version.to_string(),
                    "sha256": m.sha256,
                    "mod_hash": m.mod_hash,
                    "repo": m.repo.as_ref().map(|r| serde_json::json!({
                        "id": r.id,
                        "root_fingerprint": r.root_fingerprint,
                        "url": r.url,
                    })),
                    "author_key": m.author_key,
                    "pinned": m.pinned,
                    "origin": m.origin.as_str(),
                    "previous": m.previous.as_ref().map(|p| serde_json::json!({
                        "version": p.version.to_string(),
                        "sha256": p.sha256,
                    })),
                    "hot": m.hot,
                })
            })
            .collect();
        let mut text = serde_json::to_string_pretty(&serde_json::json!({
            "format": STATE_FORMAT,
            "serial": self.serial,
            "mods": mods,
        }))
        .unwrap_or_else(|_| "{}".to_string());
        text.push('\n');
        text
    }

    /// Write the state to `.repo/state.json` under `root`, atomically (temp file, fsync,
    /// rename; MODREPO-01-78). A state whose rows would not parse back whole (a duplicate
    /// id, a bad hash spelling) is refused before anything is written.
    pub fn save(&self, root: &Path) -> Result<(), String> {
        let text = self.to_json();
        if text.len() as u64 > STATE_MAX_BYTES {
            return Err(format!(
                "the state would be {} bytes; the maximum is {STATE_MAX_BYTES}",
                text.len()
            ));
        }
        let (_, notes) = Self::parse_with_notes(text.as_bytes())?;
        if let Some(note) = notes.first() {
            return Err(format!("refusing to write an unreadable state: {note}"));
        }
        write_bytes_atomic(&Self::path_for(root), text.as_bytes())
    }

    /// The row of `id`, if the state holds one.
    pub fn get(&self, id: &str) -> Option<&RepoMod> {
        self.mods.iter().find(|m| m.id == id)
    }

    /// Install or replace the row of `row.id` (in place when it exists, else appended).
    pub fn upsert(&mut self, row: RepoMod) {
        if let Some(slot) = self.mods.iter_mut().find(|m| m.id == row.id) {
            *slot = row;
        } else {
            self.mods.push(row);
        }
    }

    /// Drop the row of `id`; whether one was there.
    pub fn remove(&mut self, id: &str) -> bool {
        let before = self.mods.len();
        self.mods.retain(|m| m.id != id);
        self.mods.len() != before
    }
}

/// Whether `text` is exactly `len` lower-case hex digits (MODREPO-01-36, -63, -64).
pub(crate) fn is_lower_hex(text: &str, len: usize) -> bool {
    text.len() == len
        && text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Whether `text` is a SHA-256 spelling: 64 lower-case hex digits (MODREPO-01-63).
pub(crate) fn is_sha256_hex(text: &str) -> bool {
    is_lower_hex(text, 64)
}

/// A version text within its bound (at most 32 bytes, MODREPO-01-35) that parses.
pub(crate) fn parse_version(text: &str) -> Option<ModVersion> {
    if text.is_empty() || text.len() > 32 {
        return None;
    }
    ModVersion::parse(text)
}

/// Whether a display string carries no control character (U+0000..U+001F and U+007F,
/// MODREPO-01-05, -72); `allow_breaks` (description and changelog only) also permits
/// `\n` and `\t`.
pub(crate) fn display_text_ok(text: &str, allow_breaks: bool) -> bool {
    text.chars()
        .all(|c| !(c <= '\u{1f}' || c == '\u{7f}') || (allow_breaks && (c == '\n' || c == '\t')))
}

/// Whether `url` is an absolute `https://` URL with a non-empty host, no user info and no
/// fragment (MODREPO-01-48, -49), at most 2048 bytes with no space or control character.
pub(crate) fn https_url_ok(url: &str) -> bool {
    if url.is_empty() || url.len() > 2048 || url.contains('#') {
        return false;
    }
    if url.chars().any(|c| c <= ' ' || c == '\u{7f}' || c == '\\') {
        return false;
    }
    let Some(rest) = url.strip_prefix("https://") else {
        return false;
    };
    let authority = rest.split(['/', '?']).next().unwrap_or_default();
    if authority.is_empty() || authority.contains('@') {
        return false;
    }
    let host = authority.split(':').next().unwrap_or_default();
    !host.is_empty()
}

/// Read a whole file of at most `max` bytes: `Ok(None)` when it is missing, `Err` when it
/// is larger (checked from the metadata, before the read) or unreadable.
pub(crate) fn read_bounded(path: &Path, max: u64) -> Result<Option<Vec<u8>>, String> {
    let meta = match std::fs::metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
    };
    if !meta.is_file() {
        return Err(format!("{} is not a file", path.display()));
    }
    if meta.len() > max {
        return Err(format!(
            "{} is {} bytes; the maximum is {max}",
            path.display(),
            meta.len()
        ));
    }
    std::fs::read(path)
        .map(Some)
        .map_err(|e| format!("cannot read {}: {e}", path.display()))
}

/// Whether the JSON value nests arrays/objects at most `max` deep (iterative, so a hostile
/// document cannot grow the call stack; MODREPO-01-44).
pub(crate) fn json_depth_ok(value: &serde_json::Value, max: usize) -> bool {
    let mut stack: Vec<(&serde_json::Value, usize)> = vec![(value, 1)];
    while let Some((node, depth)) = stack.pop() {
        if depth > max {
            return false;
        }
        match node {
            serde_json::Value::Array(items) => {
                for item in items {
                    stack.push((item, depth.saturating_add(1)));
                }
            }
            serde_json::Value::Object(map) => {
                for item in map.values() {
                    stack.push((item, depth.saturating_add(1)));
                }
            }
            _ => {}
        }
    }
    true
}

/// The current unix time in seconds (0 before the epoch, which no real clock reports).
pub(crate) fn unix_now() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(0)
}

/// Lower-case hex for `bytes` (the journal backups' spelling; see [`crate::txn`]).
pub(crate) fn hex_encode(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len().saturating_mul(2));
    for byte in bytes {
        out.push_str(&format!("{byte:02x}"));
    }
    out
}

/// The bytes `hex` spells, when it is even-length lower-case hex.
pub(crate) fn hex_decode(hex: &str) -> Result<Vec<u8>, String> {
    if !hex.len().is_multiple_of(2)
        || !hex
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(format!("{hex:?} is not lower-case hex"));
    }
    let raw = hex.as_bytes();
    let mut out = Vec::with_capacity(raw.len() / 2);
    for pair in raw.chunks(2) {
        let hi = (pair.first().copied().unwrap_or(b'0') as char)
            .to_digit(16)
            .ok_or_else(|| "bad hex".to_string())?;
        let lo = (pair.get(1).copied().unwrap_or(b'0') as char)
            .to_digit(16)
            .ok_or_else(|| "bad hex".to_string())?;
        out.push(((hi << 4) | lo) as u8);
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

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sfmod-state-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn good_row() -> String {
        format!(
            r#"{{ "id": "demo", "version": "1.2.0", "sha256": "{SHA}", "mod_hash": "0123456789abcdef",
                 "origin": "repo", "pinned": true, "hot": false,
                 "previous": {{ "version": "1.1.0", "sha256": "{SHA}" }} }}"#
        )
    }

    /// MODREPO-01-78: a full row round-trips, and the defaults (no repo, no author key) are
    /// written as nulls the reader takes back as `None`.
    #[test]
    fn state_round_trips_a_full_row() {
        let text = format!(
            r#"{{ "format": "{STATE_FORMAT}", "serial": 7, "mods": [{row}],
                 "future_unknown": {{}} }}"#,
            row = good_row()
        );
        let (state, notes) = RepoState::parse_with_notes(text.as_bytes()).unwrap();
        assert!(notes.is_empty(), "{notes:?}");
        assert_eq!(state.serial, 7);
        let row = &state.mods[0];
        assert_eq!(row.id, "demo");
        assert_eq!(row.version.to_string(), "1.2.0");
        assert_eq!(row.origin, StateOrigin::Repo);
        assert!(row.pinned);
        assert_eq!(
            row.previous.as_ref().map(|p| p.version.to_string()),
            Some("1.1.0".to_string())
        );
        assert_eq!(row.repo, None);
        let back = RepoState::parse(state.to_json().as_bytes()).unwrap();
        assert_eq!(back, state);
    }

    /// MODREPO-01-04: a bad row is dropped with a note naming its index; a bad document
    /// (wrong format, wrong serial type) is refused whole.
    #[test]
    fn a_bad_row_is_dropped_but_a_bad_document_is_refused() {
        let bad = r#"{ "id": "broken", "version": "1.x", "sha256": "zz", "mod_hash": "00",
                        "origin": "repo" }"#;
        let text = format!(
            r#"{{ "format": "{STATE_FORMAT}", "serial": 1, "mods": [{}, {}] }}"#,
            good_row(),
            bad
        );
        let (state, notes) = RepoState::parse_with_notes(text.as_bytes()).unwrap();
        assert_eq!(state.mods.len(), 1, "the good row stays");
        assert_eq!(notes.len(), 1);
        assert!(notes[0].contains("mods[1]"), "{}", notes[0]);

        for doc in [
            r#"{ "format": "openforce.repostate.v2", "serial": 1, "mods": [] }"#.to_string(),
            format!(r#"{{ "format": "{STATE_FORMAT}", "serial": "7", "mods": [] }}"#),
            format!(r#"{{ "format": "{STATE_FORMAT}", "serial": 1 }}"#),
            "[]".to_string(),
            "not json".to_string(),
        ] {
            assert!(RepoState::parse(doc.as_bytes()).is_err(), "{doc}");
        }
    }

    /// MODREPO-01-78: an absent file is the default state; a saved state loads back from
    /// `.repo/state.json` and no temp file is left behind.
    #[test]
    fn an_absent_state_is_the_default_and_a_saved_one_loads_back() {
        let root = scratch("roundtrip");
        assert_eq!(RepoState::load(&root).unwrap(), RepoState::default());
        let mut state = RepoState {
            serial: 1,
            mods: Vec::new(),
        };
        state.upsert(RepoMod {
            id: "demo".to_string(),
            version: ModVersion::parse("1.0").unwrap(),
            sha256: SHA.to_string(),
            mod_hash: "0123456789abcdef".to_string(),
            repo: Some(RepoRef {
                id: "openforce-community".to_string(),
                root_fingerprint: SHA.to_string(),
                url: "https://example.invalid/index/".to_string(),
            }),
            author_key: Some("0123456789abcdef".to_string()),
            pinned: false,
            origin: StateOrigin::Repo,
            previous: None,
            hot: true,
        });
        state.save(&root).unwrap();
        assert_eq!(RepoState::load(&root).unwrap(), state);
        let names: Vec<String> = std::fs::read_dir(repo_dir(&root))
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        assert_eq!(
            names,
            vec!["state.json".to_string()],
            "no temp file left: {names:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
