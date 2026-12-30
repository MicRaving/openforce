// SPDX-License-Identifier: GPL-3.0-or-later
//! `root.json` - a repository's identity, keys, roles, thresholds, mirrors and expiry
//! (MODREPO-01-09..-19). **Ours**: the original game has no mod repository.
//!
//! The root is the only document that verifies itself: a pinned root is accepted when its
//! `.minisig` carries its own root role's threshold (MODREPO-01-18); every later version is
//! accepted only when it is signed by the threshold of the **previous** root's keys *and*
//! by the threshold of its own keys, which is what makes a rotation safe (MODREPO-01-94).
//! The chain is walked `n+1, n+2, ...` from the pinned version and stops at the first 404
//! (MODREPO-01-10); a document whose `version` is not `n + 1` or whose `repo` differs is
//! refused whole.
//!
//! A root's fingerprint is the SHA-256 of its exact bytes (MODREPO-01-36); a player-added
//! repository records it and requires it on every refresh (MODREPO-01-99).

use crate::limits::{
    MAX_KEY_BYTES, MAX_MIRRORS, MAX_NAME_BYTES, MAX_ROLE_KEYS, MAX_ROOT_KEYS, ROOT_MAX_BYTES,
};
use crate::minisig::{self, SignatureSet};
use crate::text::{self, Date};
use minisign_verify::PublicKey;
use std::collections::{BTreeMap, BTreeSet};

/// The root document's format string (MODREPO-01-09).
pub const ROOT_FORMAT: &str = "openforce.modroot.v1";
/// The root file's name at a repository's base URL (MODREPO-01-08).
pub const ROOT_NAME: &str = "root.json";
/// The signature file's suffix (MODREPO-01-08).
pub const MINISIG_SUFFIX: &str = ".minisig";
/// The games a root may name (MODREPO-01-09).
pub const GAMES: [&str; 2] = ["sf1", "sf2"];

/// One role of a root: the key ids that may sign it and how many distinct ones must
/// (MODREPO-01-13, -14).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Role {
    pub keys: Vec<String>,
    pub threshold: usize,
}

/// A parsed, bounded `root.json`. Its exact bytes are kept for the fingerprint and for the
/// signature check (the signature is over the bytes, not over a re-serialisation).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RootDoc {
    pub repo: String,
    pub name: String,
    pub game: String,
    pub version: u64,
    pub expires: Date,
    /// keyid -> bare base64 public key.
    pub keys: BTreeMap<String, String>,
    pub roles: BTreeMap<String, Role>,
    pub mirrors: Vec<String>,
    /// The exact document bytes the signatures cover.
    raw: Vec<u8>,
}

impl RootDoc {
    /// The exact bytes of this root (for the fingerprint and signatures).
    pub fn bytes(&self) -> &[u8] {
        &self.raw
    }

    /// Parse and validate one root document (MODREPO-01-09, -11..-16).
    pub fn parse(bytes: &[u8]) -> Result<RootDoc, String> {
        if bytes.len() as u64 > ROOT_MAX_BYTES {
            return Err(format!(
                "the root is {} bytes; the maximum is {ROOT_MAX_BYTES}",
                bytes.len()
            ));
        }
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        if !text::json_depth_ok(&value, crate::limits::MAX_JSON_DEPTH) {
            return Err("the root nests deeper than 32 (MODREPO-01-44)".to_string());
        }
        let object = value
            .as_object()
            .ok_or_else(|| "the root must be a single JSON object".to_string())?;
        let string = |key: &str| -> Result<String, String> {
            object
                .get(key)
                .and_then(serde_json::Value::as_str)
                .map(str::to_string)
                .ok_or_else(|| format!("the root has no \"{key}\" string"))
        };
        let format = string("format")?;
        if format != ROOT_FORMAT {
            return Err(format!(
                "the root format is {format:?}; this build reads {ROOT_FORMAT:?} \
                 (MODREPO-01-03)"
            ));
        }
        let repo = string("repo")?;
        if !text::is_id(&repo) {
            return Err(format!(
                "\"repo\" {repo:?} is not a plain id (MODREPO-01-35)"
            ));
        }
        let name = string("name")?;
        if name.is_empty() || name.len() > MAX_NAME_BYTES || !text::display_text_ok(&name, false) {
            return Err(format!(
                "\"name\" is 1..={MAX_NAME_BYTES} bytes of display text (MODREPO-01-55)"
            ));
        }
        let game = string("game")?;
        if !GAMES.contains(&game.as_str()) {
            return Err(format!("\"game\" {game:?} is not sf1 or sf2"));
        }
        let version = object
            .get("version")
            .and_then(serde_json::Value::as_u64)
            .filter(|v| *v >= 1)
            .ok_or_else(|| "\"version\" is not a positive whole number".to_string())?;
        let expires_text = string("expires")?;
        let expires = Date::parse(&expires_text).ok_or_else(|| {
            format!("\"expires\" {expires_text:?} is not a YYYY-MM-DD date (MODREPO-01-23)")
        })?;
        let key_values = object
            .get("keys")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| "the root has no \"keys\" object".to_string())?;
        if key_values.len() > MAX_ROOT_KEYS {
            return Err(format!(
                "the root lists {} keys; the maximum is {MAX_ROOT_KEYS}",
                key_values.len()
            ));
        }
        let mut keys: BTreeMap<String, String> = BTreeMap::new();
        for (keyid, value) in key_values {
            let key = value
                .as_str()
                .ok_or_else(|| format!("key {keyid:?} is not a string"))?;
            if key.len() > MAX_KEY_BYTES || !text::is_keyid(keyid) {
                return Err(format!(
                    "key {keyid:?} is not 16 lower-case hex digits or is over {MAX_KEY_BYTES} \
                     bytes (MODREPO-01-11, -67)"
                ));
            }
            let real =
                minisig::keyid(key).map_err(|e| format!("key {keyid:?}: {e} (MODREPO-01-11)"))?;
            if real != *keyid {
                return Err(format!(
                    "key {keyid:?} decodes to id {real:?}; the ids must match (MODREPO-01-11)"
                ));
            }
            keys.insert(keyid.clone(), key.to_string());
        }
        let role_values = object
            .get("roles")
            .and_then(serde_json::Value::as_object)
            .ok_or_else(|| "the root has no \"roles\" object".to_string())?;
        let mut roles: BTreeMap<String, Role> = BTreeMap::new();
        for (role_name, value) in role_values {
            // MODREPO-01-13: an unknown role name is ignored.
            if role_name != "root" && role_name != "index" {
                continue;
            }
            let role_object = value
                .as_object()
                .ok_or_else(|| format!("role {role_name:?} must be an object"))?;
            let ids = role_object
                .get("keys")
                .and_then(serde_json::Value::as_array)
                .ok_or_else(|| format!("role {role_name:?} has no \"keys\" array"))?;
            if ids.is_empty() || ids.len() > MAX_ROLE_KEYS {
                return Err(format!(
                    "role {role_name:?} lists {} keys; 1..={MAX_ROLE_KEYS} (MODREPO-01-14, -67)",
                    ids.len()
                ));
            }
            let mut seen: BTreeSet<String> = BTreeSet::new();
            let mut role_keys: Vec<String> = Vec::with_capacity(ids.len());
            for id in ids {
                let id = id
                    .as_str()
                    .ok_or_else(|| format!("role {role_name:?} has a non-string key id"))?;
                if !text::is_keyid(id) {
                    return Err(format!(
                        "role {role_name:?} names {id:?}, not a 16-hex keyid (MODREPO-01-67)"
                    ));
                }
                if !keys.contains_key(id) {
                    return Err(format!(
                        "role {role_name:?} names {id:?}, which is not in \"keys\" \
                         (MODREPO-01-14)"
                    ));
                }
                if !seen.insert(id.to_string()) {
                    return Err(format!(
                        "role {role_name:?} names {id:?} twice (MODREPO-01-13)"
                    ));
                }
                role_keys.push(id.to_string());
            }
            let threshold = role_object
                .get("threshold")
                .and_then(serde_json::Value::as_u64)
                .ok_or_else(|| format!("role {role_name:?} has no whole-number \"threshold\""))?;
            if threshold < 1 || threshold > role_keys.len() as u64 {
                return Err(format!(
                    "role {role_name:?} has threshold {threshold}; it is 1..={} \
                     (MODREPO-01-14)",
                    role_keys.len()
                ));
            }
            roles.insert(
                role_name.clone(),
                Role {
                    keys: role_keys,
                    threshold: threshold as usize,
                },
            );
        }
        for required in ["root", "index"] {
            if !roles.contains_key(required) {
                return Err(format!("the root has no {required:?} role (MODREPO-01-13)"));
            }
        }
        let mirrors = match object.get("mirrors") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(serde_json::Value::Array(items)) => {
                if items.len() > MAX_MIRRORS {
                    return Err(format!(
                        "{} mirrors; the maximum is {MAX_MIRRORS} (MODREPO-01-16, -68)",
                        items.len()
                    ));
                }
                let mut out = Vec::with_capacity(items.len());
                for item in items {
                    let url = item
                        .as_str()
                        .ok_or_else(|| "a mirror is not a string".to_string())?;
                    if !text::is_repo_url(url) {
                        return Err(format!(
                            "mirror {url:?} is not an absolute https URL of at most 2048 bytes \
                             (MODREPO-01-16, -49)"
                        ));
                    }
                    out.push(url.to_string());
                }
                out
            }
            Some(other) => return Err(format!("\"mirrors\" must be an array, got {other}")),
        };
        Ok(RootDoc {
            repo,
            name,
            game,
            version,
            expires,
            keys,
            roles,
            mirrors,
            raw: bytes.to_vec(),
        })
    }

    /// The SHA-256 of the exact root bytes, 64 lower-case hex digits (MODREPO-01-36, -99).
    pub fn fingerprint(&self) -> String {
        text::sha256_hex(&self.raw)
    }

    /// One role, when the root names it.
    pub fn role(&self, name: &str) -> Option<&Role> {
        self.roles.get(name)
    }

    /// The role's keys as `(keyid, PublicKey)` pairs, validated (MODREPO-01-11).
    pub fn role_keys(&self, name: &str) -> Result<Vec<(String, PublicKey)>, String> {
        let role = self
            .role(name)
            .ok_or_else(|| format!("the root has no {name:?} role"))?;
        let mut out = Vec::with_capacity(role.keys.len());
        for keyid in &role.keys {
            let key = self
                .keys
                .get(keyid)
                .ok_or_else(|| format!("role {name:?} names {keyid:?}, not in \"keys\""))?;
            out.push((keyid.clone(), minisig::public_key(key)?));
        }
        Ok(out)
    }

    /// The role's threshold.
    pub fn threshold(&self, name: &str) -> Result<usize, String> {
        self.role(name)
            .map(|role| role.threshold)
            .ok_or_else(|| format!("the root has no {name:?} role"))
    }

    /// Whether the root has expired against `today` (MODREPO-01-15): a chain update is
    /// refused, the last verified root stays.
    pub fn expired(&self, today: Date) -> bool {
        self.expires.is_before(today)
    }

    /// A pinned root verifies itself: its `.minisig` carries its own root role's threshold
    /// (MODREPO-01-18).
    pub fn verify_self(&self, signatures: &SignatureSet, today: Date) -> Result<(), String> {
        if self.expired(today) {
            return Err(format!(
                "the root expired on {} (MODREPO-01-15)",
                self.expires.to_text()
            ));
        }
        let keys = self.role_keys("root")?;
        let threshold = self.threshold("root")?;
        signatures.verify_threshold(&keys, &self.raw, threshold)?;
        Ok(())
    }

    /// `self` (version `n`) accepts `next` (version `n+1`): the next document is signed by
    /// the threshold of both the old and the new root keys, names the same repo and the
    /// next version (MODREPO-01-10, -18).
    pub fn verify_successor(
        &self,
        next: &RootDoc,
        signatures: &SignatureSet,
        today: Date,
    ) -> Result<(), String> {
        if next.repo != self.repo {
            return Err(format!(
                "root version {} names repo {:?}, the pinned root {:?} (MODREPO-01-10)",
                next.version, next.repo, self.repo
            ));
        }
        if next.version != self.version.saturating_add(1) {
            return Err(format!(
                "root version {} follows version {}; the chain is n+1 (MODREPO-01-10)",
                next.version, self.version
            ));
        }
        if next.expired(today) {
            return Err(format!(
                "root version {} expired on {} (MODREPO-01-15)",
                next.version,
                next.expires.to_text()
            ));
        }
        let old_keys = self.role_keys("root")?;
        let old_threshold = self.threshold("root")?;
        signatures.verify_threshold(&old_keys, next.bytes(), old_threshold)?;
        let new_keys = next.role_keys("root")?;
        let new_threshold = next.threshold("root")?;
        signatures.verify_threshold(&new_keys, next.bytes(), new_threshold)?;
        Ok(())
    }

    /// The verified root's `index` role keys and threshold (MODREPO-01-92).
    pub fn index_role(&self) -> Result<(Vec<(String, PublicKey)>, usize), String> {
        Ok((self.role_keys("index")?, self.threshold("index")?))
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

    fn root_json(version: u64, mirrors: &str) -> String {
        format!(
            r#"{{ "format": "{ROOT_FORMAT}", "repo": "demo", "name": "Demo mods", "game": "sf1",
                 "version": {version}, "expires": "2030-01-01",
                 "keys": {{ "{k1}": "{v1}", "{k2}": "{v2}" }},
                 "roles": {{ "root": {{ "keys": ["{k1}"], "threshold": 1 }},
                            "index": {{ "keys": ["{k2}"], "threshold": 1 }} }},
                 "mirrors": [{mirrors}] }}"#,
            k1 = keyid_of(1),
            v1 = key(1),
            k2 = keyid_of(2),
            v2 = key(2),
        )
    }

    /// MODREPO-01-09, -11: the shape parses, the fingerprint is the bytes' SHA-256, and a
    /// keyid that disagrees with its key is a bad document.
    #[test]
    fn root_parses_and_fingerprints_its_bytes() {
        let text = root_json(3, "");
        let root = RootDoc::parse(text.as_bytes()).unwrap();
        assert_eq!(root.version, 3);
        assert_eq!(root.repo, "demo");
        assert_eq!(root.fingerprint(), text::sha256_hex(text.as_bytes()));
        assert_eq!(root.mirrors, Vec::<String>::new());
        let bad = text.replace(&keyid_of(1), &keyid_of(9));
        let err = RootDoc::parse(bad.as_bytes()).unwrap_err();
        assert!(err.contains("MODREPO-01-11"), "{err}");
    }

    /// MODREPO-01-13, -14: root and index are required; a duplicate id, a threshold of 0
    /// and a threshold above the key count are bad documents.
    #[test]
    fn role_thresholds_are_checked() {
        let base = root_json(1, "");
        let threshold_zero = base.replace("\"threshold\": 1 }", "\"threshold\": 0 }");
        assert!(RootDoc::parse(threshold_zero.as_bytes()).is_err());
        let threshold_high = base.replace("\"threshold\": 1 }", "\"threshold\": 2 }");
        assert!(RootDoc::parse(threshold_high.as_bytes()).is_err());
        let dup = {
            let id = keyid_of(2);
            base.replace(
                &format!("\"keys\": [\"{id}\"]"),
                &format!("\"keys\": [\"{id}\", \"{id}\"]"),
            )
        };
        // The root role has one key, the index role two identical ones.
        assert!(RootDoc::parse(dup.as_bytes()).is_err());
        let missing_index = base.replace("\"index\"", "\"other\"");
        assert!(RootDoc::parse(missing_index.as_bytes()).is_err());
    }

    /// MODREPO-01-16: mirrors are https URLs, at most 8.
    #[test]
    fn mirrors_are_bounded_https_urls() {
        assert!(
            RootDoc::parse(root_json(1, "\"https://mirror.example/index/\"").as_bytes()).is_ok()
        );
        assert!(RootDoc::parse(root_json(1, "\"http://mirror.example/\"").as_bytes()).is_err());
        assert!(RootDoc::parse(root_json(1, "\"ftp://mirror.example/\"").as_bytes()).is_err());
        let nine: Vec<String> = (0..9)
            .map(|i| format!("\"https://m{i}.example/\""))
            .collect();
        assert!(RootDoc::parse(root_json(1, &nine.join(",")).as_bytes()).is_err());
    }

    /// MODREPO-01-10, -18: the chain is n+1, same repo, with both thresholds.
    #[test]
    fn successor_rules() {
        let root = RootDoc::parse(root_json(1, "").as_bytes()).unwrap();
        let today = Date::parse("2026-12-20").unwrap();
        let next = RootDoc::parse(root_json(2, "").as_bytes()).unwrap();
        let no_signatures = SignatureSet::for_test(Vec::new());
        let skip = RootDoc::parse(root_json(3, "").as_bytes()).unwrap();
        let err = root
            .verify_successor(&skip, &no_signatures, today)
            .unwrap_err();
        assert!(err.contains("MODREPO-01-10"), "{err}");
        let other_repo =
            RootDoc::parse(root_json(2, "").replace("\"demo\"", "\"other\"").as_bytes()).unwrap();
        let err = root
            .verify_successor(&other_repo, &no_signatures, today)
            .unwrap_err();
        assert!(err.contains("names repo"), "{err}");
        let err = root
            .verify_successor(&next, &no_signatures, today)
            .unwrap_err();
        assert!(err.contains("signatures verify"), "{err}");
    }
}
