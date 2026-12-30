// SPDX-License-Identifier: GPL-3.0-or-later
//! A head whose skin is cut out of the host's converted model (ours; `docs/spec/FACE-02.md`
//! FACE-02-72, contract version 3).
//!
//! The skin's corners are places on the triangles the game draws: position, normal, uv and bones
//! are read off them here, and each skin piece wears the material of the submesh it lies on. At
//! rest the head therefore **is** the host's surface, only cut in finer triangles, and nothing of
//! the version 2 fit (reshaping, repainting, creases, stand-ins) is needed. Where the drawn face is
//! held under its hair, the lids and the mouth go with it ([`Held`]).

use super::{
    in_host_space, joints_of, part_material, private_corners, submeshes_of, texture_of, Appended,
    FaceHead, HeadHide, HeadInput, HeadPartInput, HeadPartKind, HostLook, HostPart,
};
use crate::face_morph::{FaceMorph, MorphEntry};
use crate::math::Vec3;
use crate::scene::{Material, Mesh, SkinVertex, SubMeshRange, TextureData, Vertex};
use std::sync::Arc;

/// The skin of a version 3 head.
#[derive(Clone, Debug)]
pub struct HeadCut {
    /// `sf_assets::gltf::topology_hash` of the model it was cut from.
    pub host_hash: u64,
    /// The morph target that opens the jaw.
    pub jaw: u32,
    pub skins: Vec<CutSkin>,
}

/// The part of the skin that lies on one of the host part's submeshes.
#[derive(Clone, Debug)]
pub struct CutSkin {
    pub submesh: u32,
    /// Per corner a triangle of that submesh and the weights of its three corners.
    pub corners: Vec<(u32, [f32; 3])>,
    pub indices: Vec<u32>,
    pub morph: Vec<Vec<MorphEntry>>,
}

/// The lists of the model a head is appended to.
pub(super) struct Model<'a> {
    pub mesh: &'a mut Mesh,
    pub materials: &'a mut Vec<Material>,
    pub textures: &'a mut Vec<TextureData>,
    pub texture_files: &'a mut Vec<String>,
}

/// The jaw's opening at which a ghost's mouth has unfolded to its full depth (ours: the widest the
/// game opens a jaw is 0.51).
const UNFOLDED: f32 = 0.5;

/// How many of an own part's first vertices say which submesh it lies on.
const FIRST_ROW: usize = 64;

/// A vertex of the mouth's inside this near a corner of the skin is the lip's edge (metres).
const ON_THE_LIP: f32 = 1e-4;

/// The place `weights` of host triangle `t`. A corner of the host keeps every bit it has; the
/// rest is mixed in the vertices' order, so two triangles agree on their common edge.
fn place(
    mesh: &Mesh,
    host: &HostPart<'_>,
    t: [u32; 3],
    weights: [f32; 3],
) -> Option<(Vertex, SkinVertex)> {
    let at = |v: u32| {
        let skin = (v as usize)
            .checked_sub(host.range.start)
            .and_then(|l| host.skin.get(l))?;
        Some((*mesh.vertices.get(v as usize)?, *skin))
    };
    let mut corners: Vec<(u32, f32)> = t.into_iter().zip(weights).filter(|c| c.1 > 0.0).collect();
    corners.sort_by_key(|c| c.0);
    if let [(only, _)] = corners.as_slice() {
        return at(*only);
    }
    let mut sum = [0.0f64; 8];
    let mut bones: Vec<(u32, f32)> = Vec::new();
    for (v, w) in corners {
        let (vertex, skin) = at(v)?;
        let own = vertex
            .position
            .iter()
            .chain(&vertex.normal)
            .chain(&vertex.uv);
        for (s, x) in sum.iter_mut().zip(own) {
            *s += f64::from(*x) * f64::from(w);
        }
        let total = skin.total_weight();
        for (b, x) in skin.bone.iter().zip(skin.weight) {
            if x > 0.0 && total > 1e-6 {
                match bones.iter_mut().find(|(o, _)| o == b) {
                    Some((_, y)) => *y += x / total * w,
                    None => bones.push((*b, x / total * w)),
                }
            }
        }
    }
    bones.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    let [x, y, z, a, b, c, u, v] = sum.map(|s| s as f32);
    let bones = four_of(bones, Vec3::new(x, y, z), host);
    let total: f32 = bones.iter().map(|b| b.1).sum();
    let mut skin = SkinVertex::ZERO;
    for ((bone, weight), (b, w)) in skin.bone.iter_mut().zip(&mut skin.weight).zip(bones) {
        *bone = b;
        *weight = w / total;
    }
    let vertex = Vertex {
        position: [x, y, z],
        normal: Vec3::new(a, b, c).normalize_or(Vec3::Y).to_array(),
        uv: [u, v],
    };
    Some((vertex, skin))
}

/// The four of `bones` (heaviest first) that carry the place `p` most as all of them would. A place
/// between corners may hang on more than a vertex can; a bone left out hands its share to the kept
/// one it moves with most. How far that is off is measured by the joints that turn the one bone and
/// not the other, each by its distance from `p`: the most `p` can go astray for a small turn there.
fn four_of(bones: Vec<(u32, f32)>, p: Vec3, host: &HostPart<'_>) -> Vec<(u32, f32)> {
    let n = bones.len();
    if n <= 4 {
        return bones;
    }
    let chain = |bone: u32| {
        let mut out: Vec<usize> = Vec::new();
        let mut at = Some(bone as usize);
        while let Some(i) = at.filter(|i| !out.contains(i)) {
            out.push(i);
            at = host.parents.get(i).copied().flatten();
        }
        out
    };
    let reach = |joint: &usize| {
        host.reference.get(*joint).map_or(0.0, |m| {
            let [_, _, _, [x, y, z, _]] = m.0;
            let d = Vec3::new(x, y, z) - p;
            d.dot(d)
        })
    };
    let chains: Vec<Vec<usize>> = bones.iter().map(|b| chain(b.0)).collect();
    let apart: Vec<Vec<f32>> = chains
        .iter()
        .map(|a| {
            let off = |b: &Vec<usize>| {
                let one = a.iter().filter(|j| !b.contains(j)).map(reach).sum::<f32>();
                one + b.iter().filter(|j| !a.contains(j)).map(reach).sum::<f32>()
            };
            chains.iter().map(off).collect()
        })
        .collect();
    // For a choice of four (bits), where each bone's share goes and what that costs.
    let goes = |kept: u32| -> Vec<(usize, f32)> {
        apart
            .iter()
            .enumerate()
            .map(|(i, row)| {
                if kept >> i & 1 == 1 {
                    return (i, 0.0);
                }
                let of_kept = row.iter().enumerate().filter(|(k, _)| kept >> k & 1 == 1);
                let to = of_kept.min_by(|a, b| a.1.total_cmp(b.1));
                to.map_or((i, f32::MAX), |(k, d)| (k, *d))
            })
            .collect()
    };
    let cost = |kept: u32| -> f32 {
        let shares = goes(kept).into_iter().zip(&bones);
        shares.map(|((_, d), (_, w))| d * w * w).sum()
    };
    // Three corners of four bones each: at most twelve. The heaviest four win a tie.
    let choices = (0..1u32 << n.min(12)).filter(|k| k.count_ones() == 4);
    let best = choices
        .map(|k| (cost(k), k))
        .min_by(|a, b| a.0.total_cmp(&b.0));
    let mut out = vec![0.0f32; n];
    for ((to, _), (_, w)) in goes(best.map_or(0b1111, |b| b.1)).into_iter().zip(&bones) {
        if let Some(o) = out.get_mut(to) {
            *o += w;
        }
    }
    let kept = bones.iter().zip(out).filter(|(_, w)| *w > 0.0);
    let mut kept: Vec<(u32, f32)> = kept.map(|((b, _), w)| (*b, w)).collect();
    kept.sort_by(|a, b| b.1.total_cmp(&a.1).then(a.0.cmp(&b.0)));
    kept.truncate(4);
    kept
}

/// Where the drawn skin stands off the model the head was cut out of: a hero's refined face is
/// held under the hair the shipped one lies under ([`super::refined_under_hair`]). The skin is
/// read off the drawn model and follows by itself; a lid or the mouth has places of its own.
struct Held {
    /// The skin's corners as the head's file knows them.
    file: super::PointGrid,
    off: Vec<Vec3>,
}

/// The grid cell of [`Held`] (metres; about the skin's own corners' distance).
const HELD_CELL: f32 = 0.004;

impl Held {
    /// How far the skin beside `p` was moved.
    fn at(&self, p: Vec3) -> Vec3 {
        let near = self.file.nearest(p);
        near.and_then(|(_, i)| self.off.get(i).copied())
            .unwrap_or(Vec3::ZERO)
    }

    /// Take an own part's vertex along; a lid closes over where the skin below it stands.
    fn take(&self, kind: HeadPartKind, v: &mut Vertex, morph: &mut [MorphEntry]) {
        let p = Vec3::from_array(v.position);
        let off = self.at(p);
        v.position = (p + off).to_array();
        if kind.interior() {
            return;
        }
        for e in morph {
            let way = Vec3::from_array(e.position);
            e.position = (way + self.at(p + way) - off).to_array();
        }
    }
}

/// The skin of an own part's vertices: its joints as the host's bones.
fn own_skin(part: &HeadPartInput, bone_of: &[usize]) -> Vec<SkinVertex> {
    part.joints
        .iter()
        .zip(&part.weights)
        .map(|(joints, weights)| {
            let mut out = SkinVertex::ZERO;
            let total: f32 = weights.iter().filter(|x| **x > 0.0).sum();
            for (((b, w), j), x) in out
                .bone
                .iter_mut()
                .zip(&mut out.weight)
                .zip(joints)
                .zip(weights)
            {
                if *x > 0.0 && total > 1e-6 {
                    *b = bone_of.get(usize::from(*j)).copied().unwrap_or(0) as u32;
                    *w = *x / total;
                }
            }
            out
        })
        .collect()
}

/// A ghost is drawn through itself: the mouth behind its closed lips would show in its face. It
/// lies folded on the lips' edge instead and opens out of it with the jaw, so nothing appears at
/// once. `lips` are the places of the skin, `inside` the mouth's vertices with their motion.
fn fold_on_the_lips(lips: &[Vec3], jaw: u32, inside: &mut [(&mut Vertex, &mut Vec<MorphEntry>)]) {
    let grid = super::PointGrid::new(lips, ON_THE_LIP);
    let edge: Vec<Vec3> = inside
        .iter()
        .map(|(v, _)| Vec3::from_array(v.position))
        .filter(|p| grid.any_within(*p, ON_THE_LIP))
        .collect();
    for (v, morph) in inside {
        let p = Vec3::from_array(v.position);
        let Some(on) = edge
            .iter()
            .copied()
            .min_by(|a, b| (*a - p).length().total_cmp(&(*b - p).length()))
        else {
            return;
        };
        let more = (p - on).scale(1.0 / UNFOLDED).to_array();
        v.position = on.to_array();
        match morph.iter_mut().find(|e| e.shape == jaw) {
            Some(e) => {
                for (x, d) in e.position.iter_mut().zip(more) {
                    *x += d;
                }
            }
            None => morph.push(MorphEntry {
                shape: jaw,
                position: more,
                normal: [0.0; 3],
            }),
        }
    }
}

/// [`super::append`] for a head with a cut skin.
pub(super) fn append(
    head: &HeadInput,
    cut: &HeadCut,
    host: &HostPart<'_>,
    model: Model<'_>,
    parts_before: usize,
) -> Result<Appended, String> {
    let Model {
        mesh,
        materials,
        textures,
        texture_files,
    } = model;
    let bone_of = joints_of(head, host)?;
    if !in_host_space(head) {
        return Err("a cut head stands in its host's own space".into());
    }
    let part_submeshes = submeshes_of(mesh, host);
    let ranges: Vec<SubMeshRange> = part_submeshes
        .iter()
        .filter_map(|s| mesh.submeshes.get(*s).copied())
        .collect();
    let of_submesh: Vec<Vec<[u32; 3]>> = ranges
        .iter()
        .map(|s| {
            let slice = mesh
                .indices
                .get(s.first_index..s.first_index + s.index_count);
            slice.unwrap_or(&[]).as_chunks::<3>().0.to_vec()
        })
        .collect();
    let have = sf_assets::gltf::topology_hash(of_submesh.iter().map(|t| t.as_flattened()));
    if have != cut.host_hash {
        return Err(format!(
            "it was cut out of another model of {} (hash {:016x}, this one {have:016x})",
            head.host, cut.host_hash
        ));
    }
    // Everything that can refuse the head comes before the model is touched.
    let HeadHide::Triangles { ranges: list, .. } = &head.hide else {
        return Err("a cut head hides a list of triangles".into());
    };
    let mut hidden_at = Vec::new();
    for [sub, first, count] in list {
        let last = first.saturating_add(*count) as usize;
        let range = ranges.get(*sub as usize);
        let Some(range) = range.filter(|r| last <= r.index_count / 3) else {
            return Err("a hidden triangle past the host's last".into());
        };
        hidden_at.extend((*first as usize..last).map(|t| range.first_index + t * 3));
    }
    hidden_at.sort_unstable();
    hidden_at.dedup();
    if hidden_at.is_empty() {
        return Err(format!("the head of {} hides no host triangle", head.host));
    }
    for p in &head.parts {
        let n = p.vertices.len();
        if p.joints.len() != n || p.weights.len() != n || p.morph.len() != n {
            return Err("a head part's skin does not cover its vertices".into());
        }
        if p.indices.iter().any(|i| *i as usize >= n) {
            return Err("a head index outside its part".into());
        }
        if p.texture.is_some_and(|t| t >= head.textures.len()) {
            return Err("a head part names a missing texture".into());
        }
    }

    // The skin, read off the host before its triangles change corners.
    let mut vertices: Vec<Vertex> = Vec::new();
    let mut skin_out: Vec<SkinVertex> = Vec::new();
    let mut per_vertex: Vec<Vec<MorphEntry>> = Vec::new();
    // Index list, counted from the head's first vertex, material, and which of the host's
    // submeshes (in the part's order) it is drawn right after.
    let mut pieces: Vec<(Vec<u32>, usize, usize)> = Vec::new();
    let mut lies_on: Vec<usize> = Vec::new();
    let unmoved = host.unmoved.as_ref().filter(|u| u.len() == host.skin.len());
    let mut file: Vec<Vec3> = Vec::new();
    for skin in &cut.skins {
        let sub = skin.submesh as usize;
        let (Some(range), Some(triangles)) = (ranges.get(sub), of_submesh.get(sub)) else {
            return Err(format!("the host has no submesh {sub}"));
        };
        let base = vertices.len() as u32;
        for (t, weights) in &skin.corners {
            let (vertex, sv) = triangles
                .get(*t as usize)
                .and_then(|t| place(mesh, host, *t, *weights))
                .ok_or("a skin corner off its host")?;
            if let (Some(places), Some(t)) = (unmoved, triangles.get(*t as usize)) {
                let at = |v: u32| places.get((v as usize).checked_sub(host.range.start)?);
                let sum = t.iter().zip(weights).fold(Vec3::ZERO, |sum, (v, w)| {
                    let p = at(*v).copied().unwrap_or(vertex.position);
                    sum + Vec3::from_array(p).scale(*w)
                });
                file.push(sum);
            }
            vertices.push(vertex);
            skin_out.push(sv);
            lies_on.push(sub);
        }
        if skin.morph.len() != skin.corners.len()
            || skin
                .indices
                .iter()
                .any(|i| *i as usize >= skin.corners.len())
        {
            return Err("a skin that does not cover its corners".into());
        }
        per_vertex.extend(skin.morph.iter().cloned());
        let indices = skin.indices.iter().map(|i| base + i).collect();
        pieces.push((indices, range.material, sub));
    }
    let lips: Vec<Vec3> = vertices
        .iter()
        .map(|v| Vec3::from_array(v.position))
        .collect();
    let off: Vec<Vec3> = lips.iter().zip(&file).map(|(a, b)| *a - *b).collect();
    // The file's own places come back with rounding only (`place` mixes in 64 bits).
    let held = off.iter().any(|o| o.length() > 1e-5).then(|| Held {
        file: super::PointGrid::new(&file, HELD_CELL),
        off,
    });
    // An own part looks like the submesh most of its first row lies on; all of the mouth's inside
    // like the one its rim does.
    let grid = super::PointGrid::new(if held.is_some() { &file } else { &lips }, HELD_CELL);
    let submesh_of = |p: &HeadPartInput| -> usize {
        let mut votes: std::collections::BTreeMap<usize, usize> = Default::default();
        for v in p.vertices.iter().take(FIRST_ROW) {
            let near = grid.nearest(Vec3::from_array(v.position));
            if let Some(s) = near.and_then(|(_, i)| lies_on.get(i)) {
                *votes.entry(*s).or_default() += 1;
            }
        }
        let most = votes.into_iter().max_by_key(|(_, n)| *n);
        most.map_or(0, |(s, _)| s)
    };
    let rim = head.parts.iter().find(|p| p.kind == HeadPartKind::Mouth);
    let rim = rim.or_else(|| head.parts.iter().find(|p| p.kind.interior()));
    let inside_on = rim.map_or(0, submesh_of);
    let look_of = |sub: usize, materials: &[Material]| {
        ranges
            .get(sub)
            .and_then(|r| materials.get(r.material))
            .map(HostLook::of)
    };

    // Lids, then the mouth's inside as one range.
    let mut parts: Vec<&HeadPartInput> = head.parts.iter().filter(|p| p.kind.drawn()).collect();
    parts.sort_by_key(|p| (p.kind.interior(), p.kind));
    let mut part_materials = Vec::new();
    let mut inside_from = None;
    for p in parts {
        if p.kind.interior() && inside_from.is_none() {
            inside_from = Some(vertices.len());
        }
        let texture = p
            .texture
            .map(|t| texture_of(head, t, None, textures, texture_files))
            .transpose()?;
        let mut material = part_material(p.kind, texture, p.colour, &head.host);
        let sub = if p.kind.interior() {
            inside_on
        } else {
            submesh_of(p)
        };
        if let Some(look) = look_of(sub, materials) {
            look.apply(&mut material);
        }
        materials.push(material);
        part_materials.push((materials.len() - 1, p.kind));
        let base = vertices.len() as u32;
        pieces.push((
            p.indices.iter().map(|i| base + i).collect(),
            materials.len() - 1,
            sub,
        ));
        skin_out.extend(own_skin(p, &bone_of));
        for (v, morph) in p.vertices.iter().zip(&p.morph) {
            let (mut v, mut morph) = (*v, morph.clone());
            if let Some(held) = &held {
                held.take(p.kind, &mut v, &mut morph);
            }
            vertices.push(v);
            per_vertex.push(morph);
        }
    }
    if let (Some(from), Some(look)) = (inside_from, look_of(inside_on, materials)) {
        if look.blended() {
            let mut inside: Vec<_> = vertices
                .iter_mut()
                .zip(per_vertex.iter_mut())
                .skip(from)
                .collect();
            fold_on_the_lips(&lips, cut.jaw, &mut inside);
        }
    }

    // The host's own triangles there go while the head is shown.
    let hidden_first = mesh.vertices.len() as u32;
    let hidden_skin = private_corners(mesh, host, &hidden_at)?;
    let first_vertex = mesh.vertices.len() as u32;
    let vertex_count = vertices.len() as u32;
    mesh.vertices.extend(vertices);
    // Each right after the submesh it lies on: blended ones are drawn in this order, so the hair
    // of a ghost stays over its face as before.
    let mut after: Vec<Vec<SubMeshRange>> = vec![Vec::new(); mesh.submeshes.len()];
    for (indices, material, sub) in pieces {
        let first_index = mesh.indices.len();
        mesh.indices
            .extend(indices.iter().map(|i| first_vertex + i));
        let at = part_submeshes.get(sub).and_then(|s| after.get_mut(*s));
        at.ok_or("a head part on no submesh")?.push(SubMeshRange {
            first_index,
            index_count: indices.len(),
            material,
        });
    }
    let old = std::mem::take(&mut mesh.submeshes);
    for (own, of_head) in old.into_iter().zip(after) {
        mesh.submeshes.push(own);
        mesh.submeshes.extend(of_head);
    }
    let interior = inside_from.map(|i| (first_vertex + i as u32, first_vertex + vertex_count));
    let morph = FaceMorph::from_vertices(first_vertex, &per_vertex, head.targets)
        .with_interior(interior)
        .with_head_parts(parts_before as u32 + 1, parts_before as u32);
    Ok(Appended {
        head: FaceHead {
            host: head.host.clone(),
            hidden: hidden_first..first_vertex,
            first_vertex,
            vertex_count,
            morph: Arc::new(morph),
            hidden_triangles: hidden_at.len(),
            stand_ins: Vec::new(),
            input: None,
            part_materials,
            hair_cover: 0,
            repainted: Vec::new(),
        },
        hidden_skin,
        head_skin: skin_out,
    })
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::indexing_slicing)]
mod tests {
    use super::*;
    use crate::math::Mat4;
    use crate::scene::{Blend, Mesh};

    /// Two submeshes of one triangle each; the second is the face, on the neck and the head bone.
    fn host() -> (Mesh, Vec<SkinVertex>) {
        let v = |x: f32, z: f32| Vertex {
            position: [x, 0.1, z],
            normal: [0.0, -1.0, 0.0],
            uv: [x, z],
        };
        let sub = |first_index, material| SubMeshRange {
            first_index,
            index_count: 3,
            material,
        };
        let mesh = Mesh {
            name: "host".into(),
            vertices: vec![
                v(5.0, 5.0),
                v(6.0, 5.0),
                v(5.0, 6.0),
                v(0.0, 0.0),
                v(1.0, 0.0),
                v(0.0, 1.0),
            ],
            indices: vec![0, 1, 2, 3, 4, 5],
            submeshes: vec![sub(0, 0), sub(3, 1)],
            skin: None,
        };
        let on = |bone| SkinVertex {
            bone: [bone, 0, 0, 0],
            weight: [1.0, 0.0, 0.0, 0.0],
        };
        (mesh, vec![on(0), on(0), on(0), on(0), on(1), on(1)])
    }

    /// The face cut in two along the line from its first corner to the middle of the far edge,
    /// with a mouth of one triangle that hangs behind that middle.
    fn head(mesh: &Mesh) -> HeadInput {
        let jaw = |y: f32| {
            vec![MorphEntry {
                shape: 3,
                position: [0.0, 0.0, y],
                normal: [0.0; 3],
            }]
        };
        let inside = |p: [f32; 3]| Vertex {
            position: p,
            normal: [0.0, -1.0, 0.0],
            uv: [0.0; 2],
        };
        HeadInput {
            host: "host".into(),
            joints: vec!["bip01 head".into()],
            inverse_bind: vec![Mat4::IDENTITY],
            hide: HeadHide::Triangles {
                ranges: vec![[1, 0, 1]],
                host_triangles: Some(2),
            },
            parts: vec![HeadPartInput {
                kind: HeadPartKind::Mouth,
                vertices: vec![
                    inside([0.5, 0.1, 0.5]),
                    inside([0.5, 0.3, 0.5]),
                    inside([0.5, 0.3, 0.2]),
                ],
                joints: vec![[0; 4]; 3],
                weights: vec![[1.0, 0.0, 0.0, 0.0]; 3],
                indices: vec![0, 1, 2],
                texture: Some(0),
                colour: [1.0; 4],
                morph: vec![Vec::new(), jaw(-0.2), Vec::new()],
            }],
            cut: Some(HeadCut {
                host_hash: sf_assets::gltf::topology_hash([
                    &mesh.indices[0..3],
                    &mesh.indices[3..6],
                ]),
                jaw: 3,
                skins: vec![CutSkin {
                    submesh: 1,
                    corners: vec![
                        (0, [1.0, 0.0, 0.0]),
                        (0, [0.0, 1.0, 0.0]),
                        (0, [0.0, 0.5, 0.5]),
                        (0, [0.0, 0.0, 1.0]),
                    ],
                    indices: vec![0, 1, 2, 0, 2, 3],
                    morph: vec![Vec::new(), jaw(-0.1), Vec::new(), Vec::new()],
                }],
            }),
            textures: vec![(1, 1, vec![9, 9, 9, 255])],
            targets: 8,
        }
    }

    struct Out {
        mesh: Mesh,
        materials: Vec<Material>,
        result: Result<Appended, String>,
    }

    fn run(change: impl Fn(&mut HeadInput, &mut Material)) -> Out {
        let (mut mesh, skin) = host();
        let mut input = head(&mesh);
        let mut face = Material::flat(Some("face".into()), [1.0; 4]);
        change(&mut input, &mut face);
        let mut materials = vec![Material::flat(None, [1.0; 4]), face.clone()];
        // The face is the part's largest submesh in a real head; here both are alike.
        materials[0] = Material { name: None, ..face };
        let part = HostPart {
            range: 0..6,
            skin: &skin,
            bone_names: vec!["Bip01 Neck".into(), "Bip01 Head".into()],
            reference: vec![Mat4::IDENTITY; 2],
            parents: vec![None, Some(0)],
            unmoved: None,
        };
        let result = super::super::append(
            &input,
            &part,
            &mut mesh,
            &mut materials,
            &mut Vec::new(),
            &mut Vec::new(),
            1,
        );
        Out {
            mesh,
            materials,
            result,
        }
    }

    #[test]
    fn a_cut_head_is_its_hosts_surface_in_the_hosts_material() {
        let out = run(|_, _| ());
        let (a, mesh) = (out.result.unwrap(), out.mesh);
        assert_eq!((a.head.hidden.clone(), a.head.first_vertex), (6..9, 9));
        assert_eq!(&mesh.indices[..6], &[0, 1, 2, 6, 7, 8], "its corners moved");
        assert_eq!(&mesh.indices[6..12], &[9, 10, 11, 9, 11, 12]);
        assert_eq!(mesh.vertices[9], mesh.vertices[3], "a corner, bit for bit");
        assert_eq!(mesh.vertices[12], mesh.vertices[5]);
        assert_eq!(mesh.vertices[11].position, [0.5, 0.1, 0.5]);
        assert_eq!(mesh.vertices[11].uv, [0.5, 0.5]);
        assert_eq!(mesh.submeshes[2].material, 1, "the host's own material");
        assert_eq!(a.head.part_materials, [(2, HeadPartKind::Mouth)]);
        assert_eq!(out.materials.len(), 3, "only the mouth brings one");
        assert_eq!(a.head_skin.len(), 7);
        assert_eq!(a.head_skin[2].bone[0], 1, "both ends hang on the head");
        assert_eq!(a.head.morph.interior(), Some((13, 16)));
        assert_eq!(a.head.morph.head_parts(), Some((2, 1)));
        assert_eq!(a.head.morph.entry_count(), 2);
    }

    #[test]
    fn bones_are_mixed_between_the_corners() {
        let (mesh, skin) = host();
        let part = HostPart {
            range: 0..6,
            skin: &skin,
            bone_names: Vec::new(),
            reference: Vec::new(),
            parents: Vec::new(),
            unmoved: None,
        };
        let (_, s) = place(&mesh, &part, [3, 4, 5], [0.25, 0.5, 0.25]).unwrap();
        assert_eq!((s.bone, s.weight), ([1, 0, 0, 0], [0.75, 0.25, 0.0, 0.0]));
        let turned = place(&mesh, &part, [5, 4, 3], [0.25, 0.5, 0.25]).unwrap();
        assert_eq!(turned.1, s, "the same from the other side");
    }

    #[test]
    fn a_ghosts_mouth_unfolds_out_of_the_lips() {
        let solid = run(|_, _| ());
        let ghost = run(|_, m| m.blend = Blend::Alpha);
        let (a, b) = (solid.result.unwrap(), ghost.result.unwrap());
        let at = |mesh: &Mesh, head: &FaceHead, v: u32, open: f32| {
            let mut w = [0.0; 8];
            w[3] = open;
            head.morph
                .morphed(v, mesh.vertices[v as usize].position, &w)
        };
        for v in 13..16 {
            let shut = at(&ghost.mesh, &b.head, v, 0.0);
            assert_eq!(shut, [0.5, 0.1, 0.5], "folded on the lip, no area");
            let near = at(&ghost.mesh, &b.head, v, 0.01);
            let moved = (Vec3::from_array(near) - Vec3::from_array(shut)).length();
            assert!(moved < 0.02, "nothing appears at once: {moved}");
            let (x, y) = (
                at(&solid.mesh, &a.head, v, UNFOLDED),
                at(&ghost.mesh, &b.head, v, UNFOLDED),
            );
            assert!(x.iter().zip(y).all(|(x, y)| (x - y).abs() < 1e-6));
        }
        assert_eq!(ghost.materials[2].blend, Blend::Alpha);
        assert_ne!(
            solid.mesh.vertices[14].position,
            [0.5, 0.1, 0.5],
            "a solid head's mouth stays deep"
        );
    }

    #[test]
    fn a_head_of_another_model_is_refused() {
        type Change = fn(&mut HeadInput, &mut Material);
        let cases: [(&str, Change); 5] = [
            ("another model", |h, _| {
                h.cut.as_mut().unwrap().host_hash ^= 1
            }),
            ("a missing submesh", |h, _| {
                h.cut.as_mut().unwrap().skins[0].submesh = 2
            }),
            ("a missing triangle", |h, _| {
                h.cut.as_mut().unwrap().skins[0].corners[0].0 = 1
            }),
            ("hidden past the end", |h, _| {
                h.hide = HeadHide::Triangles {
                    ranges: vec![[1, 0, 2]],
                    host_triangles: Some(2),
                }
            }),
            ("an index past its corners", |h, _| {
                h.cut.as_mut().unwrap().skins[0].indices[0] = 4
            }),
        ];
        for (what, change) in cases {
            let out = run(change);
            assert!(out.result.is_err(), "{what}");
            assert_eq!(out.materials.len(), 2, "{what}: the model stays as it was");
            assert_eq!(out.mesh, host().0, "{what}");
        }
    }

    #[test]
    fn the_head_is_drawn_right_after_the_submesh_it_lies_on() {
        let (mut mesh, skin) = host();
        // The same head on the first of two submeshes: the second, the hair, stays the last.
        let mut input = head(&mesh);
        input.hide = HeadHide::Triangles {
            ranges: vec![[0, 0, 1]],
            host_triangles: Some(2),
        };
        input.cut.as_mut().unwrap().skins[0].submesh = 0;
        let ghost = Material {
            base_color: [0.25, 0.5, 0.75, 0.5],
            self_illum: [0.1, 0.2, 0.3],
            blend: Blend::Alpha,
            depth_write: false,
            ..Material::flat(None, [0.25, 0.5, 0.75, 0.5])
        };
        let mut materials = vec![ghost.clone(), Material::flat(None, [1.0; 4])];
        let part = HostPart {
            range: 0..6,
            skin: &skin,
            bone_names: vec!["Bip01 Neck".into(), "Bip01 Head".into()],
            reference: vec![Mat4::IDENTITY; 2],
            parents: vec![None, Some(0)],
            unmoved: None,
        };
        let model = Model {
            mesh: &mut mesh,
            materials: &mut materials,
            textures: &mut Vec::new(),
            texture_files: &mut Vec::new(),
        };
        append(&input, input.cut.as_ref().unwrap(), &part, model, 1).unwrap();
        let order: Vec<usize> = mesh.submeshes.iter().map(|s| s.material).collect();
        assert_eq!(order, [0, 0, 2, 1], "host, skin, mouth, then the hair");
        assert_eq!(materials[2].blend, Blend::Alpha, "the look of its submesh");
        assert!(!materials[2].depth_write, "a ghost face writes no depth");
        assert_eq!(materials[2].base_color[3], 0.5);
        assert_eq!(&materials[2].base_color[..3], &[0.25, 0.5, 0.75]);
        assert_eq!(materials[2].self_illum, ghost.self_illum);
    }

    #[test]
    fn a_dropped_bones_share_goes_to_the_one_it_moves_with() {
        let (_, skin) = host();
        let at = |x: f32| {
            let mut m = Mat4::IDENTITY;
            m.0[3][0] = x;
            m
        };
        // A row of joints, each the next one's parent; the place lies at the last.
        let part = HostPart {
            range: 0..6,
            skin: &skin,
            bone_names: Vec::new(),
            reference: vec![at(0.0), at(1.0), at(2.0), at(2.9), at(3.0)],
            parents: vec![None, Some(0), Some(1), Some(2), Some(3)],
            unmoved: None,
        };
        let bones = vec![(0, 0.3), (1, 0.25), (2, 0.2), (4, 0.15), (3, 0.1)];
        let kept = four_of(bones, Vec3::new(3.0, 0.0, 0.0), &part);
        // Bone 4 turns about the place itself: it is bone 3 in all but name.
        assert_eq!(kept.len(), 4);
        let share = |b: u32| kept.iter().find(|k| k.0 == b).map_or(0.0, |k| k.1);
        assert!((share(3) + share(4) - 0.25).abs() < 1e-6, "{kept:?}");
        assert!((share(0) - 0.3).abs() < 1e-6 && (share(1) - 0.25).abs() < 1e-6);
    }

    #[test]
    fn a_face_held_under_its_hair_takes_lid_and_mouth_along() {
        let (mut mesh, skin) = host();
        let places: Vec<[f32; 3]> = mesh.vertices.iter().map(|v| v.position).collect();
        for v in &mut mesh.vertices[3..] {
            v.position[1] += 0.02;
        }
        let mut input = head(&mesh);
        let mut lid = input.parts[0].clone();
        lid.kind = HeadPartKind::Lid;
        input.parts.push(lid);
        let part = HostPart {
            range: 0..6,
            skin: &skin,
            bone_names: vec!["Bip01 Neck".into(), "Bip01 Head".into()],
            reference: vec![Mat4::IDENTITY; 2],
            parents: vec![None, Some(0)],
            unmoved: Some(places),
        };
        let mut materials = vec![Material::flat(None, [1.0; 4]); 2];
        let model = Model {
            mesh: &mut mesh,
            materials: &mut materials,
            textures: &mut Vec::new(),
            texture_files: &mut Vec::new(),
        };
        let a = append(&input, input.cut.as_ref().unwrap(), &part, model, 1).unwrap();
        let first = a.head.first_vertex as usize + 4;
        for (k, want) in [0.12, 0.32, 0.32, 0.12, 0.32, 0.32].into_iter().enumerate() {
            let y = mesh.vertices[first + k].position[1];
            assert!((y - want).abs() < 1e-6, "{k}: {y}");
        }
    }
}
