// SPDX-License-Identifier: GPL-3.0-or-later
//! melee44 (owner 2026-12-09): "figures are attacking many buildings still from far away instead
//! of actually making contact with the building on hit". A melee figure that blows a building
//! stands at the building's edge: the gap from its cell to the nearest solid footprint cell is
//! the melee weapon's own reach (COMBAT-01-14), whatever the building's size.
//! Corpus test: skips without the install or the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::footprint::{mask_bits, FootprintCatalog};
use sf_game::job::JobId;
use sf_game::rts::RtsCatalog;
use sf_game::{Cell, Figure, GridPlanner, World};

const PLAYER: u16 = 1;
const ENEMY: u16 = 2;

fn world() -> Option<(World, Arc<FootprintCatalog>)> {
    let install = common::install_root()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = RtsCatalog::from_database(&db);
    let fp = Arc::new(FootprintCatalog::from_database(&db));
    let mut world = World::new(common::greyfell_grid()?, common::job_table(&install));
    world.rts.catalog = Some(Arc::new(catalog));
    world.rts.footprints = Some(fp.clone());
    world.rts.dev_ignore_requirements.insert(ENEMY);
    for race in 0..8u8 {
        let side = sf_game::rts::goods::side_of_race(race);
        for g in 0..40u8 {
            world.rts.stocks.get_mut(ENEMY).add(side, g, 100_000);
        }
    }
    Some((world, fp))
}

fn free_site(world: &World, kind: u8, around: Cell) -> Cell {
    for r in 0..40u16 {
        for dy in 0..=2 * r {
            for dx in 0..=2 * r {
                let at = Cell::new(around.x + dx - r, around.y + dy - r);
                if world.site_free(kind, at, 0) {
                    return at;
                }
            }
        }
    }
    panic!("no site for building {kind}");
}

fn fighter(world: &mut World, cell: Cell, band: (u16, u16)) -> u16 {
    let mut f = Figure {
        owner: PLAYER,
        cell,
        ..Figure::default()
    };
    f.stats.strength.base = 100;
    f.stats.life.base = 5000;
    f.stats.stamina.base = 50;
    f.stats.walk_speed.base = 100;
    f.melee.min_damage = 1;
    f.melee.max_damage = 1;
    f.melee.min_range = band.0;
    f.melee.max_range = band.1;
    f.melee.speed = 100;
    f.job.id = JobId::WARRIOR_NOTHING;
    f.job.flags = sf_game::job::job_flags::CHECK_BATTLE;
    let slot = world.free_slot().unwrap();
    world.insert(slot, f);
    slot
}

/// The gap (Chebyshev, cells) from `cell` to the nearest solid cell of the footprint.
fn gap_to_solid(fp: &FootprintCatalog, kind: u8, anchor: Cell, cell: Cell) -> u16 {
    let mask = fp.buildings[&kind].mask(0);
    mask.cells()
        .filter(|(_, _, b)| b & mask_bits::SOLID != 0)
        .map(|(dx, dy, _)| {
            let x = i32::from(anchor.x) + dx;
            let y = i32::from(anchor.y) + dy;
            let ex = (x - i32::from(cell.x)).unsigned_abs();
            let ey = (y - i32::from(cell.y)).unsigned_abs();
            ex.max(ey) as u16
        })
        .min()
        .unwrap_or(0)
}

#[test]
fn a_melee_figure_blows_a_building_at_its_edge() {
    if world().is_none() {
        eprintln!("skipped: install or corpus absent");
        return;
    }
    let mut report = String::new();
    let mut worst = 0u16;
    for kind in [4u8, 2, 1, 32, 22, 87, 3, 13] {
        for band in [(1u16, 1u16), (1, 2)] {
            let Some((mut world, fp)) = world() else {
                return;
            };
            if !fp.buildings.get(&kind).is_some_and(|s| s.valid) {
                continue;
            }
            let site = free_site(&world, kind, Cell::new(200, 285));
            let b = world
                .place_building(ENEMY, kind, site, 0, &[])
                .expect("place");
            if let Some(r) = world.rts.records.get_mut(&b) {
                r.health = 5000;
                r.life_current_max = 5000;
                r.flags |= sf_game::rts::construction::building_flags::COMPLETE;
            }
            // Three attackers from different sides, so the entries differ.
            let mut attackers = Vec::new();
            for (dx, dy) in [(-14i32, 0i32), (-14, 2), (-14, -2), (14, 3), (0, 14)] {
                let at = Cell::new(
                    (i32::from(site.x) + dx) as u16,
                    (i32::from(site.y) + dy) as u16,
                );
                let a = fighter(&mut world, at, band);
                if world.order_attack_building(a, b) {
                    attackers.push(a);
                }
            }
            let mut planner = GridPlanner;
            let mut started: Vec<Option<Cell>> = vec![None; attackers.len()];
            for _ in 0..1500 {
                world.step(&mut planner);
                for (i, a) in attackers.iter().enumerate() {
                    if started[i].is_none() {
                        if let Some(f) = world.figure(*a) {
                            if f.job.id == JobId::HIT_TARGET && f.job.target.kind == 2 {
                                started[i] = Some(f.cell);
                            }
                        }
                    }
                }
                if started.iter().all(Option::is_some) {
                    break;
                }
            }
            assert!(
                started.iter().all(Option::is_some),
                "kind {kind}: not every attacker reached its blow: {started:?}"
            );
            for (i, s) in started.iter().enumerate() {
                let gap = s.map(|c| gap_to_solid(&fp, kind, site, c));
                report.push_str(&format!(
                    "kind {kind} band {band:?} attacker {i} blow cell {s:?} gap {gap:?}\n"
                ));
                if let Some(g) = gap {
                    worst = worst.max(g.saturating_sub(1));
                }
            }
        }
    }
    println!("{report}");
    assert_eq!(
        worst, 0,
        "a blow starts beyond the weapon's reach:\n{report}"
    );
}
