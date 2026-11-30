// SPDX-License-Identifier: GPL-3.0-or-later
//! The scroll-placeholder drop rule (LOOT-01-2, 0x006236C0) against the game data.
//! Skips without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;

fn database() -> Option<sf_data::Database> {
    let cff = common::install_root()?.join("data").join("GameData.cff");
    cff.is_file()
        .then(|| sf_data::Database::load(&cff).unwrap())
}

#[test]
fn a_spell_items_class_is_its_lines_availability() {
    let Some(db) = database() else {
        println!("skip: no install");
        return;
    };
    let items = db.table(2003).unwrap();
    let refs = db.table(2018).unwrap();
    let spells = db.table(2002).unwrap();
    let lines = db.table(2054).unwrap();
    let data = sf_game::scrolls::ScrollData::from_database(&db);
    let spell_items: Vec<u16> = items
        .iter()
        .filter(|r| r.u8("ItemType1") == Some(5))
        .map(|r| r.u16("ItemID").unwrap())
        .collect();
    assert_eq!(spell_items.len(), 1918, "the shipped spell-item family");
    let mut classes: BTreeMap<u8, usize> = BTreeMap::new();
    for item in &spell_items {
        // The class the reader built: the item's slot-1 effect spell's line (2014 -> 2002 ->
        // 2054). It must be the item's own 2018 line's Availability for every shipped item.
        let class = data.spell_class.get(item).copied().unwrap_or_else(|| {
            panic!("item {item}: no class, the 2014/2018 chain did not resolve")
        });
        let spell = refs
            .iter()
            .find(|r| r.u16("ItemID") == Some(*item))
            .and_then(|r| r.u16("SpellID"))
            .unwrap();
        let line = spells
            .iter()
            .find(|s| s.u16("SpellID") == Some(spell))
            .and_then(|s| s.u16("SpellLine"))
            .unwrap();
        let own = lines
            .iter()
            .find(|l| l.u16("SpellLineID") == Some(line))
            .and_then(|l| l.u8("Availability"))
            .unwrap();
        assert_eq!(class, own, "item {item}: effect chain against its own line");
        *classes.entry(class).or_default() += 1;
    }
    // The distribution LOOT-01-11 records (the audit's 15.6 %): 0/3/4 are refused for a
    // group-1 taker - 139 + 161 of 1,918 = 300 spell items the class filter leaves out.
    assert_eq!(
        classes,
        BTreeMap::from([(0, 11), (1, 1156), (2, 462), (3, 128), (4, 161)])
    );
    let refused = [0u8, 3, 4]
        .iter()
        .map(|c| classes.get(c).copied().unwrap_or(0))
        .sum::<usize>();
    assert_eq!(refused, 300, "15.6 % of the spell items never drop");
    assert!(sf_game::scrolls::class_allows(
        2,
        sf_game::scrolls::TAKER_GROUP
    ));
    assert!(!sf_game::scrolls::class_allows(
        0,
        sf_game::scrolls::TAKER_GROUP
    ));
    // The sealed combat arts (ITEM-01-12) sit on availability 0, so they are no scroll source.
    for item in 3207..=3217u16 {
        assert_eq!(data.spell_class.get(&item), Some(&0), "item {item}");
        assert!(
            !data.scroll_of.contains_key(&item),
            "item {item} has no scroll"
        );
    }
}

#[test]
fn probe_scroll_placeholders() {
    let Some(db) = database() else {
        println!("skip: no install");
        return;
    };
    let items = db.table(2003).unwrap();
    let reqs = db.table(2017).unwrap();
    let loot = db.table(2040).unwrap();
    let objects = db.table(2065).unwrap();
    let goods = db.table(2042).unwrap();
    let rates = db.table(2047).unwrap();

    let mut kind11 = Vec::new();
    for r in items.iter() {
        if r.u8("ItemType1") == Some(11) {
            kind11.push(r.u16("ItemID").unwrap());
        }
    }
    println!("category-11 items: {}", kind11.len());
    for id in &kind11 {
        let row = items.find_u16("ItemID", *id).into_iter().next().unwrap();
        let name = db.item_name(*id).unwrap_or_default();
        let mut rr = Vec::new();
        for q in reqs.iter() {
            if q.u16("ItemID") == Some(*id) {
                rr.push(format!(
                    "{{{}, {}, {}}}",
                    q.u8("SkillMajorID").unwrap(),
                    q.u8("SkillMinorID").unwrap(),
                    q.u8("SkillLevel").unwrap()
                ));
            }
        }
        println!(
            "  {} {:?} prices ({}, {}) flags {} reqs {:?}",
            id,
            name,
            row.u32("MerchantPurchasePrice").unwrap(),
            row.u32("MerchantSalesPrice").unwrap(),
            row.u8("Flags").unwrap(),
            rr
        );
    }

    for probe in [3222u16, 3207, 3208, 3209, 3210, 3211, 625] {
        let row = items.find_u16("ItemID", probe).into_iter().next();
        match row {
            Some(r) => println!(
                "item {}: {:?} cat {}/{}, prices ({}, {})",
                probe,
                db.item_name(probe).unwrap_or_default(),
                r.u8("ItemType1").unwrap(),
                r.u8("ItemType2").unwrap(),
                r.u32("MerchantPurchasePrice").unwrap(),
                r.u32("MerchantSalesPrice").unwrap()
            ),
            None => println!("item {probe}: no row"),
        }
    }

    // Quest-flagged spell items (the memorise handler refuses them, 0x00626520).
    let quest_spells: Vec<u16> = items
        .iter()
        .filter(|r| r.u8("ItemType1") == Some(5) && r.u8("Flags").unwrap_or(0) & 4 != 0)
        .map(|r| r.u16("ItemID").unwrap())
        .collect();
    println!("category-5 items with the quest flag: {quest_spells:?}");
    let important_spells: Vec<u16> = items
        .iter()
        .filter(|r| r.u8("ItemType1") == Some(5) && r.u8("Flags").unwrap_or(0) & 8 != 0)
        .map(|r| r.u16("ItemID").unwrap())
        .collect();
    println!("category-5 items with the important flag: {important_spells:?}");

    for probe in [625u16] {
        let mut rr = Vec::new();
        for q in reqs.iter() {
            if q.u16("ItemID") == Some(probe) {
                rr.push(format!(
                    "{{{}, {}, {}}}",
                    q.u8("SkillMajorID").unwrap(),
                    q.u8("SkillMinorID").unwrap(),
                    q.u8("SkillLevel").unwrap()
                ));
            }
        }
        println!("item {probe} requirement rows: {rr:?}");
    }

    let in_loot: Vec<u16> = kind11
        .iter()
        .copied()
        .filter(|id| {
            loot.iter().any(|r| {
                [r.u16("ItemID1"), r.u16("ItemID2"), r.u16("ItemID3")].contains(&Some(*id))
            }) || objects.iter().any(|r| {
                [r.u16("ItemID1"), r.u16("ItemID2"), r.u16("ItemID3")].contains(&Some(*id))
            })
        })
        .collect();
    println!("category-11 items in loot tables: {in_loot:?}");

    let goods11: Vec<u16> = kind11
        .iter()
        .copied()
        .filter(|id| goods.iter().any(|r| r.u16("ItemID") == Some(*id)))
        .collect();
    println!("category-11 items in merchant goods: {goods11:?}");
    let rate11: Vec<u16> = rates
        .iter()
        .filter(|r| r.u8("ItemCategory") == Some(11))
        .map(|r| r.u16("MerchantID").unwrap())
        .collect();
    println!("merchants with a category-11 rate: {rate11:?}");

    // The spell-item chain: category 5 -> spell (2018) -> line (2009) -> MagicBase (2054),
    // beside the requirement rows (2017) the scroll matcher compares.
    let spells = db.table(2002).unwrap();
    let refs = db.table(2018).unwrap();
    let lines = db.table(2054).unwrap();
    let mut magic_bases: BTreeMap<u8, usize> = BTreeMap::new();
    let mut shown = 0;
    for r in refs.iter() {
        let (Some(item), Some(spell)) = (r.u16("ItemID"), r.u16("SpellID")) else {
            continue;
        };
        let line = spells
            .iter()
            .find(|s| s.u16("SpellID") == Some(spell))
            .and_then(|s| s.u16("SpellLine"));
        let base = line
            .and_then(|l| lines.iter().find(|x| x.u16("SpellLineID") == Some(l)))
            .and_then(|x| x.u8("MagicBase"));
        if let Some(b) = base {
            *magic_bases.entry(b).or_default() += 1;
        }
        let avail = line
            .and_then(|l| lines.iter().find(|x| x.u16("SpellLineID") == Some(l)))
            .and_then(|x| x.u8("Availability"));
        if let Some(a) = avail {
            *magic_bases.entry(100 + a).or_default() += 1;
        }
        if shown < 12 {
            let mut rr = Vec::new();
            for q in reqs.iter() {
                if q.u16("ItemID") == Some(item) {
                    rr.push(format!(
                        "{{{}, {}, {}}}",
                        q.u8("SkillMajorID").unwrap(),
                        q.u8("SkillMinorID").unwrap(),
                        q.u8("SkillLevel").unwrap()
                    ));
                }
            }
            println!(
                "spell item {} -> spell {} line {:?} magic {:?} reqs {:?} name {:?}",
                item,
                spell,
                line,
                base,
                rr,
                db.item_name(item).unwrap_or_default()
            );
            shown += 1;
        }
    }
    println!("MagicBase distribution over spell items: {magic_bases:?}");

    // Rune stones and plans in loot tables, for the rune/blueprint question.
    for kind in [2u8, 3, 6, 7] {
        let ids: Vec<u16> = items
            .iter()
            .filter(|r| r.u8("ItemType1") == Some(kind))
            .map(|r| r.u16("ItemID").unwrap())
            .collect();
        let dropped: Vec<u16> = ids
            .iter()
            .copied()
            .filter(|id| {
                loot.iter().any(|r| {
                    [r.u16("ItemID1"), r.u16("ItemID2"), r.u16("ItemID3")].contains(&Some(*id))
                }) || objects.iter().any(|r| {
                    [r.u16("ItemID1"), r.u16("ItemID2"), r.u16("ItemID3")].contains(&Some(*id))
                })
            })
            .collect();
        println!(
            "category {kind}: {} items, in loot tables: {:?}",
            ids.len(),
            &dropped[..dropped.len().min(40)]
        );
    }
}
