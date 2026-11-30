// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus check: re-derive the instance surface from the installation and require the committed
//! table to be exactly what the derivation produces today.
//!
//! The gate is `cargo run -q -p sf-script --example instance_surface_scan`, which writes
//! `crates/sf-script/src/instance_surface_table.rs`. This test runs the **same** derivation
//! (`sf_script::instance_scan::derive`) over the same population and compares every field, so a
//! changed chunk or a changed flow fails here instead of drifting.
//!
//! It **skips** (does not fail) when the installation is absent, and prints its population and
//! read semantics with the numbers (`AGENTS.md` section 3, "Every number comes from the game data or an engine address").
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

#[path = "../examples/common/mod.rs"]
mod common;

use std::path::PathBuf;

use sf_script::host::MemberShape;
use sf_script::instance_scan::{
    derive, measured_classes, DerivedInstance, InstanceScan, InstanceUses,
};
use sf_script::instance_surface_table::{
    INSTANCE_CLASSES, INSTANCE_CLASS_COUNT, INSTANCE_ENTRIES, INSTANCE_SURFACE,
};

fn install_root() -> Option<PathBuf> {
    let root = common::install_root();
    root.is_dir().then_some(root)
}

/// Compare a derivation with the committed table, field by field.
fn compare(
    committed: &[sf_script::host::InstanceEntry],
    derived: &[DerivedInstance],
) -> Vec<String> {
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
        let same = found.class == entry.class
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
fn the_generated_instance_surface_reproduces_from_the_installation() {
    let Some(install) = install_root() else {
        println!("skip: the installation is absent (set SPELLFORCE_INSTALL)");
        return;
    };

    let classes = measured_classes();
    let corpus = common::collect_chunks(&install);
    let scan = derive(&classes, &corpus.chunks);
    println!(
        "instance-surface derivation: classes {}; members {} at {} classes ({} distinct names); \
         chunks {} ({} undump failures); constructors {} (local {} / direct {} / global {} / \
         argument {} / return {} / table {} / dropped {}); dynamic {}; registered {}; written {}",
        scan.classes,
        scan.entries.len(),
        scan.classes_with_members,
        scan.names,
        corpus.chunks.len(),
        scan.load_failures,
        scan.constructors,
        scan.local_bindings,
        scan.direct_chains,
        scan.escapes_global,
        scan.escapes_argument,
        scan.escapes_return,
        scan.escapes_table,
        scan.escapes_dropped,
        scan.dynamic_indexes,
        scan.registered,
        scan.written
    );

    // The population is pinned so a shrunken read (a missing archive, a broken walk) cannot make
    // the comparison trivially pass.
    assert_eq!(corpus.chunks.len(), 10_518);
    assert_eq!(scan.load_failures, 0);
    assert_eq!(classes.len(), INSTANCE_CLASS_COUNT);
    assert_eq!(classes.len(), 111);
    assert_eq!(
        classes.iter().map(|s| s.as_str()).collect::<Vec<_>>(),
        INSTANCE_CLASSES.to_vec()
    );
    assert_eq!(scan.entries.len(), INSTANCE_ENTRIES);
    assert_eq!(scan.entries.len(), 14);
    assert_eq!(scan.classes_with_members, 13);
    assert_eq!(scan.names, 7);
    assert_eq!(scan.methods, 14);
    assert_eq!(scan.functions, 0);
    assert_eq!(scan.tables, 0);
    assert_eq!(scan.scalars, 0);
    assert_eq!(scan.constructors, 413);
    assert_eq!(scan.local_bindings, 1);
    assert_eq!(scan.direct_chains, 24);
    assert_eq!(scan.escapes_global, 13);
    assert_eq!(scan.escapes_argument, 128);
    assert_eq!(scan.escapes_return, 52);
    assert_eq!(scan.escapes_table, 204);
    assert_eq!(scan.escapes_dropped, 2);
    assert_eq!(scan.dynamic_indexes, 0);
    assert_eq!(scan.written, 0);
    assert_eq!(scan.registered, 0);
    assert_eq!(scan.mixed, 0);

    let mismatches = compare(&INSTANCE_SURFACE, &scan.entries);
    assert!(
        mismatches.is_empty(),
        "{} entries differ from the committed table; first few: {:?}",
        mismatches.len(),
        mismatches.iter().take(5).collect::<Vec<_>>()
    );
}

#[test]
fn the_instance_comparison_fails_on_a_seeded_difference() {
    // `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8: the corpus check above is only a check if it can fail. Seed two
    // differences into a copy of the committed table - a renamed member and a moved count - and
    // require the comparison to name both. This runs without the corpus.
    let mut seeded: Vec<sf_script::host::InstanceEntry> = INSTANCE_SURFACE.to_vec();
    let first = seeded.first_mut().expect("the table is not empty");
    let original = first.name;
    first.name = "NoSuchSeededInstanceMember";
    let second = seeded.get_mut(1).expect("the table has a second entry");
    second.calls = second.calls.saturating_add(1);

    let derived: Vec<DerivedInstance> = INSTANCE_SURFACE
        .iter()
        .map(|entry| DerivedInstance {
            class: entry.class.to_string(),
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
    assert!(mismatches
        .iter()
        .any(|m| m.contains("NoSuchSeededInstanceMember")));
    assert!(mismatches.iter().any(|m| m.contains(original)));
}

#[test]
fn the_instance_shape_is_derived_from_use_and_not_from_a_guess() {
    // A structural check that needs no installation: every entry's shape is explained by its own
    // counts, so no entry can claim a shape its evidence does not carry.
    for entry in INSTANCE_SURFACE.iter() {
        let uses = InstanceUses {
            calls: entry.calls,
            method_calls: entry.method_calls,
            indexes: entry.indexes,
            values: entry.values,
            writes: 0,
        };
        assert!(
            uses.has_use(),
            "`{}.{}' has no counted use",
            entry.class,
            entry.name
        );
        let (expected, tag) = sf_script::instance_scan::shape_for(uses);
        assert_eq!(
            entry.shape, expected,
            "`{}.{}' has an unexplained shape",
            entry.class, entry.name
        );
        assert_eq!(tag, "flow");
    }

    let methods = INSTANCE_SURFACE
        .iter()
        .filter(|entry| entry.shape == MemberShape::Method)
        .count();
    let functions = INSTANCE_SURFACE
        .iter()
        .filter(|entry| entry.shape == MemberShape::Function)
        .count();
    let tables = INSTANCE_SURFACE
        .iter()
        .filter(|entry| entry.shape == MemberShape::Table)
        .count();
    let scalars = INSTANCE_SURFACE
        .iter()
        .filter(|entry| entry.shape == MemberShape::Scalar)
        .count();
    assert_eq!(methods + functions + tables + scalars, INSTANCE_ENTRIES);
    assert_eq!((methods, functions, tables, scalars), (14, 0, 0, 0));
}

/// A derivation over an empty class set is empty, not an error: the instrument must not invent an
/// entry when there is nothing to root it at.
#[test]
fn an_empty_class_set_derives_nothing() {
    let scan: InstanceScan = derive(&std::collections::BTreeSet::new(), &[]);
    assert!(scan.entries.is_empty());
    assert_eq!(scan.classes, 0);
    assert_eq!(scan.chunks, 0);
    assert_eq!(scan.constructors, 0);
}
