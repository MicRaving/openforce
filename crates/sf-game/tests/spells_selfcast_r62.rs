// SPDX-License-Identifier: GPL-3.0-or-later
//! Self-cast spells (round 62, the owner's row "Self-cast spells", SPELL-01-29): the auras and
//! the combat arts are the engine's self families (`IsAuraSpell` 0x0072AE20,
//! `IsCombatAbility` 0x0072AFB0); a click casts them on their caster with no target pick, an
//! aura stays on as its data says and a second aura replaces the first instead of doubling.
//! Headless on Greyfell; skips without install/corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::spells::{is_self_cast, SpellCatalog};
use sf_game::stats::AttributeId;
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, Cell, GridPlanner, StarterKit, World};

const AVATAR: u16 = 1;
/// Aura of Fast Fighting (kit 0403, line 110, job 73) and Aura of Slow Fighting (0703, line 94).
const AURA_FAST: u16 = 1076;
const AURA_SLOW: u16 = 932;
/// War Cry (creature 130's art, line 148, job 105).
const WAR_CRY: u16 = 1584;

fn world() -> Option<World> {
    let (grid, install, map) = (
        greyfell_grid()?,
        install_root()?,
        corpus_map("map/campaign/000_Greyfell.map")?,
    );
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.handlers.spells = SpellCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    let at = Cell::new(193, 285);
    let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), at);
    hero.cell = at;
    hero.destination = at;
    hero.owner = 1;
    hero.job.task = sf_game::figure::KIND_AVATAR;
    hero.stats.get_mut(AttributeId::Mana).base = 1000;
    world.insert(AVATAR, hero);
    world.start_idle(AVATAR);
    Some(world)
}

#[test]
fn the_self_cast_lines_are_the_auras_and_the_arts() {
    // The aura set (0x0072AE20) and the combat arts (0x0072AFB0) cast on self...
    for line in [94u16, 110, 88, 148, 152, 157, 220, 221, 222] {
        assert!(is_self_cast(line), "line {line} is a self family");
    }
    // ...the bolts, the heals and the single-target blessings do not.
    for line in [1u16, 2, 18, 47, 48, 50, 68] {
        assert!(!is_self_cast(line), "line {line} takes a target");
    }
}

#[test]
fn an_aura_cast_on_self_stays_on_and_a_second_replaces_it() {
    let Some(mut world) = world() else {
        println!("skip: install or corpus absent");
        return;
    };
    world
        .try_order_cast(AVATAR, AURA_FAST, AVATAR)
        .expect("the aura is cast on self");
    let mut planner = GridPlanner;
    for _ in 0..80 {
        world.step(&mut planner);
    }
    assert!(
        world.has_spell_line(AVATAR, 110),
        "the aura stays on its caster (endless until replaced or dispelled)"
    );
    // A second aura of another line replaces the first: one aura per caster.
    world
        .try_order_cast(AVATAR, AURA_SLOW, AVATAR)
        .expect("the second aura is cast");
    for _ in 0..80 {
        world.step(&mut planner);
    }
    assert!(!world.has_spell_line(AVATAR, 110), "the first aura ended");
    assert!(world.has_spell_line(AVATAR, 94), "the second aura runs");
}

#[test]
fn a_war_cry_casts_on_self_without_a_target() {
    let Some(mut world) = world() else {
        println!("skip: install or corpus absent");
        return;
    };
    let mana_before = world.figure(AVATAR).unwrap().stats.mana.current();
    world
        .try_order_cast(AVATAR, WAR_CRY, AVATAR)
        .expect("the art is cast on self");
    let mut planner = GridPlanner;
    for _ in 0..60 {
        world.step(&mut planner);
    }
    let mana_after = world.figure(AVATAR).unwrap().stats.mana.current();
    assert!(mana_after < mana_before, "the cast paid mana");
    assert!(
        world.own_recharge_left(AVATAR, WAR_CRY) > 0,
        "the art recharges"
    );
    assert_eq!(
        world.try_order_cast(AVATAR, WAR_CRY, AVATAR),
        Err(sf_game::spells::CastError::Recharging),
        "the recharge refuses the next cast"
    );
}
