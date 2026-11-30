// SPDX-License-Identifier: GPL-3.0-or-later
//! The world grid against the engine's own: the cell array (`0x1A/s0`: flags, sector, path bits) in
//! the T-001 save made at the Greyfell start, before the hero moved.
//!
//! Needs `000_Greyfell.map` (`SPELLFORCE_CORPUS`), `data\GameData.cff` (`SPELLFORCE_INSTALL`) for
//! the object and building outlines, and the save copy in `target/rig/saves/T-001`; skips when
//! any is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use sf_data::Database;
use sf_game::figure::Cell;
use sf_game::footprint::FootprintCatalog;
use sf_game::map::cell_flags as cf;
use sf_game::MapGrid;
use sf_map::MapDocument;
use sf_save::SaveFile;

fn greyfell_map() -> Option<PathBuf> {
    let root = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"));
    let p = root.join("map").join("campaign").join("000_Greyfell.map");
    p.is_file().then_some(p)
}

fn game_data() -> Option<PathBuf> {
    let root = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard")
        });
    let p = root.join("data").join("GameData.cff");
    p.is_file().then_some(p)
}

fn start_save() -> Option<PathBuf> {
    let p = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/rig/saves/T-001/Grarg~000_Greyfell start.sav");
    p.is_file().then_some(p)
}

/// Per-bit agreement: (both, ours only, engine only).
fn bit_counts(grid: &MapGrid, lane: &sf_save::gd::GdMainLane, bit: u16) -> (u32, u32, u32) {
    let (mut both, mut ours, mut theirs) = (0, 0, 0);
    let size = grid.size();
    for y in 0..size {
        for x in 0..size {
            let a = grid.flags(Cell::new(x, y)) & bit != 0;
            let b = lane
                .record(usize::from(x), usize::from(y))
                .is_some_and(|r| r.flag_bits() & bit != 0);
            match (a, b) {
                (true, true) => both += 1,
                (true, false) => ours += 1,
                (false, true) => theirs += 1,
                _ => {}
            }
        }
    }
    (both, ours, theirs)
}

#[test]
fn the_grid_matches_the_engines_cell_array_at_the_greyfell_start() {
    let (Some(map), Some(save), Some(cff)) = (greyfell_map(), start_save(), game_data()) else {
        println!("skip: map, GameData.cff or T-001 start save absent");
        return;
    };
    let catalog = FootprintCatalog::from_database(&Database::load(&cff).unwrap());
    let grid = MapGrid::from_map_with(&MapDocument::load(&map).unwrap(), Some(&catalog)).unwrap();
    let save = SaveFile::load(&save).unwrap();
    let lane = save
        .gd_main_lanes()
        .into_iter()
        .find(|l| l.side() == usize::from(grid.size()))
        .expect("a lane of the map's size");

    let names = [
        ("Blocked", cf::BLOCKED),
        ("Bit3", cf::BIT3),
        ("Water", cf::WATER),
        ("Shore", cf::SHORE),
        ("MapBlocked", cf::MAP_BLOCKED),
        ("BlendEdge", cf::BLEND_EDGE),
        ("BlendNear", cf::BLEND_NEAR_EDGE),
        ("Building", cf::BUILDING),
        ("BuildingField", cf::BUILDING_FIELD),
        ("Object", cf::OBJECT),
        ("Apron", cf::APRON),
    ];
    let mut results = HashMap::new();
    for (name, bit) in names {
        let (both, ours, theirs) = bit_counts(&grid, &lane, bit);
        println!("{name:14} both {both:7}  ours only {ours:6}  engine only {theirs:6}");
        results.insert(name, (both, ours, theirs));
    }

    // Path bits, the whole flag word and the sector partition. Two bits of the word are left out
    // of the exact comparison: Figure (no figures are placed here) and Check, the labelling's
    // scratch mark, which the engine's incremental split (0x0074E250) leaves set or clear along
    // the contour it walks around each newly blocked cell; that walk is not reproduced.
    let size = grid.size();
    let loose = cf::FIGURE | cf::CHECK;
    let (mut bits_equal, mut flags_equal, mut check_differs, mut cells) = (0u32, 0u32, 0u32, 0u32);
    let mut ours_to_theirs: HashMap<u16, u16> = HashMap::new();
    let mut theirs_to_ours: HashMap<u16, u16> = HashMap::new();
    let (mut sector_consistent, mut sector_cells) = (0u32, 0u32);
    for y in 0..size {
        for x in 0..size {
            let ours = grid.cell(Cell::new(x, y)).unwrap();
            let theirs = lane.record(usize::from(x), usize::from(y)).unwrap();
            cells += 1;
            bits_equal += u32::from(ours.path_bits == theirs.path_bits());
            flags_equal += u32::from(ours.flags & !loose == theirs.flag_bits() & !loose);
            check_differs += u32::from((ours.flags ^ theirs.flag_bits()) & cf::CHECK != 0);
            if ours.sector != 0 || theirs.sector() != 0 {
                sector_cells += 1;
                let a = *ours_to_theirs.entry(ours.sector).or_insert(theirs.sector());
                let b = *theirs_to_ours.entry(theirs.sector()).or_insert(ours.sector);
                if a == theirs.sector() && b == ours.sector {
                    sector_consistent += 1;
                }
            }
        }
    }
    println!("path bits equal on {bits_equal} of {cells} cells");
    println!("flag words equal (Figure, Check aside) on {flags_equal} of {cells} cells");
    println!("Check differs on {check_differs} cells");
    println!("sector partition consistent on {sector_consistent} of {sector_cells} cells");

    // With the object and building footprints in, every modelled bit matches the engine's array
    // cell for cell, and so do the path bits and the sector partition.
    for (name, _) in names {
        let (both, ours, theirs) = results[name];
        assert_eq!((ours, theirs), (0, 0), "{name}: {both} cells agree");
    }
    assert_eq!(results["Building"].0, 10, "the ten building anchors");
    assert_eq!(results["Object"].0, 1721, "the placed object anchors");
    assert_eq!(bits_equal, cells, "path bits");
    assert_eq!(flags_equal, cells, "flag words");
    assert_eq!(sector_consistent, sector_cells, "sector partition");
    // Measured 144 (of 262,144); a guard against regressions, not a target.
    assert!(
        check_differs <= 144,
        "Check differs on {check_differs} cells"
    );
}
