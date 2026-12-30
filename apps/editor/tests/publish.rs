// SPDX-License-Identifier: GPL-3.0-or-later
//! MODREPO lane L6: the editor's Publish step and the index pipeline's local dry run.
//!
//! * `release_record_is_accepted_by_sfkit_index_check...`: the editor's author key, release record
//!   and signatures (key -> sign -> release.json) pass `sfkit mods.repo index-check`,
//!   `mods.repo verify` and `verify.package`; the originals check refuses a fixture original.
//! * `the_index_pipeline_dry_run_yields_a_signed_index_refresh_accepts`: a temp git repository
//!   with a test root and index key, the package served from `LocalServer`, the issue form ->
//!   `convert_issue.py` -> `build_index.py` -> a signed `public/index.json` that
//!   `sfkit mods.repo refresh` accepts through the same loopback.
//! * `editor_links_no_network_crate`: `cargo metadata` shows no HTTP/TLS crate or
//!   `sf-fetch`/`sf-modrepo` in the editor's shipped dependency graph, and no editor source file
//!   names a socket or client.
//!
//! Test keys only (generated here, never committed); no GitHub repository, org or secret.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[path = "../src/package/publish.rs"]
#[allow(dead_code)]
mod editor_publish;

use editor_publish::{create_author_key, publish_release, sha256_hex, PublishRequest};
use serde_json::{json, Value};
use sf_fetch::testkit::LocalServer;
use std::path::{Path, PathBuf};
use std::process::Command as Process;

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("editor-l6-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn workspace() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn tool(name: &str) -> PathBuf {
    workspace().join("tools").join("modindex").join(name)
}

/// The mod index pipeline is not part of the public source tree; its steps need the folder.
fn index_pipeline_is_here() -> bool {
    let here = workspace().join("tools").join("modindex").is_dir();
    if !here {
        println!("skip: no tools/modindex in this tree");
    }
    here
}

fn sfkit_binary() -> PathBuf {
    if let Some(explicit) = std::env::var_os("SFKIT") {
        return PathBuf::from(explicit);
    }
    // Always build sfkit fresh unless SFKIT names one (PUBLISH-STALE-SFKIT): a binary found in
    // another worktree's target directory can be older than this branch's sfkit sources, and a
    // stale release record or index check would then pass against the wrong code.
    let cargo = std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into());
    let status = Process::new(cargo)
        .args(["build", "-p", "sfkit", "--bin", "sfkit"])
        .current_dir(workspace())
        .status()
        .expect("run cargo build -p sfkit");
    assert!(status.success(), "cargo build -p sfkit failed");
    // The fresh binary: the test's own profile directory, then the caller's CARGO_TARGET_DIR.
    // Never another worktree's target.
    let exe = std::env::current_exe().unwrap();
    if let Some(profile_dir) = exe.parent().and_then(Path::parent) {
        for name in ["sfkit.exe", "sfkit"] {
            let candidate = profile_dir.join(name);
            if candidate.is_file() {
                return candidate;
            }
        }
    }
    if let Some(target) = std::env::var_os("CARGO_TARGET_DIR") {
        let target = PathBuf::from(target);
        for profile in ["debug", "release"] {
            for name in ["sfkit.exe", "sfkit"] {
                let candidate = target.join(profile).join(name);
                if candidate.is_file() {
                    return candidate;
                }
            }
        }
    }
    panic!("sfkit binary not found after cargo build -p sfkit");
}

fn sfkit_call(sfkit: &Path, cwd: &Path, command: &str, params: &Value) -> Value {
    let out = Process::new(sfkit)
        .args(["command", "call", command, "--params", &params.to_string()])
        .current_dir(cwd)
        .output()
        .unwrap_or_else(|e| panic!("run sfkit {command}: {e}"));
    assert!(
        out.status.success(),
        "sfkit {command} failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap()
}

fn run_python(script: &Path, args: &[&str], cwd: &Path) -> std::process::Output {
    let mut candidates: Vec<PathBuf> = Vec::new();
    if let Some(python) = std::env::var_os("PYTHON") {
        candidates.push(PathBuf::from(python));
    }
    candidates.push(PathBuf::from("python"));
    // On Windows `python` is often the Store app-execution alias, which CreateProcess refuses
    // with "Access is denied"; the real interpreter sits beside the alias in WindowsApps.
    #[cfg(windows)]
    {
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            let apps = PathBuf::from(local).join("Microsoft").join("WindowsApps");
            if let Ok(entries) = std::fs::read_dir(&apps) {
                for entry in entries.flatten() {
                    let dir = entry.path();
                    if dir.is_dir()
                        && entry
                            .file_name()
                            .to_string_lossy()
                            .starts_with("PythonSoftwareFoundation.Python")
                    {
                        let exe = dir.join("python.exe");
                        if exe.is_file() {
                            candidates.push(exe);
                        }
                    }
                }
            }
        }
    }
    for python in &candidates {
        if let Ok(out) = Process::new(python)
            .arg(script)
            .args(args)
            .current_dir(cwd)
            .output()
        {
            return out;
        }
    }
    panic!(
        "no python interpreter could be started for {}",
        script.display()
    );
}

fn sample_package(root: &Path, id: &str, version: &str, extra: &[(&str, &[u8])]) -> PathBuf {
    let mut files: Vec<(String, Vec<u8>)> = vec![
        (
            "sfmod.json".to_string(),
            format!(r#"{{"id":"{id}","name":"Demo","version":"{version}","kind":"campaign"}}"#)
                .into_bytes(),
        ),
        (
            "sfsf/campaigns/demo.json".to_string(),
            br#"{"name":"Demo campaign"}"#.to_vec(),
        ),
        (
            "data/2026.json".to_string(),
            br#"{"chunk":2026,"rows":[{"key":1,"fields":{}}]}"#.to_vec(),
        ),
    ];
    for (rel, bytes) in extra {
        files.push((rel.to_string(), bytes.to_vec()));
    }
    let package = sf_mod::package::build(id, version, None, files).expect("build");
    let path = root.join(format!("{id}-{version}.ofpak"));
    std::fs::write(&path, package).expect("write");
    path
}

fn request(root: &Path, package: &Path, key: &Path, public_url: &str) -> PublishRequest {
    PublishRequest {
        mod_dir: root.join("mod"),
        package: package.to_path_buf(),
        out_dir: root.join("out"),
        id: "demo".to_string(),
        version: "1.0.0".to_string(),
        name: "Demo campaign".to_string(),
        summary: "A campaign for the tests".to_string(),
        description: "Plain text.".to_string(),
        authors: "Test Author".to_string(),
        licence: "CC-BY-4.0".to_string(),
        redistributable: true,
        kind: "campaign".to_string(),
        tags: "campaign".to_string(),
        homepage: String::new(),
        urls: vec![public_url.to_string()],
        requires_openforce: "*".to_string(),
        changelog: String::new(),
        key: key.to_path_buf(),
        password: Some("author-pw".to_string()),
        originals: None,
        converted: None,
    }
}

/// The editor's shipped graph: no HTTP/TLS crate and no sf-fetch/sf-modrepo, and no source file
/// names a socket or client (D13, plan section 2 "The game stays offline", editor: uploads and
/// network calls nothing).
#[test]
fn editor_links_no_network_crate() {
    let root = workspace();
    // Not `--offline`: the graph names the crates of every system, and a fresh machine has fetched
    // only its own.
    let out = Process::new(std::env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .args([
            "metadata",
            "--format-version",
            "1",
            "--locked",
            "--manifest-path",
        ])
        .arg(root.join("Cargo.toml"))
        .output()
        .expect("run cargo metadata");
    assert!(
        out.status.success(),
        "cargo metadata failed: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let meta: Value = serde_json::from_slice(&out.stdout).expect("metadata JSON");
    let packages = meta["packages"].as_array().expect("packages");
    let name_of = |id: &str| -> String {
        packages
            .iter()
            .find(|p| p["id"].as_str() == Some(id))
            .and_then(|p| p["name"].as_str())
            .unwrap_or_default()
            .to_string()
    };
    let editor_id = packages
        .iter()
        .find(|p| p["name"].as_str() == Some("editor"))
        .and_then(|p| p["id"].as_str())
        .expect("editor package")
        .to_string();
    let nodes = meta["resolve"]["nodes"].as_array().expect("resolve nodes");
    let mut stack = vec![editor_id];
    let mut seen: Vec<String> = Vec::new();
    while let Some(id) = stack.pop() {
        if seen.contains(&id) {
            continue;
        }
        seen.push(id.clone());
        let Some(node) = nodes.iter().find(|n| n["id"].as_str() == Some(id.as_str())) else {
            continue;
        };
        for dep in node["deps"].as_array().into_iter().flatten() {
            let kind = dep["dep_kinds"]
                .as_array()
                .and_then(|kinds| kinds.first())
                .and_then(|k| k["kind"].as_str());
            // Only normal (shipped) edges: dev-dependencies never enter the binary.
            if kind.is_some() && kind != Some("normal") {
                continue;
            }
            if let Some(dep_id) = dep["pkg"].as_str() {
                stack.push(dep_id.to_string());
            }
        }
    }
    let denied = [
        "sf-fetch",
        "sf-fetch",
        "sf-modrepo",
        "ureq",
        "rustls",
        "native-tls",
        "reqwest",
        "hyper",
        "curl",
    ];
    for id in &seen {
        let name = name_of(id);
        assert!(
            !denied.contains(&name.as_str()),
            "the editor links the network crate '{name}' through {id}"
        );
    }
    // No editor source file names a socket or an HTTP client.
    fn scan(dir: &Path, findings: &mut Vec<String>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                scan(&path, findings);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                let text = std::fs::read_to_string(&path).unwrap_or_default();
                // Spelled in pieces so the scan does not trip over its own token list.
                let tokens = [
                    ["std::", "net::"].concat(),
                    ["Tcp", "Stream"].concat(),
                    ["Udp", "Socket"].concat(),
                    ["ur", "eq::"].concat(),
                    ["req", "west"].concat(),
                    ["rust", "ls"].concat(),
                    ["sf_", "fetch"].concat(),
                    ["sf_", "modrepo"].concat(),
                ];
                for token in tokens {
                    if text.contains(&token) {
                        findings.push(format!("{}: names {token}", path.display()));
                    }
                }
            }
        }
    }
    let mut findings = Vec::new();
    scan(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
        &mut findings,
    );
    assert!(findings.is_empty(), "{findings:?}");
}

/// Key -> sign -> release.json accepted by `sfkit mods.repo index-check`; the detached signatures
/// verify; the originals check refuses a fixture original in the editor and in the CI converter.
#[test]
fn release_record_is_accepted_by_sfkit_index_check_and_originals_refuse_a_fixture_original() {
    let root = scratch("release");
    let sfkit = sfkit_binary();
    let publisher = root.join("publisher");
    let key = create_author_key(&publisher, "author-pw").expect("author key");
    let package = sample_package(&root, "demo", "1.0.0", &[]);
    let req = request(
        &root,
        &package,
        &key.secret_path,
        "https://example.com/demo-1.0.0.ofpak",
    );
    let done = publish_release(&req).expect("publish");
    assert_eq!(done.keyid, key.keyid);

    // The detached package signature verifies over the package bytes (sfkit mods.repo.verify).
    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let package_check = sfkit_call(
        &sfkit,
        &work,
        "mods.repo.verify",
        &json!({ "file": package, "sig": done.signature_path, "public": key.public_path }),
    );
    assert_eq!(package_check["verified"], json!(true));
    assert_eq!(package_check["keyid"], json!(key.keyid));
    // And over different bytes it does not.
    std::fs::write(work.join("other.bin"), b"other bytes").unwrap();
    let wrong = sfkit_call(
        &sfkit,
        &work,
        "mods.repo.verify",
        &json!({ "file": "other.bin", "sig": done.signature_path, "public": key.public_path }),
    );
    assert_eq!(wrong["verified"], json!(false));

    // The release record: the mod entry with one release whose signature covers the statement.
    let text = std::fs::read_to_string(&done.release_json).unwrap();
    let record: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(record["id"], "demo");
    assert_eq!(record["licence"], "CC-BY-4.0");
    assert_eq!(record["author_keys"][0], key.keyid);
    let release = &record["releases"][0];
    assert_eq!(release["size"], std::fs::metadata(&package).unwrap().len());
    assert_eq!(release["sha256"], done.sha256);
    let statement =
        editor_publish::release_statement("demo", "1.0.0", done.size, &done.sha256, &done.mod_hash);
    std::fs::write(work.join("statement.txt"), &statement).unwrap();
    std::fs::write(
        work.join("statement.minisig"),
        release["signature"].as_str().unwrap(),
    )
    .unwrap();
    let sig_check = sfkit_call(
        &sfkit,
        &work,
        "mods.repo.verify",
        &json!({
            "file": "statement.txt",
            "sig": "statement.minisig",
            "key": key.public_base64,
        }),
    );
    assert_eq!(sig_check["verified"], json!(true));
    assert_eq!(sig_check["keyid"], json!(key.keyid));

    // "release.json accepted by sfkit mods.repo index-check": wrapped as a one-mod index, the
    // record passes the repository's own parser with no dropped entry.
    let index = json!({
        "format": "openforce.modindex.v1",
        "repo": "openforce-community",
        "game": "sf1",
        "serial": 1,
        "generated": "2026-12-20T10:00:00Z",
        "expires": "2099-01-01",
        "mods": [record],
        "key_transfers": [],
        "revoked_keys": [],
    });
    std::fs::write(
        work.join("index.json"),
        serde_json::to_string_pretty(&index).unwrap(),
    )
    .unwrap();
    let checked = sfkit_call(
        &sfkit,
        &work,
        "mods.repo.index-check",
        &json!({ "index": "index.json" }),
    );
    assert_eq!(checked["mods"], json!(1));
    assert_eq!(checked["releases"], json!(1));
    assert_eq!(checked["notes"], json!([]));
    // The package itself passes verify.package (id and version from the manifest).
    let package_verified = sfkit_call(
        &sfkit,
        &work,
        "verify.package",
        &json!({ "path": package, "out": "verify.json" }),
    );
    assert_eq!(package_verified["status"], json!("ok"));
    assert_eq!(package_verified["packages"][0]["id"], json!("demo"));

    // The originals check refuses a fixture original: the fixture file's hash in originals.sha256,
    // the mod folder carrying a copy under another name blocks publish_release, and the CI converter
    // refuses a package carrying it too.
    let original_bytes = b"ORIGINAL SPELLFORCE GAME FILE FIXTURE";
    let originals_path = root.join("originals.sha256");
    std::fs::write(
        &originals_path,
        format!("{}  texture/fire.dds\n", sha256_hex(original_bytes)),
    )
    .unwrap();
    let mod_dir = root.join("mod");
    std::fs::create_dir_all(mod_dir.join("data")).unwrap();
    std::fs::write(mod_dir.join("data").join("leaked.dds"), original_bytes).unwrap();
    let mut refused_req = request(
        &root,
        &package,
        &key.secret_path,
        "https://example.com/demo-1.0.0.ofpak",
    );
    refused_req.mod_dir = mod_dir.clone();
    refused_req.originals = Some(originals_path.clone());
    let err = publish_release(&refused_req).expect_err("a fixture original is refused");
    assert!(err.contains("originals check"), "{err}");
    assert!(err.contains("data/leaked.dds"), "{err}");

    // The same refusal in the index pipeline: a package with the fixture original is refused by
    // convert_issue.py and no mods/<id>.json is written.
    let leaked_package = sample_package(
        &root,
        "leaked",
        "1.0.0",
        &[("data/leaked.dds", original_bytes)],
    );
    let publisher2 = root.join("publisher2");
    let key2 = create_author_key(&publisher2, "author-pw").expect("key2");
    let mut req2 = request(
        &root,
        &leaked_package,
        &key2.secret_path,
        "https://example.com/leaked-1.0.0.ofpak",
    );
    req2.id = "leaked".to_string();
    req2.out_dir = root.join("out2");
    let done2 = publish_release(&req2).expect("publish leaked fixture");
    let web = root.join("web");
    std::fs::create_dir_all(&web).unwrap();
    std::fs::copy(&leaked_package, web.join("leaked-1.0.0.ofpak")).unwrap();
    let server = LocalServer::serve_dir(&web).unwrap();
    let mut record2: Value =
        serde_json::from_str(&std::fs::read_to_string(&done2.release_json).unwrap()).unwrap();
    record2["releases"][0]["urls"] = json!([server.url("leaked-1.0.0.ofpak")]);
    let issue = format!(
        "### Release record\n\n```json\n{}\n```\n\n### Author public key\n\n{}\n\n### Submission terms\n\n- [X] I have read SUBMISSION-TERMS.md and I agree to them.\n",
        serde_json::to_string_pretty(&record2).unwrap(),
        key2.public_base64
    );
    let issue_path = root.join("issue-leaked.md");
    std::fs::write(&issue_path, issue).unwrap();
    let repo = root.join("repo");
    std::fs::create_dir_all(repo.join("mods")).unwrap();
    std::fs::copy(&originals_path, repo.join("originals.sha256")).unwrap();
    if !index_pipeline_is_here() {
        return;
    }
    let out = run_python(
        &tool("convert_issue.py"),
        &[
            "--issue",
            issue_path.to_str().unwrap(),
            "--repo",
            repo.to_str().unwrap(),
            "--sfkit",
            sfkit.to_str().unwrap(),
            "--loopback",
            "--work",
            work.join("convert-leaked").to_str().unwrap(),
        ],
        &root,
    );
    assert!(
        !out.status.success(),
        "the originals check must refuse the fixture original: {}",
        String::from_utf8_lossy(&out.stdout)
    );
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("originals check"), "{stderr}");
    assert!(stderr.contains("texture/fire.dds"), "{stderr}");
    assert!(!repo.join("mods").join("leaked.json").exists());
    drop(server);
    let _ = std::fs::remove_dir_all(&root);
}

/// The whole index pipeline on a temp git repository: the editor's signed release -> issue form ->
/// `convert_issue.py` (package served from `LocalServer`) -> `build_index.py` (test index key) ->
/// `sfkit mods.repo.repo-add` + `refresh` accepting the signed generation over the loopback.
#[test]
fn the_index_pipeline_dry_run_yields_a_signed_index_refresh_accepts() {
    if !index_pipeline_is_here() {
        return;
    }
    let root = scratch("pipeline");
    let sfkit = sfkit_binary();
    let repo = root.join("index-repo");
    std::fs::create_dir_all(repo.join("mods")).unwrap();
    std::fs::write(
        repo.join("repo.json"),
        serde_json::to_string_pretty(&json!({
            "repo": "openforce-community",
            "name": "OpenForce community mods (dry run)",
            "game": "sf1",
            "expires_days": 90,
            "mirrors": [],
        }))
        .unwrap(),
    )
    .unwrap();
    // The originals list is a hard gate: the maintainer's hash list (hashes only).
    std::fs::write(
        repo.join("originals.sha256"),
        format!("{}  texture/fire.dds\n", "0".repeat(64)),
    )
    .unwrap();

    // The editor side: author key -> signed package -> release record.
    let publisher = root.join("publisher");
    let author_key = create_author_key(&publisher, "author-pw").expect("author key");
    let package = sample_package(&root, "demo", "1.0.0", &[]);
    let done = publish_release(&request(
        &root,
        &package,
        &author_key.secret_path,
        "https://example.com/demo-1.0.0.ofpak",
    ))
    .expect("publish release");
    let record: Value =
        serde_json::from_str(&std::fs::read_to_string(&done.release_json).unwrap()).unwrap();

    // The package host (LocalServer over a directory); the record's URL is pointed at it (the
    // release statement does not cover URLs, so the author signature stays valid).
    let web = root.join("web");
    std::fs::create_dir_all(&web).unwrap();
    std::fs::copy(&package, web.join("demo-1.0.0.ofpak")).unwrap();
    let package_server = LocalServer::serve_dir(&web).unwrap();
    let mut record_for_ci = record.clone();
    record_for_ci["releases"][0]["urls"] = json!([package_server.url("demo-1.0.0.ofpak")]);
    let issue = format!(
        "### Release record\n\n```json\n{}\n```\n\n### Author public key\n\n{}\n\n### Submission terms\n\n- [X] I have read SUBMISSION-TERMS.md and I agree to them.\n",
        serde_json::to_string_pretty(&record_for_ci).unwrap(),
        author_key.public_base64
    );
    let issue_path = root.join("issue.md");
    std::fs::write(&issue_path, issue).unwrap();
    let convert_work = root.join("convert-work");
    let out = run_python(
        &tool("convert_issue.py"),
        &[
            "--issue",
            issue_path.to_str().unwrap(),
            "--repo",
            repo.to_str().unwrap(),
            "--sfkit",
            sfkit.to_str().unwrap(),
            "--loopback",
            "--work",
            convert_work.to_str().unwrap(),
        ],
        &root,
    );
    assert!(
        out.status.success(),
        "convert_issue.py failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let converted: Value = serde_json::from_slice(&out.stdout).unwrap();
    assert_eq!(converted["mod"], "demo");
    assert_eq!(converted["new_mod"], true);
    let mod_json = repo.join("mods").join("demo.json");
    assert!(mod_json.is_file());
    let entry: Value = serde_json::from_str(&std::fs::read_to_string(&mod_json).unwrap()).unwrap();
    assert_eq!(entry["id"], "demo");
    assert_eq!(entry["licence"], "CC-BY-4.0");
    assert_eq!(entry["releases"][0]["version"], "1.0.0");

    // A second, identical update from the same pinned key merges into the same file (no duplicate).
    std::fs::remove_file(&issue_path).unwrap();
    std::fs::write(&issue_path, format!(
        "### Release record\n\n```json\n{}\n```\n\n### Author public key\n\n{}\n\n### Submission terms\n\n- [X] I have read SUBMISSION-TERMS.md and I agree to them.\n",
        serde_json::to_string_pretty(&record_for_ci).unwrap(),
        author_key.public_base64
    ))
    .unwrap();
    let again = run_python(
        &tool("convert_issue.py"),
        &[
            "--issue",
            issue_path.to_str().unwrap(),
            "--repo",
            repo.to_str().unwrap(),
            "--sfkit",
            sfkit.to_str().unwrap(),
            "--loopback",
        ],
        &root,
    );
    assert!(
        again.status.success(),
        "an identical update from the pinned key merges: {}",
        String::from_utf8_lossy(&again.stderr)
    );
    let entry: Value = serde_json::from_str(&std::fs::read_to_string(&mod_json).unwrap()).unwrap();
    assert_eq!(entry["releases"].as_array().unwrap().len(), 1);

    // A temp git repository: the root (test root key, threshold 1) and the index key (test key,
    // password-protected) live beside the mod entries.
    let git = |args: &[&str]| {
        let out = Process::new("git")
            .args(args)
            .current_dir(&repo)
            .output()
            .expect("run git");
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    };
    git(&["init", "-q"]);
    git(&["config", "user.name", "OpenForce lane test"]);
    git(&["config", "user.email", "lane@openforce.invalid"]);

    let index_dir = repo.join("keys");
    let index_key = create_author_key(&index_dir, "index-pw").expect("index key");
    let root_pair =
        minisign::KeyPair::generate_unencrypted_keypair(minisign::KeyAlgorithm::Ed25519)
            .expect("root key");
    let root_public = root_pair.pk.to_base64();
    let root_id = editor_publish::keyid_of(&root_public).unwrap();
    let root_doc = serde_json::to_string_pretty(&json!({
        "format": "openforce.modroot.v1",
        "repo": "openforce-community",
        "name": "OpenForce community mods",
        "game": "sf1",
        "version": 1,
        "expires": "2040-01-01",
        "keys": {
            root_id.clone(): root_public,
            index_key.keyid.clone(): index_key.public_base64.clone(),
        },
        "roles": {
            "root": { "keys": [root_id], "threshold": 1 },
            "index": { "keys": [index_key.keyid.clone()], "threshold": 1 },
        },
        "mirrors": [],
    }))
    .unwrap();
    std::fs::write(repo.join("root.json"), &root_doc).unwrap();
    let root_sig = minisign::sign(
        None,
        &root_pair.sk,
        root_doc.as_bytes(),
        Some("trusted comment: openforce test root"),
        Some("untrusted comment: openforce test root"),
    )
    .unwrap()
    .into_string();
    std::fs::write(repo.join("root.json.minisig"), root_sig).unwrap();
    git(&["add", "-A"]);
    git(&[
        "commit",
        "-q",
        "-m",
        "dry run: mods/demo.json and the test root",
    ]);

    // Build and sign the index generation into public/.
    let public = repo.join("public");
    let out = run_python(
        &tool("build_index.py"),
        &[
            "--repo",
            repo.to_str().unwrap(),
            "--out",
            public.to_str().unwrap(),
            "--sfkit",
            sfkit.to_str().unwrap(),
            "--index-key",
            index_key.secret_path.to_str().unwrap(),
            "--password",
            "index-pw",
            "--serial",
            "1",
            "--generated",
            "2026-12-20T10:00:00Z",
            "--expires",
            "2027-03-20",
        ],
        &root,
    );
    assert!(
        out.status.success(),
        "build_index.py failed: stdout={} stderr={}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    for name in [
        "index.json",
        "index.json.minisig",
        "root.json",
        "root.json.minisig",
    ] {
        assert!(public.join(name).is_file(), "{name} is missing");
    }
    let checked = sfkit_call(
        &sfkit,
        &root,
        "mods.repo.index-check",
        &json!({ "index": public.join("index.json") }),
    );
    assert_eq!(checked["mods"], json!(1));
    assert_eq!(checked["serial"], json!(1));
    assert_eq!(checked["notes"], json!([]));

    // The mirror script's dry run works on the built generation without a remote.
    let mirrors = repo.join("mirrors.json");
    std::fs::write(
        &mirrors,
        serde_json::to_string_pretty(&json!({
            "mirrors": [
                { "name": "codeberg", "kind": "git", "remote": "https://codeberg.org/example/index.git",
                  "branch": "pages", "dir": "." }
            ],
            "archive_identifier": "openforce-test-mods",
        }))
        .unwrap(),
    )
    .unwrap();
    let dry = run_python(
        &tool("push_mirrors.py"),
        &[
            "--public",
            public.to_str().unwrap(),
            "--config",
            mirrors.to_str().unwrap(),
            "--dry-run",
        ],
        &root,
    );
    assert!(
        dry.status.success(),
        "push_mirrors.py --dry-run failed: {}",
        String::from_utf8_lossy(&dry.stderr)
    );

    // The setup/sfkit side: the signed generation served over the loopback is accepted by
    // repo-add and refresh (the L2/L6 acceptance).
    let index_server = LocalServer::serve_dir(&public).unwrap();
    let mount = root.join("mount");
    std::fs::create_dir_all(&mount).unwrap();
    let mount_text = mount.to_string_lossy().into_owned();
    let added = sfkit_call(
        &sfkit,
        &root,
        "mods.repo.repo-add",
        &json!({ "url": index_server.url(""), "mount": mount_text, "loopback": true }),
    );
    assert_eq!(added["repo"], json!("openforce-community"));
    let refreshed = sfkit_call(
        &sfkit,
        &root,
        "mods.repo.refresh",
        &json!({ "mount": mount_text, "loopback": true }),
    );
    assert_eq!(refreshed["failed"], json!([]));
    assert_eq!(
        refreshed["refreshed"][0]["repo"],
        json!("openforce-community")
    );
    assert_eq!(refreshed["refreshed"][0]["serial"], json!(1));
    assert_eq!(refreshed["refreshed"][0]["mods"], json!(1));
    let found = sfkit_call(
        &sfkit,
        &root,
        "mods.repo.search",
        &json!({ "mount": mount_text, "query": "demo" }),
    );
    assert_eq!(found["total"], json!(1));
    assert_eq!(found["mods"][0]["id"], json!("demo"));

    drop(index_server);
    drop(package_server);
    let _ = std::fs::remove_dir_all(&root);
}
