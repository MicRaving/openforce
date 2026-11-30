// SPDX-License-Identifier: GPL-3.0-or-later
//! Loot against the game data and T-001 (LOOT-01-T1). Skips without the install, the corpus or
//! the trace.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeSet;

use sf_game::figure::figure_flags;
use sf_game::loot::{LootCatalog, CORPSE_ROT_WITH_LOOT, RELEASE_DELAY};
use sf_game::JobId;

fn database() -> Option<sf_data::Database> {
    let cff = common::install_root()?.join("data").join("GameData.cff");
    cff.is_file()
        .then(|| sf_data::Database::load(&cff).unwrap())
}

/// Every unit placed on Greyfell: its drop table (if any) names only items of the item table, and
/// its coin row exists.
#[test]
fn every_greyfell_units_drop_table_resolves() {
    let (Some(db), Some(map)) = (
        database(),
        common::corpus_map("map/campaign/000_Greyfell.map"),
    ) else {
        println!("skip: no install or corpus");
        return;
    };
    let catalog = LootCatalog::from_database(&db);
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut units: BTreeSet<u16> = doc
        .views
        .objects
        .iter()
        .map(|o| o.unit_id())
        .filter(|u| *u != 0)
        .collect();
    // The units that died in T-001 (script spawns included).
    units.extend([750, 1002, 1148, 777, 779, 1082, 353, 354, 355, 856, 1075]);
    assert!(!units.is_empty());
    let mut with_loot = 0usize;
    for unit in &units {
        let slots = catalog.unit_slots(*unit);
        assert!(
            catalog.coins(*unit).is_some(),
            "unit {unit} has no unit row"
        );
        if slots.is_empty() {
            continue;
        }
        with_loot += 1;
        for s in slots {
            for id in [s.first.0, s.second.0, s.fallback] {
                assert!(
                    id == 0 || catalog.item(id).is_some(),
                    "unit {unit}: item {id} not in the item table"
                );
            }
        }
        println!("unit {unit}: {slots:?} coins {:?}", catalog.coins(*unit));
    }
    println!(
        "{} Greyfell units, {with_loot} with drop tables",
        units.len()
    );
    assert!(with_loot > 0);
}

/// T-001: every corpse that got HAS_LOOT got it `LOOT_FLAG_DELAY` ticks after its death, rotted in
/// job 137 and went to 105 on the tick the flag was cleared.
#[test]
fn t001_corpses_follow_the_loot_chain() {
    #[derive(Default, Clone, Copy)]
    struct Seen {
        died: Option<u64>,
        flagged: Option<u64>,
        rot_with_loot: Option<u64>,
        cleared: Option<u64>,
        released: Option<u64>,
    }
    let mut seen: std::collections::BTreeMap<u16, Seen> = Default::default();
    let mut prev: std::collections::BTreeMap<u16, (u32, u16)> = Default::default();
    let found = common::replay_ticks("T-001", |view| {
        if view.tick < 600 {
            return;
        }
        for (index, f) in view.changed {
            let now = (f.flags, f.job.id.0);
            let before = prev.insert(*index, now).unwrap_or((0, 0));
            let s = seen.entry(*index).or_default();
            if now.0 & figure_flags::DEAD != 0 && before.0 & figure_flags::DEAD == 0 {
                *s = Seen {
                    died: Some(view.tick),
                    ..Seen::default()
                };
            }
            if s.died.is_none() {
                continue;
            }
            if now.0 & figure_flags::HAS_LOOT != 0 && before.0 & figure_flags::HAS_LOOT == 0 {
                s.flagged = Some(view.tick);
            }
            if now.0 & figure_flags::HAS_LOOT == 0 && before.0 & figure_flags::HAS_LOOT != 0 {
                s.cleared = Some(view.tick);
            }
            if now.1 == CORPSE_ROT_WITH_LOOT.0 && before.1 != now.1 {
                s.rot_with_loot = Some(view.tick);
            }
            if now.1 == RELEASE_DELAY.0 && before.1 != now.1 {
                s.released = Some(view.tick);
            }
        }
    });
    if !found {
        println!("skip: no trace");
        return;
    }
    let looted: Vec<_> = seen.iter().filter(|(_, s)| s.flagged.is_some()).collect();
    println!(
        "{} deaths, {} with loot",
        seen.values().filter(|s| s.died.is_some()).count(),
        looted.len()
    );
    assert_eq!(looted.len(), 4);
    for (index, s) in looted {
        let died = s.died.unwrap();
        assert_eq!(s.flagged, Some(died + 2), "figure {index}");
        assert!(s.rot_with_loot.is_some(), "figure {index}");
        assert_eq!(s.released, s.cleared, "figure {index}");
    }
    // A corpse without loot never enters 137.
    assert!(seen
        .values()
        .filter(|s| s.flagged.is_none())
        .all(|s| s.rot_with_loot.is_none()));
    let _ = JobId::DIE;
}
