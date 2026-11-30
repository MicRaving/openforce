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
        if f.job.id.0 == 103 && last_job != 103 {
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
