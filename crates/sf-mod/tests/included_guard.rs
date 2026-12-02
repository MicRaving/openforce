// SPDX-License-Identifier: GPL-3.0-or-later
//! The guard over what ships with the program (owner rule 2026-12-01): original game files, even
//! modified ones, never ship with OpenForce; anything that contains them is a separate `.ofpak`
//! the player downloads. The mod `assets/mods/restored-content` is carried in the Windows zip, the
//! Flatpak and the macOS bundle (`xtask/src/package.rs`, `INCLUDED_MODS`), so this test fails when
//!
//! * a file of it is anything but a Lua script or a JSON file authored here (a Lua file carries our
//!   SPDX header; a JSON file parses);
//! * a file of it is byte-equal to a file of the install or of the unpacked corpus (looked up by
//!   length first, then by bytes; skipped without them);
//! * a file embeds a binary or a long encoded payload (a NUL byte, or a run of 200 base64-alphabet
//!   characters in a row);
//! * a long prose text of a data overlay (a `"String"` field of 120 characters or more) equals one
//!   of the install's texts, found in `GameData.cff` (skipped without it).
//!
//! Names are not guarded: the game's own names of its spell lines, abilities, scrolls and runes
//! are used as they are (owner, 2026-12-01: this is about assets, not names).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The mods the release carries, by name (`xtask/src/package.rs`: `INCLUDED_MODS`).
const INCLUDED: [&str; 1] = ["restored-content"];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn files_of(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_dir() => files_of(&path, out),
            Ok(t) if t.is_file() => out.push(path),
            _ => {}
        }
    }
}

fn shipped() -> Vec<PathBuf> {
    let mut out = Vec::new();
    for id in INCLUDED {
        let dir = repo().join("assets/mods").join(id);
        assert!(dir.join("sfmod.json").is_file(), "{id} has no manifest");
        files_of(&dir, &mut out);
    }
    out.sort();
    out
}

fn install() -> Option<PathBuf> {
    let install = std::env::var_os("SPELLFORCE_INSTALL").map_or_else(
        || PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard"),
        PathBuf::from,
    );
    install
        .join("data/GameData.cff")
        .is_file()
        .then_some(install)
}

fn corpus() -> Option<PathBuf> {
    let dir = std::env::var_os("SPELLFORCE_CORPUS").map_or_else(
        || PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"),
        PathBuf::from,
    );
    dir.is_dir().then_some(dir)
}

#[test]
fn an_included_mod_holds_only_lua_and_json_authored_here() {
    let files = shipped();
    assert!(files.len() > 10, "{} files", files.len());
    for path in &files {
        let name = path.strip_prefix(repo()).unwrap().display().to_string();
        let ext = path
            .extension()
            .map(|e| e.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        let bytes = std::fs::read(path).unwrap();
        // No embedded binary and no long encoded payload (base64 and the like).
        assert!(!bytes.contains(&0), "{name}: a NUL byte (a binary)");
        let (mut run, mut longest) = (0usize, 0usize);
        for &b in &bytes {
            if b.is_ascii_alphanumeric() || matches!(b, b'+' | b'/' | b'=') {
                run += 1;
                longest = longest.max(run);
            } else {
                run = 0;
            }
        }
        assert!(
            longest < 200,
            "{name}: {longest} encoded-looking characters in a row"
        );
        match ext.as_str() {
            "lua" => {
                let text = String::from_utf8(bytes).unwrap_or_else(|_| panic!("{name}: not text"));
                assert!(
                    text.starts_with("-- SPDX-License-Identifier: GPL-3.0-or-later"),
                    "{name}: a shipped script carries our licence header"
                );
            }
            "json" => {
                serde_json::from_slice::<serde_json::Value>(&bytes)
                    .unwrap_or_else(|e| panic!("{name}: not JSON: {e}"));
            }
            other => panic!("{name}: a .{other} file may not ship (only Lua and JSON)"),
        }
    }
}

#[test]
fn no_included_file_equals_a_file_of_the_install_or_the_corpus() {
    let roots: Vec<PathBuf> = install().into_iter().chain(corpus()).collect();
    if roots.is_empty() {
        println!("skip: no install and no corpus");
        return;
    }
    // Ours, by length: a file of the game is only read when a file of ours has its length.
    let mut ours: BTreeMap<u64, Vec<(PathBuf, Vec<u8>)>> = BTreeMap::new();
    for path in shipped() {
        let bytes = std::fs::read(&path).unwrap();
        ours.entry(bytes.len() as u64)
            .or_default()
            .push((path, bytes));
    }
    let mut checked = 0usize;
    for root in roots {
        let mut all = Vec::new();
        files_of(&root, &mut all);
        for path in all {
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            checked += 1;
            let Some(candidates) = ours.get(&meta.len()) else {
                continue;
            };
            let Ok(theirs) = std::fs::read(&path) else {
                continue;
            };
            for (mine, bytes) in candidates {
                assert_ne!(
                    &theirs,
                    bytes,
                    "{} is byte-equal to the game's {}",
                    mine.display(),
                    path.display()
                );
            }
        }
    }
    println!("compared with {checked} files of the install and the corpus");
}

/// Every `"String"` value of a JSON tree.
fn strings(value: &serde_json::Value, out: &mut BTreeSet<String>) {
    match value {
        serde_json::Value::Object(map) => {
            for (key, v) in map {
                match v {
                    serde_json::Value::String(s) if key == "String" => {
                        out.insert(s.clone());
                    }
                    _ => strings(v, out),
                }
            }
        }
        serde_json::Value::Array(list) => list.iter().for_each(|v| strings(v, out)),
        _ => {}
    }
}

#[test]
fn no_long_overlay_prose_equals_a_text_of_the_installs_database() {
    let Some(install) = install() else {
        println!("skip: install absent");
        return;
    };
    let mut texts: BTreeSet<String> = BTreeSet::new();
    for path in shipped() {
        let in_data = path.components().any(|c| c.as_os_str() == "data");
        if in_data && path.extension().is_some_and(|e| e == "json") {
            let value: serde_json::Value =
                serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
            strings(&value, &mut texts);
        }
    }
    // Only long prose is guarded; names are the game's own and may equal its rows.
    texts.retain(|t| t.chars().count() >= 120);
    println!("{} prose text(s) of 120 characters or more", texts.len());
    // The database's bytes as text, one char per byte (Latin-1), so a CP1252 needle is found by
    // the standard substring search; the needles are encoded the way the database stores them.
    let cff = std::fs::read(install.join("data/GameData.cff")).unwrap();
    let hay: String = cff.iter().map(|&b| char::from(b)).collect();
    let mut found: Vec<&str> = Vec::new();
    for text in &texts {
        let (encoded, _, _) = encoding_rs::WINDOWS_1252.encode(text);
        let needle: String = encoded.iter().map(|&b| char::from(b)).collect();
        if hay.contains(&needle) {
            found.push(text);
        }
    }
    assert!(
        found.is_empty(),
        "{} long overlay text(s) occur word for word in GameData.cff: {:?}",
        found.len(),
        &found[..found.len().min(10)]
    );
}
