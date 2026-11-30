// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus check: re-derive the **interprocedural** instance surface from the installation and
//! require the committed table to be exactly what the derivation produces today.
//!
//! The gate is `cargo run -q -p sf-script --example interproc_surface_scan`, which writes
//! `crates/sf-script/src/interproc_surface_table.rs`. This test runs the **same** derivation
//! (`sf_script::interproc_scan::derive`) over the same population and compares every field, so a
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
use sf_script::instance_scan::measured_classes;
use sf_script::interproc_scan::{derive, DerivedInterproc, InterprocScan, MAX_INTERPROC_ROUNDS};
use sf_script::interproc_surface_table::{
    INTERPROC_CLASSES_WITH_MEMBERS, INTERPROC_ENTRIES, INTERPROC_METHODS, INTERPROC_NAMES,
    INTERPROC_SURFACE, INTERPROC_VIA_GLOBAL, INTERPROC_VIA_PARAMETER, INTERPROC_VIA_RETURN,
};

fn install_root() -> Option<PathBuf> {
    let root = common::install_root();
    root.is_dir().then_some(root)
}

/// Compare a derivation with the committed table, field by field.
fn compare(
    committed: &[sf_script::host::InstanceEntry],
    derived: &[DerivedInterproc],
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
        let same = found.entry.class == entry.class
            && found.entry.name == entry.name
            && found.entry.shape == entry.shape
            && found.entry.evidence == entry.evidence
            && found.entry.reads == entry.reads
            && found.entry.calls == entry.calls
            && found.entry.method_calls == entry.method_calls
            && found.entry.indexes == entry.indexes
            && found.entry.values == entry.values
            && found.entry.register == entry.register;
        if !same {
            mismatches.push(format!(
                "entry {position}: committed {entry:?} vs derived {found:?}"
            ));
        }
    }
    mismatches
}

fn print_semantics(scan: &InterprocScan, chunks: usize, load_failures: usize) {
    println!(
        "interprocedural derivation: chunks {chunks} (load failures {load_failures}); classes {}; \
         entries {} at {} classes ({} distinct names; {} methods, {} functions, {} tables, {} \
         values); via return {} / parameter {} / global {}; local overlap {}; constructors {} \
         (local {}, direct {}, dynamic {}); global functions {} (ambiguous {}), calls resolved {} \
         (ambiguous {}); functions with a return {} over {} classes; parameter slots {} ({} unique, \
         {} ambiguous); ambiguous index uses {}; unresolved parameter index uses {}; rounds {} \
         (cap reached {}); corroborated {} (class member {}, register {}, register spelling {})",
        scan.classes,
        scan.entries.len(),
        scan.classes_with_members,
        scan.names,
        scan.methods,
        scan.functions,
        scan.tables,
        scan.scalars,
        scan.uses_via_return,
        scan.uses_via_parameter,
        scan.uses_via_global,
        scan.local_overlap,
        scan.constructors,
        scan.local_bindings,
        scan.direct_chains,
        scan.dynamic_indexes,
        scan.global_functions,
        scan.ambiguous_globals,
        scan.calls_resolved,
        scan.ambiguous_calls,
        scan.functions_with_returns,
        scan.returned_classes,
        scan.parameter_slots,
        scan.parameter_slots_unique,
        scan.parameter_slots_ambiguous,
        scan.ambiguous_indexes,
        scan.unresolved_parameter_indexes,
        scan.rounds,
        scan.refused_round_cap,
        scan.corroborated,
        scan.corroborated_by_class_member,
        scan.corroborated_by_register,
        scan.corroborated_by_register_spelling
    );
}

#[test]
fn the_generated_interproc_surface_reproduces_from_the_installation() {
    let Some(install) = install_root() else {
        println!("skip: the installation is absent (set SPELLFORCE_INSTALL)");
        return;
    };

    let classes = measured_classes();
    let corpus = common::collect_chunks(&install);
    let scan = derive(&classes, &corpus.chunks);
    print_semantics(&scan, corpus.chunks.len(), scan.load_failures);

    // The population is pinned so a shrunken read (a missing archive, a broken walk) cannot make
    // the comparison trivially pass.
    assert_eq!(corpus.chunks.len(), 10_518);
    assert_eq!(scan.load_failures, 0);
    assert_eq!(classes.len(), 111);
    assert_eq!(scan.classes, 111);
    assert_eq!(scan.entries.len(), INTERPROC_ENTRIES);
    assert_eq!(scan.entries.len(), 3);
    assert_eq!(scan.classes_with_members, INTERPROC_CLASSES_WITH_MEMBERS);
    assert_eq!(scan.classes_with_members, 3);
    assert_eq!(scan.names, INTERPROC_NAMES);
    assert_eq!(scan.names, 3);
    assert_eq!(scan.methods, INTERPROC_METHODS);
    assert_eq!(scan.methods, 3);
    assert_eq!(scan.functions, 0);
    assert_eq!(scan.tables, 0);
    assert_eq!(scan.scalars, 0);

    // The boundary split, the local overlap and the fixed point's shape.
    assert_eq!(
        scan.entries.iter().filter(|e| e.via_return > 0).count(),
        INTERPROC_VIA_RETURN
    );
    assert_eq!(
        scan.entries.iter().filter(|e| e.via_parameter > 0).count(),
        INTERPROC_VIA_PARAMETER
    );
    assert_eq!(
        scan.entries.iter().filter(|e| e.via_global > 0).count(),
        INTERPROC_VIA_GLOBAL
    );
    assert_eq!(
        (
            INTERPROC_VIA_RETURN,
            INTERPROC_VIA_PARAMETER,
            INTERPROC_VIA_GLOBAL
        ),
        (1, 0, 2)
    );
    assert_eq!(scan.local_overlap, 0);
    assert_eq!(scan.constructors, 413);
    assert_eq!(scan.global_instances, 14);
    assert_eq!(scan.functions_with_returns, 54);
    assert_eq!(scan.parameter_slots, 11);
    assert_eq!(scan.parameter_slots_unique, 4);
    assert_eq!(scan.ambiguous_globals, 34);
    assert_eq!(scan.calls_resolved, 699_185);
    assert!(scan.rounds <= MAX_INTERPROC_ROUNDS);
    assert!(!scan.refused_round_cap);

    let mismatches = compare(&INTERPROC_SURFACE, &scan.entries);
    assert!(
        mismatches.is_empty(),
        "{} entries differ from the committed table; first few: {:?}",
        mismatches.len(),
        mismatches.iter().take(5).collect::<Vec<_>>()
    );
}

#[test]
fn the_interproc_comparison_fails_on_a_seeded_difference() {
    // `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8: the corpus check above is only a check if it can fail. Seed two
    // differences into a copy of the committed table - a renamed member and a moved count - and
    // require the comparison to name both. This runs without the corpus.
    let mut seeded: Vec<sf_script::host::InstanceEntry> = INTERPROC_SURFACE.to_vec();
    let first = seeded.first_mut().expect("the table is not empty");
    let original = first.name;
    first.name = "NoSuchSeededInterprocMember";
    let second = seeded.get_mut(1).expect("the table has a second entry");
    second.calls = second.calls.saturating_add(1);

    let derived: Vec<DerivedInterproc> = INTERPROC_SURFACE
        .iter()
        .map(|entry| DerivedInterproc {
            entry: sf_script::instance_scan::DerivedInstance {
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
            },
            via_return: 0,
            via_parameter: 0,
            via_global: 0,
            corroborated_by_class_member: false,
            corroborated_by_register: false,
            corroborated_by_register_spelling: false,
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
        .any(|m| m.contains("NoSuchSeededInterprocMember")));
    assert!(mismatches.iter().any(|m| m.contains(original)));
}

#[test]
fn the_interproc_shape_is_derived_from_use_and_not_from_a_guess() {
    for entry in INTERPROC_SURFACE.iter() {
        let uses = sf_script::instance_scan::InstanceUses {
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
        assert!(
            !entry.evidence.is_empty(),
            "`{}.{}' crossed no boundary this layer can name",
            entry.class,
            entry.name
        );
        assert!(matches!(
            entry.shape,
            MemberShape::Method | MemberShape::Function | MemberShape::Table | MemberShape::Scalar
        ));
    }
}

#[test]
fn two_runs_over_the_same_chunks_are_equal() {
    // The fixed point is monotone over BTree maps, so it has no order freedom to leave; this
    // test makes that a fact about the corpus, not a claim in a comment. A sample keeps the
    // gate fast; the full derivation is compared field by field above.
    let Some(install) = install_root() else {
        println!("skip: the installation is absent (set SPELLFORCE_INSTALL)");
        return;
    };
    let classes = measured_classes();
    let corpus = common::collect_chunks(&install);
    let sample: Vec<(String, Vec<u8>)> = corpus.chunks.into_iter().take(2_000).collect();
    let first = derive(&classes, &sample);
    let second = derive(&classes, &sample);
    assert_eq!(first, second, "two runs over the same chunks disagree");
    assert!(
        first.rounds >= 1,
        "the sample exercised no fixed point round"
    );
}

#[test]
fn an_empty_class_set_derives_nothing() {
    let scan = derive(&std::collections::BTreeSet::new(), &[]);
    assert!(scan.entries.is_empty());
    assert_eq!(scan.classes, 0);
    assert_eq!(scan.chunks, 0);
    assert_eq!(scan.constructors, 0);
    assert_eq!(scan.rounds, 0);
}
