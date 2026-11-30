// SPDX-License-Identifier: GPL-3.0-or-later
//! The battle AI's retreat (AI-01-20) against T-001: every retreat the engine made (the wolf 44,
//! the goblin 68 after the load, and scout 212 twice) is found where the RETREATING flag (0x2000)
//! appears; for each the way back is computed from the engine's records of that tick (the figures
//! before the retreating one as they ended the tick, the rest as they began it) and must be the
//! engine's walk target; the record of the retreat must be job 38 with walking mode 1, pathing
//! mode 1, no job flags, its counter at 1, and the counter must go back to 0 at a calm check.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use common::{greyfell_grid, install_root, job_table, replay_ticks};
use sf_game::figure::figure_flags;
use sf_game::{BattleRules, JobId, World};

#[test]
fn the_engines_retreats_run_where_ours_do() {
    let (Some(grid), Some(install)) = (greyfell_grid(), install_root()) else {
        println!("skip: map, GameData.cff or install absent");
        return;
    };
    let mut world = World::new(grid, job_table(&install));
    let database = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    world.set_battle_rules(BattleRules::from_database(&database));
    let (mut equal, mut records, mut resets) = (0u32, 0u32, 0u32);
    let mut starts: Vec<(u64, u16, sf_game::Cell, sf_game::Cell)> = Vec::new();
    let mut lines = Vec::new();
    let found = replay_ticks("T-001", |view| {
        for (i, now) in view.changed {
            let Some(before) = view.before.get(i) else {
                continue;
            };
            if before.retreat_count == 1 && now.retreat_count == 0 && !now.is_free() {
                assert!(
                    !now.has_flag(figure_flags::GOT_AGGRO | figure_flags::RETREATING),
                    "tick {}: figure {i}'s counter went back while it was not calm",
                    view.tick
                );
                resets += 1;
            }
            let set = now.has_flag(figure_flags::RETREATING)
                && !before.has_flag(figure_flags::RETREATING);
            if !set {
                continue;
            }
            for (o, f) in view.before {
                let done = view.changed.iter().find(|(c, _)| c == o && *o < *i);
                world.insert(*o, done.map_or(f, |(_, f)| f).clone());
            }
            let mut me = before.clone();
            me.hate = now.hate;
            me.flags |= now.flags & figure_flags::AGGROED;
            world.insert(*i, me);
            world.tick = view.tick;
            let ours = world.retreat_goal(*i);
            let engine = sf_game::Cell::new(now.job.walk_to.0, now.job.walk_to.1);
            equal += u32::from(ours == Some(engine));
            starts.push((view.tick, *i, before.cell, engine));
            let shape = now.job.id == JobId::GOTO
                && now.job.walking_mode == 1
                && now.job.pathing_mode == 1
                && now.job.flags == 0
                && now.retreat_count == 1
                && now.has_flag(figure_flags::GOT_AGGRO);
            records += u32::from(shape);
            lines.push(format!(
                "tick {} figure {i} task {}: from {:?}, engine to {:?}, ours {:?}",
                view.tick, before.job.task, before.cell, engine, ours
            ));
        }
    });
    if !found {
        println!("skip: trace T-001 absent");
        return;
    }
    for l in &lines {
        println!("{l}");
    }
    println!(
        "retreats {}: {equal} goals equal, {records} records of the retreat shape, {resets} counters reset",
        starts.len()
    );
    // The engine's four retreat starts in T-001, read from the 0x2000 flag: the goblin scout 212
    // twice before the load, the wolf 44, and the goblin 68 after it.
    let expected = [
        (
            7822u64,
            212u16,
            sf_game::Cell::new(214, 263),
            sf_game::Cell::new(222, 256),
        ),
        (
            7965,
            212,
            sf_game::Cell::new(222, 256),
            sf_game::Cell::new(230, 249),
        ),
        (
            8429,
            44,
            sf_game::Cell::new(198, 285),
            sf_game::Cell::new(202, 279),
        ),
        (
            9915,
            68,
            sf_game::Cell::new(207, 229),
            sf_game::Cell::new(201, 222),
        ),
    ];
    assert_eq!(
        starts, expected,
        "the engine's retreat starts and their walk targets"
    );
    assert_eq!(records, starts.len() as u32);
    assert_eq!(equal, starts.len() as u32);
    assert!(resets >= 1);
}
