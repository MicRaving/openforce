// SPDX-License-Identifier: GPL-3.0-or-later
//! Enemy NPCs on Greyfell fight the hero (NPCSPELL-r43; SPELL-01 "The AI's spells", AI-01-20,
//! COMBAT-01-04). Headless. Skips without the install or the corpus.
//!
//! - Unit 117 is a hostile caster whose only spell is an offensive one (Freeze, spell 284, line 9):
//!   it orders the spell at the hero before its first blow, pays its mana, and its melee job
//!   carries the blow (10000, sub 1) rather than the spell it followed.
//! - The same caster and a plain melee monster (unit 121) keep fighting after the first exchange
//!   when the hero survives it.
//! - An avatar with no worn weapon fights with its hands (`heroes::BARE_HANDS`).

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
use sf_game::handlers::MELEE_ACTION;
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, JobId, StarterKit, World};

/// Unit 117: a hostile caster whose only spell is an offensive one (Freeze, spell 284).
const CASTER_UNIT: u16 = 117;
/// Unit 121: a hostile melee monster with no spells.
const MELEE_UNIT: u16 = 121;
const FREEZE: u16 = 284;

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
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    Some((world, units))
}

fn add_hero(world: &mut World, units: &UnitCatalog, at: Cell) -> u16 {
    let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), at);
    hero.cell = at;
    hero.destination = at;
    hero.owner = 1;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    slot
}

/// A hero next to a spawned enemy of `unit`, which must be hostile to the hero.
fn duel(world: &mut World, units: &UnitCatalog, unit: u16) -> (u16, u16) {
    let hero = add_hero(world, units, Cell::new(62, 173));
    let hero_cell = world.figure(hero).unwrap().cell;
    let at = world
        .spawn_cell(hero_cell, &[])
        .expect("a cell by the hero");
    let npc = world.spawn_figure(unit, at, 0).expect("the enemy spawns");
    let rules = world.battle.as_ref().unwrap();
    assert!(
        rules.hostile(
            world.figure(npc).unwrap(),
            world.figure(hero).unwrap(),
            |m| world.master_race(m),
            |o| world.clan_of(o)
        ),
        "unit {unit} is an enemy of the hero"
    );
    (hero, npc)
}

#[test]
fn the_enemy_caster_casts_freeze_then_blows_on_greyfell() {
    let Some((mut world, units)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    world.handlers.spell_table.notes_on = true;
    assert!(
        world
            .handlers
            .spells
            .unit_spells(CASTER_UNIT)
            .contains(&FREEZE),
        "unit {CASTER_UNIT} carries Freeze in the install"
    );
    let (hero, npc) = duel(&mut world, &units, CASTER_UNIT);
    world.order_attack(hero, npc);
    let mut planner = GridPlanner;
    let mut cast_at = None;
    let mut first_blow = None;
    let mut mana_before_cast = None;
    let mut mana_low_after_cast: Option<i32> = None;
    let mut seen_notes = 0usize;
    for _ in 0..200 {
        let mana_now = world.figure(npc).unwrap().stats.mana.current();
        world.step(&mut planner);
        let n = world.figure(npc).unwrap();
        let job = &n.job;
        if job.id == JobId::HIT_TARGET && first_blow.is_none() {
            first_blow = Some(world.tick);
            // The record of the blow: the melee action, not the spell the caster fought with.
            assert_eq!(job.action_type, MELEE_ACTION, "the blow's record");
            assert_eq!(job.action_sub, 1, "the blow's record");
        }
        let notes = &world.handlers.spell_table.notes;
        for note in &notes[seen_notes..] {
            println!(
                "t{:4} NOTE {} fig {} spell {} line {} value {} src {}",
                note.tick, note.what, note.figure, note.spell, note.line, note.value, note.source
            );
            if note.what == "ai cast at" && note.spell == FREEZE && cast_at.is_none() {
                cast_at = Some(note.tick);
                // The hero is the cast's target (the value is the target's figure index).
                assert_eq!(note.value, i64::from(hero));
                mana_before_cast = Some(mana_now);
            }
        }
        seen_notes = notes.len();
        if cast_at.is_some() {
            let m = n.stats.mana.current();
            mana_low_after_cast = Some(mana_low_after_cast.map_or(m, |low| low.min(m)));
        }
    }
    let cast_at = cast_at.expect("the caster orders Freeze at the hero");
    let first_blow = first_blow.expect("the caster strikes the hero in melee");
    assert!(
        cast_at < first_blow,
        "the spell is ordered before the first blow (cast {cast_at}, blow {first_blow})"
    );
    let before = mana_before_cast.unwrap();
    let after = mana_low_after_cast.unwrap();
    assert!(after < before, "the cast spent mana ({before} -> {after})");
    assert!(
        !world.figure(npc).unwrap().has_flag(figure_flags::DEAD),
        "the caster is still on the field"
    );
}

/// The fight goes on after the first exchange (NPCSPELL-r43): with a hero that survives, the
/// caster keeps blowing after its first cast and casts again once the hero's Freeze has run out,
/// and a plain melee monster keeps blowing. The hate entry the hero's blows leave on the enemy
/// stays while the hero lives.
#[test]
fn enemies_keep_fighting_after_the_first_exchange() {
    for (unit, expects_recast) in [(CASTER_UNIT, true), (MELEE_UNIT, false)] {
        let Some((mut world, units)) = greyfell() else {
            println!("skip: install or corpus absent");
            return;
        };
        world.handlers.spell_table.notes_on = true;
        let (hero, npc) = duel(&mut world, &units, unit);
        // A hero that outlives the exchange (probe-level setup; the fight is what is measured).
        world.figure_mut(hero).unwrap().stats.life.base = 3000;
        world.order_attack(hero, npc);
        let mut planner = GridPlanner;
        let mut blows_after_100 = 0usize;
        let mut casts_after_100 = 0usize;
        let mut seen_notes = 0usize;
        for _ in 0..400 {
            world.step(&mut planner);
            if world.tick > 100 && world.figure(npc).unwrap().job.id == JobId::HIT_TARGET {
                blows_after_100 += 1;
            }
            let notes = &world.handlers.spell_table.notes;
            for note in &notes[seen_notes..] {
                if note.what == "ai cast at" && note.figure == npc && note.tick > 100 {
                    casts_after_100 += 1;
                }
            }
            seen_notes = notes.len();
        }
        assert!(
            blows_after_100 > 0,
            "unit {unit} blows the hero after the first exchange"
        );
        assert!(
            world
                .figure(npc)
                .unwrap()
                .hate
                .iter()
                .any(|e| e.figure == hero)
                || world.figure(hero).unwrap().has_flag(figure_flags::DEAD),
            "the hero stays in the enemy's hate table while it lives"
        );
        if expects_recast {
            assert!(
                casts_after_100 > 0,
                "the caster casts again after the first exchange"
            );
        }
    }
}

/// An avatar with no worn weapon fights with its hands: the melee block is the bare-hands block
/// (`heroes::BARE_HANDS`, 1..=4), not an empty one that rolls 0 (NPCSPELL-r43).
#[test]
fn a_bare_avatar_fights_with_its_hands() {
    let Some((_world, units)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let avatar = units.build_avatar(
        &AvatarChoice::default(),
        &StarterKit::default(),
        Cell::new(1, 1),
    );
    assert_eq!(avatar.melee, sf_game::heroes::BARE_HANDS);
    assert!(avatar.melee.min_damage >= 1 && avatar.melee.max_damage >= 1);
}

/// A shield in the right hand (slot 1) is not a weapon. The engine's block refresh (0x006FF9F5)
/// gives a figure of kind 9 (hero) or 10 (avatar) the bare-hands block when slot 1 holds no
/// damage row, and **zeroes** every other figure's block (the block-0 store is unconditional for a
/// non-zero item id; the r63d melee digest, refuted reading). Without the fist branch a shield in
/// slot 1 left the avatar's every blow 0 - "damage feels like the easy difficulty".
#[test]
fn a_shield_in_the_right_hand_leaves_the_hero_its_fists() {
    let Some((mut world, units)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    /// Lemurian Shield: item sub-category 9, no damage row.
    const SHIELD: u16 = 701;
    assert_eq!(
        units.item(SHIELD).and_then(|i| i.weapon),
        None,
        "the shield has no weapon row"
    );
    let hero = add_hero(&mut world, &units, Cell::new(62, 173));
    // The avatar's kind is what the fist branch reads (the shell sets it on the avatar).
    world.figure_mut(hero).unwrap().job.task = sf_game::figure::KIND_AVATAR;
    units.equip(world.figure_mut(hero).unwrap(), 1, SHIELD);
    assert_eq!(
        world.figure(hero).unwrap().melee,
        sf_game::heroes::BARE_HANDS,
        "the avatar keeps its fists with a shield in slot 1"
    );
    // A plain monster with the same shield in slot 1 loses its block: zeroed, not kept.
    let at = world
        .spawn_cell(Cell::new(62, 173), &[])
        .expect("a free cell");
    let npc = world
        .spawn_figure(MELEE_UNIT, at, 0)
        .expect("the monster spawns");
    assert!(
        world.figure(npc).unwrap().melee.max_damage > 0,
        "unit {MELEE_UNIT} starts with a weapon"
    );
    units.equip(world.figure_mut(npc).unwrap(), 1, SHIELD);
    assert_eq!(
        world.figure(npc).unwrap().melee,
        sf_game::figure::Weapon::default(),
        "a monster's block is zeroed by a shield, not kept"
    );
}
