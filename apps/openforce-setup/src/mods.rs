// SPDX-License-Identifier: GPL-3.0-or-later
//! The mod browser's model: which mods an install has, which of them load and in what order, and
//! how a mod gets into the install.
//!
//! # Where things live
//!
//! The mount root is the install location. `mods.json` there is the load list (`sf_mod::loadorder`:
//! the order in the file is the load order, `enabled` switches an entry off); mods sit in
//! `<location>/mods/<name>/` (a folder with `sfmod.json`) or as `<location>/mods/<name>.ofpak`.
//! The folder and the list are read as one set (`sf_mod::Inventory`): a mod in `mods/` that the
//! list does not name **loads switched on** (the owner's rule: unpacked mods load automatically),
//! and one id has exactly one source - a folder wins over a package of the same id, which is then
//! not used. Switching a mod off records it in the list, so the switch survives the next read.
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
    /// Found in `mods/` and not in `mods.json`: it loads switched on by itself (the setup only
    /// writes it to record a switch-off or an order the player set).
    pub auto: bool,
    pub package: bool,
    /// What is wrong with the files themselves (an unreadable manifest, a missing folder).
    pub problem: Option<String>,
    /// Other copies of this mod's id that the game does not mount (the folder won): the
    /// browser says they exist and are not used.
    pub shadowed: Vec<String>,
    /// A folder of the original's layout with no manifest (MOD-02-50): it loads as it is, and
    /// Convert imports it into a package.
    pub legacy: bool,
}

/// The install's mods.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Library {
    pub root: PathBuf,
    /// Load order first; installed-but-unlisted mods after them.
    pub rows: Vec<ModRow>,
}

impl Library {
    /// Read `mods.json` and the `mods/` folder under `root`, merged the one way the game merges
    /// them (`sf_mod::Inventory`): one row per mod id, the folder winning over a package of the
    /// same id. A mod found in `mods/` and not on the list is shown switched on, because the game
    /// loads it that way.
    pub fn load(root: &Path) -> Library {
        let inventory = sf_mod::Inventory::read(root).unwrap_or_default();
        let rows = inventory
            .entries
            .iter()
            .map(|e| ModRow {
                id: e.id.clone(),
                name: e.name().to_string(),
                version: e.version().to_string(),
                path: relative(root, &e.path),
                enabled: e.enabled,
                listed: e.listed,
                auto: !e.listed,
                package: e.package,
                problem: e.problem.clone(),
                shadowed: e.shadowed.iter().map(|p| relative(root, p)).collect(),
                legacy: e.legacy,
            })
            .collect();
        Library {
            root: root.to_path_buf(),
            rows,
        }
    }

    pub fn set_enabled(&mut self, index: usize, enabled: bool) {
        if let Some(row) = self.rows.get_mut(index) {
            row.enabled = enabled;
            // Switching a mod on puts it on the list; the list is what loads. A mod that was
            // found in mods/ loads by itself, so switching it off is what must be written.
            if enabled {
                row.listed = true;
                row.auto = false;
            }
        }
    }

    /// Move a row one place earlier (loads earlier, overridden by more mods). Returns whether it moved.
    pub fn move_up(&mut self, index: usize) -> bool {
        if index == 0 || index >= self.rows.len() {
            return false;
        }
        self.rows.swap(index - 1, index);
        self.pin(index - 1);
        true
    }

    /// Move a row one place later (loads later, overrides more). Returns whether it moved.
    pub fn move_down(&mut self, index: usize) -> bool {
        if index + 1 >= self.rows.len() {
            return false;
        }
        self.rows.swap(index, index + 1);
        self.pin(index + 1);
        true
    }

    /// A row the player placed keeps its place: it is written to the list from now on.
    fn pin(&mut self, index: usize) {
        if let Some(row) = self.rows.get_mut(index) {
            row.listed = true;
            row.auto = false;
        }
    }

    /// The list `mods.json` should hold, in row order: every listed row, and an automatically
    /// loaded row only when the player switched it off (that switch must survive the next read).
    pub fn to_list(&self) -> LoadList {
        LoadList {
            entries: self
                .rows
                .iter()
                .filter(|r| is_plain_id(&r.id) && (r.listed || (r.auto && !r.enabled)))
                .map(|r| LoadEntry {
                    id: r.id.clone(),
                    path: r.path.clone(),
                    enabled: r.enabled,
                })
                .collect(),
        }
    }

    /// Write the load order back to `<root>/mods.json`, under the one-writer lock the game,
    /// the setup's transactions, sfkit and the editor share (D15): a list is never written
    /// while a transaction runs.
    pub fn save(&self) -> Result<(), String> {
        let guard = sf_mod::LockGuard::acquire(&self.root).map_err(|e| e.to_string())?;
        let result = self.to_list().save(&self.root);
        guard.release();
        result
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

/// Whether `path` is a plain child of `mods`. `starts_with` alone is lexical: `mods\..\..\x`
/// starts with `mods`, so every component after the prefix must be a normal name.
fn inside_mods(mods: &Path, path: &Path) -> bool {
    if path == mods {
        return false;
    }
    match path.strip_prefix(mods) {
        Ok(rest) => {
            !rest.as_os_str().is_empty()
                && rest
                    .components()
                    .all(|c| matches!(c, std::path::Component::Normal(_)))
        }
        Err(_) => false,
    }
}

/// The editor project file at the top of `dir` (`*.sfedit`), when it holds one: the editor keeps
/// a mod's editable project there (the project file and the mod's sources), and the setup must
/// never delete it.
pub fn editor_project(dir: &Path) -> Option<PathBuf> {
    let entries = std::fs::read_dir(dir).ok()?;
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .extension()
                    .is_some_and(|ext| ext.eq_ignore_ascii_case("sfedit"))
        })
        .collect();
    found.sort();
    found.into_iter().next()
}

/// What the Delete confirmation says a removal of `row` will do: the files and folders it
/// removes (inside the mods folder), the editor project it keeps, and what it leaves where it is.
pub fn remove_description(root: &Path, row: &ModRow) -> String {
    let mods = root.join(MODS_DIR);
    let sources: Vec<PathBuf> = std::iter::once(resolve(root, &row.path))
        .chain(row.shadowed.iter().map(|p| resolve(root, p)))
        .collect();
    let (mut gone, mut projects, mut outside) = (Vec::new(), Vec::new(), Vec::new());
    for path in sources {
        if !inside_mods(&mods, &path) {
            if path.exists() {
                outside.push(path);
            }
            continue;
        }
        match editor_project(&path).filter(|_| path.is_dir()) {
            Some(project) => projects.push(format!("{} ({})", path.display(), project.display())),
            None if path.exists() => gone.push(path),
            None => {}
        }
    }
    let names = |paths: &[PathBuf]| {
        paths
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut text = format!("Delete \"{}\"?", row.id);
    if !gone.is_empty() {
        text.push_str(&format!(" Removed from the mods folder: {}.", names(&gone)));
    }
    if !projects.is_empty() {
        text.push_str(&format!(
            " Kept (an editor project, switched off): {}.",
            projects.join(", ")
        ));
    }
    if !outside.is_empty() {
        text.push_str(&format!(
            " Left where it is (outside the mods folder): {}.",
            names(&outside)
        ));
    }
    text.push_str(" The game's own files and your saves are not touched.");
    text
}

/// Delete a mod: the sources of its id inside `<install>/mods/` and its entry on the list. Only
/// paths inside the mods folder are ever deleted, and a folder holding an editor project is
/// never deleted: the mod is unregistered (its entry switched off, so it stays off) and only its
/// `.ofpak` copies go. Returns what was done, in words.
pub fn remove(root: &Path, row: &ModRow) -> R<String> {
    let mods = root.join(MODS_DIR);
    let mut removed: Vec<PathBuf> = Vec::new();
    let mut kept: Vec<(PathBuf, PathBuf)> = Vec::new();
    let mut left: Vec<PathBuf> = Vec::new();
    let sources: Vec<PathBuf> = std::iter::once(resolve(root, &row.path))
        .chain(row.shadowed.iter().map(|p| resolve(root, p)))
        .collect();
    for path in sources {
        if !inside_mods(&mods, &path) {
            if path.exists() {
                left.push(path);
            }
            continue;
        }
        if path.is_dir() {
            if let Some(project) = editor_project(&path) {
                kept.push((path, project));
                continue;
            }
            std::fs::remove_dir_all(&path).map_err(|e| io_err("remove the mod folder", e))?;
            removed.push(path);
        } else if path.is_file() {
            std::fs::remove_file(&path).map_err(|e| io_err("remove the mod file", e))?;
            removed.push(path);
        }
    }
    let mut list = LoadList::load(root)
        .map_err(|e| Error::new(ErrorKind::Schema).context(e))?
        .unwrap_or_default();
    match kept.first() {
        // The project folder stays, switched off: an unlisted folder loads by itself, so the
        // entry is what keeps it off.
        Some((folder, _)) => {
            let path = relative(root, folder);
            match list.entries.iter_mut().find(|e| e.id == row.id) {
                Some(entry) => {
                    entry.path = path;
                    entry.enabled = false;
                }
                None => list.entries.push(LoadEntry {
                    id: row.id.clone(),
                    path,
                    enabled: false,
                }),
            }
        }
        None => list.entries.retain(|e| e.id != row.id),
    }
    list.save(root)
        .map_err(|e| Error::new(ErrorKind::Io).context(e))?;
    let names = |paths: &[PathBuf]| {
        paths
            .iter()
            .map(|p| p.display().to_string())
            .collect::<Vec<_>>()
            .join(", ")
    };
    let mut said: Vec<String> = Vec::new();
    if !removed.is_empty() {
        said.push(format!("removed \"{}\" ({})", row.id, names(&removed)));
    }
    for (folder, project) in &kept {
        said.push(format!(
            "kept the editor project folder {} (it holds {}); \"{}\" is switched off",
            folder.display(),
            project
                .file_name()
                .map(|n| n.to_string_lossy().into_owned())
                .unwrap_or_else(|| project.display().to_string()),
            row.id
        ));
    }
    if !left.is_empty() {
        said.push(format!("left {} (outside the mods folder)", names(&left)));
    }
    if said.is_empty() {
        said.push(format!("nothing to remove for \"{}\"", row.id));
    }
    Ok(said.join("; "))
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
        // A mod found in mods/ loads by itself, so all three are already on.
        assert!(lib.rows.iter().all(|r| r.auto && r.enabled));
        assert_eq!(set_all(&mut lib, true, &|r| r.id != "b"), 0);
        assert_eq!(set_all(&mut lib, false, &|_| true), 3);
        assert!(lib.rows.iter().all(|r| !r.enabled));
        // A switched-off auto mod is written to the list, so the switch survives a read.
        assert_eq!(lib.to_list().entries.len(), 3);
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
        // Found in mods/, not on the list: they load by themselves.
        assert_eq!(lib.rows.len(), 3);
        assert!(lib.rows.iter().all(|r| r.auto && r.enabled));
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
        // Both are found in mods/ and load by themselves: the dependency is satisfied.
        assert!(lib.problems().is_empty(), "{:?}", lib.problems());
        // Put the child on the list and switch the base off: the dependency is then missing.
        let child_at = lib.rows.iter().position(|r| r.id == "child").unwrap();
        lib.set_enabled(child_at, true);
        let base_at = lib.rows.iter().position(|r| r.id == "base").unwrap();
        lib.set_enabled(base_at, false);
        let problems = lib.problems();
        assert!(
            problems.iter().any(|p| p.contains("depends on \"base\"")),
            "{problems:?}"
        );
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
    fn a_folder_beside_its_package_is_one_row_that_names_the_unused_copy() {
        let root = scratch("one-row");
        manifest(&root.join(MODS_DIR).join("editor-mod"), "x");
        let pak = root.join(MODS_DIR).join("x.ofpak");
        let bytes = sf_mod::package::build(
            "x",
            "1",
            None,
            vec![(
                "sfmod.json".to_string(),
                br#"{ "id": "x", "version": "1" }"#.to_vec(),
            )],
        )
        .unwrap();
        std::fs::write(&pak, bytes).unwrap();
        // One row for the id, the folder as its source, the package named as not used.
        let mut lib = Library::load(&root);
        assert_eq!(lib.rows.len(), 1, "{:?}", lib.rows);
        assert_eq!(lib.rows[0].id, "x");
        assert!(!lib.rows[0].package, "the folder is the source");
        assert!(
            lib.rows[0].auto && lib.rows[0].enabled,
            "it loads by itself"
        );
        assert_eq!(lib.rows[0].shadowed, vec!["mods/x.ofpak".to_string()]);
        // Switching it off is written, so the switch survives the next read.
        lib.set_enabled(0, false);
        lib.save().unwrap();
        assert!(!Library::load(&root).rows[0].enabled);
        assert!(!sf_mod::LoadPlan::build(&root)
            .unwrap()
            .unwrap()
            .ids()
            .contains(&"x"));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn removing_a_mod_keeps_an_editor_project_folder_and_switches_it_off() {
        let root = scratch("project");
        let project = root.join(MODS_DIR).join("my-mod");
        manifest(&project, "mine");
        std::fs::write(project.join("my-mod.sfedit"), b"project").unwrap();
        std::fs::create_dir_all(project.join("script")).unwrap();
        std::fs::write(project.join("script/a.lua"), b"x = 1").unwrap();
        // The editor also published the package: that copy is the one that goes.
        let pak = root.join(MODS_DIR).join("mine.ofpak");
        let bytes = sf_mod::package::build(
            "mine",
            "1",
            None,
            vec![("sfmod.json".to_string(), br#"{ "id": "mine" }"#.to_vec())],
        )
        .unwrap();
        std::fs::write(&pak, bytes).unwrap();
        register(&root, "mine", &pak).unwrap();
        let row = Library::load(&root).rows[0].clone();
        assert_eq!(
            row.path.replace('\\', "/"),
            "mods/my-mod",
            "the folder wins"
        );
        let text = remove_description(&root, &row);
        assert!(text.contains("Kept"), "{text}");
        let shown = project.display().to_string().replace('\\', "/");
        assert!(text.replace('\\', "/").contains(&shown), "{text}");
        let said = remove(&root, &row).unwrap();
        assert!(said.contains("kept"), "{said}");
        assert!(said.replace('\\', "/").contains(&shown), "{said}");
        assert!(
            project.join("my-mod.sfedit").is_file(),
            "the project is untouched"
        );
        assert!(project.join("script/a.lua").is_file());
        assert!(!pak.exists(), "the package copy is removed");
        // The folder is unregistered, switched off, so it stays off through the game's merge.
        let list = LoadList::load(&root).unwrap().unwrap();
        assert_eq!(list.entries.len(), 1);
        assert_eq!(list.entries[0].id, "mine");
        assert!(!list.entries[0].enabled);
        assert_eq!(list.entries[0].path.replace('\\', "/"), "mods/my-mod");
        assert!(sf_mod::LoadPlan::build(&root)
            .unwrap()
            .unwrap()
            .ids()
            .is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn removing_a_plain_folder_is_confirmed_by_naming_it() {
        let root = scratch("plain-folder");
        let folder = root.join(MODS_DIR).join("plain");
        manifest(&folder, "plain");
        let row = Library::load(&root).rows[0].clone();
        let text = remove_description(&root, &row);
        assert!(
            text.replace('\\', "/")
                .contains(&folder.display().to_string().replace('\\', "/")),
            "the confirmation names the folder: {text}"
        );
        let said = remove(&root, &row).unwrap();
        assert!(!folder.exists(), "a folder without a project goes");
        assert!(said.contains("removed"), "{said}");
        assert!(LoadList::load(&root).unwrap().unwrap().entries.is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// `starts_with` is lexical: a listed path with `..` must still never reach outside `mods/`.
    #[test]
    fn a_listed_path_with_dotdot_cannot_leave_the_mods_folder() {
        let root = scratch("escape");
        // A real install has its mods folder; Linux resolves `mods/..` only through an existing
        // `mods` (Windows does it by text), so the path names the file on both.
        std::fs::create_dir_all(root.join("mods")).unwrap();
        let outside = root.join("outside.txt");
        std::fs::write(&outside, b"keep me").unwrap();
        let row = ModRow {
            id: "evil".to_string(),
            name: "evil".to_string(),
            version: String::new(),
            path: "mods/../outside.txt".to_string(),
            enabled: true,
            listed: true,
            auto: false,
            package: false,
            problem: None,
            shadowed: vec!["mods/../../outside.txt".to_string()],
            legacy: false,
        };
        let said = remove(&root, &row).unwrap();
        assert!(outside.is_file(), "the file outside mods is kept: {said}");
        assert!(said.contains("outside the mods folder"), "{said}");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_plain_id_comes_from_any_name() {
        assert_eq!(sanitize_id("My Mod (v2)!"), "My_Mod__v2");
    }
}
