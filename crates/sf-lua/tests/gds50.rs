// SPDX-License-Identifier: GPL-3.0-or-later
//! Demons of the Past's GDS library, executed by the Lua 5.0 dialect.
//!
//! `base\script\GDS\GdsBase.lua` is the entry point of the game's data-driven script
//! system: it `dofile`s the whole GDS tree (systems, parameter tables, and the `Define*`
//! registrations), then registers states, events, conditions and actions. This test runs
//! that file against the recording stub host (`tests/sf2/mod.rs`), so the `Define*` tables
//! must load even though no engine exists. It reports how far the initialization got.
//!
//! Skip when `SPELLFORCE2_INSTALL` (or DotP) is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod sf2;

use std::path::Path;

use sf_lua::Value;

#[test]
fn the_gds_library_initializes_under_lua_50() {
    let Some(installs) = sf2::Installs::from_env() else {
        println!("skip: SPELLFORCE2_INSTALL is not set (point it at the Gold install)");
        return;
    };
    let Some(dotp) = installs.dotp.clone() else {
        println!("skip: the Demons of the Past install (base\\script\\GDS) is absent");
        return;
    };
    let gds = dotp.join("base").join("script").join("GDS");
    if !gds.is_dir() {
        println!("skip: the GDS library is absent");
        return;
    }

    // 1. Scan the GDS tree for the globals it calls, indexes and defines.
    let mut sources: Vec<(String, Vec<u8>)> = Vec::new();
    collect_lua(&gds, &gds, &mut sources);
    sources.sort_by(|a, b| a.0.cmp(&b.0));
    let mut scan = sf2::Scan::default();
    let mut unparsed: Vec<String> = Vec::new();
    for (name, bytes) in &sources {
        match sf_lua::parse50(&format!("file `{name}'"), bytes) {
            Ok(chunk) => {
                let s = sf2::source_globals(&chunk);
                scan.called.extend(s.called);
                scan.indexed.extend(s.indexed);
                scan.assigned.extend(s.assigned);
            }
            Err(e) => unparsed.push(format!("{name}: {e}")),
        }
    }

    // 2. The host: the 4.0 globals, the 5.0 overlay, a file reader over the installs and a
    //    recording stand-in for every engine function the tree calls.
    let host = sf2::RecordingHost::new(&installs);
    let mut st = host.state(&scan);
    // Globals the engine sets before it loads GdsBase.lua (the script's own fallbacks show
    // the pattern: `if not ksGdsPath then ...`). `SCRIPTCHECK` and `DEBUG` stay nil, which
    // selects the release path (no logfile, no file access).
    st.set_global("ksToolLuaPath", Value::str("base\\script\\"));

    // 3. Prove the recording host works before the GDS tree redefines the action names as
    //    Lua wrappers: this is the engine function `DefineAction` registers for the
    //    `EntityTimerStart` action.
    let probe = sf_lua::run50(&mut st, "probe", b"return EntityTimerStart{Name = 'probe'}");
    let probe_calls = host
        .calls
        .borrow()
        .get("EntityTimerStart")
        .copied()
        .unwrap_or(0);
    println!(
        "  engine probe EntityTimerStart: {:?} ({} recorded call(s)); result {probe:?}",
        probe.as_ref().map(|_| "a value").unwrap_or("error"),
        probe_calls
    );
    assert!(
        matches!(&probe, Ok(v) if v.first().and_then(Value::as_number) == Some(0.0))
            && probe_calls == 1,
        "the recording engine stub did not answer EntityTimerStart: {probe:?}"
    );

    // 4. Run the entry point.
    let entry = gds.join("GdsBase.lua");
    let src = std::fs::read(&entry).expect("read GdsBase.lua");
    let result = sf_lua::run50(&mut st, &format!("file `{}'", entry.display()), &src);

    let table_len = |st: &sf_lua::State, name: &str| -> Option<usize> {
        match st.get_global(name) {
            Value::Table(t) => Some(t.borrow().len()),
            _ => None,
        }
    };
    let calls_before = host.calls.borrow().clone();
    let reads = *host.reads.borrow();
    println!(
        "GDS: {} source files scanned, {} engine functions stubbed ({} calls), {reads} dofile(s)",
        sources.len(),
        sf2::engine_stub_names(&scan).len(),
        calls_before.values().sum::<usize>(),
    );
    for name in ["tStateSpecs", "tEventSpecs", "tActionConditionSpecs"] {
        println!("  {name}: {:?} entries", table_len(&st, name));
    }
    if let Err(e) = &result {
        println!("GDS initialization FAILED: {e}");
        for u in unparsed.iter().take(5) {
            println!("  unparsed: {u}");
        }
        panic!("GdsBase.lua did not initialize: {e}");
    }
    assert!(
        unparsed.is_empty(),
        "{} GDS files did not parse: {:?}",
        unparsed.len(),
        unparsed.first()
    );
    assert!(
        reads >= 40,
        "only {reads} dofiles ran; the tree did not load"
    );
    for name in ["tStateSpecs", "tEventSpecs", "tActionConditionSpecs"] {
        let n = table_len(&st, name).unwrap_or(0);
        assert!(n > 0, "{name} did not gain any entry");
    }
    assert!(
        matches!(st.get_global("SCRIPTSYSTEM"), Value::Bool(true)),
        "InitScriptSystem did not run"
    );
}

/// Every `.lua` under `root`, as (relative name, bytes), skipping precompiled chunks.
fn collect_lua(root: &Path, dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_lua(root, &path, out);
        } else if path
            .extension()
            .and_then(|e| e.to_str())
            .map(|e| e.eq_ignore_ascii_case("lua"))
            .unwrap_or(false)
        {
            if let Ok(bytes) = std::fs::read(&path) {
                if sf2::is_bytecode(&bytes) {
                    continue;
                }
                let name = path
                    .strip_prefix(root)
                    .map(|p| p.to_string_lossy().into_owned())
                    .unwrap_or_default();
                out.push((name, bytes));
            }
        }
    }
}
