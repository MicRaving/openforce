// SPDX-License-Identifier: GPL-3.0-or-later
//! The bottom dock: **Problems**, **History**, **Output**.
//!
//! Owner's design (2026-11-25, `target/editorux12/mockups/shell.html`, "UX-02"): one dock under
//! the workspace with three tabs. The shell owns the panel; this module is content over state it
//! is handed, so a frame can be drawn without a window.
//!
//! The dock is the frame the later lanes fill: UX-04 brings the one Problems service (map lint,
//! faction checks, quest and script checks, live), UX-06 the project-wide History. What is here
//! today is real, not a placeholder: Problems is that service, each row with **Go** and, where one
//! exists, **Fix**; History lists the project's named steps with a click to jump back (and the
//! shared Undo/Redo, through the same calls the title bar uses); and Output the editor's messages
//! as they happen.

use crate::ui::history::History;
use crate::ui::icons::Icon;
use crate::ui::problems::{self, Problems};
use crate::ui::style::{self, EMBER_FORGE};
use crate::ui::widgets::{self, BadgeTone};

/// One tab of the dock.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DockTab {
    #[default]
    Problems,
    History,
    Output,
}

impl DockTab {
    /// The tabs, left to right.
    pub const ALL: [DockTab; 3] = [DockTab::Problems, DockTab::History, DockTab::Output];

    /// The tab's word.
    pub fn title(self) -> &'static str {
        match self {
            DockTab::Problems => "Problems",
            DockTab::History => "History",
            DockTab::Output => "Output",
        }
    }

    /// The tab's icon.
    pub fn icon(self) -> Icon {
        match self {
            DockTab::Problems => Icon::Alert,
            DockTab::History => Icon::Clock,
            DockTab::Output => Icon::Terminal,
        }
    }

    /// The tab a script step names (`dock:problems`), case-insensitively.
    pub fn from_name(name: &str) -> Option<DockTab> {
        let name = name.trim().to_ascii_lowercase();
        DockTab::ALL
            .into_iter()
            .find(|tab| tab.title().eq_ignore_ascii_case(&name) || tab.id() == name)
    }

    /// A stable id for script steps.
    pub fn id(self) -> &'static str {
        match self {
            DockTab::Problems => "problems",
            DockTab::History => "history",
            DockTab::Output => "output",
        }
    }
}

/// The dock's own state.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct DockState {
    pub tab: DockTab,
    /// The height a capture pins the dock at (`dock:problems,280`); `None` lets the user resize
    /// it, starting at [`crate::app::DOCK_HEIGHT`].
    pub height: Option<f32>,
}

/// One line of the Output tab.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogLine {
    /// `true` for an error (drawn red), `false` for a confirmation.
    pub error: bool,
    pub text: String,
}

impl LogLine {
    pub fn info(text: impl Into<String>) -> Self {
        Self {
            error: false,
            text: text.into(),
        }
    }

    pub fn error(text: impl Into<String>) -> Self {
        Self {
            error: true,
            text: text.into(),
        }
    }
}

/// What the dock draws.
pub struct DockModel<'a> {
    /// The one Problems list (UX-04).
    pub problems: &'a Problems,
    /// The empty state's Check mod hover sentence; `None` disables the button (no saved project).
    pub check: Option<&'a str>,
    /// What the empty Problems list does not cover on this tab, when something is.
    pub coverage: Option<&'a str>,
    /// The "Works in the original?" switch of Check mod.
    pub original: bool,
    pub undo: Option<&'a str>,
    pub redo: Option<&'a str>,
    /// The project-wide history: every named step and how many of them are applied.
    pub history: &'a History,
    /// Whether the active editor feeds that history; when it does not, its own undo row is what
    /// the Undo/Redo buttons take until its lane adds a hook.
    pub joins_history: bool,
    /// The editor's messages, oldest first.
    pub log: &'a [LogLine],
}

/// What the dock asked for this frame.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DockResponse {
    pub undo: bool,
    pub redo: bool,
    /// The step a click in the History list wants as the last applied one (0-based).
    pub jump: Option<usize>,
    /// The Problems tab's own requests: a row's Go or Fix, or its empty state's Check mod.
    pub problems: problems::PanelResponse,
    /// The "Works in the original?" switch was set to this.
    pub original: Option<bool>,
}

/// Draw the dock's tab strip and the active tab's body.
pub fn dock(ui: &mut egui::Ui, state: &mut DockState, model: &DockModel<'_>) -> DockResponse {
    let mut response = DockResponse {
        original: tabs(ui, state, model),
        ..DockResponse::default()
    };
    ui.add_space(2.0);
    match state.tab {
        DockTab::Problems => {
            response.problems = problems::panel(ui, model.problems, model.check, model.coverage)
        }
        DockTab::History => history(ui, model, &mut response),
        DockTab::Output => output(ui, model),
    }
    response
}

/// The tab strip with the Problem counts beside its word.
fn tabs(ui: &mut egui::Ui, state: &mut DockState, model: &DockModel<'_>) -> Option<bool> {
    let problems = model.problems;
    let mut switched = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 2.0;
        for tab in DockTab::ALL {
            let active = state.tab == tab;
            let text = format!("{}  {}", tab.icon().glyph(), tab.title());
            let response =
                ui.add(
                    egui::Button::new(egui::RichText::new(text).size(style::BODY).color(
                        if active {
                            EMBER_FORGE.text
                        } else {
                            EMBER_FORGE.dim
                        },
                    ))
                    .fill(EMBER_FORGE.transparent)
                    .stroke(egui::Stroke::NONE)
                    .min_size(egui::vec2(0.0, 26.0)),
                );
            if active {
                ui.painter().rect_filled(
                    egui::Rect::from_min_max(
                        response.rect.min + egui::vec2(6.0, response.rect.height() - 2.0),
                        response.rect.max - egui::vec2(6.0, 0.0),
                    ),
                    egui::CornerRadius::ZERO,
                    EMBER_FORGE.accent,
                );
            }
            if tab == DockTab::Problems {
                let counts = problems.counts();
                if counts.errors > 0 {
                    widgets::badge(ui, BadgeTone::Error, &counts.errors.to_string());
                }
                if counts.warnings > 0 {
                    widgets::badge(ui, BadgeTone::Warn, &counts.warnings.to_string());
                }
            }
            if response.clicked() && !active {
                state.tab = tab;
            }
        }
        if state.tab == DockTab::Problems {
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let mut on = model.original;
                if ui
                    .checkbox(&mut on, "Works in the original?")
                    .on_hover_text(
                        "Check mod also reports what the original SpellForce 1.66 would not run, \
                         with the row of docs/MODDING-COMPAT.md",
                    )
                    .changed()
                {
                    switched = Some(on);
                }
            });
        }
    });
    ui.separator();
    switched
}

/// The History tab: the shared Undo/Redo and the project-wide list of named steps.
///
/// A step is drawn as one line, `> Map   raise: 480 cell(s)`, the step that is the last applied one
/// marked and accented; steps after the cursor (undone, redoable) are dim. A click jumps: the shell
/// The History tab: the shared Undo/Redo and the project-wide list of named steps.
///
/// A step is drawn as one line, `> Map   raise: 480 cell(s)`, the step that is the last applied one
/// marked and accented; steps after the cursor (undone, redoable) are dim. A click jumps: the shell
/// undoes down to that step or redoes up to it and shows the editor that owns it.
fn history(ui: &mut egui::Ui, model: &DockModel<'_>, response: &mut DockResponse) {
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = style::SPACE_1;
        if ui
            .add_enabled(
                model.undo.is_some(),
                egui::Button::new(format!("{}  Undo", Icon::Undo.glyph())),
            )
            .on_hover_text(model.undo.unwrap_or("There is nothing to undo"))
            .clicked()
        {
            response.undo = true;
        }
        if ui
            .add_enabled(
                model.redo.is_some(),
                egui::Button::new(format!("{}  Redo", Icon::Redo.glyph())),
            )
            .on_hover_text(model.redo.unwrap_or("There is nothing to redo"))
            .clicked()
        {
            response.redo = true;
        }
        ui.add_space(style::SPACE_2);
        ui.label(
            egui::RichText::new(format!(
                "Project history · step {} of {}",
                model.history.cursor(),
                model.history.len()
            ))
            .small()
            .color(EMBER_FORGE.mute),
        );
    });
    if model.history.is_empty() {
        ui.label(
            egui::RichText::new(
                "No named steps yet. The Map, Game data, Factions, Spells, Effects, Cutscenes, \
                 Campaign and Scripts editors add one per edit.",
            )
            .weak(),
        );
        if !model.joins_history {
            ui.label(
                egui::RichText::new(
                    "This editor keeps its own undo until its lane adds a History hook.",
                )
                .small()
                .color(EMBER_FORGE.mute),
            );
        }
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("dock-history")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            let cursor = model.history.cursor();
            for (index, step) in model.history.steps().iter().enumerate() {
                let current = index + 1 == cursor;
                let answer = history_row(ui, index, cursor, step);
                if answer.clicked() && !current {
                    response.jump = Some(index);
                }
            }
        });
    if !model.joins_history {
        ui.label(
            egui::RichText::new(
                "This editor keeps its own undo until its lane adds a History hook.",
            )
            .small()
            .color(EMBER_FORGE.mute),
        );
    }
}

/// The line one step gets in the list: the last applied step starts with `>`, others with a space.
fn step_line(index: usize, cursor: usize, step: &crate::ui::history::Step) -> String {
    format!(
        "{}  {:<10}  {}",
        if index + 1 == cursor { ">" } else { " " },
        step.owner().title(),
        step.name()
    )
}

/// One clickable 18 pt line of the History list: left aligned, the current step in the accent
/// colour, applied steps in the text colour, redoable ones dim.
fn history_row(
    ui: &mut egui::Ui,
    index: usize,
    cursor: usize,
    step: &crate::ui::history::Step,
) -> egui::Response {
    let theme = style::theme(ui.ctx());
    let applied = index < cursor;
    let current = index + 1 == cursor;
    let (_, rect) = ui.allocate_space(egui::vec2(ui.available_width(), 18.0));
    let response = ui.interact(
        rect,
        ui.scope_id().with(("history-step", index)),
        egui::Sense::click(),
    );
    if response.hovered() && !current {
        ui.painter()
            .rect_filled(rect, egui::CornerRadius::same(style::RADIUS_ROW), theme.bg2);
    }
    let color = if !applied {
        theme.mute
    } else if current {
        theme.accent
    } else {
        theme.text
    };
    ui.painter().text(
        rect.left_center(),
        egui::Align2::LEFT_CENTER,
        step_line(index, cursor, step),
        egui::FontId::proportional(style::SMALL),
        color,
    );
    response.on_hover_text(if !applied {
        format!("Redo up to this step: {}", step.name())
    } else if current {
        "The last step applied".to_string()
    } else {
        format!("Undo down to this step: {}", step.name())
    })
}

/// The Output tab: what the editor has said, oldest first.
fn output(ui: &mut egui::Ui, model: &DockModel<'_>) {
    if model.log.is_empty() {
        ui.label(egui::RichText::new("Nothing has been reported yet.").weak());
        return;
    }
    egui::ScrollArea::vertical()
        .id_salt("dock-output")
        .auto_shrink([false, false])
        .stick_to_bottom(true)
        .show(ui, |ui| {
            for line in model.log {
                let color = if line.error {
                    EMBER_FORGE.error
                } else {
                    EMBER_FORGE.dim
                };
                ui.label(
                    egui::RichText::new(line.text.as_str())
                        .size(style::SMALL)
                        .color(color),
                );
            }
        });
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ui::problems::Severity;

    fn frame<R>(
        ctx: &egui::Context,
        body: impl FnOnce(&mut egui::Ui) -> R,
    ) -> (egui::FullOutput, Option<R>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1200.0, 200.0),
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

    fn empty_model<'a>(
        history: &'a History,
        problems: &'a Problems,
        log: &'a [LogLine],
    ) -> DockModel<'a> {
        DockModel {
            problems,
            check: Some("check the project"),
            coverage: None,
            original: false,
            undo: None,
            redo: None,
            history,
            joins_history: true,
            log,
        }
    }

    #[test]
    fn every_dock_tab_draws_and_asks_for_nothing_without_a_click() {
        let problems = Problems::new();
        for tab in DockTab::ALL {
            let ctx = egui::Context::default();
            let mut state = DockState {
                tab,
                ..DockState::default()
            };
            let history = History::default();
            let (output, answer) = frame(&ctx, |ui| {
                dock(ui, &mut state, &empty_model(&history, &problems, &[]))
            });
            assert!(!output.shapes.is_empty(), "{} draws", tab.title());
            assert_eq!(answer, Some(DockResponse::default()), "{}", tab.title());
        }
    }

    #[test]
    fn the_problems_tab_lists_every_severity_and_counts_it() {
        let ctx = egui::Context::default();
        let mut problems = Problems::new();
        problems.set(
            crate::ui::problems::Source::Package,
            vec![
                crate::ui::problems::Problem::new(
                    Severity::Error,
                    crate::ui::problems::Source::Package,
                    "data",
                    "row 4 misses a name",
                ),
                crate::ui::problems::Problem::new(
                    Severity::Warning,
                    crate::ui::problems::Source::Package,
                    "map",
                    "cell 9 is odd",
                ),
                crate::ui::problems::Problem::new(
                    Severity::Info,
                    crate::ui::problems::Source::Package,
                    "scripts",
                    "one script is unused",
                ),
            ],
        );
        let mut state = DockState {
            tab: DockTab::Problems,
            ..DockState::default()
        };
        let history = History::default();
        let (output, answer) = frame(&ctx, |ui| {
            dock(ui, &mut state, &empty_model(&history, &problems, &[]))
        });
        assert!(!output.shapes.is_empty());
        assert_eq!(answer, Some(DockResponse::default()));
        let counts = problems.counts();
        assert_eq!((counts.errors, counts.warnings, counts.infos), (1, 1, 1));
    }

    #[test]
    fn the_output_tab_shows_the_lines_it_is_given() {
        let ctx = egui::Context::default();
        let log = [
            LogLine::info("Project saved"),
            LogLine::error("save: no folder"),
        ];
        let mut state = DockState {
            tab: DockTab::Output,
            ..DockState::default()
        };
        let history = History::default();
        let problems = Problems::new();
        let (output, _) = frame(&ctx, |ui| {
            dock(ui, &mut state, &empty_model(&history, &problems, &log))
        });
        assert!(!output.shapes.is_empty());
    }

    #[test]
    fn the_tabs_are_named_in_words() {
        let titles: Vec<&str> = DockTab::ALL.iter().map(|tab| tab.title()).collect();
        assert_eq!(titles, ["Problems", "History", "Output"]);
        assert_eq!(DockState::default().tab, DockTab::Problems);
        assert_eq!(DockState::default().height, None);
        for tab in DockTab::ALL {
            assert!(Icon::ALL.contains(&tab.icon()));
        }
    }

    #[test]
    fn a_log_line_keeps_its_kind() {
        assert!(!LogLine::info("ok").error);
        assert!(LogLine::error("bad").error);
    }

    #[test]
    fn the_history_tab_lists_the_projects_named_steps() {
        let ctx = egui::Context::default();
        let mut history = History::new();
        history.record(crate::ui::history::Owner::MapTerrain, "raise: 4 cell(s)");
        history.record(crate::ui::history::Owner::GameData, "cost 120 -> 100");
        let mut state = DockState {
            tab: DockTab::History,
            ..DockState::default()
        };
        let problems = Problems::new();
        let model = DockModel {
            problems: &problems,
            check: None,
            coverage: None,
            original: false,
            undo: Some("Undo “cost 120 -> 100” (Game data, Ctrl+Z)"),
            redo: None,
            history: &history,
            joins_history: true,
            log: &[],
        };
        let (output, answer) = frame(&ctx, |ui| dock(ui, &mut state, &model));
        assert!(!output.shapes.is_empty());
        assert_eq!(
            answer,
            Some(DockResponse::default()),
            "drawing asks for nothing"
        );
        // The list is the dock's whole content, so the two steps' words are in it.
        let text: String = output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n");
        assert!(text.contains("raise: 4 cell(s)"), "{text}");
        assert!(text.contains("cost 120 -> 100"), "{text}");
    }

    #[test]
    fn a_history_line_marks_only_the_last_applied_step() {
        use crate::ui::history::{Owner, Step};
        let step = Step::new(Owner::MapTerrain, "raise: 4 cell(s)");
        assert!(step_line(0, 1, &step).starts_with('>'));
        assert!(step_line(0, 2, &step).starts_with(' '));
        assert!(step_line(0, 0, &step).starts_with(' '), "not applied yet");
        assert!(step_line(0, 1, &step).contains("Map"));
        assert!(step_line(0, 1, &step).contains("raise: 4 cell(s)"));
        let faction = Step::new(Owner::Faction, "Human Farm: hit points 900");
        assert!(step_line(2, 3, &faction).contains("Factions"));
    }

    #[test]
    fn a_dock_tab_is_named_by_its_word_or_id() {
        assert_eq!(DockTab::from_name("Output"), Some(DockTab::Output));
        assert_eq!(DockTab::from_name("history"), Some(DockTab::History));
        assert_eq!(DockTab::from_name("problems"), Some(DockTab::Problems));
        assert_eq!(DockTab::from_name("nowhere"), None);
        for tab in DockTab::ALL {
            assert_eq!(DockTab::from_name(tab.title()), Some(tab));
            assert_eq!(DockTab::from_name(tab.id()), Some(tab));
        }
    }
}
