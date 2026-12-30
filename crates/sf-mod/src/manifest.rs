// SPDX-License-Identifier: GPL-3.0-or-later
//! `sfmod.json` — the OpenForce mod manifest (M-E0, the editor's mod package).
//!
//! # Why a second manifest, next to `mod\config.des`
//!
//! The engine's own mod declaration is `mod\config.des` ([`crate::config`]): a flat list of
//! available mods and the installed indices, with no notion of a dependency, a version or a
//! load-order rule beyond "the list's order". The editor's mod package (`docs/EDITOR-PLAN.md`
//! §2 A2: a folder with text database overlays, map projects, assets, scripts and a manifest
//! naming id, version, dependencies and licence) needs those facts, and the original game's
//! format has nowhere to put them. This file is therefore **ours**: a JSON manifest at the root
//! of a mod folder, read by OpenForce only. A mod that ships both keeps `config.des` for the
//! original game and `sfmod.json` for this one; neither reader looks at the other's file.
//!
//! # The schema
//!
//! ```json
//! {
//!   "id": "greyfell_extended",
//!   "name": "Greyfell Extended",
//!   "version": "1.2.0",
//!   "author": "…",
//!   "description": "…",
//!   "licence": "CC-BY-4.0",
//!   "depends": ["core_tweaks", { "id": "balance", "min_version": "1.1.0" }],
//!   "load_after": ["core_tweaks"],
//!   "options": [
//!     { "key": "hard_mode", "label": "Hard mode", "description": "Enemies hit twice as hard.", "kind": "bool", "default": 0 },
//!     { "key": "gold_rate", "label": "Gold rate", "kind": "int", "min": 0, "max": 10, "default": 5 },
//!     { "key": "theme", "label": "Theme", "kind": "choice", "choices": ["Light", "Dark"], "default": 1 }
//!   ],
//!   "scripts": [
//!     { "script": "script/mod/init.lua", "platform": "*" }
//!   ]
//! }
//! ```
//!
//! * `id` — **required**, a plain name (letters, digits, `_`, `-`, `.`; no separators, no
//!   `..`). It is the identity every dependency and every load-order entry names.
//! * `name` — the display name; the `id` when unset.
//! * `version` — a dotted numeric version (`1`, `1.2`, `1.2.3`; each part `0..=u32::MAX`); unset
//!   is `0`.
//! * `depends` — each entry is a mod id, or an object `{ "id": …, "min_version": … }` requiring
//!   the dependency to be at least that version. A dependency must be **enabled** and must load
//!   **before** the mod that names it ([`crate::loadorder`]).
//! * `load_after` — ids that must load before this mod when they are enabled; a soft ordering
//!   constraint (an absent id is not an error, unlike `depends`).
//! * `options` — each entry is one row of the settings' Mods tab: `key` (needed), `label` (the
//!   short text the row shows; the `key` when unset), `description` (the long text the row's
//!   tooltip shows; the `label` when unset), `kind` (`bool`, `int` with `min`/`max`, or `choice`
//!   with `choices`) and `default` (clamped into the range).
//! * `author`, `description`, `licence` — free text, carried for the UI and the package.
//! * `scripts` — the mod's event scripts (`docs/spec/EVENTS-01.md` §4.9), in manifest order:
//!   each is a `script/...lua` key that runs at a platform load, after the platform's own
//!   scripts, and its `Events.On` / `SFSF.Spells.Register` registrations are adopted by the
//!   pump. `platform` is a map-script platform number (`script/p<id>`), or `"*"`/absent for
//!   every platform. A script that shadows a file the install already serves is not listed:
//!   the mounted copy is run by the platform's own load, and running it twice would double its
//!   registrations. The order is the load order of the mods, then the manifest's own order.
//!
//! Unknown keys are ignored (the format is forward compatible, as the campaign manifest is).
//! A manifest that is not one JSON object, or whose known fields have the wrong type, is an
//! error naming the field; nothing is guessed.

use std::path::Path;

/// The manifest's file name at the root of a mod folder.
pub const MANIFEST_NAME: &str = "sfmod.json";
/// The largest manifest this reader loads. Real manifests are a few hundred bytes; the bound
/// exists so a corrupt path cannot drive an allocation (`AGENTS.md`, rule "No panics on input").
pub const MANIFEST_MAX_BYTES: u64 = 64 * 1024;
/// The most entries one `depends` or `load_after` array may carry.
pub const MAX_DEPENDENCIES: usize = 64;
/// The longest id this reader accepts.
pub const MAX_ID_LEN: usize = 64;
/// The most options one mod may declare.
pub const MAX_OPTIONS: usize = 32;
/// The most entries one `choice` option may list.
pub const MAX_CHOICES: usize = 16;
/// The longest option label or choice text this reader accepts.
pub const MAX_LABEL_LEN: usize = 100;
/// The longest option description this reader accepts (the row's tooltip; the label is the short
/// text the row shows). The restored-content mod's full sentences are around 100 characters.
pub const MAX_DESCRIPTION_LEN: usize = 500;

/// One dependency of a mod.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dependency {
    /// The required mod's id.
    pub id: String,
    /// The least acceptable version (`None` = any version).
    pub min_version: Option<ModVersion>,
}

/// A dotted numeric version: `1`, `1.2`, `1.2.3` (each part `0..=u32::MAX`, at most four
/// parts). Ordered part by part, a missing part counting as `0`, so `1.2 == 1.2.0 < 1.2.1`.
///
/// The order is the tuple order of the four parts with the missing ones zeroed, so the derived
/// `Ord` is the version order and no comparison code can drift from it. The written length is
/// not part of the identity (`1.2` *is* `1.2.0`); it only shapes the display form.
#[derive(Clone, Copy, Debug, Default)]
pub struct ModVersion {
    /// The parts, most significant first, missing parts zero.
    parts: [u32; 4],
    /// How many parts the manifest wrote (for the display form only).
    len: u8,
}

impl PartialEq for ModVersion {
    fn eq(&self, other: &Self) -> bool {
        self.parts == other.parts
    }
}

impl Eq for ModVersion {}

impl PartialOrd for ModVersion {
    fn partial_cmp(&self, other: &Self) -> Option<std::cmp::Ordering> {
        Some(self.cmp(other))
    }
}

impl Ord for ModVersion {
    fn cmp(&self, other: &Self) -> std::cmp::Ordering {
        self.parts.cmp(&other.parts)
    }
}

impl ModVersion {
    /// Parse `1`, `1.2`, `1.2.3` or `1.2.3.4`. Empty parts, non-digits and more than four parts
    /// are refused.
    pub fn parse(text: &str) -> Option<ModVersion> {
        let text = text.trim();
        if text.is_empty() {
            return None;
        }
        let mut parts = [0u32; 4];
        let mut len = 0u8;
        for (i, part) in text.split('.').enumerate() {
            if i >= parts.len() {
                return None;
            }
            if part.is_empty() || !part.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let value = part.parse::<u32>().ok()?;
            if let Some(slot) = parts.get_mut(i) {
                *slot = value;
            }
            len = len.saturating_add(1);
        }
        Some(ModVersion { parts, len })
    }

    /// The parts as written, most significant first.
    pub fn parts(&self) -> &[u32] {
        let n = usize::from(self.len).min(self.parts.len());
        self.parts.get(..n).unwrap_or(&[])
    }
}

impl std::fmt::Display for ModVersion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let parts = self.parts();
        if parts.is_empty() {
            return f.write_str("0");
        }
        for (i, part) in parts.iter().enumerate() {
            if i > 0 {
                f.write_str(".")?;
            }
            write!(f, "{part}")?;
        }
        Ok(())
    }
}

/// What an imported archive is (`sfmod.json` `"kind"`, MOD-02-29). Only [`ModKind::Overhaul`]
/// changes how the folder loads (it is a game variant, never part of `mods.json`); the other
/// kinds tell the importer and the lists where the files belong.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash)]
pub enum ModKind {
    /// A plain mod (the default, and what a manifest without `kind` is).
    #[default]
    Mod,
    /// Loose files laid over the game that is running (textures, models, sounds, scripts).
    Overlay,
    /// A content pack (`.ofpak`: textures, models, music) the setup stages read.
    Pack,
    /// A custom campaign: its home is `Documents\OpenForce\campaigns\<id>\` with `campaign.json`.
    Campaign,
    /// A game variant: its own `GameData.cff`, maps, scripts and textures replace the original's
    /// for one session (`<mods>\<id>\game\`, `docs/spec/MOD-02-CUSTOM-CAMPAIGNS.md` section 6).
    Overhaul,
}

impl ModKind {
    /// The manifest's word for the kind.
    pub fn as_str(self) -> &'static str {
        match self {
            ModKind::Mod => "mod",
            ModKind::Overlay => "overlay",
            ModKind::Pack => "pack",
            ModKind::Campaign => "campaign",
            ModKind::Overhaul => "overhaul",
        }
    }

    /// Read the manifest's word (case-insensitive).
    pub fn parse(text: &str) -> Option<ModKind> {
        match text.trim().to_ascii_lowercase().as_str() {
            "mod" => Some(ModKind::Mod),
            "overlay" => Some(ModKind::Overlay),
            "pack" => Some(ModKind::Pack),
            "campaign" => Some(ModKind::Campaign),
            "overhaul" => Some(ModKind::Overhaul),
            _ => None,
        }
    }
}

/// One parsed `sfmod.json`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModManifest {
    /// What the archive is (`mod` when the manifest does not say).
    pub kind: ModKind,
    /// The mod's identity; every dependency and load-order entry names this.
    pub id: String,
    /// The display name (`id` when the manifest does not give one).
    pub name: String,
    /// The declared version (`0` when unset).
    pub version: ModVersion,
    /// `depends`: enabled and loaded before this mod, at least `min_version`.
    pub depends: Vec<Dependency>,
    /// `load_after`: loaded before this mod when enabled (soft).
    pub load_after: Vec<String>,
    pub author: String,
    pub description: String,
    pub licence: String,
    /// `options`: the settings the mod offers (r59), in manifest order.
    pub options: Vec<ModOption>,
    /// The ids the mod claims for its own behaviour (SFSF-COMPAT 0: a replacement is per mod and
    /// listed in the mod list / `ConflictReport`).
    pub claims: ModClaims,
    /// `addons`: scripts that run **besides** a platform's own, switched by an option
    /// (`docs/MODS.md` 4a, RESTORE-01).
    pub addons: Vec<ModAddon>,
    /// `scripts`: event scripts that run at a platform load without replacing a base file
    /// (`docs/spec/EVENTS-01.md` §4.9).
    pub scripts: Vec<ModScriptEntry>,
    /// `overlays`: folders of database overlays that load only while a bool option is on
    /// (`docs/MODS.md` 4a).
    pub overlays: Vec<ModOverlayBinding>,
    /// Set by the legacy loader ([`crate::legacy`]) on a manifest it synthesised for a folder of
    /// the original's layout: never written to a file, and always `false` for a manifest read
    /// from one.
    pub legacy: bool,
}

/// The most overlay bindings one manifest may list.
pub const MAX_OVERLAY_BINDINGS: usize = 32;

/// One bound overlay folder (`"overlays": [{ "option", "data" }]`): the `<chunk id>.json` files
/// of the folder `data` merge over the database exactly like the mod's own `data/` files, but
/// only while the bool option `option` of the same mod is on (the player's stored value, else the
/// manifest default). With the option off the database is the same bytes as without the mod.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModOverlayBinding {
    /// The key of a bool option of this manifest.
    pub option: String,
    /// The folder inside the mod (`data/<name>`, `/` separators, no `..`); the plain `data/`
    /// folder is the mod's own and is always loaded.
    pub data: String,
}

/// The most add-on scripts one manifest may list.
pub const MAX_ADDONS: usize = 64;

/// One add-on script of a mod (`"addons": [{ "option", "platform", "script" }]`): the file runs
/// on `platform` after that platform's own scripts have loaded, and only while the bool option
/// `option` of the same mod is on. A mod's layers are options, so the player switches each on
/// the Mods page and the original campaign is untouched while all are off.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModAddon {
    /// The key of a bool option of this manifest.
    pub option: String,
    /// The platform (map script folder `script/p<id>`) the script runs on.
    pub platform: u32,
    /// The script's key inside the mod (`script/...lua`, `/` separators, no `..`).
    pub script: String,
}

/// The most event scripts one manifest may list.
pub const MAX_SCRIPTS: usize = 64;

/// One plain event script of a mod (`"scripts": [{ "script", "platform"? }]`): it runs at a
/// platform load and registers the mod's `Events.On` handlers or SFSF spell lines. `platform`
/// is `None` for `"*"`/absent (every platform) and `Some(p)` for `script/p<p>` only.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModScriptEntry {
    /// The script's key inside the mod (`script/...lua`, `/` separators, no `..`).
    pub script: String,
    /// The one platform it runs on; `None` runs it on every platform.
    pub platform: Option<u32>,
}

/// What kind of value an option holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OptionKind {
    /// Off (0) or on (1).
    Bool,
    /// A whole number in `min..=max`.
    Int { min: i32, max: i32 },
    /// An index into the listed texts.
    Choice(Vec<String>),
}

/// One setting a mod offers in the game's Mods page.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ModOption {
    /// The plain key the stored value and the mod name it by.
    pub key: String,
    /// The short text the Mods tab's row shows (one line). A manifest without a `label` uses the
    /// key; a manifest written before `description` existed put its long text here (the row then
    /// shows it cut to one line, and the tooltip is the same text).
    pub label: String,
    /// The full description, shown as the row's hover tooltip (`docs/MODS.md`). Empty when the
    /// manifest gives none: the tooltip is the label then.
    pub description: String,
    pub kind: OptionKind,
    /// The value when the player has not set one (always valid for the kind).
    pub default: i32,
}

impl ModOption {
    /// The lowest and highest value of this option.
    pub fn range(&self) -> (i32, i32) {
        match &self.kind {
            OptionKind::Bool => (0, 1),
            OptionKind::Int { min, max } => (*min, *max),
            OptionKind::Choice(c) => (0, i32::try_from(c.len().saturating_sub(1)).unwrap_or(0)),
        }
    }

    /// `value` brought into this option's range (a stored value from an older mod version).
    pub fn clamp(&self, value: i32) -> i32 {
        let (lo, hi) = self.range();
        value.clamp(lo, hi)
    }

    /// The settings key of this option for mod `mod_id`: `("Mods", "<id>.<key>")`.
    pub fn setting_key(&self, mod_id: &str) -> (&'static str, String) {
        ("Mods", format!("{mod_id}.{}", self.key))
    }
}

/// What a manifest claims: the spell lines and building types whose behaviour the mod replaces
/// (a custom line's own id included). Load order decides who wins; two mods claiming the same id
/// is a conflict the report names (`loadorder::claim_conflicts`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ModClaims {
    pub spell_lines: Vec<u16>,
    pub buildings: Vec<u16>,
}

/// The most ids one manifest may claim per family.
const MAX_CLAIMS: usize = 256;

impl ModClaims {
    fn parse(object: &serde_json::Map<String, serde_json::Value>) -> Result<ModClaims, String> {
        let list = |field: &str| -> Result<Vec<u16>, String> {
            match object.get(field) {
                None | Some(serde_json::Value::Null) => Ok(Vec::new()),
                Some(serde_json::Value::Array(entries)) => {
                    if entries.len() > MAX_CLAIMS {
                        return Err(format!(
                            "\"claims\" \"{field}\" has {} entries; the maximum is {MAX_CLAIMS}",
                            entries.len()
                        ));
                    }
                    entries
                        .iter()
                        .map(|e| {
                            u16::try_from(e.as_u64().ok_or_else(|| {
                                format!("a \"{field}\" claim must be a number, got {e}")
                            })?)
                            .map_err(|_| format!("a \"{field}\" claim must fit in 16 bits"))
                        })
                        .collect()
                }
                Some(other) => Err(format!(
                    "\"claims\" \"{field}\" must be an array of numbers, got {other}"
                )),
            }
        };
        Ok(ModClaims {
            spell_lines: list("spell_lines")?,
            buildings: list("buildings")?,
        })
    }
}

impl ModManifest {
    /// The manifest file's path inside a mod folder.
    pub fn path_in(directory: &Path) -> std::path::PathBuf {
        directory.join(MANIFEST_NAME)
    }

    /// Read and parse a mod folder's manifest. A folder with no `sfmod.json` is `Ok(None)`:
    /// an engine-style mod (only `config.des`) is not an error.
    pub fn load(directory: &Path) -> Result<Option<ModManifest>, String> {
        let path = Self::path_in(directory);
        let meta = match std::fs::metadata(&path) {
            Ok(meta) => meta,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(format!("cannot read {}: {e}", path.display())),
        };
        if meta.len() > MANIFEST_MAX_BYTES {
            return Err(format!(
                "{} is {} bytes; the maximum is {MANIFEST_MAX_BYTES}",
                path.display(),
                meta.len()
            ));
        }
        let bytes =
            std::fs::read(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
        Self::parse(&bytes).map(Some)
    }

    /// Parse a manifest image.
    pub fn parse(bytes: &[u8]) -> Result<ModManifest, String> {
        Self::parse_with_source(bytes, MANIFEST_NAME)
    }

    /// Parse a manifest image, naming the file in every error (a mod's manifest or the load
    /// list both use this reader's version and id grammar).
    pub(crate) fn parse_with_source(bytes: &[u8], source: &str) -> Result<ModManifest, String> {
        Self::parse_object(bytes).map_err(|e| format!("{source}: {e}"))
    }

    fn parse_object(bytes: &[u8]) -> Result<ModManifest, String> {
        let value: serde_json::Value =
            serde_json::from_slice(bytes).map_err(|e| format!("not valid JSON: {e}"))?;
        let object = value
            .as_object()
            .ok_or_else(|| "the manifest must be a single JSON object".to_string())?;
        let text = |key: &str| -> Result<String, String> {
            match object.get(key) {
                None | Some(serde_json::Value::Null) => Ok(String::new()),
                Some(serde_json::Value::String(s)) => Ok(s.trim().to_string()),
                Some(other) => Err(format!("\"{key}\" must be a string, got {other}")),
            }
        };
        let id = text("id")?;
        if id.is_empty() {
            return Err("the manifest has no \"id\"".to_string());
        }
        if !is_plain_id(&id) {
            return Err(format!(
                "\"id\" {id:?} must be a plain name (letters, digits, '_', '-', '.', at most \
                 {MAX_ID_LEN} characters)"
            ));
        }
        let version_text = text("version")?;
        let version = if version_text.is_empty() {
            ModVersion::default()
        } else {
            ModVersion::parse(&version_text)
                .ok_or_else(|| format!("\"version\" {version_text:?} is not a dotted number"))?
        };
        let name = {
            let declared = text("name")?;
            if declared.is_empty() {
                id.clone()
            } else {
                declared
            }
        };
        let depends = match object.get("depends") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(serde_json::Value::Array(entries)) => {
                if entries.len() > MAX_DEPENDENCIES {
                    return Err(format!(
                        "\"depends\" has {} entries; the maximum is {MAX_DEPENDENCIES}",
                        entries.len()
                    ));
                }
                let mut out = Vec::with_capacity(entries.len());
                for (i, entry) in entries.iter().enumerate() {
                    out.push(parse_dependency(entry, i)?);
                }
                out
            }
            Some(other) => {
                return Err(format!("\"depends\" must be an array, got {other}"));
            }
        };
        let load_after = match object.get("load_after") {
            None | Some(serde_json::Value::Null) => Vec::new(),
            Some(serde_json::Value::Array(entries)) => {
                if entries.len() > MAX_DEPENDENCIES {
                    return Err(format!(
                        "\"load_after\" has {} entries; the maximum is {MAX_DEPENDENCIES}",
                        entries.len()
                    ));
                }
                let mut out = Vec::with_capacity(entries.len());
                for entry in entries {
                    let id = entry
                        .as_str()
                        .ok_or_else(|| {
                            format!("\"load_after\" entries must be strings, got {entry}")
                        })?
                        .trim()
                        .to_string();
                    if !is_plain_id(&id) {
                        return Err(format!("\"load_after\" entry {id:?} is not a plain mod id"));
                    }
                    out.push(id);
                }
                out
            }
            Some(other) => {
                return Err(format!("\"load_after\" must be an array, got {other}"));
            }
        };
        let options = parse_options(object.get("options"))?;
        let addons = parse_addons(object.get("addons"), &options)?;
        let scripts = parse_scripts(object.get("scripts"))?;
        let overlays = parse_overlays(object.get("overlays"), &options)?;
        let kind_text = text("kind")?;
        let kind = if kind_text.is_empty() {
            ModKind::Mod
        } else {
            ModKind::parse(&kind_text).ok_or_else(|| {
                format!(
                    "\"kind\" {kind_text:?} is not one of mod, overlay, pack, campaign, overhaul"
                )
            })?
        };
        Ok(ModManifest {
            kind,
            id,
            name,
            version,
            depends,
            load_after,
            author: text("author")?,
            description: text("description")?,
            licence: text("licence")?,

            options,
            addons,
            scripts,
            overlays,

            claims: match object.get("claims") {
                None | Some(serde_json::Value::Null) => ModClaims::default(),
                Some(serde_json::Value::Object(claims)) => ModClaims::parse(claims)?,
                Some(other) => {
                    return Err(format!("\"claims\" must be an object, got {other}"));
                }
            },
            legacy: false,
        })
    }
}

fn parse_addons(
    value: Option<&serde_json::Value>,
    options: &[ModOption],
) -> Result<Vec<ModAddon>, String> {
    let entries = match value {
        None | Some(serde_json::Value::Null) => return Ok(Vec::new()),
        Some(serde_json::Value::Array(entries)) => entries,
        Some(other) => return Err(format!("\"addons\" must be an array, got {other}")),
    };
    if entries.len() > MAX_ADDONS {
        return Err(format!(
            "\"addons\" has {} entries; the maximum is {MAX_ADDONS}",
            entries.len()
        ));
    }
    let mut out = Vec::with_capacity(entries.len());
    for (i, entry) in entries.iter().enumerate() {
        let object = entry
            .as_object()
            .ok_or_else(|| format!("\"addons\" entry {i} must be an object"))?;
        let option = object
            .get("option")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        match options.iter().find(|o| o.key == option) {
            Some(o) if o.kind == OptionKind::Bool => {}
            Some(_) => {
                return Err(format!(
                    "\"addons\" entry {i}: option {option:?} is not a bool option"
                ))
            }
            None => {
                return Err(format!(
                    "\"addons\" entry {i}: \"option\" {option:?} names no option of this manifest"
                ))
            }
        }
        let platform = object
            .get("platform")
            .and_then(serde_json::Value::as_u64)
            .and_then(|p| u32::try_from(p).ok())
            .ok_or_else(|| format!("\"addons\" entry {i}: \"platform\" is not a whole number"))?;
        let script = object
            .get("script")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        if !is_plain_script(&script) {
            return Err(format!(
                "\"addons\" entry {i}: \"script\" {script:?} must be a `script/...lua` path with \
                 `/` separators and no `..`"
            ));
        }
        out.push(ModAddon {
            option,
            platform,
            script,
        });
    }
    Ok(out)
}

fn parse_overlays(
    value: Option<&serde_json::Value>,
    options: &[ModOption],
) -> Result<Vec<ModOverlayBinding>, String> {
    let entries = match value {
        None | Some(serde_json::Value::Null) => return Ok(Vec::new()),
        Some(serde_json::Value::Array(entries)) => entries,
        Some(other) => return Err(format!("\"overlays\" must be an array, got {other}")),
    };
    if entries.len() > MAX_OVERLAY_BINDINGS {
        return Err(format!(
            "\"overlays\" has {} entries; the maximum is {MAX_OVERLAY_BINDINGS}",
            entries.len()
        ));
    }
    let text = |object: &serde_json::Map<String, serde_json::Value>, key: &str| {
        object
            .get(key)
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string()
    };
    let mut out: Vec<ModOverlayBinding> = Vec::with_capacity(entries.len());
    for (i, entry) in entries.iter().enumerate() {
        let object = entry
            .as_object()
            .ok_or_else(|| format!("\"overlays\" entry {i} must be an object"))?;
        let option = text(object, "option");
        match options.iter().find(|o| o.key == option) {
            Some(o) if o.kind == OptionKind::Bool => {}
            Some(_) => {
                return Err(format!(
                    "\"overlays\" entry {i}: option {option:?} is not a bool option"
                ))
            }
            None => {
                return Err(format!(
                    "\"overlays\" entry {i}: \"option\" {option:?} names no option of this manifest"
                ))
            }
        }
        let data = text(object, "data");
        if !is_plain_overlay_folder(&data) {
            return Err(format!(
                "\"overlays\" entry {i}: \"data\" {data:?} must be a folder below `data/` \
                 (`data/<name>`) with `/` separators and no `..`"
            ));
        }
        if out.iter().any(|b| b.data == data) {
            return Err(format!(
                "\"overlays\" entry {i}: the folder {data:?} is bound twice"
            ));
        }
        out.push(ModOverlayBinding { option, data });
    }
    Ok(out)
}

/// `data/<name>[/...]` with `/` separators and no `.`/`..` segment: the one place a bound
/// overlay folder may sit (inside the mod's `data/`, whose own files it never mixes with).
fn is_plain_overlay_folder(path: &str) -> bool {
    path.starts_with("data/")
        && path.len() <= 120
        && !path.contains('\\')
        && !path.contains(':')
        && path
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
}

/// A `script/...lua` key with `/` separators and no `.`/`..` segment (the only paths a manifest
/// may name, so no entry can walk out of the mod folder).
fn is_plain_script(script: &str) -> bool {
    script.starts_with("script/")
        && script.ends_with(".lua")
        && script.len() <= 200
        && !script.contains('\\')
        && script
            .split('/')
            .all(|p| !p.is_empty() && p != "." && p != "..")
}

fn parse_scripts(value: Option<&serde_json::Value>) -> Result<Vec<ModScriptEntry>, String> {
    let entries = match value {
        None | Some(serde_json::Value::Null) => return Ok(Vec::new()),
        Some(serde_json::Value::Array(entries)) => entries,
        Some(other) => return Err(format!("\"scripts\" must be an array, got {other}")),
    };
    if entries.len() > MAX_SCRIPTS {
        return Err(format!(
            "\"scripts\" has {} entries; the maximum is {MAX_SCRIPTS}",
            entries.len()
        ));
    }
    let mut out = Vec::with_capacity(entries.len());
    for (i, entry) in entries.iter().enumerate() {
        let object = entry
            .as_object()
            .ok_or_else(|| format!("\"scripts\" entry {i} must be an object"))?;
        let script = object
            .get("script")
            .and_then(serde_json::Value::as_str)
            .map(str::trim)
            .unwrap_or_default()
            .to_string();
        if !is_plain_script(&script) {
            return Err(format!(
                "\"scripts\" entry {i}: \"script\" {script:?} must be a `script/...lua` path with \
                 `/` separators and no `..`"
            ));
        }
        let platform = match object.get("platform") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(text)) if text.trim() == "*" => None,
            Some(value) => Some(
                value
                    .as_u64()
                    .and_then(|p| u32::try_from(p).ok())
                    .ok_or_else(|| {
                        format!(
                            "\"scripts\" entry {i}: \"platform\" must be a whole number or \"*\""
                        )
                    })?,
            ),
        };
        out.push(ModScriptEntry { script, platform });
    }
    Ok(out)
}

fn parse_options(value: Option<&serde_json::Value>) -> Result<Vec<ModOption>, String> {
    let entries = match value {
        None | Some(serde_json::Value::Null) => return Ok(Vec::new()),
        Some(serde_json::Value::Array(entries)) => entries,
        Some(other) => return Err(format!("\"options\" must be an array, got {other}")),
    };
    if entries.len() > MAX_OPTIONS {
        return Err(format!(
            "\"options\" has {} entries; the maximum is {MAX_OPTIONS}",
            entries.len()
        ));
    }
    let mut out: Vec<ModOption> = Vec::with_capacity(entries.len());
    for (i, entry) in entries.iter().enumerate() {
        let object = entry
            .as_object()
            .ok_or_else(|| format!("\"options\" entry {i} must be an object"))?;
        let text = |name: &str| -> String {
            object
                .get(name)
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_string()
        };
        let num = |name: &str| -> Result<Option<i32>, String> {
            match object.get(name) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::Bool(b)) => Ok(Some(i32::from(*b))),
                Some(v) => v
                    .as_i64()
                    .and_then(|n| i32::try_from(n).ok())
                    .map(Some)
                    .ok_or_else(|| {
                        format!("\"options\" entry {i}: \"{name}\" is not a whole number")
                    }),
            }
        };
        let key = text("key");
        if !is_plain_id(&key) {
            return Err(format!("\"options\" entry {i} has no plain \"key\""));
        }
        if out.iter().any(|o| o.key == key) {
            return Err(format!("\"options\" key {key:?} is listed twice"));
        }
        let label = {
            let l = text("label");
            if l.is_empty() {
                key.clone()
            } else {
                l
            }
        };
        if label.chars().count() > MAX_LABEL_LEN {
            return Err(format!("\"options\" entry {i}: the label is too long"));
        }
        let description = text("description");
        if description.chars().count() > MAX_DESCRIPTION_LEN {
            return Err(format!(
                "\"options\" entry {i}: the description is too long"
            ));
        }
        let kind_name = text("kind");
        let kind = match kind_name.as_str() {
            "" | "bool" => OptionKind::Bool,
            "int" => {
                let min = num("min")?.unwrap_or(0);
                let max = num("max")?.unwrap_or(100);
                if min > max {
                    return Err(format!("\"options\" entry {i}: min is above max"));
                }
                OptionKind::Int { min, max }
            }
            "choice" => {
                let list = object
                    .get("choices")
                    .and_then(serde_json::Value::as_array)
                    .ok_or_else(|| format!("\"options\" entry {i}: a choice needs \"choices\""))?;
                if list.is_empty() || list.len() > MAX_CHOICES {
                    return Err(format!(
                        "\"options\" entry {i}: a choice lists 1 to {MAX_CHOICES} texts"
                    ));
                }
                let mut texts = Vec::with_capacity(list.len());
                for c in list {
                    let t = c
                        .as_str()
                        .ok_or_else(|| format!("\"options\" entry {i}: choices are strings"))?
                        .trim();
                    if t.chars().count() > MAX_LABEL_LEN {
                        return Err(format!("\"options\" entry {i}: a choice text is too long"));
                    }
                    texts.push(t.to_string());
                }
                OptionKind::Choice(texts)
            }
            other => {
                return Err(format!(
                    "\"options\" entry {i}: unknown kind {other:?} (bool, int or choice)"
                ))
            }
        };
        let mut option = ModOption {
            key,
            label,
            description,
            kind,
            default: 0,
        };
        let (lo, _) = option.range();
        option.default = option.clamp(num("default")?.unwrap_or(lo));
        out.push(option);
    }
    Ok(out)
}

fn parse_dependency(entry: &serde_json::Value, index: usize) -> Result<Dependency, String> {
    match entry {
        serde_json::Value::String(id) => {
            let id = id.trim().to_string();
            if !is_plain_id(&id) {
                return Err(format!(
                    "\"depends\" entry {index} ({id:?}) is not a plain mod id"
                ));
            }
            Ok(Dependency {
                id,
                min_version: None,
            })
        }
        serde_json::Value::Object(object) => {
            let id = object
                .get("id")
                .and_then(serde_json::Value::as_str)
                .map(str::trim)
                .unwrap_or_default()
                .to_string();
            if !is_plain_id(&id) {
                return Err(format!("\"depends\" entry {index} has no plain \"id\""));
            }
            let min_version = match object.get("min_version") {
                None | Some(serde_json::Value::Null) => None,
                Some(serde_json::Value::String(text)) => {
                    Some(ModVersion::parse(text).ok_or_else(|| {
                        format!(
                            "\"depends\" entry {index} (\"{id}\"): \"min_version\" {text:?} is not \
                             a dotted number"
                        )
                    })?)
                }
                Some(other) => {
                    return Err(format!(
                        "\"depends\" entry {index} (\"{id}\"): \"min_version\" must be a string, \
                         got {other}"
                    ))
                }
            };
            Ok(Dependency { id, min_version })
        }
        other => Err(format!(
            "\"depends\" entry {index} must be a mod id or an object, got {other}"
        )),
    }
}

/// Whether `id` is a plain mod id: non-empty, at most [`MAX_ID_LEN`] characters, and only
/// ASCII letters, digits, `_`, `-` and `.` — so it can never walk into a path.
pub fn is_plain_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.'))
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

    #[test]
    fn a_full_manifest_parses() {
        let m = ModManifest::parse(
            br#"{
                "id": "greyfell_extended",
                "name": "Greyfell Extended",
                "version": "1.2.0",
                "author": "me",
                "description": "d",
                "licence": "CC-BY-4.0",
                "depends": ["core", { "id": "balance", "min_version": "1.1" }],
                "load_after": ["core"],
                "future_key": {"x": 1}
            }"#,
        )
        .unwrap();
        assert_eq!(m.id, "greyfell_extended");
        assert_eq!(m.name, "Greyfell Extended");
        assert_eq!(m.version.to_string(), "1.2.0");
        assert_eq!(m.depends.len(), 2);
        assert_eq!(m.depends[0].id, "core");
        assert_eq!(m.depends[0].min_version, None);
        assert_eq!(m.depends[1].id, "balance");
        assert_eq!(m.depends[1].min_version, ModVersion::parse("1.1"));
        assert_eq!(m.load_after, vec!["core".to_string()]);
        assert_eq!(m.licence, "CC-BY-4.0");
    }

    #[test]
    fn the_minimal_manifest_takes_the_id_as_its_name() {
        let m = ModManifest::parse(br#"{ "id": "x" }"#).unwrap();
        assert_eq!(m.name, "x");
        assert_eq!(m.version, ModVersion::default());
        assert!(m.depends.is_empty());
        assert!(m.load_after.is_empty());
    }

    #[test]
    fn options_parse_with_defaults_clamped_into_their_range() {
        let m = ModManifest::parse(
            br#"{ "id": "x", "options": [
                { "key": "hard", "label": "Hard mode", "kind": "bool", "default": true },
                { "key": "gold", "kind": "int", "min": 2, "max": 9, "default": 50 },
                { "key": "theme", "kind": "choice", "choices": ["Light", "Dark"] }
            ] }"#,
        )
        .unwrap();
        assert_eq!(m.options.len(), 3);
        assert_eq!(m.options[0].kind, OptionKind::Bool);
        assert_eq!(m.options[0].default, 1);
        assert_eq!(
            m.options[1].label, "gold",
            "the label falls back to the key"
        );
        assert_eq!(
            m.options[1].default, 9,
            "a default above the range is clamped"
        );
        assert_eq!(m.options[2].range(), (0, 1));
        assert_eq!(m.options[2].clamp(7), 1);
        assert_eq!(
            m.options[1].setting_key("x"),
            ("Mods", "x.gold".to_string())
        );
    }

    /// A manifest may give a short `label` and a long `description`; one written before the field
    /// existed has the long text in `label` and an empty description (the row shows it cut to one
    /// line, and the tooltip falls back to that text).
    #[test]
    fn an_option_carries_its_description_or_falls_back_to_its_label() {
        let m = ModManifest::parse(
            br#"{ "id": "x", "options": [
                { "key": "a", "label": "Short", "description": "A longer explanation." },
                { "key": "b", "label": "Only the old long label" }
            ] }"#,
        )
        .unwrap();
        assert_eq!(m.options[0].label, "Short");
        assert_eq!(m.options[0].description, "A longer explanation.");
        assert_eq!(m.options[1].label, "Only the old long label");
        assert_eq!(m.options[1].description, "");
    }

    #[test]
    fn bad_options_are_refused_by_name() {
        for (json, needle) in [
            (r#"{"id":"x","options":{}}"#, "must be an array"),
            (r#"{"id":"x","options":[{"key":"a/b"}]}"#, "plain"),
            (r#"{"id":"x","options":[{"key":"a"},{"key":"a"}]}"#, "twice"),
            (
                r#"{"id":"x","options":[{"key":"a","kind":"int","min":5,"max":1}]}"#,
                "min",
            ),
            (
                r#"{"id":"x","options":[{"key":"a","kind":"choice"}]}"#,
                "choices",
            ),
            (
                r#"{"id":"x","options":[{"key":"a","kind":"colour"}]}"#,
                "unknown kind",
            ),
        ] {
            let e = ModManifest::parse(json.as_bytes()).unwrap_err();
            assert!(e.contains(needle), "{json}: {e}");
        }
    }

    #[test]
    fn a_manifest_without_options_has_none() {
        assert!(ModManifest::parse(br#"{ "id": "x" }"#)
            .unwrap()
            .options
            .is_empty());
    }

    #[test]
    fn a_missing_or_impure_id_is_refused() {
        assert!(ModManifest::parse(br#"{ "name": "x" }"#)
            .unwrap_err()
            .contains("\"id\""));
        for bad in ["../x", "a/b", "a\\b", "a b", ""] {
            let text = format!(r#"{{ "id": "{bad}" }}"#);
            assert!(ModManifest::parse(text.as_bytes()).is_err(), "{bad}");
        }
        assert!(
            ModManifest::parse(format!(r#"{{ "id": "{}" }}"#, "a".repeat(65)).as_bytes()).is_err()
        );
    }

    #[test]
    fn wrongly_typed_fields_are_refused() {
        assert!(ModManifest::parse(br#"{ "id": "x", "version": 3 }"#).is_err());
        assert!(ModManifest::parse(br#"{ "id": "x", "version": "1.x" }"#).is_err());
        assert!(ModManifest::parse(br#"{ "id": "x", "depends": "y" }"#).is_err());
        assert!(ModManifest::parse(br#"{ "id": "x", "depends": [3] }"#).is_err());
        assert!(
            ModManifest::parse(br#"{ "id": "x", "depends": [{"min_version": "1"}] }"#).is_err()
        );
        assert!(ModManifest::parse(br#"{ "id": "x", "load_after": [1] }"#).is_err());
        assert!(ModManifest::parse(b"[]").is_err());
    }

    #[test]
    fn versions_order_part_by_part_and_a_missing_part_is_zero() {
        let v = |s: &str| ModVersion::parse(s).unwrap();
        assert_eq!(v("1.2"), v("1.2.0"));
        assert!(v("1.2") < v("1.2.1"));
        assert!(v("1.10") > v("1.9"));
        assert!(v("2") > v("1.99.99"));
        assert_eq!(v("1.2.3").to_string(), "1.2.3");
        assert_eq!(v("1.2.0"), v("1.2"));
        assert_eq!(
            v("1.2.0").to_string(),
            "1.2.0",
            "the display keeps what was written"
        );
        assert!(ModVersion::parse("1.2.3.4.5").is_none());
        assert!(ModVersion::parse("1..2").is_none());
        assert!(ModVersion::parse("").is_none());
        assert!(ModVersion::parse("1.2.4294967296").is_none());
    }

    #[test]
    fn addons_name_a_bool_option_a_platform_and_a_script() {
        let m = ModManifest::parse(
            br#"{ "id": "x",
                 "options": [ { "key": "layer-a", "kind": "bool" },
                              { "key": "level", "kind": "int", "min": 0, "max": 3 } ],
                 "addons": [ { "option": "layer-a", "platform": 111,
                               "script": "script/p111/a.lua" } ] }"#,
        )
        .unwrap();
        assert_eq!(
            m.addons,
            vec![ModAddon {
                option: "layer-a".to_string(),
                platform: 111,
                script: "script/p111/a.lua".to_string(),
            }]
        );
        let bad = |addons: &str| {
            ModManifest::parse(
                format!(
                    r#"{{ "id": "x", "options": [ {{ "key": "a" }}, {{ "key": "n", "kind": "int" }} ],
                         "addons": {addons} }}"#
                )
                .as_bytes(),
            )
            .unwrap_err()
        };
        assert!(
            bad(r#"[{ "option": "zzz", "platform": 1, "script": "script/a.lua" }]"#)
                .contains("names no option")
        );
        assert!(
            bad(r#"[{ "option": "n", "platform": 1, "script": "script/a.lua" }]"#)
                .contains("not a bool option")
        );
        assert!(
            bad(r#"[{ "option": "a", "platform": "x", "script": "script/a.lua" }]"#)
                .contains("platform")
        );
        for script in [
            "a.lua",
            "script/../a.lua",
            "script\\a.lua",
            "script/a.txt",
            "script//a.lua",
        ] {
            assert!(
                bad(&format!(
                    r#"[{{ "option": "a", "platform": 1, "script": {} }}]"#,
                    serde_json::Value::String(script.to_string())
                ))
                .contains("script"),
                "{script}"
            );
        }
        assert!(ModManifest::parse(br#"{ "id": "x" }"#)
            .unwrap()
            .addons
            .is_empty());
    }

    #[test]
    fn scripts_parse_with_an_optional_platform_and_stay_plain() {
        let m = ModManifest::parse(
            br#"{ "id": "x", "scripts": [
                { "script": "script/mod/init.lua", "platform": "*" },
                { "script": "script/mod/p63.lua", "platform": 63 },
                { "script": "script/mod/all.lua" }
            ] }"#,
        )
        .unwrap();
        assert_eq!(m.scripts.len(), 3);
        assert_eq!(m.scripts[0].platform, None);
        assert_eq!(m.scripts[1].platform, Some(63));
        assert_eq!(m.scripts[2].platform, None);
        assert_eq!(m.scripts[2].script, "script/mod/all.lua");
        assert!(ModManifest::parse(br#"{ "id": "x" }"#)
            .unwrap()
            .scripts
            .is_empty());
        for json in [
            r#"{"id":"x","scripts":{}}"#,
            r#"{"id":"x","scripts":[3]}"#,
            r#"{"id":"x","scripts":[{"script":"mod/init.lua"}]}"#,
            r#"{"id":"x","scripts":[{"script":"script/../init.lua"}]}"#,
            r#"{"id":"x","scripts":[{"script":"script\\init.lua"}]}"#,
            r#"{"id":"x","scripts":[{"script":"script/init.lua","platform":"p63"}]}"#,
            r#"{"id":"x","scripts":[{"script":"script/init.lua","platform":-1}]}"#,
        ] {
            assert!(
                ModManifest::parse(json.as_bytes()).is_err(),
                "accepted: {json}"
            );
        }
    }

    #[test]
    fn a_folder_without_a_manifest_is_not_an_error() {
        let dir = std::env::temp_dir().join(format!("sf-mod-manifest-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(ModManifest::load(&dir).unwrap(), None);
        std::fs::write(dir.join(MANIFEST_NAME), br#"{ "id": "x" }"#).unwrap();
        assert_eq!(
            ModManifest::load(&dir).unwrap().map(|m| m.id),
            Some("x".to_string())
        );
        let _ = std::fs::remove_dir_all(&dir);
    }
}
