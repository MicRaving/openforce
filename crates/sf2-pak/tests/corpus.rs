// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test: the retail PAK set, when the install is present.
//!
//! The install is never modified and never required: without `SPELLFORCE2_INSTALL` the test
//! reports that it skipped, the OpenForce corpus rule.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::path::PathBuf;

fn install() -> Option<PathBuf> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

#[test]
fn the_install_mounts_and_reads() {
    let Some(install) = install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 install folder");
        return;
    };

    let mut mount = sf2_pak::Mount::new();
    let mut archives = 0;
    for dir in ["base/pak", "addon1/pak", "addon2/pak", "pak"] {
        let path = install.join(dir);
        if path.is_dir() {
            archives += mount.mount_dir(&path).unwrap();
        }
    }
    assert!(archives >= 1, "no *.pak under {}", install.display());
    // The engine searches the loose tree first and only then the archives (SF2-PAK-MOUNT).
    mount.mount_loose(&install);

    let records = mount.records();
    let keys = mount.key_count();
    eprintln!(
        "{archives} archives, {records} records, {keys} distinct names, {} keys",
        mount.keys().len()
    );
    assert_eq!(keys, mount.keys().len());
    assert!(records >= keys, "fewer records than names: impossible");

    // Every archive's directory is validated when it mounts, so reaching here means all of them
    // closed on their declared size with every payload inside its file.
    assert!(mount.archives().iter().all(|a| a.file_len() > 0));

    // The overlap the rule decides: this path exists in the loose tree and in sf2_base01.pak, the
    // bytes differ, and the engine's order makes the loose file the one it reads.
    assert!(
        matches!(
            mount.source("base/data/gamedata.cff"),
            Some(sf2_pak::Source::Loose(_))
        ),
        "the loose database lost"
    );
    assert_eq!(mount.read("base/data/gamedata.cff").unwrap().len(), 252_290);
    // `resolve` still names the archive copy, which the version test reads directly.
    assert_eq!(
        mount.resolve("base/data/gamedata.cff").unwrap().1.size(),
        248_394
    );

    // A known small file: the first record the census ever listed, and its documented length.
    let dtd = mount.read("base\\data\\abilityparameters.dtd").unwrap();
    assert_eq!(dtd.len(), 3469);
    assert!(
        dtd.starts_with(b"<!ELEMENT"),
        "{}",
        String::from_utf8_lossy(&dtd[..16])
    );

    // The overlay is content, not convenience: a one-entry patch pak must win over the archive
    // that carries the same name. `sf2_base29.pak` is exactly that file.
    let patch = install.join("base/pak/sf2_base29.pak");
    if patch.is_file() {
        let patched = sf2_pak::Archive::open(&patch).unwrap();
        assert_eq!(patched.entries().len(), 1);
        let only = patched.entries().first().unwrap();
        let resolved = mount.resolve(only.name()).unwrap();
        assert_eq!(
            resolved.0.path(),
            patch,
            "{} resolves to {} instead of the patch pak",
            only.name(),
            resolved.0.path().display()
        );
        assert_eq!(resolved.1.size(), only.size());
    }
}
