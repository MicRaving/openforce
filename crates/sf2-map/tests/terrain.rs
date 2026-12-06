// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test for the terrain (`docs/spec/SF2-MAP.md` SF2-MAP-TERRAIN, SF2-MAP-TEXTURE).
//!
//! Without `SPELLFORCE2_INSTALL` the test reports that it skipped. What it pins down on every map
//! of the install:
//!
//! - each terrain object's float count is exactly the level table's sample count, and the table is
//!   level 0, the same size again, then halves down to 1×1;
//! - the first object's levels are the wrapping 2×2 **maximum** of the level before (levels 1 … n-1
//!   strictly; the root of six maps is larger, and the test allows exactly those six);
//! - the second object's levels 2 … n are the same maximum chain, so its two full-size grids are two
//!   *different* surfaces;
//! - every object of chunk `1001` stands exactly on the height field: `y - values[0]` equals the
//!   interpolated height at `(x, z)` within 0.01 on 245,072 of its 245,076 records, and within 0.1
//!   on all four others;
//! - 877 of the 898 water regions of chunk `1008` have their level at or above the ground at their
//!   own position;
//! - chunk `9010`'s texture is the same size as the world's grid, and its rows run opposite to the
//!   grid's: low ground is blue in 109 of the 112 maps with that row order and in only 3 with the
//!   grid's own order.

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

/// Sums for a Pearson correlation: n, Σh, Σb, Σhb, Σhh, Σbb.
type Sums = (f64, f64, f64, f64, f64, f64);

fn accrue((n, sh, sb, shb, shh, sbb): Sums, h: f64, b: f64) -> Sums {
    (
        n + 1.0,
        sh + h,
        sb + b,
        shb + h * b,
        shh + h * h,
        sbb + b * b,
    )
}

fn correlation((n, sh, sb, shb, shh, sbb): Sums) -> f64 {
    let cov = shb - sh * sb / n;
    let var_h = shh - sh * sh / n;
    let var_b = sbb - sb * sb / n;
    if var_h <= 0.0 || var_b <= 0.0 {
        return 0.0;
    }
    cov / (var_h.sqrt() * var_b.sqrt())
}

#[test]
fn every_map_carries_a_terrain_a_renderer_can_draw() {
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

    let mut objects = 0usize;
    let mut objects_exact = 0usize;
    let mut objects_close = 0usize;
    let mut waters = 0usize;
    let mut waters_above = 0usize;
    let mut roots_larger = Vec::new();
    let mut figures = 0usize;
    let mut figures_near = 0usize;
    let mut textured_flipped = 0usize;
    let mut textured_same = 0usize;
    let mut aggregate_same: Sums = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    let mut aggregate_flipped: Sums = (0.0, 0.0, 0.0, 0.0, 0.0, 0.0);
    let mut heights_low = f32::INFINITY;
    let mut heights_high = f32::NEG_INFINITY;
    let mut flying_sampled = 0usize;
    let mut flying_matching = 0usize;

    for key in &keys {
        let image = mount.read(key).unwrap_or_else(|e| panic!("{key}: {e}"));
        let map = sf2_map::Map::parse(&image).unwrap_or_else(|e| panic!("{key}: {e}"));
        let world = sf2_map::WorldRecord::parse(map.chunk(1000).expect("a world chunk").raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 1000: {e}"));
        let (width, height) = (u32::from(world.width()), u32::from(world.height()));
        let terrain = world
            .height_grid()
            .unwrap_or_else(|e| panic!("{key}: the height grid: {e}"));
        assert_eq!(
            (terrain.width(), terrain.height()),
            (width, height),
            "{key}"
        );
        // One height unit is one world unit, so a cell is 1.4 of them.
        for cell in terrain.cell_size() {
            assert!((cell - 1.4).abs() < 0.01, "{key}: cell size {cell}");
        }

        for (index, object) in world.objects().iter().enumerate() {
            let table = object.levels();
            assert_eq!(
                table.samples(),
                object.floats() as usize,
                "{key}: object {index} count {} does not match its level table",
                object.floats()
            );
            assert_eq!((object.width(), object.height()), (width, height), "{key}");
            let view = object.terrain().unwrap_or_else(|e| panic!("{key}: {e}"));
            // The table is level 0, the same size, then halves, ending at 1x1.
            let first = table.level(0).expect("level 0");
            let second = table.level(1).expect("level 1");
            assert_eq!((first.width(), first.height()), (width, height), "{key}");
            assert_eq!((second.width(), second.height()), (width, height), "{key}");
            let last = table.level(table.len() - 1).expect("the last level");
            assert_eq!((last.width(), last.height()), (1, 1), "{key}");
            for level in 2..table.len() {
                let current = table.level(level).expect("a level");
                let previous = table.level(level - 1).expect("the level before");
                assert_eq!(
                    (current.width(), current.height()),
                    (
                        (previous.width() / 2).max(1),
                        (previous.height() / 2).max(1)
                    ),
                    "{key}: level {level} of object {index}"
                );
            }
            // The maximum rule. The first object's level 1 is the base of its chain; the second
            // object's level 1 is a second surface, so only its level 2 on are a chain.
            let from = if index == 0 { 1 } else { 2 };
            for level in from..table.len() {
                let current = table.level(level).expect("a level");
                let previous = table.level(level - 1).expect("the level before");
                let scale_x = previous.width() as usize / current.width() as usize;
                let scale_y = previous.height() as usize / current.height() as usize;
                let mut bad = 0usize;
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
                        if view.level_value(level, x, y).expect("a sample") != want {
                            bad += 1;
                        }
                    }
                }
                if index == 0 && level == table.len() - 1 && bad != 0 {
                    // The root of six maps is larger than the level below it: a stale value, not a
                    // maximum (`docs/spec/SF2-MAP.md` SF2-MAP-TERRAIN).
                    let root = view.level_value(level, 0, 0).expect("the root");
                    assert!(
                        root >= view.max().expect("a maximum"),
                        "{key}: root {root} below the grid's own maximum"
                    );
                    roots_larger.push(key.to_string());
                    continue;
                }
                assert_eq!(
                    bad, 0,
                    "{key}: object {index} level {level} is not a maximum"
                );
            }
            let low = view.min().expect("a minimum");
            let high = view.max().expect("a maximum");
            assert!(low.is_finite() && high.is_finite(), "{key}");
            // Measured extremes over the corpus: printed in the summary below.
            assert!(low >= -1000.0 && high <= 1000.0, "{key}: {low} to {high}");
            heights_low = heights_low.min(low);
            heights_high = heights_high.max(high);
        }

        // Every object stands on the ground: its `y` is the height at `(x, z)` plus its own
        // `values()[0]` (`src: 0x0081D2C0`, which adds the float at object `+0xc8`).
        if let Some(chunk) = map.chunk(1001) {
            let parsed =
                sf2_map::Objects::parse(chunk.raw()).unwrap_or_else(|e| panic!("{key}: {e}"));
            for object in parsed.objects() {
                let [x, y, z] = object.positioned().position();
                let Some(ground) = terrain.height_at(x, z) else {
                    continue;
                };
                let diff = (y - object.values()[0]) - ground;
                objects += 1;
                if diff.abs() <= 0.01 {
                    objects_exact += 1;
                }
                if diff.abs() <= 0.1 {
                    objects_close += 1;
                }
            }
        }
        if let Some(chunk) = map.chunk(1007) {
            let parsed =
                sf2_map::Figures::parse(chunk.raw()).unwrap_or_else(|e| panic!("{key}: {e}"));
            for figure in parsed.figures() {
                let [x, y, z] = figure.positioned().position();
                let Some(ground) = terrain.height_at(x, z) else {
                    continue;
                };
                figures += 1;
                if (y - ground).abs() <= 0.5 {
                    figures_near += 1;
                }
            }
        }
        if let Some(chunk) = map.chunk(1008) {
            let parsed =
                sf2_map::Waters::parse(chunk.raw()).unwrap_or_else(|e| panic!("{key}: {e}"));
            for water in parsed.waters() {
                let [x, _, z] = water.positioned().position();
                let Some(ground) = terrain.nearest(x, z) else {
                    continue;
                };
                waters += 1;
                if water.level() >= ground {
                    waters_above += 1;
                }
            }
        }

        // The map's texture is one texel per grid cell, and its rows run opposite to the grid's:
        // dark blue is water, water is low, so the texel row that matches grid row `y` is the one
        // whose blueness correlates with `-height`.
        let texture = sf2_map::MapTexture::parse(map.chunk(9010).expect("a texture").raw())
            .unwrap_or_else(|e| panic!("{key}: chunk 9010: {e}"));
        let texture = texture.texture();
        assert_eq!(
            (u32::from(texture.width()), u32::from(texture.height())),
            (width, height),
            "{key}: the texture is not the world's size"
        );
        assert!(
            u64::from(texture.width()) * u64::from(texture.height())
                == texture.texels().len() as u64
        );
        // Alpha is a 1-bit mask: every shipped texel is fully opaque or fully transparent.
        let translucent = texture
            .texels()
            .iter()
            .filter(|texel| {
                let alpha = *texel >> 24;
                alpha != 0 && alpha != 0xff
            })
            .count();
        assert_eq!(
            translucent, 0,
            "{key}: {translucent} texels with a partial alpha"
        );
        let (mut same, mut flipped) = (
            (0.0, 0.0, 0.0, 0.0, 0.0, 0.0),
            (0.0, 0.0, 0.0, 0.0, 0.0, 0.0),
        );
        for y in (4..height.saturating_sub(4)).step_by(4) {
            for x in (4..width.saturating_sub(4)).step_by(4) {
                let Some(height_value) = terrain.sample(x, y) else {
                    continue;
                };
                let texel_x = x * u32::from(texture.width()) / width;
                let texel_y = y * u32::from(texture.height()) / height;
                if let Some([b, g, r, _]) = texture.colour(texel_x, texel_y) {
                    let blue = f64::from(b) - (f64::from(r) + f64::from(g)) / 2.0;
                    same = accrue(same, f64::from(height_value), blue);
                }
                if let Some([b, g, r, _]) = texture.colour(
                    texel_x,
                    u32::from(texture.height()).saturating_sub(1 + texel_y),
                ) {
                    let blue = f64::from(b) - (f64::from(r) + f64::from(g)) / 2.0;
                    flipped = accrue(flipped, f64::from(height_value), blue);
                }
            }
        }
        aggregate_same = add(aggregate_same, same);
        aggregate_flipped = add(aggregate_flipped, flipped);
        if correlation(flipped) < correlation(same) {
            textured_flipped += 1;
        } else {
            textured_same += 1;
        }
        // M35: the second terrain object is the engine's flying-height copy; the formula
        // (`src: 0x00802530`) is compared with it and the agreement is printed below.
        if let Some(stored) = world.stored_flying_grid() {
            assert_eq!((stored.width(), stored.height()), (width, height), "{key}");
            let mut y = 0u32;
            while y < height {
                let mut x = 0u32;
                while x < width {
                    let (wx, wz) = (x as f32 * sf2_map::CELL_SIZE, y as f32 * sf2_map::CELL_SIZE);
                    if let (Some(flying), Some(copy)) =
                        (terrain.flying_height(wx, wz), stored.sample(x, y))
                    {
                        flying_sampled += 1;
                        if (flying - copy).abs() <= 0.5 {
                            flying_matching += 1;
                        }
                    }
                    x += 16;
                }
                y += 16;
            }
        }
    }

    println!(
        "objects: {objects} total, {objects_exact} within 0.01 of the ground, {objects_close} within 0.1"
    );
    println!("figures within 0.5 of the ground: {figures_near} of {figures}");
    println!("water regions at or above the ground: {waters_above} of {waters}");
    println!(
        "maps whose root exceeds the level below it: {}",
        roots_larger.len()
    );
    println!("heights: {heights_low} to {heights_high} over the corpus");
    println!(
        "texture rows: flipped fits {textured_flipped}, the grid's own order fits {textured_same}; \
         aggregate correlation {:.3} vs {:.3}",
        correlation(aggregate_flipped),
        correlation(aggregate_same)
    );
    println!(
        "flying heights: the formula is within 0.5 of the stored second object on {flying_matching} \
         of {flying_sampled} sampled cells ({:.1} %)",
        flying_matching as f64 / flying_sampled.max(1) as f64 * 100.0
    );
    assert!(
        flying_sampled > 10_000,
        "the flying-height sample is too small: {flying_sampled}"
    );
    // The agreement is a measurement with a floor, not a negated claim: 35.9 % with the exclusive
    // window on this fixed sample (sf2path measured 42 % on another sample of 40 maps).
    assert!(
        flying_matching * 100 >= flying_sampled * 35,
        "the recomputed flying height agrees with the stored second terrain on too few cells \
         ({flying_matching} of {flying_sampled})"
    );

    assert_eq!(objects_exact, 245_072, "objects exactly on the ground");
    assert_eq!(
        objects_close, objects,
        "every object within 0.1 of the ground"
    );
    assert!(
        figures_near * 100 >= figures * 90,
        "figures near the ground: {figures_near} of {figures}"
    );
    assert!(
        waters_above * 100 >= waters * 95,
        "water above the ground: {waters_above} of {waters}"
    );
    assert_eq!(roots_larger.len(), 6, "maps with a larger root");
    assert!(
        textured_flipped >= 100,
        "maps whose texture rows run opposite the grid's: {textured_flipped}"
    );
    assert!(
        correlation(aggregate_flipped) < correlation(aggregate_same),
        "the flip must fit better over the whole corpus"
    );
}

fn add(a: Sums, b: Sums) -> Sums {
    (
        a.0 + b.0,
        a.1 + b.1,
        a.2 + b.2,
        a.3 + b.3,
        a.4 + b.4,
        a.5 + b.5,
    )
}
