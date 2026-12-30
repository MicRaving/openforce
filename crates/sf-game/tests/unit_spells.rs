// SPDX-License-Identifier: GPL-3.0-or-later
//! A figure's spell book is its unit's (chunk 2026), levelled by the creation pass 0x006F7C2B
//! through 0x0066DE20 for races 0..=6; the engine builds the book when it creates the figure. A
//! hero or a caster that came with the map must therefore know its spells without being summoned
//! and without a save (r63, item 6: a selected hero had no spells at all).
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
    world.xp.catalog = Some(Arc::new(sf_game::experience::XpCatalog::from_database(&db)));
    world.populate_from_map(&doc, &units);

    // The map's casters and heroes that carry spells.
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
    // Retired with spells219 (AGENTS.md "Don't weaken a passing test"): this test demanded (a)
    // that a map figure has no book until `learn_unit_spells` runs and (b) that the book is the
    // raw chunk-2026 row. Both were ours, not the game's: 0x00700C45 fills the action slots when
    // it creates the figure, and 0x006F7C2B -> 0x0066DE20 replaces each spell of a figure of
    // races 0..=6 by its line's row for the figure's level (a healer's 261 is 260 at level 9 in
    // the retail saves).
    let mut levelled = 0;
    for (slot, unit, row) in &casters {
        let f = world.figure(*slot).unwrap();
        let want = world.unit_spells_for(*unit, f.level, f.race);
        assert_eq!(
            world.handlers.spellbooks.get(slot),
            Some(&want),
            "slot {slot} (unit {unit}) has its unit's spells at its level from its creation"
        );
        levelled += usize::from(want != *row);
    }
    println!(
        "{} casters, {levelled} with a levelled spell",
        casters.len()
    );
    world.learn_unit_spells();
    let books = world.handlers.spellbooks.len();
    world.learn_unit_spells();
    assert_eq!(
        world.handlers.spellbooks.len(),
        books,
        "a second call changes nothing"
    );
}

/// A tower's shot takes the rank for its crew's level (0x00700C45 -> 0x006F7C2B -> 0x0066DE20):
/// the first parameter of the arrow of units 833 and 1358 at crew levels 10, 20, 30 and 40
/// (kbgap211/yes-script.md, row 6). The book is read from the crew figure's own level.
#[test]
fn a_tower_crews_shot_grows_with_its_level() {
    let Some(grid) = greyfell_grid() else {
        println!("skip: no install or corpus");
        return;
    };
    let install = install_root().unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = Arc::new(UnitCatalog::from_database(&db));
    let mut world = World::new(grid, job_table(&install));
    world.units = Some(units.clone());
    world.handlers.spells = SpellCatalog::from_database(&db);
    world.xp.catalog = Some(Arc::new(sf_game::experience::XpCatalog::from_database(&db)));
    for (unit, want) in [(833u16, [14u32, 40, 70, 138]), (1358, [8, 18, 30, 50])] {
        for (level, damage) in [10u8, 20, 30, 40].into_iter().zip(want) {
            let mut crew = units
                .build_figure(unit, sf_game::Cell::new(180, 286), 1, 0)
                .expect("the crew unit");
            crew.level = level;
            let slot = world.free_slot().unwrap();
            world.insert(slot, crew);
            let book = &world.handlers.spellbooks[&slot];
            let row = world.handlers.spells.row(book[0]).unwrap();
            assert_eq!(
                row.param(0),
                damage,
                "unit {unit} at level {level}: {book:?}"
            );
        }
    }
}

/// The retail saves' counted pairs (kbgap211/yes-script.md "Row 5: unit spells by level"; the
/// recount of spells219 over 177 dumps: 1,197 of the 1,251 figures of races 0..=6 with unit
/// spells carry exactly what the lookup gives).
///
/// Three pairs of that list are **not** reproduced: 1607 -> 1584 (drummer), 1609 -> 1585
/// (battlepriest) and 1627 -> 1588 (troll). Their row spell has rank 101, for which 0x0066DE20
/// drops the level limit and so finds that row itself. Why the saves hold the line's first row
/// there is not settled; the body is what is built, and what it gives is asserted below.
#[test]
fn the_retail_saves_unit_spell_pairs_come_out_of_the_level_lookup() {
    let Some(grid) = greyfell_grid() else {
        println!("skip: no install or corpus");
        return;
    };
    let install = install_root().unwrap();
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let mut world = World::new(grid, job_table(&install));
    world.handlers.spells = SpellCatalog::from_database(&db);
    world.xp.catalog = Some(Arc::new(sf_game::experience::XpCatalog::from_database(&db)));
    let pairs: &[(u16, u8, u16, &str)] = &[
        (261, 9, 260, "healer at level 9"),
        (261, 5, 259, "healer at level 5"),
        (231, 33, 2714, "paladin at level 33"),
        (1140, 33, 2202, "paladin's second spell at level 33"),
        (3, 12, 251, "firemaster's fireball at level 12"),
        (3, 21, 254, "firemaster's fireball at level 21"),
        (347, 24, 352, "warlock at level 24"),
        (1044, 33, 1969, "druid at level 33"),
        (577, 33, 2098, "druid's third spell at level 33"),
        (323, 29, 332, "wanderer at level 29"),
        (323, 33, 2893, "wanderer at level 33"),
        (1611, 12, 1592, "windarcher (15 s/300 instead of 10 s/160)"),
        (864, 24, 870, "havoc at level 24"),
        (176, 15, 178, "necromancer at level 15"),
        // The two outliers (unit 2236 saved level 25, 2238 saved level 30) were created at level
        // 42 and 50 (the siege summons' creation level before the level reduction): the lookup
        // at the creation level gives the saves' 3346 (rank 17) and 3369 (rank 20) exactly.
        (3336, 42, 3346, "unit 2236 at its creation level 42"),
        (3355, 50, 3369, "unit 2238 at its creation level 50"),
    ];
    let mut missed = Vec::new();
    for &(base, level, want, what) in pairs {
        let got = world.best_spell_of_line(base, level);
        if got != Some(want) {
            missed.push(format!("{what}: {base} -> {got:?}, want {want}"));
        }
    }
    assert!(missed.is_empty(), "pairs not reproduced: {missed:?}");
    for base in [1607u16, 1609, 1627] {
        assert_eq!(world.best_spell_of_line(base, 12), Some(base), "rank 101");
    }
    // A rank tie picks the first row in id order: base 1610 (line 148, rank 101) finds 1607
    // first, not itself. The retail saves' 1584 for these rank-101 bases is still unexplained.
    assert_eq!(world.best_spell_of_line(1610, 12), Some(1607));
    // A figure of race 7 or more keeps its unit row's spells (0x00700C45).
    for unit in 1..=3000u16 {
        assert_eq!(
            world.unit_spells_for(unit, 12, 7),
            world
                .handlers
                .spells
                .unit_spells(unit)
                .iter()
                .copied()
                .filter(|s| *s != 0)
                .collect::<Vec<_>>(),
            "unit {unit}"
        );
    }
}
