// SPDX-License-Identifier: GPL-3.0-or-later
//! The world-write lint (MP-01-17, brief phase P4): the app layer must not mutate the
//! simulation outside the command stream. Every world write a player's click makes is a
//! [`sf_game::Command`] applied at a tick's start (`crates/sf-game/src/commands.rs`), so a
//! session can send the same values to every peer - a write that bypasses the commands would
//! desync the peers the first time only one of them took that path.
//!
//! The scan is the assessment's receiver scan (B.3): the mutating `&mut self` methods of
//! `sf-game`, looked for on `world`-named receivers in `apps/openforce/src`'s non-test code.
//! Output-buffer drains (`take_*`, MP-01-05: the application drains them once a frame, they
//! are not sim state) and the named exceptions below pass.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// A file (or folder prefix, with a trailing `/`) the lint passes, with its reason. Every
/// entry is a deliberate exception: the rule still holds for everything not named here.
const ALLOWED: &[(&str, &str)] = &[
    // The tick's own half: the core runs the world on every peer alike (PERF-02-multicore).
    (
        "play/tick.rs",
        "the tick itself (`run_core`: the AI pass and `World::step`)",
    ),
    // Boot, load and save: session setup - identical data on every peer is enough
    // (the assessment's B.3 row 16), and a save import rebuilds a world from its file.
    (
        "play/world.rs",
        "the world's build and population at load (session setup)",
    ),
    (
        "shell/",
        "boot, load and save paths (session setup, B.3 row 16) and their smoke runs",
    ),
    (
        "saves.rs",
        "the save/load boot path (session setup, B.3 row 16)",
    ),
    (
        "saves/",
        "the save import rebuilds a world from its file (session setup)",
    ),
    (
        "run.rs",
        "the headless run driver (its step is the tick; its insert is setup)",
    ),
    // The honest campaign player (H15): a headless driver, never inside a multiplayer session.
    (
        "aiwalk.rs",
        "the honest campaign player's own orders (H15; no session runs it)",
    ),
    // The developer menu writes the world on purpose; a networked session refuses it (P6).
    (
        "play/devmenu/",
        "dev-menu commands only; a networked session refuses the dev menu",
    ),
    // The scenario harness's fixtures and probes are deliberate world edits for tests.
    ("scenario/", "the scenario harness's fixtures and probes"),
    // The smoke binaries' helpers (whole-file test modules of the smoke runs).
    ("effects_smoke.rs", "smoke-run helper (test code)"),
    ("spells_smoke.rs", "smoke-run helper (test code)"),
    ("stress_smoke.rs", "smoke-run helper (test code)"),
    ("xp_smoke.rs", "smoke-run helper (test code)"),
];

/// One call in one file the lint passes, `(file, method, reason)`: the file's other writes stay
/// refused.
const ALLOWED_CALLS: &[(&str, &str, &str)] = &[
    (
        "play.rs",
        "remove_player",
        "a departure of the session's own list, applied at the same tick on every peer (MP-01-34)",
    ),
    (
        "play.rs",
        "bind_at_start",
        "`openforce play` places its avatar before the first tick (session setup)",
    ),
    (
        "play/travel.rs",
        "set_active_bind_point_for",
        "a journey to another map; a session has one map and is refused before it",
    ),
];

/// The field writes the lint names itself (a receiver scan cannot see them).
const DENIED_FIELD_WRITES: &[(&str, &str)] = &[(
    ".window_mode",
    "the loot window mode is sim state (MP-01-03); `Command::SetLootWindowMode` carries it",
)];

/// The whole file is a test module (`*_tests.rs`, `tests.rs`, the smoke runs): the repo's
/// convention keeps them beside the code they exercise, gated `#[cfg(test)]` by their
/// includer, so their world writes are test code.
fn is_test_file(rel: &str) -> bool {
    rel.ends_with("tests.rs") || rel.contains("smoke")
}

/// The mutating `&mut self` methods of sf-game: what a receiver must not call on a `world`
/// outside the allowed places.
fn mutating_methods(root: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let src = root.join("crates").join("sf-game").join("src");
    let mut files = Vec::new();
    collect_rs(&src, &mut files);
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        for part in text.split("fn ") {
            let Some((name, rest)) = part.split_once('(') else {
                continue;
            };
            let name = name.trim();
            if !name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c == '_' || c.is_ascii_digit())
            {
                continue;
            }
            let head = rest.trim_start();
            if head.starts_with("&mut self") {
                out.insert(name.to_string());
            }
        }
    }
    out
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(read) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in read.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}

/// Strip the `#[cfg(test)]` blocks: the inline `mod ... { ... }` ones (brace counting from
/// the `mod`), and a single test-only item (`#[cfg(test)] fn`, whose body is skipped whole -
/// the loot shim's test wrapper is one). Everything else the scan keeps.
fn strip_test_modules<'a>(lines: &[&'a str]) -> Vec<Option<&'a str>> {
    let mut kept: Vec<Option<&'a str>> = Vec::with_capacity(lines.len());
    let mut in_test = 0usize;
    let mut depth = 0isize;
    let mut i = 0usize;
    while i < lines.len() {
        let Some(line) = lines.get(i) else {
            break;
        };
        let s = line.trim_start();
        if in_test == 0 {
            if s.starts_with("#[cfg(test)]") {
                // A test module begins within the next few lines; otherwise it is a single
                // test-only item and its brace-balanced body is skipped here.
                let looks_like_mod = lines
                    .iter()
                    .skip(i + 1)
                    .take(3)
                    .any(|l| l.trim_start().starts_with("mod "));
                if looks_like_mod {
                    in_test = 1;
                    kept.push(None);
                    i += 1;
                    continue;
                }
                // Skip to the item's own braces (the attribute line carries none), then to
                // the balance's close.
                let mut opened = false;
                let mut body = 0isize;
                kept.push(None);
                i += 1;
                while i < lines.len() {
                    let Some(l) = lines.get(i) else {
                        break;
                    };
                    let delta = l.matches('{').count() as isize - l.matches('}').count() as isize;
                    if !opened {
                        if delta > 0 {
                            opened = true;
                            body = delta;
                        }
                    } else {
                        body += delta;
                        if body <= 0 {
                            kept.push(None);
                            i += 1;
                            break;
                        }
                    }
                    kept.push(None);
                    i += 1;
                }
                continue;
            }
            kept.push(Some(line));
            i += 1;
            continue;
        }
        if in_test == 1 {
            if s.starts_with("mod ") && s.contains('{') {
                in_test = 2;
                depth = s.matches('{').count() as isize - s.matches('}').count() as isize;
            }
            kept.push(None);
            i += 1;
            continue;
        }
        depth += s.matches('{').count() as isize - s.matches('}').count() as isize;
        if depth <= 0 {
            in_test = 0;
        }
        kept.push(None);
        i += 1;
    }
    kept
}

fn allowed(rel: &str) -> Option<&'static str> {
    ALLOWED
        .iter()
        .find(|(prefix, _)| rel.starts_with(prefix))
        .map(|(_, why)| *why)
}

fn allowed_call(rel: &str, method: &str) -> bool {
    ALLOWED_CALLS
        .iter()
        .any(|(file, name, _)| *file == rel && *name == method)
}

/// Scan the app crate; the findings are `file:line: <the call> (must be a command, MP-01-17)`.
pub fn scan_path(root: &Path) -> Vec<String> {
    let app = root.join("apps").join("openforce").join("src");
    let methods = mutating_methods(root);
    if methods.is_empty() {
        return vec!["sf-game's mutating methods were not found".to_string()];
    }
    let mut files = Vec::new();
    collect_rs(&app, &mut files);
    let mut findings = Vec::new();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        let rel = file
            .strip_prefix(&app)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_default();
        if is_test_file(&rel) {
            continue;
        }
        if let Some(why) = allowed(&rel) {
            let _ = why;
            continue;
        }
        let lines: Vec<&str> = text.lines().collect();
        let kept = strip_test_modules(&lines);
        for (i, line) in kept.iter().enumerate() {
            let Some(line) = line else {
                continue;
            };
            for (field, why) in DENIED_FIELD_WRITES {
                if let Some(at) = line.find(field) {
                    // An assignment, not a read (`window_mode != mode` is a comparison).
                    let after = line[at + field.len()..].trim_start();
                    if after.starts_with('=') && !after.starts_with("==") {
                        findings.push(format!(
                            "apps/openforce/src/{rel}:{}: {field} write ({why})",
                            i + 1
                        ));
                    }
                }
            }
            // The receiver's tail before the method name: `world.`, `self.world.` or any
            // `.world.` (the game's `game.world.`), never a subfield like `world.loot.`.
            for name in &methods {
                // Output-buffer drains are not sim state (MP-01-05): the app drains them once a
                // frame; the rule is about state a click writes, not about these buffers.
                if name.starts_with("take_") || allowed_call(&rel, name) {
                    continue;
                }
                let needle = format!(".{name}(");
                let mut at = 0usize;
                while let Some(pos) = line[at..].find(&needle) {
                    let start = at + pos;
                    let before = &line[..start];
                    let receiver = before
                        .rsplit(|c: char| c.is_whitespace() || c == '(' || c == '=')
                        .next()
                        .unwrap_or("");
                    let receiver_ok = receiver == "world"
                        || receiver == "self.world"
                        || receiver.ends_with(".world");
                    let subfield = receiver.ends_with("world.loot")
                        || receiver.ends_with("world.rts")
                        || receiver.ends_with("world.handlers")
                        || receiver.ends_with("world.heroes")
                        || receiver.ends_with("world.xp")
                        || receiver.ends_with("world.trade")
                        || receiver.ends_with("world.grid");
                    if receiver_ok && !subfield {
                        findings.push(format!(
                            "apps/openforce/src/{rel}:{}: world.{} (a world write must be a \
                             command, MP-01-17)",
                            i + 1,
                            name
                        ));
                        break;
                    }
                    at = start + needle.len();
                }
            }
        }
    }
    findings.sort();
    findings
}
