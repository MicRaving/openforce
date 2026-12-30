// SPDX-License-Identifier: GPL-3.0-or-later
//! The particle editor's panel: the install, the effect being edited, its tree, its parameters,
//! the live preview, saving and the spell line a saved effect is given to.
//!
//! The panel is one free function over its own state ([`show`]); the shell owns the window, the
//! tabs and the panels around it. Everything it reads is the install's own data ([`Art`] over
//! `GameData.cff` and the effect scripts) and everything it writes goes into the project's mod
//! folder through [`super::lua`], which verifies the file by loading it again.
//!
//! The panel also lists what the mod itself defines or changes ([`super::mod_effects`]) and
//! assigns an effect to a spell line through a dialog ([`super::assign`]). Every edit and every
//! assignment is one step of the project History (`Owner::Effect`, EDITOR-HISTORY).
//!
//! A scripted run reaches the same state through [`ParticlesState::apply_step`]
//! (`particles:install=…;particles:copy=FireBurst;particles:play`), so a capture can show a
//! shipped effect copied or a new one playing without a person at the keyboard.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use egui::RichText;
use sf_render::effects::library::Element;
use sf_render::effects::EffectLibrary;
use sf_render::Art;

use crate::luadata::{cue as lua_cue, sources as lua_sources};
use crate::ui::history::{Hook, Owner, Step};
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, BadgeTone, ButtonKind, ListRow, PaneSide};

use super::assign::{self, AssignDialog, LineRow};
use super::doc::FxDoc;
use super::history::{CueStep, Entry, History};
use super::lua;
use super::mod_effects::{self, ModEffects};
use super::params::{params, ParamsState};
use super::preview::Preview;
use super::tree::{self, Selection};

const ERROR: egui::Color32 = crate::ui::style::EMBER_FORGE.error;
const OK: egui::Color32 = crate::ui::style::EMBER_FORGE.ok;
const HINT: egui::Color32 = crate::ui::style::EMBER_FORGE.accent;

/// The room the preview's controls take above the picture, and the picture's height range.
const PREVIEW_CONTROLS: f32 = 112.0;
const PREVIEW_SMALLEST: f32 = 160.0;

/// How many names the copy-effect picker shows before it says how many it hid.
const PICKER_RESULTS: usize = 60;
const PREVIEW_LARGEST: f32 = 260.0;

/// The install's effects: the library the shipped scripts build, the database the UI's own art
/// handle opens over, the mesh names its elements use and the names an effect can be copied by.
/// The art itself stays on the UI thread (EDAUD-46): its streaming state is not `Send`, so the
/// load's thread builds the library over its own mount and drops it.
struct Shipped {
    library: EffectLibrary,
    /// The loaded database, for the UI's own art handle (`Self::shipped_art`).
    db: sf_data::Database,
    /// Every mesh name a shipped effect's elements draw, sorted.
    catalog: Vec<String>,
    /// Every effect name the library resolves, sorted (from the spell cues' registrations and the
    /// script effects), for the copy picker.
    names: Vec<String>,
    /// The spell lines the assign dialog offers.
    lines: Vec<LineRow>,
}

/// The particle editor's state.
pub struct ParticlesState {
    /// The install folder, as the panel shows it.
    install: String,
    /// The mod folder the written effect goes into (set by the shell from the project).
    mod_dir: String,
    /// The official Lua text the mod's copy is patched from.
    lua_root: String,
    shipped: Option<Result<Shipped, String>>,
    /// The install's art handle, opened once on the UI thread for the preview and the writes
    /// (EDAUD-46): the load's thread builds the library over its own mount.
    art: Option<Rc<Art>>,
    /// The effects load running off the UI thread (EDAUD-46).
    load_job: Option<crate::background::Job<Result<Shipped, String>>>,
    doc: Option<FxDoc>,
    /// What the user sees as the effect's name (the document's name follows it).
    name: String,
    /// The text the copy picker filters effect names by.
    copy_search: String,
    /// The text the "Your mod's effects" pane filters its rows by (EDAUD-12).
    mod_search: String,
    /// A Find or Rename command asked to focus the effect's name or the copy search (EDAUD-29).
    focus_name: bool,
    focus_search: bool,
    /// The effect document's save-validation error, cached by revision.
    problem_cache: Option<(u64, Option<String>)>,
    selection: Selection,
    params: ParamsState,
    pub preview: Preview,
    /// Bumped on every edit; the preview rebuilds what it must.
    revision: u64,
    /// The undo journal: the document before each edit (a drag or a typed name is one step).
    history: History,
    dirty: bool,
    /// The spell line and the record type a saved effect is given to.
    pub(super) cue_line: u32,
    pub(super) cue_field: String,
    /// The effect the assign dialog chose; `None` means the effect being edited.
    pub(super) cue_effect: Option<String>,
    /// The assign dialog, when it is open.
    pub(super) assign: Option<AssignDialog>,
    /// What the mod itself defines and changes, and whether it must be read again.
    mod_effects: ModEffects,
    mod_stale: bool,
    /// The edits waiting for the project History.
    steps: Hook,
    notice: Option<(bool, String)>,
    /// A second effect the user asked to open while the editor holds unsaved changes
    /// (EDAUD-05): the shell raises the save-first question, then this opens.
    pending_open: Option<String>,
    /// Whether the one automatic load from `SPELLFORCE_INSTALL` was tried.
    autoload: bool,
    /// The library read failed or was abandoned (EDAUD-46 review): the pending Show in
    /// Effects asks so, instead of waiting for a library that will not come.
    read_lost: bool,
}

impl Default for ParticlesState {
    fn default() -> Self {
        ParticlesState::new()
    }
}

impl ParticlesState {
    pub fn new() -> ParticlesState {
        let install = std::env::var("SPELLFORCE_INSTALL").unwrap_or_default();
        let lua_root = if install.is_empty() {
            String::new()
        } else {
            lua_sources::root(Path::new(install.trim()))
                .display()
                .to_string()
        };
        ParticlesState {
            install,
            mod_dir: String::new(),
            lua_root,
            shipped: None,
            art: None,
            load_job: None,
            doc: None,
            name: String::new(),
            copy_search: String::new(),
            mod_search: String::new(),
            focus_name: false,
            focus_search: false,
            problem_cache: None,
            selection: Selection::Object(0),
            params: ParamsState::default(),
            preview: Preview::new(),
            revision: 0,
            history: History::new(),
            dirty: false,
            cue_line: 1,
            cue_field: "hit".to_string(),
            cue_effect: None,
            assign: None,
            mod_effects: ModEffects::default(),
            mod_stale: true,
            steps: Hook::new(),
            notice: None,
            pending_open: None,
            autoload: false,
            read_lost: false,
        }
    }

    /// The mod folder the effect is written into (the project's folder).
    ///
    /// The list of the mod's effects is read again afterwards: another editor may have written
    /// the mod's files since (the Spells view writes cues).
    pub fn set_mod_dir(&mut self, dir: &Path) {
        self.mod_dir = dir.display().to_string();
        self.mod_stale = true;
    }

    /// The game folder the editor reads (Settings: Project, Game folder).
    pub fn set_install(&mut self, dir: &Path) {
        self.install = dir.display().to_string();
    }

    /// Load `<install>/data/GameData.cff`, the install's art and the effect library the shipped
    /// scripts build. The reads run off the UI thread (EDAUD-46): the thread opens its own art
    /// mount for the library build and drops it; the preview's art opens on the UI when the
    /// result is applied.
    pub fn load(&mut self, install: &Path) {
        self.install = install.display().to_string();
        self.autoload = true;
        self.read_lost = false;
        self.lua_root = lua_sources::root(install).display().to_string();
        self.art = None;
        let folder = install.to_path_buf();
        let lua_root = self.lua_root.clone();
        self.load_job = Some(crate::background::Job::start(
            "Loading the game's effects",
            move |report| {
                report.step("reading GameData.cff");
                let build = (|| -> Result<Shipped, String> {
                    let db = sf_data::Database::load(
                        &crate::install::data_dir(&folder).join("GameData.cff"),
                    )
                    .map_err(|e| format!("{}: {e}", folder.display()))?;
                    report.step("reading the effect library over the install's paks");
                    let art = sf_render::Art::open(&folder, &db).map_err(|e| e.to_string())?;
                    let library = EffectLibrary::load(&|path: &str| art.read(path))?;
                    let mut catalog: BTreeSet<String> = BTreeSet::new();
                    for object in 0..library.objects.len() {
                        catalog.extend(library.meshes_of(object));
                    }
                    let mut names: BTreeSet<String> =
                        library.script_effect_names().keys().cloned().collect();
                    for relative in [lua_sources::EFFECT_REGISTER] {
                        let text = std::fs::read(Path::new(&lua_root).join(relative)).ok();
                        if let Some(text) = text {
                            for reg in lua_cue::registrations(&text).unwrap_or_default() {
                                if let Some(name) = reg.name {
                                    names.insert(name);
                                }
                            }
                        }
                    }
                    names.retain(|name| library.named(name).is_some());
                    let lines = assign::line_rows(db.clone());
                    Ok(Shipped {
                        library,
                        db,
                        catalog: catalog.into_iter().collect(),
                        names: names.into_iter().collect(),
                        lines,
                    })
                })();
                build
            },
        ));
    }

    /// Apply the effects load's result when its thread has ended (EDAUD-46). A thread that
    /// never started or died without a result (a panic included) clears the job and says so
    /// (EDAUD-46 review).
    pub fn follow_load(&mut self) {
        let Some(job) = self.load_job.as_mut() else {
            return;
        };
        match job.poll() {
            crate::background::Polled::Running => {}
            crate::background::Polled::Failed(failure) => {
                self.load_job = None;
                self.read_lost = true;
                self.notice = Some((
                    true,
                    format!("the effects read failed: {}", failure.describe()),
                ));
            }
            crate::background::Polled::Done(loaded) => {
                self.load_job = None;
                self.apply_load(loaded);
            }
        }
    }

    /// Wait for the load's thread and apply its result: the scripted `particles:install=` step
    /// uses this, so the run's next steps (copy, play) see the library (EDAUD-46).
    pub fn follow_load_blocking(&mut self) {
        let Some(job) = self.load_job.take() else {
            return;
        };
        match job.finish() {
            Some(loaded) => self.apply_load(loaded),
            None => self.read_lost = true,
        }
    }

    pub fn cancel_load(&mut self) {
        if let Some(job) = self.load_job.as_mut() {
            job.cancel();
        }
        self.load_job = None;
        self.read_lost = true;
    }

    /// The library read's status line for the shell's bar (EDAUD-46); the state type is private, so
    /// the line is what is shared.
    pub fn load_job_line(&self) -> Option<String> {
        self.load_job.as_ref().map(crate::background::Job::line)
    }

    /// Whether the library read failed or was abandoned since its thread ran (EDAUD-46
    /// review): the pending Show in Effects is answered with a message instead of waiting for
    /// a library that will not come.
    pub fn read_lost(&self) -> bool {
        self.read_lost
    }

    /// A new request tries the read again: an older read's failure does not answer it.
    pub fn forget_lost_read(&mut self) {
        self.read_lost = false;
    }

    fn apply_load(&mut self, loaded: Result<Shipped, String>) {
        self.mod_stale = true;
        match loaded {
            Ok(shipped) => {
                let count = shipped.names.len();
                self.shipped = Some(Ok(shipped));
                self.notice = Some((
                    false,
                    format!(
                        "{count} shipped effect{} can be copied; start fresh or copy one",
                        crate::ui::widgets::plural_suffix(count)
                    ),
                ));
            }
            Err(error) => {
                self.read_lost = true;
                self.shipped = Some(Err(error.clone()));
                self.notice = Some((true, error));
            }
        }
    }

    /// The install's art handle, opened once on the UI thread (EDAUD-46): the preview's meshes
    /// and the mod's effect writes read through it.
    fn shipped_art(&mut self) -> Option<Rc<Art>> {
        if self.art.is_none() {
            let shipped = self.shipped()?;
            let install = PathBuf::from(self.install.trim());
            let art = crate::install::open_art(&install, &shipped.db).ok()?;
            self.art = Some(Rc::new(art));
        }
        self.art.clone()
    }

    /// The shipped side, when it loaded.
    fn shipped(&self) -> Option<&Shipped> {
        match self.shipped.as_ref() {
            Some(Ok(shipped)) => Some(shipped),
            _ => None,
        }
    }

    /// Start a new effect: one billboard particle, looping.
    pub fn new_effect(&mut self) {
        let mesh = self
            .shipped()
            .and_then(|shipped| shipped.catalog.first().cloned());
        let doc = FxDoc::scratch("NewEffect", mesh.as_deref());
        self.take_document(doc, "a new effect");
        self.notice = Some((
            false,
            "a new effect: 12 particles, one looping second; add elements and tracks".to_string(),
        ));
    }

    /// Whether an effect is open (the Duplicate command's check).
    pub fn has_open_effect(&self) -> bool {
        self.doc.is_some()
    }

    /// Duplicate the effect being edited (the Duplicate command, EDAUD-18): a copy of its whole
    /// tree under `<name>Copy`, one undo step.
    pub fn duplicate_effect(&mut self) {
        let (doc_name, copy) = match self.doc.as_ref() {
            Some(doc) => {
                let mut copy = doc.clone();
                copy.name = format!("{}Copy", doc.name);
                let objects = copy.objects.len();
                let tracks = copy.tracks.len();
                let notice = format!(
                    "duplicated '{}': {objects} object{}, {tracks} track{}",
                    doc.name,
                    crate::ui::widgets::plural_suffix(objects),
                    crate::ui::widgets::plural_suffix(tracks)
                );
                (doc.name.clone(), (copy, notice))
            }
            None => {
                self.notice = Some((true, "no effect is open to duplicate".to_string()));
                return;
            }
        };
        let (copy, notice) = copy;
        self.take_document(copy, &format!("duplicated '{doc_name}'"));
        self.notice = Some((false, notice));
    }

    /// Copy a shipped effect by name into the editor.
    pub fn copy_effect(&mut self, name: &str) {
        let Some(shipped) = self.shipped() else {
            self.notice = Some((true, "load an install first".to_string()));
            return;
        };
        let Some(object) = shipped.library.named(name) else {
            self.notice = Some((true, format!("'{name}' is not an effect of the library")));
            return;
        };
        let Some(doc) = FxDoc::from_library(&shipped.library, object, format!("{name}Copy")) else {
            self.notice = Some((true, format!("'{name}' does not copy")));
            return;
        };
        let objects = doc.objects.len();
        let tracks = doc.tracks.len();
        self.take_document(doc, &format!("copied '{name}'"));
        self.notice = Some((
            false,
            format!(
                "copied '{name}': {objects} object{}, {tracks} track{}",
                crate::ui::widgets::plural_suffix(objects),
                crate::ui::widgets::plural_suffix(tracks)
            ),
        ));
    }

    /// Copy the effect a spell line's record type registers (`kGdEffect*`).
    pub fn copy_cue(&mut self, line: u32, kind: u32) {
        let Some(shipped) = self.shipped() else {
            self.notice = Some((true, "load an install first".to_string()));
            return;
        };
        // The cue's name from the registration text (the mod's own copy when it has one).
        let relative = lua_sources::EFFECT_REGISTER;
        let root = PathBuf::from(self.lua_root.trim());
        let mod_dir = PathBuf::from(self.mod_dir.trim());
        let text = crate::staged::read(&mod_dir.join(relative))
            .or_else(|| crate::staged::read(&root.join(relative)));
        let Some(text) = text else {
            self.notice = Some((true, "no effect registrations found".to_string()));
            return;
        };
        let found = lua_cue::registrations(&text)
            .unwrap_or_default()
            .into_iter()
            .find(|reg| reg.line == line && reg.kind == kind && reg.editable)
            .and_then(|reg| reg.name);
        match found {
            Some(name) => self.copy_effect(&name),
            None => {
                let _ = shipped;
                self.notice = Some((
                    true,
                    format!("no effect is registered for line {line}'s record type {kind}"),
                ));
            }
        }
    }

    /// Take a document on: the panels and the preview follow it. Replacing an effect is one
    /// undoable step, and the preview frames the new effect.
    fn take_document(&mut self, doc: FxDoc, step: &str) {
        if let Some(previous) = self.doc.take() {
            self.history.record_step(previous);
            self.steps.note(Owner::Effect, step);
        }
        self.name = doc.name.clone();
        self.doc = Some(doc);
        self.selection = Selection::Object(0);
        self.revision = self.revision.wrapping_add(1);
        self.dirty = false;
        self.preview.reset();
        if let Some(doc) = self.doc.as_ref() {
            self.preview.frame(doc);
        }
    }

    /// Take back the last edit. `false` when there is nothing to undo.
    pub fn undo(&mut self) -> bool {
        self.step_history(false)
    }

    /// Make the last undone edit again. `false` when there is nothing to redo.
    pub fn redo(&mut self) -> bool {
        self.step_history(true)
    }

    /// Whether an undo would change something.
    pub fn can_undo(&self) -> bool {
        self.history.can_undo()
    }

    /// Whether a redo would change something.
    pub fn can_redo(&self) -> bool {
        self.history.can_redo()
    }

    /// The edits made since the last drain, for the project History.
    pub fn take_steps(&mut self) -> Vec<Step> {
        self.steps.take()
    }

    /// Move one step back (`redo` false) or forward (`redo` true): the document, or a spell cue.
    fn step_history(&mut self, redo: bool) -> bool {
        let entry = if redo {
            self.history.next_redo()
        } else {
            self.history.next_undo()
        };
        let cue = match entry {
            Some(Entry::Cue(step)) => Some(step.clone()),
            Some(Entry::Doc(_)) => None,
            None => return false,
        };
        if let Some(step) = cue {
            // The file first: a refused write leaves the step where it was.
            if let Err(error) = self.put_cue(&step, redo) {
                self.notice = Some((true, error));
                return false;
            }
        }
        let next = if redo {
            self.history.redo(self.doc.as_ref())
        } else {
            self.history.undo(self.doc.as_ref())
        };
        match next {
            Some(Entry::Doc(doc)) => {
                // The name follows the document: a text field must not write the old name back.
                self.name = doc.name.clone();
                self.doc = Some(*doc);
                self.revision = self.revision.wrapping_add(1);
                self.dirty = true;
            }
            Some(Entry::Cue(_)) => {}
            None => return false,
        }
        self.notice = Some((
            false,
            if redo {
                "redid the last edit".to_string()
            } else {
                "undid the last edit".to_string()
            },
        ));
        true
    }

    /// Put a cue step's register file back (`redo` false) or make it again. When nobody else wrote
    /// the file since, it becomes exactly what it was (a copy the assignment made is dropped);
    /// otherwise only the step's own field is patched, so a later cue of another line stays.
    fn put_cue(&mut self, step: &CueStep, redo: bool) -> Result<(), String> {
        if self.mod_dir.trim().is_empty() {
            return Err("the project has no mod folder".to_string());
        }
        let path = Path::new(self.mod_dir.trim()).join(lua_sources::EFFECT_REGISTER);
        let current = crate::staged::read(&path);
        let after = Some(step.after.clone());
        let (from, to, name) = if redo {
            (&step.before, &after, Some(&step.new))
        } else {
            (&after, &step.before, step.old.as_ref())
        };
        if current == *from {
            crate::staged::revert(&path, to.as_deref())?;
        } else {
            let (Some(name), Some(current)) = (name, current) else {
                return Err(format!(
                    "line {}'s {} changed since and had no effect before: change it in the \
                     Spells editor",
                    step.line, step.field
                ));
            };
            let patched = lua_cue::apply(&current, step.line, step.field, name)?;
            crate::staged::write(&path, &patched)?;
        }
        self.mod_stale = true;
        Ok(())
    }

    /// Journal one frame: `before` is the document the frame began with and `continuing` says
    /// whether a gesture is still in progress (see [`History::note`]).
    fn journal_frame(&mut self, before: Option<FxDoc>, continuing: bool) {
        let changed = self.doc != before;
        let name = match (&before, &self.doc) {
            (Some(before), Some(after)) if changed => Some(describe(before, after)),
            _ => None,
        };
        if self.history.note(before, changed, continuing) {
            if let Some(name) = name {
                self.steps.note(Owner::Effect, name);
            }
        }
    }

    /// Whether an effect edit waits for Save.
    pub fn has_unsaved(&self) -> bool {
        self.dirty
    }

    /// Write the effect into the mod, load it back and compare.
    pub fn save(&mut self) -> Result<(), String> {
        if self.shipped().is_none() {
            return Err(
                "load an install first: the mod's script is patched from its text".to_string(),
            );
        }
        // The write reads the effect's meshes through the install's art (the UI's own handle).
        let art = self
            .shipped_art()
            .ok_or_else(|| "load an install first: the install's art is not open".to_string())?;
        let Some(shipped) = self.shipped.as_ref().and_then(|s| s.as_ref().ok()) else {
            return Err(
                "load an install first: the mod's script is patched from its text".to_string(),
            );
        };
        let Some(doc) = self.doc.as_ref() else {
            return Err("there is no effect to write".to_string());
        };
        let mod_dir = PathBuf::from(self.mod_dir.trim());
        if self.mod_dir.trim().is_empty() {
            return Err("save the project first: the effect goes into its mod folder".to_string());
        }
        let root = PathBuf::from(self.lua_root.trim());
        let written = lua::write_and_verify(&art, &mod_dir, &root, doc, Some(&shipped.library))?;
        self.dirty = false;
        self.mod_stale = true;
        self.notice = Some((
            false,
            format!(
                "wrote '{}' into your mod's {} ({} bytes; reads back as {} object{})",
                written.name,
                lua::EFFECT_TESTS,
                written.bytes,
                written.reloaded.0,
                crate::ui::widgets::plural_suffix(written.reloaded.0)
            ),
        ));
        Ok(())
    }

    /// The effect the assignment gives: the dialog's choice, else the effect being edited.
    pub(super) fn chosen_effect(&self) -> Option<String> {
        self.cue_effect
            .clone()
            .or_else(|| self.doc.as_ref().map(|doc| doc.name.clone()))
    }

    /// Give an effect to a spell line's record type (`SpellEffect{...}` in the mod's register
    /// file): one project History step, held for the one Save. An effect being edited that the mod
    /// does not hold yet (or holds in an older state) is saved into the mod first.
    pub fn assign_cue(&mut self) -> Result<(), String> {
        let Some(effect) = self.chosen_effect() else {
            return Err("there is no effect to assign".to_string());
        };
        if self.mod_dir.trim().is_empty() {
            return Err("save the project first: the cue goes into its mod folder".to_string());
        }
        let field = lua_cue::FIELDS
            .iter()
            .find(|(name, _)| *name == self.cue_field)
            .map(|(name, kind)| (*name, *kind));
        let Some((field, kind)) = field else {
            return Err(format!("'{}' is not an effect field", self.cue_field));
        };
        let line = self.cue_line;
        let mod_dir = PathBuf::from(self.mod_dir.trim());
        let root = PathBuf::from(self.lua_root.trim());
        let relative = lua_sources::EFFECT_REGISTER;
        let (_, base, _) = lua_sources::read_base(&mod_dir, &root, relative)?;
        // A line the table cannot take is refused before anything is written.
        lua_cue::apply(&base, line, field, &effect)?;
        let old = lua_cue::lookup(&base, line, kind)?;
        if old.as_deref() == Some(effect.as_str()) {
            return Err(format!("line {line}'s {field} already names '{effect}'"));
        }
        self.refresh_mod();
        let editing = self.doc.as_ref().is_some_and(|doc| doc.name == effect);
        let held = self.is_shipped(&effect) || self.mod_effects.effect(&effect).is_some();
        if editing && (self.dirty || !held) {
            self.save()?;
        } else if !held {
            return Err(format!(
                "'{effect}' is not an effect of the game or of your mod; save it first"
            ));
        }
        let path = mod_dir.join(relative);
        let before = crate::staged::read(&path);
        let written = lua_cue::write(&mod_dir, &root, line, field, &effect)?;
        let after = crate::staged::read(&written.file)
            .ok_or_else(|| format!("{}: cannot be read back", written.file.display()))?;
        self.history.record_cue(CueStep {
            line,
            field,
            old: old.clone(),
            new: effect.clone(),
            before,
            after,
        });
        let spell = self
            .line_row(line)
            .map_or_else(|| format!("line {line}"), |row| row.name.clone());
        self.steps.note(
            Owner::Effect,
            format!(
                "{spell} {field}: {} -> {effect}",
                old.as_deref().unwrap_or("default")
            ),
        );
        self.mod_stale = true;
        self.refresh_mod();
        self.notice = Some((
            false,
            format!("{spell}'s {field} is now '{effect}' (waits for Save)"),
        ));
        Ok(())
    }

    /// Why the dialog's choice cannot be assigned, if it cannot.
    pub(super) fn assign_problem(&self) -> Option<String> {
        if self.mod_dir.trim().is_empty() {
            return Some("Save the project first: the cue goes into its mod folder.".to_string());
        }
        let Some(effect) = self.chosen_effect() else {
            return Some("Choose an effect.".to_string());
        };
        let line = self.cue_line;
        if !self.mod_effects.effective.keys().any(|(at, _)| *at == line) {
            return Some(format!(
                "Line {line} has no SpellEffect table in the register file: its cue is engine \
                 code and cannot be changed here."
            ));
        }
        if self.cue_now(line, &self.cue_field).as_deref() == Some(effect.as_str()) {
            return Some(format!("The line already names '{effect}' there."));
        }
        None
    }

    /// The effect a line's field names now (the mod's table, else the game's).
    pub(super) fn cue_now(&self, line: u32, field: &str) -> Option<String> {
        self.mod_effects
            .effective
            .iter()
            .find(|((at, name), _)| *at == line && *name == field)
            .map(|(_, effect)| effect.clone())
    }

    /// The spell lines the dialog offers.
    pub(super) fn line_rows(&self) -> &[LineRow] {
        self.shipped()
            .map_or(&[], |shipped| shipped.lines.as_slice())
    }

    /// One of them.
    pub(super) fn line_row(&self, line: u32) -> Option<&LineRow> {
        self.line_rows()
            .iter()
            .find(|row| u32::from(row.id) == line)
    }

    fn is_shipped(&self, name: &str) -> bool {
        self.shipped()
            .is_some_and(|shipped| shipped.library.named(name).is_some())
    }

    /// The effects the dialog offers that match `needle`: the one being edited, the mod's, then at
    /// most `limit` of the game's, each with where it comes from.
    pub(super) fn effect_choices(&self, needle: &str, limit: usize) -> Vec<(String, &'static str)> {
        let fits = |name: &str| crate::ui::widgets::search_matches(needle, name);
        let mut out: Vec<(String, &'static str)> = Vec::new();
        if let Some(doc) = self.doc.as_ref().filter(|doc| fits(&doc.name)) {
            out.push((doc.name.clone(), "being edited"));
        }
        for effect in self.mod_effects.effects.iter().filter(|e| fits(&e.name)) {
            if !out.iter().any(|(name, _)| *name == effect.name) {
                out.push((effect.name.clone(), "your mod"));
            }
        }
        if let Some(shipped) = self.shipped() {
            let game: Vec<(String, &'static str)> = shipped
                .names
                .iter()
                .filter(|name| fits(name) && !out.iter().any(|(held, _)| held == *name))
                .take(limit)
                .map(|name| (name.clone(), "game"))
                .collect();
            out.extend(game);
        }
        out
    }

    /// Open the assign dialog on the line and field it last had.
    pub fn open_assign(&mut self) {
        self.refresh_mod();
        self.cue_effect = None;
        self.assign = Some(AssignDialog {
            reveal: true,
            ..AssignDialog::default()
        });
    }

    /// Read the mod's effects and cues again, if something may have changed them.
    pub fn refresh_mod(&mut self) {
        if !self.mod_stale {
            return;
        }
        if self.shipped().is_none() {
            return;
        }
        // The scan reads the mod's effects through the install's art (the UI's own handle).
        let Some(art) = self.shipped_art() else {
            return;
        };
        let Some(Ok(shipped)) = self.shipped.as_ref() else {
            return;
        };
        self.mod_effects = mod_effects::scan(
            &art,
            Path::new(self.mod_dir.trim()),
            Path::new(self.lua_root.trim()),
            &shipped.library,
        );
        self.mod_stale = false;
    }

    /// What the mod defines and changes, as last read.
    pub fn mod_effects(&self) -> &ModEffects {
        &self.mod_effects
    }

    /// The user asked to open `name` (a click in the mod's list). With unsaved changes this
    /// does not refuse any more: the save-first question takes the answer and
    /// [`Self::open_effect_now`] opens the effect (EDAUD-05).
    pub fn open_effect_requested(&mut self, name: &str) {
        if self.dirty {
            self.pending_open = Some(name.to_string());
            self.notice = Some((
                true,
                "unsaved changes in this effect: Save, Discard or Cancel first".to_string(),
            ));
            return;
        }
        self.open_mod_effect(name);
    }

    /// The asked-for open the guard is about; taken once.
    pub fn take_pending_open(&mut self) -> Option<String> {
        self.pending_open.take()
    }

    /// Open the effect the guard let through: the editor was saved or discarded (EDAUD-05).
    pub fn open_effect_now(&mut self, name: &str) {
        self.pending_open = None;
        self.open_mod_effect(name);
    }

    /// Open an effect of the mod's list in the editor. The editor's own block is edited in place
    /// (the next Save replaces it); an effect written another way is opened as a copy, because a
    /// Save may not write over a name it did not write.
    pub fn open_mod_effect(&mut self, name: &str) {
        self.refresh_mod();
        let Some(effect) = self.mod_effects.effect(name).cloned() else {
            self.notice = Some((true, format!("your mod has no effect '{name}'")));
            return;
        };
        if self.doc.as_ref().is_some_and(|doc| doc.name == name) {
            return;
        }
        if self.dirty {
            self.notice = Some((
                true,
                "save the effect you are editing (Ctrl+S) before opening another".to_string(),
            ));
            return;
        }
        let own_block = effect.file == lua::EFFECT_TESTS
            && crate::staged::read(&Path::new(self.mod_dir.trim()).join(lua::EFFECT_TESTS))
                .is_some_and(|text| lua::has_own_block(&text, name));
        let target = if own_block {
            name.to_string()
        } else {
            format!("{name}Copy")
        };
        let doc = self.mod_effects.library.as_ref().and_then(|library| {
            let id = library.named(name)?;
            FxDoc::from_library(library, id, target)
        });
        match doc {
            Some(doc) => {
                self.take_document(doc, &format!("opened '{name}'"));
                self.notice = Some((false, format!("opened your mod's '{name}'")));
            }
            None => self.notice = Some((true, format!("'{name}' does not load"))),
        }
    }

    /// One value of the editor's state, for a scripted run's `probe:effects.KEY`.
    /// The mod's lists are the last ones read ([`ParticlesState::refresh_mod`]).
    pub fn probe(&self, key: &str) -> Option<String> {
        let yes_no = |b: bool| if b { "yes" } else { "no" }.to_string();
        Some(match key {
            "loaded" => yes_no(self.shipped().is_some()),
            "name" => self
                .doc
                .as_ref()
                .map(|d| d.name.clone())
                .unwrap_or_default(),
            "particles" => self
                .doc
                .as_ref()
                .and_then(|doc| doc.movie_of(doc.root))
                .map(|movie| movie.particles.to_string())
                .unwrap_or_default(),
            "dirty" => yes_no(self.dirty),
            "mod.count" => self.mod_effects.effects.len().to_string(),
            "mod.list" => self
                .mod_effects
                .effects
                .iter()
                .map(|e| {
                    format!(
                        "{} ({}, {} cue{})",
                        e.name,
                        e.kind.label(),
                        e.uses.len(),
                        crate::ui::widgets::plural_suffix(e.uses.len())
                    )
                })
                .collect::<Vec<_>>()
                .join("; "),
            "cues.count" => self.mod_effects.cues.len().to_string(),
            "cues.list" => self
                .mod_effects
                .cues
                .iter()
                .map(|c| {
                    format!(
                        "{} {}: {} -> {}",
                        c.line,
                        c.field,
                        c.was.as_deref().unwrap_or("default"),
                        c.now
                    )
                })
                .collect::<Vec<_>>()
                .join("; "),
            "cue" => self
                .cue_now(self.cue_line, &self.cue_field)
                .unwrap_or_default(),
            "dialog" => yes_no(self.assign.is_some()),
            "error" => self.notice_error().unwrap_or_default(),
            _ => return None,
        })
    }

    /// The error the last action left in the notice, if it failed.
    fn notice_error(&self) -> Option<String> {
        match &self.notice {
            Some((true, message)) => Some(message.clone()),
            _ => None,
        }
    }

    /// One step of a scripted run: `particles:VERB[=ARG]`.
    pub fn apply_step(&mut self, text: &str) -> Result<(), String> {
        let (verb, argument) = text.split_once('=').unwrap_or((text, ""));
        let verb = verb.trim();
        let argument = argument.trim();
        match verb {
            "install" if !argument.is_empty() => {
                self.load(Path::new(argument));
                // The step's next verbs (copy, play) need the library: wait for the load's
                // thread (EDAUD-46); the panel's Load button stays async.
                self.follow_load_blocking();
                match self.notice_error() {
                    Some(error) => Err(error),
                    None => Ok(()),
                }
            }
            "copy" if !argument.is_empty() => {
                self.copy_effect(argument);
                match self.notice_error() {
                    Some(error) => Err(error),
                    None => Ok(()),
                }
            }
            "cue" => {
                let parts: Vec<&str> = argument.split(',').map(str::trim).collect();
                let (Some(line), Some(kind)) = (parts.first(), parts.get(1)) else {
                    return Err("particles:cue needs LINE,KIND".to_string());
                };
                let line: u32 = line
                    .parse()
                    .map_err(|_| format!("particles:cue: bad line '{line}'"))?;
                let kind: u32 = kind
                    .parse()
                    .map_err(|_| format!("particles:cue: bad record type '{kind}'"))?;
                self.copy_cue(line, kind);
                match self.notice_error() {
                    Some(error) => Err(error),
                    None => Ok(()),
                }
            }
            "new" => {
                if !argument.is_empty() {
                    self.new_named(argument);
                } else {
                    self.new_effect();
                }
                Ok(())
            }
            "play" => {
                self.preview.playing = true;
                Ok(())
            }
            "pause" => {
                self.preview.playing = false;
                Ok(())
            }
            "restart" => {
                self.preview.clock = 0.0;
                self.preview.playing = true;
                Ok(())
            }
            "time" => {
                let seconds: f32 = argument
                    .parse()
                    .map_err(|_| format!("particles:time: bad seconds '{argument}'"))?;
                self.preview.clock = seconds.max(0.0);
                self.preview.playing = false;
                Ok(())
            }
            "figure" => {
                self.preview.on_figure = argument != "off";
                Ok(())
            }
            "frame" => {
                let Some(doc) = self.doc.as_ref() else {
                    return Err("there is no effect to frame".to_string());
                };
                self.preview.frame(doc);
                Ok(())
            }
            "peak" => {
                // The moment the effect's drawing is widest, held still (a capture's best moment).
                let Some(doc) = self.doc.as_ref() else {
                    return Err("there is no effect to play".to_string());
                };
                match self.preview.peak_time(doc) {
                    Some(seconds) => {
                        self.preview.clock = seconds;
                        self.preview.playing = false;
                        Ok(())
                    }
                    None => Err("the effect draws nothing, so it has no widest moment".to_string()),
                }
            }
            "billboard" if !argument.is_empty() => {
                // The mesh the root object's billboard draws (a capture's own texture choice).
                let mesh = argument.to_string();
                let Some(doc) = self.doc.as_mut() else {
                    return Err("there is no effect to change".to_string());
                };
                let before = doc.clone();
                let root = doc.root;
                let elements = doc.object(root).map(|object| object.elements.clone());
                let Some(elements) = elements else {
                    return Err("the effect has no root object".to_string());
                };
                match elements
                    .iter()
                    .position(|element| matches!(element, Element::Billboard(_)))
                {
                    Some(index) => {
                        if let Some(slot) = doc
                            .object_mut(root)
                            .and_then(|object| object.elements.get_mut(index))
                        {
                            *slot = Element::Billboard(mesh);
                        }
                    }
                    None => {
                        doc.add_element(root, Element::Billboard(mesh));
                    }
                }
                // A scripted edit is one undoable step, like an edit made in the panels.
                self.history.record_step(before);
                self.steps
                    .note(Owner::Effect, format!("billboard '{argument}'"));
                self.revision = self.revision.wrapping_add(1);
                Ok(())
            }
            "select" => {
                self.select(argument);
                Ok(())
            }
            "count" => {
                // The root movie's particle count, as the parameter panel sets it.
                let count: u16 = argument
                    .parse()
                    .map_err(|_| format!("particles:count: bad number '{argument}'"))?;
                let Some(doc) = self.doc.as_mut() else {
                    return Err("there is no effect to change".to_string());
                };
                let before = doc.clone();
                let root = doc.root;
                let Some(movie) = doc.object(root).and_then(|object| object.movie) else {
                    return Err("the effect's root has no movie".to_string());
                };
                if let Some(movie) = doc.movie_mut(movie) {
                    movie.particles = count.max(1);
                }
                self.revision = self.revision.wrapping_add(1);
                self.dirty = true;
                self.journal_frame(Some(before), false);
                Ok(())
            }
            "open" if !argument.is_empty() => {
                self.open_mod_effect(argument);
                match self.notice_error() {
                    Some(error) => Err(error),
                    None => Ok(()),
                }
            }
            "dialog" => {
                // `dialog[=LINE,FIELD[,EFFECT]]` opens the assign dialog on a choice.
                self.open_assign();
                let parts: Vec<&str> = argument.split(',').map(str::trim).collect();
                if let Some(Ok(line)) = parts.first().map(|line| line.parse::<u32>()) {
                    self.cue_line = line;
                }
                if let Some(field) = parts.get(1).filter(|field| !field.is_empty()) {
                    self.cue_field = (*field).to_string();
                }
                self.cue_effect = parts.get(2).map(|name| (*name).to_string());
                Ok(())
            }
            "confirm" => {
                // The dialog's Assign button.
                if self.assign.is_none() {
                    return Err("the assign dialog is not open".to_string());
                }
                if let Some(problem) = self.assign_problem() {
                    return Err(problem);
                }
                self.assign_cue()?;
                self.assign = None;
                Ok(())
            }
            "save" => {
                if !argument.is_empty() {
                    self.mod_dir = argument.to_string();
                }
                self.save()
            }
            "assign" => {
                // `assign=LINE,FIELD`
                let parts: Vec<&str> = argument.split(',').map(str::trim).collect();
                if let Some(line) = parts.first() {
                    if let Ok(line) = line.parse::<u32>() {
                        self.cue_line = line;
                    }
                }
                if let Some(field) = parts.get(1) {
                    self.cue_field = (*field).to_string();
                }
                self.cue_effect = None;
                self.assign_cue()
            }
            other => Err(format!(
                "unknown particles step '{other}'; known: particles:install=PATH, copy=NAME, \
                 cue=LINE,KIND, new[=NAME], play, pause, restart, time=SECONDS, peak, frame, figure, \
                 billboard=MESH, select=root|movie|element=N|track=N, save=PATH, \
                 assign=LINE,FIELD, count=N, open=NAME, dialog[=LINE,FIELD[,EFFECT]], confirm"
            )),
        }
    }

    /// A new effect under a chosen name.
    pub fn new_named(&mut self, name: &str) {
        let mesh = self
            .shipped()
            .and_then(|shipped| shipped.catalog.first().cloned());
        let doc = FxDoc::scratch(name, mesh.as_deref());
        self.take_document(doc, &format!("new effect '{name}'"));
        self.notice = Some((false, format!("a new effect, '{name}'")));
    }

    /// Select a row by name: the root's object, a movie, an element or a track.
    pub fn select(&mut self, what: &str) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let index = |text: &str| text.parse::<usize>().ok();
        self.selection = match what.trim() {
            "root" | "object" | "" => Selection::Object(doc.root),
            "movie" => Selection::Movie(doc.root),
            other if other.starts_with("element") => other
                .split_once('=')
                .and_then(|(_, value)| index(value))
                .map_or(Selection::Object(doc.root), |index| {
                    Selection::Element(doc.root, index)
                }),
            other if other.starts_with("track") => other
                .split_once('=')
                .and_then(|(_, value)| index(value))
                .and_then(|index| {
                    let track = doc.tracks_of(doc.root).into_iter().nth(index)?;
                    Some(Selection::Track(doc.root, track.0, track.1))
                })
                .unwrap_or(Selection::Object(doc.root)),
            other => index(other).map_or(Selection::Object(doc.root), |index| {
                Selection::Object(index)
            }),
        };
    }

    /// The document, for the tests and the captures.
    pub fn document(&self) -> Option<&FxDoc> {
        self.doc.as_ref()
    }

    /// Whether the effect library is loaded, so the effect checks know what the mod defines.
    pub fn is_loaded(&self) -> bool {
        self.shipped.is_some()
    }

    /// Whether the effect library's read landed and can copy (`Self::is_loaded` also reads
    /// true for a read that failed; the pending Show in Effects waits for a real library).
    pub fn library_ready(&self) -> bool {
        self.shipped().is_some()
    }

    /// Whether a library read is on its thread (EDAUD-46): the copy waits for its result.
    pub fn is_reading(&self) -> bool {
        self.load_job.is_some()
    }

    /// Whether an effect is open (a Find or Rename command needs one).
    pub fn has_document(&self) -> bool {
        self.doc.is_some()
    }

    /// EDAUD-29: the Find command focuses the copy picker's search field.
    pub fn request_find(&mut self) {
        self.focus_search = true;
    }

    /// EDAUD-29: the Rename command focuses the effect name field.
    pub fn request_rename(&mut self) {
        self.focus_name = true;
    }

    /// The effect check as Problems-dock rows (EDAUD-33): the mod's effect scripts when they do
    /// not load, and the open effect when the writer would refuse it (a bad name, a cycle, a
    /// missing piece). An adapter only: the writer's own rule stays in [`super::lua::source`].
    pub fn problems(&mut self) -> Vec<crate::ui::problems::Problem> {
        use crate::ui::problems::{Jump, Problem, Severity, Source};
        let mut rows = Vec::new();
        if let Some(error) = &self.mod_effects.error {
            rows.push(
                Problem::new(Severity::Error, Source::Effect, "effects", error.as_str())
                    .going_to(Jump::Effect { name: None }),
            );
        }
        let rev = self.revision;
        if self
            .problem_cache
            .as_ref()
            .is_none_or(|(cached, _)| *cached != rev || self.doc.is_none())
        {
            let error = match &self.doc {
                Some(doc) if !doc.name.trim().is_empty() => super::lua::source(doc).err(),
                _ => None,
            };
            self.problem_cache = Some((rev, error));
        }
        if let Some(Some(error)) = self.problem_cache.as_ref().map(|(_, error)| error) {
            let place = self
                .doc
                .as_ref()
                .map(|doc| doc.name.clone())
                .filter(|name| !name.trim().is_empty())
                .unwrap_or_else(|| "effect".to_string());
            rows.push(
                Problem::new(
                    Severity::Error,
                    Source::Effect,
                    place,
                    format!("cannot be saved: {error}"),
                )
                .going_to(Jump::Effect { name: None }),
            );
        }
        rows
    }

    /// The one automatic load (a scripted run or a machine with the install set).
    fn autoload(&mut self) {
        if self.autoload || self.doc.is_some() {
            return;
        }
        let install = self.install.trim().to_string();
        if install.is_empty() {
            return;
        }
        self.autoload = true;
        let path = PathBuf::from(&install);
        if path.join("data").join("GameData.cff").is_file() {
            self.load(&path);
        }
    }
}

/// What a click in the mod's list asked for.
enum ListAction {
    /// Open this effect.
    Open(String),
    /// Show the assign dialog on a spell cue.
    Cue(u32, &'static str),
}

/// "Pain hit" for a line's field.
fn cue_words(lines: &[LineRow], line: u32, field: &str) -> String {
    match lines.iter().find(|row| u32::from(row.id) == line) {
        Some(row) => format!("{} {field}", row.name),
        None => format!("line {line} {field}"),
    }
}

/// The mod's own effects and the spell cues it changes (EFFECT-01-22), no
/// taller than `height`.
fn mod_list(
    ui: &mut egui::Ui,
    mine: &ModEffects,
    lines: &[LineRow],
    current: Option<&str>,
    height: f32,
    search: &mut String,
) -> Option<ListAction> {
    let theme = style::theme(ui.ctx());
    let mut action = None;
    crate::ui::widgets::search_field(ui, search, "Filter your effects");
    egui::ScrollArea::vertical()
        .id_salt("particle-mod-list")
        .max_height(height)
        .auto_shrink([false, true])
        .show(ui, |ui| {
            if let Some(error) = &mine.error {
                ui.colored_label(ERROR, error);
            }
            if mine.effects.is_empty() {
                ui.label(
                    RichText::new("None yet. A saved effect of your own shows up here.")
                        .small()
                        .color(theme.mute),
                );
            }
            let shown = mine
                .effects
                .iter()
                .filter(|effect| {
                    search.trim().is_empty()
                        || crate::ui::widgets::search_matches(search.trim(), &effect.name)
                })
                .collect::<Vec<_>>();
            if shown.len() < mine.effects.len() && shown.is_empty() {
                ui.label(
                    RichText::new("No effect of yours matches the filter.")
                        .small()
                        .color(theme.mute),
                );
            }
            for effect in &shown {
                let selected = current == Some(effect.name.as_str());
                let uses = match effect.uses.as_slice() {
                    [] => "no spell uses it".to_string(),
                    [(line, field)] => cue_words(lines, *line, field),
                    [(line, field), rest @ ..] => {
                        format!("{} +{}", cue_words(lines, *line, field), rest.len())
                    }
                };
                let subtitle = format!("{} \u{b7} {uses}", effect.kind.label());
                let tip = format!(
                    "{}\n{subtitle}\nopen it; saved by {}",
                    effect.name, effect.file
                );
                let row = ListRow {
                    icon: Some(Icon::Sparkles),
                    subtitle: Some(&subtitle),
                    selected,
                    tooltip: Some(&tip),
                    ..ListRow::new(&effect.name)
                };
                let id = egui::Id::unique(("particle-mod-effect", &effect.name));
                if widgets::list_row(ui, id, row).clicked() {
                    action = Some(ListAction::Open(effect.name.clone()));
                }
            }
            if !mine.cues.is_empty() {
                ui.add_space(style::SPACE_1);
                ui.label(
                    RichText::new(format!("Changed spell cues ({})", mine.cues.len()))
                        .small()
                        .strong()
                        .color(theme.dim),
                );
                for cue in &mine.cues {
                    let title = cue_words(lines, cue.line, cue.field);
                    let subtitle =
                        format!("{} -> {}", cue.was.as_deref().unwrap_or("default"), cue.now);
                    let tip = format!("{title}: {subtitle}\nchange this cue");
                    let row = ListRow {
                        icon: Some(Icon::Spell),
                        subtitle: Some(&subtitle),
                        tooltip: Some(&tip),
                        ..ListRow::new(&title)
                    };
                    let id = egui::Id::unique(("particle-mod-cue", cue.line, cue.field));
                    if widgets::list_row(ui, id, row).clicked() {
                        action = Some(ListAction::Cue(cue.line, cue.field));
                    }
                }
            }
        });
    action
}

/// The words of one panel edit for the project History: the effect and what kind of thing moved. A
/// drag or a typed name is one step named at its first frame, so no value is quoted.
fn describe(before: &FxDoc, after: &FxDoc) -> String {
    let elements = |doc: &FxDoc| {
        doc.objects
            .iter()
            .map(|object| object.elements.len())
            .sum::<usize>()
    };
    let what = if before.name != after.name {
        "renamed"
    } else if elements(after) > elements(before) {
        "added an element"
    } else if elements(after) < elements(before) {
        "removed an element"
    } else if after.tracks.len() > before.tracks.len() {
        "added a track"
    } else if before
        .movies
        .iter()
        .map(|movie| movie.particles)
        .ne(after.movies.iter().map(|movie| movie.particles))
    {
        "particle count"
    } else if before.tracks != after.tracks {
        "track values"
    } else if before.movies != after.movies {
        "movie"
    } else {
        "object settings"
    };
    format!("{}: {what}", after.name)
}

/// Draw the particle editor; returns whether the effect was edited this frame.
///
/// The frame's change to the effect is journalled for undo: a change made while the pointer is
/// held or a text field has focus continues the step the gesture began (one drag is one undo).
pub fn show(ui: &mut egui::Ui, state: &mut ParticlesState) -> bool {
    state.follow_load();
    state.autoload();
    state.refresh_mod();
    let before = state.doc.clone();
    let edited = draw(ui, state);
    let continuing = ui.input(|i| i.pointer.any_down()) || ui.ctx().egui_wants_keyboard_input();
    state.journal_frame(before, continuing);
    // After the journal: an assignment records its own step and may save the effect.
    assign::window(ui.ctx(), state);
    edited
}

/// The copy picker's filtered names, capped at [`PICKER_RESULTS`] — with how many the cap hid,
/// so the picker says the count instead of ending in silence.
fn picker_names(needle: &str, shipped: &[String]) -> (Vec<String>, usize) {
    let mut names: Vec<String> = shipped
        .iter()
        .filter(|name| needle.is_empty() || crate::ui::widgets::search_matches(needle, name))
        .cloned()
        .collect();
    let hidden = names.len().saturating_sub(PICKER_RESULTS);
    names.truncate(PICKER_RESULTS);
    (names, hidden)
}

/// The panels of one frame (the journal is kept by [`show`]).
fn draw(ui: &mut egui::Ui, state: &mut ParticlesState) -> bool {
    let mut edited = false;
    state.install_row(ui);
    ui.separator();
    if state.doc.is_none() {
        state.empty_state(ui);
        return false;
    }
    edited |= state.effect_row(ui);
    // The typed name is the document's name: one place for it.
    if let Some(doc) = state.doc.as_mut() {
        let name = state.name.trim().to_string();
        if !name.is_empty() && doc.name != name {
            doc.name = name;
        }
    }
    ui.separator();
    edited |= state.columns(ui);
    if edited {
        state.revision = state.revision.wrapping_add(1);
        state.dirty = true;
    }
    edited
}

impl ParticlesState {
    /// The kit's three panes: the mod's list and the effect's tree, the live picture, and the
    /// selected row's parameters.
    fn columns(&mut self, ui: &mut egui::Ui) -> bool {
        let mut edited = false;
        let area = ui.available_rect_before_wrap();
        let list_width = (area.width() * 0.24).clamp(210.0, 320.0);
        let inspector_width = (area.width() * 0.29).clamp(250.0, 380.0);
        let list_rect =
            egui::Rect::from_min_max(area.min, egui::pos2(area.min.x + list_width, area.max.y));
        let inspector_rect = egui::Rect::from_min_max(
            egui::pos2(area.max.x - inspector_width, area.min.y),
            area.max,
        );
        let centre_rect = egui::Rect::from_min_max(
            egui::pos2(list_rect.max.x + style::SPACE_2, area.min.y),
            egui::pos2(
                (inspector_rect.min.x - style::SPACE_2).max(list_rect.max.x + 200.0),
                area.max.y,
            ),
        );
        let pane_ui = |ui: &mut egui::Ui, rect: egui::Rect| {
            let mut child = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            // A pane never paints into its neighbour or past the room above the dock.
            child.shrink_clip_rect(rect);
            child
        };
        let mut action = None;
        let ParticlesState {
            doc,
            preview,
            revision,
            selection,
            params: params_state,
            shipped,
            mod_effects,
            mod_search,
            art,
            ..
        } = self;
        let catalog = shipped
            .as_ref()
            .and_then(|shipped| shipped.as_ref().ok())
            .map(|shipped| shipped.catalog.clone())
            .unwrap_or_default();
        // The preview's art is the UI's own handle (EDAUD-46): it opens on the first ask.
        let art = art.as_deref();
        let has_mesh = |mesh: &str| {
            shipped
                .as_ref()
                .and_then(|shipped| shipped.as_ref().ok())
                .is_some_and(|shipped| shipped.catalog.iter().any(|name| name == mesh))
        };

        let mut list = pane_ui(ui, list_rect);
        let caption = mod_effects.effects.len().to_string();
        widgets::pane(
            &mut list,
            PaneSide::List,
            Some(Icon::Sparkles),
            "Your mod's effects",
            Some(&caption),
            |ui| {
                let lines = shipped
                    .as_ref()
                    .and_then(|shipped| shipped.as_ref().ok())
                    .map_or(&[] as &[LineRow], |shipped| shipped.lines.as_slice());
                let current = doc.as_ref().map(|doc| doc.name.as_str());
                action = mod_list(
                    ui,
                    mod_effects,
                    lines,
                    current,
                    area.height() * 0.4,
                    mod_search,
                );
                ui.separator();
                style::slot_title(ui, "The effect's tree");
                if let Some(doc) = doc.as_ref() {
                    tree::keep_valid(doc, selection);
                    egui::ScrollArea::vertical()
                        .id_salt("particle-tree")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            tree::tree(ui, doc, selection);
                        });
                }
            },
        );

        let mut centre = pane_ui(ui, centre_rect);
        let name = doc.as_ref().map(|doc| doc.name.clone());
        widgets::pane(
            &mut centre,
            PaneSide::Centre,
            Some(Icon::Eye),
            "Preview",
            name.as_deref(),
            |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("particle-preview")
                    .auto_shrink([false, false])
                    .show(ui, |ui| {
                        if let Some(doc) = doc.as_ref() {
                            // The picture gives way when a tall dock leaves the pane little room.
                            let height = (ui.available_height() - PREVIEW_CONTROLS)
                                .clamp(PREVIEW_SMALLEST, PREVIEW_LARGEST);
                            preview.ui(ui, doc, *revision, art, height);
                        }
                    });
            },
        );

        let mut inspector = pane_ui(ui, inspector_rect);
        widgets::pane(
            &mut inspector,
            PaneSide::Inspector,
            Some(Icon::Info),
            "Selected row",
            None,
            |ui| {
                if let Some(doc) = doc.as_mut() {
                    tree::keep_valid(doc, selection);
                    egui::ScrollArea::vertical()
                        .id_salt("particle-params")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            if params(ui, doc, selection, &catalog, params_state, &has_mesh) {
                                edited = true;
                            }
                        });
                }
            },
        );
        ui.advance_cursor_after_rect(area);
        if let Some(action) = action {
            self.list_action(action);
        }
        edited
    }

    /// What a click in the mod's list asked for.
    fn list_action(&mut self, action: ListAction) {
        match action {
            ListAction::Open(name) => self.open_effect_requested(&name),
            ListAction::Cue(line, field) => {
                self.open_assign();
                self.cue_line = line;
                self.cue_field = field.to_string();
                self.cue_effect = self.cue_now(line, field);
            }
        }
    }
}

impl ParticlesState {
    /// The load button and a line naming the game folder.
    fn install_row(&mut self, ui: &mut egui::Ui) {
        // The section's orientation row (EDAUD-39): title, context (the game folder), actions.
        let context = if self.install.trim().is_empty() {
            style::NO_GAME_FOLDER.to_string()
        } else {
            format!("Game folder: {}", self.install)
        };
        widgets::section_header(ui, Icon::Sparkles, "Effects", &context, |ui| {
            if let Some(line) = self.load_job_line() {
                // The read runs off the UI thread (EDAUD-46): the header names it and offers
                // the Cancel that abandons the result.
                ui.label(RichText::new(format!("{line} — reading…")).small().weak());
                if widgets::button(
                    ui,
                    ButtonKind::Ghost,
                    None,
                    "Cancel",
                    true,
                    "Abandon the load: nothing is applied",
                )
                .clicked()
                {
                    self.cancel_load();
                }
            } else if widgets::button(
                ui,
                ButtonKind::Default,
                Some(Icon::Folder),
                "Load effects",
                true,
                "Read the game's particle effects so you can copy one",
            )
            .clicked()
            {
                let path = PathBuf::from(self.install.trim());
                if path.is_dir() {
                    self.load(&path);
                } else {
                    self.notice = Some((true, format!("{} is not a folder", path.display())));
                }
            }
            if let Some((error, message)) = &self.notice {
                // One line: a long path must not widen the panel past the window.
                let text = if *error {
                    RichText::new(message).color(ERROR)
                } else {
                    RichText::new(message).small().weak()
                };
                ui.add(egui::Label::new(text).truncate())
                    .on_hover_text(message);
            }
        });
    }

    /// What to do before an effect is loaded.
    fn empty_state(&mut self, ui: &mut egui::Ui) {
        ui.add_space(8.0);
        ui.label(
            RichText::new(
                "Start here: load the game's effects to copy one, or start a new effect. An effect is a \
                 tree of objects, each with a particle movie and its elements - a billboard, a \
                 mesh, a ground decal, an animated skin, a light or another object.",
            )
            .color(HINT),
        );
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            if widgets::button(
                ui,
                ButtonKind::Primary,
                Some(Icon::Plus),
                "Start a new effect",
                true,
                "12 particles with one looping second of motion",
            )
            .clicked()
            {
                self.new_effect();
            }
        });
        if let Some(Err(error)) = &self.shipped {
            ui.add_space(6.0);
            ui.colored_label(ERROR, error);
        }
        if self.shipped().is_some() {
            ui.add_space(8.0);
            ui.separator();
            let caption = self.mod_effects.effects.len().to_string();
            let height = (ui.available_height() - style::PANE_HEADER - 32.0).max(120.0);
            let lines = self.line_rows();
            // The filter is a local while the list's rows borrow the state immutably.
            let mut mod_search = self.mod_search.clone();
            let action = widgets::pane(
                ui,
                PaneSide::List,
                Some(Icon::Sparkles),
                "Your mod's effects",
                Some(&caption),
                |ui| mod_list(ui, &self.mod_effects, lines, None, height, &mut mod_search),
            );
            self.mod_search = mod_search;
            if let Some(action) = action {
                self.list_action(action);
            }
        }
    }

    /// The effect's name, the copy picker and the write/cue actions.
    fn effect_row(&mut self, ui: &mut egui::Ui) -> bool {
        let mut edited = false;
        ui.horizontal(|ui| {
            ui.label("Effect name");
            let name_edit = ui.add(
                crate::ui::widgets::line_edit(&mut self.name)
                    .desired_width(180.0)
                    .hint_text("a new name, A-Z a-z 0-9 _"),
            );
            if self.focus_name {
                name_edit.request_focus();
                self.focus_name = false;
            }
            if name_edit
                .on_hover_text("the name EffectSave registers the effect under")
                .changed()
            {
                edited = true;
            }
            let writable = !self.mod_dir.trim().is_empty();
            ui.label(
                RichText::new("the effect is saved with the project (Ctrl+S)")
                    .small()
                    .weak(),
            )
            .on_hover_text(if writable {
                "Save appends the effect to the mod's object_effect_tests.lua and loads it back"
            } else {
                "save the project first: the effect goes into its mod folder"
            });
            ui.separator();
            if widgets::button(
                ui,
                ButtonKind::Default,
                Some(Icon::Spell),
                "Assign to a spell...",
                writable,
                "give a spell line's cast, hit or other moment an effect",
            )
            .clicked()
            {
                self.open_assign();
            }
            if self.dirty {
                widgets::badge(ui, BadgeTone::Accent, "unsaved edits");
            } else {
                widgets::badge(ui, BadgeTone::Ok, "written");
            }
        });
        // The copy picker: a filter over the shipped effects' names (EDAUD-12's field; the
        // picker below lists the hits).
        ui.horizontal_wrapped(|ui| {
            ui.label("Copy");
            let copy_edit =
                crate::ui::widgets::search_field(ui, &mut self.copy_search, "Find an effect");
            if self.focus_search {
                copy_edit.request_focus();
                self.focus_search = false;
            }
            if widgets::button(
                ui,
                ButtonKind::Default,
                Some(Icon::Plus),
                "A new effect",
                true,
                "start from nothing but one billboard particle",
            )
            .clicked()
            {
                self.new_named(&self.name.clone());
            }
            let needle = self.copy_search.trim().to_string();
            let (names, hidden) = self
                .shipped()
                .map(|shipped| picker_names(&needle, &shipped.names))
                .unwrap_or_else(|| (Vec::new(), 0));
            // The hits in a scrolling picker, not wrapping chips over the page (EDAUD-12).
            if names.is_empty() {
                ui.label(RichText::new("(no effect matches)").small().weak());
            } else {
                if hidden > 0 {
                    ui.label(
                        RichText::new(format!(
                            "showing the first {} — {} more match{}: narrow the search",
                            PICKER_RESULTS,
                            hidden,
                            crate::ui::widgets::plural_suffix(hidden)
                        ))
                        .small()
                        .weak(),
                    );
                }
                egui::ScrollArea::vertical()
                    .id_salt("effects_copy_picker")
                    .max_height(150.0)
                    .show(ui, |ui| {
                        for name in names {
                            if ui
                                .selectable_label(false, &name)
                                .on_hover_text("copy this shipped effect")
                                .clicked()
                            {
                                self.copy_effect(&name);
                            }
                        }
                    });
            }
        });
        edited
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
    use crate::particles::graph;
    use sf_render::effects::movie::{Track, TrackKind};

    use super::super::doc::Role;

    fn frame(state: &mut ParticlesState) -> egui::FullOutput {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1500.0, 900.0),
            )),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_pass(input.clone(), |ctx| {
            ctx.root_ui(|ui| show(ui, state));
        });
        output.textures_delta.clear();
        let mut output = ctx.run_pass(input, |ctx| {
            ctx.root_ui(|ui| show(ui, state));
        });
        output.textures_delta.clear();
        output
    }

    #[test]
    fn an_empty_state_draws_its_hint() {
        let mut state = ParticlesState::new();
        state.autoload = true;
        let output = frame(&mut state);
        assert!(!output.shapes.is_empty());
        assert!(state.document().is_none());
    }

    /// The copy picker's cap is said: over [`PICKER_RESULTS`] matches it shows the first and
    /// names the hidden count, a narrow search hides nothing.
    #[test]
    fn the_copy_pickers_cap_says_what_it_hides() {
        let shipped: Vec<String> = (0..PICKER_RESULTS + 10)
            .map(|i| format!("effect_{i}"))
            .collect();
        let (names, hidden) = picker_names("", &shipped);
        assert_eq!(names.len(), PICKER_RESULTS);
        assert_eq!(hidden, 10);
        // A narrow search that matches fewer than the cap hides nothing.
        let (names, hidden) = picker_names("effect_1", &shipped);
        assert_eq!(hidden, 0);
        assert!(names.len() == 11 || names.len() == 12, "{}", names.len());
        // No match at all: nothing shown, nothing hidden.
        let (names, hidden) = picker_names("no-such-effect", &shipped);
        assert!(names.is_empty());
        assert_eq!(hidden, 0);
    }

    #[test]
    fn a_new_effect_draws_and_its_steps_reach_it() {
        let mut state = ParticlesState::new();
        state.autoload = true;
        state.apply_step("new=Probe").expect("the step runs");
        let doc = state.document().expect("a document");
        assert_eq!(doc.name, "Probe");
        assert!(!doc.objects.is_empty());
        let output = frame(&mut state);
        assert!(!output.shapes.is_empty());
        // A selection step and a time step reach the panel's own state.
        state.apply_step("select=element=0").expect("selects");
        state.apply_step("time=0.4").expect("sets the clock");
        assert!(!state.preview.playing);
        assert!((state.preview.clock - 0.4).abs() < 1e-6);
        let output = frame(&mut state);
        assert!(!output.shapes.is_empty());
    }

    #[test]
    fn steps_refuse_what_they_cannot_do_and_say_why() {
        let mut state = ParticlesState::new();
        state.autoload = true;
        let error = state.apply_step("copy=FireBall").expect_err("no install");
        assert!(error.contains("load an install"));
        let error = state.apply_step("time=soon").expect_err("not a number");
        assert!(error.contains("bad seconds"), "{error}");
        let error = state.apply_step("nonsense").expect_err("unknown");
        assert!(error.contains("known: particles:"), "{error}");
        let error = state.save().expect_err("no install, no mod folder");
        assert!(
            error.contains("load an install") || error.contains("project"),
            "{error}"
        );
    }

    /// One frame's edit the way the panels make it: the change, then the journal's frame. A
    /// `continuing` frame is one that is still inside a gesture (a drag, a typed name).
    fn edit(state: &mut ParticlesState, continuing: bool, change: impl FnOnce(&mut FxDoc)) {
        let before = state.doc.clone();
        if let Some(doc) = state.doc.as_mut() {
            change(doc);
        }
        state.journal_frame(before, continuing);
    }

    /// A fresh effect for the edit tests.
    fn fresh(name: &str) -> ParticlesState {
        let mut state = ParticlesState::new();
        state.autoload = true;
        state.apply_step(&format!("new={name}")).expect("new");
        state
    }

    #[test]
    fn a_fresh_editor_has_nothing_to_undo() {
        let mut state = ParticlesState::new();
        state.autoload = true;
        assert!(!state.can_undo());
        assert!(!state.undo());
        assert!(!state.redo());
        // The first effect is not an edit: replacing nothing records nothing.
        state.apply_step("new=First").expect("new");
        assert!(!state.can_undo());
    }

    #[test]
    fn a_tree_add_and_remove_are_undone_and_redone() {
        let mut state = fresh("Tree");
        let elements = |state: &ParticlesState| {
            state
                .document()
                .expect("doc")
                .object(0)
                .expect("root")
                .elements
                .len()
        };
        let start = elements(&state);
        edit(&mut state, false, |doc| {
            doc.add_element(0, Element::Mesh("dust".into()));
        });
        assert_eq!(elements(&state), start + 1);
        assert!(state.undo());
        assert_eq!(elements(&state), start, "the add is taken back");
        assert!(state.redo());
        assert_eq!(elements(&state), start + 1, "and made again");
        edit(&mut state, false, |doc| doc.remove_element(0, start));
        assert_eq!(elements(&state), start);
        assert!(state.undo());
        assert_eq!(elements(&state), start + 1, "the removal is taken back");
    }

    #[test]
    fn a_sub_object_added_to_the_tree_is_one_step() {
        let mut state = fresh("Sub");
        let objects_before = state.document().expect("doc").objects.len();
        edit(&mut state, false, |doc| {
            let child = doc.new_sub_object();
            doc.add_element(0, Element::Sub(child));
        });
        assert_eq!(
            state.document().expect("doc").objects.len(),
            objects_before + 1
        );
        assert!(state.undo());
        assert_eq!(state.document().expect("doc").objects.len(), objects_before);
        assert!(!state.can_undo(), "one step, not two");
    }

    #[test]
    fn a_parameter_edit_is_undone_and_the_name_follows_the_document() {
        let mut state = fresh("Param");
        edit(&mut state, false, |doc| {
            if let Some(movie) = doc.movie_mut(0) {
                movie.particles = 40;
            }
        });
        let count = |state: &ParticlesState| {
            state
                .document()
                .and_then(|doc| doc.movie_of(0))
                .map(|movie| movie.particles)
        };
        assert_eq!(count(&state), Some(40));
        assert!(state.undo());
        assert_eq!(count(&state), Some(12));
        assert!(state.redo());
        assert_eq!(count(&state), Some(40));
        // The name of the restored document is the panel's name, so a field cannot undo it back.
        state.name = "Renamed".to_string();
        edit(&mut state, false, |doc| doc.name = "Renamed".to_string());
        assert!(state.undo());
        assert_eq!(state.name, "Param");
    }

    #[test]
    fn a_track_added_and_removed_is_undone() {
        let mut state = fresh("Tracks");
        let tracks = |state: &ParticlesState| state.document().expect("doc").tracks.len();
        let start = tracks(&state);
        let mut added = None;
        edit(&mut state, false, |doc| {
            added = doc.add_track(0, Role::Numbers, TrackKind::Float { from: 0.0, to: 1.0 });
        });
        assert_eq!(tracks(&state), start + 1);
        assert!(state.undo());
        assert_eq!(tracks(&state), start);
        assert!(state.redo());
        let track = added.expect("a track was added");
        edit(&mut state, false, |doc| {
            doc.remove_track(0, Role::Numbers, track)
        });
        let movie = state
            .document()
            .and_then(|doc| doc.movie_of(0))
            .expect("movie");
        assert_eq!(movie.numbers, None, "the removal is in the movie");
        assert!(state.undo());
        let movie = state
            .document()
            .and_then(|doc| doc.movie_of(0))
            .expect("movie");
        assert_eq!(movie.numbers, Some(track), "and taken back");
    }

    #[test]
    fn a_curve_drag_over_many_frames_is_one_undo_step() {
        let mut state = fresh("Curve");
        let mut track = None;
        edit(&mut state, false, |doc| {
            track = doc.add_track(
                0,
                Role::Numbers,
                TrackKind::Table {
                    points: vec![(0.0, 0.0), (0.5, 0.5), (1.0, 1.0)],
                },
            );
        });
        let track = track.expect("a table track");
        let points = |state: &ParticlesState| match state.document().and_then(|d| d.track(track)) {
            Some(Track {
                kind: TrackKind::Table { points },
                ..
            }) => points.clone(),
            _ => Vec::new(),
        };
        // Three frames of one drag (pointer held), then the release frame that changes nothing.
        for value in [0.2f32, 0.4, 0.6] {
            edit(&mut state, true, |doc| {
                if let Some(Track {
                    kind: TrackKind::Table { points },
                    ..
                }) = doc.track_mut(track)
                {
                    graph::drag_keyframe(points, 1, 0.5, value);
                }
            });
        }
        // The release: a frame with no change that does not continue the gesture.
        edit(&mut state, false, |_| {});
        assert!((points(&state)[1].1 - 0.6).abs() < 1e-5);
        // One undo takes the whole drag back, and the step under it is the creation of the track.
        assert!(state.undo());
        assert!(
            (points(&state)[1].1 - 0.5).abs() < 1e-5,
            "the drag is one step"
        );
        assert!(state.undo(), "the track's own creation is another step");
        assert!(state.document().and_then(|doc| doc.track(track)).is_none());
    }

    #[test]
    fn a_replaced_effect_and_a_billboard_step_are_undone() {
        let mut state = fresh("First");
        state.apply_step("new=Second").expect("second");
        assert_eq!(state.document().expect("doc").name, "Second");
        assert!(state.undo());
        assert_eq!(state.document().expect("doc").name, "First");
        assert_eq!(state.name, "First");
        assert!(state.redo());
        assert_eq!(state.document().expect("doc").name, "Second");
        // A scripted billboard is one step too.
        let before = state
            .document()
            .expect("doc")
            .object(0)
            .expect("root")
            .elements
            .clone();
        state
            .apply_step("billboard=effect_glow")
            .expect("billboard");
        assert!(state.undo());
        let after = state
            .document()
            .expect("doc")
            .object(0)
            .expect("root")
            .elements
            .clone();
        assert_eq!(after, before);
    }

    #[test]
    fn redo_is_gone_after_a_new_edit_and_the_panel_has_nothing_to_undo_without_an_effect() {
        let mut state = fresh("Branch");
        edit(&mut state, false, |doc| doc.name = "A".to_string());
        assert!(state.undo());
        assert!(state.can_redo());
        edit(&mut state, false, |doc| doc.name = "B".to_string());
        assert!(!state.can_redo(), "a new edit ends the redo branch");
        let empty = ParticlesState::new();
        assert!(!empty.can_undo());
        assert!(!empty.can_redo());
    }

    /// EDT-06: every panel edit is one named project History step; undo and redo name none.
    #[test]
    fn each_edit_is_one_named_history_step() {
        let mut state = fresh("Steps");
        assert!(state.take_steps().is_empty(), "the first effect is no edit");
        state.apply_step("count=24").expect("count");
        edit(&mut state, false, |doc| {
            doc.add_element(0, Element::Mesh("dust".into()));
        });
        // A drag over two frames is one step.
        edit(&mut state, true, |doc| doc.name = "Steps2".to_string());
        edit(&mut state, true, |doc| doc.name = "Steps23".to_string());
        let steps = state.take_steps();
        let names: Vec<&str> = steps.iter().map(Step::name).collect();
        assert_eq!(
            names,
            [
                "Steps: particle count",
                "Steps: added an element",
                "Steps2: renamed"
            ]
        );
        assert!(steps.iter().all(|step| step.owner() == Owner::Effect));
        assert!(state.undo());
        assert!(state.redo());
        assert!(state.take_steps().is_empty(), "undo and redo note nothing");
        state.apply_step("new=Other").expect("replace");
        let steps = state.take_steps();
        assert_eq!(steps.len(), 1);
        assert_eq!(steps[0].name(), "new effect 'Other'");
    }

    /// EDT-01 against the install: the new effect shows in the mod's list, the assignment waits
    /// for the one Save, is one step, and its undo leaves the register as it was.
    #[test]
    fn corpus_an_assignment_is_one_staged_step_and_undo_takes_it_back() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let dir = std::env::temp_dir().join(format!("of-effects-assign-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("the project folder");
        crate::staged::set_root(Some(dir.clone()));
        let mut state = ParticlesState::new();
        state.load(&install);
        if state.shipped().is_none() {
            println!("skip: the install does not load");
            return;
        }
        state.set_mod_dir(&dir);
        state.apply_step("new=AssignProbe").expect("new");
        state.apply_step("count=24").expect("edit");
        state.save().expect("save");
        crate::staged::flush().expect("flush");
        state.refresh_mod();
        assert_eq!(state.probe("mod.count").as_deref(), Some("1"));
        assert_eq!(state.probe("cues.count").as_deref(), Some("0"));
        state.take_steps();

        state.apply_step("dialog=18,hit").expect("dialog");
        assert_eq!(state.assign_problem(), None);
        assert_eq!(state.line_row(18).map(|l| l.name.as_str()), Some("Pain"));
        state.apply_step("confirm").expect("assign");
        let register = dir.join(lua_sources::EFFECT_REGISTER);
        assert!(crate::staged::is_pending(&register), "it waits for Save");
        assert!(!register.exists());
        assert_eq!(state.cue_now(18, "hit").as_deref(), Some("AssignProbe"));
        let steps = state.take_steps();
        assert_eq!(steps.len(), 1, "one assignment, one step");
        assert_eq!(steps[0].name(), "Pain hit: DefaultBlack -> AssignProbe");
        state.refresh_mod();
        assert_eq!(
            state.probe("cues.list").as_deref(),
            Some("18 hit: DefaultBlack -> AssignProbe")
        );

        // Undo before the Save: nothing is left waiting.
        assert!(state.undo());
        assert_eq!(crate::staged::pending_count(), 0);
        state.refresh_mod();
        assert_eq!(state.cue_now(18, "hit").as_deref(), Some("DefaultBlack"));
        // Redo, Save, undo again: the copy the assignment made is taken away by the next Save.
        assert!(state.redo());
        crate::staged::flush().expect("flush");
        assert!(register.is_file());
        assert!(state.undo());
        crate::staged::flush().expect("flush");
        assert!(!register.exists());

        // A cue another writer added since the step survives its undo.
        assert!(state.redo());
        let root = lua_sources::root(&install);
        lua_cue::write(&dir, &root, 18, "world", "AssignProbe").expect("another cue");
        assert!(state.undo());
        let text = crate::staged::read(&register).expect("the register stays");
        assert_eq!(
            lua_cue::lookup(&text, 18, 3).unwrap().as_deref(),
            Some("DefaultBlack")
        );
        assert_eq!(
            lua_cue::lookup(&text, 18, 2).unwrap().as_deref(),
            Some("AssignProbe")
        );

        // Refusals: a line with no table, and an effect nobody defines.
        state.apply_step("dialog=60000,hit").expect("dialog");
        assert!(state
            .assign_problem()
            .expect("refused")
            .contains("no SpellEffect table"));
        state
            .apply_step("dialog=18,cast,NoSuchEffect")
            .expect("dialog");
        let error = state.apply_step("confirm").expect_err("unknown effect");
        assert!(error.contains("not an effect"), "{error}");

        crate::staged::discard();
        crate::staged::set_root(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_effect_name_follows_the_field() {
        let mut state = ParticlesState::new();
        state.autoload = true;
        state.apply_step("new=Names").expect("new");
        state.name = "Renamed".to_string();
        let _ = frame(&mut state);
        assert_eq!(state.document().expect("document").name, "Renamed");
    }

    /// EDAUD-46 review: an effects read whose thread dies without a result (a panic included)
    /// is never mistaken for one still running — the job is cleared and the section says why.
    #[test]
    fn a_panicking_effects_read_clears_its_job_and_says_so() {
        let mut state = ParticlesState::new();
        state.load_job = Some(crate::background::Job::start(
            "Loading the effects",
            |_: &_| -> Result<Shipped, String> {
                panic!("the effects read blew up");
            },
        ));
        for _ in 0..500 {
            state.follow_load();
            if state.load_job.is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(state.load_job.is_none(), "the failed slot is cleared");
        let (is_error, text) = state.notice.as_ref().expect("the section says why");
        assert!(is_error);
        assert!(text.contains("the effects read failed"), "{text}");
        assert!(text.contains("panic"), "{text}");
    }
}
