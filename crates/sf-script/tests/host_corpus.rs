// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus check: re-derive the host surface from the installation and require the committed
//! table to be exactly what the derivation produces today.
//!
//! The gate is `cargo run -q -p sf-script --example host_surface_scan`, which writes
//! `crates/sf-script/src/host_surface_table.rs`. This test runs the **same** derivation
//! (`sf_script::host_scan::derive`) over the same population and compares every field, so a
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
    HostShape, HOST_FUNCTIONS, HOST_NAMES, HOST_REGISTER_CLASSES, HOST_REGISTER_NAMES,
    HOST_SCALARS, HOST_SURFACE, HOST_TABLES,
};
use sf_script::host_scan::{derive, Derived};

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

/// Compare a derivation with the committed table, field by field.
fn compare(derived: &[Derived], table: &[sf_script::host::HostEntry]) -> Vec<String> {
    let mut mismatches: Vec<String> = Vec::new();
    if derived.len() != table.len() {
        mismatches.push(format!(
            "entry count: derived {} vs committed {}",
            derived.len(),
            table.len()
        ));
    }
    for (position, entry) in table.iter().enumerate() {
        let Some(found) = derived.get(position) else {
            mismatches.push(format!("entry {position} is missing from the derivation"));
            continue;
        };
        let same = found.name == entry.name
            && found.shape == entry.shape
            && found.evidence == entry.evidence
            && found.reads == entry.reads
            && found.calls == entry.calls
            && found.indexes == entry.indexes
            && found.values == entry.values
            && found.register == entry.register
            && found.register_class == entry.register_class;
        if !same {
            mismatches.push(format!(
                "entry {position}: derived {found:?} vs committed {entry:?}"
            ));
        }
    }
    mismatches
}

#[test]
fn the_generated_surface_reproduces_from_the_installation() {
    let (Some(install), Some(sources)) = (install_root(), source_root()) else {
        println!(
            "skip: the installation or the Lua corpus is absent (set SPELLFORCE_INSTALL / \
             SPELLFORCE_LUA)"
        );
        return;
    };

    let corpus = common::collect_chunks(&install);
    let scan = derive(&corpus.chunks, &sources);
    println!(
        "host-surface derivation: {} distinct chunks ({} source-shaped, {} unreadable, {} undump \
         failures); stdlib {}; read {}; written {}; unresolved {}; sources {} files, {} parsed, \
         {} failed",
        corpus.chunks.len(),
        corpus.source_entries,
        corpus.unreadable,
        scan.load_failures,
        scan.stdlib,
        scan.reads,
        scan.writes,
        scan.entries.len(),
        scan.sources.files,
        scan.sources.parsed,
        scan.sources.failed
    );

    // The population is the census's: 10,518 compiled chunks, 3,273 globals read, 3,104 written,
    // 765 unresolved. Pinned here so a shrunken read (a missing archive, a broken walk) cannot
    // make the comparison trivially pass.
    assert_eq!(corpus.chunks.len(), 10_518);
    assert_eq!(scan.stdlib, 47);
    assert_eq!(scan.reads, 3_273);
    assert_eq!(scan.writes, 3_104);
    assert_eq!(scan.entries.len(), 765);
    assert_eq!(scan.entries.len(), HOST_NAMES);
    assert_eq!(scan.sources.files, 10_523);
    assert_eq!(scan.sources.parsed, scan.sources.files);
    assert_eq!(scan.sources.failed, 0);

    let mismatches = compare(&scan.entries, &HOST_SURFACE);
    assert!(
        mismatches.is_empty(),
        "{} entries differ from the committed table; first few: {:?}",
        mismatches.len(),
        mismatches.iter().take(5).collect::<Vec<_>>()
    );

    // The counted constants must agree with the derivation, not just the rows.
    let functions = scan
        .entries
        .iter()
        .filter(|entry| entry.shape == HostShape::Function)
        .count();
    let tables = scan
        .entries
        .iter()
        .filter(|entry| entry.shape == HostShape::Table)
        .count();
    let scalars = scan
        .entries
        .iter()
        .filter(|entry| entry.shape == HostShape::Scalar)
        .count();
    assert_eq!(functions, HOST_FUNCTIONS);
    assert_eq!(tables, HOST_TABLES);
    assert_eq!(scalars, HOST_SCALARS);
    assert_eq!(scan.register_names, HOST_REGISTER_NAMES);
    assert_eq!(scan.register_classes, HOST_REGISTER_CLASSES);

    // The name set's definition, re-checked from the bytes: no entry is a standard-library
    // global and no entry is written by any shipped chunk. `dofile` is the worked example of
    // the subtraction: `script/tool_lua.lua` writes it, so a fresh chunk that calls it is
    // blocked by *load order*, not by a missing host binding.
    let stdlib = sf_script::host_scan::stdlib_names();
    let mut written: BTreeSet<String> = BTreeSet::new();
    for (key, bytes) in &corpus.chunks {
        let mut reads = std::collections::BTreeMap::new();
        if let Ok(proto) = sf_lua::undump(&format!("pak `{key}'"), bytes) {
            sf_script::host_scan::scan_globals(&proto, &mut reads, &mut written);
        }
    }
    for entry in &scan.entries {
        assert!(
            !stdlib.contains(&entry.name),
            "`{}' is a standard-library global",
            entry.name
        );
        assert!(
            !written.contains(&entry.name),
            "`{}' is written by a shipped chunk",
            entry.name
        );
    }
    assert!(written.contains("dofile"));
    assert!(stdlib.contains("print"));
    assert!(!scan.entries.iter().any(|entry| entry.name == "dofile"));
    assert!(!scan.entries.iter().any(|entry| entry.name == "print"));
}

#[test]
fn the_comparison_fails_on_a_seeded_difference() {
    // `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8: the corpus check above is only a check if it can fail. Seed two
    // differences into a copy of the committed table - a renamed entry and a moved count - and
    // require the comparison to name both. This runs without the corpus.
    let mut seeded: Vec<sf_script::host::HostEntry> = HOST_SURFACE.to_vec();
    let first = seeded.first_mut().expect("the table is not empty");
    let original = first.name;
    first.name = "NoSuchSeededName";
    let second = seeded.get_mut(1).expect("the table has a second entry");
    second.reads = second.reads.saturating_add(1);

    let derived: Vec<Derived> = HOST_SURFACE
        .iter()
        .map(|entry| Derived {
            name: entry.name.to_string(),
            shape: entry.shape,
            evidence: entry.evidence,
            reads: entry.reads,
            calls: entry.calls,
            indexes: entry.indexes,
            values: entry.values,
            register: entry.register,
            register_class: entry.register_class,
        })
        .collect();
    let mismatches = compare(&derived, &seeded);
    assert_eq!(
        mismatches.len(),
        2,
        "the seeded differences were not both seen: {mismatches:?}"
    );
    assert!(mismatches.iter().any(|m| m.contains("NoSuchSeededName")));
    assert!(mismatches.iter().any(|m| m.contains(original)));
}

#[test]
fn the_surface_is_derived_from_the_corpus_and_not_from_a_guess() {
    // A structural check that needs no installation: every entry's shape is explained by its
    // own counts, so no entry can claim a shape its evidence does not carry. The corpus test
    // above proves the counts; this proves the policy is applied consistently.
    for entry in HOST_SURFACE.iter() {
        let uses = sf_script::host_scan::Uses {
            call: entry.calls,
            index: entry.indexes,
            value: entry.values,
        };
        if entry.evidence == "source" {
            assert_ne!(
                uses,
                sf_script::host_scan::Uses::default(),
                "`{}' claims source evidence with no counted use",
                entry.name
            );
            let (expected, _) = sf_script::host_scan::shape_for(uses, 0, 0);
            assert_eq!(
                entry.shape, expected,
                "`{}' has an unexplained shape",
                entry.name
            );
        } else {
            // A fallback entry has no source use by definition; its shape came from the
            // bytecode instruction after the load, and the tag says so.
            assert_eq!(uses, sf_script::host_scan::Uses::default());
            assert_eq!(entry.evidence, "instruction");
        }
    }
}
