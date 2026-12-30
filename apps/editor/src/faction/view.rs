// SPDX-License-Identifier: GPL-3.0-or-later
//! The Faction editor (UX-11): one race and its whole RTS kit on the Factions rail item.
//!
//! Layout is the owner's mockup (`target/editorux12/mockups/factions.html`): the faction list on
//! the left (the project's own races first, then the shipped six, then the creature and neutral
//! races), the selected faction's tabs in the centre, and the completeness checklist always on
//! the right. The tabs are Overview, Roster, Buildings & tech (the UX-12 graph, unchanged),
//! Economy, Relations and AI & start. The AI half edits the race's AI profile with typed controls
//! ([`super::ai_view`]) over the project's section ([`super::ai::AiDoc`], the mod's
//! `ai/profiles.json`, AI-02-40; EDITOR-FACTION-14).
//!
//! Every edit goes through the shared [`TableDoc`] the Data tab also uses, so an edit here is an
//! ordinary overlay change and the one Save writes it. The right column reads
//! [`RuleSet::default_rules`] — the same registry the Problems service will feed (UX-04). A Fix
//! button switches to the tab that owns the failure (and selects the object); a rule whose owner
//! is a later work package (names and icons, UX-13) opens its row in Game data instead.
//!
//! Sources: EDITOR-FACTION-1..-6 (the model, the rules, the wizard, the tech graph) and
//! EDITOR-FACTION-7 (this frame).

use std::rc::Rc;

use super::model::{Faction, CREATURE_SPELLS, RACES, RACE_EXTENSION};
use super::rules::{Checklist, Coverage, FactionTab, JumpTarget, Severity};
use super::tech::TechState;
use super::wizard::FactionTemplate;
use crate::dbedit::factions;
use crate::dbedit::model::TableDoc;
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{
    self, badge, BadgeTone, ButtonKind, ComboWidth, PaneSide, PropertyState, TabItem,
};

/// The faction list's width, and the completeness column's.
const LIST_WIDTH: f32 = 236.0;
const CHECK_WIDTH: f32 = 284.0;
/// A template card's width and height.
const TEMPLATE_CARD: f32 = 258.0;
const TEMPLATE_HEIGHT: f32 = 46.0;
/// What the centre header needs beside the faction's name: the mark, both id badges and the three
/// commands.
const HEADER_REST: f32 = 505.0;
/// The width of a value on the wizard's Review step.
const REVIEW_VALUE_WIDTH: f32 = 380.0;
/// The room the checklist's scroll bar takes beside its text.
const SCROLL_BAR: f32 = 12.0;

/// The editor's tabs, in the mockup's order.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Tab {
    #[default]
    Overview,
    Roster,
    Buildings,
    Economy,
    Relations,
    LookAndNames,
    AiAndStart,
}

impl Tab {
    /// Every tab, left to right.
    pub const ALL: [Tab; 7] = [
        Tab::Overview,
        Tab::Roster,
        Tab::Buildings,
        Tab::Economy,
        Tab::Relations,
        Tab::LookAndNames,
        Tab::AiAndStart,
    ];

    /// The tab's word.
    pub fn label(self) -> &'static str {
        match self {
            Tab::Overview => "Overview",
            Tab::Roster => "Roster",
            Tab::Buildings => "Buildings & tech",
            Tab::Economy => "Economy",
            Tab::Relations => "Relations",
            Tab::LookAndNames => "Look & names",
            Tab::AiAndStart => "AI & start",
        }
    }

    /// A stable id for the `faction:tab=` scripted step.
    pub fn id(self) -> &'static str {
        match self {
            Tab::Overview => "overview",
            Tab::Roster => "roster",
            Tab::Buildings => "buildings",
            Tab::Economy => "economy",
            Tab::Relations => "relations",
            Tab::LookAndNames => "look",
            Tab::AiAndStart => "ai",
        }
    }

    /// The tab's icon.
    pub fn icon(self) -> Icon {
        match self {
            Tab::Overview => Icon::Info,
            Tab::Roster => Icon::Users,
            Tab::Buildings => Icon::Building,
            Tab::Economy => Icon::Gold,
            Tab::Relations => Icon::Link,
            Tab::LookAndNames => Icon::Image,
            Tab::AiAndStart => Icon::Cpu,
        }
    }

    /// The tab's hover text.
    pub fn hint(self) -> &'static str {
        match self {
            Tab::Overview => {
                "What this faction is: its race and diplomacy rows and its kit's size."
            }
            Tab::Roster => {
                "The monument roster and the race's units, with their production costs and the \
                 buildings each unit requires."
            }
            Tab::Buildings => {
                "The race's build tree as a graph, with the selected building's requirement, hit \
                 points, costs and products."
            }
            Tab::Economy => {
                "Headquarters, the worker cap they raise, the monument, the worker rune and the \
                 goods the kit spends."
            }
            Tab::Relations => "The directed diplomacy matrix this faction owns.",
            Tab::LookAndNames => {
                "The faction's colour and crest and every name and description it references, in \
                 every language the database carries."
            }
            Tab::AiAndStart => {
                "The race's AI profile (the mod's ai/profiles.json, Automatic by default) and its \
                 map-start template."
            }
        }
    }

    /// The step's word to the tab, case-insensitively.
    pub fn from_id(id: &str) -> Option<Tab> {
        let id = id.trim();
        Tab::ALL
            .into_iter()
            .find(|tab| tab.id().eq_ignore_ascii_case(id) || tab.label().eq_ignore_ascii_case(id))
    }

    /// The editor tab a completeness rule jumps to.
    pub fn of_rule(tab: FactionTab) -> Option<Tab> {
        match tab {
            FactionTab::Overview => Some(Tab::Overview),
            FactionTab::Roster => Some(Tab::Roster),
            FactionTab::BuildingsAndTech => Some(Tab::Buildings),
            FactionTab::Economy => Some(Tab::Economy),
            FactionTab::Relations => Some(Tab::Relations),
            FactionTab::LookAndNames => Some(Tab::LookAndNames),
            FactionTab::AiAndStart => Some(Tab::AiAndStart),
        }
    }
}

/// One faction of the left list.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RaceRow {
    pub race: u8,
    pub name: String,
    pub faction: u16,
    pub buildings: usize,
    pub units: usize,
    pub runes: usize,
    pub group: Group,
}

/// The list's three groups, in the mockup's order.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Group {
    /// A race the project added (it owns a `2037` race-extension row).
    Mod,
    /// One of the six playable races the game ships (`DEFAULT_RACE_DEFS`).
    Shipped,
    /// Creature and neutral races: a race row without a kit the player fields.
    Other,
}

impl Group {
    /// The group's caption.
    pub fn title(self) -> &'static str {
        match self {
            Group::Mod => "Mod factions",
            Group::Shipped => "Shipped factions",
            Group::Other => "Creature & neutral",
        }
    }
}

/// The wizard's four steps (EDT-04; the mockup's `faction-new.html`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum WizardStep {
    /// Copy a race, start blank, or copy another mod faction.
    #[default]
    Template,
    /// Name, colour and crest.
    Identity,
    /// What the copy takes along.
    Kit,
    /// The ids the creation will write.
    Review,
}

impl WizardStep {
    /// The four steps, in order.
    pub const ALL: [WizardStep; 4] = [
        WizardStep::Template,
        WizardStep::Identity,
        WizardStep::Kit,
        WizardStep::Review,
    ];

    /// The step's word.
    pub fn label(self) -> &'static str {
        match self {
            WizardStep::Template => "Template",
            WizardStep::Identity => "Identity",
            WizardStep::Kit => "Kit",
            WizardStep::Review => "Review",
        }
    }

    /// The step's one-line caption.
    pub fn caption(self) -> &'static str {
        match self {
            WizardStep::Template => "Start from",
            WizardStep::Identity => "Name · colour · crest",
            WizardStep::Kit => "What to copy",
            WizardStep::Review => "Ids written",
        }
    }

    /// The next step, `None` on the last.
    pub fn next(self) -> Option<WizardStep> {
        WizardStep::ALL
            .iter()
            .position(|step| *step == self)
            .and_then(|at| WizardStep::ALL.get(at + 1))
            .copied()
    }

    /// The previous step, `None` on the first.
    pub fn back(self) -> Option<WizardStep> {
        WizardStep::ALL
            .iter()
            .position(|step| *step == self)
            .and_then(|at| at.checked_sub(1))
            .and_then(|at| WizardStep::ALL.get(at))
            .copied()
    }

    /// The step a `faction:wizard=` argument names (a number 1..=4 or the word).
    pub fn from_id(id: &str) -> Option<WizardStep> {
        let id = id.trim();
        WizardStep::ALL.into_iter().find(|step| {
            step.label().eq_ignore_ascii_case(id) || (step.index() + 1).to_string() == id
        })
    }

    /// The step's number, 1..=4.
    pub fn index(self) -> usize {
        WizardStep::ALL
            .iter()
            .position(|step| *step == self)
            .unwrap_or(0)
    }
}

/// A request the wizard hands back to the shell: the shell owns the document's undo/notice path,
/// the editor only collects template, name and identity.
#[derive(Clone, Debug, PartialEq)]
pub struct CreateRequest {
    pub template: FactionTemplate,
    pub name: String,
    /// The identity step's colour and crest (written into the project's look file with the
    /// creation; the engine has no per-race colour, EDITOR-FACTION-8).
    pub look: super::look::Look,
    /// What the copy takes along (ignored by a blank kit, which is always minimal).
    pub kit: super::wizard::KitOptions,
}

/// What one frame of the editor asks the shell to do after the document is put back.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Outcome {
    /// The frame changed a table (the shell bumps the revision and marks the project dirty).
    pub edited: bool,
    /// The frame changed the project's AI section (the shell bumps the revision; the section's
    /// own state says whether work waits for Save).
    pub ai_edited: bool,
    /// A row to show in Game data (a Fix whose owner is a later work package).
    pub open_row: Option<(u16, i64)>,
    /// The try-on-a-skirmish-map dialog asked to write a map and start the game (EDT-04).
    pub try_map: Option<super::try_map::TryRequest>,
    /// A copied building's model rows and footprint, written on Save with the faction's own
    /// artifacts (the drag-to-add path, EDT-04).
    pub artifacts: Option<super::artifacts::ScriptArtifacts>,
}

/// The wizard's dialog state.
#[derive(Clone, Debug, PartialEq)]
struct Wizard {
    /// The step on show.
    step: WizardStep,
    /// Copy this race, or start blank.
    source: Option<u8>,
    name: String,
    /// The dialog's title says why it opened.
    duplicate: bool,
    /// The identity step's picks; seeded from the source race's look (or the default).
    look: super::look::Look,
    /// What the copy takes along.
    kit: super::wizard::KitOptions,
    /// The review step's plan, computed for the step's document revision.
    preview: Option<(u64, Result<super::wizard::FactionPreview, String>)>,
}

impl Wizard {
    fn new(source: Option<u8>, name: String, duplicate: bool) -> Self {
        let look = source.map_or_else(|| super::look::default_look(0), super::look::default_look);
        Self {
            step: WizardStep::default(),
            source,
            name,
            duplicate,
            look,
            kit: super::wizard::KitOptions::default(),
            preview: None,
        }
    }

    /// Take the step's plan for this document revision, or reuse the one already computed.
    fn preview(
        &mut self,
        doc: &TableDoc,
        revision: u64,
        mod_dir: Option<std::path::PathBuf>,
    ) -> Result<&super::wizard::FactionPreview, String> {
        let stale = self
            .preview
            .as_ref()
            .is_none_or(|(cached, _)| *cached != revision);
        if stale {
            let request = super::wizard::CreateFaction {
                template: self
                    .source
                    .map_or(FactionTemplate::Blank, FactionTemplate::Copy),
                name: self.name.trim().to_string(),
                ai: None,
                mod_dir,
                kit: self.kit,
            };
            let plan = super::wizard::plan_faction(doc, request);
            self.preview = Some((revision, plan));
        }
        match self.preview.as_ref() {
            Some((_, Ok(plan))) => Ok(plan),
            Some((_, Err(error))) => Err(error.clone()),
            None => Err("no plan".to_string()),
        }
    }
}

/// The editor's own state (the document belongs to the Data tab, shared).
#[derive(Default)]
pub struct FactionView {
    /// The race on show.
    pub race: Option<u8>,
    /// The selected tab.
    pub tab: Tab,
    /// The faction list's search.
    pub search: String,
    /// A Find command asked to focus the faction search field (EDAUD-29).
    focus_search: bool,
    /// The newest message (an edit's refusal or a confirmation).
    pub notice: Option<(bool, String)>,
    /// The Roster tab's selection.
    pub roster: super::roster::RosterState,
    /// The Economy tab's selection.
    pub economy: super::economy::EconomyState,
    /// The Relations tab's state.
    pub relations: super::relations::RelationsState,
    /// The project's AI profiles (the mod's `ai/profiles.json`, EDITOR-FACTION-14).
    pub ai: super::ai::AiDoc,
    /// The AI controls' own state (a slider being dragged).
    ai_tab: super::ai_view::AiTabState,
    /// The AI section changed this frame (the shell bumps the revision).
    pub ai_edited: bool,
    /// The Look & names tab's state and the project's looks (EDT-03).
    pub look: super::look::LookState,
    pub looks: super::look::Looks,
    /// The folder the looks were last read from (a project change reloads them).
    looks_dir: Option<std::path::PathBuf>,
    /// The try-on-a-skirmish-map dialog's state (EDT-04).
    pub try_map: super::try_map::TryState,
    /// A copied building's model rows and footprint, handed to the shell's Save (drag-to-add).
    pub pending_artifacts: Option<super::artifacts::ScriptArtifacts>,
    /// The model source kind each building was given this session (the picker's current value;
    /// the Lua row itself lives in the project's `script/sql_building.lua`).
    pub model_choice: std::collections::BTreeMap<u16, u16>,
    /// The shipped building models (`sql_building.lua`), loaded once per install folder.
    model_library: Option<(String, Vec<super::artifacts::ModelChoice>)>,
    /// The project folder and mod id the looks and the try map are written under.
    pub project_module: String,
    /// A building to select on the tech graph (the `faction:select=` step or a Fix).
    pending_building: Option<u16>,
    /// The AI & start tab's button asked for the start kit on the open map (the owner seat):
    /// the shell places it through the placement history, one undo step.
    pub pending_place_kit: Option<u16>,
    /// The Factions page's "Open the Undead example" button was clicked (GAMEDATA-UNDEAD
    /// item 3): the tab asks the shell for the folder ask, the same one the start page makes.
    pub pending_open_example: bool,
    /// The AI & start tab's "place the start kit" button, its centre in window points the last
    /// frame the tab was drawn (the `probe faction.start-kit-button` of the click step).
    pub start_kit_at: Option<egui::Pos2>,
    /// A scripted scroll for the AI & start tab's next frame (`faction:scroll=N`), consumed
    /// once.
    pub ai_scroll: Option<f32>,
    wizard: Option<Wizard>,
    /// The model and checklist per race and document revision — the same evaluations the Problems
    /// dock reads (UX-04, `faction::rules::Facts`).
    pub facts: super::rules::Facts,
    /// The faction list, per document revision.
    list: Option<(u64, Rc<Vec<RaceRow>>)>,
    /// The completeness count per race, so the list shows x / 12 without a second evaluation.
    scores: Option<(u64, Rc<Scores>)>,
    /// The Overview balance table, computed once per document revision and race (its seven
    /// Faction loads are too much to repeat every frame).
    balance: Option<(u64, u8, Option<super::balance::Balance>)>,
}

/// A race's `(passed, total)` completeness at the revision it was evaluated.
/// Per race: checklist rows passed, their number, and the units in its kit (the header's count).
type Scores = std::collections::BTreeMap<u8, (usize, usize, usize)>;

impl FactionView {
    /// Point the project's looks at a folder and name the mod (a project change reloads the looks;
    /// the same folder and id is a no-op, so calling it every frame costs nothing).
    pub fn set_project(&mut self, dir: Option<&std::path::Path>, module: &str) {
        self.project_module = module.to_string();
        self.ai.set_dir(dir);
        let wanted = dir.map(std::path::Path::to_path_buf);
        if self.looks_dir == wanted {
            return;
        }
        self.looks_dir = wanted.clone();
        self.looks.set_dir(wanted.as_deref());
    }
    /// The balance comparison against the six, cached per revision and race.
    pub fn balance(
        &mut self,
        doc: &TableDoc,
        race: u8,
        revision: u64,
    ) -> Option<super::balance::Balance> {
        if let Some((cached, cached_race, balance)) = &self.balance {
            if *cached == revision && *cached_race == race {
                return balance.clone();
            }
        }
        let balance = super::balance::check(doc, race);
        self.balance = Some((revision, race, balance.clone()));
        balance
    }

    /// The shipped building models (`script/sql_building.lua`), loaded once per install folder:
    /// the model picker's choices.
    pub fn building_models(&mut self, install: &str) -> &[super::artifacts::ModelChoice] {
        let stale = self
            .model_library
            .as_ref()
            .is_none_or(|(key, _)| key != install);
        if stale {
            self.model_library = Some((
                install.to_string(),
                super::artifacts::building_models(install, None),
            ));
        }
        self.model_library
            .as_ref()
            .map_or(&[], |(_, models)| models.as_slice())
    }

    /// Select a race (a list click, a step, or the race the wizard created).
    pub fn select_race(&mut self, race: u8) {
        if self.race != Some(race) {
            // The last message was about the race that leaves the screen.
            self.notice = None;
        }
        self.race = Some(race);
        self.pending_building = None;
        self.roster.selected = None;
        self.economy.rune = None;
    }

    /// EDAUD-29: the Find command focuses the faction search field.
    pub fn request_find(&mut self) {
        self.focus_search = true;
    }

    /// Show a tab.
    pub fn set_tab(&mut self, tab: Tab) {
        self.tab = tab;
    }

    /// One `faction:` scripted step that needs no document: `tab=`, `race=`, `search=`,
    /// `select=BUILDING`, `wizard=TEMPLATE` (open the New/Duplicate dialog). The shell handles
    /// `load=` and `new=` (they own the document).
    pub fn apply_step(&mut self, text: &str) -> Result<(), String> {
        let (verb, rest) = text.split_once('=').unwrap_or((text, ""));
        let value = rest.trim();
        match verb.trim().to_ascii_lowercase().as_str() {
            "tab" => {
                let tab = Tab::from_id(value)
                    .ok_or_else(|| format!("faction:tab needs a tab name, not '{value}'"))?;
                self.tab = tab;
                Ok(())
            }
            "race" => {
                let race: u8 = value
                    .parse()
                    .map_err(|_| format!("faction:race needs a whole-number race id: '{value}'"))?;
                self.select_race(race);
                Ok(())
            }
            "select" => match value.split_once(':') {
                // `select=unit:ID` picks a roster unit (the roster's own selection).
                Some(("unit", unit)) => {
                    let unit: u16 = unit.trim().parse().map_err(|_| {
                        format!("faction:select=unit needs a whole-number unit id, not '{value}'")
                    })?;
                    self.roster.selected = Some(unit);
                    self.tab = Tab::Roster;
                    Ok(())
                }
                // A building selects on the tech graph, as it always did.
                Some((other, _)) => Err(format!(
                    "faction:select needs BUILDING or unit:ID, not '{other}:'"
                )),
                None => {
                    let building: u16 = value.parse().map_err(|_| {
                        format!("faction:select needs a whole-number building id: '{value}'")
                    })?;
                    self.pending_building = Some(building);
                    self.tab = Tab::Buildings;
                    Ok(())
                }
            },
            "search" => {
                self.search = value.to_string();
                Ok(())
            }
            // Open the New/Duplicate dialog without creating anything (a capture of the wizard),
            // optionally on a step: `wizard=blank`, `wizard=1:Name`, `wizard=1:Name:step`,
            // `wizard=blank:Name:step`, `wizard:step=N`.
            "wizard" => {
                let (what, step) = match value.rsplit_once(':') {
                    Some((what, step)) if WizardStep::from_id(step).is_some() => {
                        (what, WizardStep::from_id(step))
                    }
                    _ => (value, None),
                };
                let request = parse_create(what)?;
                let source = match request.template {
                    FactionTemplate::Copy(race) => Some(race),
                    FactionTemplate::Blank => None,
                };
                let mut wizard = Wizard::new(source, request.name, false);
                wizard.look = request.look;
                wizard.kit = request.kit;
                if let Some(step) = step {
                    wizard.step = step;
                }
                self.wizard = Some(wizard);
                Ok(())
            }
            // Close the wizard without writing anything (a scripted run's cancel).
            "wizard-close" => {
                self.wizard = None;
                Ok(())
            }
            // The dialog's step without reopening it: `wizard-step=Review`.
            "wizard-step" => {
                let step = WizardStep::from_id(value)
                    .ok_or_else(|| format!("faction:wizard-step needs a step, not '{value}'"))?;
                let wizard = self
                    .wizard
                    .as_mut()
                    .ok_or_else(|| "faction:wizard-step: the dialog is not open".to_string())?;
                wizard.step = step;
                Ok(())
            }
            // The identity step's fields and the kit toggles (a capture or a scripted run).
            // Bring one Look & names card into view.
            "show" => {
                self.tab = Tab::LookAndNames;
                self.look.apply_step(text)
            }
            "wizard-name" => {
                let wizard = self
                    .wizard
                    .as_mut()
                    .ok_or_else(|| "faction:wizard-name: the wizard is not open".to_string())?;
                wizard.name = value.to_string();
                Ok(())
            }
            "wizard-look" | "wizard-colour" => {
                let colour = super::look::parse_hex(value).ok_or_else(|| {
                    format!("faction:wizard-look needs a hex colour (#rrggbb), not '{value}'")
                })?;
                let wizard = self
                    .wizard
                    .as_mut()
                    .ok_or_else(|| "faction:wizard-look: the wizard is not open".to_string())?;
                wizard.look.colour = colour;
                Ok(())
            }
            "wizard-crest" => {
                let wizard = self
                    .wizard
                    .as_mut()
                    .ok_or_else(|| "faction:wizard-crest: the wizard is not open".to_string())?;
                wizard.look.crest = super::look::Crest::from_id(value);
                Ok(())
            }
            "kit" => {
                let wizard = self
                    .wizard
                    .as_mut()
                    .ok_or_else(|| "faction:kit: the wizard is not open".to_string())?;
                match value.to_ascii_lowercase().as_str() {
                    "all" => wizard.kit = Default::default(),
                    "units" => wizard.kit.units = !wizard.kit.units,
                    "research" => wizard.kit.research = !wizard.kit.research,
                    "relations" => wizard.kit.relations = !wizard.kit.relations,
                    other => {
                        return Err(format!(
                            "faction:kit takes units, research or relations, not '{other}'"
                        ))
                    }
                }
                Ok(())
            }
            other => Err(format!(
                "faction:{other} is not a step here (tab, race, select, search, wizard, \
                 wizard-step, wizard-name, wizard-look, wizard-crest, kit, name, look, crest, \
                 show, fill, try, new)"
            )),
        }
    }

    /// Open the New faction dialog (the list's button and the palette's New faction… command):
    /// `source` is the race to copy, `None` starts blank.
    pub fn open_new_dialog(&mut self, source: Option<u8>) {
        let name = source.map_or_else(
            || "New faction".to_string(),
            |race| format!("Race {race} (copy)"),
        );
        self.wizard = Some(Wizard::new(source, name, false));
    }

    /// Pick a faction to show when none is chosen yet (the palette's Duplicate command, before the
    /// editor has drawn a frame).
    pub fn ensure_selection(&mut self, doc: &TableDoc, revision: u64) {
        ensure_race(doc, self, revision);
    }

    /// Open the Duplicate faction dialog for the race on show.
    pub fn open_duplicate_dialog(&mut self) {
        let Some(race) = self.race else {
            return;
        };
        let name = self.facts.cached(race).map_or_else(
            || format!("Race {race} (copy)"),
            |entry| format!("{} (copy)", entry.faction.name),
        );
        self.wizard = Some(Wizard::new(Some(race), name, true));
    }

    /// Whether the New/Duplicate dialog is open.
    #[cfg(test)]
    pub fn dialog_open(&self) -> bool {
        self.wizard.is_some()
    }

    /// The request the open wizard's Create button would send (a scripted step presses it, so a
    /// run can walk all four steps and then create).
    pub fn wizard_create_request(&self) -> Option<CreateRequest> {
        let wizard = self.wizard.as_ref()?;
        Some(CreateRequest {
            template: wizard
                .source
                .map_or(FactionTemplate::Blank, FactionTemplate::Copy),
            name: wizard.name.trim().to_string(),
            look: wizard.look,
            kit: wizard.kit,
        })
    }

    /// Close the New/Duplicate dialog (a created faction, or a scripted cancel).
    pub fn close_wizard(&mut self) {
        self.wizard = None;
    }

    /// Run the completeness checks and put the result in the status line (the palette's Validate
    /// command, through the same sentence the header's button shows).
    pub fn validate(&mut self, doc: &TableDoc, revision: u64) {
        if let Some(entry) = self.entry(doc, revision) {
            self.notice = Some(checklist_note(&entry.faction, &entry.checklist));
        }
    }

    /// The faction list of this document revision, grouped and filtered by the search.
    fn races(&mut self, doc: &TableDoc, revision: u64) -> Rc<Vec<RaceRow>> {
        if let Some((cached, rows)) = &self.list {
            if *cached == revision {
                return Rc::clone(rows);
            }
        }
        let rows = Rc::new(collect_races(doc));
        self.list = Some((revision, Rc::clone(&rows)));
        rows
    }

    /// The completeness count of every race at this revision, from the same cached evaluation the
    /// Problems dock reads — the list's `x / 12` costs no second rule run (EDITOR-FACTION-4).
    fn scores(&mut self, doc: &TableDoc, revision: u64) -> Rc<Scores> {
        if let Some((cached, scores)) = &self.scores {
            if *cached == revision {
                return Rc::clone(scores);
            }
        }
        let rows = self.races(doc, revision);
        let mut scores = std::collections::BTreeMap::new();
        for row in rows.iter() {
            // Creature and neutral races have no player kit to rate; skipping them keeps the
            // list's badge pass to the playable and modded factions (the Other rows still list
            // their building and unit counts from the same snapshot).
            if row.group == Group::Other {
                continue;
            }
            if let Some(entry) = self.facts.get(doc, row.race, revision) {
                scores.insert(
                    row.race,
                    (
                        entry.checklist.passed,
                        entry.checklist.items.len(),
                        entry.faction.units.len(),
                    ),
                );
            }
        }
        let scores = Rc::new(scores);
        self.scores = Some((revision, Rc::clone(&scores)));
        scores
    }

    /// One `faction.*` value a `probe:` step prints (EDITOR-PROOF-3). The values are this
    /// editor's own state and, where a scenario needs a rule's answer, the same evaluation the
    /// checklist runs (no second rule system).
    pub fn probe(&self, key: &str, doc: Option<&TableDoc>) -> Result<String, String> {
        let race = self.race;
        let yes_no = |b: bool| if b { "yes" } else { "no" }.to_string();
        Ok(match key {
            "faction.race" => race.map_or_else(|| "none".to_string(), |race| race.to_string()),
            // The selected race's monument kind, as the race row names it (FACTION-01-6's
            // repair: 0x400 before it, a free 0x1000.. kind after).
            "faction.monument-kind" => match (race, doc) {
                (Some(race), Some(doc)) => doc
                    .value_of(
                        super::model::RACE_EXTENSION,
                        i64::from(race),
                        "MonumentObject",
                    )
                    .and_then(|value| value.as_i64())
                    .map(|kind| format!("0x{kind:03X}"))
                    .unwrap_or_else(|| "none".to_string()),
                _ => "none".to_string(),
            },
            "faction.tab" => self.tab.label().to_string(),
            // The roster unit a Fix or the `faction:select=unit:ID` step picked (the roster
            // page's selection, GAMEDATA-UNDEAD item 3's acceptance).
            "faction.roster" => self
                .roster
                .selected
                .map_or_else(|| "none".to_string(), |unit| unit.to_string()),
            "faction.start-kit-button" => self.start_kit_at.map_or_else(
                || "not drawn".to_string(),
                |pos| format!("{:.0},{:.0}", pos.x, pos.y),
            ),
            "faction.look" => race.map_or_else(String::new, |race| {
                super::look::hex(self.looks.look(race).colour)
            }),
            "faction.crest" => race.map_or_else(String::new, |race| {
                self.looks.look(race).crest.id().to_string()
            }),
            "faction.own-look" => race.map_or_else(
                || yes_no(false),
                |race| yes_no(self.looks.stored(race).is_some()),
            ),
            "faction.wizard" => self.wizard.as_ref().map_or_else(
                || "closed".to_string(),
                |wizard| wizard.step.label().to_string(),
            ),
            "faction.plan" => match self.wizard.as_ref().and_then(|w| w.preview.as_ref()) {
                Some((_, Ok(plan))) => format!(
                    "race {}, {} building{}, {} unit{}, {} text{}, {} / {} checks",
                    plan.race,
                    plan.report.buildings.len(),
                    crate::ui::widgets::plural_suffix(plan.report.buildings.len()),
                    plan.report.units.len(),
                    crate::ui::widgets::plural_suffix(plan.report.units.len()),
                    plan.report.texts.len(),
                    crate::ui::widgets::plural_suffix(plan.report.texts.len()),
                    plan.checklist.passed,
                    plan.checklist.items.len()
                ),
                Some((_, Err(error))) => format!("refused: {error}"),
                None => "none".to_string(),
            },
            "faction.kit" => self.wizard.as_ref().map_or_else(String::new, |wizard| {
                format!(
                    "units {}, research {}, relations {}",
                    yes_no(wizard.kit.units),
                    yes_no(wizard.kit.research),
                    yes_no(wizard.kit.relations)
                )
            }),
            "faction.list" => self
                .list
                .as_ref()
                .map_or_else(|| "none".to_string(), |(_, rows)| rows.len().to_string()),
            "faction.added" => self
                .try_map
                .added
                .map_or_else(String::new, |id| id.to_string()),
            "faction.try" => self
                .try_map
                .prepared
                .as_ref()
                .map_or_else(String::new, |(path, _)| path.display().to_string()),
            "faction.try.file" => yes_no(
                self.try_map
                    .prepared
                    .as_ref()
                    .is_some_and(|(path, _)| path.is_file()),
            ),
            "faction.name_text" => {
                let doc = doc.ok_or_else(|| "no database is loaded".to_string())?;
                let race = race.ok_or_else(|| "no faction is selected".to_string())?;
                super::model::Faction::load(doc, race)?
                    .name_text
                    .to_string()
            }
            "faction.try.pick" => self.try_map.picked_stem(),
            "faction.try.maps" => self.try_map.map_count().to_string(),
            "faction.try.open" => yes_no(self.try_map.is_open()),
            "faction.score" | "faction.names" => {
                let doc = doc.ok_or_else(|| "no database is loaded".to_string())?;
                let race = race.ok_or_else(|| "no faction is selected".to_string())?;
                let faction = super::model::Faction::load(doc, race)?;
                if key == "faction.score" {
                    let checklist = super::rules::RuleSet::default_rules().evaluate(&faction, doc);
                    format!("{} / {}", checklist.passed, checklist.items.len())
                } else {
                    let texts = super::rules::named_texts(&faction, doc);
                    let languages = doc.languages();
                    let missing: usize = texts
                        .iter()
                        .map(|text| {
                            let present: Vec<u8> = doc
                                .text_languages(text.id)
                                .into_iter()
                                .map(|(language, _)| language)
                                .collect();
                            languages
                                .iter()
                                .filter(|language| !present.contains(language))
                                .count()
                        })
                        .sum();
                    format!(
                        "{} text{}, {} language{}, {} missing",
                        texts.len(),
                        crate::ui::widgets::plural_suffix(texts.len()),
                        languages.len(),
                        crate::ui::widgets::plural_suffix(languages.len()),
                        missing
                    )
                }
            }
            "faction.failures" => {
                let doc = doc.ok_or_else(|| "no database is loaded".to_string())?;
                let race = race.ok_or_else(|| "no faction is selected".to_string())?;
                let faction = super::model::Faction::load(doc, race)?;
                let checklist = super::rules::RuleSet::default_rules().evaluate(&faction, doc);
                let failed: Vec<String> = checklist
                    .failures()
                    .map(|item| format!("{}: {}", item.id, item.message))
                    .collect();
                if failed.is_empty() {
                    "none".to_string()
                } else {
                    failed.join(" | ")
                }
            }
            "faction.ai" => race.map_or_else(
                || "none".to_string(),
                |race| super::ai_view::summary(&self.ai.profile(race)),
            ),
            "faction.spells" => {
                let doc = doc.ok_or_else(|| "no database is loaded".to_string())?;
                let unit = self
                    .roster
                    .selected
                    .ok_or_else(|| "no roster unit is selected".to_string())?;
                let unit_spells = doc
                    .child_rows(super::model::UNIT_SPELLS, i64::from(unit))
                    .len();
                let creature = doc
                    .value_of(super::model::UNITS, i64::from(unit), "CreoID")
                    .and_then(|v| v.as_i64());
                let creature_spells = creature
                    .map(|creo| doc.child_rows(CREATURE_SPELLS, creo).len())
                    .unwrap_or(0);
                format!(
                    "unit {unit}: {unit_spells} spell row{}, creature {creature_spells}",
                    crate::ui::widgets::plural_suffix(unit_spells)
                )
            }
            "faction.balance" => {
                let doc = doc.ok_or_else(|| "no database is loaded".to_string())?;
                let race = race.ok_or_else(|| "no faction is selected".to_string())?;
                super::balance::check(doc, race)
                    .ok_or_else(|| format!("race {race} cannot be measured against the six"))?
                    .summary()
            }
            "faction.worker_body" => {
                let doc = doc.ok_or_else(|| "no database is loaded".to_string())?;
                let race = race.ok_or_else(|| "no faction is selected".to_string())?;
                let faction = super::model::Faction::load(doc, race)?;
                let engine = doc
                    .value_of(super::model::RACE_EXTENSION, i64::from(race), "EngineRace")
                    .and_then(|v| v.as_i64())
                    .and_then(|v| u8::try_from(v).ok())
                    .filter(|v| (1..=6).contains(v))
                    .unwrap_or(race);
                let body = faction
                    .worker_body
                    .or_else(|| sf_game::rts::workers::worker_body(engine));
                match body {
                    Some((plain, employed)) => format!(
                        "{plain} / {employed} ({})",
                        if faction.worker_body.is_some() {
                            "chunk 2038"
                        } else {
                            "engine default"
                        }
                    ),
                    None => "none".to_string(),
                }
            }
            "faction.models" => {
                if self.model_choice.is_empty() {
                    "none".to_string()
                } else {
                    self.model_choice
                        .iter()
                        .map(|(building, source)| format!("{building}={source}"))
                        .collect::<Vec<_>>()
                        .join(" ")
                }
            }
            "faction.ai.error" => self.ai.error().unwrap_or("none").to_string(),
            "faction.ai.unsaved" => yes_no(self.ai.has_unsaved()),
            // Whether the section's file is on the disk now (a Save wrote it).
            "faction.ai.file" => yes_no(self.ai.file_on_disk()),
            _ => return Err(format!("unknown faction probe '{key}'")),
        })
    }

    /// The selected race's model and checklist for this revision (one shared evaluation with the
    /// Problems dock).
    fn entry(&mut self, doc: &TableDoc, revision: u64) -> Option<Rc<super::rules::FactsOfRace>> {
        let race = self.race?;
        self.facts.get(doc, race, revision)
    }
}

/// Name one committed edit in the project History (UX-06) as the Factions owner. Every point this
/// editor pushes one undo entry calls it with a sentence a person can read, so the dock's History
/// lists named steps instead of the table document's generic "costs: 4 rows".
pub(crate) fn as_step<R>(
    doc: &mut TableDoc,
    name: String,
    action: impl FnOnce(&mut TableDoc) -> R,
) -> R {
    doc.as_step(
        crate::ui::history::Step::new(crate::ui::history::Owner::Faction, name),
        action,
    )
}

/// Read a `faction:new=`/wizard argument: `blank[:NAME]` or `SOURCE[:NAME]` (a race id).
pub fn parse_create(value: &str) -> Result<CreateRequest, String> {
    let value = value.trim();
    let (kind, name) = value
        .split_once(':')
        .map_or((value, ""), |(kind, name)| (kind, name));
    let name = name.trim();
    if kind.eq_ignore_ascii_case("blank") {
        return Ok(CreateRequest {
            template: FactionTemplate::Blank,
            name: if name.is_empty() {
                "New faction".to_string()
            } else {
                name.to_string()
            },
            look: super::look::default_look(0),
            kit: super::wizard::KitOptions::default(),
        });
    }
    let source: u8 = kind
        .parse()
        .map_err(|_| format!("faction:new needs 'blank' or a race id to copy, not '{value}'"))?;
    Ok(CreateRequest {
        template: FactionTemplate::Copy(source),
        name: if name.is_empty() {
            format!("Race {source} (copy)")
        } else {
            name.to_string()
        },
        look: super::look::default_look(source),
        kit: super::wizard::KitOptions::default(),
    })
}

/// The sentence the header's Validate button and the palette's Validate command both show.
fn checklist_note(faction: &Faction, checklist: &Checklist) -> (bool, String) {
    (
        checklist.errors > 0,
        format!(
            "{}: {} / {} checks passed, {} error{}, {} warning{}",
            faction.name,
            checklist.passed,
            checklist.items.len(),
            checklist.errors,
            crate::ui::widgets::plural_suffix(checklist.errors),
            checklist.warnings,
            crate::ui::widgets::plural_suffix(checklist.warnings)
        ),
    )
}

/// Draw the Faction editor. The shell owns the document: it takes it out of the Data tab, draws,
/// puts it back, and then carries out the [`Outcome`].
pub fn show(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    view: &mut FactionView,
    tech: &mut TechState,
    install: &str,
    mod_dir: Option<&std::path::Path>,
    revision: u64,
) -> Outcome {
    let mut outcome = Outcome::default();
    let theme = style::theme(ui.ctx());
    view.facts.set_ai(&view.ai);
    ensure_race(doc, view, revision);
    let races = view.races(doc, revision);
    let Some(entry) = view.entry(doc, revision) else {
        ui.label(
            egui::RichText::new("Pick a faction on the left, or create one with New faction.")
                .color(theme.mute),
        );
        return outcome;
    };
    if let Some(building) = view.pending_building.take() {
        tech.selected = Some(building);
    }

    let area = ui.available_rect_before_wrap();
    let [list_rect, centre_rect, check_rect] = pane_rects(area);
    let scores = view.scores(doc, revision);

    {
        let mut list_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(list_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        list_pane(&mut list_ui, view, &races, &scores);
    }
    {
        let mut centre = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(centre_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        let edited = centre_pane(
            &mut centre,
            doc,
            view,
            tech,
            &entry,
            install,
            mod_dir,
            revision,
        );
        outcome.edited |= edited;
        outcome.ai_edited = std::mem::take(&mut view.ai_edited);
        if let Some(row) = view.roster.open_row.take() {
            outcome.open_row = Some(row);
        }
        if let Some(row) = view.economy.open_row.take() {
            outcome.open_row = Some(row);
        }
        if let Some(row) = view.relations.open_row.take() {
            outcome.open_row = Some(row);
        }
        if let Some(row) = view.look.open_row.take() {
            outcome.open_row = Some(row);
        }
        if let Some(request) = view.try_map.take_request() {
            outcome.try_map = Some(request);
        }
        if let Some(artifacts) = view.pending_artifacts.take() {
            outcome.artifacts = Some(artifacts);
        }
    }
    {
        let mut check_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(check_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        let coverage = view.facts.coverage(doc, entry.faction.race);
        if let Some(row) = checklist_pane(&mut check_ui, &entry.checklist, coverage) {
            if let Some(tab) = Tab::of_rule(row.tab) {
                view.tab = tab;
                select_jump(view, tech, &row);
            } else {
                outcome.open_row = row.row;
            }
        }
    }
    ui.advance_cursor_after_rect(area);
    outcome
}

/// The three columns of the editor in `area`: the faction list, the centre and the checklist.
fn pane_rects(area: egui::Rect) -> [egui::Rect; 3] {
    let width = area.width();
    let list_width = LIST_WIDTH.min(width * 0.3).max(180.0);
    let check_width = CHECK_WIDTH.min(width * 0.3).max(200.0);
    let list = egui::Rect::from_min_max(area.min, egui::pos2(area.min.x + list_width, area.max.y));
    let check =
        egui::Rect::from_min_max(egui::pos2(area.max.x - check_width, area.min.y), area.max);
    let centre = egui::Rect::from_min_max(
        egui::pos2(list.max.x + style::SPACE_2, area.min.y),
        egui::pos2(check.min.x - style::SPACE_2, area.max.y),
    );
    [list, centre, check]
}

/// Draw the New/Duplicate faction dialog when it is open. The shell calls this outside the
/// panels: a window created inside a panel would be clipped to the panel and painted under it.
/// Returns the request when Create was pressed.
pub fn wizard_request(
    view: &mut FactionView,
    ctx: &egui::Context,
    doc: &TableDoc,
    revision: u64,
) -> Option<CreateRequest> {
    // Only draw while the dialog is open (an open dialog's `Some` borrow is dropped at once).
    view.wizard.as_ref()?;
    // The template cards count a kit's units as the faction's header does.
    let scores = view.scores(doc, revision);
    let races: Vec<RaceRow> = view
        .races(doc, revision)
        .iter()
        .map(|row| RaceRow {
            units: scores.get(&row.race).map_or(row.units, |s| s.2),
            ..row.clone()
        })
        .collect();
    wizard_window(ctx, &races, view, doc, revision)
}

/// Pick a race the first time, and after the document lost it (a reload).
fn ensure_race(doc: &TableDoc, view: &mut FactionView, revision: u64) {
    let valid = view
        .race
        .is_some_and(|race| doc.row_exists(RACES, i64::from(race)));
    if valid {
        return;
    }
    let rows = view.races(doc, revision);
    let pick = rows
        .iter()
        .find(|row| row.group == Group::Mod && row.buildings > 0)
        .or_else(|| {
            rows.iter()
                .find(|row| row.group == Group::Shipped && row.buildings > 0)
        })
        .or_else(|| rows.iter().find(|row| row.buildings > 0))
        .or_else(|| rows.first());
    view.race = pick.map(|row| row.race);
}

/// The faction's units in words: the monument roster first, then the race's other (titan,
/// tower, swarm, siege) units, so the header's count and the roster check cannot look like a
/// disagreement.
fn unit_breakdown(faction: &Faction) -> String {
    let roster = faction.roster_units().len();
    let others = faction.units.len().saturating_sub(roster);
    if others == 0 {
        format!("{roster} unit{}", crate::ui::widgets::plural_suffix(roster))
    } else {
        format!(
            "{roster} army + {others} engine/summon unit{}",
            crate::ui::widgets::plural_suffix(others)
        )
    }
}

/// Every race row of the document, in the engine's order, grouped for the list.
fn collect_races(doc: &TableDoc) -> Vec<RaceRow> {
    factions::factions(doc)
        .into_iter()
        .map(|faction| RaceRow {
            race: faction.race,
            name: faction.name,
            faction: faction.faction,
            buildings: faction.buildings.len(),
            units: faction.units.len(),
            runes: faction.worker_runes.len(),
            group: group_of(doc, faction.race),
        })
        .collect()
}

/// Which group a race belongs to, from the data: the six playable races are
/// `DEFAULT_RACE_DEFS`, a race the project added owns a `2037` row, the rest are creature and
/// neutral races. A shipped race that gains a `2037` row (an edited headquarters) stays shipped.
fn group_of(doc: &TableDoc, race: u8) -> Group {
    if sf_game::rts::catalog::DEFAULT_RACE_DEFS
        .iter()
        .any(|def| def.race == race)
    {
        return Group::Shipped;
    }
    if doc.row_exists(RACE_EXTENSION, i64::from(race)) {
        return Group::Mod;
    }
    Group::Other
}

/// The left pane: search, the one creation command, and the grouped race list.
fn list_pane(ui: &mut egui::Ui, view: &mut FactionView, races: &[RaceRow], scores: &Scores) {
    let theme = style::theme(ui.ctx());
    widgets::pane(
        ui,
        PaneSide::List,
        Some(Icon::Faction),
        "Factions",
        Some(&crate::ui::widgets::plural(
            races.len(),
            "faction",
            "factions",
        )),
        |ui| {
            ui.horizontal(|ui| {
                let search =
                    crate::ui::widgets::search_field(ui, &mut view.search, "Find a faction");
                if view.focus_search {
                    search.request_focus();
                    view.focus_search = false;
                }
            });
            ui.add_space(style::SPACE_1);
            if widgets::button(
                ui,
                ButtonKind::Default,
                Some(Icon::Plus),
                "New faction…",
                true,
                "copy a race's whole kit to fresh ids, or start a blank faction (the one \
                 creation command)",
            )
            .clicked()
            {
                let source = view.race.or_else(|| {
                    races
                        .iter()
                        .find(|row| row.buildings > 0)
                        .map(|row| row.race)
                });
                view.wizard = Some(Wizard::new(source, "New faction".to_string(), false));
            }
            ui.add_space(style::SPACE_1);
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                Some(Icon::Faction),
                "Open the Undead example…",
                true,
                "build the Undead example mod (a complete undead faction) from your install \
                 into a folder you choose, and open it",
            )
            .clicked()
            {
                view.pending_open_example = true;
            }
            ui.add_space(style::SPACE_2);
            ui.separator();
            let needle = view.search.trim().to_ascii_lowercase();
            let matches = |row: &RaceRow| {
                needle.is_empty()
                    || crate::ui::widgets::search_matches(&needle, &row.name)
                    || row.race.to_string() == needle
                    || format!("race {}", row.race) == needle
            };
            egui::ScrollArea::vertical()
                .id_salt("faction_race_list")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for group in [Group::Mod, Group::Shipped, Group::Other] {
                        let rows: Vec<&RaceRow> = races
                            .iter()
                            .filter(|row| row.group == group && matches(row))
                            .collect();
                        if rows.is_empty() {
                            continue;
                        }
                        ui.add_space(style::SPACE_2);
                        ui.label(
                            egui::RichText::new(group.title())
                                .small()
                                .strong()
                                .color(theme.mute),
                        );
                        for row in rows {
                            let selected = view.race == Some(row.race);
                            let units = scores.get(&row.race).map_or(row.units, |s| s.2);
                            let subtitle = format!(
                                "race {} · {} bld · {} unit{}",
                                row.race,
                                row.buildings,
                                units,
                                crate::ui::widgets::plural_suffix(units)
                            );
                            // The look comes from the project's file; a creature/neutral race
                            // keeps the plain users icon (it is not a player faction).
                            let look = view.looks.look(row.race);
                            let clickable = race_row(
                                ui,
                                row.race,
                                &row.name,
                                &subtitle,
                                group == Group::Other,
                                look,
                                scores.get(&row.race).map(|s| (s.0, s.1)),
                                selected,
                            );
                            if clickable.clicked() {
                                view.select_race(row.race);
                            }
                        }
                    }
                    if races.is_empty() {
                        ui.label(
                            egui::RichText::new("This database has no races.")
                                .small()
                                .color(theme.mute),
                        );
                    }
                });
        },
    );
}

/// One race row with its mark: the crest glyph on the faction's colour, the name, the race and
/// kit line, and the completeness count (`9 / 12`; EDITOR-FACTION-11).
#[allow(clippy::too_many_arguments)]
fn race_row(
    ui: &mut egui::Ui,
    race: u8,
    title: &str,
    subtitle: &str,
    neutral: bool,
    look: super::look::Look,
    score: Option<(usize, usize)>,
    selected: bool,
) -> egui::Response {
    let theme = style::theme(ui.ctx());
    let height = 44.0;
    let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), height));
    let response = ui.interact(
        rect,
        egui::Id::unique(("faction_race", race)),
        egui::Sense::click(),
    );
    if selected || response.hovered() {
        ui.painter().rect_filled(
            rect,
            egui::CornerRadius::same(style::RADIUS_ROW),
            if selected { theme.accent_bg } else { theme.bg2 },
        );
    }
    if selected {
        ui.painter().rect_filled(
            egui::Rect::from_min_size(rect.min, egui::vec2(2.0, height)),
            egui::CornerRadius::ZERO,
            theme.accent,
        );
    }
    let content = rect.shrink2(egui::vec2(style::SPACE_2, 2.0));
    // The mark: a rounded square in the faction's colour with its crest.
    let mark = egui::Rect::from_min_size(content.min, egui::vec2(34.0, 34.0));
    let fill = if neutral {
        theme.bg3
    } else {
        egui::Color32::from_rgb(look.colour[0], look.colour[1], look.colour[2])
    };
    ui.painter().rect_filled(mark, 6.0, fill);
    ui.painter().text(
        mark.center(),
        egui::Align2::CENTER_CENTER,
        if neutral {
            Icon::Users.glyph()
        } else {
            look.crest.icon().glyph()
        },
        egui::FontId::proportional(18.0),
        if neutral { theme.dim } else { theme.on_accent },
    );
    let text_left = mark.right() + style::SPACE_2;
    let mut text_right = content.right();
    if let Some((passed, total)) = score {
        let text = format!("{passed} / {total}");
        let badge = ui.painter().layout_no_wrap(
            text.clone(),
            egui::FontId::proportional(style::SMALL),
            theme.text,
        );
        let width = badge.size().x + 2.0 * style::BADGE_PADDING;
        let at = egui::pos2(text_right - width, content.top() + 1.0);
        let boxed = egui::Rect::from_min_size(at, egui::vec2(width, 18.0));
        let tone = if passed == total {
            theme.ok
        } else if passed * 3 >= total * 2 {
            theme.warn
        } else {
            theme.error
        };
        ui.painter()
            .rect_filled(boxed, 9.0, tone.gamma_multiply(0.18));
        ui.painter().galley(
            egui::pos2(boxed.center().x - badge.size().x / 2.0, boxed.top() + 3.0),
            badge,
            tone,
        );
        text_right = boxed.left() - style::SPACE_2;
    }
    let mut text = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_max(
                egui::pos2(text_left, content.top()),
                egui::pos2(text_right, content.bottom()),
            ))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    text.spacing_mut().item_spacing.y = 0.0;
    text.add(
        egui::Label::new(egui::RichText::new(title).color(if selected {
            theme.accent
        } else {
            theme.text
        }))
        .selectable(false)
        .truncate(),
    );
    text.add(
        egui::Label::new(egui::RichText::new(subtitle).small().color(theme.mute))
            .selectable(false)
            .truncate(),
    );
    response.on_hover_text("show this race's faction")
}

/// The centre: the faction's header, the tab row and the selected tab's body.
#[allow(clippy::too_many_arguments)]
fn centre_pane(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    view: &mut FactionView,
    tech: &mut TechState,
    entry: &super::rules::FactsOfRace,
    install: &str,
    mod_dir: Option<&std::path::Path>,
    revision: u64,
) -> bool {
    let theme = style::theme(ui.ctx());
    let faction = &entry.faction;
    let look = view.looks.look(faction.race);
    // The name, its ids and the three commands share one line when the column holds them, else
    // the commands take a line of their own: a long name never pushes a button off the edge.
    let name_width = ui
        .painter()
        .layout_no_wrap(
            faction.name.clone(),
            egui::FontId::proportional(style::TITLE),
            theme.text,
        )
        .size()
        .x;
    let one_line = name_width + HEADER_REST <= ui.available_width();
    ui.horizontal_wrapped(|ui| {
        // The faction's mark beside its name: the crest on its colour (EDT-03).
        let (mark, _) = ui.allocate_exact_size(egui::vec2(30.0, 30.0), egui::Sense::hover());
        ui.painter().rect_filled(
            mark,
            6.0,
            egui::Color32::from_rgb(look.colour[0], look.colour[1], look.colour[2]),
        );
        ui.painter().text(
            mark.center(),
            egui::Align2::CENTER_CENTER,
            look.crest.icon().glyph(),
            egui::FontId::proportional(16.0),
            theme.on_accent,
        );
        ui.label(
            egui::RichText::new(&faction.name)
                .strong()
                .size(style::TITLE)
                .color(theme.text),
        );
        // The diplomacy faction is in the badge's tooltip (and on Overview): as a second badge
        // it crowded the commands.
        ui.scope(|ui| badge(ui, BadgeTone::Neutral, &format!("race {}", faction.race)))
            .response
            .on_hover_text(format!("diplomacy faction {}", faction.faction));
        if !one_line {
            ui.end_row();
        }
        let commands = if one_line {
            egui::Layout::right_to_left(egui::Align::Center)
        } else {
            egui::Layout::left_to_right(egui::Align::Center)
        };
        ui.with_layout(commands, |ui| {
            if widgets::button(
                ui,
                ButtonKind::Default,
                Some(Icon::Copy),
                "Duplicate faction…",
                true,
                "copy this faction's whole kit to fresh ids under a new name",
            )
            .clicked()
            {
                let mut wizard =
                    Wizard::new(Some(faction.race), format!("{} (copy)", faction.name), true);
                wizard.look = look;
                view.wizard = Some(wizard);
            }
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                Some(Icon::Check),
                "Validate",
                true,
                "run the completeness checks and put the result in the status line",
            )
            .clicked()
            {
                view.notice = Some(checklist_note(faction, &entry.checklist));
            }
            // EDT-04: the try dialog, which writes a free-game map with this faction in the
            // human seat and starts the game on it.
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                Some(Icon::Play),
                "Try on a skirmish map",
                true,
                "write a free-game map of this faction and start the game on it",
            )
            .clicked()
            {
                view.try_map
                    .open(faction, look, install, mod_dir, Some(&view.project_module));
            }
        });
    });
    let summary = format!(
        "{} building{} · {} · {} worker rune{} · {} plan{} · {} relation{}",
        faction.buildings.len(),
        crate::ui::widgets::plural_suffix(faction.buildings.len()),
        unit_breakdown(faction),
        faction.worker_runes.len(),
        crate::ui::widgets::plural_suffix(faction.worker_runes.len()),
        faction.plans.len(),
        crate::ui::widgets::plural_suffix(faction.plans.len()),
        faction.relations.len(),
        crate::ui::widgets::plural_suffix(faction.relations.len())
    );
    ui.label(egui::RichText::new(summary).small().color(theme.mute));
    if let Some((is_error, text)) = view.notice.clone() {
        ui.colored_label(if is_error { theme.error } else { theme.ok }, text.as_str());
    }
    ui.separator();
    let mut selected = view.tab;
    let items: Vec<TabItem<Tab>> = Tab::ALL
        .into_iter()
        .map(|tab| TabItem {
            value: tab,
            label: tab.label(),
            icon: Some(tab.icon()),
            tooltip: Some(tab.hint()),
            count: match tab {
                Tab::Roster => Some(faction.roster_units().len()),
                Tab::Buildings => Some(faction.buildings.len()),
                _ => None,
            },
        })
        .collect();
    if let Some(tab) = widgets::tabs(ui, &mut selected, &items) {
        view.tab = tab;
    }
    ui.separator();
    match view.tab {
        Tab::Overview => {
            let balance = view.balance(doc, faction.race, revision);
            overview(ui, doc, faction, balance.as_ref());
            false
        }
        Tab::Roster => {
            let mut edited =
                super::roster::show(ui, doc, faction, &mut view.roster, &mut view.notice);
            // EDT-04: the unit library beside the list, dragged in to add a unit (drawing both
            // panels is not an exclusive "or": the library runs every frame).
            edited |=
                super::try_map::add_units(ui, doc, faction, &mut view.try_map, &mut view.notice);
            edited
        }
        Tab::Buildings => {
            let library = view.building_models(install).to_vec();
            let mut edited = super::tech::view::show(
                ui,
                doc,
                faction.race,
                tech,
                install,
                revision,
                &mut view.model_choice,
                &library,
                &mut view.pending_artifacts,
            );
            let width = tech.below_width;
            ui.scope(|ui| {
                if width > 0.0 {
                    ui.set_max_width(width);
                }
                edited |= super::try_map::add_buildings(
                    ui,
                    doc,
                    faction,
                    tech,
                    &mut view.try_map,
                    &mut view.notice,
                    &mut view.pending_artifacts,
                    mod_dir,
                );
            });
            edited
        }
        Tab::Economy => super::economy::show(ui, doc, faction, &mut view.economy, &mut view.notice),
        Tab::Relations => {
            super::relations::show(ui, doc, faction, &mut view.relations, &mut view.notice)
        }
        Tab::LookAndNames => super::look::show(
            ui,
            doc,
            faction,
            &mut view.looks,
            &mut view.look,
            &mut view.notice,
        ),
        Tab::AiAndStart => {
            ai_and_start(ui, doc, faction, view);
            false
        }
    }
}

/// The Overview: what the faction is, from the identity rows and the kit's size.
fn overview(
    ui: &mut egui::Ui,
    doc: &TableDoc,
    faction: &Faction,
    balance: Option<&super::balance::Balance>,
) {
    let theme = style::theme(ui.ctx());
    egui::ScrollArea::vertical()
        .id_salt("faction_overview")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let unchanged = |value: &str| PropertyState::new(value, Some(value));
            let race = faction.race.to_string();
            widgets::property_value(
                ui,
                "Race",
                &race,
                &unchanged(&race),
                None,
                "the faction's race number: its buildings, creatures and starting kit carry it",
            );
            let name = format!("{} · text {}", faction.name, faction.name_text);
            widgets::property_value(
                ui,
                "Name",
                &name,
                &unchanged(&name),
                None,
                "the text entry the faction's name comes from",
            );
            let diplomacy = factions::faction_label(doc, faction.faction);
            widgets::property_value(
                ui,
                "Diplomacy",
                &diplomacy,
                &unchanged(&diplomacy),
                None,
                "the diplomacy faction number: this faction's row and column in the \
                 relations table",
            );
            if let Some(source) = faction.source_race {
                // The creation command cannot store the source in the tables; a model loaded from
                // the document has none, and then the row is left out rather than guessed.
                let source = format!("copied from race {source}");
                widgets::property_value(
                    ui,
                    "Source",
                    &source,
                    &unchanged(&source),
                    None,
                    "the faction this one was copied from (remembered until the editor is \
                     closed; the game data does not record it)",
                );
            }
            let ai = faction.ai.as_ref().map_or_else(
                || "Automatic (the difficulty and the race's data)".to_string(),
                super::ai_view::summary,
            );
            widgets::property_value(
                ui,
                "AI profile",
                &ai,
                &unchanged(&ai),
                None,
                "the per-race profile: edited on the AI & start tab, saved to the mod's \
                 ai/profiles.json and read at a free game's start; Automatic is the profile \
                 with no override",
            );
            ui.add_space(style::SPACE_3);
            ui.label(egui::RichText::new("Kit").strong().color(theme.text));
            let hq = faction.headquarters.map_or_else(
                || "none".to_string(),
                |(small, medium, large)| {
                    let sizes = [("small", small), ("medium", medium), ("large", large)];
                    let mut names: Vec<String> = sizes
                        .iter()
                        .filter(|(_, id)| *id != 0)
                        .map(|(_, id)| building_name(doc, *id))
                        .collect();
                    let unset: Vec<&str> = sizes
                        .iter()
                        .filter(|(_, id)| *id == 0)
                        .map(|(size, _)| *size)
                        .collect();
                    if names.is_empty() {
                        "none".to_string()
                    } else {
                        if !unset.is_empty() {
                            names.push(format!("no {} one", unset.join(" or ")));
                        }
                        names.join(" · ")
                    }
                },
            );
            let unchanged_hq = unchanged(&hq);
            widgets::property_value(
                ui,
                "Headquarters",
                &hq,
                &unchanged_hq,
                None,
                "the faction's small, medium and large headquarters",
            );
            let monument = faction
                .monument
                .as_ref()
                .map_or_else(|| "none".to_string(), |monument| monument.name.clone());
            let monument_tip = faction.monument.as_ref().map_or_else(
                || "the object that raises the faction's workers".to_string(),
                |monument| {
                    format!(
                        "the object that raises the faction's workers (object 0x{:03X})",
                        monument.kind
                    )
                },
            );
            widgets::property_value(
                ui,
                "Monument",
                &monument,
                &unchanged(&monument),
                None,
                &monument_tip,
            );
            let counts = format!("{} building{} · {} · {} plan item{}",
                faction.buildings.len(),  crate::ui::widgets::plural_suffix(faction.buildings.len()),
                unit_breakdown(faction),
                faction.plans.len()
            ,  crate::ui::widgets::plural_suffix(faction.plans.len()));
            widgets::property_value(
                ui,
                "Kit size",
                &counts,
                &unchanged(&counts),
                None,
                "buildings, army units, the engine's summon/engine units and plan items of this race",
            );
            let roster = faction.roster_units().len();
            let workers = faction.worker_runes.len();
            let army = format!("{roster} monument unit{} · {workers} worker rune{}", crate::ui::widgets::plural_suffix(roster), crate::ui::widgets::plural_suffix(workers));
            widgets::property_value(
                ui,
                "Production",
                &army,
                &unchanged(&army),
                None,
                "the units the monument can train, and the worker runes",
            );
            let goods = if faction.resources.is_empty() {
                "no goods named".to_string()
            } else {
                faction
                    .resources
                    .iter()
                    .map(|resource| resource.name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            };
            widgets::property_value(
                ui,
                "Goods spent",
                &goods,
                &unchanged(&goods),
                None,
                "the goods this kit's building and unit costs name",
            );
            super::balance::panel(ui, doc, faction, balance);
            ui.add_space(style::SPACE_3);
            ui.label(
                egui::RichText::new(
                    "A faction is identified by its race number: its race entry, its \
                     buildings and its creatures carry it. The diplomacy faction is a separate \
                     number, used by the relations table. The checklist on the right checks \
                     the same rules as the Problems list.",
                )
                .small()
                .color(theme.mute),
            );
        });
}

/// The AI & start tab: the race's AI profile (its typed controls) and the map-start template.
fn ai_and_start(ui: &mut egui::Ui, doc: &TableDoc, faction: &Faction, view: &mut FactionView) {
    let theme = style::theme(ui.ctx());
    let scripted_scroll = view.ai_scroll.take();
    let mut area = egui::ScrollArea::vertical().id_salt("faction_ai_start");
    if let Some(offset) = scripted_scroll {
        area = area.vertical_scroll_offset(offset);
    }
    area.auto_shrink([false, false]).show(ui, |ui| {
        ui.set_max_width((ui.available_width() - SCROLL_BAR).max(80.0));
        if let Some(edit) = super::ai_view::card(ui, faction, &view.ai, &mut view.ai_tab) {
            match super::ai_view::apply(&mut view.ai, faction, edit) {
                Ok(changed) => view.ai_edited |= changed,
                Err(why) => view.notice = Some((true, why)),
            }
        }
        ui.add_space(style::SPACE_4);
        ui.separator();
        ui.label(egui::RichText::new("Start").strong().color(theme.text));
        let unchanged = |value: &str| PropertyState::new(value, Some(value));
        let starts = if faction.start.buildings.is_empty() {
            "none".to_string()
        } else {
            faction
                .start
                .buildings
                .iter()
                .map(|id| building_name(doc, *id))
                .collect::<Vec<_>>()
                .join(" · ")
        };
        widgets::property_value(
            ui,
            "Start buildings",
            &starts,
            &unchanged(&starts),
            None,
            "the headquarters a map starts this faction with",
        );
        let monument = faction.start.monument.map_or_else(
            || "none".to_string(),
            |kind| match faction.monument.as_ref().filter(|m| m.kind == kind) {
                Some(monument) => monument.name.clone(),
                None => format!("object 0x{kind:03X}"),
            },
        );
        let monument_tip = faction.start.monument.map_or_else(
            || "the monument a map sets up for this faction".to_string(),
            |kind| format!("the monument a map sets up for this faction (object 0x{kind:03X})"),
        );
        widgets::property_value(
            ui,
            "Start monument",
            &monument,
            &unchanged(&monument),
            None,
            &monument_tip,
        );
        ui.add_space(style::SPACE_2);
        // Place the kit on the open map (the faction-editor gaps: the start kit was
        // scenario-only). The shell runs the placement through the map's placement
        // history (one undo step) and answers here, refusal or not.
        let place_kit = widgets::button(
            ui,
            ButtonKind::Default,
            Some(Icon::Home),
            "Place the start kit on the open map",
            true,
            "place the kit's start buildings into the open map's starting buildings (chunk \
                 0xB) around its first start point, owner seat 1; undo with the placement \
                 history",
        );
        view.start_kit_at = Some(place_kit.rect.center());
        if place_kit.clicked() {
            view.pending_place_kit = Some(1);
        }
        ui.label(
            egui::RichText::new(
                "Where a start building stands, who owns it and its level belong to each \
                     map, so placing them is done on the map; this tab shows the kit's start \
                     types.",
            )
            .small()
            .color(theme.mute),
        );
    });
}
/// The right column: the completeness checklist, live from the same rule registry.
fn checklist_pane(
    ui: &mut egui::Ui,
    checklist: &Checklist,
    coverage: Coverage,
) -> Option<JumpTarget> {
    let theme = style::theme(ui.ctx());
    let mut fix = None;
    let caption = format!("{} / {}", checklist.passed, checklist.items.len());
    widgets::pane(
        ui,
        PaneSide::Inspector,
        Some(Icon::Check),
        "Completeness",
        Some(&caption),
        |ui| {
            ui.horizontal(|ui| {
                let tone = if checklist.errors > 0 {
                    BadgeTone::Error
                } else if checklist.warnings > 0 {
                    BadgeTone::Warn
                } else {
                    BadgeTone::Ok
                };
                badge(ui, tone, &caption);
                ui.label(
                    egui::RichText::new(format!(
                        "{} error{}, {} warning{}",
                        checklist.errors,
                        crate::ui::widgets::plural_suffix(checklist.errors),
                        checklist.warnings,
                        crate::ui::widgets::plural_suffix(checklist.warnings)
                    ))
                    .small()
                    .color(theme.mute),
                );
            });
            // The share of rules that pass, as the mockup's bar.
            let share = checklist.passed as f32 / checklist.items.len().max(1) as f32;
            let (bar, _) = ui.allocate_exact_size(
                egui::vec2(ui.available_width(), style::SPACE_1),
                egui::Sense::hover(),
            );
            let round = egui::CornerRadius::same(2);
            ui.painter().rect_filled(bar, round, theme.bg3);
            let mut done = bar;
            done.set_width(bar.width() * share);
            ui.painter().rect_filled(done, round, theme.accent);
            ui.add_space(style::SPACE_1);
            if checklist.errors + checklist.warnings > 0 {
                if let Some(note) = coverage.note() {
                    ui.add(
                        egui::Label::new(egui::RichText::new(note).small().color(theme.mute))
                            .wrap(),
                    );
                    ui.add_space(style::SPACE_1);
                }
            }
            egui::ScrollArea::vertical()
                .id_salt("faction_checklist")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    // The messages wrap in front of the scroll bar, not under it.
                    ui.set_max_width((ui.available_width() - SCROLL_BAR).max(80.0));
                    for item in &checklist.items {
                        let (icon, tone) = if item.passed {
                            (Icon::Check, theme.ok)
                        } else {
                            match item.severity {
                                Severity::Error => (Icon::Close, theme.error),
                                Severity::Warning => (Icon::Alert, theme.warn),
                                Severity::Info => (Icon::Info, theme.blue),
                            }
                        };
                        ui.horizontal_top(|ui| {
                            ui.label(icon.rich(style::ICON_SMALL, tone));
                            ui.vertical(|ui| {
                                ui.add(
                                    egui::Label::new(
                                        egui::RichText::new(&item.message).small().color(
                                            if item.is_ok() { theme.dim } else { theme.text },
                                        ),
                                    )
                                    .wrap(),
                                );
                                if !item.is_ok() {
                                    let owned = Tab::of_rule(item.jump.tab).is_some();
                                    let label = if owned { "Fix" } else { "Open row" };
                                    let tip = if owned {
                                        "show the tab that owns this failure"
                                    } else {
                                        "show this row in Game data (the editor for it comes in \
                                         a later work package)"
                                    };
                                    if widgets::button(
                                        ui,
                                        ButtonKind::Ghost,
                                        None,
                                        label,
                                        true,
                                        tip,
                                    )
                                    .clicked()
                                    {
                                        fix = Some(item.jump.clone());
                                    }
                                }
                            });
                        });
                        ui.add_space(style::SPACE_1);
                    }
                });
        },
    );
    fix
}

/// A Fix's tab: select the object the rule named (a building on the graph, a unit in the roster,
/// a rune in the economy).
fn select_jump(view: &mut FactionView, tech: &mut TechState, jump: &JumpTarget) {
    let Some((_, key)) = jump.row else {
        return;
    };
    match Tab::of_rule(jump.tab) {
        Some(Tab::Buildings) => {
            if let Ok(building) = u16::try_from(key) {
                tech.selected = Some(building);
            }
        }
        Some(Tab::Roster) => {
            if let Ok(unit) = u16::try_from(key) {
                view.roster.selected = Some(unit);
            }
        }
        Some(Tab::Economy) => {
            if let Ok(item) = u16::try_from(key) {
                view.economy.rune = Some(item);
            }
        }
        _ => {}
    }
}

/// The New/Duplicate faction dialog, in four steps (EDT-04): Template, Identity (name, colour,
/// crest), Kit (what the copy takes) and Review (the ids the creation will write, computed by the
/// real creation path on a preview document, so no id is guessed). Returns the request when Create
/// was pressed; called by [`wizard_request`] outside the panels.
fn wizard_window(
    ctx: &egui::Context,
    races: &[RaceRow],
    view: &mut FactionView,
    doc: &TableDoc,
    revision: u64,
) -> Option<CreateRequest> {
    let theme = style::theme(ctx);
    let mut request = None;
    let mut close = false;
    let wizard = view.wizard.as_mut()?;
    // A modal, not a plain window (EDAUD-51): while the wizard is up its backdrop eats the
    // clicks and edits behind it, so no step is answered about an older state.
    let modal = egui::Modal::new(egui::Id::unique("faction-wizard")).show(ctx, |ui| {
        ui.set_width(560.0);
        ui.strong(if wizard.duplicate {
            "Duplicate faction"
        } else {
            "New faction"
        });
        ui.add_space(4.0);
        // The four steps. A step already passed is a button; clicking it goes back.
        ui.horizontal(|ui| {
            for (index, step) in WizardStep::ALL.into_iter().enumerate() {
                let current = wizard.step == step;
                let reached = step.index() <= wizard.step.index();
                let (fill, text) = if current {
                    (theme.accent, theme.on_accent)
                } else if reached {
                    (theme.bg4, theme.text)
                } else {
                    (theme.bg3, theme.mute)
                };
                let response = ui
                    .add(
                        egui::Button::new(
                            egui::RichText::new(format!("{} {}", index + 1, step.label()))
                                .color(text)
                                .small(),
                        )
                        .fill(fill)
                        .stroke(egui::Stroke::new(1.0, theme.line_strong)),
                    )
                    .on_hover_text(format!("{}: {}", step.label(), step.caption()));
                if response.clicked() {
                    wizard.step = step;
                }
                if index < WizardStep::ALL.len() - 1 {
                    ui.label(egui::RichText::new("›").color(theme.mute));
                }
            }
        });
        ui.add_space(style::SPACE_2);
        ui.separator();
        match wizard.step {
            WizardStep::Template => template_step(ui, races, wizard),
            WizardStep::Identity => identity_step(ui, wizard),
            WizardStep::Kit => kit_step(ui, wizard),
            WizardStep::Review => review_step(ui, doc, revision, wizard),
        }
        ui.separator();
        ui.horizontal(|ui| {
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                None,
                "Cancel",
                true,
                "close the dialog without writing anything",
            )
            .clicked()
            {
                close = true;
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ready = !wizard.name.trim().is_empty();
                if wizard.step == WizardStep::Review {
                    if widgets::button(
                        ui,
                        ButtonKind::Primary,
                        Some(Icon::Plus),
                        "Create faction",
                        ready,
                        if ready {
                            "write the kit to the ids the review lists (one Undo step)"
                        } else {
                            "type a name on the Identity step first"
                        },
                    )
                    .clicked()
                    {
                        request = Some(CreateRequest {
                            template: wizard
                                .source
                                .map_or(FactionTemplate::Blank, FactionTemplate::Copy),
                            name: wizard.name.trim().to_string(),
                            look: wizard.look,
                            kit: wizard.kit,
                        });
                        close = true;
                    }
                } else if widgets::button(
                    ui,
                    ButtonKind::Primary,
                    Some(Icon::ChevronRight),
                    "Next",
                    true,
                    "go on to the next step",
                )
                .clicked()
                {
                    if let Some(next) = wizard.step.next() {
                        wizard.step = next;
                    }
                }
                if let Some(back) = wizard.step.back() {
                    // The icon font has no left chevron.
                    if widgets::button(
                        ui,
                        ButtonKind::Ghost,
                        None,
                        "‹  Back",
                        true,
                        "go back one step",
                    )
                    .clicked()
                    {
                        wizard.step = back;
                    }
                }
            });
        });
    });
    // Esc (and a click on the backdrop) closes without writing anything.
    if close || modal.should_close() {
        view.wizard = None;
    }
    request
}

/// Step 1: what the faction starts from (the mockup's cards).
fn template_step(ui: &mut egui::Ui, races: &[RaceRow], wizard: &mut Wizard) {
    let theme = style::theme(ui.ctx());
    ui.label(
        egui::RichText::new(
            "Pick what the new faction starts as. Everything is copied to free ids and renamed; \
             you can change any of it afterwards in this editor.",
        )
        .small()
        .color(theme.mute),
    );
    ui.add_space(style::SPACE_2);
    let shipped: Vec<&RaceRow> = races
        .iter()
        .filter(|row| row.group == Group::Shipped && row.buildings > 0)
        .collect();
    let mods: Vec<&RaceRow> = races
        .iter()
        .filter(|row| row.group == Group::Mod && row.buildings > 0)
        .collect();
    egui::Grid::new("faction_wizard_templates")
        .num_columns(2)
        .spacing([style::SPACE_2, style::SPACE_2])
        .show(ui, |ui| {
            // A mod faction's copy keeps its own art rows (the wizard copies the Lua art).
            let cards = shipped
                .iter()
                .map(|row| {
                    let detail = format!("{} buildings, {} units", row.buildings, row.units);
                    (*row, detail)
                })
                .chain(
                    mods.first()
                        .map(|row| (*row, "a mod faction: copies its art rows too".to_string())),
                );
            for (index, (row, detail)) in cards.enumerate() {
                template_card(
                    ui,
                    wizard,
                    Some(row.race),
                    &row.name,
                    &detail,
                    row.race,
                    TEMPLATE_CARD,
                );
                if index % 2 == 1 {
                    ui.end_row();
                }
            }
        });
    ui.add_space(style::SPACE_2);
    // The blank kit is the other kind of start: it takes both columns under the races.
    template_card(
        ui,
        wizard,
        None,
        "Blank faction",
        "HQ + worker + 3 buildings, nothing else",
        0,
        2.0 * TEMPLATE_CARD + style::SPACE_2,
    );
    if wizard.source.is_some() {
        ui.add_space(style::SPACE_1);
        ui.horizontal(|ui| {
            ui.label("Copy");
            let label = races
                .iter()
                .find(|row| Some(row.race) == wizard.source)
                .map_or_else(
                    || format!("race {}", wizard.source.unwrap_or(0)),
                    |row| row.name.clone(),
                );
            widgets::combo(
                ui,
                "faction_wizard_source",
                &label,
                ComboWidth::Fixed(280.0),
                |ui| {
                    for row in races.iter().filter(|row| row.buildings > 0) {
                        ui.selectable_value(
                            &mut wizard.source,
                            Some(row.race),
                            format!(
                                "{} — race {}, {} building{}",
                                row.name,
                                row.race,
                                row.buildings,
                                crate::ui::widgets::plural_suffix(row.buildings)
                            ),
                        );
                    }
                },
            );
        });
    }
}

/// One template card: the mark in its own column, then the name and one line of what it brings.
/// Neither is painted over the other: the words start after the mark and end in an ellipsis at
/// the card's edge.
fn template_card(
    ui: &mut egui::Ui,
    wizard: &mut Wizard,
    source: Option<u8>,
    name: &str,
    detail: &str,
    mark_race: u8,
    width: f32,
) {
    let theme = style::theme(ui.ctx());
    let selected = wizard.source == source;
    let look = if mark_race == 0 {
        super::look::Look {
            colour: [0x69, 0x71, 0x84],
            crest: super::look::Crest::Flag,
        }
    } else {
        super::look::default_look(mark_race)
    };
    let (rect, response) =
        ui.allocate_exact_size(egui::vec2(width, TEMPLATE_HEIGHT), egui::Sense::click());
    let round = egui::CornerRadius::same(style::RADIUS);
    ui.painter().rect_filled(
        rect,
        round,
        if selected {
            theme.accent_bg
        } else if response.hovered() {
            theme.bg3
        } else {
            theme.bg2
        },
    );
    ui.painter().rect_stroke(
        rect,
        round,
        egui::Stroke::new(
            if selected { 1.5 } else { 1.0 },
            if selected {
                theme.accent
            } else {
                theme.line_strong
            },
        ),
        egui::StrokeKind::Inside,
    );
    let mark = egui::Rect::from_min_size(
        rect.min + egui::vec2(style::SPACE_2, (TEMPLATE_HEIGHT - 26.0) * 0.5),
        egui::vec2(26.0, 26.0),
    );
    ui.painter().rect_filled(
        mark,
        5.0,
        egui::Color32::from_rgb(look.colour[0], look.colour[1], look.colour[2]),
    );
    ui.painter().text(
        mark.center(),
        egui::Align2::CENTER_CENTER,
        look.crest.icon().glyph(),
        egui::FontId::proportional(14.0),
        theme.on_accent,
    );
    let mut words = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(egui::Rect::from_min_max(
                egui::pos2(mark.right() + style::SPACE_2, rect.top() + 5.0),
                egui::pos2(rect.right() - style::SPACE_2, rect.bottom() - 3.0),
            ))
            .layout(egui::Layout::top_down(egui::Align::Min)),
    );
    words.spacing_mut().item_spacing.y = 0.0;
    words.add(
        egui::Label::new(egui::RichText::new(name).color(if selected {
            theme.accent
        } else {
            theme.text
        }))
        .selectable(false)
        .truncate(),
    );
    words.add(
        egui::Label::new(egui::RichText::new(detail).small().color(theme.dim))
            .selectable(false)
            .truncate(),
    );
    if response.on_hover_text(detail).clicked() {
        wizard.source = source;
    }
}

/// Step 2: the name and the identity (colour and crest; EDT-03's file).
fn identity_step(ui: &mut egui::Ui, wizard: &mut Wizard) {
    let theme = style::theme(ui.ctx());
    ui.horizontal(|ui| {
        ui.label("Name");
        ui.add(
            crate::ui::widgets::line_edit(&mut wizard.name)
                .desired_width(300.0)
                .hint_text("the new faction's name"),
        );
        let complete = !wizard.name.trim().is_empty();
        badge(
            ui,
            if complete {
                BadgeTone::Ok
            } else {
                BadgeTone::Error
            },
            if complete {
                "named"
            } else {
                "a name is required"
            },
        );
    });
    ui.add_space(style::SPACE_2);
    ui.label(
        egui::RichText::new("Colour and crest")
            .strong()
            .color(theme.text),
    );
    ui.label(
        egui::RichText::new(
            "The mark the faction shows in this editor. The game has no setting for a \
             faction's colour or crest, so they are saved with your project only.",
        )
        .small()
        .color(theme.mute),
    );
    ui.add_space(style::SPACE_1);
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(egui::vec2(44.0, 44.0), egui::Sense::hover());
        ui.painter().rect_filled(
            rect,
            6.0,
            egui::Color32::from_rgb(
                wizard.look.colour[0],
                wizard.look.colour[1],
                wizard.look.colour[2],
            ),
        );
        ui.painter().text(
            rect.center(),
            egui::Align2::CENTER_CENTER,
            wizard.look.crest.icon().glyph(),
            egui::FontId::proportional(22.0),
            theme.on_accent,
        );
        ui.add_space(style::SPACE_2);
        ui.vertical(|ui| {
            ui.horizontal_wrapped(|ui| {
                for (_, colour) in super::look::PALETTE {
                    let selected = wizard.look.colour == colour;
                    let response = widgets::swatch(
                        ui,
                        egui::vec2(20.0, 20.0),
                        egui::Color32::from_rgb(colour[0], colour[1], colour[2]),
                        Some(selected),
                        &super::look::hex(colour),
                    );
                    if response.clicked() {
                        wizard.look.colour = colour;
                    }
                }
            });
            ui.horizontal_wrapped(|ui| {
                for crest in super::look::Crest::ALL {
                    let selected = wizard.look.crest == crest;
                    let response = ui
                        .add(
                            egui::Button::new(
                                egui::RichText::new(crest.icon().glyph())
                                    .size(15.0)
                                    .color(if selected { theme.on_accent } else { theme.dim }),
                            )
                            .fill(if selected { theme.accent } else { theme.bg3 })
                            .min_size(egui::vec2(24.0, 24.0)),
                        )
                        .on_hover_text(crest.label());
                    if response.clicked() {
                        wizard.look.crest = crest;
                    }
                }
            });
        });
    });
}

/// Step 3: what the copy takes along. A blank kit is always the minimal one.
fn kit_step(ui: &mut egui::Ui, wizard: &mut Wizard) {
    let theme = style::theme(ui.ctx());
    if wizard.source.is_none() {
        ui.label(
            egui::RichText::new(
                "A blank faction is the smallest kit: a small headquarters, one worker rune with \
                 its creature and three starter buildings (the first three of the source \
                 faction that need no other building), all as new copies. Nothing else is \
                 copied.",
            )
            .small()
            .color(theme.mute),
        );
        return;
    }
    ui.label(
        egui::RichText::new(
            "What the copy takes from the source race. The identity, the buildings with their \
             costs and prerequisites, the worker rune, the monument, the headquarters and the \
             names are always part of it.",
        )
        .small()
        .color(theme.mute),
    );
    ui.add_space(style::SPACE_2);
    ui.horizontal(|ui| {
        widgets::checkbox(
            ui,
            true,
            &mut wizard.kit.units,
            "Army units and their creatures",
        );
        widgets::checkbox(ui, true, &mut wizard.kit.research, "Research");
        widgets::checkbox(ui, true, &mut wizard.kit.relations, "Relations");
    });
    ui.add_space(style::SPACE_1);
    ui.label(
        egui::RichText::new(
            "Without relations the new faction is neutral to every other one (its attitude \
             to itself stays the source's). Without units the monument has nothing to train; \
             without research the copied buildings offer no upgrades.",
        )
        .small()
        .color(theme.mute),
    );
}

/// Step 4: the ids the creation will write, from the real creation path on a preview document.
fn review_step(ui: &mut egui::Ui, doc: &TableDoc, revision: u64, wizard: &mut Wizard) {
    let theme = style::theme(ui.ctx());
    let plan = wizard.preview(doc, revision, None);
    match plan {
        Err(error) => {
            ui.colored_label(theme.error, error.as_str());
        }
        Ok(plan) => {
            ui.label(
                egui::RichText::new("These are the ids the new faction will get (old → new):")
                    .small()
                    .color(theme.mute),
            );
            ui.add_space(style::SPACE_1);
            let report = &plan.report;
            egui::Grid::new("faction_wizard_review")
                .num_columns(2)
                .spacing([12.0, 4.0])
                .show(ui, |ui| {
                    let rows = [
                        ("Race", format!("{}", report.race)),
                        ("Diplomacy faction", format!("{}", report.faction)),
                        (
                            "Buildings",
                            formats(
                                report
                                    .buildings
                                    .iter()
                                    .map(|(old, new)| format!("{old}→{new}")),
                            ),
                        ),
                        (
                            "Units",
                            formats(report.units.iter().map(|(old, new)| format!("{old}→{new}"))),
                        ),
                        (
                            "Creatures",
                            formats(
                                report
                                    .creatures
                                    .iter()
                                    .map(|(old, new)| format!("{old}→{new}")),
                            ),
                        ),
                        (
                            "Worker rune",
                            formats(report.items.iter().map(|(old, new)| format!("{old}→{new}"))),
                        ),
                        (
                            "Texts",
                            formats(report.texts.iter().map(|(old, new)| format!("{old}→{new}"))),
                        ),
                        ("Relation cells", format!("{}", report.relation_cells)),
                        (
                            "Checklist",
                            format!(
                                "{} / {} pass",
                                plan.checklist.passed,
                                plan.checklist.items.len()
                            ),
                        ),
                    ];
                    for (label, value) in rows {
                        ui.label(egui::RichText::new(label).color(theme.dim));
                        // A long id list takes a second line instead of leaving the dialog.
                        ui.vertical(|ui| {
                            ui.set_max_width(REVIEW_VALUE_WIDTH);
                            ui.add(
                                egui::Label::new(
                                    egui::RichText::new(value).monospace().color(theme.text),
                                )
                                .wrap(),
                            );
                        });
                        ui.end_row();
                    }
                });
            if !report.warnings.is_empty() {
                ui.add_space(style::SPACE_1);
                for warning in &report.warnings {
                    ui.label(egui::RichText::new(warning).small().color(theme.warn));
                }
            }
        }
    }
}

/// A list of id pairs, shortened when a full copy would not fit the dialog.
fn formats(pairs: impl Iterator<Item = String>) -> String {
    let all: Vec<String> = pairs.collect();
    if all.is_empty() {
        return "none".to_string();
    }
    if all.len() > 6 {
        let shown: Vec<&str> = all.iter().take(6).map(String::as_str).collect();
        format!("{}, … ({} in all)", shown.join(", "), all.len())
    } else {
        all.join(", ")
    }
}

/// A building's name, or its id when the row is missing.
fn building_name(doc: &TableDoc, id: u8) -> String {
    if id == 0 {
        return "none".to_string();
    }
    let name = doc.display_name(super::model::BUILDINGS, i64::from(id));
    if name.trim().is_empty() {
        format!("#{id}")
    } else {
        format!("#{id} {name}")
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use std::path::PathBuf;

    fn install() -> Option<PathBuf> {
        std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)
    }

    fn document() -> Option<TableDoc> {
        let install = install()?;
        TableDoc::load_install(&install).ok()
    }

    #[test]
    fn the_tabs_are_named_and_reachable_by_their_step_words() {
        let labels: Vec<&str> = Tab::ALL.iter().map(|tab| tab.label()).collect();
        assert_eq!(
            labels,
            [
                "Overview",
                "Roster",
                "Buildings & tech",
                "Economy",
                "Relations",
                "Look & names",
                "AI & start"
            ]
        );
        for tab in Tab::ALL {
            assert_eq!(Tab::from_id(tab.id()), Some(tab), "{}", tab.id());
            assert_eq!(Tab::from_id(tab.label()), Some(tab));
            assert!(!tab.hint().is_empty());
            assert!(Icon::ALL.contains(&tab.icon()));
        }
        assert_eq!(Tab::from_id("nope"), None);
    }

    /// EDT-03 (round 25): the names and icons checks have a tab of their own now, so their Fix
    /// goes there instead of opening a raw Game data row.
    #[test]
    fn the_names_and_icons_rules_open_the_look_tab() {
        assert_eq!(
            Tab::of_rule(FactionTab::LookAndNames),
            Some(Tab::LookAndNames)
        );
        assert_eq!(Tab::of_rule(FactionTab::Economy), Some(Tab::Economy));
        assert_eq!(Tab::from_id("look"), Some(Tab::LookAndNames));
        assert_eq!(Tab::from_id("Look & names"), Some(Tab::LookAndNames));
    }

    #[test]
    fn the_race_groups_follow_the_rows_not_the_names() {
        let Some(doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let rows = collect_races(&doc);
        assert_eq!(rows.len(), doc.keys(RACES).len());
        let human = rows.iter().find(|row| row.race == 1).unwrap();
        assert_eq!(human.group, Group::Shipped);
        // Creature races have no headquarters and no 2037 row.
        let creature = rows.iter().find(|row| row.race >= 100);
        if let Some(creature) = creature {
            assert_eq!(creature.group, Group::Other);
        }
        assert!(rows.iter().any(|row| row.buildings > 0));
    }

    #[test]
    fn a_shipped_race_stays_shipped_when_the_project_extends_it() {
        let Some(mut doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        assert_eq!(group_of(&doc, 1), Group::Shipped);
        // The Economy tab's first edit writes the race's own 2037 row; the list keeps it under
        // Shipped, and a race id the game does not ship with a 2037 row is a mod faction.
        doc.add_row(super::super::model::RACE_EXTENSION, 1).unwrap();
        assert_eq!(group_of(&doc, 1), Group::Shipped);
        let free = (7..=255u8)
            .find(|race| !doc.row_exists(RACES, i64::from(*race)))
            .unwrap();
        doc.add_row(super::super::model::RACE_EXTENSION, i64::from(free))
            .unwrap();
        assert_eq!(group_of(&doc, free), Group::Mod);
    }

    #[test]
    fn the_first_race_is_a_playable_one() {
        let Some(doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let mut view = FactionView::default();
        ensure_race(&doc, &mut view, 0);
        let race = view.race.unwrap();
        assert_eq!(group_of(&doc, race), Group::Shipped);
    }

    #[test]
    fn the_entry_carries_the_model_and_a_live_checklist_and_follows_the_revision() {
        let Some(doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let mut view = FactionView {
            race: Some(1),
            ..FactionView::default()
        };
        let first = view.entry(&doc, 1).unwrap();
        assert_eq!(first.faction.race, 1);
        assert_eq!(first.checklist.items.len(), 12);
        assert!(Rc::ptr_eq(&first, &view.entry(&doc, 1).unwrap()));
        // The entry follows the document's own revision (the cache's one key), not the caller's
        // counter: an edit of the document evaluates again, whatever number the caller names.
        let mut doc = doc;
        doc.set_field(
            crate::faction::model::RACES,
            1,
            "StringID",
            serde_json::Value::from(2),
        )
        .expect("the name text moves");
        let next = view.entry(&doc, 1).unwrap();
        assert!(!Rc::ptr_eq(&first, &next));
    }

    #[test]
    fn a_step_picks_a_tab_a_race_and_a_building() {
        let mut view = FactionView::default();
        view.apply_step("tab=roster").unwrap();
        assert_eq!(view.tab, Tab::Roster);
        view.apply_step("race=2").unwrap();
        assert_eq!(view.race, Some(2));
        view.apply_step("select=3").unwrap();
        assert_eq!(view.pending_building, Some(3));
        assert_eq!(view.tab, Tab::Buildings);
        view.apply_step("search=elf").unwrap();
        assert_eq!(view.search, "elf");
        assert!(view.apply_step("wizard=1:Ashen Kin").is_ok());
        assert!(view.wizard.is_some());
        assert!(view.apply_step("tab=nonsense").is_err());
        assert!(view.apply_step("race=elf").is_err());
    }

    #[test]
    fn the_frame_draws_for_every_tab_with_a_loaded_document() {
        let Some(doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let mut doc = doc;
        for tab in Tab::ALL {
            let mut view = FactionView {
                race: Some(1),
                tab,
                ..FactionView::default()
            };
            let mut tech = TechState::default();
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(1400.0, 860.0),
                )),
                ..egui::RawInput::default()
            };
            let mut output = ctx.run_ui(input, |ui| {
                ui.set_width(1400.0);
                ui.set_height(860.0);
                let outcome = show(ui, &mut doc, &mut view, &mut tech, "", None, 1);
                assert!(outcome.open_row.is_none());
            });
            output.textures_delta.clear();
            assert!(!output.shapes.is_empty(), "{} draws", tab.label());
        }
    }

    /// look25b: at the editor's 1280 x 800 window the centre column (about 640 points) holds every
    /// tab. A painted box or text that starts in the column and ends past its right edge is a
    /// widget cut off by the checklist pane (or hidden under it). Shapes clipped by a narrower
    /// widget of their own (the graph canvas, a text field) cut themselves.
    #[test]
    fn no_tab_draws_past_the_centre_panes_edge() {
        let Some(mut doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let screen = egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 600.0));
        let centre = pane_rects(screen)[1];
        let mut offenders = Vec::new();
        // The human race has the kit; race 6 has the longest shipped name.
        for race in [1u8, 6] {
            for tab in Tab::ALL {
                let mut view = FactionView {
                    race: Some(race),
                    tab,
                    ..FactionView::default()
                };
                view.notice = Some((false, "a long confirmation of the last edit ".repeat(5)));
                let mut tech = TechState::default();
                let mut worst: Option<(f32, String)> = None;
                for pass in 0..3 {
                    let input = egui::RawInput {
                        screen_rect: Some(screen),
                        ..egui::RawInput::default()
                    };
                    let mut output = ctx.run_ui(input, |ui| {
                        let mut root = ui.new_child(egui::UiBuilder::new().max_rect(screen));
                        show(&mut root, &mut doc, &mut view, &mut tech, "", None, 1);
                    });
                    output.textures_delta.clear();
                    if pass < 2 {
                        continue;
                    }
                    for clipped in &output.shapes {
                        let (bounds, what) = match &clipped.shape {
                            egui::Shape::Text(text) => (
                                egui::Rect::from_min_size(text.pos, text.galley.size()),
                                format!("text {:?}", text.galley.text()),
                            ),
                            egui::Shape::Rect(rect) => (rect.rect, format!("box {:?}", rect.rect)),
                            _ => continue,
                        };
                        let starts_inside = bounds.left() >= centre.left() - 0.5
                            && bounds.left() < centre.right()
                            && bounds.top() < screen.bottom();
                        let clips_itself = clipped.clip_rect.right() < centre.right() - 1.0;
                        let over = bounds.right() - centre.right();
                        let worse = worst.as_ref().is_none_or(|(most, _)| over > *most);
                        if starts_inside && !clips_itself && over > 1.0 && worse {
                            worst = Some((over, what));
                        }
                    }
                }
                if let Some((over, what)) = worst {
                    offenders.push(format!(
                        "race {race} {}: {over:.0} past: {what}",
                        tab.label()
                    ));
                }
            }
        }
        assert!(offenders.is_empty(), "{}", offenders.join("\n"));
    }

    #[test]
    fn the_step_words_name_a_template_and_a_faction() {
        let blank = parse_create("blank").unwrap();
        assert_eq!(blank.template, FactionTemplate::Blank);
        assert_eq!(blank.name, "New faction");
        let copy = parse_create("1:Ashen Kin").unwrap();
        assert_eq!(copy.template, FactionTemplate::Copy(1));
        assert_eq!(copy.name, "Ashen Kin");
        let unnamed = parse_create("2").unwrap();
        assert_eq!(unnamed.name, "Race 2 (copy)");
        assert!(parse_create("elf").is_err());
    }

    #[test]
    fn a_copied_building_keeps_its_source_name() {
        let Some(mut doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let source = Faction::load(&doc, 1).unwrap();
        let created = crate::faction::wizard::create_faction(
            &mut doc,
            crate::faction::CreateFaction::new(
                FactionTemplate::Copy(1),
                "Name Probe".to_string(),
                None,
            ),
        )
        .unwrap();
        let copy = crate::faction::Faction::load(&doc, created.faction.race).unwrap();
        let hq = copy.headquarters.unwrap();
        for id in [hq.0, hq.1, hq.2] {
            let name = doc.display_name(super::super::model::BUILDINGS, i64::from(id));
            assert!(
                name.to_lowercase().contains("headquarters"),
                "copied building {id} lost its source name: {name:?}"
            );
            assert!(name.contains("(copy)"), "the copy is marked: {name:?}");
        }
        assert_eq!(source.buildings.len(), copy.buildings.len());
        // The race's own name is the one the author typed, not a suffixed copy.
        assert_eq!(copy.name, "Name Probe");
        // The creation is one named Faction step in the project History (UX-06).
        let steps = doc.take_steps();
        assert_eq!(steps.len(), 1, "the whole copy is one step");
        assert_eq!(steps[0].owner(), crate::ui::history::Owner::Faction);
        assert!(
            steps[0].name().starts_with("new faction Name Probe"),
            "{}",
            steps[0].name()
        );
    }

    #[test]
    fn a_blank_faction_has_exactly_the_name_the_author_typed() {
        let Some(mut doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let created = crate::faction::wizard::create_faction(
            &mut doc,
            crate::faction::CreateFaction::new(
                FactionTemplate::Blank,
                "Blank Probe".to_string(),
                None,
            ),
        )
        .unwrap();
        let blank = crate::faction::Faction::load(&doc, created.faction.race).unwrap();
        assert_eq!(blank.name, "Blank Probe");
    }

    #[test]
    fn a_fix_opens_the_row_it_cannot_edit_here() {
        let mut view = FactionView::default();
        let mut tech = TechState::default();
        let jump = JumpTarget::row(FactionTab::Roster, super::super::model::UNITS, 117);
        select_jump(&mut view, &mut tech, &jump);
        assert_eq!(view.roster.selected, Some(117));
        let jump = JumpTarget::row(
            FactionTab::BuildingsAndTech,
            super::super::model::BUILDINGS,
            4,
        );
        select_jump(&mut view, &mut tech, &jump);
        assert_eq!(tech.selected, Some(4));
    }
}
