// SPDX-License-Identifier: GPL-3.0-or-later
//! The item conditions and the store-linked equipment on the real Iron Fields map
//! (`SF2-HEROES-A-EQUIP`, `SF2-SCRIPT-CMD-PLAYERGIVEITEM`): the tutorial's two items are taken
//! from `SecondEncounter1`'s corpse, equipped through the item store, and the tutorial's own
//! Block8/Block9 conditions answer true; every source of the item search must hold the whole
//! amount by itself.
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
use sf2_game::inventory::item_type;
use sf2_game::{EntityClass, EntityId, EquipRefusal, Pools, Product, Who, World, DEFAULT_PLAYER};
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

/// p301 of the Gold install as a running campaign: the Iron Fields player template (26, avatar 24
/// Andurielle) spawns the avatar and its sheet, so there is something to equip.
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
    let mut world = World::load(&map, &stack, Product::Gold).expect("the world loads");
    let made = world.start_campaign(&stack, 26, Some([100.0, 100.0]));
    assert!(!made.is_empty(), "the Iron Fields template 26 starts");
    Some(GameWorld::with_stack(world, stack))
}

/// The player's avatar sheet's base and equip summands.
fn avatar(game: &GameWorld) -> (Pools, Pools) {
    let block = game
        .world()
        .stat_block(DEFAULT_PLAYER, Who::Avatar)
        .expect("the campaign avatar has a pool block");
    (block.base, block.equip)
}

/// The figure the avatar's sheet writes its pools into.
fn avatar_figure(game: &GameWorld) -> EntityId {
    let unit = game
        .world()
        .player_rpg(DEFAULT_PLAYER)
        .and_then(|rpg| rpg.avatar.as_ref())
        .expect("the campaign avatar has a sheet")
        .unit;
    game.world()
        .figure_of(DEFAULT_PLAYER, unit)
        .expect("the avatar's figure")
}

#[test]
fn the_tutorial_items_are_taken_equipped_and_the_tutorial_conditions_answer() {
    let Some(mut game) = p301() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };

    // The corpse the tutorial's Block8 sends the player to (`tutorial.lua:599-637`).
    let source = game
        .world()
        .entities_tagged("SecondEncounter1")
        .next()
        .map(|entity| entity.id)
        .expect("SecondEncounter1 is placed on p301");
    assert_eq!(
        game.world().entity(source).map(|e| e.class),
        Some(EntityClass::Figure)
    );
    assert!(game.world_mut().change_health(source, -1.0e9).is_some());
    let looter = game
        .world()
        .entities_tagged("pl_HumanAvatar")
        .next()
        .or_else(|| {
            game.world().entities().iter().find(|e| {
                e.alive
                    && e.class == EntityClass::Figure
                    && e.owner.as_deref() == Some(DEFAULT_PLAYER)
            })
        })
        .map(|e| e.id)
        .expect("the human avatar to loot with");
    let player = game
        .world()
        .entity(looter)
        .and_then(|e| e.owner.clone())
        .expect("an owner");
    assert_eq!(player, DEFAULT_PLAYER, "the avatar's player owns the store");

    // The take: the map's two authored entries, both certain (`SF2-LOOT-B-ROLL`).
    let taken = game.world_mut().loot_take(looter, source, None);
    assert!(
        matches!(taken, sf2_game::LootTake::Taken(_)),
        "the take answered {taken:?}"
    );
    for item in [258, 259] {
        assert_eq!(
            game.world()
                .inventory()
                .item_count(&player, item_type::EQUIPMENT, item),
            1,
            "item {item} is in the store"
        );
    }

    // The 9001 rows, from the data: 258 = class 5 (one-handed), 0 armour / 20 health / 20 mana;
    // 259 = class 10 (staff), 0 / 40 / 40 (`[data]` Gold GameData.cff, `SF2-DB-FIELD-9001`). The
    // research's "20/2 and 40/2" read the sixth `u16` (2) as mana; the three pool `u16` after the
    // class byte are 0/20/20 and 0/40/40.
    let knife = game.world().item(258).expect("item 258 is in 9001");
    assert_eq!(
        (knife.kind, knife.armour, knife.health, knife.mana),
        (5, 0, 20, 20)
    );
    let staff = game.world().item(259).expect("item 259 is in 9001");
    assert_eq!(
        (staff.kind, staff.armour, staff.health, staff.mana),
        (10, 0, 40, 40)
    );

    // Block8: `AvatarHasItemEquipment` both ways (store + the two worn searches, all flags on).
    for item in [258, 259] {
        assert!(
            game.condition(
                "CScriptConditionPlayerHasItem",
                &[
                    Arg::str(&player),
                    Arg::Int(item_type::EQUIPMENT),
                    Arg::Int(item),
                    Arg::Int(1),
                    Arg::Int(1),
                    Arg::Int(1),
                ],
            ),
            "PlayerHasItem {item} from the store"
        );
    }

    // Equip the knife: it leaves the store and the equip summand changes by the knife's 9001 values
    // minus the starting weapon it displaces (the campaign avatar starts with 172 in the main
    // hand, `SF2-HEROES-A-START`).
    let (base, before) = avatar(&game);
    let displaced = game
        .world()
        .sheet(&player, Who::Avatar)
        .and_then(|sheet| sheet.equipment.item(6))
        .expect("the avatar starts with a main-hand item");
    let displaced_row = game.world().item(displaced).expect("the item is in 9001");
    let figure = avatar_figure(&game);
    let max_before = game
        .world()
        .entity(figure)
        .and_then(|e| e.stats.as_ref())
        .map(|s| (s.max_health(), s.max_mana(), s.armour))
        .expect("the avatar's figure has stats");
    let slot = game
        .world_mut()
        .equip_item(&player, Who::Avatar, 258)
        .expect("the knife is held and its class names a slot");
    assert_eq!(
        slot, 6,
        "a one-handed weapon goes in the main hand (`SF2-DB-ITEM`)"
    );
    assert_eq!(
        game.world()
            .inventory()
            .item_count(&player, item_type::EQUIPMENT, 258),
        0,
        "equipping takes the item out of the store"
    );
    assert_eq!(
        game.world().inventory().item_count(
            &player,
            item_type::EQUIPMENT,
            i32::try_from(displaced).unwrap_or(0),
        ),
        1,
        "the displaced starting weapon is back in the store"
    );
    let (base_after, after) = avatar(&game);
    assert_eq!(base_after, base, "the base does not change");
    let gain = |new: u16, old: u16| i32::from(new) - i32::from(old);
    assert_eq!(
        after.armour,
        before.armour - u32::from(displaced_row.armour) + u32::from(knife.armour)
    );
    assert_eq!(
        after.health,
        before.health - u32::from(displaced_row.health) + u32::from(knife.health)
    );
    assert_eq!(
        after.mana,
        before.mana - u32::from(displaced_row.mana) + u32::from(knife.mana)
    );
    let max_after = game
        .world()
        .entity(figure)
        .and_then(|e| e.stats.as_ref())
        .map(|s| (s.max_health(), s.max_mana(), s.armour))
        .expect("the avatar's figure has stats");
    assert!(
        (max_after.0 - max_before.0 - gain(knife.health, displaced_row.health) as f32).abs()
            < f32::EPSILON,
        "{max_before:?} -> {max_after:?}"
    );
    assert!(
        (max_after.1 - max_before.1 - gain(knife.mana, displaced_row.mana) as f32).abs()
            < f32::EPSILON
    );
    assert!(
        (max_after.2 - max_before.2 - gain(knife.armour, displaced_row.armour) as f32).abs()
            < f32::EPSILON
    );

    // Block9: `AvatarHasItemEquipped` follows the worn set only.
    assert!(game.condition(
        "CScriptConditionTutorialAvatarHasItemEquipped",
        &[Arg::str(&player), Arg::Int(258)],
    ));
    assert!(!game.condition(
        "CScriptConditionTutorialAvatarHasItemEquipped",
        &[Arg::str(&player), Arg::Int(259)],
    ));
    // The hero form with the avatar's tag answers from the avatar's sheet (the engine's fallback
    // when the roster lookup misses, `SF2-HEROES-A-WORN`).
    assert!(game.condition(
        "CScriptConditionHeroHasItemEquipped",
        &[Arg::str(&player), Arg::str("pl_HumanAvatar"), Arg::Int(258)],
    ));

    // Both tutorial items are main-hand items (class 5 and class 10), so the staff displaces the
    // knife, which goes back to the store; the equip summand is the staff's.
    let slot = game
        .world_mut()
        .equip_item(&player, Who::Avatar, 259)
        .expect("the staff is held");
    assert_eq!(slot, 6, "a staff is a main-hand item too");
    assert_eq!(
        game.world()
            .inventory()
            .item_count(&player, item_type::EQUIPMENT, 258),
        1,
        "the displaced knife is back in the store"
    );
    assert_eq!(
        game.world()
            .inventory()
            .item_count(&player, item_type::EQUIPMENT, 259),
        0
    );
    let (_, staff_worn) = avatar(&game);
    assert_eq!(staff_worn.armour, after.armour);
    assert_eq!(staff_worn.health, after.health - 20 + 40);
    assert_eq!(staff_worn.mana, after.mana - 20 + 40);

    // Unequip returns the staff to the store and the pools to what they were.
    assert_eq!(
        game.world_mut().unequip_item(&player, Who::Avatar, 6),
        Some(259)
    );
    assert_eq!(
        game.world()
            .inventory()
            .item_count(&player, item_type::EQUIPMENT, 259),
        1
    );
    let (_, bare) = avatar(&game);
    assert_eq!(
        bare.armour,
        before.armour - u32::from(displaced_row.armour),
        "the main hand is empty: only the chest armour adds (the starting weapon is in the store)"
    );
    assert_eq!(bare.health, before.health - u32::from(displaced_row.health));
    assert_eq!(bare.mana, before.mana - u32::from(displaced_row.mana));

    // The tutorial's own Block9 OR: one of the two worn is enough (the second `OnOneTimeEvent`
    // lists `AvatarHasItemEquipped` 258 and 259 as alternatives).
    assert!(game
        .world_mut()
        .equip_item(&player, Who::Avatar, 259)
        .is_ok());
    assert!(game.condition(
        "CScriptConditionTutorialAvatarHasItemEquipped",
        &[Arg::str(&player), Arg::Int(259)],
    ));

    // Both conditions are modelled: nothing was recorded.
    assert!(
        !game
            .unmodelled()
            .keys()
            .any(|class| class.contains("HasItem")),
        "{:?}",
        game.unmodelled()
    );
}

#[test]
fn every_item_source_must_hold_the_whole_amount_by_itself() {
    let Some(mut game) = p301() else {
        eprintln!("skip: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let player = DEFAULT_PLAYER;
    // Item 19 is a ring (class 3) in 9001; hold two, wear one: neither source has two.
    game.world_mut()
        .inventory_mut()
        .give_item(player, item_type::EQUIPMENT, 19, 2);
    assert!(game.world_mut().equip_item(player, Who::Avatar, 19).is_ok());
    assert_eq!(
        game.world()
            .inventory()
            .item_count(player, item_type::EQUIPMENT, 19),
        1
    );
    let ask = |game: &mut GameWorld, amount: i32, equipment: i32, heroes: i32| {
        game.condition(
            "CScriptConditionPlayerHasItem",
            &[
                Arg::str(player),
                Arg::Int(item_type::EQUIPMENT),
                Arg::Int(19),
                Arg::Int(amount),
                Arg::Int(equipment),
                Arg::Int(heroes),
            ],
        )
    };
    assert!(
        !ask(&mut game, 2, 1, 1),
        "one in the store plus one worn is not two (`src: 0x00864CF0` asks each alone)"
    );
    assert!(ask(&mut game, 1, 1, 1));
    assert!(!ask(&mut game, 2, 0, 0), "the store alone holds one");
    assert!(ask(&mut game, 1, 0, 0), "the store alone");
    // A second copy satisfies the store alone.
    game.world_mut()
        .inventory_mut()
        .give_item(player, item_type::EQUIPMENT, 19, 2);
    assert!(ask(&mut game, 2, 0, 0));
    // An amount of 0 is met by definition; an unknown player holds nothing.
    assert!(ask(&mut game, 0, 0, 0));
    assert!(!game.condition(
        "CScriptConditionPlayerHasItem",
        &[
            Arg::str("pl_Untote"),
            Arg::Int(item_type::EQUIPMENT),
            Arg::Int(19),
            Arg::Int(0),
            Arg::Int(1),
            Arg::Int(1),
        ],
    ));
    // An equipment id that is not held or worn anywhere.
    assert!(!game.condition(
        "CScriptConditionPlayerHasItem",
        &[
            Arg::str(player),
            Arg::Int(item_type::EQUIPMENT),
            Arg::Int(250),
            Arg::Int(1),
            Arg::Int(1),
            Arg::Int(1),
        ],
    ));
    // Equipping something the store does not hold is refused and changes nothing.
    assert_eq!(
        game.world_mut().equip_item(player, Who::Avatar, 250),
        Err(EquipRefusal::NotHeld)
    );
    assert_eq!(
        game.world_mut().equip_item(player, Who::Avatar, 9999),
        Err(EquipRefusal::UnknownItem)
    );
}
