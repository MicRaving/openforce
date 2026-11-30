// SPDX-License-Identifier: GPL-3.0-or-later
//! What the ground bake's cache costs for a view (RENDER-01-46, lane bake16): the tiles a view
//! touches, the density each is baked at, and the bytes they hold against the budget. No GPU, no
//! map: the view is a wedge of ground (a horizontal half-angle, a distance band) over a map of a
//! given side, which is how the RPG close-up and the RTS overview differ.
//!
//! ```text
//! cargo run -p sf-render --release --example ground_bake_plan
//! cargo run -p sf-render --release --example ground_bake_plan -- --hd
//! ```

use sf_render::ground_bake as bake;

/// One view to plan for: a name, the screen's height in pixels, the eye's height over the ground,
/// the ground's near and far distance along the view, the horizontal half-angle the view covers
/// (the vertical FOV at 16:9 is 45 degrees, so the horizontal one is about 72: a 36-degree
/// half-angle).
struct View {
    name: &'static str,
    screen_height: f32,
    eye_height: f32,
    near: f32,
    far: f32,
    half_angle_degrees: f32,
}

fn main() {
    let hd = std::env::args().any(|a| a == "--hd");
    // The ground's own picture: the shipped grounds are 256^2 over 4 cells; the HD tier
    // (RENDER-01-45) is 4x the layer, and the bake's cap holds it at the shipped density.
    let layer_side = if hd { 1024 } else { 256 };
    let source = bake::source_texels_per_cell(layer_side, 4.0);
    println!(
        "layer {layer_side}^2 over 4 cells: {source} texels per cell, cap {}",
        bake::MAX_TEXELS_PER_CELL
    );
    let views = [
        View {
            name: "RPG close-up 1080p",
            screen_height: 1080.0,
            eye_height: 10.0,
            near: 10.0,
            far: 200.0,
            half_angle_degrees: 36.0,
        },
        View {
            name: "RPG close-up 4K",
            screen_height: 2160.0,
            eye_height: 10.0,
            near: 10.0,
            far: 200.0,
            half_angle_degrees: 36.0,
        },
        View {
            name: "RTS overview 1080p",
            screen_height: 1080.0,
            eye_height: 100.0,
            near: 100.0,
            far: 500.0,
            half_angle_degrees: 36.0,
        },
        View {
            name: "RTS overview 4K",
            screen_height: 2160.0,
            eye_height: 100.0,
            near: 100.0,
            far: 500.0,
            half_angle_degrees: 36.0,
        },
    ];
    for view in &views {
        plan(view, source);
    }
}

/// Walk the view's wedge in rings of a cell's depth from `near` to `far`, take the density the
/// view asks for at each ring, and count the tiles the rings' ground needs (whole tiles: a tile is
/// `BAKE_TILE_CELLS^2` cells, so a density's patch rounds up to the tile grid).
fn plan(view: &View, source: u32) {
    // Density bucket -> (tiles, bytes).
    let mut by_density: Vec<(u32, f64, u64)> = Vec::new();
    let mut cells = 0u64;
    let mut d = view.near;
    while d < view.far {
        let half_width = d * view.half_angle_degrees.to_radians().tan();
        let columns = (2.0 * half_width / bake::CELL_UNITS).ceil().max(1.0) as u64;
        cells += columns;
        let px = bake::screen_px_per_cell(view.eye_height, d, view.screen_height, 45.0);
        let per_cell = bake::texels_per_cell_for_view(px, source);
        let tiles = columns as f64 / f64::from(bake::BAKE_TILE_CELLS * bake::BAKE_TILE_CELLS);
        match by_density.iter_mut().find(|(p, _, _)| *p == per_cell) {
            Some((_, n, _)) => *n += tiles,
            None => by_density.push((per_cell, tiles, 0)),
        }
        d += bake::CELL_UNITS;
    }
    for entry in by_density.iter_mut() {
        entry.1 = entry.1.ceil();
        entry.2 = (entry.1 as u64) * bake::tile_bytes(entry.0, bake::PICTURES_PER_TILE);
    }
    by_density.sort_by_key(|(p, _, _)| *p);
    let bytes: u64 = by_density.iter().map(|(_, _, b)| *b).sum();
    println!("\n{}", view.name);
    for (per_cell, n, b) in &by_density {
        println!(
            "  {per_cell:>2}/cell: {n:>5.0} tiles, {:>8.1} MiB",
            *b as f64 / (1024.0 * 1024.0)
        );
    }
    println!(
        "  {cells} cells of ground; working set {:.1} MiB against the {:.0} MiB budget: {}",
        bytes as f64 / (1024.0 * 1024.0),
        bake::BAKE_BUDGET_BYTES as f64 / (1024.0 * 1024.0),
        if bytes <= bake::BAKE_BUDGET_BYTES {
            "fits"
        } else {
            "over - the farthest tiles bake a step coarser"
        }
    );
}
