// SPDX-License-Identifier: GPL-3.0-or-later
//! The mod that ships with OpenForce (modship27): `restored-content`, one mod with ten switches
//! (the scrolls, unique items and hero runes at the merchants are its tenth, `restored-wares`).
//!
//! # Where they are
//!
//! The packages carry them as `mods-included/<id>/` and never inside `<location>/mods`, so an
//! update or a re-install cannot overwrite a folder the player owns:
//!
//! * Windows zip: `mods-included/` beside the programs (the updater puts a newer one there,
//!   `crate::update::install`);
//! * Flatpak: `/app/share/openforce/mods-included` (the programs are in `/app/bin`);
//! * macOS bundle: `Contents/Resources/mods-included` (the programs are in `Contents/MacOS`);
//! * a development run: the repository's `assets/mods`.
//!
//! # Adding
//!
//! The Mods page lists them in their own group, switched off. **Add** copies the folder to
//! `<location>/mods/<id>` and registers it on the load list switched off ([`crate::mods::register`]).
//! When the installed copy is older than the included one, Add becomes **Update** (asked once
//! first) and keeps the entry's place and switch in `mods.json`. A copy the player already has
//! at the same version or newer is left alone.

use std::path::{Path, PathBuf};

use sf_core::error::{Error, ErrorKind, R};
use sf_mod::manifest::{ModManifest, ModVersion};

use crate::mods::{self, Library, MODS_DIR};

/// The folder name the packages carry the mods under.
pub const INCLUDED_DIR: &str = "mods-included";

/// The mod the release includes (`xtask/src/package.rs`, `INCLUDED_MODS`). Anything else found
/// in a searched folder (the repository's sample mod in a development run) is not offered.
pub const IDS: [&str; 1] = ["restored-content"];

/// One included mod, as the page lists it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Included {
    pub id: String,
    pub name: String,
    pub description: String,
    pub version: String,
    /// The folder it is copied from.
    pub path: PathBuf,
}

/// What Add would do for one included mod.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    /// Not in the install's mods: Add copies it.
    NotAdded,
    /// In the install at this version or newer (or listed from a path of the player's own):
    /// nothing to do.
    Added { installed: String },
    /// The included version is newer than the installed one: Update, after a confirmation.
    Newer { installed: String },
}

/// The folders to look in for `mods-included`, in order: beside the programs, in the install
/// location, the Flatpak's and the macOS bundle's resource folders, then a development run's
/// `assets/mods` (found by walking up from the programs and from the location).
pub fn search_dirs(location: &Path, exe_dir: Option<&Path>) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    if let Some(exe) = exe_dir {
        out.push(exe.join(INCLUDED_DIR));
        if let Some(parent) = exe.parent() {
            out.push(parent.join("share").join("openforce").join(INCLUDED_DIR));
            out.push(parent.join("Resources").join(INCLUDED_DIR));
        }
    }
    out.push(location.join(INCLUDED_DIR));
    for start in exe_dir.into_iter().chain(Some(location)) {
        for dir in start.ancestors().take(6) {
            out.push(dir.join("assets").join("mods"));
        }
    }
    out
}

/// The included mods found in `dir`: the ids of [`IDS`] that hold a readable manifest.
pub fn list(dir: &Path) -> Vec<Included> {
    IDS.iter()
        .filter_map(|id| {
            let path = dir.join(id);
            let manifest = ModManifest::load(&path).ok().flatten()?;
            (manifest.id == *id).then(|| Included {
                id: manifest.id,
                name: manifest.name,
                description: manifest.description,
                version: manifest.version.to_string(),
                path,
            })
        })
        .collect()
}

/// The included mods of the first folder in [`search_dirs`] that holds any.
pub fn find(location: &Path, exe_dir: Option<&Path>) -> Vec<Included> {
    for dir in search_dirs(location, exe_dir) {
        let found = list(&dir);
        if !found.is_empty() {
            return found;
        }
    }
    Vec::new()
}

/// What Add would do for `item` in the install at `root`.
pub fn state(root: &Path, item: &Included) -> State {
    let library = Library::load(root);
    let Some(row) = library.rows.iter().find(|r| r.id == item.id) else {
        return State::NotAdded;
    };
    let ours = format!("{MODS_DIR}/{}", item.id);
    let (installed, included) = (
        ModVersion::parse(&row.version),
        ModVersion::parse(&item.version),
    );
    match (installed, included) {
        // Our own folder, and the included one is newer.
        (Some(a), Some(b)) if row.path == ours && b > a => State::Newer {
            installed: row.version.clone(),
        },
        _ => State::Added {
            installed: row.version.clone(),
        },
    }
}

/// Copy `item` into `<root>/mods/<id>` and register it switched off (an entry that is already on
/// the list keeps its place and its switch). Returns what was done, in words.
pub fn add(root: &Path, item: &Included) -> R<String> {
    if !IDS.contains(&item.id.as_str()) {
        return Err(
            Error::new(ErrorKind::Schema).context(format!("\"{}\" is not included", item.id))
        );
    }
    let mods = root.join(MODS_DIR);
    let dest = mods.join(&item.id);
    let staging = mods.join(format!("{}.adding", item.id));
    let _ = std::fs::remove_dir_all(&staging);
    let io =
        |what: &str, e: std::io::Error| Error::new(ErrorKind::Io).context(format!("{what}: {e}"));
    copy_tree(&item.path, &staging).map_err(|e| {
        let _ = std::fs::remove_dir_all(&staging);
        io("copy the mod", e)
    })?;
    let existed = dest.exists();
    if existed {
        std::fs::remove_dir_all(&dest).map_err(|e| {
            let _ = std::fs::remove_dir_all(&staging);
            io("replace the old copy", e)
        })?;
    }
    std::fs::rename(&staging, &dest).map_err(|e| io("place the mod", e))?;
    mods::register(root, &item.id, &dest)?;
    Ok(if existed {
        format!(
            "updated \"{}\" to {} (its place and switch are kept)",
            item.id, item.version
        )
    } else {
        format!(
            "added \"{}\" {} to the mods folder, switched off",
            item.id, item.version
        )
    })
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let dest = to.join(entry.file_name());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            copy_tree(&entry.path(), &dest)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &dest)?;
        }
    }
    Ok(())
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

    fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openforce-incl-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn make(dir: &Path, id: &str, version: &str) {
        std::fs::create_dir_all(dir.join("script")).unwrap();
        std::fs::write(
            dir.join("sfmod.json"),
            format!(
                r#"{{"id":"{id}","name":"{id} name","version":"{version}","description":"about {id}"}}"#
            ),
        )
        .unwrap();
        std::fs::write(dir.join("script").join("a.lua"), version).unwrap();
    }

    fn the_repository_mods() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../assets/mods")
    }

    #[test]
    fn the_repositorys_one_mod_is_listed_with_name_description_and_version() {
        let found = list(&the_repository_mods());
        let ids: Vec<&str> = found.iter().map(|i| i.id.as_str()).collect();
        assert_eq!(ids, ["restored-content"], "one mod, and no sample mod");
        let item = &found[0];
        assert_eq!(item.name, "Restored original content");
        assert!(
            item.description.contains("ten separate options"),
            "{}",
            item.description
        );
        assert!(!item.version.is_empty());
        // The folder it lists holds the scrolls option's data, so Add copies it too.
        assert!(item.path.join("data/wares/2003.json").is_file());
    }

    #[test]
    fn the_search_finds_the_folder_beside_the_programs_the_resources_and_a_development_tree() {
        let root = scratch("search");
        let programs = root.join("app");
        make(
            &programs.join(INCLUDED_DIR).join("restored-content"),
            "restored-content",
            "1",
        );
        let found = find(&root.join("loc"), Some(&programs));
        assert_eq!(found.len(), 1);
        assert_eq!(
            found[0].path,
            programs.join(INCLUDED_DIR).join("restored-content")
        );
        // Flatpak: programs in bin/, the mods in ../share/openforce.
        let bin = root.join("flat").join("bin");
        std::fs::create_dir_all(&bin).unwrap();
        make(
            &root
                .join("flat/share/openforce")
                .join(INCLUDED_DIR)
                .join("restored-content"),
            "restored-content",
            "1",
        );
        assert_eq!(find(&root.join("loc"), Some(&bin)).len(), 1);
        // macOS: Contents/MacOS and Contents/Resources.
        let macos = root.join("mac/Contents/MacOS");
        std::fs::create_dir_all(&macos).unwrap();
        make(
            &root
                .join("mac/Contents/Resources")
                .join(INCLUDED_DIR)
                .join("restored-content"),
            "restored-content",
            "1",
        );
        assert_eq!(find(&root.join("loc"), Some(&macos)).len(), 1);
        // Only the included id is offered: another mod beside it is not, and a folder holding
        // only such mods is not "the included folder".
        let other = root.join("other");
        make(
            &other.join(INCLUDED_DIR).join("sample-nightfall-spells"),
            "sample-nightfall-spells",
            "1",
        );
        // (A development tree further up, such as this repository's own assets/mods, may still
        // be found: only the other mod's folder must not be offered.)
        assert!(find(&root.join("loc"), Some(&other))
            .iter()
            .all(|i| !i.path.starts_with(&other)));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn add_copies_the_folder_registers_it_off_and_touches_nothing_else_in_mods() {
        let root = scratch("add");
        let from = root.join("inc");
        make(&from.join("restored-content"), "restored-content", "0.1.0");
        let item = list(&from).remove(0);
        // A mod of the player's own sits in mods/ already.
        let own = root.join("install").join(MODS_DIR).join("mine");
        make(&own, "mine", "9");
        let install = root.join("install");
        assert_eq!(state(&install, &item), State::NotAdded);
        let said = add(&install, &item).unwrap();
        assert!(said.contains("switched off"), "{said}");
        assert!(install.join("mods/restored-content/sfmod.json").is_file());
        assert!(install.join("mods/restored-content/script/a.lua").is_file());
        assert_eq!(std::fs::read(own.join("script/a.lua")).unwrap(), b"9");
        let rows = Library::load(&install).rows;
        let row = rows.iter().find(|r| r.id == "restored-content").unwrap();
        assert!(row.listed && !row.enabled);
        assert!(matches!(state(&install, &item), State::Added { .. }));
        assert!(!install.join("mods/restored-content.adding").exists());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_newer_included_version_updates_in_place_and_keeps_the_switch_and_the_place() {
        let root = scratch("update");
        let install = root.join("install");
        // Another mod listed first, the included one second and switched on.
        make(&install.join("mods/mine"), "mine", "1");
        mods::register(&install, "mine", &install.join("mods/mine")).unwrap();
        let old = root.join("old");
        make(&old.join("restored-content"), "restored-content", "0.1.0");
        let first = list(&old).remove(0);
        add(&install, &first).unwrap();
        let mut lib = Library::load(&install);
        let at = lib
            .rows
            .iter()
            .position(|r| r.id == "restored-content")
            .unwrap();
        lib.set_enabled(at, true);
        lib.save().unwrap();
        // A hand-edit the update replaces (the folder is the program's copy).
        std::fs::write(install.join("mods/restored-content/script/a.lua"), "edited").unwrap();

        let new = root.join("new");
        make(&new.join("restored-content"), "restored-content", "0.2.0");
        let item = list(&new).remove(0);
        assert_eq!(
            state(&install, &item),
            State::Newer {
                installed: "0.1.0".to_string()
            }
        );
        let said = add(&install, &item).unwrap();
        assert!(said.contains("updated"), "{said}");
        assert_eq!(
            std::fs::read(install.join("mods/restored-content/script/a.lua")).unwrap(),
            b"0.2.0"
        );
        let rows = Library::load(&install).rows;
        assert_eq!(rows[1].id, "restored-content", "its place is kept");
        assert!(rows[1].enabled, "its switch is kept");
        assert_eq!(rows[1].version, "0.2.0");
        assert!(
            matches!(state(&install, &item), State::Added { .. }),
            "same version: nothing to do"
        );
        // An older included version never replaces a newer installed one.
        let older = root.join("older");
        make(&older.join("restored-content"), "restored-content", "0.0.5");
        let item = list(&older).remove(0);
        assert!(matches!(state(&install, &item), State::Added { .. }));
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn only_the_included_id_can_be_added() {
        let root = scratch("ids");
        make(&root.join("x"), "other", "1");
        let item = Included {
            id: "other".into(),
            name: String::new(),
            description: String::new(),
            version: "1".into(),
            path: root.join("x"),
        };
        assert!(add(&root.join("install"), &item).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}
