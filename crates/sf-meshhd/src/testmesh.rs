// SPDX-License-Identifier: GPL-3.0-or-later
//! Small closed and open test meshes shared by the scheme tests.

#![allow(clippy::indexing_slicing)]

use crate::topology::{CornerMesh, Skin4};

fn build(positions: Vec<[f32; 3]>, faces: Vec<[u32; 3]>) -> CornerMesh {
    let uv = vec![[0.0, 0.0]; faces.len() * 3];
    let skin = vec![Skin4::ZERO; positions.len()];
    CornerMesh::from_parts(positions, skin, faces, uv, false)
}

/// A closed unit cube as 12 triangles, welded.
pub fn cube() -> CornerMesh {
    let corners = vec![
        [0.0, 0.0, 0.0],
        [1.0, 0.0, 0.0],
        [1.0, 1.0, 0.0],
        [0.0, 1.0, 0.0],
        [0.0, 0.0, 1.0],
        [1.0, 0.0, 1.0],
        [1.0, 1.0, 1.0],
        [0.0, 1.0, 1.0],
    ];
    let quads = [
        [0, 3, 2, 1],
        [4, 5, 6, 7],
        [0, 1, 5, 4],
        [2, 3, 7, 6],
        [1, 2, 6, 5],
        [0, 4, 7, 3],
    ];
    let mut faces = Vec::new();
    for [a, b, c, d] in quads {
        faces.push([a, b, c]);
        faces.push([a, c, d]);
    }
    build(corners, faces)
}

/// An open unit square in the z = 0 plane: two triangles, four boundary edges, four corners
/// (a wall plate of a building: the shape whose corners must not round).
pub fn open_square() -> CornerMesh {
    build(
        vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ],
        vec![[0, 1, 2], [0, 2, 3]],
    )
}

/// A closed lat-long unit sphere with one vertex per pole, consistently wound.
pub fn sphere(rings: u32, segments: u32) -> CornerMesh {
    let mut positions = vec![[0.0, 1.0, 0.0]];
    for r in 1..rings {
        let theta = std::f32::consts::PI * r as f32 / rings as f32;
        let (st, ct) = theta.sin_cos();
        for s in 0..segments {
            let phi = 2.0 * std::f32::consts::PI * s as f32 / segments as f32;
            let (sp, cp) = phi.sin_cos();
            positions.push([st * cp, ct, st * sp]);
        }
    }
    positions.push([0.0, -1.0, 0.0]);
    let south = positions.len() as u32 - 1;
    let ring = |r: u32, s: u32| 1 + (r - 1) * segments + (s % segments);
    let mut faces = Vec::new();
    for s in 0..segments {
        faces.push([0, ring(1, s + 1), ring(1, s)]);
        faces.push([south, ring(rings - 1, s), ring(rings - 1, s + 1)]);
    }
    for r in 1..rings - 1 {
        for s in 0..segments {
            let (a, b) = (ring(r, s), ring(r, s + 1));
            let (c, d) = (ring(r + 1, s + 1), ring(r + 1, s));
            faces.push([a, b, c]);
            faces.push([a, c, d]);
        }
    }
    build(positions, faces)
}

/// The enclosed volume of a closed triangle mesh (sum of signed tetrahedra), unsigned.
pub fn volume(mesh: &CornerMesh) -> f32 {
    let mut v = 0.0;
    for f in &mesh.faces {
        let [a, b, c] = f.map(|i| mesh.positions[i as usize]);
        let cross = [
            b[1] * c[2] - b[2] * c[1],
            b[2] * c[0] - b[0] * c[2],
            b[0] * c[1] - b[1] * c[0],
        ];
        v += (a[0] * cross[0] + a[1] * cross[1] + a[2] * cross[2]) / 6.0;
    }
    v.abs()
}

/// An open strip along x (two columns, `0..2`) whose cross-section is a quarter-circle arc
/// (`arc` segments, curved) that runs on into a straight flat wing of three segments: the
/// shape that has curved faces beside flat ones, where adaptive refinement must not crack.
/// The arc ends at `(y, z) = (1, 0)` and the wing runs on down to `(1, -3)`, so every wing
/// vertex lies in the plane `y = 1`.
pub fn half_pipe(arc: u32) -> CornerMesh {
    let mut section: Vec<[f32; 2]> = (0..=arc)
        .map(|k| {
            let t = std::f32::consts::FRAC_PI_2 * (1.0 - k as f32 / arc as f32);
            [t.cos(), t.sin()]
        })
        .collect();
    for z in 1..=3 {
        section.push([1.0, -(z as f32)]);
    }
    let columns = 3u32;
    let mut positions = Vec::new();
    for x in 0..columns {
        for s in &section {
            positions.push([x as f32, s[0], s[1]]);
        }
    }
    let width = section.len() as u32;
    let at = |x: u32, s: u32| x * width + s;
    let mut faces = Vec::new();
    for x in 0..columns - 1 {
        for s in 0..width - 1 {
            let (a, b) = (at(x, s), at(x, s + 1));
            let (c, d) = (at(x + 1, s + 1), at(x + 1, s));
            faces.push([a, b, c]);
            faces.push([a, c, d]);
        }
    }
    build(positions, faces)
}

/// How many (vertex, edge) pairs have a vertex lying inside another face's edge: a T-junction,
/// which shows as a crack. Zero for a watertight refinement.
pub fn t_junctions(mesh: &CornerMesh) -> usize {
    let mut count = 0;
    for f in &mesh.faces {
        for k in 0..3 {
            let (p, q) = (f[k], f[(k + 1) % 3]);
            let (a, b) = (mesh.positions[p as usize], mesh.positions[q as usize]);
            let ab = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let len2 = ab[0] * ab[0] + ab[1] * ab[1] + ab[2] * ab[2];
            if len2 < 1e-12 {
                continue;
            }
            for (vi, v) in mesh.positions.iter().enumerate() {
                if vi as u32 == p || vi as u32 == q {
                    continue;
                }
                let av = [v[0] - a[0], v[1] - a[1], v[2] - a[2]];
                let t = (av[0] * ab[0] + av[1] * ab[1] + av[2] * ab[2]) / len2;
                if t <= 1e-4 || t >= 1.0 - 1e-4 {
                    continue;
                }
                let d = [av[0] - ab[0] * t, av[1] - ab[1] * t, av[2] - ab[2] * t];
                if d[0] * d[0] + d[1] * d[1] + d[2] * d[2] < 1e-10 {
                    count += 1;
                }
            }
        }
    }
    count
}
