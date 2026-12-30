// SPDX-License-Identifier: GPL-3.0-or-later
//! T16.1 — mod discovery and the mount order.
//!
//! # The recorded order, and its evidence status
//!
//! The engine's boot loop is `Eng_App_Init` (`SpellForce.exe` VA `0x00577B20`). What it does,
//! as the `sfreslo` rewrite read it out of the binary
//! (`rewrite/src/app/src/mod_boot.cpp`, `rewrite/docs/plan/P05_pak_vfs_and_mods.md` §2.3,
//! `rewrite/docs/61_wf_03_mod_directory_evidence.md` §4.2):
//!
//! 1. `mod\config.des` is opened **before** any PAK.
//! 2. `pak\sf0.pak … pak\sf98.pak`, **ascending**, missing numbers skipped (a failed archive
//!    is inserted and then removed, so the mount array stays dense over the successes).
//! 3. then, for each **installed** mod in `[InstalledMods]` order, `<Location>\assets.pak` —
//!    *after* every base PAK, so the mod overlay shadows the base game (the last mount wins).
//! 4. the mod database is `<Location>\data.cff`, loaded after the base `GameData.cff`
//!    (`func_00645970`).
//!
//! **Status: `imported [RW]`, not re-measured here.** The order is a fact recorded by the peer
//! implementation from the original binary's disassembly; this crate did not disassemble the
//! golden image, and `Rust/AGENTS.md`'s 2-of-3 rule makes a single source `reported` at best.
//! It is therefore an **explicit parameter** ([`MountOrder`]) with the recorded order as its
//! default ([`MOUNT_ORDER_RECORDED`]), so a future re-measurement has a named place to land and
//! a test can pin the default.
//!
//! # What is ours here
//!
//! Two sources in a mount plan are **not** the engine's: the base **loose tree** (the VFS
//! feature `docs/FORMATS.md` §3.4 records: "the loose file tree overlay") and a mod's **loose
//! payload tree**. The engine's boot loop mounts `pak\sf%d.pak` and `<Location>\assets.pak` and
//! nothing else; the loose forms exist because this machine's mod examples ship as directories
//! and ZIP/7z distribution archives, and the peer implementation correctly refuses to mount a
//! ZIP directly (a ZIP is a distribution artefact, not an engine mount). Each entry carries
//! [`MountEntry::attested`] so a reader can tell the two apart.

use crate::config::ModConfig;
use sf_core::error::{Error, ErrorKind, R};
use sf_io::vfs::Vfs;
use std::io::Read;
use std::path::{Path, PathBuf};

/// The highest `pak\sf%d.pak` index the boot loop attempts (`0..=98`).
pub const BASE_PAK_INDEX_MAX: u32 = 98;
/// The base PAK directory name, relative to the mount root.
pub const PAK_DIR: &str = "pak";
/// The attested per-mod archive name (`[RW]`: the literal at `0x00BCF820`).
pub const ASSETS_PAK_NAME: &str = "assets.pak";
/// The attested per-mod database name (`[RW]`: the literal at `0x00BCF82C`).
pub const DATA_CFF_NAME: &str = "data.cff";
/// A loose mod tree's payload root, when `<Location>\assets` exists (ours — see module doc).
pub const LOOSE_PAYLOAD_DIR: &str = "assets";
/// The default recorded order, spelled out so callers and tests can cite it.
pub const MOUNT_ORDER_RECORDED: MountOrder = MountOrder::Recorded;
/// The largest single file this crate will hash, so a runaway path cannot walk the disk
/// (`AGENTS.md`, rule "No panics on input").
pub const MAX_HASH_BYTES: u64 = 512 * 1024 * 1024;
/// The most shadowed keys a report lists (the total is always reported).
pub const SHADOW_SAMPLE: usize = 50;

/// The mount order a plan is built in.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MountOrder {
    /// The recorded order: base PAKs ascending, the base tree, then each mod in
    /// `[InstalledMods]` order (`assets.pak`, then the loose payload tree).
    #[default]
    Recorded,
    /// A **diagnostic** order, not a claim about the engine: mods first, then the base. It
    /// exists so a test can show the order is load-bearing (the shadow winner moves).
    Inverted,
}

impl MountOrder {
    /// The schema spelling.
    pub fn as_str(self) -> &'static str {
        match self {
            MountOrder::Recorded => "recorded",
            MountOrder::Inverted => "inverted",
        }
    }

    /// Parse the schema spelling.
    pub fn parse(s: &str) -> Option<MountOrder> {
        match s {
            "recorded" => Some(MountOrder::Recorded),
            "inverted" => Some(MountOrder::Inverted),
            _ => None,
        }
    }
}

/// Where a discovery's mod list came from. A log reader must be able to tell "the installed
/// list said this" from "a caller overrode it and said this" — they are different claims about
/// the same machine (`[RW]` `mod_boot.cpp` `ModListSource`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModListSource {
    /// `mod\config.des`'s `[InstalledMods]`.
    InstalledList,
    /// An explicit caller list, which overrides the config's installed list entirely.
    CallerCandidates,
}

impl ModListSource {
    pub fn as_str(self) -> &'static str {
        match self {
            ModListSource::InstalledList => "installed-list",
            ModListSource::CallerCandidates => "caller-candidates",
        }
    }
}

/// One discovered mod: what it declares and which of its sources exist.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModSource {
    /// Position in the walk (`[InstalledMods]` order, or the caller's list order).
    pub ordinal: u32,
    /// The declared index into `[AvailableMods]`, when it came from the config.
    pub declared_id: Option<u32>,
    /// Display name.
    pub name: String,
    /// The declared `Location`.
    pub location: String,
    /// `mountRoot / Location` (an absolute `Location` drops the root, as the engine's unguarded
    /// joiner does — `[RW]` §4.4).
    pub directory: PathBuf,
    /// Whether the directory exists.
    pub present: bool,
    /// `<Location>\assets.pak`, when it exists (the attested mount).
    pub assets_pak: Option<PathBuf>,
    /// `<Location>\data.cff`, when it exists (the attested mod database).
    pub database: Option<PathBuf>,
    /// The loose payload root, when the directory exists (ours): `<Location>\assets` when that
    /// is a directory, else `<Location>` itself.
    pub loose_root: Option<PathBuf>,
}

/// A discovery: the config, the mod list, and what could not be resolved.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Discovery {
    /// The mount root the mods are resolved against.
    pub root: PathBuf,
    /// Where `mod\config.des` was looked for.
    pub config_path: PathBuf,
    /// Whether it exists.
    pub config_present: bool,
    /// `[AvailableMods]/NumOfMods`, when declared.
    pub declared_available: Option<u32>,
    /// `[InstalledMods]/NumOfMods`, when declared.
    pub declared_installed: Option<u32>,
    /// Which list the mods came from.
    pub source: ModListSource,
    /// The mods, in load order.
    pub mods: Vec<ModSource>,
    /// Installed indices with no `[AvailableMods]` record (the engine skips them).
    pub unresolved: u32,
    /// Non-fatal notes (a missing directory, an absent config, an override).
    pub notes: Vec<String>,
}

impl Discovery {
    /// The mod sources a mount plan will use.
    pub fn mods(&self) -> &[ModSource] {
        &self.mods
    }
}

/// A mod found by looking in a folder (not through `config.des`): a sub-folder or an `.ofpak`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FoundMod {
    /// The folder or the package file.
    pub path: PathBuf,
    /// Whether it is an `.ofpak` package.
    pub package: bool,
    /// Its manifest; `None` for a folder without `sfmod.json`, or one that does not parse
    /// (then `problem` says why).
    pub manifest: Option<crate::manifest::ModManifest>,
    /// Why the manifest could not be read, when it could not.
    pub problem: Option<String>,
}

/// The mods that sit directly in `dir`: every sub-folder and every `.ofpak` file, sorted by file
/// name. A missing `dir` finds nothing. Nothing is loaded; this is the "what is installed" list a
/// mod browser shows next to `mods.json`'s "what loads".
///
/// Every name starting with `.` is ignored (MODREPO-01-77): the repository's own `.repo/`
/// folder is housekeeping, never a mod, and no dot-folder is listed or mounted.
pub fn scan_mod_folder(dir: &Path) -> Vec<FoundMod> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries.flatten().map(|e| e.path()).collect();
    paths.sort();
    let mut out = Vec::new();
    for path in paths {
        let is_dot_name = path
            .file_name()
            .is_some_and(|n| n.to_string_lossy().starts_with('.'));
        if is_dot_name {
            continue;
        }
        let package = crate::modfiles::ModFiles::is_package_path(&path);
        if !(package && path.is_file() || path.is_dir()) {
            continue;
        }
        let (manifest, problem) =
            match crate::modfiles::ModFiles::open(&path).and_then(|files| files.manifest()) {
                Ok(manifest) => (manifest, None),
                Err(e) => (None, Some(e)),
            };
        out.push(FoundMod {
            path,
            package,
            manifest,
            problem,
        });
    }
    out
}

/// Find the mods an installation declares.
///
/// `root` is the directory that holds `pak\` and `mod\` (the engine resolves both against its
/// working directory). A missing or zero-mod `config.des` is an outcome, not an error: the
/// shipped installation declares zero mods.
pub fn discover(root: &Path) -> R<Discovery> {
    let config_path = ModConfig::path_for(root);
    let mut notes = Vec::new();
    let (config, present) = if config_path.is_file() {
        (Some(ModConfig::load(&config_path)?), true)
    } else {
        notes.push(format!(
            "{} is absent; no mod list is declared",
            config_path.display()
        ));
        (None, false)
    };

    let mut mods = Vec::new();
    let mut unresolved = 0u32;
    if let Some(config) = &config {
        for (ordinal, (declared_id, record)) in config.installed().into_iter().enumerate() {
            let Some(record) = record else {
                // The availables-index bounds miss: the engine skips it, and so does this walk.
                unresolved = unresolved.saturating_add(1);
                notes.push(format!(
                    "installed index {declared_id} addresses no [AvailableMods] record; skipped"
                ));
                continue;
            };
            let source = resolve_source(root, ordinal as u32, Some(declared_id), record);
            if !source.present {
                notes.push(format!(
                    "mod '{}' declares location '{}', which is not a directory under {}",
                    source.name,
                    source.location,
                    root.display()
                ));
            } else {
                if source.assets_pak.is_none() {
                    notes.push(format!(
                        "mod '{}' has no {} (the attested mount)",
                        source.name, ASSETS_PAK_NAME
                    ));
                }
                if source.database.is_none() {
                    notes.push(format!(
                        "mod '{}' has no {} (the attested database)",
                        source.name, DATA_CFF_NAME
                    ));
                }
            }
            mods.push(source);
        }
    }

    Ok(Discovery {
        root: root.to_path_buf(),
        config_path,
        config_present: present,
        declared_available: config.as_ref().and_then(|c| c.available_count),
        declared_installed: config.as_ref().and_then(|c| c.installed_count),
        source: ModListSource::InstalledList,
        mods,
        unresolved,
        notes,
    })
}

/// A discovery whose mod list is the caller's, overriding the config's installed list — the
/// peer implementation's explicit-override path (`[RW]` `mod_boot.cpp`).
///
/// Each candidate is a mod directory; `mod\config.des` is still read when present, and its
/// declared counts are still reported, because they are facts about the file.
pub fn discover_candidates(root: &Path, candidates: &[PathBuf]) -> R<Discovery> {
    let mut discovery = discover(root)?;
    discovery.mods.clear();
    discovery.unresolved = 0;
    discovery.source = ModListSource::CallerCandidates;
    discovery.notes.push(format!(
        "the caller supplied {} mod candidate(s); the installed list was overridden",
        candidates.len()
    ));
    for (ordinal, directory) in candidates.iter().enumerate() {
        if ordinal >= crate::config::MAX_MODS {
            discovery.notes.push(format!(
                "only the first {} candidates are modelled",
                crate::config::MAX_MODS
            ));
            break;
        }
        let name = directory
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| directory.to_string_lossy().into_owned());
        let record = crate::config::ModRecord {
            name: name.clone(),
            location: directory.to_string_lossy().into_owned(),
            ..Default::default()
        };
        let source = resolve_source(&discovery.root.clone(), ordinal as u32, None, &record);
        if !source.present {
            discovery.notes.push(format!(
                "candidate '{name}' is not a directory: {}",
                directory.display()
            ));
        }
        discovery.mods.push(source);
    }
    Ok(discovery)
}

/// Resolve one declared record into a [`ModSource`]: the directory and which sources exist.
fn resolve_source(
    root: &Path,
    ordinal: u32,
    declared_id: Option<u32>,
    record: &crate::config::ModRecord,
) -> ModSource {
    // An absolute `Location` replaces the root (the engine hands the joined path to CreateFileA
    // unexamined); a relative one is joined. Nothing is trimmed or rejected.
    let declared = Path::new(record.location.trim());
    let directory = if record.location.trim().is_empty() {
        root.to_path_buf()
    } else if declared.is_absolute() {
        declared.to_path_buf()
    } else {
        root.join(declared)
    };
    let assets_pak = existing_file(&directory.join(ASSETS_PAK_NAME));
    let database = existing_file(&directory.join(DATA_CFF_NAME));
    let payload = directory.join(LOOSE_PAYLOAD_DIR);
    let loose_root = if payload.is_dir() {
        Some(payload)
    } else if directory.is_dir() {
        Some(directory.clone())
    } else {
        None
    };
    ModSource {
        ordinal,
        declared_id,
        name: record.name.clone(),
        location: record.location.clone(),
        present: directory.is_dir(),
        directory,
        assets_pak,
        database,
        loose_root,
    }
}

fn existing_file(path: &Path) -> Option<PathBuf> {
    path.is_file().then(|| path.to_path_buf())
}

/// One planned mount.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountEntry {
    /// Position in the plan (the mount order).
    pub order: usize,
    pub kind: MountKind,
    /// The file or directory to mount.
    pub path: PathBuf,
    /// A human label (`pak/sf0.pak`, `base tree`, `<mod> assets.pak`, `<mod> loose tree`).
    pub label: String,
    /// Whether the engine's own boot loop mounts this (base PAKs and mod `assets.pak`).
    pub attested: bool,
}

/// What a mount entry mounts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum MountKind {
    /// `pak\sf%d.pak` — attested.
    BasePak,
    /// `<root>\base.ofpak` — the original's PAK entries in one archive (the packed install the
    /// setup writes; it holds no `pak/` folder). Ours: the names and bytes a `BasePak` serves,
    /// mounted where the paks were.
    BasePack,
    /// The loose installation tree — ours (`docs/FORMATS.md` §3.4).
    BaseTree,
    /// `<Location>\assets.pak` — attested.
    ModAssetsPak,
    /// A mod's loose payload tree — ours.
    ModLooseTree,
    /// A mod packed as one `.ofpak` (`docs/MODS.md` 8): every entry of the package, at the mod's
    /// root. Ours; the package is read through `crate::package::mount`.
    ModPackage,
}

impl MountKind {
    pub fn as_str(self) -> &'static str {
        match self {
            MountKind::BasePak => "base-pak",
            MountKind::BasePack => "base-pack",
            MountKind::BaseTree => "base-tree",
            MountKind::ModAssetsPak => "mod-assets-pak",
            MountKind::ModLooseTree => "mod-loose-tree",
            MountKind::ModPackage => "mod-package",
        }
    }
}

/// A mount list, in order.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountPlan {
    pub order: MountOrder,
    pub entries: Vec<MountEntry>,
    /// How many base PAKs the plan mounts.
    pub base_pak_count: usize,
    /// How many mods the plan draws from.
    pub mod_count: usize,
}

impl MountPlan {
    /// Are the plan's mount kinds and ordering the recorded ones?
    pub fn is_recorded(&self) -> bool {
        self.order == MountOrder::Recorded
    }
}

/// What to include in a plan.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlanOptions {
    pub order: MountOrder,
    /// Mount the loose installation tree (ours).
    pub base_tree: bool,
    /// Mount a mod's loose payload tree (ours).
    pub loose_trees: bool,
    /// Hash the base PAKs (off by default: 23 archives, ~3 GB).
    pub hash_base: bool,
}

impl Default for PlanOptions {
    fn default() -> Self {
        Self {
            order: MOUNT_ORDER_RECORDED,
            base_tree: true,
            loose_trees: true,
            hash_base: false,
        }
    }
}

fn push_entry(
    entries: &mut Vec<MountEntry>,
    kind: MountKind,
    path: PathBuf,
    label: String,
    attested: bool,
) {
    let order = entries.len();
    entries.push(MountEntry {
        order,
        kind,
        path,
        label,
        attested,
    });
}

/// Build the mount list for a discovery.
pub fn plan_mounts(root: &Path, discovery: &Discovery, options: PlanOptions) -> MountPlan {
    let mut entries: Vec<MountEntry> = Vec::new();

    let mut base_paks: Vec<PathBuf> = Vec::new();
    for index in 0..=BASE_PAK_INDEX_MAX {
        let path = root.join(PAK_DIR).join(format!("sf{index}.pak"));
        if path.is_file() {
            base_paks.push(path);
        }
    }
    let base_pak_count = base_paks.len();
    // The packed layout's base (`base.ofpak`): mounted between the paks (when a folder still has
    // them) and the loose tree, so the loose tree stays the fresher copy.
    let base_pack = root.join(sf_assets::gamedata::BASE_PACK);

    // The recorded base half: PAKs ascending, then the loose tree (ours).
    let add_base = |entries: &mut Vec<MountEntry>| {
        for path in &base_paks {
            let label = path
                .file_name()
                .map(|n| format!("{PAK_DIR}/{}", n.to_string_lossy()))
                .unwrap_or_else(|| path.to_string_lossy().into_owned());
            push_entry(entries, MountKind::BasePak, path.clone(), label, true);
        }
        if base_pack.is_file() {
            push_entry(
                entries,
                MountKind::BasePack,
                base_pack.clone(),
                "base.ofpak (ours: the original's PAK entries)".to_string(),
                false,
            );
        }
        if options.base_tree && root.is_dir() {
            push_entry(
                entries,
                MountKind::BaseTree,
                root.to_path_buf(),
                "base tree (ours: the loose file overlay)".to_string(),
                false,
            );
        }
    };
    // The mod half: per mod, its attested assets.pak then its loose tree (ours).
    let add_mods = |entries: &mut Vec<MountEntry>| {
        for source in discovery.mods() {
            if let Some(pak) = &source.assets_pak {
                push_entry(
                    entries,
                    MountKind::ModAssetsPak,
                    pak.clone(),
                    format!("{} assets.pak", source.name),
                    true,
                );
            }
            if options.loose_trees {
                if let Some(tree) = &source.loose_root {
                    push_entry(
                        entries,
                        MountKind::ModLooseTree,
                        tree.clone(),
                        format!("{} loose tree (ours)", source.name),
                        false,
                    );
                }
            }
        }
    };

    match options.order {
        MountOrder::Recorded => {
            add_base(&mut entries);
            add_mods(&mut entries);
        }
        MountOrder::Inverted => {
            add_mods(&mut entries);
            add_base(&mut entries);
        }
    }

    MountPlan {
        order: options.order,
        entries,
        base_pak_count,
        mod_count: discovery.mods().len(),
    }
}

/// One mount's outcome.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountedEntry {
    pub order: usize,
    pub kind: MountKind,
    pub label: String,
    pub path: PathBuf,
    /// Whether the engine's own boot loop mounts this (base PAKs and mod `assets.pak`).
    pub attested: bool,
    /// The VFS mount id, when the mount succeeded.
    pub mount_id: Option<u32>,
    /// How many keys the mount contributed (including keys a later mount shadows).
    pub keys: usize,
    /// The refusal, when the mount failed. A failed source never aborts the plan.
    pub error: Option<String>,
}

/// A shadowed key: contributed by one mount, served by a later one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Shadowed {
    pub key: String,
    /// The label of the mount that contributed it.
    pub contributor: String,
    /// The label of the mount that serves it in the end.
    pub winner: String,
}

/// The result of applying a plan to a VFS.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MountReport {
    pub order: MountOrder,
    pub entries: Vec<MountedEntry>,
    pub total_keys: usize,
    pub shadowed_total: usize,
    /// A bounded sample of the shadowed keys (the whole list can be large).
    pub shadowed_sample: Vec<Shadowed>,
    /// Mounts that failed, with their reasons.
    pub failures: Vec<String>,
}

impl MountReport {
    /// The mount ids in plan order (the map a script loader needs to tell base from mod).
    pub fn mount_ids(&self) -> Vec<(usize, u32)> {
        self.entries
            .iter()
            .filter_map(|e| e.mount_id.map(|id| (e.order, id)))
            .collect()
    }

    /// The label of the mount serving a key, if any.
    pub fn winner_of(&self, vfs: &Vfs, key: &str) -> Option<String> {
        let mount = vfs.serving_mount(key)?;
        self.entries
            .iter()
            .find(|e| e.mount_id == Some(mount.id))
            .map(|e| e.label.clone())
    }
}

/// Mount every entry of a plan into `vfs`, in plan order.
///
/// A mount that fails is recorded and the walk continues: one unreadable mod must not take the
/// installation down (`AGENTS.md`, rule "No panics on input").
pub fn apply(vfs: &mut Vfs, plan: &MountPlan) -> R<MountReport> {
    let mut entries: Vec<MountedEntry> = Vec::with_capacity(plan.entries.len());
    let mut failures: Vec<String> = Vec::new();
    for entry in &plan.entries {
        let result = match entry.kind {
            MountKind::BasePak | MountKind::ModAssetsPak => vfs.add_pak("", &entry.path),
            MountKind::BasePack => match sf_assets::gamedata::mount_root_pack(vfs, &entry.path, "")
            {
                Some(result) => result,
                None => Err(Error::new(ErrorKind::Io)
                    .context(format!("{} is missing", entry.path.display()))),
            },
            MountKind::BaseTree | MountKind::ModLooseTree => vfs.add_directory("", &entry.path),
            MountKind::ModPackage => crate::package::mount(vfs, "", &entry.path),
        };
        match result {
            Ok(id) => {
                let keys = vfs
                    .mounts()
                    .iter()
                    .find(|m| m.id == id)
                    .map(|m| m.keys.len())
                    .unwrap_or(0);
                entries.push(MountedEntry {
                    order: entry.order,
                    kind: entry.kind,
                    label: entry.label.clone(),
                    path: entry.path.clone(),
                    attested: entry.attested,
                    mount_id: Some(id),
                    keys,
                    error: None,
                });
            }
            Err(e) => {
                let message = e.to_string();
                failures.push(format!("{}: {message}", entry.label));
                entries.push(MountedEntry {
                    order: entry.order,
                    kind: entry.kind,
                    label: entry.label.clone(),
                    path: entry.path.clone(),
                    attested: entry.attested,
                    mount_id: None,
                    keys: 0,
                    error: Some(message),
                });
            }
        }
    }

    // A key contributed by mount i is shadowed when the final index serves it from another
    // mount (precedence is "later mount wins", so the winner has a higher mount id).
    let mut shadowed_total = 0usize;
    let mut shadowed_sample = Vec::new();
    let label_of = |id: u32| {
        entries
            .iter()
            .find(|e| e.mount_id == Some(id))
            .map(|e| e.label.clone())
            .unwrap_or_else(|| format!("mount {id}"))
    };
    for mount in vfs.mounts() {
        for key in &mount.keys {
            let Some(served) = vfs.serving_mount(key) else {
                continue;
            };
            if served.id == mount.id {
                continue;
            }
            shadowed_total = shadowed_total.saturating_add(1);
            if shadowed_sample.len() < SHADOW_SAMPLE {
                shadowed_sample.push(Shadowed {
                    key: key.clone(),
                    contributor: label_of(mount.id),
                    winner: label_of(served.id),
                });
            }
        }
    }

    Ok(MountReport {
        order: plan.order,
        entries,
        total_keys: vfs.key_count(),
        shadowed_total,
        shadowed_sample,
        failures,
    })
}

/// How many (mount, key) pairs a set of mounts shadows, counting only the pairs a mount in
/// `mount_ids` is part of: a key a listed mount contributed and a later mount serves, or a key a
/// listed mount serves over an earlier one. A key two mounts outside the list share (the base
/// PAKs overlapping each other) is the base's own business and is not counted, so mounting a mod
/// over an install reports only what the mod shadows.
pub fn shadowed_by_mounts(vfs: &Vfs, mount_ids: &[u32]) -> usize {
    let mut total = 0usize;
    for mount in vfs.mounts() {
        let contributes_in_set = mount_ids.contains(&mount.id);
        for key in &mount.keys {
            let Some(served) = vfs.serving_mount(key) else {
                continue;
            };
            if served.id == mount.id {
                continue;
            }
            if contributes_in_set || mount_ids.contains(&served.id) {
                total = total.saturating_add(1);
            }
        }
    }
    total
}

/// FNV-1a 64 over a file's bytes, streamed so a large archive is never held in memory. The
/// offset basis and prime are `sf_core::hash`'s, so a whole-file hash equals
/// `sf_core::hash::fnv1a64` of the same bytes.
pub fn hash_file(path: &Path) -> R<(u64, String)> {
    let meta = std::fs::metadata(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("stat {}", path.display()))
            .context(e.to_string())
    })?;
    if meta.len() > MAX_HASH_BYTES {
        return Err(Error::new(ErrorKind::Limit).context(format!(
            "{} is {} bytes; the hash bound is {MAX_HASH_BYTES}",
            path.display(),
            meta.len()
        )));
    }
    let file = std::fs::File::open(path).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("open {}", path.display()))
            .context(e.to_string())
    })?;
    let mut reader = std::io::BufReader::new(file);
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut buf = vec![0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = reader.read(&mut buf).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("read {}", path.display()))
                .context(e.to_string())
        })?;
        if n == 0 {
            break;
        }
        match buf.get(..n) {
            Some(chunk) => h = fnv_continue(h, chunk),
            None => break,
        }
        total = total.saturating_add(n as u64);
    }
    Ok((total, format!("{h:016x}")))
}

/// FNV-1a 64 over a directory's canonical manifest: every regular file, sorted by relative
/// path, fed as `relative-path \0 size`, then its bytes.
pub fn hash_dir(dir: &Path) -> R<(u64, usize, String)> {
    let mut files: Vec<PathBuf> = Vec::new();
    collect_files(dir, &mut files, 0);
    files.sort();
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut bytes = 0u64;
    for path in &files {
        let rel = path
            .strip_prefix(dir)
            .map(|p| p.to_string_lossy().replace('\\', "/"))
            .unwrap_or_else(|_| path.to_string_lossy().into_owned());
        let meta = std::fs::symlink_metadata(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("stat {}", path.display()))
                .context(e.to_string())
        })?;
        if meta.len() > MAX_HASH_BYTES {
            return Err(Error::new(ErrorKind::Limit).context(format!(
                "{} is {} bytes; the hash bound is {MAX_HASH_BYTES}",
                path.display(),
                meta.len()
            )));
        }
        h = fnv_continue(h, rel.as_bytes());
        h = fnv_continue(h, &[0]);
        h = fnv_continue(h, &meta.len().to_le_bytes());
        bytes = bytes.saturating_add(meta.len());
        let file = std::fs::File::open(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("open {}", path.display()))
                .context(e.to_string())
        })?;
        let mut reader = std::io::BufReader::new(file);
        let mut buf = vec![0u8; 64 * 1024];
        loop {
            let n = reader.read(&mut buf).map_err(|e| {
                Error::new(ErrorKind::Io)
                    .context(format!("read {}", path.display()))
                    .context(e.to_string())
            })?;
            if n == 0 {
                break;
            }
            match buf.get(..n) {
                Some(chunk) => h = fnv_continue(h, chunk),
                None => break,
            }
        }
    }
    Ok((bytes, files.len(), format!("{h:016x}")))
}

/// A directory's size and file count without reading a byte of it: one stat per regular file,
/// the same population and the same sum [`hash_dir`] reports, so a caller that only needs the
/// size and the count (a mod list) never reads the install.
pub fn measure_dir(dir: &Path) -> R<(u64, usize)> {
    let mut files: Vec<PathBuf> = Vec::new();
    collect_files(dir, &mut files, 0);
    let mut bytes = 0u64;
    for path in &files {
        let meta = std::fs::symlink_metadata(path).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("stat {}", path.display()))
                .context(e.to_string())
        })?;
        bytes = bytes.saturating_add(meta.len());
    }
    Ok((bytes, files.len()))
}

/// Continue an FNV-1a 64 stream over more bytes (the same recurrence `sf_core::hash` uses, in a
/// form that does not require the whole input at once).
pub(crate) fn fnv_continue(mut h: u64, bytes: &[u8]) -> u64 {
    const PRIME: u64 = 0x0000_0100_0000_01b3;
    for &b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(PRIME);
    }
    h
}

/// Collect regular files under `dir` (depth-bounded, deterministic).
fn collect_files(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth >= 8 || out.len() >= 100_000 {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut children: Vec<PathBuf> = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(ft) = entry.file_type() else { continue };
        if ft.is_dir() {
            children.push(path);
        } else if ft.is_file() {
            out.push(path);
        }
    }
    children.sort();
    for c in children {
        collect_files(&c, out, depth.saturating_add(1));
    }
}

/// The one hash helper used for a source of either shape: `(bytes, files_when_a_dir, hash)`.
pub fn source_hash(path: &Path) -> R<(u64, Option<usize>, String)> {
    if path.is_dir() {
        let (bytes, files, hash) = hash_dir(path)?;
        Ok((bytes, Some(files), hash))
    } else {
        let (bytes, hash) = hash_file(path)?;
        Ok((bytes, None, hash))
    }
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
mod scan_tests {
    use super::*;
    use crate::loadorder::{LoadEntry, LoadList};

    #[test]
    fn a_saved_list_reads_back_and_a_folder_scan_finds_folders_and_packages() {
        let root = std::env::temp_dir().join(format!("sfmod-scan-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("mods/alpha")).unwrap();
        std::fs::create_dir_all(root.join("mods/beta")).unwrap();
        std::fs::write(
            root.join("mods/alpha/sfmod.json"),
            br#"{"id":"alpha","name":"Alpha","version":"1.0"}"#,
        )
        .unwrap();
        std::fs::write(root.join("mods/notes.txt"), b"x").unwrap();
        let found = scan_mod_folder(&root.join("mods"));
        assert_eq!(found.len(), 2);
        assert_eq!(
            found[0].manifest.as_ref().map(|m| m.id.as_str()),
            Some("alpha")
        );
        assert!(found[1].manifest.is_none());
        assert!(scan_mod_folder(&root.join("missing")).is_empty());

        let list = LoadList {
            entries: vec![
                LoadEntry {
                    id: "beta".into(),
                    path: "mods/beta".into(),
                    enabled: false,
                },
                LoadEntry {
                    id: "alpha".into(),
                    path: "mods/alpha".into(),
                    enabled: true,
                },
            ],
        };
        list.save(&root).unwrap();
        assert_eq!(LoadList::load(&root).unwrap().unwrap(), list);
        let _ = std::fs::remove_dir_all(&root);
    }
}
