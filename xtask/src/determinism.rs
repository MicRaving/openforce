// SPDX-License-Identifier: GPL-3.0-or-later
//! The determinism gate (MP-01, `docs/spec/MP-01.md`).
//!
//! Two peers that run the same simulation from the same commands must compute the same world.
//! IEEE `+ - * /` and `sqrt` are exactly specified, so they stay; the transcendental functions
//! (`sin`, `cos`, `tan`, `atan2`, `hypot`, `powf`, `exp`, `ln`, ...) are not - a libm may differ
//! in the last bit between platforms, builds and even CPUs (the Windows CRT dispatches on FMA
//! support) - and `HashMap`/`HashSet` iterate in an order that depends on a per-process random
//! seed. So in the simulation crates (`sf-game`, `sf-ai`, `sf-scriptapi`, `sf-lua`) the
//! non-test code may not
//!
//! * call an inexact float function,
//! * name `HashMap`, `HashSet` or `RandomState` (use `BTreeMap`/`BTreeSet`/`IndexMap`; a map
//!   that is only ever *looked up* is still a defect waiting for the first loop over it, so the
//!   exceptions below name each one and say why it is safe),
//! * read the wall clock or an entropy source (`SystemTime`, `Instant::now`, `thread_rng`).
//!
//! `#[cfg(test)]` code and files that are test-only are skipped. A line that must stay carries
//! `// determinism: allow <reason>` (same line or the line above); the exceptions that exist
//! today are in [`ALLOWED`], each with its reason and the way out. The gate is seen to fail on a
//! planted violation (`self-test`).

use std::path::{Path, PathBuf};

/// The crates whose non-test code is the simulation (or runs inside it: the script VM).
pub const SIM_CRATES: [&str; 4] = ["sf-game", "sf-ai", "sf-scriptapi", "sf-lua"];

/// Inexact float functions, as method names (`x.sin()`) and as paths (`f64::sin`).
const INEXACT: [&str; 23] = [
    "sin", "cos", "tan", "asin", "acos", "atan", "atan2", "sinh", "cosh", "tanh", "hypot", "powf",
    "powi", "exp", "exp2", "exp_m1", "ln", "ln_1p", "log", "log2", "log10", "cbrt", "sin_cos",
];

/// Names that make iteration order depend on the process, or that read the outside world.
const BANNED_TOKENS: [(&str, &str); 6] = [
    (
        "HashMap",
        "iteration order is random per process: use BTreeMap or IndexMap",
    ),
    (
        "HashSet",
        "iteration order is random per process: use BTreeSet",
    ),
    ("RandomState", "a randomly seeded hasher"),
    ("SystemTime", "the wall clock is not part of the simulation"),
    (
        "Instant::now",
        "the wall clock is not part of the simulation",
    ),
    (
        "thread_rng",
        "an entropy source: draw from the world's stream",
    ),
];

/// One standing exception: a file (path suffix), the token it uses, and why that is safe or what
/// replaces it.
pub struct Allowed {
    pub file: &'static str,
    pub token: &'static str,
    pub reason: &'static str,
}

/// The exceptions, each documented. The Lua math library used to be the one real gap (the
/// platform's libm behind `sin`, `cos`, `exp`, `log`, `^`; the shipped scripts use `sin`/`cos` in
/// `GdsDailyJobSequence.lua`): it now calls the `libm` crate through `sf-lua/src/math.rs`
/// (`docs/spec/MP-01.md`, "Lua").
pub const ALLOWED: &[Allowed] = &[
    Allowed {
        file: "sf-game/src/quad.rs",
        token: "HashMap",
        reason: "the node search's visited set: keyed lookups only (`get`, `insert`), never iterated",
    },
    Allowed {
        file: "sf-lua/src/vm.rs",
        token: "HashMap",
        reason: "metatables by tag: keyed lookups only",
    },
    Allowed {
        file: "sf-lua/src/value.rs",
        token: "HashMap",
        reason: "a table's key -> cell index with a fixed hasher; pairs are read from the cell vector (insertion order), never from the map",
    },
    Allowed {
        file: "sf-lua/src/lex.rs",
        token: "powi",
        reason: "a hex-float literal's binary exponent: 2^n is exact for every n the lexer builds",
    },
    Allowed {
        file: "sf-lua/src/num.rs",
        token: "powi",
        reason: "a binary exponent applied to a parsed hex float: 2^n is exact",
    },
];

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    pub file: PathBuf,
    pub line: usize,
    pub token: String,
    pub why: String,
}

impl std::fmt::Display for Finding {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "{}:{}: `{}`: {} (or `// determinism: allow <reason>`)",
            self.file.display(),
            self.line,
            self.token,
            self.why
        )
    }
}

/// The line with comments and string/char literals blanked, so a token in a doc comment or a
/// message does not count. (Good enough for this scan: it does not parse raw strings.)
fn code_of(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    let mut in_str = false;
    while let Some(c) = chars.next() {
        if in_str {
            match c {
                '\\' => {
                    chars.next();
                }
                '"' => in_str = false,
                _ => {}
            }
            out.push(' ');
            continue;
        }
        match c {
            '"' => {
                in_str = true;
                out.push(' ');
            }
            '/' if chars.peek() == Some(&'/') => break,
            _ => out.push(c),
        }
    }
    out
}

fn is_ident(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

/// Whether `code` calls the inexact float function `name`: `.name(`, `f64::name` / `f32::name`
/// (as a value or a call), or `::name(` after a float path segment.
fn calls_float_fn(code: &str, name: &str) -> bool {
    let method = format!(".{name}(");
    if code.contains(&method) {
        return true;
    }
    for ty in ["f64", "f32"] {
        let path = format!("{ty}::{name}");
        let mut from = 0;
        while let Some(at) = code[from..].find(&path) {
            let end = from + at + path.len();
            let next = code[end..].chars().next();
            if !next.is_some_and(is_ident) {
                return true;
            }
            from = end;
        }
    }
    false
}

/// Whether `code` names `token` as a whole word (`Instant::now` as a path).
fn names(code: &str, token: &str) -> bool {
    let mut from = 0;
    while let Some(at) = code[from..].find(token) {
        let start = from + at;
        let end = start + token.len();
        let before = code[..start].chars().next_back();
        let after = code[end..].chars().next();
        if !before.is_some_and(is_ident) && !after.is_some_and(is_ident) {
            return true;
        }
        from = end;
    }
    false
}

/// The findings of one source text; `file` is its path (for the exceptions).
pub fn scan_text(file: &str, text: &str) -> Vec<(usize, String, String)> {
    let norm = file.replace('\\', "/");
    let allowed = |token: &str| {
        ALLOWED
            .iter()
            .any(|a| norm.ends_with(a.file) && a.token == token)
    };
    let mut out = Vec::new();
    let lines: Vec<&str> = text.lines().collect();
    // Skip `#[cfg(test)]` items: from the attribute to the end of the item's brace block.
    let mut depth: i32 = 0;
    let mut skip_from: Option<i32> = None;
    let mut pending_cfg_test = false;
    for (n, raw) in lines.iter().enumerate() {
        let code = code_of(raw);
        let trimmed = code.trim();
        if trimmed.starts_with("#[cfg(test)]") || trimmed.starts_with("#[cfg(all(test") {
            pending_cfg_test = true;
        }
        let opens = code.matches('{').count() as i32;
        let closes = code.matches('}').count() as i32;
        if pending_cfg_test && opens > 0 && skip_from.is_none() {
            skip_from = Some(depth);
            pending_cfg_test = false;
        } else if pending_cfg_test && trimmed.ends_with(';') && !trimmed.starts_with("#[") {
            // `#[cfg(test)] mod tests;` or a single statement: nothing to skip.
            pending_cfg_test = false;
        }
        let skipping = skip_from.is_some();
        depth += opens - closes;
        if let Some(d) = skip_from {
            if depth <= d {
                skip_from = None;
            }
        }
        if skipping || pending_cfg_test {
            continue;
        }
        let waived = |idx: usize| -> bool {
            let here = lines
                .get(idx)
                .is_some_and(|l| l.contains("determinism: allow"));
            let above = idx > 0
                && lines
                    .get(idx - 1)
                    .is_some_and(|l| l.contains("determinism: allow"));
            here || above
        };
        if waived(n) {
            continue;
        }
        for name in INEXACT {
            if calls_float_fn(&code, name) && !allowed(name) {
                out.push((
                    n + 1,
                    name.to_string(),
                    "an inexact float function: its last bit differs between libms, builds and CPUs; use integer or table arithmetic".to_string(),
                ));
            }
        }
        for (token, why) in BANNED_TOKENS {
            if names(&code, token) && !allowed(token) {
                out.push((n + 1, token.to_string(), why.to_string()));
            }
        }
    }
    out
}

/// Whether a file is test-only by its name.
fn test_file(path: &Path) -> bool {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("");
    matches!(stem, "tests" | "scenarios") || stem.ends_with("_tests")
}

/// Scan the simulation crates under `root` (the workspace root).
pub fn scan_path(root: &Path) -> Vec<Finding> {
    let mut out = Vec::new();
    for krate in SIM_CRATES {
        let mut stack = vec![root.join("crates").join(krate).join("src")];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
            paths.sort();
            for path in paths {
                if path.is_dir() {
                    stack.push(path);
                } else if path.extension().and_then(|e| e.to_str()) == Some("rs")
                    && !test_file(&path)
                {
                    let Ok(text) = std::fs::read_to_string(&path) else {
                        continue;
                    };
                    for (line, token, why) in scan_text(&path.to_string_lossy(), &text) {
                        out.push(Finding {
                            file: path.clone(),
                            line,
                            token,
                            why,
                        });
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
#[allow(clippy::indexing_slicing)]
mod tests {
    use super::*;

    #[test]
    fn a_planted_sine_is_found_and_exact_arithmetic_is_not() {
        let bad = scan_text("crates/sf-game/src/x.rs", "let y = a.sin() * 2.0;\n");
        assert_eq!(bad.len(), 1);
        assert_eq!(bad[0].1, "sin");
        assert!(scan_text(
            "crates/sf-game/src/x.rs",
            "let y = (a * a + b * b).sqrt();\n"
        )
        .is_empty());
        assert!(scan_text("crates/sf-game/src/x.rs", "let y = f32::from(a) / 3.0;\n").is_empty());
        // The path form too.
        assert_eq!(
            scan_text("crates/sf-game/src/x.rs", "f1!(\"sin\", f64::sin);\n").len(),
            1
        );
        // `sin_cos` is its own entry, `f64::sin` is not a prefix match of `f64::sin_cos`.
        let both = scan_text("crates/sf-game/src/x.rs", "let (s, c) = a.sin_cos();\n");
        assert_eq!(both.len(), 1);
        assert_eq!(both[0].1, "sin_cos");
    }

    #[test]
    fn hash_maps_and_clocks_are_found() {
        assert_eq!(
            scan_text("crates/sf-ai/src/x.rs", "use std::collections::HashMap;\n").len(),
            1
        );
        assert_eq!(
            scan_text(
                "crates/sf-ai/src/x.rs",
                "let s: HashSet<u16> = HashSet::new();\n"
            )
            .len(),
            1,
            "one finding per token per line"
        );
        assert_eq!(
            scan_text(
                "crates/sf-game/src/x.rs",
                "let t = std::time::Instant::now();\n"
            )
            .len(),
            1
        );
        // Not a whole word.
        assert!(scan_text("crates/sf-ai/src/x.rs", "let MyHashMapish = 1;\n").is_empty());
    }

    #[test]
    fn comments_strings_and_test_modules_are_not_scanned() {
        let text = "\
// a.sin() in a comment
let m = \"HashMap in a string\";
#[cfg(test)]
mod tests {
    fn t() { let x = 1.0f64.sin(); let h: HashMap<u8, u8>; }
}
fn live() -> f64 { 2.0f64.cos() }
";
        let found = scan_text("crates/sf-game/src/x.rs", text);
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].0, 7);
    }

    #[test]
    fn a_waiver_and_the_listed_exceptions_pass() {
        assert!(scan_text(
            "crates/sf-game/src/x.rs",
            "// determinism: allow ray table is built once from a constant\nlet a = 0.5f32.cos();\n"
        )
        .is_empty());
        assert!(scan_text(
            "crates/sf-game/src/quad.rs",
            "let seen: HashMap<u32, u8>;\n"
        )
        .is_empty());
        // The same token in another file is still a finding.
        assert_eq!(
            scan_text(
                "crates/sf-game/src/other.rs",
                "let seen: HashMap<u32, u8>;\n"
            )
            .len(),
            1
        );
    }

    #[test]
    fn the_tree_is_clean() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR"))
            .parent()
            .map(Path::to_path_buf)
            .unwrap();
        let findings = scan_path(&root);
        assert!(
            findings.is_empty(),
            "{}",
            findings
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join("\n")
        );
    }
}
