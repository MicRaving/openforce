// SPDX-License-Identifier: GPL-3.0-or-later
//! The **scene clip** — a `.bob` that spans more than one skeleton.
//!
//! `docs/FORMATS.md` §9 binds a `.bob` to a `.bor` by count and by nothing else: a `.bob`
//! carries no bone name, no bone id and no parent link, so a track's only identity is its
//! position in the file. Five of the corpus's 36 same-stem pairs have **more** tracks than
//! their skeleton has bones. This module measures what those five are, and it measures the
//! 1,629 clips that have no same-stem skeleton at all.
//!
//! # What a scene clip is
//!
//! A scene clip is the animation of a *scene*: a building plus the machines standing in it, a
//! figure plus its weapon. Its track list is the **merged bone list of the models it spans**:
//! one track per scene bone. Two bones of two different models that carry the same reference
//! pose are one scene bone — an *attachment* — and share a track. Measured over the corpus's
//! five refused clips, the arithmetic closes for **5/5**:
//!
//! ```text
//! tracks = bones(model A) + bones(model B) - attachment merges
//! ```
//!
//! with 2, 2, 2, 1 and 1 attachment merges. The merges are the models' roots that carry the
//! same reference pose; a reference-pose class with three or more bones is never merged.
//!
//! # What is **not** recoverable
//!
//! The **split point** is not. The tracks of a scene clip *interleave* — the base model's bones
//! and the sibling's are not two contiguous blocks — and nothing in the file says where one
//! model ends and the other begins:
//!
//! * a `.bob` has no name, no id and no hierarchy (see [`crate::bob`]);
//! * the rest poses are not unique: the saw's four `anim` bones and the ramp's ten `anim` bones
//!   share one reference pose, so even the *set* membership inside a pose class is a choice
//!   among 4! or 10! assignments;
//! * an animated bone's first key is its pose at time zero, which is not its reference pose, so
//!   the pose test cannot see it at all.
//!
//! So the loader's answer stays what Wave AE measured: **ordinal where the counts agree, a
//! refusal by name where they do not**. This module adds the *characterisation* of the refusal
//! (which sibling it spans, how the arithmetic closes, how the tracks interleave) without
//! claiming a binding the data does not support.

use serde::Serialize;

use crate::bob::{BobDocument, BobTrack};
use crate::bor::{BorBone, BorDocument, NO_PARENT};

/// The tolerance two reference poses are compared with.
///
/// The corpus is the evidence: the `.bor` writes its poses with six decimals and the `.bob`
/// stores them as `f32`, so the two disagree by about `1e-7`; the tolerance is loose enough to
/// cover that and tight enough to separate the poses that a scene clip distinguishes.
pub const POSE_TOLERANCE: f32 = 2e-3;

/// A reference pose, in the terms both formats speak.
#[derive(Clone, Copy, Debug, PartialEq, Serialize)]
pub struct RestPose {
    /// The reference position.
    pub position: [f32; 3],
    /// The rotation as `(real, ix, iy, iz)` — the component order the `.bob` stores it in.
    pub rotation: [f32; 4],
}

impl RestPose {
    /// The pose a bone's `[SV0]` record carries.
    pub fn of_bone(bone: &BorBone) -> Option<RestPose> {
        let reference = bone.reference.as_ref()?;
        Some(RestPose {
            position: reference.position,
            rotation: [
                reference.rotation_real,
                reference.rotation_imaginary[0],
                reference.rotation_imaginary[1],
                reference.rotation_imaginary[2],
            ],
        })
    }

    /// The pose a track's **first** key carries: the clip's pose of that bone at time zero.
    ///
    /// For a bone the scene does not move, this is the bone's reference pose; for an animated
    /// bone it is the animated pose, which is why a scene clip's animated bones cannot be
    /// recognised by pose.
    pub fn of_track(track: &BobTrack) -> Option<RestPose> {
        let position = track.positions.first()?;
        let rotation = track.rotations.first()?;
        Some(RestPose {
            position: position.value,
            rotation: rotation.value,
        })
    }

    /// Are the two poses the same pose, within `tolerance`?
    pub fn matches(&self, other: &RestPose, tolerance: f32) -> bool {
        self.position
            .iter()
            .zip(other.position.iter())
            .all(|(a, b)| (a - b).abs() <= tolerance)
            && self
                .rotation
                .iter()
                .zip(other.rotation.iter())
                .all(|(a, b)| (a - b).abs() <= tolerance)
    }
}

/// What a skeleton contributes to the scene-clip arithmetic: its bones' reference poses, which
/// of them are roots, and how many there are.
///
/// The summary is deliberately not the [`BorDocument`]: the census keeps one summary per
/// skeleton (61,017 poses over the corpus) instead of 1,044 parsed DES trees. It carries the
/// **bone names** as well, because the names — not the reference poses — say which *skeleton*
/// a file carries (see [`crate::skeleton`]).
#[derive(Clone, Debug, Serialize)]
pub struct SkeletonSummary {
    /// The skeleton's file stem.
    pub stem: String,
    /// Its bone count.
    pub bones: usize,
    /// Its root count.
    pub roots: usize,
    /// The bones' reference poses, in file order; `None` where the bone has no `[SV0]`.
    pub poses: Vec<Option<RestPose>>,
    /// Which bones are roots (`F = -1`).
    pub is_root: Vec<bool>,
    /// The bone names, in file order — the skeleton's own labels.
    pub names: Vec<String>,
}

impl SkeletonSummary {
    /// Summarise a parsed skeleton.
    pub fn of(stem: &str, document: &BorDocument) -> SkeletonSummary {
        let bones = document.bones();
        let roots = document.forest().map(|f| f.root_count()).unwrap_or(0);
        SkeletonSummary {
            stem: stem.to_string(),
            bones: bones.len(),
            roots,
            poses: bones.iter().map(RestPose::of_bone).collect(),
            is_root: bones.iter().map(|b| b.f == Some(NO_PARENT)).collect(),
            names: bones.iter().map(|b| b.name.clone()).collect(),
        }
    }

    /// A summary built by hand — the negative control's seed.
    ///
    /// The bone names are the **neutral** ones every rig of that size has (`bone0`, `bone1`,
    /// …), so two hand-built skeletons of the same size carry the *same skeleton*: a seeded
    /// skeleton has no bones of its own. Use [`SkeletonSummary::from_parts_named`] to give it
    /// some.
    pub fn from_parts(
        stem: &str,
        poses: Vec<Option<RestPose>>,
        is_root: Vec<bool>,
    ) -> SkeletonSummary {
        let names = (0..poses.len())
            .map(|index| format!("bone{index}"))
            .collect();
        SkeletonSummary::from_parts_named(stem, poses, is_root, names)
    }

    /// A summary built by hand, with the bone names given.
    pub fn from_parts_named(
        stem: &str,
        poses: Vec<Option<RestPose>>,
        is_root: Vec<bool>,
        names: Vec<String>,
    ) -> SkeletonSummary {
        let roots = is_root.iter().filter(|r| **r).count();
        SkeletonSummary {
            stem: stem.to_string(),
            bones: poses.len(),
            roots,
            poses,
            is_root,
            names,
        }
    }
}

/// Who a track belongs to.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub enum TrackOwner {
    /// Only this member's bones reproduce the track's first key.
    Member(usize),
    /// Two or more members' bones reproduce it: an attachment point of the scene.
    Shared,
    /// No member's bone reproduces it: the scene holds a model that is not in the corpus.
    Unmatched,
}

/// One maximal run of consecutive tracks with the same owner.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct OwnershipRun {
    /// Who the run's tracks belong to.
    pub owner: TrackOwner,
    /// How many tracks the run holds.
    pub tracks: usize,
}

/// One skeleton of a scene clip.
#[derive(Clone, Debug, Serialize)]
pub struct SceneClipMember {
    /// The skeleton's file stem.
    pub skeleton: String,
    /// Its bone count.
    pub bones: usize,
    /// Its root count.
    pub roots: usize,
    /// The tracks whose first key reproduces one of its bones and no other member's.
    pub tracks_only_here: usize,
    /// The tracks whose first key reproduces one of its bones — the shared ones included.
    pub tracks_here: usize,
    /// How many of its bones some track reproduces.
    pub bones_reproduced: usize,
}

/// The measured composition of a clip over the skeletons it spans.
#[derive(Clone, Debug, Serialize)]
pub struct SceneClipDiagnosis {
    /// The clip's stem.
    pub clip: String,
    /// The clip's track count.
    pub tracks: usize,
    /// The skeletons the clip is measured against.
    pub members: Vec<SceneClipMember>,
    /// The reference-pose classes that hold exactly one bone of two different members: the
    /// models' attachment points, where the scene merges two bones into one track.
    pub attachment_merges: usize,
    /// `bones(members) - attachment_merges` — the track count the rule predicts.
    pub predicted_tracks: usize,
    /// The tracks whose first key reproduces no member's reference pose.
    pub tracks_outside_members: usize,
    /// The members' bones that no track reproduces.
    pub bones_not_reproduced: usize,
    /// The ownership runs, in track order.
    pub runs: Vec<OwnershipRun>,
}

impl SceneClipDiagnosis {
    /// One member of the scene, by index: `0` is the base, `1` the sibling.
    pub fn member(&self, index: usize) -> Option<&SceneClipMember> {
        self.members.get(index)
    }

    /// Does the arithmetic close — is the observed track count the one the rule predicts?
    pub fn arithmetic_closes(&self) -> bool {
        self.predicted_tracks == self.tracks
    }

    /// Is the clip's track list two contiguous blocks — one per model?
    ///
    /// It is **not**, for any of the corpus's five scene clips: the tracks of the two models
    /// interleave, so there is no split point to recover.
    pub fn split_is_contiguous(&self) -> bool {
        let mut previous: Option<usize> = None;
        let mut changes = 0usize;
        for run in &self.runs {
            let TrackOwner::Member(member) = run.owner else {
                continue;
            };
            if let Some(last) = previous {
                if last != member {
                    changes = changes.saturating_add(1);
                }
            }
            previous = Some(member);
        }
        changes <= 1
    }

    /// How many times the ownership changes between two members — the number of times the
    /// clip switches model. A contiguous split would be 1.
    pub fn model_switches(&self) -> usize {
        let mut previous: Option<usize> = None;
        let mut changes = 0usize;
        for run in &self.runs {
            let TrackOwner::Member(member) = run.owner else {
                continue;
            };
            if let Some(last) = previous {
                if last != member {
                    changes = changes.saturating_add(1);
                }
            }
            previous = Some(member);
        }
        changes
    }

    /// The composition, worded for a load report.
    pub fn summary(&self) -> String {
        let members: Vec<String> = self
            .members
            .iter()
            .map(|m| format!("{} ({} bones)", m.skeleton, m.bones))
            .collect();
        let bones: usize = self.members.iter().map(|m| m.bones).sum();
        let merges = if self.attachment_merges == 1 {
            "1 attachment merge".to_string()
        } else {
            format!("{} attachment merges", self.attachment_merges)
        };
        format!(
            "the clip is a scene clip over {}: {tracks} tracks against {bones} bones over {} \
             models, {merges}, {predicted} predicted against {observed} observed",
            members.join(" and "),
            self.members.len(),
            tracks = self.tracks,
            predicted = self.predicted_tracks,
            observed = self.tracks,
        )
    }
}

/// The reference-pose classes of two skeletons' bones, in one pass.
///
/// A class is the set of bones that carry the same reference pose. The class's representative
/// is the first bone's pose.
fn pose_classes(members: &[&SkeletonSummary]) -> Vec<(RestPose, Vec<(usize, usize)>)> {
    let mut classes: Vec<(RestPose, Vec<(usize, usize)>)> = Vec::new();
    for (m, member) in members.iter().enumerate() {
        for (b, pose) in member.poses.iter().enumerate() {
            let Some(pose) = pose else { continue };
            match classes
                .iter_mut()
                .find(|(representative, _)| representative.matches(pose, POSE_TOLERANCE))
            {
                Some((_, holders)) => holders.push((m, b)),
                None => classes.push((*pose, vec![(m, b)])),
            }
        }
    }
    classes
}

/// A skeleton's reference-pose classes, prepared once for a search over many candidates.
///
/// The census searches every shipped skeleton for the scene a refused clip spans, so the base
/// skeleton's classes are built once and reused; each candidate is then classified against
/// them.
#[derive(Clone, Debug)]
pub struct PoseClasses {
    classes: Vec<(RestPose, Vec<(usize, usize)>)>,
}

impl PoseClasses {
    /// The classes of one skeleton's bones; the bones are member `0`.
    pub fn of_base(base: &SkeletonSummary) -> PoseClasses {
        let members = [base];
        PoseClasses {
            classes: pose_classes(&members),
        }
    }

    /// The number of **attachment merges** between the prepared base and this sibling.
    ///
    /// A merge is a reference-pose class that holds exactly one bone of the base and one bone
    /// of the sibling: the scene merges those two bones into one track, so the scene's track
    /// count is `bones(base) + bones(sibling) - merges`. A class with three or more bones is
    /// never merged — the corpus's five scene clips all say so.
    pub fn merges_with(&self, sibling: &SkeletonSummary) -> usize {
        // The sibling's bones, assigned to the base's classes (first match wins), and how many
        // land in each.
        let mut per_class = vec![0usize; self.classes.len()];
        for pose in sibling.poses.iter().flatten() {
            if let Some(index) = self
                .classes
                .iter()
                .position(|(representative, _)| representative.matches(pose, POSE_TOLERANCE))
            {
                if let Some(slot) = per_class.get_mut(index) {
                    *slot = slot.saturating_add(1);
                }
            }
        }
        // A base class that holds one bone, and exactly one sibling bone, is an attachment.
        let mut merges = 0usize;
        for (index, (_, holders)) in self.classes.iter().enumerate() {
            if holders.len() == 1 && per_class.get(index).copied() == Some(1) {
                merges = merges.saturating_add(1);
            }
        }
        merges
    }
}

/// The number of **attachment merges** between two skeletons.
///
/// A merge is a reference-pose class that holds exactly one bone of one skeleton and one bone
/// of the other: the scene merges those two bones into one track, so the scene's track count
/// is `bones(a) + bones(b) - merges`. A class with three or more bones is never merged — the
/// corpus's five scene clips all say so.
pub fn attachment_merges(base: &SkeletonSummary, sibling: &SkeletonSummary) -> usize {
    PoseClasses::of_base(base).merges_with(sibling)
}

/// Measure a clip against the skeletons it may span.
///
/// The measurement is entirely in the data: a track's **first** key is compared with every
/// candidate bone's reference pose, and the clip's ownership runs say how the models'
/// tracks interleave. Nothing is inferred from the clip's name.
pub fn diagnose(clip: &str, bob: &BobDocument, members: &[&SkeletonSummary]) -> SceneClipDiagnosis {
    let classes = pose_classes(members);

    // An attachment merge is a pose class that holds exactly one bone of one member and one
    // bone of another: the scene merges those two bones into one track. A class with three or
    // more bones is never merged — the corpus's five scene clips all say so.
    let mut attachment_merges = 0usize;
    for (_, holders) in &classes {
        if holders.len() == 2 && holders.first().map(|h| h.0) != holders.get(1).map(|h| h.0) {
            attachment_merges = attachment_merges.saturating_add(1);
        }
    }

    let mut rows: Vec<SceneClipMember> = members
        .iter()
        .map(|m| SceneClipMember {
            skeleton: m.stem.clone(),
            bones: m.bones,
            roots: m.roots,
            tracks_only_here: 0,
            tracks_here: 0,
            bones_reproduced: 0,
        })
        .collect();
    let mut reproduced: Vec<Vec<bool>> =
        members.iter().map(|m| vec![false; m.poses.len()]).collect();
    let mut runs: Vec<OwnershipRun> = Vec::new();
    let mut tracks_outside_members = 0usize;

    for track in &bob.tracks {
        let Some(pose) = RestPose::of_track(track) else {
            continue;
        };
        let mut owners: Vec<usize> = Vec::new();
        for (m, member) in members.iter().enumerate() {
            let mut hit = false;
            for (b, bone_pose) in member.poses.iter().enumerate() {
                let Some(bone_pose) = bone_pose else { continue };
                if bone_pose.matches(&pose, POSE_TOLERANCE) {
                    hit = true;
                    if let Some(slot) = reproduced.get_mut(m).and_then(|r| r.get_mut(b)) {
                        *slot = true;
                    }
                }
            }
            if hit {
                owners.push(m);
                if let Some(row) = rows.get_mut(m) {
                    row.tracks_here = row.tracks_here.saturating_add(1);
                }
            }
        }
        let owner = match owners.len() {
            0 => {
                tracks_outside_members = tracks_outside_members.saturating_add(1);
                TrackOwner::Unmatched
            }
            1 => {
                let member = owners.first().copied().unwrap_or(0);
                if let Some(row) = rows.get_mut(member) {
                    row.tracks_only_here = row.tracks_only_here.saturating_add(1);
                }
                TrackOwner::Member(member)
            }
            _ => TrackOwner::Shared,
        };
        match runs.last_mut() {
            Some(last) if last.owner == owner => last.tracks = last.tracks.saturating_add(1),
            _ => runs.push(OwnershipRun { owner, tracks: 1 }),
        }
    }

    let mut bones_not_reproduced = 0usize;
    for (m, flags) in reproduced.iter().enumerate() {
        let covered = flags.iter().filter(|f| **f).count();
        bones_not_reproduced =
            bones_not_reproduced.saturating_add(flags.len().saturating_sub(covered));
        if let Some(row) = rows.get_mut(m) {
            row.bones_reproduced = covered;
        }
    }

    let bones_total: usize = rows.iter().map(|r| r.bones).sum();
    SceneClipDiagnosis {
        clip: clip.to_string(),
        tracks: bob.track_count(),
        members: rows,
        attachment_merges,
        predicted_tracks: bones_total.saturating_sub(attachment_merges),
        tracks_outside_members,
        bones_not_reproduced,
        runs,
    }
}

// ---------------------------------------------------------------------------
// The clips that have no same-stem skeleton
// ---------------------------------------------------------------------------

/// How a clip with no same-stem skeleton is named.
///
/// A figure names its clip through its own data, not through the file stem: the clip's stem is
/// the figure's stem plus the action. The skeleton is then the one whose stem is a **prefix**
/// of the clip's stem.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub enum FigureClipNaming {
    /// Exactly one skeleton is named by the clip's stem and its bone count is the clip's
    /// track count.
    Named {
        /// The skeleton's stem.
        skeleton: String,
    },
    /// More than one skeleton is named by the clip's stem and the bone counts cannot choose
    /// between them.
    Ambiguous {
        /// The candidate skeletons' stems.
        skeletons: Vec<String>,
    },
    /// A skeleton is named by the clip's stem, but no bone count matches the clip's track
    /// count: the clip is not that skeleton's.
    CountMismatch {
        /// The candidate skeletons' stems.
        skeletons: Vec<String>,
    },
    /// No skeleton is named by the clip's stem: the figure's skeleton is not in the corpus.
    NoSkeleton,
}

impl FigureClipNaming {
    /// The skeleton this naming names, when it names exactly one.
    pub fn skeleton(&self) -> Option<&str> {
        match self {
            FigureClipNaming::Named { skeleton } => Some(skeleton.as_str()),
            _ => None,
        }
    }
}

/// Does the skeleton's stem name the clip's stem — the clip's stem being the skeleton's stem
/// plus an action suffix?
pub fn stem_names(stem: &str, skeleton_stem: &str) -> bool {
    match stem.strip_prefix(skeleton_stem) {
        Some(rest) => rest.starts_with('_'),
        None => false,
    }
}

/// Name a clip that has no same-stem skeleton.
///
/// `skeletons` is every skeleton in the corpus as `(stem, bone count)`. The clip's own stem is
/// *not* considered: the question is what names the clip, and a same-stem skeleton is the
/// loader's other business.
pub fn figure_clip_naming(
    clip_stem: &str,
    tracks: usize,
    skeletons: &[(String, usize)],
) -> FigureClipNaming {
    let candidates: Vec<&(String, usize)> = skeletons
        .iter()
        .filter(|(stem, _)| stem_names(clip_stem, stem.as_str()))
        .collect();
    if candidates.is_empty() {
        return FigureClipNaming::NoSkeleton;
    }
    let matching: Vec<String> = candidates
        .iter()
        .filter(|(_, bones)| *bones == tracks)
        .map(|(stem, _)| stem.clone())
        .collect();
    match matching.len() {
        1 => FigureClipNaming::Named {
            skeleton: matching.first().cloned().unwrap_or_default(),
        },
        0 => FigureClipNaming::CountMismatch {
            skeletons: candidates.iter().map(|(stem, _)| stem.clone()).collect(),
        },
        _ => FigureClipNaming::Ambiguous {
            skeletons: matching,
        },
    }
}
