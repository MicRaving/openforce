// SPDX-License-Identifier: GPL-3.0-or-later
//! The save editor's quest panel: the book a save carries, its tree, and a write to a new file.
//!
//! The shell's wiring is one call — `savegame::show(ui, &mut SaveQuestState)` — plus
//! `SaveQuestState::new()`; the state's install field starts from `SPELLFORCE_INSTALL`, like the
//! campaign and table editors' fields. `set_mod_dir` is optional: with a project's mod folder the
//! quest titles come from the project's text overlays too, like the campaign view.
//!
//! [`open`] is the entry point a `savegame:PATH` script step calls: it opens the save and makes the
//! panel show itself, so a capture of a scripted run finds the book on screen.
//!
//! The panel never writes where it read: [`crate::savegame::book::QuestSave::write`] names a new
//! file (default `<save>_edited.sav` beside the source) and refuses the source path.
//!
//! A state change is **staged**: the panel computes what the engine's rules would do to the other
//! quests ([`crate::savegame::rules::Plan`], `QUEST-01-4`: the first step chain, the parents, the
//! solved counter, the step that follows) and shows it before the edit is applied. "apply the
//! game's rules" (on by default) turns the rules on and off; with them off one row is written
//! directly. Every applied edit is one undo step.
//!
//! What the panel shows, and why:
//!
//! * the save's map (`0x1C`) and the platform dumps it carries, with the table-2052 platform each
//!   dump belongs to (`P209_Kathai.sav` -> `Campaign3`'s `P209_Kathai`);
//! * the book as a tree: top-level quests in the order they entered the book (the row's running
//!   index, `QUEST-01-3`), steps (child quests, `QUEST-01-1`) ascending by id under their parent;
//! * per row: the state (`kDbQuestState`), the solved counter and the running index, with the
//!   title and detail text from tables 2061 -> 2016 in the chosen language (`QUEST-01-1`);
//! * a scope filter by map or campaign: the quests the map's scripts name
//!   (`campaign::scripts::scan_platform`) or the union over a campaign's maps. This is a
//!   *script* reach, not a field of the book: the save stores no map or campaign per quest.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

use crate::campaign::data::{campaign_of, CampaignData, DEFAULT_LANGUAGE};
use crate::campaign::scripts::{scan_platform, MapScripts};
use crate::savegame::book::{
    is_human, platform_of_dump, platform_of_map_path, ApplyReport, QuestSave, QuestState,
    WriteReport,
};
use crate::savegame::rules::{self, Flags, Plan, QuestTree};
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{
    self, BadgeTone, ButtonKind, ListRow, PaneSide, PropertyField, PropertyState,
};

/// The scope the list is filtered to.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum Scope {
    /// Every row of the book.
    #[default]
    All,
    /// The quests this map's scripts name.
    Map(u32),
    /// The quests the scripts of every map of this campaign folder name.
    Campaign(String),
}

/// The save editor's quest page state.
pub struct SaveQuestState {
    /// The install folder the titles are read from.
    install: String,
    /// The project's mod folder, when the shell names one.
    mod_dir: String,
    /// The save path typed into the open form.
    save_field: String,
    /// The file the edited book is written to.
    output: String,
    data: Option<CampaignData>,
    /// Table 2061's nesting, built with `data` (`QUEST-01-4`).
    tree: QuestTree,
    save: Option<QuestSave>,
    /// The selected row: `(player, quest)` — the book's key.
    selected: Option<(u32, u32)>,
    /// A state edit shown before it is applied.
    pending: Option<Pending>,
    /// Apply the game's dependent changes to a state edit (`QUEST-01-4`); on by default.
    rules: bool,
    /// The `SubQuestActivate` flag the staged begin carries.
    sub_activate: bool,
    /// The `ActivateNextQuest` flag the staged solve carries.
    activate_next: bool,
    /// A caller outside the form opened a save ([`open`]): the panel shows itself.
    reveal: bool,
    language: u8,
    scope: Scope,
    filter: String,
    /// The quests each platform's scripts name, read once per platform.
    scripts: BTreeMap<u32, MapScripts>,
    /// The campaign whose script quests were gathered, and those quests.
    campaign_quests: Option<(String, BTreeSet<u32>)>,
    notice: Option<String>,
    error: Option<String>,
    /// The discard button's second click: a discard is not undoable, so the first click asks
    /// (EDAUD-17).
    confirm_discard: bool,
    /// The project History's hook: one step per applied edit (EDAUD-02), so the book's edits
    /// are undone by key like every other editor's, not only by the panel's button.
    steps: crate::ui::history::Hook,
    /// Bumped whenever the open save changes (opened or closed): the shell forgets the
    /// history's SaveGame steps when it does, as a new save has none of them.
    open_serial: u64,
}

/// A state edit the panel shows before it is applied.
#[derive(Clone, Debug)]
struct Pending {
    player: u32,
    quest: u32,
    target: QuestState,
    /// The message the target stands for ([`rules::Edit::for_state`]).
    edit: rules::Edit,
    plan: Plan,
}

impl Default for SaveQuestState {
    fn default() -> Self {
        Self::new()
    }
}

impl SaveQuestState {
    /// No save yet; the fields start from the environment.
    pub fn new() -> Self {
        SaveQuestState {
            install: std::env::var("SPELLFORCE_INSTALL").unwrap_or_default(),
            mod_dir: String::new(),
            save_field: String::new(),
            output: String::new(),
            data: None,
            tree: QuestTree::default(),
            save: None,
            selected: None,
            pending: None,
            rules: true,
            sub_activate: true,
            activate_next: true,
            reveal: false,
            language: DEFAULT_LANGUAGE,
            scope: Scope::All,
            filter: String::new(),
            scripts: BTreeMap::new(),
            campaign_quests: None,
            notice: None,
            error: None,
            confirm_discard: false,
            steps: crate::ui::history::Hook::new(),
            open_serial: 0,
        }
    }

    /// The project's mod folder (the folder the project file lives in).
    pub fn set_mod_dir(&mut self, dir: Option<&Path>) {
        if let Some(dir) = dir {
            self.mod_dir = dir.display().to_string();
        }
    }

    /// The game folder the editor reads (Settings: Project, Game folder).
    pub fn set_install(&mut self, dir: &Path) {
        self.install = dir.display().to_string();
    }

    /// The display language.
    pub fn language(&self) -> u8 {
        self.language
    }

    /// The open save, when one is open.
    pub fn save(&self) -> Option<&QuestSave> {
        self.save.as_ref()
    }

    /// Read the install's quest definitions and text, for the titles.
    pub fn load_data(&mut self) {
        let typed = self.install.trim();
        if typed.is_empty() {
            self.error = Some("no install folder: the titles stay quest ids".to_string());
            return;
        }
        let mod_dir = self.mod_dir.trim();
        let mod_dir = (!mod_dir.is_empty()).then(|| PathBuf::from(mod_dir));
        match CampaignData::load(Path::new(typed), mod_dir.as_deref()) {
            Ok(data) => {
                self.language = data.display_language();
                self.tree = QuestTree::of(&data);
                self.data = Some(data);
                self.error = None;
            }
            Err(e) => {
                self.data = None;
                self.tree = QuestTree::default();
                self.error = Some(e);
            }
        }
    }

    /// Open the save in the path field and read its book.
    pub fn open(&mut self) {
        let path = PathBuf::from(self.save_field.trim());
        self.open_path(&path);
    }

    /// Open one save file. The titles are read from the install when it is not loaded yet.
    pub fn open_path(&mut self, path: &Path) {
        match QuestSave::open(path) {
            Ok(save) => {
                self.output = save.default_output().display().to_string();
                self.save_field = path.display().to_string();
                self.selected = save.rows().first().map(|r| (r.player, r.quest));
                self.notice = Some(format!(
                    "Opened {}: {} quests, saved on {}",
                    path.file_name().map_or_else(
                        || path.display().to_string(),
                        |n| n.to_string_lossy().into_owned()
                    ),
                    save.rows().len(),
                    if save.map_path().is_empty() {
                        "an unnamed map"
                    } else {
                        save.map_path()
                    }
                ));
                self.save = Some(save);
                self.error = None;
                self.pending = None;
                self.scope = Scope::All;
                self.scripts.clear();
                self.campaign_quests = None;
                self.open_serial = self.open_serial.wrapping_add(1);
                if self.data.is_none() {
                    self.load_data();
                }
            }
            Err(e) => {
                self.save = None;
                self.selected = None;
                self.pending = None;
                self.error = Some(e);
                self.open_serial = self.open_serial.wrapping_add(1);
            }
        }
    }

    /// Bumped whenever the open save changed (opened or closed): the shell forgets the project
    /// History's SaveGame steps when it does (EDAUD-02).
    pub fn save_serial(&self) -> u64 {
        self.open_serial
    }

    /// Stage a state edit: compute the rules' writes, or the one row when they are off, and keep
    /// them for the preview. Nothing changes until [`SaveQuestState::apply_pending`].
    pub fn stage(&mut self, player: u32, quest: u32, target: QuestState) {
        let Some(save) = &self.save else {
            self.error = Some("no save is open".to_string());
            return;
        };
        let plan = if self.rules {
            save.plan(
                &self.tree,
                player,
                quest,
                target,
                Flags {
                    sub_activate: self.sub_activate,
                    activate_next: self.activate_next,
                },
            )
        } else {
            save.plan_single(player, quest, target)
        };
        if plan.is_empty() {
            self.pending = None;
            let why = plan
                .notes
                .first()
                .cloned()
                .unwrap_or_else(|| "the edit would change nothing".to_string());
            self.error = Some(format!("quest {quest}: {why}"));
            return;
        }
        self.error = None;
        self.pending = Some(Pending {
            player,
            quest,
            target,
            edit: rules::Edit::for_state(target),
            plan,
        });
        // The preview is drawn under the selected quest: a staged edit selects its quest, so a
        // scripted stage (`savequest:Q,S`) shows it like a click does.
        self.selected = Some((player, quest));
    }

    /// Apply the staged edit as one undo step.
    pub fn apply_pending(&mut self) {
        let Some(pending) = self.pending.take() else {
            return;
        };
        let Some(save) = &mut self.save else {
            self.error = Some("no save is open".to_string());
            return;
        };
        let report: ApplyReport = save.apply(pending.player, &pending.plan);
        self.notice = Some(if report.changed {
            // One applied edit is one project History step (EDAUD-02): the name the dock's row
            // and the title bar's undo hover read.
            self.steps.note(
                crate::ui::history::Owner::SaveGame,
                format!("quest {} -> {}", pending.quest, pending.target.label()),
            );
            let created = match report.created {
                0 => String::new(),
                n => format!(
                    ", {n} new row{} at the next running index",
                    crate::ui::widgets::plural_suffix(n)
                ),
            };
            format!("quest {} -> {} ({}): {} write{}{created}; press \"Write the edited save\" to keep \
                 it",
                pending.quest,
                pending.target.label(),
                pending.edit.label(),
                report.writes
            , crate::ui::widgets::plural_suffix(report.writes))
        } else {
            format!(
                "quest {} -> {}: nothing changed",
                pending.quest,
                pending.target.label()
            )
        });
        self.error = None;
    }

    /// Throw the staged edit away.
    pub fn cancel_pending(&mut self) {
        if self.pending.take().is_some() {
            self.notice = Some("the staged edit was cancelled".to_string());
        }
    }

    /// Stage a state edit from the raw words of a script step (`savegame:PATH#quest=425,state=4`):
    /// the player and the state are the book's own (`kDbQuestState`, `QUEST-01-2`). The preview is
    /// then on screen for a capture; nothing is applied.
    pub fn stage_words(&mut self, player: u32, quest: u32, state: u32) {
        self.stage(player, quest, QuestState(state));
    }

    /// Undo the last applied edit; `true` when one was undone (the project History's routing
    /// reads it, EDAUD-02).
    pub fn undo(&mut self) -> bool {
        let Some(save) = &mut self.save else {
            return false;
        };
        if save.undo() {
            self.pending = None;
            self.error = None;
            self.notice = Some("the last edit was undone".to_string());
            true
        } else {
            self.notice = Some("there is no edit to undo".to_string());
            false
        }
    }

    /// Bring the last undone edit back (EDAUD-02); `true` when one was brought back.
    pub fn redo(&mut self) -> bool {
        let Some(save) = &mut self.save else {
            return false;
        };
        if save.redo() {
            self.pending = None;
            self.error = None;
            self.notice = Some("the undone edit was brought back".to_string());
            true
        } else {
            self.notice = Some("there is no undone edit to bring back".to_string());
            false
        }
    }

    /// Whether the open save has an edit that can be undone.
    pub fn can_undo(&self) -> bool {
        self.save.as_ref().is_some_and(QuestSave::can_undo)
    }

    /// Whether the open save has an undone edit to bring back (EDAUD-02).
    pub fn can_redo(&self) -> bool {
        self.save.as_ref().is_some_and(QuestSave::can_redo)
    }

    /// Take the steps the book committed since the shell last drained them (once per frame).
    pub fn take_steps(&mut self) -> Vec<crate::ui::history::Step> {
        self.steps.take()
    }

    /// Whether the open save has edits the one Save (or the panel's Write) has not written yet:
    /// the "Save your work first?" guard covers them like every other editor's.
    pub fn has_unsaved(&self) -> bool {
        self.save.as_ref().is_some_and(QuestSave::is_dirty)
    }

    /// Write the edited book to the output field's path and say so in the panel.
    pub fn write(&mut self) {
        match self.write_now() {
            Ok(report) => {
                self.notice = Some(if report.changed {
                    let added = match report.added {
                        0 => String::new(),
                        n => format!(", {n} added"),
                    };
                    format!(
                        "wrote {} ({} bytes): {} book rows{added}, next index {}",
                        report.path.display(),
                        report.bytes,
                        report.rows,
                        report.head
                    )
                } else {
                    format!(
                        "wrote {} ({} bytes): no quest changed, so it is a copy of the source",
                        report.path.display(),
                        report.bytes
                    )
                });
                self.error = None;
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// The write the one Save runs for the book: to the output field's path, which must be named
    /// (`Err` names the file that still needs a name). A written book is no longer unsaved.
    pub fn write_now(&mut self) -> Result<WriteReport, String> {
        let Some(save) = &self.save else {
            return Err("no save is open".to_string());
        };
        let out = self.output.trim().to_string();
        if out.is_empty() {
            return Err("no output file: the edited save needs a new name".to_string());
        }
        let report = save.write(Path::new(&out))?;
        if let Some(save) = &mut self.save {
            save.mark_written();
        }
        Ok(report)
    }

    /// A quest's title in the chosen language, else the id.
    fn title(&self, quest: u32) -> String {
        match &self.data {
            Some(data) => data.quest_title(quest, self.language),
            None => format!("quest {quest}"),
        }
    }

    /// A quest's detail text in the chosen language (empty when there is none).
    fn detail_text(&self, quest: u32) -> String {
        match &self.data {
            Some(data) => data.quest_detail(quest, self.language),
            None => String::new(),
        }
    }

    /// The quest definition's parent (0 for a top-level quest), when table 2061 is loaded.
    fn parent_of(&self, quest: u32) -> u32 {
        self.data
            .as_ref()
            .and_then(|data| data.quests.get(&quest))
            .map(|definition| definition.parent)
            .unwrap_or(0)
    }

    /// Whether table 2061 marks the quest as a main quest.
    fn is_main(&self, quest: u32) -> bool {
        self.data
            .as_ref()
            .and_then(|data| data.quests.get(&quest))
            .is_some_and(|definition| definition.main)
    }

    /// The quests the current scope keeps. `None` keeps every row.
    fn scope_quests(&self) -> Option<&BTreeSet<u32>> {
        match &self.scope {
            Scope::All => None,
            Scope::Map(platform) => self.scripts.get(platform).map(|s| &s.quests),
            Scope::Campaign(campaign) => self
                .campaign_quests
                .as_ref()
                .filter(|(name, _)| name == campaign)
                .map(|(_, quests)| quests),
        }
    }

    /// Read what the current scope needs: the map's scripts, or those of every map of a campaign.
    fn ensure_scope_scripts(&mut self) {
        let Some(data) = &self.data else {
            return;
        };
        match self.scope.clone() {
            Scope::All => {}
            Scope::Map(platform) => {
                self.scripts
                    .entry(platform)
                    .or_insert_with(|| scan_platform(data, platform));
            }
            Scope::Campaign(campaign) => {
                let cached = self
                    .campaign_quests
                    .as_ref()
                    .is_some_and(|(name, _)| name == &campaign);
                if !cached {
                    let mut quests = BTreeSet::new();
                    for platform in data.platforms_in(&campaign) {
                        let scripts = self
                            .scripts
                            .entry(platform)
                            .or_insert_with(|| scan_platform(data, platform));
                        quests.extend(scripts.quests.iter().copied());
                    }
                    self.campaign_quests = Some((campaign, quests));
                }
            }
        }
    }

    /// Whether a row passes the text filter and the scope.
    fn row_visible(&self, player: u32, quest: u32) -> bool {
        if let Some(quests) = self.scope_quests() {
            if !quests.contains(&quest) {
                return false;
            }
        }
        let _ = player;
        let _ = player;
        // The shared rule: every word in the id or the title (EDAUD-15).
        crate::ui::widgets::search_matches(
            self.filter.trim(),
            &format!("{} {}", quest, self.title(quest)),
        )
    }
}

/// One line of the tree the list draws.
struct TreeRow {
    player: u32,
    quest: u32,
    depth: usize,
    state: QuestState,
    counter: u16,
    order: u16,
    title: String,
    main: bool,
    /// Whether table 2061 has the quest at all.
    known: bool,
}

/// The book's rows as a tree: top-level quests in book order, steps ascending by id.
///
/// The rows are the book's; the nesting is the definitions' (`ParentQuestID`, `QUEST-01-1`). A row
/// whose parent is not in the visible set (parent 0, a filtered-out parent, or a quest the table
/// does not carry) is shown at the top level, and a parent chain longer than 32 is cut rather than
/// followed (a broken table must not loop the view).
fn tree_rows(state: &SaveQuestState) -> Vec<TreeRow> {
    let Some(save) = &state.save else {
        return Vec::new();
    };
    let rows = save.rows();
    let visible: Vec<usize> = rows
        .iter()
        .enumerate()
        .filter(|(_, row)| state.row_visible(row.player, row.quest))
        .map(|(index, _)| index)
        .collect();
    let in_visible = |player: u32, quest: u32| {
        visible.iter().any(|&index| {
            rows.get(index)
                .is_some_and(|row| row.player == player && row.quest == quest)
        })
    };
    let mut children: BTreeMap<(u32, u32), Vec<usize>> = BTreeMap::new();
    let mut roots: Vec<usize> = Vec::new();
    for &index in &visible {
        let Some(row) = rows.get(index) else {
            continue;
        };
        let parent = state.parent_of(row.quest);
        if parent != 0 && in_visible(row.player, parent) {
            children
                .entry((row.player, parent))
                .or_default()
                .push(index);
        } else {
            roots.push(index);
        }
    }
    for list in children.values_mut() {
        list.sort_by_key(|&index| rows.get(index).map(|row| row.quest).unwrap_or(0));
    }
    roots.sort_by_key(|&index| {
        rows.get(index)
            .map(|row| (row.order, row.quest))
            .unwrap_or((0, 0))
    });

    let mut out = Vec::new();
    let mut seen: BTreeSet<usize> = BTreeSet::new();
    let mut stack: Vec<(usize, usize)> = roots.iter().rev().map(|&index| (index, 0)).collect();
    while let Some((index, depth)) = stack.pop() {
        if depth > 32 || !seen.insert(index) {
            continue;
        }
        let Some(row) = rows.get(index) else {
            continue;
        };
        out.push(tree_row(state, row.player, row.quest, depth));
        if let Some(list) = children.get(&(row.player, row.quest)) {
            for &child in list.iter().rev() {
                stack.push((child, depth + 1));
            }
        }
    }
    // A parent cycle leaves rows no root reaches; they are shown at the top level rather than
    // hidden (the engine asserts on such a chain, DIALOG-01-12).
    for &index in &visible {
        if seen.contains(&index) {
            continue;
        }
        if let Some(row) = rows.get(index) {
            out.push(tree_row(state, row.player, row.quest, 0));
        }
    }
    out
}

fn tree_row(state: &SaveQuestState, player: u32, quest: u32, depth: usize) -> TreeRow {
    let (state_word, counter, order) = state
        .save
        .as_ref()
        .and_then(|save| save.row(player, quest))
        .map(|row| (row.state, row.counter, row.order))
        .unwrap_or((0, 0, 0));
    TreeRow {
        player,
        quest,
        depth,
        state: QuestState(state_word),
        counter,
        order,
        title: state.title(quest),
        main: state.is_main(quest),
        known: state
            .data
            .as_ref()
            .is_some_and(|data| data.quests.contains_key(&quest)),
    }
}

/// One row of the detail panel: the selected quest, owned so the state can change while it draws.
struct Detail {
    player: u32,
    quest: u32,
    title: String,
    text: String,
    state: QuestState,
    counter: u16,
    order: u16,
    main: bool,
    known: bool,
    parent: Option<(u32, String)>,
    /// The quest's steps that the book carries: id, title, state.
    steps: Vec<(u32, String, QuestState)>,
}

/// The selected row as the detail panel draws it.
fn detail(state: &SaveQuestState) -> Option<Detail> {
    let (player, quest) = state.selected?;
    let save = state.save.as_ref()?;
    let row = save.row(player, quest)?;
    let parent = state.parent_of(quest);
    let parent = (parent != 0).then(|| (parent, state.title(parent)));
    let steps = save
        .rows()
        .iter()
        .filter(|r| r.player == player && state.parent_of(r.quest) == quest)
        .map(|r| (r.quest, state.title(r.quest), QuestState(r.state)))
        .collect();
    Some(Detail {
        player,
        quest,
        title: state.title(quest),
        text: state.detail_text(quest),
        state: QuestState(row.state),
        counter: row.counter,
        order: row.order,
        main: state.is_main(quest),
        known: state
            .data
            .as_ref()
            .is_some_and(|data| data.quests.contains_key(&quest)),
        parent,
        steps,
    })
}

/// What the detail panel's controls ask for.
enum Action {
    Select(u32, u32),
    /// Stage a state change for preview.
    Stage(u32, u32, QuestState),
    SetCounter(u32, u32, u16),
    /// Apply the staged edit.
    ApplyPending,
    /// Throw the staged edit away.
    CancelPending,
    Undo,
}

/// The panel. The shell calls this from `app.rs`'s Campaign section.
///
/// The collapsing header is drawn here (not by the shell) so a save opened by [`open`] can make
/// the panel show itself for a capture; `reveal` is spent on the frame it is set.
pub fn show(ui: &mut egui::Ui, state: &mut SaveQuestState) {
    let open = if state.reveal {
        state.reveal = false;
        Some(true)
    } else {
        None
    };
    egui::CollapsingHeader::new("Edit a saved game's quests")
        .id_salt("savequest")
        .default_open(false)
        .open(open)
        .show(ui, |ui| panel(ui, state));
}

/// Open a save for the `savegame:PATH` script step (and any other caller that has a path): the
/// panel is revealed, the book is read, and the quest titles are loaded from the install.
///
/// A failed read is the only error: without an install the book still opens and its titles stay
/// quest ids (the panel says so in its own status line).
pub fn open(state: &mut SaveQuestState, path: &Path) -> Result<(), String> {
    state.open_path(path);
    if state.save.is_none() {
        return Err(state
            .error
            .clone()
            .unwrap_or_else(|| format!("{}: no save opened", path.display())));
    }
    state.reveal = true;
    Ok(())
}

/// The panel's content, inside the collapsing header.
fn panel(ui: &mut egui::Ui, state: &mut SaveQuestState) {
    ui.label(
        egui::RichText::new(
            "Open one of the game's saved games to see which quests it has started or solved, \
             and change a quest's state. The save that was read is never overwritten.",
        )
        .small()
        .weak(),
    );
    open_form(ui, state);
    status_line(ui, state);
    if state.save.is_none() {
        return;
    }
    state.ensure_scope_scripts();
    ui.separator();
    filter_row(ui, state);
    egui::Panel::left("savequest_book")
        .resizable(true)
        .default_size(420.0)
        .size_range(260.0..=640.0)
        .frame(egui::Frame::NONE)
        .show(ui, |ui| {
            widgets::pane(
                ui,
                PaneSide::List,
                Some(Icon::Book),
                "Quest book",
                Some("every quest this save knows"),
                |ui| book_panel(ui, state),
            );
        });
    let (title, caption) = match state.selected {
        Some((_, quest)) => (
            format!("Quest {quest}"),
            state.is_main(quest).then_some("main quest"),
        ),
        None => ("Quest".to_string(), None),
    };
    widgets::pane(
        ui,
        PaneSide::Centre,
        Some(Icon::Campaign),
        &title,
        caption,
        |ui| {
            egui::ScrollArea::vertical()
                .auto_shrink([false, false])
                .show(ui, |ui| detail_panel(ui, state));
        },
    );
}

/// The save and output fields and the open/write buttons.
fn open_form(ui: &mut egui::Ui, state: &mut SaveQuestState) {
    ui.label(
        egui::RichText::new(if state.install.trim().is_empty() {
            // The one shared sentence, with this section's own consequence (EDAUD-19).
            format!(
                "{} Quest titles stay ids until then.",
                crate::ui::style::NO_GAME_FOLDER
            )
        } else {
            format!("Game folder: {}", state.install)
        })
        .small()
        .weak(),
    );
    egui::Grid::new("savequest-open")
        .num_columns(2)
        .spacing([style::SPACE_2, style::SPACE_1])
        .show(ui, |ui| {
            let dim = style::theme(ui.ctx()).dim;
            ui.label(egui::RichText::new("Saved game").color(dim));
            crate::ui::dialog::path_row(
                ui,
                &mut state.save_field,
                "a saved game file (.sav) from the game's save folder",
                540.0,
                crate::ui::dialog::Pick::File(crate::ui::dialog::SAVES),
            );
            ui.end_row();
            ui.label(egui::RichText::new("Save changes as").color(dim));
            crate::ui::dialog::path_row(
                ui,
                &mut state.output,
                "a new file; the save that was read is never written",
                540.0,
                crate::ui::dialog::Pick::Save(crate::ui::dialog::SAVES),
            );
            ui.end_row();
        });
    ui.horizontal_wrapped(|ui| {
        if widgets::button(
            ui,
            ButtonKind::Default,
            Some(Icon::Folder),
            "Open",
            true,
            "read the quest book of the saved game named above",
        )
        .clicked()
        {
            state.open();
        }
        if widgets::button(
            ui,
            ButtonKind::Default,
            Some(Icon::Redo),
            "Reload titles",
            true,
            "read the quest titles from the game folder again",
        )
        .clicked()
        {
            state.load_data();
        }
        let open = state.save.is_some();
        let write = widgets::button(
            ui,
            ButtonKind::Primary,
            Some(Icon::Save),
            "Write the edited save",
            open,
            if open {
                "write the book to the new file; the save that was read stays as it is"
            } else {
                "open a saved game first"
            },
        )
        .clicked();
        if write {
            state.write();
        }
        let dirty = state.save.as_ref().is_some_and(QuestSave::is_dirty);
        let can_undo = state.can_undo();
        if widgets::button(
            ui,
            ButtonKind::Ghost,
            Some(Icon::Undo),
            "Undo edit",
            can_undo,
            if can_undo {
                "take back the last applied edit"
            } else {
                "there is no edit to undo"
            },
        )
        .clicked()
        {
            state.undo();
        }
        // A discard re-reads the save and drops every edit; it is not undoable, so the first
        // click only asks (EDAUD-17; the undoable deletes ask nothing).
        if widgets::button(
            ui,
            ButtonKind::Danger,
            Some(Icon::Trash),
            if dirty && state.confirm_discard {
                "Discard every edit?"
            } else {
                "Discard edits"
            },
            dirty,
            if dirty && state.confirm_discard {
                "click again: read the save again and drop every edit (there is no undo)"
            } else if dirty {
                "the edits are not undoable: the first click asks, the second discards"
            } else {
                "there is no edit to discard"
            },
        )
        .clicked()
        {
            if state.confirm_discard {
                let path = state.save.as_ref().map(|s| s.source_path().to_path_buf());
                if let Some(path) = path {
                    state.open_path(&path);
                }
                state.confirm_discard = false;
            } else {
                state.confirm_discard = true;
            }
        } else if !dirty {
            state.confirm_discard = false;
        }
        if dirty {
            widgets::badge(ui, BadgeTone::Accent, "edited, not written");
        }
    });
}

/// The last answer and the save's own facts.
fn status_line(ui: &mut egui::Ui, state: &SaveQuestState) {
    if let Some(error) = &state.error {
        ui.colored_label(crate::ui::style::EMBER_FORGE.error, error);
    }
    if let Some(notice) = &state.notice {
        ui.label(egui::RichText::new(notice).weak());
    }
    let Some(save) = &state.save else {
        ui.label(
            egui::RichText::new(
                "Open a save game. Its player database (DB.sav) carries the quest book; the \
                 editor changes a quest's state and solved counter and writes the whole save \
                 to a new file.",
            )
            .weak(),
        );
        return;
    };
    let map = platform_of_map_path_of(state, save);
    ui.horizontal_wrapped(|ui| {
        ui.label(format!("{} quests in this save", save.rows().len()));
        if let Some((platform, title, campaign)) = map {
            ui.separator();
            ui.label(format!("map {title} (platform {platform}, {campaign})"));
        } else if !save.map_path().is_empty() {
            ui.separator();
            ui.label(format!("map {}", save.map_path()));
        }
    });
    for note in save.notes() {
        ui.colored_label(crate::ui::style::EMBER_FORGE.accent, plain_note(note));
    }
}

/// A reader note in the words of someone who edits quests: the container's own phrasing ("chunk
/// 0x1b5a ... preserved verbatim; this crate decodes no layout for it") says only that the editor
/// leaves that part of the save alone.
fn plain_note(note: &str) -> String {
    if note.contains("preserved verbatim") && note.starts_with("chunk ") {
        return "A part of this save is not edited here; it is written back exactly as it was."
            .to_string();
    }
    note.to_string()
}

/// The save's own map as `(platform, title, campaign folder)`, when the install names it.
fn platform_of_map_path_of(
    state: &SaveQuestState,
    save: &QuestSave,
) -> Option<(u32, String, String)> {
    let data = state.data.as_ref()?;
    let platform = platform_of_map_path(data, save.map_path())?;
    let campaign = data
        .platforms
        .get(&platform)
        .map(|row| campaign_of(&row.file))
        .unwrap_or_else(|| "other".to_string());
    Some((platform, data.map_title(platform), campaign))
}

/// The language, the scope filter and the text filter.
fn filter_row(ui: &mut egui::Ui, state: &mut SaveQuestState) {
    ui.horizontal_wrapped(|ui| {
        let languages = state
            .data
            .as_ref()
            .map(CampaignData::languages)
            .unwrap_or_else(|| vec![state.language]);
        let current = state.language;
        egui::ComboBox::from_id_salt("savequest_language")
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
                        state.language = language;
                    }
                }
            });
        ui.separator();
        let mut scope = state.scope.clone();
        let scope_label = match &scope {
            Scope::All => "all book rows".to_string(),
            Scope::Map(platform) => format!("map: {}", map_name(state, *platform)),
            Scope::Campaign(campaign) => format!("campaign: {campaign}"),
        };
        egui::ComboBox::from_id_salt("savequest_scope")
            .selected_text(scope_label)
            .show_ui(ui, |ui| {
                if ui
                    .selectable_label(scope == Scope::All, "all book rows")
                    .clicked()
                {
                    scope = Scope::All;
                }
                for (platform, title) in save_platforms(state) {
                    if ui
                        .selectable_label(
                            scope == Scope::Map(platform),
                            format!("map: {title} ({platform})"),
                        )
                        .clicked()
                    {
                        scope = Scope::Map(platform);
                    }
                }
                for campaign in save_campaigns(state) {
                    if ui
                        .selectable_label(
                            scope == Scope::Campaign(campaign.clone()),
                            format!("campaign: {campaign}"),
                        )
                        .clicked()
                    {
                        scope = Scope::Campaign(campaign);
                    }
                }
            });
        if scope != state.scope {
            state.scope = scope;
            state.campaign_quests = None;
        }
        ui.separator();
        crate::ui::widgets::search_field(ui, &mut state.filter, "Filter: id or title");
    });
}

/// A platform's name for the filter labels.
fn map_name(state: &SaveQuestState, platform: u32) -> String {
    state
        .data
        .as_ref()
        .map(|data| data.map_title(platform))
        .unwrap_or_else(|| format!("platform {platform}"))
}

/// The platforms the save's dumps name, with their titles.
fn save_platforms(state: &SaveQuestState) -> Vec<(u32, String)> {
    let (Some(save), Some(data)) = (&state.save, &state.data) else {
        return Vec::new();
    };
    let mut out: Vec<(u32, String)> = Vec::new();
    for dump in save.dumps() {
        if let Some(platform) = platform_of_dump(data, dump) {
            if !out.iter().any(|(id, _)| *id == platform) {
                out.push((platform, data.map_title(platform)));
            }
        }
    }
    out
}

/// The campaign folders the save's platforms belong to.
fn save_campaigns(state: &SaveQuestState) -> Vec<String> {
    let Some(data) = &state.data else {
        return Vec::new();
    };
    let mut out: Vec<String> = Vec::new();
    for (platform, _) in save_platforms(state) {
        if let Some(row) = data.platforms.get(&platform) {
            let campaign = campaign_of(&row.file);
            if !out.contains(&campaign) {
                out.push(campaign);
            }
        }
    }
    out
}

/// The book as a tree, one line per row.
fn book_panel(ui: &mut egui::Ui, state: &mut SaveQuestState) {
    let rows = tree_rows(state);
    if rows.is_empty() {
        ui.label(
            egui::RichText::new(
                "No row matches. The scope keeps the quests a map's or campaign's scripts name; a \
                 quest the save never entered is not in the book at all (state 0 is a row, not a \
                 missing one).",
            )
            .weak(),
        );
        return;
    }
    let selected = state.selected;
    let mut clicked = None;
    // The rows beyond the cap wait for the scope's filter (a book of an old save can hold
    // thousands; EDAUD-45): the drawn count says so instead of drawing them all.
    const MAX_ROWS: usize = 800;
    let (shown, hidden) = match rows.get(..MAX_ROWS) {
        Some(shown) if rows.len() > MAX_ROWS => (shown, rows.len() - MAX_ROWS),
        _ => (&rows[..], 0usize),
    };
    egui::ScrollArea::vertical()
        .id_salt("savequest_rows")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for row in shown {
                let indent = "    ".repeat(row.depth);
                let mark = if row.main { "* " } else { "" };
                let title = format!("{indent}{mark}{}  {}", row.quest, row.title);
                let mut facts = if is_human(row.player) {
                    "you".to_string()
                } else {
                    format!("player {}", row.player)
                };
                if row.counter != 0 {
                    facts.push_str(&format!("  \u{b7}  x{}", row.counter));
                }
                if !row.known {
                    facts.push_str("  \u{b7}  not in the quest table");
                }
                let subtitle = format!("{indent}{facts}");
                let state_word = row.state.label();
                let tip = format!("{}  {}  [{state_word}]\n{facts}", row.quest, row.title);
                let content = ListRow {
                    subtitle: Some(&subtitle),
                    selected: selected == Some((row.player, row.quest)),
                    badge: Some((&state_word, state_tone(row.state))),
                    tooltip: Some(&tip),
                    ..ListRow::new(&title)
                };
                let id = egui::Id::unique(("savequest_row", row.player, row.quest));
                if widgets::list_row(ui, id, content).clicked() {
                    clicked = Some((row.player, row.quest));
                }
            }
            if hidden > 0 {
                ui.label(
                    egui::RichText::new(format!(
                        "… {hidden} more row{}: narrow the scope or the filter to see them",
                        crate::ui::widgets::plural_suffix(hidden)
                    ))
                    .weak()
                    .small(),
                );
            }
        });
    if let Some((player, quest)) = clicked {
        state.selected = Some((player, quest));
    }
}

/// The badge tone of a quest state.
fn state_tone(state: QuestState) -> BadgeTone {
    if state == QuestState::SOLVED {
        BadgeTone::Ok
    } else if state == QuestState::ACTIVE {
        BadgeTone::Accent
    } else {
        BadgeTone::Neutral
    }
}

/// A small heading inside the quest's pane.
fn section(ui: &mut egui::Ui, text: &str) {
    ui.label(
        egui::RichText::new(text)
            .strong()
            .color(style::theme(ui.ctx()).dim),
    );
}

/// The kit's switch with its words; a click on either flips it. Returns whether it changed.
fn switch(ui: &mut egui::Ui, value: &mut bool, words: &str, hint: &str) -> bool {
    let before = *value;
    ui.horizontal(|ui| {
        widgets::toggle(ui, value, hint);
        let label = ui.add(egui::Label::new(words).sense(egui::Sense::click()));
        if label.on_hover_text(hint).clicked() {
            *value = !*value;
        }
    });
    *value != before
}

/// The width of the solved counter's field row: the label, a short number and the reset slot.
const COUNTER_ROW: f32 = 240.0;

/// The selected quest's row: its state, its counter, its definition and its steps.
fn detail_panel(ui: &mut egui::Ui, state: &mut SaveQuestState) {
    let Some(detail) = detail(state) else {
        ui.label(egui::RichText::new("Pick a quest on the left.").weak());
        return;
    };
    let mut actions: Vec<Action> = Vec::new();
    if !detail.known {
        widgets::badge(ui, BadgeTone::Accent, "not a quest of the installed game");
    }
    ui.label(
        egui::RichText::new(detail.title.clone())
            .strong()
            .size(style::HEADING),
    );
    if !detail.text.is_empty() {
        ui.label(&detail.text);
    }
    ui.label(
        egui::RichText::new(format!(
            "quest {} of player {} · entry {} in the book · {}",
            detail.quest,
            detail.player,
            detail.order,
            detail
                .parent
                .as_ref()
                .map(|(id, title)| format!("a step of quest {id} ({title})"))
                .unwrap_or_else(|| "a main-level quest".to_string())
        ))
        .small()
        .weak(),
    );
    ui.separator();

    section(ui, "State of this quest");
    ui.horizontal_wrapped(|ui| {
        for named in QuestState::NAMED {
            let chosen = detail.state == named;
            if widgets::chip(ui, &named.label(), chosen).clicked() {
                actions.push(Action::Stage(detail.player, detail.quest, named));
            }
        }
        if detail.state.named().is_none() {
            ui.label(format!("(the row carries {})", detail.state.label()));
        }
    });
    ui.horizontal_wrapped(|ui| {
        if switch(
            ui,
            &mut state.rules,
            "do what the game does",
            "apply the game's dependent changes to a state edit",
        ) {
            state.pending = None;
        }
        if state.rules {
            if switch(
                ui,
                &mut state.sub_activate,
                "open its first step",
                "SubQuestActivate",
            ) {
                state.pending = None;
            }
            if switch(
                ui,
                &mut state.activate_next,
                "open the following step",
                "ActivateNextQuest",
            ) {
                state.pending = None;
            }
        }
        if widgets::button(
            ui,
            ButtonKind::Ghost,
            Some(Icon::Undo),
            "Undo",
            true,
            "take back the last applied edit",
        )
        .clicked()
        {
            actions.push(Action::Undo);
        }
    });
    ui.label(
        egui::RichText::new(
            "With \"do what the game does\" on, a change plays out as in the game: making a \
             quest active also opens its first step and the quests it belongs to; solving it adds \
             one to its counter and opens the next step; unsolvable and known change only this \
             quest; unknown just clears it. The two switches after it say which of those follow-ups \
             to include. Click a state to stage the change: it is previewed below and applied \
             only when you press Apply.",
        )
        .small()
        .weak(),
    );
    let mut counter = detail.counter;
    let hint = "solving a quest adds 1; the save keeps the count";
    let changed = ui
        .scope(|ui| {
            ui.set_max_width(COUNTER_ROW);
            widgets::property_row(
                ui,
                "Solved counter",
                &PropertyState::new("", None),
                PropertyField::Widget,
                None,
                hint,
                |ui| {
                    ui.add(egui::DragValue::new(&mut counter).range(0..=u16::MAX))
                        .on_hover_text(hint)
                        .changed()
                },
            )
            .value
        })
        .inner;
    if changed && counter != detail.counter {
        actions.push(Action::SetCounter(detail.player, detail.quest, counter));
    }
    ui.label(egui::RichText::new(hint).small().weak());
    if let Some(pending) = state
        .pending
        .clone()
        .filter(|p| p.player == detail.player && p.quest == detail.quest)
    {
        ui.separator();
        section(
            ui,
            &format!(
                "Staged edit \u{2014} {} (quest {} -> {})",
                pending.edit.label(),
                pending.quest,
                pending.target.label()
            ),
        );
        ui.label(egui::RichText::new(explain(pending.edit, state.rules)).weak());
        for line in preview_lines(state, &pending) {
            ui.label(egui::RichText::new(line).small());
        }
        for note in &pending.plan.notes {
            ui.colored_label(crate::ui::style::EMBER_FORGE.accent, note);
        }
        ui.horizontal(|ui| {
            if widgets::button(
                ui,
                ButtonKind::Primary,
                Some(Icon::Check),
                "Apply",
                true,
                "make the staged edit, as one undo step",
            )
            .clicked()
            {
                actions.push(Action::ApplyPending);
            }
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                None,
                "Cancel",
                true,
                "drop the staged edit",
            )
            .clicked()
            {
                actions.push(Action::CancelPending);
            }
        });
    }

    ui.separator();
    section(ui, "Steps (child quests of this one)");
    if detail.steps.is_empty() {
        ui.label(
            egui::RichText::new(
                "No step of this quest is in the save yet. A step is a quest that belongs to this \
                 one; it shows up here once the player has reached it.",
            )
            .weak(),
        );
    }
    for (quest, title, step_state) in &detail.steps {
        let text = format!("{quest}  {title}");
        let state_word = step_state.label();
        let tip = format!("{text}  [{state_word}]");
        let content = ListRow {
            selected: state.selected == Some((detail.player, *quest)),
            badge: Some((&state_word, state_tone(*step_state))),
            tooltip: Some(&tip),
            ..ListRow::new(&text)
        };
        let id = egui::Id::unique(("savequest_step", detail.player, *quest));
        if widgets::list_row(ui, id, content).clicked() {
            actions.push(Action::Select(detail.player, *quest));
        }
    }
    for action in actions {
        apply(state, action);
    }
}

/// What the rules edit does, in the panel's words.
fn explain(edit: rules::Edit, rules_on: bool) -> String {
    if !rules_on {
        return "The rules are off: this writes the one row and leaves every other quest as it is."
            .to_string();
    }
    match edit {
        rules::Edit::Begin => "The quest becomes active; its first step chain follows (active, or \
                                unknown when SubQuestActivate is off), and every parent that is \
                                unknown or solved becomes active (QUEST-01-4)."
            .to_string(),
        rules::Edit::Solve => "The quest becomes solved and its solved counter counts up by one; \
                               when ActivateNextQuest is set, the step that follows it in its \
                               parent's steps becomes active. The parents are not touched."
            .to_string(),
        rules::Edit::ChangeState => "The engine's change of state writes this row only, and only \
                                     the states 1..3; no other quest changes."
            .to_string(),
        rules::Edit::Direct => "No engine message writes this state: the row changes and nothing \
                                else does."
            .to_string(),
    }
}

/// The staged edit's writes as the panel words them, with the game's titles.
fn preview_lines(state: &SaveQuestState, pending: &Pending) -> Vec<String> {
    let mut out = Vec::with_capacity(pending.plan.writes.len());
    for write in &pending.plan.writes {
        let change = match write.before {
            Some(before) => format!("{} -> {}", before.label(), write.state.label()),
            None => format!("no row -> {} (a new row)", write.state.label()),
        };
        let mut line = format!(
            "quest {} {}: {change}  [{}]",
            write.quest,
            state.title(write.quest),
            write.why.label()
        );
        if write.counter == rules::Counter::PlusOne {
            line.push_str(", solved counter +1");
        }
        out.push(line);
    }
    out
}

/// Apply one edit to the open save.
fn apply(state: &mut SaveQuestState, action: Action) {
    match action {
        Action::Select(player, quest) => {
            state.selected = Some((player, quest));
            state.pending = None;
        }
        Action::Stage(player, quest, target) => state.stage(player, quest, target),
        Action::SetCounter(player, quest, counter) => {
            if let Some(save) = &mut state.save {
                if save.set_counter(player, quest, counter) {
                    state.notice = Some(format!(
                        "quest {quest} (player {player}) solved counter -> {counter}"
                    ));
                }
            }
        }
        Action::ApplyPending => {
            state.apply_pending();
        }
        Action::CancelPending => state.cancel_pending(),
        Action::Undo => {
            state.undo();
        }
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
    use sf_gamesave::scripts::{QuestBook, QuestRow, HUMAN_PLAYER};

    /// A v3 container over `(id word, version, payload)` chunks, uncompressed (a raw chunk
    /// repeats its size in the second size word).
    fn container(chunks: &[(u32, u16, Vec<u8>)]) -> Vec<u8> {
        let mut out = Vec::new();
        for word in [0xDD72_DD12u32, 3, 1, 0xA1, 0] {
            out.extend_from_slice(&word.to_le_bytes());
        }
        for (id, version, payload) in chunks {
            out.extend_from_slice(&id.to_le_bytes());
            out.extend_from_slice(&0u16.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(&version.to_le_bytes());
            out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
            out.extend_from_slice(payload);
        }
        out
    }

    /// A save image whose `DB.sav` dump carries one active quest row.
    fn image() -> Vec<u8> {
        let book = QuestBook {
            head: 1,
            rows: vec![QuestRow {
                player: HUMAN_PLAYER,
                quest: 424,
                state: 3,
                counter: 0,
                order: 0,
                spare: 0,
            }],
        }
        .encode();
        let mut dump = vec![0u8; 63];
        dump[..6].copy_from_slice(b"DB.sav");
        dump.extend_from_slice(&container(&[(0x0812, 2, book)]));
        container(&[(0x24, 1, dump)])
    }

    fn temp(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!(
            "openforce-savequest-view-{}-{name}",
            std::process::id()
        ))
    }

    #[test]
    fn open_reads_a_save_and_reveals_the_panel() {
        let path = temp("open.sav");
        std::fs::write(&path, image()).unwrap();
        let mut state = SaveQuestState::new();
        // Without an install the book still opens: the titles stay quest ids.
        state.install.clear();
        open(&mut state, &path).unwrap();
        assert!(state.reveal);
        assert_eq!(state.save().expect("the save is open").rows().len(), 1);
        assert_eq!(state.output, temp("open_edited.sav").display().to_string());
        let _ = std::fs::remove_file(&path);
    }

    #[test]
    fn open_reports_a_save_it_cannot_read() {
        let path = temp("missing.sav");
        let _ = std::fs::remove_file(&path);
        let mut state = SaveQuestState::new();
        let error = open(&mut state, &path).unwrap_err();
        assert!(error.contains("read "), "{error}");
        assert!(state.save().is_none());
        assert!(!state.reveal);
    }

    /// The book's write is the one Save's: after it the open save is no longer unsaved (the
    /// save-first guard would otherwise keep asking), and a write with no output path names the
    /// file that still needs a name (EDAUD-01).
    #[test]
    fn writing_the_book_marks_it_written() {
        let path = temp("written.sav");
        std::fs::write(&path, image()).unwrap();
        let mut state = SaveQuestState::new();
        state.install.clear();
        open(&mut state, &path).unwrap();
        state.selected = Some((HUMAN_PLAYER, 424));
        state.stage(HUMAN_PLAYER, 424, QuestState::SOLVED);
        state.apply_pending();
        assert!(
            state.save().is_some_and(QuestSave::is_dirty),
            "an applied edit waits: {:?}",
            state.error
        );
        let out = state.output.clone();
        let report = state.write_now().unwrap();
        assert!(report.changed);
        assert!(Path::new(&out).is_file(), "{out}");
        assert!(
            !state.save().unwrap().is_dirty(),
            "the written book owes nothing"
        );
        // The same write with no output field says what is missing.
        state.output.clear();
        let error = state.write_now().unwrap_err();
        assert!(error.contains("needs a new name"), "{error}");
        let _ = std::fs::remove_file(&path);
        let _ = std::fs::remove_file(&out);
    }

    /// The panel draws a whole frame with a book open — the header, the tree, the detail pane and
    /// the staged-edit block — without a window (the layout rules of `Panel` inside a collapsing
    /// header are exercised here, not only in the shell).
    #[test]
    fn the_panel_draws_a_book_with_a_staged_edit() {
        let path = temp("draw.sav");
        std::fs::write(&path, image()).unwrap();
        let mut state = SaveQuestState::new();
        state.install.clear();
        open(&mut state, &path).unwrap();
        state.selected = Some((HUMAN_PLAYER, 424));
        state.stage(HUMAN_PLAYER, 424, QuestState::SOLVED);
        assert!(state.pending.is_some(), "{:?}", state.error);

        let ctx = egui::Context::default();
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| show(ui, &mut state));
        let shapes = output.shapes.len();
        // Nothing applies the font-atlas deltas here; they must not be dropped unhandled.
        output.textures_delta.clear();
        assert!(shapes > 0, "the panel drew nothing");
        let _ = std::fs::remove_file(&path);
    }
}
