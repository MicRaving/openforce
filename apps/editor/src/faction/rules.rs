// SPDX-License-Identifier: GPL-3.0-or-later
//! Pluggable faction completeness rules (UX-10).
//!
//! The checklist is data, not a match in the panel. A rule owns its stable id, message, severity
//! and jump target; [`RuleSet`] can be extended by the later AI lane without changing the wizard or
//! the UI adapter. The default twelve checks are the mockup's checklist.

use crate::dbedit::model::TableDoc;
use crate::faction::model::{
    Faction, BUILDINGS, CREATURES, DESCRIPTIONS, GOODS, ITEMS, ITEM_UI, OBJECTS, RACES,
    RACE_EXTENSION, RELATIONS, TEXT, UNITS, UPGRADES,
};
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;

/// How much a failed checklist item blocks work.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

/// A destination in the future faction editor. The current panel maps its optional row to the
/// existing table jumper; UX-11 maps the tab directly.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FactionTab {
    Overview,
    Roster,
    BuildingsAndTech,
    Economy,
    Relations,
    LookAndNames,
    AiAndStart,
}

/// Where a checklist item's Fix button goes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct JumpTarget {
    pub tab: FactionTab,
    pub row: Option<(u16, i64)>,
}

impl JumpTarget {
    pub fn tab(tab: FactionTab) -> Self {
        Self { tab, row: None }
    }

    pub fn row(tab: FactionTab, chunk: u16, key: i64) -> Self {
        Self {
            tab,
            row: Some((chunk, key)),
        }
    }
}

/// One evaluated rule.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ChecklistItem {
    pub id: &'static str,
    pub passed: bool,
    pub message: String,
    pub severity: Severity,
    pub jump: JumpTarget,
}

impl ChecklistItem {
    pub fn is_ok(&self) -> bool {
        self.passed || self.severity == Severity::Info
    }
}

/// One pluggable completeness rule.
pub trait CompletenessRule {
    fn id(&self) -> &'static str;
    fn check(&self, faction: &Faction, doc: &TableDoc) -> ChecklistItem;
}

/// An ordered registry. Later AI checks append here; they do not special-case the wizard.
#[derive(Default)]
pub struct RuleSet {
    rules: Vec<Box<dyn CompletenessRule>>,
}

impl RuleSet {
    /// The twelve UX-10 checks, in mockup order.
    pub fn default_rules() -> Self {
        Self {
            rules: vec![
                Box::new(IdentityRule),
                Box::new(HeadquartersRule),
                Box::new(WorkerRule),
                Box::new(MonumentRule),
                Box::new(BuildingCostsRule),
                Box::new(ReachabilityRule),
                Box::new(ArmyRule),
                Box::new(StartRule),
                Box::new(NamesRule),
                Box::new(IconsRule),
                Box::new(AiRule),
                Box::new(RelationsRule),
            ],
        }
    }

    /// Append a rule from a later lane (for example an AI-profile check).
    #[allow(dead_code)]
    pub fn push(&mut self, rule: Box<dyn CompletenessRule>) {
        self.rules.push(rule);
    }

    pub fn evaluate(&self, faction: &Faction, doc: &TableDoc) -> Checklist {
        let items: Vec<ChecklistItem> = self
            .rules
            .iter()
            .map(|rule| rule.check(faction, doc))
            .collect();
        let passed = items.iter().filter(|item| item.passed).count();
        let errors = items
            .iter()
            .filter(|item| !item.passed && item.severity == Severity::Error)
            .count();
        let warnings = items
            .iter()
            .filter(|item| !item.passed && item.severity == Severity::Warning)
            .count();
        Checklist {
            items,
            passed,
            errors,
            warnings,
        }
    }
}

/// The checklist shown in the panel and later fed to the Problems dock.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Checklist {
    pub items: Vec<ChecklistItem>,
    pub passed: usize,
    pub errors: usize,
    pub warnings: usize,
}

impl Checklist {
    #[allow(dead_code)]
    pub fn is_complete(&self) -> bool {
        self.items.iter().all(ChecklistItem::is_ok)
    }

    #[allow(dead_code)]
    pub fn failures(&self) -> impl Iterator<Item = &ChecklistItem> {
        self.items.iter().filter(|item| !item.passed)
    }
}

fn item(
    id: &'static str,
    passed: bool,
    message: impl Into<String>,
    severity: Severity,
    jump: JumpTarget,
) -> ChecklistItem {
    ChecklistItem {
        id,
        passed,
        message: message.into(),
        severity,
        jump,
    }
}

struct IdentityRule;
impl CompletenessRule for IdentityRule {
    fn id(&self) -> &'static str {
        "faction.identity"
    }
    fn check(&self, f: &Faction, doc: &TableDoc) -> ChecklistItem {
        let passed = doc.row_exists(RACES, i64::from(f.race))
            && f.faction != 0
            && f.name_text != 0
            && !f.name.trim().is_empty();
        item(
            self.id(),
            passed,
            if passed {
                format!(
                    "The faction's race row names a diplomacy faction (race {})",
                    f.race
                )
            } else {
                "The faction's race row needs a name and a diplomacy faction".to_string()
            },
            Severity::Error,
            JumpTarget::row(FactionTab::Overview, RACES, i64::from(f.race)),
        )
    }
}

struct HeadquartersRule;
impl CompletenessRule for HeadquartersRule {
    fn id(&self) -> &'static str {
        "faction.headquarters"
    }
    fn check(&self, f: &Faction, _doc: &TableDoc) -> ChecklistItem {
        let passed = f.headquarters.is_some_and(|(small, medium, large)| {
            [small, medium, large].into_iter().all(|id| {
                id != 0
                    && f.buildings
                        .iter()
                        .any(|building| building.id == u16::from(id))
            })
        });
        item(
            self.id(),
            passed,
            if passed {
                "Headquarters (small / medium / large)".to_string()
            } else {
                "Headquarters need small, medium and large buildings of this race".to_string()
            },
            Severity::Error,
            JumpTarget::row(FactionTab::Economy, RACE_EXTENSION, i64::from(f.race)),
        )
    }
}

struct WorkerRule;
impl CompletenessRule for WorkerRule {
    fn id(&self) -> &'static str {
        "faction.worker"
    }
    fn check(&self, f: &Faction, doc: &TableDoc) -> ChecklistItem {
        let passed = !f.worker_runes.is_empty()
            && f.worker_runes.iter().all(|rune| {
                rune.creature != 0
                    && (f.units.iter().any(|unit| unit.creature == rune.creature)
                        || creature_race(doc, rune.creature) == Some(f.race))
            });
        item(
            self.id(),
            passed,
            if passed {
                format!(
                    "Worker creature + {} rune{}",
                    f.worker_runes.len(),
                    crate::ui::widgets::plural_suffix(f.worker_runes.len())
                )
            } else {
                "Worker needs a rune whose creature belongs to this race".to_string()
            },
            Severity::Error,
            JumpTarget::row(
                FactionTab::Economy,
                ITEMS,
                i64::from(f.worker_runes.first().map_or(0, |rune| rune.item)),
            ),
        )
    }
}

struct MonumentRule;
impl CompletenessRule for MonumentRule {
    fn id(&self) -> &'static str {
        "faction.monument"
    }
    fn check(&self, f: &Faction, doc: &TableDoc) -> ChecklistItem {
        let kind = f.monument.as_ref().map(|monument| monument.kind);
        let legacy = kind
            .is_some_and(|kind| sf_game::rts::objects::LEGACY_MOD_MONUMENT_KINDS.contains(&kind));
        let passed = kind.is_some_and(|kind| {
            sf_game::rts::objects::special_kind(kind)
                && kind != 0x301
                && kind != 0x309
                && !sf_game::rts::objects::LEGACY_MOD_MONUMENT_KINDS.contains(&kind)
                && doc.row_exists(OBJECTS, i64::from(kind))
        });
        let message = match (kind, legacy) {
            (Some(kind), true) => format!(
                "The monument's object kind 0x{kind:03X} is a row of the shipped object library \
                 (FACTION-01-6): every such object on every map draws as this monument. The \
                 repair in the Problems dock moves it to a free mod kind and moves the \
                 monuments the mod's own maps place with it, as one operation."
            ),
            (Some(_), false) if passed => "Monument object".to_string(),
            _ => "Monument needs its own special object kind and object row".to_string(),
        };
        item(
            self.id(),
            passed,
            message,
            Severity::Error,
            JumpTarget::row(FactionTab::Economy, RACE_EXTENSION, i64::from(f.race)),
        )
    }
}

struct BuildingCostsRule;
impl CompletenessRule for BuildingCostsRule {
    fn id(&self) -> &'static str {
        "faction.building-costs"
    }
    fn check(&self, f: &Faction, doc: &TableDoc) -> ChecklistItem {
        let passed = !f.buildings.is_empty()
            && f.buildings.iter().all(|building| {
                !building.costs.is_empty()
                    && building
                        .costs
                        .iter()
                        .all(|cost| cost.amount > 0 && doc.row_exists(GOODS, i64::from(cost.good)))
            });
        item(
            self.id(),
            passed,
            if passed {
                format!("Buildings with costs ({})", f.buildings.len())
            } else {
                "Every building needs a positive cost in a known goods row".to_string()
            },
            Severity::Error,
            JumpTarget::row(
                FactionTab::BuildingsAndTech,
                crate::faction::model::BUILDINGS,
                i64::from(f.buildings.first().map_or(0, |building| building.id)),
            ),
        )
    }
}

struct ReachabilityRule;
impl CompletenessRule for ReachabilityRule {
    fn id(&self) -> &'static str {
        "faction.reachable"
    }
    fn check(&self, f: &Faction, doc: &TableDoc) -> ChecklistItem {
        // The one analysis of the tree: the tech graph's loop / missing-prerequisite /
        // unreachable check (UX-12). The graph lights the same buildings in the canvas.
        let graph = crate::faction::tech::TechGraph::from_faction(f, doc);
        let passed = !f.buildings.is_empty() && graph.is_loop_free();
        let jump = graph
            .first_failing()
            .or_else(|| f.buildings.first().map(|building| building.id))
            .unwrap_or(0);
        item(
            self.id(),
            passed,
            if passed {
                "Every building is reachable from headquarters or a start root".to_string()
            } else {
                graph.summary()
            },
            Severity::Warning,
            JumpTarget::row(
                FactionTab::BuildingsAndTech,
                crate::faction::model::BUILDINGS,
                i64::from(jump),
            ),
        )
    }
}

struct ArmyRule;
impl CompletenessRule for ArmyRule {
    fn id(&self) -> &'static str {
        "faction.army"
    }
    fn check(&self, f: &Faction, doc: &TableDoc) -> ChecklistItem {
        let roster = f.roster_units();
        let passed = !roster.is_empty()
            && roster.iter().all(|unit| {
                !unit.costs.is_empty()
                    && unit
                        .costs
                        .iter()
                        .all(|cost| cost.amount > 0 && doc.row_exists(GOODS, i64::from(cost.good)))
                    && unit
                        .requires
                        .iter()
                        .all(|id| f.buildings.iter().any(|building| building.id == *id))
            });
        item(
            self.id(),
            passed,
            if passed {
                format!(
                    "Army units with production costs; the buildings they require are this race's ({})",
                    roster.len()
                )
            } else {
                "Army units need production costs, and may only require buildings of this race"
                    .to_string()
            },
            Severity::Error,
            JumpTarget::row(
                FactionTab::Roster,
                crate::faction::model::UNITS,
                i64::from(roster.first().map_or(0, |unit| unit.id)),
            ),
        )
    }
}

struct StartRule;
impl CompletenessRule for StartRule {
    fn id(&self) -> &'static str {
        "faction.start"
    }
    fn check(&self, f: &Faction, _doc: &TableDoc) -> ChecklistItem {
        let wanted: BTreeSet<u8> = f
            .headquarters
            .map(|(small, medium, large)| {
                [small, medium, large]
                    .into_iter()
                    .filter(|id| *id != 0)
                    .collect()
            })
            .unwrap_or_default();
        let have: BTreeSet<u8> = f.start.buildings.iter().copied().collect();
        let passed = !wanted.is_empty() && wanted == have && f.start.monument.is_some();
        item(
            self.id(),
            passed,
            if passed {
                "Start buildings for maps".to_string()
            } else {
                "Start template needs the race's headquarters and monument".to_string()
            },
            Severity::Warning,
            JumpTarget::tab(FactionTab::AiAndStart),
        )
    }
}

/// One text id the faction's names live in, with every role that reaches it (EDITOR-FACTION-9).
///
/// The Look & names tab and the `faction.names` rule read this one list, so the two cannot
/// disagree about which rows a faction's names are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct NamedText {
    pub id: u16,
    /// What reads the row, in the tab's order: "Faction name", "Building #30 name", …
    pub roles: Vec<String>,
}

/// Every text id a faction's names come from, grouped by id.
pub fn named_texts(f: &Faction, doc: &TableDoc) -> Vec<NamedText> {
    let mut ids: BTreeMap<u16, Vec<String>> = BTreeMap::new();
    let mut add = |id: u16, role: String| {
        if id != 0 {
            ids.entry(id).or_default().push(role);
        }
    };
    add(f.name_text, "Faction name".to_string());
    if let Some(monument) = &f.monument {
        if let Some(id) = int_field(
            doc,
            crate::faction::model::OBJECTS,
            i64::from(monument.kind),
            "StringID",
        ) {
            add(id, "Monument name".to_string());
        }
    }
    for building in &f.buildings {
        let name = building_name_role(building);
        if let Some(id) = int_field(
            doc,
            crate::faction::model::BUILDINGS,
            i64::from(building.id),
            "StringID",
        ) {
            add(id, format!("{name} name"));
        }
        if let Some(id) = int_field(
            doc,
            crate::faction::model::BUILDINGS,
            i64::from(building.id),
            "UIExtTTId",
        ) {
            for (text, what) in description_text_roles(doc, id) {
                add(text, format!("{name} {what}"));
            }
        }
    }
    for unit in &f.units {
        if let Some(id) = int_field(
            doc,
            crate::faction::model::UNITS,
            i64::from(unit.id),
            "StringID",
        ) {
            add(id, format!("Unit #{} name", unit.id));
        }
    }
    for rune in &f.worker_runes {
        if let Some(id) = int_field(doc, ITEMS, i64::from(rune.item), "StringID") {
            add(id, format!("Worker rune #{} name", rune.item));
        }
    }
    for plan in &f.plans {
        if let Some(id) = int_field(doc, ITEMS, i64::from(plan.item), "StringID") {
            add(id, format!("Plan #{} name", plan.item));
        }
    }
    for upgrade in f
        .buildings
        .iter()
        .flat_map(|building| building.upgrades.iter())
    {
        if let Some(id) = int_field(
            doc,
            crate::faction::model::UPGRADES,
            i64::from(*upgrade),
            "StringID",
        ) {
            add(id, format!("Upgrade #{upgrade} name"));
        }
        if let Some(id) = int_field(
            doc,
            crate::faction::model::UPGRADES,
            i64::from(*upgrade),
            "UIExtTTId",
        ) {
            for (text, what) in description_text_roles(doc, id) {
                add(text, format!("Upgrade #{upgrade} {what}"));
            }
        }
    }
    ids.into_iter()
        .map(|(id, roles)| NamedText { id, roles })
        .collect()
}

/// A building's word in a role name ("Building #30 Woodcutter's Hut").
pub fn building_name_role(building: &crate::faction::model::Building) -> String {
    let name = building.name.trim();
    if name.is_empty() {
        format!("Building #{}", building.id)
    } else {
        format!("Building #{} {name}", building.id)
    }
}

/// The text ids a 2059 description row set names, with what each one is.
fn description_text_roles(doc: &TableDoc, description: u16) -> Vec<(u16, &'static str)> {
    let mut out = Vec::new();
    for row in doc.child_rows(DESCRIPTIONS, i64::from(description)) {
        for (name, what) in [
            ("HeaderStringId", "header"),
            ("TextStringId", "description"),
        ] {
            if let Some(id) = row
                .fields
                .iter()
                .find(|field| field.name == name)
                .and_then(|field| field.value.as_i64())
                .and_then(|id| u16::try_from(id).ok())
                .filter(|id| *id != 0)
            {
                out.push((id, what));
            }
        }
    }
    out
}

struct NamesRule;
impl CompletenessRule for NamesRule {
    fn id(&self) -> &'static str {
        "faction.names"
    }
    fn check(&self, f: &Faction, doc: &TableDoc) -> ChecklistItem {
        let named = named_texts(f, doc);
        let ids: Vec<u16> = named.iter().map(|text| text.id).collect();
        let languages = doc.languages();
        let all_languages = !ids.is_empty()
            && ids.iter().all(|id| {
                let present: BTreeSet<u8> = doc
                    .text_languages(*id)
                    .into_iter()
                    .map(|(language, _)| language)
                    .collect();
                languages.iter().all(|language| present.contains(language))
            });
        let copies = leftover_copy_texts(f, doc);
        let passed = all_languages && copies.is_empty();
        let message = if let Some((first, words)) = copies.first() {
            format!(
                "{} name{}/description{} still say '(copy)' (first: #{} {})",
                copies.len(),
                crate::ui::widgets::plural_suffix(copies.len()),
                crate::ui::widgets::plural_suffix(copies.len()),
                first,
                words.trim()
            )
        } else if passed {
            "Names, descriptions and no '(copy)' (all languages)".to_string()
        } else {
            format!(
                "Names and descriptions need all {} language{}",
                languages.len(),
                crate::ui::widgets::plural_suffix(languages.len())
            )
        };
        let jump = copies
            .first()
            .map_or(i64::from(f.name_text), |(id, _)| i64::from(*id));
        item(
            self.id(),
            passed,
            message,
            Severity::Warning,
            JumpTarget::row(FactionTab::LookAndNames, TEXT, jump),
        )
    }
}

/// Whether a plan's icon mesh is a real picture rather than absent or the game's dummy quad
/// (`ui_oth_dummy` is the red-cross placeholder some unused shipped item rows point at).
pub fn plan_icon_resolvable(plan: &crate::faction::model::Plan) -> bool {
    plan.icon.as_deref().is_some_and(|mesh| {
        let mesh = mesh.trim();
        !mesh.is_empty() && !mesh.starts_with("ui_oth_")
    })
}

/// Every named text of the faction that still carries the wizard's `(copy)` suffix in any
/// language: `(text id, the words)`. The Look & names tab and `faction.names` read this.
pub fn leftover_copy_texts(f: &Faction, doc: &TableDoc) -> Vec<(u16, String)> {
    let mut out = Vec::new();
    for text in named_texts(f, doc) {
        if let Some((_, words)) = doc
            .text_languages(text.id)
            .into_iter()
            .find(|(_, words)| words.to_ascii_lowercase().contains("(copy)"))
        {
            out.push((text.id, words));
        }
    }
    out
}

struct IconsRule;
impl CompletenessRule for IconsRule {
    fn id(&self) -> &'static str {
        "faction.icons"
    }
    fn check(&self, f: &Faction, doc: &TableDoc) -> ChecklistItem {
        let bad: Vec<u16> = f
            .plans
            .iter()
            .filter(|plan| !plan_icon_resolvable(plan))
            .map(|plan| plan.item)
            .collect();
        let plan_icons = bad.is_empty();
        let portraits = f.roster_units().iter().all(|unit| {
            unit.equipment_rows > 0
                || int_field(
                    doc,
                    crate::faction::model::CREATURES,
                    i64::from(unit.creature),
                    "Head",
                )
                .is_some_and(|head| head != 0)
        });
        let passed = !f.plans.is_empty()
            && !f.worker_runes.is_empty()
            && !f.roster_units().is_empty()
            && plan_icons
            && portraits;
        let message = if !plan_icons {
            format!(
                "{} plan{} have no resolvable icon (first: plan #{})",
                bad.len(),
                crate::ui::widgets::plural_suffix(bad.len()),
                bad.first().copied().unwrap_or(0)
            )
        } else if passed {
            "Icons and portraits".to_string()
        } else {
            "Every plan needs a resolvable icon and every roster unit needs equipment or a head"
                .to_string()
        };
        item(
            self.id(),
            passed,
            message,
            Severity::Warning,
            JumpTarget::row(
                FactionTab::LookAndNames,
                ITEM_UI,
                i64::from(bad.first().copied().unwrap_or(0)),
            ),
        )
    }
}

struct AiRule;
impl CompletenessRule for AiRule {
    fn id(&self) -> &'static str {
        "faction.ai"
    }
    fn check(&self, f: &Faction, _doc: &TableDoc) -> ChecklistItem {
        // The profile is judged by the schema's bounds and against the race's own kit
        // (AI-02-40..42); a file the editor cannot read is said here too.
        let problem = match (&f.ai_error, &f.ai) {
            (Some(why), _) => Some(format!("AI profiles are not read: {why}")),
            (None, Some(profile)) => {
                let unknown = super::ai_view::unknown_names(f, profile);
                profile
                    .validate()
                    .err()
                    .map(|why| format!("AI profile: {why}"))
                    .or_else(|| {
                        (!unknown.is_empty()).then(|| {
                            format!(
                                "AI profile names what this kit has not: {}",
                                unknown.join(", ")
                            )
                        })
                    })
            }
            (None, None) => None,
        };
        let passed = problem.is_none();
        let message = problem.unwrap_or_else(|| match &f.ai {
            Some(profile) => format!(
                "AI profile: {} override{}",
                super::ai_view::override_count(profile),
                crate::ui::widgets::plural_suffix(super::ai_view::override_count(profile))
            ),
            None => "AI personality: Automatic (the difficulty and the race's data)".to_string(),
        });
        item(
            self.id(),
            passed,
            message,
            if passed {
                Severity::Info
            } else {
                Severity::Warning
            },
            JumpTarget::tab(FactionTab::AiAndStart),
        )
    }
}

struct RelationsRule;
impl CompletenessRule for RelationsRule {
    fn id(&self) -> &'static str {
        "faction.relations"
    }
    fn check(&self, f: &Faction, doc: &TableDoc) -> ChecklistItem {
        let passed = f.has_complete_relations(doc);
        item(
            self.id(),
            passed,
            if passed {
                "Relations to other factions".to_string()
            } else {
                "Relations need a directed cell to and from every faction".to_string()
            },
            Severity::Error,
            JumpTarget::row(FactionTab::Relations, RELATIONS, i64::from(f.faction)),
        )
    }
}

/// One race's evaluated facts: the model and its checklist for one document revision. The
/// completeness column and the Problems service read the same value (one evaluation).
pub struct FactsOfRace {
    pub faction: Faction,
    pub checklist: Checklist,
}

/// Which of a race's completeness checks the Problems list carries ([`Facts::problems`]). The
/// completeness column evaluates every rule for the race it shows, so when the two counts differ
/// this says why.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Coverage {
    /// The project changes the race's tables: every failing check is listed.
    All,
    /// The project only has an AI profile for the race: only the AI check is listed.
    AiOnly,
    /// The game's own race, untouched: nothing of it is listed.
    None,
}

impl Coverage {
    /// What the completeness column says under its counts, when they are not all listed.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Coverage::All => None,
            Coverage::AiOnly => Some(
                "Your project changes only this faction's AI profile, so the Problems list shows \
                 the AI check alone. The other checks judge the game's own tables.",
            ),
            Coverage::None => Some(
                "Your project changes nothing of this faction (it is the game's own), so these \
                 checks are not listed under Problems.",
            ),
        }
    }
}

/// The one place a race's model and checklist are evaluated for a document revision
/// (EDITOR-FACTION-4): the faction editor's completeness column and the Problems dock's faction
/// feed both read this, so a rule cannot pass in one and fail in the other, and no race is
/// evaluated twice for the same revision.
#[derive(Default)]
pub struct Facts {
    revision: Option<u64>,
    races: BTreeMap<u8, Rc<FactsOfRace>>,
    /// The project's AI section and why it cannot be read: what the AI rule judges.
    ai: sf_ai::AiProfileSet,
    ai_error: Option<String>,
}

impl Facts {
    /// Give the evaluations the project's AI section. A different section drops the cache, so
    /// the next read judges it.
    pub fn set_ai(&mut self, doc: &super::ai::AiDoc) {
        if self.ai == *doc.set() && self.ai_error.as_deref() == doc.error() {
            return;
        }
        self.ai = doc.set().clone();
        self.ai_error = doc.error().map(str::to_string);
        self.revision = None;
        self.races.clear();
    }

    /// The race's facts for this revision, evaluating once (the same `Rc` on a second read).
    ///
    /// The cache's key is the **document's own revision**, not the caller's counter: the panel's
    /// revision and the document's are two counters, and two of them can meet by number — a
    /// caller that cached facts under the panel's `2` would then serve them to the Problems feed
    /// at the document's `2`, stale (the monument repair's fold moves rows without a commit,
    /// FACTION-01-6). Every caller wants the facts of the document as it stands now.
    pub fn get(&mut self, doc: &TableDoc, race: u8, _revision: u64) -> Option<Rc<FactsOfRace>> {
        let revision = doc.revision();
        if self.revision != Some(revision) {
            self.revision = Some(revision);
            self.races.clear();
        }
        if let Some(cached) = self.races.get(&race) {
            return Some(Rc::clone(cached));
        }
        let mut faction = Faction::load(doc, race).ok()?;
        faction.ai = self.ai.races.get(&race).cloned();
        faction.ai_error = self.ai_error.clone();
        let checklist = RuleSet::default_rules().evaluate(&faction, doc);
        let facts = Rc::new(FactsOfRace { faction, checklist });
        self.races.insert(race, Rc::clone(&facts));
        Some(facts)
    }

    /// The race's facts when this revision already has them (the editor's dialog names).
    pub fn cached(&self, race: u8) -> Option<Rc<FactsOfRace>> {
        self.races.get(&race).map(Rc::clone)
    }

    /// What [`Facts::problems`] lists of `race`'s checklist.
    pub fn coverage(&self, doc: &TableDoc, race: u8) -> Coverage {
        if project_races(doc).contains(&race) {
            Coverage::All
        } else if self.ai.races.contains_key(&race) {
            Coverage::AiOnly
        } else {
            Coverage::None
        }
    }

    /// Every faction the document fields, as Problems-dock rows (UX-04): for each race with a
    /// kit, its checklist items that did not pass, read from the **same** evaluations the
    /// completeness column shows. An adapter only: [`RuleSet::default_rules`] stays the one
    /// definition of the completeness rules.
    ///
    /// A race without a kit (a creature race, a row the game never builds from) is not judged: it
    /// has no faction to be complete. Every row's jump opens the faction editor on its race.
    pub fn problems(&mut self, doc: &TableDoc, revision: u64) -> Vec<crate::ui::problems::Problem> {
        use crate::ui::problems::{Jump, Problem as Row, Source};

        let touched = project_races(doc);
        let mut out = Vec::new();
        // A section the editor cannot read is the project's own file, whatever race it names.
        if let Some(why) = &self.ai_error {
            out.push(Row::new(
                crate::ui::problems::Severity::Warning,
                Source::Faction,
                super::ai::FILE.to_string(),
                format!("AI profiles are not read: {why}"),
            ));
        }
        for kit in crate::dbedit::factions::factions(doc) {
            // A race only the AI section names is judged by the AI rule alone: its tables are
            // the game's own.
            let ai_only = !touched.contains(&kit.race);
            if ai_only && !self.ai.races.contains_key(&kit.race) {
                continue;
            }
            let Some(facts) = self.get(doc, kit.race, revision) else {
                continue;
            };
            for item in facts.checklist.failures() {
                if item.is_ok() || (ai_only && item.id != "faction.ai") {
                    // A note that reads as passed (the AI placeholder): nothing to fix.
                    continue;
                }
                let severity = match item.severity {
                    Severity::Error => crate::ui::problems::Severity::Error,
                    Severity::Warning => crate::ui::problems::Severity::Warning,
                    Severity::Info => crate::ui::problems::Severity::Info,
                };
                let row = Row::new(
                    severity,
                    Source::Faction,
                    format!("race {} {}", kit.race, kit.name),
                    item.message.as_str(),
                );
                // The legacy monument's row carries the repair (FACTION-01-6): the dock's Fix
                // moves the monument off the shipped library row.
                let row = if item.id == "faction.monument"
                    && super::repair::legacy_kind(doc, kit.race).is_some()
                {
                    row.fixed_by(crate::ui::problems::Fix::RepairMonument { race: kit.race })
                } else {
                    row
                };
                // UX-11: the faction editor is the one place a race's kit and its checklist are
                // shown, so every faction row goes there for its race.
                let row = row.going_to(Jump::Row {
                    chunk: RACES,
                    key: i64::from(kit.race),
                });
                out.push(row);
            }
        }
        out
    }
}

/// Every faction the document fields, as Problems-dock rows (UX-04), from a fresh evaluation.
/// [`Facts::problems`] is the editor's path (one evaluation shared by the panel); this one is a
/// test convenience for a caller that holds no cache.
#[cfg(test)]
pub fn problems(doc: &TableDoc) -> Vec<crate::ui::problems::Problem> {
    Facts::default().problems(doc, doc.revision())
}

/// The races this project's work touches: its identity row, a building, unit, creature, worker
/// rune or upgrade of the race, or the race-extension row (2037) that the one creation command
/// writes for every faction it makes.
///
/// The dock judges **these** races: a shipped race nobody changed is the game's own and its
/// checklist is the Factions panel's business, while a race the project fields (or edits) is the
/// mod's to finish.
fn project_races(doc: &TableDoc) -> BTreeSet<u8> {
    let mut out = BTreeSet::new();
    let edits = doc.doc_edits();
    for (chunk, key) in edits.rows.keys().chain(edits.row_sets.keys()).copied() {
        match chunk {
            RACES => {
                if let Ok(race) = u8::try_from(key) {
                    out.insert(race);
                }
            }
            BUILDINGS => {
                if let Some(race) = u8_field(doc, BUILDINGS, key, "RaceID") {
                    out.insert(race);
                }
            }
            UNITS => {
                if let Some(creature) = u16_field(doc, UNITS, key, "CreoID") {
                    if let Some(race) = u8_field(doc, CREATURES, i64::from(creature), "Race") {
                        out.insert(race);
                    }
                }
            }
            CREATURES => {
                if let Some(race) = u8_field(doc, CREATURES, key, "Race") {
                    out.insert(race);
                }
            }
            ITEMS => {
                if u8_field(doc, ITEMS, key, "ItemType1") == Some(2) {
                    if let Some(race) = u8_field(doc, ITEMS, key, "ItemType2")
                        .and_then(crate::dbedit::factions::race_of_rune)
                    {
                        out.insert(race);
                    }
                }
            }
            UPGRADES => {
                if let Some(building) = u16_field(doc, UPGRADES, key, "BuildingID") {
                    if let Some(race) = u8_field(doc, BUILDINGS, i64::from(building), "RaceID") {
                        out.insert(race);
                    }
                }
            }
            RACE_EXTENSION => {
                if let Ok(race) = u8::try_from(key) {
                    out.insert(race);
                }
            }
            _ => {}
        }
    }
    out
}

/// A row's unsigned byte field, when the row and the field are there.
fn u8_field(doc: &TableDoc, chunk: u16, key: i64, field: &str) -> Option<u8> {
    doc.value_of(chunk, key, field)
        .and_then(|value| value.as_i64())
        .and_then(|value| u8::try_from(value).ok())
}

/// A row's unsigned word field, when the row and the field are there.
fn u16_field(doc: &TableDoc, chunk: u16, key: i64, field: &str) -> Option<u16> {
    doc.value_of(chunk, key, field)
        .and_then(|value| value.as_i64())
        .and_then(|value| u16::try_from(value).ok())
}

fn creature_race(doc: &TableDoc, creature: u16) -> Option<u8> {
    doc.value_of(
        crate::faction::model::CREATURES,
        i64::from(creature),
        "Race",
    )
    .and_then(|value| value.as_i64())
    .and_then(|race| u8::try_from(race).ok())
}

pub(crate) fn int_field(doc: &TableDoc, chunk: u16, key: i64, field: &str) -> Option<u16> {
    doc.value_of(chunk, key, field)
        .and_then(|value| value.as_i64())
        .and_then(|value| u16::try_from(value).ok())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use std::path::Path;

    struct LaterAiRule;
    impl CompletenessRule for LaterAiRule {
        fn id(&self) -> &'static str {
            "faction.future-ai"
        }
        fn check(&self, _faction: &Faction, _doc: &TableDoc) -> ChecklistItem {
            item(
                self.id(),
                true,
                "future AI rule",
                Severity::Info,
                JumpTarget::tab(FactionTab::AiAndStart),
            )
        }
    }

    #[test]
    fn the_completeness_column_and_the_dock_read_one_evaluation() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let doc = TableDoc::load_install(Path::new(&install)).unwrap();
        let revision = doc.revision();
        let mut facts = Facts::default();
        let first = facts.get(&doc, 1, revision).expect("the human race");
        let again = facts.get(&doc, 1, revision).expect("the human race");
        assert!(
            Rc::ptr_eq(&first, &again),
            "one evaluation per race and revision"
        );
        assert_eq!(first.checklist.items.len(), 12);
        // The Problems feed walks the same cached facts (a fresh, untouched document fields no
        // race, so it lists nothing, but the evaluation it read is the column's).
        let rows = facts.problems(&doc, revision);
        assert!(rows.is_empty(), "an untouched project judges no race");
        assert!(facts.cached(1).is_some_and(|f| Rc::ptr_eq(&f, &first)));
        // A new revision of the document evaluates again: the cache's key is the document's own
        // revision (the caller's counter and the document's are two counters, and two of them
        // can meet by number — the Problems feed must never read a stale entry).
        let mut doc = doc;
        doc.set_field(
            super::super::model::RACES,
            1,
            "StringID",
            serde_json::Value::from(2),
        )
        .expect("the name text moves");
        assert_ne!(doc.revision(), revision, "the edit bumped the document");
        let next = facts.get(&doc, 1, revision).expect("the human race");
        assert!(!Rc::ptr_eq(&first, &next));
    }

    #[test]
    fn a_later_lane_can_append_a_rule_without_changing_the_defaults() {
        let mut rules = RuleSet::default_rules();
        rules.push(Box::new(LaterAiRule));
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let doc = TableDoc::load_install(Path::new(&install)).unwrap();
        let faction = Faction::load(&doc, 1).unwrap();
        let checklist = rules.evaluate(&faction, &doc);
        assert_eq!(checklist.items.len(), 13);
        assert_eq!(checklist.items.last().unwrap().id, "faction.future-ai");
    }

    #[test]
    fn the_dock_adapter_reports_an_incomplete_faction_with_a_row_to_open() {
        use crate::faction::wizard::{create_faction, CreateFaction, FactionTemplate};
        use crate::ui::problems::Jump;

        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let mut doc = TableDoc::load_install(Path::new(&install)).unwrap();
        // A project that changed no race reports no faction row: a shipped race nobody touched is
        // the game's own, and its checklist is the Factions panel's business.
        assert!(
            problems(&doc).is_empty(),
            "an untouched document has no faction row: {:?}",
            problems(&doc)
        );
        // A blank faction is the minimal kit now (a small headquarters, a worker and three start
        // buildings, EDT-04): it fails six checks - the two other headquarters, the monument,
        // the army and the start template's monument - and the names (its copied texts carry the
        // wizard's `(copy)`) and icons, so the dock lists six rows. The shipped races' kits are
        // complete (the wizard's copy test pins that), so the blank one is the only race this
        // adapter reports.
        let created = create_faction(
            &mut doc,
            CreateFaction::new(FactionTemplate::Blank, "Demo".to_string(), None),
        )
        .unwrap();
        let race = u8::try_from(created.report.race).unwrap();
        let rows = problems(&doc);
        let mine: Vec<&crate::ui::problems::Problem> = rows
            .iter()
            .filter(|row| row.place.starts_with(&format!("race {race} ")))
            .collect();
        assert_eq!(mine.len(), 6, "the blank faction's six failures: {mine:?}");
        for row in &mine {
            assert!(
                matches!(row.jump, Some(Jump::Row { .. })),
                "every row has a table row to open: {row:?}"
            );
            assert_eq!(row.source, crate::ui::problems::Source::Faction);
            assert!(!row.message.is_empty());
        }
        // Every race the document fields is judged once, never twice.
        for kit in crate::dbedit::factions::factions(&doc) {
            let place = format!("race {} ", kit.race);
            let count = rows
                .iter()
                .filter(|row| row.place.starts_with(&place))
                .count();
            assert!(count <= 12, "race {} lists {count} rows", kit.race);
        }
    }
}
