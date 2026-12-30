// SPDX-License-Identifier: GPL-3.0-or-later
//! Where the script editor's files come from.
//!
//! The list draws on three folders. The mod's `script/` tree is editable: a mod's
//! `script/<path>.lua` shadows the base copy of the same relative path (`docs/MODS.md` §4). The
//! install's `script/` tree is the base game and is listed read-only; a base script that the mod
//! overrides is marked as shadowed. Extra folders (the project's own `scripts/`) are editable and
//! listed like the mod's tree.
//!
//! [`Sources::override_base`] makes a base script the mod's own by copying it to the same relative
//! path under the mod. The copy is written atomically, like a save.

use super::buffer::write_atomic;
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path, PathBuf};

/// How deep the scan of a scripts folder goes.
const SCAN_DEPTH: usize = 4;

/// Which folder a script comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Origin {
    /// The mod's folder (or an extra folder): editable.
    Mod,
    /// The install's base scripts: read-only.
    Base,
}

/// One script in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScriptFile {
    pub path: PathBuf,
    pub origin: Origin,
    /// The path under its root, as the list shows it.
    pub label: String,
    /// A base script that the mod overrides: the mod's copy is the one the game runs.
    pub shadowed: bool,
    /// A mod script that shadows a base script of the same relative path: the game runs this copy
    /// in place of the original.
    pub overrides: bool,
}

/// One folder of the script tree.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderGroup {
    /// The folder under its section's root, as the tree shows it; empty for a script at the top.
    pub name: String,
    /// Its scripts, by label.
    pub files: Vec<ScriptFile>,
}

/// One section of the script tree: the mod's editable scripts first, then the game's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TreeSection {
    pub origin: Origin,
    pub folders: Vec<FolderGroup>,
}

impl TreeSection {
    /// How many scripts the section holds.
    pub fn len(&self) -> usize {
        self.folders.iter().map(|folder| folder.files.len()).sum()
    }

    /// Whether the section lists nothing (the game's tree can be absent on a packed install).
    pub fn is_empty(&self) -> bool {
        self.folders.iter().all(|folder| folder.files.is_empty())
    }
}

/// The folders the list is built from. Each `script/` root is optional.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Sources {
    /// The mod's `script/` folder.
    pub mod_root: Option<PathBuf>,
    /// The install's `script/` folder.
    pub base_root: Option<PathBuf>,
    /// Other editable folders, such as the project's `scripts/`.
    pub extra: Vec<PathBuf>,
    /// The install's official Lua text, `<install>/resources/scripts` from the setup else
    /// `<install>/modding/Original Scripts` (both hold `script\` and `object\`;
    /// `install::lua_text_root`). A script opened from here is read-only like a base script.
    pub official_root: Option<PathBuf>,
    /// The install folder itself. Any file under it that is not in an editable root is read-only,
    /// even outside the script folders (the install is never written).
    pub install_root: Option<PathBuf>,
}

impl Sources {
    /// The editable roots: the mod's folder first, then the extra folders.
    fn editable_roots(&self) -> Vec<&Path> {
        self.mod_root
            .iter()
            .map(PathBuf::as_path)
            .chain(self.extra.iter().map(PathBuf::as_path))
            .collect()
    }

    /// The read-only install roots: the base `script/` folder, then the official Lua text.
    fn read_only_roots(&self) -> Vec<&Path> {
        self.base_root
            .iter()
            .chain(self.official_root.iter())
            .map(PathBuf::as_path)
            .collect()
    }

    /// Every script in the list: the editable ones sorted by label, then the base ones sorted by
    /// label. A base script with the same relative path as an editable one is marked shadowed, and
    /// the editable copy is marked as the override.
    pub fn list(&self) -> Vec<ScriptFile> {
        let roots = self.editable_roots();
        let mut mine: Vec<PathBuf> = roots.iter().flat_map(|r| lua_files(r)).collect();
        mine.sort();
        mine.dedup();
        let mut editable: Vec<ScriptFile> = mine
            .into_iter()
            .map(|path| {
                let label = roots
                    .iter()
                    .find_map(|r| relative_label(r, &path))
                    .unwrap_or_else(|| file_name_of(&path));
                ScriptFile {
                    path,
                    origin: Origin::Mod,
                    label,
                    shadowed: false,
                    overrides: false,
                }
            })
            .collect();
        editable.sort_by(|a, b| a.label.cmp(&b.label));

        let mut base: Vec<ScriptFile> = Vec::new();
        if let Some(root) = &self.base_root {
            for path in lua_files(root) {
                let label = relative_label(root, &path).unwrap_or_else(|| file_name_of(&path));
                base.push(ScriptFile {
                    path,
                    origin: Origin::Base,
                    label,
                    shadowed: false,
                    overrides: false,
                });
            }
        }
        // The install's official Lua text (`<install>/modding/Original Scripts`) is base game
        // too, and on a player's install it is the readable copy: the shipped scripts live
        // compiled inside the archives (`pak/`, or a packed install's `base.ofpak`), and the
        // loose `script/` folder holds only a handful of files. A path the install also keeps
        // loose keeps that copy (the one that is actually shipped); a mod's copy shadows either.
        if let Some(root) = &self.official_root {
            for path in lua_files(root) {
                // The tree mirrors the modding kit's (`script\` and `object\`): a `script\` file's
                // label is the path the mod copies it to (`p63\n2865.lua`), an `object\` file's
                // keeps its folder.
                let raw = relative_label(root, &path).unwrap_or_else(|| file_name_of(&path));
                let label = match raw.split_once(['\\', '/']) {
                    Some((first, rest)) if first.eq_ignore_ascii_case("script") => rest.to_string(),
                    _ => raw,
                };
                if base.iter().any(|file| file.label == label) {
                    continue;
                }
                base.push(ScriptFile {
                    path,
                    origin: Origin::Base,
                    label,
                    shadowed: false,
                    overrides: false,
                });
            }
        }
        base.sort_by(|a, b| a.label.cmp(&b.label));

        // The override relation is one relative path: the mod's copy shadows the game's. Compared
        // the way the platform compares paths (case-insensitively on Windows).
        let mod_labels = labels(&editable);
        let base_labels = labels(&base);
        for file in &mut editable {
            file.overrides = base_labels.contains(&comparable_label(&file.label));
        }
        for file in &mut base {
            file.shadowed = mod_labels.contains(&comparable_label(&file.label));
        }

        editable.extend(base);
        editable
    }

    /// The list as the tree draws it: the mod's scripts first, the game's below, each grouped by
    /// its folder. Both sections are present; one can be empty (no mod folder yet, or a packed
    /// install that keeps its scripts in an archive).
    pub fn tree(&self) -> Vec<TreeSection> {
        tree_of(&self.list())
    }

    /// Whether `path` is an editable script or an install script. A path under the install folder
    /// (or under one of its script roots) is an install script unless an editable root holds it. A
    /// path outside the install counts as editable, so opening a file from elsewhere never locks it.
    pub fn origin_of(&self, path: &Path) -> Origin {
        let in_install = self.read_only_roots().iter().any(|b| under(path, b))
            || self.install_root.as_ref().is_some_and(|i| under(path, i));
        let in_mine = self.editable_roots().iter().any(|r| under(path, r));
        if in_install && !in_mine {
            Origin::Base
        } else {
            Origin::Mod
        }
    }

    /// Make the install script `base_file` the mod's own: copy it to the same relative path under
    /// the mod's `script/` folder. The relative path is taken under whichever install root holds
    /// the file. An existing mod copy is kept as it is. Returns the mod's path.
    pub fn override_base(&self, base_file: &Path) -> Result<PathBuf, String> {
        let target = self.mod_copy_path(base_file)?;
        if crate::staged::is_file(&target) {
            return Ok(target);
        }
        let Some(parent) = target.parent() else {
            return Err("This script path cannot be overridden".to_string());
        };
        fs::create_dir_all(parent).map_err(|e| e.to_string())?;
        let bytes = fs::read(base_file).map_err(|e| e.to_string())?;
        write_atomic(&target, &bytes).map_err(|e| e.to_string())?;
        Ok(target)
    }

    /// Where the mod's copy of an install script goes, without writing it: the same relative path
    /// under the mod's `script/` folder. `Err` when there is no mod folder or the file is not in
    /// one of the install's script folders.
    pub fn mod_copy_path(&self, base_file: &Path) -> Result<PathBuf, String> {
        let Some(mod_root) = &self.mod_root else {
            return Err("Choose a project with a mod folder first".to_string());
        };
        let (root, rel) = self
            .read_only_roots()
            .into_iter()
            .find_map(|b| strip_under(base_file, b).map(|rel| (b, rel)))
            .ok_or_else(|| {
                "Only a script in the install's script folders can be overridden in the mod"
                    .to_string()
            })?;
        // The official text mirrors the modding kit (`script\` and `object\`): a `script\` file
        // goes to the same path under the mod's `script/` folder, as its list label says.
        let rel = if self.official_root.as_deref() == Some(root) {
            official_mod_path(&rel)
        } else {
            rel
        };
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            return Err("This script path cannot be overridden".to_string());
        }
        Ok(mod_root.join(rel))
    }
}

/// The mod-relative path of a file in the official text tree: a leading `script` folder is the
/// mod's `script/` folder itself and is dropped; an `object\` file keeps its folder.
fn official_mod_path(rel: &Path) -> PathBuf {
    let mut parts = rel.components();
    match parts.next() {
        Some(first) if first.as_os_str().eq_ignore_ascii_case("script") => parts.collect(),
        _ => rel.to_path_buf(),
    }
}

/// Whether `path` lies under `root`, see [`strip_under`].
pub fn under(path: &Path, root: &Path) -> bool {
    strip_under(path, root).is_some()
}

/// `path` relative to `root` when it lies under it. The comparison is per component, and on
/// Windows it ignores case, so a path typed as `d:\...` is under `D:\...`. Elsewhere it is exact.
pub fn strip_under(path: &Path, root: &Path) -> Option<PathBuf> {
    let mut rest = path.components();
    for want in root.components() {
        let got = rest.next()?;
        if !same_component(got, want) {
            return None;
        }
    }
    Some(rest.collect())
}

/// Whether two path components name the same thing on this platform.
fn same_component(a: Component<'_>, b: Component<'_>) -> bool {
    let (a, b) = (a.as_os_str(), b.as_os_str());
    if cfg!(windows) {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}

/// The `.lua` files under `root`, sorted, each folder scanned to a fixed depth. A missing folder
/// has none. A file the editor created but has not written yet (an override waiting for Save) is
/// listed too, so the tree shows the mod's copy the moment it exists.
pub fn lua_files(root: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    collect(root, 0, &mut out);
    for path in crate::staged::pending_paths() {
        let known = out.iter().any(|other| same_path(other, &path));
        if !known && under(&path, root) && is_lua(&path) && crate::staged::is_file(&path) {
            out.push(path);
        }
    }
    out.sort();
    out.dedup();
    out
}

/// Whether `path` names a Lua script.
fn is_lua(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case("lua"))
}

/// Whether two paths name the same file on this platform (case-insensitively on Windows).
fn same_path(a: &Path, b: &Path) -> bool {
    if cfg!(windows) {
        a.to_string_lossy()
            .eq_ignore_ascii_case(&b.to_string_lossy())
    } else {
        a == b
    }
}

fn collect(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            if depth < SCAN_DEPTH {
                collect(&path, depth + 1, out);
            }
        } else if path
            .extension()
            .is_some_and(|e| e.eq_ignore_ascii_case("lua"))
        {
            out.push(path);
        }
    }
}

/// `path` relative to `root`, with the platform's separators, when it lies under `root`.
fn relative_label(root: &Path, path: &Path) -> Option<String> {
    path.strip_prefix(root)
        .ok()
        .map(|rel| rel.display().to_string())
}

fn file_name_of(path: &Path) -> String {
    path.file_name()
        .map_or_else(String::new, |n| n.to_string_lossy().into_owned())
}

/// The label up to its last folder and the file's own name (`gds\Quest.lua` -> `gds`, `Quest.lua`);
/// a script at the top is in the empty folder.
fn split_label(label: &str) -> (String, String) {
    match label.rsplit_once(['\\', '/']) {
        Some((folder, name)) => (folder.to_string(), name.to_string()),
        None => (String::new(), label.to_string()),
    }
}

/// A label as the platform compares paths.
fn comparable_label(label: &str) -> String {
    if cfg!(windows) {
        label.to_lowercase()
    } else {
        label.to_string()
    }
}

/// The labels of a list, as the platform compares them.
fn labels(files: &[ScriptFile]) -> std::collections::BTreeSet<String> {
    files
        .iter()
        .map(|file| comparable_label(&file.label))
        .collect()
}

/// Group a list into the tree's two sections, the mod's first, each by folder. The sections keep
/// their folders sorted by name (a script at the top lists first) and files by label.
pub fn tree_of(files: &[ScriptFile]) -> Vec<TreeSection> {
    [Origin::Mod, Origin::Base]
        .into_iter()
        .map(|origin| {
            let mut folders: BTreeMap<String, Vec<ScriptFile>> = BTreeMap::new();
            for file in files.iter().filter(|file| file.origin == origin) {
                let (folder, _) = split_label(&file.label);
                folders.entry(folder).or_default().push(file.clone());
            }
            TreeSection {
                origin,
                folders: folders
                    .into_iter()
                    .map(|(name, mut files)| {
                        files.sort_by(|a, b| a.label.cmp(&b.label));
                        FolderGroup { name, files }
                    })
                    .collect(),
            }
        })
        .collect()
}

/// One row the script tree draws, resolved by index: it borrows the tree's file, never a copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TreeRow<'a> {
    /// A section's heading with how many scripts it holds.
    Heading { origin: Origin, count: usize },
    /// A section with nothing in it: the hint to show.
    Empty { origin: Origin },
    /// A folder's row: its name, how many scripts the filter leaves and whether it is open.
    Folder {
        origin: Origin,
        name: &'a str,
        matching: usize,
        open: bool,
    },
    /// One script.
    File {
        origin: Origin,
        file: &'a ScriptFile,
    },
}

/// A script tree counted once and drawn by index (EDAUD-43).
///
/// The tree is borrowed, never cloned, and only the rows on screen are resolved (`ScrollArea::
/// show_rows` asks for a range): a list of the install's ten thousand scripts costs its folders'
/// counts, not ten thousand file copies, every frame. A folder is open by default for the mod's
/// tree, and for the game's when a filter is typed or the mod overrides one of its scripts; a
/// click's choice ([`ScriptEditState`](crate::script::view::ScriptEditState) keeps them) wins.
pub struct TreeRows<'a> {
    tree: &'a [TreeSection],
    /// The filter, lower case.
    filter: String,
    /// The folders the user opened or closed against the default: origin, name, open.
    toggles: &'a [(Origin, String, bool)],
    /// Every folder the filter leaves, in tree order: section, folder, matching files.
    folders: Vec<(usize, usize, usize)>,
}

impl<'a> TreeRows<'a> {
    /// Count the rows of `tree` under `filter`, with the user's open/closed choices.
    pub fn new(
        tree: &'a [TreeSection],
        filter: &str,
        toggles: &'a [(Origin, String, bool)],
    ) -> Self {
        let filter = filter.trim().to_ascii_lowercase();
        let mut folders = Vec::new();
        for (section_at, section) in tree.iter().enumerate() {
            for (folder_at, folder) in section.folders.iter().enumerate() {
                let matching = folder
                    .files
                    .iter()
                    .filter(|file| matches_filter(&file.label, &filter))
                    .count();
                if matching > 0 {
                    folders.push((section_at, folder_at, matching));
                }
            }
        }
        Self {
            tree,
            filter,
            toggles,
            folders,
        }
    }

    /// The filter the rows were counted with, lower case.
    pub fn filter(&self) -> &str {
        &self.filter
    }

    /// Whether a folder draws open: the user's choice, else the default rule.
    fn open(&self, origin: Origin, folder: &FolderGroup) -> bool {
        if let Some((_, _, open)) = self
            .toggles
            .iter()
            .rev()
            .find(|(at, name, _)| *at == origin && name == &folder.name)
        {
            return *open;
        }
        match origin {
            Origin::Mod => true,
            Origin::Base => {
                !self.filter.is_empty() || folder.files.iter().any(|file| file.shadowed)
            }
        }
    }

    /// How many rows the tree draws: a heading per section, a hint for an empty one, a row
    /// per folder the filter leaves (its header when it has a name) and its files when open.
    pub fn total(&self) -> usize {
        let mut total = self.tree.len();
        total += self
            .tree
            .iter()
            .filter(|section| section.is_empty())
            .count();
        for (section_at, folder_at, matching) in &self.folders {
            let Some(section) = self.tree.get(*section_at) else {
                continue;
            };
            let Some(folder) = section.folders.get(*folder_at) else {
                continue;
            };
            if !folder.name.is_empty() {
                total += 1;
            }
            if self.open(section.origin, folder) {
                total += matching;
            }
        }
        total
    }

    /// The row at `index`, or `None` past the end.
    pub fn row(&self, index: usize) -> Option<TreeRow<'a>> {
        let mut at = 0usize;
        for (section_at, section) in self.tree.iter().enumerate() {
            if at == index {
                return Some(TreeRow::Heading {
                    origin: section.origin,
                    count: section.len(),
                });
            }
            at += 1;
            // The hint of an empty section: the view draws it after the heading.
            let empty = section.is_empty();
            if empty {
                if at == index {
                    return Some(TreeRow::Empty {
                        origin: section.origin,
                    });
                }
                at += 1;
            }
            for (folder_at, matching) in self
                .folders
                .iter()
                .filter(|(s, _, _)| *s == section_at)
                .map(|(_, f, m)| (*f, *m))
            {
                let folder = section.folders.get(folder_at)?;
                let open = self.open(section.origin, folder);
                if !folder.name.is_empty() {
                    if at == index {
                        return Some(TreeRow::Folder {
                            origin: section.origin,
                            name: &folder.name,
                            matching,
                            open,
                        });
                    }
                    at += 1;
                }
                if open {
                    for file in folder
                        .files
                        .iter()
                        .filter(|file| matches_filter(&file.label, &self.filter))
                    {
                        if at == index {
                            return Some(TreeRow::File {
                                origin: section.origin,
                                file,
                            });
                        }
                        at += 1;
                    }
                }
            }
        }
        None
    }
}

/// Whether a label matches a lower-case filter; an empty filter leaves everything.
fn matches_filter(label: &str, filter: &str) -> bool {
    if filter.is_empty() {
        return true;
    }
    // The shared rule (EDAUD-15): every word, any order, case-insensitive.
    crate::ui::widgets::search_matches(filter, label)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A fresh folder under the temp dir, named for the test.
    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("oc-script-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// EDAUD-43: the tree is drawn by index, so a folded game section costs its headings, and a
    /// filter or an opened folder resolves exactly the rows the tree would draw.
    #[test]
    fn the_tree_rows_count_only_what_is_open_and_resolve_by_index() {
        let file = |label: &str, origin, shadowed| ScriptFile {
            path: PathBuf::from(format!(
                "{}/{}",
                if origin == Origin::Mod { "mod" } else { "base" },
                label
            )),
            origin,
            label: label.to_string(),
            shadowed,
            overrides: false,
        };
        // The mod has two scripts in one folder; the game has three in two folders.
        let tree = tree_of(&[
            file("p1/mine.lua", Origin::Mod, false),
            file("p1/other.lua", Origin::Mod, false),
            file("p1/a.lua", Origin::Base, true),
            file("p1/b.lua", Origin::Base, false),
            file("p2/c.lua", Origin::Base, false),
        ]);
        // Folded: the mod's folder open, the game's two folders closed (p1 is shadowed, so open).
        let rows = TreeRows::new(&tree, "", &[]);
        let all: Vec<TreeRow<'_>> = (0..rows.total()).filter_map(|i| rows.row(i)).collect();
        assert_eq!(all.len(), rows.total());
        assert!(matches!(
            all[0],
            TreeRow::Heading {
                origin: Origin::Mod,
                count: 2
            }
        ));
        assert!(matches!(
            all[1],
            TreeRow::Folder {
                name: "p1",
                matching: 2,
                open: true,
                ..
            }
        ));
        assert!(matches!(all[2], TreeRow::File { file, .. } if file.label == "p1/mine.lua"));
        assert!(matches!(all[3], TreeRow::File { file, .. } if file.label == "p1/other.lua"));
        assert!(matches!(
            all[4],
            TreeRow::Heading {
                origin: Origin::Base,
                count: 3
            }
        ));
        assert!(matches!(
            all[5],
            TreeRow::Folder {
                name: "p1",
                matching: 2,
                open: true,
                ..
            }
        ));
        assert!(matches!(all[6], TreeRow::File { file, .. } if file.label == "p1/a.lua"));
        assert!(matches!(
            all[8],
            TreeRow::Folder {
                name: "p2",
                matching: 1,
                open: false,
                ..
            }
        ));
        assert_eq!(
            rows.total(),
            9,
            "two headings, three folder headers, four files"
        );
        assert!(rows.row(9).is_none());

        // A click closes the mod's folder, and a filter opens every folder with a hit.
        let toggles = vec![(Origin::Mod, "p1".to_string(), false)];
        let rows = TreeRows::new(&tree, "", &toggles);
        assert_eq!(rows.total(), 7, "two files hidden");
        let filtered = TreeRows::new(&tree, "B.LUA", &toggles);
        let labels: Vec<String> = (0..filtered.total())
            .filter_map(|i| filtered.row(i))
            .filter_map(|row| match row {
                TreeRow::File { file, .. } => Some(file.label.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(labels, ["p1/b.lua"], "the game's folder opens for a filter");
    }

    #[test]
    fn scripts_are_listed_recursively_and_sorted() {
        let dir = scratch("list");
        fs::create_dir_all(dir.join("sub")).unwrap();
        fs::write(dir.join("b.lua"), "x").unwrap();
        fs::write(dir.join("a.LUA"), "x").unwrap();
        fs::write(dir.join("sub").join("c.lua"), "x").unwrap();
        fs::write(dir.join("notes.txt"), "x").unwrap();
        let names: Vec<String> = lua_files(&dir)
            .iter()
            .filter_map(|p| p.file_name().map(|n| n.to_string_lossy().into_owned()))
            .collect();
        assert_eq!(names, vec!["a.LUA", "b.lua", "c.lua"]);
        assert!(lua_files(&dir.join("missing")).is_empty());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_mod_tree_comes_first_then_the_install_and_shadowing_is_marked() {
        let dir = scratch("sources");
        let mod_script = dir.join("mod").join("script");
        let base_script = dir.join("install").join("script");
        fs::create_dir_all(mod_script.join("sub")).unwrap();
        fs::create_dir_all(&base_script).unwrap();
        fs::write(mod_script.join("mine.lua"), "m").unwrap();
        fs::write(mod_script.join("sub").join("own.lua"), "m").unwrap();
        fs::write(mod_script.join("a.lua"), "m").unwrap();
        fs::write(base_script.join("a.lua"), "b").unwrap();
        fs::write(base_script.join("zeta.lua"), "b").unwrap();

        let sources = Sources {
            mod_root: Some(mod_script.clone()),
            base_root: Some(base_script.clone()),
            extra: Vec::new(),
            official_root: None,
            install_root: None,
        };
        let files = sources.list();
        let shape: Vec<(String, Origin, bool, bool)> = files
            .iter()
            .map(|f| (f.label.clone(), f.origin, f.shadowed, f.overrides))
            .collect();
        assert_eq!(
            shape,
            vec![
                ("a.lua".to_string(), Origin::Mod, false, true),
                ("mine.lua".to_string(), Origin::Mod, false, false),
                (
                    Path::new("sub").join("own.lua").display().to_string(),
                    Origin::Mod,
                    false,
                    false
                ),
                ("a.lua".to_string(), Origin::Base, true, false),
                ("zeta.lua".to_string(), Origin::Base, false, false),
            ]
        );
        assert_eq!(
            sources.origin_of(&base_script.join("zeta.lua")),
            Origin::Base
        );
        assert_eq!(sources.origin_of(&mod_script.join("mine.lua")), Origin::Mod);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_tree_lists_the_mod_first_and_marks_each_side_of_an_override() {
        let dir = scratch("tree");
        let mod_script = dir.join("mod").join("script");
        let base_script = dir.join("install").join("script");
        fs::create_dir_all(mod_script.join("gds")).unwrap();
        fs::create_dir_all(base_script.join("gds")).unwrap();
        fs::create_dir_all(base_script.join("p1")).unwrap();
        fs::write(mod_script.join("mine.lua"), "m").unwrap();
        fs::write(mod_script.join("gds").join("Quest.lua"), "m").unwrap();
        fs::write(base_script.join("gds").join("Quest.lua"), "b").unwrap();
        fs::write(base_script.join("gds").join("Other.lua"), "b").unwrap();
        fs::write(base_script.join("p1").join("n1.lua"), "b").unwrap();
        let sources = Sources {
            mod_root: Some(mod_script),
            base_root: Some(base_script),
            extra: Vec::new(),
            official_root: None,
            install_root: None,
        };

        let tree = sources.tree();
        let origins: Vec<Origin> = tree.iter().map(|section| section.origin).collect();
        assert_eq!(origins, [Origin::Mod, Origin::Base], "the mod comes first");
        let shape = |section: &TreeSection| -> Vec<(String, Vec<String>)> {
            section
                .folders
                .iter()
                .map(|folder| {
                    (
                        folder.name.clone(),
                        folder.files.iter().map(|file| file.label.clone()).collect(),
                    )
                })
                .collect()
        };
        let mod_folders = shape(tree.first().expect("a mod section"));
        let base_folders = shape(tree.get(1).expect("a game section"));
        let gds = Path::new("gds").display().to_string();
        assert_eq!(
            mod_folders,
            vec![
                ("".to_string(), vec!["mine.lua".to_string()]),
                (
                    gds.clone(),
                    vec![Path::new("gds").join("Quest.lua").display().to_string()]
                ),
            ]
        );
        assert_eq!(
            base_folders,
            vec![
                (
                    gds.clone(),
                    vec![
                        Path::new("gds").join("Other.lua").display().to_string(),
                        Path::new("gds").join("Quest.lua").display().to_string(),
                    ]
                ),
                (
                    Path::new("p1").display().to_string(),
                    vec![Path::new("p1").join("n1.lua").display().to_string()],
                ),
            ]
        );
        // Both rows of the pair say which side of the override they are.
        let files = sources.list();
        let mod_quest = files
            .iter()
            .find(|file| file.origin == Origin::Mod && file.label.ends_with("Quest.lua"))
            .expect("the mod's copy");
        assert!(mod_quest.overrides, "the mod copy overrides the game's");
        let base_quest = files
            .iter()
            .find(|file| file.origin == Origin::Base && file.label.ends_with("Quest.lua"))
            .expect("the game's copy");
        assert!(base_quest.shadowed, "the game's copy is overridden");
        let base_other = files
            .iter()
            .find(|file| file.label.ends_with("Other.lua"))
            .expect("a game script nobody overrides");
        assert!(!base_other.shadowed && !base_other.overrides);
        assert_eq!(tree.first().map(TreeSection::len), Some(2));
        assert_eq!(tree.get(1).map(TreeSection::len), Some(3));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_override_waiting_for_save_is_already_the_mods_copy() {
        // The project's Save holds the copy (UX-07), so the tree must read through the same
        // staging every other reader uses: the override shows the moment the first key makes it.
        let dir = scratch("staged-override");
        let mod_dir = dir.join("mod");
        let mod_script = mod_dir.join("script");
        let base_script = dir.join("install").join("script");
        fs::create_dir_all(&mod_script).unwrap();
        fs::create_dir_all(base_script.join("gds")).unwrap();
        let base = base_script.join("gds").join("Quest.lua");
        fs::write(&base, "print('base')\n").unwrap();
        let sources = Sources {
            mod_root: Some(mod_script.clone()),
            base_root: Some(base_script),
            extra: Vec::new(),
            official_root: None,
            install_root: None,
        };
        crate::staged::set_root(Some(mod_dir));
        let target = sources.override_base(&base).expect("the mod's copy");
        assert!(!target.is_file(), "nothing reaches the disk before Save");
        let listed = sources.list();
        let copy = listed
            .iter()
            .find(|file| file.path == target)
            .expect("the copy is listed");
        assert_eq!(copy.origin, Origin::Mod);
        assert!(copy.overrides, "it is the override");
        let original = listed
            .iter()
            .find(|file| file.path == base)
            .expect("the original is listed");
        assert_eq!(original.origin, Origin::Base);
        assert!(original.shadowed, "the copy shadows it");
        crate::staged::set_root(None);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_mod_copy_path_is_named_without_writing_it() {
        let dir = scratch("copy-path");
        let mod_script = dir.join("mod").join("script");
        let base_script = dir.join("install").join("script");
        fs::create_dir_all(&mod_script).unwrap();
        fs::create_dir_all(base_script.join("gds")).unwrap();
        let base = base_script.join("gds").join("Quest.lua");
        fs::write(&base, "x = 1\n").unwrap();
        let sources = Sources {
            mod_root: Some(mod_script.clone()),
            base_root: Some(base_script),
            extra: Vec::new(),
            official_root: None,
            install_root: None,
        };
        let target = sources.mod_copy_path(&base).expect("a target");
        assert_eq!(target, mod_script.join("gds").join("Quest.lua"));
        assert!(!target.is_file(), "naming the copy writes nothing");
        // A file outside the install's script folders has no copy to name.
        assert!(sources.mod_copy_path(&dir.join("elsewhere.lua")).is_err());
        let no_mod = Sources {
            mod_root: None,
            ..sources
        };
        assert!(no_mod.mod_copy_path(&base).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn overriding_copies_the_base_script_into_the_mod_and_keeps_an_existing_copy() {
        let dir = scratch("override");
        let mod_script = dir.join("mod").join("script");
        let base_script = dir.join("install").join("script");
        fs::create_dir_all(base_script.join("gds")).unwrap();
        fs::create_dir_all(&mod_script).unwrap();
        let base_file = base_script.join("gds").join("Patch.lua");
        fs::write(&base_file, "print('base')\n").unwrap();
        let sources = Sources {
            mod_root: Some(mod_script.clone()),
            base_root: Some(base_script.clone()),
            extra: Vec::new(),
            official_root: None,
            install_root: None,
        };

        let target = sources.override_base(&base_file).unwrap();
        assert_eq!(target, mod_script.join("gds").join("Patch.lua"));
        assert_eq!(fs::read_to_string(&target).unwrap(), "print('base')\n");

        // A second override keeps the mod's copy, even when the base changed since.
        fs::write(&target, "print('mine')\n").unwrap();
        assert_eq!(sources.override_base(&base_file).unwrap(), target);
        assert_eq!(fs::read_to_string(&target).unwrap(), "print('mine')\n");

        // The base file is never touched, and a file outside the install is refused.
        assert_eq!(fs::read_to_string(&base_file).unwrap(), "print('base')\n");
        assert!(sources.override_base(&dir.join("elsewhere.lua")).is_err());
        let no_mod = Sources {
            mod_root: None,
            ..sources.clone()
        };
        assert!(no_mod.override_base(&base_file).is_err());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_script_in_the_official_text_is_read_only_and_overrides_to_the_mod() {
        let dir = scratch("official");
        let mod_script = dir.join("mod").join("script");
        let official = dir
            .join("install")
            .join("modding")
            .join("Original Scripts")
            .join("script");
        fs::create_dir_all(&mod_script).unwrap();
        fs::create_dir_all(official.join("gds")).unwrap();
        let official_file = official.join("gds").join("Quest.lua");
        fs::write(&official_file, "print('official')\n").unwrap();
        let sources = Sources {
            mod_root: Some(mod_script.clone()),
            base_root: None,
            extra: Vec::new(),
            official_root: Some(official.clone()),
            install_root: Some(dir.join("install")),
        };

        assert_eq!(sources.origin_of(&official_file), Origin::Base);
        // A mod's own script with the same relative path stays editable.
        let mine = mod_script.join("gds").join("Quest.lua");
        fs::create_dir_all(mine.parent().unwrap()).unwrap();
        fs::write(&mine, "print('mine')\n").unwrap();
        assert_eq!(sources.origin_of(&mine), Origin::Mod);

        let target = sources.override_base(&official_file).unwrap();
        assert_eq!(target, mine);
        assert_eq!(fs::read_to_string(&target).unwrap(), "print('mine')\n");
        fs::remove_file(&target).unwrap();
        assert_eq!(sources.override_base(&official_file).unwrap(), target);
        assert_eq!(fs::read_to_string(&target).unwrap(), "print('official')\n");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_path_typed_in_another_case_is_the_same_folder_on_windows() {
        let install = scratch("case").join("install");
        let file = install
            .join("modding")
            .join("Original Scripts")
            .join("Notes.lua");
        let typed = PathBuf::from(file.to_string_lossy().to_uppercase());
        let sources = Sources {
            install_root: Some(install.clone()),
            ..Sources::default()
        };
        // On Windows `D:\` and `d:\` are one folder; elsewhere a different case is a different path.
        let same = cfg!(windows);
        assert_eq!(under(&typed, &install), same);
        assert_eq!(
            sources.origin_of(&typed),
            if same { Origin::Base } else { Origin::Mod }
        );
        // The component split is the same whatever the case of the typed root.
        let rel = strip_under(&typed, &install);
        assert_eq!(rel.is_some(), same);
        if same {
            assert_eq!(
                rel,
                Some(
                    PathBuf::from("MODDING")
                        .join("ORIGINAL SCRIPTS")
                        .join("NOTES.LUA")
                )
            );
        }
        // A sibling that only shares a prefix is not under the install.
        let sibling = PathBuf::from(format!("{}2", install.display())).join("x.lua");
        assert!(!under(&sibling, &install));
        let _ = fs::remove_dir_all(install.parent().unwrap_or(&install));
    }

    #[test]
    fn any_file_under_the_install_is_read_only_but_the_mod_stays_editable() {
        let dir = scratch("install-wide");
        let install = dir.join("install");
        let mod_script = install.join("mods").join("mine").join("script");
        let official = install
            .join("modding")
            .join("Original Scripts")
            .join("script");
        fs::create_dir_all(&mod_script).unwrap();
        fs::create_dir_all(official.join("gds")).unwrap();
        // A file under the install but outside every script folder.
        let loose = install
            .join("modding")
            .join("Original Scripts")
            .join("Notes.lua");
        fs::write(&loose, "print('loose')\n").unwrap();
        let mine = mod_script.join("own.lua");
        fs::write(&mine, "print('mine')\n").unwrap();
        let sources = Sources {
            mod_root: Some(mod_script.clone()),
            base_root: None,
            extra: Vec::new(),
            official_root: Some(official.clone()),
            install_root: Some(install.clone()),
        };

        assert_eq!(sources.origin_of(&loose), Origin::Base);
        // The mod sits inside the install; its own files still win and stay editable.
        assert_eq!(sources.origin_of(&mine), Origin::Mod);
        // Outside the install, nothing is locked.
        assert_eq!(sources.origin_of(&dir.join("elsewhere.lua")), Origin::Mod);
        // A loose install file has no script folder to override into.
        assert!(sources.override_base(&loose).is_err());
        assert_eq!(fs::read_to_string(&loose).unwrap(), "print('loose')\n");
        let _ = fs::remove_dir_all(&dir);
    }
}
