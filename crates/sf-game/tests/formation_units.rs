// SPDX-License-Identifier: GPL-3.0-or-later
//! The class byte the formation's slot pool sorts by (FORMATION-01-04): `Units.Type`, read from
//! the install's GameData. Skips without the install.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;

use sf_game::UnitCatalog;

fn catalog() -> Option<UnitCatalog> {
    let cff = common::install_root()?.join("data").join("GameData.cff");
    cff.is_file()
        .then(|| UnitCatalog::from_database(&sf_data::Database::load(&cff).unwrap()))
}

#[test]
fn the_unit_type_byte_tells_the_near_units_from_the_far_ones() {
    let Some(catalog) = catalog() else {
        println!("skip: no install");
        return;
    };
    // How the byte is spread over the units, and what the bowmen of the scenarios carry.
    let mut spread: BTreeMap<u8, usize> = BTreeMap::new();
    for id in 0..4000u16 {
        if let Some(def) = catalog.unit(id) {
            *spread.entry(def.unit_type).or_default() += 1;
        }
    }
    println!("Units.Type spread: {spread:?}");
    for id in [1002u16, 1402, 1403, 1404, 1405, 1406] {
        println!(
            "unit {id}: type {:?}",
            catalog.unit(id).map(|d| d.unit_type)
        );
    }
}
