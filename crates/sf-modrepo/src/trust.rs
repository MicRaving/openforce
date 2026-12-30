// SPDX-License-Identifier: GPL-3.0-or-later
//! `.repo/trust.json` - the repositories the player has, their pinned roots, serials and
//! author pins (MODREPO-01-80, -95, -96, -99). **Ours**: the original has no mod repository.
//!
//! Format `openforce.repotrust.v1`. The two switches default to `false` (D4): the setup
//! makes no internet connection until the player turns **online browsing** on, and it never
//! checks on open unless asked (MODREPO-01-105, -154). A repository records the SHA-256
//! fingerprint of the exact `root.json` bytes the player added; every refresh must verify
//! from that root or a valid chain descended from it (MODREPO-01-99). Author pins are per
//! mod id and survive adding or replacing a repository (MODREPO-01-96).
//!
//! The file is at most 1 MiB and written atomically (MODREPO-01-80); a bad document is
//! refused whole and the stored copy stays (MODREPO-01-04).

use crate::limits::{
    MAX_AUTHOR_PINS, MAX_JSON_DEPTH, MAX_MIRRORS, MAX_NAME_BYTES, MAX_TRUST_REPOS, TRUST_MAX_BYTES,
};
use crate::text::{self, Date};
use crate::RepoRef;
use std::path::{Path, PathBuf};

/// The trust file's name inside `.repo/` (MODREPO-01-75).
pub const TRUST_NAME: &str = "trust.json";
/// The trust document's format string (MODREPO-01-80).
pub const TRUST_FORMAT: &str = "openforce.repotrust.v1";

/// One pinned author key of one mod id (MODREPO-01-96): the key id, the base64 key and the
/// day it was first trusted.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AuthorPin {
    pub id: String,
    pub key: String,
    pub keyid: String,
    pub first_seen: Date,
}

/// One repository the player has (MODREPO-01-80, -99).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TrustedRepo {
    pub id: String,
    pub name: Option<String>,
    /// The static index base URL, ending with `/` (MODREPO-01-08).
    pub url: String,
    /// The player's mirror list for this repository (tried before the root's).
    pub mirrors: Vec<String>,
    /// SHA-256 of the exact pinned `root.json` bytes (MODREPO-01-36, -99).
    pub root_fingerprint: String,
    pub enabled: bool,
    /// The last accepted `index.json` serial (MODREPO-01-21, -95).
    pub last_serial: u64,
    /// The last accepted `revoked.json` serial (MODREPO-01-34, -95).
    pub revoked_serial: u64,
    /// RFC 3339 time of the last successful refresh, when there was one.
    pub last_refresh: Option<String>,
    /// The author keys pinned per mod id (MODREPO-01-96).
    pub author_pins: Vec<AuthorPin>,
}

impl TrustedRepo {
    /// The repository identity record (id, fingerprint, url) a state row or handover
    /// carries (MODREPO-01-99).
    pub fn repo_ref(&self) -> RepoRef {
        RepoRef {
            id: self.id.clone(),
            root_fingerprint: self.root_fingerprint.clone(),
            url: self.url.clone(),
        }
    }

    /// The pin of one mod id, if any.
    pub fn pin(&self, id: &str) -> Option<&AuthorPin> {
        self.author_pins.iter().find(|pin| pin.id == id)
    }

    /// Pin `keyid` for `id` (replacing an older pin of the same id), when there was none.
    pub fn pin_author(&mut self, id: &str, key: &str, keyid: &str, first_seen: Date) -> bool {
        if self.author_pins.len() >= MAX_AUTHOR_PINS {
            return false;
        }
        match self.author_pins.iter_mut().find(|pin| pin.id == id) {
            Some(pin) => {
                pin.key = key.to_string();
                pin.keyid = keyid.to_string();
                pin.first_seen = first_seen;
            }
            None => self.author_pins.push(AuthorPin {
                id: id.to_string(),
                key: key.to_string(),
                keyid: keyid.to_string(),
                first_seen,
            }),
        }
        true
    }
}

/// The whole trust store.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TrustStore {
    /// Off until the player enables it (D4, MODREPO-01-80, -154).
    pub online_browsing: bool,
    /// Off by default (D4).
    pub check_on_open: bool,
    pub repositories: Vec<TrustedRepo>,
}

impl TrustStore {
    /// `trust.json`'s path under a mount root.
    pub fn path_for(root: &Path) -> PathBuf {
        sf_mod::repo_state::repo_dir(root).join(TRUST_NAME)
    }

    /// Read `.repo/trust.json` under `root`: the default store (both switches off, no
    /// repository) when the file is absent.
    pub fn load(root: &Path) -> Result<TrustStore, String> {
        let path = Self::path_for(root);
        match text::read_bounded(&path, TRUST_MAX_BYTES)? {
            None => Ok(TrustStore::default()),
            Some(bytes) => Self::parse(&bytes).map_err(|e| format!("{}: {e}", path.display())),
        }
    }

    /// Parse a trust image (MODREPO-01-80).
    pub fn parse(bytes: &[u8]) -> Result<TrustStore, String> {
        if bytes.len() as u64 > TRUST_MAX_BYTES {
            return Err(format!(
                "the trust store is {} bytes; the maximum is {TRUST_MAX_BYTES} \
                 (MODREPO-01-80)",
                bytes.len()
            ));
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        if !text::json_depth_ok(&value, MAX_JSON_DEPTH) {
            return Err("the trust store nests deeper than 32 (MODREPO-01-44)".to_string());
        }
        let object = value
            .as_object()
            .ok_or_else(|| "the trust store must be a single JSON object".to_string())?;
        let format = object
            .get("format")
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| "the trust store has no \"format\" string".to_string())?;
        if format != TRUST_FORMAT {
            return Err(format!(
                "the trust store format is {format:?}; this build reads {TRUST_FORMAT:?} \
                 (MODREPO-01-03)"
            ));
        }
        let flag = |key: &str| -> Result<bool, String> {
            match object.get(key) {
                None | Some(serde_json::Value::Null) => Ok(false),
                Some(serde_json::Value::Bool(b)) => Ok(*b),
                Some(other) => Err(format!("\"{key}\" must be a boolean, got {other}")),
            }
        };
        let online_browsing = flag("online_browsing")?;
        let check_on_open = flag("check_on_open")?;
        let repo_values = match object.get("repositories") {
            None | Some(serde_json::Value::Null) => &[][..],
            Some(serde_json::Value::Array(items)) => items.as_slice(),
            Some(other) => return Err(format!("\"repositories\" must be an array, got {other}")),
        };
        if repo_values.len() > MAX_TRUST_REPOS {
            return Err(format!(
                "the trust store lists {} repositories; the maximum is {MAX_TRUST_REPOS}",
                repo_values.len()
            ));
        }
        let mut repositories: Vec<TrustedRepo> = Vec::with_capacity(repo_values.len());
        for (index, item) in repo_values.iter().enumerate() {
            let repo = parse_repo(item, index)?;
            if repositories.iter().any(|seen| seen.id == repo.id) {
                return Err(format!(
                    "repositories[{index}]: {:?} is listed twice",
                    repo.id
                ));
            }
            repositories.push(repo);
        }
        Ok(TrustStore {
            online_browsing,
            check_on_open,
            repositories,
        })
    }

    /// The document text; [`TrustStore::parse`] reads it back unchanged.
    pub fn to_json(&self) -> String {
        let repos: Vec<serde_json::Value> = self
            .repositories
            .iter()
            .map(|repo| {
                let pins: Vec<serde_json::Value> = repo
                    .author_pins
                    .iter()
                    .map(|pin| {
                        serde_json::json!({
                            "id": pin.id,
                            "key": pin.key,
                            "keyid": pin.keyid,
                            "first_seen": pin.first_seen.to_text(),
                        })
                    })
                    .collect();
                serde_json::json!({
                    "id": repo.id,
                    "name": repo.name,
                    "url": repo.url,
                    "mirrors": repo.mirrors,
                    "root_fingerprint": repo.root_fingerprint,
                    "enabled": repo.enabled,
                    "last_serial": repo.last_serial,
                    "revoked_serial": repo.revoked_serial,
                    "last_refresh": repo.last_refresh,
                    "author_pins": pins,
                })
            })
            .collect();
        let mut text = serde_json::to_string_pretty(&serde_json::json!({
            "format": TRUST_FORMAT,
            "online_browsing": self.online_browsing,
            "check_on_open": self.check_on_open,
            "repositories": repos,
        }))
        .unwrap_or_else(|_| "{}".to_string());
        text.push('\n');
        text
    }

    /// Write the trust store atomically (MODREPO-01-80). A store that would not parse back
    /// is refused before anything reaches the disk.
    pub fn save(&self, root: &Path) -> Result<(), String> {
        let text = self.to_json();
        if text.len() as u64 > TRUST_MAX_BYTES {
            return Err(format!(
                "the trust store would be {} bytes; the maximum is {TRUST_MAX_BYTES}",
                text.len()
            ));
        }
        Self::parse(text.as_bytes())?;
        sf_mod::txn::write_bytes_atomic(&Self::path_for(root), text.as_bytes())
    }

    /// The repository with this id.
    pub fn repo(&self, id: &str) -> Option<&TrustedRepo> {
        self.repositories.iter().find(|repo| repo.id == id)
    }

    /// The repository with this id, mutably.
    pub fn repo_mut(&mut self, id: &str) -> Option<&mut TrustedRepo> {
        self.repositories.iter_mut().find(|repo| repo.id == id)
    }

    /// Add a repository (refusing a duplicate id).
    pub fn add_repo(&mut self, repo: TrustedRepo) -> Result<(), String> {
        if self.repo(&repo.id).is_some() {
            return Err(format!("repository {:?} is already there", repo.id));
        }
        if self.repositories.len() >= MAX_TRUST_REPOS {
            return Err(format!(
                "the trust store already lists {MAX_TRUST_REPOS} repositories"
            ));
        }
        self.repositories.push(repo);
        Ok(())
    }

    /// Remove a repository by id; whether one was there.
    pub fn remove_repo(&mut self, id: &str) -> bool {
        let before = self.repositories.len();
        self.repositories.retain(|repo| repo.id != id);
        self.repositories.len() != before
    }

    /// The pin of `id`, across every repository (pins are per mod id, MODREPO-01-96).
    pub fn pin(&self, id: &str) -> Option<&AuthorPin> {
        self.repositories.iter().find_map(|repo| repo.pin(id))
    }
}

fn parse_repo(value: &serde_json::Value, index: usize) -> Result<TrustedRepo, String> {
    let bad = |why: String| format!("repositories[{index}]: {why}");
    let object = value
        .as_object()
        .ok_or_else(|| bad("is not an object".to_string()))?;
    let string = |key: &str| -> Result<String, String> {
        object
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| bad(format!("has no \"{key}\" string")))
    };
    let id = string("id")?;
    if !text::is_id(&id) {
        return Err(bad(format!("id {id:?} is not a plain id (MODREPO-01-35)")));
    }
    let name = match object.get("name") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(name)) => {
            if name.is_empty() || name.len() > MAX_NAME_BYTES || !text::display_text_ok(name, false)
            {
                return Err(bad(format!(
                    "name is 1..={MAX_NAME_BYTES} bytes of display text (MODREPO-01-55)"
                )));
            }
            Some(name.clone())
        }
        Some(other) => return Err(bad(format!("\"name\" must be a string, got {other}"))),
    };
    let url = string("url")?;
    if !text::is_repo_url(&url) {
        return Err(bad(format!(
            "url {url:?} is not an https URL (MODREPO-01-49)"
        )));
    }
    let mut mirrors: Vec<String> = Vec::new();
    if let Some(items) = object.get("mirrors").and_then(serde_json::Value::as_array) {
        if items.len() > MAX_MIRRORS {
            return Err(bad(format!(
                "{} mirrors; the maximum is {MAX_MIRRORS} (MODREPO-01-68)",
                items.len()
            )));
        }
        for item in items {
            let mirror = item
                .as_str()
                .ok_or_else(|| bad("a mirror is not a string".to_string()))?;
            if !text::is_repo_url(mirror) {
                return Err(bad(format!(
                    "mirror {mirror:?} is not an https URL (MODREPO-01-49)"
                )));
            }
            mirrors.push(mirror.to_string());
        }
    } else if object.get("mirrors").is_some_and(|m| !m.is_null()) {
        return Err(bad("\"mirrors\" must be an array".to_string()));
    }
    let root_fingerprint = string("root_fingerprint")?;
    if !text::is_sha256(&root_fingerprint) {
        return Err(bad(
            "root_fingerprint is not 64 lower-case hex digits (MODREPO-01-36)".to_string(),
        ));
    }
    let enabled = match object.get("enabled") {
        None | Some(serde_json::Value::Null) => true,
        Some(serde_json::Value::Bool(b)) => *b,
        Some(other) => return Err(bad(format!("\"enabled\" must be a boolean, got {other}"))),
    };
    let whole = |key: &str| -> Result<u64, String> {
        match object.get(key) {
            None | Some(serde_json::Value::Null) => Ok(0),
            Some(serde_json::Value::Number(n)) => n
                .as_u64()
                .ok_or_else(|| bad(format!("\"{key}\" is not a whole number"))),
            Some(other) => Err(bad(format!("\"{key}\" must be a number, got {other}"))),
        }
    };
    let last_serial = whole("last_serial")?;
    let revoked_serial = whole("revoked_serial")?;
    let last_refresh = match object.get("last_refresh") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(text_value)) => {
            if text::parse_timestamp(text_value).is_none() {
                return Err(bad(format!(
                    "last_refresh {text_value:?} is not RFC 3339 (MODREPO-01-23)"
                )));
            }
            Some(text_value.clone())
        }
        Some(other) => {
            return Err(bad(format!(
                "\"last_refresh\" must be a string, got {other}"
            )))
        }
    };
    let pin_values = match object.get("author_pins") {
        None | Some(serde_json::Value::Null) => &[][..],
        Some(serde_json::Value::Array(items)) => items.as_slice(),
        Some(other) => {
            return Err(bad(format!(
                "\"author_pins\" must be an array, got {other}"
            )))
        }
    };
    if pin_values.len() > MAX_AUTHOR_PINS {
        return Err(bad(format!(
            "{} author pins; the maximum is {MAX_AUTHOR_PINS}",
            pin_values.len()
        )));
    }
    let mut author_pins: Vec<AuthorPin> = Vec::with_capacity(pin_values.len());
    for (pin_index, item) in pin_values.iter().enumerate() {
        let parsed = parse_pin(item).map_err(|e| bad(format!("author_pins[{pin_index}]: {e}")))?;
        if author_pins.iter().any(|seen| seen.id == parsed.id) {
            return Err(bad(format!(
                "author_pins[{pin_index}]: {:?} is pinned twice",
                parsed.id
            )));
        }
        author_pins.push(parsed);
    }
    Ok(TrustedRepo {
        id,
        name,
        url,
        mirrors,
        root_fingerprint,
        enabled,
        last_serial,
        revoked_serial,
        last_refresh,
        author_pins,
    })
}

fn parse_pin(value: &serde_json::Value) -> Result<AuthorPin, String> {
    let object = value
        .as_object()
        .ok_or_else(|| "is not an object".to_string())?;
    let string = |key: &str| -> Result<String, String> {
        object
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::to_string)
            .ok_or_else(|| format!("has no \"{key}\" string"))
    };
    let id = string("id")?;
    if !text::is_id(&id) {
        return Err(format!("id {id:?} is not a plain id (MODREPO-01-35)"));
    }
    let key = string("key")?;
    let real = crate::minisig::keyid(&key)?;
    let keyid = string("keyid")?;
    if keyid != real {
        return Err(format!(
            "keyid {keyid:?} is not the key's own id {real:?} (MODREPO-01-11)"
        ));
    }
    let first_seen_text = string("first_seen")?;
    let first_seen = Date::parse(&first_seen_text)
        .ok_or_else(|| format!("first_seen {first_seen_text:?} is not YYYY-MM-DD"))?;
    Ok(AuthorPin {
        id,
        key,
        keyid,
        first_seen,
    })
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

    const SHA: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

    fn key(seed: u8) -> String {
        use base64::Engine;
        let mut raw = vec![0x45u8, 0x64];
        raw.extend_from_slice(&[seed; 8]);
        raw.extend_from_slice(&[seed.wrapping_add(1); 32]);
        base64::engine::general_purpose::STANDARD.encode(&raw)
    }

    fn keyid_of(seed: u8) -> String {
        text::hex_encode(&[seed; 8])
    }

    fn good_repo() -> String {
        format!(
            r#"{{ "id": "demo", "name": "Demo", "url": "https://example.invalid/index/",
                 "mirrors": ["https://mirror.invalid/index/"], "root_fingerprint": "{SHA}",
                 "enabled": true, "last_serial": 4, "revoked_serial": 2,
                 "last_refresh": "2026-12-19T10:00:00Z",
                 "author_pins": [ {{ "id": "m", "key": "{k}", "keyid": "{kid}", "first_seen": "2026-12-01" }} ] }}"#,
            k = key(1),
            kid = keyid_of(1),
        )
    }

    /// MODREPO-01-80: defaults, round trip, and the 1 MiB bound.
    #[test]
    fn trust_round_trips_and_defaults_off() {
        assert!(!TrustStore::default().online_browsing);
        assert!(!TrustStore::default().check_on_open);
        let text = format!(
            r#"{{ "format": "{TRUST_FORMAT}", "online_browsing": true, "check_on_open": false,
                 "repositories": [{}], "future_unknown": 1 }}"#,
            good_repo()
        );
        let store = TrustStore::parse(text.as_bytes()).unwrap();
        assert!(store.online_browsing);
        assert_eq!(store.repositories.len(), 1);
        let repo = &store.repositories[0];
        assert_eq!(repo.last_serial, 4);
        assert_eq!(repo.pin("m").unwrap().keyid, keyid_of(1));
        assert_eq!(
            TrustStore::parse(store.to_json().as_bytes()).unwrap(),
            store
        );
        let too_big = vec![b' '; TRUST_MAX_BYTES as usize + 1];
        assert!(TrustStore::parse(&too_big).is_err());
    }

    /// MODREPO-01-80, -99: a bad fingerprint, a non-https URL and a duplicate id are bad
    /// documents.
    #[test]
    fn trust_refuses_bad_repositories() {
        let base = format!(
            r#"{{ "format": "{TRUST_FORMAT}", "repositories": [{}] }}"#,
            good_repo()
        );
        for bad in [
            base.replace(SHA, "zz"),
            base.replace("https://example.invalid/index/", "http://example.invalid/"),
            base.replace("\"demo\"", "\"bad id\""),
        ] {
            assert!(TrustStore::parse(bad.as_bytes()).is_err(), "{bad}");
        }
        let twice = format!(
            r#"{{ "format": "{TRUST_FORMAT}", "repositories": [{}, {}] }}"#,
            good_repo(),
            good_repo()
        );
        assert!(TrustStore::parse(twice.as_bytes()).is_err());
    }

    /// MODREPO-01-80: an absent file is the default store and a saved one loads back.
    #[test]
    fn trust_saves_and_loads() {
        let dir = std::env::temp_dir().join(format!("sfmodrepo-trust-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(TrustStore::load(&dir).unwrap(), TrustStore::default());
        let store = TrustStore {
            online_browsing: true,
            check_on_open: true,
            repositories: vec![],
        };
        store.save(&dir).unwrap();
        assert_eq!(TrustStore::load(&dir).unwrap(), store);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
