// SPDX-License-Identifier: GPL-3.0-or-later
//! The handover roundtrip across the two programs (plan §13): the game's writer
//! (`sf_mod::handover::write_atomic`) writes the list, and the setup's own plan code
//! (`--plan-only`, the same `plan_handover` the Handover page runs) reads it back against the
//! install's stored index, state and load list and prints the exact plan and the join line.
//!
//! The stored index is written directly (a verified refresh's result, without the network);
//! the plan code never verifies it again, by design - it trusts what the refresh stored.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::PathBuf;
use std::process::Command;

use sf_mod::repo_state::{RepoMod, RepoState, StateOrigin};
use sf_mod::{
    Handover, HandoverHost, HandoverMod, HandoverReturn, HandoverTarget, LoadEntry, LoadList,
    ModVersion, RepoRef,
};
use sf_modrepo::index::{IndexDoc, ModEntry, Release, SetupReq, PACKAGE_SCHEMA};
use sf_modrepo::text;

fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("setup-handover-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// A stored index with one campaign mod at 0.5.0 (what a verified refresh leaves).
fn fixture_index() -> IndexDoc {
    let release = Release {
        version: ModVersion::parse("0.5.0").unwrap(),
        size: 1024,
        sha256: "ab".repeat(32),
        mod_hash: "0123456789abcdef".to_string(),
        parts: Vec::new(),
        urls: vec!["https://example.invalid/emberdeep_maps-0.5.0.ofpak".to_string()],
        signature: "untrusted comment: fixture\nAAAA\ntrusted comment: fixture\nBBBB".to_string(),
        requires_openforce: SetupReq::Any,
        requires_package: PACKAGE_SCHEMA.to_string(),
        depends: Vec::new(),
        conflicts: Vec::new(),
        load_after: Vec::new(),
        published: text::Date::parse("2026-12-01").unwrap(),
        yanked: None,
        changelog: None,
        compat: None,
        hot: false,
    };
    IndexDoc {
        repo: "demo".to_string(),
        game: "sf1".to_string(),
        serial: 1,
        generated: text::Date::parse("2026-12-19").unwrap(),
        expires: text::Date::parse("2030-01-01").unwrap(),
        mods: vec![ModEntry {
            id: "emberdeep_maps".to_string(),
            name: "Emberdeep Maps".to_string(),
            summary: "Maps.".to_string(),
            description: "Plain text.".to_string(),
            authors: vec!["Test Author".to_string()],
            licence: "CC0-1.0".to_string(),
            redistributable: true,
            kind: sf_mod::ModKind::Mod,
            tags: vec!["maps".to_string()],
            homepage: None,
            author_keys: vec!["4f464d4f44525031".to_string()],
            releases: vec![release],
        }],
        key_transfers: Vec::new(),
        revoked_keys: Vec::new(),
    }
}

#[test]
fn the_games_handover_list_round_trips_through_the_setups_plan() {
    // The OpenForce folder is what the setup is given; its mods live in the game folder below it
    // (SETUP-01-25).
    let root = scratch("install");
    let install = root.join(sf_install::GAME_FOLDER);
    let layout = sf_modrepo::store::RepoLayout::new(&install);
    std::fs::create_dir_all(layout.index_dir("demo")).unwrap();
    std::fs::write(
        layout.index_dir("demo").join("index.json"),
        fixture_index().to_json(),
    )
    .unwrap();
    let trust = sf_modrepo::trust::TrustStore {
        online_browsing: true,
        check_on_open: false,
        repositories: vec![sf_modrepo::trust::TrustedRepo {
            id: "demo".to_string(),
            name: Some("Demo mods".to_string()),
            url: "https://example.invalid/".to_string(),
            mirrors: Vec::new(),
            root_fingerprint: "cd".repeat(32),
            enabled: true,
            last_serial: 1,
            revoked_serial: 0,
            last_refresh: None,
            author_pins: Vec::new(),
        }],
    };
    trust.save(&install).unwrap();
    // The setup's own reader must see it before the child is asked.
    let stored = sf_modrepo::store::stored_indexes(&layout, &trust).unwrap();
    assert_eq!(stored.len(), 1, "the stored index is readable");
    assert_eq!(
        stored.first().map(|(_, index)| index.mods.len()),
        Some(1),
        "the entry survives the bounded parse"
    );
    let mut state = RepoState::default();
    state.mods.push(RepoMod {
        id: "greyfell_extended".to_string(),
        version: ModVersion::parse("1.0.0").unwrap(),
        sha256: "ef".repeat(32),
        mod_hash: "fedcba9876543210".to_string(),
        repo: None,
        author_key: None,
        pinned: false,
        origin: StateOrigin::Repo,
        previous: None,
        hot: false,
    });
    state.serial = 2;
    state.save(&install).unwrap();
    let list = LoadList {
        entries: vec![LoadEntry {
            id: "greyfell_extended".to_string(),
            path: "mods/greyfell_extended.ofpak".to_string(),
            enabled: true,
        }],
    };
    list.write_atomic(&install).unwrap();

    // The game's writer: the host has a map at another version, a campaign the player lacks
    // and one host-only mod from a repository the player does not have.
    let handover = Handover {
        created: sf_install::unix_now().saturating_sub(60),
        game_version: env!("CARGO_PKG_VERSION").to_string(),
        reason: sf_mod::handover::HANDOVER_REASON_LAN_MISMATCH.to_string(),
        host: HandoverHost {
            name: "Greyfell host".to_string(),
            address: "192.168.1.20:4711".to_string(),
        },
        target: HandoverTarget {
            set_hash: "1111111111111111".to_string(),
            mods: vec![
                HandoverMod {
                    id: "greyfell_extended".to_string(),
                    version: ModVersion::parse("1.1.0").unwrap(),
                    mod_hash: "aaaaaaaaaaaaaaaa".to_string(),
                    sha256: None,
                    repo: None,
                },
                HandoverMod {
                    id: "emberdeep_maps".to_string(),
                    version: ModVersion::parse("0.5.0").unwrap(),
                    mod_hash: "0123456789abcdef".to_string(),
                    sha256: Some("ab".repeat(32)),
                    repo: None,
                },
                HandoverMod {
                    id: "host_only_campaign".to_string(),
                    version: ModVersion::parse("2.0.0").unwrap(),
                    mod_hash: "bbbbbbbbbbbbbbbb".to_string(),
                    sha256: None,
                    repo: Some(RepoRef {
                        id: "host_repo".to_string(),
                        root_fingerprint: "cd".repeat(32),
                        url: "https://example.invalid/index/".to_string(),
                    }),
                },
            ],
        },
        local_set_hash: "2222222222222222".to_string(),
        ret: HandoverReturn {
            action: sf_mod::handover::HANDOVER_RETURN_JOIN.to_string(),
            address: "192.168.1.20:4711".to_string(),
        },
    };
    let path = Handover::write_atomic(&install, &handover).unwrap();
    assert_eq!(path, layout.handover_path());

    let out = Command::new(env!("CARGO_BIN_EXE_openforce-setup"))
        .args(["--plan-only", "--mods-handover"])
        .arg(&path)
        .arg("--location")
        .arg(&root)
        .output()
        .expect("the setup runs");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        out.status.success(),
        "the plan path failed: {stdout}\n{stderr}"
    );
    assert!(
        stdout.contains("host Greyfell host 192.168.1.20:4711"),
        "{stdout}"
    );
    assert!(stdout.contains("missing emberdeep_maps"), "{stdout}");
    assert!(
        stdout.contains("other-version greyfell_extended host 1.1.0 local 1.0.0"),
        "{stdout}"
    );
    assert!(
        stdout.contains("not-available host_only_campaign"),
        "{stdout}"
    );
    assert!(
        stdout.contains(&format!(
            "repo-offer host_repo https://example.invalid/index/ {}",
            "cd".repeat(32)
        )),
        "{stdout}"
    );
    assert!(
        stdout.contains("plan install emberdeep_maps 0.5.0 demo"),
        "{stdout}"
    );
    assert!(
        stdout.contains("unresolved host_only_campaign 2.0.0"),
        "{stdout}"
    );
    assert!(stdout.contains("restore-point none"), "{stdout}");
    assert!(stdout.contains("join 192.168.1.20:4711"), "{stdout}");
    let _ = std::fs::remove_dir_all(&root);
}
