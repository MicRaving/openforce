// SPDX-License-Identifier: GPL-3.0-or-later
//! The skeleton forest and the `.bob`/`.bor` binding rule: authored fixtures and seeded negative
//! controls (`docs/FORMATS.md` §9).
//!
//! The corpus census lives in `tests/animation_corpus.rs`. This file is the part that runs
//! without a corpus: a multi-root skeleton must load, and every way a parent link can fail to
//! close must be refused by name — otherwise the corpus result would be trusted for the wrong
//! reason.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_assets::bob::{BobBinding, BobDocument};
use sf_assets::bor::{BorDocument, BorForest};

/// Author a `.bor` whose bones are given as `(name, F)`; `None` writes no `F` record at all.
fn authored_bor(bones: &[(&str, Option<i32>)]) -> String {
    let mut text = String::from("// authored skeleton\r\n[AnimData]\r\n{\r\n");
    text.push_str(&format!("\tNOB = {}\r\n\tNOSV = 0\r\n", bones.len()));
    for (index, (name, parent)) in bones.iter().enumerate() {
        text.push_str(&format!(
            "\t[B{index}]\r\n\t{{\r\n\t\tN = \"{name}\"\r\n\t\tId = {index}\r\n"
        ));
        if let Some(parent) = parent {
            text.push_str(&format!("\t\tF = {parent}\r\n"));
        }
        text.push_str(
            "\t\t[SV0]\r\n\t\t{\r\n\t\t\tT = 0.000000\r\n\
             \t\t\tP = 0.000000, 0.000000, 0.000000\r\n\
             \t\t\tRre = 1.000000\r\n\
             \t\t\tRim = 0.000000, 0.000000, 0.000000\r\n\t\t}\r\n\t}\r\n",
        );
    }
    text.push_str("}\r\n");
    text
}

/// Author a `.bob` with `tracks` one-key tracks, in the documented record order.
fn authored_bob(tracks: usize) -> Vec<u8> {
    let mut out = Vec::new();
    out.extend_from_slice(&0x0100u16.to_le_bytes());
    out.extend_from_slice(&(tracks as u16).to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&1.0f32.to_le_bytes());
    for track in 0..tracks {
        // Rotation record: header, one key, descriptor.
        out.extend_from_slice(&100.0f32.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        for value in [0.0f32, 0.0, 0.0, 1.0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&0.0f32.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&1.0f32.to_le_bytes());
        // Position record: header, one key, and a descriptor unless this is the last bone.
        out.extend_from_slice(&100.0f32.to_le_bytes());
        out.extend_from_slice(&3u32.to_le_bytes());
        out.extend_from_slice(&1u32.to_le_bytes());
        for value in [0.0f32, 0.0, 0.0] {
            out.extend_from_slice(&value.to_le_bytes());
        }
        out.extend_from_slice(&0.0f32.to_le_bytes());
        if track + 1 != tracks {
            out.extend_from_slice(&0u32.to_le_bytes());
            out.extend_from_slice(&1.0f32.to_le_bytes());
        }
    }
    out
}

const MULTI_ROOT: &[(&str, Option<i32>)] = &[
    ("a", Some(-1)),
    ("b", Some(0)),
    ("c", Some(1)),
    ("d", Some(-1)),
];

#[test]
fn a_multi_root_skeleton_loads_as_one_forest() {
    let doc = BorDocument::parse(authored_bor(MULTI_ROOT).as_bytes()).unwrap();
    doc.validate().expect("the authored forest is valid");
    let forest = doc.forest().expect("the authored forest closes");
    assert_eq!(forest.roots(), &[0, 3], "roots in file order");
    assert_eq!(forest.root_count(), 2);
    assert_eq!(forest.bone_count(), 4);
    assert_eq!(forest.parent(0), Some(sf_assets::bor::BoneParent::Root));
    assert_eq!(forest.parent(2), Some(sf_assets::bor::BoneParent::Bone(1)));
    assert_eq!(
        forest.parent(4),
        None,
        "an index past the table has no parent"
    );
    assert_eq!(forest.children(0), &[1]);
    assert_eq!(forest.children(1), &[2]);
    assert_eq!(
        forest.children(3),
        &[] as &[usize],
        "the second root is a leaf"
    );
    assert_eq!(forest.depth(0), Some(0));
    assert_eq!(forest.depth(2), Some(2));
    assert_eq!(forest.depth(4), None);
    assert_eq!(
        forest.preorder(),
        vec![0, 1, 2, 3],
        "one tree after another, roots in file order"
    );
}

#[test]
fn the_forest_refuses_a_parent_past_the_bone_list() {
    let bones = [("a", Some(0)), ("b", Some(3))];
    let doc = BorDocument::parse(authored_bor(&bones).as_bytes()).unwrap();
    let errors = doc.forest().expect_err("F = 3 is out of range");
    let text = errors.join("; ");
    assert!(text.contains("bone 1 ('b')"), "the bone is named: {text}");
    assert!(
        text.contains("outside [0, 2)"),
        "the range is named: {text}"
    );
}

#[test]
fn the_forest_refuses_a_cycle() {
    let bones = [("a", Some(2)), ("b", Some(0)), ("c", Some(1))];
    let doc = BorDocument::parse(authored_bor(&bones).as_bytes()).unwrap();
    let errors = doc.forest().expect_err("the links form a cycle");
    let text = errors.join("; ");
    assert!(
        text.contains("cycle"),
        "the failure names the cycle: {text}"
    );
}

#[test]
fn the_forest_refuses_a_missing_parent_link() {
    let bones = [("a", Some(-1)), ("b", None)];
    let doc = BorDocument::parse(authored_bor(&bones).as_bytes()).unwrap();
    let errors = doc
        .forest()
        .expect_err("a missing F has no place in the forest");
    let text = errors.join("; ");
    assert!(text.contains("bone 1 ('b')"), "the bone is named: {text}");
    assert!(
        text.contains("no F record"),
        "the missing record is named: {text}"
    );
}

#[test]
fn the_forest_refuses_a_link_below_minus_one() {
    let bones = [("a", Some(-2))];
    let doc = BorDocument::parse(authored_bor(&bones).as_bytes()).unwrap();
    let errors = doc
        .forest()
        .expect_err("F = -2 is neither a root nor a parent");
    assert!(errors.join("; ").contains("-2"), "{errors:?}");
}

#[test]
fn the_audit_refuses_an_id_that_is_not_the_file_order() {
    let text = authored_bor(MULTI_ROOT).replace("Id = 2", "Id = 9");
    let doc = BorDocument::parse(text.as_bytes()).unwrap();
    let errors = doc.audit().join("; ");
    assert!(
        errors.contains("bone 2 ('c'): Id is 9"),
        "the ordinal-id invariant is the binding's basis: {errors}"
    );
}

#[test]
fn equal_counts_bind_every_track_ordinally() {
    let bob = BobDocument::parse(&authored_bob(2)).unwrap();
    let bor =
        BorDocument::parse(authored_bor(&[("a", Some(-1)), ("b", Some(0))]).as_bytes()).unwrap();
    let pairing = sf_assets::bob::BorPairing::new("authored", bob, bor);
    assert_eq!(pairing.binding(), BobBinding::Ordinal { tracks: 2 });
    assert!(pairing.binding().is_bound());
    assert_eq!(pairing.binding().refusal_reason(), None);
}

#[test]
fn a_clip_with_fewer_tracks_than_bones_binds_ordinally() {
    let bob = BobDocument::parse(&authored_bob(1)).unwrap();
    let bor =
        BorDocument::parse(authored_bor(&[("a", Some(-1)), ("b", Some(0))]).as_bytes()).unwrap();
    let pairing = sf_assets::bob::BorPairing::new("authored", bob, bor);
    assert!(!pairing.counts_agree);
    assert_eq!(pairing.binding(), BobBinding::Ordinal { tracks: 1 });
}

#[test]
fn a_track_surplus_is_refused_with_both_counts() {
    let bob = BobDocument::parse(&authored_bob(3)).unwrap();
    let bor =
        BorDocument::parse(authored_bor(&[("a", Some(-1)), ("b", Some(0))]).as_bytes()).unwrap();
    let pairing = sf_assets::bob::BorPairing::new("authored", bob, bor);
    let binding = pairing.binding();
    assert_eq!(
        binding,
        BobBinding::Refused {
            tracks: 3,
            bones: 2
        }
    );
    assert!(!binding.is_bound());
    let reason = binding
        .refusal_reason()
        .expect("a refusal carries its reason");
    assert!(reason.contains("3 tracks"), "{reason}");
    assert!(reason.contains("2 bones"), "{reason}");
}

#[test]
fn the_forest_builder_does_not_accept_a_bone_list_it_cannot_index() {
    // The empty skeleton is a forest with no roots, and no index is valid.
    let empty: Vec<sf_assets::bor::BorBone> = Vec::new();
    let forest = BorForest::build(&empty).expect("an empty bone list closes trivially");
    assert_eq!(forest.root_count(), 0);
    assert_eq!(forest.bone_count(), 0);
    assert_eq!(forest.preorder(), Vec::<usize>::new());
}
