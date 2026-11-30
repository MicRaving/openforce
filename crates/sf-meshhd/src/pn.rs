// SPDX-License-Identifier: GPL-3.0-or-later
//! PN-triangle refinement (curved point-normal triangles), the figure scheme
//! (`docs/spec/ASSETS-03-HDMESH.md`, ASSETS-03-3b).
//!
//! Every source triangle becomes a cubic Bézier patch built from its three corner positions and
//! their **smooth-cluster normals**, then tessellated into `segments²` triangles. The scheme is
//! **interpolating**: every source vertex stays exactly where it was, and between the vertices
//! the surface bulges along the normals instead of being pulled in. A figure therefore keeps its
//! silhouette and its volume (no Catmull-Clark/Loop shrink, no global rescale), while its
//! surfaces become round.
//!
//! Crack-free by construction:
//! * an edge whose two faces carry the **same** normals at both ends (a smooth edge) gets the
//!   cubic edge curve, which depends on the edge's two ends only, so both faces agree;
//! * any other edge (a boundary, a crease, a non-manifold edge) is kept **straight**, which both
//!   faces agree on too — so a crease stays a crisp straight line;
//! * the points on an edge are evaluated once per edge, in a canonical direction, and shared.
//!
//! UVs are interpolated linearly inside each source face and skin influences barycentrically
//! from the three corners (`ASSETS-03-5`), so the original skeleton drives the patch exactly as
//! it drove the triangle.

use std::collections::BTreeMap;

use crate::normals::corner_normals;
use crate::topology::{blend_influences, CornerMesh, Skin4};

/// A source triangle whose corner normals all agree within this angle (degrees) is flat and kept.
pub const PN_FLAT_DEG: f32 = 6.0;

/// The normals one face sees at an edge's two ends, in the edge's canonical low→high order.
pub type EndNormals = ([f32; 3], [f32; 3]);

/// One face's use of an edge: the face, the corner its low end starts at, and the shading
/// normals at the two ends (canonical order).
type EdgeUse = (usize, usize, EndNormals);

/// Which normals place a patch's control points (ASSETS-03-3d, ASSETS-03-17).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ControlNormals {
    /// The geometric cluster normals, split at the crease angle: a flat face's patch stays in its
    /// plane and a hard corner the artist shaded smooth is not rounded (buildings, nature, trees).
    Cluster,
    /// The artist's own per-corner normals, where the corner has one (the cluster normal
    /// otherwise): the patch follows the smooth surface the shading describes (figures). Across a
    /// curved edge both faces see bit-identical artist normals, so the edge curve is shared and
    /// the mesh stays crack-free.
    Artist,
}

/// Refine `mesh` into `segments` steps per edge (`segments²` triangles per source triangle).
/// `crease_angle_deg` splits the normal clusters: edges sharper than it stay straight.
pub fn refine(mesh: &CornerMesh, segments: u32, crease_angle_deg: f32) -> CornerMesh {
    refine_with(mesh, segments, crease_angle_deg, ControlNormals::Cluster)
}

/// The model's decision for one edge on this submesh's own boundary (ASSETS-03-17). A model is
/// split into submeshes by material, so an edge where skin meets cloth is a boundary of both
/// submeshes; decided per submesh it stays straight on both sides, and the seam stays a polygon.
/// The model decides it once for every submesh that has it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct JoinedEdge {
    /// The control normals at the edge's low and high **local** ends when it bends; `None`: it
    /// stays straight.
    pub curve: Option<EndNormals>,
    /// Evaluate the edge from its high local end to its low one: the model's canonical direction,
    /// so every submesh that has the edge computes bit-identical points.
    pub from_high: bool,
    /// The edge continues in another submesh (a material seam): it is not an open edge.
    pub seam: bool,
    /// The model's positions of the edge's low and high **local** ends: the submeshes of a seam
    /// store their own copies of the two vertices (equal within the weld cell, not always bit
    /// for bit), so the new points are evaluated from one shared pair and agree exactly.
    pub at: Option<([f32; 3], [f32; 3])>,
}

/// The patch a refined triangle follows (ASSETS-03-17).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Patch {
    /// Cubic point-normal triangles (Vlachos et al. 2001): buildings, nature, trees.
    Cubic,
    /// Phong tessellation (Boubekeur and Alexa 2008, shape factor [`PHONG_ALPHA`]): the linear
    /// point pulled toward the corners' tangent planes. Quadratic, so it cannot wrinkle where a
    /// coarse mesh's normal leans along a long edge, which the cubic patch does on figures.
    Phong,
}

/// The Phong tessellation shape factor (Boubekeur and Alexa 2008 recommend 3/4).
pub const PHONG_ALPHA: f32 = 0.75;

/// The Phong point of barycentric weights over corners `(position, unit normal, weight)`: the
/// linear point, each corner's projection of it onto its tangent plane blended by the same
/// weights, then mixed by [`PHONG_ALPHA`]. A zero normal projects nothing (a flat corner).
fn phong_point(corners: &[([f32; 3], [f32; 3], f32)]) -> [f32; 3] {
    let lin = corners
        .iter()
        .fold([0.0; 3], |s, &(p, _, w)| add(s, scale(p, w)));
    let proj = corners.iter().fold([0.0; 3], |s, &(p, nrm, w)| {
        let d = dot(sub(lin, p), nrm);
        add(s, scale(sub(lin, scale(nrm, d)), w))
    });
    add(scale(lin, 1.0 - PHONG_ALPHA), scale(proj, PHONG_ALPHA))
}

/// The joined edges of one submesh, by local vertex pair (low, high).
pub type JoinedEdges = BTreeMap<(u32, u32), JoinedEdge>;

/// [`refine`] with the choice of the control normals.
pub fn refine_with(
    mesh: &CornerMesh,
    segments: u32,
    crease_angle_deg: f32,
    control: ControlNormals,
) -> CornerMesh {
    refine_joined(
        mesh,
        segments,
        crease_angle_deg,
        control,
        Patch::Cubic,
        &JoinedEdges::new(),
    )
}

/// [`refine_with`] where the model has decided the submesh's boundary edges (`joined`): each of
/// them is always split (both submeshes of a seam must agree on its points), bends when the
/// model says so, and a seam's vertices are not open-sheet vertices.
pub fn refine_joined(
    mesh: &CornerMesh,
    segments: u32,
    crease_angle_deg: f32,
    control: ControlNormals,
    patch: Patch,
    joined: &JoinedEdges,
) -> CornerMesh {
    let n = segments.max(1);
    if n == 1 || mesh.faces.is_empty() {
        return mesh.clone();
    }
    // Two normal sets with two jobs:
    // * the **artist's** per-corner normals decide *which* edges bend (the `curved` test): where
    //   the artist split them the edge is a hard seam and stays straight — smooth only what the
    //   artist shaded smooth;
    // * the **geometric cluster normals** (`corner_normals`, split at the crease angle) drive the
    //   control-point displacement. A control point displaced along a *tilted* artist normal
    //   (averaged across a hard corner, or simply wrong on a hidden face) pulls the patch across
    //   that edge and bulges the silhouette — the owner's "buildings look curved; monument
    //   pillars have a slim waist" (a wall's bottom face flared past its own bbox). The cluster
    //   normal is the face region's own average, so a flat face's patch stays in its plane and a
    //   hard corner is not rounded. The sign of a normal does not matter: a PN control point
    //   only uses the projection onto the tangent plane.
    let normals = corner_normals(mesh, crease_angle_deg);
    let shading_normal = |face: usize, corner: usize| -> [f32; 3] {
        mesh.source_normal(face, corner).unwrap_or_else(|| {
            normals
                .get(face.saturating_mul(3).saturating_add(corner))
                .copied()
                .unwrap_or([0.0, 0.0, 0.0])
        })
    };
    let cluster_normal = |face: usize, corner: usize| -> [f32; 3] {
        let artist = match control {
            ControlNormals::Artist => mesh.source_normal(face, corner).and_then(unit),
            ControlNormals::Cluster => None,
        };
        artist.unwrap_or_else(|| {
            normals
                .get(face.saturating_mul(3).saturating_add(corner))
                .copied()
                .unwrap_or([0.0, 0.0, 0.0])
        })
    };

    // Which faces use each undirected edge, with the corner the edge's low end starts at in that
    // face and the *shading* normals it sees at the two ends (in the canonical low→high order);
    // plus the geometric face normals for the dihedral test.
    let face_geom: Vec<[f32; 3]> = mesh.faces.iter().map(|f| face_normal(mesh, *f)).collect();
    let mut edge_uses: BTreeMap<(u32, u32), Vec<EdgeUse>> = BTreeMap::new();
    for (fi, &[a, b, c]) in mesh.faces.iter().enumerate() {
        for (k, (x, y)) in [(a, b), (b, c), (c, a)].into_iter().enumerate() {
            let (nx, ny) = (shading_normal(fi, k), shading_normal(fi, (k + 1) % 3));
            let (key, ends, lo) = if x < y {
                ((x, y), (nx, ny), k)
            } else {
                ((y, x), (ny, nx), (k + 1) % 3)
            };
            edge_uses.entry(key).or_default().push((fi, lo, ends));
        }
    }
    let cos_crease = crease_angle_deg.to_radians().cos();
    // A curved edge: exactly two faces that agree on both end *shading* normals (the artist
    // shaded it smooth), AND whose geometric dihedral is below the crease threshold. A hard
    // corner must stay straight whatever the shading says: the bend would round a form the
    // artist modelled straight (the owner's "buildings look curved": monument pillars waisted,
    // wall corners bulged). The stored displacement normals are the cluster normals.
    let mut curved: BTreeMap<(u32, u32), EndNormals> = edge_uses
        .iter()
        .filter(|(key, _)| !joined.contains_key(*key))
        .filter_map(|(key, uses)| {
            let [(f0, lo, a), (f1, _lo1, b)] = uses.as_slice() else {
                return None;
            };
            if bits(a.0) != bits(b.0) || bits(a.1) != bits(b.1) {
                return None;
            }
            let (Some(g0), Some(g1)) = (face_geom.get(*f0), face_geom.get(*f1)) else {
                return None;
            };
            let (l0, l1) = (dot(*g0, *g0).sqrt(), dot(*g1, *g1).sqrt());
            if l0 <= 1e-12 || l1 <= 1e-12 || dot(*g0, *g1) / (l0 * l1) < cos_crease {
                return None;
            }
            Some((
                *key,
                (cluster_normal(*f0, *lo), cluster_normal(*f0, (*lo + 1) % 3)),
            ))
        })
        .collect();
    // The model's boundary decisions (ASSETS-03-17).
    for (key, j) in joined {
        if let Some(ends) = j.curve {
            curved.insert(*key, ends);
        }
    }

    // Adaptive (ASSETS-03-3c): a source triangle is refined only when its corner normals differ
    // by more than `PN_FLAT_DEG` (a flat face has no curvature to add); an edge is subdivided
    // when either face on it is, and a kept face that touches a subdivided edge is fanned from
    // its centre so the mesh stays crack-free.
    let cos_flat = PN_FLAT_DEG.to_radians().cos();
    // A vertex on a boundary or non-manifold edge belongs to an open sheet (a leaf card, a wall
    // plate, a banner): sheets are modelled flat on purpose and a bulge only changes their
    // outline, so a face whose three vertices are all on a sheet's edge is never refined.
    let mut open = vec![false; mesh.positions.len()];
    for ((x, y), uses) in &edge_uses {
        let seam = joined.get(&(*x, *y)).is_some_and(|j| j.seam);
        if uses.len() != 2 && !seam {
            for v in [*x, *y] {
                if let Some(slot) = open.get_mut(v as usize) {
                    *slot = true;
                }
            }
        }
    }
    let marked: Vec<bool> = (0..mesh.faces.len())
        .map(|fi| {
            let sheet = mesh.faces.get(fi).is_some_and(|f| {
                f.iter()
                    .all(|&v| open.get(v as usize).copied().unwrap_or(true))
            });
            if sheet {
                return false;
            }
            let ns = [
                shading_normal(fi, 0),
                shading_normal(fi, 1),
                shading_normal(fi, 2),
            ];
            let [n0, n1, n2] = ns;
            [(n0, n1), (n1, n2), (n2, n0)].iter().any(|&(a, b)| {
                let (la, lb) = (dot(a, a).sqrt(), dot(b, b).sqrt());
                la > 1e-9 && lb > 1e-9 && dot(a, b) / (la * lb) < cos_flat
            })
        })
        .collect();
    let mut edge_split: BTreeMap<(u32, u32), bool> = BTreeMap::new();
    for (fi, &[a, b, c]) in mesh.faces.iter().enumerate() {
        if marked.get(fi).copied().unwrap_or(false) {
            for (x, y) in [(a, b), (b, c), (c, a)] {
                edge_split.insert(key_of(x, y), true);
            }
        }
    }
    // A joined edge is always split: the other submesh of a seam splits it too, whatever its
    // own faces decide, so both agree on the points.
    for key in joined.keys() {
        edge_split.insert(*key, true);
    }

    // The source normals ride the refinement per corner (ASSETS-03-3c), so a refined mesh shades
    // exactly as the artist's own normals do: interpolated inside a face, never across a hard
    // edge. Only when every corner of the source has one.
    let have_normals = mesh.normals.len() == mesh.faces.len().saturating_mul(3)
        && mesh.normals.iter().all(|n| n.iter().any(|c| *c != 0.0));
    let source_of = |fi: usize| -> [[f32; 3]; 3] {
        std::array::from_fn(|k| {
            mesh.normals
                .get(fi * 3 + k)
                .copied()
                .unwrap_or([0.0, 0.0, 1.0])
        })
    };
    let blend_normal = |ns: &[[f32; 3]; 3], w: [f32; 3]| -> [f32; 3] {
        let s = add(
            add(scale(ns[0], w[0]), scale(ns[1], w[1])),
            scale(ns[2], w[2]),
        );
        let l = dot(s, s).sqrt();
        if l > 1e-9 {
            scale(s, 1.0 / l)
        } else {
            ns[0]
        }
    };
    let mut normals: Vec<[f32; 3]> = Vec::new();

    let mut positions = mesh.positions.clone();
    let mut skin = mesh.skin.clone();
    let pos = |i: u32| mesh.positions.get(i as usize).copied().unwrap_or([0.0; 3]);
    let skin_of = |i: u32| mesh.skin.get(i as usize).copied().unwrap_or(Skin4::ZERO);

    // The interior points of every edge, low→high, evaluated once. A joined edge is evaluated
    // in the model's canonical direction (`from_high`) and its points stored low→high.
    let mut edge_points: BTreeMap<(u32, u32), Vec<u32>> = BTreeMap::new();
    for key in edge_uses.keys().filter(|k| edge_split.contains_key(*k)) {
        let from_high = joined.get(key).is_some_and(|j| j.from_high);
        let (lo, hi) = if from_high { (key.1, key.0) } else { *key };
        let (p0, p1) = match joined.get(key).and_then(|j| j.at) {
            Some((at_lo, at_hi)) if from_high => (at_hi, at_lo),
            Some((at_lo, at_hi)) => (at_lo, at_hi),
            None => (pos(lo), pos(hi)),
        };
        let ends = curved
            .get(key)
            .map(|&(n0, n1)| if from_high { (n1, n0) } else { (n0, n1) });
        let controls = match ends {
            Some((n0, n1)) => (edge_control(p0, p1, n0), edge_control(p1, p0, n1)),
            None => (lerp(p0, p1, 1.0 / 3.0), lerp(p0, p1, 2.0 / 3.0)),
        };
        let mut ids = Vec::with_capacity(n as usize - 1);
        for s in 1..n {
            let t = s as f32 / n as f32;
            let a = 1.0 - t;
            let p = match (patch, ends) {
                (Patch::Phong, Some((n0, n1))) => phong_point(&[(p0, n0, a), (p1, n1, t)]),
                (Patch::Phong, None) => lerp(p0, p1, t),
                (Patch::Cubic, _) => add(
                    add(scale(p0, a * a * a), scale(p1, t * t * t)),
                    add(
                        scale(controls.0, 3.0 * a * a * t),
                        scale(controls.1, 3.0 * a * t * t),
                    ),
                ),
            };
            ids.push(push_vertex(
                &mut positions,
                &mut skin,
                p,
                blend_influences(&[(skin_of(lo), a), (skin_of(hi), t)]),
            ));
        }
        if from_high {
            ids.reverse();
        }
        edge_points.insert(*key, ids);
    }

    let mut faces: Vec<[u32; 3]> = Vec::with_capacity(mesh.faces.len() * (n * n) as usize);
    let mut uv: Vec<[f32; 2]> = Vec::with_capacity(faces.capacity() * 3);
    for (fi, f) in mesh.faces.iter().enumerate() {
        let [ia, ib, ic] = *f;
        let (pa, pb, pc) = (pos(ia), pos(ib), pos(ic));
        let (na, nb, nc) = (
            cluster_normal(fi, 0),
            cluster_normal(fi, 1),
            cluster_normal(fi, 2),
        );
        // The six edge controls this face uses; a straight edge uses its thirds.
        let control = |x: u32, y: u32, px: [f32; 3], py: [f32; 3], nx: [f32; 3]| {
            if curved.contains_key(&key_of(x, y)) {
                edge_control(px, py, nx)
            } else {
                lerp(px, py, 1.0 / 3.0)
            }
        };
        // Phong: a corner pulls the surface toward its tangent plane only when one of its two
        // edges bends; a corner between two straight edges contributes the flat point (a zero
        // normal projects nothing), so a face bounded by straight edges stays flat.
        let bends = |x: u32, y: u32| curved.contains_key(&key_of(x, y));
        let phong_n = [
            if bends(ia, ib) || bends(ic, ia) {
                na
            } else {
                [0.0; 3]
            },
            if bends(ia, ib) || bends(ib, ic) {
                nb
            } else {
                [0.0; 3]
            },
            if bends(ib, ic) || bends(ic, ia) {
                nc
            } else {
                [0.0; 3]
            },
        ];
        let e_ab = control(ia, ib, pa, pb, na);
        let e_ba = control(ib, ia, pb, pa, nb);
        let e_bc = control(ib, ic, pb, pc, nb);
        let e_cb = control(ic, ib, pc, pb, nc);
        let e_ca = control(ic, ia, pc, pa, nc);
        let e_ac = control(ia, ic, pa, pc, na);
        let centre = scale(add(add(pa, pb), pc), 1.0 / 3.0);
        let e_mean = scale(
            add(add(add(e_ab, e_ba), add(e_bc, e_cb)), add(e_ca, e_ac)),
            1.0 / 6.0,
        );
        let mid = add(e_mean, scale(sub(e_mean, centre), 0.5));
        let (sa, sb, sc) = (skin_of(ia), skin_of(ib), skin_of(ic));
        let (ua, ub, uc) = (
            mesh.corner_uv(fi, 0),
            mesh.corner_uv(fi, 1),
            mesh.corner_uv(fi, 2),
        );

        // A kept (flat) face: its own triangle, or a fan from its centre around the points of
        // the edges a neighbour subdivided.
        let ns = source_of(fi);
        if !marked.get(fi).copied().unwrap_or(false) {
            // (vertex, uv, normal) around the face.
            let mut ring: Vec<(u32, [f32; 2], [f32; 3])> = Vec::new();
            for (k, (x, y, ux, uy)) in [(ia, ib, ua, ub), (ib, ic, ub, uc), (ic, ia, uc, ua)]
                .into_iter()
                .enumerate()
            {
                ring.push((x, ux, ns.get(k).copied().unwrap_or([0.0, 0.0, 1.0])));
                if let Some(ids) = edge_points.get(&key_of(x, y)) {
                    for s in 1..n {
                        let at = if x < y { s } else { n - s } as usize;
                        let t = s as f32 / n as f32;
                        if let Some(&id) = ids.get(at - 1) {
                            let w: [f32; 3] = std::array::from_fn(|j| {
                                if j == k {
                                    1.0 - t
                                } else if j == (k + 1) % 3 {
                                    t
                                } else {
                                    0.0
                                }
                            });
                            ring.push((
                                id,
                                [ux[0] + (uy[0] - ux[0]) * t, ux[1] + (uy[1] - ux[1]) * t],
                                blend_normal(&ns, w),
                            ));
                        }
                    }
                }
            }
            if ring.len() == 3 {
                faces.push(*f);
                uv.extend([ua, ub, uc]);
                if have_normals {
                    normals.extend(ns);
                }
                continue;
            }
            let third = 1.0 / 3.0;
            let hub = push_vertex(
                &mut positions,
                &mut skin,
                scale(add(add(pa, pb), pc), third),
                blend_influences(&[(sa, third), (sb, third), (sc, third)]),
            );
            let hub_uv = [
                (ua[0] + ub[0] + uc[0]) * third,
                (ua[1] + ub[1] + uc[1]) * third,
            ];
            let hub_normal = blend_normal(&ns, [third; 3]);
            for (w, &(v0, u0, n0)) in ring.iter().enumerate() {
                let Some(&(v1, u1, n1)) = ring.get((w + 1) % ring.len()) else {
                    continue;
                };
                faces.push([v0, v1, hub]);
                uv.extend([u0, u1, hub_uv]);
                if have_normals {
                    normals.extend([n0, n1, hub_normal]);
                }
            }
            continue;
        }

        // Grid point (i, j): i steps toward B, j steps toward C.
        let mut interior: BTreeMap<(u32, u32), u32> = BTreeMap::new();
        for i in 1..n {
            for j in 1..n.saturating_sub(i) {
                let (b, c) = (i as f32 / n as f32, j as f32 / n as f32);
                let a = 1.0 - b - c;
                let p = match patch {
                    Patch::Phong => phong_point(&[
                        (pa, phong_n[0], a),
                        (pb, phong_n[1], b),
                        (pc, phong_n[2], c),
                    ]),
                    Patch::Cubic => add(
                        add(
                            add(scale(pa, a * a * a), scale(pb, b * b * b)),
                            add(scale(pc, c * c * c), scale(mid, 6.0 * a * b * c)),
                        ),
                        add(
                            add(scale(e_ab, 3.0 * a * a * b), scale(e_ba, 3.0 * a * b * b)),
                            add(
                                add(scale(e_bc, 3.0 * b * b * c), scale(e_cb, 3.0 * b * c * c)),
                                add(scale(e_ca, 3.0 * c * c * a), scale(e_ac, 3.0 * c * a * a)),
                            ),
                        ),
                    ),
                };
                let id = push_vertex(
                    &mut positions,
                    &mut skin,
                    p,
                    blend_influences(&[(sa, a), (sb, b), (sc, c)]),
                );
                interior.insert((i, j), id);
            }
        }
        let edge_at = |x: u32, y: u32, step: u32| -> u32 {
            // `step` counts from x toward y.
            let key = key_of(x, y);
            let s = if x < y { step } else { n - step };
            edge_points
                .get(&key)
                .and_then(|ids| ids.get(s as usize - 1))
                .copied()
                .unwrap_or(x)
        };
        let vertex = |i: u32, j: u32| -> u32 {
            match (i, j) {
                (0, 0) => ia,
                (i, 0) if i == n => ib,
                (0, j) if j == n => ic,
                (i, 0) => edge_at(ia, ib, i),
                (0, j) => edge_at(ia, ic, j),
                (i, j) if i + j == n => edge_at(ib, ic, j),
                _ => interior.get(&(i, j)).copied().unwrap_or(ia),
            }
        };
        let uv_at = |i: u32, j: u32| -> [f32; 2] {
            let (b, c) = (i as f32 / n as f32, j as f32 / n as f32);
            let a = 1.0 - b - c;
            [
                ua[0] * a + ub[0] * b + uc[0] * c,
                ua[1] * a + ub[1] * b + uc[1] * c,
            ]
        };
        for i in 0..n {
            for j in 0..(n - i) {
                for tri in [
                    [(i, j), (i + 1, j), (i, j + 1)],
                    [(i + 1, j), (i + 1, j + 1), (i, j + 1)],
                ] {
                    if tri.iter().any(|&(x, y)| x + y > n) {
                        continue;
                    }
                    faces.push(tri.map(|(x, y)| vertex(x, y)));
                    uv.extend(tri.iter().map(|&(x, y)| uv_at(x, y)));
                    if have_normals {
                        normals.extend(tri.iter().map(|&(x, y)| {
                            let (b, c) = (x as f32 / n as f32, y as f32 / n as f32);
                            blend_normal(&ns, [1.0 - b - c, b, c])
                        }));
                    }
                }
            }
        }
    }

    let mut out = CornerMesh::from_parts(positions, skin, faces, uv, mesh.has_skin);
    if have_normals {
        out.normals = normals;
    }
    out
}

/// The unnormalised geometric normal of one face (from the positions, not the shading).
fn face_normal(mesh: &CornerMesh, f: [u32; 3]) -> [f32; 3] {
    let [a, b, c] = f;
    let (Some(pa), Some(pb), Some(pc)) = (
        mesh.positions.get(a as usize),
        mesh.positions.get(b as usize),
        mesh.positions.get(c as usize),
    ) else {
        return [0.0; 3];
    };
    let (u, v) = (sub(*pb, *pa), sub(*pc, *pa));
    [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ]
}

/// The control point near `p` on the edge `p → q` for the normal `n` at `p` (Vlachos et al.
/// 2001): the edge third projected into `p`'s tangent plane.
fn edge_control(p: [f32; 3], q: [f32; 3], n: [f32; 3]) -> [f32; 3] {
    let w = dot(sub(q, p), n);
    scale(sub(add(scale(p, 2.0), q), scale(n, w)), 1.0 / 3.0)
}

/// `v` scaled to unit length, or `None` for a zero vector.
fn unit(v: [f32; 3]) -> Option<[f32; 3]> {
    let l = dot(v, v).sqrt();
    (l > 1e-12).then(|| scale(v, 1.0 / l))
}

fn push_vertex(positions: &mut Vec<[f32; 3]>, skin: &mut Vec<Skin4>, p: [f32; 3], s: Skin4) -> u32 {
    let id = u32::try_from(positions.len()).unwrap_or(u32::MAX);
    positions.push(p);
    skin.push(s);
    id
}

fn bits(v: [f32; 3]) -> [u32; 3] {
    v.map(f32::to_bits)
}

fn key_of(a: u32, b: u32) -> (u32, u32) {
    if a < b {
        (a, b)
    } else {
        (b, a)
    }
}

fn lerp(a: [f32; 3], b: [f32; 3], t: f32) -> [f32; 3] {
    add(scale(a, 1.0 - t), scale(b, t))
}

fn add(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] + b[0], a[1] + b[1], a[2] + b[2]]
}

fn sub(a: [f32; 3], b: [f32; 3]) -> [f32; 3] {
    [a[0] - b[0], a[1] - b[1], a[2] - b[2]]
}

fn scale(a: [f32; 3], s: f32) -> [f32; 3] {
    [a[0] * s, a[1] * s, a[2] * s]
}

fn dot(a: [f32; 3], b: [f32; 3]) -> f32 {
    a[0] * b[0] + a[1] * b[1] + a[2] * b[2]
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
    use crate::testmesh::{cube, open_square, sphere, volume};
    use std::collections::BTreeMap;

    #[test]
    fn a_sphere_keeps_its_vertices_and_does_not_shrink() {
        let mesh = sphere(8, 12);
        let out = refine(&mesh, 4, 60.0);
        assert_eq!(out.triangle_count(), mesh.triangle_count() * 16);
        // Interpolating: every source vertex is still there, unmoved.
        for (a, b) in mesh.positions.iter().zip(&out.positions) {
            assert_eq!(a, b);
        }
        let ratio = volume(&out) / volume(&mesh);
        // A coarse sphere's flat facets bulge toward the true sphere: the volume grows, never
        // shrinks (the "figures get slimmer" defect is impossible by construction).
        assert!((1.0..1.2).contains(&ratio), "volume ratio {ratio}");
    }

    #[test]
    fn a_box_with_creases_stays_a_box() {
        let out = refine(&cube(), 4, 30.0);
        for p in &out.positions {
            assert!(p.iter().all(|c| (-1e-5..=1.0 + 1e-5).contains(c)), "{p:?}");
            assert!(
                p.iter().any(|c| *c < 1e-5 || *c > 1.0 - 1e-5),
                "off a face: {p:?}"
            );
        }
    }

    #[test]
    fn an_open_plate_keeps_its_corners_and_stays_flat() {
        let out = refine(&open_square(), 3, 30.0);
        for p in &out.positions {
            assert!(p[2].abs() < 1e-6, "the plate bent: {p:?}");
            assert!(p[0] >= -1e-6 && p[0] <= 1.0 + 1e-6 && p[1] >= -1e-6 && p[1] <= 1.0 + 1e-6);
        }
    }

    /// The sphere with the artist's normals: exact, stored negated like the shipped meshes.
    fn shaded_sphere() -> CornerMesh {
        let mut m = sphere(6, 8);
        m.normals = m
            .faces
            .iter()
            .flat_map(|f| f.map(|i| scale(m.positions[i as usize], -1.0)))
            .collect();
        m
    }

    /// The figure patch (ASSETS-03-17): Phong on the artist's normals keeps every source vertex,
    /// stays closed, grows toward the round surface (never shrinks) and approaches it further
    /// with every level.
    #[test]
    fn a_figure_patch_keeps_its_vertices_and_rounds_the_sphere() {
        let src = shaded_sphere();
        let v0 = crate::testmesh::volume(&src);
        let exact = 4.0 / 3.0 * std::f32::consts::PI;
        let mut last = v0;
        // 3 is the default figure quality (O5-42), 4 the High one: every count keeps the vertices,
        // stays closed (an odd count has no edge midpoint to share) and rounds further.
        for segments in [2u32, 3, 4] {
            let out = refine_joined(
                &src,
                segments,
                95.0,
                ControlNormals::Artist,
                Patch::Phong,
                &JoinedEdges::new(),
            );
            assert_eq!(
                out.faces.len(),
                src.faces.len() * (segments * segments) as usize
            );
            for (i, p) in src.positions.iter().enumerate() {
                assert_eq!(out.positions.get(i), Some(p), "source vertex {i} moved");
            }
            assert_eq!(crate::testmesh::t_junctions(&out), 0, "a crack opened");
            let v = crate::testmesh::volume(&out);
            assert!(v > last, "x{segments}: volume {v} not above {last}");
            assert!(
                v < exact * 1.01,
                "x{segments}: volume {v} past the sphere {exact}"
            );
            last = v;
        }
    }

    /// A model-level open edge (one face, ASSETS-03-17) bends along its face's normals; with no
    /// joined table the same edge stays straight.
    #[test]
    fn a_joined_open_edge_bends_and_an_unjoined_one_stays_straight() {
        // The northern cap of the shaded sphere alone: its lower ring is an open edge.
        let full = shaded_sphere();
        let keep: Vec<usize> = (0..full.faces.len())
            .filter(|&f| {
                full.faces[f]
                    .iter()
                    .all(|&v| full.positions[v as usize][1] > 0.2)
            })
            .collect();
        let mut cap = full.clone();
        cap.faces = keep.iter().map(|&f| full.faces[f]).collect();
        cap.normals = keep
            .iter()
            .flat_map(|&f| (0..3).map(move |k| f * 3 + k))
            .map(|i| full.normals[i])
            .collect();
        cap.uv = vec![[0.0, 0.0]; cap.faces.len() * 3];
        let mut uses: BTreeMap<(u32, u32), Vec<(usize, usize)>> = BTreeMap::new();
        for (fi, f) in cap.faces.iter().enumerate() {
            for k in 0..3 {
                uses.entry(key_of(f[k], f[(k + 1) % 3]))
                    .or_default()
                    .push((fi, k));
            }
        }
        let mut joined = JoinedEdges::new();
        for (key, u) in &uses {
            let [(fi, k)] = u.as_slice() else { continue };
            let lo_first = cap.faces[*fi][*k] == key.0;
            let (c_lo, c_hi) = if lo_first {
                (*k, (*k + 1) % 3)
            } else {
                ((*k + 1) % 3, *k)
            };
            let n = |c: usize| unit(cap.normals[fi * 3 + c]).unwrap();
            joined.insert(
                *key,
                JoinedEdge {
                    curve: Some((n(c_lo), n(c_hi))),
                    from_high: false,
                    seam: false,
                    at: None,
                },
            );
        }
        assert!(!joined.is_empty());
        let radius_of_rim = |m: &CornerMesh| {
            // The new rim points (beyond the source's vertices): their mean distance from the axis.
            let rim: Vec<f32> = m.positions[cap.positions.len()..]
                .iter()
                .filter(|p| (p[1] - 0.5).abs() < 0.06)
                .map(|p| (p[0] * p[0] + p[2] * p[2]).sqrt())
                .collect();
            rim.iter().sum::<f32>() / rim.len().max(1) as f32
        };
        let bent = refine_joined(&cap, 2, 95.0, ControlNormals::Artist, Patch::Phong, &joined);
        let straight = refine_joined(
            &cap,
            2,
            95.0,
            ControlNormals::Artist,
            Patch::Phong,
            &JoinedEdges::new(),
        );
        let (rb, rs) = (radius_of_rim(&bent), radius_of_rim(&straight));
        // The rim ring is at y = cos(60 deg) = 0.5, radius sin(60 deg) = 0.866 at the vertices; a
        // straight chord's midpoint lies inside it, a bent one comes out toward the circle.
        assert!(rs > 0.0 && rb > rs + 0.01, "bent rim {rb} vs straight {rs}");
        let widest = bent
            .positions
            .iter()
            .map(|p| dot(*p, *p).sqrt())
            .fold(0.0f32, f32::max);
        // Phong at 3/4 overshoots a coarse ring a little (measured 2.1 % on this 45-degree ring);
        // a runaway bend would be far more.
        assert!(widest <= 1.03, "the cap bulged past the sphere: {widest}");
    }
    #[test]
    fn the_refined_mesh_has_no_cracks() {
        // Every edge of the closed refined sphere is shared by exactly two faces.
        let out = refine(&sphere(6, 8), 3, 60.0);
        let mut uses: BTreeMap<(u32, u32), u32> = BTreeMap::new();
        for f in &out.faces {
            for k in 0..3 {
                *uses.entry(key_of(f[k], f[(k + 1) % 3])).or_default() += 1;
            }
        }
        assert!(
            uses.values().all(|&c| c == 2),
            "an open edge in a closed mesh"
        );
    }

    #[test]
    fn a_flat_wing_beside_a_curved_arc_stays_watertight_and_flat() {
        let pipe = crate::testmesh::half_pipe(4);
        let out = refine(&pipe, 4, 60.0);
        assert!(out.triangle_count() > pipe.triangle_count());
        assert!(out.triangle_count() < pipe.triangle_count() * 16);
        assert_eq!(crate::testmesh::t_junctions(&out), 0, "a crack opened");
        let wing: Vec<_> = out.positions.iter().filter(|p| p[2] < -1.5).collect();
        assert!(
            wing.iter().all(|p| (p[1] - 1.0).abs() < 1e-6),
            "the wing bent"
        );
    }

    #[test]
    fn skin_interpolates_between_the_corners() {
        let mut mesh = open_square();
        mesh.has_skin = true;
        let one = |b| Skin4 {
            bone: [b, 0, 0, 0],
            weight: [1.0, 0.0, 0.0, 0.0],
        };
        mesh.skin = vec![one(1), one(2), one(2), one(1)];
        let out = refine(&mesh, 2, 30.0);
        for s in &out.skin {
            let total: f32 = s.weight.iter().sum();
            assert!((total - 1.0).abs() < 1e-4);
            assert!(s
                .bone
                .iter()
                .zip(s.weight)
                .all(|(b, w)| w == 0.0 || *b == 1 || *b == 2));
        }
    }
}
