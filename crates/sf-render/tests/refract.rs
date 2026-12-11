// SPDX-License-Identifier: GPL-3.0-or-later
//! The refractive translucent material (RENDER-01-R32-refract32-1..4, `sf_render::refract`) on the
//! real offscreen path: a pane over a striped floor, seen from straight above. The pane's vertex
//! normals are tilted towards the screen's right (the geometry stays flat), so the offset is
//! known: `(ior - 1) * sin(tilt)` of the screen's width. The claims are the formulas' own: the
//! offset, the tint, the two weights, the blur, the alpha thresholds and the scroll. They skip
//! without an adapter or without multisampling (then there is no resolved copy to refract).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::gpu::{Frame, GpuContext, GpuRenderer};
use sf_render::math::{Mat4, Vec3};
use sf_render::refract::Refractive;
use sf_render::scene::{
    Material, Mesh, Node, NodeKind, Scene, Shading, SubMeshRange, TextureData, TexturePixels,
    Vertex,
};
use sf_render::SceneLight;

const WIDTH: u32 = 256;
const HEIGHT: u32 = 256;
/// The tilt of the pane's normals towards the screen's right, as a sine.
const TILT: f32 = 0.5;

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

/// A horizontal square of half side `half` at height `y`, its normals leaning by `lean`.
fn square(name: &str, half: f32, y: f32, lean: Vec3, material: usize) -> Mesh {
    let normal = (Vec3::new(0.0, (1.0 - lean.dot(lean)).sqrt(), 0.0) + lean).to_array();
    let corners = [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)];
    Mesh {
        name: name.to_string(),
        vertices: corners
            .iter()
            .map(|&(x, z): &(f32, f32)| Vertex {
                position: [x * half, y, z * half],
                normal,
                uv: [x * 0.5 + 0.5, z * 0.5 + 0.5],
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

/// What the pane of one frame is.
struct Pane {
    refractive: Refractive,
    alpha: f32,
    /// The Tint/Blur Map's texels, as a 2x2 picture's left and right halves.
    tint: [[u8; 4]; 2],
}

impl Pane {
    fn new(ior: f32, reflectivity: Option<f32>, tint: [u8; 4]) -> Pane {
        Pane {
            refractive: Refractive::new(Some(1), ior, reflectivity),
            alpha: 1.0,
            tint: [tint, tint],
        }
    }
}

fn camera() -> sf_render::Camera {
    sf_render::Camera::look_at(
        Vec3::new(0.0, 12.0, 0.0),
        Vec3::ZERO,
        Vec3::new(0.0, 0.0, 1.0),
    )
    .with_clip(0.2, 500.0)
}

/// The striped floor, and over its middle the pane.
fn scene(pane: Option<&Pane>) -> Scene {
    let mut scene = Scene::empty();
    scene.camera = sf_render::CameraSpec::named("refraction", camera());
    // Stripes across the screen's horizontal, three colours so a shift cannot look like none.
    scene.textures.push(picture("stripes", 192, |x, _| {
        [[220, 40, 40, 255], [40, 200, 60, 255], [50, 70, 230, 255]][(x / 8 % 3) as usize]
    }));
    let mut floor = Material::marker(Some("floor".to_string()), [1.0; 4]);
    floor.texture = Some(0);
    scene.materials.push(floor);
    scene
        .meshes
        .push(square("floor", 8.0, 0.0, Vec3::ZERO, 0).into());
    let node = |mesh: usize, label: &str| Node {
        mesh,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Object,
        label: label.to_string(),
        skinned: false,
    };
    scene.nodes.push(node(0, "floor"));
    if let Some(pane) = pane {
        scene
            .textures
            .push(picture("tint", 64, |x, _| pane.tint[usize::from(x >= 32)]));
        let mut glass = Material::flat(Some("pane".to_string()), [1.0, 1.0, 1.0, pane.alpha]);
        glass.shading = Shading::Refractive(pane.refractive);
        scene.materials.push(glass);
        // The renderer's own screen right (`up x forward`).
        let c = camera();
        let right = c.up.cross((c.target - c.eye).normalize_or(Vec3::Y));
        let lean = right.normalize_or(Vec3::Y).scale(TILT);
        scene.meshes.push(square("pane", 2.0, 2.0, lean, 1).into());
        scene.nodes.push(node(1, "pane"));
    }
    let mut light = SceneLight::neutral();
    light.angle = Some(std::f32::consts::FRAC_PI_2);
    light.shadows = false;
    light.fog_curve = None;
    // A bright sky, so the reflection's share is measurable in 8 bits.
    light.sky_sun = [1.0; 3];
    light.sky_moon = [1.0; 3];
    light.fog_colour = [0.9; 3];
    scene.light = Some(light);
    scene
}

fn frame_at(context: &GpuContext, scene: &Scene, seconds: f32) -> (Frame, u32) {
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(context, scene, format).unwrap();
    renderer.set_clock(Some(seconds));
    let samples = renderer.sample_count();
    let frame = renderer
        .render_offscreen(
            &context.device,
            &context.queue,
            scene,
            WIDTH,
            HEIGHT,
            format,
        )
        .unwrap();
    (frame, samples)
}

/// The adapter, when the main pass is multisampled.
fn context() -> Option<GpuContext> {
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return None;
    };
    if frame_at(&context, &scene(None), 0.0).1 <= 1 {
        println!("skipped: no multisampling, so no resolved copy to refract");
        return None;
    }
    Some(context)
}

fn draw(context: &GpuContext, pane: Option<&Pane>) -> Frame {
    frame_at(context, &scene(pane), 0.0).0
}

/// A pixel in linear light.
fn linear(frame: &Frame, x: u32, y: u32) -> [f32; 3] {
    let i = ((y * frame.width + x) * 4) as usize;
    std::array::from_fn(|c| {
        let v = f32::from(frame.rgba8[i + c]) / 255.0;
        if v <= 0.04045 {
            v / 12.92
        } else {
            ((v + 0.055) / 1.055).powf(2.4)
        }
    })
}

fn far(a: [f32; 3], b: [f32; 3]) -> f32 {
    (0..3).map(|c| (a[c] - b[c]).abs()).fold(0.0, f32::max)
}

/// Points well inside the pane (which covers about the middle 40 % of the frame) whose
/// neighbourhood on the bare floor is flat both where they are and `shift` pixels to the right.
fn probes(floor: &Frame, shift: i32) -> Vec<(u32, u32)> {
    let flat = |x: i32, y: u32| {
        let at = linear(floor, x as u32, y);
        (-2..=2).all(|d| far(linear(floor, (x + d) as u32, y), at) < 0.01)
    };
    let mut out = Vec::new();
    for y in (100..156).step_by(7) {
        for x in 92..140u32 {
            if flat(x as i32, y) && flat(x as i32 + shift, y) {
                out.push((x, y));
            }
        }
    }
    assert!(out.len() > 20, "only {} flat probes", out.len());
    out
}

/// The offset in pixels of an `ior` pane.
fn shift_of(ior: f32) -> i32 {
    ((ior - 1.0) * TILT * WIDTH as f32).round() as i32
}

#[test]
fn the_pane_shows_the_floor_shifted_tinted_and_weighted() {
    let Some(context) = context() else { return };
    let ior = 1.2;
    let floor = draw(&context, None);
    let clear = draw(&context, Some(&Pane::new(ior, None, [255, 255, 255, 0])));
    // A black tint leaves the reflection's share alone.
    let black = draw(&context, Some(&Pane::new(ior, None, [0, 0, 0, 0])));
    let tinted = draw(&context, Some(&Pane::new(ior, None, [255, 128, 0, 0])));
    let [through, _] = Refractive::new(None, ior, None).weights();
    // The tint's texel 128 read as sRGB.
    let tint = [1.0, 0.215_861, 0.0];
    let shift = shift_of(ior);
    let (mut worst, mut worst_tinted, mut moved) = (0.0f32, 0.0f32, 0);
    let points = probes(&floor, shift);
    for &(x, y) in &points {
        let behind = linear(&floor, (x as i32 + shift) as u32, y);
        let mirrored = linear(&black, x, y);
        let want: [f32; 3] = std::array::from_fn(|c| behind[c] * through + mirrored[c]);
        worst = worst.max(far(linear(&clear, x, y), want));
        let want: [f32; 3] = std::array::from_fn(|c| behind[c] * through * tint[c] + mirrored[c]);
        worst_tinted = worst_tinted.max(far(linear(&tinted, x, y), want));
        moved += u32::from(far(linear(&floor, x, y), behind) > 0.2);
    }
    println!(
        "offset {shift} px, through {through}: worst {worst:.4}, tinted {worst_tinted:.4}, \
         {moved} of {} probes see another stripe",
        points.len()
    );
    assert!(worst < 0.02, "the shifted floor does not match: {worst}");
    assert!(
        worst_tinted < 0.02,
        "the tint does not match: {worst_tinted}"
    );
    assert!(moved > 5, "no probe could tell a shift from none");
}

#[test]
fn the_reflections_share_follows_the_second_weight() {
    let Some(context) = context() else { return };
    let black = [0, 0, 0, 0];
    // The same offset (so the same reflected direction), two reflectivities.
    let (low, high) = (Some(0.5), Some(2.0));
    let a = draw(&context, Some(&Pane::new(1.2, low, black)));
    let b = draw(&context, Some(&Pane::new(1.2, high, black)));
    let want = Refractive::new(None, 1.2, high).weights()[1]
        / Refractive::new(None, 1.2, low).weights()[1];
    let (a, b) = (linear(&a, 128, 128), linear(&b, 128, 128));
    let got = (b[0] + b[1] + b[2]) / (a[0] + a[1] + a[2]);
    println!("reflection {a:?} -> {b:?}: ratio {got:.3}, weights {want:.3}");
    assert!(a[2] > 0.005, "the sky is not reflected: {a:?}");
    assert!(
        (got / want - 1.0).abs() < 0.12,
        "ratio {got}, weights {want}"
    );
}

#[test]
fn the_alpha_of_the_tint_map_blurs_and_the_materials_splits_the_modes() {
    let Some(context) = context() else { return };
    let floor = draw(&context, None);
    // Alpha 255: the last level of the chain, one colour for the whole pane.
    let blurred = draw(&context, Some(&Pane::new(1.2, None, [255, 255, 255, 255])));
    let spread = |f: &Frame| {
        (100..156)
            .map(|x| far(linear(f, x, 128), linear(f, 128, 128)))
            .fold(0.0f32, f32::max)
    };
    println!(
        "spread: floor {:.3}, blurred {:.3}",
        spread(&floor),
        spread(&blurred)
    );
    assert!(spread(&floor) > 0.1);
    assert!(spread(&blurred) < 0.05, "the pane is not blurred");

    let pane = |alpha: f32| {
        let mut p = Pane::new(1.2, None, [255, 255, 255, 0]);
        p.alpha = alpha;
        draw(&context, Some(&p))
    };
    // Alpha 0 is not drawn.
    assert_eq!(pane(0.0).rgba8, floor.rgba8, "an alpha 0 pane drew");
    // Below 1 it is blended over what is there; the see-through colour does not depend on it.
    let (whole, half) = (pane(1.0), pane(0.5));
    let worst = probes(&floor, shift_of(1.2))
        .iter()
        .map(|&(x, y)| {
            let (w, f) = (linear(&whole, x, y), linear(&floor, x, y));
            far(
                linear(&half, x, y),
                std::array::from_fn(|c| 0.5 * (w[c] + f[c])),
            )
        })
        .fold(0.0f32, f32::max);
    assert!(worst < 0.02, "alpha 0.5 is not half and half: {worst}");
}

#[test]
fn the_scroll_moves_the_maps_with_the_clock() {
    let Some(context) = context() else { return };
    // Left half of the tint map red, right half blue; half a map per second along u.
    let mut p = Pane::new(1.0 + 0.2, None, [0, 0, 0, 0]);
    p.tint = [[255, 0, 0, 0], [0, 0, 255, 0]];
    p.refractive.scroll = [0.5, 0.0, 0.0, 0.0];
    let scene = scene(Some(&p));
    // A point a quarter in from one side of the pane.
    let at = |seconds: f32| linear(&frame_at(&context, &scene, seconds).0, 108, 128);
    let (start, later) = (at(0.0), at(1.0));
    println!("scroll: {start:?} -> {later:?}");
    assert!(
        (start[0] > start[2]) != (later[0] > later[2]),
        "the map did not move: {start:?} -> {later:?}"
    );
}
