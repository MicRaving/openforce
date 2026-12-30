// SPDX-License-Identifier: GPL-3.0-or-later
//! What an installation offers as mods: `mods.json` merged with the `mods/` folder, **one source
//! per mod id**.
//!
//! # Why the merge
//!
//! The load list ([`crate::loadorder`]) is the player's switch and order, but it is not the only
//! place a mod can be: the editor keeps an editable copy in `<install>\mods\<name>\` and publishes
//! the playable one as `<install>\mods\<id>.ofpak`, a Workshop import lands in `mods/`, and a
//! person drops a folder there by hand. Reading only the list would hide a freshly published
//! package (it is not in the list yet) and would load a stale `.ofpak` beside the folder being
//! edited. So the installation is read as one set:
//!
//! * every sub-folder of `mods/` that holds `sfmod.json` is a mod, and so is every `.ofpak`
//!   that opens (its manifest names it);
//! * a mod that is not in `mods.json` loads **switched on** (the owner's rule: unpacked mods load
//!   automatically); an overhaul or a campaign is the exception, it is played from the menu and is
//!   never a mod of the list ([`crate::variant`]);
//! * a mod id has **exactly one source**: when a folder and a package carry the same id (or two
//!   folders do), only one is mounted - a folder beats a package, a present source beats a
//!   missing one, a listed one beats an unlisted one, and the first in path order breaks a tie.
//!   The others are named in the notes and never mounted. A mod must never load twice.
//!
//! The winner keeps the player's switch: if any listed entry names the id, its `enabled` is the
//! id's, whichever source won.
//!
//! A folder without a manifest is not a mod unless it is a legacy one: a folder of the
//! original's layout is recognised by [`crate::legacy`] and described in memory (MOD-02-50), so
//! an unpacked original mod loads too. It is ignored (noted once per process) when it is nothing
//! the layout recognises. One id has one source: a converted source beats a legacy folder, then
//! the higher version, then the rules above.

use crate::discover::scan_mod_folder;
use crate::loadorder::{LoadEntry, LoadList};
use crate::manifest::{ModKind, ModManifest};
use crate::modfiles::ModFiles;
use crate::MAX_MODS;
use std::path::{Path, PathBuf};

/// One mod the installation offers, after the merge.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct InstalledMod {
    /// The mod's id (its manifest's; the list's for an engine-style folder).
    pub id: String,
    /// The one source that mounts: a folder or an `.ofpak`.
    pub path: PathBuf,
    /// Whether it loads (the list's switch for the id; on for an unlisted mod, off for an
    /// unlisted overhaul or campaign).
    pub enabled: bool,
    /// Whether `mods.json` names the id.
    pub listed: bool,
    /// Whether the source is an `.ofpak` package.
    pub package: bool,
    /// The manifest, when the source has one (an engine-style folder has none; a legacy folder
    /// gets one synthesised in memory, `manifest.legacy`).
    pub manifest: Option<ModManifest>,
    /// Why the manifest could not be read, when it could not.
    pub problem: Option<String>,
    /// Other sources of the same id that are **not** mounted, in path order.
    pub shadowed: Vec<PathBuf>,
    /// Whether the source is a legacy folder of the original's layout ([`crate::legacy`]): its
    /// manifest was synthesised and nothing of it is converted.
    pub legacy: bool,
}

impl InstalledMod {
    /// The manifest's kind (`Mod` for a source without a manifest).
    pub fn kind(&self) -> ModKind {
        self.manifest.as_ref().map(|m| m.kind).unwrap_or_default()
    }

    /// The display name (`id` without a manifest).
    pub fn name(&self) -> &str {
        self.manifest
            .as_ref()
            .map_or(self.id.as_str(), |m| m.name.as_str())
    }

    /// The version as written (`0` without a manifest).
    pub fn version(&self) -> crate::manifest::ModVersion {
        self.manifest
            .as_ref()
            .map(|m| m.version)
            .unwrap_or_default()
    }
}

/// The merged view of an installation's mods.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Inventory {
    /// The mods, in load order: the listed ids in their list order, then the unlisted ones in
    /// path order. One entry per id.
    pub entries: Vec<InstalledMod>,
    /// What the merge noticed (a shadowed source, an automatically loaded mod, an ignored folder).
    pub notes: Vec<String>,
}

impl Inventory {
    /// Read `mods.json` and the `mods/` folder under `root` and merge them (see the module doc).
    /// `Err` only when the list file itself cannot be read.
    pub fn read(root: &Path) -> Result<Inventory, String> {
        let list = LoadList::load(root)?;
        let mut candidates: Vec<Candidate> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let mut order = 0usize;
        if let Some(list) = &list {
            for entry in &list.entries {
                let path = resolve(root, &entry.path);
                candidates.push(Candidate::read(
                    entry.id.clone(),
                    path,
                    true,
                    entry.enabled,
                    order,
                ));
                order = order.saturating_add(1);
            }
        }
        let found = scan_mod_folder(&root.join("mods"));
        for source in found {
            if candidates.iter().any(|c| c.path == source.path) {
                continue;
            }
            let package = source.package;
            match (&source.manifest, package) {
                (Some(manifest), _) => {
                    // An overhaul or a campaign is played from the menu, never listed as a mod:
                    // an unlisted one is not switched on (its row is the menu's).
                    let enabled = !matches!(manifest.kind, ModKind::Overhaul | ModKind::Campaign);
                    candidates.push(Candidate::read(
                        manifest.id.clone(),
                        source.path,
                        false,
                        enabled,
                        usize::MAX,
                    ));
                }
                (None, false) => {
                    // A folder of the original's layout, with no manifest (MOD-02-50): each mod
                    // it holds is described in memory, and loads like an unlisted mod.
                    let legacy = crate::legacy::detect(&source.path);
                    for note in &legacy.notes {
                        note_once(&mut notes, note);
                    }
                    let found_any = !legacy.mods.is_empty();
                    for m in legacy.mods {
                        let manifest = m.manifest();
                        let enabled =
                            !matches!(manifest.kind, ModKind::Overhaul | ModKind::Campaign);
                        candidates.push(Candidate::legacy(manifest, m.root, enabled, usize::MAX));
                    }
                    if !found_any {
                        note_once(
                            &mut notes,
                            &format!(
                                "{}: no sfmod.json; it is not a mod (ignored)",
                                source.path.display()
                            ),
                        );
                    }
                }
                (None, true) => note_once(
                    &mut notes,
                    &format!(
                        "{}: cannot be read as a mod ({}); ignored",
                        source.path.display(),
                        source.problem.as_deref().unwrap_or("no sfmod.json")
                    ),
                ),
            }
        }
        Ok(Self::merge(candidates, notes))
    }

    /// Merge read candidates into one entry per id (the module doc's rule), carrying the notes
    /// the folder scan already made.
    fn merge(candidates: Vec<Candidate>, mut notes: Vec<String>) -> Inventory {
        let mut groups: std::collections::BTreeMap<String, Vec<Candidate>> =
            std::collections::BTreeMap::new();
        for candidate in candidates {
            groups
                .entry(candidate.id.clone())
                .or_default()
                .push(candidate);
        }
        let mut merged: Vec<(usize, PathBuf, InstalledMod)> = Vec::new();
        for (id, mut group) in groups {
            // Best first: present, then a folder, then a listed entry, then the list position,
            // then the path (a deterministic last word).
            group.sort_by_key(|a| a.rank());
            let winner = match group.first() {
                Some(w) => w.clone(),
                None => continue,
            };
            let shadowed: Vec<PathBuf> = group
                .iter()
                .skip(1)
                .map(|c| c.path.clone())
                .filter(|p| *p != winner.path)
                .collect();
            let listed = group.iter().any(|c| c.listed);
            // The player's switch is the id's, whichever source won.
            let enabled = group
                .iter()
                .filter(|c| c.listed)
                .min_by_key(|c| c.order)
                .map_or(winner.enabled, |c| c.enabled);
            for other in &shadowed {
                notes.push(format!(
                    "mod \"{id}\": {} is not mounted; {} wins",
                    other.display(),
                    winner.path.display()
                ));
            }
            if !listed && enabled {
                notes.push(format!(
                    "mod \"{id}\": {} is in mods/ but not in mods.json; it loads switched on",
                    winner.path.display()
                ));
            }
            let sort_key = group
                .iter()
                .filter(|c| c.listed)
                .map(|c| c.order)
                .min()
                .unwrap_or(usize::MAX);
            merged.push((
                sort_key,
                winner.path.clone(),
                InstalledMod {
                    id,
                    path: winner.path,
                    enabled,
                    listed,
                    package: winner.package,
                    manifest: winner.manifest,
                    problem: winner.problem,
                    shadowed,
                    legacy: winner.legacy,
                },
            ));
        }
        merged.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
        let mut entries: Vec<InstalledMod> = merged.into_iter().map(|(_, _, m)| m).collect();
        if entries.len() > MAX_MODS {
            notes.push(format!(
                "{} mod source(s); only the first {MAX_MODS} are loaded",
                entries.len()
            ));
            entries.truncate(MAX_MODS);
        }
        Inventory { entries, notes }
    }

    /// The entries as a load list for `root`: each path is written **relative to that
    /// root** when it sits under it (MODREPO-01-76), so [`LoadPlan::from_list`] joins the
    /// root exactly once — the double join a relative root used to suffer (a relative
    /// `OPENFORCE_MODS_ROOT` listed mods with no manifest, name or options). A path
    /// outside the root keeps its own spelling (an absolute path is taken as it is). An
    /// overhaul or campaign found in `mods/` is left out unless the list already names it: it is
    /// played from the menu, not loaded as a mod.
    pub fn to_list(&self, root: &Path) -> LoadList {
        LoadList {
            entries: self
                .entries
                .iter()
                .filter(|e| {
                    e.listed
                        || !matches!(
                            e.kind(),
                            crate::manifest::ModKind::Overhaul | crate::manifest::ModKind::Campaign
                        )
                })
                .map(|e| LoadEntry {
                    id: e.id.clone(),
                    path: list_path(root, &e.path),
                    enabled: e.enabled,
                })
                .collect(),
        }
    }

    /// The entry of `id`, if the installation offers it.
    pub fn get(&self, id: &str) -> Option<&InstalledMod> {
        self.entries.iter().find(|e| e.id == id)
    }
}

/// A mod source considered by the merge, before one per id is picked.
#[derive(Clone, Debug)]
struct Candidate {
    id: String,
    path: PathBuf,
    listed: bool,
    enabled: bool,
    order: usize,
    package: bool,
    present: bool,
    manifest: Option<ModManifest>,
    problem: Option<String>,
    /// A folder of the original's layout, described in memory: it ranks after every converted
    /// source of its id (MOD-02-52).
    legacy: bool,
}

impl Candidate {
    fn read(id: String, path: PathBuf, listed: bool, enabled: bool, order: usize) -> Candidate {
        let present = path.exists();
        let package = ModFiles::is_package_path(&path) && path.is_file();
        let (manifest, problem) = match ModFiles::open(&path).and_then(|files| files.manifest()) {
            Ok(manifest) => (manifest, None),
            Err(e) => (None, Some(e)),
        };
        let problem = if manifest.is_none() && !present && problem.is_none() {
            Some(format!("{} is missing", path.display()))
        } else {
            problem
        };
        Candidate {
            id,
            path,
            listed,
            enabled,
            order,
            package,
            present,
            manifest,
            problem,
            legacy: false,
        }
    }

    /// A legacy folder's mod: its manifest was synthesised, it is a present folder.
    fn legacy(manifest: ModManifest, path: PathBuf, enabled: bool, order: usize) -> Candidate {
        Candidate {
            id: manifest.id.clone(),
            path,
            listed: false,
            enabled,
            order,
            package: false,
            present: true,
            manifest: Some(manifest),
            problem: None,
            legacy: true,
        }
    }

    /// The merge's preference key, smallest first: present, converted before legacy, folder
    /// before package, listed before unlisted, the higher version, the list position, the path.
    fn rank(
        &self,
    ) -> (
        bool,
        bool,
        bool,
        bool,
        std::cmp::Reverse<crate::manifest::ModVersion>,
        usize,
        String,
    ) {
        (
            !self.present,
            self.legacy,
            self.package,
            !self.listed,
            std::cmp::Reverse(
                self.manifest
                    .as_ref()
                    .map(|m| m.version)
                    .unwrap_or_default(),
            ),
            self.order,
            self.path.to_string_lossy().to_lowercase(),
        )
    }
}

/// A mod source's `mods.json` spelling under `root`: relative to `root` when it sits
/// under it (with `/` separators), else its own path as written.
fn list_path(root: &Path, path: &Path) -> String {
    if let Ok(relative) = path.strip_prefix(root) {
        if !relative.as_os_str().is_empty() {
            return relative
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect::<Vec<String>>()
                .join("/");
        }
    }
    path.to_string_lossy().replace('\\', "/")
}

fn resolve(root: &Path, path: &str) -> PathBuf {
    let declared = Path::new(path);
    if declared.is_absolute() {
        declared.to_path_buf()
    } else {
        root.join(declared)
    }
}

/// Write `message` into `notes` only if this process has not written it before (a boot reads
/// the same folder many times: one fact, one line).
fn note_once(notes: &mut Vec<String>, message: &str) {
    use std::sync::{Mutex, OnceLock};
    static SAID: OnceLock<Mutex<std::collections::BTreeSet<String>>> = OnceLock::new();
    let said = SAID.get_or_init(|| Mutex::new(std::collections::BTreeSet::new()));
    let Ok(mut said) = said.lock() else {
        return;
    };
    if said.insert(message.to_string()) {
        notes.push(message.to_string());
    }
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
    use crate::{package, LoadPlan};

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sfmod-inv-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn folder(root: &Path, name: &str, id: &str) -> PathBuf {
        let dir = root.join("mods").join(name);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(
            dir.join("sfmod.json"),
            format!(r#"{{"id":"{id}","name":"{id}","version":"2.0"}}"#),
        )
        .unwrap();
        dir
    }

    fn package_of(root: &Path, name: &str, id: &str) -> PathBuf {
        let target = root.join("mods").join(format!("{name}.ofpak"));
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        let bytes = package::build(
            id,
            "1.0",
            None,
            vec![
                (
                    "sfmod.json".to_string(),
                    format!(r#"{{"id":"{id}","name":"{id}","version":"1.0"}}"#).into_bytes(),
                ),
                ("data/2002.json".to_string(), b"[]".to_vec()),
            ],
        )
        .unwrap();
        std::fs::write(&target, bytes).unwrap();
        target
    }

    fn list(root: &Path, entries: &[(&str, &str, bool)]) {
        let text: Vec<String> = entries
            .iter()
            .map(|(id, path, on)| {
                format!(r#"{{ "id": "{id}", "path": "{path}", "enabled": {on} }}"#)
            })
            .collect();
        std::fs::write(
            root.join("mods.json"),
            format!(r#"{{ "mods": [{}] }}"#, text.join(", ")),
        )
        .unwrap();
    }

    /// The hard rule: one mounted source per id. A folder and a package of the same id: the
    /// folder wins, the package is not mounted at all, and the note names both.
    #[test]
    fn a_folder_and_a_package_of_one_id_give_one_source_the_folder() {
        let root = scratch("folder-pack");
        let folder = folder(&root, "editor-mod", "x");
        let packed = package_of(&root, "x", "x");
        // The package is listed (the editor published it), the folder is not (it is the copy
        // being edited): the folder still wins.
        list(&root, &[("x", "mods/x.ofpak", true)]);
        let inv = Inventory::read(&root).unwrap();
        assert_eq!(inv.entries.len(), 1, "{:?}", inv.entries);
        let entry = &inv.entries[0];
        assert_eq!(entry.id, "x");
        assert_eq!(entry.path, folder);
        assert_eq!(entry.shadowed, vec![packed.clone()]);
        assert!(!entry.package);
        assert!(entry.listed && entry.enabled, "the list's switch is kept");
        assert!(
            inv.notes
                .iter()
                .any(|n| n.contains("not mounted") && n.contains("x.ofpak")),
            "{:?}",
            inv.notes
        );
    }

    /// A freshly published `.ofpak` that is not in `mods.json` loads switched on.
    #[test]
    fn an_unlisted_package_loads_switched_on() {
        let root = scratch("fresh-pack");
        let packed = package_of(&root, "fresh", "fresh");
        let inv = Inventory::read(&root).unwrap();
        assert_eq!(inv.entries.len(), 1);
        assert_eq!(inv.entries[0].path, packed);
        assert!(inv.entries[0].enabled && !inv.entries[0].listed);
        assert!(inv.notes.iter().any(|n| n.contains("loads switched on")));
    }

    /// Two folders of one id: one source, the first in path order, the other named.
    #[test]
    fn two_folders_of_one_id_give_one_source() {
        let root = scratch("two-folders");
        let first = folder(&root, "a-copy", "same");
        let second = folder(&root, "b-copy", "same");
        let inv = Inventory::read(&root).unwrap();
        assert_eq!(inv.entries.len(), 1);
        assert_eq!(inv.entries[0].path, first);
        assert_eq!(inv.entries[0].shadowed, vec![second]);
    }

    /// A folder whose name is not its id is the mod its manifest names, under its own path.
    #[test]
    fn a_folders_name_need_not_be_its_id() {
        let root = scratch("name-id");
        let dir = folder(&root, "Some Mod (2)", "real_id");
        let inv = Inventory::read(&root).unwrap();
        assert_eq!(inv.entries.len(), 1);
        assert_eq!(inv.entries[0].id, "real_id");
        assert_eq!(inv.entries[0].path, dir);
    }

    /// A disabled entry stays off, whichever source of its id wins.
    #[test]
    fn a_disabled_entry_keeps_the_id_off_even_when_a_folder_wins() {
        let root = scratch("disabled");
        folder(&root, "copy", "off");
        package_of(&root, "off", "off");
        list(&root, &[("off", "mods/off.ofpak", false)]);
        let inv = Inventory::read(&root).unwrap();
        assert_eq!(inv.entries.len(), 1);
        assert!(!inv.entries[0].enabled, "the player's switch is the id's");
        assert!(!inv.to_list(&root).entries[0].enabled);
    }

    /// A folder without a manifest is not a mod; the note is written once.
    #[test]
    fn a_folder_without_a_manifest_is_ignored_and_noted_once() {
        let root = scratch("no-manifest");
        std::fs::create_dir_all(root.join("mods/plain")).unwrap();
        let first = Inventory::read(&root).unwrap();
        assert!(first.entries.is_empty());
        assert!(
            first.notes.iter().any(|n| n.contains("not a mod")),
            "{:?}",
            first.notes
        );
        let second = Inventory::read(&root).unwrap();
        assert!(
            !second.notes.iter().any(|n| n.contains("not a mod")),
            "the same folder is not reported twice"
        );
    }

    /// An overhaul in `mods/` is the menu's, not a mod that auto-loads.
    #[test]
    fn an_unlisted_overhaul_does_not_load_as_a_mod() {
        let root = scratch("overhaul");
        let dir = root.join("mods/overhaul");
        std::fs::create_dir_all(dir.join("game")).unwrap();
        std::fs::write(
            dir.join("sfmod.json"),
            br#"{"id":"overhaul","kind":"overhaul"}"#,
        )
        .unwrap();
        let inv = Inventory::read(&root).unwrap();
        assert_eq!(inv.entries.len(), 1);
        assert!(!inv.entries[0].enabled);
    }

    /// MOD-02-50: a legacy folder with no manifest is a mod, described in memory, and loads
    /// like an unlisted one; a legacy overhaul is the menu's, not a global mod.
    #[test]
    fn a_legacy_folder_loads_like_an_unlisted_mod() {
        let root = scratch("legacy");
        let overlay = root.join("mods/Old Mod");
        std::fs::create_dir_all(overlay.join("script")).unwrap();
        std::fs::write(overlay.join("script/a.lua"), b"x").unwrap();
        let inv = Inventory::read(&root).unwrap();
        assert_eq!(inv.entries.len(), 1, "{:?}", inv.notes);
        assert_eq!(inv.entries[0].id, "old-mod");
        assert!(inv.entries[0].legacy);
        assert!(inv.entries[0].enabled);
        assert!(inv.entries[0].manifest.as_ref().is_some_and(|m| m.legacy));
        // A legacy overhaul is left to the variant code.
        let overhaul = root.join("mods/resurrection/SpellForce Resurrection 1.0");
        std::fs::create_dir_all(overhaul.join("data")).unwrap();
        std::fs::write(overhaul.join("data/GameData.cff"), b"c").unwrap();
        let inv = Inventory::read(&root).unwrap();
        let entry = inv
            .get("spellforce-resurrection")
            .expect("the legacy overhaul");
        assert!(!entry.enabled);
        assert!(entry.legacy);
        // The converted package of the same id beats the legacy folder.
        let packed = root.join("mods/spellforce-resurrection.ofpak");
        let bytes = package::build(
            "spellforce-resurrection",
            "2.0",
            None,
            vec![(
                "sfmod.json".to_string(),
                br#"{"id":"spellforce-resurrection","kind":"overhaul"}"#.to_vec(),
            )],
        )
        .unwrap();
        std::fs::write(&packed, bytes).unwrap();
        let inv = Inventory::read(&root).unwrap();
        assert_eq!(inv.get("spellforce-resurrection").unwrap().path, packed);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A nested `mods/<group>/<name>/` folder whose inner folder has its own manifest is not
    /// legacy content: the manifest's id is the mod, and no id synthesised from the folder
    /// name shadows it (the synthesised id once entered the written `mods.json`, and the
    /// plan then refused the whole list over the mismatch).
    #[test]
    fn a_nested_folder_with_its_own_manifest_is_not_synthesised() {
        let root = scratch("nested-manifest");
        let inner = root.join("mods/mine/skin");
        std::fs::create_dir_all(inner.join("texture")).unwrap();
        std::fs::write(inner.join("texture/ui_frame.tga"), b"art").unwrap();
        std::fs::write(
            inner.join("sfmod.json"),
            br#"{ "id": "mine", "version": "1.0", "name": "Mine" }"#,
        )
        .unwrap();
        list(&root, &[("mine", "mods/mine/skin", true)]);
        let inv = Inventory::read(&root).unwrap();
        let ids: Vec<&str> = inv.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["mine"], "no synthesised second id: {:?}", inv.notes);
        assert_eq!(inv.entries[0].path, inner);
        assert!(inv.entries[0].listed && inv.entries[0].enabled);
        assert!(!inv.entries[0].legacy);
        // The list the inventory writes loads: each entry's folder declares the same id.
        let plan = LoadPlan::from_list(inv.to_list(&root), &root);
        assert!(
            plan.unwrap().is_ok(),
            "the written list is refused: {:?}",
            inv.entries
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The list order is the load order; an unlisted mod comes after the listed ones.
    #[test]
    fn listed_mods_keep_their_order_and_unlisted_ones_follow() {
        let root = scratch("order");
        folder(&root, "a", "a");
        folder(&root, "b", "b");
        folder(&root, "c", "c");
        list(&root, &[("b", "mods/b", true), ("a", "mods/a", true)]);
        let inv = Inventory::read(&root).unwrap();
        let ids: Vec<&str> = inv.entries.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["b", "a", "c"]);
    }
}
