// SPDX-License-Identifier: GPL-3.0-or-later
//! Do the HD refiner's building walls smear their texture (RND-14, "walls can show streaks")?
//! A textured streak is a large triangle whose texture mapping is nearly one-dimensional: one
//! row of texels stretched across the surface. For every `building_*.msb` this adds up the area
//! of such triangles (the mapping's two stretches differ more than `RATIO` times, the triangle
//! larger than `AREA`) in the shipped mesh and in the refined one, and prints the models whose
//! refined mesh smears more.
//!
//! `smear_census <mesh dir>`. A tool, not a gate.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_meshhd::{build, Category, CornerMesh, HdOptions, DEFAULT_WELD_EPSILON};

const AREA: f32 = 0.05;
const RATIO: f32 = 40.0;

/// The triangle's area when its texture mapping smears it, else 0.
fn smear(p: [[f32; 3]; 3], uv: [[f32; 2]; 3]) -> f32 {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (e1, e2) = (sub(p[1], p[0]), sub(p[2], p[0]));
    let (a, b, c) = (dot(e1, e1), dot(e1, e2), dot(e2, e2));
    let area = 0.5 * (a * c - b * b).max(0.0).sqrt();
    if area < AREA {
        return 0.0;
    }
    // The surface in its own plane: e1 along x, e2 in (x, y).
    let x1 = a.sqrt();
    let x2 = b / x1;
    let y2 = (c - x2 * x2).max(0.0).sqrt();
    // d(uv)/d(surface) = D * P^-1.
    let d = [
        [uv[1][0] - uv[0][0], uv[2][0] - uv[0][0]],
        [uv[1][1] - uv[0][1], uv[2][1] - uv[0][1]],
    ];
    let inv = [[1.0 / x1, -x2 / (x1 * y2)], [0.0, 1.0 / y2]];
    let m = [0, 1].map(|r| [0, 1].map(|k| d[r][0] * inv[0][k] + d[r][1] * inv[1][k]));
    // The singular values of the 2 x 2 mapping.
    let s: f32 = m.iter().flatten().map(|v| v * v).sum();
    let det = (m[0][0] * m[1][1] - m[0][1] * m[1][0]).abs();
    let root = (s * s - 4.0 * det * det).max(0.0).sqrt();
    let (hi, lo) = (
        ((s + root) / 2.0).sqrt(),
        ((s - root).max(0.0) / 2.0).sqrt(),
    );
    if hi > 1e-6 && (lo <= 1e-9 || hi / lo > RATIO) {
        area
    } else {
        0.0
    }
}

fn main() {
    let dir = std::env::args().nth(1).expect("mesh dir");
    let mut names: Vec<_> = std::fs::read_dir(&dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| {
            p.file_name().is_some_and(|n| {
                let n = n.to_string_lossy();
                n.starts_with("building_") && n.ends_with(".msb")
            })
        })
        .collect();
    names.sort();
    let (mut models, mut source_total, mut hd_total, mut worse) = (0, 0.0f32, 0.0f32, Vec::new());
    for path in names {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Ok(doc) = sf_assets::MsbDocument::parse(&bytes) else {
            continue;
        };
        let stem = path.file_stem().unwrap().to_string_lossy().into_owned();
        let mut source = 0.0;
        for sm in &doc.submeshes {
            let welded = CornerMesh::from_submesh(sm, None, DEFAULT_WELD_EPSILON);
            for (f, face) in welded.faces.iter().enumerate() {
                source += smear(
                    face.map(|i| welded.positions[i as usize]),
                    [0, 1, 2].map(|c| welded.corner_uv(f, c)),
                );
            }
        }
        let (hd, _) = build(
            &doc,
            None,
            None,
            Category::of_name(&stem),
            &HdOptions::default(),
        );
        let mut refined = 0.0;
        for sm in &hd.submeshes {
            for tri in sm.indices.as_chunks::<3>().0 {
                let v = [0, 1, 2].map(|k| sm.vertices[tri[k] as usize]);
                refined += smear(v.map(|v| v.position), v.map(|v| v.uv));
            }
        }
        models += 1;
        source_total += source;
        hd_total += refined;
        if refined > source * 1.1 + 0.2 {
            worse.push((refined - source, stem, source, refined));
        }
    }
    worse.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (_, stem, source, refined) in worse.iter().take(25) {
        println!("{stem}: smeared area shipped {source:.2}, refined {refined:.2}");
    }
    println!(
        "{models} building meshes: smeared area shipped {source_total:.1}, refined {hd_total:.1}; \
         {} models smear more refined",
        worse.len()
    );
}
