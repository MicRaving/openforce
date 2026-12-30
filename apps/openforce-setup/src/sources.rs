// SPDX-License-Identifier: GPL-3.0-or-later
//! The asset source matrix: one row per asset (Textures, HD models, Faces, Videos, Audio), one
//! source chosen per row (Download | 7z | Workshop | Convert | Copy).
//!
//! This is the window's model and nothing else: plain data, no egui. It decides which sources a
//! row may have (and the words for why not), which controls a choice reveals, what the Workshop
//! rows still miss, how the choices become the run's [`Plan`] (and back, for the command line),
//! and how they persist in `openforce-setup.json`. The panels only read it.
//!
//! | source | what the run does |
//! |---|---|
//! | Download | the asset pack hosted on Nexus Mods (`hdassets`); a published URL is required |
//! | 7z | a local archive (or its folder / a `.pak` / `.zip`) the player picked |
//! | Workshop | the Steam Workshop item(s) found in the player's libraries |
//! | Convert | convert from the original game's files (the default) |
//! | Copy | take the original game's files as they are (no conversion) |

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::hdassets;
use crate::job::{Plan, Upscale};

/// The Workshop items of the HD textures: both are needed (Part 1 and Part 2).
pub const TEXTURES_PART1: &str = "2687895448";
pub const TEXTURES_PART2: &str = "2686959980";

/// One row of the matrix.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Asset {
    Textures,
    Models,
    Faces,
    Videos,
    Audio,
}

impl Asset {
    pub const ALL: [Asset; 5] = [
        Asset::Textures,
        Asset::Models,
        Asset::Faces,
        Asset::Videos,
        Asset::Audio,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Asset::Textures => "Textures",
            Asset::Models => "HD models",
            Asset::Faces => "Faces",
            Asset::Videos => "Videos",
            Asset::Audio => "Audio",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Asset::Textures => "textures",
            Asset::Models => "models",
            Asset::Faces => "faces",
            Asset::Videos => "videos",
            Asset::Audio => "audio",
        }
    }

    fn parse(text: &str) -> Option<Asset> {
        Asset::ALL.into_iter().find(|a| a.key() == text)
    }
}

/// Where a row's asset comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    Download,
    SevenZ,
    Workshop,
    Convert,
    Copy,
}

impl Source {
    pub const ALL: [Source; 5] = [
        Source::Download,
        Source::SevenZ,
        Source::Workshop,
        Source::Convert,
        Source::Copy,
    ];

    pub fn label(self) -> &'static str {
        match self {
            Source::Download => "Download",
            Source::SevenZ => "7z",
            Source::Workshop => "Workshop",
            Source::Convert => "Convert",
            Source::Copy => "Copy",
        }
    }

    pub fn key(self) -> &'static str {
        match self {
            Source::Download => "download",
            Source::SevenZ => "7z",
            Source::Workshop => "workshop",
            Source::Convert => "convert",
            Source::Copy => "copy",
        }
    }

    fn parse(text: &str) -> Option<Source> {
        Source::ALL.into_iter().find(|s| s.key() == text)
    }
}

/// What the Workshop scan found on this machine (folders to hand to the run).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Found {
    pub textures_part1: Option<PathBuf>,
    pub textures_part2: Option<PathBuf>,
    pub models: Option<PathBuf>,
    pub soundtrack: Option<PathBuf>,
    /// The Steam Workshop items of the OpenForce packs and how far Steam is with each
    /// (MOD-WS-6); a row that is not in here has no published item.
    pub steam: BTreeMap<Asset, Vec<crate::steampacks::Item>>,
    /// The OpenForce packs (Nexus mod 100) recognised in the rows' files, by content.
    pub packs: BTreeMap<Asset, crate::packs::Pack>,
    /// Why a row's file was refused (an older pack, a pack that does not probe).
    pub refused: BTreeMap<Asset, String>,
    /// A row whose archive is gone, but whose pack the install already holds from it: kept as it
    /// is (the words say so). Nothing is placed or converted for the row.
    pub kept: BTreeMap<Asset, String>,
    /// The Extreme figure pack (ASSETS-03-18) one of the files holds, when the Models row is on a
    /// pack.
    pub extreme: Option<crate::packs::Pack>,
    /// The install already holds `models_hd.ofpak`.
    pub base_models_installed: bool,
    /// The install already holds `models_hd_extreme.ofpak`.
    pub extreme_installed: bool,
}

/// Why the "High-detail figures" box cannot be ticked.
pub const FIGURES_FROM_PACK: &str =
    "The HD model pack holds 3-segment figures: choose Build from my game files for the 4-segment \
     ones, or add the Extreme figure pack.";
pub const FIGURES_SKIPPED: &str =
    "No HD models are installed: choose Build from my game files for 4-segment figures.";
pub const FIGURES_INSTALLED: &str = "The Extreme figure pack is already installed.";

/// The state of the "High-detail figures" box.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FigureBox {
    pub enabled: bool,
    pub ticked: bool,
    /// One line under a disabled box: why, and what to choose instead.
    pub reason: Option<&'static str>,
}

/// One Workshop item a row needs.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Part {
    pub name: String,
    pub id: String,
    pub found: bool,
    /// What the player is told while an OpenForce item is not ready.
    pub note: Option<&'static str>,
    /// Whether the item's page in Steam helps the player on.
    pub page: bool,
}

impl Part {
    /// An item of others, known by its folder alone.
    fn item(name: &str, id: &str, found: bool) -> Part {
        Part {
            name: name.to_string(),
            id: id.to_string(),
            found,
            note: None,
            page: !found && !id.is_empty(),
        }
    }
}

/// What a choice shows under its row.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Reveal {
    /// The upscale dropdown (with "Don't upscale").
    UpscaleChoice,
    /// A path field with a browse button (a local archive).
    ArchivePath,
    /// The Nexus page button, the watched Downloads folder, the path of what was found.
    DownloadRoute,
    /// The Steam items the row needs and which are missing.
    WorkshopParts,
    /// "Replaces only the soundtrack".
    SoundtrackOnly,
}

/// How a row's archive path is used by the run.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Route {
    /// The Nexus `.7z` of finished HD images (or the folder it holds): `Plan::hd_textures`.
    HdImages,
    /// A texture pack (a `.pak`, a `.zip`, a Workshop folder): `Plan::texture_pack`.
    Pack,
}

/// The sources' choices, the upscale pick and the paths of picked archives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Selection {
    pub textures: Source,
    pub models: Source,
    pub faces: Source,
    pub videos: Source,
    pub audio: Source,
    /// Textures = Convert: the upscale (`None`: "Don't upscale").
    pub upscale: Option<Upscale>,
    /// Use the CPU filter when Real-ESRGAN cannot run (`--allow-cpu-upscale`; the window's
    /// checkbox, with its warning).
    pub allow_cpu_upscale: bool,
    /// Remove the old `patches/hrt-x2*.ofpak` once the combined HD pack holds their pictures
    /// (the window's checkbox; never remembered).
    pub remove_hrt_patches: bool,
    pub figure_high: bool,
    /// The file that holds the Extreme figure pack, when it did not come with the Models row's.
    pub extreme_archive: String,
    /// The file or folder a 7z / Download row works from.
    pub archive: BTreeMap<Asset, String>,
}

impl Default for Selection {
    fn default() -> Self {
        // Owner 2026-12-05 (lead follow-up): a part with a published pack starts on its
        // ready-made pack. Videos have no pack and stay on Build. A pack row with no file yet
        // blocks Install until the pack is got, the row is built, or the player skips it.
        Selection {
            textures: Source::Download,
            models: Source::Download,
            faces: Source::Download,
            videos: Source::Convert,
            audio: Source::Workshop,
            ..Selection::build_default()
        }
    }
}

impl Selection {
    /// Every row built from the game's files. The command line's base (its explicit flags set the
    /// row sources) and the safe fallback for a stored choice a row cannot have any more.
    pub fn build_default() -> Selection {
        Selection {
            textures: Source::Convert,
            models: Source::Convert,
            faces: Source::Convert,
            videos: Source::Convert,
            audio: Source::Convert,
            upscale: Some(Upscale::X2),
            allow_cpu_upscale: false,
            remove_hrt_patches: false,
            figure_high: false,
            extreme_archive: String::new(),
            archive: BTreeMap::new(),
        }
    }

    /// Whether a row takes its part from a ready-made pack (a download, a local pack or a
    /// Workshop item) rather than building it.
    pub fn on_pack(&self, asset: Asset) -> bool {
        matches!(
            self.source(asset),
            Source::Download | Source::SevenZ | Source::Workshop
        )
    }
}

/// Why a source cannot be had for a row (`None`: it can, with what the row holds).
///
/// A Download is available when its pack has a published URL, or when a file is already set
/// (a download that was found, or a path from the command line).
pub fn why_not(asset: Asset, source: Source, has_file: bool) -> Option<&'static str> {
    match source {
        Source::Convert | Source::Copy => None,
        Source::Download => {
            if has_file || hdassets::pack_url(asset).is_some() {
                None
            } else {
                Some("not published yet")
            }
        }
        Source::SevenZ => match asset {
            Asset::Textures | Asset::Models | Asset::Faces | Asset::Audio => None,
            Asset::Videos => {
                Some("the videos are converted from the original: there is no video archive")
            }
        },
        Source::Workshop => match asset {
            Asset::Textures | Asset::Models | Asset::Audio => None,
            _ if !crate::steampacks::items(asset).is_empty() => None,
            Asset::Faces => Some("no Steam Workshop item carries faces"),
            Asset::Videos => Some("no Steam Workshop item carries videos"),
        },
    }
}

/// The Workshop items a row needs, found or not.
pub fn workshop_parts(asset: Asset, found: &Found) -> Vec<Part> {
    // The OpenForce pack's own items take the row once they are published.
    if let Some(items) = found.steam.get(&asset) {
        let single = items.len() == 1;
        return items
            .iter()
            .enumerate()
            .map(|(at, item)| Part {
                name: if single {
                    "OpenForce pack".to_string()
                } else {
                    format!("Part {} of {}", at + 1, items.len())
                },
                id: item.id.clone(),
                found: item.note().is_none(),
                note: item.note(),
                page: item.page_helps(),
            })
            .collect();
    }
    match asset {
        Asset::Textures => vec![
            Part::item("Part 1", TEXTURES_PART1, found.textures_part1.is_some()),
            Part::item("Part 2", TEXTURES_PART2, found.textures_part2.is_some()),
        ],
        Asset::Models => vec![Part::item("model pack", "", found.models.is_some())],
        Asset::Audio => vec![Part::item(
            "soundtrack",
            hdassets::WORKSHOP_ITEM,
            found.soundtrack.is_some(),
        )],
        Asset::Faces | Asset::Videos => Vec::new(),
    }
}

/// How an archive path is used for a texture row: a `.zip`/`.pak`, or a folder holding one, is a
/// pack; anything else (the `.7z`, a folder of images) is the finished HD images.
pub fn textures_route(path: &Path) -> Route {
    let pack_file = |p: &Path| {
        p.extension()
            .and_then(|e| e.to_str())
            .is_some_and(|e| e.eq_ignore_ascii_case("zip") || e.eq_ignore_ascii_case("pak"))
    };
    if path.is_dir() {
        let holds_pack = std::fs::read_dir(path)
            .map(|d| d.flatten().any(|e| pack_file(&e.path())))
            .unwrap_or(false);
        if holds_pack {
            Route::Pack
        } else {
            Route::HdImages
        }
    } else if pack_file(path) {
        Route::Pack
    } else {
        Route::HdImages
    }
}

impl Selection {
    pub fn source(&self, asset: Asset) -> Source {
        match asset {
            Asset::Textures => self.textures,
            Asset::Models => self.models,
            Asset::Faces => self.faces,
            Asset::Videos => self.videos,
            Asset::Audio => self.audio,
        }
    }

    fn slot(&mut self, asset: Asset) -> &mut Source {
        match asset {
            Asset::Textures => &mut self.textures,
            Asset::Models => &mut self.models,
            Asset::Faces => &mut self.faces,
            Asset::Videos => &mut self.videos,
            Asset::Audio => &mut self.audio,
        }
    }

    /// The path a 7z / Download row holds (empty when none).
    pub fn archive_of(&self, asset: Asset) -> &str {
        self.archive.get(&asset).map_or("", String::as_str)
    }

    /// Why `source` is not offered for `asset` now.
    pub fn disabled(&self, asset: Asset, source: Source) -> Option<&'static str> {
        why_not(asset, source, !self.archive_of(asset).trim().is_empty())
    }

    /// Choose a source; a source the row cannot have is refused with its reason.
    pub fn set(&mut self, asset: Asset, source: Source) -> Result<(), &'static str> {
        if let Some(reason) = self.disabled(asset, source) {
            return Err(reason);
        }
        *self.slot(asset) = source;
        Ok(())
    }

    /// The controls the row's choice shows under it.
    pub fn reveals(&self, asset: Asset) -> Vec<Reveal> {
        let source = self.source(asset);
        let mut out = Vec::new();
        match (asset, source) {
            (Asset::Textures, Source::Convert) => out.push(Reveal::UpscaleChoice),
            (_, Source::SevenZ) => out.push(Reveal::ArchivePath),
            (_, Source::Download) => out.push(Reveal::DownloadRoute),
            (_, Source::Workshop) => out.push(Reveal::WorkshopParts),
            _ => {}
        }
        if asset == Asset::Audio && matches!(source, Source::Download | Source::Workshop) {
            out.push(Reveal::SoundtrackOnly);
        }
        out
    }

    /// The Workshop items the row's choice still misses (empty: nothing is missing, or the row
    /// is not on Workshop).
    pub fn missing(&self, asset: Asset, found: &Found) -> Vec<Part> {
        if self.source(asset) != Source::Workshop {
            return Vec::new();
        }
        workshop_parts(asset, found)
            .into_iter()
            .filter(|p| !p.found)
            .collect()
    }

    /// What stops a run now: a Workshop item that is missing, a path that was not picked.
    pub fn blockers(&self, found: &Found) -> Vec<String> {
        let mut out = Vec::new();
        for asset in Asset::ALL {
            match self.source(asset) {
                // The items are gone and the install holds the pack placed from them.
                Source::Workshop if found.kept.contains_key(&asset) => {}
                Source::Workshop => {
                    if let Some(why) = found.refused.get(&asset) {
                        out.push(format!("{}: {why}", asset.label()));
                    }
                    for part in self.missing(asset, found) {
                        if let Some(note) = part.note {
                            out.push(format!(
                                "{}: {} ({}): {note}",
                                asset.label(),
                                part.name,
                                part.id
                            ));
                            continue;
                        }
                        out.push(format!(
                            "{}: the Workshop {}{} is not in your Steam libraries",
                            asset.label(),
                            part.name,
                            if part.id.is_empty() {
                                String::new()
                            } else {
                                format!(" ({})", part.id)
                            }
                        ));
                    }
                }
                Source::SevenZ | Source::Download => {
                    let path = self.archive_of(asset).trim();
                    if found.kept.contains_key(&asset)
                        || (asset == Asset::Models
                            && path.is_empty()
                            && self.adds_extreme_only(found))
                    {
                        // The placed pack is what the row keeps: nothing to read or to pick.
                    } else if let Some(why) = found.refused.get(&asset) {
                        out.push(format!("{}: {why}", asset.label()));
                    } else if path.is_empty() {
                        // A pack row with no file is not silently built (owner 2026-12-05): the
                        // player gets the pack, builds the row, or skips it.
                        out.push(format!(
                            "{}: Get the pack first, or choose Build from my game files",
                            asset.label()
                        ));
                    } else if asset == Asset::Faces && !found.packs.contains_key(&asset) {
                        out.push(format!(
                            "{}: {path} holds no OpenForce faces pack",
                            asset.label()
                        ));
                    }
                }
                Source::Convert | Source::Copy => {}
            }
        }
        out
    }

    /// The "High-detail figures" box: it converts at 4 segments when the models are built here,
    /// and adds the Extreme figure pack when they come from a pack and that pack is at hand.
    pub fn figure_box(&self, found: &Found) -> FigureBox {
        let off = |ticked: bool, reason: &'static str| FigureBox {
            enabled: false,
            ticked,
            reason: Some(reason),
        };
        let on = FigureBox {
            enabled: true,
            ticked: self.figure_high,
            reason: None,
        };
        match self.models {
            Source::Convert => on,
            Source::Copy => off(false, FIGURES_SKIPPED),
            _ if found.extreme.is_some() => on,
            _ if found.extreme_installed => off(true, FIGURES_INSTALLED),
            _ => off(false, FIGURES_FROM_PACK),
        }
    }

    /// Whether the run only adds the Extreme figures to the HD model pack the install holds: no
    /// file is needed for the Models row then.
    fn adds_extreme_only(&self, found: &Found) -> bool {
        self.figure_high && found.extreme.is_some() && found.base_models_installed
    }

    /// Write the choices into `plan` (the fields the matrix owns; the rest stay).
    pub fn apply_to(&self, plan: &mut Plan, found: &Found) {
        let path = |asset: Asset| {
            let text = self.archive_of(asset).trim();
            (!text.is_empty()).then(|| PathBuf::from(text))
        };
        plan.texture_pack = None;
        plan.texture_pack_2 = None;
        plan.hd_textures = None;
        plan.allow_cpu_upscale = self.allow_cpu_upscale;
        plan.remove_hrt_patches = self.remove_hrt_patches;
        plan.placed.clear();
        match self.textures {
            Source::Convert => {
                plan.textures = true;
                plan.upscale = self.upscale;
            }
            Source::Copy => {
                plan.textures = false;
                plan.upscale = None;
            }
            Source::Workshop if found.steam.contains_key(&Asset::Textures) => {
                // The OpenForce pack's items: placed as they are, or kept as placed.
                let pack = found.packs.get(&Asset::Textures);
                plan.textures = pack.is_some();
                plan.upscale = None;
                plan.placed.extend(pack.cloned());
            }
            Source::Workshop => {
                plan.textures = true;
                plan.upscale = None;
                plan.texture_pack = found.textures_part1.clone();
                plan.texture_pack_2 = found.textures_part2.clone();
            }
            // The archive is gone and its pack is placed already: the row keeps the install's pack
            // (no stage runs for it, as with Copy).
            Source::SevenZ | Source::Download if found.kept.contains_key(&Asset::Textures) => {
                plan.textures = false;
                plan.upscale = None;
            }
            Source::SevenZ | Source::Download => {
                plan.textures = true;
                plan.upscale = None;
                if let Some(pack) = found.packs.get(&Asset::Textures) {
                    // An OpenForce pack: placed as it is, nothing to convert.
                    plan.placed.push(pack.clone());
                } else if let Some(p) = path(Asset::Textures) {
                    match textures_route(&p) {
                        Route::HdImages => plan.hd_textures = Some(p),
                        Route::Pack => plan.texture_pack = Some(p),
                    }
                }
            }
        }
        plan.model_pack = None;
        plan.figure_segments = if self.figure_high && self.models == Source::Convert {
            sf_meshhd::FIGURE_SEGMENTS_HIGH
        } else {
            sf_meshhd::FIGURE_SEGMENTS_DEFAULT
        };
        match self.models {
            Source::Convert => plan.models = true,
            Source::Copy => plan.models = false,
            Source::Workshop if found.steam.contains_key(&Asset::Models) => {
                plan.models = false;
                plan.placed.extend(found.packs.get(&Asset::Models).cloned());
            }
            Source::Workshop => {
                plan.models = true;
                plan.model_pack = found.models.clone();
            }
            Source::SevenZ | Source::Download => {
                if found.kept.contains_key(&Asset::Models)
                    || (path(Asset::Models).is_none() && self.adds_extreme_only(found))
                {
                    plan.models = false;
                } else if let Some(pack) = found.packs.get(&Asset::Models) {
                    plan.models = false;
                    plan.placed.push(pack.clone());
                } else {
                    plan.models = true;
                    plan.model_pack = path(Asset::Models);
                }
            }
        }
        if self.on_pack(Asset::Models) && self.figure_high {
            if let Some(pack) = &found.extreme {
                plan.placed.push(pack.clone());
            }
        }
        plan.faces = self.faces == Source::Convert;
        if self.on_pack(Asset::Faces) {
            if let Some(pack) = found.packs.get(&Asset::Faces) {
                plan.placed.push(pack.clone());
            }
        }
        plan.videos = self.videos == Source::Convert;
        plan.music_pack = None;
        plan.soundtrack = None;
        match self.audio {
            Source::Convert => plan.audio = true,
            Source::Copy => plan.audio = false,
            Source::Workshop => {
                plan.audio = true;
                plan.soundtrack = found.soundtrack.clone();
            }
            Source::Download => {
                plan.audio = true;
                plan.soundtrack = path(Asset::Audio);
            }
            Source::SevenZ => {
                plan.audio = true;
                plan.music_pack = path(Asset::Audio);
            }
        }
    }

    /// The choices a command line's plan says (the CLI mapping): `--no-textures` is a Copy,
    /// `--hd-textures P` a 7z with that path, `--soundtrack D` a Download with that folder.
    pub fn from_plan(plan: &Plan) -> Selection {
        let mut sel = Selection {
            upscale: plan.upscale,
            allow_cpu_upscale: plan.allow_cpu_upscale,
            remove_hrt_patches: plan.remove_hrt_patches,
            figure_high: plan.figure_segments >= sf_meshhd::FIGURE_SEGMENTS_HIGH,
            ..Selection::build_default()
        };
        let mut put = |asset: Asset, source: Source, path: &Option<PathBuf>| {
            match asset {
                Asset::Textures => sel.textures = source,
                Asset::Models => sel.models = source,
                Asset::Faces => sel.faces = source,
                Asset::Videos => sel.videos = source,
                Asset::Audio => sel.audio = source,
            }
            if let Some(p) = path {
                sel.archive.insert(asset, p.display().to_string());
            }
        };
        if plan.texture_pack.is_some() {
            put(Asset::Textures, Source::SevenZ, &plan.texture_pack);
        } else if plan.hd_textures.is_some() {
            put(Asset::Textures, Source::SevenZ, &plan.hd_textures);
        } else if !plan.textures && plan.upscale.is_none() {
            put(Asset::Textures, Source::Copy, &None);
        }
        if plan.model_pack.is_some() {
            put(Asset::Models, Source::SevenZ, &plan.model_pack);
        } else if !plan.models {
            put(Asset::Models, Source::Copy, &None);
        }
        if !plan.faces {
            put(Asset::Faces, Source::Copy, &None);
        }
        if !plan.videos {
            put(Asset::Videos, Source::Copy, &None);
        }
        if plan.soundtrack.is_some() {
            put(Asset::Audio, Source::Download, &plan.soundtrack);
        } else if plan.music_pack.is_some() {
            put(Asset::Audio, Source::SevenZ, &plan.music_pack);
        } else if !plan.audio {
            put(Asset::Audio, Source::Copy, &None);
        }
        sel
    }

    // ---- persistence ---------------------------------------------------------------------

    /// The choices as the manifest's `choices` value.
    pub fn to_value(&self) -> serde_json::Value {
        let mut archive = serde_json::Map::new();
        for (asset, path) in &self.archive {
            if !path.trim().is_empty() {
                archive.insert(asset.key().to_string(), serde_json::json!(path));
            }
        }
        serde_json::json!({
            "version": 1,
            "textures": self.textures.key(),
            "models": self.models.key(),
            "faces": self.faces.key(),
            "videos": self.videos.key(),
            "audio": self.audio.key(),
            "upscale": self.upscale.map_or("none", Upscale::key),
            "cpu_upscale": self.allow_cpu_upscale,
            "figure_high": self.figure_high,
            "extreme_archive": self.extreme_archive,
            "archive": archive,
        })
    }

    /// The file's text (the value, pretty).
    pub fn to_json(&self) -> String {
        serde_json::to_string_pretty(&self.to_value()).unwrap_or_default()
    }

    /// Read the file's text.
    #[cfg(test)]
    pub fn from_json(text: &str) -> Option<Selection> {
        Selection::from_value(&serde_json::from_str(text).ok()?)
    }

    /// Read the stored choices. A row whose stored source is not allowed any more falls back to
    /// Convert; unknown keys are ignored.
    pub fn from_value(value: &serde_json::Value) -> Option<Selection> {
        value.as_object()?;
        let mut sel = Selection::default();
        if let Some(map) = value.get("archive").and_then(serde_json::Value::as_object) {
            for (key, path) in map {
                if let (Some(asset), Some(path)) = (Asset::parse(key), path.as_str()) {
                    sel.archive.insert(asset, path.to_string());
                }
            }
        }
        for asset in Asset::ALL {
            let stored = value
                .get(asset.key())
                .and_then(serde_json::Value::as_str)
                .and_then(Source::parse);
            if let Some(source) = stored {
                let _ = sel.set(asset, source);
            }
        }
        if let Some(text) = value.get("upscale").and_then(serde_json::Value::as_str) {
            sel.upscale = if text == "none" {
                None
            } else {
                Upscale::parse(text).or(sel.upscale)
            };
        }
        if let Some(on) = value
            .get("cpu_upscale")
            .and_then(serde_json::Value::as_bool)
        {
            sel.allow_cpu_upscale = on;
        }
        if let Some(on) = value
            .get("figure_high")
            .and_then(serde_json::Value::as_bool)
        {
            sel.figure_high = on;
        }
        if let Some(path) = value
            .get("extreme_archive")
            .and_then(serde_json::Value::as_str)
        {
            sel.extreme_archive = path.to_string();
        }
        Some(sel)
    }

    /// Load the choices the setup manifest (`<location>/openforce-setup.json`) holds under
    /// `choices` (`None`: absent or unreadable).
    pub fn load(location: &Path) -> Option<Selection> {
        let manifest = crate::manifest::Manifest::load(location);
        Selection::from_value(&manifest.choices)
    }

    /// Save the choices into the manifest's `choices` (only when the folder exists: a setup that
    /// has no install location yet writes nothing). The manifest's own records are kept, and a
    /// run's own save keeps these (`Manifest::choices` is one of its fields).
    pub fn save(&self, location: &Path) -> std::io::Result<()> {
        if !location.is_dir() {
            return Ok(());
        }
        let mut manifest = crate::manifest::Manifest::load(location);
        let value = self.to_value();
        if manifest.choices == value {
            return Ok(());
        }
        manifest.choices = value;
        manifest.save(location).map_err(std::io::Error::other)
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

    fn found_all() -> Found {
        Found {
            textures_part1: Some(PathBuf::from("w/2687895448")),
            textures_part2: Some(PathBuf::from("w/2686959980")),
            models: Some(PathBuf::from("w/models")),
            soundtrack: Some(PathBuf::from("w/3451871593")),
            ..Found::default()
        }
    }

    #[test]
    fn every_row_allows_convert_and_copy() {
        let sel = Selection::default();
        for asset in Asset::ALL {
            assert_eq!(sel.disabled(asset, Source::Convert), None);
            assert_eq!(sel.disabled(asset, Source::Copy), None);
        }
    }

    #[test]
    fn the_sources_a_row_cannot_have_are_disabled_with_a_reason() {
        let sel = Selection::default();
        // Videos have no archive and no Workshop item; faces have an archive but no Workshop item.
        assert!(sel.disabled(Asset::Videos, Source::SevenZ).is_some());
        assert!(sel.disabled(Asset::Videos, Source::Workshop).is_some());
        assert!(sel.disabled(Asset::Faces, Source::Workshop).is_some());
        for asset in [Asset::Textures, Asset::Models, Asset::Faces, Asset::Audio] {
            assert_eq!(sel.disabled(asset, Source::SevenZ), None);
        }
        for asset in [Asset::Textures, Asset::Models, Asset::Audio] {
            assert_eq!(sel.disabled(asset, Source::Workshop), None);
        }
        // The OpenForce packs (Nexus mod 100) are hosted: textures, models, faces. The rest is
        // "not published yet".
        for asset in [Asset::Textures, Asset::Models, Asset::Faces] {
            assert_eq!(sel.disabled(asset, Source::Download), None, "{asset:?}");
        }
        for asset in [Asset::Videos, Asset::Audio] {
            assert_eq!(
                sel.disabled(asset, Source::Download),
                Some("not published yet")
            );
        }
        // A refused choice changes nothing.
        let mut sel = Selection::default();
        assert!(sel.set(Asset::Faces, Source::Workshop).is_err());
        assert_eq!(sel.faces, Source::Download, "the default pack row stays");
        // A file that is already there makes a Download choosable (a path from the command line).
        sel.archive.insert(Asset::Audio, "D:/music".to_string());
        assert!(sel.set(Asset::Audio, Source::Download).is_ok());
    }

    /// MOD-WS-6: a row on the OpenForce items waits for each of them in words, and then places the
    /// pack; nothing is converted. A pack placed from items that are gone is kept.
    #[test]
    fn a_row_on_the_openforce_items_waits_for_steam_and_then_places_the_pack() {
        use crate::steampacks::{Item, State};
        let item = |id: &str, state: State| Item {
            id: id.to_string(),
            state,
        };
        let ready = |id: &str| {
            let dir = PathBuf::from("w").join(id);
            let version = "7".to_string();
            item(id, State::Ready { dir, version })
        };
        for (asset, kind) in [
            (Asset::Textures, crate::packs::Kind::TexturesHd),
            (Asset::Models, crate::packs::Kind::ModelsHd),
            (Asset::Faces, crate::packs::Kind::Faces),
        ] {
            let mut sel = Selection::build_default();
            *sel.slot(asset) = Source::Workshop;
            let mut found = Found::default();
            let states = vec![ready("11"), item("12", State::Loading { seen: 0 })];
            found.steam.insert(asset, states);
            let missing = sel.missing(asset, &found);
            assert_eq!(missing.len(), 1);
            assert_eq!(missing[0].name, "Part 2 of 2");
            assert!(!missing[0].page, "Steam is at it: nothing to press");
            let blockers = sel.blockers(&found);
            assert_eq!(blockers.len(), 1);
            assert!(blockers[0].contains("Steam is loading it"), "{blockers:?}");

            found.steam.insert(asset, vec![ready("11"), ready("12")]);
            let pack = crate::packs::Pack {
                kind,
                origin: crate::packs::Origin::Parts {
                    set: "1-00000000".to_string(),
                    files: vec![PathBuf::from("w/11/a.ofpak")],
                },
                stamp: None,
            };
            found.packs.insert(asset, pack.clone());
            assert!(sel.blockers(&found).is_empty());
            let mut plan = Plan::default();
            sel.apply_to(&mut plan, &found);
            assert_eq!(plan.placed, vec![pack], "{asset:?}");
            assert!(plan.texture_pack.is_none() && plan.model_pack.is_none());

            // A pack that was refused stops the run with its reason.
            found.packs.clear();
            found.refused.insert(asset, "older".to_string());
            assert!(sel.blockers(&found)[0].ends_with("older"));
            // The items are gone, the pack is kept.
            found.refused.clear();
            let gone = vec![item("11", State::NotSubscribed)];
            found.steam.insert(asset, gone);
            found.kept.insert(asset, "kept as placed".to_string());
            assert!(sel.blockers(&found).is_empty());
            sel.apply_to(&mut plan, &found);
            assert!(plan.placed.is_empty());
        }
    }

    #[test]
    fn a_choice_reveals_its_own_controls() {
        let mut sel = Selection::build_default();
        assert_eq!(sel.reveals(Asset::Textures), vec![Reveal::UpscaleChoice]);
        // The figure detail and the other upscale levels moved to the Advanced section, so a Build
        // row reveals nothing here.
        assert!(sel.reveals(Asset::Models).is_empty());
        // Videos are converted to H.264 only: Convert reveals nothing.
        assert!(sel.reveals(Asset::Videos).is_empty());
        assert!(sel.reveals(Asset::Faces).is_empty());
        assert!(sel.reveals(Asset::Audio).is_empty());
        sel.set(Asset::Textures, Source::Copy).unwrap();
        assert!(sel.reveals(Asset::Textures).is_empty());
        sel.set(Asset::Textures, Source::SevenZ).unwrap();
        assert_eq!(sel.reveals(Asset::Textures), vec![Reveal::ArchivePath]);
        sel.set(Asset::Textures, Source::Workshop).unwrap();
        assert_eq!(sel.reveals(Asset::Textures), vec![Reveal::WorkshopParts]);
        sel.set(Asset::Textures, Source::Download).unwrap();
        assert_eq!(sel.reveals(Asset::Textures), vec![Reveal::DownloadRoute]);
        // Audio from the Workshop says it replaces only the soundtrack.
        sel.set(Asset::Audio, Source::Workshop).unwrap();
        assert_eq!(
            sel.reveals(Asset::Audio),
            vec![Reveal::WorkshopParts, Reveal::SoundtrackOnly]
        );
        sel.set(Asset::Audio, Source::SevenZ).unwrap();
        assert_eq!(sel.reveals(Asset::Audio), vec![Reveal::ArchivePath]);
    }

    #[test]
    fn the_hd_textures_from_the_workshop_need_both_parts() {
        let mut sel = Selection::build_default();
        sel.set(Asset::Textures, Source::Workshop).unwrap();
        let mut found = found_all();
        assert!(sel.missing(Asset::Textures, &found).is_empty());
        assert!(sel.blockers(&found).is_empty());
        found.textures_part2 = None;
        let missing = sel.missing(Asset::Textures, &found);
        assert_eq!(missing.len(), 1);
        assert_eq!(missing[0].name, "Part 2");
        assert_eq!(missing[0].id, TEXTURES_PART2);
        let blockers = sel.blockers(&found);
        assert_eq!(blockers.len(), 1);
        assert!(blockers[0].contains(TEXTURES_PART2));
        found.textures_part1 = None;
        assert_eq!(sel.missing(Asset::Textures, &found).len(), 2);
        // A row not on the Workshop misses nothing.
        sel.set(Asset::Textures, Source::Convert).unwrap();
        assert!(sel.missing(Asset::Textures, &found).is_empty());
        assert!(sel.blockers(&found).is_empty());
    }

    /// The owner's case (11-26): the archives of the placed packs were deleted. A kept row blocks
    /// nothing and plans nothing for itself (no stage, no placement); a row whose archive is gone
    /// with no placed pack behind it still blocks the run.
    #[test]
    fn a_kept_pack_blocks_nothing_and_plans_nothing_and_a_refused_archive_still_blocks() {
        let mut sel = Selection::build_default();
        sel.set(Asset::Textures, Source::SevenZ).unwrap();
        sel.set(Asset::Models, Source::SevenZ).unwrap();
        sel.set(Asset::Faces, Source::SevenZ).unwrap();
        sel.archive
            .insert(Asset::Textures, "D:/dl/textures_hd.7z".to_string());
        sel.archive
            .insert(Asset::Models, "D:/dl/models_hd.7z".to_string());
        sel.archive
            .insert(Asset::Faces, "D:/dl/faces.7z".to_string());
        let mut found = Found::default();
        found.kept.insert(Asset::Textures, "kept".to_string());
        found.kept.insert(Asset::Models, "kept".to_string());
        found.kept.insert(Asset::Faces, "kept".to_string());
        assert!(
            sel.blockers(&found).is_empty(),
            "{:?}",
            sel.blockers(&found)
        );
        found.kept.remove(&Asset::Faces);
        found
            .refused
            .insert(Asset::Faces, "D:/dl/faces.7z: NotFound".to_string());
        let blockers = sel.blockers(&found);
        assert_eq!(blockers.len(), 1, "{blockers:?}");
        assert!(blockers[0].starts_with("Faces: "), "{blockers:?}");

        let mut plan = Plan::default();
        sel.apply_to(&mut plan, &found);
        assert!(!plan.textures && plan.upscale.is_none());
        assert!(plan.texture_pack.is_none() && plan.hd_textures.is_none());
        assert!(!plan.models && plan.model_pack.is_none());
        assert!(plan.placed.is_empty(), "nothing is placed again");
        assert!(!plan.stages().contains(&crate::job::StageId::Textures));
        assert!(!plan.stages().contains(&crate::job::StageId::Models));
    }

    #[test]
    fn a_seven_z_row_without_a_file_blocks_the_run() {
        let mut sel = Selection::build_default();
        sel.set(Asset::Models, Source::SevenZ).unwrap();
        assert_eq!(sel.blockers(&found_all()).len(), 1);
        sel.archive
            .insert(Asset::Models, "D:/packs/models.zip".to_string());
        assert!(sel.blockers(&found_all()).is_empty());
    }

    /// The UI default (owner 2026-12-05): a part with a published pack starts on its pack, a pack
    /// row with no file blocks Install (never a silent build), and the command line's base is all
    /// Build so its own flags read cleanly.
    #[test]
    fn the_default_choices_are_the_pack_rows_and_a_build_base() {
        let sel = Selection::default();
        assert_eq!(sel.textures, Source::Download);
        assert_eq!(sel.models, Source::Download);
        assert_eq!(sel.faces, Source::Download);
        assert_eq!(sel.audio, Source::Workshop);
        assert_eq!(sel.videos, Source::Convert, "videos have no pack");
        let blockers = sel.blockers(&Found::default());
        let wants_pack = blockers
            .iter()
            .filter(|b| b.contains("Get the pack first"))
            .count();
        assert_eq!(wants_pack, 3, "{blockers:?}");
        assert_eq!(
            blockers.len(),
            4,
            "the soundtrack Workshop item too: {blockers:?}"
        );
        assert_eq!(Selection::build_default().textures, Source::Convert);
    }

    #[test]
    fn the_choices_make_the_plan() {
        let mut sel = Selection::default();
        sel.set(Asset::Textures, Source::Workshop).unwrap();
        sel.set(Asset::Models, Source::Copy).unwrap();
        sel.set(Asset::Faces, Source::Copy).unwrap();
        sel.set(Asset::Videos, Source::Copy).unwrap();
        sel.set(Asset::Audio, Source::Workshop).unwrap();
        let mut plan = Plan::default();
        sel.apply_to(&mut plan, &found_all());
        assert!(plan.textures);
        assert_eq!(plan.upscale, None, "an HD pack replaces the upscale");
        assert_eq!(plan.texture_pack, Some(PathBuf::from("w/2687895448")));
        assert_eq!(plan.texture_pack_2, Some(PathBuf::from("w/2686959980")));
        assert!(!plan.models && !plan.faces && !plan.videos);
        assert_eq!(plan.soundtrack, Some(PathBuf::from("w/3451871593")));
        assert!(plan.audio);
        // The soundtrack takes the audio stage's place; the sounds still convert.
        assert!(plan.stages().contains(&crate::job::StageId::Soundtrack));

        // Convert with the upscale dropdown: "Don't upscale" and a level.
        let mut sel = Selection {
            upscale: None,
            ..Selection::build_default()
        };
        let mut plan = Plan::default();
        sel.apply_to(&mut plan, &Found::default());
        assert!(plan.textures && plan.upscale.is_none());
        sel.upscale = Some(Upscale::X4Halved);
        sel.figure_high = true;
        sel.apply_to(&mut plan, &Found::default());
        assert_eq!(plan.upscale, Some(Upscale::X4Halved));
        assert_eq!(plan.figure_segments, sf_meshhd::FIGURE_SEGMENTS_HIGH);

        // A copied row converts nothing.
        sel.set(Asset::Textures, Source::Copy).unwrap();
        sel.apply_to(&mut plan, &Found::default());
        assert!(!plan.textures && plan.upscale.is_none());
    }

    /// ASSETS-03-18 (owner 2026-12-07): the "High-detail figures" box is disabled with a reason
    /// while the HD models come from a pack, unless the Extreme figure pack is at hand; ticked, it
    /// places that pack beside the models'.
    #[test]
    fn the_figure_box_follows_where_the_hd_models_come_from() {
        let extreme = crate::packs::Pack {
            kind: crate::packs::Kind::ModelsHdExtreme,
            origin: crate::packs::Origin::File(PathBuf::from("d/models_hd_extreme.ofpak")),
            stamp: None,
        };
        let mut sel = Selection::default();
        assert_eq!(sel.models, Source::Download);
        let none = Found::default();
        let state = sel.figure_box(&none);
        assert!(!state.enabled && !state.ticked);
        assert_eq!(state.reason, Some(FIGURES_FROM_PACK));
        assert!(FIGURES_FROM_PACK.contains("Build from my game files"));
        // A tick left over from another source converts and places nothing.
        sel.figure_high = true;
        assert!(!sel.figure_box(&none).ticked);
        let mut plan = Plan::default();
        sel.apply_to(&mut plan, &none);
        assert_eq!(plan.figure_segments, sf_meshhd::FIGURE_SEGMENTS_DEFAULT);
        // The Extreme pack is at hand: the box works and places it.
        let offered = Found {
            extreme: Some(extreme.clone()),
            ..Found::default()
        };
        let state = sel.figure_box(&offered);
        assert!(state.enabled && state.ticked && state.reason.is_none());
        sel.apply_to(&mut plan, &offered);
        assert_eq!(plan.placed, vec![extreme.clone()]);
        sel.figure_high = false;
        sel.apply_to(&mut plan, &offered);
        assert!(plan.placed.is_empty(), "unticked: not placed");
        // Added to an install that has the HD models already: no file for the row, no conversion.
        sel.figure_high = true;
        let added = Found {
            base_models_installed: true,
            ..offered.clone()
        };
        assert!(!sel
            .blockers(&added)
            .iter()
            .any(|b| b.starts_with("HD models")));
        assert!(sel
            .blockers(&offered)
            .iter()
            .any(|b| b.starts_with("HD models")));
        sel.apply_to(&mut plan, &added);
        assert!(!plan.models);
        assert_eq!(plan.placed, vec![extreme]);
        // Installed before and not offered again: shown ticked, nothing to choose.
        let installed = Found {
            extreme_installed: true,
            ..Found::default()
        };
        let state = sel.figure_box(&installed);
        assert!(!state.enabled && state.ticked);
        assert_eq!(state.reason, Some(FIGURES_INSTALLED));
        sel.set(Asset::Models, Source::Copy).unwrap();
        assert_eq!(sel.figure_box(&offered).reason, Some(FIGURES_SKIPPED));
        sel.set(Asset::Models, Source::Convert).unwrap();
        assert!(sel.figure_box(&none).enabled);
        // The choice and the pack's file are remembered.
        sel.extreme_archive = "d/x.7z".to_string();
        assert_eq!(Selection::from_json(&sel.to_json()), Some(sel));
    }

    #[test]
    fn a_picked_archive_goes_to_the_route_its_kind_says() {
        let mut sel = Selection::default();
        sel.set(Asset::Textures, Source::SevenZ).unwrap();
        sel.archive
            .insert(Asset::Textures, "D:/dl/hd.7z".to_string());
        let mut plan = Plan::default();
        sel.apply_to(&mut plan, &Found::default());
        assert_eq!(plan.hd_textures, Some(PathBuf::from("D:/dl/hd.7z")));
        assert_eq!(plan.texture_pack, None);
        sel.archive
            .insert(Asset::Textures, "D:/dl/pack.zip".to_string());
        sel.apply_to(&mut plan, &Found::default());
        assert_eq!(plan.hd_textures, None);
        assert_eq!(plan.texture_pack, Some(PathBuf::from("D:/dl/pack.zip")));
        sel.set(Asset::Models, Source::SevenZ).unwrap();
        sel.archive.insert(Asset::Models, "D:/dl/m.pak".to_string());
        sel.set(Asset::Audio, Source::SevenZ).unwrap();
        sel.archive
            .insert(Asset::Audio, "D:/dl/music.zip".to_string());
        sel.apply_to(&mut plan, &Found::default());
        assert_eq!(plan.model_pack, Some(PathBuf::from("D:/dl/m.pak")));
        assert_eq!(plan.music_pack, Some(PathBuf::from("D:/dl/music.zip")));
        assert_eq!(plan.soundtrack, None);
    }

    #[test]
    fn a_folder_with_a_pak_is_a_pack_and_a_folder_of_images_is_not() {
        let dir = std::env::temp_dir().join(format!("of-sources-route-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let images = dir.join("images");
        let item = dir.join("item");
        std::fs::create_dir_all(&images).unwrap();
        std::fs::create_dir_all(&item).unwrap();
        std::fs::write(images.join("a.png"), b"x").unwrap();
        std::fs::write(item.join("pack.pak"), b"x").unwrap();
        assert_eq!(textures_route(&images), Route::HdImages);
        assert_eq!(textures_route(&item), Route::Pack);
        assert_eq!(textures_route(Path::new("x/hd.7z")), Route::HdImages);
        assert_eq!(textures_route(Path::new("x/hd.ZIP")), Route::Pack);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The command line's plan maps onto the rows and back.
    #[test]
    fn the_command_line_maps_onto_the_rows() {
        let plan = Plan::default();
        assert_eq!(Selection::from_plan(&plan), Selection::build_default());

        let plan = Plan {
            textures: false,
            upscale: None,
            models: false,
            videos: false,
            faces: false,
            audio: false,
            ..Plan::default()
        };
        let sel = Selection::from_plan(&plan);
        for asset in Asset::ALL {
            assert_eq!(sel.source(asset), Source::Copy, "{asset:?}");
        }
        let mut back = Plan::default();
        sel.apply_to(&mut back, &Found::default());
        assert_eq!(back.stages(), plan.stages());

        let plan = Plan {
            hd_textures: Some(PathBuf::from("D:/hd.7z")),
            model_pack: Some(PathBuf::from("D:/m.zip")),
            music_pack: Some(PathBuf::from("D:/music.zip")),
            upscale: Some(Upscale::X8Halved),
            figure_segments: sf_meshhd::FIGURE_SEGMENTS_HIGH,
            ..Plan::default()
        };
        let sel = Selection::from_plan(&plan);
        assert_eq!(sel.textures, Source::SevenZ);
        assert_eq!(sel.archive_of(Asset::Textures), "D:/hd.7z");
        assert_eq!(sel.models, Source::SevenZ);
        assert_eq!(sel.audio, Source::SevenZ);
        assert!(sel.figure_high);
        assert_eq!(sel.upscale, Some(Upscale::X8Halved));
        let mut back = Plan::default();
        sel.apply_to(&mut back, &Found::default());
        assert_eq!(back.hd_textures, plan.hd_textures);
        assert_eq!(back.model_pack, plan.model_pack);
        assert_eq!(back.music_pack, plan.music_pack);

        // --soundtrack DIR: a Download with that folder, accepted although none is hosted yet.
        let plan = Plan {
            soundtrack: Some(PathBuf::from("D:/st")),
            ..Plan::default()
        };
        let sel = Selection::from_plan(&plan);
        assert_eq!(sel.audio, Source::Download);
        let mut back = Plan::default();
        sel.apply_to(&mut back, &Found::default());
        assert_eq!(back.soundtrack, plan.soundtrack);
    }

    #[test]
    fn the_choices_persist_in_the_settings_file() {
        let dir = std::env::temp_dir().join(format!("of-sources-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let mut sel = Selection::default();
        sel.set(Asset::Textures, Source::SevenZ).unwrap();
        sel.archive
            .insert(Asset::Textures, "D:/dl/hd.7z".to_string());
        sel.set(Asset::Audio, Source::Workshop).unwrap();
        sel.set(Asset::Faces, Source::Copy).unwrap();
        sel.upscale = None;
        sel.figure_high = true;
        sel.save(&dir).unwrap();
        assert!(dir.join(crate::manifest::MANIFEST_NAME).is_file());
        let loaded = Selection::load(&dir).unwrap();
        assert_eq!(loaded, sel);
        // A stored choice the row cannot have any more falls back to the row's default (the pack
        // for faces, Build for videos).
        let text = r#"{"faces":"workshop","videos":"7z","textures":"download","upscale":"4/2"}"#;
        let odd = Selection::from_json(text).unwrap();
        assert_eq!(odd.faces, Source::Download);
        assert_eq!(odd.videos, Source::Convert);
        assert_eq!(odd.textures, Source::Download);
        assert_eq!(odd.upscale, Some(Upscale::X4Halved));
        assert!(Selection::from_json("not json").is_none());
        // No folder: nothing is written, nothing fails.
        sel.save(&dir.join("absent")).unwrap();
        assert!(!dir.join("absent").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
