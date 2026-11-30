// SPDX-License-Identifier: GPL-3.0-or-later
//! Merchants, prices, equip requirements and item sets against the game data (ITEM-01-T1).
//! Skips without the install or the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use sf_game::items::{flags, set_effect};
use sf_game::trade::{price_asked, price_paid};
use sf_game::TradeCatalog;

fn database() -> Option<sf_data::Database> {
    let cff = common::install_root()?.join("data").join("GameData.cff");
    cff.is_file()
        .then(|| sf_data::Database::load(&cff).unwrap())
}

/// The thirteen merchants of Greyfell (units placed on the map) are all in the merchant table,
/// hold goods, and name only items of the item table; every rate row names a category.
#[test]
fn greyfells_merchants_have_goods_and_rates() {
    let (Some(db), Some(map)) = (
        database(),
        common::corpus_map("map/campaign/000_Greyfell.map"),
    ) else {
        println!("skip: no install or corpus");
        return;
    };
    let catalog = TradeCatalog::from_database(&db);
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let merchants: BTreeSet<u16> = doc
        .views
        .objects
        .iter()
        .filter_map(|o| catalog.merchant_of_unit(o.unit_id()))
        .collect();
    assert_eq!(merchants.len(), 13, "{merchants:?}");
    for m in &merchants {
        let goods = &catalog.initial_goods()[m];
        assert!(!goods.is_empty(), "merchant {m}");
        for item in goods.keys() {
            assert!(
                catalog.items.row(*item).is_some(),
                "merchant {m}: item {item}"
            );
        }
        // A merchant lists rates for the equipment category at least; a good of a category he
        // lists no rate for is priced at the table (merchant 21 holds a rune, category 2).
        assert!(catalog.rate(*m, 1).is_some(), "merchant {m}");
    }
}

/// A scroll from Greyfell's first merchant: the table price times his rate; a merchant with a
/// rate pays `(200 - rate)` percent for what the player sells.
#[test]
fn a_scroll_costs_the_table_price_times_the_merchants_rate() {
    let Some(db) = database() else {
        println!("skip: no install");
        return;
    };
    let catalog = TradeCatalog::from_database(&db);
    // Merchant 22 (unit 966) has rate 103 for scrolls; scroll 1488 is in his goods.
    let row = catalog.items.row(1488).copied().unwrap();
    assert_eq!(catalog.rate(22, row.kind), Some(103));
    assert_eq!(
        price_asked(&row, Some(103), 0),
        (u64::from(row.asked) * 103 / 100) as u32
    );
    assert_eq!(
        price_paid(&row, Some(103), 0),
        (u64::from(row.paid) * 97 / 100) as u32
    );
    // The shipped table always pays less than it asks.
    let worse = catalog.items.row(1488).map(|r| r.paid < r.asked).unwrap();
    assert!(worse);
}

/// The sell handler computes the Charisma share in 32 bits and the shipped prices reach its wrap
/// (ITEM-01-2); this records the fact.
#[test]
fn the_shipped_prices_reach_the_sell_handlers_32_bit_wrap() {
    let Some(db) = database() else {
        println!("skip: no install");
        return;
    };
    let max_paid = db
        .table(2003)
        .unwrap()
        .iter()
        .filter_map(|r| r.u32("MerchantPurchasePrice"))
        .max()
        .unwrap();
    let max_rate = db
        .table(2047)
        .unwrap()
        .iter()
        .filter_map(|r| r.u16("PriceModifier"))
        .max()
        .unwrap();
    let min_rate = db
        .table(2047)
        .unwrap()
        .iter()
        .filter_map(|r| r.u16("PriceModifier"))
        .min()
        .unwrap();
    println!("max paid {max_paid}, rates {min_rate}..{max_rate}");
    // The sell handler's Charisma step is `price * share / 100` in 32 bits with a share up to
    // 1,000: it wraps for a price above 4,294,967 copper. The window's own price function uses 64
    // bits. OpenForce uses 64 bits for both (ITEM-01-2: the engine's wrap is not copied).
    let best = u64::from(max_paid) * u64::from(200 - min_rate) / 100;
    let wraps = best * 1000 >= u64::from(u32::MAX);
    println!("a sale at the best rate reaches {best} copper; the 32-bit handler wraps: {wraps}");
    assert!(wraps, "the shipped data does reach the wrap");
}

/// Nineteen sets of three pieces each, every piece worn in its own slot kind, and each set's
/// effect is one of the nine.
#[test]
fn every_set_has_three_pieces_and_a_known_effect() {
    let Some(db) = database() else {
        println!("skip: no install");
        return;
    };
    let catalog = TradeCatalog::from_database(&db);
    let mut by_set: BTreeMap<u8, Vec<u16>> = BTreeMap::new();
    for r in db.table(2003).unwrap().iter() {
        let set = r.u8("SetID").unwrap();
        if set != 0 {
            by_set
                .entry(set)
                .or_default()
                .push(r.u16("ItemID").unwrap());
        }
    }
    assert_eq!(by_set.len(), 19);
    for (set, items) in &by_set {
        assert_eq!(items.len(), 3, "set {set}");
        let effect = catalog.items.set_effect(*set);
        assert!((1..=9).contains(&effect), "set {set}: effect {effect}");
        // Wearing all three gives the effect; two give nothing.
        let mut worn = [0u16; 16];
        for (i, item) in items.iter().enumerate() {
            worn[i] = *item;
        }
        assert_eq!(catalog.items.set_bonus(&worn), effect, "set {set}");
        worn[2] = 0;
        assert_eq!(catalog.items.set_bonus(&worn), 0, "set {set}");
    }
    // Spot checks against the text of the set descriptions.
    assert_eq!(catalog.items.set_effect(2), set_effect::REGENERATION);
    assert_eq!(catalog.items.set_effect(15), set_effect::SPELL_COST);
    assert_eq!(catalog.items.set_effect(16), set_effect::AURA_COST);
}

/// SPELL-01 open question 8: a figure that puts on a whole set carries the set's type (record
/// byte 690) for all nine effects, and loses it when a piece comes off.
#[test]
fn a_figure_wearing_a_set_carries_its_type() {
    let Some(db) = database() else {
        println!("skip: no install");
        return;
    };
    let units = sf_game::UnitCatalog::from_database(&db);
    let mut by_set: BTreeMap<u8, Vec<u16>> = BTreeMap::new();
    for r in db.table(2003).unwrap().iter() {
        let set = r.u8("SetID").unwrap();
        if set != 0 {
            by_set
                .entry(set)
                .or_default()
                .push(r.u16("ItemID").unwrap());
        }
    }
    let mut seen = BTreeSet::new();
    for (set, items) in &by_set {
        let effect = units.item_rules().set_effect(*set);
        let mut f = sf_game::Figure::default();
        for (i, item) in items.iter().enumerate() {
            units.equip(&mut f, i as u8, *item);
        }
        assert_eq!(f.set_bonus, effect, "set {set}");
        units.unequip(&mut f, 0);
        assert_eq!(f.set_bonus, 0, "set {set}");
        seen.insert(effect);
    }
    assert_eq!(seen.len(), 9, "every effect 1..9 is worn by some set");
}

/// The equip check on real rows: a spear asks two skills at once (flag bit 4), a shield any of
/// four schools, a rune its level.
#[test]
fn the_equip_check_follows_the_item_rows() {
    let Some(db) = database() else {
        println!("skip: no install");
        return;
    };
    let catalog = TradeCatalog::from_database(&db);
    let items = &catalog.items;
    // 4410 Bronze Spear: {1,1,2} and {2,0,2}, all required.
    assert!(items.row(4410).unwrap().flags & flags::ALL_REQUIREMENTS != 0);
    assert!(items.requirements_met(4410, 1, &[[1, 1, 2], [2, 0, 2]]));
    assert!(
        !items.requirements_met(4410, 99, &[[1, 1, 2]]),
        "one skill is not enough"
    );
    assert!(!items.requirements_met(4410, 99, &[[1, 1, 1], [2, 0, 2]]));
    // 704 Shield of Galeritus: any of the four schools at 5.
    assert!(items.requirements_met(704, 1, &[[6, 0, 5]]));
    assert!(!items.requirements_met(704, 1, &[[6, 0, 4]]));
    // 761 Rune Priest Thalia: hero level 3.
    assert!(!items.requirements_met(761, 2, &[]));
    assert!(items.requirements_met(761, 3, &[]));
    // Nothing is asked of an item without rows.
    assert!(items.requirements_met(1, 1, &[]));
}

/// Putting on the third piece of a set gives the figure the set's effect, taking one off takes it
/// away, and the byte survives the record (ITEM-01-6).
#[test]
fn wearing_three_pieces_arms_the_set_effect() {
    let Some(db) = database() else {
        println!("skip: no install");
        return;
    };
    let units = sf_game::UnitCatalog::from_database(&db);
    let mut hero = sf_game::Figure::default();
    // Set 6 (3781 weapon, 3782 helm, 3783 chest): the spell-cost effect.
    units.equip(&mut hero, 1, 3781);
    units.equip(&mut hero, 0, 3782);
    assert_eq!(hero.set_bonus, 0, "two pieces");
    units.equip(&mut hero, 2, 3783);
    assert_eq!(hero.set_bonus, set_effect::SPELL_COST);
    let mut record = vec![0u8; sf_game::ENGINE_RECORD_SIZE];
    assert!(hero.write_engine_record(&mut record));
    assert_eq!(
        record[690],
        set_effect::SPELL_COST,
        "the record's last byte"
    );
    let read = sf_game::Figure::from_engine_record(&record).unwrap();
    assert_eq!(read.set_bonus, set_effect::SPELL_COST);
    units.unequip(&mut hero, 0);
    assert_eq!(hero.set_bonus, 0);
}
