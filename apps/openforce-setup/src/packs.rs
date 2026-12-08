// SPDX-License-Identifier: GPL-3.0-or-later
//! The OpenForce asset packs published on Nexus Mods (mod 100): `textures_hd.ofpak`,
//! `models_hd.ofpak` and `faces.ofpak`, each in a `.7z`, or all three in one.
//!
//! A downloaded file is recognised by its **content**, never by its name:
//!
//! * a bare `.ofpak` - its entries live under `textures_hd/`, `models_hd/` or `faces/`;
//! * a `.7z` or `.zip` - it holds a member named `textures_hd.ofpak`, `models_hd.ofpak` or
//!   `faces.ofpak` (in any folder);
//! * a folder - it holds such files.
//!
//! A fourth, optional pack goes with the HD models: `models_hd_extreme.ofpak`, the figures at 4
//! segments per edge that Model quality Extreme draws (ASSETS-03-18).
//!
//! Installing a pack **places the `.ofpak` into the install as it is** (no conversion, no
//! re-pack) and records the stage in the setup manifest, so the local Real-ESRGAN upscale, the
//! model conversion and the face fit are skipped for it.
//!
//! # Stamps
//!
//! A pack is accepted only when it is compatible with the converters this setup ships. The
//! compatibility is read from, in this order:
//!
//! 1. a **stamp**: `pack-info.json` (`{"tool": "...", "settings": "...", "setup_version": "..."}`),
//!    as an entry of the `.ofpak` (`<folder>/pack-info.json` or `pack-info.json`), or beside it in
//!    the archive or folder (`pack-info.json` or `<pack>.pack-info.json`). Its `tool` is the stage's
//!    own tag in `openforce-setup.json` (`texfmt-7 ...`, `sf-meshhd 10`, `faceinsert/21.3`); an
//!    older tag is refused ("this pack is older than this setup"), a newer one too;
//! 2. a **probe** of the files in the pack: the formats' own markers (KTX2 writer, the model
//!    format version and schema, the face rig version, the lip-sync magic). The probe is all an
//!    unstamped pack has: the packs the setup writes carry no tool version in their files.
//!
//! `openforce-setup --pack-info` prints the stamps of an install for its three packs.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};

use sf_pack::Archive;

use crate::sources::Asset;

/// The stamp's file name.
pub const STAMP_NAME: &str = "pack-info.json";

/// Which pack.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    TexturesHd,
    ModelsHd,
    Faces,
    /// The second figure set, beside [`Kind::ModelsHd`] (never instead of it).
    ModelsHdExtreme,
}

impl Kind {
    pub const ALL: [Kind; 4] = [
        Kind::TexturesHd,
        Kind::ModelsHd,
        Kind::Faces,
        Kind::ModelsHdExtreme,
    ];

    /// The data folder the pack replaces (and the prefix of its entries).
    pub fn folder(self) -> &'static str {
        match self {
            Kind::TexturesHd => "textures_hd",
            Kind::ModelsHd => sf_meshhd::BASE_SET,
            Kind::Faces => "faces",
            Kind::ModelsHdExtreme => sf_meshhd::EXTREME_SET,
        }
    }

    /// The pack's file name in the install.
    pub fn file(self) -> String {
        format!("{}.{}", self.folder(), sf_pack::PACK_EXTENSION)
    }

    /// The asset row the pack belongs to.
    pub fn asset(self) -> Asset {
        match self {
            Kind::TexturesHd => Asset::Textures,
            Kind::ModelsHd | Kind::ModelsHdExtreme => Asset::Models,
            Kind::Faces => Asset::Faces,
        }
    }

    /// The row's own pack (the Extreme figures only add to the Models row's).
    pub fn of_asset(asset: Asset) -> Option<Kind> {
        Kind::ALL.into_iter().find(|k| k.asset() == asset)
    }

    /// The stage's key in the setup manifest.
    pub fn stage_key(self) -> &'static str {
        self.folder()
    }

    /// The converter tag this setup ships for the pack.
    pub fn shipped_tool(self) -> String {
        match self {
            Kind::TexturesHd => sf_assets::curated_textures::CONVERTER_TOOL.to_string(),
            Kind::ModelsHd | Kind::ModelsHdExtreme => sf_meshhd::TOOL_VERSION.to_string(),
            Kind::Faces => sf_facefit::pipeline::tool_tag(),
        }
    }

    /// The tag's family (what precedes its version).
    fn family(self) -> &'static str {
        match self {
            Kind::TexturesHd => "texfmt-",
            Kind::ModelsHd | Kind::ModelsHdExtreme => "sf-meshhd",
            Kind::Faces => "faceinsert/",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Kind::TexturesHd => "HD textures",
            Kind::ModelsHd => "HD models",
            Kind::ModelsHdExtreme => "Extreme figures",
            Kind::Faces => "faces",
        }
    }
}

/// Where a pack's bytes are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Origin {
    /// An `.ofpak` file.
    File(PathBuf),
    /// A member of a `.7z`.
    SevenZ {
        archive: PathBuf,
        member: String,
        size: u64,
    },
    /// A member of a `.zip`.
    Zip {
        archive: PathBuf,
        member: String,
        size: u64,
    },
}

impl Origin {
    /// Where it comes from, for a line of text.
    pub fn describe(&self) -> String {
        match self {
            Origin::File(p) => p.display().to_string(),
            Origin::SevenZ {
                archive, member, ..
            }
            | Origin::Zip {
                archive, member, ..
            } => format!("{} ({member})", archive.display()),
        }
    }
}

/// What the pack says about its converter.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Stamp {
    pub tool: String,
    pub settings: String,
    pub setup_version: String,
}

impl Stamp {
    /// Read a `pack-info.json`.
    pub fn parse(bytes: &[u8]) -> Option<Stamp> {
        let value: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        let text = |key: &str| {
            value
                .get(key)
                .and_then(serde_json::Value::as_str)
                .unwrap_or("")
                .to_string()
        };
        let stamp = Stamp {
            tool: text("tool"),
            settings: text("settings"),
            setup_version: text("setup_version"),
        };
        (!stamp.tool.is_empty()).then_some(stamp)
    }

    /// The file's text.
    pub fn to_json(&self, kind: Kind) -> String {
        stamp_json(kind.folder(), self)
    }
}

/// A stamp's file text for the pack of `folder` (`textures_hd`, or a pack of our own such as
/// `base`/`videos`/`audio`): the setup's own folders carry the same self-description, so a pack
/// made here can be told from one made by an older converter without a file beside it.
pub fn stamp_json(folder: &str, stamp: &Stamp) -> String {
    serde_json::to_string_pretty(&serde_json::json!({
        "format": 1,
        "pack": folder,
        "tool": stamp.tool,
        "settings": stamp.settings,
        "setup_version": stamp.setup_version,
    }))
    .unwrap_or_default()
}

/// A recognised pack.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pack {
    pub kind: Kind,
    pub origin: Origin,
    pub stamp: Option<Stamp>,
}

/// What a stamp says about this setup's converters.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Verdict {
    /// The stamp is this setup's.
    Current,
    /// No stamp: only the probe vouches for it.
    Unstamped,
    /// Made by an older converter.
    Older(String),
    /// Made by a newer converter than this setup knows.
    Newer(String),
}

impl Verdict {
    /// The refusal in words (`None`: the pack is acceptable).
    pub fn refusal(&self) -> Option<&str> {
        match self {
            Verdict::Older(text) | Verdict::Newer(text) => Some(text),
            _ => None,
        }
    }
}

/// The numbers of a tool tag after its family: `texfmt-7 bc7...` is `[7]`, `sf-meshhd 10` is
/// `[10]`, `faceinsert/21.3` is `[21, 3]`.
fn version_of(tool: &str, family: &str) -> Option<Vec<u64>> {
    let rest = tool.trim().strip_prefix(family)?;
    let digits: String = rest
        .trim_start()
        .chars()
        .take_while(|c| c.is_ascii_digit() || *c == '.')
        .collect();
    let parts: Vec<u64> = digits
        .split('.')
        .filter(|p| !p.is_empty())
        .filter_map(|p| p.parse().ok())
        .collect();
    (!parts.is_empty()).then_some(parts)
}

/// Judge a stamp against the converters this setup ships.
pub fn judge(kind: Kind, stamp: Option<&Stamp>) -> Verdict {
    let Some(stamp) = stamp else {
        return Verdict::Unstamped;
    };
    let shipped = kind.shipped_tool();
    if stamp.tool.trim() == shipped {
        return Verdict::Current;
    }
    let (Some(theirs), Some(ours)) = (
        version_of(&stamp.tool, kind.family()),
        version_of(&shipped, kind.family()),
    ) else {
        return Verdict::Older(format!(
            "this {} pack names another converter ({}): get the newer pack, or build from your \
             game files",
            kind.label(),
            stamp.tool
        ));
    };
    if theirs < ours {
        Verdict::Older(format!(
            "this {} pack is older than this setup ({} against {shipped}): get the newer pack, or \
             build from your game files",
            kind.label(),
            stamp.tool
        ))
    } else if theirs > ours {
        Verdict::Newer(format!(
            "this {} pack is newer than this setup ({} against {shipped}): update the setup (the \
             Update button), or build from your game files",
            kind.label(),
            stamp.tool
        ))
    } else {
        // The same version number with other settings words (texfmt-7 with other options).
        Verdict::Older(format!(
            "this {} pack was made with other converter settings ({} against {shipped}): get the \
             pack made for this setup, or build from your game files",
            kind.label(),
            stamp.tool
        ))
    }
}

/// The stamp this setup writes for an install's pack: the manifest's record of the stage.
pub fn stamp_from_manifest(manifest: &crate::manifest::Manifest, kind: Kind) -> Option<Stamp> {
    let record = manifest.stage(kind.stage_key())?;
    let tool = if kind == Kind::TexturesHd {
        // The textures record's tool is the converter's: the HD set came out of the same run.
        record.tool.clone()
    } else {
        record.tool.clone()
    };
    Some(Stamp {
        tool,
        settings: record.settings.clone(),
        setup_version: manifest.setup_version.clone(),
    })
    .filter(|s| !s.tool.is_empty())
}

/// `<folder>.pack-info.json` beside a pack (`models_hd.pack-info.json` next to
/// `models_hd.ofpak`) - the name the pack scanner reads ([`crate::packs::scan`], and the one
/// docs/INSTALL.md asks an upload to carry).
pub fn stamp_beside(pack: &Path, kind: Kind) -> PathBuf {
    let dir = pack.parent().unwrap_or_else(|| Path::new("."));
    dir.join(format!("{}.{STAMP_NAME}", kind.folder()))
}

/// Write a pack's `pack-info.json` **beside** it (owner 2026-12-05) so the owner can stamp a pack
/// before uploading without rewriting a multi-gigabyte `.ofpak`. The stamp is the install
/// manifest's own record for the pack's kind when `install` names such an install, else the
/// converter this setup ships. The kind is read from the pack's entries. Returns the file written.
pub fn write_stamp_beside(pack: &Path, install: Option<&Path>) -> Result<PathBuf, String> {
    let archive = Archive::open(pack).map_err(|e| format!("{}: {e}", pack.display()))?;
    let kind = kind_of_entries(&archive).ok_or_else(|| {
        format!(
            "{}: no textures_hd/, models_hd/ or faces/ entries to name the pack",
            pack.display()
        )
    })?;
    let stamp = install
        .map(crate::manifest::Manifest::load)
        .and_then(|manifest| stamp_from_manifest(&manifest, kind))
        .unwrap_or_else(|| Stamp {
            tool: kind.shipped_tool(),
            settings: String::new(),
            setup_version: crate::manifest::SETUP_VERSION.to_string(),
        });
    let out = stamp_beside(pack, kind);
    std::fs::write(&out, stamp.to_json(kind))
        .map_err(|e| format!("write {}: {e}", out.display()))?;
    Ok(out)
}

/// Why an HD texture pack has to have its grounds converted again (ASSETS-02-7), in the ordered
/// facts the check found; empty when every ground is up to date.
///
/// The reading, strongest first:
///
/// * the folder's own record (`textures_hd/manifest.json`) states a **source plan** below
///   [`sf_assets::curated_textures::SOURCE_PLAN`] and holds grounds: it was made by the old plan.
///   A record written before the field existed reads as plan 0 (the old one) - but only a record
///   that actually holds grounds is judged this way, because a folder a repair wrote may carry no
///   plan and still be current;
/// * no usable plan: a ground the install ships a `.dds` for that the pack serves only as
///   `<ground>_l<N>.ktx2` ([`sf_assets::curated_textures::grounds_from_levels_only`], the same
///   rule the game reads).
///
/// `hd`: the stems the folder serves; `record`: its parsed `manifest.json`, when it has one;
/// `dds`: the ground stems the install ships a `texture/<stem>.dds` for.
pub fn old_ground_plan<'a>(
    hd: &std::collections::HashSet<String>,
    record: Option<&serde_json::Value>,
    dds: impl IntoIterator<Item = &'a str>,
) -> GroundPlan {
    let plan = record.map(sf_assets::curated_textures::source_plan_of);
    let grounds = hd
        .iter()
        .filter(|stem| sf_assets::curated_textures::is_ground_stem(stem))
        .count();
    let from_levels = sf_assets::curated_textures::grounds_from_levels_only(hd, dds);
    let stale_by_stamp =
        plan.is_some_and(|p| p < sf_assets::curated_textures::SOURCE_PLAN) && grounds > 0;
    let stale = stale_by_stamp || !from_levels.is_empty();
    GroundPlan {
        stale,
        plan,
        stale_by_stamp,
        grounds,
        from_levels,
    }
}

/// What [`old_ground_plan`] found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct GroundPlan {
    /// The pack draws at least one ground from the old plan: convert its grounds again.
    pub stale: bool,
    /// The source plan the folder's record states (`None`: no usable record).
    pub plan: Option<u32>,
    /// The record itself states the old plan and holds grounds.
    pub stale_by_stamp: bool,
    /// How many ground stems the folder serves.
    pub grounds: usize,
    /// The grounds served only from a chart level while the install has their `.dds`.
    pub from_levels: Vec<String>,
}

impl GroundPlan {
    /// One line for the log, or `None` when the folder is current.
    pub fn line(&self) -> Option<String> {
        if !self.stale {
            return None;
        }
        let named = if self.from_levels.is_empty() {
            // The stamp says old but no stem shows it (a partial repair left a stale plan): the
            // repair re-stamps the record and writes nothing.
            format!("{} ground(s)", self.grounds)
        } else {
            format!(
                "{} ground(s), e.g. {}",
                self.from_levels.len(),
                self.from_levels.first().map(String::as_str).unwrap_or("")
            )
        };
        Some(format!(
            "the HD ground textures were made from the far chart's thumbnails ({named}; source \
             plan {} against {}): they are rebuilt in full detail from the grounds' own .dds, and \
             the rest of the HD set is kept",
            self.plan
                .map_or_else(|| "not recorded".to_string(), |p| p.to_string()),
            sf_assets::curated_textures::SOURCE_PLAN,
        ))
    }
}

// ---- reading ------------------------------------------------------------------------------

fn base_name(name: &str) -> String {
    name.replace('\\', "/")
        .rsplit('/')
        .next()
        .unwrap_or("")
        .to_ascii_lowercase()
}

fn is_stamp_name(name: &str) -> bool {
    let base = base_name(name);
    base == STAMP_NAME || base.ends_with(&format!(".{STAMP_NAME}"))
}

fn kind_of_file(name: &str) -> Option<Kind> {
    let base = base_name(name);
    Kind::ALL.into_iter().find(|k| base == k.file())
}

/// The kind a stamp file names (`<pack>.pack-info.json`), if any.
fn kind_of_stamp_file(name: &str) -> Option<Kind> {
    let base = base_name(name);
    Kind::ALL
        .into_iter()
        .find(|k| base == format!("{}.{STAMP_NAME}", k.folder()))
}

/// Which pack an `.ofpak`'s entries make: the folder most entries sit under.
fn kind_of_entries(archive: &Archive) -> Option<Kind> {
    let mut counts = [0usize; 4];
    for entry in archive.entries() {
        let first = entry.name.split('/').next().unwrap_or("");
        if let Some(at) = Kind::ALL.iter().position(|k| k.folder() == first) {
            if let Some(slot) = counts.get_mut(at) {
                *slot += 1;
            }
        }
    }
    let (at, best) = counts.iter().enumerate().max_by_key(|(_, n)| **n)?;
    let total = archive.entries().len();
    (*best > 0 && *best * 2 > total)
        .then(|| Kind::ALL.get(at).copied())
        .flatten()
}

/// The stamp inside an opened `.ofpak`.
fn stamp_in(archive: &Archive, kind: Kind) -> Option<Stamp> {
    for name in [
        format!("{}/{STAMP_NAME}", kind.folder()),
        STAMP_NAME.to_string(),
    ] {
        if let Ok(bytes) = archive.read(&name) {
            return Stamp::parse(&bytes);
        }
    }
    None
}

/// Look at the first entries named `suffix` and return what `check` says of the first failure.
fn sample(
    archive: &Archive,
    folder: &str,
    suffix: &str,
    what: &str,
    check: &dyn Fn(&[u8]) -> Result<(), String>,
) -> Result<usize, String> {
    let mut seen = 0usize;
    for entry in archive
        .entries()
        .iter()
        .filter(|e| e.name.starts_with(&format!("{folder}/")) && e.name.ends_with(suffix))
    {
        seen += 1;
        if seen > 3 {
            break;
        }
        let bytes = archive
            .read(&entry.name)
            .map_err(|e| format!("{} cannot be read from the pack: {e}", entry.name))?;
        check(&bytes).map_err(|why| format!("{what} {}: {why}", entry.name))?;
    }
    Ok(seen)
}

fn contains(haystack: &[u8], needle: &[u8]) -> bool {
    !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
}

/// Check the files of a pack against the formats this build reads: the markers each format
/// carries. `Err` says what is wrong.
pub fn probe(archive: &Archive, kind: Kind) -> Result<(), String> {
    let folder = kind.folder();
    let found = match kind {
        Kind::TexturesHd => sample(archive, folder, ".ktx2", "texture", &|b| {
            if !b.starts_with(&[0xAB, b'K', b'T', b'X', b' ', b'2', b'0', 0xBB]) {
                return Err("not a KTX2 file".to_string());
            }
            if !contains(b.get(..4096.min(b.len())).unwrap_or(b), b"OpenForce") {
                return Err("not written by the OpenForce converter".to_string());
            }
            Ok(())
        })?,
        Kind::ModelsHd | Kind::ModelsHdExtreme => {
            let ofm = sample(archive, folder, ".ofm", "model", &|b| {
                if b.get(..4) != Some(sf_render::cooked_mesh::MAGIC.as_slice()) {
                    return Err("not an OpenForce model".to_string());
                }
                let version = b
                    .get(4..6)
                    .and_then(|v| Some(u16::from_le_bytes(v.try_into().ok()?)))
                    .unwrap_or(0);
                if version != OFM_VERSION {
                    return Err(format!(
                        "model format {version}, this setup reads {OFM_VERSION}"
                    ));
                }
                Ok(())
            })?;
            sample(archive, folder, ".glb", "mesh", &|b| {
                if !contains(
                    b.get(..8192.min(b.len())).unwrap_or(b),
                    sf_assets::gltf::HD_SCHEMA.as_bytes(),
                ) {
                    return Err(format!(
                        "not an {} mesh (another model schema)",
                        sf_assets::gltf::HD_SCHEMA
                    ));
                }
                Ok(())
            })?;
            ofm
        }
        Kind::Faces => {
            let rigs = sample(archive, folder, ".facerig", "face rig", &|b| {
                let value: serde_json::Value =
                    serde_json::from_slice(b).map_err(|e| format!("not a face rig: {e}"))?;
                let version = value.get("version").and_then(serde_json::Value::as_u64);
                if version != Some(u64::from(sf_face::rig::RIG_VERSION)) {
                    return Err(format!(
                        "rig version {version:?}, this setup reads {}",
                        sf_face::rig::RIG_VERSION
                    ));
                }
                Ok(())
            })?;
            sample(archive, folder, ".lip", "lip-sync track", &|b| {
                if !b.starts_with(&sf_face::track::MAGIC[..5]) {
                    return Err("not a lip-sync track".to_string());
                }
                Ok(())
            })?;
            rigs
        }
    };
    if found == 0 {
        return Err(format!(
            "the pack holds no {} files under {folder}/",
            match kind {
                Kind::TexturesHd => ".ktx2",
                Kind::ModelsHd | Kind::ModelsHdExtreme => ".ofm",
                Kind::Faces => ".facerig",
            }
        ));
    }
    Ok(())
}

/// The OpenForce model format's version (`sf_render::cooked_mesh`: `b"OFM1"`, `u16` 1, `u16` 0).
const OFM_VERSION: u16 = 1;

/// What looking at a path found.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    /// The OpenForce packs it holds.
    pub packs: Vec<Pack>,
    /// Why a pack in it was set aside (a failed probe).
    pub problems: Vec<String>,
}

fn read_stamp_beside(dir: &Path, kind: Kind) -> Option<Stamp> {
    for name in [
        format!("{}.{STAMP_NAME}", kind.folder()),
        STAMP_NAME.to_string(),
    ] {
        if let Ok(bytes) = std::fs::read(dir.join(name)) {
            return Stamp::parse(&bytes);
        }
    }
    None
}

/// Open an `.ofpak` as a pack: its kind from its entries, its stamp, its probe.
fn from_ofpak(path: &Path, out: &mut Found) {
    let archive = match Archive::open(path) {
        Ok(a) => a,
        Err(e) => {
            out.problems
                .push(format!("{}: not an OpenForce pack: {e}", path.display()));
            return;
        }
    };
    let Some(kind) = kind_of_entries(&archive) else {
        // An .ofpak of another kind (a mod, the audio): not one of the three.
        return;
    };
    if let Err(why) = probe(&archive, kind) {
        out.problems.push(format!("{}: {why}", path.display()));
        return;
    }
    let stamp = stamp_in(&archive, kind)
        .or_else(|| path.parent().and_then(|dir| read_stamp_beside(dir, kind)));
    out.packs.push(Pack {
        kind,
        origin: Origin::File(path.to_path_buf()),
        stamp,
    });
}

fn from_dir(dir: &Path, out: &mut Found, depth: u32) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    let mut subdirs = Vec::new();
    for entry in entries.flatten() {
        let path = entry.path();
        match entry.file_type() {
            Ok(t) if t.is_file() => {
                if kind_of_file(&entry.file_name().to_string_lossy()).is_some()
                    || path
                        .extension()
                        .is_some_and(|e| e.eq_ignore_ascii_case(sf_pack::PACK_EXTENSION))
                {
                    from_ofpak(&path, out);
                }
            }
            Ok(t) if t.is_dir() && depth < 2 => subdirs.push(path),
            _ => {}
        }
    }
    for sub in subdirs {
        from_dir(&sub, out, depth + 1);
    }
}

/// The stamps beside the packs in a `.7z`: read the small files that come before the first pack
/// (the archive is read in its order and stops at the first `.ofpak`, which can be gigabytes).
fn seven_z_stamps(path: &Path) -> Vec<(Option<Kind>, Stamp)> {
    let mut out = Vec::new();
    let Ok(mut reader) = sevenz_rust::SevenZReader::open(path, sevenz_rust::Password::empty())
    else {
        return out;
    };
    let _ = reader.for_each_entries(|entry, data| {
        let name = entry.name().to_string();
        if kind_of_file(&name).is_some() {
            return Ok(false);
        }
        if is_stamp_name(&name) && entry.size() < 1 << 20 {
            let mut bytes = Vec::new();
            data.read_to_end(&mut bytes)?;
            if let Some(stamp) = Stamp::parse(&bytes) {
                out.push((kind_of_stamp_file(&name), stamp));
            }
        }
        Ok(true)
    });
    out
}

fn stamp_for(stamps: &[(Option<Kind>, Stamp)], kind: Kind) -> Option<Stamp> {
    stamps
        .iter()
        .find(|(k, _)| *k == Some(kind))
        .or_else(|| stamps.iter().find(|(k, _)| k.is_none()))
        .map(|(_, s)| s.clone())
}

/// Look at `path`: which OpenForce packs it holds. A path that is none of the three (the old
/// High Res Textures `.7z`, a folder of images, a Workshop pack) finds nothing; an `Err` is a file
/// that cannot be read at all.
pub fn scan(path: &Path) -> Result<Found, String> {
    let mut out = Found::default();
    if path.is_dir() {
        from_dir(path, &mut out, 0);
        return Ok(out);
    }
    let ext = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or("")
        .to_ascii_lowercase();
    match ext.as_str() {
        "ofpak" => from_ofpak(path, &mut out),
        "7z" => {
            let archive = sevenz_rust::Archive::open(path)
                .map_err(|e| format!("{}: not a .7z this setup can read: {e}", path.display()))?;
            let stamps = seven_z_stamps(path);
            for file in &archive.files {
                if file.is_directory() || !file.has_stream() {
                    continue;
                }
                if let Some(kind) = kind_of_file(file.name()) {
                    out.packs.push(Pack {
                        kind,
                        origin: Origin::SevenZ {
                            archive: path.to_path_buf(),
                            member: file.name().to_string(),
                            size: file.size(),
                        },
                        stamp: stamp_for(&stamps, kind),
                    });
                }
            }
        }
        "zip" => {
            let mut zip = sf_pack::zip::Zip::open(path)
                .map_err(|e| format!("{}: not a .zip this setup can read: {e}", path.display()))?;
            let members = zip.members.clone();
            let mut stamps = Vec::new();
            for member in members.iter().filter(|m| !m.is_dir()) {
                if is_stamp_name(&member.name) && member.size < 1 << 20 {
                    if let Some(stamp) = zip.read(member).ok().and_then(|b| Stamp::parse(&b)) {
                        stamps.push((kind_of_stamp_file(&member.name), stamp));
                    }
                }
            }
            for member in members.iter().filter(|m| !m.is_dir()) {
                if let Some(kind) = kind_of_file(&member.name) {
                    out.packs.push(Pack {
                        kind,
                        origin: Origin::Zip {
                            archive: path.to_path_buf(),
                            member: member.name.clone(),
                            size: member.size,
                        },
                        stamp: stamp_for(&stamps, kind),
                    });
                }
            }
        }
        _ => {}
    }
    Ok(out)
}

/// The pack of one kind in `found`, with the verdict on its stamp.
pub fn pick(found: &Found, kind: Kind) -> Option<(&Pack, Verdict)> {
    found
        .packs
        .iter()
        .find(|p| p.kind == kind)
        .map(|p| (p, judge(kind, p.stamp.as_ref())))
}

// ---- placing ------------------------------------------------------------------------------

/// What placing a pack did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Placed {
    pub path: PathBuf,
    pub entries: usize,
    pub bytes: u64,
    /// The pack carried its own `pack-info.json` inside (this setup's stamp or an older one);
    /// an unstamped pack is only vouched for by the probe.
    pub stamped: bool,
    /// The record for the setup manifest.
    pub tool: String,
    pub settings: String,
    pub sources: String,
}

/// How a placement ended.
pub enum Outcome {
    Placed(Placed),
    Stopped,
}

fn io_err(what: &str, e: impl std::fmt::Display) -> String {
    format!("{what}: {e}")
}

/// Copy `from` into `to` in chunks, reporting the bytes and stopping on `cancel`.
fn copy_stream(
    from: &mut dyn Read,
    to: &mut dyn Write,
    total: u64,
    cancel: &AtomicBool,
    progress: &dyn Fn(f64, String),
) -> Result<Option<u64>, String> {
    let mut buffer = vec![0u8; 1 << 20];
    let mut done = 0u64;
    loop {
        if cancel.load(Ordering::Relaxed) {
            return Ok(None);
        }
        let n = from.read(&mut buffer).map_err(|e| io_err("read", e))?;
        if n == 0 {
            break;
        }
        to.write_all(buffer.get(..n).unwrap_or(&[]))
            .map_err(|e| io_err("write", e))?;
        done += n as u64;
        progress(
            if total == 0 {
                0.0
            } else {
                done as f64 / total as f64
            },
            format!(
                "{:.2} of {:.2} GiB",
                done as f64 / f64::from(1u32 << 30),
                total as f64 / f64::from(1u32 << 30)
            ),
        );
    }
    Ok(Some(done))
}

/// Place `pack` into `location` as `<folder>.ofpak`: written next to its name, checked, then
/// renamed over the old pack. A refused pack (an older stamp found inside, a probe that fails)
/// leaves the install as it was.
pub fn place(
    pack: &Pack,
    location: &Path,
    cancel: &AtomicBool,
    progress: &dyn Fn(f64, String),
) -> Result<Outcome, String> {
    let kind = pack.kind;
    if let Some(why) = judge(kind, pack.stamp.as_ref()).refusal() {
        return Err(why.to_string());
    }
    std::fs::create_dir_all(location).map_err(|e| io_err("create the install folder", e))?;
    let final_path = location.join(kind.file());
    let part = location.join(format!("{}.part", kind.file()));
    let _ = std::fs::remove_file(&part);
    let written = {
        let mut file = std::fs::File::create(&part)
            .map_err(|e| io_err(&format!("create {}", part.display()), e))?;
        let result = write_pack(pack, &mut file, cancel, progress);
        match result {
            Ok(Some(n)) => {
                file.flush().map_err(|e| io_err("flush", e))?;
                n
            }
            Ok(None) => {
                drop(file);
                let _ = std::fs::remove_file(&part);
                return Ok(Outcome::Stopped);
            }
            Err(e) => {
                drop(file);
                let _ = std::fs::remove_file(&part);
                return Err(e);
            }
        }
    };
    let (entries, inner) = match verify_placed(&part, kind) {
        Ok(ok) => ok,
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            return Err(e);
        }
    };
    std::fs::rename(&part, &final_path).map_err(|e| {
        let _ = std::fs::remove_file(&part);
        io_err(&format!("replace {}", final_path.display()), e)
    })?;
    let stamp = inner.or_else(|| pack.stamp.clone());
    Ok(Outcome::Placed(Placed {
        path: final_path,
        entries,
        bytes: written,
        stamped: stamp.is_some(),
        tool: stamp
            .as_ref()
            .map_or_else(|| kind.shipped_tool(), |s| s.tool.clone()),
        settings: stamp.as_ref().map_or_else(
            || "from a downloaded pack (no stamp)".to_string(),
            |s| s.settings.clone(),
        ),
        sources: format!(
            "{} (placed as it is from {}, not converted here)",
            kind.file(),
            pack.origin.describe()
        ),
    }))
}

/// The placed file must be the pack that was announced: readable, of this kind, probing well, and
/// carrying no older stamp inside. Returns its entry count and its stamp.
fn verify_placed(path: &Path, kind: Kind) -> Result<(usize, Option<Stamp>), String> {
    let archive = Archive::open(path).map_err(|e| format!("the placed file is not a pack: {e}"))?;
    if kind_of_entries(&archive) != Some(kind) {
        return Err(format!("the file holds no {} pack", kind.label()));
    }
    probe(&archive, kind)?;
    let inner = stamp_in(&archive, kind);
    if let Some(why) = judge(kind, inner.as_ref()).refusal() {
        return Err(why.to_string());
    }
    Ok((archive.entries().len(), inner))
}

/// The pack of `kind` the install already holds from an archive that is gone now (the player
/// placed its packs, then deleted the `.7z`): kept as it is when the setup's record of that stage
/// names this archive and the placed `<folder>.ofpak` still verifies as a current pack. `Err` says
/// why nothing is kept; the caller then refuses the row as before.
pub fn kept_from(
    location: &Path,
    kind: Kind,
    archive: &Path,
    manifest: &crate::manifest::Manifest,
) -> Result<String, String> {
    let name = archive.display().to_string();
    let Some(record) = manifest.stage(kind.stage_key()) else {
        return Err(format!(
            "{name} is gone, and the install holds no record of a {} pack placed from it",
            kind.label()
        ));
    };
    if !record.sources.contains(&name) {
        return Err(format!(
            "{name} is gone, and the install's {} pack was not placed from it",
            kind.label()
        ));
    }
    let placed = location.join(kind.file());
    if !placed.is_file() {
        return Err(format!(
            "{name} is gone, and {} is not in the install",
            kind.file()
        ));
    }
    let (entries, _) = verify_placed(&placed, kind).map_err(|e| {
        format!(
            "{name} is gone, and the placed {} pack no longer verifies: {e}",
            kind.file()
        )
    })?;
    Ok(format!(
        "{} kept as placed: it came from {name}, which is gone; {entries} files, verified",
        kind.file()
    ))
}

fn write_pack(
    pack: &Pack,
    to: &mut std::fs::File,
    cancel: &AtomicBool,
    progress: &dyn Fn(f64, String),
) -> Result<Option<u64>, String> {
    match &pack.origin {
        Origin::File(path) => {
            let mut from = std::fs::File::open(path)
                .map_err(|e| io_err(&format!("open {}", path.display()), e))?;
            let total = from.metadata().map(|m| m.len()).unwrap_or(0);
            copy_stream(&mut from, to, total, cancel, progress)
        }
        Origin::SevenZ {
            archive,
            member,
            size,
        } => {
            let mut reader =
                sevenz_rust::SevenZReader::open(archive, sevenz_rust::Password::empty())
                    .map_err(|e| io_err(&format!("open {}", archive.display()), e))?;
            let mut outcome: Option<Option<u64>> = None;
            let mut failure: Option<String> = None;
            let result = reader.for_each_entries(|entry, data| {
                if entry.name() != member.as_str() {
                    return Ok(true);
                }
                match copy_stream(data, to, *size, cancel, progress) {
                    Ok(n) => outcome = Some(n),
                    Err(e) => failure = Some(e),
                }
                Ok(false)
            });
            if let Some(e) = failure {
                return Err(e);
            }
            result.map_err(|e| io_err("unpack the .7z", e))?;
            outcome.ok_or_else(|| format!("{member} is not in {}", archive.display()))
        }
        Origin::Zip {
            archive, member, ..
        } => {
            let mut zip = sf_pack::zip::Zip::open(archive).map_err(|e| e.to_string())?;
            let entry = zip
                .members
                .iter()
                .find(|m| &m.name == member)
                .cloned()
                .ok_or_else(|| format!("{member} is not in {}", archive.display()))?;
            if entry.size > 1 << 30 {
                return Err(format!(
                    "{member} is {:.1} GiB: a .zip this large is not unpacked here - put the pack \
                     in a .7z, or pick the bare .ofpak",
                    entry.size as f64 / f64::from(1u32 << 30)
                ));
            }
            let bytes = zip.read(&entry).map_err(|e| e.to_string())?;
            copy_stream(
                &mut bytes.as_slice(),
                to,
                bytes.len() as u64,
                cancel,
                progress,
            )
        }
    }
}

// ---- the stamps of an install -------------------------------------------------------------

/// `--pack-info`: the stamp of each pack of an install, as the `pack-info.json` to put into the
/// pack's upload (`textures_hd.pack-info.json`, ...). Reads the install's setup manifest.
pub fn pack_info(location: &Path) -> Vec<(Kind, String)> {
    let manifest = crate::manifest::Manifest::load(location);
    Kind::ALL
        .into_iter()
        .filter_map(|kind| {
            let mut stamp = stamp_from_manifest(&manifest, kind)?;
            // The textures record is the whole stage's (install textures and the HD set); its tool
            // is the converter's tag either way.
            if kind == Kind::TexturesHd && stamp.tool.is_empty() {
                stamp.tool = kind.shipped_tool();
            }
            Some((kind, stamp.to_json(kind)))
        })
        .collect()
}

#[cfg(test)]
#[allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]
pub(crate) mod tests {
    use super::*;
    use sf_pack::StreamInput;

    pub(crate) fn scratch(name: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("openforce-packs-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn ktx2() -> Vec<u8> {
        let mut b = vec![
            0xAB, b'K', b'T', b'X', b' ', b'2', b'0', 0xBB, 0x0D, 0x0A, 0x1A, 0x0A,
        ];
        b.extend_from_slice(&[0; 40]);
        b.extend_from_slice(b"KTXwriter\0OpenForce sfkit assets.convert\0");
        b
    }

    fn ofm() -> Vec<u8> {
        let mut b = b"OFM1".to_vec();
        b.extend_from_slice(&1u16.to_le_bytes());
        b.extend_from_slice(&0u16.to_le_bytes());
        b.extend_from_slice(&[0; 32]);
        b
    }

    fn glb() -> Vec<u8> {
        format!(
            "glTF....JSON{{\"asset\":{{\"extras\":{{\"sf_schema\":\"{}\"}}}}}}",
            sf_assets::gltf::HD_SCHEMA
        )
        .into_bytes()
    }

    /// The files of a pack, as a scratch install's own folder would hold them.
    fn files(kind: Kind) -> Vec<(String, Vec<u8>)> {
        let f = kind.folder();
        match kind {
            Kind::TexturesHd => (0..4)
                .map(|i| (format!("{f}/tex{i}.ktx2"), ktx2()))
                .collect(),
            Kind::ModelsHd | Kind::ModelsHdExtreme => (0..4)
                .flat_map(|i| {
                    [
                        (format!("{f}/m{i}.ofm"), ofm()),
                        (format!("{f}/m{i}.glb"), glb()),
                    ]
                })
                .collect(),
            Kind::Faces => {
                let mut out = Vec::new();
                for i in 0..3 {
                    out.push((
                        format!("{f}/rigs/r{i}.facerig"),
                        format!(
                            "{{\"version\": {}, \"mesh\": \"m\"}}",
                            sf_face::rig::RIG_VERSION
                        )
                        .into_bytes(),
                    ));
                    let mut lip = sf_face::track::MAGIC.to_vec();
                    lip.extend_from_slice(&[3, 0]);
                    out.push((format!("{f}/lipsync/l{i}.lip"), lip));
                }
                out
            }
        }
    }

    /// An `.ofpak` built the way the setup's pack stage builds one.
    pub(crate) fn build_ofpak(dir: &Path, kind: Kind, extra: &[(String, Vec<u8>)]) -> PathBuf {
        let src = dir.join(format!("src-{}", kind.folder()));
        let mut inputs = Vec::new();
        for (name, bytes) in files(kind).into_iter().chain(extra.iter().cloned()) {
            let path = src.join(&name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, bytes).unwrap();
            inputs.push(StreamInput::new(name, path));
        }
        let out = dir.join(kind.file());
        sf_pack::pack_files(&out, inputs, &mut |_| true).unwrap();
        out
    }

    pub(crate) fn seven_z(dir: &Path, name: &str, members: &[(&str, &[u8])]) -> PathBuf {
        let stage = dir.join(format!("stage-{name}"));
        std::fs::create_dir_all(&stage).unwrap();
        let out = dir.join(name);
        let mut writer = sevenz_rust::SevenZWriter::create(&out).unwrap();
        for (member, bytes) in members {
            let path = stage.join(member);
            std::fs::write(&path, bytes).unwrap();
            writer
                .push_archive_entry(
                    sevenz_rust::SevenZArchiveEntry::from_path(&path, (*member).to_string()),
                    Some(std::fs::File::open(&path).unwrap()),
                )
                .unwrap();
        }
        writer.finish().unwrap();
        out
    }

    fn stamp(kind: Kind, tool: &str) -> Vec<u8> {
        Stamp {
            tool: tool.to_string(),
            settings: "figure_segments 3".to_string(),
            setup_version: "0.1.5".to_string(),
        }
        .to_json(kind)
        .into_bytes()
    }

    #[test]
    fn a_bare_ofpak_is_recognised_by_its_entries_not_its_name() {
        let dir = scratch("bare");
        for kind in Kind::ALL {
            let pack = build_ofpak(&dir, kind, &[]);
            // Renamed: the name says nothing.
            let renamed = dir.join(format!("download-{}.ofpak", kind.folder().len()));
            std::fs::rename(&pack, &renamed).unwrap();
            let found = scan(&renamed).unwrap();
            assert_eq!(found.packs.len(), 1, "{kind:?}: {:?}", found.problems);
            assert_eq!(found.packs[0].kind, kind);
            assert_eq!(
                judge(kind, found.packs[0].stamp.as_ref()),
                Verdict::Unstamped
            );
        }
        // An .ofpak that is none of the three (a mod) finds nothing.
        let other = dir.join("mod.ofpak");
        let f = dir.join("m.txt");
        std::fs::write(&f, b"x").unwrap();
        sf_pack::pack_files(
            &other,
            vec![StreamInput::new("script/a.lua", f)],
            &mut |_| true,
        )
        .unwrap();
        assert!(scan(&other).unwrap().packs.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_seven_z_with_the_three_packs_is_recognised_by_member_names() {
        let dir = scratch("seven");
        let tex = std::fs::read(build_ofpak(&dir, Kind::TexturesHd, &[])).unwrap();
        let mdl = std::fs::read(build_ofpak(&dir, Kind::ModelsHd, &[])).unwrap();
        let archive = seven_z(
            &dir,
            "OpenForce-download.7z",
            &[
                ("pack-info.json", &stamp(Kind::ModelsHd, "sf-meshhd 10")),
                ("textures_hd.ofpak", &tex),
                ("models_hd.ofpak", &mdl),
            ],
        );
        let found = scan(&archive).unwrap();
        let kinds: Vec<Kind> = found.packs.iter().map(|p| p.kind).collect();
        assert!(kinds.contains(&Kind::TexturesHd) && kinds.contains(&Kind::ModelsHd));
        assert!(!kinds.contains(&Kind::Faces));
        // The stamp that came first in the archive is read without unpacking the packs.
        let models = pick(&found, Kind::ModelsHd).unwrap();
        assert_eq!(models.1, Verdict::Current);
        // The old High Res Textures .7z (images) is none of them.
        let old = seven_z(&dir, "old.7z", &[("grass.png", b"png")]);
        assert!(scan(&old).unwrap().packs.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The owner's tool (owner 2026-12-05): a pack is stamped beside it (`<pack>.pack-info.json`)
    /// and the setup reads that stamp back and judges the pack; an older one is refused with the
    /// words the owner chose.
    #[test]
    fn a_stamp_written_beside_a_pack_is_read_back_and_an_older_one_is_refused() {
        let dir = scratch("stamp-beside");
        let pack = build_ofpak(&dir, Kind::ModelsHd, &[]);
        let beside = write_stamp_beside(&pack, None).unwrap();
        assert_eq!(beside, stamp_beside(&pack, Kind::ModelsHd));
        assert!(beside.is_file(), "the stamp is written beside the pack");
        // Read back from beside the pack, it judges the pack current (this setup's tool).
        let found = scan(&pack).unwrap();
        let (written, verdict) = pick(&found, Kind::ModelsHd).unwrap();
        assert_eq!(verdict, Verdict::Current, "{verdict:?}");
        assert!(written.stamp.is_some());
        // An older tool beside the pack is refused in the owner's words.
        let older = Stamp {
            tool: "sf-meshhd 9".to_string(),
            ..Stamp::default()
        };
        std::fs::write(
            stamp_beside(&pack, Kind::ModelsHd),
            older.to_json(Kind::ModelsHd),
        )
        .unwrap();
        let found = scan(&pack).unwrap();
        let (_, verdict) = pick(&found, Kind::ModelsHd).unwrap();
        assert!(
            verdict
                .refusal()
                .is_some_and(|t| t.contains("older than this setup")
                    && t.contains("get the newer pack, or build from your game files")),
            "{verdict:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_stamp_is_refused_in_words_and_a_newer_one_too() {
        let older = Stamp {
            tool: "sf-meshhd 9".to_string(),
            ..Stamp::default()
        };
        let verdict = judge(Kind::ModelsHd, Some(&older));
        assert!(
            verdict
                .refusal()
                .is_some_and(|t| t.contains("older than this setup")
                    && t.contains("get the newer pack, or build from your game files")),
            "{verdict:?}"
        );
        let newer = Stamp {
            tool: "sf-meshhd 11".to_string(),
            ..Stamp::default()
        };
        assert!(matches!(
            judge(Kind::ModelsHd, Some(&newer)),
            Verdict::Newer(_)
        ));
        let current = Stamp {
            tool: sf_meshhd::TOOL_VERSION.to_string(),
            ..Stamp::default()
        };
        assert_eq!(judge(Kind::ModelsHd, Some(&current)), Verdict::Current);
        // The textures: the previous converter is not current for an HD set (its terrain levels).
        let prev = Stamp {
            tool: sf_assets::curated_textures::CONVERTER_TOOL_PREVIOUS.to_string(),
            ..Stamp::default()
        };
        assert!(matches!(
            judge(Kind::TexturesHd, Some(&prev)),
            Verdict::Older(_)
        ));
        // The faces' tag carries two numbers.
        let faces_old = Stamp {
            tool: "faceinsert/20.3".to_string(),
            ..Stamp::default()
        };
        assert!(matches!(
            judge(Kind::Faces, Some(&faces_old)),
            Verdict::Older(_)
        ));
        let faces_now = Stamp {
            tool: sf_facefit::pipeline::tool_tag(),
            ..Stamp::default()
        };
        assert_eq!(judge(Kind::Faces, Some(&faces_now)), Verdict::Current);
        // A stamp of another converter is not mistaken for a version.
        let foreign = Stamp {
            tool: "something else 99".to_string(),
            ..Stamp::default()
        };
        assert!(judge(Kind::Faces, Some(&foreign)).refusal().is_some());
    }

    #[test]
    fn an_hd_pack_built_by_the_old_ground_plan_is_recognised_by_its_stamp_or_its_stems() {
        let set = |names: &[&str]| -> std::collections::HashSet<String> {
            names.iter().map(|n| n.to_string()).collect()
        };
        let drives = ["landscape_island_005_grass", "landscape_island_008_rock"];
        // The record's source plan below the current one, with grounds in the set: old.
        let record = serde_json::json!({"version": 1, "source_plan": 1, "entries": {}});
        let old_set = set(&[
            "landscape_island_005_grass_l8",
            "landscape_island_008_rock_l8",
            "sword_01",
        ]);
        let plan = old_ground_plan(&old_set, Some(&record), drives);
        assert!(plan.stale, "{plan:?}");
        assert!(plan.stale_by_stamp);
        assert!(plan
            .from_levels
            .contains(&"landscape_island_005_grass".to_string()));
        assert!(plan.line().is_some_and(|l| l.contains("thumbnails")));
        // The same grounds with their own copies and a record of this plan: current.
        let current = serde_json::json!({
            "version": 1,
            "source_plan": sf_assets::curated_textures::SOURCE_PLAN,
            "entries": {}
        });
        let current_set = set(&[
            "landscape_island_005_grass",
            "landscape_island_005_grass_l8",
            "landscape_island_008_rock",
            "sword_01",
        ]);
        let plan = old_ground_plan(&current_set, Some(&current), drives);
        assert!(!plan.stale_by_stamp && !plan.stale, "{plan:?}");
        assert_eq!(plan.plan, Some(sf_assets::curated_textures::SOURCE_PLAN));
        assert!(plan.line().is_none());
        // A record of the old plan whose stems look current is still judged old: the stamp is what
        // a pack built by the old converter says about itself.
        let plan = old_ground_plan(&current_set, Some(&record), drives);
        assert!(plan.stale, "{plan:?}");
        assert!(plan.stale_by_stamp);
        // No usable record: the stems decide. A ground served only from a level while the install
        // ships its `.dds` is old; one that has its own copy is current; a ground the install
        // ships no `.dds` for is never named.
        let level_names = [
            "landscape_island_005_grass_l8",
            "landscape_island_008_rock",
            "landscape_island_011_moss_l3",
        ];
        let plan = old_ground_plan(
            &set(&level_names),
            None,
            drives.iter().copied().chain(["landscape_island_011_moss"]),
        );
        assert!(plan.stale, "{plan:?}");
        assert!(!plan.stale_by_stamp);
        assert_eq!(plan.plan, None);
        assert_eq!(
            plan.from_levels,
            vec![
                "landscape_island_005_grass".to_string(),
                "landscape_island_011_moss".to_string()
            ]
        );
        assert!(plan.grounds >= 3);
        // A set whose every ground has its own copy: nothing to do, and no grounds at all is
        // nothing to do either (an install with the HD models but no textures).
        let done = old_ground_plan(
            &set(&[
                "landscape_island_005_grass",
                "landscape_island_005_grass_l8",
                "sword_01",
            ]),
            None,
            drives,
        );
        assert!(!done.stale && done.line().is_none(), "{done:?}");
        let empty = old_ground_plan(&set(&[]), Some(&record), drives);
        assert!(!empty.stale, "{empty:?}");
    }

    #[test]
    fn the_plan_field_of_a_record_written_before_it_existed_reads_as_the_old_one() {
        let before = serde_json::json!({"version": 1, "entries": {"hd:a": {"tool": "texfmt-8"}}});
        assert_eq!(sf_assets::curated_textures::source_plan_of(&before), 0);
        let after = serde_json::json!({"version": 1, "source_plan": 2, "entries": {}});
        assert_eq!(sf_assets::curated_textures::source_plan_of(&after), 2);
    }

    #[test]
    fn a_stamp_inside_the_ofpak_or_beside_it_is_read() {
        let dir = scratch("stamps");
        let inside = build_ofpak(
            &dir,
            Kind::ModelsHd,
            &[(
                format!("models_hd/{STAMP_NAME}"),
                stamp(Kind::ModelsHd, "sf-meshhd 9"),
            )],
        );
        let found = scan(&inside).unwrap();
        let (_, verdict) = pick(&found, Kind::ModelsHd).unwrap();
        assert!(matches!(verdict, Verdict::Older(_)), "{verdict:?}");
        // Beside it, in a folder.
        let beside_dir = dir.join("beside");
        std::fs::create_dir_all(&beside_dir).unwrap();
        let pack = build_ofpak(&dir, Kind::Faces, &[]);
        std::fs::rename(&pack, beside_dir.join("faces.ofpak")).unwrap();
        std::fs::write(
            beside_dir.join("faces.pack-info.json"),
            stamp(Kind::Faces, &sf_facefit::pipeline::tool_tag()),
        )
        .unwrap();
        let found = scan(&beside_dir).unwrap();
        assert_eq!(pick(&found, Kind::Faces).unwrap().1, Verdict::Current);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_pack_whose_files_are_not_this_setups_formats_is_set_aside() {
        let dir = scratch("probe");
        // A models pack whose meshes carry another schema.
        let src = dir.join("src");
        std::fs::create_dir_all(src.join("models_hd")).unwrap();
        let mut inputs = Vec::new();
        for (name, bytes) in [
            ("models_hd/a.ofm", ofm()),
            (
                "models_hd/a.glb",
                b"glTF....JSON{\"sf_schema\":\"openforce.hdmesh.v9\"}".to_vec(),
            ),
        ] {
            let path = src.join(name);
            std::fs::write(&path, bytes).unwrap();
            inputs.push(StreamInput::new(name.to_string(), path));
        }
        let out = dir.join("models_hd.ofpak");
        sf_pack::pack_files(&out, inputs, &mut |_| true).unwrap();
        let found = scan(&out).unwrap();
        assert!(found.packs.is_empty());
        assert!(
            found.problems[0].contains("another model schema"),
            "{:?}",
            found.problems
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn placing_puts_the_ofpak_in_as_it_is_from_a_7z_and_from_a_file() {
        let dir = scratch("place");
        let bytes = std::fs::read(build_ofpak(&dir, Kind::ModelsHd, &[])).unwrap();
        let archive = seven_z(&dir, "m.7z", &[("models_hd.ofpak", &bytes)]);
        let found = scan(&archive).unwrap();
        let pack = &found.packs[0];
        let install = dir.join("install");
        let seen = std::sync::Mutex::new(0usize);
        let cancel = AtomicBool::new(false);
        let placed = match place(pack, &install, &cancel, &|_, _| {
            *seen.lock().unwrap() += 1;
        })
        .unwrap()
        {
            Outcome::Placed(p) => p,
            Outcome::Stopped => panic!("not stopped"),
        };
        assert_eq!(placed.path, install.join("models_hd.ofpak"));
        assert_eq!(
            std::fs::read(&placed.path).unwrap(),
            bytes,
            "placed as it is"
        );
        assert_eq!(placed.entries, 8);
        assert_eq!(placed.tool, sf_meshhd::TOOL_VERSION);
        assert!(*seen.lock().unwrap() > 0);
        assert!(!install.join("models_hd.ofpak.part").exists());
        // From the bare file, over the existing pack.
        let file_pack = Pack {
            kind: Kind::ModelsHd,
            origin: Origin::File(dir.join("models_hd.ofpak")),
            stamp: None,
        };
        assert!(matches!(
            place(&file_pack, &install, &cancel, &|_, _| {}).unwrap(),
            Outcome::Placed(_)
        ));
        // A stop leaves nothing behind and the old pack standing.
        cancel.store(true, Ordering::Relaxed);
        assert!(matches!(
            place(&file_pack, &install, &cancel, &|_, _| {}).unwrap(),
            Outcome::Stopped
        ));
        assert!(install.join("models_hd.ofpak").is_file());
        assert!(!install.join("models_hd.ofpak.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The owner's case (11-26): the packs were placed from `.7z` files, then the archives were
    /// deleted. The placed pack is kept when the setup's record of its stage names that archive;
    /// without the record, without the placed file, or with a placed file that no longer verifies,
    /// nothing is kept.
    #[test]
    fn a_pack_placed_from_a_deleted_archive_is_kept_when_the_record_names_it() {
        let dir = scratch("kept");
        let bytes = std::fs::read(build_ofpak(&dir, Kind::ModelsHd, &[])).unwrap();
        let archive = seven_z(&dir, "m.7z", &[("models_hd.ofpak", &bytes)]);
        let install = dir.join("install");
        let found = scan(&archive).unwrap();
        let cancel = AtomicBool::new(false);
        let Outcome::Placed(placed) =
            place(&found.packs[0], &install, &cancel, &|_, _| {}).unwrap()
        else {
            panic!("the pack was not placed")
        };
        let mut manifest = crate::manifest::Manifest::default();
        manifest.record(
            &install,
            Kind::ModelsHd.stage_key(),
            &placed.tool,
            &placed.settings,
            &placed.sources,
            Vec::new(),
        );
        std::fs::remove_file(&archive).unwrap();
        let words = kept_from(&install, Kind::ModelsHd, &archive, &manifest).unwrap();
        assert!(words.contains("kept as placed"), "{words}");
        assert!(words.contains(&archive.display().to_string()), "{words}");
        // An archive the record does not name is not the placed pack's: refused.
        let other = dir.join("other.7z");
        let why = kept_from(&install, Kind::ModelsHd, &other, &manifest).unwrap_err();
        assert!(why.contains("was not placed from it"), "{why}");
        // No placed file in the install: refused.
        let empty = dir.join("empty");
        let why = kept_from(&empty, Kind::ModelsHd, &archive, &manifest).unwrap_err();
        assert!(why.contains("is not in the install"), "{why}");
        // No record at all for the stage: refused.
        let why = kept_from(&install, Kind::Faces, &archive, &manifest).unwrap_err();
        assert!(why.contains("no record"), "{why}");
        // A placed file that no longer reads as a pack: refused, and said so.
        std::fs::write(install.join("models_hd.ofpak"), b"not a pack").unwrap();
        let why = kept_from(&install, Kind::ModelsHd, &archive, &manifest).unwrap_err();
        assert!(why.contains("no longer verifies"), "{why}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_stale_pack_is_refused_before_and_after_unpacking() {
        let dir = scratch("stale");
        // Stamp beside the pack in the archive: refused without unpacking.
        let bytes = std::fs::read(build_ofpak(&dir, Kind::ModelsHd, &[])).unwrap();
        let archive = seven_z(
            &dir,
            "m.7z",
            &[
                ("pack-info.json", &stamp(Kind::ModelsHd, "sf-meshhd 8")),
                ("models_hd.ofpak", &bytes),
            ],
        );
        let found = scan(&archive).unwrap();
        let (pack, verdict) = pick(&found, Kind::ModelsHd).unwrap();
        assert!(matches!(verdict, Verdict::Older(_)));
        let install = dir.join("install");
        let cancel = AtomicBool::new(false);
        let err = place(pack, &install, &cancel, &|_, _| {}).err().unwrap();
        assert!(err.contains("older than this setup"), "{err}");
        assert!(!install.join("models_hd.ofpak").exists());
        // Stamp inside the .ofpak, the archive unstamped: found out after unpacking, nothing placed.
        let inside = build_ofpak(
            &dir,
            Kind::Faces,
            &[(
                format!("faces/{STAMP_NAME}"),
                stamp(Kind::Faces, "faceinsert/19.3"),
            )],
        );
        let bytes = std::fs::read(&inside).unwrap();
        let archive = seven_z(&dir, "f.7z", &[("faces.ofpak", &bytes)]);
        let found = scan(&archive).unwrap();
        let (pack, verdict) = pick(&found, Kind::Faces).unwrap();
        assert_eq!(verdict, Verdict::Unstamped);
        let err = place(pack, &install, &cancel, &|_, _| {}).err().unwrap();
        assert!(err.contains("older than this setup"), "{err}");
        assert!(!install.join("faces.ofpak").exists());
        assert!(!install.join("faces.ofpak.part").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_stamps_of_an_install_come_from_its_manifest() {
        let dir = scratch("info");
        let mut manifest = crate::manifest::Manifest {
            setup_version: "0.1.5".to_string(),
            ..Default::default()
        };
        manifest.record(
            &dir,
            "models_hd",
            "sf-meshhd 10",
            "building+nature+figure figure_segments 3",
            "",
            Vec::new(),
        );
        manifest.record(
            &dir,
            "faces",
            "faceinsert/21.3",
            "convert+insert speakers",
            "",
            Vec::new(),
        );
        manifest.save(&dir).unwrap();
        let info = pack_info(&dir);
        let kinds: Vec<Kind> = info.iter().map(|(k, _)| *k).collect();
        assert_eq!(kinds, [Kind::ModelsHd, Kind::Faces]);
        let parsed = Stamp::parse(info[0].1.as_bytes()).unwrap();
        assert_eq!(parsed.tool, "sf-meshhd 10");
        assert!(parsed.settings.contains("figure_segments 3"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The owner's real uploads (a `.7z` holding one `.ofpak`, no stamp): recognised by content,
    /// placed, and the placed file is the `.ofpak` of the install it came from. Reads
    /// `OPENFORCE_REAL_PACKS` (the install folder with `faces.7z`, `models_hd.7z`, `OpenForce.7z`
    /// and the `.ofpak` files); skips when it is not set.
    #[test]
    #[ignore = "heavy: reads the owner's real 7z uploads (about 0.7 GB, under a minute)"]
    fn the_owners_real_uploads_are_recognised_and_placed() {
        let Some(root) = std::env::var_os("OPENFORCE_REAL_PACKS").map(PathBuf::from) else {
            eprintln!("OPENFORCE_REAL_PACKS is not set: skipped");
            return;
        };
        let combined = scan(&root.join("OpenForce.7z")).unwrap();
        let kinds: Vec<Kind> = combined.packs.iter().map(|p| p.kind).collect();
        assert_eq!(kinds.len(), 3, "{kinds:?}");
        for kind in Kind::ALL {
            assert!(kinds.contains(&kind), "{kind:?}");
            assert_eq!(pick(&combined, kind).unwrap().1, Verdict::Unstamped);
        }
        let dir = scratch("real");
        let cancel = AtomicBool::new(false);
        for (archive, kind) in [("faces.7z", Kind::Faces), ("models_hd.7z", Kind::ModelsHd)] {
            let found = scan(&root.join(archive)).unwrap();
            let (pack, verdict) = pick(&found, kind).unwrap();
            assert_eq!(verdict, Verdict::Unstamped);
            let install = dir.join("install");
            let placed = match place(pack, &install, &cancel, &|_, _| {}).unwrap() {
                Outcome::Placed(p) => p,
                Outcome::Stopped => panic!("not stopped"),
            };
            let original = root.join(kind.file());
            assert_eq!(
                std::fs::metadata(&placed.path).unwrap().len(),
                std::fs::metadata(&original).unwrap().len(),
                "{archive}: the placed pack is the install's pack"
            );
            let a = Archive::open(&placed.path).unwrap();
            let b = Archive::open(&original).unwrap();
            assert_eq!(a.entries().len(), b.entries().len());
            eprintln!(
                "{archive}: {} entries placed, tool recorded {}",
                placed.entries, placed.tool
            );
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
    #[test]
    fn version_numbers_are_read_from_the_tags() {
        assert_eq!(version_of("texfmt-7 bc7-basic", "texfmt-"), Some(vec![7]));
        assert_eq!(version_of("sf-meshhd 10", "sf-meshhd"), Some(vec![10]));
        assert_eq!(
            version_of("faceinsert/21.3", "faceinsert/"),
            Some(vec![21, 3])
        );
        assert_eq!(version_of("other 3", "sf-meshhd"), None);
    }
}
