// SPDX-License-Identifier: GPL-3.0-or-later
//! A leafy crown's shadow on the ground moves evenly while the sun does, and does not flicker
//! (RENDER-01-100; the owner's "shadow seams are still slightly unsteady" of 2026-12-24). A
//! second and a half of a noon at the game's pace is drawn at 60 frames a second on a pinned
//! clock, and the ground under the crown is followed from frame to frame. Until shadow190 the
//! shadow stood still for two or three frames and then stepped, and the leaves that crossed the
//! map's texels made the ground swing back and forth (`OPENFORCE_SHADOW_HELD=1` draws that, and
//! this test fails on it). It skips without an adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::gpu::{standard_shadow_half, GpuContext, GpuRenderer};
use sf_render::math::{Mat4, Vec3};
use sf_render::scene::{
    Material, Mesh, Node, NodeKind, Scene, SubMeshRange, TextureData, TexturePixels, Vertex,
};
use sf_render::{
    grid_quad_indices, terrain_mesh_from_height_field, Camera, Lightmap, SceneLight, TerrainScale,
    TerrainSurface,
};

const SIDE: u16 = 64;
const SIZE: u32 = 512;
const FRAMES: usize = 90;
/// A day is 1440 seconds at the game's pace.
const DAY_SECONDS: f32 = 1440.0;
/// The standard camera's widest play zoom.
const FOCUS: f32 = 45.0;

/// A crown of small leaves in a ball round `centre`: level quads, each turned its own way.
fn crown(centre: Vec3) -> Mesh {
    // A fixed linear congruential series: the same crown in every run.
    let mut state = 0x2545_F491_u32;
    let mut next = || {
        state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        (state >> 8) as f32 / (1u32 << 24) as f32
    };
    let (mut vertices, mut indices) = (Vec::new(), Vec::new());
    for _ in 0..900 {
        let (x, y, z) = (next() - 0.5, next() - 0.5, next() - 0.5);
        if x * x + y * y + z * z > 0.25 {
            continue;
        }
        let (sin, cos) = (next() * std::f32::consts::TAU).sin_cos();
        let half = 0.06 + 0.08 * next();
        let first = vertices.len() as u32;
        for (u, v) in [(-half, -half), (half, -half), (half, half), (-half, half)] {
            vertices.push(Vertex {
                position: [
                    centre.x + x * 6.0 + u * cos - v * sin,
                    centre.y + y * 4.0,
                    centre.z + z * 6.0 + u * sin + v * cos,
                ],
                normal: [0.0, 1.0, 0.0],
                uv: [0.0, 0.0],
            });
        }
        // Both windings: the leaves are seen from the sun whatever the culling.
        indices.extend([0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2].map(|i| first + i));
    }
    let index_count = indices.len();
    Mesh {
        name: "crown".into(),
        vertices,
        indices,
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count,
            material: 1,
        }],
        skin: None,
    }
}

/// Level ground and the crown four metres over it, seen straight down; the near plane leaves the crown out.
fn scene(day: f32) -> Scene {
    let side = usize::from(SIDE);
    let heights = vec![200_u16; side * side];
    let mut ground = terrain_mesh_from_height_field(SIDE, &heights, TerrainScale::ENGINE).unwrap();
    for (i, v) in ground.vertices.iter_mut().enumerate() {
        v.uv = [(i % side) as f32, (i / side) as f32];
    }
    ground.indices = grid_quad_indices(SIDE, SIDE, |_, _| true);
    if let Some(sub) = ground.submeshes.first_mut() {
        sub.index_count = ground.indices.len();
        sub.material = 0;
    }
    let middle = Vec3::from_array(ground.vertices[side * side / 2 + side / 2].position);
    let (mut light, params) = SceneLight::at_day_fraction(day);
    light.shadows = true;
    let sun = Vec3::from_array(light.sun_dir);

    let mut scene = Scene::empty();
    for name in ["terrain", "leaf"] {
        scene
            .materials
            .push(Material::flat(Some(name.to_string()), [1.0; 4]));
    }
    scene.meshes.push(ground.into());
    // Along the sun's line, so its shadow falls in the picture's middle.
    scene
        .meshes
        .push(crown(middle + sun.scale(4.0 / sun.y)).into());
    for (mesh, kind) in [NodeKind::Terrain, NodeKind::Object]
        .into_iter()
        .enumerate()
    {
        scene.nodes.push(Node {
            mesh,
            transform: Mat4::IDENTITY,
            kind,
            label: format!("{kind:?}"),
            skinned: false,
        });
    }
    let grey = || TextureData {
        name: "grey".to_string(),
        width: 16,
        height: 16,
        pixels: TexturePixels::rgba([190, 190, 190, 255].repeat(16 * 16)),
        verdicts: None,
    };
    scene.terrain_surface = Some(TerrainSurface {
        side,
        layers: vec![grey()].into(),
        detail_layers: vec![grey()].into(),
        normal_layers: Vec::new().into(),
        detail_is_base: vec![true],
        mirrored: Vec::new(),
        d_variant_from: 1,
        cell_layers: vec![[0; 4]; side * side],
        cell_weights: vec![[255, 0, 0, 0]; side * side],
        repeat_cells: 4.0,
        base_repeats: 4.0,
        mesh: 0,
        lightmap: Some(Lightmap::compute(&heights, side, &params)),
        heights: Vec::new(),
        contact: Vec::new(),
        overlay: Default::default(),
    });
    scene.light = Some(light);
    let mut camera = Camera::look_at(
        middle + Vec3::new(0.0, FOCUS, -0.01),
        middle,
        Vec3::new(0.0, 0.0, -1.0),
    )
    .with_clip(FOCUS - 5.0, 500.0);
    // Eleven metres of ground: the crown's shadow and a rim of light.
    camera.fov_y_degrees = 14.0;
    scene.camera = sf_render::CameraSpec::named("over the crown", camera);
    scene
}

#[test]
fn a_crowns_shadow_glides_and_does_not_flicker() {
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    let day = |frame: usize| 0.5 + frame as f32 / 60.0 / DAY_SECONDS;
    let scene = scene(day(0));
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
    renderer.set_clock(Some(0.0));
    renderer.set_weather_clock(0);
    renderer.set_shadow_focus(Some(FOCUS));
    renderer.set_original_shadow_half(Some(standard_shadow_half(FOCUS)));
    let mut draw = |frame: usize| -> Vec<f32> {
        renderer.set_day_fraction(day(frame));
        let picture = renderer
            .render_offscreen(&context.device, &context.queue, &scene, SIZE, SIZE, format)
            .unwrap();
        if let (Some(dir), 0) = (std::env::var_os("SHADOW_STEADY_DUMP"), frame) {
            let at = std::path::Path::new(&dir).join("shadow_steady.png");
            sf_render::write_png(&at, &picture).expect("write the picture");
        }
        picture
            .rgba8
            .as_chunks::<4>()
            .0
            .iter()
            .map(|p| (f32::from(p[0]) + f32::from(p[1]) + f32::from(p[2])) / 3.0)
            .collect()
    };
    let _ = draw(0);
    let first = draw(0);
    let (low, high) = first
        .iter()
        .fold((f32::MAX, 0.0_f32), |(l, h), &v| (l.min(v), h.max(v)));
    assert!(high - low > 25.0, "no shadow in the picture: {low}..{high}");

    // Per frame the summed change; per pixel the swings back by a visible 3 levels.
    let mut last = first.clone();
    let mut turn = first.clone();
    let mut way = vec![0_i8; first.len()];
    let mut swings = 0_u32;
    let mut change = Vec::new();
    for frame in 1..=FRAMES {
        let now = draw(frame);
        change.push(
            now.iter()
                .zip(&last)
                .map(|(a, b)| f64::from((a - b).abs()))
                .sum::<f64>(),
        );
        for ((v, turn), way) in now.iter().zip(&mut turn).zip(&mut way) {
            let back = v - *turn;
            let toward = if back > 0.0 { 1 } else { -1 };
            if *way == toward {
                *turn = *v;
            } else if back.abs() >= 3.0 {
                swings += u32::from(*way != 0);
                (*way, *turn) = (toward, *v);
            }
        }
        last = now;
    }
    let mean = change.iter().sum::<f64>() / change.len() as f64;
    let still = change.iter().filter(|c| **c < mean * 0.2).count();
    let share = f64::from(swings) / first.len() as f64;
    println!(
        "mean change {mean:.0}, {still} of {FRAMES} frames still, swings per pixel {share:.4}"
    );
    assert!(mean > 100.0, "the shadow does not move: {mean}");
    assert!(
        still <= FRAMES / 20,
        "the shadow stands still and steps: {still} of {FRAMES} frames"
    );
    // Measured: 0.056, and 1.02 with the held steps and single taps.
    assert!(share < 0.2, "the ground under the crown flickers: {share}");
}
