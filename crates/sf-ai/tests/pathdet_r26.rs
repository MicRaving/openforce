// SPDX-License-Identifier: GPL-3.0-or-later
//! path26: the sim stays deterministic with the coarse graph updated in place (PATH-01-13).
//! A free game with a building computer player is played twice from the same seed; the world
//! hashes (figures and their stored routes, which name the graph's nodes) and the graphs
//! themselves must be the same at every checkpoint. Corpus test: skips without the install.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use sf_ai::Difficulty;
use sf_game::quad::QuadTree;
use sf_game::GridPlanner;

use crate::goodsearch_r25::winterlight;

/// Six game minutes: the seat claims its monuments and places its first buildings.
const TICKS: u32 = 3_600;

#[test]
fn the_same_seed_twice_gives_the_same_hashes_and_the_same_graph() {
    let (Some((mut a, mut sim_a)), Some((mut b, mut sim_b))) =
        (winterlight(Difficulty::Hard), winterlight(Difficulty::Hard))
    else {
        println!("skip: install or corpus absent");
        return;
    };
    for tick in 1..=TICKS {
        sim_a.before_tick(&mut a);
        a.step(&mut GridPlanner);
        sim_b.before_tick(&mut b);
        b.step(&mut GridPlanner);
        if tick % 300 == 0 {
            assert_eq!(a.sync_hash(), b.sync_hash(), "tick {tick}");
            assert_eq!(a.quads, b.quads, "tick {tick}: the graphs");
        }
    }
    assert!(!a.rts.records.is_empty(), "the map has buildings");
    // The run did change the graph in place, or it proves nothing about the update.
    assert_ne!(
        a.quads,
        QuadTree::build(&a.grid),
        "no change of blocking updated the graph"
    );
}
