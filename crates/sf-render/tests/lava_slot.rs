// SPDX-License-Identifier: GPL-3.0-or-later
//! RENDER-01-78 / SF2-RENDER-WATER (render30): the lava look takes a texture slot of its own, and
//! SF1's lava is byte-identical.
//!
//! SF1's lava is `Lake.Lava`'s layer picture (`landscape_lake_lava1`) drawn opaque, depth-writing
//! and self-lit, tiled at the layer's own scale (`LAYER_TILE` x `LAVA_LAYER.scale` per
//! `CELL_SIZE`, 8.64 cells a turn). SF2 ships `lava_01`/`lava_02.tga` instead and has no such
//! layer, so `water::lava_material_with(texture, repeat_cells)` is the same material over a
//! caller's own picture and tiling; `lava_material` now delegates to it.
//!
//! The proof is a pixel one: the same lava mesh drawn with SF1's material and with the API called
//! at SF1's own tiling must give the same frame, byte for byte. A non-zero texture (a checker)
//! makes the tiling visible, so a wrong repeat would move pixels.
//!
//! It skips loudly on a machine with no adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::gpu::{Frame, GpuContext, GpuRenderer};
use sf_render::math::{Mat4, Vec3};
use sf_render::scene::{
    Material, Mesh, Node, NodeKind, Scene, SubMeshRange, TextureData, TexturePixels, Vertex,
};
use sf_render::std_camera::{CELL_SIZE, HEIGHT_UNIT};
use sf_render::Camera;

const WIDTH: u32 = 256;
const HEIGHT: u32 = 192;

/// A checker, so the material's uv scale shows in the picture.
fn checker() -> TextureData {
    let mut px = Vec::new();
    for y in 0..8u32 {
        for x in 0..8u32 {
            let l = if (x + y) % 2 == 0 { 240 } else { 20 };
            px.extend_from_slice(&[l, l / 2, l / 4, 255]);
        }
    }
    TextureData {
        name: "lava".to_string(),
        width: 8,
        height: 8,
        pixels: TexturePixels::rgba(px),
        verdicts: None,
    }
}

/// A lava lake's surface: a grid of quads at `level` over cells `(4..28)²`.
fn lava_surface(level: f32) -> Mesh {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for cz in 4..28 {
        for cx in 4..28 {
            let base = vertices.len() as u32;
            for (j, i) in [(0u32, 0u32), (1, 0), (0, 1), (1, 1)] {
                vertices.push(Vertex {
                    position: [
                        (cx as f32 + i as f32) * CELL_SIZE,
                        level,
                        (cz as f32 + j as f32) * CELL_SIZE,
                    ],
                    normal: [0.0, 1.0, 0.0],
                    uv: [
                        (cx as f32 + i as f32) / CELL_SIZE,
                        (cz as f32 + j as f32) / CELL_SIZE,
                    ],
                });
            }
            indices.extend_from_slice(&[base, base + 2, base + 1, base + 1, base + 2, base + 3]);
        }
    }
    Mesh {
        name: "lava".to_string(),
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count: indices.len(),
            material: 0,
        }],
        vertices,
        indices,
        skin: None,
    }
}

/// A scene whose one node draws the lava lake with `material`.
fn scene(material: Material) -> Scene {
    let mut scene = Scene::empty();
    let centre = 16.0 * CELL_SIZE;
    scene.camera = sf_render::CameraSpec::named(
        "lava",
        Camera::look_at(
            Vec3::new(centre, 60.0, centre - 14.0),
            Vec3::new(centre, 15.0, centre + 2.0),
            Vec3::Y,
        )
        .with_clip(0.5, 3000.0),
    );
    scene.textures.push(checker());
    scene.materials.push(material);
    scene.meshes.push(lava_surface(150.0 * HEIGHT_UNIT).into());
    scene.nodes.push(Node {
        mesh: 0,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Terrain,
        label: "lava".to_string(),
        skinned: false,
    });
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

#[test]
fn the_api_lava_at_sf1s_tiling_is_sf1s_lava() {
    let Some(context) = GpuContext::create().unwrap() else {
        eprintln!("skipped: no wgpu adapter on this machine");
        return;
    };
    // SF1's own material (the shipped layer picture's tiling) against the API called at that same
    // tiling: the same frame, pixel for pixel.
    let turn = sf_render::water::LAYER_TILE * sf_render::water::LAVA_LAYER.scale / CELL_SIZE;
    let sf1 = frame(&context, &scene(sf_render::water::lava_material(Some(0))));
    let api = frame(
        &context,
        &scene(sf_render::water::lava_material_with(Some(0), turn)),
    );
    assert_eq!(
        sf1.rgba8, api.rgba8,
        "the lava look moved: SF1's material and the API at SF1's tiling differ"
    );
    // The picture is the lava's own: opaque, lit by its texture, never the clear colour alone.
    let lit = sf1
        .rgba8
        .as_chunks::<4>()
        .0
        .iter()
        .filter(|p| p[3] == 255)
        .count();
    assert!(
        lit > 5_000,
        "the lava surface covers almost nothing: {lit} px"
    );

    // A caller's own tiling does move the picture, so the comparison above is not a tautology.
    let own = frame(
        &context,
        &scene(sf_render::water::lava_material_with(Some(0), 2.0)),
    );
    assert_ne!(
        sf1.rgba8, own.rgba8,
        "a different repeat drew the same picture"
    );

    let out = std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/sf-render");
    let _ = std::fs::create_dir_all(&out);
    sf_render::write_png(&out.join("lava-sf1.png"), &sf1).unwrap();
    sf_render::write_png(&out.join("lava-api-own-tiling.png"), &own).unwrap();
}
