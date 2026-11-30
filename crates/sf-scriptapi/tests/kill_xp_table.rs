// SPDX-License-Identifier: GPL-3.0-or-later
//! pt-grey F5: what the kill rule (FIG-STAT-T5, 0x00625CA0) pays the level-1 avatar for the
//! kills 1..8 of one unit type: printed for the goblin raid's units of Greyfell (unit 777 and the
//! rows that carry a small base amount).

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use sf_game::experience::{kill_xp, XpCatalog};

#[test]
fn print_the_kill_table_of_the_greyfell_goblins() {
    let Some(install) = common::install_root() else {
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = XpCatalog::from_database(&db);
    for unit in 760u16..800 {
        let Some(row) = catalog.unit(unit) else {
            continue;
        };
        if row.gain == 0 {
            continue;
        }
        let paid: Vec<u32> = (1..=8)
            .map(|k| kill_xp(row.gain, row.falloff, 1, k))
            .collect();
        println!(
            "unit {unit}: base {} falloff {} -> kills 1..8 pay {paid:?} (sum {})",
            row.gain,
            row.falloff,
            paid.iter().sum::<u32>()
        );
    }
}
