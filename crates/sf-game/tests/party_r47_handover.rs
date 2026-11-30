// SPDX-License-Identifier: GPL-3.0-or-later
//! Round-47 finding 1: Greyfell's Order knights. The map's own record is the truth for their
//! unit and level (T-001's engine record of the same figures), and a figure the scripts hand to
//! the player (`ChangeOwner{Owner = OwnerPlayer}`, `script/p63/n303*.lua`) is a player figure.
//! The stand-down's walk home (0x006F471A) has no ownership test, so a handed-over knight walks
//! back to its **base point** after a fight like any other lone figure; what round 47 saw was
//! the placement cell standing in for that base point (COMBAT-01-40 item 6).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use common::{corpus_map, greyfell_grid, install_root, job_table, replay_ticks};
use sf_game::figure::{figure_flags, Cell, Figure};
use sf_game::units::UnitCatalog;
use sf_game::{BattleOutcome, BattleRules, JobId, JobTable, MapGrid, World};

/// The seven knights' script npc ids (`script/p63/n3031.lua`, `n3074..n3079.lua`).
const KNIGHTS: [u32; 7] = [3031, 3074, 3075, 3076, 3077, 3078, 3079];

/// The engine's own records of the knights at tick 1 of T-001: (npc, unit, level, cell).
fn traced_knights() -> Vec<(u32, u16, u8, Cell)> {
    let mut out = Vec::new();
    replay_ticks("T-001", |view| {
        if view.tick != 1 {
            return;
        }
        for (_, f) in view.changed {
            if KNIGHTS.contains(&f.npc_id) {
                out.push((f.npc_id, f.unit_id, f.level, f.cell));
            }
        }
    });
    out
}

#[test]
fn the_knights_unit_and_level_are_the_maps_own() {
    let (Some(install), Some(grid), Some(map)) = (
        install_root(),
        greyfell_grid(),
        corpus_map("map/campaign/000_Greyfell.map"),
    ) else {
        eprintln!("skipped: install or corpus absent");
        return;
    };
    let traced = traced_knights();
    if traced.is_empty() {
        eprintln!("skipped: trace T-001 absent (OPENFORCE_TRACES)");
        return;
    }
    assert_eq!(traced.len(), 7, "the trace holds all seven knights");
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = UnitCatalog::from_database(&db);
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.populate_from_map(&doc, &catalog);
    for (npc, unit, level, cell) in traced {
        let (_, f) = world
            .figures()
            .find(|(_, f)| f.npc_id == npc)
            .unwrap_or_else(|| panic!("npc {npc} placed"));
        assert_eq!(f.unit_id, unit, "npc {npc}'s unit");
        assert_eq!(f.level, level, "npc {npc}'s level");
        assert_eq!(f.cell, cell, "npc {npc}'s cell");
    }
    // The one that "reads as level 15" is the map's own level-15 Order knight (unit 529), not a
    // misread: T-001 records unit 529, level 15 for npc 3031, and unit 873, level 5 for the six
    // Dawn Knights (unit descriptions "Human Order 15 Knight" / "Human Dawn Knight 5").
    let leader = world
        .figures()
        .find(|(_, f)| f.npc_id == 3031)
        .map(|(_, f)| (f.unit_id, f.level))
        .unwrap();
    assert_eq!(leader, (529, 15));
}

#[test]
fn a_handed_over_unit_walks_back_only_to_its_base_point() {
    let Some(install) = install_root() else {
        eprintln!("skipped: install absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    w.set_battle_rules(BattleRules::from_database(&db));
    let figure = |owner: u16, clan: u8, base: Cell| Figure {
        owner,
        clan,
        race: 148,
        cell: Cell::new(20, 20),
        destination: base,
        flags: figure_flags::GOT_AGGRO,
        job: sf_game::JobRecord {
            id: JobId::WARRIOR_NOTHING,
            flags: sf_game::job::job_flags::CHECK_BATTLE,
            ..sf_game::JobRecord::default()
        },
        ..Figure::default()
    };
    // The stand-down's walk home has no ownership test (0x006F471A; COMBAT-01-40 item 6): a lone
    // figure with a base point walks to it, owner 0 and player-owned alike. Round 47's symptom -
    // a handed-over knight walking back to its post - was the placement cell standing in for the
    // base point, not the ownership: the fight start (0x006FA35B) is what marks it now.
    w.insert(5, figure(0, 0, Cell::new(20, 20)));
    w.insert(9, figure(1, 28, Cell::new(20, 20)));
    assert_eq!(w.battle_check(5), BattleOutcome::StandDown);
    assert_eq!(
        w.figure(5).unwrap().job.id,
        JobId::WALK_TO_BASE_POINT,
        "the neutral walks back to its post"
    );
    assert_eq!(w.battle_check(9), BattleOutcome::StandDown);
    assert_eq!(
        w.figure(9).unwrap().job.id,
        JobId::WALK_TO_BASE_POINT,
        "the player's figure walks to its base point too (0x006F471A has no ownership test)"
    );
    assert!(
        !w.figure(9)
            .unwrap()
            .has_flag(sf_game::figure::figure_flags::GOT_AGGRO),
        "the stand-down clears the fight flag"
    );
    assert_eq!(
        w.figure(9).unwrap().owner,
        1,
        "the knight is the player's after ChangeOwner"
    );
    // A figure whose orders emptied its base point (0x006FA3CE) stands down where it is: no
    // walk home, no walk back to a post the engine never stored.
    w.insert(10, figure(1, 28, Cell::default()));
    let _ = w.battle_check(10);
    assert_ne!(
        w.figure(10).unwrap().job.id,
        JobId::WALK_TO_BASE_POINT,
        "no base point, no walk home"
    );
    assert!(!w
        .figure(10)
        .unwrap()
        .has_flag(sf_game::figure::figure_flags::GOT_AGGRO));
}
