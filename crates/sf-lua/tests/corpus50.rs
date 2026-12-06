// SPDX-License-Identifier: GPL-3.0-or-later
//! The SpellForce 2 corpus parse gate for the Lua 5.0 dialect.
//!
//! Every `.lua` file of the three installs (Gold's PAK archives, the loose FiD and DotP
//! trees), skewed by the same layering the engine uses, must parse as Lua 5.0
//! (`lua.org/manual/5.0`). Files that are precompiled chunks (`\x1bLuaP…`) are counted
//! separately: they are bytecode, not source, and this front end has no 5.0 undumper.
//!
//! Skip, do not fail, when `SPELLFORCE2_INSTALL` is unset or is not a directory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod sf2;

use std::collections::BTreeMap;

#[test]
fn every_spellforce2_script_parses_as_lua_50() {
    let Some(installs) = sf2::Installs::from_env() else {
        println!("skip: SPELLFORCE2_INSTALL is not set (point it at the Gold install)");
        return;
    };
    let started = std::time::Instant::now();
    let mut mounts = installs.mount();
    let names: Vec<String> = mounts
        .iter()
        .flat_map(|m| m.names())
        .filter(|n| n.ends_with(".lua"))
        .collect::<std::collections::BTreeSet<String>>()
        .into_iter()
        .collect();

    let mut parsed = 0usize;
    let mut compiled = 0usize;
    let mut failures: Vec<(String, String)> = Vec::new();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    for name in &names {
        let Some(bytes) = sf2::layered_get(&mut mounts, name) else {
            failures.push((name.clone(), "read error: not found in any layer".into()));
            continue;
        };
        if sf2::is_bytecode(&bytes) {
            compiled += 1;
            continue;
        }
        match sf_lua::check50(&format!("file `{name}'"), &bytes) {
            Ok(()) => parsed += 1,
            Err(e) => {
                let text = e.to_string();
                let key = text
                    .split(';')
                    .next()
                    .unwrap_or("(unknown)")
                    .trim()
                    .to_string();
                kinds.entry(key).and_modify(|n| *n += 1).or_insert(1);
                failures.push((name.clone(), text));
            }
        }
    }

    let total = names.len();
    println!(
        "SF2 Lua 5.0 parse gate: {parsed} of {} source files parsed; {compiled} precompiled \
         chunks classified (no 5.0 undumper here); {total} .lua files walked; {} failure(s) in \
         {:?}",
        total - compiled,
        failures.len(),
        started.elapsed()
    );
    for (kind, n) in &kinds {
        println!("  {n} x {kind}");
    }
    for (name, why) in failures.iter().take(20) {
        println!("  -- {name}: {why}");
    }
    assert!(
        failures.is_empty(),
        "{} of {} Lua 5.0 sources did not parse; first: {}",
        failures.len(),
        total - compiled,
        failures
            .first()
            .map(|(n, w)| format!("{n}: {w}"))
            .unwrap_or_default()
    );
    // The corpus is not empty: a broken mount must not read as a pass.
    assert!(
        parsed > 10_000,
        "only {parsed} sources parsed; is the mount right?"
    );
}
