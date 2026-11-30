// SPDX-License-Identifier: GPL-3.0-or-later
//! Each race's worker rune makes a worker of that race (r66 rts-r66; anim-r66's finding).
//!
//! GameData's worker runes (2003 rune items, lowest creature level per rune kind): the elves' kind
//! 2 rune 3759 and the dark elves' kind 6 rune 3761 both name creature 1608, whose 2005 race is 6.
//! Read off the creature, an elf monument (race 3) made dark-elf workers. `race_for_creature`
//! gives the figure the monument's race when the creature is the race's own worker rune.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

mod common;

use sf_game::rts::RtsCatalog;

#[test]
fn every_races_worker_rune_makes_a_worker_of_that_race() {
    let Some(install) = common::install_root() else {
        println!("skip: install absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = RtsCatalog::from_database(&db);
    for race in 1..=6u8 {
        let creo = catalog.worker_creature(race);
        assert_eq!(
            catalog.race_for_creature(creo, race),
            Some(race),
            "race {race}'s worker rune (creature {creo}) makes its own race"
        );
    }
    // The data fact behind it: the elves and the dark elves share one worker creature, and the
    // creature itself is the dark elves' (base: the elf monument took this as the worker's race).
    assert_eq!(catalog.worker_creature(3), catalog.worker_creature(6));
    assert_eq!(catalog.creature_race(catalog.worker_creature(3)), Some(6));
}
