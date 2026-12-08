// SPDX-License-Identifier: GPL-3.0-or-later
//! RENDER-01-77 / SF2-RENDER-WATER (render30): a sea submesh that carries its own surface is
//! drawn at that surface's height, not on SF1's camera-following sea grid.
//!
//! SF1's ocean is one grid whose vertex stage stands at `Ocean:SetLevel(3)` (`0x00893A70`); the
//! sea submesh's own vertices are never drawn, only its colour is used. SpellForce 2's 22 `Ocean`
//! records sit at 6.5..100 world units, so their bodies need their own heights. `Material::
//! water_level` is the switch: `None` keeps the grid (SF1, unchanged), `Some` draws the submesh's
//! vertices at their height through the sea-body stage.
//!
//! The proof is by difference on the real render path: the same submesh drawn with the flag off
//! is the grid alone, so two scenes whose quads stand at different heights must give the *same*
//! frame; with the flag on, the same two scenes must differ (the quad is drawn where it stands).
//!
//! It skips loudly on a machine with no adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::gpu::{water_draw_stats, Frame, GpuContext, GpuRenderer};
use sf_render::math::{Mat4, Vec3};
use sf_render::scene::{
    Blend, Material, Mesh, Node, NodeKind, Scene, Shading, SubMeshRange, Vertex, WaterBody,
};
use sf_render::std_camera::CELL_SIZE;
use sf_render::Camera;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;
/// The two sea heights the test tells apart, world units: both far above SF1's sea plane.
const HIGH: f32 = 60.0;
const LOW: f32 = 20.0;

/// A sea body over cells `(8..24)²` at height `y`, one quad per cell.
fn sea_quad(y: f32) -> Mesh {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for cz in 8..24 {
        for cx in 8..24 {
            let base = vertices.len() as u32;
            for (j, i) in [(0u32, 0u32), (1, 0), (0, 1), (1, 1)] {
                vertices.push(Vertex {
                    position: [
                        (cx as f32 + i as f32) * CELL_SIZE,
                        y,
                        (cz as f32 + j as f32) * CELL_SIZE,
                    ],
                    normal: [0.0, 1.0, 0.0],
                    uv: [cx as f32, cz as f32],
                });
            }
            indices.extend_from_slice(&[base, base + 2, base + 1, base + 1, base + 2, base + 3]);
        }
    }
    Mesh {
        name: "sea body".to_string(),
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count: indices.len(),
            material: 1,
        }],
        vertices,
        indices,
        skin: None,
    }
}

/// A ground under the body (a flat bed at 0) and the body's own sea material. `level` is what the
/// scene tells the renderer about the body's surface: `None` is SF1's grid.
fn scene(y: f32, level: Option<f32>) -> Scene {
    let mut scene = Scene::empty();
    let centre = 16.0 * CELL_SIZE;
    scene.camera = sf_render::CameraSpec::named(
        "sea body",
        Camera::look_at(
            Vec3::new(centre, HIGH + 60.0, centre - 22.0),
            Vec3::new(centre, (HIGH + LOW) * 0.5, centre + 2.0),
            Vec3::Y,
        )
        .with_clip(0.5, 3000.0),
    );
    // The field's ground: raw 0 (the void's drawn floor), so the fluid field has a side and the
    // sea grid is built. No layers, so the renderer builds no terrain from it.
    scene.terrain_surface = Some(sf_render::TerrainSurface {
        side: 64,
        layers: Vec::new().into(),
        detail_layers: Vec::new().into(),
        normal_layers: Vec::new().into(),
        detail_is_base: Vec::new(),
        mirrored: Vec::new(),
        d_variant_from: 0,
        cell_layers: Vec::new(),
        cell_weights: Vec::new(),
        repeat_cells: 1.0,
        base_repeats: 1.0,
        mesh: 0,
        lightmap: None,
        heights: vec![0; 64 * 64],
        contact: Vec::new(),
        overlay: Default::default(),
    });
    // A bed so the frame shows a ground under the body, never a bare sky.
    let mut bed = sea_quad(0.0);
    bed.name = "bed".to_string();
    bed.submeshes[0].material = 0;
    scene.materials.push(Material::flat(
        Some("bed".to_string()),
        [0.30, 0.24, 0.14, 1.0],
    ));
    let mut water = Material::flat(Some("sea".to_string()), [0.16, 0.34, 0.55, 0.9]);
    water.blend = Blend::Alpha;
    water.depth_write = false;
    water.shading = Shading::Water(WaterBody::Sea);
    water.water_level = level;
    scene.materials.push(water);
    scene.meshes.push(bed.into());
    scene.meshes.push(sea_quad(y).into());
    for (mesh, label) in [(0usize, "bed"), (1, "sea")] {
        scene.nodes.push(Node {
            mesh,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Terrain,
            label: label.to_string(),
            skinned: false,
        });
    }
    scene.light = Some(sf_render::SceneLight::neutral());
    scene
}

fn frame(context: &GpuContext, scene: &Scene) -> Frame {
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(context, scene, format).unwrap();
    renderer.set_clock(Some(0.0));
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

/// The number of pixels whose colour differs by more than `t` in some channel.
fn differing(a: &Frame, b: &Frame, t: i32) -> usize {
    let mut n = 0;
    for (p, q) in a
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .zip(b.rgba8.as_chunks::<4>().0)
    {
        if (0..3).any(|k| (i32::from(p[k]) - i32::from(q[k])).abs() > t) {
            n += 1;
        }
    }
    n
}

#[test]
fn a_sea_body_carrying_its_own_surface_is_drawn_at_its_height() {
    let Some(context) = GpuContext::create().unwrap() else {
        eprintln!("skipped: no wgpu adapter on this machine");
        return;
    };
    // SF1's path: the body's own heights are not drawn, so its two heights are the same picture
    // (the camera-following grid, identical in both scenes).
    let grid_high = frame(&context, &scene(HIGH, None));
    let (lakes, sea, second) = water_draw_stats();
    assert_eq!(
        (lakes, sea, second),
        (0, 1, 0),
        "without `water_level` the body is SF1's sea grid alone"
    );
    let grid_low = frame(&context, &scene(LOW, None));
    assert_eq!(
        differing(&grid_high, &grid_low, 8),
        0,
        "without `water_level` the body's own height must not be drawn (SF1's grid only)"
    );

    // The same two bodies with their own surfaces: each stands where its vertices are.
    let body_high = frame(&context, &scene(HIGH, Some(HIGH)));
    let (lakes, sea, second) = water_draw_stats();
    assert_eq!(
        (lakes, sea, second),
        (0, 1, 0),
        "a sea body's own surface counts as the sea and never falls into the lake path"
    );
    let body_low = frame(&context, &scene(LOW, Some(LOW)));
    let moved = differing(&body_high, &body_low, 8);
    assert!(
        moved > 2_000,
        "the body was not drawn at its own height: only {moved} px moved between {} and {}",
        HIGH,
        LOW
    );
    // A reviewer's still of each path (the report's captures).
    let out = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/sf-render");
    let _ = std::fs::create_dir_all(&out);
    for (name, frame) in [
        ("sea-grid-not-drawn", &grid_high),
        ("sea-body-at-60", &body_high),
        ("sea-body-at-20", &body_low),
    ] {
        sf_render::write_png(&out.join(format!("{name}.png")), frame).unwrap();
    }
}
