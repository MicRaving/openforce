// SPDX-License-Identifier: GPL-3.0-or-later
//! Write the terrain of three maps as PNGs, so a human can look at what the reader decoded.
//!
//! ```text
//! cargo run -p sf2-map --example terrain_png -- <install> [outDir]
//! ```
//!
//! Writes, per map (`p300_westguard` and two others):
//!
//! - `<map>_height.png`: the height field as greyscale, exactly the editor's own heightmap export
//!   (`editor.exe` `0x004410D0`: `pixel = height * 255 / grid maximum`, and the image's top row is
//!   the grid's **last** row);
//! - `<map>_colour.png`: chunk `9010`, the map's baked colour texture, one texel per grid cell, in
//!   the orientation the chunk stores it (top row first), read as B, G, R, A and written as RGB;
//! - `<map>_hillshade.png`: the height field shaded from the north-west, to judge the slopes;
//! - `<map>_grass.png`: the three grass layers' quarter-size grids as red, green and blue;
//! - `<map>_materials.png`: the material index map, one fixed false colour per slot (index 0 is
//!   grey, so the painted regions stand out);
//! - `<map>_flags.png`: the flag grid's bits 0 … 3 as red, green, blue and white.
//!
//! `PNG_COLOUR` and `PNG_HEIGHT` are the diagnostic outputs of a lane, not a game format.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

fn main() {
    let mut args = std::env::args_os().skip(1);
    let Some(install) = args.next().map(PathBuf::from) else {
        eprintln!("usage: terrain_png <install folder> [outDir]");
        return;
    };
    let out = args.next().map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\sf2_lanes\terrain")
    });
    std::fs::create_dir_all(&out).expect("output folder");

    let mut mount = sf2_pak::Mount::new();
    for dir in ["base/pak", "addon1/pak", "addon2/pak", "pak"] {
        let path = install.join(dir);
        if path.is_dir() {
            mount.mount_dir(&path).expect("the install's PAK folders");
        }
    }
    mount.mount_loose(&install);
    let keys: Vec<&str> = mount
        .keys()
        .into_iter()
        .filter(|key| key.to_ascii_lowercase().ends_with(".map"))
        .collect();
    // Three maps of different sizes: the campaign's first map and two addon ones.
    let wanted = [
        "p300_westguard.map",
        "p401_winterlight_peak.map",
        "p403_sevenkeeps.map",
    ];
    for want in wanted {
        let Some(key) = keys
            .iter()
            .find(|key| key.to_ascii_lowercase().ends_with(want))
        else {
            eprintln!("{want}: not in the install");
            continue;
        };
        let image = mount.read(key).expect("the map");
        let map = sf2_map::Map::parse(&image).expect("a map");
        let world = sf2_map::WorldRecord::parse(map.chunk(1000).expect("a world").raw())
            .expect("a world record");
        let terrain = world.height_grid().expect("the height grid");
        let stem = want.trim_end_matches(".map");
        write_height(terrain, &out, stem);
        write_hillshade(terrain, &out, stem);
        if let Some(chunk) = map.chunk(9010) {
            let texture = sf2_map::MapTexture::parse(chunk.raw()).expect("a texture");
            write_colour(texture.texture(), &out, stem);
        }
        write_grass(world.grass(), &out, stem);
        write_materials(&world, &out, stem);
        write_flags(&world, &out, stem);
        println!(
            "{stem}: {}x{} grid, texture and grass written",
            terrain.width(),
            terrain.height()
        );
    }
    println!("output: {}", out.display());
}

/// The editor's heightmap export: `height * 255 / maximum`, top row = the grid's last row.
fn write_height(terrain: sf2_map::Terrain<'_>, out: &Path, stem: &str) {
    let (width, height) = (terrain.width(), terrain.height());
    let max = terrain.max().unwrap_or(1.0).max(f32::EPSILON);
    let mut rows = Vec::with_capacity(height as usize);
    for y in (0..height).rev() {
        let mut row = Vec::with_capacity(width as usize);
        for x in 0..width {
            let value = terrain.sample(x, y).unwrap_or(0.0);
            row.push(clamp_byte(value / max * 255.0));
        }
        rows.push(row);
    }
    write_png(
        &out.join(format!("{stem}_height.png")),
        width,
        height,
        1,
        &rows,
    );
}

/// A north-west hillshade: the one-cell height step, scaled by the map's own steepest step so the
/// shade spans the whole range.
fn write_hillshade(terrain: sf2_map::Terrain<'_>, out: &Path, stem: &str) {
    let (width, height) = (terrain.width(), terrain.height());
    let mut steps = Vec::with_capacity((width as usize) * (height as usize));
    let mut sharpest = f32::EPSILON;
    for y in 0..height {
        for x in 0..width {
            let here = terrain.sample(x, y).unwrap_or(0.0);
            let east = terrain.sample((x + 1) % width.max(1), y).unwrap_or(here);
            let south = terrain.sample(x, (y + 1) % height.max(1)).unwrap_or(here);
            let step = (here - east) + (here - south);
            sharpest = sharpest.max(step.abs());
            steps.push(step);
        }
    }
    let mut rows = Vec::with_capacity(height as usize);
    for y in 0..height {
        let mut row = Vec::with_capacity(width as usize);
        for x in 0..width {
            let step = steps[(y as usize) * (width as usize) + x as usize];
            // The light comes from the north-west, so a cell that rises towards it is bright and a
            // flat one is mid grey.
            let light = 0.5 + step / sharpest * 0.5;
            row.push(clamp_byte(light * 255.0));
        }
        rows.push(row);
    }
    write_png(
        &out.join(format!("{stem}_hillshade.png")),
        width,
        height,
        1,
        &rows,
    );
}

/// Chunk `9010` as RGB, in the order it is stored (B, G, R, A per texel).
fn write_colour(texture: &sf2_map::Texture, out: &Path, stem: &str) {
    let (width, height) = (u32::from(texture.width()), u32::from(texture.height()));
    let mut rows = Vec::with_capacity(height as usize);
    for y in 0..height {
        let mut row = Vec::with_capacity(width as usize);
        for x in 0..width {
            let [b, g, r, _] = texture.colour(x, y).unwrap_or([0, 0, 0, 0]);
            row.push(r);
            row.push(g);
            row.push(b);
        }
        rows.push(row);
    }
    write_png(
        &out.join(format!("{stem}_colour.png")),
        width,
        height,
        3,
        &rows,
    );
}

/// The three grass layers, one channel each.
fn write_grass(grass: sf2_map::Grass<'_>, out: &Path, stem: &str) {
    let (width, height) = (grass.width() / 4, grass.height() / 4);
    let mut rows = Vec::with_capacity(height as usize);
    for y in 0..height {
        let mut row = Vec::with_capacity(width as usize * 3);
        for x in 0..width {
            for layer in grass.layers() {
                row.push(layer.sample(x, y).unwrap_or(0));
            }
        }
        rows.push(row);
    }
    write_png(
        &out.join(format!("{stem}_grass.png")),
        width,
        height,
        3,
        &rows,
    );
}

/// One fixed false colour per material index: a hue wheel for 1 … 31, grey for 0.
fn write_materials(world: &sf2_map::WorldRecord<'_>, out: &Path, stem: &str) {
    let Some(materials) = world.materials() else {
        return;
    };
    let (width, height) = (materials.width(), materials.height());
    // The grid's rows are printed with row 0 at the top, as the height field's own PNG is.
    let mut rows = Vec::with_capacity(height as usize);
    for y in (0..height).rev() {
        let mut row = Vec::with_capacity(width as usize * 3);
        for x in 0..width {
            let index = materials.index_at(x, y).unwrap_or(0);
            let (r, g, b) = if index == 0 {
                (70, 70, 70)
            } else {
                let hue = f32::from(index) / 32.0;
                hsv(hue, 0.75, 0.95)
            };
            row.push(r);
            row.push(g);
            row.push(b);
        }
        rows.push(row);
    }
    write_png(
        &out.join(format!("{stem}_materials.png")),
        width,
        height,
        3,
        &rows,
    );
}

/// The flag grid's four used bits as red, green, blue and white.
fn write_flags(world: &sf2_map::WorldRecord<'_>, out: &Path, stem: &str) {
    let Some(flags) = world.flags() else {
        return;
    };
    let (width, height) = (flags.width(), flags.height());
    let mut rows = Vec::with_capacity(height as usize);
    for y in (0..height).rev() {
        let mut row = Vec::with_capacity(width as usize * 3);
        for x in 0..width {
            let byte = flags.byte_at(x, y).unwrap_or(0);
            row.push(if byte & 1 == 1 { 255 } else { 0 });
            row.push(if byte & 2 == 2 { 255 } else { 0 });
            row.push(if byte & 4 == 4 { 255 } else { 0 });
        }
        rows.push(row);
    }
    write_png(
        &out.join(format!("{stem}_flags.png")),
        width,
        height,
        3,
        &rows,
    );
}

/// A hue/saturation/value colour as bytes, hue 0 … 1.
fn hsv(hue: f32, saturation: f32, value: f32) -> (u8, u8, u8) {
    let h = (hue.clamp(0.0, 1.0) * 6.0).min(5.999);
    let sector = h as u32;
    let f = h - sector as f32;
    let p = value * (1.0 - saturation);
    let q = value * (1.0 - saturation * f);
    let t = value * (1.0 - saturation * (1.0 - f));
    let (r, g, b) = match sector {
        0 => (value, t, p),
        1 => (q, value, p),
        2 => (p, value, t),
        3 => (p, q, value),
        4 => (t, p, value),
        _ => (value, p, q),
    };
    (
        clamp_byte(r * 255.0),
        clamp_byte(g * 255.0),
        clamp_byte(b * 255.0),
    )
}

fn clamp_byte(value: f32) -> u8 {
    if !value.is_finite() || value <= 0.0 {
        0
    } else if value >= 255.0 {
        255
    } else {
        value as u8
    }
}

fn write_png(path: &Path, width: u32, height: u32, channels: usize, rows: &[Vec<u8>]) {
    let file = std::fs::File::create(path).expect("a PNG file");
    let writer = std::io::BufWriter::new(file);
    let colour = if channels == 3 {
        png::ColorType::Rgb
    } else {
        png::ColorType::Grayscale
    };
    let mut encoder = png::Encoder::new(writer, width, height);
    encoder.set_color(colour);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("a PNG header");
    let mut data = Vec::with_capacity(rows.len() * width as usize * channels);
    for row in rows {
        data.extend_from_slice(row);
    }
    writer.write_image_data(&data).expect("PNG data");
}
