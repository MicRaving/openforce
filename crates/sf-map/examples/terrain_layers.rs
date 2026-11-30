// SPDX-License-Identifier: GPL-3.0-or-later
//! A measurement, not a gate: which map layer is the height field?
//!
//! `sf-map` reads chunk `0x2` (one byte per cell) as the heightmap and the `(row<<16)|6` slot
//! columns (one u16 per cell) as opaque samples. The engine's map loader (docs/spec/MAP-01.md)
//! says the opposite: `0x2` is the per-cell tile type and the slot columns are the heights. A
//! height field is smooth (neighbours differ by little) and takes many values; a tile-type layer
//! is piecewise constant with few distinct values. This prints both statistics for a map and
//! writes both layers as greyscale PGM images to look at.
//!
//! Run: `cargo run -p sf-map --example terrain_layers -- <file.map> [out_dir]`

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::collections::BTreeSet;
use std::io::Write;
use std::path::{Path, PathBuf};

use sf_map::MapDocument;

struct Stats {
    distinct: usize,
    min: u32,
    max: u32,
    /// Mean absolute difference to the right and lower neighbour.
    mean_step: f64,
    /// Share of neighbour pairs that are exactly equal.
    equal_share: f64,
}

fn stats(grid: &[u32], size: usize) -> Stats {
    let distinct: BTreeSet<u32> = grid.iter().copied().collect();
    let (mut sum, mut equal, mut pairs) = (0u64, 0u64, 0u64);
    for y in 0..size {
        for x in 0..size {
            let v = grid[y * size + x];
            for (nx, ny) in [(x + 1, y), (x, y + 1)] {
                if nx < size && ny < size {
                    let w = grid[ny * size + nx];
                    sum += u64::from(v.abs_diff(w));
                    equal += u64::from(v == w);
                    pairs += 1;
                }
            }
        }
    }
    Stats {
        distinct: distinct.len(),
        min: *distinct.first().unwrap_or(&0),
        max: *distinct.last().unwrap_or(&0),
        mean_step: sum as f64 / pairs.max(1) as f64,
        equal_share: equal as f64 / pairs.max(1) as f64,
    }
}

fn write_pgm(path: &Path, grid: &[u32], size: usize) {
    let (lo, hi) = grid
        .iter()
        .fold((u32::MAX, 0), |(lo, hi), &v| (lo.min(v), hi.max(v)));
    let span = (hi - lo).max(1) as f64;
    let mut f = std::fs::File::create(path).unwrap();
    write!(f, "P5\n{size} {size}\n255\n").unwrap();
    let bytes: Vec<u8> = grid
        .iter()
        .map(|&v| ((v - lo) as f64 / span * 255.0) as u8)
        .collect();
    f.write_all(&bytes).unwrap();
}

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let map = PathBuf::from(
        args.get(1)
            .expect("usage: terrain_layers <file.map> [out_dir]"),
    );
    let out = PathBuf::from(
        args.get(2)
            .map(String::as_str)
            .unwrap_or("target/terrain_layers"),
    );
    std::fs::create_dir_all(&out).unwrap();

    let doc = MapDocument::load(&map).expect("map parses");
    let size = doc.map_size().expect("map has chunk 0x2") as usize;

    // Chunk 0x2: one byte per cell after the u16 size and a u8.
    let cells = &doc.tile_layer_chunk().unwrap().payload[3..3 + size * size];
    let chunk2: Vec<u32> = cells.iter().map(|&b| u32::from(b)).collect();

    // Slot columns (row << 16) | 6: one u16 per cell of that row.
    let mut slots = vec![0u32; size * size];
    let mut rows = 0;
    for c in doc.chunks_with(sf_map::CHUNK_SLOT) {
        let row = c.slot as usize;
        if row >= size {
            continue;
        }
        for x in 0..size.min(c.payload.len() / 2) {
            slots[row * size + x] =
                u32::from(u16::from_le_bytes([c.payload[2 * x], c.payload[2 * x + 1]]));
        }
        rows += 1;
    }

    println!(
        "{}: map size {size}, {rows} slot-column rows",
        map.display()
    );
    for (name, grid) in [
        ("chunk 0x2 (u8/cell)", &chunk2),
        ("slot columns (u16/cell)", &slots),
    ] {
        let s = stats(grid, size);
        println!(
            "{name:26} distinct {:6}  range {:5}..{:5}  mean neighbour step {:8.3}  equal neighbours {:5.1} %",
            s.distinct, s.min, s.max, s.mean_step, s.equal_share * 100.0
        );
    }
    write_pgm(&out.join("chunk2.pgm"), &chunk2, size);
    write_pgm(&out.join("slots.pgm"), &slots, size);
    println!("images: {}", out.display());
}
