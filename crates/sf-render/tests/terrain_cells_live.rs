// SPDX-License-Identifier: GPL-3.0-or-later
//! A painted tile reaches the ground without a scene rebuild: the renderer rewrites the cells a
//! stroke changed in its two per-cell data textures (`GpuRenderer::update_terrain_cells`) and, when
//! a cell leaves or enters the void, the ground's index list (`update_terrain_indices`).
//!
//! Measured on the corpus before this (`apps/editor/src/shell.rs`, `patch_ground`): a 90-cell
//! stroke was on screen 6.3-8.8 s after the stroke, because the only path was the editor's whole
//! scene rebuild. These tests prove the pixels move with a cell write, on the real render path;
//! they skip without an adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::gpu::{Frame, GpuContext, GpuRenderer};
use sf_render::math::{Mat4, Vec3};
use sf_render::scene::{Material, Node, NodeKind, Scene, TextureData, TexturePixels};
use sf_render::{
    grid_quad_indices, terrain_mesh_from_height_field, Camera, CellPaint, TerrainScale,
    TerrainSurface,
};

const SIDE: u16 = 8;
const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;

/// One device at a time in this binary (the renderer's own capture rig holds the same lock).
fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// A square ground picture of one opaque colour (alpha 255: no strip).
fn solid(name: &str, rgb: [u8; 3]) -> TextureData {
    let mut pixels = Vec::new();
    for _ in 0..16 * 16 {
        pixels.extend_from_slice(&[rgb[0], rgb[1], rgb[2], 255]);
    }
    TextureData {
        name: name.to_string(),
        width: 16,
        height: 16,
        pixels: TexturePixels::rgba(pixels),
        verdicts: None,
    }
}

/// A flat ground whose every cell is layer 0 (red); `keep` names the cells that draw a quad.
fn scene(keep: impl Fn(usize, usize) -> bool) -> Scene {
    let side = usize::from(SIDE);
    let heights = vec![200u16; side * side];
    let mut mesh = terrain_mesh_from_height_field(SIDE, &heights, TerrainScale::ENGINE).unwrap();
    // The terrain shader reads the cell coordinate from the vertex uv (the live build's rule).
    for (i, v) in mesh.vertices.iter_mut().enumerate() {
        v.uv = [(i % side) as f32, (i / side) as f32];
    }
    mesh.indices = grid_quad_indices(SIDE, SIDE, keep);
    let index_count = mesh.indices.len();
    if let Some(sub) = mesh.submeshes.first_mut() {
        sub.index_count = index_count;
    }
    let (lo, hi) = mesh.vertices.iter().fold(
        (
            Vec3::new(f32::MAX, f32::MAX, f32::MAX),
            Vec3::new(f32::MIN, f32::MIN, f32::MIN),
        ),
        |(lo, hi), v| {
            let p = Vec3::from_array(v.position);
            (
                Vec3::new(lo.x.min(p.x), lo.y.min(p.y), lo.z.min(p.z)),
                Vec3::new(hi.x.max(p.x), hi.y.max(p.y), hi.z.max(p.z)),
            )
        },
    );
    let centre = Vec3::new((lo.x + hi.x) * 0.5, hi.y, (lo.z + hi.z) * 0.5);
    let mut scene = Scene::empty();
    scene.camera = sf_render::CameraSpec::named(
        "terrain cells",
        Camera::look_at(
            centre + Vec3::new(0.0, 9.0, -0.01),
            centre,
            Vec3::new(0.0, 0.0, -1.0),
        )
        .with_clip(0.2, 500.0),
    );
    scene
        .materials
        .push(Material::flat(Some("terrain".to_string()), [1.0; 4]));
    for sm in &mut mesh.submeshes {
        sm.material = 0;
    }
    scene.meshes.push(mesh.into());
    scene.nodes.push(Node {
        mesh: 0,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Terrain,
        label: "terrain".to_string(),
        skinned: false,
    });
    let red = solid("red", [220, 30, 30]);
    let blue = solid("blue", [30, 30, 220]);
    scene.terrain_surface = Some(TerrainSurface {
        side,
        layers: vec![red.clone(), blue.clone()].into(),
        detail_layers: vec![red, blue].into(),
        normal_layers: Vec::new().into(),
        detail_is_base: vec![true, true],
        mirrored: Vec::new(),
        d_variant_from: 2,
        cell_layers: vec![[0, 0, 0, 0]; side * side],
        cell_weights: vec![[255, 0, 0, 0]; side * side],
        repeat_cells: 4.0,
        base_repeats: 4.0,
        mesh: 0,
        lightmap: None,
        heights: Vec::new(),
        contact: Vec::new(),
        overlay: Default::default(),
    });
    scene.light = Some(sf_render::SceneLight::neutral());
    scene
}

/// The mean colour of the frame's central quarter.
fn centre_mean(frame: &Frame) -> [f32; 3] {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let mut sum = [0f64; 3];
    let mut n = 0f64;
    for y in h * 3 / 8..h * 5 / 8 {
        for x in w * 3 / 8..w * 5 / 8 {
            let i = (y * w + x) * 4;
            for (c, total) in sum.iter_mut().enumerate() {
                *total += f64::from(frame.rgba8[i + c]);
            }
            n += 1.0;
        }
    }
    [
        (sum[0] / n) as f32,
        (sum[1] / n) as f32,
        (sum[2] / n) as f32,
    ]
}

/// The mean colour of the frame's left and right halves.
fn half_means(frame: &Frame) -> ([f32; 3], [f32; 3]) {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let mut left = [0f64; 3];
    let mut right = [0f64; 3];
    let mut n = 0f64;
    for y in h * 3 / 8..h * 5 / 8 {
        for x in 0..w {
            let i = (y * w + x) * 4;
            let target = if x < w / 2 { &mut left } else { &mut right };
            for (c, total) in target.iter_mut().enumerate() {
                *total += f64::from(frame.rgba8[i + c]);
            }
            n += 1.0;
        }
    }
    let half = n * 0.5;
    (
        [
            (left[0] / half) as f32,
            (left[1] / half) as f32,
            (left[2] / half) as f32,
        ],
        [
            (right[0] / half) as f32,
            (right[1] / half) as f32,
            (right[2] / half) as f32,
        ],
    )
}

fn frame_of(context: &GpuContext, renderer: &mut GpuRenderer, scene: &Scene) -> Frame {
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    renderer.set_clock(Some(0.0));
    let _ = renderer
        .render_offscreen(
            &context.device,
            &context.queue,
            scene,
            WIDTH,
            HEIGHT,
            format,
        )
        .unwrap();
    renderer
        .render_offscreen(
            &context.device,
            &context.queue,
            scene,
            WIDTH,
            HEIGHT,
            format,
        )
        .unwrap()
}

/// Painting every cell with another ground's layer turns the ground that colour in the next
/// frame: the two data textures are the shader's only source for the cell mix.
#[test]
fn a_painted_cell_changes_the_ground_without_a_rebuild() {
    let _gpu = gpu_lock();
    let Some(context) = GpuContext::create().unwrap() else {
        return;
    };
    let scene = scene(|_, _| true);
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
    let before = centre_mean(&frame_of(&context, &mut renderer, &scene));
    assert!(
        before[0] > before[2] + 20.0,
        "the ground starts red: {before:?}"
    );

    let side = usize::from(SIDE);
    let cells: Vec<CellPaint> = (0..side * side)
        .map(|at| {
            CellPaint::new(
                (at % side) as u16,
                (at / side) as u16,
                [1, 0, 0, 0],
                [255, 0, 0, 0],
            )
        })
        .collect();
    let written = renderer.update_terrain_cells(&context.queue, &cells);
    assert_eq!(written, side * side, "every named cell is written");
    let after = centre_mean(&frame_of(&context, &mut renderer, &scene));
    assert!(
        after[2] > after[0] + 20.0,
        "the painted ground is blue: {before:?} -> {after:?}"
    );
}

/// The void's case: a ground with no quad for its right-hand cells draws nothing there; putting
/// the missing quads into the index list makes the ground appear there.
#[test]
fn a_quad_that_leaves_the_void_appears_with_an_index_update() {
    let _gpu = gpu_lock();
    let Some(context) = GpuContext::create().unwrap() else {
        return;
    };
    let half = usize::from(SIDE) / 2;
    // The camera's up is -Z, so the world's larger x is the screen's left: the last columns are
    // the ones with ground.
    let mut scene = scene(|x, _| x >= half);
    let scene_before = scene.clone();
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
    let (left, right) = half_means(&frame_of(&context, &mut renderer, &scene_before));
    assert!(
        left[0] > right[0] + 20.0,
        "only the left half has ground: left {left:?}, right {right:?}"
    );

    // The new index list — every cell draws — exactly as the editor makes it from a tile layer.
    let Some(mesh) = scene.meshes.first_mut().map(std::sync::Arc::make_mut) else {
        panic!("the scene carries the ground mesh");
    };
    mesh.indices = grid_quad_indices(SIDE, SIDE, |_, _| true);
    let index_count = mesh.indices.len();
    if let Some(sub) = mesh.submeshes.first_mut() {
        sub.index_count = index_count;
    }
    let mesh = scene.meshes.first().cloned().unwrap();
    assert!(renderer.update_terrain_indices(&context.device, &context.queue, &mesh));

    let (left_after, right_after) = half_means(&frame_of(&context, &mut renderer, &scene));
    assert!(
        right_after[0] > right[0] + 20.0,
        "the right half has ground now: {right:?} -> {right_after:?}"
    );
    assert!(
        left_after[0] > left_after[2] + 20.0 && left_after[0] > right[0] + 20.0,
        "the drawn half stays ground: {left:?} -> {left_after:?}"
    );
}

/// A ground registered after the build (the editor's lazy registration): the array grows with a
/// layer in the gap before the end, the layers that moved keep their picture, and the cells that
/// named a moved layer are renumbered, so the ground looks the same until a stroke paints the new
/// layer (`GpuRenderer::grow_ground_layers`).
#[test]
fn a_ground_added_after_the_build_keeps_the_old_layers_and_shows_when_painted() {
    let _gpu = gpu_lock();
    let Some(context) = GpuContext::create().unwrap() else {
        return;
    };
    let scene = scene(|_, _| true);
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
    let side = usize::from(SIDE);
    let all = |layer: u8| -> Vec<CellPaint> {
        (0..side * side)
            .map(|at| {
                CellPaint::new(
                    (at % side) as u16,
                    (at / side) as u16,
                    [layer, 0, 0, 0],
                    [255, 0, 0, 0],
                )
            })
            .collect()
    };
    // Every cell shows layer 1 (blue), then a green layer goes in at index 1: blue is layer 2.
    renderer.update_terrain_cells(&context.queue, &all(1));
    let green = [solid("green", [30, 200, 30])];
    let grown = renderer
        .grow_ground_layers(
            &context.device,
            &context.queue,
            &sf_render::GroundGrowth {
                insert_at: 1,
                d_variant: false,
                base: &green,
                detail: &green,
            },
        )
        .unwrap();
    assert_eq!(grown, 3, "the array holds three layers now");
    let kept = centre_mean(&frame_of(&context, &mut renderer, &scene));
    assert!(
        kept[2] > kept[0] + 20.0 && kept[2] > kept[1] + 20.0,
        "the moved blue layer still draws blue: {kept:?}"
    );
    renderer.update_terrain_cells(&context.queue, &all(1));
    let painted = centre_mean(&frame_of(&context, &mut renderer, &scene));
    assert!(
        painted[1] > painted[0] + 20.0 && painted[1] > painted[2] + 20.0,
        "the new layer draws green once a cell names it: {painted:?}"
    );
    renderer.update_terrain_cells(&context.queue, &all(0));
    let red = centre_mean(&frame_of(&context, &mut renderer, &scene));
    assert!(
        red[0] > red[1] + 20.0 && red[0] > red[2] + 20.0,
        "the layer before the gap is untouched: {red:?}"
    );
    // A `...D` ground joins the tail at the end: the layers before it keep their picture.
    let tail = [solid("tail", [200, 200, 30])];
    let grown = renderer
        .grow_ground_layers(
            &context.device,
            &context.queue,
            &sf_render::GroundGrowth {
                insert_at: 3,
                d_variant: true,
                base: &tail,
                detail: &tail,
            },
        )
        .unwrap();
    assert_eq!(grown, 4);
    let still = centre_mean(&frame_of(&context, &mut renderer, &scene));
    assert!(
        still[0] > still[1] + 20.0 && still[0] > still[2] + 20.0,
        "the layers before the tail are untouched by an appended ...D layer: {still:?}"
    );
    // A layer of another size, and one past the end of the array, are refused.
    let odd = [TextureData {
        width: 8,
        height: 8,
        pixels: TexturePixels::rgba(vec![255; 8 * 8 * 4]),
        ..solid("odd", [1, 1, 1])
    }];
    assert!(renderer
        .grow_ground_layers(
            &context.device,
            &context.queue,
            &sf_render::GroundGrowth {
                insert_at: 1,
                d_variant: false,
                base: &odd,
                detail: &odd
            }
        )
        .is_err());
    assert!(renderer
        .grow_ground_layers(
            &context.device,
            &context.queue,
            &sf_render::GroundGrowth {
                insert_at: 9,
                d_variant: false,
                base: &green,
                detail: &green
            }
        )
        .is_err());
}
