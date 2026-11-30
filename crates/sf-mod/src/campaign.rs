// SPDX-License-Identifier: GPL-3.0-or-later
//! Custom campaigns in the SFSF manifest format (`docs/spec/MOD-02-CUSTOM-CAMPAIGNS.md`).
//!
//! # The format, and where it comes from
//!
//! The Spellforce Spell Framework (SFSF) defines custom campaigns as **one JSON manifest per
//! campaign** plus the campaign's files inside the game tree: the maps at
//! `map\<campaign_folder>\<map>.map`, the platform scripts beside them. The rules below are the
//! framework's own discovery and validation (`game_data/mods/src/internal/core/
//! sf_campaign_module.c`, `sf_campaign_loader.c`, `sf_campaign_hook.c`); each function cites the
//! rule it implements. Where OpenForce had to choose, the item says **ours**.
//!
//! * The install is scanned at `sfsf\campaigns\*.json` with the install as the payload root —
//!   SFSF's own layout, where the player has copied the campaign's `map\<folder>\` into the game
//!   directory.
//! * Enabled folder mods are also scanned at `<mod>\sfsf\campaigns\*.json`, with the mod folder
//!   as the payload root (**ours**, the read-only folder-layout equivalent).
//! * **Ours:** OpenForce additionally scans `Documents\OpenForce\campaigns` (every `*.json`
//!   directly inside and one folder deep), where a campaign is **self-contained**: the manifest's
//!   own folder is the payload root, and its files overlay the install read-only at start
//!   ([`CampaignEntry::payload_root`]). A read-only install must not need files copied into it.
//! * OpenForce never loads the framework itself (no `.asi`, `AGENTS.md`, rule "Never copy"); only the
//!   campaign format is implemented.
//!
//! # What this module does not do
//!
//! It reads and validates; it starts nothing. The start path (the virtual overlay, the save
//! folder, the pre-game flow) is the app's (`apps/openforce/src/shell/custom.rs`).

// Adapted from SFSF (SpellForce Script Framework, GPL-3.0-or-later),
// src/internal/core/sf_campaign_module.c, src/internal/core/sf_campaign_loader.c,
// src/internal/core/hooks/sf_campaign_hook.c: the campaign discovery and manifest validation rules
// (limits, reserved folders, avatar-type range).

use std::path::{Path, PathBuf};

/// The most campaigns one discovery registers; files beyond it are skipped with a reason
/// (`SFSF_MAX_CAMPAIGNS`).
pub const MAX_CAMPAIGNS: usize = 16;
/// The engine campaign type of the first custom campaign (the vanilla slots are 0..=2).
pub const CAMPAIGN_TYPE_BASE: u8 = 3;
/// The smallest avatar type a campaign may claim; unset ones take `AVATAR_TYPE_MIN + index`.
pub const AVATAR_TYPE_MIN: i16 = 8;
/// The largest avatar type a campaign may claim (`SFSF_AVATAR_TYPE_BASE + MAX_CAMPAIGNS - 1`).
pub const AVATAR_TYPE_MAX: i16 = 23;
/// The engine's own folders next to the save root; a campaign folder must not claim one.
pub const RESERVED_FOLDERS: [&str; 5] = ["save", "temp", "char", "campaign2", "campaign3"];
/// The install folder the manifests are scanned in (SFSF's own).
pub const SFSF_CAMPAIGNS_DIR: &str = "sfsf/campaigns";
/// The largest manifest this module reads. Real manifests are a few hundred bytes; the bound
/// exists so a corrupt path cannot drive an allocation (`AGENTS.md`, rule "No panics on input").
pub const MANIFEST_MAX_BYTES: u64 = 256 * 1024;

/// One campaign manifest (`SFSF_CampaignDef`). Long strings are cut to the engine's field sizes,
/// as the framework's own reader does; unset optional strings are empty.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CampaignDef {
    /// `name` — required; shown on the row and in the detail panel (max 63 bytes).
    pub name: String,
    /// `author` — optional; "Unknown" when shown unset (max 63 bytes).
    pub author: String,
    /// `description` — optional; the detail panel's text (max 255 bytes).
    pub description: String,
    /// `campaign_folder` — required; the maps' and the saves' folder (max 63 bytes).
    pub campaign_folder: String,
    /// `start_map` — required; a bare map name, no path and no `.map`.
    pub start_map: String,
    /// `tutorial_map` — optional; when empty the campaign always starts directly.
    pub tutorial_map: String,
    /// `starterkit` — optional; a `.des` name relative to `figure_template\starterkit\`.
    pub starterkit: String,
    /// `campaign_name_id` — optional; the save header's campaign text id.
    pub campaign_name_id: Option<u16>,
    /// `avatar_type` — optional; the save-identity id, `AVATAR_TYPE_MIN..=AVATAR_TYPE_MAX` when set.
    pub avatar_type: Option<i16>,
    /// `intro_video` — parsed and kept, **ignored**: the framework itself does not implement it.
    pub intro_video: String,
}

impl CampaignDef {
    /// The intro movie's stem from `intro_video`: `videos\<stem>` (or `videos/`, or a bare stem),
    /// with an optional `.bik`. `None` when unset or when the stem is not a plain name. The
    /// framework reads the field but does not play it (**MOD-02-22**), so this is OpenForce's own.
    pub fn intro_stem(&self) -> Option<&str> {
        let raw = self.intro_video.trim();
        if raw.is_empty() {
            return None;
        }
        let lower = raw.to_ascii_lowercase();
        let rest = if lower.starts_with("videos\\") || lower.starts_with("videos/") {
            raw.get(7..)?
        } else {
            raw
        };
        let stem = rest.strip_suffix(".bik").unwrap_or(rest);
        is_plain_name(stem).then_some(stem)
    }

    /// The field cuts of the framework's fixed-size character arrays.
    fn cut(value: &str, max: usize) -> String {
        value.chars().take(max).collect::<String>()
    }
}

/// Parse one manifest's bytes. Unknown keys are ignored (the format is forward compatible);
/// a manifest that is not one JSON object, or whose known fields have the wrong type, is an
/// error with a readable reason.
pub fn parse_manifest(bytes: &[u8]) -> Result<CampaignDef, String> {
    let value: serde_json::Value =
        serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
    let object = match value.as_object() {
        Some(object) => object,
        None => return Err("the manifest must be a single JSON object".to_string()),
    };
    let string_field = |key: &str| -> Result<String, String> {
        match object.get(key) {
            None | Some(serde_json::Value::Null) => Ok(String::new()),
            Some(serde_json::Value::String(text)) => Ok(text.clone()),
            Some(other) => Err(format!("\"{key}\" must be a string, got {other}")),
        }
    };
    let int_field = |key: &str| -> Result<Option<i64>, String> {
        match object.get(key) {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(serde_json::Value::Number(n)) => n
                .as_i64()
                .map(Some)
                .ok_or_else(|| format!("\"{key}\" must be an integer, got {n}")),
            Some(other) => Err(format!("\"{key}\" must be a number, got {other}")),
        }
    };
    Ok(CampaignDef {
        name: CampaignDef::cut(&string_field("name")?, 63),
        author: CampaignDef::cut(&string_field("author")?, 63),
        description: CampaignDef::cut(&string_field("description")?, 255),
        campaign_folder: CampaignDef::cut(&string_field("campaign_folder")?, 63),
        start_map: CampaignDef::cut(&string_field("start_map")?, 63),
        tutorial_map: CampaignDef::cut(&string_field("tutorial_map")?, 63),
        starterkit: CampaignDef::cut(&string_field("starterkit")?, 127),
        campaign_name_id: int_field("campaign_name_id")?
            .map(|id| {
                u16::try_from(id)
                    .map_err(|_| format!("\"campaign_name_id\" {id} is not a text id (0..=65535)"))
            })
            .transpose()?,
        avatar_type: int_field("avatar_type")?
            .map(|id| i16::try_from(id).map_err(|_| format!("\"avatar_type\" {id} does not fit")))
            .transpose()?
            .filter(|id| *id != -1),
        intro_video: CampaignDef::cut(&string_field("intro_video")?, 63),
    })
}

/// Where a discovered manifest came from: the install's own `sfsf\campaigns` (SFSF's layout), an
/// enabled mod's own `sfsf\campaigns` (**ours**), or an OpenForce campaigns folder (**ours**).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CampaignOrigin {
    /// `<install>\sfsf\campaigns\<file>.json`; the payload root is the install.
    InstallSfsf,
    /// A manifest found in an OpenForce campaigns folder; the payload root is its own folder.
    OpenForceFolder,
    /// `<mod folder>\sfsf\campaigns\<file>.json`; the payload root is the mod folder.
    ModSfsf,
}

impl CampaignOrigin {
    /// The spelling the notes and the screen use.
    pub fn as_str(self) -> &'static str {
        match self {
            CampaignOrigin::InstallSfsf => "install sfsf/campaigns",
            CampaignOrigin::OpenForceFolder => "OpenForce campaigns folder",
            CampaignOrigin::ModSfsf => "mod sfsf/campaigns",
        }
    }
}

/// One registered campaign: its definition, where it came from, and how its maps resolve.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CampaignEntry {
    pub def: CampaignDef,
    /// The manifest file it was read from.
    pub manifest: PathBuf,
    /// The root the campaign's own files resolve against: the install (SFSF's layout) or the
    /// manifest's own folder (a self-contained one).
    pub payload_root: PathBuf,
    pub origin: CampaignOrigin,
    /// The further roots the maps resolve through, payload root first (the corpus and the
    /// install, as a `--map` start resolves through them).
    pub map_roots: Vec<PathBuf>,
    /// Warnings the framework would have logged (no author, no description, a reused name).
    pub notes: Vec<String>,
}

impl CampaignEntry {
    /// The engine campaign type this entry would register as, by its registration index.
    pub fn campaign_type(&self, index: usize) -> u8 {
        CAMPAIGN_TYPE_BASE
            .saturating_add(u8::try_from(index).unwrap_or(u8::MAX - CAMPAIGN_TYPE_BASE))
    }

    /// The campaign's save folder under an OpenForce save root: `<root>\<campaign_folder>\`, the
    /// analogue of the engine's `save\<campaign_folder>\`.
    pub fn save_folder(&self, save_root: &Path) -> PathBuf {
        save_root.join(&self.def.campaign_folder)
    }

    /// Every place `<root>\map\<campaign_folder>\<map_name>.map` could sit, payload root first.
    /// Empty when the map name is not a plain name.
    pub fn map_candidates(&self, map_name: &str) -> Vec<PathBuf> {
        if !is_plain_name(map_name) {
            return Vec::new();
        }
        let mut roots = vec![self.payload_root.clone()];
        roots.extend(self.map_roots.iter().cloned());
        roots
            .into_iter()
            .map(|root| {
                root.join("map")
                    .join(&self.def.campaign_folder)
                    .join(format!("{map_name}.map"))
            })
            .collect()
    }

    /// The start map's candidates (the first existing one is the map a start builds).
    pub fn start_map_candidates(&self) -> Vec<PathBuf> {
        self.map_candidates(&self.def.start_map)
    }

    /// The first root that has `map_name`, if any: the loose file, or the root's `map.ofpak`
    /// entry unpacked into the map cache (`crate::mapsource`, `docs/spec/CAMPAIGN-PACK.md`).
    pub fn resolve_map(&self, map_name: &str) -> Option<PathBuf> {
        if !is_plain_name(map_name) {
            return None;
        }
        let mut roots = vec![self.payload_root.clone()];
        roots.extend(self.map_roots.iter().cloned());
        let rel = format!("map/{}/{map_name}.map", self.def.campaign_folder);
        crate::mapsource::MapSources::new(&roots).find(&rel)
    }
}

/// A manifest that did not register, with the reasons.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SkippedCampaign {
    pub manifest: PathBuf,
    pub reasons: Vec<String>,
}

/// A discovery: the campaigns that registered (in scan order) and why the others did not.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct CampaignList {
    pub campaigns: Vec<CampaignEntry>,
    pub skipped: Vec<SkippedCampaign>,
    /// What the walk saw that shaped the result (a missing folder, a cap reached).
    pub notes: Vec<String>,
}

/// Discover the custom campaigns of an install.
///
/// `install` is the game directory (its `sfsf\campaigns` is scanned with the install as payload
/// root, **MOD-02-1**); `extra_dirs` are OpenForce campaigns folders scanned self-contained
/// (**ours**, **MOD-02-19**); `map_roots` are the further roots a campaign's maps may resolve
/// through (the corpus and the install, in resolution order). A missing folder is an outcome, not
/// an error. Every scan is sorted by path, so the result is deterministic (**ours**).
pub fn discover_campaigns(
    install: &Path,
    extra_dirs: &[PathBuf],
    map_roots: &[PathBuf],
) -> CampaignList {
    discover_campaigns_with_packs(install, extra_dirs, &[], map_roots)
}

/// [`discover_campaigns`], and the folders in `pack_dirs` scanned for campaign packs only
/// (`<mods>/*.ofpak` holding `campaign.json`: one file that is both the mod and the campaign).
/// The first pack to claim a `campaign_folder` wins (MOD-02-9), so a copy also kept in a
/// campaigns folder is skipped with the reason, not listed twice.
pub fn discover_campaigns_with_packs(
    install: &Path,
    extra_dirs: &[PathBuf],
    pack_dirs: &[PathBuf],
    map_roots: &[PathBuf],
) -> CampaignList {
    discover_campaigns_with_mods(install, extra_dirs, pack_dirs, &[], map_roots)
}

/// [`discover_campaigns_with_packs`], plus enabled folder mods' own `sfsf/campaigns/` folders.
/// `mod_dirs` is in load order; each mod folder is the campaign's read-only payload root. This is
/// the folder-layout equivalent of copying the campaign's `map/` tree into the install, which is
/// what SFSF's working-directory loader sees.
pub fn discover_campaigns_with_mods(
    install: &Path,
    extra_dirs: &[PathBuf],
    pack_dirs: &[PathBuf],
    mod_dirs: &[PathBuf],
    map_roots: &[PathBuf],
) -> CampaignList {
    let mut list = CampaignList::default();
    let mut roots: Vec<(PathBuf, CampaignOrigin)> =
        vec![(install.to_path_buf(), CampaignOrigin::InstallSfsf)];
    for dir in mod_dirs {
        roots.push((dir.clone(), CampaignOrigin::ModSfsf));
    }
    for dir in extra_dirs {
        roots.push((dir.clone(), CampaignOrigin::OpenForceFolder));
    }
    for (root, origin) in roots {
        let manifests = match origin {
            CampaignOrigin::InstallSfsf | CampaignOrigin::ModSfsf => {
                vec![(root.join(SFSF_CAMPAIGNS_DIR), root.clone())]
            }
            CampaignOrigin::OpenForceFolder => {
                // The folder itself, then one level of self-contained campaign folders.
                let mut out = vec![(root.clone(), root.clone())];
                if let Ok(entries) = std::fs::read_dir(&root) {
                    let mut dirs: Vec<PathBuf> = entries
                        .flatten()
                        .map(|e| e.path())
                        .filter(|p| p.is_dir())
                        .collect();
                    dirs.sort();
                    for dir in dirs {
                        out.push((dir.clone(), dir));
                    }
                }
                out
            }
        };
        for (manifest_dir, payload_root) in manifests {
            let mut jsons: Vec<PathBuf> = match std::fs::read_dir(&manifest_dir) {
                Ok(entries) => entries
                    .flatten()
                    .map(|e| e.path())
                    .filter(|p| {
                        p.is_file()
                            && p.extension()
                                .is_some_and(|e| e.eq_ignore_ascii_case("json"))
                            // The mods root's own registry is not a campaign manifest (ours).
                            && !p.file_name().is_some_and(|n| n.eq_ignore_ascii_case("mods.json"))
                            // The importer's metadata beside a campaign is not a manifest (MOD-02-30).
                            && !p.file_name().is_some_and(|n| n.eq_ignore_ascii_case(crate::manifest::MANIFEST_NAME))
                    })
                    .collect(),
                Err(_) => continue,
            };
            jsons.sort();
            if jsons.is_empty() {
                continue;
            }
            list.notes.push(format!(
                "{}: {} manifest(s) under {} ({})",
                origin.as_str(),
                jsons.len(),
                manifest_dir.display(),
                payload_root.display()
            ));
            for manifest in jsons {
                if list.campaigns.len() >= MAX_CAMPAIGNS {
                    list.skipped.push(SkippedCampaign {
                        manifest: manifest.clone(),
                        reasons: vec![format!(
                            "the registry is full ({MAX_CAMPAIGNS} campaigns max)"
                        )],
                    });
                    continue;
                }
                register_manifest(manifest, payload_root.clone(), origin, map_roots, &mut list);
            }
        }
        // A campaign as one pack: `<campaigns dir>/*.ofpak` with `campaign.json` at its root
        // (`docs/spec/CAMPAIGN-PACK.md`). The pack is its own payload root. A pack without the
        // manifest is some other package and is left alone.
        if origin == CampaignOrigin::OpenForceFolder {
            scan_packs(&root, origin, map_roots, &mut list, true);
        }
    }
    // Packs in other folders (the mods folder): a pack that is a mod *and* a campaign is stored
    // once, in `mods/`, and found here. A pack there without `campaign.json` is just a mod.
    let mut scanned: Vec<PathBuf> = extra_dirs.iter().map(|d| canonical(d)).collect();
    for dir in pack_dirs {
        // A folder already scanned as a campaigns folder lists its packs there; once only.
        let key = canonical(dir);
        if scanned.contains(&key) {
            continue;
        }
        scanned.push(key);
        scan_packs(
            dir,
            CampaignOrigin::OpenForceFolder,
            map_roots,
            &mut list,
            false,
        );
    }
    list
}

fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Register every `*.ofpak` of `root` that holds `campaign.json` at its root. `note_others`
/// records the packs that are not campaigns (the campaigns folder expects only campaigns).
fn scan_packs(
    root: &Path,
    origin: CampaignOrigin,
    map_roots: &[PathBuf],
    list: &mut CampaignList,
    note_others: bool,
) {
    let mut packs: Vec<PathBuf> = std::fs::read_dir(root)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.path())
                .filter(|p| p.is_file() && is_pack_path(p))
                .collect()
        })
        .unwrap_or_default();
    packs.sort();
    for pack in packs {
        let holds_manifest = sf_pack::Archive::open(&pack).is_ok_and(|a| a.contains(MANIFEST_FILE));
        if !holds_manifest {
            if note_others {
                list.notes.push(format!(
                    "{}: no {MANIFEST_FILE} at the pack's root, not a campaign",
                    pack.display()
                ));
            }
            continue;
        }
        if list.campaigns.len() >= MAX_CAMPAIGNS {
            list.skipped.push(SkippedCampaign {
                manifest: pack.clone(),
                reasons: vec![format!(
                    "the registry is full ({MAX_CAMPAIGNS} campaigns max)"
                )],
            });
            continue;
        }
        list.notes.push(format!(
            "{}: a campaign pack ({})",
            origin.as_str(),
            pack.display()
        ));
        register_manifest(pack.clone(), pack, origin, map_roots, list);
    }
}

/// Validate one manifest and add it to the list, or record why it did not register
/// (**MOD-02-6** .. **MOD-02-10**).
fn register_manifest(
    manifest: PathBuf,
    payload_root: PathBuf,
    origin: CampaignOrigin,
    map_roots: &[PathBuf],
    list: &mut CampaignList,
) {
    let bytes = match read_manifest(&manifest) {
        Ok(bytes) => bytes,
        Err(reason) => {
            list.skipped.push(SkippedCampaign {
                manifest: manifest.clone(),
                reasons: vec![reason],
            });
            return;
        }
    };
    let def = match parse_manifest(&bytes) {
        Ok(def) => def,
        Err(reason) => {
            list.skipped.push(SkippedCampaign {
                manifest: manifest.clone(),
                reasons: vec![reason],
            });
            return;
        }
    };

    let mut reasons = Vec::new();
    if def.name.is_empty() {
        reasons.push("missing required field \"name\"".to_string());
    }
    if def.start_map.is_empty() {
        reasons.push("missing required field \"start_map\"".to_string());
    }
    if def.campaign_folder.is_empty() {
        reasons.push("missing required field \"campaign_folder\"".to_string());
    } else if let Err(why) = folder_violation(&def.campaign_folder) {
        reasons.push(format!("campaign_folder \"{}\" {why}", def.campaign_folder));
    }
    // A map name walks into a path; only a plain one may (**ours**, stricter than the framework,
    // which only checks existence — a name with a separator could never sit in the campaign's
    // own folder).
    for (field, name) in [
        ("start_map", &def.start_map),
        ("tutorial_map", &def.tutorial_map),
    ] {
        if !name.is_empty() && !is_plain_name(name) {
            reasons.push(format!("{field} \"{name}\" must be a plain map name"));
        }
    }
    if let Some(id) = def.avatar_type {
        if !(AVATAR_TYPE_MIN..=AVATAR_TYPE_MAX).contains(&id) {
            reasons.push(format!(
                "avatar_type {id} is outside the custom range {AVATAR_TYPE_MIN}-{AVATAR_TYPE_MAX}"
            ));
        }
    }
    if !def.intro_video.is_empty() && def.intro_stem().is_none() {
        reasons.push(format!(
            "intro_video \"{}\" must name a movie as videos\\<name>",
            def.intro_video
        ));
    }
    if !reasons.is_empty() {
        list.skipped.push(SkippedCampaign {
            manifest: manifest.clone(),
            reasons,
        });
        return;
    }

    // The maps must be on disk where the manifest says (**MOD-02-8**).
    let entry = CampaignEntry {
        map_roots: {
            let mut roots = vec![payload_root.clone()];
            roots.extend(map_roots.iter().cloned());
            roots
        },
        def,
        manifest: manifest.clone(),
        payload_root,
        origin,
        notes: Vec::new(),
    };
    let mut map_reasons = Vec::new();
    if entry.resolve_map(&entry.def.start_map).is_none() {
        map_reasons.push(format!(
            "start_map \"{}\" not found at map\\{}\\{}.map",
            entry.def.start_map, entry.def.campaign_folder, entry.def.start_map
        ));
    }
    if !entry.def.tutorial_map.is_empty() && entry.resolve_map(&entry.def.tutorial_map).is_none() {
        map_reasons.push(format!(
            "tutorial_map \"{}\" not found at map\\{}\\{}.map",
            entry.def.tutorial_map, entry.def.campaign_folder, entry.def.tutorial_map
        ));
    }
    if !map_reasons.is_empty() {
        list.skipped.push(SkippedCampaign {
            manifest: manifest.clone(),
            reasons: map_reasons,
        });
        return;
    }

    // Advisory only — the campaign still registers (**MOD-02-10**).
    let mut notes = Vec::new();
    if entry.def.description.is_empty() {
        notes.push("no description set".to_string());
    }
    if entry.def.author.is_empty() {
        notes.push("no author set".to_string());
    }
    if entry.def.tutorial_map.is_empty() {
        notes.push("no tutorial_map: the campaign always starts directly".to_string());
    }

    // Conflicts against everything already registered (**MOD-02-9**).
    let mut conflicts = Vec::new();
    if let Some(other) = list.campaigns.iter().find(|c| {
        c.def
            .campaign_folder
            .eq_ignore_ascii_case(&entry.def.campaign_folder)
    }) {
        conflicts.push(format!(
            "campaign_folder \"{}\" is already claimed by {}",
            entry.def.campaign_folder,
            other.manifest.display()
        ));
    }
    if let Some(id) = entry.def.avatar_type {
        if let Some(other) = list
            .campaigns
            .iter()
            .find(|c| c.def.avatar_type == Some(id))
        {
            conflicts.push(format!(
                "avatar_type {id} is already claimed by {}",
                other.manifest.display()
            ));
        }
    }
    if !conflicts.is_empty() {
        list.skipped.push(SkippedCampaign {
            manifest: manifest.clone(),
            reasons: conflicts,
        });
        return;
    }
    if list.campaigns.iter().any(|c| c.def.name == entry.def.name) {
        // A shared name is a warning, not a rejection: the rows become indistinguishable.
        notes.push(format!(
            "reuses the name \"{}\" of another campaign",
            entry.def.name
        ));
    }
    list.campaigns.push(CampaignEntry { notes, ..entry });
}

/// The manifest's name at the root of a folder campaign and of a campaign pack.
pub const MANIFEST_FILE: &str = "campaign.json";

/// Whether `path` is a campaign pack file (an `.ofpak`), by its extension.
pub fn is_pack_path(path: &Path) -> bool {
    path.extension()
        .is_some_and(|e| e.eq_ignore_ascii_case(sf_pack::PACK_EXTENSION))
}

/// Mount a campaign's payload into `vfs` at its root: a folder with `add_directory`, a pack with
/// the checked package mount (`docs/spec/CAMPAIGN-PACK.md`, CAMPAIGN-PACK-3). Either way the files
/// shadow what was mounted before, as the rest of the overlay rule does (**MOD-02-20**).
pub fn mount_payload(vfs: &mut sf_io::vfs::Vfs, payload: &Path) -> sf_core::error::R<u32> {
    if is_pack_path(payload) {
        crate::package::mount(vfs, "", payload)
    } else {
        vfs.add_directory("", payload)
    }
}

/// Whether the campaign payload (folder or pack) holds the file `rel`, case-insensitively for a
/// pack (its index is lower case).
pub fn payload_has(payload: &Path, rel: &str) -> bool {
    if is_pack_path(payload) {
        sf_pack::Archive::open(payload).is_ok_and(|a| a.contains(rel))
    } else {
        payload.join(rel).is_file()
    }
}

/// Read a manifest with the byte bound. The error is the reason the file did not register.
/// `path` is a manifest file, or a campaign pack whose root holds `campaign.json`.
fn read_manifest(path: &Path) -> Result<Vec<u8>, String> {
    if is_pack_path(path) {
        let archive = sf_pack::Archive::open(path)
            .map_err(|e| format!("cannot open the campaign pack: {e}"))?;
        let entry = archive
            .entry(MANIFEST_FILE)
            .ok_or_else(|| format!("the pack holds no {MANIFEST_FILE}"))?;
        if entry.original_size > MANIFEST_MAX_BYTES {
            return Err(format!(
                "the manifest is {} bytes; the maximum is {MANIFEST_MAX_BYTES}",
                entry.original_size
            ));
        }
        return archive
            .read(MANIFEST_FILE)
            .map_err(|e| format!("cannot read the manifest: {e}"));
    }
    let meta = std::fs::metadata(path).map_err(|e| format!("cannot read the manifest: {e}"))?;
    if meta.len() > MANIFEST_MAX_BYTES {
        return Err(format!(
            "the manifest is {} bytes; the maximum is {MANIFEST_MAX_BYTES}",
            meta.len()
        ));
    }
    std::fs::read(path).map_err(|e| format!("cannot read the manifest: {e}"))
}

/// Whether `folder` is a plain folder name: no separators, no `..`, not one of the engine's own
/// folders, case-insensitively (**MOD-02-7**). `Ok(())` when it is plain; `Err` says why not.
pub fn folder_violation(folder: &str) -> Result<(), &'static str> {
    if folder.contains('\\') {
        return Err("must be a plain folder name (no backslashes)");
    }
    if folder.contains('/') {
        return Err("must be a plain folder name (no slashes)");
    }
    if folder.contains(':') {
        return Err("must be a plain folder name (no colons)");
    }
    if folder.contains("..") {
        return Err("must be a plain folder name (no \"..\")");
    }
    for reserved in RESERVED_FOLDERS {
        if folder.eq_ignore_ascii_case(reserved) {
            return Err("is reserved by the engine");
        }
    }
    Ok(())
}

/// Whether `name` is a plain file stem: non-empty, no separators, no `..` (**ours**; the name
/// builds the path `map\<folder>\<name>.map`).
pub fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.contains('\\')
        && !name.contains('/')
        && !name.contains(':')
        && !name.contains("..")
}

/// The default OpenForce campaigns folder next to the save root:
/// `Documents\OpenForce\campaigns` (**ours**, **MOD-02-19**). `None` without a home.
pub fn default_openforce_dir() -> Option<PathBuf> {
    let home = std::env::var_os("USERPROFILE").or_else(|| std::env::var_os("HOME"))?;
    Some(
        PathBuf::from(home)
            .join("Documents")
            .join("OpenForce")
            .join("campaigns"),
    )
}

#[cfg(test)]
#[allow(clippy::unwrap_used)]
mod tests {
    use super::*;

    #[test]
    fn a_full_manifest_parses_with_every_field() {
        let def = parse_manifest(
            br#"{
                "name": "My Campaign",
                "author": "Your Name",
                "description": "A short description shown in the detail panel.",
                "campaign_folder": "mycampaign",
                "start_map": "mycampaign_start",
                "tutorial_map": "mycampaign_tutorial",
                "starterkit": "SK_mycampaign.des",
                "campaign_name_id": 6543,
                "avatar_type": 9
            }"#,
        )
        .unwrap();
        assert_eq!(def.name, "My Campaign");
        assert_eq!(def.author, "Your Name");
        assert_eq!(def.campaign_folder, "mycampaign");
        assert_eq!(def.start_map, "mycampaign_start");
        assert_eq!(def.tutorial_map, "mycampaign_tutorial");
        assert_eq!(def.starterkit, "SK_mycampaign.des");
        assert_eq!(def.campaign_name_id, Some(6543));
        assert_eq!(def.avatar_type, Some(9));
    }

    #[test]
    fn unknown_keys_are_ignored_and_unset_fields_stay_empty() {
        let def = parse_manifest(
            br#"{ "name": "n", "campaign_folder": "f", "start_map": "m", "future": {"a": 1} }"#,
        )
        .unwrap();
        assert_eq!(def.name, "n");
        assert_eq!(def.author, "");
        assert_eq!(def.description, "");
        assert_eq!(def.campaign_name_id, None);
        assert_eq!(def.avatar_type, None);
        assert_eq!(def.intro_video, "");
    }

    #[test]
    fn a_manifest_that_is_not_an_object_is_an_error() {
        assert!(parse_manifest(b"[]").is_err());
        assert!(parse_manifest(b"\"x\"").is_err());
        assert!(parse_manifest(b"{").is_err());
    }

    #[test]
    fn a_wrongly_typed_field_is_an_error() {
        let err = parse_manifest(br#"{ "name": 5 }"#).unwrap_err();
        assert!(err.contains("\"name\" must be a string"));
        let err = parse_manifest(br#"{ "avatar_type": "8" }"#).unwrap_err();
        assert!(err.contains("\"avatar_type\" must be a number"));
    }

    #[test]
    fn long_strings_are_cut_to_the_engine_field_sizes() {
        let def = parse_manifest(
            format!(
                r#"{{ "name": "{}", "description": "{}" }}"#,
                "x".repeat(200),
                "y".repeat(400)
            )
            .as_bytes(),
        )
        .unwrap();
        assert_eq!(def.name.chars().count(), 63);
        assert_eq!(def.description.chars().count(), 255);
    }

    #[test]
    fn folder_rules_follow_the_framework() {
        for good in ["mycampaign", "Camp_2", "campaign"] {
            assert_eq!(folder_violation(good), Ok(()), "{good}");
        }
        assert!(folder_violation("a\\b").is_err());
        assert!(folder_violation("a/b").is_err());
        assert!(folder_violation("a:b").is_err());
        assert!(folder_violation("a..b").is_err());
        for reserved in RESERVED_FOLDERS {
            assert!(folder_violation(reserved).is_err(), "{reserved}");
            assert!(
                folder_violation(&reserved.to_uppercase()).is_err(),
                "{reserved}"
            );
        }
    }

    #[test]
    fn the_intro_names_a_plain_movie_stem() {
        let with = |v: &str| CampaignDef {
            intro_video: v.to_string(),
            ..CampaignDef::default()
        };
        assert_eq!(with("videos\\intro").intro_stem(), Some("intro"));
        assert_eq!(with("videos/intro.bik").intro_stem(), Some("intro"));
        assert_eq!(with("Videos\\Intro2").intro_stem(), Some("Intro2"));
        assert_eq!(with("intro").intro_stem(), Some("intro"));
        assert_eq!(with("").intro_stem(), None);
        assert_eq!(with("videos\\..\\x").intro_stem(), None);
        assert_eq!(with("videos\\a/b").intro_stem(), None);
    }

    #[test]
    fn map_names_must_be_plain() {
        assert!(is_plain_name("000_Greyfell"));
        assert!(!is_plain_name(""));
        assert!(!is_plain_name("../x"));
        assert!(!is_plain_name("a/b"));
        assert!(!is_plain_name("a\\b"));
    }
}
