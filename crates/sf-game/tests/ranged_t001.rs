// SPDX-License-Identifier: GPL-3.0-or-later
//! The attack cycle from the race table (COMBAT-01-11) and the ranged weapons of the data
//! (COMBAT-01-09), against the lengths T-001 measured (COMBAT-01-05) and GameData.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{install_root, job_table};
use sf_game::units::UnitCatalog;
use sf_game::{BattleRules, Cell, World};

fn world_with_data() -> Option<(World, Arc<UnitCatalog>, sf_data::Database)> {
    let install = install_root()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = Arc::new(UnitCatalog::from_database(&db));
    let mut world = World::new(sf_game::MapGrid::flat(64), job_table(&install));
    world.set_battle_rules(BattleRules::from_database(&db));
    Some((world, units, db))
}

#[test]
fn the_cycle_of_every_measured_attacker_comes_from_the_race_table() {
    let Some((world, units, _db)) = world_with_data() else {
        println!("skip: install absent");
        return;
    };
    // COMBAT-01-05's table: the unit and its cycle in 1/65536 ticks as the traced records show it
    // (whole * 65536 + fraction). Units 833 and the hero are different jobs or weapons.
    let measured: [(u16, u32); 7] = [
        (750, 23 * 65536 + 26214),
        (1002, 20 * 65536 + 1310),
        (354, 27 * 65536 + 62259),
        (355, 27 * 65536 + 62259),
        (777, 9 * 65536 + 15073),
        (779, 9 * 65536 + 15073),
        (1082, 20 * 65536 + 26869),
    ];
    for (unit, expected) in measured {
        let figure = units
            .build_figure(unit, Cell::new(10, 10), 0, 0)
            .expect("the unit exists");
        let ours = world.attack_cycle(&figure, figure.melee.speed);
        assert_eq!(
            ours, expected,
            "unit {unit} race {} weapon speed {}",
            figure.race, figure.melee.speed
        );
    }
    // One more traced length, 16 + 21495/65536 (a unit labelled 1082 or 1148 in COMBAT-01-05), is
    // 13 * 1.57 * 100 / 125; no unit of the table builds to it (open: its row or a buff).
}

#[test]
fn a_dual_wielder_blows_a_quarter_faster() {
    let Some((world, units, _db)) = world_with_data() else {
        println!("skip: install absent");
        return;
    };
    // The traced length that no single weapon speed gives, 16 + 21495/65536 (COMBAT-01-05), is
    // the 20.41 cycle of the race-150 unit 1082 at 125 % weapon speed: its slot 3 holds a second
    // one-handed weapon (action 0x2711, 0x006E2740).
    let f = units
        .build_figure(1082, Cell::new(10, 10), 0, 0)
        .expect("the unit exists");
    assert!(f.dual_wields, "unit 1082 wears a second one-handed weapon");
    let speed = f.melee.speed * 125 / 100;
    assert_eq!(world.attack_cycle(&f, speed), 16 * 65536 + 21495);
}
