// SPDX-License-Identifier: GPL-3.0-or-later
//! End-to-end bridge tests: everything here runs through the real `sf_lua::State`.
//!
//! The point of these tests is that the machinery is proven by execution - a script calls a
//! name and the host answers, or refuses - rather than by describing what it would do. Each
//! refusal has a matching success, so every check here can be seen to fail on seeded input
//! (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_lua::{LuaErrorKind, State, Value};
use sf_script::demo::ConfigFileObject;
use sf_script::surface::{
    census, CLASS_NAMES, SURFACE, SURFACE_CASELESS_NAME_REPEATS, SURFACE_CLASSES,
    SURFACE_CLASS_METHODS, SURFACE_DISTINCT_NAMES, SURFACE_ENTRIES, SURFACE_FREE_FUNCTIONS,
};
use sf_script::{Arity, InstallReport, ObjectHandle, ScriptServer, Target, HANDLE_TAG};

/// A state with the Lua runtime's own library and a host carrying the worked bindings.
fn host_with_demos() -> (State, ScriptServer, InstallReport) {
    let mut st = State::new();
    sf_lua::install(&mut st);
    let server = ScriptServer::with_demonstrations().unwrap();
    let report = server.install(&mut st).unwrap();
    (st, server, report)
}

/// A state with the whole register installed and nothing implemented.
fn host_plain() -> (State, InstallReport) {
    let mut st = State::new();
    sf_lua::install(&mut st);
    let report = sf_script::install(&mut st).unwrap();
    (st, report)
}

fn run(st: &mut State, src: &str) -> Result<Vec<Value>, sf_lua::LuaError> {
    sf_lua::run(st, "file `bridge.lua'", src.as_bytes())
}

fn text(value: &Value) -> String {
    String::from_utf8_lossy(&value.to_bytes().unwrap()).into_owned()
}

/// A `CUtlConfigFile` object the way the host would make one, installed as the global `cfg`.
fn with_config(server: &ScriptServer, st: &mut State) -> ObjectHandle {
    let handle = server
        .register_object("CUtlConfigFile", Box::new(ConfigFileObject::new()))
        .unwrap();
    st.set_global("cfg", server.handle_value(handle));
    handle
}

// ------------------------------------------------------------------ the surface table

#[test]
fn surface_census_matches_the_register() {
    let counted = census(&SURFACE);
    assert_eq!(SURFACE_ENTRIES, 757);
    assert_eq!(counted.entries, SURFACE_ENTRIES);
    assert_eq!(SURFACE_CLASS_METHODS, 443);
    assert_eq!(counted.methods, SURFACE_CLASS_METHODS);
    assert_eq!(SURFACE_FREE_FUNCTIONS, 314);
    assert_eq!(counted.free, SURFACE_FREE_FUNCTIONS);
    assert_eq!(SURFACE_CLASSES, 49);
    assert_eq!(counted.classes, SURFACE_CLASSES);
    // Lua identifiers are case-sensitive, so every one of the 757 declarations has a distinct
    // name. The register's earlier "756 distinct names" is a case-insensitive count - the
    // register holds `CGdFigure.GetNPCID` and, as a free function, `GetNpcId`.
    assert_eq!(SURFACE_DISTINCT_NAMES, SURFACE_ENTRIES);
    assert_eq!(counted.distinct_names, SURFACE_DISTINCT_NAMES);
    assert_eq!(SURFACE_CASELESS_NAME_REPEATS, 1);
    assert_eq!(counted.caseless_name_repeats, SURFACE_CASELESS_NAME_REPEATS);
    assert_eq!(CLASS_NAMES.len(), SURFACE_CLASSES);
    // Every declaration carries the address the register recorded for it.
    assert!(SURFACE.iter().all(|entry| entry.address != 0));

    // The one caseless collision, spelled out.
    let npc: Vec<_> = SURFACE
        .iter()
        .filter(|entry| entry.name.eq_ignore_ascii_case("GetNPCID"))
        .collect();
    assert_eq!(npc.len(), 2);
    assert_ne!(npc[0].name, npc[1].name);
    assert_eq!(npc[0].class, Some("CGdFigure"));
}

#[test]
fn census_counts_whatever_register_it_is_given() {
    // Negative control for the census above: a seeded register must move the numbers, so the
    // check is a check and not a constant that happens to match.
    let full = census(&SURFACE);
    let seeded = census(&SURFACE[0..1]);
    assert_eq!(seeded.entries, 1);
    assert_eq!(seeded.methods, 1);
    assert_eq!(seeded.free, 0);
    assert_ne!(seeded.entries, full.entries);
    assert_ne!(seeded.methods, full.methods);
    assert_ne!(seeded.distinct_names, full.distinct_names);
}

// ------------------------------------------------------------------------- installation

#[test]
fn install_gives_every_declaration_a_home() {
    let (_st, server, report) = host_with_demos();
    assert_eq!(report.entries, SURFACE_ENTRIES);
    assert_eq!(report.class_tables, SURFACE_CLASSES);
    assert!(report.methods_accounted_for());
    assert!(report.free_accounted_for());
    // Four of the 443 class methods are the worked bindings, so 439 got the loud stub.
    assert_eq!(report.bound, 4);
    assert_eq!(report.methods, SURFACE_CLASS_METHODS - 4);
    // One free binding, and the two names the runtime already provides.
    assert_eq!(report.shadowed, vec!["type", "foreach"]);
    assert_eq!(
        report.free_globals + report.shadowed.len(),
        SURFACE_FREE_FUNCTIONS
    );

    // The class tables are globals, and the method totals add up across them.
    let methods: usize = CLASS_NAMES
        .iter()
        .map(|class| {
            let table = server.class_table(class).unwrap();
            let cells = table.borrow().len();
            assert!(cells > 0, "class {class} has no table");
            cells
        })
        .sum();
    assert_eq!(methods, SURFACE_CLASS_METHODS);
}

#[test]
fn shadowed_names_keep_the_runtime_versions() {
    let (mut st, report) = host_plain();
    assert_eq!(report.shadowed, vec!["type", "foreach"]);
    // `type` and `foreach` still work: an unbound stub in their place would be a regression.
    let out = run(&mut st, "return type(1)").unwrap();
    assert_eq!(text(&out[0]), "number");
    let out = run(
        &mut st,
        "count = 0 foreach({10, 20}, function() count = count + 1 end) return count",
    )
    .unwrap();
    assert_eq!(out[0].as_number(), Some(2.0));
}

#[test]
fn a_state_can_find_the_host_that_installed_it() {
    let (st, _report) = host_plain();
    let server = sf_script::server_of(&st).unwrap();
    assert_eq!(server.object_count(), 0);
    let fresh = State::new();
    assert!(sf_script::server_of(&fresh).is_none());
}

// ------------------------------------------------------------------- bound declarations

#[test]
fn a_script_calls_a_bound_free_function_and_gets_its_value() {
    let (mut st, _server, _report) = host_with_demos();
    st.take_output();
    let out = run(&mut st, "return Log('hello', 42)").unwrap();
    // "hello" + tab + "42" + newline.
    assert_eq!(out[0].as_number(), Some(9.0));
    assert_eq!(String::from_utf8_lossy(&st.take_output()), "hello\t42\n");
}

#[test]
fn a_script_calls_a_bound_method_on_a_live_handle() {
    let (mut st, server, _report) = host_with_demos();
    let handle = with_config(&server, &mut st);

    run(&mut st, "cfg:SetString('mode', 'skirmish')").unwrap();
    let out = run(&mut st, "return cfg:GetString('mode')").unwrap();
    assert_eq!(text(&out[0]), "skirmish");

    // The write really went into the host object, not into a Lua table.
    let stored = server
        .inspect_object::<ConfigFileObject, _>(handle, |store| store.get("mode").map(str::to_owned))
        .unwrap();
    assert_eq!(stored.as_deref(), Some("skirmish"));
    assert!(server.is_live(handle));
    assert_eq!(server.object_count(), 1);

    // A missing key is nil, and a second object has its own store.
    let out = run(&mut st, "return cfg:GetString('absent')").unwrap();
    assert!(out[0].is_nil());
    let other = server
        .register_object("CUtlConfigFile", Box::new(ConfigFileObject::new()))
        .unwrap();
    st.set_global("other", server.handle_value(other));
    let out = run(&mut st, "return other:GetString('mode')").unwrap();
    assert!(out[0].is_nil(), "objects must not share a store");
}

#[test]
fn get_int_and_get_bool_read_a_global_table_and_fall_back() {
    let (mut st, server, _report) = host_with_demos();
    with_config(&server, &mut st);
    // 0x007883C0/0x007885F0: the first name is a global, the second a field of it, the third
    // the fallback the wrapper 0x007891B0 returns when the lookup fails.
    run(
        &mut st,
        "Settings = { width = 640, tall = 1, zero = 0, text = 'x', num = '12' }",
    )
    .unwrap();
    let int = |st: &mut State, src: &str| run(st, src).unwrap()[0].as_number();
    assert_eq!(
        int(&mut st, "return cfg:GetInt('Settings', 'width', 7)"),
        Some(640.0)
    );
    // A number converts to a C int (truncation toward zero).
    run(&mut st, "Settings.frac = 2.9").unwrap();
    assert_eq!(
        int(&mut st, "return cfg:GetInt('Settings', 'frac', 7)"),
        Some(2.0)
    );
    // A numeric string counts (Lua 4.0's lua_isnumber).
    assert_eq!(
        int(&mut st, "return cfg:GetInt('Settings', 'num', 7)"),
        Some(12.0)
    );
    // A missing field, a non-numeric field and a missing global all give the fallback.
    assert_eq!(
        int(&mut st, "return cfg:GetInt('Settings', 'absent', 7)"),
        Some(7.0)
    );
    assert_eq!(
        int(&mut st, "return cfg:GetInt('Settings', 'text', 7)"),
        Some(7.0)
    );
    assert_eq!(
        int(&mut st, "return cfg:GetInt('Nope', 'width', 7)"),
        Some(7.0)
    );
    // The fallback is returned as given (the wrapper returns its third argument).
    assert_eq!(
        int(&mut st, "return cfg:GetInt('Nope', 'width', 3.5)"),
        Some(3.5)
    );

    let truth = |st: &mut State, src: &str| match run(st, src).unwrap()[0] {
        Value::Bool(b) => b,
        _ => panic!("not a bool"),
    };
    // This VM runs Lua 4.0 semantics: `true`/`false` are not literals (they read as nil globals),
    // so the bool fallbacks come from Rust values.
    st.set_global("yes", Value::Bool(true));
    st.set_global("no", Value::Bool(false));
    assert!(truth(&mut st, "return cfg:GetBool('Settings', 'tall', no)"));
    assert!(!truth(
        &mut st,
        "return cfg:GetBool('Settings', 'zero', yes)"
    ));
    // The engine's epsilon: a float within +/-1.1920929e-07 is false.
    run(&mut st, "Settings.tiny = 1e-8").unwrap();
    assert!(!truth(
        &mut st,
        "return cfg:GetBool('Settings', 'tiny', yes)"
    ));
    run(&mut st, "Settings.big = -1").unwrap();
    assert!(truth(&mut st, "return cfg:GetBool('Settings', 'big', no)"));
    // A failed lookup answers the fallback's truth.
    assert!(truth(&mut st, "return cfg:GetBool('Nope', 'x', yes)"));
    assert!(!truth(&mut st, "return cfg:GetBool('Nope', 'x', no)"));
}

#[test]
fn a_variadic_bound_free_function_accepts_any_count() {
    let (mut st, _server, _report) = host_with_demos();
    // `Log` is declared `Host { 0, MAX }`, so every count is accepted; the arity refusal is
    // exercised where a count exists, below.
    assert!(run(&mut st, "Log()").is_ok());
    assert!(run(&mut st, "Log(1, 2, 3)").is_ok());
}

// ------------------------------------------------------------------------- refusals

#[test]
fn an_unbound_declaration_says_so_loudly() {
    let (mut st, _server, _report) = host_with_demos();

    // Through the class table, as a script would write it.
    let err = run(&mut st, "return CGdFigure.GetACBase()").unwrap_err();
    assert_eq!(err.kind, LuaErrorKind::Runtime);
    assert_eq!(
        err.message,
        "script API not bound yet: CGdFigure.GetACBase (0067ca79)"
    );

    // A free function, and a method reached through a handle: see the test below. Here the
    // negative control - a *bound* name does not produce this message.
    let err = run(&mut st, "return Refresh()").unwrap_err();
    assert_eq!(
        err.message,
        "script API not bound yet: free.Refresh (007bd0f0)"
    );
    assert!(run(&mut st, "Log('bound')").is_ok());
}

#[test]
fn an_unimplemented_method_on_a_handle_says_so_loudly() {
    let (mut st, server, _report) = host_with_demos();
    with_config(&server, &mut st);
    let err = run(&mut st, "return cfg:GetFloat('mode')").unwrap_err();
    assert_eq!(
        err.message,
        "script API not bound yet: CUtlConfigFile.GetFloat (00792120)"
    );
    // Negative control: an implemented method on the same handle does not raise.
    assert!(run(&mut st, "return cfg:GetString('mode')").is_ok());
}

#[test]
fn a_stale_handle_is_refused_and_never_dereferenced() {
    let (mut st, server, _report) = host_with_demos();
    let handle = with_config(&server, &mut st);
    assert!(run(&mut st, "return cfg:GetString('mode')").is_ok());

    assert!(server.release_object(handle));
    assert!(!server.is_live(handle));
    assert!(!server.release_object(handle), "release is not idempotent");

    let err = run(&mut st, "return cfg:GetString('mode')").unwrap_err();
    assert_eq!(err.kind, LuaErrorKind::Runtime);
    assert!(
        err.message
            .starts_with("unknown object handle CUtlConfigFile#"),
        "unexpected message: {}",
        err.message
    );
    assert!(err.message.contains("released or never issued"));
    assert_eq!(server.object_count(), 0);
}

#[test]
fn a_handle_of_another_class_is_refused() {
    let (mut st, server, _report) = host_with_demos();
    with_config(&server, &mut st);
    // An object registered as some other register class, handed to a CUtlConfigFile method.
    let other = server
        .register_object("CUtlString", Box::new(OtherObject))
        .unwrap();
    st.set_global("alien", server.handle_value(other));

    let err = run(&mut st, "return CUtlConfigFile.GetString(alien, 'mode')").unwrap_err();
    assert!(
        err.message
            .contains("bad self to `GetString' (CUtlConfigFile handle expected, got CUtlString)"),
        "unexpected message: {}",
        err.message
    );

    // Not a handle at all, either.
    let err = run(&mut st, "return CUtlConfigFile.GetString(42, 'mode')").unwrap_err();
    assert!(
        err.message
            .contains("script object handle expected, got number"),
        "unexpected message: {}",
        err.message
    );
}

#[test]
fn a_wrong_argument_count_is_refused() {
    let (mut st, server, _report) = host_with_demos();
    with_config(&server, &mut st);

    let err = run(&mut st, "return cfg:GetString()").unwrap_err();
    assert_eq!(err.kind, LuaErrorKind::Runtime);
    assert_eq!(
        err.message,
        "bad argument count to `GetString' (expected 1, got 0)"
    );

    let err = run(&mut st, "cfg:SetString('only-one')").unwrap_err();
    assert_eq!(
        err.message,
        "bad argument count to `SetString' (expected 2, got 1)"
    );

    let err = run(&mut st, "cfg:SetString('a', 'b', 'c')").unwrap_err();
    assert_eq!(
        err.message,
        "bad argument count to `SetString' (expected 2, got 3)"
    );

    // Negative control: the counts the bindings declare are accepted.
    assert!(run(&mut st, "cfg:SetString('a', 'b')").is_ok());
    assert!(run(&mut st, "return cfg:GetString('a')").is_ok());
}

#[test]
fn registering_an_object_of_an_unknown_class_is_refused() {
    let (_st, server, _report) = host_with_demos();
    let err = server
        .register_object("CNoSuchClass", Box::new(OtherObject))
        .unwrap_err();
    assert!(
        err.message.contains("unknown script class `CNoSuchClass'"),
        "unexpected message: {}",
        err.message
    );
}

#[test]
fn binding_a_name_the_register_does_not_list_is_refused() {
    let server = ScriptServer::new();
    let err = server.bind_free("NoSuchFunction", Arity::unrecovered(), |_, _, _| {
        Ok(Vec::new())
    });
    assert!(
        err.unwrap_err()
            .message
            .contains("is not a declaration in the script-API register"),
        "a name outside the register must not be bindable"
    );
    let err = server.bind_method(
        "CGdFigure",
        "NoSuchMethod",
        Arity::unrecovered(),
        |_, _, _| Ok(Vec::new()),
    );
    assert!(err.is_err());
    // Negative control: the register's own names are bindable.
    assert!(server
        .bind_method(
            "CGdFigure",
            "GetACBase",
            Arity::unrecovered(),
            |_, _, _| Ok(vec![Value::Number(0.0)])
        )
        .is_ok());
}

// ------------------------------------------------------------ arity provenance

#[test]
fn every_declaration_carries_the_decoded_arity() {
    // The declared arity is now **decoded from the original wrapper** (golden binary, via
    // `evidence/decode_wrapper_arity.py` -> `src/declared_table.rs`). What this test pins is
    // the shape of that claim: 750 of the 757 register entries carry a decoded count, the 7
    // that do not are the Lua core's own built-ins the register also lists (their wrapper is
    // Lua itself, so a decode would be meaningless), and a binding's own count still wins.
    let (_st, server, _report) = host_with_demos();
    let mut known = 0usize;
    let mut unrecovered = 0usize;
    let mut host = 0usize;
    for entry in SURFACE.iter() {
        let target = match entry.class {
            Some(class) => Target::Method {
                class,
                name: entry.name,
            },
            None => Target::Free { name: entry.name },
        };
        let arity = server.arity_of(target).unwrap();
        if arity.is_known() {
            known = known.saturating_add(1);
        }
        if arity == Arity::unrecovered() {
            unrecovered = unrecovered.saturating_add(1);
        }
        if matches!(arity, Arity::Host { .. }) {
            host = host.saturating_add(1);
        }
    }
    assert_eq!(
        known + unrecovered + host,
        SURFACE_ENTRIES,
        "every entry is decoded, host-declared, or explicitly unrecovered"
    );
    assert_eq!(host, 5, "the five worked bindings declare their own count");
    assert_eq!(unrecovered, 7, "the Lua core's built-ins stay unrecovered");
    assert_eq!(known, SURFACE_ENTRIES - 7 - 5);

    // Two worked examples from the parent's ABI payload, decoded here independently:
    // `ushort GetACBase(CGdFigure*, ushort)` -> one script argument; and
    // `bool AddAction(CGdFigure*, ushort, SGtFigureAction*)` -> two.
    let get_ac = server
        .arity_of(Target::Method {
            class: "CGdFigure",
            name: "GetACBase",
        })
        .unwrap();
    assert_eq!(get_ac, Arity::declared(1));
    let add_action = server
        .arity_of(Target::Method {
            class: "CGdFigure",
            name: "AddAction",
        })
        .unwrap();
    assert_eq!(add_action, Arity::declared(2));
    // The payload's own zero-argument example: `UseMasterFadeDistance` reads no arguments.
    let fade = server.arity_of(Target::Method {
        class: "CDrwObject",
        name: "UseMasterFadeDistance",
    });
    assert_eq!(fade, Some(Arity::declared(0)), "{fade:?}");

    // A decoded count is a *minimum*: the wrapper reads that many and ignores extras, which
    // the official scripts rely on at three call sites (AttachSound, GetObject, SetColor).
    assert!(get_ac.accepts(1));
    assert!(get_ac.accepts(2), "extras are ignored, not refused");
    assert!(!get_ac.accepts(0), "too few arguments is refused");

    // The worked bindings declare their own count, kept distinct from a recovered one.
    let log = server.arity_of(Target::Free { name: "Log" }).unwrap();
    assert_eq!(
        log,
        Arity::Host {
            min: 0,
            max: usize::MAX
        }
    );
    assert!(!log.is_known());
    assert_eq!(
        server
            .arity_of(Target::Method {
                class: "CUtlConfigFile",
                name: "GetString"
            })
            .unwrap(),
        Arity::Host { min: 1, max: 1 }
    );
}

#[test]
fn arity_acceptance_is_what_the_declaration_says() {
    let unknown = Arity::Unknown {
        checked_at_runtime: false,
    };
    assert!(unknown.accepts(0));
    assert!(unknown.accepts(9));
    let exact = Arity::Host { min: 1, max: 1 };
    assert!(!exact.accepts(0));
    assert!(exact.accepts(1));
    assert!(!exact.accepts(2));
    let open = Arity::Known {
        min: 2,
        max: usize::MAX,
    };
    assert!(!open.accepts(1));
    assert!(open.accepts(2));
    assert!(open.accepts(50));
    assert!(Arity::Host { min: 2, max: 4 }.accepts(3));
    assert_eq!(exact.describe(), "1");
    assert_eq!(open.describe(), "2 or more");
    assert!(open.is_known());
}

// --------------------------------------------------------------------- the handle value

#[test]
fn a_handle_value_carries_no_pointer_and_survives_a_release() {
    let (mut st, server, _report) = host_with_demos();
    let handle = with_config(&server, &mut st);
    let value = server.handle_value(handle);
    assert_eq!(value.type_name(), "userdata");
    match &value {
        Value::UserData(userdata) => {
            assert_eq!(userdata.tag(), HANDLE_TAG);
            assert_eq!(
                userdata.downcast_ref::<ObjectHandle>().copied(),
                Some(handle)
            );
        }
        other => panic!("handle value is {}", other.type_name()),
    }
    // The value still exists after the object is gone: it is a name, not a reference.
    assert!(server.release_object(handle));
    assert!(!value.is_nil());
}

/// A host object of another register class, used to check the class half of a handle.
struct OtherObject;

impl sf_script::ScriptObject for OtherObject {
    fn class(&self) -> &'static str {
        "CUtlString"
    }

    fn as_any(&self) -> &dyn std::any::Any {
        self
    }

    fn as_any_mut(&mut self) -> &mut dyn std::any::Any {
        self
    }
}
