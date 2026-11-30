// SPDX-License-Identifier: GPL-3.0-or-later
//! One frame of the live view over the real Greyfell map, offscreen. Skips when the corpus or
//! a GPU adapter is absent (`SPELLFORCE_CORPUS`).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::{Cell, Figure};
use sf_render::{
    build_live_scene, figure_transform, interpolated_position, pick_terrain, render_live_offscreen,
    world_from_map_file, StdCamera,
};
use std::collections::BTreeSet;
use std::path::PathBuf;

fn greyfell() -> Option<PathBuf> {
    let root = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"));
    let path = root.join("map/campaign/000_Greyfell.map");
    path.is_file().then_some(path)
}

#[test]
fn a_greyfell_frame_shows_terrain_and_the_hero() {
    let Some(map) = greyfell() else {
        eprintln!("skipped: no corpus");
        return;
    };
    let mut world = world_from_map_file(&map).unwrap();
    let hero_cell = Cell::new(69, 265);
    world.insert(
        167,
        Figure {
            cell: hero_cell,
            destination: hero_cell,
            owner: 1,
            ..Figure::default()
        },
    );
    let live = build_live_scene(&world, Some(167)).unwrap();
    assert_eq!(live.figures.len(), 1);
    assert!(
        live.scene.meshes[0].submeshes.len() > 1,
        "several tile shades"
    );

    let camera = StdCamera::at_cell(69, 265);
    let view = camera.view(&live.heights);
    // The centre pixel picks near the hero's cell (terrain relief moves it a little).
    let hit = pick_terrain(&view, &live.heights, 400.0, 300.0, 800, 600).unwrap();
    assert!(
        hit.0.abs_diff(69) <= 12 && hit.1.abs_diff(265) <= 12,
        "{hit:?}"
    );

    let (x, y, z) = interpolated_position(&live.heights, hero_cell, hero_cell, 1.0);
    let mut transforms = live.base_transforms.clone();
    transforms[live.figures[0].node] = figure_transform(x, y, z);
    let Some(frame) = render_live_offscreen(
        &live,
        view.render_camera(800, 600),
        &transforms,
        &[],
        800,
        600,
    )
    .unwrap() else {
        eprintln!("skipped: no adapter");
        return;
    };
    assert_eq!((frame.width, frame.height), (800, 600));
    let colours: BTreeSet<[u8; 3]> = frame
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .map(|p| [p[0], p[1], p[2]])
        .collect();
    assert!(
        colours.len() > 20,
        "a lit, shaded terrain, not a flat fill: {}",
        colours.len()
    );
    // The hero marker is yellow; at least a few pixels are.
    let yellow = frame
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[0] > 200 && p[1] > 170 && p[2] < 90)
        .count();
    assert!(yellow > 20, "the highlighted hero is visible: {yellow} px");
    if let Some(out) = std::env::var_os("OPENFORCE_LIVE_PNG") {
        sf_render::write_png(std::path::Path::new(&out), &frame).unwrap();
    }
}
