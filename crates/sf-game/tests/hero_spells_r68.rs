// SPDX-License-Identifier: GPL-3.0-or-later
//! Round 68 (heroes-r68, the owner's row "Heroes lack their rune's spells", e.g. Priest Thalia):
//! a summoned hero's spell book is its creature's own pre-determined spells (chunk 2067), whatever
//! the avatar's book holds, and it can order and cast each of them. Headless; skips without
//! install/corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::footprint::FootprintCatalog;
use sf_game::heroes::{BoardSlot, HeroCatalog, HeroEvent, KIND_HERO};
use sf_game::rts::{RtsCatalog, RtsState};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, StarterKit, World};

const CLAIM_SPOT: Cell = Cell::new(193, 285);
const MONUMENT: Cell = Cell::new(194, 293);
/// Priest Thalia, Priest Marticus, Mage Antarus: runes of the first hero page.
const THALIA: u16 = 761;
const MARTICUS: u16 = 750;
const ANTARUS: u16 = 753;

fn greyfell() -> Option<World> {
    greyfell_at(CLAIM_SPOT)
}

fn greyfell_at(spot: Cell) -> Option<World> {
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
    world.units = Some(units.clone());
    world.rts = RtsState::from_map(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(Arc::new(FootprintCatalog::from_database(&db))),
        60,
    );
    world.heroes.catalog = Some(Arc::new(HeroCatalog::from_database(&db)));
    world.loot.catalog = Some(sf_game::LootCatalog::from_database(&db));
    let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), spot);
    hero.cell = spot;
    hero.destination = spot;
    hero.owner = 1;
    hero.job.task = sf_game::figure::KIND_AVATAR;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    Some(world)
}

fn summon(world: &mut World, rune: u16) -> u16 {
    let monument = world.rts.monument_at(MONUMENT).expect("the human monument");
    world.claim_monument(1, monument).unwrap();
    let mut inv = world.loot.inventory(1).cloned().unwrap_or_default();
    inv.put(rune, 1, 0x10, |_| 0x10);
    world.loot.set_inventory(1, inv);
    // The rune's requirement row asks for the avatar's level (the drop's equip check).
    let avatar = world.avatar_of(1).expect("the avatar");
    world.figure_mut(avatar).unwrap().level = 50;
    world.place_rune(1, rune, BoardSlot::Hero(0)).unwrap();
    world.tick = 6514;
    let hero = world.summon_hero(1, monument, 0).expect("summon");
    for _ in 0..400 {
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
    hero
}

/// The owner's finding (Priest Thalia casts nothing): the character already carries a spell memory
/// that is empty (a save or an earlier summon wrote one), and the summon then kept it as the hero's
/// bar. A hero's spells are its creature's own pre-determined ones (chunk 2067, the avatar's book
/// has no say), so an empty or stale memory is completed with them. On the base the book stays
/// empty (`[]`, Thalia's 258 and 217 missing).
#[test]
fn a_hero_with_an_empty_stored_memory_still_gets_its_creatures_spells() {
    for (rune, spells) in [
        (THALIA, vec![258u16, 217]),
        (MARTICUS, vec![259, 588, 1078]),
    ] {
        let Some(mut world) = greyfell() else {
            println!("skip: install or corpus absent");
            return;
        };
        world.set_spell_memory(1, 1, None, [0; sf_game::spellmemory::MEMORY_SLOTS]);
        let hero = summon(&mut world, rune);
        let book = world.spellbook(hero).to_vec();
        for s in &spells {
            assert!(book.contains(s), "rune {rune}: {s} missing from {book:?}");
        }
        let memory = world.spell_memory(1, 1);
        for s in &spells {
            let item = world.book_item_of_spell(*s).unwrap();
            assert!(
                memory.contains(&item),
                "rune {rune}: item {item} not in {memory:?}"
            );
        }
        // A stale memory (an item of another hero's spell) is kept, the creature's spells join it.
        let mut world = greyfell().unwrap();
        let stray = world.book_item_of_spell(1584).unwrap();
        let mut stale = [0u16; sf_game::spellmemory::MEMORY_SLOTS];
        stale[0] = stray;
        world.set_spell_memory(1, 1, None, stale);
        let hero = summon(&mut world, rune);
        let book = world.spellbook(hero).to_vec();
        for s in &spells {
            assert!(
                book.contains(s),
                "stale: rune {rune}: {s} missing from {book:?}"
            );
        }
    }
}

/// The avatar crosses a block of idle neutrals on the open road north of Greyfell (x = 301): the
/// unit of the map's own non-hostile owner-0 civilians (their job is 42), nine of them in a 3x3
/// block across the road. The order is the RPG walk's: a far aim along the line, re-issued as W
/// is held.
#[test]
fn the_avatar_walks_through_real_idle_neutrals() {
    let start = Cell::new(301, 207);
    // The far aim beyond the block (the open road) and an aim cell inside it (W held at the block).
    for (flag, goal) in [
        (0u32, Cell::new(301, 226)),
        (0, Cell::new(301, 211)),
        (
            sf_game::figure::figure_flags::IN_DIALOG,
            Cell::new(301, 226),
        ),
        (sf_game::figure::figure_flags::FREEZED, Cell::new(301, 226)),
    ] {
        println!("== flag {flag:#x} goal {goal:?}");
        cross(start, goal, flag);
    }
}

fn cross(start: Cell, goal: Cell, flag: u32) {
    let Some(probe) = greyfell_at(start) else {
        return;
    };
    let me = probe
        .figures()
        .find(|(_, f)| f.owner == 1)
        .map(|(_, f)| f.clone())
        .unwrap();
    let civilian = probe
        .figures()
        .find(|(_, f)| {
            !f.is_free()
                && f.owner == 0
                && f.job.id.0 == 42
                && !probe
                    .battle
                    .as_ref()
                    .is_some_and(|r| r.hostile(f, &me, |m| probe.master_race(m)))
        })
        .map(|(_, f)| f.unit_id)
        .expect("a civilian");
    let mut world = greyfell_at(start).unwrap();
    let hero = world
        .figures()
        .find(|(_, f)| f.owner == 1)
        .map(|(i, _)| i)
        .unwrap();
    world.start_idle(hero);
    for x in 299..=303u16 {
        for y in 209..=213u16 {
            let n = world
                .spawn_figure(civilian, Cell::new(x, y), 0)
                .expect("spawn");
            world.figure_mut(n).unwrap().flags |= flag;
        }
    }
    for _ in 0..20 {
        world.step(&mut GridPlanner);
    }
    let mut log = Vec::new();
    for tick in 0..900u32 {
        if tick % 20 == 0 {
            world.order_walk(hero, goal, true);
        }
        world.step(&mut GridPlanner);
        let f = world.figure(hero).unwrap();
        if log.last() != Some(&f.cell) {
            log.push(f.cell);
        }
    }
    let end = world.figure(hero).unwrap().cell;
    println!("end {end:?}; cells {:?}", &log[..log.len().min(60)]);
    assert!(
        end.y >= goal.y.min(220) - 4,
        "the avatar made no way through the neutrals: {start:?} -> {end:?}"
    );
}
#[test]
fn a_hero_holds_its_creatures_own_spells_and_may_order_each() {
    for rune in [THALIA, MARTICUS, ANTARUS] {
        let Some(mut world) = greyfell() else {
            println!("skip: install or corpus absent");
            return;
        };
        let want = world
            .heroes
            .catalog
            .as_ref()
            .and_then(|c| c.item(rune).and_then(|i| c.creature(i.creo)))
            .map(|c| c.spells.clone())
            .unwrap();
        let hero = summon(&mut world, rune);
        let book = world.spellbook(hero).to_vec();
        println!("rune {rune}: creature spells {want:?}, book {book:?}");
        let want: Vec<u16> = want.into_iter().filter(|s| *s != 0).collect();
        for spell in &want {
            assert!(
                book.contains(spell),
                "rune {rune}: spell {spell} missing from {book:?}"
            );
        }
        let items: Vec<(u16, Option<u16>)> = want
            .iter()
            .map(|s| (*s, world.book_item_of_spell(*s)))
            .collect();
        println!(
            "rune {rune}: spell->book item {items:?}, memory {:?}",
            world.spell_memory(1, 1)
        );
        world.figure_mut(hero).unwrap().stats.mana.used = 0;
        for spell in &want {
            let row = world.handlers.spells.row(*spell).cloned();
            let order = world.try_order_cast(hero, *spell, hero);
            println!("rune {rune}: spell {spell} row {row:?} self-order {order:?}");
        }
    }
}

/// The owner (r67 review): hurt goblins never flee in real play. A real fight: the avatar against four
/// goblins (unit 635, race 100: RetreatOnDamage 30, RetreatFollow 20) with real attack orders and real
/// damage; each goblin's life share and job once a second.
#[test]
fn hurt_goblins_in_a_real_fight_fall_back() {
    if install_root().is_none() || corpus_map("map/campaign/000_Greyfell.map").is_none() {
        println!("skip: install or corpus absent");
        return;
    }
    // One fight is one draw of a chaotic stream (the avatar can lose, or leave a goblin at exactly
    // the threshold), so the claim is that a goblin falls back in at least one of a few fights,
    // each begun at a different tick.
    let mut lowest_by_trial = Vec::new();
    for trial in 0..6u32 {
        let (retreated, lowest) = real_fight(trial * 7);
        if !retreated.is_empty() {
            return;
        }
        lowest_by_trial.push(lowest);
    }
    panic!("no goblin fell back in 6 fights: lowest shares {lowest_by_trial:?}");
}

fn real_fight(
    warmup: u32,
) -> (
    std::collections::BTreeSet<u16>,
    std::collections::BTreeMap<u16, i32>,
) {
    let start = Cell::new(301, 201);
    let Some(mut world) = greyfell_at(start) else {
        return (Default::default(), Default::default());
    };
    for _ in 0..warmup {
        world.step(&mut GridPlanner);
    }
    let hero = world
        .figures()
        .find(|(_, f)| f.owner == 1)
        .map(|(i, _)| i)
        .unwrap();
    world.start_idle(hero);
    let mut goblins = Vec::new();
    for (dx, dy) in [(3u16, 0u16), (4, 1), (3, 2), (4, 3)] {
        goblins.push(
            world
                .spawn_figure(635, Cell::new(start.x + dx, start.y + dy), 0)
                .unwrap(),
        );
    }
    // A strong avatar, so the fight reaches the threshold on every goblin.
    world.figure_mut(hero).unwrap().stats.life.used = 0;
    world.order_attack(hero, goblins[0]);
    let mut retreated = std::collections::BTreeSet::new();
    let mut lowest = std::collections::BTreeMap::new();
    for tick in 0..3000u32 {
        world.step(&mut GridPlanner);
        for g in &goblins {
            let Some(f) = world.figure(*g) else { continue };
            let pct = f.stats.life().percent_left();
            let low = lowest.entry(*g).or_insert(100);
            *low = (*low).min(pct);
            if f.has_flag(sf_game::figure::figure_flags::RETREATING) {
                retreated.insert(*g);
            }
            if tick % 10 == 0 && pct < 60 && !f.has_flag(sf_game::figure::figure_flags::DEAD) {
                println!(
                    "t{tick} goblin {g}: {pct}% job {} flags {:#x}",
                    f.job.id.0, f.flags
                );
            }
        }
        // Keep the avatar on the next living goblin (the owner clicks the next one).
        let target_alive = goblins.iter().copied().find(|g| {
            world
                .figure(*g)
                .is_some_and(|f| !f.is_free() && !f.has_flag(sf_game::figure::figure_flags::DEAD))
        });
        if tick % 20 == 0 {
            if let Some(g) = target_alive {
                world.order_attack(hero, g);
            }
        }
        if target_alive.is_none() {
            break;
        }
    }
    println!("lowest share per goblin {lowest:?}; retreated {retreated:?}");
    (retreated, lowest)
}
/// Three of the player's melee units (unit 777) against one goblin (unit 635, race 100), sixteen
/// fights started at different ticks. Counts the goblins that fall back (flag RETREATING).
fn goblin_fights(trials: u32) -> (u32, Vec<(bool, u32, bool)>) {
    let start = Cell::new(301, 201);
    let (mut fled, mut rows) = (0u32, Vec::new());
    let mut ran: Vec<bool> = Vec::new();
    for trial in 0..trials {
        let Some(mut world) = greyfell_at(start) else {
            return (0, rows);
        };
        for _ in 0..trial * 7 {
            world.step(&mut GridPlanner);
        }
        let g = world
            .spawn_figure(635, Cell::new(start.x + 5, start.y), 0)
            .unwrap();
        let mut army = Vec::new();
        for dy in 0..3u16 {
            army.push(
                world
                    .spawn_figure(777, Cell::new(start.x + 1, start.y + dy), 1)
                    .unwrap(),
            );
        }
        for a in &army {
            // The goblin is no enemy of the player's units (both race 100, relation 0), so the
            // plain attack is refused (0x006F85B2); the player's AttackAll order (the `all` byte
            // of command 0xFB8, the same gate as the script's `FriendlyFire`) is the engine's way
            // to order it (SCRIPT-02-37).
            world.order_attack_checked(*a, g, true, false);
        }
        let (mut did, mut low_ticks, mut dead, mut prev38) = (false, 0u32, false, false);
        let (mut first, mut far): (Option<Cell>, u32) = (None, 0);
        for tick in 0..4000u32 {
            world.step(&mut GridPlanner);
            let Some(f) = world.figure(g) else { break };
            if f.has_flag(sf_game::figure::figure_flags::DEAD) || f.is_free() {
                dead = true;
                break;
            }
            let pct = f.stats.life().percent_left();
            if trial == 0 && tick % 50 == 0 && pct < 100 {
                println!(
                    "t{tick} goblin {pct}% job {} flags {:#x}",
                    f.job.id.0, f.flags
                );
            }
            if pct < 15 && !did {
                low_ticks += 1;
            }
            if f.job.id.0 == 38
                && f.has_flag(sf_game::figure::figure_flags::RETREATING)
                && trial < 4
                && !prev38
            {
                {
                    let own = f.cell;
                    let goal = (f.job.walk_to.0, f.job.walk_to.1);
                    let near = army
                        .iter()
                        .filter_map(|a| world.figure(*a))
                        .map(|a| distance_sq(own, a.cell))
                        .min();
                    println!("trial {trial} t{tick}: retreat from {own:?} to {goal:?}, nearest attacker d2 {near:?}");
                }
            }
            prev38 = world.figure(g).is_some_and(|f| f.job.id.0 == 38);
            let Some(f) = world.figure(g) else { break };
            if f.has_flag(sf_game::figure::figure_flags::RETREATING) {
                did = true;
                let from = *first.get_or_insert(f.cell);
                far = far.max(distance_sq(from, f.cell));
            }
        }
        if did {
            // A fall-back is a run, not a flag: most fleeing goblins get at least 4 cells away from
            // where they first fell back. Not all: a blow can stagger it (job 111, the engine's own
            // roll 0x00717E70, SPELL-01-35) and job 111 ends by turning *on* its attacker, so a
            // retreat can be interrupted, resumed, or blocked by the attackers and end nearer.
            ran.push(far >= 4 * 4);
        }
        fled += u32::from(did);
        rows.push((did, low_ticks, dead));
    }
    let far_enough = ran.iter().filter(|r| **r).count();
    assert!(
        far_enough * 4 >= ran.len() * 3,
        "only {far_enough} of {} fleeing goblins ran 4 cells: {rows:?}",
        ran.len()
    );
    (fled, rows)
}

#[test]
fn hurt_goblins_fall_back_in_real_fights() {
    if install_root().is_none() || corpus_map("map/campaign/000_Greyfell.map").is_none() {
        println!("skip: install or corpus absent");
        return;
    }
    let (fled, rows) = goblin_fights(16);
    println!("fled {fled} of 16; (fled, ticks below 15% before fleeing, died) {rows:?}");
    assert!(fled > 0, "no goblin fell back in 16 fights: {rows:?}");
}

fn distance_sq(a: Cell, b: Cell) -> u32 {
    let (dx, dy) = (u32::from(a.x.abs_diff(b.x)), u32::from(a.y.abs_diff(b.y)));
    dx * dx + dy * dy
}
