// SPDX-License-Identifier: GPL-3.0-or-later
//! M-E9 mount note on a real install: a data-only mod mounted over the installation shadows no key
//! it does not have, so the run reports no "served by a later one" note for it. Skips when
//! `SPELLFORCE_INSTALL` is unset, so the suite needs no game data to run.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_mod::{apply, discover, plan_mounts, ModSet, PlanOptions};
use std::path::{Path, PathBuf};

fn install_dir() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// A fresh mount root under the temp dir.
fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-mod-real-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

/// Write a data-only mod folder (a manifest and one text overlay) under `root`.
fn data_only_mod(root: &Path, folder: &str, id: &str) {
    let dir = root.join(folder);
    std::fs::create_dir_all(dir.join("data")).unwrap();
    std::fs::write(
        dir.join(sf_mod::MANIFEST_NAME),
        format!(r#"{{"id":"{id}","name":"{id}","version":"1.0.0"}}"#),
    )
    .unwrap();
    std::fs::write(
        dir.join("data").join("2026.json"),
        r#"{"chunk":2026,"row_sets":[{"key":1,"rows":[{"fields":{"Count":0,"SpellID":3553}}]}]}"#,
    )
    .unwrap();
}

#[test]
fn a_data_only_mod_over_the_real_install_reports_no_shadowed_key() {
    let Some(install) = install_dir() else {
        println!("skip: SPELLFORCE_INSTALL unset");
        return;
    };
    let root = scratch("data-only");
    data_only_mod(&root, "demo", "demo");
    std::fs::write(
        root.join(sf_mod::LOAD_LIST_NAME),
        r#"{"mods":[{"id":"demo","path":"demo"}]}"#,
    )
    .unwrap();

    // The base first, as a run mounts it: the install's own trees and paks.
    let mut vfs = sf_io::vfs::Vfs::new();
    let discovery = discover(&install).expect("discover the install");
    let base = plan_mounts(&install, &discovery, PlanOptions::default());
    apply(&mut vfs, &base).expect("mount the base");

    let set = ModSet::resolve(&root);
    assert_eq!(set.ids(), vec!["demo".to_string()]);
    let notes = set.mount(&mut vfs);
    assert!(
        !notes.iter().any(|n| n.contains("served by a later one")),
        "a data-only mod shadows no key: {notes:?}"
    );
    assert!(notes.is_empty(), "the mount is clean: {notes:?}");
    let _ = std::fs::remove_dir_all(&root);
}
