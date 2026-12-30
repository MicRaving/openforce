// SPDX-License-Identifier: GPL-3.0-or-later
//! The Campaign tab's quest editor and map progression panels (round 70).
//!
//! The quest editor edits a [`QuestBook`] (one map's quests) as a list plus a flow view, with
//! pickers that name characters, items and places instead of ids; "Write quests" hands the book
//! to [`quest::write_book`]. The map progression panel draws a [`Progression`] (maps in wrapped
//! rows, their portals named on each card, the lock on each) and writes a lock with
//! [`progress::write_lock`]. Neither panel runs a script; every write goes through the module that
//! generates the game's files.

use std::collections::{BTreeMap, BTreeSet};

use crate::campaign::chain::Chain;
use crate::campaign::data::CampaignData;
use crate::campaign::progress::{Lock, Progression};
use crate::campaign::quest::{
    self, Finding, Goal, GoalKind, MapFacts, Objective, QuestBook, MAX_OBJECTIVES,
};
use crate::catalog::Kind;
use crate::ui::icons::Icon;
use crate::ui::widgets::{self, BadgeTone, ListRow};

/// A character of the map a goal can name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Character {
    pub npc: u32,
    pub name: String,
    pub cell: (u16, u16),
}

/// A named place of the map.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Place {
    pub label: String,
    pub cell: (u16, u16),
}

/// The quest editor's state. The one campaign editor (UX-18) keeps the undo stack and the
/// History hook; this state only holds the map's book and what the view shows.
#[derive(Default)]
pub struct QuestUi {
    /// A "Pick on map" the quest form asked for (EDAUD-23): the quest id and the objective
    /// index whose Reach place the picked cell becomes. Taken by the campaign view.
    pub pick_request: Option<(u32, usize)>,
    /// The name typed for a "Save the place as a marker" (EDAUD-49).
    pub marker_name: String,
    /// A named place to add to the project: the name, the map file the marker sits on, the
    /// cell and the reach (EDAUD-49). Taken by the campaign view.
    pub marker_add: Option<(String, String, (u16, u16), u16)>,
    /// A marker to remove from the project: its name and the map file it sits on, as the
    /// marker combo's Remove asked (EDAUD-49 review). Taken by the campaign view.
    pub marker_remove: Option<(String, String)>,
    pub platform: Option<u32>,
    pub book: QuestBook,
    /// The book as last written (or read from the mod): what a write replaces.
    pub saved: QuestBook,
    pub selected: Option<u32>,
    pub flow: bool,
    pub facts: MapFacts,
    pub characters: Vec<Character>,
    pub places: Vec<Place>,
    /// The search text of the picker that is open (one at a time).
    pub search: String,
    /// Scroll the list to [`Self::selected`] on the next draw (a Go/select step picked it out of
    /// view).
    pub scroll_selected: bool,
    /// A Rename command asked to focus the selected quest's name field (EDAUD-29).
    pub focus_name: bool,
    pub notice: Option<String>,
    pub error: Option<String>,
    // Map progression.
    pub progression: Option<Progression>,
    /// "Read the maps" clicked (or the shown progression gone stale): the campaign state reads
    /// the chain's maps off the UI thread and applies the progression when done (EDAUD-46).
    pub(crate) progression_request: bool,
    pub link: Option<usize>,
    pub lock: Lock,
    /// The first objective row's Remove button, its centre in window points the last frame the
    /// form was drawn (the `probe quests.objective-remove` of a click step): a press there must
    /// reach the button, not the row's drag hit (EDAUD-49 review).
    pub objective_remove_at: Option<egui::Pos2>,
}

/// The story characters a map's bytes carry: one per NPC id, named by its unit's catalogue name.
fn characters_of(data: &CampaignData, bytes: &[u8]) -> Vec<Character> {
    let mut out = Vec::new();
    if let Ok(npcs) = crate::campaign::link::npcs_of(bytes) {
        let mut seen = BTreeSet::new();
        for (cell, unit, npc) in npcs {
            if !seen.insert(npc) {
                continue;
            }
            let name = data
                .catalog
                .entry(Kind::Units, unit)
                .map_or_else(|| format!("unit {unit}"), |e| e.name.clone());
            out.push(Character {
                npc: u32::from(npc),
                name,
                cell,
            });
        }
    }
    out
}

impl QuestUi {
    /// The map read the progression page asked for, once (EDAUD-46).
    pub fn take_progression_request(&mut self) -> bool {
        std::mem::take(&mut self.progression_request)
    }

    /// The Map tab saved a map: when it is the quest page's map (same file name), read its story
    /// characters again, so a unit linked in the left bar is in the pickers at once
    /// (EDITOR-CAMPAIGN 3a). Returns whether the list was refreshed.
    pub fn refresh_characters(&mut self, data: &CampaignData, saved: &std::path::Path) -> bool {
        let Some(platform) = self.platform else {
            return false;
        };
        let ours = data
            .map_path(platform)
            .and_then(|p| p.file_name().map(|n| n.to_ascii_lowercase()));
        let theirs = saved.file_name().map(|n| n.to_ascii_lowercase());
        if ours.is_none() || ours != theirs {
            return false;
        }
        let Some(bytes) = crate::staged::read(saved) else {
            return false;
        };
        self.characters = characters_of(data, &bytes);
        true
    }

    /// Open a map's quests: its book from the mod, its characters and places.
    pub fn open(&mut self, data: &CampaignData, platform: u32) {
        self.platform = Some(platform);
        self.book = quest::load_book(data, platform);
        self.saved = self.book.clone();
        self.selected = self.book.quests.first().map(|q| q.id);
        let items: BTreeSet<u16> = data
            .catalog
            .entries(Kind::Items)
            .iter()
            .map(|e| e.id)
            .collect();
        let map = data.map_path(platform);
        self.facts = quest::map_facts(map.as_deref(), items);
        self.characters.clear();
        self.places.clear();
        let bytes = map
            .and_then(|p| crate::staged::read(&p))
            .unwrap_or_default();
        self.characters = characters_of(data, &bytes);

        if let Ok(doc) = sf_map::MapDocument::parse(&bytes) {
            for (i, s) in doc.views.start_points.iter().enumerate() {
                self.places.push(Place {
                    label: format!("Start point {}", i + 1),
                    cell: (s.w0, s.w1),
                });
            }
        }
        if let Ok(portals) = crate::campaign::link::portals_of(&bytes) {
            for (cell, id) in portals {
                let to = data
                    .portals
                    .get(&id)
                    .map_or_else(|| "nowhere".to_string(), |r| data.map_title(r.platform));
                self.places.push(Place {
                    label: format!("Portal to {to}"),
                    cell,
                });
            }
        }
        for c in &self.characters {
            self.places.push(Place {
                label: format!("Beside {} ({})", c.name, c.npc),
                cell: c.cell,
            });
        }
        self.notice = Some(format!(
            "{}: {} quest{} in the mod, {} character{} with an NPC id",
            data.map_title(platform),
            self.book.quests.len(),
            crate::ui::widgets::plural_suffix(self.book.quests.len()),
            self.characters.len(),
            crate::ui::widgets::plural_suffix(self.characters.len())
        ));
        self.error = None;
    }

    /// Whether the book differs from what was written.
    pub fn dirty(&self) -> bool {
        self.book != self.saved
    }

    /// The table-2061 keys that are the game's (and the mod's other rows), not this book's.
    fn table(data: &CampaignData, saved: &QuestBook) -> BTreeSet<u32> {
        let own = saved.quest_keys();
        data.quests
            .keys()
            .copied()
            .filter(|k| !own.contains(k))
            .collect()
    }

    pub fn findings(&self, data: &CampaignData) -> Vec<Finding> {
        self.book
            .check(&self.facts, &Self::table(data, &self.saved))
    }

    /// The quest page's findings as the Problems dock's rows (UX-04): this map's book and, once
    /// the map flow was read, the flow's own problems. An adapter only; the two checks stay where
    /// they are.
    pub fn problems(&self, data: &CampaignData) -> Vec<crate::ui::problems::Problem> {
        let Some(platform) = self.platform else {
            return Vec::new();
        };
        let mut rows = crate::campaign::quest::problems(&self.findings(data), platform);
        if let Some(progression) = self.progression.as_ref() {
            let mut known: BTreeSet<u32> = data.quests.keys().copied().collect();
            known.extend(self.book.quest_keys());
            rows.extend(crate::campaign::progress::problems(
                &progression.check(data, &known),
            ));
        }
        rows
    }

    /// Add a quest and select it. The campaign editor's frame difference makes it one named undo
    /// step (UX-18); `_now` keeps the round-70 scripted signature.
    pub fn new_quest(&mut self, data: &CampaignData, name: &str, _now: f64) -> u32 {
        let table: BTreeSet<u32> = data.quests.keys().copied().collect();
        let id = self.book.add_quest(&table, name);
        self.selected = Some(id);
        id
    }

    /// Duplicate the selected quest (the Duplicate command, EDAUD-18): a copy under a fresh id
    /// with the same objectives, named `<name> (copy)`.
    pub fn duplicate_quest(&mut self, data: &CampaignData) -> Result<u32, String> {
        let table: BTreeSet<u32> = data.quests.keys().copied().collect();
        let Some(selected) = self.selected else {
            return Err("no quest is selected".to_string());
        };
        let id = self
            .book
            .duplicate_quest(&table, selected)
            .ok_or_else(|| format!("quest {selected} is not in the book"))?;
        self.selected = Some(id);
        Ok(id)
    }

    /// Write the book into the mod.
    /// The picked cell becomes a Reach objective's place (EDAUD-23). `false` when the quest or
    /// the objective is gone, or the step is no Reach step.
    pub fn set_reach_cell(&mut self, quest: u32, index: usize, cell: (u16, u16)) -> bool {
        let Some(q) = self.book.quest_mut(quest) else {
            return false;
        };
        let Some(objective) = q.objectives.get_mut(index) else {
            return false;
        };
        match &mut objective.goal {
            Goal::Reach { x, y, .. } => {
                *x = cell.0;
                *y = cell.1;
                true
            }
            _ => false,
        }
    }

    pub fn write(&mut self, data: &CampaignData) {
        let mut book = self.book.clone();
        match quest::write_book(data, &mut book, &self.saved, &self.facts) {
            Ok(report) => {
                self.book = book.clone();
                self.saved = book;
                self.error = None;
                self.notice = Some(format!("wrote {} quest{} and {} text{} into {} file{}; Load campaign again to see them in the other pages",
                    report.quests,  crate::ui::widgets::plural_suffix(report.quests),
                    report.texts,  crate::ui::widgets::plural_suffix(report.texts),
                    report.files.len()
                ,  crate::ui::widgets::plural_suffix(report.files.len())));
            }
            Err(e) => self.error = Some(e),
        }
    }

    /// A quest's name from the book, else the table.
    fn quest_name(&self, data: &CampaignData, language: u8, id: u32) -> String {
        self.book
            .quest(id)
            .map(|q| q.name.clone())
            .unwrap_or_else(|| data.quest_title(id, language))
    }

    /// One step of a scripted run (`quests:STEP`): `map=PLATFORM`, `new=NAME`, `select=ID`,
    /// `flow`, `list`, `objective=KIND`, `npc=ID` (the selected quest's last objective),
    /// `write`. A `page=` step is taken by the campaign editor, which maps the old page names to
    /// its views (UX-18).
    pub fn apply_step(&mut self, data: &CampaignData, step: &str) -> Result<(), String> {
        let (key, value) = step.split_once('=').unwrap_or((step, ""));
        let number = |v: &str| {
            v.trim()
                .parse::<u32>()
                .map_err(|_| format!("quests:{key} needs a number: '{v}'"))
        };
        match key.trim() {
            "map" => {
                let platform = number(value)?;
                self.open(data, platform);
            }
            "new" => {
                self.new_quest(data, value.trim(), 0.0);
            }
            "select" => self.selected = Some(number(value)?),
            "flow" => self.flow = true,
            "list" => self.flow = false,
            "objective" => {
                let kind = match value.trim() {
                    "talk" => GoalKind::TalkTo,
                    "kill" => GoalKind::Kill,
                    "collect" => GoalKind::Collect,
                    "reach" => GoalKind::Reach,
                    "deliver" => GoalKind::Deliver,
                    other => return Err(format!("no objective kind '{other}'")),
                };
                let selected = self.selected;
                if let Some(q) = selected.and_then(|id| self.book.quest_mut(id)) {
                    q.objectives.push(Objective {
                        text: kind.label().to_string(),
                        goal: kind.fresh(),
                        text_id: 0,
                        line_id: 0,
                        answer_id: 0,
                    });
                }
            }
            "npc" => {
                let npc = number(value)?;
                let selected = self.selected;
                if let Some(o) = selected
                    .and_then(|id| self.book.quest_mut(id))
                    .and_then(|q| q.objectives.last_mut())
                {
                    set_npc(&mut o.goal, npc);
                }
            }
            "after" => {
                let before = number(value)?;
                let Some(next) = self.selected else {
                    return Err("quests:after needs a selected quest".to_string());
                };
                self.book.link(before, next)?;
            }
            "write" => self.write(data),
            // The scripted reach: the last objective's Reach place and range
            // (`quests:reach=X,Y,RANGE`), what the form's x/y/within fields hold.
            "reach" => {
                let numbers: Vec<u32> = value
                    .split(',')
                    .map(|v| {
                        v.trim()
                            .parse::<u32>()
                            .map_err(|_| format!("quests:reach needs X,Y,RANGE: '{value}'"))
                    })
                    .collect::<Result<_, _>>()?;
                let [x, y, range] = numbers.as_slice() else {
                    return Err(format!("quests:reach needs X,Y,RANGE: '{value}'"));
                };
                let [x, y, range] = [
                    u16::try_from(*x).map_err(|_| "quests:reach: x is past the map")?,
                    u16::try_from(*y).map_err(|_| "quests:reach: y is past the map")?,
                    u16::try_from(*range).map_err(|_| "quests:reach: the reach is past 64")?,
                ];
                let selected = self.selected;
                let Some(o) = selected
                    .and_then(|id| self.book.quest_mut(id))
                    .and_then(|q| q.objectives.last_mut())
                else {
                    return Err("quests:reach needs a selected quest with an objective".to_string());
                };
                match &mut o.goal {
                    Goal::Reach {
                        x: gx,
                        y: gy,
                        range: gr,
                    } => {
                        *gx = x;
                        *gy = y;
                        *gr = range;
                    }
                    _ => {
                        return Err(
                            "quests:reach needs the last objective to be a Reach".to_string()
                        )
                    }
                }
            }
            // The save-as row's ask (`quests:marker=NAME`): the named place the shell writes
            // with the project, as the button hands it over.
            "marker" => {
                let name = value.trim();
                if name.is_empty() {
                    return Err("quests:marker needs a name".to_string());
                }
                let map_file = self
                    .platform
                    .and_then(|platform| data.platforms.get(&platform))
                    .map(|row| row.file.clone())
                    .unwrap_or_default();
                if map_file.is_empty() {
                    return Err("quests:marker: the map has no platform row".to_string());
                }
                let selected = self.selected;
                let Some(goal) = selected
                    .and_then(|id| self.book.quest(id))
                    .and_then(|q| q.objectives.last())
                    .map(|o| o.goal.clone())
                else {
                    return Err(
                        "quests:marker needs a selected quest with an objective".to_string()
                    );
                };
                let Goal::Reach { x, y, range } = goal else {
                    return Err("quests:marker needs the last objective to be a Reach".to_string());
                };
                self.marker_add = Some((name.to_string(), map_file, (x, y), range));
            }
            // The marker combo's Remove (`quests:marker-remove=NAME`), as its click asks.
            "marker-remove" => {
                let name = value.trim();
                if name.is_empty() {
                    return Err("quests:marker-remove needs a name".to_string());
                }
                let map_file = self
                    .platform
                    .and_then(|platform| data.platforms.get(&platform))
                    .map(|row| row.file.clone())
                    .unwrap_or_default();
                if map_file.is_empty() {
                    return Err("quests:marker-remove: the map has no platform row".to_string());
                }
                self.marker_remove = Some((name.to_string(), map_file));
            }
            other => return Err(format!("no quests step '{other}'")),
        }
        Ok(())
    }
}

fn set_npc(goal: &mut Goal, value: u32) {
    match goal {
        Goal::TalkTo { npc, .. } | Goal::Kill { npc } | Goal::Deliver { npc, .. } => *npc = value,
        _ => {}
    }
}

const ERROR: egui::Color32 = crate::ui::style::EMBER_FORGE.error;
const WARN: egui::Color32 = crate::ui::style::EMBER_FORGE.warn;

/// A combo box with a search field: `options` are `(value, label)`; returns the picked value.
fn search_pick<T: Clone>(
    ui: &mut egui::Ui,
    id: impl std::hash::Hash + std::fmt::Debug,
    current: &str,
    search: &mut String,
    width: f32,
    options: &[(T, String)],
) -> Option<T> {
    let mut picked = None;
    egui::ComboBox::from_id_salt(egui::IdSalt::new(id))
        .selected_text(current)
        .width(width)
        .height(320.0)
        .show_ui(ui, |ui| {
            crate::ui::widgets::search_field(ui, search, "Type to search").request_focus();
            let mut shown = 0;
            for (value, label) in options {
                if !crate::ui::widgets::search_matches(search, label) {
                    continue;
                }
                shown += 1;
                if shown > 200 {
                    ui.label(egui::RichText::new("... type more to narrow the list").weak());
                    break;
                }
                if ui.selectable_label(false, label).clicked() {
                    picked = Some(value.clone());
                }
            }
            if shown == 0 {
                ui.label(egui::RichText::new("nothing matches").weak());
            }
        });
    if picked.is_some() {
        search.clear();
    }
    picked
}

/// The Quests view's list: the map's quests, errors red, the New quest button, then the game's
/// own quests the map scripts name (read-only).
pub fn quest_list_pane(
    ui: &mut egui::Ui,
    state: &mut QuestUi,
    data: &CampaignData,
    scripts: Option<&crate::campaign::scripts::MapScripts>,
    language: u8,
    now: f64,
) {
    if state.platform.is_none() {
        ui.label(
            egui::RichText::new(
                "Pick a map in the Maps view first: a quest book belongs to one map.",
            )
            .small()
            .weak(),
        );
        return;
    }
    let findings = state.findings(data);
    quest_list(ui, state, data, scripts, language, &findings, now);
}

/// What the centre asks the campaign editor to do after a click (a shipped quest's text is
/// edited by the editor's one text draft).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum QuestDetailAction {
    EditTitle(u32),
    EditDetail(u32),
}

/// The Quests view's centre: the list / flow switch and the selected quest's form or flow. A
/// quest that is not the book's (the game's own, named by the map scripts) is shown read-only
/// with its text and the two text-edit buttons.
pub fn quest_detail_pane(
    ui: &mut egui::Ui,
    state: &mut QuestUi,
    data: &CampaignData,
    language: u8,
    markers: &[crate::project::MapMarker],
) -> Option<QuestDetailAction> {
    if state.platform.is_none() {
        ui.label(
            egui::RichText::new(
                "Pick a map in the Maps view; its quest book, characters and places then load \
                 here.",
            )
            .small()
            .weak(),
        );
        return None;
    }
    ui.horizontal(|ui| {
        ui.selectable_value(&mut state.flow, false, "List");
        ui.selectable_value(&mut state.flow, true, "Flow");
        // No repeated save reminder here (EDAUD-37): the header's "waits for Save (Ctrl+S)"
        // badge and the title bar's dot already say it; the hover keeps the explanation.
    });
    if let Some(error) = &state.error {
        ui.colored_label(ERROR, error);
    }
    if let Some(notice) = &state.notice {
        ui.label(egui::RichText::new(notice).weak());
    }
    ui.separator();
    let in_book = state.selected.filter(|id| state.book.quest(*id).is_some());
    if in_book.is_none() {
        if let Some(id) = state.selected {
            if data.quests.contains_key(&id) {
                return shipped_quest(ui, data, language, id);
            }
        }
    }
    let findings = state.findings(data);
    if state.flow {
        flow_view(ui, state, &findings);
    } else {
        quest_form(ui, state, data, language, &findings, markers);
    }
    None
}

/// A quest of the game's own: its table row, its texts and steps, and the two text-edit buttons.
fn shipped_quest(
    ui: &mut egui::Ui,
    data: &CampaignData,
    language: u8,
    id: u32,
) -> Option<QuestDetailAction> {
    let definition = data.quests.get(&id)?;
    ui.label(
        egui::RichText::new(data.quest_title(id, language))
            .size(16.0)
            .strong(),
    );
    ui.label(
        egui::RichText::new(format!(
            "quest {id} - the game's own row in the quest table (main quest: {})",
            if definition.main { "yes" } else { "no" }
        ))
        .small()
        .weak(),
    );
    ui.label(data.quest_detail(id, language));
    let mut action = None;
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Edit title")
            .on_hover_text("Edit the title text with the one Save")
            .clicked()
        {
            action = Some(QuestDetailAction::EditTitle(id));
        }
        if ui
            .button("Edit detail")
            .on_hover_text("Edit the detail text with the one Save")
            .clicked()
        {
            action = Some(QuestDetailAction::EditDetail(id));
        }
        ui.label(
            egui::RichText::new("a quest the mod's book does not carry is read-only here")
                .small()
                .color(WARN),
        );
    });
    let steps: Vec<(u32, &crate::campaign::data::QuestDef)> = data
        .quests
        .iter()
        .filter(|(_, def)| def.parent == id)
        .map(|(key, def)| (*key, def))
        .collect();
    if !steps.is_empty() {
        ui.separator();
        ui.label(egui::RichText::new("Steps").small().weak());
        for (key, def) in steps {
            ui.label(format!(
                "{key}  {}{}",
                data.quest_title(key, language),
                if def.main { "  (main)" } else { "" }
            ));
        }
    }
    action
}

/// The quest list's rows: the book's quests, then the game's own that the map scripts name.
fn quest_list(
    ui: &mut egui::Ui,
    state: &mut QuestUi,
    data: &CampaignData,
    scripts: Option<&crate::campaign::scripts::MapScripts>,
    language: u8,
    findings: &[Finding],
    now: f64,
) {
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("New quest")
            .on_hover_text("Add an empty quest; name it and add its objectives")
            .clicked()
        {
            let n = state.book.quests.len() + 1;
            state.new_quest(data, &format!("New quest {n}"), now);
        }
    });
    ui.separator();
    let mut clicked = None;
    let scroll_to = std::mem::take(&mut state.scroll_selected);
    egui::ScrollArea::vertical()
        .id_salt("campaign_quest_list")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if state.book.quests.is_empty() {
                ui.label(egui::RichText::new("No quests on this map yet. Press New quest.").weak());
            }
            // The rows beyond the cap wait for a narrower list (EDAUD-45): the drawn count
            // says so instead of drawing them all.
            const MAX_ROWS: usize = 800;
            let (shown, hidden) = match state.book.quests.get(..MAX_ROWS) {
                Some(shown) if state.book.quests.len() > MAX_ROWS => {
                    (shown, state.book.quests.len() - MAX_ROWS)
                }
                _ => (&state.book.quests[..], 0usize),
            };
            for q in shown {
                let errors = findings
                    .iter()
                    .filter(|f| f.quest == q.id && f.error)
                    .count();
                let title = format!(
                    "{}{}",
                    if q.main { "* " } else { "" },
                    if q.name.is_empty() {
                        "(no name)"
                    } else {
                        &q.name
                    }
                );
                let mut sub = format!(
                    "{} objective{}",
                    q.objectives.len(),
                    crate::ui::widgets::plural_suffix(q.objectives.len())
                );
                if errors > 0 {
                    sub.push_str(&format!(
                        ", {errors} problem{}",
                        crate::ui::widgets::plural_suffix(errors)
                    ));
                }
                if !q.prerequisites.is_empty() {
                    sub.push_str(&format!(
                        ", after {} quest{}",
                        q.prerequisites.len(),
                        crate::ui::widgets::plural_suffix(q.prerequisites.len())
                    ));
                }
                let row = ListRow {
                    icon: Some(Icon::Campaign),
                    subtitle: Some(sub.as_str()),
                    selected: state.selected == Some(q.id),
                    badge: (errors > 0).then_some(("problem", BadgeTone::Error)),
                    tooltip: Some("edit this quest in the centre"),
                    ..ListRow::new(&title)
                };
                if widgets::list_row(ui, egui::Id::unique(("campaign_quest", q.id)), row).clicked()
                {
                    clicked = Some(q.id);
                }
                if scroll_to && state.selected == Some(q.id) {
                    ui.scroll_to_cursor(Some(egui::Align::Center));
                }
            }
            if hidden > 0 {
                ui.label(
                    egui::RichText::new(format!(
                        "… {} more quest{}: the map's book holds them all",
                        hidden,
                        crate::ui::widgets::plural_suffix(hidden)
                    ))
                    .weak()
                    .small(),
                );
            }
            if let Some(scripts) = scripts {
                let game: Vec<u32> = scripts
                    .quests
                    .iter()
                    .copied()
                    .filter(|id| state.book.quest(*id).is_none())
                    .collect();
                if !game.is_empty() {
                    ui.add_space(6.0);
                    ui.separator();
                    ui.label(
                        egui::RichText::new("The game's own quests")
                            .small()
                            .strong()
                            .weak(),
                    );
                    ui.label(
                        egui::RichText::new(
                            "named by this map's scripts; their rows are the quest table's",
                        )
                        .small()
                        .weak(),
                    );
                    for id in game {
                        let name = data.quest_title(id, language);
                        let parent = data.quests.get(&id).map(|def| def.parent).unwrap_or(0);
                        let subtitle = if parent == 0 {
                            format!("the game's own \u{00b7} {id}")
                        } else {
                            format!("step of {parent} \u{00b7} {id}")
                        };
                        // Two levels of indentation at most; a deep step still lists flat.
                        let depth = quest_depth(data, id);
                        let title = format!("{}{name}", "   ".repeat(depth.min(2)));
                        let row = ListRow {
                            icon: Some(Icon::Book),
                            subtitle: Some(subtitle.as_str()),
                            selected: state.selected == Some(id),
                            tooltip: Some(
                                "read its texts and steps; the texts are edited by the one draft",
                            ),
                            ..ListRow::new(&title)
                        };
                        if widgets::list_row(ui, egui::Id::unique(("campaign_game_quest", id)), row)
                            .clicked()
                        {
                            clicked = Some(id);
                        }
                        if scroll_to && state.selected == Some(id) {
                            ui.scroll_to_cursor(Some(egui::Align::Center));
                        }
                    }
                }
            }
        });
    if let Some(id) = clicked {
        state.selected = Some(id);
    }
}

/// How many table-2061 parents a quest has below the campaign root (for the list's indent).
fn quest_depth(data: &CampaignData, id: u32) -> usize {
    let mut depth = 0;
    let mut at = id;
    while depth < 8 {
        let Some(parent) = data.quests.get(&at).map(|def| def.parent) else {
            break;
        };
        if parent == 0 || !data.quests.contains_key(&parent) {
            break;
        }
        depth += 1;
        at = parent;
    }
    depth
}

/// The selected quest's form.
fn quest_form(
    ui: &mut egui::Ui,
    state: &mut QuestUi,
    data: &CampaignData,
    language: u8,
    findings: &[Finding],
    markers: &[crate::project::MapMarker],
) {
    let Some(id) = state.selected.filter(|id| state.book.quest(*id).is_some()) else {
        ui.label(egui::RichText::new("Pick a quest in the list, or press New quest.").weak());
        return;
    };
    // Names for the pickers, owned before the book is borrowed mutably.
    let mut quest_names: Vec<(u32, String)> = state
        .book
        .quests
        .iter()
        .filter(|q| q.id != id)
        .map(|q| (q.id, format!("{} (this map)", q.name)))
        .collect();
    let own = state.book.quest_keys();
    quest_names.extend(
        data.quests
            .iter()
            .filter(|(k, def)| def.parent == 0 && !own.contains(k))
            .map(|(k, _)| (*k, format!("{} ({k})", data.quest_title(*k, language)))),
    );
    let follow_ups = state.book.follow_ups(id);
    let follow_names: Vec<String> = follow_ups
        .iter()
        .map(|f| state.quest_name(data, language, *f))
        .collect();
    let prereq_names: Vec<(u32, String)> = state
        .book
        .quest(id)
        .map(|q| {
            q.prerequisites
                .iter()
                .map(|p| (*p, state.quest_name(data, language, *p)))
                .collect()
        })
        .unwrap_or_default();
    let book_quests: Vec<(u32, String)> = state
        .book
        .quests
        .iter()
        .filter(|q| q.id != id && !follow_ups.contains(&q.id))
        .map(|q| (q.id, q.name.clone()))
        .collect();
    let characters: Vec<(u32, String)> = state
        .characters
        .iter()
        .map(|c| {
            (
                c.npc,
                format!("{} - NPC {} at {},{}", c.name, c.npc, c.cell.0, c.cell.1),
            )
        })
        .collect();
    let items: Vec<(u16, String)> = data
        .catalog
        .entries(Kind::Items)
        .iter()
        .map(|e| (e.id, format!("{} ({})", e.name, e.id)))
        .collect();
    let item_name = |item: u16| {
        if item == 0 {
            "pick an item".to_string()
        } else {
            data.catalog
                .entry(Kind::Items, item)
                .map_or_else(|| format!("item {item}"), |e| e.name.clone())
        }
    };
    let character_name = |npc: u32| {
        if npc == 0 {
            "pick a character".to_string()
        } else {
            state.characters.iter().find(|c| c.npc == npc).map_or_else(
                || format!("NPC {npc} (not on this map)"),
                |c| c.name.clone(),
            )
        }
    };
    let places: Vec<((u16, u16), String)> = state
        .places
        .iter()
        .map(|p| (p.cell, format!("{} ({},{})", p.label, p.cell.0, p.cell.1)))
        .collect();
    let mut remove = false;
    let mut link_follow: Option<u32> = None;
    let mut search = std::mem::take(&mut state.search);
    {
        let Some(q) = state.book.quest_mut(id) else {
            return;
        };
        ui.heading(if q.name.is_empty() {
            "(no name)"
        } else {
            &q.name
        });
        ui.label(
            egui::RichText::new(format!(
                "Quest {} - its objectives are steps {}..{} in the quest book",
                q.id,
                q.step_id(0),
                q.step_id(q.objectives.len().saturating_sub(1))
            ))
            .small()
            .weak(),
        );
        problems(ui, findings.iter().filter(|f| f.quest == id));
        egui::Grid::new("quest_head")
            .num_columns(2)
            .spacing([10.0, 6.0])
            .show(ui, |ui| {
                ui.label("Name");
                let name = ui.add(widgets::line_edit(&mut q.name).desired_width(380.0));
                if state.focus_name {
                    name.request_focus();
                    state.focus_name = false;
                }
                ui.end_row();
                ui.label("Description");
                ui.add(
                    egui::TextEdit::multiline(&mut q.description)
                        .desired_rows(3)
                        .desired_width(380.0)
                        .hint_text("What the quest book says about the quest"),
                );
                ui.end_row();
                ui.label("");
                ui.checkbox(&mut q.main, "Story quest (marked in the quest book)");
                ui.end_row();
            });

        ui.add_space(6.0);
        ui.label(egui::RichText::new("Begins").small().weak());
        ui.horizontal_wrapped(|ui| {
            if prereq_names.is_empty() {
                ui.label("when the map starts");
            } else {
                ui.label("after");
            }
            for (p, name) in &prereq_names {
                if ui
                    .button(format!("{name}  (remove)"))
                    .on_hover_text("Remove this prerequisite")
                    .clicked()
                {
                    q.prerequisites.retain(|x| x != p);
                }
            }
            let choices: Vec<(u32, String)> = quest_names
                .iter()
                .filter(|(k, _)| !q.prerequisites.contains(k))
                .cloned()
                .collect();
            if let Some(p) = search_pick(
                ui,
                ("prereq", id),
                "+ is solved",
                &mut search,
                220.0,
                &choices,
            ) {
                q.prerequisites.push(p);
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Leads on to");
            if follow_names.is_empty() {
                ui.label(egui::RichText::new("nothing yet").weak());
            }
            for name in &follow_names {
                ui.label(egui::RichText::new(name).strong());
            }
            if let Some(next) = search_pick(
                ui,
                ("follow", id),
                "+ follow-up",
                &mut search,
                200.0,
                &book_quests,
            ) {
                link_follow = Some(next);
            }
        });

        ui.add_space(6.0);
        ui.label(egui::RichText::new("Objectives (in order)").small().weak());
        let count = q.objectives.len();
        if count == 0 {
            ui.colored_label(
                WARN,
                "No objectives yet: the player cannot solve this quest until you add one below.",
            );
        }
        let mut swap: Option<(usize, usize)> = None;
        let mut drop: Option<usize> = None;
        // A drag from one card onto another reorders in one step (EDAUD-50); the Up/Down
        // buttons stay for the keyboard.
        let mut dragged_onto: Option<(usize, usize)> = None;
        // A "Pick on map" a Reach objective asked for (EDAUD-23): the campaign view turns it
        // into the one-click cell pick.
        let mut pick_request: Option<(u32, usize)> = None;
        // A "Save the place as a marker" a Reach objective asked for (EDAUD-49): the shell
        // writes it into the project.
        let mut marker_add: Option<(String, String, (u16, u16), u16)> = None;
        // A marker combo's Remove (EDAUD-49 review): the shell drops the marker from the
        // project.
        let mut marker_remove: Option<(String, String)> = None;
        // The last Remove button the cards drew, for the click step's probe.
        let mut remove_at: Option<egui::Pos2> = None;
        // The named places of the map the quest is on (EDAUD-49), with the map's file as the
        // campaign's platform row names it: a picker fills the place, a save-as names a new one.
        let map_file = state
            .platform
            .and_then(|platform| data.platforms.get(&platform))
            .map(|row| row.file.clone())
            .unwrap_or_default();
        let markers: Vec<&crate::project::MapMarker> = markers
            .iter()
            .filter(|marker| marker.map == map_file)
            .collect();
        // One objective card, drawn the same whether the row is in the air or on the ground
        // (the loop calls it once per row).
        let marker_name_field = &mut state.marker_name;
        let mut draw_card =
            |ui: &mut egui::Ui, index: usize, o: &mut crate::campaign::quest::Objective| {
                egui::Frame::group(ui.style()).show(ui, |ui| {
                    // The step's text shares the row with the kind, the two order buttons and
                    // Remove; a fixed 260 pushed Remove past the centre panel's edge at 1280
                    // (quest_save's old-style capture, round 25). The row wraps as well, so every
                    // button stays reachable on a narrow pane.
                    let text_width = (ui.available_width() - 330.0).clamp(120.0, 260.0);
                    ui.horizontal_wrapped(|ui| {
                        ui.label(egui::RichText::new(format!("{}.", index + 1)).strong());
                        let mut kind = o.goal.kind();
                        egui::ComboBox::from_id_salt(("goal_kind", id, index))
                            .selected_text(kind.label())
                            .width(120.0)
                            .show_ui(ui, |ui| {
                                for k in GoalKind::ALL {
                                    ui.selectable_value(&mut kind, k, k.label());
                                }
                            });
                        if kind != o.goal.kind() {
                            o.goal = kind.fresh();
                        }
                        ui.add(
                            widgets::line_edit(&mut o.text)
                                .desired_width(text_width)
                                .hint_text("the step's text in the quest book"),
                        );
                        if ui
                            .add_enabled(index > 0, egui::Button::new("Up"))
                            .on_hover_text("Earlier")
                            .clicked()
                        {
                            swap = Some((index, index - 1));
                        }
                        if ui
                            .add_enabled(index + 1 < count, egui::Button::new("Down"))
                            .on_hover_text("Later")
                            .clicked()
                        {
                            swap = Some((index, index + 1));
                        }
                        let remove = ui.button("Remove").on_hover_text("Remove the objective");
                        // The first row's: a later row can sit below the form's scroll, where
                        // the dock takes the press and a click step would hit nothing.
                        if index == 0 {
                            remove_at = Some(remove.rect.center());
                        }
                        if remove.clicked() {
                            drop = Some(index);
                        }
                    });
                    goal_fields(
                        ui,
                        (id, index),
                        &mut o.goal,
                        &mut search,
                        &characters,
                        &items,
                        &places,
                        &character_name,
                        &item_name,
                        &mut pick_request,
                        &markers,
                        &map_file,
                        marker_name_field,
                        &mut marker_add,
                        &mut marker_remove,
                    );
                });
            };
        for (index, o) in q.objectives.iter_mut().enumerate() {
            let row_id = egui::Id::unique("quest_objective").with(id).with(index);
            // EDAUD-50's drag, with the row's widgets clickable (EDAUD-49 review): egui 0.37's
            // hit-test gives the press to the topmost widget, and `dnd_drag_source` registers
            // its drag hit over its contents — the row's own buttons, pickers and fields
            // would never take a click. The drag hit is registered here, from the row's last
            // rect, before the widgets: behind them. A press on the card's ground drags the
            // row, a press on a widget clicks it.
            let is_being_dragged = ui.ctx().is_being_dragged(row_id);
            let row = if is_being_dragged {
                // The row in the air: egui's own recipe — painted on a tooltip layer that
                // follows the pointer, where its widgets take no presses.
                let layer_id = egui::LayerId::new(egui::Order::Tooltip, row_id);
                let built = ui.scope_builder(egui::UiBuilder::new().layer_id(layer_id), |ui| {
                    draw_card(ui, index, o);
                });
                egui::DragAndDrop::set_payload(ui.ctx(), index);
                if let Some(pointer_pos) = ui.ctx().pointer_interact_pos() {
                    let delta = pointer_pos - built.response.rect.center();
                    ui.ctx().transform_layer_shapes(
                        layer_id,
                        emath::TSTransform::from_translation(delta),
                    );
                }
                built
            } else {
                if let Some(rect) = ui.ctx().read_response(row_id).map(|r| r.rect) {
                    ui.interact(rect, row_id, egui::Sense::drag())
                        .on_hover_cursor(egui::CursorIcon::Grab);
                }
                ui.scope(|ui| draw_card(ui, index, o))
            };
            if let Some(from) = row.response.dnd_release_payload::<usize>() {
                if *from != index {
                    dragged_onto = Some((*from, index));
                }
            }
        }
        state.objective_remove_at = remove_at;
        if let Some((from, to)) = dragged_onto {
            move_objective(&mut q.objectives, from, to);
        }
        if let Some((a, b)) = swap {
            q.objectives.swap(a, b);
            // The ids follow the order: the texts move with their objectives, the ids are
            // handed out again on the write.
        }
        if let Some(index) = drop {
            if index < q.objectives.len() {
                q.objectives.remove(index);
            }
        }
        if let Some(request) = pick_request.take() {
            state.pick_request = Some(request);
        }
        if let Some(add) = marker_add.take() {
            state.marker_add = Some(add);
        }
        if let Some(remove) = marker_remove.take() {
            state.marker_remove = Some(remove);
        }
        ui.horizontal(|ui| {
            ui.label("Add objective:");
            for k in GoalKind::ALL {
                if ui
                    .add_enabled(
                        q.objectives.len() < MAX_OBJECTIVES,
                        egui::Button::new(k.label()),
                    )
                    .clicked()
                {
                    q.objectives.push(Objective {
                        text: String::new(),
                        goal: k.fresh(),
                        text_id: 0,
                        line_id: 0,
                        answer_id: 0,
                    });
                }
            }
        });

        ui.add_space(6.0);
        ui.label(egui::RichText::new("Reward").small().weak());
        ui.horizontal_wrapped(|ui| {
            ui.label("Experience");
            ui.add(egui::DragValue::new(&mut q.reward.xp).range(0..=1_000_000));
            ui.label("Gold");
            ui.add(egui::DragValue::new(&mut q.reward.gold).range(0..=9999));
            ui.label("Silver");
            ui.add(egui::DragValue::new(&mut q.reward.silver).range(0..=99));
            ui.label("Copper");
            ui.add(egui::DragValue::new(&mut q.reward.copper).range(0..=99));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label("Items");
            let mut gone = None;
            for (i, item) in q.reward.items.iter().enumerate() {
                if ui
                    .button(format!("{}  (remove)", item_name(*item)))
                    .clicked()
                {
                    gone = Some(i);
                }
            }
            if let Some(i) = gone {
                q.reward.items.remove(i);
            }
            if let Some(item) = search_pick(
                ui,
                ("reward_item", id),
                "+ item",
                &mut search,
                240.0,
                &items,
            ) {
                q.reward.items.push(item);
            }
        });
        ui.add_space(8.0);
        if ui
            .button("Remove this quest")
            .on_hover_text("Takes the quest out of the book (Undo brings it back)")
            .clicked()
        {
            remove = true;
        }
    }
    state.search = search;
    if let Some(next) = link_follow {
        if let Err(e) = state.book.link(id, next) {
            state.error = Some(e);
        }
    }
    if remove {
        state.book.remove_quest(id);
        state.selected = state.book.quests.first().map(|q| q.id);
    }
}

/// A drag's reorder: the objective at `from` moves onto the dropped-on card's position `to`,
/// the others keep their relative order (EDAUD-50).
fn move_objective(objectives: &mut Vec<Objective>, from: usize, to: usize) {
    if from >= objectives.len() || from == to {
        return;
    }
    let objective = objectives.remove(from);
    objectives.insert(to.min(objectives.len()), objective);
}

/// The fields of one goal.
#[allow(clippy::too_many_arguments)]
fn goal_fields(
    ui: &mut egui::Ui,
    salt: (u32, usize),
    goal: &mut Goal,
    search: &mut String,
    characters: &[(u32, String)],
    items: &[(u16, String)],
    places: &[((u16, u16), String)],
    character_name: &dyn Fn(u32) -> String,
    item_name: &dyn Fn(u16) -> String,
    pick_request: &mut Option<(u32, usize)>,
    markers: &[&crate::project::MapMarker],
    map_file: &str,
    marker_name: &mut String,
    marker_add: &mut Option<(String, String, (u16, u16), u16)>,
    marker_remove: &mut Option<(String, String)>,
) {
    ui.horizontal_wrapped(|ui| match goal {
        Goal::TalkTo { npc, line, answer } => {
            if let Some(n) = search_pick(
                ui,
                ("npc", salt),
                &character_name(*npc),
                search,
                260.0,
                characters,
            ) {
                *npc = n;
            }
            dialog_fields(ui, line, answer);
        }
        Goal::Kill { npc } => {
            if let Some(n) = search_pick(
                ui,
                ("npc", salt),
                &character_name(*npc),
                search,
                260.0,
                characters,
            ) {
                *npc = n;
            }
            ui.label(
                egui::RichText::new("the character must be an enemy (Link a placed unit: clan)")
                    .small()
                    .weak(),
            );
        }
        Goal::Collect { item, amount } => {
            if let Some(i) =
                search_pick(ui, ("item", salt), &item_name(*item), search, 260.0, items)
            {
                *item = i;
            }
            ui.label("amount");
            ui.add(egui::DragValue::new(amount).range(1..=999));
        }
        Goal::Reach { x, y, range } => {
            let current = places
                .iter()
                .find(|(c, _)| *c == (*x, *y))
                .map_or_else(|| format!("cell {x},{y}"), |(_, l)| l.clone());
            if let Some((px, py)) =
                search_pick(ui, ("place", salt), &current, search, 260.0, places)
            {
                *x = px;
                *y = py;
            }
            // A named place of this map (EDAUD-49): choosing one fills the place and its
            // reach, so the next map change does not make every Reach step stale by hand.
            // The selection starts empty every frame and only a click this frame writes into
            // the step (EDAUD-49 review): a step resting on a marker's cell keeps its own
            // range, and two markers sharing a cell are told apart by their place in the
            // list, not by their cell.
            let on_marker = markers
                .iter()
                .position(|m| (m.cell.0, m.cell.1) == (*x, *y) && m.radius == *range)
                .or_else(|| {
                    markers
                        .iter()
                        .position(|m| (m.cell.0, m.cell.1) == (*x, *y))
                });
            let named = on_marker
                .and_then(|i| markers.get(i))
                .map(|m| m.name.clone())
                .unwrap_or_else(|| "a named place".to_string());
            let mut chosen: Option<usize> = None;
            let mut removed: Option<usize> = None;
            egui::ComboBox::from_id_salt(("marker", salt))
                .selected_text(named)
                .show_ui(ui, |ui| {
                    for (i, m) in markers.iter().enumerate() {
                        ui.horizontal(|ui| {
                            if ui
                                .selectable_label(
                                    on_marker == Some(i),
                                    format!("{} ({},{} +{})", m.name, m.cell.0, m.cell.1, m.radius),
                                )
                                .clicked()
                            {
                                chosen = Some(i);
                            }
                            if ui
                                .small_button("Remove")
                                .on_hover_text(format!(
                                    "Remove the marker \"{}\" from the project",
                                    m.name
                                ))
                                .clicked()
                            {
                                removed = Some(i);
                            }
                        });
                    }
                });
            if let Some(i) = chosen {
                if let Some(m) = markers.get(i) {
                    *x = m.cell.0;
                    *y = m.cell.1;
                    *range = m.radius;
                }
            }
            if let Some(i) = removed {
                // The remove travels to the shell as the marker's name on its map (EDAUD-49
                // review): the project holds it, not this step.
                if let Some(m) = markers.get(i) {
                    *marker_remove = Some((m.name.clone(), m.map.clone()));
                }
            }
            // The place typed as a cell is exactly what a map click knows better (EDAUD-23):
            // the Map tab takes one click and the cell lands here.
            if ui
                .button("Pick on map")
                .on_hover_text("Shows the Map tab; the next click's cell becomes this step's place")
                .clicked()
            {
                *pick_request = Some(salt);
            }
            ui.label("x");
            ui.add(egui::DragValue::new(x).range(0..=1023));
            ui.label("y");
            ui.add(egui::DragValue::new(y).range(0..=1023));
            ui.label("within");
            ui.add(egui::DragValue::new(range).range(0..=64).suffix(" cells"));
            // Name the place and keep it with the project (EDAUD-49): the shell adds it to
            // the project's markers, the map draws it, and the picker above offers it. The
            // save is refused while the quest's map has no platform row (EDAUD-49 review): a
            // marker with an empty map file is one no map ever draws.
            ui.horizontal_wrapped(|ui| {
                ui.add(
                    egui::TextEdit::singleline(marker_name)
                        .hint_text("name the place")
                        .desired_width(140.0),
                );
                let response = if map_file.is_empty() {
                    ui.add_enabled(false, egui::Button::new("Save the place as a marker"))
                        .on_disabled_hover_text(
                            "the quest's map has no platform row, so no map file names the \
                         marker; save it from a quest on a named map",
                        )
                } else {
                    ui.add_enabled(
                        !marker_name.trim().is_empty(),
                        egui::Button::new("Save the place as a marker"),
                    )
                    .on_disabled_hover_text("Type a name for the marker first")
                };
                if response
                    .on_hover_text(format!(
                        "Keeps ({x},{y}) within {range} cells of {} with the project",
                        if map_file.is_empty() {
                            "this map"
                        } else {
                            map_file
                        }
                    ))
                    .clicked()
                {
                    *marker_add = Some((
                        marker_name.trim().to_string(),
                        map_file.to_string(),
                        (*x, *y),
                        *range,
                    ));
                    marker_name.clear();
                }
            });
        }
        Goal::Deliver {
            npc,
            item,
            amount,
            line,
            answer,
        } => {
            if let Some(i) =
                search_pick(ui, ("item", salt), &item_name(*item), search, 220.0, items)
            {
                *item = i;
            }
            ui.label("x");
            ui.add(egui::DragValue::new(amount).range(1..=999));
            ui.label("to");
            if let Some(n) = search_pick(
                ui,
                ("npc", salt),
                &character_name(*npc),
                search,
                220.0,
                characters,
            ) {
                *npc = n;
            }
            dialog_fields(ui, line, answer);
        }
    });
}

fn dialog_fields(ui: &mut egui::Ui, line: &mut String, answer: &mut String) {
    ui.end_row();
    ui.label("says");
    ui.add(
        widgets::line_edit(line)
            .desired_width(280.0)
            .hint_text("the character's line"),
    );
    ui.label("player answers");
    ui.add(
        widgets::line_edit(answer)
            .desired_width(160.0)
            .hint_text("the answer that completes it"),
    );
}

/// The findings, red (blocks the write) and yellow (a warning).
fn problems<'a>(ui: &mut egui::Ui, findings: impl Iterator<Item = &'a Finding>) {
    let mut any = false;
    for f in findings {
        any = true;
        let (colour, mark) = if f.error {
            (ERROR, "Problem:")
        } else {
            (WARN, "Note:")
        };
        ui.colored_label(colour, format!("{mark} {}", f.text));
    }
    if !any {
        ui.label(egui::RichText::new("Ready to write").color(crate::ui::style::EMBER_FORGE.ok));
    }
}

/// The flow view: one wrapped row per layer of the quest graph (a quest sits one layer right of
/// its latest prerequisite), each card naming the quests it follows. A row wraps its cards to the
/// pane and a layer is a row, so a book with more layers than fit never scrolls sideways
/// (owner 2026-11-28).
fn flow_view(ui: &mut egui::Ui, state: &mut QuestUi, findings: &[Finding]) {
    let layers = state.book.layers();
    if layers.is_empty() {
        ui.label(egui::RichText::new("No quests yet.").weak());
        return;
    }
    let names: BTreeMap<u32, String> = state
        .book
        .quests
        .iter()
        .map(|q| (q.id, q.name.clone()))
        .collect();
    let width = 200.0;
    let weak = ui.visuals().weak_text_color();
    let mut clicked = None;
    for (depth, ids) in layers.iter().enumerate() {
        ui.horizontal_wrapped(|ui| {
            ui.label(
                egui::RichText::new(if depth == 0 {
                    "Start".to_string()
                } else {
                    format!("Step {}", depth + 1)
                })
                .small()
                .color(weak),
            );
            for id in ids {
                let Some(q) = state.book.quest(*id) else {
                    continue;
                };
                ui.vertical(|ui| {
                    ui.set_width(width);
                    let errors = findings.iter().any(|f| f.quest == *id && f.error);
                    let after = if q.prerequisites.is_empty() {
                        "begins when the map starts".to_string()
                    } else {
                        format!(
                            "after {}",
                            q.prerequisites
                                .iter()
                                .map(|p| names
                                    .get(p)
                                    .cloned()
                                    .unwrap_or_else(|| format!("quest {p}")))
                                .collect::<Vec<_>>()
                                .join(", ")
                        )
                    };
                    let goals: Vec<&str> =
                        q.objectives.iter().map(|o| o.goal.kind().label()).collect();
                    let title = format!("{}{}", if q.main { "* " } else { "" }, q.name);
                    let button = egui::Button::new(egui::RichText::new(title).strong())
                        .selected(state.selected == Some(*id))
                        .wrap()
                        .min_size(egui::vec2(width, 0.0));
                    if ui.add(button).clicked() {
                        clicked = Some(*id);
                    }
                    let mut sub = after;
                    if !goals.is_empty() {
                        sub.push_str(" \u{00b7} ");
                        sub.push_str(&goals.join(" > "));
                    }
                    if q.reward.xp > 0 {
                        sub.push_str(&format!(" \u{00b7} {} XP", q.reward.xp));
                    }
                    ui.label(egui::RichText::new(sub).small().color(if errors {
                        ERROR
                    } else {
                        weak
                    }));
                    if errors {
                        ui.colored_label(ERROR, "a problem blocks the Save; open the quest");
                    }
                });
            }
        });
        ui.add_space(4.0);
    }
    if let Some(id) = clicked {
        state.selected = Some(id);
        state.flow = false;
    }
    ui.label(
        egui::RichText::new(
            "A row per step from the start; a card names the quests it follows. Click a quest \
             to edit it.",
        )
        .small()
        .weak(),
    );
}

/// What opens a locked link: the lock's own words (the quest's name and the hero level), or the
/// map's script when the gate is scripted. `None` when the link is open.
fn unlock_text(
    gate: Option<&crate::campaign::progress::GateInfo>,
    quest_name: &impl Fn(u32) -> String,
) -> Option<String> {
    let gate = gate?;
    match &gate.lock {
        Some(lock) if !lock.is_open() => {
            Some(format!("locked: opens {}", lock.describe(quest_name)))
        }
        _ if gate.scripted => Some("locked: the map's own script opens it".to_string()),
        _ => None,
    }
}

/// The map progression page.
pub fn show_progression(
    ui: &mut egui::Ui,
    state: &mut QuestUi,
    data: &CampaignData,
    chain: Option<&mut Chain>,
    language: u8,
) {
    let Some(chain) = chain else {
        ui.label("Load the campaign first.");
        return;
    };
    ui.horizontal(|ui| {
        if ui
            .button("Read the maps")
            .on_hover_text("Open every map of the campaign to find its portals and gates")
            .clicked()
            || state
                .progression
                .as_ref()
                .is_none_or(|p| p.campaign != chain.campaign)
        {
            // The chain's map parse runs off the UI thread (EDAUD-46): the request is taken
            // once, and the progression is applied when the read has ended.
            state.progression_request = true;
            state.link = None;
        }
        ui.label(egui::RichText::new(format!("Campaign folder {}", chain.campaign)).weak());
    });
    let Some(progression) = state.progression.clone() else {
        return;
    };
    let book_names: std::collections::BTreeMap<u32, String> = state
        .book
        .quests
        .iter()
        .map(|q| (q.id, q.name.clone()))
        .collect();
    let quest_name = |id: u32| {
        book_names
            .get(&id)
            .cloned()
            .unwrap_or_else(|| data.quest_title(id, language))
    };
    if let Some(start) = progression.start {
        ui.label(format!(
            "The campaign starts on {} (the first map of the folder; the campaign manifest in Mod settings names it).",
            data.map_title(start)
        ));
    }
    // The flow: a wrapped row per step from the start; each card names the portals that leave it
    // and a click selects one for the unlock form below. A row wraps its cards to the pane, so a
    // campaign with many maps or layers never runs off it sideways (owner 2026-11-28).
    let columns = progression.columns();
    // A card's slot is exactly CARD wide: the frame's own inner margin and stroke are taken out
    // of its content (below), so a card never paints over the pane's divider into the inspector
    // (quest25's map_flow capture, round 25).
    const CARD: f32 = 190.0;
    const CARD_MARGIN: f32 = 6.0;
    // A card is laid out with the wrapping layout's own `allocate_ui_with_layout`, not as a plain
    // `ui.vertical` scope: only a widget told its size before it is added makes the wrap decision
    // (a scope advances the row after it is built, so the third card of a full row used to be
    // painted past the pane's edge and clipped; round 25b's campaign_map capture).
    let column = ui.available_width();
    let card = CARD.min(column);
    let reachable = progression.reachable();
    let mut picked_link = None;
    let weak = ui.visuals().weak_text_color();
    for (depth, ids) in columns.iter().enumerate() {
        // The row is the wrapping layout with `Align::Min`: `horizontal_wrapped` centres its
        // items, which would start the second card halfway down the first card and grow its
        // frame past it (round 25b, the campaign_map capture after the wrap fix).
        let initial = egui::vec2(ui.available_width(), ui.spacing().interact_size.y);
        ui.allocate_ui_with_layout(
            initial,
            egui::Layout::left_to_right(egui::Align::Min).with_main_wrap(true),
            |ui| {
                ui.label(
                    egui::RichText::new(if depth == 0 {
                        "Start".to_string()
                    } else {
                        format!("Step {}", depth + 1)
                    })
                    .small()
                    .color(weak),
                );
                for platform in ids {
                    let Some(node) = progression.node(*platform) else {
                        continue;
                    };
                    let lost = !reachable.contains(platform) || node.missing_file;
                    let stroke = egui::Stroke::new(
                        if node.start { 2.0 } else { 1.0 },
                        if lost { ERROR } else { weak },
                    );
                    // The frame paints its inner margin *and* its stroke width outside the content:
                    // take both out of the slot, so every card's outer rect is exactly `card` wide.
                    let inner = (card - 2.0 * (CARD_MARGIN + stroke.width)).max(24.0);
                    ui.allocate_ui_with_layout(
                        egui::vec2(card, 0.0),
                        egui::Layout::top_down(egui::Align::Min),
                        |ui| {
                            ui.set_width(card);
                            egui::Frame::group(ui.style())
                                .inner_margin(egui::Margin::same(CARD_MARGIN as i8))
                                .corner_radius(6)
                                .stroke(stroke)
                                .show(ui, |ui| {
                                    ui.set_width(inner);
                                    ui.label(
                                        egui::RichText::new(format!(
                                            "{}{}",
                                            if node.start { "> " } else { "" },
                                            node.title
                                        ))
                                        .strong(),
                                    );
                                    ui.label(
                                        egui::RichText::new(format!("platform {}", node.platform))
                                            .small()
                                            .color(weak),
                                    );
                                    let mut links_here = 0;
                                    for (i, link) in progression
                                        .links
                                        .iter()
                                        .enumerate()
                                        .filter(|(_, link)| link.from == *platform)
                                    {
                                        links_here += 1;
                                        let to = link.to.map_or_else(
                                            || "nowhere".to_string(),
                                            |p| data.map_title(p),
                                        );
                                        let locked = link.gate.as_ref().is_some_and(|g| {
                                            g.lock.as_ref().is_some_and(|l| !l.is_open())
                                                || g.scripted
                                        });
                                        let label = format!(
                                            "\u{2192} {to}{}",
                                            if locked { " (locked)" } else { "" }
                                        );
                                        let text = if state.link == Some(i) {
                                            egui::RichText::new(label)
                                                .color(ui.visuals().selection.stroke.color)
                                        } else if locked {
                                            egui::RichText::new(label).color(WARN)
                                        } else {
                                            egui::RichText::new(label)
                                        };
                                        if ui
                                            .add(
                                                egui::Button::new(text)
                                                    .frame(false)
                                                    .truncate()
                                                    .min_size(egui::vec2(inner, 0.0)),
                                            )
                                            .clicked()
                                        {
                                            picked_link = Some(i);
                                        }
                                        // A locked portal says what opens it, not only that it is locked.
                                        if let Some(why) =
                                            unlock_text(link.gate.as_ref(), &quest_name)
                                        {
                                            ui.add(
                                                egui::Label::new(
                                                    egui::RichText::new(why).small().color(WARN),
                                                )
                                                .wrap(),
                                            );
                                        }
                                    }
                                    if links_here == 0 {
                                        ui.label(
                                            egui::RichText::new("no portal leaves this map")
                                                .small()
                                                .color(weak),
                                        );
                                    }
                                    if lost {
                                        ui.colored_label(ERROR, "no portal reaches this map");
                                    }
                                });
                        },
                    );
                }
            },
        );
        ui.add_space(4.0);
    }
    if let Some(i) = picked_link {
        state.link = Some(i);
        state.lock = progression
            .links
            .get(i)
            .and_then(|l| l.gate.as_ref())
            .and_then(|g| g.lock.clone())
            .unwrap_or_default();
    }
    ui.label(
        egui::RichText::new(
            "A row per step from the start. Click a map's portal line to set what opens that \
             portal.",
        )
        .small()
        .weak(),
    );
    ui.separator();
    // The links as a list (a click selects, like the cards).
    egui::Grid::new("progression_links")
        .num_columns(3)
        .striped(true)
        .spacing([12.0, 4.0])
        .show(ui, |ui| {
            for (i, link) in progression.links.iter().enumerate() {
                let to = link
                    .to
                    .map_or_else(|| "nowhere".to_string(), |p| data.map_title(p));
                let label = format!(
                    "{} to {}  (portal at {},{})",
                    data.map_title(link.from),
                    to,
                    link.cell.0,
                    link.cell.1
                );
                if ui.selectable_label(state.link == Some(i), label).clicked() {
                    state.link = Some(i);
                    state.lock = link
                        .gate
                        .as_ref()
                        .and_then(|g| g.lock.clone())
                        .unwrap_or_default();
                }
                let opens = match &link.gate {
                    None => "always open (no gate)".to_string(),
                    Some(g) => match &g.lock {
                        Some(lock) => {
                            format!("{}: opens {}", g.kind.label, lock.describe(quest_name))
                        }
                        None if g.scripted => {
                            format!("{}: opens by the map's own script", g.kind.label)
                        }
                        None => format!("{}: opens when the player walks up", g.kind.label),
                    },
                };
                ui.label(opens);
                ui.end_row();
            }
        });
    if let Some(link) = state.link.and_then(|i| progression.links.get(i)).cloned() {
        ui.add_space(6.0);
        ui.label(egui::RichText::new("Unlock this portal").small().weak());
        let mut names: Vec<(u32, String)> = state
            .book
            .quests
            .iter()
            .map(|q| (q.id, format!("{} (this map)", q.name)))
            .collect();
        names.extend(
            data.quests
                .iter()
                .filter(|(_, d)| d.parent == 0)
                .map(|(k, _)| (*k, format!("{} ({k})", data.quest_title(*k, language)))),
        );
        ui.horizontal_wrapped(|ui| {
            ui.label("Opens");
            let current = if state.lock.quest == 0 {
                "without a quest".to_string()
            } else {
                format!("when \"{}\" is solved", quest_name(state.lock.quest))
            };
            let mut search = std::mem::take(&mut state.search);
            let mut options = vec![(0u32, "without a quest".to_string())];
            options.extend(names);
            if let Some(q) = search_pick(ui, "lock_quest", &current, &mut search, 260.0, &options) {
                state.lock.quest = q;
            }
            state.search = search;
            ui.label("and at hero level");
            ui.add(egui::DragValue::new(&mut state.lock.level).range(0..=50));
            ui.label(egui::RichText::new("(0 = any)").weak());
        });
        let gate_note = match &link.gate {
            Some(g) => format!(
                "The {} at {},{} guards this portal; its script is written.",
                g.kind.label, g.cell.0, g.cell.1
            ),
            None => "No gate stands near this portal: a portal keep gate is placed beside it. Move it in the Map tab so it closes the only way to the portal.".to_string(),
        };
        ui.label(egui::RichText::new(gate_note).small().weak());
    }
    if let Some(error) = &state.error {
        ui.colored_label(ERROR, error);
    }
    if let Some(notice) = &state.notice {
        ui.label(egui::RichText::new(notice).weak());
    }
    ui.separator();
    ui.label(egui::RichText::new("Check").small().weak());
    let mut known: BTreeSet<u32> = data.quests.keys().copied().collect();
    known.extend(state.book.quest_keys());
    let found = progression.check(data, &known);
    if found.is_empty() {
        ui.label(
            egui::RichText::new("Every map is reachable and every portal leads somewhere")
                .color(crate::ui::style::EMBER_FORGE.ok),
        );
    }
    for p in found {
        let (colour, mark) = if p.error {
            (ERROR, "Problem:")
        } else {
            (WARN, "Note:")
        };
        ui.colored_label(colour, format!("{mark} {}", p.text));
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// A drag's reorder (EDAUD-50): the dragged objective lands on the dropped-on card's
    /// position and the others keep their relative order; a drag onto itself and a stray
    /// payload change nothing.
    fn made(texts: &[&str]) -> Vec<Objective> {
        texts
            .iter()
            .map(|text| Objective {
                text: (*text).to_string(),
                goal: GoalKind::ALL[0].fresh(),
                text_id: 0,
                line_id: 0,
                answer_id: 0,
            })
            .collect()
    }

    #[test]
    fn a_drag_moves_one_objective_and_keeps_the_rest_in_order() {
        let names = |objectives: &[Objective]| -> Vec<String> {
            objectives.iter().map(|o| o.text.clone()).collect()
        };
        let mut objectives = made(&["A", "B", "C"]);
        move_objective(&mut objectives, 0, 2);
        assert_eq!(names(&objectives), ["B", "C", "A"]);
        let mut objectives = made(&["A", "B", "C"]);
        move_objective(&mut objectives, 2, 0);
        assert_eq!(names(&objectives), ["C", "A", "B"]);
        let mut objectives = made(&["A", "B", "C"]);
        move_objective(&mut objectives, 1, 1);
        assert_eq!(names(&objectives), ["A", "B", "C"]);
        move_objective(&mut objectives, 3, 0);
        assert_eq!(names(&objectives), ["A", "B", "C"]);
    }

    /// The campaign map flow's cards fit the centre column: each card is added as a wrapping
    /// layout item with its size known up front, so the row wraps before a card would cross the
    /// pane's right edge. A plain `ui.vertical` scope is never wrapped (the row advances only
    /// after the scope is built), which is how edsmall25_editor's campaign_map capture lost the
    /// third card's right border (round 25b).
    #[test]
    fn the_flow_cards_wrap_to_the_centre_column() {
        use crate::campaign::progress::Node;
        const COLUMN: f32 = 520.0;
        let ctx = egui::Context::default();
        crate::ui::style::apply(&ctx);
        let mut width = f32::INFINITY;
        let mut checked = false;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let mut state = QuestUi::default();
            let mut progression = Progression {
                start: Some(1),
                ..Progression::default()
            };
            for platform in 1..=5u32 {
                progression.nodes.push(Node {
                    platform,
                    title: format!("Long campaign map {platform}"),
                    file: String::new(),
                    start: platform == 1,
                    missing_file: false,
                });
            }
            state.progression = Some(progression);
            let mut chain = Chain::default();
            let answer = ui.allocate_ui_with_layout(
                egui::vec2(COLUMN, 800.0),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    show_progression(
                        ui,
                        &mut state,
                        &CampaignData::default(),
                        Some(&mut chain),
                        1,
                    );
                },
            );
            width = answer.response.rect.width();
            checked = true;
        });
        output.textures_delta.clear();
        assert!(checked, "the frame ran");
        assert!(
            width <= COLUMN + 0.5,
            "the flow row is {width} wide in a {COLUMN} column"
        );
    }

    /// A unit linked as a story character in the Map tab reaches the quest page's pickers when
    /// the map is saved, without re-picking the map (corpus-skipped).
    #[test]
    fn corpus_a_saved_map_refreshes_the_characters() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            eprintln!("skipped: SPELLFORCE_INSTALL absent");
            return;
        };
        let Ok(data) = CampaignData::load(std::path::Path::new(&install), None) else {
            eprintln!("skipped: the campaign data does not load");
            return;
        };
        let Some((platform, source)) = data
            .platforms
            .keys()
            .copied()
            .find_map(|p| data.map_path(p).filter(|m| m.is_file()).map(|m| (p, m)))
        else {
            eprintln!("skipped: no platform map on disk");
            return;
        };
        let mut ui = QuestUi {
            platform: Some(platform),
            ..QuestUi::default()
        };
        let bytes = std::fs::read(&source).unwrap();
        let before = characters_of(&data, &bytes);
        // A unit of the map that is no story character yet, alone on its cell.
        let doc = sf_map::MapDocument::parse(&bytes).unwrap();
        let cells: Vec<(u16, u16)> = doc.views.objects.iter().map(|p| (p.w0, p.w1)).collect();
        let Some(cell) = doc
            .views
            .objects
            .iter()
            .filter(|p| p.w4 == 0)
            .map(|p| (p.w0, p.w1))
            .find(|c| cells.iter().filter(|o| *o == c).count() == 1)
        else {
            eprintln!("skipped: no free unit on the map");
            return;
        };
        let npc = 62_999;
        let linked = crate::campaign::link::set_unit_npc(&bytes, cell, npc).unwrap();
        let dir = std::env::temp_dir().join("openforce-quest-refresh");
        std::fs::create_dir_all(&dir).unwrap();
        let saved = dir.join(source.file_name().unwrap());
        std::fs::write(&saved, linked).unwrap();
        // Another map's save leaves the list alone.
        assert!(!ui.refresh_characters(&data, &dir.join("other.map")));
        assert!(ui.refresh_characters(&data, &saved));
        assert_eq!(ui.characters.len(), before.len() + 1);
        assert!(ui
            .characters
            .iter()
            .any(|c| c.npc == u32::from(npc) && c.cell == cell));
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A locked portal's card says what opens it: the quest and the hero level of the lock, or
    /// the map's own script for a scripted gate (round 25, the campaign flow's locked cards).
    #[test]
    fn a_locked_portal_names_what_opens_it() {
        use crate::campaign::progress::{gate_of, GateInfo, Lock};
        let kind = gate_of(2024).expect("the PortalKeep family");
        let gate = |lock: Option<Lock>, scripted: bool| GateInfo {
            cell: (114, 23),
            object: 2023,
            kind,
            script: 63001,
            lock,
            scripted,
            leak: None,
        };
        let quest = |id: u32| format!("Quest {id}");
        let locked = unlock_text(
            Some(&gate(
                Some(Lock {
                    quest: 437,
                    level: 5,
                }),
                false,
            )),
            &quest,
        )
        .expect("a locked gate names its unlock");
        assert!(locked.contains("Quest 437"), "{locked}");
        assert!(locked.contains("hero level 5"), "{locked}");
        let scripted =
            unlock_text(Some(&gate(None, true)), &quest).expect("a scripted gate names its script");
        assert!(scripted.contains("script"), "{scripted}");
        let open = unlock_text(
            Some(&gate(Some(Lock { quest: 0, level: 0 }), false)),
            &quest,
        );
        assert_eq!(open, None, "an open gate says nothing is locked");
        assert_eq!(unlock_text(None, &quest), None, "no gate, no lock");
    }
}
