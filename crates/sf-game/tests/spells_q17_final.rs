// SPDX-License-Identifier: GPL-3.0-or-later
//! Q17 and the hero's recast (pt-sotp2 finding Q17, SPELL-01-37).
//!
//! Q17: "one cast raised a hostile skeleton's life 367 -> 525". The imported Phoenix hero
//! (save\CHAR\MicRaving~AUTOSAVE.sav, level 43) memorises items 3212/3207/5219/5445/5533/3208/
//! 6131/6275/7011/6625, i.e. spells 1589 Boons, 1584 War Cry, **2372 Aura of Suffocation**,
//! 2021 Suicide Death, 2505 Pain Area, 1585 Benefactions, 2748 Pestilence, 2927 Summon Spectre,
//! 3143 Life Tap chain, 3128 Cannibalize. The only one of the ten that moves a hostile's life
//! bar up is the aura: its sub-spell Suffocation (2364, line 99) curses stamina by `Params[0]`
//! per cent (engine 0x00749330), so the target's maximum life falls, and the curse's undo
//! (0x0072B310 with the re-derive 0x006FFF48 and the rescale 0x006B5CD0, SPELL-01-32) puts the
//! maximum back. A level-19 skeleton (health factor 720) with stamina 73 reads 525 of 525; the
//! -29 % curse takes stamina to 51 and the bar to 367 - the two numbers of the finding. No heal
//! is involved (the hero's two heals are self-cast combat arts).
//!
//! The second half of Q17 is the stuck notice: the hero's cast wrote a 20-tick **global**
//! cooldown, which the engine's job 7 does not (0x006E7170 writes the recast stamps only when
//! the job record's task byte is neither 9 nor 10, i.e. not a player order). The cast chain
//! ends 26 ticks after the order and the invented stamp runs to 30, so the next order - a spell
//! that is not on cooldown - was refused with "The spell is not ready yet".

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::sync::Arc;

use sf_game::battle::{BattleRules, RaceBattle};
use sf_game::figure::{KIND_AVATAR, KIND_UNIT};
use sf_game::handlers::{ResistContext, RollSource, SwingContext, SwingRoll};
use sf_game::spells::{CastError, SpellRow};
use sf_game::stats::AttributeId;
use sf_game::units::UnitCatalog;
use sf_game::{Cell, Figure, GameRng, JobTable, MapGrid, World};

/// Aura of Suffocation (line 89, job 73), the hero's memory slot 2.
const AURA_OF_SUFFOCATION: u16 = 2372;
/// Pain (line 18, job 14), the stand-in enemy bolt of the cooldown test.
const PAIN: u16 = 14;
/// Fire Burst (line 1, job 1), a second spell that is ready while Pain recharges.
const FIRE_BURST: u16 = 1;

struct NeverResists;

impl RollSource for NeverResists {
    fn swing(&mut self, _: &mut GameRng, _: &SwingContext) -> SwingRoll {
        SwingRoll { raw: 0, hit: false }
    }
    fn resisted(&mut self, _: &mut GameRng, _: &ResistContext) -> bool {
        false
    }
}

fn database() -> Option<sf_data::Database> {
    let root = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    sf_data::Database::load(&root.join("data").join("GameData.cff")).ok()
}

fn hostiles() -> BattleRules {
    let race = |faction| RaceBattle {
        faction,
        vis_day: 10,
        vis_night: 10,
        ..RaceBattle::default()
    };
    BattleRules::from_rows(
        &[(1, race(1)), (2, race(2))],
        &[((1, 2), -100), ((2, 1), -100), ((1, 1), 100), ((2, 2), 100)],
    )
}

fn hero(world: &mut World, task: u8) {
    let mut hero = Figure {
        owner: 1,
        race: 1,
        cell: Cell::new(32, 32),
        level: 43,
        ..Figure::default()
    };
    hero.job.task = task;
    hero.stats.get_mut(AttributeId::Mana).base = 473;
    hero.stats.get_mut(AttributeId::Charisma).base = 25;
    hero.stats.get_mut(AttributeId::Stamina).base = 100;
    hero.stats.get_mut(AttributeId::Wisdom).base = 100;
    world.insert(1, hero);
    world.start_idle(1);
}

/// The finding's unit: a level-19 skeleton at 525 of 525 life (health factor 720, stamina 73).
fn skeleton(world: &mut World, owner: u16) {
    let mut beast = Figure {
        owner,
        race: 2,
        cell: Cell::new(36, 32),
        level: 19,
        ..Figure::default()
    };
    beast.job.task = KIND_UNIT;
    beast.stats.get_mut(AttributeId::Stamina).base = 73;
    beast.stats.get_mut(AttributeId::Life).base = 525;
    beast.stats.get_mut(AttributeId::Wisdom).base = 100;
    world.insert(2, beast);
    world.start_idle(2);
}

fn run(world: &mut World, ticks: u32) {
    let mut planner = sf_game::GridPlanner;
    for _ in 0..ticks {
        world.step(&mut planner);
    }
}

fn life(world: &World) -> (i32, u16) {
    let s = &world.figure(2).unwrap().stats.life;
    (s.current(), s.max())
}

#[test]
fn the_heroes_aura_of_suffocation_moves_a_hostiles_life_bar_and_gives_it_back() {
    let Some(db) = database() else {
        println!("skip: no install");
        return;
    };
    let units = Arc::new(UnitCatalog::from_database(&db));
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.units = Some(units);
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    world.handlers.rolls = Box::new(NeverResists);
    world.set_battle_rules(hostiles());
    hero(&mut world, KIND_AVATAR);
    skeleton(&mut world, 2);
    assert_eq!(life(&world), (525, 525), "the skeleton starts whole");
    // The aura is a self-cast (SPELL-01-29): its pick loop then reaches the hostile.
    world
        .try_order_cast(1, AURA_OF_SUFFOCATION, 1)
        .expect("the aura is ordered");
    // Cast chain, flight and the first Suffocation (SPELL-01-05): the bar falls to 367.
    run(&mut world, 60);
    assert_eq!(
        life(&world),
        (367, 367),
        "the -29 % stamina curse lowered the maximum life 525 -> 367 (the finding's number); \
         no heal moved it"
    );
    // The curse runs 30000 ms; its undo re-derives the bar (SPELL-01-32). The aura keeps
    // pulsing every second and picks the skeleton again as soon as it no longer carries
    // Suffocation (the engine's own "none carrying the sub-spell's line" filter), so the bar
    // sawtooths: 367 -> 525 on the undo, 525 -> 367 on the next pulse. Reading the bar once
    // catches either phase - the finding caught the 367 -> 525 step.
    let mut planner = sf_game::GridPlanner;
    let (mut highest, mut lowest) = (0, u16::MAX);
    for _ in 0..400 {
        world.step(&mut planner);
        let (current, max) = life(&world);
        assert_eq!(current, i32::from(max), "the skeleton is never wounded");
        highest = highest.max(max);
        lowest = lowest.min(max);
    }
    assert_eq!(
        highest, 525,
        "the curse's undo put the maximum back: the 'raise 367 -> 525' of the finding"
    );
    assert_eq!(lowest, 367, "the next pulse curses it again");
}

/// The hero is idle again `n` ticks after its order (the chain is 26 ticks plus the idle job's
/// own dwell); the frame the second spell is ordered in.
fn ticks_to_idle(world: &mut World) -> u32 {
    let mut planner = sf_game::GridPlanner;
    let mut waited = 0;
    loop {
        world.step(&mut planner);
        waited += 1;
        let idle = world
            .figure(1)
            .is_some_and(|f| f.job.id == sf_game::JobId::WARRIOR_NOTHING);
        if idle || waited > 60 {
            return waited;
        }
    }
}

fn cooldown_world(task: u8) -> World {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.handlers.spells.insert_row(SpellRow::pain());
    world.handlers.spells.insert_row(SpellRow {
        id: FIRE_BURST,
        line: 1,
        mana: 15,
        cast_ms: 1000,
        recast_ms: 2000,
        min_range: 1,
        max_range: 15,
        relation: sf_game::spells::relation::ENEMY,
        target_kind: 1,
        params: [4, 1, 5, 2000, 0, 0, 0, 0, 0, 0],
        ..SpellRow::default()
    });
    world.handlers.spells.insert_line(sf_game::spells::LineRow {
        id: 1,
        school: sf_game::spells::school::FIRE,
        ..sf_game::spells::LineRow::default()
    });
    world.handlers.rolls = Box::new(NeverResists);
    world.set_battle_rules(hostiles());
    hero(&mut world, task);
    skeleton(&mut world, 2);
    world
}

#[test]
fn a_heroes_cast_leaves_its_other_spells_castable() {
    // 0x006E7170 skips the recast writer for a player order (task byte 9/10), and the cast order
    // 0x006FB310 tests only can_cast: two different spells back to back are both allowed.
    let mut world = cooldown_world(KIND_AVATAR);
    world
        .try_order_cast(1, PAIN, 2)
        .expect("the first cast is ordered");
    let waited = ticks_to_idle(&mut world);
    assert!(
        world.own_recharge_left(1, PAIN) > 0,
        "the cast's own RecastTime still runs (waited {waited} of the 26-tick chain)"
    );
    assert_eq!(
        world.recharge_left(1, FIRE_BURST),
        0,
        "no global cooldown reaches another spell"
    );
    assert_eq!(
        world.try_order_cast(1, FIRE_BURST, 2),
        Ok(()),
        "the next spell is ready: no global cooldown was stamped for a player order (base: \
         Err(Recharging) - 'The spell is not ready yet' for a spell that is not on cooldown)"
    );
}

#[test]
fn a_monsters_cast_still_sets_the_two_second_global_cooldown() {
    // The engine's own writer: a non-player order stamps self = now + RecastTime and
    // other = now + 20 ticks on the caster's action list (0x006B6DF0).
    let mut world = cooldown_world(KIND_UNIT);
    world
        .try_order_cast(1, PAIN, 2)
        .expect("the first cast is ordered");
    ticks_to_idle(&mut world);
    assert_eq!(
        world.try_order_cast(1, FIRE_BURST, 2),
        Err(CastError::Recharging),
        "a monster's other spells wait for the 20-tick global cooldown"
    );
}
