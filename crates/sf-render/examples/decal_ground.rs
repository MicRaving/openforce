// SPDX-License-Identifier: GPL-3.0-or-later
//! Research probe (decal-r45): the terrain triangles under a rectangle of cells, as the drawn
//! terrain mesh builds them — the height a decal drapes onto, and whether the ground there is the
//! map's void (raw height 0, drawn as the sea's floor).
//!
//!     cargo run -p sf-render --example decal_ground -- <corpus> <map> x0 y0 x1 y1
#![allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)]

use sf_render::terrain::{terrain_mesh_from_height_field, TerrainScale};
use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(corpus), Some(map)) = (args.next(), args.next()) else {
        eprintln!("usage: decal_ground <corpus> <map> x0 y0 x1 y1");
        return;
    };
    let nums: Vec<u16> = args.filter_map(|a| a.parse().ok()).collect();
    let (Some(x0), Some(y0), Some(x1), Some(y1)) =
        (nums.first(), nums.get(1), nums.get(2), nums.get(3))
    else {
        eprintln!("usage: decal_ground <corpus> <map> x0 y0 x1 y1");
        return;
    };
    let path = PathBuf::from(&corpus).join(&map);
    let Ok(bytes) = std::fs::read(&path) else {
        eprintln!("no map {path:?}");
        return;
    };
    let Ok(doc) = sf_map::MapDocument::parse(&bytes) else {
        eprintln!("unparseable map");
        return;
    };
    let Some(field) = doc.height_field() else {
        eprintln!("no height field");
        return;
    };
    let side = doc.map_size().unwrap_or(0);
    println!("side {side}");
    let Ok(mesh) = terrain_mesh_from_height_field(side, &field, TerrainScale::ENGINE) else {
        eprintln!("terrain mesh refused");
        return;
    };
    let w = usize::from(side);
    for y in *y0..=*y1 {
        let mut row = String::new();
        for x in *x0..=*x1 {
            let raw = field
                .get(usize::from(y) * w + usize::from(x))
                .copied()
                .unwrap_or(0);
            let at = usize::from(y) * w + usize::from(x);
            let drawn = mesh.vertices.get(at).map_or(f32::NAN, |v| v.position[1]);
            row.push_str(&format!("{x},{y}: raw {raw} drawn {drawn:.2}  "));
        }
        println!("{row}");
    }
}
