// SPDX-License-Identifier: GPL-3.0-or-later
//! Refresh over `LocalServer` (MODREPO-01-105..-108): the root chain, the index's signature,
//! the serial rules, and the stored generation surviving a failed refresh.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use crate::fixture::{scratch, FixtureRepo};
use sf_fetch::{Policy, UreqFetch};
use sf_modrepo::index::IndexDoc;
use sf_modrepo::store::RepoLayout;
use sf_modrepo::text::Date;
use sf_modrepo::{refresh, trust::TrustStore};

fn today() -> Date {
    Date::parse("2026-12-20").unwrap()
}

/// MODREPO-01-108: a first refresh walks the root, verifies and stores the index, and a
/// second one accepts the identical serial idempotently.
#[test]
fn refresh_verifies_and_stores_the_generation() {
    let fixture = FixtureRepo::build();
    let dir = scratch("refresh-ok");
    let layout = RepoLayout::new(&dir);
    let mut trust = fixture.trust();
    trust.save(&dir).unwrap();
    let fetch = UreqFetch::with_policy(Policy::loopback_test());
    let outcome =
        refresh::refresh(&fetch, &layout, &mut trust, "demo", today(), 1_797_724_800).unwrap();
    assert_eq!(outcome.repo_id, "demo");
    assert_eq!(outcome.index_serial, 1);
    assert_eq!(outcome.mods, 1);
    assert_eq!(outcome.root_version, 1);
    assert!(outcome.index_changed);
    let index_dir = layout.index_dir("demo");
    assert!(index_dir.join("root.json").is_file());
    assert!(index_dir.join("index.json").is_file());
    assert!(index_dir.join("index.json.minisig").is_file());
    assert!(index_dir.join("index.meta.json").is_file());
    let stored = TrustStore::load(&dir).unwrap();
    assert_eq!(stored.repositories[0].last_serial, 1);
    assert!(stored.repositories[0].last_refresh.is_some());

    // The same bytes at the same serial: accepted, not marked changed.
    let again =
        refresh::refresh(&fetch, &layout, &mut trust, "demo", today(), 1_797_724_900).unwrap();
    assert!(!again.index_changed);
    assert_eq!(again.index_serial, 1);
    let _ = std::fs::remove_dir_all(&dir);
}

/// MODREPO-01-92, -108: an index whose signature does not match is refused and the stored
/// generation stays exactly as it was.
#[test]
fn a_tampered_index_is_refused_and_the_stored_one_stays() {
    let fixture = FixtureRepo::build();
    let dir = scratch("refresh-tamper");
    let layout = RepoLayout::new(&dir);
    let mut trust = fixture.trust();
    trust.save(&dir).unwrap();
    let fetch = UreqFetch::with_policy(Policy::loopback_test());
    refresh::refresh(&fetch, &layout, &mut trust, "demo", today(), 1_797_724_800).unwrap();
    let stored = std::fs::read(layout.index_dir("demo").join("index.json")).unwrap();
    // No conditional GET: the fake server's ETag is length-based, and this test wants the
    // tampered body fetched.
    let _ = std::fs::remove_file(layout.index_dir("demo").join("index.meta.json"));

    // Serial 2, but the old signature: verified under the index role, so it must fail.
    let tampered = fixture.index_text.replace("\"serial\": 1", "\"serial\": 2");
    assert_ne!(tampered, fixture.index_text);
    fixture.server.add_file("index.json", tampered.into_bytes());
    let err =
        refresh::refresh(&fetch, &layout, &mut trust, "demo", today(), 1_797_724_900).unwrap_err();
    assert!(err.contains("signatures"), "{err}");
    assert_eq!(
        std::fs::read(layout.index_dir("demo").join("index.json")).unwrap(),
        stored,
        "the stored index is untouched"
    );
    let _ = std::fs::remove_dir_all(&dir);
}

/// MODREPO-01-21: a lower serial is refused as a rollback.
#[test]
fn a_lower_serial_is_refused() {
    let fixture = FixtureRepo::build();
    let dir = scratch("refresh-rollback");
    let layout = RepoLayout::new(&dir);
    let mut trust = fixture.trust();
    trust.repositories[0].last_serial = 5;
    trust.save(&dir).unwrap();
    let fetch = UreqFetch::with_policy(Policy::loopback_test());
    let err =
        refresh::refresh(&fetch, &layout, &mut trust, "demo", today(), 1_797_724_800).unwrap_err();
    assert!(err.contains("MODREPO-01-21"), "{err}");
    assert!(!layout.index_dir("demo").join("index.json").is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

/// MODREPO-01-99: a root whose fingerprint is not the pinned one is refused.
#[test]
fn a_wrong_pinned_root_is_refused() {
    let fixture = FixtureRepo::build();
    let dir = scratch("refresh-pin");
    let layout = RepoLayout::new(&dir);
    let mut trust = fixture.trust();
    trust.repositories[0].root_fingerprint = "0".repeat(64);
    trust.save(&dir).unwrap();
    let fetch = UreqFetch::with_policy(Policy::loopback_test());
    let err =
        refresh::refresh(&fetch, &layout, &mut trust, "demo", today(), 1_797_724_800).unwrap_err();
    assert!(err.contains("MODREPO-01-99"), "{err}");
    let _ = std::fs::remove_dir_all(&dir);
}

/// MODREPO-01-10, -18: a root chain version 2 is walked and accepted when signed by the
/// old and the new root keys.
#[test]
fn the_root_chain_is_walked() {
    let fixture = FixtureRepo::build();
    let dir = scratch("refresh-chain");
    let layout = RepoLayout::new(&dir);
    let mut trust = fixture.trust();
    trust.save(&dir).unwrap();
    let fetch = UreqFetch::with_policy(Policy::loopback_test());
    refresh::refresh(&fetch, &layout, &mut trust, "demo", today(), 1_797_724_800).unwrap();

    // Version 2 keeps the same keys (a rotation would need the new key's signature too,
    // which this test can make: the same key signs both).
    let root2 = fixture
        .root_text
        .replace("\"version\": 1", "\"version\": 2");
    // Its own role threshold signs it: the one root key.
    let sig = fixture.root_key.sign(root2.as_bytes());
    fixture.server.add_file("root/2.json", root2.into_bytes());
    fixture
        .server
        .add_file("root/2.json.minisig", sig.into_bytes());
    let outcome =
        refresh::refresh(&fetch, &layout, &mut trust, "demo", today(), 1_797_724_900).unwrap();
    assert_eq!(outcome.root_version, 2);
    assert!(layout
        .index_dir("demo")
        .join("root")
        .join("2.json")
        .is_file());
    let _ = std::fs::remove_dir_all(&dir);
}

/// MODREPO-01-03, -04: a bad index document does not replace the stored one.
#[test]
fn a_bad_index_document_is_refused() {
    let fixture = FixtureRepo::build();
    let dir = scratch("refresh-bad");
    let layout = RepoLayout::new(&dir);
    let mut trust = fixture.trust();
    trust.save(&dir).unwrap();
    let fetch = UreqFetch::with_policy(Policy::loopback_test());
    refresh::refresh(&fetch, &layout, &mut trust, "demo", today(), 1_797_724_800).unwrap();
    let stored = std::fs::read(layout.index_dir("demo").join("index.json")).unwrap();
    let _ = std::fs::remove_file(layout.index_dir("demo").join("index.meta.json"));
    // A new serial, correctly signed, but not a valid index: a bad document-level date.
    let bad_text = fixture
        .index_text
        .replace("\"serial\": 1", "\"serial\": 2")
        .replace("\"expires\": \"2030-01-01\"", "\"expires\": \"01.01.2030\"");
    assert_ne!(bad_text, fixture.index_text);
    let bad_sig = fixture.index_key.sign(bad_text.as_bytes());
    fixture.server.add_file("index.json", bad_text.into_bytes());
    fixture
        .server
        .add_file("index.json.minisig", bad_sig.into_bytes());
    let err =
        refresh::refresh(&fetch, &layout, &mut trust, "demo", today(), 1_797_724_900).unwrap_err();
    assert!(err.contains("expires"), "{err}");
    assert_eq!(
        std::fs::read(layout.index_dir("demo").join("index.json")).unwrap(),
        stored
    );
    let _ = std::fs::remove_dir_all(&dir);
    let _: Option<IndexDoc> = None;
}
