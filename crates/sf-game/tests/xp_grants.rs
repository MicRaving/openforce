// SPDX-License-Identifier: GPL-3.0-or-later
//! Experience grants against the shipped level table (FIG-STAT-T6): every grant can raise the
//! hero by at most one level (0x0064F620), and further grants keep raising it while the total
//! is over the next row. Skips without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::experience::{respawn_xp_penalty, HeroProgress, XpCatalog};
use sf_game::{Cell, Figure, JobTable, MapGrid, World};

#[test]
fn repeated_grants_keep_levelling_the_avatar() {
    let Some(cff) = common::install_root().map(|r| r.join("data").join("GameData.cff")) else {
        println!("skip: no install");
        return;
    };
    if !cff.is_file() {
        println!("skip: no GameData.cff");
        return;
    }
    let catalog = XpCatalog::from_database(&sf_data::Database::load(&cff).unwrap());
    println!(
        "levels 1..6: {:?}",
        (1..=6).map(|l| catalog.required(l)).collect::<Vec<_>>()
    );
    let mut w = World::new(MapGrid::flat(32), JobTable::from_millis(&[]));
    w.xp.catalog = Some(Arc::new(catalog));
    w.insert(
        167,
        Figure {
            owner: 1,
            level: 1,
            cell: Cell::new(10, 10),
            ..Figure::default()
        },
    );
    let mut levels = Vec::new();
    for _ in 0..5 {
        w.award_xp(1, 1000);
        levels.push((w.xp.hero(1).unwrap().level, w.figure(167).unwrap().level));
    }
    println!("levels after each grant of 1000: {levels:?}");
    // 1000 is past level 5's 800, but each award gains one level.
    assert_eq!(levels, vec![(2, 2), (3, 3), (4, 4), (5, 5), (6, 6)]);
}

/// Z2 (pt-bow4): the death penalty is 5 % of the **current level's span**, not of the total.
/// The 0x1F94 receiver (`0x00628630`) reads `(row[level] - row[level-1]) * 5 / 100` through the
/// XP table (vtable `+0x220`) and clamps it so the total never falls below `row[level]`; the
/// playtest's 217 -> 211 and 221 -> 215 at level 3 (a 6-point loss, not 5 % of 217 = 10) is
/// that rule on the shipped table.
#[test]
fn the_death_penalty_is_five_percent_of_the_level_span_on_the_shipped_table() {
    let Some(cff) = common::install_root().map(|r| r.join("data").join("GameData.cff")) else {
        println!("skip: no install");
        return;
    };
    if !cff.is_file() {
        println!("skip: no GameData.cff");
        return;
    }
    let catalog = XpCatalog::from_database(&sf_data::Database::load(&cff).unwrap());
    let rows: Vec<_> = (1..=4).map(|l| catalog.required(l)).collect();
    println!("rows 1..4: {rows:?}");
    let p = |level: u8, xp: u32| HeroProgress {
        level,
        xp,
        ..HeroProgress::default()
    };
    let penalty = respawn_xp_penalty(&catalog, &p(3, 217));
    println!("penalty at level 3, 217 xp: {penalty} (rows: {rows:?})");
    assert_eq!(
        penalty, 6,
        "pt-bow4's first death took 6 of 217 (5 % of the level's span)"
    );
    assert_eq!(
        respawn_xp_penalty(&catalog, &p(3, 221)),
        6,
        "pt-bow4's second death took 6 of 221"
    );
    assert_ne!(penalty, 217 * 5 / 100, "5 % of the total is not the rule");
}
