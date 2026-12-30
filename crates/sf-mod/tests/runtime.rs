// SPDX-License-Identifier: GPL-3.0-or-later
//! The runtime mod set (`docs/MODS.md` §3a/§7): resolve, merge, mount and the mod-set hash.
//!
//! Every tree is authored here in a scratch folder, so no installation is needed: the base
//! database is a synthetic CFF the test writes (the same ChunkFile v2 shape `overlay.rs` uses),
//! and the mods are folders under a generated mount root.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_data::Database;
use sf_io::vfs::Vfs;
use sf_mod::{mods_root, ModSet};
use std::path::{Path, PathBuf};

fn scratch(name: &str) -> PathBuf {
    let root = std::env::temp_dir().join(format!("sf-mod-runtime-{}-{name}", std::process::id()));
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

fn manifest(root: &Path, folder: &str, id: &str, version: &str) {
    write(
        root,
        &format!("{folder}/sfmod.json"),
        format!(r#"{{ "id": "{id}", "version": "{version}", "name": "{id}" }}"#).as_bytes(),
    );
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

/// A ChunkFile **v2** image (12-byte descriptors), the schema `GameData.cff` uses.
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

/// A record of chunk 2005 (`creature_parameters`, 47 bytes) whose `CreoID` is `creo` and whose
/// other fields are zero (Level 0, Stamina 0), so an overlay's value is the only thing that moves.
fn creo(creo: u16) -> Vec<u8> {
    let mut r = vec![0u8; 47];
    r[0..2].copy_from_slice(&creo.to_le_bytes());
    r
}

/// `Stamina`'s offset in the creature row (the field map's column), used to read the overlay's
/// effect back out of the merged database.
fn stamina_of(db: &Database, creo_id: u16) -> Option<i16> {
    let table = db.table(2005)?;
    table
        .iter()
        .find(|r| r.u16("CreoID") == Some(creo_id))
        .and_then(|r| r.i16("Stamina"))
}

fn base_database(root: &Path) -> PathBuf {
    // One creature row: CreoID 7, Stamina at the field map's offset.
    let image = cff(&[(2005, 0, creo(7))]);
    let path = root.join("GameData.cff");
    std::fs::write(&path, image).unwrap();
    path
}

/// No `mods.json`: the empty set, and the database is exactly the baseline the file holds.
#[test]
fn an_absent_list_is_the_plain_set_and_the_plain_database() {
    let root = scratch("plain");
    let cff_path = base_database(&root);
    let set = ModSet::resolve(&root);
    assert!(set.is_empty());
    assert!(set.ids().is_empty());
    assert_eq!(set.hash(), "", "the empty set's hash is the empty string");
    assert_eq!(
        set.notes(),
        &[] as &[String],
        "the plain game is not a note"
    );
    let plain = Database::load(&cff_path).unwrap();
    let through = set.load_database(&cff_path).unwrap();
    assert_eq!(through.tables.len(), plain.tables.len());
    assert_eq!(stamina_of(&through, 7), stamina_of(&plain, 7));
    assert!(set.mount(&mut Vfs::new()).is_empty(), "nothing to mount");
}

/// A list that does not validate is the empty set with every problem in the notes: a run never
/// starts on half a mod set.
#[test]
fn an_invalid_list_is_empty_and_names_the_problems() {
    let root = scratch("invalid");
    manifest(&root, "a", "a", "1");
    // `a` depends on `b`, which is not listed.
    write(
        &root,
        "a/sfmod.json",
        br#"{ "id": "a", "version": "1", "depends": ["b"] }"#,
    );
    list(&root, &[("a", "a")]);
    let set = ModSet::resolve(&root);
    assert!(set.is_empty());
    let joined = set.notes().join("\n");
    assert!(joined.contains("depends on \"b\""), "{joined}");
}

/// The overlay of one mod reaches the database through `load_database`, and the hash is stable
/// across two resolves and changes when a file of the mod changes.
#[test]
fn the_overlay_reaches_the_database_and_the_hash_tracks_the_files() {
    let root = scratch("merge");
    let cff_path = base_database(&root);
    let base = Database::load(&cff_path).unwrap();
    assert_eq!(stamina_of(&base, 7), Some(0));

    manifest(&root, "more_life", "more_life", "1.0");
    write(
        &root,
        "more_life/data/2005.json",
        br#"{ "rows": [ { "key": 7, "fields": { "Stamina": 250 } } ] }"#,
    );
    list(&root, &[("more_life", "more_life")]);

    let set = ModSet::resolve(&root);
    assert!(!set.is_empty());
    assert_eq!(set.ids(), vec!["more_life".to_string()]);
    let merged = set.load_database(&cff_path).unwrap();
    assert_eq!(stamina_of(&merged, 7), Some(250), "the overlay's value");
    // A row the overlay does not name keeps its baseline value (no field merged away).
    assert_eq!(merged.table(2005).map(|t| t.len()), Some(1));

    // Stable: resolving the same tree again gives the same hash.
    assert_eq!(set.hash(), ModSet::resolve(&root).hash());
    assert_eq!(set.hash().len(), 16, "sixteen hex digits");

    // One byte of the mod's own files changes the hash.
    let before = set.hash();
    write(&root, "more_life/data/notes.txt", b"first");
    let edited = ModSet::resolve(&root);
    let edited_hash = edited.hash();
    assert_ne!(before, edited_hash, "an edited file changes the set");
    write(&root, "more_life/data/notes.txt", b"second");
    assert_ne!(edited_hash, edited.hash(), "the bytes, not the name");

    // The folder's location is not part of it: a copy elsewhere is the same set.
    let copy = scratch("merge-copy");
    manifest(&copy, "more_life", "more_life", "1.0");
    write(
        &copy,
        "more_life/data/2005.json",
        br#"{ "rows": [ { "key": 7, "fields": { "Stamina": 250 } } ] }"#,
    );
    write(&copy, "more_life/data/notes.txt", b"second");
    list(&copy, &[("more_life", "more_life")]);
    assert_eq!(ModSet::resolve(&root).hash(), ModSet::resolve(&copy).hash());

    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&copy);
}

/// The mods mount after whatever the caller mounted first: the later mount wins, so the mod's
/// `script/` copy shadows the base one. Mounting twice is harmless (same keys).
#[test]
fn a_mods_tree_shadows_the_base_it_mounts_after() {
    let root = scratch("mount");
    let base = root.join("base");
    write(&base, "script/conuserinit.lua", b"base init");
    manifest(&root, "shadow", "shadow", "1");
    write(&root, "shadow/script/conuserinit.lua", b"mod init");
    write(&root, "shadow/texture/mod.tga", b"texture");
    list(&root, &[("shadow", "shadow")]);

    let set = ModSet::resolve(&root);
    let mut vfs = Vfs::new();
    vfs.add_directory("", &base).unwrap();
    assert_eq!(
        vfs.read_virtual("script/conuserinit.lua").unwrap(),
        b"base init"
    );
    let notes = set.mount(&mut vfs);
    assert_eq!(
        vfs.read_virtual("script/conuserinit.lua").unwrap(),
        b"mod init",
        "the mod's copy shadows the base: {notes:?}"
    );
    assert_eq!(vfs.read_virtual("texture/mod.tga").unwrap(), b"texture");

    // Unmounting is not a feature; mounting on top again is, and it changes no key.
    let again = set.mount(&mut vfs);
    assert_eq!(
        vfs.read_virtual("script/conuserinit.lua").unwrap(),
        b"mod init",
        "{again:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// The load order is the shadow order: two mods write the same script key, the later one serves.
#[test]
fn the_later_mod_wins_the_shared_key() {
    let root = scratch("order");
    let base = root.join("base");
    write(&base, "script/x.lua", b"base");
    manifest(&root, "first", "first", "1");
    manifest(&root, "second", "second", "1");
    write(&root, "first/script/x.lua", b"first");
    write(&root, "second/script/x.lua", b"second");
    list(&root, &[("first", "first"), ("second", "second")]);

    let set = ModSet::resolve(&root);
    assert_eq!(set.ids(), vec!["first".to_string(), "second".to_string()]);
    let mut vfs = Vfs::new();
    vfs.add_directory("", &base).unwrap();
    set.mount(&mut vfs);
    assert_eq!(vfs.read_virtual("script/x.lua").unwrap(), b"second");
    let _ = std::fs::remove_dir_all(&root);
}

/// A folder mod in `mods/` with no list entry loads by itself: discovered, mounted after the
/// base (its script shadows the base copy), and one source per id when a package of the same id
/// sits beside it (the folder wins).
#[test]
fn an_unlisted_folder_mod_loads_and_shadows_the_base_once() {
    let root = scratch("auto");
    let base = root.join("base");
    write(&base, "script/conuserinit.lua", b"base init");
    manifest(&root, "mods/edit-copy", "shared", "2");
    write(
        &root,
        "mods/edit-copy/script/conuserinit.lua",
        b"folder init",
    );
    // A package of the same id, with its own copy: it must not be mounted at all.
    let packed = root.join("mods/shared.ofpak");
    let bytes = sf_mod::package::build(
        "shared",
        "1",
        None,
        vec![
            (
                "sfmod.json".to_string(),
                br#"{"id":"shared","version":"1"}"#.to_vec(),
            ),
            (
                "script/conuserinit.lua".to_string(),
                b"packed init".to_vec(),
            ),
        ],
    )
    .unwrap();
    std::fs::write(&packed, bytes).unwrap();

    let set = ModSet::resolve(&root);
    assert_eq!(set.ids(), vec!["shared".to_string()], "one source");
    let mut vfs = Vfs::new();
    vfs.add_directory("", &base).unwrap();
    set.mount(&mut vfs);
    assert_eq!(
        vfs.read_virtual("script/conuserinit.lua").unwrap(),
        b"folder init",
        "the folder's copy is mounted, not the package's"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// `mods_root` is the install unless `OPENFORCE_MODS_ROOT` names another root (the rule the
/// tuning layer reads at `apps/openforce/src/shell/settings.rs`). The environment is
/// process-wide, so this test sets it and restores what it found.
#[test]
fn the_mount_root_is_the_install_or_the_environment() {
    // Absolute on the system the test runs on: a drive letter is a relative name elsewhere.
    let (install, other) = if cfg!(windows) {
        (Path::new("D:/game/install"), "D:/mods-test")
    } else {
        (Path::new("/game/install"), "/mods-test")
    };
    let saved = std::env::var_os("OPENFORCE_MODS_ROOT");
    std::env::remove_var("OPENFORCE_MODS_ROOT");
    assert_eq!(mods_root(install), install.to_path_buf());
    std::env::set_var("OPENFORCE_MODS_ROOT", other);
    assert_eq!(mods_root(install), PathBuf::from(other));
    // MODREPO-01-76: a relative root is made absolute once, here, so no later join doubles.
    std::env::set_var("OPENFORCE_MODS_ROOT", "relative/mods-root");
    let relative_root = mods_root(install);
    assert!(relative_root.is_absolute(), "{relative_root:?}");
    assert!(relative_root.ends_with(Path::new("relative").join("mods-root")));
    match saved {
        Some(value) => std::env::set_var("OPENFORCE_MODS_ROOT", value),
        None => std::env::remove_var("OPENFORCE_MODS_ROOT"),
    }
}

/// The shadow note counts only what the mod shadows. A data-only mod mounted over a base whose own
/// mounts overlap (two base trees sharing keys, as the base PAKs do) shadows nothing, so no note.
/// The old count summed every overlap in the VFS and reported the base's own overlaps as the mod's.
#[test]
fn a_data_only_mod_shadows_no_key_over_an_overlapping_base() {
    let root = scratch("shadow-none");
    let base = root.join("base");
    let base2 = root.join("base2");
    write(&base, "script/a.lua", b"base a");
    write(&base, "script/b.lua", b"base b");
    write(&base2, "script/a.lua", b"second a");
    write(&base2, "script/b.lua", b"second b");
    manifest(&root, "dataonly", "dataonly", "1.0");
    write(&root, "dataonly/data/2005.json", br#"{ "rows": [] }"#);
    list(&root, &[("dataonly", "dataonly")]);

    let set = ModSet::resolve(&root);
    let mut vfs = Vfs::new();
    vfs.add_directory("", &base).unwrap();
    vfs.add_directory("", &base2).unwrap();
    let notes = set.mount(&mut vfs);
    assert!(
        notes.iter().all(|n| !n.contains("key(s)")),
        "a data-only mod shadows nothing: {notes:?}"
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// One `script/` file over a base file is one shadowed key: the base's copy is served by the mod,
/// and the note names the mod, the key and the mount it shadows (DOC-08).
#[test]
fn one_script_over_a_base_file_is_one_shadowed_key() {
    let root = scratch("shadow-one");
    let base = root.join("base");
    write(&base, "script/a.lua", b"base a");
    write(&base, "script/b.lua", b"base b");
    manifest(&root, "patch", "patch", "1.0");
    write(&root, "patch/script/a.lua", b"mod a");
    list(&root, &[("patch", "patch")]);

    let set = ModSet::resolve(&root);
    let mut vfs = Vfs::new();
    vfs.add_directory("", &base).unwrap();
    let notes = set.mount(&mut vfs);
    assert!(
        notes.iter().any(|n| n
            .starts_with("mods: patch loose tree (ours) serves script/a.lua from ")
            && n.ends_with("(the later mount wins)")),
        "the shadowed file is named: {notes:?}"
    );
    assert_eq!(vfs.read_virtual("script/a.lua").unwrap(), b"mod a");
    let _ = std::fs::remove_dir_all(&root);
}

/// DOC-08: two **packs** that carry the same file. The later pack serves it, and the note names
/// both packs and the key - a packed mod used to shadow another mod's file with only a bare count
/// in the log (and none at all when the mods were packed and nothing else overlapped).
#[test]
fn two_packs_shadowing_one_file_are_named() {
    let root = scratch("shadow-packs");
    let pack = |id: &str, bytes: &[u8]| -> Vec<u8> {
        sf_mod::package::build(
            id,
            "1.0.0",
            None,
            vec![
                (
                    "sfmod.json".to_string(),
                    format!(r#"{{ "id": "{id}", "version": "1.0.0", "name": "{id}" }}"#)
                        .into_bytes(),
                ),
                ("texture/ui_frame.tga".to_string(), bytes.to_vec()),
            ],
        )
        .unwrap()
    };
    std::fs::write(root.join("first.ofpak"), pack("first", b"first")).unwrap();
    std::fs::write(root.join("second.ofpak"), pack("second", b"second")).unwrap();
    list(
        &root,
        &[("first", "first.ofpak"), ("second", "second.ofpak")],
    );

    let set = ModSet::resolve(&root);
    assert_eq!(set.ids(), vec!["first".to_string(), "second".to_string()]);
    let mut vfs = Vfs::new();
    let notes = set.mount(&mut vfs);
    assert!(
        notes.iter().any(|n| n.contains("second package")
            && n.contains("first package")
            && n.contains("texture/ui_frame.tga")),
        "both packs and the key are named: {notes:?}"
    );
    assert_eq!(vfs.read_virtual("texture/ui_frame.tga").unwrap(), b"second");
    let _ = std::fs::remove_dir_all(&root);
}

/// The mod hash is computed on demand (a save, the options page), once per unchanged mod: a run
/// resolves the set many times and none of those reads a mod's files; a changed file computes the
/// hash again and changes the set's hash.
#[test]
fn resolving_does_not_hash_a_mod_and_the_hash_is_computed_once_per_unchanged_mod() {
    let root = scratch("hash-cache");
    manifest(&root, "mods/cached", "cached", "1.0.0");
    write(&root, "mods/cached/data/readme.txt", b"one");
    list(&root, &[("cached", "mods/cached")]);

    let dir = root.join("mods/cached");
    assert_eq!(sf_mod::mod_hashes_computed(&dir), 0);
    let first = ModSet::resolve(&root);
    assert_eq!(
        sf_mod::mod_hashes_computed(&dir),
        0,
        "resolving the set does not read a mod's files"
    );
    assert!(!first.is_empty());
    let first_hash = first.hash();
    assert_eq!(
        sf_mod::mod_hashes_computed(&dir),
        1,
        "the hash reads it once"
    );
    let second = ModSet::resolve(&root);
    let third = ModSet::resolve(&root);
    assert_eq!(second.hash(), first_hash);
    assert_eq!(third.hash(), first_hash);
    assert_eq!(
        sf_mod::mod_hashes_computed(&dir),
        1,
        "an unchanged mod is not hashed again"
    );

    // A rewritten file of another size invalidates the stamp.
    write(&root, "mods/cached/data/readme.txt", b"changed text");
    let changed = ModSet::resolve(&root);
    let changed_hash = changed.hash();
    assert_eq!(sf_mod::mod_hashes_computed(&dir), 2);
    assert_ne!(changed_hash, first_hash);
    // A new file does too.
    write(&root, "mods/cached/data/extra.txt", b"x");
    let added = ModSet::resolve(&root);
    let added_hash = added.hash();
    assert_eq!(sf_mod::mod_hashes_computed(&dir), 3);
    assert_ne!(added_hash, changed_hash);
}

/// RESTORE-01: a mod's add-on scripts are named by platform and switched by a bool option. With
/// nothing stored the manifest default decides (the layers ship off), a stored 1 turns one on, a
/// stored 0 turns an on-by-default one off, another platform gets nothing, and no mods at all
/// give nothing.
#[test]
fn addon_scripts_follow_the_platform_and_the_layer_option() {
    let root = scratch("addons");
    write(
        &root,
        "layers/sfmod.json",
        br#"{ "id": "layers", "version": "1",
             "options": [ { "key": "a", "kind": "bool" },
                          { "key": "b", "kind": "bool", "default": 1 } ],
             "addons": [ { "option": "a", "platform": 7, "script": "script/p7/a.lua" },
                         { "option": "b", "platform": 7, "script": "script/p7/B.lua" },
                         { "option": "b", "platform": 8, "script": "script/p8/b.lua" } ] }"#,
    );
    list(&root, &[("layers", "layers")]);
    let set = ModSet::resolve(&root);
    let none = |_: &str, _: &str| None;
    // Defaults: a off, b on.
    assert_eq!(set.addon_scripts(7, &none), vec!["script/p7/b.lua"]);
    assert_eq!(set.addon_scripts(8, &none), vec!["script/p8/b.lua"]);
    assert!(set.addon_scripts(9, &none).is_empty());
    // The id is the position in key order over every layer of the platform, on or off: switching
    // one layer moves no other layer's id, so a save's machine keeps its definition.
    let p7 = set.addon_layers(7, &none);
    assert_eq!(
        p7.iter()
            .map(|l| (l.id, l.key.as_str(), l.enabled))
            .collect::<Vec<_>>(),
        vec![(0, "script/p7/a.lua", false), (1, "script/p7/b.lua", true)]
    );
    // The player's stored values win over the defaults, by mod id and option key.
    let stored = |m: &str, k: &str| match (m, k) {
        ("layers", "a") => Some(1),
        ("layers", "b") => Some(0),
        _ => None,
    };
    assert_eq!(set.addon_scripts(7, &stored), vec!["script/p7/a.lua"]);
    assert!(set.addon_scripts(8, &stored).is_empty());
    let p7 = set.addon_layers(7, &stored);
    assert_eq!(
        p7.iter()
            .map(|l| (l.id, l.key.as_str(), l.enabled))
            .collect::<Vec<_>>(),
        vec![(0, "script/p7/a.lua", true), (1, "script/p7/b.lua", false)],
        "the ids did not move when the layers swapped"
    );
    // No mods, no add-ons.
    assert!(ModSet::default().addon_scripts(7, &stored).is_empty());
    assert!(ModSet::default().addon_layers(7, &stored).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn event_scripts_follow_the_platform_the_load_order_and_run_once() {
    let root = scratch("event-scripts");
    write(
        &root,
        "first/sfmod.json",
        br#"{ "id": "first", "version": "1",
             "scripts": [ { "script": "script/mod/shared.lua", "platform": "*" },
                          { "script": "script/mod/FIRST.lua", "platform": 7 } ] }"#,
    );
    write(
        &root,
        "second/sfmod.json",
        br#"{ "id": "second", "version": "1",
             "scripts": [ { "script": "script/mod/second.lua" },
                          { "script": "script/mod/shared.lua", "platform": 7 } ] }"#,
    );
    list(&root, &[("first", "first"), ("second", "second")]);
    let set = ModSet::resolve(&root);
    // The mods' order, then each manifest's; the shared key keeps its first place.
    assert_eq!(
        set.event_scripts(7),
        vec![
            "script/mod/shared.lua",
            "script/mod/first.lua",
            "script/mod/second.lua"
        ]
    );
    assert_eq!(
        set.event_scripts(8),
        vec!["script/mod/shared.lua", "script/mod/second.lua"],
        "the platform-7 entry stays off another platform"
    );
    assert!(ModSet::default().event_scripts(7).is_empty());
    let _ = std::fs::remove_dir_all(&root);
}

/// The LAN identity's fixture: an add-on option, an overlay option and one that binds nothing
/// (a look), in the order `keys` lists them.
fn options_mod(root: &Path, keys: [&str; 3]) -> ModSet {
    let options: Vec<String> = keys
        .iter()
        .map(|k| format!(r#"{{ "key": "{k}", "kind": "bool" }}"#))
        .collect();
    write(
        root,
        "mods/layers/sfmod.json",
        format!(
            r#"{{ "id": "layers", "version": "1", "options": [ {} ],
                 "addons": [ {{ "option": "story", "platform": 7, "script": "script/p7/a.lua" }} ],
                 "overlays": [ {{ "option": "wares", "data": "data/wares" }} ] }}"#,
            options.join(", ")
        )
        .as_bytes(),
    );
    write(root, "mods/layers/script/p7/a.lua", b"x = 1\n");
    write(root, "mods/layers/data/wares/2005.json", b"{}");
    write(root, "mods/layers/textures/bird.dds", b"bird");
    list(root, &[("layers", "mods/layers")]);
    let set = ModSet::resolve(root);
    assert!(!set.is_empty(), "{:?}", set.notes());
    set
}

/// MODREPO-01-162: every gameplay option and its value is part of the LAN identity, whichever way
/// the option reaches the game and in whatever order the manifest lists it; a presentation option
/// never is, on its own or beside others.
#[test]
fn the_lan_identity_holds_every_gameplay_option_and_no_presentation_option() {
    let root = scratch("lan-options");
    let set = options_mod(&root, ["story", "wares", "birds"]);
    let with = |on: &[(&str, i32)]| {
        on.iter()
            .fold(set.clone(), |s, (k, v)| s.with_option("layers", k, *v))
    };
    // All off: nothing counts, but the list still names the mod and its options.
    assert_eq!(set.gameplay_hash(), "");
    assert!(set.gameplay_mods().is_empty());
    let lan = set.lan_mods();
    assert_eq!(lan.len(), 1);
    assert!(lan[0].inert);
    assert_eq!(
        lan[0].options,
        vec![("story".to_string(), 0), ("wares".to_string(), 0)],
        "the look is not listed"
    );
    // Presentation only: still no difference.
    assert_eq!(with(&[("birds", 1)]).gameplay_hash(), "");
    assert_eq!(with(&[("birds", 1)]).lan_mods(), lan);

    let story = with(&[("story", 1)]).gameplay_hash();
    let wares = with(&[("wares", 1)]).gameplay_hash();
    let both = with(&[("story", 1), ("wares", 1)]).gameplay_hash();
    assert!(!story.is_empty() && !wares.is_empty());
    assert!(story != wares && both != story && both != wares);
    assert_eq!(with(&[("story", 1), ("birds", 1)]).gameplay_hash(), story);
    assert!(!with(&[("story", 1)]).lan_mods()[0].inert);

    let other = scratch("lan-options-order");
    let swapped = options_mod(&other, ["birds", "wares", "story"]);
    assert_eq!(
        swapped.with_option("layers", "story", 1).gameplay_hash(),
        story
    );
    let _ = std::fs::remove_dir_all(&root);
    let _ = std::fs::remove_dir_all(&other);
}

/// MODREPO-01-162: the settings file's values now are the ones a map load reads for an add-on; an
/// overlay's option keeps the value the database was merged with.
#[test]
fn a_changed_option_counts_as_the_game_reads_it() {
    let root = scratch("lan-options-now");
    let set = options_mod(&root, ["story", "wares", "birds"]);
    let now: std::collections::BTreeMap<String, i32> = [
        ("layers.story".to_string(), 1),
        ("layers.wares".to_string(), 1),
    ]
    .into();
    let options = set.with_current_options(&now).lan_mods()[0].options.clone();
    assert_eq!(
        options,
        vec![("story".to_string(), 1), ("wares".to_string(), 0)]
    );
    let _ = std::fs::remove_dir_all(&root);
}

/// MODREPO-01-162: "Play versus maps solo" binds no file; the program reads it, so it is listed.
#[test]
fn an_option_the_program_reads_is_a_gameplay_option() {
    let root = scratch("lan-options-program");
    let one = r#""options": [ { "key": "versus-solo", "kind": "bool" } ]"#;
    for id in ["restored-content", "another"] {
        write(
            &root,
            &format!("mods/{id}/sfmod.json"),
            format!(r#"{{ "id": "{id}", "version": "1", {one} }}"#).as_bytes(),
        );
    }
    list(
        &root,
        &[
            ("restored-content", "mods/restored-content"),
            ("another", "mods/another"),
        ],
    );
    let set = ModSet::resolve(&root)
        .with_option("restored-content", "versus-solo", 1)
        .with_option("another", "versus-solo", 1);
    let lan = set.lan_mods();
    assert_eq!(lan.len(), 1, "the same key of another mod is nothing");
    assert_eq!(lan[0].id, "restored-content");
    assert_eq!(lan[0].options, vec![("versus-solo".to_string(), 1)]);
    let _ = std::fs::remove_dir_all(&root);
}
