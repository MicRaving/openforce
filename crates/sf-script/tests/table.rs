// SPDX-License-Identifier: GPL-3.0-or-later
//! The constant-keyed table layer's tests: the table is consistent with its own counts, it adds
//! no name to the two earlier layers, and the loss is the measured null this corpus produces.
//!
//! The layer's population is in `tests/table_corpus.rs`, which re-derives it from the
//! installation. These tests need no corpus, so they run everywhere.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::rc::Rc;

use sf_lua::{State, Value};
use sf_script::host::{self, HostApi, MemberShape, StubHost};

fn run(st: &mut State, src: &str) -> Result<Vec<Value>, sf_lua::LuaError> {
    sf_lua::run(st, "file `table.lua'", src.as_bytes())
}

/// A standard-library state with the wave W install: local + interprocedural instance members.
fn with_interproc_layer() -> State {
    let mut st = State::new();
    sf_lua::install(&mut st);
    host::install_interproc_instances(&mut st, Rc::new(StubHost::new())).unwrap();
    st
}

/// A standard-library state with the full install, table layer included.
fn with_table_layer() -> State {
    let mut st = State::new();
    sf_lua::install(&mut st);
    host::install(&mut st, Rc::new(StubHost::new())).unwrap();
    st
}

#[test]
fn the_table_census_matches_its_own_table() {
    let counted = sf_script::instance_surface_table::census(&host::TABLE_SURFACE);
    assert_eq!(counted.members, host::TABLE_ENTRIES);
    assert_eq!(counted.methods, host::TABLE_METHODS);
    assert_eq!(counted.functions, host::TABLE_FUNCTIONS);
    assert_eq!(counted.tables, host::TABLE_TABLES);
    assert_eq!(counted.scalars, host::TABLE_SCALARS);
    assert_eq!(counted.classes, host::TABLE_CLASSES_WITH_MEMBERS);
    assert_eq!(host::TABLE_SURFACE.len(), host::TABLE_ENTRIES);
    assert_eq!(
        counted.methods + counted.functions + counted.tables + counted.scalars,
        host::TABLE_ENTRIES
    );
    assert_eq!(
        host::TABLE_VIA_RUN + host::TABLE_VIA_NAMED,
        host::TABLE_SURFACE
            .iter()
            .filter(|entry| entry.evidence.contains("table"))
            .count()
    );
}

/// The result this wave measured, pinned: **zero** members, and the composition that says why.
///
/// This is the negative control on the null. If any counter moves, the evidence file's numbers
/// are stale and this test says so instead of letting a changed corpus pass silently.
#[test]
fn the_table_layer_is_empty_and_the_composition_says_why() {
    assert_eq!(host::TABLE_ENTRIES, 0, "a table member was measured");
    assert_eq!(host::TABLE_CLASSES_WITH_MEMBERS, 0);
    assert_eq!(host::TABLE_NAMES, 0);
    assert_eq!(host::TABLE_CORROBORATED, 0);
    assert!(host::TABLE_SURFACE.is_empty());

    // Instances do reach literal keys - overwhelmingly through list constructors, which are
    // whole tables passed on, not fields read back.
    assert_eq!(host::TABLE_LITERAL_STORES, 180_574);
    assert_eq!(
        host::TABLE_FIELD_STORES,
        0,
        "`t.k = X:new()` stores appeared"
    );
    assert_eq!(host::TABLE_LIST_STORES, 180_510);
    assert_eq!(host::TABLE_MAP_STORES, 64);
    assert_eq!(host::TABLE_DYNAMIC_STORES, 14_683);
    assert_eq!(
        host::TABLE_FIELD_STORES + host::TABLE_LIST_STORES + host::TABLE_MAP_STORES,
        host::TABLE_LITERAL_STORES
    );

    // Reads exist, but never land on an instance store.
    assert_eq!(host::TABLE_LITERAL_READS, 1_069);
    assert_eq!(
        host::TABLE_EMPTY_READS + host::TABLE_UNSTABLE_READS + host::TABLE_AMBIGUOUS_READS,
        host::TABLE_LITERAL_READS,
        "a literal read resolved; the null is no longer the measurement"
    );
    assert_eq!(host::TABLE_AMBIGUOUS_READS, 0);

    // The tables leave the flow: passed on as whole values, or stored in a global.
    let named_globals = host::TABLE_NAMED_GLOBALS;
    let constructors = host::TABLE_CONSTRUCTORS;
    assert!(named_globals > 0);
    assert!(constructors > 0);
}

/// The layer adds no name: every member reachable before is reachable now, with the same value,
/// and no class gains a member from this layer in this corpus.
#[test]
fn the_table_layer_adds_no_name_to_the_earlier_layers() {
    assert!(host::TABLE_SURFACE.is_empty());
    // Every local and interprocedural entry answers identically from the shared lookup.
    for entry in host::INSTANCE_SURFACE
        .iter()
        .chain(host::INTERPROC_SURFACE.iter())
    {
        let found = host::find_instance_member(entry.class, entry.name)
            .expect("a measured member is in the shared lookup");
        assert_eq!(found.name, entry.name);
        assert_eq!(found.class, entry.class);
    }

    // The same probe under both installs: a `new` object carries the same members.
    let probe = |class: &str, name: &str| format!("return type({class}:new().{name})");
    let mut before = with_interproc_layer();
    let mut after = with_table_layer();
    for entry in host::INSTANCE_SURFACE
        .iter()
        .chain(host::INTERPROC_SURFACE.iter())
    {
        let script = probe(entry.class, entry.name);
        let a = run(&mut before, &script).unwrap();
        let b = run(&mut after, &script).unwrap();
        assert_eq!(
            a.first().map(|v| v.type_name()),
            b.first().map(|v| v.type_name()),
            "`{}.{}' changed between the installs",
            entry.class,
            entry.name
        );
    }
}

/// A name no layer measured is still a named refusal, and a near miss is not silently answered.
#[test]
fn an_unknown_table_member_is_still_a_named_refusal() {
    let stub = StubHost::new();
    let err = stub
        .instance_member(
            "CDrwParticleMovie",
            "SetNumberOfParticle",
            &[],
            MemberShape::Method,
        )
        .unwrap_err();
    assert!(
        err.message
            .starts_with("host instance member not in the surface: `SetNumberOfParticle'"),
        "unexpected message: {}",
        err.message
    );
    assert!(err.message.contains("`CDrwParticleMovie'"));
    // The control: the measured spelling answers.
    assert!(stub
        .instance_member(
            "CDrwParticleMovie",
            "SetNumberOfParticles",
            &[],
            MemberShape::Method
        )
        .is_ok());

    // A table-carried name that this corpus never measured is not in the surface either: the
    // empty table is a measurement, not a wildcard.
    assert!(host::find_instance_member("CDrwParticleMovie", "PartName").is_none());
    assert!(stub
        .instance_member("CDrwParticleMovie", "PartName", &[], MemberShape::Method)
        .is_err());
}

#[test]
fn the_table_layer_touches_no_global_and_no_member() {
    let mut before = State::new();
    sf_lua::install(&mut before);
    let from = host::install_interproc_instances(&mut before, Rc::new(StubHost::new())).unwrap();

    let mut after = State::new();
    sf_lua::install(&mut after);
    let to = host::install(&mut after, Rc::new(StubHost::new())).unwrap();

    // The layer changes only the contents of the objects `new` builds. With an empty table that
    // is not even observable in the report, which must stay equal.
    assert_eq!(from, to);
    assert_eq!(to.instance_factories, host::INSTANCE_CLASS_COUNT);
    assert!(to.accounted_for());
}

#[test]
fn two_table_installs_are_equal() {
    let entry = host::INTERPROC_SURFACE
        .iter()
        .find(|entry| entry.evidence.contains("return"))
        .expect("the interprocedural layer carries a returned member");
    let script = format!(
        "local a = {}:new() local b = {}:new() return type(a.{}), a == b",
        entry.class, entry.class, entry.name
    );
    let mut first = with_table_layer();
    let mut second = with_table_layer();
    let a = run(&mut first, &script).unwrap();
    let b = run(&mut second, &script).unwrap();
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(b.iter()) {
        assert_eq!(x.type_name(), y.type_name());
        assert_eq!(
            x.to_bytes().map(|v| v.to_vec()),
            y.to_bytes().map(|v| v.to_vec())
        );
    }
}

/// The table layer's arity policy: a table entry has no decoded count unless the register carries
/// the same class and member. There are no entries today, so the test states the rule and checks
/// it over an empty population rather than pretending a count exists.
#[test]
fn no_table_member_claims_a_decoded_arity() {
    let mut checked = 0usize;
    for entry in host::TABLE_SURFACE.iter() {
        assert!(
            !host::instance_arity(entry.class, entry.name).is_known(),
            "`{}.{}' claims a decoded arity without a register entry",
            entry.class,
            entry.name
        );
        checked = checked.saturating_add(1);
    }
    assert_eq!(checked, host::TABLE_ENTRIES);
}
