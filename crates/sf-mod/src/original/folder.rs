// SPDX-License-Identifier: GPL-3.0-or-later
//! The mod's files under the original's relative paths (`docs/MODDING-COMPAT.md` P1).
//!
//! The editor's mod folder already mirrors the game folder for the files the original reads
//! (`script/`, `object/`, `texture/`, `mesh/`, `sound/`, `ui/` skins), so most files keep their
//! path. The exceptions:
//!
//! * a map the editor saved as `maps/<name>_edited.map` goes to the path of the original map of
//!   that name, `map\<folder>\<name>.map` (M2). A map whose name the install does not have is
//!   refused, never guessed;
//! * `campaign.json` goes to `sfsf\campaigns\<mod id>.json`, SFSF's manifest folder (C1);
//! * with `convert`, a KTX2 picture becomes the DDS of the same name (A1) and an AAC, Ogg, Opus or
//!   FLAC sound becomes WAV (A3); without it they are left out;
//! * what only OpenForce reads is left out, each with its row id.
//!
//! Two files of the mod that would land on one path with other content are a collision (P3).

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use sf_image::ktx2::Ktx2Image;
use sf_image::{choose_format, write_dds};

use super::walk::{extension, ModFile};
use super::{Level, Note};
use crate::mapsource::MAP_PACK;

/// The original maps of an install: lower-case file stem to every `map/./<name>.map` path.
#[derive(Clone, Debug, Default)]
pub struct MapIndex {
    by_stem: BTreeMap<String, BTreeSet<String>>,
}

/// The most folders of the install's `map` the index walks.
const MAX_MAP_DEPTH: usize = 6;

impl MapIndex {
    /// Index `<install>/map` and the install's `map.ofpak`.
    pub fn of_install(install: &Path) -> MapIndex {
        let mut index = MapIndex::default();
        index.walk(&install.join("map"), "map", 0);
        if let Ok(pack) = sf_pack::Archive::open(install.join(MAP_PACK)) {
            for entry in pack.entries() {
                index.add(&entry.name);
            }
        }
        index
    }

    fn walk(&mut self, dir: &Path, prefix: &str, depth: usize) {
        let Ok(entries) = std::fs::read_dir(dir) else {
            return;
        };
        for entry in entries.flatten() {
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            let rel = format!("{prefix}/{name}");
            if entry.file_type().is_ok_and(|t| t.is_dir()) {
                if depth < MAX_MAP_DEPTH {
                    self.walk(&entry.path(), &rel, depth + 1);
                }
            } else {
                self.add(&rel);
            }
        }
    }

    /// Add one `map/./x.map` path.
    pub fn add(&mut self, rel: &str) {
        let rel = rel.replace('\\', "/");
        if extension(&rel) != "map" {
            return;
        }
        let Some(stem) = stem_of(&rel) else { return };
        // The pack's names are lower case; a loose name keeps its own case and wins.
        let paths = self.by_stem.entry(stem).or_default();
        if !paths.iter().any(|p| p.eq_ignore_ascii_case(&rel)) {
            paths.insert(rel);
        }
    }

    /// The original paths of the maps named `stem` (any case).
    pub fn paths(&self, stem: &str) -> Vec<&str> {
        self.by_stem
            .get(&stem.to_lowercase())
            .map(|set| set.iter().map(String::as_str).collect())
            .unwrap_or_default()
    }

    pub fn is_empty(&self) -> bool {
        self.by_stem.is_empty()
    }
}

fn stem_of(rel: &str) -> Option<String> {
    let name = rel.rsplit('/').next()?;
    name.rsplit_once('.').map(|(stem, _)| stem.to_lowercase())
}

/// The path of the original map a mod's `maps/<name>.map` stands for, or why there is none (M2).
pub fn original_map_path(rel: &str, maps: &MapIndex) -> Result<String, String> {
    let name = rel.rsplit('/').next().unwrap_or(rel);
    let stem = name.rsplit_once('.').map_or(name, |(stem, _)| stem);
    let base = stem
        .len()
        .checked_sub("_edited".len())
        .and_then(|at| stem.split_at_checked(at))
        .filter(|(_, tail)| tail.eq_ignore_ascii_case("_edited"))
        .map_or(stem, |(head, _)| head);
    match maps.paths(base).as_slice() {
        [one] => Ok((*one).to_string()),
        [] if maps.is_empty() => Err(
            "no game maps are known, so its original path cannot be told: set the game folder"
                .to_string(),
        ),
        [] => Err(format!(
            "the original has no map named \"{base}\"; a new map must be saved under \
             map\\<campaign folder>\\ and named by a campaign manifest"
        )),
        many => Err(format!(
            "the original has {} maps named \"{base}\" ({}); save the map under the one meant",
            many.len(),
            many.join(", ")
        )),
    }
}

/// What the plan needs besides the files.
pub struct Context<'a> {
    pub mod_id: &'a str,
    /// The mod's own entry scripts (`sfmod.json` `scripts` and `addons`), lower case.
    pub entry_scripts: BTreeSet<String>,
    pub maps: &'a MapIndex,
    /// Write DDS and WAV for formats the original cannot read.
    pub convert: bool,
}

/// One planned file: its bytes and the mod file it came from.
#[derive(Clone, Debug)]
pub struct PlannedFile {
    pub source: String,
    pub bytes: Vec<u8>,
}

/// The folder part's plan.
#[derive(Clone, Debug, Default)]
pub struct Plan {
    /// Destination path to file.
    pub files: BTreeMap<String, PlannedFile>,
    pub notes: Vec<Note>,
    /// Destinations two mod files claim with other content (P3); not in `files`.
    pub collisions: Vec<super::dest::Collision>,
}

/// What to do with one mod file.
enum Action {
    Copy(String),
    Ktx2ToDds(String),
    ToWav(String),
    Skip(Level, &'static str, &'static str),
    Refuse(&'static str, String),
}

const SOUND_NEEDS_WAV: [&str; 4] = ["aac", "ogg", "opus", "flac"];

fn classify(file: &ModFile, cx: &Context<'_>) -> Action {
    use Action::{Copy, Ktx2ToDds, Refuse, Skip, ToWav};
    let rel = file.rel.as_str();
    let lower = rel.to_ascii_lowercase();
    let ext = extension(&lower);
    let top = lower.split('/').next().unwrap_or_default();
    let in_folder = lower.contains('/');
    let stemmed = |new_ext: &str| match rel.rsplit_once('.') {
        Some((head, _)) => format!("{head}.{new_ext}"),
        None => rel.to_string(),
    };
    if !in_folder {
        return match lower.as_str() {
            "sfmod.json" | "mods.json" => Skip(
                Level::Info,
                "P2",
                "the original does not read the mod manifest or the load list",
            ),
            "imports.json" => Skip(Level::Info, "", "the editor's import records"),
            "tuning.conf" => Skip(Level::Warning, "P5", "tuning values run only in OpenForce"),
            "campaign.json" => Copy(format!("sfsf/campaigns/{}.json", cx.mod_id)),
            _ if ext == "map" => map_action(rel, cx),
            _ if ext == "sfmap" || lower.contains(".sfmap") => {
                Skip(Level::Info, "M5", "a map project, not a game file")
            }
            _ => Copy(rel.to_string()),
        };
    }
    if lower.contains(".sfmap") {
        return Skip(Level::Info, "M5", "a map project, not a game file");
    }
    if top == "data" && ext == "json" {
        return Skip(
            Level::Info,
            "D1",
            "the original reads no data/*.json; the GameData.cff part carries these edits",
        );
    }
    if lower.starts_with("ui/layout/") {
        return Skip(Level::Warning, "P5", "UI layouts run only in OpenForce");
    }
    if matches!(top, "textures_hd" | "models_hd" | "faces" | "audio") {
        return Skip(
            Level::Warning,
            "A6",
            "OpenForce's HD data; the original does not read it",
        );
    }
    if top == "videos" && ext != "bik" {
        return Skip(Level::Warning, "A5", "the original plays only .bik videos");
    }
    if cx.entry_scripts.contains(&lower) {
        return Skip(
            Level::Warning,
            "P4",
            "a mod entry script: only OpenForce's loader runs it",
        );
    }
    if ext == "lua" {
        let bytes = super::walk::read(file);
        if bytes.is_ok_and(|b| sf_lua::wants_lua55(&b)) {
            return Refuse(
                "S3",
                "a --!lua55 script is a syntax error in the original (Lua 4.0)".to_string(),
            );
        }
    }
    if ext == "ktx2" {
        let name = lower.rsplit('/').next().unwrap_or_default();
        if name.ends_with(".r.ktx2") || name.ends_with(".rg.ktx2") {
            return Skip(
                Level::Info,
                "A1",
                "OpenForce's channel sidecar of a picture",
            );
        }
        return if cx.convert {
            Ktx2ToDds(stemmed("dds"))
        } else {
            Skip(
                Level::Error,
                "A1",
                "the original cannot read KTX2; turn on the DDS and WAV conversion",
            )
        };
    }
    if SOUND_NEEDS_WAV.contains(&ext.as_str()) {
        return if cx.convert {
            ToWav(stemmed("wav"))
        } else {
            Skip(
                Level::Error,
                "A3",
                "the original names only .wav and .mp3 sounds; turn on the DDS and WAV conversion",
            )
        };
    }
    if ext == "map" && top == "maps" {
        return map_action(rel, cx);
    }
    Copy(rel.to_string())
}

fn map_action(rel: &str, cx: &Context<'_>) -> Action {
    match original_map_path(rel, cx.maps) {
        Ok(dest) => Action::Copy(dest),
        Err(why) => Action::Refuse("M2", why),
    }
}

/// A KTX2 picture as a DDS with its mip chain.
pub fn ktx2_to_dds(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let image = Ktx2Image::parse_mip0(bytes).map_err(|e| e.to_string())?;
    let decoded = image
        .into_block_image()
        .decode_mip0()
        .map_err(|e| e.to_string())?;
    let format = choose_format(&decoded.pixels);
    write_dds(&decoded.pixels, decoded.width, decoded.height, format, true)
        .map_err(|e| e.to_string())
}

/// Any sound `sf-audio` decodes, as 16-bit PCM WAV.
pub fn sound_to_wav(bytes: &[u8]) -> Result<Vec<u8>, String> {
    let audio = sf_audio::decode::decode(bytes).map_err(|e| e.to_string())?;
    if audio.channels == 0 || audio.channels > 2 || audio.sample_rate == 0 || audio.raw.is_empty() {
        return Err(format!(
            "{} channels at {} Hz with {} bytes of samples cannot be written",
            audio.channels,
            audio.sample_rate,
            audio.raw.len()
        ));
    }
    let data = u32::try_from(audio.raw.len())
        .ok()
        .filter(|n| *n <= u32::MAX - 36)
        .ok_or_else(|| "the sound is too long for a WAV file".to_string())?;
    let block = audio.channels * 2;
    let mut out = Vec::with_capacity(audio.raw.len() + 44);
    out.extend_from_slice(b"RIFF");
    out.extend_from_slice(&(36 + data).to_le_bytes());
    out.extend_from_slice(b"WAVEfmt ");
    out.extend_from_slice(&16u32.to_le_bytes());
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&audio.channels.to_le_bytes());
    out.extend_from_slice(&audio.sample_rate.to_le_bytes());
    out.extend_from_slice(
        &audio
            .sample_rate
            .saturating_mul(u32::from(block))
            .to_le_bytes(),
    );
    out.extend_from_slice(&block.to_le_bytes());
    out.extend_from_slice(&16u16.to_le_bytes());
    out.extend_from_slice(b"data");
    out.extend_from_slice(&data.to_le_bytes());
    out.extend_from_slice(&audio.raw);
    Ok(out)
}

/// Plan the folder part from the mod's files.
pub fn plan(files: &[ModFile], cx: &Context<'_>) -> Plan {
    let mut plan = Plan::default();
    // Destination (lower case) to every file that wants it.
    let mut wanted: BTreeMap<String, Vec<(String, PlannedFile)>> = BTreeMap::new();
    for file in files {
        let (dest, bytes, converted) = match classify(file, cx) {
            Action::Skip(level, row, why) => {
                plan.notes.push(Note::new(
                    level,
                    row,
                    &file.rel,
                    format!("not exported: {why}"),
                ));
                continue;
            }
            Action::Refuse(row, why) => {
                plan.notes.push(Note::new(
                    Level::Error,
                    row,
                    &file.rel,
                    format!("not exported: {why}"),
                ));
                continue;
            }
            Action::Copy(dest) => (dest, super::walk::read(file), None),
            Action::Ktx2ToDds(dest) => (
                dest,
                super::walk::read(file).and_then(|b| ktx2_to_dds(&b)),
                Some(("A1", "written as DDS")),
            ),
            Action::ToWav(dest) => (
                dest,
                super::walk::read(file).and_then(|b| sound_to_wav(&b)),
                Some(("A3", "written as WAV")),
            ),
        };
        let bytes = match bytes {
            Ok(bytes) => bytes,
            Err(e) => {
                plan.notes.push(Note::new(
                    Level::Error,
                    converted.map_or("", |c| c.0),
                    &file.rel,
                    format!("not exported: {e}"),
                ));
                continue;
            }
        };
        if let Some((row, what)) = converted {
            plan.notes.push(Note::new(
                Level::Info,
                row,
                &file.rel,
                format!("{what}: {dest}"),
            ));
        } else if dest != file.rel {
            let row = if dest.starts_with("sfsf/campaigns/") {
                "C1"
            } else {
                "M2"
            };
            plan.notes.push(Note::new(
                Level::Info,
                row,
                &file.rel,
                format!("written to {dest}"),
            ));
        }
        if dest.starts_with("sfsf/") {
            sfsf_note(&dest, &mut plan.notes);
        }
        wanted.entry(dest.to_ascii_lowercase()).or_default().push((
            dest,
            PlannedFile {
                source: file.rel.clone(),
                bytes,
            },
        ));
    }
    for (_, mut claims) in wanted {
        let same = claims
            .windows(2)
            .all(|w| matches!(w, [a, b] if a.1.bytes == b.1.bytes));
        if claims.len() > 1 && !same {
            let sources: Vec<&str> = claims.iter().map(|c| c.1.source.as_str()).collect();
            plan.collisions.push(super::dest::Collision {
                path: claims.first().map(|c| c.0.clone()).unwrap_or_default(),
                why: format!(
                    "{} of the mod write it with different content",
                    sources.join(" and ")
                ),
            });
            continue;
        }
        if !claims.is_empty() {
            let (dest, file) = claims.remove(0);
            plan.files.insert(dest, file);
        }
    }
    plan
}

fn sfsf_note(dest: &str, notes: &mut Vec<Note>) {
    let lower = dest.to_ascii_lowercase();
    let (row, why) = if lower.starts_with("sfsf/campaigns/") {
        (
            "C1",
            "needs SFSF: it lists the campaigns under sfsf\\campaigns",
        )
    } else if lower.contains("/buildings/") {
        (
            "B1",
            "SFSF loads it only when a plugin registers the building (the SFSF stub part)",
        )
    } else {
        ("C3", "needs SFSF")
    };
    notes.push(Note::new(Level::Info, row, dest, why));
}
