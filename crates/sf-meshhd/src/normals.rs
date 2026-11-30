// SPDX-License-Identifier: GPL-3.0-or-later
//! Normal regeneration: one normal per face corner, averaged within a **smooth cluster**
//! (`docs/spec/ASSETS-03-HDMESH.md`, ASSETS-03-6).
//!
//! At each welded vertex the adjacent faces are grouped by walking across **non-sharp** edges
//! (the dihedral angle at or below the split angle); each group's normal is the area-weighted
//! average of its faces. A flat wall therefore gets one normal — not the zero vector a naive
//! average over the six faces of a box corner produces — and a curved body surface is smooth,
//! while a sharp edge keeps its two sides apart.

use std::collections::BTreeMap;

use crate::topology::CornerMesh;

/// The default split angle (degrees): faces meeting at a sharper angle than this keep separate
/// normals.
pub const DEFAULT_SPLIT_ANGLE_DEG: f32 = 60.0;

/// One normal per face corner, `3 * faces.len()` values in face order.
pub fn corner_normals(mesh: &CornerMesh, split_angle_deg: f32) -> Vec<[f32; 3]> {
    let face_count = mesh.faces.len();
    let mut out: Vec<[f32; 3]> = vec![[0.0, 0.0, 1.0]; face_count.saturating_mul(3)];
    if face_count == 0 {
        return out;
    }
    let face_normals: Vec<[f32; 3]> = mesh.faces.iter().map(|f| face_normal(mesh, *f)).collect();
    let cos_thresh = split_angle_deg.to_radians().cos();

    // Edge → faces, and each face's three edge keys.
    let mut edge_faces: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
    let mut face_edges: Vec<[(u32, u32); 3]> = Vec::with_capacity(face_count);
    let mut incident: Vec<Vec<usize>> = vec![Vec::new(); mesh.positions.len()];
    for (fi, f) in mesh.faces.iter().enumerate() {
        let [a, b, c] = *f;
        let keys = [key_of(a, b), key_of(b, c), key_of(c, a)];
        for key in keys {
            edge_faces.entry(key).or_default().push(fi);
        }
        for v in [a, b, c] {
            if let Some(list) = incident.get_mut(v as usize) {
                list.push(fi);
            }
        }
        face_edges.push(keys);
    }

    for (v, faces_v) in incident.iter().enumerate() {
        if faces_v.is_empty() {
            continue;
        }
        let mut comp: Vec<usize> = vec![usize::MAX; faces_v.len()];
        let mut sums: Vec<[f32; 3]> = Vec::new();
        for start in 0..faces_v.len() {
            if comp.get(start).copied() != Some(usize::MAX) {
                continue;
            }
            let cid = sums.len();
            let mut sum = [0.0f32; 3];
            let mut stack = vec![start];
            if let Some(slot) = comp.get_mut(start) {
                *slot = cid;
            }
            while let Some(cur) = stack.pop() {
                let Some(&face) = faces_v.get(cur) else {
                    continue;
                };
                if let Some(n) = face_normals.get(face) {
                    sum[0] += n[0];
                    sum[1] += n[1];
                    sum[2] += n[2];
                }
                let Some(keys) = face_edges.get(face) else {
                    continue;
                };
                for key in keys {
                    if key.0 != v as u32 && key.1 != v as u32 {
                        continue;
                    }
                    if !edge_is_smooth(key, &edge_faces, &face_normals, face, cos_thresh) {
                        continue;
                    }
                    let Some(neighbours) = edge_faces.get(key) else {
                        continue;
                    };
                    for &other in neighbours {
                        if other == face {
                            continue;
                        }
                        if let Some(pos) = faces_v.iter().position(|&f| f == other) {
                            if comp.get(pos).copied() == Some(usize::MAX) {
                                if let Some(slot) = comp.get_mut(pos) {
                                    *slot = cid;
                                }
                                stack.push(pos);
                            }
                        }
                    }
                }
            }
            sums.push(sum);
        }
        for (i, &face) in faces_v.iter().enumerate() {
            let normal = comp
                .get(i)
                .and_then(|&c| sums.get(c))
                .map(|s| normalise(*s))
                .unwrap_or([0.0, 0.0, 1.0]);
            if let Some(f) = mesh.faces.get(face) {
                if let Some(corner) = f.iter().position(|&x| x as usize == v) {
                    if let Some(slot) = out.get_mut(face.saturating_mul(3).saturating_add(corner)) {
                        *slot = normal;
                    }
                }
            }
        }
    }
    out
}

fn edge_is_smooth(
    key: &(u32, u32),
    edge_faces: &BTreeMap<(u32, u32), Vec<usize>>,
    normals: &[[f32; 3]],
    from: usize,
    cos_thresh: f32,
) -> bool {
    let Some(faces) = edge_faces.get(key) else {
        return false;
    };
    if faces.len() != 2 {
        return false;
    }
    let other = faces.iter().copied().find(|&f| f != from);
    let (Some(n0), Some(n1)) = (normals.get(from), other.and_then(|o| normals.get(o))) else {
        return false;
    };
    let (l0, l1) = (len3(*n0), len3(*n1));
    if l0 <= 1e-12 || l1 <= 1e-12 {
        return false;
    }
    let dot = (dot3(*n0, *n1) / (l0 * l1)).clamp(-1.0, 1.0);
    dot >= cos_thresh
}

fn normalise(v: [f32; 3]) -> [f32; 3] {
    let l = len3(v);
    if l <= 1e-12 {
        [0.0, 0.0, 1.0]
    } else {
        [v[0] / l, v[1] / l, v[2] / l]
    }
}

fn key_of(a: u32, b: u32) -> (u32, u32) {
    if a < b {
        (a, b)
    } else {
        (b, a)
    }
}

fn face_normal(mesh: &CornerMesh, f: [u32; 3]) -> [f32; 3] {
    let [a, b, c] = f;
    let (Some(pa), Some(pb), Some(pc)) = (
        mesh.positions.get(a as usize),
        mesh.positions.get(b as usize),
        mesh.positions.get(c as usize),
    ) else {
        return [0.0; 3];
    };
    cross3(sub3(*pb, *pa), sub3(*pc, *pa))
}

fn sub3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn cross3(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [
        a[1] * b[2] - a[2] * b[1],
        a[2] * b[0] - a[0] * b[2],
        a[0] * b[1] - a[1] * b[0],
    ]
}

fn dot3(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
}

fn len3(a: [f32; 3]) -> f32 {
    dot3(a, a).sqrt()
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::indexing_slicing,
        clippy::expect_used,
        clippy::unwrap_used,
        clippy::panic
    )]

    use super::*;
    use crate::topology::{CornerMesh, Skin4};

    #[test]
    fn a_flat_quad_has_one_normal_per_shared_vertex() {
        // Two coplanar triangles sharing edge (1,2): the shared corners must agree.
        let positions = vec![
            [0.0, 0.0, 0.0],
            [1.0, 0.0, 0.0],
            [1.0, 1.0, 0.0],
            [0.0, 1.0, 0.0],
        ];
        let faces = vec![[0, 1, 2], [0, 2, 3]];
        let uv = vec![[0.0, 0.0]; 6];
        let mesh = CornerMesh::from_parts(positions, vec![Skin4::ZERO; 4], faces, uv, false);
        let n = corner_normals(&mesh, 60.0);
        // Face 0's corner at vertex 2 and face 1's corner at vertex 2 are the same normal.
        let a = n.get(2).copied().unwrap_or_default();
        let b = n.get(4).copied().unwrap_or_default();
        assert_eq!(a, b);
        assert!((a[2].abs() - 1.0).abs() < 1e-4, "normal {a:?}");
    }

    #[test]
    fn a_box_corner_keeps_three_normals() {
        let mesh = cube();
        let n = corner_normals(&mesh, 60.0);
        // Vertex 0 is a corner of three planes; its corners must carry exactly three distinct
        // normals (the two triangles of one plane share theirs).
        let mut distinct: std::collections::BTreeSet<[i32; 3]> = std::collections::BTreeSet::new();
        for (fi, f) in mesh.faces.iter().enumerate() {
            if let Some(corner) = f.iter().position(|&x| x == 0) {
                if let Some(v) = n.get(fi * 3 + corner) {
                    distinct.insert([
                        (v[0] * 1000.0).round() as i32,
                        (v[1] * 1000.0).round() as i32,
                        (v[2] * 1000.0).round() as i32,
                    ]);
                }
            }
        }
        assert_eq!(
            distinct.len(),
            3,
            "a box corner has three normals: {distinct:?}"
        );
    }

    fn cube() -> CornerMesh {
        let corners = [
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
        for q in quads {
            let [a, b, c, d] = q;
            faces.push([a, b, c]);
            faces.push([a, c, d]);
        }
        let uv = vec![[0.0, 0.0]; faces.len() * 3];
        CornerMesh::from_parts(corners.to_vec(), vec![Skin4::ZERO; 8], faces, uv, false)
    }
}
