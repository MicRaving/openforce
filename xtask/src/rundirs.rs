// SPDX-License-Identifier: GPL-3.0-or-later
//! The run-directory gate (`cargo xtask rundirs`; `cargo xtask self-test`, `docs/ARCHITECTURE.md` section 8).
//!
//! A command that writes files must write them into **its own run directory**, never into
//! whatever directory the process happens to sit in. Four commands got this wrong in exactly
//! the same way — the scenario runner (ledger WP17-2), the perf harness, `audio.capture` and
//! `render.capture` — each defaulting its run root to the session's working directory, so a
//! headless run scattered artefacts into the repository. One implementation now serves every
//! command (`apps/sfkit/src/commands.rs::run_dir_for`), and this gate is what keeps the shape
//! from coming back: it fails on the literal that produced all four.

use std::path::Path;

/// The shape that produced four defects: a run directory rooted at the session's working
/// directory. Assembled from chars so this scanner's own source is clean of it.
fn anti_pattern() -> String {
    let parts = ["RunDir", "::new(", "ctx", ".cwd", ".clone()"];
    parts.concat()
}

/// The one file allowed to construct a working-directory run root: the helper that decides
/// between "the caller declared its directory" and "give the session a directory of its own".
const HELPER_FILE: &str = "commands.rs";

/// Is this line the anti-pattern? `file` is the source file the line came from.
pub fn line_violation_in(file: &str, line: &str) -> Option<String> {
    if file.ends_with(HELPER_FILE) {
        return None;
    }
    if line.contains(&anti_pattern()) {
        return Some(
            "a run directory rooted at the session's working directory; use \
             commands::run_dir_for (`docs/ARCHITECTURE.md` section 5)"
                .to_string(),
        );
    }
    None
}

/// Scan every `.rs` file under `root` for the shape.
pub fn scan_path(root: &Path) -> Vec<(std::path::PathBuf, usize, String)> {
    let mut out = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        // Skip build output (`target/` holds vendored sources that are not ours) and the agent
        // worktrees under `.claude/` (gitignored full checkouts, each scanned in its own lane).
        let name = dir.file_name().and_then(|n| n.to_str());
        if matches!(name, Some("target" | ".claude")) {
            continue;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                stack.push(path);
            } else if path.extension().and_then(|e| e.to_str()) == Some("rs") {
                let Ok(text) = std::fs::read_to_string(&path) else {
                    continue;
                };
                for (n, line) in text.lines().enumerate() {
                    if let Some(why) = line_violation_in(&path.to_string_lossy(), line) {
                        out.push((path.clone(), n + 1, why));
                    }
                }
            }
        }
    }
    out.sort();
    out
}
