// SPDX-License-Identifier: GPL-3.0-or-later
//! A map's live scene drawn offscreen at a fixed tick, with the streaming load on or off
//! (PERF-01-RAM): `scene_capture <out.png> [map] [cell x y]` with `SPELLFORCE_INSTALL` and
//! `SPELLFORCE_CORPUS` set. `OPENFORCE_STREAM_TEXTURES=0` turns the streaming load off. Prints
//! the scene's counts (nodes, meshes, materials, textures, figures) so two modes' scenes can be
//! compared, and the walk-surface note.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::footprint::FootprintCatalog;
use sf_game::{Cell, JobTable, MapGrid, World};
use sf_render::{build_live_scene_with, render_live_offscreen, write_png, Art, LiveArt};
use std::path::PathBuf;

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).expect(name))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let out = PathBuf::from(args.first().expect("out.png"));
    let install = env_path("SPELLFORCE_INSTALL");
    let corpus = env_path("SPELLFORCE_CORPUS");
    let map_path = args
        .get(1)
        .map(PathBuf::from)
        .unwrap_or_else(|| corpus.join("map/campaign/000_Greyfell.map"));
    let cell = match (args.get(2), args.get(3)) {
        (Some(x), Some(y)) => Cell::new(x.parse().unwrap(), y.parse().unwrap()),
        _ => Cell::new(69, 267),
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    art.set_hd_textures(std::env::var("HD").is_ok_and(|v| v == "on" || v == "1"));
    let streaming = std::env::var("OPENFORCE_STREAM_TEXTURES").map_or(true, |v| v != "0");
    art.set_streaming(streaming);
    let doc = sf_map::MapDocument::load(&map_path).unwrap();
    let footprints = FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    world.tick = 1296;
    let units = sf_game::units::UnitCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    let live_art = LiveArt::from_map(&art, &doc);
    let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    for note in &live.scene.notes {
        println!("note: {note}");
    }
    let textures: usize = live.scene.textures.len();
    let held: usize = live
        .scene
        .textures
        .iter()
        .filter(|t| !t.pixels_released())
        .count();
    println!(
        "scene: {} nodes, {} meshes, {} materials, {} textures ({} hold pixels), {} figures",
        live.scene.nodes.len(),
        live.scene.meshes.len(),
        live.scene.materials.len(),
        textures,
        held,
        live.figures.len(),
    );
    let camera = sf_render::StdCamera::at_cell(cell.x, cell.y)
        .view(&live.heights)
        .render_camera(1600, 900);
    let transforms = live.base_transforms.clone();
    match render_live_offscreen(&live, camera, &transforms, &[], 1600, 900).unwrap() {
        Some(frame) => {
            write_png(&out, &frame).unwrap();
            println!("wrote {}", out.display());
        }
        None => println!("no adapter"),
    }
}
