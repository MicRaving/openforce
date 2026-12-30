// SPDX-License-Identifier: GPL-3.0-or-later
//! The Game data tab (UX-14): **one catalogue** over the game's tables, and the raw table editor
//! as a mode of the same tab.
//!
//! * one search over every kind, the kind chips (Units, Heroes, Buildings, Items, Objects,
//!   Spells) and the filters (placed on this map, changed by me, the kind's own categories);
//! * multi-select with **Set for all** and **Reset selected**, one undo step each;
//! * **Used by** (the rows of other tables that name the selected row), **My changes** (the
//!   selected row's edits with a reset per field) and **Compare** (original beside mine);
//! * the Spells chip is still the rich spell editor (`crate::spells::show`) until UX-16 gives
//!   Spells its own rail view;
//! * the **Factions** view and the **Build trees** family are gone: the Factions rail item is the
//!   faction editor, and the build tree is its Buildings tab;
//! * the raw tables mode is [`crate::dbedit::show`] (`docs/spec/EDITOR-DATA.md`), with every
//!   field in the shared property look.
//!
//! The catalogue's widgets are in [`super::catalogue`]; this module owns the state, the document
//! and the script steps. The rules and their sources are in `docs/spec/EDITOR-CATALOG.md` §11.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use super::details::KindTables;
use super::model::TableDoc;
use super::usedby::{self, UsedByGroup};
use super::DbEditState;
use crate::catalog::{CatalogState, Kind, PlacedSet};
use crate::preview::PreviewState;
use serde_json::Value;
use sf_data::fields::Kind as FieldKind;

/// One kind chip of the catalogue. The Heroes chip is the Units kind narrowed to the game's
/// hero role (`EDITOR-CATALOG-03`: a creature named by a hero rune).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Chip {
    pub kind: Kind,
    pub title: &'static str,
    /// A category every entry of the chip must carry (`role:hero` for Heroes).
    pub preset: Option<&'static str>,
}

impl Chip {
    /// The chips, in the order the catalogue draws them.
    pub const ALL: [Chip; 6] = [
        Chip {
            kind: Kind::Units,
            title: "Units",
            preset: None,
        },
        Chip {
            kind: Kind::Units,
            title: "Heroes",
            preset: Some("role:hero"),
        },
        Chip {
            kind: Kind::Buildings,
            title: "Buildings",
            preset: None,
        },
        Chip {
            kind: Kind::Items,
            title: "Items",
            preset: None,
        },
        Chip {
            kind: Kind::Objects,
            title: "Objects",
            preset: None,
        },
        Chip {
            kind: Kind::Spells,
            title: "Spells",
            preset: None,
        },
    ];

    /// The chip that shows a kind plainly (the first one; Heroes is a narrowed Units).
    pub fn of_kind(kind: Kind) -> usize {
        Chip::ALL
            .iter()
            .position(|chip| chip.kind == kind && chip.preset.is_none())
            .unwrap_or(0)
    }
}

/// What the Data tab keeps between frames besides the document: the chip, the selection, the
/// filters, the bulk editor and the inspector's caches.
pub struct DataState {
    /// The database editor's state: the one document the raw tables mode, the left bar and this
    /// tab read and edit, with its undo history and the preview device.
    pub dbedit: DbEditState,
    /// The catalogue: the same entries, categories and icons the right bar shows.
    pub catalog: CatalogState,
    /// The rich spell editor the Spells chip shows (UX-16 gives it a rail view).
    spells: crate::spells::SpellEditState,
    /// The chip on show: an index into [`Chip::ALL`].
    pub(crate) chip: usize,
    /// The primary row (its details, compare view and inspector).
    pub(crate) selected: Option<u16>,
    /// Every row Ctrl+click picked, always of the chip's kind.
    pub(crate) chosen: BTreeSet<u16>,
    /// The list row a jump asked for, with the frames left to bring it into view.
    pub(crate) reveal: Option<(u16, u8)>,
    /// Only the rows this author changed.
    pub(crate) changed_only: bool,
    /// The details show the original beside the current values.
    pub(crate) compare: bool,
    /// Compare also lists the fields that are unchanged.
    pub(crate) compare_all: bool,
    /// The bulk editor's field and the typed value.
    pub(crate) bulk_field: Option<&'static str>,
    pub(crate) bulk_text: String,
    /// A Used-by link to a table the catalogue does not list: the shell shows Raw tables at it.
    raw_jump: Option<(u16, i64)>,
    /// Used by's cached answer: (chunk, id, document revision, groups).
    used_by: Option<(u16, u16, u64, Vec<UsedByGroup>)>,
    /// The install folder typed into the load form (before a database is loaded).
    install: String,
    /// Why an edit was refused.
    pub(crate) notice: Option<(bool, String)>,
    /// The 3-D model of the selected row.
    pub(crate) preview: PreviewState,
    /// The icon panel's file field and its last result.
    pub(crate) icon: super::icon::IconState,
    /// The install's art, opened once per install folder for the icon panel.
    pub(crate) art: Option<(PathBuf, sf_render::Art)>,
    /// The Buildings & tech graph of the Factions rail editor (UX-12), over this document.
    tech: crate::faction::tech::TechState,
    /// Set by the step `family=all`; the shell switches the tab to Raw tables and clears it.
    all_tables_request: bool,
    /// The database load running off the UI thread (EDAUD-46).
    load_job: Option<crate::background::Job<DatabaseLoad>>,
    /// The install a load last started for: the autoload does not restart it every frame.
    load_tried: Option<PathBuf>,
    /// The open document's revision as the running load started (`None` when there was none):
    /// a result whose document moved meanwhile is refused (EDAUD-46 review).
    revision_before: Option<u64>,
}

/// A database load's result, read on the load's thread (EDAUD-46): the install folder the read
/// started for (the apply must use the folder of the documents, not the one typed since;
/// EDAUD-46 review), the table document for the raw editor and the catalogue, and the spell
/// view's own part.
pub struct DatabaseLoad {
    /// The install folder the read read.
    pub folder: PathBuf,
    /// The table document for the raw editor and the catalogue.
    pub doc: Result<TableDoc, String>,
    /// The spell view's part, when the tables read.
    pub spells: Option<SpellLoad>,
}

/// The spell view's part of a database load, read on the load's thread: its own document, the
/// book over it, and the effect library built over the thread's own art mount.
type SpellLoad = (
    TableDoc,
    crate::spells::data::SpellBook,
    Result<sf_render::effects::EffectLibrary, String>,
);

impl Default for DataState {
    fn default() -> Self {
        DataState::new()
    }
}

impl DataState {
    /// No database yet; the load form starts with `SPELLFORCE_INSTALL` when it is set.
    pub fn new() -> DataState {
        DataState {
            dbedit: DbEditState::new(),
            catalog: CatalogState::new(),
            spells: crate::spells::SpellEditState::new(),
            chip: Chip::of_kind(Kind::Buildings),
            selected: None,
            chosen: BTreeSet::new(),
            reveal: None,
            changed_only: false,
            compare: false,
            compare_all: false,
            bulk_field: None,
            bulk_text: String::new(),
            raw_jump: None,
            used_by: None,
            install: std::env::var("SPELLFORCE_INSTALL").unwrap_or_default(),
            notice: None,
            preview: PreviewState::default(),
            icon: super::icon::IconState::default(),
            art: None,
            tech: crate::faction::tech::TechState::default(),
            all_tables_request: false,
            load_job: None,
            load_tried: None,
            revision_before: None,
        }
    }

    /// Load `<install>/data/GameData.cff` into the table editor, the catalogue and the spell
    /// view. The reads run off the UI thread (EDAUD-46): the job reads the database once for
    /// the tables and once for the spell view, and builds the spell view's effect library on
    /// the thread over its own art mount; the catalogue and the art handles are applied when
    /// the read ends. The document's state as the load starts travels in the result, so an
    /// edit made while it read refuses it (EDAUD-46 review).
    pub fn load(&mut self, install: &Path) {
        self.install = install.display().to_string();
        self.dbedit.set_install(install);
        self.load_tried = Some(install.to_path_buf());
        let folder = install.to_path_buf();
        let revision_before = self.dbedit.doc.as_ref().map(TableDoc::revision);
        self.load_job = Some(crate::background::Job::start(
            "Loading the database",
            move |report| {
                report.step("reading GameData.cff");
                let doc = match TableDoc::load_install(&folder) {
                    Ok(doc) => doc,
                    Err(e) => {
                        return DatabaseLoad {
                            folder,
                            doc: Err(e),
                            spells: None,
                        }
                    }
                };
                report.step("reading the spell book and the effect library");
                let spells = TableDoc::load_install(&folder).ok().map(|spells_doc| {
                    let book = crate::spells::data::SpellBook::load(spells_doc.baseline());
                    // The library's read mount is the thread's own: it is dropped here, and the
                    // preview's art opens on the UI when the result is applied.
                    let library = match sf_render::Art::open(&folder, spells_doc.baseline()) {
                        Ok(art) => {
                            sf_render::effects::EffectLibrary::load(&|path: &str| art.read(path))
                        }
                        Err(e) => Err(e.to_string()),
                    };
                    (spells_doc, book, library)
                });
                DatabaseLoad {
                    folder,
                    doc: Ok(doc),
                    spells,
                }
            },
        ));
        self.revision_before = revision_before;
    }

    /// Apply the database load's result when its thread has ended (EDAUD-46): the document, the
    /// catalogue and the spell view are set from the reads. A thread that never started or died
    /// without a result (a panic included) clears the job and says so, and a result whose
    /// document was edited while it read is refused (EDAUD-46 review).
    pub fn follow_load(&mut self) {
        let Some(job) = self.load_job.as_mut() else {
            return;
        };
        match job.poll() {
            crate::background::Polled::Running => {}
            crate::background::Polled::Failed(failure) => {
                self.load_job = None;
                self.revision_before = None;
                self.notice = Some((
                    true,
                    format!("the database read failed: {}", failure.describe()),
                ));
            }
            crate::background::Polled::Done(loaded) => {
                self.load_job = None;
                if self.dbedit.doc.as_ref().map(TableDoc::revision) != self.revision_before {
                    self.revision_before = None;
                    self.notice = Some((
                        true,
                        "the database read is refused: the document was edited while it read; \
                         load again to take the folder's tables"
                            .to_string(),
                    ));
                } else {
                    self.revision_before = None;
                    self.apply_load(loaded);
                }
            }
        }
    }

    /// Wait for the load's thread and apply its result (EDAUD-46): the shell's scripted
    /// `database:` step uses this, so the run's next steps see the document. The same refusal
    /// guards it (EDAUD-46 review).
    pub fn follow_load_blocking(&mut self) {
        let Some(job) = self.load_job.take() else {
            return;
        };
        let revision_before = self.revision_before.take();
        if let Some(loaded) = job.finish() {
            if self.dbedit.doc.as_ref().map(TableDoc::revision) != revision_before {
                self.notice = Some((
                    true,
                    "the database read is refused: the document was edited while it read; \
                     load again to take the folder's tables"
                        .to_string(),
                ));
            } else {
                self.apply_load(loaded);
            }
        }
    }

    fn apply_load(&mut self, loaded: DatabaseLoad) {
        let DatabaseLoad {
            folder,
            doc,
            spells,
        } = loaded;
        match doc {
            Ok(doc) => {
                // The documents came from the folder the read started for, not the one the
                // form or the project names now (EDAUD-46 review).
                let install = folder;
                // The catalogue takes the same baseline (`use_install` replaces the
                // `load_database` + duplicate read `set_doc` did).
                self.set_doc(doc);
                // The project folder a tab named while the read ran is adopted now: its
                // tables could not be read into a document that did not exist yet (the
                // autoload starts on a tab's prepare), so the adopt was deferred to here.
                let mod_dir = self.dbedit.mod_dir().to_string();
                if !mod_dir.is_empty() {
                    self.dbedit.set_mod_dir(std::path::Path::new(&mod_dir));
                }
                if let Some(baseline) = self.dbedit.doc.as_ref().map(TableDoc::baseline) {
                    self.catalog.use_install(&install, baseline);
                }
                if let Some((spells_doc, book, library)) = spells {
                    // The art the spell view's preview keeps opens here: the UI owns it (its
                    // streaming state is no Send, and `open_art` applies the graphics state).
                    let art = crate::install::open_art(&install, spells_doc.baseline()).ok();
                    self.spells.apply_loaded(
                        &install,
                        spells_doc,
                        book,
                        library,
                        art.map(std::rc::Rc::new),
                    );
                }
                self.notice = None;
            }
            Err(e) => self.notice = Some((true, e)),
        }
    }

    /// The load the status bar names, with its progress (EDAUD-46).
    pub fn load_job(&self) -> Option<&crate::background::Job<DatabaseLoad>> {
        self.load_job.as_ref()
    }

    /// The load's status line (the shell's bar); the job's result type is private.
    pub fn load_job_line(&self) -> Option<String> {
        self.load_job.as_ref().map(crate::background::Job::line)
    }

    pub fn cancel_load(&mut self) {
        if let Some(job) = self.load_job.as_mut() {
            job.cancel();
        }
        self.load_job = None;
        self.revision_before = None;
    }

    /// The install an autoload already tried (or is reading): `load_database_if_needed` starts
    /// a read only for a different install, so a failed or running load is not restarted every
    /// frame (EDAUD-46).
    pub fn load_tried(&self) -> Option<&Path> {
        self.load_tried.as_deref()
    }

    /// Use an already loaded document (the catalogue is rebuilt from its baseline).
    pub fn set_doc(&mut self, doc: TableDoc) {
        self.dbedit.set_doc(doc);
        if let Some(doc) = self.dbedit.doc.as_ref() {
            self.catalog.load_database(doc.baseline());
        }
        self.selected = None;
        self.chosen.clear();
        self.used_by = None;
        self.notice = None;
        self.compare = false;
        self.bulk_field = None;
        self.tech.reset();
        let first = Kind::ALL
            .into_iter()
            .find(|kind| {
                self.dbedit
                    .doc
                    .as_ref()
                    .is_some_and(|doc| doc.has_table(kind.chunk()))
            })
            .unwrap_or(Kind::Buildings);
        self.chip = Chip::of_kind(first);
    }

    /// The mod folder an imported icon is written into, and the spell editor's overlay target.
    pub fn set_mod_dir(&mut self, dir: &Path) {
        self.dbedit.set_mod_dir(dir);
        self.spells.set_mod_dir(dir);
        self.tech.set_dir(Some(dir));
    }

    /// Write both table documents' changes into the project's `data/` files (one Save).
    pub fn save_tables(&mut self, dir: &Path) -> Result<usize, String> {
        let tables = self.dbedit.save_to_mod(dir)?;
        let spells = self.spells.save_to_mod(dir)?;
        Ok(tables + spells)
    }

    /// Whether a table or spell edit waits for Save.
    pub fn has_unsaved(&self) -> bool {
        self.dbedit.has_unsaved() || self.spells.has_unsaved()
    }

    /// EDAUD-29: the Find command focuses the data list's search field.
    pub fn request_find(&mut self) {
        self.catalog.request_find();
    }

    /// Whether the Data details state has a rename focus request (its scratch lives in dbedit).
    pub fn focus_rename(&mut self) {
        self.dbedit.focus_rename();
    }

    /// Whether the selected catalogue row has a name text the Rename command can focus.
    pub fn can_rename_selected(&self) -> bool {
        let (kind, Some(id)) = (self.kind(), self.selected) else {
            return false;
        };
        self.dbedit.doc.as_ref().is_some_and(|doc| {
            doc.value_of(kind.chunk(), i64::from(id), "StringID")
                .and_then(|value| value.as_u64())
                .is_some_and(|text_id| text_id != 0)
        })
    }

    /// The chip on show.
    pub fn chip(&self) -> Chip {
        Chip::ALL.get(self.chip).copied().unwrap_or(Chip::ALL[0])
    }

    /// The kind on show (the Heroes chip is the Units kind).
    pub fn kind(&self) -> Kind {
        self.chip().kind
    }

    /// Show one chip; a different kind's categories no longer apply, so the kind filters and the
    /// selection start clear. The search stays, because it is one search over every kind.
    pub fn show_chip(&mut self, index: usize) {
        let index = index.min(Chip::ALL.len() - 1);
        if index == self.chip {
            return;
        }
        self.chip = index;
        self.catalog.filter_mut().chosen.clear();
        self.selected = None;
        self.chosen.clear();
        self.bulk_field = None;
        self.compare = false;
        self.used_by = None;
        self.reveal = None;
    }

    /// Select a row of a kind, as a click in the list does (`Kind::Units`, 117).
    pub fn select(&mut self, kind: Kind, id: u16) -> Result<(), String> {
        let Some(doc) = self.dbedit.doc.as_ref() else {
            return Err("no database is loaded".to_string());
        };
        if !doc.row_exists(kind.chunk(), i64::from(id)) {
            return Err(format!("{} has no row {id}", kind.title()));
        }
        let chip = Chip::of_kind(kind);
        if chip != self.chip {
            self.show_chip(chip);
        }
        // A jump shows the row: a search, filter or the changed-only switch that would hide it is
        // cleared (the old list's rule).
        if let Some(entry) = self.catalog.catalog().entry(kind, id) {
            let hidden = !self.catalog.filter().matches(entry)
                || self.changed_only
                || self.chip().preset.is_some_and(|id| !entry.has_category(id));
            if hidden {
                let filter = self.catalog.filter_mut();
                filter.search.clear();
                filter.chosen.clear();
                filter.placed_only = false;
                self.changed_only = false;
            }
        }
        self.selected = Some(id);
        self.chosen.clear();
        self.chosen.insert(id);
        self.bulk_field = None;
        self.compare = false;
        self.used_by = None;
        self.reveal = Some((id, 4));
        self.catalog.select(kind, id);
        Ok(())
    }

    /// The rows a step or a jump selected (the primary is the last one).
    pub fn select_ids(&mut self, ids: &[u16]) -> Result<(), String> {
        let kind = self.kind();
        let Some(doc) = self.dbedit.doc.as_ref() else {
            return Err("no database is loaded".to_string());
        };
        let mut chosen = BTreeSet::new();
        for id in ids {
            if doc.row_exists(kind.chunk(), i64::from(*id)) {
                chosen.insert(*id);
            }
        }
        if chosen.is_empty() {
            return Err(format!("{} has none of those rows", kind.title()));
        }
        self.selected = ids.iter().rev().find(|id| chosen.contains(id)).copied();
        self.chosen = chosen;
        self.bulk_field = None;
        self.compare = false;
        self.used_by = None;
        if let Some(id) = self.selected {
            self.reveal = Some((id, 4));
            self.catalog.select(kind, id);
        }
        Ok(())
    }

    /// What the tab shows and which row it selected, for a step's report or a capture.
    pub fn selection(&self) -> (Kind, Option<u16>) {
        (self.kind(), self.selected)
    }

    /// The rows the bulk editor acts on, in id order.
    pub fn chosen_ids(&self) -> Vec<u16> {
        self.chosen.iter().copied().collect()
    }

    /// One click in the list: replace the selection, add or remove a row (Ctrl), or take the
    /// range from the previous pick to this row (Shift). `visible` is the list's order.
    pub(crate) fn pick(&mut self, id: u16, mode: PickMode, visible: &[u16]) {
        match mode {
            PickMode::Replace => {
                self.chosen.clear();
                self.chosen.insert(id);
                self.selected = Some(id);
            }
            PickMode::Toggle => {
                if !self.chosen.remove(&id) {
                    self.chosen.insert(id);
                }
                if self.chosen.contains(&id) {
                    self.selected = Some(id);
                } else if self.selected == Some(id) {
                    self.selected = self.chosen.iter().next_back().copied();
                }
            }
            PickMode::Range => {
                let anchor = self
                    .selected
                    .and_then(|anchor| visible.iter().position(|candidate| *candidate == anchor));
                let end = visible.iter().position(|candidate| *candidate == id);
                if let (Some(anchor), Some(end)) = (anchor, end) {
                    let (from, to) = if anchor <= end {
                        (anchor, end)
                    } else {
                        (end, anchor)
                    };
                    self.chosen = visible
                        .iter()
                        .skip(from)
                        .take(to.saturating_sub(from) + 1)
                        .copied()
                        .collect();
                    self.selected = Some(id);
                } else {
                    self.chosen.clear();
                    self.chosen.insert(id);
                    self.selected = Some(id);
                }
            }
        }
        if self.chosen.is_empty() {
            self.selected = None;
        }
        self.used_by = None;
        self.bulk_field = None;
    }

    /// The chip's filter answer for the "changed by me" count: how many rows of the whole kind
    /// carry an edit.
    pub(crate) fn changed_rows(&self, kind: Kind) -> usize {
        let Some(doc) = self.dbedit.doc.as_ref() else {
            return 0;
        };
        self.catalog
            .catalog()
            .entries(kind)
            .iter()
            .filter(|entry| doc.is_changed(kind.chunk(), i64::from(entry.id)))
            .count()
    }

    /// How many fields of the primary row carry an edit (the centre pane's "my changes" count).
    pub(crate) fn changed_fields_of_selection(&self) -> usize {
        let Some(id) = self.selected else {
            return 0;
        };
        let chunk = self.kind().chunk();
        self.dbedit
            .doc
            .as_ref()
            .and_then(|doc| doc.view_row(chunk, i64::from(id)))
            .map_or(0, |rows| rows.iter().filter(|field| field.changed).count())
    }

    /// The fields the bulk editor offers for the chip's kind: every editable field (the identity
    /// is shown, not set) but the raw byte fields, in the field map's order.
    pub(crate) fn bulk_fields(&self) -> Vec<&'static str> {
        let Some(doc) = self.dbedit.doc.as_ref() else {
            return Vec::new();
        };
        let chunk = self.kind().chunk();
        let identity = doc.identity(chunk);
        doc.fields(chunk)
            .iter()
            .filter(|field| {
                Some(field.name) != identity && !matches!(field.kind, FieldKind::Raw(_))
            })
            .map(|field| field.name)
            .collect()
    }

    /// The bulk editor starts on a plain number (a name or a reference is a dangerous default to
    /// set on a whole selection); the first editable field when the table has no number.
    pub(crate) fn default_bulk_field(&self) -> Option<&'static str> {
        let doc = self.dbedit.doc.as_ref()?;
        let chunk = self.kind().chunk();
        let fields: Vec<&sf_data::fields::Field> = doc
            .fields(chunk)
            .iter()
            .filter(|field| {
                Some(field.name) != doc.identity(chunk) && !matches!(field.kind, FieldKind::Raw(_))
            })
            .collect();
        fields
            .iter()
            .find(|field| {
                !matches!(field.kind, FieldKind::Str(_))
                    && doc.reference(chunk, field.name).is_none()
            })
            .or_else(|| fields.first())
            .map(|field| field.name)
    }

    /// Prefill the bulk value with the primary row's current value (a new field or selection).
    pub(crate) fn sync_bulk_value(&mut self) {
        let (Some(field), Some(id)) = (self.bulk_field, self.selected) else {
            return;
        };
        let chunk = self.kind().chunk();
        if let Some(value) = self
            .dbedit
            .doc
            .as_ref()
            .and_then(|doc| doc.value_of(chunk, i64::from(id), field))
        {
            self.bulk_text = bulk_text(&value);
        }
    }

    /// Set the bulk field on every selected row, in one undo step.
    pub(crate) fn bulk_apply(&mut self) -> Result<String, String> {
        let Some(field) = self.bulk_field else {
            return Err("choose a field to set".to_string());
        };
        let kind = self.kind();
        let chunk = kind.chunk();
        let chosen = self.chosen_ids();
        if chosen.is_empty() {
            return Err("no row is selected".to_string());
        }
        let Some(doc) = self.dbedit.doc.as_mut() else {
            return Err("no database is loaded".to_string());
        };
        let Some(spec) = doc.resolve(chunk, field) else {
            return Err(format!("{chunk} has no field {field}"));
        };
        let value = parse_bulk(spec.kind, &self.bulk_text)?;
        let keys: Vec<i64> = chosen.iter().map(|id| i64::from(*id)).collect();
        let done = doc
            .set_field_many(chunk, &keys, field, value.clone())
            .map_err(|e| e.to_string())?;
        self.dbedit.bump();
        self.used_by = None;
        Ok(format!(
            "Set {} to {} for {done} {}",
            super::display::name(chunk, field),
            bulk_text(&value),
            if done == 1 {
                kind.singular().to_string()
            } else {
                kind.title().to_lowercase()
            }
        ))
    }

    /// Put every selected row back to the game's values, in one undo step.
    pub(crate) fn bulk_reset(&mut self) -> Result<String, String> {
        let kind = self.kind();
        let keys: Vec<i64> = self.chosen_ids().iter().map(|id| i64::from(*id)).collect();
        if keys.is_empty() {
            return Err("no row is selected".to_string());
        }
        let Some(doc) = self.dbedit.doc.as_mut() else {
            return Err("no database is loaded".to_string());
        };
        let done = doc.reset_rows(kind.chunk(), &keys);
        if done > 0 {
            self.dbedit.bump();
            self.used_by = None;
        }
        Ok(format!(
            "Reset {done} {} to the game's values",
            if done == 1 {
                kind.singular().to_string()
            } else {
                kind.title().to_lowercase()
            }
        ))
    }

    /// The rows of other tables that name the primary row, from the cache or a fresh scan.
    pub(crate) fn used_by(&mut self) -> Vec<UsedByGroup> {
        let (Some(id), kind) = (self.selected, self.kind()) else {
            return Vec::new();
        };
        let chunk = kind.chunk();
        let Some(doc) = self.dbedit.doc.as_ref() else {
            return Vec::new();
        };
        let revision = doc.revision();
        if let Some((cached_chunk, cached_id, cached_revision, groups)) = &self.used_by {
            if *cached_chunk == chunk && *cached_id == id && *cached_revision == revision {
                return groups.clone();
            }
        }
        let groups = usedby::used_by(doc, chunk, i64::from(id));
        self.used_by = Some((chunk, id, revision, groups.clone()));
        groups
    }

    /// A Used-by link asked for a table the catalogue does not list (`take_raw_jump`).
    pub(crate) fn open_raw(&mut self, chunk: u16, key: i64) {
        self.raw_jump = Some((chunk, key));
    }

    /// Whether a Used-by link asked for the raw tables mode since the last call; the shell shows
    /// the table and clears the request.
    pub fn take_raw_jump(&mut self) -> Option<(u16, i64)> {
        self.raw_jump.take()
    }

    /// Feed the section a script step's vocabulary: `kind=units`, `row=117`, `select=117,118`,
    /// `chip=heroes`, `changed=1`, `compare=1`, `find=orc`, `set=CHUNK,KEY,FIELD,VALUE`, `dup=1`,
    /// `rename=Words`, `family=all` (Raw tables) and `preset=units`; the catalogue's own steps
    /// (`search=`, `category=`, `placed=`) are forwarded.
    pub fn apply_step(&mut self, text: &str) -> Result<(), String> {
        let (verb, rest) = text.split_once('=').unwrap_or((text, ""));
        let value = rest.trim();
        match verb.trim().to_ascii_lowercase().as_str() {
            // `family=all`: the Data tab's raw tables mode. The family is the shell's state, so
            // the shell takes this request with [`DataState::take_all_tables_request`].
            "family" if value.eq_ignore_ascii_case("all") || value.eq_ignore_ascii_case("raw") => {
                self.all_tables_request = true;
                Ok(())
            }
            "raw" => {
                self.all_tables_request = matches!(
                    value.to_ascii_lowercase().as_str(),
                    "" | "1" | "on" | "true"
                );
                Ok(())
            }
            // `rawrow=CHUNK,KEY`: show one raw table row (the modder's mode, a capture's state).
            "rawrow" => {
                let (chunk, key) = value
                    .split_once(',')
                    .ok_or_else(|| "data:rawrow needs CHUNK,KEY".to_string())?;
                let chunk: u16 = chunk
                    .trim()
                    .parse()
                    .map_err(|_| "data:rawrow: bad chunk".to_string())?;
                let key: i64 = key
                    .trim()
                    .parse()
                    .map_err(|_| "data:rawrow: bad key".to_string())?;
                if !self.dbedit.go_to_row(chunk, key) {
                    return Err(format!("data:rawrow: no row {key} in table {chunk}"));
                }
                self.all_tables_request = true;
                Ok(())
            }
            "kind" | "category_kind" => {
                let kind =
                    Kind::from_key(value).ok_or_else(|| format!("no such category: '{value}'"))?;
                self.show_chip(Chip::of_kind(kind));
                self.selected = None;
                self.chosen.clear();
                Ok(())
            }
            "chip" => {
                let index = Chip::ALL
                    .iter()
                    .position(|chip| chip.title.eq_ignore_ascii_case(value))
                    .ok_or_else(|| format!("no such chip: '{value}'"))?;
                self.show_chip(index);
                Ok(())
            }
            "row" => {
                let id: u16 = value
                    .parse()
                    .map_err(|_| format!("data:row needs a whole-number id: '{value}'"))?;
                self.select(self.kind(), id)
            }
            "select" => {
                let ids: Vec<u16> = value
                    .split(',')
                    .map(str::trim)
                    .filter(|part| !part.is_empty())
                    .map(|part| {
                        part.parse::<u16>()
                            .map_err(|_| format!("data:select needs row ids: '{part}'"))
                    })
                    .collect::<Result<_, _>>()?;
                self.select_ids(&ids)
            }
            "changed" => {
                self.changed_only = !matches!(
                    value.to_ascii_lowercase().as_str(),
                    "0" | "off" | "false" | "no"
                );
                Ok(())
            }
            // `bulk=FIELD,VALUE`: set one field on every selected row (the Set-for-all path).
            "bulk" => {
                let (field, new) = value
                    .split_once(',')
                    .ok_or_else(|| "data:bulk needs FIELD,VALUE".to_string())?;
                let field = field.trim();
                let chunk = self.kind().chunk();
                let resolved = self
                    .dbedit
                    .doc
                    .as_ref()
                    .and_then(|doc| doc.resolve(chunk, field))
                    .map(|spec| spec.name)
                    .ok_or_else(|| format!("table {chunk} has no field {field}"))?;
                self.bulk_field = Some(resolved);
                self.bulk_text = new.trim().to_string();
                let message = self.bulk_apply()?;
                self.notice = Some((false, message));
                Ok(())
            }
            "compare" => {
                self.compare = !matches!(
                    value.to_ascii_lowercase().as_str(),
                    "0" | "off" | "false" | "no"
                );
                Ok(())
            }
            "compare_all" => {
                self.compare_all = !matches!(
                    value.to_ascii_lowercase().as_str(),
                    "0" | "off" | "false" | "no"
                );
                Ok(())
            }
            // `preset=buildings`: the raw table editor's preset, shown as the Raw tables mode.
            "preset" => {
                self.all_tables_request = true;
                self.dbedit.select_preset(value);
                Ok(())
            }
            "newrace" => {
                // Old script alias; both former UI commands now use the one wizard.
                let source: u8 = value
                    .parse()
                    .map_err(|_| format!("data:newrace needs a race id: '{value}'"))?;
                self.dbedit.script_new_race(source).map(|_| ())
            }
            "newfaction" => {
                let (template, name) = parse_new_faction(value)?;
                self.dbedit.script_new_faction(template, &name).map(|_| ())
            }
            // Comfort steps (round 70): `advanced=on`, `find=orc` (the one search),
            // `set=CHUNK,KEY,FIELD,VALUE`, `dup=1` and `rename=Words`.
            "advanced" => {
                self.dbedit.details.advanced = value.eq_ignore_ascii_case("on");
                Ok(())
            }
            "find" => {
                self.catalog.filter_mut().search = value.to_string();
                Ok(())
            }
            "set" => {
                let parts: Vec<&str> = value.splitn(4, ',').map(str::trim).collect();
                let [chunk, key, field, new] = parts[..] else {
                    return Err("data:set needs CHUNK,KEY,FIELD,VALUE".to_string());
                };
                let chunk: u16 = chunk
                    .parse()
                    .map_err(|_| "data:set: bad chunk".to_string())?;
                let key: i64 = key.parse().map_err(|_| "data:set: bad key".to_string())?;
                let new = new.parse::<i64>().map_or_else(
                    |_| {
                        new.parse::<f64>()
                            .map_or_else(|_| serde_json::Value::from(new), serde_json::Value::from)
                    },
                    serde_json::Value::from,
                );
                let doc = self.dbedit.doc.as_mut().ok_or("no database is loaded")?;
                doc.set_field(chunk, key, field, new)
                    .map_err(|e| e.to_string())?;
                // The row the author is on is the one that counts as edited.
                match self.selected {
                    Some(id) => self.dbedit.recent.touch(self.kind().chunk(), i64::from(id)),
                    None => self.dbedit.recent.touch(chunk, key),
                }
                self.dbedit.bump();
                self.used_by = None;
                Ok(())
            }
            "dup" => {
                let (kind, Some(id)) = (self.kind(), self.selected) else {
                    return Err("data:dup needs a selected row".to_string());
                };
                let doc = self.dbedit.doc.as_mut().ok_or("no database is loaded")?;
                let new = doc
                    .duplicate_row(kind.chunk(), i64::from(id))
                    .map_err(|e| e.to_string())?;
                self.dbedit.recent.touch(kind.chunk(), new);
                self.dbedit.bump();
                self.select(kind, u16::try_from(new).map_err(|e| e.to_string())?)
            }
            // `delete` (or `delete=CHUNK,KEY`): delete a row the mod added, with its child rows
            // and its new name text - the details header's Delete row.
            "delete" => {
                let (chunk, key) = match value.is_empty() {
                    true => {
                        let id = self.selected.ok_or("data:delete needs a selected row")?;
                        (self.kind().chunk(), i64::from(id))
                    }
                    false => parse_row_ref(value, "data:delete")?,
                };
                let doc = self.dbedit.doc.as_mut().ok_or("no database is loaded")?;
                if !doc.delete_added_row(chunk, key) {
                    return Err(format!(
                        "data:delete: row {key} of table {chunk} is not a row the mod added"
                    ));
                }
                self.dbedit.bump();
                self.used_by = None;
                Ok(())
            }
            // `reset` (or `reset=CHUNK,KEY`): put a row back to the game's values - the details
            // header's Reset everything.
            "reset" => {
                let (chunk, key) = match value.is_empty() {
                    true => {
                        let id = self.selected.ok_or("data:reset needs a selected row")?;
                        (self.kind().chunk(), i64::from(id))
                    }
                    false => parse_row_ref(value, "data:reset")?,
                };
                let doc = self.dbedit.doc.as_mut().ok_or("no database is loaded")?;
                doc.reset_row(chunk, key);
                self.dbedit.bump();
                self.used_by = None;
                Ok(())
            }
            "rename" => {
                let (kind, Some(id)) = (self.kind(), self.selected) else {
                    return Err("data:rename needs a selected row".to_string());
                };
                let doc = self.dbedit.doc.as_mut().ok_or("no database is loaded")?;
                let text_id = doc
                    .value_of(kind.chunk(), i64::from(id), "StringID")
                    .and_then(|v| v.as_u64())
                    .and_then(|n| u16::try_from(n).ok())
                    .ok_or("the row has no name text")?;
                doc.set_text(text_id, value).map_err(|e| e.to_string())?;
                self.dbedit.recent.touch(kind.chunk(), i64::from(id));
                self.dbedit.bump();
                Ok(())
            }
            // The removed views say where they live now (UX-14).
            "factions" | "view" => Err(
                "the Factions view is the Factions rail item's faction editor; the catalogue \
                 lists the races through their buildings and units"
                    .to_string(),
            ),
            "race" => Err(
                "races are not catalogue rows; open the Factions rail item and its Overview tab"
                    .to_string(),
            ),
            "tech" | "tree" => Err(
                "the build tree is the Factions editor's Buildings tab, not a Data view"
                    .to_string(),
            ),
            // The catalogue's vocabulary: `search=orc`, `category=race:human`, `placed=1`.
            _ => self.catalog.apply_step(text),
        }
    }

    /// Whether a `family=all` step asked for the raw tables mode since the last call; the shell
    /// switches the Data tab and this clears the request.
    pub fn take_all_tables_request(&mut self) -> bool {
        std::mem::take(&mut self.all_tables_request)
    }

    /// The Buildings & tech graph's state. The Factions rail editor and this state share it, so
    /// the camera and the project's layout file are one.
    pub fn tech_mut(&mut self) -> &mut crate::faction::tech::TechState {
        &mut self.tech
    }

    /// The rich spell editor the Spells chip shows. It stays a separate editor with its own load
    /// and step vocabulary, not a row of this table editor.
    pub fn spells_mut(&mut self) -> &mut crate::spells::SpellEditState {
        &mut self.spells
    }

    /// The rich spell editor, read-only (a scripted probe reports whether it loaded).
    pub fn spells(&self) -> &crate::spells::SpellEditState {
        &self.spells
    }

    /// Take the row a details action asked to show (the Data tab selects it next frame).
    pub fn take_jump(&mut self) -> Option<(Kind, i64)> {
        self.dbedit.details().take_jump()
    }

    /// The install's art, opened once per install folder (the shipped icon quads are read from
    /// it). `None` before a database is loaded or when the install's packs do not open.
    pub(crate) fn art(&mut self) -> Option<&sf_render::Art> {
        let install = PathBuf::from(self.dbedit.install());
        if install.as_os_str().is_empty() {
            return None;
        }
        let stale = self.art.as_ref().is_none_or(|(at, _)| *at != install);
        if stale {
            let doc = self.dbedit.doc.as_ref()?;
            match crate::install::open_art(&install, doc.baseline()) {
                Ok(art) => self.art = Some((install, art)),
                Err(e) => {
                    self.notice = Some((
                        true,
                        format!(
                            "the install's art does not open ({}): {e}",
                            install.display()
                        ),
                    ));
                    return None;
                }
            }
        }
        self.art.as_ref().map(|(_, art)| art)
    }
}

/// How a click in the catalogue list changes the selection.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PickMode {
    /// A plain click: this row alone.
    Replace,
    /// Ctrl+click: add or remove this row.
    Toggle,
    /// Shift+click: every row from the previous pick to this one.
    Range,
}

/// A bulk editor value as an ordinary value of the field's kind.
fn parse_bulk(kind: FieldKind, text: &str) -> Result<Value, String> {
    let text = text.trim();
    match kind {
        FieldKind::Str(_) | FieldKind::Raw(_) => Ok(Value::String(text.to_string())),
        FieldKind::F32 => text
            .parse::<f64>()
            .map(Value::from)
            .map_err(|_| format!("'{text}' is not a number")),
        _ => text
            .parse::<i64>()
            .map(Value::from)
            .map_err(|_| format!("'{text}' is not a whole number")),
    }
}

/// The bulk editor's text for a value (the catalogue imports its own small copy so the field
/// editor's raw formatting does not decide what a person may type).
fn bulk_text(value: &Value) -> String {
    match value {
        Value::Null => String::new(),
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// Draw the Game data tab. Returns whether an edit was made.
pub fn data_tab(ui: &mut egui::Ui, state: &mut DataState, placed: Option<&PlacedSet>) -> bool {
    state.follow_load();
    if state.dbedit.doc.is_none() {
        load_form(ui, state);
        return false;
    }
    let edited = super::catalogue::show(ui, state, placed);
    if let Some((kind, id)) = state.take_jump() {
        let _ = u16::try_from(id).map(|id| state.select(kind, id));
    }
    resolve_icons(&ui.ctx().clone(), state);
    edited
}

/// `CHUNK,KEY` of a data step that names one row (`data:delete=2024,117`).
fn parse_row_ref(value: &str, step: &str) -> Result<(u16, i64), String> {
    let (chunk, key) = value
        .split_once(',')
        .ok_or_else(|| format!("{step} needs CHUNK,KEY"))?;
    let chunk: u16 = chunk
        .trim()
        .parse()
        .map_err(|_| format!("{step}: bad chunk"))?;
    let key: i64 = key.trim().parse().map_err(|_| format!("{step}: bad key"))?;
    Ok((chunk, key))
}

/// `data:newfaction=blank[:NAME]` or `data:newfaction=SOURCE[:NAME]`.
fn parse_new_faction(value: &str) -> Result<(crate::faction::FactionTemplate, String), String> {
    let value = value.trim();
    let (kind, name) = value
        .split_once(':')
        .map_or((value, ""), |(kind, name)| (kind, name));
    if kind.eq_ignore_ascii_case("blank") {
        return Ok((
            crate::faction::FactionTemplate::Blank,
            if name.trim().is_empty() {
                "New faction".to_string()
            } else {
                name.trim().to_string()
            },
        ));
    }
    let source: u8 = kind
        .parse()
        .map_err(|_| format!("data:newfaction needs 'blank' or a race id: '{value}'"))?;
    Ok((
        crate::faction::FactionTemplate::Copy(source),
        if name.trim().is_empty() {
            format!("Race {source} (copy)")
        } else {
            name.trim().to_string()
        },
    ))
}

/// Resolve the icons the details and its pickers asked for this frame from the catalogue (the
/// game's own pictures); a row without one is remembered as having none. A picture still being
/// decoded is asked for again next frame.
fn resolve_icons(ctx: &egui::Context, state: &mut DataState) {
    let wanted = state.dbedit.details.take_wanted();
    let mut pending = false;
    for (n, (chunk, key)) in wanted.into_iter().enumerate() {
        if n >= 48 {
            state.dbedit.details.want_again(chunk, key);
            pending = true;
            continue;
        }
        let kind = Kind::ALL.into_iter().find(|k| k.chunk() == chunk);
        let spec = kind.and_then(|kind| {
            let id = u16::try_from(key).ok()?;
            state
                .catalog
                .catalog()
                .entry(kind, id)
                .map(|entry| entry.icon.clone())
        });
        match spec.filter(|spec| !spec.is_empty()) {
            None => state.dbedit.details.set_row_icon(chunk, key, None),
            Some(spec) => match state.catalog.texture_for(ctx, &spec) {
                Some(texture) => state.dbedit.details.set_row_icon(chunk, key, Some(texture)),
                None => {
                    state.dbedit.details.want_again(chunk, key);
                    pending = true;
                }
            },
        }
    }
    if pending {
        ctx.request_repaint();
    }
}

/// The form shown until a database is loaded.
fn load_form(ui: &mut egui::Ui, state: &mut DataState) {
    ui.label(
        "Load the game's database (GameData.cff) to browse its units, heroes, buildings, objects, \
         items and spells.",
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
        let reading = state.load_job().map(|job| job.line());
        if let Some(line) = reading {
            // The read is running off the UI thread (EDAUD-46): the form names it and offers
            // the Cancel that abandons the result.
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new(format!("{line} — reading…")).small());
                if ui.button("Cancel").clicked() {
                    state.cancel_load();
                }
            });
        } else if ui
            .add_enabled(!state.install.trim().is_empty(), egui::Button::new("Load"))
            .on_disabled_hover_text("Choose the game folder in Settings first")
            .clicked()
        {
            let install = PathBuf::from(state.install.trim());
            state.load(&install);
        }
    });
    if let Some((_, text)) = &state.notice {
        ui.colored_label(crate::ui::style::EMBER_FORGE.error, text.as_str());
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::dbedit::model::testutil::cff;
    use sf_data::Database;

    fn record(chunk: u16, values: &[(&str, i64)]) -> Vec<u8> {
        let spec = sf_data::fields::spec(chunk).unwrap();
        let mut row = vec![0u8; usize::from(spec.record_size)];
        let mut at = 0usize;
        for field in spec.fields {
            if let Some((_, value)) = values.iter().find(|(n, _)| *n == field.name) {
                match field.kind.size() {
                    1 => row[at] = *value as u8,
                    2 => row[at..at + 2].copy_from_slice(&(*value as u16).to_le_bytes()),
                    4 => row[at..at + 4].copy_from_slice(&(*value as u32).to_le_bytes()),
                    _ => {}
                }
            }
            at += field.kind.size();
        }
        row
    }

    /// A small database: two units (7, 8) named by text 100/101, one building (5) and one
    /// unit-spell row for unit 7.
    fn doc() -> TableDoc {
        let texts = {
            let mut warden = vec![0u8; 566];
            warden[0..2].copy_from_slice(&100u16.to_le_bytes());
            warden[2] = 1;
            warden[54..61].copy_from_slice(b"Warden\0");
            let mut scout = vec![0u8; 566];
            scout[0..2].copy_from_slice(&101u16.to_le_bytes());
            scout[2] = 1;
            scout[54..60].copy_from_slice(b"Scout\0");
            [warden, scout].concat()
        };
        let units = [
            record(2024, &[("UnitID", 7), ("StringID", 100), ("XP", 5)]),
            record(2024, &[("UnitID", 8), ("StringID", 101), ("XP", 9)]),
        ]
        .concat();
        let buildings = record(2029, &[("BuildingID", 5), ("RaceID", 1), ("StringID", 100)]);
        let spells = record(2026, &[("UnitID", 7), ("SpellID", 30)]);
        let db = Database::parse(&cff(&[
            (2016, 1, texts),
            (2024, 1, units),
            (2029, 1, buildings),
            (2026, 1, spells),
        ]))
        .unwrap();
        TableDoc::new(db)
    }

    fn state() -> DataState {
        let mut state = DataState::new();
        state.set_doc(doc());
        state
    }

    /// EDAUD-46 review: a database read whose thread dies without a result (a panic included)
    /// is never mistaken for one still running — the job is cleared and the section says why.
    #[test]
    fn a_panicking_database_read_clears_its_job_and_says_so() {
        let mut state = DataState::new();
        state.load_job = Some(crate::background::Job::start(
            "Loading the database",
            |_: &_| -> DatabaseLoad {
                panic!("the database read blew up");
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
        let (_, text) = state.notice.as_ref().expect("the section says why");
        assert!(text.contains("the database read failed"), "{text}");
        assert!(text.contains("panic"), "{text}");
    }

    /// EDAUD-46 review: an edit made while the database read ran refuses the read's result —
    /// applying would replace the edited document.
    #[test]
    fn a_database_read_is_refused_when_the_document_was_edited_while_it_read() {
        let mut state = state();
        state.load_job = Some(crate::background::Job::start(
            "Loading the database",
            move |_: &_| DatabaseLoad {
                folder: std::path::PathBuf::from("Z:/elsewhere"),
                doc: Ok(doc()),
                spells: None,
            },
        ));
        // The revision the read started from is not the document's any more: an edit moved it.
        state.revision_before = Some(u64::MAX);
        for _ in 0..500 {
            state.follow_load();
            if state.load_job().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(state.load_job().is_none(), "the result was taken");
        let (_, text) = state.notice.as_ref().expect("the section says why");
        assert!(text.contains("refused"), "{text}");
        assert!(
            state.dbedit.doc.is_some(),
            "the edited document was not replaced"
        );
    }

    /// EDAUD-46 review: the applied documents come from the folder the read started for, not
    /// the one the form names at apply time — the catalogue is built over the carried folder.
    #[test]
    fn a_database_read_applies_the_folder_it_started_for() {
        let mut state = state();
        let revision = state.dbedit.doc.as_ref().map(TableDoc::revision);
        state.load_job = Some(crate::background::Job::start(
            "Loading the database",
            move |_: &_| DatabaseLoad {
                folder: std::path::PathBuf::from("Z:/elsewhere"),
                doc: Ok(doc()),
                spells: None,
            },
        ));
        state.revision_before = revision;
        // The form names another folder by now; the apply still takes the carried one.
        state.install = "Z:/typed-since".to_string();
        for _ in 0..500 {
            state.follow_load();
            if state.load_job().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(state.dbedit.doc.is_some(), "a quiet section takes the read");
        assert_eq!(
            state.catalog.install(),
            Some(std::path::Path::new("Z:/elsewhere")),
            "the catalogue is built over the carried folder; notice {:?}",
            state.notice
        );
    }

    /// The chips are the five kinds with Heroes as the narrowed Units chip.
    #[test]
    fn the_chips_are_the_five_kinds_and_heroes() {
        let titles: Vec<&str> = Chip::ALL.iter().map(|chip| chip.title).collect();
        assert_eq!(
            titles,
            ["Units", "Heroes", "Buildings", "Items", "Objects", "Spells"]
        );
        assert_eq!(Chip::ALL.len(), 6);
        assert_eq!(Chip::ALL[1].kind, Kind::Units);
        assert_eq!(Chip::ALL[1].preset, Some("role:hero"));
        assert_eq!(Chip::of_kind(Kind::Units), 0, "the plain chip, not Heroes");
        assert_eq!(Chip::of_kind(Kind::Spells), 5);
    }

    /// The step vocabulary selects a kind, a row and a multi-selection; the removed views say
    /// where they live.
    #[test]
    fn the_step_vocabulary_selects_kinds_rows_and_a_selection() {
        let mut state = state();
        state.apply_step("kind=units").unwrap();
        assert_eq!(state.selection(), (Kind::Units, None));
        state.apply_step("row=7").unwrap();
        assert_eq!(state.selection(), (Kind::Units, Some(7)));
        assert_eq!(state.chosen_ids(), vec![7]);
        state.apply_step("select=7,8").unwrap();
        assert_eq!(state.chosen_ids(), vec![7, 8]);
        assert_eq!(state.selected, Some(8), "the last one is the primary row");
        state.apply_step("changed=1").unwrap();
        assert!(state.changed_only);
        state.apply_step("changed=off").unwrap();
        assert!(!state.changed_only);
        state.apply_step("compare=1").unwrap();
        assert!(state.compare);
        state.apply_step("chip=heroes").unwrap();
        assert_eq!(state.chip, 1);
        assert!(state.apply_step("chip=nonsense").is_err());
        assert!(state.apply_step("kind=nothing").is_err());
        assert!(state.apply_step("select=99").is_err());
        // The Factions view and the Build trees family are the rail editor's now.
        for step in ["factions", "view=factions", "race=1", "tech=3", "tree=on"] {
            let error = state.apply_step(step).expect_err(step);
            assert!(
                error.contains("Factions") || error.contains("build tree"),
                "{step}: {error}"
            );
        }
    }

    /// "Set for all" gives every selected row the same value in one undo step.
    #[test]
    fn a_bulk_edit_sets_the_same_value_on_the_selection() {
        let mut state = state();
        state.apply_step("kind=units").unwrap();
        state.apply_step("select=7,8").unwrap();
        state.bulk_field = Some("XP");
        state.bulk_text = "42".to_string();
        let message = state.bulk_apply().unwrap();
        assert!(message.contains("2 units"), "{message}");
        let doc = state.dbedit.doc.as_mut().unwrap();
        assert_eq!(doc.value_of(2024, 7, "XP"), Some(Value::from(42)));
        assert_eq!(doc.value_of(2024, 8, "XP"), Some(Value::from(42)));
        assert_eq!(doc.take_steps().len(), 1, "one edit, one History step");
        // A field the kind does not have is refused.
        state.bulk_field = Some("NoSuchField");
        assert!(state.bulk_apply().is_err());
        // Reset puts both back in one step.
        let message = state.bulk_reset().unwrap();
        assert!(message.contains("2 units"), "{message}");
        let doc = state.dbedit.doc.as_ref().unwrap();
        assert_eq!(doc.value_of(2024, 7, "XP"), Some(Value::from(5)));
        assert_eq!(doc.value_of(2024, 8, "XP"), Some(Value::from(9)));
    }

    /// The bulk value follows the primary row's value when a field is chosen, and the default
    /// field is a plain number (never the name or a reference).
    #[test]
    fn the_bulk_value_starts_at_the_primary_rows_value() {
        let mut state = state();
        state.apply_step("kind=units").unwrap();
        state.apply_step("row=8").unwrap();
        assert_eq!(state.default_bulk_field(), Some("XP"));
        state.bulk_field = Some("XP");
        state.sync_bulk_value();
        assert_eq!(state.bulk_text, "9");
        // The parse follows the field's kind.
        assert!(parse_bulk(super::FieldKind::U32, "twelve").is_err());
        assert_eq!(
            parse_bulk(super::FieldKind::U32, "12").unwrap(),
            Value::from(12)
        );
        assert_eq!(
            parse_bulk(super::FieldKind::Str(10), "Orc").unwrap(),
            Value::from("Orc")
        );
    }

    /// Used by finds the rows of other tables that name the selected one, and caches the answer
    /// until the document changes.
    #[test]
    fn used_by_finds_the_rows_that_name_the_selection() {
        let mut state = state();
        state.apply_step("kind=units").unwrap();
        state.apply_step("row=7").unwrap();
        let groups = state.used_by();
        assert_eq!(groups.len(), 1, "{groups:?}");
        assert_eq!(groups[0].chunk, 2026);
        assert_eq!(groups[0].hits.len(), 1);
        // An edit bumps the revision and the scan runs again.
        let doc = state.dbedit.doc.as_mut().unwrap();
        doc.set_field(2024, 7, "XP", Value::from(6)).unwrap();
        state.dbedit.bump();
        let groups = state.used_by();
        assert_eq!(groups[0].hits.len(), 1);
    }

    /// The changed-row count and the filter see the document's edits.
    #[test]
    fn the_changed_count_reads_the_edits() {
        let mut state = state();
        assert_eq!(state.changed_rows(Kind::Units), 0);
        let doc = state.dbedit.doc.as_mut().unwrap();
        doc.set_field(2024, 8, "XP", Value::from(10)).unwrap();
        assert_eq!(state.changed_rows(Kind::Units), 1);
        assert_eq!(state.changed_rows(Kind::Buildings), 0);
    }

    /// The tab draws headless in every chip without editing anything.
    #[test]
    fn the_tab_draws_headless_in_every_chip() {
        let mut state = state();
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1400.0, 800.0),
            )),
            ..Default::default()
        };
        for chip in 0..Chip::ALL.len() {
            state.show_chip(chip);
            if state.kind() == Kind::Units {
                let _ = state.select_ids(&[7]);
            }
            for _ in 0..2 {
                let mut output = ctx.run_ui(input.clone(), |ui| {
                    let edited = data_tab(ui, &mut state, None);
                    assert!(!edited, "chip {chip} edited while drawing");
                });
                output.textures_delta.clear();
                assert!(!output.shapes.is_empty(), "chip {chip} draws");
            }
        }
    }

    /// The Spells chip draws the rich spell editor (its own load form without an install).
    #[test]
    fn the_spells_chip_is_the_spell_editor() {
        let mut state = state();
        state.apply_step("kind=spells").unwrap();
        assert_eq!(state.kind(), Kind::Spells);
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1000.0, 700.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let edited = data_tab(ui, &mut state, None);
            assert!(!edited);
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty());
    }
}

#[cfg(test)]
mod all_tables_steps {
    use super::*;

    #[test]
    fn the_all_tables_steps_set_their_requests_once() {
        let mut data = DataState::new();
        assert!(!data.take_all_tables_request());
        assert!(data.apply_step("family=all").is_ok());
        assert!(data.take_all_tables_request());
        assert!(!data.take_all_tables_request(), "the request is taken once");
        assert!(data.apply_step("family=other").is_err());
        assert!(data.apply_step("raw=1").is_ok());
        assert!(data.take_all_tables_request());
    }
}
