// SPDX-License-Identifier: GPL-3.0-or-later
//! The Faction editor's Relations tab (UX-11): the directed diplomacy matrix (chunk 2023).
//!
//! A race names a diplomacy **faction** in its 2022 row; chunk 2023 holds one row per source
//! faction with a `FactionTarget` / `AggressionValue` cell per target (RACE-01-06, lookup
//! `0x0066d520`). The engine compares the sign of the value: negative hostile, zero neutral,
//! positive friendly. The matrix is **directed and asymmetric**, so the tab shows the faction's
//! own row (editable) and the cells other factions aim at it (read-only: those belong to the other
//! faction's row, and the checklist requires both directions to exist).
//!
//! `Faction::load` reads both lists; [`factions::set_relation`] writes one cell through the
//! document. The corpus uses -100 / 0 / 100, so the row offers those three presets beside the
//! free value.

use super::model::{Faction, RELATIONS};
use super::view::as_step;
use crate::dbedit::factions;
use crate::dbedit::model::TableDoc;
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, badge, BadgeTone, ButtonKind};

/// What the outgoing grid's value, meaning and preset columns take beside the target's name.
const OUTGOING_REST: f32 = 340.0;
/// The same for the incoming grid (value and meaning).
const INCOMING_REST: f32 = 150.0;

/// A target's name in a column of its own width: a long faction name ends in an ellipsis (the
/// hover text has it whole) and never pushes the grid past the pane's edge.
fn name_cell(ui: &mut egui::Ui, width: f32, name: &str, hover: &str) {
    ui.allocate_ui_with_layout(
        egui::vec2(width, style::ROW),
        egui::Layout::left_to_right(egui::Align::Center),
        |ui| {
            ui.set_width(width);
            ui.add(egui::Label::new(name).truncate())
                .on_hover_text(hover);
        },
    );
}

/// The tab's own state.
#[derive(Default)]
pub struct RelationsState {
    /// A row to show in Game data (the shell switches tab).
    pub open_row: Option<(u16, i64)>,
}

/// Draw the Relations tab. Returns whether it changed a table.
pub fn show(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    faction: &Faction,
    state: &mut RelationsState,
    notice: &mut Option<(bool, String)>,
) -> bool {
    let theme = style::theme(ui.ctx());
    let mut edited = false;
    let hostile = faction
        .relations
        .iter()
        .filter(|cell| cell.value < 0)
        .count();
    let friendly = faction
        .relations
        .iter()
        .filter(|cell| cell.value > 0)
        .count();
    let neutral = faction.relations.len().saturating_sub(hostile + friendly);
    egui::ScrollArea::vertical()
        .id_salt("faction_relations")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.label(
                    egui::RichText::new("This faction's row (outgoing)")
                        .strong()
                        .color(theme.text),
                );
                badge(ui, BadgeTone::Error, &format!("{hostile} hostile"));
                badge(ui, BadgeTone::Neutral, &format!("{neutral} neutral"));
                badge(ui, BadgeTone::Ok, &format!("{friendly} friendly"));
                if widgets::button(
                    ui,
                    ButtonKind::Ghost,
                    Some(Icon::Database),
                    "Open cells in Game data",
                    true,
                    "show chunk 2023's row of this faction in Game data",
                )
                .clicked()
                {
                    state.open_row = Some((RELATIONS, i64::from(faction.faction)));
                }
            });
            ui.label(
                egui::RichText::new(
                    "The engine compares the sign: negative is hostile, zero neutral and positive \
                     friendly (0x0066d520, RACE-01-06). The corpus uses -100, 0 and 100.",
                )
                .small()
                .color(theme.mute),
            );
            ui.add_space(style::SPACE_2);
            if faction.relations.is_empty() {
                ui.label(
                    egui::RichText::new(
                        "This faction has no relation row: the checklist's Relations row names \
                         it (chunk 2023).",
                    )
                    .small()
                    .color(theme.error),
                );
            }
            let outgoing_name = (ui.available_width() - OUTGOING_REST).max(90.0);
            egui::Grid::new("faction_relation_grid")
                .num_columns(4)
                .striped(true)
                .spacing([12.0, 5.0])
                .show(ui, |ui| {
                    ui.label(egui::RichText::new("Target").small().color(theme.mute));
                    ui.label(egui::RichText::new("Value").small().color(theme.mute));
                    ui.label(egui::RichText::new("Meaning").small().color(theme.mute));
                    ui.label(egui::RichText::new("Preset").small().color(theme.mute));
                    ui.end_row();
                    for cell in &faction.relations {
                        let label = factions::faction_label(doc, u16::from(cell.target));
                        let hover = format!(
                            "{label}: FactionTarget {} of chunk 2023, the cell (this faction, \
                             target)",
                            cell.target
                        );
                        name_cell(ui, outgoing_name, &label, &hover);
                        let mut value = i32::from(cell.value);
                        if ui
                            .add(
                                egui::DragValue::new(&mut value)
                                    .range(-128..=127)
                                    .speed(1.0),
                            )
                            .on_hover_text("AggressionValue (i8): the engine reads its sign")
                            .changed()
                        {
                            if let Ok(value) = i8::try_from(value) {
                                match set_cell(doc, faction, cell.target, value) {
                                    Ok(()) => edited = true,
                                    Err(e) => *notice = Some((true, e)),
                                }
                            }
                        }
                        ui.label(factions::relation_word(cell.value))
                            .on_hover_text("what the sign means to the engine");
                        ui.horizontal(|ui| {
                            for (word, value) in
                                [("Hostile", -100i8), ("Neutral", 0), ("Friendly", 100)]
                            {
                                let selected = if value < 0 {
                                    cell.value < 0
                                } else if value == 0 {
                                    cell.value == 0
                                } else {
                                    cell.value > 0
                                };
                                if widgets::chip(ui, word, selected)
                                    .on_hover_text(format!("set the cell to {value}"))
                                    .clicked()
                                    && cell.value != value
                                {
                                    match set_cell(doc, faction, cell.target, value) {
                                        Ok(()) => edited = true,
                                        Err(e) => *notice = Some((true, e)),
                                    }
                                }
                            }
                        });
                        ui.end_row();
                    }
                });

            ui.add_space(style::SPACE_4);
            ui.label(
                egui::RichText::new("Aimed at this faction (incoming, read-only)")
                    .strong()
                    .color(theme.text),
            );
            ui.label(
                egui::RichText::new(
                    "The matrix is directed: these cells belong to the other faction's row, so \
                     they are changed there.",
                )
                .small()
                .color(theme.mute),
            );
            if faction.incoming_relations.is_empty() {
                ui.label(
                    egui::RichText::new(
                        "No other faction names this one; the checklist's Relations row wants a \
                         cell to and from every faction.",
                    )
                    .small()
                    .color(theme.warn),
                );
            } else {
                let incoming_name = (ui.available_width() - INCOMING_REST).max(90.0);
                egui::Grid::new("faction_incoming_relations")
                    .num_columns(3)
                    .striped(true)
                    .spacing([12.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("From").small().color(theme.mute));
                        ui.label(egui::RichText::new("Value").small().color(theme.mute));
                        ui.label(egui::RichText::new("Meaning").small().color(theme.mute));
                        ui.end_row();
                        for cell in &faction.incoming_relations {
                            let label = factions::faction_label(doc, u16::from(cell.target));
                            name_cell(ui, incoming_name, &label, &label);
                            ui.label(cell.value.to_string());
                            ui.label(factions::relation_word(cell.value));
                            ui.end_row();
                        }
                    });
            }
        });
    edited
}

/// Set one relation cell as **one** named history step (the other direction belongs to the other
/// faction's row and is never touched).
fn set_cell(doc: &mut TableDoc, faction: &Faction, target: u8, value: i8) -> Result<(), String> {
    let name = format!(
        "{}: relations with {} = {}",
        faction.name,
        factions::faction_label(doc, u16::from(target)),
        factions::relation_word(value)
    );
    as_step(doc, name, |doc| {
        factions::set_relation(doc, faction.faction, target, value)
    })
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
    use super::*;
    use std::path::PathBuf;

    fn document() -> Option<TableDoc> {
        let install = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)?;
        TableDoc::load_install(&install).ok()
    }

    #[test]
    fn a_cell_is_written_and_the_other_direction_is_left_alone() {
        let Some(mut doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let faction = Faction::load(&doc, 1).unwrap();
        let cell = faction.relations.first().copied().unwrap();
        let incoming_before: Vec<(u8, i8)> = faction
            .incoming_relations
            .iter()
            .map(|cell| (cell.target, cell.value))
            .collect();
        factions::set_relation(&mut doc, faction.faction, cell.target, 100).unwrap();
        let after = Faction::load(&doc, 1).unwrap();
        assert_eq!(
            after
                .relations
                .iter()
                .find(|row| row.target == cell.target)
                .map(|row| row.value),
            Some(100)
        );
        let incoming_after: Vec<(u8, i8)> = after
            .incoming_relations
            .iter()
            .map(|cell| (cell.target, cell.value))
            .collect();
        assert_eq!(incoming_before, incoming_after);
    }

    #[test]
    fn a_cell_change_is_one_named_faction_step() {
        let Some(mut doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let faction = Faction::load(&doc, 1).unwrap();
        let cell = faction.relations.first().copied().unwrap();
        let _ = doc.take_steps();
        set_cell(&mut doc, &faction, cell.target, 100).unwrap();
        let steps = doc.take_steps();
        assert_eq!(steps.len(), 1, "one edit, one step");
        assert_eq!(steps[0].owner(), crate::ui::history::Owner::Faction);
        assert!(
            steps[0].name().contains("relations with"),
            "{}",
            steps[0].name()
        );
        assert!(steps[0].name().ends_with("friendly"), "{}", steps[0].name());
        // A refused cell (no row for that target) notes nothing.
        let unknown = (1..=255u8)
            .find(|target| !faction.relations.iter().any(|cell| cell.target == *target))
            .unwrap();
        assert!(set_cell(&mut doc, &faction, unknown, 0).is_err());
        assert!(doc.take_steps().is_empty());
    }

    #[test]
    fn the_tab_draws_the_matrix() {
        let Some(mut doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let faction = Faction::load(&doc, 1).unwrap();
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 900.0),
            )),
            ..egui::RawInput::default()
        };
        let mut state = RelationsState::default();
        let mut notice = None;
        let mut output = ctx.run_ui(input, |ui| {
            let edited = show(ui, &mut doc, &faction, &mut state, &mut notice);
            assert!(!edited);
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty());
        assert!(!faction.relations.is_empty());
    }
}
