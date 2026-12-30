// SPDX-License-Identifier: GPL-3.0-or-later
//! The default repository's compiled-in root (MODREPO-01-19). **Ours**: the original has no
//! mod repository.
//!
//! The first root of the default repository ships inside the setup as public keys only; a
//! setup release may carry a newer pinned root. Until the L6 key ceremony the placeholder
//! here is a **test key**: its public half is a well-formed minisign key and no secret key
//! exists for it, so nothing signed by it can ever verify. A release build must not carry
//! it - the ceremony replaces [`PLACEHOLDER_KEY`] (and the whole document) before a release
//! ships. Tests build their own fixture root with a throwaway keypair instead.

use crate::root::RootDoc;

/// The default repository's plain id (MODREPO-01-09).
pub const DEFAULT_REPO_ID: &str = "openforce-community";
/// The placeholder test key (MODREPO-01-19): replace at the L6 ceremony.
pub const PLACEHOLDER_KEY: &str = "RWRPRk1PRFJQMaqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqqq";
/// The placeholder key's id (the hex of its decoded bytes 2..10).
pub const PLACEHOLDER_KEYID: &str = "4f464d4f44525031";

/// The default root document's text, version 1: one root key and one index key (the
/// placeholder), expires far enough out for the placeholder to stay valid, no mirrors.
pub fn default_root_json() -> String {
    format!(
        r#"{{
  "format": "{}",
  "repo": "{DEFAULT_REPO_ID}",
  "name": "OpenForce community mods",
  "game": "sf1",
  "version": 1,
  "expires": "2040-01-01",
  "keys": {{
    "{PLACEHOLDER_KEYID}": "{PLACEHOLDER_KEY}"
  }},
  "roles": {{
    "root": {{ "keys": ["{PLACEHOLDER_KEYID}"], "threshold": 1 }},
    "index": {{ "keys": ["{PLACEHOLDER_KEYID}"], "threshold": 1 }}
  }},
  "mirrors": []
}}
"#,
        crate::root::ROOT_FORMAT
    )
}

/// The parsed default root.
pub fn default_root() -> Result<RootDoc, String> {
    RootDoc::parse(default_root_json().as_bytes())
}

/// Whether a root still carries the placeholder test key (the L6 ceremony replaces it).
pub fn is_placeholder(root: &RootDoc) -> bool {
    root.keys.values().any(|key| key == PLACEHOLDER_KEY)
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

    /// MODREPO-01-19: the placeholder root parses as a root and is marked as a placeholder.
    #[test]
    fn the_placeholder_root_parses() {
        let root = default_root().unwrap();
        assert_eq!(root.repo, DEFAULT_REPO_ID);
        assert_eq!(root.version, 1);
        assert!(is_placeholder(&root));
        assert_eq!(
            crate::minisig::keyid(PLACEHOLDER_KEY).unwrap(),
            PLACEHOLDER_KEYID
        );
        assert_eq!(root.role("root").unwrap().threshold, 1);
        assert_eq!(root.role("index").unwrap().threshold, 1);
    }
}
