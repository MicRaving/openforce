// SPDX-License-Identifier: GPL-3.0-or-later
//! A bool option that switches a folder of database overlays (`"overlays": [{ "option", "data" }]`
//! in `sfmod.json`, `docs/MODS.md` 4a): off, the database is the one the mod's own `data/` files
//! make, byte for byte; on, the folder's rows merge after them; the option is part of the set's
//! identity; and a save's label names the option. Every tree here is authored by this test, so
//! no installation is needed.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_data::Database;
use sf_mod::{ModManifest, ModSet};
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-mod-optov-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    root
}

fn write(root: &Path, rel: &str, text: &str) {
    let path = root.join(rel);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, text).unwrap();
}

/// A ChunkFile v2 image with one `item_stats` chunk of two rows (`ItemID` at 0, `Life` at 10).
fn cff() -> Vec<u8> {
    let row = |id: u16, life: i16| {
        let mut r = vec![0u8; 36];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[10..12].copy_from_slice(&life.to_le_bytes());
        r
    };
    let payload = [row(1, 100), row(2, 200)].concat();
    let mut out = Vec::new();
    out.extend_from_slice(&0xDD72_DD12u32.to_le_bytes());
    out.extend_from_slice(&2u32.to_le_bytes());
    for _ in 0..3 {
        out.extend_from_slice(&0u32.to_le_bytes());
    }
    out.extend_from_slice(&2004u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&payload);
    out
}

fn life(db: &Database, id: u16) -> i16 {
    db.table(2004)
        .unwrap()
        .records
        .iter()
        .find(|r| r.bytes().get(..2).map(|b| u16::from_le_bytes([b[0], b[1]])) == Some(id))
        .and_then(|r| r.i16("Life"))
        .unwrap()
}

const MANIFEST: &str = r#"{
  "id": "m", "name": "m", "version": "1.0",
  "options": [ { "key": "extra", "label": "extra rows", "kind": "bool", "default": 0 } ],
  "overlays": [ { "option": "extra", "data": "data/extra" } ]
}"#;

/// A mount root holding mod `m` (its own `data/` row, and the bound folder when `bound`), the
/// list naming it, and the install database. Returns (mount root, `GameData.cff` path).
fn world(name: &str, bound: bool, default_on: bool) -> (PathBuf, PathBuf) {
    let root = scratch(name);
    let manifest = if default_on {
        MANIFEST.replace(r#""default": 0"#, r#""default": 1"#)
    } else {
        MANIFEST.to_string()
    };
    write(&root, "mods/m/sfmod.json", &manifest);
    write(
        &root,
        "mods/m/data/2004.json",
        r#"{ "rows": [ { "key": 2, "fields": { "Life": 222 } } ] }"#,
    );
    if bound {
        write(
            &root,
            "mods/m/data/extra/2004.json",
            r#"{ "rows": [ { "key": 1, "fields": { "Life": 111 } } ] }"#,
        );
    }
    write(
        &root,
        "mods.json",
        r#"{ "mods": [ { "id": "m", "path": "mods/m" } ] }"#,
    );
    let cff_path = root.join("GameData.cff");
    std::fs::write(&cff_path, cff()).unwrap();
    (root, cff_path)
}

#[test]
fn the_bound_folder_loads_only_while_its_option_is_on() {
    let (root, cff_path) = world("on-off", true, false);
    let set = ModSet::resolve_with(&root, None);
    assert_eq!(set.ids(), ["m"], "{:?}", set.notes());

    // The manifest's default is off: the mod's own rows only.
    let off = set.load_database(&cff_path).unwrap();
    assert_eq!(life(&off, 1), 100, "the bound row is not merged");
    assert_eq!(life(&off, 2), 222, "the mod's own data/ is always merged");

    let on = set
        .clone()
        .with_option("m", "extra", 1)
        .load_database(&cff_path)
        .unwrap();
    assert_eq!(life(&on, 1), 111);
    assert_eq!(life(&on, 2), 222);

    // An option given as 0 over a default of 1 switches it off again.
    let (root2, cff2) = world("default-on", true, true);
    let dflt = ModSet::resolve_with(&root2, None);
    assert_eq!(
        life(&dflt.load_database(&cff2).unwrap(), 1),
        111,
        "the default is on"
    );
    let forced_off = dflt
        .with_option("m", "extra", 0)
        .load_database(&cff2)
        .unwrap();
    assert_eq!(life(&forced_off, 1), 100);
}

#[test]
fn off_is_byte_identical_to_a_mod_without_the_folder() {
    let (root, cff_path) = world("identical-bound", true, false);
    let (plain_root, plain_cff) = world("identical-plain", false, false);
    let off = ModSet::resolve_with(&root, None)
        .load_database(&cff_path)
        .unwrap();
    let plain = ModSet::resolve_with(&plain_root, None)
        .load_database(&plain_cff)
        .unwrap();
    assert_eq!(
        sf_data::dump::dump_string(&off),
        sf_data::dump::dump_string(&plain)
    );
    // And a set that lists no mod at all is the install's own database.
    let none = scratch("identical-none");
    write(&none, "mods.json", r#"{ "mods": [] }"#);
    let base = Database::load(&cff_path).unwrap();
    let empty = ModSet::resolve_with(&none, None)
        .load_database(&cff_path)
        .unwrap();
    assert_eq!(
        sf_data::dump::dump_string(&empty),
        sf_data::dump::dump_string(&base)
    );
}

#[test]
fn the_option_is_part_of_the_sets_identity_and_a_saves_label_names_it() {
    let (root, _) = world("identity", true, false);
    let off = ModSet::resolve_with(&root, None);
    let on = off.clone().with_option("m", "extra", 1);
    assert_eq!(off.hash().len(), 16);
    assert_ne!(
        off.hash(),
        on.hash(),
        "a peer with the option on differs from one with it off"
    );
    // The same state is the same identity.
    assert_eq!(on.hash(), off.clone().with_option("m", "extra", 1).hash());
    assert_eq!(off.hash(), off.clone().with_option("m", "extra", 0).hash());
    // The label a save records: only an option that is on, with the mod and the key.
    assert_eq!(on.overlay_labels(), ["m (option extra)"]);
    assert!(off.overlay_labels().is_empty());
    assert_eq!(
        off.overlay_options(),
        [("m".to_string(), "extra".to_string(), false)]
    );
    // A mod without a binding hashes without any option text: it is the same with any value.
    let plain = scratch("identity-plain");
    write(
        &plain,
        "mods/p/sfmod.json",
        r#"{ "id": "p", "version": "1" }"#,
    );
    write(
        &plain,
        "mods.json",
        r#"{ "mods": [ { "id": "p", "path": "mods/p" } ] }"#,
    );
    let p = ModSet::resolve_with(&plain, None);
    assert_eq!(p.hash(), p.clone().with_option("p", "anything", 1).hash());
}

#[test]
fn a_binding_must_name_a_bool_option_and_a_folder_below_data() {
    let parse = |overlays: &str| {
        let text = format!(
            r#"{{ "id": "m", "options": [
                 {{ "key": "extra", "label": "e", "kind": "bool", "default": 0 }},
                 {{ "key": "n", "label": "n", "kind": "int", "min": 0, "max": 3, "default": 0 }} ],
               "overlays": {overlays} }}"#
        );
        ModManifest::parse(text.as_bytes())
    };
    let ok = parse(r#"[ { "option": "extra", "data": "data/wares" } ]"#).unwrap();
    assert_eq!(ok.overlays.len(), 1);
    assert_eq!(ok.overlays[0].option, "extra");
    assert_eq!(ok.overlays[0].data, "data/wares");
    for (bad, why) in [
        (
            r#"[ { "option": "missing", "data": "data/x" } ]"#,
            "names no option",
        ),
        (
            r#"[ { "option": "n", "data": "data/x" } ]"#,
            "not a bool option",
        ),
        (
            r#"[ { "option": "extra", "data": "data" } ]"#,
            "below `data/`",
        ),
        (
            r#"[ { "option": "extra", "data": "script/x" } ]"#,
            "below `data/`",
        ),
        (
            r#"[ { "option": "extra", "data": "data/../x" } ]"#,
            "below `data/`",
        ),
        (
            r#"[ { "option": "extra", "data": "data\\x" } ]"#,
            "below `data/`",
        ),
        (
            r#"[ { "option": "extra", "data": "data/a" }, { "option": "extra", "data": "data/a" } ]"#,
            "bound twice",
        ),
        (r#"{ "option": "extra" }"#, "must be an array"),
    ] {
        let err = parse(bad).unwrap_err();
        assert!(err.contains(why), "{bad}: {err}");
    }
}
