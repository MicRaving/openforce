// SPDX-License-Identifier: GPL-3.0-or-later
//! A figure's spell book is its unit's (chunk 2026; the engine builds the book when it creates the
//! figure). A hero or a caster that came with the map must therefore know its spells without being
//! summoned and without a save (r63, item 6: a selected hero had no spells at all).
//!
//! Corpus test: it skips when the install or the unpacked tree is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use common::{corpus_map, greyfell_grid, install_root, job_table};
use sf_game::spells::SpellCatalog;
use sf_game::units::UnitCatalog;
use sf_game::World;

#[test]
fn a_map_figure_learns_its_unit_spells() {
    let Some(grid) = greyfell_grid() else {
        println!("skip: no install or corpus");
        return;
    };
    let install = install_root().unwrap();
    let map = corpus_map("map/campaign/000_Greyfell.map").unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = Arc::new(UnitCatalog::from_database(&db));
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.units = Some(units.clone());
    world.handlers.spells = SpellCatalog::from_database(&db);
    world.populate_from_map(&doc, &units);

    // The map's casters and heroes that carry spells, before and after the book is built.
    let casters: Vec<(u16, u16, Vec<u16>)> = world
        .figures()
        .filter(|(_, f)| !f.is_free() && f.unit_id != 0)
        .filter_map(|(slot, f)| {
            let spells = world.handlers.spells.unit_spells(f.unit_id).to_vec();
            (!spells.is_empty()).then_some((slot, f.unit_id, spells))
        })
        .collect();
    assert!(
        !casters.is_empty(),
        "Greyfell places at least one figure whose unit knows spells"
    );
    let empty_before = casters
        .iter()
        .filter(|(slot, _, _)| !world.handlers.spellbooks.contains_key(slot))
        .count();
    assert!(
        empty_before > 0,
        "the map places spell casters and none of them has a book yet"
    );

    world.learn_unit_spells();

    for (slot, unit, spells) in &casters {
        assert_eq!(
            world.handlers.spellbooks.get(slot),
            Some(spells),
            "slot {slot} (unit {unit}) reads its unit's spells"
        );
    }
    let books = world.handlers.spellbooks.len();
    world.learn_unit_spells();
    assert_eq!(
        world.handlers.spellbooks.len(),
        books,
        "a second call changes nothing"
    );
}
