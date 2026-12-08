// SPDX-License-Identifier: GPL-3.0-or-later
//! FOG-01-WATER: the fog of war darkens a lake's surface like the ground it covers.
//!
//! The original binds the fog's level texture on the water draws exactly as on the terrain
//! (`0x007B8920` terrain, `0x007B8C60` and `0x007B8E20` the lake's two passes, `0x007B66A0` the
//! minimap), and the level comes from the cell (`0x00898EC8`, blended from the two planes). No
//! term of that path reads the surface's height over its bed, so a water pixel takes the level of
//! the cell it lies on, like the ground.
//!
//! Our veil's height-aware edge (ours, not the engine's) lifts the level where a pixel stands
//! above its cell's ground, so a lake's surface 5 units over its bed read as something standing
//! there and kept part of its picture under a dark veil. This test renders the same synthetic
//! lake twice - without and with the cell's water surface published - and requires the veil to
//! reach the ground's darkness with it.
//!
//! It skips loudly on a machine with no adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::fogveil::{Look, VeilMap, VeilState};
use sf_render::gpu::{Frame, GpuContext, GpuRenderer};
use sf_render::math::Vec3;
use sf_render::scene::{
    Blend, Material, Mesh, Node, NodeKind, Scene, Shading, SubMeshRange, Vertex, WaterBody,
};
use sf_render::std_camera::CELL_SIZE;
use sf_render::{Camera, CameraSpec};

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;
const SIDE: usize = 64;
/// The bed's drawn height, world units.
const BED: f32 = 26.0;
/// The lake's surface, five units over its bed: the shipped maps' shallow band.
const LEVEL: f32 = 31.0;

fn quad_band(y: f32, from: usize, to: usize, material: usize) -> Mesh {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for cz in from..to {
        for cx in from..to {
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
        name: "band".to_string(),
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count: indices.len(),
            material,
        }],
        vertices,
        indices,
        skin: None,
    }
}

/// A bed with a lake over it (cells 20..44, at [`LEVEL`]); `water` draws the lake, `false` hides
/// it and shows the bed alone. Both variants have the same two nodes, so one renderer per scene
/// sees the scene it was built for.
fn scene(water: bool) -> Scene {
    let mut scene = Scene::empty();
    let centre = 32.0 * CELL_SIZE;
    scene.camera = CameraSpec::named(
        "lake under the veil",
        Camera::look_at(
            Vec3::new(centre + 30.0, BED + 130.0, centre - 2.0),
            Vec3::new(centre + 30.0, BED, centre),
            Vec3::Y,
        )
        .with_clip(0.5, 3000.0),
    );
    scene.terrain_surface = Some(sf_render::TerrainSurface {
        side: SIDE,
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
        heights: vec![(BED * 100.0) as u16; SIDE * SIDE],
        contact: Vec::new(),
        overlay: Default::default(),
    });
    // The bed's ground around and under the lake (cells 4..60).
    scene.meshes.push(quad_band(BED, 4, 60, 0).into());
    scene.materials.push(Material::flat(
        Some("bed".to_string()),
        [0.35, 0.28, 0.16, 1.0],
    ));
    scene.nodes.push(Node {
        mesh: 0,
        transform: sf_render::Mat4::IDENTITY,
        kind: NodeKind::Object,
        label: "bed".to_string(),
        skinned: false,
    });
    // The lake over cells 20..44, at LEVEL, hidden when `water` is false.
    scene.meshes.push(quad_band(LEVEL, 20, 44, 1).into());
    let mut lake = Material::flat(Some("lake".to_string()), [0.2, 0.3, 1.0, 0.8]);
    lake.blend = Blend::Alpha;
    lake.depth_write = false;
    lake.shading = Shading::Water(WaterBody::Lake);
    scene.materials.push(lake);
    scene.nodes.push(Node {
        mesh: 1,
        transform: if water {
            sf_render::Mat4::IDENTITY
        } else {
            sf_render::hidden_transform()
        },
        kind: NodeKind::Terrain,
        label: "water".to_string(),
        skinned: false,
    });
    scene.light = Some(sf_render::SceneLight::neutral());
    scene
}

fn veil(with_water: bool) -> VeilState {
    let heights = vec![BED; SIDE * SIDE];
    // The lake's surface per cell, the way the app publishes it: the water bodies' own levels,
    // the ground's height wherever no water lies.
    let mut surface = heights.clone();
    for y in 20..44 {
        for x in 20..44 {
            surface[y * SIDE + x] = LEVEL;
        }
    }
    let map = if with_water {
        VeilMap::with_surface(SIDE as u16, heights, surface, CELL_SIZE)
    } else {
        VeilMap::new(SIDE as u16, heights, CELL_SIZE)
    };
    VeilState {
        map: map.map(std::sync::Arc::new),
        light: Some(std::sync::Arc::new(vec![0u8; SIDE * SIDE])),
        look: Look::Modern,
        shown: true,
    }
}

fn pixel(frame: &Frame, x: i32, y: i32) -> [u8; 4] {
    let i = ((y as u32 * frame.width + x as u32) * 4) as usize;
    [
        frame.rgba8[i],
        frame.rgba8[i + 1],
        frame.rgba8[i + 2],
        frame.rgba8[i + 3],
    ]
}

fn luma(c: [u8; 4]) -> f32 {
    (0.2126 * f32::from(c[0]) + 0.7152 * f32::from(c[1]) + 0.0722 * f32::from(c[2])) / 255.0
}

fn project(scene: &Scene, point: Vec3) -> (i32, i32) {
    let camera = scene.camera.to_camera();
    let aspect = WIDTH as f32 / HEIGHT as f32;
    let [x, y, _, w] = camera.view_projection(aspect).transform_point4(point);
    let ndc = (x / w, y / w);
    (
        ((ndc.0 * 0.5 + 0.5) * WIDTH as f32) as i32,
        ((0.5 - ndc.1 * 0.5) * HEIGHT as f32) as i32,
    )
}

/// The mean luminance of a disc of radius `r` around `at`.
fn mean_luma(frame: &Frame, at: (i32, i32), r: i32) -> f32 {
    let mut sum = 0.0f32;
    let mut n = 0.0f32;
    for y in (at.1 - r)..=(at.1 + r) {
        for x in (at.0 - r)..=(at.0 + r) {
            if x < 0 || y < 0 || x >= frame.width as i32 || y >= frame.height as i32 {
                continue;
            }
            sum += luma(pixel(frame, x, y));
            n += 1.0;
        }
    }
    sum / n.max(1.0)
}

#[test]
fn a_lake_under_a_dark_veil_is_darkened_like_the_ground() {
    let Some(context) = GpuContext::create().unwrap() else {
        eprintln!("skipped: no wgpu adapter on this machine");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    // The same bed and the same camera, once with the lake and once with it hidden: the cell's
    // ground is BED either way, so the lake-off scene is the ground the rule speaks of. Each
    // scene gets its own renderer (a renderer is built for one scene's node list).
    let wet = scene(true);
    let dry = scene(false);
    let mut wet_renderer = GpuRenderer::new(&context, &wet, format).unwrap();
    let mut dry_renderer = GpuRenderer::new(&context, &dry, format).unwrap();
    wet_renderer.set_clock(Some(0.0));
    dry_renderer.set_clock(Some(0.0));
    let render = |renderer: &mut GpuRenderer, scene: &Scene, veil: &VeilState| {
        renderer.set_fog_veil(veil);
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
    };
    let centre = 32.0 * CELL_SIZE;
    let at = project(&wet, Vec3::new(centre, BED, centre));
    assert!(
        at.0 > 8 && at.0 < WIDTH as i32 - 8 && at.1 > 8 && at.1 < HEIGHT as i32 - 8,
        "the cell is not in frame: {at:?} of {WIDTH}x{HEIGHT}"
    );
    let ground_off = mean_luma(
        &render(&mut dry_renderer, &dry, &VeilState::default()),
        at,
        5,
    );
    let ground_on = mean_luma(&render(&mut dry_renderer, &dry, &veil(false)), at, 5);
    assert!(ground_off > 0.02, "the reference shows nothing at the cell");
    assert!(
        ground_on < 0.5 * ground_off,
        "the dry cell is not darkened by the veil: {ground_on:.3} of {ground_off:.3}"
    );

    let lake_off = mean_luma(
        &render(&mut wet_renderer, &wet, &VeilState::default()),
        at,
        5,
    );
    let lake_old = mean_luma(&render(&mut wet_renderer, &wet, &veil(false)), at, 5);
    assert!(
        sf_render::fogveil::stats().drawn,
        "the veiled frame must run the veil's pass"
    );
    let lake_new = mean_luma(&render(&mut wet_renderer, &wet, &veil(true)), at, 5);
    eprintln!(
        "cell ground: {ground_off:.3} -> {ground_on:.3} (x{:.2}); lake: {lake_off:.3} -> \
         {lake_old:.3} (x{:.2}) -> {lake_new:.3} (x{:.2})",
        ground_on / ground_off,
        lake_old / lake_off,
        lake_new / lake_off
    );
    let out = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/sf-render");
    let _ = std::fs::create_dir_all(&out);
    for (name, frame) in [
        (
            "lake-veil-ground",
            &render(&mut dry_renderer, &dry, &veil(true)),
        ),
        (
            "lake-veil-without-water",
            &render(&mut wet_renderer, &wet, &veil(false)),
        ),
        (
            "lake-veil-with-water",
            &render(&mut wet_renderer, &wet, &veil(true)),
        ),
    ] {
        let path = out.join(format!("{name}.png"));
        sf_render::write_png(&path, frame).unwrap();
    }

    // The measured rule: the height-aware edge read the 5-unit depth as something standing on
    // the bed, and the lake kept x0.60 of its picture (SF2's finding). It now takes the cell's
    // level, and a sky-facing water pixel is a *shadowed* surface, so the veil darkens it at
    // least as much as the same cell's ground, not less.
    assert!(
        lake_new < 0.9 * lake_old,
        "the lake did not darken against the un-fixed frame: {lake_old:.3} -> {lake_new:.3}"
    );
    assert!(
        lake_new < ground_off * 0.5,
        "the lake is not under the mist like the ground: lake {lake_new:.3}, \
         ground {ground_on:.3} of {ground_off:.3}"
    );
    // The lake is the picture the veil acts on, so its own share of the unfogged picture must not
    // sit far above the ground's.
    assert!(
        lake_new / lake_off < ground_on / ground_off + 0.25,
        "the lake keeps far more than the ground: x{:.2} against x{:.2}",
        lake_new / lake_off,
        ground_on / ground_off
    );
}
