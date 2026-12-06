// SPDX-License-Identifier: GPL-3.0-or-later
//! The cleanroom gate (`AGENTS.md`, rule "Never copy"; `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).
//!
//! Scans **source files** for decompiler fingerprints. Docs (`.md`) are deliberately not
//! scanned: this project's own rule documents spell the fingerprints out. The scanner's own
//! source is scan-clean because every fingerprint literal is assembled from char arrays
//! (`tok`), never written out — that is what makes the self-test able to plant a real
//! violation without the gate matching itself.

use std::collections::HashSet;
use std::path::Path;

/// Build a token at runtime so the scanner's source never contains a live fingerprint.
fn tok(chars: &[char]) -> String {
    chars.iter().collect()
}

fn fingerprint_tokens() -> Vec<(&'static str, String)> {
    vec![
        (
            "decompiler function shape (FUN_hex)",
            tok(&['F', 'U', 'N', '_']),
        ),
        (
            "decompiler parameter shape",
            tok(&['p', 'a', 'r', 'a', 'm', '_']),
        ),
        (
            "decompiler undefined shape",
            tok(&['u', 'n', 'd', 'e', 'f', 'i', 'n', 'e', 'd']),
        ),
        ("decompiler data label shape", tok(&['D', 'A', 'T', '_'])),
        ("decompiler sub label shape", tok(&['s', 'u', 'b', '_'])),
        ("naked asm emit", tok(&['_', '_', 'e', 'm', 'i', 't'])),
        ("MSVC vtable mangled name", tok(&['_', 'Z', 'T', 'V'])),
        ("MSVC typeinfo mangled name", tok(&['_', 'Z', 'T', 'I'])),
    ]
}

const SOURCE_EXTENSIONS: &[&str] = &["rs", "c", "h", "hpp", "cpp", "cc", "cxx"];

/// The rule, as one line: a source line that *is* a decompiler artefact fails the gate.
pub fn line_violation(line: &str) -> Option<String> {
    let declspec = tok(&['_', '_', 'd', 'e', 'c', 'l', 's', 'p', 'e', 'c']);
    let naked = tok(&['n', 'a', 'k', 'e', 'd']);
    if line.contains(&declspec) && line.contains(&naked) {
        return Some("naked function declaration".to_string());
    }
    for token in line.split_whitespace() {
        let token = token.trim_matches(|c: char| {
            matches!(
                c,
                '(' | ')'
                    | '{'
                    | '}'
                    | '['
                    | ']'
                    | ','
                    | ';'
                    | ':'
                    | '<'
                    | '>'
                    | '"'
                    | '\''
                    | '`'
                    | '='
                    | '+'
                    | '-'
                    | '*'
                    | '/'
                    | '&'
                    | '|'
                    | '!'
                    | '?'
                    | '\\'
            )
        });
        if token.is_empty() {
            continue;
        }
        for (label, fp) in fingerprint_tokens() {
            let Some(rest) = token.strip_prefix(fp.as_str()) else {
                continue;
            };
            let bad = match label {
                _ if label.starts_with("decompiler function") => {
                    rest.len() >= 6 && rest.chars().all(|c| c.is_ascii_hexdigit())
                }
                _ if label.starts_with("decompiler parameter") => {
                    rest.len() <= 2 && !rest.is_empty() && rest.chars().all(|c| c.is_ascii_digit())
                }
                _ if label.starts_with("decompiler undefined") => {
                    matches!(rest, "1" | "2" | "4" | "8")
                }
                _ if label.starts_with("decompiler data label") => {
                    rest.len() == 8 && rest.chars().all(|c| c.is_ascii_hexdigit())
                }
                _ if label.starts_with("decompiler sub label") => {
                    (6..=8).contains(&rest.len()) && rest.chars().all(|c| c.is_ascii_hexdigit())
                }
                _ if label.starts_with("naked asm") => rest.is_empty(),
                _ => (6..=9).contains(&rest.len()) && rest.chars().all(|c| c.is_ascii_hexdigit()),
            };
            if bad {
                return Some(label.to_string());
            }
        }
    }
    None
}

/// One violation: where and why.
#[derive(Debug)]
pub struct Violation {
    pub path: String,
    pub line: usize,
    pub what: String,
}

/// The git-tracked files under `root` (paths relative to it, `/` separators), or `None` when
/// `root` is not a git checkout or git is unavailable. Untracked files - an owner's scratch
/// folder, a vendored reference tree - are not the project's code and never fail the gate.
pub(crate) fn tracked_files(root: &Path) -> Option<HashSet<String>> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z", "--cached"])
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let text = String::from_utf8_lossy(&out.stdout);
    Some(
        text.split('\0')
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

/// Whether `path` (under `root`) is in the tracked set; with no set every file counts.
fn is_tracked(root: &Path, path: &Path, tracked: Option<&HashSet<String>>) -> bool {
    let Some(set) = tracked else { return true };
    let rel = display(path, root).replace('\\', "/");
    set.contains(&rel)
}

/// Scan a directory tree (source extensions only; `.git`/`target` skipped). Inside a git
/// checkout only tracked files are scanned.
pub fn scan_path(root: &Path) -> Vec<Violation> {
    let tracked = tracked_files(root);
    let mut out = Vec::new();
    walk(root, root, tracked.as_ref(), &mut out, 0);
    out
}

fn walk(
    root: &Path,
    dir: &Path,
    tracked: Option<&HashSet<String>>,
    out: &mut Vec<Violation>,
    depth: usize,
) {
    if depth > 10 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == ".git"
                || name == "target"
                || name.starts_with("target-")
                || name == "node_modules"
                || name == ".claude"
            {
                continue;
            }
            walk(root, &path, tracked, out, depth.saturating_add(1));
        } else if ft.is_file() {
            let is_source = path
                .extension()
                .map(|e| {
                    let e = e.to_string_lossy().to_ascii_lowercase();
                    SOURCE_EXTENSIONS.contains(&e.as_str())
                })
                .unwrap_or(false);
            if !is_source || !is_tracked(root, &path, tracked) {
                continue;
            }
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            for (i, line) in text.lines().enumerate() {
                if let Some(what) = line_violation(line) {
                    out.push(Violation {
                        path: display(&path, root),
                        line: i.saturating_add(1),
                        what,
                    });
                }
            }
        }
    }
}

impl std::fmt::Display for Violation {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}:{}: {}", self.path, self.line, self.what)
    }
}

fn display(path: &Path, root: &Path) -> String {
    path.strip_prefix(root)
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn untracked_files_are_skipped_when_a_tracked_set_exists() {
        let root = Path::new("/r");
        let set: HashSet<String> = ["crates/a/src/lib.rs".to_string()].into_iter().collect();
        assert!(is_tracked(
            root,
            &root.join("crates/a/src/lib.rs"),
            Some(&set)
        ));
        assert!(!is_tracked(root, &root.join("mods/src/x.cpp"), Some(&set)));
        assert!(is_tracked(root, &root.join("mods/src/x.cpp"), None));
    }
}
