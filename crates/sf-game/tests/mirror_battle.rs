// SPDX-License-Identifier: GPL-3.0-or-later
//! A mirrored battle in numbers (SPELL-01-35): archers and mages against swordsmen on open ground,
//! twenty seeds, both ways round. It prints how the fights end, so that the same file run on an
//! older commit shows what a change of the combat rules does to them; it uses only calls both
//! have. Run it with `--ignored --nocapture`.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{install_root, job_table};
use sf_game::units::UnitCatalog;
use sf_game::{BattleRules, Cell, GameRng, GridPlanner, JobId, MapGrid, World};

const BOWMAN: u16 = 1402;
const SWORDSMAN: u16 = 1403;
const MAGE: u16 = 143;
/// Five minutes of game time.
const LIMIT: u32 = 3000;

struct Outcome {
    /// The survivors of the shooters' side and of the blades' side.
    left: [usize; 2],
    ticks: u32,
    /// Entries into the stagger, by archers, mages and swordsmen.
    staggers: [u32; 3],
}

/// `shooters` (owner, west cells) against as many swordsmen of the other owner.
fn fight(world: &mut World, mirrored: bool) -> Outcome {
    let (west, east) = (Cell::new(26, 32), Cell::new(38, 32));
    let (ranged_at, blades_at) = if mirrored { (east, west) } else { (west, east) };
    let mut side: Vec<(u16, usize)> = Vec::new();
    for i in 0..8u16 {
        let unit = if i % 2 == 0 { BOWMAN } else { MAGE };
        let at = |c: Cell| Cell::new(c.x, c.y - 4 + i);
        for (unit, cell, owner, s) in [
            (unit, at(ranged_at), 1, 0),
            (SWORDSMAN, at(blades_at), 2, 1),
        ] {
            side.push((world.spawn_figure(unit, cell, owner).unwrap(), s));
        }
    }
    let alive = |world: &World, s: usize| {
        side.iter()
            .filter(|(f, of)| {
                *of == s
                    && world.figure(*f).is_some_and(|g| {
                        !g.is_free() && !g.has_flag(sf_game::figure::figure_flags::DEAD)
                    })
            })
            .count()
    };
    let mut staggers = [0; 3];
    let mut before = vec![JobId::NONE; side.len()];
    let mut ticks = 0;
    while ticks < LIMIT && alive(world, 0) > 0 && alive(world, 1) > 0 {
        world.step(&mut GridPlanner);
        world.take_events();
        ticks += 1;
        for (i, (f, _)) in side.iter().enumerate() {
            let Some(g) = world.figure(*f) else { continue };
            if g.job.id == JobId::CRITICAL_HIT && before[i] != JobId::CRITICAL_HIT {
                staggers[match g.unit_id {
                    BOWMAN => 0,
                    MAGE => 1,
                    _ => 2,
                }] += 1;
            }
            before[i] = g.job.id;
        }
    }
    Outcome {
        left: [alive(world, 0), alive(world, 1)],
        ticks,
        staggers,
    }
}

#[test]
#[ignore = "heavy: a measurement, forty battles, about a minute"]
fn archers_and_mages_against_swordsmen_in_numbers() {
    let Some(install) = install_root() else {
        println!("skip: no install");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = Arc::new(UnitCatalog::from_database(&db));
    let mut wins = [0u32; 3];
    let mut left = [0usize; 2];
    let mut staggers = [0u32; 3];
    let mut ticks = 0;
    for seed in 0..20u16 {
        for mirrored in [false, true] {
            let mut world = World::new(MapGrid::flat(64), job_table(&install));
            world.set_battle_rules(BattleRules::from_database(&db));
            world.units = Some(units.clone());
            world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
            world.enable_creature_ai();
            world.rng = GameRng::from_words(100 + seed, 41_618, 46_634);
            let o = fight(&mut world, mirrored);
            wins[match o.left {
                [_, 0] => 0,
                [0, _] => 1,
                _ => 2,
            }] += 1;
            for (acc, got) in left.iter_mut().zip(o.left.iter()) {
                *acc += *got;
            }
            for (acc, got) in staggers.iter_mut().zip(o.staggers.iter()) {
                *acc += *got;
            }
            ticks += o.ticks;
        }
    }
    println!(
        "40 battles: archers and mages won {}, swordsmen won {}, undecided {}; survivors per battle \
         {:.1} and {:.1} of 8; {} ticks per battle; staggers of archers {}, mages {}, swordsmen {}",
        wins[0],
        wins[1],
        wins[2],
        left[0] as f32 / 40.0,
        left[1] as f32 / 40.0,
        ticks / 40,
        staggers[0],
        staggers[1],
        staggers[2]
    );
}
