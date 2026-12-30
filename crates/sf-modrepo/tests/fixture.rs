// SPDX-License-Identifier: GPL-3.0-or-later
//! A signed fixture repository on `LocalServer`: a throwaway root key, index key and author
//! key (generated per test, never a real one), a compiled-style root document, one campaign
//! mod with a real `.ofpak` package, and the trust store that pins it. Everything the
//! refresh/download/install tests read is built here through the crate's own formats.

#![allow(
    dead_code,
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing
)]

use minisign::{KeyAlgorithm, KeyPair};
use sf_fetch::testkit::LocalServer;
use sf_modrepo::index::{CompatHint, IndexDoc, ModEntry, Release, SetupReq, PACKAGE_SCHEMA};
use sf_modrepo::root::RootDoc;
use sf_modrepo::trust::{TrustStore, TrustedRepo};
use sf_modrepo::{minisig, text};
use std::path::PathBuf;

/// A throwaway minisign key, generated for this test run (never a real key).
pub struct TestKey {
    pub pair: KeyPair,
}

impl TestKey {
    /// A fresh Ed25519 key.
    pub fn generate() -> TestKey {
        TestKey {
            pair: KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519)
                .expect("generate a test key"),
        }
    }

    /// The bare base64 public key (the form root.json lists).
    pub fn base64(&self) -> String {
        self.pair.pk.to_base64()
    }

    /// The 16-hex key id.
    pub fn keyid(&self) -> String {
        minisig::keyid(&self.base64()).expect("a generated key has an id")
    }

    /// A signature box over `data`.
    pub fn sign(&self, data: &[u8]) -> String {
        minisign::sign(
            None,
            &self.pair.sk,
            data,
            Some("trusted comment: openforce test"),
            Some("untrusted comment: openforce test"),
        )
        .expect("sign")
        .into_string()
    }
}

/// One built release: its package bytes and index entry.
pub struct FixtureRelease {
    pub version: String,
    pub package: Vec<u8>,
    pub sha256: String,
    pub mod_hash: String,
    pub release: Release,
}

/// The fixture repository, served over loopback HTTP.
pub struct FixtureRepo {
    pub server: LocalServer,
    /// The repository base URL, with the trailing slash.
    pub base: String,
    pub root_key: TestKey,
    pub index_key: TestKey,
    pub author_key: TestKey,
    pub root_text: String,
    pub root: RootDoc,
    pub index: IndexDoc,
    pub index_text: String,
    pub index_sig: String,
    pub releases: Vec<FixtureRelease>,
}

/// A scratch folder, empty at the start.
pub fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sfmodrepo-it-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create the scratch dir");
    dir
}

impl FixtureRepo {
    /// Build the repository: two releases of one campaign mod, signed by the author key,
    /// in an index signed by the index key, under a root signed by the root key.
    pub fn build() -> FixtureRepo {
        let root_key = TestKey::generate();
        let index_key = TestKey::generate();
        let author_key = TestKey::generate();
        let server = LocalServer::in_memory().expect("start the local server");
        let base = format!("http://{}/", server.addr());

        let root_text = serde_json::to_string_pretty(&serde_json::json!({
            "format": sf_modrepo::root::ROOT_FORMAT,
            "repo": "demo",
            "name": "Demo mods",
            "game": "sf1",
            "version": 1,
            "expires": "2040-01-01",
            "keys": {
                root_key.keyid(): root_key.base64(),
                index_key.keyid(): index_key.base64(),
            },
            "roles": {
                "root": { "keys": [root_key.keyid()], "threshold": 1 },
                "index": { "keys": [index_key.keyid()], "threshold": 1 },
            },
            "mirrors": [],
        }))
        .expect("root json");
        let root = RootDoc::parse(root_text.as_bytes()).expect("the fixture root parses");
        let root_sig = root_key.sign(root_text.as_bytes());
        server.add_file("root.json", root_text.clone().into_bytes());
        server.add_file("root.json.minisig", root_sig.into_bytes());

        let mut releases: Vec<FixtureRelease> = Vec::new();
        for version in ["1.0.0", "1.1.0"] {
            let files = vec![
                (
                    "sfmod.json".to_string(),
                    format!(
                        r#"{{"id":"demo","name":"Demo campaign","version":"{version}","kind":"campaign"}}"#
                    )
                    .into_bytes(),
                ),
                (
                    "sfsf/campaigns/demo.json".to_string(),
                    format!(r#"{{"name":"Demo {version}"}}"#).into_bytes(),
                ),
            ];
            let package = sf_mod::package::build("demo", version, None, files.clone())
                .expect("build the package");
            let sha256 = text::sha256_hex(&package);
            let mod_hash = sf_mod::package::stream_hash(&files);
            let size = package.len() as u64;
            let name = format!("demo-{version}.ofpak");
            server.add_file(&name, package.clone());
            let mut release = Release {
                version: sf_mod::ModVersion::parse(version).expect("version"),
                size,
                sha256: sha256.clone(),
                mod_hash: mod_hash.clone(),
                parts: Vec::new(),
                urls: vec![format!("{base}{name}")],
                signature: String::new(),
                requires_openforce: SetupReq::Any,
                requires_package: PACKAGE_SCHEMA.to_string(),
                depends: Vec::new(),
                conflicts: Vec::new(),
                load_after: Vec::new(),
                published: text::Date::parse("2026-12-01").expect("date"),
                yanked: None,
                changelog: None,
                compat: Some(CompatHint {
                    verdict: "Compatible".to_string(),
                    checked_with: "openforce test".to_string(),
                }),
                hot: false,
            };
            release.signature = author_key.sign(&release.statement("demo"));
            releases.push(FixtureRelease {
                version: version.to_string(),
                package,
                sha256,
                mod_hash,
                release,
            });
        }
        let index = IndexDoc {
            repo: "demo".to_string(),
            game: "sf1".to_string(),
            serial: 1,
            generated: text::Date::parse("2026-12-19").expect("date"),
            expires: text::Date::parse("2030-01-01").expect("date"),
            mods: vec![ModEntry {
                id: "demo".to_string(),
                name: "Demo campaign".to_string(),
                summary: "A campaign for the tests".to_string(),
                description: "Plain text.".to_string(),
                authors: vec!["Test Author".to_string()],
                licence: "CC0-1.0".to_string(),
                redistributable: true,
                kind: sf_mod::ModKind::Campaign,
                tags: vec!["campaign".to_string()],
                homepage: None,
                author_keys: vec![author_key.keyid()],
                releases: releases.iter().map(|r| r.release.clone()).collect(),
            }],
            key_transfers: Vec::new(),
            revoked_keys: Vec::new(),
        };
        let index_text = index.to_json();
        let index_sig = index_key.sign(index_text.as_bytes());
        server.add_file("index.json", index_text.clone().into_bytes());
        server.add_file("index.json.minisig", index_sig.clone().into_bytes());
        FixtureRepo {
            server,
            base,
            root_key,
            index_key,
            author_key,
            root_text,
            root,
            index,
            index_text,
            index_sig,
            releases,
        }
    }

    /// The release of `version`.
    pub fn release(&self, version: &str) -> &FixtureRelease {
        self.releases
            .iter()
            .find(|r| r.version == version)
            .expect("the fixture has that release")
    }

    /// The trust store pinning this repository (a player-added one, MODREPO-01-99).
    pub fn trust(&self) -> TrustStore {
        TrustStore {
            online_browsing: true,
            check_on_open: false,
            repositories: vec![TrustedRepo {
                id: "demo".to_string(),
                name: Some("Demo mods".to_string()),
                url: self.base.clone(),
                mirrors: Vec::new(),
                root_fingerprint: self.root.fingerprint(),
                enabled: true,
                last_serial: 0,
                revoked_serial: 0,
                last_refresh: None,
                author_pins: Vec::new(),
            }],
        }
    }
}
