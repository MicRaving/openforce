// SPDX-License-Identifier: GPL-3.0-or-later
//! `handover.json` — the LAN mod-mismatch list the game writes and the setup reads
//! (MODREPO-01-143..-151). **Ours**: the original game has no such file, and the LAN
//! identity it follows is NET-01-01/14's, with the mod-set check added after it
//! (MODREPO-01-138).
//!
//! Everything under `host` and `target` came from a remote peer, so this parser is a
//! security boundary (MODREPO-01-144, -159): the file is at most [`HANDOVER_MAX_BYTES`]
//! (checked before parsing), entries are at most 256, ids/versions/hashes obey
//! MODREPO-01-35/-36, repo URLs obey the `https://` rule (MODREPO-01-48/-49), `address`
//! must parse as a `SocketAddr` (shown, never resolved as a name, never used as a path),
//! and no string is ever used as a file or folder name except after validation as a plain
//! id. A bad file is refused whole; the setup then shows "the mod list from the game
//! could not be read" and changes nothing. There is deliberately no password field
//! (MODREPO-01-143): a reader ignores unknown fields and never reads one.
//!
//! The file lives only on the player's disk, is written atomically (temp + rename), and
//! is deleted after a successful apply (MODREPO-01-151).

use crate::manifest::{is_plain_id, ModVersion};
use crate::repo_state::{
    display_text_ok, is_lower_hex, json_depth_ok, parse_version, read_bounded, repo_dir, RepoRef,
    MAX_JSON_DEPTH,
};
use crate::txn::write_bytes_atomic;
use std::path::{Path, PathBuf};

/// The handover file's name inside `.repo/`.
pub const HANDOVER_NAME: &str = "handover.json";
/// The handover document's format string (MODREPO-01-143).
pub const HANDOVER_FORMAT: &str = "openforce.modhandover.v1";
/// The largest handover file (256 KiB, MODREPO-01-144).
pub const HANDOVER_MAX_BYTES: u64 = 256 * 1024;
/// The most target entries one handover may list (MODREPO-01-140, -144).
pub const MAX_HANDOVER_MODS: usize = 256;
/// How old a handover may be before the setup asks (24 h, MODREPO-01-145).
pub const HANDOVER_MAX_AGE_SECS: u64 = 24 * 60 * 60;
/// The only reason this format carries (MODREPO-01-07, -143).
pub const HANDOVER_REASON_LAN_MISMATCH: &str = "lan-mismatch";
/// The only return action this format carries (MODREPO-01-143).
pub const HANDOVER_RETURN_JOIN: &str = "join";

/// The host that sent the mismatch: display name and address, both untrusted text
/// (MODREPO-01-05: shown as plain text, never as markup, a path or a URL to open).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoverHost {
    /// At most 32 bytes, no control characters (MODREPO-01-72, -143).
    pub name: String,
    /// An `ip:port` that parses as a `SocketAddr`; shown, never resolved (MODREPO-01-144).
    pub address: String,
}

/// One target mod of the host's set (MODREPO-01-139, -143). `sha256` and `repo` come from
/// the host's state for repository-installed mods; a folder or hand-installed mod carries
/// `mod_hash` only (both `None`). No download URL ever travels here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoverMod {
    pub id: String,
    pub version: ModVersion,
    /// 16 lower-case hex digits (MODREPO-01-64).
    pub mod_hash: String,
    /// 64 lower-case hex digits when the host has one (MODREPO-01-63).
    pub sha256: Option<String>,
    /// The repository the host got it from, offered (never silently added) by the setup
    /// (MODREPO-01-99, -146).
    pub repo: Option<RepoRef>,
}

/// What the player's mods must become (MODREPO-01-147: the plan built from it is exact).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoverTarget {
    /// 16 lower-case hex digits: the host's mod-set hash (MODREPO-01-138).
    pub set_hash: String,
    /// The host's mods in load order, at most [`MAX_HANDOVER_MODS`].
    pub mods: Vec<HandoverMod>,
}

/// Where the setup goes after applying (MODREPO-01-143).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct HandoverReturn {
    /// Always `join` in this format.
    pub action: String,
    /// The address to rejoin, parsed as a `SocketAddr` like the host's.
    pub address: String,
}

/// The whole handover document (MODREPO-01-143).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Handover {
    /// Bounded unix timestamp in seconds, at least 1 (MODREPO-01-144).
    pub created: u64,
    /// At most 32 bytes, no control characters (MODREPO-01-72, -143).
    pub game_version: String,
    /// Always `lan-mismatch` (MODREPO-01-07).
    pub reason: String,
    pub host: HandoverHost,
    pub target: HandoverTarget,
    /// 16 lower-case hex digits: the joining player's set hash when the file was written.
    pub local_set_hash: String,
    /// The return action.
    pub ret: HandoverReturn,
}

impl Handover {
    /// `handover.json`'s path under a mount root (`.repo/handover.json`).
    pub fn path_for(root: &Path) -> PathBuf {
        repo_dir(root).join(HANDOVER_NAME)
    }

    /// Read and parse the handover at `path` (the setup is handed an explicit path;
    /// [`Handover::load`] reads the standard one). A bad file is refused whole
    /// (MODREPO-01-144).
    pub fn load_from(path: &Path) -> Result<Handover, String> {
        match read_bounded(path, HANDOVER_MAX_BYTES)? {
            Some(bytes) => Self::parse(&bytes).map_err(|e| format!("{}: {e}", path.display())),
            None => Err(format!("{} does not exist", path.display())),
        }
    }

    /// Read `.repo/handover.json` under `root`.
    pub fn load(root: &Path) -> Result<Handover, String> {
        Self::load_from(&Self::path_for(root))
    }

    /// Parse a handover image. Bounds are checked before values are built
    /// (MODREPO-01-144, -159); an unknown major is refused whole and unknown fields of a
    /// known major are ignored (MODREPO-01-03).
    pub fn parse(bytes: &[u8]) -> Result<Handover, String> {
        if bytes.len() as u64 > HANDOVER_MAX_BYTES {
            return Err(format!(
                "the handover is {} bytes; the maximum is {HANDOVER_MAX_BYTES} \
                 (MODREPO-01-144)",
                bytes.len()
            ));
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        if !json_depth_ok(&value, MAX_JSON_DEPTH) {
            return Err("the handover nests deeper than 32 (MODREPO-01-44)".to_string());
        }
        let object = value
            .as_object()
            .ok_or_else(|| "the handover must be a single JSON object".to_string())?;
        let format = object
            .get("format")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "the handover has no \"format\" string".to_string())?;
        if format != HANDOVER_FORMAT {
            return Err(format!(
                "the handover format is {format:?}; this build reads {HANDOVER_FORMAT:?} \
                 (MODREPO-01-03)"
            ));
        }
        let created = object
            .get("created")
            .and_then(serde_json::Value::as_u64)
            .filter(|c| *c >= 1)
            .ok_or_else(|| "the handover \"created\" is not a bounded unix time".to_string())?;
        let game_version = field_str(object, "game_version")?;
        check_short_display(&game_version, "game_version", 32)?;
        let reason = field_str(object, "reason")?;
        if reason != HANDOVER_REASON_LAN_MISMATCH {
            return Err(format!(
                "the handover \"reason\" is {reason:?}; this build reads \
                 {HANDOVER_REASON_LAN_MISMATCH:?} (MODREPO-01-07)"
            ));
        }
        let host_object = object
            .get("host")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| "the handover \"host\" must be an object".to_string())?;
        let host_name = field_str(host_object, "name")?;
        check_short_display(&host_name, "host.name", 32)?;
        let host_address = field_str(host_object, "address")?;
        check_socket_addr(&host_address, "host.address")?;
        let target_object = object
            .get("target")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| "the handover \"target\" must be an object".to_string())?;
        let set_hash = field_str(target_object, "set_hash")?;
        if !is_lower_hex(&set_hash, 16) {
            return Err(
                "the handover target \"set_hash\" is not 16 lower-case hex digits".to_string(),
            );
        }
        let mod_values = target_object
            .get("mods")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| "the handover target has no \"mods\" array".to_string())?;
        if mod_values.len() > MAX_HANDOVER_MODS {
            return Err(format!(
                "the handover target lists {} mods; the maximum is {MAX_HANDOVER_MODS} \
                 (MODREPO-01-144)",
                mod_values.len()
            ));
        }
        let mut mods: Vec<HandoverMod> = Vec::with_capacity(mod_values.len());
        for (index, entry) in mod_values.iter().enumerate() {
            let parsed = parse_mod(entry, index)?;
            if mods.iter().any(|m| m.id == parsed.id) {
                return Err(format!(
                    "the handover target lists \"{}\" twice (mods[{index}])",
                    parsed.id
                ));
            }
            mods.push(parsed);
        }
        let local_set_hash = field_str(object, "local_set_hash")?;
        if !is_lower_hex(&local_set_hash, 16) {
            return Err(
                "the handover \"local_set_hash\" is not 16 lower-case hex digits".to_string(),
            );
        }
        let ret_object = object
            .get("return")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| "the handover \"return\" must be an object".to_string())?;
        let action = field_str(ret_object, "action")?;
        if action != HANDOVER_RETURN_JOIN {
            return Err(format!(
                "the handover return \"action\" is {action:?}; this build reads \
                 {HANDOVER_RETURN_JOIN:?} (MODREPO-01-07)"
            ));
        }
        let ret_address = field_str(ret_object, "address")?;
        check_socket_addr(&ret_address, "return.address")?;
        Ok(Handover {
            created,
            game_version,
            reason,
            host: HandoverHost {
                name: host_name,
                address: host_address,
            },
            target: HandoverTarget { set_hash, mods },
            local_set_hash,
            ret: HandoverReturn {
                action,
                address: ret_address,
            },
        })
    }

    /// Whether this handover is stale at `now_unix`: written more than 24 h ago
    /// (MODREPO-01-145). A `created` in the future is not stale by this check.
    pub fn is_stale_at(&self, now_unix: u64) -> bool {
        now_unix
            .checked_sub(self.created)
            .is_some_and(|age| age > HANDOVER_MAX_AGE_SECS)
    }

    /// Whether this struct is a document [`Handover::parse`] would accept, checked by
    /// round-tripping through the JSON spelling so the writer and the reader can never
    /// disagree (MODREPO-01-144).
    pub fn validate(&self) -> Result<(), String> {
        Self::parse(self.to_json().as_bytes()).map(|_| ())
    }

    /// The handover as `handover.json` text. [`Handover::parse`] reads it back unchanged
    /// for a valid document.
    pub fn to_json(&self) -> String {
        let mods: Vec<serde_json::Value> = self
            .target
            .mods
            .iter()
            .map(|m| {
                serde_json::json!({
                    "id": m.id,
                    "version": m.version.to_string(),
                    "mod_hash": m.mod_hash,
                    "sha256": m.sha256,
                    "repo": m.repo.as_ref().map(|r| serde_json::json!({
                        "id": r.id,
                        "root_fingerprint": r.root_fingerprint,
                        "url": r.url,
                    })),
                })
            })
            .collect();
        let mut text = serde_json::to_string_pretty(&serde_json::json!({
            "format": HANDOVER_FORMAT,
            "created": self.created,
            "game_version": self.game_version,
            "reason": self.reason,
            "host": { "name": self.host.name, "address": self.host.address },
            "target": { "set_hash": self.target.set_hash, "mods": mods },
            "local_set_hash": self.local_set_hash,
            "return": { "action": self.ret.action, "address": self.ret.address },
        }))
        .unwrap_or_else(|_| "{}".to_string());
        text.push('\n');
        text
    }

    /// Write `.repo/handover.json` under `root`, atomically (temp + rename,
    /// MODREPO-01-142). An invalid document is refused before anything is written.
    pub fn write_atomic(root: &Path, handover: &Handover) -> Result<PathBuf, String> {
        handover.validate()?;
        let path = Self::path_for(root);
        write_bytes_atomic(&path, handover.to_json().as_bytes())?;
        Ok(path)
    }

    /// Delete `.repo/handover.json` under `root` (MODREPO-01-151: after a successful
    /// apply, or when the player cancels the flow). An absent file is success.
    pub fn delete(root: &Path) -> Result<(), String> {
        match std::fs::remove_file(Self::path_for(root)) {
            Ok(()) => Ok(()),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(e) => Err(format!(
                "cannot delete {}: {e}",
                Self::path_for(root).display()
            )),
        }
    }
}

fn field_str(
    object: &serde_json::Map<String, serde_json::Value>,
    key: &str,
) -> Result<String, String> {
    object
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_string)
        .ok_or_else(|| format!("the handover has no \"{key}\" string"))
}

fn check_short_display(text: &str, field: &str, max: usize) -> Result<(), String> {
    if text.is_empty() || text.len() > max {
        return Err(format!(
            "the handover \"{field}\" is {} bytes; the maximum is {max}",
            text.len()
        ));
    }
    if !display_text_ok(text, false) {
        return Err(format!(
            "the handover \"{field}\" carries a control character (MODREPO-01-72)"
        ));
    }
    Ok(())
}

fn check_socket_addr(text: &str, field: &str) -> Result<(), String> {
    if text.len() > 64 || text.parse::<std::net::SocketAddr>().is_err() {
        return Err(format!(
            "the handover \"{field}\" {text:?} is not an ip:port address"
        ));
    }
    Ok(())
}

fn parse_mod(value: &serde_json::Value, index: usize) -> Result<HandoverMod, String> {
    let bad = |why: &str| format!("target.mods[{index}]: {why}");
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
    let id = text("id")?.ok_or_else(|| bad("has no \"id\""))?;
    if !is_plain_id(&id) || id.starts_with('.') {
        return Err(bad(&format!("\"id\" {id:?} is not a plain id")));
    }
    let version_text = text("version")?.ok_or_else(|| bad("has no \"version\""))?;
    let version = parse_version(&version_text)
        .ok_or_else(|| bad(&format!("\"version\" {version_text:?} does not parse")))?;
    let mod_hash = text("mod_hash")?.ok_or_else(|| bad("has no \"mod_hash\""))?;
    if !is_lower_hex(&mod_hash, 16) {
        return Err(bad("\"mod_hash\" is not 16 lower-case hex digits"));
    }
    let sha256 = match text("sha256")? {
        None => None,
        Some(sha) => {
            if !is_lower_hex(&sha, 64) {
                return Err(bad("\"sha256\" is not 64 lower-case hex digits"));
            }
            Some(sha)
        }
    };
    let repo = match object.get("repo") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::Object(repo)) => Some(parse_repo(repo).map_err(|e| bad(&e))?),
        Some(other) => return Err(bad(&format!("\"repo\" must be an object, got {other}"))),
    };
    Ok(HandoverMod {
        id,
        version,
        mod_hash,
        sha256,
        repo,
    })
}

fn parse_repo(object: &serde_json::Map<String, serde_json::Value>) -> Result<RepoRef, String> {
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
