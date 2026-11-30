// SPDX-License-Identifier: GPL-3.0-or-later
//! The instance surface's tests: the table's own consistency, the object `new` returns, the named
//! refusals, determinism, and the promise that this layer changes no global and no member.
//!
//! Every refusal has a matching success, so a check that cannot fail would be visible as a test
//! that passes for the wrong reason (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8). These tests need no corpus;
//! `tests/instance_corpus.rs` re-derives the surface itself from the installation.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;
use std::rc::Rc;

use sf_lua::{State, Value};
use sf_script::host::{self, HostApi, HostShape, MemberShape, StubHost, HOST_SURFACE};
use sf_script::instance_scan::measured_classes;
use sf_script::instance_surface_table::census;
use sf_script::instance_surface_table::INSTANCE_CLASSES;
use sf_script::Arity;

fn run(st: &mut State, src: &str) -> Result<Vec<Value>, sf_lua::LuaError> {
    sf_lua::run(st, "file `instance.lua'", src.as_bytes())
}

/// A standard-library state with the stub host installed, the object protocol included.
fn with_stub() -> State {
    let mut st = State::new();
    sf_lua::install(&mut st);
    host::install_stub(&mut st).unwrap();
    st
}

/// A host that wires globals and members but not the object protocol: its instance methods must
/// be loud, and `new` must still return an object (the installer's placeholder).
struct NoInstanceHost {
    stub: StubHost,
}

impl HostApi for NoInstanceHost {
    fn call(&self, name: &str, args: &[Value]) -> sf_script::R<Vec<Value>> {
        self.stub.call(name, args)
    }

    fn data(&self, name: &str) -> sf_script::R<Option<Value>> {
        self.stub.data(name)
    }

    fn member(
        &self,
        owner: &str,
        member: &str,
        args: &[Value],
        form: MemberShape,
    ) -> sf_script::R<Vec<Value>> {
        self.stub.member(owner, member, args, form)
    }

    fn member_data(&self, owner: &str, member: &str) -> sf_script::R<Option<Value>> {
        self.stub.member_data(owner, member)
    }
}

/// A host that declares its own count for one instance method. The count is a fact about this
/// host's binding (`Arity::Host` in spirit), never a claim about the engine.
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
        owner: &str,
        member: &str,
        args: &[Value],
        form: MemberShape,
    ) -> sf_script::R<Vec<Value>> {
        self.stub.member(owner, member, args, form)
    }

    fn member_data(&self, owner: &str, member: &str) -> sf_script::R<Option<Value>> {
        self.stub.member_data(owner, member)
    }

    fn instance_member(
        &self,
        class: &str,
        member: &str,
        _args: &[Value],
        _form: MemberShape,
    ) -> sf_script::R<Vec<Value>> {
        if class == "CDrwMovieLibrary" && member == "AddNewMovie" {
            return Ok(Vec::new());
        }
        self.stub
            .instance_member(class, member, &[], MemberShape::Method)
    }

    fn instance_arity(&self, class: &str, member: &str) -> Arity {
        if class == "CDrwMovieLibrary" && member == "AddNewMovie" {
            Arity::declared(4)
        } else {
            host::instance_arity(class, member)
        }
    }
}

/// A host that binds the protocol itself: its own object wins over the placeholder.
struct OwnObjectHost {
    stub: StubHost,
}

impl HostApi for OwnObjectHost {
    fn call(&self, name: &str, args: &[Value]) -> sf_script::R<Vec<Value>> {
        self.stub.call(name, args)
    }

    fn data(&self, name: &str) -> sf_script::R<Option<Value>> {
        self.stub.data(name)
    }

    fn member(
        &self,
        owner: &str,
        member: &str,
        args: &[Value],
        form: MemberShape,
    ) -> sf_script::R<Vec<Value>> {
        self.stub.member(owner, member, args, form)
    }

    fn member_data(&self, owner: &str, member: &str) -> sf_script::R<Option<Value>> {
        self.stub.member_data(owner, member)
    }

    fn instance(&self, class: &str, _args: &[Value]) -> sf_script::R<Option<Value>> {
        if class == "CDrwMovieLibrary" {
            let table = sf_lua::Table::shared();
            table
                .borrow_mut()
                .raw_set(Value::str("own"), Value::num(7.0))?;
            return Ok(Some(Value::Table(table)));
        }
        Ok(None)
    }
}

// ------------------------------------------------------------------ the table itself

#[test]
fn the_instance_census_matches_its_own_table() {
    let counted = census(&host::INSTANCE_SURFACE);
    assert_eq!(counted.members, host::INSTANCE_ENTRIES);
    assert_eq!(counted.methods, host::INSTANCE_METHODS);
    assert_eq!(counted.functions, host::INSTANCE_FUNCTIONS);
    assert_eq!(counted.tables, host::INSTANCE_TABLES);
    assert_eq!(counted.scalars, host::INSTANCE_SCALARS);
    assert_eq!(counted.classes, host::INSTANCE_CLASSES_WITH_MEMBERS);
    assert_eq!(counted.mixed, host::INSTANCE_MIXED);
    assert_eq!(counted.registered, host::INSTANCE_REGISTERED);
    assert_eq!(
        counted.methods + counted.functions + counted.tables + counted.scalars,
        host::INSTANCE_ENTRIES
    );

    // The numbers the evidence file quotes, pinned: 14 members over 13 classes, seven distinct
    // spellings, all methods, no measured field, no register coincidence.
    assert_eq!(host::INSTANCE_ENTRIES, 14);
    assert_eq!(host::INSTANCE_METHODS, 14);
    assert_eq!(host::INSTANCE_FUNCTIONS, 0);
    assert_eq!(host::INSTANCE_TABLES, 0);
    assert_eq!(host::INSTANCE_SCALARS, 0);
    assert_eq!(host::INSTANCE_CLASSES_WITH_MEMBERS, 13);
    assert_eq!(host::INSTANCE_NAMES, 7);
    assert_eq!(host::INSTANCE_MIXED, 0);
    assert_eq!(host::INSTANCE_REGISTERED, 0);
    assert_eq!(host::INSTANCE_WRITTEN, 0);
    assert_eq!(host::INSTANCE_CLASS_COUNT, 111);
    assert_eq!(
        INSTANCE_CLASSES.len(),
        host::INSTANCE_CLASS_COUNT,
        "the class list and its count disagree"
    );
}

#[test]
fn every_instance_member_is_a_measured_use_of_a_class() {
    let tables: BTreeSet<&str> = HOST_SURFACE
        .iter()
        .filter(|entry| entry.shape == HostShape::Table)
        .map(|entry| entry.name)
        .collect();
    let mut seen: BTreeSet<(&str, &str)> = BTreeSet::new();
    for entry in host::INSTANCE_SURFACE.iter() {
        assert!(
            tables.contains(entry.class),
            "`{}' is not a table-shaped host global",
            entry.class
        );
        assert!(
            host::find_member(entry.class, "new").is_some(),
            "`{}' has no measured `new', so it is not a class",
            entry.class
        );
        assert!(host::is_instance_class(entry.class));
        assert!(!entry.name.is_empty(), "a member without a name");
        assert!(
            seen.insert((entry.class, entry.name)),
            "`{}.{}' appears twice",
            entry.class,
            entry.name
        );
        assert_eq!(
            entry.evidence, "flow",
            "the shape has an unknown provenance"
        );
        assert!(
            entry.reads > 0,
            "`{}.{}' has no read",
            entry.class,
            entry.name
        );
        match entry.shape {
            MemberShape::Method => assert!(
                entry.method_calls > 0,
                "`{}.{}' is a method without a `:' use",
                entry.class,
                entry.name
            ),
            MemberShape::Function => assert!(
                entry.calls > entry.method_calls,
                "`{}.{}' is a function field without a dotted call",
                entry.class,
                entry.name
            ),
            MemberShape::Table => assert!(
                entry.indexes > 0,
                "`{}.{}' is a table without an index base",
                entry.class,
                entry.name
            ),
            MemberShape::Scalar => assert!(
                entry.values > 0,
                "`{}.{}' is a value without a read",
                entry.class,
                entry.name
            ),
        }
    }
}

#[test]
fn the_class_set_is_the_host_tables_with_new() {
    let measured = measured_classes();
    let listed: BTreeSet<String> = INSTANCE_CLASSES.iter().map(|s| s.to_string()).collect();
    assert_eq!(
        measured, listed,
        "the generated class list and the measured classes disagree"
    );
    assert_eq!(measured.len(), host::INSTANCE_CLASS_COUNT);
    for class in &measured {
        assert!(host::is_instance_class(class));
        assert!(host::find_member(class, "new").is_some());
    }
    // The control: a host table without `new` is not a class.
    let without_new = HOST_SURFACE
        .iter()
        .filter(|entry| entry.shape == HostShape::Table)
        .map(|entry| entry.name)
        .find(|name| host::find_member(name, "new").is_none());
    if let Some(name) = without_new {
        assert!(!host::is_instance_class(name));
        assert!(!host::is_instance_class("NoSuchClassAtAll"));
    }
}

#[test]
fn the_instance_surface_is_indexed_by_class() {
    let mut total = 0usize;
    for class in INSTANCE_CLASSES {
        let members = host::instance_members_of(class);
        assert!(
            members.iter().all(|entry| entry.class == class),
            "`{class}' borrowed a neighbour's run"
        );
        total = total.saturating_add(members.len());
    }
    assert_eq!(total, host::INSTANCE_ENTRIES);
    assert!(host::instance_members_of("NoSuchClassAtAll").is_empty());
    assert!(host::find_instance_member("CDrwMovieLibrary", "AddNewMovie").is_some());
    assert!(host::find_instance_member("CDrwMovieLibrary", "NoSuchMember").is_none());
}

// ------------------------------------------------------------------ the object `new` returns

#[test]
fn new_returns_a_fresh_object_and_its_methods_run() {
    let mut st = with_stub();
    let out = run(
        &mut st,
        "local a = CDrwMovieLibrary:new('x') local b = CDrwMovieLibrary:new('x') \
         return type(a), type(b), a == b, type(a.AddNewMovie)",
    )
    .unwrap();
    assert_eq!(out.len(), 4);
    assert_eq!(out[0].to_bytes().unwrap().as_slice(), b"table");
    assert_eq!(out[1].to_bytes().unwrap().as_slice(), b"table");
    assert!(
        out[2].is_nil(),
        "two `new` calls returned the same object; `new` means a fresh one"
    );
    assert_eq!(out[3].to_bytes().unwrap().as_slice(), b"function");

    // A method on the object runs and yields no value.
    let out = run(
        &mut st,
        "local a = CDrwMovieLibrary:new('x') local r = a:AddNewMovie('m') \
         if r == nil then return 'no value' end return 'value'",
    )
    .unwrap();
    assert_eq!(out[0].to_bytes().unwrap().as_slice(), b"no value");
}

#[test]
fn a_class_object_is_not_shared_between_calls_or_states() {
    let mut first = with_stub();
    let mut second = with_stub();
    let probe = "local a = CDrwMovieLibrary:new() a.mine = 5 \
                 return type(a), type(a.AddNewMovie), a.mine";
    let a = run(&mut first, probe).unwrap();
    let b = run(&mut second, probe).unwrap();
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(b.iter()) {
        assert_eq!(x.type_name(), y.type_name());
        assert_eq!(x.as_number(), y.as_number());
        assert_eq!(
            x.to_bytes().map(|b| b.to_vec()),
            y.to_bytes().map(|b| b.to_vec())
        );
    }
    assert_eq!(a[2].as_number(), Some(5.0));
}

// ------------------------------------------------------------------ refusals with names

#[test]
fn an_unknown_instance_member_is_a_named_refusal() {
    let stub = StubHost::new();
    // A near miss of the measured spelling: the trait refuses by name, naming the class.
    let err = stub
        .instance_member("CDrwMovieLibrary", "AddNewMoviee", &[], MemberShape::Method)
        .unwrap_err();
    assert!(
        err.message
            .starts_with("host instance member not in the surface: `AddNewMoviee'"),
        "unexpected message: {}",
        err.message
    );
    assert!(err.message.contains("`CDrwMovieLibrary'"));
    let err = stub
        .instance_data("CDrwMovieLibrary", "AddNewMoviee")
        .unwrap_err();
    assert!(err
        .message
        .starts_with("host instance member not in the surface"));

    // The control: the measured spelling answers, so the refusal is about the name.
    assert!(stub
        .instance_member("CDrwMovieLibrary", "AddNewMovie", &[], MemberShape::Method)
        .is_ok());

    // And a script does not get an invented member: an unmeasured field of an object is nil,
    // exactly as an unmeasured member of a host table is.
    let mut st = with_stub();
    let out = run(&mut st, "return CDrwMovieLibrary:new().NoSuchFieldAtAll").unwrap();
    assert!(out[0].is_nil());
}

#[test]
fn an_unknown_class_is_a_named_refusal() {
    let err = StubHost::new()
        .instance("NoSuchClassAtAll", &[])
        .unwrap_err();
    assert!(
        err.message.starts_with("host class not in the surface"),
        "unexpected message: {}",
        err.message
    );
    // The control: a measured class answers (with `None`: this host builds no object of its own,
    // and the installer's placeholder is the documented value).
    assert!(StubHost::new()
        .instance("CDrwMovieLibrary", &[])
        .unwrap()
        .is_none());
}

// ------------------------------------------------------------------ the layers, kept apart

#[test]
fn a_host_that_does_not_bind_instances_is_loud_but_still_returns_objects() {
    let mut st = State::new();
    sf_lua::install(&mut st);
    let report = host::install(
        &mut st,
        Rc::new(NoInstanceHost {
            stub: StubHost::new(),
        }),
    )
    .unwrap();
    assert_eq!(report.instance_factories, host::INSTANCE_CLASS_COUNT);

    // `new` is the installer's placeholder, so the object exists ...
    let out = run(&mut st, "return type(CDrwMovieLibrary:new())").unwrap();
    assert_eq!(out[0].to_bytes().unwrap().as_slice(), b"table");
    // ... and its method is loud, never a silent empty result.
    let err = run(&mut st, "return CDrwMovieLibrary:new():AddNewMovie('m')").unwrap_err();
    assert!(
        err.message
            .starts_with("host instance member not bound yet: `CDrwMovieLibrary.AddNewMovie'"),
        "unexpected message: {}",
        err.message
    );

    // The control: the same state installed with the stub runs the call.
    let mut stubbed = with_stub();
    run(
        &mut stubbed,
        "return CDrwMovieLibrary:new():AddNewMovie('m')",
    )
    .unwrap();
}

#[test]
fn a_host_that_binds_the_protocol_keeps_its_own_object() {
    let mut st = State::new();
    sf_lua::install(&mut st);
    host::install(
        &mut st,
        Rc::new(OwnObjectHost {
            stub: StubHost::new(),
        }),
    )
    .unwrap();
    let out = run(
        &mut st,
        "local a = CDrwMovieLibrary:new() return type(a), a.own",
    )
    .unwrap();
    assert_eq!(out[0].to_bytes().unwrap().as_slice(), b"table");
    assert_eq!(out[1].as_number(), Some(7.0));
    // The placeholder's members are not added on top of the host's object: its value is the
    // authority, exactly as for a global or a member.
    let out = run(&mut st, "return CDrwMovieLibrary:new().AddNewMovie").unwrap();
    assert!(out[0].is_nil());
}

#[test]
fn an_instance_call_with_the_wrong_arity_is_refused() {
    let mut st = State::new();
    sf_lua::install(&mut st);
    host::install(
        &mut st,
        Rc::new(ArityHost {
            stub: StubHost::new(),
        }),
    )
    .unwrap();

    let err = run(
        &mut st,
        "CDrwMovieLibrary:new():AddNewMovie('one', 'two') return 'ran'",
    )
    .unwrap_err();
    assert!(
        err.message
            .starts_with("bad argument count to `CDrwMovieLibrary.AddNewMovie'"),
        "unexpected message: {}",
        err.message
    );
    assert!(
        err.message.contains("expected 4 or more, got 2"),
        "the count is four and the call wrote two: {}",
        err.message
    );

    // The success that proves the refusal is about the count.
    let out = run(
        &mut st,
        "CDrwMovieLibrary:new():AddNewMovie('one', 'two', 'three', 'four') return 'ran'",
    )
    .unwrap();
    assert_eq!(out[0].to_bytes().unwrap().as_slice(), b"ran");
}

#[test]
fn no_instance_member_claims_a_decoded_arity() {
    let mut checked = 0usize;
    for entry in host::INSTANCE_SURFACE.iter() {
        assert!(
            !host::instance_arity(entry.class, entry.name).is_known(),
            "`{}.{}' claims a decoded arity without a register entry",
            entry.class,
            entry.name
        );
        checked = checked.saturating_add(1);
    }
    assert_eq!(checked, host::INSTANCE_ENTRIES);
    assert!(
        checked > 0,
        "the count is not evidence if the surface is empty"
    );

    let mut st = with_stub();
    run(
        &mut st,
        "local a = CDrwMovieLibrary:new() a:AddNewMovie() a:AddNewMovie(1,2,3,4,5,6) return 'ran'",
    )
    .unwrap();
}

#[test]
fn the_instance_layer_touches_no_global_and_no_member() {
    let mut members_only = State::new();
    sf_lua::install(&mut members_only);
    let before = host::install_stub_members(&mut members_only).unwrap();

    let mut with_instances = State::new();
    sf_lua::install(&mut with_instances);
    let after = host::install_stub(&mut with_instances).unwrap();

    // Every count but the new one is identical: the instance layer adds no name to the state.
    assert_eq!(before.entries, after.entries);
    assert_eq!(before.functions, after.functions);
    assert_eq!(before.tables, after.tables);
    assert_eq!(before.scalars, after.scalars);
    assert_eq!(before.skipped_existing, after.skipped_existing);
    assert_eq!(before.not_provided, after.not_provided);
    assert_eq!(before.members, after.members);
    assert_eq!(before.member_functions, after.member_functions);
    assert_eq!(before.member_tables, after.member_tables);
    assert_eq!(before.member_scalars, after.member_scalars);
    assert_eq!(before.member_not_provided, after.member_not_provided);
    assert_eq!(
        before.member_skipped_existing,
        after.member_skipped_existing
    );
    assert_eq!(before.instance_factories, 0);
    assert_eq!(after.instance_factories, host::INSTANCE_CLASS_COUNT);
    assert!(after.accounted_for());

    // The behavioural difference is exactly the object protocol: the wave U layer's `new`
    // yields nothing, the instance layer's `new` yields a table.
    let out = run(&mut members_only, "return type(CDrwMovieLibrary:new())").unwrap();
    assert_eq!(
        out[0].to_bytes().unwrap().as_slice(),
        b"nil",
        "install_members must keep the wave U stub"
    );
    let out = run(&mut with_instances, "return type(CDrwMovieLibrary:new())").unwrap();
    assert_eq!(out[0].to_bytes().unwrap().as_slice(), b"table");

    // The member surface itself is unchanged and still reachable.
    for entry in host::MEMBER_SURFACE.iter() {
        assert!(host::is_host_member(entry.owner, entry.name));
    }
    assert_eq!(
        host::INSTANCE_ENTRIES,
        census(&host::INSTANCE_SURFACE).members
    );
}
