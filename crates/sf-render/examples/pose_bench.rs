// SPDX-License-Identifier: GPL-3.0-or-later
//! The animation pose path's cost against the clock (the owner's "animations seem to use more
//! processing power the longer they run"): pose every live figure of the Greyfell start at
//! t = 0 s, 10 minutes, 1 hour, 10 hours and 100 hours of animation time, and report the
//! milliseconds per pass. A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;
use std::time::Instant;

use sf_game::footprint::FootprintCatalog;
use sf_game::{JobTable, MapGrid, World};
use sf_render::figure_anim::ClipKind;
use sf_render::{build_live_scene_with, Art, LiveArt};

fn env_path(name: &str) -> PathBuf {
    PathBuf::from(std::env::var_os(name).expect(name))
}

fn main() {
    let install = env_path("SPELLFORCE_INSTALL");
    let corpus = env_path("SPELLFORCE_CORPUS");
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let art = Art::open(&install, &db).unwrap();
    let doc = sf_map::MapDocument::load(&corpus.join("map/campaign/000_Greyfell.map")).unwrap();
    let footprints = FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).unwrap();
    let mut world = World::new(grid, JobTable::from_millis(&[]));
    world.tick = 1296;
    let units = sf_game::units::UnitCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);
    let live_art = LiveArt::from_map(&art, &doc);
    let live = build_live_scene_with(&world, None, Some(&live_art)).unwrap();
    let posed: Vec<_> = live
        .figures
        .iter()
        .filter_map(|f| live.models.get(f.model?).map(|m| (f.index, m)))
        .collect();
    println!(
        "figures {} with models {} (scene nodes {}, meshes {})",
        live.figures.len(),
        posed.len(),
        live.scene.nodes.len(),
        live.scene.meshes.len()
    );
    for seconds in [0.0, 600.0, 3600.0, 36_000.0, 360_000.0] {
        // Warm one pass, then time three.
        let mut vertices = 0usize;
        let mut best = f64::MAX;
        for _ in 0..4 {
            let start = Instant::now();
            vertices = 0;
            for (_, model) in &posed {
                let posed_mesh = model.pose(Some(ClipKind::Walk), seconds, 0.7);
                vertices += posed_mesh.len();
            }
            let elapsed = start.elapsed().as_secs_f64() * 1000.0;
            best = best.min(elapsed);
        }
        println!("t = {seconds:>9.0}s: {best:6.3} ms per pass, {vertices} vertices posed");
    }
}
