// SPDX-License-Identifier: GPL-3.0-or-later
//! ITEM-01-9: what the shipped item table can be "used" for. The data is the whole answer -
//! v1.66 has no consumable item and no use-an-item command, so these tests pin the absence:
//! the only effect source (chunk 2014) has rows for weapons, scrolls and spell items alone,
//! no category is a consumable and no item carries a stack/charge flag. A potion name in the
//! table is a quest item's name, not a rule. Skips without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

/// The install's `GameData.cff`, or `None` when the corpus is absent.
fn database() -> Option<sf_data::Database> {
    let install = common::install_root()?;
    let cff = install.join("data").join("GameData.cff");
    if !cff.is_file() {
        return None;
    }
    Some(sf_data::Database::load(&cff).unwrap())
}

/// Item id -> its `ItemType1` category, and the items per category.
fn categories(db: &sf_data::Database) -> (BTreeMap<u16, u8>, BTreeMap<u8, usize>) {
    let mut category = BTreeMap::new();
    let mut all = BTreeMap::new();
    for r in db.table(2003).unwrap().iter() {
        let (id, k) = (r.u16("ItemID").unwrap(), r.u8("ItemType1").unwrap());
        category.insert(id, k);
        *all.entry(k).or_default() += 1;
    }
    (category, all)
}

/// The item ids that carry an effect row (chunk 2014), the only data a "use" could read.
fn items_with_effects(db: &sf_data::Database) -> BTreeSet<u16> {
    db.table(2014)
        .unwrap()
        .iter()
        .filter_map(|r| r.u16("ItemID"))
        .collect()
}

#[test]
fn only_weapons_scrolls_and_spells_carry_effect_rows() {
    let Some(db) = database() else {
        return;
    };
    let (category, all) = categories(&db);
    let mut with_effect: BTreeMap<u8, usize> = BTreeMap::new();
    let mut seen = BTreeSet::new();
    for id in items_with_effects(&db) {
        if seen.insert(id) {
            let k = category.get(&id).copied().unwrap_or(255);
            *with_effect.entry(k).or_default() += 1;
        }
    }
    eprintln!("items per ItemType1: {all:?}");
    eprintln!("items with an effect row per ItemType1: {with_effect:?}");
    // 255 = effect rows of ids the item table does not hold (FORMATS.md: two dangling weapon ids).
    for (k, n) in &with_effect {
        match k {
            1 | 4 | 5 => {}
            255 => assert!(*n <= 2, "{n} effect rows name no item"),
            _ => panic!("category {k} carries effect rows: a consumable may exist after all"),
        }
    }
    // The categories the table holds at all: nothing between equipment and the spell items
    // carries an effect, so no item of the shipped game is "used" for an effect.
    assert!(with_effect.contains_key(&4) && with_effect.contains_key(&5));
}

/// ITEM-01-9: the engine's `kGtItemCat*` names (`0x00BCD140..0x00BCD1FC`, registered by the Gt
/// package opener `0x007807F0`) are Equipment, Creo, Summon, Scroll, Spell, UnitPlan,
/// BuildingPlan, Unit, Building, Misc and Parchment - eleven categories, none of them food,
/// drink or a charge. The shipped counts are the census the spec records.
#[test]
fn the_item_categories_are_the_engines_eleven_and_none_is_a_consumable() {
    let Some(db) = database() else {
        return;
    };
    let (_, all) = categories(&db);
    let kinds: BTreeSet<u8> = all.keys().copied().collect();
    assert_eq!(
        kinds,
        (1..=11).collect::<BTreeSet<u8>>(),
        "the shipped table's categories changed: {all:?}"
    );
    let shipped: BTreeMap<u8, usize> = [
        (1, 1_759),
        (2, 346),
        (3, 346),
        (4, 1_904),
        (5, 1_918),
        (6, 48),
        (7, 120),
        (8, 48),
        (9, 120),
        (10, 472),
        (11, 20),
    ]
    .into_iter()
    .collect();
    assert_eq!(all, shipped, "the shipped category census changed");
}

/// ITEM-01-9: the shipped "potion" names are quest items (Misc, flag 0x04) or one equipment
/// piece; none has an effect row, and none names a creature, unit or building. A name is not a
/// rule - a consumable would need a use path and an effect, and v1.66 has neither.
#[test]
fn the_potion_named_items_are_quest_items_without_an_effect() {
    let Some(db) = database() else {
        return;
    };
    let effects = items_with_effects(&db);
    let mut found = Vec::new();
    for r in db.table(2003).unwrap().iter() {
        let id = r.u16("ItemID").unwrap();
        let Some(name) = db.item_name(id) else {
            continue;
        };
        let lower = name.to_lowercase();
        if !["potion", "elixir", "tincture"]
            .iter()
            .any(|word| lower.contains(word))
        {
            continue;
        }
        let kind = r.u8("ItemType1").unwrap();
        found.push((id, name.clone(), kind));
        assert!(
            !effects.contains(&id),
            "item {id} ({name}) has an effect row: a consumable may exist after all"
        );
        assert!(
            kind == 10 || kind == 1,
            "item {id} ({name}) is category {kind}, not a Misc quest item or equipment"
        );
        assert_eq!(
            r.u16("CreoID").unwrap(),
            0,
            "item {id} ({name}) names a creature"
        );
        assert_eq!(
            r.u16("UnitID").unwrap(),
            0,
            "item {id} ({name}) names a unit"
        );
        assert_eq!(
            r.u16("BuildingID").unwrap(),
            0,
            "item {id} ({name}) names a building"
        );
    }
    eprintln!("potion-named items: {found:?}");
    assert!(
        found.len() >= 4,
        "the shipped table's potion-named quest items are gone: {found:?}"
    );
}

/// ITEM-01-9 / ITEM-01-1: no shipped row has the stackable flag (0x01, the stack test
/// `0x0064F1C0`), so a bag entry's count is never a charge, and the flags use only the quest
/// (0x04), important-loot (0x08) and all-requirements (0x10) bits.
#[test]
fn no_item_is_stackable_so_no_item_has_charges() {
    let Some(db) = database() else {
        return;
    };
    let used: BTreeSet<u8> = db
        .table(2003)
        .unwrap()
        .iter()
        .map(|r| r.u8("Flags").unwrap())
        .collect();
    assert_eq!(
        used,
        [0u8, 4, 8, 16].into_iter().collect::<BTreeSet<u8>>(),
        "the shipped item flags changed: a stack or charge bit may have appeared"
    );
}
