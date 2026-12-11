// SPDX-License-Identifier: GPL-3.0-or-later
//! The maps a mod folder holds: its own map files and the game maps it overrides.
//!
//! A mod is a folder that mirrors the game's tree (`docs/MODS.md`), so a map of it sits at one
//! of two places:
//!
//! * `maps/` - the maps the editor itself writes (a copy of an edited map keeps its name there);
//! * `map/` - the game's own map tree, which a mod shadows file by file (`map/campaign/
//!   000_Greyfell.map` replaces the shipped one).
//!
//! [`list`] reads both, the mod's own maps first, and marks an override. The map picker
//! (`Editor::file_dialog`) draws them above its path field so a modder opens one of their mod's
//! maps with one click instead of typing a path. The walk is bounded like the hub's census: a
//! hostile folder is counted, never walked without end.

use std::path::{Path, PathBuf};

/// The most maps one mod lists.
pub const MAX_MAPS: usize = 1000;
/// The deepest folder the walk descends into.
pub const MAX_DEPTH: usize = 8;

/// One map of the mod: where it is, how it is named in the mod, and whether it shadows a game
/// map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModMap {
    /// The file on disk.
    pub path: PathBuf,
    /// Its path inside the mod, `/`-separated (`maps/start.map`, `map/campaign/000_Greyfell.map`).
    pub relative: String,
    /// `true` for a file under `map/`: it replaces the game's map of that name.
    pub overrides: bool,
}

/// The maps of the mod at `mod_dir`: its own (`maps/`) first, then the ones it overrides
/// (`map/`), each group sorted by name. A folder that cannot be read contributes nothing.
pub fn list(mod_dir: &Path) -> Vec<ModMap> {
    let mut out = Vec::new();
    for (folder, overrides) in [("maps", false), ("map", true)] {
        walk(&mod_dir.join(folder), folder, 0, overrides, &mut out);
    }
    out.sort_by(|a, b| {
        a.overrides
            .cmp(&b.overrides)
            .then_with(|| a.relative.to_lowercase().cmp(&b.relative.to_lowercase()))
            .then_with(|| a.relative.cmp(&b.relative))
    });
    out.truncate(MAX_MAPS);
    out
}

fn walk(dir: &Path, prefix: &str, depth: usize, overrides: bool, out: &mut Vec<ModMap>) {
    if depth > MAX_DEPTH || out.len() >= MAX_MAPS {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    // The folder's order is not sorted; sorting the names makes the list the same on every run.
    let mut found: Vec<std::ffi::OsString> =
        entries.flatten().map(|entry| entry.file_name()).collect();
    found.sort();
    for name in found {
        if out.len() >= MAX_MAPS {
            return;
        }
        let Some(name) = name.to_str() else {
            continue;
        };
        if name.starts_with('.') {
            continue;
        }
        let path = dir.join(name);
        let Ok(kind) = std::fs::symlink_metadata(&path).map(|m| m.file_type()) else {
            continue;
        };
        let relative = format!("{prefix}/{name}");
        if kind.is_dir() {
            walk(&path, &relative, depth + 1, overrides, out);
        } else if kind.is_file()
            && Path::new(name)
                .extension()
                .and_then(|e| e.to_str())
                .is_some_and(|e| e.eq_ignore_ascii_case("map"))
        {
            out.push(ModMap {
                path,
                relative,
                overrides,
            });
        }
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("editor-modmaps-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(dir: &Path, rel: &str, bytes: &[u8]) {
        let path = dir.join(rel);
        std::fs::create_dir_all(path.parent().expect("a parent")).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    #[test]
    fn a_mods_own_maps_come_first_then_the_ones_it_overrides() {
        let dir = scratch("list");
        write(&dir, "maps/start.map", b"own");
        write(&dir, "maps/campaign/edited.map", b"own nested");
        write(&dir, "map/campaign/000_Greyfell.map", b"override");
        write(&dir, "map/lanfreegame/free.map", b"override");
        // Not maps: a script, a hidden folder, a file without the extension.
        write(&dir, "maps/start.lua", b"script");
        write(&dir, ".git/maps/hidden.map", b"hidden");
        write(&dir, "maps/readme.txt", b"text");

        let maps = list(&dir);
        let names: Vec<(&str, bool)> = maps
            .iter()
            .map(|m| (m.relative.as_str(), m.overrides))
            .collect();
        assert_eq!(
            names,
            [
                ("maps/campaign/edited.map", false),
                ("maps/start.map", false),
                ("map/campaign/000_Greyfell.map", true),
                ("map/lanfreegame/free.map", true),
            ]
        );
        assert_eq!(maps[0].path, dir.join("maps/campaign/edited.map"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_empty_or_missing_folder_lists_nothing() {
        let dir = scratch("empty");
        assert!(list(&dir).is_empty());
        assert!(list(&dir.join("absent")).is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
