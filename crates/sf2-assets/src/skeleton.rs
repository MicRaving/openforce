// SPDX-License-Identifier: GPL-3.0-or-later
//! `CSkSkeleton`: the bind pose, the bone tree and the names.
//!
//! `src: 0x004E5140 [decomp]` is the class, `src: 0x004E4D80 [decomp]` the body reader.
//!
//! ```text
//! u32  magic            0x5CE1E704
//! u32  version          2 or 3 in the retail corpus
//! u32  pose_count
//! pose x pose_count:    4 points of { f32 x, f32 y, f32 z, i32 word }
//! u32  bone_count
//! bone x bone_count:    u32 hash, u32 animation_id, string name, u32 child_count, u32 children[]
//! f32  tail[16]         version 3 only: a 4x4 matrix, the identity in every file measured
//! ```
//!
//! # Two index spaces
//!
//! A Gold skeleton carries its bones **twice**, and the two orders differ.
//!
//! * The **pose** array is the tree, in pre-order: pose 0 is the pelvis, then the spine, the arms,
//!   the head, the legs. A pose's *first* word is its **parent pose index** (`-1` for the root) and
//!   its *second* word is the **index of its bone record** — the record that holds the pose's name
//!   and name hash. Every parent index is smaller than its child's, so one forward pass poses the
//!   whole figure.
//! * The **bone record** array is a name table in hash order, not in tree order: record 0 of
//!   `figure_human_guard` is `Fig_head_tskel_a` while pose 0 is the pelvis.
//!
//! Which space each consumer uses, **measured**:
//!
//! * the bind transform of pose *p* is the bone's **world** transform: rotation from the first
//!   three points, position `R * -p3` (`[rtsmuseum]`; the centroid of the vertices the skin gives
//!   to pose *p* sits on that position in every figure this lane checked);
//! * `CSkSkinInfo`'s four bone indices are **pose** indices;
//! * a `.ska` track names its bone by the **name hash** of the bone record
//!   (`0x1FDA5E26` = `Fig_palm_r_tskel_a` in `figure_human_guard_idlewar.ska`);
//! * the `children` list of a bone record is a list of **pose** indices, and it is **incomplete**:
//!   in `figure_human_guard` the neck, the shoulders and the head are missing from their parents'
//!   lists while the parent words hold them (`[rtsmuseum]` reports the same). The parent word is
//!   therefore the authority for the tree, and the child lists are kept as read.
//!
//! The `animation_id` field equals the pose index in every shipped file this lane measured (0 for
//! the pelvis, 1 for the spine base, …), so it is a third name for the same number; it is kept so a
//! reader can check that.
//!
//! **Measured**: 697 skeletons (681 at version 3, 16 at version 2), every one closing exactly.

use crate::cursor::Cursor;
use crate::error::{Error, Result};
use crate::math::{from_rows_translation, transform_direction, Mat4};

/// First word of a skeleton payload.
pub const SKELETON_MAGIC: u32 = 0x5CE1_E704;

/// Bones per payload are bounded generously; the corpus' largest is 103.
const MAX_BONES: u32 = 1024;

/// One pose: four points of three floats and an integer word each.
///
/// The words are, in order: the **parent pose index** (`-1` for the root), the **bone record
/// index**, and two more words whose meaning is open (they are small integers in the hundreds in
/// the shipped files and are preserved).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BindPose {
    /// The three coordinates of each point.
    pub points: [[f32; 3]; 4],
    /// The integer word of each point.
    pub words: [i32; 4],
}

impl BindPose {
    /// The parent pose index, when this pose has one.
    #[must_use]
    pub fn parent(&self) -> Option<usize> {
        usize::try_from(self.words[0]).ok()
    }

    /// The index of this pose's bone record (its name and name hash).
    #[must_use]
    pub fn bone(&self) -> Option<usize> {
        usize::try_from(self.words[1]).ok()
    }

    /// The bind transform: rotation from the first three points, position `R * -p3`
    /// (`[rtsmuseum]`; the vertices a pose owns sit on this point).
    #[must_use]
    pub fn world(&self) -> Mat4 {
        let rows = [self.points[0], self.points[1], self.points[2]];
        let negative = [-self.points[3][0], -self.points[3][1], -self.points[3][2]];
        let rotation = from_rows_translation(&rows, [0.0; 3]);
        let position = transform_direction(&rotation, negative);
        from_rows_translation(&rows, position)
    }
}

/// One bone record: the name, its hash and its (incomplete) child list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Bone {
    /// The name hash: what a `.ska` track addresses the bone by.
    pub hash: u32,
    /// The animation id, which equals the pose index in every shipped file measured.
    pub animation_id: u32,
    /// `Fig_<part>_tskel_a` in every shipped figure.
    pub name: String,
    /// Child **pose** indices as the file lists them; incomplete (see the module documentation).
    pub children: Vec<u32>,
}

/// A whole `CSkSkeleton` payload.
#[derive(Debug, Clone, PartialEq)]
pub struct Skeleton {
    /// The marker, always [`SKELETON_MAGIC`].
    pub magic: u32,
    /// The body version, 2 or 3 in the corpus.
    pub version: u32,
    /// The tree, in pre-order.
    pub poses: Vec<BindPose>,
    /// The name table, in hash order.
    pub bones: Vec<Bone>,
    /// The 16 floats of a version-3 tail: the identity matrix in every file measured; its meaning
    /// is open and it is preserved.
    pub tail: Vec<f32>,
}

impl Skeleton {
    /// Read a `CSkSkeleton` payload.
    pub fn read(c: &mut Cursor<'_>) -> Result<Self> {
        let magic = c.u32()?;
        if magic != SKELETON_MAGIC {
            return Err(Error::Marker {
                what: "CSkSkeleton",
                at: 0,
                expected: SKELETON_MAGIC,
                found: magic,
            });
        }
        let version = c.u32()?;
        if version != 2 && version != 3 {
            // Version 1 reads its matrices from a global table (`src: 0x004E4D80 [decomp]`); no
            // shipped file uses it.
            return Err(Error::Unsupported {
                what: "CSkSkeleton version",
                value: version,
            });
        }

        let pose_count = c.count(64)?;
        if pose_count as u32 > MAX_BONES {
            return Err(Error::Count {
                what: "CSkSkeleton poses",
                value: pose_count as u32,
                limit: MAX_BONES,
            });
        }
        let mut poses = Vec::with_capacity(pose_count);
        for _ in 0..pose_count {
            let mut points = [[0.0f32; 3]; 4];
            let mut words = [0i32; 4];
            for (point, word) in points.iter_mut().zip(words.iter_mut()) {
                *point = [c.f32()?, c.f32()?, c.f32()?];
                *word = c.i32()?;
            }
            poses.push(BindPose { points, words });
        }

        let bone_count = c.count(8)?;
        if bone_count as u32 > MAX_BONES {
            return Err(Error::Count {
                what: "CSkSkeleton bones",
                value: bone_count as u32,
                limit: MAX_BONES,
            });
        }
        let mut bones = Vec::with_capacity(bone_count);
        for _ in 0..bone_count {
            let hash = c.u32()?;
            let animation_id = c.u32()?;
            let name = c.string()?;
            let child_count = c.count(4)?;
            let mut children = Vec::with_capacity(child_count);
            for _ in 0..child_count {
                children.push(c.u32()?);
            }
            bones.push(Bone {
                hash,
                animation_id,
                name,
                children,
            });
        }

        let tail = if version >= 3 {
            c.f32s(16)?
        } else {
            Vec::new()
        };

        Ok(Self {
            magic,
            version,
            poses,
            bones,
            tail,
        })
    }

    /// How many poses (and bones) the skeleton has.
    #[must_use]
    pub fn len(&self) -> usize {
        self.poses.len()
    }

    /// Whether the skeleton has no poses at all.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.poses.is_empty()
    }

    /// The bone record of a pose.
    #[must_use]
    pub fn bone_of_pose(&self, pose: usize) -> Option<&Bone> {
        let index = self.poses.get(pose)?.bone()?;
        self.bones.get(index)
    }

    /// A pose's name, when its bone record is present.
    #[must_use]
    pub fn name_of_pose(&self, pose: usize) -> Option<&str> {
        self.bone_of_pose(pose).map(|bone| bone.name.as_str())
    }

    /// A pose's name hash, which is what a `.ska` track references.
    #[must_use]
    pub fn hash_of_pose(&self, pose: usize) -> Option<u32> {
        self.bone_of_pose(pose).map(|bone| bone.hash)
    }

    /// The pose a name hash belongs to.
    #[must_use]
    pub fn pose_of_hash(&self, hash: u32) -> Option<usize> {
        (0..self.poses.len()).find(|pose| self.hash_of_pose(*pose) == Some(hash))
    }

    /// The pose with a `Fig_…` name.
    #[must_use]
    pub fn pose_by_name(&self, name: &str) -> Option<usize> {
        (0..self.poses.len()).find(|pose| self.name_of_pose(*pose) == Some(name))
    }

    /// The parent pose of a pose.
    #[must_use]
    pub fn parent_of_pose(&self, pose: usize) -> Option<usize> {
        self.poses.get(pose)?.parent()
    }

    /// The bind transform of a pose in world space.
    #[must_use]
    pub fn bind_world(&self, pose: usize) -> Option<Mat4> {
        self.poses.get(pose).map(BindPose::world)
    }

    /// The bind transform of a pose relative to its parent.
    #[must_use]
    pub fn bind_local(&self, pose: usize) -> Option<Mat4> {
        let world = self.bind_world(pose)?;
        match self.parent_of_pose(pose) {
            Some(parent) => {
                let parent = self.bind_world(parent)?;
                Some(crate::math::mul(
                    &crate::math::inverse_rigid(&parent),
                    &world,
                ))
            }
            None => Some(world),
        }
    }

    /// Whether every pose's parent index is smaller than the pose's own, which is what lets one
    /// forward pass build the world transforms.
    #[must_use]
    pub fn parents_precede_children(&self) -> bool {
        self.poses
            .iter()
            .enumerate()
            .all(|(pose, bind)| bind.parent().is_none_or(|parent| parent < pose))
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

    fn pose(parent: i32, bone: i32, position: [f32; 3]) -> BindPose {
        BindPose {
            points: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], position],
            words: [parent, bone, 0, 0],
        }
    }

    #[test]
    fn the_first_word_is_the_parent_and_the_second_the_bone_record() {
        let bind = pose(-1, 7, [0.0, -1.0, 0.0]);
        assert_eq!(bind.parent(), None);
        assert_eq!(bind.bone(), Some(7));
        let bind = pose(3, 11, [0.0; 3]);
        assert_eq!(bind.parent(), Some(3));
        assert_eq!(bind.bone(), Some(11));
    }

    #[test]
    fn the_bind_position_is_rotation_times_minus_the_fourth_point() {
        let world = pose(-1, 0, [0.0, -1.0, 0.0]).world();
        assert_eq!([world[0][3], world[1][3], world[2][3]], [0.0, 1.0, 0.0]);
    }

    #[test]
    fn poses_and_bone_records_are_two_orders() {
        // Pose 0 is the root; its bone record is number 2, so the name comes from there.
        let skeleton = Skeleton {
            magic: SKELETON_MAGIC,
            version: 2,
            poses: vec![pose(-1, 2, [0.0, -1.0, 0.0]), pose(0, 0, [0.0, -0.5, 0.0])],
            bones: vec![
                Bone {
                    hash: 0xAAAA_AAAA,
                    animation_id: 1,
                    name: "child".to_string(),
                    children: Vec::new(),
                },
                Bone {
                    hash: 0xBBBB_BBBB,
                    animation_id: 9,
                    name: "unused".to_string(),
                    children: Vec::new(),
                },
                Bone {
                    hash: 0xCCCC_CCCC,
                    animation_id: 0,
                    name: "root".to_string(),
                    children: vec![1],
                },
            ],
            tail: Vec::new(),
        };
        assert_eq!(skeleton.name_of_pose(0), Some("root"));
        assert_eq!(skeleton.name_of_pose(1), Some("child"));
        assert_eq!(skeleton.hash_of_pose(0), Some(0xCCCC_CCCC));
        assert_eq!(skeleton.pose_of_hash(0xAAAA_AAAA), Some(1));
        assert_eq!(skeleton.pose_by_name("child"), Some(1));
        assert_eq!(skeleton.parent_of_pose(1), Some(0));
        assert!(skeleton.parents_precede_children());
    }
}
