// SPDX-License-Identifier: GPL-3.0-or-later
//! The Cinematics section: a map's cutscenes as a timeline (`docs/EDITOR-PLAN.md` §4.8, M-E6).
//!
//! The panel has three columns. Left: the cutscene scripts the install carries (every
//! `script/p<platform>/*Cutscene*.lua` that holds a `CreateCutScene` table) and the scenes of the
//! chosen file. Middle: one row per track with its actions at their times (the model of
//! [`super::model`]), a ruler in seconds and a zoom. Right: the selected action, its parameters
//! as the script writes them, the line's text in the game's language, its speech file, and the
//! three edits of [`super::edit`].
//!
//! Above the columns is the **scene view** ([`super::player`]): the cutscene's map drawn from the
//! camera program running at the playhead, the cast at their cells and the line as a subtitle,
//! with a transport (play/pause, the scrubber, the steps, the speed), a free-fly camera and
//! "add camera point here". The timeline's ruler band scrubs the same playhead and draws it.
//!
//! Wiring for the shell: one call - [`show`] - plus [`CinematicState::new`].
//! [`CinematicState::set_mod_dir`] is called when the section is entered (as the campaign and
//! table editors get theirs), and [`open_from_install`] is the open-from-install entry point a
//! script step uses.
//!
//! Scripted steps (the `cinematic:` step): `INSTALL` or `install=PATH`, `open=P/NAME`, `scene=N`,
//! `select=camera|text|actor|effect|sound|event`, `flight=N`, `point=N`, and the player's own
//! `time=S`, `play`, `pause`, `speed=X`, `map=PATH|PLATFORM`, `fly`, `eye=X,Y,Z`,
//! `look=YAW_DEGREES,PITCH_DEGREES`, `cutscene`, `addpoint`.
//!
//! The panel only reads a script until a "Write" button is pressed; a write goes through
//! [`super::edit`] into the mod's copy (`docs/MODS.md` §4) and reloads the panel from that copy.
//! Nothing here runs Lua.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use egui::RichText;

use super::audio;
use super::edit::{self, CinematicEdit};
use super::model::{self, Timeline, TrackKind};
use super::parse::{self, Cutscene, Flight, Program, ScriptFile, Value};
use super::player::{self, PlayerState, SceneInput};
use super::spline;
use crate::campaign::data::CampaignData;
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, BadgeTone, ListRow};

mod author;

const ROW: f32 = 24.0;
const LABEL_W: f32 = 132.0;
const ERROR: egui::Color32 = crate::ui::style::EMBER_FORGE.error;
const OK: egui::Color32 = crate::ui::style::EMBER_FORGE.ok;
const WEAK: egui::Color32 = crate::ui::style::EMBER_FORGE.mute;
/// The spline path's line, its points, the selected point, and a look-at's line.
const PATH: egui::Color32 = crate::ui::style::EMBER_FORGE.blue;
const POINT: egui::Color32 = crate::ui::style::EMBER_FORGE.text;
const SELECTED: egui::Color32 = crate::ui::style::EMBER_FORGE.accent;
const LOOK_LINE: egui::Color32 = crate::ui::style::EMBER_FORGE.mute;

/// The Cinematics section's state.
/// The cutscenes load's result (EDAUD-46): the section's state as the read started (the open
/// cutscene and whether an authoring edit can be undone — what a read would replace; EDAUD-46
/// review), the scripts' root, the discovered files, and the text-table read.
pub type CutsceneLoad = (
    (Option<(u32, String)>, bool),
    PathBuf,
    Vec<ScriptFile>,
    Result<CampaignData, String>,
);

pub struct CinematicState {
    /// The install folder the form shows.
    install: String,
    /// The project's mod folder the edits are written into.
    mod_dir: String,
    /// The folder the platform scripts are read from (`parse::lua_root`).
    lua_root: PathBuf,
    /// The database, for the text table and the language list (`campaign::data`); `None` when it
    /// could not be read - the panel then shows the scripts' own fallback texts.
    data: Option<CampaignData>,
    data_error: Option<String>,
    /// The cutscene scripts of the install.
    files: Vec<ScriptFile>,
    filter: String,
    /// A Find command asked to focus the cutscene filter (EDAUD-29).
    focus_search: bool,
    /// The open script: platform and file name.
    open: Option<(u32, String)>,
    /// The open script's bytes as read from the install (or the mod's copy) and its cutscenes.
    source: Option<Vec<u8>>,
    /// The lazy speech lookup of the install and the mod folder (the mod, the loose files, the
    /// install's base mount and the converted audio): the panel asks it which of a line's
    /// candidates exist without opening the mount once per candidate.
    speech: std::cell::RefCell<Option<(String, audio::Source)>>,
    cutscenes: Vec<Cutscene>,
    programs: BTreeMap<String, Program>,
    /// The selected cutscene of the open script.
    scene: usize,
    timeline: Option<Timeline>,
    /// The selected action: track and item index in the timeline.
    selection: Option<(usize, usize)>,
    /// The selection the edit forms were filled from.
    form_for: Option<(usize, usize)>,
    time_form: String,
    tag_form: String,
    text_form: String,
    file_form: String,
    until_form: String,
    /// The camera flight the form edits.
    flight: usize,
    /// The splines the panel has read, by the reference a flight states.
    splines: BTreeMap<String, SplineEntry>,
    /// The point of the shown spline that the editor edits.
    spline_point: Option<usize>,
    point_x: String,
    point_y: String,
    point_z: String,
    point_time: String,
    look_x: String,
    look_y: String,
    look_z: String,
    look_set: bool,
    /// The cursor section's form: the movement's own length, the correction and the ease, each
    /// written only while its box is ticked (`spline::Edit::Cursor`).
    cursor_length_set: bool,
    cursor_length: String,
    cursor_correction_set: bool,
    cursor_correction: String,
    cursor_slowdown_set: bool,
    cursor_slowdown: String,
    /// The spline the cursor form was filled from.
    cursor_for: Option<String>,
    language: u8,
    /// The language the header's picker chose this frame: the one setting takes it (B8).
    language_request: Option<u8>,
    /// Pixels per second; 0 means "fit the width".
    zoom: f32,
    notice: Option<(bool, String)>,
    autoload: bool,
    /// The cutscenes load running off the UI thread (EDAUD-46).
    load_job: Option<crate::background::Job<CutsceneLoad>>,
    /// The scene view: the map, the transport and the camera objects (`docs/EDITOR-PLAN.md`
    /// M-E6's video player).
    pub player: PlayerState,
    /// Authoring: history, selection, palette, drag.
    author: author::AuthorState,
    /// How many times a new cutscene has begun in this state: the shell forgets the project
    /// History's Cutscenes steps when it changes (a creation clears the authoring stacks).
    creation: u64,
}

/// A spline the panel has read: the file, its points, or why it could not be read.
#[derive(Clone, Debug)]
struct SplineEntry {
    /// The file it was read from (the mod's copy first, then the install's).
    path: Option<PathBuf>,
    spline: Option<spline::Spline>,
    error: Option<String>,
}

impl Default for CinematicState {
    fn default() -> Self {
        Self::new()
    }
}

impl CinematicState {
    /// The speech file the user asked to hear this frame (a Listen button), taken once: the
    /// shell plays it through the media window's voice.
    pub fn take_listen(&mut self) -> Option<String> {
        self.author.listen.take()
    }

    /// Nothing loaded; the install field starts from `SPELLFORCE_INSTALL` and the mod folder from
    /// the environment the shell sets (`set_mod_dir` overwrites it).
    pub fn new() -> CinematicState {
        CinematicState {
            install: std::env::var("SPELLFORCE_INSTALL").unwrap_or_default(),
            mod_dir: String::new(),
            lua_root: PathBuf::new(),
            data: None,
            data_error: None,
            files: Vec::new(),
            filter: String::new(),
            focus_search: false,
            load_job: None,
            open: None,
            source: None,
            speech: std::cell::RefCell::new(None),
            cutscenes: Vec::new(),
            programs: BTreeMap::new(),
            scene: 0,
            timeline: None,
            selection: None,
            form_for: None,
            time_form: String::new(),
            tag_form: String::new(),
            text_form: String::new(),
            file_form: String::new(),
            until_form: String::new(),
            flight: 0,
            splines: BTreeMap::new(),
            spline_point: None,
            point_x: String::new(),
            point_y: String::new(),
            point_z: String::new(),
            point_time: String::new(),
            look_x: String::new(),
            look_y: String::new(),
            look_z: String::new(),
            look_set: false,
            cursor_length_set: false,
            cursor_length: String::new(),
            cursor_correction_set: false,
            cursor_correction: String::new(),
            cursor_slowdown_set: false,
            cursor_slowdown: String::new(),
            cursor_for: None,
            language: 1,
            language_request: None,
            zoom: 0.0,
            notice: None,
            autoload: false,
            player: PlayerState::new(),
            author: author::AuthorState::default(),
            creation: 0,
        }
    }

    /// The install the scripts are read from, as typed (the `cutscene:` step reuses it).
    pub fn install(&self) -> &str {
        &self.install
    }

    /// The cutscene scripts the install lists, as the tree offers them.
    pub fn cutscene_files(&self) -> &[parse::ScriptFile] {
        &self.files
    }

    /// EDAUD-29: the Find command focuses the cutscene filter.
    pub fn request_find(&mut self) {
        self.focus_search = true;
    }

    /// Whether the timeline has a block selected (the Delete command can act).
    pub fn has_selected_block(&self) -> bool {
        !self.selected_slots().is_empty()
    }

    /// The free-fly camera's eye (a scenario probe that the camera keys did not move it).
    pub fn free_fly_eye(&self) -> [f32; 3] {
        self.player.free_fly_eye()
    }

    /// The cutscene filter text (a scenario probe that typing reached its field).
    pub fn filter_text(&self) -> &str {
        &self.filter
    }

    /// The mod folder the edits are written into.
    pub fn set_mod_dir(&mut self, dir: Option<&Path>) {
        let text = dir.map(|dir| dir.display().to_string()).unwrap_or_default();
        if self.mod_dir == text {
            return;
        }
        self.mod_dir = text;
        // The section follows the project: a different mod folder may hold another copy of the
        // open script (or none), so it is read again from there, keeping the selected scene.
        if !self.files.is_empty() {
            let scene = self.scene;
            match self.reload() {
                Ok(()) if scene < self.cutscenes.len() => {
                    self.scene = scene;
                    self.rebuild();
                }
                Ok(()) => {}
                Err(error) => self.notice = Some((true, error)),
            }
        }
    }

    /// The game folder the editor reads (Settings: Project, Game folder).
    pub fn set_install(&mut self, dir: &Path) {
        let text = dir.display().to_string();
        if self.install == text {
            return;
        }
        self.install = text;
        // The section reads the project's game folder: a changed one is read again, so no folder
        // control of its own is needed (UX-21).
        if self.autoload || !self.files.is_empty() {
            self.load(dir);
        }
    }

    /// How many new cutscenes this state has created; the shell forgets the History's Cutscenes
    /// steps when the number moves (a creation clears the authoring stacks).
    pub fn creation_serial(&self) -> u64 {
        self.creation
    }

    /// The display language the header's picker shows.
    pub fn language(&self) -> u8 {
        self.language
    }

    /// Show `language`: the one setting pushes its value in (B8), and a load keeps it.
    pub fn set_language(&mut self, language: u8) {
        self.language = language;
    }

    /// The header's picker chose `language`: show it now and leave it for the one setting (B8).
    pub fn choose_language(&mut self, language: u8) {
        self.language = language;
        self.language_request = Some(language);
    }

    /// The language the picker chose this frame, once.
    pub fn take_language_request(&mut self) -> Option<u8> {
        self.language_request.take()
    }

    /// Read the install: the cutscene scripts of every platform, and the text table for the
    /// lines' text (a database that cannot be read is a note, not a failure: the scripts' own
    /// `String` stands in). The reads run off the UI thread (EDAUD-46).
    pub fn load(&mut self, install: &Path) {
        self.install = install.display().to_string();
        let folder = install.to_path_buf();
        let mod_dir = self.mod_path();
        let before = (self.open.clone(), self.can_undo());
        self.load_job = Some(crate::background::Job::start(
            "Loading the cutscenes",
            move |report| {
                report.step("reading GameData.cff");
                let data = CampaignData::load(&folder, mod_dir.as_deref());
                report.step("listing the cutscene scripts");
                let lua_root = parse::lua_root(&folder);
                let files = parse::discover(&lua_root);
                (before, lua_root, files, data)
            },
        ));
    }

    /// Apply the cutscenes load's result when its thread has ended (EDAUD-46). A thread that
    /// never started or died without a result clears the job and says so, and a result whose
    /// section was edited while it read is refused (EDAUD-46 review): the read would replace
    /// the open cutscene and its authoring.
    pub fn follow_load(&mut self) {
        let Some(job) = self.load_job.as_mut() else {
            return;
        };
        match job.poll() {
            crate::background::Polled::Running => {}
            crate::background::Polled::Failed(failure) => {
                self.load_job = None;
                self.notice = Some((
                    true,
                    format!("the cutscene read failed: {}", failure.describe()),
                ));
            }
            crate::background::Polled::Done((before, lua_root, files, data)) => {
                self.load_job = None;
                if self.edited_while_reading(&before) {
                    self.notice = Some((
                        true,
                        "the cutscene read is refused: the section was edited while it read; \
                         load again to take the folder's scripts"
                            .to_string(),
                    ));
                } else {
                    self.apply_load(lua_root, files, data);
                }
            }
        }
    }

    /// Wait for the load's thread and apply its result: the shell's scripted `cutscene:` (or
    /// `cinematic:`) load uses this, so the run's next steps see the scripts (EDAUD-46). The
    /// same refusal guards it (EDAUD-46 review).
    pub fn follow_load_blocking(&mut self) {
        let Some(job) = self.load_job.take() else {
            return;
        };
        if let Some((before, lua_root, files, data)) = job.finish() {
            if self.edited_while_reading(&before) {
                self.notice = Some((
                    true,
                    "the cutscene read is refused: the section was edited while it read; \
                     load again to take the folder's scripts"
                        .to_string(),
                ));
            } else {
                self.apply_load(lua_root, files, data);
            }
        }
    }

    /// Whether the section's state moved while a load read: the open cutscene or the
    /// authoring's undoability changed (EDAUD-46 review).
    fn edited_while_reading(&self, before: &(Option<(u32, String)>, bool)) -> bool {
        before.0 != self.open || before.1 != self.can_undo()
    }

    pub fn cancel_load(&mut self) {
        if let Some(job) = self.load_job.as_mut() {
            job.cancel();
        }
        self.load_job = None;
    }

    /// The load the status bar names, with its progress (EDAUD-46).
    pub fn load_job(&self) -> Option<&crate::background::Job<CutsceneLoad>> {
        self.load_job.as_ref()
    }

    fn apply_load(
        &mut self,
        lua_root: PathBuf,
        files: Vec<ScriptFile>,
        data: Result<CampaignData, String>,
    ) {
        self.lua_root = lua_root;
        self.files = files;
        self.data = None;
        self.data_error = None;
        match data {
            Ok(data) => {
                // One language setting (B8): a load keeps the language the editor shows.
                self.data = Some(data);
            }
            Err(error) => self.data_error = Some(error),
        }
        self.notice = Some((
            false,
            format!(
                "{} cutscene script{} under {}",
                self.files.len(),
                crate::ui::widgets::plural_suffix(self.files.len()),
                self.lua_root.display()
            ),
        ));
        let first = self
            .files
            .first()
            .map(|file| (file.platform, file.name.clone()));
        if let Some((platform, name)) = first {
            if let Err(error) = self.open_script(platform, &name) {
                self.notice = Some((true, error));
            }
        }
    }

    /// Open one platform script: `script/p<platform>/<name>`.
    pub fn open_script(&mut self, platform: u32, name: &str) -> Result<(), String> {
        if self.lua_root.as_os_str().is_empty() {
            return Err("no install is loaded".to_string());
        }
        let path = self.read_path(platform, name);
        let bytes = crate::staged::read(&path)
            .ok_or_else(|| format!("{}: cannot be read", path.display()))?;
        let cutscenes = parse::cutscenes(&bytes);
        if cutscenes.is_empty() {
            return Err(format!("{} holds no CreateCutScene table", path.display()));
        }
        self.open = Some((platform, name.to_string()));
        self.source = Some(bytes);
        self.cutscenes = cutscenes;
        self.programs = self
            .source
            .as_deref()
            .map(parse::programs)
            .unwrap_or_default();
        self.scene = 0;
        self.selection = None;
        self.form_for = None;
        self.rebuild();
        Ok(())
    }

    /// Select one cutscene of the open script.
    pub fn select_scene(&mut self, index: usize) {
        if index < self.cutscenes.len() {
            self.scene = index;
            self.selection = None;
            self.form_for = None;
            self.rebuild();
        }
    }

    /// The timeline of the selected cutscene.
    pub fn timeline(&self) -> Option<&Timeline> {
        self.timeline.as_ref()
    }

    /// The selected cutscene.
    pub fn scene(&self) -> Option<&Cutscene> {
        self.cutscenes.get(self.scene)
    }

    /// Whether an edit can be written (a mod folder and an open script).
    pub fn can_write(&self) -> bool {
        !self.mod_dir.trim().is_empty() && self.open.is_some()
    }

    /// Put a message in the panel's notice line (a scripted step that failed).
    pub fn note_error(&mut self, message: String) {
        self.notice = Some((true, message));
    }

    /// Write one edit into the mod's copy and reload the panel from that copy.
    pub fn apply(&mut self, edit: &CinematicEdit) -> Result<(), String> {
        let Some((platform, name)) = self.open.clone() else {
            return Err("no cutscene script is open".to_string());
        };
        let mod_dir = self.mod_path().ok_or_else(|| {
            "the project has no mod folder; a cutscene edit needs one to write into".to_string()
        })?;
        let written = edit::write(&self.lua_root, &mod_dir, platform, &name, edit)?;
        let selection = self.selection.and_then(|(track, item)| {
            self.timeline.as_ref().and_then(|timeline| {
                let row = timeline.tracks.get(track)?;
                let entry = row.items.get(item)?;
                Some((entry.step, entry.action))
            })
        });
        let scene = self.scene;
        self.open_script(platform, &name)?;
        // Stay on the cutscene that was being edited: `open_script` selects the file's first.
        if scene < self.cutscenes.len() {
            self.scene = scene;
            self.rebuild();
        }
        if let Some((step, action)) = selection {
            self.selection = self
                .timeline
                .as_ref()
                .and_then(|timeline| timeline.find(step, action));
        }
        self.notice = Some((
            false,
            format!(
                "wrote {} ({}, {} cutscene{} read back)",
                written.file.display(),
                edit.summary(),
                written.cutscenes,
                crate::ui::widgets::plural_suffix(written.cutscenes)
            ),
        ));
        Ok(())
    }

    /// Duplicate the selected cutscene (the Duplicate command, EDAUD-18): a copy of its whole
    /// table under the name `<name>Copy`, written into the mod's copy of the script.
    pub fn duplicate_scene(&mut self) -> Result<(), String> {
        let name = format!("{}Copy", self.scene().map_or("", |scene| &scene.name));
        if name.is_empty() || name == "Copy" {
            return Err("no cutscene is selected".to_string());
        }
        let cutscene = self.scene;
        self.apply(&CinematicEdit::SceneCopy { cutscene, name })
            .map(|_| ())
    }

    /// Re-read the open script from wherever it is now (the mod's copy after a write).
    fn reload(&mut self) -> Result<(), String> {
        let Some((platform, name)) = self.open.clone() else {
            return Ok(());
        };
        self.open_script(platform, &name)
    }

    /// Read the spline a flight names, once per file (the panel redraws every frame).
    ///
    /// The mod's copy comes first (it shadows the install's on the next load, `docs/MODS.md` §4),
    /// then the install's or the unpacked corpus's, resolved case-insensitively.
    fn ensure_spline(&mut self, reference: &str) {
        if self.splines.contains_key(reference) {
            return;
        }
        let mod_path = self.mod_path();
        let path = mod_path
            .as_deref()
            .and_then(|dir| spline::resolve(dir, reference))
            .or_else(|| spline::resolve(&self.lua_root, reference));
        let entry = match path {
            Some(path) => match crate::staged::read(&path) {
                Some(bytes) => match spline::parse(&bytes) {
                    Ok(spline) => SplineEntry {
                        path: Some(path),
                        spline: Some(spline),
                        error: None,
                    },
                    Err(error) => SplineEntry {
                        path: Some(path),
                        spline: None,
                        error: Some(error.to_string()),
                    },
                },
                None => SplineEntry {
                    path: Some(path.clone()),
                    spline: None,
                    error: Some(format!("{}: cannot be read", path.display())),
                },
            },
            None => SplineEntry {
                path: None,
                spline: None,
                error: Some(format!(
                    "`{reference}` is in neither the mod nor {}",
                    if self.lua_root.as_os_str().is_empty() {
                        "an install".to_string()
                    } else {
                        self.lua_root.display().to_string()
                    }
                )),
            },
        };
        self.splines.insert(reference.to_string(), entry);
    }

    /// The spline a flight names, read on first use.
    fn spline_of(&mut self, reference: &str) -> Option<SplineEntry> {
        self.ensure_spline(reference);
        self.splines.get(reference).cloned()
    }

    /// The file the selected camera action's flight names, when a flight is selected.
    fn current_flight_file(&self) -> Option<String> {
        let detail = detail_of(self)?;
        let camera = detail.camera?;
        if camera.flights.is_empty() {
            return None;
        }
        let flight = self.flight.min(camera.flights.len().saturating_sub(1));
        camera.flights.get(flight).map(|flight| flight.file.clone())
    }

    /// Fill the point form from the spline's point `index`.
    fn fill_point_form(&mut self, reference: &str, index: usize) {
        let Some(entry) = self.splines.get(reference) else {
            return;
        };
        let Some(spline) = &entry.spline else {
            return;
        };
        let Some(point) = spline.points.get(index) else {
            return;
        };
        if let Some(position) = point.position {
            self.point_x = format!("{:.3}", position[0]);
            self.point_y = format!("{:.3}", position[1]);
            self.point_z = format!("{:.3}", position[2]);
        }
        self.point_time = point
            .time
            .map(|time| format!("{time:.3}"))
            .unwrap_or_default();
        match point.look {
            Some(spline::Look::Position(look)) => {
                self.look_set = true;
                self.look_x = format!("{:.3}", look[0]);
                self.look_y = format!("{:.3}", look[1]);
                self.look_z = format!("{:.3}", look[2]);
            }
            _ => {
                self.look_set = false;
                self.look_x.clear();
                self.look_y.clear();
                self.look_z.clear();
            }
        }
        self.spline_point = Some(index);
    }

    /// Fill the cursor form from the spline: a call the file carries is ticked with its value, a
    /// call it lacks is unticked (writing it would add the call).
    fn fill_cursor_form(&mut self, reference: &str, spline: &spline::Spline) {
        self.cursor_length_set = spline.movement_length.is_some();
        self.cursor_length = spline
            .movement_length
            .map(|value| format!("{value:.3}"))
            .unwrap_or_default();
        self.cursor_correction_set = spline.correction.is_some();
        self.cursor_correction = spline
            .correction
            .map(|value| format!("{value:.3}"))
            .unwrap_or_default();
        self.cursor_slowdown_set = spline.slowdown.is_some();
        self.cursor_slowdown = spline
            .slowdown
            .map(|value| format!("{value:.3}"))
            .unwrap_or_default();
        self.cursor_for = Some(reference.to_string());
    }

    /// Write one spline edit into the mod's copy of the file and read it back.
    fn apply_spline(&mut self, reference: &str, edit: &spline::Edit) -> bool {
        let Some(mod_dir) = self.mod_path() else {
            self.notice = Some((
                true,
                "the project has no mod folder; a spline edit needs one to write into".to_string(),
            ));
            return false;
        };
        match spline::write(&self.lua_root, &mod_dir, reference, edit) {
            Ok(written) => {
                self.splines.remove(reference);
                self.notice = Some((
                    false,
                    format!(
                        "wrote {} ({}, {} point{} read back)",
                        written.file.display(),
                        edit.summary(),
                        written.points,
                        crate::ui::widgets::plural_suffix(written.points)
                    ),
                ));
                true
            }
            Err(error) => {
                self.notice = Some((true, error));
                false
            }
        }
    }

    /// The player's scene input: the selected cutscene as the scene view plays it.
    ///
    /// The camera programs are the steps' `ExecuteCameraScript` names resolved to their text (the
    /// program's own window is its last flight's end), the lines are the `CutSceneSay`s with the
    /// text table's row behind their tag, and the moves are the `Goto`/`TeleportAvatar` cells at
    /// their step's time.
    pub fn scene_input(&self) -> SceneInput {
        let mut input = SceneInput {
            install: self.install.trim().to_string(),
            lua_root: self.lua_root.clone(),
            mod_dir: self.mod_path(),
            platform: self.open.as_ref().map(|(platform, _)| *platform),
            map_path: self.player.map_path().map(Path::to_path_buf),
            language: self.language,
            ..SceneInput::default()
        };
        let Some(timeline) = &self.timeline else {
            return input;
        };
        input.name = timeline.name.clone();
        input.seconds = timeline.seconds;
        let Some(scene) = self.cutscenes.get(self.scene) else {
            return input;
        };
        for step in &scene.steps {
            let start = f64::from(step.key) / 10.0;
            for item in &step.items {
                let name = item.name.to_ascii_lowercase();
                if name == "executecamerascript" {
                    let Some(program) = item.word("Script") else {
                        continue;
                    };
                    let Some(site) = self.programs.get(program) else {
                        continue;
                    };
                    input.cues.push(player::Cue {
                        start,
                        name: program.to_string(),
                        text: site.text.clone(),
                        window: site.duration(),
                    });
                } else if name == "cutscenesay" {
                    let tag = item.text("Tag").unwrap_or("");
                    let fallback = item.text("String").unwrap_or("");
                    let text = match &self.data {
                        Some(data) if !tag.is_empty() => {
                            data.tag_text(tag, self.language, fallback)
                        }
                        _ => fallback.to_string(),
                    };
                    if text.trim().is_empty() {
                        continue;
                    }
                    let speaker = item
                        .number("NpcId")
                        .map(|npc| npc.max(0.0) as u32)
                        .unwrap_or(0);
                    input.lines.push(player::Line {
                        start,
                        speaker,
                        text,
                        speech: self.speech_path(speaker, tag),
                        tag: tag.to_string(),
                        audio_seconds: None,
                    });
                } else if name == "talkanimplay" || name == "talkanimstop" {
                    // The actor's talking movie: `CGdsFigureSetTalkingFlag` (CUTSCENE-01-21).
                    input.animations.push(player::Anim {
                        at: start,
                        npc: item
                            .number("NpcId")
                            .map(|npc| npc.max(0.0) as u32)
                            .unwrap_or(0),
                        talking: name == "talkanimplay",
                    });
                } else if name == "goto" {
                    let (Some(x), Some(y)) = (item.number("X"), item.number("Y")) else {
                        continue;
                    };
                    input.moves.push(player::Move {
                        at: start,
                        npc: item
                            .number("NpcId")
                            .map(|npc| npc.max(0.0) as u32)
                            .unwrap_or(0),
                        cell: (cell_of(x), cell_of(y)),
                    });
                } else if name == "teleportavatar" {
                    let (Some(x), Some(y)) = (item.number("X"), item.number("Y")) else {
                        continue;
                    };
                    input.moves.push(player::Move {
                        at: start,
                        npc: 0,
                        cell: (cell_of(x), cell_of(y)),
                    });
                }
            }
        }
        input.steps = scene
            .steps
            .iter()
            .map(|step| f64::from(step.key) / 10.0)
            .collect();
        input.cast = timeline
            .tracks
            .iter()
            .filter_map(|track| match track.kind {
                TrackKind::Actor(npc) => Some(npc),
                _ => None,
            })
            .collect();
        input
    }

    /// Apply what the scene view asked for (an edit or a note).
    pub fn apply_player_action(&mut self, action: Option<player::Action>) {
        match action {
            Some(player::Action::WriteSpline { reference, edit }) => {
                if self.apply_spline(&reference, &edit) {
                    self.player.forget_spline();
                }
            }
            Some(player::Action::FocusPoint { index }) => {
                if let Some(reference) = self.player_reference() {
                    self.ensure_spline(&reference);
                    let count = self
                        .splines
                        .get(&reference)
                        .and_then(|entry| entry.spline.as_ref())
                        .map_or(0, |spline| spline.points.len());
                    if index < count {
                        self.fill_point_form(&reference, index);
                    }
                }
            }
            Some(player::Action::Notice { error, text }) => self.notice = Some((error, text)),
            None => {}
        }
    }

    /// The spline the player's flight names, read through the panel's own reader (the mod's copy
    /// first), for the point form and the path view.
    pub fn player_spline(&mut self) -> Option<spline::Spline> {
        let reference = self.player.spline_reference()?.to_string();
        self.spline_of(&reference).and_then(|entry| entry.spline)
    }

    /// The spline the player's flight names (a `&str` copy for the notices).
    pub fn player_reference(&self) -> Option<String> {
        self.player.spline_reference().map(str::to_string)
    }

    /// Write the flight's spline under a new name in the mod and point the flight at it.
    ///
    /// This is the second half of "this scene's own camera": the program copy gives the scene its
    /// own window, the spline copy gives it its own points. The new name is
    /// `<stem>_scene<N>.lua` in the same folder, the first one neither tree already has.
    fn own_spline(
        &mut self,
        reference: &str,
        program: &str,
        flight: usize,
    ) -> Result<String, String> {
        let Some(mod_dir) = self.mod_path() else {
            return Err(
                "the project has no mod folder; a copy needs one to write into".to_string(),
            );
        };
        let entry = self
            .splines
            .get(reference)
            .cloned()
            .ok_or_else(|| format!("`{reference}` has not been read"))?;
        let model = entry.spline.ok_or_else(|| {
            entry
                .error
                .unwrap_or_else(|| "the spline does not read".to_string())
        })?;
        let parts = spline::relative_parts(reference)?;
        let (file_name, folders) = parts
            .split_last()
            .ok_or_else(|| "the reference names no file".to_string())?;
        let (stem, extension) = match file_name.rsplit_once('.') {
            Some((stem, extension)) => (stem.to_string(), extension.to_string()),
            None => (file_name.clone(), "lua".to_string()),
        };
        for count in 1..=99 {
            let mut candidate: Vec<String> = folders.to_vec();
            candidate.push(format!("{stem}_scene{count}.{extension}"));
            let fresh = candidate.join("\\");
            if spline::resolve(&mod_dir, &fresh).is_some()
                || spline::resolve(&self.lua_root, &fresh).is_some()
            {
                continue;
            }
            spline::write_new(&self.lua_root, &mod_dir, &fresh, &model)?;
            let edit = CinematicEdit::Flight {
                cutscene: self.scene,
                program: program.to_string(),
                flight,
                file: Some(fresh.clone()),
                since: None,
                until: None,
                duration: None,
            };
            self.apply(&edit)?;
            self.spline_point = None;
            return Ok(fresh);
        }
        Err("no free file name for the copy".to_string())
    }

    /// Give the selected scene its own copy of a camera program (`<program>_s<N>`).
    ///
    /// A program is a file-level global: 34 shipped programs are named by more than one cutscene
    /// of their file, so editing one changes every scene that names it. The copy holds the same
    /// text and only this scene names it.
    fn own_program(&mut self, program: &str) -> Result<String, String> {
        if !self.programs.contains_key(program) {
            return Err(format!(
                "`{program}` is not defined in this script, so this file cannot copy it"
            ));
        }
        for count in 1..=99 {
            let name = format!("{program}_s{count}");
            if self.programs.contains_key(&name) {
                continue;
            }
            let edit = CinematicEdit::ProgramCopy {
                cutscene: self.scene,
                program: program.to_string(),
                name: name.clone(),
            };
            match self.apply(&edit) {
                Ok(()) => return Ok(name),
                Err(error) if error.contains("already defines") => continue,
                Err(error) => return Err(error),
            }
        }
        Err("no free program name".to_string())
    }

    /// One step of the panel's scripted vocabulary (the `cinematic:` step of a scripted run):    ///
    /// * `INSTALL` - load an install's cutscenes (the original form of the step);
    /// * `open=p63/n0_CutsceneTheBeginning.lua` - open one platform script;
    /// * `scene=0` - select one cutscene;
    /// * `select=camera|text|actor|effect|sound|event` - select the first item of that track;
    /// * `flight=0` - select a flight of the camera action's program;
    /// * `point=1` - select a point of that flight's spline.
    pub fn apply_step(&mut self, step: &str) -> Result<(), String> {
        let result = self.apply_step_inner(step);
        // A scripted run's own log line: what the step did, or why it was refused (the same
        // diagnostic the terrain and place steps print under this flag).
        if std::env::var_os("OPENFORCE_EDITOR_LOG").is_some() {
            match &result {
                Ok(()) => eprintln!("editor: cutscene step '{step}'"),
                Err(error) => eprintln!("editor: cutscene step '{step}': {error}"),
            }
        }
        result
    }

    /// [`CinematicState::apply_step`]'s body (the wrapper owns the log line).
    fn apply_step_inner(&mut self, step: &str) -> Result<(), String> {
        let (key, value) = match step.split_once('=') {
            Some((key, value)) => (key.trim().to_ascii_lowercase(), value.trim().to_string()),
            None => (step.trim().to_ascii_lowercase(), String::new()),
        };
        match key.as_str() {
            "install" => {
                self.load(Path::new(&value));
                Ok(())
            }
            "open" => {
                let (platform, name) = value
                    .split_once('/')
                    .ok_or_else(|| format!("open needs PLATFORM/NAME, got `{value}`"))?;
                let platform = platform
                    .trim()
                    .trim_start_matches(['p', 'P'])
                    .parse::<u32>()
                    .map_err(|_| format!("`{platform}` is not a platform number"))?;
                self.open_script(platform, name.trim())
            }
            "scene" => {
                let index = value
                    .parse::<usize>()
                    .map_err(|_| format!("`{value}` is not a scene number"))?;
                self.select_scene(index);
                if self.scene != index {
                    return Err(format!("the script has no cutscene {index}"));
                }
                Ok(())
            }
            "select" => self.select_track(&value),
            "flight" => {
                self.flight = value
                    .parse::<usize>()
                    .map_err(|_| format!("`{value}` is not a flight number"))?;
                let reference = self
                    .current_flight_file()
                    .ok_or_else(|| "select a camera action with a flight first".to_string())?;
                self.ensure_spline(&reference);
                Ok(())
            }
            "point" => {
                let index = value
                    .parse::<usize>()
                    .map_err(|_| format!("`{value}` is not a point number"))?;
                let reference = self
                    .current_flight_file()
                    .ok_or_else(|| "select a camera action with a flight first".to_string())?;
                self.ensure_spline(&reference);
                let count = self
                    .splines
                    .get(&reference)
                    .and_then(|entry| entry.spline.as_ref())
                    .map_or(0, |spline| spline.points.len());
                if index >= count {
                    return Err(format!(
                        "`{reference}` has {count} point{}, not {index}",
                        crate::ui::widgets::plural_suffix(count)
                    ));
                }
                self.fill_point_form(&reference, index);
                Ok(())
            }
            // The scene view's own steps: the transport, the map and the camera objects.
            "time" | "play" | "pause" | "speed" | "map" | "fly" | "eye" | "look" | "cutscene"
            | "follow" | "addpoint" => {
                let input = self.scene_input();
                let action = self.player.apply_step(&format!("{key}={value}"), &input)?;
                self.apply_player_action(action);
                Ok(())
            }
            other => match self.author_step(other, &value) {
                Ok(true) => Ok(()),
                Ok(false) => Err(format!(
                    "unknown cinematic step `{other}` (install=PATH, open=P/NAME, scene=N, \
                 select=camera|text|actor|effect|sound|event, flight=N, point=N, time=S, play, \
                 pause, speed=X, map=PATH|PLATFORM, fly, cutscene, addpoint, new=P,Title, \
                 add=KIND,TRACK,SECONDS, set=FIELD,VALUE, delete, undo, redo, row=TRACK, \
                 length=S, preset=NAME,S[,A,B,X,Y], search=Q, panel=blocks|settings, snap=on|off)"
                )),
                Err(error) => Err(error),
            },
        }
    }

    /// The panel's scripted step, or - for a value that is only a path - the install to load
    /// (`cinematic:INSTALL`, the step the panel had before it had a vocabulary).
    pub fn apply_step_or_install(&mut self, step: &str) -> Result<(), String> {
        let text = step.trim();
        if !text.contains('=') && (text.contains('\\') || text.contains('/') || text.contains(':'))
        {
            self.load(Path::new(text));
            // The step's next lines (an `open=`) need the scripts: wait for the load's thread
            // (EDAUD-46); the panel's Load button stays async.
            self.follow_load_blocking();
            return Ok(());
        }
        self.apply_step(text)
    }

    /// Select the first item of the track `kind` names.
    fn select_track(&mut self, kind: &str) -> Result<(), String> {
        let timeline = self
            .timeline
            .as_ref()
            .ok_or_else(|| "no cutscene is open".to_string())?;
        let wanted = kind.to_ascii_lowercase();
        let found = timeline
            .tracks
            .iter()
            .position(|track| {
                matches!(
                    (&track.kind, wanted.as_str()),
                    (TrackKind::Camera, "camera")
                        | (TrackKind::Text, "text")
                        | (TrackKind::Effect, "effect")
                        | (TrackKind::Sound, "sound")
                        | (TrackKind::Event, "event")
                        | (TrackKind::Actor(_), "actor")
                )
            })
            .ok_or_else(|| format!("the timeline has no `{kind}` track"))?;
        if timeline
            .tracks
            .get(found)
            .is_none_or(|track| track.items.is_empty())
        {
            return Err(format!("the `{kind}` track is empty"));
        }
        self.selection = Some((found, 0));
        self.form_for = None;
        Ok(())
    }

    /// The path a script is read from: the mod's copy when it has one, else the install's. The
    /// platform folder is `p<platform>` or `P<platform>` on disk; both are found.
    fn read_path(&self, platform: u32, name: &str) -> PathBuf {
        let relative = format!("script/p{platform}/{name}");
        if let Some(mod_dir) = self.mod_path() {
            let target = mod_dir
                .join("script")
                .join(format!("p{platform}"))
                .join(name);
            if crate::staged::is_file(&target) {
                return target;
            }
            if let Some(real) = sf_io::casefs::resolve(&mod_dir, &relative) {
                return real;
            }
        }
        sf_io::casefs::resolve(&self.lua_root, &relative).unwrap_or_else(|| {
            self.lua_root
                .join("script")
                .join(format!("p{platform}"))
                .join(name)
        })
    }

    fn mod_path(&self) -> Option<PathBuf> {
        let text = self.mod_dir.trim();
        (!text.is_empty()).then(|| PathBuf::from(text))
    }

    /// Rebuild the timeline of the selected cutscene.
    fn rebuild(&mut self) {
        self.timeline = self
            .cutscenes
            .get(self.scene)
            .map(|scene| model::build(scene, &self.programs));
    }

    /// Load once from `SPELLFORCE_INSTALL` when the section is first shown with nothing open.
    fn autoload(&mut self) {
        if self.autoload {
            return;
        }
        self.autoload = true;
        let install = self.install.trim().to_string();
        if !install.is_empty() {
            self.load(Path::new(&install));
        }
    }

    /// The speech lookup of the install and the mod folder, opened once per pair: the mod's file,
    /// a loose file, then the install's base mount (`base.ofpak`, `patches/`), the converted
    /// audio (`audio.ofpak`) and the enabled mods - exactly what the scene view plays from.
    fn speech_lookup(&self) -> std::cell::Ref<'_, Option<(String, audio::Source)>> {
        let key = format!("{}|{}", self.install.trim(), self.mod_dir.trim());
        {
            let slot = self.speech.borrow();
            if slot.as_ref().is_some_and(|(have, _)| *have == key) {
                return slot;
            }
        }
        let source =
            audio::Source::open(Path::new(self.install.trim()), self.mod_path().as_deref());
        *self.speech.borrow_mut() = Some((key, source));
        self.speech.borrow()
    }

    /// A speech file candidate that exists: a loose file's path, or the virtual name when only a
    /// pack holds it (a packed install keeps the speech in `base.ofpak`; the speech player reads
    /// it from there).
    fn speech_file(&self, relative: &str) -> Option<PathBuf> {
        let slot = self.speech_lookup();
        let source = &slot.as_ref()?.1;
        if !source.exists(relative) {
            return None;
        }
        Some(
            source
                .path_of(relative)
                .unwrap_or_else(|| PathBuf::from(self.install.trim()).join(relative)),
        )
    }

    /// The speech file a line plays: the tag's candidates in the speaker's bank
    /// (`sf_audio::speech`: `sound/speech/<stem>.mp3`, the avatar's from `female/` then `male/`),
    /// the first that exists (CUTSCENE-01-05). A file only a pack holds is given by its virtual
    /// name under the install; the speech player resolves the bytes through the mount.
    fn speech_path(&self, speaker: u32, tag: &str) -> Option<PathBuf> {
        if tag.trim().is_empty() {
            return None;
        }
        let pc: &[sf_audio::speech::SpeechBank] = &[
            sf_audio::speech::SpeechBank::PcFemale,
            sf_audio::speech::SpeechBank::PcMale,
        ];
        let npc: &[sf_audio::speech::SpeechBank] = &[sf_audio::speech::SpeechBank::Npc];
        let banks = if speaker == 0 { pc } else { npc };
        banks
            .iter()
            .flat_map(|bank| sf_audio::speech::speech_candidates_all(*bank, tag))
            .find_map(|candidate| self.speech_file(&candidate))
    }
}

/// The open-from-install entry point a `cinematic:INSTALL` script step calls.
pub fn open_from_install(state: &mut CinematicState, install: &Path) {
    state.load(install);
    // The step's follow-ups (an `open=`) need the scripts: wait for the load's thread
    // (EDAUD-46); the panel's Load button stays async.
    state.follow_load_blocking();
}

/// Open one cutscene script by platform and name (the `cutscene:PLATFORM/NAME` step).
pub fn open_cutscene(
    state: &mut CinematicState,
    install: &Path,
    platform: u32,
    name: &str,
) -> Result<(), String> {
    if state.lua_root.as_os_str().is_empty() || state.install != install.display().to_string() {
        state.load(install);
    }
    state.open_script(platform, name)
}

/// Draw the Cutscenes section into `ui`: a list of cutscenes, the scene view with the timeline
/// under it, and the inspector (the block palette, the selected block's settings, the trigger).
///
/// The shape is the plan's three-pane workspace (REPORT 3.7/5.1, UX-21): the project supplies the
/// game and mod folders, so the section has no folder field of its own; the picture shows the
/// scene's first camera frame as soon as a cutscene is picked.
pub fn show(ui: &mut egui::Ui, state: &mut CinematicState) {
    state.follow_load();
    if state.files.is_empty() && state.source.is_none() {
        state.autoload();
        if state.files.is_empty() && state.source.is_none() {
            load_form(ui, state);
            return;
        }
    }
    header(ui, state);
    if let Some((is_error, text)) = &state.notice {
        ui.colored_label(if *is_error { ERROR } else { OK }, text.as_str());
    }
    if let Some(error) = &state.data_error {
        ui.label(
            RichText::new(format!("no text table: {error}"))
                .small()
                .color(WEAK),
        );
    }
    ui.separator();

    let size = ui.available_size();
    ui.horizontal_top(|ui| {
        // The list: the open script's cutscenes, then every cutscene script.
        ui.allocate_ui_with_layout(
            egui::vec2(260.0, size.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                let caption = format!(
                    "{} cutscene{}",
                    state.cutscenes.len(),
                    crate::ui::widgets::plural_suffix(state.cutscenes.len())
                );
                widgets::pane_header(ui, Some(Icon::Cutscene), "Cutscenes", Some(&caption));
                egui::ScrollArea::vertical()
                    .id_salt("cin_list")
                    .auto_shrink([false, false])
                    .show(ui, |ui| list_pane(ui, state));
            },
        );
        ui.separator();
        // The centre: the scene view, then the timeline.
        let width = (ui.available_width() - 340.0).max(360.0);
        ui.allocate_ui_with_layout(
            egui::vec2(width, size.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                // The scene view takes about two thirds of the centre so the timeline keeps
                // room; the picture is 80% of what the view is offered (UX-21's viewport).
                let input = state.scene_input();
                let offered = (ui.available_height() * 0.68).clamp(280.0, 700.0);
                let action = ui
                    .scope(|ui| {
                        ui.set_max_height(offered);
                        player::view(ui, &mut state.player, &input)
                    })
                    .inner;
                if let Some(action) = action {
                    state.apply_player_action(Some(action));
                }
                ui.separator();
                let caption = state.timeline.as_ref().map(|timeline| {
                    format!(
                        "{} track{} · {:.1} s",
                        timeline.tracks.len(),
                        crate::ui::widgets::plural_suffix(timeline.tracks.len()),
                        timeline.seconds
                    )
                });
                widgets::pane_header(ui, Some(Icon::Clock), "Timeline", caption.as_deref());
                egui::ScrollArea::vertical()
                    .id_salt("cin_timeline")
                    .auto_shrink([false, false])
                    .show(ui, |ui| timeline_panel(ui, state));
            },
        );
        ui.separator();
        // The inspector: the block palette and the selected block's settings.
        let width = ui.available_width().max(300.0);
        ui.allocate_ui_with_layout(
            egui::vec2(width, size.y),
            egui::Layout::top_down(egui::Align::Min),
            |ui| {
                widgets::pane_header(
                    ui,
                    Some(Icon::Info),
                    "Inspector",
                    Some("palette · block settings"),
                );
                egui::ScrollArea::vertical()
                    .id_salt("cin_detail")
                    .auto_shrink([false, false])
                    .show(ui, |ui| author::right_bar(ui, state));
            },
        );
    });
}

/// The form shown until an install is loaded.
fn load_form(ui: &mut egui::Ui, state: &mut CinematicState) {
    ui.label("Load the game's cutscenes from the editor's game folder.");
    if state.install.trim().is_empty() {
        ui.label(RichText::new(style::NO_GAME_FOLDER).small().color(WEAK));
    }
    let reading = state.load_job().map(|job| job.line());
    if let Some(line) = reading {
        // The read runs off the UI thread (EDAUD-46): the form names it and offers the Cancel
        // that abandons the result.
        ui.horizontal(|ui| {
            ui.label(
                RichText::new(format!("{line} — reading…"))
                    .small()
                    .color(WEAK),
            );
            if ui.button("Cancel").clicked() {
                state.cancel_load();
            }
        });
    } else if ui
        .add_enabled(
            !state.install.trim().is_empty(),
            egui::Button::new("Load cutscenes"),
        )
        .on_disabled_hover_text("Choose the game folder in Settings first")
        .clicked()
    {
        let install = PathBuf::from(state.install.trim());
        state.load(&install);
    }
    if let Some((_, text)) = &state.notice {
        ui.label(text.as_str());
    }
}

/// The platforms the "New cutscene" map picker offers: every platform with a cutscene script,
/// plus every platform of the campaign table whose map file is a loose file in the project's mod
/// folder or under the install (checked with a stat per root, never the pack lookup: this runs in
/// the panel's draw). A map only the mod adds is therefore in the list (EDT-14: the cutscene
/// editor could not find a mod's map).
pub(crate) fn cutscene_maps(
    files: &[crate::cinematic::parse::ScriptFile],
    data: Option<&CampaignData>,
) -> Vec<u32> {
    let mut platforms: Vec<u32> = files.iter().map(|file| file.platform).collect();
    if let Some(data) = data {
        for platform in &data.platform_order {
            let Some(row) = data.platforms.get(platform) else {
                continue;
            };
            let in_mod = data
                .mod_dir
                .as_ref()
                .is_some_and(|dir| crate::platform::find_map_under(dir, &row.file).is_some());
            let in_install = crate::platform::find_map_under(&data.install, &row.file).is_some();
            if in_mod || in_install {
                platforms.push(*platform);
            }
        }
    }
    platforms.sort_unstable();
    platforms.dedup();
    platforms
}

/// The section's header: the open cutscene, the map it belongs to and the language the lines are
/// read in. The game and mod folders are the project's (UX-03/UX-21): nothing here asks for them.
fn header(ui: &mut egui::Ui, state: &mut CinematicState) {
    let name = state
        .timeline
        .as_ref()
        .map(|timeline| timeline.name.clone())
        .unwrap_or_default();
    let file = state
        .open
        .as_ref()
        .map(|(platform, name)| format!("p{platform}/{name}"))
        .unwrap_or_default();
    let seconds = state
        .timeline
        .as_ref()
        .map_or(0.0, |timeline| timeline.seconds);
    let steps = state
        .cutscenes
        .get(state.scene)
        .map_or(0, |scene| scene.steps.len());
    let map = state.player.map_path().map(|path| {
        path.file_stem()
            .map(|stem| stem.to_string_lossy().into_owned())
            .unwrap_or_else(|| path.display().to_string())
    });
    ui.horizontal_wrapped(|ui| {
        ui.label(
            RichText::new(if name.is_empty() {
                "Cutscenes".to_string()
            } else {
                name
            })
            .strong()
            .size(crate::ui::style::HEADING),
        );
        if !file.is_empty() {
            ui.label(
                RichText::new(format!(
                    "{file} · {seconds:.1} s · {}",
                    crate::ui::widgets::plural(steps, "step", "steps")
                ))
                .small()
                .color(WEAK),
            );
        }
        ui.separator();
        match (map, state.open.is_some()) {
            (Some(map), _) => {
                widgets::badge(
                    ui,
                    BadgeTone::Neutral,
                    &format!("This cutscene's map: {map}"),
                );
            }
            (None, true) => {
                widgets::badge(ui, BadgeTone::Warn, "No map for this platform");
            }
            (None, false) => {}
        }
        if state.can_write() {
            widgets::badge(ui, BadgeTone::Ok, "writes into the mod folder");
        } else {
            widgets::badge(ui, BadgeTone::Neutral, "no mod folder: read-only");
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let languages = state
                .data
                .as_ref()
                .map(CampaignData::languages)
                .unwrap_or_default();
            let current = state.language;
            egui::ComboBox::from_id_salt("cin_language")
                .selected_text(match state.data.as_ref() {
                    Some(data) if data.display_language() == current => {
                        format!("{} (game)", crate::ui::language_name(usize::from(current)))
                    }
                    _ => crate::ui::language_name(usize::from(current)),
                })
                .show_ui(ui, |ui| {
                    for language in languages {
                        if ui
                            .selectable_label(
                                language == current,
                                crate::ui::language_name(usize::from(language)),
                            )
                            .clicked()
                        {
                            // The one setting owns the choice (B8); the app takes it this frame.
                            state.choose_language(language);
                        }
                    }
                });
        });
    });
}

/// The left pane: the filter, the open script's cutscenes, then every cutscene script.
fn list_pane(ui: &mut egui::Ui, state: &mut CinematicState) {
    let filter_edit = crate::ui::widgets::search_field(ui, &mut state.filter, "Filter cutscenes");
    if state.focus_search {
        filter_edit.request_focus();
        state.focus_search = false;
    }
    ui.add_space(4.0);
    let filter = state.filter.trim().to_string();
    let matches = move |text: &str| crate::ui::widgets::search_matches(&filter, text);

    ui.label(
        RichText::new(format!(
            "Cutscenes in this script ({})",
            state.cutscenes.len()
        ))
        .small()
        .strong(),
    );
    let mut pick: Option<usize> = None;
    for (index, scene) in state.cutscenes.iter().enumerate() {
        if !matches(&scene.name) {
            continue;
        }
        let subtitle = format!(
            "{:.1} s · {}",
            scene.seconds(),
            crate::ui::widgets::plural(scene.steps.len(), "step", "steps")
        );
        let row = ListRow {
            icon: Some(Icon::Cutscene),
            title: scene.name.as_str(),
            subtitle: Some(subtitle.as_str()),
            selected: index == state.scene,
            ..ListRow::new("")
        };
        if widgets::list_row(ui, ui.make_persistent_id(("cin_scene", index)), row).clicked() {
            pick = Some(index);
        }
    }
    if let Some(index) = pick {
        state.select_scene(index);
    }
    if state.cutscenes.is_empty() {
        ui.label(
            RichText::new("Open a script with a CreateCutScene table below.")
                .small()
                .color(WEAK),
        );
    } else if !state.cutscenes.iter().any(|scene| matches(&scene.name)) {
        ui.label(
            RichText::new("No cutscene matches the filter.")
                .small()
                .color(WEAK),
        );
    }
    ui.add_space(4.0);
    ui.separator();

    let scripts: Vec<(u32, String, usize)> = state
        .files
        .iter()
        .filter(|file| {
            state.filter.trim().is_empty()
                || matches(&file.name)
                || crate::ui::widgets::search_matches(
                    state.filter.trim(),
                    &file.platform.to_string(),
                )
        })
        .map(|file| (file.platform, file.name.clone(), file.cutscenes))
        .collect();
    egui::CollapsingHeader::new(format!("Scripts ({})", scripts.len()))
        .id_salt("cin_scripts")
        .default_open(state.cutscenes.is_empty() || !state.filter.trim().is_empty())
        .show(ui, |ui| {
            let mut open: Option<(u32, String)> = None;
            for (platform, name, cutscenes) in &scripts {
                let selected = state
                    .open
                    .as_ref()
                    .is_some_and(|(have, file)| have == platform && file == name);
                let subtitle = format!(
                    "p{platform} · {cutscenes} cutscene{}",
                    crate::ui::widgets::plural_suffix(*cutscenes)
                );
                let row = ListRow {
                    icon: Some(Icon::Scripts),
                    title: name.as_str(),
                    subtitle: Some(subtitle.as_str()),
                    selected,
                    ..ListRow::new("")
                };
                let id = ui.make_persistent_id(("cin_script", *platform, name.as_str()));
                if widgets::list_row(ui, id, row).clicked() {
                    open = Some((*platform, name.clone()));
                }
            }
            if let Some((platform, name)) = open {
                match state.open_script(platform, &name) {
                    Ok(()) => state.notice = None,
                    Err(error) => state.notice = Some((true, error)),
                }
            }
        });
}

/// The middle column: the timeline (drawn and edited by [`author`]).
fn timeline_panel(ui: &mut egui::Ui, state: &mut CinematicState) {
    author::timeline_panel(ui, state);
}

/// The ruler's step in seconds for a zoom in pixels per second.
fn tick_step(zoom: f32) -> f32 {
    if zoom >= 40.0 {
        1.0
    } else if zoom >= 15.0 {
        2.0
    } else if zoom >= 6.0 {
        5.0
    } else if zoom >= 2.5 {
        10.0
    } else {
        20.0
    }
}

/// The marker colour of a track.
fn track_colour(kind: TrackKind) -> egui::Color32 {
    match kind {
        TrackKind::Camera => crate::ui::style::EMBER_FORGE.blue,
        TrackKind::Actor(_) => crate::ui::style::EMBER_FORGE.ok,
        TrackKind::Text => crate::ui::style::EMBER_FORGE.warn,
        TrackKind::Effect => crate::ui::style::EMBER_FORGE.effect,
        TrackKind::Sound => crate::ui::style::EMBER_FORGE.sound,
        TrackKind::Event => crate::ui::style::EMBER_FORGE.mute,
    }
}

/// What the detail panel shows about the selected action.
struct Detail {
    step: usize,
    action: usize,
    action_name: String,
    time: u32,
    source: String,
    /// The action's arguments as the panel lists them: `name = value` (or the position).
    params: Vec<(String, String)>,
    /// The step's key, the line's tag and text, and the camera program with its flights.
    say: Option<SayDetail>,
    camera: Option<CameraDetail>,
}

struct SayDetail {
    tag: String,
    fallback: String,
    text_id: Option<u16>,
    resolved: String,
    speaker: u32,
    speech: Vec<(String, bool)>,
}

struct CameraDetail {
    program: String,
    flights: Vec<Flight>,
    defined: bool,
}

/// The detail the panel shows, cloned out of the state so the panel can edit it.
fn detail_of(state: &CinematicState) -> Option<Detail> {
    let (track, item) = state.selection?;
    let timeline = state.timeline.as_ref()?;
    let row = timeline.tracks.get(track)?;
    let entry = row.items.get(item)?;
    let scene = state.cutscenes.get(state.scene)?;
    let step = scene.steps.get(entry.step)?;
    let action = step.items.get(entry.action)?;
    let source = state
        .source
        .as_deref()
        .and_then(|src| src.get(action.span.start..action.span.end))
        .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
        .unwrap_or_default();
    let say = if action.name.eq_ignore_ascii_case("CutSceneSay") {
        let tag = action.text("Tag").unwrap_or("").to_string();
        let fallback = action.text("String").unwrap_or("").to_string();
        let speaker = action
            .number("NpcId")
            .map(|npc| npc.max(0.0) as u32)
            .unwrap_or(0);
        let (text_id, resolved) = match state.data.as_ref() {
            Some(data) => (
                data.tag_id(&tag),
                data.tag_text(&tag, state.language, &fallback),
            ),
            None => (None, fallback.clone()),
        };
        let speech = if tag.is_empty() {
            Vec::new()
        } else {
            let mut out: Vec<(String, bool)> = Vec::new();
            let banks: &[sf_audio::speech::SpeechBank] = if speaker == 0 {
                &[
                    sf_audio::speech::SpeechBank::PcFemale,
                    sf_audio::speech::SpeechBank::PcMale,
                ]
            } else {
                &[sf_audio::speech::SpeechBank::Npc]
            };
            for bank in banks {
                for path in sf_audio::speech::speech_candidates_all(*bank, &tag) {
                    let exists = state.speech_file(&path).is_some();
                    out.push((path, exists));
                }
            }
            out
        };
        Some(SayDetail {
            tag,
            fallback,
            text_id,
            resolved,
            speaker,
            speech,
        })
    } else {
        None
    };
    let camera = if action.name.eq_ignore_ascii_case("ExecuteCameraScript") {
        let program = action.word("Script").unwrap_or("").to_string();
        let site = state.programs.get(&program);
        Some(CameraDetail {
            program,
            flights: site.map(|site| site.flights.clone()).unwrap_or_default(),
            defined: site.is_some(),
        })
    } else {
        None
    };
    Some(Detail {
        step: entry.step,
        action: entry.action,
        action_name: action.name.clone(),
        time: entry.time,
        source,
        params: action
            .args
            .iter()
            .enumerate()
            .map(|(index, arg)| {
                let name = arg
                    .name
                    .clone()
                    .unwrap_or_else(|| format!("#{}", index + 1));
                (name, value_text(state.source.as_deref(), &arg.value))
            })
            .collect(),
        say,
        camera,
    })
}

/// A value as the panel lists it.
fn value_text(source: Option<&[u8]>, value: &Value) -> String {
    match value {
        Value::Number { value, .. } => {
            if (value - value.round()).abs() < 1e-9 {
                format!("{value:.0}")
            } else {
                format!("{value}")
            }
        }
        Value::Text { text, .. } => format!("\"{}\"", shorten(text, 80)),
        Value::Bool(true) => "TRUE".to_string(),
        Value::Bool(false) => "FALSE".to_string(),
        Value::Word { name, .. } => name.clone(),
        Value::Other(span) => source
            .and_then(|src| src.get(span.start..span.end))
            .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
            .unwrap_or_default(),
    }
}

/// The right column: the selected action, its text and the edit forms.
fn detail_panel(ui: &mut egui::Ui, state: &mut CinematicState) {
    let Some(detail) = detail_of(state) else {
        ui.label("Select an item in the timeline.");
        begin_panel(ui, state);
        return;
    };
    if state.form_for != Some((detail.step, detail.action)) {
        state.form_for = Some((detail.step, detail.action));
        state.time_form = format!("{:.1}", detail.time as f32 / 10.0);
        state.flight = 0;
        match &detail.say {
            Some(say) => {
                state.tag_form = say.tag.clone();
                state.text_form = say.fallback.clone();
            }
            None => {
                state.tag_form.clear();
                state.text_form.clear();
            }
        }
        match &detail.camera {
            Some(camera) => {
                if let Some(flight) = camera.flights.first() {
                    state.file_form = flight.file.clone();
                    state.until_form = format!("{:.1}", flight.until);
                } else {
                    state.file_form.clear();
                    state.until_form.clear();
                }
            }
            None => {
                state.file_form.clear();
                state.until_form.clear();
            }
        }
    }

    ui.heading(detail.action_name.as_str());
    ui.label(format!(
        "step {} at {:.1} s (key {})",
        detail.step,
        detail.time as f32 / 10.0,
        detail.time
    ));
    ui.add_space(4.0);
    ui.label(RichText::new("as the script writes it").small().color(WEAK));
    ui.label(
        RichText::new(shorten(&detail.source, 400))
            .monospace()
            .small(),
    );
    if !detail.params.is_empty() {
        ui.add_space(2.0);
        egui::Grid::new("cin_params")
            .num_columns(2)
            .spacing([8.0, 2.0])
            .show(ui, |ui| {
                for (name, value) in &detail.params {
                    ui.label(RichText::new(name).small().color(WEAK));
                    ui.label(RichText::new(value).small().monospace());
                    ui.end_row();
                }
            });
    }
    ui.separator();

    // ---- the step's time
    ui.label(RichText::new("Step time").strong());
    ui.horizontal(|ui| {
        ui.add(
            crate::ui::widgets::line_edit(&mut state.time_form)
                .desired_width(70.0)
                .hint_text("seconds"),
        );
        ui.label("s");
        if ui
            .add_enabled(state.can_write(), egui::Button::new("Move step"))
            .clicked()
        {
            match parse_seconds(&state.time_form) {
                Some(to) => {
                    let edit = CinematicEdit::StepTime {
                        cutscene: state.scene,
                        step: detail.step,
                        to,
                    };
                    if let Err(error) = state.apply(&edit) {
                        state.notice = Some((true, error));
                    }
                }
                None => {
                    state.notice = Some((
                        true,
                        "the step time is a number of seconds (1/10 s steps)".into(),
                    ));
                }
            }
        }
    });
    ui.label(
        RichText::new(
            "The step's key is its time in 1/10 s; the next step waits its own key minus this one, \
             so moving a step changes that wait too (CUTSCENE-01-01).",
        )
        .small()
        .color(WEAK),
    );
    ui.separator();

    // ---- the line
    if let Some(say) = &detail.say {
        ui.label(RichText::new("Text & speech").strong());
        ui.label(format!("speaker npc {}", say.speaker));
        match say.text_id {
            Some(id) => ui.label(format!("text table id {id} (tag `{}`)", say.tag)),
            None => ui.label(
                RichText::new(format!("no text table row for tag `{}`", say.tag)).color(ERROR),
            ),
        };
        ui.label(RichText::new(format!("game text: {}", shorten(&say.resolved, 240))).small());
        ui.label(
            RichText::new(format!("script text: {}", shorten(&say.fallback, 200)))
                .small()
                .color(WEAK),
        );
        for (path, exists) in &say.speech {
            ui.label(
                RichText::new(format!("{} {}", if *exists { "♪" } else { "·" }, path))
                    .small()
                    .color(if *exists { OK } else { WEAK }),
            );
        }
        ui.horizontal(|ui| {
            ui.label("Tag");
            ui.add(crate::ui::widgets::line_edit(&mut state.tag_form).desired_width(150.0));
        });
        ui.label("Fallback text (the script's own)");
        ui.add(
            egui::TextEdit::multiline(&mut state.text_form)
                .desired_rows(2)
                .desired_width(f32::INFINITY),
        );
        if ui
            .add_enabled(state.can_write(), egui::Button::new("Apply the line"))
            .clicked()
        {
            let edit = CinematicEdit::Say {
                cutscene: state.scene,
                step: detail.step,
                item: detail.action,
                tag: Some(state.tag_form.clone()),
                text: Some(state.text_form.clone()),
            };
            if let Err(error) = state.apply(&edit) {
                state.notice = Some((true, error));
            }
        }
        ui.separator();
    }

    // ---- the camera flight
    if let Some(camera) = &detail.camera {
        ui.label(RichText::new("Camera program").strong());
        ui.label(format!(
            "{} ({})",
            camera.program,
            if camera.defined {
                "defined in this script"
            } else {
                "not defined in this script"
            }
        ));
        if ui
            .add_enabled(
                state.can_write() && camera.defined,
                egui::Button::new("Make this scene's own copy"),
            )
            .on_hover_text(
                "a camera program is a file-level global: the copy gets a new global name that \
                 only this scene names, so a flight edit here changes this scene alone",
            )
            .clicked()
        {
            match state.own_program(&camera.program) {
                Ok(name) => {
                    state.notice =
                        Some((false, format!("this scene's camera program is `{name}`")));
                }
                Err(error) => state.notice = Some((true, error)),
            }
        }
        for (index, flight) in camera.flights.iter().enumerate() {
            ui.label(
                RichText::new(format!(
                    "{index}: {:.1}–{:.1} s (speed {}) {}",
                    flight.since, flight.until, flight.speed, flight.file
                ))
                .small()
                .color(WEAK),
            );
        }
        if !camera.flights.is_empty() {
            let count = camera.flights.len();
            ui.horizontal(|ui| {
                ui.label("Flight");
                let current = state.flight.min(count.saturating_sub(1));
                egui::ComboBox::from_id_salt("cin_flight")
                    .selected_text(current.to_string())
                    .show_ui(ui, |ui| {
                        for index in 0..count {
                            if ui
                                .selectable_label(index == current, format!("flight {index}"))
                                .clicked()
                            {
                                state.flight = index;
                                state.spline_point = None;
                                if let Some(flight) = camera.flights.get(index) {
                                    state.file_form = flight.file.clone();
                                    state.until_form = format!("{:.1}", flight.until);
                                }
                            }
                        }
                    });
            });
            ui.label("Spline file (the path the program passes to ScriptAddSpline)");
            ui.add(
                crate::ui::widgets::line_edit(&mut state.file_form)
                    .desired_width(f32::INFINITY)
                    .hint_text(r"script\p63\n0_CameraI.lua"),
            );
            ui.horizontal(|ui| {
                ui.label("Ends at");
                ui.add(crate::ui::widgets::line_edit(&mut state.until_form).desired_width(70.0));
                ui.label("s");
                if ui
                    .add_enabled(state.can_write(), egui::Button::new("Apply the flight"))
                    .clicked()
                {
                    let until = parse_number(&state.until_form);
                    let edit = CinematicEdit::Flight {
                        cutscene: state.scene,
                        program: camera.program.clone(),
                        flight: state.flight.min(count.saturating_sub(1)),
                        file: Some(state.file_form.clone()),
                        since: None,
                        until,
                        duration: None,
                    };
                    if let Err(error) = state.apply(&edit) {
                        state.notice = Some((true, error));
                    }
                }
            });
            ui.label(
                RichText::new(
                    "The spline's own points are edited below; a program is a file-level global, \
                     so a flight edit changes every cutscene of this file that names it \
                     (CUTSCENE-01-21).",
                )
                .small()
                .color(WEAK),
            );
            spline_panel(ui, state);
        }
        ui.separator();
    }
    begin_panel(ui, state);
}

/// The flight's spline: its points, a top-down path and the point editor.
///
/// The panel writes a mod's copy of the file (`docs/MODS.md` §4); the flight keeps naming the
/// same path, so the mod's copy shadows the install's on the next load.
fn spline_panel(ui: &mut egui::Ui, state: &mut CinematicState) {
    let Some(reference) = state.current_flight_file() else {
        return;
    };
    let Some(entry) = state.spline_of(&reference) else {
        return;
    };
    ui.add_space(4.0);
    ui.label(RichText::new("Spline points").strong());
    ui.label(
        RichText::new(format!(
            "{reference}{}",
            entry
                .path
                .as_ref()
                .map(|path| format!("  ({})", path.display()))
                .unwrap_or_default()
        ))
        .small()
        .color(WEAK),
    );
    let Some(spline) = entry.spline else {
        ui.label(
            RichText::new(format!(
                "This flight's spline does not read: {}",
                entry.error.unwrap_or_default()
            ))
            .small()
            .color(ERROR),
        );
        ui.label(
            RichText::new(
                "The engine loads no points from such a file, so the flight holds the camera \
                 where it is.",
            )
            .small()
            .color(WEAK),
        );
        return;
    };
    if !spline.valid() {
        ui.label(
            RichText::new(format!(
                "{} point{}: a flight needs four, so this flight flies nothing.",
                spline.points.len(),
                crate::ui::widgets::plural_suffix(spline.points.len())
            ))
            .small()
            .color(ERROR),
        );
    }
    if spline.unreadable_scripts() > 0 {
        ui.label(
            RichText::new(format!(
                "{} point{} carry a mini-program the engine's Lua cannot compile; the engine \
                 runs nothing for those points.",
                spline.unreadable_scripts(),
                crate::ui::widgets::plural_suffix(spline.unreadable_scripts())
            ))
            .small()
            .color(ERROR),
        );
    }

    if let Some(picked) = path_view(ui, &spline, state.spline_point) {
        state.fill_point_form(&reference, picked);
    }
    ui.label(
        RichText::new(
            "Click a point in the path to select it. x is east, y is north, in map units.",
        )
        .small()
        .color(WEAK),
    );

    let selected = state.spline_point;
    let mut pick: Option<usize> = None;
    egui::ScrollArea::vertical()
        .id_salt("cin_spline_points")
        .max_height(120.0)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            for (index, point) in spline.points.iter().enumerate() {
                let label = format!("{index}: {}", point.describe());
                if ui
                    .selectable_label(selected == Some(index), label)
                    .clicked()
                {
                    pick = Some(index);
                }
            }
        });
    if let Some(index) = pick {
        state.fill_point_form(&reference, index);
    }
    match state
        .spline_point
        .filter(|index| *index < spline.points.len())
    {
        Some(index) => point_editor(ui, state, &reference, &spline, index),
        None => {
            ui.label(
                RichText::new("Select a point to edit it.")
                    .small()
                    .color(WEAK),
            );
        }
    }
    cursor_editor(ui, state, &reference, &spline);
}

/// The cursor section's form: the movement's own length, the correction and the end-of-flight
/// ease (`spline::Edit::Cursor`; the units are CUTSCENE-01-22's).
///
/// Each call is written only while its box is ticked, so a file that carries none keeps none and
/// one that carries a call gets the typed number patched.
fn cursor_editor(
    ui: &mut egui::Ui,
    state: &mut CinematicState,
    reference: &str,
    spline: &spline::Spline,
) {
    if state.cursor_for.as_deref() != Some(reference) {
        state.fill_cursor_form(reference, spline);
    }
    ui.add_space(4.0);
    ui.label(RichText::new("Cursor section").strong());
    ui.label(
        RichText::new(
            "The movement's own length (seconds), the correction (units) and the end-of-flight \
             ease (seconds). The flight's clock itself is the program's `since`/`until` window.",
        )
        .small()
        .color(WEAK),
    );
    ui.horizontal(|ui| {
        ui.checkbox(&mut state.cursor_length_set, "Movement length");
        ui.add(
            crate::ui::widgets::line_edit(&mut state.cursor_length)
                .desired_width(58.0)
                .hint_text("seconds"),
        );
    });
    ui.horizontal(|ui| {
        ui.checkbox(&mut state.cursor_correction_set, "Correction");
        ui.add(
            crate::ui::widgets::line_edit(&mut state.cursor_correction)
                .desired_width(58.0)
                .hint_text("units"),
        );
    });
    ui.horizontal(|ui| {
        ui.checkbox(&mut state.cursor_slowdown_set, "Ease at the end");
        ui.add(
            crate::ui::widgets::line_edit(&mut state.cursor_slowdown)
                .desired_width(58.0)
                .hint_text("seconds"),
        );
    });
    let edit = cursor_edit(
        state
            .cursor_length_set
            .then_some(state.cursor_length.as_str()),
        state
            .cursor_correction_set
            .then_some(state.cursor_correction.as_str()),
        state
            .cursor_slowdown_set
            .then_some(state.cursor_slowdown.as_str()),
    );
    let writable = state.can_write() && edit.is_ok();
    if ui
        .add_enabled(writable, egui::Button::new("Apply the cursor section"))
        .on_hover_text(
            "patches the three calls the boxes tick; the rest of the file stays as it is",
        )
        .clicked()
    {
        match edit {
            Ok(edit) => {
                if state.apply_spline(reference, &edit) {
                    state.cursor_for = None;
                }
            }
            Err(error) => state.notice = Some((true, error)),
        }
    }
}

/// The cursor edit a form spells: each `Some` field is a number to write, `None` leaves the call
/// as it is. At least one field must be ticked.
fn cursor_edit(
    length: Option<&str>,
    correction: Option<&str>,
    slowdown: Option<&str>,
) -> Result<spline::Edit, String> {
    let parse = |value: &str, what: &str| {
        parse_number(value).ok_or_else(|| format!("the {what} is a number"))
    };
    let length = match length {
        Some(value) => Some(parse(value, "movement length")?),
        None => None,
    };
    let correction = match correction {
        Some(value) => Some(parse(value, "correction")?),
        None => None,
    };
    let slowdown = match slowdown {
        Some(value) => Some(parse(value, "ease")?),
        None => None,
    };
    if length.is_none() && correction.is_none() && slowdown.is_none() {
        return Err("tick a field to write it".to_string());
    }
    Ok(spline::Edit::Cursor {
        length,
        correction,
        slowdown,
    })
}

/// The selected point's fields and the edits that write them.
fn point_editor(
    ui: &mut egui::Ui,
    state: &mut CinematicState,
    reference: &str,
    spline: &spline::Spline,
    index: usize,
) {
    let Some(point) = spline.points.get(index) else {
        return;
    };
    ui.label(RichText::new(format!("Point {index} of {}", spline.points.len())).strong());
    if let Some(note) = &point.note {
        ui.label(RichText::new(note).small().color(WEAK));
    }
    let writable = state.can_write();
    if point.position.is_some() {
        ui.horizontal(|ui| {
            ui.label("Position");
            ui.add(crate::ui::widgets::line_edit(&mut state.point_x).desired_width(58.0));
            ui.add(crate::ui::widgets::line_edit(&mut state.point_y).desired_width(58.0));
            ui.add(crate::ui::widgets::line_edit(&mut state.point_z).desired_width(58.0));
        });
        if ui
            .add_enabled(writable, egui::Button::new("Move point"))
            .on_hover_text("writes the three position numbers; the rest of the file stays as it is")
            .clicked()
        {
            match (
                parse_number(&state.point_x),
                parse_number(&state.point_y),
                parse_number(&state.point_z),
            ) {
                (Some(x), Some(y), Some(z)) => {
                    let edit = spline::Edit::MovePoint {
                        index,
                        position: [x, y, z],
                    };
                    if state.apply_spline(reference, &edit) {
                        state.fill_point_form(reference, index);
                    }
                }
                _ => {
                    state.notice =
                        Some((true, "a position is three numbers in map units".to_string()))
                }
            }
        }
    }
    ui.horizontal(|ui| {
        ui.label("Time");
        ui.add(
            crate::ui::widgets::line_edit(&mut state.point_time)
                .desired_width(58.0)
                .hint_text("seconds"),
        );
        ui.label("s");
        if ui
            .add_enabled(writable, egui::Button::new("Set time"))
            .on_hover_text(
                "the point's fourth number: seconds. The engine never reads it for evaluation \
                 (WAH-11-R1); the flight's clock is the program's window.",
            )
            .clicked()
        {
            match parse_number(&state.point_time) {
                Some(time) => {
                    let edit = spline::Edit::RetimePoint { index, time };
                    if state.apply_spline(reference, &edit) {
                        state.fill_point_form(reference, index);
                    }
                }
                None => {
                    state.notice = Some((true, "a point's time is a number of seconds".to_string()))
                }
            }
        }
    });
    ui.horizontal(|ui| {
        ui.checkbox(&mut state.look_set, "Look-at point");
        if state.look_set {
            ui.add(crate::ui::widgets::line_edit(&mut state.look_x).desired_width(58.0));
            ui.add(crate::ui::widgets::line_edit(&mut state.look_y).desired_width(58.0));
            ui.add(crate::ui::widgets::line_edit(&mut state.look_z).desired_width(58.0));
        } else if let Some(look) = &point.look {
            ui.label(
                RichText::new(format!("now {}", look.label()))
                    .small()
                    .color(WEAK),
            );
        }
    });
    ui.horizontal(|ui| {
        if ui
            .add_enabled(writable && state.look_set, egui::Button::new("Set look-at"))
            .on_hover_text(
                "writes ScriptSplineLookAtPosition(x,y,z) into the point's mini-program, replacing \
                 the look-at it has",
            )
            .clicked()
        {
            match (
                parse_number(&state.look_x),
                parse_number(&state.look_y),
                parse_number(&state.look_z),
            ) {
                (Some(x), Some(y), Some(z)) => {
                    let edit = spline::Edit::LookAt {
                        index,
                        look: Some([x, y, z]),
                    };
                    if state.apply_spline(reference, &edit) {
                        state.fill_point_form(reference, index);
                    }
                }
                _ => {
                    state.notice = Some((
                        true,
                        "a look-at point is three numbers in map units".to_string(),
                    ))
                }
            }
        }
        if ui
            .add_enabled(
                writable && point.look.is_some(),
                egui::Button::new("Clear look-at"),
            )
            .clicked()
        {
            let edit = spline::Edit::LookAt { index, look: None };
            if state.apply_spline(reference, &edit) {
                state.fill_point_form(reference, index);
            }
        }
    });
    ui.horizontal(|ui| {
        if ui
            .add_enabled(writable, egui::Button::new("Insert a point after"))
            .on_hover_text("adds a point with the position, time and look-at the fields above hold")
            .clicked()
        {
            match (
                parse_number(&state.point_x),
                parse_number(&state.point_y),
                parse_number(&state.point_z),
                parse_number(&state.point_time),
            ) {
                (Some(x), Some(y), Some(z), Some(time)) => {
                    let look = if state.look_set {
                        match (
                            parse_number(&state.look_x),
                            parse_number(&state.look_y),
                            parse_number(&state.look_z),
                        ) {
                            (Some(lx), Some(ly), Some(lz)) => Some([lx, ly, lz]),
                            _ => {
                                state.notice = Some((
                                    true,
                                    "the look-at point is three numbers in map units".to_string(),
                                ));
                                return;
                            }
                        }
                    } else {
                        None
                    };
                    let edit = spline::Edit::AddPoint {
                        after: index,
                        position: [x, y, z],
                        time,
                        look,
                    };
                    if state.apply_spline(reference, &edit) {
                        state.fill_point_form(reference, index + 1);
                    }
                }
                _ => {
                    state.notice = Some((
                        true,
                        "a new point needs a position and a time in the fields above".to_string(),
                    ))
                }
            }
        }
        if ui
            .add_enabled(
                writable && spline.points.len() > 1,
                egui::Button::new("Remove point"),
            )
            .clicked()
        {
            let edit = spline::Edit::RemovePoint { index };
            if state.apply_spline(reference, &edit) {
                let next = index.saturating_sub(1);
                state.fill_point_form(reference, next);
            }
        }
    });
    ui.horizontal_wrapped(|ui| {
        if ui
            .add_enabled(
                writable,
                egui::Button::new("Copy the spline for this scene"),
            )
            .on_hover_text(
                "writes the points under a new file name in the mod and points this flight at it, \
                 so other scenes that share the file keep the original",
            )
            .clicked()
        {
            let program = detail_of(state)
                .and_then(|detail| detail.camera.map(|camera| camera.program))
                .unwrap_or_default();
            let flight = state.flight;
            match state.own_spline(reference, &program, flight) {
                Ok(fresh) => {
                    state.notice = Some((false, format!("the scene's own spline is `{fresh}`")));
                }
                Err(error) => state.notice = Some((true, error)),
            }
        }
    });
    ui.label(
        RichText::new(
            "The flight's clock is the program's `since`/`until` window; the spline's own \
             movement length is the file's `SetMovementLength`, not the flight's time.",
        )
        .small()
        .color(WEAK),
    );
}

/// The path of a spline seen from above, with its points; a click selects the nearest point.
///
/// x runs east (right), y north (up); the frame is the points' own bounding box plus a margin, so
/// the view is the spline's shape wherever on the map it sits.
fn path_view(ui: &mut egui::Ui, spline: &spline::Spline, selected: Option<usize>) -> Option<usize> {
    let placed = spline.placed();
    if placed.is_empty() {
        ui.label(
            RichText::new("This spline stores no positions to draw.")
                .small()
                .color(WEAK),
        );
        return None;
    }
    let bounds = path_bounds(&placed, spline)?;
    let width = ui.available_width().max(160.0);
    let (rect, response) = ui.allocate_exact_size(egui::vec2(width, 190.0), egui::Sense::click());
    let painter = ui.painter_at(rect);
    let visuals = ui.visuals().clone();
    painter.rect_filled(rect, 4.0, visuals.extreme_bg_color);
    painter.rect_stroke(
        rect,
        4.0,
        egui::Stroke::new(1.0, visuals.weak_text_color()),
        egui::StrokeKind::Inside,
    );
    let on_screen: Vec<(usize, egui::Pos2)> = placed
        .iter()
        .map(|(index, point)| (*index, project_point(bounds, rect, *point)))
        .collect();
    if on_screen.len() >= 2 {
        painter.add(egui::Shape::line(
            on_screen.iter().map(|(_, at)| *at).collect(),
            egui::Stroke::new(1.5, PATH),
        ));
    }
    // The look-at points: a faint line from the waypoint and a small cross where it aims.
    for (index, point) in spline.points.iter().enumerate() {
        let Some(spline::Look::Position(look)) = point.look else {
            continue;
        };
        let Some((_, at)) = on_screen.iter().find(|(own, _)| *own == index) else {
            continue;
        };
        let aim = project_point(bounds, rect, look);
        painter.line_segment([*at, aim], egui::Stroke::new(0.7, LOOK_LINE));
        painter.line_segment(
            [aim + egui::vec2(-3.0, 0.0), aim + egui::vec2(3.0, 0.0)],
            egui::Stroke::new(1.0, LOOK_LINE),
        );
        painter.line_segment(
            [aim + egui::vec2(0.0, -3.0), aim + egui::vec2(0.0, 3.0)],
            egui::Stroke::new(1.0, LOOK_LINE),
        );
    }
    for (index, at) in &on_screen {
        let chosen = selected == Some(*index);
        painter.circle_filled(
            *at,
            if chosen { 6.0 } else { 4.5 },
            if chosen { SELECTED } else { POINT },
        );
        if chosen {
            painter.circle_stroke(*at, 9.0, egui::Stroke::new(1.5, SELECTED));
        }
        painter.text(
            *at + egui::vec2(7.0, -7.0),
            egui::Align2::LEFT_BOTTOM,
            index.to_string(),
            egui::FontId::proportional(10.0),
            visuals.text_color(),
        );
    }
    let span_x = (bounds.1[0] - bounds.0[0]).max(0.0);
    let span_y = (bounds.1[1] - bounds.0[1]).max(0.0);
    painter.text(
        rect.left_bottom() + egui::vec2(6.0, -4.0),
        egui::Align2::LEFT_BOTTOM,
        format!("{span_x:.0} x {span_y:.0} map units"),
        egui::FontId::proportional(10.0),
        visuals.weak_text_color(),
    );
    if response.clicked() {
        let cursor = response.interact_pointer_pos()?;
        return nearest_point(bounds, rect, &placed, cursor);
    }
    None
}

/// The corner points of a spline's top-down frame: `(min, max)` of x and y, the positions and
/// the look-at points together, padded by 5 %.
fn path_bounds(
    placed: &[(usize, [f64; 3])],
    spline: &spline::Spline,
) -> Option<([f64; 2], [f64; 2])> {
    let mut min_x = f64::INFINITY;
    let mut min_y = f64::INFINITY;
    let mut max_x = f64::NEG_INFINITY;
    let mut max_y = f64::NEG_INFINITY;
    let mut include = |point: [f64; 3]| {
        let [x, y, _] = point;
        min_x = min_x.min(x);
        min_y = min_y.min(y);
        max_x = max_x.max(x);
        max_y = max_y.max(y);
    };
    for (_, point) in placed {
        include(*point);
    }
    for point in &spline.points {
        if let Some(spline::Look::Position(look)) = point.look {
            include(look);
        }
    }
    let all = [min_x, min_y, max_x, max_y];
    if !all.iter().all(|value| value.is_finite()) {
        return None;
    }
    let pad = |low: f64, high: f64| {
        let span = (high - low).max(1.0);
        (low - span * 0.05, high + span * 0.05)
    };
    let (min_x, max_x) = pad(min_x, max_x);
    let (min_y, max_y) = pad(min_y, max_y);
    Some(([min_x, min_y], [max_x, max_y]))
}

/// One world point of the path as a pixel in `rect` (y is north, so it goes up).
fn project_point(bounds: ([f64; 2], [f64; 2]), rect: egui::Rect, point: [f64; 3]) -> egui::Pos2 {
    let span_x = (bounds.1[0] - bounds.0[0]).max(0.5) as f32;
    let span_y = (bounds.1[1] - bounds.0[1]).max(0.5) as f32;
    let margin = 12.0f32;
    let scale = ((rect.width() - 2.0 * margin) / span_x)
        .min((rect.height() - 2.0 * margin) / span_y)
        .max(0.01);
    let center = rect.center();
    let middle_x = ((bounds.0[0] + bounds.1[0]) * 0.5) as f32;
    let middle_y = ((bounds.0[1] + bounds.1[1]) * 0.5) as f32;
    egui::pos2(
        center.x + (point[0] as f32 - middle_x) * scale,
        center.y - (point[1] as f32 - middle_y) * scale,
    )
}

/// The point nearest `cursor` within a few pixels, if any.
fn nearest_point(
    bounds: ([f64; 2], [f64; 2]),
    rect: egui::Rect,
    placed: &[(usize, [f64; 3])],
    cursor: egui::Pos2,
) -> Option<usize> {
    placed
        .iter()
        .map(|(index, point)| {
            let at = project_point(bounds, rect, *point);
            (*index, at.distance(cursor))
        })
        .filter(|(_, distance)| *distance <= 12.0)
        .min_by(|left, right| left.1.total_cmp(&right.1))
        .map(|(index, _)| index)
}

/// The begin transition: the trigger and the setup, read-only.
fn begin_panel(ui: &mut egui::Ui, state: &CinematicState) {
    let Some(scene) = state.cutscenes.get(state.scene) else {
        return;
    };
    egui::CollapsingHeader::new(format!(
        "Begin: {} condition{}, {} action{}",
        scene.begin_conditions.len(),
        crate::ui::widgets::plural_suffix(scene.begin_conditions.len()),
        scene.begin_actions.len(),
        crate::ui::widgets::plural_suffix(scene.begin_actions.len())
    ))
    .id_salt("cin_begin")
    .default_open(false)
    .show(ui, |ui| {
        let source = state.source.as_deref().unwrap_or_default();
        for (title, items) in [
            ("Conditions", &scene.begin_conditions),
            ("Actions", &scene.begin_actions),
        ] {
            ui.label(RichText::new(title).strong());
            for item in items.iter() {
                let text = source
                    .get(item.span.start..item.span.end)
                    .map(|bytes| String::from_utf8_lossy(bytes).into_owned())
                    .unwrap_or_default();
                ui.label(RichText::new(shorten(&text, 200)).monospace().small());
            }
        }
        for note in &scene.notes {
            ui.label(RichText::new(note).small().color(WEAK));
        }
    });
}

/// A script cell number as the map's `u16` cell (a negative or huge number clamps).
fn cell_of(value: f64) -> u16 {
    if !value.is_finite() {
        return 0;
    }
    value.round().clamp(0.0, f64::from(u16::MAX)) as u16
}

/// A number of seconds as the GD steps a key holds (1/10 s, rounded).
fn parse_seconds(text: &str) -> Option<u32> {
    let value = parse_number(text)?;
    if !value.is_finite() || value < 0.0 || value > 3_600.0 {
        return None;
    }
    Some((value * 10.0).round() as u32)
}

/// A decimal number the form holds; a comma is read as the decimal separator.
fn parse_number(text: &str) -> Option<f64> {
    text.trim()
        .replace(',', ".")
        .parse::<f64>()
        .ok()
        .filter(|value| value.is_finite())
}

/// A text shortened at a character boundary.
fn shorten(text: &str, limit: usize) -> String {
    if text.chars().count() <= limit {
        text.to_string()
    } else {
        let cut: String = text.chars().take(limit.saturating_sub(1)).collect();
        format!("{cut}…")
    }
}

#[cfg(test)]
mod tests {
    #![allow(
        clippy::unwrap_used,
        clippy::expect_used,
        clippy::panic,
        clippy::indexing_slicing
    )]

    use super::*;
    use crate::cinematic::model::TrackKind;

    fn corpus_state() -> Option<CinematicState> {
        let install = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty())?;
        let install = PathBuf::from(install);
        let mut state = CinematicState::new();
        state.lua_root = parse::lua_root(&install);
        state.install = install.display().to_string();
        if !state.lua_root.join("script").is_dir() {
            return None;
        }
        Some(state)
    }

    #[test]
    fn a_shipped_script_opens_as_a_timeline() {
        let Some(mut state) = corpus_state() else {
            return;
        };
        state
            .open_script(63, "n0_CutsceneTheBeginning.lua")
            .expect("the Greyfell opening opens");
        let scene = state.scene().expect("the scene");
        assert_eq!(scene.name, "The Beginning");
        let timeline = state.timeline().expect("the timeline");
        assert!(timeline.seconds > 90.0);
        let kinds: Vec<TrackKind> = timeline.tracks.iter().map(|row| row.kind).collect();
        assert!(kinds.contains(&TrackKind::Camera));
        assert!(kinds.contains(&TrackKind::Text));
        assert!(kinds.contains(&TrackKind::Actor(0)));
        assert!(kinds.contains(&TrackKind::Actor(3107)));
        // Every line of the opening sits on the text track, at its step's time.
        let text = timeline
            .tracks
            .iter()
            .find(|row| row.kind == TrackKind::Text)
            .expect("the text track");
        assert!(text.items.len() >= 15, "{} lines", text.items.len());
        assert!(text
            .items
            .windows(2)
            .all(|pair| pair[0].time <= pair[1].time));
    }

    #[test]
    fn the_detail_of_a_line_resolves_its_speech_paths() {
        let Some(mut state) = corpus_state() else {
            return;
        };
        state
            .open_script(63, "n0_CutsceneTheBeginning.lua")
            .expect("the opening opens");
        // The first line of the opening is Rohen's, at step [40].
        let timeline = state.timeline().expect("the timeline");
        let text_track = timeline
            .tracks
            .iter()
            .position(|row| row.kind == TrackKind::Text)
            .expect("the text track");
        state.selection = Some((text_track, 0));
        let detail = detail_of(&state).expect("the detail");
        let say = detail.say.expect("a line");
        assert_eq!(say.speaker, 3107);
        assert!(!say.speech.is_empty());
        assert!(say
            .speech
            .iter()
            .any(|(path, _)| path.contains("cutrohengrf001")));
    }

    #[test]
    fn a_line_of_the_scene_carries_the_speech_file_that_exists() {
        let Some(mut state) = corpus_state() else {
            return;
        };
        state
            .open_script(63, "n0_CutsceneTheBeginning.lua")
            .expect("the opening opens");
        let input = state.scene_input();
        assert!(!input.lines.is_empty());
        // Rohen's first line (`cutrohengrf001`) resolves to the corpus's own mp3.
        let resolved: Vec<&player::Line> = input
            .lines
            .iter()
            .filter(|line| line.speech.is_some())
            .collect();
        assert!(!resolved.is_empty(), "no line resolves a speech file");
        for line in &resolved {
            let path = line.speech.as_ref().expect("the speech path");
            assert!(path.is_file(), "{}", path.display());
            assert!(path.to_string_lossy().to_lowercase().ends_with(".mp3"));
        }
        assert!(resolved.iter().any(|line| line
            .speech
            .as_ref()
            .is_some_and(|path| path.to_string_lossy().contains("cutrohengrf001"))));
    }

    /// The animation steps of a scene reach the scene view: `TalkAnimPlay`/`TalkAnimStop` become
    /// the actor's talking window (CUTSCENE-01-21).
    #[test]
    fn the_animation_steps_reach_the_scene_view() {
        let Some(mut state) = corpus_state() else {
            return;
        };
        // The death scene spells both steps (the corpus's one pair outside the test scene).
        if state
            .open_script(32, "n3024_CutsceneSartariusDeath.lua")
            .is_err()
        {
            println!("skip: the scene is absent");
            return;
        }
        let input = state.scene_input();
        assert!(
            input.animations.iter().any(|anim| anim.talking),
            "the scene's TalkAnimPlay step is read"
        );
        assert!(input.animations.iter().any(|anim| !anim.talking));
        let play = input
            .animations
            .iter()
            .find(|anim| anim.talking)
            .expect("the play");
        assert_eq!(play.npc, 4461);
    }

    #[test]
    fn a_form_field_reads_seconds_and_decimals() {
        assert_eq!(parse_seconds("2"), Some(20));
        assert_eq!(parse_seconds("2.05"), Some(21));
        assert_eq!(parse_seconds("1,5"), Some(15));
        assert_eq!(parse_seconds("-1"), None);
        assert_eq!(parse_seconds("abc"), None);
        assert_eq!(parse_number("46.5"), Some(46.5));
    }

    /// The cursor section's form: only the ticked fields are written, a field that is not a
    /// number refuses the edit, and an empty form writes nothing.
    #[test]
    fn the_cursor_form_spells_the_calls_it_ticks() {
        assert!(cursor_edit(None, None, None).is_err());
        assert!(cursor_edit(Some("abc"), None, None).is_err());
        assert!(cursor_edit(None, Some("1"), Some("x")).is_err());
        match cursor_edit(Some("12.5"), None, Some("0.5")) {
            Ok(spline::Edit::Cursor {
                length,
                correction,
                slowdown,
            }) => {
                assert_eq!(length, Some(12.5));
                assert_eq!(correction, None);
                assert_eq!(slowdown, Some(0.5));
            }
            other => panic!("a cursor edit, got {other:?}"),
        }
        // The edit reaches a spline file and reads back.
        let source = b"-- Motion Spline Script:\n   Camera:MotionSpline_Reset()\n";
        let edit = cursor_edit(None, Some("3.5"), None).expect("the correction");
        let written = spline::apply(source, &edit).expect("the edit applies");
        let read = spline::parse(&written).expect("the written file parses");
        assert_eq!(read.correction, Some(3.5));
        assert_eq!(read.slowdown, None);
    }

    /// The panel runs headless over a real install: two frames with the Greyfell opening open and
    /// a line selected (the script list, the timeline painter, the detail and the begin panel are
    /// all laid out). A smoke test, not a picture: the lead looks at the windowed capture, which
    /// needs the shell's Cinematics arm.
    #[test]
    fn the_panel_lays_out_over_the_install() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
            println!("skip: the corpus is absent");
            return;
        };
        let mut state = CinematicState::new();
        // The scene view would open Greyfell's 512 x 512 map (and its textures) for a layout
        // smoke test; the map is looked at in the windowed capture instead.
        state.player.set_auto_map(false);
        state.load(Path::new(&install));
        state.follow_load_blocking();
        assert!(
            !state.files.is_empty(),
            "the install's cutscene scripts are listed"
        );
        state
            .open_script(63, "n0_CutsceneTheBeginning.lua")
            .expect("the Greyfell opening opens");
        let timeline = state.timeline().expect("the timeline");
        let text = timeline
            .tracks
            .iter()
            .position(|row| row.kind == TrackKind::Text)
            .expect("the text track");
        state.selection = Some((text, 0));
        assert!(detail_of(&state).is_some());
        let context = egui::Context::default();
        for _ in 0..2 {
            let mut output = context.run_ui(egui::RawInput::default(), |ui| show(ui, &mut state));
            // The test has no painter to upload the font atlas; drop the delta explicitly.
            output.textures_delta.clear();
        }
    }

    #[test]
    fn the_spline_path_projects_its_points_and_picks_the_nearest() {
        let rect = egui::Rect::from_min_size(egui::pos2(0.0, 0.0), egui::vec2(200.0, 100.0));
        let bounds = ([0.0f64, 0.0f64], [100.0f64, 50.0f64]);
        let placed = [
            (0usize, [10.0, 10.0, 5.0]),
            (1, [50.0, 25.0, 5.0]),
            (2, [90.0, 40.0, 5.0]),
        ];
        // x runs east, y north: the first point is left and low, the last right and high.
        let first = project_point(bounds, rect, placed[0].1);
        let last = project_point(bounds, rect, placed[2].1);
        assert!(
            rect.contains(first) && rect.contains(last),
            "{first:?} {last:?}"
        );
        assert!(first.x < last.x, "{first:?} {last:?}");
        assert!(first.y > last.y, "north is up: {first:?} {last:?}");
        // A click on a point picks it; a click far from every point picks nothing.
        for (index, point) in placed {
            let at = project_point(bounds, rect, point);
            assert_eq!(nearest_point(bounds, rect, &placed, at), Some(index));
        }
        assert_eq!(
            nearest_point(
                bounds,
                rect,
                &placed,
                rect.left_top() + egui::vec2(1.0, 1.0)
            ),
            None
        );
    }

    /// The spline panel over the Greyfell opening's first flight: the path view, the point list
    /// and the point form are laid out with a point selected, headless.
    #[test]
    fn the_spline_panel_draws_and_selects_a_point() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
            return;
        };
        let mut state = CinematicState::new();
        state.load(Path::new(&install));
        state.follow_load_blocking();
        state
            .open_script(63, "n0_CutsceneTheBeginning.lua")
            .expect("the Greyfell opening opens");
        state
            .apply_step("select=camera")
            .expect("the camera track has an action");
        state.apply_step("flight=0").expect("the flight is read");
        state
            .apply_step("point=1")
            .expect("the spline's second point");
        assert_eq!(state.spline_point, Some(1));
        assert_eq!(state.point_y, "327.362");
        let reference = state
            .current_flight_file()
            .expect("the flight names a spline");
        assert!(state
            .splines
            .get(&reference)
            .and_then(|entry| entry.spline.as_ref())
            .is_some_and(|spline| spline.points.len() == 4));
        let context = egui::Context::default();
        let mut output = context.run_ui(egui::RawInput::default(), |ui| {
            spline_panel(ui, &mut state);
        });
        output.textures_delta.clear();
        // The cursor section's form is filled from the file the panel shows.
        assert_eq!(state.cursor_for.as_deref(), Some(reference.as_str()));
        let model = state
            .splines
            .get(&reference)
            .and_then(|entry| entry.spline.clone())
            .expect("the spline");
        assert_eq!(state.cursor_length_set, model.movement_length.is_some());
        assert_eq!(state.cursor_correction_set, model.correction.is_some());
        assert_eq!(state.cursor_slowdown_set, model.slowdown.is_some());
        // The step vocabulary reports what is not there instead of guessing.
        assert!(state.apply_step("point=9").is_err());
        assert!(state.apply_step("select=odd").is_err());
        assert!(state.apply_step("scene=99").is_err());
    }

    /// A scene's own camera, end to end: the program copy and the spline copy land in the mod and
    /// the scene names them, while the shared program keeps its own text.
    #[test]
    fn a_scene_gets_its_own_program_and_spline_in_the_mod() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
            return;
        };
        let dir =
            std::env::temp_dir().join(format!("openforce-cinematic-own-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the temp mod folder");
        let mut state = CinematicState::new();
        state.load(Path::new(&install));
        state.follow_load_blocking();
        state.set_mod_dir(Some(&dir));
        state
            .open_script(63, "n0_CutsceneTheBeginning.lua")
            .expect("the Greyfell opening opens");
        state
            .apply_step("select=camera")
            .expect("the camera track has an action");
        state.apply_step("flight=0").expect("the flight is read");
        let camera = detail_of(&state)
            .and_then(|detail| detail.camera)
            .expect("a camera action");
        let program = camera.program.clone();
        let own = state
            .own_program(&program)
            .expect("the scene's own program");
        assert!(own.starts_with(&program), "{own}");
        // The copy is defined in the mod's script and this scene names it alone.
        let written = std::fs::read(
            dir.join("script")
                .join("p63")
                .join("n0_CutsceneTheBeginning.lua"),
        )
        .expect("the mod's script");
        let sites = parse::programs(&written);
        assert!(sites.contains_key(&own), "the copy is defined");
        assert_eq!(
            sites.get(&own).map(|site| site.flights.len()),
            sites.get(&program).map(|site| site.flights.len())
        );
        let reference = state
            .current_flight_file()
            .expect("the flight still names a spline");
        state.flight = 0;
        let camera = detail_of(&state)
            .and_then(|detail| detail.camera)
            .expect("the copied program is the scene's camera action");
        assert_eq!(camera.program, own);
        let fresh = state
            .own_spline(&reference, &camera.program, 0)
            .expect("the scene's own spline");
        assert!(fresh.ends_with("_scene1.lua"), "{fresh}");
        let (_, copy) = spline::read(&dir, &fresh).expect("the copy reads");
        assert_eq!(copy.points.len(), 4);
        // The copied program names the new file; the shared one keeps the old reference.
        let updated = std::fs::read(
            dir.join("script")
                .join("p63")
                .join("n0_CutsceneTheBeginning.lua"),
        )
        .expect("the mod's script after the spline copy");
        let sites = parse::programs(&updated);
        let slash = |text: &str| text.replace('\\', "/");
        assert!(sites
            .get(&own)
            .is_some_and(|site| site
                .flights
                .iter()
                .any(|flight| slash(&flight.file) == slash(&fresh))));
        assert!(sites.get(&program).is_some_and(|site| site
            .flights
            .iter()
            .all(|flight| slash(&flight.file) != slash(&fresh))));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The "New cutscene" picker offers every platform the scripts name and every campaign map
    /// the editor can find; a map only the project's mod holds is in the list (EDT-14).
    #[test]
    fn the_cutscene_map_picker_includes_a_mods_map() {
        let dir = std::env::temp_dir().join(format!("sf-cin-maps-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let install = dir.join("install");
        let mod_dir = dir.join("mod");
        for (root, platform) in [(&install, 63u32), (&mod_dir, 777)] {
            let file = root
                .join("map")
                .join("Campaign")
                .join(format!("p{platform}.map"));
            std::fs::create_dir_all(file.parent().expect("a folder")).expect("a folder");
            std::fs::write(&file, b"map").expect("a map file");
        }
        let row = |id: u32, file: &str| {
            let mut row = vec![0u8; 71];
            row[0..4].copy_from_slice(&id.to_le_bytes());
            row[4] = 1;
            let bytes = file.as_bytes();
            let len = bytes.len().min(63);
            row[5..5 + len].copy_from_slice(&bytes[..len]);
            row
        };
        let files = vec![ScriptFile {
            platform: 63,
            name: "n0_CutsceneA.lua".to_string(),
            cutscenes: 1,
        }];
        // Without the campaign table, only the script's platform is known.
        assert_eq!(cutscene_maps(&files, None), vec![63]);
        // With it, the install's map and the map only the mod has are both offered.
        let payload = [row(63, "Campaign\\p63"), row(777, "Campaign\\p777")].concat();
        let database =
            sf_data::Database::parse(&crate::dbedit::model::testutil::cff(&[(2052, 1, payload)]))
                .expect("the fixture parses");
        let data = CampaignData::from_database(database, &install, Some(&mod_dir), Vec::new());
        assert_eq!(cutscene_maps(&files, Some(&data)), vec![63, 777]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// EDAUD-46 review: a cutscene read whose thread dies without a result (a panic included)
    /// is never mistaken for one still running — the job is cleared and the section says why.
    #[test]
    fn a_panicking_cutscene_read_clears_its_job_and_says_so() {
        let mut state = CinematicState::new();
        state.load_job = Some(crate::background::Job::start(
            "Loading the cutscenes",
            |_: &_| -> CutsceneLoad {
                panic!("the cutscene read blew up");
            },
        ));
        for _ in 0..500 {
            state.follow_load();
            if state.load_job().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(state.load_job().is_none(), "the failed slot is cleared");
        let (is_error, text) = state.notice.as_ref().expect("the section says why");
        assert!(is_error);
        assert!(text.contains("the cutscene read failed"), "{text}");
        assert!(text.contains("panic"), "{text}");
    }

    /// EDAUD-46 review: an edit made while the cutscene read ran refuses the read's result —
    /// the read would replace the cutscene the user opened meanwhile.
    #[test]
    fn a_cutscene_read_is_refused_when_the_section_was_edited_while_it_read() {
        let mut state = CinematicState::new();
        let before: (Option<(u32, String)>, bool) = (None, false);
        state.load_job = Some(crate::background::Job::start(
            "Loading the cutscenes",
            move |_: &_| -> CutsceneLoad {
                (
                    before,
                    std::path::PathBuf::from("Z:/elsewhere"),
                    Vec::new(),
                    Err("nothing to read".to_string()),
                )
            },
        ));
        // An edit while it reads: a cutscene is opened (the open one is what the read would
        // replace).
        state.open = Some((63, "n0_CutsceneA.lua".to_string()));
        for _ in 0..500 {
            state.follow_load();
            if state.load_job().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(state.load_job().is_none(), "the result was taken");
        let (is_error, text) = state.notice.as_ref().expect("the section says why");
        assert!(is_error);
        assert!(text.contains("refused"), "{text}");
        assert_eq!(
            state.open.as_ref().map(|(_, name)| name.as_str()),
            Some("n0_CutsceneA.lua"),
            "the opened cutscene survives the refused read"
        );
    }
}
