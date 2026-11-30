// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus check: re-derive the member surface from the installation and require the committed
//! table to be exactly what the derivation produces today.
//!
//! The gate is `cargo run -q -p sf-script --example member_surface_scan`, which writes
//! `crates/sf-script/src/member_surface_table.rs`. This test runs the **same** derivation
//! (`sf_script::member_scan::derive`) over the same population and compares every field, so a
//! changed chunk, a changed script, or a changed scan fails here instead of drifting.
//!
//! It **skips** (does not fail) when the installation or the source corpus is absent, and prints
//! its population and read semantics with the numbers (`AGENTS.md` section 3, "Every number comes from the game data or an engine address").
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[path = "../examples/common/mod.rs"]
mod common;

use std::collections::BTreeSet;
use std::path::PathBuf;

use sf_script::host::{
    HostShape, MemberEntry, MemberShape, HOST_SURFACE, HOST_TABLES, MEMBER_ENTRIES,
    MEMBER_OWNER_PATHS, MEMBER_SURFACE,
};
use sf_script::member_scan::{derive, DerivedMember, MemberScan, MemberUses};

/// The installation named by the environment, else the tree this machine carries.
fn install_root() -> Option<PathBuf> {
    let root = common::install_root();
    root.is_dir().then_some(root)
}

/// The source corpus named by the environment, else the tree this machine carries.
fn source_root() -> Option<PathBuf> {
    let root = common::source_root();
    root.is_dir().then_some(root)
}

/// The owners the member scan roots at: the table-shaped host globals, read from the committed
/// table rather than written here, so the two surfaces cannot disagree about who an owner is.
fn owners() -> BTreeSet<String> {
    HOST_SURFACE
        .iter()
        .filter(|entry| entry.shape == HostShape::Table)
        .map(|entry| entry.name.to_string())
        .collect()
}

/// Compare a derivation with the committed table, field by field.
fn compare(committed: &[MemberEntry], derived: &[DerivedMember]) -> Vec<String> {
    let mut mismatches: Vec<String> = Vec::new();
    if committed.len() != derived.len() {
        mismatches.push(format!(
            "entry count: committed {} vs derived {}",
            committed.len(),
            derived.len()
        ));
    }
    for (position, entry) in committed.iter().enumerate() {
        let Some(found) = derived.get(position) else {
            mismatches.push(format!("entry {position} is missing from the derivation"));
            continue;
        };
        let same = found.owner == entry.owner
            && found.name == entry.name
            && found.shape == entry.shape
            && found.evidence == entry.evidence
            && found.reads == entry.reads
            && found.calls == entry.calls
            && found.method_calls == entry.method_calls
            && found.indexes == entry.indexes
            && found.values == entry.values
            && found.register == entry.register;
        if !same {
            mismatches.push(format!(
                "entry {position}: committed {entry:?} vs derived {found:?}"
            ));
        }
    }
    mismatches
}

#[test]
fn the_generated_member_surface_reproduces_from_the_installation() {
    let (Some(install), Some(sources)) = (install_root(), source_root()) else {
        println!(
            "skip: the installation or the Lua corpus is absent (set SPELLFORCE_INSTALL / \
             SPELLFORCE_LUA)"
        );
        return;
    };

    let owners = owners();
    let corpus = common::collect_chunks(&install);
    let scan = derive(&owners, &sources, &corpus.chunks);
    println!(
        "member-surface derivation: owners {}; members {} at {} owner paths (deepest {}); \
         sources {} files, {} parsed, {} failed; chunks {} ({} undump failures); dynamic \
         indexes {}; orphans {}",
        scan.owners,
        scan.entries.len(),
        scan.paths,
        scan.depth,
        scan.sources.files,
        scan.sources.parsed,
        scan.sources.failed,
        corpus.chunks.len(),
        scan.load_failures,
        scan.dynamic_indexes,
        scan.orphans
    );

    // The population is pinned so a shrunken read (a missing archive, a broken walk) cannot
    // make the comparison trivially pass.
    assert_eq!(owners.len(), HOST_TABLES);
    assert_eq!(owners.len(), 126);
    assert_eq!(corpus.chunks.len(), 10_518);
    assert_eq!(scan.sources.files, 10_523);
    assert_eq!(scan.sources.parsed, scan.sources.files);
    assert_eq!(scan.sources.failed, 0);
    assert_eq!(scan.load_failures, 0);
    assert_eq!(scan.entries.len(), MEMBER_ENTRIES);
    assert_eq!(scan.entries.len(), 186);
    assert_eq!(scan.paths, MEMBER_OWNER_PATHS);
    assert_eq!(scan.depth, 1);
    assert_eq!(scan.orphans, 0, "a member path skipped a level");
    assert_eq!(scan.without_source_evidence, 0);
    assert_eq!(scan.dynamic_indexes, 1);
    assert_eq!(scan.dynamic_owners, 1);
    assert_eq!(scan.register_members, 0);
    assert_eq!(scan.written, 2, "two members are defined by a source");
    assert_eq!(scan.written_only, 0);

    let mismatches = compare(&MEMBER_SURFACE, &scan.entries);
    assert!(
        mismatches.is_empty(),
        "{} entries differ from the committed table; first few: {:?}",
        mismatches.len(),
        mismatches.iter().take(5).collect::<Vec<_>>()
    );
}

#[test]
fn the_member_comparison_fails_on_a_seeded_difference() {
    // `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8: the corpus check above is only a check if it can fail. Seed two
    // differences into a copy of the committed table - a renamed member and a moved count - and
    // require the comparison to name both. This runs without the corpus.
    let mut seeded: Vec<MemberEntry> = MEMBER_SURFACE.to_vec();
    let first = seeded.first_mut().expect("the table is not empty");
    let original = first.name;
    first.name = "NoSuchSeededMember";
    let second = seeded.get_mut(1).expect("the table has a second entry");
    second.calls = second.calls.saturating_add(1);

    let derived: Vec<DerivedMember> = MEMBER_SURFACE
        .iter()
        .map(|entry| DerivedMember {
            owner: entry.owner.to_string(),
            name: entry.name.to_string(),
            shape: entry.shape,
            evidence: entry.evidence,
            reads: entry.reads,
            calls: entry.calls,
            method_calls: entry.method_calls,
            indexes: entry.indexes,
            values: entry.values,
            register: entry.register,
        })
        .collect();
    let mismatches = compare(&seeded, &derived);
    assert_eq!(
        mismatches.len(),
        2,
        "the seeded differences were not both seen: {mismatches:?}"
    );
    assert!(mismatches.iter().any(|m| m.contains("NoSuchSeededMember")));
    assert!(mismatches.iter().any(|m| m.contains(original)));
}

#[test]
fn the_member_shape_is_derived_from_use_and_not_from_a_guess() {
    // A structural check that needs no installation: every entry's shape is explained by its
    // own counts, so no entry can claim a shape its evidence does not carry. The corpus test
    // above proves the counts; this proves the policy is applied consistently.
    for entry in MEMBER_SURFACE.iter() {
        let uses = MemberUses {
            calls: entry.calls,
            method_calls: entry.method_calls,
            indexes: entry.indexes,
            values: entry.values,
            reads: entry.reads,
            ..MemberUses::default()
        };
        if entry.evidence == "source" {
            assert!(
                uses.has_source_use(),
                "`{}.{}' claims source evidence with no counted use",
                entry.owner,
                entry.name
            );
            let (expected, tag) = sf_script::member_scan::shape_for(uses);
            assert_eq!(
                entry.shape, expected,
                "`{}.{}' has an unexplained shape",
                entry.owner, entry.name
            );
            assert_eq!(tag, "source");
        } else {
            assert_eq!(
                uses,
                MemberUses::default(),
                "`{}.{}' has a source use tagged otherwise",
                entry.owner,
                entry.name
            );
        }
    }

    // The shape split the report quotes, counted from the slice rather than from the constants.
    let methods = MEMBER_SURFACE
        .iter()
        .filter(|entry| entry.shape == MemberShape::Method)
        .count();
    let functions = MEMBER_SURFACE
        .iter()
        .filter(|entry| entry.shape == MemberShape::Function)
        .count();
    let tables = MEMBER_SURFACE
        .iter()
        .filter(|entry| entry.shape == MemberShape::Table)
        .count();
    let scalars = MEMBER_SURFACE
        .iter()
        .filter(|entry| entry.shape == MemberShape::Scalar)
        .count();
    assert_eq!(methods + functions + tables + scalars, MEMBER_ENTRIES);
    assert_eq!((methods, functions, tables, scalars), (152, 1, 0, 33));
}

/// A member scan of an empty population is empty, not an error: the derivation must not invent an
/// entry when there is nothing to root it at.
#[test]
fn an_empty_owner_set_derives_nothing() {
    let scan: MemberScan = derive(&BTreeSet::new(), &PathBuf::new(), &[]);
    assert!(scan.entries.is_empty());
    assert_eq!(scan.paths, 0);
    assert_eq!(scan.owners, 0);
    assert_eq!(scan.orphans, 0);
}
