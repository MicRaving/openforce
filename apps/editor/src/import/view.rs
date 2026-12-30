// SPDX-License-Identifier: GPL-3.0-or-later
//! The import manager's panel: a queue of files to import, each with its licence and author, a
//! preview, the results of the imports already done, and the mod's finished imports with a
//! Remove button each.
//!
//! The panel is [`show`], called with the [`ImportState`] the application keeps. The state holds
//! the logic (adding a file to the queue, running the imports, removing a finished one), so tests
//! drive it without a window; [`show`] only draws it and forwards the clicks.
//!
//! The flow: the modder pastes a path and presses *Add* (the kind is detected from the file's
//! bytes and can be overridden); the item shows a preview (a thumbnail for a texture, the format
//! and duration for a sound, the counts for a model, the joint names and the texture stem it
//! names); the licence and author fields must be filled in before the item can be imported;
//! *Import all* converts and places every queued item and moves it to the results list. An item
//! that fails stays in the queue with the reason in the results. Below them, every record of
//! `imports.json` is listed with a *Remove* button that asks for a confirmation and then deletes
//! the file, its sidecar and the record (`super::remove_import`).

use std::path::{Path, PathBuf};

use crate::luadata::{mesh as luadata_mesh, sources as luadata_sources};

use super::audio::{self, AudioInfo};
use super::manifest::{self, ImportRecord};
use super::model::{self, ModelInfo};
use super::texture::{self, Thumbnail};
use super::{
    detect_kind_named, file_name, import_file, read_source, ImportReport, Kind, Options, Provenance,
};

/// The longest side of a queue thumbnail, in texels.
const THUMB_SIDE: usize = 128;

/// What the modder chose for an item's kind.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum KindChoice {
    /// Detect it from the file.
    #[default]
    Auto,
    Texture,
    Audio,
    Model,
}

impl KindChoice {
    /// The kind this forces, if any.
    pub fn forced(self) -> Option<Kind> {
        match self {
            KindChoice::Auto => None,
            KindChoice::Texture => Some(Kind::Texture),
            KindChoice::Audio => Some(Kind::Audio),
            KindChoice::Model => Some(Kind::Model),
        }
    }
}

/// What the queue shows of a file.
pub enum Preview {
    Texture(Thumbnail),
    Audio(AudioInfo),
    Model(ModelInfo),
    /// The file cannot be previewed, so it cannot be imported; the reason.
    Failed(String),
}

/// One file waiting to be imported.
pub struct QueueItem {
    pub path: PathBuf,
    pub name: String,
    /// The kind found in the file's bytes.
    pub detected: Option<Kind>,
    pub choice: KindChoice,
    pub provenance: Provenance,
    pub preview: Preview,
    /// The GPU copy of a texture preview, made on first draw.
    texture: Option<egui::TextureHandle>,
}

impl QueueItem {
    /// The kind that will be imported: the modder's choice, else the detected one.
    pub fn kind(&self) -> Option<Kind> {
        self.choice.forced().or(self.detected)
    }

    /// Whether the item can be imported now; the reason when it cannot.
    pub fn ready(&self) -> Result<(), String> {
        if let Preview::Failed(why) = &self.preview {
            return Err(why.clone());
        }
        if self.kind().is_none() {
            return Err("the kind of this file is unknown".to_string());
        }
        self.provenance.check().map_err(|e| e.to_string())
    }
}

/// One finished (or failed) import.
pub struct ResultLine {
    pub name: String,
    pub outcome: Result<ImportReport, String>,
}

/// The "new mesh name" form: which table, which row, which fields, the stem
/// (`docs/spec/ASSETS-05-IMPORT.md` §8).
///
/// A mesh name is data in an `sql_*.lua` table, not a database column, so a new name is written by
/// patching the mod's copy of that table ([`crate::luadata::mesh`]). The form keeps the fields as
/// text and parses them when the modder presses the button; a bad number is a message, not a
/// panic.
pub struct MeshNameForm {
    pub kind: luadata_mesh::Kind,
    /// The row key, as typed.
    pub id: String,
    /// One checkbox per field of the kind, with its checked state.
    pub fields: Vec<(String, bool)>,
    /// The stem (the model import's own target name, or typed).
    pub stem: String,
    /// Append the row when the table has none.
    pub create_row: bool,
}

impl Default for MeshNameForm {
    fn default() -> Self {
        MeshNameForm::for_kind(luadata_mesh::Kind::Item)
    }
}

impl MeshNameForm {
    /// The form for a kind: every field of the kind starts checked.
    pub fn for_kind(kind: luadata_mesh::Kind) -> MeshNameForm {
        MeshNameForm {
            kind,
            id: String::new(),
            fields: kind
                .fields()
                .iter()
                .map(|name| ((*name).to_string(), true))
                .collect(),
            stem: String::new(),
            create_row: false,
        }
    }

    /// Switch the kind, keeping the stem and the typed id.
    pub fn set_kind(&mut self, kind: luadata_mesh::Kind) {
        let (id, stem, create_row) = (self.id.clone(), self.stem.clone(), self.create_row);
        *self = MeshNameForm::for_kind(kind);
        self.id = id;
        self.stem = stem;
        self.create_row = create_row;
    }

    /// The edit the form describes, or why it cannot be made.
    pub fn edit(&self) -> Result<luadata_mesh::MeshName, String> {
        let id = self
            .id
            .trim()
            .parse::<i64>()
            .map_err(|_| format!("the row key is a whole number, not '{}'", self.id.trim()))?;
        let fields: Vec<String> = self
            .fields
            .iter()
            .filter(|(_, checked)| *checked)
            .map(|(name, _)| name.clone())
            .collect();
        if fields.is_empty() {
            return Err("tick at least one field to name".to_string());
        }
        let stem = self.stem.trim().to_lowercase();
        luadata_mesh::check_stem(&stem)?;
        Ok(luadata_mesh::MeshName {
            kind: self.kind,
            id,
            fields,
            stem,
            create_row: self.create_row,
        })
    }
}

/// Everything the panel keeps between frames.
pub struct ImportState {
    /// The mod folder imports go into; `None` until a project is open.
    pub mod_dir: Option<PathBuf>,
    /// The path being typed.
    pub path_field: String,
    pub queue: Vec<QueueItem>,
    pub results: Vec<ResultLine>,
    /// A line for the modder: what the last button did.
    pub message: String,
    /// The mod's finished imports (`imports.json`), and the folder they were read from.
    pub finished: Vec<ImportRecord>,
    finished_for: Option<PathBuf>,
    /// Why the manifest could not be read, when it could not.
    pub finished_error: Option<String>,
    /// The target the modder asked to remove: the panel asks for a confirmation before deleting.
    pub removing: Option<String>,
    /// The install folder whose `modding/Original Scripts` is the base text of a mesh-name write;
    /// `SPELLFORCE_INSTALL` until the shell points it at the project's install.
    pub install: String,
    /// The new-mesh-name form.
    pub mesh_name: MeshNameForm,
    /// What the last mesh-name write did, or why it did nothing.
    pub mesh_notice: Option<(bool, String)>,
}

impl Default for ImportState {
    fn default() -> Self {
        ImportState {
            mod_dir: None,
            path_field: String::new(),
            queue: Vec::new(),
            results: Vec::new(),
            message: String::new(),
            finished: Vec::new(),
            finished_for: None,
            finished_error: None,
            removing: None,
            install: std::env::var("SPELLFORCE_INSTALL").unwrap_or_default(),
            mesh_name: MeshNameForm::default(),
            mesh_notice: None,
        }
    }
}

impl ImportState {
    /// The import check as Problems-dock rows (EDAUD-33): an unreadable `imports.json`, a queued
    /// file still missing its licence or author, a failed import and an import's warnings. An
    /// adapter only - the rules stay in [`crate::import`] and the manifest.
    pub fn problems(&self) -> Vec<crate::ui::problems::Problem> {
        use crate::ui::problems::{Jump, Problem, Severity, Source};
        let jump = || Jump::Asset {
            name: None,
            import: true,
        };
        let mut rows = Vec::new();
        if let Some(error) = &self.finished_error {
            rows.push(
                Problem::new(
                    Severity::Error,
                    Source::Asset,
                    "imports.json",
                    error.as_str(),
                )
                .going_to(jump()),
            );
        }
        for item in &self.queue {
            if item.provenance.licence.trim().is_empty() || item.provenance.author.trim().is_empty()
            {
                rows.push(
                    Problem::new(
                        Severity::Warning,
                        Source::Asset,
                        item.name.clone(),
                        "needs a licence and an author before it can be imported",
                    )
                    .going_to(jump()),
                );
            }
        }
        for line in &self.results {
            match &line.outcome {
                Ok(report) => {
                    for warning in &report.warnings {
                        rows.push(
                            Problem::new(
                                Severity::Warning,
                                Source::Asset,
                                report.target.clone(),
                                warning.as_str(),
                            )
                            .going_to(jump()),
                        );
                    }
                }
                Err(why) => {
                    rows.push(
                        Problem::new(
                            Severity::Error,
                            Source::Asset,
                            line.name.clone(),
                            why.as_str(),
                        )
                        .going_to(jump()),
                    );
                }
            }
        }
        rows
    }

    /// A state importing into `mod_dir`.
    pub fn for_mod(mod_dir: PathBuf) -> Self {
        Self {
            mod_dir: Some(mod_dir),
            ..Self::default()
        }
    }

    /// The game folder the shell reads (Settings: Project, Game folder).
    pub fn set_install(&mut self, install: &Path) {
        self.install = install.display().to_string();
    }

    /// Read the mod's finished imports, unless they were already read from this folder. A
    /// manifest that does not read is reported and leaves the list empty.
    pub fn refresh_finished(&mut self) {
        if self.finished_for == self.mod_dir {
            return;
        }
        self.finished_for = self.mod_dir.clone();
        self.finished.clear();
        self.finished_error = None;
        let Some(dir) = &self.mod_dir else {
            return;
        };
        match manifest::ImportManifest::load(dir) {
            Ok(manifest) => self.finished = manifest.imports,
            Err(error) => self.finished_error = Some(error.to_string()),
        }
    }

    /// Forget the finished list, so the next frame reads it again.
    pub fn invalidate_finished(&mut self) {
        self.finished_for = None;
    }

    /// Remove one finished import: its file, its sidecar and its record. The list is re-read
    /// afterwards, so what the panel shows is what the mod holds.
    pub fn remove_finished(&mut self, target: &str) -> Result<ImportRecord, String> {
        let Some(dir) = self.mod_dir.clone() else {
            return Err("open or create a project first: there is no mod folder".to_string());
        };
        let record = super::remove_import(&dir, target).map_err(|e| e.to_string())?;
        self.removing = None;
        self.invalidate_finished();
        self.refresh_finished();
        self.message = format!("removed {}", record.target);
        Ok(record)
    }

    /// Queue the file at `path`: read it, detect its kind, build its preview.
    pub fn add_file(&mut self, path: &Path) -> Result<(), String> {
        if self.queue.iter().any(|i| i.path == path) {
            return Err(format!("{} is already in the queue", path.display()));
        }
        let bytes = read_source(path).map_err(|e| e.to_string())?;
        let name = file_name(path);
        let detected = detect_kind_named(&name, &bytes);
        let preview = match detected {
            Some(Kind::Texture) => match texture::thumbnail(&name, &bytes, THUMB_SIDE) {
                Ok(t) => match &t.problem {
                    Some(problem) => Preview::Failed(problem.clone()),
                    None => Preview::Texture(t),
                },
                Err(e) => Preview::Failed(e.to_string()),
            },
            Some(Kind::Audio) => match audio::probe(&name, &bytes) {
                Ok(info) => Preview::Audio(info),
                Err(e) => Preview::Failed(e.to_string()),
            },
            Some(Kind::Model) => match model::probe(&bytes) {
                Ok(info) => Preview::Model(info),
                Err(e) => Preview::Failed(e.to_string()),
            },
            None => Preview::Failed(format!(
                "{name}: neither a texture (PNG, DDS, TGA), a sound (WAV, MP3, AAC) nor a model \
                 (glTF 2.0 binary, .glb)"
            )),
        };
        self.queue.push(QueueItem {
            path: path.to_path_buf(),
            name,
            detected,
            choice: KindChoice::Auto,
            provenance: Provenance::default(),
            preview,
            texture: None,
        });
        Ok(())
    }

    /// Queue every path in `text` (one per line; Explorer's quotes are dropped). The message
    /// says how many were added and why any were not.
    pub fn add_paths(&mut self, text: &str) {
        let (mut added, mut problems) = (0usize, Vec::new());
        for line in text.lines() {
            let line = line.trim().trim_matches('"').trim();
            if line.is_empty() {
                continue;
            }
            match self.add_file(Path::new(line)) {
                Ok(()) => added += 1,
                Err(why) => problems.push(why),
            }
        }
        self.message = if problems.is_empty() {
            format!(
                "{added} file{} added",
                crate::ui::widgets::plural_suffix(added)
            )
        } else {
            format!(
                "{added} file{} added; {}",
                crate::ui::widgets::plural_suffix(added),
                problems.join("; ")
            )
        };
    }

    /// Import every queued item that is ready. Items that fail stay in the queue (their reason
    /// is in the results); items that are not ready are left untouched.
    pub fn run_import(&mut self, date: &str) {
        let Some(mod_dir) = self.mod_dir.clone() else {
            self.message = "open or create a project first: there is no mod folder".to_string();
            return;
        };
        let mut kept = Vec::new();
        let (mut done, mut waiting) = (0usize, 0usize);
        for item in std::mem::take(&mut self.queue) {
            if item.ready().is_err() {
                waiting += 1;
                kept.push(item);
                continue;
            }
            let options = self.options_for(&mod_dir, &item);
            match import_file(&mod_dir, &item.path, &item.provenance, &options, date) {
                Ok(report) => {
                    done += 1;
                    // A model's own name is what a new mesh name would use: offer it.
                    if report.kind == Kind::Model {
                        if let Some(stem) = mesh_stem(&report.target) {
                            self.mesh_name.stem = stem;
                        }
                    }
                    self.results.push(ResultLine {
                        name: item.name.clone(),
                        outcome: Ok(report),
                    });
                }
                Err(e) => {
                    self.results.push(ResultLine {
                        name: item.name.clone(),
                        outcome: Err(e.to_string()),
                    });
                    kept.push(item);
                }
            }
        }
        self.queue = kept;
        self.invalidate_finished();
        // Inside the project's mod folder the files and the record wait for the one Save (B6).
        let held = done > 0 && crate::staged::holds(&mod_dir);
        let suffix = if held { " (waits for Save)" } else { "" };
        self.message = if waiting == 0 {
            format!("{done} imported{suffix}")
        } else {
            format!("{done} imported{suffix}; {waiting} still need a licence or author")
        };
    }

    /// What one queue item's import runs with: its kind, and a model's skeleton (the rig the mesh
    /// is skinned on, `super::model::skeleton_bones`).
    fn options_for(&self, mod_dir: &Path, item: &QueueItem) -> Options {
        let skeleton = if item.kind() == Some(Kind::Model) {
            super::target_stem(&item.name)
                .ok()
                .and_then(|stem| model::skeleton_bones(mod_dir, &stem))
        } else {
            None
        };
        Options {
            kind: item.kind(),
            skeleton,
        }
    }

    /// Write the new-mesh-name form into the mod's copy of its table
    /// (`docs/spec/ASSETS-05-IMPORT.md` §8).
    ///
    /// The base text is the install's `modding/Original Scripts` (or the mod's own copy, when it
    /// has one), so a second write builds on the first. The result is parsed and read back before
    /// it is written, and again after — [`luadata_mesh::write`] refuses a file the engine could
    /// not load.
    pub fn write_mesh_name(&mut self) -> Result<luadata_mesh::Write, String> {
        let Some(dir) = self.mod_dir.clone() else {
            return Err("open or create a project first: there is no mod folder".to_string());
        };
        let install = self.install.trim().to_string();
        if install.is_empty() {
            return Err(
                "name the install folder: the base text is its modding/Original Scripts"
                    .to_string(),
            );
        }
        let edit = self.mesh_name.edit()?;
        let root = luadata_sources::root(Path::new(&install));
        match luadata_mesh::write(&dir, &root, &edit) {
            Ok(write) => {
                let mut text = format!(
                    "wrote {} ({})",
                    write.file.display(),
                    if write.copied {
                        "copied from the install first"
                    } else {
                        "the mod's own copy"
                    }
                );
                for warning in &write.warnings {
                    text.push_str("; ");
                    text.push_str(warning);
                }
                self.mesh_notice = Some((false, text));
                Ok(write)
            }
            Err(e) => {
                self.mesh_notice = Some((true, e.clone()));
                Err(e)
            }
        }
    }

    /// Feed the panel a script step's vocabulary, for the windowed capture harness:
    /// `import:mesh=<kind>,<id>[,<field>[,<stem>]]` fills the new-mesh-name form, and
    /// `import:path=<file>` queues a file.
    ///
    /// The lead adds the step to `shell.rs` as `"import" if !rest.is_empty() => Step::Import(rest)`
    /// and calls this where the other steps apply.
    pub fn apply_step(&mut self, text: &str) -> Result<(), String> {
        let (verb, rest) = text.split_once('=').unwrap_or((text, ""));
        let rest = rest.trim();
        match verb.trim() {
            "mesh" => {
                let parts: Vec<&str> = rest.split(',').map(str::trim).collect();
                let (Some(kind), Some(id)) = (parts.first(), parts.get(1)) else {
                    return Err(format!("import:mesh needs KIND,ID: '{text}'"));
                };
                let kind = luadata_mesh::Kind::from_label(kind).ok_or_else(|| {
                    format!("no mesh table '{kind}'; item, head, object or building")
                })?;
                self.mesh_name = MeshNameForm::for_kind(kind);
                self.mesh_name.id = (*id).to_string();
                if let Some(field) = parts.get(2) {
                    for (name, checked) in &mut self.mesh_name.fields {
                        *checked = name == field;
                    }
                }
                if let Some(stem) = parts.get(3) {
                    self.mesh_name.stem = (*stem).to_string();
                }
                Ok(())
            }
            "path" if !rest.is_empty() => self.add_file(Path::new(rest)).map(|_| ()),
            _ => Err(format!(
                "unknown import step '{text}'; steps: mesh=KIND,ID[,FIELD[,STEM]], path=FILE"
            )),
        }
    }
}
fn mesh_stem(target: &str) -> Option<String> {
    let name = target.rsplit('/').next()?;
    name.strip_suffix(".msb").map(str::to_string)
}

/// Draw the import panel.
pub fn show(ui: &mut egui::Ui, state: &mut ImportState) {
    let (warn, error) = (ui.visuals().warn_fg_color, ui.visuals().error_fg_color);
    state.refresh_finished();
    ui.heading("Import");
    match &state.mod_dir {
        Some(dir) => {
            ui.label(format!("Into {}", dir.display()));
        }
        None => {
            ui.colored_label(
                warn,
                "Open or create a project first: imports go into its mod folder.",
            );
        }
    }
    ui.horizontal(|ui| {
        ui.label("File:");
        let edit = ui.add(
            crate::ui::widgets::line_edit(&mut state.path_field)
                .hint_text("path to a PNG, DDS, TGA, WAV, MP3, AAC or glTF 2.0 .glb file")
                .desired_width(420.0),
        );
        let enter = edit.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if ui
            .button("Browse...")
            .on_hover_text("Choose the file in the system's file dialog")
            .clicked()
        {
            if let Some(chosen) = crate::ui::dialog::browse(
                crate::ui::dialog::Pick::File(crate::ui::dialog::IMPORTS),
                &state.path_field,
            ) {
                state.path_field = chosen;
            }
        }
        if (ui.button("Add").clicked() || enter) && !state.path_field.trim().is_empty() {
            let text = std::mem::take(&mut state.path_field);
            state.add_paths(&text);
        }
    });
    if !state.message.is_empty() {
        ui.label(&state.message);
    }
    ui.separator();

    let ctx = ui.ctx().clone();
    let mut remove = None;
    egui::ScrollArea::vertical()
        .id_salt("import_queue")
        .max_height(420.0)
        .show(ui, |ui| {
            for (i, item) in state.queue.iter_mut().enumerate() {
                ui.push_id(i, |ui| {
                    ui.group(|ui| {
                        draw_item(ui, &ctx, item, warn, error);
                        if ui.button("Remove").clicked() {
                            remove = Some(i);
                        }
                    });
                });
            }
        });
    if let Some(i) = remove {
        state.queue.remove(i);
    }
    if state.queue.is_empty() {
        ui.label("The queue is empty.");
    }

    let can_import = state.mod_dir.is_some()
        && !state.queue.is_empty()
        && state.queue.iter().all(|i| i.ready().is_ok());
    ui.horizontal(|ui| {
        if ui
            .add_enabled(can_import, egui::Button::new("Import all"))
            .clicked()
        {
            state.run_import(&manifest::today());
        }
        if !state.results.is_empty() && ui.button("Clear results").clicked() {
            state.results.clear();
        }
    });

    if !state.results.is_empty() {
        ui.separator();
        ui.label("Results");
        for r in &state.results {
            match &r.outcome {
                Ok(report) => {
                    let replaced = if report.replaced { " (replaced)" } else { "" };
                    ui.label(format!(
                        "{} -> {}{replaced}: {}",
                        r.name, report.target, report.summary
                    ));
                    if !report.textures.is_empty() {
                        ui.label(
                            egui::RichText::new(format!(
                                "textures: {}",
                                report.textures.join(", ")
                            ))
                            .small()
                            .weak(),
                        );
                    }
                    for w in &report.warnings {
                        ui.colored_label(warn, w);
                    }
                }
                Err(why) => {
                    ui.colored_label(error, format!("{}: {why}", r.name));
                }
            }
        }
    }

    ui.separator();
    egui::CollapsingHeader::new("Name for a new model (so the game can find it)")
        .id_salt("import_mesh_name")
        .default_open(true)
        .show(ui, |ui| {
            mesh_name_panel(ui, state, error);
        });

    ui.separator();
    ui.label("In the mod");
    if let Some(why) = &state.finished_error {
        ui.colored_label(error, format!("{}: {why}", manifest::FILE_NAME));
    }
    if state.finished.is_empty() && state.finished_error.is_none() {
        ui.label("No finished imports yet.");
    }
    // A removal is confirmed on a second click: the card keeps the target while it asks.
    let mut remove_now: Option<String> = None;
    let mut ask: Option<String> = None;
    let mut cancel = false;
    for record in &state.finished {
        let target = record.target.clone();
        ui.push_id(&target, |ui| {
            ui.group(|ui| {
                let side = match &record.sidecar {
                    Some(side) => format!(" (+ {side})"),
                    None => String::new(),
                };
                ui.label(egui::RichText::new(format!("{}{side}", record.target)).strong());
                if !record.textures.is_empty() {
                    ui.label(
                        egui::RichText::new(format!("textures: {}", record.textures.join(", ")))
                            .small(),
                    );
                }
                ui.label(
                    egui::RichText::new(format!(
                        "{} · {} · {} · {} · {}",
                        record.kind, record.source_name, record.licence, record.author, record.date
                    ))
                    .small()
                    .weak(),
                );
                if !record.attribution.trim().is_empty() {
                    ui.label(egui::RichText::new(&record.attribution).small().weak());
                }
                if state.removing.as_deref() == Some(target.as_str()) {
                    ui.colored_label(
                        warn,
                        format!("Remove {target} and its file? This deletes it from the mod."),
                    );
                    ui.horizontal(|ui| {
                        if ui.button("Remove it").clicked() {
                            remove_now = Some(target.clone());
                        }
                        if ui.button("Keep it").clicked() {
                            cancel = true;
                        }
                    });
                } else if ui
                    .button("Remove")
                    .on_hover_text("delete the file, its sidecar and its record from the mod")
                    .clicked()
                {
                    ask = Some(target.clone());
                }
            });
        });
    }
    if cancel {
        state.removing = None;
    }
    if let Some(target) = ask {
        state.removing = Some(target);
    }
    if let Some(target) = remove_now {
        if let Err(why) = state.remove_finished(&target) {
            state.removing = None;
            state.message = why;
        }
    }
}

/// A mesh table column in plain words (the column name itself goes in the hover).
fn field_label(column: &str) -> &str {
    match column {
        "meshmalecold" | "meshmale" => "male look",
        "meshfemalecold" | "meshfemale" => "female look",
        "mesh" => "model",
        other => other,
    }
}
/// The "new mesh name" form: which table, which row, which fields and the stem.
///
/// A mesh name is not a database column: it is a field of the engine's `sql_*.lua` table, which a
/// mod shadows by shipping its own copy (`docs/spec/ASSETS-05-IMPORT.md` §8, `docs/MODS.md` §4).
pub fn mesh_name_panel(ui: &mut egui::Ui, state: &mut ImportState, error: egui::Color32) {
    ui.label(
        egui::RichText::new(
            "After you import a model, tell the game which thing wears it: pick what the model \
             is for, type that thing's row number, and choose a short name for the model \
             (letters, digits, _ and -). Example: a new sword for item 22 - choose Item, row 22, \
             name sword_ember. Only that one row changes; everything else stays as the game has it.",
        )
        .small()
        .weak(),
    );
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(if state.install.trim().is_empty() {
                crate::ui::style::NO_GAME_FOLDER.to_string()
            } else {
                format!("Game folder: {}", state.install)
            })
            .small()
            .weak(),
        );
    });
    ui.horizontal(|ui| {
        // The table's file name is a detail for modders: hover only.
        ui.label("What it is for").on_hover_text(format!(
            "written into the mod's script/{}",
            state.mesh_name.kind.table()
        ));
        let current = state.mesh_name.kind;
        egui::ComboBox::from_id_salt("mesh_kind")
            .selected_text(current.label())
            .show_ui(ui, |ui| {
                for kind in luadata_mesh::Kind::ALL {
                    if ui.selectable_label(kind == current, kind.label()).clicked()
                        && kind != current
                    {
                        state.mesh_name.set_kind(kind);
                    }
                }
            });
    });
    ui.horizontal(|ui| {
        ui.label("Row number");
        ui.add(
            crate::ui::widgets::line_edit(&mut state.mesh_name.id)
                .desired_width(90.0)
                .hint_text("e.g. 22"),
        );
        ui.label("Model name");
        ui.add(
            crate::ui::widgets::line_edit(&mut state.mesh_name.stem)
                .desired_width(280.0)
                .hint_text("e.g. sword_ember (a model import fills this in)"),
        );
    });
    ui.horizontal_wrapped(|ui| {
        ui.label("Write the name to:");
        for (name, checked) in &mut state.mesh_name.fields {
            // Plain words; the table's column name is in the hover.
            ui.checkbox(checked, field_label(name))
                .on_hover_text(format!("column {name}"));
        }
        ui.checkbox(&mut state.mesh_name.create_row, "add the row");
    });
    let enabled = state.mod_dir.is_some() && !state.install.trim().is_empty();
    ui.horizontal(|ui| {
        if ui
            .add_enabled(enabled, egui::Button::new("Write into the mod's table"))
            .on_hover_text(
                "patch the row's mesh field; every other byte stays as the install wrote it",
            )
            .clicked()
        {
            let _ = state.write_mesh_name();
        }
        if let Some((is_error, text)) = &state.mesh_notice {
            if *is_error {
                ui.colored_label(error, text.as_str());
            } else {
                ui.label(text.as_str());
            }
        }
    });
}

/// One queue entry: name, kind, preview, licence/author fields, readiness.
fn draw_item(
    ui: &mut egui::Ui,
    ctx: &egui::Context,
    item: &mut QueueItem,
    warn: egui::Color32,
    error: egui::Color32,
) {
    ui.label(egui::RichText::new(&item.name).strong());
    ui.horizontal(|ui| {
        ui.label("Kind:");
        ui.selectable_value(&mut item.choice, KindChoice::Auto, "Auto");
        ui.selectable_value(&mut item.choice, KindChoice::Texture, "Texture");
        ui.selectable_value(&mut item.choice, KindChoice::Audio, "Audio");
        ui.selectable_value(&mut item.choice, KindChoice::Model, "Model");
        match item.kind() {
            Some(k) => ui.label(format!("-> {}", k.label())),
            None => ui.colored_label(warn, "unknown"),
        };
    });
    match &item.preview {
        Preview::Texture(t) => {
            if item.texture.is_none() {
                let image = egui::ColorImage::from_rgba_unmultiplied([t.width, t.height], &t.rgba);
                item.texture = Some(ctx.load_texture(
                    format!("import-{}", item.name),
                    image,
                    egui::TextureOptions::NEAREST,
                ));
            }
            if let Some(handle) = &item.texture {
                ui.add(
                    egui::Image::from_texture(handle)
                        .fit_to_exact_size(egui::vec2(t.width as f32, t.height as f32)),
                );
            }
            ui.label(format!(
                "{}x{} {}, {} alpha, {} class",
                t.source_width,
                t.source_height,
                t.source,
                texture::alpha_label(t.alpha),
                super::texture::class_label(t.class)
            ));
        }
        Preview::Audio(info) => {
            ui.label(info.line());
        }
        Preview::Model(info) => {
            ui.label(info.line());
            if info.skinned && !info.joints.is_empty() {
                ui.label(
                    egui::RichText::new(format!("joints: {}", info.joints.join(", ")))
                        .small()
                        .weak(),
                );
            }
        }
        Preview::Failed(why) => {
            ui.colored_label(error, why);
        }
    }
    ui.horizontal(|ui| {
        ui.label("Licence:");
        ui.add(
            crate::ui::widgets::line_edit(&mut item.provenance.licence)
                .hint_text("required, e.g. CC0, CC-BY-4.0, own work")
                .desired_width(300.0),
        );
    });
    ui.horizontal(|ui| {
        ui.label("Author:");
        ui.add(
            crate::ui::widgets::line_edit(&mut item.provenance.author)
                .hint_text("required")
                .desired_width(300.0),
        );
    });
    ui.horizontal(|ui| {
        ui.label("Attribution:");
        ui.add(
            egui::TextEdit::multiline(&mut item.provenance.attribution)
                .hint_text("the credit line, if the licence asks for one")
                .desired_rows(2)
                .desired_width(300.0),
        );
    });
    match item.ready() {
        Ok(()) => {
            ui.label("Ready to import.");
        }
        Err(why) => {
            ui.colored_label(warn, why);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::manifest::ImportManifest;
    use super::super::{audio, texture};
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("of_import_{name}_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn fill(state: &mut ImportState) {
        for item in &mut state.queue {
            item.provenance.licence = "CC0".to_string();
            item.provenance.author = "Test Author".to_string();
        }
    }

    #[test]
    fn queue_detects_kinds_and_previews() {
        let dir = scratch("queue");
        let png = dir.join("Tile.png");
        let wav = dir.join("bell.wav");
        std::fs::write(&png, texture::tests::synthetic_png(8, 8, false)).unwrap();
        std::fs::write(&wav, audio::tests::synthetic_wav(2205)).unwrap();
        let mut state = ImportState::for_mod(dir.join("mod"));
        state.add_paths(&format!("\"{}\"\n{}\n", png.display(), wav.display()));
        assert_eq!(state.queue.len(), 2);
        assert_eq!(state.queue[0].detected, Some(Kind::Texture));
        assert!(matches!(state.queue[0].preview, Preview::Texture(_)));
        assert_eq!(state.queue[1].detected, Some(Kind::Audio));
        assert!(matches!(state.queue[1].preview, Preview::Audio(_)));
        // The same file twice, and a file that does not exist.
        state.add_paths(&png.display().to_string());
        state.add_paths(&dir.join("missing.png").display().to_string());
        assert_eq!(state.queue.len(), 2);
        assert!(state.message.contains("0 files added"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_bad_file_is_queued_but_never_ready() {
        let dir = scratch("bad");
        let junk = dir.join("notes.txt");
        std::fs::write(&junk, "just some text").unwrap();
        let odd = dir.join("odd.png");
        std::fs::write(&odd, texture::tests::synthetic_png(6, 6, false)).unwrap();
        let mut state = ImportState::for_mod(dir.join("mod"));
        state.add_paths(&format!("{}\n{}", junk.display(), odd.display()));
        fill(&mut state);
        assert_eq!(state.queue.len(), 2);
        assert!(state.queue.iter().all(|i| i.ready().is_err()));
        state.run_import("2026-11-07");
        assert_eq!(state.queue.len(), 2);
        assert!(state.results.is_empty());
        assert!(!dir.join("mod").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn licence_and_author_are_required() {
        let dir = scratch("licence");
        let png = dir.join("tile.png");
        std::fs::write(&png, texture::tests::synthetic_png(4, 4, false)).unwrap();
        let mut state = ImportState::for_mod(dir.join("mod"));
        state.add_paths(&png.display().to_string());
        assert!(state.queue[0].ready().is_err());
        state.run_import("2026-11-07");
        assert_eq!(state.queue.len(), 1);
        assert!(!dir.join("mod").exists());
        let refused = super::import_file(
            &dir.join("mod"),
            &png,
            &Provenance::default(),
            &Options::default(),
            "2026-11-07",
        );
        assert!(refused.is_err());
        assert!(!dir.join("mod").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn import_places_files_records_them_and_reimport_replaces() {
        let dir = scratch("run");
        let png = dir.join("Tile.png");
        let wav = dir.join("bell.wav");
        std::fs::write(&png, texture::tests::synthetic_png(8, 8, false)).unwrap();
        std::fs::write(&wav, audio::tests::synthetic_wav(2205)).unwrap();
        let mod_dir = dir.join("mod");
        let mut state = ImportState::for_mod(mod_dir.clone());
        state.add_paths(&format!("{}\n{}", png.display(), wav.display()));
        fill(&mut state);
        state.run_import("2026-11-07");
        assert!(state.queue.is_empty(), "{}", state.message);
        assert_eq!(state.results.len(), 2);
        assert!(state.results.iter().all(|r| r.outcome.is_ok()));

        let ktx = std::fs::read(mod_dir.join("texture/tile.ktx2")).unwrap();
        assert!(sf_image::ktx2::Ktx2Image::parse(&ktx).is_ok());
        assert_eq!(
            std::fs::read(mod_dir.join("sound/bell.wav")).unwrap(),
            audio::tests::synthetic_wav(2205)
        );
        let manifest = ImportManifest::load(&mod_dir).unwrap();
        assert_eq!(manifest.imports.len(), 2);
        let record = manifest.find("texture/tile.ktx2").unwrap();
        assert_eq!(record.source_name, "Tile.png");
        assert_eq!(record.licence, "CC0");
        assert_eq!(record.author, "Test Author");
        assert_eq!(record.date, "2026-11-07");
        assert_eq!(record.kind, "texture");

        // Import the same texture again, under another licence: one record, replaced.
        let report = import_file(
            &mod_dir,
            &png,
            &Provenance {
                licence: "CC-BY-4.0".to_string(),
                author: "Someone Else".to_string(),
                attribution: "Tile by Someone Else".to_string(),
            },
            &Options::default(),
            "2026-11-08",
        )
        .unwrap();
        assert!(report.replaced);
        let manifest = ImportManifest::load(&mod_dir).unwrap();
        assert_eq!(manifest.imports.len(), 2);
        assert_eq!(
            manifest.find("texture/tile.ktx2").unwrap().licence,
            "CC-BY-4.0"
        );
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_mod_folder_means_no_import() {
        let dir = scratch("nomod");
        let png = dir.join("tile.png");
        std::fs::write(&png, texture::tests::synthetic_png(4, 4, false)).unwrap();
        let mut state = ImportState::default();
        state.add_paths(&png.display().to_string());
        fill(&mut state);
        state.run_import("2026-11-07");
        assert_eq!(state.queue.len(), 1);
        assert!(state.results.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The finished list is read from the mod's `imports.json`, and its Remove deletes the file,
    /// its sidecar and the record — and asking for a removal does not delete anything by itself.
    #[test]
    fn a_finished_import_is_listed_and_its_remove_deletes_it() {
        let dir = scratch("finished");
        let mod_dir = dir.join("mod");
        std::fs::create_dir_all(&mod_dir).unwrap();
        let texture = dir.join("tile.png");
        std::fs::write(&texture, texture::tests::synthetic_png(8, 8, false)).unwrap();
        let mut state = ImportState::for_mod(mod_dir.clone());
        state.add_paths(&texture.display().to_string());
        fill(&mut state);
        state.run_import("2026-11-09");
        assert_eq!(state.results.len(), 1);

        // The next frame reads the manifest, which now holds the import.
        state.refresh_finished();
        assert_eq!(state.finished.len(), 1);
        assert_eq!(state.finished[0].target, "texture/tile.ktx2");
        assert!(mod_dir.join("texture/tile.ktx2").is_file());

        // Asking to remove is only a question: nothing is deleted yet.
        state.removing = Some("texture/tile.ktx2".to_string());
        assert!(mod_dir.join("texture/tile.ktx2").is_file());

        let removed = state.remove_finished("texture/tile.ktx2").expect("removed");
        assert_eq!(removed.kind, "texture");
        assert_eq!(state.removing, None);
        assert!(!mod_dir.join("texture/tile.ktx2").exists());
        assert!(state.finished.is_empty(), "the list was re-read");
        assert!(state.message.starts_with("removed"));
        assert!(state.remove_finished("texture/tile.ktx2").is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The new-mesh-name form and the step that fills it for a capture.
    #[test]
    fn the_mesh_name_step_fills_the_form() {
        let mut state = ImportState::default();
        state
            .apply_step("mesh=item,22,meshmalecold,figure_new")
            .expect("the step is understood");
        assert_eq!(state.mesh_name.kind, luadata_mesh::Kind::Item);
        assert_eq!(state.mesh_name.id, "22");
        assert_eq!(state.mesh_name.stem, "figure_new");
        assert_eq!(
            state.mesh_name.fields,
            vec![
                ("meshmalecold".to_string(), true),
                ("meshfemalecold".to_string(), false)
            ]
        );
        let edit = state.mesh_name.edit().expect("the form is valid");
        assert_eq!(edit.id, 22);
        assert_eq!(edit.fields, vec!["meshmalecold".to_string()]);
        // A step with no table is a message, not a panic; the kinds are the four tables.
        assert!(state.apply_step("mesh=gizmo,1").is_err());
        assert!(state.apply_step("nonsense").is_err());
        state.apply_step("mesh=object,900").unwrap();
        assert_eq!(state.mesh_name.fields, vec![("mesh".to_string(), true)]);
    }

    /// The panel lays out with the new-mesh-name form filled in (the shape a capture shows).
    /// Headless only: the windowed capture needs the `import:` step the report asks the lead for.
    #[test]
    fn the_panel_lays_out_with_a_filled_mesh_name() {
        let mut state = ImportState {
            install: "C:/nowhere".to_string(),
            mesh_name: MeshNameForm::for_kind(luadata_mesh::Kind::Item),
            mesh_notice: Some((false, "wrote C:/mod/script/sql_item.lua".to_string())),
            ..ImportState::default()
        };
        state.mesh_name.id = "22".to_string();
        state.mesh_name.stem = "figure_hero_body_new".to_string();
        let context = egui::Context::default();
        for _ in 0..2 {
            let mut output = context.run_ui(egui::RawInput::default(), |ui| show(ui, &mut state));
            output.textures_delta.clear();
        }
    }

    /// The new-mesh-name form: a synthetic base, one field changed, and the mod's copy is the base
    /// with that field — the other fields and the banner untouched.
    #[test]
    fn the_new_mesh_name_form_writes_the_mods_table() {
        let dir = scratch("meshname");
        let install = dir.join("install");
        let mod_dir = dir.join("mod");
        let originals = install.join("modding/Original Scripts/script");
        std::fs::create_dir_all(&originals).unwrap();
        std::fs::create_dir_all(&mod_dir).unwrap();
        let base =
            "-------------------------------------------------------------------------------\n\
-- Desc: SQL-export\n\
-------------------------------------------------------------------------------\n\n\
return {\n\
[22] = {name=\"Sword\", meshmalecold=\"sword_a\", meshfemalecold=\"sword_b\", cat=5},\n\
}\n";
        std::fs::write(originals.join("sql_item.lua"), base).unwrap();

        let mut state = ImportState::for_mod(mod_dir.clone());
        state.install = install.display().to_string();
        state.mesh_name = MeshNameForm::for_kind(luadata_mesh::Kind::Item);
        state.mesh_name.id = "22".to_string();
        state.mesh_name.fields = vec![
            ("meshmalecold".to_string(), true),
            ("meshfemalecold".to_string(), false),
        ];
        state.mesh_name.stem = "Figure_New".to_string();

        let write = state.write_mesh_name().expect("the write succeeds");
        assert!(write.copied, "the mod had no copy, so the base was copied");
        let written = std::fs::read_to_string(mod_dir.join("script/sql_item.lua")).unwrap();
        assert!(
            written.starts_with("----------------------------------"),
            "{written}"
        );
        assert!(written.contains("meshmalecold=\"figure_new\""), "{written}");
        assert!(written.contains("meshfemalecold=\"sword_b\""), "{written}");
        assert!(written.contains("name=\"Sword\""), "{written}");
        assert!(state.mesh_notice.is_some());

        // A second write patches the mod's own copy (the stem is lower-cased on the way in).
        state.mesh_name.fields = vec![("meshfemalecold".to_string(), true)];
        state.mesh_name.stem = "sword_b2".to_string();
        let write = state.write_mesh_name().expect("the second write succeeds");
        assert!(!write.copied, "the mod's copy is patched from now on");
        let written = std::fs::read_to_string(mod_dir.join("script/sql_item.lua")).unwrap();
        assert!(written.contains("meshmalecold=\"figure_new\""), "{written}");
        assert!(written.contains("meshfemalecold=\"sword_b2\""), "{written}");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The form refuses what the table cannot hold, before anything is written.
    #[test]
    fn the_new_mesh_name_form_refuses_a_bad_key_or_an_empty_field_set() {
        let mut form = MeshNameForm::for_kind(luadata_mesh::Kind::Item);
        form.stem = "x".to_string();
        form.id = "22".to_string();
        assert!(form.edit().is_ok());
        form.id = "twenty two".to_string();
        assert!(form.edit().is_err());
        form.id = "22".to_string();
        for (_, checked) in &mut form.fields {
            *checked = false;
        }
        assert!(form.edit().is_err());
        form.fields = vec![("meshmalecold".to_string(), true)];
        form.stem = "upper".to_string();
        assert_eq!(form.edit().unwrap().stem, "upper");
        form.stem = "Main".to_string();
        assert_eq!(form.edit().unwrap().stem, "main", "a stem is lower-cased");
        form.stem = "a/b".to_string();
        assert!(form.edit().is_err(), "a stem is a-z 0-9 _ - only");

        // Switching the kind resets the fields to the new kind's, keeping the stem and the key.
        let mut form = MeshNameForm::for_kind(luadata_mesh::Kind::Item);
        form.id = "7".to_string();
        form.stem = "gate".to_string();
        form.set_kind(luadata_mesh::Kind::Object);
        assert_eq!(form.id, "7");
        assert_eq!(form.stem, "gate");
        assert_eq!(form.fields, vec![("mesh".to_string(), true)]);
    }
}
