// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpses loot exactly like chests (WP-r62, owner row "Corpses should have the exact same
//! loot logic as chests"): the same slot roll over the same tables (`roll_drop`), the same
//! take rules into the inventory (`give_loot`: the room check, the scroll replacement), the
//! same loot window. These tests pin the equivalence so a later change cannot split the two
//! paths silently. (LOOT-01-15; the per-source differences the engine itself has - a kill's
//! coins, the corpse's roll at death against the chest's roll at the map build, the two reach
//! rules of LOOT-01-7 / -9 - stay as they are.)

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::figure::figure_flags;
use sf_game::loot::{ItemInfo, LootCatalog, LootSlot};
use sf_game::{Cell, Figure, JobTable, MapGrid, World};

const UNIT: u16 = 777;
const OBJECT: u16 = 0x300;
const PLAIN: u16 = 5;
const OTHER: u16 = 6;

fn slots() -> Vec<LootSlot> {
    vec![
        LootSlot {
            index: 1,
            first: (PLAIN, 100),
            second: (0, 0),
            fallback: 0,
        },
        LootSlot {
            index: 2,
            first: (OTHER, 100),
            second: (0, 0),
            fallback: 0,
        },
    ]
}

fn catalog() -> LootCatalog {
    let mut catalog = LootCatalog::default();
    for id in [PLAIN, OTHER] {
        catalog.insert_item(
            id,
            ItemInfo {
                kind: 1,
                kind2: 0,
                flags: 0,
                set_id: 0,
            },
        );
    }
    for slot in slots() {
        catalog.insert_unit_slot(UNIT, slot);
        catalog.insert_object_slot(OBJECT, slot);
    }
    catalog
}

/// An empty world with the shared catalog: the hero (figure 1) and, for the corpse half, a
/// monster of `UNIT` beside it.
fn world() -> World {
    let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    w.loot.catalog = Some(catalog());
    w.insert(
        1,
        Figure {
            owner: 1,
            cell: Cell::new(10, 10),
            ..Figure::default()
        },
    );
    w
}

fn monster_at(cell: Cell) -> Figure {
    let mut f = Figure {
        owner: 0,
        cell,
        ..Figure::default()
    };
    f.unit_id = UNIT;
    f
}

#[test]
fn a_corpse_rolls_its_drop_the_way_a_chest_does() {
    // The chest: the same slots, rolled once on the loot stream (roll_chests).
    let mut chest_world = world();
    assert!(chest_world
        .map_objects
        .set(Cell::new(11, 10), OBJECT, 0, false, false));
    let chest = chest_world
        .map_objects
        .at(Cell::new(11, 10))
        .map(|o| o.id)
        .unwrap();
    chest_world.loot.roll_chests(&[(chest, OBJECT)], 6);
    let chest_items = chest_world.loot.chest_items(chest).unwrap().to_vec();

    // The corpse: the monster dies (no credited killer, so no coin draws precede the roll) and
    // its drop lands `loot_flag_delay` ticks later, on its own identically-seeded stream.
    let mut corpse_world = world();
    corpse_world.insert(2, monster_at(Cell::new(12, 10)));
    corpse_world.deal_damage(1, 2, 0x7FFF);
    let mut planner = sf_game::GridPlanner;
    for _ in 0..16 {
        if !corpse_world.loot.corpse_items(2).is_empty() {
            break;
        }
        corpse_world.step(&mut planner);
    }
    let corpse_items = corpse_world.loot.corpse_items(2).to_vec();

    assert_eq!(
        corpse_items, chest_items,
        "the same slots on identically-seeded streams roll the same drop"
    );
    assert_eq!(corpse_items, vec![PLAIN, OTHER]);
}

#[test]
fn a_corpse_take_and_a_chest_take_run_the_same_take_rules() {
    // The chest beside the hero, holding the same two items the corpse holds.
    let mut w = world();
    assert!(w
        .map_objects
        .set(Cell::new(11, 10), OBJECT, 0, false, false));
    let chest = w.map_objects.at(Cell::new(11, 10)).map(|o| o.id).unwrap();
    w.loot.set_chest_items(chest, vec![PLAIN, OTHER]);

    // The corpse beside the hero (its HAS_LOOT flag set, its items in the corpse store).
    w.insert(
        2,
        Figure {
            owner: 0,
            cell: Cell::new(12, 10),
            flags: figure_flags::DEAD | figure_flags::HAS_LOOT,
            ..Figure::default()
        },
    );
    w.loot.set_corpse_items(2, vec![PLAIN, OTHER]);

    // Both takes move the same items in the same order into the same inventory.
    let from_corpse = w.take_loot(1, 2).unwrap();
    let from_chest = w.open_chest(1, chest).unwrap();
    assert_eq!(from_corpse, vec![PLAIN, OTHER]);
    assert_eq!(from_chest, vec![PLAIN, OTHER]);
    let bag = w.loot.inventory(1).unwrap();
    assert_eq!(bag.count(PLAIN), 2);
    assert_eq!(bag.count(OTHER), 2);
    assert!(
        w.loot.corpse_items(2).is_empty() && !w.figure(2).unwrap().has_flag(figure_flags::HAS_LOOT)
    );
    assert!(w.loot.chest_items(chest).unwrap().is_empty());

    // The room refusal is the same rule (give_loot's room check, LOOT-01-12): with the page
    // full, nothing moves and the item stays at its source. The error shape differs by API -
    // the corpse's single take reports NoRoom, the chest's take reports what it moved and
    // leaves the rest in the store - the player sees the same thing either way (the item does
    // not arrive), and the windows re-read their store.
    let mut w = world();
    assert!(w
        .map_objects
        .set(Cell::new(11, 10), OBJECT, 0, false, false));
    let chest = w.map_objects.at(Cell::new(11, 10)).map(|o| o.id).unwrap();
    w.loot.set_chest_items(chest, vec![PLAIN]);
    w.insert(
        2,
        Figure {
            owner: 0,
            cell: Cell::new(12, 10),
            flags: figure_flags::DEAD | figure_flags::HAS_LOOT,
            ..Figure::default()
        },
    );
    w.loot.set_corpse_items(2, vec![PLAIN]);
    // A full page of non-stackable pieces.
    let mut bag = sf_game::Inventory::default();
    let capacity = sf_game::loot::page_capacity(sf_game::loot::item_page(1, 0));
    for _ in 0..capacity {
        bag.add(OTHER, 1, false);
    }
    w.loot.set_inventory(1, bag);
    assert_eq!(
        w.take_loot_item(1, 2, 0),
        Err(sf_game::loot::LootError::NoRoom)
    );
    assert_eq!(w.loot.corpse_items(2), [PLAIN]);
    assert_eq!(w.open_chest(1, chest), Ok(vec![]));
    assert_eq!(w.loot.chest_items(chest), Some([PLAIN].as_slice()));
    assert!(w.loot.inventory(1).is_none_or(|bag| bag.count(PLAIN) == 0));
}
