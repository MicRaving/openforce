// SPDX-License-Identifier: GPL-3.0-or-later
//! Greyfell's terrain surface: every ground at full resolution, per-cell mixes and the light map
//! (MAP-01-T2, RENDER-01-05). Skips without
//! `SPELLFORCE_INSTALL` and `SPELLFORCE_CORPUS`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::{build_live_scene_with, world_from_map_file, Art, LiveArt};
use std::path::PathBuf;

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

#[test]
fn greyfell_terrain_surface_mixes_grounds_and_carries_a_light_map() {
    let (Some(install), Some(corpus)) = (
        env_path("SPELLFORCE_INSTALL"),
        env_path("SPELLFORCE_CORPUS"),
    ) else {
        eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
        return;
    };
    let map = corpus.join("map/campaign/000_Greyfell.map");
    if !map.is_file() {
        eprintln!("skipped: no Greyfell");
        return;
    }
    let world = world_from_map_file(&map).unwrap();
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let live_art = LiveArt::from_map(&art, &doc);
    assert_eq!(live_art.tile_numbers.len(), 63, "chunk 0x4's two tables");
    let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    let surface = live
        .scene
        .terrain_surface
        .as_ref()
        .expect("a textured map draws through the terrain surface");
    assert_eq!(surface.side, usize::from(world.grid.size()));
    assert!(
        surface.layers.len() > 20,
        "one layer per ground: {}",
        surface.layers.len()
    );
    assert_eq!(surface.detail_layers.len(), surface.layers.len());
    // The shipped terrain maps are used at their full 256 px (MAP-01-T2), not shrunk.
    assert!(surface
        .layers
        .iter()
        .all(|l| l.width >= 256 && l.width == l.height));
    // The ground's texture periods come from the shipped blocks as cells per repeat (MAP-01-T2,
    // round 48): the `...D` map every 4 cells, the base map every 16 (a quarter of a base
    // repeat per `...D` repeat), not a base map stamped once per cell.
    assert_eq!(surface.repeat_cells, 4.0, "the ...D period in cells");
    assert_eq!(surface.base_repeats, 0.25, "base repeats per ...D repeat");
    // Greyfell's mixed tiles (entries 32/33) put two grounds into a cell somewhere.
    let mixed = surface.cell_weights.iter().filter(|w| w[1] > 0).count();
    assert!(mixed > 0, "cells with a two-ground mix");
    assert!(surface.cell_weights.iter().all(|w| u32::from(w[0])
        + u32::from(w[1])
        + u32::from(w[2])
        == 255
        || w.iter().all(|v| *v == 0)));
    // The light map: lit, shadowed and partly open-sky cells all occur.
    let map = surface.lightmap.as_ref().expect("a light map");
    assert!(map.sun.contains(&0), "terrain shadow");
    assert!(map.sun.iter().any(|&s| s > 150), "sunlit ground");
    assert!(map.sky.iter().any(|&k| k < 200), "valleys see less sky");
    assert!(live.scene.light.is_some());
}
