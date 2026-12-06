// SPDX-License-Identifier: GPL-3.0-or-later
//! The water proof over the Gold corpus and the p301 offscreen smoke (`SF2-RENDER-WATER`).
//!
//! The renderer floods each map's water from its records on a dry grid. This file proves that the
//! flood reproduces the stored water bit: it re-derives the stored bodies (4-connected components)
//! itself and requires, for every body a record starts in, that the flooded cells are exactly the
//! body's cells, and that no flood covers a dry cell. Bodies no record starts in are counted with
//! their cells. Then `p301_iron_fields` is rendered with and without the water pass to
//! `target/sf2-render/water-p301.png` and the water must have changed the picture towards its own
//! colour.
//!
//! Skips without `SPELLFORCE2_INSTALL` (and the smoke also without a graphics adapter).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[path = "common/mod.rs"]
mod common;

use std::collections::{BTreeSet, VecDeque};
use std::path::PathBuf;

use sf2_game::{Product, World};
use sf2_map::{Map, Water, Waters};
use sf2_render::water;
use sf2_render::{build_scene, MapArt, CELL_SIZE};
use sf_render::gpu::{RenderBackend, WgpuBackend};
use sf_render::NodeKind;
use sf_render::{write_png, GpuFrame};

/// The map's water bit and level-0 heights, row-major (`y * width + x`).
fn grids(world: &World) -> (u16, u16, Vec<u8>, Vec<f32>) {
    let width = u16::try_from(world.width()).unwrap();
    let depth = u16::try_from(world.height()).unwrap();
    let terrain = world.terrain().expect("a terrain");
    let mut flags = Vec::with_capacity(usize::from(width) * usize::from(depth));
    let mut heights = Vec::with_capacity(flags.capacity());
    for y in 0..u32::from(depth) {
        for x in 0..u32::from(width) {
            flags.push(world.flag_at(x, y).expect("a flag"));
            heights.push(terrain.sample(x, y).expect("a height"));
        }
    }
    (width, depth, flags, heights)
}

/// The map's water records (chunk 1008), or none.
fn records(map: &Map) -> Vec<Water> {
    map.chunk(1008)
        .map(|c| {
            Waters::parse(c.raw())
                .expect("water records")
                .waters()
                .to_vec()
        })
        .unwrap_or_default()
}

/// The test's own 4-connected walk of the water bit, and the component each cell is in.
fn components(width: u16, depth: u16, flags: &[u8]) -> (Vec<Vec<(u16, u16)>>, Vec<usize>) {
    let (columns, rows) = (usize::from(width), usize::from(depth));
    let mut label = vec![usize::MAX; columns * rows];
    let mut out: Vec<Vec<(u16, u16)>> = Vec::new();
    let mut queue = VecDeque::new();
    for start in 0..columns * rows {
        if flags[start] & 1 == 0 || label[start] != usize::MAX {
            continue;
        }
        let id = out.len();
        let mut cells = Vec::new();
        label[start] = id;
        queue.push_back(start);
        while let Some(at) = queue.pop_front() {
            let (x, y) = ((at % columns) as u16, (at / columns) as u16);
            cells.push((x, y));
            for (dx, dy) in [(1i32, 0i32), (-1, 0), (0, 1), (0, -1)] {
                let (nx, ny) = (i32::from(x) + dx, i32::from(y) + dy);
                if nx < 0 || ny < 0 || nx >= i32::from(width) || ny >= i32::from(depth) {
                    continue;
                }
                let to = usize::from(ny as u16) * columns + usize::from(nx as u16);
                if flags[to] & 1 != 0 && label[to] == usize::MAX {
                    label[to] = id;
                    queue.push_back(to);
                }
            }
        }
        out.push(cells);
    }
    (out, label)
}

#[test]
fn the_flood_reproduces_the_stored_water_of_every_gold_map() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mount = common::mount(&install);
    let keys = common::map_keys(&mount);
    assert_eq!(keys.len(), 112, "the corpus has 112 distinct maps");

    let (mut with_water, mut record_count, mut on_water) = (0usize, 0usize, 0usize);
    let (mut bodies, mut stored_cells) = (0usize, 0usize);
    let (mut started, mut started_cells, mut several) = (0usize, 0usize, 0usize);
    let (mut orphan, mut orphan_cells) = (0usize, 0usize);
    let (mut regions_found, mut flooded_cells, mut dry_flooded) = (0usize, 0usize, 0usize);
    let (mut deep_equal, mut deep_differs) = (0usize, 0usize);
    let mut deep_without_water = 0usize;
    let mut exceptions = Vec::new();

    for key in &keys {
        let image = mount.read(key).unwrap_or_else(|e| panic!("{key}: {e}"));
        let map = Map::parse(&image).unwrap_or_else(|e| panic!("{key}: {e}"));
        let world = World::load_bare(&map, Product::Gold).unwrap_or_else(|e| panic!("{key}: {e}"));
        let waters = records(&map);
        let (width, depth, flags, heights) = grids(&world);
        let columns = usize::from(width);
        let index = |(x, y): (u16, u16)| usize::from(y) * columns + usize::from(x);
        record_count += waters.len();
        let (found, label) = components(width, depth, &flags);
        let drawn = water::regions(width, depth, &flags, &heights, &waters)
            .unwrap_or_else(|e| panic!("{key}: {e}"));

        // Bit 1 is only read on a water cell (the setter writes 1 or 3).
        deep_without_water += flags.iter().filter(|f| *f & 2 != 0 && *f & 1 == 0).count();
        with_water += usize::from(!found.is_empty());
        bodies += found.len();
        stored_cells += found.iter().map(Vec::len).sum::<usize>();

        // Which bodies a record starts in.
        let mut starts = vec![0usize; found.len()];
        for record in &waters {
            let Some(start) = water::start_cell(record, width, depth) else {
                continue;
            };
            if let Some(n) = starts.get_mut(label[index(start)]) {
                *n += 1;
                on_water += 1;
            }
        }

        // The flood, cell by cell.
        let mut flooded = vec![false; flags.len()];
        regions_found += drawn.len();
        for region in &drawn {
            assert_eq!(region.level, waters[region.record].level(), "{key}");
            for &cell in &region.cells {
                let at = index(cell);
                assert!(!flooded[at], "{key}: cell {cell:?} flooded twice");
                flooded[at] = true;
                flooded_cells += 1;
                if flags[at] & 1 == 0 {
                    dry_flooded += 1;
                    continue;
                }
                // The deep bit: more than 0.5 of water over the ground the flood compared.
                let record = &waters[region.record];
                let (x, y) = (usize::from(cell.0), usize::from(cell.1));
                let sample =
                    |x: usize, y: usize| heights[(y % usize::from(depth)) * columns + x % columns];
                let ground = if record.version() >= 3 && !record.flagged() {
                    sample(x, y)
                        .min(sample(x + 1, y))
                        .min(sample(x, y + 1))
                        .min(sample(x + 1, y + 1))
                } else {
                    sample(x, y)
                };
                let deep = f64::from(region.level) - f64::from(ground) > 0.5;
                if deep == (flags[at] & 2 != 0) {
                    deep_equal += 1;
                } else {
                    deep_differs += 1;
                }
            }
        }
        for (id, body) in found.iter().enumerate() {
            let covered = body.iter().filter(|c| flooded[index(**c)]).count();
            if starts[id] == 0 {
                eprintln!(
                    "{key}: body {id} of {} cells has no start record",
                    body.len()
                );
                orphan += 1;
                orphan_cells += body.len();
                if covered != 0 {
                    exceptions.push(format!(
                        "{key}: body {id} has no start record, yet {covered} of {} cells flood",
                        body.len()
                    ));
                }
            } else {
                started += 1;
                several += usize::from(starts[id] > 1);
                started_cells += body.len();
                if covered != body.len() {
                    exceptions.push(format!(
                        "{key}: body {id}: {covered} of {} stored cells flood",
                        body.len()
                    ));
                }
            }
        }
    }

    eprintln!(
        "{} maps ({with_water} with water), {record_count} records ({on_water} start on a stored \
         water cell), {bodies} stored bodies, {stored_cells} cells\nbodies with a start record: \
         {started} ({started_cells} cells, {several} with several records); without: {orphan} \
         ({orphan_cells} cells)\nfresh flood: {regions_found} regions, {flooded_cells} cells, \
         {dry_flooded} of them dry in the stored grid\ndeep bit equals level - ground > 0.5 on \
         {deep_equal} cells and differs on {deep_differs}; deep without water: \
         {deep_without_water}",
        keys.len()
    );
    for line in &exceptions {
        eprintln!("{line}");
    }
    assert!(exceptions.is_empty(), "{} exceptions", exceptions.len());
    assert_eq!(dry_flooded, 0, "no flood covers a cell the map stores dry");
    assert_eq!(flooded_cells, started_cells);
    assert_eq!(with_water, 95, "95 of the 112 Gold maps carry water");
    assert_eq!(record_count, 898);
    assert_eq!(bodies, 929);
    assert_eq!(stored_cells, 1_538_040);
    assert_eq!(on_water, 898, "every record starts on a stored water cell");
    assert_eq!(regions_found, 898, "every record floods");
    assert_eq!(several, 0);
    assert_eq!((started, started_cells), (898, 1_536_385));
    assert_eq!((orphan, orphan_cells), (31, 1_655));
    // Open: the deep bit of these cells is not `level - ground > 0.5` of the flood that covers
    // them (`SF2-RENDER-WATER`).
    assert_eq!((deep_equal, deep_differs), (1_528_715, 7_670));
    assert_eq!(deep_without_water, 0, "bit 1 is only set with bit 0");
}

fn luma(p: &[u8]) -> f64 {
    0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])
}

fn pixel(frame: &GpuFrame, x: u32, y: u32) -> &[u8] {
    &frame.rgba8[((y * frame.width + x) * 4) as usize..][..4]
}

#[test]
fn the_p301_water_renders_offscreen() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mount = common::mount(&install);
    let key = common::map_keys(&mount)
        .into_iter()
        .find(|k| k.to_ascii_lowercase().replace('\\', "/").contains("/p301_"))
        .expect("the p301 map");
    let map = Map::parse(&mount.read(&key).unwrap()).unwrap();
    let art = MapArt::from_map(&map).unwrap();
    let world = World::load_bare(&map, Product::Gold).unwrap();
    let scene = build_scene(&art, &world).unwrap();

    // The ground and the water are the scene's two nodes.
    assert_eq!(scene.node_count(), 2, "{key}");
    let water_node = scene
        .nodes
        .iter()
        .find(|n| n.label == "water")
        .expect("the water node");
    assert_eq!(water_node.kind, NodeKind::Object);
    let mesh = scene.mesh(water_node.mesh).unwrap();
    assert!(!mesh.indices.is_empty(), "{key}: the water mesh is empty");

    let waters = records(&map);
    let (width, depth, flags, heights) = grids(&world);
    let regions = water::regions(width, depth, &flags, &heights, &waters).unwrap();
    let levels: BTreeSet<u32> = regions.iter().map(|r| r.level.to_bits()).collect();
    eprintln!(
        "{key}: {} water regions, {} cells, levels {:?}",
        regions.len(),
        regions.iter().map(|r| r.cells.len()).sum::<usize>(),
        levels
            .iter()
            .map(|l| f32::from_bits(*l))
            .collect::<Vec<_>>()
    );
    assert!(regions.len() >= 4, "{key}: {} water regions", regions.len());
    // Every drawn vertex stands at one of the regions' levels, inside the map.
    for vertex in &mesh.vertices {
        assert!(
            levels.contains(&vertex.position[1].to_bits()),
            "{key}: vertex at {} is not at a region level",
            vertex.position[1]
        );
        assert!(vertex.position[0] >= 0.0);
        assert!(vertex.position[2] >= 0.0);
        assert!(vertex.position[0] <= f32::from(width) * CELL_SIZE);
        assert!(vertex.position[2] <= f32::from(depth) * CELL_SIZE);
    }
    assert_eq!(mesh.indices.len() % 6, 0);
    assert!(!mesh.submeshes.is_empty());

    let Some(backend) = WgpuBackend::create(&scene).unwrap() else {
        eprintln!("skipped: no graphics adapter");
        return;
    };
    let wet = backend.render_offscreen(&scene, 1280, 720).unwrap();
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/sf2-render");
    write_png(&out.join("water-p301.png"), &wet).unwrap();

    // The same frame with the water node dropped: every pixel the water covers differs, and the
    // change is towards the water's own blue (not a white or an opaque patch). A backend is bound
    // to the scene it was built from, so the dry frame gets its own.
    let mut dry = scene.clone();
    dry.nodes.retain(|n| n.label != "water");
    drop(backend);
    let backend = WgpuBackend::create(&dry).unwrap().expect("the adapter");
    let land = backend.render_offscreen(&dry, 1280, 720).unwrap();

    let (mut differing, mut red, mut blue) = (0usize, 0.0f64, 0.0f64);
    for (a, b) in wet.rgba8.chunks(4).zip(land.rgba8.chunks(4)) {
        if a != b {
            differing += 1;
            red += f64::from(a[0]) - f64::from(b[0]);
            blue += f64::from(a[2]) - f64::from(b[2]);
        }
    }
    let share = differing as f64 / (wet.width * wet.height) as f64;
    let (mean_red, mean_blue) = (
        red / differing.max(1) as f64,
        blue / differing.max(1) as f64,
    );
    eprintln!(
        "{key}: the water changes {share:.3} of the frame, mean red {mean_red:+.1}, blue \
         {mean_blue:+.1}"
    );
    assert!(
        share > 0.01,
        "{key}: the water changes only {share} of the frame"
    );
    assert!(
        mean_blue > mean_red + 5.0,
        "{key}: the water is not its blue: red {mean_red} blue {mean_blue}"
    );
    // The picture is not a uniform wash: the ground still varies through the water.
    let values: Vec<f64> = (0..720)
        .flat_map(|y| (0..1280).map(move |x| (x, y)))
        .filter(|(x, y)| pixel(&wet, *x, *y) != pixel(&land, *x, *y))
        .map(|(x, y)| luma(pixel(&wet, x, y)))
        .collect();
    assert!(values.len() > 1000);
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    let spread =
        (values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / values.len() as f64).sqrt();
    assert!(spread > 5.0, "{key}: the water is a flat wash: {spread}");
}
