// SPDX-License-Identifier: GPL-3.0-or-later
//! M-E0 tests: the shared mod loader — the load list, its validation, the per-row/per-field
//! text merge and the conflict report.
//!
//! Every tree here is **authored by this test** (a scratch folder with `mods.json`, mod folders,
//! `sfmod.json` manifests and `data/<chunk>.json` overlays), so no installation is needed. The
//! one corpus test at the end skips when `SPELLFORCE_INSTALL` is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_data::Database;
use sf_mod::{
    conflict_report, merge_text_overlays, LoadError, LoadList, LoadPlan, ModOverlay, ModVersion,
    TextOverlay,
};
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-mod-load-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, bytes).unwrap();
}

/// A mod folder with a manifest.
fn mod_dir(root: &Path, name: &str, manifest: &str) {
    write(root, &format!("{name}/sfmod.json"), manifest.as_bytes());
}

fn list(root: &Path, entries: &[(&str, &str)]) {
    let mods: Vec<String> = entries
        .iter()
        .map(|(id, path)| format!(r#"{{ "id": "{id}", "path": "{path}" }}"#))
        .collect();
    write(
        root,
        "mods.json",
        format!(r#"{{ "mods": [{}] }}"#, mods.join(", ")).as_bytes(),
    );
}

/// A ChunkFile v2 image (the schema `GameData.cff` uses).
fn cff(chunks: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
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

/// A 76-byte `spells` record: `SpellID` (u16 at 0), `ManaUsage` (u16 at 16), `TargetType`
/// (u8 at 21). The bytes outside those fields are zero.
fn spell(id: u16, mana: u16, target: u8) -> Vec<u8> {
    let mut r = vec![0u8; 76];
    r[0..2].copy_from_slice(&id.to_le_bytes());
    r[16..18].copy_from_slice(&mana.to_le_bytes());
    r[21] = target;
    r
}

/// A 36-byte `item_stats` record: `ItemID` (u16 at 0), `Life` (i16 at 10), `Mana` (i16 at 18).
fn item_stats(id: u16, life: i16, mana: i16) -> Vec<u8> {
    let mut r = vec![0u8; 36];
    r[0..2].copy_from_slice(&id.to_le_bytes());
    r[10..12].copy_from_slice(&life.to_le_bytes());
    r[18..20].copy_from_slice(&mana.to_le_bytes());
    r
}

fn item_field(db: &Database, id: u16, field: &str) -> Option<i64> {
    let table = db.table(2004)?;
    let record = table
        .records
        .iter()
        .find(|r| r.bytes().get(..2).map(|b| u16::from_le_bytes([b[0], b[1]])) == Some(id))?;
    match field {
        "Life" => record.i16("Life").map(i64::from),
        "Mana" => record.i16("Mana").map(i64::from),
        _ => None,
    }
}

fn base_db() -> Database {
    Database::parse(&cff(&[(
        2002,
        3,
        [spell(1, 10, 1), spell(2, 20, 2)].concat(),
    )]))
    .unwrap()
}

fn spell_field(db: &Database, id: u16, field: &str) -> Option<u64> {
    let table = db.table(2002)?;
    let record = table
        .records
        .iter()
        .find(|r| r.bytes().get(..2).map(|b| u16::from_le_bytes([b[0], b[1]])) == Some(id))?;
    match field {
        "ManaUsage" => record.u16("ManaUsage").map(u64::from),
        "TargetType" => record.u8("TargetType").map(u64::from),
        _ => None,
    }
}

fn overlay(mod_id: &str, chunk: u16, json: &str) -> ModOverlay {
    ModOverlay {
        mod_id: mod_id.to_string(),
        overlays: vec![TextOverlay::parse(chunk, json.as_bytes()).unwrap()],
    }
}

// ---------------------------------------------------------------------------------------------
// The load list
// ---------------------------------------------------------------------------------------------

#[test]
fn an_absent_list_means_the_plain_game() {
    let root = scratch("no-list");
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    assert!(plan.mods.is_empty());
    assert_eq!(plan.list_path, None);
    assert!(plan.notes.iter().any(|n| n.contains("plain game")));
    // And the merge over the plain database changes nothing.
    let base = base_db();
    let report = plan.merge_overlays(base).unwrap();
    assert_eq!(report.rows_written, 0);
    assert!(report.conflicts.is_empty());
    assert_eq!(spell_field(&report.database, 1, "ManaUsage"), Some(10));
}

#[test]
fn an_empty_list_is_also_the_plain_game() {
    let root = scratch("empty-list");
    write(&root, "mods.json", br#"{ "mods": [] }"#);
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    assert!(plan.mods.is_empty());
    assert!(plan.list_path.is_some(), "the list was read; it is empty");
}

#[test]
fn the_list_order_is_the_load_order() {
    let root = scratch("order");
    mod_dir(&root, "mods/a", r#"{ "id": "a" }"#);
    mod_dir(&root, "mods/b", r#"{ "id": "b" }"#);
    list(&root, &[("b", "mods/b"), ("a", "mods/a")]);
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    assert_eq!(plan.ids(), vec!["b", "a"]);
    assert_eq!(plan.mods[0].order, 0);
    assert_eq!(plan.mods[1].order, 1);
    assert!(plan
        .directory_of("a")
        .unwrap()
        .ends_with(Path::new("mods").join("a")));
}

#[test]
fn a_dependency_listed_before_its_dependent_validates() {
    let root = scratch("dep-ok");
    mod_dir(&root, "mods/core", r#"{ "id": "core", "version": "1.2" }"#);
    mod_dir(
        &root,
        "mods/top",
        r#"{ "id": "top", "depends": [{ "id": "core", "min_version": "1.1" }] }"#,
    );
    list(&root, &[("core", "mods/core"), ("top", "mods/top")]);
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    assert_eq!(plan.ids(), vec!["core", "top"]);
    assert_eq!(plan.mods[0].version, ModVersion::parse("1.2").unwrap());
    assert!(plan.mods[1].has_manifest);
}

#[test]
fn a_missing_dependency_is_a_typed_error_naming_both_mods() {
    let root = scratch("dep-missing");
    mod_dir(&root, "mods/top", r#"{ "id": "top", "depends": ["core"] }"#);
    list(&root, &[("top", "mods/top")]);
    let errors = LoadPlan::build(&root).unwrap().unwrap_err();
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(
        errors[0],
        LoadError::MissingDependency {
            dependent: "top".to_string(),
            dependency: "core".to_string(),
        }
    );
    assert_eq!(errors[0].mods(), vec!["top", "core"]);
    assert!(errors[0].describe().contains("\"top\""));
    assert!(errors[0].describe().contains("\"core\""));
}

#[test]
fn a_dependency_listed_after_its_dependent_is_an_order_error() {
    let root = scratch("dep-order");
    mod_dir(&root, "mods/core", r#"{ "id": "core" }"#);
    mod_dir(&root, "mods/top", r#"{ "id": "top", "depends": ["core"] }"#);
    // The dependent first: the file order contradicts the dependency.
    list(&root, &[("top", "mods/top"), ("core", "mods/core")]);
    let errors = LoadPlan::build(&root).unwrap().unwrap_err();
    assert_eq!(
        errors,
        vec![LoadError::DependencyOrder {
            dependent: "top".to_string(),
            dependency: "core".to_string(),
            hard: true,
        }]
    );
}

#[test]
fn a_soft_load_after_that_points_forward_is_an_order_error_too() {
    let root = scratch("load-after");
    mod_dir(&root, "mods/a", r#"{ "id": "a", "load_after": ["b"] }"#);
    mod_dir(&root, "mods/b", r#"{ "id": "b" }"#);
    list(&root, &[("a", "mods/a"), ("b", "mods/b")]);
    let errors = LoadPlan::build(&root).unwrap().unwrap_err();
    assert_eq!(
        errors,
        vec![LoadError::DependencyOrder {
            dependent: "a".to_string(),
            dependency: "b".to_string(),
            hard: false,
        }]
    );
    // A soft constraint on an absent mod is not an error. (The mods folder is merged in, so the
    // absent id must really be absent: a fresh root with only c.)
    let other = scratch("load-after-absent");
    mod_dir(
        &other,
        "mods/c",
        r#"{ "id": "c", "load_after": ["absent"] }"#,
    );
    list(&other, &[("c", "mods/c")]);
    assert!(LoadPlan::build(&other).unwrap().is_ok());
}

#[test]
fn a_dependency_older_than_its_min_version_is_refused() {
    let root = scratch("dep-version");
    mod_dir(&root, "mods/core", r#"{ "id": "core", "version": "1.0" }"#);
    mod_dir(
        &root,
        "mods/top",
        r#"{ "id": "top", "depends": [{ "id": "core", "min_version": "1.1" }] }"#,
    );
    list(&root, &[("core", "mods/core"), ("top", "mods/top")]);
    let errors = LoadPlan::build(&root).unwrap().unwrap_err();
    assert_eq!(
        errors,
        vec![LoadError::DependencyVersion {
            dependent: "top".to_string(),
            dependency: "core".to_string(),
            required: ModVersion::parse("1.1").unwrap(),
            found: ModVersion::parse("1.0").unwrap(),
        }]
    );
}

#[test]
fn a_cycle_is_rejected_and_names_its_mods() {
    let root = scratch("cycle");
    mod_dir(&root, "mods/a", r#"{ "id": "a", "depends": ["b"] }"#);
    mod_dir(&root, "mods/b", r#"{ "id": "b", "depends": ["a"] }"#);
    list(&root, &[("a", "mods/a"), ("b", "mods/b")]);
    let errors = LoadPlan::build(&root).unwrap().unwrap_err();
    let mods = errors
        .iter()
        .find_map(|e| match e {
            LoadError::DependencyCycle { mods } => Some(mods),
            _ => None,
        })
        .expect("a cycle is reported");
    assert_eq!(mods.first().map(String::as_str), Some("a"));
    assert_eq!(
        mods.last().map(String::as_str),
        Some("a"),
        "the loop closes"
    );
    assert!(mods.contains(&"b".to_string()));
    // A three-mod loop is found as well.
    mod_dir(&root, "mods/c", r#"{ "id": "c", "depends": ["a"] }"#);
    list(&root, &[("a", "mods/a"), ("b", "mods/b"), ("c", "mods/c")]);
    let errors = LoadPlan::build(&root).unwrap().unwrap_err();
    assert!(errors
        .iter()
        .any(|e| matches!(e, LoadError::DependencyCycle { .. })));
}

#[test]
fn a_duplicate_id_is_one_source_not_two() {
    // The owner's hard rule (2026-12-10): a mod must never load twice. Two entries of one id
    // (here two folders) are one mod in the plan: the first wins, the other is named and not
    // mounted. (The list validation still refuses a duplicate in a list given to
    // `LoadPlan::from_list` directly; the installation merge is what the game reads.)
    let root = scratch("duplicate");
    mod_dir(&root, "mods/a", r#"{ "id": "a" }"#);
    mod_dir(&root, "mods/a2", r#"{ "id": "a" }"#);
    list(&root, &[("a", "mods/a"), ("a", "mods/a2")]);
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    assert_eq!(plan.ids(), vec!["a"], "exactly one source of the id");
    assert_eq!(
        plan.mods[0].directory,
        root.join("mods").join("a"),
        "the first listed source wins"
    );
    assert!(plan.notes.iter().any(|n| n.contains("not mounted")));
}

#[test]
fn an_unknown_id_is_refused_when_the_folder_declares_another() {
    let root = scratch("unknown");
    // The folder's manifest says "other"; the list says "a".
    mod_dir(&root, "mods/a", r#"{ "id": "other" }"#);
    list(&root, &[("a", "mods/a")]);
    let errors = LoadPlan::build(&root).unwrap().unwrap_err();
    assert_eq!(errors.len(), 1, "{errors:?}");
    match &errors[0] {
        LoadError::UnknownMod {
            id,
            position,
            declared,
            ..
        } => {
            assert_eq!(id, "a");
            assert_eq!(*position, 0);
            assert_eq!(declared.as_deref(), Some("other"));
        }
        other => panic!("expected UnknownMod, got {other:?}"),
    }
    assert!(errors[0].describe().contains("declares \"other\""));
}

#[test]
fn a_folder_with_no_manifest_loads_as_version_zero_with_a_note() {
    let root = scratch("no-manifest");
    std::fs::create_dir_all(root.join("mods/plain")).unwrap();
    list(&root, &[("plain", "mods/plain")]);
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    assert_eq!(plan.ids(), vec!["plain"]);
    assert!(!plan.mods[0].has_manifest);
    assert_eq!(plan.mods[0].version, ModVersion::default());
    assert!(plan.notes.iter().any(|n| n.contains("no sfmod.json")));
}

#[test]
fn a_disabled_entry_keeps_its_place_but_loads_nothing() {
    let root = scratch("disabled");
    mod_dir(&root, "mods/a", r#"{ "id": "a" }"#);
    mod_dir(&root, "mods/b", r#"{ "id": "b" }"#);
    write(
        &root,
        "mods.json",
        br#"{ "mods": [
            { "id": "a", "path": "mods/a", "enabled": false },
            { "id": "b", "path": "mods/b" }
        ] }"#,
    );
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    assert_eq!(plan.ids(), vec!["b"]);
    // A dependency on a disabled mod is a missing dependency.
    mod_dir(&root, "mods/c", r#"{ "id": "c", "depends": ["a"] }"#);
    write(
        &root,
        "mods.json",
        br#"{ "mods": [
            { "id": "a", "path": "mods/a", "enabled": false },
            { "id": "c", "path": "mods/c" }
        ] }"#,
    );
    let errors = LoadPlan::build(&root).unwrap().unwrap_err();
    assert!(errors.iter().any(
        |e| matches!(e, LoadError::MissingDependency { dependency, .. } if dependency == "a")
    ));
}

#[test]
fn a_malformed_list_is_an_error_not_a_guess() {
    assert!(LoadList::parse(b"[]").is_err());
    assert!(LoadList::parse(br#"{}"#).is_err());
    assert!(LoadList::parse(br#"{ "mods": [{ "path": "x" }] }"#).is_err());
    assert!(LoadList::parse(br#"{ "mods": [{ "id": "a" }] }"#).is_err());
    assert!(LoadList::parse(br#"{ "mods": [{ "id": "../a", "path": "x" }] }"#).is_err());
    assert!(
        LoadList::parse(br#"{ "mods": [{ "id": "a", "path": "x", "enabled": "yes" }] }"#).is_err()
    );
    assert!(LoadList::parse(br#"{ "mods": [{ "id": "a", "path": "x" }] }"#).is_ok());
}

// ---------------------------------------------------------------------------------------------
// The mods folder: merged with the list, one source per id
// ---------------------------------------------------------------------------------------------

/// A package of `id` at `mods/<name>.ofpak`.
fn mod_package(root: &Path, name: &str, id: &str, version: &str) -> PathBuf {
    let path = root.join("mods").join(format!("{name}.ofpak"));
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    let bytes = sf_mod::package::build(
        id,
        version,
        None,
        vec![(
            "sfmod.json".to_string(),
            format!(r#"{{"id":"{id}","name":"{id}","version":"{version}"}}"#).into_bytes(),
        )],
    )
    .unwrap();
    std::fs::write(&path, bytes).unwrap();
    path
}

/// A folder in `mods/` without a list entry is a mod: it loads switched on (the owner's rule:
/// unpacked mods load automatically). The folder's own name needs not be the id.
#[test]
fn a_folder_in_mods_loads_without_a_list_entry() {
    let root = scratch("auto-folder");
    mod_dir(
        &root,
        "mods/Some Mod",
        r#"{ "id": "real_id", "version": "3" }"#,
    );
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    assert_eq!(plan.ids(), vec!["real_id"]);
    assert_eq!(plan.list_path, None);
    assert_eq!(plan.mods[0].version, ModVersion::parse("3").unwrap());
    assert!(plan.notes.iter().any(|n| n.contains("switched on")));
}

/// A freshly published `.ofpak` that is not in the list yet loads at the next start.
#[test]
fn an_unlisted_package_loads() {
    let root = scratch("auto-pack");
    mod_package(&root, "fresh", "fresh", "1.0");
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    assert_eq!(plan.ids(), vec!["fresh"]);
}

/// A disabled entry is not mounted, even when its folder is there.
#[test]
fn a_disabled_folder_is_not_mounted() {
    let root = scratch("folder-off");
    mod_dir(&root, "mods/x", r#"{ "id": "x" }"#);
    write(
        &root,
        "mods.json",
        br#"{ "mods": [ { "id": "x", "path": "mods/x", "enabled": false } ] }"#,
    );
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    assert!(plan.ids().is_empty());
    assert!(plan.notes.iter().any(|n| n.contains("disabled")));
}

/// The hard rule: one mounted source per id. A folder and a package of one id give one mod, the
/// folder, and the package is not in the plan at all.
#[test]
fn a_folder_and_a_package_of_one_id_are_mounted_once_the_folder() {
    let root = scratch("once");
    mod_dir(&root, "mods/edit-copy", r#"{ "id": "same" }"#);
    mod_package(&root, "same", "same", "1.0");
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    let sources: Vec<&std::path::Path> = plan.mods.iter().map(|m| m.directory.as_path()).collect();
    assert_eq!(sources.len(), 1, "exactly one source: {sources:?}");
    assert_eq!(sources[0], root.join("mods").join("edit-copy"));
    assert_ne!(sources[0], root.join("mods").join("same.ofpak"));
}

/// Two folders of one id: still one.
#[test]
fn two_folders_of_one_id_are_mounted_once() {
    let root = scratch("once-two");
    mod_dir(&root, "mods/a-copy", r#"{ "id": "dup" }"#);
    mod_dir(&root, "mods/b-copy", r#"{ "id": "dup" }"#);
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    assert_eq!(plan.mods.len(), 1);
    assert_eq!(plan.mods[0].id, "dup");
}

// ---------------------------------------------------------------------------------------------
// The text merge: per row, per field
// ---------------------------------------------------------------------------------------------

#[test]
fn a_row_overrides_only_the_fields_it_names() {
    // `item_stats` (2004): two rows, two fields each, so the per-field half is observable.
    let base = Database::parse(&cff(&[(
        2004,
        1,
        [item_stats(1, 100, 50), item_stats(2, 200, 60)].concat(),
    )]))
    .unwrap();
    let m = overlay(
        "m",
        2004,
        r#"{ "rows": [ { "key": 1, "fields": { "Life": 111 } } ] }"#,
    );
    let report = merge_text_overlays(base, &[m]).unwrap();
    assert_eq!(item_field(&report.database, 1, "Life"), Some(111));
    // The field it did not name keeps the baseline's value.
    assert_eq!(item_field(&report.database, 1, "Mana"), Some(50));
    // The other row is untouched.
    assert_eq!(item_field(&report.database, 2, "Life"), Some(200));
    assert_eq!(item_field(&report.database, 2, "Mana"), Some(60));
    assert_eq!(report.rows_written, 1);
    assert_eq!(report.rows_added, 0);
    let delta = &report.chunks[0];
    assert_eq!(delta.chunk_name, "item_stats");
    assert_eq!(delta.base_rows, 2);
    assert_eq!(delta.rows_written, 1);
    assert_eq!(delta.rows_untouched, 1);
    assert_eq!(delta.fields_written, 1);
}

#[test]
fn a_later_mod_overrides_an_earlier_one_field_by_field() {
    let base = Database::parse(&cff(&[(2004, 1, item_stats(1, 100, 50))])).unwrap();
    let first = overlay(
        "first",
        2004,
        r#"{ "rows": [ { "key": 1, "fields": { "Life": 150, "Mana": 70 } } ] }"#,
    );
    let second = overlay(
        "second",
        2004,
        r#"{ "rows": [ { "key": 1, "fields": { "Life": 180 } } ] }"#,
    );
    let report = merge_text_overlays(base, &[first, second]).unwrap();
    // The later mod wins on the field it names; the earlier mod's other field survives.
    assert_eq!(item_field(&report.database, 1, "Life"), Some(180));
    assert_eq!(item_field(&report.database, 1, "Mana"), Some(70));
    // And the conflict names the winner and the contested field only.
    assert_eq!(report.conflicts.len(), 1);
    let conflict = &report.conflicts[0];
    assert_eq!(conflict.chunk, 2004);
    assert_eq!(conflict.chunk_name, "item_stats");
    assert_eq!(conflict.key, 1);
    assert!(conflict.base_row);
    assert_eq!(conflict.winner(), Some("second"));
    assert_eq!(
        conflict.writers,
        vec![
            sf_mod::RowWriter {
                mod_id: "first".to_string(),
                fields: vec!["Life".to_string(), "Mana".to_string()],
                row_set: false,
            },
            sf_mod::RowWriter {
                mod_id: "second".to_string(),
                fields: vec!["Life".to_string()],
                row_set: false,
            },
        ]
    );
    assert_eq!(conflict.contested_fields, vec!["Life".to_string()]);
}

#[test]
fn two_mods_on_different_fields_of_one_row_are_not_a_field_conflict() {
    let base = Database::parse(&cff(&[(2004, 1, item_stats(1, 100, 50))])).unwrap();
    let a = overlay(
        "a",
        2004,
        r#"{ "rows": [ { "key": 1, "fields": { "Life": 150 } } ] }"#,
    );
    let b = overlay(
        "b",
        2004,
        r#"{ "rows": [ { "key": 1, "fields": { "Mana": 90 } } ] }"#,
    );
    let report = merge_text_overlays(base, &[a, b]).unwrap();
    assert_eq!(item_field(&report.database, 1, "Life"), Some(150));
    assert_eq!(item_field(&report.database, 1, "Mana"), Some(90));
    // The row is still reported (two mods write it) but no field is contested.
    assert_eq!(report.conflicts.len(), 1);
    assert!(report.conflicts[0].contested_fields.is_empty());
}

#[test]
fn a_row_the_baseline_lacks_is_appended() {
    let base = base_db();
    let m = overlay(
        "m",
        2002,
        r#"{ "rows": [ { "key": 77, "fields": { "ManaUsage": 5, "TargetType": 3 } } ] }"#,
    );
    let report = merge_text_overlays(base, &[m]).unwrap();
    assert_eq!(report.rows_added, 1);
    assert_eq!(report.database.table(2002).unwrap().len(), 3);
    assert_eq!(spell_field(&report.database, 77, "ManaUsage"), Some(5));
    assert_eq!(report.chunks[0].rows_added, 1);
    // The added record is a whole record at the chunk's stride.
    let added = report.database.table(2002).unwrap().records.last().unwrap();
    assert_eq!(added.bytes().len(), 76);
}

#[test]
fn a_field_alias_addresses_the_canonical_field() {
    let base = base_db();
    // `ManaCost` is the alias of `ManaUsage`.
    let m = overlay(
        "m",
        2002,
        r#"{ "rows": [ { "key": 2, "fields": { "ManaCost": 7 } } ] }"#,
    );
    let report = merge_text_overlays(base, &[m]).unwrap();
    assert_eq!(spell_field(&report.database, 2, "ManaUsage"), Some(7));
}

#[test]
fn a_bad_overlay_is_refused_with_the_chunk_the_row_and_the_field() {
    // An unknown field name.
    let err = TextOverlay::parse(
        2002,
        br#"{ "rows": [ { "key": 1, "fields": { "NoSuchField": 1 } } ] }"#,
    )
    .unwrap_err();
    assert!(err.contains("2002"), "{err}");
    assert!(err.contains("row 0"), "{err}");
    assert!(err.contains("NoSuchField"), "{err}");
    // A value out of the field's range.
    let err = TextOverlay::parse(
        2002,
        br#"{ "rows": [ { "key": 1, "fields": { "TargetType": 300 } } ] }"#,
    )
    .unwrap_err();
    assert!(
        err.contains("TargetType") && err.contains("0..=255"),
        "{err}"
    );
    // A key outside the identity field's width.
    let err = TextOverlay::parse(
        2002,
        br#"{ "rows": [ { "key": 70000, "fields": { "ManaUsage": 1 } } ] }"#,
    )
    .unwrap_err();
    assert!(err.contains("u16"), "{err}");
    // A file that disagrees with its own name.
    let err = TextOverlay::parse(2002, br#"{ "chunk": 2003, "rows": [] }"#).unwrap_err();
    assert!(err.contains("not its own id"), "{err}");
    // A chunk with no field map.
    let err = TextOverlay::parse(9999, br#"{ "rows": [] }"#).unwrap_err();
    assert!(err.contains("no field map"), "{err}");
    // A row with no fields.
    let err =
        TextOverlay::parse(2002, br#"{ "rows": [ { "key": 1, "fields": {} } ] }"#).unwrap_err();
    assert!(err.contains("sets no field"), "{err}");
    // A string longer than its field.
    let long = "x".repeat(50);
    let err = TextOverlay::parse(
        2024,
        format!(r#"{{ "rows": [ {{ "key": 1, "fields": {{ "Description": "{long}" }} }} ] }}"#)
            .as_bytes(),
    )
    .unwrap_err();
    assert!(err.contains("Description"), "{err}");
}

#[test]
fn the_conflict_report_lists_the_plan_order_and_the_rows() {
    let root = scratch("report");
    mod_dir(&root, "mods/a", r#"{ "id": "a" }"#);
    mod_dir(&root, "mods/b", r#"{ "id": "b" }"#);
    list(&root, &[("a", "mods/a"), ("b", "mods/b")]);
    write(
        &root,
        "mods/a/data/2002.json",
        br#"{ "rows": [
            { "key": 1, "fields": { "ManaUsage": 11 } },
            { "key": 2, "fields": { "ManaUsage": 12 } }
        ] }"#,
    );
    write(
        &root,
        "mods/b/data/2002.json",
        br#"{ "rows": [ { "key": 1, "fields": { "ManaUsage": 21 } } ] }"#,
    );
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    let merge = plan.merge_overlays(base_db()).unwrap();
    let report = conflict_report(&plan, &merge);
    assert_eq!(report.order, vec!["a".to_string(), "b".to_string()]);
    assert_eq!(report.rows.len(), 1);
    assert_eq!(report.rows[0].key, 1);
    assert_eq!(report.rows[0].winner(), Some("b"));
    assert_eq!(report.single_writer_rows, 1, "row 2 has one writer");
    assert_eq!(report.for_chunk(2002).len(), 1);
    assert_eq!(
        report.mods_involved(),
        vec!["a".to_string(), "b".to_string()]
    );
    // What the merge produced: the later mod's value.
    assert_eq!(spell_field(&merge.database, 1, "ManaUsage"), Some(21));
}

#[test]
fn a_data_file_not_named_by_chunk_id_is_refused() {
    let root = scratch("bad-name");
    mod_dir(&root, "mods/a", r#"{ "id": "a" }"#);
    list(&root, &[("a", "mods/a")]);
    write(&root, "mods/a/data/spells.json", br#"{ "rows": [] }"#);
    let plan = LoadPlan::build(&root).unwrap().unwrap();
    let err = plan.merge_overlays(base_db()).unwrap_err();
    let text = err.to_string();
    assert!(text.contains("spells.json"), "{text}");
    assert!(text.contains("<chunk id>.json"), "{text}");
}

#[test]
fn the_merge_is_deterministic() {
    let base = base_db();
    let a = overlay(
        "a",
        2002,
        r#"{ "rows": [ { "key": 1, "fields": { "ManaUsage": 50 } } ] }"#,
    );
    let b = overlay(
        "b",
        2002,
        r#"{ "rows": [ { "key": 1, "fields": { "ManaUsage": 60 } } ] }"#,
    );
    let one = merge_text_overlays(base.clone(), &[a.clone(), b.clone()]).unwrap();
    let two = merge_text_overlays(base, &[a, b]).unwrap();
    let bytes = |db: &Database| -> Vec<u8> {
        db.table(2002)
            .unwrap()
            .records
            .iter()
            .flat_map(|r| r.bytes().to_vec())
            .collect()
    };
    assert_eq!(bytes(&one.database), bytes(&two.database));
    assert_eq!(one.conflicts, two.conflicts);
}

// ---------------------------------------------------------------------------------------------
// The corpus: a real mod folder laid out the way the editor writes it
// ---------------------------------------------------------------------------------------------

#[test]
fn a_real_install_merges_a_real_row() {
    let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
    else {
        println!("skip: SPELLFORCE_INSTALL unset");
        return;
    };
    let base_path = {
        let shard = install.join("shard0").join("data").join("GameData.cff");
        if shard.is_file() {
            shard
        } else {
            install.join("data").join("GameData.cff")
        }
    };
    if !base_path.is_file() {
        println!("skip: no GameData.cff under the install");
        return;
    }
    let base = Database::load(&base_path).unwrap();
    let (id, before, base_len, base_bytes) = {
        let Some(spells) = base.table(2002) else {
            println!("skip: the database has no spells chunk");
            return;
        };
        let Some(first) = spells.records.first() else {
            println!("skip: the spells chunk is empty");
            return;
        };
        let id = first.u16("SpellID").unwrap();
        let before = first.u16("ManaUsage").unwrap();
        let bytes: Vec<Vec<u8>> = spells.records.iter().map(|r| r.bytes().to_vec()).collect();
        (id, before, spells.len(), bytes)
    };
    let after = before.wrapping_add(1);
    let json =
        format!(r#"{{ "rows": [ {{ "key": {id}, "fields": {{ "ManaUsage": {after} }} }} ] }}"#);
    let m = overlay("corpus", 2002, &json);
    let report = merge_text_overlays(base, &[m]).unwrap();
    assert_eq!(
        spell_field(&report.database, id, "ManaUsage"),
        Some(u64::from(after))
    );
    assert_eq!(report.rows_written, 1);
    assert_eq!(report.rows_added, 0);
    // Every other spell keeps its bytes: the merge touched one row of one field.
    let merged = report.database.table(2002).unwrap();
    assert_eq!(merged.len(), base_len);
    let changed = merged
        .records
        .iter()
        .zip(base_bytes.iter())
        .filter(|(a, b)| a.bytes() != b.as_slice())
        .count();
    assert_eq!(changed, 1);
}
