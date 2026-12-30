// SPDX-License-Identifier: GPL-3.0-or-later
//! Heroes cast spells (round 62, the owner's row "Heroes cannot cast spells"): a summoned hero
//! casts its spell bar's spells by player order and on its own in a fight, with mana and the
//! recharge. Headless. Skips without install/corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::figure::figure_flags;
use sf_game::footprint::FootprintCatalog;
use sf_game::heroes::{BoardSlot, HeroCatalog, HeroEvent, KIND_HERO};
use sf_game::rts::{RtsCatalog, RtsState};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, StarterKit, World};

/// Rune Warrior Cord (776, creature 130): its creature row's spell is War Cry 1584 (line 148,
/// job 105, friend, self) - the hero's whole spell bar.
const RUNE_CORD: u16 = 776;
const WAR_CRY: u16 = 1584;
const CLAIM_SPOT: Cell = Cell::new(193, 285);
const MONUMENT: Cell = Cell::new(194, 293);
/// A hostile melee monster of Greyfell.
const MELEE_UNIT: u16 = 121;

fn greyfell() -> Option<World> {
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
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    // The hero figure is built from the units catalog (derive_life_mana): without it the
    // summoned hero has no mana to cast from.
    world.units = Some(units.clone());
    world.rts = RtsState::from_map(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(Arc::new(FootprintCatalog::from_database(&db))),
        60,
    );
    world.heroes.catalog = Some(Arc::new(HeroCatalog::from_database(&db)));
    world.loot.catalog = Some(sf_game::LootCatalog::from_database(&db));
    let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), CLAIM_SPOT);
    hero.cell = CLAIM_SPOT;
    hero.destination = CLAIM_SPOT;
    hero.owner = 1;
    hero.job.task = sf_game::figure::KIND_AVATAR;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    Some(world)
}

/// Claim the monument, put Cord's rune on the board, summon the hero and wait until it is out.
fn summoned_hero(world: &mut World) -> u16 {
    let monument = world.rts.monument_at(MONUMENT).expect("the human monument");
    world.claim_monument(1, monument).unwrap();
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    inv.put(RUNE_CORD, 1, 0x10, |_| 0x10);
    world.loot.set_inventory(1, inv);
    world.place_rune(1, RUNE_CORD, BoardSlot::Hero(0)).unwrap();
    world.tick = 6514;
    let hero = world.summon_hero(1, monument, 0).expect("summon");
    for _ in 0..200 {
        world.step(&mut GridPlanner);
        if world
            .heroes
            .take_events()
            .iter()
            .any(|e| matches!(e, HeroEvent::Appeared { figure, .. } if *figure == hero))
        {
            break;
        }
    }
    assert_eq!(world.figure(hero).unwrap().job.task, KIND_HERO);
    assert_eq!(world.spellbook(hero), &[WAR_CRY], "the creature's spell");
    hero
}

#[test]
fn a_hero_casts_its_spell_by_player_order() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    world.handlers.spell_table.notes_on = true;
    let hero = summoned_hero(&mut world);
    let mana_before = world.figure(hero).unwrap().stats.mana.current();
    {
        let f = world.figure(hero).unwrap();
        let row = world.handlers.spells.row(WAR_CRY).unwrap();
        let cost = world.handlers.spells.mana_cost(f, row);
        println!(
            "hero mana {} max {}, cost {}",
            f.stats.mana.current(),
            f.stats.mana.max(),
            cost
        );
    }
    world
        .try_order_cast(hero, WAR_CRY, hero)
        .expect("the hero may cast its own spell");
    // The hero's cast time is the creature's 10000 ms (1000 ticks): the mana is paid on the
    // job-7 tick at the end of the chain.
    let mut after = mana_before;
    for _ in 0..1200 {
        world.step(&mut GridPlanner);
        after = world.figure(hero).unwrap().stats.mana.current();
        if after < mana_before {
            break;
        }
    }
    assert!(after < mana_before, "the cast paid mana");
    assert!(
        world.own_recharge_left(hero, WAR_CRY) > 0,
        "the spell recharges"
    );
    // The recharge refuses the next order while it runs. The 25 the art cost leave the hero
    // (mana 30) too poor to order again, so the test tops the mana up first - the answer then
    // says Recharging, not NotEnoughMana.
    world.figure_mut(hero).unwrap().stats.mana.used = 0;
    assert_eq!(
        world.try_order_cast(hero, WAR_CRY, hero),
        Err(sf_game::spells::CastError::Recharging),
        "the hero's spell is on cooldown"
    );
}

/// One fight beside the summoned hero, with `friends` more of the player's soldiers around it.
/// Returns the first spell the hero chose on its own.
fn own_cast_in_a_fight(friends: usize) -> Option<Option<(u16, u64)>> {
    let mut world = greyfell()?;
    world.handlers.spell_table.notes_on = true;
    let hero = summoned_hero(&mut world);
    // The map's own creatures would kill the soldiers first: only the fight's two sides stay.
    let others: Vec<u16> = world
        .figures()
        .filter(|(_, f)| f.owner == 0 && !f.is_free())
        .map(|(s, _)| s)
        .collect();
    for s in others {
        world.figure_mut(s).unwrap().flags |= figure_flags::DEAD;
    }
    // The hero first walks to its post: the soldiers belong beside it there. The battle check knows
    // only the friends its last look perceived (0x007635D3), and the land between the monument
    // and the post hides them.
    for _ in 0..200 {
        world.step(&mut GridPlanner);
    }
    let centre = world.figure(hero).unwrap().cell;
    // The soldiers are the hero's own record as plain units (kind 11): same side, a warrior
    // kind, no spells.
    for _ in 0..friends {
        let at = world.spawn_cell(centre, &[]).unwrap();
        let mut soldier = world.figure(hero).unwrap().clone();
        soldier.cell = at;
        soldier.destination = at;
        soldier.job.task = sf_game::figure::KIND_UNIT;
        soldier.board_place = 0;
        soldier.stats.life.base = 5000;
        let slot = world.free_slot().unwrap();
        world.insert(slot, soldier);
        world.start_idle(slot);
    }
    // An enemy next to the hero starts a fight; the hero's own auto-cast may answer it. It is
    // tough enough to outlast the soldiers' first blows.
    let at = world.spawn_cell(centre, &[]).unwrap();
    let enemy = world.spawn_figure(MELEE_UNIT, at, 0).unwrap();
    world.figure_mut(enemy).unwrap().stats.life.base = 5000;
    let mut cast = None;
    for _ in 0..400 {
        world.step(&mut GridPlanner);
        for n in &world.handlers.spell_table.notes {
            if n.what == "ai cast at" && n.figure == hero && cast.is_none() {
                cast = Some((n.spell, n.tick));
            }
        }
        if world
            .figure(hero)
            .is_none_or(|f| f.has_flag(figure_flags::DEAD))
            || world
                .figure(enemy)
                .is_none_or(|f| f.has_flag(figure_flags::DEAD))
        {
            break;
        }
    }
    Some(cast)
}

/// War Cry (line 0x94) is a group ability: the engine's friend filter (0x007616AE) chooses it
/// only with four friends listed - the caster and three warriors that do not carry it
/// (SPELL-01-49). A hero alone in a fight does not cast it on its own; with three of
/// the player's soldiers beside it, it does. (Until round 26 the unmodelled arm's default weight
/// let the lone hero cast it, and this test asserted that.)
#[test]
fn a_hero_casts_its_war_cry_on_its_own_only_with_three_warriors_beside_it() {
    let (Some(alone), Some(led)) = (own_cast_in_a_fight(0), own_cast_in_a_fight(3)) else {
        println!("skip: install or corpus absent");
        return;
    };
    assert_eq!(alone, None, "a lone hero keeps its War Cry");
    let (spell, tick) = led.expect("the hero casts on its own among its soldiers");
    assert_eq!(spell, WAR_CRY, "the hero casts its own spell");
    println!("auto cast at tick {tick}");
}
