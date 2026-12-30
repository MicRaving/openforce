// SPDX-License-Identifier: GPL-3.0-or-later
//! The runtime mod set: the one entry the game calls when it loads its data and mounts its files.
//!
//! # One value, three steps
//!
//! A run's mods are a single [`ModSet`], resolved once per load from the **mount root** — the
//! folder `mods.json` sits in ([`mods_root`]: `OPENFORCE_MODS_ROOT` when set, else the install,
//! the same rule the tuning layer uses). The set does the three things the layers below can do
//! separately, in the order that makes them one mod set rather than three features:
//!
//! 1. **Plan** — [`crate::LoadPlan`] validates `mods.json` and orders its mods (`docs/MODS.md`
//!    §3a). [`ModSet::resolve`] never fails: an absent list is the empty set, an invalid list is
//!    the empty set with every problem in [`ModSet::notes`], so a caller that only wants "the
//!    data" can never be surprised by a `Result`.
//! 2. **Merge** — [`ModSet::load_database`] reads `GameData.cff` and folds every mod's
//!    `data/<chunk>.json` over it through [`LoadPlan::merge_overlays`] (per row, per field, the
//!    later mod wins). With an empty set it returns exactly what [`sf_data::Database::load`]
//!    returns — no merge runs at all.
//! 3. **Mount** — [`ModSet::mount`] adds each mod's file tree after whatever the caller already
//!    mounted (the paks), so the later mount wins: a mod's `script/<path>.lua` shadows the base
//!    copy and its `texture/`, `sound/` and `assets.pak` entries do the same (`docs/MODS.md` §4).
//!
//! # The empty set is the plain game
//!
//! No `mods.json` (or a list that loads nothing) is not an empty merge: [`ModSet::is_empty`] is
//! true, [`ModSet::load_database`] is the install's own file and [`ModSet::mount`] mounts
//! nothing. A run without mods therefore reads the same bytes a build before this module did.
//!
//! # The mod-set hash
//!
//! [`ModSet::hash`] is a stable FNV-1a 64 over the set's identity: for every mod in load order,
//! its id, its version and the hash of its folder's files (the canonical walk
//! [`crate::hash_dir`] makes: relative path, size, bytes). A folder's own location is not part of
//! it, so moving a mod folder keeps the hash and editing one file changes it. The **empty set's
//! hash is the empty string**, which says "no mod set" rather than naming a set that is not
//! there; every non-empty set has sixteen hex digits.
//!
//! It is computed **on demand**, not when the set is resolved: a package's file hash comes from
//! the index's `stream` line ([`crate::ModFiles::hash`]), and a package made before that line is
//! read once per process — neither belongs on the path from a start to the main menu.

use crate::discover::{
    apply, shadowed_by_mounts, MountEntry, MountKind, MountPlan, ASSETS_PAK_NAME,
    LOOSE_PAYLOAD_DIR, MOUNT_ORDER_RECORDED,
};
use crate::loadorder::LoadPlan;
use crate::modfiles::ModFiles;
use crate::scripts::{MAX_SCRIPT_BYTES, SCRIPT_PREFIX};
use crate::variant::Variant;
use sf_core::hash::fnv1a64;
use sf_data::Database;
use sf_io::vfs::Vfs;
use std::path::{Path, PathBuf};

/// The rule in one line, so a report never travels without it.
pub const RUNTIME_RULE: &str = "a run loads mods.json's mods in file order, merges each mod's \
data/<chunk>.json over GameData.cff (per row, per field, the later mod wins) and mounts each \
mod's tree after the base (the later mount wins); no list is the plain game";

/// One add-on definition of a platform (`RESTORE-01-2`, `docs/MODS.md` 4a): the layer and the
/// position its private npc id derives from (`sf_scriptapi::loader::ADDON_NPC_BASE + id`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct AddonLayer {
    /// The position among the platform's add-on entries, in key order, on or off
    /// ([`ModSet::addon_layers`]): a layer that is switched on or off moves no other layer's id,
    /// so a save's machine names the same definition when it comes back.
    pub id: u32,
    /// The script key the VFS serves (`script/...lua`).
    pub key: String,
    /// Whether the player's stored option (else the manifest default) has the layer on.
    pub enabled: bool,
}

/// `(stamp of the folder's files, hash of their bytes, how many times it was hashed)` per mod
/// folder or package file.
type HashCache = std::collections::HashMap<PathBuf, (u64, String, u64)>;

/// A mod's corrections of OpenForce's own texts (`sf_ui::own_text::OVERRIDE_PATH`, `ui/text/
/// own_text.json`): label strings only, never a game contribution. A mod whose only extra file is
/// this one, with every option off, is still inert (`ModSet::counts`). sf-mod cannot depend on
/// sf-ui (the layers), so the path is spelled here; keep it in step with `own_text::OVERRIDE_PATH`.
const MOD_TEXT_OVERRIDE: &str = "ui/text/own_text.json";

/// The options (mod id, key) the program itself reads for the game, bound to no file of the mod:
/// "Play versus maps solo" (RESTORE-02-33). An option bound to nothing and not listed here changes
/// nothing in the game (MODREPO-01-162).
const PROGRAM_OPTIONS: &[(&str, &str)] = &[("restored-content", "versus-solo")];

fn hash_cache() -> &'static std::sync::Mutex<HashCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<HashCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(HashCache::new()))
}

/// `(stamp of the folder's files, gameplay identity)` per mod folder or package file: the
/// identity reads every gameplay file's bytes, so it is computed once per unchanged source.
type GameplayCache = std::collections::HashMap<PathBuf, (u64, String)>;

fn gameplay_cache() -> &'static std::sync::Mutex<GameplayCache> {
    static CACHE: std::sync::OnceLock<std::sync::Mutex<GameplayCache>> = std::sync::OnceLock::new();
    CACHE.get_or_init(|| std::sync::Mutex::new(GameplayCache::new()))
}

/// The gameplay identity of one source (MOD-02-54): the logical key (lower case, `/`) and the
/// content hash of every file that changes gameplay ([`crate::apply::path_changes_gameplay`]),
/// sorted, hashed. The container form, the manifest and the converted asset bytes are never part
/// of it, so a legacy folder and the converted package of the same files answer alike.
fn gameplay_identity(directory: &Path) -> Result<String, String> {
    let stamp = tree_stamp(directory);
    if let Ok(cache) = gameplay_cache().lock() {
        if let Some((cached, identity)) = cache.get(directory) {
            if *cached == stamp {
                return Ok(identity.clone());
            }
        }
    }
    let files = ModFiles::open(directory)?;
    let mut lines: Vec<String> = Vec::new();
    for rel in files.all_files()? {
        if !crate::apply::path_changes_gameplay(&rel) {
            continue;
        }
        let key = sf_io::vfs::normalise(&rel);
        let Some(bytes) = files.read_limited(&rel, crate::discover::MAX_HASH_BYTES)? else {
            continue;
        };
        lines.push(format!("{key}\0{:016x}", fnv1a64(&bytes)));
    }
    lines.sort();
    let identity = format!("{:016x}", fnv1a64(lines.join("\n").as_bytes()));
    if let Ok(mut cache) = gameplay_cache().lock() {
        cache.insert(directory.to_path_buf(), (stamp, identity.clone()));
    }
    Ok(identity)
}

/// How many times [`ModSet::resolve`] has hashed the files of directory in this process (a cache
/// hit does not count): the cache's proof.
pub fn mod_hashes_computed(directory: &Path) -> u64 {
    hash_cache()
        .lock()
        .ok()
        .and_then(|cache| cache.get(directory).map(|e| e.2))
        .unwrap_or(0)
}

/// A cheap stamp of a mod's files: every file's relative path, size and write time, no bytes. It
/// changes whenever a file is added, removed, resized or rewritten, which is when the cached hash
/// of the bytes stops being true.
fn tree_stamp(root: &Path) -> u64 {
    fn walk(dir: &Path, rel: &str, out: &mut Vec<String>) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = rel_join(rel, &name);
            match entry.metadata() {
                Ok(m) if m.is_dir() => walk(&entry.path(), &path, out),
                Ok(m) => out.push(stamp_line(&path, &m)),
                Err(_) => out.push(format!("{path} ?")),
            }
        }
    }
    fn rel_join(rel: &str, name: &str) -> String {
        if rel.is_empty() {
            name.to_string()
        } else {
            format!("{rel}/{name}")
        }
    }
    fn stamp_line(path: &str, m: &std::fs::Metadata) -> String {
        let nanos = m
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos());
        format!("{path} {} {nanos}", m.len())
    }
    let mut lines: Vec<String> = Vec::new();
    match std::fs::metadata(root) {
        Ok(m) if m.is_dir() => walk(root, "", &mut lines),
        Ok(m) => lines.push(stamp_line("", &m)),
        Err(_) => {}
    }
    lines.sort_unstable();
    fnv1a64(lines.join("\n").as_bytes())
}

/// The hash of a mod's files ([`ModFiles::hash`]), computed once per unchanged mod: a run resolves
/// the set many times (the sim, the sound, the loading screen each ask), and hashing every byte of
/// every mod each time is the cost this removes. A changed file changes the stamp and the hash is
/// computed again. A package answers from its index (`ModFiles::hash`), so this costs no payload
/// read for a package built by [`crate::package::build`].
fn cached_hash(directory: &Path) -> Result<String, String> {
    let stamp = tree_stamp(directory);
    if let Ok(cache) = hash_cache().lock() {
        if let Some((cached, hash, _)) = cache.get(directory) {
            if *cached == stamp {
                return Ok(hash.clone());
            }
        }
    }
    let (_bytes, _files, hash) = ModFiles::open(directory).and_then(|files| files.hash())?;
    if let Ok(mut cache) = hash_cache().lock() {
        let times = cache.get(directory).map_or(0, |e| e.2) + 1;
        cache.insert(directory.to_path_buf(), (stamp, hash.clone(), times));
    }
    Ok(hash)
}

/// The hash of the mod's files, as [`cached_hash`] gives it, without failing a caller that only
/// wants an identity: a mod whose files cannot be read hashes to `unreadable`, a stable value a
/// save or a report can carry. (Before this, such a mod was dropped from the set; the plan's own
/// checks decide what loads, not the hash.)
fn content_hash(directory: &Path) -> String {
    cached_hash(directory).unwrap_or_else(|_| "unreadable".to_string())
}

/// The folder a run reads `mods.json` from: `OPENFORCE_MODS_ROOT` when it is set and non-empty,
/// else `install` (the mount root, which holds `pak/` and `data/`). **Absolute**
/// (MODREPO-01-76): a relative root is made absolute against the working directory here,
/// once, so every later join is single — the setup canonicalises the same way before it
/// writes any `.repo` file under the root.
pub fn mods_root(install: &Path) -> PathBuf {
    let raw = std::env::var_os("OPENFORCE_MODS_ROOT")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| install.to_path_buf());
    if raw.is_absolute() {
        raw
    } else {
        std::path::absolute(&raw).unwrap_or(raw)
    }
}

/// The player's stored mod options as the process started with them (`"<mod id>.<key>"`, the
/// settings file's `Mods.<id>.<key>`): the values a bound overlay folder is merged by
/// (`ModManifest::overlays`). **Set once**: the first call wins and later ones are ignored, so a
/// change made on the Mods page while the game runs is never half-applied - the database, the
/// set's identity and a save's record all read the same snapshot, and the change takes effect
/// at the next start.
static STORED_OPTIONS: std::sync::OnceLock<std::collections::BTreeMap<String, i32>> =
    std::sync::OnceLock::new();

/// Record the process's stored mod options (see [`stored_option`]). Returns whether this call
/// set them (`false`: they were already set, and the earlier values stay).
pub fn set_stored_options(values: std::collections::BTreeMap<String, i32>) -> bool {
    STORED_OPTIONS.set(values).is_ok()
}

/// The stored value of option `key` of mod `mod_id` from the process snapshot
/// ([`set_stored_options`]); `None` when none was recorded (the manifest's default applies).
pub fn stored_option(mod_id: &str, key: &str) -> Option<i32> {
    STORED_OPTIONS
        .get()
        .and_then(|m| m.get(&format!("{mod_id}.{key}")).copied())
}

/// One script a mod carries: the mod, the script's key (`script/<path>.lua`, lower case, the key
/// the VFS would serve it under) and its bytes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModScript {
    pub mod_id: String,
    pub key: String,
    pub bytes: Vec<u8>,
}

/// One mod the set holds, with the facts its report and the hash need.
#[derive(Clone, Debug, PartialEq, Eq)]
struct LoadedMod {
    /// Position in the load order (`0` loads first).
    order: usize,
    id: String,
    /// The version as written (`0` when the folder has no manifest).
    version: String,
    directory: PathBuf,
    /// The identity a session layer carries (a cheap tree/file identity), or empty for a mod of
    /// `mods.json`: its content hash is computed on demand ([`ModSet::hash`]), so resolving the
    /// set does not read a package's payload.
    hash: String,
}

/// One mod as the LAN mod-set identity and the `ModList` see it (MODREPO-01-138, -139): its id,
/// version and per-mod content hash (the `stream` hash of a package).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModIdentity {
    pub id: String,
    pub version: String,
    pub mod_hash: String,
    /// The options that change the game, by key in key order, each with its value, on or off
    /// (MODREPO-01-162).
    pub options: Vec<(String, i32)>,
    /// The mod is enabled and changes nothing as its options stand: it is no difference by itself,
    /// but a peer with one of its options on is told which.
    pub inert: bool,
}

/// A run's mod set: the validated plan, the mods and the hash.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModSet {
    mount_root: PathBuf,
    /// The validated load order (`mods` empty when the list does not load).
    plan: LoadPlan,
    mods: Vec<LoadedMod>,
    notes: Vec<String>,
    /// The game variant (overhaul) the session plays, mounted first under the mods.
    variant: Option<Variant>,
    /// How many of the first `mods` are the session's layers (the variant's and the campaign's).
    session_layers: usize,
    /// Option values this set was given directly ([`ModSet::with_option`]); they win over the
    /// process snapshot. A tool or a test that merges with chosen options uses it.
    options: std::collections::BTreeMap<String, i32>,
}

impl ModSet {
    /// This set with option `key` of mod `mod_id` at `value` (instead of the process's stored
    /// value or the manifest's default): the database [`ModSet::load_database`] merges, the
    /// hash and the labels follow it.
    #[must_use]
    pub fn with_option(mut self, mod_id: &str, key: &str, value: i32) -> ModSet {
        self.options.insert(format!("{mod_id}.{key}"), value);
        self
    }

    /// This set with the option values the settings file holds now (`"<mod id>.<key>"`), as the next
    /// map load reads them. An option bound to an overlay folder keeps the process's snapshot: the
    /// database was merged with that one, and a change of it counts at the next start.
    #[must_use]
    pub fn with_current_options(
        mut self,
        current: &std::collections::BTreeMap<String, i32>,
    ) -> ModSet {
        let merged: Vec<String> = self
            .overlay_options()
            .into_iter()
            .map(|(id, key, _)| format!("{id}.{key}"))
            .collect();
        for (key, value) in current {
            if !merged.contains(key) {
                self.options.insert(key.clone(), *value);
            }
        }
        self
    }

    /// The stored value of an option: given to this set, else the process snapshot.
    fn stored(&self, mod_id: &str, key: &str) -> Option<i32> {
        self.options
            .get(&format!("{mod_id}.{key}"))
            .copied()
            .or_else(|| stored_option(mod_id, key))
    }

    /// Each bound overlay folder of the set's mods with whether its option is on:
    /// `(mod id, option key, on)`, in load order then manifest order.
    pub fn overlay_options(&self) -> Vec<(String, String, bool)> {
        let mut out = Vec::new();
        for m in &self.mods {
            let Ok(files) = ModFiles::open(&m.directory) else {
                continue;
            };
            let Ok(Some(manifest)) = files.manifest() else {
                continue;
            };
            for binding in &manifest.overlays {
                let Some(option) = manifest.options.iter().find(|o| o.key == binding.option) else {
                    continue;
                };
                let on =
                    option.clamp(self.stored(&m.id, &option.key).unwrap_or(option.default)) != 0;
                out.push((m.id.clone(), option.key.clone(), on));
            }
        }
        out
    }

    /// What a save records beside a mod's id for each bound overlay option that is **on**:
    /// `"<mod id> (option <key>)"`. The save's mismatch warning lists these with the mods, so a
    /// save made with an option on and loaded with it off names that option.
    pub fn overlay_labels(&self) -> Vec<String> {
        self.overlay_options()
            .into_iter()
            .filter(|(_, _, on)| *on)
            .map(|(id, key, _)| format!("{id} (option {key})"))
            .collect()
    }

    /// Resolve the set a mount root declares, with the game variant the process plays
    /// ([`crate::variant::active_id`]). Never fails: an absent `mods.json` is the empty set, an
    /// invalid one is the empty set with the problems in [`ModSet::notes`].
    pub fn resolve(mount_root: &Path) -> ModSet {
        Self::resolve_session(
            mount_root,
            crate::variant::active_id().as_deref(),
            crate::variant::campaign_payload().as_deref(),
        )
    }

    /// [`ModSet::resolve`] for an explicit game variant (`None`: the original game).
    pub fn resolve_with(mount_root: &Path, variant: Option<&str>) -> ModSet {
        Self::resolve_session(mount_root, variant, None)
    }

    /// The set of one session (MOD-02-33, -40): the layers a variant and a campaign contribute
    /// are the **base** of the set, in this order, the later one winning: the variant's `game\`
    /// tree and its `.ofpak` files, then the campaign's `.ofpak` files; the mods of `mods.json`
    /// follow and win over all of them. Nothing of a session outlives it: the original game
    /// is the set resolved with neither.
    pub fn resolve_session(
        mount_root: &Path,
        variant: Option<&str>,
        campaign: Option<&Path>,
    ) -> ModSet {
        let mut set = Self::resolve_plan(mount_root);
        let mut layers: Vec<LoadedMod> = Vec::new();
        let layer = |id: String, version: &str, directory: PathBuf| -> LoadedMod {
            let hash = if directory.is_dir() {
                crate::variant::tree_identity(&directory)
            } else {
                crate::variant::file_identity(&directory)
            };
            LoadedMod {
                order: 0,
                id,
                version: version.to_string(),
                directory,
                hash,
            }
        };
        if let Some(id) = variant {
            match crate::variant::find(mount_root, id) {
                Some(found) => {
                    layers.push(layer(
                        found.marker(),
                        &found.version,
                        found.game_dir.clone(),
                    ));
                    // A package overhaul has no `overrides` folder: the package is the layer.
                    let extra = if found.is_package() {
                        Vec::new()
                    } else {
                        crate::variant::override_paks(&found.dir)
                    };
                    for pak in extra {
                        let name = pak
                            .file_stem()
                            .map(|s| s.to_string_lossy().into_owned())
                            .unwrap_or_default();
                        layers.push(layer(
                            format!("{}#{name}", found.marker()),
                            &found.version,
                            pak,
                        ));
                    }
                    set.variant = Some(found);
                }
                None => set.notes.push(format!(
                    "game variant \"{id}\" is not installed under {}; the original game runs",
                    mount_root.join("mods").display()
                )),
            }
        }
        // A campaign imported as one package (`<mods>\<id>.ofpak`, `docs/MODS.md` 9) is its own
        // layer: its converted textures, models and audio belong to its session.
        if let Some(pack) = campaign.filter(|p| p.is_file() && crate::campaign::is_pack_path(p)) {
            let name = pack
                .file_stem()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            layers.push(layer(format!("campaign:{name}"), "0", pack.to_path_buf()));
        }
        if let Some(payload) = campaign.filter(|p| p.is_dir()) {
            let folder = payload
                .file_name()
                .map(|s| s.to_string_lossy().into_owned())
                .unwrap_or_default();
            for pak in crate::variant::override_paks(payload) {
                let name = pak
                    .file_stem()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                layers.push(layer(format!("campaign:{folder}#{name}"), "0", pak));
            }
        }
        if layers.is_empty() {
            return set;
        }
        let count = layers.len();
        for m in &mut set.mods {
            m.order += count;
        }
        for (i, l) in layers.iter_mut().enumerate() {
            l.order = i;
        }
        layers.append(&mut set.mods);
        set.mods = layers;
        set.session_layers = count;
        set
    }

    /// The database a session's layers carry (`data\GameData.cff` of the last layer that has
    /// one), read from a folder or a pack. `None`: no layer has one, the install's is the base.
    fn session_database(&self) -> Option<Result<Database, String>> {
        for m in self.mods.iter().take(self.session_layers).rev() {
            let Ok(files) = ModFiles::open(&m.directory) else {
                continue;
            };
            match files.read_limited("data/GameData.cff", 1 << 31) {
                Ok(Some(bytes)) => {
                    return Some(
                        Database::parse(&bytes)
                            .map(|mut db| {
                                db.path = format!("{} (data/GameData.cff)", m.directory.display());
                                db
                            })
                            .map_err(|e| format!("{}: {e}", m.directory.display())),
                    );
                }
                Ok(None) => {}
                Err(e) => return Some(Err(format!("{}: {e}", m.directory.display()))),
            }
        }
        None
    }

    /// The session's own entries for a save's mod list: `overhaul:<id>` and `campaign:<folder>`,
    /// once each (a layer's `.ofpak` files are the same entry), first in the list.
    pub fn session_ids(&self) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for m in self.mods.iter().take(self.session_layers) {
            let entry = m.id.split('#').next().unwrap_or(&m.id).to_string();
            if !out.contains(&entry) {
                out.push(entry);
            }
        }
        out
    }

    /// The set's converted assets as lookup layers, **highest priority first** (the last mod of
    /// the load order, then the campaign's, then the variant's): each package or folder is read
    /// under the curated folder's own names (`textures/<stem>.ktx2`, `textures_hd/<stem>.ktx2`,
    /// `models_hd/<stem>.glb`, `audio/sound/<name>.opus`; `docs/MODS.md` 9). A folder only
    /// counts when it holds one of those folders. See [`sf_assets::gamedata::set_layers`].
    pub fn asset_layers(&self) -> Vec<std::sync::Arc<dyn sf_assets::FileSource>> {
        let mut out: Vec<std::sync::Arc<dyn sf_assets::FileSource>> = Vec::new();
        for m in self.mods.iter().rev() {
            if ModFiles::is_package_path(&m.directory) {
                if m.directory.is_file() {
                    if let Some(source) = sf_assets::ArchiveSource::open(&m.directory) {
                        out.push(std::sync::Arc::new(source));
                    }
                }
                continue;
            }
            for base in [m.directory.join(LOOSE_PAYLOAD_DIR), m.directory.clone()] {
                if base.is_dir()
                    && sf_assets::gamedata::FOLDER_PACKS
                        .iter()
                        .any(|folder| base.join(folder).is_dir())
                {
                    out.push(std::sync::Arc::new(sf_assets::LooseFolder::new(base)));
                }
            }
        }
        out
    }

    /// Hand the set's [`ModSet::asset_layers`] to the loaders of the curated folder: from now on
    /// every texture, HD model and audio lookup tries them first. The app calls it when the set
    /// changes (boot, a session starting, the menu ending it): the plain game is the set with no
    /// layers.
    pub fn register_asset_layers(&self) {
        sf_assets::gamedata::set_layers(self.asset_layers());
    }

    /// Mount the set's converted audio into the sound `vfs`, over what is mounted there: each
    /// layer's `audio/` entries at the root (`audio/sound/x.opus` serves `sound/x.opus`), the
    /// later layer winning. Returns the problems a run should log.
    pub fn mount_audio(&self, vfs: &mut Vfs) -> Vec<String> {
        let mut notes = Vec::new();
        for m in &self.mods {
            if ModFiles::is_package_path(&m.directory) {
                if let Some(Err(e)) =
                    sf_assets::gamedata::mount_archive_folder(vfs, &m.directory, "audio", "")
                {
                    notes.push(format!("mods: {} audio: {e}", m.id));
                }
                continue;
            }
            for base in [m.directory.join(LOOSE_PAYLOAD_DIR), m.directory.clone()] {
                let audio = base.join("audio");
                if audio.is_dir() {
                    if let Err(e) = vfs.add_directory("", &audio) {
                        notes.push(format!("mods: {} audio: {e}", m.id));
                    }
                }
            }
        }
        notes
    }

    /// The game variant this set plays, when it plays one.
    pub fn variant(&self) -> Option<&Variant> {
        self.variant.as_ref()
    }

    fn resolve_plan(mount_root: &Path) -> ModSet {
        let mut notes: Vec<String> = Vec::new();
        let plan = match LoadPlan::build(mount_root) {
            Ok(Ok(plan)) => plan,
            Ok(Err(errors)) => {
                notes.push(format!(
                    "{}: the mod list does not load ({} problem(s)); no mods are loaded",
                    mount_root.join(crate::loadorder::LOAD_LIST_NAME).display(),
                    errors.len()
                ));
                notes.extend(
                    errors
                        .iter()
                        .map(|e| format!("mods.json: {}", e.describe())),
                );
                return ModSet {
                    mount_root: mount_root.to_path_buf(),
                    plan: LoadPlan::default(),
                    mods: Vec::new(),
                    notes,
                    variant: None,
                    session_layers: 0,
                    options: Default::default(),
                };
            }
            Err(reason) => {
                notes.push(format!("mods.json: {reason}; no mods are loaded"));
                return ModSet {
                    mount_root: mount_root.to_path_buf(),
                    plan: LoadPlan::default(),
                    mods: Vec::new(),
                    notes,
                    variant: None,
                    session_layers: 0,
                    options: Default::default(),
                };
            }
        };
        // An absent list is not a note: it is the plain game (the plan says so in its own note,
        // and a run without mods prints nothing). Everything else the plan noticed — a disabled
        // entry, a folder with no manifest — is worth showing.
        if plan.list_path.is_some() || !plan.mods.is_empty() {
            notes.extend(plan.notes.iter().cloned());
        }
        let mut mods: Vec<LoadedMod> = Vec::with_capacity(plan.mods.len());
        for planned in &plan.mods {
            // The plan already opened the mod (the manifest it read); this open is the cached one
            // and reads nothing, so a package that no longer opens is dropped here, at the cost of
            // its index, not its payload. The content hash is left for `ModSet::hash`.
            if let Err(e) = ModFiles::open(&planned.directory) {
                notes.push(format!(
                    "mod \"{}\": cannot open {}: {e}",
                    planned.id,
                    planned.directory.display()
                ));
                continue;
            }
            mods.push(LoadedMod {
                order: planned.order,
                id: planned.id.clone(),
                version: planned.version.to_string(),
                directory: planned.directory.clone(),
                hash: String::new(),
            });
        }
        ModSet {
            mount_root: mount_root.to_path_buf(),
            plan,
            mods,
            notes,
            variant: None,
            session_layers: 0,
            options: Default::default(),
        }
    }

    /// No mods: the database is the install's own and nothing is mounted.
    pub fn is_empty(&self) -> bool {
        self.mods.is_empty()
    }

    /// The mod ids in load order.
    pub fn ids(&self) -> Vec<String> {
        self.mods.iter().map(|m| m.id.clone()).collect()
    }

    /// What an author or the run log should see: the load-order notes (a disabled entry, a
    /// folder with no manifest) and every problem of a list that does not load. An absent list
    /// says nothing: it is the plain game.
    pub fn notes(&self) -> &[String] {
        &self.notes
    }

    /// The stable mod-set hash (see the module doc): the empty string for the empty set, else
    /// sixteen hex digits. **Computed on demand**: a session layer's cheap identity is already
    /// known, and a mod of `mods.json` hashes its files now — for a package built by
    /// [`crate::package::build`] that is the index's `stream` line, so no entry is read. Callers
    /// are a save, the options page and a report; the boot does not ask, because hashing a package
    /// made before the `stream` line means reading every entry of it.
    pub fn hash(&self) -> String {
        // An inert mod (every contribution bound to an option that is off) is no difference
        // ([`ModSet::counts`]): it is left out, and the others are numbered as if it were absent.
        let counted: Vec<LoadedMod> = self
            .mods
            .iter()
            .filter(|m| self.counts_loaded(m))
            .cloned()
            .enumerate()
            .map(|(i, mut m)| {
                m.order = i;
                m
            })
            .collect();
        if counted.is_empty() {
            return String::new();
        }
        let hashes: Vec<String> = counted
            .iter()
            .map(|m| {
                if m.hash.is_empty() {
                    content_hash(&m.directory)
                } else {
                    m.hash.clone()
                }
            })
            .collect();
        // A bound overlay option is part of the identity: a peer with it on must differ from one
        // with it off, whatever the folder's files are. Only mods that bind an option carry it,
        // so a set without bound overlays hashes as before.
        let mut canonical_extra: Vec<String> = vec![String::new(); counted.len()];
        for (id, key, on) in self.overlay_options() {
            if let Some(at) = counted.iter().position(|m| m.id == id) {
                if let Some(slot) = canonical_extra.get_mut(at) {
                    slot.push_str(&format!("overlay:{key}={}\n", u8::from(on)));
                }
            }
        }
        mod_set_hash_with(&counted, &hashes, &canonical_extra)
    }

    /// Whether the mod `id` counts towards the set's identity: the hash, the ids a save records and
    /// the mismatch warning. A mod that contributes nothing under its current option values is inert
    /// and does not (owner 2026-12-02: all switches off is no difference). An id the set does not
    /// hold counts.
    pub fn counts(&self, id: &str) -> bool {
        self.mods
            .iter()
            .find(|m| m.id == id)
            .is_none_or(|m| self.counts_loaded(m))
    }

    /// The ids of the mods that count ([`ModSet::counts`]), in load order.
    pub fn counted_ids(&self) -> Vec<String> {
        self.mods
            .iter()
            .filter(|m| self.counts_loaded(m))
            .map(|m| m.id.clone())
            .collect()
    }

    /// The rule behind [`ModSet::counts`], computed from the mod's own content and the option
    /// values in force (never from a flag the mod declares): a session layer (a variant or a
    /// campaign) always counts; so does a mod with no manifest or no options, one with any option
    /// on (stored value, else its default), and one with any file that no off option binds - a
    /// data file outside the bound overlay folders, a script that is not an add-on script, any
    /// other file. Only a mod whose every file is the manifest, an add-on script or a bound overlay
    /// file, with every option off, is inert.
    fn counts_loaded(&self, m: &LoadedMod) -> bool {
        if m.order < self.session_layers {
            return true;
        }
        let Ok(files) = ModFiles::open(&m.directory) else {
            return true;
        };
        let Ok(Some(manifest)) = files.manifest() else {
            return true;
        };
        if manifest.options.is_empty() {
            return true;
        }
        let on = manifest
            .options
            .iter()
            .any(|o| o.clamp(self.stored(&m.id, &o.key).unwrap_or(o.default)) != 0);
        if on {
            return true;
        }
        let Ok(all) = files.all_files() else {
            return true;
        };
        let unbound = unbound_files(&manifest, &all).count();
        unbound > 0
    }

    /// Attach extra notes to this set (the boot's transaction-recovery notes, MODREPO-01-88),
    /// so [`ModSet::notes`] carries them beside the load-order notes.
    #[must_use]
    pub fn with_notes(mut self, notes: impl IntoIterator<Item = String>) -> ModSet {
        self.notes.extend(notes);
        self
    }

    /// Whether `m` can change the game at all, and if so whether it does as its options stand
    /// (`Some(true)`): the **LAN** mod-set identity's rule (owner 2026-12-20, MODREPO-01-160, -162).
    /// `None` for a pure visual/audio mod: players may differ in those freely. A session layer
    /// always counts. A mod counts with a gameplay option on, or with a gameplay file
    /// ([`crate::apply::path_changes_gameplay`]) that no option binds; a presentation option never
    /// makes it count.
    fn gameplay_state(&self, m: &LoadedMod) -> Option<bool> {
        if m.order < self.session_layers {
            return Some(true);
        }
        let Ok(files) = ModFiles::open(&m.directory) else {
            return Some(true);
        };
        let Ok(all) = files.all_files() else {
            return Some(true);
        };
        let manifest = files.manifest().ok().flatten();
        let kind = manifest.as_ref().map(|man| man.kind).unwrap_or_default();
        let options = self.gameplay_options(m);
        let option_on = options.iter().any(|(_, v)| *v != 0);
        if options.is_empty() && !crate::apply::changes_gameplay(kind, &all) {
            return None;
        }
        let Some(manifest) = manifest else {
            return Some(true);
        };
        let whole = matches!(
            kind,
            crate::manifest::ModKind::Campaign | crate::manifest::ModKind::Overhaul
        );
        Some(
            option_on
                || unbound_files(&manifest, &all)
                    .any(|rel| whole || crate::apply::path_changes_gameplay(rel)),
        )
    }

    fn gameplay_loaded(&self, m: &LoadedMod) -> bool {
        self.gameplay_state(m) == Some(true)
    }

    /// The options of `m` that change the game, with their values in force, in key order
    /// (MODREPO-01-162). Decided by what an option binds, never by a flag the mod declares: an
    /// add-on script, an overlay folder of database records, or the program's own list
    /// ([`PROGRAM_OPTIONS`]). Any other option is presentation.
    fn gameplay_options(&self, m: &LoadedMod) -> Vec<(String, i32)> {
        let manifest = ModFiles::open(&m.directory)
            .ok()
            .and_then(|files| files.manifest().ok().flatten());
        let Some(manifest) = manifest else {
            return Vec::new();
        };
        let mut out: Vec<(String, i32)> = manifest
            .options
            .iter()
            .filter(|o| {
                manifest.addons.iter().any(|a| a.option == o.key)
                    || manifest.overlays.iter().any(|b| b.option == o.key)
                    || PROGRAM_OPTIONS.contains(&(m.id.as_str(), o.key.as_str()))
            })
            .map(|o| {
                let value = self.stored(&m.id, &o.key).unwrap_or(o.default);
                (o.key.clone(), o.clamp(value))
            })
            .collect();
        out.sort();
        out
    }

    fn per_mod_hash(&self, m: &LoadedMod) -> String {
        if m.hash.is_empty() {
            content_hash(&m.directory)
        } else {
            m.hash.clone()
        }
    }

    /// The per-mod hash of the **gameplay** identity ([`gameplay_identity`], MOD-02-54): the
    /// files that change gameplay, by logical path and content, never the container form or the
    /// converted asset bytes. A source whose gameplay files cannot be read falls back to
    /// [`ModSet::per_mod_hash`] (it is named by the caller's notes, not guessed).
    fn per_mod_gameplay_hash(&self, m: &LoadedMod) -> String {
        gameplay_identity(&m.directory).unwrap_or_else(|_| self.per_mod_hash(m))
    }

    /// The gameplay mods of the set that count, in load order, with their per-mod hash: the base
    /// for [`ModSet::gameplay_hash`] (MODREPO-01-139, -160).
    pub fn gameplay_mods(&self) -> Vec<ModIdentity> {
        let mut mods = self.lan_mods();
        mods.retain(|m| !m.inert);
        mods
    }

    /// Every enabled mod that can change the game, in load order, with its options: the entries a
    /// host sends in its `ModList`. One that changes nothing as its options stand is `inert`.
    pub fn lan_mods(&self) -> Vec<ModIdentity> {
        self.mods
            .iter()
            .filter_map(|m| {
                let counts = self.gameplay_state(m)?;
                Some(ModIdentity {
                    id: m.id.clone(),
                    version: m.version.clone(),
                    mod_hash: self.per_mod_gameplay_hash(m),
                    options: self.gameplay_options(m),
                    inert: !counts,
                })
            })
            .collect()
    }

    /// The gameplay mod-set identity (owner 2026-12-20, MODREPO-01-138, -160): the hash of only
    /// the mods that change game behaviour, in load order, same canonical form as
    /// [`ModSet::hash`]; the empty string when no gameplay mod counts (folds to 0 on the LAN).
    /// Every gameplay option that is not 0 is part of it with its value (MODREPO-01-162).
    pub fn gameplay_hash(&self) -> String {
        let counted: Vec<LoadedMod> = self
            .mods
            .iter()
            .filter(|m| self.gameplay_loaded(m))
            .cloned()
            .collect();
        if counted.is_empty() {
            return String::new();
        }
        let hashes: Vec<String> = counted
            .iter()
            .map(|m| self.per_mod_gameplay_hash(m))
            .collect();
        let extra: Vec<String> = counted
            .iter()
            .map(|m| {
                self.gameplay_options(m)
                    .into_iter()
                    .filter(|(_, value)| *value != 0)
                    .map(|(key, value)| format!("option:{key}={value}\n"))
                    .collect()
            })
            .collect();
        let numbered: Vec<LoadedMod> = counted
            .into_iter()
            .enumerate()
            .map(|(order, m)| LoadedMod { order, ..m })
            .collect();
        mod_set_hash_with(&numbered, &hashes, &extra)
    }

    /// The mount root the set was resolved from.
    pub fn mount_root(&self) -> &Path {
        &self.mount_root
    }

    /// The scripts the set's mods carry under `script/`, in load order and then by key: the bytes
    /// of each `script/**/*.lua` file, read from the folder or the package the same way. A mod's
    /// script runs over the base one exactly as its mounted copy would shadow it (see `scripts`).
    pub fn script_files(&self) -> Result<Vec<ModScript>, String> {
        let mut out: Vec<ModScript> = Vec::new();
        for m in &self.mods {
            let files = ModFiles::open(&m.directory)?;
            let dir = SCRIPT_PREFIX.trim_end_matches('/');
            for rel in files.files_under(dir, ".lua")? {
                let bytes = files
                    .read_limited(&rel, MAX_SCRIPT_BYTES as u64)?
                    .unwrap_or_default();
                out.push(ModScript {
                    mod_id: m.id.clone(),
                    key: sf_io::vfs::normalise(&rel),
                    bytes,
                });
            }
        }
        Ok(out)
    }

    /// The SFSF loading-screen entries of every layer, merged in load order (the later mod wins).
    /// The reader validates the SFSF shape; the native loading-screen renderer does not yet draw
    /// arbitrary `.msb` backdrops, so this is the data hand-off rather than a rendering claim.
    pub fn sfsf_screens(&self) -> Result<Vec<crate::screens::ScreenEntry>, String> {
        let mut layers: Vec<Vec<crate::screens::ScreenEntry>> = Vec::new();
        for m in &self.mods {
            let files = ModFiles::open(&m.directory)?;
            layers.push(crate::sfsf::read_screens(&files, &m.id)?);
        }
        Ok(crate::sfsf::merge_screens(
            layers.iter().map(|layer| layer.as_slice()),
        ))
    }

    /// Unknown SFSF formats and unsupported native payloads, in mod load order. These are warnings,
    /// never guessed readers; an ordinary mod without an `sfsf/` tree says nothing.
    pub fn sfsf_warnings(&self) -> Vec<String> {
        let mut out = Vec::new();
        for m in &self.mods {
            let Ok(files) = ModFiles::open(&m.directory) else {
                continue;
            };
            out.extend(crate::sfsf::unknown_format_warnings(&files, &m.id));
        }
        out
    }

    /// Folder mods in load order, for SFSF campaign discovery. A campaign under a mod's
    /// `sfsf/campaigns/` resolves its payload against that mod folder, read-only.
    pub fn sfsf_campaign_roots(&self) -> Vec<PathBuf> {
        self.plan
            .mods
            .iter()
            .map(|m| m.directory.clone())
            .filter(|path| path.is_dir())
            .collect()
    }

    /// The value of the option `key` of the enabled mod `mod_id` (its manifest's, with the
    /// player's `stored` value over the default, clamped to the option's range); `None` when no
    /// such mod is on or it has no such option. For a layer that is not a script, such as a list
    /// the shell widens (`RESTORE-02-33`).
    pub fn option_value(
        &self,
        mod_id: &str,
        key: &str,
        stored: &dyn Fn(&str, &str) -> Option<i32>,
    ) -> Option<i32> {
        let m = self.mods.iter().find(|m| m.id == mod_id)?;
        let manifest = ModFiles::open(&m.directory).ok()?.manifest().ok()??;
        let option = manifest.options.iter().find(|o| o.key == key)?;
        Some(option.clamp(stored(mod_id, key).unwrap_or(option.default)))
    }

    /// The add-on definitions of `platform` (`RESTORE-01-2`, `docs/MODS.md` 4a): for each mod in
    /// load order, each manifest `addons` entry of that platform, on or off, in **key** order.
    /// That order is the add-on's position, and its private npc id is `ADDON_NPC_BASE + id`
    /// (`sf-scriptapi`): switching a layer on or off moves no other layer's id, so a save's
    /// machine is still the same definition when it comes back. `stored(mod id, option key)` is
    /// the player's stored value (the settings file's `Mods.<id>.<key>`); an option with none
    /// stored is on only when its manifest default is. An entry listed by two mods keeps the
    /// first one, the way a later mount would win; a `script` key that resolves to the same path
    /// runs once.
    pub fn addon_layers(
        &self,
        platform: u32,
        stored: &dyn Fn(&str, &str) -> Option<i32>,
    ) -> Vec<AddonLayer> {
        let mut layers: Vec<AddonLayer> = Vec::new();
        for m in &self.mods {
            let Ok(files) = ModFiles::open(&m.directory) else {
                continue;
            };
            let Ok(Some(manifest)) = files.manifest() else {
                continue;
            };
            for addon in manifest.addons.iter().filter(|a| a.platform == platform) {
                let key = sf_io::vfs::normalise(&addon.script);
                if layers.iter().any(|l| l.key == key) {
                    continue;
                }
                let Some(option) = manifest.options.iter().find(|o| o.key == addon.option) else {
                    continue;
                };
                let value = option.clamp(stored(&m.id, &option.key).unwrap_or(option.default));
                layers.push(AddonLayer {
                    id: 0,
                    key,
                    enabled: value != 0,
                });
            }
        }
        layers.sort_by(|a, b| a.key.cmp(&b.key));
        for (i, layer) in layers.iter_mut().enumerate() {
            layer.id = u32::try_from(i).unwrap_or(u32::MAX);
        }
        layers
    }

    /// The add-on scripts to run on `platform` (`RESTORE-01`, `docs/MODS.md` 4a): the layers of
    /// [`ModSet::addon_layers`] whose option is on, in the same order. The empty set, and a mod
    /// whose layers are all off, give an empty list, so a run without them is the plain game byte
    /// for byte.
    pub fn addon_scripts(
        &self,
        platform: u32,
        stored: &dyn Fn(&str, &str) -> Option<i32>,
    ) -> Vec<String> {
        self.addon_layers(platform, stored)
            .into_iter()
            .filter(|l| l.enabled)
            .map(|l| l.key)
            .collect()
    }

    /// The event scripts a platform load runs (`docs/spec/EVENTS-01.md` §4.9): each mod's
    /// manifest `scripts` entry whose platform is `platform` or `"*"`, in load order and then
    /// manifest order, as the virtual key the mount serves (`script/...lua`). An entry listed by
    /// two mods runs once, the way a later mount would win. The caller filters a key the install
    /// itself serves: that copy is already run by the platform's own load.
    pub fn event_scripts(&self, platform: u32) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        for m in &self.mods {
            let Ok(files) = ModFiles::open(&m.directory) else {
                continue;
            };
            let Ok(Some(manifest)) = files.manifest() else {
                continue;
            };
            for entry in manifest
                .scripts
                .iter()
                .filter(|s| s.platform.is_none_or(|p| p == platform))
            {
                let key = sf_io::vfs::normalise(&entry.script);
                if !out.contains(&key) {
                    out.push(key);
                }
            }
        }
        out
    }

    /// The database a run reads: `cff` with every mod's overlay folded in. The empty set returns
    /// exactly [`sf_data::Database::load`]'s result.
    pub fn load_database(&self, cff: &Path) -> Result<Database, String> {
        // A game variant that ships its own `GameData.cff` replaces the install's as the base;
        // one that does not keeps the install's (its maps and scripts still apply).
        let base = match self.session_database() {
            Some(own) => own?,
            None => Database::load(cff).map_err(|e| e.to_string())?,
        };
        if self.plan.mods.is_empty() {
            return Ok(base);
        }
        self.plan
            .merge_overlays_with(base, &|id, key| self.stored(id, key))
            .map(|merged| merged.database)
            .map_err(|e| e.to_string())
    }

    /// Mount the set's trees into `vfs`, after what is already mounted there (the paks): each
    /// mod's `assets.pak` and then its loose tree, in load order, so the later mount wins. The
    /// empty set mounts nothing. The returned notes are the problems a run should log (a source
    /// that could not be mounted) and every **file two mods' mounts both carry**: the later mount
    /// serves it, and the note names both mods and the key (DOC-08 - a packed mod used to shadow
    /// another mod's file with only a bare count to show for it).
    pub fn mount(&self, vfs: &mut Vfs) -> Vec<String> {
        if self.is_empty() {
            return Vec::new();
        }
        let report = match apply(vfs, &self.mount_plan()) {
            Ok(report) => report,
            Err(e) => return vec![format!("mods: cannot mount: {e}")],
        };
        let mut notes: Vec<String> = Vec::new();
        for failure in &report.failures {
            notes.push(format!("mods: {failure}"));
        }
        // Only the keys this set's mounts shadow (or are shadowed by): `apply` counts every mount
        // in the VFS, so the base PAKs' own overlaps would be reported as a mod's effect.
        let ours: std::collections::BTreeSet<&str> = report
            .entries
            .iter()
            .filter(|e| {
                matches!(
                    e.kind,
                    MountKind::ModAssetsPak | MountKind::ModLooseTree | MountKind::ModPackage
                )
            })
            .map(|e| e.label.as_str())
            .collect();
        let mut named = 0usize;
        for shadowed in &report.shadowed_sample {
            if !ours.contains(shadowed.contributor.as_str())
                && !ours.contains(shadowed.winner.as_str())
            {
                continue;
            }
            notes.push(format!(
                "mods: {} serves {} from {} (the later mount wins)",
                shadowed.winner, shadowed.key, shadowed.contributor
            ));
            named = named.saturating_add(1);
        }
        let mounted: Vec<u32> = report.mount_ids().into_iter().map(|(_, id)| id).collect();
        let shadowed = shadowed_by_mounts(vfs, &mounted);
        if shadowed > named {
            notes.push(format!(
                "mods: {shadowed} key(s) an earlier mount contributed are served by a later one"
            ));
        }
        notes
    }

    /// The roots a mod's loose files live under, **highest priority first** (the last mod of the
    /// load order wins): each folder mod's `assets/` when it has one, then the folder itself.
    /// Packed mods are not directories and add none. The game looks up `map/<file>.map` here
    /// before the corpus and the install.
    pub fn loose_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = Vec::new();
        for m in self.mods.iter().rev() {
            if !m.directory.is_dir() {
                continue;
            }
            let payload = m.directory.join(LOOSE_PAYLOAD_DIR);
            if payload.is_dir() {
                roots.push(payload);
            }
            roots.push(m.directory.clone());
        }
        roots
    }

    /// The roots a map is looked up in (`map/<name>.map`), **highest priority first**: per mod,
    /// the last of the load order first, a folder mod's [`ModSet::loose_roots`] and a packed mod's
    /// `.ofpak` itself (read by name through `MapSources`, `docs/spec/CAMPAIGN-PACK.md`).
    pub fn map_roots(&self) -> Vec<PathBuf> {
        let mut roots: Vec<PathBuf> = Vec::new();
        for m in self.mods.iter().rev() {
            if m.directory.is_dir() {
                let payload = m.directory.join(LOOSE_PAYLOAD_DIR);
                if payload.is_dir() {
                    roots.push(payload);
                }
                roots.push(m.directory.clone());
            } else if ModFiles::is_package_path(&m.directory) && m.directory.is_file() {
                roots.push(m.directory.clone());
            }
        }
        roots
    }

    /// The packed mods' files in load order (the last wins), for a caller that scans them.
    pub fn package_paths(&self) -> Vec<PathBuf> {
        self.mods
            .iter()
            .filter(|m| m.directory.is_file() && ModFiles::is_package_path(&m.directory))
            .map(|m| m.directory.clone())
            .collect()
    }

    /// Each folder mod's loose roots with the mod's id, **in load order** (the first mod first;
    /// per mod its `assets/` when it has one, then the folder itself). A list that shows the
    /// content of every mod (the free-game maps) walks this and lets a later entry replace an
    /// earlier one of the same name.
    pub fn named_loose_roots(&self) -> Vec<(String, PathBuf)> {
        let mut roots = Vec::new();
        for m in &self.mods {
            if !m.directory.is_dir() {
                continue;
            }
            let payload = m.directory.join(LOOSE_PAYLOAD_DIR);
            if payload.is_dir() {
                roots.push((m.id.clone(), payload));
            }
            roots.push((m.id.clone(), m.directory.clone()));
        }
        roots
    }

    /// Mount only what scripts read, after what is already in `vfs`: for each mod in load order
    /// (the later mount wins) its package, or its `script/`, `object/` and `figure_template/`
    /// folders (under `assets/` too). The sim's script host mounts this so a mod's
    /// `script/p63/n0.lua` shadows the base copy (`docs/MODS.md` 4). The returned notes are the
    /// sources that could not be mounted.
    pub fn mount_scripts(&self, vfs: &mut Vfs) -> Vec<String> {
        let mut notes: Vec<String> = Vec::new();
        for m in &self.mods {
            if ModFiles::is_package_path(&m.directory) {
                if let Err(e) = crate::package::mount(vfs, "", &m.directory) {
                    notes.push(format!("mods: {} package: {e}", m.id));
                }
                continue;
            }
            let mut bases = vec![m.directory.clone()];
            let payload = m.directory.join(LOOSE_PAYLOAD_DIR);
            if payload.is_dir() {
                bases.push(payload);
            }
            for base in bases {
                for sub in ["script", "object", "figure_template"] {
                    let dir = base.join(sub);
                    if !dir.is_dir() {
                        continue;
                    }
                    if let Err(e) = vfs.add_directory(sub, &dir) {
                        notes.push(format!("mods: {} {sub}/: {e}", m.id));
                    }
                }
            }
        }
        notes
    }

    /// The mounts the set adds, in load order. A folder mod mounts its `assets.pak` (attested) and
    /// then its loose tree; a packed mod is one package mount.
    /// loose tree (the folder, or its `assets/` folder when it has one).
    fn mount_plan(&self) -> MountPlan {
        let mut entries: Vec<MountEntry> = Vec::new();
        for m in &self.mods {
            if ModFiles::is_package_path(&m.directory) {
                // A packed mod mounts as one entry: its assets are the archive's entries.
                let order = entries.len();
                entries.push(MountEntry {
                    order,
                    kind: MountKind::ModPackage,
                    path: m.directory.clone(),
                    label: format!("{} package", m.id),
                    attested: false,
                });
                continue;
            }
            // A variant's `game\pak\*.pak` are the original's own archive folder: mounted in
            // name order, before its loose files.
            if self.variant.is_some() && m.order == 0 {
                let mut paks: Vec<PathBuf> = std::fs::read_dir(m.directory.join("pak"))
                    .map(|rd| {
                        rd.flatten()
                            .map(|e| e.path())
                            .filter(|p| {
                                p.is_file()
                                    && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak"))
                            })
                            .collect()
                    })
                    .unwrap_or_default();
                paks.sort();
                for path in paks {
                    let order = entries.len();
                    entries.push(MountEntry {
                        order,
                        kind: MountKind::ModAssetsPak,
                        path,
                        label: format!("{} pak (ours)", m.id),
                        attested: false,
                    });
                }
            }
            let pak = m.directory.join(ASSETS_PAK_NAME);
            if pak.is_file() {
                let order = entries.len();
                entries.push(MountEntry {
                    order,
                    kind: MountKind::ModAssetsPak,
                    path: pak,
                    label: format!("{} assets.pak", m.id),
                    attested: true,
                });
            }
            let payload = m.directory.join(LOOSE_PAYLOAD_DIR);
            let root = if payload.is_dir() {
                payload
            } else if m.directory.is_dir() {
                m.directory.clone()
            } else {
                continue;
            };
            let order = entries.len();
            entries.push(MountEntry {
                order,
                kind: MountKind::ModLooseTree,
                path: root,
                label: format!("{} loose tree (ours)", m.id),
                attested: false,
            });
        }
        MountPlan {
            order: MOUNT_ORDER_RECORDED,
            entries,
            base_pak_count: 0,
            mod_count: self.mods.len(),
        }
    }
}

/// The stable hash of a mod set: id, version and file hash of every mod, in load order. The
/// empty set hashes to the empty string (see the module doc).
#[cfg(test)]
fn mod_set_hash(mods: &[LoadedMod], hashes: &[String]) -> String {
    mod_set_hash_with(mods, hashes, &[])
}

/// The files of a mod that no option switches: all but the manifest, the own-text corrections, the
/// add-on scripts and the bound overlay folders.
fn unbound_files<'a>(
    manifest: &crate::manifest::ModManifest,
    all: &'a [String],
) -> impl Iterator<Item = &'a String> {
    let scripts: Vec<String> = manifest
        .addons
        .iter()
        .map(|a| sf_io::vfs::normalise(&a.script))
        .collect();
    let folders: Vec<String> = manifest
        .overlays
        .iter()
        .map(|b| format!("{}/", sf_io::vfs::normalise(b.data.trim_end_matches('/'))))
        .collect();
    all.iter().filter(move |rel| {
        let key = sf_io::vfs::normalise(rel);
        key != "sfmod.json"
            && key != MOD_TEXT_OVERRIDE
            && !scripts.contains(&key)
            && !folders.iter().any(|f| key.starts_with(f))
    })
}

/// [`mod_set_hash`] with one extra identity text per mod (the bound overlay options' state); an
/// empty text adds nothing, so a mod without bound overlays hashes as it always did.
fn mod_set_hash_with(mods: &[LoadedMod], hashes: &[String], extra: &[String]) -> String {
    if mods.is_empty() {
        return String::new();
    }
    let mut canonical = String::new();
    for (i, (m, hash)) in mods.iter().zip(hashes).enumerate() {
        canonical.push_str(&m.order.to_string());
        canonical.push('\0');
        canonical.push_str(&m.id);
        canonical.push('\0');
        canonical.push_str(&m.version);
        canonical.push('\0');
        canonical.push_str(hash);
        if let Some(more) = extra.get(i).filter(|e| !e.is_empty()) {
            canonical.push('\0');
            canonical.push_str(more);
        }
        canonical.push('\n');
    }
    format!("{:016x}", fnv1a64(canonical.as_bytes()))
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn the_empty_set_hashes_to_the_empty_string() {
        assert_eq!(mod_set_hash(&[], &[]), "");
    }

    /// The same mod in a different load-order slot is a different set: the order is part of it.
    #[test]
    fn the_order_is_part_of_the_hash() {
        let a = LoadedMod {
            order: 0,
            id: "a".to_string(),
            version: "1".to_string(),
            directory: PathBuf::from("a"),
            hash: "0".repeat(16),
        };
        let mut b = a.clone();
        b.order = 1;
        b.id = "b".to_string();
        let hashes = vec![a.hash.clone(), b.hash.clone()];
        assert_ne!(
            mod_set_hash(&[a.clone(), b.clone()], &hashes),
            mod_set_hash(&[b, a], &hashes)
        );
    }

    #[test]
    fn the_rule_names_the_order_the_merge_and_the_plain_default() {
        assert!(RUNTIME_RULE.contains("later mod wins"));
        assert!(RUNTIME_RULE.contains("plain game"));
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("sf-runtime-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write(root: &Path, rel: &str, bytes: &[u8]) {
        let path = root.join(rel);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, bytes).unwrap();
    }

    /// MOD-02-54: the gameplay identity of a legacy folder and of its converted package is the
    /// same when the gameplay files are the same - the converted textures and the container form
    /// are not part of it - and a changed script changes it. Both are the session layer of the
    /// variant `old-overhaul` (an overhaul, the Resurrection case).
    #[test]
    fn the_gameplay_identity_ignores_the_form_and_the_converted_assets() {
        let root = scratch("gameplay");
        let cff: &[u8] = b"the database";
        let script: &[u8] = b"x = 1\n";
        let legacy = root.join("mods").join("Old Overhaul 2.0");
        write(&legacy, "data/GameData.cff", cff);
        write(&legacy, "script/p63/a.lua", script);
        write(&legacy, "texture/a.dds", b"raw texture");
        let legacy_set = ModSet::resolve_session(&root, Some("old-overhaul"), None);
        let legacy_identity = legacy_set.gameplay_mods();
        assert_eq!(legacy_identity.len(), 1, "{:?}", legacy_set.notes());
        assert_eq!(
            legacy_identity.first().map(|m| m.id.as_str()),
            Some("overhaul:old-overhaul")
        );
        assert_eq!(
            legacy_identity.first().map(|m| m.version.as_str()),
            Some("2.0")
        );
        let legacy_hash = legacy_set.gameplay_hash();
        assert!(!legacy_hash.is_empty());

        std::fs::remove_dir_all(&legacy).unwrap();
        let pack = |script: &[u8]| {
            let bytes = crate::package::build(
                "old-overhaul",
                "2.0",
                None,
                vec![
                    (
                        "sfmod.json".to_string(),
                        br#"{"id":"old-overhaul","name":"Old Overhaul","version":"2.0","kind":"overhaul"}"#
                            .to_vec(),
                    ),
                    ("data/GameData.cff".to_string(), cff.to_vec()),
                    ("script/p63/a.lua".to_string(), script.to_vec()),
                    // What the conversion makes of the raw texture: another path, other bytes.
                    ("textures/a.ktx2".to_string(), b"converted texture".to_vec()),
                ],
            )
            .unwrap();
            std::fs::write(root.join("mods").join("old-overhaul.ofpak"), bytes).unwrap();
        };
        pack(script);
        let converted = ModSet::resolve_session(&root, Some("old-overhaul"), None);
        assert_eq!(
            converted.gameplay_hash(),
            legacy_hash,
            "the same gameplay files are the same identity: {:?}",
            converted.gameplay_mods()
        );

        // Another script is another identity (the package's stamp changed, so no cache hides it).
        pack(b"x = 2\n");
        let changed = ModSet::resolve_session(&root, Some("old-overhaul"), None);
        assert_ne!(changed.gameplay_hash(), legacy_hash);
        let _ = std::fs::remove_dir_all(&root);
    }
}
