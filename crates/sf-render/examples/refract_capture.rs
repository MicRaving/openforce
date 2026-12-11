// SPDX-License-Identifier: GPL-3.0-or-later
//! The refractive material's test scene (RENDER-01-R32-refract32-1..4) in a window: five balls
//! and a flat pane over a checker floor, no game data. SF1 has no such material, so no game
//! scenario can show it.
//!
//! `cargo run -p sf-render --example refract_capture -- <out.png> [frames]`
//!
//! The window presents `frames` frames (default 120; the maps scroll with the wall clock), then
//! the last picture is written to `<out.png>`. From left to right: clear (ior 1.2), strong
//! (ior 1.5), frosted (blur rising to the right), red-tinted with a decal, half alpha; behind
//! them a flat pane.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::indexing_slicing,
    clippy::print_stdout
)]

use sf_render::math::{Mat4, Vec3};
use sf_render::refract::Refractive;
use sf_render::scene::{
    Material, Mesh, Node, NodeKind, Scene, Shading, SubMeshRange, TextureData, TexturePixels,
    Vertex,
};
use sf_render::window::{run_windowed, BoundedCapture, WindowOptions, WindowRunRequest};
use sf_render::SceneLight;

fn picture(name: &str, width: u32, texel: impl Fn(u32, u32) -> [u8; 4]) -> TextureData {
    let px: Vec<u8> = (0..width * width)
        .flat_map(|i| texel(i % width, i / width))
        .collect();
    TextureData {
        name: name.to_string(),
        width,
        height: width,
        pixels: TexturePixels::rgba(px),
        verdicts: None,
    }
}

fn mesh(name: &str, vertices: Vec<Vertex>, indices: Vec<u32>) -> Mesh {
    Mesh {
        name: name.to_string(),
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

/// A grid of `columns x rows` quads from a point function of `(u, v)`.
fn grid(
    name: &str,
    columns: u32,
    rows: u32,
    at: impl Fn(f32, f32) -> ([f32; 3], [f32; 3]),
) -> Mesh {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for j in 0..=rows {
        for i in 0..=columns {
            let uv = [i as f32 / columns as f32, j as f32 / rows as f32];
            let (position, normal) = at(uv[0], uv[1]);
            vertices.push(Vertex {
                position,
                normal,
                uv,
            });
        }
    }
    for j in 0..rows {
        for i in 0..columns {
            let a = j * (columns + 1) + i;
            let b = a + columns + 1;
            indices.extend([a, a + 1, b + 1, a, b + 1, b]);
        }
    }
    mesh(name, vertices, indices)
}

fn ball(radius: f32) -> Mesh {
    grid("ball", 48, 24, |u, v| {
        let (around, down) = (u * std::f32::consts::TAU, v * std::f32::consts::PI);
        let n = [
            down.sin() * around.cos(),
            down.cos(),
            down.sin() * around.sin(),
        ];
        (n.map(|c| c * radius), n)
    })
}

fn add(scene: &mut Scene, mesh: Mesh, material: Material, at: Vec3) {
    let index = scene.add_model(mesh, vec![material], Vec::new());
    scene.push_node(Node {
        mesh: index,
        transform: Mat4::from_translation(at),
        kind: NodeKind::Object,
        label: format!("node {index}"),
        skinned: false,
    });
}

fn scene() -> Scene {
    let mut scene = Scene::empty();
    scene.camera = sf_render::CameraSpec::named(
        "refraction",
        sf_render::Camera::look_at(
            Vec3::new(0.0, 8.0, -13.0),
            Vec3::new(0.0, 1.0, 0.0),
            Vec3::Y,
        )
        .with_clip(0.2, 500.0),
    );
    // `add_model` rebases a model's own texture indices, so the textures are pushed first and
    // their final indices set on the materials afterwards.
    scene.textures.push(picture("checker", 256, |x, y| {
        if (x / 16 + y / 16) % 2 == 0 {
            [225, 220, 205, 255]
        } else {
            [45, 60, 75, 255]
        }
    }));
    scene
        .textures
        .push(picture("red tint", 64, |_, _| [255, 110, 90, 20]));
    scene.textures.push(picture("frost", 64, |x, _| {
        [225, 240, 255, (x * 2).min(150) as u8]
    }));
    scene.textures.push(picture("decal", 64, |x, y| {
        let line = (x + y) % 16 < 2;
        [250, 240, 160, if line { 220 } else { 0 }]
    }));
    scene
        .textures
        .push(picture("pillar", 4, |_, _| [230, 150, 30, 255]));

    let floor = grid("floor", 1, 1, |u, v| {
        ([u * 30.0 - 15.0, 0.0, v * 30.0 - 12.0], [0.0, 1.0, 0.0])
    });
    add(
        &mut scene,
        floor,
        Material::flat(None, [1.0; 4]),
        Vec3::ZERO,
    );
    for x in [-6.0, -1.5, 3.0, 7.5] {
        let pillar = grid("pillar", 12, 1, |u, v| {
            let a = u * std::f32::consts::TAU;
            let n = [a.cos(), 0.0, a.sin()];
            ([n[0] * 0.4, v * 4.0, n[2] * 0.4], n)
        });
        add(
            &mut scene,
            pillar,
            Material::flat(None, [1.0; 4]),
            Vec3::new(x, 0.0, 4.5),
        );
    }
    let glass = |ior: f32, alpha: f32| {
        let mut m = Material::flat(Some("glass".to_string()), [1.0, 1.0, 1.0, alpha]);
        m.shading = Shading::Refractive(Refractive::new(None, ior, Some(1.0)));
        m
    };
    let balls = [(1.2, 1.0), (1.5, 1.0), (1.2, 1.0), (1.2, 1.0), (1.3, 0.5)];
    for (i, (ior, alpha)) in balls.into_iter().enumerate() {
        let at = Vec3::new(i as f32 * 2.6 - 5.2, 1.4, -1.0);
        add(&mut scene, ball(1.15), glass(ior, alpha), at);
    }
    // A flat pane standing behind the balls, its normal towards the camera's side.
    let pane = grid("pane", 1, 1, |u, v| {
        ([u * 5.0 - 2.5, v * 2.6, 0.0], [0.35, 0.0, -0.937])
    });
    add(&mut scene, pane, glass(1.2, 1.0), Vec3::new(-3.0, 0.0, 2.0));

    // The models are floor (material 0), four pillars (1..=4), balls (5..=9), the pane (10).
    scene.materials[0].texture = Some(0);
    scene.materials[0].uv_scale = [2.0, 2.0];
    for material in scene.materials.iter_mut().skip(1).take(4) {
        material.texture = Some(4);
    }
    let set = |scene: &mut Scene, m: usize, tint: Option<usize>, decal: Option<usize>| {
        scene.materials[m].texture = decal;
        if let Shading::Refractive(r) = &mut scene.materials[m].shading {
            r.tint_blur = tint;
        }
    };
    set(&mut scene, 7, Some(2), None);
    set(&mut scene, 8, Some(1), Some(3));
    if let Shading::Refractive(r) = &mut scene.materials[8].shading {
        r.scroll = [0.0, 0.0, 0.05, 0.0];
    }

    let mut light = SceneLight::neutral();
    light.angle = Some(1.2);
    light.sun_dir = Vec3::new(0.4, 0.8, -0.4).normalize_or(Vec3::Y).to_array();
    light.ambient = [0.45; 3];
    light.directed = [0.6; 3];
    light.sky_sun = [0.55, 0.7, 0.95];
    light.fog_colour = [0.6, 0.7, 0.85];
    light.shadows = false;
    light.fog_curve = None;
    scene.light = Some(light);
    scene.stats.drawn_triangles = 1;
    scene
}

fn main() {
    let mut args = std::env::args().skip(1);
    let out = std::path::PathBuf::from(args.next().expect("an output .png path"));
    let frames = args.next().and_then(|v| v.parse().ok()).unwrap_or(120);
    let mut request = WindowRunRequest::new(scene(), frames);
    request.window = WindowOptions {
        title: "OpenForce - refractive material".to_string(),
        width: 1280,
        height: 720,
        fullscreen: false,
    };
    request.capture = Some(BoundedCapture {
        metadata_path: out.with_extension("json"),
        image_path: out,
        width: 1280,
        height: 720,
        tick: 0,
        sim_hash: "none".to_string(),
        build: "refract_capture".to_string(),
    });
    let report = run_windowed(request).unwrap();
    println!(
        "presented {} frames ({}), skip {:?}, fallback {:?}",
        report.frames_presented, report.presented, report.skip_reason, report.fallback_reason
    );
}
