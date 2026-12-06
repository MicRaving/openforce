// SPDX-License-Identifier: GPL-3.0-or-later
//! The loot classes on real map data (`SF2-LOOT-E-SCRIPT`, `SF2-LOOT-D-DIALOG`):
//! `EntityLootAdd` pushes its entry `Amount` times and re-rolls the list, `EntityLootRemove` clears
//! the slots, the generic entries or one item, `FigureLootableDirectly` offers a live figure, and
//! the two dialog conditions follow the world's loot-window flag.
//!
//! Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::rc::Rc;

use sf2_data::layers::LayerStack;
use sf2_game::{EntityClass, Product, World};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;
use sf2_script::{Arg, GameWorld, ScriptWorld};

/// The spelling a script uses, as a lookup key (`SF2-PAK-MOUNT`).
fn normalise(path: &str) -> String {
    let mut s = path.replace('/', "\\");
    while let Some(rest) = s.strip_prefix(".\\") {
        s = rest.to_string();
    }
    s.split('\\')
        .map(|part| part.trim_end_matches([' ', '.']))
        .collect::<Vec<_>>()
        .join("\\")
        .to_ascii_lowercase()
}

/// p301 of the Gold install with the layer stack attached, as a script world.
fn p301() -> Option<GameWorld> {
    let root = PathBuf::from(std::env::var_os("SPELLFORCE2_INSTALL").filter(|v| !v.is_empty())?);
    if !root.is_dir() {
        return None;
    }
    let mount = Installs::with_roots(Some(root), None, None)
        .open_campaign(Campaign::ShadowWars)
        .expect("the Gold install mounts");
    let image = mount
        .read(&normalise("base\\map\\campaign\\p301_iron_fields.map"))
        .expect("p301");
    let stack = Rc::new(LayerStack::from_mount(&mount).expect("the Gold layers stack"));
    let map = sf2_map::Map::parse(&image).expect("the map parses");
    let world = World::load(&map, &stack, Product::Gold).expect("the world loads");
    Some(GameWorld::with_stack(world, stack))
}

fn slot_ids(game: &GameWorld, tag: &str) -> Vec<u32> {
    let entity = game
        .world()
        .entities_tagged(tag)
        .next()
        .map(|e| e.id)
        .expect("the tag is on the map");
    game.world()
        .loot_slots(entity)
        .map(|slots| slots.iter().map(|slot| slot.id).collect())
        .unwrap_or_default()
}

#[test]
fn an_entity_loot_add_pushes_its_entry_twice_and_re_rolls_the_whole_list() {
    let Some(mut game) = p301() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // The map's own two tutorial entries (259, 258), both certain.
    assert_eq!(slot_ids(&game, "SecondEncounter1"), [259, 258]);
    game.action(
        "CScriptActionEntityLootAdd",
        &[
            Arg::str("SecondEncounter1"),
            Arg::Int(100),
            Arg::Int(1),
            Arg::Int(438),
            Arg::Int(2),
            Arg::Int(0),
            Arg::Int(0),
        ],
    );
    // `Amount = 2` repeats the entry; the whole list is rolled again, so the two map entries drop
    // once more as well.
    assert_eq!(slot_ids(&game, "SecondEncounter1"), [259, 258, 438, 438]);
    assert!(
        !game
            .unmodelled()
            .keys()
            .any(|class| class.contains("EntityLoot")),
        "{:?}",
        game.unmodelled()
    );

    // By item id: both 438 entries and their slots go.
    game.action(
        "CScriptActionEntityLootRemove",
        &[
            Arg::str("SecondEncounter1"),
            Arg::Int(1),
            Arg::Int(438),
            Arg::Int(0),
        ],
    );
    assert_eq!(slot_ids(&game, "SecondEncounter1"), [259, 258]);

    // RemoveAll clears the slots; the authored list stays (a re-roll is possible).
    game.action(
        "CScriptActionEntityLootRemove",
        &[
            Arg::str("SecondEncounter1"),
            Arg::Int(0),
            Arg::Int(0),
            Arg::Int(1),
        ],
    );
    assert_eq!(slot_ids(&game, "SecondEncounter1"), Vec::<u32>::new());
    let entity = game
        .world()
        .entities_tagged("SecondEncounter1")
        .next()
        .map(|e| e.id)
        .expect("the tag is on the map");
    assert_eq!(
        game.world().loot().entries(entity).map(|e| e.len()),
        Some(2),
        "RemoveAll keeps the authored entries"
    );
}

#[test]
fn the_loot_dialog_conditions_follow_the_world_flag() {
    let Some(mut game) = p301() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    assert!(!game.condition("CScriptConditionDialogLootIsVisible", &[]));
    assert!(!game.condition("CScriptConditionTutorialIsLootDialogVisible", &[]));
    game.world_mut().set_loot_window_open(true);
    assert!(game.condition("CScriptConditionDialogLootIsVisible", &[]));
    assert!(game.condition("CScriptConditionTutorialIsLootDialogVisible", &[]));
    game.world_mut().set_loot_window_open(false);
    assert!(!game.condition("CScriptConditionDialogLootIsVisible", &[]));
    assert!(
        !game
            .unmodelled()
            .keys()
            .any(|class| class.contains("LootDialogVisible")),
        "{:?}",
        game.unmodelled()
    );
}

#[test]
fn figure_lootable_directly_offers_a_live_figures_loot() {
    let Some(mut game) = p301() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let entity = game
        .world()
        .entities_tagged("SecondEncounter1")
        .next()
        .map(|e| e.id)
        .expect("the tag is on the map");
    assert_eq!(
        game.world().entity(entity).map(|e| e.class),
        Some(EntityClass::Figure)
    );
    assert!(
        game.world().entity(entity).is_some_and(|e| e.alive),
        "the map's figure is alive at load"
    );
    assert!(
        !game.world().loot_possible(entity),
        "a live figure is not a loot source"
    );
    game.action(
        "CScriptActionFigureLootableDirectly",
        &[Arg::str("SecondEncounter1")],
    );
    assert!(game.world().loot_possible(entity));
    assert!(
        !game
            .unmodelled()
            .keys()
            .any(|class| class.contains("LootableDirectly")),
        "{:?}",
        game.unmodelled()
    );
}
