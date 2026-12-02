// SPDX-License-Identifier: GPL-3.0-or-later
//! The coarse graph's build and update, timed on a shipped map (perf23, path26): the whole build,
//! the previous incremental rebuild (`build_incremental`, placestutter20) and the in-place update
//! (`update`, PATH-01-13), alternating so a loaded machine touches all three alike. A benchmark,
//! not a test:
//!
//! ```text
//! cargo run -p sf-game --example quad_bench [map-file] [rounds]
//! ```
//!
//! It prints the node count, the min/median ms of each form for a placement and for a teardown,
//! and whether every updated graph is a fresh build's graph (partition and neighbourhoods - the
//! node ids themselves are not a fresh build's, see `tests/quad_incremental.rs`).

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

/// A block: size and centre.
type Block = (u16, u16, u16);
/// Every live leaf with its sector, and every adjacency.
type Shape = (Vec<(Block, u16)>, Vec<(Block, Block)>);

/// The graph as a partition and a neighbourhood (node ids are not compared).
fn shape(tree: &QuadTree) -> Shape {
    let mut leaves = Vec::new();
    let mut edges = Vec::new();
    for node in tree.nodes() {
        if node.size == 0 || !node.is_leaf() {
            continue;
        }
        let block = (node.size, node.x, node.y);
        leaves.push((block, node.sector));
        for nb in node.adjacent.iter() {
            if let Some(other) = tree.node(*nb).filter(|n| n.size != 0 && n.is_leaf()) {
                edges.push((block, (other.size, other.x, other.y)));
            }
        }
    }
    leaves.sort_unstable();
    edges.sort_unstable();
    (leaves, edges)
}

/// Block or free the footprint and refresh the grid, the way `World::blocking_changed` does.
fn stamp(grid: &mut MapGrid, lo: Cell, hi: Cell, block: bool) -> Option<(Cell, Cell)> {
    for y in lo.y..=hi.y {
        for x in lo.x..=hi.x {
            let at = Cell::new(x, y);
            if let Some(c) = grid.cell(at).copied() {
                if block {
                    grid.set_dynamic(
                        at,
                        c.flags | cf::BLOCKED | cf::BUILDING_FIELD,
                        c.sector,
                        c.path_bits,
                    );
                } else {
                    grid.set_dynamic(
                        at,
                        c.flags & !(cf::BLOCKED | cf::BUILDING_FIELD),
                        1,
                        c.path_bits,
                    );
                }
            }
        }
    }
    let last = grid.size().saturating_sub(1);
    let ring = (
        Cell::new(lo.x.saturating_sub(1), lo.y.saturating_sub(1)),
        Cell::new(
            hi.x.saturating_add(1).min(last),
            hi.y.saturating_add(1).min(last),
        ),
    );
    let relabelled = grid.refresh_region_changed(lo, hi)?;
    let changed = (
        Cell::new(ring.0.x.min(relabelled.0.x), ring.0.y.min(relabelled.0.y)),
        Cell::new(ring.1.x.max(relabelled.1.x), ring.1.y.max(relabelled.1.y)),
    );
    // A cell that is blocked now has no sector (RTS-01-65).
    for y in lo.y.saturating_sub(1)..=hi.y.saturating_add(1).min(last) {
        for x in lo.x.saturating_sub(1)..=hi.x.saturating_add(1).min(last) {
            let at = Cell::new(x, y);
            if let Some(c) = grid.cell(at).copied() {
                if c.sector != 0 && !grid.passable(at) {
                    grid.set_dynamic(at, c.flags, 0, c.path_bits);
                }
            }
        }
    }
    Some(changed)
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let map = args
        .first()
        .cloned()
        .unwrap_or_else(|| "map/campaign/027_sharrowdale.map".into());
    let rounds: usize = args.get(1).and_then(|n| n.parse().ok()).unwrap_or(12);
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

    let mut cache = UniformCache::default();
    let loaded = QuadTree::build_cached(&grid, &mut cache);
    eprintln!("nodes {}", loaded.nodes().len());
    let mut old_tree = loaded.clone();
    let mut new_tree = loaded.clone();
    let mut old_cache = UniformCache::default();
    let mut new_cache = UniformCache::default();
    old_cache.clone_from(&cache);
    new_cache.clone_from(&cache);

    let mut whole_ms = Vec::new();
    let mut old_place = Vec::new();
    let mut new_place = Vec::new();
    let mut old_free = Vec::new();
    let mut new_free = Vec::new();
    let mut identical = true;
    for round in 0..rounds {
        let t = Instant::now();
        let whole = QuadTree::build(&grid);
        whole_ms.push(t.elapsed().as_secs_f64() * 1000.0);
        let _ = &whole;

        let anchor = Cell::new(
            40 + (round as u16 * 37) % 380,
            60 + (round as u16 * 53) % 380,
        );
        let (lo, hi) = (anchor, Cell::new(anchor.x + 3, anchor.y + 3));
        let Some(changed) = stamp(&mut grid, lo, hi, true) else {
            eprintln!("round {round}: the footprint changed no path bit");
            continue;
        };
        let t = Instant::now();
        old_tree =
            QuadTree::build_incremental(&grid, &mut old_cache, changed, old_tree.nodes().len());
        old_place.push(t.elapsed().as_secs_f64() * 1000.0);
        let t = Instant::now();
        new_tree.update(&grid, changed, &mut new_cache, round as u32 * 700);
        new_place.push(t.elapsed().as_secs_f64() * 1000.0);
        let reference = QuadTree::build(&grid);
        identical &= old_tree == reference;
        identical &= shape(&new_tree) == shape(&reference);

        let Some(changed) = stamp(&mut grid, lo, hi, false) else {
            continue;
        };
        let t = Instant::now();
        old_tree =
            QuadTree::build_incremental(&grid, &mut old_cache, changed, old_tree.nodes().len());
        old_free.push(t.elapsed().as_secs_f64() * 1000.0);
        let t = Instant::now();
        new_tree.update(&grid, changed, &mut new_cache, round as u32 * 700);
        new_free.push(t.elapsed().as_secs_f64() * 1000.0);
        let reference = QuadTree::build(&grid);
        identical &= old_tree == reference;
        identical &= shape(&new_tree) == shape(&reference);
    }
    let report = |name: &str, v: &mut Vec<f64>| {
        let min = v.iter().copied().fold(f64::MAX, f64::min);
        println!(
            "{name}: min {min:.3} med {:.3} ms over {}",
            median(v),
            v.len()
        );
    };
    report("whole build        ", &mut whole_ms);
    report("rebuild, placement ", &mut old_place);
    report("in-place, placement", &mut new_place);
    report("rebuild, teardown  ", &mut old_free);
    report("in-place, teardown ", &mut new_free);
    println!("every update equals a fresh build's graph: {identical}");
}
