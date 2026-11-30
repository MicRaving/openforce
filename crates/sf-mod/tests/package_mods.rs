// SPDX-License-Identifier: GPL-3.0-or-later
//! A mod as an `.ofpak` package loads exactly as the same mod as a folder (`docs/MODS.md` 8):
//! the same manifest, the same merged rows, the same conflict report, the same tuning layers,
//! the same scripts, and the same mod-set hash. Each test builds one mod set twice, once with
//! every mod a folder and once with the mod under test packed, and compares the two.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_data::Database;
use sf_mod::loadorder::{conflict_report, LoadPlan};
use sf_mod::{package, tuning, ModSet};

const UNIT_SPELLS: u16 = 2026;

/// A ChunkFile v2 image holding one chunk (the shape `GameData.cff` has).
fn cff(chunks: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    for _ in 0..3 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    for (id, version, payload) in chunks {
        out.extend_from_slice(&id.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&version.to_le_bytes());
        out.extend_from_slice(payload);
    }
    out
}

/// The baseline: unit 1 has two spells (key 1 is the unit), unit 2 one. A 5-byte record:
/// `UnitID u16 @0, Count u8 @2, SpellID u16 @3`.
fn base() -> Database {
    let record = |unit: u16, count: u8, spell: u16| {
        let mut r = vec![0u8; 5];
        r[0..2].copy_from_slice(&unit.to_le_bytes());
        r[2] = count;
        r[3..5].copy_from_slice(&spell.to_le_bytes());
        r
    };
    let payload = [record(1, 0, 100), record(1, 1, 200), record(2, 0, 300)].concat();
    Database::parse(&cff(&[(UNIT_SPELLS, 1, payload)])).expect("fixture parses")
}

/// One mod's files: its manifest, an overlay that sets unit 1's spells to `spell`, a tuning file
/// and a script.
fn mod_content(id: &str, spell: u16) -> Vec<(String, Vec<u8>)> {
    let manifest = format!(r#"{{"id":"{id}","name":"Mod {id}","version":"1.0.0"}}"#);
    let overlay = format!(
        r#"{{"chunk":{UNIT_SPELLS},"row_sets":[{{"key":1,"rows":[{{"fields":{{"Count":0,"SpellID":{spell}}}}},{{"fields":{{"Count":1,"SpellID":{spell}}}}}]}}]}}"#
    );
    vec![
        (sf_mod::MANIFEST_NAME.to_string(), manifest.into_bytes()),
        (format!("data/{UNIT_SPELLS}.json"), overlay.into_bytes()),
        ("tuning.conf".to_string(), b"[camera]\nzoom = 2\n".to_vec()),
        (
            "script/a.lua".to_string(),
            format!("made_{id} = {spell}\n").into_bytes(),
        ),
    ]
}

/// Writes one mod folder under `root/<name>`.
fn write_folder(root: &Path, name: &str, files: &[(String, Vec<u8>)]) -> PathBuf {
    let folder = root.join(name);
    for (rel, bytes) in files {
        let mut path = folder.clone();
        for part in rel.split('/') {
            path.push(part);
        }
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }
    folder
}

/// Writes one mod package `root/<name>.ofpak`.
fn write_package(root: &Path, name: &str, files: &[(String, Vec<u8>)]) -> PathBuf {
    let path = root.join(format!("{name}.ofpak"));
    let id = name;
    let bytes = package::build(id, "1.0.0", None, files.to_vec()).unwrap();
    std::fs::write(&path, bytes).unwrap();
    path
}

/// A fresh root with a `mods.json` naming `entries` (`(id, path relative to the root)`).
fn fresh_root(name: &str, entries: &[(&str, &str)]) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sfmod-pkgmods-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let list: Vec<String> = entries
        .iter()
        .map(|(id, path)| format!(r#"{{"id":"{id}","path":"{path}"}}"#))
        .collect();
    std::fs::write(
        root.join("mods.json"),
        format!(r#"{{"mods":[{}]}}"#, list.join(",")),
    )
    .unwrap();
    root
}

/// The unit-1 spells of the merged database, as `(unit, count, spell)`.
fn spells(db: &Database) -> Vec<(u16, u8, u16)> {
    db.table(UNIT_SPELLS)
        .map(|t| {
            t.iter()
                .map(|r| {
                    (
                        r.u16("UnitID").unwrap_or(0),
                        r.u8("Count").unwrap_or(0),
                        r.u16("SpellID").unwrap_or(0),
                    )
                })
                .collect()
        })
        .unwrap_or_default()
}

/// A root whose one mod `demo` is a folder, and the same root with `demo` packed.
fn folder_and_package(name: &str) -> (PathBuf, PathBuf) {
    let content = mod_content("demo", 3553);
    let folder_root = fresh_root(&format!("{name}-folder"), &[("demo", "demo")]);
    write_folder(&folder_root, "demo", &content);
    let package_root = fresh_root(&format!("{name}-package"), &[("demo", "demo.ofpak")]);
    write_package(&package_root, "demo", &content);
    (folder_root, package_root)
}

#[test]
fn a_packed_mod_has_the_folders_hash_and_manifest() {
    let (folder_root, package_root) = folder_and_package("hash");
    let folder = ModSet::resolve(&folder_root);
    let packed = ModSet::resolve(&package_root);
    assert!(!folder.is_empty());
    assert_eq!(folder.ids(), packed.ids());
    assert_eq!(
        folder.hash(),
        packed.hash(),
        "the same content, the same hash"
    );
    assert_eq!(folder.notes(), packed.notes());
    let folder_plan = LoadPlan::build(&folder_root).unwrap().unwrap();
    let packed_plan = LoadPlan::build(&package_root).unwrap().unwrap();
    assert_eq!(folder_plan.mods[0].name, packed_plan.mods[0].name);
    assert_eq!(folder_plan.mods[0].version, packed_plan.mods[0].version);
    assert!(packed_plan.mods[0].has_manifest);
    let _ = std::fs::remove_dir_all(folder_root);
    let _ = std::fs::remove_dir_all(package_root);
}

#[test]
fn a_packed_mods_overlay_merges_to_the_same_rows_as_its_folder() {
    let (folder_root, package_root) = folder_and_package("merge");
    let merge = |root: &Path| {
        let plan = LoadPlan::build(root).unwrap().unwrap();
        plan.merge_overlays(base()).unwrap()
    };
    let folder = merge(&folder_root);
    let packed = merge(&package_root);
    assert_eq!(spells(&folder.database), spells(&packed.database));
    assert!(
        spells(&packed.database).contains(&(1, 0, 3553)),
        "the overlay replaced unit 1's spells: {:?}",
        spells(&packed.database)
    );
    assert_eq!(folder.rows_written, packed.rows_written);
    assert_eq!(folder.rows_added, packed.rows_added);
    assert_eq!(folder.chunks, packed.chunks);
    let _ = std::fs::remove_dir_all(folder_root);
    let _ = std::fs::remove_dir_all(package_root);
}

#[test]
fn a_packed_mod_conflicts_with_a_folder_mod_as_the_folder_pair_does() {
    // Two mods write the same rows. Both folders, then the second packed: the report is identical.
    let first = mod_content("demo", 3553);
    let second = mod_content("other", 4000);
    let both_folders = fresh_root("conflict-folders", &[("demo", "demo"), ("other", "other")]);
    write_folder(&both_folders, "demo", &first);
    write_folder(&both_folders, "other", &second);
    let second_packed = fresh_root(
        "conflict-packed",
        &[("demo", "demo"), ("other", "other.ofpak")],
    );
    write_folder(&second_packed, "demo", &first);
    write_package(&second_packed, "other", &second);

    let report = |root: &Path| {
        let plan = LoadPlan::build(root).unwrap().unwrap();
        let merge = plan.merge_overlays(base()).unwrap();
        conflict_report(&plan, &merge)
    };
    let folders = report(&both_folders);
    let packed = report(&second_packed);
    assert!(!folders.rows.is_empty(), "the two mods write the same rows");
    assert_eq!(folders, packed);
    assert_eq!(packed.rows[0].winner(), Some("other"), "the later mod wins");
    let _ = std::fs::remove_dir_all(both_folders);
    let _ = std::fs::remove_dir_all(second_packed);
}

#[test]
fn a_packed_mods_tuning_and_scripts_are_the_folders() {
    let (folder_root, package_root) = folder_and_package("tuning");
    let tuning_of = |root: &Path| {
        let plan = LoadPlan::build(root).unwrap().unwrap();
        let layers = tuning::layers(&plan);
        (
            layers
                .mod_ids()
                .iter()
                .map(|s| s.to_string())
                .collect::<Vec<_>>(),
            layers.notes.clone(),
            layers.layers.len(),
        )
    };
    assert_eq!(tuning_of(&folder_root), tuning_of(&package_root));
    assert_eq!(tuning_of(&package_root).0, ["demo"]);

    let folder_scripts = ModSet::resolve(&folder_root).script_files().unwrap();
    let packed_scripts = ModSet::resolve(&package_root).script_files().unwrap();
    assert_eq!(folder_scripts, packed_scripts);
    assert_eq!(packed_scripts.len(), 1);
    assert_eq!(packed_scripts[0].key, "script/a.lua");
    assert_eq!(packed_scripts[0].bytes, b"made_demo = 3553\n");
    let _ = std::fs::remove_dir_all(folder_root);
    let _ = std::fs::remove_dir_all(package_root);
}

#[test]
fn a_damaged_package_in_the_list_is_named_and_loads_no_mod() {
    let root = fresh_root("damaged", &[("demo", "demo.ofpak")]);
    std::fs::write(root.join("demo.ofpak"), b"not a package at all").unwrap();
    let set = ModSet::resolve(&root);
    assert!(set.is_empty());
    assert!(
        set.notes().iter().any(|n| n.contains("demo")),
        "{:?}",
        set.notes()
    );
    let _ = std::fs::remove_dir_all(root);
}

#[test]
fn a_packed_mod_mounts_the_same_keys_and_bytes_as_its_folder() {
    let (folder_root, package_root) = folder_and_package("mount");
    let mount = |root: &Path| {
        let mut vfs = sf_io::vfs::Vfs::new();
        let notes = ModSet::resolve(root).mount(&mut vfs);
        (vfs, notes)
    };
    let (folder_vfs, folder_notes) = mount(&folder_root);
    let (package_vfs, package_notes) = mount(&package_root);
    assert_eq!(folder_notes, package_notes);
    assert_eq!(folder_vfs.keys(), package_vfs.keys());
    assert!(!package_vfs.keys().is_empty());
    for key in package_vfs.keys() {
        assert_eq!(
            folder_vfs.read_virtual(key).unwrap(),
            package_vfs.read_virtual(key).unwrap(),
            "{key}"
        );
    }
    let _ = std::fs::remove_dir_all(folder_root);
    let _ = std::fs::remove_dir_all(package_root);
}

#[test]
fn a_packed_mods_maps_are_a_map_root_like_a_folders() {
    let mut content = mod_content("demo", 3553);
    content.push(("map/Demo/a.map".to_string(), b"packed map".to_vec()));
    let folder_root = fresh_root("maps-folder", &[("demo", "demo")]);
    write_folder(&folder_root, "demo", &content);
    let package_root = fresh_root("maps-package", &[("demo", "demo.ofpak")]);
    let pack = write_package(&package_root, "demo", &content);

    let folder = ModSet::resolve(&folder_root);
    assert_eq!(folder.map_roots(), folder.loose_roots());
    let packed = ModSet::resolve(&package_root);
    assert!(packed.loose_roots().is_empty(), "a pack is no folder");
    assert_eq!(packed.map_roots(), vec![pack.clone()]);
    assert_eq!(packed.package_paths(), vec![pack]);
    // Read by name, the packed map is the folder's map.
    let cache = std::env::temp_dir().join(format!("sfmod-maps-cache-{}", std::process::id()));
    let sources = sf_mod::MapSources::with_cache(&packed.map_roots(), cache.clone());
    assert_eq!(sources.read("map/Demo/a.map").unwrap(), b"packed map");
    let sources = sf_mod::MapSources::with_cache(&folder.map_roots(), cache.clone());
    assert_eq!(sources.read("map/Demo/a.map").unwrap(), b"packed map");
    let _ = std::fs::remove_dir_all(cache);
    let _ = std::fs::remove_dir_all(folder_root);
    let _ = std::fs::remove_dir_all(package_root);
}
