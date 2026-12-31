// SPDX-License-Identifier: GPL-3.0-or-later
//! The setup window's state and its panels, and the headless (`--run`) path over the same code.
//!
//! The state is plain data: the two folders, the options, the running job, the stage lines, the
//! log and the last outcome. The panels only read it and send the commands (`start`, `stop`,
//! the pickers), so a scripted capture drives the same handlers a person's click does
//! (`docs/TESTING.md`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::Receiver;
use std::time::Instant;

use sf_core::error::R;

use crate::browser::{Extras, Page, Request};
use crate::cli::{Options, Step};
use crate::icons::{self, Icon};
use crate::job::{
    Job, Message, Outcome, Plan, Settings, StageId, StageState, StageUpdate, StageWork, Upscale,
};
use crate::launcher::{self, Launcher};
use crate::modpack::{self, Kind};
use crate::platform::{self, PickKind};
use crate::sources::{Asset, Found, Reveal, Selection, Source};
use crate::timing::{self, StageCost, Timings};

/// The width of the asset rows' head (the label), so the choices line up.
const HEAD_WIDTH: f32 = 96.0;
/// What the Textures row says under a ready-made set (HRT x2, measured; docs/HRT.md).
const READY_MADE_NOTE: &str =
    "A ready-made set becomes one textures_hd.ofpak; nothing is upscaled.";
/// The size of one source choice in the matrix.
const CHOICE_SIZE: [f32; 2] = [86.0, 24.0];

/// Which field a picker fills.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Field {
    Original,
    Location,
    /// The folder a speech language is imported from (another installation or a disc folder).
    SpeechSource,
    /// The file or folder of an asset row's 7z choice.
    Archive(Asset),
}

impl Field {
    fn kind(self) -> PickKind {
        match self {
            Field::Original | Field::Location | Field::SpeechSource => PickKind::Folder,
            Field::Archive(_) => PickKind::FolderOrFile,
        }
    }

    fn title(self) -> &'static str {
        match self {
            Field::Original => "The original SpellForce Platinum folder (it holds pak\\)",
            Field::Location => "Where to install OpenForce",
            Field::SpeechSource => {
                "The folder a speech language comes from: another SpellForce installation or a \
                 disc folder (it holds sound\\)"
            }
            Field::Archive(Asset::Textures) => {
                "The HD textures: a .7z from Nexus Mods, a Steam Workshop .pak, a .zip, or a folder"
            }
            Field::Archive(Asset::Models) => {
                "A model pack: a Steam Workshop .pak, a NexusMods .zip, or its folder"
            }
            Field::Archive(Asset::Audio) => {
                "A music pack: a Steam Workshop .pak, a NexusMods .zip, or its folder"
            }
            Field::Archive(_) => "An archive or its folder",
        }
    }
}

/// A pack field's identification, cached by the text it was made for.
#[derive(Clone, Debug, Default)]
struct PackNote {
    path: String,
    text: String,
    ok: bool,
}

/// The HD source upscale's own measured rate and the backend it belongs to.
#[derive(Clone, Debug)]
struct UpscaleRate {
    /// The backend line the rate was measured on; another one starts a new average from its
    /// own prior (a GPU and the CPU filter are not the same machine).
    machine: String,
    rate: timing::Rate,
    /// The work the last poll saw, and when.
    seen_mpx: f64,
    seen_at: Instant,
}

/// A running stage's measured pace (the stages that count items rather than a machine's work).
#[derive(Clone, Debug)]
struct StagePace {
    pace: timing::Pace,
    /// The fraction the last poll saw, and when.
    fraction: f64,
    at: Instant,
}

/// The setup programme's state.
pub struct Setup {
    /// The original game (the field, editable).
    pub original: String,
    /// The registry's install location (what Reset restores).
    pub registry: Option<PathBuf>,
    /// The install location (the field, editable).
    pub location: String,
    /// The asset rows' choices (`crate::sources`), persisted in the manifest's `choices`.
    pub sel: Selection,
    pub recreate_hd_sources: bool,
    /// Trial runs only (`--face-limit`): not in the window.
    face_limit: Option<usize>,
    /// Trial runs only (`--speech-limit`): the first N speech clips of an import.
    speech_limit: Option<usize>,
    /// Pack each data folder into an .ofpak after the conversions.
    pub pack: bool,
    /// Record the location in the game's settings file.
    pub record_settings: bool,
    /// Print what each stage would do and change nothing (`--dry-run`).
    pub dry_run: bool,
    job: Option<Job>,
    /// Install was pressed: the queue runs after the asset stages.
    then_queue: bool,
    picking: Option<(Field, Receiver<Option<PathBuf>>)>,
    notes: [PackNote; 3],
    /// The choices as last saved (a change writes the file once).
    saved_choices: String,
    /// The location the choices were loaded for.
    choices_for: String,
    /// A scripted click (physical pixels) for the next frame (a capture run opens a dropdown).
    click: Option<(f32, f32)>,
    /// A capture the script asked for, written after the next frame.
    pub capture: Option<String>,
    /// The folder a scripted run writes its captures into (`--capture-dir`).
    pub capture_dir: Option<PathBuf>,
    /// How many captures this run wrote (the `NN_` order prefix).
    captures_written: u64,
    /// What looking at each row's file found, by the file's path (the OpenForce packs in it).
    scans: BTreeMap<String, Result<crate::packs::Found, String>>,
    /// What [`Setup::kept_from_steam`] found, by item, install and file.
    steam_kept: BTreeMap<String, Option<String>>,
    /// The recognised packs and refusals of the rows now (what the plan and the blockers read).
    pack_facts: Found,
    /// Every stage's line, in plan order.
    pub stages: Vec<StageUpdate>,
    /// The plan and timing record of the running (or last) run, for the overall bar.
    run_plan: Plan,
    /// Release packaging (`--strict-upscale`): a CPU upscale or a GPU refusal fails the run. Not
    /// in the window (the window is a player's install, not a release).
    strict_upscale: bool,
    timings: Timings,
    workers: usize,
    started: Option<Instant>,
    /// The HD source upscale's own rate, once its stage reported work.
    upscale_rate: Option<UpscaleRate>,
    /// Each running stage's measured pace, by stage.
    paces: BTreeMap<StageId, StagePace>,
    /// The upscale's plan line (textures, Mpx, backend) and its first measured rate have gone to
    /// the log.
    plan_logged: bool,
    rate_logged: bool,
    /// The log (bounded; the last 500 lines).
    pub log: Vec<String>,
    /// How the last run ended.
    pub outcome: Option<Outcome>,
    /// The one-line state under the buttons.
    pub status: String,
    /// The window was asked to close.
    pub close: bool,
    /// The settings file the run records into (`None`: the player's own).
    config: Option<PathBuf>,
    /// The Mods and Downloads pages.
    extras: Extras,
    /// The speech import's own state (SETUP-01-16): the language the import would name, the
    /// detection of the original's speech, and whether the next run is the import alone.
    speech: SpeechState,
    /// The next run fills the editor's `resources\` alone (`--resources-only`).
    resources_only: bool,
    /// The next run makes the HD grounds again alone (`--grounds-only`, ASSETS-02-7).
    grounds_only: bool,
    /// Show the Game content rows although the install is current ("Change content...", owner
    /// 2026-12-05).
    show_content: bool,
    /// A capture run asked for the Mods pages alone (`set:content=hide`): the Game content
    /// rows are not drawn, so the Mods section fills the window.
    hide_content: bool,
    /// The Voice languages disclosure is open.
    voice_open: bool,
    /// The Mods disclosure is open (`--mods`).
    mods_open: bool,
    /// One-shot: bring the Voice languages / Mods section into view (a scripted capture).
    scroll_voice: bool,
    scroll_mods: bool,
    /// The launcher's state: the game the Play button started, and the pending update the page
    /// shows (`crate::launcher`).
    pub launcher: Launcher,
    /// The launcher's line last copied into the status line (a new one is copied once).
    launcher_said: (String, String),
}

/// The window's speech-import state (the import is its own run: SETUP-01-16).
#[derive(Clone, Debug, Default)]
struct SpeechState {
    /// The language the player picked (`None`: the detected one).
    pick: Option<&'static str>,
    /// Where the recordings come from (`None`: the original game): another installation or a disc
    /// folder of any of the seven languages.
    source: String,
    /// The last detection, and the folder it was read for (the paks are only read when the
    /// folder changes, not every frame).
    found: Option<(String, crate::speech::Detection)>,
    /// The next run is the import alone (the Import speech button, `--import-speech`).
    run: bool,
    /// A Remove waiting for its second click (the tag the player asked to remove).
    confirm: Option<&'static str>,
}

impl SpeechState {
    /// The folder the import reads: the chosen source, else the original game.
    fn effective_source(&self, original: &str) -> String {
        if self.source.trim().is_empty() {
            original.trim().to_string()
        } else {
            self.source.trim().to_string()
        }
    }

    /// The language the panel shows: the player's pick, else the source's detected one.
    fn language(&self) -> Option<&'static str> {
        self.pick
            .or_else(|| self.found.as_ref().and_then(|(_, d)| d.tag()))
    }

    /// Read the source's speech language again when the folder changed.
    fn refresh(&mut self, original: &str) {
        let source = self.effective_source(original);
        if self
            .found
            .as_ref()
            .is_some_and(|(folder, _)| folder == &source)
        {
            return;
        }
        let detection = if source.is_empty() {
            crate::speech::Detection::Unknown {
                why: "no original game folder is chosen".to_string(),
            }
        } else {
            crate::speech::detect(std::path::Path::new(&source))
        };
        self.found = Some((source, detection));
    }

    /// The line under the picker.
    fn describe(&self) -> String {
        self.found
            .as_ref()
            .map(|(_, d)| d.describe())
            .unwrap_or_else(|| "the speech language is read from the original game".to_string())
    }
}

/// The settings file: `--config`, else `OPENFORCE_CONFIG` (the game's own override), else the
/// player's.
fn config_path(options: &Options) -> Option<PathBuf> {
    options.config.clone().or_else(|| {
        std::env::var_os("OPENFORCE_CONFIG")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
    })
}

impl Setup {
    /// The state a run starts in: the registry's original, the folder the setup is in.
    pub fn new(options: &Options) -> Setup {
        let registry = sf_install::registry_installs()
            .into_iter()
            .find(|p| sf_install::is_install(p));
        let original = options
            .original
            .clone()
            .or_else(|| registry.clone())
            .or_else(|| {
                sf_install::installs(&sf_install::Search::shipped())
                    .into_iter()
                    .map(|f| f.root)
                    .next()
            })
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let location = options
            .location
            .clone()
            .or_else(|| sf_install::default_location(sf_install::exe_dir().as_deref()))
            // A game that starts the setup names its game folder; the window shows the folder above.
            .map(|p| sf_install::programs_dir(&launcher::home(&p)))
            .map(|p| p.display().to_string())
            .unwrap_or_default();
        let root = launcher::home(Path::new(location.trim()));
        let plan = &options.plan;
        // The command line's plan wins; without plan flags the last window's choices return.
        let sel = if options.plan_flags {
            Selection::from_plan(plan)
        } else {
            Selection::load(&root).unwrap_or_default()
        };
        // The marker waits in the game folder unless `--updates` names another one (the older
        // `<install>\gamedata` layout, the per-user cache).
        let updates = options.updates.clone().unwrap_or_else(|| root.clone());
        let launcher = Launcher::new(&root, &updates, options.apply_now);
        let mut setup = Setup {
            original,
            registry,
            choices_for: location.clone(),
            location,
            sel,
            recreate_hd_sources: plan.recreate_hd_sources,
            face_limit: plan.face_limit,
            speech_limit: plan.speech_limit,
            pack: plan.pack,
            record_settings: !options.no_settings,
            dry_run: options.dry_run,
            job: None,
            then_queue: false,
            picking: None,
            notes: Default::default(),
            saved_choices: String::new(),
            click: None,
            capture: None,
            capture_dir: options.capture_dir.clone(),
            captures_written: 0,
            scans: BTreeMap::new(),
            steam_kept: BTreeMap::new(),
            pack_facts: Found::default(),
            stages: Vec::new(),
            run_plan: plan.clone(),
            strict_upscale: plan.strict_upscale,
            timings: Timings::default(),
            workers: crate::job::cpu_workers(),
            started: None,
            upscale_rate: None,
            paces: BTreeMap::new(),
            plan_logged: false,
            rate_logged: false,
            log: Vec::new(),
            outcome: None,
            status: String::new(),
            close: false,
            config: config_path(options),
            speech: SpeechState {
                pick: options.plan.speech,
                source: options
                    .plan
                    .speech_source
                    .as_ref()
                    .map(|path| path.display().to_string())
                    .unwrap_or_default(),
                run: options.plan.speech_only,
                ..SpeechState::default()
            },
            resources_only: options.plan.resources_only,
            grounds_only: options.plan.grounds_only,
            show_content: false,
            hide_content: false,
            voice_open: false,
            mods_open: options.mods,
            scroll_voice: false,
            scroll_mods: false,
            launcher,
            launcher_said: Default::default(),
            extras: Extras::on(
                if options.mods {
                    Page::Mods
                } else if options.downloads {
                    Page::Downloads
                } else {
                    Page::Install
                },
                // The newest release is asked for once, in a real window (not in a capture,
                // a headless run or a test).
                options.capture.is_none()
                    && options.capture_dir.is_none()
                    && !options.run
                    && !cfg!(test),
                Some(crate::update::feed(options.feed.as_deref())),
                Some(updates),
                options.repo_options(),
            ),
        };
        for pack in &options.asset_packs {
            setup.apply_request(Request::File(pack.clone()));
        }
        setup.saved_choices = setup.sel.to_json();
        // A game or editor missing from the install folder is fetched from the release of this
        // setup's own version, by itself. Not in a headless run (it does that after the run), a
        // dry run or a test; a capture only with a feed pointed elsewhere (a fake release).
        let pointed = options.feed.is_some()
            || std::env::var(crate::update::FEED_ENV).is_ok_and(|v| !v.trim().is_empty());
        let capturing = options.capture.is_some() || options.capture_dir.is_some();
        if !cfg!(test) && !options.dry_run && (!capturing || pointed) {
            let feed = crate::update::feed(options.feed.as_deref());
            // The install run (also `--run`) completes the folder before its stages need it.
            crate::missing::set_job_feed(feed.clone());
            if !options.run {
                setup.launcher.enable_fetch(feed);
            }
        }
        // The original's speech language (SETUP-01-16): read once here, again when the folder changes.
        setup.speech.refresh(&setup.original);
        // A program a previous update moved aside goes now.
        crate::update::clean_old(&setup.home());
        // The launcher after a program update: the extra recordings it carries, without a run.
        if !options.dry_run {
            match crate::audio_extra::refresh(&setup.home()) {
                Ok(Some(line)) => setup.note(line),
                Ok(None) => {}
                Err(e) => setup.note(format!("the extra recordings were not written: {e}")),
            }
        }
        if let Some(line) = &options.moved {
            setup.note(line.clone());
        }
        match &setup.registry {
            Some(path) => setup.note(format!("the registry names {}", path.display())),
            None => setup.note("the registry names no SpellForce Platinum install".to_string()),
        }
        let manifest = crate::manifest::Manifest::load(&setup.home());
        if !manifest.setup_version.is_empty() {
            setup.note(format!(
                "this location was last installed by setup {} from {}",
                manifest.setup_version, manifest.install
            ));
        }
        setup.refresh_stages();
        setup.status = if sf_install::is_install(Path::new(setup.original.trim())) {
            "ready".to_string()
        } else {
            "choose the original game folder (it holds pak\\)".to_string()
        };
        setup
    }

    /// The game folder of the location the window shows ([`crate::launcher::home`]).
    fn home(&self) -> PathBuf {
        launcher::home(Path::new(self.location.trim()))
    }

    /// Append a log line (bounded).
    pub fn note(&mut self, line: String) {
        self.log.push(line);
        if self.log.len() > 500 {
            self.log.drain(..self.log.len() - 500);
        }
    }

    /// Whether an installation is running.
    pub fn running(&self) -> bool {
        self.job.is_some()
    }

    /// Whether the window should keep drawing (a run, a picker, a running game or a launcher
    /// worker is open). A running game counts: the window must notice that it closed without the
    /// mouse moving, and move the launcher's status and progress line. This is the repaint's
    /// predicate only (`window.rs`, the one caller); no button or close gate reads it. The gates
    /// read `Launcher::busy()`, which does not count the game.
    pub fn busy(&self) -> bool {
        self.job.is_some()
            || self.picking.is_some()
            || self.extras.busy()
            || self.launcher.playing.is_some()
            || self.launcher.busy()
    }

    /// The plan the options make.
    pub fn plan(&self) -> Plan {
        let mut plan = Plan {
            recreate_hd_sources: self.recreate_hd_sources,
            face_limit: self.face_limit,
            pack: self.pack,
            location: self.home(),
            ..Plan::default()
        };
        self.sel.apply_to(&mut plan, &self.facts());
        plan.resources_only = self.resources_only;
        plan.grounds_only = self.grounds_only;
        plan.speech_limit = self.speech_limit;
        // The Import speech button (and `--import-speech`) makes the run that stage alone.
        if self.speech.run {
            plan.speech = self.speech.language();
            plan.speech_only = true;
            let source = self.speech.effective_source(&self.original);
            if !source.is_empty() && source != self.original.trim() {
                plan.speech_source = Some(PathBuf::from(source));
            }
        }
        plan
    }

    /// What the rows can use now: the Workshop items found, the packs recognised in the files.
    pub fn facts(&self) -> Found {
        let mut found = self.extras.found();
        found.packs = self.pack_facts.packs.clone();
        found.refused = self.pack_facts.refused.clone();
        found.kept = self.pack_facts.kept.clone();
        found.extreme = self.pack_facts.extreme.clone();
        found.base_models_installed = self.pack_facts.base_models_installed;
        found.extreme_installed = self.pack_facts.extreme_installed;
        found
    }

    /// The pack a row's archive once placed, when that archive is gone and the install still holds
    /// the pack from it (see `packs::kept_from`). `Err` names why nothing is kept.
    fn kept_pack(&self, asset: Asset, archive: &Path) -> Result<String, String> {
        let Some(kind) = crate::packs::Kind::of_asset(asset) else {
            return Err(format!("{} has no OpenForce pack", asset.label()));
        };
        let location = self.home();
        let manifest = crate::manifest::Manifest::load(&location);
        crate::packs::kept_from(&location, kind, archive, &manifest)
    }

    /// Look at the file of each row that works from one (a 7z or Download choice): the OpenForce
    /// packs in it are recognised by content and judged by their stamps. Cached by path. An archive
    /// that is gone is not read (a cached reading of it is stale): the pack the install holds from
    /// it is kept instead, or the row is refused.
    pub fn refresh_packs(&mut self) {
        let mut facts = Found::default();
        for asset in [Asset::Textures, Asset::Models, Asset::Faces] {
            if !matches!(self.sel.source(asset), Source::SevenZ | Source::Download) {
                continue;
            }
            let path = self.sel.archive_of(asset).trim().to_string();
            if path.is_empty() {
                continue;
            }
            if !Path::new(&path).exists() {
                match self.kept_pack(asset, Path::new(&path)) {
                    Ok(text) => {
                        facts.kept.insert(asset, text);
                    }
                    Err(why) => {
                        facts.refused.insert(asset, why);
                    }
                }
                continue;
            }
            let scan = self
                .scans
                .entry(path.clone())
                .or_insert_with(|| crate::packs::scan(Path::new(&path)));
            match scan {
                Err(e) => {
                    facts.refused.insert(asset, e.clone());
                }
                Ok(found) => {
                    let Some(kind) = crate::packs::Kind::of_asset(asset) else {
                        continue;
                    };
                    match crate::packs::pick(found, kind) {
                        Some((pack, verdict)) => match verdict.refusal() {
                            Some(why) => {
                                facts.refused.insert(asset, why.to_string());
                            }
                            None => {
                                facts.packs.insert(asset, pack.clone());
                            }
                        },
                        None if !found.problems.is_empty() => {
                            facts.refused.insert(asset, found.problems.join("; "));
                        }
                        None => {}
                    }
                }
            }
        }
        self.refresh_extreme(&mut facts);
        self.refresh_steam(&mut facts);
        self.pack_facts = facts;
    }

    /// The rows on the OpenForce packs' Workshop items (MOD-WS-6): when Steam has loaded every item
    /// of a pack, the packs in their folders, read once per version; when the items are gone, the
    /// pack the install holds from them.
    fn refresh_steam(&mut self, facts: &mut Found) {
        let steam = self.extras.found().steam;
        let mut waits = false;
        for (asset, items) in &steam {
            let kind = crate::packs::Kind::of_asset(*asset);
            let (Source::Workshop, Some(kind)) = (self.sel.source(*asset), kind) else {
                continue;
            };
            let Some(ready) = crate::steampacks::ready(items) else {
                waits = true;
                // Gone for good (unsubscribed), not on its way: Steam's half-loaded update is
                // waited for.
                let gone = items.iter().all(|i| {
                    use crate::steampacks::State;
                    matches!(i.state, State::NotSubscribed | State::NoSteam)
                });
                let Some(first) = items.first().filter(|_| gone) else {
                    continue;
                };
                if let Some(words) = self.kept_from_steam(kind, &first.id) {
                    facts.kept.insert(*asset, words);
                    waits = false;
                }
                continue;
            };
            let key: Vec<String> = ready
                .iter()
                .map(|(dir, version)| format!("{}@{version}", dir.display()))
                .collect();
            let scan = self
                .scans
                .entry(format!("steam:{}", key.join(";")))
                .or_insert_with(|| {
                    let dirs: Vec<PathBuf> = ready.into_iter().map(|(dir, _)| dir).collect();
                    Ok(crate::packs::scan_dirs(&dirs))
                });
            let Ok(found) = scan else {
                continue;
            };
            match crate::packs::pick(found, kind) {
                Some((pack, verdict)) => match verdict.refusal() {
                    Some(why) => {
                        facts.refused.insert(*asset, why.to_string());
                    }
                    None => {
                        facts.packs.insert(*asset, pack.clone());
                    }
                },
                None => {
                    let why = if found.problems.is_empty() {
                        format!("the Workshop item holds no {} pack", kind.label())
                    } else {
                        found.problems.join("; ")
                    };
                    facts.refused.insert(*asset, why);
                    // Steam may still replace the other parts: the next version is a new look.
                    waits = true;
                }
            }
            if *asset == Asset::Models && facts.extreme.is_none() {
                let extreme = crate::packs::pick(found, crate::packs::Kind::ModelsHdExtreme);
                facts.extreme = extreme
                    .filter(|(_, verdict)| verdict.refusal().is_none())
                    .map(|(pack, _)| pack.clone());
            }
        }
        self.extras.wait_for_steam(waits);
    }

    /// A run failed: the parts in Steam's folders may have changed under it, so they are looked at
    /// again and the rows wait until they fit together.
    fn steam_again(&mut self) {
        self.scans.retain(|key, _| !key.starts_with("steam:"));
        self.extras.steam_again();
    }

    /// The pack the install holds from a Workshop item that is gone, in words. The file is checked
    /// once, not on every frame.
    fn kept_from_steam(&mut self, kind: crate::packs::Kind, id: &str) -> Option<String> {
        let location = self.home();
        let placed = std::fs::metadata(location.join(kind.file())).ok()?;
        let key = format!("{id}|{}|{:?}", location.display(), placed.modified().ok());
        self.steam_kept
            .entry(key)
            .or_insert_with(|| {
                let manifest = crate::manifest::Manifest::load(&location);
                crate::packs::kept_named(&location, kind, id, &manifest).ok()
            })
            .clone()
    }

    /// The Extreme figure pack of the Models row: its own file, else the row's (one archive may
    /// hold both), and what the install already has of the two model packs.
    fn refresh_extreme(&mut self, facts: &mut Found) {
        if !self.sel.on_pack(Asset::Models) {
            return;
        }
        let location = self.home();
        let installed = |kind: crate::packs::Kind| {
            !self.location.trim().is_empty() && location.join(kind.file()).is_file()
        };
        facts.base_models_installed = installed(crate::packs::Kind::ModelsHd);
        facts.extreme_installed = installed(crate::packs::Kind::ModelsHdExtreme);
        for path in [
            self.sel.extreme_archive.trim().to_string(),
            self.sel.archive_of(Asset::Models).trim().to_string(),
        ] {
            if path.is_empty() || !Path::new(&path).exists() {
                continue;
            }
            let scan = self
                .scans
                .entry(path.clone())
                .or_insert_with(|| crate::packs::scan(Path::new(&path)));
            let Ok(found) = scan else {
                continue;
            };
            match crate::packs::pick(found, crate::packs::Kind::ModelsHdExtreme) {
                Some((pack, verdict)) => match verdict.refusal() {
                    Some(why) => {
                        facts.refused.insert(Asset::Models, why.to_string());
                    }
                    None => facts.extreme = Some(pack.clone()),
                },
                None => continue,
            }
            return;
        }
    }

    /// What stops an install now (a Workshop item that is not subscribed, a file not picked).
    pub fn blockers(&self) -> Vec<String> {
        // A speech import, a resources repair or an HD grounds repair is its own run: the asset
        // rows' choices do not take part in it.
        if self.resources_only || self.grounds_only {
            return Vec::new();
        }
        if self.speech.run {
            let mut out = Vec::new();
            if self.speech.language().is_none() {
                out.push(format!(
                    "{}: pass --speech-language (ger, eng, fra, spa, ita, rus, pol) or pick one",
                    self.speech.describe()
                ));
            }
            return out;
        }
        self.sel.blockers(&self.facts())
    }

    /// The Import speech button: one speech language into `<location>\languages\<tag>`.
    pub fn start_speech(&mut self) {
        if self.running() {
            return;
        }
        self.speech.run = true;
        self.start();
    }

    /// The panel's Remove button: ask first, one more click confirms.
    pub fn ask_remove_speech(&mut self, tag: &'static str) {
        if self.running() {
            return;
        }
        self.speech.confirm = Some(tag);
    }

    /// The confirm click (or Cancel): a cancel leaves the folder as it is.
    pub fn cancel_remove_speech(&mut self) {
        self.speech.confirm = None;
    }

    /// Delete what one of the setup's imports wrote; foreign files stay and are named.
    pub fn confirm_remove_speech(&mut self) {
        if self.running() {
            return;
        }
        let Some(tag) = self.speech.confirm.take() else {
            return;
        };
        match crate::speech::remove(&self.home(), tag) {
            Ok(removed) => {
                let mut line = format!(
                    "removed the {} speech ({} file(s), {})",
                    crate::speech::name_of_tag(removed.tag),
                    removed.files,
                    crate::launcher::size_words(removed.bytes)
                );
                if !removed.kept.is_empty() {
                    line.push_str(&format!(
                        "; kept {} file(s) that are not the import's: {}",
                        removed.kept.len(),
                        removed.kept.join(", ")
                    ));
                }
                self.status = line.clone();
                self.note(line);
            }
            Err(e) => {
                self.status = format!("cannot remove the speech: {e}");
                self.note(self.status.clone());
            }
        }
    }

    /// Choose a source for a row (the window's click); the refusal is shown in the status line.
    pub fn choose(&mut self, asset: Asset, source: Source) {
        if let Err(reason) = self.sel.set(asset, source) {
            self.status = format!("{}: {} - {reason}", asset.label(), source.label());
        }
        self.refresh_packs();
    }

    /// A scripted `set:` step of a capture run: `textures=convert`, `upscale=none`,
    /// `codec=h264`, `archive.models=PATH`, `popup=upscale|codec`.
    fn script_set(&mut self, text: &str) {
        let Some((key, value)) = text.split_once('=') else {
            return;
        };
        let (key, value) = (key.trim(), value.trim());
        if let Some(asset) = Asset::ALL.into_iter().find(|a| a.key() == key) {
            if let Some(source) = Source::ALL.into_iter().find(|s| s.key() == value) {
                self.choose(asset, source);
            }
        } else if key == "upscale" {
            self.sel.upscale = if value == "none" {
                None
            } else {
                Upscale::parse(value).or(self.sel.upscale)
            };
        } else if key == "figures" {
            self.sel.figure_high = value == "high";
        } else if key == "voice" {
            self.voice_open = matches!(value, "open" | "on" | "true" | "1");
            self.scroll_voice = self.voice_open;
        } else if key == "content" {
            self.hide_content = matches!(value, "hide" | "hidden");
            self.show_content = matches!(value, "shown" | "open" | "on" | "true" | "1");
        } else if key == "mods" {
            self.mods_open = matches!(value, "open" | "on" | "true" | "1");
            self.scroll_mods = self.mods_open;
        } else if key == "cpu" {
            self.sel.allow_cpu_upscale = matches!(value, "on" | "true" | "1");
        } else if key == "speech" {
            if let Some(tag) = crate::speech::parse_tag(value) {
                self.speech.pick = Some(tag);
            }
        } else if key == "speech-source" {
            self.speech.source = value.to_string();
            self.speech.pick = None;
        } else if let Some(asset) = key
            .strip_prefix("archive.")
            .and_then(|k| Asset::ALL.into_iter().find(|a| a.key() == k))
        {
            self.sel.archive.insert(asset, value.to_string());
        }
    }

    /// The settings this state would run with.
    pub fn settings(&self) -> Settings {
        let mut plan = self.plan();
        plan.strict_upscale = self.strict_upscale;
        Settings {
            original: PathBuf::from(self.original.trim()),
            location: self.home(),
            plan,
            record_settings: self.record_settings,
            dry_run: self.dry_run,
            config: self.config.clone(),
        }
    }

    /// The waiting stage lines of the current options (before a run).
    fn refresh_stages(&mut self) {
        if self.running() {
            return;
        }
        let plan = self.plan();
        if plan != self.run_plan || self.stages.is_empty() {
            self.run_plan = plan.clone();
            self.timings = Timings::load(&self.home());
            self.stages = plan
                .stages()
                .into_iter()
                .map(|id| StageUpdate {
                    id,
                    state: StageState::Waiting,
                    fraction: 0.0,
                    line: String::new(),
                    seconds: None,
                    work: None,
                })
                .collect();
        }
    }

    /// Install: check the folders, then start the asset stages on their worker threads; the
    /// import queue runs after them.
    pub fn start(&mut self) {
        if self.running() {
            return;
        }
        if self.extras.converting() || self.extras.queue.running() {
            self.status =
                "mods are being imported: wait for them or press Stop in the Import mods block"
                    .to_string();
            self.note(self.status.clone());
            return;
        }
        // The rows' files are read now: a run from the command line never drew a frame, and a
        // file deleted since the last look must not be taken from an older reading.
        self.refresh_packs();
        let blockers = self.blockers();
        if let Some(first) = blockers.first() {
            self.status = first.clone();
            for line in blockers {
                self.note(line);
            }
            return;
        }
        let kept: Vec<String> = self.pack_facts.kept.values().cloned().collect();
        for line in kept {
            self.note(line);
        }
        let settings = self.settings();
        let speech_only = settings.plan.speech_only;
        // A speech import names its own source: the original game folder is not needed when the
        // recordings come from another installation or a disc folder.
        if speech_only {
            if settings.location.as_os_str().is_empty() {
                self.status = "choose the install location".to_string();
                self.note(self.status.clone());
                return;
            }
            if let Some(source) = settings.plan.speech_source.as_ref() {
                if !source.is_dir() {
                    self.status = format!("the speech source {} does not exist", source.display());
                    self.note(self.status.clone());
                    return;
                }
            } else if !sf_install::is_install(&settings.original) {
                self.status = format!(
                    "{} is not a SpellForce Platinum folder (no pak\\ inside); choose the \
                     recordings' source instead",
                    settings.original.display()
                );
                self.note(self.status.clone());
                return;
            }
        } else {
            if !sf_install::is_install(&settings.original) {
                self.status = format!(
                    "{} is not a SpellForce Platinum folder (no pak\\ inside)",
                    settings.original.display()
                );
                self.note(self.status.clone());
                return;
            }
            if settings.location.as_os_str().is_empty() {
                self.status = "choose the install location".to_string();
                self.note(self.status.clone());
                return;
            }
            if let Err(e) = crate::copy::check_location(&settings.original, &settings.location) {
                self.status = e.to_string();
                self.note(self.status.clone());
                return;
            }
        }
        for (field, path) in [
            ("texture pack", &settings.plan.texture_pack),
            ("texture pack (part 2)", &settings.plan.texture_pack_2),
            ("model pack", &settings.plan.model_pack),
            ("music pack", &settings.plan.music_pack),
            ("HD textures", &settings.plan.hd_textures),
            ("soundtrack", &settings.plan.soundtrack),
        ] {
            if let Some(path) = path.as_ref().filter(|p| !p.exists()) {
                self.status = format!("the {field} {} does not exist", path.display());
                self.note(self.status.clone());
                self.then_queue = false;
                return;
            }
        }
        self.run_plan = settings.plan.clone();
        let alone = speech_only || settings.plan.resources_only || settings.plan.grounds_only;
        self.timings = Timings::load(&settings.location);
        self.stages.clear();
        self.outcome = None;
        self.upscale_rate = None;
        self.paces.clear();
        self.plan_logged = false;
        self.rate_logged = false;
        match Job::start(settings) {
            Ok(job) => {
                self.workers = job.workers;
                self.started = Some(job.started);
                self.job = Some(job);
                self.then_queue = !alone;
                self.status = if speech_only {
                    "importing the speech...".to_string()
                } else if alone {
                    "filling the editor resources...".to_string()
                } else {
                    "installing...".to_string()
                };
                self.note(if speech_only {
                    "speech import started".to_string()
                } else if alone {
                    "editor resources started".to_string()
                } else {
                    "installation started".to_string()
                });
            }
            Err(e) => {
                self.status = format!("cannot start: {e}");
                self.note(self.status.clone());
            }
        }
    }

    /// Ask every running stage to stop after its batch (Install's Stop). The queue does not
    /// follow a stopped install.
    pub fn stop(&mut self) {
        if let Some(job) = &self.job {
            job.cancel();
            self.then_queue = false;
            self.status = "stopping after the current batches...".to_string();
            self.note("stop asked for".to_string());
        }
    }

    /// The scripted click for this frame, once.
    pub fn take_click(&mut self) -> Option<(f32, f32)> {
        self.click.take()
    }

    /// A script step holds the script (the browser waits for its plan or its apply).
    pub fn holds_script(&self) -> bool {
        self.extras.repo.blocked()
    }

    /// A capture the script asked for: its name and its `NN_` order number (once).
    pub fn take_capture(&mut self) -> Option<(String, u64)> {
        let name = self.capture.take()?;
        self.captures_written = self.captures_written.saturating_add(1);
        Some((name, self.captures_written))
    }

    /// Import mods: run the queue (nothing while an install runs).
    pub fn start_queue(&mut self) {
        if self.running() {
            self.status = "an install is running: the queue runs after it".to_string();
            return;
        }
        if self.extras.run_queue() {
            self.status = "importing mods...".to_string();
        } else {
            self.status = "nothing in the import queue: add mods in the Mods section".to_string();
        }
    }

    /// Import mods' Stop: the converting mod ends cleanly, no other starts.
    pub fn stop_queue(&mut self) {
        self.extras.stop_queue();
        self.status = "stopping after the current mod...".to_string();
    }

    /// Open a picker for `field`.
    pub fn pick(&mut self, field: Field) {
        if self.picking.is_some() {
            return;
        }
        let archive;
        let current = match field {
            Field::Original => &self.original,
            Field::Location => &self.location,
            Field::SpeechSource => &self.speech.source,
            Field::Archive(asset) => {
                archive = self.sel.archive_of(asset).to_string();
                &archive
            }
        };
        let start = Some(PathBuf::from(current.trim())).filter(|p| !p.as_os_str().is_empty());
        self.picking = Some((field, platform::pick(field.kind(), field.title(), start)));
    }

    /// Restore the original game's field to the registry's value.
    pub fn reset_original(&mut self) {
        match &self.registry {
            Some(path) => {
                self.original = path.display().to_string();
                self.note(format!("original game reset to {}", path.display()));
            }
            None => self.note("the registry names no install to reset to".to_string()),
        }
    }

    /// Take what the workers and a picker reported since the last frame.
    pub fn poll(&mut self) {
        let app_id = sf_install::steam_app_id(Path::new(self.original.trim()));
        self.extras.use_settings(crate::modconv::Settings {
            upscale: self.sel.upscale,
            allow_cpu_upscale: self.sel.allow_cpu_upscale,
            figure_segments: if self.sel.figure_high {
                sf_meshhd::FIGURE_SEGMENTS_HIGH
            } else {
                sf_meshhd::FIGURE_SEGMENTS_DEFAULT
            },
        });
        // The poll records the install's Steam app id first: the scan looks in that app's Workshop
        // folder, and one started before it would look in app 1's.
        let home = self.home().display().to_string();
        self.extras.poll(&home, app_id);
        self.extras.ensure_scan(&home);
        if let Some(request) = self.extras.take_request() {
            self.apply_request(request);
        }
        if self.extras.take_restart() {
            self.relaunch();
        }
        if let Some((field, rx)) = &self.picking {
            if let Ok(answer) = rx.try_recv() {
                let field = *field;
                self.picking = None;
                if let Some(path) = answer {
                    let text = path.display().to_string();
                    match field {
                        Field::Original => self.original = text,
                        Field::Location => self.location = text,
                        Field::SpeechSource => {
                            self.speech.source = text;
                            // A new source is a new question: its own langid decides again.
                            self.speech.pick = None;
                        }
                        Field::Archive(asset) => {
                            self.sel.archive.insert(asset, text);
                        }
                    }
                }
            }
        }
        self.refresh_packs();
        // The original folder may have been edited or picked: the speech language follows it.
        self.speech.refresh(&self.original);
        self.sync_choices();
        self.refresh_stages();
        // The launcher: Play's game, the pending marker, the automatic apply, the workers.
        let running = self.running();
        self.launcher.poll(&self.home(), running);
        for line in std::mem::take(&mut self.launcher.fetch_notes) {
            self.note(line);
        }
        self.say_launcher();
        if self.launcher.take_restart() {
            self.relaunch();
        }
        let Some(job) = &self.job else {
            return;
        };
        let messages = job.poll();
        let mut done = None;
        for message in messages {
            match message {
                Message::Status(line) => self.note(line),
                Message::Stage(update) => {
                    match self.stages.iter_mut().find(|s| s.id == update.id) {
                        Some(existing) => *existing = update,
                        None => {
                            self.stages.push(update);
                            self.stages.sort_by_key(|s| s.id);
                        }
                    }
                }
                Message::Done(outcome) => done = Some(outcome),
            }
        }
        self.measure_rates();
        if let Some(outcome) = done {
            for failure in &outcome.failures {
                self.note(format!("failure: {failure}"));
            }
            let clean = outcome.failures.is_empty() && !outcome.cancelled;
            if !outcome.failures.is_empty() {
                self.steam_again();
            }
            self.status = outcome.summary.clone();
            self.outcome = Some(outcome);
            self.job = None;
            // Install then works through the import queue.
            if std::mem::take(&mut self.then_queue) && clean && self.extras.run_queue() {
                self.status = format!("{} - importing mods...", self.status);
            }
        }
    }

    /// A new line from the launcher (the game started or closed, the update's progress or
    /// failure) goes into the status line at the bottom, once.
    fn say_launcher(&mut self) {
        let now = (self.launcher.status.clone(), self.launcher.error.clone());
        if now == self.launcher_said {
            return;
        }
        if now.1 != self.launcher_said.1 && !now.1.is_empty() {
            self.status = now.1.clone();
        } else if now.0 != self.launcher_said.0 && !now.0.is_empty() {
            self.status = now.0.clone();
        }
        self.launcher_said = now;
    }

    /// Write the asset choices into the manifest when they changed; read the location's own
    /// choices when the location changed to one that holds some.
    fn sync_choices(&mut self) {
        if self.choices_for != self.location {
            self.choices_for = self.location.clone();
            if let Some(sel) = Selection::load(&self.home()) {
                self.sel = sel;
            }
            self.saved_choices = self.sel.to_json();
        }
        let now = self.sel.to_json();
        if now != self.saved_choices && !self.running() {
            let home = self.home();
            // The game folder of a location that exists is made with its first record.
            if sf_install::programs_dir(&home).is_dir() {
                let _ = std::fs::create_dir_all(&home);
            }
            if let Err(e) = self.sel.save(&home) {
                self.note(format!("could not save the choices: {e}"));
            }
            self.saved_choices = now;
        }
    }

    /// The setup was updated: start the new one and close this one.
    fn relaunch(&mut self) {
        let dir = sf_install::programs_dir(&self.home());
        let program = crate::copy::programs()
            .iter()
            .find(|p| p.contains("setup"))
            .map(|p| dir.join(p))
            .filter(|p| p.is_file())
            // A development build runs from its target folder: restart that same programme.
            .or_else(|| std::env::current_exe().ok())
            .filter(|p| p.is_file());
        match program {
            Some(path) => {
                let mut command = std::process::Command::new(&path);
                if let Some(original) = Some(self.original.trim()).filter(|o| !o.is_empty()) {
                    command.arg("--original").arg(original);
                }
                command.arg("--location").arg(&dir);
                match command.spawn() {
                    Ok(_) => {
                        self.note("updated: restarting into the new setup".to_string());
                        self.close = true;
                    }
                    Err(e) => self.note(format!("updated, but the new setup did not start: {e}")),
                }
            }
            None => self.note("updated: start the setup again to use the new one".to_string()),
        }
    }

    /// A downloaded file (the Downloads watcher found it): each OpenForce pack in it - read by its
    /// contents, whatever the file is called - becomes the Download file of its row. A file with
    /// none is the old High Res Textures `.7z` (images) when the Textures row waited for it, and
    /// nothing otherwise.
    fn apply_request(&mut self, request: Request) {
        let Request::File(path) = request;
        let text = path.display().to_string();
        let scan = crate::packs::scan(&path).unwrap_or_default();
        let mut taken: Vec<&str> = Vec::new();
        for pack in &scan.packs {
            // The Extreme figures add to the Models row; they never become its file.
            if pack.kind == crate::packs::Kind::ModelsHdExtreme {
                self.sel.extreme_archive = text.clone();
                self.sel.figure_high = true;
                if !self.sel.on_pack(Asset::Models) {
                    self.choose(Asset::Models, Source::Download);
                }
                taken.push(pack.kind.label());
                continue;
            }
            let asset = pack.kind.asset();
            self.sel.archive.insert(asset, text.clone());
            self.choose(asset, Source::Download);
            taken.push(pack.kind.label());
        }
        if taken.is_empty() {
            if self.sel.source(Asset::Textures) == Source::Download
                && path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("7z"))
            {
                self.sel.archive.insert(Asset::Textures, text);
                self.choose(Asset::Textures, Source::SevenZ);
                self.status = "the download holds HD images (the older High Res Textures): \
                               the Textures row converts them (7z)"
                    .to_string();
            } else {
                self.status = format!("{} holds no OpenForce pack", path.display());
            }
        } else {
            self.status = format!("downloaded: {} - press Install", taken.join(", "));
        }
        self.refresh_stages();
    }
    /// Follow the running stages' own rates and put the upscale's plan in the log once.
    ///
    /// The HD source upscale reports its work in input megapixels; a stage that counts items gets
    /// a pace from its fraction. Both are read between polls, so a stage that waits (a paused
    /// tool, a busy GPU, another stage's file) does not read as slower - the estimators drop such
    /// an interval themselves.
    fn measure_rates(&mut self) {
        let now = Instant::now();
        let mut said: Vec<String> = Vec::new();
        let upscale = self
            .stages
            .iter()
            .find(|s| s.id == StageId::Textures && s.state == StageState::Running)
            .and_then(|s| s.work.clone());
        if let Some(report) = upscale.filter(|w| w.work.is_known()) {
            let factor = self.run_plan.upscale.map_or(2, Upscale::factor);
            let prior = timing::upscale_prior(report.gpu, factor);
            let restart = match self.upscale_rate.as_mut() {
                Some(seen) if seen.machine == report.machine => {
                    let delta = report.work.done_mpx - seen.seen_mpx;
                    if delta > 0.0 {
                        let seconds = now.duration_since(seen.seen_at).as_secs_f64();
                        seen.rate.observe(delta, seconds);
                        seen.seen_mpx = report.work.done_mpx;
                        seen.seen_at = now;
                    }
                    false
                }
                _ => true,
            };
            if restart {
                self.upscale_rate = Some(UpscaleRate {
                    machine: report.machine.clone(),
                    rate: timing::Rate::new(prior),
                    seen_mpx: report.work.done_mpx,
                    seen_at: now,
                });
            }
            if !self.plan_logged {
                self.plan_logged = true;
                said.push(format!(
                    "textures: {} HD sources, {:.1} input Mpx to upscale ({})",
                    report.textures, report.work.total_mpx, report.machine
                ));
            }
            if !self.rate_logged {
                if let Some(seen) = self.upscale_rate.as_ref().filter(|s| s.rate.measured()) {
                    self.rate_logged = true;
                    said.push(format!(
                        "textures: {:.3} Mpx/s measured{}, {} of the upscale left",
                        seen.rate.mpx_per_s(),
                        if report.gpu {
                            " on the GPU"
                        } else {
                            " on the CPU"
                        },
                        timing::words(seen.rate.left_seconds(report.work.left_mpx()))
                    ));
                }
            }
        }
        for stage in &self.stages {
            // The textures stage measures itself from its work and rate; its fractions mix the
            // generation (hours) and the encode (minutes), so a fraction pace would misread it.
            if stage.state != StageState::Running || stage.id == StageId::Textures {
                continue;
            }
            match self.paces.get_mut(&stage.id) {
                Some(seen) => {
                    let moved = stage.fraction - seen.fraction;
                    if moved > 0.0 {
                        let seconds = now.duration_since(seen.at).as_secs_f64();
                        seen.pace.observe(moved, seconds);
                        seen.fraction = stage.fraction;
                        seen.at = now;
                    }
                }
                None => {
                    self.paces.insert(
                        stage.id,
                        StagePace {
                            pace: timing::Pace::new(),
                            fraction: stage.fraction,
                            at: now,
                        },
                    );
                }
            }
        }
        for line in said {
            self.note(line);
        }
    }

    /// A stage's expected seconds (the record, else the defaults) and its own remainder when it
    /// measures it: the upscale's work at its rate plus the stage's other parts, or any running
    /// stage's pace. `None` for a stage that measures nothing yet.
    fn stage_cost(&self, stage: &StageUpdate) -> (f64, Option<f64>) {
        let mut seconds = self
            .timings
            .seconds(&self.run_plan.cost_key(stage.id))
            .unwrap_or_else(|| self.run_plan.default_seconds(stage.id));
        let fraction = match stage.state {
            StageState::Done | StageState::Failed => 1.0,
            _ => stage.fraction,
        };
        if stage.state != StageState::Running {
            return (seconds, None);
        }
        if stage.id == StageId::Textures {
            let report: Option<&StageWork> = stage
                .work
                .as_ref()
                .filter(|w| w.work.is_known() && w.work.left_mpx() > 0.0);
            if let Some(report) = report {
                if let Some(seen) = self
                    .upscale_rate
                    .as_ref()
                    .filter(|u| u.machine == report.machine)
                {
                    // The stage's parts that are not the generation: the encode of the generated
                    // PNGs and the texture pack. Both are the plan's measured seconds.
                    let (_, _, pack) = self.run_plan.texture_parts();
                    let (_, encode) = self.run_plan.upscale_parts();
                    let rest = encode + pack;
                    let left = seen.rate.left_seconds(report.work.left_mpx()) + rest;
                    // The bar's weight follows what the work and the rate say.
                    seconds = seen.rate.left_seconds(report.work.total_mpx) + rest;
                    return (seconds, Some(left));
                }
            }
        }
        if stage.id != StageId::Textures {
            if let Some(seen) = self.paces.get(&stage.id) {
                let cap = (4.0 * seconds * (1.0 - fraction)).max(600.0);
                if let Some(left) = seen.pace.left(fraction, cap) {
                    return (seconds, Some(left));
                }
            }
        }
        (seconds, None)
    }

    /// The overall fraction and the estimated seconds left.
    pub fn overall(&self) -> (f64, Option<f64>) {
        let costs: Vec<StageCost> = self
            .stages
            .iter()
            .map(|s| {
                let (seconds, left) = self.stage_cost(s);
                StageCost {
                    seconds,
                    fraction: match s.state {
                        StageState::Done | StageState::Failed => 1.0,
                        _ => s.fraction,
                    },
                    gpu: s.id.gpu(),
                    left,
                }
            })
            .collect();
        let fraction = timing::overall(&costs);
        let elapsed = self.started.map_or(0.0, |t| t.elapsed().as_secs_f64());
        let left = if self.running() {
            timing::estimate(&costs, self.workers, elapsed)
        } else {
            None
        };
        (fraction, left)
    }

    /// Carry out one scripted step (a capture run drives the same handlers).
    pub fn step(&mut self, step: &Step) {
        match step {
            Step::Start => self.start(),
            Step::Stop => {
                self.stop();
                if self.extras.queue_busy() {
                    self.stop_queue();
                }
            }
            Step::Wait(_) => {}
            Step::Mods(text) => self.extras.script(text),
            Step::Repo(text) => {
                // A scripted step may come before the first frame drew the pages: read the
                // install's files first, as the draw would.
                let home = self.home().display().to_string();
                self.extras.repo.ensure_loaded(&home);
                self.extras.repo.script(text);
            }
            Step::Capture(name) => self.capture = Some(name.clone()),
            Step::Set(text) => self.script_set(text),
            Step::ImportMods => self.start_queue(),
            Step::ImportSpeech => self.start_speech(),
            Step::Click(x, y) => self.click = Some((*x as f32, *y as f32)),
        }
    }

    /// The panels: the page scrolls, the two action blocks stay at the bottom. The window opens
    /// here, whatever state the install is in (`SETUP-01-18-1`).
    pub fn ui(&mut self, ctx: &egui::Context) {
        ctx.root_ui(|root| {
            egui::Panel::bottom("setup-actions").show(root, |ui| {
                self.actions(ui);
            });
            egui::CentralPanel::default().show(root, |ui| {
                self.page(ui);
            });
        });
    }

    /// What the launcher has to say, under the header: the pending update with the automatic
    /// setting and the changed setup stages with their sizes, the last failure, and the offer
    /// to restart as administrator. Nothing is drawn when there is nothing to say.
    fn launcher_notices(&mut self, ui: &mut egui::Ui) {
        let root = self.home();
        let anything = self.launcher.pending.is_some()
            || !self.launcher.fetch_line.is_empty()
            || !self.launcher.fetch_error.is_empty()
            || !self.launcher.error.is_empty()
            || (!self.launcher.writable && launcher::healthy(&root));
        if !anything {
            return;
        }
        ui.add_space(4.0);
        // The programs this folder lacks, fetched from the release (or, where the package
        // carries them, only reported). Shown while it runs and after, with a retry on failure.
        if !self.launcher.fetch_line.is_empty() || !self.launcher.fetch_error.is_empty() {
            Self::full_box(ui, |ui| {
                if !self.launcher.fetch_line.is_empty() {
                    ui.label(egui::RichText::new(&self.launcher.fetch_line).small());
                }
                if self.launcher.fetching() {
                    let text = self.launcher.progress_line().unwrap_or_default();
                    ui.add(
                        egui::ProgressBar::new(self.launcher.progress_fraction())
                            .desired_height(16.0)
                            .text(text),
                    );
                }
                if !self.launcher.fetch_error.is_empty() {
                    ui.label(
                        egui::RichText::new(&self.launcher.fetch_error)
                            .small()
                            .color(ui.visuals().warn_fg_color),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Retry").clicked() {
                            self.launcher.retry_fetch();
                        }
                        ui.hyperlink_to(
                            "Open the release page",
                            crate::missing::release_page(crate::manifest::SETUP_VERSION),
                        );
                    });
                }
            });
            ui.add_space(4.0);
        }
        // The pending update: the marker the game's background check wrote (or the Update
        // button's own check). Program updates apply after the game quits unless the player
        // turned that off; setup stages are only ever listed here and downloaded by a click.
        if let Some(pending) = self.launcher.pending.clone() {
            Self::full_box(ui, |ui| {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("OpenForce {} is available", pending.tag))
                            .strong(),
                    );
                    ui.label(
                        egui::RichText::new(format!(
                            "programs, {}",
                            launcher::size_words(pending.size)
                        ))
                        .small()
                        .weak(),
                    );
                });
                let mut automatic = self.launcher.automatic;
                let changed = ui
                    .checkbox(
                        &mut automatic,
                        "Install program updates automatically after OpenForce quits",
                    )
                    .changed();
                if changed {
                    self.launcher.set_automatic(&root, automatic);
                }
                if self.launcher.automatic {
                    ui.label(
                        egui::RichText::new(
                            "It installs when OpenForce quits; your saves, settings and mods are \
                             kept.",
                        )
                        .small()
                        .weak(),
                    );
                } else {
                    ui.horizontal(|ui| {
                        if ui
                            .add_enabled(!self.launcher.busy(), egui::Button::new("Install now"))
                            .clicked()
                        {
                            self.launcher.start_apply(&root, true);
                        }
                        ui.label(
                            egui::RichText::new(
                                "Automatic installation is off; the update waits for this button.",
                            )
                            .small()
                            .weak(),
                        );
                    });
                }
                if !pending.stages.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(
                            "Setup stages this release changed (never downloaded by itself):",
                        )
                        .small()
                        .strong(),
                    );
                    for stage in &pending.stages {
                        ui.horizontal(|ui| {
                            ui.label(
                                egui::RichText::new(format!(
                                    "{} - {}",
                                    stage.name,
                                    launcher::size_words(stage.size)
                                ))
                                .small(),
                            );
                            if !stage.url.trim().is_empty() {
                                if ui
                                    .add_enabled(
                                        self.launcher.stage_downloading().is_none(),
                                        egui::Button::new("Download").small(),
                                    )
                                    .on_hover_text(
                                        "Saves the stage pack into your Downloads folder; pick \
                                         it in its row under Assets, then press Install",
                                    )
                                    .clicked()
                                {
                                    self.launcher.start_stage(stage);
                                }
                            } else {
                                ui.label(
                                    egui::RichText::new("press Install to convert it")
                                        .small()
                                        .weak(),
                                );
                            }
                        });
                    }
                    if !self.launcher.stage_line.is_empty() {
                        ui.label(egui::RichText::new(&self.launcher.stage_line).small());
                    }
                }
                if !pending.error.is_empty() {
                    ui.add_space(4.0);
                    ui.label(
                        egui::RichText::new(format!("The last attempt failed: {}", pending.error))
                            .small()
                            .color(ui.visuals().warn_fg_color),
                    );
                }
                if let Some(progress) = self.launcher.progress_line() {
                    ui.add_space(4.0);
                    ui.add(
                        egui::ProgressBar::new(self.launcher.progress_fraction())
                            .desired_height(16.0)
                            .text(progress),
                    );
                }
            });
            ui.add_space(4.0);
        }
        if !self.launcher.error.is_empty() {
            ui.label(
                egui::RichText::new(&self.launcher.error)
                    .small()
                    .color(ui.visuals().warn_fg_color),
            );
        }
        // A folder the apply cannot write says so, and offers the one elevation the programme
        // has (the game itself never elevates). A folder with no install and no update waiting
        // has nothing to apply.
        if !self.launcher.writable && (self.launcher.pending.is_some() || launcher::healthy(&root))
        {
            ui.add_space(4.0);
            Self::full_box(ui, |ui| {
                ui.label(
                    egui::RichText::new(
                        "This folder is not writable, so an update cannot be installed here.",
                    )
                    .small()
                    .color(ui.visuals().warn_fg_color),
                );
                if ui
                    .button("Restart as administrator to install the update")
                    .clicked()
                {
                    let exe = std::env::current_exe().unwrap_or_default();
                    let args = vec![
                        "--apply-now".to_string(),
                        "--location".to_string(),
                        self.location.trim().to_string(),
                    ];
                    match crate::platform::restart_elevated(&exe, &args) {
                        Ok(()) => {
                            self.launcher.status = "an administrator window opens...".to_string()
                        }
                        Err(e) => self.launcher.error = e,
                    }
                }
            });
        }
    }

    /// A pack field's identification line (cached until the text changes).
    fn pack_note(&mut self, slot: usize, kind: Kind, text: &str) -> (String, bool) {
        let text = text.trim().to_string();
        let Some(note) = self.notes.get_mut(slot) else {
            return (String::new(), false);
        };
        if note.path != text {
            note.path = text.clone();
            (note.text, note.ok) = if text.is_empty() {
                (String::new(), true)
            } else {
                match modpack::identify(Path::new(&text)) {
                    Ok(pack) => {
                        let count = pack.contents.count(kind);
                        (
                            format!(
                                "{}: {} ({})",
                                pack.origin.describe(),
                                pack.contents.describe(),
                                if count == 0 {
                                    format!("nothing a {} uses", kind.label())
                                } else {
                                    format!("{count} used")
                                }
                            ),
                            count > 0,
                        )
                    }
                    Err(e) => (e.to_string(), false),
                }
            };
        }
        (note.text.clone(), note.ok)
    }

    /// The identification line of an asset row's archive (empty for a `.7z`, which the
    /// textures stage unpacks itself).
    fn archive_note(&mut self, asset: Asset) -> (String, bool) {
        let path = self.sel.archive_of(asset).trim().to_string();
        let (slot, kind) = match asset {
            Asset::Textures => (0, Kind::Textures),
            Asset::Models => (1, Kind::Models),
            _ => (2, Kind::Music),
        };
        if path.is_empty() {
            return (String::new(), true);
        }
        if let Some(text) = self.pack_facts.kept.get(&asset) {
            return (text.clone(), true);
        }
        if let Some(why) = self.pack_facts.refused.get(&asset) {
            return (why.clone(), false);
        }
        if let Some(pack) = self.pack_facts.packs.get(&asset) {
            let stamp = match crate::packs::judge(pack.kind, pack.stamp.as_ref()) {
                crate::packs::Verdict::Current => "its stamp is this setup's",
                _ => "no stamp: its files match this setup's formats",
            };
            return (
                format!(
                    "OpenForce {} pack: placed as it is, nothing is converted here; {stamp}",
                    pack.kind.label()
                ),
                true,
            );
        }
        if asset == Asset::Textures && path.to_ascii_lowercase().ends_with(".7z") {
            return (
                "a .7z of HD images: unpacked and converted by the install".to_string(),
                true,
            );
        }
        if asset == Asset::Textures && Path::new(&path).is_dir() {
            if let crate::sources::Route::HdImages =
                crate::sources::textures_route(Path::new(&path))
            {
                return (
                    "a folder of HD images: converted by the install".to_string(),
                    true,
                );
            }
        }
        if path.to_ascii_lowercase().ends_with(".7z") {
            return (
                "a .7z cannot be read here: unpack it and pick the folder, or pick its .zip/.pak"
                    .to_string(),
                false,
            );
        }
        self.pack_note(slot, kind, &path)
    }

    /// A box the whole width wide.
    fn full_box(ui: &mut egui::Ui, body: impl FnOnce(&mut egui::Ui)) {
        egui::Frame::group(ui.style()).show(ui, |ui| {
            ui.set_width(ui.available_width());
            body(ui);
        });
    }

    /// The contents of the scrolling page: the header, the folders, the assets, the mods, the log.
    fn page(&mut self, ui: &mut egui::Ui) {
        let mut scroll = egui::ScrollArea::vertical()
            .id_salt("setup-page")
            .auto_shrink([false, false])
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible);
        if self.extras.take_scroll_bottom() {
            scroll = scroll.vertical_scroll_offset(1.0e6);
        }
        scroll.show(ui, |ui| {
            // Nothing widens the page past the window: a long line wraps instead.
            ui.set_max_width(ui.available_width());
            self.header(ui);
            self.launcher_notices(ui);
            ui.add_space(4.0);
            self.folders(ui);
            ui.add_space(4.0);
            // Game content: the rows, or a short line when the install is current.
            if self.extras.take_scroll_to(Page::Downloads) {
                ui.scroll_to_cursor(Some(egui::Align::TOP));
            }
            if self.content_visible() {
                self.assets(ui);
            } else if !self.hide_content {
                self.content_current(ui);
            }
            ui.add_space(4.0);
            // Voice languages (folded, owner 2026-12-05).
            let voice = egui::CollapsingHeader::new("Voice languages")
                .default_open(self.voice_open)
                .show(ui, |ui| self.speech(ui));
            if std::mem::take(&mut self.scroll_voice) {
                voice.header_response.scroll_to_me(Some(egui::Align::TOP));
            }
            ui.add_space(4.0);
            // Mods (folded); `--mods` opens it.
            let to_mods = self.extras.take_scroll_to(Page::Mods);
            let mods = egui::CollapsingHeader::new("Mods")
                .default_open(to_mods || self.mods_open)
                .show(ui, |ui| {
                    let home = self.home().display().to_string();
                    self.extras.mods_ui(ui, &home)
                });
            // A browser page's Start game / Join now: the launcher starts the game (the same
            // button the header has), now with the join argument when the handover asks for it.
            if let Some(action) = self.extras.repo.take_launch() {
                let root = self.home();
                match action {
                    crate::repo::Action::StartGame => self.launcher.play(&root),
                    crate::repo::Action::JoinNow => {
                        let address = self
                            .extras
                            .repo
                            .handover
                            .list()
                            .map(|h| h.ret.address.clone())
                            .unwrap_or_default();
                        self.launcher.join(&root, &address);
                    }
                    _ => {}
                }
            }
            if to_mods || std::mem::take(&mut self.scroll_mods) {
                mods.header_response.scroll_to_me(Some(egui::Align::TOP));
            }
            ui.add_space(4.0);
            self.advanced(ui);
            ui.add_space(4.0);
            egui::CollapsingHeader::new("Log")
                .default_open(self.running())
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("setup-log")
                        .max_height(160.0)
                        .auto_shrink([false, true])
                        .stick_to_bottom(true)
                        .show(ui, |ui| {
                            for line in &self.log {
                                ui.label(egui::RichText::new(line).monospace().small());
                            }
                        });
                });
        });
    }

    /// The title, the Update and Open folder buttons at the right, the one-line description.
    fn header(&mut self, ui: &mut egui::Ui) {
        let installed = env!("CARGO_PKG_VERSION");
        let mut clicked = false;
        ui.horizontal(|ui| {
            ui.heading("OpenForce setup");
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let state = &self.extras.update;
                let mut button = egui::Button::new(state.button(installed));
                if state.available() {
                    button = button.fill(egui::Color32::from_rgb(36, 112, 66)).stroke(
                        egui::Stroke::new(1.0, egui::Color32::from_rgb(110, 200, 140)),
                    );
                }
                let enabled = state.clickable() && !self.running() && !self.launcher.busy();
                let response = ui
                    .add_enabled(enabled, button)
                    .on_hover_text(state.tip(installed))
                    .on_disabled_hover_text(state.tip(installed));
                if response.clicked() {
                    clicked = true;
                }
            });
        });
        if clicked {
            self.extras.update_click(&self.home());
        }
        ui.label(
            egui::RichText::new("Your SpellForce install is only read, never changed.")
                .small()
                .weak(),
        );
    }

    /// The two folders side by side, each with its folder icon.
    fn folders(&mut self, ui: &mut egui::Ui) {
        let idle = !self.running();
        let mut action: Option<Field> = None;
        let mut reset = false;
        let original_ok = sf_install::is_install(Path::new(self.original.trim()));
        ui.columns(2, |cols| {
            if let Some(ui) = cols.get_mut(0) {
                ui.label(egui::RichText::new("Original game").strong());
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 26.0 - 54.0 - 16.0).max(60.0);
                    let wrong = !original_ok && !self.original.trim().is_empty();
                    let mut edit = egui::TextEdit::singleline(&mut self.original)
                        .desired_width(width)
                        .hint_text("the folder with pak\\ inside");
                    if wrong {
                        edit = edit.text_color(ui.visuals().warn_fg_color);
                    }
                    ui.add_enabled(idle, edit);
                    if icons::button(ui, Icon::Folder, idle, "Choose the original game folder")
                        .clicked()
                    {
                        action = Some(Field::Original);
                    }
                    if ui
                        .add_enabled(idle, egui::Button::new("Reset"))
                        .on_hover_text("Back to the install the registry names")
                        .clicked()
                    {
                        reset = true;
                    }
                });
            }
            if let Some(ui) = cols.get_mut(1) {
                ui.label(egui::RichText::new("Install location").strong());
                ui.horizontal(|ui| {
                    let width = (ui.available_width() - 26.0 - 8.0).max(60.0);
                    ui.add_enabled(
                        idle,
                        egui::TextEdit::singleline(&mut self.location)
                            .desired_width(width)
                            .hint_text("where OpenForce is installed"),
                    );
                    if icons::button(ui, Icon::Folder, idle, "Choose the install location")
                        .clicked()
                    {
                        action = Some(Field::Location);
                    }
                });
            }
        });
        if reset {
            self.reset_original();
        }
        if let Some(field) = action {
            self.pick(field);
        }
    }

    /// The speech languages (SETUP-01-16): where the recordings come from, the language to
    /// import, and every language already imported beside the install with its size and a
    /// Remove button.
    fn speech(&mut self, ui: &mut egui::Ui) {
        let idle = !self.running();
        let mut import = false;
        let mut action: Option<Field> = None;
        let mut reset_source = false;
        let mut ask: Option<&'static str> = None;
        let mut confirm = false;
        let mut cancel = false;
        let listed = crate::speech::imported(&self.home());
        Self::full_box(ui, |ui| {
            ui.label(egui::RichText::new("Speech languages").strong());
            ui.label(
                egui::RichText::new(
                    "A SpellForce install holds one language's speech: Steam replaces it when the \
                     game's language changes. Choose where the recordings come from - this \
                     install, another SpellForce installation, or a disc folder of any language - \
                     and import one language. Repeat it for the others; each goes into its own \
                     folder beside the game and the game's speech language row offers it.",
                )
                .small()
                .weak(),
            );
            ui.add_space(2.0);
            // Where the recordings come from; empty is the original game.
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Recordings from").strong());
                let width = (ui.available_width() - 26.0 - 100.0 - 12.0).max(120.0);
                ui.add_enabled(
                    idle,
                    egui::TextEdit::singleline(&mut self.speech.source)
                        .desired_width(width)
                        .hint_text("this original game"),
                );
                if icons::button(
                    ui,
                    Icon::Folder,
                    idle,
                    "Choose another installation or a disc folder",
                )
                .clicked()
                {
                    action = Some(Field::SpeechSource);
                }
                if ui
                    .add_enabled(
                        idle && !self.speech.source.trim().is_empty(),
                        egui::Button::new("This install"),
                    )
                    .on_hover_text("Read the speech from the original game again")
                    .clicked()
                {
                    reset_source = true;
                }
            });
            ui.add_space(2.0);
            ui.horizontal(|ui| {
                let language = self.speech.language();
                egui::ComboBox::from_id_salt("setup-speech-language")
                    .width(174.0)
                    .selected_text(match language {
                        Some(tag) => crate::speech::name_of_tag(tag).to_string(),
                        None => "pick a language".to_string(),
                    })
                    .show_ui(ui, |ui| {
                        for tag in crate::speech::TAGS {
                            let name = crate::speech::name_of_tag(tag);
                            if ui.selectable_label(language == Some(tag), name).clicked() {
                                self.speech.pick = Some(tag);
                            }
                        }
                    });
                let can_import = idle && language.is_some();
                if ui
                    .add_enabled(
                        can_import,
                        egui::Button::new(egui::RichText::new("Import speech").strong())
                            .min_size(egui::vec2(120.0, 24.0)),
                    )
                    .on_hover_text(
                        "Converts the source's speech into languages\\<tag> (Opus): the game's \
                         speech language row can then play it",
                    )
                    .on_disabled_hover_text(if idle {
                        "the source's speech language could not be read: pick one"
                    } else {
                        "an installation is running"
                    })
                    .clicked()
                {
                    import = true;
                }
                ui.label(
                    egui::RichText::new(if listed.is_empty() {
                        "no language imported yet".to_string()
                    } else {
                        format!("{} language(s) imported", listed.len())
                    })
                    .small()
                    .weak(),
                );
            });
            ui.label(egui::RichText::new(self.speech.describe()).small().weak());
            // What is already imported, with its size, and a way to remove it. A folder the
            // setup did not write is named as such and never removed; a Remove asks first.
            if !listed.is_empty() {
                ui.add_space(4.0);
                ui.separator();
                for found in &listed {
                    ui.horizontal(|ui| {
                        let line = format!(
                            "{}  -  {} file(s), {}",
                            crate::speech::name_of_tag(found.tag),
                            found.files,
                            crate::launcher::size_words(found.bytes)
                        );
                        if !found.own {
                            ui.label(line);
                            ui.label(egui::RichText::new("not imported by the setup").small());
                            return;
                        }
                        ui.label(line);
                        if self.speech.confirm == Some(found.tag) {
                            if ui
                                .add(egui::Button::new(format!(
                                    "Remove {}? {} file(s), {}",
                                    crate::speech::name_of_tag(found.tag),
                                    found.files,
                                    crate::launcher::size_words(found.bytes)
                                )))
                                .on_hover_text(
                                    "Removes only the files the import wrote; anything else in \
                                     the folder stays and is named",
                                )
                                .clicked()
                            {
                                confirm = true;
                            }
                            if ui.add_enabled(idle, egui::Button::new("Cancel")).clicked() {
                                cancel = true;
                            }
                        } else if ui
                            .add_enabled(idle, egui::Button::new("Remove"))
                            .on_hover_text(format!(
                                "Asks first; then deletes only the files the import wrote into \
                                 languages\\{}",
                                found.tag
                            ))
                            .clicked()
                        {
                            ask = Some(found.tag);
                        }
                    });
                }
            }
        });
        if reset_source {
            self.speech.source.clear();
            self.speech.pick = None;
        }
        if let Some(tag) = ask {
            self.ask_remove_speech(tag);
        }
        if cancel {
            self.cancel_remove_speech();
        }
        if confirm {
            self.confirm_remove_speech();
        }
        if let Some(field) = action {
            self.pick(field);
        }
        if import {
            self.start_speech();
        }
    }

    /// Whether the Game content rows are drawn: a fresh install, or the player asked to change it.
    fn content_visible(&self) -> bool {
        !self.hide_content && (self.show_content || !launcher::healthy(&self.home()))
    }

    /// The short line shown in place of the rows when the install is current (owner 2026-12-05).
    fn content_current(&mut self, ui: &mut egui::Ui) {
        let mut change = false;
        Self::full_box(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Game content").strong());
                if ui.button("Change content...").clicked() {
                    change = true;
                }
            });
            ui.label(
                egui::RichText::new(
                    "Your install is current: nothing needs converting. Change a part here, then \
                     press Apply changes.",
                )
                .small()
                .weak(),
            );
        });
        if change {
            self.show_content = true;
        }
    }

    /// The Advanced disclosure (owner 2026-12-05): the few technical options, folded away.
    fn advanced(&mut self, ui: &mut egui::Ui) {
        egui::CollapsingHeader::new("Advanced")
            .default_open(false)
            .show(ui, |ui| {
                Self::full_box(ui, |ui| {
                    ui.label(egui::RichText::new("Texture upscale").strong());
                    let text = self.sel.upscale.map_or("Don't upscale", Upscale::label);
                    egui::ComboBox::from_id_salt(egui::IdSalt::new("upscale-advanced"))
                        .width(260.0)
                        .selected_text(text)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.sel.upscale, None, "Don't upscale");
                            for choice in Upscale::ALL {
                                ui.selectable_value(
                                    &mut self.sel.upscale,
                                    Some(choice),
                                    choice.label(),
                                );
                            }
                        });
                    ui.checkbox(
                        &mut self.sel.allow_cpu_upscale,
                        "Use the CPU filter if Real-ESRGAN cannot run",
                    );
                    if self.sel.allow_cpu_upscale && self.sel.upscale.is_some() {
                        ui.colored_label(
                            ui.visuals().warn_fg_color,
                            "WARNING: the CPU filter is allowed - HD textures will be slow and \
                             softer than Real-ESRGAN; a release needs the GPU",
                        );
                    }
                    self.figure_box(ui);
                    ui.checkbox(&mut self.pack, "Pack the data folders into .ofpak files");
                    ui.checkbox(
                        &mut self.recreate_hd_sources,
                        "Recreate the HD texture sources even when they exist",
                    );
                    ui.label(
                        egui::RichText::new(
                            "More options are on the command line (--keep-hd-sources, \
                             --repair-hd, --asset-pack, ...; see --help).",
                        )
                        .small()
                        .weak(),
                    );
                });
            });
    }

    /// "High-detail figures", disabled with its reason when the models cannot give them.
    fn figure_box(&mut self, ui: &mut egui::Ui) {
        let state = self.sel.figure_box(&self.facts());
        let mut ticked = state.ticked;
        let label = if self.sel.on_pack(Asset::Models) {
            "High-detail figures (4 segments per edge, the Extreme figure pack)"
        } else {
            "High-detail figures (4 segments per edge, a 500 MB figure set)"
        };
        let response = ui.add_enabled(state.enabled, egui::Checkbox::new(&mut ticked, label));
        if response.changed() {
            self.sel.figure_high = ticked;
        }
        if let Some(reason) = state.reason {
            ui.label(egui::RichText::new(reason).small().weak());
        }
    }

    /// The Assets section: one row per part, a ready-made pack or the game's own files.
    fn assets(&mut self, ui: &mut egui::Ui) {
        let idle = !self.running();
        let found = self.extras.found();
        let mut action: Option<Field> = None;
        let mut pack: Option<(Asset, crate::hdassets::PackHost)> = None;
        let mut steam: Option<Asset> = None;
        let mut open_steam: Option<String> = None;
        let mut skip: Option<Asset> = None;
        Self::full_box(ui, |ui| {
            ui.label(egui::RichText::new("Game content").strong());
            ui.add_space(2.0);
            ui.add_enabled_ui(idle, |ui| {
                for asset in Asset::ALL {
                    self.asset_row(
                        ui,
                        asset,
                        &found,
                        &mut action,
                        &mut pack,
                        &mut steam,
                        &mut open_steam,
                        &mut skip,
                    );
                    ui.add_space(2.0);
                }
            });
        });
        if let Some((asset, host)) = pack {
            self.extras.open_pack_page(asset, host);
        }
        if let Some(asset) = steam {
            // Steam only ever means the Workshop item the row already knows (owner 2026-12-05).
            self.choose(asset, Source::Workshop);
        }
        if let Some(id) = open_steam {
            self.extras.open_steam_item(&id);
        }
        if let Some(asset) = skip {
            // "Skip <row> for now" leaves the part as the game ships it (the Copy source).
            self.choose(asset, Source::Copy);
        }
        if let Some(field) = action {
            self.pick(field);
        }
    }

    /// One asset row: the two choices, then what the choice shows.
    #[allow(clippy::too_many_arguments)]
    fn asset_row(
        &mut self,
        ui: &mut egui::Ui,
        asset: Asset,
        found: &Found,
        action: &mut Option<Field>,
        pack: &mut Option<(Asset, crate::hdassets::PackHost)>,
        steam: &mut Option<Asset>,
        open_steam: &mut Option<String>,
        skip: &mut Option<Asset>,
    ) {
        let source = self.sel.source(asset);
        let on_pack = self.sel.on_pack(asset);
        let can_pack = self.sel.disabled(asset, Source::Download).is_none()
            || self.sel.disabled(asset, Source::SevenZ).is_none()
            || self.sel.disabled(asset, Source::Workshop).is_none();
        let indent = HEAD_WIDTH + 8.0;
        ui.horizontal(|ui| {
            ui.add_sized(
                [HEAD_WIDTH, CHOICE_SIZE[1]],
                egui::Label::new(egui::RichText::new(asset.label()).strong()),
            );
            let pack_label = if can_pack {
                "Ready-made pack (recommended)"
            } else {
                "Ready-made pack"
            };
            if ui
                .add_enabled(
                    can_pack,
                    egui::Button::selectable(on_pack, pack_label).min_size(egui::vec2(232.0, 24.0)),
                )
                .on_disabled_hover_text("no ready-made pack is published for this part")
                .clicked()
            {
                // A Download when one is published, then the Workshop item, then a local archive.
                let mut chosen = None;
                for cand in [Source::Download, Source::Workshop, Source::SevenZ] {
                    if self.sel.disabled(asset, cand).is_none() {
                        chosen = Some(cand);
                        break;
                    }
                }
                if let Some(cand) = chosen {
                    self.choose(asset, cand);
                }
            }
            if ui
                .add(
                    egui::Button::selectable(source == Source::Convert, "Build from my game files")
                        .min_size(egui::vec2(200.0, 24.0)),
                )
                .on_hover_text("Convert the part from your own SpellForce files")
                .clicked()
            {
                self.choose(asset, Source::Convert);
            }
        });
        // The one "Get the pack" control per row (owner 2026-12-05): ModDB first, then Nexus,
        // then Steam where the part has a Workshop item.
        let hosts = crate::hdassets::PackHost::for_asset(asset);
        if source == Source::Workshop {
            // A Workshop row: the sources menu (to switch host) and the items it needs.
            if !hosts.is_empty() {
                ui.horizontal(|ui| {
                    ui.add_space(indent);
                    self.pack_menu(ui, &hosts, asset, pack, steam);
                });
            }
            for reveal in self.sel.reveals(asset) {
                self.reveal_row(ui, asset, found, reveal, action, open_steam);
            }
            if found.steam.contains_key(&asset) {
                Self::note_line(ui, indent, &self.steam_note(asset));
            }
            return;
        }
        if on_pack {
            // One line: the source menu, then the file field - or, with no file yet, the
            // action and the Skip button (owner 2026-12-05). One note only when there is a
            // file or a pack; the amber line is the action otherwise.
            let has_file = !self.sel.archive_of(asset).trim().is_empty();
            let has_pack = self.pack_facts.packs.contains_key(&asset)
                || self.pack_facts.kept.contains_key(&asset);
            ui.horizontal(|ui| {
                ui.add_space(indent);
                if !hosts.is_empty() {
                    self.pack_menu(ui, &hosts, asset, pack, steam);
                }
                if has_file || has_pack {
                    let mut text = self.sel.archive_of(asset).to_string();
                    let width = (ui.available_width() - 26.0 - 10.0).max(60.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut text)
                            .desired_width(width)
                            .hint_text("the downloaded file (or pick it)"),
                    );
                    self.sel.archive.insert(asset, text);
                    if icons::button(ui, Icon::Folder, true, "Pick the downloaded file").clicked() {
                        self.extras.stop_watching();
                        *action = Some(Field::Archive(asset));
                    }
                    if self.extras.watching() {
                        ui.label(egui::RichText::new("Watching...").small().weak());
                    }
                } else {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        "Get the pack first, or choose Build from my game files",
                    );
                    if ui
                        .button(format!("Skip {} for now", asset.label()))
                        .clicked()
                    {
                        *skip = Some(asset);
                    }
                }
            });
            if has_file || has_pack {
                let note = self.archive_note(asset);
                if !note.0.is_empty() {
                    Self::note_line(ui, indent, &note);
                } else if !self.extras.textures_line.is_empty() {
                    let line = (self.extras.textures_line.clone(), true);
                    Self::note_line(ui, indent, &line);
                } else if asset == Asset::Textures {
                    Self::note_line(ui, indent, &(READY_MADE_NOTE.to_string(), true));
                }
            }
            return;
        }
        // Build from the game's files: the row's own controls (upscale, figure detail).
        for reveal in self.sel.reveals(asset) {
            self.reveal_row(ui, asset, found, reveal, action, open_steam);
        }
    }

    /// The line under a row on the OpenForce items: what the pack is, why it is refused, or that the
    /// Workshop needs the game on Steam.
    fn steam_note(&self, asset: Asset) -> (String, bool) {
        if let Some(text) = self.pack_facts.kept.get(&asset) {
            return (text.clone(), true);
        }
        if let Some(why) = self.pack_facts.refused.get(&asset) {
            return (why.clone(), false);
        }
        if self.pack_facts.packs.contains_key(&asset) {
            let text = "complete: Install copies it into the OpenForce folder. You can \
                        unsubscribe afterwards";
            return (text.to_string(), true);
        }
        (crate::steampacks::NEEDS_STEAM_GAME.to_string(), true)
    }

    /// The one "Get the pack" menu: ModDB, Nexus, and Steam where the part has a Workshop item.
    fn pack_menu(
        &self,
        ui: &mut egui::Ui,
        hosts: &[crate::hdassets::PackHost],
        asset: Asset,
        pack: &mut Option<(Asset, crate::hdassets::PackHost)>,
        steam: &mut Option<Asset>,
    ) {
        ui.menu_button("Get the pack", |ui| {
            for host in hosts {
                if ui.button(host.label()).clicked() {
                    if *host == crate::hdassets::PackHost::Steam {
                        *steam = Some(asset);
                    } else {
                        *pack = Some((asset, *host));
                    }
                    ui.close();
                }
            }
        });
    }

    /// One reveal's controls under a row.
    fn reveal_row(
        &mut self,
        ui: &mut egui::Ui,
        asset: Asset,
        found: &Found,
        reveal: Reveal,
        action: &mut Option<Field>,
        open_steam: &mut Option<String>,
    ) {
        let indent = HEAD_WIDTH + 8.0;
        match reveal {
            Reveal::UpscaleChoice => {
                ui.horizontal(|ui| {
                    ui.add_space(indent);
                    ui.label("Upscale:");
                    let text = self.sel.upscale.map_or("Don't upscale", Upscale::label);
                    egui::ComboBox::from_id_salt(egui::IdSalt::new("upscale"))
                        .width(180.0)
                        .selected_text(text)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.sel.upscale, None, "Don't upscale");
                            ui.selectable_value(
                                &mut self.sel.upscale,
                                Some(Upscale::X2),
                                Upscale::X2.label(),
                            );
                        });
                    ui.label(
                        egui::RichText::new("(x4 / x8 under Advanced)")
                            .small()
                            .weak(),
                    );
                });
            }
            Reveal::ArchivePath => {
                ui.horizontal(|ui| {
                    ui.add_space(indent);
                    let mut text = self.sel.archive_of(asset).to_string();
                    let width = (ui.available_width() - 26.0 - 10.0).max(60.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut text)
                            .desired_width(width)
                            .hint_text(match asset {
                                Asset::Textures => "a pack or its folder",
                                _ => "a pack (.pak, .zip, .7z) or its folder",
                            }),
                    );
                    self.sel.archive.insert(asset, text);
                    if icons::button(ui, Icon::Folder, true, "Pick the archive or folder").clicked()
                    {
                        *action = Some(Field::Archive(asset));
                    }
                });
                let note = self.archive_note(asset);
                Self::note_line(ui, indent, &note);
            }
            Reveal::DownloadRoute => {
                // Kept for the command line's mapping; the window now offers the three sources
                // through "Get the pack" (owner 2026-12-05).
                ui.horizontal(|ui| {
                    ui.add_space(indent);
                    let mut text = self.sel.archive_of(asset).to_string();
                    let width = (ui.available_width() - 26.0 - 10.0).max(60.0);
                    ui.add(
                        egui::TextEdit::singleline(&mut text)
                            .desired_width(width)
                            .hint_text("the downloaded file (or pick it)"),
                    );
                    self.sel.archive.insert(asset, text);
                    if icons::button(ui, Icon::Folder, true, "Pick the downloaded file").clicked() {
                        self.extras.stop_watching();
                        *action = Some(Field::Archive(asset));
                    }
                });
                let note = self.archive_note(asset);
                Self::note_line(ui, indent, &note);
            }
            Reveal::WorkshopParts => {
                for part in crate::sources::workshop_parts(asset, found) {
                    ui.horizontal(|ui| {
                        ui.add_space(indent);
                        let name = if part.id.is_empty() {
                            part.name.to_string()
                        } else {
                            format!("{} ({})", part.name, part.id)
                        };
                        if part.found {
                            ui.colored_label(
                                egui::Color32::from_rgb(110, 190, 120),
                                format!("{name}: found in your Steam libraries"),
                            );
                        } else {
                            ui.colored_label(
                                ui.visuals().warn_fg_color,
                                match part.note {
                                    Some(note) => format!("{name}: {note}"),
                                    None => format!(
                                        "{name}: MISSING - subscribe in Steam, then press reload"
                                    ),
                                },
                            );
                            if part.page
                                && ui
                                    .small_button("Open in Steam")
                                    .on_hover_text("Opens the item's page in the Steam client")
                                    .clicked()
                            {
                                *open_steam = Some(part.id.to_string());
                            }
                        }
                    });
                }
            }
            Reveal::SoundtrackOnly => {
                Self::note_line(
                    ui,
                    indent,
                    &(
                        "replaces only the soundtrack; the sound effects are still converted"
                            .to_string(),
                        true,
                    ),
                );
            }
        }
    }

    /// A note under a row (weak when it fits, the warning colour when not).
    fn note_line(ui: &mut egui::Ui, indent: f32, (text, ok): &(String, bool)) {
        if text.is_empty() {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.add_space(indent);
            let color = if *ok {
                ui.visuals().weak_text_color()
            } else {
                ui.visuals().warn_fg_color
            };
            ui.label(egui::RichText::new(text).small().color(color));
        });
    }

    /// The one action block at the bottom (owner 2026-12-05): the primary button (Install /
    /// Apply changes / Stop), then Close and Play with the status line. Before a run the bar
    /// holds only the buttons and one estimate line; the progress area appears while a run goes
    /// and after it.
    fn actions(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        self.install_block(ui);
        ui.add_space(2.0);
        ui.horizontal(|ui| {
            let root = self.home();
            let healthy = launcher::healthy(&root);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let idle = !self.running() && !self.extras.queue_busy() && !self.launcher.busy();
                if ui.add_enabled(idle, egui::Button::new("Close")).clicked() {
                    self.close = true;
                }
                if healthy {
                    let playing = self.launcher.playing.is_some();
                    let label = if playing {
                        "OpenForce is running..."
                    } else {
                        "Play"
                    };
                    if ui
                        .add_enabled(idle && !playing, egui::Button::new(label))
                        .on_hover_text("Starts the game and stays open until it closes")
                        .clicked()
                    {
                        self.launcher.play(&root);
                    }
                }
                ui.with_layout(egui::Layout::left_to_right(egui::Align::Center), |ui| {
                    ui.add(egui::Label::new(egui::RichText::new(&self.status).small()).truncate());
                });
            });
        });
        ui.add_space(2.0);
    }

    /// The pre-run estimate line (owner 2026-12-05): the chosen packs' download size and the
    /// full-build time, from the measured table (DESIGN A.5, docs/INSTALL.md).
    fn estimate_line(&self) -> String {
        let mut bytes = 0u64;
        let mut packs = 0usize;
        for asset in [Asset::Textures, Asset::Models, Asset::Faces] {
            let from_steam = self.sel.source(asset) == Source::Workshop
                && !crate::steampacks::items(asset).is_empty();
            if from_steam || matches!(self.sel.source(asset), Source::Download | Source::SevenZ) {
                packs += 1;
                bytes = bytes.saturating_add(crate::hdassets::pack_bytes(asset).unwrap_or(0));
            }
        }
        if self.sel.audio == Source::Workshop {
            packs += 1;
        }
        if packs == 0 {
            return "Building every part from your game files takes about 5 h 45 min.".to_string();
        }
        if bytes == 0 {
            "About 20 min with the ready-made pack(s), or about 5 h 45 min if you build every \
             part from your game files."
                .to_string()
        } else {
            format!(
                "About 20 min with the ready-made packs ({} to download), or about 5 h 45 min if \
                 you build every part from your game files.",
                launcher::size_words(bytes)
            )
        }
    }

    /// Install / Apply changes / Stop: the button, then - while a run goes or after it - the one
    /// progress area (the overall bar, the stage bars and the converting mod's bar).
    fn install_block(&mut self, ui: &mut egui::Ui) {
        let healthy = launcher::healthy(&self.home());
        let (fill, ink) = (
            ui.visuals().selection.bg_fill,
            ui.visuals().selection.stroke.color,
        );
        ui.horizontal(|ui| {
            if self.running() {
                let stopping = self.job.as_ref().is_some_and(Job::cancelling);
                let label = if stopping { "Stopping..." } else { "Stop" };
                if ui
                    .add_sized([130.0, 28.0], egui::Button::new(label))
                    .on_hover_text("Stops after the current batches; the next install continues")
                    .clicked()
                {
                    self.stop();
                }
            } else {
                let applying = self.launcher.applying();
                let fetching = self.launcher.fetching();
                let enabled = !self.extras.queue_busy() && !applying && !fetching;
                let label = if healthy { "Apply changes" } else { "Install" };
                if ui
                    .add_enabled(
                        enabled,
                        egui::Button::new(egui::RichText::new(label).strong().color(ink))
                            .min_size(egui::vec2(130.0, 28.0))
                            .fill(fill),
                    )
                    .on_hover_text("Runs the game content above, then any pending mod work")
                    .on_disabled_hover_text(if applying {
                        "An update is being installed: the setup restarts when it is done"
                    } else if fetching {
                        "The missing programs are being downloaded: the button is ready when that \
                         is done"
                    } else {
                        "Mods are being imported: wait for them or press Stop"
                    })
                    .clicked()
                {
                    self.speech.run = false;
                    self.resources_only = false;
                    self.grounds_only = false;
                    self.start();
                }
            }
            ui.label(
                egui::RichText::new(format!(
                    "{} mod(s) follow in the queue",
                    self.extras.queue.pending()
                ))
                .small()
                .weak(),
            );
        });
        // Before a run: only the estimate. While a run goes and after it: the progress area.
        if !self.running() && self.outcome.is_none() {
            // The estimate is for a first install (the rows are shown); a current install has
            // nothing to estimate.
            if self.content_visible() {
                ui.label(egui::RichText::new(self.estimate_line()).small().weak());
            }
            return;
        }
        let (fraction, left) = self.overall();
        let eta = match (self.running(), left) {
            (true, Some(seconds)) => format!("about {} left", timing::words(seconds)),
            (true, None) => "estimating the time left...".to_string(),
            (false, _) => match &self.outcome {
                Some(outcome) => outcome.summary.clone(),
                None => "not started".to_string(),
            },
        };
        ui.add(
            egui::ProgressBar::new(fraction as f32)
                .desired_height(20.0)
                .text(format!("Overall {:.0}%  -  {eta}", fraction * 100.0)),
        );
        egui::ScrollArea::vertical()
            .id_salt("setup-stages")
            .max_height((ui.ctx().content_rect().height() * 0.1).clamp(30.0, 84.0))
            .auto_shrink([false, true])
            .show(ui, |ui| {
                for stage in &self.stages {
                    let (mark, fraction) = match stage.state {
                        StageState::Waiting => ("waiting", 0.0),
                        StageState::Running => ("", stage.fraction),
                        StageState::Done => ("done", 1.0),
                        StageState::Failed => ("FAILED", stage.fraction),
                        StageState::Stopped => ("stopped", stage.fraction),
                    };
                    let time = stage
                        .seconds
                        .map(|s| format!(" in {}", timing::words(s)))
                        .unwrap_or_default();
                    let text = if mark.is_empty() {
                        let left = self
                            .stage_cost(stage)
                            .1
                            .map(|s| format!(" - about {} left", timing::words(s)))
                            .unwrap_or_default();
                        format!(
                            "{} {:.0}%  {}{left}",
                            stage.id.label(),
                            fraction * 100.0,
                            stage.line
                        )
                    } else {
                        format!("{} - {mark}{time}  {}", stage.id.label(), stage.line)
                    };
                    ui.add(
                        egui::ProgressBar::new(fraction as f32)
                            .desired_height(14.0)
                            .text(egui::RichText::new(text).small()),
                    );
                }
            });
        if self.extras.converting() {
            self.extras.conversion_strip(ui);
        }
    }
}

/// `--list`: print every installation the search finds.
pub fn list_installs() {
    let found = sf_install::installs(&sf_install::Search::shipped());
    if found.is_empty() {
        println!("no installation found");
    }
    for entry in found {
        println!("{} ({})", entry.root.display(), entry.source.label());
    }
}

/// The install the command-line actions work on: `--location`, else the folder the setup is in
/// (the same rule the pack stage and `--remove-patch` use).
fn acting_location(options: &Options) -> PathBuf {
    options
        .location
        .clone()
        .or_else(|| sf_install::default_location(sf_install::exe_dir().as_deref()))
        .map(|dir| launcher::home(&dir))
        .unwrap_or_default()
}

/// `--list-speech`: print every speech language imported beside the install, with its files and
/// its size, so a player can see what the game's speech language row will offer.
pub fn list_speech(options: &Options) {
    let location = acting_location(options);
    let found = crate::speech::imported(&location);
    if found.is_empty() {
        println!(
            "no speech language is imported beside {} (--import-speech adds one)",
            location.display()
        );
        return;
    }
    let mut files = 0usize;
    let mut bytes = 0u64;
    for entry in &found {
        files = files.saturating_add(entry.files);
        bytes = bytes.saturating_add(entry.bytes);
        println!(
            "{} {}: {} file(s), {} ({}){}",
            entry.tag,
            crate::speech::name_of_tag(entry.tag),
            entry.files,
            crate::launcher::size_words(entry.bytes),
            entry.dir.display(),
            if entry.own {
                ""
            } else {
                " - not imported by the setup"
            }
        );
    }
    println!(
        "{} language(s): {} file(s), {}",
        found.len(),
        files,
        crate::launcher::size_words(bytes)
    );
}

/// `--remove-speech TAG`: delete what the setup's own import wrote, and nothing else. Without
/// `--yes` it refuses and names the folder and its size; a folder the setup did not write is
/// always refused.
pub fn remove_speech_languages(options: &Options) -> R<()> {
    let location = acting_location(options);
    for tag in &options.remove_speech {
        let Some(tag) = crate::speech::parse_tag(tag) else {
            return Err(
                sf_core::error::Error::new(sf_core::error::ErrorKind::Schema).context(format!(
                    "{tag}: not a speech language; the release ships {}",
                    crate::speech::TAGS.join(", ")
                )),
            );
        };
        let dir = crate::speech::overlay_dir(&location, tag);
        if !dir.is_dir() {
            return Err(
                sf_core::error::Error::new(sf_core::error::ErrorKind::Io).context(format!(
                    "no {} speech is imported ({} does not exist)",
                    crate::speech::name_of_tag(tag),
                    dir.display()
                )),
            );
        }
        if !crate::speech::is_own_import(&dir) {
            return Err(
                sf_core::error::Error::new(sf_core::error::ErrorKind::Schema).context(format!(
                    "{} is not an import of the setup (no {} with {:?} inside): nothing was \
                     removed - the folder is the player's own and stays as it is",
                    dir.display(),
                    crate::speech::RECORD,
                    crate::speech::RECORD_FORMAT
                )),
            );
        }
        let (files, bytes) = crate::speech::folder_size(&dir);
        if !options.yes {
            return Err(
                sf_core::error::Error::new(sf_core::error::ErrorKind::Schema).context(format!(
                    "removing the {} speech ({}) from {} needs --yes: it deletes {} file(s), {} \
                     (and leaves anything the import did not write)",
                    crate::speech::name_of_tag(tag),
                    tag,
                    dir.display(),
                    files,
                    crate::launcher::size_words(bytes)
                )),
            );
        }
        let removed = crate::speech::remove(&location, tag)?;
        println!(
            "removed {} {}: {} file(s), {} ({})",
            removed.tag,
            crate::speech::name_of_tag(removed.tag),
            removed.files,
            crate::launcher::size_words(removed.bytes),
            removed.dir.display()
        );
        for name in &removed.kept {
            println!("kept {name} (not the import's)");
        }
    }
    Ok(())
}

/// `--pack-info`: the `pack-info.json` of each HD pack of the install (read from its setup
/// manifest), to put beside the pack in its upload (docs/INSTALL.md).
pub fn print_pack_info(options: &Options) {
    let location = acting_location(options);
    let info = crate::packs::pack_info(&location);
    if info.is_empty() {
        eprintln!(
            "{}: no HD stage is recorded in the setup manifest",
            location.display()
        );
    }
    for (kind, json) in info {
        println!("== {}.{}", kind.folder(), crate::packs::STAMP_NAME);
        println!("{json}");
    }
}

/// `--pack-stamp PACK`: write `<PACK>.pack-info.json` beside a pack, so the owner can stamp a
/// pack before uploading it (owner 2026-12-05). The install manifest's record is used when the
/// install location has one for the pack's kind, else this setup's own converter tag.
pub fn write_pack_stamp(pack: &Path, options: &Options) -> Result<PathBuf, String> {
    let install = options
        .location
        .clone()
        .or_else(|| sf_install::default_location(sf_install::exe_dir().as_deref()))
        .map(|dir| launcher::home(&dir));
    crate::packs::write_stamp_beside(pack, install.as_deref().filter(|dir| dir.is_dir()))
}

/// `--pack-split PACK`: the pack as parts for the Workshop, in `workshop/` beside it.
pub fn split_pack(pack: &Path) -> Result<Vec<PathBuf>, String> {
    let out = pack
        .parent()
        .unwrap_or_else(|| Path::new("."))
        .join("workshop");
    crate::packs::split(pack, &out, crate::packs::PART_BYTES)
}

/// `--repair-hd RULE` / `--repair-hd-list A,B`: the HD pack's repair mode, and nothing else. The
/// work is `sfkit`'s `assets.repair` (the same library the command line has); this front resolves
/// the install and the original game, prints the report and records the stage.
pub fn repair_hd(options: &Options) -> R<()> {
    let setup = Setup::new(options);
    if setup.original.trim().is_empty() {
        return Err(
            sf_core::error::Error::new(sf_core::error::ErrorKind::Schema)
                .context("hd repair needs the original game (--original) for its shipped textures"),
        );
    }
    let root = setup.home();
    if root.as_os_str().is_empty() {
        return Err(
            sf_core::error::Error::new(sf_core::error::ErrorKind::Schema)
                .context("hd repair needs the install location (--location)"),
        );
    }
    let mut params = serde_json::json!({
        "gamedata": root.display().to_string(),
        "install": setup.original.trim(),
        "dry": options.dry_run,
        "allow_cpu_upscale": setup.sel.allow_cpu_upscale || options.plan.allow_cpu_upscale,
        "strict_upscale": options.plan.strict_upscale,
    });
    if let Some(obj) = params.as_object_mut() {
        if let Some(rule) = &options.repair_hd {
            obj.insert("rule".to_string(), serde_json::json!(rule));
        }
        if !options.repair_hd_list.is_empty() {
            obj.insert(
                "list".to_string(),
                serde_json::json!(options.repair_hd_list),
            );
        }
    }
    let ctx = sfkit::commands::Context::new_cli(&root);
    let report = sfkit::hdrepair::cmd_assets_repair(&ctx, &params)?;
    let number = |path: &str| {
        report
            .pointer(path)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };
    eprintln!(
        "hd repair{}: {} target(s), {} re-made, {} re-stamped, spilled texels {} -> {}",
        if options.dry_run { " (dry)" } else { "" },
        number("/targets"),
        number("/repaired"),
        number("/restamped"),
        number("/spilled_before"),
        number("/spilled_after"),
    );
    if let Some(pack) = report.get("pack").and_then(|p| p.as_object()) {
        eprintln!(
            "textures_hd.ofpak: {} entries, {} replaced, {} bytes",
            pack.get("entries").and_then(|v| v.as_u64()).unwrap_or(0),
            pack.get("replaced").and_then(|v| v.as_u64()).unwrap_or(0),
            pack.get("bytes").and_then(|v| v.as_u64()).unwrap_or(0),
        );
    }
    for item in report
        .get("items")
        .and_then(|v| v.as_array())
        .map(Vec::as_slice)
        .unwrap_or_default()
        .iter()
        .take(32)
    {
        let text = |key: &str| item.get(key).and_then(|v| v.as_str()).unwrap_or("");
        eprintln!(
            "  {}: {} -> {} ({})",
            text("stem"),
            item.get("spilled_before")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            item.get("spilled_after")
                .and_then(|v| v.as_u64())
                .unwrap_or(0),
            text("upscale"),
        );
    }
    let refused = number("/refused");
    if refused > 0 {
        eprintln!(
            "WARNING: {refused} output(s) kept a refusal: {}",
            report
                .get("refusals")
                .and_then(|v| v.as_array())
                .map(|list| list
                    .iter()
                    .filter_map(|v| v.as_str())
                    .collect::<Vec<_>>()
                    .join("; "))
                .unwrap_or_default()
        );
    }
    // The stage record names the whole (now recorded) HD folder, so a later setup run sees it as
    // the converter's own record and never plans a full upscale for it.
    if !options.dry_run {
        let served = crate::pack::outputs_served(&root, "textures_hd", &["ktx2"]);
        let mut manifest = crate::manifest::Manifest::load(&root);
        let settings = format!(
            "hd repair {} {}",
            options.repair_hd.as_deref().unwrap_or("list"),
            sf_assets::curated_textures::CONVERTER_TOOL
        );
        manifest.record(
            &root,
            "textures_hd",
            sf_assets::curated_textures::CONVERTER_TOOL,
            &settings,
            "textures_hd/manifest.json (the pack's per-output record)",
            served,
        );
        manifest.save(&root)?;
    }
    Ok(())
}

/// `--inspect-pack`: identify a mod pack and print what it holds.
pub fn inspect_pack(path: &Path) -> R<()> {
    let pack = modpack::identify(path)?;
    println!("pack: {}", pack.source.display());
    println!("format: {:?}", pack.format);
    println!("origin: {}", pack.origin.describe());
    println!("contents: {}", pack.contents.describe());
    // The top folders and extensions, so a reader sees the layout.
    let mut folders: std::collections::BTreeMap<String, usize> = Default::default();
    for entry in &pack.entries {
        let lower = entry.to_ascii_lowercase();
        let top = lower.split('/').next().unwrap_or("").to_string();
        let ext = lower
            .rsplit_once('.')
            .map(|(_, e)| e.to_string())
            .unwrap_or_default();
        *folders.entry(format!("{top}/ *.{ext}")).or_default() += 1;
    }
    for (key, count) in folders {
        println!("  {count:>7}  {key}");
    }
    for entry in pack.entries.iter().take(12) {
        println!("  e.g. {entry}");
    }
    Ok(())
}

/// `--run`: the installation without a window, progress on stderr, the outcome's exit code.
pub fn run_headless(options: &Options) -> R<()> {
    let mut setup = Setup::new(options);
    eprintln!("original game: {}", setup.original);
    eprintln!("install location: {}", setup.location);
    // The window learns which Workshop items are subscribed from the scan its first frames start;
    // a run from the command line waits for that same scan, so a Workshop choice saved in the
    // window is honoured here too (bounded: a machine without Steam answers at once).
    let scan_started = Instant::now();
    while !setup.extras.workshop_ready() && scan_started.elapsed().as_secs() < 600 {
        setup.poll();
        if !setup.extras.workshop_ready() {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    setup.start();
    if !setup.running() {
        return Err(
            sf_core::error::Error::new(sf_core::error::ErrorKind::Schema)
                .context(setup.status.clone()),
        );
    }
    let mut last = Instant::now();
    while setup.running() {
        setup.poll();
        for line in setup.log.drain(..) {
            eprintln!("{line}");
        }
        if last.elapsed().as_secs() >= 10 && setup.running() {
            last = Instant::now();
            let (fraction, left) = setup.overall();
            let running: Vec<String> = setup
                .stages
                .iter()
                .filter(|s| s.state == StageState::Running)
                .map(|s| format!("{} {:.0}%", s.id.key(), s.fraction * 100.0))
                .collect();
            eprintln!(
                "[overall {:.1}%, {} left] {}",
                fraction * 100.0,
                left.map_or_else(|| "?".to_string(), timing::words),
                running.join(", ")
            );
        }
        if setup.running() {
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }
    for line in setup.log.drain(..) {
        eprintln!("{line}");
    }
    for stage in &setup.stages {
        eprintln!(
            "stage {}: {:?} {} {}",
            stage.id.key(),
            stage.state,
            stage
                .seconds
                .map_or_else(String::new, |s| format!("{s:.1} s")),
            stage.line
        );
    }
    match &setup.outcome {
        Some(outcome) if outcome.failures.is_empty() => Ok(()),
        Some(outcome) => Err(sf_core::error::Error::new(sf_core::error::ErrorKind::Io)
            .context(outcome.summary.clone())),
        None => Ok(()),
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

    fn fixture() -> Setup {
        let options = Options {
            original: Some(PathBuf::from("C:/does/not/exist")),
            location: Some(std::env::temp_dir().join("openforce-setup-app-test")),
            no_settings: true,
            plan_flags: true,
            ..Options::default()
        };
        Setup::new(&options)
    }

    /// A short process the test can wait on (the game the Play button starts, stood in for).
    fn short_child() -> std::process::Child {
        #[cfg(windows)]
        let mut command = {
            let mut c = std::process::Command::new("cmd");
            c.args(["/C", "ping -n 2 127.0.0.1 >nul"]);
            c
        };
        #[cfg(not(windows))]
        let mut command = {
            let mut c = std::process::Command::new("sleep");
            c.arg("1");
            c
        };
        command.spawn().expect("a short child process starts")
    }

    /// The window repaints only while `busy()`: a running game keeps it awake, so the window
    /// notices the game closed without the mouse moving (the poll then clears it).
    #[test]
    fn a_running_game_keeps_the_window_awake_until_it_closes() {
        let mut setup = fixture();
        assert!(!setup.busy(), "nothing runs at the start");
        setup.launcher.playing = Some(short_child());
        assert!(setup.busy(), "a running game keeps the window drawing");
        // The gates read the launcher's own `busy()` (Install now, Close, the stage buttons): a
        // running game must not disable any of them, so that predicate stays false.
        assert!(!setup.launcher.busy(), "a running game gates no button");
        let started = std::time::Instant::now();
        loop {
            let exited = setup
                .launcher
                .playing
                .as_mut()
                .is_some_and(|c| matches!(c.try_wait(), Ok(Some(_))));
            if exited || started.elapsed() > std::time::Duration::from_secs(20) {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        setup.poll();
        assert!(
            setup.launcher.playing.is_none(),
            "the poll sees the game closed"
        );
        assert!(!setup.launcher.busy(), "no launcher worker runs");
        // The poll may start the browser's own workshop scan, which keeps the window awake for
        // its own reasons; what is left must be exactly that, not the game.
        assert_eq!(
            setup.busy(),
            setup.extras.busy(),
            "only the browser's own work is left"
        );
    }

    /// Every text one frame of the window draws, after a first frame that sizes the panels.
    fn drawn_text(setup: &mut Setup) -> String {
        fn walk(shape: &egui::Shape, out: &mut String) {
            match shape {
                egui::Shape::Text(text) => {
                    out.push_str(text.galley.text());
                    out.push('\n');
                }
                egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| walk(s, out)),
                _ => {}
            }
        }
        let ctx = crate::window::setup_context().unwrap();
        let mut out = String::new();
        for _ in 0..2 {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1100.0, 940.0),
                )),
                ..egui::RawInput::default()
            };
            let mut frame = ctx.run_pass(input, |ctx| setup.ui(ctx));
            out.clear();
            frame.shapes.iter().for_each(|s| walk(&s.shape, &mut out));
            frame.textures_delta.clear();
        }
        out
    }

    /// The owner withdrew the launcher's first screen (11-29): a ready install, which used to
    /// open on the big Play button, opens on the setup page, and Play is an ordinary button there.
    /// `--apply-now` opens the same page. The Game content rows are folded behind Change content
    /// (owner 2026-12-05), and Open folder is gone.
    #[test]
    fn a_ready_install_opens_on_the_setup_page_with_an_ordinary_play_button() {
        let dir =
            std::env::temp_dir().join(format!("openforce-setup-ready-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("textures")).unwrap();
        std::fs::write(dir.join(launcher::GAME), b"exe").unwrap();
        let mut manifest = crate::manifest::Manifest::default();
        manifest.stages.insert(
            "textures".to_string(),
            crate::manifest::StageRecord::default(),
        );
        manifest.save(&dir).unwrap();
        assert!(launcher::healthy(&dir));
        for apply_now in [false, true] {
            let mut setup = Setup::new(&Options {
                original: Some(PathBuf::from("C:/does/not/exist")),
                location: Some(dir.clone()),
                no_settings: true,
                apply_now,
                ..Options::default()
            });
            let text = drawn_text(&mut setup);
            let lines: Vec<&str> = text.lines().collect();
            for wanted in [
                "OpenForce setup",
                "Original game",
                "Install location",
                "Apply changes",
                "Change content...",
                "Play",
                "Close",
            ] {
                assert!(lines.contains(&wanted), "{wanted} is missing:\n{text}");
            }
            for gone in ["Play OpenForce", "or press Enter", "Open folder"] {
                assert!(!lines.contains(&gone), "{gone} is still drawn:\n{text}");
            }
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The redesigned first install (owner 2026-12-05): the Game content rows are the two
    /// choices per part, with the one "Get the pack" control; Voice languages, Mods and Advanced
    /// are folded; the primary button is Install.
    #[test]
    fn a_first_install_shows_the_two_choices_and_the_folded_sections() {
        let dir =
            std::env::temp_dir().join(format!("openforce-setup-first-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        // No install here: the folder does not exist, so the content rows are shown.
        let mut setup = Setup::new(&Options {
            original: Some(PathBuf::from("C:/does/not/exist")),
            location: Some(dir.clone()),
            no_settings: true,
            ..Options::default()
        });
        // The pack choice on the Textures row shows the one "Get the pack" control.
        setup.choose(Asset::Textures, Source::SevenZ);
        let text = drawn_text(&mut setup);
        let lines: Vec<&str> = text.lines().collect();
        for wanted in [
            "Game content",
            "Textures",
            "HD models",
            "Faces",
            "Videos",
            "Audio",
            "Ready-made pack (recommended)",
            "Build from my game files",
            "Get the pack",
            "Voice languages",
            "Mods",
            "Advanced",
            "Install",
        ] {
            assert!(lines.contains(&wanted), "{wanted} is missing:\n{text}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// What only the first screen showed is on the setup page: the pending update with the
    /// automatic setting, Install now when it is off, the changed stages and the last failure.
    #[test]
    fn a_pending_update_is_shown_on_the_setup_page() {
        let dir =
            std::env::temp_dir().join(format!("openforce-setup-pending-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        crate::update::set_automatic(&dir, false).unwrap();
        let pending = sf_install::PendingUpdate {
            tag: "v9.9.9".to_string(),
            size: 1024,
            checked_at: 1,
            error: "no network".to_string(),
            stages: vec![sf_install::StageAsset {
                name: "faces".to_string(),
                ..sf_install::StageAsset::default()
            }],
            ..sf_install::PendingUpdate::default()
        };
        sf_install::write_pending(&dir, &pending).unwrap();
        let mut setup = Setup::new(&Options {
            original: Some(PathBuf::from("C:/does/not/exist")),
            location: Some(dir.clone()),
            no_settings: true,
            ..Options::default()
        });
        let text = drawn_text(&mut setup);
        for wanted in [
            "OpenForce v9.9.9 is available",
            "Install program updates automatically after OpenForce quits",
            "Install now",
            "press Install to convert it",
            "The last attempt failed: no network",
            "OpenForce setup",
        ] {
            assert!(text.contains(wanted), "{wanted} is missing:\n{text}");
        }
        // No ready install in this folder: no Play button.
        assert!(!text.lines().any(|l| l == "Play"), "{text}");
        // The launcher's lines reach the status line once.
        setup.launcher.status = "OpenForce has closed".to_string();
        setup.say_launcher();
        assert_eq!(setup.status, "OpenForce has closed");
        setup.status = "ready".to_string();
        setup.say_launcher();
        assert_eq!(setup.status, "ready");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_missing_original_is_refused_with_its_own_words() {
        let mut setup = fixture();
        setup.start();
        assert!(!setup.running());
        assert!(setup.status.contains("is not a SpellForce Platinum folder"));
    }

    #[test]
    fn the_choices_make_the_plan() {
        let mut setup = fixture();
        setup.sel.upscale = Some(Upscale::X8Halved);
        setup.sel.set(Asset::Models, Source::SevenZ).unwrap();
        setup
            .sel
            .archive
            .insert(Asset::Models, "D:/packs/models.zip".to_string());
        setup.choose(Asset::Audio, Source::Copy);
        let plan = setup.plan();
        assert_eq!(plan.upscale, Some(Upscale::X8Halved));
        assert_eq!(plan.model_pack, Some(PathBuf::from("D:/packs/models.zip")));
        assert!(!plan.audio);
        assert_eq!(plan.music_pack, None);
        // A source the row cannot have is refused and said in the status line.
        setup.choose(Asset::Videos, Source::Workshop);
        assert_eq!(setup.sel.videos, Source::Convert);
        assert!(setup
            .status
            .contains("no Steam Workshop item carries videos"));
    }

    /// ASSETS-03-18: a downloaded Extreme figure pack joins the Models row without becoming its
    /// file, whether it comes alone or in one archive with the HD models.
    #[test]
    fn a_downloaded_extreme_pack_adds_to_the_models_row() {
        use crate::packs::{self, tests as pack_tests};
        let dir = pack_tests::scratch("app-extreme");
        let base = pack_tests::build_ofpak(&dir, packs::Kind::ModelsHd, &[]);
        let extreme = pack_tests::build_ofpak(&dir, packs::Kind::ModelsHdExtreme, &[]);
        let mut setup = fixture();
        setup.apply_request(Request::File(base.clone()));
        setup.refresh_packs();
        assert!(!setup.sel.figure_box(&setup.facts()).enabled);
        setup.apply_request(Request::File(extreme.clone()));
        setup.refresh_packs();
        assert_eq!(
            setup.sel.archive_of(Asset::Models),
            base.display().to_string()
        );
        assert_eq!(setup.sel.extreme_archive, extreme.display().to_string());
        let state = setup.sel.figure_box(&setup.facts());
        assert!(state.enabled && state.ticked);
        let placed: Vec<packs::Kind> = setup.plan().placed.iter().map(|p| p.kind).collect();
        assert!(placed.contains(&packs::Kind::ModelsHd));
        assert!(placed.contains(&packs::Kind::ModelsHdExtreme));
        // One archive with both.
        let both = pack_tests::seven_z(
            &dir,
            "both.7z",
            &[
                ("models_hd.ofpak", &std::fs::read(&base).unwrap()),
                ("models_hd_extreme.ofpak", &std::fs::read(&extreme).unwrap()),
            ],
        );
        let mut setup = fixture();
        setup.apply_request(Request::File(both));
        setup.refresh_packs();
        let placed: Vec<packs::Kind> = setup.plan().placed.iter().map(|p| p.kind).collect();
        assert!(placed.contains(&packs::Kind::ModelsHd));
        assert!(placed.contains(&packs::Kind::ModelsHdExtreme));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The owner's route (11-26): the packs were placed from `.7z` files and the archives were then
    /// deleted. The next run keeps the placed pack and says so, instead of refusing every run; a
    /// row with no placed pack behind it is still refused with the reason.
    #[test]
    fn a_run_keeps_the_pack_placed_from_a_deleted_archive() {
        use crate::packs::{self, tests as pack_tests, Outcome};
        let dir = pack_tests::scratch("app-kept");
        let bytes =
            std::fs::read(pack_tests::build_ofpak(&dir, packs::Kind::TexturesHd, &[])).unwrap();
        let archive = pack_tests::seven_z(&dir, "hd.7z", &[("textures_hd.ofpak", &bytes)]);
        let install = dir.join("install");
        let found = packs::scan(&archive).unwrap();
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let Outcome::Placed(placed) =
            packs::place(&found.packs[0], &install, &cancel, &|_, _| {}).unwrap()
        else {
            panic!("the pack was not placed")
        };
        let mut manifest = crate::manifest::Manifest::default();
        manifest.record(
            &install,
            packs::Kind::TexturesHd.stage_key(),
            &placed.tool,
            &placed.settings,
            &placed.sources,
            Vec::new(),
        );
        manifest.save(&install).unwrap();
        std::fs::remove_file(&archive).unwrap();

        let mut setup = fixture();
        setup.location = install.display().to_string();
        setup.sel.set(Asset::Textures, Source::SevenZ).unwrap();
        setup
            .sel
            .archive
            .insert(Asset::Textures, archive.display().to_string());
        setup.refresh_packs();
        assert!(setup.blockers().is_empty(), "{:?}", setup.blockers());
        let plan = setup.plan();
        assert!(!plan.textures && plan.placed.is_empty() && plan.hd_textures.is_none());
        let (words, _) = setup.archive_note(Asset::Textures);
        assert!(words.contains("kept as placed"), "{words}");

        // No placed pack in the folder: the same row is refused, with the reason.
        setup.location = dir.join("nothing").display().to_string();
        setup.refresh_packs();
        let blockers = setup.blockers();
        assert!(
            blockers.iter().any(|b| b.starts_with("Textures: ")),
            "{blockers:?}"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The speech import is its own run (SETUP-01-16): the button plans that stage alone, and a
    /// run whose language cannot be read is refused with the reason, never started empty.
    #[test]
    fn the_speech_import_is_its_own_run_and_needs_a_language() {
        let mut setup = fixture();
        assert!(setup.plan().stages().contains(&StageId::Resources));
        setup.start_speech();
        // No language could be read from the fixture's folder: nothing starts, and the reason
        // names the flag that sets one.
        assert!(!setup.running());
        assert!(
            setup.status.contains("speech-language"),
            "the refusal names the flag: {}",
            setup.status
        );
        assert!(setup.plan().stages().is_empty());
        // Picked, the run is the import alone: no copy, no conversions, no pack stage.
        setup.speech.pick = Some("ger");
        let plan = setup.plan();
        assert!(plan.speech_only);
        assert_eq!(plan.speech, Some("ger"));
        assert_eq!(plan.stages(), vec![StageId::Speech]);
        assert!(setup.blockers().is_empty());

        // A full install does not carry the speech stage: the picker configures the import only.
        setup.speech.run = false;
        let full = setup.plan();
        assert!(!full.speech_only);
        assert!(!full.stages().contains(&StageId::Speech));
        assert!(full.stages().starts_with(&[StageId::Install]));
    }

    /// A speech import can read another installation or a disc folder: the panel's detection,
    /// the language and the run's plan all follow the source, not the original game.
    #[test]
    fn a_speech_import_follows_its_own_source() {
        let source =
            std::env::temp_dir().join(format!("setup-speech-source-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&source);
        std::fs::create_dir_all(source.join("sound").join("speech")).unwrap();
        std::fs::write(
            source.join("sound").join("speech").join("langid.lua"),
            "LangId =\n{\n\tClientLanguage = 0,\n}\n",
        )
        .unwrap();
        let options = Options {
            original: Some(PathBuf::from("C:/does/not/exist")),
            location: Some(std::env::temp_dir().join("openforce-setup-app-source-test")),
            plan_flags: true,
            plan: Plan {
                speech_only: true,
                speech_source: Some(source.clone()),
                ..Plan::default()
            },
            ..Options::default()
        };
        let setup = Setup::new(&options);
        // The (missing) original says nothing; the source declares German.
        assert_eq!(setup.speech.language(), Some("ger"));
        assert!(
            setup.speech.describe().contains("ClientLanguage = 0"),
            "{}",
            setup.speech.describe()
        );
        let plan = setup.plan();
        assert_eq!(
            plan.speech,
            Some("ger"),
            "the source's own language is taken"
        );
        assert_eq!(plan.speech_source.as_deref(), Some(source.as_path()));
        assert_eq!(plan.stages(), vec![StageId::Speech]);
        assert!(setup.blockers().is_empty());

        // Back to this install: the source is empty and the plan names none.
        let mut setup = setup;
        setup.speech.source.clear();
        setup.speech.pick = Some("eng");
        assert_eq!(setup.plan().speech_source, None);

        let _ = std::fs::remove_dir_all(&source);
    }

    /// A Remove asks first (a second click confirms, Cancel leaves the folder), only the setup's
    /// own import can be removed, and the CLI's removal needs `--yes`.
    #[test]
    fn removing_an_imported_language_asks_first_and_keeps_foreign_folders() {
        let root =
            std::env::temp_dir().join(format!("setup-speech-confirm-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let own = root.join("languages").join("ger");
        std::fs::create_dir_all(own.join("sound").join("speech")).unwrap();
        // An install of the older layout: its files stand in the location itself.
        std::fs::write(root.join(sf_install::SETUP_RECORD), "{}").unwrap();
        std::fs::write(own.join("sound").join("speech").join("a.opus"), b"x").unwrap();
        std::fs::write(
            own.join("speech.json"),
            r#"{"format":"openforce.language.v1","language":"ger","outputs":["sound/speech/a.opus"]}"#,
        )
        .unwrap();
        // A folder the player prepared: speech, but no `speech.json`.
        let foreign = root.join("languages").join("pol");
        std::fs::create_dir_all(foreign.join("sound").join("speech")).unwrap();
        std::fs::write(foreign.join("sound").join("speech").join("a.opus"), b"x").unwrap();

        let options = Options {
            original: Some(PathBuf::from("C:/does/not/exist")),
            location: Some(root.clone()),
            no_settings: true,
            ..Options::default()
        };
        let mut setup = Setup::new(&options);
        setup.ask_remove_speech("ger");
        assert_eq!(setup.speech.confirm, Some("ger"));
        assert!(own.join("speech.json").is_file(), "asking deletes nothing");
        setup.cancel_remove_speech();
        assert_eq!(setup.speech.confirm, None);
        assert!(own.exists(), "cancel leaves the folder");
        setup.ask_remove_speech("ger");
        setup.confirm_remove_speech();
        assert_eq!(setup.speech.confirm, None);
        assert!(!own.exists(), "the confirm removed the setup's import");

        setup.ask_remove_speech("pol");
        setup.confirm_remove_speech();
        assert!(foreign.exists(), "a foreign folder is never removed");
        assert!(
            setup.status.contains("not an import of the setup"),
            "{}",
            setup.status
        );

        // The command line: the same refusal without `--yes`, the removal with it.
        let mut cli = Options {
            location: Some(root.clone()),
            remove_speech: vec!["pol".to_string()],
            ..Options::default()
        };
        let err = remove_speech_languages(&cli).unwrap_err().to_string();
        assert!(err.contains("not an import of the setup"), "{err}");
        cli.remove_speech = vec!["ger".to_string()];
        std::fs::create_dir_all(own.join("sound").join("speech")).unwrap();
        std::fs::write(own.join("sound").join("speech").join("a.opus"), b"x").unwrap();
        std::fs::write(
            own.join("speech.json"),
            r#"{"format":"openforce.language.v1","language":"ger","outputs":["sound/speech/a.opus"]}"#,
        )
        .unwrap();
        let err = remove_speech_languages(&cli).unwrap_err().to_string();
        assert!(err.contains("needs --yes"), "{err}");
        assert!(own.exists(), "without --yes nothing is removed");
        cli.yes = true;
        remove_speech_languages(&cli).unwrap();
        assert!(!own.exists(), "--yes removes the setup's import");

        let _ = std::fs::remove_dir_all(&root);
    }

    /// The command line's flags are the rows' choices (CLI mapping, window side).
    #[test]
    fn the_command_line_sets_the_rows() {
        let args: Vec<String> = [
            "--no-textures",
            "--no-upscale",
            "--no-videos",
            "--upscale",
            "4",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
        let mut options = Options::parse(&args).unwrap();
        options.original = Some(PathBuf::from("C:/does/not/exist"));
        options.location = Some(std::env::temp_dir().join("openforce-setup-app-test-cli"));
        options.no_settings = true;
        assert!(options.plan_flags);
        let setup = Setup::new(&options);
        assert_eq!(setup.sel.videos, Source::Copy);
        assert_eq!(
            setup.sel.textures,
            Source::Convert,
            "--upscale 4 converts again"
        );
        assert_eq!(setup.sel.upscale, Some(Upscale::X4));
        assert_eq!(setup.sel.models, Source::Convert);
    }

    /// The choices come back from `openforce-setup.json` the next time the window opens.
    #[test]
    fn the_choices_are_written_once_and_read_back() {
        let dir =
            std::env::temp_dir().join(format!("openforce-setup-choices-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let options = Options {
            original: Some(PathBuf::from("C:/does/not/exist")),
            location: Some(dir.clone()),
            no_settings: true,
            ..Options::default()
        };
        let mut setup = Setup::new(&options);
        setup.choose(Asset::Faces, Source::Copy);
        setup.sel.upscale = None;
        setup.poll();
        let home = dir.join(sf_install::GAME_FOLDER);
        let text = std::fs::read_to_string(home.join(crate::manifest::MANIFEST_NAME)).unwrap();
        assert!(text.contains("\"faces\": \"copy\""), "{text}");
        assert_eq!(setup.location, dir.display().to_string());
        let again = Setup::new(&options);
        assert_eq!(again.sel.faces, Source::Copy);
        assert_eq!(again.sel.upscale, None);
        // The manifest's own records survive a save of the choices.
        let mut manifest = crate::manifest::Manifest::load(&home);
        manifest.setup_version = "x".to_string();
        manifest.save(&home).unwrap();
        assert_eq!(Selection::load(&home).unwrap().faces, Source::Copy);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The CPU filter is the window's explicit flag (owner 2026-11-27): the checkbox sets it,
    /// the run's plan carries it, and it is saved with the other choices - never a silent
    /// fallback. `strict` stays a release-only command-line flag.
    #[test]
    fn the_cpu_filter_is_the_windows_explicit_flag_and_reaches_the_plan() {
        let dir = std::env::temp_dir().join(format!("openforce-setup-cpu-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let options = Options {
            original: Some(PathBuf::from("C:/does/not/exist")),
            location: Some(dir.clone()),
            no_settings: true,
            ..Options::default()
        };
        let mut setup = Setup::new(&options);
        assert!(!setup.sel.allow_cpu_upscale);
        setup.script_set("cpu=on");
        assert!(setup.sel.allow_cpu_upscale);
        let plan = setup.settings().plan;
        assert!(plan.allow_cpu_upscale);
        assert!(
            !plan.strict_upscale,
            "strict is a release flag, not the window"
        );
        setup.poll();
        let again = Setup::new(&options);
        assert!(
            again.sel.allow_cpu_upscale,
            "the checkbox survives a restart"
        );
        setup.script_set("cpu=off");
        assert!(!setup.sel.allow_cpu_upscale);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// MOD-WS-6: the pack in a Workshop item is read from Steam's folder, planned to be placed, and
    /// kept when the item is gone after the install.
    #[test]
    fn the_pack_in_a_workshop_item_is_placed_and_kept_after_unsubscribing() {
        use crate::packs::{self, tests as pack_tests, Outcome};
        use crate::steampacks::{Item, State};
        let dir = pack_tests::scratch("app-steam");
        let folder = dir.join("3862723144");
        std::fs::create_dir_all(&folder).unwrap();
        pack_tests::build_ofpak(&folder, packs::Kind::Faces, &[]);
        let item = |state| Item {
            id: "3862723144".to_string(),
            state,
        };
        let install = dir.join("install");
        let mut setup = fixture();
        setup.location = install.display().to_string();
        setup.sel.faces = Source::Workshop;
        let waiting = vec![item(State::Loading { seen: 0 })];
        setup.extras.pretend_steam(Asset::Faces, waiting);
        setup.refresh_packs();
        assert!(setup.blockers()[0].contains("Steam is loading it"));
        assert!(setup.extras.busy(), "the window goes on looking");

        let ready = State::Ready {
            dir: folder.clone(),
            version: "7".to_string(),
        };
        setup.extras.pretend_steam(Asset::Faces, vec![item(ready)]);
        setup.refresh_packs();
        assert!(setup.blockers().iter().all(|b| !b.starts_with("Faces")));
        let plan = setup.plan();
        // A run that failed: the row waits until Steam's folder was looked at again.
        assert!(!setup.extras.busy());
        setup.steam_again();
        setup.refresh_packs();
        assert!(setup.blockers()[0].contains("Steam is loading it"));
        assert!(setup.extras.busy());
        // One part of two is refused in words, and the row still waits for Steam.
        let half = dir.join("half");
        std::fs::create_dir_all(&half).unwrap();
        // Bytes that do not compress.
        let bytes = |mut word: u32| {
            std::iter::repeat_with(move || {
                word = word.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
                (word >> 24) as u8
            })
        };
        let extra: Vec<(String, Vec<u8>)> = [40_503u32, 48_271, 69_621, 16_807]
            .iter()
            .map(|seed| {
                (
                    format!("faces/x{seed}.bin"),
                    bytes(*seed).take(9000).collect(),
                )
            })
            .collect();
        let large = pack_tests::build_ofpak(&half, packs::Kind::Faces, &extra);
        let parts = packs::split(&large, &half.join("up"), 45_000).unwrap();
        assert!(parts.len() >= 2, "{parts:?}");
        let part = State::Ready {
            dir: parts[0].parent().unwrap().to_path_buf(),
            version: "8".to_string(),
        };
        setup.extras.pretend_steam(Asset::Faces, vec![item(part)]);
        setup.refresh_packs();
        assert!(setup.blockers()[0].contains("is missing"));
        assert!(setup.extras.busy());

        let pack = plan.placed.iter().find(|p| p.kind == packs::Kind::Faces);
        let cancel = std::sync::atomic::AtomicBool::new(false);
        let placed = packs::place(pack.unwrap(), &install, &cancel, &|_, _| {});
        let Ok(Outcome::Placed(placed)) = placed else {
            panic!("the pack was not placed")
        };
        let mut manifest = crate::manifest::Manifest::default();
        manifest.record(
            &install,
            packs::Kind::Faces.stage_key(),
            &placed.tool,
            &placed.settings,
            &placed.sources,
            Vec::new(),
        );
        manifest.save(&install).unwrap();

        std::fs::remove_dir_all(&folder).unwrap();
        let gone = vec![item(State::NotSubscribed)];
        setup.extras.pretend_steam(Asset::Faces, gone);
        setup.refresh_packs();
        let (words, _) = setup.steam_note(Asset::Faces);
        assert!(words.contains("kept as placed"), "{words}");
        assert!(setup.blockers().iter().all(|b| !b.starts_with("Faces")));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Install does not start while a Workshop part is missing, and says which.
    #[test]
    fn a_missing_workshop_part_stops_the_install_with_its_name() {
        let mut setup = fixture();
        setup.choose(Asset::Textures, Source::Workshop);
        setup.start();
        assert!(!setup.running());
        assert!(
            setup.status.contains(crate::sources::TEXTURES_PART1),
            "{}",
            setup.status
        );
        assert!(setup
            .log
            .iter()
            .any(|l| l.contains(crate::sources::TEXTURES_PART2)));
    }

    /// Import mods runs only what is queued; a single import joins the queue instead of running.
    #[test]
    fn imports_join_the_queue_and_import_mods_runs_it() {
        let mut setup = fixture();
        setup.start_queue();
        assert!(setup.status.contains("nothing in the import queue"));
        setup
            .extras
            .queue_add(PathBuf::from("D:/mods/a"), "a".to_string(), "a".to_string());
        assert_eq!(setup.extras.queue.pending(), 1);
        assert!(!setup.extras.converting(), "queued, not started");
        assert!(!setup.extras.queue.running());
        // A queued mod that cannot be read ends as failed, and the run is over.
        setup.start_queue();
        assert!(setup.extras.queue.running());
        setup.poll();
        assert!(!setup.extras.queue.running());
        assert!(matches!(
            setup.extras.queue.items()[0].state,
            crate::queue::ItemState::Failed(_)
        ));
    }

    #[test]
    fn the_stage_lines_follow_the_options_before_a_run() {
        let mut setup = fixture();
        setup.choose(Asset::Videos, Source::Copy);
        setup.poll();
        let ids: Vec<StageId> = setup.stages.iter().map(|s| s.id).collect();
        assert_eq!(
            ids,
            vec![
                StageId::Install,
                StageId::Mods,
                StageId::Resources,
                StageId::Textures,
                StageId::Models,
                StageId::Faces,
                StageId::Audio,
                StageId::Pack
            ]
        );
        let (fraction, left) = setup.overall();
        assert_eq!(fraction, 0.0);
        assert_eq!(left, None);
    }
    #[test]
    fn the_running_upscale_is_estimated_from_its_work_and_rate() {
        let mut setup = fixture();
        setup.run_plan = setup.plan();
        setup.stages = vec![StageUpdate {
            id: StageId::Textures,
            state: StageState::Running,
            fraction: 0.2,
            line: String::new(),
            seconds: None,
            work: Some(StageWork {
                work: timing::Work {
                    done_mpx: 200.0,
                    total_mpx: 1150.0,
                },
                textures: 4600,
                gpu: true,
                machine: "Real-ESRGAN on the GPU (x)".to_string(),
            }),
        }];
        let mut rate = timing::Rate::new(timing::upscale_prior(true, 2));
        // 10 Mpx in 50 s: 0.2 Mpx/s, five times the prior - the stage's own number wins.
        rate.observe(10.0, 50.0);
        assert!((rate.mpx_per_s() - 0.2).abs() < 1e-9);
        setup.upscale_rate = Some(UpscaleRate {
            machine: "Real-ESRGAN on the GPU (x)".to_string(),
            rate,
            seen_mpx: 200.0,
            seen_at: Instant::now(),
        });
        let stage = setup.stages.first().cloned().unwrap();
        let (seconds, left) = setup.stage_cost(&stage);
        let (_, encode) = setup.run_plan.upscale_parts();
        // 950 Mpx left at 0.2 Mpx/s, plus the encode that follows the generation.
        assert!((left.unwrap() - (4_750.0 + encode)).abs() < 1.0);
        // The bar's weight follows the same numbers: the whole work at the rate plus the encode.
        assert!((seconds - (5_750.0 + encode)).abs() < 1.0);
        // Before the stage measured anything the prior speaks, from the whole work.
        let mut fresh = fixture();
        fresh.run_plan = setup.run_plan.clone();
        fresh.stages = setup.stages.clone();
        fresh.upscale_rate = Some(UpscaleRate {
            machine: "Real-ESRGAN on the GPU (x)".to_string(),
            rate: timing::Rate::new(timing::upscale_prior(true, 2)),
            seen_mpx: 200.0,
            seen_at: Instant::now(),
        });
        let stage = fresh.stages.first().cloned().unwrap();
        let (seconds, left) = fresh.stage_cost(&stage);
        assert!((left.unwrap() - (950.0 / timing::GPU_MPX_PER_S + encode)).abs() < 1.0);
        assert!((seconds - (1150.0 / timing::GPU_MPX_PER_S + encode)).abs() < 1.0);
    }

    #[test]
    fn a_running_stage_that_counts_items_uses_its_measured_pace() {
        let mut setup = fixture();
        setup.stages = vec![StageUpdate {
            id: StageId::Faces,
            state: StageState::Running,
            fraction: 0.5,
            line: String::new(),
            seconds: None,
            work: None,
        }];
        // 10 % of the stage in a minute: the rest is five minutes at that pace.
        let mut pace = timing::Pace::new();
        pace.observe(0.10, 60.0);
        setup.paces.insert(
            StageId::Faces,
            StagePace {
                pace,
                fraction: 0.5,
                at: Instant::now(),
            },
        );
        let stage = setup.stages.first().cloned().unwrap();
        let (_, left) = setup.stage_cost(&stage);
        assert!((left.unwrap() - 300.0).abs() < 1.0);
    }

    #[test]
    fn the_upscale_plan_and_its_first_rate_reach_the_log() {
        let mut setup = fixture();
        setup.run_plan = setup.plan();
        let report = |done_mpx: f64| StageWork {
            work: timing::Work {
                done_mpx,
                total_mpx: 1150.0,
            },
            textures: 4623,
            gpu: true,
            machine: "Real-ESRGAN on the GPU (x)".to_string(),
        };
        setup.stages = vec![StageUpdate {
            id: StageId::Textures,
            state: StageState::Running,
            fraction: 0.0,
            line: String::new(),
            seconds: None,
            work: Some(report(0.0)),
        }];
        setup.measure_rates();
        // The plan: how much there is, and on what.
        assert!(
            setup
                .log
                .iter()
                .any(|l| l.contains("4623 HD sources") && l.contains("input Mpx")),
            "{:?}",
            setup.log
        );
        assert!(!setup.rate_logged, "no interval was measured yet");
        // Two minutes later 10 Mpx are done: the first measured rate reaches the log.
        if let Some(stage) = setup.stages.first_mut() {
            stage.work = Some(report(10.0));
        }
        if let Some(seen) = setup.upscale_rate.as_mut() {
            seen.seen_at -= std::time::Duration::from_secs(120);
        }
        setup.measure_rates();
        assert!(setup.rate_logged);
        let line = setup
            .log
            .iter()
            .find(|l| l.contains("Mpx/s measured"))
            .cloned()
            .unwrap_or_default();
        assert!(line.contains("0.083"), "{line}");
        assert!(line.contains("of the upscale left"), "{line}");
    }

    #[test]
    fn the_log_is_bounded() {
        let mut setup = fixture();
        for i in 0..1000 {
            setup.note(format!("line {i}"));
        }
        assert_eq!(setup.log.len(), 500);
        assert_eq!(setup.log.last().map(String::as_str), Some("line 999"));
    }
}
