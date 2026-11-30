// SPDX-License-Identifier: GPL-3.0-or-later
//! SFSF folder compatibility: authored minimal building shapes, the framework's allowlist and the
//! ordinary mod load path. No third-party mod file or game data is read.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_data::Database;
use sf_mod::sfsf::read_folder;
use sf_mod::{merge_text_overlays, ModFiles, ModOverlay, ModSet, MAX_OUTLINES};
use std::path::{Path, PathBuf};

// Authored equivalents of the delivered hut/warhall overall extents, reduced to one rectangle
// each. They are not copies of the modder's polygons.
const HUT: &str = r#"{
  "id": 215, "race": 1, "health": 120, "flags": 1,
  "name_id": 0, "description_id": 0, "slot_count": 0, "can_enter": false,
  "building_required": 0, "center_x": 0, "center_y": 500,
  "collisions": [{ "shadow": true, "points": [
    {"x": -280, "y": -490}, {"x": 280, "y": -490},
    {"x": 280, "y": 210}, {"x": -280, "y": 210}
  ] }],
  "resources": {"list": [], "number": 0}
}"#;
const WARHALL: &str = r#"{
  "id": 214, "race": 1, "health": 240, "flags": 1,
  "name_id": 0, "description_id": 0, "slot_count": 0, "can_enter": false,
  "building_required": 0, "center_x": 0, "center_y": 500,
  "collisions": [{ "shadow": true, "points": [
    {"x": -490, "y": -490}, {"x": 490, "y": -490},
    {"x": 490, "y": 560}, {"x": -490, "y": 560}
  ] }],
  "resources": {"list": [], "number": 0}
}"#;

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-mod-sfsf-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write(root: &Path, rel: &str, bytes: &[u8]) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn manifest(root: &Path, folder: &str, id: &str) {
    write(
        root,
        &format!("{folder}/sfmod.json"),
        format!(r#"{{"id":"{id}","name":"{id}","version":"1.0.0"}}"#).as_bytes(),
    );
}

fn list(root: &Path, entries: &[(&str, &str)]) {
    let body = entries
        .iter()
        .map(|(id, path)| format!(r#"{{"id":"{id}","path":"{path}"}}"#))
        .collect::<Vec<_>>()
        .join(",");
    write(
        root,
        "mods.json",
        format!(r#"{{"mods":[{body}]}}"#).as_bytes(),
    );
}

fn empty_cff(root: &Path) -> PathBuf {
    let mut image = Vec::new();
    image.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
    image.extend_from_slice(&2u32.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    let path = root.join("GameData.cff");
    std::fs::write(&path, image).unwrap();
    path
}

fn empty_database() -> Database {
    let mut image = Vec::new();
    image.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
    image.extend_from_slice(&2u32.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    image.extend_from_slice(&0u32.to_le_bytes());
    Database::parse(&image).unwrap()
}

fn building_rows(db: &Database, id: u16) -> Vec<&sf_data::Record> {
    db.table(2030)
        .unwrap()
        .iter()
        .filter(|row| row.u16("BuildingID") == Some(id))
        .collect()
}

#[test]
fn the_folder_reader_loads_only_sfsf_502_rc_formats_and_warns_about_the_rest() {
    let root = scratch("allowlist");
    write(
        &root,
        "sfsf/sfsf_buildings/buildings/beast_hut.json",
        HUT.as_bytes(),
    );
    write(
        &root,
        "sfsf/sfsf_buildings/buildings/beast_warhall.json",
        WARHALL.as_bytes(),
    );
    write(
        &root,
        "sfsf/screens.json",
        br#"{"000_Greyfell":"loading_greyfell.msb"}"#,
    );
    write(
        &root,
        "sfsf/campaigns/demo.json",
        br#"{"name":"Demo","campaign_folder":"demo","start_map":"demo_start"}"#,
    );
    write(&root, "sfsf/abilities/nightfall.json", br#"{"grants":[]}"#);
    write(&root, "sfsf/heroes/elenine.json", br#"{"creo_id":2976}"#);
    write(&root, "sfsf/weapon_types/orb.json", br#"{"id":22}"#);

    let files = ModFiles::open(&root).unwrap();
    let read = read_folder(&files, "sfsf_buildings").unwrap();
    assert_eq!(read.screens.len(), 1);
    assert_eq!(read.screens[0].map_name, "greyfell");
    assert_eq!(read.campaigns.len(), 1);
    assert_eq!(read.campaigns[0].def.name, "Demo");
    assert_eq!(
        read.overlays.len(),
        6,
        "three overlays for each of two buildings"
    );
    for format in ["abilities", "heroes", "weapon_types"] {
        assert!(
            read.warnings.iter().any(|warning| {
                warning.contains("unknown SFSF format")
                    && warning.contains(&format!("sfsf/{format}"))
            }),
            "{:?}",
            read.warnings
        );
    }

    let merged = merge_text_overlays(
        empty_database(),
        &[ModOverlay {
            mod_id: "sfsf_buildings".into(),
            overlays: read.overlays,
        }],
    )
    .unwrap()
    .database;
    let hut = merged
        .table(2029)
        .unwrap()
        .iter()
        .find(|row| row.u16("BuildingID") == Some(215))
        .unwrap();
    assert_eq!(hut.u8("RaceID"), Some(1));
    assert_eq!(hut.u16("LifePoints"), Some(120));
    assert_eq!(hut.u8("OutlineCount"), Some(1));
    assert_eq!(hut.i16("CenterOfRotationY"), Some(500));
    assert_eq!(hut.u8("WorkerPlaces"), Some(0));
    assert_eq!(hut.u8("MaxWorkers"), Some(0));
    assert_eq!(
        building_rows(&merged, 215)[0].points(),
        vec![(-280, -490), (280, -490), (280, 210), (-280, 210)]
    );
    assert_eq!(building_rows(&merged, 215)[0].u8("bCastShadow"), Some(1));
    assert_eq!(
        building_rows(&merged, 214)[0].points(),
        vec![(-490, -490), (490, -490), (490, 560), (-490, 560)]
    );
    assert!(merged
        .table(2031)
        .unwrap()
        .iter()
        .all(|row| row.u16("BuildingID") != Some(215)));
}

#[test]
fn a_later_mods_data_row_wins_but_the_earlier_sfsf_outline_survives() {
    let root = scratch("load-order");
    let cff = empty_cff(&root);
    manifest(&root, "a", "a");
    write(&root, "a/sfsf/a/buildings/hut.json", HUT.as_bytes());
    manifest(&root, "b", "b");
    write(
        &root,
        "b/data/2029.json",
        br#"{ "rows": [ { "key": 215, "fields": { "LifePoints": 321 } } ] }"#,
    );
    write(&root, "b/sfsf/screens.json", br#"{"greyfell":"later.msb"}"#);
    list(&root, &[("a", "a"), ("b", "b")]);

    let set = ModSet::resolve(&root);
    assert_eq!(
        set.sfsf_campaign_roots(),
        vec![root.join("a"), root.join("b")]
    );
    let screens = set.sfsf_screens().unwrap();
    assert_eq!(screens.len(), 1);
    assert_eq!(screens[0].msb_file, "later.msb");
    let merged = set.load_database(&cff).unwrap();
    let hut = merged
        .table(2029)
        .unwrap()
        .iter()
        .find(|row| row.u16("BuildingID") == Some(215))
        .unwrap();
    assert_eq!(hut.u16("LifePoints"), Some(321));
    assert_eq!(building_rows(&merged, 215).len(), 1);
    assert_eq!(building_rows(&merged, 215)[0].points().len(), 4);
}

#[test]
fn unknown_formats_are_warnings_not_guessed_rows() {
    let root = scratch("warnings");
    manifest(&root, "a", "a");
    write(&root, "a/sfsf/abilities/x.json", br#"{"anything":1}"#);
    write(&root, "a/sfsf/heroes/x.json", br#"{"anything":1}"#);
    write(&root, "a/sfsf/weapon_types/x.json", br#"{"anything":1}"#);
    write(&root, "a/sfsf/other/buildings/x.json", HUT.as_bytes());
    write(&root, "a/sfsf/native.sfm", b"MZ");
    list(&root, &[("a", "a")]);
    let set = ModSet::resolve(&root);
    let warnings = set.sfsf_warnings();
    assert_eq!(
        warnings
            .iter()
            .filter(|w| w.contains("unknown SFSF format"))
            .count(),
        4
    );
    assert!(warnings.iter().any(|w| w.contains("sfsf/other")));
    assert!(warnings.iter().any(|w| w.contains("native SFSF plugin")));
}

#[test]
fn unrepresentable_or_duplicate_buildings_are_errors_not_silent_truncation() {
    let root = scratch("invalid");
    write(&root, "sfsf/a/buildings/hut.json", HUT.as_bytes());
    write(&root, "sfsf/a/buildings/copy.json", HUT.as_bytes());
    let files = ModFiles::open(&root).unwrap();
    assert!(read_folder(&files, "a")
        .unwrap_err()
        .contains("declared by more than one JSON"));

    let mut collisions = String::from(r#"{"id":216,"collisions":["#);
    for i in 0..=MAX_OUTLINES {
        if i > 0 {
            collisions.push(',');
        }
        collisions.push_str(r#"{"points":[{"x":0,"y":0},{"x":140,"y":0},{"x":0,"y":140}]}"#);
    }
    collisions.push_str("]}");
    write(&root, "sfsf/a/buildings/hut.json", collisions.as_bytes());
    std::fs::remove_file(root.join("sfsf/a/buildings/copy.json")).unwrap();
    assert!(read_folder(&ModFiles::open(&root).unwrap(), "a")
        .unwrap_err()
        .contains("the maximum is"));
}

#[test]
fn sfsf_resource_names_use_the_frameworks_good_ids() {
    let root = scratch("resources");
    write(
        &root,
        "sfsf/a/buildings/costs.json",
        br#"{
            "id": 216,
            "resources": {"list": [
                {"type":"wood","amount":11}, {"type":"stone","amount":12},
                {"type":"moonsilver","amount":13}, {"type":"food","amount":14}
            ]}
        }"#,
    );
    // SFSF's `MAX_RESOURCES` is 5 per file (mods25), so the eight names go in two buildings.
    write(
        &root,
        "sfsf/a/buildings/costs2.json",
        br#"{
            "id": 217,
            "resources": {"list": [
                {"type":"iron","amount":15}, {"type":"aria","amount":16},
                {"type":"lenya","amount":17}, {"type":"unknown","amount":18}
            ]}
        }"#,
    );
    let read = read_folder(&ModFiles::open(&root).unwrap(), "a").unwrap();
    let db = merge_text_overlays(
        empty_database(),
        &[ModOverlay {
            mod_id: "a".into(),
            overlays: read.overlays,
        }],
    )
    .unwrap()
    .database;
    let costs: Vec<(u8, u16)> = db
        .table(2031)
        .unwrap()
        .iter()
        .map(|row| (row.u8("GoodID").unwrap(), row.u16("Amount").unwrap()))
        .collect();
    assert_eq!(
        costs,
        vec![
            (1, 11),
            (2, 12),
            (4, 13),
            (5, 14),
            (7, 15),
            (18, 16),
            (19, 17),
            (0, 0),
        ]
    );
}

#[test]
fn a_direct_2030_outline_file_reaches_the_database_reader() {
    let root = scratch("direct-overlay");
    let cff = empty_cff(&root);
    manifest(&root, "a", "a");
    write(
        &root,
        "a/data/2030.json",
        br#"{
            "outline_sets": [{ "key": 214, "rows": [{
                "fields": {"OutlineID":1,"bCastShadow":1},
                "points":[[-490,-490],[490,-490],[490,560],[-490,560]]
            }] }]
        }"#,
    );
    list(&root, &[("a", "a")]);
    let db = ModSet::resolve(&root).load_database(&cff).unwrap();
    assert_eq!(building_rows(&db, 214)[0].u8("Count"), Some(4));
    assert_eq!(building_rows(&db, 214)[0].points().len(), 4);
}
