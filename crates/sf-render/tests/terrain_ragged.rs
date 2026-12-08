// SPDX-License-Identifier: GPL-3.0-or-later
//! The ground's ragged-edge blend (RENDER-02-11, MAP-01-T2): inside a tile whose four corners
//! agree, the two grounds of the mix keep the tile's own lerp; only across a border does the
//! over ground's `...D` strip cut the pair. Round 46 replaced the rule's line with
//! `mix(t, border * has_strip * t, t)`, which hands the over ground `t - t^2` inside a tile: a
//! cell that is 80 % one ground drew 16 % of it, and a cell wholly of the over ground drew the
//! minor ground instead - the hard cell-sized rectangles on the owner's ground (round 48, the
//! "decal frames"). A deterministic pixel test on the real render path; it skips without an
//! adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::gpu::{Frame, GpuContext, GpuRenderer};
use sf_render::math::{Mat4, Vec3};
use sf_render::scene::{Material, Node, NodeKind, Scene, TextureData, TexturePixels};
use sf_render::{terrain_mesh_from_height_field, Camera, TerrainScale, TerrainSurface};

const SIDE: u16 = 16;
const WIDTH: u32 = 160;
const HEIGHT: u32 = 120;

/// A square ground picture of one opaque colour (alpha 255: no strip, the cross-fade rule).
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

/// A flat field whose every cell is `over_weight` of the blue ground (layer 1, the higher
/// layer: the pair's over ground) and the rest of the red one (layer 0).
fn scene(over_weight: u8) -> Scene {
    let side = usize::from(SIDE);
    let heights = vec![200u16; side * side];
    let mut mesh = terrain_mesh_from_height_field(SIDE, &heights, TerrainScale::ENGINE).unwrap();
    // The terrain shader reads the cell coordinate from the vertex uv (the live build's rule).
    for (i, v) in mesh.vertices.iter_mut().enumerate() {
        v.uv = [(i % side) as f32, (i / side) as f32];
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
        "terrain ragged",
        Camera::look_at(centre + Vec3::new(0.0, 9.0, -2.0), centre, Vec3::Y).with_clip(0.2, 500.0),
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
        detail_is_base: vec![false, false],
        mirrored: Vec::new(),
        d_variant_from: 2,
        cell_layers: vec![[1, 0, 0, 0]; side * side],
        cell_weights: vec![[over_weight, 255 - over_weight, 0, 0]; side * side],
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

/// The mean colour of the frame's central quarter (all ground).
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

fn render(context: &GpuContext, scene: &Scene) -> Frame {
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(context, scene, format).unwrap();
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

/// A `...D` picture of one colour whose alpha is a strip atlas: four quarters across u, each
/// ramping from opaque to clear (the shipped strips' shape, reduced; the size of [`solid`], as
/// every ground layer shares one).
fn strip_atlas(name: &str, rgb: [u8; 3]) -> TextureData {
    let mut pixels = Vec::new();
    for _y in 0..16 {
        for x in 0..16u32 {
            let q = (x % 4) as f32 / 3.0;
            let a = (255.0 * (1.0 - q)).round() as u8;
            pixels.extend_from_slice(&[rgb[0], rgb[1], rgb[2], a]);
        }
    }
    TextureData {
        name: name.to_string(),
        width: 16,
        height: 16,
        pixels: TexturePixels::rgba(pixels),
        verdicts: None,
    }
}

/// A run of edge tiles (round 48, the owner's "frames"): every cell is the blue `...D`-variant
/// ground over the red under ground (the fourth channel's flag), so the four quadrants agree
/// everywhere and the overlay draws whole - no under ground at any cell's rim. The rule before
/// cut every edge cell from its centre to its rim by the strip, so the under ground framed
/// every cell of a path.
#[test]
fn a_run_of_edge_tiles_draws_its_picture_whole() {
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    let mut scene = scene(255);
    let surface = scene.terrain_surface.as_mut().unwrap();
    let side = surface.side;
    surface.layers = vec![solid("red", [220, 30, 30]), solid("blue", [30, 30, 220])].into();
    surface.detail_layers = vec![
        solid("red", [220, 30, 30]),
        strip_atlas("blue_d", [30, 30, 220]),
    ]
    .into();
    surface.d_variant_from = 1;
    surface.cell_layers = vec![[1, 0, 0, 0]; side * side];
    surface.cell_weights = vec![[255, 0, 0, 255]; side * side];
    let mean = centre_mean(&render(&context, &scene));
    println!("a run of edge tiles: {mean:?}");
    assert!(
        mean[2] > mean[0] * 3.0,
        "the edge tiles' own picture must draw whole, not framed by the under ground: {mean:?}"
    );
}

#[test]
fn inside_a_tile_the_two_grounds_keep_the_tiles_own_mix() {
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    // 80 % blue over 20 % red: the tile's own lerp draws mostly blue. The broken rule gave the
    // blue ground 0.8 - 0.64 = 16 %: mostly red.
    let mostly_blue = centre_mean(&render(&context, &scene(204)));
    // 20 % blue: mostly red either way round (the rule is symmetric in the pair's order).
    let mostly_red = centre_mean(&render(&context, &scene(51)));
    println!("80 % blue: {mostly_blue:?}; 20 % blue: {mostly_red:?}");
    assert!(
        mostly_blue[2] > mostly_blue[0] * 1.8,
        "a tile that is 80 % the blue ground must draw mostly blue: {mostly_blue:?}"
    );
    assert!(
        mostly_red[0] > mostly_red[2] * 1.8,
        "a tile that is 20 % the blue ground must draw mostly red: {mostly_red:?}"
    );
}
