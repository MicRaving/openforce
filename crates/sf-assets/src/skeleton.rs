// SPDX-License-Identifier: GPL-3.0-or-later
//! The **skeleton** a `.bor` file carries, and how a clip's track list sits against it.
//!
//! # Why the rest pose is not the rig
//!
//! A `.bor` file carries two things: a **skeleton** — the bone count, the bone names and the
//! parent links — and a **reference pose** — where the mesh's bones sit before anything moves.
//! The reference pose belongs to the **mesh**, not to the skeleton. The corpus says so
//! plainly: `figure_npc_muscleman.bor` and `figure_human_mentalist_cold.bor` carry the *same*
//! 61 bone names (all but the figure's own marker bone) and *different* reference poses — the
//! muscleman is a re-proportioned human, and its arms and forearms sit 0.16 further out. So do
//! `figure_npc_skerg_cold.bor` and `figure_darkelf_slave_worker_warm.bor` (the same 86 bone
//! names, 51 poses apart) and `figure_npc_elf_queen.bor` and `figure_elf_ranger_cold.bor` (the
//! same 66 bone names, 9 poses apart).
//!
//! A rule that compares two `.bor` files by their reference poses is therefore comparing
//! **meshes**, not skeletons, and it will call one figure's rig a rival of another's whenever
//! the two meshes were exported from the same skeleton with different proportions.
//!
//! # The skeleton identity
//!
//! Two files carry the same skeleton when they have the same bone count and their bone-name
//! sequences agree at every position but the **figure markers** — the bones the exporter
//! renames per figure (`Muskelmann` against `Magier mentalist`, `demolisher` against
//! `defender`, `Darkelf_magef01` against `Darkelf_magef`). A marker is a name that occurs
//! exactly once in its own file and not at all in the other file: it names the figure, not
//! the bone.
//!
//! # The alignment
//!
//! A clip's track list is a bone list, but it need not be the *same* bone list: a clip may
//! open with the scene's master bone, so its tracks sit one place along the rig's bones. The
//! corpus says so for the elf queen: `figure_npc_elf_queen_run.bob` reproduces **none** of the
//! queen's 66 bones in file order, and **21** of them one place along. The alignment is
//! measured, not assumed, and the figure's own rig says which shift the clip has.

use serde::Serialize;

use crate::bob::BobDocument;
use crate::sceneclip::{RestPose, SkeletonSummary, POSE_TOLERANCE};

/// How many bones may carry a per-figure name and still count as the same skeleton.
///
/// The corpus's own skeleton families differ at 0, 1, 2 or 3 marker bones: the elf queen's rig
/// is the elf rig with the root and the pelvis renamed after the druid (2), and the winter
/// mage's rig adds the mesh bone's spelling (3). Skeletons that are *not* the same differ in
/// far more places — the elf rig and the darkelf rig disagree at all 66.
pub const MARKER_BONES: usize = 3;

/// The widest shift a clip's track list may sit from a bone list.
///
/// The elf queen's clips sit one place along; the corpus's other 1,616 clips sit at zero.
pub const MAX_ALIGNMENT_SHIFT: isize = 2;

/// Is the name a **figure marker** — one the exporter renames per figure?
///
/// It occurs exactly once in its own file and not at all in the other file, so it names the
/// figure rather than the bone.
fn is_marker(name: &str, own: &[String], other: &[String]) -> bool {
    own.iter().filter(|n| n.as_str() == name).count() == 1
        && !other.iter().any(|n| n.as_str() == name)
}

/// Do the two files carry the **same skeleton**?
///
/// The same bone count, and the same bone name at every position but the figure markers. The
/// reference poses are deliberately **not** compared: they belong to the mesh.
pub fn same_skeleton(a: &SkeletonSummary, b: &SkeletonSummary) -> bool {
    if a.bones != b.bones {
        return false;
    }
    let mut markers = 0usize;
    for index in 0..a.bones {
        let left = a.names.get(index).map(String::as_str).unwrap_or("");
        let right = b.names.get(index).map(String::as_str).unwrap_or("");
        if left == right {
            continue;
        }
        if is_marker(left, &a.names, &b.names) && is_marker(right, &b.names, &a.names) {
            markers = markers.saturating_add(1);
            if markers > MARKER_BONES {
                return false;
            }
            continue;
        }
        return false;
    }
    true
}

/// How a clip's track list sits against a bone list.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
pub struct Alignment {
    /// The shift: track `i` is compared with bone `i + shift`.
    pub shift: isize,
    /// How many tracks reproduce their bone's reference pose.
    pub score: usize,
}

/// How many of a clip's tracks reproduce the reference pose of the bone they are compared
/// with, at the given shift.
///
/// A track outside the bone list is not compared at all. A shift of zero is the file order —
/// the binding the corpus's same-stem pairs are measured by.
pub fn agreement_at(bob: &BobDocument, skeleton: &SkeletonSummary, shift: isize) -> usize {
    let mut score = 0usize;
    for (index, track) in bob.tracks.iter().enumerate() {
        let bone = index as isize + shift;
        if bone < 0 {
            continue;
        }
        let Some(bone) = skeleton.poses.get(bone as usize) else {
            break;
        };
        let Some(bone) = bone else { continue };
        let Some(pose) = RestPose::of_track(track) else {
            continue;
        };
        if pose.matches(bone, POSE_TOLERANCE) {
            score = score.saturating_add(1);
        }
    }
    score
}

/// The best alignment of a clip against a rig, over the measured shift window.
///
/// The shifts are tried from zero outwards, so the file order wins a tie: a clip that fits a
/// rig in file order is *in* file order.
pub fn best_alignment(bob: &BobDocument, skeleton: &SkeletonSummary) -> Alignment {
    let mut best = Alignment {
        shift: 0,
        score: agreement_at(bob, skeleton, 0),
    };
    for shift in 1..=MAX_ALIGNMENT_SHIFT {
        for candidate in [shift, -shift] {
            let score = agreement_at(bob, skeleton, candidate);
            if score > best.score {
                best = Alignment {
                    shift: candidate,
                    score,
                };
            }
        }
    }
    best
}

// ---------------------------------------------------------------------------
// The track order a clip witnesses
// ---------------------------------------------------------------------------

/// The bone order a clip's track list witnesses.
///
/// A clip's **static** tracks carry the rest poses of the mesh the clip was cut on, so the
/// shipped rig file that reproduces those poses is that mesh's own file — and the mesh's bone
/// list *is* the clip's track list. The witness is therefore a measurement of which bone each
/// track is, not an inference from the file names.
///
/// The witness is only as good as its agreement: a position is witnessed when every rig file
/// that reproduces the clip's static tracks carries the **same bone name** there, and the
/// clip's track at that position is at rest in all of them. Where the witnesses disagree, the
/// position says nothing and is left out.
///
/// The corpus says this for the muscleman's crossbow clips: the six `figure_human_worker_*`
/// rigs reproduce all 26 of the clip's static tracks and agree on every bone name, and their
/// bone 49 is `bip_human L Forearm shield`. The desert warrior's rig carries the same 61
/// bones with the shield at 51, and the clip's own tracks refute it.
#[derive(Clone, Debug, Default)]
pub struct TrackOrder {
    /// The witnessed positions: the track index and the bone name the mesh's rig carries there.
    pub positions: Vec<(usize, String)>,
    /// The rig files that reproduce the clip's static tracks — the mesh the clip was cut on.
    pub witnesses: Vec<String>,
    /// How many of the clip's tracks the witnesses reproduce.
    pub score: usize,
    /// The bone names of the witnessing rig, in file order — the list the names come from.
    pub witness_names: Vec<String>,
    /// The shift the witness was measured at: track `i` is the rig's bone `i + shift`.
    pub shift: isize,
}

impl TrackOrder {
    /// The number of positions the clip witnesses.
    pub fn witnessed(&self) -> usize {
        self.positions.len()
    }

    /// Is there a witness at all?
    pub fn is_witnessed(&self) -> bool {
        self.score > 0
    }
}

/// The bone order a clip's track list witnesses, measured at `shift`.
///
/// The witness is the shipped rig file whose reference poses reproduce the clip's static
/// tracks best; every file that reaches that score witnesses the order with it. `shift` is
/// the clip's own alignment: at a shift of zero the track list is the bone list in file
/// order.
pub fn witness_track_order(
    bob: &BobDocument,
    skeletons: &[SkeletonSummary],
    shift: isize,
) -> TrackOrder {
    let tracks = bob.track_count();
    let mut score = 0usize;
    let mut witnesses: Vec<&SkeletonSummary> = Vec::new();
    for skeleton in skeletons {
        if skeleton.bones != tracks {
            continue;
        }
        let agreement = agreement_at(bob, skeleton, shift);
        if witnesses.is_empty() || agreement > score {
            score = agreement;
            witnesses.clear();
            witnesses.push(skeleton);
        } else if agreement == score {
            witnesses.push(skeleton);
        }
    }

    let mut order = TrackOrder {
        score,
        shift,
        ..TrackOrder::default()
    };
    if score == 0 {
        return order;
    }
    let Some(first) = witnesses.first() else {
        return order;
    };
    order.witness_names = first.names.clone();
    order.witnesses = witnesses.iter().map(|s| s.stem.clone()).collect();

    for index in 0..tracks {
        let bone = index as isize + shift;
        if bone < 0 {
            continue;
        }
        let Some(name) = first.names.get(bone as usize) else {
            continue;
        };
        if name.is_empty() {
            continue;
        }
        // The witnesses must agree on the bone at this position, or the position says nothing.
        if witnesses
            .iter()
            .any(|witness| witness.names.get(bone as usize) != Some(name))
        {
            continue;
        }
        let Some(pose) = bob.tracks.get(index).and_then(RestPose::of_track) else {
            continue;
        };
        // The track must be at rest in every witness, or the clip says nothing about it.
        let at_rest = witnesses.iter().all(|witness| {
            witness
                .poses
                .get(bone as usize)
                .and_then(|posed| *posed)
                .map(|posed| pose.matches(&posed, POSE_TOLERANCE))
                .unwrap_or(false)
        });
        if !at_rest {
            continue;
        }
        order.positions.push((index, name.clone()));
    }
    order
}

/// How many of the witnessed positions the candidate's bone order contradicts.
///
/// A position contradicts when the candidate carries a **different** bone there and the
/// difference is not a figure marker — a name the exporter renames per figure. A permutation
/// of the same bones contradicts at every position it moves, because the ordinal binding
/// depends on the order.
pub fn order_conflicts(candidate: &SkeletonSummary, order: &TrackOrder) -> usize {
    let mut conflicts = 0usize;
    for (index, name) in &order.positions {
        let Some(other) = candidate.names.get(*index) else {
            continue;
        };
        if other == name {
            continue;
        }
        if is_marker(other, &candidate.names, &order.witness_names) {
            continue;
        }
        if is_marker(name, &order.witness_names, &candidate.names) {
            continue;
        }
        conflicts = conflicts.saturating_add(1);
    }
    conflicts
}
