// SPDX-License-Identifier: GPL-3.0-or-later
//! Editor skin scan: semantic tokens are the only source of literal UI colours.
//!
//! `apps/editor/src/ui/style.rs` owns the numeric palette. Every other editor source file names a
//! `Theme` field. Dynamic colours made from game data (for example a terrain pixel's RGB bytes)
//! remain allowed: only constructor calls that begin with a numeric literal are refused.

use std::path::Path;

const THEME_FILE: &str = "apps/editor/src/ui/style.rs";
const EDITOR_SOURCE: &str = "apps/editor/src/";

/// One stray literal colour.
#[derive(Debug, PartialEq, Eq)]
pub struct Violation {
    pub path: String,
    pub line: usize,
    pub what: String,
}

/// Whether a source line constructs a literal colour outside the theme module.
pub fn line_violation(line: &str) -> Option<String> {
    for constructor in [
        "Color32::from_rgb(",
        "Color32::from_gray(",
        "Color32::from_rgba_unmultiplied(",
        "Color32::from_rgba_unmultiplied_const(",
        "Color32::from_black_alpha(",
    ] {
        if let Some((_, tail)) = line.split_once(constructor) {
            if tail.trim_start().starts_with(|c: char| c.is_ascii_digit()) {
                return Some(format!(
                    "literal {constructor} outside ui/style.rs; use a Theme token"
                ));
            }
        }
    }
    for constant in [
        "Color32::WHITE",
        "Color32::BLACK",
        "Color32::TRANSPARENT",
        "Color32::GRAY",
        "Color32::YELLOW",
    ] {
        if line.contains(constant) {
            return Some(format!(
                "literal {constant} outside ui/style.rs; use a Theme token"
            ));
        }
    }
    None
}

/// Scan the tracked editor Rust sources under `root`.
pub fn scan_path(root: &Path) -> Vec<Violation> {
    let mut out = Vec::new();
    if let Some(files) = crate::cleanroom::tracked_files(root) {
        let mut files: Vec<_> = files.into_iter().collect();
        files.sort();
        for rel in files {
            scan_file(root, &rel, &mut out);
        }
    } else {
        walk(root, root, &mut out, 0);
    }
    out
}

fn scan_file(root: &Path, rel: &str, out: &mut Vec<Violation>) {
    let rel = rel.replace('\\', "/");
    if !rel.starts_with(EDITOR_SOURCE) || !rel.ends_with(".rs") || rel == THEME_FILE {
        return;
    }
    let Ok(text) = std::fs::read_to_string(root.join(&rel)) else {
        return;
    };
    for (index, line) in text.lines().enumerate() {
        if let Some(what) = line_violation(line) {
            out.push(Violation {
                path: rel.clone(),
                line: index.saturating_add(1),
                what,
            });
        }
    }
}

fn walk(root: &Path, dir: &Path, out: &mut Vec<Violation>, depth: usize) {
    if depth > 10 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            let name = entry.file_name();
            let name = name.to_string_lossy();
            if name == ".git"
                || name == "target"
                || name.starts_with("target-")
                || name == ".claude"
            {
                continue;
            }
            walk(root, &path, out, depth.saturating_add(1));
        } else if kind.is_file() {
            let rel = path
                .strip_prefix(root)
                .unwrap_or(&path)
                .to_string_lossy()
                .replace('\\', "/");
            scan_file(root, &rel, out);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_literal_colour_fails_but_a_token_or_dynamic_data_colour_passes() {
        assert!(line_violation("let c = Color32::from_rgb(220, 90, 80);").is_some());
        assert!(line_violation("let c = egui::Color32::from_gray(150);").is_some());
        assert!(line_violation("let c = Color32::WHITE;").is_some());
        assert_eq!(line_violation("let c = theme.error;"), None);
        assert_eq!(
            line_violation("pixels.push(Color32::from_rgb(r, g, b));"),
            None
        );
    }
}
