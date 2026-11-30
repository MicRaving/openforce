// SPDX-License-Identifier: GPL-3.0-or-later
//! The member surface's tests: the table's own consistency, the documented placeholder, the
//! named refusals, determinism, and the promise that this layer touches no global.
//!
//! Every refusal has a matching success, so a check that cannot fail would be visible as a test
//! that passes for the wrong reason (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8). These tests need no corpus;
//! `tests/member_corpus.rs` re-derives the surface itself from the installation.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;
use std::rc::Rc;

use sf_lua::{LuaErrorKind, State, Value};
use sf_script::host::{
    self, HostApi, HostShape, MemberShape, StubHost, HOST_SURFACE, MEMBER_DEPTH, MEMBER_ENTRIES,
    MEMBER_FUNCTIONS, MEMBER_METHODS, MEMBER_MIXED, MEMBER_OWNER_PATHS, MEMBER_REGISTERED,
    MEMBER_SCALARS, MEMBER_TABLES, MEMBER_WITHOUT_SOURCE_EVIDENCE,
};
use sf_script::member_surface_table::{census, find_member};
use sf_script::Arity;

fn run(st: &mut State, src: &str) -> Result<Vec<Value>, sf_lua::LuaError> {
    sf_lua::run(st, "file `member.lua'", src.as_bytes())
}

/// A standard-library state with the stub host installed, members included.
fn with_stub() -> State {
    let mut st = State::new();
    sf_lua::install(&mut st);
    host::install_stub(&mut st).unwrap();
    st
}

fn first_with_shape(shape: MemberShape) -> &'static host::MemberEntry {
    sf_script::host::MEMBER_SURFACE
        .iter()
        .find(|entry| entry.shape == shape)
        .expect("the member surface carries each shape at least once")
}

/// A host that answers globals exactly like the stub and provides no members: the shape of the
/// wave T integration. It must install (the old contract still works) and must not invent a
/// member value.
struct GlobalsOnlyHost {
    stub: StubHost,
}

impl HostApi for GlobalsOnlyHost {
    fn call(&self, name: &str, args: &[Value]) -> sf_script::R<Vec<Value>> {
        self.stub.call(name, args)
    }

    fn data(&self, name: &str) -> sf_script::R<Option<Value>> {
        self.stub.data(name)
    }
}

/// A host that implements one member and declares its own count for it. The count is a fact
/// about this host's binding (`Arity::Host` in spirit), never a claim about the engine.
struct ArityHost {
    stub: StubHost,
}

impl HostApi for ArityHost {
    fn call(&self, name: &str, args: &[Value]) -> sf_script::R<Vec<Value>> {
        self.stub.call(name, args)
    }

    fn data(&self, name: &str) -> sf_script::R<Option<Value>> {
        self.stub.data(name)
    }

    fn member(
        &self,
        _owner: &str,
        _member: &str,
        _args: &[Value],
        _form: MemberShape,
    ) -> sf_script::R<Vec<Value>> {
        Ok(Vec::new())
    }

    fn member_arity(&self, owner: &str, member: &str) -> Arity {
        if owner == "Application" && member == "Log" {
            Arity::declared(4)
        } else {
            host::member_arity(owner, member)
        }
    }
}

/// A host that answers a table-shaped name with a number: a wiring error the installer must name
/// rather than install.
struct TableMismatchHost {
    stub: StubHost,
}

impl HostApi for TableMismatchHost {
    fn call(&self, name: &str, args: &[Value]) -> sf_script::R<Vec<Value>> {
        self.stub.call(name, args)
    }

    fn data(&self, name: &str) -> sf_script::R<Option<Value>> {
        if name == "Ai" {
            return Ok(Some(Value::num(1.0)));
        }
        self.stub.data(name)
    }
}

/// A host that provides a table with one member of its own: the installer must keep it.
struct PrefilledHost {
    stub: StubHost,
}

impl HostApi for PrefilledHost {
    fn call(&self, name: &str, args: &[Value]) -> sf_script::R<Vec<Value>> {
        self.stub.call(name, args)
    }

    fn data(&self, name: &str) -> sf_script::R<Option<Value>> {
        if name == "Ai" {
            let table = sf_lua::Table::shared();
            table
                .borrow_mut()
                .raw_set(Value::str("Enemies"), Value::num(42.0))?;
            return Ok(Some(Value::Table(table)));
        }
        self.stub.data(name)
    }

    fn member_data(&self, owner: &str, member: &str) -> sf_script::R<Option<Value>> {
        self.stub.member_data(owner, member)
    }
}

// ------------------------------------------------------------------ the table itself

#[test]
fn the_member_census_matches_its_own_table() {
    assert_eq!(host::MEMBER_SURFACE.len(), MEMBER_ENTRIES);
    assert_eq!(
        MEMBER_ENTRIES, 186,
        "the member scan measured 186 members of the 126 table-shaped globals"
    );

    let counted = census(&host::MEMBER_SURFACE);
    assert_eq!(counted.members, MEMBER_ENTRIES);
    assert_eq!(counted.methods, MEMBER_METHODS);
    assert_eq!(counted.functions, MEMBER_FUNCTIONS);
    assert_eq!(counted.tables, MEMBER_TABLES);
    assert_eq!(counted.scalars, MEMBER_SCALARS);
    assert_eq!(counted.owner_paths, MEMBER_OWNER_PATHS);
    assert_eq!(counted.mixed, MEMBER_MIXED);
    assert_eq!(
        counted.without_source_evidence,
        MEMBER_WITHOUT_SOURCE_EVIDENCE
    );
    assert_eq!(counted.registered, MEMBER_REGISTERED);
    assert_eq!(
        counted.methods + counted.functions + counted.tables + counted.scalars,
        MEMBER_ENTRIES
    );

    // The shape constants the report quotes, pinned: 152 methods, 1 function, 0 tables,
    // 33 values, at 126 owner paths one component deep.
    assert_eq!((MEMBER_METHODS, MEMBER_FUNCTIONS), (152, 1));
    assert_eq!((MEMBER_TABLES, MEMBER_SCALARS), (0, 33));
    assert_eq!(MEMBER_OWNER_PATHS, 126);
    assert_eq!(MEMBER_DEPTH, 1);
    assert_eq!(MEMBER_MIXED, 0);
    assert_eq!(MEMBER_WITHOUT_SOURCE_EVIDENCE, 0);
    assert_eq!(
        MEMBER_REGISTERED, 0,
        "no measured member coincides with a register class method, so no member has a decoded \
         count and none is invented"
    );
}

#[test]
fn every_member_is_a_measured_use_of_a_host_table() {
    let tables: BTreeSet<&str> = HOST_SURFACE
        .iter()
        .filter(|entry| entry.shape == HostShape::Table)
        .map(|entry| entry.name)
        .collect();
    let owners: BTreeSet<&str> = host::MEMBER_SURFACE
        .iter()
        .map(|entry| entry.owner)
        .collect();
    let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
    for entry in host::MEMBER_SURFACE.iter() {
        let root = entry.owner.split('.').next().unwrap_or(entry.owner);
        assert!(
            tables.contains(root),
            "`{}' is not a table-shaped host global",
            entry.owner
        );
        if let Some((parent, _)) = entry.owner.rsplit_once('.') {
            assert!(
                owners.contains(parent),
                "`{}' skips the level `{parent}'",
                entry.owner
            );
        }
        assert!(!entry.name.is_empty(), "a member without a name");
        assert!(
            seen.insert((entry.owner, entry.name)),
            "`{}.{}' appears twice",
            entry.owner,
            entry.name
        );
        assert!(
            matches!(entry.evidence, "source" | "instruction" | "none"),
            "`{}.{}' has an unknown evidence tag `{}'",
            entry.owner,
            entry.name,
            entry.evidence
        );
        if entry.evidence == "source" {
            assert!(
                entry.calls > 0 || entry.indexes > 0 || entry.values > 0,
                "`{}.{}' claims source evidence but has no counted use",
                entry.owner,
                entry.name
            );
        } else {
            assert!(
                entry.reads > 0,
                "`{}.{}' is in the table without a single read",
                entry.owner,
                entry.name
            );
        }
        match entry.shape {
            MemberShape::Method => assert!(
                entry.method_calls > 0,
                "`{}.{}' is a method without a `:' call",
                entry.owner,
                entry.name
            ),
            MemberShape::Function => assert!(
                entry.calls > entry.method_calls,
                "`{}.{}' is a function field without a dotted call",
                entry.owner,
                entry.name
            ),
            MemberShape::Table => assert!(
                entry.indexes > 0,
                "`{}.{}' is a table without an index base",
                entry.owner,
                entry.name
            ),
            MemberShape::Scalar => assert!(
                entry.values > 0,
                "`{}.{}' is a value without a read",
                entry.owner,
                entry.name
            ),
        }
    }
}

#[test]
fn the_member_surface_is_indexed_by_owner() {
    // `members_of` is a contiguous run of the sorted table: every owner it returns is the one
    // asked for, and an owner with no members answers empty rather than a neighbour's run.
    let mut total = 0usize;
    let owners: BTreeSet<&str> = host::MEMBER_SURFACE.iter().map(|e| e.owner).collect();
    for owner in owners {
        let members = host::members_of(owner);
        assert!(!members.is_empty(), "`{owner}' lost its members");
        assert!(
            members.iter().all(|entry| entry.owner == owner),
            "`{owner}' borrowed a neighbour's run"
        );
        total = total.saturating_add(members.len());
    }
    assert_eq!(total, MEMBER_ENTRIES, "an entry is not reachable by owner");
    assert!(
        host::members_of("NoSuchOwnerAtAll").is_empty(),
        "an unknown owner answered with a run"
    );
    assert!(find_member("Application", "Log").is_some());
    assert!(find_member("Application", "NoSuchMemberAtAll").is_none());
}

// ------------------------------------------------------------------ determinism

#[test]
fn two_member_runs_are_equal() {
    let probes = [
        "local r = Application:Log('x') return tostring(r)".to_string(),
        "return tostring(Debug.Developer)".to_string(),
        format!(
            "local r = {}:{}() return tostring(r)",
            first_with_shape(MemberShape::Method).owner,
            first_with_shape(MemberShape::Method).name
        ),
        "return tostring(Application)".to_string(),
    ];
    let mut first = with_stub();
    let mut second = with_stub();
    for probe in probes {
        let a = run(&mut first, &probe).unwrap();
        let b = run(&mut second, &probe).unwrap();
        assert_eq!(a.len(), b.len(), "different result counts for `{probe}'");
        for (x, y) in a.iter().zip(b.iter()) {
            assert_eq!(
                x.type_name(),
                y.type_name(),
                "different types for `{probe}'"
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
    // The scalar member is the documented 0, not "some value": a stub that started returning a
    // table or nil would fail here rather than merely stay consistent.
    let out = run(&mut first, "return Debug.Developer").unwrap();
    assert_eq!(out[0].as_number(), Some(0.0));
}

// ------------------------------------------------------------------ the documented shapes

#[test]
fn a_member_method_calls_and_yields_no_value() {
    let entry = first_with_shape(MemberShape::Method);
    let mut st = with_stub();
    // The call runs; it contributes nothing, so it is nil in a value position.
    let out = run(
        &mut st,
        &format!(
            "local r = {}:{}() if r == nil then return 'no value' end return 'value'",
            entry.owner, entry.name
        ),
    )
    .unwrap();
    assert_eq!(out[0].to_bytes().unwrap().as_slice(), b"no value");
}

#[test]
fn a_member_scalar_is_the_number_zero() {
    let entry = first_with_shape(MemberShape::Scalar);
    let mut st = with_stub();
    let out = run(
        &mut st,
        &format!("return {}.{} + 1", entry.owner, entry.name),
    )
    .unwrap();
    assert_eq!(out[0].as_number(), Some(1.0));
}

#[test]
fn a_field_the_surface_does_not_carry_is_not_invented() {
    // The layer adds measured fields and nothing else: an unmeasured field of a measured owner
    // is still nil, both in the script and at the trait.
    let mut st = with_stub();
    let out = run(&mut st, "return Application.NoSuchFieldAtAll").unwrap();
    assert!(out[0].is_nil());
    let err = StubHost::new()
        .member_data("Application", "NoSuchFieldAtAll")
        .unwrap_err();
    assert!(
        err.message.starts_with("host member not in the surface"),
        "unexpected message: {}",
        err.message
    );
}

// ------------------------------------------------------------------ refusals with names

#[test]
fn an_unknown_member_is_a_named_refusal() {
    let stub = StubHost::new();
    let err = stub
        .member("Application", "Logg", &[], MemberShape::Method)
        .unwrap_err();
    assert!(
        err.message
            .starts_with("host member not in the surface: `Logg'"),
        "unexpected message: {}",
        err.message
    );
    assert!(
        err.message.contains("`Application'"),
        "the refusal does not name the owner: {}",
        err.message
    );
    let err = stub.member_data("Application", "Logg").unwrap_err();
    assert!(err.message.starts_with("host member not in the surface"));

    // The control: the near miss is refused while the real spelling answers, so the refusal is
    // about the name and not about the owner.
    assert!(stub.member_data("Application", "Logg").is_err());
    assert!(stub
        .member("Application", "Log", &[], MemberShape::Method)
        .is_ok());
}

#[test]
fn calling_a_value_member_is_refused_by_name() {
    let entry = first_with_shape(MemberShape::Scalar);
    let err = StubHost::new()
        .member(entry.owner, entry.name, &[], MemberShape::Scalar)
        .unwrap_err();
    assert!(
        err.message
            .contains("is a value in the corpus's use, not a method"),
        "unexpected message: {}",
        err.message
    );
    // The control: `member_data` answers for the same spelling, so the refusal is about the
    // shape, not about absence.
    assert!(StubHost::new()
        .member_data(entry.owner, entry.name)
        .unwrap()
        .is_some());
}

#[test]
fn a_host_that_provides_no_members_is_loud_but_still_installs() {
    let mut st = State::new();
    sf_lua::install(&mut st);
    let report = host::install(
        &mut st,
        Rc::new(GlobalsOnlyHost {
            stub: StubHost::new(),
        }),
    )
    .unwrap();
    // The globals are installed; the callable members are installed as loud stubs; every field
    // the host did not answer is left absent.
    assert!(report.member_functions > 0);
    assert_eq!(report.member_scalars, 0);
    assert_eq!(report.member_not_provided, MEMBER_SCALARS);

    let err = run(&mut st, "Application:Log('x') return 'ran'").unwrap_err();
    assert!(
        err.message
            .starts_with("host member not bound yet: `Application.Log'"),
        "unexpected message: {}",
        err.message
    );
    let out = run(&mut st, "return Debug.Developer").unwrap();
    assert!(out[0].is_nil());

    // The control: the same state installed with the stub runs the call.
    let mut stubbed = with_stub();
    let out = run(&mut stubbed, "Application:Log('x') return 'ran'").unwrap();
    assert_eq!(out[0].to_bytes().unwrap().as_slice(), b"ran");

    // A host that answers a table-shaped name with a non-table is a wiring error, and the
    // installer names it rather than installing a table that cannot hold its members.
    let mut broken = State::new();
    sf_lua::install(&mut broken);
    let err = host::install(
        &mut broken,
        Rc::new(TableMismatchHost {
            stub: StubHost::new(),
        }),
    )
    .unwrap_err();
    assert!(
        err.message
            .contains("table-shaped name `Ai' with a number value"),
        "unexpected message: {}",
        err.message
    );
    // The control: the stub host answers `Ai` with a table and installs in the same state.
    let mut control = State::new();
    sf_lua::install(&mut control);
    assert!(host::install_stub(&mut control).is_ok());
}

// ------------------------------------------------------------------ arity, with teeth

#[test]
fn a_member_call_with_the_wrong_arity_is_refused() {
    let mut st = State::new();
    sf_lua::install(&mut st);
    host::install(
        &mut st,
        Rc::new(ArityHost {
            stub: StubHost::new(),
        }),
    )
    .unwrap();

    // Four explicit arguments are declared; the receiver is implicit.
    let err = run(&mut st, "Application:Log('a') return 'ran'").unwrap_err();
    assert_eq!(err.kind, LuaErrorKind::Runtime);
    assert!(
        err.message
            .starts_with("bad argument count to `Application.Log'"),
        "unexpected message: {}",
        err.message
    );
    assert!(
        err.message.contains("expected 4 or more, got 1"),
        "the count is four and the call wrote one: {}",
        err.message
    );

    // The success that proves the refusal is about the count: the same call with four runs.
    let out = run(&mut st, "Application:Log('a', 'b', 'c', 'd') return 'ran'").unwrap();
    assert_eq!(out[0].to_bytes().unwrap().as_slice(), b"ran");
}

#[test]
fn no_member_claims_a_decoded_arity() {
    // The register carries no class+member spelling that the corpus uses, so no member has a
    // decoded count. Nothing is invented: every member answers with an unknown arity, and a
    // call with any number of arguments is accepted.
    let mut checked = 0usize;
    for entry in host::MEMBER_SURFACE.iter() {
        assert!(
            !host::member_arity(entry.owner, entry.name).is_known(),
            "`{}.{}' claims a decoded arity without a register entry",
            entry.owner,
            entry.name
        );
        checked = checked.saturating_add(1);
    }
    assert_eq!(checked, MEMBER_ENTRIES);
    assert!(
        checked > 0,
        "the count is not evidence if the surface is empty"
    );

    let mut st = with_stub();
    let entry = first_with_shape(MemberShape::Method);
    run(
        &mut st,
        &format!(
            "{}:{}() {}:{}(1, 2, 3, 4, 5, 6) return 'ran'",
            entry.owner, entry.name, entry.owner, entry.name
        ),
    )
    .unwrap();
}

// ------------------------------------------------------------------ nothing already working changed

#[test]
fn the_member_layer_touches_no_global() {
    // Same globals, same shapes, same counts - the only difference between the two installs is
    // the fields on the tables they created.
    let mut globals = State::new();
    sf_lua::install(&mut globals);
    let without = host::install_stub_globals(&mut globals).unwrap();

    let mut members = State::new();
    sf_lua::install(&mut members);
    let with = host::install_stub(&mut members).unwrap();

    assert_eq!(without.entries, with.entries);
    assert_eq!(without.functions, with.functions);
    assert_eq!(without.tables, with.tables);
    assert_eq!(without.scalars, with.scalars);
    assert_eq!(without.skipped_existing, with.skipped_existing);
    assert_eq!(without.not_provided, with.not_provided);
    assert_eq!(without.members, 0);
    assert_eq!(with.members, MEMBER_ENTRIES);
    assert_eq!(with.member_functions, MEMBER_METHODS + MEMBER_FUNCTIONS);
    assert_eq!(with.member_tables, MEMBER_TABLES);
    assert_eq!(with.member_scalars, MEMBER_SCALARS);
    assert!(with.accounted_for());

    // And the state, not just the report: with the member layer every measured method is a
    // function and every measured value is a number, while the globals keep their shapes.
    for entry in host::MEMBER_SURFACE.iter() {
        assert!(
            host::is_host_member(entry.owner, entry.name),
            "`{}.{}' is not reachable through the trait",
            entry.owner,
            entry.name
        );
    }
    assert_eq!(
        with.member_functions + with.member_scalars + with.member_tables,
        MEMBER_ENTRIES
    );
    assert_eq!(
        with.member_skipped_existing, 0,
        "the stub's tables are empty"
    );

    // A member the host itself already provides is kept, like a global a script defined; the
    // members around it are still installed.
    let mut prefilled = State::new();
    sf_lua::install(&mut prefilled);
    let report = host::install(
        &mut prefilled,
        Rc::new(PrefilledHost {
            stub: StubHost::new(),
        }),
    )
    .unwrap();
    assert_eq!(report.member_skipped_existing, 1);
    let out = run(&mut prefilled, "return Ai.Enemies").unwrap();
    assert_eq!(out[0].as_number(), Some(42.0));
    let out = run(&mut prefilled, "return Ai.Figures").unwrap();
    assert_eq!(out[0].as_number(), Some(0.0));
}
