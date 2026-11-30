// SPDX-License-Identifier: GPL-3.0-or-later
//! The shipped maps' monument records (round 23, `monumentdata23`): every `0x1E` special of
//! every `.map` under the corpus, listed as `(cell, kind, angle, capacity)`, with the three
//! questions of the owner's 2026-11-27 sighting ("overlapping monuments in water") answered
//! against the data itself:
//!
//! * two records on one cell (a duplicate the loader would fold into one anchor);
//! * a monument whose anchor cell is water (`MapGrid`'s `WATER` flag, the same flag the water
//!   surface and the swimming rules read);
//! * two records whose **engine footprints** meet — the rotated solid mask and the `0x12` row
//!   rect it bounds (SAVE-01-54): no two monuments share a solid cell or even a row rect in any
//!   shipped map; seven monument rows share a rect with a bindstone, the shipped layout's own
//!   pairing (the stone the player binds at stands on the monument's ring).
//!
//! Skips without the corpus. The record shape is `{x, y, kind, angle, capacity}`: the `+4` word
//! is the chunk-2050 object id and `+6` the drawn angle (`sf_map::views::SpecialPlacement`).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::map::{cell_flags, MapGrid};
use sf_game::rts::objects::MapObjects;
use sf_game::Cell;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Every `.map` under the corpus' `map/` tree (and the editor's), sorted.
fn corpus_maps() -> Vec<PathBuf> {
    fn walk(dir: &Path, out: &mut Vec<PathBuf>, depth: u32) {
        if depth > 4 {
            return;
        }
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                walk(&path, out, depth + 1);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("map"))
            {
                out.push(path);
            }
        }
    }
    let Ok(root) = std::env::var("SPELLFORCE_CORPUS") else {
        return Vec::new();
    };
    let root = PathBuf::from(root);
    let mut out = Vec::new();
    walk(&root.join("map"), &mut out, 0);
    out.sort();
    out
}

/// One placed special and the rectangle of its **engine footprint** (the rotated solid mask's
/// bounding box, SAVE-01-54), as `(x0, y0, x1, y1)` on the map.
#[derive(Clone, Copy)]
struct Placed {
    kind: u16,
    cell: Cell,
    angle: u16,
    rect: (i32, i32, i32, i32),
}

/// The catalogue's rectangle for a placed special: the bounding box of its solid mask at its
/// angle around the anchor (SAVE-01-54; the engine's `0x12` row rect). `None` when the catalogue
/// has no outline for the kind.
fn footprint_rect(
    catalog: &sf_game::footprint::FootprintCatalog,
    kind: u16,
    x: u16,
    y: u16,
    angle: u16,
) -> Option<(i32, i32, i32, i32)> {
    let shape = catalog.objects.get(&kind)?;
    let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
    for (dx, dy, bits) in shape.mask(angle).cells() {
        if bits & sf_game::footprint::mask_bits::SOLID != 0 {
            x0 = x0.min(dx);
            y0 = y0.min(dy);
            x1 = x1.max(dx);
            y1 = y1.max(dy);
        }
    }
    (x0 <= x1).then(|| {
        (
            i32::from(x) + x0,
            i32::from(y) + y0,
            i32::from(x) + x1,
            i32::from(y) + y1,
        )
    })
}

#[test]
fn every_shipped_monument_record_is_listed_and_the_data_is_clean() {
    let maps = corpus_maps();
    if maps.is_empty() {
        eprintln!("skipped: SPELLFORCE_CORPUS absent");
        return;
    }
    let empty = BTreeMap::new();
    let mut monuments = 0usize;
    let mut bindstones = 0usize;
    let mut on_water: Vec<String> = Vec::new();
    let mut duplicate_cells: Vec<String> = Vec::new();
    let mut maps_with_records = 0usize;
    for path in &maps {
        let Ok(doc) = sf_map::MapDocument::load(path) else {
            continue;
        };
        let objects = MapObjects::from_map(&doc, &empty);
        if objects.specials.is_empty() {
            continue;
        }
        maps_with_records += 1;
        let grid = MapGrid::from_map(&doc).expect("the map's grid");
        let name = path
            .strip_prefix(
                std::env::var_os("SPELLFORCE_CORPUS")
                    .map(PathBuf::from)
                    .unwrap_or_default(),
            )
            .unwrap_or(path)
            .to_string_lossy()
            .replace('\\', "/");
        println!("== {name}");
        let mut cells: BTreeMap<Cell, Vec<(&str, u16)>> = BTreeMap::new();
        for s in &objects.specials {
            let kind = s.kind;
            if kind == 0x301 {
                bindstones += 1;
            } else {
                monuments += 1;
            }
            println!(
                "   cell=({},{}) kind=0x{kind:03X} angle={} capacity={}",
                s.cell.x, s.cell.y, s.angle, s.capacity
            );
            cells.entry(s.cell).or_default().push(("special", kind));
            if grid.flags(s.cell) & cell_flags::WATER != 0 {
                on_water.push(format!(
                    "{name}: kind 0x{kind:03X} at ({}, {})",
                    s.cell.x, s.cell.y
                ));
            }
        }
        for (cell, list) in &cells {
            if list.len() > 1 {
                duplicate_cells.push(format!(
                    "{name}: cell ({}, {}) carries {} records",
                    cell.x,
                    cell.y,
                    list.len()
                ));
            }
        }
    }
    println!(
        "\n{} maps carry specials: {monuments} monuments and {bindstones} bindstones",
        maps_with_records
    );
    println!("anchors on water: {}", on_water.len());
    for line in &on_water {
        println!("  WATER {line}");
    }
    println!("duplicate cells: {}", duplicate_cells.len());
    for line in &duplicate_cells {
        println!("  DUPLICATE {line}");
    }
    assert!(maps_with_records > 100, "the corpus walk found the maps");
    assert!(
        duplicate_cells.is_empty(),
        "no shipped map places two specials on one cell: {duplicate_cells:?}"
    );
    assert!(
        on_water.is_empty(),
        "no shipped map places a monument or bindstone on a water cell: {on_water:?}"
    );
}

/// The engine's own footprints (chunk 2050 `OutlineCount` + chunk 2057, `FootprintCatalog`): the
/// solid cells of each monument kind, how many shipped placements have two specials' solid cells
/// on one cell, and how many *rectangles* (the `0x12` row rect, SAVE-01-54) intersect. A bindstone
/// is placed inside a race monument's rectangle by design (the stone the player binds at stands on
/// the monument's ring), so those are reported; no two **monuments** share a solid cell.
#[test]
fn the_monuments_footprints_are_the_catalogs() {
    let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
        eprintln!("skipped: SPELLFORCE_INSTALL absent");
        return;
    };
    let Ok(db) = sf_data::Database::load(&Path::new(&install).join("data/GameData.cff")) else {
        eprintln!("skipped: no GameData.cff");
        return;
    };
    let catalog = sf_game::footprint::FootprintCatalog::from_database(&db);
    for kind in [0x301u16, 0x303, 0x304, 0x305, 0x306, 0x307, 0x308, 0x309] {
        let Some(shape) = catalog.objects.get(&kind) else {
            println!("kind 0x{kind:03X}: no footprint row");
            continue;
        };
        let mask = shape.mask(0);
        let mut solid = 0;
        let (mut x0, mut y0, mut x1, mut y1) = (i32::MAX, i32::MAX, i32::MIN, i32::MIN);
        for (dx, dy, bits) in mask.cells() {
            if bits & sf_game::footprint::mask_bits::SOLID != 0 {
                solid += 1;
                x0 = x0.min(dx);
                y0 = y0.min(dy);
                x1 = x1.max(dx);
                y1 = y1.max(dy);
            }
        }
        println!(
            "kind 0x{kind:03X}: {solid} solid cells, bbox dx {x0}..{x1} dy {y0}..{y1}, {} slot cells, flags {}, outline_count {}",
            mask.slot_offsets().len(),
            shape.flags,
            shape.outline_count
        );
    }
    // The retail save's own special rects (`MicRaving~027_sharrowdale.sav`, the owner's six-race
    // save, dump `027_sharrowdale.sav`): `{cell, angle, rect}`. The engine writes the bounding box
    // of the rotated solid mask around the anchor, so the catalogue must reproduce every one.
    // (`fresh::special_rect`'s old constant — 11x11 for every monument, an 8-face step for a
    // bindstone — matches none of the ones that are not 11x11 at a 45-degree angle.)
    let retail = [
        (0x306u16, 80u16, 201u16, 29u16, [77u16, 198, 83, 204]),
        (0x308, 157, 191, 289, [155, 189, 160, 194]),
        (0x307, 78, 109, 135, [73, 104, 81, 112]),
        (0x303, 446, 180, 319, [441, 175, 451, 185]),
        (0x305, 302, 229, 90, [298, 226, 304, 232]),
        (0x304, 374, 268, 5, [371, 266, 377, 271]),
        (0x309, 154, 282, 0, [150, 279, 158, 286]),
        (0x301, 390, 217, 65, [390, 217, 390, 218]),
        (0x301, 172, 250, 0, [172, 250, 173, 250]),
        (0x309, 410, 342, 319, [406, 338, 414, 346]),
    ];
    for (kind, x, y, angle, rect) in retail {
        let derived = footprint_rect(&catalog, kind, x, y, angle)
            .unwrap_or_else(|| panic!("0x{kind:03X} footprint"));
        println!(
            "retail 0x{kind:03X} ({x},{y}) angle {angle}: save rect {rect:?}, mask bbox {derived:?}"
        );
        assert_eq!(
            [derived.0, derived.1, derived.2, derived.3],
            rect.map(i32::from),
            "0x{kind:03X} at angle {angle}: the catalogue's solid bbox is the save's rect"
        );
    }
    let mut shared = 0usize;
    let mut monument_shared = 0usize;
    let (mut monument_rects, mut mixed_rects) = (0usize, 0usize);
    for path in corpus_maps() {
        let Ok(doc) = sf_map::MapDocument::load(&path) else {
            continue;
        };
        let objects = MapObjects::from_map(&doc, &BTreeMap::new());
        let mut cells: BTreeMap<Cell, Vec<u16>> = BTreeMap::new();
        let mut rects: Vec<Placed> = Vec::new();
        for s in &objects.specials {
            let Some(shape) = catalog.objects.get(&s.kind) else {
                continue;
            };
            if let Some(rect) = footprint_rect(&catalog, s.kind, s.cell.x, s.cell.y, s.angle) {
                rects.push(Placed {
                    kind: s.kind,
                    cell: s.cell,
                    angle: s.angle,
                    rect,
                });
            }
            for (dx, dy, bits) in shape.mask(s.angle).cells() {
                if bits & sf_game::footprint::mask_bits::SOLID == 0 {
                    continue;
                }
                let (x, y) = (i32::from(s.cell.x) + dx, i32::from(s.cell.y) + dy);
                if x < 0 || y < 0 {
                    continue;
                }
                cells
                    .entry(Cell::new(x as u16, y as u16))
                    .or_default()
                    .push(s.kind);
            }
        }
        for (cell, kinds) in &cells {
            if kinds.len() > 1 {
                shared += 1;
                if kinds.iter().filter(|k| **k != 0x301).count() > 1 {
                    monument_shared += 1;
                    println!(
                        "TWO MONUMENTS share cell ({}, {}): {kinds:?}",
                        cell.x, cell.y
                    );
                }
            }
        }
        for i in 0..rects.len() {
            for j in (i + 1)..rects.len() {
                let (a, b) = (rects[i], rects[j]);
                let (r0, r1) = (a.rect, b.rect);
                if r0.0 <= r1.2 && r1.0 <= r0.2 && r0.1 <= r1.3 && r1.1 <= r0.3 {
                    if a.kind != 0x301 && b.kind != 0x301 {
                        monument_rects += 1;
                        println!(
                            "TWO MONUMENT RECTS overlap: 0x{:03X} ({},{}) angle {} vs 0x{:03X} ({},{}) angle {}",
                            a.kind, a.cell.x, a.cell.y, a.angle, b.kind, b.cell.x, b.cell.y, b.angle
                        );
                    } else {
                        mixed_rects += 1;
                        println!(
                            "MONUMENT RECT holds a bindstone: 0x{:03X} ({},{}) angle {} vs 0x{:03X} ({},{}) angle {}",
                            a.kind, a.cell.x, a.cell.y, a.angle, b.kind, b.cell.x, b.cell.y, b.angle
                        );
                    }
                }
            }
        }
    }
    println!("cells where two specials' solid footprints meet: {shared}");
    println!(
        "overlapping row rects: {monument_rects} monument-monument, {mixed_rects} with a bindstone"
    );
    assert_eq!(
        monument_shared, 0,
        "no shipped map maps two monuments onto one solid cell"
    );
}
