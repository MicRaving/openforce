// SPDX-License-Identifier: GPL-3.0-or-later
//! The computer seat's team gate (MP-02-05, multiplayer lane P5): the seat's view copies the
//! world's clan bytes, and every target filter of the brain (`attack_target`, the last-seen
//! sweep, the monument fights) goes through `Observation::enemy_clan` - so a computer seat
//! attacks only the players of another clan, never a team-mate's buildings or monuments.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_ai::{Knowledge, Memory, Observation, SeatSight};
use sf_game::job::JobTable;
use sf_game::map::MapGrid;
use sf_game::{Cell, World};

#[test]
fn a_computer_seat_counts_only_another_clan_as_its_enemy() {
    let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    // Seat 2 (the computer) and seat 3 are team 1; seat 4 is team 2; seat 5 keeps its own
    // clan (the engine's default: every player is its own clan).
    w.set_clan(2, 1);
    w.set_clan(3, 1);
    w.set_clan(4, 2);
    let home = Cell::new(25, 25);
    let mut memory = Memory::default();
    let mut sight = SeatSight::new(w.grid.size());
    let obs = Observation::build(&w, 2, 3, home, &mut sight, &mut memory, Knowledge::Fair);
    assert!(!obs.enemy_clan(2), "never itself");
    assert!(!obs.enemy_clan(3), "never a team-mate");
    assert!(obs.enemy_clan(4), "the other team");
    assert!(obs.enemy_clan(5), "a player of its own clan by default");
    assert!(!obs.enemy_clan(0), "the neutral side is no player target");
}

#[test]
fn without_teams_every_other_player_is_an_enemy() {
    // The single-player free game sets no clans: the gate equals the old `owner != me` one.
    let w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let home = Cell::new(25, 25);
    let mut memory = Memory::default();
    let mut sight = SeatSight::new(w.grid.size());
    let obs = Observation::build(&w, 2, 3, home, &mut sight, &mut memory, Knowledge::Fair);
    for other in [1u16, 3, 4, 7] {
        assert!(obs.enemy_clan(other), "seat {other}");
    }
    assert!(!obs.enemy_clan(2));
}
