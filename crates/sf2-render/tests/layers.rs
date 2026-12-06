// SPDX-License-Identifier: GPL-3.0-or-later
//! The ground layers on the retail maps (`docs/spec/SF2-RENDER.md`, `SF2-RENDER-LAYERS`): every
//! slot a cell shows names a colour texture; the `p301` ground is built, uploaded to the offscreen
//! renderer and read back, and each material's pixels land where the map's material grid says
//! (checked with one flat colour per layer, with the row-flipped reading as the control); the M1b
//! pictures go to `target/sf2-render/`. One test compares every layer's mean colour with the
//! colour map's over the cells that show it, with the normal-map files as the control.
//! Skips without `SPELLFORCE2_INSTALL`, the picture tests also without a graphics adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[path = "common/mod.rs"]
mod common;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;

use sf2_game::{Product, World};
use sf2_render::layers::{build_layered_scene, resolve_slots, DEFAULT_DAY, REPEAT_CELLS};
use sf2_render::{MapArt, Sf2Basis, CELL_SIZE};
use sf_render::gpu::{RenderBackend, WgpuBackend};
use sf_render::{write_png, Camera, CameraSpec, GpuFrame, Scene, TextureData, TexturePixels, Vec3};

fn pixel(frame: &GpuFrame, x: u32, y: u32) -> [u8; 3] {
    let at = ((y * frame.width + x) * 4) as usize;
    [frame.rgba8[at], frame.rgba8[at + 1], frame.rgba8[at + 2]]
}

fn luma(p: [u8; 3]) -> f64 {
    0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])
}

fn correlation(pairs: &[(f64, f64)]) -> f64 {
    let n = pairs.len() as f64;
    let (a, b) = pairs
        .iter()
        .fold((0.0, 0.0), |(a, b), p| (a + p.0, b + p.1));
    let (a, b) = (a / n, b / n);
    let (mut cov, mut va, mut vb) = (0.0, 0.0, 0.0);
    for (x, y) in pairs {
        cov += (x - a) * (y - b);
        va += (x - a) * (x - a);
        vb += (y - b) * (y - b);
    }
    cov / (va.sqrt() * vb.sqrt())
}

#[test]
fn every_used_slot_of_every_gold_map_names_a_colour_texture() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mount = common::mount(&install);
    let keys = common::map_keys(&mount);
    let (mut used, mut substituted) = (0usize, 0usize);
    let mut extensions = BTreeMap::<String, usize>::new();
    let mut seen = HashMap::<String, bool>::new();
    let mut unresolved = Vec::new();
    for key in &keys {
        let map = sf2_map::Map::parse(&mount.read(key).unwrap()).unwrap();
        let art = MapArt::from_map(&map).unwrap_or_else(|e| panic!("{key}: {e}"));
        // Existence only: the file's bytes are not needed here.
        let mut source = |path: &str| {
            let hit = *seen
                .entry(path.to_string())
                .or_insert_with(|| mount.read(path).is_ok());
            hit.then(Vec::new)
        };
        let found = resolve_slots(&art.palette, &mut source);
        let mut slots = art.materials.clone();
        slots.sort_unstable();
        slots.dedup();
        for slot in slots {
            used += 1;
            let Some(file) = &found[usize::from(slot)] else {
                unresolved.push(format!(
                    "{key}: slot {slot} {}",
                    art.palette[usize::from(slot)]
                ));
                continue;
            };
            substituted += usize::from(file.substituted_from.is_some());
            let name = file.file.to_ascii_lowercase();
            assert!(
                !name.contains("_n."),
                "{key}: slot {slot} resolved to a normal map {name}"
            );
            *extensions
                .entry(name[name.rfind('.').unwrap()..].to_string())
                .or_default() += 1;
        }
    }
    eprintln!(
        "{} maps, {used} used slots, {substituted} substituted, files by extension {extensions:?}, \
         unresolved {}",
        keys.len(),
        unresolved.len()
    );
    assert!(unresolved.is_empty(), "{unresolved:#?}");
    assert!(used > 1000, "{used}");
}

/// A camera straight above the map, `+z` at the top of the picture.
fn top_camera(art: &MapArt) -> Camera {
    let (w, d) = (art.ground.width(), art.ground.depth());
    let length = f32::from(w.max(d) - 1) * CELL_SIZE;
    let (_, high) = art.ground.range();
    let centre = Sf2Basis::world_vec([
        f32::from(w - 1) * CELL_SIZE * 0.5,
        0.0,
        f32::from(d - 1) * CELL_SIZE * 0.5,
    ]);
    let height = length * 0.5 / (22.5f32.to_radians()).tan() + high;
    Camera::look_at(
        centre + Vec3::new(0.0, height, 0.0),
        centre,
        Vec3::new(0.0, 0.0, 1.0),
    )
    .with_clip(1.0, height * 2.0)
}

const TOP_PIXELS: u32 = 2048;

/// The pixel under the centre of cell `(x, y)` in a top-down frame.
fn cell_pixel(art: &MapArt, camera: &Camera, x: u16, y: u16) -> Option<(u32, u32)> {
    // The centre lies on the cell's diagonal, which alternates with the cell's parity
    // (`SF2-RENDER-GROUND`).
    let ends = if (x + y).is_multiple_of(2) {
        [(x, y), (x + 1, y + 1)]
    } else {
        [(x + 1, y), (x, y + 1)]
    };
    let h =
        (art.ground.sample(ends[0].0, ends[0].1)? + art.ground.sample(ends[1].0, ends[1].1)?) * 0.5;
    let point = Sf2Basis::world_vec([
        (f32::from(x) + 0.5) * CELL_SIZE,
        h,
        (f32::from(y) + 0.5) * CELL_SIZE,
    ]);
    let [px, py, _, pw] = camera.view_projection(1.0).transform_point4(point);
    let sx = ((px / pw) * 0.5 + 0.5) * TOP_PIXELS as f32;
    let sy = (0.5 - (py / pw) * 0.5) * TOP_PIXELS as f32;
    let inside = 0.0..TOP_PIXELS as f32;
    (inside.contains(&sx) && inside.contains(&sy)).then_some((sx as u32, sy as u32))
}

fn render_top(art: &MapArt, scene: &mut Scene) -> Option<GpuFrame> {
    scene.camera = CameraSpec::named("top", top_camera(art));
    let backend = WgpuBackend::create(scene).unwrap()?;
    Some(
        backend
            .render_offscreen(scene, TOP_PIXELS, TOP_PIXELS)
            .unwrap(),
    )
}

/// Whether the water pass covers a cell: bit 0 of its flag byte.
fn wet(world: &World, x: u16, y: u16) -> bool {
    world.flag_at(u32::from(x), u32::from(y)).unwrap_or(0) & 1 != 0
}

/// Cells whose 3x3 neighbourhood shows one material, so no cross-fade reaches their centre, on
/// ground flat enough (the samples of that neighbourhood within one world unit) that a top-down
/// pixel lands in the cell it aims at: on a cliff it lands beside it. Water cells are left out: the
/// water pass draws over them (`SF2-RENDER-WATER`).
fn interior_cells(art: &MapArt, world: &World) -> Vec<(u16, u16, u8)> {
    let (w, d) = (art.ground.width(), art.ground.depth());
    let at = |x: u16, y: u16| art.materials[usize::from(y) * usize::from(w) + usize::from(x)];
    let mut out = Vec::new();
    for y in 2..d - 3 {
        for x in 2..w - 3 {
            let slot = at(x, y);
            let heights = (y - 1..=y + 2)
                .flat_map(|cy| (x - 1..=x + 2).map(move |cx| (cx, cy)))
                .filter_map(|(cx, cy)| art.ground.sample(cx, cy));
            let (low, high) = heights.fold((f32::MAX, f32::MIN), |(l, h), v| (l.min(v), h.max(v)));
            if !wet(world, x, y)
                && high - low <= 1.0
                && (y - 1..=y + 1).all(|cy| (x - 1..=x + 1).all(|cx| at(cx, cy) == slot))
            {
                out.push((x, y, slot));
            }
        }
    }
    out
}

#[test]
fn the_p301_ground_layers_render_where_the_material_grid_says() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mount = common::mount(&install);
    let key = common::map_keys(&mount)
        .into_iter()
        .find(|k| k.to_ascii_lowercase().replace('\\', "/").contains("/p301_"))
        .expect("the p301 map");
    let map = sf2_map::Map::parse(&mount.read(&key).unwrap()).unwrap();
    let art = MapArt::from_map(&map).unwrap();
    let world = World::load_bare(&map, Product::Gold).unwrap();
    let mut source = |path: &str| mount.read(path).ok();
    let (mut scene, layers) = build_layered_scene(&art, &world, &mut source, DEFAULT_DAY).unwrap();

    // The surface's cells per layer are the map's material grid.
    let surface = scene.terrain_surface.as_ref().unwrap();
    assert_eq!(surface.repeat_cells, REPEAT_CELLS);
    let (w, d) = (art.ground.width(), art.ground.depth());
    let side = surface.side;
    for (index, slot) in layers.slots.iter().enumerate() {
        let counted = (0..usize::from(d))
            .flat_map(|y| (0..usize::from(w)).map(move |x| y * side + x))
            .filter(|at| usize::from(surface.cell_layers[*at][0]) == index)
            .count();
        let grid = art.materials.iter().filter(|m| **m == slot.slot).count();
        assert_eq!((counted, slot.cells), (grid, grid), "slot {}", slot.slot);
        eprintln!(
            "layer {index:2} slot {:2} {:6} cells {:?} {}",
            slot.slot, slot.cells, slot.source_size, slot.source.file
        );
    }
    eprintln!(
        "{key}: {} layers at {} texels",
        layers.slots.len(),
        layers.side
    );

    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/sf2-render");
    let Some(backend) = WgpuBackend::create(&scene).unwrap() else {
        eprintln!("skipped: no graphics adapter");
        return;
    };
    let overview = backend.render_offscreen(&scene, 1280, 720).unwrap();
    write_png(&out.join("m1b-p301.png"), &overview).unwrap();
    drop(backend);
    // A close view of the middle of the map, where the texture repeat is visible.
    let overview_camera = scene.camera.clone();
    let centre = Sf2Basis::world_vec([
        f32::from(w) * CELL_SIZE * 0.5,
        art.ground.sample(w / 2, d / 2).unwrap(),
        f32::from(d) * CELL_SIZE * 0.5,
    ]);
    scene.camera = CameraSpec::named(
        "close",
        Camera::look_at(centre + Vec3::new(0.0, 28.0, -30.0), centre, Vec3::Y)
            .with_clip(0.5, 2000.0),
    );
    let backend = WgpuBackend::create(&scene).unwrap().expect("the adapter");
    let close = backend.render_offscreen(&scene, 1280, 720).unwrap();
    write_png(&out.join("m1b-p301-close.png"), &close).unwrap();
    drop(backend);
    scene.camera = overview_camera;

    let camera = top_camera(&art);
    let top = render_top(&art, &mut scene).expect("the adapter");
    write_png(&out.join("m1b-p301-top.png"), &top).unwrap();

    // The textured ground still agrees with the map's own colour picture, row order included, over
    // the cells the water pass does not cover (`SF2-RENDER-WATER`).
    let (mut flipped, mut upright) = (Vec::new(), Vec::new());
    let mut skipped = 0usize;
    for cy in (4..d - 5).step_by(4) {
        for cx in (4..w - 5).step_by(4) {
            if wet(&world, cx, cy) {
                skipped += 1;
                continue;
            }
            let Some((sx, sy)) = cell_pixel(&art, &camera, cx, cy) else {
                continue;
            };
            let seen = luma(pixel(&top, sx, sy));
            let texel = |row: u16| {
                let [r, g, b, _] = art.colour.rgba(u32::from(cx), u32::from(row)).unwrap();
                luma([r, g, b])
            };
            flipped.push((seen, texel(d - 1 - cy)));
            upright.push((seen, texel(cy)));
        }
    }
    let (good, bad) = (correlation(&flipped), correlation(&upright));
    eprintln!(
        "{key}: textured ground against the colour map over {} dry cells ({skipped} water cells \
         skipped): flipped {good:.3}, unflipped {bad:.3}",
        flipped.len()
    );
    assert!(flipped.len() > 1000, "{}", flipped.len());
    assert!(good > 0.4, "{good}");
    assert!(good > bad + 0.2, "{good} vs {bad}");

    // One flat colour per layer, unlit: each interior cell must show its own layer's colour.
    let count = layers.slots.len();
    let mut flat = Vec::with_capacity(count);
    for index in 0..count {
        let colour = [
            (index % 4) as u8 * 75 + 20,
            (index / 4 % 4) as u8 * 75 + 20,
            (index / 16 % 4) as u8 * 110 + 20,
            255,
        ];
        flat.push(TextureData {
            name: format!("flat {index}"),
            width: 4,
            height: 4,
            pixels: TexturePixels::rgba(colour.repeat(16)),
            verdicts: None,
        });
    }
    let flat = Arc::new(flat);
    let surface = scene.terrain_surface.as_mut().unwrap();
    surface.layers = Arc::clone(&flat);
    surface.detail_layers = flat;
    surface.lightmap = None;
    scene.light = None;
    let frame = render_top(&art, &mut scene).expect("the adapter");
    write_png(&out.join("m1b-p301-slots.png"), &frame).unwrap();

    let cells = interior_cells(&art, &world);
    let mut samples = Vec::new();
    for (x, y, slot) in &cells {
        if let Some((sx, sy)) = cell_pixel(&art, &camera, *x, *y) {
            samples.push((*x, *y, *slot, pixel(&frame, sx, sy).map(f64::from)));
        }
    }
    // Each layer's rendered colour is the median of its own samples.
    let centres: BTreeMap<u8, [f64; 3]> = layers
        .slots
        .iter()
        .filter_map(|s| {
            let mine: Vec<[f64; 3]> = samples
                .iter()
                .filter(|p| p.2 == s.slot)
                .map(|p| p.3)
                .collect();
            let median = |k: usize| {
                let mut v: Vec<f64> = mine.iter().map(|c| c[k]).collect();
                v.sort_by(f64::total_cmp);
                v.get(v.len() / 2).copied()
            };
            Some((s.slot, [median(0)?, median(1)?, median(2)?]))
        })
        .collect();
    let nearest = |c: [f64; 3]| {
        *centres
            .iter()
            .min_by(|a, b| {
                let dist = |m: &[f64; 3]| (0..3).map(|k| (m[k] - c[k]).powi(2)).sum::<f64>();
                dist(a.1).total_cmp(&dist(b.1))
            })
            .unwrap()
            .0
    };
    let mut seen_of = BTreeMap::<u8, (usize, usize)>::new();
    let (mut right, mut control) = (0usize, 0usize);
    for (x, y, slot, colour) in &samples {
        let got = nearest(*colour);
        let entry = seen_of.entry(*slot).or_default();
        entry.0 += 1;
        entry.1 += usize::from(got == *slot);
        right += usize::from(got == *slot);
        let mirrored = art.materials[usize::from(d - 1 - *y) * usize::from(w) + usize::from(*x)];
        control += usize::from(got == mirrored);
    }
    let share = right as f64 / samples.len() as f64;
    let control = control as f64 / samples.len() as f64;
    for (slot, (total, hit)) in &seen_of {
        eprintln!(
            "slot {slot:2}: {hit}/{total} interior cells show it, {:?}",
            centres[slot]
        );
        assert!(*hit * 100 >= *total * 95, "slot {slot}: {hit}/{total}");
    }
    // Two layers must not render alike, or the test would pass by accident.
    let all: Vec<&[f64; 3]> = centres.values().collect();
    for (i, a) in all.iter().enumerate() {
        for b in &all[i + 1..] {
            assert!((0..3).any(|k| (a[k] - b[k]).abs() > 8.0), "{a:?} {b:?}");
        }
    }
    eprintln!(
        "{key}: {} interior cells of {} materials, {share:.4} show their own layer (mirrored \
         rows {control:.4})",
        samples.len(),
        centres.len()
    );
    assert!(samples.len() > 1000 && centres.len() > 5);
    assert!(share > 0.99, "{share}");
    assert!(control < 0.6, "{control}");
}

/// The mean colour of an RGBA8 buffer.
fn mean(rgba: &[u8]) -> [f64; 3] {
    let mut sum = [0.0; 3];
    for p in rgba.chunks(4) {
        for k in 0..3 {
            sum[k] += f64::from(p[k]);
        }
    }
    sum.map(|s| s / (rgba.len() / 4) as f64)
}

#[test]
fn layer_colours_follow_the_colour_map_and_the_normal_maps_do_not() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mount = common::mount(&install);
    // Every texture is decoded once.
    let mut cache = HashMap::<String, Option<[f64; 3]>>::new();
    let mut mean_of = |path: &str| {
        *cache.entry(path.to_string()).or_insert_with(|| {
            let bytes = mount.read(path).ok()?;
            let image = sf_image::decode(&bytes).unwrap_or_else(|e| panic!("{path}: {e}"));
            Some(mean(&image.pixels))
        })
    };
    // (texture mean luma, colour map mean luma of the slot's cells), the same with `_n`, and
    // (texture red minus blue, colour map red minus blue).
    let (mut colour, mut normal, mut hue) = (Vec::new(), Vec::new(), Vec::new());
    for key in common::map_keys(&mount) {
        let map = sf2_map::Map::parse(&mount.read(&key).unwrap()).unwrap();
        let art = MapArt::from_map(&map).unwrap();
        let mut exists = |path: &str| mount.source(path).map(|_| Vec::new());
        let found = resolve_slots(&art.palette, &mut exists);
        let (w, d) = (art.ground.width(), art.ground.depth());
        let mut sums = [(0usize, [0.0f64; 3]); 32];
        for y in 0..d {
            for x in 0..w {
                let slot = art.materials[usize::from(y) * usize::from(w) + usize::from(x)];
                let t = art.colour.rgba(u32::from(x), u32::from(d - 1 - y)).unwrap();
                let entry = &mut sums[usize::from(slot)];
                entry.0 += 1;
                for (sum, value) in entry.1.iter_mut().zip(t) {
                    *sum += f64::from(value);
                }
            }
        }
        for (slot, (cells, sum)) in sums.iter().enumerate() {
            if *cells < 200 {
                continue;
            }
            let file = &found[slot].as_ref().unwrap().file;
            let baked = sum.map(|s| s / *cells as f64);
            let l = |c: [f64; 3]| 0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2];
            let texture = mean_of(file).unwrap();
            colour.push((l(texture), l(baked)));
            hue.push((texture[0] - texture[2], baked[0] - baked[2]));
            let dot = file.rfind('.').unwrap();
            if let Some(n) = mean_of(&format!("{}_n{}", &file[..dot], &file[dot..])) {
                normal.push((l(n), l(baked)));
            }
        }
    }
    let (good, bad, warm) = (
        correlation(&colour),
        correlation(&normal),
        correlation(&hue),
    );
    eprintln!(
        "{} slots: texture colour against colour map {good:.3}, red minus blue {warm:.3}; {} \
         slots with a normal map beside it: {bad:.3}",
        colour.len(),
        normal.len()
    );
    assert!(colour.len() > 500);
    assert!(good > 0.6, "{good}");
    // Weaker than the luma (the colour map is baked with its own light), but a swapped channel
    // order would negate it.
    assert!(warm > 0.2, "{warm}");
    assert!(good > bad + 0.3, "{good} vs {bad}");
}
