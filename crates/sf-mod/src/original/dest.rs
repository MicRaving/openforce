// SPDX-License-Identifier: GPL-3.0-or-later
//! Where an export may be written, and the one writer.
//!
//! An export can hold the original game's data (the `GameData.cff` part), so the folder is the
//! author's own choice and is checked first:
//!
//! * not inside the mod folder (it would be packed into the mod), and not a folder that holds it;
//! * not inside the game install and not a folder that holds it (nothing of the player's game is
//!   ever overwritten; the author copies the files there);
//! * not inside an OpenForce source checkout, except under its `target` folder;
//! * empty, or a folder an earlier export made (it has the marker file [`MARKER`]).
//!
//! The marker records which files each mod's export wrote, with their hashes. A later export of
//! the same mod replaces its own files. A path that another mod's export wrote with other bytes,
//! or that holds a file no export wrote (or one changed since), is a **collision** (row P3): the
//! export is refused and nothing is written.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};

use serde_json::{json, Value};

/// The marker file at the root of an export folder.
pub const MARKER: &str = "openforce-export.json";
const MARKER_SCHEMA: &str = "openforce.originalexport.v1";
const MARKER_MAX_BYTES: u64 = 16 * 1024 * 1024;

/// A path with `.` and `..` folded and the longest existing prefix canonicalised, lower-cased
/// for a case-insensitive comparison.
fn comparable(path: &Path) -> Result<Vec<String>, String> {
    let absolute =
        std::path::absolute(path).map_err(|e| format!("cannot resolve {}: {e}", path.display()))?;
    let mut folded = PathBuf::new();
    for part in absolute.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir => {
                folded.pop();
            }
            other => folded.push(other.as_os_str()),
        }
    }
    let mut rest = Vec::new();
    let mut head = folded.as_path();
    let resolved = loop {
        if let Ok(real) = head.canonicalize() {
            break real;
        }
        match (head.parent(), head.file_name()) {
            (Some(parent), Some(name)) => {
                rest.push(name.to_os_string());
                head = parent;
            }
            _ => break head.to_path_buf(),
        }
    };
    let mut full = resolved;
    for name in rest.iter().rev() {
        full.push(name);
    }
    Ok(full
        .components()
        .map(|c| {
            c.as_os_str()
                .to_string_lossy()
                .trim_start_matches(r"\\?\")
                .to_lowercase()
        })
        .collect())
}

fn within(inner: &[String], outer: &[String]) -> bool {
    inner.len() >= outer.len() && inner.iter().zip(outer).all(|(a, b)| a == b)
}

/// Whether `out` may take an export of the mod in `mod_dir`. `install` is the game folder the
/// editor reads, when it knows one.
pub fn check(out: &Path, mod_dir: &Path, install: Option<&Path>) -> Result<(), String> {
    if out.as_os_str().is_empty() {
        return Err("choose an export folder".to_string());
    }
    if out.is_file() {
        return Err(format!("{} is a file", out.display()));
    }
    let target = comparable(out)?;
    let mod_parts = comparable(mod_dir)?;
    if within(&target, &mod_parts) || within(&mod_parts, &target) {
        return Err(
            "the export folder must not be inside the mod folder (or hold it): the export would \
             be packed into the mod"
                .to_string(),
        );
    }
    if let Some(install) = install {
        let game = comparable(install)?;
        if within(&target, &game) || within(&game, &target) {
            return Err(
                "the export folder must not be the game folder, inside it or hold it: the export \
                 never overwrites the game; copy the files there yourself"
                    .to_string(),
            );
        }
    }
    let absolute = std::path::absolute(out).unwrap_or_else(|_| out.to_path_buf());
    // The nearest checkout decides (a git worktree sits inside its main checkout).
    let checkout = absolute
        .ancestors()
        .find(|a| a.join("Cargo.toml").is_file() && a.join("crates").is_dir());
    if let Some(checkout) = checkout {
        let below = absolute.strip_prefix(checkout).unwrap_or(Path::new(""));
        let first = below.components().next().map(|c| c.as_os_str().to_owned());
        if first.is_none_or(|f| f != "target") {
            return Err(
                "the export folder is inside a source checkout; game data must never be \
                 committed, so choose a folder outside it"
                    .to_string(),
            );
        }
    }
    if out.is_dir() && !out.join(MARKER).is_file() {
        let mut entries =
            std::fs::read_dir(out).map_err(|e| format!("cannot list {}: {e}", out.display()))?;
        if entries.next().is_some() {
            return Err(format!(
                "{} is not empty and was not made by an export; choose an empty folder",
                out.display()
            ));
        }
    }
    Ok(())
}

/// One mod's files in the marker: lower-case path to (path as written, FNV-1a 64 hex).
type Files = BTreeMap<String, (String, String)>;

/// The marker's content.
#[derive(Clone, Debug, Default)]
pub struct Marker {
    mods: BTreeMap<String, Files>,
}

fn hash(bytes: &[u8]) -> String {
    format!("{:016x}", sf_core::hash::fnv1a64(bytes))
}

impl Marker {
    pub fn load(out: &Path) -> Result<Marker, String> {
        let path = out.join(MARKER);
        if !path.is_file() {
            return Ok(Marker::default());
        }
        let size = std::fs::metadata(&path).map_err(|e| e.to_string())?.len();
        if size > MARKER_MAX_BYTES {
            return Err(format!("{} is too large", path.display()));
        }
        let bytes = std::fs::read(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        let value: Value =
            serde_json::from_slice(&bytes).map_err(|e| format!("{}: {e}", path.display()))?;
        if value.get("schema").and_then(Value::as_str) != Some(MARKER_SCHEMA) {
            return Err(format!("{} is not an export marker", path.display()));
        }
        let mut marker = Marker::default();
        let mods = value.get("mods").and_then(Value::as_object);
        for (id, files) in mods.into_iter().flatten() {
            let mut list = Files::new();
            for (rel, sum) in files.as_object().into_iter().flatten() {
                if !crate::package::is_plain_path(rel) {
                    return Err(format!("{}: bad path {rel:?}", path.display()));
                }
                let sum = sum.as_str().unwrap_or_default().to_string();
                list.insert(rel.to_lowercase(), (rel.clone(), sum));
            }
            marker.mods.insert(id.clone(), list);
        }
        Ok(marker)
    }

    fn to_json(&self) -> String {
        let mods: serde_json::Map<String, Value> = self
            .mods
            .iter()
            .map(|(id, files)| {
                let map: serde_json::Map<String, Value> = files
                    .values()
                    .map(|(rel, sum)| (rel.clone(), json!(sum)))
                    .collect();
                (id.clone(), Value::Object(map))
            })
            .collect();
        let value = json!({ "schema": MARKER_SCHEMA, "mods": mods });
        serde_json::to_string_pretty(&value).unwrap_or_default()
    }
}

/// A collision at one destination path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Collision {
    pub path: String,
    pub why: String,
}

/// The planned files: destination (`/`-separated) to bytes.
pub type Planned = BTreeMap<String, Vec<u8>>;

/// The collisions `planned` (mod `mod_id`) would have in `out`.
pub fn collisions(out: &Path, mod_id: &str, planned: &Planned) -> Result<Vec<Collision>, String> {
    let marker = Marker::load(out)?;
    let mut found = Vec::new();
    for (rel, bytes) in planned {
        let key = rel.to_lowercase();
        let on_disk = out.join(rel);
        let other = marker
            .mods
            .iter()
            .find(|(id, files)| id.as_str() != mod_id && files.contains_key(&key));
        let existing = if on_disk.is_file() {
            Some(std::fs::read(&on_disk).map_err(|e| format!("{rel}: {e}"))?)
        } else {
            None
        };
        if let Some((id, files)) = other {
            let theirs = files.get(&key).map(|(_, sum)| sum.clone());
            if theirs != Some(hash(bytes)) {
                found.push(Collision {
                    path: rel.clone(),
                    why: format!(
                        "the export of mod \"{id}\" in this folder writes the same file with \
                         other content; one folder cannot hold both"
                    ),
                });
            }
            continue;
        }
        let Some(existing) = existing else { continue };
        let ours = marker
            .mods
            .get(mod_id)
            .and_then(|files| files.get(&key))
            .map(|(_, sum)| sum.clone());
        let sum = hash(&existing);
        if ours.as_ref() != Some(&sum) && existing != *bytes {
            found.push(Collision {
                path: rel.clone(),
                why: "a file is there that no export of this mod wrote, or it was changed since"
                    .to_string(),
            });
        }
    }
    Ok(found)
}

/// Write `planned` for mod `mod_id` into `out`, remove the files the mod's earlier export wrote
/// that this one does not (only while unchanged), and update the marker. The caller has run
/// [`check`] and found no [`collisions`].
pub fn write(out: &Path, mod_id: &str, planned: &Planned) -> Result<Vec<String>, String> {
    let mut marker = Marker::load(out)?;
    std::fs::create_dir_all(out).map_err(|e| format!("cannot create {}: {e}", out.display()))?;
    let previous = marker.mods.remove(mod_id).unwrap_or_default();
    let shared: BTreeSet<&String> = marker.mods.values().flat_map(|f| f.keys()).collect();
    let keep: BTreeSet<String> = planned.keys().map(|k| k.to_lowercase()).collect();
    let mut removed = Vec::new();
    for (key, (rel, sum)) in &previous {
        if keep.contains(key) || shared.contains(key) {
            continue;
        }
        let path = out.join(rel);
        if std::fs::read(&path).is_ok_and(|bytes| hash(&bytes) == *sum) {
            std::fs::remove_file(&path).map_err(|e| format!("cannot remove {rel}: {e}"))?;
            removed.push(rel.clone());
        }
    }
    // The marker goes first: a write that fails half way leaves files the next export knows.
    let files: Files = planned
        .iter()
        .map(|(rel, bytes)| (rel.to_lowercase(), (rel.clone(), hash(bytes))))
        .collect();
    marker.mods.insert(mod_id.to_string(), files);
    let marker_path = out.join(MARKER);
    std::fs::write(&marker_path, marker.to_json())
        .map_err(|e| format!("cannot write {}: {e}", marker_path.display()))?;
    for (rel, bytes) in planned {
        if !crate::package::is_plain_path(rel) {
            return Err(format!("refused path {rel:?}"));
        }
        let path = out.join(rel);
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent)
                .map_err(|e| format!("cannot create {}: {e}", parent.display()))?;
        }
        std::fs::write(&path, bytes)
            .map_err(|e| format!("cannot write {}: {e}", path.display()))?;
    }
    Ok(removed)
}
