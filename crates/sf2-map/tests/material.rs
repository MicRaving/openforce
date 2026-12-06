// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test for the terrain's material index (`docs/spec/SF2-MAP.md` SF2-MAP-MATERIAL).
//!
//! Without `SPELLFORCE2_INSTALL` the test reports that it skipped. On every map of the install it
//! checks that the material grid is the world's size, that every cell's byte names one of the
//! world's 32 slots (so `material_at` resolves on every cell), that the flag grid beside it uses
//! only the low four bits, and it measures how much of chunk `9010`'s baked colour the index
//! explains against the flags — the evidence that the index, not the flags, selects what a cell
//! looks like.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

fn install() -> Option<PathBuf> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

fn mount(install: &Path) -> sf2_pak::Mount {
    let mut mount = sf2_pak::Mount::new();
    for dir in ["base/pak", "addon1/pak", "addon2/pak", "pak"] {
        let path = install.join(dir);
        if path.is_dir() {
            mount
                .mount_dir(&path)
                .unwrap_or_else(|e| panic!("{}: {e}", path.display()));
        }
    }
    mount.mount_loose(install);
    mount
}

/// The share of a signal's variance that grouping by a key removes: `1 - within / total`.
struct Explainer {
    total: [f64; 3],
    total_sq: f64,
    groups: Vec<([f64; 3], f64, usize)>,
    count: usize,
}

impl Explainer {
    fn new(groups: usize) -> Self {
        Self {
            total: [0.0; 3],
            total_sq: 0.0,
            groups: vec![([0.0; 3], 0.0, 0); groups],
            count: 0,
        }
    }

    fn add(&mut self, key: u8, colour: [f64; 3]) {
        let square = colour.iter().map(|c| c * c).sum::<f64>();
        self.total[0] += colour[0];
        self.total[1] += colour[1];
        self.total[2] += colour[2];
        self.total_sq += square;
        if let Some(group) = self.groups.get_mut(usize::from(key)) {
            group.0[0] += colour[0];
            group.0[1] += colour[1];
            group.0[2] += colour[2];
            group.1 += square;
            group.2 += 1;
        }
        self.count += 1;
    }

    fn explained(&self) -> f64 {
        if self.count == 0 {
            return 0.0;
        }
        let n = self.count as f64;
        let total_variance = self.total_sq - self.total.iter().map(|s| s * s).sum::<f64>() / n;
        if total_variance <= 0.0 {
            return 0.0;
        }
        let mut within = 0.0;
        for (sums, squares, count) in &self.groups {
            if *count == 0 {
                continue;
            }
            let c = *count as f64;
            within += squares - sums.iter().map(|s| s * s).sum::<f64>() / c;
        }
        (1.0 - within / total_variance).clamp(0.0, 1.0)
    }
}

#[test]
fn every_map_names_a_material_for_every_cell() {
    let Some(install) = install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 install folder");
        return;
    };
    let mount = mount(&install);
    let keys: Vec<&str> = mount
        .keys()
        .into_iter()
        .filter(|key| key.to_ascii_lowercase().ends_with(".map"))
        .collect();
    assert_eq!(keys.len(), 112, "the corpus has 112 distinct maps");

    let mut maps = 0usize;
    let mut cells = 0usize;
    let mut all_32 = 0usize;
    let mut distinct_histogram = [0usize; 33];
    let mut highest = 0u8;
    let mut flag_bits = [false; 8];
    let mut lift_positive = 0usize;
    let mut lift_sum = 0.0f64;
    let mut index_explained_sum = 0.0f64;
    let mut flag_explained_sum = 0.0f64;
    // The static-blocking rule (`src: 0x00805480`) against the stored 1-bit grid.
    let mut blocked_cells = 0usize;
    let mut agreeing_cells = 0usize;
    let mut exact_maps = 0usize;
    let mut block_differences = 0usize;

    for key in &keys {
        let image = mount.read(key).unwrap_or_else(|e| panic!("{key}: {e}"));
        let map = sf2_map::Map::parse(&image).unwrap_or_else(|e| panic!("{key}: {e}"));
        let world = sf2_map::WorldRecord::parse(map.chunk(1000).expect("a world chunk").raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1000: {e}"));
        let (width, height) = (u32::from(world.width()), u32::from(world.height()));
        let materials = world
            .materials()
            .unwrap_or_else(|| panic!("{key}: no material map"));
        let flags = world
            .flags()
            .unwrap_or_else(|| panic!("{key}: no flag map"));
        assert_eq!(
            (materials.width(), materials.height()),
            (width, height),
            "{key}"
        );
        assert_eq!((flags.width(), flags.height()), (width, height), "{key}");
        assert_eq!(world.terrain().len(), 32, "{key}: the slot list");
        // The world's first grid is the derived static-blocking grid, and every cell resolves.
        let stored_block = world.grids()[0];
        assert!(stored_block.packed(), "{key}: the first grid is not 1 bit");
        let mut map_differences = 0usize;
        // Every cell names a slot, and every flag stays inside the low four bits.
        let mut seen = [false; 33];
        let mut distinct = 0usize;
        for y in 0..height {
            for x in 0..width {
                let index = materials
                    .index_at(x, y)
                    .unwrap_or_else(|| panic!("{key}: no index"));
                assert!(
                    index < sf2_map::MATERIAL_SLOTS,
                    "{key}: material index {index} at {x},{y}"
                );
                assert!(
                    world.material_at(x, y).is_some(),
                    "{key}: index {index} names no slot"
                );
                if !seen[usize::from(index)] {
                    seen[usize::from(index)] = true;
                    distinct += 1;
                }
                let byte = flags
                    .byte_at(x, y)
                    .unwrap_or_else(|| panic!("{key}: no flag"));
                assert!(byte < 16, "{key}: flag byte {byte} at {x},{y}");
                for bit in 0..8u8 {
                    if byte >> bit & 1 == 1 {
                        flag_bits[usize::from(bit)] = true;
                    }
                }
                // The engine's rule: deep water or a hand block, or an unwalkable material.
                let rule = world
                    .blocks_walking(x, y)
                    .unwrap_or_else(|| panic!("{key}: no blocking rule at {x},{y}"));
                if rule {
                    blocked_cells += 1;
                }
                if rule == (stored_block.sample(x, y) == Some(1)) {
                    agreeing_cells += 1;
                } else {
                    map_differences += 1;
                }
                cells += 1;
            }
        }
        highest = highest.max(
            seen.iter()
                .rposition(|used| *used)
                .map_or(0, |index| index as u8),
        );
        distinct_histogram[distinct] += 1;
        if distinct == 32 {
            all_32 += 1;
        }
        block_differences += map_differences;
        if map_differences == 0 {
            exact_maps += 1;
        }

        // How much of the baked colour (chunk 9010, rows opposite to the grid's) each grid explains.
        let texture = sf2_map::MapTexture::parse(map.chunk(9010).expect("a texture").raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 9010: {e}"));
        let texture = texture.texture();
        let (texel_width, texel_height) = (u32::from(texture.width()), u32::from(texture.height()));
        let mut by_index = Explainer::new(32);
        let mut by_flags = Explainer::new(16);
        for y in 0..height {
            let texel_y = texel_height - 1 - y * texel_height / height;
            for x in 0..width {
                let texel_x = x * texel_width / width;
                let Some([b, g, r, _]) = texture.colour(texel_x, texel_y) else {
                    continue;
                };
                let colour = [f64::from(r), f64::from(g), f64::from(b)];
                let index = materials.index_at(x, y).unwrap_or(0);
                let flag = flags.byte_at(x, y).unwrap_or(0);
                by_index.add(index, colour);
                by_flags.add(flag, colour);
            }
        }
        let index_explained = by_index.explained();
        let flag_explained = by_flags.explained();
        index_explained_sum += index_explained;
        flag_explained_sum += flag_explained;
        lift_sum += index_explained - flag_explained;
        if index_explained > flag_explained {
            lift_positive += 1;
        }
        maps += 1;
    }

    let n = maps as f64;
    println!(
        "maps: {maps}, cells: {cells}, highest index anywhere: {highest}, maps using all 32: {all_32}"
    );
    println!("distinct index values per map: {distinct_histogram:?}");
    println!("flag bits seen: {flag_bits:?}");
    println!(
        "baked colour explained: index {:.1} %, flags {:.1} %, mean lift {:.1} points, \
         index better on {lift_positive} maps",
        index_explained_sum / n * 100.0,
        flag_explained_sum / n * 100.0,
        lift_sum / n * 100.0
    );

    println!(
        "static blocking rule: {:.4} % of {cells} cells agree with the stored 1-bit grid, \
         {exact_maps} of {maps} maps exact, {block_differences} cells differ, {blocked_cells} blocked",
        agreeing_cells as f64 / cells as f64 * 100.0
    );
    assert_eq!(maps, 112);
    assert_eq!(highest, 31, "no map may index past its 32 slots");
    assert_eq!(all_32, 19, "maps that use every one of the 32 slots");
    assert_eq!(
        exact_maps, 106,
        "106 of the 112 maps carry exactly the derived blocking grid"
    );
    assert!(
        block_differences <= 1_000,
        "the rule differs from the stored grid on {block_differences} cells (measured: 774)"
    );
    assert!(
        blocked_cells > 1_000_000,
        "the rule must not call the whole map walkable: {blocked_cells}"
    );
    assert!(
        flag_bits[0] && flag_bits[1] && flag_bits[2] && flag_bits[3],
        "the four low flag bits are used"
    );
    assert!(
        !flag_bits[4] && !flag_bits[5] && !flag_bits[6] && !flag_bits[7],
        "no map uses a flag bit above 3"
    );
    assert!(
        lift_positive >= 100,
        "the index must explain more of the baked colour than the flags: {lift_positive} of 112"
    );
}
