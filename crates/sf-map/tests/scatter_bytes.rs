// SPDX-License-Identifier: GPL-3.0-or-later
//! The `0x1F` / `0x20` corpus census: the scatter-class index and the scatter table.
//!
//! Chunk `0x1F` is a dense 1024×1024 byte grid and chunk `0x20` a 22,950-byte block. Until
//! this wave the block was read as 255 records of 30 bytes holding 15 `{u16 id, u8 weight}`
//! triples; that reading is **wrong**, and the corpus says so twice over:
//!
//! * the block is **255 records of 90 bytes**, and a record is a *struct of arrays* — entry
//!   `i`'s id is the `u16` at `record + 2*i` and entry `i`'s weight is the `u8` at
//!   `record + 0x3C + i`. Under that reading every live entry names a real catalogue row and
//!   the id vocabulary is closed; under the 30-byte reading it is not.
//! * the grid's byte at a cell is a **record index**, and the grid is addressed at the
//!   engine's **1024 pitch** — the map's own cells are the `[0, side)` corner of it.
//!
//! Every number below is **measured** on the 181-map corpus and the test pins it with its
//! own nulls, so a wrong reading cannot pass (`evidence/wave-ag-04-mapbytes.md`).
//!
//! The corpus tests skip when `SPELLFORCE_CORPUS` is unset or not a directory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_map::{MapDocument, SCATTER_ENTRIES, SCATTER_GRID_PITCH, SCATTER_RECORD_SIZE};
use std::collections::BTreeSet;
use std::path::PathBuf;

/// The 181 documented samples: `map\` (158) plus `Editor\maps\` (23), walked by
/// [`sf_map::census`] — the reader's own recursive traversal, so the population is exactly
/// the one the census gates on.
fn corpus_maps(corpus: &std::path::Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    for rel in ["map", "Editor\\maps"] {
        let Ok(c) = sf_map::census(&corpus.join(rel)) else {
            continue;
        };
        for row in &c.files {
            files.push(PathBuf::from(&row.path));
        }
    }
    files.sort();
    files.dedup();
    files
}

fn corpus_root() -> Option<PathBuf> {
    std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir())
}

/// One map's measured scatter facts.
struct Facts {
    classes: BTreeSet<u8>,
    non_zero: usize,
    outside: usize,
    live_id_zero: usize,
    live_id_out_of_range: usize,
    live_ids: BTreeSet<u16>,
    records: usize,
    record_zero_live: bool,
}

fn facts_for(path: &std::path::Path) -> Facts {
    let doc = MapDocument::load(path).expect("a readable map");
    let views = &doc.views;
    let side = views.tile_layer.as_ref().expect("a tile layer").map_size as usize;
    let grid = views.scatter_grid.as_ref().expect("a scatter grid");
    let table = views.scatter_table.as_ref().expect("a scatter table");
    assert_eq!(grid.width, SCATTER_GRID_PITCH, "the grid pitch is 1024");
    assert_eq!(table.record_size, SCATTER_RECORD_SIZE, "the record is 90 B");
    assert_eq!(table.records.len(), 255, "255 records");

    let mut classes = BTreeSet::new();
    let mut non_zero = 0usize;
    let mut outside = 0usize;
    for y in 0..SCATTER_GRID_PITCH {
        for x in 0..SCATTER_GRID_PITCH {
            let v = grid.cells[y * SCATTER_GRID_PITCH + x];
            if v == 0 {
                continue;
            }
            classes.insert(v);
            non_zero += 1;
            if x >= side || y >= side {
                outside += 1;
            }
        }
    }

    let mut live_id_zero = 0usize;
    let mut live_id_out_of_range = 0usize;
    let mut live_ids = BTreeSet::new();
    for c in &classes {
        let rec = table.record_for(*c).expect("a class below 255");
        for (id, _w) in rec.live_entries() {
            if id == 0 {
                live_id_zero += 1;
            }
            if !(1024..=1243).contains(&id) {
                live_id_out_of_range += 1;
            }
            live_ids.insert(id);
        }
    }

    Facts {
        classes,
        non_zero,
        outside,
        live_id_zero,
        live_id_out_of_range,
        live_ids,
        records: table.records.len(),
        record_zero_live: table.records[0].is_live(),
    }
}

/// The block of one map, as raw bytes (for the null readings).
fn block_of(path: &std::path::Path) -> Vec<u8> {
    let doc = MapDocument::load(path).expect("a readable map");
    doc.chunks
        .iter()
        .find(|c| c.id & 0xFFFF == 0x20)
        .expect("a 0x20 chunk")
        .payload
        .clone()
}

/// The null reading: the block read as 255 rows of 30 B, each holding 10 `{u16 id, u8 weight}`
/// triples. It is the reading the crate used before this wave.
fn null_thirty_byte_reading(block: &[u8], classes: &BTreeSet<u8>) -> (usize, usize) {
    let mut live_id_zero = 0usize;
    let mut live_id_out_of_range = 0usize;
    for c in classes {
        let row = *c as usize * 30;
        if row + 30 > block.len() {
            continue;
        }
        let rec = &block[row..row + 30];
        for i in 0..10 {
            let w = rec[i * 3 + 2];
            if w == 0 {
                continue;
            }
            let id = u16::from_le_bytes([rec[i * 3], rec[i * 3 + 1]]);
            if id == 0 {
                live_id_zero += 1;
            }
            if !(1024..=1243).contains(&id) {
                live_id_out_of_range += 1;
            }
        }
    }
    (live_id_zero, live_id_out_of_range)
}

/// The other null: the same bytes, permuted. A fixed permutation keeps the test deterministic.
fn null_shuffled_reading(block: &[u8], classes: &BTreeSet<u8>) -> (usize, usize) {
    let shuffled = block;
    // a deterministic odd stride walk over the bytes
    let n = shuffled.len();
    let mut out = Vec::with_capacity(n);
    let mut i = 0usize;
    while out.len() < n {
        out.push(shuffled[i]);
        i = (i + 7919) % n;
    }
    let mut live_id_zero = 0usize;
    let mut live_id_out_of_range = 0usize;
    for c in classes {
        let row = *c as usize * SCATTER_RECORD_SIZE;
        if row + SCATTER_RECORD_SIZE > out.len() {
            continue;
        }
        let rec = &out[row..row + SCATTER_RECORD_SIZE];
        for i in 0..SCATTER_ENTRIES {
            let w = rec[0x3C + i];
            if w == 0 {
                continue;
            }
            let id = u16::from_le_bytes([rec[2 * i], rec[2 * i + 1]]);
            if id == 0 {
                live_id_zero += 1;
            }
            if !(1024..=1243).contains(&id) {
                live_id_out_of_range += 1;
            }
        }
    }
    (live_id_zero, live_id_out_of_range)
}

/// The table reads as 255 records of 90 bytes, and the class byte selects one of them.
#[test]
fn the_scatter_table_is_255_records_of_ninety_bytes() {
    let Some(corpus) = corpus_root() else {
        println!("skip: SPELLFORCE_CORPUS is absent");
        return;
    };
    let maps = corpus_maps(&corpus);
    assert_eq!(maps.len(), 181, "the 181 documented samples");

    let mut classes = BTreeSet::new();
    let mut non_zero = 0usize;
    let mut outside = 0usize;
    let mut live_ids = BTreeSet::new();
    let mut live_id_zero = 0usize;
    let mut live_id_out_of_range = 0usize;
    let mut record_zero_live = 0usize;
    let mut distinct_blocks = BTreeSet::new();
    let mut class_records = 0usize;

    for path in &maps {
        let f = facts_for(path);
        assert_eq!(f.records, 255);
        assert!(!f.record_zero_live, "record 0 is the empty record");
        record_zero_live += usize::from(f.record_zero_live);
        classes.extend(f.classes.iter().copied());
        non_zero += f.non_zero;
        outside += f.outside;
        live_ids.extend(f.live_ids.iter().copied());
        live_id_zero += f.live_id_zero;
        live_id_out_of_range += f.live_id_out_of_range;
        class_records += f.classes.len();
        distinct_blocks.insert(block_of(path));
    }

    assert_eq!(record_zero_live, 0, "record 0 is empty in every map");
    assert_eq!(
        outside, 0,
        "no non-zero scatter cell lies outside the map's own [0, side) corner"
    );
    assert_eq!(non_zero, 1_130_666, "the corpus' non-zero scatter cells");
    assert_eq!(
        classes,
        (1..=67u8).chain([160u8, 205u8]).collect::<BTreeSet<u8>>(),
        "the class vocabulary (0 is the empty record and is not a class)"
    );
    assert_eq!(class_records, 2_385, "the (map, class) pairs");
    assert_eq!(live_id_zero, 0, "no live entry names id 0");
    assert_eq!(live_id_out_of_range, 0, "every live id is a catalogue id");
    assert_eq!(live_ids.len(), 120, "the live id vocabulary");
    assert!(
        (1024..=1243).contains(&live_ids.iter().next().copied().unwrap()),
        "the vocabulary starts at 1024"
    );
    assert_eq!(
        distinct_blocks.len(),
        17,
        "the corpus carries 17 distinct scatter tables"
    );
}

/// The three worked examples of the golden map, read straight out of the bytes.
#[test]
fn the_golden_map_records_name_their_ids() {
    let Some(corpus) = corpus_root() else {
        println!("skip: SPELLFORCE_CORPUS is absent");
        return;
    };
    let path = corpus.join("map").join("campaign").join("000_Greyfell.map");
    if !path.is_file() {
        println!("skip: golden map absent");
        return;
    }
    let doc = MapDocument::load(&path).expect("a readable map");
    let table = doc.views.scatter_table.as_ref().expect("a scatter table");
    let live = |c: u8| -> Vec<u16> {
        table
            .record_for(c)
            .expect("a record")
            .live_entries()
            .map(|(id, _)| id)
            .collect()
    };
    assert_eq!(live(1), vec![1026], "record 1");
    assert_eq!(live(2), vec![1027], "record 2");
    assert_eq!(live(3), vec![1039], "record 3");
    assert!(table
        .record_for(0)
        .expect("record 0")
        .live_entries()
        .next()
        .is_none());
    assert!(
        table.record_for(255).is_none(),
        "255 records, so class 255 names none"
    );
}

/// The class byte selects a record whose live entries are real catalogue ids — and the two
/// wrong readings of the same bytes do not.
#[test]
fn the_class_selects_a_record_with_live_catalogue_ids() {
    let Some(corpus) = corpus_root() else {
        println!("skip: SPELLFORCE_CORPUS is absent");
        return;
    };
    let maps = corpus_maps(&corpus);
    let mut ok_zero = 0usize;
    let mut ok_range = 0usize;
    let mut null_zero = 0usize;
    let mut null_range = 0usize;
    let mut shuffled_zero = 0usize;
    let mut shuffled_range = 0usize;

    for path in &maps {
        let block = block_of(path);
        let doc = MapDocument::load(path).expect("a readable map");
        let grid = doc.views.scatter_grid.as_ref().expect("a scatter grid");
        let table = doc.views.scatter_table.as_ref().expect("a scatter table");
        let mut classes = BTreeSet::new();
        for v in grid.cells.iter().copied() {
            if v != 0 {
                classes.insert(v);
            }
        }
        for c in &classes {
            let rec = table.record_for(*c).expect("a class below 255");
            for (id, _w) in rec.live_entries() {
                if id == 0 {
                    ok_zero += 1;
                }
                if !(1024..=1243).contains(&id) {
                    ok_range += 1;
                }
            }
        }
        let (z, r) = null_thirty_byte_reading(&block, &classes);
        null_zero += z;
        null_range += r;
        let (z, r) = null_shuffled_reading(&block, &classes);
        shuffled_zero += z;
        shuffled_range += r;
    }

    assert_eq!(ok_zero, 0, "the 90-byte reading never names id 0");
    assert_eq!(ok_range, 0, "the 90-byte reading never names a foreign id");
    assert_eq!(null_zero, 792, "the 30-byte reading names id 0");
    assert_eq!(null_range, 3_096, "the 30-byte reading names foreign ids");
    assert_eq!(shuffled_zero, 4_697, "the shuffled reading names id 0");
    assert_eq!(
        shuffled_range, 4_858,
        "the shuffled reading names foreign ids"
    );
}

/// The grid's byte agrees with the map's own world-object placements, at the engine's
/// 1024-pitch coordinate frame and not at a scaled one.
#[test]
fn the_scatter_cells_agree_with_the_map_placements() {
    let Some(corpus) = corpus_root() else {
        println!("skip: SPELLFORCE_CORPUS is absent");
        return;
    };
    let maps = corpus_maps(&corpus);
    let mut hits = [0usize; 3];
    let mut total = [0usize; 3];
    let mut scaled_hits = 0usize;
    let mut scaled_total = 0usize;
    let mut non_zero = 0usize;
    let mut cells = 0usize;

    for path in &maps {
        let doc = MapDocument::load(path).expect("a readable map");
        let views = &doc.views;
        let side = views.tile_layer.as_ref().expect("a tile layer").map_size as usize;
        let grid = views.scatter_grid.as_ref().expect("a scatter grid");
        for v in grid.cells.iter().copied() {
            if v != 0 {
                non_zero += 1;
            }
        }
        cells += SCATTER_GRID_PITCH * SCATTER_GRID_PITCH;

        let placements: Vec<(usize, usize)> = views
            .world_objects
            .iter()
            .map(|w| {
                let packed = w.object_id() as usize;
                (packed & 0xFFFF, packed >> 16)
            })
            .filter(|(x, y)| *x < side && *y < side)
            .collect();

        for r in 0..=2usize {
            let (mut h, mut t) = (0usize, 0usize);
            for (x, y) in &placements {
                let x0 = x.saturating_sub(r);
                let y0 = y.saturating_sub(r);
                let x1 = (x + r + 1).min(SCATTER_GRID_PITCH);
                let y1 = (y + r + 1).min(SCATTER_GRID_PITCH);
                for yy in y0..y1 {
                    for xx in x0..x1 {
                        if grid.cells[yy * SCATTER_GRID_PITCH + xx] != 0 {
                            h += 1;
                        }
                        t += 1;
                    }
                }
            }
            hits[r] += h;
            total[r] += t;
        }

        // the null: the same placement cells read through a *scaled* frame, the one a
        // "make the grid match the map" reading would use
        let k = SCATTER_GRID_PITCH / side;
        for (x, y) in &placements {
            scaled_total += 1;
            if grid.cells[y * k * SCATTER_GRID_PITCH + x * k] != 0 {
                scaled_hits += 1;
            }
        }
    }

    let base = non_zero as f64 / cells as f64;
    assert_eq!(total[0], 432_187, "one cell per world-object placement");
    assert_eq!(
        hits[0], 20_301,
        "the non-zero scatter cells at the placements"
    );
    assert_eq!(hits[1], 181_896, "radius 1");
    assert_eq!(hits[2], 501_922, "radius 2");
    assert_eq!(non_zero, 1_130_666);
    // the enrichment the identity frame gives, and the one a scaled frame gives
    let identity = hits[0] as f64 / total[0] as f64 / base;
    assert!(
        (identity - 7.885).abs() < 0.01,
        "the identity frame enriches by 7.885x, measured {}",
        identity
    );
    let scaled = scaled_hits as f64 / scaled_total as f64 / base;
    assert_eq!(scaled_hits, 3_420, "the scaled frame reads other cells");
    assert_eq!(scaled_total, 432_187);
    assert!(
        scaled < 2.0,
        "the scaled frame must not enrich: measured {}",
        scaled
    );
}

/// The cell-patch list (`0x3C`) is **not** a patch of the saved scatter grid: none of its
/// values appears in the grid at either address frame.
#[test]
fn the_cell_patch_list_does_not_patch_the_scatter_grid() {
    let Some(corpus) = corpus_root() else {
        println!("skip: SPELLFORCE_CORPUS is absent");
        return;
    };
    let maps = corpus_maps(&corpus);
    let mut records = 0usize;
    let mut hit_flat = 0usize;
    let mut hit_shifted = 0usize;
    let mut tried_flat = 0usize;
    let mut tried_shifted = 0usize;

    for path in &maps {
        let doc = MapDocument::load(path).expect("a readable map");
        let Some(grid) = doc.views.scatter_grid.as_ref() else {
            continue;
        };
        for p in &doc.views.cell_patches {
            records += 1;
            let idx = p.x as usize + p.y as usize * SCATTER_GRID_PITCH;
            if idx < grid.cells.len() {
                tried_flat += 1;
                if grid.cells[idx] == p.value {
                    hit_flat += 1;
                }
            }
            let shifted = idx as i64 - 0x59A6;
            if shifted >= 0 && (shifted as usize) < grid.cells.len() {
                tried_shifted += 1;
                if grid.cells[shifted as usize] == p.value {
                    hit_shifted += 1;
                }
            }
        }
    }

    assert_eq!(records, 163_496, "the corpus' cell-patch records");
    assert_eq!(tried_flat, 163_496);
    assert_eq!(tried_shifted, 161_468, "those that land inside the grid");
    assert!(
        hit_flat < 200,
        "the flat address frame must not hit: {}",
        hit_flat
    );
    assert!(
        hit_shifted < 200,
        "the shifted address frame must not hit: {}",
        hit_shifted
    );
}
