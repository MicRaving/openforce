// SPDX-License-Identifier: GPL-3.0-or-later
//! The `restored-wares` option of the shipped `restored-content` mod
//! (`assets/mods/restored-content`, folder `data/wares`, RESTORE-02-28): with the option on, the
//! merged database has scroll and rune items for the cut spell lines, and they and the unsourced
//! equipment are on merchants. With it off (the default) the mod changes nothing. Skips without
//! the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use sf_data::Database;
use sf_mod::ModSet;

const FIRST_ITEM: u16 = 30000;

fn install() -> Option<PathBuf> {
    let install = std::env::var_os("SPELLFORCE_INSTALL").map_or_else(
        || PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard"),
        PathBuf::from,
    );
    install
        .join("data/GameData.cff")
        .is_file()
        .then_some(install)
}

fn column(db: &Database, chunk: u16, name: &str) -> Vec<u32> {
    db.table(chunk)
        .unwrap()
        .iter()
        .filter_map(|r| r.value(name).and_then(|v| v.as_u64()))
        .map(|v| u32::try_from(v).unwrap())
        .collect()
}

fn pairs(db: &Database, chunk: u16, a: &str, b: &str) -> Vec<(u16, u16)> {
    db.table(chunk)
        .unwrap()
        .iter()
        .map(|r| (r.u16(a).unwrap(), r.u16(b).unwrap()))
        .collect()
}

fn mount_root(list: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!(
        "openforce-wares-{}-{}",
        std::process::id(),
        list.len()
    ));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("mods.json"), list).unwrap();
    dir
}

#[test]
fn the_restored_wares_mod_adds_complete_scrolls_and_stocks_them() {
    let Some(install) = install() else {
        println!("skip: install absent");
        return;
    };
    let cff = install.join("data/GameData.cff");
    let base = Database::load(&cff).unwrap();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/mods/restored-content")
        .canonicalize()
        .unwrap();
    let folder = folder
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/");
    let root = mount_root(&format!(
        r#"{{ "mods": [ {{ "id": "restored-content", "path": "{folder}" }} ] }}"#
    ));
    let listed = ModSet::resolve_with(&root, None);
    assert_eq!(
        listed.ids(),
        vec!["restored-content".to_string()],
        "{:?}",
        listed.notes()
    );
    // The option is off by default: the mod changes nothing (every other option is a script).
    assert_eq!(
        sf_data::dump::dump_string(&listed.load_database(&cff).unwrap()),
        sf_data::dump::dump_string(&base),
        "off is the install's own database"
    );
    let on = listed
        .clone()
        .with_option("restored-content", "restored-wares", 1);
    assert_ne!(
        on.hash(),
        listed.hash(),
        "the option is part of the identity"
    );
    let db = on.load_database(&cff).unwrap();

    // The mod's items are new ids: no base item is below the range's start by collision.
    let base_items: BTreeSet<u32> = column(&base, 2003, "ItemID").into_iter().collect();
    assert!(base_items.iter().all(|i| *i < u32::from(FIRST_ITEM)));

    // Every new scroll becomes a new rune item, which casts an existing spell and has a
    // requirement row, and the scroll is stocked by an existing merchant.
    let changes: BTreeMap<u16, u16> = pairs(&db, 2013, "ItemID", "NewItemID")
        .into_iter()
        .collect();
    let rune_spell: BTreeMap<u16, u16> =
        pairs(&db, 2018, "ItemID", "SpellID").into_iter().collect();
    let spells: BTreeSet<u32> = column(&base, 2002, "SpellID").into_iter().collect();
    let required: BTreeSet<u32> = column(&db, 2017, "ItemID").into_iter().collect();
    let merchants: BTreeSet<u32> = column(&base, 2041, "MerchantID").into_iter().collect();
    let stock = pairs(&db, 2042, "MerchantID", "ItemID");
    let stocked: BTreeSet<u16> = stock.iter().map(|(_, i)| *i).collect();
    let mut scrolls = 0;
    for (&scroll, &rune) in changes.iter().filter(|(s, _)| **s >= FIRST_ITEM) {
        let spell = rune_spell
            .get(&rune)
            .copied()
            .or_else(|| rune_spell.get(&scroll).copied());
        let spell = spell.unwrap_or_else(|| panic!("scroll {scroll}: rune {rune} casts nothing"));
        assert!(spells.contains(&u32::from(spell)), "spell {spell}");
        if rune >= FIRST_ITEM {
            assert!(required.contains(&u32::from(rune)), "rune {rune}");
        }
        assert!(stocked.contains(&scroll), "scroll {scroll} is sold nowhere");
        scrolls += 1;
    }
    assert_eq!(scrolls, 390);
    for (merchant, item) in &stock {
        assert!(
            merchants.contains(&u32::from(*merchant)),
            "{merchant} {item}"
        );
    }
    // The base stock is untouched: every base row is still there, and only additions follow.
    let mut after = stock.clone();
    for row in pairs(&base, 2042, "MerchantID", "ItemID") {
        let at = after
            .iter()
            .position(|r| *r == row)
            .expect("a base row went");
        after.remove(at);
    }
    assert_eq!(after.len(), 832, "only the mod's own rows are new");
    // Each unsourced piece of equipment is on a shelf, with a price to buy it at.
    let equipment = [
        3173u16, 3263, 3264, 3600, 4445, 4446, 4447, 4448, 4452, 4453, 4454, 4455, 4755, 7063,
        7064, 7065, 7308,
    ];
    // The equipment and the twenty hero runes.
    for item in equipment.into_iter().chain(3438..=3457) {
        assert!(stocked.contains(&item), "{item}");
        let row = db
            .table(2003)
            .unwrap()
            .iter()
            .find(|r| r.u16("ItemID") == Some(item))
            .unwrap();
        assert!(row.u32("MerchantSalesPrice").unwrap() > 0, "{item} price");
    }

    // Off: a mount root whose list does not name the mod loads the install's database.
    let off = ModSet::resolve_with(&mount_root(r#"{ "mods": [] }"#), None);
    let plain = off.load_database(&cff).unwrap();
    assert_eq!(
        sf_data::dump::dump_string(&plain),
        sf_data::dump::dump_string(&base)
    );
}

/// The names the player sees do not depend on the file form (RESTORE-02-35): the committed
/// `2016.json` now names the install's text rows (`{"install_text": id, ...}`) instead of
/// carrying the pre-reference file's literal strings, and every item name and tooltip must come
/// out the same, in all seven languages. The pre-reference file is the lane's own working copy
/// under `target/` (never committed): set `RESTORED_WARES_OLD_2016` to its path; without it the
/// test skips.
#[test]
fn the_reference_form_shows_the_same_names_and_tooltips_as_the_literal_rows() {
    let Some(install) = install() else {
        println!("skip: install absent");
        return;
    };
    let Some(old_json) = std::env::var_os("RESTORED_WARES_OLD_2016") else {
        println!(
            "skip: RESTORED_WARES_OLD_2016 is not set (the pre-reference 2016.json stays \
                  under target/, never committed)"
        );
        return;
    };
    let cff = install.join("data/GameData.cff");

    // The mod folder as it is, and a copy whose 2016.json is the pre-reference file.
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/mods/restored-content")
        .canonicalize()
        .unwrap();
    let copy = std::env::temp_dir().join(format!("openforce-wares-old-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&copy);
    fn walk(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap().flatten() {
            let target = to.join(entry.file_name());
            if entry.path().is_dir() {
                walk(&entry.path(), &target);
            } else {
                std::fs::copy(entry.path(), &target).unwrap();
            }
        }
    }
    walk(&folder, &copy);
    std::fs::copy(&old_json, copy.join("data/wares/2016.json")).unwrap();

    let mount = |dir: &str| {
        static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
        let root = std::env::temp_dir().join(format!(
            "openforce-wares-ref-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("mods.json"),
            format!(r#"{{ "mods": [ {{ "id": "restored-content", "path": "{dir}" }} ] }}"#),
        )
        .unwrap();
        ModSet::resolve_with(&root, None)
            .with_option("restored-content", "restored-wares", 1)
            .load_database(&cff)
            .unwrap()
    };
    let new = mount(
        &folder
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .replace('\\', "/"),
    );
    let old = mount(
        &copy
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .replace('\\', "/"),
    );

    // The name the player sees: the text table's own lookup (`Database::text`, the catalogue
    // readers' chain: the language, the install's, English, German). Indexed once per database;
    // a linear scan over the 176k-row table per name would not finish.
    let text = |db: &Database, id: u32, lang: u8| -> String {
        db.text(id as u16, lang).unwrap_or_default()
    };

    // Every item's name (the merged 2003's own and the new ids), and every tooltip's text
    // (2058), in every language the game ships.
    let mut names = 0;
    let mut tooltips = 0;
    let mut bad = Vec::new();
    let item_ids: BTreeSet<u32> = column(&new, 2003, "ItemID")
        .into_iter()
        .chain(column(&old, 2003, "ItemID"))
        .collect();
    let items_new: BTreeMap<u32, u32> = pairs(&new, 2003, "ItemID", "StringID")
        .into_iter()
        .map(|(i, s)| (u32::from(i), u32::from(s)))
        .collect();
    let items_old: BTreeMap<u32, u32> = pairs(&old, 2003, "ItemID", "StringID")
        .into_iter()
        .map(|(i, s)| (u32::from(i), u32::from(s)))
        .collect();
    for item in &item_ids {
        let sid = items_new
            .get(item)
            .copied()
            .or_else(|| items_old.get(item).copied());
        let Some(sid) = sid else { continue };
        for lang in 0..7u8 {
            let (a, b) = (text(&old, sid, lang), text(&new, sid, lang));
            names += 1;
            if a != b {
                bad.push(format!("item {item} language {lang}: {a:?} vs {b:?}"));
            }
        }
    }
    let tips_new: Vec<(u16, u32)> = new
        .table(2058)
        .unwrap()
        .iter()
        .map(|r| {
            (
                r.u16("ID").unwrap_or(0),
                r.u16("StringID").map(u32::from).unwrap_or(0),
            )
        })
        .collect();
    let tips_old: BTreeMap<u16, u32> = old
        .table(2058)
        .unwrap()
        .iter()
        .map(|r| {
            (
                r.u16("ID").unwrap_or(0),
                r.u16("StringID").map(u32::from).unwrap_or(0),
            )
        })
        .collect();
    for (tip, sid) in &tips_new {
        let Some(old_sid) = tips_old.get(tip) else {
            continue;
        };
        if old_sid != sid {
            continue; // a different text row: the tooltip conversion itself moved
        }
        for lang in 0..7u8 {
            let (a, b) = (text(&old, *old_sid, lang), text(&new, *sid, lang));
            tooltips += 1;
            if a != b {
                bad.push(format!("tooltip {tip} language {lang}: {a:?} vs {b:?}"));
            }
        }
    }
    let _ = std::fs::remove_dir_all(&copy);
    assert!(
        bad.is_empty(),
        "{} of {names} names, {tooltips} tooltips differ:\n{}",
        bad.len(),
        bad.join("\n")
    );
}

/// The generator's names step reads the install's texts decoded by language (5 = CP1251,
/// 6 = CP1250): `RESTORED_TEXT_DUMP=<file> cargo test -p sf-mod --test all write_text_dump -- --ignored`
/// writes `{ "<text id>": { "<language>": "<text>" } }` for chunk 2016.
#[test]
#[ignore = "generator input: set RESTORED_TEXT_DUMP"]
fn write_text_dump() {
    let Some(install) = install() else { return };
    let Some(out) = std::env::var_os("RESTORED_TEXT_DUMP") else {
        return;
    };
    let db = Database::load(&install.join("data/GameData.cff")).unwrap();
    let mut map: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for r in db.table(2016).unwrap().iter() {
        let (id, lang) = (
            u64::from(r.u16("ID").unwrap()),
            r.value("Language").and_then(|v| v.as_u64()).unwrap() as u8,
        );
        let text = r.text_in("String", lang).unwrap();
        map.entry(id.to_string())
            .or_default()
            .entry(lang.to_string())
            .or_insert(text);
    }
    let langs: std::collections::BTreeSet<_> =
        map.values().flat_map(|m| m.keys().cloned()).collect();
    eprintln!("languages in the dump: {langs:?}");
    std::fs::write(out, serde_json::to_string(&map).unwrap()).unwrap();
}

/// A restored rune's Russian (CP1251) and Polish (CP1250) names are the install's own line name
/// plus the game's own level pattern, and the merged database decodes them as such; the bytes of
/// the shared part (the line's name) are those of the install's own row.
#[test]
fn restored_runes_carry_the_installs_russian_and_polish_names() {
    let Some(install) = install() else {
        println!("skip: install absent");
        return;
    };
    let cff = install.join("data/GameData.cff");
    let base = Database::load(&cff).unwrap();
    let folder = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../assets/mods/restored-content")
        .canonicalize()
        .unwrap();
    let folder = folder
        .to_string_lossy()
        .trim_start_matches(r"\\?\")
        .replace('\\', "/");
    let root = mount_root(&format!(
        r#"{{ "mods": [ {{ "id": "restored-content", "path": "{folder}" }} ] }}"#
    ));
    let db = ModSet::resolve_with(&root, None)
        .with_option("restored-content", "restored-wares", 1)
        .load_database(&cff)
        .unwrap();
    let text = |db: &Database, id: u32, lang: u8| -> Option<String> {
        db.table(2016)
            .unwrap()
            .iter()
            .find(|r| {
                r.u16("ID").map(u64::from) == Some(u64::from(id))
                    && r.value("Language").and_then(|v| v.as_u64()) == Some(u64::from(lang))
            })?
            .text_in("String", lang)
    };
    let rune = |db: &Database, item: u16| {
        db.table(2003)
            .unwrap()
            .iter()
            .find(|r| r.u16("ItemID") == Some(item))
            .unwrap()
            .value("StringID")
            .and_then(|v| v.as_u64())
            .map(|v| v as u32)
            .unwrap()
    };
    // Line 4 (Slowness): its install name per language, and a restored rune of that line.
    let line_text = base
        .table(2054)
        .unwrap()
        .iter()
        .find(|r| r.u16("SpellLineID") == Some(4))
        .unwrap()
        .value("StringID")
        .and_then(|v| v.as_u64())
        .map(|v| v as u32)
        .unwrap();
    // The first restored rune of line 4 is the lowest new item with that line's spell.
    let spell_line: BTreeMap<u16, u16> = pairs(&db, 2002, "SpellID", "SpellLine")
        .into_iter()
        .collect();
    let rune_item = pairs(&db, 2018, "ItemID", "SpellID")
        .into_iter()
        .filter(|(i, s)| *i >= FIRST_ITEM && spell_line.get(s) == Some(&4))
        .map(|(i, _)| i)
        .min()
        .unwrap();
    let rune_text = rune(&db, rune_item);
    for (lang, level_word) in [(5u8, "уровень"), (6u8, "poziom")] {
        let line_name = text(&base, line_text, lang).unwrap();
        let name = text(&db, rune_text, lang).unwrap_or_else(|| panic!("no language {lang} row"));
        assert!(
            name.starts_with(&line_name),
            "{lang}: {name:?} vs {line_name:?}"
        );
        assert!(name.contains(level_word), "{lang}: {name:?}");
        assert!(
            !name.contains('\u{fffd}') && !name.contains('?'),
            "{lang}: {name:?}"
        );
    }
    // The line-name bytes inside the merged row are the install's bytes (CP1251 / CP1250).
    for lang in [5u8, 6u8] {
        let own = base
            .table(2016)
            .unwrap()
            .iter()
            .find(|r| {
                r.u16("ID").map(u32::from) == Some(line_text)
                    && r.value("Language").and_then(|v| v.as_u64()) == Some(u64::from(lang))
            })
            .unwrap();
        let own_bytes: Vec<u8> = own
            .raw_field("String")
            .unwrap()
            .iter()
            .copied()
            .take_while(|b| *b != 0)
            .collect();
        let row = db
            .table(2016)
            .unwrap()
            .iter()
            .find(|r| {
                r.u16("ID").map(u32::from) == Some(rune_text)
                    && r.value("Language").and_then(|v| v.as_u64()) == Some(u64::from(lang))
            })
            .unwrap();
        assert!(
            row.raw_field("String").unwrap().starts_with(&own_bytes),
            "language {lang}"
        );
    }
}

// --- the mod as one `.ofpak` (owner 2026-12-02): the setup embeds the mod and writes it as one
// package; it must do everything the folder did. --------------------------------------------------

/// The mod folder's files as `(path under the mod, bytes)`.
fn folder_files() -> (PathBuf, Vec<(String, Vec<u8>)>) {
    fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, Vec<u8>)>) {
        for entry in std::fs::read_dir(dir).unwrap().flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, base, out);
            } else {
                let rel = path
                    .strip_prefix(base)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/");
                out.push((rel, std::fs::read(&path).unwrap()));
            }
        }
    }
    let folder = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/mods/restored-content");
    let mut files = Vec::new();
    walk(&folder, &folder, &mut files);
    (folder, files)
}

/// An install root whose `mods.json` lists the mod from the folder, or from a package written
/// into `mods/` the way the setup writes it.
fn root_with(packaged: bool) -> PathBuf {
    static NEXT: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
    let (folder, files) = folder_files();
    let root = std::env::temp_dir().join(format!(
        "openforce-wares-pack-{}-{}-{}",
        std::process::id(),
        packaged,
        NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
    ));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("mods")).unwrap();
    let path = if packaged {
        let manifest = sf_mod::manifest::ModManifest::load(&folder)
            .unwrap()
            .unwrap();
        let bytes = sf_mod::package::build(
            "restored-content",
            &manifest.version.to_string(),
            None,
            files,
        )
        .unwrap();
        std::fs::write(root.join("mods/restored-content.ofpak"), bytes).unwrap();
        "mods/restored-content.ofpak".to_string()
    } else {
        folder
            .canonicalize()
            .unwrap()
            .to_string_lossy()
            .trim_start_matches(r"\\?\")
            .replace('\\', "/")
    };
    std::fs::write(
        root.join("mods.json"),
        format!(
            r#"{{ "mods": [ {{ "id": "restored-content", "path": "{path}", "enabled": true }} ] }}"#
        ),
    )
    .unwrap();
    root
}

#[test]
fn the_mod_as_one_package_answers_every_question_as_the_folder_does() {
    let (folder_root, pack_root) = (root_with(false), root_with(true));
    let (by_folder, by_pack) = (
        ModSet::resolve_with(&folder_root, None),
        ModSet::resolve_with(&pack_root, None),
    );
    assert_eq!(
        by_pack.ids(),
        vec!["restored-content".to_string()],
        "{:?}",
        by_pack.notes()
    );
    assert_eq!(by_pack.ids(), by_folder.ids());
    // The mod set's identity does not depend on how the mod is packed (saves record it, a LAN
    // game compares it).
    assert_eq!(by_pack.hash(), by_folder.hash());

    // The options page and the add-on layers: every platform's layers, with the defaults (all off:
    // no layer runs) and with every option switched on.
    let manifest = sf_mod::manifest::ModManifest::load(&folder_files().0)
        .unwrap()
        .unwrap();
    assert!(!manifest.options.is_empty());
    let defaults = |_: &str, _: &str| None;
    let all_on = |_: &str, _: &str| Some(1);
    for option in &manifest.options {
        assert_eq!(
            by_pack.option_value("restored-content", &option.key, &defaults),
            by_folder.option_value("restored-content", &option.key, &defaults),
            "{}",
            option.key
        );
        assert_eq!(
            by_pack.option_value("restored-content", &option.key, &defaults),
            Some(0),
            "{} is off by default",
            option.key
        );
    }
    let platforms: BTreeSet<u32> = manifest.addons.iter().map(|a| a.platform).collect();
    assert!(
        platforms.len() >= 9,
        "the add-on script layers: {platforms:?}"
    );
    for platform in platforms {
        let (a, b) = (
            by_pack.addon_layers(platform, &defaults),
            by_folder.addon_layers(platform, &defaults),
        );
        assert!(!a.is_empty(), "platform {platform} has layers");
        assert_eq!(
            a.iter().map(|l| (&l.key, l.enabled)).collect::<Vec<_>>(),
            b.iter().map(|l| (&l.key, l.enabled)).collect::<Vec<_>>(),
            "platform {platform}"
        );
        assert!(a.iter().all(|l| !l.enabled), "all off by default");
        assert!(
            by_pack.addon_scripts(platform, &defaults).is_empty(),
            "no add-on machine is made"
        );
        let (on_pack, on_folder) = (
            by_pack.addon_layers(platform, &all_on),
            by_folder.addon_layers(platform, &all_on),
        );
        assert_eq!(
            on_pack
                .iter()
                .map(|l| (&l.key, l.enabled))
                .collect::<Vec<_>>(),
            on_folder
                .iter()
                .map(|l| (&l.key, l.enabled))
                .collect::<Vec<_>>()
        );
        assert!(on_pack.iter().all(|l| l.enabled));
    }

    // The scripts the mod mounts (the nine layers' files and the platform scripts it replaces)
    // read the same bytes from the package and from the folder.
    let (mut vfs_pack, mut vfs_folder) = (sf_io::vfs::Vfs::new(), sf_io::vfs::Vfs::new());
    assert!(by_pack.mount_scripts(&mut vfs_pack).is_empty());
    assert!(by_folder.mount_scripts(&mut vfs_folder).is_empty());
    let scripts: Vec<(String, Vec<u8>)> = folder_files()
        .1
        .into_iter()
        .filter(|(rel, _)| rel.starts_with("script/"))
        .collect();
    assert!(scripts.len() >= 9);
    for (rel, bytes) in scripts {
        assert_eq!(
            vfs_pack.read_virtual(&rel).unwrap(),
            bytes,
            "{rel} by package"
        );
        assert_eq!(
            vfs_folder.read_virtual(&rel).unwrap(),
            bytes,
            "{rel} by folder"
        );
    }

    // The bound overlay folder: the data/wares rows read the same.
    let pack_files =
        sf_mod::ModFiles::open(&pack_root.join("mods/restored-content.ofpak")).unwrap();
    let dir_files = sf_mod::ModFiles::open(&folder_files().0).unwrap();
    let wares = dir_files.list_dir("data/wares").unwrap();
    assert_eq!(pack_files.list_dir("data/wares").unwrap(), wares);
    assert!(
        !wares.is_empty(),
        "the scrolls option's data folder is in the package"
    );
    let _ = std::fs::remove_dir_all(&folder_root);
    let _ = std::fs::remove_dir_all(&pack_root);
}

#[test]
fn the_packaged_mod_gives_the_same_database_off_and_on() {
    let Some(install) = install() else {
        println!("skip: install absent");
        return;
    };
    let cff = install.join("data/GameData.cff");
    let base = Database::load(&cff).unwrap();
    let (folder_root, pack_root) = (root_with(false), root_with(true));
    let by_pack = ModSet::resolve_with(&pack_root, None);
    let by_folder = ModSet::resolve_with(&folder_root, None);
    // Enabled with every option off: the database is the install's own, byte for byte.
    assert_eq!(
        sf_data::dump::dump_string(&by_pack.load_database(&cff).unwrap()),
        sf_data::dump::dump_string(&base),
        "off is the install's own database"
    );
    // The scrolls option on: the package merges the same rows as the folder.
    let on_pack = by_pack
        .clone()
        .with_option("restored-content", "restored-wares", 1);
    let on_folder = by_folder
        .clone()
        .with_option("restored-content", "restored-wares", 1);
    assert_eq!(on_pack.hash(), on_folder.hash());
    let (a, b) = (
        on_pack.load_database(&cff).unwrap(),
        on_folder.load_database(&cff).unwrap(),
    );
    assert_eq!(
        sf_data::dump::dump_string(&a),
        sf_data::dump::dump_string(&b)
    );
    assert_ne!(
        sf_data::dump::dump_string(&a),
        sf_data::dump::dump_string(&base)
    );
    let _ = std::fs::remove_dir_all(&folder_root);
    let _ = std::fs::remove_dir_all(&pack_root);
}

/// Owner 2026-12-02: a mod whose every contribution is bound to an option that is off is inert -
/// no difference to the set's identity - and counts again the moment any option is on or a file
/// is not bound. The rule is computed from the content, never from a flag.
#[test]
fn an_inert_mod_is_left_out_of_the_identity_and_counts_when_it_contributes() {
    let (folder_root, pack_root) = (root_with(false), root_with(true));
    let none_root =
        std::env::temp_dir().join(format!("openforce-inert-none-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&none_root);
    std::fs::create_dir_all(&none_root).unwrap();
    let none = ModSet::resolve_with(&none_root, None);
    for root in [&folder_root, &pack_root] {
        let set = ModSet::resolve_with(root, None);
        assert_eq!(
            set.ids(),
            vec!["restored-content".to_string()],
            "still loaded"
        );
        assert!(!set.counts("restored-content"), "every option off: inert");
        assert!(set.counted_ids().is_empty());
        assert_eq!(
            set.hash(),
            none.hash(),
            "equal to an install without the mod"
        );
        assert_eq!(set.hash(), "");
        // One option on - a script layer, the data overlay, any of them: the mod counts.
        for key in ["hirin-epilogue", "restored-wares", "fixed-flags"] {
            let on = set.clone().with_option("restored-content", key, 1);
            assert!(on.counts("restored-content"), "{key} on");
            assert_ne!(on.hash(), "", "{key} on");
            assert_ne!(on.hash(), set.hash());
        }
    }
    // Two default installs agree, whatever the mod is packed as.
    assert_eq!(
        ModSet::resolve_with(&folder_root, None).hash(),
        ModSet::resolve_with(&pack_root, None).hash()
    );
    // A file that no option binds makes it count: a second copy of the package with one more
    // data file (the mod's own, always-loaded `data/` folder).
    let (folder, mut files) = folder_files();
    files.push(("data/9999.json".to_string(), b"{}".to_vec()));
    let manifest = sf_mod::manifest::ModManifest::load(&folder)
        .unwrap()
        .unwrap();
    let bytes = sf_mod::package::build(
        "restored-content",
        &manifest.version.to_string(),
        None,
        files,
    )
    .unwrap();
    // (a package that was opened stays open for the process: write another root.)
    let loud_root =
        std::env::temp_dir().join(format!("openforce-inert-loud-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&loud_root);
    std::fs::create_dir_all(loud_root.join("mods")).unwrap();
    std::fs::write(loud_root.join("mods/loud.ofpak"), bytes).unwrap();
    std::fs::write(
        loud_root.join("mods.json"),
        r#"{ "mods": [ { "id": "restored-content", "path": "mods/loud.ofpak", "enabled": true } ] }"#,
    )
    .unwrap();
    let loud = ModSet::resolve_with(&loud_root, None);
    assert!(
        loud.counts("restored-content"),
        "an unbound file contributes"
    );
    assert_ne!(loud.hash(), "");
    let _ = std::fs::remove_dir_all(&folder_root);
    let _ = std::fs::remove_dir_all(&pack_root);
    let _ = std::fs::remove_dir_all(&none_root);
}
