// SPDX-License-Identifier: GPL-3.0-or-later
//! The unkillable rule (COMBAT-01-06 step 8, FIG-STAT-06): a figure whose creature row's
//! `Flags` bit 1 is set carries the UNKILLABLE flag, and the damage path restores it instead of
//! letting it die. A killable figure still dies. Skips the corpus checks without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::figure::{figure_flags, Cell, Figure, HateEntry};
use sf_game::{JobTable, MapGrid, UnitCatalog, World};

fn catalog() -> Option<UnitCatalog> {
    let cff = common::install_root()?.join("data").join("GameData.cff");
    cff.is_file()
        .then(|| UnitCatalog::from_database(&sf_data::Database::load(&cff).unwrap()))
}

fn figure(cell: Cell, life: u16) -> Figure {
    let mut f = Figure {
        cell,
        destination: cell,
        ..Figure::default()
    };
    f.stats.life.base = life;
    f
}

/// A synthetic world with an unkillable figure, a killable one and a bystander that has the
/// unkillable figure in its hate table.
fn world() -> (World, u16, u16, u16) {
    let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let unkillable = w.free_slot().expect("a slot");
    let mut u = figure(Cell::new(20, 20), 100);
    u.flags |= figure_flags::UNKILLABLE;
    w.insert(unkillable, u);
    let killable = w.free_slot().expect("a slot");
    w.insert(killable, figure(Cell::new(22, 20), 100));
    let bystander = w.free_slot().expect("a slot");
    let mut b = figure(Cell::new(24, 20), 100);
    b.hate[0] = HateEntry {
        figure: unkillable,
        aggro: 12_000,
        hate: 100,
    };
    w.insert(bystander, b);
    (w, unkillable, killable, bystander)
}

#[test]
fn an_unkillable_figure_survives_a_killing_hit_and_a_killable_one_dies() {
    let (mut w, unkillable, killable, bystander) = world();

    // 0x7FFF is the one-shot kill amount: the unkillable figure's life reaches its maximum, then
    // the flag restores it to 90 % and every other figure forgets it (0x006F4A57, 0x006FAC2D).
    w.deal_damage(0, unkillable, 0x7FFF);
    let u = w.figure(unkillable).unwrap();
    assert!(
        !u.has_flag(figure_flags::DEAD),
        "the unkillable figure lives"
    );
    assert_eq!(u.stats.life.percent_left(), 90, "restored to 90 % of max");
    assert_eq!(u.job.id.0, 0, "and never enters the Die job");
    assert!(
        w.figure(bystander)
            .unwrap()
            .hate
            .iter()
            .all(|e| e.figure != unkillable),
        "the bystander's hate entry for it was cleared"
    );
    assert!(
        !w.handlers.events.iter().any(|e| matches!(
            e,
            sf_game::handlers::GameEvent::Died { figure, .. } if *figure == unkillable
        )),
        "no death event"
    );

    // The same killing hit still kills a figure without the flag.
    w.deal_damage(0, killable, 0x7FFF);
    assert!(
        w.figure(killable).unwrap().has_flag(figure_flags::DEAD),
        "the killable figure dies"
    );
}

#[test]
fn a_hit_that_leaves_it_above_the_floor_is_not_healed() {
    let (mut w, unkillable, _, _) = world();
    w.deal_damage(0, unkillable, 5);
    let u = w.figure(unkillable).unwrap();
    assert!(!u.has_flag(figure_flags::DEAD));
    assert_eq!(u.stats.life.percent_left(), 95, "no restore above 10 %");
}

#[test]
fn a_spell_blow_takes_the_same_restore() {
    let (mut w, unkillable, _, _) = world();
    w.deal_spell_damage(0, unkillable, 0x7FFF, false);
    let u = w.figure(unkillable).unwrap();
    assert!(!u.has_flag(figure_flags::DEAD), "no spell kill");
    assert_eq!(u.stats.life.percent_left(), 90);
}

#[test]
fn the_creature_row_flags_make_greyfells_unkillable_npcs() {
    let Some(catalog) = catalog() else {
        println!("skip: no install");
        return;
    };
    // Greyfell: unit 1004's creature row (1072) carries Flags 2, unit 1002's (1070) does not.
    let unkillable = catalog
        .build_figure(1004, Cell::new(0, 0), 0, 0)
        .expect("unit 1004");
    assert!(unkillable.has_flag(figure_flags::UNKILLABLE));
    let killable = catalog
        .build_figure(1002, Cell::new(0, 0), 0, 0)
        .expect("unit 1002");
    assert!(!killable.has_flag(figure_flags::UNKILLABLE));

    // And the world path: a figure built from the data survives the script's kill amount.
    let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    let slot = w.free_slot().expect("a slot");
    w.insert(slot, unkillable);
    w.deal_damage(0, slot, 0x7FFF);
    let u = w.figure(slot).unwrap();
    assert!(!u.has_flag(figure_flags::DEAD));
    assert!(u.stats.life.percent_left() >= 10);
}
