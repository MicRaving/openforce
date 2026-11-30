// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus check: re-derive the **constant-keyed table** surface from the installation and require
//! the committed table to be exactly what the derivation produces today.
//!
//! The gate is `cargo run -q -p sf-script --example table_surface_scan`, which writes
//! `crates/sf-script/src/table_surface_table.rs`. This test runs the **same** derivation over the
//! same population and compares every field, so a changed chunk or a changed flow fails here
//! instead of drifting.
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
use sf_script::interproc_scan::{derive, DerivedTable, InterprocScan, MAX_TABLE_READ_NOTES};
use sf_script::table_surface_table::{
    TABLE_AMBIGUOUS_READS, TABLE_CLASSES_WITH_MEMBERS, TABLE_CONSTRUCTORS, TABLE_DYNAMIC_STORES,
    TABLE_EMPTY_READS, TABLE_ENTRIES, TABLE_FIELD_STORES, TABLE_LIST_STORES, TABLE_LITERAL_READS,
    TABLE_LITERAL_STORES, TABLE_MAP_STORES, TABLE_NAMED_GLOBALS, TABLE_NAMES, TABLE_SURFACE,
    TABLE_UNSTABLE_READS,
};

fn install_root() -> Option<PathBuf> {
    let root = common::install_root();
    root.is_dir().then_some(root)
}

/// Compare a derivation with the committed table, field by field.
fn compare(committed: &[sf_script::host::InstanceEntry], derived: &[DerivedTable]) -> Vec<String> {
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

fn print_semantics(scan: &InterprocScan, chunks: usize) {
    println!(
        "constant-keyed table derivation: chunks {chunks} (load failures {}); classes {}; entries \
         {} at {} classes ({} names; {} methods, {} functions, {} tables, {} values); via run {} / \
         named {}; local overlap {}, interprocedural overlap {}; constructors {}; named globals {}; \
         literal stores {} (settable {}, setlist {}, setmap {}); dynamic-key stores {}; \
         non-instance stores {}; nested table stores {}; tables passed {} / returned {} / \
         globalled {}; literal reads {} (run {}, named {}; empty {}, unstable {}, ambiguous {}); \
         dynamic-key reads {}; rounds {} (cap reached {}); corroborated {}",
        scan.load_failures,
        scan.classes,
        scan.table_count,
        scan.table_classes_with_members,
        scan.table_names,
        scan.table_methods,
        scan.table_functions,
        scan.table_tables,
        scan.table_scalars,
        scan.table_uses_run,
        scan.table_uses_named,
        scan.table_local_overlap,
        scan.table_interproc_overlap,
        scan.tables_created,
        scan.named_tables,
        scan.run_table_stores.saturating_add(scan.named_table_stores),
        scan.table_stores_settable,
        scan.table_stores_setlist,
        scan.table_stores_setmap,
        scan.table_dynamic_stores,
        scan.table_non_instance_stores,
        scan.nested_table_stores,
        scan.tables_passed,
        scan.tables_returned,
        scan.tables_globalled,
        scan.table_reads,
        scan.table_reads_run,
        scan.table_reads_named,
        scan.table_reads_empty,
        scan.table_reads_unstable,
        scan.table_reads_ambiguous,
        scan.table_dynamic_keys,
        scan.rounds,
        scan.refused_round_cap,
        scan.table_corroborated
    );
}

#[test]
fn the_generated_table_surface_reproduces_from_the_installation() {
    let Some(install) = install_root() else {
        println!("skip: the installation is absent (set SPELLFORCE_INSTALL)");
        return;
    };

    let classes = measured_classes();
    let corpus = common::collect_chunks(&install);
    let scan = derive(&classes, &corpus.chunks);
    print_semantics(&scan, corpus.chunks.len());

    // The population is pinned so a shrunken read cannot make the comparison trivially pass.
    assert_eq!(corpus.chunks.len(), 10_518);
    assert_eq!(scan.load_failures, 0);
    assert_eq!(classes.len(), 111);
    assert_eq!(scan.classes, 111);

    // The measured null, with the composition that explains it.
    assert_eq!(scan.table_entries.len(), TABLE_ENTRIES);
    assert_eq!(scan.table_entries.len(), 0);
    assert_eq!(scan.table_classes_with_members, TABLE_CLASSES_WITH_MEMBERS);
    assert_eq!(scan.table_names, TABLE_NAMES);
    assert_eq!(scan.tables_created, TABLE_CONSTRUCTORS);
    assert_eq!(scan.named_tables, TABLE_NAMED_GLOBALS);
    assert_eq!(
        scan.run_table_stores
            .saturating_add(scan.named_table_stores),
        TABLE_LITERAL_STORES
    );
    assert_eq!(scan.table_stores_settable, TABLE_FIELD_STORES);
    assert_eq!(scan.table_stores_setlist, TABLE_LIST_STORES);
    assert_eq!(scan.table_stores_setmap, TABLE_MAP_STORES);
    assert_eq!(scan.table_dynamic_stores, TABLE_DYNAMIC_STORES);
    assert_eq!(scan.table_reads, TABLE_LITERAL_READS);
    assert_eq!(scan.table_reads_empty, TABLE_EMPTY_READS);
    assert_eq!(scan.table_reads_unstable, TABLE_UNSTABLE_READS);
    assert_eq!(scan.table_reads_ambiguous, TABLE_AMBIGUOUS_READS);
    assert_eq!(
        scan.table_reads_empty
            .saturating_add(scan.table_reads_unstable)
            .saturating_add(scan.table_reads_ambiguous),
        scan.table_reads
    );

    // Bounded: the notes a reader checks are a bounded sample, not a second population.
    assert!(scan.table_read_notes.len() <= MAX_TABLE_READ_NOTES);
    assert!(!scan.refused_round_cap);

    let mismatches = compare(&TABLE_SURFACE, &scan.table_entries);
    assert!(
        mismatches.is_empty(),
        "{} entries differ from the committed table; first few: {:?}",
        mismatches.len(),
        mismatches.iter().take(5).collect::<Vec<_>>()
    );
}

/// `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8: the corpus comparison is only a check if it can fail. Seed a table entry
/// and two differences into a copy and require the comparison to name both. This runs without the
/// corpus.
#[test]
fn the_table_comparison_fails_on_a_seeded_difference() {
    let committed: Vec<sf_script::host::InstanceEntry> = TABLE_SURFACE.to_vec();
    // The committed table is empty today, so the seeded difference is an entry the derivation
    // invents: the comparison must report it.
    let invented = DerivedTable {
        entry: sf_script::instance_scan::DerivedInstance {
            class: "CDrwParticleMovie".to_string(),
            name: "NoSuchSeededTableMember".to_string(),
            shape: MemberShape::Method,
            evidence: "table",
            reads: 1,
            calls: 1,
            method_calls: 1,
            indexes: 0,
            values: 0,
            register: None,
        },
        via_run: 1,
        via_named: 0,
        corroborated_by_class_member: false,
        corroborated_by_register: false,
        corroborated_by_register_spelling: false,
    };
    let seeded_derived = vec![invented.clone()];
    let mismatches = compare(&committed, &seeded_derived);
    assert_eq!(mismatches.len(), 1, "the seeded entry was not seen");
    assert!(mismatches[0].contains("entry count: committed 0 vs derived 1"));

    // Now the same count and a renamed member: two differences, both named.
    let mut committed_one = vec![sf_script::host::InstanceEntry {
        class: "CDrwParticleMovie",
        name: "SetNumberOfParticles",
        shape: MemberShape::Method,
        evidence: "table",
        reads: 1,
        calls: 1,
        method_calls: 1,
        indexes: 0,
        values: 0,
        register: None,
    }];
    let mut derived_one = vec![invented];
    derived_one[0].entry.name = "SetNumberOfParticles".to_string();
    let clean = compare(&committed_one, &derived_one);
    assert!(
        clean.is_empty(),
        "the control case already differs: {clean:?}"
    );
    committed_one[0].name = "NoSuchSeededTableMember";
    derived_one[0].entry.reads = 2;
    let seeded = compare(&committed_one, &derived_one);
    assert_eq!(seeded.len(), 1, "the different entry was not named");
    assert!(seeded[0].contains("NoSuchSeededTableMember"));
    assert!(seeded[0].contains("reads: 2"));
}

/// Every member the table layer would carry must be explained by its own count and by a boundary
/// this layer can name. The table is empty today, so the rule is asserted over the population and
/// the shape of the check is exercised on a seeded entry in the unit tests.
#[test]
fn the_table_shape_is_derived_from_use_and_not_from_a_guess() {
    for entry in TABLE_SURFACE.iter() {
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
            entry.evidence.contains("table"),
            "`{}.{}' crossed no table boundary",
            entry.class,
            entry.name
        );
        assert!(matches!(
            entry.shape,
            MemberShape::Method | MemberShape::Function | MemberShape::Table | MemberShape::Scalar
        ));
    }
    assert_eq!(TABLE_SURFACE.len(), TABLE_ENTRIES);
}

#[test]
fn two_runs_over_the_same_chunks_are_equal() {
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
    assert!(first.rounds >= 1, "the sample exercised no round");
}

#[test]
fn an_empty_class_set_derives_nothing() {
    let scan = derive(&std::collections::BTreeSet::new(), &[]);
    assert!(scan.entries.is_empty());
    assert!(scan.table_entries.is_empty());
    assert_eq!(scan.classes, 0);
    assert_eq!(scan.chunks, 0);
    assert_eq!(scan.tables_created, 0);
    assert_eq!(scan.rounds, 0);
}
