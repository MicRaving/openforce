// SPDX-License-Identifier: GPL-3.0-or-later
//! MODREPO on the `sfkit` front: `mods.repo.*` end to end over a signed fixture repository
//! on `LocalServer` (the plan's L2 acceptance: keygen -> sign -> index -> refresh -> search ->
//! install -> update -> pin -> rollback -> remove -> recover).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use minisign::{KeyAlgorithm, KeyPair};
use serde_json::{json, Value};
use sf_fetch::testkit::LocalServer;
use sf_modrepo::index::{CompatHint, IndexDoc, ModEntry, Release, SetupReq, PACKAGE_SCHEMA};
use sf_modrepo::root::RootDoc;
use sf_modrepo::text;
use std::path::{Path, PathBuf};
use std::process::Command;

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sfkit-modrepo-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn sfkit(root: &Path) -> Command {
    let mut command = Command::new(env!("CARGO_BIN_EXE_sfkit"));
    command.current_dir(root);
    command
}

fn call_ok(root: &Path, id: &str, params: &Value) -> Value {
    let out = sfkit(root)
        .args(["command", "call", id, "--params", &params.to_string()])
        .output()
        .expect("run sfkit");
    assert!(
        out.status.success(),
        "{id} failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

struct Key {
    pair: KeyPair,
}

impl Key {
    fn generate() -> Key {
        Key {
            pair: KeyPair::generate_unencrypted_keypair(KeyAlgorithm::Ed25519).unwrap(),
        }
    }

    fn base64(&self) -> String {
        self.pair.pk.to_base64()
    }

    fn sign(&self, data: &[u8]) -> String {
        minisign::sign(
            None,
            &self.pair.sk,
            data,
            Some("trusted comment: openforce test"),
            Some("untrusted comment: openforce test"),
        )
        .unwrap()
        .into_string()
    }
}

#[allow(dead_code)]
struct Fixture {
    server: LocalServer,
    base: String,
    root_key: Key,
    index_key: Key,
    author_key: Key,
    root_text: String,
    root: RootDoc,
    index_text: String,
    index_sig: String,
    v1_sha: String,
    v2_sha: String,
    release1: Release,
    release2: Release,
}

impl Fixture {
    fn build() -> Fixture {
        let root_key = Key::generate();
        let index_key = Key::generate();
        let author_key = Key::generate();
        let server = LocalServer::in_memory().unwrap();
        let base = format!("http://{}/", server.addr());
        let root_text = serde_json::to_string_pretty(&json!({
            "format": sf_modrepo::root::ROOT_FORMAT,
            "repo": "demo",
            "name": "Demo mods",
            "game": "sf1",
            "version": 1,
            "expires": "2040-01-01",
            "keys": {
                sf_modrepo::minisig::keyid(&root_key.base64()).unwrap(): root_key.base64(),
                sf_modrepo::minisig::keyid(&index_key.base64()).unwrap(): index_key.base64(),
            },
            "roles": {
                "root": { "keys": [sf_modrepo::minisig::keyid(&root_key.base64()).unwrap()], "threshold": 1 },
                "index": { "keys": [sf_modrepo::minisig::keyid(&index_key.base64()).unwrap()], "threshold": 1 },
            },
            "mirrors": [],
        }))
        .unwrap();
        let root = RootDoc::parse(root_text.as_bytes()).unwrap();
        server.add_file("root.json", root_text.clone().into_bytes());
        server.add_file(
            "root.json.minisig",
            root_key.sign(root_text.as_bytes()).into_bytes(),
        );

        let mut shas: Vec<String> = Vec::new();
        let mut releases: Vec<Release> = Vec::new();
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
            let package = sf_mod::package::build("demo", version, None, files.clone()).unwrap();
            let sha = text::sha256_hex(&package);
            let mod_hash = sf_mod::package::stream_hash(&files);
            server.add_file(&format!("demo-{version}.ofpak"), package.clone());
            let mut release = Release {
                version: sf_mod::ModVersion::parse(version).unwrap(),
                size: package.len() as u64,
                sha256: sha.clone(),
                mod_hash,
                parts: Vec::new(),
                urls: vec![format!("{base}demo-{version}.ofpak")],
                signature: String::new(),
                requires_openforce: SetupReq::Any,
                requires_package: PACKAGE_SCHEMA.to_string(),
                depends: Vec::new(),
                conflicts: Vec::new(),
                load_after: Vec::new(),
                published: text::Date::parse("2026-12-01").unwrap(),
                yanked: None,
                changelog: None,
                compat: Some(CompatHint {
                    verdict: "Compatible".to_string(),
                    checked_with: "openforce test".to_string(),
                }),
                hot: false,
            };
            release.signature = author_key.sign(&release.statement("demo"));
            releases.push(release);
            shas.push(sha);
        }
        let v2_sha = shas.pop().unwrap();
        let v1_sha = shas.pop().unwrap();
        let release1 = releases.remove(0);
        let release2 = releases.remove(0);
        let mut fixture = Fixture {
            server,
            base,
            root_key,
            index_key,
            author_key,
            root_text,
            root,
            index_text: String::new(),
            index_sig: String::new(),
            v1_sha,
            v2_sha,
            release1,
            release2,
        };
        fixture.publish(1, false);
        fixture
    }

    /// Publish a new index generation (serial `serial`): with `release2` it lists both
    /// releases, without it only the first. Signed by the index key and served.
    fn publish(&mut self, serial: u64, release2: bool) {
        let mut releases = vec![self.release1.clone()];
        if release2 {
            releases.push(self.release2.clone());
        }
        let index = IndexDoc {
            repo: "demo".to_string(),
            game: "sf1".to_string(),
            serial,
            generated: text::Date::parse("2026-12-19").unwrap(),
            expires: text::Date::parse("2030-01-01").unwrap(),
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
                author_keys: vec![sf_modrepo::minisig::keyid(&self.author_key.base64()).unwrap()],
                releases,
            }],
            key_transfers: Vec::new(),
            revoked_keys: Vec::new(),
        };
        self.index_text = index.to_json();
        self.index_sig = self.index_key.sign(self.index_text.as_bytes());
        self.server
            .add_file("index.json", self.index_text.clone().into_bytes());
        self.server
            .add_file("index.json.minisig", self.index_sig.clone().into_bytes());
    }
}

/// MODREPO-01-101..-104: keygen writes a key pair, sign appends a box, verify checks it.
#[test]
fn keygen_sign_and_verify() {
    let root = scratch("keys");
    std::fs::write(root.join("data.txt"), b"hello").unwrap();
    let keys = call_ok(&root, "mods.repo.keygen", &json!({ "name": "author" }));
    assert!(Path::new(keys["public"].as_str().unwrap()).is_file());
    assert!(Path::new(keys["secret"].as_str().unwrap()).is_file());
    let signed = call_ok(
        &root,
        "mods.repo.sign",
        &json!({ "file": "data.txt", "key": keys["secret"], "out": "data.txt.minisig" }),
    );
    assert_eq!(signed["keyid"], keys["keyid"]);
    let verified = call_ok(
        &root,
        "mods.repo.verify",
        &json!({ "file": "data.txt", "sig": "data.txt.minisig", "public": keys["public"] }),
    );
    assert_eq!(verified["verified"], json!(true));
    // A changed file no longer verifies.
    std::fs::write(root.join("data.txt"), b"changed").unwrap();
    let verified = call_ok(
        &root,
        "mods.repo.verify",
        &json!({ "file": "data.txt", "sig": "data.txt.minisig", "public": keys["public"] }),
    );
    assert_eq!(verified["verified"], json!(false));
    let _ = std::fs::remove_dir_all(&root);
}

/// The L2 acceptance: add, refresh, search, install, a new index generation, update,
/// pin, rollback, remove and recover over the signed fixture on `LocalServer`.
#[test]
fn the_repository_flow_end_to_end() {
    let mut fixture = Fixture::build();
    let root = scratch("flow");
    let mount = root.to_string_lossy().into_owned();
    let common = json!({ "mount": mount, "loopback": true });

    // Add the repository (its root is fetched, self-verified and pinned).
    let added = call_ok(
        &root,
        "mods.repo.repo-add",
        &json!({ "url": fixture.base, "mount": mount, "loopback": true }),
    );
    assert_eq!(added["repo"], "demo");
    assert_eq!(added["fingerprint"], fixture.root.fingerprint());

    // Refresh: the index is verified and stored.
    let refreshed = call_ok(&root, "mods.repo.refresh", &common);
    assert_eq!(refreshed["refreshed"][0]["serial"], 1);
    assert_eq!(refreshed["failed"], json!([]));

    // Search the stored index.
    let found = call_ok(
        &root,
        "mods.repo.search",
        &json!({ "mount": mount, "query": "demo" }),
    );
    assert_eq!(found["total"], 1);
    assert_eq!(found["mods"][0]["latest"], "1.0.0");

    // Install: the first key is pinned only with accept_key.
    let refused = sfkit(&root)
        .args([
            "command",
            "call",
            "mods.repo.install",
            "--params",
            &json!({
                "ids": ["demo"], "mount": mount, "loopback": true,
                "author_key": fixture.author_key.base64(),
            })
            .to_string(),
        ])
        .output()
        .unwrap();
    assert!(
        !refused.status.success(),
        "a first key needs a confirmation"
    );
    let installed = call_ok(
        &root,
        "mods.repo.install",
        &json!({
            "ids": ["demo"], "mount": mount, "loopback": true,
            "author_key": fixture.author_key.base64(), "accept_key": true,
        }),
    );
    assert_eq!(installed["mode"], "applied");
    assert!(root.join("mods").join("demo.ofpak").is_file());
    let list = sf_mod::LoadList::load(&root).unwrap().unwrap();
    assert_eq!(list.entries[0].id, "demo");
    assert_eq!(list.entries[0].path, "mods/demo.ofpak");
    let state = sf_mod::RepoState::load(&root).unwrap();
    assert_eq!(state.get("demo").unwrap().version.to_string(), "1.0.0");
    assert!(state.get("demo").unwrap().author_key.is_some());

    // A new index generation adds 1.1.0; refresh and update.
    fixture.publish(2, true);
    call_ok(&root, "mods.repo.refresh", &common);
    let updated = call_ok(
        &root,
        "mods.repo.update",
        &json!({ "mount": mount, "loopback": true }),
    );
    assert_eq!(updated["mode"], "applied");
    let state = sf_mod::RepoState::load(&root).unwrap();
    let row = state.get("demo").unwrap();
    assert_eq!(row.version.to_string(), "1.1.0");
    assert_eq!(row.previous.as_ref().unwrap().version.to_string(), "1.0.0");

    // Pin, then roll back to the previous version (D17 keeps one).
    call_ok(
        &root,
        "mods.repo.pin",
        &json!({ "id": "demo", "mount": mount, "pinned": true }),
    );
    assert!(
        sf_mod::RepoState::load(&root)
            .unwrap()
            .get("demo")
            .unwrap()
            .pinned
    );
    let rolled = call_ok(
        &root,
        "mods.repo.rollback",
        &json!({ "id": "demo", "mount": mount }),
    );
    assert!(rolled["message"].as_str().unwrap().contains("1.0.0"));
    let state = sf_mod::RepoState::load(&root).unwrap();
    assert_eq!(state.get("demo").unwrap().version.to_string(), "1.0.0");
    assert!(
        state.get("demo").unwrap().pinned,
        "the pin survives a rollback"
    );

    // Remove (the package goes to its rollback slot), then recover (nothing to undo).
    let removed = call_ok(
        &root,
        "mods.repo.remove",
        &json!({ "ids": ["demo"], "mount": mount }),
    );
    assert_eq!(removed["mode"], "applied");
    assert!(!root.join("mods").join("demo.ofpak").is_file());
    let recovered = call_ok(&root, "mods.repo.recover", &json!({ "mount": mount }));
    assert_eq!(recovered["found"], false);

    // The repository list still names the repository.
    let listed = call_ok(&root, "mods.repo.repo-list", &json!({ "mount": mount }));
    assert_eq!(listed["repositories"][0]["id"], "demo");
    let _ = std::fs::remove_dir_all(&root);
}

/// MODREPO-01-18, -92: the root/index verify command accepts the stored generation and
/// names a tampered index.
#[test]
fn root_verify_checks_the_stored_generation() {
    let fixture = Fixture::build();
    let root = scratch("rootverify");
    let mount = root.to_string_lossy().into_owned();
    call_ok(
        &root,
        "mods.repo.repo-add",
        &json!({ "url": fixture.base, "mount": mount, "loopback": true }),
    );
    call_ok(
        &root,
        "mods.repo.refresh",
        &json!({ "mount": mount, "loopback": true }),
    );
    let repo_dir = root.join(".repo");
    let report = call_ok(
        &root,
        "mods.repo.root-verify",
        &json!({ "dir": mount, "repo": "demo" }),
    );
    assert_eq!(report["index"]["serial"], 1);
    // A tampered stored index fails the signature check.
    let index_path = repo_dir.join("indexes").join("demo").join("index.json");
    let tampered = std::fs::read_to_string(&index_path)
        .unwrap()
        .replace("\"serial\": 1", "\"serial\": 2");
    std::fs::write(&index_path, tampered).unwrap();
    let out = sfkit(&root)
        .args([
            "command",
            "call",
            "mods.repo.root-verify",
            "--params",
            &json!({ "dir": mount, "repo": "demo" }).to_string(),
        ])
        .output()
        .unwrap();
    assert!(!out.status.success());
    let _ = std::fs::remove_dir_all(&root);
}
