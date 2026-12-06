// SPDX-License-Identifier: GPL-3.0-or-later
//! The M1a smoke (`docs/spec/SF2-RENDER.md`, `SF2-RENDER-SMOKE`): the `p301` map's ground is built
//! as a scene, uploaded to the offscreen renderer and read back from the fixed overview camera and
//! from straight above. The pictures go to `target/sf2-render/` for a person to look at; the
//! assertions are numbers: the frame is not uniform, the ground fills the lower half, and the
//! top-down frame agrees with the colour map in the flipped row order and not in the grid's own
//! (over the cells the water pass does not cover). Skips without `SPELLFORCE2_INSTALL` or a
//! graphics adapter.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[path = "common/mod.rs"]
mod common;

use std::path::PathBuf;

use sf2_game::{Product, World};
use sf2_render::{build_scene, MapArt, Sf2Basis, CELL_SIZE};
use sf_render::gpu::{RenderBackend, WgpuBackend};
use sf_render::{
    write_png, Camera, CameraSpec, GpuFrame, Mat4, Material, Mesh, Node, NodeKind, Scene,
    SubMeshRange, Vec3, Vertex,
};

fn luma(p: &[u8]) -> f64 {
    0.2126 * f64::from(p[0]) + 0.7152 * f64::from(p[1]) + 0.0722 * f64::from(p[2])
}

fn pixel(frame: &GpuFrame, x: u32, y: u32) -> &[u8] {
    &frame.rgba8[((y * frame.width + x) * 4) as usize..][..4]
}

fn spread(values: &[f64]) -> f64 {
    let mean = values.iter().sum::<f64>() / values.len() as f64;
    (values.iter().map(|v| (v - mean).powi(2)).sum::<f64>() / values.len() as f64).sqrt()
}

fn correlation(pairs: &[(f64, f64)]) -> f64 {
    let n = pairs.len() as f64;
    let (a, b) = pairs
        .iter()
        .fold((0.0, 0.0), |(a, b), p| (a + p.0, b + p.1));
    let (a, b) = (a / n, b / n);
    let (mut cov, mut va, mut vb) = (0.0, 0.0, 0.0);
    for (x, y) in pairs {
        cov += (x - a) * (y - b);
        va += (x - a) * (x - a);
        vb += (y - b) * (y - b);
    }
    cov / (va.sqrt() * vb.sqrt())
}

/// The real culling pipeline: a back-face-culled triangle wound the SF2 way (stored normal along
/// `(b - a) x (c - a)`, here up) is drawn from above and gone from below, with no index flip.
#[test]
fn the_culling_pipeline_keeps_the_stored_winding() {
    let corners = [[-1.0f32, 0.0, -1.0], [-1.0, 0.0, 2.0], [2.0, 0.0, -1.0]];
    let covered = |eye_y: f32| -> Option<usize> {
        let mut material = Material::flat(None, [1.0, 0.0, 0.0, 1.0]);
        material.cull_back = true;
        material.unlit = true;
        let vertices: Vec<Vertex> = corners
            .iter()
            .map(|p| Vertex {
                position: Sf2Basis::world(*p),
                normal: [0.0, 1.0, 0.0],
                uv: [0.0; 2],
            })
            .collect();
        let mesh = Mesh {
            name: "winding".to_string(),
            vertices,
            indices: vec![0, 1, 2],
            submeshes: vec![SubMeshRange {
                first_index: 0,
                index_count: 3,
                material: 0,
            }],
            skin: None,
        };
        let mut scene = Scene::empty();
        let index = scene.add_model(mesh, vec![material], Vec::new());
        scene.push_node(Node {
            mesh: index,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Object,
            label: "winding".to_string(),
            skinned: false,
        });
        scene.camera = CameraSpec::named(
            "winding",
            Camera::look_at(Vec3::new(0.0, eye_y, -2.0), Vec3::ZERO, Vec3::Y),
        );
        let frame = WgpuBackend::create(&scene)
            .unwrap()?
            .render_offscreen(&scene, 128, 128)
            .unwrap();
        let background = pixel(&frame, 0, 0).to_vec();
        Some(
            frame
                .rgba8
                .chunks(4)
                .filter(|p| p[0] > 100 && p[1] < 60 && *p != background.as_slice())
                .count(),
        )
    };
    let Some(above) = covered(5.0) else {
        eprintln!("skipped: no graphics adapter");
        return;
    };
    let below = covered(-5.0).unwrap();
    eprintln!("winding: {above} pixels from the normal's side, {below} from behind");
    assert!(above > 500, "{above}");
    assert_eq!(below, 0);
}

#[test]
fn the_p301_ground_renders_offscreen() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mount = common::mount(&install);
    let key = common::map_keys(&mount)
        .into_iter()
        .find(|k| k.to_ascii_lowercase().replace('\\', "/").contains("/p301_"))
        .expect("the p301 map");
    let map = sf2_map::Map::parse(&mount.read(&key).unwrap()).unwrap();
    let art = MapArt::from_map(&map).unwrap();
    let world = World::load_bare(&map, Product::Gold).unwrap();
    let mut scene = build_scene(&art, &world).unwrap();
    let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/sf2-render");

    let Some(backend) = WgpuBackend::create(&scene).unwrap() else {
        eprintln!("skipped: no graphics adapter");
        return;
    };
    let overview = backend.render_offscreen(&scene, 1280, 720).unwrap();
    write_png(&out.join("m1a-p301.png"), &overview).unwrap();

    // The top row looks past the map: its first pixel is the background.
    let background = pixel(&overview, 0, 0).to_vec();
    // The map is square in a wide frame, so only the middle half of the lower half is all map.
    let lower = |columns: std::ops::Range<u32>| -> Vec<&[u8]> {
        (360..720)
            .flat_map(|y| columns.clone().map(move |x| (x, y)))
            .map(|(x, y)| pixel(&overview, x, y))
            .collect()
    };
    let share = |pixels: &[&[u8]]| {
        let map = pixels.iter().filter(|p| **p != background.as_slice());
        map.count() as f64 / pixels.len() as f64
    };
    let middle = lower(320..960);
    let covered = share(&middle);
    let deviation = spread(&middle.iter().map(|p| luma(p)).collect::<Vec<_>>());
    eprintln!(
        "{key}: lower middle covered {covered:.3} (whole lower half {:.3}), luma deviation {deviation:.1}",
        share(&lower(0..1280))
    );
    assert!(
        covered > 0.99,
        "the ground covers {covered} of the lower middle"
    );
    assert!(deviation > 8.0, "the frame is nearly uniform: {deviation}");

    // Straight down, `+z` at the top (left-handed: right is then `+x`).
    let (w, d) = (art.ground.width(), art.ground.depth());
    let length = f32::from(w.max(d) - 1) * CELL_SIZE;
    let (_, high) = art.ground.range();
    let centre = Sf2Basis::world_vec([
        f32::from(w - 1) * CELL_SIZE * 0.5,
        0.0,
        f32::from(d - 1) * CELL_SIZE * 0.5,
    ]);
    let height = length * 0.5 / (22.5f32.to_radians()).tan() + high;
    let camera = Camera::look_at(
        centre + Vec3::new(0.0, height, 0.0),
        centre,
        Vec3::new(0.0, 0.0, 1.0),
    )
    .with_clip(1.0, height * 2.0);
    scene.camera = CameraSpec::named("top", camera);
    // The backend takes the scene's camera when it is built.
    drop(backend);
    let backend = WgpuBackend::create(&scene).unwrap().expect("the adapter");
    let top = backend.render_offscreen(&scene, 1024, 1024).unwrap();
    write_png(&out.join("m1a-p301-top.png"), &top).unwrap();

    let view = camera.view_projection(1.0);
    let (mut flipped, mut upright) = (Vec::new(), Vec::new());
    let mut wet = 0usize;
    for cy in (4..d - 5).step_by(5) {
        for cx in (4..w - 5).step_by(5) {
            // The water pass draws a flat blue over its cells, so the colour map is only
            // readable where the map has no water (`SF2-RENDER-WATER`).
            if world.flag_at(u32::from(cx), u32::from(cy)).unwrap_or(0) & 1 != 0 {
                wet += 1;
                continue;
            }
            let x = (f32::from(cx) + 0.5) * CELL_SIZE;
            let z = (f32::from(cy) + 0.5) * CELL_SIZE;
            let y = art.ground.sample(cx, cy).unwrap();
            let [px, py, _, pw] = view.transform_point4(Sf2Basis::world_vec([x, y, z]));
            let sx = ((px / pw) * 0.5 + 0.5) * 1024.0;
            let sy = (0.5 - (py / pw) * 0.5) * 1024.0;
            if !(0.0..1024.0).contains(&sx) || !(0.0..1024.0).contains(&sy) {
                continue;
            }
            let seen = luma(pixel(&top, sx as u32, sy as u32));
            let texel = |row: u16| {
                let t = art.colour.rgba(u32::from(cx), u32::from(row)).unwrap();
                luma(&t)
            };
            flipped.push((seen, texel(d - 1 - cy)));
            upright.push((seen, texel(cy)));
        }
    }
    let (good, bad) = (correlation(&flipped), correlation(&upright));
    eprintln!(
        "{key}: {} dry cells ({wet} water cells skipped), correlation with the flipped colour map \
         {good:.3}, unflipped {bad:.3}",
        flipped.len()
    );
    assert!(flipped.len() > 1000);
    assert!(
        good > 0.7,
        "the drawn ground does not show the colour map: {good}"
    );
    assert!(
        good > bad + 0.3,
        "the row order is not decided: {good} vs {bad}"
    );
}
