// SPDX-License-Identifier: GPL-3.0-or-later
//! The scene clip — the machinery, checked on seeded input.
//!
//! The corpus measurement lives with the census that produces it
//! (`tests/animation_corpus.rs`); this file proves the measurement can fail: a clip that is
//! **not** the merged bone list of two models must not close the arithmetic, a figure's clip
//! must be found by the naming rule, and a pose beyond the tolerance must not be a match.
//!
//! No corpus needed: every input here is built by hand.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_assets::bob::{BobDocument, BobKey, BobTrack, BOB_RECORD_TAG, BOB_VERSION};
use sf_assets::sceneclip::{
    attachment_merges, diagnose, figure_clip_naming, FigureClipNaming, PoseClasses, RestPose,
    SkeletonSummary, TrackOwner, POSE_TOLERANCE,
};

/// A pose with a distinct position, so no two of these are the same pose.
fn pose(x: f32) -> RestPose {
    RestPose {
        position: [x, 0.0, 0.0],
        rotation: [1.0, 0.0, 0.0, 0.0],
    }
}

/// One track whose first key carries `pose`.
fn track(pose: RestPose, index: usize) -> BobTrack {
    BobTrack {
        bone_index: index,
        duration: 1.0,
        track_type: BOB_RECORD_TAG,
        rotations: vec![BobKey {
            time: 0.0,
            value: pose.rotation,
        }],
        positions: vec![BobKey {
            time: 0.0,
            value: pose.position,
        }],
    }
}

/// A clip whose tracks carry the given poses, in order.
fn clip(poses: &[RestPose]) -> BobDocument {
    BobDocument {
        version: BOB_VERSION,
        header_reserved: (0, 0, 1.0),
        tracks: poses
            .iter()
            .enumerate()
            .map(|(index, pose)| track(*pose, index))
            .collect(),
    }
}

/// A skeleton whose bones carry the given poses; every bone a root unless told otherwise.
fn skeleton(stem: &str, poses: &[RestPose]) -> SkeletonSummary {
    SkeletonSummary::from_parts(
        stem,
        poses.iter().map(|p| Some(*p)).collect(),
        vec![true; poses.len()],
    )
}

#[test]
fn a_clip_that_is_the_merged_bone_list_closes_the_arithmetic() {
    let base = skeleton("base", &[pose(0.0), pose(1.0)]);
    let sibling = skeleton("sibling", &[pose(2.0), pose(3.0), pose(4.0)]);
    // No shared pose, so nothing merges: the scene has five bones.
    assert_eq!(attachment_merges(&base, &sibling), 0);
    let merged = clip(&[pose(0.0), pose(1.0), pose(2.0), pose(3.0), pose(4.0)]);
    let diagnosis = diagnose("scene", &merged, &[&base, &sibling]);
    assert!(diagnosis.arithmetic_closes(), "{diagnosis:?}");
    assert_eq!(diagnosis.predicted_tracks, 5);
    assert_eq!(diagnosis.tracks, 5);
    assert_eq!(diagnosis.tracks_outside_members, 0);
    assert_eq!(diagnosis.bones_not_reproduced, 0);
    assert_eq!(diagnosis.members[0].bones_reproduced, 2);
    assert_eq!(diagnosis.members[1].bones_reproduced, 3);
    // The blocks are contiguous here, so a split point exists.
    assert!(diagnosis.split_is_contiguous());
    assert_eq!(diagnosis.model_switches(), 1);
}

#[test]
fn a_clip_that_is_not_the_merged_bone_list_does_not_close_the_arithmetic() {
    let base = skeleton("base", &[pose(0.0), pose(1.0)]);
    let sibling = skeleton("sibling", &[pose(2.0), pose(3.0), pose(4.0)]);
    // Three tracks where the scene has five bones: the arithmetic cannot close, and the
    // loader must say so rather than truncate.
    let short = clip(&[pose(0.0), pose(1.0), pose(2.0)]);
    let diagnosis = diagnose("scene", &short, &[&base, &sibling]);
    assert!(!diagnosis.arithmetic_closes(), "{diagnosis:?}");
    assert_eq!(diagnosis.predicted_tracks, 5);
    assert_eq!(diagnosis.tracks, 3);
    // The tracks that match nothing are reported as such, not silently dropped.
    assert_eq!(diagnosis.tracks_outside_members, 0);
    assert_eq!(diagnosis.bones_not_reproduced, 2);
}

#[test]
fn interleaved_tracks_have_no_split_point() {
    let base = skeleton("base", &[pose(0.0), pose(1.0)]);
    let sibling = skeleton("sibling", &[pose(2.0), pose(3.0), pose(4.0)]);
    // The same five bones, in an order that mixes the two models.
    let interleaved = clip(&[pose(0.0), pose(2.0), pose(1.0), pose(3.0), pose(4.0)]);
    let diagnosis = diagnose("scene", &interleaved, &[&base, &sibling]);
    assert!(diagnosis.arithmetic_closes());
    assert!(!diagnosis.split_is_contiguous());
    assert_eq!(diagnosis.model_switches(), 3);
    let owners: Vec<TrackOwner> = diagnosis.runs.iter().map(|r| r.owner).collect();
    assert_eq!(
        owners,
        vec![
            TrackOwner::Member(0),
            TrackOwner::Member(1),
            TrackOwner::Member(0),
            TrackOwner::Member(1),
        ]
    );
}

#[test]
fn one_shared_pose_is_one_attachment_merge_and_a_three_bone_class_is_none() {
    let base = skeleton("base", &[pose(0.0), pose(1.0)]);
    let one_shared = skeleton("one", &[pose(1.0), pose(2.0)]);
    assert_eq!(attachment_merges(&base, &one_shared), 1);
    // A class of more than two bones is never merged: the corpus's five scene clips all say
    // so. Here the base's first bone and all three of the sibling's bones share one pose.
    let three = skeleton("three", &[pose(0.0), pose(0.0), pose(0.0)]);
    assert_eq!(attachment_merges(&base, &three), 0);
    // The prepared classes answer the same question as the standalone function.
    let classes = PoseClasses::of_base(&base);
    assert_eq!(classes.merges_with(&one_shared), 1);
    assert_eq!(classes.merges_with(&three), 0);
}

#[test]
fn a_pose_beyond_the_tolerance_is_not_the_same_pose() {
    let a = pose(0.0);
    let b = pose(POSE_TOLERANCE * 2.0);
    assert!(!a.matches(&b, POSE_TOLERANCE));
    let c = pose(POSE_TOLERANCE * 0.5);
    assert!(a.matches(&c, POSE_TOLERANCE));
}

#[test]
fn a_figures_clip_is_found_by_its_stem_and_its_bone_count() {
    let skeletons = vec![
        ("figure_animal_bear".to_string(), 12usize),
        ("figure_animal_cattle".to_string(), 46),
        ("figure_animal_cattle_normal".to_string(), 46),
        ("building_flag".to_string(), 23),
    ];
    // One skeleton names the clip, and its bone count is the clip's track count.
    assert_eq!(
        figure_clip_naming("figure_animal_bear_die", 12, &skeletons),
        FigureClipNaming::Named {
            skeleton: "figure_animal_bear".to_string()
        }
    );
    // Two of them do, and the count cannot choose: the naming is ambiguous, not bound.
    assert_eq!(
        figure_clip_naming("figure_animal_cattle_normal_die", 46, &skeletons),
        FigureClipNaming::Ambiguous {
            skeletons: vec![
                "figure_animal_cattle".to_string(),
                "figure_animal_cattle_normal".to_string()
            ]
        }
    );
    // The skeleton is named, but it is not this clip's skeleton.
    assert_eq!(
        figure_clip_naming("figure_animal_bear_die", 13, &skeletons),
        FigureClipNaming::CountMismatch {
            skeletons: vec!["figure_animal_bear".to_string()]
        }
    );
    // No skeleton names the clip: the figure's skeleton is not in the corpus.
    assert_eq!(
        figure_clip_naming("figure_animal_wolf_run", 20, &skeletons),
        FigureClipNaming::NoSkeleton
    );
    // A skeleton that is not a prefix of the clip's stem names nothing, even when its bone
    // count is the clip's track count.
    assert_eq!(
        figure_clip_naming("building_elf_sawmill", 23, &skeletons),
        FigureClipNaming::NoSkeleton
    );
    // The stem of a clip with a same-stem skeleton names that skeleton too.
    assert_eq!(
        figure_clip_naming("building_flag_occupied", 23, &skeletons),
        FigureClipNaming::Named {
            skeleton: "building_flag".to_string()
        }
    );
}
