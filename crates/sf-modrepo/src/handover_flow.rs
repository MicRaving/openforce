// SPDX-License-Identifier: GPL-3.0-or-later
//! The setup's side of a LAN handover (MODREPO-01-145..-151): the diff of the host's list
//! against the local mods, the stale checks, and the restore point saved before the plan is
//! applied. **Ours**: the original has no mod repository; the LAN identity it follows is
//! NET-01-01/14's, with the mod-set check added after it.
//!
//! Everything in the handover came from a remote peer (bounded by
//! `sf_mod::handover`, MODREPO-01-144). This module only compares it and writes the
//! restore point; no string from it is used as a path, and nothing is installed from it
//! except through verified repositories (MODREPO-01-146).

use crate::index::IndexDoc;
use crate::limits::PROFILE_MAX_BYTES;
use crate::store::RepoLayout;
use crate::text::{self, Date};
use sf_mod::handover::{Handover, HandoverHost, HANDOVER_MAX_AGE_SECS};
use sf_mod::loadorder::LoadList;
use sf_mod::{ModVersion, RepoState};

/// The restore point's format (MODREPO-01-84).
pub const PROFILE_FORMAT: &str = "openforce.modprofile.v1";

/// One locally installed mod, from the load list and the state.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalMod {
    pub id: String,
    pub version: Option<ModVersion>,
    pub mod_hash: Option<String>,
    pub sha256: Option<String>,
    /// Whether the load list has it enabled.
    pub enabled: bool,
}

/// The local mods in load-list order (a row without a state entry has no version).
pub fn local_mods(list: &LoadList, state: &RepoState) -> Vec<LocalMod> {
    list.entries
        .iter()
        .map(|entry| {
            let row = state.get(&entry.id);
            LocalMod {
                id: entry.id.clone(),
                version: row.map(|r| r.version),
                mod_hash: row.map(|r| r.mod_hash.clone()),
                sha256: row.map(|r| r.sha256.clone()),
                enabled: entry.enabled,
            }
        })
        .collect()
}

/// One id the host has at another version.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionDiff {
    pub id: String,
    pub host_version: ModVersion,
    pub local_version: Option<ModVersion>,
}

/// What differs between the host's set and the local one (MODREPO-01-141): computed
/// locally, never taken from the peer.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct HandoverDiff {
    /// The host has them; the player does not.
    pub missing: Vec<String>,
    /// Same id, another version or `mod_hash`.
    pub other_version: Vec<VersionDiff>,
    /// The player has them; the host does not (they are switched off).
    pub extra: Vec<String>,
    /// The host's order differs from the local enabled order.
    pub order_differs: bool,
    /// Host entries with no `sha256` and no match in a verified index ("ask the host").
    pub not_available: Vec<String>,
}

impl HandoverDiff {
    /// Whether anything differs at all.
    pub fn is_empty(&self) -> bool {
        self.missing.is_empty()
            && self.other_version.is_empty()
            && self.extra.is_empty()
            && !self.order_differs
            && self.not_available.is_empty()
    }
}

/// Compute the diff (MODREPO-01-141, -146).
pub fn diff(handover: &Handover, local: &[LocalMod], indexes: &[IndexDoc]) -> HandoverDiff {
    let mut out = HandoverDiff::default();
    for target in &handover.target.mods {
        match local.iter().find(|m| m.id == target.id) {
            None => out.missing.push(target.id.clone()),
            Some(found) => {
                let same_version = found.version == Some(target.version);
                let same_hash = found
                    .mod_hash
                    .as_ref()
                    .map(|hash| hash == &target.mod_hash)
                    .unwrap_or(true);
                if !same_version || !same_hash {
                    out.other_version.push(VersionDiff {
                        id: target.id.clone(),
                        host_version: target.version,
                        local_version: found.version,
                    });
                }
            }
        }
        let known = target
            .sha256
            .as_ref()
            .is_some_and(|sha| indexes.iter().any(|i| i.release_by_sha256(sha).is_some()))
            || indexes.iter().any(|i| {
                i.release_by_mod_hash(&target.id, &target.version, &target.mod_hash)
                    .is_some()
            });
        if !known {
            out.not_available.push(target.id.clone());
        }
    }
    for found in local {
        if found.enabled && !handover.target.mods.iter().any(|m| m.id == found.id) {
            out.extra.push(found.id.clone());
        }
    }
    // Order: the host's entries both sides have, against the local enabled order.
    let shared = |id: &str| {
        handover.target.mods.iter().any(|m| m.id == id)
            && local.iter().any(|m| m.id == id && m.enabled)
    };
    let host_order: Vec<&str> = handover
        .target
        .mods
        .iter()
        .map(|m| m.id.as_str())
        .filter(|id| shared(id))
        .collect();
    let local_order: Vec<&str> = local
        .iter()
        .filter(|m| m.enabled)
        .map(|m| m.id.as_str())
        .filter(|id| shared(id))
        .collect();
    out.order_differs = host_order != local_order;
    out
}

/// The stale checks of MODREPO-01-145.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StaleChecks {
    /// What the page says (one line per fact).
    pub notes: Vec<String>,
    /// Whether the player must be asked before using the list (older than 24 h, N3).
    pub ask_use_anyway: bool,
    /// The local set already equals the target: go straight to the relaunch offer.
    pub already_equal: bool,
}

/// Check a handover's age, game version and local set hash (MODREPO-01-145).
pub fn stale_checks(
    handover: &Handover,
    now_secs: u64,
    game_version: &str,
    local_set_hash: &str,
) -> StaleChecks {
    let mut out = StaleChecks::default();
    let age = now_secs.saturating_sub(handover.created);
    if age > HANDOVER_MAX_AGE_SECS {
        let when = Date::from_unix(handover.created).to_text();
        out.notes.push(format!(
            "this list is from {when}; the host may have changed - use it anyway?"
        ));
        out.ask_use_anyway = true;
    }
    if handover.game_version != game_version {
        out.notes.push(format!(
            "the host runs OpenForce {}, this install {} - the mods may not match",
            handover.game_version, game_version
        ));
    }
    if !handover.local_set_hash.eq_ignore_ascii_case(local_set_hash) {
        out.notes.push(
            "your mods changed since this list was written; the difference is recomputed"
                .to_string(),
        );
    }
    out.already_equal = handover
        .target
        .set_hash
        .eq_ignore_ascii_case(local_set_hash);
    if out.already_equal {
        out.notes.push("your mods already match".to_string());
    }
    out
}

/// The restore point saved before a handover plan is applied (MODREPO-01-84, N2): the exact
/// bytes of `mods.json` and `state.json`, plus the host and target it came from.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RestorePoint {
    pub created: u64,
    pub host: HandoverHost,
    pub target_set_hash: String,
    pub mods_json: Option<Vec<u8>>,
    pub state: Option<Vec<u8>>,
}

impl RestorePoint {
    /// Capture the current files.
    pub fn capture(
        layout: &RepoLayout,
        handover: &Handover,
        created: u64,
    ) -> Result<RestorePoint, String> {
        Ok(RestorePoint {
            created,
            host: handover.host.clone(),
            target_set_hash: handover.target.set_hash.clone(),
            mods_json: text::read_bounded(
                &layout.load_list_path(),
                crate::limits::LOAD_LIST_MAX_BYTES,
            )?,
            state: text::read_bounded(&layout.state_path(), crate::limits::STATE_MAX_BYTES)?,
        })
    }

    /// Write it to `profiles/before-handover.json`, atomically.
    pub fn save(&self, layout: &RepoLayout) -> Result<(), String> {
        let text = self.to_json();
        if text.len() as u64 > PROFILE_MAX_BYTES {
            return Err(format!(
                "the restore point is {} bytes; the maximum is {PROFILE_MAX_BYTES}",
                text.len()
            ));
        }
        sf_mod::txn::write_bytes_atomic(&layout.profile_path(), text.as_bytes())
    }

    /// The document text.
    pub fn to_json(&self) -> String {
        let mut text = serde_json::to_string_pretty(&serde_json::json!({
            "format": PROFILE_FORMAT,
            "created": self.created,
            "host": { "name": self.host.name, "address": self.host.address },
            "target_set_hash": self.target_set_hash,
            "mods_json": self.mods_json.as_ref().map(|bytes| text::hex_encode(bytes)),
            "state_json": self.state.as_ref().map(|bytes| text::hex_encode(bytes)),
        }))
        .unwrap_or_else(|_| "{}".to_string());
        text.push('\n');
        text
    }

    /// Parse a restore point (bounded).
    pub fn parse(bytes: &[u8]) -> Result<RestorePoint, String> {
        if bytes.len() as u64 > PROFILE_MAX_BYTES {
            return Err(format!(
                "the restore point is {} bytes; the maximum is {PROFILE_MAX_BYTES}",
                bytes.len()
            ));
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        if !text::json_depth_ok(&value, crate::limits::MAX_JSON_DEPTH) {
            return Err("the restore point nests deeper than 32".to_string());
        }
        let object = value
            .as_object()
            .ok_or_else(|| "the restore point must be an object".to_string())?;
        let format = object
            .get("format")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default();
        if format != PROFILE_FORMAT {
            return Err(format!(
                "the restore point format is {format:?}; this build reads {PROFILE_FORMAT:?}"
            ));
        }
        let created = object
            .get("created")
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| "the restore point has no created".to_string())?;
        let host_object = object
            .get("host")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| "the restore point has no host".to_string())?;
        let host = HandoverHost {
            name: host_object
                .get("name")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string(),
            address: host_object
                .get("address")
                .and_then(serde_json::Value::as_str)
                .unwrap_or_default()
                .to_string(),
        };
        let target_set_hash = object
            .get("target_set_hash")
            .and_then(serde_json::Value::as_str)
            .unwrap_or_default()
            .to_string();
        let bytes_field = |key: &str| -> Result<Option<Vec<u8>>, String> {
            match object.get(key) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::String(hex)) => text::hex_decode(hex).map(Some),
                Some(other) => Err(format!(
                    "\"{key}\" must be a hex string or null, got {other}"
                )),
            }
        };
        Ok(RestorePoint {
            created,
            host,
            target_set_hash,
            mods_json: bytes_field("mods_json")?,
            state: bytes_field("state_json")?,
        })
    }

    /// The stored restore point, if any.
    pub fn load(layout: &RepoLayout) -> Result<Option<RestorePoint>, String> {
        match text::read_bounded(&layout.profile_path(), PROFILE_MAX_BYTES)? {
            None => Ok(None),
            Some(bytes) => RestorePoint::parse(&bytes).map(Some),
        }
    }

    /// Put both files back (a transaction of the caller's: this writes them atomically and
    /// leaves the restore point in place for a second restore).
    pub fn restore(&self, layout: &RepoLayout) -> Result<(), String> {
        match &self.mods_json {
            Some(bytes) => sf_mod::txn::write_bytes_atomic(&layout.load_list_path(), bytes)?,
            None => match std::fs::remove_file(layout.load_list_path()) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("cannot remove mods.json: {e}")),
            },
        }
        match &self.state {
            Some(bytes) => sf_mod::txn::write_bytes_atomic(&layout.state_path(), bytes)?,
            None => match std::fs::remove_file(layout.state_path()) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("cannot remove state.json: {e}")),
            },
        }
        Ok(())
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
    use sf_mod::handover::{HandoverMod, HandoverReturn, HandoverTarget};

    fn handover(mods: Vec<HandoverMod>, created: u64) -> Handover {
        Handover {
            created,
            game_version: "0.3.1".to_string(),
            reason: sf_mod::handover::HANDOVER_REASON_LAN_MISMATCH.to_string(),
            host: HandoverHost {
                name: "host".to_string(),
                address: "127.0.0.1:4711".to_string(),
            },
            target: HandoverTarget {
                set_hash: "0123456789abcdef".to_string(),
                mods,
            },
            local_set_hash: "fedcba9876543210".to_string(),
            ret: HandoverReturn {
                action: sf_mod::handover::HANDOVER_RETURN_JOIN.to_string(),
                address: "127.0.0.1:4711".to_string(),
            },
        }
    }

    fn host_mod(id: &str, version: &str) -> HandoverMod {
        HandoverMod {
            id: id.to_string(),
            version: ModVersion::parse(version).unwrap(),
            mod_hash: "0123456789abcdef".to_string(),
            sha256: Some("a".repeat(64)),
            repo: None,
        }
    }

    /// MODREPO-01-141: missing, other version, extra and order are computed locally.
    #[test]
    fn the_diff_names_every_class() {
        let index_text = format!(
            r#"{{ "format": "openforce.modindex.v1", "repo": "demo", "game": "sf1", "serial": 1,
                 "generated": "2026-12-19T10:00:00Z", "expires": "2030-01-01",
                 "mods": [ {{ "id": "core", "name": "Core", "summary": "", "description": "",
                   "authors": ["a"], "licence": "CC0-1.0", "redistributable": true, "kind": "overlay",
                   "tags": [], "author_keys": ["0123456789abcdef"],
                   "releases": [ {{ "version": "1.0.0", "size": 10, "sha256": "{sha}",
                     "mod_hash": "0123456789abcdef",
                     "urls": ["https://example.invalid/x.ofpak"],
                     "signature": "untrusted comment: x\nAAAA\ntrusted comment: y\nBBBB",
                     "requires": {{ "openforce": "*", "package": "openforce.package.v2" }},
                     "published": "2026-12-01", "yanked": null, "hot": false }} ] }} ] }}"#,
            sha = "a".repeat(64)
        );
        let index = IndexDoc::parse(index_text.as_bytes()).unwrap().value;
        let local = vec![
            LocalMod {
                id: "core".to_string(),
                version: ModVersion::parse("2.0.0"),
                mod_hash: Some("0123456789abcdef".to_string()),
                sha256: None,
                enabled: true,
            },
            LocalMod {
                id: "extra".to_string(),
                version: ModVersion::parse("1.0.0"),
                mod_hash: Some("0123456789abcdef".to_string()),
                sha256: None,
                enabled: true,
            },
            LocalMod {
                id: "local_only".to_string(),
                version: ModVersion::parse("1.0.0"),
                mod_hash: Some("0123456789abcdef".to_string()),
                sha256: None,
                enabled: true,
            },
        ];
        let host = handover(
            vec![
                HandoverMod {
                    id: "local_only".to_string(),
                    version: ModVersion::parse("1.0.0").unwrap(),
                    mod_hash: "0123456789abcdef".to_string(),
                    sha256: None,
                    repo: None,
                },
                host_mod("core", "1.0.0"),
                host_mod("new", "1.0.0"),
            ],
            1,
        );
        let diff = diff(&host, &local, &[index]);
        assert_eq!(diff.missing, vec!["new"]);
        assert_eq!(diff.other_version.len(), 1);
        assert_eq!(diff.other_version[0].id, "core");
        assert_eq!(diff.extra, vec!["extra"]);
        assert_eq!(diff.not_available, vec!["local_only"]);
        assert!(diff.order_differs);
        assert!(!diff.is_empty());
    }

    /// MODREPO-01-145: a 24 h old list asks, an equal set goes to the relaunch, a version
    /// mismatch warns.
    #[test]
    fn stale_checks_say_what_changed() {
        let host = handover(vec![host_mod("core", "1.0.0")], 1000);
        let fresh = stale_checks(&host, 1000 + 10, "0.3.1", "fedcba9876543210");
        assert!(fresh.notes.is_empty(), "{:?}", fresh.notes);
        assert!(!fresh.ask_use_anyway);
        assert!(!fresh.already_equal);
        let old = stale_checks(
            &host,
            1000 + HANDOVER_MAX_AGE_SECS + 1,
            "0.3.1",
            "fedcba9876543210",
        );
        assert!(old.ask_use_anyway);
        assert!(old.notes[0].contains("use it anyway"), "{:?}", old.notes);
        let equal = stale_checks(&host, 1000, "0.3.1", "0123456789abcdef");
        assert!(equal.already_equal);
        assert!(equal.notes.iter().any(|n| n.contains("already match")));
        let version = stale_checks(&host, 1000, "0.9.9", "fedcba9876543210");
        assert!(version.notes.iter().any(|n| n.contains("0.9.9")));
    }

    /// MODREPO-01-84: the restore point captures both files and restores them byte for byte.
    #[test]
    fn the_restore_point_round_trips() {
        let root = std::env::temp_dir().join(format!("sfmodrepo-profile-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(&root).unwrap();
        let layout = RepoLayout::new(&root);
        std::fs::write(layout.load_list_path(), b"{\"mods\":[]}\n").unwrap();
        let state = sf_mod::RepoState::default();
        state.save(&root).unwrap();
        let host = handover(vec![], 5);
        let point = RestorePoint::capture(&layout, &host, 42).unwrap();
        point.save(&layout).unwrap();
        let loaded = RestorePoint::load(&layout).unwrap().unwrap();
        assert_eq!(loaded, point);
        std::fs::write(
            layout.load_list_path(),
            b"{\"mods\":[{\"id\":\"x\",\"path\":\"p\",\"enabled\":true}]}\n",
        )
        .unwrap();
        loaded.restore(&layout).unwrap();
        assert_eq!(
            std::fs::read(layout.load_list_path()).unwrap(),
            b"{\"mods\":[]}\n"
        );
        let _ = std::fs::remove_dir_all(&root);
    }
}
