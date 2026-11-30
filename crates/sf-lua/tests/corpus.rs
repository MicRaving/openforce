// SPDX-License-Identifier: GPL-3.0-or-later
//! The corpus parse gate: every official script must compile.
//!
//! The 10,523 files under `game_data/lua_sources` are the engine's shipped gameplay logic
//! (a GPL release of the scripts), so a parser that cannot compile one of them is a
//! parser the game cannot use. This target measures exactly that, and prints the read
//! semantics with every number.
//!
//! Skip (do not fail) when the corpus is absent: `SPELLFORCE_CORPUS` names its root, and a
//! machine without the corpus simply reports that it skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

/// Every `.lua` under `root`, recursively, in a deterministic order.
fn collect_lua(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let entries = match std::fs::read_dir(&dir) {
            Ok(e) => e,
            Err(_) => continue,
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .and_then(|e| e.to_str())
                .map(|e| e.eq_ignore_ascii_case("lua"))
                .unwrap_or(false)
            {
                out.push(path);
            }
        }
    }
    out.sort();
    out
}

/// `%SPELLFORCE_CORPUS%` when it is a directory, else the tree this repository carries.
fn corpus_root() -> Option<PathBuf> {
    let env = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .filter(|p| p.is_dir());
    if env.is_some() {
        return env;
    }
    let known = std::path::Path::new(r"D:\spellforce_reconstruction\game_data\lua_sources");
    known.is_dir().then(|| known.to_path_buf())
}

#[test]
#[ignore = "heavy: compiles every official Lua script, about 1 min"]
fn every_official_script_compiles() {
    let Some(root) = corpus_root() else {
        println!("skip: the Lua corpus is absent (set SPELLFORCE_CORPUS)");
        return;
    };
    let files = collect_lua(&root);
    let total = files.len();

    let mut parsed = 0usize;
    // The unpacked corpus is not only sources: it also carries the compiled chunks the PAKs
    // hold (25 of its `.lua` files today). Those belong to the bytecode arm, which has its own
    // gates (`tests/bytecode.rs::retail_pak_chunks_undump`, `sfkit verify luac`); parsing them
    // as text would fail for the right reason and the wrong gate. Classify, then parse.
    let mut compiled = 0usize;
    let mut failures: Vec<(PathBuf, String)> = Vec::new();
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();

    for path in &files {
        let bytes = match std::fs::read(path) {
            Ok(b) => b,
            Err(e) => {
                failures.push((path.clone(), format!("read error: {e}")));
                kinds
                    .entry("read error".to_string())
                    .and_modify(|n| *n += 1)
                    .or_insert(1);
                continue;
            }
        };
        if bytes.starts_with(&[0x1b, 0x4c, 0x75, 0x61, 0x40]) {
            compiled += 1;
            continue;
        }
        let name = format!("file `{}'", path.display());
        match sf_lua::check(&name, &bytes) {
            Ok(()) => parsed += 1,
            Err(e) => {
                let text = e.to_string();
                // Bucket by the reference's own leading phrase, so the histogram is about
                // the cause rather than the path.
                let key = text
                    .split(';')
                    .next()
                    .unwrap_or("(unknown)")
                    .trim()
                    .to_string();
                kinds.entry(key).and_modify(|n| *n += 1).or_insert(1);
                failures.push((path.clone(), text));
            }
        }
    }

    println!(
        "corpus parse gate ({}): {parsed} of {} text sources compiled; {compiled} compiled chunks classified (bytecode arm owns those); {total} .lua files walked",
        root.display(),
        total - compiled
    );
    for (kind, n) in &kinds {
        println!("  {n} x {kind}");
    }
    for (path, why) in failures.iter().take(10) {
        println!("  -- {}: {why}", path.display());
    }

    assert_eq!(
        failures.len(),
        0,
        "{} of {} text sources did not compile; first: {}",
        failures.len(),
        total - compiled,
        failures
            .first()
            .map(|(p, w)| format!("{}: {w}", p.display()))
            .unwrap_or_default()
    );
}
