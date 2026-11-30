// SPDX-License-Identifier: GPL-3.0-or-later
//! **Assign an effect to a spell** (EFFECT-01-23): the dialog that gives a spell
//! line's cue an effect.
//!
//! The game keys a spell's visual by **(record type, spell line)** (EFFECT-01-02; the draw-side
//! lookup `0x007E0AA0`), never by level, so the dialog lists a line's levels and says that the cue
//! covers all of them. The "effect id" a cue holds is the effect's saved name (`EffectSave`); the
//! write is one `SpellEffect{...}` field of the mod's register file
//! ([`crate::luadata::cue`]), held for the editor's one Save, and one project History step.

use egui::RichText;

use crate::luadata::cue as lua_cue;
use crate::spells::data::{school_name, SpellBook};
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, ButtonKind, ListRow};

use super::state::ParticlesState;

/// What the dialog shows of one spell line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LineRow {
    pub id: u16,
    pub name: String,
    pub school: u8,
    /// "21 rows · levels 1..20, 101" ([`SpellBook::rows_words`]).
    pub levels: String,
}

impl LineRow {
    fn matches(&self, needle: &str) -> bool {
        needle.is_empty()
            || self.name.to_lowercase().contains(needle)
            || self.id.to_string() == needle
    }
}

/// The lines a spell uses, by id, with their names from the game's text table.
pub fn line_rows(db: sf_data::Database) -> Vec<LineRow> {
    let book = SpellBook::load(&db);
    let doc = crate::dbedit::model::TableDoc::new(db);
    book.lines()
        .filter(|line| !line.levels.is_empty())
        .map(|line| {
            let name = doc
                .text(line.text_id)
                .map(str::trim)
                .filter(|text| !text.is_empty())
                .map(str::to_string)
                .or_else(|| (!line.handle.is_empty()).then(|| line.handle.clone()))
                .unwrap_or_else(|| format!("line {}", line.id));
            LineRow {
                id: line.id,
                name,
                school: line.school,
                levels: book.rows_words(line),
            }
        })
        .collect()
}

/// The dialog's own state while it is open.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AssignDialog {
    pub line_search: String,
    pub effect_search: String,
    /// The chosen line is scrolled into view once.
    pub reveal: bool,
    /// Why the last Assign was refused.
    pub error: Option<String>,
}

/// The height of each of the dialog's two lists.
const LIST_HEIGHT: f32 = 210.0;
/// The most shipped effect names the effect list shows at once (the search narrows it).
const MAX_SHIPPED: usize = 60;

/// Draw the dialog when it is open.
pub(super) fn window(ctx: &egui::Context, state: &mut ParticlesState) {
    let Some(mut dialog) = state.assign.take() else {
        return;
    };
    let mut open = true;
    let mut close = false;
    egui::Window::new("Assign an effect to a spell")
        .id(egui::Id::unique("effects-assign"))
        .open(&mut open)
        .collapsible(false)
        .resizable(false)
        .anchor(egui::Align2::CENTER_CENTER, egui::vec2(0.0, 0.0))
        .show(ctx, |ui| {
            ui.set_width(560.0);
            close = body(ui, state, &mut dialog);
        });
    if open && !close {
        state.assign = Some(dialog);
    }
}

/// The dialog's content; returns whether it is done.
fn body(ui: &mut egui::Ui, state: &mut ParticlesState, dialog: &mut AssignDialog) -> bool {
    ui.columns(2, |columns| {
        if let Some(left) = columns.first_mut() {
            line_list(left, state, dialog);
        }
        if let Some(right) = columns.get_mut(1) {
            effect_list(right, state, dialog);
        }
    });
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(RichText::new("When it plays").color(style::theme(ui.ctx()).dim));
        let selected = state.cue_field.clone();
        egui::ComboBox::from_id_salt("effects-assign-field")
            .selected_text(field_words(&selected))
            .width(220.0)
            .show_ui(ui, |ui| {
                for (field, _) in lua_cue::FIELDS {
                    if ui
                        .selectable_label(selected == *field, field_words(field))
                        .clicked()
                    {
                        state.cue_field = (*field).to_string();
                        dialog.error = None;
                    }
                }
            });
    });
    let line = state.line_row(state.cue_line).cloned();
    if let Some(line) = &line {
        ui.label(
            RichText::new(format!(
                "{} (line {}): {}. The game picks a cue by spell line and moment, so it applies \
                 to every level of the line.",
                line.name, line.id, line.levels
            ))
            .small()
            .weak(),
        );
    }
    let now = state.cue_now(state.cue_line, &state.cue_field);
    let effect = state.chosen_effect();
    ui.label(format!(
        "{}: {}  ->  {}",
        state.cue_field,
        now.as_deref().unwrap_or("(the type's default)"),
        effect.as_deref().unwrap_or("(choose an effect)")
    ));
    let problem = state.assign_problem();
    if let Some(problem) = &problem {
        ui.colored_label(crate::ui::style::EMBER_FORGE.accent, problem);
    }
    if let Some(error) = &dialog.error {
        ui.colored_label(crate::ui::style::EMBER_FORGE.error, error);
    }
    ui.label(
        RichText::new("The change waits for Save (Ctrl+S) and is one step of Undo.")
            .small()
            .weak(),
    );
    let mut done = false;
    ui.horizontal(|ui| {
        let why = problem
            .as_deref()
            .unwrap_or("give this moment of the line the chosen effect");
        if widgets::button(
            ui,
            ButtonKind::Primary,
            None,
            "Assign",
            problem.is_none(),
            why,
        )
        .clicked()
        {
            match state.assign_cue() {
                Ok(()) => done = true,
                Err(error) => dialog.error = Some(error),
            }
        }
        if widgets::button(
            ui,
            ButtonKind::Ghost,
            None,
            "Cancel",
            true,
            "close the dialog and change nothing",
        )
        .clicked()
        {
            done = true;
        }
    });
    done
}

/// "hit (record type 3)".
fn field_words(field: &str) -> String {
    match lua_cue::kind_for(field) {
        Some(kind) => format!("{field} (record type {kind})"),
        None => field.to_string(),
    }
}

fn line_list(ui: &mut egui::Ui, state: &mut ParticlesState, dialog: &mut AssignDialog) {
    widgets::pane_header(ui, Some(Icon::Spell), "Spell line", None);
    ui.add(
        crate::ui::widgets::line_edit(&mut dialog.line_search)
            .desired_width(f32::INFINITY)
            .hint_text("find by name or line id"),
    );
    let needle = dialog.line_search.trim().to_lowercase();
    let mut chosen = None;
    egui::ScrollArea::vertical()
        .id_salt("effects-assign-lines")
        .max_height(LIST_HEIGHT)
        .min_scrolled_height(LIST_HEIGHT)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for line in state.line_rows().iter().filter(|l| l.matches(&needle)) {
                let selected = u32::from(line.id) == state.cue_line;
                let text = format!(
                    "{}  \u{b7}  line {}  \u{b7}  {}",
                    line.name,
                    line.id,
                    school_name(line.school)
                );
                let row = ListRow {
                    selected,
                    tooltip: Some(&text),
                    ..ListRow::new(&text)
                };
                let id = egui::Id::unique(("effects-assign-line", line.id));
                let response = widgets::list_row(ui, id, row);
                if selected && dialog.reveal {
                    response.scroll_to_me(Some(egui::Align::Center));
                    dialog.reveal = false;
                }
                if response.clicked() {
                    chosen = Some(u32::from(line.id));
                }
            }
        });
    if let Some(line) = chosen {
        state.cue_line = line;
        dialog.error = None;
    }
}

fn effect_list(ui: &mut egui::Ui, state: &mut ParticlesState, dialog: &mut AssignDialog) {
    widgets::pane_header(ui, Some(Icon::Sparkles), "Effect", None);
    ui.add(
        crate::ui::widgets::line_edit(&mut dialog.effect_search)
            .desired_width(f32::INFINITY)
            .hint_text("find an effect"),
    );
    let needle = dialog.effect_search.trim().to_lowercase();
    let chosen_now = state.chosen_effect();
    let mut chosen = None;
    egui::ScrollArea::vertical()
        .id_salt("effects-assign-effects")
        .max_height(LIST_HEIGHT)
        .min_scrolled_height(LIST_HEIGHT)
        .auto_shrink([false, false])
        .show(ui, |ui| {
            for (name, source) in state.effect_choices(&needle, MAX_SHIPPED) {
                let selected = chosen_now.as_deref() == Some(name.as_str());
                let text = format!("{name}  \u{b7}  {source}");
                let row = ListRow {
                    selected,
                    tooltip: Some(&text),
                    ..ListRow::new(&text)
                };
                let id = egui::Id::unique(("effects-assign-effect", &name));
                if widgets::list_row(ui, id, row).clicked() {
                    chosen = Some(name);
                }
            }
        });
    if let Some(name) = chosen {
        state.cue_effect = Some(name);
        dialog.error = None;
    }
}
