// SPDX-License-Identifier: GPL-3.0-or-later
//! A cast shadow's edge on an object has intermediate values (RENDER-01-72; the
//! owner's blocky shadows of 2026-11-30). A straight caster throws a shadow across a flat object
//! seen from two metres, where one texel of the sun's map covers several pixels. A receiver
//! that reads one unfiltered texel draws every pixel fully lit or fully shadowed - a stair of
//! texel-sized steps; the filtered receiver draws a ramp. It skips without an adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::gpu::{Frame, GpuContext, GpuRenderer};
use sf_render::math::{Mat4, Vec3};
use sf_render::scene::{Material, Mesh, Node, NodeKind, Scene, SubMeshRange, Vertex};
use sf_render::Camera;

const WIDTH: u32 = 640;
const HEIGHT: u32 = 360;

/// A level quad with the corners given as `(x, z)` at height `y`.
fn quad(name: &str, corners: [(f32, f32); 4], y: f32) -> Mesh {
    Mesh {
        name: name.into(),
        vertices: corners
            .iter()
            .map(|&(x, z)| Vertex {
                position: [x, y, z],
                normal: [0.0, 1.0, 0.0],
                uv: [0.0, 0.0],
            })
            .collect(),
        // Both windings: the caster is seen from the sun whatever the culling.
        indices: vec![0, 1, 2, 0, 2, 3, 0, 2, 1, 0, 3, 2],
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count: 12,
            material: 0,
        }],
        skin: None,
    }
}

/// A floor (an object, not terrain) and a plate ten units up whose shadow's edge crosses the
/// floor at the view's middle, a little askew of the axes.
fn scene() -> Scene {
    let mut scene = Scene::empty();
    scene.materials.push(Material::flat(
        Some("stone".to_string()),
        [0.8, 0.8, 0.8, 1.0],
    ));
    scene.meshes.push(
        quad(
            "floor",
            [(-30.0, -30.0), (30.0, -30.0), (30.0, 30.0), (-30.0, 30.0)],
            0.0,
        )
        .into(),
    );
    // The sun comes from -x at 45 degrees: the plate's edge at x = -10 falls on x = 0.
    scene.meshes.push(
        quad(
            "plate",
            [(-22.0, -8.0), (-10.9, -8.0), (-9.1, 8.0), (-22.0, 8.0)],
            10.0,
        )
        .into(),
    );
    for (mesh, label) in ["floor", "plate"].into_iter().enumerate() {
        scene.nodes.push(Node {
            mesh,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Object,
            label: label.to_string(),
            skinned: false,
        });
    }
    let mut light = sf_render::SceneLight::neutral();
    light.sun_dir = Vec3::new(-1.0, 1.0, 0.0).normalize_or(Vec3::Y).to_array();
    light.shadows = true;
    scene.light = Some(light);
    scene.camera = sf_render::CameraSpec::named(
        "shadow edge",
        Camera::look_at(Vec3::new(0.0, 2.0, -0.7), Vec3::ZERO, Vec3::Y).with_clip(0.2, 500.0),
    );
    scene
}

fn frame(context: &GpuContext, scene: &Scene) -> Frame {
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(context, scene, format).unwrap();
    renderer.set_clock(Some(0.0));
    let draw = |renderer: &mut GpuRenderer| {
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
    let _ = draw(&mut renderer);
    draw(&mut renderer)
}

#[test]
fn a_shadow_edge_on_an_object_has_intermediate_values() {
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    let frame = frame(&context, &scene());
    if let Some(dir) = std::env::var_os("SHADOW_EDGE_DUMP") {
        sf_render::write_png(&std::path::Path::new(&dir).join("shadow_edge.png"), &frame)
            .expect("write the picture");
    }
    let width = frame.width as usize;
    let luminance = |x: usize, y: usize| {
        let p = &frame.rgba8[(y * width + x) * 4..];
        u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])
    };
    let mut rows = Vec::new();
    for y in (frame.height as usize / 3..frame.height as usize * 2 / 3).step_by(6) {
        let row: Vec<u32> = (width / 5..width * 4 / 5)
            .map(|x| luminance(x, y))
            .collect();
        let (low, high) = (*row.iter().min().unwrap(), *row.iter().max().unwrap());
        assert!(
            high - low > 60,
            "row {y} crosses no shadow edge ({low}..{high})"
        );
        let margin = (high - low) / 8;
        let between = row
            .iter()
            .filter(|&&v| v > low + margin && v < high - margin)
            .count();
        let mut levels: Vec<u32> = row.clone();
        levels.sort_unstable();
        levels.dedup();
        rows.push((between, levels.len()));
    }
    println!("pixels between lit and shadowed, and levels, per row: {rows:?}");
    // One texel is several pixels here: a filtered edge ramps over at least that many.
    for (between, levels) in &rows {
        assert!(*between >= 5, "a hard edge: {rows:?}");
        assert!(*levels >= 6, "too few levels across the edge: {rows:?}");
    }
}

/// Every receiver reads the sun's map through the one filtered comparison: no shader loads or
/// point-samples a texel of it.
#[test]
fn no_receiver_reads_an_unfiltered_texel_of_the_sun_map() {
    let sources = [
        sf_render::shaders::object_source(),
        sf_render::shaders::terrain_source(),
        sf_render::shaders::water_source(),
    ];
    for source in &sources {
        assert!(source.contains("var shadow_map: texture_depth_2d;"));
        assert!(source.contains("var shadow_sampler: sampler_comparison;"));
        for line in source.lines().filter(|l| l.contains("(shadow_map,")) {
            assert!(
                line.contains("textureSampleCompareLevel(shadow_map, shadow_sampler,"),
                "{line}"
            );
        }
        // Objects average nine of those comparisons, the ground sixteen.
        assert!(source.contains("for (var dx = -1; dx <= 1; dx = dx + 1)"));
        assert!(source.contains("lit = lit + shadow_map_lit(uv + o, ndc.z);"));
    }
}
