// SPDX-License-Identifier: GPL-3.0-or-later
//! The Problems service (UX-04): **one list** every check in the editor feeds.
//!
//! Owner's design (2026-11-25, `target/editorux12/REPORT.md` "Problems as one list" and the
//! mockup's dock): map lint, the package check, the quest and script checks and the faction
//! completeness rules write into one model; the dock draws it; the title bar and the dock's tab
//! carry its counts. A row is one finding: its severity, the **source** that found it, where it is
//! (`place`), what it says, where **Go** takes the author, and the **Fix** when one exists.
//!
//! # Who feeds it, and when
//!
//! | source | feeder (adapter) | refreshed |
//! |---|---|---|
//! | [`Source::Map`] | [`crate::terrain::lint::problems`] | live: the open map's lint, re-run shortly after the map changes |
//! | [`Source::Package`] | [`crate::package::validate::problems`] | on `Check mod` (it reads the folder from disk) |
//! | [`Source::Quest`] | [`crate::campaign::quest::problems`], [`crate::campaign::progress::problems`] | live: the campaign editor's book and map flow |
//! | [`Source::Script`] | [`crate::script::check::problems`] | live: the open script's idle syntax check |
//! | [`Source::Faction`] | [`crate::faction::rules::Facts::problems`] | live: the faction checklist over the table document |
//! | [`Source::Effect`] | [`crate::particles::ParticlesState::problems`] | live: the mod's effect scripts and the effect being edited |
//! | [`Source::Asset`] | [`crate::assets::problems`], [`crate::import::view::ImportState::problems`] | live: the mod's files, the import queue and the last imports |
//! | [`Source::Original`] | [`crate::original::problems`] | on `Check mod`, while "Works in the original?" is on |
//!
//! A feeder converts **only** its own report into rows: the rule stays where it is checked, and
//! this module never decides what a game rule is. The adapter functions live in the feeding
//! modules, never here.
//!
//! # Order and caps
//!
//! Rows read errors first, then warnings, then notes; within one severity the order is the
//! source's own (Map, Package, Quest, Script, Faction, Effect, Asset, Original), then the feed's
//! order. One source lists at
//! most [`MAX_ROWS`] findings and then one summary row that counts the rest, so a map with
//! hundreds of small defects cannot bury the one that blocks an export.

use std::path::PathBuf;

use crate::ui::icons::Icon;
use crate::ui::style::{self, EMBER_FORGE};
use crate::ui::widgets::{self, BadgeTone, ButtonKind};

/// The most rows one source lists before it summarises the rest.
pub const MAX_ROWS: usize = 200;

/// How bad a row is. The order is the list's order: errors first.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Severity {
    Error,
    Warning,
    Info,
}

impl Severity {
    /// The word the badge shows.
    pub fn label(self) -> &'static str {
        match self {
            Severity::Error => "error",
            Severity::Warning => "warning",
            Severity::Info => "note",
        }
    }

    /// The badge's tone.
    pub fn tone(self) -> BadgeTone {
        match self {
            Severity::Error => BadgeTone::Error,
            Severity::Warning => BadgeTone::Warn,
            Severity::Info => BadgeTone::Neutral,
        }
    }
}

/// The check that found a row. The order is the list's order within a severity.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Source {
    Map,
    Package,
    Quest,
    Script,
    Faction,
    Effect,
    Asset,
    /// "Works in the original?" (`crate::original`), while its switch is on.
    Original,
}

impl Source {
    /// Every source, in list order.
    pub const ALL: [Source; 8] = [
        Source::Map,
        Source::Package,
        Source::Quest,
        Source::Script,
        Source::Faction,
        Source::Effect,
        Source::Asset,
        Source::Original,
    ];

    /// The word the row's place line starts from, and the script step's name.
    pub fn id(self) -> &'static str {
        match self {
            Source::Map => "map",
            Source::Package => "package",
            Source::Quest => "quest",
            Source::Script => "script",
            Source::Faction => "faction",
            Source::Effect => "effect",
            Source::Asset => "asset",
            Source::Original => "original",
        }
    }

    /// A script step's name back to its source (`problems:go=script,0`).
    pub fn from_id(id: &str) -> Option<Source> {
        let id = id.trim().to_ascii_lowercase();
        Source::ALL.into_iter().find(|source| source.id() == id)
    }
}

/// Where a row's **Go** button takes the author. Every variant is a place an editor already
/// knows how to open; the shell carries it out ([`crate::shell`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Jump {
    /// A cell of the open map (the Map tab's camera).
    Cell { x: u16, y: u16 },
    /// A row of a game-data table; the race row opens the Factions view for that race.
    Row { chunk: u16, key: i64 },
    /// A quest of a platform's book (the Campaign tab's quest page).
    Quest { platform: u32, id: u32 },
    /// A map of the campaign flow (the Campaign tab's progression page).
    CampaignMap { platform: u32 },
    /// A line of a Lua script (the Scripts tab's code view).
    Line { path: PathBuf, line: usize },
    /// A map file the package check names (the Map tab).
    MapFile(PathBuf),
    /// The Effects editor, on the named effect when one is given.
    Effect { name: Option<String> },
    /// The Assets hub, on the Import page or on the named asset.
    Asset { name: Option<String>, import: bool },
}

impl Jump {
    /// The Go button's hover: what pressing it does.
    pub fn hint(&self) -> String {
        match self {
            Jump::Cell { x, y } => format!("Point the camera at cell ({x}, {y}) on the map"),
            Jump::Row { chunk, key } => {
                format!("Open the Game data row {key} of table {chunk}")
            }
            Jump::Quest { id, .. } => format!("Open quest {id} in the Campaign editor"),
            Jump::CampaignMap { platform } => {
                format!("Open the campaign map of platform {platform}")
            }
            Jump::Line { path, line } => format!(
                "Open {} in the Scripts editor at line {line}",
                path.file_name().map_or_else(
                    || path.display().to_string(),
                    |n| n.to_string_lossy().into_owned()
                )
            ),
            Jump::MapFile(path) => format!("Open the map {}", path.display()),
            Jump::Effect { name: Some(name) } => {
                format!("Open the effect '{name}' in the Effects editor")
            }
            Jump::Effect { name: None } => "Open the Effects editor".to_string(),
            Jump::Asset { import: true, .. } => {
                "Open the Import page of the Assets hub".to_string()
            }
            Jump::Asset {
                name: Some(name), ..
            } => {
                format!("Show the asset '{name}' in the Assets hub")
            }
            Jump::Asset { name: None, .. } => "Open the Assets hub".to_string(),
        }
    }
}

/// A repair the editor can make without asking a question about content. The shell carries it
/// out and re-runs the source's check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fix {
    /// Write `sfmod.json` from the project file (`Project::save` writes its id, name and version),
    /// then check again.
    SyncManifest,
    /// Move a mod race's monument off the shipped object-library row it stands on (FACTION-01-6):
    /// the object row, its outlines and the race's `MonumentObject` take a free `0x1000..` kind,
    /// the mod's own `sql_object.lua` moves the monument's model row with it, and the mod's
    /// maps' placed monuments move to the new kind — all written together, as one operation.
    RepairMonument {
        /// The race (chunk 2022 `Race` / 2037 row) whose monument moves.
        race: u8,
    },
}

impl Fix {
    /// The Fix button's one word (the button text is fixed; the hover explains it).
    pub fn hint(&self) -> &'static str {
        match self {
            Fix::SyncManifest => {
                "Write sfmod.json from the project: its id, name and version, then check again"
            }
            Fix::RepairMonument { .. } => {
                "Move the monument to a free mod object kind: the object row, its outlines, the \
                 race row, the mod's own sql_object.lua and the mod's maps' placed monuments, \
                 then check again"
            }
        }
    }
}

/// One finding of any check.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Problem {
    pub severity: Severity,
    pub source: Source,
    /// Where it is, in words a modeller recognises ("Maps", "sfmod.json", "quest 1200", …).
    pub place: String,
    pub message: String,
    /// Where **Go** takes the author; `None` when the row names no place an editor opens.
    pub jump: Option<Jump>,
    /// The repair, when the editor knows one.
    pub fix: Option<Fix>,
}

impl Problem {
    /// A row with no place and no fix.
    pub fn new(
        severity: Severity,
        source: Source,
        place: impl Into<String>,
        message: impl Into<String>,
    ) -> Self {
        Self {
            severity,
            source,
            place: place.into(),
            message: message.into(),
            jump: None,
            fix: None,
        }
    }

    /// The same row with a **Go** target.
    pub fn going_to(mut self, jump: Jump) -> Self {
        self.jump = Some(jump);
        self
    }

    /// The same row with a **Fix**.
    pub fn fixed_by(mut self, fix: Fix) -> Self {
        self.fix = Some(fix);
        self
    }
}

/// How many rows of each severity the service holds.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub errors: usize,
    pub warnings: usize,
    pub infos: usize,
}

/// The one list. Each source owns its slot; replacing a slot is how a check updates its rows.
#[derive(Clone, Debug, Default)]
pub struct Problems {
    map: Vec<Problem>,
    package: Vec<Problem>,
    quest: Vec<Problem>,
    script: Vec<Problem>,
    faction: Vec<Problem>,
    effect: Vec<Problem>,
    asset: Vec<Problem>,
    original: Vec<Problem>,
    /// Whether each source has been fed since the editor started (or since its content closed).
    checked: [bool; 8],
}

impl Problems {
    /// An empty list: nothing has been checked yet.
    pub fn new() -> Self {
        Self::default()
    }

    /// Replace one source's rows. A source lists at most [`MAX_ROWS`] findings; the rest are
    /// summarised in one note row that counts them.
    pub fn set(&mut self, source: Source, mut rows: Vec<Problem>) {
        if rows.len() > MAX_ROWS {
            let dropped = rows.len() - (MAX_ROWS - 1);
            rows.truncate(MAX_ROWS - 1);
            rows.push(Problem::new(
                Severity::Info,
                source,
                source.id(),
                format!(
                    "{dropped} more finding{} of this check are not listed",
                    crate::ui::widgets::plural_suffix(dropped)
                ),
            ));
        }
        if let Some(slot) = self.slot_mut(source) {
            *slot = rows;
        }
        if let Some(checked) = self.checked.get_mut(slot_index(source)) {
            *checked = true;
        }
    }

    /// Drop one source's rows (its content was closed): the source counts as not checked again.
    pub fn clear(&mut self, source: Source) {
        if let Some(slot) = self.slot_mut(source) {
            slot.clear();
        }
        if let Some(checked) = self.checked.get_mut(slot_index(source)) {
            *checked = false;
        }
    }

    /// Whether a source has been fed since the editor started.
    pub fn is_checked(&self, source: Source) -> bool {
        self.checked
            .get(slot_index(source))
            .copied()
            .unwrap_or(false)
    }

    /// Whether any check has run: the empty state's sentence depends on it.
    pub fn any_checked(&self) -> bool {
        self.checked.iter().any(|checked| *checked)
    }

    /// One source's rows, in the feeder's order.
    pub fn rows_of(&self, source: Source) -> &[Problem] {
        match source {
            Source::Map => &self.map,
            Source::Package => &self.package,
            Source::Quest => &self.quest,
            Source::Script => &self.script,
            Source::Faction => &self.faction,
            Source::Effect => &self.effect,
            Source::Asset => &self.asset,
            Source::Original => &self.original,
        }
    }

    /// One row of a source (the scripted runner's `problems:go=<source>,<index>`).
    pub fn row_of(&self, source: Source, index: usize) -> Option<&Problem> {
        self.rows_of(source).get(index)
    }

    /// Every row as the list draws it: errors, then warnings, then notes; within one severity by
    /// source and then by the feed's order.
    pub fn rows(&self) -> Vec<&Problem> {
        let mut out: Vec<&Problem> = Vec::new();
        for source in Source::ALL {
            out.extend(self.rows_of(source).iter());
        }
        out.sort_by_key(|problem| problem.severity);
        out
    }

    /// The counts the title bar, the dock's tab and this module's header show.
    pub fn counts(&self) -> Counts {
        let mut counts = Counts::default();
        for problem in self.all() {
            match problem.severity {
                Severity::Error => counts.errors += 1,
                Severity::Warning => counts.warnings += 1,
                Severity::Info => counts.infos += 1,
            }
        }
        counts
    }

    /// Whether the list is empty (every source clean or not yet checked).
    pub fn is_empty(&self) -> bool {
        self.all().next().is_none()
    }

    fn all(&self) -> impl Iterator<Item = &Problem> {
        Source::ALL
            .into_iter()
            .flat_map(|source| self.rows_of(source).iter())
    }

    fn slot_mut(&mut self, source: Source) -> Option<&mut Vec<Problem>> {
        match source {
            Source::Map => Some(&mut self.map),
            Source::Package => Some(&mut self.package),
            Source::Quest => Some(&mut self.quest),
            Source::Script => Some(&mut self.script),
            Source::Faction => Some(&mut self.faction),
            Source::Effect => Some(&mut self.effect),
            Source::Asset => Some(&mut self.asset),
            Source::Original => Some(&mut self.original),
        }
    }
}

fn slot_index(source: Source) -> usize {
    match source {
        Source::Map => 0,
        Source::Package => 1,
        Source::Quest => 2,
        Source::Script => 3,
        Source::Faction => 4,
        Source::Effect => 5,
        Source::Asset => 6,
        Source::Original => 7,
    }
}

/// What the dock's Problems tab asked for this frame.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct PanelResponse {
    /// A row's **Go** button.
    pub jump: Option<Jump>,
    /// A row's **Fix** button.
    pub fix: Option<Fix>,
    /// The Fix button a row laid out this frame, its centre in window points.
    pub fix_at: Option<egui::Pos2>,
}

/// Draw the Problems tab: one row per finding, or the empty state.
///
/// `check` is the hover sentence of the empty state's Check mod button (`None` disables it: there
/// is no saved project to check).
pub fn panel(
    ui: &mut egui::Ui,
    problems: &Problems,
    check: Option<&str>,
    coverage: Option<&str>,
) -> PanelResponse {
    let mut response = PanelResponse::default();
    if problems.is_empty() {
        empty_state(ui, problems, check, coverage);
        return response;
    }
    egui::ScrollArea::vertical()
        .id_salt("problems-rows")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for problem in problems.rows() {
                if row(ui, problem, &mut response) {
                    // One click per frame: the shell acts on it before the next frame draws.
                    return;
                }
            }
        });
    response
}

/// What the Factions tab's empty list says it leaves out: the completeness column judges the shown
/// faction whether or not the project changes it.
pub const FACTION_COVERAGE: &str = "Faction checks list only factions your project changes; the \
     Completeness column also judges the game's own.";

/// The empty list: one line naming what was checked, and where the check lives.
fn empty_state(
    ui: &mut egui::Ui,
    problems: &Problems,
    check: Option<&str>,
    coverage: Option<&str>,
) {
    ui.horizontal(|ui| {
        let (text, tone) = if problems.any_checked() {
            (
                // The dock's checks mostly read the project's changed records; the sentence
                // names that scope so it cannot contradict a column that judges more (EDAUD-35).
                "No problems in your mod's changes: every check that ran found nothing to fix.",
                EMBER_FORGE.ok,
            )
        } else {
            (
                "Nothing has been checked yet. Open a map, edit a faction, a quest or a script, \
                 or run Check mod.",
                EMBER_FORGE.dim,
            )
        };
        ui.label(egui::RichText::new(text).color(tone));
    });
    if let Some(note) = coverage {
        ui.label(egui::RichText::new(note).small().color(EMBER_FORGE.mute));
    }
    if let Some(why) = check {
        ui.horizontal(|ui| {
            // No second Check mod button (EDAUD-35): the title bar has the one; the dock names
            // it, with the same hover sentence.
            ui.label(
                egui::RichText::new("Check mod (in the title bar) re-runs every check.")
                    .small()
                    .color(EMBER_FORGE.mute),
            )
            .on_hover_text(why);
        });
    }
}

/// One finding's row. Returns whether it was acted on (the caller stops at the first action).
fn row(ui: &mut egui::Ui, problem: &Problem, response: &mut PanelResponse) -> bool {
    let mut acted = false;
    // The row's whole width, taken before the badge and the place line use any of it: a long
    // message gets at most what the buttons leave; a short one takes its own width, so the
    // buttons stand right behind the words they act on.
    let total = ui.available_width();
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = style::SPACE_2;
        let badge = widgets::badge(ui, problem.severity.tone(), problem.severity.label());
        let place = ui.label(
            egui::RichText::new(format!("{}  ·  {}", problem.source.id(), problem.place))
                .monospace()
                .small()
                .color(EMBER_FORGE.mute),
        );
        let buttons = if problem.fix.is_some() { 132.0 } else { 68.0 };
        let used = badge.rect.width() + place.rect.width() + 3.0 * style::SPACE_2;
        let natural = ui
            .painter()
            .layout_no_wrap(
                problem.message.clone(),
                egui::TextStyle::Body.resolve(ui.style()),
                EMBER_FORGE.text,
            )
            .size()
            .x
            .ceil();
        let width = (total - used - buttons)
            .max(80.0)
            .min(natural + style::SPACE_1);
        // Take the message's box, then draw into it: a child UI at that rect neither moves the
        // row's cursor nor lets the label grow past it (it truncates to the box).
        let (rect, hover) = ui.allocate_exact_size(
            egui::vec2(width, style::CONTROL_SMALL),
            egui::Sense::hover(),
        );
        let mut message_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        message_ui.add(
            egui::Label::new(egui::RichText::new(problem.message.as_str()).color(EMBER_FORGE.text))
                .truncate(),
        );
        hover.on_hover_text(problem.message.as_str());
        if let Some(jump) = &problem.jump {
            let hint = jump.hint();
            if widgets::button(
                ui,
                ButtonKind::Default,
                Some(Icon::ChevronRight),
                "Go",
                true,
                &hint,
            )
            .clicked()
            {
                response.jump = Some(jump.clone());
                acted = true;
            }
        }
        if let Some(fix) = &problem.fix {
            let fix_button = widgets::button(
                ui,
                ButtonKind::Default,
                Some(Icon::Hammer),
                "Fix",
                true,
                fix.hint(),
            );
            // The click step's probe: the button's centre, the last frame it was drawn.
            response.fix_at = Some(fix_button.rect.center());
            if fix_button.clicked() {
                response.fix = Some(fix.clone());
                acted = true;
            }
        }
    });
    acted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn row_of(severity: Severity, source: Source, message: &str) -> Problem {
        Problem::new(severity, source, source.id(), message)
    }

    fn frame<R>(
        ctx: &egui::Context,
        body: impl FnOnce(&mut egui::Ui) -> R,
    ) -> (egui::FullOutput, Option<R>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 260.0),
            )),
            ..egui::RawInput::default()
        };
        let mut body = Some(body);
        let mut answer = None;
        let mut output = ctx.run_pass(input, |ctx| {
            style::apply(ctx);
            ctx.root_ui(|ui| {
                if let Some(body) = body.take() {
                    answer = Some(body(ui));
                }
            });
        });
        output.textures_delta.clear();
        (output, answer)
    }

    #[test]
    fn a_source_replaces_only_its_own_rows() {
        let mut problems = Problems::new();
        problems.set(
            Source::Map,
            vec![row_of(Severity::Warning, Source::Map, "a")],
        );
        problems.set(
            Source::Script,
            vec![row_of(Severity::Error, Source::Script, "b")],
        );
        assert_eq!(problems.rows_of(Source::Map).len(), 1);
        problems.set(Source::Map, Vec::new());
        assert!(problems.rows_of(Source::Map).is_empty());
        assert_eq!(problems.rows_of(Source::Script).len(), 1);
        assert!(problems.is_checked(Source::Map));
        problems.clear(Source::Map);
        assert!(!problems.is_checked(Source::Map));
        assert!(problems.is_checked(Source::Script));
    }

    #[test]
    fn rows_read_errors_first_then_warnings_then_notes() {
        let mut problems = Problems::new();
        problems.set(
            Source::Faction,
            vec![
                row_of(Severity::Warning, Source::Faction, "w1"),
                row_of(Severity::Info, Source::Faction, "i1"),
            ],
        );
        problems.set(
            Source::Map,
            vec![
                row_of(Severity::Warning, Source::Map, "w2"),
                row_of(Severity::Error, Source::Map, "e1"),
            ],
        );
        let order: Vec<&str> = problems
            .rows()
            .into_iter()
            .map(|problem| problem.message.as_str())
            .collect();
        // Errors first; then warnings in source order; then notes.
        assert_eq!(order, ["e1", "w2", "w1", "i1"]);
        // The two newer sources hold their own slots too (EDAUD-33).
        problems.set(
            Source::Effect,
            vec![row_of(Severity::Error, Source::Effect, "fx")],
        );
        problems.set(
            Source::Asset,
            vec![row_of(Severity::Warning, Source::Asset, "asset")],
        );
        let order: Vec<&str> = problems
            .rows()
            .into_iter()
            .map(|problem| problem.message.as_str())
            .collect();
        assert_eq!(order, ["e1", "fx", "w2", "w1", "asset", "i1"]);
        assert_eq!(
            problems.counts(),
            Counts {
                errors: 2,
                warnings: 3,
                infos: 1
            }
        );
    }

    #[test]
    fn a_source_lists_at_most_its_cap_and_summarises_the_rest() {
        let mut problems = Problems::new();
        let rows: Vec<Problem> = (0..MAX_ROWS + 7)
            .map(|i| row_of(Severity::Warning, Source::Package, &format!("row {i}")))
            .collect();
        problems.set(Source::Package, rows);
        let listed = problems.rows_of(Source::Package);
        assert_eq!(listed.len(), MAX_ROWS);
        let last = listed.last().expect("a summary row");
        assert_eq!(last.severity, Severity::Info);
        assert!(last.message.starts_with("8 more"), "{}", last.message);
        assert_eq!(problems.counts().warnings, MAX_ROWS - 1);
        assert_eq!(problems.row_of(Source::Package, MAX_ROWS - 1), Some(last));
        assert_eq!(problems.row_of(Source::Package, MAX_ROWS), None);
    }

    #[test]
    fn a_jump_names_its_place_and_a_fix_names_its_repair() {
        let jump = Jump::Cell { x: 12, y: 40 };
        assert!(jump.hint().contains("(12, 40)"));
        let fix = Fix::SyncManifest;
        assert!(fix.hint().contains("sfmod.json"));
        let row = Problem::new(
            Severity::Error,
            Source::Map,
            "Maps",
            "a unit stands on water",
        )
        .going_to(jump.clone())
        .fixed_by(fix.clone());
        assert_eq!(row.jump, Some(jump));
        assert_eq!(row.fix, Some(fix.clone()));
        // Every source has a stable id the scripted runner can name.
        for source in Source::ALL {
            assert_eq!(Source::from_id(source.id()), Some(source));
        }
        assert_eq!(Source::from_id("nowhere"), None);
        // The Effects and Assets sources each name their jump into their editor (EDAUD-33).
        assert_eq!(Source::from_id("effect"), Some(Source::Effect));
        assert_eq!(Source::from_id("asset"), Some(Source::Asset));
        assert!(Jump::Effect { name: None }
            .hint()
            .contains("Effects editor"));
        assert!(Jump::Asset {
            name: None,
            import: true
        }
        .hint()
        .contains("Import"));
        assert!(Jump::Asset {
            name: Some("texture/a.dds".to_string()),
            import: false
        }
        .hint()
        .contains("texture/a.dds"));
    }

    #[test]
    fn the_panel_draws_the_list_and_the_empty_state_without_a_click() {
        let ctx = egui::Context::default();
        let mut problems = Problems::new();
        let (output, answer) = frame(&ctx, |ui| {
            panel(ui, &problems, Some("check the project"), None)
        });
        assert!(!output.shapes.is_empty(), "the empty state draws");
        assert_eq!(answer, Some(PanelResponse::default()));

        problems.set(
            Source::Map,
            vec![
                row_of(Severity::Error, Source::Map, "a").going_to(Jump::Cell { x: 3, y: 4 }),
                row_of(Severity::Warning, Source::Map, "b").fixed_by(Fix::SyncManifest),
                row_of(Severity::Info, Source::Map, "c"),
            ],
        );
        let (output, answer) = frame(&ctx, |ui| panel(ui, &problems, None, None));
        assert!(!output.shapes.is_empty(), "the list draws");
        // The Fix row's click probe fills `fix_at` whenever the button draws; without a click
        // no action is taken.
        let answer = answer.expect("the panel ran");
        assert_eq!(answer.jump, None);
        assert_eq!(answer.fix, None, "no click, no action");
    }

    #[test]
    fn an_untouched_list_names_the_next_action() {
        let mut problems = Problems::new();
        assert!(!problems.any_checked());
        assert!(problems.is_empty());
        problems.set(Source::Script, Vec::new());
        assert!(problems.any_checked());
        assert!(problems.is_empty(), "a clean source holds no rows");
    }

    #[test]
    fn the_palette_reaches_the_problems_tab_and_the_check() {
        use crate::ui::commands::{by_id, Do};
        use crate::ui::dock::DockTab;

        // The two user-facing actions this service adds are commands: the palette, F1' overlay and
        // the rebinding all come from that one table (UX-05).
        let show = by_id("view.problems").expect("Show Problems is registered");
        assert_eq!(show.run, Do::Dock(DockTab::Problems));
        assert_eq!(show.chord, Some("Ctrl+Shift+P"), "the owner's key for it");
        let check = by_id("project.check").expect("Check mod is registered");
        assert_eq!(check.run, Do::CheckMod);
        assert!(check.also.is_empty());
    }

    /// Replaces `a_rows_message_leaves_the_buttons_at_the_right_edge` (retired in round25: it
    /// pinned the layout in which a short finding's **Go** stood a window's width away from it).
    #[test]
    fn a_rows_buttons_follow_its_message() {
        let ctx = egui::Context::default();
        let problem = row_of(Severity::Warning, Source::Map, "a short message")
            .going_to(Jump::Cell { x: 1, y: 2 })
            .fixed_by(Fix::SyncManifest);
        let width_of = |problem: &Problem| {
            let mut response = PanelResponse::default();
            let (_, answer) = frame(&ctx, |ui| {
                ui.set_max_width(900.0);
                ui.scope(|ui| row(ui, problem, &mut response))
                    .response
                    .rect
                    .width()
            });
            // The Fix row's click probe fills `fix_at` whenever the button draws; without a
            // click no action is taken.
            assert_eq!(response.jump, None);
            assert_eq!(response.fix, None, "no click, no action");
            answer.expect("the row was drawn")
        };
        let short = width_of(&problem);
        assert!(short < 600.0, "the buttons end at {short} of 900");
        // A message longer than the row is cut to what the buttons leave: they stay inside.
        let long = Problem {
            message: "a very long finding ".repeat(30),
            ..problem
        };
        let long = width_of(&long);
        assert!(long > short && long <= 901.0, "{long}");
    }
}
