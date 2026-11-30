// SPDX-License-Identifier: GPL-3.0-or-later
//! The coarse graph's build, timed on a shipped map (perf23): the whole build, and the
//! incremental one after a building's footprint is blocked, alternating so a loaded machine
//! touches both alike. A benchmark, not a test:
//!
//! ```text
//! cargo run --release -p sf-game --example quad_bench [map-file] [builds]
//! ```
//!
//! It prints the node count, the min/median ms of each form, and whether every rebuild equals a
//! fresh build node for node (the guard `tests/quad_incremental.rs` states on a small grid).

// A benchmark over the local install: a missing map is a skip, a broken one stops the run.
#![allow(clippy::unwrap_used)]

use std::path::PathBuf;
use std::time::Instant;

use sf_game::footprint::FootprintCatalog;
use sf_game::map::cell_flags as cf;
use sf_game::quad::{QuadTree, UniformCache};
use sf_game::{Cell, MapGrid};

fn corpus_map(relative: &str) -> Option<PathBuf> {
    let root = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let p = root.join(relative);
    p.is_file().then_some(p)
}

fn install_root() -> Option<PathBuf> {
    let path = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    path.join("pak").is_dir().then_some(path)
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v.get(v.len() / 2).copied().unwrap_or(0.0)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let map = args
        .first()
        .cloned()
        .unwrap_or_else(|| "map/campaign/027_sharrowdale.map".into());
    let builds: usize = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(31);
    let Some(map_path) = corpus_map(&map) else {
        eprintln!("skip: no SPELLFORCE_CORPUS or no {map}");
        return;
    };
    let Some(install) = install_root() else {
        eprintln!("skip: no SPELLFORCE_INSTALL");
        return;
    };
    let cff = install.join("data").join("GameData.cff");
    let catalog = FootprintCatalog::from_database(&sf_data::Database::load(&cff).unwrap());
    let doc = sf_map::MapDocument::load(&map_path).unwrap();
    let mut grid = MapGrid::from_map_with(&doc, Some(&catalog)).unwrap();
    eprintln!("map {map}: {} cells a side", grid.size());

    // The reference: a whole build of the loaded grid, and the cache a load would keep.
    let mut cache = UniformCache::default();
    let loaded = QuadTree::build_cached(&grid, &mut cache);
    eprintln!("nodes {}", loaded.nodes().len());

    let mut overall = Vec::new();
    let mut incremental = Vec::new();
    let mut warm_assembly = Vec::new();
    let mut identical = true;
    for round in 0..builds {
        // A whole build.
        let t = Instant::now();
        let whole = QuadTree::build(&grid);
        overall.push(t.elapsed().as_secs_f64() * 1000.0);
        let _ = &whole;

        // A placement: a 4 x 4 footprint of blocked cells, then the rebuild the sim runs
        // ([`sf_game::World::blocking_changed`]): the ring's answers forgotten, the blocked
        // cells' sector ids zeroed.
        let anchor = Cell::new(
            40 + (round as u16 * 37) % 380,
            60 + (round as u16 * 53) % 380,
        );
        let (lo, hi) = (anchor, Cell::new(anchor.x + 3, anchor.y + 3));
        for y in lo.y..=hi.y {
            for x in lo.x..=hi.x {
                let at = Cell::new(x, y);
                if let Some(c) = grid.cell(at).copied() {
                    grid.set_dynamic(
                        at,
                        c.flags | cf::BLOCKED | cf::BUILDING_FIELD,
                        c.sector,
                        c.path_bits,
                    );
                }
            }
        }
        let last = grid.size().saturating_sub(1);
        let changed = (
            Cell::new(lo.x.saturating_sub(1), lo.y.saturating_sub(1)),
            Cell::new(
                hi.x.saturating_add(1).min(last),
                hi.y.saturating_add(1).min(last),
            ),
        );
        if grid.refresh_region(lo, hi) {
            for y in changed.0.y..=changed.1.y {
                for x in changed.0.x..=changed.1.x {
                    let at = Cell::new(x, y);
                    if let Some(c) = grid.cell(at).copied() {
                        if c.sector != 0 && !grid.passable(at) {
                            grid.set_dynamic(at, c.flags, 0, c.path_bits);
                        }
                    }
                }
            }
        }
        let t = Instant::now();
        let piece = QuadTree::build_incremental(&grid, &mut cache, changed, loaded.nodes().len());
        incremental.push(t.elapsed().as_secs_f64() * 1000.0);
        // The same rebuild with every answer in the cache (nothing invalidated): the tree's
        // assembly alone, without the changed blocks' scans.
        let t = Instant::now();
        let warm = QuadTree::build_incremental(
            &grid,
            &mut cache,
            (Cell::new(0, 0), Cell::new(0, 0)),
            loaded.nodes().len(),
        );
        warm_assembly.push(t.elapsed().as_secs_f64() * 1000.0);
        identical &= warm == piece;
        // The guard: the incremental tree is the one a fresh build makes.
        let reference = QuadTree::build(&grid);
        identical &= piece == reference;
    }
    let (omin, imin) = (
        overall.iter().copied().fold(f64::MAX, f64::min),
        incremental.iter().copied().fold(f64::MAX, f64::min),
    );
    println!(
        "whole build:  min {omin:.2} med {:.2} ms over {builds}",
        median(&mut overall)
    );
    println!(
        "incremental:  min {imin:.2} med {:.2} ms over {builds}",
        median(&mut incremental)
    );
    println!(
        "assembly only: min {:.2} med {:.2} ms over {builds} (every answer cached)",
        warm_assembly.iter().copied().fold(f64::MAX, f64::min),
        median(&mut warm_assembly)
    );
    println!("every incremental tree equals a fresh build: {identical}");
}
