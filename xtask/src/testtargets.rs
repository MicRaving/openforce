// SPDX-License-Identifier: GPL-3.0-or-later
//! The test-target gate (`cargo xtask test-targets`; `cargo xtask ci`, `docs/TESTING.md`).
//!
//! Round 23: the workspace linked 459 integration-test binaries, one per top-level `tests/*.rs`
//! file, each linking its package's whole dependency graph. Every package now has one test binary
//! (`[[test]] name = "all"`, `tests/main.rs`) whose modules are the files, plus a binary for the
//! few files that own process-global state (the game smoke runs and the environment writers).
//!
//! A package with `autotests = false` silently ignores a new `tests/*.rs` file, so this gate
//! fails when a file is neither declared as a module of `tests/main.rs` nor given an explicit
//! `[[test]]` target, when a module line names a file that is gone, and when a file owns a binary
//! without the reason this module records (`OWN_BINARY`).

use std::path::{Path, PathBuf};

/// The module name a test file is declared under must be its stem (that is what makes a test's
/// full name `<file stem>::<name>`, the mapping round 23 checked the test list with).
pub const MAIN_FILE: &str = "main";

/// A file that keeps a binary of its own, with the reason. `tools/consolidate_tests.py` carries
/// the same list; this one is what `ci` reads.
pub const OWN_BINARY: &[(&str, &str)] = &[
    (
        "crates/sf-mod/tests/runtime.rs",
        "sets and restores OPENFORCE_MODS_ROOT for the whole process",
    ),
    (
        "crates/sf-scriptapi/tests/lua55_equivalence.rs",
        "sets SFSA_SOURCE_DIR and OPENFORCE_LUA_FIXED_TIME for the whole process",
    ),
    (
        "apps/openforce/tests/save_smoke.rs",
        "starts five game processes (GPU) side by side",
    ),
    (
        "apps/openforce/tests/shell_smoke.rs",
        "starts the game one at a time; plus the six of save_smoke ran the card out of memory",
    ),
    // `sf_render::hd_models::set_hd_models`/`set_gamedata_dir` and `face_head::set_provider` are
    // process-wide switches: a sibling that flips one changes what this file loads (round 23:
    // object_anim loaded an HD crane, 568 vertices against the engine's 232 bones).
    (
        "crates/sf-render/tests/cloth_collision.rs",
        "sets the process-wide HD-model switch (and cloth::set_fixed_step)",
    ),
    (
        "crates/sf-render/tests/cloth_hd.rs",
        "sets the process-wide HD-model switch and gamedata directory",
    ),
    (
        "crates/sf-render/tests/face_head_hair.rs",
        "sets the process-wide HD switch and face-head provider",
    ),
    (
        "crates/sf-render/tests/face_head_hd_hair.rs",
        "sets the process-wide HD-model switch and gamedata directory",
    ),
    (
        "crates/sf-render/tests/face_head_light.rs",
        "sets the process-wide HD switch and face-head provider",
    ),
    (
        "crates/sf-render/tests/face_head_rest.rs",
        "sets the process-wide HD switch and face-head provider",
    ),
    (
        "crates/sf-render/tests/face_head_seam.rs",
        "sets the process-wide HD switch and face-head provider",
    ),
    (
        "crates/sf-render/tests/object_anim.rs",
        "reads and sets the process-wide HD-model switch",
    ),
    (
        "crates/sf-render/tests/object_hd.rs",
        "sets the process-wide HD-model switch and gamedata directory",
    ),
    (
        "crates/sf-render/tests/water_reflection.rs",
        "reads the process-wide fogveil::stats; a sibling that draws the veil changes its count",
    ),
    // `sf_mod::runtime`'s layer list is process-global: overhaul_variant installs a campaign
    // layer and sample_nightfall asserts the whole plan list it then sees.
    (
        "apps/openforce/tests/overhaul_variant.rs",
        "rewrites the process-wide mod runtime layers (campaign payload)",
    ),
    (
        "apps/openforce/tests/sample_nightfall.rs",
        "asserts the engine's whole plan list, which is process-global",
    ),
];

/// One package's `tests/` layout.
struct Layout {
    dir: String,
    files: Vec<String>,
    mods: Vec<(String, String)>,
    targets: Vec<(String, String)>,
    autotests_off: bool,
}

fn parse_targets(manifest: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut in_block = false;
    let mut name: Option<String> = None;
    let mut path: Option<String> = None;
    let field = |line: &str, key: &str| -> Option<String> {
        let rest = line.trim().strip_prefix(key)?.trim_start();
        let rest = rest.strip_prefix('=')?.trim_start();
        let rest = rest.strip_prefix('"')?;
        rest.find('"').map(|end| rest[..end].to_string())
    };
    let flush =
        |name: &mut Option<String>, path: &mut Option<String>, out: &mut Vec<(String, String)>| {
            if let (Some(n), Some(p)) = (name.take(), path.take()) {
                out.push((n, p));
            }
        };
    for line in manifest.lines() {
        let trimmed = line.trim();
        if trimmed == "[[test]]" {
            flush(&mut name, &mut path, &mut out);
            in_block = true;
            continue;
        }
        if trimmed.starts_with('[') {
            if in_block {
                flush(&mut name, &mut path, &mut out);
            }
            in_block = false;
            continue;
        }
        if !in_block {
            continue;
        }
        if let Some(v) = field(trimmed, "name") {
            name = Some(v);
        }
        if let Some(v) = field(trimmed, "path") {
            path = Some(v);
        }
    }
    if in_block {
        flush(&mut name, &mut path, &mut out);
    }
    out
}

/// The `#[path = "x.rs"] mod x;` pairs of a `tests/main.rs`.
fn parse_mods(text: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    let mut pending: Option<String> = None;
    for line in text.lines() {
        let trimmed = line.trim();
        if let Some(rest) = trimmed.strip_prefix("#[path") {
            if let Some(v) = rest.split('"').nth(1) {
                pending = Some(v.to_string());
            }
            continue;
        }
        if let Some(rest) = trimmed.strip_prefix("mod ") {
            let name = rest.trim_end_matches(';').trim().to_string();
            if let Some(path) = pending.take() {
                out.push((name, path));
            }
            continue;
        }
        if !trimmed.is_empty() && !trimmed.starts_with("//") {
            pending = None;
        }
    }
    out
}

fn layouts(root: &Path) -> Vec<Layout> {
    let mut out = Vec::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    for parent in ["crates", "apps", "xtask"] {
        let Ok(entries) = std::fs::read_dir(root.join(parent)) else {
            continue;
        };
        for entry in entries.flatten() {
            if entry.path().join("Cargo.toml").is_file() {
                dirs.push(entry.path());
            }
        }
    }
    dirs.sort();
    for pkg in dirs {
        let tests = pkg.join("tests");
        if !tests.is_dir() {
            continue;
        }
        let mut files: Vec<String> = std::fs::read_dir(&tests)
            .map(|entries| {
                entries
                    .flatten()
                    .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("rs"))
                    .filter_map(|e| {
                        let stem = e.path().file_stem()?.to_str()?.to_string();
                        Some(stem)
                    })
                    .filter(|stem| stem != MAIN_FILE)
                    .collect()
            })
            .unwrap_or_default();
        files.sort();
        if files.is_empty() {
            continue;
        }
        let manifest = std::fs::read_to_string(pkg.join("Cargo.toml")).unwrap_or_default();
        let main = std::fs::read_to_string(tests.join("main.rs")).unwrap_or_default();
        let dir = pkg
            .strip_prefix(root)
            .unwrap_or(&pkg)
            .to_string_lossy()
            .replace('\\', "/");
        out.push(Layout {
            dir,
            files,
            mods: parse_mods(&main),
            targets: parse_targets(&manifest),
            autotests_off: manifest.contains("autotests = false"),
        });
    }
    out
}

/// Everything wrong with the tree's test targets. `dir` in a finding is the package directory
/// relative to `root` (`crates/sf-game`).
pub fn scan(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    for l in layouts(root) {
        if !l.autotests_off {
            out.push(format!(
                "{}/Cargo.toml: no `autotests = false`, so every tests/*.rs file is its own binary",
                l.dir
            ));
        }
        let merged = l
            .targets
            .iter()
            .any(|(n, p)| n == "all" && p == "tests/main.rs");
        if !merged {
            out.push(format!(
                "{}/Cargo.toml: no `[[test]] name = \"all\" path = \"tests/main.rs\"` target",
                l.dir
            ));
        }
        for (name, path) in &l.mods {
            if !l
                .files
                .iter()
                .any(|f| path == &format!("{f}.rs") && name == f)
            {
                out.push(format!(
                    "{}/tests/main.rs: `{name}` -> `{path}` is not a test file of the package",
                    l.dir
                ));
            }
        }
        for file in &l.files {
            let own_target = l
                .targets
                .iter()
                .any(|(n, p)| n == file && p == &format!("tests/{file}.rs"));
            let is_mod = l
                .mods
                .iter()
                .any(|(n, p)| n == file && p == &format!("{file}.rs"));
            let key = format!("{}/tests/{file}.rs", l.dir);
            let reason = OWN_BINARY.iter().find(|(f, _)| *f == key);
            if !own_target && !is_mod {
                out.push(format!(
                    "{key}: neither a module of tests/main.rs nor its own [[test]] target \
                     (rebuild with `python tools/consolidate_tests.py`)"
                ));
            }
            if own_target && is_mod {
                out.push(format!(
                    "{key}: declared twice - as a module of tests/main.rs and as its own [[test]] \
                     target, so its tests would run in two binaries"
                ));
            }
            if own_target && !is_mod && reason.is_none() {
                out.push(format!(
                    "{key}: keeps its own binary; add it to `testtargets::OWN_BINARY` with the \
                     reason (process-global state or game processes)"
                ));
            }
            if is_mod && reason.is_some() {
                out.push(format!(
                    "{key}: `testtargets::OWN_BINARY` gives it a reason but it is merged"
                ));
            }
        }
        for (name, path) in &l.targets {
            let on_disk = root.join(&l.dir).join(path);
            if !on_disk.is_file() {
                out.push(format!(
                    "{}/Cargo.toml: `[[test]] {name}` points at `{path}`, which does not exist",
                    l.dir
                ));
                continue;
            }
            if name != "all" {
                let stem = Path::new(path).file_stem().and_then(|s| s.to_str());
                if stem != Some(name.as_str()) {
                    out.push(format!(
                        "{}/Cargo.toml: `[[test]] {name}` path `{path}` is not named after it",
                        l.dir
                    ));
                }
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parser_reads_the_targets_and_the_modules() {
        let targets = parse_targets(
            "[package]\nname = \"x\"\n\n[[test]]\nname = \"all\"\npath = \"tests/main.rs\"\n\n\
             [dependencies]\n\n[[test]]\nname = \"kept\"\npath = \"tests/kept.rs\"\n",
        );
        assert_eq!(
            targets,
            vec![
                ("all".to_string(), "tests/main.rs".to_string()),
                ("kept".to_string(), "tests/kept.rs".to_string())
            ]
        );
        let mods =
            parse_mods("//! doc\n\n#[path = \"a.rs\"]\nmod a;\n#[path = \"deep/b.rs\"]\nmod b;\n");
        assert_eq!(
            mods,
            vec![
                ("a".to_string(), "a.rs".to_string()),
                ("b".to_string(), "deep/b.rs".to_string())
            ]
        );
    }

    /// The tree itself: `ci` runs this, and it is the check a new test file is caught by.
    #[test]
    fn the_workspace_has_one_test_binary_per_package() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
        let findings = scan(&root);
        assert!(findings.is_empty(), "{}", findings.join("\n"));
    }
}
