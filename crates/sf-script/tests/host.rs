// SPDX-License-Identifier: GPL-3.0-or-later
//! The host surface's tests: determinism, named refusals, the arity check, and the promise that
//! nothing that already worked was touched.
//!
//! Every refusal here has a matching success, so a check that cannot fail would be visible as a
//! test that passes for the wrong reason (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8). These tests need no corpus;
//! `tests/host_corpus.rs` re-derives the surface itself from the installation.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;

use sf_lua::{LuaErrorKind, State, Value};
use sf_script::host::{
    self, HostApi, HostShape, StubHost, HOST_FUNCTIONS, HOST_NAMES, HOST_REGISTER_CLASSES,
    HOST_REGISTER_NAMES, HOST_SCALARS, HOST_SURFACE, HOST_TABLES, HOST_WITHOUT_SOURCE_EVIDENCE,
};
use sf_script::host_surface_table::census;
use sf_script::{Arity, ScriptServer, Target};

fn run(st: &mut State, src: &str) -> Result<Vec<Value>, sf_lua::LuaError> {
    sf_lua::run(st, "file `host.lua'", src.as_bytes())
}

/// A standard-library state with the stub host installed.
fn with_stub() -> State {
    let mut st = State::new();
    sf_lua::install(&mut st);
    host::install_stub(&mut st).unwrap();
    st
}

/// A name of each shape, taken from the committed table rather than written here.
fn first_of(shape: HostShape) -> &'static str {
    HOST_SURFACE
        .iter()
        .find(|entry| entry.shape == shape)
        .map(|entry| entry.name)
        .expect("the surface carries each shape at least once")
}

/// The names the standard library defines, with the type of each value.
fn stdlib_snapshot(st: &State) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = Vec::new();
    for (key, value) in st.globals().borrow().pairs() {
        if let Value::Str(bytes) = key {
            out.push((
                String::from_utf8_lossy(&bytes).into_owned(),
                value.type_name(),
            ));
        }
    }
    out.sort();
    out
}

// ------------------------------------------------------------------ the table itself

#[test]
fn the_host_surface_census_matches_its_own_table() {
    assert_eq!(HOST_SURFACE.len(), HOST_NAMES);
    assert_eq!(
        HOST_NAMES, 765,
        "the census measured 765 unresolved globals"
    );

    let counted = census(&HOST_SURFACE);
    assert_eq!(counted.names, HOST_NAMES);
    assert_eq!(counted.functions, HOST_FUNCTIONS);
    assert_eq!(counted.tables, HOST_TABLES);
    assert_eq!(counted.scalars, HOST_SCALARS);
    assert_eq!(
        counted.functions + counted.tables + counted.scalars,
        HOST_NAMES
    );
    assert_eq!(
        counted.mixed, 0,
        "no name is used both as a callee and a base"
    );
    assert_eq!(
        counted.without_source_evidence,
        HOST_WITHOUT_SOURCE_EVIDENCE
    );
    assert_eq!(counted.without_source_evidence, 0);

    assert_eq!(counted.register_names, HOST_REGISTER_NAMES);
    assert_eq!(counted.register_classes, HOST_REGISTER_CLASSES);
    assert_eq!(
        counted.register_names + counted.register_classes,
        10,
        "the register and the unresolved-global set overlap by ten spellings: eight free \
         functions and two class tables"
    );
}

#[test]
fn every_entry_is_a_distinct_lua_identifier_with_evidence() {
    let mut seen: BTreeSet<&str> = BTreeSet::new();
    for entry in HOST_SURFACE.iter() {
        assert!(!entry.name.is_empty(), "an entry without a name");
        assert!(
            entry
                .name
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "`{}' is not a Lua identifier",
            entry.name
        );
        assert!(
            entry.name.as_bytes()[0].is_ascii_alphabetic() || entry.name.as_bytes()[0] == b'_',
            "`{}' does not start like a Lua name",
            entry.name
        );
        assert!(
            seen.insert(entry.name),
            "`{}' appears twice in the surface",
            entry.name
        );
        assert!(
            matches!(entry.evidence, "source" | "instruction" | "none"),
            "`{}' has an unknown evidence tag `{}'",
            entry.name,
            entry.evidence
        );
        assert!(
            entry.reads > 0,
            "`{}' is in the table without a single read in the bytecode",
            entry.name
        );
        if entry.evidence == "source" {
            assert!(
                entry.calls > 0 || entry.indexes > 0 || entry.values > 0,
                "`{}' claims source evidence but has no counted use",
                entry.name
            );
        }
    }
}

// ------------------------------------------------------------------ determinism

#[test]
fn two_stub_runs_are_equal() {
    // The same script, the same names, two independent states: every value must be identical.
    // A stub that used the clock, the environment or a random generator would differ here.
    let probes = [
        format!("return {}", first_of(HostShape::Scalar)),
        format!(
            "local v = {} return tostring(v)",
            first_of(HostShape::Scalar)
        ),
        format!(
            "{}('a', 1, 'b') return 'after'",
            first_of(HostShape::Function)
        ),
        format!(
            "local t = {} return tostring(t)",
            first_of(HostShape::Table)
        ),
    ];
    let mut first = State::new();
    sf_lua::install(&mut first);
    host::install_stub(&mut first).unwrap();
    let mut second = State::new();
    sf_lua::install(&mut second);
    host::install_stub(&mut second).unwrap();
    for probe in probes {
        let a = run(&mut first, &probe).unwrap();
        let b = run(&mut second, &probe).unwrap();
        assert_eq!(a.len(), b.len(), "different result counts for `{probe}'");
        for (x, y) in a.iter().zip(b.iter()) {
            assert_eq!(
                x.type_name(),
                y.type_name(),
                "different value types for `{probe}'"
            );
            assert_eq!(
                x.as_number(),
                y.as_number(),
                "different numbers for `{probe}'"
            );
            assert_eq!(
                x.to_bytes().map(|b| b.to_vec()),
                y.to_bytes().map(|b| b.to_vec()),
                "different strings for `{probe}'"
            );
        }
    }

    // And the documented scalar is a number 0, not "some number": a specific assertion, so a
    // stub that started returning 1 or nil would fail rather than merely stay consistent.
    let scalar = first_of(HostShape::Scalar);
    let value = run(&mut first, &format!("return {scalar}")).unwrap();
    assert_eq!(value[0].as_number(), Some(0.0));
}

// ------------------------------------------------------------------ the documented shapes

#[test]
fn a_host_function_calls_and_yields_no_value() {
    let name = first_of(HostShape::Function);
    let mut st = with_stub();
    // The call runs; it contributes nothing, so it is nil in a value position.
    let out = run(
        &mut st,
        &format!("local r = {name}(1, 'x') if r == nil then return 'no value' end return 'value'"),
    )
    .unwrap();
    assert_eq!(out[0].to_bytes().unwrap().as_slice(), b"no value");
}

#[test]
fn a_host_table_is_empty_and_its_fields_are_not_invented() {
    let name = first_of(HostShape::Table);
    let mut st = with_stub();
    let out = run(
        &mut st,
        &format!(
            "local t = {name} if type(t) ~= 'table' then return 'not a table' end \
             if t.AnyFieldAtAll ~= nil then return 'invented a field' end return 'empty'"
        ),
    )
    .unwrap();
    assert_eq!(out[0].to_bytes().unwrap().as_slice(), b"empty");
}

#[test]
fn a_host_scalar_is_the_number_zero() {
    let name = first_of(HostShape::Scalar);
    let mut st = with_stub();
    let out = run(&mut st, &format!("return {name} + 1")).unwrap();
    assert_eq!(out[0].as_number(), Some(1.0));
}

// ------------------------------------------------------------------ arity, with teeth

#[test]
fn a_call_with_the_wrong_arity_is_refused_not_silently_accepted() {
    // `DrwSetPlayerColor` is in both surfaces, and the register decodes its wrapper as four
    // arguments (`declared_table`, from the golden binary). This is the one worked example of
    // the arity check on a *real* count: three arguments must be refused, four accepted.
    assert_eq!(host::arity_of("DrwSetPlayerColor"), Arity::declared(4));
    let mut st = with_stub();

    let err = run(&mut st, "DrwSetPlayerColor('a', 'b', 'c') return 'ran'").unwrap_err();
    assert_eq!(err.kind, LuaErrorKind::Runtime);
    assert!(
        err.message
            .starts_with("bad argument count to `DrwSetPlayerColor'"),
        "unexpected message: {}",
        err.message
    );
    assert!(
        err.message.contains("expected 4 or more"),
        "the decoded count is four: {}",
        err.message
    );

    // The success that proves the refusal is about the count and not about the call: the same
    // call with the declared count runs.
    let out = run(
        &mut st,
        "DrwSetPlayerColor('a', 'b', 'c', 'd') return 'ran'",
    )
    .unwrap();
    assert_eq!(out[0].to_bytes().unwrap().as_slice(), b"ran");

    // And the count comes from the decoded register, not from a second table written here.
    let position = sf_script::surface::SURFACE
        .iter()
        .position(|entry| entry.class.is_none() && entry.name == "DrwSetPlayerColor")
        .unwrap();
    assert_eq!(
        host::arity_of("DrwSetPlayerColor"),
        sf_script::declared_table::DECLARED_ARITY[position]
    );
}

#[test]
fn a_name_the_register_does_not_carry_is_not_arity_checked() {
    // A host-only name has no decoded wrapper count, and none is invented for it: every count
    // is accepted. This is the honest half of the arity model, not a gap.
    let name = HOST_SURFACE
        .iter()
        .find(|entry| entry.shape == HostShape::Function && entry.register.is_none())
        .map(|entry| entry.name)
        .unwrap();
    assert_eq!(host::arity_of(name), Arity::unrecovered());
    let mut st = with_stub();
    run(
        &mut st,
        &format!("{name}() {name}(1, 2, 3, 4, 5, 6) return 'ran'"),
    )
    .unwrap();
}

// ------------------------------------------------------------------ refusals with names

#[test]
fn an_unknown_name_is_a_named_refusal() {
    let stub = StubHost::new();
    let err = stub.call("PlaySond", &[]).unwrap_err();
    assert!(
        err.message
            .starts_with("host name not in the surface: `PlaySond'"),
        "unexpected message: {}",
        err.message
    );
    let err = stub.data("PlaySond").unwrap_err();
    assert!(err.message.starts_with("host name not in the surface"));

    // Negative control at the script level: the stub adds no name, so a script still sees nil
    // for a spelling the surface does not carry. A host that guessed names would fail here.
    let mut st = with_stub();
    let out = run(&mut st, "return PlaySond").unwrap();
    assert!(out[0].is_nil());
}

#[test]
fn calling_a_data_shaped_host_name_is_refused_by_name() {
    let scalar = first_of(HostShape::Scalar);
    let err = StubHost::new().call(scalar, &[]).unwrap_err();
    assert!(
        err.message
            .contains("is a value in the corpus's use, not a function"),
        "unexpected message: {}",
        err.message
    );
    let table = first_of(HostShape::Table);
    let err = StubHost::new().call(table, &[]).unwrap_err();
    assert!(err.message.contains("is a table in the corpus's use"));

    // The control: `data` answers for both, so the refusal above is about shape, not absence.
    assert!(StubHost::new().data(scalar).unwrap().is_some());
    assert!(StubHost::new().data(table).unwrap().is_some());
    assert!(StubHost::new()
        .data(first_of(HostShape::Function))
        .unwrap()
        .is_none());
}

// ------------------------------------------------------------------ nothing already working changed

#[test]
fn the_standard_library_is_unchanged_by_the_host_surface() {
    let mut bare = State::new();
    sf_lua::install(&mut bare);
    let before = stdlib_snapshot(&bare);

    let mut installed = State::new();
    sf_lua::install(&mut installed);
    let report = host::install_stub(&mut installed).unwrap();
    assert_eq!(report.entries, HOST_NAMES);
    assert!(report.accounted_for());
    assert_eq!(
        report.skipped_existing, 0,
        "a host name shadows the library"
    );
    let after = stdlib_snapshot(&installed);

    // Every library name is still present, with the same type of value.
    for (name, kind) in &before {
        let found = after
            .iter()
            .find(|(candidate, _)| candidate == name)
            .unwrap_or_else(|| panic!("the library lost `{name}'"));
        assert_eq!(found.1, *kind, "the library's `{name}' changed type");
    }
    // And it still behaves: a probe that uses the library answers the same words.
    let probe = "return strrep('ab', 3) .. tostring(PI) .. type(1) .. tostring(abs(-2))";
    let a = run(&mut bare, probe).unwrap();
    let b = run(&mut installed, probe).unwrap();
    assert_eq!(
        a[0].to_bytes().unwrap().as_slice(),
        b[0].to_bytes().unwrap().as_slice()
    );
}

#[test]
fn the_host_never_takes_a_name_from_the_register() {
    let mut st = State::new();
    sf_lua::install(&mut st);
    let server = ScriptServer::new();
    server.install(&mut st).unwrap();
    // Every host name that is already present came from the register: eight free functions and
    // two class tables (`CDrwMovieLibrary`, `CMnuContainer`). The host takes none of them.
    let present: Vec<&str> = HOST_SURFACE
        .iter()
        .filter(|entry| !st.get_global(entry.name).is_nil())
        .map(|entry| entry.name)
        .collect();
    assert_eq!(present.len(), HOST_REGISTER_NAMES + HOST_REGISTER_CLASSES);
    let report = host::install_stub(&mut st).unwrap();
    assert!(report.accounted_for());
    assert_eq!(report.skipped_existing, present.len());
    assert_eq!(report.skipped_register, present.len());
    assert_eq!(
        report.functions + report.tables + report.scalars,
        HOST_NAMES - present.len()
    );

    // The register's loud stub is still the one a script reaches - not the host's silent one.
    let free = HOST_SURFACE
        .iter()
        .find(|entry| entry.register.is_some())
        .map(|entry| entry.name)
        .unwrap();
    let err = run(&mut st, &format!("{free}()")).unwrap_err();
    assert!(
        err.message.starts_with("script API not bound yet"),
        "the host replaced the register's stub: {}",
        err.message
    );
    // The control: a register method is still loud too.
    let err = run(&mut st, "CGdFigure.GetACBase()").unwrap_err();
    assert!(err.message.starts_with("script API not bound yet"));
}

#[test]
fn the_host_never_overwrites_a_global_a_script_defined() {
    let mut st = State::new();
    sf_lua::install(&mut st);
    // A script (or the game) defines one of the surface's names before the host installs.
    let name = HOST_SURFACE
        .iter()
        .find(|entry| entry.shape == HostShape::Function)
        .map(|entry| entry.name)
        .unwrap();
    st.set_global(name, Value::num(42.0));
    let report = host::install_stub(&mut st).unwrap();
    assert_eq!(report.skipped_existing, 1);
    let out = run(&mut st, &format!("return {name}")).unwrap();
    assert_eq!(out[0].as_number(), Some(42.0));
}

#[test]
fn the_register_keeps_the_arity_it_was_decoded_with() {
    // The host asks the register's decoded table; it does not keep a copy. Eight spellings are
    // in both, and each answers with the declared entry's count.
    let mut checked = 0usize;
    for entry in HOST_SURFACE.iter() {
        let Some(address) = entry.register else {
            continue;
        };
        let position = sf_script::surface::SURFACE
            .iter()
            .position(|candidate| candidate.class.is_none() && candidate.name == entry.name)
            .unwrap();
        assert_eq!(sf_script::surface::SURFACE[position].address, address);
        assert_eq!(
            host::arity_of(entry.name),
            sf_script::declared_table::DECLARED_ARITY[position]
        );
        checked += 1;
    }
    assert_eq!(checked, HOST_REGISTER_NAMES);
    assert!(
        checked > 0,
        "the overlap count is not evidence if it is zero"
    );
}

#[test]
fn arity_of_a_host_only_name_is_never_known() {
    // No decoded wrapper exists for these, so no count is claimed anywhere in the surface.
    for entry in HOST_SURFACE.iter().filter(|entry| entry.register.is_none()) {
        assert!(
            !host::arity_of(entry.name).is_known(),
            "`{}' claims a recovered arity without a register entry",
            entry.name
        );
    }
}

#[test]
fn the_register_still_holds_its_own_arity_after_a_host_install() {
    // A host install must not move the register's bookkeeping: the demo binding still enforces
    // its count, and the server still reports the decoded count for a register name.
    let mut st = State::new();
    sf_lua::install(&mut st);
    let server = ScriptServer::with_demonstrations().unwrap();
    server.install(&mut st).unwrap();
    host::install_stub(&mut st).unwrap();
    let target = Target::Free {
        name: "DrwSetPlayerColor",
    };
    assert_eq!(
        server.arity_of(target),
        Some(
            sf_script::declared_table::DECLARED_ARITY[sf_script::surface::SURFACE
                .iter()
                .position(|entry| { entry.class.is_none() && entry.name == "DrwSetPlayerColor" })
                .unwrap()]
        )
    );
    // And the host is still the one behind the name the register does not carry.
    let host_only = HOST_SURFACE
        .iter()
        .find(|entry| entry.shape == HostShape::Function && entry.register.is_none())
        .map(|entry| entry.name)
        .unwrap();
    run(&mut st, &format!("{host_only}('x') return 'ran'")).unwrap();
}
