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
