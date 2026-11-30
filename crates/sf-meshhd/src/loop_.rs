// SPDX-License-Identifier: GPL-3.0-or-later
//! Loop subdivision with crease rules (`docs/spec/ASSETS-03-HDMESH.md`, ASSETS-03-3).
//!
//! The source is a triangle mesh, so the scheme is **Loop** (triangle-native; no triangle→quad
//! conversion). An edge is **sharp** when it is a boundary, is non-manifold, or its dihedral
//! angle exceeds the category's crease angle; a sharp edge and its endpoints use the crease
//! stencils, so a closed box is reproduced exactly — flat and straight. Smooth vertices use the
//! standard Loop rule. There is no global volume scaling (ASSETS-03-1(2)).
//!
//! UVs subdivide **linearly, per face** (ASSETS-03-4): an edge midpoint takes the average of the
//! two corner UVs, the inner triangle the three midpoints. A texture seam therefore stays a seam
//! without creasing the geometry.
//!
//! Skin influences ride the **same** stencils as the positions (ASSETS-03-5).

use std::collections::BTreeMap;

use crate::topology::{blend_influences, CornerMesh, Skin4};

/// How far and how sharply to subdivide one mesh.
#[derive(Clone, Copy, Debug)]
pub struct SubdivOptions {
    /// How many Loop levels to apply (0 = the source topology unchanged).
    pub levels: u32,
    /// Edges whose dihedral angle exceeds this (degrees) are sharp, as are boundaries.
    pub crease_angle_deg: f32,
    /// The smoothing strength of the **smooth** stencils, `0..=1` (ours). `1.0` is the standard
    /// Loop scheme (the curved surfaces round, the limit surface contracts a little); `0.0` is
    /// linear (midpoint) subdivision, which keeps every vertex on the source faces — no shrink at
    /// all, but nothing rounds either. Sharp/crease/corner stencils are exact at any value, so a
    /// house is straight whatever the setting.
    pub smooth: f32,
}

impl Default for SubdivOptions {
    fn default() -> Self {
        SubdivOptions {
            levels: 1,
            crease_angle_deg: 30.0,
            smooth: 1.0,
        }
    }
}

/// Apply `opts.levels` Loop levels to `mesh`.
pub fn subdivide(mesh: &CornerMesh, opts: &SubdivOptions) -> CornerMesh {
    let mut current = mesh.clone();
    for _ in 0..opts.levels {
        if current.faces.is_empty() {
            break;
        }
        current = subdivide_once(&current, opts.crease_angle_deg, opts.smooth);
    }
    current
}

/// One undirected edge, its adjacent faces and each face's opposite vertex.
struct Edge {
    a: u32,
    b: u32,
    /// `(face index, opposite vertex)` per adjacent face.
    faces: Vec<(usize, u32)>,
}

impl Edge {
    fn other(&self, v: u32) -> u32 {
        if v == self.a {
            self.b
        } else {
            self.a
        }
    }
}

/// One Loop level.
fn subdivide_once(mesh: &CornerMesh, crease_angle_deg: f32, smooth: f32) -> CornerMesh {
    let smooth = if smooth.is_finite() {
        smooth.clamp(0.0, 1.0)
    } else {
        1.0
    };
    let n_old = mesh.positions.len();
    let face_normals: Vec<[f32; 3]> = mesh.faces.iter().map(|f| face_normal(mesh, *f)).collect();

    // Build the edge map and each vertex's incident edges.
    let mut edges: Vec<Edge> = Vec::new();
    let mut edge_index: BTreeMap<(u32, u32), usize> = BTreeMap::new();
    let mut incident: Vec<Vec<usize>> = vec![Vec::new(); n_old];
    for (fi, f) in mesh.faces.iter().enumerate() {
        let [a, b, c] = *f;
        for (x, y, opp) in [(a, b, c), (b, c, a), (c, a, b)] {
            let key = if x < y { (x, y) } else { (y, x) };
            let idx = match edge_index.get(&key).copied() {
                Some(i) => i,
                None => {
                    let i = edges.len();
                    edges.push(Edge {
                        a: key.0,
                        b: key.1,
                        faces: Vec::new(),
                    });
                    edge_index.insert(key, i);
                    if let Some(list) = incident.get_mut(key.0 as usize) {
                        list.push(i);
                    }
                    if let Some(list) = incident.get_mut(key.1 as usize) {
                        list.push(i);
                    }
                    i
                }
            };
            if let Some(e) = edges.get_mut(idx) {
                e.faces.push((fi, opp));
            }
        }
    }

    let cos_thresh = crease_angle_deg.to_radians().cos();
    let cos_flat = FLAT_DEG.to_radians().cos();
    let sharp: Vec<bool> = edges
        .iter()
        .map(|e| edge_is_sharp(e, &face_normals, cos_thresh))
        .collect();

    // Adaptive refinement (ASSETS-03-3c): a vertex is *curved* when a smooth edge that is not
    // flat meets it. Only faces that touch a curved vertex are split; flat cards, plates and
    // walls keep their source triangles (a split gains nothing on a plane), and a vertex that
    // is not curved stays exactly where it is, so a planar region never moves or bends.
    let mut curved = vec![false; n_old];
    let mut flat_edge = vec![false; edges.len()];
    for (ei, e) in edges.iter().enumerate() {
        let smooth_edge = e.faces.len() == 2 && !sharp.get(ei).copied().unwrap_or(true);
        if !smooth_edge {
            continue;
        }
        if edge_is_sharp(e, &face_normals, cos_flat) {
            for v in [e.a, e.b] {
                if let Some(c) = curved.get_mut(v as usize) {
                    *c = true;
                }
            }
        } else if let Some(f) = flat_edge.get_mut(ei) {
            *f = true;
        }
    }
    // A vertex on a boundary or a non-manifold edge belongs to an open sheet (a leaf card, a
    // wall plate, a banner): sheets are modelled flat on purpose and rounding them only changes
    // their outline, so they are never curved.
    for e in edges.iter().filter(|e| e.faces.len() != 2) {
        for v in [e.a, e.b] {
            if let Some(c) = curved.get_mut(v as usize) {
                *c = false;
            }
        }
    }
    let is_curved = |v: u32| curved.get(v as usize).copied().unwrap_or(false);
    let marked: Vec<bool> = mesh
        .faces
        .iter()
        .map(|f| f.iter().any(|&v| is_curved(v)))
        .collect();
    let split: Vec<bool> = edges
        .iter()
        .map(|e| {
            e.faces
                .iter()
                .any(|(fi, _)| marked.get(*fi).copied().unwrap_or(false))
        })
        .collect();

    // One stencil per new vertex: the old vertices first (a flat vertex stays put), then one per
    // split edge.
    let mut stencils: Vec<Vec<(u32, f32)>> = Vec::with_capacity(n_old);
    for v in 0..n_old as u32 {
        stencils.push(if is_curved(v) {
            vertex_stencil(
                v,
                &mesh.positions,
                &incident,
                &edges,
                &sharp,
                smooth,
                cos_thresh,
            )
        } else {
            vec![(v, 1.0)]
        });
    }
    let mut edge_vertex: Vec<Option<u32>> = vec![None; edges.len()];
    for (ei, e) in edges.iter().enumerate() {
        if !split.get(ei).copied().unwrap_or(false) {
            continue;
        }
        let stencil = match e.faces.as_slice() {
            [(_f0, o0), (_f1, o1)]
                if !sharp.get(ei).copied().unwrap_or(true)
                    && (is_curved(e.a) || is_curved(e.b)) =>
            {
                // The smooth edge stencil, blended toward the midpoint by `smooth`.
                let mid = 0.5 * (1.0 - smooth);
                let end = 0.375 * smooth;
                let opp = 0.125 * smooth;
                vec![(e.a, mid + end), (e.b, mid + end), (*o0, opp), (*o1, opp)]
            }
            _ => vec![(e.a, 0.5), (e.b, 0.5)],
        };
        if let Some(slot) = edge_vertex.get_mut(ei) {
            *slot = Some(u32::try_from(stencils.len()).unwrap_or(u32::MAX));
        }
        stencils.push(stencil);
    }

    // Apply the stencils to the positions and the skin.
    let mut positions: Vec<[f32; 3]> = Vec::with_capacity(stencils.len());
    let mut skin: Vec<Skin4> = Vec::with_capacity(stencils.len());
    for stencil in &stencils {
        let mut p = [0.0f32; 3];
        let mut terms: Vec<(Skin4, f32)> = Vec::with_capacity(stencil.len());
        for &(vi, w) in stencil {
            if let Some(pos) = mesh.positions.get(vi as usize) {
                p[0] += pos[0] * w;
                p[1] += pos[1] * w;
                p[2] += pos[2] * w;
            }
            if let Some(sk) = mesh.skin.get(vi as usize) {
                terms.push((*sk, w));
            }
        }
        positions.push(p);
        skin.push(if mesh.has_skin {
            blend_influences(&terms)
        } else {
            Skin4::ZERO
        });
    }

    // Every face, split by the edges that were split (none: kept; one: two triangles; two:
    // three; all three: four), carrying the corner UVs and the source normals (ASSETS-03-4, 3c).
    let has_normals = mesh.normals.len() == mesh.faces.len().saturating_mul(3);
    let mut faces: Vec<[u32; 3]> = Vec::with_capacity(mesh.faces.len().saturating_mul(2));
    let mut uv: Vec<[f32; 2]> = Vec::with_capacity(mesh.faces.len().saturating_mul(6));
    let mut normals: Vec<[f32; 3]> = Vec::new();
    for (fi, f) in mesh.faces.iter().enumerate() {
        let corners: [Corner; 3] = std::array::from_fn(|k| Corner {
            v: f.get(k).copied().unwrap_or(0),
            uv: mesh.corner_uv(fi, k),
            n: if has_normals {
                mesh.normals.get(fi * 3 + k).copied().unwrap_or([0.0; 3])
            } else {
                [0.0; 3]
            },
        });
        let mids: [Option<Corner>; 3] = std::array::from_fn(|k| {
            let [x, y, _] = rot3(corners, k);
            let ei = edge_index.get(&key_of(x.v, y.v)).copied()?;
            let v = edge_vertex.get(ei).copied().flatten()?;
            Some(Corner {
                v,
                uv: mid(x.uv, y.uv),
                n: mid_normal(x.n, y.n),
            })
        });
        for tri in split_face(corners, mids) {
            faces.push(tri.map(|c| c.v));
            uv.extend(tri.iter().map(|c| c.uv));
            if has_normals {
                normals.extend(tri.iter().map(|c| c.n));
            }
        }
    }

    let mut out = CornerMesh::from_parts(positions, skin, faces, uv, mesh.has_skin);
    if has_normals {
        out.normals = normals;
    }
    out
}

/// The stencil one original vertex gets: a corner is fixed, a crease point follows the crease
/// curve, a smooth point the Loop rule (blended toward "stay put" by `smooth`).
///
/// A vertex on exactly two sharp edges is a crease point only when the crease runs on through
/// it — the two edges turn by no more than the crease angle. Where they turn more (the corner of
/// an open wall plate, two boundary edges at 90°) it is a **corner** and stays fixed: the crease
/// rule there would round the plate's corner off and pull the wall in, the "bent house" of the
/// Blender pipeline, whose `PRESERVE_CORNERS` only pins boundary vertices with two edges in all.
fn vertex_stencil(
    v: u32,
    positions: &[[f32; 3]],
    incident: &[Vec<usize>],
    edges: &[Edge],
    sharp: &[bool],
    smooth: f32,
    cos_crease: f32,
) -> Vec<(u32, f32)> {
    let Some(list) = incident.get(v as usize) else {
        return vec![(v, 1.0)];
    };
    if list.is_empty() {
        return vec![(v, 1.0)];
    }
    let sharp_edges: Vec<usize> = list
        .iter()
        .copied()
        .filter(|ei| sharp.get(*ei).copied().unwrap_or(false))
        .collect();
    match sharp_edges.len() {
        // A corner (three or more sharp edges) is fixed.
        3.. => vec![(v, 1.0)],
        // A crease (or boundary) point follows the crease curve.
        2 => {
            let n0 = sharp_edges
                .first()
                .and_then(|i| edges.get(*i))
                .map(|e| e.other(v))
                .unwrap_or(v);
            let n1 = sharp_edges
                .get(1)
                .and_then(|i| edges.get(*i))
                .map(|e| e.other(v))
                .unwrap_or(v);
            let at = |i: u32| positions.get(i as usize).copied().unwrap_or([0.0; 3]);
            let (d0, d1) = (sub3(at(n0), at(v)), sub3(at(n1), at(v)));
            let (l0, l1) = (len3(d0), len3(d1));
            // The turn at v: a straight crease has d0 = -d1 (cosine -1).
            let straight = l0 > 1e-12 && l1 > 1e-12 && -dot3(d0, d1) / (l0 * l1) >= cos_crease;
            if !straight {
                return vec![(v, 1.0)];
            }
            vec![(v, 0.75), (n0, 0.125), (n1, 0.125)]
        }
        // A smooth point: the Loop rule, with the effective `beta` scaled by `smooth` (0 keeps
        // the vertex where it is — linear subdivision).
        _ => {
            let n = list.len() as f32;
            if n < 3.0 {
                return vec![(v, 1.0)];
            }
            let beta = (1.0 / n)
                * (5.0 / 8.0 - (3.0 / 8.0 + 0.25 * (2.0 * std::f32::consts::PI / n).cos()).powi(2));
            let b = beta * smooth;
            let mut stencil = vec![(v, 1.0 - n * b)];
            for &ei in list {
                if let Some(e) = edges.get(ei) {
                    stencil.push((e.other(v), b));
                }
            }
            stencil
        }
    }
}

/// Whether an edge is sharp: a boundary or non-manifold edge, or an interior edge whose dihedral
/// angle exceeds the threshold.
fn edge_is_sharp(e: &Edge, normals: &[[f32; 3]], cos_thresh: f32) -> bool {
    match e.faces.as_slice() {
        [(f0, _)] => {
            let _ = f0;
            true
        }
        [(f0, _), (f1, _)] => {
            let (Some(n0), Some(n1)) = (normals.get(*f0), normals.get(*f1)) else {
                return true;
            };
            let (l0, l1) = (len3(*n0), len3(*n1));
            if l0 <= 1e-12 || l1 <= 1e-12 {
                return true;
            }
            let dot = (dot3(*n0, *n1) / (l0 * l1)).clamp(-1.0, 1.0);
            dot < cos_thresh
        }
        _ => true,
    }
}

/// Edges whose dihedral angle is below this (degrees) are flat: no curvature to refine.
pub const FLAT_DEG: f32 = 2.0;

/// One face corner during a split: the welded vertex, the UV and the source normal.
#[derive(Clone, Copy)]
struct Corner {
    v: u32,
    uv: [f32; 2],
    n: [f32; 3],
}

/// The normalised average of two source normals (zero when either has none).
fn mid_normal(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    let s = [a[0] + b[0], a[1] + b[1], a[2] + b[2]];
    let l = len3(s);
    if l > 1e-9 && l.is_finite() {
        [s[0] / l, s[1] / l, s[2] / l]
    } else {
        a
    }
}

/// Split one triangle by the midpoints of the edges (`k` runs corner `k` to corner `k + 1`) that
/// were split, keeping the winding. No two neighbours disagree on a shared edge, so the result
/// has no T-junctions.
fn split_face(c: [Corner; 3], m: [Option<Corner>; 3]) -> Vec<[Corner; 3]> {
    let count = m.iter().flatten().count();
    match count {
        0 => vec![c],
        3 => {
            let [m0, m1, m2] = m;
            let (Some(m0), Some(m1), Some(m2)) = (m0, m1, m2) else {
                return vec![c];
            };
            let [c0, c1, c2] = c;
            vec![[c0, m0, m2], [c1, m1, m0], [c2, m2, m1], [m0, m1, m2]]
        }
        1 => {
            // The one split edge k runs corner k to corner k + 1; the apex is corner k + 2.
            let k = m.iter().position(Option::is_some).unwrap_or(0);
            let [p, q, r] = rot3(c, k);
            let [mid, _, _] = rot3(m, k);
            let Some(mid) = mid else { return vec![c] };
            vec![[p, mid, r], [mid, q, r]]
        }
        _ => {
            // Two splits: rotate so the unsplit edge is the last one (corner 2 to corner 0).
            let k = m.iter().position(Option::is_none).unwrap_or(2);
            let [c0, c1, c2] = rot3(c, k + 1);
            // Edge k+1 runs c0 -> c1 (midpoint a), edge k+2 runs c1 -> c2 (midpoint b).
            let [a, b, _] = rot3(m, k + 1);
            let (Some(a), Some(b)) = (a, b) else {
                return vec![c];
            };
            vec![[c0, a, b], [c0, b, c2], [a, c1, b]]
        }
    }
}

/// The three entries rotated to start at entry `k` (taken `% 3`): `rot3(a, k)[0]` is `a[k % 3]`.
fn rot3<T: Copy>(a: [T; 3], k: usize) -> [T; 3] {
    let [x, y, z] = a;
    match k % 3 {
        0 => [x, y, z],
        1 => [y, z, x],
        _ => [z, x, y],
    }
}

fn key_of(a: u32, b: u32) -> (u32, u32) {
    if a < b {
        (a, b)
    } else {
        (b, a)
    }
}

fn mid(a: [f32; 2], b: [f32; 2]) -> [f32; 2] {
    [(a[0] + b[0]) * 0.5, (a[1] + b[1]) * 0.5]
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

    /// A closed unit cube as 12 triangles, welded, with no skin.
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

    #[test]
    fn a_creased_box_stays_a_box() {
        // Crease everything at 30 degrees: the 90-degree wall corners are sharp, so the box must
        // be reproduced exactly (the owner's "houses must stay straight").
        let mesh = cube();
        let out = subdivide(
            &mesh,
            &SubdivOptions {
                levels: 2,
                crease_angle_deg: 30.0,
                smooth: 1.0,
            },
        );
        // A box is all flat walls and 90-degree creases: nothing to refine, so it is kept as it
        // is (ASSETS-03-3c; it used to be split uniformly, which only added triangles).
        assert_eq!(out.triangle_count(), mesh.triangle_count());
        assert_eq!(out.positions, mesh.positions);
        for p in &out.positions {
            for c in p {
                assert!(
                    (-1e-4..=1.0 + 1e-4).contains(c),
                    "a creased box vertex left the unit cube: {p:?}"
                );
            }
        }
        // A flat wall has no bulge: every vertex sits on one of the six faces.
        for p in &out.positions {
            let on_face = p.iter().any(|c| *c < 1e-4 || *c > 1.0 - 1e-4);
            assert!(on_face, "a box vertex is not on a face: {p:?}");
        }
    }

    #[test]
    fn an_open_wall_plate_keeps_its_corners() {
        // Four boundary edges meeting at 90 degrees: the corners stay, the plate stays a square.
        let plate = crate::testmesh::open_square();
        let out = subdivide(
            &plate,
            &SubdivOptions {
                levels: 2,
                crease_angle_deg: 30.0,
                smooth: 1.0,
            },
        );
        for corner in &plate.positions {
            assert!(
                out.positions.iter().any(|p| p == corner),
                "corner {corner:?} moved"
            );
        }
        for p in &out.positions {
            assert!(p[2].abs() < 1e-6);
            assert!((-1e-6..=1.0 + 1e-6).contains(&p[0]) && (-1e-6..=1.0 + 1e-6).contains(&p[1]));
        }
        // The edges stay straight: every boundary vertex lies on the square's outline.
        let on_outline = out
            .positions
            .iter()
            .filter(|p| {
                p[0].abs() < 1e-6
                    || p[1].abs() < 1e-6
                    || (p[0] - 1.0).abs() < 1e-6
                    || (p[1] - 1.0).abs() < 1e-6
            })
            .count();
        // A flat plate has nothing to refine: it keeps its two triangles and its four corners.
        assert_eq!(out.triangle_count(), plate.triangle_count());
        assert_eq!(on_outline, 4);
    }

    #[test]
    fn a_curved_strip_next_to_a_flat_wing_refines_without_cracks() {
        let pipe = crate::testmesh::half_pipe(4);
        let opts = SubdivOptions {
            levels: 2,
            crease_angle_deg: 30.0,
            smooth: 1.0,
        };
        let out = subdivide(&pipe, &opts);
        assert!(
            out.triangle_count() > pipe.triangle_count(),
            "the arc must refine"
        );
        assert!(
            out.triangle_count() < pipe.triangle_count() * 16,
            "the flat wing must not take the full 16x"
        );
        assert_eq!(crate::testmesh::t_junctions(&out), 0, "a crack opened");
        // The far end of the wing is flat and stays exactly in its plane y = 1.
        let wing: Vec<_> = out.positions.iter().filter(|p| p[2] < -1.5).collect();
        assert!(!wing.is_empty());
        assert!(
            wing.iter().all(|p| (p[1] - 1.0).abs() < 1e-6),
            "the wing bent"
        );
    }

    #[test]
    fn the_source_normals_follow_the_faces_through_a_split() {
        let mut pipe = crate::testmesh::half_pipe(4);
        // A hard normal per face: the strip's source normals are the face normals.
        let mut normals = Vec::new();
        for f in &pipe.faces {
            let [a, b, c] = f.map(|i| pipe.positions[i as usize]);
            let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
            let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
            let n = cross3(u, v);
            let l = len3(n);
            normals.extend([[n[0] / l, n[1] / l, n[2] / l]; 3]);
        }
        pipe.normals = normals;
        let out = subdivide(
            &pipe,
            &SubdivOptions {
                levels: 1,
                crease_angle_deg: 30.0,
                smooth: 1.0,
            },
        );
        assert_eq!(out.normals.len(), out.faces.len() * 3);
        assert!(out.normals.iter().all(|n| (len3(*n) - 1.0).abs() < 1e-3));
    }

    #[test]
    fn a_rounded_sphere_keeps_most_of_its_volume() {
        // A dense lat-long sphere: with no sharp edges the surface rounds, and the shrink of the
        // limit surface must be small (the owner's "figures must not get slimmer"). A *coarse*
        // mesh shrinks more — that is why the pipeline measures and reports the ratio per model.
        let mesh = sphere(16, 24);
        let before = volume(&mesh);
        let out = subdivide(
            &mesh,
            &SubdivOptions {
                levels: 2,
                crease_angle_deg: 180.0,
                smooth: 1.0,
            },
        );
        let ratio = volume(&out) / before;
        assert!(
            (0.95..=1.0).contains(&ratio),
            "smooth subdivision shrank a dense sphere to {ratio}"
        );
    }

    #[test]
    fn linear_subdivision_keeps_the_volume_exactly() {
        // `smooth = 0`: every new vertex is a convex combination of the source vertices on the
        // source faces, so the shape — and its volume — is unchanged (only the resolution rises).
        let mesh = octahedron();
        let before = volume(&mesh);
        let out = subdivide(
            &mesh,
            &SubdivOptions {
                levels: 2,
                crease_angle_deg: 30.0,
                smooth: 0.0,
            },
        );
        let ratio = volume(&out) / before;
        assert!(
            (ratio - 1.0).abs() < 1e-4,
            "linear subdivision changed the volume to {ratio}"
        );
    }

    #[test]
    fn skin_weights_stay_normalised() {
        let mut mesh = cube();
        mesh.has_skin = true;
        mesh.skin = vec![
            Skin4 {
                bone: [0, 1, 0, 0],
                weight: [0.5, 0.5, 0.0, 0.0],
            };
            8
        ];
        let out = subdivide(&mesh, &SubdivOptions::default());
        for s in &out.skin {
            let total: f32 = s.weight.iter().sum();
            assert!((total - 1.0).abs() < 1e-3, "skin weight sum {total}");
        }
    }

    fn octahedron() -> CornerMesh {
        let positions = vec![
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [0.0, 0.0, 1.0],
            [-1.0, 0.0, 0.0],
            [0.0, 0.0, -1.0],
            [0.0, -1.0, 0.0],
        ];
        let faces = vec![
            [0, 1, 2],
            [0, 2, 3],
            [0, 3, 4],
            [0, 4, 1],
            [5, 2, 1],
            [5, 3, 2],
            [5, 4, 3],
            [5, 1, 4],
        ];
        let uv = vec![[0.0, 0.0]; faces.len() * 3];
        CornerMesh::from_parts(positions, vec![Skin4::ZERO; 6], faces, uv, false)
    }

    /// A lat-long sphere: `rings` bands and `segments` around, closed at both poles.
    fn sphere(rings: usize, segments: usize) -> CornerMesh {
        let mut positions: Vec<[f32; 3]> = Vec::new();
        for r in 0..=rings {
            let theta = std::f32::consts::PI * r as f32 / rings as f32;
            let (st, ct) = theta.sin_cos();
            for s in 0..segments {
                let phi = 2.0 * std::f32::consts::PI * s as f32 / segments as f32;
                let (sp, cp) = phi.sin_cos();
                positions.push([st * cp, ct, st * sp]);
            }
        }
        let idx = |r: usize, s: usize| (r * segments + (s % segments)) as u32;
        let mut faces: Vec<[u32; 3]> = Vec::new();
        for r in 0..rings {
            for s in 0..segments {
                let a = idx(r, s);
                let b = idx(r, s + 1);
                let c = idx(r + 1, s + 1);
                let d = idx(r + 1, s);
                faces.push([a, b, c]);
                faces.push([a, c, d]);
            }
        }
        let uv = vec![[0.0, 0.0]; faces.len() * 3];
        CornerMesh::from_parts(
            positions.clone(),
            vec![Skin4::ZERO; positions.len()],
            faces,
            uv,
            false,
        )
    }

    /// The enclosed volume of a closed triangle mesh (sum of signed tetrahedra).
    fn volume(mesh: &CornerMesh) -> f32 {
        let mut v = 0.0;
        for f in &mesh.faces {
            let [a, b, c] = *f;
            let (Some(pa), Some(pb), Some(pc)) = (
                mesh.positions.get(a as usize),
                mesh.positions.get(b as usize),
                mesh.positions.get(c as usize),
            ) else {
                continue;
            };
            v += dot3(*pa, cross3(*pb, *pc)) / 6.0;
        }
        v.abs()
    }
}
