// SPDX-License-Identifier: GPL-3.0-or-later
//! Round-47 finding 4: giving and taking items from a script (`TransferItem`, `CGdsTransferItem`
//! 0x008D5070 -> the database server 0x0062C7A0). Greyfell's Sartarius hands the avatar the Liannon
//! pass (item 3198, `script/p63/n3030.lua`), the Red Stone Key (3184) is taken back at the gate
//! (`script/p1/n3164.lua`), and the Shadow Crystal (3200) is taken by npc 3156. Take must find the
//! item where the player keeps it - the backpack **and the worn slots** (the engine's item find
//! walks every page, `EquipmentAll`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::figure::{Cell, Figure};
use sf_game::{GridPlanner, JobTable, MapGrid, World};

const PASS: u16 = 3198;
const RED_KEY: u16 = 3184;

fn world() -> Option<(std::path::PathBuf, World, u16)> {
    let install = common::install_root()?;
    let units = common::unit_catalog(&install)?;
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let mut avatar = units.build_avatar(
        &sf_game::AvatarChoice::default(),
        &sf_game::StarterKit::default(),
        Cell::new(20, 20),
    );
    avatar.cell = Cell::new(20, 20);
    avatar.destination = Cell::new(20, 20);
    let slot = world.free_slot()?;
    world.insert(slot, avatar);
    world.start_idle(slot);
    world.units = Some(units);
    Some((install, world, slot))
}

/// A fresh host runs one self-firing transition holding `actions` until the bus has delivered
/// them (`ACTION_LATENCY` is 2 ticks), then is dropped: a later phase starts from a clean host so
/// the earlier transition cannot fire again.
fn run_actions(install: &std::path::Path, world: &mut World, actions: &[String]) {
    let mut api = sf_scriptapi::ScriptApi::new(install, 63).expect("script host");
    api.load(&[]);
    api.eval(r#"m = GdsMain:CreateStateMachine("_NPC_1", 63, 1, 0, 0)"#)
        .unwrap();
    api.eval(r#"a = m:CreateState("a")"#).unwrap();
    api.eval(r#"t = a:CreateTransition("t", a)"#).unwrap();
    for action in actions {
        api.eval(&format!("t:AddAction({action})")).unwrap();
    }
    for _ in 0..3 {
        world.step(&mut GridPlanner);
        api.pump(world);
    }
    assert!(api.errors().is_empty(), "{:?}", api.errors());
}

fn count(world: &World, item: u16) -> u32 {
    world
        .loot
        .inventory(sf_game::avatar::HERO_OWNER)
        .map_or(0, |b| b.count(item))
}

#[test]
fn a_script_gives_and_takes_items() {
    let Some((install, mut world, _avatar)) = world() else {
        eprintln!("skipped: install absent");
        return;
    };
    run_actions(
        &install,
        &mut world,
        &[
            format!("TransferItem{{GiveItem = {PASS}, Amount = 1, Flag = Give}}"),
            format!("TransferItem{{GiveItem = {RED_KEY}, Amount = 1, Flag = Give}}"),
        ],
    );
    assert_eq!(count(&world, PASS), 1, "the pass is in the backpack");
    assert_eq!(count(&world, RED_KEY), 1, "the red key is in the backpack");
    // The gate takes the key back (`Take` refuses when the player does not hold it; here it does).
    run_actions(
        &install,
        &mut world,
        &[format!(
            "TransferItem{{TakeItem = {RED_KEY}, Amount = 1, Flag = Take}}"
        )],
    );
    assert_eq!(count(&world, RED_KEY), 0, "the key left the backpack");
    assert_eq!(count(&world, PASS), 1, "the pass stays");
}

#[test]
fn a_take_finds_a_worn_item_too() {
    let Some((install, mut world, avatar)) = world() else {
        eprintln!("skipped: install absent");
        return;
    };
    // Wear the item (the engine's find walks the equipment pages as well as the backpack).
    let worn = 653u16;
    let units = world.units.clone().unwrap();
    if let Some(f) = world.figure_mut(avatar) {
        units.equip(f, 0, worn);
    }
    assert_eq!(
        world.figure(avatar).unwrap().equipment[0],
        worn,
        "the item is worn"
    );
    run_actions(
        &install,
        &mut world,
        &[format!(
            "TransferItem{{TakeItem = {worn}, Amount = 1, Flag = Take}}"
        )],
    );
    let f: &Figure = world.figure(avatar).unwrap();
    assert_eq!(f.equipment[0], 0, "the worn item is taken off");
    assert_eq!(count(&world, worn), 0, "and it is not a backpack copy");
}

/// A script's Take finds an item a **hero** of the player wears (the store DB `0x7DA`, character
/// `place + 1`; HERO-01-11): the engine's find walks every inventory page, "the worn slots
/// included" (SCRIPT-02-04). The r47 test covered the avatar's own worn page only.
#[test]
fn a_take_finds_a_heros_worn_item_too() {
    let Some((install, mut world, _avatar)) = world() else {
        eprintln!("skipped: install absent");
        return;
    };
    // Fine Cloth Pants, sub-category 3 -> the legs slot 5.
    const WORN: u16 = 3266;
    const CHARACTER: u8 = 1; // the hero of board place 0
    let mut set = [0u16; 16];
    set[5] = WORN;
    world
        .heroes
        .equipment
        .insert((sf_game::avatar::HERO_OWNER, CHARACTER), set);
    run_actions(
        &install,
        &mut world,
        &[format!(
            "TransferItem{{TakeItem = {WORN}, Amount = 1, Flag = Take}}"
        )],
    );
    let set = world
        .heroes
        .equipment
        .get(&(sf_game::avatar::HERO_OWNER, CHARACTER))
        .copied()
        .unwrap_or_default();
    assert_eq!(set[5], 0, "the hero's worn item is taken off");
    assert_eq!(count(&world, WORN), 0, "and it is not put in the backpack");
}

/// A saved `TransferItem` keeps its direction (the record's flag byte): a host restored from
/// the exported chunks still takes the item (r66, the owner's fish; base: nothing was taken
/// because the restored action had no direction).
#[test]
fn a_restored_take_still_takes() {
    let Some((install, mut world, _avatar)) = world() else {
        eprintln!("skipped: install absent");
        return;
    };
    let mut first = sf_scriptapi::ScriptApi::new(&install, 63).expect("script host");
    first.load(&[]);
    first
        .eval(r#"m = GdsMain:CreateStateMachine("_NPC_1", 63, 1, 0, 0)"#)
        .unwrap();
    first
        .eval(r#"a = m:CreateState("a"); b = m:CreateState("b")"#)
        .unwrap();
    first.eval(r#"t = a:CreateTransition("t", b)"#).unwrap();
    first
        .eval("t:AddAction(TransferItem{TakeItem = 2461, Flag = Take})")
        .unwrap();
    let chunks = first.export_chunks().expect("export");
    let mut api = sf_scriptapi::ScriptApi::new(&install, 63).expect("script host");
    api.import_chunks(&chunks).unwrap();
    let mut bag = world
        .loot
        .inventory(sf_game::avatar::HERO_OWNER)
        .cloned()
        .unwrap_or_default();
    bag.add(2461, 1, false);
    world.loot.set_inventory(sf_game::avatar::HERO_OWNER, bag);
    assert_eq!(count(&world, 2461), 1);
    for _ in 0..4 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    assert_eq!(count(&world, 2461), 0, "the restored take removed the item");
}

/// `Exchange` without a give item does nothing (0x0062C7A0 looks the give item up before it takes
/// anything), before a save and after a load: the record keeps the script's own flag byte
/// (0x008DC710). Shipped use: `script\P63\n2897.lua:161`, item 3047.
#[test]
fn an_exchange_without_a_give_item_leaves_the_take_item() {
    let Some((install, mut world, _avatar)) = world() else {
        eprintln!("skipped: install absent");
        return;
    };
    let mut first = sf_scriptapi::ScriptApi::new(&install, 63).expect("script host");
    first.load(&[]);
    for line in [
        r#"m = GdsMain:CreateStateMachine("_NPC_1", 63, 1, 0, 0)"#,
        r#"a = m:CreateState("a"); b = m:CreateState("b")"#,
        r#"t = a:CreateTransition("t", b)"#,
        "t:AddAction(TransferItem{TakeItem = 3047, Flag = Exchange})",
    ] {
        first.eval(line).unwrap();
    }
    let chunks = first.export_chunks().expect("export");
    let mut loaded = sf_scriptapi::ScriptApi::new(&install, 63).expect("script host");
    loaded.import_chunks(&chunks).unwrap();
    let mut bag = world
        .loot
        .inventory(sf_game::avatar::HERO_OWNER)
        .cloned()
        .unwrap_or_default();
    bag.add(3047, 1, false);
    world.loot.set_inventory(sf_game::avatar::HERO_OWNER, bag);
    let before = count(&world, 3047);
    for api in [&mut first, &mut loaded] {
        for _ in 0..4 {
            world.step(&mut GridPlanner);
            api.pump(&mut world);
        }
        assert_eq!(count(&world, 3047), before, "the take item stays");
    }
}
