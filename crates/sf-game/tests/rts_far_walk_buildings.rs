// SPDX-License-Identifier: GPL-3.0-or-later
//! A long walk across a map in which buildings were placed after the load (L3-8: "a far right
//! click ends no way"): the buildings must change the answer of a walk only where they close a
//! way (RTS-01-65, PATH-01-07). Corpus test: skips without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, install_root, job_table};
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::{RtsCatalog, RtsState};
use sf_game::units::UnitCatalog;
use sf_game::{AvatarChoice, BattleRules, Cell, GridPlanner, MapGrid, StarterKit, World};

fn liannon() -> Option<(World, u16)> {
    on_map("map/campaign/001_liannon.map", None)
}

/// A map without figures but one hero, at `start` or beside the first monument.
fn on_map(name: &str, start: Option<Cell>) -> Option<(World, u16)> {
    let (install, map) = (install_root()?, corpus_map(name)?);
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let fp = FootprintCatalog::from_database(&db);
    let doc = sf_map::MapDocument::load(&map).ok()?;
    let grid = MapGrid::from_map_with(&doc, Some(&fp)).ok()?;
    let units = Arc::new(UnitCatalog::from_database(&db));
    let mut world = World::new(grid, job_table(&install));
    world.set_battle_rules(BattleRules::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    // Alone: no fight ends a walk.
    world.clear_figures();
    world.rts = RtsState::from_map(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(Arc::new(fp)),
        60,
    );
    let monument = world.rts.monuments.values().next()?.cell;
    let beside = (3..12u16)
        .flat_map(|r| (0..=2 * r).map(move |i| (r, i)))
        .map(|(r, i)| Cell::new(monument.x + i - r, monument.y + r))
        .find(|&c| world.grid.passable(c) && world.grid.sector(c) != 0)?;
    let at = start.unwrap_or(beside);
    let mut hero = units.build_avatar(&AvatarChoice::default(), &StarterKit::default(), at);
    hero.cell = at;
    hero.destination = at;
    hero.owner = 1;
    let slot = world.free_slot().unwrap();
    world.insert(slot, hero);
    world.start_idle(slot);
    Some((world, slot))
}

/// The far goals: cells of the hero's sector 40 to 200 cells away, on a coarse raster.
fn goals(world: &World, sector: u16, from: Cell) -> Vec<Cell> {
    let mut out = Vec::new();
    for y in (0..world.grid.size()).step_by(23) {
        for x in (0..world.grid.size()).step_by(23) {
            let c = Cell::new(x, y);
            let d = from.x.abs_diff(x).max(from.y.abs_diff(y));
            if world.grid.sector(c) == sector && world.grid.passable(c) && (40..=200).contains(&d) {
                out.push(c);
            }
        }
    }
    out
}

/// How many of the goals end in the no-way flag when the hero walks there from `from`.
fn no_way_count(world: &mut World, hero: u16, from: Cell, goals: &[Cell]) -> Vec<Cell> {
    let mut failed = Vec::new();
    let mut arrived = 0;
    for &goal in goals {
        if let Some(f) = world.figure_mut(hero) {
            f.cell = from;
            f.destination = from;
            f.flags &= !sf_game::figure::figure_flags::NO_WAY_TO_TARGET;
        }
        world.start_idle(hero);
        world.order_walk(hero, goal, true);
        for _ in 0..4000 {
            world.step(&mut GridPlanner);
            let f = world.figure(hero).unwrap();
            if f.cell == goal
                || f.has_flag(sf_game::figure::figure_flags::NO_WAY_TO_TARGET)
                || f.is_free()
            {
                break;
            }
        }
        let f = world.figure(hero).unwrap();
        if f.has_flag(sf_game::figure::figure_flags::NO_WAY_TO_TARGET) {
            failed.push(goal);
        } else if f.cell == goal {
            arrived += 1;
        } else {
            println!("goal {goal:?}: stopped at {:?}, job {}", f.cell, f.job.id.0);
        }
    }
    println!("{arrived} of {} arrived", goals.len());
    failed
}

#[test]
fn far_walks_before_and_after_buildings_are_placed() {
    let Some((mut world, hero)) = liannon() else {
        println!("skip: install or corpus absent");
        return;
    };
    let from = world.figure(hero).unwrap().cell;
    let sector = world.grid.sector(from);
    let list = goals(&world, sector, from);
    println!("hero at {from:?}, {} far goals", list.len());
    let before = no_way_count(&mut world, hero, from, &list);
    println!("no way before the buildings: {before:?}");
    assert!(before.is_empty(), "the bare map answers no way: {before:?}");
    // The base: every building kind the catalog has, placed on a ring around the monument.
    world.rts.fast_build = true;
    world.rts.dev_ignore_requirements.insert(1);
    let kinds: Vec<u8> = world
        .rts
        .catalog
        .as_ref()
        .unwrap()
        .buildings
        .keys()
        .copied()
        .collect();
    let monument = world.rts.monuments.values().next().unwrap().cell;
    let mut placed = 0;
    for kind in kinds.into_iter().take(40) {
        let def = world.rts.catalog.as_ref().unwrap().buildings[&kind].clone();
        for (g, n) in &def.cost {
            world.rts.stocks.get_mut(1).add(
                sf_game::rts::goods::side_of_race(def.race),
                *g,
                u32::from(*n),
            );
        }
        let mut done = false;
        for r in 4..40u16 {
            for dy in 0..=2 * r {
                for dx in 0..=2 * r {
                    let at = Cell::new(monument.x + dx - r, monument.y + dy - r);
                    if !done && world.site_free(kind, at, 0) {
                        if let Ok(b) = world.place_building(1, kind, at, 0, &[]) {
                            world.complete_building(b);
                            done = true;
                            placed += 1;
                        }
                    }
                }
            }
            if done {
                break;
            }
        }
    }
    println!("{placed} buildings placed");
    // The hero starts again from a far cell the buildings did not touch.
    let from2 = list[0];
    let goals_after = goals(&world, sector, from2);
    println!("{} goals after", goals_after.len());
    let after = no_way_count(&mut world, hero, from2, &goals_after);
    println!("no way after the buildings: {after:?}");
    assert!(
        after.is_empty(),
        "buildings closed a way that the map has: {after:?}"
    );
}

/// The sectors the world keeps after changes agree with a flood fill of the same grid (what a
/// load of that grid would make): the same cells share an id, none shares one wrongly, and a
/// blocked cell has none.
fn partition_defects(world: &World) -> Vec<String> {
    let mut fresh = world.grid.clone();
    fresh.label_sectors();
    let size = world.grid.size();
    let (mut live_to_fresh, mut fresh_to_live) = (
        std::collections::BTreeMap::new(),
        std::collections::BTreeMap::new(),
    );
    let mut defects = Vec::new();
    for y in 0..size {
        for x in 0..size {
            let c = Cell::new(x, y);
            let live = world.grid.sector(c);
            if !world.grid.passable(c) {
                if live != 0 {
                    defects.push(format!("blocked {c:?} has sector {live}"));
                }
                continue;
            }
            let f = fresh.sector(c);
            if f == 0 {
                continue;
            }
            if *live_to_fresh.entry(live).or_insert(f) != f {
                defects.push(format!("sector {live} spans two regions at {c:?}"));
            }
            if *fresh_to_live.entry(f).or_insert(live) != live {
                defects.push(format!("one region has two sectors at {c:?}"));
            }
        }
    }
    defects.truncate(10);
    defects
}

#[test]
fn the_sectors_follow_placements_and_teardowns() {
    let Some((mut world, _)) = liannon() else {
        println!("skip: install or corpus absent");
        return;
    };
    assert_eq!(
        partition_defects(&world),
        Vec::<String>::new(),
        "after the load"
    );
    world.rts.fast_build = true;
    world.rts.dev_ignore_requirements.insert(1);
    let kinds: Vec<u8> = world
        .rts
        .catalog
        .as_ref()
        .unwrap()
        .buildings
        .keys()
        .copied()
        .collect();
    let monument = world.rts.monuments.values().next().unwrap().cell;
    let mut built = Vec::new();
    for kind in kinds.into_iter().take(40) {
        let def = world.rts.catalog.as_ref().unwrap().buildings[&kind].clone();
        for (g, n) in &def.cost {
            world.rts.stocks.get_mut(1).add(
                sf_game::rts::goods::side_of_race(def.race),
                *g,
                u32::from(*n),
            );
        }
        let mut done = false;
        for r in 4..40u16 {
            for dy in 0..=2 * r {
                for dx in 0..=2 * r {
                    let at = Cell::new(monument.x + dx - r, monument.y + dy - r);
                    if !done && world.site_free(kind, at, 0) {
                        if let Ok(b) = world.place_building(1, kind, at, 0, &[]) {
                            world.complete_building(b);
                            built.push(b);
                            done = true;
                        }
                    }
                }
            }
            if done {
                break;
            }
        }
    }
    println!("{} buildings", built.len());
    assert_eq!(
        partition_defects(&world),
        Vec::<String>::new(),
        "after the placements"
    );
    for b in &built {
        world.rts.falling.insert(*b, world.tick);
    }
    for _ in 0..3 {
        world.step(&mut GridPlanner);
    }
    println!("{} records left", world.rts.records.len());
    assert_eq!(
        partition_defects(&world),
        Vec::<String>::new(),
        "after the teardowns"
    );
}

/// The pair AI-02-12 reported as "no way" at once (The Pit seed 1: a builder at (45,346), its
/// site spot (71,367)): the long walk takes it, on the map and after buildings have changed the
/// graph in place round both ends (PATH-01-12, -13).
#[test]
fn the_reported_pit_walk_arrives() {
    let (from, goal) = (Cell::new(45, 346), Cell::new(71, 367));
    let Some((mut world, hero)) = on_map("map/lan/The_Pit.map", Some(from)) else {
        println!("skip: install or corpus absent");
        return;
    };
    assert_eq!(world.grid.sector(from), world.grid.sector(goal));
    assert!(sf_game::path::heuristic(from, goal) > sf_game::world::NEAR_RADIUS);
    let failed = no_way_count(&mut world, hero, from, &[goal]);
    assert!(failed.is_empty(), "the bare map answers no way");
    // Blocks beside the straight line, as a base's buildings are, through the sim's own path.
    let before = world.quads.clone();
    for at in [Cell::new(52, 350), Cell::new(58, 358), Cell::new(64, 360)] {
        let hi = Cell::new(at.x + 3, at.y + 3);
        for y in at.y..=hi.y {
            for x in at.x..=hi.x {
                let cell = Cell::new(x, y);
                let state = world.grid.cell(cell).copied().unwrap();
                world.grid.set_dynamic(
                    cell,
                    state.flags | sf_game::map::cell_flags::BLOCKED,
                    0,
                    state.path_bits,
                );
            }
        }
        world.blocking_changed(at, hi);
    }
    assert_ne!(world.quads, before, "the blocks changed the graph");
    assert!(world.grid.passable(goal) && world.grid.sector(from) == world.grid.sector(goal));
    let failed = no_way_count(&mut world, hero, from, &[goal]);
    assert!(
        failed.is_empty(),
        "the walk round the new blocks answers no way"
    );
}
