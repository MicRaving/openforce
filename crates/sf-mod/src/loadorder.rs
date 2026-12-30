// SPDX-License-Identifier: GPL-3.0-or-later
//! The mod load order — the list file, its validation, and the conflict report (M-E0).
//!
//! # The list file
//!
//! The enabled mods are named by one JSON file, **`mods.json`**, at the root the mods are
//! resolved against (the mount root — the game directory, which holds `pak\` and `mod\`). The
//! original engine's own declaration is `mod\config.des` ([`crate::config`]); this file is
//! **ours**, and it is the one the editor and the game share, because it can say what the
//! engine's format cannot: which mod is which by **id**, and in which order.
//!
//! ```json
//! {
//!   "mods": [
//!     { "id": "core_tweaks", "path": "mods/core_tweaks" },
//!     { "id": "balance", "path": "mods/balance" }
//!   ]
//! }
//! ```
//!
//! * `mods[].id` — **required**: the mod's id as its `sfmod.json` declares it
//!   ([`crate::manifest`]). It is what dependencies name.
//! * `mods[].path` — **required**: the mod folder, relative to the list's own folder (an
//!   absolute path is taken as it is). The folder's `sfmod.json` is read for the version and
//!   the dependencies; a folder without one is still loadable (it is an engine-style mod, or a
//!   folder the editor is still writing) and is treated as version `0` with no dependencies.
//! * `mods[].enabled` — optional, default `true`. A disabled entry keeps its place in the file
//!   but loads nothing; its dependencies are not required.
//!
//! **An absent list means no mods from the list**: the game data (install, corpus, curated
//! gamedata) is the base and nothing overrides it - except the mods the `mods/` folder holds,
//! which load switched on without a list ([`crate::inventory`]). A present list with
//! `"mods": []` says the same for the list, and a mod in `mods/` still loads.
//!
//! # The rules
//!
//! The order in the file **is** the load order: later mods override earlier ones
//! (`docs/EDITOR-PLAN.md` §2 A2). The validation, in one place so a UI can show every problem
//! at once rather than the first:
//!
//! * [`LoadError::DuplicateId`] — two enabled entries name the same id.
//! * [`LoadError::UnknownMod`] — an enabled entry's folder has no `sfmod.json`, or its
//!   manifest declares a different id than the entry.
//! * [`LoadError::MissingDependency`] — a dependency names no enabled mod.
//! * [`LoadError::DependencyOrder`] — a dependency (or a `load_after` entry) is listed **after**
//!   the mod that needs it.
//! * [`LoadError::DependencyVersion`] — the dependency is enabled and ordered correctly but is
//!   older than the `min_version` the dependent asks for.
//! * [`LoadError::DependencyCycle`] — the dependencies close a loop, so no order satisfies them.
//!
//! Every error names the mods involved. A list with any error does not load: [`LoadPlan::build`]
//! returns them all and no plan.
//!
//! # The conflict report
//!
//! Once the order is valid, [`LoadPlan::report_conflicts`] runs the text overlays of the planned
//! mods in order ([`crate::textoverlay`]) and returns the rows two mods write, which mod wins,
//! and which fields the winner's value replaced. It is a plain structure; nothing here draws.

use crate::manifest::{is_plain_id, Dependency, ModClaims, ModKind, ModManifest, ModVersion};
use crate::modfiles::ModFiles;
use crate::textoverlay::{merge_text_overlays, ModOverlay, RowConflict, TextMergeReport};
use sf_core::error::{Error, ErrorKind, R};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// The load list's file name at the mount root.
pub const LOAD_LIST_NAME: &str = "mods.json";
/// The largest load list this reader loads.
pub const LOAD_LIST_MAX_BYTES: u64 = 256 * 1024;
/// The most entries one load list may carry (the engine's own bound is [`crate::MAX_MODS`]).
pub const MAX_LOAD_ENTRIES: usize = crate::MAX_MODS;

/// One entry of the load list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadEntry {
    /// The mod's id (the manifest's).
    pub id: String,
    /// The folder, as the list declared it (relative to the list's folder, or absolute).
    pub path: String,
    /// Whether the entry loads (default `true`).
    pub enabled: bool,
}

/// A parsed `mods.json`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoadList {
    /// The entries, in load order.
    pub entries: Vec<LoadEntry>,
}

impl LoadList {
    /// The list file's path under a mount root.
    pub fn path_for(root: &Path) -> PathBuf {
        root.join(LOAD_LIST_NAME)
    }

    /// Read the list under `root`. `Ok(None)` when there is no file: **no list, no mods**.
    pub fn load(root: &Path) -> Result<Option<LoadList>, String> {
        let path = Self::path_for(root);
        let meta = match std::fs::metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        if meta.len() > LOAD_LIST_MAX_BYTES {
            return Err(format!(
                "{} is {} bytes; the maximum is {LOAD_LIST_MAX_BYTES}",
                path.display(),
                meta.len()
            ));
        }
        let bytes =
            std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Self::parse(&bytes)
            .map(Some)
            .map_err(|e| format!("{}: {e}", path.display()))
    }

    /// The list as `mods.json` text: the entries in load order, each with `id`, `path` and
    /// `enabled`. [`LoadList::parse`] reads it back unchanged.
    pub fn to_json(&self) -> String {
        let mods: Vec<serde_json::Value> = self
            .entries
            .iter()
            .map(|e| {
                serde_json::json!({
                    "id": e.id,
                    "path": e.path,
                    "enabled": e.enabled,
                })
            })
            .collect();
        let mut text = serde_json::to_string_pretty(&serde_json::json!({ "mods": mods }))
            .unwrap_or_else(|_| "{\"mods\":[]}".to_string());
        text.push('\n');
        text
    }

    /// Write the list to `<root>/mods.json` atomically (MODREPO-01-119): a temporary file,
    /// fsync, rename — a crash never leaves half a list, and no temp file is left behind.
    pub fn write_atomic(&self, root: &Path) -> Result<(), String> {
        crate::txn::write_bytes_atomic(&Self::path_for(root), self.to_json().as_bytes())
    }

    /// Write the list to `<root>/mods.json` (the atomic write above).
    pub fn save(&self, root: &Path) -> Result<(), String> {
        self.write_atomic(root)
    }

    /// Parse a list image.
    pub fn parse(bytes: &[u8]) -> Result<LoadList, String> {
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        let object = value
            .as_object()
            .ok_or_else(|| "the load list must be a single JSON object".to_string())?;
        let entries = object
            .get("mods")
            .and_then(serde_json::Value::as_array)
            .ok_or_else(|| "the load list has no \"mods\" array".to_string())?;
        if entries.len() > MAX_LOAD_ENTRIES {
            return Err(format!(
                "{} entries; the maximum is {MAX_LOAD_ENTRIES}",
                entries.len()
            ));
        }
        let mut out = Vec::with_capacity(entries.len());
        for (i, entry) in entries.iter().enumerate() {
            let object = entry
                .as_object()
                .ok_or_else(|| format!("entry {i} must be an object"))?;
            let id = object
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_string();
            if !is_plain_id(&id) {
                return Err(format!("entry {i} has no plain \"id\""));
            }
            let path = object
                .get("path")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_string();
            if path.is_empty() {
                return Err(format!("entry {i} (\"{id}\") has no \"path\""));
            }
            let enabled = match object.get("enabled") {
                None | Some(serde_json::Value::Null) => true,
                Some(serde_json::Value::Bool(b)) => *b,
                Some(other) => {
                    return Err(format!(
                        "entry {i} (\"{id}\"): \"enabled\" must be a boolean, got {other}"
                    ))
                }
            };
            out.push(LoadEntry { id, path, enabled });
        }
        Ok(LoadList { entries: out })
    }
}

/// One mod the plan will load.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PlannedMod {
    /// Position in the load order (`0` loads first, and is overridden by every later one).
    pub order: usize,
    pub id: String,
    /// The folder, resolved against the list's folder.
    pub directory: PathBuf,
    /// The manifest's display name (`id` when the folder has no manifest).
    pub name: String,
    /// The manifest's version (`0` when the folder has no manifest).
    pub version: ModVersion,
    /// Whether the folder carries `sfmod.json` (an engine-style folder does not).
    pub has_manifest: bool,
    /// The dependencies the manifest declares.
    pub depends: Vec<Dependency>,
    /// The soft ordering the manifest declares.
    pub load_after: Vec<String>,
    /// The spell-line and building ids the manifest claims (SFSF-COMPAT 0); empty without a
    /// manifest.
    pub claims: ModClaims,
}

/// A typed load-order problem. Every variant names the mods involved, so a UI can show it
/// without re-deriving anything.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LoadError {
    /// Two enabled entries name the same id.
    DuplicateId {
        id: String,
        /// The load-list positions of both entries.
        positions: [usize; 2],
    },
    /// An enabled entry's folder has no manifest, or its manifest declares another id.
    UnknownMod {
        id: String,
        position: usize,
        /// What the folder's manifest declares, when it declares anything.
        declared: Option<String>,
        /// What was wrong with the folder (`no sfmod.json at …`, a parse error).
        reason: String,
    },
    /// A dependency names no enabled mod.
    MissingDependency {
        /// The mod that needs it.
        dependent: String,
        /// The id it names.
        dependency: String,
    },
    /// A dependency (or a `load_after` entry) loads after the mod that needs it.
    DependencyOrder {
        dependent: String,
        dependency: String,
        /// Whether the constraint is `depends` (hard) or `load_after` (soft).
        hard: bool,
    },
    /// A dependency is enabled and ordered correctly but older than `min_version`.
    DependencyVersion {
        dependent: String,
        dependency: String,
        required: ModVersion,
        found: ModVersion,
    },
    /// The dependencies close a loop.
    DependencyCycle {
        /// The mods on the loop, in load-order position order.
        mods: Vec<String>,
    },
}

impl LoadError {
    /// A one-line, UI-ready description naming the mods involved.
    pub fn describe(&self) -> String {
        match self {
            LoadError::DuplicateId { id, positions } => format!(
                "mod \"{id}\" is listed twice (entries {} and {})",
                positions[0], positions[1]
            ),
            LoadError::UnknownMod {
                id,
                position,
                declared,
                reason,
            } => match declared {
                Some(declared) => format!(
                    "entry {position} names \"{id}\" but its folder declares \"{declared}\""
                ),
                None => format!("entry {position} (\"{id}\"): {reason}"),
            },
            LoadError::MissingDependency {
                dependent,
                dependency,
            } => format!("mod \"{dependent}\" depends on \"{dependency}\", which is not enabled"),
            LoadError::DependencyOrder {
                dependent,
                dependency,
                hard,
            } => format!(
                "mod \"{dependent}\" {} \"{dependency}\", which loads after it",
                if *hard {
                    "depends on"
                } else {
                    "must load after"
                }
            ),
            LoadError::DependencyVersion {
                dependent,
                dependency,
                required,
                found,
            } => format!(
                "mod \"{dependent}\" needs \"{dependency}\" {required} or newer; {found} is enabled"
            ),
            LoadError::DependencyCycle { mods } => {
                format!("the dependencies form a cycle: {}", mods.join(" -> "))
            }
        }
    }

    /// The mods this error names, in the order it names them.
    pub fn mods(&self) -> Vec<String> {
        match self {
            LoadError::DuplicateId { id, .. } => vec![id.clone()],
            LoadError::UnknownMod { id, .. } => vec![id.clone()],
            LoadError::MissingDependency {
                dependent,
                dependency,
            }
            | LoadError::DependencyOrder {
                dependent,
                dependency,
                ..
            }
            | LoadError::DependencyVersion {
                dependent,
                dependency,
                ..
            } => vec![dependent.clone(), dependency.clone()],
            LoadError::DependencyCycle { mods } => mods.clone(),
        }
    }
}

/// A validated load order.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct LoadPlan {
    /// The mods in load order, the first loaded first.
    pub mods: Vec<PlannedMod>,
    /// The list file the plan came from (`None`: no list, so no mods).
    pub list_path: Option<PathBuf>,
    /// Non-fatal notes (a disabled entry, a folder with no manifest that is still loadable).
    pub notes: Vec<String>,
    /// The rule in one line.
    pub rule: &'static str,
}

/// The rule string carried on every plan.
pub const LOAD_RULE: &str = "the load list is mods.json at the mount root; the mods folder is merged with it, one \
source per mod id (a folder beats a package); the order in the file is the load order and later mods override \
earlier ones; a mod not in the list loads switched on; the game data (install, corpus, curated gamedata) is the \
base";

impl LoadPlan {
    /// Build the plan for a mount root. `Ok(Ok(plan))` when the order is valid, `Ok(Err(errors))`
    /// when the list parsed but does not validate (every problem at once), `Err` when the list
    /// itself could not be read.
    #[allow(clippy::type_complexity)]
    pub fn build(root: &Path) -> Result<Result<LoadPlan, Vec<LoadError>>, String> {
        let list_path = LoadList::path_for(root);
        let present = list_path.is_file();
        // The installation's mods, not only the list's: the mods folder is merged in with one
        // source per id (`crate::inventory`), so a freshly published `.ofpak` loads and a folder
        // beside its own package is mounted once.
        let inventory = crate::inventory::Inventory::read(root)?;
        Self::from_list(inventory.to_list(root), root).map(|r| {
            r.map(|mut plan| {
                plan.list_path = present.then(|| list_path.clone());
                let mut notes: Vec<String> = inventory.notes;
                if !present {
                    notes.insert(
                        0,
                        format!(
                            "{} is absent; mods found in mods/ still load (the plain game when \
                             there are none)",
                            list_path.display()
                        ),
                    );
                }
                notes.extend(plan.notes);
                plan.notes = notes;
                plan
            })
        })
    }

    /// Validate a parsed list whose relative paths resolve against `list_dir`.
    #[allow(clippy::type_complexity)]
    pub fn from_list(
        list: LoadList,
        list_dir: &Path,
    ) -> Result<Result<LoadPlan, Vec<LoadError>>, String> {
        let mut errors: Vec<LoadError> = Vec::new();
        let mut notes: Vec<String> = Vec::new();
        let mut mods: Vec<PlannedMod> = Vec::new();
        let mut seen: BTreeMap<String, usize> = BTreeMap::new();

        for (position, entry) in list.entries.iter().enumerate() {
            if !entry.enabled {
                notes.push(format!(
                    "entry {position} (\"{}\") is disabled and does not load",
                    entry.id
                ));
                continue;
            }
            if let Some(first) = seen.get(&entry.id).copied() {
                errors.push(LoadError::DuplicateId {
                    id: entry.id.clone(),
                    positions: [first, position],
                });
                continue;
            }
            seen.insert(entry.id.clone(), position);

            let declared = Path::new(&entry.path);
            let directory = if declared.is_absolute() {
                declared.to_path_buf()
            } else {
                list_dir.join(declared)
            };
            // A folder or a package: the manifest is read the same way (`crate::modfiles`).
            let manifest = match ModFiles::open(&directory).and_then(|files| files.manifest()) {
                Ok(manifest) => manifest,
                Err(reason) => {
                    errors.push(LoadError::UnknownMod {
                        id: entry.id.clone(),
                        position,
                        declared: None,
                        reason,
                    });
                    continue;
                }
            };
            // An overhaul is a game variant the player picks, never a mod of the list (MOD-02-31).
            if let Some(kind) = manifest
                .as_ref()
                .map(|m| m.kind)
                .filter(|k| matches!(k, ModKind::Overhaul | ModKind::Campaign))
            {
                notes.push(format!(
                    "entry {position} (\"{}\") is {} {}: played from the menu, only while it \
                     runs; it is not loaded as a mod",
                    entry.id,
                    if kind == ModKind::Overhaul { "an" } else { "a" },
                    kind.as_str()
                ));
                continue;
            }
            let (name, version, depends, load_after, claims, has_manifest) = match manifest {
                Some(manifest) => {
                    if manifest.id != entry.id {
                        errors.push(LoadError::UnknownMod {
                            id: entry.id.clone(),
                            position,
                            declared: Some(manifest.id.clone()),
                            reason: format!(
                                "{} declares \"{}\"",
                                ModManifest::path_in(&directory).display(),
                                manifest.id
                            ),
                        });
                        continue;
                    }
                    (
                        manifest.name,
                        manifest.version,
                        manifest.depends,
                        manifest.load_after,
                        manifest.claims,
                        true,
                    )
                }
                None => {
                    // A folder of the original's layout (MOD-02-50): its manifest is
                    // synthesised in memory, so its id and version are the folder's own.
                    match crate::legacy::detect(&directory).mods.into_iter().next() {
                        Some(legacy) => (
                            legacy.title,
                            legacy.version,
                            Vec::new(),
                            Vec::new(),
                            ModClaims::default(),
                            true,
                        ),
                        None => {
                            notes.push(format!(
                                "mod \"{}\" has no sfmod.json ({}); it loads as version 0 with \
                                 no dependencies",
                                entry.id,
                                ModManifest::path_in(&directory).display()
                            ));
                            (
                                entry.id.clone(),
                                ModVersion::default(),
                                Vec::new(),
                                Vec::new(),
                                ModClaims::default(),
                                false,
                            )
                        }
                    }
                }
            };
            mods.push(PlannedMod {
                order: mods.len(),
                id: entry.id.clone(),
                directory,
                name,
                version,
                has_manifest,
                depends,
                load_after,
                claims,
            });
        }

        // Position in the load order, by id.
        let order_of: BTreeMap<&str, usize> =
            mods.iter().map(|m| (m.id.as_str(), m.order)).collect();

        for dependent in &mods {
            for dep in &dependent.depends {
                let Some(&dep_order) = order_of.get(dep.id.as_str()) else {
                    errors.push(LoadError::MissingDependency {
                        dependent: dependent.id.clone(),
                        dependency: dep.id.clone(),
                    });
                    continue;
                };
                if dep_order >= dependent.order {
                    errors.push(LoadError::DependencyOrder {
                        dependent: dependent.id.clone(),
                        dependency: dep.id.clone(),
                        hard: true,
                    });
                } else if let Some(required) = dep.min_version {
                    let found = mods.get(dep_order).map(|m| m.version).unwrap_or_default();
                    if found < required {
                        errors.push(LoadError::DependencyVersion {
                            dependent: dependent.id.clone(),
                            dependency: dep.id.clone(),
                            required,
                            found,
                        });
                    }
                }
            }
            for after in &dependent.load_after {
                match order_of.get(after.as_str()) {
                    // A soft constraint: an absent id is not an error, a later one is.
                    None => {}
                    Some(&after_order) if after_order >= dependent.order => {
                        errors.push(LoadError::DependencyOrder {
                            dependent: dependent.id.clone(),
                            dependency: after.clone(),
                            hard: false,
                        });
                    }
                    Some(_) => {}
                }
            }
        }

        // A cycle is reported whether or not the list order also violates the edges: the loop
        // is the cause, the ordering violations are its symptoms, and a UI that showed only
        // "a depends on b, which loads after it" would send the author to reorder a list that
        // no order can satisfy. `load_after` alone cannot close a loop that matters (it is a
        // soft constraint), so only `depends` is walked.
        if let Some(cycle) = dependency_cycle(&mods) {
            errors.push(LoadError::DependencyCycle { mods: cycle });
        }

        if !errors.is_empty() {
            errors.sort_by_key(LoadError::describe);
            return Ok(Err(errors));
        }
        Ok(Ok(LoadPlan {
            mods,
            list_path: None,
            notes,
            rule: LOAD_RULE,
        }))
    }

    /// The mod ids in load order.
    pub fn ids(&self) -> Vec<&str> {
        self.mods.iter().map(|m| m.id.as_str()).collect()
    }

    /// The folder of a mod, by id.
    pub fn directory_of(&self, id: &str) -> Option<&Path> {
        self.mods
            .iter()
            .find(|m| m.id == id)
            .map(|m| m.directory.as_path())
    }

    /// Read every planned mod's text overlays (`data/<chunk>.json`) and merge them over `base`
    /// in load order. The result carries the merged database and the conflict report.
    ///
    /// A file in `data/` that is not `<chunk id>.json`, or an overlay that does not parse, is an
    /// error naming the mod and the file — an overlay that silently does nothing is the failure
    /// this refuses.
    pub fn merge_overlays(&self, base: sf_data::Database) -> R<TextMergeReport> {
        self.merge_overlays_with(base, &crate::runtime::stored_option)
    }

    /// [`LoadPlan::merge_overlays`] with the player's stored option values given
    /// (`stored(mod id, option key)`; the settings file's `Mods.<id>.<key>`): a mod's bound
    /// overlay folders (`ModManifest::overlays`) merge only while their bool option is on (its
    /// stored value, else the manifest's default). Switched off, the result is the database the
    /// mod's own `data/` files make, byte for byte.
    pub fn merge_overlays_with(
        &self,
        base: sf_data::Database,
        stored: &dyn Fn(&str, &str) -> Option<i32>,
    ) -> R<TextMergeReport> {
        let mut overlays: Vec<ModOverlay> = Vec::with_capacity(self.mods.len());
        for planned in &self.mods {
            // The folder's or the package's `data/` files, the same way for both (`modfiles`).
            let files = ModFiles::open(&planned.directory).map_err(|e| {
                Error::new(ErrorKind::Io).context(format!("mod \"{}\": {e}", planned.id))
            })?;
            let mut parsed =
                read_overlay_folder(&files, &planned.id, crate::textoverlay::OVERLAY_DIR)?;
            // The folders a bool option switches on (`overlays` of the manifest), after the mod's
            // own rows, in manifest order.
            if let Some(manifest) = files.manifest().map_err(|e| {
                Error::new(ErrorKind::Schema).context(format!("mod \"{}\": {e}", planned.id))
            })? {
                for binding in &manifest.overlays {
                    let on = manifest
                        .options
                        .iter()
                        .find(|o| o.key == binding.option)
                        .is_some_and(|o| {
                            o.clamp(stored(&planned.id, &o.key).unwrap_or(o.default)) != 0
                        });
                    if on {
                        parsed.extend(read_overlay_folder(&files, &planned.id, &binding.data)?);
                    }
                }
            }
            // SFSF building JSON is another writer in this mod's position, not a layer above all
            // mods: a later mod's ordinary data overlay must still win over an earlier SFSF row.
            parsed.extend(
                crate::sfsf::read_building_overlays(&files, &planned.id)
                    .map_err(|e| Error::new(ErrorKind::Schema).context(e))?,
            );
            overlays.push(ModOverlay {
                mod_id: planned.id.clone(),
                overlays: parsed,
            });
        }
        merge_text_overlays(base, &overlays)
    }
}

/// The `<chunk id>.json` overlays directly under `dir` of one mod, in chunk order.
fn read_overlay_folder(
    files: &ModFiles,
    mod_id: &str,
    dir: &str,
) -> R<Vec<crate::textoverlay::TextOverlay>> {
    let names = files
        .list_dir(dir)
        .map_err(|e| Error::new(ErrorKind::Io).context(e))?;
    let mut listed: Vec<(u16, String)> = Vec::with_capacity(names.len());
    for name in names {
        let stem = name.strip_suffix(".json").unwrap_or(&name);
        let Ok(chunk) = stem.parse::<u16>() else {
            return Err(Error::new(ErrorKind::Schema).context(format!(
                "mod \"{mod_id}\": {dir}/{name} is not named <chunk id>.json"
            )));
        };
        listed.push((chunk, name));
    }
    listed.sort();
    let mut parsed = Vec::with_capacity(listed.len());
    for (chunk, name) in listed {
        let rel = format!("{dir}/{name}");
        let bytes = files
            .read_limited(&rel, crate::textoverlay::OVERLAY_MAX_BYTES)
            .map_err(|e| Error::new(ErrorKind::Limit).context(format!("mod \"{mod_id}\": {e}")))?
            .ok_or_else(|| {
                Error::new(ErrorKind::Io).context(format!("mod \"{mod_id}\": {rel} vanished"))
            })?;
        let overlay = crate::textoverlay::TextOverlay::parse(chunk, &bytes).map_err(|e| {
            Error::new(ErrorKind::Schema)
                .context(format!("mod \"{mod_id}\": {rel}"))
                .context(e)
        })?;
        parsed.push(overlay);
    }
    Ok(parsed)
}

/// Find a cycle in the `depends` relation, if one exists. Returns the mods on the loop, in load
/// order. The walk is iterative (an explicit stack), so a hostile list cannot overflow the
/// call stack (`AGENTS.md`, rule "No panics on input").
fn dependency_cycle(mods: &[PlannedMod]) -> Option<Vec<String>> {
    let index: BTreeMap<&str, usize> = mods
        .iter()
        .enumerate()
        .map(|(i, m)| (m.id.as_str(), i))
        .collect();
    // 0 = unvisited, 1 = on the current path, 2 = done.
    let mut state = vec![0u8; mods.len()];
    for start in 0..mods.len() {
        if state.get(start).copied().unwrap_or(2) != 0 {
            continue;
        }
        let mut path: Vec<usize> = Vec::new();
        let mut stack: Vec<(usize, usize)> = vec![(start, 0)];
        while let Some((node, edge)) = stack.pop() {
            match state.get(node).copied() {
                Some(0) => {
                    if let Some(slot) = state.get_mut(node) {
                        *slot = 1;
                    }
                    path.push(node);
                }
                Some(1) => {}
                _ => continue,
            }
            let deps: Vec<usize> = mods
                .get(node)
                .map(|m| {
                    m.depends
                        .iter()
                        .filter_map(|d| index.get(d.id.as_str()).copied())
                        .collect()
                })
                .unwrap_or_default();
            if let Some(&next) = deps.get(edge) {
                stack.push((node, edge.saturating_add(1)));
                match state.get(next).copied() {
                    Some(1) => {
                        // `next` is on the current path: the loop is the path from `next` to
                        // here, read in load order, closed by `next` again.
                        let from = path.iter().position(|n| *n == next).unwrap_or(0);
                        let mut on_loop: Vec<usize> =
                            path.get(from..).map(<[usize]>::to_vec).unwrap_or_default();
                        on_loop.sort_unstable();
                        let mut ids: Vec<String> = on_loop
                            .iter()
                            .filter_map(|i| mods.get(*i).map(|m| m.id.clone()))
                            .collect();
                        if let Some(first) = ids.first().cloned() {
                            ids.push(first);
                        }
                        return Some(ids);
                    }
                    Some(0) => stack.push((next, 0)),
                    _ => {}
                }
            } else {
                if let Some(slot) = state.get_mut(node) {
                    *slot = 2;
                }
                path.pop();
            }
        }
    }
    None
}

/// The conflict report: every row more than one planned mod writes, in chunk then key order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConflictReport {
    /// The mods in load order (the later ones win).
    pub order: Vec<String>,
    /// The rows two or more mods write.
    pub rows: Vec<RowConflict>,
    /// Rows written by exactly one mod (not conflicts; counted so a UI can say so).
    pub single_writer_rows: usize,
}

impl ConflictReport {
    /// The rows of one chunk.
    pub fn for_chunk(&self, chunk: u16) -> Vec<&RowConflict> {
        self.rows.iter().filter(|r| r.chunk == chunk).collect()
    }

    /// The ids of the mods involved in at least one conflict, in load order.
    pub fn mods_involved(&self) -> Vec<String> {
        let mut set: BTreeSet<&str> = BTreeSet::new();
        for row in &self.rows {
            for writer in &row.writers {
                set.insert(writer.mod_id.as_str());
            }
        }
        self.order
            .iter()
            .filter(|id| set.contains(id.as_str()))
            .cloned()
            .collect()
    }
}

/// Build the conflict report from a text merge.
pub fn conflict_report(plan: &LoadPlan, merge: &TextMergeReport) -> ConflictReport {
    let conflicting: BTreeSet<(u16, u64)> =
        merge.conflicts.iter().map(|c| (c.chunk, c.key)).collect();
    ConflictReport {
        order: plan.ids().into_iter().map(str::to_string).collect(),
        rows: merge.conflicts.clone(),
        single_writer_rows: merge.rows_written.saturating_sub(conflicting.len()),
    }
}

/// One id two or more enabled mods claim (SFSF-COMPAT stage 0): a spell line or a building type
/// whose behaviour more than one mod replaces. The later claimant in load order wins; the report
/// names everyone so the mod list can show the replacement.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClaimConflict {
    /// `"spell_line"` or `"building"`.
    pub kind: &'static str,
    pub id: u16,
    /// The claiming mods in load order.
    pub claimants: Vec<String>,
}

/// Every claim conflict of a plan, in id order (spell lines before buildings, then by id).
pub fn claim_conflicts(plan: &LoadPlan) -> Vec<ClaimConflict> {
    let mut lines: BTreeMap<u16, Vec<&str>> = BTreeMap::new();
    let mut buildings: BTreeMap<u16, Vec<&str>> = BTreeMap::new();
    for plan_mod in &plan.mods {
        for line in plan_mod.claims.spell_lines.iter().copied() {
            lines.entry(line).or_default().push(&plan_mod.id);
        }
        for building in plan_mod.claims.buildings.iter().copied() {
            buildings.entry(building).or_default().push(&plan_mod.id);
        }
    }
    fn conflicts(map: BTreeMap<u16, Vec<&str>>, kind: &'static str) -> Vec<ClaimConflict> {
        map.into_iter()
            .filter(|(_, claimants)| claimants.len() > 1)
            .map(move |(id, claimants)| ClaimConflict {
                kind,
                id,
                claimants: claimants.into_iter().map(str::to_string).collect(),
            })
            .collect()
    }
    let mut out: Vec<ClaimConflict> = conflicts(lines, "spell_line");
    out.extend(conflicts(buildings, "building"));
    out
}

#[cfg(test)]
mod claim_tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use crate::manifest::ModClaims;
    use std::path::PathBuf;

    fn planned(order: usize, id: &str, lines: &[u16], buildings: &[u16]) -> PlannedMod {
        PlannedMod {
            order,
            id: id.to_string(),
            directory: PathBuf::new(),
            name: id.to_string(),
            version: ModVersion::default(),
            has_manifest: true,
            depends: Vec::new(),
            load_after: Vec::new(),
            claims: ModClaims {
                spell_lines: lines.to_vec(),
                buildings: buildings.to_vec(),
            },
        }
    }

    #[test]
    fn two_mods_claiming_one_line_are_one_conflict_naming_both() {
        let plan = LoadPlan {
            mods: vec![
                planned(0, "auras", &[242, 250], &[]),
                planned(1, "storm", &[242], &[222]),
                planned(2, "other", &[], &[222, 35]),
            ],
            list_path: None,
            notes: Vec::new(),
            rule: LOAD_RULE,
        };
        let conflicts = claim_conflicts(&plan);
        assert_eq!(conflicts.len(), 2, "{conflicts:?}");
        assert_eq!(conflicts[0].kind, "spell_line");
        assert_eq!(conflicts[0].id, 242);
        assert_eq!(conflicts[0].claimants, ["auras", "storm"]);
        assert_eq!(conflicts[1].kind, "building");
        assert_eq!(conflicts[1].claimants, ["storm", "other"]);
    }

    #[test]
    fn single_claims_are_no_conflict() {
        let plan = LoadPlan {
            mods: vec![planned(0, "only", &[242], &[222])],
            list_path: None,
            notes: Vec::new(),
            rule: LOAD_RULE,
        };
        assert!(claim_conflicts(&plan).is_empty());
    }
}
