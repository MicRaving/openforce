// SPDX-License-Identifier: GPL-3.0-or-later
//! Two scenes' texture verdicts compared (PERF-01-RAM's proof tool): `scene_probe [map]` with
//! `SPELLFORCE_INSTALL`/`SPELLFORCE_CORPUS` set builds the live scene twice (streaming off, then
//! on) and prints every texture whose texel verdicts differ, and the counts. The first line is a
//! build stamp (the tree and the edit), so a run proves which sources it built.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::footprint::FootprintCatalog;
use sf_game::{JobTable, MapGrid, World};
use sf_render::{build_live_scene_with, Art, LiveArt};
use std::path::PathBuf;

/// Bump on every edit that must show in a run's stamp.
const BUILD_STAMP: &str = "loadmem-r46 scene_probe v3 (streamed verdicts from the file)";

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).expect(name))
}

fn main() {
    println!("{BUILD_STAMP} tree {}", env!("CARGO_MANIFEST_DIR"));
    let args: Vec<String> = std::env::args().skip(1).collect();
    let install = env_path("SPELLFORCE_INSTALL");
    let corpus = env_path("SPELLFORCE_CORPUS");
    let map_path = args
        .first()
        .map(PathBuf::from)
        .unwrap_or_else(|| corpus.join("map/campaign/000_Greyfell.map"));
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    art.set_hd_textures(std::env::var("HD").is_ok_and(|v| v == "on" || v == "1"));
    let doc = sf_map::MapDocument::load(&map_path).unwrap();
    let footprints = FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    world.tick = 1296;
    let units = sf_game::units::UnitCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    let live_art = LiveArt::from_map(&art, &doc);
    let mut scenes = Vec::new();
    for streaming in [false, true] {
        art.set_streaming(streaming);
        let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
        scenes.push(live.scene);
    }
    let (off, on) = (&scenes[0], &scenes[1]);
    println!(
        "textures: off {} on {}; materials off {} on {}",
        off.textures.len(),
        on.textures.len(),
        off.materials.len(),
        on.materials.len()
    );
    // The answers the rules read, not the stored field: a non-streaming texture computes them
    // from its texels on demand, a streamed one carries them.
    let mut differing = 0usize;
    let mut raw_differing = 0usize;
    for (a, b) in off.textures.iter().zip(&on.textures) {
        if a.verdicts != b.verdicts {
            raw_differing += 1;
        }
        if a.verdicts() != b.verdicts() {
            differing += 1;
            if differing <= 12 {
                println!("  {}: off {:?} on {:?}", a.name, a.verdicts(), b.verdicts());
            }
        }
    }
    println!("textures whose verdicts differ: {differing} (stored field only: {raw_differing})");
    let mut blends = 0usize;
    for (a, b) in off.materials.iter().zip(&on.materials) {
        if a.blend != b.blend || a.depth_write != b.depth_write {
            blends += 1;
            if blends <= 10 {
                println!(
                    "  material {}: off {:?}/{} on {:?}/{}",
                    a.name.clone().unwrap_or_default(),
                    a.blend,
                    a.depth_write,
                    b.blend,
                    b.depth_write
                );
            }
        }
    }
    println!("materials whose blend differs: {blends}");
    let nodes = off
        .nodes
        .iter()
        .zip(&on.nodes)
        .filter(|(a, b)| a.transform != b.transform || a.mesh != b.mesh)
        .count();
    println!("nodes whose transform or mesh differs: {nodes}");
}
