// SPDX-License-Identifier: GPL-3.0-or-later
//! A stamina or wisdom change re-derives the life/mana bars (SPELL-01-32, round 73).
//!
//! The engine's six such modifier handlers and its per-type undo run one sequence: read the bar's
//! old maximum (`0x006B2970`/`0x006B2A20`), add the buff byte (`0x006B5C20` stamina / `0x006B5C90`
//! wisdom), derive the bases again (`0x006FFF48`) and rescale `used` so the fraction left is kept
//! (`0x006B5CD0` life / `0x006B5D50` mana, FIG-STAT-03). The equip command `0x006FD5CB` is the
//! other player-visible route and does the same, so a +Stamina item is no heal.
//!
//! Corpus test: the level rows come from the install's chunk 2048, so it skips without it.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::sync::Arc;

use sf_game::battle::{BattleRules, RaceBattle};
use sf_game::figure::KIND_AVATAR;
use sf_game::handlers::{ResistContext, RollSource, SwingContext, SwingRoll};
use sf_game::spells::{relation, school, LineRow, SpellRow};
use sf_game::stats::AttributeId;
use sf_game::units::UnitCatalog;
use sf_game::{Cell, Figure, GameRng, JobTable, MapGrid, World};

/// Suffocation (line 99, job 74, `CastType1` 1 enemy, `Params` = stamina % -20, `Params[1]` ms).
const SUFFOCATION: u16 = 9901;
/// Endurance (line 117, job 78, `CastType1` 2 friend, the power of `Params[0]` on stamina).
const ENDURANCE: u16 = 11701;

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

fn unit_catalog() -> Option<Arc<UnitCatalog>> {
    Some(Arc::new(UnitCatalog::from_database(&database()?)))
}

fn row(id: u16, line: u16, rel: u8, params: &[u32]) -> SpellRow {
    let mut p = [0u32; 10];
    p[..params.len()].copy_from_slice(params);
    SpellRow {
        id,
        line,
        mana: 5,
        cast_ms: 1000,
        recast_ms: 2000,
        min_range: 0,
        max_range: 15,
        relation: rel,
        target_kind: 1,
        params: p,
        ..SpellRow::default()
    }
}

/// A hero (1, race 1, avatar kind) and a beast (2, race 2) side by side, both at 60 of 100 life
/// and 50 of 100 mana, with the two modifier rows the test casts. The level rows come from the
/// install, so level 1 derives a Life base of 100 from stamina 100 (FIG-STAT-04).
fn world(units: Arc<UnitCatalog>) -> World {
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.units = Some(units);
    world.handlers.rolls = Box::new(NeverResists);
    let race = |faction| RaceBattle {
        faction,
        vis_day: 10,
        vis_night: 10,
        ..RaceBattle::default()
    };
    world.set_battle_rules(BattleRules::from_rows(
        &[(1, race(1)), (2, race(2))],
        &[((1, 2), -100), ((2, 1), -100), ((1, 1), 100), ((2, 2), 100)],
    ));
    let mut hero = Figure {
        owner: 1,
        race: 1,
        cell: Cell::new(32, 32),
        level: 1,
        ..Figure::default()
    };
    hero.job.task = KIND_AVATAR;
    for (id, base) in [
        (AttributeId::Life, 100u16),
        (AttributeId::Mana, 100),
        (AttributeId::Stamina, 100),
        (AttributeId::Wisdom, 100),
        (AttributeId::Charisma, 40),
    ] {
        hero.stats.get_mut(id).base = base;
    }
    hero.stats.life.used = 40;
    hero.stats.mana.used = 50;
    world.insert(1, hero);
    world.start_idle(1);
    let mut beast = Figure {
        owner: 2,
        race: 2,
        cell: Cell::new(36, 32),
        level: 1,
        ..Figure::default()
    };
    for (id, base) in [
        (AttributeId::Life, 100u16),
        (AttributeId::Mana, 100),
        (AttributeId::Stamina, 100),
        (AttributeId::Wisdom, 100),
    ] {
        beast.stats.get_mut(id).base = base;
    }
    beast.stats.life.used = 40;
    beast.stats.mana.used = 50;
    world.insert(2, beast);
    world.start_idle(2);
    world
        .handlers
        .spells
        .insert_row(row(SUFFOCATION, 99, relation::ENEMY, &[20, 2000]));
    world.handlers.spells.insert_line(LineRow {
        id: 99,
        school: school::BLACK,
        ..LineRow::default()
    });
    world
        .handlers
        .spells
        .insert_row(row(ENDURANCE, 117, relation::FRIEND, &[20, 2000]));
    world.handlers.spells.insert_line(LineRow {
        id: 117,
        school: school::FIRE,
        ..LineRow::default()
    });
    world
}

fn run(world: &mut World, ticks: u32) {
    let mut planner = sf_game::GridPlanner;
    for _ in 0..ticks {
        world.step(&mut planner);
    }
}

fn stamina(world: &World, figure: u16) -> u16 {
    world.figure(figure).unwrap().stats.stamina.max()
}

fn life(world: &World, figure: u16) -> (i32, u16, i32) {
    let s = &world.figure(figure).unwrap().stats.life;
    (s.current(), s.max(), s.percent_left())
}

#[test]
fn suffocation_lowers_the_bar_to_the_same_percentage_and_its_undo_restores_it() {
    let Some(units) = unit_catalog() else {
        println!("skip: no install");
        return;
    };
    let mut world = world(units);
    assert_eq!(life(&world, 2), (60, 100, 60), "60 of 100 before the curse");
    world
        .try_order_cast(1, SUFFOCATION, 2)
        .expect("the curse is ordered");
    // The cast chain (job 103 -> 43 -> 7, SPELL-01-05) lands on tick 11; the curse lasts 2000 ms =
    // 20 ticks.
    run(&mut world, 15);
    assert_eq!(stamina(&world, 2), 80, "stamina -20%");
    assert_eq!(
        life(&world, 2),
        (48, 80, 60),
        "the life maximum fell to 80 and the 60 % left is kept (base: 60 of 100, the maximum \
         unchanged, because the stamina byte never reached the bar)"
    );
    // Mana is not the bar a stamina change rescales.
    let mana = &world.figure(2).unwrap().stats.mana;
    assert_eq!((mana.max(), mana.used), (100, 50), "mana untouched");
    // The curse runs out and the undo takes the same route.
    run(&mut world, 40);
    assert_eq!(stamina(&world, 2), 100, "the stamina buff is gone");
    assert_eq!(
        life(&world, 2),
        (60, 100, 60),
        "the undo restores the maximum and keeps the fraction"
    );
}

#[test]
fn endurance_raises_the_bar_by_the_power_and_not_by_the_whole_maximum() {
    let Some(units) = unit_catalog() else {
        println!("skip: no install");
        return;
    };
    let mut world = world(units);
    // Charisma 40: the power of Params[0] 20 is (40 + 15) * 20 * 2 / 100 = 22 stamina %.
    world
        .try_order_cast(1, ENDURANCE, 1)
        .expect("the blessing is ordered");
    run(&mut world, 15);
    assert_eq!(stamina(&world, 1), 122, "stamina +22 %");
    let (current, max, _) = life(&world, 1);
    assert_eq!(max, 122, "the life maximum rose with stamina");
    // 40 used of 100; the rescale keeps the fraction: (40 * 122 + 50) / 100 = 49 used, so 73 of
    // 122 is left. Natural regeneration may return the point the rounding cost (74), and it can
    // never be the whole +22 the bar would gain without the rescale (82).
    assert!(
        (73..=74).contains(&current),
        "the bar kept its fraction: {current} of {max} (a heal would be 82)"
    );
    run(&mut world, 40);
    assert_eq!(stamina(&world, 1), 100, "the blessing ran out");
    let (current, max, _) = life(&world, 1);
    assert_eq!(max, 100, "the bar came back");
    assert!(
        (60..=61).contains(&current),
        "the fraction survives the round trip: {current} of {max}"
    );
}

/// A +Stamina item (chunk 2003/2004) raises the life maximum and the `used` word with it: the
/// equip command is a caller of the derive and of the rescale (`0x006FD5CB`), so the item is no
/// heal.
#[test]
fn a_stamina_item_keeps_the_fraction_instead_of_healing() {
    let Some(units) = unit_catalog() else {
        println!("skip: no install");
        return;
    };
    let Some(db) = database() else {
        println!("skip: no install");
        return;
    };
    // The first item whose row carries a stamina word (chunk 2004 through `ItemDef.stats`).
    let Some(item) = db.table(2003).and_then(|t| {
        t.iter().find_map(|r| {
            let id = r.u16("ItemID")?;
            let mut probe = Figure::default();
            units.equip(&mut probe, 0, id);
            (probe.stats.stamina.equip > 0).then_some((id, probe.stats.stamina.equip))
        })
    }) else {
        println!("skip: no +stamina item in the install");
        return;
    };
    let mut figure = Figure {
        level: 1,
        ..Figure::default()
    };
    figure.stats.stamina.base = 100;
    figure.stats.life.base = 100;
    figure.stats.life.used = 40;
    units.equip(&mut figure, 0, item.0);
    let new_max = 100 + item.1 as u16;
    assert_eq!(
        figure.stats.stamina.max(),
        new_max,
        "item {} stamina",
        item.0
    );
    assert_eq!(
        figure.stats.life.max(),
        new_max,
        "the life base follows stamina at level 1"
    );
    assert_eq!(
        figure.stats.life.used,
        u16::try_from((40 * u32::from(new_max) + 50) / 100).unwrap(),
        "the used word was rescaled, not left at 40 (a heal of the whole difference)"
    );
    // 40 used of 100, then the maximum rises: the fraction left is kept (the engine's rounding can
    // cost a point of the percentage, so both edges are pinned rather than the integer percent).
    assert!(figure.stats.life.percent_left() >= 59, "about 60 % left");
    // Taking it off reverses both (0x006FD5CB covers both directions).
    units.unequip(&mut figure, 0);
    assert_eq!(
        (figure.stats.life.current(), figure.stats.life.max()),
        (60, 100)
    );
}
