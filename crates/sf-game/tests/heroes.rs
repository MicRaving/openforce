// SPDX-License-Identifier: GPL-3.0-or-later
//! Rune heroes on Greyfell, headless (HERO-01): the rune board, the hero record from the data,
//! summoning at a claimed monument (time, rune power, where the hero appears), the hero's own
//! fights, its death and the re-summon. Skips without the install and the corpus.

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
use sf_game::heroes::{
    open_hero_slots, BoardSlot, HeroCatalog, HeroEvent, RuneError, SummonError, KIND_HERO,
    SUMMON_POWER,
};
use sf_game::rts::monument::POWER_MAX;
use sf_game::rts::{RtsCatalog, RtsState};
use sf_game::stats::AttributeId;
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, StarterKit, World};

/// Rune Warrior Cord (chunk 2003 item 776, creature 130, level 1) and its board item 836.
const RUNE_CORD: u16 = 776;
const BOARD_CORD: u16 = 836;
/// Rune Priest Thalia (761, creature 133, level 3).
const RUNE_THALIA: u16 = 761;
/// Rune for Human Workers (781) and its board item "Human Worker" (796).
const RUNE_HUMAN_WORKERS: u16 = 781;
const BOARD_HUMAN_WORKER: u16 = 796;

const CLAIM_SPOT: Cell = Cell::new(193, 285);
const MONUMENT: Cell = Cell::new(194, 293);

fn database() -> Option<sf_data::Database> {
    let install = install_root()?;
    Some(sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap())
}

fn greyfell() -> Option<(World, u16)> {
    let (grid, install, map) = (
        greyfell_grid()?,
        install_root()?,
        corpus_map("map/campaign/000_Greyfell.map")?,
    );
    let db = database()?;
    let units = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.set_battle_rules(BattleRules::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    world.rts = RtsState::from_map(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(Arc::new(FootprintCatalog::from_database(&db))),
        60,
    );
    world.heroes.catalog = Some(Arc::new(HeroCatalog::from_database(&db)));
    world.loot.catalog = Some(sf_game::LootCatalog::from_database(&db));
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), CLAIM_SPOT);
    hero.cell = CLAIM_SPOT;
    hero.destination = CLAIM_SPOT;
    hero.owner = 1;
    hero.job.task = sf_game::figure::KIND_AVATAR;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    Some((world, slot))
}

fn run(world: &mut World, ticks: u64) {
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
    }
}

#[test]
fn the_hero_record_is_the_creature_row() {
    let Some(db) = database() else {
        println!("skip: install absent");
        return;
    };
    let c = HeroCatalog::from_database(&db);
    assert_eq!(
        c.board_item_of(RUNE_CORD),
        Some(BOARD_CORD),
        "2013: 776 -> 836"
    );
    assert_eq!(c.rune_of(BOARD_CORD), Some(RUNE_CORD));
    assert_eq!(
        c.board_item_of(RUNE_HUMAN_WORKERS),
        Some(BOARD_HUMAN_WORKER)
    );
    let r = c.record_for(RUNE_CORD).expect("a hero rune has a record");
    // Creature 130 (2005): level 1, head 9, Str 45, Sta 37, Dex 34, Agi 34, Cha/Wis/Int 30,
    // resistances 30, walk 100, fight 110, cast 100; skills 2/0/1 and 2/1/1 (2006).
    assert_eq!((r.creo, r.level, r.head, r.flags), (130, 1, 9, 0));
    assert_eq!(
        r.stats,
        [45, 37, 34, 34, 30, 30, 30, 30, 30, 30, 30, 100, 110, 100]
    );
    assert_eq!(r.abilities[0], [2, 0, 1]);
    assert_eq!(r.abilities[1], [2, 1, 1]);
    assert_eq!(r.abilities[2], [0xFF; 3]);
    assert_eq!(r.name, "Warrior Cord");
    assert_eq!(c.creature(130).unwrap().spells, vec![1584], "2067: War Cry");
    assert_eq!(c.creature(130).unwrap().cast_ms, 10_000);
    // MicRaving~AUTOSAVE's record of slot 0 (creature 2195 "Warlock Nuala"): the save holds
    // level 29, head 4, flags 1 and these words; the record from the data equals it.
    let n = c.record_for(4756).expect("Warlock Nuala");
    assert_eq!((n.creo, n.level, n.head, n.flags), (2195, 29, 4, 1));
    assert_eq!(
        n.stats,
        [30, 30, 30, 40, 40, 80, 95, 30, 30, 30, 30, 100, 100, 100]
    );
    assert_eq!(
        &n.abilities[..5],
        &[[5, 0, 11], [5, 1, 11], [7, 0, 12], [7, 1, 12], [7, 3, 12]]
    );
    assert!(n.female());
}

#[test]
fn runes_go_on_the_board_by_kind_and_level() {
    let Some((mut world, avatar)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    inv.put(RUNE_CORD, 1, 0x10, |_| 0x10);
    inv.put(RUNE_THALIA, 1, 0x10, |_| 0x10);
    inv.put(RUNE_HUMAN_WORKERS, 1, 0x10, |_| 0x10);
    world.loot.set_inventory(1, inv);
    assert_eq!(
        world.open_hero_slots_of(1),
        1,
        "a level-1 avatar has one hero slot"
    );
    assert_eq!(
        world.place_rune(1, RUNE_THALIA, BoardSlot::Hero(1)),
        Err(RuneError::SlotClosed)
    );
    assert_eq!(
        world.place_rune(1, RUNE_CORD, BoardSlot::Worker(0)),
        Err(RuneError::WrongSlot)
    );
    assert_eq!(
        world.place_rune(1, RUNE_HUMAN_WORKERS, BoardSlot::Worker(1)),
        Err(RuneError::WrongSlot),
        "the human workers' slot is the first"
    );
    world.place_rune(1, RUNE_CORD, BoardSlot::Hero(0)).unwrap();
    world
        .place_rune(1, RUNE_HUMAN_WORKERS, BoardSlot::Worker(0))
        .unwrap();
    let board = world.heroes.board(1);
    assert_eq!(board.heroes[0], BOARD_CORD);
    assert_eq!(board.workers[0], BOARD_HUMAN_WORKER);
    assert_eq!(world.loot.inventory(1).unwrap().count(RUNE_CORD), 0);
    assert!(world.heroes.records.contains_key(&(1, 0)));
    // Level 5 opens the second slot (0x009C12C0).
    world.figure_mut(avatar).unwrap().level = 5;
    assert_eq!(open_hero_slots(5), 2);
    world
        .place_rune(1, RUNE_THALIA, BoardSlot::Hero(1))
        .unwrap();
    // A rune taken back goes to the rune page as the rune.
    assert_eq!(world.take_rune(1, BoardSlot::Hero(1)), Ok(RUNE_THALIA));
    assert_eq!(world.loot.inventory(1).unwrap().count(RUNE_THALIA), 1);
    assert!(!world.heroes.records.contains_key(&(1, 1)));
}

#[test]
fn a_hero_is_summoned_fights_dies_and_comes_again() {
    let Some((mut world, avatar)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let monument = world.rts.monument_at(MONUMENT).expect("the human monument");
    world.claim_monument(1, monument).unwrap();
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    inv.put(RUNE_CORD, 1, 0x10, |_| 0x10);
    world.loot.set_inventory(1, inv);
    assert_eq!(
        world.summon_hero(1, monument, 0),
        Err(SummonError::NoRune),
        "nothing on the board"
    );
    world.place_rune(1, RUNE_CORD, BoardSlot::Hero(0)).unwrap();
    assert_eq!(
        world.summon_hero(2, monument, 0),
        Err(SummonError::NotOwner)
    );

    world.tick = 6514;
    let power_before = world.rts.power_of(1).0;
    let hero = world.summon_hero(1, monument, 0).expect("summon");
    assert_eq!(
        world.summoned_hero(1, 0),
        Some(hero),
        "the slot holds it from the click"
    );
    assert_eq!(
        world.summon_hero(1, monument, 0),
        Err(SummonError::AlreadySummoned)
    );
    {
        let f = world.figure(hero).unwrap();
        assert_eq!(f.job.task, KIND_HERO);
        assert_eq!(f.level, 1);
        assert_eq!(f.stats.get(AttributeId::Strength).base, 45);
        assert_eq!(f.stats.get(AttributeId::FightSpeed).base, 110);
        assert!(f.has_flag(figure_flags::RESERVED_ONLY), "waits inside");
        assert_eq!(
            f.stats.get(AttributeId::Armor).base,
            0,
            "no civilian armour"
        );
        // Life of a level-1 hero: Sta 37 * HealthFactor 100 / 100 (FIG-STAT-04).
        assert_eq!(f.stats.get(AttributeId::Life).base, 37);
    }
    assert_eq!(
        world.spellbook(hero),
        &[1584],
        "the creature's spells (2067); item 3207 (the heavy ability's art) names the same spell"
    );

    // The summoning: 10000 ms -> 100 ticks at full power, 10 units off the power (0x006BEC60).
    let start = world.tick;
    let mut out = None;
    for _ in 0..200 {
        run(&mut world, 1);
        for e in world.heroes.take_events() {
            if let HeroEvent::Appeared { figure, .. } = e {
                assert_eq!(figure, hero);
                out = Some(world.tick - start);
            }
        }
        if out.is_some() {
            break;
        }
    }
    println!("hero out after {out:?} ticks");
    assert_eq!(out, Some(100), "CastTime 10000 ms at 100 % power");
    let spent = power_before - world.rts.power_of(1).0;
    println!("rune power {power_before} -> {}", world.rts.power_of(1).0);
    assert!(
        (SUMMON_POWER - 2 * 100..=SUMMON_POWER).contains(&spent),
        "the summoning takes 1000 (regeneration may add back 100 per 60 ticks)"
    );
    assert!(world
        .visual_effects
        .iter()
        .any(|(_, e)| e.kind == sf_game::heroes::effect_kind::HERO_APPEARS));
    // It walks out to a standing place by the exit like a worker and idles there (job 42).
    run(&mut world, 40);
    let f = world.figure(hero).unwrap().clone();
    println!("hero at {:?} job {}", f.cell, f.job.id.0);
    assert!(!f.has_flag(figure_flags::RESERVED_ONLY));
    assert!(
        sf_game::buildings::engine_distance(f.cell, Cell::new(188, 287)) <= 3,
        "by the exit (188, 287)"
    );
    assert_eq!(f.job.id, sf_game::JobId::WARRIOR_NOTHING);

    // Ordered to follow the avatar (Shift + right click, 0xFB9): it keeps near it.
    world.set_follow(hero, Some(avatar));
    let far = world.stand_near(avatar, Cell::new(210, 270));
    world.order_walk(avatar, far, true);
    run(&mut world, 200);
    let (hc, ac) = (
        world.figure(hero).unwrap().cell,
        world.figure(avatar).unwrap().cell,
    );
    println!("avatar {ac:?} (to {far:?}) hero {hc:?}");
    assert!(
        sf_game::buildings::engine_distance(ac, CLAIM_SPOT) > 10,
        "the avatar walked away"
    );
    assert!(
        sf_game::buildings::engine_distance(hc, Cell::new(188, 287)) > 10,
        "the hero left the exit"
    );
    assert!(
        sf_game::buildings::engine_distance(hc, ac) <= 10,
        "the hero followed the avatar"
    );

    // Its own fight: a wolf placed next to it is engaged (it may first cast its War Cry, the
    // creature's spell, 2067; then it strikes, job 40).
    let units = world.units.clone().unwrap();
    let fights = |world: &mut World, wolf: u16| {
        let mut jobs = Vec::new();
        for _ in 0..400 {
            run(world, 1);
            let f = world.figure(hero).unwrap();
            if jobs.last() != Some(&(f.job.id.0, f.job.target.index)) {
                jobs.push((f.job.id.0, f.job.target.index));
            }
            if world
                .figure(wolf)
                .is_none_or(|w| w.has_flag(figure_flags::DEAD))
            {
                break;
            }
        }
        println!(
            "hero jobs (job, target) {jobs:?}, wolf {wolf} job {:?} avatar hate {:?} pick {:?}",
            world
                .figure(wolf)
                .map(|w| (w.job.id.0, w.job.target.index, w.flags)),
            world.figure(avatar).map(|a| a.hate[0]),
            world.battle_pick(hero)
        );
        jobs.contains(&(40, wolf))
    };
    let wolf = world
        .spawn_unit(&units, 750, Cell::new(hc.x + 1, hc.y), 0, 0)
        .expect("a wolf");
    assert!(fights(&mut world, wolf), "the hero fought the wolf");

    // Round 35: the follower returns to following after its auto-attack. When the wolf dies the
    // hero falls idle, and the idle turn of a follower walks it back to its master (0x006DF040);
    // before the fix it stood where the fight ended. The avatar is walked far away so the
    // follow shows as a walk (job 139), not just an idle near it.
    let f = world.figure(hero).unwrap().clone();
    assert_eq!(f.master, avatar, "the follower kept its master");
    assert!(f.has_flag(figure_flags::FOLLOW), "still following");
    let ac = world.figure(avatar).unwrap().cell;
    let away = world.stand_near(avatar, Cell::new(ac.x + 9, ac.y + 9));
    world.order_walk(avatar, away, true);
    run(&mut world, 200);
    let (hc, ac) = (
        world.figure(hero).unwrap().cell,
        world.figure(avatar).unwrap().cell,
    );
    assert!(
        sf_game::buildings::engine_distance(hc, ac) <= 10,
        "the follower came back to the avatar after the fight (hero {hc:?}, avatar {ac:?})"
    );

    // Guarding: a wolf that fights the avatar a few cells away is taken on by the hero, from
    // the avatar's hate table (the friends' source of a hero-like checker, 0x0075B7CE).
    world.set_follow(hero, None);
    let ac = world.figure(avatar).unwrap().cell;
    let spot = world.stand_near(avatar, Cell::new(ac.x, ac.y + 2));
    let wolf2 = world.spawn_unit(&units, 750, spot, 0, 0).expect("a wolf");
    // It lives long enough to hit the avatar: only then has the avatar a hate entry to share.
    world.figure_mut(wolf2).unwrap().stats.life.base = 200;
    let hc = world.figure(hero).unwrap().cell;
    println!(
        "guard: avatar {ac:?} hero {hc:?} wolf {spot:?} d {}",
        sf_game::buildings::engine_distance(hc, spot)
    );
    assert!(fights(&mut world, wolf2), "the hero helped the avatar");

    // Death: the slot is free again at once and the rune can summon the hero anew.
    let life = world.figure(hero).unwrap().stats.life.max();
    world.figure_mut(hero).unwrap().stats.life.used = life;
    world.figure_mut(hero).unwrap().flags |= figure_flags::DEAD;
    run(&mut world, 1);
    assert_eq!(
        world.summoned_hero(1, 0),
        None,
        "0x006FF4DA clears the slot"
    );
    assert!(world
        .heroes
        .take_events()
        .iter()
        .any(|e| matches!(e, HeroEvent::Died { figure, .. } if *figure == hero)));
    assert_eq!(
        world.heroes.board(1).heroes[0],
        BOARD_CORD,
        "the rune stays"
    );
    let again = world.summon_hero(1, monument, 0).expect("summoned again");
    assert_ne!(again, 0);
    let _ = POWER_MAX;
}

/// F6 (HERO-01-11): a summoned hero is a character of its own. Its spell memory (character
/// `place + 1`) holds its creature's spells, so the quick bar has its column; what it is given to
/// wear is its character's worn set; a hero that dies and is summoned again comes back with both.
#[test]
fn a_hero_keeps_its_memory_and_its_worn_items_across_a_resummon() {
    let (Some((mut world, avatar)), Some(db)) = (greyfell(), database()) else {
        println!("skip: install or corpus absent");
        return;
    };
    world.loot.catalog = Some(sf_game::loot::LootCatalog::from_database(&db));
    let monument = world.rts.monument_at(MONUMENT).expect("the human monument");
    world.claim_monument(1, monument).unwrap();
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    inv.put(RUNE_CORD, 1, 0x10, |_| 0x10);
    world.loot.set_inventory(1, inv);
    world.place_rune(1, RUNE_CORD, BoardSlot::Hero(0)).unwrap();
    let hero = world.summon_hero(1, monument, 0).expect("summon");
    assert_eq!(world.character_of(hero), Some((1, 1)));
    assert_eq!(world.character_of(avatar), Some((1, 0)));

    // War Cry (spell 1584) as its book item fills the hero's first memory slot and its column.
    let war_cry = world
        .book_item_of_spell(1584)
        .expect("War Cry's book item (2018)");
    assert_eq!(world.spell_memory(1, 1)[0], war_cry);
    let bar = world.quick_bar(1);
    let column = bar[1].clone().expect("the hero's column");
    assert_eq!(column.figure, Some(hero));
    assert_eq!(column.items, vec![war_cry, 0, 0]);
    assert_eq!(world.spellbook(hero), &[1584]);

    // Something to wear: from the backpack onto the hero, the character's worn set follows.
    run(&mut world, 140);
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    inv.put(625, 1, 1, |_| 1);
    world.loot.set_inventory(1, inv);
    assert_eq!(world.equip_character(hero, 0, 625).unwrap(), Some(0));
    assert_eq!(world.figure(hero).unwrap().equipment[0], 625);
    assert_eq!(world.heroes.equipment.get(&(1, 1)).map(|w| w[0]), Some(625));
    assert!(world
        .loot
        .inventory(1)
        .is_none_or(|i| i.entries.iter().all(|e| e.item != 625)));

    // Death and the re-summon: the same character comes back.
    let life = world.figure(hero).unwrap().stats.life.max();
    world.figure_mut(hero).unwrap().stats.life.used = life;
    world.figure_mut(hero).unwrap().flags |= figure_flags::DEAD;
    run(&mut world, 1);
    assert_eq!(world.quick_bar(1)[1], None, "no column without a live hero");
    let again = world.summon_hero(1, monument, 0).expect("summoned again");
    assert_eq!(world.figure(again).unwrap().equipment[0], 625);
    assert_eq!(world.spell_memory(1, 1)[0], war_cry);
    assert_eq!(world.spellbook(again), &[1584]);
    assert_eq!(
        world.figure(again).unwrap().level,
        1,
        "a rune hero has no experience"
    );
    // Taken off again, into the backpack.
    assert_eq!(world.unequip_character(again, 0).unwrap(), Some(625));
    assert_eq!(world.heroes.equipment.get(&(1, 1)).map(|w| w[0]), Some(0));
}

/// A load restores a hero's character (its memory `0x7DB`, its figure, the summoned map) but not
/// the runtime book; `learn_unit_spells` is the restore point (`platform::restore` calls it) and
/// rebuilds the hero's bar from the memory. Before r64 it handled only unit figures
/// (`unit_id != 0`), so a loaded game's summoned hero showed no spells until it was re-summoned.
#[test]
fn a_loaded_games_summoned_hero_gets_its_bar_back() {
    let (Some((mut world, _avatar)), Some(db)) = (greyfell(), database()) else {
        println!("skip: install or corpus absent");
        return;
    };
    world.loot.catalog = Some(sf_game::loot::LootCatalog::from_database(&db));
    let monument = world.rts.monument_at(MONUMENT).expect("the human monument");
    world.claim_monument(1, monument).unwrap();
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    inv.put(RUNE_CORD, 1, 0x10, |_| 0x10);
    world.loot.set_inventory(1, inv);
    world.place_rune(1, RUNE_CORD, BoardSlot::Hero(0)).unwrap();
    let hero = world.summon_hero(1, monument, 0).expect("summon");
    assert_eq!(world.spellbook(hero), &[1584], "the summon set the bar");

    // The load: the figures and the memory come back, the runtime book does not.
    world.handlers.spellbooks.clear();
    assert!(
        world.spellbook(hero).is_empty(),
        "a loaded figure carries no book"
    );
    world.learn_unit_spells();
    assert_eq!(
        world.spellbook(hero),
        &[1584],
        "the hero's bar is its character's memory (0x7DB)"
    );
    // A second call changes nothing.
    world.learn_unit_spells();
    assert_eq!(world.spellbook(hero), &[1584]);
}

/// A rune hero's figure carries its own head and sex: the creation copies the creature row's `Head`
/// word into the figure record at +180 (0x006B6B30, `GetHead` 0x006B2850) and its `Flags` bit 0
/// into the figure's FEMALE flag (the 0x006F6082 / 0x0070002E family a hero figure goes through;
/// FIG-STAT-437, -462, HERO-01-06). Without them a female hero was drawn with the male meshes and
/// its face came from the renderer's unit lookup, which has no unit for a hero.
#[test]
fn a_hero_figure_carries_its_head_and_sex() {
    let (Some((mut world, _avatar)), Some(db)) = (greyfell(), database()) else {
        println!("skip: install or corpus absent");
        return;
    };
    world.loot.catalog = Some(sf_game::loot::LootCatalog::from_database(&db));
    let monument = world.rts.monument_at(MONUMENT).expect("the human monument");
    world.claim_monument(1, monument).unwrap();
    // Rune Priest Thalia: creature 133, head 8, female (2005 `Flags` bit 0).
    let thalia = world
        .heroes
        .catalog
        .as_ref()
        .and_then(|c| c.record_for(RUNE_THALIA))
        .expect("Thalia's record");
    assert_eq!((thalia.creo, thalia.head, thalia.female()), (133, 8, true));
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    inv.put(RUNE_THALIA, 1, 0x10, |_| 0x10);
    world.loot.set_inventory(1, inv);
    // Thalia's rune asks for a higher avatar than the start's (the drop's equip check).
    let avatar = world.avatar_of(1).expect("the avatar");
    world.figure_mut(avatar).unwrap().level = 50;
    world
        .place_rune(1, RUNE_THALIA, BoardSlot::Hero(0))
        .unwrap();
    let hero = world.summon_hero(1, monument, 0).expect("summon");
    let f = world.figure(hero).expect("the hero figure");
    assert_eq!(f.head, 8, "the creature row's head is on the figure");
    assert!(
        f.has_flag(figure_flags::FEMALE),
        "a female hero's figure carries the FEMALE flag"
    );
    // A male hero (Cord): no flag, its own head.
    let cord = world
        .heroes
        .catalog
        .as_ref()
        .and_then(|c| c.record_for(RUNE_CORD))
        .expect("Cord's record");
    assert_eq!((cord.head, cord.female()), (9, false));
    let cord_fig = world.hero_figure(1, 0, &cord);
    assert_eq!(cord_fig.head, 9);
    assert!(!cord_fig.has_flag(figure_flags::FEMALE));
}

/// The equip command runs the equip check for a worn slot and refuses the move when it fails
/// (0x0062AB90: the answer 0x1F4D carries reason 13, the item stays where it was, no penalty;
/// ITEM-01-5). The check reads the item's requirement rows and the wearer's level.
#[test]
fn the_equip_command_refuses_what_the_check_fails() {
    let (Some((mut world, avatar)), _) = (greyfell(), database()) else {
        println!("skip: install or corpus absent");
        return;
    };
    let mut catalog = sf_game::loot::LootCatalog::default();
    catalog.items.insert_item(
        625,
        sf_game::items::ItemRow {
            kind: 1,
            kind2: 1,
            ..sf_game::items::ItemRow::default()
        },
    );
    catalog.items.insert_requirement(
        625,
        sf_game::items::Requirement {
            skill: 0,
            sub: 0,
            level: 99,
        },
    );
    world.loot.catalog = Some(catalog);
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    inv.put(625, 1, 1, |_| 1);
    world.loot.set_inventory(1, inv);
    assert_eq!(
        world.equip_character(avatar, 0, 625),
        Err(sf_game::heroes::EquipError::Requirements)
    );
    assert!(world
        .loot
        .inventory(1)
        .is_some_and(|i| i.entries.iter().any(|e| e.item == 625)));
    assert_eq!(world.figure(avatar).unwrap().equipment[0], 0);

    // The same item asking level 1 goes through.
    let mut catalog = world.loot.catalog.take().unwrap();
    catalog.items = sf_game::items::ItemCatalog::default();
    catalog.items.insert_item(
        625,
        sf_game::items::ItemRow {
            kind: 1,
            kind2: 1,
            ..sf_game::items::ItemRow::default()
        },
    );
    catalog.items.insert_requirement(
        625,
        sf_game::items::Requirement {
            skill: 0,
            sub: 0,
            level: 1,
        },
    );
    world.loot.catalog = Some(catalog);
    assert_eq!(world.equip_character(avatar, 0, 625).unwrap(), Some(0));
    assert_eq!(world.figure(avatar).unwrap().equipment[0], 625);
}

/// HERO-01-13 (r48): the army cap counts race 1..=6 only (0x00727F20 takes a figure only when
/// `0 < race < 7`) and a rune hero's creature row is race 0, so a summoned hero stands in
/// neither the army nor the worker count of either side, and its own summon tests no population
/// cap (0x006B9380 needs a creature of a race).
#[test]
fn a_rune_hero_is_in_no_army_or_worker_count() {
    let Some((mut world, _avatar)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let Some(catalog) = world.heroes.catalog.clone() else {
        println!("skip: no hero catalog");
        return;
    };
    // The data: every hero rune (ItemType2 0) names a creature of race 0.
    let mut runes = 0;
    for (id, item) in &catalog.items {
        if !item.is_hero() {
            continue;
        }
        let Some(creature) = catalog.creature(item.creo) else {
            continue;
        };
        assert_eq!(
            creature.race, 0,
            "hero rune {id} names creature {} of race {}",
            item.creo, creature.race
        );
        runes += 1;
    }
    assert!(runes > 0, "the data has hero runes");

    let monument = world.rts.monument_at(MONUMENT).expect("the human monument");
    world.claim_monument(1, monument).unwrap();
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    inv.put(RUNE_CORD, 1, 0x10, |_| 0x10);
    world.loot.set_inventory(1, inv);
    world.place_rune(1, RUNE_CORD, BoardSlot::Hero(0)).unwrap();

    let counts = |world: &World| {
        (
            world.army_count(1, 0),
            world.army_count(1, 1),
            world.worker_count(1, 0),
            world.worker_count(1, 1),
        )
    };
    let before = counts(&world);
    world.tick = 6514;
    let hero = world.summon_hero(1, monument, 0).expect("summon");
    run(&mut world, 150);
    assert!(
        world
            .figure(hero)
            .is_some_and(|f| f.job.task == KIND_HERO && f.race == 0),
        "the hero figure is a race-0 kind-9 figure"
    );
    assert_eq!(
        counts(&world),
        before,
        "the hero is in no count of either side"
    );
}

/// The waiting hero's worn set (WP-r62, the tutorial's state-31 gate): `equip_waiting_hero`
/// moves the item from the backpack into the store (DB `0x7DA`, character `place + 1`), the
/// taken-off item goes back, and the summon dresses the figure from the store.
#[test]
fn a_waiting_hero_wears_what_the_store_holds() {
    let Some((mut world, _hero)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    // The tutorial's four items (n3358 state 31: 693, 2325, 3265, 3266) into the backpack.
    let items = [693u16, 2325, 3265, 3266];
    {
        // A backpack with just the rune and the four items (the avatar's starter kit must not
        // crowd the pages).
        let mut inv = sf_game::Inventory::default();
        inv.put(RUNE_CORD, 1, 0x10, |_| 0x10);
        for item in items {
            // `bag.add` picks the item's own page (the `give` path).
            inv.add(item, 1, false);
        }
        world.loot.set_inventory(1, inv);
    }
    world.place_rune(1, RUNE_CORD, BoardSlot::Hero(0)).unwrap();
    // The tutorial hero knows the bow (the items' requirement rows ask RangedCombat/Bow and
    // PiercingWeapons, level 1 each): its record carries the slots, as the summon will.
    assert!(
        world.waiting_hero_record(1, 0).is_some(),
        "the paperdoll's record exists"
    );
    if let Some(r) = world.heroes.records.get_mut(&(1, 0)) {
        r.abilities[0] = [3, 1, 1]; // RangedCombat / Bow 1 (the bow 693)
        r.abilities[1] = [1, 1, 1]; // LightCombat / PiercingWeapons 1 (2325)
        r.abilities[2] = [1, 0, 2]; // LightCombat / LightCombatArts 2 (3265, 3266)
    }
    // Each item goes to the first worn slot its sub-category fits (ITEM-01-5a: the window's
    // own pick), not to its index in the list.
    let wanted: Vec<(u8, u16)> = {
        let item_catalog = world
            .loot
            .catalog
            .as_ref()
            .expect("the item tables")
            .items
            .clone();
        items
            .iter()
            .map(|&item| {
                let at = (0..=6u8)
                    .find(|at| item_catalog.equip_slot_accepts(item, *at))
                    .expect("every tutorial item fits a worn slot");
                (at, item)
            })
            .collect()
    };
    for &(at, item) in &wanted {
        let back = world.equip_waiting_hero(1, 0, at, item).unwrap();
        assert_eq!(back, Some(0), "slot {at} was empty");
        assert_eq!(
            world
                .heroes
                .equipment
                .get(&(1, 1))
                .map(|w| w[usize::from(at)]),
            Some(item),
            "the store holds the item"
        );
        assert_eq!(
            world.loot.inventory(1).map(|i| i.count(item)),
            Some(0),
            "the backpack gave the item up"
        );
    }
    // The paperdoll made the record (the equip reads its level and abilities).
    assert!(
        world.heroes.records.contains_key(&(1, 0)),
        "the record exists once the paperdoll was used"
    );
    // The Heroes item search answers from the store (the pump's EquippedItems reads it).
    let worn: Vec<u16> = world
        .heroes
        .equipment
        .get(&(1, 1))
        .map(|w| w.to_vec())
        .unwrap_or_default();
    for item in items {
        assert!(worn.contains(&item));
    }
    // The summon dresses the figure from the store.
    let record = world.heroes.records.get(&(1, 0)).unwrap().clone();
    let figure = world.hero_figure(1, 0, &record);
    for item in items {
        assert!(
            figure.equipment.contains(&item),
            "the summoned figure wears {item}"
        );
    }
    // Taking an item off puts it back into the backpack.
    let (first_at, first) = wanted[0];
    let back = world.unequip_waiting_hero(1, 0, first_at).unwrap();
    assert_eq!(back, Some(first));
    assert_eq!(
        world
            .heroes
            .equipment
            .get(&(1, 1))
            .map(|w| w[usize::from(first_at)]),
        Some(0)
    );
    assert_eq!(
        world.loot.inventory(1).map(|i| i.count(first)),
        Some(1),
        "the item is back in the backpack"
    );
}

/// SPELL-01-26 (r65): the character-sheet sync serves a **hero** from its own ability slots
/// (0x00630340 builds one character's sheet and walks *its* ten slots; 0x00624630 installs the
/// art of every reached level). A hero row whose creature carries no 2067 spell therefore still
/// learns the arts of its combat abilities. Against the data: every such hero row of the item
/// table (2003, type 2 runes whose creature has no 2067 row) gets the items its 2006 abilities
/// reach, in its own character's book.
#[test]
fn a_hero_row_without_spells_learns_the_arts_of_its_own_abilities() {
    let Some(db) = database() else {
        println!("skip: install absent");
        return;
    };
    let c = HeroCatalog::from_database(&db);
    let arts_of = |creo: u16| -> Vec<u16> {
        let mut out: Vec<u16> = Vec::new();
        let Some(cr) = c.creature(creo) else {
            return out;
        };
        for [ability, _specialisation, level] in cr.abilities.iter().copied() {
            if ability == 0xFF {
                continue;
            }
            for reached in 1..=level {
                if let Some(item) = sf_game::spells::combat_art_item(ability, reached) {
                    if !out.contains(&item) {
                        out.push(item);
                    }
                }
            }
        }
        out
    };
    let heroes: Vec<(u16, u16, Vec<u16>)> = c
        .items
        .values()
        .filter(|i| i.is_hero())
        .filter_map(|i| {
            let cr = c.creature(i.creo)?;
            if !cr.spells.is_empty() {
                return None;
            }
            let arts = arts_of(i.creo);
            (!arts.is_empty()).then_some((i.id, i.creo, arts))
        })
        .collect();
    assert!(
        !heroes.is_empty(),
        "the data has hero rows without 2067 spells whose abilities grant arts"
    );
    for (rune, creo, arts) in &heroes {
        let record = c.record_for(*rune).expect("a hero rune makes a record");
        let mut world = World::new(
            sf_game::MapGrid::flat(16),
            sf_game::JobTable::from_millis(&[]),
        );
        world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
        world.heroes.records.insert((1, 0), record);
        let added = world.hero_ability_spells(1, 0, 7);
        assert_eq!(
            &added, arts,
            "rune {rune} (creature {creo}) learns its arts"
        );
        assert_eq!(&world.spell_memory(1, 1)[..arts.len()], &arts[..]);
        let bar = world.spellbook(7).to_vec();
        for item in arts {
            let spell = world
                .handlers
                .spells
                .spell_of_item(*item)
                .unwrap_or_else(|| panic!("item {item} names a spell (2018)"));
            assert!(
                bar.contains(&spell),
                "the bar of rune {rune} carries spell {spell} of item {item}"
            );
        }
    }
    println!(
        "{} hero rows without 2067 spells learn the arts of their abilities",
        heroes.len()
    );
}

/// The equip command's knock-on moves (0x0062AB90, ITEM-01-5a): a two-hander on the right hand
/// takes the left-hand item off, an item on the left takes a right-hand two-hander off, a robe on
/// the chest and trousers on the legs exclude each other; the item taken goes to the backpack.
#[test]
fn the_equip_command_knocks_the_excluded_item_into_the_backpack() {
    let Some((mut world, avatar)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let (two_hander, shield, robe, trousers) = (7001u16, 7002u16, 7003u16, 7004u16);
    let mut catalog = sf_game::loot::LootCatalog::default();
    for (id, kind2) in [(two_hander, 8u8), (shield, 9), (robe, 10), (trousers, 3)] {
        // The loot rules' own row gives the item its backpack page.
        catalog.insert_item(
            id,
            sf_game::loot::ItemInfo {
                kind: 1,
                kind2,
                ..sf_game::loot::ItemInfo::default()
            },
        );
        catalog.items.insert_item(
            id,
            sf_game::items::ItemRow {
                kind: 1,
                kind2,
                ..sf_game::items::ItemRow::default()
            },
        );
    }
    world.loot.catalog = Some(catalog);
    let mut inv = sf_game::Inventory::default();
    for id in [two_hander, shield, robe, trousers] {
        // `add` files the item on its own page, the page the taken-off item returns to.
        inv.add(id, 1, false);
    }
    world.loot.set_inventory(1, inv);
    if let Some(f) = world.figure_mut(avatar) {
        f.equipment = [0; 16];
    }
    let worn = |w: &sf_game::World, at: usize| w.figure(avatar).unwrap().equipment[at];
    let carried = |w: &sf_game::World, id: u16| {
        w.loot
            .inventory(1)
            .is_some_and(|i| i.entries.iter().any(|e| e.item == id))
    };
    // A shield on the left, then a two-hander on the right: the shield goes back to the pack.
    world.equip_character(avatar, 3, shield).unwrap();
    world.equip_character(avatar, 1, two_hander).unwrap();
    assert_eq!(worn(&world, 1), two_hander);
    assert_eq!(worn(&world, 3), 0, "the left hand was emptied");
    assert!(carried(&world, shield));
    // The shield back on the left takes the two-hander off.
    world.equip_character(avatar, 3, shield).unwrap();
    assert_eq!(worn(&world, 3), shield);
    assert_eq!(worn(&world, 1), 0, "the right hand was emptied");
    assert!(carried(&world, two_hander));
    // Trousers, then a robe on the chest: the trousers go back; and the reverse.
    world.equip_character(avatar, 5, trousers).unwrap();
    world.equip_character(avatar, 2, robe).unwrap();
    assert_eq!(worn(&world, 2), robe);
    assert_eq!(worn(&world, 5), 0, "the legs were emptied");
    assert!(carried(&world, trousers));
    world.equip_character(avatar, 5, trousers).unwrap();
    assert_eq!(worn(&world, 5), trousers);
    assert_eq!(worn(&world, 2), 0, "the robe came off");
    assert!(carried(&world, robe));
}

/// Every hero rune's creature spells (chunk 2067) reach the hero's spell memory as installed spell
/// items (chunk 2018, page 9) at the summon (`summon_hero` -> `hero_spell_memory`): the install
/// resolves each spell through `book_item_of_spell`. Probe of the install (r67): of 135 hero runes,
/// only spells 712 (Zoe) and 457 (the second Shindar) have no installed item, and a creature row's
/// spell id 0 is an empty slot; the memory keeps the slot index with a hole.
#[test]
fn every_rune_hero_spell_resolves_to_a_book_item_but_two() {
    let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
        println!("skip: install absent");
        return;
    };
    let db = sf_data::Database::load(
        &std::path::Path::new(&install)
            .join("data")
            .join("GameData.cff"),
    )
    .unwrap();
    let heroes = sf_game::heroes::HeroCatalog::from_database(&db);
    let spells = sf_game::spells::SpellCatalog::from_database(&db);
    let loot = sf_game::loot::LootCatalog::from_database(&db);
    let mut missing = std::collections::BTreeSet::new();
    let mut runes = 0;
    for (id, item) in &heroes.items {
        if item.kind != 2 {
            continue;
        }
        let Some(record) = heroes.record_for(*id) else {
            continue;
        };
        runes += 1;
        for spell in heroes
            .creature(record.creo)
            .map(|c| c.spells.clone())
            .unwrap_or_default()
            .into_iter()
            .filter(|s| *s != 0)
        {
            let book = spells
                .item_spells()
                .any(|(i, s)| s == spell && loot.item(i).is_some_and(|x| x.page() == 9));
            if !book {
                missing.insert(spell);
            }
        }
    }
    assert!(runes > 100, "the hero runes were walked ({runes})");
    assert_eq!(
        missing.into_iter().collect::<Vec<_>>(),
        vec![457, 712],
        "the spells with no installed item"
    );
}

/// O2-8 / HERO-01-17: a hero rune taken off the board - or swapped for another - hands the worn
/// set back to the backpack; the next hero on the place starts unclothed.
#[test]
fn a_rune_taken_off_or_swapped_out_returns_the_heroes_worn_items() {
    let Some((mut world, avatar)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    world.figure_mut(avatar).unwrap().level = 5;
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    inv.put(RUNE_CORD, 1, 0x10, |_| 0x10);
    inv.put(RUNE_THALIA, 1, 0x10, |_| 0x10);
    world.loot.set_inventory(1, inv);
    world.place_rune(1, RUNE_CORD, BoardSlot::Hero(0)).unwrap();
    // Cord (character 1) wears two items: any two real items the backpack takes.
    let real: Vec<u16> = (1u16..3000)
        .filter(|i| {
            world
                .loot
                .catalog
                .as_ref()
                .and_then(|c| c.item(*i))
                .is_some_and(|it| it.page() != 0 && *i != RUNE_CORD && *i != RUNE_THALIA)
        })
        .take(3)
        .collect();
    let (a, b, c) = (real[0], real[1], real[2]);
    let mut worn = [0u16; 16];
    worn[0] = a;
    worn[3] = b;
    world.heroes.equipment.insert((1, 1), worn);
    let count = |w: &World, item| w.loot.inventory(1).map_or(0, |i| i.count(item));
    // Swapping Thalia in for Cord: Cord's clothes are in the backpack, Thalia wears none.
    world
        .place_rune(1, RUNE_THALIA, BoardSlot::Hero(0))
        .unwrap();
    assert_eq!(
        (count(&world, a), count(&world, b)),
        (1, 1),
        "swap returns the worn set"
    );
    assert_eq!(world.heroes.equipment.get(&(1, 1)), Some(&[0u16; 16]));
    // Taking the rune off returns what the new hero wore the same way.
    let mut worn = [0u16; 16];
    worn[5] = c;
    world.heroes.equipment.insert((1, 1), worn);
    assert_eq!(world.take_rune(1, BoardSlot::Hero(0)), Ok(RUNE_THALIA));
    assert_eq!(count(&world, c), 1, "take-off returns the worn set");
    assert_eq!(world.heroes.equipment.get(&(1, 1)), Some(&[0u16; 16]));
}

/// O2-8 (HERO-01-17), what stands in the world: a hero summoned from the place cannot have its
/// rune taken (the board's take-off refuses, 0x1BAA, 0x009C44D0), so no figure is ever left behind
/// by a removal and the worn items stay on it; once it is gone (a dead hero frees its slot) the
/// removal works and the paperdoll store of the place is empty with the items in the backpack.
#[test]
fn a_summoned_hero_keeps_its_rune_and_its_clothes_until_it_is_gone() {
    let Some((mut world, _avatar)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let monument = world.rts.monument_at(MONUMENT).expect("the human monument");
    world.claim_monument(1, monument).unwrap();
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    inv.put(RUNE_CORD, 1, 0x10, |_| 0x10);
    world.loot.set_inventory(1, inv);
    world.place_rune(1, RUNE_CORD, BoardSlot::Hero(0)).unwrap();
    let real = (1u16..3000)
        .find(|i| {
            world
                .loot
                .catalog
                .as_ref()
                .and_then(|c| c.item(*i))
                .is_some_and(|it| it.page() != 0 && *i != RUNE_CORD)
        })
        .unwrap();
    let mut worn = [0u16; 16];
    worn[0] = real;
    world.heroes.equipment.insert((1, 1), worn);
    world.tick = 6514;
    let hero = world.summon_hero(1, monument, 0).expect("summon");
    assert_eq!(
        world.take_rune(1, BoardSlot::Hero(0)),
        Err(RuneError::HeroSummoned)
    );
    assert!(world.figure(hero).is_some_and(|f| !f.is_free()));
    assert_eq!(world.heroes.equipment.get(&(1, 1)), Some(&worn));
    // The hero falls: the slot is free again and the removal works.
    world.heroes.summoned.remove(&(1, 0));
    assert_eq!(world.take_rune(1, BoardSlot::Hero(0)), Ok(RUNE_CORD));
    assert_eq!(world.heroes.equipment.get(&(1, 1)), Some(&[0u16; 16]));
    assert_eq!(world.loot.inventory(1).map_or(0, |i| i.count(real)), 1);
}

/// HERO-01-19: the sim's side of the board drop (0x0062AB90). The avatar must meet
/// the rune's requirement rows, a creature sits on one hero place only, and a worker place a
/// claimed monument binds takes neither a drop nor a pick-up.
#[test]
fn the_board_drop_refuses_what_the_engine_refuses() {
    let Some((mut world, avatar)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    for rune in [RUNE_THALIA, RUNE_CORD, RUNE_CORD, RUNE_HUMAN_WORKERS] {
        inv.put(rune, 1, 0x10, |_| 0x10);
    }
    world.loot.set_inventory(1, inv);
    // A level-1 avatar does not meet Thalia's level row.
    assert_eq!(
        world.place_rune(1, RUNE_THALIA, BoardSlot::Hero(0)),
        Err(RuneError::Requirements)
    );
    world.figure_mut(avatar).unwrap().level = 50;
    world.place_rune(1, RUNE_CORD, BoardSlot::Hero(0)).unwrap();
    // The board drop's duplicate guard (0x00649000): the creature sits on a place now.
    let cord_creo = world
        .heroes
        .catalog
        .as_ref()
        .and_then(|c| c.item(RUNE_CORD))
        .map(|r| r.creo)
        .expect("Cord's creature");
    assert!(world.hero_creature_on_board(1, cord_creo));
    assert!(
        !world.hero_creature_on_board(2, cord_creo),
        "another player's board"
    );
    for place in [0, 1] {
        assert_eq!(
            world.place_rune(1, RUNE_CORD, BoardSlot::Hero(place)),
            Err(RuneError::AlreadyOnBoard),
            "a second Cord, place {place}"
        );
    }
    // The human monument's claim binds the human worker place (code 1).
    world
        .place_rune(1, RUNE_HUMAN_WORKERS, BoardSlot::Worker(0))
        .unwrap();
    let monument = world.rts.monument_at(MONUMENT).expect("the human monument");
    world.claim_monument(1, monument).unwrap();
    assert!(world.bind_monument_place(1, monument, 1));
    assert_eq!(
        world.take_rune(1, BoardSlot::Worker(0)),
        Err(RuneError::Bound)
    );
    assert_eq!(
        world.place_rune(1, RUNE_HUMAN_WORKERS, BoardSlot::Worker(0)),
        Err(RuneError::Bound)
    );
    // The binding is the worker places' guard: the hero place beside it is free.
    assert_eq!(world.take_rune(1, BoardSlot::Hero(0)), Ok(RUNE_CORD));
}

/// A placed hero's spell memory is its creature's spells and goes with it (0x0062F290 and the
/// board's two removals); eleven creatures arrive with gear, and their `EquipMode` decides what
/// comes back when the rune leaves.
#[test]
fn a_boards_hero_brings_its_spell_memory_and_gear_and_takes_them_along() {
    use sf_game::heroes::{built_in_gear, worn_item_returns};
    let Some((mut world, avatar)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    world.figure_mut(avatar).unwrap().level = 50;
    // Creature 1709 (rune 3951): `EquipMode` 2, built-in item 4080 on worn slot 2.
    const SPECIAL_RUNE: u16 = 3951;
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    inv.put(SPECIAL_RUNE, 1, 0x10, |_| 0x10);
    inv.put(RUNE_CORD, 1, 0x10, |_| 0x10);
    world.loot.set_inventory(1, inv);

    world.place_rune(1, RUNE_CORD, BoardSlot::Hero(0)).unwrap();
    let cords = world.spell_memory(1, 1);
    assert_eq!(
        world.handlers.spells.spell_of_item(cords[0]),
        Some(1584),
        "Cord's War Cry is memorised at the placement"
    );
    world.take_rune(1, BoardSlot::Hero(0)).unwrap();
    assert!(!world.has_spell_memory(1, 1), "the memory goes with him");

    world
        .place_rune(1, SPECIAL_RUNE, BoardSlot::Hero(0))
        .unwrap();
    assert_eq!(built_in_gear(1709), &[(2, 4080)]);
    assert_eq!(world.heroes.equipment[&(1, 1)][2], 4080);
    let held = |w: &World, item: u16| w.loot.inventory(1).unwrap().count(item);
    let before = held(&world, 4080);
    world.take_rune(1, BoardSlot::Hero(0)).unwrap();
    assert_eq!(
        held(&world, 4080),
        before,
        "the built-in piece is destroyed"
    );
    assert_eq!(world.heroes.equipment[&(1, 1)], [0; 16]);
    // The modes: 1 returns everything, 2 all but slots 0, 2 and 5, the others nothing.
    for at in 0..16 {
        assert!(worn_item_returns(1, at));
        assert_eq!(worn_item_returns(2, at), !matches!(at, 0 | 2 | 5));
        assert!(!worn_item_returns(3, at));
    }
}
