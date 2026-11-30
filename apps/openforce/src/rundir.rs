// SPDX-License-Identifier: GPL-3.0-or-later
//! The run-directory rule for the game binary (`cargo xtask rundirs`, gate `xtask rundirs`).
//!
//! A command writes only into **its own run directory**: `--run-dir <relative>` when the caller
//! names one, else `.openforce-runs/<id>` under the working directory. Never the working
//! directory itself, and never an absolute path or one that leaves the root. This is the same
//! rule the CLI front applies through `apps/sfkit`'s helper; the game binary owns its copy
//! because it is a separate lane.

use sf_render::{err, path_err, ErrorKind, R};
use std::path::{Path, PathBuf};

/// Why a caller-supplied path cannot be confined to a run root.
enum Refusal {
    /// `/x`, `\x`, a UNC `\\server\share` or a drive letter (`C:`).
    Absolute,
    /// A `..` part, or an empty part (`a//b`).
    Leaves,
}

/// The parts of `rel` that stay under a run root, or the reason it is refused. **Both**
/// separators (`/` and `\`) count on every host, so a path cannot leave its root whatever the
/// host's separator is: a rooted path, a drive letter, an empty part and a `..` part are refused;
/// a `.` part is dropped.
fn parts_under_root(rel: &str) -> Result<Vec<&str>, Refusal> {
    if rel.starts_with('/') || rel.starts_with('\\') {
        return Err(Refusal::Absolute);
    }
    let mut parts = Vec::new();
    for part in rel.split(['/', '\\']) {
        if part == "." {
            continue;
        }
        if part == ".." || part.is_empty() {
            return Err(Refusal::Leaves);
        }
        // A drive-letter part (`C:`) or an NTFS alternate-data-stream name is never a plain file
        // name under the run root, so it is refused on every host.
        if part.as_bytes().get(1) == Some(&b':') {
            return Err(Refusal::Absolute);
        }
        parts.push(part);
    }
    Ok(parts)
}

/// The directory the run writes into.
pub fn run_root(cwd: &Path, declared: Option<&str>, id: &str) -> R<PathBuf> {
    match declared {
        Some(rel) if !rel.trim().is_empty() => {
            let parts = parts_under_root(rel).map_err(|why| match why {
                Refusal::Absolute => err(
                    ErrorKind::Schema,
                    format!("--run-dir '{rel}' is absolute; a run writes only under its own root"),
                ),
                Refusal::Leaves => err(
                    ErrorKind::Schema,
                    format!("--run-dir '{rel}' leaves the run root"),
                ),
            })?;
            let mut out = cwd.to_path_buf();
            for part in parts {
                out.push(part);
            }
            Ok(out)
        }
        _ => Ok(cwd.join(".openforce-runs").join(safe_component(id))),
    }
}

/// Resolve an artefact path inside the run root: a relative path with no component that leaves
/// it. An absolute path is refused, and both separators count on every host.
pub fn resolve_in(root: &Path, rel: &str) -> R<PathBuf> {
    let parts = parts_under_root(rel).map_err(|why| match why {
        Refusal::Absolute => err(
            ErrorKind::Schema,
            format!("output path '{rel}' is absolute; write under the run directory"),
        ),
        Refusal::Leaves => err(
            ErrorKind::Schema,
            format!("output path '{rel}' leaves the run directory"),
        ),
    })?;
    let mut out = root.to_path_buf();
    for part in parts {
        out.push(part);
    }
    Ok(out)
}

/// A run id reduced to one path component, so a name from a file cannot walk out of the root.
pub fn safe_component(id: &str) -> String {
    let cleaned: String = id
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    if cleaned.is_empty() {
        "run".to_string()
    } else {
        cleaned
    }
}

/// Create the run root, reporting the path it made.
pub fn ensure(root: &Path) -> R<PathBuf> {
    std::fs::create_dir_all(root).map_err(|e| path_err(ErrorKind::Io, root, e))?;
    Ok(root.to_path_buf())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The negative control: an absolute artefact path is refused, so a run cannot write outside
    /// its root.
    #[test]
    fn an_absolute_artefact_path_is_refused() {
        let root = Path::new("D:/runs/x");
        assert!(resolve_in(root, "frame.png").is_ok());
        assert!(resolve_in(root, "D:/elsewhere/frame.png").is_err());
        assert!(resolve_in(root, "../frame.png").is_err());
    }

    #[test]
    fn an_absolute_run_dir_is_refused_and_a_relative_one_joins_the_working_directory() {
        let cwd = Path::new("D:/work");
        assert!(run_root(cwd, Some("D:/tmp"), "id").is_err());
        assert_eq!(
            run_root(cwd, Some("my-run"), "id").unwrap(),
            cwd.join("my-run")
        );
        assert_eq!(
            run_root(cwd, None, "a map").unwrap(),
            cwd.join(".openforce-runs").join("a-map")
        );
    }
}
