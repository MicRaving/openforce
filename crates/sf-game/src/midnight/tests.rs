// SPDX-License-Identifier: GPL-3.0-or-later
//! The midnight module's own tests (WORLD-01-5, UPGRADE-DEATH). Pure worlds: no install needed;
//! the corpus-backed return and spider tests live in `tests/midnight_r25.rs`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use super::*;
use crate::figure::Cell;
use crate::map::MapGrid;

fn world() -> World {
    World::new(MapGrid::flat(32), crate::job::JobTable::from_millis(&[]))
}

fn kill(w: &mut World, slot: u16) {
    w.deal_damage(0, slot, 0x7FFF);
}

#[test]
fn a_dead_upgraded_necromancer_joins_his_owners_list() {
    let mut w = world();
    let slot = w.spawn_figure(NECROMANCER, Cell::new(5, 7), 1).unwrap();
    // The record's second word is the figure's creature row (+0x208, 0x006B25A0), not the unit
    // id: give the figure a body row to carry.
    if let Some(f) = w.figure_mut(slot) {
        f.creature = 0x1F4;
    }
    kill(&mut w, slot);
    assert_eq!(
        w.rts.midnight.get(&1).map(Vec::as_slice),
        Some(
            &[MidnightRecord {
                unit: NECROMANCER,
                creature: 0x1F4,
                cell: Cell::new(5, 7),
            }][..]
        ),
    );
}

#[test]
fn a_base_necromancer_and_another_players_unit_do_not_fill_the_list() {
    let mut w = world();
    // The un-upgraded unit (0x236, upgrade 0x22 not learned): no entry.
    let base = w.spawn_figure(0x236, Cell::new(5, 7), 1).unwrap();
    kill(&mut w, base);
    assert!(w.rts.midnight.is_empty(), "only the upgraded unit returns");
    // The upgraded unit of ANOTHER player: his own list, not player 1's.
    let other = w.spawn_figure(NECROMANCER, Cell::new(9, 9), 2).unwrap();
    kill(&mut w, other);
    assert!(!w.rts.midnight.contains_key(&1));
    assert_eq!(
        w.rts
            .midnight
            .get(&2)
            .map(Vec::as_slice)
            .map(<[MidnightRecord]>::len),
        Some(1)
    );
    // An owner-less slot (the unused word) never appends.
    let free_slot = w.free_slot().unwrap();
    w.insert(
        free_slot,
        crate::figure::Figure {
            unit_id: NECROMANCER,
            owner: u16::MAX,
            cell: Cell::new(3, 3),
            ..crate::figure::Figure::default()
        },
    );
    kill(&mut w, free_slot);
    assert!(!w.rts.midnight.contains_key(&u16::MAX));
}

#[test]
fn a_dead_warlock_leaves_a_spider_for_his_owner() {
    let mut w = world();
    // The row gate (0x006686F0) reads the CREATURE row of the dying warlock's +0x208: give him
    // a body row and its creature table (level 3, race 2); the spider's dress row 0x503 is a
    // creo-0 unit row (the install-backed spawn is `tests/midnight_r25.rs`).
    let mut catalog = crate::rts::catalog::RtsCatalog::default();
    catalog.creatures.insert(0x1F4, (3, 2));
    w.rts.catalog = Some(std::sync::Arc::new(catalog));
    let mut units = crate::units::UnitCatalog::default();
    units.insert_unit_for_test(crate::units::UnitDef {
        unit_id: DEATH_SPIDER,
        ..crate::units::UnitDef::default()
    });
    w.units = Some(std::sync::Arc::new(units));
    let slot = w.spawn_figure(WARLOCK, Cell::new(6, 6), 1).unwrap();
    if let Some(f) = w.figure_mut(slot) {
        f.creature = 0x1F4;
    }
    kill(&mut w, slot);
    // No list entry for the warlock; a fresh 0x503 of his owner stands at his cell, with the
    // creature row's level and race.
    assert!(
        w.rts.midnight.is_empty(),
        "the warlock never joins the list"
    );
    let spider = w
        .figures()
        .find(|(_, f)| f.unit_id == DEATH_SPIDER)
        .map(|(i, f)| (i, f.owner, f.cell, f.level, f.race));
    assert_eq!(
        spider.map(|(_, o, c, l, r)| (o, c, l, r)),
        Some((1, Cell::new(6, 6), 3, 2)),
    );
    assert_ne!(
        spider.map(|(i, ..)| i),
        Some(slot),
        "a new slot, not the corpse's"
    );
    // The corpse is still there, and the spider stands idle (the materialise effect played).
    assert!(w
        .figure(slot)
        .is_some_and(|f| f.has_flag(figure_flags::DEAD)));
    assert!(w
        .visual_effects
        .iter()
        .any(|(_, r)| r.kind == effect_kind::WORKER_APPEARS));
}

/// Without the creature row of the dying warlock's +0x208 (0x006686F0 fails) no spider spawns.
#[test]
fn a_warlock_without_a_creature_row_leaves_nothing() {
    let mut w = world();
    let slot = w.spawn_figure(WARLOCK, Cell::new(6, 6), 1).unwrap();
    kill(&mut w, slot);
    assert!(w.figures().all(|(_, f)| f.unit_id != DEATH_SPIDER));
    assert!(w.rts.midnight.is_empty());
}

#[test]
fn a_warlock_on_an_occupied_cell_leaves_nothing() {
    let mut w = world();
    let blocker = w.spawn_figure(7, Cell::new(6, 6), 2).unwrap();
    let slot = w.spawn_figure(WARLOCK, Cell::new(6, 6), 1).unwrap();
    // Two figures cannot stand on one cell in a real world; force the block the engine's cell
    // flag sees (0x006790E0): the spider is refused, not moved.
    if let Some(f) = w.figure_mut(blocker) {
        f.cell = Cell::new(6, 6);
    }
    kill(&mut w, slot);
    assert!(
        w.figures().all(|(_, f)| f.unit_id != DEATH_SPIDER),
        "a live figure on the cell: no spawn, no search fallback"
    );
}

#[test]
fn the_midnight_pass_consumes_the_list_and_returns_the_recorded_unit_id() {
    let mut w = world();
    // Without the creature tables the row read (0x006686F0) fails for both records: each is
    // erased and nothing spawns - the record's consumption is still exact.
    let cell = Cell::new(8, 8);
    w.rts.midnight.insert(
        1,
        vec![
            MidnightRecord {
                unit: 0,
                creature: 0,
                cell,
            },
            MidnightRecord {
                unit: NECROMANCER,
                creature: 0x1F4,
                cell,
            },
        ],
    );
    // Not midnight yet: nothing is consumed.
    w.tick = 0x27D7;
    w.midnight_pass();
    assert_eq!(
        w.rts
            .midnight
            .get(&1)
            .map(Vec::as_slice)
            .map(<[MidnightRecord]>::len),
        Some(2)
    );
    // The midnight tick (0x27D8): both entries are consumed (word 0 erased without a spawn),
    // no figure appears (no unit row), and the empty list goes away.
    w.tick = 0x27D8;
    w.midnight_pass();
    assert!(w.rts.midnight.is_empty());
    assert!(w
        .figures()
        .all(|(_, f)| f.unit_id != NECROMANCER || f.is_free()));
}

/// **Retired openly** (WORLD-01-5, parity212): `the_army_cap_holds_the_remaining_entries_back`
/// seeded the full army with ten **race 1** (human, light) figures and expected the gate to hold
/// the entries back. That pinned the invented rule "the side is the side of the player's race":
/// 0x0070116A's only call is `0x00728310(player, 1)` with the literal side 1, the dark side
/// (races 4..=6). The two tests below pin the engine's rule: the full dark-side army holds the
/// entries back; a light-race player's full light army holds nothing back.
#[test]
fn the_army_cap_holds_the_remaining_entries_back_for_the_dark_side() {
    let mut w = world();
    let cell = Cell::new(8, 8);
    // Ten dark-side army figures of player 1 (race 4, troll, kind 11): the side-1 cap at level
    // 0 (RTS-01-05 / -108: 10) is full.
    for k in 0..10 {
        let slot = w.spawn_figure(7, Cell::new(1 + k, 20), 1).unwrap();
        let f = w.figure_mut(slot).unwrap();
        f.race = 4;
        f.job.task = 11;
    }
    assert_eq!(w.army_count(1, 1), 10, "the dark-side cap is full");
    w.rts.midnight.insert(
        1,
        vec![
            MidnightRecord {
                unit: NECROMANCER,
                creature: 0x1F4,
                cell,
            },
            MidnightRecord {
                unit: NECROMANCER,
                creature: 0x1F4,
                cell: Cell::new(9, 9),
            },
        ],
    );
    w.tick = 0x27D8;
    w.midnight_pass();
    // The gate ends the walk: both entries wait for the next midnight.
    assert_eq!(
        w.rts
            .midnight
            .get(&1)
            .map(Vec::as_slice)
            .map(<[MidnightRecord]>::len),
        Some(2)
    );
}

/// WORLD-01-5 (0x0070116A -> 0x00728310(player, 1)): the gate reads side 1 only, so a full
/// **light** army (races 1..=3) is not counted: the entries pass the gate and are consumed.
/// Without a catalog the creature row is missing, so each is erased without a spawn.
#[test]
fn a_light_players_full_light_army_holds_no_midnight_entry_back() {
    let mut w = world();
    let cell = Cell::new(8, 8);
    // Ten human (race 1) army figures: the light side (side 0) is full at 10, side 1 empty.
    for k in 0..10 {
        let slot = w.spawn_figure(7, Cell::new(1 + k, 20), 1).unwrap();
        let f = w.figure_mut(slot).unwrap();
        f.race = 1;
        f.job.task = 11;
    }
    assert_eq!(w.army_count(1, 0), 10, "the light army is full");
    assert_eq!(w.army_count(1, 1), 0, "nothing on the dark side");
    w.rts.midnight.insert(
        1,
        vec![
            MidnightRecord {
                unit: NECROMANCER,
                creature: 0x1F4,
                cell,
            },
            MidnightRecord {
                unit: NECROMANCER,
                creature: 0x1F4,
                cell: Cell::new(9, 9),
            },
        ],
    );
    w.tick = 0x27D8;
    w.midnight_pass();
    assert!(
        !w.rts.midnight.contains_key(&1),
        "both entries passed the gate and were consumed"
    );
}

#[test]
fn the_day_gate_is_the_first_midnight_and_every_day_after() {
    assert!(midnight_due(0x27D8, None));
    assert!(midnight_due(0x27D8 + 0x3840, None));
    assert!(!midnight_due(0x27D7, None));
    assert!(!midnight_due(0x27D9, None));
    // The fixed time of day (hour * minute == 0): any tick answers.
    assert!(midnight_due(
        5,
        Some(FixedTime {
            hour: 0,
            minute: 30
        })
    ));
    assert!(!midnight_due(
        5,
        Some(FixedTime {
            hour: 1,
            minute: 30
        })
    ));
}

#[test]
fn the_record_round_trips_through_the_save_bytes() {
    let r = MidnightRecord {
        unit: 0x50F,
        creature: 0x1F4,
        cell: Cell::new(0x1234, 0x5678),
    };
    let b = r.to_bytes();
    assert_eq!(b.len(), 8);
    assert_eq!(MidnightRecord::from_bytes(&b), Some(r));
    // A short tail is refused, not truncated.
    assert_eq!(MidnightRecord::from_bytes(&b[..7]), None);
    // The layout is the engine's: unit, creature row, x, y, little-endian (0x006A4720's writer).
    assert_eq!(&b[..2], &0x50Fu16.to_le_bytes());
    assert_eq!(
        &b[2..4],
        &0x1F4u16.to_le_bytes(),
        "the creature row id rides in word 1"
    );
    assert_eq!(&b[4..6], &0x1234u16.to_le_bytes());
    assert_eq!(&b[6..8], &0x5678u16.to_le_bytes());
}
