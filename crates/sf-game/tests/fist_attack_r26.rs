// SPDX-License-Identifier: GPL-3.0-or-later
//! Round 26 (fistfix26): the attack order's armed preamble (`0x006F85B2` -> `0x006B3050`) on the
//! real table. A figure the game models with a fist/claw fights with the **weapon item in its
//! slot 1** (weapon kind 2 is the `battle_hit_fist` class: the Goblin Wildling 777's item 390,
//! the Forest Beetle 1002's item 947), so a player can order it. A figure whose slot 1 and slot 3
//! hold no block the refresh writes - the citizens, peasants, merchants and NPC workers of
//! `GameData` (a monument's RTS worker holds the race's hand tool and is armed) - has a **zero**
//! block and every path refuses its attack order: the player's click, the script's
//! `AttackTarget` (even with `FriendlyFire`) and the AI's `Command::Attack`.
//!
//! The block itself is the engine's: `0x006FF9F5` clears both blocks first (`0x006AE9C0`) and
//! writes block 0 from slot 1's weapon row; block 1 only from a slot-3 item of sub-category 7 or
//! 12 with a damage row. Trace T-000 holds both halves at once - 140 figures whose block 0 is
//! their item's row scaled by the level, and seven (units 1162, 1310, 1312, 1314, 1315, 1319,
//! 1681) whose slot-1 item has no weapon row and whose block is exactly `0..0 r0..0` in the
//! original as here.
//!
//! Headless; skips without install/corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::figure::Weapon;
use sf_game::units::{UnitCatalog, MELEE_SLOT, RANGED_SLOT};
use sf_game::{AvatarChoice, BattleRules, Cell, JobId, Order, OrderMode, StarterKit, World};

/// The Goblin Wildling: race 100, slot 1 holds item 390, a fist weapon (kind 2, 4..6 r1..1).
const GOBLIN_MILITIA: u16 = 777;
/// Castagir's NPC row: race 145, hostile to the goblins (relation 100 -> 145 is negative).
const UNIQUE_HUMAN: u16 = 1162;
/// The Forest Beetle: race 110, slot 1 holds item 947, claws (kind 2, 4..9 r1..1).
const BEETLE: u16 = 1002;
/// A citizen of Greyfurt: race 175, slot 1 holds 3299 (a coat) - no damage row anywhere.
const CITIZEN: u16 = 1310;
/// A peasant: race 175, slot 1 holds 3299 (a coat) - no damage row anywhere.
const PEASANT: u16 = 2318;

/// A free, walkable spot near the hero's start (the twin `hero_spells_r68` uses the same area).
const SPOT: Cell = Cell::new(301, 201);

fn greyfell() -> Option<(World, Arc<UnitCatalog>)> {
    let (grid, install, map) = (
        greyfell_grid()?,
        install_root()?,
        corpus_map("map/campaign/000_Greyfell.map")?,
    );
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.set_battle_rules(BattleRules::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    Some((world, units))
}

fn armed(block: &Weapon) -> bool {
    block.min_range != 0 && block.max_range != 0
}

fn idle(world: &World, index: u16) -> bool {
    world
        .figure(index)
        .is_some_and(|f| f.job.id == JobId::WARRIOR_NOTHING)
}

fn hostile(world: &World, a: u16, b: u16) -> bool {
    world.enemies(world.figure(a).unwrap(), world.figure(b).unwrap())
}

/// A fist fighter of the player is armed **through its own item**, so the plain player order (no
/// AttackAll byte) is accepted and it marches on job 125 - the 0.2.0 question answered with the
/// data and the trace.
#[test]
fn a_fist_fighter_takes_a_players_plain_attack_order() {
    let Some((mut world, units)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let fighter = world
        .spawn_figure(GOBLIN_MILITIA, SPOT, 1)
        .expect("the goblin wildling spawns");
    let enemy = world
        .spawn_figure(UNIQUE_HUMAN, Cell::new(SPOT.x + 4, SPOT.y), 0)
        .expect("the NPC spawns");
    let me = world.figure(fighter).unwrap().melee;
    // The band comes from item 390's row (2..3 at the unit's level), not from a bare-hands rule.
    assert!(armed(&me), "the wildling's block: {me:?}");
    assert_eq!(me.kind, 2, "the fist/claw weapon kind");
    assert_eq!(
        units.item(390).and_then(|i| i.weapon).map(|w| w.min_range),
        Some(1),
        "item 390 is a weapon row, a fist/claw"
    );
    assert!(
        hostile(&world, fighter, enemy),
        "the pair is hostile by the race relation ({} vs {})",
        world.figure(fighter).unwrap().race,
        world.figure(enemy).unwrap().race
    );
    assert!(world.issue(
        fighter,
        Order::Attack {
            target: enemy,
            all: false,
            forced: false,
        },
        OrderMode::Now,
    ));
    // The order writes the pending record; the job loop switches to it on the next pass
    // (FIG-JOB-04).
    let f = world.figure(fighter).unwrap();
    assert_eq!(f.next_job.id, JobId::MANUAL_WALK_TO_TARGET);
    assert_eq!(
        f.next_job.target.kind, 1,
        "the ordered figure is the target"
    );
    assert_eq!(f.next_job.target.index, enemy);
    assert!(f.manual.is_some(), "the order is remembered");
}

/// The refused kind: a citizen or peasant has no armed block, so the order is refused and nothing
/// changes - no job, no hate. The relation passes (175 vs 110 is hostile), so the band is the only
/// test that can fail.
#[test]
fn a_unit_without_an_armed_block_is_refused_on_every_path() {
    let Some((mut world, _units)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let civilian = world
        .spawn_figure(CITIZEN, SPOT, 1)
        .expect("the citizen spawns");
    let peasant = world
        .spawn_figure(PEASANT, Cell::new(SPOT.x, SPOT.y + 1), 1)
        .expect("the peasant spawns");
    let beetle = world
        .spawn_figure(BEETLE, Cell::new(SPOT.x + 4, SPOT.y), 0)
        .expect("the beetle spawns");
    assert!(
        armed(&world.figure(beetle).unwrap().melee),
        "the beetle's claws"
    );
    for unit in [civilian, peasant] {
        assert!(!armed(&world.figure(unit).unwrap().melee));
        assert!(!armed(&world.figure(unit).unwrap().ranged));
        assert!(
            hostile(&world, unit, beetle),
            "the pair is hostile, so only the weapon band can refuse"
        );
        // The player's click.
        assert!(!world.issue(
            unit,
            Order::Attack {
                target: beetle,
                all: false,
                forced: false,
            },
            OrderMode::Now,
        ));
        // The player's AttackAll (Alt) skips the relation test, not the armed preamble.
        assert!(!world.issue(
            unit,
            Order::Attack {
                target: beetle,
                all: true,
                forced: false,
            },
            OrderMode::Now,
        ));
        // The script's `AttackTarget`, with `FriendlyFire` set.
        assert!(!world.order_attack_checked(unit, beetle, true, false));
        assert!(idle(&world, unit), "a refused order changes nothing");
        assert!(
            world
                .figure(unit)
                .unwrap()
                .hate
                .iter()
                .all(|e| e.figure == 0),
            "a refused order writes no hate"
        );
    }
}

/// The avatar is unchanged: no worn weapon still means its own fists (BARE_HANDS 1..4), and the
/// plain order is accepted - the hero branch of the refresh, not the zeroing one.
#[test]
fn the_avatar_still_fights_with_its_bare_hands() {
    let Some((mut world, units)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), SPOT);
    hero.cell = SPOT;
    hero.destination = SPOT;
    hero.owner = 1;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    assert_eq!(
        world.figure(slot).unwrap().melee,
        sf_game::heroes::BARE_HANDS,
        "the avatar's fists"
    );
    let enemy = world
        .spawn_figure(BEETLE, Cell::new(SPOT.x + 4, SPOT.y + 1), 0)
        .expect("the beetle spawns");
    assert!(hostile(&world, slot, enemy));
    assert!(world.issue(
        slot,
        Order::Attack {
            target: enemy,
            all: false,
            forced: false,
        },
        OrderMode::Now,
    ));
    assert_eq!(
        world.figure(slot).unwrap().next_job.id,
        JobId::MANUAL_WALK_TO_TARGET
    );
}

/// A figure stripped of its weapon loses the band: the refresh clears both blocks before it writes
/// them (0x006AE9C0 at the top of 0x006FF9F5), so the order is refused afterwards.
#[test]
fn a_figure_stripped_of_its_weapon_loses_the_band() {
    let Some((mut world, units)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let fighter = world
        .spawn_figure(GOBLIN_MILITIA, SPOT, 1)
        .expect("the goblin wildling spawns");
    let enemy = world
        .spawn_figure(UNIQUE_HUMAN, Cell::new(SPOT.x + 4, SPOT.y), 0)
        .expect("the NPC spawns");
    assert!(armed(&world.figure(fighter).unwrap().melee));
    {
        let f = world.figure_mut(fighter).unwrap();
        f.equipment[MELEE_SLOT] = 0;
        units.rearm(f);
    }
    assert_eq!(world.figure(fighter).unwrap().melee, Weapon::default());
    assert!(!world.issue(
        fighter,
        Order::Attack {
            target: enemy,
            all: false,
            forced: false,
        },
        OrderMode::Now,
    ));
    assert!(idle(&world, fighter));
}

/// The census of the shipped table: a unit row has an armed block exactly when its slot 1 carries
/// an item with a damage row, or its slot 3 an item with a damage row of sub-category 7 or 12 (the
/// only two the refresh writes block 1 for), and the seven rows the original's trace shows with a
/// zero block (units 1162, 1310, 1312, 1314, 1315, 1319, 1681) are in the zero set.
#[test]
fn the_census_of_rows_without_an_armed_block_is_the_items_own() {
    let Some((_world, units)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let mut zero = Vec::new();
    let mut rows = 0u32;
    for unit in units.unit_ids().collect::<Vec<_>>() {
        let Some(def) = units.unit(unit) else {
            continue;
        };
        let Some(figure) = units.build_figure(unit, Cell::new(10, 10), 0, 0) else {
            continue;
        };
        rows += 1;
        let slot_item = |slot: usize| {
            def.equipment
                .iter()
                .find(|(at, _)| usize::from(*at) == slot)
                .and_then(|(_, item)| units.item(*item))
        };
        let damage = |item: Option<&sf_game::units::ItemDef>| {
            item.and_then(|i| i.weapon)
                .is_some_and(|w| w.min_damage != 0 || w.max_damage != 0)
        };
        let right_hand = damage(slot_item(MELEE_SLOT));
        let left = slot_item(RANGED_SLOT);
        let left_hand = damage(left) && left.is_some_and(|i| i.one_handed || i.ranged_class);
        assert_eq!(
            armed(&figure.melee),
            right_hand,
            "unit {unit}: block 0 is slot 1's damage row"
        );
        assert_eq!(
            armed(&figure.ranged),
            left_hand,
            "unit {unit}: block 1 is a one-handed/ranged slot-3 item's row"
        );
        if !armed(&figure.melee) && !armed(&figure.ranged) {
            zero.push(unit);
        }
    }
    println!(
        "{} of {rows} unit rows carry no armed block: {zero:?}",
        zero.len()
    );
    for unit in [1162u16, 1310, 1312, 1314, 1315, 1319, 1681] {
        assert!(
            zero.contains(&unit),
            "unit {unit} is one of the original's zero-block figures (trace T-000)"
        );
    }
    // The fist/claw fighters are not in it: their weapon is the slot-1 item.
    for unit in [GOBLIN_MILITIA, BEETLE] {
        assert!(!zero.contains(&unit), "unit {unit} is armed");
    }
}
