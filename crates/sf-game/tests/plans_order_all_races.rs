// SPDX-License-Identifier: GPL-3.0-or-later
//! The plan board's order for all six races (O5-16, UI-01-182): a kit fills slot K with the kit's
//! item K, and a plan a script gives later takes the **lowest free slot of its own page** (the
//! engine's add, 0x0064F1C0), so the board reads in the order the plans were acquired - a tier-2
//! plan given before a tier-1 plan stays before it, however the backpack's other pages are
//! filled or emptied in between. Before the fix the page-less add used the lowest slot free in
//! the whole bag, which reordered the later plans once a lower backpack slot was freed.
//!
//! Needs the install; skips without it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod common;

use std::sync::Arc;

use sf_game::loot::{InventoryEntry, ItemInfo, LootCatalog};
use sf_game::rts::plans::{PlanKit, BUILDING_PLAN_PAGE, KIT_RACE_PAGE};
use sf_game::rts::RtsCatalog;
use sf_game::World;

const PLAYER: u16 = 1;

#[test]
fn every_races_board_keeps_the_kit_then_the_acquisition_order() {
    let Some(install) = common::install_root() else {
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let rts = RtsCatalog::from_database(&db);
    let loot = LootCatalog::from_database(&db);
    let mut races_checked = 0;
    for engine_race in 1..=6u8 {
        let item_race = rts.plans.item_race(engine_race);
        // The race's building plans, the dependent ones (tier 2 and up) first: the order a
        // campaign's quests hand them out in, the later ones being the basic plans.
        let mut kinds: Vec<u8> = rts
            .buildings
            .iter()
            .filter(|(k, d)| d.race == engine_race && rts.plans.building_board(**k).is_some())
            .map(|(k, _)| *k)
            .collect();
        if kinds.len() < 6 {
            continue;
        }
        kinds.sort_by_key(|k| (rts.buildings[k].requires == 0, *k));
        let (kit_kinds, given) = kinds.split_at(3);
        let board_of = |k: &u8| rts.plans.building_board(*k).unwrap();
        let n = KIT_RACE_PAGE
            .iter()
            .position(|o| *o == item_race - 1)
            .expect("a kit race for the page");
        let mut w = World::new(
            sf_game::MapGrid::flat(16),
            sf_game::JobTable::from_millis(&[]),
        );
        w.rts.catalog = Some(Arc::new(rts.clone()));
        w.loot.catalog = Some(loot.clone());
        // A played hero's bag: the first slots of another page are taken.
        let mut bag = sf_game::loot::Inventory::default();
        let filler = loot_filler(&loot);
        for slot in 0..16u16 {
            bag.entries.push(InventoryEntry {
                slot,
                item: filler,
                count: 1,
                page: 1,
            });
        }
        w.loot.set_inventory(PLAYER, bag);
        let mut kit = PlanKit::default();
        kit.buildings
            .push((n as u8, kit_kinds.iter().map(board_of).collect()));
        w.apply_plan_kit(PLAYER, &kit);
        // The rest arrive one by one, a backpack piece freed (a low slot) before each.
        for (i, k) in given.iter().enumerate() {
            let mut bag = w.loot.inventory(PLAYER).cloned().unwrap();
            bag.entries
                .retain(|e| !(e.page == 1 && e.slot == (i as u16 * 3) % 16));
            w.give_to_bag(&mut bag, board_of(k), 1, false);
            w.loot.set_inventory(PLAYER, bag);
        }
        let want: Vec<u8> = kinds.clone();
        assert_eq!(
            w.building_plans(PLAYER, engine_race),
            want,
            "race {engine_race}: kit first, then the plans in the order given"
        );
        let page = BUILDING_PLAN_PAGE + item_race - 1;
        let mut slots: Vec<u16> = w
            .loot
            .inventory(PLAYER)
            .unwrap()
            .entries
            .iter()
            .filter(|e| e.page == page)
            .map(|e| e.slot)
            .collect();
        slots.sort_unstable();
        assert_eq!(
            slots,
            (0..kinds.len() as u16).collect::<Vec<_>>(),
            "race {engine_race}: the board is dense, one plan to a cell"
        );
        races_checked += 1;
    }
    assert!(races_checked >= 5, "{races_checked} races had plans");
}

/// Any item of the backpack page (`ItemType1` 1).
fn loot_filler(loot: &LootCatalog) -> u16 {
    (1..4000u16)
        .find(|i| {
            loot.item(*i)
                .is_some_and(|x: ItemInfo| x.kind == 1 && x.page() == 1)
        })
        .expect("a backpack item")
}
