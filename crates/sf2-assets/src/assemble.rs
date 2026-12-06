// SPDX-License-Identifier: GPL-3.0-or-later
//! Assembling a unit or hero out of its parts: the body plus the rigid pieces the database hangs
//! on the body's attachment slots.
//!
//! A unit is a **body** (a skinned figure on slot 5) plus parts that are drawn rigidly on one of
//! the body animation set's attachment slots, plus effect records (`[rtsmuseum]`, checked against
//! `GameData.cff` chunk `0x232E` = 9006 in this crate's assembly test). A hero is a **look**
//! (chunk `0x2335` = 9013: an animation figure, a head on slot 6 and hair on slot 12) plus the
//! equipment items it starts with (chunk `0x2359` = 9049; the items themselves live in `0x2329`
//! and `0x2346`).
//!
//! This module is database-free on purpose: the reader in `sf2-data` (layer 2) turns a record into
//! [`UnitParts`], and this layer turns that into bones and meshes. The slot → bone step needs the
//! body's `.ams` and its skeleton, which is what [`Assembly::resolve`] does.
//!
//! # Slot numbers
//!
//! The database writes a `u16` slot per part. `[rtsmuseum]` names the ones the shipped units use
//! (slot 5 is the body; 7/8 the hands, 9 the head, 10 the shield, 14/15 the shoulder pads, 29/31 the
//! right arm, 16 a projectile and 24 a dead catapult); the rest are carried as their number and
//! reported as unknown rather than guessed.

use std::collections::BTreeMap;

use crate::ams::AnimSet;
use crate::figure::Figure;
use crate::math::{identity, Mat4};
use crate::skeleton::Skeleton;

/// The slot a body model sits on.
pub const SLOT_BODY: u16 = 5;

/// The slot names `[rtsmuseum]` gives, as attachment names the `.ams` uses.
#[must_use]
pub fn slot_name(slot: u16) -> Option<&'static str> {
    Some(match slot {
        7 => "LeftHand",
        8 => "RightHand",
        9 => "Head",
        10 => "Shield",
        14 => "RightShoulder",
        15 => "LeftShoulder",
        29 => "UpperArmRight",
        31 => "LowerArmRight",
        _ => return None,
    })
}

/// Whether a slot holds an effect record rather than a model (`[rtsmuseum]`: 5 permanent, 16
/// weapon/projectile, 52 hit, 53 death). Slot 5 doubles as the body slot, so a slot-5 entry is an
/// effect only when its path points into `gfx/effects`.
#[must_use]
pub fn is_effect_slot(slot: u16) -> bool {
    matches!(slot, 16 | 52 | 53)
}

/// One model the database hangs on the body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PartRef {
    /// The database's slot number.
    pub slot: u16,
    /// The model path without extension, e.g. `base/gfx/figures/fraction_1/figure_human_guard`.
    pub model: String,
}

/// One effect record the database attaches to the unit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectRef {
    /// The database's kind word (the same `u16` as a part's slot).
    pub kind: u16,
    /// The effect XML path.
    pub path: String,
}

/// What the database says a unit is made of.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct UnitParts {
    /// The unit id.
    pub id: u32,
    /// The display name, as the database spells it.
    pub name: String,
    /// The slot-5 body model, when the unit has one.
    pub body: Option<String>,
    /// Every other model, in database order.
    pub parts: Vec<PartRef>,
    /// The effect records.
    pub effects: Vec<EffectRef>,
}

impl UnitParts {
    /// The animation set that goes with the body: the body model's own `.ams` (`[rtsmuseum]`: "the
    /// head's figure names the animation set: usually the body itself").
    #[must_use]
    pub fn animation_set(&self) -> Option<String> {
        self.body.as_ref().map(|body| format!("{body}.ams"))
    }

    /// Split a scan of `(slot, path)` pairs into a body, parts and effects, given the unit's id and
    /// name. A path into `gfx/effects` is an effect, everything else a model.
    #[must_use]
    pub fn from_parts(
        id: u32,
        name: String,
        pairs: impl IntoIterator<Item = (u16, String)>,
    ) -> Self {
        let mut out = Self {
            id,
            name,
            ..Self::default()
        };
        for (slot, path) in pairs {
            if path.contains("gfx/effects") || path.contains("gfx\\effects") {
                out.effects.push(EffectRef { kind: slot, path });
            } else if slot == SLOT_BODY && out.body.is_none() {
                out.body = Some(path);
            } else {
                out.parts.push(PartRef { slot, model: path });
            }
        }
        out
    }

    /// The parts that sit on an attachment slot (everything but the body).
    pub fn attachments(&self) -> impl Iterator<Item = &PartRef> + '_ {
        self.parts.iter()
    }
}

/// One resolved part: which model, which bone of the body's skeleton, and where on it.
#[derive(Debug, Clone, PartialEq)]
pub struct ResolvedPart {
    /// The database slot.
    pub slot: u16,
    /// The `.ams` slot name, when the number is one `[rtsmuseum]` names.
    pub slot_name: Option<&'static str>,
    /// The model path without extension.
    pub model: String,
    /// The bone the part is drawn at, when the slot names one.
    pub bone: Option<String>,
    /// The bone's index in the body's skeleton.
    pub bone_index: Option<usize>,
    /// The offset the `.ams` link carries, if any.
    pub offset: [f32; 3],
}

/// A unit's models resolved against its body's animation set.
#[derive(Debug, Clone, PartialEq)]
pub struct Assembly {
    /// The unit.
    pub unit: UnitParts,
    /// The body model, when there is one.
    pub body: Option<String>,
    /// The animation set path, when there is a body.
    pub animation_set: Option<String>,
    /// The resolved attachments.
    pub parts: Vec<ResolvedPart>,
    /// Attachments whose slot the `.ams` does not carry, by slot number.
    pub missing_slots: Vec<u16>,
}

/// Why an assembly could not be resolved.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AssemblyError {
    /// The unit has no slot-5 body, so nothing can be hung on it.
    NoBody,
    /// The body's animation set could not be read.
    NoAnimationSet(String),
}

impl Assembly {
    /// Resolve the parts of `unit` against its body's animation set.
    ///
    /// `set` is the body's `AnimSet`; when the body has no `.ams` the caller passes `None` and every
    /// resolved part carries no bone.
    #[must_use]
    pub fn resolve(unit: UnitParts, set: Option<&AnimSet>) -> Self {
        let body = unit.body.clone();
        let animation_set = unit.animation_set();
        let mut parts = Vec::new();
        let mut missing_slots = Vec::new();
        for part in &unit.parts {
            let name = slot_name(part.slot);
            let (bone, offset) = match (name, set) {
                (Some(name), Some(set)) => match set.slot(name) {
                    Some(slot) => (
                        slot.bone.clone(),
                        [
                            offset_of(slot, "xOffset", "x"),
                            offset_of(slot, "yOffset", "y"),
                            offset_of(slot, "zOffset", "z"),
                        ],
                    ),
                    None => {
                        missing_slots.push(part.slot);
                        (None, [0.0; 3])
                    }
                },
                _ => {
                    if name.is_none() {
                        missing_slots.push(part.slot);
                    }
                    (None, [0.0; 3])
                }
            };
            parts.push(ResolvedPart {
                slot: part.slot,
                slot_name: name,
                model: part.model.clone(),
                bone,
                bone_index: None,
                offset,
            });
        }
        Self {
            unit,
            body,
            animation_set,
            parts,
            missing_slots,
        }
    }

    /// Fill in each part's bone index from a skeleton (the body's), and return the ones whose bone
    /// the skeleton does not carry.
    pub fn bind_bones(&mut self, skeleton: &Skeleton) -> Vec<String> {
        let mut missing = Vec::new();
        for part in &mut self.parts {
            let Some(bone) = &part.bone else { continue };
            match skeleton.pose_by_name(bone) {
                Some(index) => part.bone_index = Some(index),
                None => {
                    part.bone_index = None;
                    missing.push(bone.clone());
                }
            }
        }
        missing
    }

    /// The matrix a part is drawn with, given the body's per-pose world matrices.
    ///
    /// `bones` is either the bind pose ([`Figure::bind_world`]) or one pose's world matrices
    /// ([`crate::figure::Pose::bones`]). A rigid part's own geometry lives **in its bone's local
    /// space** — measured on `weapon_human_guard_sword`: its vertices span z -1.04 … 0.14 around a
    /// 0.2-unit origin, so the blade runs along the bone's local -z from the grip, and multiplying
    /// by the bone's *world* matrix puts it in the right hand while multiplying by the inverse
    /// does not. The placement is therefore the bone's world matrix (bind world in the bind pose,
    /// posed world in an animation) plus the `.ams` link's offset, which is given in the bone's
    /// frame.
    ///
    /// This is **not** the skinning matrix `world_pose * inverse_bind`: that one maps *figure*
    /// space vertices, and would apply the bind transform twice to a bone-local part.
    ///
    /// The `.ams` link's offset is a point in the **bone's** frame, so it is rotated by the bone
    /// before it is added: `bone_world * translate(offset)`, not `bone_world` with the offset added
    /// to the translation column (which would place it in figure space).
    #[must_use]
    pub fn part_matrix(&self, part: &ResolvedPart, bones: &[Mat4]) -> Mat4 {
        let mut m = match part.bone_index.and_then(|index| bones.get(index)) {
            Some(bone) => *bone,
            None => identity(),
        };
        let moved = crate::math::transform_direction(&m, part.offset);
        m[0][3] += moved[0];
        m[1][3] += moved[1];
        m[2][3] += moved[2];
        m
    }

    /// The matrix a part is drawn with in the body's **bind** pose.
    #[must_use]
    pub fn part_bind_matrix(&self, part: &ResolvedPart, skeleton: &Skeleton) -> Mat4 {
        self.part_matrix(part, &bind_matrices(skeleton))
    }

    /// Attachment slots by number, for a report.
    #[must_use]
    pub fn slots(&self) -> BTreeMap<u16, Vec<&str>> {
        let mut out: BTreeMap<u16, Vec<&str>> = BTreeMap::new();
        for part in &self.parts {
            out.entry(part.slot).or_default().push(&part.model);
        }
        out
    }
}

fn offset_of(slot: &crate::ams::Slot, long: &str, short: &str) -> f32 {
    slot.offsets
        .iter()
        .find(|(name, _)| name.eq_ignore_ascii_case(long) || name.eq_ignore_ascii_case(short))
        .map(|(_, value)| *value)
        .unwrap_or(0.0)
}

/// The bind world matrix of every pose of a skeleton.
#[must_use]
pub fn bind_matrices(skeleton: &Skeleton) -> Vec<Mat4> {
    (0..skeleton.len())
        .filter_map(|pose| skeleton.bind_world(pose))
        .collect()
}

/// A figure with its rigid parts: the drawn meshes, each with the transform it hangs at.
#[derive(Debug, Clone, PartialEq)]
pub struct AssembledFigure {
    /// The body, when it loaded.
    pub body: Option<Figure>,
    /// The rigid parts with their transforms.
    pub parts: Vec<(String, Figure, Mat4)>,
    /// Models that were listed but could not be loaded, with the reason.
    pub failed: Vec<(String, String)>,
}

impl AssembledFigure {
    /// Total vertices over the body and the parts.
    #[must_use]
    pub fn vertex_count(&self) -> usize {
        let body = self.body.as_ref().map_or(0, figure_vertices);
        body + self
            .parts
            .iter()
            .map(|(_, f, _)| figure_vertices(f))
            .sum::<usize>()
    }
}

fn figure_vertices(figure: &Figure) -> usize {
    figure
        .mesh_file
        .meshes
        .iter()
        .map(|m| m.vertex_count as usize)
        .sum()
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
    fn a_body_goes_to_the_body_slot_and_effects_are_split_off() {
        let unit = UnitParts::from_parts(
            69,
            "Realm Craftsman".to_string(),
            [
                (
                    5,
                    "base/gfx/figures/fraction_1/figure_human_worker".to_string(),
                ),
                (
                    8,
                    "base/gfx/figures/fraction_1/weapon_human_worker_hammer".to_string(),
                ),
                (52, "base/gfx/effects/Effect_SkeletonHit.xml".to_string()),
            ],
        );
        assert_eq!(
            unit.body.as_deref(),
            Some("base/gfx/figures/fraction_1/figure_human_worker")
        );
        assert_eq!(unit.parts.len(), 1);
        assert_eq!(unit.parts[0].slot, 8);
        assert_eq!(unit.effects.len(), 1);
        assert_eq!(unit.effects[0].kind, 52);
        assert_eq!(
            unit.animation_set().as_deref(),
            Some("base/gfx/figures/fraction_1/figure_human_worker.ams")
        );
    }

    #[test]
    fn the_named_slots_are_the_ones_the_notes_give() {
        assert_eq!(slot_name(SLOT_BODY), None, "the body is not an attachment");
        assert_eq!(slot_name(8), Some("RightHand"));
        assert_eq!(slot_name(10), Some("Shield"));
        assert_eq!(slot_name(6), None);
        assert!(is_effect_slot(52));
        assert!(!is_effect_slot(8));
    }

    #[test]
    fn an_unknown_slot_is_reported_not_guessed() {
        let unit =
            UnitParts::from_parts(1, String::new(), [(36, "base/gfx/figures/x".to_string())]);
        let assembly = Assembly::resolve(unit, None);
        assert_eq!(assembly.parts.len(), 1);
        assert_eq!(assembly.parts[0].slot_name, None);
        assert_eq!(assembly.parts[0].bone, None);
        assert_eq!(assembly.missing_slots, vec![36]);
    }

    #[test]
    fn a_part_follows_its_bone_and_the_offset_is_in_the_bone_frame() {
        // Pose 1 sits at (1, 0, 0); a part on it with offset (0.5, 0, 0) must land at the bone plus
        // the *rotated* offset, which is what "the offset is in the bone's frame" means.
        let skeleton = crate::skeleton::Skeleton {
            magic: crate::skeleton::SKELETON_MAGIC,
            version: 2,
            poses: vec![
                crate::skeleton::BindPose {
                    points: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0], [0.0; 3]],
                    words: [-1, 0, 0, 0],
                },
                crate::skeleton::BindPose {
                    points: [
                        [1.0, 0.0, 0.0],
                        [0.0, 1.0, 0.0],
                        [0.0, 0.0, 1.0],
                        [-1.0, 0.0, 0.0],
                    ],
                    words: [0, 1, 0, 0],
                },
            ],
            bones: vec![
                crate::skeleton::Bone {
                    hash: 1,
                    animation_id: 0,
                    name: "root".to_string(),
                    children: vec![1],
                },
                crate::skeleton::Bone {
                    hash: 2,
                    animation_id: 1,
                    name: "hand".to_string(),
                    children: Vec::new(),
                },
            ],
            tail: Vec::new(),
        };
        let unit = UnitParts::from_parts(
            1,
            String::new(),
            [
                (5, "base/gfx/figures/body".to_string()),
                (8, "base/gfx/figures/weapon".to_string()),
            ],
        );
        let mut assembly = Assembly::resolve(unit, None);
        // No `.ams` here, so give the part its bone by hand.
        if let Some(part) = assembly.parts.first_mut() {
            part.bone = Some("hand".to_string());
            part.offset = [0.5, 0.0, 0.0];
        }
        let _ = assembly.bind_bones(&skeleton);
        let part = assembly.parts.first().expect("one part");
        assert_eq!(part.bone_index, Some(1));

        let bind = assembly.part_bind_matrix(part, &skeleton);
        assert!((bind[0][3] - 1.5).abs() < 1e-6, "{bind:?}");
        assert!(bind[1][3].abs() < 1e-6, "{bind:?}");

        // A pose that turns the bone 90° about y and lifts it to y = 2: the offset turns with it.
        let mut turn = crate::math::identity();
        turn[1][3] = 2.0;
        let rotation = [[0.0, 0.0, 1.0], [0.0, 1.0, 0.0], [-1.0, 0.0, 0.0]];
        for (row, values) in rotation.iter().enumerate() {
            for (column, value) in values.iter().enumerate() {
                turn[row][column] = *value;
            }
        }
        let posed = assembly.part_matrix(part, &[crate::math::identity(), turn]);
        // (0.5, 0, 0) turned by 90° about y is (0, 0, -0.5).
        assert!(posed[0][3].abs() < 1e-6, "{posed:?}");
        assert!((posed[1][3] - 2.0).abs() < 1e-6, "{posed:?}");
        assert!((posed[2][3] + 0.5).abs() < 1e-6, "{posed:?}");
    }
}
