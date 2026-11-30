// SPDX-License-Identifier: GPL-3.0-or-later
//! The figure-rig binding — the machinery, checked on seeded input.
//!
//! The corpus measurement lives with the census that produces it
//! (`tests/animation_corpus.rs`); this file proves the measurement can fail: a clip whose
//! figure names nothing must come back absent, a clip whose rig another **skeleton** explains
//! better must come back contradicted, a tie against a *different* skeleton must stay
//! ambiguous, and a rival that carries the figure's **own skeleton** must not be a rival at
//! all.
//!
//! No corpus needed: every input here is built by hand.
//!
//! # The bones and the mesh
//!
//! A skeleton is named by its **bones**; a mesh is named by its **rest pose**. The seeded
//! skeletons say which is which: [`skeleton`] gives a rig the neutral bone names every rig of
//! that size has, [`skeleton_named`] gives it names of its own, and [`permuted`] gives it the
//! same bones in another order — another skeleton, because the ordinal binding depends on
//! the order.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_assets::bob::{BobDocument, BobKey, BobTrack, BOB_RECORD_TAG, BOB_VERSION};
use sf_assets::figureclip::{
    bind_figure_clip, figure_rig_census, figure_stem, ordinal_agreement, same_rig, FigureVerdict,
    RigChange,
};
use sf_assets::sceneclip::{RestPose, SkeletonSummary, POSE_TOLERANCE};
use sf_assets::skeleton::{agreement_at, best_alignment, same_skeleton};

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
///
/// The bone names are the neutral ones every rig of that size has, so two seeded skeletons
/// of the same size carry the **same skeleton** unless the test says otherwise.
fn skeleton(stem: &str, poses: &[RestPose]) -> SkeletonSummary {
    SkeletonSummary::from_parts(
        stem,
        poses.iter().map(|p| Some(*p)).collect(),
        vec![true; poses.len()],
    )
}

/// A skeleton with bone names of its own.
fn skeleton_named(stem: &str, poses: &[RestPose], names: &[&str]) -> SkeletonSummary {
    SkeletonSummary::from_parts_named(
        stem,
        poses.iter().map(|p| Some(*p)).collect(),
        vec![true; poses.len()],
        names.iter().map(|name| name.to_string()).collect(),
    )
}

/// The **same bones in another order**: another skeleton, because the ordinal binding
/// depends on the order. The names are the base skeleton's own, so no name is missing from
/// the other file and no difference is a figure marker.
fn reordered(stem: &str, poses: &[RestPose], names: &[&str]) -> SkeletonSummary {
    let mut rotated: Vec<&str> = names.to_vec();
    rotated.rotate_left(1);
    skeleton_named(stem, poses, &rotated)
}

#[test]
fn the_figure_is_the_longest_prefix_a_skeleton_names() {
    let stems = vec![
        "figure_animal_bear_black".to_string(),
        "figure_animal_bear_brown".to_string(),
        "figure_animal_wolf_grey".to_string(),
        "figure_npc_skeleton".to_string(),
    ];
    // The figure ends where the action begins: `idle` is the action, `bear` the figure.
    assert_eq!(
        figure_stem("figure_animal_bear_idle", &stems).as_deref(),
        Some("figure_animal_bear")
    );
    assert_eq!(
        figure_stem("figure_npc_skeleton_attack1", &stems).as_deref(),
        Some("figure_npc_skeleton")
    );
    // A variant token that looks like an action must not cut the figure short: no skeleton
    // starts with `figure_animal_bear_i`, so the figure is the whole `figure_animal_bear`.
    assert_eq!(
        figure_stem("figure_animal_bear_idlewar", &stems).as_deref(),
        Some("figure_animal_bear")
    );
    // The wolf is its own figure even though the bear is spelled under the same family.
    assert_eq!(
        figure_stem("figure_animal_wolf_run", &stems).as_deref(),
        Some("figure_animal_wolf")
    );
    // Nothing in the release names this figure.
    assert_eq!(figure_stem("figure_ghost_wolf_run", &stems), None);
}

#[test]
fn a_clip_binds_to_the_rig_its_figure_names() {
    // The bear's rig is shipped under the mesh variant's names, not under the figure's.
    let bear = skeleton("figure_animal_bear_black", &[pose(0.0), pose(1.0)]);
    let bear_brown = skeleton("figure_animal_bear_brown", &[pose(0.0), pose(1.0)]);
    let other = skeleton("figure_npc_skeleton", &[pose(5.0), pose(6.0), pose(7.0)]);
    let skeletons = vec![bear, bear_brown, other];
    let bob = clip(&[pose(0.0), pose(1.0)]);
    let row = bind_figure_clip("figure_animal_bear_idle", &bob, &skeletons);
    assert_eq!(row.verdict, FigureVerdict::Bound);
    assert_eq!(row.figure(), Some("figure_animal_bear"));
    assert_eq!(row.tracks, 2);
    assert_eq!(row.family.len(), 2, "both mesh variants carry the figure");
    assert_eq!(
        row.family_score, 2,
        "both tracks reproduce the ordinal bone"
    );
    assert_eq!(row.outside_score, None, "no other skeleton has two bones");
    assert!(row.is_bound());
}

#[test]
fn a_figure_nothing_ships_is_absent() {
    let bear = skeleton("figure_animal_bear_black", &[pose(0.0), pose(1.0)]);
    let skeletons = vec![bear];
    let bob = clip(&[pose(0.0), pose(1.0)]);
    let row = bind_figure_clip("figure_ghost_wolf_run", &bob, &skeletons);
    assert_eq!(row.verdict, FigureVerdict::Absent);
    assert_eq!(row.figure(), None);
    assert!(row.family.is_empty());
    assert!(!row.is_bound());
}

#[test]
fn a_figure_whose_rig_is_another_size_is_absent() {
    // The fountain's rig has four bones; the clip has six tracks.
    let fountain = skeleton(
        "worlditem_ariafountain",
        &[pose(0.0), pose(1.0), pose(2.0), pose(3.0)],
    );
    let skeletons = vec![fountain];
    let bob = clip(&[
        pose(0.0),
        pose(1.0),
        pose(2.0),
        pose(3.0),
        pose(4.0),
        pose(5.0),
    ]);
    let row = bind_figure_clip("worlditem_ariafountain_level01", &bob, &skeletons);
    assert_eq!(row.verdict, FigureVerdict::Absent);
    assert_eq!(row.figure(), Some("worlditem_ariafountain"));
    assert!(
        row.family.is_empty(),
        "no rig of the clip's size under that figure"
    );
}

#[test]
fn a_skeleton_that_explains_the_clip_better_contradicts_the_name() {
    // Two skeletons of the same size. The clip's tracks carry the *other* skeleton's poses,
    // so the figure's name is contradicted by the pose evidence.
    let elf = skeleton_named(
        "figure_elf_warder_cold",
        &[pose(0.0), pose(1.0)],
        &["elf_a", "elf_b"],
    );
    let queen = reordered(
        "figure_npc_elf_queen",
        &[pose(9.0), pose(9.0)],
        &["elf_a", "elf_b"],
    );
    assert!(
        !same_skeleton(&elf, &queen),
        "the bones are in another order: another skeleton"
    );
    let skeletons = vec![elf, queen];
    let bob = clip(&[pose(9.0), pose(9.0)]);
    let row = bind_figure_clip("figure_elf_attack1", &bob, &skeletons);
    assert_eq!(row.verdict, FigureVerdict::Contradicted);
    assert_eq!(row.figure(), Some("figure_elf"));
    assert_eq!(row.family_score, 0);
    assert_eq!(row.outside_score, Some(2));
    assert_eq!(
        row.outside_winners,
        vec!["figure_npc_elf_queen".to_string()]
    );
}

#[test]
fn a_tie_against_a_pose_identical_file_is_settled_by_the_rig_signature() {
    // The same rig under two names: the scores tie, but the rig is the same, so the clip's
    // rig is identified even though the file is not. The skeletons differ in their bone
    // order, so the *skeleton* identity does not settle this one — the rest-pose signature
    // does.
    let black = skeleton_named(
        "figure_animal_bear_black",
        &[pose(0.0), pose(1.0)],
        &["bear_a", "bear_b"],
    );
    let rival = reordered(
        "figure_animal_swine_clean",
        &[pose(0.0), pose(1.0)],
        &["bear_a", "bear_b"],
    );
    let skeletons = vec![black, rival];
    let bob = clip(&[pose(0.0), pose(1.0)]);
    let row = bind_figure_clip("figure_animal_bear_idle", &bob, &skeletons);
    assert_eq!(row.verdict, FigureVerdict::Bound);
    assert!(row.same_rig_tie, "the tie is settled by the rig signature");
    assert_eq!(row.family_score, row.outside_score.unwrap_or_default());
}

#[test]
fn a_tie_against_a_different_skeleton_stays_ambiguous() {
    // Same bone count and the same score, but a different skeleton: nothing in the data
    // separates them, so the clip is counted, not bound.
    let bear = skeleton_named(
        "figure_animal_bear_black",
        &[pose(0.0), pose(1.0)],
        &["bear_a", "bear_b"],
    );
    let rival = reordered(
        "figure_animal_swine_clean",
        &[pose(0.0), pose(2.0)],
        &["bear_a", "bear_b"],
    );
    let skeletons = vec![bear, rival];
    // The clip's second key is half way between the two rigs' second bone: neither matches.
    let bob = clip(&[pose(0.0), pose(0.5)]);
    let row = bind_figure_clip("figure_animal_bear_idle", &bob, &skeletons);
    assert_eq!(row.verdict, FigureVerdict::Ambiguous);
    assert!(!row.same_rig_tie);
    assert_eq!(row.family_score, 1);
    assert_eq!(row.outside_score, Some(1));
    assert_eq!(
        row.outside_winners,
        vec!["figure_animal_swine_clean".to_string()]
    );
}

#[test]
fn a_rival_that_carries_the_figures_own_skeleton_is_not_a_rival() {
    // The muscleman and the human carry the same 61 bones; the muscleman is a
    // re-proportioned human, so the two files' rest poses differ. The human's file is
    // therefore **not** a rival of the muscleman's clip, however well it scores — and here
    // it scores better, because the clip was cut on the human's proportions.
    let muscleman = skeleton_named(
        "figure_npc_muscleman",
        &[pose(0.0), pose(1.0), pose(2.0)],
        &["bip_human", "bip_human Footsteps", "bip_human Pelvis"],
    );
    let human = skeleton_named(
        "figure_human_mentalist_cold",
        &[pose(0.0), pose(5.0), pose(9.0)],
        &["bip_human", "bip_human Footsteps", "bip_human Pelvis"],
    );
    assert!(same_skeleton(&muscleman, &human));
    let skeletons = vec![muscleman, human];
    let bob = clip(&[pose(0.0), pose(5.0), pose(9.0)]);
    let row = bind_figure_clip("figure_npc_muscleman_idle", &bob, &skeletons);
    assert_eq!(row.verdict, FigureVerdict::Bound);
    assert_eq!(
        row.same_skeleton_rivals,
        vec!["figure_human_mentalist_cold".to_string()],
        "the human's file is the figure's own skeleton, not a rival"
    );
    assert_eq!(row.outside_score, None, "no other skeleton has three bones");
    assert_eq!(row.previous_verdict, FigureVerdict::Contradicted);
    assert_eq!(row.change, Some(RigChange::SameSkeletonRival));
}

#[test]
fn the_skeleton_identity_tolerates_the_figure_marker_and_nothing_else() {
    // A figure marker: a name that occurs once in its own file and not at all in the other.
    let bear = skeleton_named(
        "figure_animal_bear_black",
        &[pose(0.0), pose(1.0)],
        &["bear_root", "Muskelmann"],
    );
    let human = skeleton_named(
        "figure_human_mentalist_cold",
        &[pose(0.0), pose(1.0)],
        &["bear_root", "Magier mentalist"],
    );
    assert!(same_skeleton(&bear, &human));
    // A name the other file carries as well is not a marker: the bones are permuted, and a
    // permutation is another skeleton, because the ordinal binding depends on the order.
    let permuted_bear = reordered(
        "figure_animal_wolf_grey",
        &[pose(0.0), pose(1.0)],
        &["bear_root", "Muskelmann"],
    );
    assert!(!same_skeleton(&bear, &permuted_bear));
    // A different size is another skeleton.
    let longer = skeleton_named(
        "figure_animal_swine_clean",
        &[pose(0.0), pose(1.0), pose(2.0)],
        &["bear_root", "Muskelmann", "swine_extra"],
    );
    assert!(!same_skeleton(&bear, &longer));
}

#[test]
fn a_clip_that_sits_away_from_the_bone_list_is_measured_at_its_shift() {
    // The clip's track list opens with the scene's master bone, so its tracks sit one place
    // along the rig's bone list: the first key of track 1 is the rig's bone 0.
    let rig = skeleton_named(
        "figure_npc_elf_queen",
        &[pose(0.0), pose(1.0), pose(2.0)],
        &["queen_root", "queen_footsteps", "queen_pelvis"],
    );
    let bob = clip(&[pose(9.0), pose(0.0), pose(1.0), pose(2.0)]);
    assert_eq!(
        agreement_at(&bob, &rig, 0),
        0,
        "in file order: nothing matches"
    );
    assert_eq!(
        agreement_at(&bob, &rig, -1),
        3,
        "one place along: all match"
    );
    let alignment = best_alignment(&bob, &rig);
    assert_eq!(alignment.shift, -1);
    assert_eq!(alignment.score, 3);
}

#[test]
fn the_previous_verdict_is_recorded_with_its_reason() {
    // The muscleman's clip is cut on the human's proportions, so the rest-pose signature
    // contradicts the name; the skeleton identity says the two carry the same bones.
    let muscleman = skeleton_named(
        "figure_npc_muscleman",
        &[pose(0.0), pose(1.0), pose(2.0)],
        &["bip_human", "bip_human Footsteps", "bip_human Pelvis"],
    );
    let human = skeleton_named(
        "figure_human_mentalist_cold",
        &[pose(0.0), pose(5.0), pose(9.0)],
        &["bip_human", "bip_human Footsteps", "bip_human Pelvis"],
    );
    let skeletons = vec![muscleman, human];
    let bob = clip(&[pose(0.0), pose(5.0), pose(9.0)]);
    let row = bind_figure_clip("figure_npc_muscleman_idle", &bob, &skeletons);
    assert_eq!(
        row.previous_verdict,
        FigureVerdict::Contradicted,
        "the rest-pose signature compares meshes"
    );
    assert_eq!(row.verdict, FigureVerdict::Bound, "the bones are the same");
    assert_eq!(row.change, Some(RigChange::SameSkeletonRival));
}

#[test]
fn the_same_rig_needs_the_same_bones_in_the_same_order() {
    let a = skeleton("a", &[pose(0.0), pose(1.0)]);
    let b = skeleton("b", &[pose(0.0), pose(1.0)]);
    assert!(same_rig(&a, &b));
    // The same poses in another order are another rig: the ordinal binding depends on it.
    let swapped = skeleton("c", &[pose(1.0), pose(0.0)]);
    assert!(!same_rig(&a, &swapped));
    // A different size is another rig.
    let longer = skeleton("d", &[pose(0.0), pose(1.0), pose(2.0)]);
    assert!(!same_rig(&a, &longer));
}

#[test]
fn the_ordinal_score_is_a_lower_bound_and_the_tolerance_is_respected() {
    // The second track's first key is an animated pose, not the reference pose: it does not
    // score, and the score is a lower bound on the correspondence.
    let bear = skeleton("figure_animal_bear_black", &[pose(0.0), pose(1.0)]);
    let bob = clip(&[pose(0.0), pose(9.0)]);
    assert_eq!(ordinal_agreement(&bob, &bear), 1);
    // A pose just outside the tolerance is not the same pose.
    let near = skeleton("near", &[pose(0.0), pose(1.0 + POSE_TOLERANCE * 2.0)]);
    assert_eq!(ordinal_agreement(&bob, &near), 1);
}

#[test]
fn the_census_counts_the_four_verdicts() {
    let bear = skeleton_named(
        "figure_animal_bear_black",
        &[pose(0.0), pose(1.0)],
        &["bone_a", "bone_b"],
    );
    let brown = skeleton_named(
        "figure_animal_bear_brown",
        &[pose(0.0), pose(1.0)],
        &["bone_a", "bone_b"],
    );
    let wolf = reordered(
        "figure_animal_wolf_grey",
        &[pose(0.0), pose(2.0)],
        &["bone_a", "bone_b"],
    );
    let skeletons = vec![bear, brown, wolf];
    let bear_clip = clip(&[pose(0.0), pose(1.0)]);
    // The wolf's clip carries the bear's poses: the name says wolf, the poses say bear.
    let wrong_wolf = clip(&[pose(0.0), pose(1.0)]);
    let clips = vec![
        ("figure_animal_bear_idle".to_string(), bear_clip.clone()),
        ("figure_animal_bear_die".to_string(), bear_clip),
        ("figure_animal_wolf_run".to_string(), wrong_wolf),
    ];
    let census = figure_rig_census(&clips, &skeletons);
    assert_eq!(census.clips, 3);
    assert_eq!(census.bound, 2);
    assert_eq!(census.contradicted, 1);
    assert_eq!(census.ambiguous, 0);
    assert_eq!(census.absent, 0);
    assert_eq!(census.figures, 2, "the bear and the wolf");
    assert_eq!(census.rigs, 2, "the bear rig and the wolf rig");
}

// ---------------------------------------------------------------------------
// The clip's own track order
// ---------------------------------------------------------------------------

/// The corpus case, seeded: the muscleman's crossbow clip and the desert warrior's rig.
///
/// The two rigs carry the **same** bones in a **different order**, so the score comparison
/// ties: the clip's thirteen static tracks fit the muscleman's rig as well as they fit the
/// desert warrior's. What the score cannot say is *which bone* each track is — and the
/// clip's own tracks say it: their rest poses are the mesh the clip was cut on, and that
/// mesh's bone list is the clip's track list.
fn the_crossbow_case() -> (Vec<SkeletonSummary>, BobDocument) {
    // The figure's own rig: the shield bone at 0, two helper bones after it.
    let muscleman = skeleton_named(
        "figure_npc_muscleman",
        &[pose(0.0), pose(0.0), pose(5.0)],
        &["shield", "bone_a", "bone_b"],
    );
    // The mesh the clip was cut on: the same bones in the same order, the clip's rest poses.
    // It is a file of the figure's **own skeleton**, so it is not a rival — but it is the
    // clip's track list.
    let worker = skeleton_named(
        "figure_human_worker_cold",
        &[pose(0.0), pose(0.0), pose(9.0)],
        &["shield", "bone_a", "bone_b"],
    );
    // The rival: the same bones in another order — the shield bone at 2.
    let desert = skeleton_named(
        "figure_npc_desertwarrior1",
        &[pose(0.0), pose(3.0), pose(9.0)],
        &["bone_a", "bone_b", "shield"],
    );
    assert!(
        same_skeleton(&muscleman, &worker),
        "the worker is the figure's own skeleton under another mesh's name"
    );
    assert!(
        !same_skeleton(&muscleman, &desert),
        "a permuted bone order is another skeleton"
    );
    let bob = clip(&[pose(0.0), pose(0.0), pose(9.0)]);
    (vec![muscleman, worker, desert], bob)
}

#[test]
fn the_clips_own_track_order_settles_a_tie_the_score_cannot() {
    let (skeletons, bob) = the_crossbow_case();
    let row = bind_figure_clip("figure_npc_muscleman_attackcrossbow", &bob, &skeletons);
    // The score alone ties: the family's two static tracks against the rival's two.
    assert_eq!(row.family_score, 2);
    assert_eq!(row.outside_score, Some(2));
    assert_eq!(
        row.skeleton_verdict,
        FigureVerdict::Ambiguous,
        "the score comparison on its own cannot choose"
    );
    // The clip's own tracks choose: the mesh the clip was cut on carries the shield bone at
    // 0, and the desert warrior carries it at 2.
    assert_eq!(
        row.order_witnesses,
        vec!["figure_human_worker_cold".to_string()],
        "the mesh the clip was cut on"
    );
    assert_eq!(
        row.witnessed_order,
        vec![
            (0, "shield".to_string()),
            (1, "bone_a".to_string()),
            (2, "bone_b".to_string()),
        ],
        "the clip's static tracks witness the three bones"
    );
    assert_eq!(
        row.order_refuted,
        vec!["figure_npc_desertwarrior1".to_string()],
        "the rival's bone order is refuted by the clip's own tracks"
    );
    assert_eq!(row.verdict, FigureVerdict::Bound);
    assert!(
        row.bound_by_track_order,
        "the verdict moved because of the track order"
    );
    assert_eq!(row.rig.as_deref(), Some("figure_npc_muscleman"));
}

#[test]
fn the_planted_wrong_binding_is_refused() {
    // The wrong binding the corpus actually carries: the muscleman's crossbow clip bound to
    // the desert warrior's rig, which the score alone would accept. The clip's own track
    // order must refuse it.
    let (skeletons, bob) = the_crossbow_case();
    let row = bind_figure_clip("figure_npc_muscleman_attackcrossbow", &bob, &skeletons);
    assert_ne!(
        row.rig.as_deref(),
        Some("figure_npc_desertwarrior1"),
        "the desert warrior's rig must not be taken for the muscleman's clip"
    );
    assert!(
        row.order_refuted
            .contains(&"figure_npc_desertwarrior1".to_string()),
        "the wrong binding is named, not merely absent"
    );
    // And the check is not vacuously true: the same three rigs leave the clip ambiguous
    // when the clip's own tracks say nothing — no static track, no witness, no order.
    let animated = clip(&[pose(50.0), pose(51.0), pose(52.0)]);
    let row = bind_figure_clip("figure_npc_muscleman_attackcrossbow", &animated, &skeletons);
    assert_eq!(row.family_score, 0);
    assert_eq!(row.outside_score, Some(0));
    assert_eq!(
        row.verdict,
        FigureVerdict::Ambiguous,
        "without the clip's own tracks the tie stands"
    );
    assert!(!row.bound_by_track_order);
    assert!(row.order_refuted.is_empty());
}

#[test]
fn a_witness_that_disagrees_with_itself_witnesses_nothing() {
    // Two files with the same rest poses and different bone names cannot say which bone a
    // track is, so they witness nothing and the tie stands. The corpus has such a pair:
    // `figure_npc_treewraith` and `figure_npc_treewraith_d_ed_wood`.
    let worker = skeleton_named(
        "figure_human_worker_cold",
        &[pose(0.0), pose(0.0), pose(9.0)],
        &["shield", "bone_a", "bone_b"],
    );
    let twin = skeleton_named(
        "figure_human_worker_warm",
        &[pose(0.0), pose(0.0), pose(9.0)],
        &["shield", "bone_a", "other_bone"],
    );
    let muscleman = skeleton_named(
        "figure_npc_muscleman",
        &[pose(0.0), pose(0.0), pose(5.0)],
        &["shield", "bone_a", "bone_b"],
    );
    let desert = skeleton_named(
        "figure_npc_desertwarrior1",
        &[pose(0.0), pose(3.0), pose(9.0)],
        &["bone_a", "bone_b", "shield"],
    );
    let skeletons = vec![worker, twin, muscleman, desert];
    let bob = clip(&[pose(0.0), pose(0.0), pose(9.0)]);
    let row = bind_figure_clip("figure_npc_muscleman_attackcrossbow", &bob, &skeletons);
    assert_eq!(
        row.witnessed_order.len(),
        2,
        "the two positions the witnesses agree on"
    );
    assert_eq!(
        row.order_witnesses,
        vec![
            "figure_human_worker_cold".to_string(),
            "figure_human_worker_warm".to_string(),
        ]
    );
}

#[test]
fn an_absent_clip_carries_a_measured_null() {
    // The fountain's rig has four bones; the clip has six tracks. The measurement says how
    // far the release gets, so the absence is a number and not a shrug.
    let fountain = skeleton(
        "worlditem_ariafountain",
        &[pose(0.0), pose(1.0), pose(2.0), pose(3.0)],
    );
    let ruin = skeleton(
        "worlditem_ruin_fortress3",
        &[
            pose(10.0),
            pose(11.0),
            pose(12.0),
            pose(13.0),
            pose(14.0),
            pose(15.0),
        ],
    );
    let skeletons = vec![fountain.clone(), ruin.clone()];
    let bob = clip(&[
        pose(0.0),
        pose(1.0),
        pose(2.0),
        pose(3.0),
        pose(50.0),
        pose(51.0),
    ]);
    let row = bind_figure_clip("worlditem_ariafountain_level01", &bob, &skeletons);
    assert_eq!(row.verdict, FigureVerdict::Absent);
    let evidence = row
        .absent_evidence
        .as_ref()
        .expect("an absent clip carries its measured null");
    assert_eq!(evidence.tracks, 6);
    assert_eq!(evidence.figure_bone_counts, vec![4]);
    assert_eq!(evidence.same_size_score, 0);
    assert_eq!(
        evidence.same_size_rigs,
        vec!["worlditem_ruin_fortress3".to_string()],
        "the only rig of six bones"
    );
    assert_eq!(
        evidence.any_rig_score, 4,
        "the fountain's own four bones explain the first four tracks and nothing else does"
    );
    assert_eq!(evidence.any_rig, vec!["worlditem_ariafountain".to_string()]);
}
