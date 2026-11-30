// SPDX-License-Identifier: GPL-3.0-or-later
//! The files of a mod folder, as the export and the check see them: what the editor's package
//! packs, without the project's own files (`*.sfedit`, older packages, temporary files, hidden
//! names, the top-level `dist` and `target`). A symbolic link or junction is not followed.

use std::path::{Path, PathBuf};

/// The deepest folder the walk descends into.
const MAX_DEPTH: usize = 12;
/// The most files one mod folder may hold.
pub const MAX_FILES: usize = 50_000;
/// The largest single file the export reads.
pub const MAX_FILE_BYTES: u64 = 512 * 1024 * 1024;

/// One file: its `/`-separated path inside the mod folder and where it is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModFile {
    pub rel: String,
    pub path: PathBuf,
}

fn is_reparse(entry: &std::fs::DirEntry) -> bool {
    entry.file_type().is_ok_and(|t| t.is_symlink()) || is_windows_reparse_point(entry)
}

/// A junction or other reparse point that is not reported as a symlink (Windows only).
#[cfg(windows)]
fn is_windows_reparse_point(entry: &std::fs::DirEntry) -> bool {
    use std::os::windows::fs::MetadataExt;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    entry
        .metadata()
        .is_ok_and(|m| m.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0)
}

#[cfg(not(windows))]
fn is_windows_reparse_point(_entry: &std::fs::DirEntry) -> bool {
    false
}

/// The mod's files, sorted by path.
pub fn files(dir: &Path) -> Result<Vec<ModFile>, String> {
    let mut out = Vec::new();
    walk(dir, "", 0, &mut out)?;
    out.sort_by(|a, b| a.rel.cmp(&b.rel));
    Ok(out)
}

fn walk(dir: &Path, prefix: &str, depth: usize, out: &mut Vec<ModFile>) -> Result<(), String> {
    if depth > MAX_DEPTH {
        return Err(format!(
            "the mod folder nests deeper than {MAX_DEPTH} levels at {}",
            dir.display()
        ));
    }
    let entries =
        std::fs::read_dir(dir).map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
    for entry in entries {
        let entry = entry.map_err(|e| format!("cannot list {}: {e}", dir.display()))?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| format!("a name in {} is not UTF-8", dir.display()))?;
        if name.starts_with('.') || name.chars().any(char::is_control) || is_reparse(&entry) {
            continue;
        }
        let rel = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}/{name}")
        };
        let kind = entry
            .file_type()
            .map_err(|e| format!("cannot stat {rel}: {e}"))?;
        if kind.is_dir() {
            if depth == 0 && (name == "dist" || name == "target") {
                continue;
            }
            walk(&entry.path(), &rel, depth + 1, out)?;
        } else if kind.is_file() {
            let lower = name.to_ascii_lowercase();
            if [".sfedit", ".zip", ".ofpak", ".tmp"]
                .iter()
                .any(|ext| lower.ends_with(ext))
                || (depth == 0 && name == crate::package::INDEX_NAME)
            {
                continue;
            }
            out.push(ModFile {
                rel,
                path: entry.path(),
            });
            if out.len() > MAX_FILES {
                return Err(format!("the mod folder holds more than {MAX_FILES} files"));
            }
        }
    }
    Ok(())
}

/// Read a mod file, refusing one above [`MAX_FILE_BYTES`] before reading it.
pub fn read(file: &ModFile) -> Result<Vec<u8>, String> {
    let size = std::fs::metadata(&file.path)
        .map_err(|e| format!("cannot stat {}: {e}", file.path.display()))?
        .len();
    if size > MAX_FILE_BYTES {
        return Err(format!(
            "{} is {size} bytes; the limit is {MAX_FILE_BYTES}",
            file.rel
        ));
    }
    std::fs::read(&file.path).map_err(|e| format!("cannot read {}: {e}", file.path.display()))
}

/// The extension of a path, lower case, without the dot.
pub fn extension(rel: &str) -> String {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    name.rsplit_once('.')
        .map(|(_, ext)| ext.to_ascii_lowercase())
        .unwrap_or_default()
}
