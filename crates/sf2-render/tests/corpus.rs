// SPDX-License-Identifier: GPL-3.0-or-later
//! Every Gold map builds a scene (`docs/spec/SF2-RENDER.md`): the vertex and triangle counts of the
//! padded grid, bounds inside the map, finite numbers, the flipped colour map at the grid's corners,
//! and the map's own objects standing on the drawn ground at the positions [`Sf2Basis`] converts -
//! with the mirrored and swapped frames as controls that do not fit. Without `SPELLFORCE2_INSTALL`
//! it reports that it skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[path = "common/mod.rs"]
mod common;

use sf2_game::{Product, World};
use sf2_render::{build_scene, MapArt, Sf2Basis, CELL_SIZE};
use sf_render::Mesh;

/// The drawn height under `(x, z)`, `None` off the drawn cells.
fn drawn(mesh: &Mesh, width: u16, depth: u16, x: f32, z: f32) -> Option<f32> {
    let (cx, cz) = ((x / CELL_SIZE).floor(), (z / CELL_SIZE).floor());
    if cx < 0.0 || cz < 0.0 || cx >= f32::from(width - 1) || cz >= f32::from(depth - 1) {
        return None;
    }
    let first = (cz as usize * (usize::from(width) - 1) + cx as usize) * 6;
    let mut best: Option<(f32, f32)> = None;
    for tri in mesh.indices.get(first..first + 6)?.chunks(3) {
        let p: Vec<[f32; 3]> = tri
            .iter()
            .map(|i| mesh.vertices[*i as usize].position)
            .collect();
        let det =
            (p[1][2] - p[2][2]) * (p[0][0] - p[2][0]) + (p[2][0] - p[1][0]) * (p[0][2] - p[2][2]);
        let a = ((p[1][2] - p[2][2]) * (x - p[2][0]) + (p[2][0] - p[1][0]) * (z - p[2][2])) / det;
        let b = ((p[2][2] - p[0][2]) * (x - p[2][0]) + (p[0][0] - p[2][0]) * (z - p[2][2])) / det;
        let c = 1.0 - a - b;
        let inside = a.min(b).min(c);
        let h = a * p[0][1] + b * p[1][1] + c * p[2][1];
        if best.is_none_or(|(was, _)| inside > was) {
            best = Some((inside, h));
        }
    }
    best.map(|(_, h)| h)
}

#[derive(Default)]
struct Fit {
    tested: usize,
    close: usize,
}

impl Fit {
    fn add(&mut self, predicted: Option<f32>, offset: f32, y: f32) {
        if let Some(ground) = predicted {
            self.tested += 1;
            // The engine keeps `y` at 0 when the ground plus the offset is not above 0.
            if ((ground + offset).max(0.0) - y).abs() <= 0.01 {
                self.close += 1;
            }
        }
    }

    fn share(&self) -> f64 {
        self.close as f64 / self.tested.max(1) as f64
    }
}

#[test]
fn every_gold_map_builds_a_ground_scene() {
    let Some(install) = common::install() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let mount = common::mount(&install);
    let keys = common::map_keys(&mount);
    assert_eq!(keys.len(), 112, "the corpus has 112 distinct maps");

    let mut non_square = 0usize;
    let mut vertices = 0u64;
    let mut triangles = 0u64;
    let (mut identity, mut swapped, mut mirrored) =
        (Fit::default(), Fit::default(), Fit::default());
    for key in &keys {
        let image = mount.read(key).unwrap_or_else(|e| panic!("{key}: {e}"));
        let map = sf2_map::Map::parse(&image).unwrap_or_else(|e| panic!("{key}: {e}"));
        let art = MapArt::from_map(&map).unwrap_or_else(|e| panic!("{key}: {e}"));
        let world = World::load_bare(&map, Product::Gold).unwrap_or_else(|e| panic!("{key}: {e}"));
        let scene = build_scene(&art, &world).unwrap_or_else(|e| panic!("{key}: {e}"));

        let (w, d) = (art.ground.width(), art.ground.depth());
        let side = usize::from(w.max(d));
        non_square += usize::from(w != d);
        // The ground is the scene's first node; the water pass (when the map has water cells)
        // adds a second one.
        assert!(scene.node_count() >= 1, "{key}");
        assert_eq!(scene.nodes[0].kind, sf_render::NodeKind::Terrain, "{key}");
        let mesh = scene.mesh(0).unwrap();
        assert_eq!(mesh.vertices.len(), side * side, "{key}");
        assert_eq!(
            mesh.indices.len(),
            (usize::from(w) - 1) * (usize::from(d) - 1) * 6,
            "{key}"
        );
        assert!(mesh.vertices.iter().all(|v| v
            .position
            .iter()
            .chain(&v.normal)
            .chain(&v.uv)
            .all(|f| f.is_finite())));
        vertices += mesh.vertices.len() as u64;
        triangles += mesh.indices.len() as u64 / 3;

        // The drawn triangles span the real map and the height range.
        let (low, high) = art.ground.range();
        let (mut min, mut max) = ([f32::MAX; 3], [f32::MIN; 3]);
        for i in &mesh.indices {
            let p = mesh.vertices[*i as usize].position;
            for k in 0..3 {
                min[k] = min[k].min(p[k]);
                max[k] = max[k].max(p[k]);
            }
        }
        assert_eq!((min[0], min[2]), (0.0, 0.0), "{key}");
        assert!(
            (max[0] - f32::from(w - 1) * CELL_SIZE).abs() < 0.01,
            "{key}"
        );
        assert!(
            (max[2] - f32::from(d - 1) * CELL_SIZE).abs() < 0.01,
            "{key}"
        );
        assert!(min[1] >= low - 1e-3 && max[1] <= high + 1e-3, "{key}");

        // The colour map: the centre of a corner cell samples texel (x, depth - 1 - y).
        let texture = &scene.textures[0];
        assert_eq!(
            (texture.width, texture.height),
            (u32::from(w), u32::from(d)),
            "{key}"
        );
        let rgba = texture.rgba8().unwrap();
        for (x, y) in [(0u16, 0u16), (w - 2, 0), (0, d - 2)] {
            let mut centre = [0.0f32; 2];
            for (dx, dy) in [(0u16, 0u16), (1, 0), (0, 1), (1, 1)] {
                let uv = mesh.vertices[usize::from(y + dy) * side + usize::from(x + dx)].uv;
                centre = [centre[0] + uv[0] / 4.0, centre[1] + uv[1] / 4.0];
            }
            let tx = (centre[0] * f32::from(w)) as usize;
            let ty = (centre[1] * f32::from(d)) as usize;
            assert_eq!((tx, ty), (usize::from(x), usize::from(d - 1 - y)), "{key}");
            let got = &rgba[(ty * usize::from(w) + tx) * 4..][..4];
            let want = art.colour.rgba(u32::from(x), u32::from(d - 1 - y)).unwrap();
            assert_eq!(got, [want[0], want[1], want[2], 255], "{key}");
        }

        // The basis proof: the map's own objects stand on the drawn ground.
        let Some(chunk) = map.chunk(1001) else {
            continue;
        };
        let objects = sf2_map::Objects::parse(chunk.raw()).unwrap();
        let far = [f32::from(w - 1) * CELL_SIZE, f32::from(d - 1) * CELL_SIZE];
        let mut here = Fit::default();
        for object in objects.objects() {
            let [x, y, z] = Sf2Basis::world(object.positioned().position());
            let offset = object.values()[0];
            here.add(drawn(mesh, w, d, x, z), offset, y);
            swapped.add(drawn(mesh, w, d, z, x), offset, y);
            mirrored.add(drawn(mesh, w, d, x, far[1] - z), offset, y);
        }
        if key.to_ascii_lowercase().contains("p301") {
            assert!(here.tested > 100, "{key}: {} objects", here.tested);
            assert!(here.share() > 0.999, "{key}: {}", here.share());
            eprintln!(
                "{key}: {} of {} objects on the drawn ground",
                here.close, here.tested
            );
        }
        identity.tested += here.tested;
        identity.close += here.close;
    }
    eprintln!(
        "{} maps ({non_square} non-square), {vertices} vertices, {triangles} triangles; objects on \
         the drawn ground: {}/{} (swapped frame {}/{}, mirrored frame {}/{})",
        keys.len(),
        identity.close,
        identity.tested,
        swapped.close,
        swapped.tested,
        mirrored.close,
        mirrored.tested
    );
    assert_eq!(non_square, 6);
    assert!(identity.share() > 0.9999, "{}", identity.share());
    assert!(swapped.share() < 0.2, "{}", swapped.share());
    assert!(mirrored.share() < 0.2, "{}", mirrored.share());
}
