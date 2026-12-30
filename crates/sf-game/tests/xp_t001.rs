// SPDX-License-Identifier: GPL-3.0-or-later
//! Experience against T-001 (FIG-STAT-T6): the hero's level changes on the tick the engine's
//! kills push its total over the level table, and the total the kills add up to is the one the
//! saves carry. Skips without the install or the trace.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;

use sf_game::experience::{kill_xp, XpCatalog};
use sf_game::figure::figure_flags;

#[test]
fn t001_kills_add_up_to_the_saved_experience_and_the_level_up_tick() {
    let Some(cff) = common::install_root().map(|r| r.join("data").join("GameData.cff")) else {
        println!("skip: no install");
        return;
    };
    if !cff.is_file() {
        println!("skip: no GameData.cff");
        return;
    }
    let db = sf_data::Database::load(&cff).unwrap();
    let catalog = XpCatalog::from_database(&db);
    // The prey races (chunk 2022 Flags bit 2, 0x0066DB10): a prey animal's death sends no
    // credit event at all (0x006F4A57 skips 0x006F7E04).
    let prey: std::collections::BTreeSet<u8> = db
        .table(2022)
        .map(|t| {
            t.iter()
                .filter(|r| r.u8("Flags").unwrap_or(0) & 0x04 != 0)
                .filter_map(|r| r.u8("CreoID"))
                .collect()
        })
        .unwrap_or_default();
    let mut kills: BTreeMap<u16, u32> = BTreeMap::new();
    let mut total = 0u32;
    let mut level_tick = None;
    let mut log = Vec::new();
    let mut hero_level = BTreeMap::new();
    let found = common::replay_ticks("T-001", |view| {
        for (index, f) in view.changed {
            let before = view.before.get(index);
            if f.owner == 1 && f.unit_id == 0 {
                let was = hero_level.insert(*index, f.level);
                if was.is_some_and(|w| w != f.level) && level_tick.is_none() {
                    let b = before.unwrap();
                    // Level 2 re-derives the bases (Sta 25 -> Life 32, Wis 40 -> Mana 43) and
                    // leaves the used amounts alone.
                    assert_eq!((f.stats.life.base, f.stats.mana.base), (32, 43));
                    assert_eq!(f.stats.life.used, b.stats.life.used);
                    assert_eq!(f.stats.mana.used, b.stats.mana.used);
                    level_tick = Some((view.tick, total));
                }
            }
            let died = f.flags & figure_flags::DEAD != 0
                && before.is_some_and(|b| b.flags & figure_flags::DEAD == 0);
            if !died || f.owner != 0 {
                continue;
            }
            // A prey race never sends the credit event (RACE-01-10): no experience.
            if prey.contains(&f.race) {
                log.push(format!(
                    "t{} unit {} race {} prey, not credited",
                    view.tick, f.unit_id, f.race
                ));
                continue;
            }
            // Credited to player 1 when its figures hold more than 10 % of the hate; the
            // credited figure is the last player-owned hate entry, whoever its kind is (any
            // owned figure - avatar, hero, worker - credits its player, FIG-STAT-T6 rule 1).
            let owner_of = |i: u16| view.before.get(&i).map_or(0, |g| g.owner);
            let all: u32 = f.hate.iter().map(|e| u32::from(e.hate)).sum();
            let mine: u32 = f
                .hate
                .iter()
                .filter(|e| e.figure != 0 && owner_of(e.figure) == 1)
                .map(|e| u32::from(e.hate))
                .sum();
            let last = f
                .hate
                .iter()
                .rfind(|e| e.figure != 0 && e.hate != 0 && owner_of(e.figure) == 1);
            if all == 0 || mine * 100 <= all * 10 || last.is_none() {
                log.push(format!("t{} unit {} not credited", view.tick, f.unit_id));
                continue;
            }
            let Some(row) = catalog.unit(f.unit_id) else {
                continue;
            };
            let n = kills.entry(f.unit_id).or_default();
            *n += 1;
            let xp = kill_xp(row.gain, row.falloff, 1, *n);
            total += xp;
            log.push(format!(
                "t{} unit {} kill {} base {} falloff {} -> {} (total {})",
                view.tick, f.unit_id, n, row.gain, row.falloff, xp, total
            ));
        }
    });
    if !found {
        println!("skip: no trace");
        return;
    }
    for l in &log {
        println!("{l}");
    }
    println!("level change (tick, xp before it): {level_tick:?}; total {total}");
    // The level-up save (tick 8911) carries 35 and level 2; the hero's record shows level 2 two
    // ticks after the kill that reached 35 (the database command's lag); the last save carries
    // 39 (two more kills of unit 777).
    assert_eq!(level_tick, Some((8446, 35)));
    assert_eq!(total, 39);
}

/// The level table (chunk 2048) has no column for the points a level-up grants: its 15-byte rows
/// are fully covered by level, life/mana factors, XP, the two caps and the two combat factors.
/// The 5 attribute and 2 ability points are engine constants (FIG-STAT-T6 rule 5).
#[test]
fn level_table_rows_carry_the_requirement_and_the_caps_only() {
    let Some(cff) = common::install_root().map(|r| r.join("data").join("GameData.cff")) else {
        println!("skip: no install");
        return;
    };
    if !cff.is_file() {
        println!("skip: no GameData.cff");
        return;
    }
    let db = sf_data::Database::load(&cff).unwrap();
    let table = db.table(2048).unwrap();
    assert_eq!(table.len(), 51);
    assert!(table.iter().all(|r| r.covered_len() == 15));
    let catalog = XpCatalog::from_database(&db);
    for level in 1..=50u8 {
        assert!(
            catalog.required(level + 1) > catalog.required(level),
            "level {level}"
        );
        assert_eq!(
            catalog.stat_max(level),
            38 + 2 * level,
            "BaseStatMax at {level}"
        );
    }
    assert_eq!(catalog.required(51), Some(9_999_999));
    assert_eq!((catalog.ability_max(1), catalog.ability_max(50)), (1, 20));
}
