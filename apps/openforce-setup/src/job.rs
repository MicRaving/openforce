// SPDX-License-Identifier: GPL-3.0-or-later
//! The installation the setup runs, on worker threads, with progress, an estimate and a stop
//! button.
//!
//! # What it runs
//!
//! Each conversion calls the **library** the command line uses - the setup and `sfkit command
//! call assets.convert` are the same code; the one child process is ffmpeg for the cutscenes,
//! started without a window:
//!
//! | stage | what | writes |
//! |---|---|---|
//! | install | the self-contained copy (`crate::copy`) | `<location>/` (the game files and OpenForce's programs) |
//! | textures | `sfkit::assets_convert::cmd_assets_convert_with` (convert, upscale, a texture pack) | `<gamedata>/textures`, `<gamedata>/textures_hd` |
//! | HD models | `sfkit::hdmesh::run_with`, once per category, then a model pack | `<gamedata>/models_hd/*.glb` |
//! | faces | `sfkit::face::cmd_face_convert_with`, then `sfkit::face_insert::cmd_face_insert_with` (after the HD models; per head, resumable; SETUP-01-10) | `<gamedata>/faces/{lipsync,rigs,heads}` |
//! | audio | `sfkit::audio_convert::cmd_assets_audio_with` (a music pack first) | `<gamedata>/audio/*.opus` |
//! | videos | `sf_io::bik_transcode::Transcoder` (ffmpeg) | `<gamedata>/videos/*` |
//!
//! `<gamedata>` is `<location>` itself: the converted folders sit at the install root beside the
//! original's (an install made before r59 has them in `<location>/gamedata`, which the game still reads).
//!
//! # In parallel
//!
//! The textures stage runs on its own lane (the GPU/upscale lane, with its own bounded thread
//! pool) while the CPU stages - the copy, the models, the audio and the videos - share a small
//! pool of workers ([`cpu_workers`]). The process runs below normal priority (ffmpeg inherits
//! it), so the machine stays usable. The audio stage with a music pack waits for the copy: it
//! converts from the copy, where the pack's lossless tracks sit beside the files they replace.
//!
//! # Stopping
//!
//! The stop button sets the shared flag; every stage checks it between batches and saves its
//! manifest first, so a cancelled run is exactly a shorter run: the next one continues. A
//! cutscene ffmpeg that is already converting is killed within one poll interval and its partial
//! files are removed (the transcoder's `transcode_streams_cancellable`); one that stops showing
//! progress is killed after five minutes and its stage fails with a line
//! (`docs/spec/VIDEO-01.md`, VIDEO-01-08) - the run never waits on a silent child.

use std::collections::{BTreeMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Instant;

use serde_json::json;
use sf_core::error::{Error, ErrorKind, R};
use sf_io::vfs::Vfs;
use sf_mod::loadorder::LoadList;
use sfkit::jobs::{Progress, Stage, Watcher};

use crate::hdassets;
use crate::manifest::{self, Manifest};
use crate::modpack::{self, Kind};

/// The texture upscale choices (nothing else is offered).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Upscale {
    X2,
    X4,
    X8,
    /// x4, then halved: "downscaled x2".
    X4Halved,
    /// x8, then halved: "downscaled x4".
    X8Halved,
}

impl Upscale {
    pub const ALL: [Upscale; 5] = [
        Upscale::X2,
        Upscale::X4,
        Upscale::X8,
        Upscale::X4Halved,
        Upscale::X8Halved,
    ];

    /// The `hd_upscale` the converter takes (2, 4 or 8).
    pub fn factor(self) -> u32 {
        match self {
            Upscale::X2 => 2,
            Upscale::X4 | Upscale::X4Halved => 4,
            Upscale::X8 | Upscale::X8Halved => 8,
        }
    }

    /// The `hd_downscale` the converter takes (1, or 2 to halve the upscale).
    pub fn downscale(self) -> u32 {
        match self {
            Upscale::X4Halved | Upscale::X8Halved => 2,
            _ => 1,
        }
    }

    /// The choice in the window.
    pub fn label(self) -> &'static str {
        match self {
            Upscale::X2 => "x2",
            Upscale::X4 => "x4",
            Upscale::X8 => "x8",
            Upscale::X4Halved => "x4 then halved (downscaled x2)",
            Upscale::X8Halved => "x8 then halved (downscaled x4)",
        }
    }

    /// The command line's name (`--upscale 4/2`) and the timing record's.
    pub fn key(self) -> &'static str {
        match self {
            Upscale::X2 => "2",
            Upscale::X4 => "4",
            Upscale::X8 => "8",
            Upscale::X4Halved => "4/2",
            Upscale::X8Halved => "8/2",
        }
    }

    pub fn parse(text: &str) -> Option<Upscale> {
        let text = text.trim().trim_start_matches('x');
        Upscale::ALL.into_iter().find(|u| {
            u.key() == text
                || (text == "4h" && *u == Upscale::X4Halved)
                || (text == "8h" && *u == Upscale::X8Halved)
        })
    }
}

/// What the player asked the setup to do (the copy itself always runs).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    /// Textures: convert the install's textures (KTX2, the engine's upload format).
    pub textures: bool,
    /// Textures: upscale into `textures_hd`.
    pub upscale: Option<Upscale>,
    /// Use the CPU Lanczos filter when Real-ESRGAN cannot run (owner 2026-11-27: an HD run needs
    /// the GPU; the CPU only with this explicit flag, and then with a visible warning).
    pub allow_cpu_upscale: bool,
    /// Release packaging: a CPU upscale or a per-texture GPU refusal fails the run
    /// (`--strict-upscale`).
    pub strict_upscale: bool,
    /// Textures: a texture pack (a Workshop `.pak`, a Nexus `.zip`, or the folder holding one).
    pub texture_pack: Option<PathBuf>,
    /// OpenForce packs (the Nexus mod 100 downloads) placed into the install as they are: the stage
    /// (StageId::Packs) copies each .ofpak in and records it; nothing is converted for them.
    pub placed: Vec<crate::packs::Pack>,
    /// Textures: a second pack converted after the first (the HD textures of the Steam Workshop
    /// come in two items, Part 1 and Part 2).
    pub texture_pack_2: Option<PathBuf>,
    /// Re-create the HD texture sources even when they exist (the converter's `force`).
    pub recreate_hd_sources: bool,
    /// Keep the upscaler's PNG sources in a cache **outside** the install
    /// (`%LOCALAPPDATA%\OpenForce\hd-sources`, `OPENFORCE_HD_SOURCES`) so a later converter fix
    /// needs no new upscale. Off by default: an install keeps no `.png` at all.
    pub keep_hd_sources: bool,
    /// HD (subdivided) models.
    pub models: bool,
    /// HD models: a model pack.
    pub model_pack: Option<PathBuf>,
    /// Figure detail (O5-42): the segments per source edge of the HD figures, 3 (the default)
    /// or 4 (High: 3.5 times the figure triangles, a 500 MB figure set). Baked into the
    /// converted meshes, so a change re-converts the figures.
    pub figure_segments: u32,
    /// The cutscenes, converted so the game plays them without ffmpeg.
    pub videos: bool,
    /// Convert only these cutscene stems (`None`: all seven). A scratch install that only needs
    /// one movie (`--cutscene intro`) asks for it; the window offers every one.
    pub cutscenes: Option<Vec<String>>,
    /// The sounds as Ogg Opus.
    pub audio: bool,
    /// High-quality audio: a music pack whose tracks replace the shipped ones before encoding.
    pub music_pack: Option<PathBuf>,
    /// The owner's HD textures: the `.7z` from Nexus Mods (or the folder it was unpacked to). A literal
    /// asset, not a mod pack: its images become `textures_hd/*.ktx2` as they are (`StageId::HdTextures`).
    pub hd_textures: Option<PathBuf>,
    /// After a ready-made texture set was combined into `textures_hd.ofpak`: remove the old
    /// `patches/hrt-x2*.ofpak` (the player's choice, never the default).
    pub remove_hrt_patches: bool,
    /// The owner's soundtrack: the Steam Workshop item folder. Its lossless tracks replace the shipped
    /// MP3s before the encoder runs (`StageId::Soundtrack`, which takes the audio stage's place).
    pub soundtrack: Option<PathBuf>,
    /// Pack each data folder into one .ofpak after the conversions (StageId::Pack), on by default.
    pub pack: bool,
    /// The modelled faces: speech tracks, face rigs and fitted heads (`StageId::Faces`), after the HD models.
    pub faces: bool,
    /// Only the first N clips, meshes and heads (a trial run; `None`: all). Not in the window.
    pub face_limit: Option<usize>,
    /// The speech language to import into `<location>\languages\<tag>` (`StageId::Speech`), from
    /// the original's speech or from `speech_source`. `None`: no import.
    pub speech: Option<&'static str>,
    /// Where the speech is read from when it is not the original (`--speech-source`): another
    /// SpellForce installation or a disc folder of any of the seven languages. `None`: the
    /// original.
    pub speech_source: Option<PathBuf>,
    /// The run is the speech import alone (`--import-speech`, the window's Import speech button):
    /// the copy and the conversions are not planned.
    pub speech_only: bool,
    /// The run is the editor's `resources\` folder alone (`--resources-only`): a repair of that
    /// folder without converting anything.
    pub resources_only: bool,
    /// The run is the HD grounds' repair alone (`--grounds-only`, ASSETS-02-7): the grounds an
    /// install's HD folder serves only from a chart level are made again from the install's own
    /// `.dds`, and nothing else is planned.
    pub grounds_only: bool,
    /// Import only the first N speech clips (a trial run; `None`: all). Not in the window.
    pub speech_limit: Option<usize>,
    /// The install location, for the one planning question that needs the disk: whether an HD
    /// texture folder is there, whose grounds an ordinary run checks for the old plan
    /// (ASSETS-02-7, [`hd_folder_in`]). Empty in a `Plan` built by hand.
    pub location: PathBuf,
}

impl Default for Plan {
    fn default() -> Self {
        Plan {
            textures: true,
            upscale: Some(Upscale::X2),
            allow_cpu_upscale: false,
            strict_upscale: false,
            texture_pack: None,
            texture_pack_2: None,
            placed: Vec::new(),
            recreate_hd_sources: false,
            keep_hd_sources: false,
            models: true,
            model_pack: None,
            figure_segments: sf_meshhd::FIGURE_SEGMENTS_DEFAULT,
            videos: true,
            cutscenes: None,
            audio: true,
            music_pack: None,
            hd_textures: None,
            remove_hrt_patches: false,
            soundtrack: None,
            pack: true,
            faces: true,
            face_limit: None,
            speech: None,
            speech_source: None,
            speech_only: false,
            resources_only: false,
            grounds_only: false,
            speech_limit: None,
            location: PathBuf::new(),
        }
    }
}

impl Plan {
    /// The texture packs to convert, in order (one, or the two parts of a Workshop set).
    pub fn texture_packs(&self) -> Vec<&PathBuf> {
        self.texture_pack
            .iter()
            .chain(self.texture_pack_2.iter())
            .collect()
    }

    /// The stages in the order they are listed.
    pub fn stages(&self) -> Vec<StageId> {
        // A speech import is its own run: it reads the original's speech and writes the
        // language's folder, nothing else (`--import-speech`, the window's button).
        if self.speech_only {
            return self
                .speech
                .map(|_| vec![StageId::Speech])
                .unwrap_or_default();
        }
        // A resources repair is its own run too (`--resources-only`).
        if self.resources_only {
            return vec![StageId::Resources];
        }
        // The HD grounds' repair alone (`--grounds-only`, ASSETS-02-7): a plain run of just that
        // stage, so the proof and a player's repair need no full install plan. The plan is
        // complete here (the original, the location and the plan's options), so nothing else is
        // planned - the HD stage is all it runs.
        if self.grounds_only {
            return vec![StageId::HdTextures];
        }
        let mut out = vec![StageId::Install, StageId::Mods];
        // The editor's `resources\` (script text and maps): the first stage after the copy, so a
        // player who stops the long conversions still has a readable game folder for the editor.
        out.push(StageId::Resources);
        if !self.placed.is_empty() {
            out.push(StageId::Packs);
        }
        if self.textures || self.upscale.is_some() || self.texture_pack.is_some() {
            out.push(StageId::Textures);
        }
        // The HD set's stage runs when one is chosen, and also for an install that already holds
        // an HD folder or pack: its grounds may have been made by the old plan (ASSETS-02-7). The
        // stage costs one reading when they are current, so an ordinary run fixes them.
        if self.hd_textures.is_some() || hd_folder_in(&self.location) {
            out.push(StageId::HdTextures);
        }
        if self.models {
            out.push(StageId::Models);
        }
        if self.faces {
            out.push(StageId::Faces);
        }
        if self.speech.is_some() {
            out.push(StageId::Speech);
        }
        if self.soundtrack.is_some() {
            out.push(StageId::Soundtrack);
        } else if self.audio {
            out.push(StageId::Audio);
        }
        if self.videos {
            out.push(StageId::Videos);
        }
        if self.pack {
            out.push(StageId::Pack);
        }
        out
    }

    /// The key a stage's timing is recorded under: the stage and what changes its cost.
    pub fn cost_key(&self, id: StageId) -> String {
        match id {
            StageId::Textures => format!(
                "textures:{}:{}{}",
                if self.textures { "convert" } else { "-" },
                self.upscale.map_or("-", Upscale::key),
                if self.texture_pack.is_some() {
                    ":pack"
                } else {
                    ""
                }
            ),
            StageId::Models if self.model_pack.is_some() => "models:pack".to_string(),
            StageId::Audio if self.music_pack.is_some() => "audio:hq".to_string(),
            // One record per language and converter: an import of another language is another run.
            StageId::Speech => format!("speech:{}", self.speech.unwrap_or("-")),
            StageId::Videos => "videos:h264".to_string(),
            other => other.key().to_string(),
        }
    }

    /// A stage's expected seconds with no record. Measured on the owner's install (full run of
    /// 11-09, all five stages at once): convert 335 s, the 1998-image texture pack 677 s; the HD
    /// source upscale no longer comes from that CPU run - see [`Plan::texture_parts`].
    pub fn default_seconds(&self, id: StageId) -> f64 {
        match id {
            StageId::Textures => {
                let (convert, upscale, pack) = self.texture_parts();
                (convert + upscale + pack).max(30.0)
            }
            StageId::Videos => 300.0,
            other => other.default_seconds(),
        }
    }

    /// The textures stage's parts in expected seconds: the install's textures, the upscale, the
    /// texture pack (0 for a part not chosen). They also split the stage's own bar, so the
    /// overall bar and the run's own rate follow the measured costs.
    ///
    /// The upscale's part is the sum of its generation and its encode ([`Plan::upscale_parts`]).
    pub fn texture_parts(&self) -> (f64, f64, f64) {
        let convert = if self.textures { 335.0 } else { 0.0 };
        let (generation, encode) = self.upscale_parts();
        let pack = 680.0 * self.texture_packs().len() as f64;
        (convert, generation + encode, pack)
    }

    /// The share of the textures stage's bar each part takes: (install, upscale, pack), summing
    /// to 1 (all on the install when nothing is chosen).
    pub fn texture_shares(&self) -> (f64, f64, f64) {
        let (convert, upscale, pack) = self.texture_parts();
        let total = convert + upscale + pack;
        if total <= 0.0 {
            return (1.0, 0.0, 0.0);
        }
        (convert / total, upscale / total, pack / total)
    }

    /// The HD source upscale's two parts in expected seconds: the **generation** (the Real-ESRGAN
    /// or Lanczos pass, counted in input pixels) and the **encode** of the generated PNGs into
    /// `<gamedata>/textures_hd/*.ktx2`. Both 0 when no upscale is chosen.
    ///
    /// The generation is the retail set's input megapixels at the GPU prior
    /// ([`crate::timing::RETAIL_INPUT_MPX`], [`crate::timing::GPU_MPX_PER_S`]): the shipped setup
    /// carries Real-ESRGAN and the pass always runs at the tool's native x4 (the wanted factor is
    /// a resample of its result), so the factor barely moves it. The encode is measured: 4,149
    /// generated sources in 91 min, `docs/spec/PERF-01.md` (the owner folder force re-converted).
    pub fn upscale_parts(&self) -> (f64, f64) {
        if self.upscale.is_none() {
            return (0.0, 0.0);
        }
        (
            crate::timing::RETAIL_INPUT_MPX / crate::timing::GPU_MPX_PER_S,
            ENCODE_SECONDS,
        )
    }
}

/// Whether `location` holds an HD texture folder or its pack: an ordinary run of the setup checks
/// such an install for the old ground plan (ASSETS-02-7).
pub fn hd_folder_in(location: &Path) -> bool {
    !location.as_os_str().is_empty()
        && (location.join("textures_hd").is_dir()
            || location
                .join(format!("textures_hd.{}", sf_pack::PACK_EXTENSION))
                .is_file())
}

impl Plan {
    /// Every field of the plan as `(name, text)`, the input of [`Plan::stage_signature`]. A new
    /// field must be added here: a field left out would never make a stage stale, so the
    /// signature would skip work the change asked for.
    fn field_text(&self) -> Vec<(&'static str, String)> {
        fn flag(out: &mut Vec<(&'static str, String)>, name: &'static str, value: bool) {
            out.push((name, u8::from(value).to_string()));
        }
        fn number(out: &mut Vec<(&'static str, String)>, name: &'static str, value: u64) {
            out.push((name, value.to_string()));
        }
        fn path(
            out: &mut Vec<(&'static str, String)>,
            name: &'static str,
            value: &Option<PathBuf>,
        ) {
            out.push((
                name,
                value
                    .as_ref()
                    .map(|p| p.display().to_string())
                    .unwrap_or_default(),
            ));
        }
        let mut out: Vec<(&'static str, String)> = Vec::new();
        flag(&mut out, "textures", self.textures);
        out.push((
            "upscale",
            self.upscale.map(Upscale::key).unwrap_or("-").to_string(),
        ));
        flag(&mut out, "allow_cpu_upscale", self.allow_cpu_upscale);
        flag(&mut out, "strict_upscale", self.strict_upscale);
        path(&mut out, "texture_pack", &self.texture_pack);
        path(&mut out, "texture_pack_2", &self.texture_pack_2);
        out.push((
            "placed",
            self.placed
                .iter()
                .map(|p| format!("{}:{}", p.kind.label(), p.origin.describe()))
                .collect::<Vec<_>>()
                .join(", "),
        ));
        flag(&mut out, "recreate_hd_sources", self.recreate_hd_sources);
        flag(&mut out, "keep_hd_sources", self.keep_hd_sources);
        flag(&mut out, "models", self.models);
        path(&mut out, "model_pack", &self.model_pack);
        number(&mut out, "figure_segments", u64::from(self.figure_segments));
        flag(&mut out, "videos", self.videos);
        out.push((
            "cutscenes",
            self.cutscenes
                .as_ref()
                .map(|c| c.join(", "))
                .unwrap_or_default(),
        ));
        flag(&mut out, "audio", self.audio);
        path(&mut out, "music_pack", &self.music_pack);
        path(&mut out, "hd_textures", &self.hd_textures);
        flag(&mut out, "remove_hrt_patches", self.remove_hrt_patches);
        path(&mut out, "soundtrack", &self.soundtrack);
        flag(&mut out, "pack", self.pack);
        flag(&mut out, "faces", self.faces);
        out.push((
            "face_limit",
            self.face_limit.map(|n| n.to_string()).unwrap_or_default(),
        ));
        out.push(("speech", self.speech.unwrap_or("-").to_string()));
        path(&mut out, "speech_source", &self.speech_source);
        flag(&mut out, "speech_only", self.speech_only);
        flag(&mut out, "resources_only", self.resources_only);
        flag(&mut out, "grounds_only", self.grounds_only);
        out.push((
            "speech_limit",
            self.speech_limit.map(|n| n.to_string()).unwrap_or_default(),
        ));
        out.push(("location", self.location.display().to_string()));
        out
    }

    /// What identifies this setup program: the running program's size and write time (a setup
    /// update reruns every stage once, so a converter fix is never skipped), or its version
    /// when the file cannot be read.
    fn setup_identity() -> String {
        match std::env::current_exe().and_then(std::fs::metadata) {
            Ok(meta) => {
                let time = meta
                    .modified()
                    .ok()
                    .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                    .map_or(0, |d| d.as_nanos());
                format!("{} {time}", meta.len())
            }
            Err(_) => crate::manifest::SETUP_VERSION.to_string(),
        }
    }

    /// The signature of one stage for this plan: a hash over the plan fields the stage reads
    /// (every field [`irrelevant_to`] does not name) and the setup's own identity. A stage whose
    /// recorded signature is unchanged, whose outputs are all served and whose install did not
    /// change is up to date and is not run.
    pub fn stage_signature(&self, id: StageId) -> String {
        let irrelevant = irrelevant_to(id);
        let mut text = Self::setup_identity();
        text.push('\n');
        for (name, value) in self.field_text() {
            if irrelevant.contains(&name) {
                continue;
            }
            text.push_str(name);
            text.push('=');
            text.push_str(&value);
            text.push('\n');
        }
        format!("{:016x}", sf_core::hash::fnv1a64(text.as_bytes()))
    }
}

/// The stages of `plan` that are up to date: their signature is the one they last ran for, the
/// original game did not change ([`Manifest::install_fingerprint`]) and what they wrote is still
/// served. The mods stage is never up to date by this check - it always runs, and says itself
/// whether the set changed.
pub fn current_stages(
    plan: &Plan,
    previous: &Manifest,
    location: &Path,
    install_unchanged: bool,
) -> Vec<StageId> {
    if !install_unchanged {
        return Vec::new();
    }
    plan.stages()
        .into_iter()
        .filter(|id| *id != StageId::Mods)
        .filter(|id| {
            let signature = plan.stage_signature(*id);
            if previous.plan_signature(id.key()) != Some(signature.as_str()) {
                return false;
            }
            match id {
                // The copy has no output record; the location being an install is its evidence.
                StageId::Install => sf_install::is_install(location),
                _ => previous.stage_outputs_present(location, id.key()),
            }
        })
        .collect()
}

/// The plan fields a stage does not read (the ones whose change must not rerun it). Everything
/// not named is the stage's input: a field wrongly left out here only makes a stage run again,
/// which is the safe direction. [`Plan::field_text`] is the complete list of names.
fn irrelevant_to(id: StageId) -> &'static [&'static str] {
    match id {
        // The copy reads the original's files and the videos flag; the conversions are other
        // stages'. The mode flags stay relevant: they change what the run is.
        StageId::Install => &[
            "textures",
            "upscale",
            "allow_cpu_upscale",
            "strict_upscale",
            "texture_pack",
            "texture_pack_2",
            "placed",
            "recreate_hd_sources",
            "keep_hd_sources",
            "models",
            "model_pack",
            "figure_segments",
            "audio",
            "music_pack",
            "hd_textures",
            "remove_hrt_patches",
            "soundtrack",
            "pack",
            "faces",
            "face_limit",
            "speech",
            "speech_source",
            "speech_limit",
        ],
        // The mods' own record is the set, not the asset plan; it always runs.
        StageId::Mods => &[
            "textures",
            "upscale",
            "allow_cpu_upscale",
            "strict_upscale",
            "texture_pack",
            "texture_pack_2",
            "placed",
            "recreate_hd_sources",
            "keep_hd_sources",
            "models",
            "model_pack",
            "figure_segments",
            "videos",
            "cutscenes",
            "audio",
            "music_pack",
            "hd_textures",
            "remove_hrt_patches",
            "soundtrack",
            "pack",
            "faces",
            "face_limit",
            "speech",
            "speech_source",
            "speech_limit",
            "location",
        ],
        // The editor resources come from the original and the location; no asset choice.
        StageId::Resources => &[
            "textures",
            "upscale",
            "allow_cpu_upscale",
            "strict_upscale",
            "texture_pack",
            "texture_pack_2",
            "recreate_hd_sources",
            "keep_hd_sources",
            "models",
            "model_pack",
            "figure_segments",
            "videos",
            "cutscenes",
            "audio",
            "music_pack",
            "hd_textures",
            "remove_hrt_patches",
            "soundtrack",
            "pack",
            "faces",
            "face_limit",
            "speech",
            "speech_source",
            "speech_limit",
        ],
        StageId::Packs => &[
            "textures",
            "upscale",
            "allow_cpu_upscale",
            "strict_upscale",
            "texture_pack",
            "texture_pack_2",
            "recreate_hd_sources",
            "keep_hd_sources",
            "models",
            "model_pack",
            "figure_segments",
            "videos",
            "cutscenes",
            "audio",
            "music_pack",
            "hd_textures",
            "remove_hrt_patches",
            "soundtrack",
            "pack",
            "faces",
            "face_limit",
            "speech",
            "speech_source",
            "speech_limit",
        ],
        StageId::Textures => &[
            "placed",
            "models",
            "model_pack",
            "figure_segments",
            "videos",
            "cutscenes",
            "audio",
            "music_pack",
            "soundtrack",
            "pack",
            "faces",
            "face_limit",
            "speech",
            "speech_source",
            "speech_limit",
        ],
        // The HD set and the install's textures both write textures_hd: each one's
        // conversion choices stay relevant to the other.
        StageId::HdTextures => &[
            "placed",
            "models",
            "model_pack",
            "figure_segments",
            "videos",
            "cutscenes",
            "audio",
            "music_pack",
            "soundtrack",
            "pack",
            "faces",
            "face_limit",
            "speech",
            "speech_source",
            "speech_limit",
        ],
        StageId::Models => &[
            "textures",
            "upscale",
            "allow_cpu_upscale",
            "strict_upscale",
            "texture_pack",
            "texture_pack_2",
            "placed",
            "recreate_hd_sources",
            "keep_hd_sources",
            "videos",
            "cutscenes",
            "audio",
            "music_pack",
            "hd_textures",
            "remove_hrt_patches",
            "soundtrack",
            "pack",
            "faces",
            "face_limit",
            "speech",
            "speech_source",
            "speech_limit",
        ],
        // The faces are fitted onto the HD models and read the speech tracks: the figure
        // segments and the models flag stay relevant.
        StageId::Faces => &[
            "textures",
            "upscale",
            "allow_cpu_upscale",
            "strict_upscale",
            "texture_pack",
            "texture_pack_2",
            "placed",
            "recreate_hd_sources",
            "keep_hd_sources",
            "videos",
            "cutscenes",
            "audio",
            "music_pack",
            "hd_textures",
            "remove_hrt_patches",
            "soundtrack",
            "pack",
            "speech_source",
        ],
        StageId::Speech => &[
            "textures",
            "upscale",
            "allow_cpu_upscale",
            "strict_upscale",
            "texture_pack",
            "texture_pack_2",
            "placed",
            "recreate_hd_sources",
            "keep_hd_sources",
            "models",
            "model_pack",
            "figure_segments",
            "videos",
            "cutscenes",
            "audio",
            "music_pack",
            "hd_textures",
            "remove_hrt_patches",
            "soundtrack",
            "pack",
            "faces",
            "face_limit",
        ],
        // Audio and Soundtrack are the same output folder (one or the other is planned):
        // each keeps the other's choices relevant.
        StageId::Audio => &[
            "textures",
            "upscale",
            "allow_cpu_upscale",
            "strict_upscale",
            "texture_pack",
            "texture_pack_2",
            "placed",
            "recreate_hd_sources",
            "keep_hd_sources",
            "models",
            "model_pack",
            "figure_segments",
            "videos",
            "cutscenes",
            "hd_textures",
            "remove_hrt_patches",
            "pack",
            "faces",
            "face_limit",
            "speech",
            "speech_source",
            "speech_limit",
        ],
        StageId::Soundtrack => &[
            "textures",
            "upscale",
            "allow_cpu_upscale",
            "strict_upscale",
            "texture_pack",
            "texture_pack_2",
            "placed",
            "recreate_hd_sources",
            "keep_hd_sources",
            "models",
            "model_pack",
            "figure_segments",
            "videos",
            "cutscenes",
            "hd_textures",
            "remove_hrt_patches",
            "pack",
            "faces",
            "face_limit",
            "speech",
            "speech_source",
            "speech_limit",
        ],
        StageId::Videos => &[
            "textures",
            "upscale",
            "allow_cpu_upscale",
            "strict_upscale",
            "texture_pack",
            "texture_pack_2",
            "placed",
            "recreate_hd_sources",
            "keep_hd_sources",
            "models",
            "model_pack",
            "figure_segments",
            "audio",
            "music_pack",
            "hd_textures",
            "remove_hrt_patches",
            "soundtrack",
            "pack",
            "faces",
            "face_limit",
            "speech",
            "speech_source",
            "speech_limit",
        ],
        StageId::Pack => &[
            "textures",
            "upscale",
            "allow_cpu_upscale",
            "strict_upscale",
            "texture_pack",
            "texture_pack_2",
            "placed",
            "recreate_hd_sources",
            "keep_hd_sources",
            "models",
            "model_pack",
            "figure_segments",
            "videos",
            "cutscenes",
            "audio",
            "music_pack",
            "hd_textures",
            "remove_hrt_patches",
            "soundtrack",
            "faces",
            "face_limit",
            "speech",
            "speech_source",
            "speech_limit",
        ],
    }
}

/// One stage of a run.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum StageId {
    Install,
    /// The mods: the included mod, the mods folder's registration in `mods.json` and the
    /// manifest's record of the set (`crate::mods`). It runs on every Apply (it is cheap), and
    /// reports "up to date" when the set did not change.
    Mods,
    /// The editor's `resources\` folder: the readable Lua text and the original maps (crate::resources_stage).
    Resources,
    /// The downloaded OpenForce packs, placed as they are (crate::packs).
    Packs,
    Textures,
    HdTextures,
    Models,
    /// The modelled faces (`<gamedata>/faces`), after the HD models: they are the fitter's hosts.
    Faces,
    /// One speech language imported into `<install>/languages/<tag>` (crate::speech).
    Speech,
    Audio,
    Soundtrack,
    Videos,
    /// Last: the data folders into .ofpak files (crate::pack).
    Pack,
}

impl StageId {
    /// The stage's name in the setup manifest and the timing record.
    pub fn key(self) -> &'static str {
        match self {
            StageId::Install => "install",
            StageId::Mods => "mods",
            StageId::Resources => "resources",
            StageId::Packs => "packs",
            StageId::Textures => "textures",
            StageId::HdTextures => "hd_textures",
            StageId::Models => "models_hd",
            StageId::Faces => "faces",
            StageId::Speech => "speech",
            StageId::Audio => "sound",
            StageId::Soundtrack => "soundtrack",
            StageId::Videos => "videos",
            StageId::Pack => "pack",
        }
    }

    /// The stage in the window.
    pub fn label(self) -> &'static str {
        match self {
            StageId::Install => "Copying the game",
            StageId::Mods => "Mods",
            StageId::Resources => "Editor resources (scripts, maps)",
            StageId::Packs => "Placing the downloaded packs",
            StageId::Textures => "Textures",
            StageId::HdTextures => "HD textures",
            StageId::Models => "HD models",
            StageId::Faces => "Faces",
            StageId::Speech => "Importing the speech",
            StageId::Audio => "Audio",
            StageId::Soundtrack => "Soundtrack",
            StageId::Videos => "Videos",
            StageId::Pack => "Packing the data folders",
        }
    }

    /// Whether it runs on the GPU/upscale lane (else one of the CPU workers).
    pub fn gpu(self) -> bool {
        matches!(self, StageId::Textures | StageId::HdTextures)
    }

    /// The expected seconds of a stage with no record: the owner's install on this machine, the
    /// full run of 11-09 (`docs/spec/SETUP-01-INSTALL.md`). Audio was measured with the 210-track
    /// music pack; videos with the H.264 transcode (232 s of encoding, about five minutes with the
    /// crop passes; `docs/spec/VIDEO-01.md` VIDEO-01-06).
    pub fn default_seconds(self) -> f64 {
        match self {
            StageId::Install => 55.0,
            // A mod-list reconciliation: a few folder reads and one small JSON write.
            StageId::Mods => 2.0,
            // 10.5k small .lua files and the 166 maps, 97.5 MB written once: a bare copy (30 s);
            // the shared machine of 2026-11-25 took 291 s (SETUP-01-17).
            StageId::Resources => 30.0,
            // Unpacking a 7z of the HD textures (4.5 GB) on an SSD.
            StageId::Packs => 150.0,
            StageId::Textures => 335.0,
            StageId::Models => 120.0,
            // FACE-02 handover 3.1: tracks and rigs in minutes, ~170 heads in 25-31 min on 3 threads.
            StageId::Faces => 1800.0,
            StageId::Audio | StageId::Soundtrack => 1040.0,
            // One language's speech: 12.1k clips, 876.7 MiB of MP3 -> Opus (SETUP-01-16).
            StageId::Speech => 600.0,
            // The HD set's own conversion, or the grounds' repair of an installed pack (round 29):
            // 238 grounds took 1 h 45 min on the owner's machine (95 min CPU Lanczos and 105 min
            // GPU), the pack's rewrite included - about 26 s a ground.
            StageId::HdTextures => 6_300.0,
            StageId::Videos => 300.0,
            // Measured on the owner's install: see docs/spec/SETUP-01-INSTALL.md (pack timing).
            StageId::Pack => 240.0,
        }
    }
}

/// The folder the loose mesh tree is unpacked into.
pub const WORK_DIR: &str = ".work";

/// The encode of the generated HD sources into `<gamedata>/textures_hd/*.ktx2`, in expected
/// seconds: 4,149 sources in 91 min on the owner's machine (`docs/spec/PERF-01.md`, the owner
/// folder force re-converted) - decoding each PNG, building its mips and BC7-encoding it.
const ENCODE_SECONDS: f64 = 5_460.0;

/// The folders the model converter reads, unpacked from the install's paks.
const LOOSE_FOLDERS: [&str; 3] = ["mesh", "skinning", "animation"];
/// The cutscenes the install ships (`videos/<stem>.bik`).
pub const CUTSCENES: [&str; 7] = [
    "intro", "intro2", "intro3", "credits", "extro", "extro2", "extro3",
];

/// What a run was asked to do.
#[derive(Clone, Debug)]
pub struct Settings {
    /// The original game (read only).
    pub original: PathBuf,
    /// The install location: the self-contained copy, with its game folder inside.
    pub location: PathBuf,
    pub plan: Plan,
    /// Record the copy and its game folder in the game's settings file.
    pub record_settings: bool,
    /// Print what each stage would do and change nothing (`--dry-run`).
    pub dry_run: bool,
    /// The settings file to record into (`None`: the player's own).
    pub config: Option<PathBuf>,
}

impl Settings {
    /// The converted output goes straight into the install root (no `gamedata` level).
    pub fn gamedata(&self) -> PathBuf {
        self.location.clone()
    }
}

/// Where a stage is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StageState {
    Waiting,
    Running,
    Done,
    Failed,
    Stopped,
}

/// What a stage reported of its own work: the HD source upscale counts its **input pixels**, so
/// the estimate can follow what it actually costs instead of how many files it has.
#[derive(Clone, Debug, PartialEq)]
pub struct StageWork {
    /// The work planned and done, in input megapixels.
    pub work: crate::timing::Work,
    /// The number of sources the work is (the stage's own count).
    pub textures: usize,
    /// The unit that did it: whether it was the GPU (Real-ESRGAN), and the backend in one line.
    pub gpu: bool,
    pub machine: String,
}

/// One stage's line.
#[derive(Clone, Debug, PartialEq)]
pub struct StageUpdate {
    pub id: StageId,
    pub state: StageState,
    /// 0..=1 of this stage.
    pub fraction: f64,
    pub line: String,
    /// Seconds the stage took (set when it ends).
    pub seconds: Option<f64>,
    /// The stage's work and its unit, when it reports them (the upscale); `None` for a stage
    /// that counts items only.
    pub work: Option<StageWork>,
}

/// What the workers report to the window.
#[derive(Clone, Debug, PartialEq)]
pub enum Message {
    /// A line for the log.
    Status(String),
    /// A stage moved.
    Stage(StageUpdate),
    /// The run is over.
    Done(Outcome),
}

/// How the run ended.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    pub cancelled: bool,
    /// Stages that finished, in the order they did, with their seconds.
    pub stages: Vec<(String, f64)>,
    /// Output files an earlier run wrote and this one removed.
    pub removed: usize,
    /// The failure lines (bounded).
    pub failures: Vec<String>,
    /// The last summary line.
    pub summary: String,
    /// The whole run's seconds.
    pub seconds: f64,
    /// The game's exe in the install location, set when the run finished without a failure: the
    /// report ends by telling the player to start it.
    pub start: Option<PathBuf>,
}

impl Outcome {
    /// The one line a report ends with.
    pub fn headline(&self) -> String {
        if self.cancelled {
            return format!(
                "stopped: {} stage(s) finished; run again to continue",
                self.stages.len()
            );
        }
        let failed = if self.failures.is_empty() {
            String::new()
        } else {
            format!(", {} failure(s)", self.failures.len())
        };
        let start = match (&self.start, self.failures.is_empty()) {
            // A package's program is not a file the player starts: the application is.
            (Some(exe), true) if exe.parent().is_some_and(sf_install::is_package_dir) => {
                ". To play, start OpenForce (or press Play)".to_string()
            }
            (Some(exe), true) => format!(". To play, start {}", exe.display()),
            _ => String::new(),
        };
        format!(
            "done in {}: {} stage(s), {} output(s) removed{}{}",
            crate::timing::words(self.seconds),
            self.stages.len(),
            self.removed,
            failed,
            start
        )
    }
}

/// The CPU workers a run uses: a small share of the machine, so it stays usable.
pub fn cpu_workers() -> usize {
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    if cores >= 8 {
        3
    } else if cores >= 4 {
        2
    } else {
        1
    }
}

/// The threads of the textures lane's own pool (half the machine).
fn texture_threads() -> usize {
    let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
    (cores / 2).max(1)
}

/// A run on its worker threads.
pub struct Job {
    rx: Receiver<Message>,
    cancel: Arc<AtomicBool>,
    pub started: Instant,
    pub workers: usize,
}

impl Job {
    /// Start the run; the window polls [`Job::poll`] every frame.
    pub fn start(settings: Settings) -> R<Job> {
        let (tx, rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let worker_cancel = Arc::clone(&cancel);
        let workers = cpu_workers();
        lower_priority();
        // The audio converter runs on rayon's global pool: bound it to a quarter of the machine
        // (the textures lane has its own pool). A pool built earlier in this process stays.
        let cores = std::thread::available_parallelism().map_or(4, |n| n.get());
        let _ = rayon::ThreadPoolBuilder::new()
            .num_threads((cores / 4).max(1))
            .build_global();
        std::thread::Builder::new()
            .name("openforce-setup-job".to_string())
            .spawn(move || {
                let started = Instant::now();
                let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    run(settings, &tx, &worker_cancel, workers)
                }));
                let mut outcome = match outcome {
                    Ok(outcome) => outcome,
                    Err(_) => Outcome {
                        summary: "the installation stopped on an internal error".to_string(),
                        failures: vec!["internal error (see the log)".to_string()],
                        ..Outcome::default()
                    },
                };
                outcome.seconds = started.elapsed().as_secs_f64();
                outcome.summary = outcome.headline();
                let _ = tx.send(Message::Status(outcome.summary.clone()));
                // The receiver is gone when the window closed mid-run: nothing to tell.
                let _ = tx.send(Message::Done(outcome));
            })
            .map_err(|e| err_io("start the installation thread", e))?;
        Ok(Job {
            rx,
            cancel,
            started: Instant::now(),
            workers,
        })
    }

    /// Everything the workers reported since the last poll.
    pub fn poll(&self) -> Vec<Message> {
        self.rx.try_iter().collect()
    }

    /// Ask every running stage to stop after the batch it is in.
    pub fn cancel(&self) {
        self.cancel.store(true, Ordering::Relaxed);
    }

    /// Whether the run was asked to stop.
    pub fn cancelling(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }
}

/// Run below normal priority: the conversions use many cores for many minutes, and the player's
/// machine must stay usable. Child processes (ffmpeg) inherit the class.
#[cfg(windows)]
fn lower_priority() {
    use windows_sys::Win32::System::Threading::{
        GetCurrentProcess, SetPriorityClass, BELOW_NORMAL_PRIORITY_CLASS,
    };
    // SAFETY: the pseudo-handle of the current process is always valid.
    unsafe {
        SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
    }
}

#[cfg(not(windows))]
fn lower_priority() {}

fn err_io(what: &str, e: impl std::fmt::Display) -> Error {
    Error::new(ErrorKind::Io).context(format!("{what}: {e}"))
}

/// What the stage threads share.
struct Shared {
    settings: Settings,
    tx: Sender<Message>,
    cancel: Arc<AtomicBool>,
    manifest: Mutex<Manifest>,
    /// The setup's record as this run found it (`openforce-setup.json`), before this run's
    /// version and fingerprint were stamped on it: a stage's tool and settings that still match
    /// it may treat its outputs as current even when the converter's own record is missing (an
    /// install packed before the records were embedded, `docs/spec/ASSETS-04-PACK.md`).
    previous: Manifest,
    outcome: Mutex<Outcome>,
    /// The copy's result once it ended (`Some(true)`: complete).
    install_done: (Mutex<Option<bool>>, Condvar),
    /// The finished stages' seconds, for the timing record.
    timings: Mutex<Vec<(String, f64)>>,
    /// The stages that ended (done, failed or stopped): what a later stage waits for.
    ended: (Mutex<Vec<StageId>>, Condvar),
}

impl Shared {
    fn new(
        settings: Settings,
        tx: Sender<Message>,
        cancel: Arc<AtomicBool>,
        manifest: Manifest,
        previous: Manifest,
    ) -> Shared {
        Shared {
            settings,
            tx,
            cancel,
            manifest: Mutex::new(manifest),
            previous,
            outcome: Mutex::new(Outcome::default()),
            install_done: (Mutex::new(None), Condvar::new()),
            timings: Mutex::new(Vec::new()),
            ended: (Mutex::new(Vec::new()), Condvar::new()),
        }
    }

    /// Whether this run only plans (`--dry-run`): nothing is written.
    fn dry(&self) -> bool {
        self.settings.dry_run
    }

    /// Whether the setup's record for this stage still describes the current install, tool and
    /// settings. Converters use it only to interpret evidence they already hold per output; it is
    /// never an all-or-nothing skip.
    fn stage_current(&self, stage: &str, tool: &str, settings: &str) -> bool {
        let Some(record) = self.previous.stage(stage) else {
            return false;
        };
        let fingerprint_unchanged = !self.previous.install_fingerprint.is_empty()
            && self
                .manifest
                .lock()
                .is_ok_and(|m| m.install_fingerprint == self.previous.install_fingerprint);
        fingerprint_unchanged && record.tool == tool && record.settings == settings
    }

    /// The outputs a stage's record lists that this run may treat as current: the setup's own
    /// record of that stage, when the install is the one that record was made from and the
    /// stage's tool and settings are unchanged. Empty otherwise (every output is then decided by
    /// the converter's own per-file record, or remade).
    fn trusted(&self, stage: &str, tool: &str, settings: &str) -> Vec<String> {
        if !self.stage_current(stage, tool, settings) {
            return Vec::new();
        }
        self.previous
            .stage(stage)
            .map(|record| record.outputs.clone())
            .unwrap_or_default()
    }

    fn mark_ended(&self, id: StageId) {
        let (lock, cvar) = &self.ended;
        // A poisoned lock (a stage panicked while holding it) still records the end: the
        // waiter must wake either way (audit 2026-12-12, "A panic in a setup stage hangs the
        // whole install forever").
        let mut ended = lock.lock().unwrap_or_else(|e| e.into_inner());
        if !ended.contains(&id) {
            ended.push(id);
        }
        drop(ended);
        cvar.notify_all();
    }

    /// Wait until `id` ended (the caller knows it is queued ahead, so this cannot starve).
    /// A timed wait re-checks the cancel flag, so Stop releases the wait even if the stage
    /// it waits for never ends; the caller then sees `cancelled()` and stops.
    fn wait_ended(&self, id: StageId) {
        let (lock, cvar) = &self.ended;
        let mut ended = lock.lock().unwrap_or_else(|e| e.into_inner());
        while !ended.contains(&id) && !self.cancelled() {
            match cvar.wait_timeout(ended, std::time::Duration::from_millis(100)) {
                Ok((next, _)) => ended = next,
                Err(_) => return,
            }
        }
    }

    fn say(&self, line: String) {
        let _ = self.tx.send(Message::Status(line));
    }

    fn cancelled(&self) -> bool {
        self.cancel.load(Ordering::Relaxed)
    }

    fn mark_install(&self, ok: bool) {
        let (lock, cvar) = &self.install_done;
        let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
        *done = Some(ok);
        drop(done);
        cvar.notify_all();
    }

    /// Wait for the copy (a stage that converts from it). A timed wait re-checks the cancel
    /// flag, so Stop releases the wait even if the copy never ends; `false` then means the
    /// caller stops (it checks `cancelled()`) or reports the copy incomplete.
    fn wait_install(&self) -> bool {
        let (lock, cvar) = &self.install_done;
        let mut done = lock.lock().unwrap_or_else(|e| e.into_inner());
        while done.is_none() && !self.cancelled() {
            match cvar.wait_timeout(done, std::time::Duration::from_millis(100)) {
                Ok((next, _)) => done = next,
                Err(_) => return false,
            }
        }
        done.unwrap_or(false)
    }

    /// Record a stage's outputs in the setup manifest and save it.
    fn record(&self, stage: &str, tool: &str, settings: &str, check: &str, outputs: Vec<String>) {
        let gamedata = self.settings.gamedata();
        // A packed install's stage writes only the entries that were stale, so its scan of the
        // loose folder sees a subset of what the install serves. The previous record's outputs
        // that are still there (loose or in the folder's pack) stay listed, exactly as they were
        // when the pack stage restored the folder before a run.
        let mut outputs = outputs;
        let previous: Vec<String> = self
            .manifest
            .lock()
            .ok()
            .and_then(|m| m.stage(stage).map(|r| r.outputs.clone()))
            .unwrap_or_default();
        let mut packs: BTreeMap<String, Option<sf_pack::Archive>> = BTreeMap::new();
        for relative in previous {
            if outputs.contains(&relative) {
                continue;
            }
            let folder = relative.split('/').next().unwrap_or_default().to_string();
            let pack = packs.entry(folder.clone()).or_insert_with(|| {
                sf_pack::Archive::open(
                    gamedata.join(format!("{folder}.{}", sf_pack::PACK_EXTENSION)),
                )
                .ok()
            });
            let present = gamedata.join(&relative).is_file()
                || pack
                    .as_ref()
                    .is_some_and(|archive| archive.contains(&relative));
            if present {
                outputs.push(relative);
            }
        }
        outputs.sort();
        outputs.dedup();
        let Ok(mut manifest) = self.manifest.lock() else {
            return;
        };
        let removed = manifest.record(&gamedata, stage, tool, settings, check, outputs);
        if let Err(e) = manifest.save_if_changed(&gamedata) {
            self.fail(format!("manifest: {e}"));
        }
        if let Ok(mut outcome) = self.outcome.lock() {
            outcome.removed += removed;
        }
    }

    /// Remember the cutscene codec this run wrote, so the manifest names it.
    fn set_video_codec(&self, codec: &str) {
        let gamedata = self.settings.gamedata();
        let Ok(mut manifest) = self.manifest.lock() else {
            return;
        };
        if manifest.video_codec == codec {
            return;
        }
        manifest.video_codec = codec.to_string();
        if let Err(e) = manifest.save(&gamedata) {
            self.fail(format!("manifest: {e}"));
        }
    }

    fn fail(&self, line: String) {
        if let Ok(mut outcome) = self.outcome.lock() {
            if outcome.failures.len() < 50 {
                outcome.failures.push(line);
            }
        }
    }

    /// The outputs a stopped stage keeps: what it found plus the previous record's list, so a
    /// cancellation neither forgets a partial output nor prunes a finished one.
    fn keep_record(&self, stage: &str, stopped: bool, mut outputs: Vec<String>) -> Vec<String> {
        if stopped {
            if let Ok(manifest) = self.manifest.lock() {
                if let Some(previous) = manifest.stage(stage) {
                    outputs.extend(previous.outputs.iter().cloned());
                }
            }
            outputs.sort();
            outputs.dedup();
        }
        outputs
    }
}

/// A stage's progress, scaled into a part of its bar.
#[derive(Clone)]
struct Reporter {
    id: StageId,
    tx: Sender<Message>,
    from: f64,
    to: f64,
}

impl Reporter {
    fn new(id: StageId, tx: &Sender<Message>) -> Reporter {
        Reporter {
            id,
            tx: tx.clone(),
            from: 0.0,
            to: 1.0,
        }
    }

    /// The part `from..to` of this reporter's span.
    fn part(&self, from: f64, to: f64) -> Reporter {
        let span = self.to - self.from;
        Reporter {
            id: self.id,
            tx: self.tx.clone(),
            from: self.from + span * from,
            to: self.from + span * to,
        }
    }

    fn progress(&self, fraction: f64, line: String) {
        self.progress_work(fraction, line, None);
    }

    /// A progress line with the stage's own work, when it reports it (the upscale's pixels).
    fn progress_work(&self, fraction: f64, line: String, work: Option<StageWork>) {
        let fraction = self.from + (self.to - self.from) * fraction.clamp(0.0, 1.0);
        let _ = self.tx.send(Message::Stage(StageUpdate {
            id: self.id,
            state: StageState::Running,
            fraction,
            line,
            seconds: None,
            work,
        }));
    }

    fn state(&self, state: StageState, fraction: f64, line: String, seconds: Option<f64>) {
        let _ = self.tx.send(Message::Stage(StageUpdate {
            id: self.id,
            state,
            fraction,
            line,
            seconds,
            work: None,
        }));
    }

    /// A library watcher whose lines move this reporter: `span` places each library stage in
    /// it (`None`: not shown). A library line's work (an upscale's input pixels) and its machine
    /// travel with it, so the overall estimate can follow the running stage's own rate.
    fn watcher(
        &self,
        cancel: &Arc<AtomicBool>,
        span: impl Fn(Stage) -> Option<(f64, f64)> + Send + Sync + 'static,
    ) -> Watcher {
        let me = self.clone();
        Watcher::silent()
            .with_cancel(Arc::clone(cancel))
            .on_progress(move |p: Progress| {
                if let Some((from, to)) = span(p.stage) {
                    let work = (p.work > 0).then(|| StageWork {
                        work: crate::timing::Work {
                            done_mpx: p.done_work as f64 / 1_000_000.0,
                            total_mpx: p.work as f64 / 1_000_000.0,
                        },
                        textures: p.total,
                        gpu: p.machine.gpu,
                        machine: p.machine.label.clone(),
                    });
                    me.part(from, to).progress_work(
                        f64::from(p.fraction()),
                        format!(
                            "{}: {} of {} ({} written, {} current, {} failed)",
                            p.stage.label(),
                            p.done,
                            p.total,
                            p.written,
                            p.skipped,
                            p.failed
                        ),
                        work,
                    );
                }
            })
    }
}

/// The CPU workers' queue of a real run, the copy first: a stage that converts from the copy waits
/// for it. Every planned stage that is not on the textures lane and is not the closing `Pack` must
/// be here, or a real run leaves it waiting while the dry run (which walks the plan) does it.
const CPU_QUEUE: [StageId; 10] = [
    StageId::Install,
    // The mods: the included one and the mods folder's registration in the load list.
    StageId::Mods,
    // Cheap and independent of the copy's source (the original's `modding\` and `map\`).
    StageId::Resources,
    // The downloaded packs are copied in as they are; the faces' hosts may come from them.
    StageId::Packs,
    StageId::Speech,
    StageId::Models,
    StageId::Videos,
    StageId::Audio,
    StageId::Soundtrack,
    // Last: it waits for the copy and the HD models, and takes the longest.
    StageId::Faces,
];

/// The run: the copy and the conversions on their lanes, then the record.
fn run(
    settings: Settings,
    tx: &Sender<Message>,
    cancel: &Arc<AtomicBool>,
    workers: usize,
) -> Outcome {
    let say = |line: String| {
        let _ = tx.send(Message::Status(line));
    };
    say(format!("original game: {}", settings.original.display()));
    say(format!("install location: {}", settings.location.display()));
    if let Err(e) = crate::copy::check_location(&settings.original, &settings.location) {
        return Outcome {
            failures: vec![e.to_string()],
            ..Outcome::default()
        };
    }
    let gamedata = settings.gamedata();
    if !settings.dry_run {
        if let Err(e) = std::fs::create_dir_all(&gamedata) {
            return Outcome {
                failures: vec![format!("cannot create {}: {e}", gamedata.display())],
                ..Outcome::default()
            };
        }
    }
    // The mod that ships inside the setup (restored-content, every option off): written as one
    // package into <location>/mods and listed switched on for an install never offered it; an
    // entry the install has is the player's choice and stays (`crate::included`). Before the
    // manifest is read, so the record that it was offered is part of this run's own.
    if !settings.dry_run {
        match crate::included::install_default(&gamedata) {
            Ok(Some(line)) => say(format!("mods: {line}")),
            Ok(None) => {}
            Err(e) => say(format!(
                "warning: mods: the included mod could not be added: {e}"
            )),
        }
        // The extra recordings of the varied sounds: the program's own copy, renewed by a run.
        match crate::audio_extra::place(&gamedata) {
            Ok(Some(line)) => say(line),
            Ok(None) => {}
            Err(e) => say(format!(
                "warning: the extra recordings were not written: {e}"
            )),
        }
    }
    let mut manifest = Manifest::load(&gamedata);
    // The record as this run found it: a stage whose tool and settings still match may trust its
    // outputs while the converter's own record is missing (see `Shared::previous`).
    let previous = manifest.clone();
    let fingerprint = manifest::install_fingerprint(&settings.original);
    if !manifest.install_fingerprint.is_empty() && manifest.install_fingerprint != fingerprint {
        say(
            "the original game changed since the last run: only what changed is converted"
                .to_string(),
        );
    }
    manifest.format = manifest::FORMAT;
    manifest.setup_version = manifest::SETUP_VERSION.to_string();
    manifest.install = settings.original.display().to_string();
    manifest.install_fingerprint = fingerprint;
    // Write the record before any stage runs: the install stage leaves `data/` and `script/`
    // out of the copy when the game reads them from this original (SETUP-01-1), so the record
    // that names it must exist before the copy is skipped. The end of the run writes it again
    // with the stages' records.
    if !settings.dry_run {
        if let Err(e) = manifest.save(&gamedata) {
            return Outcome {
                failures: vec![format!("manifest: {e}")],
                ..Outcome::default()
            };
        }
    }

    // A lone setup completes the location first (the game, the editor, the face template, the
    // upscaler, the included mods the release zip carries), so the stages find them. It never
    // blocks the run: a failure is a line in the log and the stages that need a part say so.
    if !settings.dry_run && crate::missing::CAN_FETCH {
        if let Some(feed) = crate::missing::job_feed() {
            let here = crate::missing::here();
            let said = |line: &str| say(line.to_string());
            match crate::missing::fetch_missing(
                &crate::update::UreqHttp,
                feed,
                manifest::SETUP_VERSION,
                &gamedata,
                here.as_deref(),
                &|_, _| {},
                &said,
            ) {
                Ok(done) if !done.tag.is_empty() => say(done.line()),
                Ok(_) => {}
                Err(e) => say(format!(
                    "warning: could not download the missing programs: {e} (see {})",
                    crate::missing::release_page(manifest::SETUP_VERSION)
                )),
            }
        }
    }
    let stages = settings.plan.stages();
    let dry = settings.dry_run;
    // Which stages are already up to date: the plan is the one they last ran for (a stage's
    // signature covers the fields it reads), the original game did not change, and what they
    // wrote is still served. The mods stage always runs: it is cheap, and its work is the mod
    // set the player just changed.
    let install_unchanged = !previous.install_fingerprint.is_empty()
        && previous.install_fingerprint == manifest.install_fingerprint;
    let current = current_stages(
        &settings.plan,
        &previous,
        &settings.location,
        install_unchanged,
    );
    let to_run: Vec<StageId> = stages
        .iter()
        .copied()
        .filter(|id| !current.contains(id))
        .collect();
    let shared = Arc::new(Shared::new(
        settings,
        tx.clone(),
        Arc::clone(cancel),
        manifest,
        previous,
    ));
    // A stage waiting for the copy goes on when the copy is skipped as current.
    if current.contains(&StageId::Install) {
        shared.mark_install(true);
    }
    for id in &stages {
        Reporter::new(*id, tx).state(StageState::Waiting, 0.0, "waiting".to_string(), None);
    }
    for id in &current {
        Reporter::new(*id, tx).state(StageState::Done, 1.0, "up to date".to_string(), None);
        // An up-to-date stage has ended: a later stage waiting for it (the faces for the
        // models) must not wait for a run_stage that will never happen.
        shared.mark_ended(*id);
    }
    say(format!(
        "stages: {}{} (textures on their own lane, {} CPU worker(s) for the rest)",
        to_run
            .iter()
            .map(|s| s.key())
            .collect::<Vec<_>>()
            .join(", "),
        if current.is_empty() {
            String::new()
        } else {
            format!(
                "; up to date: {}",
                current
                    .iter()
                    .map(|s| s.key())
                    .collect::<Vec<_>>()
                    .join(", ")
            )
        },
        workers
    ));
    if dry {
        say("dry run: nothing is written; each stage says what it would do".to_string());
    }

    if dry {
        // One stage after another, in the plan's order, so the log reads as the plan of a run.
        for id in &to_run {
            run_stage(&shared, *id);
        }
    } else {
        let mut handles = Vec::new();
        // The texture lane: the install's textures, then the HD set (both write textures_hd, so one at a time).
        let lane: Vec<StageId> = [StageId::Textures, StageId::HdTextures]
            .into_iter()
            .filter(|s| to_run.contains(s))
            .collect();
        if !lane.is_empty() {
            let shared = Arc::clone(&shared);
            handles.push(std::thread::spawn(move || {
                for id in lane {
                    run_stage(&shared, id);
                }
            }));
        }
        // The CPU queue, the copy first: a stage that converts from the copy waits for it.
        let queue: Arc<Mutex<VecDeque<StageId>>> = Arc::new(Mutex::new(
            CPU_QUEUE
                .into_iter()
                .filter(|s| to_run.contains(s))
                .collect(),
        ));
        for _ in 0..workers {
            let shared = Arc::clone(&shared);
            let queue = Arc::clone(&queue);
            handles.push(std::thread::spawn(move || loop {
                let next = queue.lock().ok().and_then(|mut q| q.pop_front());
                let Some(id) = next else {
                    break;
                };
                run_stage(&shared, id);
            }));
        }
        for handle in handles {
            if handle.join().is_err() {
                shared.fail("a stage stopped on an internal error".to_string());
            }
        }

        // The packs come last: every folder is complete (or a stage failed and nothing is sealed).
        if to_run.contains(&StageId::Pack) {
            run_stage(&shared, StageId::Pack);
        }
    }

    if !dry {
        let kept = finish_scratch(&gamedata);
        if !kept.is_empty() {
            shared.say(format!(
                "kept {} in {} so the next run can resume (a step did not finish)",
                kept.join(", "),
                gamedata.join(WORK_DIR).display()
            ));
        }
    }
    let installed = shared
        .install_done
        .0
        .lock()
        .ok()
        .and_then(|d| *d)
        .unwrap_or(false);
    let settings = &shared.settings;
    if settings.record_settings && installed && !dry {
        // The game reads the settings file beside its own exe, which is in the install location,
        // not beside this setup (the release folder): an unnamed file is `<location>\openforce.cfg`.
        // The per-user file of the older layout is copied there once (as the game itself does at
        // its first start) and never written.
        let legacy = sf_install::legacy_config_path();
        // A packaged game reads the per-user file instead (`SETUP-01-21`).
        let home = sf_install::exe_dir()
            .filter(|dir| sf_install::is_package_dir(dir))
            .map_or_else(
                || settings.location.clone(),
                |dir| sf_install::state_dir(&dir),
            );
        let (config, adopt) = settings_target(settings.config.as_deref(), &home, legacy.as_deref());
        if let Some(legacy) = adopt {
            match sf_install::adopt_settings(&config, &legacy) {
                Ok(_) => shared.say(format!(
                    "copied your settings {} to {} (the original file is not changed)",
                    legacy.display(),
                    config.display()
                )),
                Err(e) => shared.say(format!(
                    "could not copy your settings {} to {}: {e}",
                    legacy.display(),
                    config.display()
                )),
            }
        }
        // The copy is the game's install now: the original is never named again.
        match manifest::record_in_settings(&config, &settings.location, &gamedata) {
            Ok(()) => shared.say(format!(
                "recorded the install location in {}",
                config.display()
            )),
            Err(e) => shared.fail(format!("settings {}: {e}", config.display())),
        }
    }
    if !dry {
        let clean = !cancel.load(Ordering::Relaxed)
            && shared
                .outcome
                .lock()
                .map(|o| o.failures.is_empty())
                .unwrap_or(false);
        let saved = match shared.manifest.lock() {
            Ok(mut manifest) => {
                if clean {
                    // Every stage of this plan is current now: the next run skips the ones
                    // whose signature it does not change (the mods stage always runs).
                    for id in &stages {
                        let signature = if *id == StageId::Mods {
                            manifest
                                .stage(StageId::Mods.key())
                                .map(|r| r.settings.clone())
                                .unwrap_or_default()
                        } else {
                            shared.settings.plan.stage_signature(*id)
                        };
                        manifest.stage_plan.insert(id.key().to_string(), signature);
                    }
                    // A stage this plan no longer has drops its signature.
                    manifest
                        .stage_plan
                        .retain(|key, _| stages.iter().any(|id| id.key() == key));
                } else {
                    // An interrupted or failed run leaves no claim that its stages are current.
                    manifest.stage_plan.clear();
                }
                manifest.save(&gamedata)
            }
            Err(_) => Ok(()),
        };
        if let Err(e) = saved {
            shared.fail(format!("manifest: {e}"));
        }
        // The timing record: only the stages that finished (a stopped stage's time means nothing).
        let mut timings = crate::timing::Timings::load(&settings.location);
        if let Ok(done) = shared.timings.lock() {
            for (key, seconds) in done.iter() {
                timings.add(key, *seconds);
            }
        }
        if let Err(e) = timings.save(&settings.location) {
            shared.say(format!("could not save the timing record: {e}"));
        }
    }
    let mut outcome = shared.outcome.lock().map(|o| o.clone()).unwrap_or_default();
    outcome.cancelled = cancel.load(Ordering::Relaxed);
    // A finished install tells the player what to start: the game that plays the location.
    let exe = crate::launcher::game_path(&settings.location, sf_install::exe_dir().as_deref());
    if installed && !outcome.cancelled && outcome.failures.is_empty() && exe.is_file() {
        outcome.start = Some(exe);
    }
    outcome
}

/// Run one stage with its bar's states, its timing and its failure lines.
fn run_stage(shared: &Arc<Shared>, id: StageId) {
    run_stage_guarded(shared, id, || run_stage_inner(shared, id));
}

/// [`run_stage`]'s guard around the stage body: a panicking stage is a failed stage, not a
/// dead worker. The panic becomes the stage's Failed state and a failure line (what the
/// window shows, as for an ordinary error), the copy (if this is the install stage) is
/// marked incomplete, and the stage always ends (`mark_ended`), so a stage waiting on it
/// wakes and finds the failure instead of waiting forever, and the worker thread goes on
/// with the queue (audit 2026-12-12, "A panic in a setup stage hangs the whole install
/// forever").
fn run_stage_guarded(shared: &Arc<Shared>, id: StageId, inner: impl FnOnce()) {
    let panicked = std::panic::catch_unwind(std::panic::AssertUnwindSafe(inner)).is_err();
    if panicked {
        let line = format!("{} stopped on an internal error", id.label());
        Reporter::new(id, &shared.tx).state(StageState::Failed, 0.0, line.clone(), None);
        shared.fail(line.clone());
        shared.say(line);
        if id == StageId::Install {
            shared.mark_install(false);
        }
    }
    shared.mark_ended(id);
}

fn run_stage_inner(shared: &Arc<Shared>, id: StageId) {
    let reporter = Reporter::new(id, &shared.tx);
    if shared.cancelled() {
        reporter.state(StageState::Stopped, 0.0, "not started".to_string(), None);
        if id == StageId::Install {
            shared.mark_install(false);
        }
        return;
    }
    reporter.state(StageState::Running, 0.0, "starting".to_string(), None);
    let started = Instant::now();
    let result = match id {
        StageId::Install => install(shared, &reporter),
        StageId::Mods => mods_stage(shared, &reporter),
        StageId::Resources => resources(shared, &reporter),
        StageId::Packs => place_packs(shared, &reporter),
        StageId::Textures => textures(shared, &reporter),
        StageId::HdTextures => hd_textures(shared, &reporter),
        StageId::Models => models(shared, &reporter),
        StageId::Faces => faces(shared, &reporter),
        StageId::Speech => speech(shared, &reporter),
        StageId::Audio => audio(shared, &reporter),
        StageId::Soundtrack => soundtrack(shared, &reporter),
        StageId::Videos => videos(shared, &reporter),
        StageId::Pack => pack(shared, &reporter),
    };
    let seconds = started.elapsed().as_secs_f64();
    match result {
        Ok(Ended::Finished(line)) => {
            reporter.state(StageState::Done, 1.0, line, Some(seconds));
            if let Ok(mut outcome) = shared.outcome.lock() {
                outcome.stages.push((id.key().to_string(), seconds));
            }
            if let Ok(mut timings) = shared.timings.lock() {
                timings.push((shared.settings.plan.cost_key(id), seconds));
            }
            shared.say(format!(
                "{}: done in {}",
                id.label(),
                crate::timing::words(seconds)
            ));
        }
        Ok(Ended::Stopped) => {
            reporter.state(
                StageState::Stopped,
                0.0,
                "stopped".to_string(),
                Some(seconds),
            );
        }
        Ok(Ended::Partial(line)) => {
            reporter.state(StageState::Failed, 1.0, line.clone(), Some(seconds));
            shared.fail(format!("{}: {line}", id.label()));
        }
        Err(e) => {
            reporter.state(StageState::Failed, 0.0, e.to_string(), Some(seconds));
            shared.fail(format!("{}: {e}", id.label()));
            shared.say(format!("{} failed: {e}", id.label()));
        }
    }
    if id == StageId::Install {
        // Whatever happened, a stage waiting for the copy may go on (and finds out).
        let ok = shared
            .outcome
            .lock()
            .map(|o| o.stages.iter().any(|(k, _)| k == "install"))
            .unwrap_or(false);
        shared.mark_install(ok);
    }
}

/// How a stage ended.
enum Ended {
    /// Finished, with its closing line.
    Finished(String),
    /// Stopped by the player.
    Stopped,
    /// Finished with failures (the line names them).
    Partial(String),
}

// --- the stages ----------------------------------------------------------------------------

/// The copy: the original's game files, then OpenForce's programs, then the **base pack** (the
/// original's PAK entries, which the game reads where it read the paks), then the folders the
/// pack made redundant are removed.
fn install(shared: &Shared, rep: &Reporter) -> R<Ended> {
    let settings = &shared.settings;
    let plan =
        crate::copy::plan_install(&settings.original, &settings.location, settings.plan.videos);
    // SETUP-01-1: what the install does not carry because the game reads it from the original.
    if !plan.shared.is_empty() {
        let files: usize = plan.shared.iter().map(|dir| dir.files).sum();
        let bytes = plan.shared_bytes();
        shared.say(format!(
            "shared: {} read from the original ({} file(s), {:.2} GiB not copied)",
            plan.shared
                .iter()
                .map(|dir| format!("{}/", dir.name))
                .collect::<Vec<_>>()
                .join(" and "),
            files,
            bytes as f64 / f64::from(1u32 << 30)
        ));
    }
    let mut items = plan.items;
    if let Some(here) = sf_install::exe_dir() {
        items.extend(crate::copy::plan_programs(&here, &settings.location));
    }
    let total_bytes: u64 = items.iter().map(|i| i.size).sum();
    shared.say(format!(
        "copying the game: {} file(s), {:.1} GiB",
        items.len(),
        total_bytes as f64 / f64::from(1u32 << 30)
    ));
    if shared.dry() {
        let stale: Vec<&crate::copy::Item> = items
            .iter()
            .filter(|item| !crate::copy::current(item))
            .collect();
        let stale_bytes: u64 = stale.iter().map(|item| item.size).sum();
        shared.say(format!(
            "copying the game (dry): {} of {} file(s), {:.2} GiB would be copied",
            stale.len(),
            items.len(),
            stale_bytes as f64 / f64::from(1u32 << 30)
        ));
        let base = crate::pack::base_would(
            &settings.original,
            &settings.location,
            pack_stamp(shared, "base").as_deref(),
        );
        let line = match base {
            crate::pack::Would::Nothing => "the original has no pak/ folder".to_string(),
            crate::pack::Would::Current { files } => {
                format!("base pack: current ({files} entries)")
            }
            crate::pack::Would::Repack { files } => {
                format!("base pack: would be written ({files} entries)")
            }
        };
        shared.say(format!("base pack (dry): {line}"));
        return Ok(Ended::Finished(format!(
            "(dry run) {} file(s) to copy; {line}",
            stale.len()
        )));
    }
    let copied = crate::copy::run(&items, &shared.cancel, &|done, total| {
        rep.progress(
            if total == 0 {
                1.0
            } else {
                done as f64 / total as f64
            },
            format!(
                "{:.2} of {:.2} GiB",
                done as f64 / f64::from(1u32 << 30),
                total as f64 / f64::from(1u32 << 30)
            ),
        );
    });
    if copied.cancelled {
        return Ok(Ended::Stopped);
    }
    let line = format!(
        "{} file(s): {} copied ({:.2} GiB), {} already current",
        copied.files,
        copied.copied,
        copied.bytes as f64 / f64::from(1u32 << 30),
        copied.current
    );
    // A file the original ships broken is a warning (docs/INSTALL.md); so is the setup's own
    // programme: it is the install's updater, and the copy may be the very image that is running
    // this stage. A warning never fails the stage, because a failed stage makes the pack stage
    // leave every data folder loose.
    let mut failed = 0usize;
    for failure in &copied.failed {
        if crate::copy::is_setup_programme(failure) {
            shared.say(format!(
                "warning: copy failed: {} (the setup programme; the install keeps the copy it had \
                 - start it again to update it)",
                failure.describe()
            ));
        } else {
            failed += 1;
            shared.say(format!("copy failed: {}", failure.describe()));
        }
    }
    if failed > 0 {
        return Ok(Ended::Partial(format!("{line}; {failed} failed")));
    }
    // The base pack: everything the original's PAK archives served, one archive. The game reads
    // it wherever it mounted the paks, so the install needs no `pak/` folder at all, and a re-run
    // reads the original again (it is never copied). Written and verified before anything is
    // removed; a failure leaves the tree as it was.
    let base_line = match crate::pack::pack_base(
        &settings.original,
        &settings.location,
        pack_stamp(shared, "base").as_deref(),
        &mut |n| {
            rep.progress(0.0, format!("base.ofpak: {n} bytes"));
            !shared.cancelled()
        },
    ) {
        Ok(Some(packed)) => {
            let mut say = format!(
                "base pack: {} entries, {:.2} GiB -> {:.2} GiB",
                packed.files,
                packed.original_bytes as f64 / f64::from(1u32 << 30),
                packed.pack_bytes as f64 / f64::from(1u32 << 30)
            );
            if packed.pruned > 0 {
                say.push_str(&format!(
                    " ({} entry(ies) a converted pack serves left out)",
                    packed.pruned
                ));
            }
            if let Ok(archive) =
                sf_pack::Archive::open(sf_assets::gamedata::base_pack_path(&settings.location))
            {
                let (removed, kept) = crate::pack::remove_covered(&settings.location, &archive);
                if !removed.is_empty() {
                    say.push_str(&format!("; removed {}", removed.join(", ")));
                }
                for line in kept {
                    say.push_str(&format!("; kept {line}"));
                }
            }
            shared.say(say.clone());
            say
        }
        Ok(None) => {
            shared.say("base pack: the original has no pak/ folder".to_string());
            String::new()
        }
        Err(_) if shared.cancelled() => return Ok(Ended::Stopped),
        Err(e) => {
            shared.say(format!("base pack: not written: {e}"));
            format!("; the base pack failed: {e}")
        }
    };
    if !sf_install::is_install(&settings.location) {
        return Ok(Ended::Partial(format!(
            "{line}{base_line}; the location holds neither pak/ nor base.ofpak"
        )));
    }
    Ok(Ended::Finished(format!("{line}{base_line}")))
}

/// The mods stage's tool tag: the rule it writes (one source per mod id).
const MODS_TOOL: &str = "mods/1";

/// The mods: the mods folder registered in `mods.json` (one entry per id, the folder winning
/// over a package of the same id - `sf_mod::Inventory`) and the setup manifest's record of the
/// set. The included mod is added before the manifest is read (`crate::included`), so its entry
/// is part of what this stage sees. It always runs; when the set did not change it says so.
fn mods_stage(shared: &Shared, rep: &Reporter) -> R<Ended> {
    let root = shared.settings.gamedata();
    if shared.dry() {
        return Ok(Ended::Finished(
            "(dry run) the mods folder would be registered in mods.json and recorded".to_string(),
        ));
    }
    let inventory = sf_mod::Inventory::read(&root)
        .map_err(|e| Error::new(ErrorKind::Schema).context(format!("mods: {e}")))?;
    let mut lines: Vec<String> = inventory.notes.clone();
    // `to_list(root)` writes each path relative to the install (MODREPO-01-76, sf-mod),
    // as the setup's import does; an absolute path is only kept when it cannot be made
    // relative.
    let wanted = inventory.to_list(&root);
    let on_disk = LoadList::load(&root)
        .map_err(|e| Error::new(ErrorKind::Schema).context(format!("mods: {e}")))?
        .unwrap_or_default();
    if wanted != on_disk {
        wanted
            .save(&root)
            .map_err(|e| Error::new(ErrorKind::Io).context(format!("mods: {e}")))?;
        lines.push(format!(
            "mods.json written: {} mod(s), one entry per id",
            wanted.entries.len()
        ));
    }
    let fingerprint = mods_fingerprint(&inventory, &wanted);
    let recorded = shared
        .previous
        .stage(StageId::Mods.key())
        .map(|r| r.settings.clone())
        .unwrap_or_default();
    shared.record(StageId::Mods.key(), MODS_TOOL, &fingerprint, "", Vec::new());
    rep.progress(1.0, "the mod set is registered".to_string());
    let line = if recorded == fingerprint {
        "up to date".to_string()
    } else {
        format!(
            "{} mod source(s) registered (set {})",
            wanted.entries.len(),
            fingerprint.get(..8).unwrap_or(&fingerprint)
        )
    };
    Ok(Ended::Finished(if lines.is_empty() {
        line
    } else {
        format!("{line}: {}", lines.join("; "))
    }))
}

/// The identity of a mod set: the list that loads and, per source, its id, switch, shape and
/// version. An edit inside a mod's files is not part of it (the game reads those files
/// directly); adding, removing, switching or repointing one is.
fn mods_fingerprint(inventory: &sf_mod::Inventory, list: &LoadList) -> String {
    let mut text = list.to_json();
    for entry in &inventory.entries {
        text.push_str(&format!(
            "{}\0{}\0{}\0{}\n",
            entry.id,
            entry.enabled,
            entry.package,
            entry.version()
        ));
    }
    format!("{:016x}", sf_core::hash::fnv1a64(text.as_bytes()))
}

/// The `pack-info.json` text a folder's pack carries (`None`: the folder has no pack of ours to
/// stamp). The three downloaded kinds take the stamp of the stage that made their content
/// (`packs::stamp_from_manifest`); the setup's own folders (`base`, `videos`, `textures`,
/// `audio`, `map`) name the setup programme, so any pack made here says what wrote it.
fn pack_stamp(shared: &Shared, folder: &str) -> Option<String> {
    let version = env!("CARGO_PKG_VERSION").to_string();
    let kind = crate::packs::Kind::ALL
        .into_iter()
        .find(|k| k.folder() == folder);
    let stamp = match kind {
        Some(kind) => {
            let manifest = shared
                .manifest
                .lock()
                .map(|m| m.clone())
                .unwrap_or_default();
            let mut stamp = crate::packs::stamp_from_manifest(&manifest, kind)?;
            if stamp.tool.is_empty() {
                stamp.tool = kind.shipped_tool();
            }
            stamp.setup_version = version.clone();
            stamp
        }
        None => crate::packs::Stamp {
            tool: format!("openforce-setup {version}"),
            settings: String::new(),
            setup_version: version,
        },
    };
    Some(crate::packs::stamp_json(folder, &stamp))
}

/// The downloaded OpenForce packs: each .ofpak is placed into the install as it is (from a .7z,
/// a .zip or a file), checked, and recorded in the setup manifest as that stage's output, so the
/// stage's own converter is not run for it.
fn place_packs(shared: &Shared, rep: &Reporter) -> R<Ended> {
    let settings = &shared.settings;
    let packs = &settings.plan.placed;
    if shared.dry() {
        for pack in packs {
            shared.say(format!(
                "{} (dry): {} would be placed as it is",
                pack.kind.label(),
                pack.origin.describe()
            ));
        }
        return Ok(Ended::Finished(format!(
            "(dry run) {} pack(s) would be placed",
            packs.len()
        )));
    }
    let count = packs.len().max(1) as f64;
    let mut lines = Vec::new();
    for (at, pack) in packs.iter().enumerate() {
        let part = rep.part(at as f64 / count, (at + 1) as f64 / count);
        let label = pack.kind.label();
        shared.say(format!("{label}: placing {}", pack.origin.describe()));
        let result = crate::packs::place(pack, &settings.location, &shared.cancel, &|f, text| {
            part.progress(f, format!("{label}: {text}"));
        });
        match result {
            Ok(crate::packs::Outcome::Stopped) => return Ok(Ended::Stopped),
            Ok(crate::packs::Outcome::Placed(done)) => {
                shared.say(format!(
                    "{label}: {} placed ({} files, {:.2} GiB), stamp {}",
                    pack.kind.file(),
                    done.entries,
                    done.bytes as f64 / f64::from(1u32 << 30),
                    done.tool
                ));
                // A ready-made HD pack gets its per-output record written **into the pack** at
                // placement (owner 2026-11-27): without it no rule can name an output and the
                // stage record had `outputs: 0`. The record names each shipped source and hash,
                // the placed upscaler id and an honest mask-rule version.
                if pack.kind == crate::packs::Kind::TexturesHd {
                    let gamedata = settings.gamedata();
                    match sfkit::hdrepair::adopt_placed_hd_pack(
                        &gamedata,
                        &settings.original,
                        &done.tool,
                        &done.settings,
                        done.stamped,
                    ) {
                        Ok(report) => {
                            let entries =
                                report.get("entries").and_then(|v| v.as_u64()).unwrap_or(0);
                            let with_source = report
                                .get("with_source")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0);
                            let rule = report
                                .get("mask_rule")
                                .and_then(|v| v.as_u64())
                                .unwrap_or(0);
                            shared.say(format!(
                                "textures_hd: per-output record written into the pack ({entries} \
                                 entries, {with_source} with a shipped source, mask rule {rule})"
                            ));
                        }
                        Err(e) => shared.say(format!(
                            "textures_hd: WARNING: the placed pack carries no per-output record \
                             ({e}); a rule repair can name its outputs only by a list"
                        )),
                    }
                }
                let outputs = if pack.kind == crate::packs::Kind::TexturesHd {
                    crate::pack::outputs_served(&settings.gamedata(), "textures_hd", &["ktx2"])
                } else {
                    Vec::new()
                };
                shared.record(
                    pack.kind.stage_key(),
                    &done.tool,
                    &done.settings,
                    &done.sources,
                    outputs,
                );
                lines.push(format!("{} ({} files)", pack.kind.file(), done.entries));
            }
            Err(e) => return Err(Error::new(ErrorKind::Schema).context(e)),
        }
    }
    Ok(Ended::Finished(lines.join(", ")))
}

/// Pack each data folder (crate::pack): written, verified, then the loose files removed.
fn pack(shared: &Shared, rep: &Reporter) -> R<Ended> {
    let gamedata = shared.settings.gamedata();
    if shared.dry() {
        for folder in crate::pack::folders() {
            let stamp = pack_stamp(shared, folder);
            let line = match crate::pack::would(&gamedata, folder, stamp.as_deref()) {
                crate::pack::Would::Nothing => "nothing loose".to_string(),
                crate::pack::Would::Current { files } => {
                    format!("current ({files} file(s) in the pack)")
                }
                crate::pack::Would::Repack { files } => {
                    format!("would be written from {files} loose file(s)")
                }
            };
            shared.say(format!("{folder}.ofpak (dry): {line}"));
        }
        return Ok(Ended::Finished(
            "(dry run) the pack plan is in the log".to_string(),
        ));
    }
    // A delivery's patch packs first: they are read by load order (a later name wins) over the
    // folder packs and the base pack, so a converter fix reaches an install that has no sources
    // left to regenerate from (ASSETS-04-PACK, "Patches").
    for line in crate::pack::install_patches(&gamedata) {
        shared.say(line);
    }
    // A stopped or killed run leaves its scratch in the folders (`*.tmp`): never packed, never
    // read, and a folder that keeps only them must not look like one a stage has to fill.
    for folder in crate::pack::folders() {
        let removed = crate::pack::tidy_loose(&gamedata, folder);
        if removed > 0 {
            shared.say(format!(
                "{folder}: {removed} half-written temporary file(s) removed"
            ));
        }
    }
    let failed_before = shared.outcome.lock().map(|o| o.failures.len()).unwrap_or(0);
    if failed_before > 0 {
        return Ok(Ended::Finished(
            "not packed: a stage failed, the folders stay loose".to_string(),
        ));
    }
    let folders: Vec<&str> = crate::pack::folders()
        .iter()
        .copied()
        .filter(|f| !crate::pack::plan_folder(&gamedata, f).is_empty())
        .collect();
    if folders.is_empty() {
        // Every folder is sealed already. The base pack may still need the prune that reads the
        // converted packs (the first run's install stage wrote it before they existed).
        let base = prune_base(shared)?;
        let combined = combine_ready_made(shared, rep)?;
        return Ok(Ended::Finished(format!("nothing to pack{base}{combined}")));
    }
    // Progress by bytes: every file is written once and read back once.
    let sizes: Vec<u64> = folders
        .iter()
        .map(|f| {
            crate::pack::plan_folder(&gamedata, f)
                .iter()
                .map(|i| std::fs::metadata(&i.path).map(|m| m.len()).unwrap_or(0))
                .sum::<u64>()
                * 2
        })
        .collect();
    let total: u64 = sizes.iter().sum::<u64>().max(1);
    let mut base = 0u64;
    let mut lines = Vec::new();
    let mut failed = 0;
    for (folder, size) in folders.iter().zip(&sizes) {
        // A pack the player downloaded (Nexus mod 100) is placed as it is: the setup never
        // repacks it (its own stamp would be replaced by ours). Files a stage restored from it
        // (the faces fit's hosts) are dropped again; the pack keeps them.
        if shared
            .settings
            .plan
            .placed
            .iter()
            .any(|p| p.kind.folder() == *folder)
        {
            let dropped = crate::pack::discard_loose(&gamedata, folder);
            shared.say(format!(
                "{folder}: a placed pack, kept as it is ({dropped} restored file(s) dropped)"
            ));
            base += size;
            continue;
        }
        let mut done = 0u64;
        let stamp = pack_stamp(shared, folder);
        let result =
            crate::pack::pack_folder_with_stamp(&gamedata, folder, stamp.as_deref(), &mut |n| {
                done += n;
                rep.progress(
                    (base + done) as f64 / total as f64,
                    format!("{folder}.ofpak"),
                );
                !shared.cancelled()
            });
        base += size;
        match result {
            Ok(Some(p)) => {
                shared.say(format!(
                    "{folder}: {} file(s), {:.2} GiB -> {:.2} GiB packed{}, {}",
                    p.files,
                    p.original_bytes as f64 / f64::from(1u32 << 30),
                    p.pack_bytes as f64 / f64::from(1u32 << 30),
                    if p.reused {
                        " (the pack was current and is kept)"
                    } else {
                        ""
                    },
                    if crate::pack::keeps_loose(folder) {
                        "the loose files stay".to_string()
                    } else {
                        format!("{} loose file(s) removed", p.removed)
                    }
                ));
                lines.push(format!("{folder} {}", p.files));
            }
            Ok(None) => {}
            Err(_) if shared.cancelled() => return Ok(Ended::Stopped),
            Err(e) => {
                failed += 1;
                shared.say(format!("{folder}: not packed, left loose: {e}"));
            }
        }
    }
    let line = format!("{} (left loose: {failed})", lines.join(", "));
    if failed > 0 {
        return Ok(Ended::Partial(line));
    }
    // Now that every converted folder is packed, take the entries their twins serve out of
    // `base.ofpak` (ASSETS-04-PACK-9). The install stage wrote the pack before the conversions
    // existed; this is the pass that prunes a first run's pack, and a re-run whose rows did not
    // change writes nothing (`pack_base` compares the wanted entries).
    let base = prune_base(shared)?;
    let combined = combine_ready_made(shared, rep)?;
    Ok(Ended::Finished(format!("{line}{base}{combined}")))
}

/// A run that installed a ready-made texture set (a pack route or the HD images) leaves one
/// combined `textures_hd.ofpak` (`crate::hrtpack`).
fn combine_ready_made(shared: &Shared, rep: &Reporter) -> R<String> {
    let plan = &shared.settings.plan;
    if (plan.texture_packs().is_empty() && plan.hd_textures.is_none()) || shared.cancelled() {
        return Ok(String::new());
    }
    rep.progress(1.0, "textures_hd.ofpak: combining".to_string());
    let watcher = sfkit::jobs::Watcher::silent().with_cancel(shared.cancel.clone());
    let finished = crate::hrtpack::finish(
        &shared.settings.gamedata(),
        &shared.settings.original,
        shared.settings.location.join(WORK_DIR).join("hrtpack"),
        plan.remove_hrt_patches,
        &watcher,
    )?;
    let mut summary = String::new();
    for line in finished.lines {
        shared.say(line.clone());
        summary.push_str("; ");
        summary.push_str(&line);
    }
    Ok(summary)
}

/// The base pack's prune pass (`crate::pack::pack_base` over the wanted entries): say what it
/// did, and never fail the run over it - the pack the install stage wrote is valid, only larger.
fn prune_base(shared: &Shared) -> R<String> {
    let gamedata = shared.settings.gamedata();
    let result = crate::pack::pack_base(
        &shared.settings.original,
        &gamedata,
        pack_stamp(shared, "base").as_deref(),
        &mut |_| !shared.cancelled(),
    );
    match result {
        Ok(Some(packed)) if packed.pruned == 0 => Ok(String::new()),
        Ok(Some(packed)) => {
            let say = format!(
                "; base.ofpak: {} entries, {:.2} GiB -> {:.2} GiB ({} entry(ies) a converted pack \
                 serves left out)",
                packed.files,
                packed.original_bytes as f64 / f64::from(1u32 << 30),
                packed.pack_bytes as f64 / f64::from(1u32 << 30),
                packed.pruned
            );
            shared.say(say.trim_start_matches("; ").to_string());
            Ok(say)
        }
        Ok(None) => Ok(String::new()),
        Err(_) if shared.cancelled() => Ok(String::new()),
        Err(e) => {
            shared.say(format!(
                "base pack: the prune was not written ({e}); the base pack stays as it is"
            ));
            Ok(format!("; the base prune failed: {e}"))
        }
    }
}

/// The library report's `cancelled`.
fn cancelled_in(report: &serde_json::Value) -> bool {
    report
        .get("cancelled")
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

/// Whether `dir` holds a Real-ESRGAN build (the executable; the models are checked by
/// `gpu_upscale::find_tool`).
fn is_upscaler_dir(dir: &Path) -> bool {
    dir.join("realesrgan-ncnn-vulkan.exe").is_file() || dir.join("realesrgan-ncnn-vulkan").is_file()
}

/// The Real-ESRGAN build this programme carries: `OPENFORCE_REALESRGAN_DIR` (a development or
/// test override), else `tools/realesrgan` beside the setup, where the release zip and
/// `cargo xtask package` put it.
fn upscaler_source() -> Option<PathBuf> {
    let overridden = std::env::var_os("OPENFORCE_REALESRGAN_DIR")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from);
    let beside = sf_install::exe_dir().map(|dir| dir.join("tools").join("realesrgan"));
    [overridden, beside]
        .into_iter()
        .flatten()
        .find(|dir| is_upscaler_dir(dir))
}

/// The player upscales the textures himself and Real-ESRGAN or its model is not beside the setup
/// or in the install: download them from their own repositories (pinned, checked, `crate::tools`).
/// Only in a real run (the network switch is the one the program fetch uses); a failure is a log
/// line and the converter decides on the work as before. The model is its own download on every
/// path (owner 2026-12-06): the tool's archive carries the old x4plus weights, which the setup no
/// longer extracts, and a carried tool folder may predate the model.
fn fetch_upscaler(shared: &Shared, rep: &Reporter, gamedata: &Path) {
    if crate::missing::job_feed().is_none() {
        return;
    }
    let work = gamedata.join(WORK_DIR).join("downloads");
    let progress = |done: u64, total: u64| {
        rep.progress(
            if total == 0 {
                0.0
            } else {
                done as f64 / total as f64
            },
            format!(
                "downloading the upscaler: {:.0} of {:.0} MB",
                done as f64 / 1e6,
                total as f64 / 1e6
            ),
        );
    };
    if upscaler_source().is_none() {
        if let Some(tool) = crate::tools::esrgan_for_platform() {
            let result = crate::tools::ensure_upscaler(
                &crate::update::UreqHttp,
                gamedata,
                &work,
                &tool,
                &progress,
                &|line| shared.say(line.to_string()),
            );
            match result {
                Ok(true) => shared.say("textures: Real-ESRGAN is in place".to_string()),
                Ok(false) => {}
                Err(e) => shared.say(format!(
                    "warning: textures: Real-ESRGAN could not be downloaded: {e}"
                )),
            }
        }
    }
    let model = crate::tools::upscale_model();
    let result = crate::tools::ensure_models(
        &crate::update::UreqHttp,
        gamedata,
        &work,
        &model,
        &progress,
        &|line| shared.say(line.to_string()),
    );
    // The archive and the model file are gone after a success; the empty folder goes too
    // (scratch rule).
    let _ = std::fs::remove_dir(&work);
    match result {
        Ok(true) => shared.say(format!(
            "textures: the upscale model {} by {} ({}) is in place",
            model.name, model.author, model.license
        )),
        Ok(false) => {}
        Err(e) => shared.say(format!(
            "warning: textures: the upscale model could not be downloaded: {e}"
        )),
    }
}

/// Put the carried Real-ESRGAN build where `assets.convert` looks for it
/// (`<gamedata>/tools/realesrgan`; `gpu_upscale::find_tool`). A file is copied when the
/// destination is missing, of another size, or older than its source, so an upgraded setup's
/// newer tool replaces the old one and a current one costs only the stat calls.
/// `Ok(None)`: this setup carries no tool, and the converter falls back to Lanczos and says why.
fn place_upscaler(gamedata: &Path) -> R<Option<String>> {
    let Some(source) = upscaler_source() else {
        return Ok(None);
    };
    let dest = gamedata.join("tools").join("realesrgan");
    let refreshed = copy_upscaler(&source, &dest)?;
    Ok(Some(if refreshed == 0 {
        format!(
            "upscaler: Real-ESRGAN, the copy under {} is current",
            dest.display()
        )
    } else {
        format!(
            "upscaler: Real-ESRGAN ({refreshed} file(s) from {} -> {})",
            source.display(),
            dest.display()
        )
    }))
}

/// Copy an upscaler folder tree into `dest`, returning how many files were written.
fn copy_upscaler(source: &Path, dest: &Path) -> R<usize> {
    if !is_upscaler_dir(source) {
        return Err(Error::new(ErrorKind::Io).context(format!(
            "{} holds no realesrgan-ncnn-vulkan",
            source.display()
        )));
    }
    let mut stack = vec![(source.to_path_buf(), dest.to_path_buf())];
    let mut refreshed = 0usize;
    while let Some((from, to)) = stack.pop() {
        let entries = std::fs::read_dir(&from)
            .map_err(|e| Error::new(ErrorKind::Io).context(format!("{}: {e}", from.display())))?;
        std::fs::create_dir_all(&to)
            .map_err(|e| Error::new(ErrorKind::Io).context(format!("{}: {e}", to.display())))?;
        for entry in entries {
            let entry = entry.map_err(|e| {
                Error::new(ErrorKind::Io).context(format!("{}: {e}", from.display()))
            })?;
            let (src, dst) = (entry.path(), to.join(entry.file_name()));
            if src.is_dir() {
                stack.push((src, dst));
                continue;
            }
            let stale = match (std::fs::metadata(&src), std::fs::metadata(&dst)) {
                (Ok(s), Ok(d)) => s.len() != d.len() || s.modified().ok() > d.modified().ok(),
                _ => true,
            };
            if !stale {
                continue;
            }
            std::fs::copy(&src, &dst).map_err(|e| {
                Error::new(ErrorKind::Io).context(format!("copy {}: {e}", src.display()))
            })?;
            refreshed += 1;
        }
    }
    Ok(refreshed)
}

/// Textures: convert, upscale, then a texture pack.
fn textures(shared: &Shared, rep: &Reporter) -> R<Ended> {
    let settings = &shared.settings;
    let plan = &settings.plan;
    let gamedata = settings.gamedata();
    // The HD sources live outside the install (`--keep-hd-sources`): put back what the cache
    // holds, so an update needs no new upscale. A dry run links nothing.
    if (plan.textures || plan.upscale.is_some()) && !shared.dry() {
        let say = |line: String| shared.say(line);
        seed_hd_sources(&gamedata, &say);
    }
    // Each part's share of the stage's bar is its measured cost (`Plan::texture_parts`).
    let (convert_share, upscale_share, pack_share) = plan.texture_shares();
    let base = rep.part(0.0, 1.0 - pack_share);
    let mut lines = Vec::new();
    if plan.textures || plan.upscale.is_some() {
        // Within the base: the install's textures, then the upscale (the costlier part), whose
        // own span splits into the source generation (the Real-ESRGAN pass: hours) and the
        // encode of its PNGs into KTX2 (the rest) by the plan's measured costs.
        let split = convert_share / (convert_share + upscale_share).max(f64::EPSILON);
        let (generation, encode) = plan.upscale_parts();
        let generated = upscale_share * (generation / (generation + encode).max(f64::EPSILON));
        let gen_share = if upscale_share > 0.0 {
            generated / upscale_share
        } else {
            0.0
        };
        let watcher = match (plan.textures, plan.upscale.is_some()) {
            (true, true) => base.watcher(&shared.cancel, move |s| match s {
                Stage::Textures => Some((0.0, split)),
                Stage::Upscale => Some((split, split + gen_share * (1.0 - split))),
                Stage::TexturesHd => Some((split + gen_share * (1.0 - split), 1.0)),
                _ => None,
            }),
            _ => base.watcher(&shared.cancel, move |s| match s {
                Stage::Textures => Some((0.0, 1.0)),
                Stage::Upscale => Some((0.0, gen_share)),
                Stage::TexturesHd => Some((gen_share, 1.0)),
                _ => None,
            }),
        };
        let upscale = plan.upscale;
        if upscale.is_some() && !shared.dry() {
            fetch_upscaler(shared, rep, &gamedata);
            match place_upscaler(&gamedata) {
                Ok(Some(line)) => shared.say(line),
                Ok(None) => {}
                // The tool could not be laid out. The converter decides on the work: a run with
                // nothing to upscale (a current folder) is not an HD run and goes ahead; one with
                // work fails with the reason unless the CPU flag is set (the policy lives in
                // `assets.convert`, so the setup does not guess here).
                Err(e) => shared.say(format!(
                    "textures: the bundled Real-ESRGAN tool could not be placed ({e}); {}",
                    if plan.allow_cpu_upscale {
                        "--allow-cpu-upscale is set, so the CPU filter may be used"
                    } else {
                        "an upscale with sources to make will fail with the reason"
                    }
                )),
            }
        }
        // The setup's own stage record's outputs: they stand in for a converter record the
        // install never had (a pack built before the records were embedded).
        let trusted = shared.trusted(
            StageId::Textures.key(),
            sf_assets::curated_textures::CONVERTER_TOOL,
            &textures_settings(plan),
        );
        let params = json!({
            "install": settings.original.display().to_string(),
            "gamedata": gamedata.display().to_string(),
            // The whole install: the command refuses a call that names neither a filter nor a
            // limit, and this bound is above any retail install's texture count.
            "limit": 1_000_000u64,
            "install_textures": plan.textures,
            "hd": upscale.is_some(),
            "hd_upscale": upscale.map_or(0, Upscale::factor),
            "hd_downscale": upscale.map_or(1, Upscale::downscale),
            // The owner's pick for the HD look (2026-12-11, ASSETS-02 texgentle58 route D): the
            // model's fine detail kept at 60 %, damped where the original is flat.
            "hd_detail": if upscale.is_some() { 60 } else { 0 },
            // The sources kept outside the install count as present: a real run links them back
            // first (`seed_hd_sources`), so a dry run must plan against them too or its answer is
            // not the real run's.
            "hd_cache": hd_sources_dir()
                .filter(|dir| dir.is_dir())
                .map(|dir| dir.display().to_string()),
            "force": plan.recreate_hd_sources,
            "threads": texture_threads(),
            "dry": shared.dry(),
            "allow_cpu_upscale": plan.allow_cpu_upscale,
            "strict_upscale": plan.strict_upscale,
            "trusted": trusted,
        });
        let ctx = sfkit::commands::Context::new(&gamedata);
        let report = sfkit::assets_convert::cmd_assets_convert_with(&ctx, &params, &watcher)?;
        if let Some(backend) = report
            .pointer("/textures_hd/upscale_backend")
            .and_then(serde_json::Value::as_str)
            .filter(|b| !b.is_empty())
        {
            shared.say(format!("textures: upscaler: {backend}"));
        }
        // The owner's policy: a CPU backend is never silent, and the GPU's per-texture refusals
        // are a visible warning list (strict turns them into the run's failure, which the report
        // then carries as an error).
        if let Some(warning) = report
            .get("upscale_warning")
            .and_then(serde_json::Value::as_str)
            .filter(|w| !w.is_empty())
        {
            shared.say(format!("textures: WARNING: {warning}"));
        }
        let refused = report
            .pointer("/textures_hd/refused")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        // A folder the old x4plus/anime models made is upscaled once with the new model (owner
        // 2026-12-06): say how big that work is before its stage's bar moves, in a dry run too.
        let old_model = report
            .pointer("/textures_hd/upscale_old_model")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        if old_model > 0 {
            let model = crate::tools::upscale_model();
            shared.say(format!(
                "textures: {old_model} HD output(s) were made by the old Real-ESRGAN models; they \
                 are upscaled again once with {} ({}); the upscale's estimate counts them",
                model.name, model.license
            ));
        }
        if refused > 0 {
            shared.say(format!(
                "textures: WARNING: {refused} texture(s) the GPU pass refused kept the CPU resize; \
                 they are retried when the tool changes"
            ));
        }
        let line = texture_census(&report, plan.textures, upscale.is_some());
        shared.say(format!("textures: {line}"));
        // Why a current folder needed no work: the folder's own record has no entry for these and
        // the setup's stage record is what keeps them current. Worth a line, so a lost
        // `openforce-setup.json` is seen as the reason a re-run would upscale again.
        let adopted = |key: &str| {
            report
                .pointer(&format!("/{key}/adopted"))
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
        };
        let (hd_adopted, texture_adopted) = (adopted("textures_hd"), adopted("textures"));
        if hd_adopted > 0 {
            shared.say(format!(
                "textures: {hd_adopted} HD output(s) are current by this setup's own record \
                 (openforce-setup.json): the pack has no per-file entry for them, so keep that \
                 file - without it they are upscaled again"
            ));
        }
        if texture_adopted > 0 {
            shared.say(format!(
                "textures: {texture_adopted} texture(s) are current by this setup's own record"
            ));
        }
        if plan.textures {
            shared.say(format!("textures: {}", texture_census_detail(&report)));
        }
        if shared.dry() {
            let would = report
                .get("would_write")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            let sources = report
                .pointer("/textures_hd/upscale_would_generate")
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0);
            let detail = format!(
                "{would} output(s) would be written; {sources} HD source(s) would be upscaled"
            );
            shared.say(format!("textures (dry): {detail}"));
            lines.push(detail);
        }
        lines.push(line);
        let stopped = cancelled_in(&report);
        if !shared.dry() {
            record_textures(shared, stopped);
        }
        if stopped {
            return Ok(Ended::Stopped);
        }
        // The upscaler's working images leave the install (the game never reads them): removed,
        // or moved to the cache outside it when the player keeps them.
        if !shared.dry() {
            let say = |line: String| shared.say(line);
            stash_hd_sources(&gamedata, plan.keep_hd_sources, &say);
        }
    }
    let packs = plan.texture_packs();
    if shared.dry() && !packs.is_empty() {
        return Ok(Ended::Finished(format!(
            "(dry run) {} texture pack(s) would be converted",
            packs.len()
        )));
    }
    for (at, location) in packs.iter().enumerate() {
        let first = 1.0 - pack_share;
        let width = pack_share / packs.len().max(1) as f64;
        let pack_rep = rep.part(first + width * at as f64, first + width * (at + 1) as f64);
        let pack = modpack::identify(location)?;
        shared.say(format!(
            "texture pack: {} ({}), {}",
            pack.origin.describe(),
            pack.source.display(),
            pack.contents.describe()
        ));
        let staging = modpack::staging(&settings.location, &pack);
        let extract_rep = pack_rep.part(0.0, 0.4);
        let extracted =
            modpack::extract(&pack, Kind::Textures, &staging, &shared.cancel, &|d, t| {
                extract_rep.progress(
                    d as f64 / t.max(1) as f64,
                    format!("texture pack: {d} of {t} images"),
                )
            })?;
        if extracted.cancelled {
            return Ok(Ended::Stopped);
        }
        let source = staging.join("textures");
        let watcher = pack_rep
            .part(0.4, 1.0)
            .watcher(&shared.cancel, |s| match s {
                Stage::Textures | Stage::Upscale | Stage::TexturesHd => Some((0.0, 1.0)),
                _ => None,
            });
        // The contract with the texture converter (media-r50): `pack_source` is a folder of
        // extracted images, each written as `textures_hd/<stem>.ktx2`.
        let params = json!({
            "install": settings.original.display().to_string(),
            "gamedata": gamedata.display().to_string(),
            "limit": 1_000_000u64,
            "install_textures": false,
            "hd": false,
            "pack_source": source.display().to_string(),
            "threads": texture_threads(),
        });
        let ctx = sfkit::commands::Context::new(&gamedata);
        let report = sfkit::assets_convert::cmd_assets_convert_with(&ctx, &params, &watcher)?;
        let line = match report.get("texture_pack") {
            Some(pack) => {
                let n = |key: &str| report_count(pack, key);
                format!(
                    "texture pack: {} image(s) staged; {} written, {} current, {} failed, {} \
                     without a game texture of that name",
                    extracted.written + extracted.current,
                    n("written"),
                    n("skipped"),
                    n("failed"),
                    n("unmatched_count")
                )
            }
            None => format!(
                "texture pack: {} image(s) staged in {}; this build's texture converter does not \
                 read pack_source yet",
                extracted.written + extracted.current,
                source.display()
            ),
        };
        shared.say(line.clone());
        lines.push(line);
        let stopped = cancelled_in(&report);
        record_textures(shared, stopped);
        if stopped {
            return Ok(Ended::Stopped);
        }
    }
    Ok(Ended::Finished(lines.join("; ")))
}

/// A count from one group of the converter's report; 0 when absent.
fn report_count(group: &serde_json::Value, key: &str) -> u64 {
    group
        .get(key)
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0)
}

/// The textures stage's line from the converter's census (media-r50): every install texture is
/// written (or already current), kept as shipped (opaque BC1-3 that upload as blocks, odd-shaped
/// mips, cube maps), or lives in a sub-folder another tier serves. Read as "N of T" the stage
/// would look half done; the census says why it is complete.
fn texture_census(report: &serde_json::Value, install: bool, hd: bool) -> String {
    let null = serde_json::Value::Null;
    let tex = report.get("textures").unwrap_or(&null);
    let all = report.get("install_textures").unwrap_or(&null);
    let hd_group = report.get("textures_hd").unwrap_or(&null);
    let mut parts = Vec::new();
    if install {
        let failed = report_count(tex, "failed");
        let mut line = format!(
            "{} written, {} already current, {} kept as shipped, {} served elsewhere, of {}",
            report_count(tex, "written"),
            report_count(tex, "skipped"),
            report_count(tex, "original_kept"),
            report_count(all, "subdir_total"),
            report_count(all, "total")
        );
        if failed > 0 {
            line.push_str(&format!(", {failed} failed"));
        }
        parts.push(line);
    }
    if hd {
        parts.push(format!(
            "{} HD written, {} current, {} failed",
            report_count(hd_group, "written"),
            report_count(hd_group, "skipped"),
            report_count(hd_group, "failed")
        ));
    }
    // The ground cache (`PERF-01-GPU-61`): the terrain's ground pictures as BC7, written into
    // `textures/` for the renderer's ground array.
    let grounds = report.get("grounds").unwrap_or(&null);
    let ground_layers = report_count(grounds, "layers");
    if ground_layers > 0 {
        parts.push(format!(
            "{} ground(s) as BC7: {} written, {} current, {} failed",
            ground_layers,
            report_count(grounds, "written"),
            report_count(grounds, "skipped"),
            report_count(grounds, "failed")
        ));
    }
    parts.join("; ")
}

/// The census in full, for the log.
fn texture_census_detail(report: &serde_json::Value) -> String {
    let null = serde_json::Value::Null;
    let tex = report.get("textures").unwrap_or(&null);
    let all = report.get("install_textures").unwrap_or(&null);
    let subdirs = all
        .get("subdir")
        .and_then(serde_json::Value::as_object)
        .map(|m| {
            m.iter()
                .map(|(k, v)| format!("{k} {}", v.as_u64().unwrap_or(0)))
                .collect::<Vec<_>>()
                .join(", ")
        })
        .unwrap_or_default();
    format!(
        "census: {} flat stems: {} newly written, {} already current; kept as shipped: {} opaque \
         BC1-3 blocks, {} not whole 4x4 blocks, {} cube maps; {} in sub-folders ({subdirs})",
        report_count(all, "flat_stems"),
        report_count(tex, "written"),
        report_count(tex, "skipped"),
        report_count(tex, "opaque_bc_blocks"),
        report_count(tex, "shape_excluded"),
        report_count(tex, "cube_maps"),
        report_count(all, "subdir_total"),
    )
}

fn record_textures(shared: &Shared, stopped: bool) {
    let gamedata = shared.settings.gamedata();
    let plan = &shared.settings.plan;
    // The folder **as it is served**: the loose files and the folder pack's entries. A packed
    // install has no loose output, so a record built from the loose folder alone would name
    // nothing - and the next run would find no evidence that the folder is current (the owner's
    // 2026-11-25 install: 4,666 HD outputs, an empty record beside them).
    let mut all = crate::pack::outputs_served(&gamedata, "textures", &["ktx2"]);
    all.extend(crate::pack::outputs_served(
        &gamedata,
        "textures_hd",
        &["ktx2"],
    ));
    let all = shared.keep_record(StageId::Textures.key(), stopped, all);
    shared.record(
        StageId::Textures.key(),
        sf_assets::curated_textures::CONVERTER_TOOL,
        &textures_settings(plan),
        "textures/manifest.json, textures_hd/manifest.json",
        all,
    );
}

/// The textures stage's recorded settings (and the trust key: the setup's record of this stage is
/// only consulted when the string still matches what this run would write).
fn textures_settings(plan: &Plan) -> String {
    format!(
        "install_textures {} hd_upscale {} hd_downscale {} force {} pack {}{}",
        plan.textures,
        plan.upscale.map_or(0, Upscale::factor),
        plan.upscale.map_or(1, Upscale::downscale),
        plan.recreate_hd_sources,
        if plan.texture_packs().is_empty() {
            "-".to_string()
        } else {
            plan.texture_packs()
                .iter()
                .map(|p| p.display().to_string())
                .collect::<Vec<_>>()
                .join(" + ")
        },
        // Only when the CPU was allowed: a record written without the flag keeps the exact
        // settings string it had (no install is re-converted for a flag it never used).
        if plan.allow_cpu_upscale {
            " cpu_allowed true"
        } else {
            ""
        }
    )
}

/// HD models: unpack the loose tree once, one converter run per category, then a model pack.
fn models(shared: &Shared, rep: &Reporter) -> R<Ended> {
    let settings = &shared.settings;
    let gamedata = settings.gamedata();
    let pack_share = if settings.plan.model_pack.is_some() {
        0.15
    } else {
        0.0
    };
    // Every model the stage recorded is in `models_hd.ofpak` (the same converter, the same
    // settings, the same install): nothing to convert, and no unpacking of the 9,378-file mesh
    // tree to find that out. A dry run keeps going: its line is the converter's own census.
    let trusted = shared.trusted(
        StageId::Models.key(),
        sf_meshhd::TOOL_VERSION,
        &models_settings(settings.plan.figure_segments),
    );
    if !shared.dry() && !trusted.is_empty() && crate::pack::outputs_present(&gamedata, &trusted) {
        shared.say(format!(
            "HD models: {} model(s) are current in models_hd.ofpak (nothing to convert)",
            trusted.len()
        ));
        return Ok(Ended::Finished(format!(
            "{} model(s) current, nothing converted",
            trusted.len()
        )));
    }
    // A dry run unpacks the mesh tree in the temporary folder, never in the install: the
    // converter needs the sources to tell a current model from a stale one, and it writes none.
    let loose = if shared.dry() {
        let dir = std::env::temp_dir().join(format!("openforce-dry-{}-loose", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    } else {
        gamedata.join(WORK_DIR).join("loose")
    };
    let _loose_guard = shared.dry().then(|| RemoveOnDrop(loose.clone()));
    if !unpack_loose(&settings.original, &loose, shared, &rep.part(0.0, 0.1))? {
        return Ok(Ended::Stopped);
    }
    let mut converted = 0u64;
    let mut refused = 0u64;
    let categories = ["building", "nature", "figure"];
    let span = 0.9 - pack_share;
    for (at, category) in categories.iter().enumerate() {
        if shared.cancelled() {
            if !shared.dry() {
                record_models(shared, true);
            }
            return Ok(Ended::Stopped);
        }
        let from = 0.1 + span * at as f64 / categories.len() as f64;
        let to = 0.1 + span * (at + 1) as f64 / categories.len() as f64;
        let watcher = rep.part(from, to).watcher(&shared.cancel, |s| {
            (s == Stage::Models).then_some((0.0, 1.0))
        });
        let params = json!({
            "corpus": loose.display().to_string(),
            "out": gamedata.display().to_string(),
            "category": category,
            "figure_segments": settings.plan.figure_segments,
            "dry": shared.dry(),
            "trusted": trusted,
        });
        let ctx = sfkit::commands::Context::new(&gamedata);
        let report = sfkit::hdmesh::run_with(&ctx, &params, &watcher)?;
        let count = |key: &str| {
            report
                .get(key)
                .and_then(serde_json::Value::as_u64)
                .unwrap_or(0)
        };
        converted += count("converted");
        let would = count("would_write");
        refused += count("failed");
        if shared.dry() {
            shared.say(format!(
                "HD models ({category}) (dry): {would} model(s) would be converted, {} current, \
                 {} refused",
                count("skipped"),
                count("failed")
            ));
        } else {
            shared.say(format!(
                "HD models ({category}): {} converted, {} current, {} refused",
                count("converted"),
                count("skipped"),
                count("failed")
            ));
        }
        if cancelled_in(&report) {
            if !shared.dry() {
                record_models(shared, true);
            }
            return Ok(Ended::Stopped);
        }
    }
    let mut line = if shared.dry() {
        format!("(dry run) {converted} model(s) would be re-decided")
    } else {
        format!("{converted} converted, {refused} refused")
    };
    if let Some(location) = &settings.plan.model_pack {
        if shared.dry() {
            line.push_str(&format!(
                "; the model pack {} would be converted",
                location.display()
            ));
        } else {
            let pack_rep = rep.part(1.0 - pack_share, 1.0);
            match model_pack(shared, location, &loose, &pack_rep)? {
                Some(pack_line) => line.push_str(&format!("; {pack_line}")),
                None => {
                    record_models(shared, true);
                    return Ok(Ended::Stopped);
                }
            }
        }
    }
    if !shared.dry() {
        record_models(shared, false);
        // The unpacked mesh tree (a quarter of a GiB) is scratch: gone once the models are
        // written. A stopped or failed stage returns before this line and keeps it, so the next
        // run resumes.
        if let Err(e) = remove_scratch(&loose) {
            shared.say(format!(
                "HD models: could not remove {}: {e}",
                loose.display()
            ));
        }
    }
    Ok(Ended::Finished(line))
}

/// The settings file a run records the install in, and the older-layout file to copy there first.
///
/// `explicit` (`--config` / `OPENFORCE_CONFIG`) wins. Otherwise it is the file the installed game
/// reads: `<location>\openforce.cfg`, beside the game's exe. When that does not exist and the
/// per-user `legacy` file does, the second answer names it: the caller copies it over first so the
/// player keeps their options; the per-user file itself is never written.
fn settings_target(
    explicit: Option<&Path>,
    location: &Path,
    legacy: Option<&Path>,
) -> (PathBuf, Option<PathBuf>) {
    match sf_install::settings_file_in(Some(location), explicit, legacy) {
        Some(sf_install::SettingsFile::Adopt { local, legacy }) => (local, Some(legacy)),
        Some(found) => (found.path().to_path_buf(), None),
        None => (location.join(sf_install::CONFIG_FILE), None),
    }
}

/// Remove a scratch folder of the setup (`.work/...`); an absent folder is fine.
fn remove_scratch(dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(dir) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// The end of a run: drop the empty `.work` folder, or say what is kept in it and why.
///
/// A step that stopped or failed leaves its scratch (the next run resumes from it); a run that
/// finished leaves nothing behind. Returns the scratch kept, for the log.
fn finish_scratch(gamedata: &Path) -> Vec<String> {
    let work = gamedata.join(WORK_DIR);
    let _ = std::fs::remove_dir(&work); // only succeeds when it is empty
    std::fs::read_dir(&work)
        .map(|entries| {
            entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default()
}

fn record_models(shared: &Shared, stopped: bool) {
    let gamedata = shared.settings.gamedata();
    let outputs = manifest::outputs_in(&gamedata.join("models_hd"), &gamedata, &["glb"]);
    let outputs = shared.keep_record(StageId::Models.key(), stopped, outputs);
    shared.record(
        StageId::Models.key(),
        sf_meshhd::TOOL_VERSION,
        &models_settings(shared.settings.plan.figure_segments),
        "models_hd/manifest.json (a source hash per model)",
        outputs,
    );
}

/// The models stage's recorded settings. The game reads the number after `figure_segments`
/// (`openforce::install::installed_figure_segments`, O5-42) to tell the settings screen what the
/// converted figures are.
fn models_settings(figure_segments: u32) -> String {
    format!("building+nature+figure figure_segments {figure_segments}")
}

/// The library calls the faces stage makes: the real ones, or fakes in the tests.
struct FaceTools {
    convert: fn(&sfkit::commands::Context, &serde_json::Value, &Watcher) -> R<serde_json::Value>,
    insert: fn(&sfkit::commands::Context, &serde_json::Value, &Watcher) -> R<serde_json::Value>,
    /// Whether a face template is on this machine (`Some(folder)`: look there, else the fitter's
    /// own lookup: `ICT_FACEKIT`, then the development checkout).
    template: fn(Option<&Path>) -> bool,
    /// The packed template shipped with the setup, if there is one (`location`: the install).
    bundled: fn(&Path) -> Option<PathBuf>,
    /// Put a packed template's files into a folder.
    unpack: fn(&Path, &Path) -> R<PathBuf>,
}

/// The packed template: beside the running setup (the release zip), else in the install location.
fn bundled_template(location: &Path) -> Option<PathBuf> {
    let pack = sfkit::face_template::PACK_NAME;
    sf_install::exe_dir()
        .map(|d| d.join(pack))
        .into_iter()
        .chain(std::iter::once(location.join(pack)))
        .chain(std::iter::once(location.join(WORK_DIR).join(pack)))
        .find(|p| p.is_file())
}

/// Removes the unpacked template when the stage ends, however it ends.
struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

const FACE_TOOLS: FaceTools = FaceTools {
    convert: sfkit::face::cmd_face_convert_with,
    insert: sfkit::face_insert::cmd_face_insert_with,
    template: sfkit::face_insert::template_available,
    bundled: bundled_template,
    unpack: sfkit::face_template::unpack_template,
};

/// The part of the faces bar the speech tracks and rigs take (minutes); the heads take the rest
/// (25-31 min on 3 threads, FACE-02-HANDOVER 3.1).
const FACE_TRACKS_SHARE: f64 = 0.08;

/// The per-head fit budget (seconds), the handover's number.
const FACE_HEAD_BUDGET: u64 = 240;

/// The faces stage's settings as its record and pack stamp name them; changing them makes an old
/// stage record stale (the cut heads, FACE-02-72).
const FACE_STAGE_SETTINGS: &str = "convert+insert speakers, cut";

/// The parameters of the two library calls: `face.convert` over the whole install (`all`), then
/// `face.insert` over the speaking set. `install` is what is mounted (the copy: its mods, its
/// data), `gamedata` where `faces/` goes and where `models_hd/` is read from.
fn face_params(
    settings: &Settings,
    install: &Path,
    threads: usize,
) -> (serde_json::Value, serde_json::Value) {
    let gamedata = settings.gamedata().display().to_string();
    let install = install.display().to_string();
    let mut convert = json!({
        "gamedata": gamedata, "install": install, "source_install": settings.original.display().to_string(),
        "threads": threads, "all": true,
    });
    let mut insert = json!({
        "gamedata": gamedata, "install": install, "source_install": settings.original.display().to_string(),
        "threads": threads, "speakers": true, "budget_seconds": FACE_HEAD_BUDGET,
        "cut": true,
    });
    if let Some(limit) = settings.plan.face_limit {
        for params in [&mut convert, &mut insert] {
            if let Some(map) = params.as_object_mut() {
                map.insert("limit".to_string(), json!(limit));
            }
        }
    }
    (convert, insert)
}

/// Faces: the speech tracks and face rigs, then the fitted heads (`faces/heads/*.glb`). Waits for
/// the copy (mods and data are mounted from it) and for the HD models (the fitter's hosts). A head
/// that fails its gate is not written: the game keeps the basic face. A stop leaves
/// `faces/manifest.json` current, so the next run continues with the heads not yet done.
fn faces(shared: &Shared, rep: &Reporter) -> R<Ended> {
    let ended = faces_with(shared, rep, &FACE_TOOLS);
    drop_made_template(
        &shared.settings.gamedata(),
        matches!(ended, Ok(Ended::Finished(_))),
    );
    ended
}

/// The face template the stage made from ICT-FaceKit (`<work>/ict-facekit.ofpak`) follows the
/// rule of every scratch file (`finish_scratch`): a stage that finished removes it (a run that
/// finished leaves nothing behind), one that stopped or failed keeps it, so the next run resumes
/// without downloading the archive again.
fn drop_made_template(gamedata: &Path, finished: bool) {
    if finished {
        let _ = std::fs::remove_file(
            gamedata
                .join(WORK_DIR)
                .join(sfkit::face_template::PACK_NAME),
        );
    }
}

fn faces_with(shared: &Shared, rep: &Reporter, tools: &FaceTools) -> R<Ended> {
    let settings = &shared.settings;
    let gamedata = settings.gamedata();
    let install = if shared.wait_install() {
        settings.location.clone()
    } else {
        shared.say("faces: the copy is not complete, reading the original game".to_string());
        settings.original.clone()
    };
    if settings.plan.models {
        shared.wait_ended(StageId::Models);
    }
    if shared.cancelled() {
        return Ok(Ended::Stopped);
    }
    let (mut convert, mut insert) = face_params(settings, &install, cpu_workers());
    // The setup's own stage record's outputs and the dry flag travel to both library calls.
    let trusted = shared.trusted(
        StageId::Faces.key(),
        &sfkit::face_insert::tool_tag(),
        FACE_STAGE_SETTINGS,
    );
    let stage_current = shared.stage_current(
        StageId::Faces.key(),
        &sfkit::face_insert::tool_tag(),
        FACE_STAGE_SETTINGS,
    );
    for params in [&mut convert, &mut insert] {
        if let Some(map) = params.as_object_mut() {
            map.insert("trusted".to_string(), json!(trusted));
            map.insert("dry".to_string(), json!(shared.dry()));
            map.insert("stage_current".to_string(), json!(stage_current));
        }
    }
    let ctx = sfkit::commands::Context::new(&gamedata);
    let count = |report: &serde_json::Value, group: &str, key: &str| {
        report
            .get(group)
            .and_then(|g| g.get(key))
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };

    let watcher = rep
        .part(0.0, FACE_TRACKS_SHARE)
        .watcher(&shared.cancel, |s| {
            (s == Stage::FaceTracks).then_some((0.0, 1.0))
        });
    let report = (tools.convert)(&ctx, &convert, &watcher)?;
    shared.say(format!(
        "faces{}: {} speech tracks written ({} current, {} failed), {} face rigs written ({} current, {} without a rig)",
        if shared.dry() { " (dry)" } else { "" },
        count(&report, "lipsync", "written"),
        count(&report, "lipsync", "skipped"),
        count(&report, "lipsync", "failed"),
        count(&report, "rigs", "written"),
        count(&report, "rigs", "skipped"),
        count(&report, "rigs", "no_rig"),
    ));
    // Name what failed (the report keeps the first 20 of each): a bare count cannot be acted on.
    for group in ["lipsync", "rigs"] {
        let names: Vec<&str> = report
            .get(group)
            .and_then(|g| g.get("failures"))
            .and_then(serde_json::Value::as_array)
            .map(|a| a.iter().filter_map(serde_json::Value::as_str).collect())
            .unwrap_or_default();
        if !names.is_empty() {
            shared.say(format!("faces: {group} failed for: {}", names.join(", ")));
        }
        // Clips the original ships broken: a warning, not a failure (the run still exits 0).
        let warned: Vec<&str> = report
            .get(group)
            .and_then(|g| g.get("warnings"))
            .and_then(serde_json::Value::as_array)
            .map(|a| a.iter().filter_map(serde_json::Value::as_str).collect())
            .unwrap_or_default();
        for line in warned {
            shared.say(format!("warning: faces: {line}"));
        }
    }
    if cancelled_in(&report) {
        if !shared.dry() {
            record_faces(shared, true);
        }
        return Ok(Ended::Stopped);
    }
    // No template anywhere and the player fits the heads himself: make it from ICT-FaceKit, the
    // pinned commit's archive from its own repository (`crate::tools`), into the work folder.
    // Only in a real run; a failure is a log line and the check below ends the stage as before.
    // (Not when every head is already current: nothing would use the template.)
    if !shared.dry()
        && !stage_current
        && crate::missing::job_feed().is_some()
        && (tools.bundled)(&settings.location).is_none()
        && !(tools.template)(None)
    {
        let work = gamedata.join(WORK_DIR);
        let progress = |done: u64, total: u64| {
            rep.progress(
                FACE_TRACKS_SHARE
                    + if total == 0 {
                        0.0
                    } else {
                        (done as f64 / total as f64) * 0.01
                    },
                format!(
                    "downloading ICT-FaceKit: {:.0} of {:.0} MB",
                    done as f64 / 1e6,
                    total as f64 / 1e6
                ),
            );
        };
        match crate::tools::ensure_facekit(
            &crate::update::UreqHttp,
            &work,
            &crate::tools::ict_pin(),
            &progress,
            &|line| shared.say(line.to_string()),
        ) {
            Ok(Some(_)) => shared.say("faces: the face template is made".to_string()),
            Ok(None) => {}
            Err(e) => shared.say(format!(
                "warning: faces: the face template could not be downloaded: {e}"
            )),
        }
    }
    // The template, in this order: the packed one (beside the setup, in the install, or the one
    // made from ICT-FaceKit in the work folder; unpacked beside the work files for this stage
    // only), then `ICT_FACEKIT`, then the development checkout (the last two are the fitter's own
    // lookup, which a call without `ict` uses).
    let mut _unpacked = None;
    if let (Some(pack), false) = ((tools.bundled)(&settings.location), shared.dry()) {
        let dir = gamedata.join(WORK_DIR).join("ict-facekit");
        shared.say(format!(
            "faces: unpacking the face template {}",
            pack.display()
        ));
        match (tools.unpack)(&pack, &dir) {
            Ok(dir) => {
                if let Some(map) = insert.as_object_mut() {
                    map.insert("ict".to_string(), json!(dir.display().to_string()));
                }
                _unpacked = Some(RemoveOnDrop(dir));
            }
            Err(e) => shared.say(format!(
                "faces: the packed face template is unusable ({e}); looking for another"
            )),
        }
    }
    let ict_dir = insert
        .get("ict")
        .and_then(serde_json::Value::as_str)
        .map(PathBuf::from);
    if !(tools.template)(ict_dir.as_deref()) {
        shared.say(
            "faces: the face template (ICT-FaceKit) is not on this machine: no heads are fitted, \
             the game keeps the basic face"
                .to_string(),
        );
        if !shared.dry() {
            record_faces(shared, false);
        }
        return Ok(Ended::Finished(
            "tracks and rigs written; no face template, heads skipped".to_string(),
        ));
    }

    let watcher = rep
        .part(FACE_TRACKS_SHARE, 1.0)
        .watcher(&shared.cancel, |s| {
            (s == Stage::FaceHeads).then_some((0.0, 1.0))
        });
    let report = (tools.insert)(&ctx, &insert, &watcher)?;
    let number = |key: &str| {
        report
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };
    let rejected = report
        .get("rejected")
        .and_then(serde_json::Value::as_array)
        .map_or(0, Vec::len);
    // A head that could not be fitted at all (no rig, no head region) and one the quality gate
    // refused are different answers for the owner; the gate's count alone read as 43 in the log
    // of 2026-11-24 while 19 of them had nothing to fit (FACE-02-41).
    let errors = report
        .get("fail_reasons")
        .and_then(|r| r.get("error"))
        .and_then(serde_json::Value::as_u64)
        .unwrap_or(0);
    let gated = number("failed").saturating_sub(errors);
    shared.say(format!(
        "faces{}: {} heads written, {} current, {} on the basic face ({} without a rig or head \
         region, {} failed the quality gate), {} covered faces held back by review",
        if shared.dry() { " (dry)" } else { "" },
        number("written"),
        number("skipped"),
        number("failed"),
        errors,
        gated,
        rejected
    ));
    if cancelled_in(&report) {
        if !shared.dry() {
            record_faces(shared, true);
        }
        return Ok(Ended::Stopped);
    }
    if shared.dry() {
        let would = report
            .get("would_write")
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0);
        shared.say(format!(
            "faces (dry): {would} head(s) would be fitted, {} current",
            number("skipped")
        ));
    }
    if !shared.dry() {
        record_faces(shared, false);
    }
    Ok(Ended::Finished(format!(
        "{} heads written, {} current, {} on the basic face",
        number("written"),
        number("skipped"),
        number("failed")
    )))
}

fn record_faces(shared: &Shared, stopped: bool) {
    let gamedata = shared.settings.gamedata();
    // Only what this stage writes: the user's `faces/overrides` are not ours to list (or prune).
    let outputs = manifest::outputs_in(
        &gamedata.join("faces"),
        &gamedata,
        &["glb", "lip", "facerig"],
    );
    let outputs = shared.keep_record(StageId::Faces.key(), stopped, outputs);
    shared.record(
        StageId::Faces.key(),
        &sfkit::face_insert::tool_tag(),
        FACE_STAGE_SETTINGS,
        "faces/manifest.json (a source hash per clip, mesh and head)",
        outputs,
    );
}

/// A model pack: its mesh tree staged beside the base tree's skeletons and animations (a mod
/// that replaces a mesh rarely ships its skeleton), then the converter over the pack's meshes
/// only. `None`: stopped.
fn model_pack(shared: &Shared, location: &Path, base: &Path, rep: &Reporter) -> R<Option<String>> {
    let settings = &shared.settings;
    let pack = modpack::identify(location)?;
    shared.say(format!(
        "model pack: {} ({}), {}",
        pack.origin.describe(),
        pack.source.display(),
        pack.contents.describe()
    ));
    let staging = modpack::staging(&settings.location, &pack);
    let extract_rep = rep.part(0.0, 0.3);
    let extracted = modpack::extract(&pack, Kind::Models, &staging, &shared.cancel, &|d, t| {
        extract_rep.progress(
            d as f64 / t.max(1) as f64,
            format!("model pack: {d} of {t} files"),
        )
    })?;
    if extracted.cancelled {
        return Ok(None);
    }
    let loose = staging.join("loose");
    // The pack's meshes: `mesh/<stem>.msb` and `skinning/b20/<stem>.msb`.
    let mut names: Vec<String> = Vec::new();
    for dir in [loose.join("mesh"), loose.join("skinning").join("b20")] {
        if let Ok(entries) = std::fs::read_dir(&dir) {
            for entry in entries.flatten() {
                let path = entry.path();
                if path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("msb"))
                {
                    if let Some(stem) = path.file_stem() {
                        names.push(stem.to_string_lossy().to_string());
                    }
                }
            }
        }
    }
    names.sort();
    names.dedup();
    if names.is_empty() {
        return Ok(Some(format!(
            "model pack: no .msb mesh in it ({} file(s) staged)",
            extracted.written + extracted.current
        )));
    }
    let linked = link_missing(base, &loose, &["skinning", "animation"]);
    shared.say(format!(
        "model pack: {} mesh(es), {} base skeleton/animation file(s) linked beside them",
        names.len(),
        linked
    ));
    let watcher = rep.part(0.3, 1.0).watcher(&shared.cancel, |s| {
        (s == Stage::Models).then_some((0.0, 1.0))
    });
    let params = json!({
        "corpus": loose.display().to_string(),
        "out": settings.gamedata().display().to_string(),
        "names": names,
    });
    let ctx = sfkit::commands::Context::new(settings.gamedata());
    let report = sfkit::hdmesh::run_with(&ctx, &params, &watcher)?;
    if cancelled_in(&report) {
        return Ok(None);
    }
    let count = |key: &str| {
        report
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };
    Ok(Some(format!(
        "model pack: {} converted, {} current, {} refused",
        count("converted"),
        count("skipped"),
        count("failed")
    )))
}

/// Hard-link (else copy) every file of `base/<folder>` that `target/<folder>` lacks; the count
/// of files placed.
fn link_missing(base: &Path, target: &Path, folders: &[&str]) -> usize {
    let mut placed = 0usize;
    for folder in folders {
        let mut stack = vec![base.join(folder)];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                let path = entry.path();
                if path.is_dir() {
                    stack.push(path);
                    continue;
                }
                let Ok(rel) = path.strip_prefix(base) else {
                    continue;
                };
                let to = target.join(rel);
                if to.exists() {
                    continue;
                }
                if let Some(parent) = to.parent() {
                    let _ = std::fs::create_dir_all(parent);
                }
                if std::fs::hard_link(&path, &to).is_ok() || std::fs::copy(&path, &to).is_ok() {
                    placed += 1;
                }
            }
        }
    }
    placed
}

/// Audio: a music pack's tracks placed in the copy, then the sounds as Opus.
fn audio(shared: &Shared, rep: &Reporter) -> R<Ended> {
    let settings = &shared.settings;
    let mut lines = Vec::new();
    let mut convert_rep = rep.clone();
    let install = if let Some(location) = &settings.plan.music_pack {
        if shared.dry() {
            shared.say(format!(
                "music pack (dry): {} would be placed in the copy and encoded from it",
                location.display()
            ));
            settings.original.clone()
        } else {
            rep.progress(0.0, "waiting for the copy".to_string());
            if !shared.wait_install() {
                if shared.cancelled() {
                    return Ok(Ended::Stopped);
                }
                return Ok(Ended::Partial(
                    "the copy did not complete, so the music pack has nowhere to go".to_string(),
                ));
            }
            let pack_rep = rep.part(0.0, 0.15);
            let line = music_pack(shared, location, &pack_rep)?;
            let Some(line) = line else {
                return Ok(Ended::Stopped);
            };
            lines.push(line);
            convert_rep = rep.part(0.15, 1.0);
            // The converter takes a lossless file beside the MP3 it replaces: in the copy.
            settings.location.clone()
        }
    } else {
        settings.original.clone()
    };
    let label = settings
        .plan
        .music_pack
        .as_ref()
        .map_or_else(|| "-".to_string(), |p| p.display().to_string());
    encode_sounds(shared, &convert_rep, &install, lines, &label)
}

/// The audio converter over `install` (the original, or the copy once a pack's lossless tracks are in
/// its `sound/` tree): every sound as Opus at the highest quality, recorded in the manifest.
fn encode_sounds(
    shared: &Shared,
    convert_rep: &Reporter,
    install: &Path,
    mut lines: Vec<String>,
    pack_label: &str,
) -> R<Ended> {
    let gamedata = shared.settings.gamedata();
    let watcher = convert_rep.watcher(&shared.cancel, |s| {
        (s == Stage::Sound).then_some((0.0, 1.0))
    });
    let trusted = shared.trusted(
        StageId::Audio.key(),
        sfkit::audio_convert::CONVERTER,
        &format!("opus complexity 10, music pack {pack_label}"),
    );
    let params = json!({
        "install": install.display().to_string(),
        "gamedata": gamedata.display().to_string(),
        "all": true,
        // The owner's rule (11-08): Opus always at its highest quality.
        "opus_complexity": 10,
        "dry": shared.dry(),
        "trusted": trusted,
    });
    let ctx = sfkit::commands::Context::new(&gamedata);
    let report = sfkit::audio_convert::cmd_assets_audio_with(&ctx, &params, &watcher)?;
    let count = |key: &str| {
        report
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };
    let line = if shared.dry() {
        format!(
            "(dry) {} would be written, {} current, {} kept as they are, {} failed",
            count("would_write"),
            count("current"),
            count("kept_original"),
            count("failed")
        )
    } else {
        format!(
            "{} written, {} current, {} kept as they are, {} failed",
            count("written"),
            count("current"),
            count("kept_original"),
            count("failed")
        )
    };
    shared.say(format!("audio: {line}"));
    lines.push(line);
    let stopped = cancelled_in(&report);
    if !shared.dry() {
        let outputs = manifest::outputs_in(
            &gamedata.join(sfkit::audio_convert::AUDIO_DIR),
            &gamedata,
            &["opus"],
        );
        let outputs = shared.keep_record(StageId::Audio.key(), stopped, outputs);
        shared.record(
            StageId::Audio.key(),
            sfkit::audio_convert::CONVERTER,
            &format!("opus complexity 10, music pack {pack_label}"),
            "audio/manifest.json (a source hash per file)",
            outputs,
        );
    }
    if stopped {
        return Ok(Ended::Stopped);
    }
    Ok(Ended::Finished(lines.join("; ")))
}

/// A music pack: its tracks under `<location>/sound/...`. A lossless track is placed as it is;
/// an MP3 is decoded to a WAV of the same name, so the converter encodes from the pack's audio
/// (at the pack's quality) instead of the shipped MP3. `None`: stopped.
fn music_pack(shared: &Shared, location: &Path, rep: &Reporter) -> R<Option<String>> {
    let settings = &shared.settings;
    let pack = modpack::identify(location)?;
    shared.say(format!(
        "music pack: {} ({}), {}",
        pack.origin.describe(),
        pack.source.display(),
        pack.contents.describe()
    ));
    let extract_rep = rep.part(0.0, 0.5);
    let extracted = modpack::extract(
        &pack,
        Kind::Music,
        &settings.location,
        &shared.cancel,
        &|d, t| {
            extract_rep.progress(
                d as f64 / t.max(1) as f64,
                format!("music pack: {d} of {t} tracks"),
            )
        },
    )?;
    if extracted.cancelled {
        return Ok(None);
    }
    let Some((decoded, undecodable, total)) =
        decode_lossy_tracks(shared, rep, &settings.location.join("sound"))
    else {
        return Ok(None);
    };
    let mut line = format!(
        "music pack: {} track(s) placed ({} new)",
        extracted.written + extracted.current,
        extracted.written
    );
    if total > 0 {
        line.push_str(&format!(
            ", {decoded} lossy track(s) decoded for the encoder, {undecodable} not decodable"
        ));
    }
    shared.say(line.clone());
    Ok(Some(line))
}

/// Decode the MP3/Ogg tracks below `sound` to WAV beside them (the encoder reads lossless files);
/// `(decoded, not decodable, lossy total)`, `None` when stopped.
fn decode_lossy_tracks(
    shared: &Shared,
    rep: &Reporter,
    sound: &Path,
) -> Option<(usize, usize, usize)> {
    // The converter reads `.flac`/`.wav`: an MP3 (or Ogg) track of the pack becomes a WAV.

    let mut lossy: Vec<PathBuf> = Vec::new();
    let mut stack = vec![sound.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("mp3") || e.eq_ignore_ascii_case("ogg"))
            {
                lossy.push(path);
            }
        }
    }
    let (mut decoded, mut undecodable) = (0usize, 0usize);
    let total = lossy.len();
    for (at, path) in lossy.iter().enumerate() {
        if shared.cancelled() {
            return None;
        }
        let wav = path.with_extension("wav");
        if wav.is_file() {
            decoded += 1;
            continue;
        }
        let written = std::fs::read(path)
            .ok()
            .and_then(|bytes| sf_audio::decode(&bytes).ok())
            .and_then(|audio| {
                let samples: Vec<i16> = audio
                    .raw
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|b| i16::from_le_bytes(*b))
                    .collect();
                sf_audio::riff::encode_wav(audio.sample_rate, audio.channels, &samples).ok()
            })
            .and_then(|bytes| std::fs::write(&wav, bytes).ok());
        if written.is_some() {
            decoded += 1;
        } else {
            undecodable += 1;
        }
        rep.part(0.5, 1.0).progress(
            (at + 1) as f64 / total.max(1) as f64,
            format!("music pack: decoding {} of {total}", at + 1),
        );
    }
    Some((decoded, undecodable, total))
}

/// The HD textures: unpack the Nexus `.7z` (or take its folder), flatten the images, and convert
/// them straight into `textures_hd/<stem>.ktx2`. No upscale run: these are the finished images.
fn hd_textures(shared: &Shared, rep: &Reporter) -> R<Ended> {
    let settings = &shared.settings;
    let gamedata = settings.gamedata();
    let Some(source) = &settings.plan.hd_textures else {
        // No HD set chosen, but an install that already holds one may have been built by the old
        // ground plan: its grounds are made again from the install's own `.dds` (ASSETS-02-7).
        return repair_grounds(shared, rep, None);
    };
    if shared.dry() {
        shared.say(format!(
            "HD textures (dry): {} would be unpacked and its images converted into textures_hd",
            source.display()
        ));
        return Ok(Ended::Finished(
            "(dry run) the HD texture set would be converted".to_string(),
        ));
    }
    let staging = settings.location.join("hd-assets");
    let flat = staging.join("textures");
    let unpacked = staging.join("textures-unpacked");
    let folder = if source.is_file() {
        rep.progress(0.0, format!("unpacking {}", source.display()));
        let _ = std::fs::remove_dir_all(&unpacked);
        let files = hdassets::extract_7z(source, &unpacked)?;
        shared.say(format!("HD textures: {files} file(s) unpacked"));
        unpacked.clone()
    } else {
        source.clone()
    };
    if shared.cancelled() {
        return Ok(Ended::Stopped);
    }
    let _ = std::fs::remove_dir_all(&flat);
    let stems = hdassets::flatten_images(&folder, &flat)?;
    if folder == unpacked {
        let _ = std::fs::remove_dir_all(&unpacked);
    }
    if stems.is_empty() {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{} holds no .png, .dds or .tga images",
            source.display()
        )));
    }
    shared.say(format!("HD textures: {} image(s) to convert", stems.len()));
    let watcher = rep.part(0.1, 1.0).watcher(&shared.cancel, |s| match s {
        Stage::Textures | Stage::Upscale | Stage::TexturesHd => Some((0.0, 1.0)),
        _ => None,
    });
    let params = json!({
        "install": settings.original.display().to_string(),
        "gamedata": gamedata.display().to_string(),
        "limit": 1_000_000u64,
        "install_textures": false,
        "hd": false,
        // The contract with the texture converter (media-r50): a folder of images, each written
        // as `textures_hd/<stem>.ktx2` when the install has a texture of that name.
        "pack_source": flat.display().to_string(),
        "threads": texture_threads(),
    });
    let ctx = sfkit::commands::Context::new(&gamedata);
    let report = sfkit::assets_convert::cmd_assets_convert_with(&ctx, &params, &watcher)?;
    let line = match report.get("texture_pack") {
        Some(group) => format!(
            "HD textures: {} written, {} current, {} failed, {} without a game texture of that name",
            report_count(group, "written"),
            report_count(group, "skipped"),
            report_count(group, "failed"),
            report_count(group, "unmatched_count")
        ),
        None => "HD textures: this build's texture converter does not read pack_source".to_string(),
    };
    shared.say(line.clone());
    let stopped = cancelled_in(&report);
    // Only the files this set made: textures_hd is shared with the upscale.
    let outputs: Vec<String> = stems
        .iter()
        .map(|s| format!("textures_hd/{s}.ktx2"))
        .filter(|rel| gamedata.join(rel).is_file())
        .collect();
    let outputs = shared.keep_record(StageId::HdTextures.key(), stopped, outputs);
    shared.record(
        StageId::HdTextures.key(),
        sf_assets::curated_textures::CONVERTER_TOOL,
        &format!("hd textures {}", source.display()),
        "textures_hd/manifest.json (a source hash per file)",
        outputs,
    );
    if stopped {
        return Ok(Ended::Stopped);
    }
    // The set may have kept grounds made from the far chart's thumbnails (a ready-made set whose
    // own grounds are not the `.dds` the near ground draws): the same rule the game reads names
    // them, and they are made again from the install's `.dds` (ASSETS-02-7).
    let repaired = repair_grounds(shared, rep, Some(&line))?;
    Ok(repaired)
}

/// The old ground plan's outputs in an install's `textures_hd`, made again from the install's own
/// `.dds` - the update every 0.2.x install with an HD pack needs (ASSETS-02-7), and the second half
/// of the HD stage when a set was just converted.
///
/// `after`: the line the set's own conversion wrote, kept in front of this one (a set converted
/// and repaired reports both). `None`: the stage ran for this alone (an install whose HD pack is
/// already placed; `--hd-textures` is not part of the plan).
///
/// The detection is [`crate::packs::old_ground_plan`] - the shared rule: the folder's record's
/// source plan, else the grounds served only from a chart level - and the work is `sfkit`'s
/// `assets.repair` rule `grounds`, which re-upscales those ~240 files and rewrites the pack,
/// keeping the other 4,425. A folder that is current costs one reading and no write.
fn repair_grounds(shared: &Shared, rep: &Reporter, after: Option<&str>) -> R<Ended> {
    let settings = &shared.settings;
    let gamedata = settings.gamedata();
    let files = sfkit::folder_files::FolderFiles::open(&gamedata, "textures_hd");
    if !files.packed() && !files.has_loose() {
        return Ok(Ended::Finished(
            "the install holds no HD texture folder or pack".to_string(),
        ));
    }
    let sources = sf_assets::GamedataDir::at(gamedata.clone()).sources();
    let hd = sf_assets::curated_textures::stems_in_sources(&sources, "textures_hd");
    // The ground stems the install ships a `.dds` for: the picture the near ground draws.
    let dds: Vec<String> = install_ground_dds(&settings.original)?;
    let record: Option<serde_json::Value> = files
        .read("manifest.json")
        .and_then(|bytes| serde_json::from_slice(&bytes).ok());
    let plan = crate::packs::old_ground_plan(&hd, record.as_ref(), dds.iter().map(String::as_str));
    let Some(why) = plan.line() else {
        return Ok(match after {
            Some(line) => Ended::Finished(line.to_string()),
            None => Ended::Finished(
                "the HD ground textures are current (every ground is made from its own .dds)"
                    .to_string(),
            ),
        });
    };
    let line = match after {
        Some(after) => format!("{after}; {why}"),
        None => format!("HD ground textures: {why}"),
    };
    shared.say(line.clone());
    if shared.dry() {
        return Ok(Ended::Finished(format!("(dry run) {line}")));
    }
    let params = serde_json::json!({
        "gamedata": gamedata.display().to_string(),
        "install": settings.original.display().to_string(),
        "rule": "grounds",
        "allow_cpu_upscale": settings.plan.allow_cpu_upscale,
        "strict_upscale": settings.plan.strict_upscale,
    });
    let watcher = rep.part(0.0, 1.0).watcher(&shared.cancel, |s| match s {
        Stage::Textures | Stage::Upscale | Stage::TexturesHd => Some((0.0, 1.0)),
        _ => None,
    });
    let ctx = sfkit::commands::Context::new(&gamedata);
    let report = sfkit::hdrepair::cmd_assets_repair_with(&ctx, &params, &watcher)?;
    let count = |key: &str| {
        report
            .get(key)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };
    let done = format!(
        "HD ground textures: {} ground(s) made again from their own .dds, {} failed; the rest of \
         the set kept",
        count("repaired"),
        count("refused")
    );
    shared.say(done.clone());
    // The stage record names the whole folder again, as a repair does (`app::repair_hd`): the
    // re-make changed only some entries and the record states the new plan now.
    let served = crate::pack::outputs_served(&gamedata, "textures_hd", &["ktx2"]);
    let outputs = shared.keep_record(StageId::HdTextures.key(), false, served);
    shared.record(
        StageId::HdTextures.key(),
        sf_assets::curated_textures::CONVERTER_TOOL,
        &format!("hd textures repaired from the install's .dds ({line})"),
        "textures_hd/manifest.json (the pack's per-output record)",
        outputs,
    );
    if count("refused") > 0 {
        return Ok(Ended::Partial(done));
    }
    Ok(Ended::Finished(done))
}

/// The ground stems the original install ships a `.dds` for (`texture/landscape_<n>_<kind>.dds`),
/// read from its own tree: the picture each ground is drawn from (MAP-01-22, ASSETS-02-7).
fn install_ground_dds(original: &Path) -> R<Vec<String>> {
    let mut vfs = sf_io::vfs::Vfs::new();
    let _ = sf_assets::gamedata::mount_install_base(&mut vfs, original, "");
    let mut out: Vec<String> = vfs
        .keys()
        .iter()
        .filter_map(|key| {
            let file = key.strip_prefix("texture/")?;
            if file.contains('/') || !file.ends_with(".dds") {
                return None;
            }
            let stem = sf_assets::curated_textures::texture_stem(file);
            sf_assets::curated_textures::is_ground_stem(&stem).then_some(stem)
        })
        .collect();
    out.sort();
    out.dedup();
    Ok(out)
}

/// One speech language into `<install>/languages/<tag>` (crate::speech): the install's current
/// speech files, converted by the audio rule, so another language's download can replace them.
fn speech(shared: &Shared, rep: &Reporter) -> R<Ended> {
    let settings = &shared.settings;
    let Some(tag) = settings.plan.speech else {
        return Ok(Ended::Finished("no speech language chosen".to_string()));
    };
    // The recordings may come from another installation or a disc folder (`--speech-source`);
    // the original's own speech is the default.
    let source = settings
        .plan
        .speech_source
        .clone()
        .unwrap_or_else(|| settings.original.clone());
    let stage = format!("speech:{tag}");
    let tool = sfkit::audio_convert::CONVERTER;
    let tool_settings = format!("speech {tag}, opus complexity 10");
    let watcher = rep.watcher(&shared.cancel, |s| {
        (s == Stage::Sound).then_some((0.0, 1.0))
    });
    let trusted = shared.trusted(&stage, tool, &tool_settings);
    let report = crate::speech::import(
        &source,
        &settings.location,
        Some(tag),
        &trusted,
        settings.plan.speech_limit,
        shared.dry(),
        &watcher,
    )?;
    let line = report.line(shared.dry());
    shared.say(format!("speech ({tag}) from {}: {line}", source.display()));
    if !shared.dry() {
        let outputs = shared.keep_record(&stage, report.cancelled, report.outputs.clone());
        shared.record(
            &stage,
            tool,
            &tool_settings,
            "languages/<tag>/sound/speech (a source hash per file in the folder's manifest.json)",
            outputs,
        );
    }
    if report.cancelled {
        return Ok(Ended::Stopped);
    }
    if report.failed > 0 {
        return Ok(Ended::Partial(format!("{} failed; {line}", report.failed)));
    }
    Ok(Ended::Finished(line))
}

/// The editor's `resources\` folder (crate::resources_stage): the install's readable Lua text and
/// its original maps. A re-run whose sources are unchanged writes nothing.
fn resources(shared: &Shared, rep: &Reporter) -> R<Ended> {
    let settings = &shared.settings;
    let cancel = {
        let flag = Arc::clone(&shared.cancel);
        move || flag.load(Ordering::Relaxed)
    };
    let report = crate::resources_stage::fill(
        &settings.original,
        &settings.location,
        shared.dry(),
        &cancel,
        &|done, total| {
            rep.progress(
                if total == 0 {
                    1.0
                } else {
                    done as f64 / total as f64
                },
                format!("editor resources: {done} of {total} file(s)"),
            );
        },
    )?;
    let line = report.line(shared.dry());
    shared.say(format!("editor resources: {line}"));
    if report.failed > 0 {
        let first = report
            .failures
            .first()
            .cloned()
            .unwrap_or_else(|| "unknown".to_string());
        return Ok(Ended::Partial(format!(
            "{} failed ({first}); {line}",
            report.failed
        )));
    }
    if !shared.dry() {
        let dir = settings
            .location
            .join(crate::resources_stage::RESOURCES_DIR);
        let outputs = manifest::outputs_in(&dir, &settings.location, &[]);
        shared.record(
            StageId::Resources.key(),
            crate::resources_stage::TOOL,
            "modding/Original Scripts + the original map/",
            "resources/manifest.json (a source hash per file)",
            outputs,
        );
    }
    Ok(Ended::Finished(line))
}

/// The soundtrack: place the item's tracks in the copy's `sound/` tree (the encoder takes a lossless
/// file beside the MP3 it replaces), decode lossy ones, then run the audio converter over the copy.
fn soundtrack(shared: &Shared, rep: &Reporter) -> R<Ended> {
    let settings = &shared.settings;
    let Some(item) = &settings.plan.soundtrack else {
        return Ok(Ended::Finished("no soundtrack chosen".to_string()));
    };
    if shared.dry() {
        return Ok(Ended::Finished(format!(
            "(dry run) the soundtrack {} would be placed in the copy and encoded",
            item.display()
        )));
    }
    rep.progress(0.0, "waiting for the copy".to_string());
    if !shared.wait_install() {
        if shared.cancelled() {
            return Ok(Ended::Stopped);
        }
        return Ok(Ended::Partial(
            "the copy did not complete, so the soundtrack has nowhere to go".to_string(),
        ));
    }
    let tracks = hdassets::soundtrack_tracks(item);
    if tracks.is_empty() {
        return Err(Error::new(ErrorKind::Schema).context(format!(
            "{} holds no .flac, .wav, .mp3 or .ogg tracks",
            item.display()
        )));
    }
    let sound = settings.location.join("sound");
    let place_rep = rep.part(0.0, 0.1);
    let (mut placed, mut current) = (0usize, 0usize);
    for (at, (from, rel)) in tracks.iter().enumerate() {
        if shared.cancelled() {
            return Ok(Ended::Stopped);
        }
        let to = sound.join(rel);
        let same = matches!(
            (std::fs::metadata(from), std::fs::metadata(&to)),
            (Ok(a), Ok(b)) if a.len() == b.len()
        );
        if same {
            current += 1;
        } else {
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent)
                    .map_err(|e| err_io("create the sound folder", e))?;
            }
            std::fs::copy(from, &to).map_err(|e| err_io("copy a soundtrack track", e))?;
            placed += 1;
        }
        place_rep.progress(
            (at + 1) as f64 / tracks.len() as f64,
            format!("soundtrack: {} of {} tracks", at + 1, tracks.len()),
        );
    }
    let Some((decoded, undecodable, lossy)) =
        decode_lossy_tracks(shared, &rep.part(0.1, 0.2), &sound)
    else {
        return Ok(Ended::Stopped);
    };
    let mut lines = vec![format!(
        "soundtrack: {placed} track(s) placed, {current} current{}",
        if lossy > 0 {
            format!(", {decoded} lossy decoded, {undecodable} not decodable")
        } else {
            String::new()
        }
    )];
    if let Some(first) = lines.first() {
        shared.say(first.clone());
    }
    let label = format!("soundtrack {}", item.display());
    let rest = encode_sounds(
        shared,
        &rep.part(0.2, 1.0),
        &settings.location,
        Vec::new(),
        &label,
    )?;
    match rest {
        Ended::Finished(line) => {
            lines.push(line);
            Ok(Ended::Finished(lines.join("; ")))
        }
        other => Ok(other),
    }
}
/// The HD source cache: `%LOCALAPPDATA%\OpenForce\hd-sources`, or `OPENFORCE_HD_SOURCES`.
pub fn hd_sources_dir() -> Option<PathBuf> {
    if let Some(dir) = std::env::var_os("OPENFORCE_HD_SOURCES").filter(|v| !v.is_empty()) {
        return Some(PathBuf::from(dir));
    }
    let local = std::env::var_os("LOCALAPPDATA").filter(|v| !v.is_empty())?;
    Some(PathBuf::from(local).join("OpenForce").join("hd-sources"))
}

/// The PNGS the upscaler made in `<gamedata>/textures_hd` (the folder is flat).
fn hd_pngs(dir: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return Vec::new();
    };
    let mut out: Vec<PathBuf> = entries
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case("png")))
        .collect();
    out.sort();
    out
}

/// Move a file to `target`, preferring a hard link on the same volume (no second copy) and
/// falling back to a copy. Returns whether `target` now holds it.
fn link_or_copy(from: &Path, target: &Path) -> bool {
    if let Some(parent) = target.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    if target.is_file() {
        return true;
    }
    std::fs::hard_link(from, target).is_ok() || std::fs::copy(from, target).is_ok()
}

/// Put the cached HD sources back into `<gamedata>/textures_hd` before the textures stage looks
/// for them (a hard link where the volumes allow it, so the install pays no second copy). Only
/// when the player keeps the cache; returns the count and the bytes.
pub fn seed_hd_sources(gamedata: &Path, say: &dyn Fn(String)) -> (usize, u64) {
    seed_hd_sources_from(
        gamedata,
        hd_sources_dir().filter(|d| d.is_dir()).as_deref(),
        say,
    )
}

/// [`seed_hd_sources`] with the cache named: a test gives its own folder, and a caller that has
/// the path reads it without asking the environment twice.
pub fn seed_hd_sources_from(
    gamedata: &Path,
    cache: Option<&Path>,
    say: &dyn Fn(String),
) -> (usize, u64) {
    let Some(cache) = cache else {
        return (0, 0);
    };
    let dir = gamedata.join("textures_hd");
    let mut placed = 0;
    let mut bytes = 0;
    for path in hd_pngs(cache) {
        let Some(name) = path.file_name() else {
            continue;
        };
        let target = dir.join(name);
        if target.is_file() {
            continue;
        }
        if link_or_copy(&path, &target) {
            placed += 1;
            bytes += std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
        }
    }
    if placed > 0 {
        say(format!(
            "textures: {placed} HD source(s) ({:.2} GiB) taken from the cache {} - no new upscale",
            bytes as f64 / f64::from(1u32 << 30),
            cache.display()
        ));
    }
    (placed, bytes)
}

/// After the textures stage: the upscaler's PNG sources leave the install. With
/// `keep_hd_sources` they are first put in the cache (hard link, else a copy) and then removed
/// from the install; without it they are simply removed. A file the cache could not take stays,
/// so a cache failure never loses data. Returns `(removed, bytes)` for the log.
pub fn stash_hd_sources(gamedata: &Path, keep: bool, say: &dyn Fn(String)) -> (usize, u64) {
    let cache = keep.then(hd_sources_dir).flatten();
    stash_hd_sources_in(gamedata, cache.as_deref(), say)
}

/// [`stash_hd_sources`] with the cache named (`None`: remove them from the install).
pub fn stash_hd_sources_in(
    gamedata: &Path,
    cache: Option<&Path>,
    say: &dyn Fn(String),
) -> (usize, u64) {
    let dir = gamedata.join("textures_hd");
    let mut removed = 0;
    let mut bytes = 0;
    for path in hd_pngs(&dir) {
        let size = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
        if let (Some(cache), Some(name)) = (cache, path.file_name()) {
            if !link_or_copy(&path, &cache.join(name)) {
                say(format!(
                    "textures: could not move {} to the HD cache; it stays in the install",
                    path.display()
                ));
                continue;
            }
        }
        if std::fs::remove_file(&path).is_ok() {
            removed += 1;
            bytes += size;
        }
    }
    if removed > 0 {
        say(format!(
            "textures: {removed} HD source PNG(s) ({:.2} GiB) moved {}{}",
            bytes as f64 / f64::from(1u32 << 30),
            if cache.is_some() {
                "to the cache "
            } else {
                "out of the install (use --keep-hd-sources to keep them for faster updates)"
            },
            cache.map(|d| d.display().to_string()).unwrap_or_default()
        ));
    }
    (removed, bytes)
}

/// Videos: every shipped cutscene through the transcoder, weighted by its size. A cutscene whose
/// outputs are newer than its `.bik` is current.
fn videos(shared: &Shared, rep: &Reporter) -> R<Ended> {
    let settings = &shared.settings;
    let gamedata = settings.gamedata();
    let source_dir = settings.original.join("videos");
    let out = gamedata.join("videos");
    // An ffmpeg shipped beside the setup comes first, unless the player named one.
    let beside = sf_install::exe_dir()
        .map(|dir| dir.join(sf_install::program_file("ffmpeg")))
        .filter(|p| p.is_file());
    let named = std::env::var_os(sf_io::bik_transcode::FFMPEG_ENV).is_some_and(|v| !v.is_empty());
    // A dry run needs no encoder: a pair is judged by what is there.
    let transcoder = if shared.dry() {
        None
    } else {
        Some(match beside {
            Some(program) if !named => sf_io::bik_transcode::Transcoder::with_program(program),
            _ => sf_io::bik_transcode::Transcoder::locate().map_err(|e| {
                Error::new(ErrorKind::Unsupported).context(format!(
                    "the cutscenes need ffmpeg (beside the setup, SPELLFORCE_FFMPEG or PATH): {e}"
                ))
            })?,
        })
    };
    if shared.dry() {
        shared.say("videos (dry): the cutscene pairs are checked; none is encoded".to_string());
    } else {
        std::fs::create_dir_all(&out).map_err(|e| err_io("create the videos folder", e))?;
        shared.say(
            "videos: H.264 + Opus (about five minutes for the seven; the faster choice of 2026-11-24)"
                .to_string(),
        );
    }
    // A pair of either form is current: an install converted before the 2026-11-24 ruling holds
    // AV1 pairs and a re-run must not re-encode them (they stay until the player re-converts the
    // videos, which he does by removing them). A missing or half-written pair is converted to
    // H.264.
    let current_extensions: &[&str] = &[sf_io::bik_transcode::STREAM_VIDEO_EXTENSION, "av1"];
    let present: Vec<(String, u64)> = CUTSCENES
        .iter()
        .filter(|stem| {
            settings
                .plan
                .cutscenes
                .as_ref()
                .is_none_or(|only| only.iter().any(|s| s.eq_ignore_ascii_case(stem)))
        })
        .filter_map(|stem| {
            let size = std::fs::metadata(source_dir.join(format!("{stem}.bik")))
                .ok()?
                .len();
            Some(((*stem).to_string(), size))
        })
        .collect();
    let total: u64 = present.iter().map(|(_, s)| s).sum::<u64>().max(1);
    let mut done = 0u64;
    let (mut written, mut current, mut failed) = (0usize, 0usize, 0usize);
    let mut would = 0usize;
    let mut stopped = false;
    // The first failure's one-line reason, for the stage's own line (the whole error is in the
    // log).
    let mut reason: Option<String> = None;
    for (stem, size) in &present {
        if shared.cancelled() {
            stopped = true;
            break;
        }
        let input = source_dir.join(format!("{stem}.bik"));
        // `credits.bik` carries no audio track (its Bink header says so): its output is the
        // video stream alone; every other clip has both streams. The same reading gives the meta
        // sidecar the player paces from once the Bink file is not in the install.
        let summary = sf_io::bik::Bik::summarize_file(&input).ok();
        let audio = summary.as_ref().is_none_or(|s| s.audio);
        let streams = if audio { 2 } else { 1 };
        // A pair already in `videos.ofpak` (a packed install) is current without a loose file.
        let packed = crate::pack::pair_packed(&gamedata, stem, audio);
        if packed || outputs_newer(&out, stem, &input, current_extensions) >= streams {
            current += 1;
            if !packed && !shared.dry() {
                write_meta(&out, stem, summary.as_ref());
            }
        } else if shared.dry() {
            would += 1;
            shared.say(format!("videos (dry): {stem} would be converted"));
        } else {
            rep.progress(
                done as f64 / total as f64,
                format!("{stem}: converting ({:.0} MiB)", *size as f64 / 1_048_576.0),
            );
            // ffmpeg's own progress moves the bar inside the clip (extro2 runs 25 minutes), so
            // the bar and the ETA do not stand still on a long cutscene.
            let within = |fraction: f64| {
                rep.progress(
                    (done as f64 + *size as f64 * fraction) / total as f64,
                    format!(
                        "{stem}: converting ({:.0} MiB), {:.0}% of this clip",
                        *size as f64 / 1_048_576.0,
                        fraction * 100.0
                    ),
                );
            };
            let Some(transcoder) = transcoder.as_ref() else {
                continue;
            };
            match transcoder.transcode_streams_progress(
                &input,
                &out,
                shared.cancel.as_ref(),
                &within,
            ) {
                Ok(report) => {
                    written += 1;
                    shared.say(format!(
                        "videos: {stem} ready ({} frames, {:.0} s)",
                        report.access_units, report.wall_seconds
                    ));
                }
                Err(_) if shared.cancelled() => {
                    stopped = true;
                    break;
                }
                Err(e) => {
                    failed += 1;
                    shared.say(format!("videos: {stem} failed: {e}"));
                    if reason.is_none() {
                        reason = Some(format!("{stem}: {}", one_line(&e.to_string(), 160)));
                    }
                    // A child the driver killed for silence is the machine or the install not
                    // answering, not this movie: the next one would wait out the same limit.
                    if sf_io::bik_transcode::is_stalled(&e) {
                        shared.say(
                            "videos: the conversion stopped answering; the remaining cutscenes \
                             are left for the next run"
                                .to_string(),
                        );
                        break;
                    }
                }
            }
            // A pair just converted has no meta yet; the packed install needs one.
            write_meta(&out, stem, summary.as_ref());
        }
        done += size;
        rep.progress(
            done as f64 / total as f64,
            format!(
                "{} of {} cutscenes",
                written + current + would + failed,
                present.len()
            ),
        );
    }
    if shared.dry() {
        let line = format!(
            "(dry) {would} cutscene(s) would be converted, {current} current, {failed} failed"
        );
        return Ok(Ended::Finished(line));
    }
    let outputs: Vec<String> = manifest::outputs_in(&out, &gamedata, &[])
        .into_iter()
        // The converted streams share `videos/` with the original's `.bik` files at the install
        // root: those are the original's, never this stage's outputs (a stale-output sweep must
        // not be able to reach them).
        .filter(|p| !p.ends_with(".tmp") && !p.to_ascii_lowercase().ends_with(".bik"))
        .collect();
    let outputs = shared.keep_record(StageId::Videos.key(), stopped, outputs);
    shared.record(
        StageId::Videos.key(),
        "ffmpeg (sf_io::bik_transcode)",
        "codec h264; all seven cutscenes",
        "the .bik's write time (an output older than its cutscene is redone)",
        outputs,
    );
    // The codec is recorded on its own, so the manifest names what the stage wrote (a run that
    // found every pair current writes nothing and leaves the record as it was).
    if written > 0 {
        shared.set_video_codec("h264");
    }
    if stopped {
        return Ok(Ended::Stopped);
    }
    let line = format!("{written} converted, {current} current, {failed} failed");
    let line = match reason {
        Some(reason) => format!("{line}: {reason}"),
        None => line,
    };
    if failed > 0 {
        return Ok(Ended::Partial(line));
    }
    Ok(Ended::Finished(line))
}

/// A text cut to `max` characters on one line, for a stage's own line (an error's contexts carry
/// newlines and paths; the whole text stays in the log).
fn one_line(text: &str, max: usize) -> String {
    let flat = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if flat.chars().count() <= max {
        return flat;
    }
    let mut cut: String = flat.chars().take(max).collect();
    cut.push('…');
    cut
}

/// Write `<out>/<stem>.meta` (the frame rate and length the player paces a converted pair from
/// once the Bink file is not in the install). Only a current file is left alone.
fn write_meta(out: &Path, stem: &str, summary: Option<&sf_io::bik::Summary>) {
    let Some(summary) = summary else {
        return;
    };
    let Some(bytes) = crate::pack::video_meta(summary) else {
        return;
    };
    let path = out.join(format!("{stem}.{}", sf_io::bik_transcode::META_EXTENSION));
    let current = std::fs::read(&path).is_ok_and(|have| have == bytes);
    if !current && std::fs::write(&path, &bytes).is_err() {
        // A meta the stage cannot write is a warning: the pair itself still plays while the
        // `.bik` is in the install, and the next run writes it.
        eprintln!("warning: could not write {}", path.display());
    }
}

/// How many stream files in `out` are named `<stem>.<one of video_extensions>` or
/// `<stem>.opus` and newer than `input`.
///
/// Only the two streams count: the `<stem>.crop` sidecar is written with them, so counting every
/// `<stem>.*` would call a pair current while one half is still missing.
///
/// The transcoder writes the `<stem>.crop` sidecar **last**, after the stream pair verified, and
/// deletes a failed or stopped pair. A run killed mid-encode (power loss, a killed process) leaves
/// both streams half written and newer than the cutscene but no sidecar, so a pair without a
/// current sidecar is never current: it is redone, not taken as finished.
fn outputs_newer(out: &Path, stem: &str, input: &Path, video_extensions: &[&str]) -> usize {
    let Some(source) = std::fs::metadata(input).and_then(|m| m.modified()).ok() else {
        return 0;
    };
    let sidecar = out.join(format!("{stem}.{}", sf_io::bik_transcode::CROP_EXTENSION));
    let finished = std::fs::metadata(&sidecar)
        .and_then(|m| m.modified())
        .is_ok_and(|t| t >= source);
    if !finished {
        return 0;
    }
    let Ok(entries) = std::fs::read_dir(out) else {
        return 0;
    };
    entries
        .flatten()
        .filter(|e| {
            let path = e.path();
            let extension = path.extension().and_then(|x| x.to_str());
            let is_stream = extension.is_some_and(|x| {
                x == sf_io::bik_transcode::STREAM_AUDIO_EXTENSION || video_extensions.contains(&x)
            });
            path.file_stem()
                .is_some_and(|s| s.to_string_lossy().eq_ignore_ascii_case(stem))
                && is_stream
                && e.metadata()
                    .and_then(|m| m.modified())
                    .is_ok_and(|t| t >= source)
        })
        .count()
}

/// Unpack `mesh/`, `skinning/` and `animation/` from the install's paks into `loose`, once.
/// `false`: stopped.
///
/// A marker (`.loose.json`) records the install fingerprint and how many files were written; a
/// matching marker with the folder trees present skips the unpack.
fn unpack_loose(install: &Path, loose: &Path, shared: &Shared, rep: &Reporter) -> R<bool> {
    let marker = loose.join(".loose.json");
    let fingerprint = manifest::install_fingerprint(install);
    let ready = std::fs::read_to_string(&marker)
        .ok()
        .and_then(|text| serde_json::from_str::<serde_json::Value>(&text).ok())
        .and_then(|value| {
            value
                .get("install")
                .and_then(|v| v.as_str())
                .map(str::to_string)
        })
        .is_some_and(|value| value == fingerprint)
        && loose.join("mesh").is_dir()
        && loose.join("skinning").is_dir();
    if ready {
        rep.progress(1.0, "the loose mesh tree is already unpacked".to_string());
        return Ok(true);
    }
    let mut vfs = Vfs::new();
    let paks = pak_files(install)?;
    if paks.is_empty() {
        return Err(Error::new(ErrorKind::Io)
            .context(format!("no paks in {}", install.join("pak").display())));
    }
    for pak in &paks {
        vfs.add_pak("", pak)
            .map_err(|e| Error::new(ErrorKind::Parse).context(format!("{}: {e}", pak.display())))?;
    }
    let mut keys: Vec<String> = vfs
        .keys()
        .into_iter()
        .filter(|key| {
            LOOSE_FOLDERS.iter().any(|folder| {
                key.strip_prefix(folder)
                    .is_some_and(|rest| rest.starts_with('/'))
            })
        })
        .map(str::to_string)
        .collect();
    keys.sort();
    let total = keys.len() as u64;
    let mut written = 0u64;
    for key in &keys {
        if shared.cancelled() {
            return Ok(false);
        }
        let Ok(bytes) = vfs.read_virtual(key) else {
            continue;
        };
        let path = loose.join(key.replace('\\', "/"));
        if let Some(parent) = path.parent() {
            std::fs::create_dir_all(parent).map_err(|e| err_io("create the loose tree", e))?;
        }
        std::fs::write(&path, bytes).map_err(|e| {
            Error::new(ErrorKind::Io)
                .context(format!("write {}", path.display()))
                .context(e.to_string())
        })?;
        written += 1;
        if written.is_multiple_of(500) || written == total {
            rep.progress(
                written as f64 / total.max(1) as f64,
                format!("unpacking the meshes: {written} of {total} files"),
            );
        }
    }
    let marker_text = json!({
        "install": fingerprint,
        "files": written,
        "folders": LOOSE_FOLDERS,
    });
    std::fs::write(&marker, marker_text.to_string())
        .map_err(|e| err_io("write the unpack marker", e))?;
    shared.say(format!(
        "HD models: unpacked {written} file(s) from {} pak(s)",
        paks.len()
    ));
    Ok(true)
}

/// The install's paks, in the order the engine mounts them.
fn pak_files(install: &Path) -> R<Vec<PathBuf>> {
    let dir = install.join("pak");
    let entries = std::fs::read_dir(&dir).map_err(|e| {
        Error::new(ErrorKind::Io)
            .context(format!("read {}", dir.display()))
            .context(e.to_string())
    })?;
    let mut paks: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("pak"))
        })
        .collect();
    sf_render::art::sort_paks(&mut paks);
    Ok(paks)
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
    fn a_real_run_schedules_every_stage_a_plan_can_hold() {
        // Every variant, matched without a wildcard: a new stage must say where a real run
        // starts it (the CPU queue, the textures lane, or the closing pack).
        let all = [
            StageId::Install,
            StageId::Mods,
            StageId::Resources,
            StageId::Packs,
            StageId::Textures,
            StageId::HdTextures,
            StageId::Models,
            StageId::Faces,
            StageId::Speech,
            StageId::Audio,
            StageId::Soundtrack,
            StageId::Videos,
            StageId::Pack,
        ];
        for id in all {
            let on_cpu_queue = match id {
                StageId::Textures | StageId::HdTextures | StageId::Pack => false,
                StageId::Install
                | StageId::Mods
                | StageId::Resources
                | StageId::Packs
                | StageId::Models
                | StageId::Faces
                | StageId::Speech
                | StageId::Audio
                | StageId::Soundtrack
                | StageId::Videos => true,
            };
            let queued = CPU_QUEUE.iter().filter(|q| **q == id).count();
            assert_eq!(queued, usize::from(on_cpu_queue), "{id:?}");
        }
        assert_eq!(CPU_QUEUE.first(), Some(&StageId::Install));
    }

    fn installed_root(name: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!(
            "openforce-setup-current-{name}-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("pak")).unwrap();
        root
    }

    /// The manifest a clean run of `plan` leaves: every stage's signature and an output record.
    fn after_a_run(plan: &Plan) -> Manifest {
        let mut manifest = Manifest {
            install_fingerprint: "the install".to_string(),
            ..Manifest::default()
        };
        for id in plan.stages() {
            manifest
                .stage_plan
                .insert(id.key().to_string(), plan.stage_signature(id));
            manifest.stages.insert(
                id.key().to_string(),
                crate::manifest::StageRecord::default(),
            );
        }
        manifest
    }

    /// The owner's rule: a mod-only change (the asset plan is the one that ran) runs the mods
    /// step and nothing else; every other stage reports up to date.
    #[test]
    fn a_mod_only_change_runs_only_the_mods_step() {
        let root = installed_root("mods-only");
        let plan = Plan::default();
        let previous = after_a_run(&plan);
        let current = current_stages(&plan, &previous, &root, true);
        let to_run: Vec<StageId> = plan
            .stages()
            .into_iter()
            .filter(|id| !current.contains(id))
            .collect();
        assert_eq!(to_run, vec![StageId::Mods], "{current:?}");
        let _ = std::fs::remove_dir_all(&root);
    }

    /// Another changed choice runs its own stage only: a new upscale factor reruns the
    /// textures, not the audio, the models or the copy.
    #[test]
    fn a_changed_choice_reruns_only_its_stage() {
        let root = installed_root("one-choice");
        let plan = Plan::default();
        let previous = after_a_run(&plan);
        let changed = Plan {
            upscale: Some(Upscale::X4),
            ..Plan::default()
        };
        let current = current_stages(&changed, &previous, &root, true);
        let to_run: Vec<StageId> = changed
            .stages()
            .into_iter()
            .filter(|id| !current.contains(id))
            .collect();
        assert!(to_run.contains(&StageId::Textures), "{to_run:?}");
        assert!(to_run.contains(&StageId::Mods), "{to_run:?}");
        for other in [
            StageId::Install,
            StageId::Resources,
            StageId::Models,
            StageId::Faces,
            StageId::Audio,
            StageId::Videos,
            StageId::Pack,
        ] {
            assert!(!to_run.contains(&other), "{other:?} in {to_run:?}");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A changed original game, a missing output or a manifest with no signatures runs the
    /// stages again.
    #[test]
    fn a_changed_install_a_missing_output_or_no_record_is_not_current() {
        let root = installed_root("not-current");
        let plan = Plan::default();
        let previous = after_a_run(&plan);
        assert!(current_stages(&plan, &previous, &root, false).is_empty());
        // One recorded output that is gone makes its stage run.
        let mut missing = previous.clone();
        missing.stages.insert(
            StageId::Textures.key().to_string(),
            crate::manifest::StageRecord {
                outputs: vec!["textures/gone.ktx2".to_string()],
                ..crate::manifest::StageRecord::default()
            },
        );
        let current = current_stages(&plan, &missing, &root, true);
        assert!(!current.contains(&StageId::Textures));
        assert!(current.contains(&StageId::Audio), "{current:?}");
        // An interrupted run cleared them: nothing is current.
        let cleared = Manifest {
            install_fingerprint: "the install".to_string(),
            ..Manifest::default()
        };
        assert!(current_stages(&plan, &cleared, &root, true).is_empty());
        let _ = std::fs::remove_dir_all(&root);
    }

    /// A stage's signature covers every field: two plans with one field changed differ in at
    /// least one stage (the conservative direction), and the mods stage's signature is the same.
    #[test]
    fn every_plan_field_reaches_a_signature() {
        let plan = Plan::default();
        let fields = plan.field_text();
        // Every irrelevant name is a real field (a typo would silently mean "relevant").
        let names: Vec<&str> = fields.iter().map(|(n, _)| *n).collect();
        for id in plan.stages() {
            for irrelevant in irrelevant_to(id) {
                assert!(names.contains(irrelevant), "{id:?}: {irrelevant}");
            }
        }
        assert_eq!(
            plan.stage_signature(StageId::Mods),
            Plan::default().stage_signature(StageId::Mods)
        );
        let changed = Plan {
            upscale: Some(Upscale::X8),
            ..Plan::default()
        };
        assert_ne!(
            plan.stage_signature(StageId::Textures),
            changed.stage_signature(StageId::Textures)
        );
        assert_eq!(
            plan.stage_signature(StageId::Audio),
            changed.stage_signature(StageId::Audio),
            "the upscale is not the audio's input"
        );
        let other_location = Plan {
            location: PathBuf::from("D:/another"),
            ..Plan::default()
        };
        for id in plan.stages().into_iter().filter(|id| *id != StageId::Mods) {
            assert_ne!(
                plan.stage_signature(id),
                other_location.stage_signature(id),
                "{id:?}: the location is every stage's"
            );
        }
    }

    #[test]
    fn the_hd_assets_have_stages_of_their_own_and_the_soundtrack_takes_the_audio_slot() {
        let plan = Plan {
            textures: false,
            upscale: None,
            models: false,
            faces: false,
            videos: false,
            pack: false,
            hd_textures: Some(PathBuf::from("hd.7z")),
            soundtrack: Some(PathBuf::from("item")),
            ..Plan::default()
        };
        assert_eq!(
            plan.stages(),
            vec![
                StageId::Install,
                StageId::Mods,
                StageId::Resources,
                StageId::HdTextures,
                StageId::Soundtrack
            ]
        );
        assert!(StageId::HdTextures.gpu() && !StageId::Soundtrack.gpu());
        assert_eq!(plan.cost_key(StageId::HdTextures), "hd_textures");
        assert_eq!(plan.cost_key(StageId::Soundtrack), "soundtrack");
        // Neither goes through the mod-pack fields.
        assert!(plan.texture_pack.is_none() && plan.music_pack.is_none());
    }
    #[test]
    fn a_video_pair_without_its_sidecar_is_a_killed_run_and_not_current() {
        let dir =
            std::env::temp_dir().join(format!("openforce-setup-video-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let input = dir.join("extro.bik");
        std::fs::write(&input, b"bik").unwrap();
        std::fs::write(dir.join("extro.av1"), b"half").unwrap();
        std::fs::write(dir.join("extro.opus"), b"half").unwrap();
        // Both streams are there and newer than the cutscene, but the run never finished.
        let current = ["h264", "av1"];
        assert_eq!(outputs_newer(&dir, "extro", &input, &current), 0);
        std::fs::write(dir.join("extro.crop"), b"none").unwrap();
        assert_eq!(outputs_newer(&dir, "extro", &input, &current), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn an_error_keeps_one_line_for_the_stage() {
        let text = "sf error [io]: ffmpeg showed no progress for 300 s while measuring the crop \
                    for D:\\games\\videos\\credits.bik: killed it (pid 4711)\n\tand the rest";
        let flat = one_line(text, 60);
        assert_eq!(
            flat.chars().count(),
            61,
            "60 characters and the ellipsis: {flat}"
        );
        assert!(
            flat.starts_with("sf error [io]: ffmpeg showed no progress"),
            "{flat}"
        );
        assert!(flat.ends_with('…'), "{flat}");
        assert!(!flat.contains('\n') && !flat.contains("  "), "{flat}");
        assert_eq!(one_line("short", 60), "short");
    }

    /// The HD sources' removal is the textures stage's own last step and touches `.png` files in
    /// `textures_hd/` only (the upscaler's working images, which are never packed): the converted
    /// outputs, the owner's data and every other file stay, and the pack serves the `ktx2`.
    #[test]
    fn the_staged_hd_sources_leave_only_after_their_outputs_exist() {
        let root = scratch_dir("stash");
        std::fs::create_dir_all(root.join("textures_hd")).unwrap();
        std::fs::write(root.join("textures_hd/a.png"), b"working").unwrap();
        std::fs::write(root.join("textures_hd/a.ktx2"), b"converted").unwrap();
        std::fs::write(root.join("textures_hd/notes.txt"), b"mine").unwrap();
        std::fs::create_dir_all(root.join("data")).unwrap();
        std::fs::write(root.join("data/GameData.cff"), b"cff").unwrap();
        std::fs::write(root.join("videos.ofpak"), b"videos").unwrap();
        std::fs::write(root.join("openforce.cfg"), b"cfg").unwrap();
        let (removed, bytes) = stash_hd_sources(&root, false, &|_| {});
        assert_eq!((removed, bytes), (1, 7));
        assert!(!root.join("textures_hd/a.png").exists());
        for name in [
            "textures_hd/a.ktx2",
            "textures_hd/notes.txt",
            "data/GameData.cff",
            "videos.ofpak",
            "openforce.cfg",
        ] {
            assert!(root.join(name).is_file(), "{name} was removed");
        }
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_converted_folders_sit_at_the_install_root() {
        let settings = Settings {
            original: PathBuf::from("orig"),
            location: PathBuf::from("loc"),
            plan: Plan::default(),
            record_settings: false,
            dry_run: false,
            config: None,
        };
        assert_eq!(settings.gamedata(), PathBuf::from("loc"));
    }

    /// The stash/restore round trip is idempotent across runs: the cache's sources are linked
    /// back, and stashing them again leaves both sides exactly as they were - nothing copied a
    /// second time, nothing lost, nothing left loose in the install. A run that finds them
    /// current does this every time; it must not move 0.87 GiB about or lose a file.
    #[test]
    fn the_hd_source_cache_round_trip_is_idempotent() {
        let root = scratch_dir("hd-cache-round-trip");
        let gamedata = root.join("gamedata");
        let cache = root.join("cache");
        std::fs::create_dir_all(gamedata.join("textures_hd")).unwrap();
        std::fs::create_dir_all(&cache).unwrap();
        std::fs::write(gamedata.join("textures_hd/aa.png"), b"one").unwrap();
        std::fs::write(gamedata.join("textures_hd/bb.png"), b"two").unwrap();
        let (removed, bytes) = stash_hd_sources_in(&gamedata, Some(&cache), &|_| {});
        assert_eq!((removed, bytes), (2, 6));
        assert!(hd_pngs(&gamedata.join("textures_hd")).is_empty());
        assert_eq!(hd_pngs(&cache).len(), 2);
        for _ in 0..2 {
            let (placed, _) = seed_hd_sources_from(&gamedata, Some(&cache), &|_| {});
            assert_eq!(placed, 2, "the cache's sources are linked back");
            let (removed, _) = stash_hd_sources_in(&gamedata, Some(&cache), &|_| {});
            assert_eq!(removed, 2);
        }
        assert!(
            hd_pngs(&gamedata.join("textures_hd")).is_empty(),
            "the install keeps no source after the stage"
        );
        for (name, bytes) in [("aa.png", b"one"), ("bb.png", b"two")] {
            assert_eq!(
                std::fs::read(cache.join(name)).unwrap(),
                bytes.to_vec(),
                "{name} changed in the cache"
            );
        }
        // Without the cache the sources are removed, and the second run has nothing to remove.
        let (removed, _) = stash_hd_sources(&gamedata, false, &|_| {});
        assert_eq!(removed, 0);
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The setup's stage record names what the folder **serves**: the loose files and the folder
    /// pack's. A record built from the loose folder alone is empty exactly when the folder is
    /// packed - and then the next run finds no evidence and remakes everything (the owner's
    /// 2026-11-25 install: 4,666 HD outputs beside a 560-byte setup record).
    #[test]
    fn the_texture_record_names_the_pack_as_well_as_the_loose_folder() {
        let location = scratch_dir("record-served");
        let mut writer = sf_pack::PackWriter::new();
        writer.add(sf_pack::EntryInput::new(
            "textures_hd/aa.ktx2",
            vec![1u8; 4],
        ));
        writer.add(sf_pack::EntryInput::new(
            "textures_hd/manifest.json",
            b"{\"version\":1,\"entries\":{}}".to_vec(),
        ));
        std::fs::write(location.join("textures_hd.ofpak"), writer.finish().unwrap()).unwrap();
        std::fs::create_dir_all(location.join("textures")).unwrap();
        std::fs::write(location.join("textures/bb.ktx2"), b"loose").unwrap();
        assert_eq!(
            crate::pack::outputs_served(&location, "textures_hd", &["ktx2"]),
            vec!["textures_hd/aa.ktx2".to_string()],
            "the pack's output is the folder's too"
        );
        assert_eq!(
            crate::pack::outputs_served(&location, "textures", &["ktx2"]),
            vec!["textures/bb.ktx2".to_string()]
        );
        let (tx, _rx) = std::sync::mpsc::channel();
        let shared = Shared::new(
            Settings {
                original: PathBuf::from("orig"),
                location: location.clone(),
                plan: Plan::default(),
                record_settings: false,
                dry_run: false,
                config: None,
            },
            tx,
            Arc::new(AtomicBool::new(false)),
            Manifest::default(),
            Manifest::default(),
        );
        record_textures(&shared, false);
        let written = Manifest::load(&location);
        let textures = written.stage("textures").cloned().unwrap_or_default();
        assert_eq!(
            textures.outputs,
            vec![
                "textures/bb.ktx2".to_string(),
                "textures_hd/aa.ktx2".to_string()
            ],
            "the record lists the pack beside the loose folder"
        );
        let _ = std::fs::remove_dir_all(&location);
    }

    /// An install packed before the converter records were embedded has no per-file manifest;
    /// the setup's own record of the stage is then the evidence, and only when its tool, its
    /// settings and the install fingerprint still match.
    #[test]
    fn the_setup_record_stands_in_for_a_missing_converter_record() {
        let location = scratch_dir("trusted");
        std::fs::create_dir_all(&location).unwrap();
        let mut previous = Manifest {
            install_fingerprint: "fp".to_string(),
            ..Manifest::default()
        };
        previous.record(
            &location,
            "textures",
            "tool-a",
            "settings-a",
            "",
            vec!["textures/a.ktx2".to_string()],
        );
        let mut current = previous.clone();
        current.setup_version = "next".to_string();
        let (tx, _rx) = std::sync::mpsc::channel();
        let shared = Shared::new(
            Settings {
                original: PathBuf::from("orig"),
                location: location.clone(),
                plan: Plan::default(),
                record_settings: false,
                dry_run: false,
                config: None,
            },
            tx,
            Arc::new(AtomicBool::new(false)),
            current,
            previous,
        );
        assert_eq!(
            shared.trusted("textures", "tool-a", "settings-a"),
            vec!["textures/a.ktx2".to_string()]
        );
        assert!(shared
            .trusted("textures", "tool-b", "settings-a")
            .is_empty());
        assert!(shared
            .trusted("textures", "tool-a", "settings-b")
            .is_empty());
        assert!(shared.trusted("faces", "tool-a", "settings-a").is_empty());
        // A different install (a Steam update) is never trusted.
        if let Ok(mut manifest) = shared.manifest.lock() {
            manifest.install_fingerprint = "another".to_string();
        }
        assert!(shared
            .trusted("textures", "tool-a", "settings-a")
            .is_empty());
        let _ = std::fs::remove_dir_all(&location);
    }

    fn scratch_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("openforce-job-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// The mods stage registers the mods folder in the load list (the folder wins over the
    /// package of the same id), records the set in the manifest, and a second run with the same
    /// set says "up to date" and writes nothing.
    #[test]
    fn the_mods_stage_registers_the_set_once_then_is_up_to_date() {
        let location = scratch_dir("mods-stage");
        let mods = location.join("mods");
        std::fs::create_dir_all(mods.join("editor-mod")).unwrap();
        std::fs::write(
            mods.join("editor-mod/sfmod.json"),
            br#"{ "id": "edited", "options": [ { "key": "a" } ] }"#,
        )
        .unwrap();
        let bytes = sf_mod::package::build(
            "edited",
            "1",
            None,
            vec![(
                "sfmod.json".to_string(),
                br#"{ "id": "edited", "version": "1" }"#.to_vec(),
            )],
        )
        .unwrap();
        std::fs::write(mods.join("edited.ofpak"), bytes).unwrap();
        std::fs::write(
            location.join("mods.json"),
            br#"{ "mods": [ { "id": "edited", "path": "mods/edited.ofpak", "enabled": true } ] }"#,
        )
        .unwrap();
        let settings = || Settings {
            original: PathBuf::from("orig"),
            location: location.clone(),
            plan: Plan::default(),
            record_settings: false,
            dry_run: false,
            config: None,
        };
        let shared_run = |previous: Manifest| {
            let (tx, _rx) = std::sync::mpsc::channel();
            Shared::new(
                settings(),
                tx,
                Arc::new(AtomicBool::new(false)),
                Manifest::load(&location),
                previous,
            )
        };
        let shared = shared_run(Manifest::default());
        let done = mods_stage(&shared, &Reporter::new(StageId::Mods, &shared.tx)).unwrap();
        let Ended::Finished(line) = done else {
            panic!("the mods stage finishes");
        };
        assert!(!line.contains("up to date"), "{line}");
        let list = LoadList::load(&location).unwrap().unwrap();
        assert_eq!(list.entries.len(), 1, "one entry per id");
        assert_eq!(
            list.entries[0].path.replace('\\', "/"),
            "mods/editor-mod",
            "the folder is registered"
        );
        assert!(list.entries[0].enabled);
        let written = Manifest::load(&location);
        assert!(written.stage(StageId::Mods.key()).is_some());
        let shared = shared_run(written);
        let done = mods_stage(&shared, &Reporter::new(StageId::Mods, &shared.tx)).unwrap();
        let Ended::Finished(line) = done else {
            panic!("the mods stage finishes");
        };
        assert!(line.contains("up to date"), "{line}");
        let _ = std::fs::remove_dir_all(&location);
    }

    /// The packaged Real-ESRGAN build is placed where the converter looks for it, on the first run
    /// (a fresh copy) and not again while it is current; a newer source replaces the old copy.
    #[test]
    fn the_bundled_upscaler_is_placed_under_the_gamedata_and_refreshed_when_newer() {
        let root = scratch_dir("upscaler");
        let source = root.join("package/tools/realesrgan");
        let gamedata = root.join("gamedata");
        std::fs::create_dir_all(source.join("models")).unwrap();
        std::fs::write(source.join("realesrgan-ncnn-vulkan.exe"), b"exe").unwrap();
        std::fs::write(source.join("models/realesrgan-x4plus.bin"), b"model").unwrap();
        let done = copy_upscaler(&source, &gamedata.join("tools/realesrgan")).unwrap();
        assert_eq!(done, 2, "both files are new");
        let dest = gamedata.join("tools/realesrgan");
        assert_eq!(
            std::fs::read(dest.join("realesrgan-ncnn-vulkan.exe")).unwrap(),
            b"exe"
        );
        assert_eq!(
            std::fs::read(dest.join("models/realesrgan-x4plus.bin")).unwrap(),
            b"model"
        );
        // Current: nothing is written, and a marker in the copy survives.
        std::fs::write(dest.join("realesrgan-ncnn-vulkan.exe"), b"KEE").unwrap();
        assert_eq!(
            copy_upscaler(&source, &dest).unwrap(),
            0,
            "the copy is current"
        );
        assert_eq!(
            std::fs::read(dest.join("realesrgan-ncnn-vulkan.exe")).unwrap(),
            b"KEE"
        );
        // A newer source (an upgraded setup) replaces it.
        std::fs::write(source.join("realesrgan-ncnn-vulkan.exe"), b"EXE2").unwrap();
        assert_eq!(copy_upscaler(&source, &dest).unwrap(), 1);
        assert_eq!(
            std::fs::read(dest.join("realesrgan-ncnn-vulkan.exe")).unwrap(),
            b"EXE2"
        );
        // A folder without the executable is refused by name.
        let empty = root.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        assert!(copy_upscaler(&empty, &dest).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn the_settings_go_beside_the_installed_game_and_never_into_the_per_user_file() {
        let root = scratch_dir("settings");
        let location = root.join("OpenForce");
        std::fs::create_dir_all(&location).unwrap();
        let legacy = root
            .join("Documents")
            .join("OpenForce")
            .join("openforce.cfg");
        std::fs::create_dir_all(legacy.parent().unwrap()).unwrap();

        // No settings anywhere: the file beside the game's exe, nothing to copy.
        let missing = root.join("none.cfg");
        let (config, adopt) = settings_target(None, &location, Some(&missing));
        assert_eq!(config, location.join("openforce.cfg"));
        assert!(adopt.is_none());

        // The player's per-user file is copied there first; the per-user file is not the target.
        std::fs::write(&legacy, "Sound.VolumeMusic = 7\n").unwrap();
        let (config, adopt) = settings_target(None, &location, Some(&legacy));
        assert_eq!(config, location.join("openforce.cfg"));
        assert_eq!(adopt.as_deref(), Some(legacy.as_path()));
        sf_install::adopt_settings(&config, &legacy).unwrap();
        crate::manifest::record_in_settings(&config, &location, &location).unwrap();
        let text = std::fs::read_to_string(&config).unwrap();
        assert!(text.contains("Sound.VolumeMusic = 7"), "{text}");
        assert!(text.contains("Game.Install"), "{text}");
        assert_eq!(
            std::fs::read_to_string(&legacy).unwrap(),
            "Sound.VolumeMusic = 7\n",
            "the per-user file is never written"
        );

        // A file beside the game already: it is the target, nothing is copied over it.
        let (config, adopt) = settings_target(None, &location, Some(&legacy));
        assert_eq!(config, location.join("openforce.cfg"));
        assert!(adopt.is_none());

        // `--config` wins over everything.
        let named = root.join("mine.cfg");
        let (config, adopt) = settings_target(Some(&named), &location, Some(&legacy));
        assert_eq!(config, named);
        assert!(adopt.is_none());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_clean_run_ends_by_naming_the_exe_to_start() {
        let mut outcome = Outcome {
            start: Some(PathBuf::from("D:/OpenForce/openforce.exe")),
            ..Outcome::default()
        };
        let line = outcome.headline();
        assert!(
            line.ends_with("To play, start D:/OpenForce/openforce.exe"),
            "{line}"
        );
        // A failed or stopped run does not claim the game is ready.
        outcome.failures.push("x".to_string());
        assert!(!outcome.headline().contains("To play"));
        outcome.failures.clear();
        outcome.cancelled = true;
        assert!(!outcome.headline().contains("To play"));
    }

    #[test]
    fn a_finished_run_leaves_no_work_folder_and_an_unfinished_one_says_what_it_kept() {
        let root = scratch_dir("work");
        let work = root.join(WORK_DIR);
        let loose = work.join("loose");
        std::fs::create_dir_all(loose.join("mesh")).unwrap();
        std::fs::write(loose.join("mesh/a.msb"), b"x").unwrap();
        // A step that did not finish: its scratch stays, and is named.
        assert_eq!(finish_scratch(&root), vec!["loose".to_string()]);
        assert!(loose.is_dir());
        // The step finished and removed its scratch: the empty `.work` goes too.
        remove_scratch(&loose).unwrap();
        assert!(finish_scratch(&root).is_empty());
        assert!(!work.exists());
        // Removing what is not there is fine.
        remove_scratch(&loose).unwrap();
        let _ = std::fs::remove_dir_all(&root);
    }

    /// The face template the stage made follows the scratch rule: a finished stage removes it
    /// (and the empty `.work` goes), a stopped or failed one keeps it for the next run.
    #[test]
    fn the_made_face_template_is_scratch_removed_when_the_stage_finished() {
        let root = scratch_dir("made-template");
        let pack = root.join(WORK_DIR).join(sfkit::face_template::PACK_NAME);
        std::fs::create_dir_all(pack.parent().unwrap()).unwrap();
        std::fs::write(&pack, b"pack").unwrap();
        drop_made_template(&root, false);
        assert!(pack.is_file(), "an unfinished stage keeps it");
        assert_eq!(
            finish_scratch(&root),
            vec![sfkit::face_template::PACK_NAME.to_string()],
            "and the log names it"
        );
        drop_made_template(&root, true);
        assert!(!pack.exists());
        assert!(finish_scratch(&root).is_empty());
        assert!(
            !root.join(WORK_DIR).exists(),
            "a finished run leaves nothing"
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn texture_census_names_every_share_of_the_install() {
        // The shape of media-r50's assets.convert report (b04a6e01).
        let report = json!({
            "textures": { "written": 2000, "skipped": 360, "original_kept": 2231,
                          "opaque_bc_blocks": 2200, "shape_excluded": 29, "cube_maps": 2,
                          "failed": 0 },
            "install_textures": { "flat_stems": 4591, "subdir": { "font": 1987 },
                                  "subdir_total": 1987, "total": 6578 },
            "textures_hd": { "written": 0, "skipped": 0, "failed": 0 },
        });
        assert_eq!(
            texture_census(&report, true, false),
            "2000 written, 360 already current, 2231 kept as shipped, 1987 served elsewhere, of 6578"
        );
        assert!(texture_census(&report, true, true).ends_with("0 HD written, 0 current, 0 failed"));
        let detail = texture_census_detail(&report);
        assert!(detail.contains("2200 opaque BC1-3 blocks"), "{detail}");
        assert!(detail.contains("(font 1987)"), "{detail}");
    }

    #[test]
    fn the_stage_list_follows_the_plan_and_always_copies() {
        let plan = Plan {
            textures: true,
            upscale: None,
            models: false,
            faces: false,
            videos: false,
            audio: false,
            pack: false,
            ..Plan::default()
        };
        assert_eq!(
            plan.stages(),
            vec![
                StageId::Install,
                StageId::Mods,
                StageId::Resources,
                StageId::Textures
            ]
        );
        let plan = Plan {
            textures: false,
            upscale: None,
            texture_pack: None,
            ..Plan::default()
        };
        assert_eq!(
            plan.stages(),
            vec![
                StageId::Install,
                StageId::Mods,
                StageId::Resources,
                StageId::Models,
                StageId::Faces,
                StageId::Audio,
                StageId::Videos,
                StageId::Pack
            ]
        );
        // A speech import is its own run (`--import-speech`, the window's Import speech button):
        // the copy and the conversions are not planned, and a run without a language plans nothing.
        let import = Plan {
            speech: Some("ger"),
            speech_only: true,
            ..Plan::default()
        };
        assert_eq!(import.stages(), vec![StageId::Speech]);
        let unnamed = Plan {
            speech: None,
            speech_only: true,
            ..Plan::default()
        };
        assert!(unnamed.stages().is_empty());
        // A resources repair is that stage alone (`--resources-only`).
        let repair = Plan {
            resources_only: true,
            ..Plan::default()
        };
        assert_eq!(repair.stages(), vec![StageId::Resources]);
        // A full run that also asks for a speech import keeps it as one stage after the faces.
        let both = Plan {
            speech: Some("eng"),
            ..Plan::default()
        };
        let stages = both.stages();
        assert!(stages.contains(&StageId::Speech));
        assert_eq!(stages.last(), Some(&StageId::Pack));
    }

    #[test]
    fn the_upscale_choices_are_the_five_the_owner_named() {
        let pairs: Vec<(u32, u32)> = Upscale::ALL
            .iter()
            .map(|u| (u.factor(), u.downscale()))
            .collect();
        assert_eq!(pairs, vec![(2, 1), (4, 1), (8, 1), (4, 2), (8, 2)]);
        assert_eq!(Upscale::parse("4/2"), Some(Upscale::X4Halved));
        assert_eq!(Upscale::parse("x8"), Some(Upscale::X8));
        assert_eq!(Upscale::parse("3"), None);
    }

    #[test]
    fn the_textures_bar_splits_by_the_measured_costs() {
        // Convert (335 s, measured) + the upscale (its generation at the GPU prior, 1,150 Mpx /
        // 0.08 Mpx/s = 14,375 s, plus its measured encode 5,460 s) + a pack (680 s).
        let plan = Plan {
            textures: true,
            upscale: Some(Upscale::X4),
            texture_pack: Some(PathBuf::from("pack")),
            ..Plan::default()
        };
        let (convert, upscale, pack) = plan.texture_shares();
        let total = 335.0 + 14_375.0 + 5_460.0 + 680.0;
        assert!((convert + upscale + pack - 1.0).abs() < 1e-9);
        assert!((convert - 335.0 / total).abs() < 1e-9);
        assert!((upscale - 19_835.0 / total).abs() < 1e-9);
        assert!((pack - 680.0 / total).abs() < 1e-9);
        assert_eq!(plan.default_seconds(StageId::Textures), total);
        // The generation is the upscale's long part and the encode the rest; the bar's split of
        // the upscale's own span follows the same two numbers.
        let (generation, encode) = plan.upscale_parts();
        assert_eq!((generation, encode), (14_375.0, 5_460.0));
        // The factor does not change the generation's cost on the GPU (the tool always runs x4,
        // the wanted factor is a resample of its result); a plan without an upscale has none.
        for factor in [Upscale::X2, Upscale::X4Halved, Upscale::X8] {
            let other = Plan {
                upscale: Some(factor),
                ..Plan::default()
            };
            assert_eq!(other.upscale_parts(), (generation, encode));
        }
        assert_eq!(
            Plan {
                upscale: None,
                ..Plan::default()
            }
            .upscale_parts(),
            (0.0, 0.0)
        );
        let nothing = Plan {
            textures: false,
            upscale: None,
            ..Plan::default()
        };
        assert_eq!(nothing.texture_shares(), (1.0, 0.0, 0.0));
    }

    #[test]
    fn the_cost_key_names_what_changes_the_cost() {
        let plan = Plan {
            upscale: Some(Upscale::X8Halved),
            ..Plan::default()
        };
        assert_eq!(plan.cost_key(StageId::Textures), "textures:convert:8/2");
        assert_eq!(plan.cost_key(StageId::Models), "models_hd");
        let plan = Plan {
            music_pack: Some(PathBuf::from("x.zip")),
            ..Plan::default()
        };
        assert_eq!(plan.cost_key(StageId::Audio), "audio:hq");
    }

    #[test]
    fn a_reporter_part_scales_into_its_span() {
        let (tx, rx) = std::sync::mpsc::channel();
        let rep = Reporter::new(StageId::Models, &tx)
            .part(0.5, 1.0)
            .part(0.0, 0.5);
        rep.progress(1.0, String::new());
        match rx.try_recv().unwrap() {
            Message::Stage(update) => assert!((update.fraction - 0.75).abs() < 1e-9),
            other => panic!("{other:?}"),
        }
    }

    // --- the faces stage, with fake library calls -------------------------------------------

    use serde_json::Value;
    use sfkit::commands::Context;
    use std::cell::RefCell;

    thread_local! {
        /// What the fake library calls were given, in call order: (call, params).
        static CALLS: RefCell<Vec<(&'static str, Value)>> = const { RefCell::new(Vec::new()) };
        /// What the fake `face.insert` answers.
        static INSERT_ANSWER: RefCell<Value> = const { RefCell::new(Value::Null) };
        static TEMPLATE: RefCell<bool> = const { RefCell::new(true) };
        /// The packed template the fake setup "ships" (none by default).
        static BUNDLED: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    fn fake_convert(_: &Context, params: &Value, watcher: &Watcher) -> R<Value> {
        CALLS.with(|c| c.borrow_mut().push(("convert", params.clone())));
        watcher.report(Progress {
            written: 1,
            skipped: 0,
            failed: 0,
            ..Progress::counted(Stage::FaceTracks, 1, 2)
        });
        Ok(json!({"cancelled": false, "lipsync": {"written": 4}, "rigs": {"written": 2}}))
    }

    fn fake_insert(_: &Context, params: &Value, watcher: &Watcher) -> R<Value> {
        CALLS.with(|c| c.borrow_mut().push(("insert", params.clone())));
        watcher.report(Progress {
            written: 1,
            skipped: 0,
            failed: 0,
            ..Progress::counted(Stage::FaceHeads, 1, 4)
        });
        Ok(INSERT_ANSWER.with(|a| a.borrow().clone()))
    }

    fn fake_template(ict: Option<&Path>) -> bool {
        // A folder the stage names must really hold the template; no folder: the machine's.
        ict.map_or_else(
            || TEMPLATE.with(|t| *t.borrow()),
            sfkit::face_template::is_template,
        )
    }

    fn fake_bundled(_: &Path) -> Option<PathBuf> {
        BUNDLED.with(|b| b.borrow().clone())
    }

    const FAKES: FaceTools = FaceTools {
        convert: fake_convert,
        insert: fake_insert,
        template: fake_template,
        bundled: fake_bundled,
        unpack: sfkit::face_template::unpack_template,
    };

    /// A run's shared state in a scratch location, the copy already complete.
    fn faces_run(name: &str, plan: Plan) -> (Shared, Receiver<Message>, PathBuf) {
        let location = std::env::temp_dir().join(format!(
            "openforce-setup-faces-{}-{name}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&location);
        std::fs::create_dir_all(&location).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let settings = Settings {
            original: PathBuf::from("original"),
            location: location.clone(),
            plan,
            record_settings: false,
            dry_run: false,
            config: None,
        };
        let shared = Shared::new(
            settings,
            tx,
            Arc::new(AtomicBool::new(false)),
            Manifest::default(),
            Manifest::default(),
        );
        shared.mark_install(true);
        CALLS.with(|c| c.borrow_mut().clear());
        INSERT_ANSWER.with(|a| {
            *a.borrow_mut() = json!({"cancelled": false, "written": 3, "skipped": 1, "failed": 2,
                                     "rejected": [{"stem": "x"}]});
        });
        TEMPLATE.with(|t| *t.borrow_mut() = true);
        BUNDLED.with(|b| *b.borrow_mut() = None);
        (shared, rx, location)
    }

    fn fractions(rx: &Receiver<Message>) -> Vec<f64> {
        rx.try_iter()
            .filter_map(|m| match m {
                Message::Stage(u) if u.state == StageState::Running => Some(u.fraction),
                _ => None,
            })
            .collect()
    }

    #[test]
    fn the_faces_come_after_the_models_and_can_be_left_out() {
        let stages = Plan::default().stages();
        let at = |id| stages.iter().position(|s| *s == id).unwrap();
        assert!(at(StageId::Models) < at(StageId::Faces) && at(StageId::Faces) < at(StageId::Pack));
        assert_eq!(StageId::Faces.key(), "faces");
        assert!(
            !StageId::Faces.gpu(),
            "a CPU stage: the textures lane is the only GPU one"
        );
        let off = Plan {
            faces: false,
            ..Plan::default()
        };
        assert!(!off.stages().contains(&StageId::Faces));
    }

    #[test]
    fn the_faces_stage_passes_the_install_and_the_fit_parameters() {
        let (shared, rx, location) = faces_run("params", Plan::default());
        shared.mark_ended(StageId::Models);
        let rep = Reporter::new(StageId::Faces, &shared.tx);
        let ended = faces_with(&shared, &rep, &FAKES).unwrap();
        assert!(
            matches!(ended, Ended::Finished(ref l) if l.starts_with("3 heads written, 1 current, 2 on the basic"))
        );
        let calls = CALLS.with(|c| c.borrow().clone());
        assert_eq!(
            calls.iter().map(|c| c.0).collect::<Vec<_>>(),
            ["convert", "insert"]
        );
        let here = location.display().to_string();
        let (convert, insert) = (&calls[0].1, &calls[1].1);
        // Whole install for the tracks and rigs; the speaking set with the handover's budget.
        assert_eq!(convert["all"], json!(true));
        assert_eq!(insert["speakers"], json!(true));
        assert_eq!(insert["cut"], json!(true));
        assert_eq!(insert["budget_seconds"], json!(240));
        assert!(insert.get("limit").is_none() && convert.get("limit").is_none());
        for p in [convert, insert] {
            // The copy is the game folder (models_hd), its mods are mounted from it, and the
            // original install supplies the shipped sources the pruned base pack no longer holds.
            assert_eq!(p["gamedata"], json!(here));
            assert_eq!(p["install"], json!(here));
            assert_eq!(p["source_install"], json!("original"));
            assert_eq!(p["stage_current"], json!(false));
            assert_eq!(p["threads"], json!(cpu_workers()));
        }
        // The bar: tracks fill the first share, heads the rest.
        let f = fractions(&rx);
        assert!(
            f.iter().any(|v| (v - FACE_TRACKS_SHARE / 2.0).abs() < 1e-9),
            "{f:?}"
        );
        let heads = FACE_TRACKS_SHARE + (1.0 - FACE_TRACKS_SHARE) * 0.25;
        assert!(f.iter().any(|v| (v - heads).abs() < 1e-9), "{f:?}");
        // The record lists what the stage wrote, never the player's overrides.
        std::fs::create_dir_all(location.join("faces/heads")).unwrap();
        std::fs::create_dir_all(location.join("faces/overrides")).unwrap();
        std::fs::write(location.join("faces/heads/figure_a.glb"), b"x").unwrap();
        std::fs::write(location.join("faces/overrides/figure_a.json"), b"{}").unwrap();
        record_faces(&shared, false);
        let manifest = shared.manifest.lock().unwrap();
        assert_eq!(
            manifest.stage("faces").unwrap().outputs,
            ["faces/heads/figure_a.glb"]
        );
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn the_faces_stage_attests_a_current_stage_without_trusting_the_whole_folder() {
        let (mut shared, _rx, location) = faces_run("stage-current", Plan::default());
        let tool = sfkit::face_insert::tool_tag();
        shared.previous.install_fingerprint = "same install".to_string();
        shared.manifest.lock().unwrap().install_fingerprint = "same install".to_string();
        shared.previous.record(
            &location,
            "faces",
            &tool,
            FACE_STAGE_SETTINGS,
            "faces/manifest.json",
            vec!["faces/heads/only-this-one.glb".to_string()],
        );
        shared.mark_ended(StageId::Models);
        let rep = Reporter::new(StageId::Faces, &shared.tx);
        faces_with(&shared, &rep, &FAKES).unwrap();
        let calls = CALLS.with(|c| c.borrow().clone());
        let insert = &calls[1].1;
        assert_eq!(insert["stage_current"], json!(true));
        assert_eq!(insert["trusted"], json!(["faces/heads/only-this-one.glb"]));

        // A tool change makes both the stand-in and the source-view compatibility evidence stale.
        shared.previous.stages.get_mut("faces").unwrap().tool = "another fitter".to_string();
        CALLS.with(|c| c.borrow_mut().clear());
        faces_with(&shared, &rep, &FAKES).unwrap();
        let calls = CALLS.with(|c| c.borrow().clone());
        assert_eq!(calls[1].1["stage_current"], json!(false));
        assert_eq!(calls[1].1["trusted"], json!([]));
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn a_face_limit_reaches_both_calls() {
        let plan = Plan {
            face_limit: Some(3),
            ..Plan::default()
        };
        let (shared, _rx, location) = faces_run("limit", plan);
        shared.mark_ended(StageId::Models);
        let rep = Reporter::new(StageId::Faces, &shared.tx);
        faces_with(&shared, &rep, &FAKES).unwrap();
        let calls = CALLS.with(|c| c.borrow().clone());
        assert!(calls.iter().all(|c| c.1["limit"] == json!(3)));
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn the_faces_line_separates_heads_with_nothing_to_fit_from_gate_failures() {
        // The owner's run of 2026-11-24: 43 on the basic face read as gate failures, but 19 of
        // them had nothing to fit (FACE-02-41).
        let (shared, rx, location) = faces_run("head-line", Plan::default());
        shared.mark_ended(StageId::Models);
        INSERT_ANSWER.with(|a| {
            *a.borrow_mut() = json!({
                "cancelled": false,
                "written": 99,
                "skipped": 0,
                "failed": 43,
                "fail_reasons": {"error": 19, "blink": 10, "jaw-crossing": 4},
                "rejected": [{"stem": "figure_npc_desertwarrior1", "reason": "veil"}],
            })
        });
        let rep = Reporter::new(StageId::Faces, &shared.tx);
        let ended = faces_with(&shared, &rep, &FAKES).unwrap();
        assert!(matches!(ended, Ended::Finished(ref l) if l.contains("43 on the basic face")));
        let lines: Vec<String> = rx
            .try_iter()
            .filter_map(|m| match m {
                Message::Status(line) => Some(line),
                _ => None,
            })
            .collect();
        let line = lines
            .iter()
            .find(|l| l.contains("on the basic face ("))
            .unwrap_or_else(|| panic!("no head line in {lines:?}"));
        assert!(line.contains("19 without a rig or head region"), "{line}");
        assert!(line.contains("24 failed the quality gate"), "{line}");
        assert!(
            line.contains("1 covered faces held back by review"),
            "{line}"
        );
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn a_stopped_faces_stage_keeps_its_record_and_runs_nothing_after() {
        // The library says it stopped in the head pass: the stage is Stopped, not Done.
        let (shared, _rx, location) = faces_run("stop", Plan::default());
        shared.mark_ended(StageId::Models);
        INSERT_ANSWER.with(|a| *a.borrow_mut() = json!({"cancelled": true, "written": 1}));
        let rep = Reporter::new(StageId::Faces, &shared.tx);
        assert!(matches!(
            faces_with(&shared, &rep, &FAKES).unwrap(),
            Ended::Stopped
        ));
        // A stop asked before the stage starts calls no library function at all.
        CALLS.with(|c| c.borrow_mut().clear());
        shared.cancel.store(true, Ordering::Relaxed);
        assert!(matches!(
            faces_with(&shared, &rep, &FAKES).unwrap(),
            Ended::Stopped
        ));
        assert!(CALLS.with(|c| c.borrow().is_empty()));
        // The stopped record keeps the earlier run's outputs (a stop never prunes a finished head).
        shared.record(
            "faces",
            "t",
            "s",
            "c",
            vec!["faces/heads/old.glb".to_string()],
        );
        let kept = shared.keep_record("faces", true, vec!["faces/heads/new.glb".to_string()]);
        assert_eq!(kept, ["faces/heads/new.glb", "faces/heads/old.glb"]);
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn a_stop_inside_the_tracks_never_starts_the_heads() {
        fn stopping_convert(_: &Context, params: &Value, _: &Watcher) -> R<Value> {
            CALLS.with(|c| c.borrow_mut().push(("convert", params.clone())));
            Ok(json!({"cancelled": true}))
        }
        let tools = FaceTools {
            convert: stopping_convert,
            ..FAKES
        };
        let (shared, _rx, location) = faces_run("stop-tracks", Plan::default());
        shared.mark_ended(StageId::Models);
        let rep = Reporter::new(StageId::Faces, &shared.tx);
        assert!(matches!(
            faces_with(&shared, &rep, &tools).unwrap(),
            Ended::Stopped
        ));
        let calls = CALLS.with(|c| c.borrow().clone());
        assert_eq!(calls.iter().map(|c| c.0).collect::<Vec<_>>(), ["convert"]);
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn without_the_face_template_the_tracks_stay_and_the_stage_still_finishes() {
        let (shared, _rx, location) = faces_run("no-template", Plan::default());
        shared.mark_ended(StageId::Models);
        TEMPLATE.with(|t| *t.borrow_mut() = false);
        let rep = Reporter::new(StageId::Faces, &shared.tx);
        let ended = faces_with(&shared, &rep, &FAKES).unwrap();
        assert!(matches!(ended, Ended::Finished(ref l) if l.contains("heads skipped")));
        let calls = CALLS.with(|c| c.borrow().clone());
        assert_eq!(calls.iter().map(|c| c.0).collect::<Vec<_>>(), ["convert"]);
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn a_packed_template_is_unpacked_for_the_stage_and_removed_after() {
        let (shared, _rx, location) = faces_run("packed", Plan::default());
        shared.mark_ended(StageId::Models);
        // A template pack as the release makes it (tiny stand-in files).
        let source = location.join("checkout").join("FaceXModel");
        std::fs::create_dir_all(&source).unwrap();
        for n in &sfkit::face_template::required_names() {
            std::fs::write(source.join(n), format!("v 1 2 3 # {n}\n")).unwrap();
        }
        std::fs::write(location.join("checkout/LICENSE"), "MIT").unwrap();
        std::fs::write(location.join("checkout/CREDITS.md"), "credits").unwrap();
        let pack = location.join(sfkit::face_template::PACK_NAME);
        sfkit::face_template::pack_template(&source, &pack).unwrap();
        BUNDLED.with(|b| *b.borrow_mut() = Some(pack));
        // The fake insert looks at the folder while the stage runs.
        fn looking_insert(_: &Context, params: &Value, _: &Watcher) -> R<Value> {
            CALLS.with(|c| c.borrow_mut().push(("insert", params.clone())));
            let dir = PathBuf::from(params["ict"].as_str().unwrap());
            let holds = dir.join("browDown_L.obj").is_file() && dir.join("LICENSE").is_file();
            Ok(json!({"written": u64::from(holds), "cancelled": false}))
        }
        let tools = FaceTools {
            insert: looking_insert,
            ..FAKES
        };
        let rep = Reporter::new(StageId::Faces, &shared.tx);
        let ended = faces_with(&shared, &rep, &tools).unwrap();
        // Written 1: the folder held the files (with the checkout's file names) and the licence.
        assert!(
            matches!(ended, Ended::Finished(ref l) if l.starts_with("1 heads written")),
            "the stage did not finish with one head"
        );
        let calls = CALLS.with(|c| c.borrow().clone());
        let ict = calls[1].1["ict"].as_str().unwrap();
        assert!(ict.ends_with("ict-facekit") && ict.starts_with(&location.display().to_string()));
        assert!(
            !Path::new(ict).exists(),
            "the unpacked template goes when the stage ends"
        );
        // Without a packed template the call names no folder: the fitter's own lookup
        // (ICT_FACEKIT, then the development checkout) applies.
        BUNDLED.with(|b| *b.borrow_mut() = None);
        CALLS.with(|c| c.borrow_mut().clear());
        faces_with(&shared, &rep, &FAKES).unwrap();
        let calls = CALLS.with(|c| c.borrow().clone());
        assert!(calls[1].1.get("ict").is_none());
        let _ = std::fs::remove_dir_all(&location);
    }

    /// O5-42: a fresh plan converts the figures at 3 segments, and the stage's record carries the
    /// number the game reads back.
    #[test]
    fn the_models_record_names_the_figure_detail() {
        assert_eq!(Plan::default().figure_segments, 3);
        assert_eq!(
            models_settings(4),
            "building+nature+figure figure_segments 4"
        );
    }

    #[test]
    fn the_faces_wait_for_the_hd_models() {
        let (shared, _rx, location) = faces_run("wait", Plan::default());
        let shared = Arc::new(shared);
        let waiter = {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                shared.wait_ended(StageId::Models);
                true
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            !waiter.is_finished(),
            "the faces must not start before the models end"
        );
        shared.mark_ended(StageId::Models);
        assert!(waiter.join().unwrap());
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn a_panicking_stage_ends_failed_and_releases_its_waiters() {
        let (shared, rx, location) = faces_run("panic", Plan::default());
        let shared = Arc::new(shared);
        // A dependent stage waiting for the models to end.
        let waiter = {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || shared.wait_ended(StageId::Models))
        };
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            !waiter.is_finished(),
            "the dependent must not start before the models end"
        );
        // The stage itself panics, on its own thread, bounded by a timeout: it must end the
        // stage (failed) promptly, never hang the run (audit 2026-12-12).
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let runner = {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                run_stage_guarded(&shared, StageId::Models, || panic!("boom"));
                let _ = done_tx.send(());
            })
        };
        done_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("a panicking stage ends the job promptly, within a bounded time");
        runner.join().unwrap();
        // The waiter was released by the stage ending, not by a cancellation.
        assert!(!shared.cancelled());
        waiter.join().unwrap();
        // The failure is recorded for the outcome and shown on the stage's bar.
        let failures = shared.outcome.lock().unwrap().failures.clone();
        assert!(
            failures.iter().any(|f| f.contains("HD models")),
            "the panic is a recorded failure: {failures:?}"
        );
        let shown = rx.try_iter().any(|m| {
            matches!(m, Message::Stage(u) if u.id == StageId::Models && u.state == StageState::Failed)
        });
        assert!(shown, "the window is told the stage failed");
        let _ = std::fs::remove_dir_all(&location);
    }

    #[test]
    fn a_waiter_stops_when_the_run_is_cancelled() {
        // A shared state whose copy never ends and whose models never end: both waits hang
        // until the run is cancelled, then stop (Stop must release a waiting stage).
        let location =
            std::env::temp_dir().join(format!("openforce-setup-cancelwait-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&location);
        std::fs::create_dir_all(&location).unwrap();
        let (tx, _rx) = std::sync::mpsc::channel();
        let cancel = Arc::new(AtomicBool::new(false));
        let shared = Arc::new(Shared::new(
            Settings {
                original: PathBuf::from("original"),
                location: location.clone(),
                plan: Plan::default(),
                record_settings: false,
                dry_run: false,
                config: None,
            },
            tx,
            Arc::clone(&cancel),
            Manifest::default(),
            Manifest::default(),
        ));
        let (done_tx, done_rx) = std::sync::mpsc::channel();
        let waiter = {
            let shared = Arc::clone(&shared);
            std::thread::spawn(move || {
                shared.wait_ended(StageId::Models);
                let install = shared.wait_install();
                let _ = done_tx.send(install);
            })
        };
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(
            !waiter.is_finished(),
            "both waits block while nothing ended"
        );
        cancel.store(true, Ordering::Relaxed);
        let install = done_rx
            .recv_timeout(std::time::Duration::from_secs(10))
            .expect("cancelling the run releases a waiting stage promptly");
        assert!(!install, "an unended copy reads as not complete");
        waiter.join().unwrap();
        let _ = std::fs::remove_dir_all(&location);
    }

    /// The real stage on the real install with three heads: `SPELLFORCE_INSTALL` is the original
    /// game, `OPENFORCE_SETUP_FACES_OUT` a scratch location (never the player's gamedata; put the
    /// heads' `models_hd/*.glb` in it to fit on the HD hosts).
    #[test]
    #[ignore = "heavy: fits three real heads from SPELLFORCE_INSTALL (about 2 minutes)"]
    fn the_faces_stage_runs_end_to_end_on_the_install_with_a_small_limit() {
        let (Some(install), Some(out)) = (
            std::env::var_os("SPELLFORCE_INSTALL").map(PathBuf::from),
            std::env::var_os("OPENFORCE_SETUP_FACES_OUT").map(PathBuf::from),
        ) else {
            return;
        };
        assert!(
            out.to_string_lossy().contains("target"),
            "the scratch location must sit under target\\: {}",
            out.display()
        );
        std::fs::create_dir_all(&out).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let plan = Plan {
            models: false,
            face_limit: Some(3),
            ..Plan::default()
        };
        let shared = Shared::new(
            Settings {
                original: install,
                location: out.clone(),
                plan,
                record_settings: false,
                dry_run: false,
                config: None,
            },
            tx,
            Arc::new(AtomicBool::new(false)),
            Manifest::default(),
            Manifest::default(),
        );
        // The copy is not made here: the stage reads the original game, as it does when the copy failed.
        shared.mark_install(false);
        let rep = Reporter::new(StageId::Faces, &shared.tx);
        let first = faces(&shared, &rep).unwrap();
        let Ended::Finished(line) = first else {
            panic!("the first run did not finish")
        };
        eprintln!("first run: {line}");
        let lips = manifest::outputs_in(&out.join("faces"), &out, &["lip"]).len();
        let rigs = manifest::outputs_in(&out.join("faces"), &out, &["facerig"]).len();
        eprintln!("{lips} speech tracks, {rigs} rigs");
        // With a limit the rigs are the first meshes in name order, which may have no rig at all.
        assert!(lips > 0);
        let steps = fractions(&rx);
        eprintln!("{} progress lines, last {:?}", steps.len(), steps.last());
        assert!(!steps.is_empty(), "the stage reported no progress");
        for head in manifest::outputs_in(&out.join("faces/heads"), &out, &["glb"]) {
            eprintln!("head: {head}");
        }
        // The second run resumes: nothing is fitted again.
        let Ended::Finished(again) = faces(&shared, &rep).unwrap() else {
            panic!("the second run did not finish")
        };
        eprintln!("second run: {again}");
        assert!(again.starts_with("0 heads written"), "{again}");
        // A stop asked up front does no work.
        shared.cancel.store(true, Ordering::Relaxed);
        assert!(matches!(faces(&shared, &rep).unwrap(), Ended::Stopped));
    }

    #[test]
    fn a_stopped_outcome_says_so() {
        let outcome = Outcome {
            cancelled: true,
            stages: vec![("textures".to_string(), 1.0)],
            ..Outcome::default()
        };
        assert!(outcome.headline().starts_with("stopped"));
        let outcome = Outcome {
            stages: vec![("textures".to_string(), 1.0), ("sound".to_string(), 2.0)],
            removed: 2,
            seconds: 42.0,
            ..Outcome::default()
        };
        assert_eq!(
            outcome.headline(),
            "done in 42 s: 2 stage(s), 2 output(s) removed"
        );
    }
}
