// SPDX-License-Identifier: GPL-3.0-or-later
//! A figure assembled from its classes, and linear blend skinning of it.
//!
//! A figure `.drs` carries one `CDspMeshFile` (the drawn meshes, one per material), one
//! `CSkSkeleton`, one `CSkSkinInfo` and one `CGeoMesh`. The skin is indexed by the **geometry's
//! unique positions**, not by the render vertices (`[rtsmuseum]`): a render vertex finds its
//! weights by matching its position against [`crate::classes::Geometry::vertices`]. Measured on
//! `figure_human_guard`: 988 geometry vertices and 988 skin entries, and every render vertex of
//! all three meshes matched one of them.
//!
//! Skinning is the usual linear blend: `bone_world * inverse(bind_world)` per bone, weighted sum
//! over the four entries of the skin vertex.

use std::collections::HashMap;

use crate::classes::{Geometry, Skin, SkinVertex};
use crate::drs::{Drs, Payload};
use crate::math::{inverse_rigid, mul, transform_point, Mat4};
use crate::mesh::MeshFile;
use crate::ska::{bind_local_pose, Clip, ClipBinding, LocalPose};
use crate::skeleton::Skeleton;
use crate::srrd::{ChunkPayload, Srrd};

/// A figure: the four classes a skinned model needs.
#[derive(Debug, Clone, PartialEq)]
pub struct Figure {
    /// The drawn meshes.
    pub mesh_file: MeshFile,
    /// The bind pose and the bone tree.
    pub skeleton: Skeleton,
    /// The per-vertex bone weights, indexed by the geometry's positions.
    pub skin: Skin,
    /// The collision geometry whose positions the skin is indexed by.
    pub geometry: Geometry,
    /// Position (bit pattern) → geometry vertex index, built once.
    lookup: HashMap<[u32; 3], usize>,
}

impl Figure {
    /// Assemble a figure from a `.drs`. `None` when a needed class is missing.
    #[must_use]
    pub fn from_drs(drs: &Drs) -> Option<Self> {
        let mut mesh_file = None;
        let mut skeleton = None;
        let mut skin = None;
        let mut geometry = None;
        for node in drs.nodes() {
            match &node.payload {
                Payload::MeshFile(data) if mesh_file.is_none() => mesh_file = Some(data.clone()),
                Payload::Skeleton(data) if skeleton.is_none() => skeleton = Some(data.clone()),
                Payload::Skin(data) if skin.is_none() => skin = Some(data.clone()),
                Payload::Geometry(data) if geometry.is_none() => geometry = Some(data.clone()),
                _ => {}
            }
        }
        Self::new(mesh_file?, skeleton?, skin?, geometry?)
    }

    /// Assemble a figure from an `srrd`.
    #[must_use]
    pub fn from_srrd(srrd: &Srrd) -> Option<Self> {
        let mut mesh_file = None;
        let mut skeleton = None;
        let mut skin = None;
        let mut geometry = None;
        for chunk in srrd.chunks() {
            match &chunk.payload {
                ChunkPayload::MeshFile(data) if mesh_file.is_none() => {
                    mesh_file = Some(data.clone());
                }
                ChunkPayload::Skeleton(data) if skeleton.is_none() => skeleton = Some(data.clone()),
                ChunkPayload::Skin(data) if skin.is_none() => skin = Some(data.clone()),
                ChunkPayload::Geometry(data) if geometry.is_none() => geometry = Some(data.clone()),
                _ => {}
            }
        }
        Self::new(mesh_file?, skeleton?, skin?, geometry?)
    }

    /// Assemble from the four classes.
    pub fn new(
        mesh_file: MeshFile,
        skeleton: Skeleton,
        skin: Skin,
        geometry: Geometry,
    ) -> Option<Self> {
        let mut lookup = HashMap::with_capacity(geometry.vertices.len());
        for (index, vertex) in geometry.vertices.iter().enumerate() {
            lookup.entry(bits(vertex.position)).or_insert(index);
        }
        Some(Self {
            mesh_file,
            skeleton,
            skin,
            geometry,
            lookup,
        })
    }

    /// The skin entry of a position, by exact float equality (`[rtsmuseum]`'s rule).
    #[must_use]
    pub fn skin_for_position(&self, position: [f32; 3]) -> Option<&SkinVertex> {
        let index = *self.lookup.get(&bits(position))?;
        self.skin.vertices.get(index)
    }

    /// The skin entry of a render vertex.
    #[must_use]
    pub fn skin_for_vertex(&self, mesh: usize, vertex: usize) -> Option<&SkinVertex> {
        let position = self.mesh_file.meshes.get(mesh)?.position(vertex)?;
        self.skin_for_position(position)
    }

    /// The bind pose, one world matrix per pose.
    #[must_use]
    pub fn bind_world(&self) -> Vec<Mat4> {
        (0..self.skeleton.len())
            .filter_map(|pose| self.skeleton.bind_world(pose))
            .collect()
    }

    /// A pose at `seconds` into `clip`; with no clip the bind pose.
    ///
    /// Each pose takes the clip's position and rotation for its **name hash** when the clip has
    /// them, and its **bind local** transform otherwise. The world transform is the parent's world
    /// times the local one, so a bone the clip does not animate keeps its place instead of
    /// collapsing to the origin.
    ///
    /// `seconds` past the duration is clamped, also for a looping clip: the caller wraps
    /// (`rem_euclid`) first.
    #[must_use]
    pub fn pose(&self, clip: Option<&Clip>, seconds: f32, looping: bool) -> Pose {
        match clip {
            Some(clip) => {
                let t = if clip.duration > f32::EPSILON {
                    seconds / clip.duration
                } else {
                    0.0
                };
                self.world_from_locals(&self.local_pose(
                    clip,
                    &clip.bind(&self.skeleton),
                    t,
                    looping,
                ))
            }
            None => {
                let locals: Vec<LocalPose> = (0..self.skeleton.len())
                    .map(|pose| bind_local_pose(&self.skeleton, pose))
                    .collect();
                self.world_from_locals(&locals)
            }
        }
    }

    /// The local pose of every skeleton pose at `t`, the fraction of the clip's duration, through a
    /// binding made with [`Clip::bind`] for this figure's skeleton. The caller wraps a looping
    /// time; see [`Clip::sample_locals`].
    #[must_use]
    pub fn local_pose(
        &self,
        clip: &Clip,
        binding: &ClipBinding,
        t: f32,
        looping: bool,
    ) -> Vec<LocalPose> {
        clip.sample_locals(binding, t, looping)
    }

    /// World matrices from local poses: parent times local, in one pass because parents come before
    /// children in every shipped skeleton (measured). A parent index beyond the array is a root; a
    /// pose `locals` does not cover keeps its bind local.
    #[must_use]
    pub fn world_from_locals(&self, locals: &[LocalPose]) -> Pose {
        let count = self.skeleton.len();
        let mut world = vec![crate::math::identity(); count];
        for index in 0..count {
            let local = locals
                .get(index)
                .copied()
                .unwrap_or_else(|| bind_local_pose(&self.skeleton, index));
            let local = crate::math::from_quaternion_translation(local.rot, local.pos);
            let parent = self.skeleton.parent_of_pose(index);
            let posed = match parent.and_then(|p| world.get(p)) {
                Some(parent) => mul(parent, &local),
                None => local,
            };
            if let Some(slot) = world.get_mut(index) {
                *slot = posed;
            }
        }
        Pose { bones: world }
    }

    /// The name hash of pose `index`: what a `.ska` track addresses it by.
    ///
    /// Measured on `figure_human_guard_idlewar.ska`: its 90 tracks name the bones by `0x1FDA5E26`
    /// and friends, which are the skeleton's per-bone hashes (the CRC-32 of `Fig_palm_r_tskel_a`),
    /// **not** the small animation ids (0…44) that the skeleton also carries.
    #[must_use]
    pub fn pose_hash(&self, index: usize) -> u32 {
        self.skeleton.hash_of_pose(index).unwrap_or(u32::MAX)
    }

    /// The skinning matrix of every bone for a pose: `world * inverse(bind_world)`.
    #[must_use]
    pub fn skin_matrices(&self, pose: &Pose) -> Vec<Mat4> {
        let bind = self.bind_world();
        pose.bones
            .iter()
            .enumerate()
            .map(|(index, world)| match bind.get(index) {
                Some(bind) => mul(world, &inverse_rigid(bind)),
                None => *world,
            })
            .collect()
    }
}

/// A pose: one world matrix per bone.
#[derive(Debug, Clone, PartialEq)]
pub struct Pose {
    /// World transforms, in bone order.
    pub bones: Vec<Mat4>,
}

impl Pose {
    /// The world transform of a bone.
    #[must_use]
    pub fn bone(&self, index: usize) -> Option<&Mat4> {
        self.bones.get(index)
    }

    /// Skin a position with a skin entry and a set of bone matrices.
    #[must_use]
    pub fn skin_position(matrices: &[Mat4], vertex: &SkinVertex, position: [f32; 3]) -> [f32; 3] {
        let mut sum = [0.0f32; 3];
        let mut total = 0.0f32;
        for (weight, bone) in vertex.weights.iter().zip(vertex.bones.iter()) {
            if *weight <= 0.0 {
                continue;
            }
            let Ok(bone) = usize::try_from(*bone) else {
                continue;
            };
            let Some(matrix) = matrices.get(bone) else {
                continue;
            };
            let moved = transform_point(matrix, position);
            for (slot, value) in sum.iter_mut().zip(moved.iter()) {
                *slot += weight * value;
            }
            total += weight;
        }
        if total <= f32::EPSILON {
            return position;
        }
        [sum[0] / total, sum[1] / total, sum[2] / total]
    }
}

/// The bit pattern of a position, for exact matching.
fn bits(position: [f32; 3]) -> [u32; 3] {
    [
        position[0].to_bits(),
        position[1].to_bits(),
        position[2].to_bits(),
    ]
}

/// The rotation a 3×3 matrix holds, as a quaternion (Shepperd's method, no panic on any input).
#[must_use]
pub fn quaternion_of(m: [[f32; 3]; 3]) -> [f32; 4] {
    let trace = m[0][0] + m[1][1] + m[2][2];
    if trace > 0.0 {
        let s = (trace + 1.0).sqrt() * 2.0;
        [
            (m[2][1] - m[1][2]) / s,
            (m[0][2] - m[2][0]) / s,
            (m[1][0] - m[0][1]) / s,
            0.25 * s,
        ]
    } else if m[0][0] > m[1][1] && m[0][0] > m[2][2] {
        let s = (1.0 + m[0][0] - m[1][1] - m[2][2]).sqrt() * 2.0;
        [
            0.25 * s,
            (m[0][1] + m[1][0]) / s,
            (m[0][2] + m[2][0]) / s,
            (m[2][1] - m[1][2]) / s,
        ]
    } else if m[1][1] > m[2][2] {
        let s = (1.0 + m[1][1] - m[0][0] - m[2][2]).sqrt() * 2.0;
        [
            (m[0][1] + m[1][0]) / s,
            0.25 * s,
            (m[1][2] + m[2][1]) / s,
            (m[0][2] - m[2][0]) / s,
        ]
    } else {
        let s = (1.0 + m[2][2] - m[0][0] - m[1][1]).sqrt() * 2.0;
        [
            (m[0][2] + m[2][0]) / s,
            (m[1][2] + m[2][1]) / s,
            0.25 * s,
            (m[1][0] - m[0][1]) / s,
        ]
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;

    #[test]
    fn the_identity_rotation_reads_back_as_the_identity_quaternion() {
        let q = quaternion_of([[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]]);
        assert_eq!(q, [0.0, 0.0, 0.0, 1.0]);
    }

    #[test]
    fn skinning_with_one_full_weight_is_the_bone_transform() {
        let mut matrix = crate::math::identity();
        matrix[0][3] = 2.0;
        let vertex = SkinVertex {
            weights: [1.0, 0.0, 0.0, 0.0],
            bones: [0, 0, 0, 0],
        };
        let skinned = Pose::skin_position(&[matrix], &vertex, [1.0, 0.0, 0.0]);
        assert_eq!(skinned, [3.0, 0.0, 0.0]);
    }
}
