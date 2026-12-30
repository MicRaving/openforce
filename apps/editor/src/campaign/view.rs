// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign editor's panel: the chain, a map's quests and dialogs, and the text editor.
//!
//! The wiring the shell needs is one call — `campaign::show(ui, &mut CampaignEditState)` — and
//! [`CampaignEditState::new`]. A project names its mod folder, so the shell also calls
//! [`CampaignEditState::set_mod_dir`] when the Campaign section is entered, exactly as the table
//! editor's `set_mod_dir` is called (`app.rs`, `prepare_section`). The install field starts from
//! `SPELLFORCE_INSTALL`, like the table editor's.
//!
//! The panel is state plus `egui` drawing: it never runs a script and never writes except through
//! the explicit "write to the mod" buttons, which go through [`crate::campaign::edit`]. The
//! drawing reads an owned [`Detail`] prepared from the state, so no borrow of the data lives
//! across a button that changes it.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use crate::campaign::chain::Chain;
use crate::campaign::data::{CampaignData, QuestDef, DEFAULT_LANGUAGE};
use crate::campaign::dialog::{self, DialogEdit, NewHandler, NewLine};
use crate::campaign::edit::{
    write_new_texts, write_quest_edits, ChainAdd, ChainStart, NewText, QuestRemoval, QuestRow,
    TextEdit,
};
use crate::campaign::link;
use crate::campaign::scripts::{scan_platform, DialogHandler, HandlerKind, LineKind, MapScripts};
use crate::ui::icons::Icon;
use crate::ui::widgets::{self, BadgeTone, ComboWidth, ListRow, PaneSide};
use crate::ui::{history, style};

/// The one campaign editor's four views (UX-18). The old tab's three page names are aliases
/// ([`View::from_page`]): Maps and dialogs → [`View::Maps`], Quest editor → [`View::Quests`],
/// Map progression → [`View::Maps`] (where the map flow lives), plus the new Dialogs and Texts
/// views that used to be folds of the first page.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum View {
    /// The campaign's maps: the chain list and its flow (the old "Map progression" page).
    #[default]
    Maps,
    /// One map's quest book: list, form, flow and findings (the old "Quest editor" page).
    Quests,
    /// One map's NPCs and their dialog trees.
    Dialogs,
    /// The text table: ids, translations, the text draft and a new row.
    Texts,
}

impl View {
    /// Every view, left to right in the list pane's segment row.
    pub const ALL: [View; 4] = [View::Maps, View::Quests, View::Dialogs, View::Texts];

    /// The word in the segment row.
    pub fn label(self) -> &'static str {
        match self {
            View::Maps => "Maps",
            View::Quests => "Quests",
            View::Dialogs => "Dialogs",
            View::Texts => "Texts",
        }
    }

    /// The heading over the centre pane; the old page names stay in the hover text.
    pub fn title(self) -> &'static str {
        match self {
            View::Maps => "Map flow",
            View::Quests => "Quest editor",
            View::Dialogs => "Dialogs",
            View::Texts => "Texts",
        }
    }

    /// The old Campaign tab's page names, still accepted by `quests:page=` and the guide.
    pub fn from_page(name: &str) -> Option<View> {
        match name
            .trim()
            .replace(['_', '-'], " ")
            .to_ascii_lowercase()
            .as_str()
        {
            "browse" | "maps" | "maps and dialogs" | "progression" | "map progression" | "flow" => {
                Some(View::Maps)
            }
            "quests" | "quest editor" => Some(View::Quests),
            "dialogs" | "dialog" => Some(View::Dialogs),
            "texts" | "text" => Some(View::Texts),
            _ => None,
        }
    }

    /// The old page this view carries, for the guide and the report.
    pub fn old_pages(self) -> &'static str {
        match self {
            View::Maps => "Maps and dialogs, Map progression",
            View::Quests => "Quest editor",
            View::Dialogs => "Maps and dialogs (the dialog tree)",
            View::Texts => "Maps and dialogs (the text browser)",
        }
    }
}

/// The Maps view's inspector has four short sections, one shown at a time, so each form and its
/// buttons fit the pane at 1280 x 800 instead of running below the fold.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ChainSection {
    #[default]
    Doors,
    AddMap,
    LinkUnit,
    NewScript,
}

impl ChainSection {
    pub const ALL: [ChainSection; 4] = [
        ChainSection::Doors,
        ChainSection::AddMap,
        ChainSection::LinkUnit,
        ChainSection::NewScript,
    ];

    pub fn label(self) -> &'static str {
        match self {
            ChainSection::Doors => "Doors",
            ChainSection::AddMap => "Add map",
            ChainSection::LinkUnit => "Link unit",
            ChainSection::NewScript => "NPC script",
        }
    }

    /// The `quests:chain=` word.
    pub fn from_word(word: &str) -> Option<ChainSection> {
        match word.trim() {
            "doors" => Some(ChainSection::Doors),
            "add" => Some(ChainSection::AddMap),
            "link" => Some(ChainSection::LinkUnit),
            "script" => Some(ChainSection::NewScript),
            _ => None,
        }
    }
}

/// Where a picked map cell goes (EDAUD-23).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PickTarget {
    /// The Add map form's portal cell, on the from-map.
    AddPortalCell,
    /// A quest objective's Reach place: the quest id and the objective's index.
    QuestReach(u32, usize),
}

/// The campaign section's state.
pub struct CampaignEditState {
    /// The Maps view inspector's section.
    chain_section: ChainSection,
    /// Where a picked map cell goes (EDAUD-23): the add-map form's portal cell, or a quest
    /// objective's Reach place. `None` while no pick is being taken.
    pending_pick: Option<PickTarget>,
    /// The install folder typed into the load form.
    install: String,
    /// The project's mod folder the edits are written into.
    mod_dir: String,
    data: Option<CampaignData>,
    chains: Vec<Chain>,
    campaign: usize,
    /// The map the chain panel has selected.
    map: Option<u32>,
    /// Which of the one editor's views is shown.
    pub view: View,
    /// The platform's scripts, read once each.
    scripts: BTreeMap<u32, MapScripts>,
    /// The NPC whose dialog tree is shown.
    npc: Option<u32>,
    /// The dialog handler the structure editor names (its slot in the NPC's handler list).
    dialog_handler: usize,
    /// The "add a dialog line" form.
    line_form: LineForm,
    /// The "new handler" form.
    handler_form: HandlerForm,
    /// The last dialog write, shown beside the dialog tree.
    dialog_notice: Option<String>,
    /// The quest whose text is shown.
    quest: Option<u32>,
    language: u8,
    /// The language the toolbar's picker chose this frame: the one setting takes it (B8).
    language_request: Option<u8>,
    /// The text being edited and what it belongs to.
    draft: Option<Draft>,
    /// The selected quest's table-2061 row as typed.
    quest_form: Option<QuestForm>,
    /// A quest row the Save drops (the remove command waits for it, like every other edit).
    pending_removal: Option<u32>,
    /// The "new text row" form (table 2016).
    text_row: TextRowForm,
    /// The saved-game quest book's fold is shown (the toolbar's "Open a save game…", UX-18).
    pub savegame_open: bool,
    /// The link-unit form asked for the Map tab's inspector (taken by the shell, which shows the
    /// tab and focuses the unit's Story character field: EDAUD-22).
    select_on_map: bool,
    /// The text table browser lists only the ids with a missing translation.
    missing_only: bool,
    /// The text view's filter (an id or a piece of text).
    text_search: String,
    /// A Find command asked to focus the text view's filter (EDAUD-29).
    focus_text_search: bool,
    /// The text id the browser shows in every language.
    text_pick: Option<u16>,
    edit_widget: String,
    /// The "add a map" form, as typed.
    add: AddForm,
    notice: Option<String>,
    error: Option<String>,
    /// The quest editor and map progression pages (round 70).
    pub quest_ui: crate::campaign::quest_view::QuestUi,
    /// A "Save the place as a marker" the quest form asked for (EDAUD-49): the name, the map
    /// file the marker sits on, the cell and the reach. Taken by the shell, which writes it
    /// into the project.
    marker_add: Option<(String, String, (u16, u16), u16)>,
    /// A marker combo's Remove the quest form asked for (EDAUD-49 review): the marker's name
    /// and the map file it sits on. Taken by the shell, which drops it from the project.
    marker_remove: Option<(String, String)>,
    /// The campaign's load number: a reload forgets the project History's campaign steps.
    serial: u64,
    /// The campaign load running off the UI thread (EDAUD-46): the result carries the section's
    /// editable state as the load started, so an edit made while it read is seen (EDAUD-46
    /// review).
    load_job: Option<crate::background::Job<(EditState, Result<CampaignData, String>)>>,
    /// The chain's map parse running off the UI thread (EDAUD-46): the thread reads every map's
    /// portals and gates and builds the progression; the result is keyed by the campaign folder
    /// and carries the chain as the parse started, so an edit made while it read is seen
    /// (EDAUD-46 review).
    progression_job: Option<
        crate::background::Job<(String, Chain, Chain, crate::campaign::progress::Progression)>,
    >,
    /// The named edits waiting for the shell's History drain (one note per pushed step).
    steps: history::Hook,
    /// The campaign's one undo stack (one entry per edit; typing coalesces for a second).
    undo_stack: Vec<UndoStep>,
    redo_stack: Vec<UndoStep>,
    /// The editable state the last step saw: what a frame's difference is measured against.
    baseline: EditState,
    /// When the last step was pushed, for the typing window (`ui.input.time`).
    last_step: f64,
}

/// The campaign's editable state at one moment: what an undo step restores.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct EditState {
    book: crate::campaign::quest::QuestBook,
    selected: Option<u32>,
    quest_form: Option<QuestForm>,
    text_row: TextRowForm,
    draft: Option<Draft>,
    edit_widget: String,
    pending_removal: Option<u32>,
    /// The open portal link and its unlock form: a lock edit is the form's value, not a click on
    /// another arrow (the link alone is a selection).
    link: Option<usize>,
    lock: crate::campaign::progress::Lock,
}

impl EditState {
    /// Whether the two states differ in something a Save writes (a selection is not an edit).
    fn differs(&self, other: &EditState) -> bool {
        self.book != other.book
            || self.quest_form != other.quest_form
            || self.text_row != other.text_row
            || self.draft != other.draft
            || self.pending_removal != other.pending_removal
            || (self.link == other.link && self.lock != other.lock)
    }
}

/// One byte range a campaign write changed: the script of a dialog edit is restored with it.
#[derive(Clone, Debug)]
struct FileStep {
    path: PathBuf,
    before: Option<Vec<u8>>,
    after: Option<Vec<u8>>,
}

/// What waited for Save at each touched path before a write: the before side of its undo step.
type FileSnapshot = Vec<(PathBuf, Option<Vec<u8>>)>;

/// One undo step: the name the History shows, the editable state on either side and the files a
/// dialog patch wrote.
#[derive(Clone, Debug)]
struct UndoStep {
    name: String,
    /// What changed (a typed field keeps one step while its words grow).
    kind: &'static str,
    before: EditState,
    after: EditState,
    files: Vec<FileStep>,
}

/// How long after a step a further change of the same kind joins it (typing one sentence is one
/// undo step, as the quest book's own stack grouped it).
const TYPING_WINDOW: f64 = 1.0;
/// How many steps the editor keeps.
const UNDO_LIMIT: usize = 200;
/// The list pane's width and the inspector's.
const LIST_WIDTH: f32 = 280.0;
const INSPECTOR_WIDTH: f32 = 320.0;
/// The centre pane keeps at least this much; the two side panes shrink instead of eating it.
const MIN_CENTRE: f32 = 260.0;

/// One text the panel is editing.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Draft {
    edit: TextEdit,
    label: String,
}

/// The "add a map" form's typed fields.
#[derive(Clone, Debug, Default)]
struct AddForm {
    campaign: String,
    platform: String,
    stem: String,
    from_platform: String,
    portal_id: String,
    arrival_x: String,
    arrival_y: String,
    /// The cell of the portal on the source map (set it in the source map's file when given).
    portal_x: String,
    portal_y: String,
    /// The "new NPC script" form: the NPC id and its first line.
    new_npc: String,
    new_tag: String,
    new_text: String,
}

/// A quest definition row (table 2061) as the form holds it, typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct QuestForm {
    /// The row key; fixed once the row exists.
    id: String,
    parent: String,
    main: bool,
    title: String,
    detail: String,
    sort: String,
    /// The row is new: writing it adds a row instead of changing one.
    is_new: bool,
    /// The title and detail text of a new quest, when it brings its own text rows.
    title_text: String,
    detail_text: String,
}

/// The "new text row" form (table 2016), typed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct TextRowForm {
    id: String,
    tag: String,
    text: String,
}

impl TextRowForm {
    /// A blank form on a free id.
    fn fresh(data: &CampaignData) -> TextRowForm {
        TextRowForm {
            id: NewText::free_ids(data, 1)
                .first()
                .map(u16::to_string)
                .unwrap_or_default(),
            tag: String::new(),
            text: String::new(),
        }
    }
}

/// The "add a dialog line" form, typed.
#[derive(Clone, Debug, Default)]
struct LineForm {
    /// 0 `Say`, 1 `OfferAnswer`, 2 `Answer`.
    kind: u8,
    tag: String,
    text: String,
    /// The chosen answer id of an `OfferAnswer`/`Answer`.
    answer: String,
    /// The line the new one goes before; empty appends after the handler's last line.
    at: String,
    /// Also write the text as a 2016 row when the tag has none yet.
    write_text: bool,
    /// A verbatim quest action call (`QuestSolve{QuestId = 9001}`) the "Add the action" button
    /// puts at the end of the handler's `Actions` table (EDITOR-CAMPAIGN gap 4).
    action: String,
}

impl LineForm {
    /// A form whose first line's text row is written with it.
    fn new() -> LineForm {
        LineForm {
            write_text: true,
            ..LineForm::default()
        }
    }
}

/// The "new handler" form, typed. Its action is the line form's line.
#[derive(Clone, Debug, Default)]
struct HandlerForm {
    /// 0 `OnBeginDialog`, 1 `OnAnswer`, 2 `OnEndDialog`.
    kind: u8,
    /// The answer id of an `OnAnswer` handler.
    answer: String,
    /// The condition text, verbatim (`DIALOG-01-01`); empty = always true.
    conditions: String,
}

/// The three line kinds in the form's order.
const LINE_KINDS: [LineKind; 3] = [LineKind::Say, LineKind::Offer, LineKind::Answer];

/// The three handler kinds in the form's order.
const HANDLER_KINDS: [HandlerKind; 3] = [
    HandlerKind::Begin,
    HandlerKind::Answer,
    HandlerKind::EndDialog,
];

fn line_kind_at(index: u8) -> LineKind {
    LINE_KINDS
        .get(usize::from(index))
        .copied()
        .unwrap_or(LineKind::Say)
}

fn handler_kind_at(index: u8) -> HandlerKind {
    HANDLER_KINDS
        .get(usize::from(index))
        .copied()
        .unwrap_or(HandlerKind::Begin)
}

impl QuestForm {
    /// The form of a quest table 2061 carries.
    fn of(id: u32, definition: &QuestDef) -> QuestForm {
        QuestForm {
            id: id.to_string(),
            parent: definition.parent.to_string(),
            main: definition.main,
            title: definition.title.to_string(),
            detail: definition.detail.to_string(),
            sort: definition.sort.to_string(),
            is_new: false,
            title_text: String::new(),
            detail_text: String::new(),
        }
    }

    /// A blank row on a free key.
    fn free(row: QuestRow) -> QuestForm {
        QuestForm {
            id: row.id.to_string(),
            parent: row.parent.to_string(),
            main: row.main,
            title: row.title.to_string(),
            detail: row.detail.to_string(),
            sort: row.sort.to_string(),
            is_new: true,
            title_text: String::new(),
            detail_text: String::new(),
        }
    }
}

/// One line of a dialog, with its text already resolved for the display language.
struct LineView {
    kind: LineKind,
    tag: String,
    text: String,
    text_id: Option<u16>,
}

/// One handler of the shown dialog.
struct HandlerView {
    head: String,
    id: (usize, u8),
    /// The handler's slot in the NPC's handler list (what a dialog edit names).
    slot: usize,
    lines: Vec<LineView>,
    steps: Vec<String>,
    ends: bool,
}

/// What the detail panel shows, owned so the state can change while it draws.
enum Detail {
    Nothing,
    Quest {
        quest: u32,
        title: String,
        detail: String,
        /// The NPCs whose dialogs name this quest (the quest -> dialog cross-link).
        dialogs: Vec<u32>,
    },
    Npc {
        npc: u32,
        handlers: Vec<HandlerView>,
    },
}

/// What kind of edit the frame made: the merge key of a typed field.
fn step_kind(before: &EditState, after: &EditState) -> &'static str {
    if before.book != after.book {
        let old: BTreeMap<u32, &std::string::String> =
            before.book.quests.iter().map(|q| (q.id, &q.name)).collect();
        let new: BTreeMap<u32, &std::string::String> =
            after.book.quests.iter().map(|q| (q.id, &q.name)).collect();
        if old.len() != new.len() {
            return "book-count";
        }
        if old != new {
            return "book-name";
        }
        let objectives = |book: &crate::campaign::quest::QuestBook| {
            book.quests
                .iter()
                .map(|q| q.objectives.len())
                .sum::<usize>()
        };
        if objectives(&before.book) != objectives(&after.book) {
            return "book-objectives";
        }
        return "book-other";
    }
    if before.pending_removal != after.pending_removal {
        return "removal";
    }
    if before.quest_form != after.quest_form {
        return "quest-row";
    }
    if before.draft != after.draft || before.edit_widget != after.edit_widget {
        return "text-draft";
    }
    if before.text_row != after.text_row {
        return "text-row";
    }
    "lock"
}

impl Default for CampaignEditState {
    fn default() -> Self {
        Self::new()
    }
}

impl CampaignEditState {
    /// A map was saved from the Map tab: the quest page re-reads its story characters when that
    /// map is the one it shows (`QuestUi::refresh_characters`).
    pub fn map_saved(&mut self, path: &std::path::Path) -> bool {
        match self.data.as_ref() {
            Some(data) => self.quest_ui.refresh_characters(data, path),
            None => false,
        }
    }

    /// No data yet; the load form starts with `SPELLFORCE_INSTALL` when it is set.
    pub fn new() -> Self {
        CampaignEditState {
            chain_section: ChainSection::default(),
            install: std::env::var("SPELLFORCE_INSTALL").unwrap_or_default(),
            mod_dir: String::new(),
            data: None,
            chains: Vec::new(),
            campaign: 0,
            map: None,
            view: View::default(),
            scripts: BTreeMap::new(),
            npc: None,
            dialog_handler: 0,
            line_form: LineForm::new(),
            handler_form: HandlerForm::default(),
            dialog_notice: None,
            quest: None,
            language: DEFAULT_LANGUAGE,
            language_request: None,
            draft: None,
            quest_form: None,
            pending_removal: None,
            text_row: TextRowForm::default(),
            savegame_open: false,
            select_on_map: false,
            missing_only: false,
            text_search: String::new(),
            focus_text_search: false,
            text_pick: None,
            edit_widget: String::new(),
            add: AddForm::default(),
            notice: None,
            error: None,
            quest_ui: crate::campaign::quest_view::QuestUi::default(),
            pending_pick: None,
            serial: 0,
            load_job: None,
            progression_job: None,
            marker_add: None,
            marker_remove: None,
            steps: history::Hook::new(),
            undo_stack: Vec::new(),
            redo_stack: Vec::new(),
            baseline: EditState::default(),
            last_step: 0.0,
        }
    }

    /// The project's mod folder (the folder the project file lives in).
    pub fn set_mod_dir(&mut self, dir: Option<&Path>) {
        if let Some(dir) = dir {
            self.mod_dir = dir.display().to_string();
        }
    }

    /// The link-unit form asked for the Map tab's Story character field (the button's action; a
    /// scripted run sets it too).
    /// Ask for one clicked map cell (EDAUD-23): the shell arms the placement viewport's pick,
    /// shows the Map tab, and the next click lands in [`Self::deliver_cell`]. It does not touch
    /// `select_on_map`: that is the Story-character link's request, and a cell pick must not
    /// focus a selected unit's NPC field with it.
    pub fn ask_cell_pick(&mut self, target: PickTarget) {
        self.pending_pick = Some(target);
    }

    /// The asked-for pick, taken once by the shell.
    pub fn take_cell_pick_request(&mut self) -> Option<PickTarget> {
        self.pending_pick.take()
    }

    /// The picked cell lands where the asker wanted it (EDAUD-23).
    pub fn deliver_cell(&mut self, target: PickTarget, cell: (u16, u16)) {
        match target {
            PickTarget::AddPortalCell => {
                self.add.portal_x = cell.0.to_string();
                self.add.portal_y = cell.1.to_string();
                self.notice = Some(format!(
                    "the portal's cell is {},{} (typed into the Add map form)",
                    cell.0, cell.1
                ));
            }
            PickTarget::QuestReach(quest, index) => {
                if self.quest_ui.set_reach_cell(quest, index, cell) {
                    self.notice = Some(format!(
                        "quest {quest}'s step {} now reaches {},{}",
                        index + 1,
                        cell.0,
                        cell.1
                    ));
                } else {
                    self.error = Some(format!(
                        "quest {quest} has no Reach step at position {} any more",
                        index + 1
                    ));
                }
            }
        }
    }

    pub fn ask_select_on_map(&mut self) {
        self.select_on_map = true;
    }

    /// The request above, once: the shell shows the Map tab and focuses the field.
    pub fn take_select_on_map(&mut self) -> bool {
        std::mem::take(&mut self.select_on_map)
    }

    /// A "Save the place as a marker" the quest form asked for, once (EDAUD-49): the shell
    /// writes it into the project's markers.
    pub fn take_marker_add(&mut self) -> Option<(String, String, (u16, u16), u16)> {
        self.marker_add.take()
    }

    /// A marker combo's Remove the quest form asked for, once (EDAUD-49 review): the shell
    /// drops the marker from the project's markers.
    pub fn take_marker_remove(&mut self) -> Option<(String, String)> {
        self.marker_remove.take()
    }

    /// The game folder the editor reads (Settings: Project, Game folder). The section no longer
    /// asks for one itself.
    pub fn set_install(&mut self, dir: &Path) {
        self.install = dir.display().to_string();
    }

    /// The display language.
    pub fn language(&self) -> u8 {
        self.language
    }

    /// Show `language`: the one setting pushes its value in (B8). A load keeps it rather than
    /// resetting to the table's default, so the choice survives a tab change.
    pub fn set_language(&mut self, language: u8) {
        self.language = language;
    }

    /// The toolbar's picker chose `language`: show it now and leave it for the one setting (B8).
    pub fn choose_language(&mut self, language: u8) {
        self.language = language;
        self.language_request = Some(language);
    }

    /// The language the picker chose this frame, once.
    pub fn take_language_request(&mut self) -> Option<u8> {
        self.language_request.take()
    }

    /// Load the install and the project's overlays, then show the first campaign's first map.
    /// A scripted run opens an NPC's dialog afterwards with the `npc:ID` step (`open_npc`).
    /// The section's editable state as the load starts travels in the result, so an edit made
    /// while the thread read refuses it (EDAUD-46 review).
    pub fn load(&mut self, install: &Path) {
        self.install = install.display().to_string();
        let mod_dir = self.mod_dir();
        let before = self.edit_state();
        // The read of the install's database and its 104 maps runs off the UI thread (EDAUD-46):
        // the panel stays live and the data is applied when the read ends.
        let folder = install.to_path_buf();
        self.load_job = Some(crate::background::Job::start(
            "Loading the campaign",
            move |report| {
                report.step("reading GameData.cff and the maps");
                (before, CampaignData::load(&folder, mod_dir.as_deref()))
            },
        ));
    }

    /// Apply the campaign load's result when its thread has ended (EDAUD-46). A thread that
    /// never started or died without a result clears the job and says so, and a result whose
    /// section was edited while it read is refused (EDAUD-46 review): applying would replace
    /// the edited books and tables.
    pub fn follow_load(&mut self) {
        let Some(job) = self.load_job.as_mut() else {
            return;
        };
        match job.poll() {
            crate::background::Polled::Running => {}
            crate::background::Polled::Failed(failure) => {
                self.load_job = None;
                self.error = Some(format!("the campaign read failed: {}", failure.describe()));
            }
            crate::background::Polled::Done((before, loaded)) => {
                self.load_job = None;
                if self.edit_state() != before {
                    self.error = Some(
                        "the campaign read is refused: the section was edited while it read; \
                         load again to take the folder's tables"
                            .to_string(),
                    );
                } else {
                    self.apply_load(loaded);
                }
            }
        }
    }

    /// Wait for the load's thread and apply its result: the shell's scripted `campaign:` step
    /// uses this, so the run's next steps see the data (EDAUD-46). The same refusal guards it:
    /// an edit that moved the section while the read ran is not replaced (EDAUD-46 review).
    pub fn follow_load_blocking(&mut self) {
        let Some(job) = self.load_job.take() else {
            return;
        };
        if let Some((before, loaded)) = job.finish() {
            if self.edit_state() != before {
                self.error = Some(
                    "the campaign read is refused: the section was edited while it read; \
                     load again to take the folder's tables"
                        .to_string(),
                );
            } else {
                self.apply_load(loaded);
            }
        }
    }

    pub fn cancel_load(&mut self) {
        if let Some(job) = self.load_job.as_mut() {
            job.cancel();
        }
        self.load_job = None;
    }

    /// The load the status bar names, with its progress (EDAUD-46).
    pub(crate) fn load_job(
        &self,
    ) -> Option<&crate::background::Job<(EditState, Result<CampaignData, String>)>> {
        self.load_job.as_ref()
    }

    /// Read the shown chain's maps and build the progression off the UI thread (EDAUD-46): the
    /// progression page's "Read the maps" asks; [`Self::follow_progression`] applies. The chain
    /// as it was asked for travels in the result, so an edit made while the thread read is seen.
    pub fn ask_progression(&mut self) {
        let Some(data) = self.data.clone() else {
            return;
        };
        let Some(chain) = self.chains.get(self.campaign).cloned() else {
            return;
        };
        let name = chain.campaign.clone();
        let before = chain.clone();
        self.progression_job = Some(crate::background::Job::start(
            "Reading the chain's maps",
            move |report| {
                report.step("reading the maps' portals and gates");
                let mut chain = chain;
                chain.read_all(&data);
                let progression = crate::campaign::progress::Progression::build(&data, &chain);
                (name, before, chain, progression)
            },
        ));
    }

    /// Apply the chain parse's result when its thread has ended, for the campaign it was read
    /// for (EDAUD-46). A thread that never started or died without a result clears the job and
    /// says so, and a parse of a chain that was edited while it read is refused (EDAUD-46
    /// review): the read's copy would overwrite the edits.
    pub fn follow_progression(&mut self) {
        let Some(job) = self.progression_job.as_mut() else {
            return;
        };
        match job.poll() {
            crate::background::Polled::Running => {}
            crate::background::Polled::Failed(failure) => {
                self.progression_job = None;
                self.error = Some(format!("the chain read failed: {}", failure.describe()));
            }
            crate::background::Polled::Done((name, before, chain, progression)) => {
                self.progression_job = None;
                let Some(at) = self.chains.iter().position(|c| c.campaign == name) else {
                    return;
                };
                if self.chains.get(at) != Some(&before) {
                    self.error = Some(
                        "the chain's read is refused: the chain was edited while it read; \
                         press Read the maps again"
                            .to_string(),
                    );
                    return;
                }
                if let Some(slot) = self.chains.get_mut(at) {
                    *slot = chain;
                }
                if self.campaign == at {
                    self.quest_ui.progression = Some(progression);
                    self.quest_ui.link = None;
                }
            }
        }
    }

    pub fn cancel_progression(&mut self) {
        if let Some(job) = self.progression_job.as_mut() {
            job.cancel();
        }
        self.progression_job = None;
    }

    /// The chain parse the status bar names, with its progress (EDAUD-46).
    pub fn progression_job(
        &self,
    ) -> Option<
        &crate::background::Job<(String, Chain, Chain, crate::campaign::progress::Progression)>,
    > {
        self.progression_job.as_ref()
    }

    fn apply_load(&mut self, loaded: Result<CampaignData, String>) {
        match loaded {
            Ok(data) => {
                // One language setting (B8): a load keeps the language the editor shows; the text
                // lookups fall back to the lowest language an id carries.
                self.chains = Chain::build_all(&data);
                self.campaign = 0;
                self.map = self.chains.first().and_then(Chain::start);
                self.text_row = TextRowForm::fresh(&data);
                self.data = Some(data);
                self.scripts.clear();
                self.npc = None;
                self.quest = None;
                self.draft = None;
                self.pending_removal = None;
                // A reloaded campaign has none of the old edits or their History steps.
                self.serial = self.serial.wrapping_add(1);
                self.undo_stack.clear();
                self.redo_stack.clear();
                self.steps = history::Hook::new();
                self.baseline = EditState::default();
                // The pages re-read the mod's books and maps from the new data.
                self.quest_ui.platform = None;
                self.quest_ui.progression = None;
                self.quest_form = None;
                self.error = None;
                self.notice = Some(
                    self.map
                        .map(|platform| format!("loaded; showing platform {platform}"))
                        .unwrap_or_else(|| "loaded; the map table names no campaign".to_string()),
                );
                if let Some(platform) = self.map {
                    self.select_map(platform);
                }
            }
            Err(e) => {
                self.data = None;
                self.error = Some(e);
            }
        }
    }

    /// One step of the quest editor's scripted vocabulary (`quests:map=901`, `quests:new=Name`,
    /// `quests:objective=kill`, `quests:flow`, `quests:write`, `quests:page=progression`).
    /// `page=` takes the old three page names and the new view names ([`View::from_page`]); the
    /// campaign must be loaded first (`campaign:INSTALL`).
    pub fn apply_quest_step(&mut self, step: &str) -> Result<(), String> {
        let (key, value) = step.split_once('=').unwrap_or((step, ""));
        if key.trim() == "page" {
            let Some(view) = View::from_page(value) else {
                return Err(format!("no campaign page or view '{value}'"));
            };
            self.view = view;
            return Ok(());
        }
        if key.trim() == "chain" {
            let Some(section) = ChainSection::from_word(value) else {
                return Err(format!(
                    "no chain section '{value}' (doors, add, link, script)"
                ));
            };
            self.chain_section = section;
            return Ok(());
        }
        let Some(data) = self.data.as_ref() else {
            return Err("load the campaign first (campaign:INSTALL)".to_string());
        };
        self.quest_ui.apply_step(data, step)?;
        if key.trim() == "map" {
            // The scripts list (the game's own quests, the dialog tree) is read for the map too.
            if let Ok(platform) = value.trim().parse::<u32>() {
                self.select_map(platform);
                if let Some(data) = self.data.as_ref() {
                    if self.quest_ui.platform != Some(platform) {
                        self.quest_ui.open(data, platform);
                    }
                }
            }
            self.view = View::Quests;
        }
        if key.trim() == "select" {
            if let Ok(id) = value.trim().parse::<u32>() {
                self.show_quest_row(id);
                self.quest_ui.scroll_selected = true;
            }
        }
        Ok(())
    }

    /// Duplicate the quest the quest page selects (the Duplicate command, EDAUD-18).
    pub fn duplicate_selected_quest(&mut self) -> Result<u32, String> {
        let data = self
            .data
            .as_ref()
            .ok_or_else(|| "load the campaign first (campaign:INSTALL)".to_string())?;
        self.quest_ui.duplicate_quest(data)
    }

    /// Keep the inspector's row form on the quest the list selects (a click in either view).
    fn sync_selection(&mut self) {
        let selected = self.quest_ui.selected;
        if selected == self.quest {
            return;
        }
        match selected {
            Some(id) => self.show_quest_row(id),
            None => {
                self.quest = None;
                self.quest_form = None;
                self.npc = None;
            }
        }
    }

    /// Point the inspector's table-2061 form at a quest of the loaded table (a book-only quest has
    /// no row there, so the form is cleared).
    fn show_quest_row(&mut self, id: u32) {
        self.quest = Some(id);
        self.npc = None;
        self.quest_form = self
            .data
            .as_ref()
            .and_then(|data| data.quests.get(&id).copied())
            .map(|definition| QuestForm::of(id, &definition));
    }

    /// The view a `quests:page=` step names, for the tests and the report.
    #[allow(dead_code)] // Read by the tests and the report; scripts go through `apply_quest_step`.
    pub fn view_of_page(name: &str) -> Option<View> {
        View::from_page(name)
    }

    /// Open a map of the campaign's flow from the Problems dock's **Go**: the chain panel's map.
    /// `false` when the campaign is not loaded or the platform is not one of its maps.
    pub fn select_flow_map(&mut self, platform: u32) -> bool {
        let known = self
            .data
            .as_ref()
            .is_some_and(|data| data.platforms.contains_key(&platform));
        if !known {
            return false;
        }
        self.select_map(platform);
        true
    }

    /// Whether the campaign editor loaded its tables.
    pub fn is_loaded(&self) -> bool {
        self.data.is_some()
    }

    /// The load number: the shell forgets the project History's campaign steps when it changes.
    pub fn load_serial(&self) -> u64 {
        self.serial
    }

    /// The named edits made since the shell last drained the History hook (one per step).
    pub fn take_steps(&mut self) -> Vec<history::Step> {
        self.steps.take()
    }

    /// Show one of the four views (the rail and a script's page name both land here).
    pub fn set_view(&mut self, view: View) {
        self.view = view;
    }

    /// EDAUD-29: the Find command focuses the Texts view's filter. `false` when the view on show
    /// has no search field.
    pub fn request_find(&mut self) -> bool {
        if self.view != View::Texts {
            return false;
        }
        self.focus_text_search = true;
        true
    }

    /// Whether the Quests view has a quest of the book selected (Rename and Delete can act).
    pub fn has_selected_book_quest(&self) -> bool {
        self.view == View::Quests
            && self
                .quest_ui
                .selected
                .is_some_and(|id| self.quest_ui.book.quest(id).is_some())
    }

    /// EDAUD-29: the Rename command focuses the selected quest's name field.
    pub fn request_rename(&mut self) -> bool {
        if !self.has_selected_book_quest() {
            return false;
        }
        self.quest_ui.focus_name = true;
        true
    }

    /// EDAUD-29: the Delete command removes the selected quest from the book (one project History
    /// step on the next frame, like the quest form's own Remove button).
    pub fn delete_selected_quest(&mut self) -> Result<String, String> {
        if self.view != View::Quests {
            return Err("open the Quests view to remove a quest".to_string());
        }
        let Some(id) = self.quest_ui.selected else {
            return Err("no quest is selected".to_string());
        };
        if !self.quest_ui.book.remove_quest(id) {
            return Err("the selected quest is not in the book".to_string());
        }
        self.quest_ui.selected = self.quest_ui.book.quests.first().map(|q| q.id);
        self.quest = None;
        self.quest_form = None;
        Ok(format!("removed quest {id} (Undo brings it back)"))
    }

    /// Whether the editor has an edit to undo (its own stack; the title bar reads the History).
    #[allow(dead_code)] // The History routes Ctrl+Z; a test and the report read this stack.
    pub fn can_undo(&self) -> bool {
        !self.undo_stack.is_empty()
    }

    /// Whether a redo would bring an edit back.
    #[allow(dead_code)] // As `can_undo`.
    pub fn can_redo(&self) -> bool {
        !self.redo_stack.is_empty()
    }

    /// The editable state as it is now.
    fn edit_state(&self) -> EditState {
        EditState {
            book: self.quest_ui.book.clone(),
            selected: self.quest_ui.selected,
            quest_form: self.quest_form.clone(),
            text_row: self.text_row.clone(),
            draft: self.draft.clone(),
            edit_widget: self.edit_widget.clone(),
            pending_removal: self.pending_removal,
            link: self.quest_ui.link,
            lock: self.quest_ui.lock.clone(),
        }
    }

    /// Put a step's state back and restore the files it wrote (a dialog patch's bytes).
    fn restore(&mut self, state: &EditState, files: &[FileStep], before: bool) {
        self.quest_ui.book = state.book.clone();
        self.quest_ui.selected = state.selected;
        self.quest_form = state.quest_form.clone();
        self.text_row = state.text_row.clone();
        self.draft = state.draft.clone();
        self.edit_widget = state.edit_widget.clone();
        self.pending_removal = state.pending_removal;
        self.quest_ui.link = state.link;
        self.quest_ui.lock = state.lock.clone();
        for file in files {
            let bytes = if before { &file.before } else { &file.after };
            let _ = match bytes {
                Some(bytes) => crate::staged::write(&file.path, bytes),
                None => crate::staged::remove(&file.path),
            };
        }
        if !files.is_empty() {
            refresh_scripts(self);
        }
        self.baseline = self.edit_state();
    }

    /// Undo the campaign's last edit (Ctrl+Z through the project History).
    pub fn undo(&mut self) -> bool {
        let Some(step) = self.undo_stack.pop() else {
            return false;
        };
        self.restore(&step.before, &step.files, true);
        self.notice = Some(format!("undid: {}", step.name));
        self.redo_stack.push(step);
        true
    }

    /// Redo the campaign's next edit (Ctrl+Y through the project History).
    pub fn redo(&mut self) -> bool {
        let Some(step) = self.redo_stack.pop() else {
            return false;
        };
        self.restore(&step.after, &step.files, false);
        self.notice = Some(format!("redid: {}", step.name));
        self.undo_stack.push(step);
        true
    }

    /// Push one step (an edit the frame difference cannot see: a dialog or chain file's bytes).
    fn push_step(
        &mut self,
        name: String,
        kind: &'static str,
        before: EditState,
        files: Vec<FileStep>,
    ) {
        let after = self.edit_state();
        self.steps.note(history::Owner::Campaign, name.clone());
        self.undo_stack.push(UndoStep {
            name,
            kind,
            before,
            after: after.clone(),
            files,
        });
        if self.undo_stack.len() > UNDO_LIMIT {
            self.undo_stack.remove(0);
        }
        self.redo_stack.clear();
        self.baseline = after;
    }

    /// The one step a frame's edit makes (UX-18): the book, a quest row, a text draft or row, a
    /// removal the Save applies, or the open portal's unlock form. Typing within
    /// [`TYPING_WINDOW`] of the last step extends it, so a sentence is one undo, not one per key.
    pub fn sync_edit(&mut self, now: f64) {
        let current = self.edit_state();
        if !current.differs(&self.baseline) {
            return;
        }
        // A load (the quest book opened, another map selected) differs from the step's baseline
        // but has nothing to save: it is not an edit, so it only moves the baseline.
        if !self.has_unsaved() {
            self.baseline = current;
            return;
        }
        let name = self.step_name(&self.baseline, &current);
        let kind = step_kind(&self.baseline, &current);
        let merge = now - self.last_step <= TYPING_WINDOW
            && self.undo_stack.last().is_some_and(|step| step.kind == kind);
        if merge {
            if let Some(step) = self.undo_stack.last_mut() {
                step.after = current.clone();
            }
            self.redo_stack.clear();
        } else {
            self.steps.note(history::Owner::Campaign, name.clone());
            self.undo_stack.push(UndoStep {
                name,
                kind,
                before: self.baseline.clone(),
                after: current.clone(),
                files: Vec::new(),
            });
            if self.undo_stack.len() > UNDO_LIMIT {
                self.undo_stack.remove(0);
            }
            self.redo_stack.clear();
        }
        self.last_step = now;
        self.baseline = current;
    }

    /// A readable name for the step between two states.
    fn step_name(&self, before: &EditState, after: &EditState) -> String {
        if before.book != after.book {
            let old: BTreeMap<u32, String> = before
                .book
                .quests
                .iter()
                .map(|q| (q.id, q.name.clone()))
                .collect();
            let new: BTreeMap<u32, String> = after
                .book
                .quests
                .iter()
                .map(|q| (q.id, q.name.clone()))
                .collect();
            if let Some((_, name)) = new.iter().find(|(id, _)| !old.contains_key(id)) {
                return format!("new quest \u{201c}{name}\u{201d}");
            }
            if let Some((id, _)) = old.iter().find(|(id, _)| !new.contains_key(id)) {
                return format!("removed quest {id}");
            }
            let Some(id) = after.selected.or(before.selected) else {
                return "quest book edited".to_string();
            };
            let was = old.get(&id).cloned().unwrap_or_default();
            let is = new.get(&id).cloned().unwrap_or_default();
            if was != is {
                return if is.is_empty() {
                    format!("quest {id}: name cleared")
                } else {
                    format!("\u{201c}{was}\u{201d} \u{2192} \u{201c}{is}\u{201d}")
                };
            }
            let objectives = |book: &crate::campaign::quest::QuestBook| {
                book.quest(id).map_or(0, |q| q.objectives.len())
            };
            if objectives(&before.book) != objectives(&after.book) {
                return format!(
                    "\u{201c}{is}\u{201d}: {} objective{}",
                    objectives(&after.book),
                    crate::ui::widgets::plural_suffix(objectives(&after.book))
                );
            }
            return format!("quest \u{201c}{is}\u{201d}: edited");
        }
        if before.pending_removal != after.pending_removal {
            return match after.pending_removal {
                Some(id) => format!("remove quest {id} (on Save)"),
                None => "keep quest (undo the removal)".to_string(),
            };
        }
        if before.quest_form != after.quest_form {
            let id = after
                .quest_form
                .as_ref()
                .map(|form| form.id.clone())
                .unwrap_or_default();
            return format!("quest row {id}: edited");
        }
        if before.draft != after.draft || before.edit_widget != after.edit_widget {
            let (id, language) = after
                .draft
                .as_ref()
                .map(|draft| (draft.edit.text_id, draft.edit.language))
                .unwrap_or((0, self.language));
            return format!(
                "text {id} ({}): edited",
                crate::ui::language_name(usize::from(language))
            );
        }
        if before.text_row != after.text_row {
            return format!("new text row {}: typed", after.text_row.id);
        }
        if before.link == after.link && before.lock != after.lock {
            let map = self
                .map
                .and_then(|platform| self.data.as_ref().map(|data| data.map_title(platform)))
                .unwrap_or_else(|| "the map".to_string());
            return format!("{map}: unlock condition edited");
        }
        "campaign edited".to_string()
    }

    /// Every quest the open campaign's maps carry: name, its map's platform, its id. The mod's
    /// book (what the editor writes) and the game's own quests the map scripts name are both
    /// included; Go to anything searches this (UX-18, UX-05's quest half). The scans are cached
    /// in [`Self::scripts`], so a second call is free.
    pub fn quest_corpus(&mut self) -> Vec<(String, u32, u32)> {
        let Some(data) = self.data.as_ref() else {
            return Vec::new();
        };
        let language = self.language;
        let mut out: Vec<(String, u32, u32)> = Vec::new();
        let platforms: Vec<u32> = self
            .chain()
            .map(|chain| chain.maps.iter().map(|map| map.platform).collect())
            .unwrap_or_default();
        for platform in platforms {
            self.scripts
                .entry(platform)
                .or_insert_with(|| scan_platform(data, platform));
        }
        if let Some(chain) = self.chains.get(self.campaign) {
            for map in &chain.maps {
                let book = crate::campaign::quest::load_book(data, map.platform);
                for quest in &book.quests {
                    let name = if quest.name.trim().is_empty() {
                        data.quest_title(quest.id, language)
                    } else {
                        quest.name.clone()
                    };
                    if !name.trim().is_empty() {
                        out.push((name, map.platform, quest.id));
                    }
                }
                if let Some(scripts) = self.scripts.get(&map.platform) {
                    for quest in scripts.top_quests(data) {
                        let in_book = book.quest(quest).is_some();
                        if in_book {
                            continue;
                        }
                        let name = data.quest_title(quest, language);
                        if !name.trim().is_empty() {
                            out.push((name, map.platform, quest));
                        }
                    }
                }
            }
        }
        out.sort_by_key(|row| row.0.to_lowercase());
        // A quest id is unique in table 2061: two maps naming the same quest list it once.
        out.dedup_by(|a, b| a.2 == b.2);
        out
    }

    /// Take the last error the one Save met (a refused quest row, a text id with no language row).
    pub fn take_error(&mut self) -> Option<String> {
        self.error.take()
    }

    /// The campaign editor's findings as the Problems dock's rows (UX-04): the quest page's book
    /// and map flow. Empty until the campaign is loaded (there is nothing to check before that).
    pub fn problems(&self) -> Vec<crate::ui::problems::Problem> {
        match self.data.as_ref() {
            Some(data) => self.quest_ui.problems(data),
            None => Vec::new(),
        }
    }

    /// Whether an edit waits for Save (UX-07): the quest book, a lock, a text draft, a typed quest
    /// row, a filled new-text form, or a removal the Save applies.
    pub fn has_unsaved(&self) -> bool {
        let Some(data) = self.data.as_ref() else {
            return false;
        };
        self.quest_ui.dirty()
            || self
                .draft
                .as_ref()
                .is_some_and(|draft| draft.edit.text != self.edit_widget)
            || self.quest_form_changed(data)
            || self.text_row_filled()
            || self.lock_change().is_some()
            || self.pending_removal.is_some()
    }

    /// Whether the quest row form differs from the row it was filled from (a new row counts once
    /// its own text is typed).
    fn quest_form_changed(&self, data: &CampaignData) -> bool {
        let Some(form) = self.quest_form.as_ref() else {
            return false;
        };
        if form.is_new {
            return !form.title_text.trim().is_empty() || !form.detail_text.trim().is_empty();
        }
        let Ok(id) = form.id.trim().parse::<u32>() else {
            return true;
        };
        match data.quests.get(&id) {
            Some(definition) => {
                let shown = QuestForm::of(id, definition);
                form.parent.trim() != shown.parent
                    || form.main != shown.main
                    || form.title.trim() != shown.title
                    || form.detail.trim() != shown.detail
                    || form.sort.trim() != shown.sort
            }
            None => true,
        }
    }

    /// Whether the new-text form holds anything to write.
    fn text_row_filled(&self) -> bool {
        !self.text_row.tag.trim().is_empty() || !self.text_row.text.trim().is_empty()
    }

    /// The lock the open portal link needs now, when it differs from what its gate carries.
    fn lock_change(&self) -> Option<(u32, (u16, u16), crate::campaign::progress::Lock)> {
        let ui = &self.quest_ui;
        let link = ui.progression.as_ref()?.links.get(ui.link?)?;
        link.to?;
        let current = link.gate.as_ref().and_then(|gate| gate.lock.clone());
        if current.as_ref() == Some(&ui.lock) {
            return None;
        }
        if current.is_none() && ui.lock.is_open() {
            return None;
        }
        Some((link.from, link.cell, ui.lock.clone()))
    }

    /// Apply what waits for Save: the text draft, the typed quest row, a filled new-text form,
    /// the quest book, a removal and the open portal's lock. The one Save calls this; every write
    /// stages into the project's folder (`crate::staged`), so nothing reaches the disk before the
    /// Save. A second Save with no further edit writes nothing.
    pub fn save_pending(&mut self) {
        let Some(data) = self.data.take() else {
            return;
        };
        // The text draft.
        if let Some(draft) = self.draft.clone() {
            if draft.edit.text != self.edit_widget {
                let edit = TextEdit {
                    text: self.edit_widget.clone(),
                    ..draft.edit.clone()
                };
                let mod_dir = data.mod_dir.clone().unwrap_or_default();
                match crate::campaign::edit::write_text_edit(&data, &edit, &mod_dir) {
                    Ok(file) => {
                        let mut draft = draft;
                        draft.edit.text = self.edit_widget.clone();
                        self.draft = Some(draft);
                        self.notice = Some(format!("queued {}", file.display()));
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }
        // The typed quest row and a filled new-text form write through their own forms.
        let quest_changed = self.quest_form_changed(&data);
        let text_filled = self.text_row_filled();
        self.data = Some(data);
        if quest_changed {
            if let Some(form) = self.quest_form.clone() {
                write_quest_form(self, &form);
            }
        }
        if text_filled {
            let form = self.text_row.clone();
            if write_text_row(self, &form) {
                if let Some(data) = self.data.as_ref() {
                    self.text_row = TextRowForm::fresh(data);
                }
            }
        }
        // A quest row the editor removed.
        if let Some(id) = self.pending_removal.take() {
            if let Some(data) = self.data.as_ref() {
                let removal = QuestRemoval { id };
                let dir = data.mod_dir.clone().unwrap_or_default();
                match removal
                    .edits(data)
                    .and_then(|edits| crate::campaign::edit::write_quest_edits(&edits, &dir))
                {
                    Ok(file) => {
                        if self.quest == Some(id) {
                            self.quest = None;
                            self.quest_form = None;
                        }
                        self.notice = Some(format!(
                            "queued {} (quest {id} is dropped at load)",
                            file.display()
                        ));
                    }
                    Err(e) => {
                        // Keep it queued: the Save is refused until the quest's steps are gone.
                        self.pending_removal = Some(id);
                        self.error = Some(e);
                    }
                }
            }
        }
        // The quest book.
        if self.quest_ui.dirty() {
            if let Some(data) = self.data.as_ref() {
                self.quest_ui.write(data);
            }
            // A refused book (a quest without an objective, an id the game owns) is the Save's
            // failure, not a line inside the tab.
            if let Some(e) = self.quest_ui.error.take() {
                self.error = Some(e);
            }
        }
        // The open portal's lock.
        if let Some((platform, cell, lock)) = self.lock_change() {
            if let Some(data) = self.data.as_ref() {
                match crate::campaign::progress::write_lock(data, platform, cell, &lock) {
                    Ok(written) => {
                        let chain = self.chains.get_mut(self.campaign);
                        if let (Some(chain), Some(progress)) =
                            (chain, self.quest_ui.progression.as_mut())
                        {
                            chain.read_all(data);
                            *progress = crate::campaign::progress::Progression::build(data, chain);
                        }
                        // The parse above stays with the write (one lock change, one read): the
                        // page's own "Read the maps" runs off the UI thread (EDAUD-46).
                        self.notice = Some(format!(
                            "queued the gate at {},{} (script {})",
                            written.gate.0, written.gate.1, written.script_id
                        ));
                    }
                    Err(e) => self.error = Some(e),
                }
            }
        }
        // What the Save wrote is the new baseline: a Save never counts as an edit.
        self.baseline = self.edit_state();
    }

    /// Open a quest of a platform's book from the Problems dock's **Go** or Go to anything: the
    /// map first (which reads its characters), then the quest view on that quest. `false` when
    /// the campaign is not loaded or the platform is not one of its maps.
    pub fn go_to_quest(&mut self, platform: u32, id: u32) -> bool {
        if self.data.is_none() {
            return false;
        }
        let known = self
            .data
            .as_ref()
            .is_some_and(|data| data.platforms.contains_key(&platform))
            && self.chain().is_some_and(|chain| {
                chain.map(platform).is_some()
                    || chain
                        .tutorial
                        .as_ref()
                        .is_some_and(|map| map.platform == platform)
            });
        if !known {
            return false;
        }
        self.select_map(platform);
        self.view = View::Quests;
        if self.quest_ui.platform != Some(platform) {
            if let Some(data) = self.data.as_ref() {
                self.quest_ui.open(data, platform);
            }
        }
        self.quest_ui.selected = Some(id);
        self.quest_ui.scroll_selected = true;
        self.show_quest_row(id);
        true
    }

    /// The mod folder as a path, when one was typed.
    fn mod_dir(&self) -> Option<PathBuf> {
        let typed = self.mod_dir.trim();
        (!typed.is_empty()).then(|| PathBuf::from(typed))
    }

    /// The selected chain.
    pub fn chain(&self) -> Option<&Chain> {
        self.chains.get(self.campaign)
    }

    /// Select a map: read its portals (once) and its scripts (once).
    pub fn select_map(&mut self, platform: u32) {
        self.map = Some(platform);
        self.npc = None;
        self.dialog_handler = 0;
        self.dialog_notice = None;
        self.quest = None;
        self.draft = None;
        self.quest_form = None;
        let Some(data) = &self.data else {
            return;
        };
        let index = self.campaign;
        let Some(chain) = self.chains.get_mut(index) else {
            return;
        };
        if chain.map(platform).is_some_and(|m| m.portals.is_none()) {
            chain.read_platform(data, platform);
        }
        let last_note = chain.notes.last().cloned();
        if last_note.is_some() {
            self.notice = last_note;
        }
        self.scripts
            .entry(platform)
            .or_insert_with(|| scan_platform(data, platform));

        // Start the detail on the map's first quest, so the panel opens on a row to edit rather
        // than an empty page (and a scripted run has something to show).
        let first = self.data.as_ref().and_then(|data| {
            self.scripts
                .get(&platform)
                .and_then(|scripts| scripts.top_quests(data).first().copied())
                .and_then(|quest| data.quests.get(&quest).map(|def| (quest, *def)))
        });
        if let Some((quest, definition)) = first {
            self.quest = Some(quest);
            self.quest_form = Some(QuestForm::of(quest, &definition));
        }
    }

    /// The selected map's scripts.
    fn scripts(&self) -> Option<&MapScripts> {
        self.map.and_then(|platform| self.scripts.get(&platform))
    }
    /// Show a campaign folder's chain (what the folder picker does on a click). Whether the folder
    /// is one the loaded tables name.
    pub fn pick_campaign(&mut self, folder: &str) -> bool {
        let Some(index) = self
            .chains
            .iter()
            .position(|c| c.campaign.eq_ignore_ascii_case(folder))
        else {
            return false;
        };
        if index != self.campaign {
            // Another campaign's books replace the old ones: its edits and History steps go.
            self.serial = self.serial.wrapping_add(1);
            self.undo_stack.clear();
            self.redo_stack.clear();
            self.baseline = EditState::default();
        }
        self.campaign = index;
        self.scripts.clear();
        self.map = self.chains.get(index).and_then(Chain::start);
        if let Some(platform) = self.map {
            self.select_map(platform);
        }
        true
    }

    /// Show the NPC's dialog: the map whose scripts carry the NPC (`n<npc>.lua`) is selected
    /// first. Used by the scripted capture; the panel's own list does the same by a click.
    pub fn open_npc(&mut self, npc: u32) {
        let Some(data) = self.data.as_ref() else {
            return;
        };
        let name = format!("n{npc}.lua");
        let platform = data.platform_order.iter().copied().find(|platform| {
            // The mod's own copy counts: an NPC the mod adds has no script in the install.
            crate::staged::is_file(&data.script_dir(*platform).join(&name))
                || data
                    .mod_script_dir(*platform)
                    .is_some_and(|dir| crate::staged::is_file(&dir.join(&name)))
        });
        let Some(platform) = platform else {
            self.error = Some(format!("no script named {name} in any platform folder"));
            return;
        };
        self.select_map(platform);
        if self
            .scripts()
            .is_none_or(|scripts| scripts.npc(npc).is_none())
        {
            self.error = Some(format!(
                "npc {npc} has no dialog handler on platform {platform}"
            ));
            return;
        }
        self.npc = Some(npc);
        self.quest = None;
        self.quest_form = None;
        self.dialog_handler = 0;
        self.error = None;
        self.notice = Some(format!("npc {npc} on platform {platform}"));
    }
    /// The selected map's node.
    fn map_node(&self) -> Option<&crate::campaign::chain::ChainMap> {
        self.chain()
            .and_then(|chain| self.map.and_then(|p| chain.map(p)))
    }

    /// Read every map of the selected chain's portals.
    pub fn read_all_portals(&mut self) -> usize {
        let (Some(data), Some(chain)) = (&self.data, self.chains.get_mut(self.campaign)) else {
            return 0;
        };
        chain.read_all(data)
    }

    /// The text of a quest's title or detail in the display language.
    fn quest_text(&self, data: &CampaignData, quest: u32, detail: bool) -> String {
        if detail {
            data.quest_detail(quest, self.language)
        } else {
            data.quest_title(quest, self.language)
        }
    }

    /// The detail the panel draws, owned.
    fn detail(&self) -> Detail {
        let Some(data) = &self.data else {
            return Detail::Nothing;
        };
        if let Some(npc) = self.npc {
            let handlers = self
                .scripts()
                .and_then(|s| s.npc(npc))
                .map(|dialog| handler_views(data, self.language, &dialog.handlers))
                .unwrap_or_default();
            return Detail::Npc { npc, handlers };
        }
        match self.quest {
            Some(quest) => {
                let dialogs = self
                    .scripts()
                    .map(|scripts| {
                        scripts
                            .dialogs
                            .iter()
                            .filter(|dialog| dialog.quests().contains(&quest))
                            .map(|dialog| dialog.npc)
                            .collect()
                    })
                    .unwrap_or_default();
                Detail::Quest {
                    quest,
                    title: self.quest_text(data, quest, false),
                    detail: self.quest_text(data, quest, true),
                    dialogs,
                }
            }
            None => Detail::Nothing,
        }
    }
}

/// The dialog's handlers as the panel draws them, texts resolved for `language`.
fn handler_views(
    data: &CampaignData,
    language: u8,
    handlers: &[DialogHandler],
) -> Vec<HandlerView> {
    handlers
        .iter()
        .enumerate()
        .map(|(slot, handler)| HandlerView {
            head: match handler.kind {
                HandlerKind::Answer => format!(
                    "OnAnswer {} (line {})",
                    handler.answer.unwrap_or(0),
                    handler.line
                ),
                kind => format!("{} (line {})", kind.label(), handler.line),
            },
            id: (handler.line, handler.kind as u8),
            slot,
            lines: handler
                .lines
                .iter()
                .map(|line| LineView {
                    kind: line.kind,
                    tag: line.tag.clone(),
                    text: data.tag_text(&line.tag, language, &line.text),
                    text_id: data.tag_id(&line.tag),
                })
                .collect(),
            steps: handler
                .quests
                .iter()
                .map(|step| format!("{} {}", step.call, step.quest))
                .collect(),
            ends: handler.ends,
        })
        .collect()
}

/// The one campaign editor (UX-18). The shell calls this from `app.rs`'s main area for
/// `Section::Campaign`; the list / centre / inspector panes carry the four views.
pub fn show(
    ui: &mut egui::Ui,
    state: &mut CampaignEditState,
    markers: &[crate::project::MapMarker],
) {
    state.follow_load();
    // The progression page's "Read the maps" (and a stale progression) read the chain's maps
    // off the UI thread (EDAUD-46); the result is applied when the read has ended.
    if state.quest_ui.take_progression_request() {
        state.ask_progression();
    }
    state.follow_progression();
    // The marker asks need no data (EDAUD-49 review): a save-as and a Remove are handed to the
    // shell even while the section is drawn without one — the shell writes the project.
    if let Some(add) = state.quest_ui.marker_add.take() {
        state.marker_add = Some(add);
    }
    if let Some(remove) = state.quest_ui.marker_remove.take() {
        state.marker_remove = Some(remove);
    }
    toolbar(ui, state);
    if state.data.is_none() {
        load_empty(ui, state);
        return;
    }
    status_line(ui, state);
    workspace(ui, state, markers);
    state.sync_selection();
    // The frame's edit becomes one named step (typing coalesces for a second).
    state.sync_edit(ui.input(|i| i.time));
}

/// The section's toolbar: the campaign folder, the language, and what waits for Save.
fn toolbar(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    let theme = style::theme(ui.ctx());
    ui.horizontal(|ui| {
        ui.label(Icon::Campaign.rich(style::ICON, theme.accent));
        ui.label(
            egui::RichText::new("Campaign")
                .strong()
                .size(style::TITLE)
                .color(theme.text),
        );
        ui.label(
            egui::RichText::new(format!("\u{2022} {}", state.view.title()))
                .small()
                .color(theme.mute),
        )
        .on_hover_text(format!("The old pages: {}", state.view.old_pages()));
        ui.separator();
        let names: Vec<String> = state.chains.iter().map(|c| c.campaign.clone()).collect();
        if !names.is_empty() {
            let mut picked = state.campaign;
            widgets::combo(
                ui,
                "campaign_folder",
                &names
                    .get(picked)
                    .cloned()
                    .unwrap_or_else(|| "no campaign".to_string()),
                ComboWidth::Fixed(180.0),
                |ui| {
                    for (index, name) in names.iter().enumerate() {
                        if ui.selectable_label(index == picked, name).clicked() {
                            picked = index;
                        }
                    }
                },
            );
            if picked != state.campaign {
                let name = names.get(picked).cloned().unwrap_or_default();
                state.pick_campaign(&name);
            }
        }
        let languages = state
            .data
            .as_ref()
            .map(CampaignData::languages)
            .unwrap_or_default();
        let current = state.language;
        widgets::combo(
            ui,
            "campaign_language",
            &crate::ui::language_name(usize::from(current)),
            ComboWidth::Fixed(120.0),
            |ui| {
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
            },
        );
        if state.has_unsaved() {
            widgets::badge(ui, BadgeTone::Warn, "waits for Save (Ctrl+S)")
                .on_hover_text("The one Save writes the quests, their texts, dialogs and the gate");
        }
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            let label = if state.savegame_open {
                "Hide the save game"
            } else {
                "Open a save game\u{2026}"
            };
            if widgets::button(
                ui,
                widgets::ButtonKind::Ghost,
                Some(Icon::Folder),
                label,
                true,
                "edit the quest book of one of the game's saved games; the save is written to a \
                 new file",
            )
            .clicked()
            {
                state.savegame_open = !state.savegame_open;
            }
        });
    });
}

/// Before the campaign is loaded: the one Load button, the folder it reads and any error. The
/// game folder is the project's (Settings), never asked again here (UX-03).
fn load_empty(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    let theme = style::theme(ui.ctx());
    ui.add_space(style::SPACE_4);
    if let Some(error) = &state.error {
        ui.colored_label(theme.error, error);
    }
    let hint = if state.install.trim().is_empty() {
        format!(
            "The campaign editor reads the game's campaign data (its maps, their portals, the \
             quest books in the platform scripts and the text table). {NO_GAME_FOLDER}",
            NO_GAME_FOLDER = style::NO_GAME_FOLDER
        )
    } else {
        "The campaign editor reads the game's campaign data: the chain's maps and portals, each \
         map's quest book, its dialogs and the text table."
            .to_string()
    };
    let reading = state.load_job().map(|job| job.line());
    if let Some(line) = reading {
        // The read runs off the UI thread (EDAUD-46): the panel names it and offers the Cancel
        // that abandons the result.
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("{line} — reading…"))
                    .small()
                    .color(theme.mute),
            );
            if ui.button("Cancel").clicked() {
                state.cancel_load();
            }
        });
    }
    if style::empty_state(
        ui,
        &hint,
        "Load the campaign",
        "Read the campaign (maps, portals, quests and texts) from the game folder",
    ) {
        if !state.install.trim().is_empty() {
            let install = PathBuf::from(state.install.trim());
            state.load(&install);
        } else {
            state.error = Some(style::NO_GAME_FOLDER.to_string());
        }
    }
    ui.add_space(style::SPACE_2);
    ui.label(
        egui::RichText::new(if state.mod_dir.trim().is_empty() {
            "No project folder yet: edits wait until a project is saved".to_string()
        } else {
            format!("Writes into the project: {}", state.mod_dir)
        })
        .small()
        .color(theme.mute),
    );
}

/// The three panes: the view list, the selected record and its inspector.
fn workspace(
    ui: &mut egui::Ui,
    state: &mut CampaignEditState,
    markers: &[crate::project::MapMarker],
) {
    let area = ui.available_rect_before_wrap();
    let (list_width, inspector_width) = pane_widths(area.width());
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
        list.set_clip_rect(list.clip_rect().intersect(list_rect));
        list_pane(&mut list, state);
    }
    {
        let mut centre = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(centre_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        centre.set_clip_rect(centre.clip_rect().intersect(centre_rect));
        centre_pane(&mut centre, state, markers);
    }
    {
        let mut inspector = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inspector_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        inspector.set_clip_rect(inspector.clip_rect().intersect(inspector_rect));
        inspector_pane(&mut inspector, state);
    }
    ui.advance_cursor_after_rect(area);
}

/// The left and right pane widths at a content width: the inspector takes its share, the list
/// its own, and the pair never leaves the centre less than [`MIN_CENTRE`] — on a narrow window
/// both shrink together instead of the inspector running off the window (quest25's capture,
/// EDT-14's layout row).
fn pane_widths(width: f32) -> (f32, f32) {
    let mut list = LIST_WIDTH.min(width * 0.3).max(210.0);
    let mut inspector = INSPECTOR_WIDTH.min(width * 0.32).max(230.0);
    let room = (width - 2.0 * style::SPACE_2 - MIN_CENTRE).max(0.0);
    let wanted = list + inspector;
    if wanted > room && wanted > 0.0 {
        let scale = (room / wanted).clamp(0.0, 1.0);
        list *= scale;
        inspector *= scale;
    }
    (list, inspector)
}

/// The left pane: the four views, then the list the view shows.
fn list_pane(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    let theme = style::theme(ui.ctx());
    let caption = state
        .chain()
        .map(|chain| {
            format!(
                "{} map{}",
                chain.maps.len(),
                crate::ui::widgets::plural_suffix(chain.maps.len())
            )
        })
        .unwrap_or_default();
    widgets::pane(
        ui,
        PaneSide::List,
        Some(Icon::Campaign),
        "Campaign",
        Some(&caption),
        |ui| {
            ui.horizontal(|ui| {
                widgets::segmented(ui, &mut state.view, &View::ALL, |view| {
                    view.label().to_string()
                });
            });
            ui.add_space(style::SPACE_2);
            ui.separator();
            match state.view {
                View::Maps => map_list(ui, state),
                View::Quests => {
                    let Some(data) = state.data.as_ref() else {
                        return;
                    };
                    let scripts = state
                        .quest_ui
                        .platform
                        .and_then(|platform| state.scripts.get(&platform));
                    let language = state.language;
                    let now = ui.input(|i| i.time);
                    crate::campaign::quest_view::quest_list_pane(
                        ui,
                        &mut state.quest_ui,
                        data,
                        scripts,
                        language,
                        now,
                    );
                }
                View::Dialogs => dialog_list(ui, state),
                View::Texts => text_list(ui, state),
            }
            if let Some(error) = &state.error {
                ui.add_space(style::SPACE_1);
                ui.colored_label(theme.error, error);
            }
        },
    );
}

/// The Maps view's list: the chain's maps in flow order, the start marked, the tutorial apart.
fn map_list(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    let theme = style::theme(ui.ctx());
    let selected = state.map;
    let mut clicked = None;
    if let Some(chain) = state.chains.get(state.campaign) {
        egui::ScrollArea::vertical()
            .id_salt("campaign_map_list")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for node in chain.ordered() {
                    let doors = node
                        .portals
                        .as_ref()
                        .map(|portals| {
                            format!(
                                "{} door{}",
                                portals.len(),
                                crate::ui::widgets::plural_suffix(portals.len())
                            )
                        })
                        .unwrap_or_else(|| "doors unread".to_string());
                    let subtitle = format!("platform {} \u{00b7} {doors}", node.platform);
                    let title = format!(
                        "{}{}",
                        if node.platform == chain.start().unwrap_or(0) {
                            "> "
                        } else {
                            ""
                        },
                        node.title
                    );
                    let row = ListRow {
                        icon: Some(Icon::Map),
                        subtitle: Some(subtitle.as_str()),
                        selected: selected == Some(node.platform),
                        tooltip: Some("show this map's flow, doors and quests"),
                        ..ListRow::new(&title)
                    };
                    if widgets::list_row(ui, egui::Id::unique(("campaign_map", node.platform)), row)
                        .clicked()
                    {
                        clicked = Some(node.platform);
                    }
                }
                if let Some(tutorial) = &chain.tutorial {
                    ui.add_space(style::SPACE_2);
                    ui.label(
                        egui::RichText::new("Hidden start")
                            .small()
                            .strong()
                            .color(theme.mute),
                    );
                    let doors = tutorial
                        .portals
                        .as_ref()
                        .map(|portals| {
                            format!(
                                "{} door{}",
                                portals.len(),
                                crate::ui::widgets::plural_suffix(portals.len())
                            )
                        })
                        .unwrap_or_else(|| "doors unread".to_string());
                    let subtitle = format!("platform {} \u{00b7} {doors}", tutorial.platform);
                    let row = ListRow {
                        icon: Some(Icon::Map),
                        subtitle: Some(subtitle.as_str()),
                        selected: selected == Some(tutorial.platform),
                        tooltip: Some("the hidden start slot (PLAY-01-06), not a chain node"),
                        ..ListRow::new(&tutorial.title)
                    };
                    if widgets::list_row(
                        ui,
                        egui::Id::unique(("campaign_map", tutorial.platform)),
                        row,
                    )
                    .clicked()
                    {
                        clicked = Some(tutorial.platform);
                    }
                }
            });
    }
    if let Some(platform) = clicked {
        state.select_map(platform);
    }
}

/// The Dialogs view's list: the selected map's NPCs, by NPC id.
fn dialog_list(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    let theme = style::theme(ui.ctx());
    let Some(scripts) = state.scripts() else {
        ui.label(
            egui::RichText::new("Pick a map in the Maps view: a dialog lives in its scripts")
                .small()
                .color(theme.mute),
        );
        return;
    };
    if scripts.dialogs.is_empty() {
        ui.label(
            egui::RichText::new("This map's scripts declare no OnBeginDialog handler")
                .small()
                .color(theme.mute),
        );
    }
    let selected = state.npc;
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .id_salt("campaign_dialog_list")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for dialog in &scripts.dialogs {
                let subtitle = format!(
                    "{} handler{}",
                    dialog.handlers.len(),
                    crate::ui::widgets::plural_suffix(dialog.handlers.len())
                );
                let title = format!("NPC {}", dialog.npc);
                let row = ListRow {
                    icon: Some(Icon::Book),
                    subtitle: Some(subtitle.as_str()),
                    selected: selected == Some(dialog.npc),
                    tooltip: Some("show this NPC's dialog tree"),
                    ..ListRow::new(&title)
                };
                if widgets::list_row(ui, egui::Id::unique(("campaign_npc", dialog.npc)), row)
                    .clicked()
                {
                    clicked = Some(dialog.npc);
                }
            }
        });
    if let Some(npc) = clicked {
        state.npc = Some(npc);
        state.quest = None;
        state.quest_form = None;
        state.dialog_handler = 0;
        state.dialog_notice = None;
    }
}

/// The Texts view's list: the ids, filtered by the search and the missing-translation switch.
fn text_list(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    let theme = style::theme(ui.ctx());
    let Some(data) = state.data.as_ref() else {
        return;
    };
    let search_edit =
        crate::ui::widgets::search_field(ui, &mut state.text_search, "Find a text id or a word");
    if state.focus_text_search {
        search_edit.request_focus();
        state.focus_text_search = false;
    }
    widgets::checkbox(
        ui,
        true,
        &mut state.missing_only,
        "Only the texts not yet translated",
    );
    let missing = data.missing_translations();
    let mut ids: Vec<u16> = if state.missing_only {
        missing.clone()
    } else {
        data.texts.keys().copied().collect()
    };
    let needle = state.text_search.trim();
    if !needle.is_empty() {
        ids.retain(|id| {
            id.to_string() == needle
                || data.texts.get(id).is_some_and(|rows| {
                    rows.iter()
                        .any(|row| crate::ui::widgets::search_matches(needle, &row.content))
                })
        });
    }
    ids.sort_unstable();
    let picked = state.text_pick;
    let mut clicked = None;
    egui::ScrollArea::vertical()
        .id_salt("campaign_text_list")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for id in ids.iter().take(TEXT_LIST_LIMIT) {
                let preview = data
                    .texts
                    .get(id)
                    .and_then(|rows| rows.iter().find(|row| !row.content.is_empty()))
                    .map(|row| row.content.chars().take(48).collect::<String>())
                    .unwrap_or_default();
                let untranslated = data.untranslated(*id, state.language);
                let title = format!("Text {id}");
                let row = ListRow {
                    icon: Some(Icon::Book),
                    subtitle: Some(preview.as_str()),
                    selected: picked == Some(*id),
                    badge: untranslated.then_some(("untranslated", BadgeTone::Warn)),
                    tooltip: Some("show this id in every language"),
                    ..ListRow::new(&title)
                };
                if widgets::list_row(ui, egui::Id::unique(("campaign_text", id)), row).clicked() {
                    clicked = Some(*id);
                }
            }
            if ids.len() > TEXT_LIST_LIMIT {
                ui.label(
                    egui::RichText::new(format!(
                        "showing the first {TEXT_LIST_LIMIT} of {} ids",
                        ids.len()
                    ))
                    .small()
                    .color(theme.mute),
                );
            }
            if ids.is_empty() {
                ui.label(
                    egui::RichText::new("No text id matches the filter")
                        .small()
                        .color(theme.mute),
                );
            }
        });
    if let Some(id) = clicked {
        state.text_pick = Some(id);
    }
}

/// The centre: the view's editor.
fn centre_pane(
    ui: &mut egui::Ui,
    state: &mut CampaignEditState,
    markers: &[crate::project::MapMarker],
) {
    let caption = match state.view {
        View::Maps => state
            .map
            .and_then(|platform| state.data.as_ref().map(|data| data.map_title(platform))),
        View::Quests => state
            .quest_ui
            .platform
            .and_then(|platform| state.data.as_ref().map(|data| data.map_title(platform))),
        View::Dialogs => state
            .npc
            .map(|npc| format!("NPC {npc} on the selected map")),
        View::Texts => state.text_pick.map(|id| format!("text id {id}")),
    };
    let icon = match state.view {
        View::Maps => Icon::Map,
        View::Quests | View::Texts => Icon::Book,
        View::Dialogs => Icon::Campaign,
    };
    widgets::pane(
        ui,
        PaneSide::Centre,
        Some(icon),
        state.view.title(),
        caption.as_deref(),
        |ui| {
            let Some(data) = state.data.as_ref() else {
                return;
            };
            match state.view {
                View::Maps => {
                    let chain = state.chains.get_mut(state.campaign);
                    egui::ScrollArea::vertical()
                        .id_salt("campaign_flow")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            crate::campaign::quest_view::show_progression(
                                ui,
                                &mut state.quest_ui,
                                data,
                                chain,
                                state.language,
                            );
                        });
                }
                View::Quests => {
                    if state.quest_ui.platform.is_none() {
                        if let Some(platform) = state.map {
                            state.quest_ui.open(data, platform);
                        }
                    }
                    let language = state.language;
                    let mut action = None;
                    egui::ScrollArea::vertical()
                        .id_salt("campaign_quest_detail")
                        .auto_shrink([false, false])
                        .show(ui, |ui| {
                            action = crate::campaign::quest_view::quest_detail_pane(
                                ui,
                                &mut state.quest_ui,
                                data,
                                language,
                                markers,
                            );
                        });
                    if let Some(action) = action {
                        use crate::campaign::quest_view::QuestDetailAction;
                        match action {
                            QuestDetailAction::EditTitle(id) => start_quest_draft(state, id, false),
                            QuestDetailAction::EditDetail(id) => start_quest_draft(state, id, true),
                        }
                    }
                    // The quest form's "Pick on map" (EDAUD-23): the shell arms the one-click
                    // cell pick and shows the Map tab.
                    if let Some((quest, index)) = state.quest_ui.pick_request.take() {
                        state.ask_cell_pick(PickTarget::QuestReach(quest, index));
                    }
                }
                View::Dialogs => {
                    egui::ScrollArea::vertical()
                        .id_salt("campaign_dialog_tree")
                        .auto_shrink([false, false])
                        .show(ui, |ui| dialog_tree(ui, state));
                }
                View::Texts => {
                    egui::ScrollArea::vertical()
                        .id_salt("campaign_text_detail")
                        .auto_shrink([false, false])
                        .show(ui, |ui| text_detail(ui, state));
                }
            }
        },
    );
}

/// The inspector: the row editor of what the centre shows.
fn inspector_pane(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    let (title, caption) = match state.view {
        View::Maps => ("Map", Some("doors and chain".to_string())),
        View::Quests => ("This quest's entry", Some("quest table".to_string())),
        View::Dialogs => (
            "Dialog structure",
            state.npc.map(|npc| format!("NPC {npc}")),
        ),
        View::Texts => ("New text", Some("text table".to_string())),
    };
    widgets::pane(
        ui,
        PaneSide::Inspector,
        Some(Icon::Info),
        title,
        caption.as_deref(),
        |ui| {
            egui::ScrollArea::vertical()
                .id_salt(("campaign_inspector", state.view.label()))
                .auto_shrink([false, false])
                .show(ui, |ui| match state.view {
                    View::Maps => chain_panel(ui, state),
                    View::Quests => {
                        draft_editor(ui, state);
                        if state.quest_form.is_none() {
                            // Where this quest lives; the Save reminder is the header badge's
                            // (EDAUD-37: one reminder per page).
                            ui.label(
                                egui::RichText::new(
                                    "This quest lives in the map's book; its quest-table \
                                     row's numbers can be edited here afterwards.",
                                )
                                .small()
                                .color(style::theme(ui.ctx()).mute),
                            );
                        }
                        quest_form_editor(ui, state);
                        quest_findings(ui, state);
                    }
                    View::Dialogs => {
                        let handlers = match state.detail() {
                            Detail::Npc { handlers, .. } => handlers,
                            _ => Vec::new(),
                        };
                        if let Some(npc) = state.npc {
                            dialog_structure_editor(ui, state, npc, &handlers);
                        } else {
                            ui.label(
                                egui::RichText::new("Pick an NPC in the list")
                                    .small()
                                    .color(style::theme(ui.ctx()).mute),
                            );
                        }
                    }
                    View::Texts => {
                        text_row_editor(ui, state);
                        draft_editor(ui, state);
                    }
                });
        },
    );
}

/// The selected quest's findings, red (blocks the Save) and yellow (a warning).
fn quest_findings(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    let Some(data) = state.data.as_ref() else {
        return;
    };
    let Some(id) = state.quest_ui.selected else {
        return;
    };
    let findings = state.quest_ui.findings(data);
    let rows: Vec<&crate::campaign::quest::Finding> = findings
        .iter()
        .filter(|finding| finding.quest == id)
        .collect();
    if rows.is_empty() {
        return;
    }
    ui.separator();
    for finding in rows {
        let colour = if finding.error {
            style::EMBER_FORGE.error
        } else {
            style::EMBER_FORGE.warn
        };
        ui.colored_label(
            colour,
            format!(
                "{} {}",
                if finding.error { "Problem:" } else { "Note:" },
                finding.text
            ),
        );
    }
}

/// The dialog tree of the selected NPC: its handlers, lines and quest steps.
fn dialog_tree(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    let theme = style::theme(ui.ctx());
    let Detail::Npc { npc, handlers } = state.detail() else {
        ui.label(
            egui::RichText::new("Pick an NPC in the list to see its conversation")
                .small()
                .color(theme.mute),
        );
        return;
    };
    ui.label(
        egui::RichText::new(format!(
            "npc {npc}: {} handler{}",
            handlers.len(),
            crate::ui::widgets::plural_suffix(handlers.len())
        ))
        .small()
        .color(theme.mute),
    );
    if handlers.is_empty() {
        ui.label(
            egui::RichText::new("no handler for this npc")
                .small()
                .color(theme.mute),
        );
    }
    let selected = state.draft.as_ref().map(|draft| draft.edit.text_id);
    let mut clicked_tag = None;
    for handler in &handlers {
        egui::CollapsingHeader::new(handler.head.clone())
            .id_salt(("campaign_handler", handler.id))
            .default_open(true)
            .show(ui, |ui| {
                for line in &handler.lines {
                    let label = format!("{} {}: {}", line.kind.label(), line.tag, line.text);
                    if line.tag.is_empty() {
                        ui.label(egui::RichText::new(label).weak());
                    } else if ui
                        .selectable_label(selected.is_some() && selected == line.text_id, label)
                        .clicked()
                    {
                        clicked_tag = Some(line.tag.clone());
                    }
                }
                for step in &handler.steps {
                    ui.label(egui::RichText::new(step.clone()).small().weak());
                }
                if handler.ends {
                    ui.label(egui::RichText::new("EndDialog()").small().weak());
                }
            });
    }
    if let Some(tag) = clicked_tag {
        start_line_draft(state, &tag);
    }
    if let Some(error) = &state.error {
        ui.colored_label(theme.error, error);
    }
    if let Some(notice) = &state.dialog_notice {
        ui.label(egui::RichText::new(notice).weak());
    }
}

/// The Texts centre: the picked id in every language, then its draft editor.
fn text_detail(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    let theme = style::theme(ui.ctx());
    let Some(data) = state.data.as_ref() else {
        return;
    };
    let languages = data.languages();
    let Some((id, rows)) = state
        .text_pick
        .and_then(|id| data.texts.get(&id).map(|rows| (id, rows.clone())))
    else {
        ui.label(
            egui::RichText::new(
                "Pick a text id in the list to see it in every language. A text the game's \
                 language lacks reads \"untranslated\".",
            )
            .small()
            .color(theme.mute),
        );
        return;
    };
    ui.label(
        egui::RichText::new(format!("text id {id}"))
            .strong()
            .size(style::HEADING),
    );
    egui::Grid::new("campaign-text-languages")
        .num_columns(2)
        .spacing([12.0, 6.0])
        .show(ui, |ui| {
            for language in &languages {
                ui.label(
                    egui::RichText::new(crate::ui::language_name(usize::from(*language)))
                        .color(theme.mute),
                );
                match rows.iter().find(|row| row.language == *language) {
                    Some(row) if !row.content.is_empty() => {
                        ui.label(row.content.as_str());
                    }
                    _ => {
                        ui.label(
                            egui::RichText::new("untranslated")
                                .italics()
                                .color(theme.accent),
                        );
                    }
                }
                ui.end_row();
            }
        });
    ui.add_space(style::SPACE_2);
    draft_editor(ui, state);
}

/// The loaded state's counts and the last answer.
fn status_line(ui: &mut egui::Ui, state: &CampaignEditState) {
    let theme = style::theme(ui.ctx());
    if let Some(error) = &state.error {
        ui.colored_label(theme.error, error);
    }
    let Some(data) = &state.data else {
        return;
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(format!(
                "{} maps, {} portals, {} quests, {} text ids",
                data.platforms.len(),
                data.portals.len(),
                data.quests.len(),
                data.texts.len()
            ))
            .small()
            .color(theme.mute),
        );
        for note in &data.notes {
            ui.colored_label(theme.accent, note);
        }
        if let Some(notice) = &state.notice {
            ui.label(egui::RichText::new(notice).small().color(theme.mute));
        }
    });
}

/// The chain inspector: a section picker over the selected map's doors and what carries over, the
/// add-a-map form, the unit link form and the new NPC script form.
fn chain_panel(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    let mut section = state.chain_section;
    ui.horizontal_wrapped(|ui| {
        widgets::segmented(ui, &mut section, &ChainSection::ALL, |s| {
            s.label().to_string()
        });
    });
    state.chain_section = section;
    ui.add_space(style::SPACE_1);
    match section {
        ChainSection::Doors => doors_panel(ui, state),
        ChainSection::AddMap => add_map_form(ui, state),
        ChainSection::LinkUnit => link_unit_form(ui, state),
        ChainSection::NewScript => new_script_form(ui, state),
    }
}

/// The selected map's doors and what carries over a map change.
fn doors_panel(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    let mut notes = Vec::new();
    if let Some(node) = state.map_node() {
        let platform = node.platform;
        ui.monospace(node.file.clone());
        match &node.portals {
            None => {
                ui.label(egui::RichText::new("the map is not read yet").weak());
            }
            Some(portals) if portals.is_empty() => {
                ui.label(egui::RichText::new("no portal record").weak());
            }
            Some(portals) => {
                for portal in portals {
                    let to = portal
                        .to_title
                        .clone()
                        .or_else(|| portal.to_platform.map(|p| format!("platform {p}")))
                        .unwrap_or_else(|| "unresolved".to_string());
                    let arrival = portal
                        .arrival
                        .map(|(x, y)| format!(" -> ({x},{y})"))
                        .unwrap_or_default();
                    let text = format!(
                        "{} ({},{}) {} -> {}{}{}",
                        portal.portal_id,
                        portal.cell.0,
                        portal.cell.1,
                        portal.angle,
                        to,
                        arrival,
                        if portal.is_self(platform) {
                            "  (same map)"
                        } else {
                            ""
                        }
                    );
                    ui.label(text);
                }
            }
        }
        if let Some(chain) = state.chains.get(state.campaign) {
            notes.clone_from(&chain.notes);
        }
    }
    for note in &notes {
        ui.colored_label(crate::ui::style::EMBER_FORGE.accent, note);
    }
    ui.separator();
    egui::CollapsingHeader::new("What carries over a map change")
        .id_salt("campaign_carryover")
        .show(ui, |ui| {
            for (what, rule) in crate::campaign::chain::CARRYOVER {
                ui.label(egui::RichText::new(what).strong());
                ui.label(egui::RichText::new(rule).small().weak());
            }
            ui.label(
                egui::RichText::new("The campaign editor shows these; it does not edit them.")
                    .small()
                    .weak(),
            );
        });
}

/// "Add a map to the chain": the platform row and the portal row.
fn add_map_form(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    ui.label(egui::RichText::new("Add a map to the chain").small().weak());
    // The fields share the inspector's width with their labels, so no field is cut at the
    // window's edge when the pane is narrow (EDT-14's layout row).
    let field = (ui.available_width() - 100.0).clamp(80.0, 130.0);
    egui::Grid::new("campaign-add-map")
        .num_columns(2)
        .spacing([6.0, 4.0])
        .show(ui, |ui| {
            let row = |ui: &mut egui::Ui, label: &str, value: &mut String| {
                ui.label(label);
                ui.add(crate::ui::widgets::line_edit(value).desired_width(field));
                ui.end_row();
            };
            row(ui, "Folder", &mut state.add.campaign);
            row(ui, "Platform", &mut state.add.platform);
            row(ui, "Map stem", &mut state.add.stem);
            // The chain's maps, by the name the view shows: a choice, with a typed field beside
            // it for a map the chain could not read (EDAUD-23).
            ui.label("From map");
            let chain = state.chains.get(state.campaign);
            let maps: Vec<(u32, String)> = chain
                .map(|chain| {
                    chain
                        .maps
                        .iter()
                        .map(|map| (map.platform, format!("{} ({})", map.title, map.platform)))
                        .collect()
                })
                .unwrap_or_default();
            let mut from = state.add.from_platform.trim().parse::<u32>().ok();
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("campaign-add-from-map")
                    .selected_text(
                        from.map(|platform| {
                            maps.iter()
                                .find(|(p, _)| *p == platform)
                                .map(|(_, label)| label.clone())
                                .unwrap_or_else(|| format!("platform {platform}"))
                        })
                        .unwrap_or_else(|| "choose the from map".to_string()),
                    )
                    .show_ui(ui, |ui| {
                        for (platform, label) in &maps {
                            ui.selectable_value(&mut from, Some(*platform), label);
                        }
                    });
                // The typed field keeps the form usable when the chain has no list (a map
                // whose platform row the chain did not read yet).
                ui.add(
                    crate::ui::widgets::line_edit(&mut state.add.from_platform)
                        .desired_width(field)
                        .hint_text("platform number"),
                );
            });
            if let Some(platform) = from {
                if state.add.from_platform.trim() != platform.to_string() {
                    state.add.from_platform = platform.to_string();
                }
            }
            ui.end_row();
            // The from-map's portals, once its file was read: the id and its cell arrive
            // together (EDAUD-23). A map whose portals could not be read still adds: the id
            // and its cell are typed instead.
            ui.label("Portal id");
            let portals: Vec<(u16, (u16, u16), String)> = from
                .and_then(|platform| chain.and_then(|chain| chain.map(platform)))
                .and_then(|map| map.portals.clone())
                .map(|portals| {
                    portals
                        .iter()
                        .map(|portal| {
                            (
                                portal.portal_id,
                                portal.cell,
                                portal
                                    .to_title
                                    .clone()
                                    .unwrap_or_else(|| "no destination row".to_string()),
                            )
                        })
                        .collect()
                })
                .unwrap_or_default();
            let mut portal_id = state.add.portal_id.trim().parse::<u16>().ok();
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt("campaign-add-portal")
                    .selected_text(
                        portal_id
                            .map(|id| {
                                portals
                                    .iter()
                                    .find(|(p, _, _)| *p == id)
                                    .map(|(id, cell, title)| {
                                        format!("portal {id} at {},{} - {title}", cell.0, cell.1)
                                    })
                                    .unwrap_or_else(|| format!("portal {id}"))
                            })
                            .unwrap_or_else(|| {
                                if portals.is_empty() {
                                    "the portals were not read: type the id".to_string()
                                } else {
                                    "choose the portal".to_string()
                                }
                            }),
                    )
                    .show_ui(ui, |ui| {
                        for (id, cell, title) in &portals {
                            if ui
                                .selectable_label(
                                    portal_id == Some(*id),
                                    format!("portal {id} at {},{} - {title}", cell.0, cell.1),
                                )
                                .clicked()
                            {
                                portal_id = Some(*id);
                            }
                        }
                    });
                ui.add(
                    crate::ui::widgets::line_edit(&mut state.add.portal_id)
                        .desired_width(field)
                        .hint_text("portal id"),
                );
            });
            if let Some((id, cell, _)) = portal_id.and_then(|id| {
                portals
                    .iter()
                    .find(|(p, _, _)| *p == id)
                    .map(|(id, cell, title)| (*id, *cell, title.clone()))
            }) {
                // A chosen portal names its own cell: the form's cell fields follow it.
                if state.add.portal_id.trim() != id.to_string() {
                    state.add.portal_id = id.to_string();
                }
                if state.add.portal_x.trim() != cell.0.to_string() {
                    state.add.portal_x = cell.0.to_string();
                }
                if state.add.portal_y.trim() != cell.1.to_string() {
                    state.add.portal_y = cell.1.to_string();
                }
            }
            ui.end_row();
            let pair = |ui: &mut egui::Ui, label: &str, x: &mut String, y: &mut String| {
                ui.label(label);
                ui.horizontal(|ui| {
                    let half = (field - ui.spacing().item_spacing.x) / 2.0;
                    ui.add(
                        crate::ui::widgets::line_edit(x)
                            .desired_width(half)
                            .hint_text("x"),
                    );
                    ui.add(
                        crate::ui::widgets::line_edit(y)
                            .desired_width(half)
                            .hint_text("y"),
                    );
                });
                ui.end_row();
            };
            pair(
                ui,
                "Arrival x, y",
                &mut state.add.arrival_x,
                &mut state.add.arrival_y,
            );
            pair(
                ui,
                "Portal cell x, y",
                &mut state.add.portal_x,
                &mut state.add.portal_y,
            );
        });
    ui.horizontal_wrapped(|ui| {
        // The portal's cell is where the from-map's portal object stands: a click on that map
        // knows it (EDAUD-23). The from-map has to be the open map.
        if ui
            .button("Pick the portal cell on the map")
            .on_hover_text(
                "Shows the Map tab; the next click's cell becomes the portal's cell. Open the \
                 from-map first.",
            )
            .clicked()
        {
            state.ask_cell_pick(PickTarget::AddPortalCell);
        }
    });
    ui.horizontal_wrapped(|ui| {
        if ui.button("Add the map to the chain").clicked() {
            add_map(state);
        }
        if ui
            .button("First map of a new campaign")
            .on_hover_text(
                "Writes the map's platform row only (folder, platform and map stem): the player starts there.",
            )
            .clicked()
        {
            start_campaign(state);
        }
    });
}

/// "Link a placed unit": the Map tab's inspector sets a placed unit's NPC id and side, and the
/// map's one Save writes them with its terrain and placements (EDAUD-22/03).
fn link_unit_form(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    ui.label(
        egui::RichText::new("Link a placed unit to a script or a clan")
            .small()
            .weak(),
    );
    ui.label(
        egui::RichText::new(
            "A unit's NPC id is what quests and dialogs name it by; its side is an NPC clan. \
             The Map tab's inspector sets both on the unit you select (Story character), and \
             the map's Save writes them together with its terrain and placements.",
        )
        .small()
        .weak(),
    );
    if ui
        .button("Select the unit on the map")
        .on_hover_text(
            "Shows the Map tab; the selected unit's NPC id and side are in the inspector",
        )
        .clicked()
    {
        state.ask_select_on_map();
    }
}

/// "New NPC script" for the selected map.
fn new_script_form(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    ui.label(
        egui::RichText::new("New NPC script (for the selected map)")
            .small()
            .weak(),
    );
    let wide = (ui.available_width() - 140.0).clamp(60.0, 250.0);
    let narrow = (ui.available_width() - 140.0).clamp(60.0, 130.0);
    egui::Grid::new("campaign-new-npc")
        .num_columns(2)
        .spacing([6.0, 4.0])
        .show(ui, |ui| {
            let row = |ui: &mut egui::Ui, label: &str, value: &mut String, width: f32| {
                ui.label(label);
                ui.add(crate::ui::widgets::line_edit(value).desired_width(width));
                ui.end_row();
            };
            row(ui, "NPC id", &mut state.add.new_npc, narrow);
            row(ui, "First line tag", &mut state.add.new_tag, narrow);
            row(ui, "First line text", &mut state.add.new_text, wide);
        });
    if ui.button("Create the NPC's script").clicked() {
        new_npc_script(state);
    }
}

/// What waits for Save at each path now: the "before" side of a written file's undo step.
fn snapshot_files(paths: &[PathBuf]) -> FileSnapshot {
    paths
        .iter()
        .map(|path| (path.clone(), crate::staged::read(path)))
        .collect()
}

/// The files whose bytes moved since [`snapshot_files`], as an undo step's bytes.
fn changed_files(before: FileSnapshot) -> Vec<FileStep> {
    before
        .into_iter()
        .filter_map(|(path, before)| {
            let after = crate::staged::read(&path);
            (before != after).then_some(FileStep {
                path,
                before,
                after,
            })
        })
        .collect()
}

/// The overlay files the chain forms write: `data/2052.json` and `data/2053.json` in the mod.
fn chain_files(mod_dir: &Path) -> Vec<PathBuf> {
    [
        crate::campaign::data::PLATFORMS,
        crate::campaign::data::PORTALS,
    ]
    .into_iter()
    .map(|chunk| {
        mod_dir
            .join(sf_mod::OVERLAY_DIR)
            .join(sf_mod::TextOverlay::file_name(chunk))
    })
    .collect()
}

/// Write the first map of a campaign of the mod's own.
fn start_campaign(state: &mut CampaignEditState) {
    let Some(mod_dir) = state.mod_dir() else {
        state.error = Some("no mod folder to write into".to_string());
        return;
    };
    let start = (|| -> Result<ChainStart, String> {
        Ok(ChainStart {
            campaign: state.add.campaign.trim().to_string(),
            platform: typed_number(&state.add.platform, "platform")?,
            stem: state.add.stem.trim().to_string(),
        })
    })();
    let start = match start {
        Ok(start) => start,
        Err(e) => {
            state.error = Some(e);
            return;
        }
    };
    let before = snapshot_files(&chain_files(&mod_dir));
    let edit_before = state.edit_state();
    let Some(data) = state.data.take() else {
        return;
    };
    let written = start.write(&data, &mod_dir);
    state.data = Some(data);
    match written {
        Ok(files) => {
            let names: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
            let changed = changed_files(before);
            if !changed.is_empty() {
                state.push_step(
                    format!(
                        "start campaign \u{201c}{}\u{201d} on map \u{201c}{}\u{201d} (platform {})",
                        start.campaign, start.stem, start.platform
                    ),
                    "chain",
                    edit_before,
                    changed,
                );
            }
            state.notice = Some(format!(
                "staged {}. Save the map as map/{}/{}.map in the mod, and write campaign.json under Mod settings",
                names.join(", "),
                start.campaign,
                start.stem
            ));
            state.error = None;
        }
        Err(e) => state.error = Some(e),
    }
}

/// Create the dialog script of a new NPC on the selected map.
fn new_npc_script(state: &mut CampaignEditState) {
    let Some(platform) = state.map else {
        state.error = Some("select a map first".to_string());
        return;
    };
    let npc = match typed_number(&state.add.new_npc, "NPC id") {
        Ok(npc) => npc,
        Err(e) => {
            state.error = Some(e);
            return;
        }
    };
    let line = NewLine::say(state.add.new_tag.trim(), state.add.new_text.trim());
    let Some(data) = state.data.as_ref() else {
        return;
    };
    let Some(mod_dir) = data.mod_dir.clone() else {
        state.error =
            Some("the project has no mod folder; a new script needs one to go into".to_string());
        return;
    };
    let path = mod_dir
        .join("script")
        .join(format!("p{platform}"))
        .join(format!("n{npc}.lua"));
    let before = snapshot_files(std::slice::from_ref(&path));
    let edit_before = state.edit_state();
    match dialog::create_script(data, platform, npc, line) {
        Ok(done) => {
            let changed = changed_files(before);
            if !changed.is_empty() {
                state.push_step(
                    format!("npc {npc}: new dialog script (platform {platform})"),
                    "chain",
                    edit_before,
                    changed,
                );
            }
            state.notice = Some(format!(
                "staged {} with the NPC's first line (Save writes it)",
                done.file.display()
            ));
            state.error = None;
            refresh_scripts(state);
        }
        Err(e) => state.error = Some(e),
    }
}

/// A u32 typed into the form, or the field's name in the error.
fn typed_number(value: &str, name: &str) -> Result<u32, String> {
    value
        .trim()
        .parse::<u32>()
        .map_err(|_| format!("{name} is not a number"))
}

fn typed_u16(value: &str, name: &str) -> Result<u16, String> {
    u16::try_from(typed_number(value, name)?).map_err(|_| format!("{name} is above 65535"))
}

/// Read the form, write `data/2052.json` and `data/2053.json`, and say what is still missing.
fn add_map(state: &mut CampaignEditState) {
    let Some(mod_dir) = state.mod_dir() else {
        state.error = Some("no mod folder to write into".to_string());
        return;
    };
    let add = (|| -> Result<ChainAdd, String> {
        Ok(ChainAdd {
            campaign: state.add.campaign.trim().to_string(),
            platform: typed_number(&state.add.platform, "platform")?,
            stem: state.add.stem.trim().to_string(),
            from_platform: typed_number(&state.add.from_platform, "from map")?,
            portal_id: typed_u16(&state.add.portal_id, "portal id")?,
            arrival: (
                typed_u16(&state.add.arrival_x, "arrival x")?,
                typed_u16(&state.add.arrival_y, "arrival y")?,
            ),
        })
    })();
    let add = match add {
        Ok(add) => add,
        Err(e) => {
            state.error = Some(e);
            return;
        }
    };
    let Some(data) = state.data.take() else {
        return;
    };
    // The two data rows and, when the form names the portal's cell, the source map's file.
    let mut touched = chain_files(&mod_dir);
    if let Some(path) = portal_source_path(&data, &add, &mod_dir) {
        touched.push(path);
    }
    let before = snapshot_files(&touched);
    let edit_before = state.edit_state();
    let written = add.write(&data, &mod_dir);
    state.data = Some(data);
    match written {
        Ok(files) => {
            let names: Vec<String> = files.iter().map(|p| p.display().to_string()).collect();
            let linked = link_portal_of(state, &add, &mod_dir);
            let linked = match linked {
                Ok(text) => text,
                Err(missing) => format!("Still missing: {missing}"),
            };
            let changed = changed_files(before);
            if !changed.is_empty() {
                state.push_step(
                    format!(
                        "chain: add map \u{201c}{}\u{201d} (platform {})",
                        add.file(),
                        add.platform
                    ),
                    "chain",
                    edit_before,
                    changed,
                );
            }
            state.notice = Some(format!("staged {}. {linked}", names.join(", ")));
            state.error = None;
        }
        Err(e) => state.error = Some(e),
    }
}

/// The source map file the add form's portal cell names, when table 2052 knows its platform.
fn portal_source_path(data: &CampaignData, add: &ChainAdd, mod_dir: &Path) -> Option<PathBuf> {
    let from = data.platforms.get(&add.from_platform)?;
    let rel = format!("map/{}.map", from.file.replace('\\', "/"));
    crate::package::validate::resolve_inside(mod_dir, &rel).ok()
}

/// Put the new portal's id into the source map's file of the mod, when the form names the portal's
/// cell; otherwise (or when that file is not in the mod yet) say what is left to do.
fn link_portal_of(
    state: &CampaignEditState,
    add: &ChainAdd,
    mod_dir: &std::path::Path,
) -> Result<String, String> {
    let missing = add.unwritten().join("; ");
    let (x, y) = (state.add.portal_x.trim(), state.add.portal_y.trim());
    if x.is_empty() || y.is_empty() {
        return Err(missing);
    }
    let cell = (
        typed_u16(x, "portal cell x").map_err(|e| format!("{e}; {missing}"))?,
        typed_u16(y, "portal cell y").map_err(|e| format!("{e}; {missing}"))?,
    );
    let data = state.data.as_ref().ok_or_else(|| missing.clone())?;
    let from = data
        .platforms
        .get(&add.from_platform)
        .ok_or_else(|| missing.clone())?;
    let rel = format!("map/{}.map", from.file.replace('\\', "/"));
    let path = crate::package::validate::resolve_inside(mod_dir, &rel)
        .map_err(|e| format!("{e}; {missing}"))?;
    let bytes = crate::staged::read(&path)
        .ok_or_else(|| format!("save the source map as {rel} in the mod first; {missing}"))?;
    let patched =
        link::set_portal_id(&bytes, cell, add.portal_id).map_err(|e| format!("{e}; {missing}"))?;
    crate::script::buffer::write_atomic(&path, &patched)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(format!(
        "staged portal {} on {},{} of {rel} (Save writes the map)",
        add.portal_id, cell.0, cell.1
    ))
}

/// How many ids the text browser lists at once; the rest are reached by the filter.
const TEXT_LIST_LIMIT: usize = 200;

/// The new text row form: a free id, a tag, the text in the shown language. Written as a 2016
/// row set, so the id gets one row per language the table carries.
fn text_row_editor(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    if state.data.is_none() {
        return;
    }
    ui.separator();
    egui::CollapsingHeader::new("New text")
        .id_salt("campaign_new_text")
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new(
                    "One row per language the table carries, each with this text. A dialog \
                     line finds its text by the tag, a quest text by its id.",
                )
                .small()
                .weak(),
            );
            let mut form = state.text_row.clone();
            egui::Grid::new("campaign-text-row")
                .num_columns(2)
                .spacing([6.0, 4.0])
                .show(ui, |ui| {
                    ui.label("Id");
                    ui.add(crate::ui::widgets::line_edit(&mut form.id).desired_width(90.0));
                    ui.end_row();
                    ui.label("Tag");
                    ui.add(
                        crate::ui::widgets::line_edit(&mut form.tag)
                            .desired_width(220.0)
                            .hint_text("a dialog tag, or empty for a quest text"),
                    );
                    ui.end_row();
                    ui.label(format!(
                        "Text ({})",
                        crate::ui::language_name(usize::from(state.language))
                    ));
                    ui.vertical(|ui| {
                        ui.add(
                            egui::TextEdit::multiline(&mut form.text)
                                .desired_rows(3)
                                .desired_width(f32::INFINITY),
                        );
                        ui.label(
                            egui::RichText::new("Same text in all languages until translated")
                                .small()
                                .weak(),
                        );
                    });
                    ui.end_row();
                });
            let mut next_id = false;
            ui.horizontal_wrapped(|ui| {
                if ui.button("Next free id").clicked() {
                    next_id = true;
                }
                ui.label(
                    egui::RichText::new("the one Save writes it (Ctrl+S)")
                        .small()
                        .weak(),
                );
            });
            state.text_row = form.clone();
            if next_id {
                if let Some(data) = state.data.as_ref() {
                    state.text_row.id = NewText::free_ids(data, 1)
                        .first()
                        .map(u16::to_string)
                        .unwrap_or_default();
                }
            }
        });
}

/// Write the form as a 2016 row set in the mod folder. `false` when the form was refused.
fn write_text_row(state: &mut CampaignEditState, form: &TextRowForm) -> bool {
    let Some(mod_dir) = state.mod_dir() else {
        state.error = Some("no mod folder to write into".to_string());
        return false;
    };
    let text = (|| -> Result<NewText, String> {
        Ok(NewText {
            text_id: typed_u16(&form.id, "id")?,
            tag: form.tag.trim().to_string(),
            text: form.text.clone(),
            language: state.language,
        })
    })();
    let text = match text {
        Ok(text) => text,
        Err(e) => {
            state.error = Some(e);
            return false;
        }
    };
    let Some(data) = state.data.take() else {
        return false;
    };
    let written = write_new_texts(&data, std::slice::from_ref(&text), &mod_dir);
    state.data = Some(data);
    match written {
        Ok(path) => {
            state.notice = Some(format!(
                "queued {} (text id {} in every language; load again to see it)",
                path.display(),
                text.text_id
            ));
            state.error = None;
            true
        }
        Err(e) => {
            state.error = Some(e);
            false
        }
    }
}

/// The dialog's structure: pick a handler, move or remove its lines, add a line, add a handler.
///
/// Every write goes into the mod's own copy of the NPC's script
/// (`crate::campaign::dialog`): the install's file is copied there first, then one construct of
/// it is patched and the file is parsed again before it is written (`docs/MODS.md` §4).
fn dialog_structure_editor(
    ui: &mut egui::Ui,
    state: &mut CampaignEditState,
    npc: u32,
    handlers: &[HandlerView],
) {
    ui.separator();
    ui.label(egui::RichText::new("Dialog structure").small().weak());
    ui.label(
        egui::RichText::new(
            "Handlers: OnBeginDialog, OnAnswer{N;}, OnEndDialog. Lines: Say, OfferAnswer, \
             Answer. A write copies the install's script into the mod's script/p<N>/ and \
             re-parses it; every other action and handler stays as it is.",
        )
        .small()
        .weak(),
    );
    if handlers.is_empty() {
        return;
    }
    let slot = state.dialog_handler.min(handlers.len().saturating_sub(1));
    let mut picked = slot;
    let current = handlers
        .get(slot)
        .map(|handler| handler.head.clone())
        .unwrap_or_default();
    widgets::combo(
        ui,
        "campaign_dialog_handler",
        &current,
        ComboWidth::Auto,
        |ui| {
            for handler in handlers {
                if ui
                    .selectable_label(handler.slot == picked, handler.head.clone())
                    .clicked()
                {
                    picked = handler.slot;
                }
            }
        },
    );
    state.dialog_handler = picked;
    let Some(handler) = handlers.get(picked) else {
        return;
    };
    let line_count = handler.lines.len();
    let mut action: Option<DialogStructureAction> = None;
    for (ordinal, line) in handler.lines.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(format!(
                "{ordinal}. {} {}: {}",
                line.kind.label(),
                if line.tag.is_empty() {
                    "-"
                } else {
                    line.tag.as_str()
                },
                line.text
            ));
            if ui.small_button("up").clicked() {
                action = Some(DialogStructureAction::MoveLine {
                    handler: picked,
                    from: ordinal,
                    to: ordinal.saturating_sub(1),
                });
            }
            if ui.small_button("down").clicked() {
                action = Some(DialogStructureAction::MoveLine {
                    handler: picked,
                    from: ordinal,
                    to: ordinal.saturating_add(1),
                });
            }
            if ui.small_button("remove").clicked() {
                action = Some(DialogStructureAction::RemoveLine {
                    handler: picked,
                    line: ordinal,
                });
            }
        });
    }
    let mut form = state.line_form.clone();
    ui.label(egui::RichText::new("Add a line").small().weak());
    egui::Grid::new("campaign-dialog-line")
        .num_columns(2)
        .spacing([6.0, 4.0])
        .show(ui, |ui| {
            ui.label("Kind");
            let mut kind = usize::from(form.kind);
            widgets::combo(
                ui,
                "campaign_line_kind",
                line_kind_at(form.kind).label(),
                ComboWidth::Auto,
                |ui| {
                    for (index, kind_label) in LINE_KINDS.iter().enumerate() {
                        if ui
                            .selectable_label(kind == index, kind_label.label())
                            .clicked()
                        {
                            kind = index;
                        }
                    }
                },
            );
            form.kind = u8::try_from(kind).unwrap_or(0);
            ui.end_row();
            ui.label("Tag");
            ui.add(
                crate::ui::widgets::line_edit(&mut form.tag)
                    .desired_width(200.0)
                    .hint_text("the text table's tag; empty = no text"),
            );
            ui.end_row();
            ui.label("Text");
            ui.add(
                egui::TextEdit::multiline(&mut form.text)
                    .desired_rows(2)
                    .desired_width(f32::INFINITY),
            );
            ui.end_row();
            ui.label("Answer id");
            ui.add(
                crate::ui::widgets::line_edit(&mut form.answer)
                    .desired_width(80.0)
                    .hint_text("OfferAnswer/Answer"),
            );
            ui.end_row();
            ui.label(format!("Before line (0-{line_count}, empty = last)"));
            ui.add(
                crate::ui::widgets::line_edit(&mut form.at)
                    .desired_width(80.0)
                    .hint_text("appended"),
            );
            ui.end_row();
        });
    widgets::checkbox(
        ui,
        true,
        &mut form.write_text,
        "write the text as a new text row when the tag has none",
    );
    if ui.button("Add the line").clicked() {
        action = Some(DialogStructureAction::AddLine);
    }
    // A quest action (QuestBegin, QuestSolve, EndDialog, …) is the handler's Actions entry a
    // dialog needs to move the quest book; it is typed as one Lua call and the write parses the
    // whole script before it lands (EDITOR-CAMPAIGN gap 4).
    ui.add_space(4.0);
    ui.label(egui::RichText::new("Quest action").small().weak());
    let call_width = (ui.available_width() - 40.0).clamp(120.0, 280.0);
    ui.horizontal_wrapped(|ui| {
        ui.label("Call");
        ui.add(
            crate::ui::widgets::line_edit(&mut form.action)
                .desired_width(call_width)
                .hint_text("QuestSolve{QuestId = 9001}"),
        );
    });
    if ui
        .button("Add the action")
        .on_hover_text(
            "Appends the call to this handler's Actions table; an empty call or one the Lua \
             parser refuses writes nothing",
        )
        .clicked()
    {
        action = Some(DialogStructureAction::AddAction);
    }
    state.line_form = form;
    let mut handler_form = state.handler_form.clone();
    ui.separator();
    ui.label(egui::RichText::new("New handler").small().weak());
    egui::Grid::new("campaign-dialog-handler")
        .num_columns(2)
        .spacing([6.0, 4.0])
        .show(ui, |ui| {
            ui.label("Kind");
            let mut kind = usize::from(handler_form.kind);
            widgets::combo(
                ui,
                "campaign_handler_kind",
                handler_kind_at(handler_form.kind).label(),
                ComboWidth::Auto,
                |ui| {
                    for (index, handler_kind) in HANDLER_KINDS.iter().enumerate() {
                        if ui
                            .selectable_label(kind == index, handler_kind.label())
                            .clicked()
                        {
                            kind = index;
                        }
                    }
                },
            );
            handler_form.kind = u8::try_from(kind).unwrap_or(0);
            ui.end_row();
            ui.label("Answer id");
            ui.add(
                crate::ui::widgets::line_edit(&mut handler_form.answer)
                    .desired_width(80.0)
                    .hint_text("OnAnswer only"),
            );
            ui.end_row();
            ui.label("Conditions");
            ui.add(
                crate::ui::widgets::line_edit(&mut handler_form.conditions)
                    .desired_width(f32::INFINITY)
                    .hint_text("raw Lua; empty = always true"),
            );
            ui.end_row();
        });
    ui.label(
        egui::RichText::new("the handler's actions are the line above")
            .small()
            .weak(),
    );
    if ui.button("Add the handler").clicked() {
        action = Some(DialogStructureAction::AddHandler);
    }
    state.handler_form = handler_form;
    if let Some(error) = &state.error {
        ui.colored_label(crate::ui::style::EMBER_FORGE.error, error);
    }
    if let Some(notice) = &state.dialog_notice {
        ui.label(egui::RichText::new(notice).weak());
    }
    if let Some(action) = action {
        apply_dialog_action(state, npc, action, line_count);
    }
}

/// What the dialog structure editor's buttons ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DialogStructureAction {
    RemoveLine {
        handler: usize,
        line: usize,
    },
    MoveLine {
        handler: usize,
        from: usize,
        to: usize,
    },
    AddLine,
    AddAction,
    AddHandler,
}

/// The line the line form describes.
fn new_line_of(form: &LineForm) -> Result<NewLine, String> {
    let answer = if form.answer.trim().is_empty() {
        None
    } else {
        Some(typed_number(&form.answer, "answer id")?)
    };
    Ok(NewLine {
        kind: line_kind_at(form.kind),
        tag: form.tag.trim().to_string(),
        text: form.text.clone(),
        answer_id: answer,
        color: None,
    })
}

/// Write one dialog construction into the mod's script, then read the map's scripts again so the
/// tree shows it. The step is named on the project History and its script bytes are kept, so
/// Ctrl+Z restores them (UX-18).
fn apply_dialog_action(
    state: &mut CampaignEditState,
    npc: u32,
    action: DialogStructureAction,
    line_count: usize,
) {
    let Some(platform) = state.map else {
        state.error =
            Some("no map is selected; a dialog lives in a platform's scripts".to_string());
        return;
    };
    let Some(mod_dir) = state.mod_dir() else {
        state.error = Some("no mod folder to write into".to_string());
        return;
    };
    let Some(data) = state.data.take() else {
        return;
    };
    let target = data.mod_dir.as_ref().map(|dir| {
        dir.join("script")
            .join(format!("p{platform}"))
            .join(format!("n{npc}.lua"))
    });
    let text_file = mod_dir
        .join(sf_mod::OVERLAY_DIR)
        .join(sf_mod::TextOverlay::file_name(2016));
    let edit_before = state.edit_state();
    let before_script = target.as_deref().and_then(crate::staged::read);
    let before_text = crate::staged::read(&text_file);
    let written = (|| -> Result<String, String> {
        let edit = match action {
            DialogStructureAction::RemoveLine { handler, line } => {
                DialogEdit::RemoveLine { handler, line }
            }
            DialogStructureAction::MoveLine { handler, from, to } => {
                DialogEdit::MoveLine { handler, from, to }
            }
            DialogStructureAction::AddLine => {
                let line = new_line_of(&state.line_form)?;
                let at = if state.line_form.at.trim().is_empty() {
                    line_count
                } else {
                    usize::try_from(typed_number(&state.line_form.at, "line")?)
                        .map_err(|_| "the line number is too large".to_string())?
                };
                DialogEdit::AddLine {
                    handler: state.dialog_handler,
                    at,
                    line,
                }
            }
            DialogStructureAction::AddAction => {
                let call = state.line_form.action.trim().to_string();
                if call.is_empty() {
                    return Err("the quest action is empty: type a call such as \
                         QuestSolve{QuestId = 9001}"
                        .to_string());
                }
                DialogEdit::AddAction {
                    handler: state.dialog_handler,
                    call,
                }
            }
            DialogStructureAction::AddHandler => {
                let kind = handler_kind_at(state.handler_form.kind);
                let answer = if state.handler_form.answer.trim().is_empty() {
                    None
                } else {
                    Some(typed_number(&state.handler_form.answer, "answer id")?)
                };
                let mut line = new_line_of(&state.line_form)?;
                if kind == HandlerKind::Begin {
                    // A begin handler's line is the NPC's; a forced answer would be unreachable.
                    line.answer_id = None;
                }
                let lines = if line.tag.is_empty() && line.text.is_empty() {
                    Vec::new()
                } else {
                    vec![line.clone()]
                };
                DialogEdit::AddHandler(NewHandler {
                    kind,
                    answer,
                    conditions: state.handler_form.conditions.trim().to_string(),
                    lines,
                })
            }
        };
        let mut notes = Vec::new();
        // A new line whose tag the text table lacks brings its own 2016 row, so the game shows the
        // text instead of the script's German fallback (DIALOG-01-15).
        if let DialogEdit::AddLine { line, .. } = &edit {
            if state.line_form.write_text
                && !line.tag.is_empty()
                && data.tag_id(&line.tag).is_none()
            {
                if let Some(id) = NewText::free_ids(&data, 1).first().copied() {
                    let text = NewText {
                        text_id: id,
                        tag: line.tag.clone(),
                        text: line.text.clone(),
                        language: state.language,
                    };
                    let path = write_new_texts(&data, std::slice::from_ref(&text), &mod_dir)?;
                    notes.push(format!("text row {id} in {}", path.display()));
                }
            }
        }
        let write = crate::campaign::dialog::write_edit(&data, platform, npc, &edit)?;
        notes.push(format!(
            "wrote {} ({} handler{})",
            write.file.display(),
            write.handlers,
            crate::ui::widgets::plural_suffix(write.handlers)
        ));
        if write.copied {
            notes.push("the install's script was copied into the mod first".to_string());
        }
        Ok(notes.join("; "))
    })();
    state.data = Some(data);
    match written {
        Ok(notice) => {
            let mut files = Vec::new();
            if let Some(target) = target {
                let after = crate::staged::read(&target);
                files.push(FileStep {
                    path: target,
                    before: before_script,
                    after,
                });
            }
            // The text overlay's bytes before and after: a new 2016 row goes back with it.
            let current_text = crate::staged::read(&text_file);
            if before_text != current_text {
                files.push(FileStep {
                    path: text_file,
                    before: before_text,
                    after: current_text,
                });
            }
            let name = match action {
                DialogStructureAction::RemoveLine { .. } => {
                    format!("npc {npc}: remove a dialog line")
                }
                DialogStructureAction::MoveLine { .. } => {
                    format!("npc {npc}: move a dialog line")
                }
                DialogStructureAction::AddLine => format!("npc {npc}: add a dialog line"),
                DialogStructureAction::AddAction => format!("npc {npc}: add a quest action"),
                DialogStructureAction::AddHandler => format!("npc {npc}: add a handler"),
            };
            if !files.is_empty() {
                state.push_step(name, "dialog", edit_before, files);
            }
            state.dialog_notice = Some(notice.clone());
            state.notice = Some(notice);
            state.error = None;
            refresh_scripts(state);
        }
        Err(e) => state.error = Some(e),
    }
}

/// Read the selected map's scripts again (after a script write).
fn refresh_scripts(state: &mut CampaignEditState) {
    if let (Some(data), Some(platform)) = (state.data.as_ref(), state.map) {
        let scripts = scan_platform(data, platform);
        state.scripts.insert(platform, scripts);
    }
}

/// The selected quest's table-2061 row: parent, main flag, text ids and sort order, with add and
/// remove. The quest's state is book state (`QUEST-01-2`) and its rewards are script data, so
/// neither is a field here.
fn quest_form_editor(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    if state.quest_form.is_none() {
        return;
    }
    ui.separator();
    ui.label(egui::RichText::new("This quest's entry").small().weak());
    ui.label(
        egui::RichText::new(
            "A parent of 0 makes it a quest of its own; any other number makes it a step of that \
             quest. The title id and detail id point at its texts. The game's quest book ignores \
             the sort number. A new quest's title and detail texts are saved under free text ids.",
        )
        .small()
        .weak(),
    );
    let mut form = state.quest_form.clone().unwrap_or_default();
    egui::Grid::new("campaign-quest-row")
        .num_columns(2)
        .spacing([6.0, 4.0])
        .show(ui, |ui| {
            ui.label("Id");
            if form.is_new {
                ui.add(crate::ui::widgets::line_edit(&mut form.id).desired_width(120.0));
            } else {
                ui.label(form.id.clone());
            }
            ui.end_row();
            let row = |ui: &mut egui::Ui, label: &str, value: &mut String| {
                ui.label(label);
                ui.add(crate::ui::widgets::line_edit(value).desired_width(120.0));
                ui.end_row();
            };
            row(ui, "Parent", &mut form.parent);
            if form.is_new {
                row(ui, "Title text", &mut form.title_text);
                row(ui, "Detail text", &mut form.detail_text);
            }
            row(ui, "Title id", &mut form.title);
            row(ui, "Detail id", &mut form.detail);
            row(ui, "Sort", &mut form.sort);
            ui.label("Main quest");
            widgets::checkbox(ui, true, &mut form.main, "");
            ui.end_row();
        });
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        if ui.button("New quest").clicked() {
            action = Some(QuestAction::New);
        }
        if !form.is_new && ui.button("Remove quest").clicked() {
            action = Some(QuestAction::Remove);
        }
    });
    if let Some(error) = &state.error {
        ui.colored_label(crate::ui::style::EMBER_FORGE.error, error);
    }
    if let Some(notice) = &state.notice {
        ui.label(egui::RichText::new(notice).weak());
    }
    state.quest_form = Some(form.clone());
    match action {
        Some(QuestAction::New) => {
            let row = state.data.as_ref().map(QuestRow::free).unwrap_or_default();
            state.quest = None;
            state.npc = None;
            state.draft = None;
            state.quest_form = Some(QuestForm::free(row));
            state.error = None;
            state.notice = Some(format!(
                "new quest {}: its title and detail ids must be text rows that already exist",
                row.id
            ));
        }
        Some(QuestAction::Remove) => remove_quest(state, &form),
        None => {}
    }
}

/// What the quest row form's buttons ask for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum QuestAction {
    New,
    Remove,
}

/// The row the form describes, or the field that is not a number.
fn quest_row_of(form: &QuestForm) -> Result<QuestRow, String> {
    Ok(QuestRow {
        id: typed_number(&form.id, "id")?,
        parent: typed_number(&form.parent, "parent")?,
        main: form.main,
        title: typed_u16(&form.title, "title id")?,
        detail: typed_u16(&form.detail, "detail id")?,
        sort: typed_number(&form.sort, "sort")?,
    })
}

/// Write the form's row: an addition on a free key, else the row's fields. A new quest's typed
/// title and detail text become new 2016 rows (one per language) that the row then names.
fn write_quest_form(state: &mut CampaignEditState, form: &QuestForm) {
    let Some(mod_dir) = state.mod_dir() else {
        state.error = Some("no mod folder to write into".to_string());
        return;
    };
    let Some(data) = state.data.take() else {
        return;
    };
    let written = (|| -> Result<String, String> {
        let mut form = form.clone();
        let mut texts: Vec<NewText> = Vec::new();
        if form.is_new {
            let wanted = usize::from(!form.title_text.trim().is_empty())
                + usize::from(!form.detail_text.trim().is_empty());
            let ids = NewText::free_ids(&data, wanted);
            if ids.len() != wanted {
                return Err("the text table has no free id left".to_string());
            }
            let mut ids = ids.into_iter();
            if !form.title_text.trim().is_empty() {
                let Some(id) = ids.next() else {
                    return Err("the text table has no free id left".to_string());
                };
                form.title = id.to_string();
                texts.push(NewText {
                    text_id: id,
                    // The corpus names a quest's title row `quest<id>`; the detail's is untagged.
                    tag: format!("quest{}", form.id.trim()),
                    text: form.title_text.trim().to_string(),
                    language: state.language,
                });
            }
            if !form.detail_text.trim().is_empty() {
                let Some(id) = ids.next() else {
                    return Err("the text table has no free id left".to_string());
                };
                form.detail = id.to_string();
                texts.push(NewText {
                    text_id: id,
                    tag: String::new(),
                    text: form.detail_text.trim().to_string(),
                    language: state.language,
                });
            }
        }
        let pending: Vec<u16> = texts.iter().map(|text| text.text_id).collect();
        let row = quest_row_of(&form)?;
        // Build (and check) the row first, so a refused row writes no text.
        let edits = if form.is_new {
            row.add_set_with(&data, &pending)
        } else {
            row.edit_set(&data)
        }?;
        if !texts.is_empty() {
            write_new_texts(&data, &texts, &mod_dir)?;
        }
        let path = write_quest_edits(&edits, &mod_dir)?;
        let note = if texts.is_empty() {
            String::new()
        } else {
            let ids: Vec<String> = pending.iter().map(u16::to_string).collect();
            format!(
                " and {} text row{} ({})",
                texts.len(),
                crate::ui::widgets::plural_suffix(texts.len()),
                ids.join(", ")
            )
        };
        Ok(format!(
            "wrote {}{note} (load the campaign again to see it)",
            path.display()
        ))
    })();
    state.data = Some(data);
    match written {
        Ok(notice) => {
            state.notice = Some(notice);
            state.error = None;
        }
        Err(e) => state.error = Some(e),
    }
}

/// Queue the form's quest row for removal: the one Save writes the empty row set (UX-18; no
/// page verb), and Undo before the Save restores the row.
fn remove_quest(state: &mut CampaignEditState, form: &QuestForm) {
    let id = match typed_number(&form.id, "id") {
        Ok(id) => id,
        Err(e) => {
            state.error = Some(e);
            return;
        }
    };
    state.pending_removal = Some(id);
    state.quest = None;
    state.quest_form = None;
    state.error = None;
    state.notice = Some(format!(
        "quest {id} is removed by the Save (Ctrl+S); undo before the Save keeps it"
    ));
}

/// Begin editing a quest's title or detail.
fn start_quest_draft(state: &mut CampaignEditState, quest: u32, detail: bool) {
    let Some(data) = state.data.as_ref() else {
        return;
    };
    let Some(edit) = TextEdit::for_quest(data, quest, detail, state.language) else {
        state.error = Some(format!(
            "quest {quest} has no {} text id",
            if detail { "detail" } else { "title" }
        ));
        return;
    };
    state.error = None;
    state.draft = Some(Draft {
        label: format!("quest {quest} {}", if detail { "detail" } else { "title" }),
        edit: edit.clone(),
    });
    state.edit_widget = edit.text;
}

/// Begin editing a dialog line's text (by its tag).
fn start_line_draft(state: &mut CampaignEditState, tag: &str) {
    let Some(data) = state.data.as_ref() else {
        return;
    };
    let Some(edit) = TextEdit::for_tag(data, tag, state.language) else {
        state.error = Some(format!("the tag {tag:?} is not in the text table"));
        return;
    };
    state.error = None;
    state.draft = Some(Draft {
        label: format!("line {tag}"),
        edit: edit.clone(),
    });
    state.edit_widget = edit.text;
}

/// The text editor's field: the one Save writes it (no page verb).
fn draft_editor(ui: &mut egui::Ui, state: &mut CampaignEditState) {
    let Some(draft) = state.draft.clone() else {
        return;
    };
    ui.separator();
    ui.label(format!(
        "{} (text id {}, {})",
        draft.label,
        draft.edit.text_id,
        crate::ui::language_name(usize::from(draft.edit.language))
    ));
    ui.add(
        egui::TextEdit::multiline(&mut state.edit_widget)
            .desired_rows(3)
            .desired_width(f32::INFINITY),
    );
    ui.horizontal_wrapped(|ui| {
        if ui.button("Cancel").clicked() {
            state.draft = None;
            state.edit_widget.clear();
        }
    });
    if let Some(error) = &state.error {
        ui.colored_label(crate::ui::style::EMBER_FORGE.error, error);
    }
    if let Some(notice) = &state.notice {
        ui.label(egui::RichText::new(notice).weak());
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

    /// The three panes fit the window at every size: the side panes shrink together and never
    /// leave the centre less than its room or run past the content's right edge (quest25's clipped
    /// Map panel, round 25).
    #[test]
    fn the_three_panes_fit_a_narrow_window() {
        for width in [520.0_f32, 700.0, 900.0, 1280.0, 1600.0] {
            let (list, inspector) = pane_widths(width);
            assert!(list > 0.0 && inspector > 0.0, "{width}");
            assert!(
                list + inspector + 2.0 * style::SPACE_2 <= width,
                "{width}: {list} + {inspector}"
            );
            let centre = width - list - inspector - 2.0 * style::SPACE_2;
            assert!(
                centre >= MIN_CENTRE - 0.5,
                "{width}: the centre is {centre}"
            );
        }
    }

    /// The one editor's views keep the old page names as aliases (UX-18).
    #[test]
    fn one_section_carries_the_four_views_and_the_old_page_names() {
        for (name, view) in [
            ("browse", View::Maps),
            ("Maps and dialogs", View::Maps),
            ("map progression", View::Maps),
            ("Quest editor", View::Quests),
            ("quests", View::Quests),
            ("dialogs", View::Dialogs),
            ("texts", View::Texts),
        ] {
            assert_eq!(View::from_page(name), Some(view), "{name}");
        }
        assert_eq!(View::from_page("nonsense"), None);
        assert_eq!(View::ALL.len(), 4);
        assert_eq!(
            View::ALL.map(View::label),
            ["Maps", "Quests", "Dialogs", "Texts"]
        );
        assert!(View::Maps.old_pages().contains("Map progression"));

        let mut state = CampaignEditState::new();
        state.data = Some(CampaignData::default());
        state
            .apply_quest_step("page=progression")
            .expect("an alias");
        assert_eq!(state.view, View::Maps);
        state
            .apply_quest_step("page=quest editor")
            .expect("an alias");
        assert_eq!(state.view, View::Quests);
        state.apply_quest_step("page=browse").expect("an alias");
        assert_eq!(state.view, View::Maps);
        state.apply_quest_step("page=texts").expect("a view");
        assert_eq!(state.view, View::Texts);
        let err = state
            .apply_quest_step("page=nonsense")
            .expect_err("an unknown page is refused");
        assert!(err.contains("nonsense"), "{err}");
    }

    /// Every campaign edit is one named History step, and Undo puts it back without a note.
    #[test]
    fn one_edit_is_one_named_history_step_and_undo_restores_it() {
        use crate::campaign::quest::QuestBook;
        let mut state = CampaignEditState::new();
        state.data = Some(CampaignData::default());
        state.quest_ui.platform = Some(901);
        state.quest_ui.book = QuestBook::new(901);
        state.quest_ui.saved = state.quest_ui.book.clone();
        state.baseline = state.edit_state();
        let data = state.data.as_ref().expect("the data");
        let id = state.quest_ui.new_quest(data, "The Keeper's Gate", 0.0);
        state.sync_edit(10.0);
        let steps = state.take_steps();
        assert_eq!(steps.len(), 1, "one edit, one step");
        assert_eq!(steps[0].owner(), history::Owner::Campaign);
        assert!(
            steps[0].name().contains("The Keeper's Gate"),
            "{}",
            steps[0].name()
        );
        assert!(state.can_undo());
        assert!(!state.can_redo());
        // A frame without an edit notes nothing.
        state.sync_edit(10.5);
        assert!(state.take_steps().is_empty());
        // Undo restores the book and notes nothing; Redo brings the quest back.
        assert!(state.undo());
        assert!(state.take_steps().is_empty(), "an undo is not an edit");
        assert!(state.quest_ui.book.quest(id).is_none());
        assert!(!state.can_undo());
        assert!(state.can_redo());
        assert!(state.redo());
        assert!(state.take_steps().is_empty(), "a redo is not an edit");
        assert!(state.quest_ui.book.quest(id).is_some());

        // A loaded book (equal to what was written) is a load, not an edit.
        let mut loaded = CampaignEditState::new();
        loaded.data = Some(CampaignData::default());
        loaded.quest_ui.platform = Some(901);
        loaded.quest_ui.book = QuestBook::new(901);
        loaded.quest_ui.saved = loaded.quest_ui.book.clone();
        loaded.sync_edit(20.0);
        assert!(loaded.take_steps().is_empty(), "a load notes nothing");

        // Typing one field within the window is one step; a later edit is a second.
        let mut typed = CampaignEditState::new();
        typed.data = Some(CampaignData::default());
        typed.text_row = TextRowForm {
            id: "500".to_string(),
            tag: String::new(),
            text: "O".to_string(),
        };
        typed.sync_edit(30.0);
        assert_eq!(typed.take_steps().len(), 1);
        typed.text_row.text.push('K');
        typed.sync_edit(30.4);
        assert!(typed.take_steps().is_empty(), "typing joins the step");
        assert!(typed.can_undo());
        typed.text_row.text.push('!');
        typed.sync_edit(32.0);
        assert_eq!(typed.take_steps().len(), 1, "a later edit is a new step");
        assert!(typed.undo());
        assert!(typed.undo());
        assert!(
            typed.text_row.text.is_empty(),
            "both typed steps are undone"
        );
    }

    /// The one Save writes a typed text once: a second Save with no edit stages nothing.
    #[test]
    fn the_save_writes_a_typed_text_once() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let dir = std::env::temp_dir().join(format!("sf-campaign-once-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::staged::set_root(Some(dir.clone()));
        crate::staged::discard();
        let mut state = CampaignEditState::new();
        state.mod_dir = dir.display().to_string();
        state.load(Path::new(&install));
        state.follow_load_blocking();
        assert!(state.data.is_some(), "{:?}", state.error);
        let free = state
            .data
            .as_ref()
            .map(|data| NewText::free_ids(data, 1))
            .and_then(|ids| ids.first().copied())
            .expect("a free text id");
        state.text_row = TextRowForm {
            id: free.to_string(),
            tag: "ofq_ux18_once".to_string(),
            text: "One save, one write.".to_string(),
        };
        assert!(state.has_unsaved());
        state.save_pending();
        let staged = crate::staged::pending_count();
        assert!(staged > 0, "the Save stages the text row");
        assert!(!state.has_unsaved(), "nothing waits after the Save");
        state.save_pending();
        assert_eq!(
            crate::staged::pending_count(),
            staged,
            "a second Save writes nothing"
        );
        crate::staged::discard();
        crate::staged::set_root(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// One drawn frame with a new quest is one step: no follow-up frame adds another.
    #[test]
    fn a_new_quest_is_one_step_in_a_drawn_frame() {
        use crate::campaign::quest::QuestBook;
        let mut state = CampaignEditState::new();
        state.data = Some(CampaignData::default());
        state.quest_ui.platform = Some(901);
        state.quest_ui.book = QuestBook::new(901);
        state.quest_ui.saved = state.quest_ui.book.clone();
        state.baseline = state.edit_state();
        let _ = frame(&mut state);
        assert!(state.take_steps().is_empty(), "a drawn load notes nothing");
        let data = state.data.as_ref().expect("the data");
        state.quest_ui.new_quest(data, "Dock step one", 0.0);
        let _ = frame(&mut state);
        let steps = state.take_steps();
        assert_eq!(
            steps.len(),
            1,
            "{:?}",
            steps.iter().map(|s| s.name()).collect::<Vec<_>>()
        );
        assert!(steps[0].name().contains("Dock step one"));
        let _ = frame(&mut state);
        assert!(state.take_steps().is_empty(), "a later frame adds nothing");
    }

    /// The saved campaign's books feed Go to anything (UX-05's quest half).
    #[test]
    fn the_campaign_offers_its_quests_to_go_to_anything() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let mut state = CampaignEditState::new();
        state.load(Path::new(&install));
        state.follow_load_blocking();
        assert!(state.data.is_some(), "{:?}", state.error);
        state.select_map(1);
        let corpus = state.quest_corpus();
        assert!(!corpus.is_empty(), "Liannon's book names quests");
        let (name, platform, id) = corpus
            .iter()
            .find(|(_, platform, _)| *platform == 1)
            .cloned()
            .expect("a quest on Liannon");
        assert!(!name.trim().is_empty());
        assert!(state.go_to_quest(platform, id), "the quest opens");
        assert_eq!(state.view, View::Quests);
        assert_eq!(state.quest_ui.selected, Some(id));
        assert_eq!(state.quest_ui.platform, Some(platform));
    }

    /// A new quest is the one Save's work: the book differs from the last write and the draft is
    /// compared with what the editor holds (UX-07).
    #[test]
    fn a_new_quest_and_a_typed_text_wait_for_the_save() {
        let mut state = CampaignEditState::new();
        assert!(!state.has_unsaved(), "nothing loaded, nothing to save");
        state.data = Some(CampaignData::default());
        assert!(!state.has_unsaved());
        let data = state.data.as_ref().unwrap();
        state.quest_ui.platform = Some(901);
        state.quest_ui.book = crate::campaign::quest::QuestBook::new(901);
        state.quest_ui.saved = state.quest_ui.book.clone();
        state
            .quest_ui
            .new_quest(data, "A quest the Save writes", 0.0);
        assert!(state.has_unsaved(), "the book differs from the last write");

        // A draft whose text field was typed into counts too, and stops counting once applied.
        let mut state = CampaignEditState::new();
        state.data = Some(CampaignData::default());
        state.draft = Some(Draft {
            edit: TextEdit {
                text_id: 12,
                language: 1,
                text: "old".to_string(),
            },
            label: "line TAG".to_string(),
        });
        state.edit_widget = "old".to_string();
        assert!(!state.has_unsaved());
        state.edit_widget = "new".to_string();
        assert!(state.has_unsaved(), "a typed text waits for the Save");
    }

    /// The other two chain forms are one Campaign step each as well, and their undo takes the
    /// staged file back: the new NPC's script and the first map of a campaign (owner 2026-11-28).
    #[test]
    fn the_new_npc_script_and_the_first_map_are_history_steps_too() {
        use crate::campaign::data::PlatformRow;
        let dir =
            std::env::temp_dir().join(format!("sf-campaign-chain-forms-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::staged::set_root(Some(dir.clone()));
        crate::staged::discard();

        let mut state = CampaignEditState::new();
        state.mod_dir = dir.display().to_string();
        let mut data = CampaignData {
            mod_dir: Some(dir.clone()),
            ..CampaignData::default()
        };
        data.platforms.insert(
            1,
            PlatformRow {
                file: "Campaign\\001_liannon".to_string(),
                kind: 1,
                string_id: 0,
                order: 0,
            },
        );
        state.data = Some(data);
        state.map = Some(901);
        state.add.new_npc = "3260".to_string();
        state.add.new_tag = "ofq_chain_form".to_string();
        state.add.new_text = "Who goes there?".to_string();

        new_npc_script(&mut state);
        let steps = state.take_steps();
        assert_eq!(steps.len(), 1, "{:?}", state.error);
        assert!(
            steps[0].name().contains("new dialog script"),
            "{}",
            steps[0].name()
        );
        let script = dir.join("script").join("p901").join("n3260.lua");
        assert!(
            crate::staged::read(&script).is_some(),
            "the script waits for Save"
        );
        assert!(state.undo());
        assert_eq!(crate::staged::read(&script), None, "the undo takes it back");
        assert!(state.take_steps().is_empty(), "an undo is not an edit");

        // The first map of a campaign: one platform row, one step.
        state.add = AddForm {
            campaign: "Campaign".to_string(),
            platform: "901".to_string(),
            stem: "k1_Start".to_string(),
            ..AddForm::default()
        };
        start_campaign(&mut state);
        let steps = state.take_steps();
        assert_eq!(steps.len(), 1, "{:?}", state.error);
        assert!(
            steps[0].name().contains("start campaign"),
            "{}",
            steps[0].name()
        );
        let rows = dir.join("data").join("2052.json");
        assert!(
            crate::staged::read(&rows).is_some(),
            "the platform row waits for Save"
        );

        crate::staged::discard();
        crate::staged::set_root(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A new quest's form names the next action: it has no objective, and the author adds one
    /// (owner 2026-11-28). The drawn frame is what the lane's capture shows.
    #[test]
    fn a_new_quests_form_says_it_has_no_objective() {
        use crate::campaign::quest::QuestBook;
        let mut state = CampaignEditState::new();
        state.data = Some(CampaignData::default());
        state.view = View::Quests;
        state.quest_ui.platform = Some(901);
        state.quest_ui.book = QuestBook::new(901);
        state.quest_ui.saved = state.quest_ui.book.clone();
        state.baseline = state.edit_state();
        let data = state.data.as_ref().expect("the data");
        let id = state.quest_ui.new_quest(data, "A new quest", 0.0);
        state.quest_ui.selected = Some(id);
        let output = frame(&mut state);
        assert!(
            drawn_after(&output, "No objectives yet", 300.0, 1600.0),
            "the quest form does not name the missing objective"
        );
        assert!(
            drawn_after(&output, "A new quest", 300.0, 1600.0),
            "the selected quest's form is not drawn"
        );
    }

    /// A chain form is one named History step, its write waits for Save, and one undo takes the
    /// staged rows back (owner 2026-11-28; EDITOR-HISTORY-2 and -4, CAMPAIGN-01-01).
    #[test]
    fn a_chain_form_is_one_history_step_and_undo_takes_the_staged_rows_back() {
        use crate::campaign::data::PlatformRow;
        let dir =
            std::env::temp_dir().join(format!("sf-campaign-chain-step-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::staged::set_root(Some(dir.clone()));
        crate::staged::discard();

        let mut state = CampaignEditState::new();
        state.mod_dir = dir.display().to_string();
        let mut data = CampaignData::default();
        data.platforms.insert(
            1,
            PlatformRow {
                file: "Campaign\\001_liannon".to_string(),
                kind: 1,
                string_id: 0,
                order: 0,
            },
        );
        state.data = Some(data);
        state.add = AddForm {
            campaign: "Campaign".to_string(),
            platform: "900".to_string(),
            stem: "k1_New".to_string(),
            from_platform: "1".to_string(),
            portal_id: "1900".to_string(),
            arrival_x: "10".to_string(),
            arrival_y: "20".to_string(),
            ..AddForm::default()
        };

        add_map(&mut state);
        let steps = state.take_steps();
        assert_eq!(steps.len(), 1, "{:?}", state.notice);
        assert_eq!(steps[0].owner(), history::Owner::Campaign);
        assert!(
            steps[0].name().contains("chain: add map"),
            "{}",
            steps[0].name()
        );
        let notice = state.notice.clone().unwrap_or_default();
        assert!(notice.starts_with("staged "), "{notice}");
        let rows = dir.join("data").join("2052.json");
        let written = crate::staged::read(&rows).expect("the platform row waits for Save");
        assert!(crate::staged::pending_count() >= 2);

        // One undo takes the file back and notes nothing; the redo writes the same bytes.
        assert!(state.undo());
        assert!(state.take_steps().is_empty(), "an undo is not an edit");
        assert_eq!(crate::staged::read(&rows), None, "the row is taken back");
        assert!(!state.can_undo());
        assert!(state.redo());
        assert_eq!(crate::staged::read(&rows).as_deref(), Some(&written[..]));

        crate::staged::discard();
        crate::staged::set_root(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// EDAUD-23: the Add map form stays usable when the chain could not read the from-map: the
    /// platform and the portal id are typed into their fields (no list to choose from), and
    /// the form's add takes them.
    #[test]
    fn the_add_map_form_takes_typed_numbers_when_the_chain_read_nothing() {
        use crate::campaign::data::PlatformRow;
        let dir =
            std::env::temp_dir().join(format!("sf-campaign-add-typed-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        crate::staged::set_root(Some(dir.clone()));
        crate::staged::discard();

        let mut state = CampaignEditState::new();
        state.mod_dir = dir.display().to_string();
        let mut data = CampaignData::default();
        data.platforms.insert(
            1,
            PlatformRow {
                file: "Campaign\\001_liannon".to_string(),
                kind: 1,
                string_id: 0,
                order: 0,
            },
        );
        state.data = Some(data);
        // No chain read: no map list and no portal list to choose from. The typed fields are
        // the way in; the combo can only name the choice.
        assert!(state.chains.is_empty());
        state.add = AddForm {
            campaign: "Campaign".to_string(),
            platform: "900".to_string(),
            stem: "k2_Typed".to_string(),
            from_platform: "1".to_string(),
            portal_id: "1900".to_string(),
            arrival_x: "10".to_string(),
            arrival_y: "20".to_string(),
            ..AddForm::default()
        };

        // The form draws with the typed values held (the combos' fallback names the choice).
        let output = frame(&mut state);
        assert!(!output.shapes.is_empty());
        assert_eq!(state.error, None, "{:?}", state.notice);

        // The add path — the button's action — takes the typed numbers.
        add_map(&mut state);
        let notice = state.notice.clone().unwrap_or_default();
        assert!(notice.starts_with("staged "), "{notice}");
        let rows = dir.join("data").join("2052.json");
        assert!(
            crate::staged::read(&rows).is_some(),
            "the platform row waits for Save"
        );

        crate::staged::discard();
        crate::staged::set_root(None);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Both flows wrap inside the pane: the last quest and the last map are drawn inside a
    /// 1100-point window instead of the 8-layer canvas running off it sideways
    /// (owner 2026-11-28).
    #[test]
    fn both_flows_fit_a_narrow_window_instead_of_running_off_it() {
        use crate::campaign::chain::{Chain, ChainMap, ChainPortal};
        use crate::campaign::data::PlatformRow;
        use crate::campaign::quest::{Quest, QuestBook, Reward};

        let mut data = CampaignData::default();
        let mut book = QuestBook::new(901);
        for i in 0..8u32 {
            let id = 100 + i;
            book.quests.push(Quest {
                id,
                name: format!("Q{i}"),
                description: String::new(),
                main: false,
                prerequisites: if i == 0 { Vec::new() } else { vec![id - 1] },
                objectives: Vec::new(),
                reward: Reward::default(),
                title_id: 0,
                detail_id: 0,
            });
        }
        let mut state = CampaignEditState::new();
        state.data = Some(data.clone());
        state.view = View::Quests;
        state.quest_ui.platform = Some(901);
        state.quest_ui.book = book.clone();
        state.quest_ui.saved = book;
        state.quest_ui.flow = true;
        state.quest_ui.selected = Some(100);
        let output = frame_at(&mut state, egui::vec2(1100.0, 800.0));
        assert!(
            drawn_after(&output, "Q7", 300.0, 1100.0),
            "the quest flow runs off the pane: {:?}",
            text_positions(&output, "Q7")
        );

        // The map flow: eight maps, each leading to the next.
        let mut chain = Chain {
            campaign: "Campaign".to_string(),
            ..Chain::default()
        };
        for i in 0..8u32 {
            let platform = 1 + i;
            chain.maps.push(ChainMap {
                platform,
                title: format!("M{i}"),
                file: format!("Campaign\\m{i}"),
                portals: (i < 7).then(|| {
                    vec![ChainPortal {
                        portal_id: 1100 + u16::try_from(i).unwrap_or(0),
                        cell: (1, 1),
                        angle: 0,
                        to_platform: Some(platform + 1),
                        arrival: Some((2, 2)),
                        to_title: None,
                    }]
                }),
                missing_file: false,
            });
            data.platforms.insert(
                platform,
                PlatformRow {
                    file: format!("Campaign\\m{i}"),
                    kind: 1,
                    string_id: 0,
                    order: usize::try_from(i).unwrap_or(0),
                },
            );
        }
        state.data = Some(data);
        state.view = View::Maps;
        state.quest_ui.progression = None;
        state.chains = vec![chain];
        state.map = Some(1);
        // The map flow's read runs off the UI thread (EDAUD-46): the first frame's draw asks
        // for it (the shown progression is none), the wait applies it, and the second frame
        // draws the flow.
        let _ = frame_at(&mut state, egui::vec2(1100.0, 800.0));
        for _ in 0..600 {
            state.follow_progression();
            if state.progression_job().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        let output = frame_at(&mut state, egui::vec2(1100.0, 800.0));
        assert!(
            drawn_after(&output, "M7", 300.0, 1100.0),
            "the map flow runs off the pane: {:?}",
            text_positions(&output, "M7")
        );
    }

    /// Every section of the Maps inspector draws its buttons inside the pane of a 1280 x 800
    /// window (about 520 points of campaign panel are left under the title bar and the dock), so
    /// none of them waits below the fold (edsmall25 leftover).
    #[test]
    fn every_chain_section_shows_its_buttons_without_scrolling_at_1280() {
        let mut state = CampaignEditState::new();
        state.data = Some(CampaignData::default());
        state.view = View::Maps;
        let height = 520.0;
        for (section, buttons) in [
            (
                ChainSection::AddMap,
                vec!["Add the map to the chain", "First map of a new campaign"],
            ),
            (ChainSection::LinkUnit, vec!["Select the unit on the map"]),
            (ChainSection::NewScript, vec!["Create the NPC's script"]),
        ] {
            state.chain_section = section;
            // Two frames: egui sizes a grid on its first.
            let _ = frame_at(&mut state, egui::vec2(1200.0, height));
            let output = frame_at(&mut state, egui::vec2(1200.0, height));
            for button in buttons {
                let at = text_positions(&output, button);
                assert!(
                    at.iter().any(|p| p.y + 8.0 < height && p.x > 800.0),
                    "{section:?}: {button} is not shown inside the pane: {at:?}"
                );
            }
        }
    }

    /// Whether a text is drawn between `left` and `right`: the flow, not the list pane at the
    /// left, which names the same quests and maps.
    fn drawn_after(output: &egui::FullOutput, needle: &str, left: f32, right: f32) -> bool {
        text_positions(output, needle)
            .iter()
            .any(|pos| pos.x >= left && pos.x < right)
    }

    /// Where each text shape holding `needle` is drawn.
    fn text_positions(output: &egui::FullOutput, needle: &str) -> Vec<egui::Pos2> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text().contains(needle) => Some(text.pos),
                _ => None,
            })
            .collect()
    }

    /// The centre of each text holding `needle`, groups included (a click goes there, the
    /// Factions card's own way).
    fn text_centers(output: &egui::FullOutput, needle: &str) -> Vec<egui::Pos2> {
        fn walk(shape: &egui::Shape, needle: &str, out: &mut Vec<egui::Pos2>) {
            match shape {
                egui::Shape::Text(text) if text.galley.text().contains(needle) => {
                    out.push(text.pos + text.galley.rect.center().to_vec2());
                }
                egui::Shape::Vec(shapes) => {
                    shapes.iter().for_each(|shape| walk(shape, needle, out));
                }
                _ => {}
            }
        }
        let mut out = Vec::new();
        for clipped in &output.shapes {
            walk(&clipped.shape, needle, &mut out);
        }
        out
    }

    /// Draw one frame of the panel with no window and no input.
    fn frame(state: &mut CampaignEditState) -> egui::FullOutput {
        frame_at(state, egui::vec2(1600.0, 900.0))
    }

    /// [`frame`] at a chosen window size, for the pane-width checks.
    fn frame_at(state: &mut CampaignEditState, size: egui::Vec2) -> egui::FullOutput {
        frame_with(state, size, &[])
    }

    /// [`frame_at`] with the project's markers handed in (EDAUD-49).
    fn frame_with(
        state: &mut CampaignEditState,
        size: egui::Vec2,
        markers: &[crate::project::MapMarker],
    ) -> egui::FullOutput {
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, size)),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_pass(input.clone(), |ctx| {
            ctx.root_ui(|ui| show(ui, state, markers));
        });
        output.textures_delta.clear();
        let mut output = ctx.run_pass(input, |ctx| {
            ctx.root_ui(|ui| show(ui, state, markers));
        });
        output.textures_delta.clear();
        output
    }

    /// One panel context kept across passes, so a combo's popup survives the pass that opens
    /// it and the next pass draws its entries to click (EDAUD-49 review).
    struct PanelRunner {
        ctx: egui::Context,
        screen: egui::Rect,
    }

    impl PanelRunner {
        fn new(size: egui::Vec2) -> Self {
            Self {
                ctx: egui::Context::default(),
                screen: egui::Rect::from_min_size(egui::Pos2::ZERO, size),
            }
        }

        fn pass(
            &self,
            state: &mut CampaignEditState,
            markers: &[crate::project::MapMarker],
            events: Vec<egui::Event>,
        ) -> egui::FullOutput {
            let input = egui::RawInput {
                screen_rect: Some(self.screen),
                events,
                ..egui::RawInput::default()
            };
            let mut output = self.ctx.run_pass(input, |ctx| {
                ctx.root_ui(|ui| show(ui, state, markers));
            });
            output.textures_delta.clear();
            output
        }

        /// A click exactly as a person's arrives (the repo's own pattern, the Factions
        /// card's): the move and the press in one pass, the release in the next. Returns the
        /// release pass; the draw arms may act in it or in the settle pass after.
        fn click(
            &self,
            state: &mut CampaignEditState,
            markers: &[crate::project::MapMarker],
            at: egui::Pos2,
        ) -> egui::FullOutput {
            let press = |pressed: bool| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::default(),
            };
            let _ = self.pass(
                state,
                markers,
                vec![egui::Event::PointerMoved(at), press(true)],
            );
            self.pass(state, markers, vec![press(false)])
        }
    }

    /// Where each text holding `needle` is drawn, groups included, nearest to `to`.
    fn text_nearest(output: &egui::FullOutput, needle: &str, to: egui::Pos2) -> Option<egui::Pos2> {
        text_centers(output, needle)
            .into_iter()
            .min_by_key(|pos| (*pos - to).length_sq() as i64)
    }

    /// EDAUD-46: the chain's map parse (the progression page's "Read the maps") runs off the UI
    /// thread; the read's job is running right after the ask, and its progression is applied
    /// for the campaign it was read for.
    #[test]
    fn a_chain_map_parse_runs_off_the_ui_thread() {
        use crate::campaign::chain::{Chain, ChainPortal};
        use crate::campaign::data::PlatformRow;
        let mut state = CampaignEditState::new();
        let mut data = CampaignData::default();
        data.platforms.insert(
            1,
            PlatformRow {
                file: "C\\m1".to_string(),
                kind: 1,
                string_id: 0,
                order: 1,
            },
        );
        state.data = Some(data);
        state.chains.push(Chain {
            campaign: "C".to_string(),
            maps: vec![crate::campaign::chain::ChainMap {
                platform: 1,
                title: "m1".to_string(),
                file: "C\\m1".to_string(),
                portals: Some(vec![ChainPortal {
                    portal_id: 10,
                    cell: (2, 3),
                    angle: 0,
                    to_platform: Some(1),
                    arrival: Some((5, 6)),
                    to_title: None,
                }]),
                missing_file: true,
            }],
            tutorial: None,
            notes: Vec::new(),
        });
        state.quest_ui.progression_request = true;
        state.ask_progression();
        assert!(
            state.progression_job().is_some(),
            "the read's job is running; the window is not blocked"
        );
        for _ in 0..600 {
            state.follow_progression();
            if state.progression_job().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(50));
        }
        assert!(state.progression_job().is_none(), "the read is applied");
        let progression = state
            .quest_ui
            .progression
            .as_ref()
            .expect("the progression is built");
        assert_eq!(progression.campaign, "C");
        assert_eq!(progression.nodes.len(), 1, "{:?}", progression.nodes);
    }

    /// EDAUD-46 review: a campaign read whose thread dies without a result (a panic included)
    /// is never mistaken for one still running — the job is cleared and the section says why.
    #[test]
    fn a_panicking_campaign_read_clears_its_job_and_says_so() {
        let mut state = CampaignEditState::new();
        state.load_job = Some(crate::background::Job::start(
            "Loading the campaign",
            |_: &_| -> (EditState, Result<CampaignData, String>) {
                panic!("the campaign read blew up");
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
        let error = state.error.as_deref().expect("the section says why");
        assert!(error.contains("the campaign read failed"), "{error}");
        assert!(error.contains("panic"), "{error}");
    }

    /// EDAUD-46 review: a chain parse whose thread dies without a result clears its job and
    /// says so too.
    #[test]
    fn a_panicking_chain_read_clears_its_job_and_says_so() {
        let mut state = CampaignEditState::new();
        state.progression_job = Some(crate::background::Job::start(
            "Reading the chain's maps",
            |_: &_| -> (String, Chain, Chain, crate::campaign::progress::Progression) {
                panic!("the chain read blew up");
            },
        ));
        for _ in 0..500 {
            state.follow_progression();
            if state.progression_job().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(
            state.progression_job().is_none(),
            "the failed slot is cleared"
        );
        let error = state.error.as_deref().expect("the section says why");
        assert!(error.contains("the chain read failed"), "{error}");
    }

    /// EDAUD-46 review: an edit made while the campaign read ran refuses the read's result —
    /// applying would replace the edited books and tables. The edit survives, the section says
    /// why, and nothing is loaded over it.
    #[test]
    fn a_campaign_read_is_refused_when_the_section_was_edited_while_it_read() {
        use crate::campaign::quest::{Quest, QuestBook};
        let mut state = CampaignEditState::new();
        state.load(std::path::Path::new("Z:/no-such-install"));
        assert!(state.load_job().is_some(), "the read is running");
        // An edit while it reads: a quest book opens (the quest page's state moved).
        let mut book = QuestBook::new(901);
        book.quests.push(Quest {
            id: 100,
            name: "Typed while reading".to_string(),
            description: String::new(),
            main: false,
            prerequisites: Vec::new(),
            objectives: Vec::new(),
            reward: crate::campaign::quest::Reward::default(),
            title_id: 0,
            detail_id: 0,
        });
        state.quest_ui.book = book;
        for _ in 0..600 {
            state.follow_load();
            if state.load_job().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(state.load_job().is_none(), "the result was taken");
        assert!(!state.is_loaded(), "the read is refused, nothing applied");
        let error = state.error.as_deref().expect("the section says why");
        assert!(error.contains("refused"), "{error}");
        assert_eq!(
            state.quest_ui.book.quests[0].name, "Typed while reading",
            "the edit survives the refused read"
        );
    }

    /// EDAUD-46 review: an edit made while the chain's maps were read refuses the parse — the
    /// read's copy would overwrite the edited chain. The edit survives and the section says why.
    #[test]
    fn a_chain_read_is_refused_when_the_chain_was_edited_while_it_read() {
        use crate::campaign::chain::{Chain, ChainPortal};
        use crate::campaign::data::PlatformRow;
        let mut state = CampaignEditState::new();
        let mut data = CampaignData::default();
        data.platforms.insert(
            1,
            PlatformRow {
                file: "C\\m1".to_string(),
                kind: 1,
                string_id: 0,
                order: 1,
            },
        );
        state.data = Some(data);
        state.chains.push(Chain {
            campaign: "C".to_string(),
            maps: vec![crate::campaign::chain::ChainMap {
                platform: 1,
                title: "m1".to_string(),
                file: "C\\m1".to_string(),
                portals: Some(vec![ChainPortal {
                    portal_id: 10,
                    cell: (2, 3),
                    angle: 0,
                    to_platform: Some(1),
                    arrival: Some((5, 6)),
                    to_title: None,
                }]),
                missing_file: true,
            }],
            tutorial: None,
            notes: Vec::new(),
        });
        state.quest_ui.progression_request = true;
        state.ask_progression();
        assert!(state.progression_job().is_some(), "the read is running");
        // An edit while it reads: the chain's portal moves.
        state.chains[0].maps[0].portals.as_mut().expect("portals")[0].cell = (9, 9);
        for _ in 0..600 {
            state.follow_progression();
            if state.progression_job().is_none() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert!(state.progression_job().is_none(), "the result was taken");
        assert!(
            state.quest_ui.progression.is_none(),
            "the read is refused, no progression applied"
        );
        assert_eq!(
            state.chains[0].maps[0].portals.as_ref().expect("portals")[0].cell,
            (9, 9),
            "the edit survives the refused read"
        );
        let error = state.error.as_deref().expect("the section says why");
        assert!(error.contains("refused"), "{error}");
    }

    #[test]
    fn the_panel_draws_before_an_install_is_loaded() {
        let mut state = CampaignEditState::new();
        state.install.clear();
        let output = frame(&mut state);
        assert!(!output.shapes.is_empty());
        assert!(state.data.is_none());
        assert!(state.chains.is_empty());
        assert!(matches!(state.detail(), Detail::Nothing));
    }

    /// EDAUD-49: the quest editor picks a Reach place by name — the marker combo
    /// names the marker whose cell the step reaches — and the save-as-marker row
    /// hands a named place to the shell, which writes it into the project.
    #[test]
    fn a_reach_place_is_picked_by_name_and_saved_as_a_marker() {
        use crate::campaign::data::PlatformRow;
        use crate::campaign::quest::{Goal, Quest, QuestBook};

        let mut state = CampaignEditState::new();
        let mut data = CampaignData::default();
        data.platforms.insert(
            1,
            PlatformRow {
                file: "Campaign\\001_liannon".to_string(),
                kind: 1,
                string_id: 0,
                order: 1,
            },
        );
        state.data = Some(data);
        state.view = View::Quests;
        state.quest_ui.platform = Some(1);
        let mut book = QuestBook::new(901);
        book.quests.push(Quest {
            id: 100,
            name: "Q".to_string(),
            description: String::new(),
            main: false,
            prerequisites: Vec::new(),
            objectives: vec![crate::campaign::quest::Objective {
                text: "Reach the bridge".to_string(),
                goal: Goal::Reach {
                    x: 120,
                    y: 84,
                    range: 6,
                },
                text_id: 0,
                line_id: 0,
                answer_id: 0,
            }],
            reward: crate::campaign::quest::Reward::default(),
            title_id: 0,
            detail_id: 0,
        });
        state.quest_ui.book = book.clone();
        state.quest_ui.saved = book;
        state.quest_ui.selected = Some(100);
        let markers = vec![crate::project::MapMarker {
            name: "The old bridge".to_string(),
            map: "Campaign\\001_liannon".to_string(),
            cell: (120, 84),
            radius: 6,
        }];

        // The Reach step's place is the marker's cell: the combo names it.
        let output = frame_with(&mut state, egui::vec2(1280.0, 800.0), &markers);
        assert!(
            !text_positions(&output, "The old bridge").is_empty(),
            "the marker is named in the quest editor"
        );

        // The save-as row asks for a name and hands the place to the shell: the button's
        // click is driven for real (EDAUD-49 review), the move, the press and the release as
        // the shell's scripted click arrives.
        let runner = PanelRunner::new(egui::vec2(1280.0, 800.0));
        // The name is typed before the settle passes: the press is attributed through the
        // previous pass's widgets, and a button that is only enabled in the click pass would
        // never take it.
        state.quest_ui.marker_name = "The gate meadow".to_string();
        let _ = runner.pass(&mut state, &markers, Vec::new());
        let output = runner.pass(&mut state, &markers, Vec::new());
        let button = text_centers(&output, "Save the place as a marker")
            .into_iter()
            .next()
            .expect("the save-as button is drawn");
        let _ = runner.click(&mut state, &markers, button);
        // The frame's ask is drained into the section's own state on the next pass.
        let _ = runner.pass(&mut state, &markers, Vec::new());
        let add = state.take_marker_add().expect("the click asks for the add");
        assert_eq!(add.0, "The gate meadow");
        assert_eq!(add.1, "Campaign\\001_liannon");
        assert_eq!(add.2, (120, 84));
        assert_eq!(add.3, 6);
    }

    /// EDAUD-49 review: a Reach step that stands on a marker's cell but carries another range
    /// keeps its own range — the combo names the marker yet writes into the step only when the
    /// user picks an entry this frame; the campaign stays clean, no edit and no History step.
    #[test]
    fn a_reach_step_on_a_markers_cell_keeps_its_range() {
        use crate::campaign::data::PlatformRow;
        use crate::campaign::quest::{Goal, Quest, QuestBook};

        let mut state = CampaignEditState::new();
        let mut data = CampaignData::default();
        data.platforms.insert(
            1,
            PlatformRow {
                file: "Campaign\\001_liannon".to_string(),
                kind: 1,
                string_id: 0,
                order: 1,
            },
        );
        state.data = Some(data);
        state.view = View::Quests;
        state.quest_ui.platform = Some(1);
        let mut book = QuestBook::new(901);
        book.quests.push(Quest {
            id: 100,
            name: "Q".to_string(),
            description: String::new(),
            main: false,
            prerequisites: Vec::new(),
            objectives: vec![crate::campaign::quest::Objective {
                text: "Reach the bridge".to_string(),
                goal: Goal::Reach {
                    x: 120,
                    y: 84,
                    range: 4,
                },
                text_id: 0,
                line_id: 0,
                answer_id: 0,
            }],
            reward: crate::campaign::quest::Reward::default(),
            title_id: 0,
            detail_id: 0,
        });
        state.quest_ui.book = book.clone();
        state.quest_ui.saved = book;
        state.quest_ui.selected = Some(100);
        let markers = vec![crate::project::MapMarker {
            name: "The old bridge".to_string(),
            map: "Campaign\\001_liannon".to_string(),
            cell: (120, 84),
            radius: 9,
        }];

        // Several frames: none of them may write the marker's radius into the step.
        for _ in 0..5 {
            let _ = frame_with(&mut state, egui::vec2(1280.0, 800.0), &markers);
        }
        let goal = state.quest_ui.book.quests[0].objectives[0].goal.clone();
        let crate::campaign::quest::Goal::Reach { x, y, range } = goal else {
            panic!("the step stays a Reach");
        };
        assert_eq!((x, y, range), (120, 84, 4), "the step keeps its own reach");
        assert!(
            !state.quest_ui.dirty(),
            "the step is not edited behind the user's back"
        );
        assert!(
            state.take_steps().is_empty(),
            "a silent change is no History step"
        );
    }

    /// EDAUD-49 review: two markers may share a cell with different reaches; picking one
    /// applies its own reach, told apart by their place in the combo's list, not by the cell.
    /// The picks are driven as real clicks through the opened combo.
    #[test]
    fn two_markers_on_one_cell_are_picked_by_their_place_in_the_list() {
        use crate::campaign::data::PlatformRow;
        use crate::campaign::quest::{Goal, Quest, QuestBook};

        let mut state = CampaignEditState::new();
        let mut data = CampaignData::default();
        data.platforms.insert(
            1,
            PlatformRow {
                file: "Campaign\\001_liannon".to_string(),
                kind: 1,
                string_id: 0,
                order: 1,
            },
        );
        state.data = Some(data);
        state.view = View::Quests;
        state.quest_ui.platform = Some(1);
        let mut book = QuestBook::new(901);
        book.quests.push(Quest {
            id: 100,
            name: "Q".to_string(),
            description: String::new(),
            main: false,
            prerequisites: Vec::new(),
            objectives: vec![crate::campaign::quest::Objective {
                text: "Reach the gate".to_string(),
                goal: Goal::Reach {
                    x: 5,
                    y: 5,
                    range: 1,
                },
                text_id: 0,
                line_id: 0,
                answer_id: 0,
            }],
            reward: crate::campaign::quest::Reward::default(),
            title_id: 0,
            detail_id: 0,
        });
        state.quest_ui.book = book.clone();
        state.quest_ui.saved = book;
        state.quest_ui.selected = Some(100);
        let markers = vec![
            crate::project::MapMarker {
                name: "Gate A".to_string(),
                map: "Campaign\\001_liannon".to_string(),
                cell: (12, 10),
                radius: 3,
            },
            crate::project::MapMarker {
                name: "Gate B".to_string(),
                map: "Campaign\\001_liannon".to_string(),
                cell: (12, 10),
                radius: 9,
            },
        ];

        let runner = PanelRunner::new(egui::vec2(1280.0, 800.0));
        let _ = runner.pass(&mut state, &markers, Vec::new());
        let output = runner.pass(&mut state, &markers, Vec::new());
        // Open the combo: its button carries the step's current name.
        let combo = text_centers(&output, "a named place")
            .into_iter()
            .next()
            .expect("the marker combo is drawn");
        let _ = runner.click(&mut state, &markers, combo);

        // The popup lists both markers on the shared cell; pick the second.
        let output = runner.pass(&mut state, &markers, Vec::new());
        let gate_b = text_centers(&output, "Gate B (12,10 +9)")
            .into_iter()
            .next()
            .expect("both markers are offered");
        let _ = runner.click(&mut state, &markers, gate_b);

        let goal = state.quest_ui.book.quests[0].objectives[0].goal.clone();
        let crate::campaign::quest::Goal::Reach { x, y, range } = goal else {
            panic!("the step stays a Reach");
        };
        assert_eq!(
            (x, y, range),
            (12, 10, 9),
            "the second marker's own reach is applied"
        );
    }

    /// EDAUD-49 review: the marker combo offers a Remove beside each entry; its click asks the
    /// shell to drop that marker from the project, named by its name on its map.
    #[test]
    fn a_marker_is_removed_where_it_is_offered() {
        use crate::campaign::data::PlatformRow;
        use crate::campaign::quest::{Goal, Quest, QuestBook};

        let mut state = CampaignEditState::new();
        let mut data = CampaignData::default();
        data.platforms.insert(
            1,
            PlatformRow {
                file: "Campaign\\001_liannon".to_string(),
                kind: 1,
                string_id: 0,
                order: 1,
            },
        );
        state.data = Some(data);
        state.view = View::Quests;
        state.quest_ui.platform = Some(1);
        let mut book = QuestBook::new(901);
        book.quests.push(Quest {
            id: 100,
            name: "Q".to_string(),
            description: String::new(),
            main: false,
            prerequisites: Vec::new(),
            objectives: vec![crate::campaign::quest::Objective {
                text: "Reach the gate".to_string(),
                goal: Goal::Reach {
                    x: 5,
                    y: 5,
                    range: 1,
                },
                text_id: 0,
                line_id: 0,
                answer_id: 0,
            }],
            reward: crate::campaign::quest::Reward::default(),
            title_id: 0,
            detail_id: 0,
        });
        state.quest_ui.book = book.clone();
        state.quest_ui.saved = book;
        state.quest_ui.selected = Some(100);
        let markers = vec![crate::project::MapMarker {
            name: "Gate A".to_string(),
            map: "Campaign\\001_liannon".to_string(),
            cell: (12, 10),
            radius: 3,
        }];

        let runner = PanelRunner::new(egui::vec2(1280.0, 800.0));
        let _ = runner.pass(&mut state, &markers, Vec::new());
        let output = runner.pass(&mut state, &markers, Vec::new());
        let combo = text_centers(&output, "a named place")
            .into_iter()
            .next()
            .expect("the marker combo is drawn");
        let _ = runner.click(&mut state, &markers, combo);

        // The popup offers the marker with its Remove beside it.
        let output = runner.pass(&mut state, &markers, Vec::new());
        let entry = text_centers(&output, "Gate A (12,10 +3)")
            .into_iter()
            .next()
            .expect("the marker is offered");
        let remove = text_nearest(&output, "Remove", entry)
            .expect("the Remove sits beside the offered marker");
        let _ = runner.click(&mut state, &markers, remove);
        // The frame's ask is drained into the section's own state on the next pass.
        let _ = runner.pass(&mut state, &markers, Vec::new());

        let removed = state
            .take_marker_remove()
            .expect("the click asks the shell to remove");
        assert_eq!(removed.0, "Gate A");
        assert_eq!(removed.1, "Campaign\\001_liannon");
        assert!(state.take_marker_remove().is_none(), "taken once");
    }

    /// EDAUD-49 review: while the quest's map has no platform row (no map file names the
    /// marker), the save-as button is disabled with the reason — a marker with an empty map
    /// file is one no map ever draws. The real click on it does nothing.
    #[test]
    fn the_save_as_marker_is_refused_without_a_map_file() {
        use crate::campaign::data::PlatformRow;
        use crate::campaign::quest::{Goal, Quest, QuestBook};

        let mut state = CampaignEditState::new();
        let mut data = CampaignData::default();
        data.platforms.insert(
            1,
            PlatformRow {
                // The campaign's platform row names no map file: the marker would have
                // nowhere to sit.
                file: String::new(),
                kind: 1,
                string_id: 0,
                order: 1,
            },
        );
        state.data = Some(data);
        state.view = View::Quests;
        state.quest_ui.platform = Some(1);
        let mut book = QuestBook::new(901);
        book.quests.push(Quest {
            id: 100,
            name: "Q".to_string(),
            description: String::new(),
            main: false,
            prerequisites: Vec::new(),
            objectives: vec![crate::campaign::quest::Objective {
                text: "Reach the gate".to_string(),
                goal: Goal::Reach {
                    x: 5,
                    y: 5,
                    range: 1,
                },
                text_id: 0,
                line_id: 0,
                answer_id: 0,
            }],
            reward: crate::campaign::quest::Reward::default(),
            title_id: 0,
            detail_id: 0,
        });
        state.quest_ui.book = book.clone();
        state.quest_ui.saved = book;
        state.quest_ui.selected = Some(100);

        let runner = PanelRunner::new(egui::vec2(1280.0, 800.0));
        let _ = runner.pass(&mut state, &[], Vec::new());
        let output = runner.pass(&mut state, &[], Vec::new());
        let button = text_centers(&output, "Save the place as a marker")
            .into_iter()
            .next()
            .expect("the save-as button is drawn, disabled");
        state.quest_ui.marker_name = "Nowhere".to_string();
        let _ = runner.click(&mut state, &[], button);
        assert!(
            state.quest_ui.marker_add.is_none() && state.take_marker_add().is_none(),
            "a disabled save-as asks for nothing"
        );
    }

    #[test]
    fn the_text_browser_draws_a_new_row_untranslated_and_filters_to_missing_translations() {
        let row = |language: u8, content: &str| crate::campaign::data::TextRow {
            language,
            dialog: 0,
            tag: String::new(),
            content: content.to_string(),
        };
        let mut data = CampaignData::default();
        data.texts.insert(7, vec![row(1, "Hello"), row(2, "Hallo")]);
        // A new row: the prefilled language 1 holds the text, language 2 is empty.
        data.texts.insert(900, vec![row(1, "New line"), row(2, "")]);
        let mut state = CampaignEditState::new();
        state.data = Some(data);
        state.language = 2;
        state.missing_only = true;
        state.text_pick = Some(900);

        let output = frame(&mut state);
        assert!(!output.shapes.is_empty());
        let data = state.data.as_ref().expect("the data stays loaded");
        assert_eq!(data.missing_translations(), vec![900]);
        assert!(data.untranslated(900, 2));
        assert!(!data.untranslated(900, 1));

        // The filter off lists every id; the picked id stays on screen.
        state.missing_only = false;
        let output = frame(&mut state);
        assert!(!output.shapes.is_empty());
        assert_eq!(state.text_pick, Some(900));
    }

    #[test]
    fn a_missing_install_is_an_error_not_a_panic() {
        let mut state = CampaignEditState::new();
        state.load(Path::new("C:\\no\\such\\install"));
        // The read runs off the UI thread (EDAUD-46); the wait-for-it path applies the error.
        assert!(state.load_job().is_some());
        state.follow_load_blocking();
        assert!(state.data.is_none());
        let error = state.error.clone().unwrap_or_default();
        assert!(error.contains("GameData.cff"), "{error}");
        let output = frame(&mut state);
        assert!(!output.shapes.is_empty());
    }

    /// The corpus: the panel opens the Captain's dialog, the line form writes a line into the
    /// project's mod copy, and the tree re-reads with it.
    #[test]
    fn the_corpus_dialog_form_writes_a_line_the_tree_then_shows() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let dir = std::env::temp_dir().join(format!("sf-campaign-view-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut state = CampaignEditState::new();
        state.mod_dir = dir.display().to_string();
        state.load(Path::new(&install));
        state.follow_load_blocking();
        state.open_npc(3260);
        assert_eq!(state.error, None);
        assert_eq!(state.map, Some(63));
        assert_eq!(state.npc, Some(3260));
        assert_eq!(state.dialog_handler, 0);
        let count = match state.detail() {
            Detail::Npc { handlers, .. } => handlers.first().map(|h| h.lines.len()).unwrap_or(0),
            other => panic!(
                "the Captain's dialog is shown: {}",
                matches!(other, Detail::Nothing)
            ),
        };
        assert!(count >= 2, "{count} lines");

        state.line_form = LineForm {
            kind: 0,
            tag: "captain901".to_string(),
            text: "Eine Zeile aus dem Formular.".to_string(),
            answer: String::new(),
            at: "0".to_string(),
            write_text: true,
            action: String::new(),
        };
        apply_dialog_action(&mut state, 3260, DialogStructureAction::AddLine, count);
        assert_eq!(state.error, None, "{:?}", state.dialog_notice);
        let scripts = state.scripts().expect("the map's scripts");
        let first = scripts
            .npc(3260)
            .and_then(|dialog| dialog.handlers.first())
            .expect("the first handler");
        assert_eq!(first.lines[0].tag, "captain901");
        assert_eq!(first.lines[0].text, "Eine Zeile aus dem Formular.");
        assert_eq!(first.lines.len(), count + 1);
        assert!(dir.join("script").join("p63").join("n3260.lua").is_file());
        assert!(dir.join("data").join("2016.json").is_file());
        // The panel draws with the dialog editor on screen.
        let output = frame(&mut state);
        assert!(!output.shapes.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_corpus_opens_the_chain_its_quests_and_its_dialogs() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let mut state = CampaignEditState::new();
        state.install = install.clone();
        state.load(Path::new(&install));
        state.follow_load_blocking();
        assert!(state.error.is_none(), "{:?}", state.error);
        let names: Vec<String> = state.chains.iter().map(|c| c.campaign.clone()).collect();
        // The install's own folders (table 2052 also names cut and test folders); the three
        // campaigns are the ones a player knows.
        assert_eq!(
            names.first().map(String::as_str),
            Some("Campaign"),
            "{names:?}"
        );
        for wanted in ["Campaign", "Campaign2", "Campaign3"] {
            assert!(names.iter().any(|name| name == wanted), "{names:?}");
        }
        assert_eq!(state.chain().map(|c| c.maps.len()), Some(21));
        assert_eq!(state.map, Some(63));
        // The view starts on the game's language (1), not the text table's lowest (0, German).
        assert_eq!(state.language(), 1);
        // The tutorial is the campaign's hidden start slot (PLAY-01-06), listed apart from the
        // chain: `Type` 0, file `Campaign\tutorial`, platform 78.
        let chain = state.chain().expect("the first campaign");
        assert_eq!(chain.tutorial.as_ref().map(|m| m.platform), Some(78));
        assert!(!chain.maps.iter().any(|m| m.platform == 78));
        assert_eq!(
            chain.tutorial.as_ref().map(|m| m.title.as_str()),
            Some("Tutorial")
        );
        // The first map is read on selection: three doors, each resolved.
        let doors = state
            .map_node()
            .and_then(|n| n.portals.clone())
            .expect("Greyfell's portals are read");
        assert_eq!(doors.len(), 3);
        assert_eq!(doors.first().and_then(|p| p.to_platform), Some(1));
        // Its scripts are read too.
        assert!(state.scripts().is_some_and(|s| s.files > 100));
        // The tutorial is selectable like a map: its own map file's two doors are read.
        state.select_map(78);
        assert_eq!(state.map, Some(78));
        assert_eq!(
            state
                .map_node()
                .and_then(|n| n.portals.as_ref())
                .map(Vec::len),
            Some(2)
        );
        // Selecting Liannon reads that map's quests and Darius's dialog.
        state.select_map(1);
        assert!(state.scripts().is_some_and(|s| s.npc(1240).is_some()));
        assert!(state.scripts().is_some_and(|s| s.quests.contains(&46)));
        // The panel opens on the map's first quest, with its table-2061 row in the form, so the
        // quest row editor is on screen without a click.
        assert!(state.quest.is_some());
        assert!(state.quest_form.as_ref().is_some_and(|form| !form.is_new));
        state.npc = Some(1240);
        assert!(matches!(state.detail(), Detail::Npc { npc: 1240, .. }));
        let output = frame(&mut state);
        assert!(!output.shapes.is_empty());
        // And the quest side draws as a quest detail.
        state.npc = None;
        state.quest = state
            .scripts()
            .and_then(|s| s.quests.iter().next().copied());
        assert!(
            matches!(state.detail(), Detail::Quest { .. }),
            "{:?}",
            state.quest
        );
        // The cross-link: quest 46 is named by Darius's (npc 1240) begin handlers.
        state.quest = Some(46);
        match state.detail() {
            Detail::Quest { dialogs, .. } => assert!(dialogs.contains(&1240), "{dialogs:?}"),
            _ => panic!("quest 46 is in the list"),
        }
        let output = frame(&mut state);
        assert!(!output.shapes.is_empty());
    }
    /// EDAUD-23: a picked cell lands where the asker wanted it - the add-map form's portal cell
    /// fields, or a quest objective's Reach place.
    #[test]
    fn a_picked_cell_lands_in_the_form_that_asked() {
        let mut state = CampaignEditState::new();
        // The add-map form's portal cell.
        state.ask_cell_pick(PickTarget::AddPortalCell);
        let target = state.take_cell_pick_request().expect("the pick is asked");
        assert_eq!(target, PickTarget::AddPortalCell);
        assert!(state.take_cell_pick_request().is_none(), "taken once");
        state.deliver_cell(PickTarget::AddPortalCell, (12, 34));
        assert_eq!(state.add.portal_x, "12");
        assert_eq!(state.add.portal_y, "34");

        // A quest objective's Reach place: a fresh book on a platform with no data, one new
        // quest, one Reach step.
        let data = crate::campaign::data::CampaignData::default();
        state.quest_ui.open(&data, 1);
        state
            .quest_ui
            .apply_step(&data, "new=Reach the gate")
            .expect("the new quest");
        state
            .quest_ui
            .apply_step(&data, "objective=reach")
            .expect("the Reach step");
        let quest = state.quest_ui.selected.expect("the new quest is selected");
        state.deliver_cell(PickTarget::QuestReach(quest, 0), (40, 50));
        let q = state.quest_ui.book.quest(quest).expect("the quest");
        match &q.objectives[0].goal {
            crate::campaign::quest::Goal::Reach { x, y, .. } => {
                assert_eq!((*x, *y), (40, 50));
            }
            other => panic!("the step is a Reach step, got {other:?}"),
        }
        // A step that is no Reach step, or a gone one, refuses with the error line.
        state.deliver_cell(PickTarget::QuestReach(999, 0), (1, 1));
        assert!(state.error.is_some());
    }
}
