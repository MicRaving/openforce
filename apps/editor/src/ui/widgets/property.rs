// SPDX-License-Identifier: GPL-3.0-or-later
//! Property rows: label, value, glossary meaning, reset and the value it was.

use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::glossary;

/// One property's shared state. `was` is present only while the value differs from its baseline.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PropertyState {
    pub was: Option<String>,
}

impl PropertyState {
    /// Compare the displayed current and baseline values. Equal values are not marked changed.
    pub fn new(current: &str, baseline: Option<&str>) -> Self {
        let was = baseline
            .filter(|was| *was != current)
            .map(ToOwned::to_owned);
        Self { was }
    }

    /// Whether the row shows the amber changed treatment and a reset arrow.
    pub const fn changed(&self) -> bool {
        self.was.is_some()
    }
}

/// How a property row owns its value field.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PropertyField {
    /// The caller's widget draws the one field; the row paints no frame around it.
    Widget,
    /// A value with no widget: the row paints the one read-only field.
    ReadOnly,
}

impl PropertyField {
    /// Whether the row paints the field itself (only a read-only row does).
    pub const fn paints_outer_frame(self) -> bool {
        matches!(self, PropertyField::ReadOnly)
    }
}

/// What a property row did this frame.
#[derive(Clone, Copy, Debug)]
pub struct PropertyResponse<R> {
    /// Whatever the caller's value widget returned.
    pub value: R,
    /// The reset arrow was pressed.
    pub reset: bool,
    /// The value field's rectangle, shared by every row in a column.
    pub value_rect: egui::Rect,
}

/// A property row with a fixed label column, a flexible value cell and an 18-point reset slot.
///
/// `meaning` is a glossary key (preferred) or `None`; `fallback` covers one-off controls. The
/// caller owns the value widget and the baseline, so this does not change any editing workflow.
pub fn property_row<R: Default>(
    ui: &mut egui::Ui,
    label: &str,
    state: &PropertyState,
    field: PropertyField,
    meaning: Option<&str>,
    fallback: &str,
    add_value: impl FnOnce(&mut egui::Ui) -> R,
) -> PropertyResponse<R> {
    let theme = style::theme(ui.ctx());
    const LABEL_WIDTH: f32 = style::PROPERTY_LABEL;
    const RESET_WIDTH: f32 = style::PROPERTY_RESET;
    let row_width = ui.available_width();
    let value_width = (row_width - LABEL_WIDTH - RESET_WIDTH - 2.0 * style::SPACE_2).max(48.0);
    let mut reset = false;
    let mut value = None;
    let mut value_rect = egui::Rect::NOTHING;
    ui.horizontal(|ui| {
        // The row owns the full shared column. Without this, egui may size each horizontal child
        // to its own contents and the right edge grows from row to row.
        ui.set_width(row_width);
        ui.spacing_mut().item_spacing = egui::vec2(style::SPACE_2, 0.0);
        let (label_rect, label_response) =
            ui.allocate_exact_size(egui::vec2(LABEL_WIDTH, style::ROW), egui::Sense::hover());
        let mut label_ui = ui.new_child(egui::UiBuilder::new().max_rect(label_rect));
        label_ui.add(egui::Label::new(egui::RichText::new(label).color(theme.dim)).truncate());
        let tip = meaning.and_then(glossary::meaning).unwrap_or(fallback);
        if !tip.is_empty() {
            label_response.on_hover_text(tip);
        }

        // Allocate the field itself, rather than letting a content-sized Frame choose its width.
        let (field_rect, _) = ui.allocate_exact_size(
            egui::vec2(value_width, style::PROPERTY_VALUE),
            egui::Sense::hover(),
        );
        value_rect = field_rect;
        if field.paints_outer_frame() {
            let fill = if state.changed() {
                theme.accent_bg
            } else {
                theme.bg0
            };
            let stroke = egui::Stroke::new(
                1.0,
                if state.changed() {
                    theme.accent_dark
                } else {
                    theme.line_strong
                },
            );
            ui.painter().rect_filled(
                field_rect,
                egui::CornerRadius::same(style::RADIUS_ROW),
                fill,
            );
            ui.painter().rect_stroke(
                field_rect,
                egui::CornerRadius::same(style::RADIUS_ROW),
                stroke,
                egui::StrokeKind::Inside,
            );
        }
        let inner = if field.paints_outer_frame() {
            field_rect.shrink2(egui::vec2(style::SPACE_2, 1.0))
        } else {
            field_rect
        };
        let mut field_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(inner)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        if matches!(field, PropertyField::Widget) {
            let fill = if state.changed() {
                theme.accent_bg
            } else {
                theme.bg0
            };
            let stroke = if state.changed() {
                theme.accent_dark
            } else {
                theme.line_strong
            };
            let visuals = field_ui.visuals_mut();
            visuals.extreme_bg_color = fill;
            visuals.text_edit_bg_color = Some(fill);
            visuals.widgets.inactive.bg_fill = fill;
            visuals.widgets.inactive.weak_bg_fill = fill;
            visuals.widgets.inactive.bg_stroke = egui::Stroke::new(1.0, stroke);
            visuals.widgets.hovered.bg_fill = theme.bg2;
            visuals.widgets.hovered.weak_bg_fill = theme.bg2;
            visuals.widgets.hovered.bg_stroke = egui::Stroke::new(1.0, theme.line_strong);
            visuals.widgets.active.bg_fill = theme.accent_bg;
            visuals.widgets.active.weak_bg_fill = theme.accent_bg;
            visuals.widgets.active.bg_stroke = egui::Stroke::new(1.0, theme.accent);
            field_ui.spacing_mut().interact_size = egui::vec2(value_width, style::PROPERTY_VALUE);
            field_ui.spacing_mut().text_edit_width = value_width;
        }
        if matches!(field, PropertyField::Widget) {
            field_ui.horizontal(|ui| {
                value = Some(add_value(ui));
            });
        } else {
            // The read-only text goes straight into the field's own centred layout: a nested row
            // would start at its top and sit a few points below the label and the other values.
            value = Some(add_value(&mut field_ui));
        }
        if let Some(was) = &state.was {
            let galley = ui.painter().layout_no_wrap(
                format!("was {was}"),
                egui::FontId::proportional(style::SMALL),
                theme.mute,
            );
            let pos = egui::pos2(
                field_rect.right() - style::SPACE_2 - galley.size().x,
                field_rect.center().y - galley.size().y * 0.5,
            );
            ui.painter().galley(pos, galley, theme.mute);
        }

        // Reset always owns the same fixed slot, changed or not.
        let (reset_rect, reset_response) = ui.allocate_exact_size(
            egui::vec2(RESET_WIDTH, style::PROPERTY_VALUE),
            if state.changed() {
                egui::Sense::click()
            } else {
                egui::Sense::hover()
            },
        );
        if state.changed() {
            let glyph = Icon::Undo.rich(style::ICON_SMALL, theme.accent);
            let galley = ui.painter().layout_no_wrap(
                glyph.text().to_owned(),
                egui::FontId::proportional(style::ICON_SMALL),
                theme.accent,
            );
            ui.painter().galley(
                reset_rect.center() - galley.size() * 0.5,
                galley,
                theme.accent,
            );
            reset = reset_response
                .on_hover_text("Reset to the baseline value")
                .clicked();
        }
    });
    PropertyResponse {
        value: value.unwrap_or_default(),
        reset,
        value_rect,
    }
}

/// A read-only property row. Returns whether reset was pressed.
pub fn property_value(
    ui: &mut egui::Ui,
    label: &str,
    value: &str,
    state: &PropertyState,
    meaning: Option<&str>,
    fallback: &str,
) -> bool {
    property_row(
        ui,
        label,
        state,
        PropertyField::ReadOnly,
        meaning,
        fallback,
        |ui| {
            ui.add(egui::Label::new(value).truncate());
        },
    )
    .reset
}

/// A read-only property whose value is never cut: the same label column and field, and a value
/// longer than the column wraps while the field grows with it (a file name, a sentence).
pub fn property_wrapped(ui: &mut egui::Ui, label: &str, value: &str, meaning: &str) {
    let theme = style::theme(ui.ctx());
    ui.horizontal_top(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(style::SPACE_2, 0.0);
        let (label_rect, label_response) = ui.allocate_exact_size(
            egui::vec2(WRAPPED_LABEL, style::PROPERTY_VALUE),
            egui::Sense::hover(),
        );
        let mut label_ui = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(label_rect)
                .layout(egui::Layout::left_to_right(egui::Align::Center)),
        );
        label_ui.add(egui::Label::new(egui::RichText::new(label).color(theme.dim)).truncate());
        label_response.on_hover_text(meaning);
        let width = ui.available_width().max(48.0);
        egui::Frame::NONE
            .fill(theme.bg0)
            .stroke(egui::Stroke::new(1.0, theme.line_strong))
            .corner_radius(egui::CornerRadius::same(style::RADIUS_ROW))
            .inner_margin(egui::Margin::symmetric(style::SPACE_2 as i8, 5))
            .show(ui, |ui| {
                ui.set_width(width - 2.0 * style::SPACE_2 - 2.0);
                ui.set_min_height(style::PROPERTY_VALUE - 12.0);
                ui.add(egui::Label::new(value).wrap()).on_hover_text(value);
            });
    });
    ui.add_space(style::SPACE_1);
}

/// The label column of [`property_wrapped`]: narrower than [`style::PROPERTY_LABEL`], because
/// its labels are one word and the value needs the room.
const WRAPPED_LABEL: f32 = 72.0;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_a_different_baseline_marks_the_row_changed() {
        assert!(!PropertyState::new("350", Some("350")).changed());
        assert_eq!(
            PropertyState::new("350", Some("300")).was.as_deref(),
            Some("300")
        );
        assert!(!PropertyState::new("new", None).changed());
    }

    #[test]
    fn a_property_row_shows_its_value_and_reset_without_a_click() {
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            let response = property_row(
                ui,
                "Level",
                &PropertyState::new("30", Some("21")),
                PropertyField::Widget,
                Some("changed"),
                "",
                |ui| {
                    ui.label("30");
                },
            );
            assert!(!response.reset);
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty());
    }

    #[test]
    fn only_a_read_only_row_paints_the_field_around_its_value() {
        assert!(PropertyField::ReadOnly.paints_outer_frame());
        assert!(!PropertyField::Widget.paints_outer_frame());
    }

    #[test]
    fn every_value_field_shares_one_column() {
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(800.0, 600.0),
            )),
            ..egui::RawInput::default()
        };
        let mut rects = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            ui.set_width(420.0);
            let plain = PropertyState::new("385", Some("385"));
            let changed = PropertyState::new("999", Some("200"));
            rects.push(
                property_row(
                    ui,
                    "Hit points",
                    &plain,
                    PropertyField::Widget,
                    None,
                    "",
                    |ui| {
                        ui.label("385");
                    },
                )
                .value_rect,
            );
            let mut text = "999".to_owned();
            rects.push(
                property_row(
                    ui,
                    "Armour base",
                    &changed,
                    PropertyField::Widget,
                    None,
                    "",
                    |ui| {
                        ui.add(crate::ui::widgets::line_edit(&mut text).desired_width(80.0));
                    },
                )
                .value_rect,
            );
            rects.push(
                property_row(
                    ui,
                    "Experience",
                    &plain,
                    PropertyField::Widget,
                    None,
                    "",
                    |ui| {
                        ui.label("128");
                    },
                )
                .value_rect,
            );
        });
        output.textures_delta.clear();
        assert_eq!(rects.len(), 3);
        let first = rects[0];
        for rect in &rects[1..] {
            assert!((rect.left() - first.left()).abs() < 0.01);
            assert!((rect.right() - first.right()).abs() < 0.01);
            assert!((rect.width() - first.width()).abs() < 0.01);
        }
    }

    #[test]
    fn a_read_only_value_sits_on_the_fields_centre_line() {
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let mut field = egui::Rect::NOTHING;
        let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
            ui.set_width(420.0);
            field = property_row(
                ui,
                "Hit points",
                &PropertyState::new("385", None),
                PropertyField::ReadOnly,
                None,
                "",
                |ui| {
                    ui.label("385");
                },
            )
            .value_rect;
        });
        output.textures_delta.clear();
        let text = output
            .shapes
            .iter()
            .find_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) if text.galley.text() == "385" => {
                    Some(egui::Rect::from_min_size(text.pos, text.galley.size()))
                }
                _ => None,
            })
            .expect("the value is drawn");
        assert!(
            (text.center().y - field.center().y).abs() <= 1.0,
            "value centre {} against the field's {}",
            text.center().y,
            field.center().y
        );
    }

    #[test]
    fn a_changed_row_draws_more_than_an_unchanged_row() {
        fn shapes(state: &PropertyState) -> usize {
            let ctx = egui::Context::default();
            style::apply(&ctx);
            let mut output = ctx.run_ui(egui::RawInput::default(), |ui| {
                let _ = property_value(ui, "Armour", "350", state, Some("unit.armour"), "");
            });
            output.textures_delta.clear();
            output.shapes.len()
        }
        let unchanged = PropertyState::new("350", Some("350"));
        let changed = PropertyState::new("360", Some("350"));
        assert!(
            shapes(&changed) > shapes(&unchanged),
            "the reset arrow draws"
        );
    }
}
