// SPDX-License-Identifier: GPL-3.0-or-later
//! The worker in a fight (lane freefix2-final, item 1): the playtest's F3-8 ("workers ordered
//! onto trees walk into the elf base and FIGHT elf units instead of fleeing").
//!
//! The original's rule, read from the engine (`docs/spec/FIG-JOB.md` FIG-JOB-T5, RACE-01-08,
//! COMBAT-01-40):
//! - the battle check's decision (0x0075BB20 -> 0x0075A930) starts the blow (job 40) for an
//!   enemy **in reach**; *out of reach only a figure that may move* runs after it - a warrior
//!   (kind 9..=12, 0x005C1510) whose hate entry sets the may-hunt word, or an ownerless warrior -
//!   "everything else stands down" (0x007607A7); a player's worker (kind 2) keeps its gathering
//!   job;
//! - no player race flees: the `Flee` field (0x0066D6A0) is 0 for races 0..=6 (the creatures'
//!   125-132, 149, 157 carry 100), and `flee_check` (0x0075DD11) runs for an unowned figure only.
//!
//! So a worker that an elf stands next to fights back - that is the game's behaviour, and the
//! playtest's "instead of fleeing" is parity, not a defect. What we must not do is chase.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf_game::battle::{BattleOutcome, BattleRules};
use sf_game::figure::Figure;
use sf_game::job::JobTable;
use sf_game::map::MapGrid;
use sf_game::rts::task;
use sf_game::{Cell, World};

fn install_root() -> Option<PathBuf> {
    let path = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard")
        });
    path.join("pak").is_dir().then_some(path)
}

fn world() -> Option<World> {
    let install = install_root()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let mut world = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    world.set_battle_rules(BattleRules::from_database(&db));
    Some(world)
}

/// The worker: the player's (owner 1) human (race 1) civilian on a gathering job. No base point:
/// a figure that never fought has none (the fight start marks it, 0x006FA35B; COMBAT-01-40).
fn worker(at: Cell) -> Figure {
    let mut f = Figure {
        owner: 1,
        race: 1,
        level: 1,
        cell: at,
        ..Figure::default()
    };
    f.job.task = task::WORKER;
    // A working job runs the battle check (the idle and gathering jobs carry CHECK_BATTLE).
    f.job.flags |= sf_game::job::job_flags::CHECK_BATTLE;
    f
}

fn elf(at: Cell) -> Figure {
    Figure {
        owner: 3,
        race: 3,
        level: 15,
        cell: at,
        destination: at,
        ..Figure::default()
    }
}

/// No player race flees (RACE-01-08: `Flee` 0 for races 0..=6), and `flee_check` refuses an
/// owned figure whatever its race: a worker never runs from a fight.
#[test]
fn a_workers_race_never_flees() {
    let Some(mut w) = world() else {
        println!("skip: install absent");
        return;
    };
    let rules = w.battle.as_ref().expect("the rules");
    for race in 0..=6u8 {
        assert_eq!(
            rules.race(race).map(|r| r.flee),
            Some(0),
            "player race {race} carries no Flee (0x0066D6A0)"
        );
    }
    w.insert(9, worker(Cell::new(20, 20)));
    for n in 0..2u16 {
        let mut e = elf(Cell::new(21 + n, 20));
        e.flags |= sf_game::figure::figure_flags::GOT_AGGRO;
        w.insert(30 + n, e);
    }
    assert!(
        !w.flee_check(9),
        "an owned worker does not run from two enemies (0x0075DD11 tests an unowned figure)"
    );
}

/// Figure 9's look around (0x007635D3), which fills the list of enemies the check reads.
fn look_around(w: &mut World) {
    w.tick = 9;
    w.sight_pass();
    assert_eq!(w.ai.sight.seen_by(9), &[5], "the worker sees the elf");
}

/// An elf out of the worker's reach: the worker stands down and keeps gathering (0x007607A7).
/// The may-move word is 0 - kind 2 is no `bWarrior` (0x005C1510) - and, with no base point, the
/// stand-down starts no walk home, so the gathering job survives (COMBAT-01-40).
#[test]
fn a_worker_does_not_chase_an_enemy_out_of_reach() {
    let Some(mut w) = world() else {
        println!("skip: install absent");
        return;
    };
    w.insert(9, worker(Cell::new(20, 20)));
    // Four cells away: out of the melee band (1..1), inside its sight.
    w.insert(5, elf(Cell::new(24, 20)));
    look_around(&mut w);
    assert_eq!(
        w.battle_check(9),
        BattleOutcome::StandDown,
        "a player's worker does not run after an enemy it cannot reach"
    );
    let f = w.figure(9).expect("the worker");
    assert_eq!(f.job.task, task::WORKER, "the gathering job stays");
    assert_ne!(
        f.job.id,
        sf_game::job::JobId::HUNT_TARGET,
        "no chase (job 39)"
    );
    assert_eq!(
        f.flags & sf_game::figure::figure_flags::GOT_AGGRO,
        0,
        "no fight started"
    );
}

/// The same elf beside the worker: it fights back with job 40 (HitTarget) - the engine's rule for
/// an enemy in reach, and what the playtest saw.
#[test]
fn a_worker_fights_back_what_stands_in_its_reach() {
    let Some(mut w) = world() else {
        println!("skip: install absent");
        return;
    };
    w.insert(9, worker(Cell::new(20, 20)));
    w.insert(5, elf(Cell::new(21, 20)));
    look_around(&mut w);
    assert_eq!(w.battle_check(9), BattleOutcome::Attack(5));
    assert_eq!(
        w.figure(9).expect("the worker").job.id,
        sf_game::job::JobId::HIT_TARGET,
        "job 40 (HitTarget)"
    );
}
