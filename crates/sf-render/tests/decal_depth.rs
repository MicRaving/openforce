// SPDX-License-Identifier: GPL-3.0-or-later
//! A building's ground decal wins its depth contest with the ground it lies on, everywhere and
//! from every game camera (O5-38, RENDER-01-29 4c/4e). The decal is draped on the ground's own
//! triangles one centimetre up (`objects::drape_decal`); the ground draws with its depth bias
//! (`gpu::TERRAIN_DEPTH_BIAS`). The test renders a creased slope with a draped decal through the
//! real render path from the RTS camera's near and far zoom and beyond, each from a ring of
//! slightly moved eyes (the flicker is a per-frame toggle while the view creeps), and counts the
//! ground pixels that show inside the decal. It skips without an adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::gpu::{Frame, GpuContext, GpuRenderer};
use sf_render::math::{Mat4, Vec3};
use sf_render::scene::{
    Blend, Material, Mesh, Node, NodeKind, Scene, SubMeshRange, TextureData, TexturePixels, Vertex,
};
use sf_render::{terrain_mesh_from_height_field, Camera, TerrainScale, TerrainSurface};

const SIDE: u16 = 48;
const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

/// The map's raw heights: a slope of about 30 degrees with a rough crease in every cell (each
/// corner its own offset), the ground a hillside building stands on.
fn raw_height(x: u16, y: u16) -> u16 {
    let slope = f32::from(x) * 80.0 + f32::from(y) * 25.0;
    let rough = f32::from((x * 7 + y * 13) % 5) * 45.0;
    (2000.0 + slope + rough) as u16
}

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

/// The ground (red) and a building decal (green, alpha-blended as the engine's decal element
/// draws, writing depth or not as `depth_write` says) draped over `half` cells around the centre.
fn scene(depth_write: bool, half_cells: f32) -> (Scene, Vec3) {
    let side = usize::from(SIDE);
    let mut heights = Vec::with_capacity(side * side);
    for y in 0..SIDE {
        for x in 0..SIDE {
            heights.push(raw_height(x, y));
        }
    }
    let scale = TerrainScale::ENGINE;
    let mut ground = terrain_mesh_from_height_field(SIDE, &heights, scale).unwrap();
    for (i, v) in ground.vertices.iter_mut().enumerate() {
        v.uv = [(i % side) as f32, (i / side) as f32];
    }
    let mut scene = Scene::empty();
    scene
        .materials
        .push(Material::flat(Some("terrain".to_string()), [1.0; 4]));
    scene.materials.push(Material {
        blend: Blend::Alpha,
        depth_write,
        ..Material::flat(
            Some("building_test_decal".to_string()),
            [0.1, 0.9, 0.1, 1.0],
        )
    });
    for sm in &mut ground.submeshes {
        sm.material = 0;
    }
    scene.meshes.push(ground.into());
    scene.nodes.push(Node {
        mesh: 0,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Terrain,
        label: "terrain".to_string(),
        skinned: false,
    });

    // The decal: a flat square in its node's plane, draped by the map build's own rule.
    let centre_cell = f32::from(SIDE) * 0.5 + 0.37;
    let cx = centre_cell * scale.cell_size;
    let corner = |gx: u16, gy: u16| {
        let raw = heights[usize::from(gy) * side + usize::from(gx)];
        sf_render::terrain::drawn_height(raw)
    };
    let height = |x: f32, z: f32| sf_render::objects::plane_height_at(SIDE, &corner, x, z);
    let at = Mat4::from_translation(Vec3::new(cx, height(cx, cx), cx));
    let half = half_cells * scale.cell_size;
    let vertex = |x: f32, z: f32| Vertex {
        position: [x, 0.0, z],
        normal: [0.0, 1.0, 0.0],
        uv: [0.0, 0.0],
    };
    let flat = Mesh {
        name: "building_test_decal".into(),
        vertices: vec![
            vertex(-half, -half),
            vertex(half, -half),
            vertex(half, half),
            vertex(-half, half),
        ],
        indices: vec![0, 1, 2, 0, 2, 3],
        submeshes: vec![SubMeshRange {
            first_index: 0,
            index_count: 6,
            material: 1,
        }],
        skin: None,
    };
    let mut draped = sf_render::objects::drape_decal(&flat, &at, &height);
    draped.name = "building_test_decal draped".into();
    scene.meshes.push(draped.into());
    scene.nodes.push(Node {
        mesh: 1,
        transform: at,
        kind: NodeKind::Object,
        label: "building decal".to_string(),
        skinned: false,
    });
    let red = solid("red", [220, 30, 30]);
    scene.terrain_surface = Some(TerrainSurface {
        side,
        layers: vec![red.clone()].into(),
        detail_layers: vec![red].into(),
        normal_layers: Vec::new().into(),
        detail_is_base: vec![false],
        mirrored: Vec::new(),
        d_variant_from: 1,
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
    let target = at.transform_point(Vec3::ZERO);
    (scene, target)
}

/// The same scene with the decal turned into an opaque base plate sunk `sink` under the ground
/// (an object's base, `objects::OBJECT_SINK`; blue).
fn sunk_scene(half_cells: f32, sink: f32) -> (Scene, Vec3) {
    let (mut scene, target) = scene(true, half_cells);
    scene.materials[1] = Material::flat(Some("base plate".to_string()), [0.1, 0.1, 0.9, 1.0]);
    let plate = std::sync::Arc::make_mut(&mut scene.meshes[1]);
    plate.name = "base plate".into();
    for v in &mut plate.vertices {
        // The drape put each vertex the decal lift (1 cm) up; the plate lies `sink` down.
        v.position[1] -= 0.01 + sink;
    }
    (scene, target)
}

/// A pixel of one of the test's saturated colours (red ground, green decal, blue plate), not the
/// clear colour or the sky.
fn saturated(px: &[u8]) -> bool {
    let max = px.iter().copied().max().unwrap_or(0);
    let min = px.iter().copied().min().unwrap_or(0);
    max - min > 40
}

/// The pixels of the frame's central box whose channel `wins` beats channel `loses`, and the
/// box's drawn (saturated) pixels.
fn count_in_centre(frame: &Frame, box_frac: f32, wins: usize, loses: usize) -> (usize, usize) {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let (bw, bh) = (
        ((w as f32) * box_frac * 0.5) as usize,
        ((h as f32) * box_frac * 0.5) as usize,
    );
    let (mut hits, mut drawn) = (0, 0);
    for y in h / 2 - bh..h / 2 + bh {
        for x in w / 2 - bw..w / 2 + bw {
            let i = (y * w + x) * 4;
            let px = &frame.rgba8[i..i + 3];
            if !saturated(px) {
                continue;
            }
            drawn += 1;
            if px[wins] > px[loses] {
                hits += 1;
            }
        }
    }
    (hits, drawn)
}

/// The plate pixels (blue over red) in the frame's central box, and the drawn ones.
fn plate_in_centre(frame: &Frame, box_frac: f32) -> (usize, usize) {
    count_in_centre(frame, box_frac, 2, 0)
}

/// The eyes the guards look from: the RTS camera (about 50 degrees down) near and far, and a
/// low cutscene/third-person eye (about 15 degrees down), each creeping in eight sub-cell steps.
fn eyes(target: Vec3) -> Vec<Vec3> {
    let mut out = Vec::new();
    for (distance, down) in [
        (15.0f32, 0.87f32),
        (45.0, 0.87),
        (120.0, 0.87),
        (300.0, 0.87),
        (20.0, 0.26),
        (60.0, 0.26),
        (150.0, 0.26),
    ] {
        for step in 0..8 {
            let a = step as f32 * 0.37;
            let jitter = Vec3::new(a.cos() * 0.05, (a * 1.3).sin() * 0.03, a.sin() * 0.05);
            let (sin, cos) = (down.sin(), down.cos());
            out.push(target + Vec3::new(0.0, distance * sin, -distance * cos) + jitter);
        }
    }
    out
}

/// An object's base plate sunk [`SINK`] under the ground (`objects::OBJECT_SINK`: the fences, the
/// building bodies' foundations) stays under it from every eye within 150 units: the ground's
/// depth bias must never push the ground behind what lies under it (the bias, the sink and the
/// decal lift are one depth rule). Farther out the depth buffer's own step (1.1 cm at 300 units)
/// is the sink's size and no bias can keep it; the base (slope-scaled bias 1.5, r38) showed the
/// whole plate through the ground from every one of these eyes.
#[test]
fn a_sunk_base_stays_under_its_ground_from_every_camera() {
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    let mut failures = Vec::new();
    let (mut scene, target) = sunk_scene(20.0, SINK);
    for (k, eye) in eyes(target).into_iter().enumerate() {
        if (eye - target).length() > 151.0 {
            continue;
        }
        let frame = frame_at(&context, &mut scene, eye, target);
        let (plate, drawn) = plate_in_centre(&frame, 0.25);
        assert!(drawn > 0, "nothing drawn from eye {k}");
        // A speck or two at the grazing 150-unit eye is the buffer's own step; fighting shows
        // whole strips.
        if plate * 200 > drawn {
            dump(&frame, &format!("sunk_{}_{}", k / 8, k % 8));
            failures.push((k / 8, k % 8, plate));
        }
    }
    println!("sunk base showing (eye group, step, pixels): {failures:?}");
    assert!(
        failures.is_empty(),
        "a base sunk {SINK} showed through its ground (eye group, step, pixels): {failures:?}"
    );
}
/// One frame of `scene` seen from `eye` at `target`, through a renderer made for that camera (a
/// first frame settles the renderer's per-frame state, as `terrain_ragged` does).
fn frame_at(context: &GpuContext, scene: &mut Scene, eye: Vec3, target: Vec3) -> Frame {
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    scene.camera = sf_render::CameraSpec::named(
        "decal depth",
        Camera::look_at(eye, target, Vec3::Y)
            .with_clip(sf_render::std_camera::near(), sf_render::std_camera::far()),
    );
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

/// `DECAL_DEPTH_DUMP=<dir>` writes a failing frame there (to look at, not to compare).
fn dump(frame: &Frame, name: &str) {
    let Some(dir) = std::env::var_os("DECAL_DEPTH_DUMP") else {
        return;
    };
    let path = std::path::Path::new(&dir).join(format!("{name}.png"));
    let file = std::fs::File::create(path).expect("create the picture");
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), frame.width, frame.height);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    enc.write_header()
        .and_then(|mut w| w.write_image_data(&frame.rgba8))
        .expect("write the picture");
}

/// The ground pixels (red over green) of `frame` inside the decal's own cover - the pixels whose
/// eight neighbours the decal-only `mask` frame also covers (an edge pixel mixes the two) - and
/// how many pixels that cover holds.
fn ground_inside(frame: &Frame, mask: &Frame) -> (usize, usize) {
    let (w, h) = (frame.width as usize, frame.height as usize);
    let decal = |x: usize, y: usize| {
        let i = (y * w + x) * 4;
        let px = &mask.rgba8[i..i + 3];
        saturated(px) && px[1] > px[0] && px[1] > px[2]
    };
    let (mut ground, mut inside) = (0, 0);
    for y in 1..h - 1 {
        for x in 1..w - 1 {
            if !(y - 1..=y + 1).all(|yy| (x - 1..=x + 1).all(|xx| decal(xx, yy))) {
                continue;
            }
            inside += 1;
            let i = (y * w + x) * 4;
            if frame.rgba8[i] > frame.rgba8[i + 1] {
                ground += 1;
            }
        }
    }
    (ground, inside)
}

/// The decal covers the screen's centre from every eye of [`eyes`] (the RTS zoom near and far,
/// a low cutscene eye), each creeping in eight steps, writing depth or not. No ground pixel may
/// show through.
#[test]
fn a_draped_decal_wins_over_its_ground_from_every_camera() {
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    let mut failures = Vec::new();
    for depth_write in [false, true] {
        let (mut scene, target) = scene(depth_write, 20.0);
        // The decal alone (the ground node hidden): where it covers the frame.
        let mut alone = scene.clone();
        alone.nodes[0].transform = Mat4::from_scale(0.0);
        for (k, eye) in eyes(target).into_iter().enumerate() {
            let frame = frame_at(&context, &mut scene, eye, target);
            let mask = frame_at(&context, &mut alone, eye, target);
            let (ground, drawn) = ground_inside(&frame, &mask);
            assert!(drawn > 100, "the decal covers {drawn} pixels from eye {k}");
            // A ridge in front of the decal hides a few of its edge pixels for real; fighting
            // strips cover far more than half a percent of the cover.
            if ground * 200 > drawn {
                dump(&frame, &format!("decal_{depth_write}_{}_{}", k / 8, k % 8));
                failures.push((depth_write, k / 8, k % 8, ground));
            }
        }
    }
    println!("ground through the decal (depth_write, eye group, step, pixels): {failures:?}");
    assert!(
        failures.is_empty(),
        "the ground showed through a draped decal (depth_write, eye group, step, pixels): {failures:?}"
    );
}

/// A ground trace (TRACES-01-5) wins over its ground as a decal does: scorch marks laid over the
/// creased slope darken every ground pixel in their middle, from every eye they are drawn from.
#[test]
fn a_ground_trace_wins_over_its_ground_from_every_camera() {
    use sf_render::ground_marks::{Mark, MarkFrame, Shape, MAX_SCORCH_HALF};
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    let (mut scene, target) = scene(false, 1.0);
    scene.nodes[1].transform = Mat4::from_scale(0.0);
    let cell = TerrainScale::ENGINE.cell_size;
    let corner = |x: u16, y: u16| sf_render::terrain::drawn_height(raw_height(x, y));
    let ground = |x: f32, z: f32| sf_render::objects::plane_height_at(SIDE, &corner, x, z);
    let marks = MarkFrame {
        now: 10.0,
        reset: true,
        fresh: (0..25)
            .map(|k| {
                Mark {
                    shape: Shape::Scorch,
                    at: [
                        target.x + (k % 5 - 2) as f32 * 1.6,
                        target.z + (k / 5 - 2) as f32 * 1.6,
                    ],
                    heading: k as f32,
                    half: [MAX_SCORCH_HALF; 2],
                    soil: None,
                    red: false,
                    seed: k as u8,
                    strength: 1.0,
                    born: 0.0,
                    life: 150.0,
                    stamp: 0,
                }
                .lay(ground)
                .expect("it fits its slot")
            })
            .collect(),
        cleared: Vec::new(),
    };
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut failures = Vec::new();
    for (k, eye) in eyes(target).into_iter().enumerate() {
        // Past 100 units the shader fades the marks out.
        if (eye - target).length() > 90.0 {
            continue;
        }
        let bare = frame_at(&context, &mut scene, eye, target);
        let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
        renderer.set_clock(Some(0.0));
        renderer.set_ground_marks(&context.device, &context.queue, Some(&marks));
        let shot = || {
            let (device, queue) = (&context.device, &context.queue);
            renderer
                .render_offscreen(device, queue, &scene, WIDTH, HEIGHT, format)
                .unwrap()
        };
        let _ = shot();
        let marked = shot();
        let view = Camera::look_at(eye, target, Vec3::Y)
            .with_clip(sf_render::std_camera::near(), sf_render::std_camera::far())
            .view_projection(WIDTH as f32 / HEIGHT as f32);
        let (mut looked, mut lost) = (0, 0);
        for (i, j) in (-12..=12).flat_map(|i| (-12..=12).map(move |j| (i, j))) {
            let (x, z) = (
                target.x + i as f32 * 0.12 * cell,
                target.z + j as f32 * 0.12 * cell,
            );
            let [cx, cy, _, w] = view.transform_point4(Vec3::new(x, ground(x, z), z));
            let px = ((cx / w * 0.5 + 0.5) * WIDTH as f32) as usize;
            let py = ((0.5 - cy / w * 0.5) * HEIGHT as f32) as usize;
            if w <= 0.0 || px >= WIDTH as usize || py >= HEIGHT as usize {
                continue;
            }
            let red = |f: &Frame| f32::from(f.rgba8[(py * WIDTH as usize + px) * 4]);
            looked += 1;
            lost += usize::from(red(&marked) > red(&bare) * 0.8);
        }
        assert!(looked > 100, "the marks are in view from eye {k}");
        if lost * 200 > looked {
            dump(&marked, &format!("trace_{}_{}", k / 8, k % 8));
            failures.push((k / 8, k % 8, lost, looked));
        }
    }
    assert!(
        failures.is_empty(),
        "the ground showed through its marks (eye group, step, points, of): {failures:?}"
    );
}

/// How far an object's base plate sinks under the ground (`objects::OBJECT_SINK`).
const SINK: f32 = 0.02;
