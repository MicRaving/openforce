// SPDX-License-Identifier: GPL-3.0-or-later
//! The mod browser's model: which mods an install has, which of them load and in what order, and
//! how a mod gets into the install.
//!
//! # Where things live
//!
//! The mount root is the install location. `mods.json` there is the load list (`sf_mod::loadorder`:
//! the order in the file is the load order, `enabled` switches an entry off); mods sit in
//! `<location>/mods/<name>/` (a folder with `sfmod.json`) or as `<location>/mods/<name>.ofpak`.
//! A mod that sits in `mods/` but is not in the list is **installed, not loading**: the browser
//! shows it switched off, and switching it on adds it to the list.
//!
//! # Importing
//!
//! Every mod - a Steam Workshop item, a Nexus `.zip`/`.7z`, a folder, a `.pak` - is converted by
//! `crate::modconv` into one `.ofpak` in `mods/` (the install's own conversion pipeline; the main
//! game's files are never rewritten) and [`register`]ed here, switched off. Ticking, unticking and
//! reordering only edit `mods.json`: no reconversion. A folder a person puts into `mods/` by hand
//! still loads as a folder.

use std::path::{Path, PathBuf};

use sf_core::error::{Error, ErrorKind, R};
use sf_mod::discover::scan_mod_folder;
use sf_mod::loadorder::{LoadEntry, LoadError, LoadList, LoadPlan};
use sf_mod::manifest::{is_plain_id, MAX_ID_LEN};

/// The folder under the install location that holds the mods.
pub const MODS_DIR: &str = "mods";

/// One row of the browser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModRow {
    pub id: String,
    pub name: String,
    pub version: String,
    /// The path as `mods.json` writes it (relative to the install location).
    pub path: String,
    pub enabled: bool,
    /// In `mods.json` (else only found in `mods/`).
    pub listed: bool,
    pub package: bool,
    /// What is wrong with the files themselves (an unreadable manifest, a missing folder).
    pub problem: Option<String>,
}

/// The install's mods.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Library {
    pub root: PathBuf,
    /// Load order first; installed-but-unlisted mods after them.
    pub rows: Vec<ModRow>,
}

impl Library {
    /// Read `mods.json` and the `mods/` folder under `root`.
    pub fn load(root: &Path) -> Library {
        let mut rows: Vec<ModRow> = Vec::new();
        let found = scan_mod_folder(&root.join(MODS_DIR));
        let describe = |path: &Path| {
            found.iter().find(|f| f.path == path).map(|f| {
                (
                    f.manifest
                        .as_ref()
                        .map(|m| (m.name.clone(), m.version.to_string())),
                    f.package,
                    f.problem.clone(),
                )
            })
        };
        let list = LoadList::load(root).ok().flatten().unwrap_or_default();
        for entry in &list.entries {
            let dir = resolve(root, &entry.path);
            let info = describe(&dir);
            let (name, version) = info
                .as_ref()
                .and_then(|(n, _, _)| n.clone())
                .unwrap_or_else(|| (entry.id.clone(), String::new()));
            let problem = match &info {
                Some((_, _, problem)) => problem.clone(),
                None if dir.exists() => None,
                None => Some(format!("{} is missing", dir.display())),
            };
            rows.push(ModRow {
                id: entry.id.clone(),
                name,
                version,
                path: entry.path.clone(),
                enabled: entry.enabled,
                listed: true,
                package: info.as_ref().is_some_and(|(_, p, _)| *p)
                    || sf_mod::ModFiles::is_package_path(&dir),
                problem,
            });
        }
        for f in &found {
            let rel = relative(root, &f.path);
            if rows.iter().any(|r| resolve(root, &r.path) == f.path) {
                continue;
            }
            let stem = f
                .path
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            let (id, name, version) = match &f.manifest {
                Some(m) => (m.id.clone(), m.name.clone(), m.version.to_string()),
                None => (sanitize_id(&stem), stem, String::new()),
            };
            rows.push(ModRow {
                id,
                name,
                version,
                path: rel,
                enabled: false,
                listed: false,
                package: f.package,
                problem: f.problem.clone(),
            });
        }
        Library {
            root: root.to_path_buf(),
            rows,
        }
    }

    pub fn set_enabled(&mut self, index: usize, enabled: bool) {
        if let Some(row) = self.rows.get_mut(index) {
            row.enabled = enabled;
            // Switching a mod on puts it on the list; the list is what loads.
            if enabled {
                row.listed = true;
            }
        }
    }

    /// Move a row one place earlier (loads earlier, overridden by more mods). Returns whether it moved.
    pub fn move_up(&mut self, index: usize) -> bool {
        if index == 0 || index >= self.rows.len() {
            return false;
        }
        self.rows.swap(index - 1, index);
        true
    }

    /// Move a row one place later (loads later, overrides more). Returns whether it moved.
    pub fn move_down(&mut self, index: usize) -> bool {
        if index + 1 >= self.rows.len() {
            return false;
        }
        self.rows.swap(index, index + 1);
        true
    }

    /// The list `mods.json` should hold: listed rows in order. A row that was never listed and is
    /// still off stays out of the file.
    pub fn to_list(&self) -> LoadList {
        LoadList {
            entries: self
                .rows
                .iter()
                .filter(|r| r.listed && is_plain_id(&r.id))
                .map(|r| LoadEntry {
                    id: r.id.clone(),
                    path: r.path.clone(),
                    enabled: r.enabled,
                })
                .collect(),
        }
    }

    /// Write the load order back to `<root>/mods.json`.
    pub fn save(&self) -> Result<(), String> {
        self.to_list().save(&self.root)
    }

    /// Dependency and order problems of the list as it is now (the engine's own validation,
    /// worded for the player). Empty when the order is sound.
    pub fn problems(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .rows
            .iter()
            .filter_map(|r| r.problem.as_ref().map(|p| format!("\"{}\": {p}", r.id)))
            .collect();
        match LoadPlan::from_list(self.to_list(), &self.root) {
            Ok(Ok(_)) => {}
            Ok(Err(errors)) => out.extend(errors.iter().map(LoadError::describe)),
            Err(e) => out.push(e),
        }
        out
    }

    /// Rows two or more enabled mods write, as lines for the browser. `base` is the game's
    /// `GameData.cff`; without it (the file is absent) no conflict can be computed.
    pub fn conflicts(&self, base: &Path) -> Vec<String> {
        let Ok(Ok(plan)) = LoadPlan::from_list(self.to_list(), &self.root) else {
            return Vec::new();
        };
        let Ok(database) = sf_data::Database::load(base) else {
            return Vec::new();
        };
        let Ok(merge) = plan.merge_overlays(database) else {
            return Vec::new();
        };
        sf_mod::loadorder::conflict_report(&plan, &merge)
            .rows
            .iter()
            .map(|row| {
                let writers: Vec<&str> = row.writers.iter().map(|w| w.mod_id.as_str()).collect();
                format!(
                    "{} row {}: {} (the last wins)",
                    row.chunk_name,
                    row.key,
                    writers.join(", ")
                )
            })
            .collect()
    }
}

fn resolve(root: &Path, path: &str) -> PathBuf {
    let p = Path::new(path);
    if p.is_absolute() {
        p.to_path_buf()
    } else {
        root.join(p)
    }
}

fn relative(root: &Path, path: &Path) -> String {
    path.strip_prefix(root)
        .unwrap_or(path)
        .to_string_lossy()
        .replace('\\', "/")
}

/// A plain mod id from any name: letters, digits, `_`, `-`, `.`; the rest becomes `_`.
pub fn sanitize_id(name: &str) -> String {
    let id: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '_' | '-' | '.') {
                c
            } else {
                '_'
            }
        })
        .take(MAX_ID_LEN)
        .collect();
    let id = id.trim_matches(['.', '_']).to_string();
    if id.is_empty() {
        "mod".to_string()
    } else {
        id
    }
}

/// Put a converted package on the load list, switched off. A mod already listed under the same
/// id keeps its place and its switch (a re-import replaces the file, not the player's order).
pub fn register(root: &Path, id: &str, package: &Path) -> R<()> {
    register_as(root, id, package, false)
}

/// [`register`] with the switch a **new** entry starts with (an entry already listed keeps its
/// own): the program's own mod is listed switched on (`crate::included`).
pub fn register_as(root: &Path, id: &str, package: &Path, enabled_when_new: bool) -> R<()> {
    let mut list = LoadList::load(root)
        .map_err(|e| Error::new(ErrorKind::Schema).context(e))?
        .unwrap_or_default();
    let rel = relative(root, package);
    match list.entries.iter_mut().find(|e| e.id == id) {
        Some(entry) => entry.path = rel,
        None => list.entries.push(LoadEntry {
            id: id.to_string(),
            path: rel,
            enabled: enabled_when_new,
        }),
    }
    list.save(root)
        .map_err(|e| Error::new(ErrorKind::Io).context(e))
}

/// Switch every mod `allowed` lets through on or off (the page's "enable all" skips the mods it
/// would have to warn about).
pub fn set_all(lib: &mut Library, enabled: bool, allowed: &dyn Fn(&ModRow) -> bool) -> usize {
    let mut changed = 0;
    for (i, row) in lib.rows.clone().iter().enumerate() {
        if row.enabled != enabled && (!enabled || allowed(row)) {
            lib.set_enabled(i, enabled);
            changed += 1;
        }
    }
    changed
}

/// Delete a mod: its package or folder, and its entry on the list. Only paths inside
/// `<install>/mods/` are ever deleted. Returns what was done, in words.
pub fn remove(root: &Path, row: &ModRow) -> R<String> {
    let mods = root.join(MODS_DIR);
    let path = resolve(root, &row.path);
    let inside = path.starts_with(&mods) && path != mods;
    if inside {
        if path.is_dir() {
            std::fs::remove_dir_all(&path).map_err(|e| io_err("remove the mod folder", e))?;
        } else if path.is_file() {
            std::fs::remove_file(&path).map_err(|e| io_err("remove the mod file", e))?;
        }
    }
    let mut list = LoadList::load(root)
        .map_err(|e| Error::new(ErrorKind::Schema).context(e))?
        .unwrap_or_default();
    list.entries.retain(|e| e.id != row.id);
    list.save(root)
        .map_err(|e| Error::new(ErrorKind::Io).context(e))?;
    Ok(if inside {
        format!("removed \"{}\" ({})", row.id, path.display())
    } else {
        format!(
            "removed \"{}\" from the list; its files at {} are outside the mods folder and were left",
            row.id,
            path.display()
        )
    })
}

fn io_err(what: &str, e: std::io::Error) -> Error {
    Error::new(ErrorKind::Io).context(format!("{what}: {e}"))
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod tests {
    use super::*;
    use sf_mod::manifest::MANIFEST_NAME;

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openforce-mods-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn manifest(dir: &Path, id: &str) {
        std::fs::create_dir_all(dir).unwrap();
        std::fs::write(
            dir.join(MANIFEST_NAME),
            format!(r#"{{"id":"{id}","name":"{id} mod","version":"1.2"}}"#),
        )
        .unwrap();
    }

    #[test]
    fn a_registered_package_is_listed_off_and_keeps_its_place_when_replaced() {
        let root = scratch("register");
        let pak = root.join("mods").join("cool.ofpak");
        std::fs::create_dir_all(pak.parent().unwrap()).unwrap();
        std::fs::write(&pak, b"x").unwrap();
        register(&root, "cool", &pak).unwrap();
        register(&root, "other", &pak).unwrap();
        let mut lib = Library::load(&root);
        assert_eq!(lib.rows.len(), 2);
        assert!(lib.rows.iter().all(|r| r.listed && !r.enabled));
        lib.set_enabled(0, true);
        lib.save().unwrap();
        // Re-importing "cool" (an update) does not reset its switch or move it.
        register(&root, "cool", &pak).unwrap();
        let again = Library::load(&root);
        assert_eq!(again.rows[0].id, "cool");
        assert!(again.rows[0].enabled);
        assert_eq!(LoadList::load(&root).unwrap().unwrap().entries.len(), 2);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn enable_all_skips_what_it_must_warn_about_and_disable_all_clears() {
        let root = scratch("all");
        for id in ["a", "b", "c"] {
            manifest(&root.join(MODS_DIR).join(id), id);
        }
        let mut lib = Library::load(&root);
        let n = set_all(&mut lib, true, &|r| r.id != "b");
        assert_eq!(n, 2);
        assert!(lib.rows.iter().any(|r| r.id == "b" && !r.enabled));
        assert_eq!(set_all(&mut lib, false, &|_| true), 2);
        assert!(lib.rows.iter().all(|r| !r.enabled));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn removing_a_mod_deletes_its_files_and_its_entry_and_nothing_outside_mods() {
        let root = scratch("remove");
        let pak = root.join("mods").join("gone.ofpak");
        std::fs::create_dir_all(pak.parent().unwrap()).unwrap();
        std::fs::write(&pak, b"x").unwrap();
        register(&root, "gone", &pak).unwrap();
        let row = Library::load(&root).rows[0].clone();
        let said = remove(&root, &row).unwrap();
        assert!(said.contains("removed"), "{said}");
        assert!(!pak.exists());
        assert!(Library::load(&root).rows.is_empty());
        // A list entry that points outside `mods/` loses its entry, the files stay.
        let outside = root.join("elsewhere.ofpak");
        std::fs::write(&outside, b"x").unwrap();
        register(&root, "far", &outside).unwrap();
        let row = Library::load(&root)
            .rows
            .into_iter()
            .find(|r| r.id == "far")
            .unwrap();
        let said = remove(&root, &row).unwrap();
        assert!(said.contains("outside the mods folder"), "{said}");
        assert!(outside.is_file());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn order_and_enabled_flag_round_trip_through_mods_json() {
        let root = scratch("order");
        for id in ["a", "b", "c"] {
            manifest(&root.join(MODS_DIR).join(id), id);
        }
        let mut lib = Library::load(&root);
        // Nothing listed yet: all three are installed, off.
        assert_eq!(lib.rows.len(), 3);
        assert!(lib.rows.iter().all(|r| !r.listed && !r.enabled));
        for i in 0..3 {
            lib.set_enabled(i, true);
        }
        assert!(lib.move_down(0));
        assert!(!lib.move_up(0));
        lib.set_enabled(2, false);
        lib.save().unwrap();
        let again = Library::load(&root);
        let ids: Vec<(&str, bool)> = again
            .rows
            .iter()
            .map(|r| (r.id.as_str(), r.enabled))
            .collect();
        assert_eq!(ids, vec![("b", true), ("a", true), ("c", false)]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_dependency_problem_is_reported_in_words() {
        let root = scratch("deps");
        manifest(&root.join(MODS_DIR).join("base"), "base");
        let child = root.join(MODS_DIR).join("child");
        std::fs::create_dir_all(&child).unwrap();
        std::fs::write(
            child.join(MANIFEST_NAME),
            br#"{"id":"child","depends":[{"id":"base"}]}"#,
        )
        .unwrap();
        let mut lib = Library::load(&root);
        let child_at = lib.rows.iter().position(|r| r.id == "child").unwrap();
        lib.set_enabled(child_at, true);
        let problems = lib.problems();
        assert!(
            problems.iter().any(|p| p.contains("depends on \"base\"")),
            "{problems:?}"
        );
        let base_at = lib.rows.iter().position(|r| r.id == "base").unwrap();
        lib.set_enabled(base_at, true);
        // Base sorts first, so enabling it as well makes the order sound ...
        assert!(lib.problems().is_empty(), "{:?}", lib.problems());
        // ... and putting the child above its dependency is an order problem, in words.
        let child_at = lib.rows.iter().position(|r| r.id == "child").unwrap();
        assert!(lib.move_up(child_at));
        let again = lib.problems();
        assert!(
            again.iter().any(|p| p.contains("loads after it")),
            "{again:?}"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_plain_id_comes_from_any_name() {
        assert_eq!(sanitize_id("My Mod (v2)!"), "My_Mod__v2");
    }
}
