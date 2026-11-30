// SPDX-License-Identifier: GPL-3.0-or-later
#![allow(clippy::unwrap_used, clippy::expect_used)]

//! The VFS mounts a mod package through a [`PackageSource`] (`docs/MODS.md` 8): entries are
//! keys, reads come from the source, and a later mount shadows an earlier one.

use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

use sf_core::error::{Error, ErrorKind, R};
use sf_io::vfs::{MountSource, PackageSource, Vfs};

/// An in-memory package: a name → bytes map.
#[derive(Debug)]
struct Mem(BTreeMap<String, Vec<u8>>);

impl PackageSource for Mem {
    fn entries(&self) -> Vec<(String, u64)> {
        self.0
            .iter()
            .map(|(name, bytes)| (name.clone(), bytes.len() as u64))
            .collect()
    }

    fn read(&self, name: &str) -> R<Vec<u8>> {
        self.0
            .get(name)
            .cloned()
            .ok_or_else(|| Error::new(ErrorKind::Io).context(format!("no entry {name}")))
    }
}

fn mem(entries: &[(&str, &[u8])]) -> Arc<dyn PackageSource> {
    Arc::new(Mem(entries
        .iter()
        .map(|(name, bytes)| ((*name).to_string(), bytes.to_vec()))
        .collect()))
}

#[test]
fn a_package_mount_serves_its_entries_by_normalised_key() {
    let mut vfs = Vfs::new();
    let id = vfs
        .add_package(
            "mods/demo",
            Path::new("mods/demo.ofpak"),
            mem(&[("data/12.json", b"[]"), ("Texture/A.dds", b"abc")]),
        )
        .expect("mount");
    assert_eq!(
        vfs.read_virtual("mods/demo/data/12.json").expect("read"),
        b"[]"
    );
    // Keys are lower case, so a differently spelled path is the same entry.
    assert_eq!(
        vfs.read_virtual("MODS\\Demo/texture/a.dds").expect("read"),
        b"abc"
    );
    assert_eq!(
        vfs.read_stored("mods/demo/texture/a.dds").expect("stored"),
        b"abc",
        "a package entry reads the same bytes stored or not"
    );
    let resolved = vfs.resolve("mods/demo/texture/a.dds").expect("resolve");
    assert_eq!(resolved.mount_id, id);
    assert_eq!(resolved.stored_len, Some(3));
    assert!(!resolved.compressed);
    assert!(vfs.read_virtual("mods/demo/absent.json").is_err());
    let mount = vfs.mounts().iter().find(|m| m.id == id).expect("mount");
    assert_eq!(mount.own_entries(), 2);
    assert!(matches!(mount.source, MountSource::Package(_)));
}

#[test]
fn a_later_mount_shadows_a_package_entry_and_the_count_does_not_double() {
    let mut vfs = Vfs::new();
    vfs.add_package(
        "mods/demo",
        Path::new("base.ofpak"),
        mem(&[("a.txt", b"base")]),
    )
    .expect("base");
    let later = vfs
        .add_package(
            "mods/demo",
            Path::new("over.ofpak"),
            mem(&[("a.txt", b"over")]),
        )
        .expect("over");
    assert_eq!(vfs.read_virtual("mods/demo/a.txt").expect("read"), b"over");
    assert_eq!(
        vfs.resolve("mods/demo/a.txt").expect("resolve").mount_id,
        later
    );
    assert_eq!(vfs.key_count(), 1);
}

#[test]
fn a_package_entry_is_listed_in_the_key_table() {
    let mut vfs = Vfs::new();
    vfs.add_package("p", Path::new("p.ofpak"), mem(&[("x/y.json", b"1")]))
        .expect("mount");
    assert_eq!(vfs.keys(), vec!["p/x/y.json"]);
}
