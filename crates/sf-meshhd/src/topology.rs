// SPDX-License-Identifier: GPL-3.0-or-later
//! The **welded corner mesh**: the working topology the subdivision runs on.
//!
//! One `MsbDocument::SubMesh` is welded by **position** into a shared vertex list, and the UV is
//! carried **per face corner** (`3 * triangles` values). Welding by position and not by UV is
//! what stops a texture seam from becoming a geometric boundary — the defect of the Blender/FBX
//! path (`docs/spec/ASSETS-03-HDMESH.md`, ASSETS-03-2). Skin influences live on the welded
//! vertices, resolved from the MSB `+0x18`/`+0x24` bytes through the paired `.bsi` map
//! (`ASSETS-03-5`).

use std::collections::BTreeMap;

use sf_assets::msb::{MeshVertex, SubMesh};

/// The default weld distance in mesh units: two vertices closer than this are the same vertex.
pub const DEFAULT_WELD_EPSILON: f32 = 1.0e-4;

/// Up to four skin influences: a `.bor` bone id and its weight. Weights are renormalised to 1
/// whenever they leave [`Skin4::ZERO`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Skin4 {
    pub bone: [u32; 4],
    pub weight: [f32; 4],
}

impl Skin4 {
    pub const ZERO: Skin4 = Skin4 {
        bone: [0; 4],
        weight: [0.0; 4],
    };

    /// No influence at all (a static vertex).
    pub fn is_zero(&self) -> bool {
        self.weight.iter().all(|w| *w == 0.0)
    }

    /// The same influences with the weights scaled to sum to 1 (a zero stays zero).
    pub fn normalised(&self) -> Skin4 {
        let total: f32 = self.weight.iter().sum();
        if !total.is_finite() || total <= 0.0 {
            return Skin4::ZERO;
        }
        let mut out = *self;
        for w in &mut out.weight {
            *w /= total;
        }
        out
    }
}

/// Combine a weighted set of influences (a subdivision stencil's `(vertex skin, weight)` terms)
/// into one: the contributions are merged **by bone id**, the four heaviest are kept and the
/// weights renormalised (`ASSETS-03-5`). Deterministic: ties break on the bone id.
pub fn blend_influences(terms: &[(Skin4, f32)]) -> Skin4 {
    let mut acc: BTreeMap<u32, f32> = BTreeMap::new();
    for (skin, scale) in terms {
        if !scale.is_finite() || *scale <= 0.0 {
            continue;
        }
        for k in 0..4 {
            let bone = skin.bone.get(k).copied().unwrap_or(0);
            let weight = skin.weight.get(k).copied().unwrap_or(0.0);
            if weight <= 0.0 {
                continue;
            }
            *acc.entry(bone).or_insert(0.0) += weight * scale;
        }
    }
    let mut pairs: Vec<(u32, f32)> = acc.into_iter().collect();
    pairs.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let mut out = Skin4::ZERO;
    for (i, (bone, weight)) in pairs.iter().take(4).enumerate() {
        if let (Some(b), Some(w)) = (out.bone.get_mut(i), out.weight.get_mut(i)) {
            *b = *bone;
            *w = *weight;
        }
    }
    out.normalised()
}

/// A welded triangle mesh with per-corner UVs and per-vertex skin.
#[derive(Clone, Debug, PartialEq)]
pub struct CornerMesh {
    /// Welded positions.
    pub positions: Vec<[f32; 3]>,
    /// Skin influences, parallel to `positions` (all zero for a static mesh).
    pub skin: Vec<Skin4>,
    /// Faces as welded position indices.
    pub faces: Vec<[u32; 3]>,
    /// Per-corner UVs, `3 * faces.len()` values in face order.
    pub uv: Vec<[f32; 2]>,
    /// Whether any vertex carries a skin influence.
    pub has_skin: bool,
    /// The source's own per-corner normals (unit length, `3 * faces.len()` values), as the
    /// artist split them: equal across a smooth edge, different across a hard one. Empty for a
    /// mesh the subdivision produced.
    pub normals: Vec<[f32; 3]>,
}

impl CornerMesh {
    /// The number of triangles.
    pub fn triangle_count(&self) -> usize {
        self.faces.len()
    }

    /// The UV of one corner (`face * 3 + corner`), or `[0, 0]` when out of range.
    pub fn corner_uv(&self, face: usize, corner: usize) -> [f32; 2] {
        self.uv
            .get(face.saturating_mul(3).saturating_add(corner))
            .copied()
            .unwrap_or([0.0, 0.0])
    }

    /// Weld one `.msb` submesh by position. `bone_map` is the paired `.bsi` local-index map
    /// (`local index → bone id`); `None` builds a static mesh.
    pub fn from_submesh(sm: &SubMesh, bone_map: Option<&[u32]>, weld_eps: f32) -> CornerMesh {
        Self::weld(sm, weld_eps, |v| resolve_skin(v, bone_map), false)
    }

    /// Weld one submesh of an **animated object** (OBJECT-01-02): each vertex's `+0x24` field is
    /// its skinned-vertex number, and `table[number]` its influences on the `.bor` skeleton (the
    /// engine's skin entry). Vertices are welded only when their influences agree, so two parts
    /// that touch at a seam but hang on different bones (a chest's lid and box at the hinge) stay
    /// apart, as the engine keeps them apart by number; a number outside the table is static.
    pub fn from_submesh_numbered(sm: &SubMesh, table: &[Skin4], weld_eps: f32) -> CornerMesh {
        Self::weld(
            sm,
            weld_eps,
            |v| {
                table
                    .get(u32::from_le_bytes(v.bone_indices) as usize)
                    .copied()
                    .unwrap_or(Skin4::ZERO)
            },
            true,
        )
    }

    fn weld(
        sm: &SubMesh,
        weld_eps: f32,
        resolve: impl Fn(&MeshVertex) -> Skin4,
        by_skin: bool,
    ) -> CornerMesh {
        let eps = if weld_eps.is_finite() && weld_eps > 0.0 {
            weld_eps
        } else {
            DEFAULT_WELD_EPSILON
        };
        // The weld key: the rounded position, plus the influences when they must agree.
        let mut lookup: BTreeMap<([i64; 3], [u32; 8]), u32> = BTreeMap::new();
        let mut positions: Vec<[f32; 3]> = Vec::new();
        let mut skin: Vec<Skin4> = Vec::new();
        // Source vertex index → welded index, so a face can be remapped.
        let mut remap: Vec<u32> = Vec::with_capacity(sm.vertices.len());
        let mut has_skin = false;

        for v in &sm.vertices {
            let position = finite3(v.position);
            let vertex_skin = resolve(v);
            let skin_key = if by_skin {
                let w = vertex_skin.weight.map(f32::to_bits);
                let b = vertex_skin.bone;
                [b[0], b[1], b[2], b[3], w[0], w[1], w[2], w[3]]
            } else {
                [0; 8]
            };
            let key = (
                [
                    (position[0] / eps).round() as i64,
                    (position[1] / eps).round() as i64,
                    (position[2] / eps).round() as i64,
                ],
                skin_key,
            );
            if !vertex_skin.is_zero() {
                has_skin = true;
            }
            match lookup.get(&key).copied() {
                Some(existing) => {
                    remap.push(existing);
                    // A weld keeps the first position and averages the influences.
                    if let Some(existing_skin) = skin.get(existing as usize).copied() {
                        let merged = blend_influences(&[(existing_skin, 1.0), (vertex_skin, 1.0)]);
                        if let Some(slot) = skin.get_mut(existing as usize) {
                            *slot = merged;
                        }
                    }
                }
                None => {
                    let index = u32::try_from(positions.len()).unwrap_or(u32::MAX);
                    lookup.insert(key, index);
                    positions.push(position);
                    skin.push(vertex_skin);
                    remap.push(index);
                }
            }
        }

        let mut faces: Vec<[u32; 3]> = Vec::with_capacity(sm.triangles.len());
        let mut uv: Vec<[f32; 2]> = Vec::with_capacity(sm.triangles.len().saturating_mul(3));
        let mut normals: Vec<[f32; 3]> = Vec::with_capacity(uv.capacity());
        for tri in &sm.triangles {
            let [a, b, c] = tri.indices;
            let (Some(&wa), Some(&wb), Some(&wc)) = (
                remap.get(a as usize),
                remap.get(b as usize),
                remap.get(c as usize),
            ) else {
                continue;
            };
            if wa == wb || wb == wc || wa == wc {
                continue;
            }
            faces.push([wa, wb, wc]);
            for index in [a, b, c] {
                let source = sm.vertices.get(index as usize);
                uv.push(source.map(|v| finite2(v.uv)).unwrap_or([0.0, 0.0]));
                normals.push(source.map(|v| unit(finite3(v.normal))).unwrap_or([0.0; 3]));
            }
        }

        CornerMesh {
            positions,
            skin,
            faces,
            uv,
            has_skin,
            normals,
        }
    }

    /// Rebuild a `CornerMesh` from a list of `(position, skin)` vertices, faces and per-corner
    /// UVs. Used by the subdivision to emit its result; the caller guarantees the lengths.
    pub fn from_parts(
        positions: Vec<[f32; 3]>,
        skin: Vec<Skin4>,
        faces: Vec<[u32; 3]>,
        uv: Vec<[f32; 2]>,
        has_skin: bool,
    ) -> CornerMesh {
        CornerMesh {
            positions,
            skin,
            faces,
            uv,
            has_skin,
            normals: Vec::new(),
        }
    }

    /// The source normal of one corner, when the mesh carries usable ones (non-zero).
    pub fn source_normal(&self, face: usize, corner: usize) -> Option<[f32; 3]> {
        if self.normals.len() != self.faces.len().saturating_mul(3) {
            return None;
        }
        self.normals
            .get(face.saturating_mul(3).saturating_add(corner))
            .copied()
            .filter(|n| n.iter().any(|c| *c != 0.0))
    }
}

/// `v` scaled to unit length, or zero when it has none.
fn unit(v: [f32; 3]) -> [f32; 3] {
    let l = (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt();
    if l > 1e-12 && l.is_finite() {
        [v[0] / l, v[1] / l, v[2] / l]
    } else {
        [0.0; 3]
    }
}

/// Resolve one source vertex's influences through a `.bsi` local-index map.
pub(crate) fn resolve_skin(v: &MeshVertex, bone_map: Option<&[u32]>) -> Skin4 {
    let Some(map) = bone_map else {
        return Skin4::ZERO;
    };
    // The static sentinel (`ff ff ff ff`) is not four equally weighted bones; a mesh without a
    // `.bsi` (or a rigidly bound object) is static for the HD path.
    if v.is_static_weighted() {
        return Skin4::ZERO;
    }
    let mut out = Skin4::ZERO;
    for k in 0..4 {
        let local = v.bone_indices.get(k).copied().unwrap_or(0) as usize;
        let weight = v.weights.get(k).copied().unwrap_or(0) as f32 / 255.0;
        let bone = map.get(local).copied().unwrap_or(0);
        if let (Some(b), Some(w)) = (out.bone.get_mut(k), out.weight.get_mut(k)) {
            *b = bone;
            *w = weight;
        }
    }
    out.normalised()
}

fn finite3(p: [f32; 3]) -> [f32; 3] {
    [
        if p[0].is_finite() { p[0] } else { 0.0 },
        if p[1].is_finite() { p[1] } else { 0.0 },
        if p[2].is_finite() { p[2] } else { 0.0 },
    ]
}

fn finite2(p: [f32; 2]) -> [f32; 2] {
    [
        if p[0].is_finite() { p[0] } else { 0.0 },
        if p[1].is_finite() { p[1] } else { 0.0 },
    ]
}
