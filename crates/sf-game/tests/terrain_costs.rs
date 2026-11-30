// SPDX-License-Identifier: GPL-3.0-or-later
//! The terrain walk costs against the shipped data (WORLD-01-02): the terrain rows (chunk 2032)
//! and the tile table they rewrite at load (0x0074F780). Skips when the install is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use common::install_root;
use sf_game::MapGrid;
use std::collections::BTreeMap;

#[test]
fn the_shipped_terrain_rows_are_all_the_engine_s_default_cost() {
    let Some(install) = install_root() else {
        println!("skip: install absent");
        return;
    };
    let db =
        sf_data::Database::load(&install.join("data").join("GameData.cff")).expect("the database");
    let table = db.table(2032).expect("chunk 2032");
    let rows: BTreeMap<u16, (u8, u8)> = table
        .iter()
        .filter_map(|r| {
            Some((
                r.u16("ID")?,
                (r.u8("BlockValue")?, r.u8("CultivationFlags")?),
            ))
        })
        .collect();
    assert_eq!(rows.len(), 120, "the shipped table has 120 terrain rows");
    // Every shipped row carries the engine's ordinary-ground cost (the maps' own tile tables
    // hold 0x0A as well), so no shipped ground type walks faster or slower than another.
    for (id, (block, _)) in &rows {
        assert_eq!(*block, 10, "terrain {id}");
    }
}

#[test]
fn the_shipped_maps_walk_costs_survive_the_terrain_rows() {
    let Some(install) = install_root() else {
        println!("skip: install absent");
        return;
    };
    let map = install
        .join("map")
        .join("campaign")
        .join("000_Greyfell.map");
    let doc = sf_map::MapDocument::load(&map).expect("Greyfell parses");
    let db =
        sf_data::Database::load(&install.join("data").join("GameData.cff")).expect("the database");
    let table = db.table(2032).expect("chunk 2032");
    let rows: BTreeMap<u16, (u8, u8)> = table
        .iter()
        .filter_map(|r| {
            Some((
                r.u16("ID")?,
                (r.u8("BlockValue")?, r.u8("CultivationFlags")?),
            ))
        })
        .collect();

    let mut grid = MapGrid::from_map(&doc).expect("the grid builds");
    grid.apply_terrain_costs(&rows);

    // The map's own table carries 0x0A for every entry and the rows are all 10, so the
    // load-time rewrite changes nothing for the tiles the cells stand on: 1..=33 and the edge
    // entries cost 10 (their rows exist). Tile 0 - the sea, 165k cells - has no terrain row, so
    // the rewrite costs it 0; it is not passable and is never entered.
    let tiles: std::collections::BTreeSet<u8> = grid.cells().iter().map(|c| c.tile).collect();
    for tile in tiles {
        let expected = u8::from(tile != 0) * 10;
        assert_eq!(grid.tile(tile).walk_cost(), expected, "tile {tile}");
    }
}
