// SPDX-License-Identifier: GPL-3.0-or-later
//! The egui panel of the database editor's **Raw tables** mode.
//!
//! Layout: the preset tabs (and a combo for every other table) on top, a second row with the
//! preset's tables, the toolbar (reset row, add row, the changes list, language), then the row
//! list on the left (search, "changed only") and the field grid of the selected row on the right
//! in the **shared property look** (`ui::widgets::property_row`): the field's label, one value
//! cell and the reset arrow, with the value it was. A changed field is amber.
//!
//! The one entry point is [`show`]. Every edit goes through [`TableDoc`], which refuses a bad
//! value with a typed error; the panel shows that error under the toolbar and leaves the row as
//! it was.
//!
//! Only widgets that the editor shell already uses, plus the long-standing `Grid`, `ScrollArea`,
//! `DragValue`, `TextEdit` and `ComboBox`, are used here.

use super::buildtree;
use super::groups;
use super::model::{int_range, ChildRowView, FieldView, TableDoc};
use super::presets::{self, ChildTable, Preset, PRESETS};
use crate::ui::widgets::{self, PropertyField, PropertyState};
use serde_json::Value;
use sf_data::fields::Kind;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

const CHANGED: egui::Color32 = crate::ui::style::EMBER_FORGE.accent;
const ERROR: egui::Color32 = crate::ui::style::EMBER_FORGE.error;
const OK: egui::Color32 = crate::ui::style::EMBER_FORGE.ok;
/// How many rows a reference picker lists before the search has to narrow it.
const PICKER_ROWS: usize = 200;

/// What the list shows is recomputed only when one of these changes.
#[derive(Clone, Debug, PartialEq, Eq)]
struct VisibleKey {
    chunk: u16,
    search: String,
    changed_only: bool,
    revision: u64,
}

/// The panel's own state (everything but the document).
#[derive(Default)]
pub(crate) struct ViewState {
    /// The install folder typed into the load form.
    pub(crate) install: String,
    /// The selected preset tab; `None` while an arbitrary table is picked.
    preset: Option<usize>,
    search: String,
    changed_only: bool,
    pub(crate) selected: Option<i64>,
    new_key: String,
    /// The mod folder the overlay is exported to and imported from.
    pub(crate) mod_dir: String,
    /// `(is_error, text)`.
    pub(crate) notice: Option<(bool, String)>,
    /// Hex text being typed into a raw field that is not yet valid. The key carries the row
    /// index (`None` for the keyed row) so a child row's buffer is its own.
    raw_buf: HashMap<(u16, i64, Option<usize>, &'static str), String>,
    /// The search typed into a reference picker, by `(chunk, field)` and row index.
    pick_search: HashMap<(u16, &'static str, Option<usize>), String>,
    /// A reference click asked to select this row next frame (the chunk's table and the row).
    jump: Option<(u16, i64)>,
    show_diff: bool,
    /// The 3-D preview of the selected unit or item (`crate::preview`).
    preview: crate::preview::PreviewState,
    /// Bumped by every change to the document, so the list knows to refilter.
    pub(crate) revision: u64,
    visible: Vec<i64>,
    visible_for: Option<VisibleKey>,
    /// A jump chose the selected row: the row list scrolls to it the next time it draws.
    reveal_row: bool,
}

/// The database editor's state: the document once an install is loaded, and the panel's.
pub struct DbEditState {
    pub doc: Option<TableDoc>,
    view: ViewState,
    /// The details panel's typed buffers and its action jumps ([`super::details`]).
    pub(crate) details: super::details::DetailScratch,
    /// The loot panel's picker searches and its notice line ([`super::loot`]).
    pub(crate) loot: super::loot::LootState,
    /// The rows edited last, newest first (the Data tab's "Recently edited").
    pub recent: super::simple::Recent,
    /// Lua art rows captured by the one new-faction command, flushed on Save.
    pub(crate) faction_artifacts: Option<crate::faction::artifacts::ScriptArtifacts>,
    /// The project folder whose `data/<chunk>.json` files the document took on, so entering the
    /// tab again does not read them a second time over the edits.
    mod_dir_read: Option<std::path::PathBuf>,
    /// The database load running off the UI thread (EDAUD-46): the result carries the
    /// document's revision as the read started, so an edit made while it read refuses it
    /// (EDAUD-46 review).
    load_job: Option<crate::background::Job<(u64, Result<TableDoc, String>)>>,
}

impl Default for DbEditState {
    fn default() -> Self {
        DbEditState::new()
    }
}

impl DbEditState {
    /// No document yet. The load form starts with `SPELLFORCE_INSTALL` when it is set.
    pub fn new() -> DbEditState {
        let view = ViewState {
            install: std::env::var("SPELLFORCE_INSTALL").unwrap_or_default(),
            ..ViewState::default()
        };
        DbEditState {
            doc: None,
            view,
            details: super::details::DetailScratch::default(),
            loot: super::loot::LootState::default(),
            recent: super::simple::Recent::default(),
            faction_artifacts: None,
            mod_dir_read: None,
            load_job: None,
        }
    }

    /// EDAUD-29: the Rename command focuses the details header's name field on the next draw.
    pub fn focus_rename(&mut self) {
        self.details.rename_focus = true;
    }

    /// A successful edit clears an earlier refusal from the panel.
    pub fn clear_notice_if_ok(&mut self) {
        if matches!(self.view.notice, Some((true, _))) {
            self.view.notice = None;
        }
    }

    /// Jump to a table row from the Problems dock's **Go**: select the row's table and the row,
    /// the same move a row click in a panel makes. `false` when no document is open or the table
    /// cannot be shown.
    pub fn go_to_row(&mut self, chunk: u16, key: i64) -> bool {
        let Some(doc) = self.doc.as_mut() else {
            return false;
        };
        if doc.select_chunk(chunk).is_err() {
            return false;
        }
        // A table outside the shown preset shows plain, as a reference jump does.
        leave_foreign_preset(&mut self.view, chunk);
        jump_to(doc, &mut self.view, chunk, key);
        true
    }

    /// Load `<install>/data/GameData.cff` and show the first preset. The read runs off the UI
    /// thread (EDAUD-46): the form stays live, the status bar names the load, and the document
    /// is applied when the read ends. The document's revision as the load starts travels in the
    /// result, so an edit made while it read refuses it (EDAUD-46 review).
    pub fn load(&mut self, install: &Path) {
        // The loaded install is what the 3-D preview opens the art over (`crate::preview`), and
        // what the form shows, whether the load came from the button or a `database:` step.
        self.view.install = install.display().to_string();
        let folder = install.to_path_buf();
        let revision_before = self.view.revision;
        self.load_job = Some(crate::background::Job::start(
            "Loading the database",
            move |report| {
                report.step("reading GameData.cff");
                (revision_before, TableDoc::load_install(&folder))
            },
        ));
    }

    /// Apply the load's result when its thread has ended (EDAUD-46). A thread that never
    /// started or died without a result (a panic included) clears the job and says so, and a
    /// result whose document was edited while it read is refused (EDAUD-46 review).
    pub fn follow_load(&mut self) {
        let Some(job) = self.load_job.as_mut() else {
            return;
        };
        match job.poll() {
            crate::background::Polled::Running => {}
            crate::background::Polled::Failed(failure) => {
                self.load_job = None;
                self.view.notice = Some((
                    true,
                    format!("the database read failed: {}", failure.describe()),
                ));
            }
            crate::background::Polled::Done((revision_before, loaded)) => {
                self.load_job = None;
                if self.view.revision != revision_before {
                    self.view.notice = Some((
                        true,
                        "the database read is refused: the document was edited while it read; \
                         load again to take the folder's tables"
                            .to_string(),
                    ));
                } else {
                    match loaded {
                        Ok(doc) => self.set_doc(doc),
                        Err(e) => self.view.notice = Some((true, e)),
                    }
                }
            }
        }
    }

    /// The load the status bar names, with its progress (EDAUD-46).
    pub fn load_job(&self) -> Option<&crate::background::Job<(u64, Result<TableDoc, String>)>> {
        self.load_job.as_ref()
    }

    pub fn cancel_load(&mut self) {
        if let Some(job) = self.load_job.as_mut() {
            job.cancel();
        }
        self.load_job = None;
    }

    /// The game folder the shell reads (Settings: Project, Game folder).
    pub fn set_install(&mut self, install: &Path) {
        self.view.install = install.display().to_string();
    }

    /// Use an already loaded document.
    pub fn set_doc(&mut self, mut doc: TableDoc) {
        self.view.preset = Some(0);
        if let Some(chunk) = PRESETS
            .first()
            .and_then(|p| p.editable_chunks(&doc).first().copied())
        {
            let _ = doc.select_chunk(chunk);
        }
        self.view.selected = None;
        self.view.notice = None;
        self.view.revision += 1;
        // A new document adopts the mod folder again: the folder was adopted into the document
        // this one replaces, and a load that ran after the project opened must see the mod's
        // saved changes (the Undead example's overlays, GAMEDATA-UNDEAD item 4's acceptance).
        self.mod_dir_read = None;
        self.doc = Some(doc);
    }

    /// Select the row with identity `key` of the shown table, as a click in the list does (a
    /// scripted run uses it to show a row's fields and linked tables). An unknown key is refused.
    pub fn select_row(&mut self, key: i64) -> Result<(), String> {
        let Some(doc) = self.doc.as_ref() else {
            return Err("no database is loaded".to_string());
        };
        let chunk = doc.chunk();
        if doc
            .value_of(chunk, key, doc.identity(chunk).unwrap_or(""))
            .is_none()
        {
            return Err(format!("table {chunk} has no row {key}"));
        }
        self.view.selected = Some(key);
        self.view.raw_buf.clear();
        Ok(())
    }

    /// Write the shown row's 3-D preview as a portrait PNG at `path` (the scripted `portrait:PATH`
    /// step). The preview must have been drawn once (a frame after the row was selected).
    pub fn save_portrait(&mut self, path: &Path) -> Result<std::path::PathBuf, String> {
        self.view.preview.save_portrait_to(path)
    }

    /// The mod folder the overlay is exported to (set by the shell from the project).
    pub fn set_mod_dir(&mut self, dir: &Path) {
        self.view.mod_dir = dir.display().to_string();
        self.adopt_mod(dir);
    }

    /// Read the project's saved table changes into the document, once per folder: a project
    /// reopened in the editor shows its tables again, and the next Save keeps every key.
    pub fn adopt_mod(&mut self, dir: &Path) {
        if self.mod_dir_read.as_deref() == Some(dir) {
            return;
        }
        // A folder named while the document was still reading (the autoload starts on a tab's
        // prepare) is not recorded: the caller re-adopts when the document has arrived, and
        // only a folder whose tables were actually read in counts as adopted.
        let Some(doc) = self.doc.as_mut() else {
            return;
        };
        self.mod_dir_read = Some(dir.to_path_buf());
        if let Err(e) = super::overlay::read_changes(doc, dir) {
            self.view.notice = Some((true, e));
        } else {
            self.view.revision += 1;
        }
    }

    /// Write the document's changes into the project's `data/<chunk>.json` files (one Save).
    pub fn save_to_mod(&mut self, dir: &Path) -> Result<usize, String> {
        let Some(doc) = self.doc.as_mut() else {
            return Ok(0);
        };
        let written = super::overlay::save_changes(doc, dir)?;
        if !written.is_empty() {
            self.view.revision += 1;
        }
        Ok(written.len())
    }

    /// Whether a table edit (or a faction copy's art rows) waits for Save.
    pub fn has_unsaved(&self) -> bool {
        self.faction_artifacts.is_some() || self.doc.as_ref().is_some_and(TableDoc::has_unsaved)
    }

    /// Keep a faction copy's Lua model rows until the project's Save writes them.
    pub(crate) fn remember_faction_artifacts(
        &mut self,
        artifacts: crate::faction::artifacts::ScriptArtifacts,
    ) {
        if artifacts.is_empty() {
            return;
        }
        self.faction_artifacts
            .get_or_insert_with(Default::default)
            .absorb(artifacts);
    }

    /// Flush pending faction model rows into the mod folder. A successful write clears them.
    pub(crate) fn flush_faction_artifacts(&mut self, dir: &Path) -> Result<usize, String> {
        let Some(artifacts) = self.faction_artifacts.as_ref() else {
            return Ok(0);
        };
        let written = artifacts.write(dir)?;
        self.faction_artifacts = None;
        Ok(written.len())
    }

    /// The install folder the document was loaded from, as the preview and the icon import need
    /// it (empty before a load).
    pub fn install(&self) -> &str {
        &self.view.install
    }

    /// The mod folder the overlay and an imported icon are written into (empty until the shell
    /// sets it).
    pub fn mod_dir(&self) -> &str {
        &self.view.mod_dir
    }

    /// The document revision: an edit bumps it, and the preview reloads its model when it changes.
    pub fn revision(&self) -> u64 {
        self.view.revision
    }

    /// Note that the document changed (an edit outside this panel: the details', the loot's).
    pub fn bump(&mut self) {
        self.view.revision += 1;
    }

    /// The panel's notice line, or that an edit was refused.
    pub fn report(&mut self, is_error: bool, text: String) {
        self.view.notice = Some((is_error, text));
    }

    /// The panel's last notice.
    pub fn last_notice(&self) -> Option<&(bool, String)> {
        self.view.notice.as_ref()
    }

    /// The selected row of the table the preset editor shows.
    pub fn selected(&self) -> Option<i64> {
        self.view.selected
    }

    /// The details panel's buffers (its action jumps and typed text).
    pub fn details(&mut self) -> &mut super::details::DetailScratch {
        &mut self.details
    }

    /// The loot panel's state.
    pub fn loot(&mut self) -> &mut super::loot::LootState {
        &mut self.loot
    }

    /// Take the document out, so a panel can hold it while borrowing the editor's own buffers
    /// (every caller puts it back). A `None` document stays `None`.
    pub fn take_doc(&mut self) -> Option<TableDoc> {
        self.doc.take()
    }

    /// Put the document back (see [`Self::take_doc`]).
    pub fn put_doc(&mut self, doc: TableDoc) {
        self.doc = Some(doc);
    }

    /// The 3-D preview's state, for a panel that draws a model of its own (the Data tab).
    pub fn preview(&mut self) -> &mut crate::preview::PreviewState {
        &mut self.view.preview
    }

    /// Show a preset by its id (the shell maps a section — Units, Spells, … — to one). An
    /// unknown id or a document without the preset's tables leaves the current tab alone.
    pub fn select_preset(&mut self, id: &str) {
        let Some(index) = PRESETS.iter().position(|p| p.id == id) else {
            return;
        };
        self.view.preset = Some(index);
        if let Some(doc) = self.doc.as_mut() {
            if let Some(chunk) = PRESETS
                .get(index)
                .and_then(|p| p.editable_chunks(doc).first().copied())
            {
                let _ = doc.select_chunk(chunk);
            }
        }
        self.view.selected = None;
        self.view.raw_buf.clear();
    }

    /// The scripted `data:newrace=SOURCE` alias: both old commands now use the one wizard.
    pub fn script_new_race(&mut self, source: u8) -> Result<String, String> {
        let name = self
            .doc
            .as_ref()
            .and_then(|doc| crate::faction::Faction::load(doc, source).ok())
            .map_or_else(
                || format!("Race {source} (copy)"),
                |faction| format!("{} (copy)", faction.name),
            );
        self.script_new_faction(crate::faction::FactionTemplate::Copy(source), &name)
    }

    /// Ask the panel to show a raw table row next frame (the faction editor's Open row): the
    /// same jump a reference click makes, so a plain table replaces the preset when needed.
    pub fn request_row(&mut self, chunk: u16, key: i64) {
        self.view.jump = Some((chunk, key));
    }

    /// Run the one new-faction command and follow the created race. Returns the new race id and
    /// the report line (the faction editor and the scripted step both use it). The kit is the
    /// default one (every copy option on); the wizard's own path passes its choice through
    /// [`DbEditState::create_faction_with`].
    pub fn create_faction_now(
        &mut self,
        template: crate::faction::FactionTemplate,
        name: &str,
    ) -> Result<(u8, String), String> {
        self.create_faction_with(
            template,
            name,
            crate::faction::wizard::KitOptions::default(),
        )
    }

    /// Run the one new-faction command with the wizard's Kit choices.
    pub fn create_faction_with(
        &mut self,
        template: crate::faction::FactionTemplate,
        name: &str,
        kit: crate::faction::wizard::KitOptions,
    ) -> Result<(u8, String), String> {
        let mod_dir = (!self.mod_dir().trim().is_empty())
            .then(|| std::path::PathBuf::from(self.mod_dir().trim()));
        let Some(doc) = self.doc.as_mut() else {
            return Err("no database is loaded".to_string());
        };
        let mut request = crate::faction::CreateFaction::new(template, name, mod_dir);
        request.kit = kit;
        let created = crate::faction::wizard::create_faction(doc, request)?;
        self.remember_faction_artifacts(created.artifacts.clone());
        let race = created.faction.race;
        self.view.selected = Some(i64::from(race));
        let origin = match template {
            crate::faction::FactionTemplate::Copy(source) => {
                format!("copied from race {source}")
            }
            crate::faction::FactionTemplate::Blank => "blank".to_string(),
        };
        let summary = format!("new faction {} (race {}, faction {}, {}): {} building{}, {} unit{}, {} creature{}, {} item{}, {} / {} checklist item{} complete",
            created.faction.name,
            created.faction.race,
            created.faction.faction,
            origin,
            created.report.buildings.len(),  crate::ui::widgets::plural_suffix(created.report.buildings.len()),
            created.report.units.len(),  crate::ui::widgets::plural_suffix(created.report.units.len()),
            created.report.creatures.len(),  crate::ui::widgets::plural_suffix(created.report.creatures.len()),
            created.report.items.len(),  crate::ui::widgets::plural_suffix(created.report.items.len()),
            created.checklist.passed,
            created.checklist.items.len()
        ,  crate::ui::widgets::plural_suffix(created.checklist.items.len()));
        self.view.notice = Some((false, summary.clone()));
        self.view.revision += 1;
        Ok((race, summary))
    }

    /// Run the one new-faction command and follow the created race.
    pub fn script_new_faction(
        &mut self,
        template: crate::faction::FactionTemplate,
        name: &str,
    ) -> Result<String, String> {
        self.create_faction_now(template, name)
            .map(|(_race, summary)| summary)
    }
}

/// Draw the editor into `ui`.
pub fn show(ui: &mut egui::Ui, state: &mut DbEditState) {
    state.follow_load();
    if state.doc.is_none() {
        load_form(ui, state);
        return;
    }
    let DbEditState { doc, view, .. } = state;
    let Some(doc) = doc.as_mut() else {
        return;
    };

    table_tabs(ui, doc, view);
    toolbar(ui, doc, view);
    if let Some((is_error, text)) = &view.notice {
        ui.colored_label(if *is_error { ERROR } else { OK }, text.as_str());
    }
    ui.separator();

    let chunk = doc.chunk();
    let duplicates = doc.duplicate_rows(chunk);
    if duplicates > 0 {
        ui.colored_label(
            CHANGED,
            format!(
                "{duplicates} rows share a key with an earlier row: such a key is edited as a \
                 row set (all of its rows, in order)."
            ),
        );
    }
    if view.show_diff {
        diff_view(ui, doc);
        return;
    }
    let preset = view.preset.and_then(|i| PRESETS.get(i));
    ui.horizontal_top(|ui| {
        ui.vertical(|ui| {
            ui.set_width(380.0);
            row_list(ui, doc, view, preset, chunk);
        });
        ui.separator();
        // The fields and the preview share the rest of the row: the preview keeps a column of its
        // own at the right edge, whatever width the field rows ask for (`crate::preview`).
        let area = ui.available_rect_before_wrap();
        let show_preview = view.selected.is_some() && crate::preview::previews(chunk);
        let preview_width = if show_preview {
            (area.width() * 0.34).clamp(220.0, 330.0)
        } else {
            0.0
        };
        let fields_rect =
            egui::Rect::from_min_max(area.min, egui::pos2(area.max.x - preview_width, area.max.y));
        {
            let mut fields = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(fields_rect)
                    .layout(egui::Layout::top_down(egui::Align::Min)),
            );
            match view.selected {
                Some(key) => field_grid(&mut fields, doc, view, chunk, key),
                None => {
                    fields.label("Pick a row on the left to see and edit its values.");
                }
            }
        }
        if let Some(key) = view.selected {
            if show_preview {
                let rect = egui::Rect::from_min_max(
                    egui::pos2(area.max.x - preview_width, area.min.y),
                    area.max,
                );
                let mut panel = ui.new_child(
                    egui::UiBuilder::new()
                        .max_rect(rect.shrink2(egui::vec2(6.0, 0.0)))
                        .layout(egui::Layout::top_down(egui::Align::Min)),
                );
                crate::preview::show(
                    &mut panel,
                    &mut view.preview,
                    doc,
                    &view.install,
                    chunk,
                    key,
                    view.revision,
                );
            }
        }
        ui.advance_cursor_after_rect(area);
    });
    if let Some((target, key)) = view.jump.take() {
        if doc.select_chunk(target).is_ok() {
            leave_foreign_preset(view, target);
            view.selected = Some(key);
            view.search.clear();
            view.changed_only = false;
            view.raw_buf.clear();
            view.reveal_row = true;
            view.revision += 1;
        }
    }
}

/// A jump inside the shown preset's own tables keeps the preset (a race's building or unit stays
/// in the Factions panel); any other table shows plain.
fn leave_foreign_preset(view: &mut ViewState, chunk: u16) {
    let in_preset = view
        .preset
        .and_then(|i| PRESETS.get(i))
        .is_some_and(|preset| preset.chunks.contains(&chunk));
    if !in_preset {
        view.preset = None;
    }
}

/// The form shown until a database is loaded.
fn load_form(ui: &mut egui::Ui, state: &mut DbEditState) {
    ui.label("Load the game's database (GameData.cff) to edit its tables.");
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(if state.view.install.trim().is_empty() {
                crate::ui::style::NO_GAME_FOLDER.to_string()
            } else {
                format!("Game folder: {}", state.view.install)
            })
            .small()
            .weak(),
        );
        let reading = state.load_job().map(|job| job.line());
        if let Some(line) = reading {
            // The read is running off the UI thread (EDAUD-46): the form names it and offers the
            // Cancel that abandons the result.
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("{line} — reading…")).small());
                if ui.button("Cancel").clicked() {
                    state.cancel_load();
                }
            });
        } else if ui
            .add_enabled(
                !state.view.install.trim().is_empty(),
                egui::Button::new("Load"),
            )
            .on_disabled_hover_text("Choose the game folder in Settings first")
            .clicked()
        {
            let install = PathBuf::from(state.view.install.trim());
            state.load(&install);
        }
    });
    if let Some((_, text)) = &state.view.notice {
        ui.colored_label(ERROR, text.as_str());
    }
}

/// The table's name from the field map.
fn table_name(doc: &TableDoc, chunk: u16) -> &'static str {
    doc.spec(chunk).map_or("?", |s| s.name)
}

/// Preset tabs, the preset's tables, and the combo for any other table.
fn table_tabs(ui: &mut egui::Ui, doc: &mut TableDoc, view: &mut ViewState) {
    ui.horizontal(|ui| {
        for (i, preset) in PRESETS.iter().enumerate() {
            let selected = view.preset == Some(i);
            if ui
                .add(egui::Button::selectable(selected, preset.title))
                .clicked()
            {
                view.preset = Some(i);
                if let Some(chunk) = preset.editable_chunks(doc).first().copied() {
                    let _ = doc.select_chunk(chunk);
                }
                view.selected = None;
                view.raw_buf.clear();
                view.revision += 1;
            }
        }
        ui.separator();
        ui.label("Other table").on_hover_text("Open any table of the game's database (GameData.cff), not only the ones in the groups on the left");
        egui::ComboBox::from_id_salt("dbedit_any_table")
            .selected_text(format!(
                "{} ({})",
                table_name(doc, doc.chunk()),
                doc.chunk()
            ))
            .show_ui(ui, |ui| {
                // Each group's tables under its heading; a table sits under one heading only.
                let chunks = doc.chunks();
                for group in groups::TableGroup::ALL {
                    let members = groups::members(&chunks, group);
                    if members.is_empty() {
                        continue;
                    }
                    ui.label(egui::RichText::new(group.title()).strong());
                    for chunk in members {
                        let label = format!("{} ({chunk})", table_name(doc, chunk));
                        if ui
                            .add(egui::Button::selectable(doc.chunk() == chunk, label))
                            .clicked()
                        {
                            let _ = doc.select_chunk(chunk);
                            view.preset = None;
                            view.selected = None;
                            view.raw_buf.clear();
                            view.revision += 1;
                            ui.close();
                        }
                    }
                    ui.separator();
                }
            });
    });
    if let Some(preset) = view.preset.and_then(|i| PRESETS.get(i)) {
        ui.horizontal(|ui| {
            for chunk in preset.editable_chunks(doc) {
                let label = format!("{} ({chunk})", table_name(doc, chunk));
                if ui
                    .add(egui::Button::selectable(doc.chunk() == chunk, label))
                    .clicked()
                {
                    let _ = doc.select_chunk(chunk);
                    view.selected = None;
                    view.raw_buf.clear();
                    view.revision += 1;
                }
            }
        });
    }
}

/// Set the notice line.
pub(crate) fn notice(view: &mut ViewState, is_error: bool, text: String) {
    view.notice = Some((is_error, text));
}

/// Select a row of another table as a click in the list does, keeping the panel that asked for it
/// when the target belongs to the shown preset.
pub(crate) fn jump_to(doc: &mut TableDoc, view: &mut ViewState, chunk: u16, key: i64) {
    if doc.select_chunk(chunk).is_err() {
        return;
    }
    view.selected = Some(key);
    view.raw_buf.clear();
    view.reveal_row = true;
    view.revision += 1;
}

/// A cost list as one line: `Wood 100 · Stone 40` (the Factions editor's tech graph shows it).
pub(crate) fn costs_text(doc: &TableDoc, costs: &[buildtree::Cost]) -> String {
    if costs.is_empty() {
        return "no cost".to_string();
    }
    costs
        .iter()
        .map(|cost| {
            let name = if cost.good == 0 {
                String::new()
            } else {
                doc.display_name(buildtree::GOODS, i64::from(cost.good))
            };
            let name = if name.is_empty() {
                format!("good {}", cost.good)
            } else {
                name
            };
            format!("{name} {}", cost.amount)
        })
        .collect::<Vec<_>>()
        .join(" · ")
}

fn toolbar(ui: &mut egui::Ui, doc: &mut TableDoc, view: &mut ViewState) {
    let chunk = doc.chunk();
    ui.horizontal_wrapped(|ui| {
        let row_changed = view.selected.is_some_and(|k| doc.is_changed(chunk, k));
        if ui
            .add_enabled(row_changed, egui::Button::new("Reset row"))
            .on_hover_text("Put the selected row back to the game's original values")
            .on_disabled_hover_text(
                "The selected row has no changes to undo, or no row is selected",
            )
            .clicked()
        {
            if let Some(key) = view.selected {
                doc.reset_row(chunk, key);
                view.raw_buf.clear();
                view.revision += 1;
            }
        }
        ui.separator();
        ui.add(
            crate::ui::widgets::line_edit(&mut view.new_key)
                .desired_width(70.0)
                .hint_text(
                    doc.next_free_key(chunk)
                        .map_or_else(|| "key".to_string(), |k| k.to_string()),
                ),
        );
        if ui
            .button("Add row")
            .on_hover_text(
                "Add a new row with the number on the left (empty: the next free number)",
            )
            .clicked()
        {
            add_row(doc, view, chunk);
        }
        ui.separator();
        ui.checkbox(
            &mut view.show_diff,
            format!("Show changes ({})", doc.changed_fields()),
        )
        .on_hover_text("List every value you changed in this table");
        ui.separator();
        // One Save (UX-07): the table changes go into the project's folder with everything else
        // when the project is saved. A project that has none yet asks for one in the Save dialog.
        let pending = doc.has_unsaved();
        ui.label(
            egui::RichText::new(if pending {
                "changes are saved with the project (Ctrl+S)"
            } else {
                "no changes"
            })
            .small()
            .color(if pending { CHANGED } else { OK }),
        )
        .on_hover_text("The tables, the map, quests and scripts are written by the one Save");
        ui.separator();
        // The display language: the game reads language 1 (English) and `sf-data`'s lookup
        // defaults to it; any language the text table carries can be shown.
        let languages = doc.languages();
        let current = doc.language();
        egui::ComboBox::from_id_salt("dbedit_language")
            .selected_text(crate::ui::language_name(usize::from(current)))
            .show_ui(ui, |ui| {
                for language in languages {
                    if ui
                        .add(egui::Button::selectable(
                            language == current,
                            crate::ui::language_name(usize::from(language)),
                        ))
                        .clicked()
                    {
                        doc.set_language(language);
                        view.revision += 1;
                    }
                }
            });
    });
}

fn add_row(doc: &mut TableDoc, view: &mut ViewState, chunk: u16) {
    let typed = view.new_key.trim();
    let key = if typed.is_empty() {
        doc.next_free_key(chunk)
    } else {
        typed.parse::<i64>().ok()
    };
    let Some(key) = key else {
        notice(view, true, "that is not a valid key".to_string());
        return;
    };
    match doc.add_row(chunk, key) {
        Ok(()) => {
            view.selected = Some(key);
            view.new_key.clear();
            view.notice = None;
            view.revision += 1;
        }
        Err(e) => notice(view, true, e.to_string()),
    }
}

/// The columns a table's list shows.
fn columns_for(doc: &TableDoc, preset: Option<&Preset>, chunk: u16) -> Vec<&'static str> {
    if let Some(preset) = preset {
        return preset.columns(doc, chunk);
    }
    let identity = doc.identity(chunk);
    doc.fields(chunk)
        .iter()
        .map(|f| f.name)
        .filter(|n| Some(*n) != identity)
        .take(3)
        .collect()
}

/// One list line: key, name, columns.
fn row_text(
    doc: &TableDoc,
    preset: Option<&Preset>,
    chunk: u16,
    key: i64,
    columns: &[&'static str],
) -> String {
    let label = preset
        .map(|p| p.row_label(doc, chunk, key))
        .unwrap_or_default();
    let label = if label.is_empty() {
        doc.display_name(chunk, key)
    } else {
        label
    };
    let cells: Vec<String> = columns
        .iter()
        .map(|c| match preset {
            Some(p) => p.cell_text(doc, chunk, key, c),
            None => doc
                .value_of(chunk, key, c)
                .map(|v| value_text(&v))
                .unwrap_or_default(),
        })
        .collect();
    format!("{key:>6}  {label}  {}", cells.join(" · "))
}

/// Refilter the list when the search, the filter, the table or the document changed.
fn refresh_visible(doc: &TableDoc, view: &mut ViewState, preset: Option<&Preset>, chunk: u16) {
    let wanted = VisibleKey {
        chunk,
        search: view.search.clone(),
        changed_only: view.changed_only,
        revision: view.revision,
    };
    if view.visible_for.as_ref() == Some(&wanted) {
        return;
    }
    let needle = view.search.trim().to_string();
    let columns = columns_for(doc, preset, chunk);
    view.visible = doc
        .keys(chunk)
        .into_iter()
        .filter(|key| !view.changed_only || doc.is_changed(chunk, *key))
        .filter(|key| {
            needle.is_empty()
                || crate::ui::widgets::search_matches(
                    &needle,
                    &row_text(doc, preset, chunk, *key, &columns),
                )
        })
        .collect();
    view.visible_for = Some(wanted);
}

fn row_list(
    ui: &mut egui::Ui,
    doc: &TableDoc,
    view: &mut ViewState,
    preset: Option<&Preset>,
    chunk: u16,
) {
    ui.horizontal(|ui| {
        crate::ui::widgets::search_field(ui, &mut view.search, "Search by number, name or value");
        ui.checkbox(&mut view.changed_only, "Changed rows only");
    });
    refresh_visible(doc, view, preset, chunk);
    let reveal = std::mem::take(&mut view.reveal_row)
        .then_some(view.selected)
        .flatten();
    // A filter that hides the jumped row gives way to the jump.
    if reveal.is_some_and(|key| !view.visible.contains(&key)) {
        view.search.clear();
        view.changed_only = false;
        refresh_visible(doc, view, preset, chunk);
    }
    ui.label(egui::RichText::new(format!("{} rows", view.visible.len())).weak());
    let columns = columns_for(doc, preset, chunk);
    let row_height = ui.spacing().interact_size.y;
    let total = view.visible.len();
    let mut area = egui::ScrollArea::vertical()
        .id_salt("dbedit_rows")
        .auto_shrink([false, false]);
    if let Some(index) = reveal.and_then(|key| view.visible.iter().position(|k| *k == key)) {
        // The list is virtualised (only the rows in view are laid out), so the jump sets the
        // offset itself: the row's top, less half of the room under the search line.
        let pitch = row_height + ui.spacing().item_spacing.y;
        let centred = index as f32 * pitch - (ui.available_height() - row_height) * 0.5;
        area = area.vertical_scroll_offset(centred.max(0.0));
    }
    area.show_rows(ui, row_height, total, |ui, range| {
        for i in range {
            let Some(key) = view.visible.get(i).copied() else {
                continue;
            };
            let text = row_text(doc, preset, chunk, key, &columns);
            let text = if doc.is_changed(chunk, key) {
                egui::RichText::new(text).color(CHANGED)
            } else {
                egui::RichText::new(text)
            };
            let button = egui::Button::selectable(view.selected == Some(key), text)
                .wrap_mode(egui::TextWrapMode::Truncate);
            // A left-aligned, full-width row like every other list (add_sized centred it).
            let clicked = ui
                .with_layout(egui::Layout::top_down_justified(egui::Align::Min), |ui| {
                    ui.add(button.min_size(egui::vec2(0.0, row_height)))
                })
                .inner
                .clicked();
            if clicked {
                view.selected = Some(key);
                view.raw_buf.clear();
            }
        }
    });
}

/// A value as grid text.
fn value_text(value: &Value) -> String {
    match value {
        Value::String(s) => {
            let mut out: String = s.chars().take(48).collect();
            if s.chars().count() > 48 {
                out.push('…');
            }
            out
        }
        Value::Null => "–".to_string(),
        other => other.to_string(),
    }
}

fn kind_text(kind: Kind) -> String {
    match kind {
        Kind::U8 => "u8".to_string(),
        Kind::U16 => "u16".to_string(),
        Kind::U32 => "u32".to_string(),
        Kind::I8 => "i8".to_string(),
        Kind::I16 => "i16".to_string(),
        Kind::I32 => "i32".to_string(),
        Kind::F32 => "f32".to_string(),
        Kind::Str(n) => format!("text, {n} bytes (CP1252)"),
        Kind::Raw(n) => format!("raw, {n} bytes (hex)"),
    }
}

fn field_grid(ui: &mut egui::Ui, doc: &mut TableDoc, view: &mut ViewState, chunk: u16, key: i64) {
    let Some(rows) = doc.view_row(chunk, key) else {
        ui.label("Pick a row on the left to see and edit its values.");
        return;
    };
    let added = !doc.has_baseline_row(chunk, key);
    ui.label(
        egui::RichText::new(format!(
            "{} — row {key}{}",
            table_name(doc, chunk),
            if added { " (new)" } else { "" }
        ))
        .strong(),
    );
    egui::ScrollArea::vertical()
        .id_salt("dbedit_fields")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            // The shared property look (UX-14): one label column, one value cell and the reset
            // arrow at the same edge on every row; "was X" is painted in the cell.
            let previous = ui.spacing().item_spacing.y;
            ui.spacing_mut().item_spacing.y = 3.0;
            for field in &rows {
                field_row(ui, doc, view, chunk, key, field);
            }
            ui.spacing_mut().item_spacing.y = previous;
            // The child tables keyed by this row's id: a unit's spells, equipment and loot; an
            // item's stats and effects; a building's costs; a spell line's effects.
            let children: Vec<&'static ChildTable> = presets::children_of(chunk).collect();
            for child in children {
                child_section(ui, doc, view, child, key);
            }
        });
}

fn field_row(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    view: &mut ViewState,
    chunk: u16,
    key: i64,
    field: &FieldView,
) {
    let buffer_key = (chunk, key, None, field.name);
    let current = value_text(&field.value);
    let baseline = field.baseline.as_ref().map(value_text);
    let property = PropertyState::new(&current, baseline.as_deref());
    let hint = field_hint(doc, chunk, field);
    if field.identity {
        // The identity is shown, never edited: the same read-only field the details use.
        let _ = widgets::property_row(
            ui,
            &super::display::name(chunk, field.name),
            &property,
            PropertyField::ReadOnly,
            None,
            &hint,
            |ui| {
                ui.add_sized(ui.available_size(), egui::Label::new(&current).truncate());
            },
        );
        return;
    }
    let response = widgets::property_row(
        ui,
        &super::display::name(chunk, field.name),
        &property,
        PropertyField::Widget,
        None,
        &hint,
        |ui| field_editor(ui, doc, view, chunk, field, buffer_key),
    );
    if let Some(value) = response.value {
        match doc.set_field(chunk, key, field.name, value) {
            Ok(()) => {
                view.raw_buf.remove(&buffer_key);
                view.notice = None;
                view.revision += 1;
            }
            Err(e) => notice(view, true, e.to_string()),
        }
    }
    if response.reset {
        if let Err(e) = doc.reset_field(chunk, key, field.name) {
            notice(view, true, e.to_string());
        }
        view.raw_buf.remove(&buffer_key);
        view.revision += 1;
    }
}

/// One field's value widget, filling the property row's value cell. Returns the value the widget
/// changed to, if any. A raw field keeps the typed text in `view.raw_buf` until it validates.
fn field_editor(
    ui: &mut egui::Ui,
    doc: &TableDoc,
    view: &mut ViewState,
    chunk: u16,
    field: &FieldView,
    buffer_key: (u16, i64, Option<usize>, &'static str),
) -> Option<Value> {
    let width = ui.available_width();
    let height = crate::ui::style::PROPERTY_VALUE;
    let mut new_value = None;
    if let Some(target) = field.reference {
        // A reference is one choice field: the picker is the field, as in the details.
        let chosen = reference_picker(
            ui,
            doc,
            view,
            (chunk, field.name, None),
            target,
            field.value.as_i64(),
        );
        if let Some(chosen) = chosen {
            if field.value.as_i64() != Some(chosen) {
                new_value = Some(Value::from(chosen));
            }
        }
        return new_value;
    }
    match field.kind {
        Kind::F32 => {
            let mut x = field.value.as_f64().unwrap_or(0.0) as f32;
            if ui
                .add(
                    egui::DragValue::new(&mut x)
                        .speed(0.01)
                        .min_size(egui::vec2(width, height)),
                )
                .changed()
            {
                new_value = Some(Value::from(f64::from(x)));
            }
        }
        Kind::Str(_) => {
            let mut text = field.value.as_str().unwrap_or("").to_string();
            if ui
                .add(
                    crate::ui::widgets::line_edit(&mut text)
                        .desired_width(width)
                        .min_size(egui::vec2(width, height)),
                )
                .changed()
            {
                new_value = Some(Value::String(text));
            }
        }
        Kind::Raw(_) => {
            let mut text = view
                .raw_buf
                .get(&buffer_key)
                .cloned()
                .unwrap_or_else(|| field.value.as_str().unwrap_or("").to_string());
            if ui
                .add(
                    crate::ui::widgets::line_edit(&mut text)
                        .desired_width(width)
                        .min_size(egui::vec2(width, height)),
                )
                .changed()
            {
                view.raw_buf.insert(buffer_key, text.clone());
                new_value = Some(Value::String(text));
            }
        }
        kind => {
            if let Some((min, max)) = int_range(kind) {
                let mut x = field.value.as_i64().unwrap_or(0);
                if ui
                    .add(
                        egui::DragValue::new(&mut x)
                            .range(min..=max)
                            .speed(1.0)
                            .min_size(egui::vec2(width, height)),
                    )
                    .changed()
                {
                    new_value = Some(Value::from(x));
                }
            }
        }
    }
    new_value
}

/// What a raw field's label tooltip says: the table, column and storage kind, the unit the specs
/// state, the name a `StringID` resolves to and, once changed, the game's own value.
fn field_hint(doc: &TableDoc, chunk: u16, field: &FieldView) -> String {
    let mut hint = super::display::tooltip(chunk, field.name, field.kind);
    if let Some(unit) = super::simple::unit_hint(chunk, field.name) {
        hint.push_str(" · ");
        hint.push_str(unit);
    }
    if field.name == "StringID" {
        if let Some(text) = field
            .value
            .as_u64()
            .and_then(|n| u16::try_from(n).ok())
            .and_then(|id| doc.text(id))
        {
            hint.push_str(" · shows: ");
            hint.push_str(text);
        }
    }
    if field.changed {
        if let Some(original) = &field.baseline {
            hint.push_str(" · original: ");
            hint.push_str(&value_text(original));
        }
    }
    hint
}

/// One child row's field editor, by kind. Returns the value the widget changed to, if any. A raw
/// field keeps the typed text in `view.raw_buf` until it validates.
fn value_editor(
    ui: &mut egui::Ui,
    view: &mut ViewState,
    buffer_key: (u16, i64, Option<usize>, &'static str),
    kind: Kind,
    value: &Value,
    width: f32,
) -> Option<Value> {
    let mut new_value = None;
    match kind {
        Kind::F32 => {
            let mut x = value.as_f64().unwrap_or(0.0) as f32;
            if ui.add(egui::DragValue::new(&mut x).speed(0.01)).changed() {
                new_value = Some(Value::from(f64::from(x)));
            }
        }
        Kind::Str(_) => {
            let mut text = value.as_str().unwrap_or("").to_string();
            if wide_editor(ui, width, |ui| {
                ui.add(crate::ui::widgets::line_edit(&mut text).desired_width(width))
            })
            .changed()
            {
                new_value = Some(Value::String(text));
            }
        }
        Kind::Raw(_) => {
            let mut text = view
                .raw_buf
                .get(&buffer_key)
                .cloned()
                .unwrap_or_else(|| value.as_str().unwrap_or("").to_string());
            if wide_editor(ui, width * 2.0, |ui| {
                ui.add(crate::ui::widgets::line_edit(&mut text).desired_width(width * 2.0))
            })
            .changed()
            {
                view.raw_buf.insert(buffer_key, text.clone());
                new_value = Some(Value::String(text));
            }
        }
        kind => {
            if let Some((min, max)) = int_range(kind) {
                let mut x = value.as_i64().unwrap_or(0);
                if ui
                    .add(egui::DragValue::new(&mut x).range(min..=max).speed(1.0))
                    .changed()
                {
                    new_value = Some(Value::from(x));
                }
            }
        }
    }
    new_value
}

/// Run a field editor that claims `width` points even when its layout grants less: a child row's
/// grid gives a cell its minimum column width, and a text field clamps its desired width to the
/// room it is given. Claiming the cell makes the grid measure the field.
fn wide_editor(
    ui: &mut egui::Ui,
    width: f32,
    add: impl FnOnce(&mut egui::Ui) -> egui::Response,
) -> egui::Response {
    let cell = egui::Rect::from_min_size(
        ui.cursor().min,
        egui::vec2(width, ui.spacing().interact_size.y),
    );
    let mut child = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(cell)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let response = add(&mut child);
    ui.advance_cursor_after_rect(cell);
    response
}

/// The display name of a reference's target row (`(none)` when the field is zero).
fn reference_name(doc: &TableDoc, target: u16, id: Option<i64>) -> String {
    match id {
        Some(0) | None => "(none)".to_string(),
        Some(id) => {
            let name = doc.display_name(target, id);
            if name.is_empty() {
                format!("{target}:{id}")
            } else {
                name
            }
        }
    }
}

/// A picker over the target table's rows, narrowed by a search box. Returns the chosen key.
fn reference_picker(
    ui: &mut egui::Ui,
    doc: &TableDoc,
    view: &mut ViewState,
    slot: (u16, &'static str, Option<usize>),
    target: u16,
    current: Option<i64>,
) -> Option<i64> {
    let label = current.filter(|id| *id != 0).map_or_else(
        || "choose…".to_string(),
        |id| {
            let name = doc.display_name(target, id);
            if name.trim().is_empty() {
                format!("{} {id}", table_name(doc, target))
            } else {
                name
            }
        },
    );
    let mut chosen = None;
    egui::ComboBox::from_id_salt(("dbedit_pick", slot.0, slot.1, slot.2))
        .selected_text(label)
        .show_ui(ui, |ui| {
            let search = view.pick_search.entry(slot).or_default();
            crate::ui::widgets::search_field(ui, search, "Search name or key");
            let needle = search.trim().to_string();
            let mut shown = 0usize;
            egui::ScrollArea::vertical()
                .id_salt(("dbedit_pick_list", slot.0, slot.1, slot.2))
                .max_height(260.0)
                .show(ui, |ui| {
                    for key in doc.keys(target) {
                        if shown >= PICKER_ROWS {
                            ui.label(
                                egui::RichText::new(format!(
                                    "… more rows: type to narrow (showing {PICKER_ROWS})"
                                ))
                                .weak(),
                            );
                            break;
                        }
                        let name = doc.display_name(target, key);
                        let line = if name.is_empty() {
                            format!("{key}")
                        } else {
                            format!("{key}  {name}")
                        };
                        if !needle.is_empty() && !crate::ui::widgets::search_matches(&needle, &line)
                        {
                            continue;
                        }
                        shown += 1;
                        if ui
                            .add(egui::Button::selectable(current == Some(key), line))
                            .clicked()
                        {
                            chosen = Some(key);
                            ui.close();
                        }
                    }
                });
        });
    chosen
}

/// One child table under the selected row: every row of the key, editable as a set.
fn child_section(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    view: &mut ViewState,
    child: &ChildTable,
    parent_key: i64,
) {
    let chunk = child.chunk;
    let rows: Vec<ChildRowView> = doc.child_rows(chunk, parent_key);
    let known = doc.chunks().contains(&chunk);
    let heading = format!(
        "{} — {} ({chunk}) · {} row{}",
        child.title,
        table_name(doc, chunk),
        rows.len(),
        crate::ui::widgets::plural_suffix(rows.len())
    );
    egui::CollapsingHeader::new(heading)
        .id_salt(("dbedit_child", chunk))
        .default_open(child.parent == 2024)
        .show(ui, |ui| {
            if !known {
                ui.label(egui::RichText::new("this database has no such table").weak());
                return;
            }
            let columns: Vec<&'static str> = if child.columns.is_empty() {
                doc.fields(chunk)
                    .iter()
                    .map(|f| f.name)
                    .filter(|n| Some(*n) != sf_mod::identity_field(chunk))
                    .collect()
            } else {
                child.columns.to_vec()
            };
            let identity = sf_mod::identity_field(chunk);
            let mut remove: Option<usize> = None;
            for (index, row) in rows.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(egui::RichText::new(format!("#{index}")).weak().monospace());
                    if row.added {
                        ui.label(egui::RichText::new("new").color(CHANGED));
                    }
                    for column in &columns {
                        let Some(field) = row.fields.iter().find(|f| f.name == *column) else {
                            continue;
                        };
                        ui.label(egui::RichText::new(field.name).weak().size(11.0))
                            .on_hover_text(kind_text(field.kind));
                        let buffer_key = (chunk, parent_key, Some(index), field.name);
                        let mut picked = None;
                        let changed = if !child.editable || Some(field.name) == identity {
                            ui.label(value_text(&field.value));
                            None
                        } else {
                            let value =
                                value_editor(ui, view, buffer_key, field.kind, &field.value, 90.0);
                            if let Some(target) = field.reference {
                                ui.label(
                                    egui::RichText::new(reference_name(
                                        doc,
                                        target,
                                        field.value.as_i64(),
                                    ))
                                    .weak()
                                    .size(11.0),
                                );
                                picked = reference_picker(
                                    ui,
                                    doc,
                                    view,
                                    (chunk, field.name, Some(index)),
                                    target,
                                    field.value.as_i64(),
                                )
                                .map(Value::from);
                            }
                            value.or(picked)
                        };
                        if let Some(value) = changed {
                            match doc.set_child_field(chunk, parent_key, index, field.name, value) {
                                Ok(()) => {
                                    view.raw_buf.remove(&buffer_key);
                                    view.notice = None;
                                    view.revision += 1;
                                }
                                Err(e) => notice(view, true, e.to_string()),
                            }
                        }
                    }
                    if child.editable && ui.small_button("remove").clicked() {
                        remove = Some(index);
                    }
                });
            }
            if let Some(index) = remove {
                match doc.remove_child_row(chunk, parent_key, index) {
                    Ok(()) => {
                        view.raw_buf.retain(|(c, k, i, _), _| {
                            !(*c == chunk && *k == parent_key && *i == Some(index))
                        });
                        view.notice = None;
                        view.revision += 1;
                    }
                    Err(e) => notice(view, true, e.to_string()),
                }
            }
            if !child.editable {
                ui.label(
                    egui::RichText::new(
                        "read-only: the records are variable-length (header + points), which \
                         the row-set form does not describe",
                    )
                    .weak(),
                );
            } else if ui.button("Add row").clicked() {
                match doc.add_child_row(chunk, parent_key) {
                    Ok(()) => {
                        view.notice = None;
                        view.revision += 1;
                    }
                    Err(e) => notice(view, true, e.to_string()),
                }
            }
        });
}

/// Every changed field with its baseline and new value.
fn diff_view(ui: &mut egui::Ui, doc: &TableDoc) {
    let diff = doc.diff();
    if diff.is_empty() {
        ui.label("No changes.");
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("dbedit_diff")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new("dbedit_diff_grid")
                .num_columns(5)
                .striped(true)
                .spacing([14.0, 4.0])
                .show(ui, |ui| {
                    for head in ["Table", "Row", "Field", "Baseline", "New"] {
                        ui.label(egui::RichText::new(head).weak());
                    }
                    ui.end_row();
                    for entry in &diff {
                        ui.label(format!(
                            "{} ({})",
                            table_name(doc, entry.chunk),
                            entry.chunk
                        ));
                        ui.label(if entry.row_added {
                            format!("{} (new)", entry.key)
                        } else {
                            entry.key.to_string()
                        });
                        ui.label(entry.field.as_str());
                        ui.label(
                            egui::RichText::new(
                                entry.baseline.as_ref().map_or("–".to_string(), value_text),
                            )
                            .weak(),
                        );
                        ui.label(egui::RichText::new(value_text(&entry.new)).color(CHANGED));
                        ui.end_row();
                    }
                });
        });
}

#[cfg(test)]
mod tests {
    use super::super::model::testutil::*;
    use super::super::presets;
    use super::*;
    use serde_json::json;

    /// The raw tables field grid is the shared property look (UX-14): the plain-language label,
    /// the value cell and "was <value>" for a changed field; there is no text `reset` button any
    /// more (the reset arrow is an icon).
    #[test]
    fn the_raw_field_grid_uses_the_shared_property_rows() {
        fn texts(output: &egui::FullOutput) -> Vec<String> {
            output
                .shapes
                .iter()
                .filter_map(|clipped| match &clipped.shape {
                    egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                    _ => None,
                })
                .collect()
        }
        fn draw(doc: &mut TableDoc, view: &mut ViewState, chunk: u16, key: i64) -> Vec<String> {
            let ctx = egui::Context::default();
            crate::ui::style::apply(&ctx);
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(900.0, 600.0),
                )),
                ..egui::RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                field_grid(ui, doc, view, chunk, key);
            });
            output.textures_delta.clear();
            texts(&output)
        }
        // A changed number: its curated label and the game's value as "was 10".
        let mut doc = spells_doc();
        doc.set_field(2002, 1, "ManaUsage", json!(55)).unwrap();
        let mut view = ViewState {
            selected: Some(1),
            ..ViewState::default()
        };
        let labels = draw(&mut doc, &mut view, 2002, 1);
        assert!(labels.iter().any(|text| text == "Mana cost"), "{labels:?}");
        assert!(labels.iter().any(|text| text == "was 10"), "{labels:?}");
        assert!(
            !labels.iter().any(|text| text == "reset"),
            "the reset is the shared arrow, not a text button: {labels:?}"
        );
        // A text field keeps the property cell: its label and content are drawn.
        let unit = {
            let mut row = vec![0u8; 64];
            row[0..2].copy_from_slice(&7u16.to_le_bytes());
            row[23..31].copy_from_slice(b"u_warden");
            row
        };
        let db = sf_data::Database::parse(&cff(&[(2024, 1, unit)])).unwrap();
        let mut doc = TableDoc::new(db);
        let mut view = ViewState {
            selected: Some(7),
            ..ViewState::default()
        };
        let labels = draw(&mut doc, &mut view, 2024, 7);
        assert!(labels.iter().any(|text| text == "Handle"), "{labels:?}");
        assert!(
            labels.iter().any(|text| text == "u_warden"),
            "the text field draws its value: {labels:?}"
        );
    }

    #[test]
    fn the_list_filters_by_search_and_changed_only() {
        let mut doc = spells_doc();
        doc.set_field(2002, 2, "ManaUsage", json!(99)).unwrap();
        let preset = presets::find("spells");
        let mut view = ViewState::default();

        refresh_visible(&doc, &mut view, preset, 2002);
        assert_eq!(view.visible, vec![1, 2]);

        view.changed_only = true;
        refresh_visible(&doc, &mut view, preset, 2002);
        assert_eq!(view.visible, vec![2]);

        view.changed_only = false;
        view.search = "99".to_string();
        refresh_visible(&doc, &mut view, preset, 2002);
        assert_eq!(view.visible, vec![2]);

        view.search = "nothing".to_string();
        refresh_visible(&doc, &mut view, preset, 2002);
        assert!(view.visible.is_empty());
    }

    /// Whether the row list draws a row whose text starts with prefix in a short window.
    fn rows_show(ctx: &egui::Context, doc: &TableDoc, view: &mut ViewState, prefix: &str) -> bool {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(500.0, 120.0),
            )),
            ..egui::RawInput::default()
        };
        let mut shown = false;
        for _ in 0..3 {
            let mut output = ctx.run_pass(input.clone(), |ctx| {
                ctx.root_ui(|ui| row_list(ui, doc, view, None, 2002));
            });
            output.textures_delta.clear();
            shown = output.shapes.iter().any(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => {
                    text.galley.text().trim_start().starts_with(prefix)
                        && clipped
                            .clip_rect
                            .contains_rect(egui::Rect::from_min_size(text.pos, text.galley.size()))
                }
                _ => false,
            });
        }
        shown
    }

    #[test]
    fn a_jumped_row_of_the_raw_grid_is_scrolled_into_view_even_past_a_search() {
        let mut doc = spells_doc();
        for key in 3..200 {
            doc.add_row(2002, key).unwrap();
        }
        let ctx = egui::Context::default();
        let mut view = ViewState::default();
        assert!(!rows_show(&ctx, &doc, &mut view, "150 "));
        view.search = "nothing".to_string();
        jump_to(&mut doc, &mut view, 2002, 150);
        assert!(rows_show(&ctx, &doc, &mut view, "150 "));
        assert!(view.search.is_empty());
    }

    /// A text field inside a grid cell keeps the width it asks for (the All tables' "String"):
    /// the cell starts at the grid's minimum column width and grows only from what it measures.
    #[test]
    fn a_string_field_keeps_its_width_inside_a_grid_cell() {
        let ctx = egui::Context::default();
        crate::ui::style::apply(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 400.0),
            )),
            ..egui::RawInput::default()
        };
        let mut widths = Vec::new();
        for _ in 0..3 {
            let mut output = ctx.run_pass(input.clone(), |ctx| {
                ctx.root_ui(|ui| {
                    egui::CentralPanel::default().show(ui, |ui| {
                        egui::Grid::new("field-grid").num_columns(3).show(ui, |ui| {
                            ui.label("Field");
                            ui.label("Baseline");
                            ui.label("Value");
                            ui.end_row();
                            ui.label("String");
                            ui.label("-");
                            ui.horizontal(|ui| {
                                let mut text = "Dari".to_string();
                                let response = wide_editor(ui, 160.0, |ui| {
                                    ui.add(
                                        crate::ui::widgets::line_edit(&mut text)
                                            .desired_width(160.0),
                                    )
                                });
                                widths.push(response.rect.width());
                            });
                            ui.end_row();
                        });
                    });
                });
            });
            output.textures_delta.clear();
        }
        assert!(
            widths.last().copied().unwrap_or(0.0) > 150.0,
            "the field keeps its width: {widths:?}"
        );
    }

    #[test]
    fn a_jump_out_of_the_shown_preset_leaves_it() {
        let spells = PRESETS.iter().position(|p| p.id == "spells");
        let mut view = ViewState {
            preset: spells,
            ..ViewState::default()
        };
        leave_foreign_preset(&mut view, 2002);
        assert_eq!(view.preset, spells, "its own table keeps it");
        leave_foreign_preset(&mut view, 2016);
        assert_eq!(view.preset, None);
    }

    #[test]
    fn the_list_follows_a_document_change_through_the_revision() {
        let mut doc = spells_doc();
        let preset = presets::find("spells");
        let mut view = ViewState::default();
        refresh_visible(&doc, &mut view, preset, 2002);
        assert_eq!(view.visible, vec![1, 2]);
        doc.add_row(2002, 3).unwrap();
        // Same key as before: the cached list is kept until the panel bumps the revision.
        refresh_visible(&doc, &mut view, preset, 2002);
        assert_eq!(view.visible, vec![1, 2]);
        view.revision += 1;
        refresh_visible(&doc, &mut view, preset, 2002);
        assert_eq!(view.visible, vec![1, 2, 3]);
    }

    #[test]
    fn add_row_uses_the_typed_key_or_the_next_free_one() {
        let mut doc = spells_doc();
        let mut view = ViewState::default();
        add_row(&mut doc, &mut view, 2002);
        assert_eq!(view.selected, Some(3));
        view.new_key = "40".to_string();
        add_row(&mut doc, &mut view, 2002);
        assert_eq!(view.selected, Some(40));
        view.new_key = "2".to_string();
        add_row(&mut doc, &mut view, 2002);
        assert!(matches!(view.notice, Some((true, _))));
        view.new_key = "abc".to_string();
        add_row(&mut doc, &mut view, 2002);
        assert!(matches!(view.notice, Some((true, _))));
        assert_eq!(doc.keys(2002), vec![1, 2, 3, 40]);
    }

    #[test]
    fn value_text_is_short_and_plain() {
        assert_eq!(value_text(&json!(5)), "5");
        assert_eq!(value_text(&json!("abc")), "abc");
        assert_eq!(value_text(&Value::Null), "–");
        let long = "x".repeat(60);
        assert_eq!(value_text(&json!(long)).chars().count(), 49);
    }

    #[test]
    fn the_saved_table_changes_come_back_with_the_project() {
        let mut doc = spells_doc();
        doc.set_field(2002, 1, "ManaUsage", json!(61)).unwrap();
        let dir = std::env::temp_dir().join(format!("sf-dbedit-view-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::dbedit::overlay::write_overlay(doc.doc_edits(), &dir).unwrap();

        let mut fresh = spells_doc();
        let count = crate::dbedit::overlay::read_changes(&mut fresh, &dir).unwrap();
        assert_eq!(count, 1, "the saved row is taken on");
        assert_eq!(fresh.value_of(2002, 1, "ManaUsage"), Some(json!(61)));
        assert!(!fresh.has_unsaved(), "an adopted key is the disk's own");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// EDAUD-46 review: a raw database read whose thread dies without a result (a panic
    /// included) is never mistaken for one still running — the job is cleared, the section
    /// says why, and the form offers the Load again.
    #[test]
    fn a_panicking_raw_database_read_clears_its_job_and_says_so() {
        let mut state = DbEditState::new();
        state.load_job = Some(crate::background::Job::start(
            "Loading the database",
            |_: &_| -> (u64, Result<TableDoc, String>) {
                panic!("the raw database read blew up");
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
        let (_, text) = state.view.notice.as_ref().expect("the section says why");
        assert!(text.contains("the database read failed"), "{text}");
        assert!(text.contains("panic"), "{text}");
        assert!(state.doc.is_none(), "nothing was applied");
    }

    /// EDAUD-46 review: an edit made while the raw read ran refuses the read's result — the
    /// edited document is not replaced.
    #[test]
    fn a_raw_database_read_is_refused_when_the_document_was_edited_while_it_read() {
        let mut state = DbEditState::new();
        state.load_job = Some(crate::background::Job::start(
            "Loading the database",
            move |_: &_| (u64::MAX, Ok(spells_doc())),
        ));
        // The revision moved since the read started (an edit bumped it).
        state.view.revision += 1;
        for _ in 0..500 {
            state.follow_load();
            if state.load_job().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(state.load_job().is_none(), "the result was taken");
        let (_, text) = state.view.notice.as_ref().expect("the section says why");
        assert!(text.contains("refused"), "{text}");
        assert!(state.doc.is_none(), "the edited document was not replaced");
    }
}
