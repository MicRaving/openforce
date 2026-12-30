// SPDX-License-Identifier: GPL-3.0-or-later
//! The Spells editor (UX-16): its own rail view, a list / detail / inspector workspace in the
//! shared pane look.
//!
//! ```text
//!  ┌ Spell lines ────────────┬ <line> ──────────────────────────────┬ Visual effects ──────────┐
//!  │ search · changed only   │ (the cue's live preview when asked)  │ cast / resolve / hit ...  │
//!  │ Fire — 12 lines         │ school · handle · handler            │ effect name · Preview     │
//!  │   Fireburst  (3 levels) │ the level rows, every stat in place  │ Show in Effects          │
//!  │   ...                   │ the handler parameters · the hooks   │ the cue's object tree    │
//!  └─────────────────────────┴──────────────────────────────────────┴──────────────────────────┘
//! ```
//!
//! All stats are read from the loaded database through [`TableDoc`], and an edit is written
//! through [`super::edit`] into the existing overlay (the same `data/2002.json` a hand-written mod
//! carries). Every write is one named project-History step on [`Owner::Spells`], and Ctrl+Z routes
//! it to this document's own stack; the editor has no Undo/Redo row of its own (UX-16).
//!
//! The right pane lists the line's effect cues from the shipped effect library. A cue's effect can
//! be **previewed** with the particle editor's own effect preview (copied into a scratch effect
//! document, never written) and **shown in Effects**, which copies it into that editor; the
//! shipped script is never overwritten. The editable half stays what it was: a line's
//! `SpellEffect{...}` table field can be written into the mod's copy of the register file.
//!
//! The hooks fold is read-only because the game does not dispatch them yet
//! (`docs/spec/EVENTS-01.md`).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::rc::Rc;

use egui::RichText;
use sf_render::effects::EffectLibrary;
use sf_render::Art;

use super::data::{
    level_of, relation_name, school_name, target_kind_name, LineMeta, SpellBook, RELATIONS, SPELLS,
    TARGET_KINDS,
};
use super::{cues, edit, hooks};
use crate::dbedit::model::TableDoc;
use crate::dbedit::overlay;
use crate::luadata::{cue as lua_cue, sources as lua_sources};
use crate::particles::doc::FxDoc;
use crate::particles::preview::Preview;
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, BadgeTone, ListRow, PaneSide};

/// The left pane's width, points.
const LIST_WIDTH: f32 = 280.0;
/// The inspector's width, points.
const INSPECTOR_WIDTH: f32 = 310.0;
/// The cue preview's height, points.
const PREVIEW_HEIGHT: f32 = 230.0;

/// The Spells section's state: the document once the install is loaded, the cue library, and the
/// panel's own choices.
pub struct SpellEditState {
    /// The install folder the document was loaded from, as the form shows it.
    install: String,
    /// The mod folder the overlay is exported to (set by the shell from the project).
    mod_dir: String,
    doc: Option<TableDoc>,
    book: Option<SpellBook>,
    /// The install's effect library, or why it could not be read (`EFFECT-01-01`).
    library: Option<Result<EffectLibrary, String>>,
    /// The install's art, opened with the library: the preview loads the cue's meshes from it.
    art: Option<Rc<Art>>,
    /// The selected spell line.
    selected: Option<u16>,
    /// The line a click or a jump asked to bring into view, with the frames left to do it.
    reveal: Option<(u16, u8)>,
    /// The spell row whose parameter grid is open (defaults to the line's first level).
    params_spell: Option<u16>,
    search: String,
    /// A Find command asked to focus the line search (EDAUD-29).
    focus_search: bool,
    changed_only: bool,
    notice: Option<(bool, String)>,
    /// The editable cue registrations of the mod's (or the install's) effect register file, or
    /// why it could not be read; `None` until an install is loaded.
    cue_regs: Option<Result<Vec<lua_cue::Reg>, String>>,
    /// The effect name typed for a `(line, record type)` before it is applied.
    cue_edits: BTreeMap<(u16, u32), String>,
    /// What the last cue write did, or why it did nothing.
    cue_notice: Option<(bool, String)>,
    /// The cue whose effect the centre pane previews.
    preview_cue: Option<(u16, u32)>,
    /// The scratch effect document the preview plays (copied from the cue's object).
    preview_doc: Option<FxDoc>,
    /// The particle editor's own preview, made on the first preview: it has its own device.
    preview: Option<Preview>,
    /// Bumped whenever the previewed cue changes, so the preview rebuilds its library.
    preview_serial: u64,
    /// The effect a "Show in Effects" click asked for; the shell takes it after the frame.
    effect_request: Option<String>,
    /// Whether the one automatic load from `SPELLFORCE_INSTALL` was tried.
    autoload: bool,
    /// The project folder whose saved spell changes the document took on.
    mod_dir_read: Option<PathBuf>,
}

impl Default for SpellEditState {
    fn default() -> Self {
        SpellEditState::new()
    }
}

impl SpellEditState {
    /// EDAUD-29: the Find command focuses the spell line search.
    pub fn request_find(&mut self) {
        self.focus_search = true;
    }

    /// No document yet; the install form starts with `SPELLFORCE_INSTALL` when it is set.
    pub fn new() -> SpellEditState {
        SpellEditState {
            install: std::env::var("SPELLFORCE_INSTALL").unwrap_or_default(),
            mod_dir: String::new(),
            doc: None,
            book: None,
            library: None,
            art: None,
            selected: None,
            reveal: None,
            params_spell: None,
            search: String::new(),
            focus_search: false,
            changed_only: false,
            notice: None,
            cue_regs: None,
            cue_edits: BTreeMap::new(),
            cue_notice: None,
            preview_cue: None,
            preview_doc: None,
            preview: None,
            preview_serial: 0,
            effect_request: None,
            autoload: false,
            mod_dir_read: None,
        }
    }

    /// Load `<install>/data/GameData.cff` (or `<install>/shard0/data/GameData.cff`), read the
    /// effect library over the same install, and select the first line.
    pub fn load(&mut self, install: &Path) {
        self.install = install.display().to_string();
        match TableDoc::load_install(install) {
            Ok(doc) => {
                // One mount of the install's art feeds both the cue library and the preview's
                // meshes; a second open would read the same paks twice.
                let book = SpellBook::load(doc.baseline());
                let art = crate::install::open_art(install, doc.baseline()).map(Rc::new);
                let library = match &art {
                    Ok(art) => EffectLibrary::load(&|path: &str| art.read(path)),
                    Err(e) => Err(e.to_string()),
                };
                self.apply_loaded(install, doc, book, library, art.ok());
            }
            Err(e) => {
                self.doc = None;
                self.book = None;
                self.library = None;
                self.art = None;
                self.notice = Some((true, e));
                self.stop_preview();
            }
        }
    }

    /// Apply a document, its spell book, its effect library and its art handle, read or built
    /// for this install (EDAUD-46): the shell's database load reads the file once for the
    /// tables and this view both, and builds the library on the load's thread over its own
    /// art mount — the art the preview keeps opens here, where the UI owns it.
    pub fn apply_loaded(
        &mut self,
        install: &Path,
        doc: TableDoc,
        book: SpellBook,
        library: Result<EffectLibrary, String>,
        art: Option<Rc<Art>>,
    ) {
        self.install = install.display().to_string();
        self.selected = book.lines().next().map(|line| line.id);
        self.params_spell = None;
        self.art = art;
        self.cue_regs = Some(self.read_cue_regs(install));
        self.cue_edits.clear();
        self.book = Some(book);
        self.doc = Some(doc);
        self.library = Some(library);
        self.notice = None;
        self.stop_preview();
        // The project folder named while the read ran is adopted now: its spell changes could
        // not be read into a document that did not exist yet.
        let dir = PathBuf::from(self.mod_dir.trim());
        if dir.is_dir() {
            self.adopt_mod(&dir);
        }
    }

    /// The mod folder the overlay is written into.
    pub fn set_mod_dir(&mut self, dir: &Path) {
        self.mod_dir = dir.display().to_string();
        let install = PathBuf::from(self.install.trim());
        if install.is_dir() {
            self.cue_regs = Some(self.read_cue_regs(&install));
        }
        self.adopt_mod(dir);
    }

    /// Read the project's saved spell changes into the document, once per folder.
    pub fn adopt_mod(&mut self, dir: &Path) {
        if self.mod_dir_read.as_deref() == Some(dir) {
            return;
        }
        // A folder named while the document was still reading (the shared database autoload)
        // is not recorded: the caller re-adopts when the document has arrived.
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        self.mod_dir_read = Some(dir.to_path_buf());
        if let Err(e) = overlay::read_changes(doc, dir) {
            self.notice = Some((true, e));
        }
    }

    /// Write the document's changes into the project's `data/2002.json` (one Save).
    pub fn save_to_mod(&mut self, dir: &Path) -> Result<usize, String> {
        let Some(doc) = self.doc.as_mut() else {
            return Ok(0);
        };
        Ok(overlay::save_changes(doc, dir)?.len())
    }

    /// Whether a spell edit waits for Save.
    pub fn has_unsaved(&self) -> bool {
        self.doc.as_ref().is_some_and(TableDoc::has_unsaved)
    }

    /// The cue registrations the editor writes: the mod's copy of the effect register file when it
    /// has one, else the install's own `modding/Original Scripts`.
    fn read_cue_regs(&self, install: &Path) -> Result<Vec<lua_cue::Reg>, String> {
        cue_regs_for(install, self.mod_dir.trim())
    }

    /// Feed the section a script step's vocabulary: `spells:line=18` selects a line,
    /// `spells:set=14,ManaUsage,17` edits one level's field, `spells:cue=18,3,Pain` writes a cue,
    /// `spells:effect=18,3` asks the shell for the cue's effect in the Effects editor, and
    /// `spells:preview=18,3[,SECONDS|peak]` plays the cue's effect in the centre pane (a time
    /// holds it still for a capture).
    pub fn apply_step(&mut self, text: &str) -> Result<(), String> {
        let (verb, rest) = text.split_once('=').unwrap_or((text, ""));
        let rest = rest.trim();
        match verb.trim() {
            "line" => {
                let line: u16 = rest
                    .parse()
                    .map_err(|_| format!("spells:line needs a spell line id: '{rest}'"))?;
                self.select_line(line)
            }
            "set" => {
                let parts: Vec<&str> = rest.splitn(3, ',').map(str::trim).collect();
                let (Some(spell), Some(field), Some(value)) =
                    (parts.first(), parts.get(1), parts.get(2))
                else {
                    return Err(format!("spells:set needs SPELL,FIELD,VALUE: '{rest}'"));
                };
                let spell: u16 = spell
                    .parse()
                    .map_err(|_| format!("spells:set: bad spell id '{spell}'"))?;
                let value: u64 = value
                    .parse()
                    .map_err(|_| format!("spells:set: bad value '{value}'"))?;
                let doc = self
                    .doc
                    .as_mut()
                    .ok_or_else(|| "spells:set: no database is loaded".to_string())?;
                edit::set_number(doc, spell, field, value)?;
                if let Some(line) = self.book.as_ref().and_then(|book| book.line_of(spell)) {
                    if self.selected != Some(line) {
                        self.stop_preview();
                    }
                    self.selected = Some(line);
                    self.reveal = Some((line, 4));
                    self.params_spell = None;
                }
                Ok(())
            }
            "cue" => {
                let parts: Vec<&str> = rest.split(',').map(str::trim).collect();
                let (Some(line), Some(kind), Some(name)) =
                    (parts.first(), parts.get(1), parts.get(2))
                else {
                    return Err(format!("spells:cue needs LINE,KIND,NAME: '{rest}'"));
                };
                let line: u16 = line
                    .parse()
                    .map_err(|_| format!("spells:cue: bad line '{line}'"))?;
                let kind: u32 = kind
                    .parse()
                    .map_err(|_| format!("spells:cue: bad record type '{kind}'"))?;
                self.select_line(line)?;
                self.write_cue(line, kind, name).map(|_| ())
            }
            "effect" => {
                let (line, kind) = parse_cue(rest, "spells:effect")?;
                self.select_line(line)?;
                self.request_effect(line, kind)
            }
            "preview" => {
                let parts: Vec<&str> = rest.split(',').map(str::trim).collect();
                let (line, kind) = parse_cue(rest, "spells:preview")?;
                self.select_line(line)?;
                self.preview_effect(line, kind)?;
                // A third field holds the preview still: `peak` (its widest moment) or seconds.
                match parts.get(2).copied() {
                    Some(mode) if !mode.is_empty() => self.preview_at(mode),
                    _ => Ok(()),
                }
            }
            "stop" => {
                self.stop_preview();
                Ok(())
            }
            _ => Err(format!(
                "unknown spells step '{text}'; steps: line=ID, set=SPELL,FIELD,VALUE, \
                 cue=LINE,KIND,NAME, effect=LINE,KIND, preview=LINE,KIND[,SECONDS|peak], stop"
            )),
        }
    }

    /// Read the cue registrations again: the Effects editor assigns cues too.
    pub fn refresh_cues(&mut self) {
        let install = self.install.trim();
        if self.cue_regs.is_some() && !install.is_empty() {
            self.cue_regs = Some(cue_regs_for(Path::new(install), self.mod_dir.trim()));
        }
    }

    /// The editable registration of a cue: the effect name the table gives one line's record type.
    pub fn cue_name(&self, line: u16, kind: u32) -> Option<&str> {
        let regs = self.cue_regs.as_ref()?.as_ref().ok()?;
        regs.iter()
            .find(|reg| reg.editable && reg.line == u32::from(line) && reg.kind == kind)
            .and_then(|reg| reg.name.as_deref())
    }

    /// The effect a line's record type names (its own registration, else the type's default), as
    /// the effect library and the cue panel name it. `None` when no registration names one.
    pub fn effect_name(&self, line: u16, kind: u32) -> Option<String> {
        let regs = self.cue_regs.as_ref()?.as_ref().ok()?;
        cues::effect_name(regs, line, kind)
    }

    /// Ask the shell to show this cue's effect in the Effects editor. The shell drains the request
    /// after the frame (`take_effect_request`), so the click and a scripted step use one path.
    pub fn request_effect(&mut self, line: u16, kind: u32) -> Result<(), String> {
        let Some(name) = self.effect_name(line, kind) else {
            return Err(format!(
                "line {line}'s {} cue has no registered effect name to open",
                cues::label(kind)
            ));
        };
        self.request_named_effect(&name);
        Ok(())
    }

    /// Queue an effect by its own name for **Show in Effects** (the resolved form of
    /// [`SpellEditState::request_effect`]; the shell copies it into the Effects editor).
    pub fn request_named_effect(&mut self, name: &str) {
        if !name.trim().is_empty() {
            self.effect_request = Some(name.trim().to_string());
        }
    }

    /// The effect a "Show in Effects" click asked for, taken once by the shell.
    pub fn take_effect_request(&mut self) -> Option<String> {
        self.effect_request.take()
    }

    /// Play one cue's effect in the centre pane: copy the cue's object tree into a scratch effect
    /// document (the particle editor's preview takes it) and make the preview on first use.
    pub fn preview_effect(&mut self, line: u16, kind: u32) -> Result<(), String> {
        let doc = self.preview_document(line, kind)?;
        self.preview_doc = Some(doc);
        self.preview_cue = Some((line, kind));
        self.preview_serial = self.preview_serial.wrapping_add(1);
        match &mut self.preview {
            Some(preview) => {
                // A new cue starts at its own beginning (a capture can hold it later).
                preview.clock = 0.0;
                preview.playing = true;
            }
            None => self.preview = Some(Preview::new()),
        }
        Ok(())
    }

    /// The scratch effect document a cue's preview plays: the cue's object copied out of the
    /// install's library, named after the effect and the line. It writes nothing.
    fn preview_document(&self, line: u16, kind: u32) -> Result<FxDoc, String> {
        let library = match self.library.as_ref() {
            Some(Ok(library)) => library,
            Some(Err(e)) => return Err(e.clone()),
            None => return Err("the effect library is not loaded".to_string()),
        };
        let object = cues::cues(library, line)
            .into_iter()
            .find(|cue| cue.kind == kind)
            .and_then(|cue| cue.object)
            .ok_or_else(|| {
                format!(
                    "line {line}'s {} cue draws no object, so there is nothing to preview",
                    cues::label(kind)
                )
            })?;
        let name = self
            .effect_name(line, kind)
            .unwrap_or_else(|| format!("line {line} {}", cues::label(kind)));
        FxDoc::from_library(library, object, format!("{name} · line {line}"))
            .ok_or_else(|| format!("effect object #{object} is not in the library"))
    }

    /// The scratch document the preview plays, for the panel and its tests.
    pub fn preview_document_shown(&self) -> Option<&FxDoc> {
        self.preview_doc.as_ref()
    }

    /// Stop the preview and drop its scratch document (the preview device stays for the next
    /// request).
    pub fn stop_preview(&mut self) {
        self.preview_cue = None;
        self.preview_doc = None;
    }

    /// Hold a running preview still: `peak` (the moment the effect's drawing is widest) or a
    /// number of seconds. A scripted capture uses it so the picture is a burst, not the moment
    /// after the effect wrapped.
    pub fn preview_at(&mut self, mode: &str) -> Result<(), String> {
        let Some(doc) = self.preview_doc.as_ref() else {
            return Err("there is no preview to hold still".to_string());
        };
        let Some(preview) = self.preview.as_mut() else {
            return Err("there is no preview to hold still".to_string());
        };
        if mode.eq_ignore_ascii_case("peak") {
            match preview.peak_time(doc) {
                Some(seconds) => {
                    preview.clock = seconds;
                    preview.playing = false;
                    Ok(())
                }
                None => Err("the effect draws nothing, so it has no peak moment".to_string()),
            }
        } else {
            let seconds: f32 = mode
                .parse()
                .map_err(|_| format!("spells:preview: bad time '{mode}' (seconds or peak)"))?;
            preview.clock = seconds.max(0.0);
            preview.playing = false;
            Ok(())
        }
    }

    /// Write one cue: `line`'s `kind` names the effect `name` in the mod's copy of
    /// `object/object_effect_register.lua` (EFFECT-01-02, ASSETS-05 §9).
    ///
    /// The write patches the line's own `SpellEffect{...}` table; the file is parsed and read back
    /// before and after, so a name the table cannot hold never reaches the mod.
    pub fn write_cue(&mut self, line: u16, kind: u32, name: &str) -> Result<PathBuf, String> {
        let install = self.install.trim().to_string();
        if install.is_empty() {
            return Err("load an install first: the base text is its Original Scripts".to_string());
        }
        let mod_dir = self.mod_dir.trim().to_string();
        if mod_dir.is_empty() {
            return Err("the project has no mod folder; a cue edit writes into one".to_string());
        }
        let field = lua_cue::field_for(kind)
            .ok_or_else(|| format!("record type {kind} is not a SpellEffect field"))?;
        let root = lua_sources::root(Path::new(&install));
        let result = lua_cue::write(Path::new(&mod_dir), &root, u32::from(line), field, name);
        self.cue_regs = Some(cue_regs_for(Path::new(&install), &mod_dir));
        match result {
            Ok(write) => {
                self.cue_notice = Some((
                    false,
                    format!(
                        "wrote {} ({}): line {line}'s {field} names {name}",
                        write.file.display(),
                        if write.copied {
                            "copied from the install first"
                        } else {
                            "the mod's own copy"
                        }
                    ),
                ));
                Ok(write.file)
            }
            Err(e) => {
                self.cue_notice = Some((true, e.clone()));
                Err(e)
            }
        }
    }

    /// Select a spell line by id, as a click in the list does.
    pub fn select_line(&mut self, id: u16) -> Result<(), String> {
        let Some(book) = &self.book else {
            return Err("no database is loaded".to_string());
        };
        if book.line(id).is_none() {
            return Err(format!("there is no spell line {id}"));
        }
        if self.selected != Some(id) {
            self.stop_preview();
        }
        self.selected = Some(id);
        self.reveal = Some((id, 4));
        self.params_spell = None;
        Ok(())
    }

    /// Duplicate the selected spell line (EDAUD-18): the line row and each of its spell rows to
    /// free ids, the copy selected and revealed.
    pub fn duplicate_selected_line(&mut self) -> Result<u16, String> {
        let Some(selected) = self.selected else {
            return Err("select a line to duplicate".to_string());
        };
        let Some(doc) = self.doc.as_mut() else {
            return Err("no database is loaded".to_string());
        };
        let Some(book) = self.book.as_mut() else {
            return Err("no database is loaded".to_string());
        };
        let new = edit::duplicate_line(doc, book, selected)?;
        if self.selected != Some(new) {
            self.stop_preview();
        }
        self.selected = Some(new);
        self.reveal = Some((new, 4));
        self.params_spell = None;
        Ok(new)
    }

    /// The selected spell line, for the project's saved session (UX-22).
    pub fn selected_line(&self) -> Option<u16> {
        self.selected
    }

    /// The open document, for tests and the shell.
    pub fn doc(&self) -> Option<&TableDoc> {
        self.doc.as_ref()
    }

    /// Take back the document's last spell edit (Ctrl+Z through the project History).
    pub fn undo(&mut self) -> bool {
        let undone = self.doc.as_mut().is_some_and(TableDoc::undo);
        if undone {
            self.sync_book_to_doc();
        }
        undone
    }

    /// Make the last undone spell edit again (Ctrl+Y through the project History).
    pub fn redo(&mut self) -> bool {
        let redone = self.doc.as_mut().is_some_and(TableDoc::redo);
        if redone {
            self.sync_book_to_doc();
        }
        redone
    }

    /// The book follows the document's line rows: a duplicated line the Undo took back leaves
    /// the list (the selection with it), and a duplicate the Redo brought back re-enters it
    /// with its meta and levels read from the document's own rows.
    fn sync_book_to_doc(&mut self) {
        let Some(doc) = self.doc.as_ref() else {
            return;
        };
        let doc_lines: std::collections::BTreeSet<u16> = doc
            .keys(super::data::SPELL_LINES)
            .into_iter()
            .filter_map(|key| u16::try_from(key).ok())
            .collect();
        let mut remove: Vec<u16> = Vec::new();
        let mut add: Vec<super::data::LineMeta> = Vec::new();
        if let Some(book) = self.book.as_ref() {
            let book_lines: std::collections::BTreeSet<u16> =
                book.lines().map(|line| line.id).collect();
            for id in book_lines.difference(&doc_lines) {
                remove.push(*id);
            }
            for id in doc_lines.difference(&book_lines) {
                let levels: Vec<u16> = doc
                    .keys(super::data::SPELLS)
                    .into_iter()
                    .filter(|key| {
                        doc.value_of(super::data::SPELLS, *key, "SpellLine")
                            .and_then(|v| v.as_u64())
                            == Some(u64::from(*id))
                    })
                    .filter_map(|key| u16::try_from(key).ok())
                    .collect();
                add.push(edit::line_meta_from(doc, *id, levels));
            }
        }
        let lost = self.selected.is_some_and(|id| !doc_lines.contains(&id));
        let Some(book) = self.book.as_mut() else {
            return;
        };
        for id in remove {
            book.remove_line(id);
        }
        for meta in add {
            book.insert_line(meta);
        }
        if lost {
            self.selected = book.lines().next().map(|line| line.id);
            self.stop_preview();
        }
    }

    /// The edits committed since the shell last drained the History hook.
    pub fn take_steps(&mut self) -> Vec<crate::ui::history::Step> {
        self.doc
            .as_mut()
            .map(TableDoc::take_steps)
            .unwrap_or_default()
    }

    /// The document's number: the shell forgets the Spells steps when a different one shows up.
    pub fn serial(&self) -> Option<u64> {
        self.doc.as_ref().map(TableDoc::serial)
    }

    /// Use an already loaded document (the tests' synthetic spell table).
    #[cfg(test)]
    pub fn set_test_doc(&mut self, doc: TableDoc) {
        self.book = Some(SpellBook::load(doc.baseline()));
        self.doc = Some(doc);
        self.autoload = true;
    }

    /// The install's effect library once it was read.
    pub fn library(&self) -> Option<&EffectLibrary> {
        match &self.library {
            Some(Ok(library)) => Some(library),
            _ => None,
        }
    }

    /// Load once from `SPELLFORCE_INSTALL` when the section is first shown without a document.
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
}

/// `LINE,KIND` of a cue step.
fn parse_cue(rest: &str, step: &str) -> Result<(u16, u32), String> {
    let parts: Vec<&str> = rest.split(',').map(str::trim).collect();
    let (Some(line), Some(kind)) = (parts.first(), parts.get(1)) else {
        return Err(format!("{step} needs LINE,KIND: '{rest}'"));
    };
    let line: u16 = line
        .parse()
        .map_err(|_| format!("{step}: bad line '{line}'"))?;
    let kind: u32 = kind
        .parse()
        .map_err(|_| format!("{step}: bad record type '{kind}'"))?;
    Ok((line, kind))
}

/// Draw the Spells section into `ui`.
pub fn show(ui: &mut egui::Ui, state: &mut SpellEditState) {
    if state.doc.is_none() {
        state.autoload();
        if state.doc.is_none() {
            load_form(ui, state);
            return;
        }
    }
    // The section's orientation row (EDAUD-39): the spells editor used to open on "Reset line".
    widgets::section_header(
        ui,
        Icon::Spell,
        "Spells",
        "the game's spell lines, their levels and the effect cues",
        |_| {},
    );
    toolbar(ui, state);
    if let Some((is_error, text)) = &state.notice {
        let theme = style::theme(ui.ctx());
        ui.colored_label(
            if *is_error { theme.error } else { theme.ok },
            text.as_str(),
        );
    }
    ui.separator();

    let SpellEditState {
        doc,
        book,
        library,
        art,
        selected,
        reveal,
        params_spell,
        search,
        focus_search,
        changed_only,
        notice,
        cue_regs,
        cue_edits,
        cue_notice,
        preview_cue,
        preview_doc,
        preview,
        preview_serial,
        effect_request,
        ..
    } = state;
    let (Some(doc), Some(book)) = (doc.as_mut(), book.as_ref()) else {
        return;
    };
    let mut cue_action: Option<(u16, u32, String)> = None;
    let mut preview_request: Option<(u16, u32)> = None;
    {
        let mut view = Spells {
            doc,
            book,
            library,
            art: art.as_deref(),
            selected,
            reveal,
            params_spell,
            search,
            focus_search,
            changed_only,
            notice,
            cue_regs,
            cue_edits,
            cue_notice,
            preview_cue,
            preview_doc,
            preview,
            preview_serial: *preview_serial,
            effect_request,
            cue_action: &mut cue_action,
            preview_request: &mut preview_request,
        };
        view.workspace(ui);
    }
    if let Some((line, kind, name)) = cue_action {
        // The panel's own notice line carries the reason when this fails.
        let _ = state.write_cue(line, kind, &name);
    }
    if let Some((line, kind)) = preview_request {
        if let Err(error) = state.preview_effect(line, kind) {
            state.cue_notice = Some((true, error));
        }
    }
}

/// The form shown until a database is loaded.
fn load_form(ui: &mut egui::Ui, state: &mut SpellEditState) {
    let theme = style::theme(ui.ctx());
    ui.label("Load the game's database (GameData.cff) to edit its spells.");
    ui.horizontal(|ui| {
        ui.label(
            RichText::new(if state.install.trim().is_empty() {
                style::NO_GAME_FOLDER.to_string()
            } else {
                format!("Game folder: {}", state.install)
            })
            .small()
            .color(theme.mute),
        );
        if ui
            .add_enabled(!state.install.trim().is_empty(), egui::Button::new("Load"))
            .on_disabled_hover_text("Choose the game folder in Settings first")
            .clicked()
        {
            let install = PathBuf::from(state.install.trim());
            state.load(&install);
        }
    });
    if let Some((_, text)) = &state.notice {
        ui.colored_label(theme.error, text.as_str());
    }
}

/// Reset line, the changes count, the one-Save sentence and the display language (UX-16: no
/// Undo/Redo row of the editor's own; the project History owns Ctrl+Z).
fn toolbar(ui: &mut egui::Ui, state: &mut SpellEditState) {
    let theme = style::theme(ui.ctx());
    let SpellEditState {
        doc,
        selected,
        book,
        ..
    } = state;
    let Some(doc) = doc.as_mut() else {
        return;
    };
    let mut duplicate = false;
    ui.horizontal_wrapped(|ui| {
        let line_changed = selected.is_some_and(|line| {
            book.as_ref()
                .and_then(|book| book.line(line))
                .is_some_and(|line| line_changed(doc, line))
        });
        if ui
            .add_enabled(line_changed, egui::Button::new("Reset line"))
            .on_hover_text("put every level of this line back to the game's values, in one step")
            .clicked()
        {
            if let (Some(line), Some(book)) = (*selected, book.as_ref()) {
                if let Some(meta) = book.line(line) {
                    edit::reset_line(doc, &meta.levels);
                }
            }
        }
        if ui
            .add_enabled(selected.is_some(), egui::Button::new("Duplicate"))
            .on_disabled_hover_text("select a line to duplicate")
            .on_hover_text(
                "copy this line and its levels to free ids you can change freely (the original \
                 stays as it is; Ctrl+D does the same)",
            )
            .clicked()
        {
            duplicate = true;
        }
        ui.label(widgets::plural(
            doc.changed_fields(),
            "field changed",
            "fields changed",
        ));
        ui.separator();
        let pending = doc.has_unsaved();
        ui.label(
            RichText::new(if pending {
                "changes are saved with the project (Ctrl+S)"
            } else {
                "no changes"
            })
            .small()
            .color(if pending { theme.accent } else { theme.ok }),
        )
        .on_hover_text("The one Save writes the spells with the tables, the map and the scripts");
        ui.separator();
        let languages = doc.languages();
        let current = doc.language();
        egui::ComboBox::from_id_salt("spells_language")
            .selected_text(crate::ui::language_name(usize::from(current)))
            .show_ui(ui, |ui| {
                for language in languages {
                    if ui
                        .selectable_label(
                            language == current,
                            crate::ui::language_name(usize::from(language)),
                        )
                        .clicked()
                    {
                        doc.set_language(language);
                    }
                }
            });
    });
    if duplicate {
        match state.duplicate_selected_line() {
            Ok(new) => state.notice = Some((false, format!("duplicated the line (new id {new})"))),
            Err(why) => state.notice = Some((true, why)),
        }
    }
}

/// The fields the three panes share for one frame: the document, the book and the panel's own
/// choices. A struct keeps the workspace methods readable and the borrows disjoint.
struct Spells<'a> {
    doc: &'a mut TableDoc,
    book: &'a SpellBook,
    library: &'a Option<Result<EffectLibrary, String>>,
    art: Option<&'a Art>,
    selected: &'a mut Option<u16>,
    reveal: &'a mut Option<(u16, u8)>,
    params_spell: &'a mut Option<u16>,
    search: &'a mut String,
    focus_search: &'a mut bool,
    changed_only: &'a mut bool,
    notice: &'a mut Option<(bool, String)>,
    cue_regs: &'a Option<Result<Vec<lua_cue::Reg>, String>>,
    cue_edits: &'a mut BTreeMap<(u16, u32), String>,
    cue_notice: &'a mut Option<(bool, String)>,
    preview_cue: &'a mut Option<(u16, u32)>,
    preview_doc: &'a mut Option<FxDoc>,
    preview: &'a mut Option<Preview>,
    preview_serial: u64,
    effect_request: &'a mut Option<String>,
    cue_action: &'a mut Option<(u16, u32, String)>,
    preview_request: &'a mut Option<(u16, u32)>,
}

impl Spells<'_> {
    /// The three panes: the line list, the selected line and its effect cues.
    fn workspace(&mut self, ui: &mut egui::Ui) {
        let area = ui.available_rect_before_wrap();
        let width = area.width();
        let list_width = LIST_WIDTH.min(width * 0.3).max(210.0);
        let inspector_width = INSPECTOR_WIDTH.min(width * 0.34).max(240.0);
        let list_rect =
            egui::Rect::from_min_max(area.min, egui::pos2(area.min.x + list_width, area.max.y));
        let inspector_rect = egui::Rect::from_min_max(
            egui::pos2(area.max.x - inspector_width, area.min.y),
            area.max,
        );
        let centre_rect = egui::Rect::from_min_max(
            egui::pos2(list_rect.max.x + style::SPACE_2, area.min.y),
            egui::pos2(inspector_rect.min.x - style::SPACE_2, area.max.y),
        );
        {
            let mut list = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(list_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            self.list_pane(&mut list);
        }
        {
            let mut centre = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(centre_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            self.centre_pane(&mut centre);
        }
        {
            let mut inspector = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(inspector_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            self.inspector_pane(&mut inspector);
        }
        ui.advance_cursor_after_rect(area);
    }

    /// The left pane: the search, the filters and the lines grouped by magic school.
    fn list_pane(&mut self, ui: &mut egui::Ui) {
        let caption = format!(
            "{} lines · {} used",
            self.book.line_count(),
            self.book.used_line_count()
        );
        widgets::pane(
            ui,
            PaneSide::List,
            Some(Icon::Spell),
            "Spell lines",
            Some(&caption),
            |ui| {
                self.list_body(ui);
            },
        );
    }

    fn list_body(&mut self, ui: &mut egui::Ui) {
        let theme = style::theme(ui.ctx());
        ui.horizontal(|ui| {
            let search =
                crate::ui::widgets::search_field(ui, self.search, "Line name, handle or id");
            if *self.focus_search {
                search.request_focus();
                *self.focus_search = false;
            }
            search.on_hover_text(
                "The lines' own names in the document's language, their handles and ids",
            );
        });
        ui.horizontal_wrapped(|ui| {
            let on = *self.changed_only;
            if widgets::chip(ui, "Changed only", on)
                .on_hover_text("only the lines whose spell rows carry an edit")
                .clicked()
            {
                *self.changed_only = !on;
            }
            ui.label(
                RichText::new(format!(
                    "{} spells · {} used",
                    self.book.spell_count(),
                    self.book.used_line_count()
                ))
                .small()
                .color(theme.mute),
            );
        });
        ui.separator();
        let needle = self.search.trim().to_lowercase();
        egui::ScrollArea::vertical()
            .id_salt("spell_lines")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let mut any = false;
                // Each shown group's header and extent, for the header pinned over the list.
                let mut groups: Vec<(String, egui::Rect)> = Vec::new();
                let top = ui.clip_rect().top();
                for (school, lines) in self.book.by_school() {
                    let visible: Vec<&LineMeta> = lines
                        .into_iter()
                        .filter(|line| !*self.changed_only || line_changed(self.doc, line))
                        .filter(|line| matches_search(self.doc, line, &needle))
                        .collect();
                    if visible.is_empty() {
                        continue;
                    }
                    any = true;
                    let heading = school_heading(school, visible.len());
                    let group_top = ui.cursor().top();
                    egui::CollapsingHeader::new(RichText::new(&heading).strong())
                        .id_salt(("school", school))
                        .default_open(true)
                        .show(ui, |ui| {
                            for line in visible {
                                let name = line_name(self.doc, line);
                                let changed = line_changed(self.doc, line);
                                let rows = self.book.rows_words(line);
                                let subtitle = format!("line {} · {rows}", line.id);
                                let tip = format!(
                                    "{name}\nline {} · {} · {rows}{}",
                                    line.id,
                                    school_name(line.school),
                                    if changed { " · changed" } else { "" }
                                );
                                let row = ListRow {
                                    icon: Some(Icon::Spell),
                                    thumbnail: None,
                                    title: &name,
                                    subtitle: Some(&subtitle),
                                    selected: *self.selected == Some(line.id),
                                    badge: changed.then_some(("changed", BadgeTone::Accent)),
                                    tooltip: Some(&tip),
                                };
                                let id = egui::Id::unique(("spell-line", line.id));
                                let response = widgets::list_row(ui, id, row);
                                if self.reveal.map(|(id, _)| id) == Some(line.id) {
                                    response.scroll_to_me(Some(egui::Align::Center));
                                }
                                if response.clicked() {
                                    *self.selected = Some(line.id);
                                    *self.params_spell = None;
                                    *self.reveal = None;
                                    // The preview belongs to the line that asked for it.
                                    *self.preview_cue = None;
                                    *self.preview_doc = None;
                                }
                            }
                        });
                    let extent = egui::Rect::from_x_y_ranges(
                        ui.max_rect().x_range(),
                        group_top..=ui.cursor().top(),
                    );
                    groups.push((heading, extent));
                }
                // The school of the rows at the top stays on show while its own header is
                // scrolled away, so the list always reads as grouped.
                if let Some((heading, extent)) = pinned_group(&groups, top) {
                    let bar = egui::Rect::from_min_size(
                        egui::pos2(extent.left(), top),
                        egui::vec2(extent.width(), SCHOOL_BAR),
                    );
                    ui.painter()
                        .rect_filled(bar, egui::CornerRadius::ZERO, theme.bg3);
                    ui.painter().text(
                        bar.left_center() + egui::vec2(style::SPACE_2, 0.0),
                        egui::Align2::LEFT_CENTER,
                        heading,
                        egui::FontId::proportional(style::BODY),
                        theme.text,
                    );
                }
                if !any {
                    ui.add_space(style::SPACE_4);
                    ui.label(
                        RichText::new("No line matches. Clear the search or the filter.")
                            .small()
                            .color(theme.mute),
                    );
                }
            });
        // A jump or a script step brings its line into view over a few frames (the group may be
        // laid out a frame after the selection).
        if let Some((id, frames)) = *self.reveal {
            if frames > 1 {
                *self.reveal = Some((id, frames - 1));
                ui.ctx().request_repaint();
            } else {
                *self.reveal = None;
            }
        }
    }

    /// The centre pane: the selected line's stats, the level rows and the parameters, with the
    /// previewed cue's effect above them.
    fn centre_pane(&mut self, ui: &mut egui::Ui) {
        let line = self.selected.and_then(|id| self.book.line(id));
        let title = line.map_or_else(
            || "Spell lines".to_string(),
            |line| line_name(self.doc, line),
        );
        let caption = line.map(|line| line_caption(self.book, line));
        widgets::pane(
            ui,
            PaneSide::Centre,
            Some(Icon::Spell),
            &title,
            caption.as_deref(),
            |ui| {
                self.centre_body(ui);
            },
        );
    }

    fn centre_body(&mut self, ui: &mut egui::Ui) {
        let Some(line_id) = *self.selected else {
            egui::Frame::NONE
                .inner_margin(egui::Margin::same(style::SPACE_4 as i8))
                .show(ui, |ui| {
                    ui.label(
                        RichText::new("Pick a spell line on the left to see and edit it.")
                            .color(style::theme(ui.ctx()).dim),
                    );
                });
            return;
        };
        let Some(line) = self.book.line(line_id) else {
            ui.label(format!("there is no spell line {line_id}"));
            return;
        };
        if let (Some(doc), Some(preview)) = (self.preview_doc.as_ref(), self.preview.as_mut()) {
            preview_band(
                ui,
                preview,
                doc,
                self.preview_serial,
                self.art,
                *self.preview_cue,
            );
        }
        egui::ScrollArea::vertical()
            .id_salt(("spell_detail", line_id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.set_max_width(ui.available_width());
                line_detail(
                    ui,
                    self.doc,
                    self.book,
                    line,
                    self.params_spell,
                    self.notice,
                );
                ui.add_space(style::SPACE_2);
                egui::CollapsingHeader::new("Spell event hooks (live in the game)")
                    .id_salt("spell_hooks")
                    .default_open(false)
                    .show(ui, hooks_panel);
            });
    }

    /// The right pane: the line's effect cues, their names, the links and the object tree.
    fn inspector_pane(&mut self, ui: &mut egui::Ui) {
        widgets::pane(
            ui,
            PaneSide::Inspector,
            Some(Icon::Sparkles),
            "Visual effects",
            Some("the line's cues"),
            |ui| {
                self.effects_body(ui);
            },
        );
    }

    fn effects_body(&mut self, ui: &mut egui::Ui) {
        let theme = style::theme(ui.ctx());
        let Some(line_id) = *self.selected else {
            ui.add_space(style::SPACE_2);
            ui.label(
                RichText::new("Pick a line to see the effects its cues play.")
                    .small()
                    .color(theme.mute),
            );
            return;
        };
        let library = match self.library {
            Some(Ok(library)) => library,
            Some(Err(e)) => {
                ui.colored_label(
                    theme.error,
                    format!("the effect library could not be read: {e}"),
                );
                return;
            }
            None => {
                // The empty state's form (EDAUD-19), centred like the other sections': the
                // library loads with the spell editor's data, so the way out is a reload.
                ui.vertical_centered(|ui| {
                    ui.add_space(24.0);
                    ui.label(
                        RichText::new("The effect library is not loaded")
                            .size(style::HEADING)
                            .color(style::theme(ui.ctx()).dim),
                    );
                    ui.add_space(style::SPACE_2);
                    ui.label(
                        RichText::new(
                            "Reload the spells: the Spells rail item reads it with the game data.",
                        )
                        .small()
                        .color(style::theme(ui.ctx()).mute),
                    );
                });
                return;
            }
        };
        if let Some(Err(e)) = self.cue_regs {
            ui.colored_label(
                theme.error,
                format!("the cue table could not be read (the mod's copy is not editable): {e}"),
            );
        }
        if let Some((is_error, text)) = self.cue_notice.as_ref() {
            ui.colored_label(
                if *is_error { theme.error } else { theme.ok },
                text.as_str(),
            );
        }
        let cues = cues::cues(library, line_id);
        egui::ScrollArea::vertical()
            .id_salt(("spell_effects", line_id))
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for cue in cues {
                    ui.add_space(style::SPACE_2);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(cue.label).strong());
                        ui.label(
                            RichText::new(format!("({})", cues::when(cue.kind)))
                                .small()
                                .color(theme.mute),
                        );
                    });
                    match cue.object {
                        None => {
                            ui.label(
                                RichText::new(
                                    "no object: this record type draws nothing for the line",
                                )
                                .small()
                                .color(theme.mute),
                            );
                            continue;
                        }
                        Some(object) => {
                            let name = self.effect_name(line_id, cue.kind);
                            let in_library = name
                                .as_deref()
                                .and_then(|name| library.named(name))
                                .is_some();
                            ui.horizontal_wrapped(|ui| {
                                match &name {
                                    Some(name) => {
                                        ui.label(RichText::new(name).monospace());
                                    }
                                    None => {
                                        ui.label(
                                            RichText::new("no effect name registered")
                                                .small()
                                                .color(theme.mute),
                                        );
                                    }
                                }
                                if ui
                                    .add_enabled(
                                        in_library,
                                        egui::Button::new("Show in Effects").small(),
                                    )
                                    .on_hover_text(
                                        "open this effect in the Effects editor; it copies the \
                                         shipped effect first, so the install stays untouched",
                                    )
                                    .clicked()
                                {
                                    *self.effect_request = name.clone();
                                }
                                let previewing = *self.preview_cue == Some((line_id, cue.kind));
                                if ui
                                    .add_enabled(object_has_movie(library, object), {
                                        egui::Button::new(if previewing {
                                            "Stop preview"
                                        } else {
                                            "Preview"
                                        })
                                        .small()
                                    })
                                    .on_hover_text(
                                        "play the cue's effect here with the particle editor's \
                                         live preview",
                                    )
                                    .clicked()
                                {
                                    if previewing {
                                        *self.preview_cue = None;
                                        *self.preview_doc = None;
                                    } else {
                                        *self.preview_request = Some((line_id, cue.kind));
                                    }
                                }
                            });
                            if cue.default {
                                ui.label(
                                    RichText::new("the record type's default object (line 0)")
                                        .small()
                                        .color(theme.mute),
                                );
                            }
                            egui::CollapsingHeader::new("What the cue draws")
                                .id_salt(("spell_cue_tree", line_id, cue.kind))
                                .default_open(false)
                                .show(ui, |ui| {
                                    for entry in cues::object_lines(library, object) {
                                        let indent = "  ".repeat(usize::from(entry.depth) + 1);
                                        ui.add(
                                            egui::Label::new(
                                                RichText::new(format!("{indent}{}", entry.text))
                                                    .monospace()
                                                    .small(),
                                            )
                                            .wrap(),
                                        );
                                    }
                                });
                            cue_editor(
                                ui,
                                self.cue_regs,
                                self.cue_edits,
                                self.cue_action,
                                line_id,
                                cue.kind,
                            );
                        }
                    }
                }
            });
    }

    fn effect_name(&self, line: u16, kind: u32) -> Option<String> {
        let regs = self.cue_regs.as_ref()?.as_ref().ok()?;
        cues::effect_name(regs, line, kind)
    }
}

/// The editable half of a cue: the line's `SpellEffect{...}` field, applied into the mod.
fn cue_editor(
    ui: &mut egui::Ui,
    cue_regs: &Option<Result<Vec<lua_cue::Reg>, String>>,
    cue_edits: &mut BTreeMap<(u16, u32), String>,
    cue_action: &mut Option<(u16, u32, String)>,
    line: u16,
    kind: u32,
) {
    let theme = style::theme(ui.ctx());
    let editable = cue_regs.as_ref().and_then(|regs| {
        regs.as_ref().ok().and_then(|regs| {
            regs.iter()
                .find(|reg| reg.editable && reg.line == u32::from(line) && reg.kind == kind)
        })
    });
    let Some(reg) = editable else {
        ui.label(
            RichText::new(
                "read-only: this record type is a RegisterEffect call or the type's default, \
                 not a field of the line's SpellEffect table",
            )
            .small()
            .color(theme.mute),
        );
        return;
    };
    let field = reg.field.unwrap_or("hit");
    let existing = reg.name.clone().unwrap_or_default();
    let current = reg.name.clone();
    let buffer = cue_edits.entry((line, kind)).or_insert(existing);
    let mut apply = false;
    // The field shares the inspector's width with its label and the button: on a 240-point
    // inspector a fixed 150 cut the row at the pane's edge (EDT-08's spells row).
    let field_width = (ui.available_width() - 110.0).clamp(70.0, 150.0);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("{field} =")).monospace().small());
        ui.add(
            crate::ui::widgets::line_edit(buffer)
                .desired_width(field_width)
                .hint_text("an EffectSave name"),
        );
        if ui
            .small_button("Apply to the mod")
            .on_hover_text(
                "write the line's SpellEffect table into the mod's copy; every other byte of \
                 the file stays",
            )
            .clicked()
        {
            apply = true;
        }
    });
    if apply {
        *cue_action = Some((line, kind, buffer.clone()));
    }
    let current = current.as_deref().unwrap_or("nothing");
    ui.label(
        RichText::new(format!("the table names {current}"))
            .small()
            .color(theme.mute),
    );
}

/// The previewed effect above the line's details: the particle editor's own preview and its
/// controls, over the scratch document copied from the cue.
fn preview_band(
    ui: &mut egui::Ui,
    preview: &mut Preview,
    doc: &FxDoc,
    revision: u64,
    art: Option<&Art>,
    cue: Option<(u16, u32)>,
) {
    let theme = style::theme(ui.ctx());
    ui.add_space(style::SPACE_1);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new("Preview").strong());
        ui.label(RichText::new(doc.name.as_str()).small().color(theme.mute));
        if let Some((_, kind)) = cue {
            ui.label(
                RichText::new(format!("· {}", cues::when(kind)))
                    .small()
                    .color(theme.mute),
            );
        }
    });
    preview.ui(ui, doc, revision, art, PREVIEW_HEIGHT);
    ui.add_space(style::SPACE_2);
    ui.separator();
}

/// Whether an effect object has a movie the preview can play (a light-only object is framed but
/// draws no particles; the button stays available for it too, so this is only a hint).
fn object_has_movie(
    library: &EffectLibrary,
    object: sf_render::effects::library::ObjectId,
) -> bool {
    library
        .objects
        .get(object)
        .is_some_and(|entry| entry.movie.is_some())
}

/// The selected line's caption: its id, school and what rows it holds.
fn line_caption(book: &SpellBook, line: &LineMeta) -> String {
    format!(
        "line {} · {} · {}",
        line.id,
        school_name(line.school),
        book.rows_words(line)
    )
}
/// The height of the pinned school header.
const SCHOOL_BAR: f32 = 22.0;

/// A school group's header, short enough for the list pane: "School: black · 58 lines".
fn school_heading(school: u8, lines: usize) -> String {
    let name = if school == 0 {
        "none"
    } else {
        school_name(school)
    };
    format!("School: {name} · {lines} lines")
}

/// The group whose header has scrolled above `top` while its rows are still under it.
fn pinned_group(groups: &[(String, egui::Rect)], top: f32) -> Option<&(String, egui::Rect)> {
    groups
        .iter()
        .find(|(_, extent)| extent.top() < top - 1.0 && extent.bottom() > top + SCHOOL_BAR)
}

/// Whether a line's spell rows carry an edit.
fn line_changed(doc: &TableDoc, line: &LineMeta) -> bool {
    line.levels
        .iter()
        .any(|spell| doc.is_changed(SPELLS, i64::from(*spell)))
}

/// The line's display name in the document's language, else its handle, else its id.
fn line_name(doc: &TableDoc, line: &LineMeta) -> String {
    if let Some(text) = doc.text(line.text_id) {
        if !text.trim().is_empty() {
            return text.to_string();
        }
    }
    if !line.handle.is_empty() {
        return line.handle.clone();
    }
    format!("line {}", line.id)
}

fn matches_search(doc: &TableDoc, line: &LineMeta, needle: &str) -> bool {
    let needle = needle.trim();
    needle.is_empty()
        || crate::ui::widgets::search_matches(
            needle,
            &format!("{} {} {}", line_name(doc, line), line.handle, line.id),
        )
}

/// The selected line: its flags, handler, per-level stats and the parameter grid.
fn line_detail(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    book: &SpellBook,
    line: &LineMeta,
    params_spell: &mut Option<u16>,
    notice: &mut Option<(bool, String)>,
) {
    let theme = style::theme(ui.ctx());
    let mut meta = format!(
        "handle {} · availability {}",
        if line.handle.is_empty() {
            "none"
        } else {
            line.handle.as_str()
        },
        line.availability
    );
    if line.aura() {
        meta.push_str(" · aura");
    }
    if line.portrait() {
        meta.push_str(" · portrait icon");
    }
    ui.add(egui::Label::new(RichText::new(meta).small().color(theme.mute)).wrap());
    match (book.job_of(line.id), book.job_of_line_info(line.id)) {
        (0, _) => {
            ui.add(
                egui::Label::new(
                    RichText::new(
                        "Handler: none — the spell is stored but the game never casts it.",
                    )
                    .small()
                    .color(theme.warn),
                )
                .wrap(),
            );
        }
        (job, Some(info)) => {
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "Handler {job} {} — shape {}; reads {}",
                        info.name, info.shape, info.params
                    ))
                    .small()
                    .color(theme.dim),
                )
                .wrap(),
            );
        }
        (job, None) => {
            ui.add(
                egui::Label::new(
                    RichText::new(format!(
                        "Handler job {job}; the editor has no description for it."
                    ))
                    .small()
                    .color(theme.dim),
                )
                .wrap(),
            );
        }
    }
    ui.separator();
    let more_columns = is_more_columns(ui);
    level_table(ui, doc, book, line, params_spell, notice, more_columns);
    if more_columns {
        ui.label(
            egui::RichText::new(
                "The table scrolls sideways: Target, Effect range, Params and Reset are past its \
                 right edge at this width.",
            )
            .small()
            .weak(),
        );
    }
    params_grid(ui, doc, book, line, params_spell, notice);
}

/// One row per level: the stats a spell row carries (SPELL-01-01), each editable in place.
fn level_table(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    book: &SpellBook,
    line: &LineMeta,
    params_spell: &mut Option<u16>,
    notice: &mut Option<(bool, String)>,
    more_columns: bool,
) {
    let theme = style::theme(ui.ctx());
    if line.levels.is_empty() {
        ui.label("This line has no spell rows: nothing to cast.");
        return;
    }
    egui::ScrollArea::both()
        .id_salt(("spell_levels", line.id))
        .max_height(320.0)
        .auto_shrink([false, false])
        // The level grid is wider than the centre pane at 1280 and below: the visible bars are
        // what makes every column (Target last among them) reachable (EDT-08's spells row).
        .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
        .show(ui, |ui| {
            // The level grid uses the compact control height: one line per level, with more of
            // the line's levels in view at once.
            ui.spacing_mut().interact_size.y = 24.0;
            ui.spacing_mut().item_spacing.y = 3.0;
            egui::Grid::new(("spell_level_grid", line.id, more_columns))
                .num_columns(if more_columns { 12 } else { 10 })
                .striped(true)
                .spacing([6.0, 3.0])
                .show(ui, |ui| {
                    let mut headers = vec![
                        "Level", "Spell", "Mana", "Cast", "Recast", "Range", "Relation", "Target",
                    ];
                    if more_columns {
                        // The folded columns, back on request (EDAUD-40).
                        headers.push("Power");
                        headers.push("Effect range");
                    }
                    headers.push("Params");
                    headers.push("Reset");
                    for header in headers {
                        let label = ui.label(RichText::new(header).strong());
                        if header == "Range" {
                            label.on_hover_text("the spell's range: minimum .. maximum");
                        }
                    }
                    ui.end_row();
                    for spell in &line.levels {
                        let Some(row) = book.row(*spell) else {
                            continue;
                        };
                        let changed = doc.is_changed(SPELLS, i64::from(*spell));
                        let level = level_of(row)
                            .map(|level| level.to_string())
                            .unwrap_or_else(|| "?".to_string());
                        let label = format!("L{level}");
                        if changed {
                            ui.colored_label(theme.accent, label);
                        } else {
                            ui.label(label);
                        }
                        ui.label(spell.to_string());

                        let mut mana =
                            edit::value_u16(doc, *spell, "ManaUsage").unwrap_or(row.mana);
                        if ui
                            .add_sized(
                                [56.0, 20.0],
                                egui::DragValue::new(&mut mana)
                                    .range(0..=u16::MAX)
                                    .speed(1.0),
                            )
                            .changed()
                        {
                            report(edit::set_u16(doc, *spell, "ManaUsage", mana), notice);
                        }

                        let mut cast =
                            edit::value_u32(doc, *spell, "CastTime").unwrap_or(row.cast_ms);
                        let cast_response = time_drag(ui, &mut cast);
                        if cast_response.changed() {
                            report(edit::set_u32(doc, *spell, "CastTime", cast), notice);
                        }
                        cast_response.on_hover_text(format!(
                            "{} tick{} (ms * 10 / 1000)",
                            cast / 100,
                            crate::ui::widgets::plural_suffix(cast / 100)
                        ));

                        let mut recast =
                            edit::value_u32(doc, *spell, "RecastTime").unwrap_or(row.recast_ms);
                        let recast_response = time_drag(ui, &mut recast);
                        if recast_response.changed() {
                            report(edit::set_u32(doc, *spell, "RecastTime", recast), notice);
                        }
                        recast_response.on_hover_text(format!(
                            "{} tick{} (ms * 10 / 1000)",
                            recast / 100,
                            crate::ui::widgets::plural_suffix(recast / 100)
                        ));

                        let mut min =
                            edit::value_u16(doc, *spell, "RangeMin").unwrap_or(row.min_range);
                        let mut max =
                            edit::value_u16(doc, *spell, "RangeMax").unwrap_or(row.max_range);
                        ui.horizontal(|ui| {
                            if ui
                                .add_sized(
                                    [48.0, 20.0],
                                    egui::DragValue::new(&mut min).range(0..=u16::MAX),
                                )
                                .changed()
                            {
                                report(edit::set_u16(doc, *spell, "RangeMin", min), notice);
                            }
                            ui.label("..");
                            if ui
                                .add_sized(
                                    [48.0, 20.0],
                                    egui::DragValue::new(&mut max).range(0..=u16::MAX),
                                )
                                .changed()
                            {
                                report(edit::set_u16(doc, *spell, "RangeMax", max), notice);
                            }
                        });

                        let relation =
                            edit::value_u8(doc, *spell, "Faction").unwrap_or(row.relation);
                        if let Some(chosen) =
                            u8_combo(ui, ("relation", *spell), relation, RELATIONS, relation_name)
                        {
                            report(edit::set_u8(doc, *spell, "Faction", chosen), notice);
                        }
                        let target =
                            edit::value_u8(doc, *spell, "TargetType").unwrap_or(row.target_kind);
                        if let Some(chosen) = u8_combo(
                            ui,
                            ("target", *spell),
                            target,
                            TARGET_KINDS,
                            target_kind_name,
                        ) {
                            report(edit::set_u8(doc, *spell, "TargetType", chosen), notice);
                        }

                        // Power and Effect range are folded into the level's details below by
                        // default: the table fits 1280 px without sideways scrolling (EDAUD-40);
                        // **More columns** puts the two back in the table.
                        if more_columns {
                            let mut power = edit::value_u16(doc, *spell, "EffectPower")
                                .unwrap_or(row.effect_power);
                            if ui
                                .add_sized(
                                    [56.0, 20.0],
                                    egui::DragValue::new(&mut power).range(0..=u16::MAX),
                                )
                                .changed()
                            {
                                report(edit::set_u16(doc, *spell, "EffectPower", power), notice);
                            }
                            let mut effect_range = edit::value_u16(doc, *spell, "EffectRange")
                                .unwrap_or(row.effect_range);
                            if ui
                                .add_sized(
                                    [56.0, 20.0],
                                    egui::DragValue::new(&mut effect_range).range(0..=u16::MAX),
                                )
                                .changed()
                            {
                                report(
                                    edit::set_u16(doc, *spell, "EffectRange", effect_range),
                                    notice,
                                );
                            }
                        }

                        let selected = *params_spell == Some(*spell);
                        let text = if changed {
                            RichText::new("Params").color(theme.accent)
                        } else {
                            RichText::new("Params")
                        };
                        if ui.selectable_label(selected, text).clicked() {
                            *params_spell = Some(*spell);
                        }
                        if ui
                            .add_enabled(changed, egui::Button::new("Reset"))
                            .on_hover_text("put this level back to the game's values, in one step")
                            .clicked()
                        {
                            edit::reset(doc, *spell);
                        }
                        ui.end_row();
                    }
                });
        });
}

/// The spell editor's Advanced switch (raw milliseconds and `Parameter n`), kept by the context.
fn advanced_flag() -> egui::Id {
    egui::Id::unique("spells_show_advanced")
}

/// The level table's **More columns** switch (EDAUD-40): Power and Effect range fold into the
/// level's details below, so the table fits 1280 px without sideways scrolling; this puts them
/// back into the table for someone who edits them per level.
fn more_columns_flag() -> egui::Id {
    egui::Id::unique("spells_more_columns")
}

fn is_more_columns(ui: &egui::Ui) -> bool {
    ui.data_mut(|d| *d.get_persisted_mut_or_default::<bool>(more_columns_flag()))
}

fn is_advanced(ui: &egui::Ui) -> bool {
    ui.data_mut(|d| *d.get_persisted_mut_or_default::<bool>(advanced_flag()))
}

/// A time stored in milliseconds: seconds in the simple view, the stored number in Advanced.
fn time_drag(ui: &mut egui::Ui, ms: &mut u32) -> egui::Response {
    if is_advanced(ui) {
        return ui.add_sized(
            [72.0, 20.0],
            egui::DragValue::new(ms)
                .range(0..=u32::MAX)
                .speed(10.0)
                .suffix(" ms"),
        );
    }
    let mut seconds = f64::from(*ms) / 1000.0;
    let response = ui.add_sized(
        [72.0, 20.0],
        egui::DragValue::new(&mut seconds)
            .range(0.0..=4_000_000.0)
            .speed(0.1)
            .max_decimals(3)
            .suffix(" s"),
    );
    if response.changed() {
        *ms = u32::try_from(crate::dbedit::simple::seconds_to_ms(seconds)).unwrap_or(u32::MAX);
    }
    response
}

/// One handler parameter as its plain name says: seconds, percent or a number.
fn named_param(ui: &mut egui::Ui, named: &super::params::Named, value: &mut u32) -> bool {
    use super::params::Unit;
    let response = match named.unit {
        Unit::Milliseconds => time_drag(ui, value),
        Unit::Percent => ui.add(egui::DragValue::new(value).range(0..=u32::MAX).suffix(" %")),
        Unit::Plain => ui.add(egui::DragValue::new(value).range(0..=u32::MAX)),
    };
    response.changed()
}

/// The ten handler parameters of one level, edited as numbers (`Params` is a `Raw(40)` field).
fn params_grid(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    book: &SpellBook,
    line: &LineMeta,
    params_spell: &mut Option<u16>,
    notice: &mut Option<(bool, String)>,
) {
    let theme = style::theme(ui.ctx());
    let spell = params_spell.or_else(|| line.levels.first().copied());
    let Some(spell) = spell else {
        return;
    };
    let Some(row) = book.row(spell) else {
        return;
    };
    ui.add_space(style::SPACE_2);
    let level = level_of(row)
        .map(|level| format!("level {level}"))
        .unwrap_or_else(|| "no level".to_string());
    let advanced = is_advanced(ui);
    let more_columns = is_more_columns(ui);
    ui.horizontal_wrapped(|ui| {
        ui.label(RichText::new(format!("Effect values - spell {spell} ({level})")).strong());
        let mut flag = advanced;
        if ui
            .checkbox(&mut flag, "Show advanced")
            .on_hover_text("raw milliseconds and every handler parameter as 'Parameter n'")
            .changed()
        {
            ui.data_mut(|d| d.insert_persisted(advanced_flag(), flag));
        }
        // Power and Effect range live here while they are folded out of the table (EDAUD-40).
        let mut more = more_columns;
        if ui
            .checkbox(&mut more, "More columns")
            .on_hover_text(
                "Power and Effect range back in the level table; the table then scrolls \
                 sideways at 1280 px",
            )
            .changed()
        {
            ui.data_mut(|d| d.insert_persisted(more_columns_flag(), more));
        }
    });
    if !more_columns {
        let mut power = edit::value_u16(doc, spell, "EffectPower").unwrap_or(row.effect_power);
        let mut effect_range =
            edit::value_u16(doc, spell, "EffectRange").unwrap_or(row.effect_range);
        egui::Grid::new(("spell_level_details", spell))
            .num_columns(4)
            .spacing([12.0, 4.0])
            .show(ui, |ui| {
                ui.label("Power");
                if ui
                    .add_sized(
                        [56.0, 20.0],
                        egui::DragValue::new(&mut power).range(0..=u16::MAX),
                    )
                    .changed()
                {
                    report(edit::set_u16(doc, spell, "EffectPower", power), notice);
                }
                ui.label("Effect range");
                if ui
                    .add_sized(
                        [56.0, 20.0],
                        egui::DragValue::new(&mut effect_range).range(0..=u16::MAX),
                    )
                    .changed()
                {
                    report(
                        edit::set_u16(doc, spell, "EffectRange", effect_range),
                        notice,
                    );
                }
                ui.end_row();
            });
    }
    let info = book.job_of_line_info(line.id);
    if let Some(info) = info {
        ui.add(
            egui::Label::new(
                RichText::new(format!("{} reads: {}", info.name, info.params)).small(),
            )
            .wrap(),
        );
    }
    let named = info
        .map(|info| super::params::named(info.job))
        .unwrap_or_default();
    let mut values = edit::params(doc, spell);
    let mut changed = Vec::new();
    egui::Grid::new(("spell_params", spell, advanced))
        .num_columns(2)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            if advanced {
                for (index, value) in values.iter_mut().enumerate() {
                    let name = named.iter().find(|n| n.index == index);
                    ui.label(match name {
                        Some(n) => format!("P{index} {}", n.label),
                        None => format!("Parameter {index}"),
                    });
                    let edited = match name {
                        Some(n) => named_param(ui, n, value),
                        None => ui
                            .add(egui::DragValue::new(value).range(0..=u32::MAX).speed(1.0))
                            .changed(),
                    };
                    if edited {
                        changed.push((index, *value));
                    }
                    ui.end_row();
                }
            } else {
                for n in &named {
                    let Some(value) = values.get_mut(n.index) else {
                        continue;
                    };
                    ui.label(&n.label);
                    if named_param(ui, n, value) {
                        changed.push((n.index, *value));
                    }
                    ui.end_row();
                }
            }
        });
    if named.is_empty() && !advanced {
        ui.label(
            RichText::new("this effect has no plainly named values: tick Show advanced")
                .small()
                .color(theme.mute),
        );
    }
    for (index, value) in changed {
        report(edit::set_param(doc, spell, index, value), notice);
    }
}

/// A combo over `CastType1`/`CastType2`, showing each value's decoded name.
fn u8_combo(
    ui: &mut egui::Ui,
    salt: (&'static str, u16),
    value: u8,
    options: &[u8],
    name: fn(u8) -> &'static str,
) -> Option<u8> {
    let mut chosen = None;
    egui::ComboBox::from_id_salt(salt)
        .selected_text(name(value))
        .width(92.0)
        .show_ui(ui, |ui| {
            for option in options {
                if ui
                    .selectable_label(*option == value, name(*option))
                    .clicked()
                {
                    chosen = Some(*option);
                }
            }
        });
    chosen
}

/// Record an edit's result: a refusal goes to the notice line, never a panic.
fn report(result: Result<(), String>, notice: &mut Option<(bool, String)>) {
    if let Err(e) = result {
        *notice = Some((true, e));
    }
}

/// The cue registrations of the mod's copy (else the install's official text).
fn cue_regs_for(install: &Path, mod_dir: &str) -> Result<Vec<lua_cue::Reg>, String> {
    let root = lua_sources::root(install);
    let (_, base, _) =
        lua_sources::read_base(Path::new(mod_dir), &root, lua_sources::EFFECT_REGISTER)?;
    lua_cue::registrations(&base)
}

/// The spell hooks the game dispatches (EVENTS-01), marked live.
fn hooks_panel(ui: &mut egui::Ui) {
    let theme = style::theme(ui.ctx());
    ui.colored_label(theme.ok, hooks::STATE);
    ui.label(
        RichText::new("docs/spec/EVENTS-01.md §1: the contract a mod's handler will see.")
            .small()
            .color(theme.mute),
    );
    for hook in hooks::HOOKS {
        ui.add_space(style::SPACE_1);
        ui.add(egui::Label::new(RichText::new(hook.event).strong()).wrap());
        ui.add(
            egui::Label::new(
                RichText::new(format!("{} · hook: {}", hook.phase, hook.point)).small(),
            )
            .wrap(),
        );
        ui.add(
            egui::Label::new(RichText::new(format!("payload: {}", hook.payload)).small()).wrap(),
        );
        ui.add(
            egui::Label::new(
                RichText::new(format!("may change: {}", hook.may_change))
                    .small()
                    .color(theme.mute),
            )
            .wrap(),
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_state_without_a_document_has_no_book_and_no_library() {
        let mut state = SpellEditState::new();
        assert!(state.doc().is_none());
        assert!(state.library().is_none());
        assert!(state.select_line(18).is_err());
    }

    #[test]
    fn the_names_fall_back_when_the_text_is_missing() {
        let doc = crate::dbedit::model::testutil::spells_doc();
        let line = LineMeta {
            id: 5,
            text_id: 999,
            handle: "ui_spell_X".to_string(),
            ..LineMeta::default()
        };
        assert_eq!(line_name(&doc, &line), "ui_spell_X");
        let unnamed = LineMeta {
            id: 5,
            ..LineMeta::default()
        };
        assert_eq!(line_name(&doc, &unnamed), "line 5");
        assert!(matches_search(&doc, &line, "ui_spell"));
        assert!(matches_search(&doc, &line, "5"));
        assert!(!matches_search(&doc, &line, "healing"));
    }

    /// The panel runs headless over a real install: two frames with Pain selected (the lines
    /// list, the level grid, the parameter grid, the cue tree and the hooks list are all laid
    /// out). This is a smoke test, not a picture: the lead looks at the windowed capture.
    #[test]
    fn the_panel_lays_out_over_the_install() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
            println!("skip: the corpus is absent");
            return;
        };
        let mut state = SpellEditState::new();
        state.load(Path::new(&install));
        assert!(state.doc().is_some(), "the install's database loads");
        state.select_line(18).expect("Pain (line 18) exists");
        let context = egui::Context::default();
        for _ in 0..2 {
            let mut output = context.run_ui(egui::RawInput::default(), |ui| show(ui, &mut state));
            // The test has no painter to upload the font atlas; drop the delta explicitly.
            output.textures_delta.clear();
        }
    }

    /// A rail view with the three panes draws their headers and the level table's columns.
    /// The list reads as grouped while it is scrolled: the school whose header left the top is
    /// pinned there, until its last row leaves too.
    #[test]
    fn the_school_of_the_top_rows_stays_pinned() {
        let group = |name: &str, top: f32, bottom: f32| {
            let x = egui::Rangef::new(0.0, 200.0);
            (
                name.to_string(),
                egui::Rect::from_x_y_ranges(x, top..=bottom),
            )
        };
        let top = 100.0;
        let unscrolled = [group("fire", 100.0, 400.0), group("ice", 400.0, 700.0)];
        assert_eq!(
            pinned_group(&unscrolled, top),
            None,
            "the header is on show"
        );
        let scrolled = [group("fire", -150.0, 150.0), group("ice", 150.0, 450.0)];
        assert_eq!(
            pinned_group(&scrolled, top).map(|(name, _)| name.as_str()),
            Some("fire")
        );
        let leaving = [group("fire", -190.0, 110.0), group("ice", 110.0, 410.0)];
        assert_eq!(pinned_group(&leaving, top), None, "the next header arrives");
        assert_eq!(school_heading(3, 58), "School: black · 58 lines");
        assert_eq!(school_heading(0, 96), "School: none · 96 lines");
    }

    #[test]
    fn the_three_panes_draw_their_shared_headers() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
            println!("skip: the corpus is absent");
            return;
        };
        let mut state = SpellEditState::new();
        state.load(Path::new(&install));
        state.select_line(18).expect("Pain (line 18) exists");
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1500.0, 860.0),
            )),
            ..egui::RawInput::default()
        };
        let mut labels = Vec::new();
        for _ in 0..2 {
            let mut output = ctx.run_ui(input.clone(), |ui| show(ui, &mut state));
            output.textures_delta.clear();
            labels = output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect();
        }
        for expected in ["Spell lines", "Visual effects", "Level", "Mana"] {
            assert!(
                labels.iter().any(|text| text == expected),
                "{expected:?} is drawn; labels: {labels:?}"
            );
        }
    }

    /// The effect link: a cue whose registration names an effect asks the shell to show it, and
    /// the request is taken once.
    #[test]
    fn the_effect_link_takes_the_registered_name_once() {
        use crate::luadata::cue::Reg;
        let mut state = SpellEditState::new();
        state.cue_regs = Some(Ok(vec![Reg {
            kind: sf_render::effects::library::SPELL_HIT,
            line: 18,
            name: Some("PainHit".to_string()),
            field: Some("hit"),
            editable: true,
        }]));
        assert_eq!(
            state
                .effect_name(18, sf_render::effects::library::SPELL_HIT)
                .as_deref(),
            Some("PainHit")
        );
        state
            .request_effect(18, sf_render::effects::library::SPELL_HIT)
            .expect("the cue names an effect");
        assert_eq!(state.take_effect_request().as_deref(), Some("PainHit"));
        assert_eq!(state.take_effect_request(), None, "taken once");
        // A cue with no registered name says why instead of asking for an empty effect.
        assert!(state
            .request_effect(18, sf_render::effects::library::SPELL_RESOLVE)
            .is_err());
        assert_eq!(state.take_effect_request(), None);
    }

    /// The preview's scratch document is the cue's object tree, and nothing is written.
    #[test]
    fn a_cue_previews_its_object_tree() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
            println!("skip: the corpus is absent");
            return;
        };
        let mut state = SpellEditState::new();
        state.load(Path::new(&install));
        state.select_line(18).expect("Pain (line 18) exists");
        // Pain's hit (record type 3) is the cue the register table edits; it draws an object.
        let cue = state
            .library()
            .and_then(|library| {
                cues::cues(library, 18)
                    .into_iter()
                    .find(|cue| cue.kind == 3)
            })
            .expect("Pain has a hit cue");
        assert!(cue.object.is_some(), "Pain's hit resolves an effect object");

        state
            .preview_document(18, 3)
            .expect("the cue's object copies");
        assert!(
            state.preview_document_shown().is_none(),
            "the copy alone shows nothing"
        );
        state
            .preview_effect(18, 3)
            .expect("the preview takes the scratch document");
        let shown = state
            .preview_document_shown()
            .expect("the preview document");
        assert!(!shown.objects.is_empty());
        assert_eq!(state.preview_cue, Some((18, 3)));
        // A scripted capture can hold the preview still at a moment or at its widest.
        state.preview_at("0.25").expect("a held preview");
        assert!(state
            .preview
            .as_ref()
            .is_some_and(|preview| !preview.playing && preview.clock == 0.25));
        // `peak` answers the moment the effect draws widest, or says it draws nothing.
        let _ = state.preview_at("peak");
        state.stop_preview();
        assert!(state.preview_document_shown().is_none());
    }

    /// One Save writes the edited spell once: the overlay file appears, the document owes
    /// nothing, and a second Save with no edit stages nothing new.
    #[test]
    fn the_save_writes_an_edited_spell_once() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let dir = std::env::temp_dir().join(format!("sf-spells-once-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp folder");
        crate::staged::set_root(Some(dir.clone()));
        crate::staged::discard();
        let mut state = SpellEditState::new();
        state.load(Path::new(&install));
        state.set_mod_dir(&dir);
        assert_eq!(
            edit::value_u16(state.doc().expect("the document"), 14, "ManaUsage"),
            Some(15)
        );
        edit::set_u16(
            state.doc.as_mut().expect("the document"),
            14,
            "ManaUsage",
            17,
        )
        .expect("the edit");
        assert!(state.has_unsaved());
        let written = state.save_to_mod(&dir).expect("the Save");
        assert_eq!(written, 1, "one overlay file, data/2002.json");
        assert!(!state.has_unsaved());
        let file = dir.join("data").join("2002.json");
        assert!(
            crate::staged::is_file(&file),
            "the Save staged {}",
            file.display()
        );
        let after_first = crate::staged::pending();
        assert_eq!(after_first.len(), 1);
        assert_eq!(state.save_to_mod(&dir).expect("the second Save"), 0);
        assert_eq!(
            crate::staged::pending(),
            after_first,
            "a second Save with no edit stages nothing"
        );
        crate::staged::set_root(None);
        crate::staged::discard();
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The cue of a line's record type is a `SpellEffect` field: the panel offers it, the write
    /// lands in the mod's copy, and the rest of the file stays the install's.
    #[test]
    fn a_cue_edit_writes_the_mods_register_file() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL").filter(|v| !v.is_empty()) else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let root = lua_sources::root(Path::new(&install));
        if !root.join(lua_sources::EFFECT_REGISTER).is_file() {
            println!("skip: no {}", lua_sources::EFFECT_REGISTER);
            return;
        }
        let mod_dir = std::env::temp_dir().join(format!("sf-spells-cue-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&mod_dir);
        std::fs::create_dir_all(&mod_dir).expect("temp folder");

        let mut state = SpellEditState::new();
        state.load(Path::new(&install));
        state.set_mod_dir(&mod_dir);
        assert!(
            state.cue_name(18, 3).is_some(),
            "Pain's hit is a table field"
        );

        let file = state.write_cue(18, 3, "PainEdited").expect("the write");
        assert!(file.starts_with(&mod_dir), "{}", file.display());
        let resolutions = state.cue_name(18, 3);
        assert_eq!(resolutions, Some("PainEdited"));
        let written = std::fs::read(&file).expect("the written file");
        sf_lua::check("object_effect_register.lua", &written).expect("the Lua parses");
        let text = String::from_utf8_lossy(&written);
        assert!(
            text.contains("hit=\"PainEdited\""),
            "the field is the new name"
        );
        assert!(
            text.contains("EffectSound{new=\"LakeWave\""),
            "the file is the base's"
        );
        assert!(state.cue_name(18, 1) != Some("PainEdited"));

        // A name the table cannot hold is refused, and no second file is written.
        assert!(state.write_cue(18, 3, "not a name").is_err());
        assert!(state.cue_notice.as_ref().is_some_and(|(error, _)| *error));
        let _ = std::fs::remove_dir_all(&mod_dir);
    }
}
