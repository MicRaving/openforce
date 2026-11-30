// SPDX-License-Identifier: GPL-3.0-or-later
//! A figure standing on a building's site does not refuse the placement (RTS-01-91, O-F11): the
//! engine's footprint test 0x006D7D30 reads the cells' flags and the objects around the anchor
//! and never looks for a figure. The figure under the new building walks out of it. Corpus
//! test: skips without the install.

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
use sf_game::rts::{RtsCatalog, RtsState};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, StarterKit, World};

fn greyfell() -> Option<(World, u16)> {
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
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    world.clear_figures();
    world.rts = RtsState::from_map(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(Arc::new(FootprintCatalog::from_database(&db))),
        60,
    );
    world.rts.dev_ignore_requirements.insert(1);
    let at = Cell::new(193, 285);
    let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), at);
    hero.cell = at;
    hero.destination = at;
    hero.owner = 1;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    Some((world, slot))
}

/// A site that the ground allows, with the hero put on its anchor.
fn site_under_hero(world: &mut World, hero: u16, kind: u8) -> Cell {
    for r in 6..40u16 {
        for dy in 0..=2 * r {
            for dx in 0..=2 * r {
                let at = Cell::new(193 + dx - r, 285 + dy - r);
                if world.site_terrain_blocker(kind, at, 0).is_none() {
                    let f = world.figure_mut(hero).unwrap();
                    f.cell = at;
                    f.destination = at;
                    return at;
                }
            }
        }
    }
    panic!("no site for {kind}");
}

#[test]
fn a_building_is_placed_over_a_figure_and_the_figure_walks_out() {
    let Some((mut world, hero)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    // The data's own kinds: a small one, a large one.
    for kind in [8u8, 2] {
        let def = world.rts.catalog.as_ref().unwrap().buildings[&kind].clone();
        for (g, n) in &def.cost {
            world.rts.stocks.get_mut(1).add(
                sf_game::rts::goods::side_of_race(def.race),
                *g,
                u32::from(*n),
            );
        }
        let at = site_under_hero(&mut world, hero, kind);
        assert!(
            world.site_free(kind, at, 0),
            "type {kind} at {at:?}: a figure does not refuse"
        );
        let b = world.place_building(1, kind, at, 0, &[]).unwrap();
        world.complete_building(b);
        let away = Cell::new(at.x + 12, at.y + 12);
        world.order_walk(hero, away, false);
        for _ in 0..600 {
            world.step(&mut GridPlanner);
        }
        let f = world.figure(hero).unwrap();
        let (moved, cell) = (f.cell != at, f.cell);
        assert!(
            moved,
            "type {kind}: the figure under the building left it (now at {cell:?})"
        );
    }
}

/// RTS-01-92: at the add the figure under the footprint is already on open ground of its own
/// walk sector (a sector of 0 would leave it unable to be employed or to walk), while a corpse
/// on the footprint stays where it fell.
#[test]
fn the_figure_under_a_new_footprint_is_moved_out_at_the_add_and_a_corpse_is_not() {
    use sf_game::figure::figure_flags::DEAD;
    let Some((mut world, hero)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let kind = 8u8;
    let def = world.rts.catalog.as_ref().unwrap().buildings[&kind].clone();
    for (g, n) in &def.cost {
        world.rts.stocks.get_mut(1).add(
            sf_game::rts::goods::side_of_race(def.race),
            *g,
            u32::from(*n),
        );
    }
    let at = site_under_hero(&mut world, hero, kind);
    let sector = world.grid.sector(at);
    let mut corpse = world.figure(hero).unwrap().clone();
    corpse.flags |= DEAD;
    let slot = world.free_slot().unwrap();
    world.insert(slot, corpse);
    let b = world.place_building(1, kind, at, 0, &[]).unwrap();
    let covered: Vec<Cell> = world
        .building_cells(kind, 0)
        .into_iter()
        .map(|(dx, dy, _)| {
            Cell::new(
                u16::try_from(i32::from(at.x) + dx).unwrap(),
                u16::try_from(i32::from(at.y) + dy).unwrap(),
            )
        })
        .collect();
    let f = world.figure(hero).unwrap();
    assert!(
        !covered.contains(&f.cell),
        "the hero is still under building {b} at {:?}",
        f.cell
    );
    assert_eq!(f.destination, f.cell);
    assert_eq!(world.grid.sector(f.cell), sector, "same walk sector");
    assert_ne!(world.figure(slot).unwrap().cell, f.cell);
    assert_eq!(world.figure(slot).unwrap().cell, at, "the corpse stays");
}
