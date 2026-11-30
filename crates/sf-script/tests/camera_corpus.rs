// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus check: every camera program the shipped scripts carry **lexes**.
//!
//! The population is the official Lua release: every `*.lua` under `%SPELLFORCE_LUA%` (else the
//! tree this machine carries), every Lua long-string block in it that names `Camera:Script`, and
//! the programs inside those blocks. Read semantics: the file is decoded as UTF-8 **lossily**
//! (the shipped scripts are Latin-1, and no program call is outside ASCII), each `[[ … ]]` block
//! is handed to `sf_script::camera_program::parse`, and the test fails on the first program the
//! lexer cannot read. It **skips** when the corpus is absent (`AGENTS.md`, rule "Never commit game data").
//!
//! It does **not** run the programs through a Lua state and does not evaluate the verbs: the
//! verb table is `sf_render::camera_path`, and its refusals are pinned in
//! `crates/sf-render/tests/camera_path.rs`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use sf_script::camera_program::parse;

/// The source corpus: `%SPELLFORCE_LUA%` when it is a directory, else the tree this machine
/// carries (`crates/sf-script/tests/observed_corpus.rs:26-34` uses the same rule).
fn corpus_root() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("SPELLFORCE_LUA") {
        let path = PathBuf::from(dir);
        if path.is_dir() {
            return Some(path);
        }
    }
    let known = Path::new(r"D:\spellforce_reconstruction\game_data\lua_sources");
    known.is_dir().then(|| known.to_path_buf())
}

/// Every `.lua` file under `root`, at most `MAX_FILES` of them (bounded, `§4.4`).
fn lua_files(root: &Path) -> Vec<PathBuf> {
    const MAX_FILES: usize = 20_000;
    const MAX_DEPTH: usize = 8;
    let mut out: Vec<PathBuf> = Vec::new();
    let mut stack: Vec<(PathBuf, usize)> = vec![(root.to_path_buf(), 0)];
    while let Some((dir, depth)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if depth < MAX_DEPTH {
                    stack.push((path, depth + 1));
                }
            } else if path.extension().and_then(|e| e.to_str()) == Some("lua") {
                out.push(path);
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
        }
    }
    out.sort();
    out
}

/// The `[[ … ]]` blocks of a Lua source, in file order, skipping comments.
///
/// The rule set is the crate's own (`sf_script::lua_blocks::long_strings`): a `--` comment runs
/// to the end of the line, a `--[[ … ]]` block is a comment, and a `[[` inside a quoted string
/// is not a block. A commented-out program is not shipped behaviour:
/// `script/P213/n32592_CutsceneExtro.lua` keeps five of its flights inside `--[[ … ]]`, and
/// `script/p84/goblin_battle_004.lua` keeps whole `MotionSpline_AddSplinePoint` lines behind
/// `--`. Both are skipped here, as Lua would.
fn long_strings(text: &str) -> Vec<&str> {
    sf_script::lua_blocks::long_strings(text)
}

/// Is this block a **flight** program — one that begins with a `Camera:` call — as opposed to
/// the per-point `Camera:ScriptSpline*` mini-scripts a spline file carries in its point
/// arguments, or a dead-code holder like `script/!test/Benchmark.lua`'s `REM = [[ … ]]` (Lua
/// source kept in a long string, never handed to `ExecuteCameraScript`)?
fn is_flight(block: &str) -> bool {
    (block.contains("Camera:ScriptAdd") || block.contains("Camera:ScriptReset"))
        && block.trim_start().starts_with("Camera:")
}

#[test]
fn every_shipped_camera_program_lexes() {
    let Some(root) = corpus_root() else {
        println!("skip: the Lua corpus is absent (set SPELLFORCE_LUA)");
        return;
    };
    let files = lua_files(&root);
    assert!(!files.is_empty(), "no .lua files under {}", root.display());

    let mut programs = 0usize;
    let mut calls = 0usize;
    let mut files_with_programs = 0usize;
    let mut verbs: BTreeMap<String, usize> = BTreeMap::new();
    let mut failures: Vec<String> = Vec::new();
    let mut other_blocks = 0usize;
    let mut other_failures: Vec<String> = Vec::new();

    for file in &files {
        let Ok(bytes) = std::fs::read(file) else {
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        let mut from_this_file = 0usize;
        for block in long_strings(&text) {
            if !block.contains("Camera:Script") {
                continue;
            }
            if !is_flight(block) {
                // A spline point's mini-script (`Camera:ScriptSplineLookAtPosition(…)`), which a
                // `MotionSpline_AddSplinePoint` argument carries. Not the flight grammar; counted
                // and reported, and the renderer refuses the spline family anyway.
                other_blocks = other_blocks.saturating_add(1);
                if let Err(error) = parse(block) {
                    let preview: String = block.chars().take(72).collect();
                    other_failures.push(format!("{}: {error} :: {preview}", file.display()));
                }
                continue;
            }
            match parse(block) {
                Ok(script) => {
                    programs = programs.saturating_add(1);
                    from_this_file = from_this_file.saturating_add(1);
                    calls = calls.saturating_add(script.len());
                    for verb in script.verbs() {
                        *verbs.entry(verb.to_string()).or_insert(0) += 1;
                    }
                }
                Err(error) => failures.push(format!("{}: {error}", file.display())),
            }
        }
        if from_this_file > 0 {
            files_with_programs = files_with_programs.saturating_add(1);
        }
    }

    println!(
        "camera programs over {} .lua files: {programs} flight programs in {files_with_programs} \
         files, {calls} calls, {} flight lex failures; {other_blocks} other blocks that name \
         `Camera:Script` (spline-point mini-scripts and dead-code holders), {} of them \
         unreadable (measured: the shipped long-string blocks, comments skipped, read lossily, \
         no Lua state)",
        files.len(),
        failures.len(),
        other_failures.len()
    );
    let mut ranked: Vec<(&String, &usize)> = verbs.iter().collect();
    ranked.sort_by(|a, b| b.1.cmp(a.1).then(a.0.cmp(b.0)));
    for (verb, count) in ranked.iter().take(12) {
        println!("  {verb:<28} {count}");
    }
    for line in other_failures.iter().take(12) {
        println!("  (not a flight program) {line}");
    }

    assert!(
        failures.is_empty(),
        "{} flight program(s) did not lex:\n{}",
        failures.len(),
        failures.join("\n")
    );
    // The population is not empty: 132 shipped files carry a camera program.
    assert!(
        programs >= 130,
        "expected the shipped camera programs, found only {programs}"
    );
    assert!(calls > 0);
}
