// SPDX-License-Identifier: GPL-3.0-or-later
//! Research probe (decal-r45): the ground under a rectangle of cells as the terrain shader sees
//! it — the tile mix, the ground names and each ground's base-map texel there — plus the
//! contact-map darkening. Used to tell a decal's darkening from the ground's own texture.
//!
//!     cargo run -p sf-render --example ground_probe -- <install> <corpus> <map> x0 y0 x1 y1
#![allow(clippy::indexing_slicing, clippy::unwrap_used)]

use std::path::PathBuf;

fn main() {
    let mut args = std::env::args().skip(1);
    let (Some(install), Some(corpus), Some(map)) = (args.next(), args.next(), args.next()) else {
        eprintln!("usage: ground_probe <install> <corpus> <map> x0 y0 x1 y1");
        return;
    };
    let nums: Vec<u16> = args.filter_map(|a| a.parse().ok()).collect();
    let (Some(x0), Some(y0), Some(x1), Some(y1)) =
        (nums.first(), nums.get(1), nums.get(2), nums.get(3))
    else {
        eprintln!("usage: ground_probe <install> <corpus> <map> x0 y0 x1 y1");
        return;
    };
    let install = PathBuf::from(install);
    let corpus = PathBuf::from(corpus);
    let Ok(doc) = sf_map::MapDocument::load(&corpus.join(&map)) else {
        eprintln!("no map");
        return;
    };
    let Ok(db) = sf_data::Database::load(&install.join("data").join("GameData.cff")) else {
        eprintln!("no database");
        return;
    };
    let Ok(art) = sf_render::art::Art::open(&install, &db) else {
        eprintln!("no art");
        return;
    };
    let Ok(grid) = sf_game::map::MapGrid::from_map(&doc) else {
        eprintln!("no grid");
        return;
    };
    let world = sf_game::World::new(grid, sf_game::JobTable::from_millis(&[]));
    let art_ref = sf_render::live::LiveArt::from_map(&art, &doc);
    let scene = sf_render::live::build_live_scene_with(&world, None, Some(&art_ref));
    let Ok(scene) = scene else {
        eprintln!("no scene");
        return;
    };
    let Some(surface) = scene.scene.terrain_surface.as_ref() else {
        eprintln!("no terrain surface");
        return;
    };
    let side = surface.side;
    println!(
        "side {side}, {} layers, repeat {:.1}, base repeats {:.1}, contact {} bytes",
        surface.layers.len(),
        surface.repeat_cells,
        surface.base_repeats,
        surface.contact.len()
    );
    for (i, layer) in surface.layers.iter().enumerate() {
        println!(
            "  layer {i}: {} {}x{}",
            layer.name, layer.width, layer.height
        );
    }
    for y in *y0..=*y1 {
        for x in *x0..=*x1 {
            let at = usize::from(y) * side + usize::from(x);
            let layers = surface.cell_layers.get(at).copied().unwrap_or([0; 4]);
            let weights = surface.cell_weights.get(at).copied().unwrap_or([0; 4]);
            let mut mix = String::new();
            let mut texels = String::new();
            for k in 0..4 {
                if weights[k] == 0 {
                    continue;
                }
                let l = layers[k];
                let name = surface
                    .layers
                    .get(usize::from(l))
                    .map_or("?", |t| t.name.as_str());
                mix.push_str(&format!("{name}:{} ", weights[k]));
                if let Some(img) = surface.layers.get(usize::from(l)) {
                    let (u, v) = ((f32::from(x) / 3.0).fract(), (f32::from(y) / 3.0).fract());
                    let (px, py) = (
                        (u * img.width as f32) as usize % img.width as usize,
                        (v * img.height as f32) as usize % img.height as usize,
                    );
                    let tex = img.texels().ok();
                    if let Some(tex) = tex {
                        let i = (py * img.width as usize + px) * 4;
                        if let Some(p) = tex.get(i..i + 3) {
                            texels.push_str(&format!("{name}({px},{py})={:?} ", p));
                        }
                    }
                }
            }
            let texels_per_cell = sf_render::terrain::CONTACT_TEXELS_PER_CELL;
            let ct = side * texels_per_cell;
            let (ctx, ctz) = (
                (usize::from(x) * texels_per_cell + texels_per_cell / 2).min(ct - 1),
                (usize::from(y) * texels_per_cell + texels_per_cell / 2).min(ct - 1),
            );
            let contact = surface.contact.get(ctz * ct + ctx).copied().unwrap_or(0);
            println!(
                "{x},{y} raw {} tile {} mix [{mix}] contact {contact} texels {texels}",
                world.grid.height(sf_game::Cell::new(x, y)),
                world
                    .grid
                    .cell(sf_game::Cell::new(x, y))
                    .map_or(0, |c| c.tile),
            );
        }
    }
}
