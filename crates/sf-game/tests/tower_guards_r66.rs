// SPDX-License-Identifier: GPL-3.0-or-later
//! The map's towers and the figures beside them (r66 rts-r66; owner: "crossbow shooters on towers
//! move, all human towers").
//!
//! Greyfell's two crossbow towers (kind 13 at 68,143 and 68,153) are placed complete by the map.
//! The engine gives each such tower its shooter from the first tick (unit 833, job 142; trace
//! T-001: the start save holds two tower crews, RTS-01-40). `World::init_rts` made them **before**
//! it inserted the building records, so a tower loaded from the map had no crew at all - nothing
//! stood on the tower, and the only figures a player saw by the towers were the map's own guards
//! (unit 482, NPC 3260, and unit 477) standing on the ground. Base value: `tower_crew` read
//! `None` for both towers.
//!
//! Those guards are ordinary map figures of owner 0: with the tower crews in place they idle where
//! the map put them for two minutes of game time (no job but 42), so nothing in the sim moves
//! them; a walk seen in the window comes from outside the sim (a script, or the fixture that
//! warps the hero next to them).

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
use sf_game::rts::RtsCatalog;
use sf_game::units::UnitCatalog;
use sf_game::{BattleRules, GridPlanner, World};

/// Greyfell as the app builds it: figures, the map's building table, then the RTS state.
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
    Some(world)
}

#[test]
fn every_tower_the_map_places_has_its_shooter_from_the_first_tick() {
    let Some(world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let towers: Vec<u16> = world
        .rts
        .records
        .iter()
        .filter(|(_, r)| r.kind == 13)
        .map(|(i, _)| *i)
        .collect();
    assert_eq!(towers.len(), 2, "Greyfell's two crossbow towers");
    for tower in towers {
        let crew = world
            .tower_crew(tower)
            .unwrap_or_else(|| panic!("tower {tower} has no shooter"));
        let f = world.figure(crew).unwrap();
        assert_eq!(f.unit_id, 833, "the crossbow tower's shooter");
        assert_eq!(f.job.id.0, 142, "the shooter's tower job");
        assert!(f.has_flag(figure_flags::TOWER));
    }
}

#[test]
fn the_map_guards_beside_the_towers_stay_where_the_map_put_them() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let guards: Vec<(u16, sf_game::Cell)> = world
        .figures()
        .filter(|(_, f)| {
            (f.unit_id == 477 || f.unit_id == 482)
                && f.cell.x.abs_diff(70) <= 8
                && f.cell.y.abs_diff(148) <= 8
        })
        .map(|(i, f)| (i, f.cell))
        .collect();
    assert_eq!(guards.len(), 2);
    for _ in 0..1200 {
        world.step(&mut GridPlanner);
        for (i, cell) in &guards {
            let f = world.figure(*i).unwrap();
            assert_eq!(f.cell, *cell, "figure {i} stays at its placement");
            assert_eq!(f.job.id.0, 42, "figure {i} idles");
        }
    }
}

/// The owner's report (2026-11-15): invisible entities on the towers moved and shot. Both map
/// towers and one the player builds each get a hostile wolf six cells away; for 1200 ticks the
/// crews fire at it (a wolf is hurt, then replaced when it dies) and no crew's cell ever leaves its
/// tower's.
#[test]
fn the_tower_crews_stay_on_their_towers_while_they_shoot() {
    let Some(mut world) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let units = world.units.clone().unwrap();
    let stock = world.rts.stocks.get_mut(1);
    for g in 0..8u8 {
        stock.add(sf_game::rts::goods::side_of_race(1), g, 100_000);
    }
    let built = world
        .place_building(1, 13, sf_game::Cell::new(180, 286), 0, &[])
        .unwrap();
    world.complete_building(built);
    let mut towers: Vec<u16> = world
        .rts
        .records
        .iter()
        .filter(|(_, r)| r.kind == 13)
        .map(|(i, _)| *i)
        .collect();
    towers.sort_unstable();
    assert_eq!(towers.len(), 3, "two map towers and the built one");
    let spots: Vec<(u16, sf_game::Cell, u16)> = towers
        .iter()
        .map(|t| {
            let cell = world.rts.records[t].cell;
            let crew = world.tower_crew(*t).expect("every tower has its crew");
            (*t, cell, crew)
        })
        .collect();
    let mut wolves = Vec::new();
    for (_, cell, _) in &spots {
        let at = sf_game::Cell::new(cell.x + 6, cell.y);
        let wolf = units.build_figure(750, at, 0, 0).unwrap();
        let slot = world.free_slot().unwrap();
        world.insert(slot, wolf);
        wolves.push((slot, world.figure(slot).unwrap().stats.life.used));
    }
    let mut shot = 0;
    for _ in 0..1200 {
        world.step(&mut GridPlanner);
        for (tower, cell, crew) in &spots {
            let f = world.figure(*crew).unwrap();
            assert_eq!(f.cell, *cell, "tower {tower}'s crew stays on its tower");
            assert!(f.has_flag(figure_flags::TOWER));
        }
        shot = wolves
            .iter()
            .filter(|(w, was)| world.figure(*w).is_none_or(|f| f.stats.life.used != *was))
            .count()
            .max(shot);
    }
    assert!(shot >= 1, "a crew shot at a wolf in reach");
}
