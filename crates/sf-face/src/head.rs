// SPDX-License-Identifier: GPL-3.0-or-later
//! The head of a figure mesh (FACE-01-01): the vertices the skeleton's head bone carries, found
//! from the mesh's local bone palette (`.bsi`) and the skeleton's bone names (`.bor`).
//!
//! A shipped head is never a separate bone chain: every figure skeleton has one `<bip> Head`
//! bone (plus `HeadNub` and, on some rigs, ponytail bones), no lip or eyelid bones; a few
//! (the dryad, Fial Darg, the kithar, the toad) hang a jaw bone under it, which joins the fit region
//! ([`jaw_bones`], FACE-02-26). Hero
//! heads are separate meshes (`figure_hero_<sex>_head_*`, one submesh, ~190-210 vertices); unit
//! and NPC figures carry the head inside the body mesh (60-700 head vertices).

use sf_assets::{BorDocument, BsiDocument, MsbDocument};

/// Is this skeleton bone the head bone? (`Bip_hero Head`, `bip_elf_mage Head`, `Bip01 Head`.)
pub fn is_head_bone(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    lower.ends_with(" head")
}

/// The head part of one figure mesh, flattened over its submeshes.
#[derive(Clone, Debug, Default)]
pub struct HeadMesh {
    /// Bind-space positions of every vertex of the submeshes that hold head vertices.
    pub positions: Vec<[f32; 3]>,
    pub uvs: Vec<[f32; 2]>,
    pub triangles: Vec<[u32; 3]>,
    /// Weight of the head bone and its jaw bones on each vertex (0..1).
    pub head_weight: Vec<f32>,
    /// `(submesh index, first flattened vertex, vertex count)` of each submesh taken.
    pub submeshes: Vec<(usize, u32, u32)>,
    /// Texture of the submesh with the most head vertices (the face texture).
    pub face_texture: Option<String>,
    /// The submesh index with the most head vertices.
    pub face_submesh: Option<usize>,
    /// The jaw bones' names ([`jaw_bones`], FACE-02-26). A mesh with other bones (the HD file, whose bones have no
    /// parents) finds its jaw bones by these names.
    pub jaw_bones: Vec<String>,
}

/// A head bone's descendant is a jaw when the vertices it carries the larger share of sit in
/// the front half of the head (their mean at most this share of the head's depth behind its
/// front, along `-y`; FACE-02-26, ours: jaws 0.13-0.25, hair 0.37 and back).
pub const JAW_FRONT_MAX: f32 = 0.5;
/// ... and in the lower half of the head's height (their mean between its bottom and this
/// share of its height; ours: jaws 0.03-0.30, beards and hood flaps hang below 0, antennae 0.83
/// and up).
pub const JAW_HEIGHT_MAX: f32 = 0.5;

/// The jaw bones of a figure (FACE-02-26): the descendants of a head bone in the skeleton's
/// forest that are skinned into the face - some vertex carries both them and a head bone - and
/// carry the larger share of vertices whose mean lies within the head's width and in its front
/// lower quarter ([`JAW_FRONT_MAX`], [`JAW_HEIGHT_MAX`]); the head's box is that of the vertices
/// the head bone carries at least half of. Ponytails, hair strands, beards and hood flaps hang
/// behind or below; a beast's rigid jaw (the kithar, Fial Darg, the toad) shares no vertex with
/// the head; neither joins it. Bone indices in the `.bor`'s file order; empty when the forest
/// does not close, and when the descendants carry more vertices than the head bone (a body
/// hung under a bone named `Head`).
pub fn jaw_bones(msb: &MsbDocument, bsi: &BsiDocument, bor: &BorDocument) -> Vec<usize> {
    let names = bor.bone_names();
    let Ok(forest) = bor.forest() else {
        return Vec::new();
    };
    let heads: Vec<usize> = (0..names.len())
        .filter(|i| names.get(*i).is_some_and(|n| is_head_bone(n)))
        .collect();
    let mut below: Vec<usize> = Vec::new();
    let mut stack: Vec<usize> = heads
        .iter()
        .flat_map(|h| forest.children(*h).iter().copied())
        .collect();
    while let Some(b) = stack.pop() {
        if !below.contains(&b) && !heads.contains(&b) {
            below.push(b);
            stack.extend(forest.children(b).iter().copied());
        }
    }
    if below.is_empty() {
        return Vec::new();
    }
    // Each vertex's major bone (the larger share, >= half), the head box and the sums; and
    // the bones skinned together with a head bone on some vertex.
    let mut sums: Vec<([f32; 3], usize)> = vec![([0.0; 3], 0); names.len()];
    let mut blended = vec![false; names.len()];
    let mut lo = [f32::MAX; 3];
    let mut hi = [f32::MIN; 3];
    for (s, sub) in msb.submeshes.iter().enumerate() {
        let map = bsi.map(s).unwrap_or(&[]);
        for v in &sub.vertices {
            let total: f32 = v.weights.iter().map(|&w| f32::from(w)).sum();
            if total <= 0.0 {
                continue;
            }
            let bones = || {
                v.weights
                    .iter()
                    .zip(v.bone_indices)
                    .filter(|(w, _)| **w > 0)
                    .filter_map(|(_, b)| map.get(usize::from(b)).map(|id| *id as usize))
            };
            if bones().any(|id| heads.contains(&id)) {
                for id in bones() {
                    if let Some(slot) = blended.get_mut(id) {
                        *slot = true;
                    }
                }
            }
            for (&w, b) in v.weights.iter().zip(v.bone_indices) {
                if f32::from(w) / total < 0.5 {
                    continue;
                }
                let Some(id) = map.get(usize::from(b)).map(|id| *id as usize) else {
                    continue;
                };
                if heads.contains(&id) {
                    for ((l, h), &p) in lo.iter_mut().zip(hi.iter_mut()).zip(&v.position) {
                        *l = l.min(p);
                        *h = h.max(p);
                    }
                }
                if let Some((sum, n)) = sums.get_mut(id) {
                    for (a, &p) in sum.iter_mut().zip(&v.position) {
                        *a += p;
                    }
                    *n += 1;
                }
            }
        }
    }
    let ([left, front_y, bottom], [right, back_y, top]) = (lo, hi);
    let (width, depth, height) = (right - left, back_y - front_y, top - bottom);
    if !(width > 0.0 && depth > 0.0 && height > 0.0) {
        return Vec::new();
    }
    // A head bone whose descendants carry more than it does is the root of a body (the giant
    // spider hangs its legs under `53 Head`): it has no jaw.
    let carried = |bones: &[usize]| -> usize {
        bones
            .iter()
            .filter_map(|b| sums.get(*b))
            .map(|(_, n)| *n)
            .sum()
    };
    if carried(&below) > carried(&heads) {
        return Vec::new();
    }
    let mut jaws: Vec<usize> = below
        .into_iter()
        .filter(|b| {
            let Some(&(sum, n)) = sums.get(*b) else {
                return false;
            };
            if n == 0 || !blended.get(*b).copied().unwrap_or(false) {
                return false;
            }
            let [x, y, z] = sum.map(|a| a / n as f32);
            let side = (x - left) / width;
            let front = (y - front_y) / depth;
            let up = (z - bottom) / height;
            (0.0..=1.0).contains(&side)
                && front <= JAW_FRONT_MAX
                && (0.0..=JAW_HEIGHT_MAX).contains(&up)
        })
        .collect();
    jaws.sort_unstable();
    jaws
}

impl HeadMesh {
    /// Extract from a mesh, its palette and its skeleton. Submeshes with no head vertex are
    /// skipped; an empty result means the figure has no head bone (a building, a beast without
    /// a `Head` bone name). The head weight is the head bone's and its jaw bones' together
    /// ([`jaw_bones`], FACE-02-26).
    pub fn extract(msb: &MsbDocument, bsi: &BsiDocument, bor: &BorDocument) -> Self {
        let names = bor.bone_names();
        let jaws = jaw_bones(msb, bsi, bor);
        let mut out = Self {
            jaw_bones: jaws.iter().filter_map(|j| names.get(*j).cloned()).collect(),
            ..Self::default()
        };
        let mut best = 0usize;
        for (s, sub) in msb.submeshes.iter().enumerate() {
            let map = bsi.map(s).unwrap_or(&[]);
            // The share of the bones `pick` accepts on one vertex.
            let share = |v: &sf_assets::MeshVertex, pick: &dyn Fn(usize) -> bool| -> f32 {
                let total: f32 = v.weights.iter().map(|&w| f32::from(w)).sum();
                let part: f32 = v
                    .weights
                    .iter()
                    .zip(v.bone_indices)
                    .filter(|(_, b)| {
                        map.get(usize::from(*b))
                            .is_some_and(|id| pick(*id as usize))
                    })
                    .map(|(&w, _)| f32::from(w))
                    .sum();
                if total > 0.0 {
                    part / total
                } else {
                    0.0
                }
            };
            let is_head =
                |id: usize| jaws.contains(&id) || names.get(id).is_some_and(|n| is_head_bone(n));
            let weights: Vec<f32> = sub.vertices.iter().map(|v| share(v, &is_head)).collect();
            let on_head = weights.iter().filter(|&&w| w >= 0.5).count();
            if on_head == 0 {
                continue;
            }
            let base = out.positions.len() as u32;
            out.submeshes.push((s, base, sub.vertices.len() as u32));
            for v in &sub.vertices {
                out.positions.push(v.position);
                out.uvs.push(v.uv);
            }
            out.head_weight.extend(weights);
            for t in &sub.triangles {
                out.triangles.push(t.indices.map(|i| base + u32::from(i)));
            }
            if on_head > best {
                best = on_head;
                out.face_texture = sub.material_texture_name();
                out.face_submesh = Some(s);
            }
        }
        out
    }

    /// Number of vertices mostly on the head bone.
    pub fn head_vertex_count(&self) -> usize {
        self.head_weight.iter().filter(|&&w| w >= 0.5).count()
    }

    /// Bounding box of the head vertices (`None` without any).
    pub fn head_box(&self) -> Option<([f32; 3], [f32; 3])> {
        let mut lo = [f32::MAX; 3];
        let mut hi = [f32::MIN; 3];
        let mut any = false;
        for (p, w) in self.positions.iter().zip(&self.head_weight) {
            if *w < 0.5 {
                continue;
            }
            any = true;
            for ((l, h), &v) in lo.iter_mut().zip(hi.iter_mut()).zip(p) {
                *l = l.min(v);
                *h = h.max(v);
            }
        }
        any.then_some((lo, hi))
    }
}
