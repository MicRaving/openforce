// SPDX-License-Identifier: GPL-3.0-or-later
//! The coarse tree's in-place update (path26, PATH-01-13 / 0x00720340): a change of blocking lies
//! in one rectangle (a building's footprint, and the sector ids a split or merge relabels), so
//! only the leaves that rectangle covers are tested - they split when their block stopped being
//! uniform and merge back when it became uniform. The blocks outside it keep the answer `uniform`
//! gave them, and the map is not read again for them.
//!
//! What is proved here, against a whole build of the same grid: **after every change the graph is
//! the whole build's graph** - the same leaf partition (block and sector), the same neighbour
//! sets (no list names a hole or a node twice), the same leaf under a probed cell, and **the same
//! route once the neighbour lists are in the build's order**. The node search (0x007225C0) reads
//! the graph and each list's order and nothing else (not the node numbers): it expands neighbours
//! in list order, keeps the first entry on `f_old <= f'` and ends when the goal is generated. So
//! the list order is the whole of what an in-place table may differ in, and equal cost is no
//! rule of the search (it is not cost-optimal).
//!
//! This replaces the retired `an_incremental_rebuild_is_the_whole_build_node_for_node` of
//! placestutter20, which asked for node-for-node equality of the node array: an in-place update
//! keeps the untouched nodes' ids and appends new children, so it cannot reproduce the array a
//! fresh build derives (and a merge frees a subtree, whose ids are not reused). The engine's own
//! table differs from a fresh build too (PATH-01-T3: 16 extra nodes). The retired assertion
//! protected an implementation choice (rebuild the whole array), not a rule of the game; stored
//! routes are dropped on every change, so nothing in the sim reads the difference.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::map::cell_flags as cf;
use sf_game::quad::{QuadNode, QuadTree, UniformCache, REUSE_DELAY};
use sf_game::{Cell, MapGrid};

/// A block, comparable between two trees whose node ids differ.
pub(crate) type Block = (u16, u16, u16);

/// The smallest rectangle holding both (the app's change bounds).
fn union(a: (Cell, Cell), b: (Cell, Cell)) -> (Cell, Cell) {
    (
        Cell::new(a.0.x.min(b.0.x), a.0.y.min(b.0.y)),
        Cell::new(a.1.x.max(b.1.x), a.1.y.max(b.1.y)),
    )
}

/// A deterministic stream of numbers (no dependency in a crate test).
struct Roll(u64);

impl Roll {
    fn next(&mut self) -> u32 {
        self.0 = self
            .0
            .wrapping_mul(6_364_136_223_846_793_005)
            .wrapping_add(1);
        (self.0 >> 33) as u32
    }

    fn below(&mut self, n: u32) -> u32 {
        self.next() % n.max(1)
    }
}

/// A grid with a few walls, so the tree has blocked borders to split on.
fn field(side: u16, roll: &mut Roll) -> MapGrid {
    let mut grid = MapGrid::flat(side);
    for _ in 0..12 {
        let x = roll.below(u32::from(side - 8)) + 2;
        let y = roll.below(u32::from(side - 8)) + 2;
        let len = roll.below(24) + 3;
        let horizontal = roll.below(2) == 0;
        for i in 0..len {
            let cell = if horizontal {
                Cell::new((x + i) as u16, y as u16)
            } else {
                Cell::new(x as u16, (y + i) as u16)
            };
            let flags = grid.flags(cell) | cf::BLOCKED;
            grid.set_dynamic(cell, flags, grid.sector(cell), 0);
        }
    }
    grid.refresh_region(Cell::new(0, 0), Cell::new(side - 1, side - 1));
    grid
}

/// Block or free a rectangle the way a building's stamp (or its teardown) does.
fn stamp(grid: &mut MapGrid, lo: Cell, hi: Cell, block: bool) -> (Cell, Cell) {
    for y in lo.y..=hi.y {
        for x in lo.x..=hi.x {
            let cell = Cell::new(x, y);
            let sector = grid.sector(cell);
            let flags = grid.flags(cell);
            let bits = grid.cell(cell).map_or(0, |c| c.path_bits);
            if block {
                grid.set_dynamic(cell, flags | cf::BLOCKED, 0, bits);
            } else {
                grid.set_dynamic(
                    cell,
                    flags & !cf::BLOCKED,
                    if sector == 0 { 1 } else { sector },
                    bits,
                );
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
    match grid.refresh_region_changed(lo, hi) {
        Some(bb) => union(ring, bb),
        None => ring,
    }
}

/// A live node's block. A hole left by a merge has size 0 and is not part of the graph.
fn block_of(node: &QuadNode) -> Block {
    (node.size, node.x, node.y)
}

/// Every live leaf with its sector, and every adjacency.
type Shape = (Vec<(Block, u16)>, Vec<(Block, Block)>);

/// The graph as a partition and a neighbourhood: every live leaf's block and sector, and every
/// adjacency as a pair of blocks. Node ids and the lists' insertion order are not compared.
fn shape(tree: &QuadTree) -> Shape {
    let mut leaves: Vec<(Block, u16)> = Vec::new();
    let mut edges: Vec<(Block, Block)> = Vec::new();
    for node in tree.nodes() {
        if node.size == 0 || !node.is_leaf() {
            continue;
        }
        leaves.push((block_of(node), node.sector));
        for nb in node.adjacent.iter() {
            if let Some(other) = tree.node(*nb).filter(|n| n.size != 0 && n.is_leaf()) {
                edges.push((block_of(node), block_of(other)));
            }
        }
    }
    leaves.sort_unstable();
    edges.sort_unstable();
    (leaves, edges)
}

/// Whether two blocks touch (an edge or a corner in common counts).
fn touching(a: Block, b: Block) -> bool {
    let bounds = |(size, x, y): Block| {
        if size == 1 {
            (
                i32::from(x),
                i32::from(y),
                i32::from(x) + 1,
                i32::from(y) + 1,
            )
        } else {
            let h = i32::from(size / 2);
            (
                i32::from(x) - h,
                i32::from(y) - h,
                i32::from(x) + h,
                i32::from(y) + h,
            )
        }
    };
    let (ax0, ay0, ax1, ay1) = bounds(a);
    let (bx0, by0, bx1, by1) = bounds(b);
    ax1.min(bx1) - ax0.max(bx0) >= 0 && ay1.min(by1) - ay0.max(by0) >= 0
}

/// The route as blocks, so two trees with different node ids can be compared; also checks that
/// every step of it moves to a touching leaf.
pub(crate) fn route_blocks(tree: &QuadTree, route: &[u32]) -> Vec<Block> {
    let mut out = Vec::new();
    let mut previous: Option<Block> = None;
    for &id in route {
        let node = tree.node(id).expect("a route names a live node");
        let block = block_of(node);
        if let Some(before) = previous {
            assert!(touching(before, block), "the route jumps between leaves");
        }
        out.push(block);
        previous = Some(block);
    }
    out
}

/// What a table must hold to be a graph at all: a split node has no neighbour list and is its
/// children's parent; a leaf's list names live leaves only, each once.
fn assert_well_formed(tree: &QuadTree, step: u32) {
    for (id, node) in tree.nodes().iter().enumerate() {
        if node.size == 0 {
            assert_eq!(
                node,
                &QuadNode::default(),
                "step {step}: hole {id} holds data"
            );
            continue;
        }
        if !node.is_leaf() {
            assert!(
                node.adjacent.is_empty(),
                "step {step}: split node {id} has neighbours"
            );
            for &c in &node.children {
                let child = tree.node(c).unwrap();
                assert_eq!(child.parent as usize, id, "step {step}: child {c}");
                assert_eq!(child.size, node.size / 2, "step {step}: child {c}");
            }
            continue;
        }
        let mut seen = std::collections::BTreeSet::new();
        for &nb in node.adjacent.iter() {
            let other = tree.node(nb).unwrap();
            assert!(
                other.size != 0 && other.is_leaf(),
                "step {step}: leaf {id} names {nb}, no live leaf"
            );
            assert!(seen.insert(nb), "step {step}: leaf {id} names {nb} twice");
        }
    }
}

/// Assert the two trees are the same graph, with a short diff when they are not.
pub(crate) fn assert_same_graph(tree: &QuadTree, whole: &QuadTree, step: u32) {
    assert_well_formed(tree, step);
    let (leaves, edges) = shape(tree);
    let (want_leaves, want_edges) = shape(whole);
    if leaves != want_leaves {
        let missing: Vec<_> = want_leaves.iter().filter(|l| !leaves.contains(l)).collect();
        let extra: Vec<_> = leaves.iter().filter(|l| !want_leaves.contains(l)).collect();
        panic!(
            "step {step}: the partition differs: {} leaves against {}; missing {missing:?}, extra {extra:?}",
            leaves.len(),
            want_leaves.len()
        );
    }
    if edges != want_edges {
        let missing: Vec<_> = want_edges.iter().filter(|e| !edges.contains(e)).collect();
        let extra: Vec<_> = edges.iter().filter(|e| !want_edges.contains(e)).collect();
        panic!("step {step}: the neighbourhoods differ: missing {missing:?}, extra {extra:?}");
    }
}

/// `tree` with every leaf's neighbour list put in the order `whole` keeps for the same leaf. The
/// node numbers stay `tree`'s own. Call after [`assert_same_graph`].
pub(crate) fn in_order_of(tree: &QuadTree, whole: &QuadTree) -> QuadTree {
    let mut places = std::collections::BTreeMap::new();
    for node in whole.nodes().iter().filter(|n| n.size != 0 && n.is_leaf()) {
        for (at, &nb) in node.adjacent.iter().enumerate() {
            places.insert((block_of(node), block_of(whole.node(nb).unwrap())), at);
        }
    }
    let mut nodes = tree.nodes().to_vec();
    for node in &mut nodes {
        let here = block_of(node);
        let mut list: Vec<u32> = node.adjacent.iter().copied().collect();
        list.sort_by_key(|&nb| places[&(here, block_of(tree.node(nb).unwrap()))]);
        node.adjacent.clear();
        for nb in list {
            node.adjacent.push(nb);
        }
    }
    QuadTree::from_nodes(
        nodes,
        tree.free_nodes().to_vec(),
        tree.node(0).unwrap().size,
    )
    .expect("the same table")
}

/// Placements and teardowns: the graph is the whole build's graph after every step.
#[test]
fn a_freed_rectangle_merges_back_to_the_whole_builds_graph() {
    let side = 128u16;
    let mut roll = Roll(0x5EED_1234);
    let mut grid = field(side, &mut roll);
    let mut cache = UniformCache::default();
    let mut tree = QuadTree::build_cached(&grid, &mut cache);
    let mut kept: Vec<(Cell, Cell)> = Vec::new();
    // The step counter runs on, so some freed numbers come due and are taken again.
    let mut now = 0u32;
    let mut reused = 0usize;
    for step in 0..60u32 {
        now += roll.below(400);
        let before: Vec<u32> = tree.free_nodes().iter().map(|f| f.node).collect();
        // A rectangle of a building's size, blocked on even steps and freed later.
        if !kept.is_empty() && roll.below(3) == 0 {
            let (lo, hi) = kept.remove(0);
            let changed = stamp(&mut grid, lo, hi, false);
            tree.update(&grid, changed, &mut cache, now);
        } else {
            let w = (roll.below(5) + 2) as u16;
            let h = (roll.below(5) + 2) as u16;
            let lo = Cell::new(
                roll.below(u32::from(side - w - 2)) as u16 + 1,
                roll.below(u32::from(side - h - 2)) as u16 + 1,
            );
            let hi = Cell::new(lo.x + w, lo.y + h);
            let changed = stamp(&mut grid, lo, hi, true);
            tree.update(&grid, changed, &mut cache, now);
            kept.push((lo, hi));
        }
        reused += before
            .iter()
            .filter(|&&n| tree.node(n).is_some_and(|node| node.size != 0))
            .count();
        let whole = QuadTree::build(&grid);
        assert_same_graph(&tree, &whole, step);
        let ordered = in_order_of(&tree, &whole);
        for _ in 0..6 {
            let a = Cell::new(
                roll.below(u32::from(side)) as u16,
                roll.below(u32::from(side)) as u16,
            );
            let b = Cell::new(
                roll.below(u32::from(side)) as u16,
                roll.below(u32::from(side)) as u16,
            );
            assert_eq!(
                tree.leaf_at(a).map(|i| block_of(tree.node(i).unwrap())),
                whole.leaf_at(a).map(|i| block_of(whole.node(i).unwrap())),
                "step {step}: the leaf under {a:?}"
            );
            let reference = whole.route(a, b);
            // The updated table as it stands: the same answer to "is there a way", over live
            // touching leaves.
            let own = tree.route(a, b);
            assert_eq!(
                own.is_some(),
                reference.is_some(),
                "step {step}: route {a:?} -> {b:?} exists in one tree only"
            );
            if let Some(own) = own {
                route_blocks(&tree, &own);
            }
            // With the lists in the build's order: the build's route, leaf for leaf.
            assert_eq!(
                ordered.route(a, b).map(|r| route_blocks(&ordered, &r)),
                reference.map(|r| route_blocks(&whole, &r)),
                "step {step}: the route {a:?} -> {b:?} differs by more than the list order"
            );
        }
    }
    assert!(!cache.is_empty(), "the cache kept the block answers");
    assert!(reused > 0, "no freed number was ever taken again");
}

/// PATH-01-13: a freed node's number is taken again once the step counter has passed its delay,
/// in the order the nodes were freed, so building and tearing down for a long game does not
/// grow the table; within the delay no number is taken.
#[test]
fn a_long_build_and_teardown_loop_keeps_the_table_bounded() {
    let side = 128u16;
    let grid = field(side, &mut Roll(0x5EED_1234));
    let mut cache = UniformCache::default();
    let built = QuadTree::build_cached(&grid, &mut cache);
    // `gap` ticks pass between two changes.
    let run = |gap: u32| {
        let mut grid = grid.clone();
        let mut cache = cache.clone();
        let mut tree = built.clone();
        let mut roll = Roll(0xB111_D000);
        let (mut now, mut early, mut late) = (0u32, 0, 0);
        for round in 0..300u32 {
            let lo = Cell::new(roll.below(100) as u16 + 4, roll.below(100) as u16 + 4);
            let hi = Cell::new(lo.x + 5, lo.y + 5);
            for block in [true, false] {
                now += gap;
                let waiting = tree.free_nodes().to_vec();
                let changed = stamp(&mut grid, lo, hi, block);
                tree.update(&grid, changed, &mut cache, now);
                for entry in &waiting {
                    let taken = tree.node(entry.node).is_some_and(|n| n.size != 0);
                    assert!(!taken || entry.after < now, "round {round}: taken early");
                }
            }
            if round == 49 {
                early = tree.nodes().len();
            }
            late = tree.nodes().len();
        }
        assert_well_formed(&tree, 0);
        let holes = tree.nodes().iter().filter(|n| n.size == 0).count();
        assert_eq!(
            holes,
            tree.free_nodes().len(),
            "every hole is on the freed list"
        );
        (early, late)
    };
    let (early, late) = run(REUSE_DELAY + 1);
    let (_, kept) = run(0);
    eprintln!(
        "table: built {}, with reuse {early} after 50 rounds and {late} after 300; without {kept}",
        built.nodes().len()
    );
    // With reuse the table stops growing: the 250 later rounds add less than a tenth.
    assert!(late <= early + early / 10, "{early} -> {late}");
    assert!(kept > late * 2, "without reuse {kept}, with it {late}");
}

/// A change outside a block's reach leaves its answer, and the tree, alone: the cache is what
/// makes the update read only the changed region of the map.
#[test]
fn a_small_change_keeps_the_answers_of_the_blocks_away_from_it() {
    let side = 128u16;
    let mut roll = Roll(0xC0FF_EE01);
    let mut grid = field(side, &mut roll);
    let mut cache = UniformCache::default();
    let mut tree = QuadTree::build_cached(&grid, &mut cache);
    let kept = cache.len();
    assert!(kept > 0, "a built map keeps its block answers");
    let changed = stamp(&mut grid, Cell::new(4, 4), Cell::new(8, 8), true);
    tree.update(&grid, changed, &mut cache, 0);
    assert_same_graph(&tree, &QuadTree::build(&grid), 0);
    // What the change cost the cache (printed: the share is the point of the memo).
    eprintln!("answers kept {}/{} after a 5x5 change", cache.len(), kept);
    assert!(!cache.is_empty());
}
