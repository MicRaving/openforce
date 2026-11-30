// SPDX-License-Identifier: GPL-3.0-or-later
//! The game's boot path opens a mod package by reading its index, never its payload (lane
//! modboot19, `docs/MODS.md` 8).
//!
//! `sf_mod::package::open` used to check a package end to end — every entry read and hashed —
//! and the boot calls it for every package in `mods/` (through `LoadPlan`, `scan_mod_folder` and
//! the mount), several times per start. A player with gigabytes of mod packages therefore read
//! twenty gigabytes before the main menu. The end-to-end check now lives in
//! [`sf_mod::package::verify`], which only the places that create or import a package call.
//!
//! The guard is `sf_pack::bytes_read`: the bytes the archive reader has actually transferred.
//! The package below holds one 64 MiB entry that does not compress, so a payload read cannot hide.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::PathBuf;

use sf_mod::{package, ModFiles, ModSet};

/// A deterministic incompressible payload of `len` bytes (an LCG, so the archive stores it).
fn incompressible(len: usize) -> Vec<u8> {
    let mut out = Vec::with_capacity(len + 8);
    let mut x: u64 = 0x2545_F491_4F6C_DD1D;
    while out.len() < len {
        x = x
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1_442_695_040_888_963_407);
        out.extend_from_slice(&x.to_le_bytes());
    }
    out.truncate(len);
    out
}

/// A mount root holding `mods/big.ofpak` (64 MiB of payload) and a `mods.json` that enables it.
fn big_package_root(name: &str) -> (PathBuf, PathBuf) {
    let root = std::env::temp_dir().join(format!("sfmod-bootread-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("mods")).unwrap();
    let bytes = package::build(
        "big",
        "1.0.0",
        None,
        vec![
            (
                sf_mod::MANIFEST_NAME.to_string(),
                br#"{"id":"big","name":"Big","version":"1.0.0"}"#.to_vec(),
            ),
            ("texture/big.dds".to_string(), incompressible(64 << 20)),
        ],
    )
    .unwrap();
    let path = root.join("mods").join(package::file_name_for("big"));
    std::fs::write(&path, &bytes).unwrap();
    std::fs::write(
        root.join("mods.json"),
        br#"{"mods":[{"id":"big","path":"mods/big.ofpak"}]}"#,
    )
    .unwrap();
    (root, path)
}

#[test]
fn the_boot_that_opens_hashes_and_mounts_a_large_package_reads_only_its_index() {
    let (root, path) = big_package_root("boot");
    // What the boot does: plan the list, open the package (the plan, the variant scan and the
    // mount each ask for it), hash the mod set, mount the tree.
    let before = sf_pack::bytes_read();
    let set = ModSet::resolve(&root);
    assert_eq!(set.ids(), vec!["big".to_string()], "{:?}", set.notes());
    let hash = set.hash();
    assert_eq!(hash.len(), 16, "the mod-set hash is still computed");
    let mut vfs = sf_io::vfs::Vfs::new();
    let notes = set.mount(&mut vfs);
    assert!(notes.is_empty(), "the mount is clean: {notes:?}");
    assert!(!vfs.keys().is_empty(), "the package mounted");
    let read = sf_pack::bytes_read().saturating_sub(before);

    let file = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
    assert!(file > 60 << 20, "the fixture is a large package: {file}");
    assert!(
        read < 1 << 20,
        "the boot read {read} bytes of a {file}-byte package; opening, hashing and mounting it \
         must read the index only (the end-to-end check is `package::verify`)"
    );

    // The counter is live: the end-to-end check does read the payload it verifies.
    let before = sf_pack::bytes_read();
    let verified = package::verify(&path).expect("verify");
    let read = sf_pack::bytes_read().saturating_sub(before);
    assert_eq!(verified.index.files.len(), 2);
    assert!(
        read >= 64 << 20,
        "verify reads every entry: {read} bytes of a {file}-byte package"
    );

    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_package_without_the_stream_line_still_hashes_to_its_folders_value() {
    // A package written by hand (no `stream` line in its index, as every package made before the
    // line existed): the hash falls back to reading the entries and is the folder's value.
    let root = std::env::temp_dir().join(format!("sfmod-bootread-old-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let files = vec![
        (
            sf_mod::MANIFEST_NAME.to_string(),
            br#"{"id":"old","name":"Old","version":"1.0.0"}"#.to_vec(),
        ),
        ("data/12.json".to_string(), b"[]".to_vec()),
    ];
    let listed: Vec<package::IndexFile> = files
        .iter()
        .map(|(rel, bytes)| package::IndexFile {
            rel: rel.clone(),
            hash: package::file_hash(bytes),
            bytes: bytes.len() as u64,
        })
        .collect();
    let index = package::index_text("old", "1.0.0", None, &listed);
    let mut writer = sf_pack::PackWriter::new();
    writer.add(sf_pack::EntryInput::new(
        package::INDEX_NAME,
        index.into_bytes(),
    ));
    for (rel, bytes) in &files {
        writer.add(sf_pack::EntryInput::new(rel.clone(), bytes.clone()));
    }
    let packed = root.join(package::file_name_for("old"));
    std::fs::write(&packed, writer.finish().unwrap()).unwrap();
    // The same content as a folder.
    let folder = root.join("old");
    for (rel, bytes) in &files {
        let path = rel.split('/').fold(folder.clone(), |p, part| p.join(part));
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
    }
    let from_folder = ModFiles::open(&folder).unwrap().hash().unwrap();
    let from_package = ModFiles::open(&packed).unwrap().hash().unwrap();
    assert_eq!(from_folder, from_package);
    assert_eq!(from_package.1, 2);
    let _ = std::fs::remove_dir_all(&root);
}
