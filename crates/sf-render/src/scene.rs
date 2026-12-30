// SPDX-License-Identifier: GPL-3.0-or-later
//! The scene: CPU-side geometry, materials, textures and instances, built from the real data.
//!
//! A [`Scene`] is the renderer's whole input and it is **device-less** — building one needs no
//! GPU, which is what lets `cargo test -p sf-render` assert on real geometry on a machine with
//! no device. The GPU upload lives in [`crate::gpu`].
//!
//! # What the scene is built from, and what it is not
//!
//! * **Terrain** comes from the world's grid: the map's real height field (the `(row<<16)|6` rows,
//!   [`sf_map::MapDocument::height_field`], u16 per cell, held by [`sf_game::MapGrid`]) built by
//!   [`terrain_mesh_from_height_field`].
//! * **Objects** are one node per live figure, at the figure's exact map cell. No placement
//!   word is an established mesh id, so the **mesh a caller names** is drawn at each figure, and
//!   the absence of a mapping is stated rather than guessed at.
//! * **Figures** are the world's live figures ([`sf_game::World::figures`]), drawn with their
//!   skinned `.msb` and, when the `.bob`/`.bor`/`.bsi` binding holds, deformed by the pose at the
//!   scene's tick. Where a piece of the binding is not established the figure is drawn
//!   **unskinned** and the reason is recorded ([`SceneStats::unskinned_reasons`]).
//!
//! Placement is exact by construction: a cell `(x, y)` becomes
//! `(x·cell_size, height(x, y)·height_scale, y·cell_size)`. The scale is ours
//! ([`TerrainScale`]); no cell↔world-unit scale is established.

use crate::anim::{Animation, AnimationBinding, LocalPose, Pose};
use crate::camera::{Camera, CameraSpec};
use crate::environment::SwingKind;
use crate::error::{err, path_err, ErrorKind, R};
use crate::lighting::SceneLight;
use crate::math::{Mat4, Quat, Vec3};
use crate::terrain::{terrain_mesh_from_height_field, TerrainScale};
use crate::terrain_blend::TerrainSurface;
use serde::{Deserialize, Serialize};
use sf_assets::{BorDocument, BsiDocument, MsbDocument, MshDocument};
use sf_game::World;
use sf_image::{BlockImage, BlockSurface, DecodedImage, PixelFormat};
use sf_view::{Cell, TerrainView};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak};

/// One vertex as the GPU sees it: position, normal, texture coordinates.
///
/// `#[repr(C)]` and `Pod` so the vertex array can be cast to bytes for the upload with no copy
/// and no layout drift (`bytemuck`).
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, bytemuck::Pod, bytemuck::Zeroable)]
pub struct Vertex {
    pub position: [f32; 3],
    pub normal: [f32; 3],
    pub uv: [f32; 2],
}

/// The bytes one vertex occupies, pinned so the GPU buffer layout cannot drift.
pub const VERTEX_BYTES: usize = std::mem::size_of::<Vertex>();

/// One vertex's skin binding: up to four skeleton bone indices and their weights.
///
/// `bone` holds **skeleton bone indices** (already resolved from the `.bsi` local index through
/// the bone id), so deformation needs no binding table at draw time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct SkinVertex {
    pub bone: [u32; 4],
    pub weight: [f32; 4],
}

impl SkinVertex {
    pub const ZERO: SkinVertex = SkinVertex {
        bone: [0; 4],
        weight: [0.0; 4],
    };

    pub fn total_weight(&self) -> f32 {
        self.weight.iter().sum()
    }
}

/// One submesh's slice of a [`Mesh`]'s index buffer, and the material it draws with.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SubMeshRange {
    pub first_index: usize,
    pub index_count: usize,
    /// Index into the owning model's material list (rebased when the model enters a scene).
    pub material: usize,
}

/// A CPU mesh: vertices, indices, submesh ranges, and optional skin data.
#[derive(Clone, Debug, PartialEq)]
pub struct Mesh {
    pub name: String,
    pub vertices: Vec<Vertex>,
    pub indices: Vec<u32>,
    pub submeshes: Vec<SubMeshRange>,
    /// Per-vertex skin binding, parallel to `vertices`; `None` for a static mesh.
    pub skin: Option<Vec<SkinVertex>>,
}

impl Mesh {
    pub fn vertex_count(&self) -> usize {
        self.vertices.len()
    }

    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    pub fn submesh_count(&self) -> usize {
        self.submeshes.len()
    }

    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let mut min = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
        let mut max = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for v in &self.vertices {
            let p = Vec3::from_array(v.position);
            min = min.min(p);
            max = max.max(p);
        }
        if min.x.is_finite() && max.x.is_finite() {
            Some((min, max))
        } else {
            None
        }
    }

    /// Convert an `.msb` document, concatenating its submeshes into one vertex buffer.
    ///
    /// When `skin` is given, each vertex's four local bone indices are resolved to skeleton bone
    /// indices through the `.bsi` map and the `.bor` ids. A local index that cannot be resolved
    /// drops the mesh to **unskinned** and returns the reason — the figure is still drawn, never
    /// with an invented bone map.
    pub fn from_msb(
        doc: &MsbDocument,
        name: impl Into<String>,
        skin: Option<(&SkinBinding, &Skeleton)>,
    ) -> (Mesh, Option<String>) {
        let mut vertices: Vec<Vertex> = Vec::with_capacity(doc.vertex_count());
        let mut indices: Vec<u32> = Vec::with_capacity(doc.triangle_count() * 3);
        let mut submeshes: Vec<SubMeshRange> = Vec::with_capacity(doc.submesh_count());
        let mut skin_vertices: Vec<SkinVertex> = Vec::with_capacity(doc.vertex_count());
        let mut gap: Option<String> = None;

        for (s, sm) in doc.submeshes.iter().enumerate() {
            let first_index = indices.len();
            let base = vertices.len() as u32;
            for (vi, v) in sm.vertices.iter().enumerate() {
                // The shipped meshes carry a few zero vertex normals (2,836 of 2,522,126
                // vertices, 210 submeshes, all of them used by a triangle); a zero normal
                // shades black. Fill only those from the triangle list, as the engine's
                // smooth-normal rebuild does per vertex (0x005F5F30, RENDER-01-49); every
                // authored normal is kept.
                let normal = if v.normal == [0.0, 0.0, 0.0] {
                    sm.smoothed_normal(vi).unwrap_or(v.normal)
                } else {
                    v.normal
                };
                vertices.push(Vertex {
                    position: v.position,
                    normal,
                    uv: v.uv,
                });
                let resolved = match skin {
                    // The reader's own static sentinel: `ff ff ff ff` is a static mesh, not four
                    // equally weighted bones.
                    Some((binding, skeleton)) if !v.is_static_weighted() => resolve_skin_vertex(
                        v.bone_indices,
                        v.weights,
                        binding,
                        skeleton,
                        s,
                        &mut gap,
                    ),
                    _ => SkinVertex::ZERO,
                };
                skin_vertices.push(resolved);
            }
            for tri in &sm.triangles {
                let [a, b, c] = tri.indices;
                let (Some(_), Some(_), Some(_)) = (
                    sm.vertices.get(a as usize),
                    sm.vertices.get(b as usize),
                    sm.vertices.get(c as usize),
                ) else {
                    // The reader's validate() gates this; a mesh that reaches here without it is
                    // skipped rather than drawn with a wild index.
                    continue;
                };
                indices.extend_from_slice(&[a as u32 + base, b as u32 + base, c as u32 + base]);
            }
            submeshes.push(SubMeshRange {
                first_index,
                index_count: indices.len() - first_index,
                material: s,
            });
        }

        let skin = match gap {
            Some(_) => None,
            None if skin.is_some() => Some(skin_vertices),
            None => None,
        };
        (
            Mesh {
                name: name.into(),
                vertices,
                indices,
                submeshes,
                skin,
            },
            gap,
        )
    }

    /// Convert a `.msh` (Krass text mesh) document. Polygons carry one material and three corner
    /// UVs each, so every triangle gets its own three vertices; submeshes group the triangles by
    /// material.
    pub fn from_msh(doc: &MshDocument, name: impl Into<String>) -> Mesh {
        let source_vertices = doc.vertices();
        let polygons = doc.polygons();
        let mut vertices: Vec<Vertex> = Vec::with_capacity(polygons.len() * 3);
        // One bucket of indices per material index, in material order.
        let material_count = doc.materials().len().max(1);
        let mut buckets: Vec<Vec<u32>> = vec![Vec::new(); material_count];
        for poly in &polygons {
            // A material index the file does not carry a block for is refused, not clamped: a
            // wrong material is worse than a missing triangle.
            if poly.material >= material_count {
                continue;
            }
            let corners = [
                (poly.indices[0], poly.uvs[0]),
                (poly.indices[1], poly.uvs[1]),
                (poly.indices[2], poly.uvs[2]),
            ];
            let mut positions = [Vec3::ZERO; 3];
            let mut ok = true;
            for (slot, (idx, _)) in corners.iter().enumerate() {
                match source_vertices.get(*idx) {
                    Some(v) => {
                        if let Some(slot) = positions.get_mut(slot) {
                            *slot = Vec3::from_array(v.position);
                        }
                    }
                    None => ok = false,
                }
            }
            if !ok {
                continue;
            }
            let e1 = positions[1] - positions[0];
            let e2 = positions[2] - positions[0];
            let normal = e1.cross(e2).normalize_or(Vec3::Y);
            let base = vertices.len() as u32;
            for (slot, (_, uv)) in corners.iter().enumerate() {
                vertices.push(Vertex {
                    position: positions
                        .get(slot)
                        .copied()
                        .unwrap_or(Vec3::ZERO)
                        .to_array(),
                    normal: normal.to_array(),
                    uv: *uv,
                });
            }
            let bucket = buckets.get_mut(poly.material);
            if let Some(bucket) = bucket {
                bucket.extend_from_slice(&[base, base + 1, base + 2]);
            }
        }
        // Rebuild one contiguous index buffer, remembering each material's slice.
        let mut indices: Vec<u32> = Vec::with_capacity(vertices.len());
        let mut submeshes: Vec<SubMeshRange> = Vec::new();
        for (material, bucket) in buckets.iter().enumerate() {
            if bucket.is_empty() {
                continue;
            }
            let first_index = indices.len();
            indices.extend_from_slice(bucket);
            submeshes.push(SubMeshRange {
                first_index,
                index_count: bucket.len(),
                material,
            });
        }
        Mesh {
            name: name.into(),
            vertices,
            indices,
            submeshes,
            skin: None,
        }
    }

    /// A unit cube centred on the origin — the placeholder a caller may draw when no mesh is
    /// named. It is project-authored geometry, never game data.
    pub fn unit_cube(name: impl Into<String>) -> Mesh {
        let h = 0.5f32;
        let corners = [
            [-h, -h, -h],
            [h, -h, -h],
            [h, h, -h],
            [-h, h, -h],
            [-h, -h, h],
            [h, -h, h],
            [h, h, h],
            [-h, h, h],
        ];
        let faces: [[usize; 4]; 6] = [
            [0, 3, 2, 1],
            [4, 5, 6, 7],
            [0, 1, 5, 4],
            [2, 3, 7, 6],
            [1, 2, 6, 5],
            [0, 4, 7, 3],
        ];
        let normals = [
            [0.0, 0.0, -1.0],
            [0.0, 0.0, 1.0],
            [0.0, -1.0, 0.0],
            [0.0, 1.0, 0.0],
            [1.0, 0.0, 0.0],
            [-1.0, 0.0, 0.0],
        ];
        let mut vertices = Vec::with_capacity(24);
        let mut indices = Vec::with_capacity(36);
        for (face, quad) in faces.iter().enumerate() {
            let base = vertices.len() as u32;
            let normal = normals.get(face).copied().unwrap_or([0.0, 0.0, 1.0]);
            for corner in quad {
                let p = corners.get(*corner).copied().unwrap_or([0.0, 0.0, 0.0]);
                vertices.push(Vertex {
                    position: p,
                    normal,
                    uv: [0.0, 0.0],
                });
            }
            indices.extend_from_slice(&[base, base + 1, base + 2, base, base + 2, base + 3]);
        }
        Mesh {
            name: name.into(),
            vertices,
            indices,
            submeshes: vec![SubMeshRange {
                first_index: 0,
                index_count: 36,
                material: 0,
            }],
            skin: None,
        }
    }

    /// Deform the mesh by a pose, relative to a reference pose.
    ///
    /// The skinning matrix of bone `b` is `world_pose_b · inverse(world_reference_b)`, where the
    /// world transforms are the bone's **own** local pose composed down the `.bor` `F` hierarchy
    /// ([`Skeleton::world_pose`], [`Skeleton::world_reference`]). A bone whose animation equals
    /// its reference therefore contributes the identity, so at the reference frame the mesh is
    /// its bind pose. This is real skeletal deformation: a child inherits its parent's motion,
    /// which the earlier flat model could not do.
    ///
    /// A skeleton with no `F` (every [`SkeletonBone::parent`] `None`) composes to the local
    /// transforms, i.e. the old flat behaviour — the fallback is what the data gives, not a
    /// second code path.
    pub fn deform(&self, pose: &Pose, skeleton: &Skeleton) -> Mesh {
        let Some(skin) = &self.skin else {
            return self.clone();
        };
        let mut out = self.clone();
        out.skin = None;
        let world_pose = skeleton.world_pose(pose);
        let world_reference = skeleton.world_reference();
        let matrices: Vec<Mat4> = world_pose
            .iter()
            .enumerate()
            .map(|(b, p)| {
                let r = world_reference.get(b).copied().unwrap_or(Mat4::IDENTITY);
                *p * r.inverse_rigid()
            })
            .collect();
        for (i, v) in out.vertices.iter_mut().enumerate() {
            let Some(sv) = skin.get(i) else { continue };
            let total = sv.total_weight();
            if !total.is_finite() || total <= 1e-6 {
                continue;
            }
            let [w0, w1, w2, w3] = sv.weight;
            let [b0, b1, b2, b3] = sv.bone;
            let mut pos = Vec3::ZERO;
            let mut nrm = Vec3::ZERO;
            for (w, bone) in [(w0, b0), (w1, b1), (w2, b2), (w3, b3)] {
                if w <= 0.0 {
                    continue;
                }
                let Some(m) = matrices.get(bone as usize) else {
                    continue;
                };
                pos = pos + (m.transform_point(Vec3::from_array(v.position)).scale(w));
                nrm = nrm + (m.transform_vector(Vec3::from_array(v.normal)).scale(w));
            }
            v.position = pos.scale(1.0 / total).to_array();
            v.normal = nrm.normalize_or(Vec3::Y).to_array();
        }
        out
    }
}

/// Compose each bone's local transform down its parent chain into a world transform.
///
/// `locals[i]` is bone `i`'s local pose and `parents[i]` its parent (`None` for a root). The walk
/// from a bone up to its root is bounded by the bone count, so a malformed cycle terminates
/// instead of looping — the hierarchy is data, and data is untrusted (`AGENTS.md`, rule "No panics on input").
///
/// Each bone's world transform is its parent's times its own local one, starting from the
/// identity at a root, so a bone reuses its parent's product (ours, perf4-r40: the same fold,
/// operation for operation, as composing the whole chain per bone, in O(bones) instead of
/// O(bones x depth) and without a chain per bone). A bone whose chain does not reach a root
/// (a malformed cycle) is composed by [`compose_chain_with`], the bounded walk.
fn compose_hierarchy(locals: &[LocalPose], parents: &[Option<usize>]) -> Vec<Mat4> {
    let n = locals.len();
    compose_bones(
        n,
        |b| parents.get(b).copied().flatten(),
        |b| locals.get(b).copied().unwrap_or(LocalPose::IDENTITY),
        0..n,
    )
    .into_iter()
    .map(|m| m.unwrap_or(Mat4::IDENTITY))
    .collect()
}

/// The world transforms of the bones `wanted` (and of every bone on their chains), the rule of
/// [`compose_hierarchy`] over `n` bones whose parents and local poses are read on demand: only
/// those chains are composed, each bone once. `None` for a bone off every wanted chain.
fn compose_bones(
    n: usize,
    parent: impl Fn(usize) -> Option<usize>,
    local: impl Fn(usize) -> LocalPose,
    wanted: impl IntoIterator<Item = usize>,
) -> Vec<Option<Mat4>> {
    let parent_of = |b: usize| parent(b).filter(|p| *p < n);
    let local_of = |b: usize| {
        let local = local(b);
        Mat4::from_translation_rotation(local.position, local.rotation)
    };
    let mut out: Vec<Option<Mat4>> = vec![None; n];
    let mut pending: Vec<usize> = Vec::new();
    let mut cyclic: Vec<(usize, Mat4)> = Vec::new();
    for i in wanted {
        if i >= n || out.get(i).copied().flatten().is_some() {
            continue;
        }
        // Walk up to the first composed ancestor (or a root), then compose back down.
        pending.clear();
        let mut current = Some(i);
        let mut base = Mat4::IDENTITY;
        let mut acyclic = true;
        while let Some(b) = current {
            if let Some(done) = out.get(b).copied().flatten() {
                base = done;
                break;
            }
            if pending.len() > n {
                acyclic = false;
                break;
            }
            pending.push(b);
            current = parent_of(b);
        }
        if !acyclic {
            // Kept apart from the memo: a chain that reaches this bone is not composed from it.
            cyclic.push((i, compose_chain_with(n, &parent, i, &local)));
            continue;
        }
        let mut world = base;
        for &b in pending.iter().rev() {
            world = world * local_of(b);
            if let Some(slot) = out.get_mut(b) {
                *slot = Some(world);
            }
        }
    }
    for (i, m) in cyclic {
        if let Some(slot) = out.get_mut(i) {
            *slot = Some(m);
        }
    }
    out
}

/// One bone's world transform by the bounded walk from it to its root (the rule of
/// [`compose_bones`] for a chain that never reaches a root); only that chain is asked for.
fn compose_chain_with(
    n: usize,
    parent: &impl Fn(usize) -> Option<usize>,
    i: usize,
    local: &impl Fn(usize) -> LocalPose,
) -> Mat4 {
    let mut chain: Vec<usize> = Vec::new();
    let mut current = Some(i);
    let mut steps = 0usize;
    while let Some(b) = current {
        if steps > n {
            break;
        }
        chain.push(b);
        current = parent(b).filter(|p| *p < n);
        steps += 1;
    }
    let mut world = Mat4::IDENTITY;
    for &b in chain.iter().rev() {
        let local = local(b);
        world = world * Mat4::from_translation_rotation(local.position, local.rotation);
    }
    world
}

/// The composition before perf4-r40 (every chain from scratch), the reference
/// [`compose_hierarchy`] is tested against.
#[cfg(test)]
fn compose_hierarchy_by_chains(locals: &[LocalPose], parents: &[Option<usize>]) -> Vec<Mat4> {
    let mut out: Vec<Mat4> = vec![Mat4::IDENTITY; locals.len()];
    for i in 0..locals.len() {
        let mut chain: Vec<usize> = Vec::new();
        let mut current = Some(i);
        let mut steps = 0usize;
        while let Some(b) = current {
            if steps > locals.len() {
                break;
            }
            chain.push(b);
            current = parents
                .get(b)
                .copied()
                .flatten()
                .filter(|p| *p < locals.len());
            steps += 1;
        }
        let mut world = Mat4::IDENTITY;
        for &b in chain.iter().rev() {
            let local = locals.get(b).copied().unwrap_or(LocalPose::IDENTITY);
            world = world * Mat4::from_translation_rotation(local.position, local.rotation);
        }
        if let Some(slot) = out.get_mut(i) {
            *slot = world;
        }
    }
    out
}

/// Resolve one vertex's four local bone indices to skeleton bone indices.
fn resolve_skin_vertex(
    local: [u8; 4],
    weights: [u8; 4],
    binding: &SkinBinding,
    skeleton: &Skeleton,
    submesh: usize,
    gap: &mut Option<String>,
) -> SkinVertex {
    let resolved = local.map(|l| {
        binding
            .bone_id(submesh, l)
            .and_then(|id| skeleton.index_of_id(id))
    });
    if resolved.iter().any(|r| r.is_none()) {
        if gap.is_none() {
            *gap = Some(format!(
                "a .bsi local bone index of submesh {submesh} does not resolve to a .bor bone id \
                 (bone-id binding unestablished); the figure is drawn unskinned"
            ));
        }
        return SkinVertex::ZERO;
    }
    SkinVertex {
        bone: [
            resolved[0].unwrap_or(0) as u32,
            resolved[1].unwrap_or(0) as u32,
            resolved[2].unwrap_or(0) as u32,
            resolved[3].unwrap_or(0) as u32,
        ],
        // Quantised 0..255 as stored; normalised at deform time.
        weight: weights.map(|w| w as f32 / 255.0),
    }
}

/// The `.bsi` local-index map: per submesh, `local index → skeleton bone id`.
#[derive(Clone, Debug, PartialEq)]
pub struct SkinBinding {
    pub per_submesh: Vec<Vec<u32>>,
}

impl SkinBinding {
    /// Build from a `.bsi` sidecar and the paired mesh's submesh count.
    pub fn from_bsi(bsi: &BsiDocument, submesh_count: usize) -> R<SkinBinding> {
        if bsi.submesh_count() != submesh_count {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "the .bsi describes {} submeshes but the mesh has {submesh_count}",
                    bsi.submesh_count()
                ),
            ));
        }
        let mut per_submesh = Vec::with_capacity(submesh_count);
        for s in 0..submesh_count {
            per_submesh.push(bsi.map(s).map(<[u32]>::to_vec).unwrap_or_default());
        }
        Ok(SkinBinding { per_submesh })
    }

    /// The skeleton bone id a submesh's local index names.
    pub fn bone_id(&self, submesh: usize, local: u8) -> Option<u32> {
        self.per_submesh.get(submesh)?.get(local as usize).copied()
    }

    pub fn map_len(&self, submesh: usize) -> usize {
        self.per_submesh.get(submesh).map(Vec::len).unwrap_or(0)
    }
}

/// One bone of a `.bor` reference skeleton.
#[derive(Clone, Debug, PartialEq)]
pub struct SkeletonBone {
    /// The bone's file-order index — its only identity a `.bob` can bind to.
    pub index: usize,
    pub name: String,
    /// The `Id` record. On the corpus this equals `index` for every bone (measured).
    pub id: Option<u32>,
    /// The parent bone's file-order index, from the `.bor`'s `F` record.
    ///
    /// **Established** (see [`Skeleton::world_reference`]): `F` is the parent link, `-1` (or an
    /// out-of-range value) meaning "no parent". Over the corpus `F` is `-1` or in `[0, N)` in
    /// **61,017 / 61,017** bones, every file is a forest (one parent per bone, acyclic), and a
    /// bone's local reference pose (`P`, `Rre`/`Rim`) is a **local** offset from its parent.
    pub parent: Option<usize>,
    pub reference_position: Vec3,
    pub reference_rotation: Quat,
}

/// A named reference skeleton from a `.bor`.
#[derive(Clone, Debug, PartialEq)]
pub struct Skeleton {
    pub bones: Vec<SkeletonBone>,
}

impl Skeleton {
    pub fn from_bor(bor: &BorDocument) -> Skeleton {
        let source = bor.bones();
        let count = source.len();
        let bones = source
            .into_iter()
            .enumerate()
            .map(|(index, bone)| {
                let (reference_position, reference_rotation) = match &bone.reference {
                    Some(pose) => (
                        Vec3::from_array(pose.position),
                        Quat::from_bor(pose.rotation_real, pose.rotation_imaginary),
                    ),
                    None => (Vec3::ZERO, Quat::IDENTITY),
                };
                SkeletonBone {
                    index,
                    name: bone.name,
                    id: bone.id,
                    // `F` is the parent index; `-1` and an out-of-range value both mean "root".
                    // The range check is what keeps a malformed `.bor` from indexing a bone that
                    // does not exist — the hierarchy is bounded against the input, never trusted.
                    parent: bone
                        .f
                        .filter(|f| *f >= 0)
                        .map(|f| f as usize)
                        .filter(|p| *p < count),
                    reference_position,
                    reference_rotation,
                }
            })
            .collect();
        Skeleton { bones }
    }

    pub fn load(path: &Path) -> R<Skeleton> {
        let doc = BorDocument::load(path).map_err(|e| path_err(ErrorKind::Parse, path, e))?;
        Ok(Skeleton::from_bor(&doc))
    }

    pub fn bone_count(&self) -> usize {
        self.bones.len()
    }

    /// Whether every bone's `Id` equals its file-order index — the measurement that makes the
    /// ordinal `.bob` binding and the id binding coincide.
    pub fn ids_are_ordinal(&self) -> bool {
        self.bones.iter().all(|b| b.id == Some(b.index as u32))
    }

    /// The bone with this `Id`.
    pub fn index_of_id(&self, id: u32) -> Option<usize> {
        self.bones
            .iter()
            .find(|b| b.id == Some(id))
            .map(|b| b.index)
    }

    /// The reference pose, one entry per bone.
    pub fn reference(&self) -> Vec<LocalPose> {
        self.bones
            .iter()
            .map(|b| LocalPose {
                position: b.reference_position,
                rotation: b.reference_rotation,
            })
            .collect()
    }

    /// The parent index of every bone, `None` for a root.
    pub fn parents(&self) -> Vec<Option<usize>> {
        self.bones.iter().map(|b| b.parent).collect()
    }

    /// Whether the parent links form a forest: every bone's parent is in range and no bone is its
    /// own ancestor. The corpus is a forest in **1,044 / 1,044** files (measured); this is the
    /// check that keeps a malformed `.bor` from being composed as if it were.
    pub fn is_forest(&self) -> bool {
        let n = self.bones.len();
        if self
            .bones
            .iter()
            .any(|b| b.parent.map(|p| p >= n).unwrap_or(false))
        {
            return false;
        }
        for start in 0..n {
            let mut seen = vec![false; n];
            let mut current = Some(start);
            let mut steps = 0usize;
            while let Some(b) = current {
                if steps > n {
                    return false;
                }
                if seen.get(b).copied().unwrap_or(true) {
                    return false;
                }
                if let Some(slot) = seen.get_mut(b) {
                    *slot = true;
                }
                current = self.bones.get(b).and_then(|bone| bone.parent);
                steps += 1;
            }
        }
        true
    }

    /// The **world** reference pose: the local reference poses composed down the `F` hierarchy.
    ///
    /// A bone's world transform is its parent's world transform times its own local one, so the
    /// reference skeleton is a tree rooted at the root bones (`F = -1`). Where a bone has no
    /// parent — the whole skeleton of a `.bor` whose `F` is missing — the composition is the
    /// local transform itself, which is the flat model this replaces; nothing here invents a
    /// parent.
    pub fn world_reference(&self) -> Vec<Mat4> {
        compose_hierarchy(&self.reference(), &self.parents())
    }

    /// The **world** pose at a `.bob` frame: the frame's local poses composed down the same
    /// hierarchy. The pose is padded or truncated to the bone count: a bone past the pose's
    /// last (a clip with fewer tracks than bones) is unbound and keeps its local **reference**
    /// pose (RENDER-06-I6: the bone keeps the channel it had, the rest pose on a first play).
    pub fn world_pose(&self, pose: &Pose) -> Vec<Mat4> {
        let locals: Vec<LocalPose> = (0..self.bones.len())
            .map(|b| pose.get(b).unwrap_or_else(|| self.reference_local(b)))
            .collect();
        compose_hierarchy(&locals, &self.parents())
    }

    /// The world transforms of the bones `wanted`, composed down their own chains only: entry
    /// `b` of [`Skeleton::world_pose`] (`local(b)` the pose's bone `b`) or of
    /// [`Skeleton::world_reference`] (`local` the reference), the same products bit for bit,
    /// without composing the bones off the chains (ours, perf4-r40: the effects' anchors want a
    /// handful of a figure's bones). `None` for a bone that is not wanted nor on a wanted chain.
    pub fn world_of_bones(
        &self,
        wanted: impl IntoIterator<Item = usize>,
        local: impl Fn(usize) -> LocalPose,
    ) -> Vec<Option<Mat4>> {
        compose_bones(
            self.bones.len(),
            |b| self.bones.get(b).and_then(|x| x.parent),
            local,
            wanted,
        )
    }

    /// Bone `b`'s local reference pose.
    pub fn reference_local(&self, b: usize) -> LocalPose {
        self.bones
            .get(b)
            .map_or(LocalPose::IDENTITY, |b| LocalPose {
                position: b.reference_position,
                rotation: b.reference_rotation,
            })
    }

    pub fn bone_names(&self) -> Vec<String> {
        self.bones.iter().map(|b| b.name.clone()).collect()
    }
}

/// A material: the heuristic name the MSB block yields, a base colour, an optional texture, the
/// UV tiling the block's own `TilingU` field asks for, and the block's **second texture stage**.
#[derive(Clone, Debug, PartialEq)]
pub struct Material {
    pub name: Option<String>,
    pub base_color: [f32; 4],
    /// Index into the owning [`Scene`]'s texture list.
    pub texture: Option<usize>,
    /// The UV tiling factor the material block carries (`SubMesh::material_tiling_u`), applied
    /// as `uv * uv_scale` at draw time. `[1.0, 1.0]` means "no scaling".
    ///
    /// The corpus's values are exactly `1.0` (the default), `16.0` and `4.0` (the terrain base
    /// and its `D` detail map, matching the paired `.msh`'s `TilingU`), and `0.0` for the
    /// screen-space UI and font materials. **`0.0` is left unscaled**: the field is measured to
    /// be zero there, but what the engine does with a zero tiling is not established, and
    /// multiplying a UV by zero would collapse the texture to one texel — a guess, not a
    /// reading. A negative or non-finite value is likewise left unscaled.
    pub uv_scale: [f32; 2],
    /// Index into the owning [`Scene`]'s texture list for the material's **second texture stage**,
    /// or `None` when the block's second name buffer is empty (7,955 of the 8,077 `mesh\` blocks).
    ///
    /// The `.msb` block carries the stage at `0x62` (name) and `0x5E` (tiling) and the `.msh`
    /// types the same map `[Map_Bump]`; the 120 named landscape blocks are the `…_<kind>D` detail
    /// maps. The second stage is **carried, resolved and reported**, and this renderer's single
    /// Lambert-plus-texture pass does **not** shade with it: a bump/detail combine is a shading
    /// effect, and effects are free to differ under D19 (`docs/PARITY.md` §4). Carrying the
    /// reference is a model fact; the shading is not claimed.
    pub second_texture: Option<usize>,
    /// The second stage's UV tiling (`SubMesh::material_second_tiling`), with the same rule and
    /// the same `0.0` exception as [`Material::uv_scale`].
    pub second_uv_scale: [f32; 2],
    /// How the material's pixels meet the frame (RENDER-01-03): the block's render-mode byte.
    pub blend: Blend,
    /// Whether the material writes depth (RENDER-01-03: the block's `DepthBuffered` flag).
    pub depth_write: bool,
    /// Whether the material's back faces are culled (RENDER-01-29 4d: the block's flag bit 2,
    /// which 0x00AFA610 turns into `D3DCULL_CCW`); a material without it draws both sides.
    pub cull_back: bool,
    /// Whether the material depth-tests (RENDER-01-29 4c: the block's flag bit 1, which
    /// 0x00AFA610 sends as D3DRS_ZENABLE). Set in every shipped block (census: flags {2, 3, 6, 7}
    /// over 11,182 blocks), so shipped scenes draw exactly as before; a block that clears it
    /// draws without a depth test, whatever its depth-write bit says.
    pub depth_test: bool,
    /// The material's texture address mode (RENDER-01-29 4c: the block byte at `+0x07`, image
    /// `+5` in 0x00AFA610). `0` in every shipped block (wrap, the one sampler the world draws
    /// with); the other modes take their own sampler.
    pub address: TextureAddress,
    /// How the material is shaded beyond its texture and the light (RENDER-01-13/14).
    pub shading: Shading,
    /// How much the material sways in the wind, `0..=1` (RENDER-01-27): a nature plant's leaves.
    /// Ours (the engine carries no such flag); set by [`Material::classify`] from the mesh and
    /// texture names ([`foliage_sway`]) and read by the object, shadow and mask vertex shaders.
    pub sway: f32,
    /// The plant's own wind motion (RENDER-03-12, ours): the mass model's species, set with the
    /// sway from the names ([`SwingKind::of_name`]).
    pub swing: SwingKind,
    /// The material's self-illumination colour (RENDER-01-03 / RENDER-01-23: the `.msb` block's
    /// `0xA6` word, `B, G, R, 0`; the shader's c10, `0x00946B10`, added after the light ×
    /// material diffuse term and therefore not multiplied by the diffuse). `0..=1`.
    pub self_illum: [f32; 3],
    /// A flat emission colour added to the lit colour AFTER the texture modulation (ours, for
    /// callers that drive a glow themselves: `lit = lit + emission`). Unlike `self_illum` it is
    /// not multiplied by the texel. Zero for every SF1 material; changed per frame through
    /// [`crate::gpu::GpuRenderer::apply_material_updates`].
    pub emission: [f32; 3],
    /// An overlay marker material: its pixels keep exactly their own colour, whatever the scene's
    /// light and fog are (ours, UI-01). The owner-coloured and hero-highlight figure markers
    /// (`live.rs`) are scene furniture, not lit surfaces: a lit box lost the highlight's yellow
    /// against the light and read as terrain (the marker test caught it). The frame's day dimming
    /// (`frame.terrain2.w`) still applies, so a marker stays honest in the dark.
    pub unlit: bool,
    /// A cut-out the black-sheet rule turned alpha-blended (RENDER-01-07, `black_sheet.rs`): its
    /// faint rim must sit at its own opacity. With multisampling the main pass draws it with the
    /// opaque pass, its alpha taken as the samples it covers (render2-r64 item 2), not blended:
    /// a blended sheet that writes depth hid the foliage drawn after it behind its own faint
    /// rim, and the sky showed through the trees.
    pub coverage_sheet: bool,
    /// A see-through part that casts a shadow because its mesh does (RENDER-06-D51): the engine
    /// asks the whole mesh, not the part. Set by [`Material::cast_with_mesh`]; `false` elsewhere.
    pub casts_with_mesh: bool,
    /// A lake part's own bump window (RENDER-01-58, `crate::water::LakeAnim`): `0` for every
    /// material that is not a lake.
    pub lake_anim: [f32; 2],
    /// A **sea** surface drawn at its own height rather than on SF1's camera-following sea grid
    /// (`Some(level)`, world units; `crate::fluid`). SF1's sea stays `None` and keeps its grid at
    /// [`crate::fluid::sea_level`]: byte-identical to the shipped look. A scene whose ocean bodies
    /// carry their own submesh heights (SpellForce 2's 22 `Ocean*` records sit at 6.5..100 world
    /// units, `SF2-RENDER-WATER`) sets the level and the surface draws exactly like a lake, in the
    /// sea's colour. `WaterBody::Sea` without it is SF1's grid; with it, the submesh's own surface.
    pub water_level: Option<f32>,
    /// The material's **specular highlight** ([`Specular`], RENDER-01-R28-matlook-1), or `None`
    /// for a surface with none — which is every SF1 material: its block
    /// (`VEC_Material::Parse_Diffuse` 0x005F71C0) carries no specular map and no exponent, so an
    /// SF1 scene leaves the field unset and draws exactly as before.
    pub specular: Option<Specular>,
    /// Index into the owning [`Scene`]'s texture list of the material's **tangent-space normal
    /// map**, or `None` for the vertex normal (RENDER-01-R28-matlook-2).
    ///
    /// The map holds the layout the renderer samples: the packed form SF2 ships (`<stem>_n.dds`,
    /// DXT5) has **x in the alpha channel, y in green**, each `0..255` meaning `-1..1`;
    /// [`TextureData::packed_normal_map`] rearranges it to **x in red, y in green** (z
    /// reconstructed in the shader) and keeps it **BC5** — two channels, no alpha, a quarter of
    /// the RGBA8 bytes (RENDER-01-R28-normbc5-1); BC5 has no sRGB form, so its one view is
    /// linear (it is a vector, not a colour). A mesh needs no tangent attribute: the basis is
    /// derived per pixel from the position and UV derivatives (`crate::shaders` `tangent_basis`),
    /// so SF1's vertex format and every SF1 draw stay as they were.
    pub normal_map: Option<usize>,
    /// How strongly [`Material::normal_map`] bends the shading normal, `0..=1` (`1` for the map as
    /// shipped). `0` with a map set draws the vertex normal.
    pub normal_strength: f32,
    /// What this figure body gets at Lighting Extreme (ours, owner 2026-12-09,
    /// [`crate::figure_fx`]): the ice golem's glass, the fire bodies' ember pulse. Set by
    /// [`Material::classify`] from the stems; changes no pixel below Extreme.
    pub figure_fx: crate::figure_fx::FigureFx,
}

/// A material's own specular highlight (RENDER-01-R28-matlook-1). **Ours**: SF1's engine has no
/// such term (its material image carries no specular map, `scene.rs`'s [`Shading`] note), so the
/// fields are an API a scene sets, not a rule read from SF1's data. SpellForce 2's materials
/// carry exactly these two things per material: a `spcl` texture (RGB the highlight's colour, its
/// alpha the team-colour mask) and a `spcl` parameter block whose `f32` is the shininess/exponent
/// (1,983 of Gold's 2,496 blocks are 16.0).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Specular {
    /// Index into the owning [`Scene`]'s texture list of the highlight's colour map (`spcl`'s
    /// RGB), or `None` for a white highlight. The map is sampled with the material's own UVs;
    /// its alpha is not read (it is SF2's team-colour mask, not a coverage).
    pub texture: Option<usize>,
    /// The Blinn-Phong exponent (the data's `spcl` parameter, shininess): larger is a smaller,
    /// sharper highlight. A value of 0 or less draws none.
    pub exponent: f32,
    /// The highlight's weight, `0..=1`: how much of the sun's and the lights' specular reaches the
    /// eye. `0` draws none.
    pub strength: f32,
}

impl Specular {
    /// The specular term a material's own data asks for: the exponent is used as it is, the
    /// strength is clamped and the renderer caps the sum ([`crate::shaders`] `SPECULAR_CAP`) so a
    /// bright map cannot blow out.
    pub fn new(texture: Option<usize>, exponent: f32, strength: f32) -> Specular {
        Specular {
            texture,
            exponent,
            strength: if strength.is_finite() {
                strength.clamp(0.0, 1.0)
            } else {
                0.0
            },
        }
    }

    /// Whether the term draws at all: a positive, finite exponent and a non-zero strength.
    pub fn draws(&self) -> bool {
        self.strength > 0.0 && self.exponent.is_finite() && self.exponent > 0.0
    }
}

/// How a material is shaded beyond texture x light (RENDER-01-13/14/24/25).
///
/// The material image carries no specular, shine or environment field (`VEC_Material::
/// Parse_Diffuse` 0x005F71C0 reads `Diffuse`, `Opacity`, `SelfIllumination`, the transparency
/// type and the flags, nothing else), so a **specular** term is a scene-set API of its own
/// ([`Material::specular`], RENDER-01-R28-matlook-1) rather than a variant here; this enum is the
/// reflection path. Which surfaces reflect is ours. Which surfaces are *metal or glass* is the
/// game's data, read once when the material is built ([`material_class`]): a weapon's chunk-2015
/// `WeaponMaterial`, the mesh's material word, and only as a last resort the texture's name
/// (RENDER-01-24).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Shading {
    /// Texture x light, as the original draws every material.
    #[default]
    Standard,
    /// The water surface ([`crate::water`]): its own pipeline, the material colour the body's.
    Water(WaterBody),
    /// Environment-mapped reflection (RENDER-01-25), from a metal or glass label.
    Reflective(Reflective),
    /// A refractive translucent surface ([`crate::refract`], RENDER-01-R32-refract32-1..4):
    /// SpellForce 2's "Reflect-Refract" materials. SF1 has none.
    Refractive(crate::refract::Refractive),
}

/// Which water a surface is (RENDER-01-13): the sea (`Ocean`), a lake (`Lake.Water`), or the
/// lake's second, darker pass (RENDER-01-58: the same surface drawn again with half the
/// atmosphere colour; `crate::water`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum WaterBody {
    Sea,
    Lake,
    /// The lake's second draw pass (0x007B8C60, RENDER-01-58). It is a lake for the pipeline and
    /// the shader, and is drawn after every lake's first pass.
    LakeSecond,
}

/// A reflective material's look (RENDER-01-25). The class and its strength are RENDER-01-24's
/// rule; the roughness is ours, because the game's material block names none (RENDER-01-23).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Reflective {
    pub class: MaterialClass,
    /// The environment reflection's contribution to the lit colour (`0..=1`).
    pub strength: f32,
    /// The sky cube's blur in mip levels: small is a sharp mirror, large a brushed metal.
    /// **Ours**; there is no shine/roughness value in the `.msb` block or the item data.
    pub roughness: f32,
}

impl Reflective {
    /// The reflective shading a class asks for, or `None` for a surface that stays dull.
    pub fn of(class: MaterialClass) -> Option<Self> {
        (class != MaterialClass::Other).then_some(Reflective {
            class,
            strength: class.reflectivity(),
            roughness: class.roughness(),
        })
    }
}

impl Shading {
    /// The environment reflection strength (`0` for a surface that does not reflect).
    pub fn reflectivity(self) -> f32 {
        match self {
            Shading::Reflective(r) => r.strength.clamp(0.0, 1.0),
            _ => 0.0,
        }
    }

    /// The reflective class, when the material has one.
    pub fn class(self) -> Option<MaterialClass> {
        match self {
            Shading::Reflective(r) => Some(r.class),
            _ => None,
        }
    }
}

/// What a surface's material is, as far as reflection goes (RENDER-01-24).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum MaterialClass {
    /// Cloth, leather, wood, bone, stone, flesh, or a name that says nothing.
    #[default]
    Other,
    /// The data's `Metal` (5) and `MagicMetal` (6), or a metal word in the mesh's name.
    Metal,
    /// Glass and crystal: a name-level class, the data has none. The strongest class.
    Glass,
}

impl MaterialClass {
    /// The class a chunk-2015 `WeaponMaterial` names (RENDER-01-23): 5 `Metal` and 6
    /// `MagicMetal` are metal; 1 `default`, 2 `Fist`, 3 `Wood`, 4 `Stone` and 7 `Bone` are
    /// explicitly not; 0 (the dangling weapon id 1 has no row) names nothing.
    pub fn of_weapon_material(value: u16) -> Option<Self> {
        match value {
            5 | 6 => Some(MaterialClass::Metal),
            1..=4 | 7 => Some(MaterialClass::Other),
            _ => None,
        }
    }

    /// The environment reflection strength RENDER-01-24 gives the class (ours).
    pub fn reflectivity(self) -> f32 {
        match self {
            MaterialClass::Metal => 0.40,
            MaterialClass::Glass => 0.55,
            MaterialClass::Other => 0.0,
        }
    }

    /// The sky-cube blur (mip level) of the class (**ours**).
    pub fn roughness(self) -> f32 {
        match self {
            MaterialClass::Metal => 0.55,
            MaterialClass::Glass => 0.15,
            MaterialClass::Other => 1.0,
        }
    }
}

/// Glass and crystal names (RENDER-01-24): a name-level class, not in the data.
const GLASS_WORDS: &[&str] = &[
    "glass", "crystal", "kristall", "mirror", "spiegel", "prism", "window",
];
/// Metal words. RENDER-01-24: a metal word wins over a second material word, so
/// `leather_plate` and `chain_plate_bones` are metal.
const METAL_WORDS: &[&str] = &[
    "plate", "chain", "scale", "mail", "metal", "silver", "steel", "gold", "iron", "mithrill",
    "mithril", "bronze",
];
/// Cloth, leather, bone, wood, stone and flesh words: an explicit non-metal name stops the
/// texture fallback.
const OTHER_WORDS: &[&str] = &[
    "cloth", "leather", "robe", "linen", "padded", "garments", "pelt", "fur", "silk", "bone",
    "bones", "ivory", "wood", "staff", "stab", "club", "cudgel", "totem", "timber", "stone",
    "rock", "flesh", "skin",
];

/// The class a name says, `None` when it carries no material word (RENDER-01-24).
///
/// Glass wins first, then metal, then the explicit non-metal words. A word is a whole
/// underscore/hyphen/dot-separated token, so a clan name such as `ironheart` is not `iron`;
/// `magestaff` and `breastplate` still match their suffix. The words are ours: the engine has
/// no material table for armour, so the worn mesh's name is the label.
fn class_of_name(name: &str) -> Option<MaterialClass> {
    /// Compound tokens the corpus ships (`magestaff`, `tabernaclestaff`, `breastplate`).
    const SUFFIX_WORDS: &[&str] = &["staff", "stab", "mail", "plate", "club", "cudgel"];
    let name = name.to_ascii_lowercase();
    // Decals, effects, UI and landscape files are not shaded surfaces: a steel-coloured forge
    // decal is a picture on the ground, not a metal object (ours, RENDER-01-24's name-level
    // guard).
    if ["decal", "effect_", "ui_", "landscape_"]
        .iter()
        .any(|w| name.contains(w))
    {
        return None;
    }
    let has = |words: &[&str]| {
        name.split(|c: char| !c.is_ascii_alphanumeric())
            .any(|part| {
                words
                    .iter()
                    .any(|w| part == *w || (SUFFIX_WORDS.contains(w) && part.ends_with(w)))
            })
    };
    if has(GLASS_WORDS) {
        Some(MaterialClass::Glass)
    } else if has(METAL_WORDS) {
        Some(MaterialClass::Metal)
    } else if has(OTHER_WORDS) {
        Some(MaterialClass::Other)
    } else {
        None
    }
}

/// How much a surface sways in the wind (RENDER-01-27), `0` or `1`. **Ours**: the engine carries
/// no sway flag, so the foliage is picked by name: a `nature_*` mesh (or texture) whose name also
/// says it is a plant (tree, bush, reed, grass, fern, flower, berry, wheat, herb, vine, leaf,
/// hedge, lenya). None of the nature meshes ships a `.bob`, so this is the only way the decorative plants move.
pub fn foliage_sway(mesh: Option<&str>, texture: Option<&str>) -> f32 {
    let names = [mesh.unwrap_or(""), texture.unwrap_or("")];
    let nature = names
        .iter()
        .any(|n| n.to_ascii_lowercase().contains("nature_"));
    let plant = names.iter().any(|n| {
        let n = n.to_ascii_lowercase();
        [
            "tree", "bush", "reed", "grass", "fern", "flower", "berry", "wheat", "herb", "vine",
            "leaf", "plant", "foliage", "hedge", "lenya",
        ]
        .iter()
        .any(|k| n.contains(k))
    });
    if nature && plant {
        1.0
    } else {
        0.0
    }
}

/// The material class of a surface (RENDER-01-24), strongest first:
///
/// 1. glass/crystal in the mesh or texture name (the strongest class; a crystal blade stays
///    glass even when its item's own material names the wooden shaft);
/// 2. the item's chunk-2015 `WeaponMaterial` (`weapon_material`, 0 = no row);
/// 3. the mesh name's material word;
/// 4. the texture name, only when the mesh says nothing;
/// 5. otherwise `Other` - it is not guessed.
pub fn material_class(
    weapon_material: u16,
    mesh: Option<&str>,
    texture: Option<&str>,
) -> MaterialClass {
    if mesh.and_then(class_of_name) == Some(MaterialClass::Glass)
        || texture.and_then(class_of_name) == Some(MaterialClass::Glass)
    {
        return MaterialClass::Glass;
    }
    if let Some(class) = MaterialClass::of_weapon_material(weapon_material) {
        return class;
    }
    mesh.and_then(class_of_name)
        .or_else(|| texture.and_then(class_of_name))
        .unwrap_or(MaterialClass::Other)
}

/// The sky and water art the renderer's own passes use (RENDER-01-11/13): the ocean's two
/// normal maps (`texture\waternormal.dds`, `texture\waternormal2.dds`, which the ocean loads when
/// it draws with shaders, 0x00892CB0) and the weathers' cloud layers (`sky_layer_cirrus`,
/// `sky_layer3`, `sky_layer2`, `WeatherCloudLayer` in `ConWeatherInit.lua`), packed one layer a
/// channel by `water::pack_cloud_layers` (RENDER-03-20). They are not scene textures: the normal
/// maps are sampled linear and the cloud layers for their intensity.
///
/// `sky_layer` and `star` are the engine's own dome and star art (**RENDER-02-09**, the owner's
/// round-35 "the skybox looks like a placeholder at day with no texture; the night has square
/// stars"): `sky_layer1` is the shipped atmosphere/cloud dome texture and `sky_star` the round
/// soft star sprite the engine stamps for each star, so the sky is textured with the game's own
/// art instead of a bare gradient and procedural squares.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Environment {
    pub water_normals: [Option<TextureData>; 2],
    pub clouds: Option<TextureData>,
    pub sky_layer: Option<TextureData>,
    pub star: Option<TextureData>,
    /// The original sky's own art (lane classic-r39, C9): `sky_detail` (the dome), `sky_sun` and
    /// `sky_moon` side by side, one [`crate::water::CLASSIC_SKY_TILE`]-texel square each
    /// (`water::classic_sky_atlas`).
    pub classic_sky: Option<TextureData>,
    /// The sun's glare art (RENDER-02-12): `sky_sunblend` (the halo) and `sky_lensflare` side by
    /// side (`shafts::glare_atlas`).
    pub glare: Option<TextureData>,
    /// The original lakes' bump frames (lane classic-r39, C8): `texture\water\wm_0000` ..
    /// `wm_0063`, 64 x 64 each, in an 8 x 8 atlas (`water::lake_frame_atlas`).
    pub lake_frames: Option<TextureData>,
}

/// How a material's pixels combine with what is already drawn (RENDER-01-03).
///
/// The `.msb` material block carries a render-mode byte at `+0x0A` (`VEC_Material +0x08`,
/// written by `VEC_Material::Parse_Diffuse` 0x005F71C0 from the exporter's `TrancparencyType`).
/// `REB_Map::SetMapToRenderState` (0x00AFA610) turns it into the D3D source/destination blend
/// pair and the alpha test: modes 0, 1 and 2 draw with the alpha test on, the others with it
/// off. The test itself is static (0x00D04F24: `ALPHAFUNC` GREATER, `ALPHAREF` 0), so a texel
/// whose alpha is 0 is never drawn: that is what cuts leaves, hair and hems out of their quads.
#[derive(
    Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize,
)]
pub enum Blend {
    /// Mode 0 (`ONE_ZERO`): `ONE, ZERO`, alpha-tested.
    #[default]
    Opaque,
    /// Mode 1 (`Additive`): `SRCALPHA, ONE`, alpha-tested.
    Additive,
    /// Mode 2 (`SRCALPHA_INVSRCALPHA`): `SRCALPHA, INVSRCALPHA`, alpha-tested.
    Alpha,
    /// Mode 3 (`Multiplicative`): `DESTCOLOR, ONE`.
    DestAdd,
    /// Mode 4 (`Invers`): `ZERO, INVSRCCOLOR`.
    Invert,
    /// Mode 5 (`DESTCOLOR_INVSRCALPHA`): `DESTCOLOR, INVSRCALPHA`.
    DestInvAlpha,
    /// Mode 6 (`ONE_INVSRCALPHA`): `ONE, INVSRCALPHA`.
    Premultiplied,
    /// Mode 7 (`ONE_ONE`): `ONE, ONE`.
    AddOne,
    /// Mode 8 (`DESTCOLOR_SRCCOLOR`): `DESTCOLOR, SRCCOLOR`.
    Modulate2x,
    /// Mode 9 (`DESTCOLOR_ZERO`): `DESTCOLOR, ZERO`.
    Multiply,
}

impl Blend {
    /// Every blend, in mode order.
    pub const ALL: [Blend; 10] = [
        Blend::Opaque,
        Blend::Additive,
        Blend::Alpha,
        Blend::DestAdd,
        Blend::Invert,
        Blend::DestInvAlpha,
        Blend::Premultiplied,
        Blend::AddOne,
        Blend::Modulate2x,
        Blend::Multiply,
    ];

    /// The blend of a mode byte; a byte the parser cannot write (`> 9`) is opaque.
    pub fn from_mode(mode: u8) -> Blend {
        Blend::ALL
            .get(usize::from(mode))
            .copied()
            .unwrap_or_default()
    }

    /// The mode byte of a blend.
    pub fn mode(self) -> u8 {
        Blend::ALL.iter().position(|b| *b == self).unwrap_or(0) as u8
    }

    /// Whether the alpha test is on (modes 0, 1, 2).
    pub fn alpha_tested(self) -> bool {
        matches!(self, Blend::Opaque | Blend::Additive | Blend::Alpha)
    }

    /// The blend and the opacity (`0..=1`) a raw 206-byte `.msb` material block asks for:
    /// the mode byte at `+0x0A`, the opacity byte at `+0x0B` (`Opacity * 255`). A block too short
    /// to carry them is opaque.
    pub fn from_material_block(raw: &[u8]) -> (Blend, f32) {
        let mode = raw.get(0x0A).copied().unwrap_or(0);
        let opacity = raw.get(0x0B).copied().unwrap_or(255);
        (Blend::from_mode(mode), f32::from(opacity) / 255.0)
    }

    /// Whether a material block writes depth: its flag byte `+0x0C` bit 0 (`DepthBuffered`,
    /// 0x005F71C0; 0x00AFA610 feeds it to the depth-write state). A short block writes depth.
    pub fn block_writes_depth(raw: &[u8]) -> bool {
        raw.get(0x0C).is_none_or(|f| f & 1 != 0)
    }

    /// Whether a part of this material block puts its **whole mesh** into the engine's shadow map
    /// (RENDER-06-D51; the mask 0x007B54F0 / 0x007B5550): an opaque block (mode 0 at full
    /// opacity), or one whose flag byte `+0x06` carries bit 1 or 2 (a `UserData` of 3 or 5) or
    /// whose depth bias `+0x0D` is 1, which the mesh build turns into bit 1 (0x0079BA40).
    pub fn block_in_shadow_mask(raw: &[u8]) -> bool {
        let byte = |at: usize, short: u8| raw.get(at).copied().unwrap_or(short);
        byte(0x06, 0) & 0b110 != 0
            || byte(0x0D, 0) == 1
            || (byte(0x0A, 0) == 0 && byte(0x0B, 255) == 255)
    }

    /// Whether a material block culls back faces: its flag byte `+0x0C` bit 2. The engine's
    /// state fill (0x00AFA610) sets the cull state to `D3DCULL_CCW` for bit 2, `D3DCULL_CW` for
    /// bit 3, else none, and 0x005D2B90 / 0x005D0CF0 send it as `D3DRS_CULLMODE`. Bit 3 is set
    /// in no shipped block (corpus census, round 68), so only bit 2 is carried. A short block
    /// draws both sides.
    pub fn block_culls_back(raw: &[u8]) -> bool {
        raw.get(0x0C).is_some_and(|f| f & 4 != 0)
    }

    /// Whether a material block depth-tests: its flag byte `+0x0C` bit 1 (0x00AFA610 sends it
    /// as D3DRS_ZENABLE). A short block tests, as every pipeline did before the bit was read.
    pub fn block_depth_test(raw: &[u8]) -> bool {
        raw.get(0x0C).is_none_or(|f| f & 2 != 0)
    }
}

/// Whether a mesh is drawn into the engine's shadow map: one of its blocks is in the mask
/// ([`Blend::block_in_shadow_mask`], RENDER-06-D51).
pub fn msb_in_shadow_mask(doc: &MsbDocument) -> bool {
    doc.submeshes
        .iter()
        .any(|s| Blend::block_in_shadow_mask(&s.material_raw))
}

/// A material block's texture address mode (`+0x07`; 0x00AFA610's switch on image `+5` sends
/// 0..=4 as the D3D address modes 1..=5). The engine stops on any other byte ("illegal texture
/// address mode in material map"); a block this crate reads falls back to wrap, as an unknown
/// blend mode falls back to opaque.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TextureAddress {
    Wrap,
    Mirror,
    Clamp,
    Border,
    MirrorOnce,
}

impl TextureAddress {
    /// The address mode of a raw 206-byte `.msb` material block: the byte at `+0x07`. A short
    /// block wraps.
    pub fn from_block(raw: &[u8]) -> Self {
        match raw.get(0x07).copied().unwrap_or(0) {
            1 => Self::Mirror,
            2 => Self::Clamp,
            3 => Self::Border,
            4 => Self::MirrorOnce,
            _ => Self::Wrap,
        }
    }

    /// The mode byte of an address mode (the `+0x07` values above).
    pub fn mode(self) -> u8 {
        match self {
            Self::Wrap => 0,
            Self::Mirror => 1,
            Self::Clamp => 2,
            Self::Border => 3,
            Self::MirrorOnce => 4,
        }
    }
}

impl Material {
    /// A mode-0 material whose texture is a translucent sheet (cobwebs on the wall towers and
    /// the spider nests, whose textures hold no opaque texel) is drawn alpha-blended without
    /// writing depth. Draft rule, ours: the blocks say mode 0 (`ONE_ZERO`), which would paint the
    /// whole sheet solid, and the owner sees the original blend them (RENDER-01-03).
    pub fn promote_translucent_sheet(&mut self, texture: Option<&TextureData>) {
        if self.blend == Blend::Opaque && texture.is_some_and(TextureData::is_translucent_sheet) {
            self.blend = Blend::Alpha;
            self.depth_write = false;
        }
    }

    /// Let a see-through part cast when its mesh does (RENDER-06-D51): the engine's shadow pass asks
    /// the mesh's mask once and then draws every part of it (0x0094D720), so the leaf cards of
    /// the mountain birches cast with their trunk. `mesh_casts` is whether any block of the mesh
    /// is in the mask ([`Blend::block_in_shadow_mask`]).
    ///
    /// Only the modes that cover what is behind them (2 and 6). The engine draws a glow (the
    /// adding modes: a lantern's halo, a magic blade's shine) into the map too; ours keeps light
    /// from casting a shadow.
    pub fn cast_with_mesh(&mut self, mesh_casts: bool) {
        self.casts_with_mesh =
            mesh_casts && matches!(self.blend, Blend::Alpha | Blend::Premultiplied);
    }

    pub fn flat(name: Option<String>, base_color: [f32; 4]) -> Material {
        Material {
            name,
            base_color,
            texture: None,
            uv_scale: [1.0, 1.0],
            second_texture: None,
            second_uv_scale: [1.0, 1.0],
            blend: Blend::Opaque,
            depth_write: true,
            cull_back: false,
            depth_test: true,
            address: TextureAddress::Wrap,
            shading: Shading::Standard,
            sway: 0.0,
            swing: SwingKind::None,
            self_illum: [0.0; 3],
            emission: [0.0; 3],
            unlit: false,
            coverage_sheet: false,
            casts_with_mesh: false,
            lake_anim: [0.0; 2],
            water_level: None,
            specular: None,
            normal_map: None,
            normal_strength: 1.0,
            figure_fx: crate::figure_fx::FigureFx::None,
        }
    }

    /// An overlay marker material ([`Material::unlit`]): a flat colour drawn exactly, whatever the
    /// scene's light is. The figure marker boxes (owner colour, hero highlight) use it.
    pub fn marker(name: Option<String>, base_color: [f32; 4]) -> Material {
        Material {
            unlit: true,
            coverage_sheet: false,
            ..Material::flat(name, base_color)
        }
    }

    /// A material from an `.msb` submesh block: its texture (resolved by the caller), its tiling,
    /// its blend, opacity and depth write (RENDER-01-03).
    pub fn from_block(name: Option<String>, texture: Option<usize>, raw: &[u8]) -> Material {
        let (blend, opacity) = Blend::from_material_block(raw);
        // The opacity only weighs a blended pass; an opaque one is written whole.
        let alpha = if blend == Blend::Opaque { 1.0 } else { opacity };
        // RENDER-01-23 (0x0079BA40 / 0x007A0D30 / 0x0079C100): the engine loader keeps the
        // diffuse RGB (block +0xA2..+0xA4 = B, G, R) only when the material's UserData byte
        // (block +0x06) has bit 0 set, and forces the word to white on every other part. The
        // mesh loader keeps the block's byte verbatim; only the kept blocks tint the texel.
        // The material alpha stays the opacity above (the kept diffuse alpha is 0xFF).
        let keeps_diffuse = raw.get(0x06).is_some_and(|user| user & 1 != 0);
        let channel = |at: usize| {
            if keeps_diffuse {
                f32::from(raw.get(at).copied().unwrap_or(255)) / 255.0
            } else {
                1.0
            }
        };
        Material {
            name,
            base_color: [channel(0xA4), channel(0xA3), channel(0xA2), alpha],
            texture,
            uv_scale: Material::uv_scale(sf_assets::msb::material_tiling_u_from_block(raw)),
            second_texture: None,
            second_uv_scale: [1.0, 1.0],
            blend,
            depth_write: Blend::block_writes_depth(raw),
            cull_back: Blend::block_culls_back(raw),
            depth_test: Blend::block_depth_test(raw),
            address: TextureAddress::from_block(raw),
            shading: Shading::Standard,
            sway: 0.0,
            swing: SwingKind::None,
            self_illum: [
                raw.get(0xA8).copied().unwrap_or(0) as f32 / 255.0,
                raw.get(0xA7).copied().unwrap_or(0) as f32 / 255.0,
                raw.get(0xA6).copied().unwrap_or(0) as f32 / 255.0,
            ],
            emission: [0.0; 3],
            unlit: false,
            coverage_sheet: false,
            casts_with_mesh: false,
            lake_anim: [0.0; 2],
            water_level: None,
            specular: None,
            normal_map: None,
            normal_strength: 1.0,
            figure_fx: crate::figure_fx::FigureFx::None,
        }
    }

    /// Label this material metal, glass or dull (RENDER-01-24) and select its reflection
    /// (RENDER-01-25). `weapon_material` is the chunk-2015 column of the item the mesh belongs
    /// to (0 when it is not a weapon), `mesh` the mesh or figure part's stem and `texture` the
    /// first stage's name. Called once, where the material is built; there is no per-frame
    /// name test.
    pub fn classify(&mut self, weapon_material: u16, mesh: Option<&str>, texture: Option<&str>) {
        self.shading = Reflective::of(material_class(weapon_material, mesh, texture))
            .map_or(Shading::Standard, Shading::Reflective);
        self.sway = foliage_sway(mesh, texture);
        self.figure_fx = crate::figure_fx::of_names(mesh, texture);
        // The species asks the names too: the bare words win separately from the plant word.
        let names = [
            mesh.unwrap_or("").to_ascii_lowercase(),
            texture.unwrap_or("").to_ascii_lowercase(),
        ]
        .join(" ");
        self.swing = if self.sway > 0.0 {
            SwingKind::of_name(&names)
        } else {
            SwingKind::None
        };
    }

    /// The tiling factor a material block asks for, as a UV scale, or `None` when the block
    /// carries none that may be applied (`0.0`, negative, or non-finite — see
    /// [`Material::uv_scale`]).
    ///
    /// `TilingV` is **not** read: the corpus's `.msh` records declare `TilingV = 1` for every
    /// bitmap, so no value in the data distinguishes a `TilingV` field from a constant.
    pub fn uv_scale_from_tiling(tiling_u: Option<f32>) -> Option<[f32; 2]> {
        let tiling = tiling_u?;
        (tiling.is_finite() && tiling > 0.0).then_some([tiling, tiling])
    }

    /// The UV scale a material stage applies: `[1.0, 1.0]` when the field's value may not be
    /// applied (a `0.0`, a negative, a non-finite, or a record the file did not carry).
    ///
    /// This is the one place both routes read, so an `.msb` block and the `.msh` map it was
    /// exported from cannot apply different rules.
    pub fn uv_scale(tiling: Option<f32>) -> [f32; 2] {
        Material::uv_scale_from_tiling(tiling).unwrap_or([1.0, 1.0])
    }
}

/// A texture ready to upload: the decoded RGBA8 mip, or the shipped block form.
///
/// Which of the two a texture carries is decided where it is loaded (`crate::art`): a
/// block-compressed DDS without transparent texels keeps its own blocks — the GPU samples
/// them natively, no texel is decoded, no mip is re-made (`docs/spec/RENDER-01-22.md`) —
/// everything else decodes as before. Consumers that need pixels ask for them
/// ([`TextureData::texels`]); the rules stated over alpha read the alpha classification
/// ([`TextureData::is_translucent_sheet`], [`TextureData::is_fully_opaque`]), which both
/// forms answer without a decode.
#[derive(Clone, Debug, PartialEq)]
pub struct TextureData {
    pub name: String,
    pub width: u32,
    pub height: u32,
    pub pixels: TexturePixels,
    /// The verdicts computed from the texels, taken when they are first in hand and kept when
    /// the pixels are released (PERF-01-RAM): every pixel-derived rule reads these.
    pub verdicts: Option<TexelVerdicts>,
}

/// A texture someone may still hold: its facts, and its pixels only while another holder keeps
/// them ([`TextureData::downgrade`]). What [`crate::art::Art`] remembers of a load, so a second
/// asker shares the buffer without the cache keeping any of it alive (PERF-01-90).
#[derive(Debug)]
pub struct WeakTexture {
    name: String,
    width: u32,
    height: u32,
    pixels: WeakPixels,
    verdicts: Option<TexelVerdicts>,
}

#[derive(Debug)]
enum WeakPixels {
    Rgba8(Weak<Vec<u8>>),
    Blocks(Weak<BlockImage>),
}

impl WeakTexture {
    /// The texture again, sharing the pixels; `None` once the last holder let them go.
    pub fn upgrade(&self) -> Option<TextureData> {
        Some(TextureData {
            name: self.name.clone(),
            width: self.width,
            height: self.height,
            pixels: match &self.pixels {
                WeakPixels::Rgba8(texels) => TexturePixels::Rgba8(texels.upgrade()?),
                WeakPixels::Blocks(image) => TexturePixels::Blocks(image.upgrade()?),
            },
            verdicts: self.verdicts,
        })
    }
}

/// What a texture's texels say about it, computed once (PERF-01-RAM): the alpha class a
/// material's blend needs, the walk rule's opacity, the black-sheet and decal verdicts. A
/// streamed texture's shape carries the alpha class the file's header declares
/// ([`TextureData::streamed`]); the texel scans are filled in when the texels are in hand.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TexelVerdicts {
    /// Every texel fully opaque (the walk rule lifts the ground only under such a mesh).
    pub fully_opaque: bool,
    /// Some texel drawn and none fully opaque (the cobweb sheets, RENDER-01-03).
    pub translucent_sheet: bool,
    /// Fully opaque and fully transparent texels, nothing between (leaves, fences).
    pub cut_out: bool,
    /// A ground decal's dark, see-through wash (RENDER-01-07, round 45).
    pub ground_decal: bool,
    /// An opaque black sheet (RENDER-01-07).
    pub black_sheet: bool,
}

impl TexelVerdicts {
    /// The verdicts of a texture whose texels are in hand.
    pub fn from_texels(data: &TextureData) -> TexelVerdicts {
        TexelVerdicts {
            fully_opaque: data.is_fully_opaque(),
            translucent_sheet: data.is_translucent_sheet(),
            cut_out: cut_out_of(data),
            ground_decal: crate::black_sheet::is_ground_decal_sheet(data),
            black_sheet: crate::black_sheet::is_black_sheet(data),
        }
    }
}

/// The cut-out class from a texture's alpha coverage: a hole and an opaque texel, no partial
/// one (leaves, fences, hair cards).
fn cut_out_of(data: &TextureData) -> bool {
    match &data.pixels {
        TexturePixels::Blocks(blocks) => {
            blocks.alpha.holes && blocks.alpha.opaque && !blocks.alpha.partial
        }
        TexturePixels::Rgba8(rgba8) => {
            let (mut holes, mut opaque, mut partial) = (false, false, false);
            for px in rgba8.as_chunks::<4>().0 {
                match px[3] {
                    0 => holes = true,
                    255 => opaque = true,
                    _ => partial = true,
                }
            }
            holes && opaque && !partial
        }
    }
}

/// The pixels a [`TextureData`] carries. They are shared (PERF-01-89): a clone of a texture
/// (a model's copy in the scene, the scene handed to the renderer) holds the same buffer, and
/// [`TextureData::release_pixels`] drops this holder's share only.
#[derive(Clone, Debug, PartialEq)]
pub enum TexturePixels {
    /// RGBA8, `width * height * 4` bytes, mip 0.
    Rgba8(Arc<Vec<u8>>),
    /// The shipped BC1/BC2/BC3 blocks with the file's own mip chain.
    Blocks(Arc<BlockImage>),
}

impl TexturePixels {
    /// RGBA8 pixels, mip 0.
    pub fn rgba(texels: Vec<u8>) -> TexturePixels {
        TexturePixels::Rgba8(Arc::new(texels))
    }

    /// A block image.
    pub fn blocks(image: BlockImage) -> TexturePixels {
        TexturePixels::Blocks(Arc::new(image))
    }
}

impl TextureData {
    /// Whether the texture is a translucent sheet: some texel is drawn (alpha > 0) and none is
    /// fully opaque. Cut-outs (leaves, hair, hems) keep opaque texels; the cobweb sheets do not
    /// (RENDER-01-03, draft rule).
    pub fn is_translucent_sheet(&self) -> bool {
        // The verdict is taken once, when the texels are first in hand, and survives their
        // release (PERF-01-RAM): no consumer reads pixels after the release.
        if let Some(verdict) = self.verdicts {
            return verdict.translucent_sheet;
        }
        match &self.pixels {
            TexturePixels::Rgba8(rgba8) => {
                let mut drawn = false;
                for px in rgba8.as_chunks::<4>().0 {
                    match px[3] {
                        255 => return false,
                        0 => {}
                        _ => drawn = true,
                    }
                }
                drawn
            }
            TexturePixels::Blocks(blocks) => blocks.alpha.is_translucent_sheet(),
        }
    }

    /// Whether every texel is fully opaque: the walk rule lifts the ground only under a mesh
    /// whose texture can never reveal a hole (`walk.rs`). Taken once, kept after the release.
    pub fn is_fully_opaque(&self) -> bool {
        if let Some(verdicts) = self.verdicts {
            return verdicts.fully_opaque;
        }
        match &self.pixels {
            TexturePixels::Rgba8(rgba8) => rgba8.as_chunks::<4>().0.iter().all(|px| px[3] == 255),
            TexturePixels::Blocks(blocks) => blocks.alpha.is_fully_opaque(),
        }
    }

    /// The texel verdicts, taken if they are not yet known (the texels must be in hand then).
    pub fn verdicts(&self) -> Option<TexelVerdicts> {
        if let Some(verdicts) = self.verdicts {
            return Some(verdicts);
        }
        if self.pixels_released() {
            return None;
        }
        Some(TexelVerdicts::from_texels(self))
    }

    /// The decoded RGBA8 mip when it is held, `None` when the texture is the shipped block
    /// form (ask [`TextureData::texels`] for the texels then).
    pub fn rgba8(&self) -> Option<&[u8]> {
        match &self.pixels {
            TexturePixels::Rgba8(rgba8) => Some(rgba8),
            TexturePixels::Blocks(_) => None,
        }
    }

    /// The decoded RGBA8 mip, decoding the shipped blocks when needed. The decode is the
    /// block decode `sf-image` also uses, so the texels are the decoded path's own; only the
    /// callers that truly need pixels (the bust, the tools) pay it.
    pub fn texels(&self) -> R<Cow<'_, [u8]>> {
        match &self.pixels {
            TexturePixels::Rgba8(rgba8) => Ok(Cow::Borrowed(rgba8)),
            TexturePixels::Blocks(blocks) => Ok(Cow::Owned(
                blocks
                    .decode_mip0()
                    .map_err(|e| err(ErrorKind::Parse, format!("texture '{}': {e}", self.name)))?
                    .pixels,
            )),
        }
    }

    /// The texture's facts with a weak hold on its pixels ([`WeakTexture`]).
    pub fn downgrade(&self) -> WeakTexture {
        WeakTexture {
            name: self.name.clone(),
            width: self.width,
            height: self.height,
            pixels: match &self.pixels {
                TexturePixels::Rgba8(texels) => WeakPixels::Rgba8(Arc::downgrade(texels)),
                TexturePixels::Blocks(image) => WeakPixels::Blocks(Arc::downgrade(image)),
            },
            verdicts: self.verdicts,
        }
    }

    /// Whether another holder keeps the same pixel buffer as this one.
    pub fn pixels_shared(&self) -> bool {
        match &self.pixels {
            TexturePixels::Rgba8(texels) => Arc::strong_count(texels) > 1,
            TexturePixels::Blocks(image) => Arc::strong_count(image) > 1,
        }
    }

    /// Bytes the held pixels occupy: the RGBA8 mip, or the shipped block surfaces.
    pub fn bytes(&self) -> usize {
        match &self.pixels {
            TexturePixels::Rgba8(rgba8) => rgba8.len(),
            TexturePixels::Blocks(blocks) => blocks.bytes(),
        }
    }

    /// A texture the streaming load answers with (PERF-01-RAM): its name, size and the file's
    /// pixel format, **no pixels**. The renderer reads and uploads the file when the scene is
    /// built ([`crate::gpu::GpuRenderer::upload_released`]); the map's texture bytes are never
    /// all held at once.
    pub fn streamed(
        name: impl Into<String>,
        width: u32,
        height: u32,
        format: sf_image::PixelFormat,
    ) -> Option<TextureData> {
        Self::streamed_with_alpha(
            name,
            width,
            height,
            format,
            sf_image::AlphaCoverage {
                holes: false,
                opaque: true,
                partial: false,
            },
        )
    }

    /// [`TextureData::streamed`] with the alpha class the file's header declares (a curated
    /// KTX2's `AlphaClass`): the pixel-derived verdicts are known before any texel is read, so
    /// the material, walk and black-sheet rules take the same branch as with the pixels in hand
    /// (PERF-01-RAM).
    pub fn streamed_with_alpha(
        name: impl Into<String>,
        width: u32,
        height: u32,
        format: sf_image::PixelFormat,
        alpha: sf_image::AlphaCoverage,
    ) -> Option<TextureData> {
        if width == 0 || height == 0 {
            return None;
        }
        Some(TextureData {
            name: name.into(),
            width,
            height,
            pixels: TexturePixels::blocks(BlockImage {
                format,
                width,
                height,
                levels: Vec::new(),
                alpha,
            }),
            verdicts: Some(TexelVerdicts {
                fully_opaque: !alpha.holes && !alpha.partial,
                translucent_sheet: !alpha.opaque && alpha.partial,
                cut_out: alpha.holes && alpha.opaque && !alpha.partial,
                ground_decal: false,
                black_sheet: false,
            }),
        })
    }

    /// The pixel format a texture's file declares, when the texture carries it (a streamed one
    /// always does; a decoded one is RGBA8).
    pub fn pixel_format(&self) -> Option<sf_image::PixelFormat> {
        match &self.pixels {
            TexturePixels::Rgba8(_) => Some(sf_image::PixelFormat::Masked { bits: 32 }),
            TexturePixels::Blocks(blocks) => Some(blocks.format),
        }
    }

    /// Whether the pixels were dropped ([`TextureData::release_pixels`]): the identity is all
    /// that is left.
    pub fn pixels_released(&self) -> bool {
        match &self.pixels {
            TexturePixels::Rgba8(rgba8) => rgba8.is_empty(),
            TexturePixels::Blocks(blocks) => blocks.levels.is_empty(),
        }
    }

    /// Drop the pixels (they are on the GPU now); returns the bytes freed. The identity stays
    /// for [`crate::gpu::GpuRenderer::extend`].
    pub fn release_pixels(&mut self) -> usize {
        // A texture with no file behind it (a face head's, FACE-02-20) cannot be read again by
        // name: it keeps its pixels.
        if self.name.starts_with(crate::face_head::TEXTURE_PREFIX) {
            return 0;
        }
        // The texel verdicts are taken before the texels go (PERF-01-RAM): every pixel-derived
        // rule reads them afterwards.
        if self.verdicts.is_none() && !self.pixels_released() {
            self.verdicts = self.verdicts();
        }
        let freed = self.bytes();
        // A new, empty buffer: the other holders of the shared one keep it, and the buffer goes
        // with its last holder. (`Vec::clear` kept the RGBA8 buffer's memory.)
        match &mut self.pixels {
            TexturePixels::Rgba8(rgba8) => *rgba8 = Arc::default(),
            TexturePixels::Blocks(blocks) => {
                *blocks = Arc::new(BlockImage {
                    format: blocks.format,
                    width: blocks.width,
                    height: blocks.height,
                    levels: Vec::new(),
                    alpha: blocks.alpha,
                });
            }
        }
        freed
    }

    /// A tangent-space normal map from a shipped **packed** picture ([`Material::normal_map`],
    /// RENDER-01-R28-matlook-2 and RENDER-01-R28-normbc5-1): the two varying channels of the file
    /// are rearranged to the layout the renderer samples — **x into red, y into green** (z is
    /// reconstructed in the shader, nothing else is read) — and the result is kept **compressed**:
    /// BC5 (two channels, one byte per texel) when the picture's sides are whole 4×4 blocks, which
    /// is the form every shipped normal map has, so a 512² map is 262,144 bytes instead of the
    /// 1,048,576 an RGBA8 upload held. A non-block-aligned picture (a tiny test map) falls back to
    /// RGBA8 with the same x/red, y/green layout: a BC5 block cannot be written for a side that is
    /// not a block, and the upload path decodes it the same way.
    ///
    /// `x_channel` and `y_channel` name the byte each axis sits in (0 red, 1 green, 2 blue, 3
    /// alpha), so the same helper reads SpellForce 2's `<stem>_n.dds` (x alpha, y green —
    /// `packed_normal_map(name, image, 3, 1)`) and a conventional `+X +Y +Z` RGB map (x red, y
    /// green — `(0, 1)`) without a second rule. Alpha is not carried (a vector map has none) and
    /// the blocks are marked fully opaque, so the texture is not a cut-out: the renderer's cut-out
    /// colour bleed and mip rules leave a vector map's texels alone. BC5 has no sRGB form, so the
    /// renderer binds its one view (a vector, not a colour).
    ///
    /// # Errors
    ///
    /// A picture whose texels do not fill its size.
    pub fn packed_normal_map(
        name: impl Into<String>,
        image: &DecodedImage,
        x_channel: usize,
        y_channel: usize,
    ) -> R<TextureData> {
        let want = (image.width as usize)
            .saturating_mul(image.height as usize)
            .saturating_mul(4);
        if image.pixels.len() != want {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "{}: {} bytes for a {want}-byte normal map",
                    image.width,
                    image.pixels.len()
                ),
            ));
        }
        let name = name.into();
        // The two axes in the renderer's layout, the channel swap applied once: R = x, G = y,
        // B and A unused. Every BC5 block below is read from this buffer.
        let mut layout = Vec::with_capacity(want);
        for texel in image.pixels.as_chunks::<4>().0 {
            let px = |c: usize| texel.get(c).copied().unwrap_or(128);
            layout.extend_from_slice(&[px(x_channel), px(y_channel), 0, 255]);
        }
        if image.width.is_multiple_of(4) && image.height.is_multiple_of(4) {
            return Ok(TextureData::normal_map_blocks(
                name,
                image.width,
                image.height,
                &layout,
            ));
        }
        Ok(TextureData {
            name,
            width: image.width,
            height: image.height,
            pixels: TexturePixels::rgba(layout),
            verdicts: None,
        })
    }

    /// The BC5 form of a packed normal map in the renderer's layout (x in red, y in green): the
    /// curated two-channel encoder over mip 0 and each halving level (`sf_assets::bc_encode`),
    /// cut at the last level with a whole 4×4 block, exactly as the generated `<stem>_n.ktx2`
    /// maps (`sf_convert::normal`) and the ground's neutral slices are built. The alpha class is
    /// opaque, so the texture reads as fully opaque (not a cut-out) without a decode.
    fn normal_map_blocks(name: String, width: u32, height: u32, layout: &[u8]) -> TextureData {
        let mut levels = vec![BlockSurface {
            width,
            height,
            data: sf_assets::bc_encode::encode_bc5(layout, width, height),
        }];
        for (w, h, px) in crate::texprep::mip_chain_plain(layout, width, height) {
            if w < 4 || h < 4 {
                break;
            }
            levels.push(BlockSurface {
                width: w,
                height: h,
                data: sf_assets::bc_encode::encode_bc5(&px, w, h),
            });
        }
        TextureData {
            name,
            width,
            height,
            pixels: TexturePixels::blocks(BlockImage {
                format: PixelFormat::Bc5,
                width,
                height,
                levels,
                alpha: sf_image::AlphaCoverage {
                    holes: false,
                    opaque: true,
                    partial: false,
                },
            }),
            verdicts: None,
        }
    }

    pub fn from_decoded(name: impl Into<String>, image: &DecodedImage) -> R<TextureData> {
        let want = (image.width as usize)
            .saturating_mul(image.height as usize)
            .saturating_mul(4);
        if image.pixels.len() != want {
            return Err(err(
                ErrorKind::Schema,
                format!(
                    "decoded image {}x{} has {} bytes, expected {want}",
                    image.width,
                    image.height,
                    image.pixels.len()
                ),
            ));
        }
        Ok(TextureData {
            name: name.into(),
            width: image.width,
            height: image.height,
            pixels: TexturePixels::rgba(image.pixels.clone()),
            verdicts: None,
        })
    }

    /// The shipped block form: the file's own surfaces, mip 0 first.
    pub fn from_blocks(name: impl Into<String>, blocks: BlockImage) -> R<TextureData> {
        let Some(first) = blocks.levels.first() else {
            return Err(err(ErrorKind::Schema, "the block image has no mip level"));
        };
        Ok(TextureData {
            name: name.into(),
            width: first.width,
            height: first.height,
            pixels: TexturePixels::blocks(blocks),
            verdicts: None,
        })
    }

    /// Decode a `.dds` or `.tga` from disk through `sf-image`.
    pub fn load(path: &Path) -> R<TextureData> {
        let bytes = std::fs::read(path).map_err(|e| path_err(ErrorKind::Io, path, e))?;
        let image = sf_image::decode(&bytes).map_err(|e| path_err(ErrorKind::Parse, path, e))?;
        let name = path
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string());
        TextureData::from_decoded(name, &image)
    }
}

/// What a node draws.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NodeKind {
    Terrain,
    Object,
    Figure,
    /// The pieces of a collapsing building (DESTRUCT-01, ours): drawn like an object, but a
    /// moving shadow caster (its pose changes every frame), and no walking surface, rain
    /// shelter or camera obstacle.
    Debris,
}

impl NodeKind {
    pub fn label(self) -> &'static str {
        match self {
            NodeKind::Terrain => "terrain",
            NodeKind::Object => "object",
            NodeKind::Figure => "figure",
            NodeKind::Debris => "debris",
        }
    }
}

/// The bands a body's silhouette is measured in, from its feet to its top ([`Solid::profile`]).
///
/// The band edges are squared ([`band_fraction`]), so most bands sit near the ground: that is
/// where a selection ring around the body crosses the body's screen picture, and a wide band
/// there (a skirt, a low branch, a plinth) would wipe the back of the ring out.
pub const BODY_BANDS: usize = 12;

/// The top of band `index` above the body's base, as a fraction of its height. `index` may be
/// `BODY_BANDS` (the top of the body).
pub fn band_fraction(index: usize) -> f32 {
    let n = BODY_BANDS as f32;
    let i = (index.min(BODY_BANDS) as f32) / n;
    i * i
}

/// The band a point at `height` above the base falls in.
fn band_of(height: f32, base: f32, span: f32) -> usize {
    let t = ((height - base) / span).clamp(0.0, 1.0);
    ((t.sqrt() * BODY_BANDS as f32) as usize).min(BODY_BANDS - 1)
}

/// The solid body of a scene node, as the marks' occluder needs it: the body's own silhouette
/// measured in [`BODY_BANDS`] bands from the feet up, so the ring is dropped only where the body
/// actually covers it (UI-01-55, RENDER-01). The bands are narrow near the ground and wide at
/// the top: a canopy or crown cannot wipe the whole ring out.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Solid {
    /// Game-space centre x of the body's base (the lowest measured band).
    pub cx: f32,
    /// Game-space centre y of the body's base.
    pub cy: f32,
    /// Render-space height of the mesh's lowest point (a world height for
    /// [`solid_of_node`], the mesh's own base for [`solid_of_mesh`]).
    pub base: f32,
    /// Height from the mesh's lowest point to its highest, world units.
    pub height: f32,
    /// Half the width of the body's silhouette at each band, feet first, world units.
    pub profile: [f32; BODY_BANDS],
}

/// The solid body of a mesh in its own space: the base band's centre is the offset of the
/// body's feet from the mesh origin (`cx`, `cy` in game x/y), and the profile is measured from
/// its lowest point. A figure is drawn at a smooth position that differs from its placed node,
/// so its occluder is built from this and placed at the drawn point.
pub fn solid_of_mesh(mesh: &Mesh) -> Option<Solid> {
    let points: Vec<Vec3> = mesh
        .vertices
        .iter()
        .map(|v| Vec3::from_array(v.position))
        .collect();
    solid_of_points(&points)
}

/// The solid body of a scene node, in world space, or `None` when the mesh is empty or flat.
pub fn solid_of_node(scene: &Scene, node: &Node) -> Option<Solid> {
    let mesh = scene.meshes.get(node.mesh)?;
    let points: Vec<Vec3> = mesh
        .vertices
        .iter()
        .map(|v| node.transform.transform_point(Vec3::from_array(v.position)))
        .collect();
    solid_of_points(&points)
}

/// The silhouette bands of a body given its vertices (render space, y up).
fn solid_of_points(points: &[Vec3]) -> Option<Solid> {
    let mut lo = f32::INFINITY;
    let mut hi = f32::NEG_INFINITY;
    for p in points {
        lo = lo.min(p.y);
        hi = hi.max(p.y);
    }
    let height = hi - lo;
    if !height.is_finite() || height < 0.1 {
        return None;
    }
    // The base: the lowest few percent of the body, which is the part that stands on the
    // ground (the feet, the trunk, the plinth). Its AABB centre is the vertical axis every
    // band's half-width is measured from. An empty slice widens until it finds vertices.
    let mut axis = None;
    for share in [0.05f32, 0.1, 0.25, 1.0] {
        let mut min_x = f32::INFINITY;
        let mut max_x = f32::NEG_INFINITY;
        let mut min_z = f32::INFINITY;
        let mut max_z = f32::NEG_INFINITY;
        let top = lo + height * share;
        for p in points {
            if p.y > top {
                continue;
            }
            min_x = min_x.min(p.x);
            max_x = max_x.max(p.x);
            min_z = min_z.min(p.z);
            max_z = max_z.max(p.z);
        }
        if min_x.is_finite() {
            axis = Some(((min_x + max_x) * 0.5, (min_z + max_z) * 0.5));
            break;
        }
    }
    let (cx, cy) = axis?;
    // Each band's half-width: the farthest vertex in that band from the axis. `band_of` always
    // returns an index below `BODY_BANDS`; the lookup keeps the write in range regardless.
    let mut profile = [0.0f32; BODY_BANDS];
    let mut seen = [false; BODY_BANDS];
    for p in points {
        let band = band_of(p.y, lo, height);
        let d = (p.x - cx).hypot(p.z - cy);
        let Some((width, hit)) = profile.get_mut(band).zip(seen.get_mut(band)) else {
            continue;
        };
        *hit = true;
        if d > *width {
            *width = d;
        }
    }
    // A band with no vertices carries the nearest measured width, so the body never has a gap
    // in its silhouette. Below the first measured band the body is as wide as its base.
    let first = seen.iter().position(|s| *s).unwrap_or(0);
    let mut width = profile.get(first).copied().unwrap_or(0.02);
    for (band, slot) in profile.iter_mut().enumerate() {
        if band < first {
            *slot = width;
        } else if seen.get(band).copied().unwrap_or(false) {
            width = *slot;
        } else {
            *slot = width;
        }
    }
    for band in &mut profile {
        *band = band.max(0.02);
    }
    Some(Solid {
        cx,
        cy,
        base: lo,
        height,
        profile,
    })
}

/// One instance: a mesh, where it sits, and what it is.
#[derive(Clone, Debug, PartialEq)]
pub struct Node {
    /// Index into [`Scene::meshes`].
    pub mesh: usize,
    pub transform: Mat4,
    pub kind: NodeKind,
    pub label: String,
    /// Whether the figure's mesh was deformed by its pose (figures only).
    pub skinned: bool,
}

/// A named mesh source: a path plus an optional texture.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MeshSource {
    pub path: PathBuf,
    pub texture: Option<PathBuf>,
}

impl MeshSource {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self {
            path: path.into(),
            texture: None,
        }
    }

    pub fn with_texture(mut self, texture: impl Into<PathBuf>) -> Self {
        self.texture = Some(texture.into());
        self
    }
}

/// A figure's asset set: its skinned mesh and the animation family that drives it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FigureAssets {
    pub mesh: PathBuf,
    pub skin: Option<PathBuf>,
    pub skeleton: Option<PathBuf>,
    pub animation: Option<PathBuf>,
    pub texture: Option<PathBuf>,
}

impl FigureAssets {
    pub fn new(mesh: impl Into<PathBuf>) -> Self {
        Self {
            mesh: mesh.into(),
            skin: None,
            skeleton: None,
            animation: None,
            texture: None,
        }
    }
}

/// What to draw: which mesh for objects and figures, and where textures are found.
#[derive(Clone, Debug, Default)]
pub struct SceneContent {
    pub object: Option<MeshSource>,
    pub figure: Option<FigureAssets>,
    pub terrain_texture: Option<PathBuf>,
    /// Where a `.msh` material's `Bitmap` stem is resolved (a bounded, read-only search).
    pub texture_root: Option<PathBuf>,
}

/// How to build the scene.
#[derive(Clone, Debug)]
pub struct SceneBuildOptions {
    pub terrain_scale: TerrainScale,
    pub content: SceneContent,
    /// The tick the figures animate at (the scene's own clock; the sim is not stepped).
    pub tick: u64,
    pub ticks_per_second: u32,
    /// Draw a placeholder cube for entities with no named mesh. Off by default: an entity with
    /// no mesh contributes no geometry, so a scene never invents geometry.
    pub placeholder_objects: bool,
    /// A named camera; when absent the scene frames its own bounds.
    pub camera: Option<CameraSpec>,
}

impl Default for SceneBuildOptions {
    fn default() -> Self {
        Self {
            terrain_scale: TerrainScale::default(),
            content: SceneContent::default(),
            tick: 0,
            ticks_per_second: crate::anim::DEFAULT_TICKS_PER_SECOND,
            placeholder_objects: false,
            camera: None,
        }
    }
}

/// The counts a capture and a test assert on. Every field names what it counts.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct SceneStats {
    /// Entities in the world the scene was built from.
    pub entities: usize,
    /// Nodes (instances) in the scene.
    pub nodes: usize,
    pub terrain_nodes: usize,
    pub object_nodes: usize,
    pub figure_nodes: usize,
    /// Entities with no object mesh named (they contribute no geometry).
    pub entities_without_mesh: usize,
    /// Attached figures with no figure assets named.
    pub figures_without_mesh: usize,
    /// Unique meshes in the scene.
    pub meshes: usize,
    /// Unique submesh ranges across the unique meshes.
    pub submeshes: usize,
    /// Unique materials.
    pub materials: usize,
    /// Materials that resolved to a texture (a subset of [`SceneStats::materials`]).
    #[serde(default)]
    pub materials_textured: usize,
    /// Materials whose UV tiling factor is applied (a `uv_scale` other than `[1.0, 1.0]`).
    #[serde(default)]
    pub materials_tiled: usize,
    /// Materials that carry a **second texture stage** (the block's name buffer at `0x62`).
    #[serde(default)]
    pub materials_second_textured: usize,
    /// Materials that carry a specular term ([`Material::specular`], RENDER-01-R28-matlook-1).
    /// SF1's own scenes keep this at 0.
    #[serde(default)]
    pub materials_specular: usize,
    /// Materials that carry a normal map ([`Material::normal_map`], RENDER-01-R28-matlook-2).
    /// SF1's own scenes keep this at 0.
    #[serde(default)]
    pub materials_normal_mapped: usize,
    /// Unique textures.
    pub textures: usize,
    /// Unique vertices across the unique meshes.
    pub unique_vertices: u64,
    /// Vertices drawn, counting each node's mesh once.
    pub drawn_vertices: u64,
    /// Triangles drawn, counting each node's mesh once.
    pub drawn_triangles: u64,
    /// Figures whose mesh was deformed by a pose.
    pub skinned_figures: usize,
    /// Vertices of skinned figure meshes that carry a non-zero skin weight (summed over figure
    /// nodes, like [`SceneStats::drawn_vertices`]).
    #[serde(default)]
    pub skinned_vertices: u64,
    /// Figures drawn without skinning.
    pub unskinned_figures: usize,
    /// Why each unskinned figure was drawn unskinned (deduplicated).
    pub unskinned_reasons: Vec<String>,
    /// Terrain cells the heightmap carried.
    pub terrain_cells: u64,
}

impl SceneStats {
    /// Whether the scene has any geometry at all. A capture refuses to claim geometry when this
    /// is false.
    pub fn has_geometry(&self) -> bool {
        self.drawn_triangles > 0 || self.drawn_vertices > 0
    }
}

/// One mesh's decal triangles laid on the ground: its vertices from `first_vertex` on are
/// the draped ones (the body's own come before them), local to `transform`.
#[derive(Clone, Copy, Debug)]
pub struct DrapedDecal {
    pub first_vertex: usize,
    pub transform: crate::math::Mat4,
}

/// The whole renderer input.
#[derive(Clone, Debug)]
pub struct Scene {
    /// Shared with the renderer's copy of the scene (PERF-01-95): a hand-over copies no
    /// vertex, and a change goes through [Arc::make_mut].
    pub meshes: Vec<Arc<Mesh>>,
    pub materials: Vec<Material>,
    pub textures: Vec<TextureData>,
    pub nodes: Vec<Node>,
    pub camera: CameraSpec,
    pub stats: SceneStats,
    /// Facts a reviewer must read: what was applied and what was not.
    pub notes: Vec<String>,
    /// The light the scene is drawn with ([`crate::lighting`]); `None` draws with
    /// [`SceneLight::neutral`].
    pub light: Option<SceneLight>,
    /// The terrain's per-cell ground mix and light map; when present, terrain nodes are drawn by
    /// the terrain pipeline from it rather than from their materials.
    pub terrain_surface: Option<TerrainSurface>,
    /// The water normal maps and the cloud layer ([`Environment`]); `None` draws flat water and
    /// no clouds.
    pub environment: Option<Environment>,
    /// The map's own climate (RENDER-03-09, ours): what the ground palette allows and how much
    /// snow the map's own grounds carry. The default (a scene without terrain) is temperate
    /// without snow grounds.
    pub climate: crate::weather::Climate,
    /// The map's climate read from its **tile data** (RENDER-09-06, ours): the share of the
    /// cells whose ground is lava or snow, and the regions they sit in. The default is a
    /// temperate map without lava or snow grounds.
    pub tile_climate: crate::tile_climate::TileClimate,
    /// The map's seed for the weather machine (RENDER-03-10, ours): a small hash of the map's
    /// id, so every map's walk is its own and a replay replays it.
    pub map_seed: u32,
    /// The map's own weather roulette (RENDER-03-14, the shipped `0x2C` byte list's weights;
    /// empty when the map carries none). The machine rolls it for its picks.
    pub weather_slots: Vec<u8>,
    /// Which nodes are scattered ground foliage (RENDER-05-B3), by node index, with the renderer-
    /// space (x, z) of the centre of the 8x8 block that grew it (a node past the end is not): the
    /// engine draws a block only within its adorn distance of the camera and fades it out over the
    /// last stretch (`objects::adorn_distances`, RENDER-05-I6).
    pub adorn: Vec<Option<[f32; 2]>>,
    /// Refined (HD) object meshes and their shipped twins: a node whose mesh is a key is drawn
    /// with the value beyond the HD radius (`hd_models::lod_radius`, ASSETS-03-11; unbounded by
    /// default, ASSETS-03-12). Both meshes
    /// are uploaded; the twin costs the shipped mesh's memory.
    pub far_meshes: std::collections::BTreeMap<usize, usize>,
    /// The meshes that hold decal triangles laid on the ground (`RENDER-01-02`), by mesh index:
    /// when the ground moves under them (a building flattens its footprint) they are laid again
    /// ([`crate::live::LiveScene::patch_terrain`]).
    pub draped: std::collections::BTreeMap<usize, DrapedDecal>,
    /// A scene hand-over that carries only what the renderer's own copy lacks
    /// ([`Scene::growth_since`], PERF-01-SCENE-61): `meshes` and `textures` hold only the items
    /// past these two counts (the meshes and the textures the receiver already has), everything
    /// else is whole. `None`: a whole scene.
    pub delta_base: Option<(usize, usize)>,
    /// The reset of a warm process (`docs/TESTING.md`, "Warm runner"): the window builds its
    /// renderer afresh for this scene instead of growing the running one, so the game a warm
    /// reset built draws its first frame from the state a fresh process' first frame has.
    pub cold_reset: bool,
    /// A Texture quality switch in play (texswap36): the textures of this scene are the old
    /// scene's at another size, so the renderer shares few or none of them. The old renderer
    /// still draws through the rebuild (the world never shows a missing texture), at the price of
    /// both tiers' textures resident until the swap.
    pub tier_switch: bool,
    /// The nodes [`Scene::set_visible`] hid, by index (`true` = hidden). A node past the end - or
    /// one a caller pushed straight onto [`Scene::nodes`] - is visible, so a grown scene needs no
    /// second list kept in step with the first. The renderer skips a hidden node in every pass
    /// (`RENDER-01-R28-nodevis-1`); a hidden node that would cast into the kept shadow map redraws
    /// it, a hidden mover does not.
    pub hidden: Vec<bool>,
}

impl Scene {
    /// This scene as a hand-over of its growth past the first `base_meshes` meshes and
    /// `base_textures` textures: the lists of the two big things start there, the rest is a copy.
    /// The receiver joins it onto the scene it was handed before; the clone of a whole map's
    /// meshes (2.4 M vertices) was 45 ms of the window thread per new figure.
    pub fn growth_since(&self, base_meshes: usize, base_textures: usize) -> Scene {
        Scene {
            meshes: self.meshes.get(base_meshes..).unwrap_or_default().to_vec(),
            materials: self.materials.clone(),
            textures: self
                .textures
                .get(base_textures..)
                .unwrap_or_default()
                .to_vec(),
            nodes: self.nodes.clone(),
            camera: self.camera.clone(),
            stats: self.stats.clone(),
            notes: self.notes.clone(),
            light: self.light,
            terrain_surface: self.terrain_surface.clone(),
            environment: self.environment.clone(),
            climate: self.climate,
            tile_climate: self.tile_climate,
            map_seed: self.map_seed,
            weather_slots: self.weather_slots.clone(),
            adorn: self.adorn.clone(),
            far_meshes: self.far_meshes.clone(),
            draped: self.draped.clone(),
            delta_base: Some((base_meshes, base_textures)),
            cold_reset: false,
            tier_switch: false,
            hidden: self.hidden.clone(),
        }
    }

    /// Join a [`Scene::growth_since`] hand-over onto `self`, the scene the receiver was handed
    /// before: the receiver's meshes and textures stay where they are and the growth's are
    /// appended; every other field is the growth's. `false` (and `self` untouched) when `self`
    /// is not the scene the growth was made against.
    pub fn join_growth(&mut self, mut growth: Scene) -> bool {
        let Some((meshes, textures)) = growth.delta_base else {
            return false;
        };
        if self.meshes.len() != meshes || self.textures.len() != textures {
            return false;
        }
        let mut all_meshes = std::mem::take(&mut self.meshes);
        all_meshes.append(&mut growth.meshes);
        let mut all_textures = std::mem::take(&mut self.textures);
        all_textures.append(&mut growth.textures);
        growth.meshes = all_meshes;
        growth.textures = all_textures;
        growth.delta_base = None;
        *self = growth;
        true
    }

    /// Mark a node as scattered ground foliage.
    pub(crate) fn mark_adorn(&mut self, node: usize, block_centre: [f32; 2]) {
        if self.adorn.len() <= node {
            self.adorn.resize(node + 1, None);
        }
        if let Some(slot) = self.adorn.get_mut(node) {
            *slot = Some(block_centre);
        }
    }

    /// The block centre of a scattered ground-foliage node, `None` for any other node.
    pub fn adorn_block(&self, node: usize) -> Option<[f32; 2]> {
        self.adorn.get(node).copied().flatten()
    }

    /// Drop the CPU pixels of every texture: they are on the GPU now. The identities (name and
    /// size) stay, so a later [`crate::gpu::GpuRenderer::extend`] still recognises them and only
    /// uploads the textures added after this call. Returns the bytes freed.
    pub fn release_texture_pixels(&mut self) -> usize {
        self.release_texture_pixels_upto(usize::MAX)
    }

    /// [`Scene::release_texture_pixels`] for the first `uploaded` textures only: the ones a
    /// renderer took. A texture appended to the live scene after that upload still holds its
    /// pixels, so the next [`crate::gpu::GpuRenderer::extend`] or rebuild can upload it.
    pub fn release_texture_pixels_upto(&mut self, uploaded: usize) -> usize {
        let mut freed: usize = 0;
        for texture in self.textures.iter_mut().take(uploaded) {
            freed = freed.saturating_add(texture.release_pixels());
        }
        freed
    }

    /// The CPU texture bytes this scene holds: what the map's textures cost in RAM before the
    /// upload (PERF-01-RAM).
    pub fn texture_bytes(&self) -> usize {
        self.textures.iter().map(|t| t.bytes()).sum()
    }

    /// Drop the CPU pixels of every texture while the bytes held pass `budget`, oldest first,
    /// and say how many textures now hold none: the scene build's own bound on its texture
    /// bytes (PERF-01-RAM). A texture keeps its name and size, so the renderer still uploads it
    /// from the file ([`crate::gpu::GpuRenderer::upload_released`]).
    pub fn release_texture_pixels_over(&mut self, budget: usize) -> usize {
        let mut held = self.texture_bytes();
        let mut released = 0;
        for texture in &mut self.textures {
            if held <= budget {
                break;
            }
            held = held.saturating_sub(texture.release_pixels());
            released += 1;
        }
        released
    }

    /// A one-model scene for a preview (the editor's unit thumbnails and Data preview,
    /// GAME-WINDOW): the posed `mesh` with `model`'s materials and textures as the scene's
    /// only figure node at the origin, framed by `camera`. The materials' translucent sheets
    /// promote here, as a scene build does.
    pub fn of_model(model: &crate::figure_model::FigureModel, mesh: Mesh, camera: Camera) -> Scene {
        let mut materials = model.materials.clone();
        for material in &mut materials {
            material
                .promote_translucent_sheet(material.texture.and_then(|t| model.textures.get(t)));
        }
        let mut scene = Scene::empty();
        scene.materials = materials;
        scene.textures = model.textures.clone();
        scene.meshes.push(mesh.into());
        scene.nodes.push(Node {
            mesh: 0,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Figure,
            label: "unit preview".to_string(),
            skinned: true,
        });
        scene.camera = CameraSpec::named("unit preview", camera);
        scene
    }

    /// A scene with nothing in it (a window that starts on a menu).
    pub fn empty() -> Scene {
        Scene {
            meshes: Vec::new(),
            materials: Vec::new(),
            textures: Vec::new(),
            nodes: Vec::new(),
            camera: CameraSpec::named(
                "auto",
                Camera::look_at(Vec3::new(0.0, 0.0, -1.0), Vec3::ZERO, Vec3::Y),
            ),
            stats: SceneStats::default(),
            notes: Vec::new(),
            light: None,
            terrain_surface: None,
            environment: None,
            climate: crate::weather::Climate::default(),
            tile_climate: crate::tile_climate::TileClimate {
                lava: 0.0,
                snow: 0.0,
                ground: 1.0,
            },
            map_seed: 0,
            weather_slots: Vec::new(),
            adorn: Vec::new(),
            far_meshes: std::collections::BTreeMap::new(),
            draped: std::collections::BTreeMap::new(),
            delta_base: None,
            cold_reset: false,
            tier_switch: false,
            hidden: Vec::new(),
        }
    }

    /// Add a model (mesh + materials + textures) and return the mesh index. Submesh material
    /// indices and material texture indices are rebased onto the scene's lists.
    pub fn add_model(
        &mut self,
        mut mesh: Mesh,
        materials: Vec<Material>,
        textures: Vec<TextureData>,
    ) -> usize {
        let texture_base = self.textures.len();
        let material_base = self.materials.len();
        for mut material in materials {
            material.promote_translucent_sheet(material.texture.and_then(|t| textures.get(t)));
            material.texture = material.texture.map(|t| t + texture_base);
            // A generated normal map is a scene texture of its own (RENDER-01-90).
            material.normal_map = material.normal_map.map(|t| t + texture_base);
            if let Shading::Refractive(r) = &mut material.shading {
                r.tint_blur = r.tint_blur.map(|t| t + texture_base);
            }
            self.materials.push(material);
        }
        for sm in &mut mesh.submeshes {
            sm.material = sm.material.saturating_add(material_base);
        }
        self.textures.extend(textures);
        self.meshes.push(mesh.into());
        self.meshes.len() - 1
    }

    pub fn push_node(&mut self, node: Node) {
        self.nodes.push(node);
    }

    /// Show or hide one node (`RENDER-01-R28-nodevis-1`). A visible node draws as it always did; a
    /// hidden one is skipped by **every** pass, so hiding it costs no draw at all. Hiding (or
    /// showing) a node that casts into the kept map of the still casters redraws that map, because
    /// the shadow it lays on the ground changed; hiding a mover (a figure, a stage piece - or,
    /// under the level that keeps crowns in the kept map, a swaying tree) or a node that casts
    /// nothing costs no redraw. This is the switch SF2's tree LOD uses instead of moving a node
    /// onto the scale-zero [`crate::live::hidden_transform`].
    pub fn set_visible(&mut self, node: usize, visible: bool) {
        if self.hidden.len() <= node {
            self.hidden.resize(node + 1, false);
        }
        if let Some(slot) = self.hidden.get_mut(node) {
            *slot = !visible;
        }
    }

    /// Whether [`Scene::is_visible`]'s node draws: `true` for a node never hidden and for an index
    /// past the list.
    #[must_use]
    pub fn is_visible(&self, node: usize) -> bool {
        !self.hidden.get(node).copied().unwrap_or(false)
    }

    pub fn mesh(&self, index: usize) -> Option<&Mesh> {
        self.meshes.get(index).map(Arc::as_ref)
    }

    pub fn bounds(&self) -> Option<(Vec3, Vec3)> {
        let mut min = Vec3::new(f32::INFINITY, f32::INFINITY, f32::INFINITY);
        let mut max = Vec3::new(f32::NEG_INFINITY, f32::NEG_INFINITY, f32::NEG_INFINITY);
        for node in &self.nodes {
            let Some(mesh) = self.meshes.get(node.mesh) else {
                continue;
            };
            let Some((lo, hi)) = mesh.bounds() else {
                continue;
            };
            for corner in cube_corners(lo, hi) {
                let p = node.transform.transform_point(corner);
                min = min.min(p);
                max = max.max(p);
            }
        }
        if min.x.is_finite() && max.x.is_finite() {
            Some((min, max))
        } else {
            None
        }
    }

    pub fn mesh_count(&self) -> usize {
        self.meshes.len()
    }

    pub fn material_count(&self) -> usize {
        self.materials.len()
    }

    pub fn texture_count(&self) -> usize {
        self.textures.len()
    }

    pub fn node_count(&self) -> usize {
        self.nodes.len()
    }
}

fn cube_corners(lo: Vec3, hi: Vec3) -> [Vec3; 8] {
    [
        Vec3::new(lo.x, lo.y, lo.z),
        Vec3::new(hi.x, lo.y, lo.z),
        Vec3::new(lo.x, hi.y, lo.z),
        Vec3::new(hi.x, hi.y, lo.z),
        Vec3::new(lo.x, lo.y, hi.z),
        Vec3::new(hi.x, lo.y, hi.z),
        Vec3::new(lo.x, hi.y, hi.z),
        Vec3::new(hi.x, hi.y, hi.z),
    ]
}

/// A loaded model: geometry, its materials and its textures.
struct LoadedModel {
    mesh: Mesh,
    materials: Vec<Material>,
    textures: Vec<TextureData>,
    /// A reason the model could not be skinned, when one was asked for.
    skin_gap: Option<String>,
    /// Whether the model was skinned.
    skinned: bool,
    /// Vertices of the mesh that carry a non-zero skin weight, before deformation.
    skinned_vertices: usize,
}

/// Build the scene from a world.
pub fn build_scene(world: &World, options: &SceneBuildOptions) -> R<Scene> {
    if !options.terrain_scale.is_finite() {
        return Err(err(
            ErrorKind::Schema,
            "terrain scale has a non-finite field",
        ));
    }
    if options.ticks_per_second == 0 {
        return Err(err(
            ErrorKind::Schema,
            "ticks_per_second must be at least 1",
        ));
    }
    let mut scene = Scene::empty();
    let mut stats = SceneStats::default();
    let mut reasons: BTreeSet<String> = BTreeSet::new();
    // The live figures, in the order the tick pass visits them.
    let live: Vec<(u16, Cell)> = world
        .figures()
        .filter(|(_, figure)| !figure.is_free())
        .map(|(index, figure)| (index, figure.cell))
        .collect();
    stats.entities = live.len();

    // Terrain: the map's real height field at the engine's scale.
    let side = TerrainView::size(world);
    if side > 0 {
        let heights = height_field(world);
        let mesh = terrain_mesh_from_height_field(side, &heights, options.terrain_scale)?;
        stats.terrain_cells = heights.len() as u64;
        let mut textures = Vec::new();
        let mut texture_index = None;
        if let Some(path) = &options.content.terrain_texture {
            let texture = TextureData::load(path)?;
            texture_index = Some(0);
            textures.push(texture);
        }
        let material = Material {
            name: Some("terrain".to_string()),
            base_color: [0.45, 0.52, 0.36, 1.0],
            texture: texture_index,
            uv_scale: [1.0, 1.0],
            second_texture: None,
            second_uv_scale: [1.0, 1.0],
            blend: Blend::Opaque,
            depth_write: true,
            cull_back: false,
            depth_test: true,
            address: TextureAddress::Wrap,
            shading: Shading::Standard,
            sway: 0.0,
            swing: SwingKind::None,
            self_illum: [0.0; 3],
            emission: [0.0; 3],
            unlit: false,
            coverage_sheet: false,
            casts_with_mesh: false,
            lake_anim: [0.0; 2],
            water_level: None,
            specular: None,
            normal_map: None,
            normal_strength: 1.0,
            figure_fx: crate::figure_fx::FigureFx::None,
        };
        let mesh_index = scene.add_model(mesh, vec![material], textures);
        scene.push_node(Node {
            mesh: mesh_index,
            transform: Mat4::IDENTITY,
            kind: NodeKind::Terrain,
            label: "terrain".to_string(),
            skinned: false,
        });
        stats.terrain_nodes = 1;
    }

    // Objects: one node per materialised entity, at its exact cell.
    let object_model = match &options.content.object {
        Some(source) => Some(load_mesh_source(source, options)?),
        None if options.placeholder_objects => Some(placeholder_model()),
        None => None,
    };
    if let Some(model) = object_model {
        let mesh_index = scene.add_model(model.mesh, model.materials, model.textures);
        for (index, cell) in &live {
            scene.push_node(Node {
                mesh: mesh_index,
                transform: cell_transform(world, *cell, options.terrain_scale),
                kind: NodeKind::Object,
                label: format!("object {index}"),
                skinned: false,
            });
            stats.object_nodes += 1;
        }
    } else {
        stats.entities_without_mesh = live.len();
    }

    // Figures: the world's live figures, skinned where the binding holds.
    let mut figure_cache: Vec<(PathBuf, usize, bool, Option<String>, usize)> = Vec::new();
    for (index, cell) in &live {
        let Some(assets) = &options.content.figure else {
            stats.figures_without_mesh += 1;
            continue;
        };
        let cached = figure_cache
            .iter()
            .find(|(path, _, _, _, _)| path == &assets.mesh);
        let (mesh_index, skinned, gap, skinned_vertices) = match cached {
            Some((_, index, skinned, gap, skinned_vertices)) => {
                (*index, *skinned, gap.clone(), *skinned_vertices)
            }
            None => {
                let model = load_figure(assets, options)?;
                let gap = model.skin_gap.clone();
                let skinned = model.skinned;
                let skinned_vertices = model.skinned_vertices;
                let index = scene.add_model(model.mesh, model.materials, model.textures);
                figure_cache.push((
                    assets.mesh.clone(),
                    index,
                    skinned,
                    gap.clone(),
                    skinned_vertices,
                ));
                (index, skinned, gap, skinned_vertices)
            }
        };
        let transform = cell_transform(world, *cell, options.terrain_scale);
        scene.push_node(Node {
            mesh: mesh_index,
            transform,
            kind: NodeKind::Figure,
            label: format!("figure {index}"),
            skinned,
        });
        stats.figure_nodes += 1;
        stats.skinned_vertices = stats
            .skinned_vertices
            .saturating_add(skinned_vertices as u64);
        if skinned {
            stats.skinned_figures += 1;
        } else {
            stats.unskinned_figures += 1;
            reasons.insert(gap.unwrap_or_else(|| {
                "no .bob/.bor/.bsi asset set was named for this figure".to_string()
            }));
        }
    }

    // Totals over the unique meshes and the drawn instances.
    stats.nodes = scene.nodes.len();
    stats.meshes = scene.meshes.len();
    stats.submeshes = scene.meshes.iter().map(|m| m.submesh_count()).sum();
    stats.materials = scene.materials.len();
    stats.materials_textured = scene
        .materials
        .iter()
        .filter(|m| m.texture.is_some())
        .count();
    stats.materials_tiled = scene
        .materials
        .iter()
        .filter(|m| m.uv_scale != [1.0, 1.0])
        .count();
    stats.materials_second_textured = scene
        .materials
        .iter()
        .filter(|m| m.second_texture.is_some())
        .count();
    stats.materials_specular = scene
        .materials
        .iter()
        .filter(|m| m.specular.is_some_and(|s| s.draws()))
        .count();
    stats.materials_normal_mapped = scene
        .materials
        .iter()
        .filter(|m| m.normal_map.is_some() && m.normal_strength > 0.0)
        .count();
    stats.textures = scene.textures.len();
    stats.unique_vertices = scene.meshes.iter().map(|m| m.vertex_count() as u64).sum();
    for node in &scene.nodes {
        if let Some(mesh) = scene.meshes.get(node.mesh) {
            stats.drawn_vertices = stats
                .drawn_vertices
                .saturating_add(mesh.vertex_count() as u64);
            stats.drawn_triangles = stats
                .drawn_triangles
                .saturating_add(mesh.triangle_count() as u64);
        }
    }
    stats.unskinned_reasons = reasons.into_iter().collect();

    // Camera: the caller's, or one that frames the scene.
    let camera = match &options.camera {
        Some(spec) => {
            spec.to_camera().validate()?;
            spec.clone()
        }
        None => {
            let (min, max) = scene
                .bounds()
                .unwrap_or((Vec3::new(-1.0, -1.0, -1.0), Vec3::new(1.0, 1.0, 1.0)));
            CameraSpec::named("auto", Camera::frame_bounds(min, max))
        }
    };

    scene.camera = camera;
    scene.stats = stats;
    scene.notes.push(
        "object placement is exact by construction from the map cell; the cell and height scale \
         are ours (no cell-world scale is established, docs/PARITY.md §3)"
            .to_string(),
    );
    scene.notes.push(
        "no map placement word is an established mesh or figure id, so the drawn mesh is named \
         by the caller"
            .to_string(),
    );
    scene.notes.push(
        "the .bor bone hierarchy (F) is established as a parent index and applied: a skinned \
         figure is deformed by its bones' world poses composed down that tree \
         (evidence/wave-n-11-textures-skinning.md)"
            .to_string(),
    );
    scene.notes.push(
        "a material block's texture stem is resolved by the engine's own order: the plain \
         <stem>.dds/.tga first, then the highest shipped <stem>_l<level> mip level (a level is \
         a resolution, 2^level pixels square), as Eng_Render_LightmapTga @ 0x5D4D80 does \
         (evidence/wave-p-11-texture-pages.md)"
            .to_string(),
    );
    scene.notes.push(
        "a material block's UV tiling factor (TilingU at +0x0E) is applied as uv * tiling on both \
         the .msb and the .msh route (the .msh's own TilingU record is the same field); a zero \
         tiling (the UI and font materials) is left unscaled because its meaning is not \
         established (evidence/wave-p-11-texture-pages.md, evidence/wave-u-11-msh.md)"
            .to_string(),
    );
    scene.notes.push(
        "a material block's second texture stage (name at 0x62, tiling at 0x5E; the .msh types \
         the same map [Map_Bump]) is resolved and carried as Material::second_texture; this \
         renderer's single Lambert pass does not shade with it, and effects are free to differ \
         under D19 (evidence/wave-u-11-msh.md)"
            .to_string(),
    );
    Ok(scene)
}

/// A cell and its terrain height as a world transform.
fn cell_transform<T: TerrainView + ?Sized>(world: &T, cell: Cell, scale: TerrainScale) -> Mat4 {
    let x = f32::from(cell.x) * scale.cell_size;
    let z = f32::from(cell.y) * scale.cell_size;
    let height = f32::from(world.height(cell)) * scale.height_scale;
    Mat4::from_translation(Vec3::new(x, height, z))
}

/// A world over a `.map`'s real grid, with no figures and an empty job table. The scene reads only
/// the grid and the figures, so the job table is not needed to draw; a tool that steps the world
/// builds its own with the install's `JobData.des`.
pub fn world_from_map_file(path: &Path) -> R<World> {
    let doc = sf_map::MapDocument::load(path)?;
    let grid = sf_game::MapGrid::from_map(&doc).map_err(|e| path_err(ErrorKind::Parse, path, e))?;
    Ok(World::new(grid, sf_game::JobTable::from_millis(&[])))
}

/// The grid's heights, row-major, one `u16` per cell.
fn height_field<T: TerrainView + ?Sized>(world: &T) -> Vec<u16> {
    let side = world.size();
    let mut heights = Vec::with_capacity(usize::from(side) * usize::from(side));
    for y in 0..side {
        for x in 0..side {
            heights.push(world.height(Cell::new(x, y)));
        }
    }
    heights
}

/// The placeholder cube, for a caller that asks for one.
fn placeholder_model() -> LoadedModel {
    LoadedModel {
        mesh: Mesh::unit_cube("placeholder"),
        materials: vec![Material::flat(
            Some("placeholder".to_string()),
            [0.7, 0.7, 0.7, 1.0],
        )],
        textures: Vec::new(),
        skin_gap: None,
        skinned: false,
        skinned_vertices: 0,
    }
}

/// Load a named mesh source (`.msb` or `.msh`).
fn load_mesh_source(source: &MeshSource, options: &SceneBuildOptions) -> R<LoadedModel> {
    let extension = source
        .path
        .extension()
        .map(|e| e.to_string_lossy().to_ascii_lowercase())
        .unwrap_or_default();
    match extension.as_str() {
        "msb" => load_msb(
            &source.path,
            source.texture.as_deref(),
            options.content.texture_root.as_deref(),
        ),
        "msh" => load_msh(&source.path, options.content.texture_root.as_deref()),
        other => Err(path_err(
            ErrorKind::Unsupported,
            &source.path,
            format!("mesh extension '{other}' is not .msb or .msh"),
        )),
    }
}

/// The textures a mesh's material blocks name, loaded once each and indexed by material.
///
/// A texture is keyed by its resolved path, so two submeshes naming the same texture share one
/// upload. Resolution is a bounded, read-only search ([`find_texture`]); a name that matches no
/// file is `None`, which is a normal outcome (`box.msb`'s `glow` has no texture), not an error.
#[derive(Default)]
struct TextureSet {
    textures: Vec<TextureData>,
    paths: Vec<PathBuf>,
}

impl TextureSet {
    /// Resolve `name` to a texture under `root`, loading it the first time it is seen.
    fn resolve(&mut self, root: &Path, name: &str) -> R<Option<usize>> {
        let Some(path) = find_texture(root, name) else {
            return Ok(None);
        };
        Ok(Some(self.add_file(&path)?))
    }

    /// Load one named texture, reusing the entry when the same file was loaded already.
    fn add_file(&mut self, path: &Path) -> R<usize> {
        if let Some(index) = self.paths.iter().position(|p| p == path) {
            return Ok(index);
        }
        let data = TextureData::load(path)?;
        self.textures.push(data);
        self.paths.push(path.to_path_buf());
        Ok(self.textures.len() - 1)
    }
}

fn load_msb(path: &Path, texture: Option<&Path>, texture_root: Option<&Path>) -> R<LoadedModel> {
    let doc = MsbDocument::load(path).map_err(|e| path_err(ErrorKind::Parse, path, e))?;
    doc.validate()
        .map_err(|errors| path_err(ErrorKind::Schema, path, errors.join("; ")))?;
    let name = file_stem(path);
    let (mesh, skin_gap) = Mesh::from_msb(&doc, name.clone(), None);

    // An explicitly named texture overrides every material's *first* stage; each material still
    // resolves the second stage its own block carries. Otherwise each material resolves the two
    // texture names its own block carries (`SubMesh::material_texture_name` and
    // `material_second_texture_name`).
    let mut set = TextureSet::default();
    let explicit = match texture {
        Some(texture_path) => Some(set.add_file(texture_path)?),
        None => None,
    };
    let mut materials = Vec::with_capacity(doc.submesh_count());
    for sm in &doc.submeshes {
        let texture = match (explicit, sm.material_texture_name(), texture_root) {
            (Some(index), _, _) => Some(index),
            (None, Some(stem), Some(root)) => set.resolve(root, &stem)?,
            _ => None,
        };
        let second_texture = match (sm.material_second_texture_name(), texture_root) {
            (Some(stem), Some(root)) => set.resolve(root, &stem)?,
            _ => None,
        };
        let mut material = Material {
            name: sm.material_name(),
            base_color: [0.8, 0.8, 0.8, 1.0],
            texture,
            uv_scale: Material::uv_scale(sm.material_tiling_u()),
            second_texture,
            second_uv_scale: Material::uv_scale(sm.material_second_tiling()),
            blend: Blend::from_material_block(&sm.material_raw).0,
            depth_write: Blend::block_writes_depth(&sm.material_raw),
            cull_back: Blend::block_culls_back(&sm.material_raw),
            depth_test: Blend::block_depth_test(&sm.material_raw),
            address: TextureAddress::from_block(&sm.material_raw),
            shading: Shading::Standard,
            sway: 0.0,
            swing: SwingKind::None,
            self_illum: [0.0; 3],
            emission: [0.0; 3],
            unlit: false,
            coverage_sheet: false,
            casts_with_mesh: false,
            lake_anim: [0.0; 2],
            water_level: None,
            specular: None,
            normal_map: None,
            normal_strength: 1.0,
            figure_fx: crate::figure_fx::FigureFx::None,
        };
        // A standalone mesh has no item column: its name is the label, the texture the last
        // resort (RENDER-01-24).
        material.classify(
            0,
            Some(name.as_str()),
            sm.material_texture_name().as_deref(),
        );
        materials.push(material);
    }
    Ok(LoadedModel {
        mesh,
        materials,
        textures: set.textures,
        skin_gap,
        skinned: false,
        skinned_vertices: 0,
    })
}

fn load_msh(path: &Path, texture_root: Option<&Path>) -> R<LoadedModel> {
    let doc = MshDocument::load(path).map_err(|e| path_err(ErrorKind::Parse, path, e))?;
    let name = file_stem(path);
    let mesh = Mesh::from_msh(&doc, &name);
    // One texture set for the whole file: the same resolved file is loaded once even when several
    // materials name it (the landscape `.msh` names its `D` map as one material's diffuse and as
    // another's bump).
    let mut set = TextureSet::default();
    let mut materials = Vec::new();
    for material in doc.materials() {
        // The first stage is `[Map_Diffuse]`; a file that types none falls back to its first map.
        let diffuse_at = material
            .maps
            .iter()
            .position(|m| m.kind.eq_ignore_ascii_case("Map_Diffuse"))
            .or_else(|| (!material.maps.is_empty()).then_some(0));
        let diffuse = diffuse_at.and_then(|i| material.maps.get(i));
        // The second stage is the `[Map_Bump]` the `.msb` block carries at `0x62`; when a file
        // types none, the first other map is taken, so nothing is silently dropped.
        let second = material
            .maps
            .iter()
            .enumerate()
            .find(|(i, m)| Some(*i) != diffuse_at && m.kind.eq_ignore_ascii_case("Map_Bump"))
            .or_else(|| {
                material
                    .maps
                    .iter()
                    .enumerate()
                    .find(|(i, _)| Some(*i) != diffuse_at)
            })
            .map(|(_, m)| m);
        let texture = match (
            diffuse
                .and_then(|m| m.bitmap.as_deref())
                .filter(|stem| !stem.is_empty()),
            texture_root,
        ) {
            (Some(stem), Some(root)) => set.resolve(root, stem)?,
            _ => None,
        };
        let second_texture = match (
            second
                .and_then(|m| m.bitmap.as_deref())
                .filter(|stem| !stem.is_empty()),
            texture_root,
        ) {
            (Some(stem), Some(root)) => set.resolve(root, stem)?,
            _ => None,
        };
        // **The `.msh` route applies `TilingU` exactly as the `.msb` route applies the block's
        // field**: `TilingU` is the same value the block was exported with, a positive finite
        // value is a UV scale, and `0.0` is a recorded unknown that is not applied. `TilingV` is
        // recorded on the map (`MshTextureMap::tiling_v`) but is not used to make a per-axis
        // scale: the `.msb` block has one tiling `f32`, so a per-axis rule would make the two
        // routes disagree about the same material (evidence/wave-u-11-msh.md).
        let mut built = Material {
            name: material.name.clone(),
            base_color: [0.8, 0.8, 0.8, 1.0],
            texture,
            uv_scale: Material::uv_scale(diffuse.and_then(|m| m.tiling_u)),
            second_texture,
            second_uv_scale: Material::uv_scale(second.and_then(|m| m.tiling_u)),
            blend: Blend::Opaque,
            depth_write: true,
            cull_back: false,
            depth_test: true,
            address: TextureAddress::Wrap,
            shading: Shading::Standard,
            sway: 0.0,
            swing: SwingKind::None,
            self_illum: [0.0; 3],
            emission: [0.0; 3],
            unlit: false,
            coverage_sheet: false,
            casts_with_mesh: false,
            lake_anim: [0.0; 2],
            water_level: None,
            specular: None,
            normal_map: None,
            normal_strength: 1.0,
            figure_fx: crate::figure_fx::FigureFx::None,
        };
        // The `.msh` path labels by the file stem and the diffuse map, like the `.msb` path
        // (RENDER-01-24).
        built.classify(
            0,
            Some(name.as_str()),
            diffuse.and_then(|m| m.bitmap.as_deref()),
        );
        materials.push(built);
    }
    if materials.is_empty() {
        materials.push(Material::flat(Some(name), [0.8, 0.8, 0.8, 1.0]));
    }
    Ok(LoadedModel {
        mesh,
        materials,
        textures: set.textures,
        skin_gap: None,
        skinned: false,
        skinned_vertices: 0,
    })
}

/// Load a figure's assets and, when the binding holds, deform its mesh at the scene's tick.
fn load_figure(assets: &FigureAssets, options: &SceneBuildOptions) -> R<LoadedModel> {
    let doc =
        MsbDocument::load(&assets.mesh).map_err(|e| path_err(ErrorKind::Parse, &assets.mesh, e))?;
    doc.validate()
        .map_err(|errors| path_err(ErrorKind::Schema, &assets.mesh, errors.join("; ")))?;
    let name = file_stem(&assets.mesh);

    let skeleton = match &assets.skeleton {
        Some(path) => Some(Skeleton::load(path)?),
        None => None,
    };
    let binding = match (&assets.skin, skeleton.as_ref()) {
        (Some(path), Some(_skeleton)) => {
            let bsi = BsiDocument::load(path).map_err(|e| path_err(ErrorKind::Parse, path, e))?;
            match SkinBinding::from_bsi(&bsi, doc.submesh_count()) {
                Ok(binding) => Some(binding),
                Err(e) => {
                    // Fall through to unskinned with the reason.
                    return unskinned_figure(&doc, &name, assets, options, Some(e.to_string()));
                }
            }
        }
        _ => None,
    };

    let (mesh, skin_gap, skinned) = match (&binding, &skeleton) {
        (Some(binding), Some(skeleton)) => {
            let (mesh, gap) = Mesh::from_msb(&doc, name.clone(), Some((binding, skeleton)));
            let skinned = gap.is_none();
            (mesh, gap, skinned)
        }
        _ => {
            let (mesh, _) = Mesh::from_msb(&doc, name.clone(), None);
            (mesh, None, false)
        }
    };

    // The animation, if one was named and the ordinal binding holds.
    let mut deformed = mesh;
    let mut gap = skin_gap;
    let mut skinned = skinned;
    // Counted before deformation consumes the skin binding: the vertices that actually move.
    let skinned_vertices = deformed
        .skin
        .as_ref()
        .map(|skin| skin.iter().filter(|v| v.total_weight() > 1e-6).count())
        .unwrap_or(0);
    if skinned {
        match (&assets.animation, skeleton.as_ref()) {
            (Some(path), Some(skeleton)) => {
                let animation = Animation::load(path)?;
                let binding = AnimationBinding::new(animation.track_count(), skeleton.bone_count());
                if binding.is_bound() {
                    let seconds = animation.seconds_at_tick(options.tick, options.ticks_per_second);
                    let pose = animation.pose_at(seconds);
                    deformed = deformed.deform(&pose, skeleton);
                } else {
                    gap = binding.gap();
                    skinned = false;
                }
            }
            _ => {
                gap = Some(
                    "no .bob animation was named for this figure; the mesh is drawn unskinned"
                        .to_string(),
                );
                skinned = false;
            }
        }
    }

    if !skinned && gap.is_none() {
        gap = Some("the figure's .bsi/.bor binding is incomplete".to_string());
    }

    let (materials, textures) = figure_textures(
        &doc,
        &name,
        assets.texture.as_deref(),
        options.content.texture_root.as_deref(),
        [0.75, 0.72, 0.68, 1.0],
    )?;
    Ok(LoadedModel {
        mesh: deformed,
        materials,
        textures,
        skin_gap: gap,
        skinned,
        skinned_vertices,
    })
}

fn unskinned_figure(
    doc: &MsbDocument,
    name: &str,
    assets: &FigureAssets,
    options: &SceneBuildOptions,
    reason: Option<String>,
) -> R<LoadedModel> {
    let (mesh, _) = Mesh::from_msb(doc, name.to_string(), None);
    let (materials, textures) = figure_textures(
        doc,
        name,
        assets.texture.as_deref(),
        options.content.texture_root.as_deref(),
        [0.75, 0.72, 0.68, 1.0],
    )?;
    Ok(LoadedModel {
        mesh,
        materials,
        textures,
        skin_gap: reason,
        skinned: false,
        skinned_vertices: 0,
    })
}

/// A figure's materials and their textures: the explicitly named texture (applied to every
/// submesh), or each submesh's own material-block texture name resolved under `texture_root`.
fn figure_textures(
    doc: &MsbDocument,
    mesh: &str,
    explicit: Option<&Path>,
    texture_root: Option<&Path>,
    base_color: [f32; 4],
) -> R<(Vec<Material>, Vec<TextureData>)> {
    let mut set = TextureSet::default();
    let explicit = match explicit {
        Some(texture_path) => Some(set.add_file(texture_path)?),
        None => None,
    };
    let mut materials = Vec::with_capacity(doc.submesh_count());
    for sm in &doc.submeshes {
        let texture = match (explicit, sm.material_texture_name(), texture_root) {
            (Some(index), _, _) => Some(index),
            (None, Some(stem), Some(root)) => set.resolve(root, &stem)?,
            _ => None,
        };
        let second_texture = match (sm.material_second_texture_name(), texture_root) {
            (Some(stem), Some(root)) => set.resolve(root, &stem)?,
            _ => None,
        };
        let mut built = Material {
            name: sm.material_name(),
            base_color,
            texture,
            uv_scale: Material::uv_scale(sm.material_tiling_u()),
            second_texture,
            second_uv_scale: Material::uv_scale(sm.material_second_tiling()),
            blend: Blend::from_material_block(&sm.material_raw).0,
            depth_write: Blend::block_writes_depth(&sm.material_raw),
            cull_back: Blend::block_culls_back(&sm.material_raw),
            depth_test: Blend::block_depth_test(&sm.material_raw),
            address: TextureAddress::from_block(&sm.material_raw),
            shading: Shading::Standard,
            sway: 0.0,
            swing: SwingKind::None,
            self_illum: [0.0; 3],
            emission: [0.0; 3],
            unlit: false,
            coverage_sheet: false,
            casts_with_mesh: false,
            lake_anim: [0.0; 2],
            water_level: None,
            specular: None,
            normal_map: None,
            normal_strength: 1.0,
            figure_fx: crate::figure_fx::FigureFx::None,
        };
        built.classify(0, Some(mesh), sm.material_texture_name().as_deref());
        materials.push(built);
    }
    Ok((materials, set.textures))
}

fn file_stem(path: &Path) -> String {
    path.file_stem()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

/// Find the file a texture **stem** names under `root` with a bounded, read-only walk.
///
/// The engine's own probe order (`Eng_Render_LightmapTga` @ RVA `0x5D4D80`, attested in
/// `rewrite/docs/plan/P07_textures_and_bindings.md` §3.6) is: `<stem>.tga`, then `<stem>.dds`,
/// then `sprintf(s, "_l%d.tga", i)` for `i` from 12 down to 0, taking the first that exists —
/// that is, the **highest mip level**, the largest file, which is the closest to the source.
///
/// This walks the tree once: a **plain** hit returns immediately (nothing can beat it), and a
/// levelled hit is remembered only if it is the highest seen so far. `_l<level>` is a
/// *resolution*, not a page: a level-`<level>` file is `2^<level>` pixels square
/// (`sf_assets::mip_level_of_stem`, `sf_assets::mip_level_dimension`). `.png` is not probed
/// because `sf_image::decode` does not decode it — the census counts `.png` when it measures
/// *name* resolution, which is a wider question than "can this be drawn".
fn find_texture(root: &Path, stem: &str) -> Option<PathBuf> {
    const MAX_ENTRIES: usize = 40_000;
    const MAX_DEPTH: usize = 8;
    let want_dds = format!("{stem}.dds").to_ascii_lowercase();
    let want_tga = format!("{stem}.tga").to_ascii_lowercase();
    // `<stem>_l<level>.dds` / `.tga`, level 0 ..= the engine's cap, so a hit is found whatever
    // the shipped level is.
    let mut want_levels: Vec<(String, String, u32)> = Vec::new();
    for level in (sf_assets::MIN_TEXTURE_MIP_LEVEL..=sf_assets::MAX_TEXTURE_MIP_LEVEL).rev() {
        let base = sf_assets::stem_with_mip_level(stem, level).to_ascii_lowercase();
        want_levels.push((format!("{base}.dds"), format!("{base}.tga"), level));
    }
    let mut best_level: Option<(u32, PathBuf)> = None;
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    let mut visited = 0usize;
    while let Some((dir, depth)) = stack.pop() {
        if depth > MAX_DEPTH || visited > MAX_ENTRIES {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            visited = visited.saturating_add(1);
            if visited > MAX_ENTRIES {
                break;
            }
            let path = entry.path();
            let Ok(ft) = entry.file_type() else { continue };
            if ft.is_dir() {
                stack.push((path, depth.saturating_add(1)));
                continue;
            }
            if !ft.is_file() {
                continue;
            }
            let name = path
                .file_name()
                .map(|s| s.to_string_lossy().to_ascii_lowercase())
                .unwrap_or_default();
            if name == want_dds || name == want_tga {
                // The engine's order puts the plain name first, so it wins outright: nothing
                // found later can beat it.
                return Some(path);
            }
            for (dds, tga, level) in &want_levels {
                if name == *dds || name == *tga {
                    if best_level.as_ref().map(|(b, _)| level > b).unwrap_or(true) {
                        best_level = Some((*level, path.clone()));
                    }
                    break;
                }
            }
        }
    }
    best_level.map(|(_, path)| path)
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    #[test]
    fn a_material_block_carries_its_z_enable_and_address_mode() {
        // RENDER-01-29 4c (0x00AFA610): flags `+0x0C` bit 1 is ZENABLE, byte `+0x07` the
        // texture address mode (0..=4). The census: bit 1 set and mode 0 in all 11,182
        // shipped blocks, so the defaults below are the shipped look.
        let block = |flags: u8, address: u8| {
            let mut raw = [0u8; 206];
            raw[0x0C] = flags;
            raw[0x07] = address;
            raw
        };
        for (flags, test, write) in [
            (7u8, true, true),
            (6, true, false),
            (3, true, true),
            (2, true, false),
            (5, false, true),
            (4, false, false),
            (1, false, true),
            (0, false, false),
        ] {
            let raw = block(flags, 0);
            assert_eq!(Blend::block_depth_test(&raw), test, "flags {flags:#04x}");
            assert_eq!(Blend::block_writes_depth(&raw), write, "flags {flags:#04x}");
        }
        for (mode, want) in [
            (0u8, TextureAddress::Wrap),
            (1, TextureAddress::Mirror),
            (2, TextureAddress::Clamp),
            (3, TextureAddress::Border),
            (4, TextureAddress::MirrorOnce),
            (9, TextureAddress::Wrap),
        ] {
            let raw = block(7, mode);
            assert_eq!(TextureAddress::from_block(&raw), want, "mode {mode}");
            if mode <= 4 {
                assert_eq!(want.mode(), mode, "round trip {mode}");
            }
        }
        // Through the material both bits land, and a short block keeps today's behaviour.
        let raw = block(5, 2);
        let material = Material::from_block(None, None, &raw);
        assert!(!material.depth_test && material.depth_write);
        assert_eq!(material.address, TextureAddress::Clamp);
        let short = Material::from_block(None, None, &[0u8; 4]);
        assert!(short.depth_test && short.depth_write);
        assert_eq!(short.address, TextureAddress::Wrap);
    }

    #[test]
    fn only_userdata_bit_0_set_materials_keep_their_diffuse_colour() {
        // RENDER-01-23 / 0x0079BA40: block +0x06 is Map_Diffuse/UserData; bit 0 set keeps the
        // block's diffuse B,G,R (0xA2..0xA4) and clears them to white when the bit is clear.
        let mut raw = [0u8; 206];
        raw[0xA2] = 0x3B; // B
        raw[0xA3] = 0x23; // G
        raw[0xA4] = 0xB8; // R
        for user in [0u8, 2, 4, 6] {
            raw[0x06] = user;
            let material = Material::from_block(None, None, &raw);
            assert_eq!(material.base_color, [1.0, 1.0, 1.0, 1.0], "UserData {user}");
        }
        for user in [1u8, 3, 5] {
            raw[0x06] = user;
            let material = Material::from_block(None, None, &raw);
            let near = |a: f32, b: f32| (a - b).abs() < 1e-6;
            assert!(
                near(material.base_color[0], 0xB8 as f32 / 255.0),
                "red {user}"
            );
            assert!(
                near(material.base_color[1], 0x23 as f32 / 255.0),
                "green {user}"
            );
            assert!(
                near(material.base_color[2], 0x3B as f32 / 255.0),
                "blue {user}"
            );
            assert_eq!(material.base_color[3], 1.0, "alpha {user}");
        }
        // A short block or an explicit white diffuse stays white.
        assert_eq!(
            Material::from_block(None, None, &[]).base_color,
            [1.0, 1.0, 1.0, 1.0]
        );
        let mut white = [255u8; 206];
        white[0x06] = 1;
        assert_eq!(
            Material::from_block(None, None, &white).base_color,
            [1.0, 1.0, 1.0, 1.0]
        );
        // RENDER-01-23 / 0x00946B10: the loader reset leaves SelfIllumination (+0xA6..+0xA8)
        // alone for both branches; it is the shader's c10, added apart from the diffuse.
        let mut lit_raw = [0u8; 206];
        lit_raw[0xA6] = 0x7F;
        lit_raw[0xA7] = 0x7F;
        lit_raw[0xA8] = 0x7F;
        for user in [0u8, 1, 3, 5] {
            lit_raw[0x06] = user;
            let material = Material::from_block(None, None, &lit_raw);
            for channel in material.self_illum {
                assert!(
                    (channel - 0x7F as f32 / 255.0).abs() < 1e-6,
                    "self-illum {user}"
                );
            }
        }
    }

    #[test]
    fn a_texture_with_no_opaque_texel_is_a_translucent_sheet() {
        let texture = |alphas: &[u8]| TextureData {
            name: "t".into(),
            width: alphas.len() as u32,
            height: 1,
            pixels: TexturePixels::rgba(alphas.iter().flat_map(|a| [9, 9, 9, *a]).collect()),
            verdicts: None,
        };
        assert!(texture(&[0, 34, 204]).is_translucent_sheet(), "a cobweb");
        assert!(!texture(&[0, 34, 255]).is_translucent_sheet(), "a cut-out");
        assert!(!texture(&[0, 0]).is_translucent_sheet(), "nothing drawn");
        let mut material = Material::flat(None, [1.0; 4]);
        material.promote_translucent_sheet(Some(&texture(&[17, 34])));
        assert_eq!(material.blend, Blend::Alpha);
        assert!(!material.depth_write);
    }

    /// A 4×4 BC1 image from one block's endpoints and indices, as a `TextureData`.
    fn block_texture(endpoints: (u16, u16), indices: u32) -> TextureData {
        let mut payload = Vec::new();
        payload.extend_from_slice(&endpoints.0.to_le_bytes());
        payload.extend_from_slice(&endpoints.1.to_le_bytes());
        payload.extend_from_slice(&indices.to_le_bytes());
        let mut bytes = Vec::new();
        bytes.extend_from_slice(b"DDS ");
        bytes.extend_from_slice(&124u32.to_le_bytes());
        bytes.extend_from_slice(&0x0008_1007u32.to_le_bytes());
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 8]);
        bytes.extend_from_slice(&1u32.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 44]);
        bytes.extend_from_slice(&32u32.to_le_bytes());
        bytes.extend_from_slice(&4u32.to_le_bytes());
        bytes.extend_from_slice(b"DXT1");
        bytes.extend_from_slice(&0u32.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 16]);
        bytes.extend_from_slice(&0x1000u32.to_le_bytes());
        bytes.extend_from_slice(&[0u8; 16]);
        bytes.extend_from_slice(&payload);
        let blocks = sf_image::BlockImage::parse(&bytes).expect("the test block parses");
        TextureData::from_blocks("block", blocks).expect("the block form builds")
    }

    #[test]
    fn a_block_texture_answers_alpha_and_bytes_without_a_decode() {
        // c0 > c1: the four-colour form, every texel opaque.
        let opaque = block_texture((0xffff, 0x0000), 0xffff_ffff);
        assert!(opaque.is_fully_opaque());
        assert!(!opaque.is_translucent_sheet());
        assert!(opaque.rgba8().is_none(), "the blocks were not decoded");
        assert_eq!(opaque.bytes(), 8, "a 4x4 BC1 surface is one 8-byte block");

        // c0 <= c1 with index 3: a hole beside opaque texels.
        let cut_out = block_texture((0x0000, 0xffff), 0x3);
        assert!(!cut_out.is_fully_opaque());
        assert!(
            !cut_out.is_translucent_sheet(),
            "a cut-out keeps opaque texels"
        );

        // The on-demand decode is the decoded path's own texels.
        let pixels = cut_out.texels().expect("the block form decodes");
        assert_eq!(pixels.len(), 4 * 4 * 4);
        assert_eq!(pixels[3], 0, "texel 0 is the hole");
        assert_eq!(pixels[7], 255, "texel 1 is opaque");
        assert_eq!(
            &pixels[0..4],
            &[0, 0, 0, 0],
            "the hole decodes to transparent black"
        );

        // Releasing frees the block bytes and keeps the identity.
        let mut released = opaque.clone();
        assert_eq!(released.release_pixels(), 8);
        assert_eq!(released.bytes(), 0);
        assert_eq!((released.width, released.height), (4, 4));
    }

    use super::*;
    use sf_game::{Figure, JobTable, MapGrid};

    /// The memoised composition is the chain-by-chain one bit for bit (perf4-r40), on a forest
    /// whose parents come after and before their children, and on a malformed cycle.
    #[test]
    fn the_memoised_hierarchy_is_the_chain_composition_bit_for_bit() {
        let n = 40;
        let locals: Vec<LocalPose> = (0..n)
            .map(|i| {
                let f = i as f32;
                LocalPose {
                    position: Vec3::new(0.1 * f, -0.03 * f, 0.7 - 0.02 * f),
                    rotation: crate::math::Quat::new(1.0, 0.05 * f.sin(), 0.11 * f.cos(), 0.02 * f)
                        .normalize_or_identity(),
                }
            })
            .collect();
        let bits = |m: &[Mat4]| -> Vec<u32> {
            m.iter()
                .flat_map(|x| {
                    x.0.iter()
                        .flatten()
                        .map(|v| v.to_bits())
                        .collect::<Vec<_>>()
                })
                .collect()
        };
        // A forest: bone i hangs on a pseudo-random bone of the other half (both orders).
        let forest: Vec<Option<usize>> = (0..n)
            .map(|i| match i % 7 {
                0 => None,
                _ if i < n / 2 => Some(n / 2 + (i * 13) % (n / 2)),
                _ => Some((i * 5) % 7 * 2 + 1).filter(|p| *p < n / 2 && (p % 7) != 0),
            })
            .collect();
        let mut forest = forest;
        // Break any cycle the formula made, so it is a forest.
        for i in 0..n {
            let mut seen = vec![false; n];
            let mut c = Some(i);
            while let Some(b) = c {
                if seen[b] {
                    forest[i] = None;
                    break;
                }
                seen[b] = true;
                c = forest[b];
            }
        }
        assert_eq!(
            bits(&compose_hierarchy(&locals, &forest)),
            bits(&compose_hierarchy_by_chains(&locals, &forest))
        );
        // The wanted bones' chains alone (`Skeleton::world_of_bones`) are the whole pose's entries.
        let skeleton = Skeleton {
            bones: (0..n)
                .map(|i| SkeletonBone {
                    index: i,
                    name: format!("b{i}"),
                    id: Some(i as u32),
                    parent: forest[i],
                    reference_position: locals[(i * 7) % n].position,
                    reference_rotation: locals[(i * 3) % n].rotation,
                })
                .collect(),
        };
        let pose = crate::anim::Pose {
            bones: locals.clone(),
        };
        let whole = skeleton.world_pose(&pose);
        let reference = skeleton.world_reference();
        for b in 0..n {
            let one = skeleton.world_of_bones([b, (b * 5) % n], |k| locals[k])[b].unwrap();
            assert_eq!(bits(&[one]), bits(&whole[b..=b]), "pose bone {b}");
            let one = skeleton.world_of_bones([b], |k| skeleton.reference_local(k))[b].unwrap();
            assert_eq!(bits(&[one]), bits(&reference[b..=b]), "reference bone {b}");
        }
        // A malformed cycle (0 -> 1 -> 2 -> 0) with a bone hanging on it and a clean chain.
        let mut cyclic: Vec<Option<usize>> = vec![None; n];
        cyclic[0] = Some(1);
        cyclic[1] = Some(2);
        cyclic[2] = Some(0);
        cyclic[3] = Some(2);
        cyclic[5] = Some(4);
        cyclic[6] = Some(99);
        assert_eq!(
            bits(&compose_hierarchy(&locals, &cyclic)),
            bits(&compose_hierarchy_by_chains(&locals, &cyclic))
        );
    }

    #[test]
    fn the_weapon_material_column_is_the_first_label() {
        // RENDER-01-24: 5 Metal and 6 MagicMetal are metal; 1 default, 2 Fist, 3 Wood,
        // 4 Stone and 7 Bone are explicitly not; 0 names nothing.
        assert_eq!(
            MaterialClass::of_weapon_material(5),
            Some(MaterialClass::Metal)
        );
        assert_eq!(
            MaterialClass::of_weapon_material(6),
            Some(MaterialClass::Metal)
        );
        for value in [1, 2, 3, 4, 7] {
            assert_eq!(
                MaterialClass::of_weapon_material(value),
                Some(MaterialClass::Other),
                "{value}"
            );
        }
        assert_eq!(MaterialClass::of_weapon_material(0), None);
        assert_eq!(MaterialClass::of_weapon_material(8), None);
        // A metal item on a mesh with no material word is metal; the texture name is not
        // consulted.
        assert_eq!(
            material_class(5, Some("equipment_weapon_hero_sword2"), None),
            MaterialClass::Metal
        );
        // Wood wins over a metal-looking texture: the item's column is per item, the texture
        // follows the shared base model (RENDER-01-23).
        assert_eq!(
            material_class(
                3,
                Some("equipment_weapon_hero_magestaff"),
                Some("equipment_weapon_hero_schwert2")
            ),
            MaterialClass::Other
        );
    }

    #[test]
    fn the_mesh_word_is_the_armour_label_and_metal_beats_a_second_word() {
        for mesh in [
            "figure_hero_male_chest_plate_silver",
            "figure_hero_male_legs_plate_orderofdawn_red",
            "figure_hero_male_legs_plate_knight_silver",
            "figure_hero_male_legs_chain_simple_grey",
            "figure_hero_male_legs_leather_plate_grey-green",
            "figure_hero_male_legs_chain_plate_bones",
            "equipment_weapon_shield_mithrill",
        ] {
            assert_eq!(
                material_class(0, Some(mesh), None),
                MaterialClass::Metal,
                "{mesh}"
            );
        }
        for mesh in [
            "equipment_helmet_male_leather_brown_simple",
            "figure_hero_male_legs_leather_brown",
            "figure_hero_male_legs_cloth_longboot_brown",
            "equipment_weapon_shield_bone",
        ] {
            assert_eq!(
                material_class(0, Some(mesh), None),
                MaterialClass::Other,
                "{mesh}"
            );
        }
        // Glass is a name-level class and the strongest; it survives the item's own Wood.
        for mesh in [
            "equipment_weapon_shield_crystal",
            "equipment_weapon_sword_crystal",
        ] {
            assert_eq!(
                material_class(0, Some(mesh), None),
                MaterialClass::Glass,
                "{mesh}"
            );
            assert_eq!(
                material_class(3, Some(mesh), None),
                MaterialClass::Glass,
                "{mesh}"
            );
        }
        assert_eq!(
            material_class(0, Some("equipment_weapon_fightingstaff_crystal"), None),
            MaterialClass::Glass
        );
    }

    #[test]
    fn an_unnamed_mesh_falls_back_to_the_texture_and_then_stays_dull() {
        assert_eq!(
            material_class(0, Some("equipment_weapon_hero_sword2"), Some("x_chain_x")),
            MaterialClass::Metal,
            "the texture is the last resort"
        );
        assert_eq!(
            material_class(
                0,
                Some("equipment_weapon_hero_magestaff"),
                Some("x_chain_x")
            ),
            MaterialClass::Other,
            "an explicit non-metal mesh word stops the fallback"
        );
        assert_eq!(
            material_class(0, Some("object_nature_rock"), Some("texture_nature_rock")),
            MaterialClass::Other,
            "a bare nature name is not guessed"
        );
        assert_eq!(
            material_class(0, None, None),
            MaterialClass::Other,
            "no name, no reflection"
        );
        assert_eq!(
            material_class(
                0,
                Some("figure_hero_male_head_ironheart_brown"),
                Some("figure_hero_male_head_ironheart_brown")
            ),
            MaterialClass::Other,
            "a word is a whole token: ironheart is a clan name, not iron"
        );
        assert_eq!(
            material_class(
                0,
                Some("building_human_forge_steel_decal"),
                Some("building_human_forge_steel_decal")
            ),
            MaterialClass::Other,
            "a steel-coloured decal is a picture on the ground, not a metal object"
        );
    }

    fn world_of(side: u16) -> World {
        World::new(MapGrid::flat(side), JobTable::from_millis(&[]))
    }

    #[test]
    fn an_empty_world_builds_an_empty_scene() {
        let world = world_of(0);
        let scene = build_scene(&world, &SceneBuildOptions::default()).unwrap();
        assert_eq!(scene.stats.entities, 0);
        assert_eq!(scene.stats.nodes, 0);
        assert_eq!(scene.stats.drawn_triangles, 0);
        assert!(!scene.stats.has_geometry());
        assert_eq!(scene.mesh_count(), 0);
    }

    #[test]
    fn a_flat_grid_builds_its_terrain_from_the_height_field() {
        let world = world_of(4);
        let scene = build_scene(&world, &SceneBuildOptions::default()).unwrap();
        assert_eq!(scene.stats.terrain_nodes, 1);
        assert_eq!(scene.stats.terrain_cells, 16);
        // 4 x 4 cells: 3 x 3 quads, two triangles each, and no ring outside the border.
        assert_eq!(scene.stats.drawn_triangles, 18);
    }

    #[test]
    fn a_missing_mesh_file_is_refused_with_its_name() {
        let mut world = world_of(4);
        world.insert(1, Figure::default());
        let mut options = SceneBuildOptions::default();
        options.content.object = Some(MeshSource::new("no/such/mesh.msb"));
        let e = build_scene(&world, &options).unwrap_err().to_string();
        assert!(e.contains("no/such/mesh.msb"), "{e}");
    }

    #[test]
    fn a_figure_stands_on_its_cell_at_the_grid_height() {
        let mut world = world_of(4);
        world.insert(
            3,
            Figure {
                cell: Cell::new(2, 1),
                ..Figure::default()
            },
        );
        let options = SceneBuildOptions {
            placeholder_objects: true,
            terrain_scale: TerrainScale::ENGINE,
            ..SceneBuildOptions::default()
        };
        let scene = build_scene(&world, &options).unwrap();
        assert_eq!(scene.stats.object_nodes, 1);
        let node = scene
            .nodes
            .iter()
            .find(|n| n.kind == NodeKind::Object)
            .unwrap();
        let moved = node.transform.transform_point(Vec3::ZERO);
        assert!((moved.x - 2.8).abs() < 1e-4 && (moved.z - 1.4).abs() < 1e-4);
    }

    #[test]
    fn the_unit_cube_is_twelve_triangles() {
        let cube = Mesh::unit_cube("cube");
        assert_eq!(cube.triangle_count(), 12);
        assert_eq!(cube.vertex_count(), 24);
    }

    #[test]
    fn a_bsi_map_and_bor_ids_bind_a_local_index_to_a_bone() {
        // Two bones with Ids 0 and 1; a one-submesh map of two entries.
        let bor = BorDocument::parse(
            b"[AnimData]\n{\n\tNOB = 2\n\tNOSV = 0\n\t[B0]\n\t{\n\t\tN = \"a\"\n\t\tId = 0\n\t\tF = -1\n\t\t[SV0]\n\t\t{\n\t\t\tT = 0.000000\n\t\t\tP = 0.000000, 0.000000, 0.000000\n\t\t\tRre = 1.000000\n\t\t\tRim = 0.000000, 0.000000, 0.000000\n\t\t}\n\t}\n\t[B1]\n\t{\n\t\tN = \"b\"\n\t\tId = 1\n\t\tF = 0\n\t\t[SV0]\n\t\t{\n\t\t\tT = 0.000000\n\t\t\tP = 1.000000, 0.000000, 0.000000\n\t\t\tRre = 1.000000\n\t\t\tRim = 0.000000, 0.000000, 0.000000\n\t\t}\n\t}\n}\n",
        )
        .unwrap();
        let skeleton = Skeleton::from_bor(&bor);
        assert!(skeleton.ids_are_ordinal());
        assert_eq!(skeleton.index_of_id(1), Some(1));
        // A .bsi with one submesh whose map is [1, 0].
        let mut bsi_bytes = Vec::new();
        bsi_bytes.extend_from_slice(&1u32.to_le_bytes()); // submesh count
        bsi_bytes.extend_from_slice(&0u32.to_le_bytes()); // unknown_1
        bsi_bytes.extend_from_slice(&2u32.to_le_bytes()); // first palette length
        bsi_bytes.extend_from_slice(&1u32.to_le_bytes());
        bsi_bytes.extend_from_slice(&0u32.to_le_bytes());
        let bsi = BsiDocument::parse(&bsi_bytes).unwrap();
        let binding = SkinBinding::from_bsi(&bsi, 1).unwrap();
        assert_eq!(binding.bone_id(0, 0), Some(1));
        assert_eq!(binding.bone_id(0, 1), Some(0));
        assert_eq!(binding.bone_id(0, 2), None);
    }

    #[test]
    fn only_the_nature_plants_sway_in_the_wind() {
        // The beech's leaf and bark materials both carry the tree's name; the trunk does not move
        // at its base because the sway weighs the height (see `wind_sway` in the shader).
        assert_eq!(
            foliage_sway(
                Some("nature_tree_beech_large"),
                Some("nature_tree_beech_large_id2")
            ),
            1.0
        );
        assert_eq!(
            foliage_sway(Some("nature_bush_reed"), Some("nature_bush_reed_d")),
            1.0
        );
        // A rock, a ruin and a building do not.
        assert_eq!(
            foliage_sway(
                Some("nature_crushable_rock4"),
                Some("nature_crushable_rock")
            ),
            0.0
        );
        assert_eq!(
            foliage_sway(Some("building_human_monument_main"), None),
            0.0
        );
        assert_eq!(
            foliage_sway(Some("figure_human"), Some("figure_human_id1")),
            0.0
        );
        assert_eq!(foliage_sway(None, None), 0.0);
        // Water and terrain are not foliage either.
        assert_eq!(foliage_sway(None, Some("landscape_island_002_grass")), 0.0);
    }
}

#[cfg(test)]
mod sharing_tests {
    use super::*;

    /// A clone shares the pixels; a release drops the releaser's share only, and a weak hold
    /// finds the pixels while another holder keeps them.
    #[test]
    fn a_release_drops_one_share_of_shared_pixels() {
        let mut first = TextureData {
            name: "t".to_string(),
            width: 1,
            height: 1,
            pixels: TexturePixels::rgba(vec![1, 2, 3, 255]),
            verdicts: None,
        };
        let weak = first.downgrade();
        let second = first.clone();
        assert!(first.pixels_shared());
        assert_eq!(first.release_pixels(), 4);
        assert!(first.pixels_released() && !second.pixels_released());
        assert_eq!(weak.upgrade().map(|t| t.bytes()), Some(4));
        drop(second);
        assert!(weak.upgrade().is_none());
    }
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod smooth_normal_tests {
    use super::*;
    use sf_assets::msb::{MeshTriangle, MeshVertex, SubMesh};

    fn vertex(position: [f32; 3], normal: [f32; 3]) -> MeshVertex {
        MeshVertex {
            position,
            normal,
            weights: [0xff; 4],
            uv: [0.0; 2],
            bone_indices: [0; 4],
        }
    }

    /// A zero vertex normal is filled from its triangles (0x005F5F30's accumulation); every
    /// authored normal is kept, and a vertex no triangle uses stays zero.
    #[test]
    fn a_zero_normal_is_filled_from_its_triangles_and_authored_normals_kept() {
        let doc = MsbDocument {
            submeshes: vec![SubMesh {
                vertices: vec![
                    vertex([0.0, 0.0, 0.0], [0.0, 0.0, 0.0]),
                    vertex([1.0, 0.0, 0.0], [0.0, 1.0, 0.0]),
                    vertex([0.0, 1.0, 0.0], [0.0, 0.0, 0.0]),
                    vertex([5.0, 5.0, 5.0], [0.0, 0.0, 0.0]),
                ],
                triangles: vec![MeshTriangle {
                    indices: [0, 1, 2],
                    control: 0,
                }],
                material_raw: vec![0; sf_assets::msb::MATERIAL_BLOCK_SIZE],
            }],
            bounding_box: ([0.0; 3], [5.0; 3]),
        };
        let (mesh, gap) = Mesh::from_msb(&doc, "t", None);
        assert!(gap.is_none());
        // The engine's triangle normal: cross(v2 - v0, v1 - v0) = (0, 0, -1).
        assert_eq!(mesh.vertices[0].normal, [0.0, 0.0, -1.0]);
        assert_eq!(mesh.vertices[2].normal, [0.0, 0.0, -1.0]);
        // An authored normal is never replaced.
        assert_eq!(mesh.vertices[1].normal, [0.0, 1.0, 0.0]);
        // A vertex no triangle uses has no triangles to average.
        assert_eq!(mesh.vertices[3].normal, [0.0; 3]);
    }
}
