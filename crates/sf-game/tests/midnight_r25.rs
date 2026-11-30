// SPDX-License-Identifier: GPL-3.0-or-later
//! The first midnight on a real map (WORLD-01-5, SIM-12): v1.66's once-a-day respawn vector (the
//! player record's `+0x171` list, walked by the figure trigger 0x0070116A at the midnight gate
//! 0x006ACEB0) is filled **only** by the save reader 0x006A2F40 - the player init 0x006A1820
//! starts it empty, the explicit clear 0x006A2000 has no caller and no append site exists in
//! play. A shipped save therefore carries an empty list, and a monster does not respawn at
//! midnight; the visible respawns belong to the maps' scripts (`GdsRespawnSystem.lua`'s
//! `Respawn`, SCRIPT-01-85) or to spawners.
//!
//! Ours has no respawn list and no midnight spawn, so this pins the observable half: across the
//! midnight tick `0x27D8` and the gate's last tick `0x27D9` a real map's figures stay exactly the
//! ones the map and its scripts made. Skips when the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::{Cell, Figure, GridPlanner, World};

#[test]
fn no_figure_appears_from_a_respawn_list_at_the_first_midnight() {
    let Some(grid) = common::greyfell_grid() else {
        println!("skip: corpus absent");
        return;
    };
    let Some(install) = common::install_root() else {
        println!("skip: install absent");
        return;
    };
    let mut world = World::new(grid, common::job_table(&install));
    // A monster at a start cell: the kind of figure a saved respawn record would bring back.
    let mut monster = Figure {
        cell: Cell::new(10, 10),
        ..Figure::default()
    };
    monster.unit_id = 0x2C1;
    monster.stats.life.base = 120;
    world.insert(7, monster);
    let before: Vec<(u16, u16)> = world.figures().map(|(i, f)| (i, f.unit_id)).collect();
    assert_eq!(before, vec![(7, 0x2C1)]);
    // The first midnight is tick 0x27D8 (the day is 0x3840 ticks with tick 0 at 07:00, so
    // (tick + 0x1068) % 0x3840 == 0); the pass's own gate closes at 0x27D9.
    world.tick = 0x27D7;
    let mut planner = GridPlanner;
    for _ in 0..3 {
        world.step(&mut planner);
    }
    assert_eq!(world.tick, 0x27DA);
    let after: Vec<(u16, u16)> = world.figures().map(|(i, f)| (i, f.unit_id)).collect();
    assert_eq!(
        after, before,
        "no figure comes back from a respawn list at the first midnight"
    );
}
