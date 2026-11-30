// SPDX-License-Identifier: GPL-3.0-or-later
//! The interprocedural instance surface's tests: the table's own consistency, the object the
//! installer builds from **both** layers, the named refusals, and the promise that this layer
//! changes no global and no member.
//!
//! Every refusal has a matching success, so a check that cannot fail would be visible as a test
//! that passes for the wrong reason (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8). These tests need no corpus;
//! `tests/interproc_corpus.rs` re-derives the surface itself from the installation.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;
use std::rc::Rc;

use sf_lua::{State, Value};
use sf_script::host::{self, HostApi, MemberShape, StubHost};
use sf_script::instance_scan::measured_classes;

fn run(st: &mut State, src: &str) -> Result<Vec<Value>, sf_lua::LuaError> {
    sf_lua::run(st, "file `interproc.lua'", src.as_bytes())
}

/// A standard-library state with the stub host installed, both instance layers included.
fn with_all_layers() -> State {
    let mut st = State::new();
    sf_lua::install(&mut st);
    host::install_stub(&mut st).unwrap();
    st
}

/// A standard-library state with the wave V layer alone: the local flow's instance members.
fn with_local_layer() -> State {
    let mut st = State::new();
    sf_lua::install(&mut st);
    host::install_local_instances(&mut st, Rc::new(StubHost::new())).unwrap();
    st
}

/// The first interprocedural member carried by a `return`.
fn a_returned_member() -> &'static host::InstanceEntry {
    host::INTERPROC_SURFACE
        .iter()
        .find(|entry| entry.evidence == "return")
        .expect("the table carries a returned member")
}

/// The first interprocedural member carried by a global.
fn a_global_member() -> &'static host::InstanceEntry {
    host::INTERPROC_SURFACE
        .iter()
        .find(|entry| entry.evidence == "global")
        .expect("the table carries a global member")
}

#[test]
fn the_interproc_census_matches_its_own_table() {
    let counted = sf_script::instance_surface_table::census(&host::INTERPROC_SURFACE);
    assert_eq!(counted.members, host::INTERPROC_ENTRIES);
    assert_eq!(counted.methods, host::INTERPROC_METHODS);
    assert_eq!(counted.functions, host::INTERPROC_FUNCTIONS);
    assert_eq!(counted.tables, host::INTERPROC_TABLES);
    assert_eq!(counted.scalars, host::INTERPROC_SCALARS);
    assert_eq!(counted.classes, host::INTERPROC_CLASSES_WITH_MEMBERS);
    assert_eq!(
        counted.methods + counted.functions + counted.tables + counted.scalars,
        host::INTERPROC_ENTRIES
    );

    // The numbers the evidence file quotes, pinned: three members over three classes, three
    // distinct spellings, all methods, no field a chunk writes.
    assert_eq!(host::INTERPROC_ENTRIES, 3);
    assert_eq!(host::INTERPROC_METHODS, 3);
    assert_eq!(host::INTERPROC_FUNCTIONS, 0);
    assert_eq!(host::INTERPROC_TABLES, 0);
    assert_eq!(host::INTERPROC_SCALARS, 0);
    assert_eq!(host::INTERPROC_CLASSES_WITH_MEMBERS, 3);
    assert_eq!(host::INTERPROC_NAMES, 3);

    let via_return = host::INTERPROC_SURFACE
        .iter()
        .filter(|entry| entry.evidence.contains("return"))
        .count();
    let via_parameter = host::INTERPROC_SURFACE
        .iter()
        .filter(|entry| entry.evidence.contains("parameter"))
        .count();
    let via_global = host::INTERPROC_SURFACE
        .iter()
        .filter(|entry| entry.evidence.contains("global"))
        .count();
    assert_eq!(via_return, host::INTERPROC_VIA_RETURN);
    assert_eq!(via_parameter, host::INTERPROC_VIA_PARAMETER);
    assert_eq!(via_global, host::INTERPROC_VIA_GLOBAL);
    assert_eq!(
        via_return + via_parameter + via_global,
        host::INTERPROC_ENTRIES
    );
}

#[test]
fn every_interproc_member_is_a_measured_use_of_a_class() {
    let classes = measured_classes();
    let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
    let mut corroborated = 0usize;
    for entry in host::INTERPROC_SURFACE.iter() {
        assert!(
            classes.contains(entry.class),
            "`{}' is not a measured class",
            entry.class
        );
        assert!(host::is_instance_class(entry.class));
        assert!(host::find_member(entry.class, "new").is_some());
        assert!(!entry.name.is_empty(), "a member without a name");
        assert!(
            seen.insert((entry.class, entry.name)),
            "`{}.{}' appears twice",
            entry.class,
            entry.name
        );
        assert!(
            matches!(entry.evidence, "return" | "parameter" | "global")
                || entry.evidence.contains('+'),
            "`{}.{}' has an unknown provenance: {}",
            entry.class,
            entry.name,
            entry.evidence
        );
        assert!(
            !entry.evidence.contains("flow") || entry.evidence.contains("+"),
            "`{}.{}' claims a direct use this layer cannot carry",
            entry.class,
            entry.name
        );
        assert!(
            entry.reads > 0,
            "`{}.{}' has no read",
            entry.class,
            entry.name
        );
        match entry.shape {
            MemberShape::Method => assert!(entry.method_calls > 0),
            MemberShape::Function => assert!(entry.calls > entry.method_calls),
            MemberShape::Table => assert!(entry.indexes > 0),
            MemberShape::Scalar => assert!(entry.values > 0),
        }
        // No entry repeats a local one: the two layers are kept apart on purpose.
        assert!(
            sf_script::instance_surface_table::find_member(entry.class, entry.name).is_none(),
            "`{}.{}' is already in the local table",
            entry.class,
            entry.name
        );
        // The corroboration flags must agree with the independent signals, recomputed here.
        let by_class =
            sf_script::member_surface_table::find_member(entry.class, entry.name).is_some();
        let by_register = sf_script::surface::find_method(entry.class, entry.name).is_some();
        let by_spelling = sf_script::surface::SURFACE
            .iter()
            .any(|candidate| candidate.name.as_bytes() == entry.name.as_bytes());
        assert_eq!(
            by_register,
            entry.register.is_some(),
            "`{}.{}' disagrees with the register",
            entry.class,
            entry.name
        );
        if by_class || by_register || by_spelling {
            corroborated = corroborated.saturating_add(1);
        }
    }
    assert_eq!(seen.len(), host::INTERPROC_ENTRIES);
    assert_eq!(
        corroborated,
        host::INTERPROC_CORROBORATED,
        "the corroboration count and the independent signals disagree"
    );
    assert!(corroborated > 0, "a corroboration check that never fires");
}

#[test]
fn a_returned_instance_member_is_installed_and_runs() {
    let entry = a_returned_member();
    let script = format!(
        "local a = {}:new() local r = a:{}() return type(a.{}), r",
        entry.class, entry.name, entry.name
    );
    // The interprocedural layer: the name exists and the call runs, yielding no value.
    let mut st = with_all_layers();
    let out = run(&mut st, &script).unwrap();
    assert_eq!(out.first().map(|v| v.type_name()), Some("string"));
    assert_eq!(
        out.first().and_then(|v| v.to_bytes()).map(|b| b.to_vec()),
        Some(b"function".to_vec())
    );
    assert!(out.get(1).map(|v| v.is_nil()).unwrap_or(false));

    // The control: the wave V layer does not have it, so the same call fails at the name.
    let mut local = with_local_layer();
    let err = run(&mut local, &script).unwrap_err();
    assert!(
        err.message.starts_with("attempt to call a nil value"),
        "the local layer unexpectedly carried the name: {}",
        err.message
    );
}

#[test]
fn a_global_bound_instance_member_is_installed_and_runs() {
    let entry = a_global_member();
    let script = format!(
        "local a = {}:new() local r = a:{}() if r == nil then return 'no value' end return 'value'",
        entry.class, entry.name
    );
    let mut st = with_all_layers();
    let out = run(&mut st, &script).unwrap();
    assert_eq!(
        out.first().and_then(|v| v.to_bytes()).map(|b| b.to_vec()),
        Some(b"no value".to_vec())
    );
}

#[test]
fn an_unknown_instance_member_is_still_a_named_refusal() {
    let stub = StubHost::new();
    // A near miss of a measured spelling: the trait refuses by name, naming the class.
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
    // The control: the measured spelling answers, so the refusal is about the name.
    assert!(stub
        .instance_member(
            "CDrwParticleMovie",
            "SetNumberOfParticles",
            &[],
            MemberShape::Method
        )
        .is_ok());

    // A name carried for one class is not silently a member of another.
    let err = stub
        .instance_member("CGdsIsIsoView", "AddUnit", &[], MemberShape::Method)
        .unwrap_err();
    assert!(err.message.contains("`CGdsIsIsoView'"));
    assert!(stub
        .instance_member("CGdsFigureSpawn", "AddUnit", &[], MemberShape::Method)
        .is_ok());
}

#[test]
fn the_local_layer_is_the_wave_five_surface() {
    let entry = a_global_member();
    let mut st = with_local_layer();
    let out = run(
        &mut st,
        &format!("return {}:new().{}", entry.class, entry.name),
    )
    .unwrap();
    assert!(
        out.first().map(|v| v.is_nil()).unwrap_or(false),
        "install_local_instances carried an interprocedural member"
    );
    // The control: the local layer's own member is present on its class.
    let out = run(&mut st, "return CDrwMovieLibrary:new().AddNewMovie").unwrap();
    assert!(!out.first().map(|v| v.is_nil()).unwrap_or(true));
}

#[test]
fn two_installs_are_equal() {
    let probe = format!(
        "local a = {}:new() local b = {}:new() local c = {}:new() \
         return type(a.{}), type(b.{}), type(c.{}), a == b",
        a_returned_member().class,
        a_returned_member().class,
        a_global_member().class,
        a_returned_member().name,
        a_returned_member().name,
        a_global_member().name,
    );
    let mut first = with_all_layers();
    let mut second = with_all_layers();
    let a = run(&mut first, &probe).unwrap();
    let b = run(&mut second, &probe).unwrap();
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(b.iter()) {
        assert_eq!(x.type_name(), y.type_name());
        assert_eq!(
            x.to_bytes().map(|v| v.to_vec()),
            y.to_bytes().map(|v| v.to_vec())
        );
    }
}

#[test]
fn the_interproc_layer_touches_no_global_and_no_member() {
    let mut local = State::new();
    sf_lua::install(&mut local);
    let before = host::install_local_instances(&mut local, Rc::new(StubHost::new())).unwrap();

    let mut all = State::new();
    sf_lua::install(&mut all);
    let after = host::install(&mut all, Rc::new(StubHost::new())).unwrap();

    // The interprocedural layer adds no global, no member and no factory: only the contents of
    // the objects a `new` call builds change.
    assert_eq!(before, after);
    assert_eq!(after.instance_factories, host::INSTANCE_CLASS_COUNT);
    assert!(after.accounted_for());
}

#[test]
fn no_interproc_member_claims_a_decoded_arity() {
    let mut checked = 0usize;
    for entry in host::INTERPROC_SURFACE.iter() {
        assert!(
            !host::instance_arity(entry.class, entry.name).is_known(),
            "`{}.{}' claims a decoded arity without a register entry",
            entry.class,
            entry.name
        );
        checked = checked.saturating_add(1);
    }
    assert_eq!(checked, host::INTERPROC_ENTRIES);
    assert!(
        checked > 0,
        "the count is not evidence if the surface is empty"
    );

    // The calls run at any argument count, exactly as for a member with no decoded count.
    let mut st = with_all_layers();
    let entry = a_global_member();
    run(
        &mut st,
        &format!(
            "local a = {}:new() a:{}() a:{}(1,2,3,4,5,6)",
            entry.class, entry.name, entry.name
        ),
    )
    .unwrap();
}
