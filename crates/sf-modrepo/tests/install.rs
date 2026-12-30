// SPDX-License-Identifier: GPL-3.0-or-later
//! Download, verify, transaction, apply marker, rollback and pin over the real cache and
//! mods folder (MODREPO-01-91, -109..-115, -118, -119, -90).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use crate::fixture::{scratch, FixtureRepo};
use sf_fetch::{CancelToken, Policy, UreqFetch};
use sf_mod::loadorder::{LoadEntry, LoadList};
use sf_mod::{RepoState, TxnOp, TxnOpKind};
use sf_modrepo::download;
use sf_modrepo::install::{self, FixedGame, GameRunning, InstallStep};
use sf_modrepo::store::RepoLayout;

/// MODREPO-01-109..-115: the release downloads to a verified content-addressed blob, and
/// a second call finds it (no transfer).
#[test]
fn a_release_downloads_and_verifies() {
    let fixture = FixtureRepo::build();
    let dir = scratch("download");
    let layout = RepoLayout::new(&dir);
    let fetch = UreqFetch::with_policy(Policy::loopback_test());
    let release = &fixture.release("1.0.0").release;
    let mut progress = 0u64;
    let downloaded = download::download_release(
        &fetch,
        release,
        &layout.cache_dir(),
        &CancelToken::new(),
        &mut |p| progress = p.total,
    )
    .unwrap();
    assert_eq!(downloaded.sha256, release.sha256);
    assert!(downloaded.path.is_file());
    assert_eq!(progress, release.size);
    let again = download::download_release(
        &fetch,
        release,
        &layout.cache_dir(),
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap();
    assert_eq!(again.resumed_from, release.size);
    let _ = std::fs::remove_dir_all(&dir);
}

/// MODREPO-01-109, -114: a dropped transfer keeps the part and the next call resumes it.
#[test]
fn a_dropped_download_resumes() {
    let fixture = FixtureRepo::build();
    let dir = scratch("resume");
    let layout = RepoLayout::new(&dir);
    let fetch = UreqFetch::with_policy(Policy::loopback_test());
    let release = &fixture.release("1.0.0").release;
    fixture.server.drop_after(200);
    let err = download::download_release(
        &fetch,
        release,
        &layout.cache_dir(),
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap_err();
    assert!(err.contains("no mirror delivered"), "{err}");
    let part = layout.cache_dir().join(format!("{}.part", release.sha256));
    assert!(part.is_file(), "the partial file is kept");
    let done = download::download_release(
        &fetch,
        release,
        &layout.cache_dir(),
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap();
    assert!(done.resumed_from > 0, "resumed from {}", done.resumed_from);
    assert!(done.path.is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

/// MODREPO-01-91, -100: the package's id/version/stream must equal the index entry.
#[test]
fn verify_checks_the_package_against_the_entry() {
    let fixture = FixtureRepo::build();
    let dir = scratch("verify");
    let layout = RepoLayout::new(&dir);
    let fetch = UreqFetch::with_policy(Policy::loopback_test());
    let release = &fixture.release("1.0.0").release;
    let downloaded = download::download_release(
        &fetch,
        release,
        &layout.cache_dir(),
        &CancelToken::new(),
        &mut |_| {},
    )
    .unwrap();
    let verified = install::verify_release(&downloaded.path, "demo", release).unwrap();
    assert_eq!(verified.kind, sf_mod::ModKind::Campaign);
    assert!(verified.files.iter().any(|f| f == "sfmod.json"));
    assert_eq!(verified.mod_hash, release.mod_hash);
    // A wrong id is refused.
    assert!(install::verify_release(&downloaded.path, "other", release).is_err());
    let _ = std::fs::remove_dir_all(&dir);
}

/// MODREPO-01-87, -118, -89, -90: install, update, rollback, pin and the apply marker.
#[test]
fn the_transaction_installs_updates_rolls_back_and_pins() {
    let fixture = FixtureRepo::build();
    let dir = scratch("txn");
    let layout = RepoLayout::new(&dir);
    let fetch = UreqFetch::with_policy(Policy::loopback_test());
    let v1 = fixture.release("1.0.0");
    let v2 = fixture.release("1.1.0");
    for release in [&v1.release, &v2.release] {
        download::download_release(
            &fetch,
            release,
            &layout.cache_dir(),
            &CancelToken::new(),
            &mut |_| {},
        )
        .unwrap();
        install::verify_release(
            &download::cache_blob(&layout.cache_dir(), &release.sha256),
            "demo",
            release,
        )
        .unwrap();
    }

    // Install 1.0.0.
    let mut state = RepoState::default();
    let list = LoadList {
        entries: vec![LoadEntry {
            id: "demo".to_string(),
            path: "mods/demo.ofpak".to_string(),
            enabled: true,
        }],
    };
    let step = |release: &sf_modrepo::index::Release| InstallStep {
        id: "demo".to_string(),
        release: release.clone(),
        repo: None,
        author_key: Some(fixture.author_key.keyid()),
        hot: false,
    };
    let ops = vec![TxnOp {
        op: TxnOpKind::Install,
        id: "demo".to_string(),
        from_sha256: None,
        to_sha256: Some(v1.release.sha256.clone()),
    }];
    let (plan, pending) =
        install::prepare(&ops, &[step(&v1.release)], list.clone(), &state, 100).unwrap();
    for release in [&v1.release, &v2.release] {
        assert!(
            download::cache_blob(&layout.cache_dir(), &release.sha256).is_file(),
            "the cache blob of {} must be there",
            release.version
        );
    }
    install::apply(&dir, plan).unwrap();
    assert!(layout.package_path("demo").is_file());
    state = RepoState::load(&dir).unwrap();
    assert_eq!(state.serial, 1);
    assert_eq!(state.get("demo").unwrap().version.to_string(), "1.0.0");
    assert_eq!(pending.serial_after, 1);
    install::write_pending(&dir, &pending).unwrap();
    assert!(layout.pending_path().is_file());
    install::clear_pending(&dir).unwrap();
    assert!(!layout.pending_path().is_file());

    // Update to 1.1.0: the old package moves to its rollback slot.
    let ops = vec![TxnOp {
        op: TxnOpKind::Update,
        id: "demo".to_string(),
        from_sha256: Some(v1.release.sha256.clone()),
        to_sha256: Some(v2.release.sha256.clone()),
    }];
    let (plan, _) = install::prepare(&ops, &[step(&v2.release)], list, &state, 200).unwrap();
    install::apply(&dir, plan).unwrap();
    state = RepoState::load(&dir).unwrap();
    assert_eq!(state.serial, 2);
    let row = state.get("demo").unwrap().clone();
    assert_eq!(row.version.to_string(), "1.1.0");
    assert_eq!(row.previous.as_ref().unwrap().version.to_string(), "1.0.0");
    assert!(layout
        .rollback_slot("demo")
        .join(format!("{}.ofpak", v1.release.sha256))
        .is_file());

    // Pin, then roll back.
    install::set_pinned(&dir, "demo", true).unwrap();
    assert!(RepoState::load(&dir).unwrap().get("demo").unwrap().pinned);
    let message = install::rollback(&dir, "demo").unwrap();
    assert!(message.contains("1.0.0"), "{message}");
    let state = RepoState::load(&dir).unwrap();
    assert_eq!(state.get("demo").unwrap().version.to_string(), "1.0.0");
    assert!(
        state.get("demo").unwrap().pinned,
        "the pin survives a rollback"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// MODREPO-01-120..-122: the decision reads the probe and the classification.
#[test]
fn the_apply_decision_uses_the_game_probe() {
    assert!(!FixedGame(false).game_running());
    assert_eq!(
        install::decide_apply_mode(FixedGame(false).game_running(), false),
        install::ApplyMode::Now
    );
    assert_eq!(
        install::decide_apply_mode(FixedGame(true).game_running(), false),
        install::ApplyMode::Prepared
    );
    assert_eq!(
        install::decide_apply_mode(FixedGame(true).game_running(), true),
        install::ApplyMode::Now
    );
}
