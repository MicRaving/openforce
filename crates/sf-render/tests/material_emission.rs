// SPDX-License-Identifier: GPL-3.0-or-later
//! A material's flat emission and its per-frame update (ours, the SF2 request of 2026-12-09).
//! `Material::emission` is added after the texture modulation (`lit = lit + emission`) and is
//! zero for every SF1 material; `GpuRenderer::apply_material_updates` changes it per frame by
//! writing only that material's bytes. Offscreen pixel tests; they skip without an adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::gpu::{Frame, GpuContext, GpuRenderer, MaterialUpdate};
use sf_render::math::{Mat4, Vec3};
use sf_render::scene::{
    Material, Mesh, Node, NodeKind, Scene, SubMeshRange, TextureData, TexturePixels, Vertex,
};
use sf_render::SceneLight;

const WIDTH: u32 = 256;
const HEIGHT: u32 = 192;

/// A flat quad in the x/z plane, `x0..x1` wide, drawn with `material`.
fn quad(x0: f32, x1: f32, material: usize) -> Mesh {
    let corners = [(x0, -8.0), (x1, -8.0), (x1, 8.0), (x0, 8.0)];
    Mesh {
        name: format!("floor{material}"),
        vertices: corners
            .iter()
            .map(|&(x, z)| Vertex {
                position: [x, 0.0, z],
                normal: [0.0, 1.0, 0.0],
                uv: [0.5, 0.5],
            })
            .collect(),
        indices: vec![0, 1, 2, 0, 2, 3],
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count: 6,
            material,
        }],
        skin: None,
    }
}

fn white() -> TextureData {
    let px: Vec<u8> = (0..4).flat_map(|_| [255u8, 255, 255, 255]).collect();
    TextureData {
        name: "white".to_string(),
        width: 2,
        height: 2,
        pixels: TexturePixels::rgba(px),
        verdicts: None,
    }
}

fn plain() -> Material {
    let mut m = Material::flat(Some("plain".to_string()), [0.3; 4]);
    m.texture = Some(0);
    m
}

/// Two quads, left (material 0) and right (material 1), the right one given `right_emission`.
fn scene(right_emission: [f32; 3]) -> Scene {
    let mut scene = Scene::empty();
    scene.camera = sf_render::CameraSpec::named(
        "material emission",
        sf_render::Camera::look_at(Vec3::new(0.0, 14.0, -1.0), Vec3::ZERO, Vec3::Y)
            .with_clip(0.2, 500.0),
    );
    scene.textures.push(white());
    scene.materials.push(plain());
    let mut right = plain();
    right.emission = right_emission;
    scene.materials.push(right);
    scene.meshes.push(quad(-8.0, -0.5, 0).into());
    scene.meshes.push(quad(0.5, 8.0, 1).into());
    for (mesh, label) in [(0, "left"), (1, "right")] {
        scene.nodes.push(Node {
            mesh,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Object,
            label: label.to_string(),
            skinned: false,
        });
    }
    let mut light = SceneLight::neutral();
    light.sun_dir = Vec3::new(0.3, 1.0, 0.0).normalize_or(Vec3::Y).to_array();
    light.ambient = [0.2; 3];
    light.directed = [0.5; 3];
    light.shadows = false;
    light.fog_curve = None;
    scene.light = Some(light);
    scene
}

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8UnormSrgb;

fn draw(context: &GpuContext, renderer: &mut GpuRenderer, scene: &Scene) -> Frame {
    renderer
        .render_offscreen(
            &context.device,
            &context.queue,
            scene,
            WIDTH,
            HEIGHT,
            FORMAT,
        )
        .unwrap()
}

/// The mean of the red channel over a box of the frame.
fn mean_red(frame: &Frame, x0: u32, x1: u32) -> f64 {
    let (y0, y1) = (frame.height * 2 / 5, frame.height * 3 / 5);
    let mut sum = 0u64;
    let mut n = 0u64;
    for y in y0..y1 {
        for x in x0..x1 {
            sum += u64::from(frame.rgba8[((y * frame.width + x) * 4) as usize]);
            n += 1;
        }
    }
    sum as f64 / n as f64
}

fn left(frame: &Frame) -> f64 {
    mean_red(frame, frame.width / 8, frame.width * 3 / 8)
}

fn right(frame: &Frame) -> f64 {
    mean_red(frame, frame.width * 5 / 8, frame.width * 7 / 8)
}

#[test]
fn emission_is_added_and_a_zero_one_changes_no_byte() {
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    let scene_off = scene([0.0; 3]);
    let mut renderer = GpuRenderer::new(&context, &scene_off, FORMAT).unwrap();
    renderer.set_clock(Some(0.0));
    let off = draw(&context, &mut renderer, &scene_off);
    // The two plain quads are lit the same.
    assert!((left(&off) - right(&off)).abs() < 1.5);

    let scene_on = scene([0.5, 0.0, 0.0]);
    let mut lit = GpuRenderer::new(&context, &scene_on, FORMAT).unwrap();
    lit.set_clock(Some(0.0));
    let on = draw(&context, &mut lit, &scene_on);
    assert!(right(&on) > right(&off) + 40.0, "emission must brighten");
    assert!((left(&on) - left(&off)).abs() < 1.5, "left unchanged");
}

#[test]
fn a_material_update_changes_only_that_materials_colour() {
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    let scene = scene([0.0; 3]);
    let mut renderer = GpuRenderer::new(&context, &scene, FORMAT).unwrap();
    renderer.set_clock(Some(0.0));
    let before = draw(&context, &mut renderer, &scene);

    renderer.apply_material_updates(
        &context.queue,
        &[
            MaterialUpdate {
                index: 1,
                emission: [0.5, 0.0, 0.0],
                hot: false,
            },
            // Out of range: ignored, no panic.
            MaterialUpdate {
                index: 99,
                emission: [1.0; 3],
                hot: false,
            },
        ],
    );
    let after = draw(&context, &mut renderer, &scene);
    assert!(right(&after) > right(&before) + 40.0, "material 1 glows");
    assert!(
        (left(&after) - left(&before)).abs() < 1.5,
        "material 0 is untouched"
    );

    renderer.apply_material_updates(
        &context.queue,
        &[MaterialUpdate {
            index: 1,
            emission: [0.0; 3],
            hot: false,
        }],
    );
    let back = draw(&context, &mut renderer, &scene);
    assert!((right(&back) - right(&before)).abs() < 1.5, "reset");
}
