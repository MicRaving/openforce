// SPDX-License-Identifier: GPL-3.0-or-later
//! Local refinement of a low-poly face (FACE-01-14, WP-F7): a shipped hero mouth has 6-10
//! vertices and an NPC's 2-4, so the lip shapes ([`crate::shapes`]) have nothing to bend. This
//! splits the triangles near the mouth and the eyes into four, twice, **without** any other mesh
//! (it does not depend on the HD conversion), so with `hd_models` off the face still has enough
//! vertices for lip spread and round to read.
//!
//! Midpoints are placed exactly on the old edges (no smoothing): the rest pose is unchanged and
//! only the deformation gets finer. The border of the region is closed red-green: a triangle with
//! two or three split edges is split into four, one with a single split edge into two, so no
//! crack opens. Edges are matched by **position**, not by vertex index, because a UV seam
//! duplicates the vertices of one edge and both copies must get a midpoint at the same place.
//!
//! The recipe is a function of the rig's landmarks ([`RefineSpec::for_rig`]) and the mesh, so it
//! is deterministic, takes about a millisecond, and is applied at load; new vertices are
//! appended after the original ones and every per-vertex attribute (position, normal, UV, skin
//! weights, head weight) comes from its two parents with [`Refined::extend`].

use crate::head::HeadMesh;
use crate::rig::FaceRig;
use crate::v3::{self, V3};
use std::collections::{HashMap, HashSet};

/// Radius of the mouth region, in mouth widths (corner to corner), around the lip line's centre.
pub const MOUTH_RADIUS_WIDTHS: f32 = 0.8;
/// Radius of each eye region, in eye radii (an eye's radius is 0.28 of half the eye distance).
pub const EYE_RADIUS_RADII: f32 = 1.6;
/// Triangles with no edge longer than this many mouth widths are already fine enough.
pub const MAX_EDGE_WIDTHS: f32 = 0.125;
/// The second level's regions are this much smaller than the first's, so the density falls off.
pub const SECOND_LEVEL_SCALE: f32 = 0.7;

/// Which triangles get split: spheres in bind space and the number of levels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct RefineSpec {
    pub levels: u8,
    pub mouth: V3,
    pub mouth_radius: f32,
    pub eyes: [V3; 2],
    pub eye_radius: f32,
    /// A triangle whose longest edge is not longer than this is fine enough and is not split.
    pub max_edge: f32,
}

impl RefineSpec {
    /// The default recipe for a rig: two levels over the mouth and both eyes.
    pub fn for_rig(rig: &FaceRig) -> Self {
        let l = &rig.landmarks;
        let width =
            v3::len(v3::sub(l.mouth_left.pos, l.mouth_right.pos)).max(0.24 * rig.head_width);
        let half_eyes = 0.5 * v3::len(v3::sub(l.eye_left.pos, l.eye_right.pos));
        Self {
            levels: 2,
            mouth: l.mouth_centre.pos,
            mouth_radius: MOUTH_RADIUS_WIDTHS * width,
            eyes: [l.eye_left.pos, l.eye_right.pos],
            eye_radius: EYE_RADIUS_RADII * 0.28 * half_eyes,
            max_edge: MAX_EDGE_WIDTHS * width,
        }
    }

    fn inside(&self, p: V3, scale: f32) -> bool {
        v3::len(v3::sub(p, self.mouth)) <= self.mouth_radius * scale
            || self
                .eyes
                .iter()
                .any(|e| v3::len(v3::sub(p, *e)) <= self.eye_radius * scale)
    }
}

/// The result: the new triangle list and how to get the new vertices.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Refined {
    /// Vertices before refinement; the new ones are numbered from here.
    pub original: u32,
    /// New vertex `original + i` is the midpoint of `parents[i]`; a parent may itself be new
    /// (the second level), always an earlier one.
    pub parents: Vec<(u32, u32)>,
    /// The whole triangle list after refinement (untouched triangles included).
    pub triangles: Vec<[u32; 3]>,
}

impl Refined {
    /// `values` (one per original vertex) extended with the new vertices, each the `mix` of its
    /// parents' values.
    pub fn extend<T: Copy>(&self, values: &[T], mix: impl Fn(T, T) -> T) -> Vec<T> {
        let mut out = values.to_vec();
        for &(a, b) in &self.parents {
            if let (Some(&x), Some(&y)) = (out.get(a as usize), out.get(b as usize)) {
                out.push(mix(x, y));
            } else if let Some(&x) = out.get(a as usize) {
                out.push(x);
            }
        }
        out
    }

    /// Midpoint positions of the extended vertex list.
    pub fn positions(&self, positions: &[V3]) -> Vec<V3> {
        self.extend(positions, |a, b| v3::lerp(a, b, 0.5))
    }

    /// Number of vertices added.
    pub fn added(&self) -> usize {
        self.parents.len()
    }
}

/// Welded vertex ids: vertices at the same place (a UV seam's copies) share one.
fn welded(positions: &[V3]) -> Vec<u32> {
    let mut ids: HashMap<[i64; 3], u32> = HashMap::new();
    positions
        .iter()
        .map(|p| {
            let key = p.map(|v| (f64::from(v) * 1.0e5).round() as i64);
            let next = ids.len() as u32;
            *ids.entry(key).or_insert(next)
        })
        .collect()
}

fn edge_key(w: &[u32], a: u32, b: u32) -> (u32, u32) {
    let (x, y) = (
        w.get(a as usize).copied().unwrap_or(a),
        w.get(b as usize).copied().unwrap_or(b),
    );
    (x.min(y), x.max(y))
}

/// Refine `triangles` (indices into `positions`) by `spec`. `weight` (one per vertex, e.g. the
/// head-bone weight) limits the split to triangles whose mean weight is at least 0.5; `None`
/// takes every triangle.
pub fn refine(
    spec: &RefineSpec,
    positions: &[V3],
    triangles: &[[u32; 3]],
    weight: Option<&[f32]>,
) -> Refined {
    let original = positions.len() as u32;
    let mut pos: Vec<V3> = positions.to_vec();
    let mut parents: Vec<(u32, u32)> = Vec::new();
    let mut tris: Vec<[u32; 3]> = triangles.to_vec();
    let at = |pos: &[V3], i: u32| pos.get(i as usize).copied().unwrap_or([0.0; 3]);
    for level in 1..=spec.levels {
        let scale = if level == 1 { 1.0 } else { SECOND_LEVEL_SCALE };
        let weld = welded(&pos);
        let mut red: Vec<bool> = tris
            .iter()
            .map(|t| {
                let w = weight.map_or(1.0, |w| {
                    t.iter()
                        .map(|&i| w.get(i as usize).copied().unwrap_or(1.0))
                        .sum::<f32>()
                        / 3.0
                });
                if w < 0.5 {
                    return false;
                }
                let [a, b, c] = t.map(|i| at(&pos, i));
                // Already fine enough (a dense head such as Rohen's): leave it.
                let longest = v3::len(v3::sub(a, b))
                    .max(v3::len(v3::sub(b, c)))
                    .max(v3::len(v3::sub(c, a)));
                if longest <= spec.max_edge {
                    return false;
                }
                let centroid = v3::scale(v3::add(v3::add(a, b), c), 1.0 / 3.0);
                [a, b, c, centroid].iter().any(|&p| spec.inside(p, scale))
            })
            .collect();
        // Red-green closure: edges of red triangles are split; any other triangle with two or
        // three split edges turns red (to a fixed point), one split edge makes it green.
        let mut split: HashSet<(u32, u32)> = HashSet::new();
        loop {
            split.clear();
            for (t, _) in tris.iter().zip(&red).filter(|(_, r)| **r) {
                for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                    split.insert(edge_key(&weld, a, b));
                }
            }
            let mut changed = false;
            for (t, r) in tris.iter().zip(red.iter_mut()) {
                if *r {
                    continue;
                }
                let n = [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])]
                    .iter()
                    .filter(|&&(a, b)| split.contains(&edge_key(&weld, a, b)))
                    .count();
                if n >= 2 {
                    *r = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        if split.is_empty() {
            continue;
        }
        let mut mids: HashMap<(u32, u32), u32> = HashMap::new();
        let mut mid = |a: u32, b: u32, pos: &mut Vec<V3>, parents: &mut Vec<(u32, u32)>| -> u32 {
            let key = (a.min(b), a.max(b));
            *mids.entry(key).or_insert_with(|| {
                let id = pos.len() as u32;
                let m = v3::lerp(
                    pos.get(a as usize).copied().unwrap_or([0.0; 3]),
                    pos.get(b as usize).copied().unwrap_or([0.0; 3]),
                    0.5,
                );
                pos.push(m);
                parents.push((a, b));
                id
            })
        };
        let mut next: Vec<[u32; 3]> = Vec::with_capacity(tris.len() + tris.len() / 2);
        for (t, &is_red) in tris.iter().zip(&red) {
            let [a, b, c] = *t;
            if is_red {
                let ab = mid(a, b, &mut pos, &mut parents);
                let bc = mid(b, c, &mut pos, &mut parents);
                let ca = mid(c, a, &mut pos, &mut parents);
                next.extend([[a, ab, ca], [b, bc, ab], [c, ca, bc], [ab, bc, ca]]);
                continue;
            }
            let s = [
                split.contains(&edge_key(&weld, a, b)),
                split.contains(&edge_key(&weld, b, c)),
                split.contains(&edge_key(&weld, c, a)),
            ];
            match s {
                [true, false, false] => {
                    let m = mid(a, b, &mut pos, &mut parents);
                    next.extend([[a, m, c], [m, b, c]]);
                }
                [false, true, false] => {
                    let m = mid(b, c, &mut pos, &mut parents);
                    next.extend([[a, b, m], [a, m, c]]);
                }
                [false, false, true] => {
                    let m = mid(c, a, &mut pos, &mut parents);
                    next.extend([[a, b, m], [m, b, c]]);
                }
                _ => next.push(*t),
            }
        }
        tris = next;
    }
    Refined {
        original,
        parents,
        triangles: tris,
    }
}

/// The most vertices a head's refinement may add (a head with a sparse forehead or a big
/// face texture would otherwise cost a thousand).
pub const MAX_ADDED: usize = 400;

/// [`refine`], shrinking the regions (by a fifth each time, at most ten times) until at most
/// `max_added` vertices are added; the smallest result is returned if even that is over.
pub fn refine_capped(
    spec: &RefineSpec,
    positions: &[V3],
    triangles: &[[u32; 3]],
    weight: Option<&[f32]>,
    max_added: usize,
) -> Refined {
    let mut s = *spec;
    let mut r = refine(&s, positions, triangles, weight);
    for _ in 0..10 {
        if r.added() <= max_added {
            break;
        }
        s.mouth_radius *= 0.8;
        s.eye_radius *= 0.8;
        r = refine(&s, positions, triangles, weight);
    }
    r
}

/// A head mesh refined by the rig's default recipe: positions, UVs and head weights of the new
/// vertices come from their parents (appended after the originals; `submeshes` keep describing
/// the original ranges).
pub fn refine_head(head: &HeadMesh, rig: &FaceRig) -> (HeadMesh, Refined) {
    let r = refine_capped(
        &RefineSpec::for_rig(rig),
        &head.positions,
        &head.triangles,
        Some(&head.head_weight),
        MAX_ADDED,
    );
    let out = HeadMesh {
        positions: r.positions(&head.positions),
        uvs: r.extend(&head.uvs, |a, b| [0.5 * (a[0] + b[0]), 0.5 * (a[1] + b[1])]),
        triangles: r.triangles.clone(),
        head_weight: r.extend(&head.head_weight, |a, b| 0.5 * (a + b)),
        submeshes: head.submeshes.clone(),
        face_texture: head.face_texture.clone(),
        face_submesh: head.face_submesh,
        jaw_bones: head.jaw_bones.clone(),
    };
    (out, r)
}

#[cfg(test)]
#[allow(clippy::indexing_slicing, clippy::unwrap_used, clippy::expect_used)]
mod tests {
    use super::*;

    /// A flat grid of `n x n` quads in the z = 0 plane, two triangles each, with UV-seam copies
    /// down the middle column (the vertices at x = n/2 exist twice).
    fn grid(n: u32) -> (Vec<V3>, Vec<[u32; 3]>) {
        let mut pos = Vec::new();
        let mut tris = Vec::new();
        let mid = n / 2;
        let mut id = HashMap::new();
        let mut vertex = |x: u32, y: u32, right: bool, pos: &mut Vec<V3>| -> u32 {
            let key = (x, y, x == mid && right);
            *id.entry(key).or_insert_with(|| {
                pos.push([x as f32, y as f32, 0.0]);
                pos.len() as u32 - 1
            })
        };
        for y in 0..n {
            for x in 0..n {
                let right = x >= mid;
                let a = vertex(x, y, right, &mut pos);
                let b = vertex(x + 1, y, right, &mut pos);
                let c = vertex(x + 1, y + 1, right, &mut pos);
                let d = vertex(x, y + 1, right, &mut pos);
                tris.push([a, b, c]);
                tris.push([a, c, d]);
            }
        }
        (pos, tris)
    }

    fn spec_at(x: f32, y: f32, r: f32) -> RefineSpec {
        RefineSpec {
            levels: 2,
            mouth: [x, y, 0.0],
            mouth_radius: r,
            eyes: [[1.0e6, 0.0, 0.0]; 2],
            eye_radius: 0.0,
            max_edge: 0.0,
        }
    }

    /// Every undirected edge of the welded mesh is shared by at most two triangles, and a
    /// boundary edge never has a T-junction: no vertex lies in the interior of another edge.
    fn assert_crack_free(pos: &[V3], tris: &[[u32; 3]]) {
        let w = welded(pos);
        let mut count: HashMap<(u32, u32), u32> = HashMap::new();
        for t in tris {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                *count.entry(edge_key(&w, a, b)).or_default() += 1;
            }
        }
        assert!(count.values().all(|&c| c <= 2), "an edge with 3 triangles");
        // T-junction test: a welded vertex strictly inside a triangle edge of another triangle.
        let verts: HashSet<u32> = tris.iter().flatten().map(|&i| w[i as usize]).collect();
        let mut first: HashMap<u32, V3> = HashMap::new();
        for (i, p) in pos.iter().enumerate() {
            first.entry(w[i]).or_insert(*p);
        }
        for t in tris {
            for (a, b) in [(t[0], t[1]), (t[1], t[2]), (t[2], t[0])] {
                let (pa, pb) = (pos[a as usize], pos[b as usize]);
                let ab = v3::sub(pb, pa);
                let l2 = v3::dot(ab, ab);
                for v in &verts {
                    if *v == w[a as usize] || *v == w[b as usize] {
                        continue;
                    }
                    let p = first[v];
                    let s = v3::dot(v3::sub(p, pa), ab) / l2;
                    if s > 1e-4 && s < 1.0 - 1e-4 {
                        let on = v3::len(v3::sub(v3::add(pa, v3::scale(ab, s)), p));
                        assert!(on > 1e-4, "T-junction: vertex {v} on edge {a}-{b}");
                    }
                }
            }
        }
    }

    #[test]
    fn refines_locally_without_cracks_over_a_seam() {
        let (pos, tris) = grid(8);
        // The region straddles the seam column (x = 4) and ends inside the grid.
        let r = refine(&spec_at(4.0, 4.0, 1.6), &pos, &tris, None);
        assert!(r.added() > 0);
        assert!(r.triangles.len() > tris.len());
        assert!(r.triangles.len() < 8 * tris.len(), "stays local");
        let all = r.positions(&pos);
        assert_eq!(all.len(), pos.len() + r.added());
        assert_crack_free(&all, &r.triangles);
    }

    #[test]
    fn area_is_preserved_and_far_triangles_are_untouched() {
        let (pos, tris) = grid(8);
        let r = refine(&spec_at(2.0, 2.0, 1.2), &pos, &tris, None);
        let all = r.positions(&pos);
        let area = |ts: &[[u32; 3]]| -> f32 {
            ts.iter()
                .map(|t| {
                    let (a, b, c) = (all[t[0] as usize], all[t[1] as usize], all[t[2] as usize]);
                    0.5 * v3::len(v3::cross(v3::sub(b, a), v3::sub(c, a)))
                })
                .sum()
        };
        assert!((area(&r.triangles) - area(&tris)).abs() < 1e-3);
        // A triangle in the far corner is kept as it was.
        assert!(r.triangles.contains(&[
            tris[tris.len() - 2][0],
            tris[tris.len() - 2][1],
            tris[tris.len() - 2][2]
        ]));
    }

    #[test]
    fn weights_and_uvs_come_from_the_parents() {
        let (pos, tris) = grid(4);
        let r = refine(&spec_at(2.0, 2.0, 1.5), &pos, &tris, None);
        let w: Vec<f32> = (0..pos.len()).map(|i| i as f32).collect();
        let ext = r.extend(&w, |a, b| 0.5 * (a + b));
        for (k, &(a, b)) in r.parents.iter().enumerate() {
            let want = 0.5 * (ext[a as usize] + ext[b as usize]);
            assert!((ext[pos.len() + k] - want).abs() < 1e-6);
        }
    }

    #[test]
    fn nothing_in_range_changes_nothing() {
        let (pos, tris) = grid(4);
        let r = refine(&spec_at(100.0, 100.0, 1.0), &pos, &tris, None);
        assert_eq!(r.added(), 0);
        assert_eq!(r.triangles, tris);
    }

    #[test]
    fn low_weight_triangles_are_left_alone() {
        let (pos, tris) = grid(4);
        let w = vec![0.0; pos.len()];
        let r = refine(&spec_at(2.0, 2.0, 5.0), &pos, &tris, Some(&w));
        assert_eq!(r.added(), 0);
    }
}
