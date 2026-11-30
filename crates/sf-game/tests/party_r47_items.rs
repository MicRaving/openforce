// SPDX-License-Identifier: GPL-3.0-or-later
//! Round-47 finding 3: the item/spell read on the first map. Greyfell gives and takes spell
//! scrolls (e.g. item 1585 "Scroll Pain Level 1"), and a scroll's spell is not in chunk 2018: the
//! item-change table 2013 names the installed spell item that is (SPELL-01-25), so reading 2018
//! alone left every scroll (`ItemType1` 4) without a spell and without its tooltip.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

fn install_root() -> Option<PathBuf> {
    let path = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard")
        });
    path.join("pak").is_dir().then_some(path)
}

fn database() -> Option<sf_data::Database> {
    let install = install_root()?;
    Some(sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap())
}

#[test]
fn every_spell_scroll_reads_its_spell() {
    let Some(db) = database() else {
        eprintln!("skipped: install absent");
        return;
    };
    let catalog = sf_game::spells::SpellCatalog::from_database(&db);
    let items = db.table(2003).expect("the item table");
    let (mut scrolls, mut readers) = (0, 0);
    for r in items.iter() {
        if r.u8("ItemType1") != Some(4) {
            continue;
        }
        scrolls += 1;
        let id = r.u16("ItemID").unwrap();
        let Some(spell) = catalog.spell_of_item(id) else {
            panic!("scroll {id} names no spell");
        };
        assert!(
            catalog.row(spell).is_some(),
            "scroll {id}'s spell {spell} has a row"
        );
        readers += 1;
    }
    assert_eq!(scrolls, readers, "every scroll resolves");
    // The first map's example: the Pain scroll the hero starts with becomes the Pain spell item.
    assert_eq!(catalog.spell_of_item(1585), Some(14), "Scroll Pain Level 1");
    assert_eq!(catalog.spell_of_item(1578), Some(14), "Pain Level 1");
    // Every installed item of 2018 still reads as before (the spell bar relies on that list).
    let listed = catalog.item_spells().count();
    assert!(listed > 1800, "chunk 2018's items: {listed}");
}

#[test]
fn the_pain_tooltip_numbers_are_the_tables_own() {
    let Some(db) = database() else {
        eprintln!("skipped: install absent");
        return;
    };
    let catalog = sf_game::spells::SpellCatalog::from_database(&db);
    // The original's tooltip (`Screenshots/spelltooltip_original.png`): Pain Level 1, mana 15,
    // casting 1.0 s, recast 2.0 s, range 1-15, "Target unit takes 10 damage."
    let row = catalog.row(14).expect("Pain");
    assert_eq!(row.line, 18);
    assert_eq!(row.mana, 15);
    assert_eq!(row.cast_ms, 1000);
    assert_eq!(row.recast_ms, 2000);
    assert_eq!((row.min_range, row.max_range), (1, 15));
    assert_eq!(row.param(0), 10);
    assert_eq!(
        row.requirements.iter().map(|r| r[2]).max(),
        Some(1),
        "level 1"
    );
    let line = catalog.line(row.line).expect("line 18");
    assert_eq!(db.text(line.text_id, 1).as_deref(), Some("Pain"));
    // The description: the line's tail word (bytes 73..75) is a UI string id in chunk 2058, which
    // maps into the text table (the tooltip path of `apps/openforce/src/ingame/tooltips.rs`).
    let lines = db.table(2054).expect("the spell-line table");
    let raw = lines
        .iter()
        .find(|r| r.u16("SpellLineID") == Some(18))
        .unwrap()
        .bytes();
    let desc_id = u16::from_le_bytes([raw[73], raw[74]]);
    assert_eq!(desc_id, 6641);
    let text_id = db
        .table(2058)
        .expect("the UI string table")
        .iter()
        .find(|r| r.u16("ID") == Some(desc_id))
        .and_then(|r| r.u16("StringID"))
        .expect("2058 maps the description id");
    assert_eq!(
        db.text(text_id, 1).as_deref(),
        Some("Target unit takes {[0]} damage.")
    );
}
