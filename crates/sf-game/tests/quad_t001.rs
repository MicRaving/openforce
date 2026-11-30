// SPDX-License-Identifier: GPL-3.0-or-later
//! The coarse node graph against the engine's own: the node table (`0x34`) in the T-001 save made
//! at the Greyfell start. Our tree is built from our grid and compared record by record.
//!
//! Skips when the map, `GameData.cff`, or the save copy is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::HashMap;

use common::{greyfell_grid, start_save_quads};
use sf_game::quad::QuadTree;

#[test]
fn greyfells_quad_nodes_match_the_engines_table() {
    let (Some(grid), Some(engine)) = (greyfell_grid(), start_save_quads(512)) else {
        println!("skip: map, GameData.cff or T-001 start save absent");
        return;
    };
    let tree = QuadTree::build(&grid);
    let ours = tree.nodes();
    let theirs = &engine.records;
    println!("nodes: ours {}, engine {}", ours.len(), theirs.len());

    let common = ours.len().min(theirs.len());
    let (mut geometry, mut kids, mut parent, mut adj_set, mut adj_exact) = (0, 0, 0, 0, 0);
    let (mut sector_ok, mut leaves) = (0, 0);
    let mut to_engine: HashMap<u16, u16> = HashMap::new();
    let mut to_ours: HashMap<u16, u16> = HashMap::new();
    let mut samples = Vec::new();
    for i in 0..common {
        let (a, b) = (&ours[i], &theirs[i]);
        let geo = a.size == b.node_size && a.x == b.tile_x && a.y == b.tile_y;
        geometry += usize::from(geo);
        kids += usize::from(a.children == b.children);
        parent += usize::from(a.parent == b.node_id);
        let mut sa: Vec<u32> = a.adjacent.iter().copied().collect();
        let mut sb = b.adjacency.clone();
        let exact = sa == sb;
        sa.sort_unstable();
        sb.sort_unstable();
        adj_set += usize::from(sa == sb);
        adj_exact += usize::from(exact);
        // Sector ids are allocation order in each side: compare the partition.
        let m1 = *to_engine.entry(a.sector).or_insert(b.sector);
        let m2 = *to_ours.entry(b.sector).or_insert(a.sector);
        let same = m1 == b.sector && m2 == a.sector;
        sector_ok += usize::from(same);
        leaves += usize::from(b.children[0] == 0);
        if (!geo || !exact || !same) && samples.len() < 8 {
            samples.push(format!(
                "#{i}: ours s{} ({},{}) sec {} adj {:?} | engine s{} ({},{}) sec {} adj {:?}",
                a.size,
                a.x,
                a.y,
                a.sector,
                sa,
                b.node_size,
                b.tile_x,
                b.tile_y,
                b.sector,
                b.adjacency
            ));
        }
    }
    println!(
        "of {common}: geometry {geometry}, children {kids}, parent {parent}, sector partition {sector_ok}, adjacency as a set {adj_set}, in the engine's order {adj_exact} ({leaves} engine leaves)"
    );
    for s in &samples {
        println!("  {s}");
    }
    // The engine's table has 16 more nodes: four size-2 blocks around (457..463, 315..323), all
    // blocked cells, that it split into single cells. They are the only differences: our tree is
    // built from the final grid in one pass, the engine's has seen the map's later edits (the
    // 4 splits leave 39 neighbour lists that name the extra nodes).
    assert_eq!(theirs.len() - ours.len(), 16, "node count");
    assert_eq!(geometry, common, "geometry");
    assert_eq!(parent, common, "parent");
    assert_eq!(sector_ok, common, "sector partition");
    assert!(common - kids <= 4, "children differ on {}", common - kids);
    assert!(
        common - adj_exact <= 39,
        "adjacency differs on {}",
        common - adj_exact
    );
}
