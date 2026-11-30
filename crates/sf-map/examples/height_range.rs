// SPDX-License-Identifier: GPL-3.0-or-later
//! A measurement, not a gate: how tall are the corpus's heights, and how many tile types does a
//! tile layer hold?
//!
//! The writer's edit surface needs two bounds that the format does not state in words: the range
//! a ground height occupies in the engine's height units, and the range of the tile-type byte.
//! Both are measured over every map under `SPELLFORCE_CORPUS` (`map` and `Editor\maps`) and
//! printed as a histogram summary. The crate validates what the format states (a height is a
//! `u16`, a tile is one byte); this example is what a *stricter* bound would have to rest on.
//!
//! Run: `cargo run -p sf-map --example height_range`

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::indexing_slicing)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf_map::MapDocument;

fn collect(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 12 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            collect(&path, out, depth + 1);
        } else if ft.is_file()
            && path
                .extension()
                .map(|e| e.eq_ignore_ascii_case("map"))
                .unwrap_or(false)
        {
            out.push(path);
        }
    }
}

fn main() {
    let Some(corpus) = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
    else {
        println!("SPELLFORCE_CORPUS is unset: nothing to measure");
        return;
    };
    let mut files = Vec::new();
    for rel in ["map", "Editor\\maps"] {
        let root = corpus.join(rel);
        if root.is_dir() {
            collect(&root, &mut files, 0);
        }
    }
    files.sort();
    let mut heights = 0u64;
    let mut h_min = u16::MAX;
    let mut h_max = 0u16;
    let mut tiles = 0u64;
    let mut t_min = u8::MAX;
    let mut t_max = 0u8;
    let mut per_map_max: BTreeMap<u16, usize> = BTreeMap::new();
    for path in &files {
        let Ok(doc) = MapDocument::load(path) else {
            continue;
        };
        let Some(field) = doc.height_field() else {
            continue;
        };
        let map_max = field.iter().copied().max().unwrap_or(0);
        *per_map_max.entry(map_max).or_insert(0) += 1;
        for &h in &field {
            heights += 1;
            h_min = h_min.min(h);
            h_max = h_max.max(h);
        }
        if let Some(layer) = doc.views.tile_layer.as_ref() {
            for &t in &layer.tiles {
                tiles += 1;
                t_min = t_min.min(t);
                t_max = t_max.max(t);
            }
        }
    }
    println!("{} maps", files.len());
    println!("heights: {heights} cells, range {h_min}..={h_max}");
    println!("tile types: {tiles} cells, range {t_min}..={t_max}");
    println!("per-map maximum height histogram (max -> maps): {per_map_max:?}");
}
