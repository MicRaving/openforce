// SPDX-License-Identifier: GPL-3.0-or-later
//! The observed-arity walker and the arity model, over hand-written programs.
//!
//! Every count here is known by construction: the program is the input, the expected argument
//! count is written down, and the walker either agrees or the test fails. The traps that make
//! a naive census wrong are exercised one by one - a nested call, a multi-value last argument,
//! a dotted method call on a value, a name the program never calls, and a name shadowed by a
//! local - because each of them silently changes a count if it is mishandled (`Rust/AGENTS.md`
//! 4.10: a check that cannot fail is not a check).
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_script::observed::ObservationSet;
use sf_script::observed_arities;
use sf_script::observed_table;
use sf_script::surface::{SURFACE, SURFACE_ENTRIES};
use sf_script::{observed_arity, Arity, NameIndex};

/// Parse `src` and observe every call site of a register name.
fn observe(src: &str) -> ObservationSet {
    let index = NameIndex::register();
    let chunk = sf_lua::parse("test `observed'", src.as_bytes()).unwrap();
    let mut set = ObservationSet::new();
    set.observe_chunk(&chunk, &index);
    set
}

/// `(min, max, sites, exact_sites)` for a name; panics if the name was never called.
fn counts(set: &ObservationSet, name: &str) -> (u32, u32, u32, u32) {
    let row = set
        .row(name)
        .unwrap_or_else(|| panic!("expected a row for {name}"));
    (row.min, row.max, row.sites, row.exact)
}

// ------------------------------------------------------------- the three call forms

#[test]
fn a_method_call_counts_its_explicit_arguments() {
    // The receiver `f` does not count, so two written arguments observe two.
    let set = observe("local f = 0 f:AddAction(1, 2)");
    assert_eq!(counts(&set, "AddAction"), (2, 2, 1, 1));
    let row = set.row("AddAction").unwrap();
    assert_eq!(row.method_sites, 1);
    assert_eq!(row.free_sites, 0);
    assert_eq!(row.dotted_sites, 0);
}

#[test]
fn a_free_call_counts_its_arguments() {
    let set = observe("Log('a') Log('a', 'b')");
    assert_eq!(counts(&set, "Log"), (1, 2, 2, 2));
    assert_eq!(set.row("Log").unwrap().free_sites, 2);
}

#[test]
fn a_dotted_call_excludes_the_explicit_receiver() {
    // `CUtlConfigFile.SetString(cfg, 'k', 'v')` passes the receiver explicitly as parameter
    // zero, so three written arguments observe two.
    let dotted = observe("local c = 0 CUtlConfigFile.SetString(c, 'k', 'v')");
    assert_eq!(counts(&dotted, "SetString"), (2, 2, 1, 1));
    assert_eq!(dotted.row("SetString").unwrap().dotted_sites, 1);

    // The `:` form observes the same number, which is the point of the subtraction.
    let method = observe("local c = 0 c:SetString('k', 'v')");
    assert_eq!(counts(&method, "SetString"), (2, 2, 1, 1));
}

// ------------------------------------------------------------- the traps

#[test]
fn a_multi_value_last_argument_is_a_lower_bound_not_an_exact_count() {
    // `Refresh()` may hand over several values, so `Log` receives at least two.
    let set = observe("Log('a', Refresh())");
    assert_eq!(counts(&set, "Log"), (2, 2, 1, 0));
    assert_eq!(
        set.row("Log").unwrap().counts.len(),
        0,
        "kept out of the exact histogram"
    );
    assert_eq!(set.inexact_sites, 1);
    // The nested call is exact and counted on its own.
    assert_eq!(counts(&set, "Refresh"), (0, 0, 1, 1));
}

#[test]
fn nested_calls_are_each_counted() {
    let set = observe("Log(Refresh())");
    assert_eq!(counts(&set, "Log"), (1, 1, 1, 0));
    assert_eq!(counts(&set, "Refresh"), (0, 0, 1, 1));
    assert_eq!(set.sites, 2);
    assert_eq!(set.exact_sites, 1);
    assert_eq!(set.inexact_sites, 1);
}

#[test]
fn arg_derived_last_arguments_are_inexact() {
    // `arg` is the vararg table of a vararg function; a site that ends in it is a lower bound.
    let set = observe("function f(...) Log(arg) end");
    assert_eq!(counts(&set, "Log"), (1, 1, 1, 0));
    // `arg.n` is derived from `arg` and is treated the same conservative way.
    let set = observe("function f(...) Log('a', arg.n) end");
    assert_eq!(counts(&set, "Log"), (2, 2, 1, 0));
}

#[test]
fn a_name_never_called_has_no_row() {
    // Negative control: a program that calls one name leaves every other name untouched.
    let set = observe("Log('x')");
    assert!(set.row("Log").is_some());
    assert!(set.row("Refresh").is_none());
    assert!(set.row("AddAction").is_none());
    assert_eq!(set.names_with_sites(), 1);
}

#[test]
fn a_name_shadowed_by_a_local_is_not_a_register_call() {
    // `local Log` makes `Log(...)` a call of a local, which is not the engine's free function.
    let set = observe("local Log = 0 Log('a', 'b', 'c')");
    assert!(set.row("Log").is_none());
    assert_eq!(set.names_with_sites(), 0);
}

#[test]
fn the_call_form_must_match_the_declaration() {
    // A free name reached with `:` is not the engine's function, and a method name called as
    // a global is not either.
    let set = observe("local o = 0 o:Log('a')");
    assert!(set.row("Log").is_none());
    let set = observe("AddAction(1)");
    assert!(set.row("AddAction").is_none());
}

#[test]
fn calls_inside_every_expression_position_are_seen() {
    let set = observe(
        "local t = { Log('a') }\n\
         if Log('b') then Log('c') end\n\
         while Log('d') do break end\n\
         for i = Log('e'), Log('f') do Log('g') end\n\
         return Log('h')",
    );
    // a, b, c, d, e, f, g, h.
    assert_eq!(counts(&set, "Log"), (1, 1, 8, 8));
}

#[test]
fn the_census_adds_up() {
    let set = observe("Log('a') Log(Refresh()) local f = 0 f:AddAction(1)");
    assert_eq!(set.sites, 4);
    assert_eq!(set.sites, set.exact_sites + set.inexact_sites);
    let histogram: u64 = set.histogram().values().copied().sum();
    assert_eq!(histogram, set.exact_sites);
    assert_eq!(set.names_with_sites(), 3);
    assert_eq!(set.names_with_exact_sites(), 3);
    // `AddAction(1)` written as a free call of a method name is not a register call site.
    let skipped = observe("AddAction(1)");
    assert_eq!(skipped.sites, 0);
}

// ------------------------------------------------------------- the corpus walker

#[test]
fn a_directory_census_moves_with_its_input() {
    // Positive control for the corpus path (`cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8): the census is a measurement
    // of what is on disk, not a constant. A seeded file moves it, and a file that will not
    // parse is recorded rather than fatal.
    let dir = std::env::temp_dir().join(format!("sf-script-observed-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("a.lua"), b"Log('x')").unwrap();
    std::fs::write(dir.join("b.lua"), b"local f = 0 f:AddAction(1, 2)").unwrap();

    let index = NameIndex::register();
    let first = sf_script::observed::observe_directory(&dir, &index);
    assert!(first.clean());
    assert_eq!(first.files, 2);
    assert_eq!(first.parsed, 2);
    assert_eq!(counts(&first.set, "Log"), (1, 1, 1, 1));
    assert_eq!(counts(&first.set, "AddAction"), (2, 2, 1, 1));

    // Seed a change and a bad file; the numbers move and the failure is recorded, not raised.
    std::fs::write(dir.join("c.lua"), b"Log('y') Log(Refresh())").unwrap();
    std::fs::write(dir.join("bad.lua"), b"this is not lua (").unwrap();
    let second = sf_script::observed::observe_directory(&dir, &index);
    assert_eq!(second.files, 4);
    assert_eq!(second.parsed, 3);
    assert_eq!(second.parse_failures.len(), 1);
    assert_eq!(counts(&second.set, "Log"), (1, 1, 3, 2));
    assert_eq!(counts(&second.set, "Refresh"), (0, 0, 1, 1));

    let _ = std::fs::remove_dir_all(&dir);
}

// ------------------------------------------------------------- the arity model

#[test]
fn observed_arity_is_a_lower_bound_that_never_refuses_a_call() {
    let observed = Arity::Observed {
        min: 2,
        max: 4,
        sites: 9,
    };
    assert!(observed.is_observed());
    assert!(
        !observed.is_known(),
        "an observation is not a wrapper declaration"
    );
    // A lower bound cannot refuse anything: a script may pass fewer arguments than declared.
    assert!(observed.accepts(0));
    assert!(observed.accepts(3));
    assert!(observed.accepts(100));
    assert!(observed.describe().contains("at least 2"));
}

#[test]
fn the_generated_table_is_a_complete_consistent_census() {
    let arities = observed_arities();
    assert_eq!(arities.len(), SURFACE.len());
    assert_eq!(observed_table::OBSERVED_ENTRIES, SURFACE_ENTRIES);
    assert_eq!(
        observed_table::OBSERVED_WITH_SITES + observed_table::OBSERVED_NEVER_CALLED,
        observed_table::OBSERVED_ENTRIES
    );
    // The negative control: the corpus does not call some declarations, and they stay unknown.
    let unknown_count = arities
        .iter()
        .filter(|arity| matches!(arity, Arity::Unknown { .. }))
        .count();
    assert_eq!(unknown_count, observed_table::OBSERVED_NEVER_CALLED);
    assert!(unknown_count > 0, "some declaration must remain unobserved");

    let observed = arities.iter().filter(|a| a.is_observed()).count();
    assert_eq!(observed, observed_table::OBSERVED_WITH_SITES);
    for arity in arities {
        assert!(
            !arity.is_known(),
            "no observation may become a declared arity"
        );
        if let Arity::Observed { min, max, sites } = *arity {
            assert!(sites >= 1);
            assert!(min <= max);
        }
    }

    // The exact histogram is the exact site count, and the two site kinds partition the total.
    let histogram: u64 = observed_table::COUNT_HISTOGRAM
        .iter()
        .map(|(_, n)| *n)
        .sum();
    assert_eq!(histogram, observed_table::OBSERVED_EXACT_SITES);
    assert_eq!(
        observed_table::OBSERVED_EXACT_SITES + observed_table::OBSERVED_INEXACT_SITES,
        observed_table::OBSERVED_TOTAL_SITES
    );
}

#[test]
fn observed_arity_looks_up_by_name() {
    match observed_arity("AddAction") {
        Some(Arity::Observed { min, sites, .. }) => {
            assert!(min >= 1);
            assert!(sites >= 1);
        }
        other => panic!("AddAction should carry a measured lower bound, got {other:?}"),
    }
    // A name the register does not list has no entry.
    assert!(observed_arity("NoSuchName").is_none());
}
