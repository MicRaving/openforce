// SPDX-License-Identifier: GPL-3.0-or-later
//! A tower's shooter never leaves its tower (r68 tower-r68; the owner's row "crossbow tower
//! shooters MUST be immobile", RTS-01-13/40).
//!
//! The engine makes the shooter immobile through its flag 0x20000 (`TOWER`, set by the shooter's
//! creation 0x006D9290 together with task 28 and job 142): the battle's stand-down dispatches such
//! a figure at once instead of walking it home (0x006F471A -> 0x006FED30), the retreat decision
//! skips it (0x00762726, gate `+0x3F3C`), the AI rebuild after a load leaves it out of every clan
//! (0x00677AD0), the UI never selects it, and its job 142 is neither a walking nor a swappable job
//! (0x006E3B00, 0x006E3D30), so no walker pushes it aside. Ours: `Figure::is_immobile` and the
//! guards that read it (`docs/spec/RTS-01.md`, "The shooter never moves").
//!
//! This test is the busy case the earlier pins missed: a built crossbow tower with enemies at
//! every distance (adjacent included, so the shooter's target leaves its reach and comes back),
//! the creature AI running, the player's soldiers given group walks, follows, formations and
//! stops that name the shooter too (a box that slipped over it), and soldiers walking straight
//! through the tower's cell. For 6000 ticks (five minutes of game time) the shooter's cell must
//! never change and it must keep the TOWER flag.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::commands::Command;
use sf_game::figure::figure_flags;
use sf_game::footprint::FootprintCatalog;
use sf_game::job::{job_flags, JobId, JobTarget};
use sf_game::orders::{Order, OrderMode};
use sf_game::rts::RtsCatalog;
use sf_game::units::UnitCatalog;
use sf_game::{BattleRules, Cell, GridPlanner, World};

const TOWER_AT: Cell = Cell::new(180, 286);
const PLAYER: u16 = 1;
/// A wolf (hostile to the player's humans).
const WOLF: u16 = 750;
/// A goblin (a race hostile to the human tower's).
const GOBLIN: u16 = 161;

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
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    world.set_battle_rules(BattleRules::from_database(&db));
    world.units = Some(units.clone());
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.init_rts(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(Arc::new(FootprintCatalog::from_database(&db))),
    );
    world.populate_from_map(&doc, &units);
    world.enable_creature_ai();
    Some(world)
}

fn spawn_near(world: &mut World, unit: u16, at: Cell, owner: u16) -> Option<u16> {
    let cell = world.spawn_cell(at, &[])?;
    let slot = world.spawn_figure(unit, cell, owner)?;
    if owner == 0 {
        world.assign_ai_clan(slot);
    }
    Some(slot)
}

fn offset(c: Cell, dx: i32, dy: i32) -> Cell {
    Cell::new(
        (i32::from(c.x) + dx).max(0) as u16,
        (i32::from(c.y) + dy).max(0) as u16,
    )
}

/// A goblin of the player's own (unit 161, a race hostile to the human tower's) stands beside
/// its player's crossbow tower for 3000 ticks and never hits it; the same goblins without an
/// owner (owner 0, the monsters) do raze it, so the guard is the owner's and not a blanket
/// one. Base (8c97c210): the player's goblins attacked the tower (0x006DA2C0's race fallback)
/// and it fell within 30 s in the window (scenario run, tower_immobile_r68).
#[test]
fn a_players_own_figures_never_attack_its_buildings() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let stock = world.rts.stocks.get_mut(PLAYER);
    for g in 0..8u8 {
        stock.add(sf_game::rts::goods::side_of_race(1), g, 100_000);
    }
    let tower = world.place_building(PLAYER, 13, TOWER_AT, 0, &[]).unwrap();
    world.complete_building(tower);
    let full = world.rts.records[&tower].health;
    let goblins: Vec<u16> = (0..6)
        .filter_map(|i| spawn_near(&mut world, GOBLIN, offset(TOWER_AT, -3 + i, 4), PLAYER))
        .collect();
    assert!(goblins.len() >= 4);
    for tick in 0..3000u32 {
        world.step(&mut GridPlanner);
        let r = &world.rts.records[&tower];
        assert_eq!(
            r.health, full,
            "tick {tick}: the player's own goblins hit its tower"
        );
        for g in &goblins {
            let f = world.figure(*g).unwrap();
            assert!(
                !(f.job.target.kind == 2 && f.job.target.index == tower),
                "tick {tick}: goblin {g} goes for its own player's tower (job {})",
                f.job.id.0
            );
        }
    }
    // The control: monsters of the same race do attack it.
    for i in 0..6 {
        spawn_near(&mut world, GOBLIN, offset(TOWER_AT, 3 - i, -2), 0);
    }
    let mut hit = false;
    for _ in 0..3000 {
        world.step(&mut GridPlanner);
        if world
            .rts
            .records
            .get(&tower)
            .is_none_or(|r| r.health < full)
        {
            hit = true;
            break;
        }
    }
    assert!(hit, "unowned goblins still attack the player's tower");
}

/// RTS-01-121 (owner 2026-11-30, "Allow for forced orders only"): the attack-anything byte
/// (Alt, command `0xFB8`'s third) is the way past the listed deviation. A forced order walks a
/// figure onto a building of its **own player** and of an **ally** (the same clan byte) and the
/// blows take its life down, as the engine's kind-2 arm and swing do (0x006F85B2, 0x006E0B00).
/// Without the byte the order is refused and a swing that somehow stands refuses the blow too.
#[test]
fn a_forced_order_damages_an_own_and_an_allied_building() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let stock = world.rts.stocks.get_mut(PLAYER);
    for g in 0..8u8 {
        stock.add(sf_game::rts::goods::side_of_race(1), g, 100_000);
    }
    // The ally's building is given from the map, so only the player's stock is needed.
    // The player's own tower; the ally's building is the map's nearest standing neutral one,
    // given to owner 2 (the fixture's ally) - the camp around the tower has no free footprint
    // for a second tower.
    let own = world.place_building(PLAYER, 13, TOWER_AT, 0, &[]).unwrap();
    world.complete_building(own);
    let ally = world
        .rts
        .records
        .iter()
        .filter(|(i, r)| **i != own && r.owner == 0 && r.health > 0)
        .min_by_key(|(_, r)| sf_game::path::heuristic(r.cell, TOWER_AT))
        .map(|(i, _)| *i)
        .expect("a neutral map building");
    if let Some(rec) = world.rts.records.get_mut(&ally) {
        rec.owner = 2;
    }
    world.set_clan(2, 1);
    let full = world.rts.records[&own].health;
    let ally_full = world.rts.records[&ally].health;
    let ally_cell = world.rts.records[&ally].cell;
    // The player's goblin beside its own tower: a race hostile to the tower's, owned by the
    // player. Unforced, the order is refused (the deviation).
    let goblin = spawn_near(&mut world, GOBLIN, offset(TOWER_AT, -3, 3), PLAYER).unwrap();
    // A second goblin, forced onto the ally's building by the player's own figure. The ally
    // building takes the goblin's race so the unforced order is refused by the race relation
    // (the engine's 0x006DA2C0: a team-mate's building of a hostile race is a plain target,
    // MP-02-02; this test's guard is the forced byte on a friendly-race ally building).
    let goblin_race = world.figure(goblin).unwrap().race;
    if let Some(rec) = world.rts.records.get_mut(&ally) {
        rec.race = goblin_race;
    }
    assert!(
        !world.order_attack_building(goblin, own),
        "an unforced order on an own building stays refused"
    );
    assert!(world.issue(
        goblin,
        Order::AttackBuilding {
            building: own,
            all: true,
        },
        OrderMode::Now,
    ));
    let next = world.figure(goblin).unwrap().next_job;
    assert_eq!(next.id, JobId::WALK_TO_ATTACK_BUILDING);
    assert!(
        next.flags & job_flags::ATTACK_ANYTHING != 0,
        "the order's byte is on the record"
    );
    // A second goblin, forced onto the ally's building by the player's own figure.
    let ally_attacker = spawn_near(&mut world, GOBLIN, offset(ally_cell, -3, 3), PLAYER).unwrap();
    assert!(
        !world.order_attack_building(ally_attacker, ally),
        "an unforced order on an ally's building stays refused too"
    );
    assert!(world.issue(
        ally_attacker,
        Order::AttackBuilding {
            building: ally,
            all: true,
        },
        OrderMode::Now,
    ));
    let mut own_hit = false;
    let mut ally_hit = false;
    for _ in 0..900 {
        world.step(&mut GridPlanner);
        own_hit |= world.rts.records[&own].health < full;
        ally_hit |= world.rts.records[&ally].health < ally_full;
        if own_hit && ally_hit {
            break;
        }
    }
    assert!(own_hit, "the forced blows took the own tower's life");
    assert!(ally_hit, "and the ally's");
    // The byte never spreads: a fighter that re-picks on its own gains it from no one. The two
    // forced attackers stand down first (their blows would keep landing on the own tower), then a
    // third goblin of the player's stands beside it with no order and never hurts it.
    world.order_stop(goblin);
    world.order_stop(ally_attacker);
    for _ in 0..10 {
        world.step(&mut GridPlanner);
    }
    let idle = spawn_near(&mut world, GOBLIN, offset(TOWER_AT, 3, 3), PLAYER).unwrap();
    let before = world.rts.records[&own].health;
    for _ in 0..600 {
        world.step(&mut GridPlanner);
        let f = world.figure(idle).unwrap();
        assert!(
            f.job.flags & job_flags::ATTACK_ANYTHING == 0,
            "an auto fight carries no order byte"
        );
    }
    assert_eq!(
        world.rts.records[&own].health, before,
        "its own building took no blow"
    );
}

/// The blow's own guard (RTS-01-121): a job 40 aimed at an own building **without** the order's
/// byte takes no life, even though the swing job itself stands (a stray or a save from another
/// path must not raze the side's buildings). The same job with the byte does.
#[test]
fn the_building_swing_without_the_byte_is_refused() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let stock = world.rts.stocks.get_mut(PLAYER);
    for g in 0..8u8 {
        stock.add(sf_game::rts::goods::side_of_race(1), g, 100_000);
    }
    let tower = world.place_building(PLAYER, 13, TOWER_AT, 0, &[]).unwrap();
    world.complete_building(tower);
    // The two swing fixtures: the same figure job, once without and once with the byte.
    let _ = switch_swing(&mut world, offset(TOWER_AT, -2, 2), tower, false);
    let full = world.rts.records[&tower].health;
    for _ in 0..40 {
        world.step(&mut GridPlanner);
    }
    assert_eq!(
        world.rts.records[&tower].health, full,
        "the swing without the byte takes nothing"
    );
    let _ = switch_swing(&mut world, offset(TOWER_AT, 2, 2), tower, true);
    let mut hit = false;
    for _ in 0..40 {
        world.step(&mut GridPlanner);
        hit |= world.rts.records[&tower].health < full;
    }
    assert!(hit, "the same swing with the byte lands");
}

/// Put a figure beside `cell` in job 40 aimed at `building`, with a countdown that swings at
/// once, and set the order's byte on its job as `byte` says. The figure is a spawned goblin of
/// the player's (armed, hostile race) so only the swing's own owner guard decides.
fn switch_swing(world: &mut World, at: Cell, building: u16, byte: bool) -> u16 {
    let cell = world.spawn_cell(at, &[]).expect("a free cell");
    let slot = world.spawn_figure(GOBLIN, cell, PLAYER).expect("a goblin");
    if let Some(f) = world.figure_mut(slot) {
        f.job.id = JobId::HIT_TARGET;
        f.job.flags = job_flags::CHECK_BATTLE | if byte { job_flags::ATTACK_ANYTHING } else { 0 };
        f.job.target = JobTarget {
            kind: 2,
            index: building,
            x: 0,
            y: 0,
        };
        f.countdown = 6;
        f.anim_length = 10;
    }
    slot
}

#[test]
fn the_tower_shooter_never_moves_in_a_busy_battle() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let stock = world.rts.stocks.get_mut(PLAYER);
    for g in 0..8u8 {
        stock.add(sf_game::rts::goods::side_of_race(1), g, 100_000);
    }
    let tower = world.place_building(PLAYER, 13, TOWER_AT, 0, &[]).unwrap();
    world.complete_building(tower);
    let crew = world
        .tower_crew(tower)
        .expect("the built tower has its shooter");
    let home = world.figure(crew).unwrap().cell;
    assert!(world.figure(crew).unwrap().is_immobile());

    // The player's soldiers around the tower: goblins, a race hostile to the tower's, which must
    // still leave their own player's tower alone.
    let soldiers: Vec<u16> = (0..6)
        .filter_map(|i| spawn_near(&mut world, GOBLIN, offset(home, -3 + i, 3), PLAYER))
        .collect();
    assert!(soldiers.len() >= 4, "soldiers spawned: {}", soldiers.len());

    let mut jobs_seen = std::collections::BTreeSet::new();
    let (mut last_job, mut shots) = (0u16, 0u32);
    for tick in 0..6000u32 {
        // Waves of wolves at every distance, adjacent ones included.
        if tick % 600 == 0 {
            for (dx, dy) in [(1, 0), (0, 2), (-2, -1), (4, 4), (8, -3), (13, 0), (18, 5)] {
                spawn_near(&mut world, WOLF, offset(home, dx, dy), 0);
            }
        }
        // The player's orders, the shooter named in each (a box that slipped over the tower).
        if tick % 150 == 20 {
            let mut group = soldiers.clone();
            group.push(crew);
            let to = if (tick / 150) % 2 == 0 {
                offset(home, 12, 6)
            } else {
                offset(home, -10, -6)
            };
            let commands = [
                Command::GroupWalk {
                    group: group.clone(),
                    to,
                    run: tick % 300 == 20,
                },
                Command::Walk {
                    figure: crew,
                    to,
                    run: false,
                },
                Command::Follow {
                    figure: crew,
                    master: Some(soldiers[0]),
                },
                Command::Formation {
                    group: group.clone(),
                    kind: 1,
                },
            ];
            for c in commands {
                let _ = c.apply(&mut world);
            }
        }
        // Soldiers walk straight across the shooter's cell (the crowd swap and the push).
        if tick % 150 == 90 {
            for (i, s) in soldiers.iter().enumerate() {
                let to = offset(home, if i % 2 == 0 { 6 } else { -6 }, 0);
                world.order_walk(*s, to, true);
            }
            let _ = Command::Stop { figure: crew }.apply(&mut world);
        }
        world.step(&mut GridPlanner);
        let f = world.figure(crew).expect("the shooter stays in the world");
        // One shot is one entry into the cast (43); the direct in-band path can run PreCast
        // (103) into it within the same pass, so 103 is not always seen at a tick's end.
        if f.job.id.0 == 43 && last_job != 43 {
            shots += 1;
        }
        last_job = f.job.id.0;
        if jobs_seen.insert(f.job.id.0) {
            println!("tick {tick}: job {} target {:?}", f.job.id.0, f.job.target);
        }
        assert_eq!(
            f.cell, home,
            "tick {tick}: the shooter left its tower (job {:?}, jobs so far {jobs_seen:?})",
            f.job
        );
        assert!(f.has_flag(figure_flags::TOWER), "tick {tick}: flag lost");
        assert!(f.is_immobile());
    }
    println!("the shooter's jobs over the run: {jobs_seen:?}, {shots} shots");
    // Held in place, it still fights: the cast chain runs again and again.
    assert!(shots >= 5, "the shooter kept shooting: {shots} shots");
    assert!(
        world.rts.records.get(&tower).is_some_and(|r| r.health > 0),
        "the tower stood throughout (a fallen tower takes its shooter with it)"
    );
}
