// SPDX-License-Identifier: GPL-3.0-or-later
//! Measure the terrain facts the corpus test then pins down.
//!
//! `cargo run --example terrain_measure -- <install>`
//!
//! Reads every map of the install and prints, per property, the worst case over the corpus: the
//! level table against the record's count, the max-pyramid rule, how far an object's own position
//! is from the height at its cell, and how a water region sits against the ground.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

fn main() {
    let Some(install) = std::env::args_os().nth(1).map(PathBuf::from) else {
        eprintln!("usage: terrain_measure <install folder>");
        return;
    };
    let mut mount = sf2_pak::Mount::new();
    for dir in ["base/pak", "addon1/pak", "addon2/pak", "pak"] {
        let path = install.join(dir);
        if path.is_dir() {
            mount
                .mount_dir(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }
    mount.mount_loose(&install);
    let keys: Vec<&str> = mount
        .keys()
        .into_iter()
        .filter(|key| key.to_ascii_lowercase().ends_with(".map"))
        .collect();

    let mut maps = 0usize;
    let mut pyramid_failures = 0usize;
    let mut nearest_hist = [0usize; 6];
    let mut interp_hist = [0usize; 6];
    let mut rows: Vec<(String, String)> = Vec::new();

    for key in &keys {
        let image = mount.read(key).unwrap_or_else(|e| panic!("{key}: {e}"));
        let map = sf2_map::Map::parse(&image).unwrap_or_else(|e| panic!("{key}: {e}"));
        let Some(chunk) = map.chunk(1000) else {
            continue;
        };
        let world = sf2_map::WorldRecord::parse(chunk.raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1000: {e}"));
        let terrain = world
            .height_grid()
            .unwrap_or_else(|e| panic!("{key}: height grid: {e}"));
        for (index, object) in world.objects().iter().enumerate() {
            let view = object.terrain().expect("a terrain view");
            let table = object.levels();
            // The second object's level 1 is a second surface, not a maximum of its level 0
            // (`docs/spec/SF2-MAP.md` SF2-MAP-TERRAIN), so its chain starts one level later.
            let from = if index == 0 { 1 } else { 2 };
            for level in from..table.len() {
                let current = table.level(level).expect("the level");
                let previous = table.level(level - 1).expect("the level before");
                let scale_x = previous.width() as usize / current.width() as usize;
                let scale_y = previous.height() as usize / current.height() as usize;
                let mut bad = 0usize;
                let mut worst = 0.0f32;
                for y in 0..current.height() {
                    for x in 0..current.width() {
                        let mut want = f32::NEG_INFINITY;
                        for dy in 0..=1 {
                            for dx in 0..=1 {
                                let sx = (x as usize * scale_x + dx) % previous.width() as usize;
                                let sy = (y as usize * scale_y + dy) % previous.height() as usize;
                                want = want.max(
                                    view.level_value(level - 1, sx as u32, sy as u32)
                                        .expect("a sample"),
                                );
                            }
                        }
                        let got = view.level_value(level, x, y).expect("a sample");
                        if got != want {
                            bad += 1;
                            worst = worst.max((got - want).abs());
                        }
                    }
                }
                if bad != 0 {
                    pyramid_failures += 1;
                    rows.push((
                        key.to_string(),
                        format!(
                            "object {index} level {level} {bad}/{} worst {worst:.3}",
                            current.samples()
                        ),
                    ));
                }
            }
        }
        if let Some(object_chunk) = map.chunk(1001) {
            let parsed = sf2_map::Objects::parse(object_chunk.raw()).expect("objects");
            for object in parsed.objects() {
                let [x, y, z] = object.positioned().position();
                let base = y - object.values()[0];
                if let Some(ground) = terrain.nearest(x, z) {
                    bucket((base - ground).abs(), &mut nearest_hist);
                }
                if let Some(ground) = terrain.height_at(x, z) {
                    bucket((base - ground).abs(), &mut interp_hist);
                }
            }
        }
        maps += 1;
    }
    println!("maps: {maps}");
    println!("pyramid deviations: {pyramid_failures}");
    for row in rows.iter().take(20) {
        println!("  {:?}", row);
    }
    println!(
        "objects, nearest lookup, |d| buckets (<=0.01, 0.1, 0.5, 1, 10, more): {nearest_hist:?}"
    );
    println!(
        "objects, interpolated,   |d| buckets (<=0.01, 0.1, 0.5, 1, 10, more): {interp_hist:?}"
    );
}

fn bucket(d: f32, hist: &mut [usize; 6]) {
    let index = if d <= 0.01 {
        0
    } else if d <= 0.1 {
        1
    } else if d <= 0.5 {
        2
    } else if d <= 1.0 {
        3
    } else if d <= 10.0 {
        4
    } else {
        5
    };
    hist[index] += 1;
}
