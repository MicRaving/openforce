// SPDX-License-Identifier: GPL-3.0-or-later
//! Learning spells from scrolls and memorising them (SPELL-01-25, ITEM-01-9), headless on
//! Greyfell's avatar. Skips without the install and the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{greyfell_grid, install_root, job_table};
use sf_game::items::ItemCatalog;
use sf_game::loot::{Inventory, LootCatalog};
use sf_game::spellmemory::{SpellError, BOOK_PAGE, MEMORY_SLOTS, SCROLL_PAGE};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, Cell, StarterKit, World};

/// `Scroll Pain Lvl 1` and the installed `Spell Manadrain Lvl 1` it becomes (chunk 2013; the
/// Pain kit's comments name both).
const SCROLL: u16 = 1585;
const SPELL: u16 = 1578;
const OWNER: u16 = 1;

struct Rig {
    world: World,
    hero: u16,
    rules: ItemCatalog,
}

fn rig() -> Option<Rig> {
    let (grid, install) = (greyfell_grid()?, install_root()?);
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let units = Arc::new(UnitCatalog::from_database(&db));
    let mut world = World::new(grid, job_table(&install));
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    world.loot.catalog = Some(LootCatalog::from_database(&db));
    let at = Cell::new(193, 285);
    let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), at);
    hero.cell = at;
    hero.destination = at;
    hero.owner = OWNER;
    hero.job.task = sf_game::figure::KIND_AVATAR;
    let slot = world.free_slot()?;
    world.insert(slot, hero);
    Some(Rig {
        world,
        hero: slot,
        rules: ItemCatalog::from_database(&db),
    })
}

fn page_of(world: &World) -> impl Fn(u16) -> u8 {
    let catalog = world.loot.catalog.clone();
    move |i| {
        catalog
            .as_ref()
            .and_then(|c| c.item(i))
            .map_or(0, |i| i.page())
    }
}

fn bag_with(world: &World, items: &[u16]) -> Inventory {
    let page_of = page_of(world);
    let mut inv = Inventory::default();
    for item in items {
        inv.put(*item, 1, page_of(*item), &page_of);
    }
    inv
}

#[test]
fn a_scroll_in_the_book_is_the_installed_spell() {
    let Some(mut r) = rig() else {
        println!("skip: install absent");
        return;
    };
    assert_eq!(
        r.rules.changed(SCROLL),
        Some(SPELL),
        "2013: scroll -> spell"
    );
    let bag = bag_with(&r.world, &[SCROLL]);
    r.world.loot.set_inventory(OWNER, bag);
    let inv = r.world.loot.inventory(OWNER).unwrap();
    assert_eq!(inv.entries[0].page, SCROLL_PAGE);
    assert_eq!(r.world.learn_spell(OWNER, 0, &r.rules), Ok(SPELL));
    let inv = r.world.loot.inventory(OWNER).unwrap();
    assert_eq!(inv.entries.len(), 1, "the scroll is used up");
    assert_eq!(
        (inv.entries[0].item, inv.entries[0].page),
        (SPELL, BOOK_PAGE)
    );
    assert_eq!(r.world.known_spell_items(OWNER), vec![SPELL]);
    // A second scroll of the same spell is refused and stays in the backpack: the spell-book
    // page handler (0x006450C0, reached by the move's case 9) converts the scroll and, when the
    // installed spell is already on the page, answers 0x102 and adds nothing.
    let mut bag = r.world.loot.inventory(OWNER).unwrap().clone();
    let pf = page_of(&r.world);
    bag.put(SCROLL, 1, SCROLL_PAGE, &pf);
    r.world.loot.set_inventory(OWNER, bag);
    // The world lists its items in the engine's own order, pages ascending (SAVE-01-T18), so the
    // scroll's place in the list is found, not assumed.
    let scroll = r
        .world
        .loot
        .inventory(OWNER)
        .and_then(|inv| inv.entries.iter().position(|e| e.item == SCROLL))
        .expect("the scroll is in the bag");
    assert_eq!(
        r.world.learn_spell(OWNER, scroll, &r.rules),
        Err(SpellError::AlreadyKnown)
    );
    // An item that is no scroll cannot be learned: the book's own spell row is found the same way.
    let book = r
        .world
        .loot
        .inventory(OWNER)
        .and_then(|inv| inv.entries.iter().position(|e| e.item != SCROLL))
        .expect("the spell book row is in the bag");
    assert_eq!(
        r.world.learn_spell(OWNER, book, &r.rules),
        Err(SpellError::NotAScroll)
    );
}

#[test]
fn memorising_runs_the_equip_check_and_fills_the_bar() {
    let Some(mut r) = rig() else {
        println!("skip: install absent");
        return;
    };
    let bag = bag_with(&r.world, &[SCROLL]);
    r.world.loot.set_inventory(OWNER, bag);
    // Not known yet: refused.
    assert_eq!(
        r.world
            .memorise_spell(OWNER, 0, r.hero, SPELL, None, &r.rules),
        Err(SpellError::NotKnown)
    );
    r.world.learn_spell(OWNER, 0, &r.rules).unwrap();
    // The requirement rows of the spell item (chunk 2017): without the skill the check fails.
    let rows = r.rules.requirements(SPELL).to_vec();
    println!("requirements of {SPELL}: {rows:?}");
    r.world.xp.set_abilities(OWNER, vec![[0xFF; 3]; 10]);
    let bare = r.world.may_memorise(OWNER, r.hero, SPELL, &r.rules);
    let skill_rows = rows.iter().filter(|q| q.skill != 0).count();
    if skill_rows > 0 {
        assert!(!bare, "no skill: the check fails");
        assert_eq!(
            r.world
                .memorise_spell(OWNER, 0, r.hero, SPELL, None, &r.rules),
            Err(SpellError::Requirements)
        );
        assert!(r.world.spellbook(r.hero).is_empty(), "nothing memorised");
    }
    // With the skills the rows ask for, it goes to the first free slot and the bar shows it.
    let mut slots = vec![[0xFF; 3]; 10];
    for (i, q) in rows.iter().filter(|q| q.skill != 0).enumerate() {
        slots[i] = [q.skill, q.sub, q.level];
    }
    r.world.xp.set_abilities(OWNER, slots);
    assert_eq!(
        r.world
            .memorise_spell(OWNER, 0, r.hero, SPELL, None, &r.rules),
        Ok(0)
    );
    assert_eq!(r.world.spell_memory(OWNER, 0)[0], SPELL);
    assert_eq!(r.world.spellbook(r.hero), &[14], "Pain's spell id (T-000)");
    // SPELL-01-53 (0x0062AB90 case 10): its recast runs from the memorising, 2000 ms for Pain.
    assert_eq!(r.world.own_recharge_left(r.hero, 14), 20);
    // Onto slot 3 it moves (the slots swap); the bar keeps the gap.
    assert_eq!(
        r.world
            .memorise_spell(OWNER, 0, r.hero, SPELL, Some(3), &r.rules),
        Ok(3)
    );
    assert_eq!(r.world.spellbook(r.hero), &[0, 0, 0, 14]);
    assert_eq!(
        r.world
            .memorise_spell(OWNER, 0, r.hero, SPELL, Some(MEMORY_SLOTS), &r.rules),
        Err(SpellError::BadSlot)
    );
    // Two slots swap; forgetting empties one and leaves the spell in the book.
    r.world.swap_spell_memory(OWNER, 0, r.hero, 3, 5).unwrap();
    assert_eq!(r.world.spell_memory(OWNER, 0)[5], SPELL);
    r.world.forget_spell(OWNER, 0, r.hero, 5).unwrap();
    assert!(r.world.spellbook(r.hero).is_empty());
    assert_eq!(r.world.known_spell_items(OWNER), vec![SPELL]);
    assert_eq!(
        r.world.forget_spell(OWNER, 0, r.hero, 5),
        Err(SpellError::BadSlot)
    );
}

/// The memorise handler refuses a quest-flagged spell item (the flag test vt+0xC8, answer 0xC).
/// No shipped spell item carries the flag, so the row is made here. The hard-coded id list
/// 0x0062F070 (items 3207..3217, the eleven combat arts) is refused by [`sealed_art`].
#[test]
fn a_quest_flagged_spell_item_cannot_be_memorised() {
    let Some(mut r) = rig() else {
        println!("skip: install absent");
        return;
    };
    r.rules.insert_item(
        SPELL,
        sf_game::items::ItemRow {
            flags: 0x04,
            ..sf_game::items::ItemRow::default()
        },
    );
    assert_eq!(
        r.world
            .memorise_spell(OWNER, 0, r.hero, SPELL, None, &r.rules),
        Err(SpellError::Sealed)
    );
}

/// The memorise handler's own hard-coded list 0x0062F070 refuses the eleven combat arts
/// (3207..3217) whatever the book holds - they reach the bar through the ability trainer's
/// auto-learn (0x00626770 -> 0x00624630 with the flag 1), never by a drag.
#[test]
fn a_combat_art_of_the_sealed_list_cannot_be_memorised() {
    let Some(mut r) = rig() else {
        println!("skip: install absent");
        return;
    };
    for item in 3207..=3217u16 {
        assert!(sf_game::spellmemory::sealed_art(item), "item {item}");
        // The list is tested before the category and book tests, so a book copy is enough.
        let bag = bag_with(&r.world, &[SCROLL]);
        r.world.loot.set_inventory(OWNER, bag);
        // Put the art into the book as if it were learned (the engine's own install).
        let of = page_of(&r.world);
        let mut inv = r.world.loot.inventory(OWNER).cloned().unwrap_or_default();
        inv.put(item, 1, 0x09, &of);
        r.world.loot.set_inventory(OWNER, inv);
        assert_eq!(
            r.world
                .memorise_spell(OWNER, 0, r.hero, item, None, &r.rules),
            Err(SpellError::Sealed),
            "item {item}"
        );
    }
    assert!(!sf_game::spellmemory::sealed_art(3218));
    assert!(!sf_game::spellmemory::sealed_art(3206));
}

/// With all ten memory slots used, a spell clicked into the bar is refused and the memory is
/// untouched. The engine's memory is a map keyed by (character, slot); the destination slot
/// comes from the order, and the slot lookup `vt +0x90` (0x006490E0) only answers where a spell
/// already sits - it never chooses a slot, so there is no "first slot" fallback.
#[test]
fn a_full_memory_refuses_a_new_spell_instead_of_overwriting_slot_0() {
    let Some(mut r) = rig() else {
        println!("skip: install absent");
        return;
    };
    let bag = bag_with(&r.world, &[SCROLL]);
    r.world.loot.set_inventory(OWNER, bag);
    r.world.learn_spell(OWNER, 0, &r.rules).unwrap();
    let rows = r.rules.requirements(SPELL).to_vec();
    let mut slots = vec![[0xFF; 3]; 10];
    for (i, q) in rows.iter().filter(|q| q.skill != 0).enumerate() {
        slots[i] = [q.skill, q.sub, q.level];
    }
    r.world.xp.set_abilities(OWNER, slots);
    assert!(
        r.world.may_memorise(OWNER, r.hero, SPELL, &r.rules),
        "the requirements are met, so the full check is what refuses"
    );
    let mut memory = [0u16; MEMORY_SLOTS];
    for (i, cell) in memory.iter_mut().enumerate() {
        *cell = 2000 + u16::try_from(i).unwrap();
    }
    r.world.set_spell_memory(OWNER, 0, None, memory);
    let refused = r
        .world
        .memorise_spell(OWNER, 0, r.hero, SPELL, None, &r.rules);
    assert!(
        refused.is_err(),
        "no free slot: nothing is memorised (base: Ok(0), slot 0 overwritten)"
    );
    assert_eq!(
        r.world.spell_memory(OWNER, 0),
        memory,
        "the ten slots are untouched"
    );
    // A named slot still takes the spell (the drop path).
    assert_eq!(
        r.world
            .memorise_spell(OWNER, 0, r.hero, SPELL, Some(4), &r.rules),
        Ok(4)
    );
}
