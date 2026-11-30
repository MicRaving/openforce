// SPDX-License-Identifier: GPL-3.0-or-later
//! What a real overhaul's `script\` folder holds, against the corpus' (MOD-02-38): which files are
//! new, changed or gone, and which do not parse as Lua 4.0 (the engine would log the same fault
//! and carry on without the file). Heavy and local: `OVERHAUL_GAME` names the overhaul's game
//! folder, `SPELLFORCE_CORPUS` the unpacked original. Prints the findings.
//!
//! `cargo test -p sf-mod --test real_overhaul_scripts -- --ignored --nocapture`

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

fn lua_files(root: &Path) -> BTreeMap<String, PathBuf> {
    let mut out = BTreeMap::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("lua"))
            {
                let rel = path
                    .strip_prefix(root)
                    .unwrap()
                    .to_string_lossy()
                    .replace('\\', "/")
                    .to_ascii_lowercase();
                out.insert(rel, path);
            }
        }
    }
    out
}

#[test]
#[ignore = "heavy: parses ~4500 scripts; needs OVERHAUL_GAME and SPELLFORCE_CORPUS"]
fn the_overhauls_scripts() {
    let (Some(game), Some(corpus)) = (
        std::env::var_os("OVERHAUL_GAME").map(PathBuf::from),
        std::env::var_os("SPELLFORCE_CORPUS").map(PathBuf::from),
    ) else {
        println!("skip: OVERHAUL_GAME / SPELLFORCE_CORPUS not set");
        return;
    };
    let theirs = lua_files(&game.join("script"));
    let ours = lua_files(&corpus.join("script"));
    let (mut new, mut changed, mut same) = (0, 0, 0);
    let mut platforms_new: BTreeMap<String, usize> = BTreeMap::new();
    for (rel, path) in &theirs {
        match ours.get(rel) {
            None => {
                new += 1;
                let folder = rel.split('/').next().unwrap_or("").to_string();
                *platforms_new.entry(folder).or_default() += 1;
            }
            Some(base) => {
                if std::fs::read(base).unwrap() == std::fs::read(path).unwrap() {
                    same += 1;
                } else {
                    changed += 1;
                }
            }
        }
    }
    let gone = ours.keys().filter(|k| !theirs.contains_key(*k)).count();
    println!(
        "scripts: overhaul {} (new {new}, changed {changed}, same {same}); original-only {gone}",
        theirs.len()
    );
    println!(
        "folders that hold new files: {} ({} files in the largest)",
        platforms_new.len(),
        platforms_new.values().max().copied().unwrap_or(0)
    );
    let mut faults = 0;
    for (rel, path) in &theirs {
        let bytes = std::fs::read(path).unwrap();
        let result = if sf_lua::wants_lua55(&bytes) {
            sf_lua::parse55(rel, &bytes, sf_lua::Dialect::default()).map(|_| ())
        } else {
            sf_lua::parse(rel, &bytes).map(|_| ())
        };
        if let Err(e) = result {
            faults += 1;
            println!("syntax fault: {rel}: {e}");
        }
    }
    println!("syntax faults: {faults} of {} files", theirs.len());
    // The same count over the original's own scripts, so a fault the original has too is told apart.
    let mut original_faults = 0;
    for (rel, path) in &ours {
        let bytes = std::fs::read(path).unwrap();
        let ok = if sf_lua::wants_lua55(&bytes) {
            sf_lua::parse55(rel, &bytes, sf_lua::Dialect::default()).is_ok()
        } else {
            sf_lua::parse(rel, &bytes).is_ok()
        };
        if !ok {
            original_faults += 1;
        }
    }
    println!(
        "the original's own syntax faults: {original_faults} of {} files",
        ours.len()
    );
}
