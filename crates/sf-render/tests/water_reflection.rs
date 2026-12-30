// SPDX-License-Identifier: GPL-3.0-or-later
//! The water's planar reflection (RENDER-01-23): a coloured object above the surface must appear
//! mirrored below it, and the reflection must come from the mirror pass (the same frame with the
//! pass off has no red there).
//!
//! A deterministic pixel test on the real render path: one synthetic scene (a red box over a flat
//! lake), one renderer, the reflection pass toggled. It skips loudly on a machine with no adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_render::gpu::{Frame, GpuContext, GpuRenderer};
use sf_render::math::{Mat4, Vec3};
use sf_render::scene::{
    Blend, Material, Mesh, Node, NodeKind, Scene, Shading, SubMeshRange, Vertex, WaterBody,
};
use sf_render::std_camera::CELL_SIZE;
use sf_render::Camera;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 240;
const WATER_LEVEL: f32 = 0.55;

/// The renderer's veil statistics (`fogveil::stats`) and its process-wide switches are shared by
/// every test in this binary; a test that renders takes this lock so another test's frame cannot
/// overwrite what it reads (the veil test failed under load when a neighbour drew in between).
static RENDER: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn render_lock() -> std::sync::MutexGuard<'static, ()> {
    RENDER
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn vertex(position: [f32; 3], normal: [f32; 3], uv: [f32; 2]) -> Vertex {
    Vertex {
        position,
        normal,
        uv,
    }
}

/// A cube of half extent `half` around `centre`, six faces as twelve triangles.
fn cube(centre: Vec3, half: f32) -> Mesh {
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    let faces = [
        ([1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        ([-1.0, 0.0, 0.0], [0.0, 0.0, 1.0], [0.0, 1.0, 0.0]),
        ([0.0, 1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, -1.0, 0.0], [1.0, 0.0, 0.0], [0.0, 0.0, 1.0]),
        ([0.0, 0.0, 1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
        ([0.0, 0.0, -1.0], [1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
    ];
    for (normal, right, up) in faces {
        let n = Vec3::from_array(normal);
        let r = Vec3::from_array(right).scale(half);
        let u = Vec3::from_array(up).scale(half);
        let base = vertices.len() as u32;
        for (dx, dy) in [(-1.0, -1.0), (1.0, -1.0), (1.0, 1.0), (-1.0, 1.0)] {
            let p = centre + n.scale(half) + r.scale(dx) + u.scale(dy);
            vertices.push(vertex(p.to_array(), normal, [0.0, 0.0]));
        }
        indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
    }
    Mesh {
        name: "box".to_string(),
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

/// A flat lake over cells `(cx0..cx1) x (cz0..cz1)` of the field, at [`WATER_LEVEL`],
/// drawn by the water pipeline: each cell its own quads, so the fluid field reads the lake's
/// level across the whole surface (as the game's water mesh does).
fn lake(cx0: usize, cz0: usize, cx1: usize, cz1: usize) -> Mesh {
    let n = 2u32;
    let row = n + 1;
    let mut vertices = Vec::new();
    let mut indices = Vec::new();
    for cz in cz0..cz1 {
        for cx in cx0..cx1 {
            let base = vertices.len() as u32;
            for j in 0..=n {
                for i in 0..=n {
                    vertices.push(vertex(
                        [
                            (cx as f32 + i as f32 / n as f32) * CELL_SIZE,
                            WATER_LEVEL,
                            (cz as f32 + j as f32 / n as f32) * CELL_SIZE,
                        ],
                        [0.0, 1.0, 0.0],
                        [cx as f32, cz as f32],
                    ));
                }
            }
            for j in 0..n {
                for i in 0..n {
                    let a = base + j * row + i;
                    let (b, c, d) = (a + 1, a + row, a + row + 1);
                    indices.extend_from_slice(&[a, c, b, b, c, d]);
                }
            }
        }
    }
    Mesh {
        name: "lake".to_string(),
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

fn scene() -> Scene {
    let mut scene = Scene::empty();
    scene.camera = sf_render::CameraSpec::named(
        "water reflection",
        Camera::look_at(Vec3::new(6.0, 4.6, 4.0), Vec3::new(6.0, 0.0, 12.0), Vec3::Y)
            .with_clip(0.2, 2_000.0),
    );
    // A ground under the lake so the fluid field knows the lake's own level: flat raw 0 (the
    // void's drawn floor, -4) keeps the whole quad flooded under the water at 0.55; the sea's
    // plane no longer shares it (the owner-directed 2 m rise). The surface holds no layers, so
    // the renderer builds no terrain from it; only the fluid field reads the side and heights.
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
    let mut water = Material::flat(Some("lake".to_string()), [0.2, 0.3, 1.0, 0.8]);
    water.blend = Blend::Alpha;
    water.depth_write = false;
    water.shading = Shading::Water(WaterBody::Lake);
    let red = Material::flat(Some("red".to_string()), [1.0, 0.0, 0.0, 1.0]);
    scene.materials.push(water);
    scene.materials.push(red);
    // The lake over the field's cells (2..10)², the box standing in it towards the north.
    scene.meshes.push(lake(2, 2, 10, 10).into());
    scene
        .meshes
        .push(cube(Vec3::new(6.0, 3.4, 10.0), 1.1).into());
    scene.nodes.push(Node {
        mesh: 0,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Terrain,
        label: "water".to_string(),
        skinned: false,
    });
    scene.nodes.push(Node {
        mesh: 1,
        transform: Mat4::IDENTITY,
        kind: NodeKind::Object,
        label: "red box".to_string(),
        skinned: false,
    });
    scene.light = Some(sf_render::SceneLight::neutral());
    scene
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

/// Project a world point to the frame's pixels.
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

/// The largest red gain in a window: `on` minus `off`.
fn red_gain(on: &Frame, off: &Frame, at: (i32, i32), radius: i32) -> (i32, i32, [u8; 4]) {
    let mut best = 0;
    let mut count = 0;
    let mut best_pixel = [0u8; 4];
    for y in (at.1 - radius)..=(at.1 + radius) {
        for x in (at.0 - radius)..=(at.0 + radius) {
            if x < 0 || y < 0 || x >= on.width as i32 || y >= on.height as i32 {
                continue;
            }
            let a = pixel(on, x, y);
            let b = pixel(off, x, y);
            let gain = i32::from(a[0]) - i32::from(b[0]);
            if gain > 20 {
                count += 1;
            }
            if gain > best {
                best = gain;
                best_pixel = a;
            }
        }
    }
    (best, count, best_pixel)
}

/// hdplants27: a black sheet (RENDER-01-07: a cut-out our rim rule draws blended) is in the
/// mirror too. The mirror drew the opaque blend only, so a dead tree's branch cards and an HD
/// fir's sheets were missing from the water.
#[test]
fn a_black_sheet_over_the_lake_is_mirrored_in_it() {
    let _render = render_lock();
    let mut scene = scene();
    let sheet = &mut scene.materials[1];
    sheet.blend = Blend::Alpha;
    sheet.depth_write = true;
    sheet.coverage_sheet = true;
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
    renderer.set_clock(Some(0.0));
    let render = |renderer: &mut GpuRenderer| {
        renderer
            .render_offscreen(
                &context.device,
                &context.queue,
                &scene,
                WIDTH,
                HEIGHT,
                format,
            )
            .unwrap()
    };
    renderer.set_reflection_enabled(true);
    let _ = render(&mut renderer);
    let on = render(&mut renderer);
    let stats = renderer.last_stats();
    assert!(
        stats.reflection_sheets > 0,
        "the sheet is drawn in the mirror"
    );
    renderer.set_reflection_enabled(false);
    let off = render(&mut renderer);
    let mirror = Mat4::reflect_y(WATER_LEVEL).transform_point(Vec3::new(6.0, 3.4, 10.0));
    let below = project(&scene, mirror);
    let (best, count, _) = red_gain(&on, &off, below, 14);
    assert!(
        count >= 6 && best > 40,
        "the mirror paints the sheet below the water: {count} pixels, best {best}"
    );
}

#[test]
fn a_red_box_over_the_lake_is_mirrored_in_it() {
    let _render = render_lock();
    let scene = scene();
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
    renderer.set_clock(Some(0.0));
    let render = |renderer: &mut GpuRenderer| {
        renderer
            .render_offscreen(
                &context.device,
                &context.queue,
                &scene,
                WIDTH,
                HEIGHT,
                format,
            )
            .unwrap()
    };
    // Warm up the water's compute passes and the target allocation, then keep the real frame.
    renderer.set_reflection_enabled(true);
    let _ = render(&mut renderer);
    let on = render(&mut renderer);
    let stats = renderer.last_stats();
    assert_eq!(stats.reflection_used, 1, "the mirror pass must run");
    assert!(stats.reflection_draws > 0, "the mirror pass must draw");
    renderer.set_reflection_enabled(false);
    let off = render(&mut renderer);
    assert_eq!(renderer.last_stats().reflection_used, 0, "A/B control");

    // The box on screen, and its mirror image below the waterline.
    let camera = scene.camera.to_camera();
    let aspect = WIDTH as f32 / HEIGHT as f32;
    let box_centre = Vec3::new(6.0, 3.4, 10.0);
    let above = project(&scene, box_centre);
    let mirror = Mat4::reflect_y(WATER_LEVEL).transform_point(box_centre);
    let below = project(&scene, mirror);
    let [_, _, _, w] = camera.view_projection(aspect).transform_point4(mirror);
    assert!(w > 0.0, "the mirror box is in front of the camera");
    assert!(
        below.1 > above.1 + 4,
        "the mirror is drawn below the object: box {above:?}, mirror {below:?}"
    );

    let (best, count, colour) = red_gain(&on, &off, below, 14);
    println!(
        "reflection at {below:?} (box {above:?}): best red gain {best}, {count} pixels, {colour:?}"
    );
    // The control is the same water without the mirror, not a blank frame.
    let off_water = pixel(&off, below.0, below.1);
    assert!(
        off_water[2] > 40,
        "the water must still be drawn with the mirror off: {off_water:?}"
    );
    assert!(
        count >= 6 && best > 40,
        "the mirror pass must paint the red box below the water: {count} pixels, best {best}"
    );

    // Stability: half a second later the ripples have moved but the mirror still carries the
    // box (no flicker, no disappearing object). RENDER-01-26.
    renderer.set_reflection_enabled(true);
    renderer.set_clock(Some(0.5));
    let later = render(&mut renderer);
    let mut later_count = 0usize;
    let mut later_best = 0i32;
    for y in 0..later.height as i32 {
        for x in 0..later.width as i32 {
            let a = pixel(&later, x, y);
            let b = pixel(&off, x, y);
            let gain = i32::from(a[0]) - i32::from(b[0]);
            if gain > 20 {
                later_count += 1;
            }
            if gain > later_best {
                later_best = gain;
            }
        }
    }
    assert!(
        later_count >= 6 && later_best > 40,
        "the mirror must keep the box half a second later: {later_count} pixels, best {later_best}"
    );

    // Above the water the pass changes nothing: the box is the same red in both frames.
    let (above_gain, above_count, _) = red_gain(&on, &off, above, 10);
    assert!(
        above_count == 0 && above_gain <= 20,
        "the object itself must not change: {above_count} pixels, best {above_gain}"
    );
}

/// The owner's report of 2026-11-30 ("the reeds are reflected only in a band and cut off"): a tall
/// object standing in the water must be mirrored over its **whole height**, at every camera pitch
/// and at both mirror sizes. The pitches around 22..25 degrees are the ones where the frame's top
/// edge only just clears the horizon; the old depth row clipped the mirrored picture a little
/// above the water there. The first test above looks at the box at 30 degrees, past that range,
/// so it never saw it.
#[test]
fn a_tall_pillar_is_mirrored_over_its_whole_height_at_every_pitch() {
    let _render = render_lock();
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let heights = [1.0_f32, 1.7, 2.4, 3.1];
    let (px, pz) = (6.0_f32, 13.0_f32);
    let eye = Vec3::new(6.0, 4.6, 4.0);
    for (pitch, half) in [18.0_f32, 21.0, 23.0, 24.5, 26.0]
        .into_iter()
        .flat_map(|p| [(p, false), (p, true)])
    {
        // `Graphic.Reflections = 1`, the half-size mirror, and 2, the full one. The switch is
        // process-wide; the other mirror test only reads the picture, at either size.
        sf_render::set_mirror_half(half);
        let mut scene = scene();
        let aim = Vec3::new(6.0, eye.y - 8.0 * pitch.to_radians().tan(), 12.0);
        scene.camera = sf_render::CameraSpec::named(
            "tall pillar",
            Camera::look_at(eye, aim, Vec3::Y).with_clip(0.2, 2_000.0),
        );
        scene.meshes[1] = cube(Vec3::new(px, heights[0], pz), 0.35).into();
        for &h in &heights[1..] {
            scene.meshes.push(cube(Vec3::new(px, h, pz), 0.35).into());
            scene.nodes.push(Node {
                mesh: scene.meshes.len() - 1,
                transform: Mat4::IDENTITY,
                kind: NodeKind::Object,
                label: "red pillar".to_string(),
                skinned: false,
            });
        }
        let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
        renderer.set_clock(Some(0.0));
        let render = |renderer: &mut GpuRenderer| {
            renderer
                .render_offscreen(
                    &context.device,
                    &context.queue,
                    &scene,
                    WIDTH,
                    HEIGHT,
                    format,
                )
                .unwrap()
        };
        renderer.set_reflection_enabled(true);
        let _ = render(&mut renderer);
        let on = render(&mut renderer);
        renderer.set_reflection_enabled(false);
        let off = render(&mut renderer);
        let mut missing = Vec::new();
        for &h in &heights {
            let mirror = Mat4::reflect_y(WATER_LEVEL).transform_point(Vec3::new(px, h, pz));
            let at = project(&scene, mirror);
            assert!(
                at.0 >= 0 && at.1 >= 0 && at.0 < WIDTH as i32 && at.1 < HEIGHT as i32,
                "pitch {pitch}: the mirror of height {h} is off the frame: {at:?}"
            );
            let (best, count, _) = red_gain(&on, &off, at, 5);
            println!(
                "pitch {pitch} half {half} height {h}: mirror at {at:?}, best {best}, {count} px"
            );
            // A missing reflection shows the mirrored sky (red gain about 33 over the sky
            // cube of the mirror-off frame); the pillar itself gains about 80.
            if count < 4 || best < 55 {
                missing.push(h);
            }
        }
        assert!(
            missing.is_empty(),
            "pitch {pitch}, half {half}: the reflection is cut: heights {missing:?} are not mirrored"
        );
    }
    sf_render::set_mirror_half(false);
}

/// looks27b (release blocker): a lake's mirror is not replaced when the fog of war's veil is on.
/// The veil's pass over the mirror is the sea's alone, and the mirror's depth texture stays an
/// attachment only for a lake; with the depth made sampleable for every frame the lake in the game
/// (a scissored mirror) lost its reflection. This frame has the veil published over the whole
/// map, seen everywhere, so the picture is the lake's own: the box must still be mirrored in it.
#[test]
fn a_lake_keeps_its_mirror_under_the_veil() {
    let _render = render_lock();
    let scene = scene();
    let Some(context) = GpuContext::create().unwrap() else {
        println!("skipped: no wgpu adapter on this machine");
        return;
    };
    let format = wgpu::TextureFormat::Rgba8UnormSrgb;
    let mut renderer = GpuRenderer::new(&context, &scene, format).unwrap();
    renderer.set_clock(Some(0.0));
    renderer.set_fog_veil(&sf_render::fogveil::VeilState {
        map: sf_render::fogveil::VeilMap::new(64, vec![0.0; 64 * 64], CELL_SIZE)
            .map(std::sync::Arc::new),
        light: Some(std::sync::Arc::new(vec![0xFF; 64 * 64])),
        look: sf_render::fogveil::Look::Modern,
        shown: true,
    });
    let render = |renderer: &mut GpuRenderer| {
        renderer
            .render_offscreen(
                &context.device,
                &context.queue,
                &scene,
                WIDTH,
                HEIGHT,
                format,
            )
            .unwrap()
    };
    renderer.set_reflection_enabled(true);
    let _ = render(&mut renderer);
    let on = render(&mut renderer);
    let drawn = sf_render::fogveil::stats().drawn;
    let used = renderer.last_stats().reflection_used;
    renderer.set_reflection_enabled(false);
    let off = render(&mut renderer);
    assert!(drawn, "the veil's pass must run in this frame");
    assert_eq!(used, 1, "the mirror pass must run");
    let below = project(
        &scene,
        Mat4::reflect_y(WATER_LEVEL).transform_point(Vec3::new(6.0, 3.4, 10.0)),
    );
    let (best, count, colour) = red_gain(&on, &off, below, 14);
    println!("lake mirror under the veil at {below:?}: best {best}, {count} pixels, {colour:?}");
    assert!(
        count >= 6 && best > 40,
        "the lake's mirror must still show the box under the veil: {count} pixels, best {best}"
    );
}
