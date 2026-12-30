// SPDX-License-Identifier: GPL-3.0-or-later
//! The Game data catalogue's panes (UX-14): one search, the kind chips, the filters, the list,
//! the details with **Set for all** and **Compare**, and the inspector with **Used by** and
//! **My changes**.
//!
//! ```text
//!  ┌ Catalogue ──────────────┬ <name> ─────────────────────────────┬ Inspector ───────────────┐
//!  │ search every kind       │ [3 selected · Set for all …]        │ preview                  │
//!  │ Units Heroes Buildings… │ Compare · Used by · My changes      │ Used by                  │
//!  │ Placed · Changed · Race │ the row's details (dbedit::details) │ My changes               │
//!  │ the row list            │                                     │                          │
//!  └─────────────────────────┴─────────────────────────────────────┴──────────────────────────┘
//! ```
//!
//! The state, the document and the steps are [`crate::dbedit::data`]'s; this module only draws
//! and answers. The Spells chip shows the rich spell editor ([`crate::spells::show`]) until UX-16
//! gives Spells its own rail view, so the chip strip stays above it.

use std::collections::BTreeMap;

use super::data::{Chip, DataState, PickMode};
use super::details::KindTables;
use super::model::FieldView;
use super::{details, display, simple, usedby};
use crate::catalog::{CategorySummary, Entry, Kind, PlacedSet};
use crate::preview;
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, BadgeTone, ListRow};
use serde_json::Value;

/// One property row's value as a person reads it: a reference by name, a stored time in seconds,
/// everything else as the table stores it.
fn shown_value(
    doc: &super::model::TableDoc,
    chunk: u16,
    field: &FieldView,
    value: &Value,
) -> String {
    if let Some(target) = field.reference {
        if let Some(id) = value.as_i64().filter(|id| *id != 0) {
            let name = doc.display_name(target, id);
            return if name.trim().is_empty() {
                id.to_string()
            } else {
                name
            };
        }
    }
    if simple::is_milliseconds(chunk, field.name) {
        return simple::seconds_text(value.as_i64().unwrap_or(0));
    }
    details::display_value(value)
}

/// The icon a kind shows when its row has no shipped picture.
fn kind_icon(kind: Kind) -> Icon {
    match kind {
        Kind::Buildings => Icon::Building,
        Kind::Units => Icon::Unit,
        Kind::Objects => Icon::Monument,
        Kind::Items => Icon::Item,
        Kind::Spells => Icon::Spell,
    }
}

/// Draw the catalogue. `true` when this frame changed the tables.
pub(crate) fn show(ui: &mut egui::Ui, state: &mut DataState, placed: Option<&PlacedSet>) -> bool {
    if state.kind() == Kind::Spells {
        // The rich spell editor keeps its own list, search and save (UX-16 moves it to the rail).
        chips(ui, state);
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(
                    "The spell editor: spell lines, their levels, effect cues and hooks. The \
                     catalogue's other kinds are one chip away.",
                )
                .small()
                .color(style::theme(ui.ctx()).mute),
            );
        });
        ui.separator();
        crate::spells::show(ui, state.spells_mut());
        return false;
    }
    let theme = style::theme(ui.ctx());
    let area = ui.available_rect_before_wrap();
    if area.width() < 720.0 || area.height() < 240.0 {
        // A small window: the pane widths would leave nothing for the details.
        return show_stacked(ui, state, placed);
    }
    let left_width = 320.0_f32.min(area.width() * 0.40);
    let right_width = 300.0_f32.min(area.width() * 0.30);
    let gap = 10.0;
    let centre_width = (area.width() - left_width - right_width - 2.0 * gap).max(280.0);
    let left = egui::Rect::from_min_size(area.min, egui::vec2(left_width, area.height()));
    let centre = egui::Rect::from_min_size(
        egui::pos2(left.right() + gap, area.top()),
        egui::vec2(centre_width, area.height()),
    );
    let right = egui::Rect::from_min_size(
        egui::pos2(centre.right() + gap, area.top()),
        egui::vec2(
            (area.right() - centre.right() - gap).max(220.0),
            area.height(),
        ),
    );

    // The two pane edges, drawn before the bodies so a body's own frame can paint over them.
    for x in [left.right() + gap * 0.5, centre.right() + gap * 0.5] {
        ui.painter().line_segment(
            [egui::pos2(x, area.top()), egui::pos2(x, area.bottom())],
            egui::Stroke::new(1.0, theme.line),
        );
    }

    let mut edited = false;
    {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(left)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        edited |= left_pane(&mut child, state, placed);
    }
    {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(centre)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        edited |= centre_pane(&mut child, state);
    }
    {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(right)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        edited |= inspector_pane(&mut child, state, placed);
    }
    ui.advance_cursor_after_rect(area);
    edited
}

/// The compact form (a window narrower than three panes): the list on the left, the values over
/// the inspector on the right, so nothing is dropped when the window is small.
fn show_stacked(ui: &mut egui::Ui, state: &mut DataState, placed: Option<&PlacedSet>) -> bool {
    let theme = style::theme(ui.ctx());
    let area = ui.available_rect_before_wrap();
    let left_width = (area.width() * 0.44).clamp(220.0, 320.0);
    let gap = 8.0;
    let left = egui::Rect::from_min_size(area.min, egui::vec2(left_width, area.height()));
    let right = egui::Rect::from_min_max(egui::pos2(left.right() + gap, area.top()), area.max);
    let body_height = (right.height() * 0.58).max(120.0);
    let centre = egui::Rect::from_min_size(right.min, egui::vec2(right.width(), body_height));
    let below =
        egui::Rect::from_min_max(egui::pos2(right.left(), centre.bottom() + gap), right.max);
    ui.painter().line_segment(
        [
            egui::pos2(left.right() + gap * 0.5, area.top()),
            egui::pos2(left.right() + gap * 0.5, area.bottom()),
        ],
        egui::Stroke::new(1.0, theme.line),
    );
    let mut edited = false;
    {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(left)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        edited |= left_pane(&mut child, state, placed);
    }
    {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(centre)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        edited |= centre_pane(&mut child, state);
    }
    {
        let mut child = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(below)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        edited |= inspector_pane(&mut child, state, placed);
    }
    ui.advance_cursor_after_rect(area);
    edited
}

/// The kind chips: the five kinds, with Heroes as the Units kind narrowed to the hero role.
fn chips(ui: &mut egui::Ui, state: &mut DataState) {
    let counts = state.catalog.catalog().counts();
    let heroes = state
        .catalog
        .catalog()
        .categories(Kind::Units)
        .iter()
        .find(|summary| summary.category.id == "role:hero")
        .map_or(0, |summary| summary.count);
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(style::SPACE_1, style::SPACE_1);
        for (index, chip) in Chip::ALL.iter().enumerate() {
            let count = if chip.preset.is_some() {
                heroes
            } else {
                counts.get(&chip.kind).copied().unwrap_or(0)
            };
            let label = format!("{} {count}", chip.title);
            if widgets::chip(ui, &label, state.chip == index).clicked() {
                state.show_chip(index);
            }
        }
    });
}

/// The catalogue's left pane: the one search, the chips, the filters and the row list.
fn left_pane(ui: &mut egui::Ui, state: &mut DataState, placed: Option<&PlacedSet>) -> bool {
    let kind = state.kind();
    let visible = visible_entries(state, placed);
    let total = state.catalog.catalog().entries(kind).len();
    let caption = format!("{} of {total}", visible.len());
    widgets::pane_header(
        ui,
        Some(Icon::Database),
        "Catalogue",
        Some(caption.as_str()),
    );
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(
            style::SPACE_3 as i8,
            style::SPACE_2 as i8,
        ))
        .show(ui, |ui| {
            search_row(ui, state);
            chips(ui, state);
            filter_row(ui, state, placed);
            if let Some((is_error, text)) = &state.notice {
                let theme = style::theme(ui.ctx());
                ui.colored_label(
                    if *is_error { theme.error } else { theme.ok },
                    egui::RichText::new(text.as_str()).small(),
                );
            }
        });
    ui.separator();
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(format!(
                "{} of {total} {}",
                visible.len(),
                kind.title().to_lowercase()
            ))
            .small()
            .color(style::theme(ui.ctx()).mute),
        );
        ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
            ui.label(
                egui::RichText::new("Ctrl+click selects several")
                    .small()
                    .color(style::theme(ui.ctx()).mute),
            );
        });
    });
    other_kinds(ui, state);
    row_list(ui, state, &visible, kind)
}

/// The one search field; the whole catalogue (all kinds) is reachable from it.
fn search_row(ui: &mut egui::Ui, state: &mut DataState) {
    ui.horizontal(|ui| {
        let response = widgets::search_field(
            ui,
            &mut state.catalog.filter_mut().search,
            "Search every kind: name, id or category",
        );
        response.on_hover_text(
            "One search: every word must occur in the row's name, id, subtitle or a category \
             (case-insensitive). The kind chips below narrow the list; hits in other kinds are \
             listed under it.",
        );
    });
}

/// "Placed on this map", "Changed by me" and one menu per category group of the chip's kind.
fn filter_row(ui: &mut egui::Ui, state: &mut DataState, placed: Option<&PlacedSet>) {
    ui.horizontal_wrapped(|ui| {
        ui.spacing_mut().item_spacing = egui::vec2(style::SPACE_1, style::SPACE_1);
        if let Some(set) = placed {
            let on = state.catalog.filter().placed_only;
            if widgets::chip(ui, "Placed on this map", on)
                .on_hover_text(format!(
                    "only the rows this map places ({} placed type{})",
                    set.len(),
                    crate::ui::widgets::plural_suffix(set.len())
                ))
                .clicked()
            {
                state.catalog.filter_mut().placed_only = !on;
            }
        } else {
            state.catalog.filter_mut().placed_only = false;
        }
        let changed = state.changed_rows(state.kind());
        let on = state.changed_only;
        if widgets::chip(ui, &format!("Changed by me {changed}"), on)
            .on_hover_text("only the rows you changed in this project; their values are amber")
            .clicked()
        {
            state.changed_only = !on;
        }
        category_filters(ui, state);
        let has_filter = !state.catalog.filter().chosen.is_empty()
            || state.changed_only
            || !state.catalog.filter().search.trim().is_empty();
        if has_filter
            && ui
                .small_button("clear filters")
                .on_hover_text("show every row of this kind again")
                .clicked()
        {
            state.catalog.filter_mut().chosen.clear();
            state.catalog.filter_mut().search.clear();
            state.changed_only = false;
        }
    });
}

/// One menu per category group (Race, Role, Kind, School, ...), with the entry counts.
fn category_filters(ui: &mut egui::Ui, state: &mut DataState) {
    let kind = state.kind();
    let summaries: Vec<CategorySummary> = state.catalog.catalog().categories(kind).to_vec();
    let mut groups: BTreeMap<&'static str, Vec<CategorySummary>> = BTreeMap::new();
    for summary in summaries {
        groups
            .entry(summary.category.group)
            .or_default()
            .push(summary);
    }
    let preset = state.chip().preset;
    let chosen: Vec<String> = state.catalog.filter().chosen.iter().cloned().collect();
    let mut toggles: Vec<(String, bool)> = Vec::new();
    for (group, items) in groups {
        // The Heroes chip already forces the role: no second role menu.
        if preset.is_some_and(|id| crate::catalog::Filter::group_of(id) == group) {
            continue;
        }
        let active = chosen
            .iter()
            .filter(|id| crate::catalog::Filter::group_of(id) == group)
            .count();
        let label = if active == 0 {
            group.to_string()
        } else {
            format!("{group} {active}")
        };
        ui.menu_button(label, |ui| {
            for summary in &items {
                let mut on = chosen.contains(&summary.category.id);
                let text = format!("{} ({})", summary.category.label, summary.count);
                let checkbox = ui.checkbox(&mut on, text);
                // The data's own label behind the display name (EDAUD-42).
                let checkbox = match &summary.category.raw {
                    Some(raw) => checkbox.on_hover_text(format!("the data's race row: {raw}")),
                    None => checkbox,
                };
                if checkbox.changed() {
                    toggles.push((summary.category.id.clone(), on));
                }
            }
            if !chosen.is_empty() && ui.button("Clear this kind's categories").clicked() {
                for summary in &items {
                    toggles.push((summary.category.id.clone(), false));
                }
                ui.close();
            }
        })
        .response
        .on_hover_text(format!(
            "filter by {group}: several chosen labels of one group are alternatives"
        ));
    }
    if !toggles.is_empty() {
        let filter = state.catalog.filter_mut();
        for (id, on) in toggles {
            if on {
                filter.chosen.insert(id);
            } else {
                filter.chosen.remove(&id);
            }
        }
    }
}

/// The search's hits in the other kinds: one chip per kind, a click opens that kind.
fn other_kinds(ui: &mut egui::Ui, state: &mut DataState) {
    let search = state.catalog.filter().search.trim().to_string();
    if search.is_empty() {
        return;
    }
    let kind = state.kind();
    let mut text_only = state.catalog.filter().clone();
    text_only.chosen.clear();
    text_only.placed_only = false;
    let mut hits: Vec<(Kind, usize)> = Vec::new();
    for candidate in Kind::ALL {
        if candidate == kind {
            continue;
        }
        let count = state
            .catalog
            .catalog()
            .entries(candidate)
            .iter()
            .filter(|entry| text_only.matches_text(entry))
            .count();
        if count > 0 {
            hits.push((candidate, count));
        }
    }
    if hits.is_empty() {
        return;
    }
    let mut open = None;
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new("Also in")
                .small()
                .color(style::theme(ui.ctx()).mute),
        );
        for (kind, count) in hits {
            if widgets::chip(ui, &format!("{} {count}", kind.title()), false)
                .on_hover_text(format!(
                    "show this search's {} matches",
                    kind.title().to_lowercase()
                ))
                .clicked()
            {
                open = Some(kind);
            }
        }
    });
    if let Some(kind) = open {
        state.show_chip(Chip::of_kind(kind));
    }
}

/// The entries the left pane lists: the chip's kind and preset, the one search, the filters and
/// (with the "Changed by me" chip on) the author's edits.
fn visible_entries(state: &DataState, placed: Option<&PlacedSet>) -> Vec<Entry> {
    let kind = state.kind();
    let filter = state.catalog.filter().clone();
    let preset = state.chip().preset;
    let changed_only = state.changed_only;
    let doc = state.dbedit.doc.as_ref();
    state
        .catalog
        .catalog()
        .entries(kind)
        .iter()
        .filter(|entry| filter.matches_on(entry, placed))
        .filter(|entry| preset.is_none_or(|id| entry.has_category(id)))
        .filter(|entry| {
            !changed_only
                || doc.is_some_and(|doc| doc.is_changed(kind.chunk(), i64::from(entry.id)))
        })
        .cloned()
        .collect()
}

/// The row list with its multi-select clicks.
fn row_list(ui: &mut egui::Ui, state: &mut DataState, visible: &[Entry], kind: Kind) -> bool {
    if visible.is_empty() {
        ui.add_space(style::SPACE_4);
        ui.label(
            egui::RichText::new("Nothing matches. Clear the search or a filter to see the kind.")
                .small()
                .color(style::theme(ui.ctx()).mute),
        );
        return false;
    }
    let ids: Vec<u16> = visible.iter().map(|entry| entry.id).collect();
    let mut picked = None;
    let reveal = state.reveal.take().map(|(id, _)| id);
    // Every catalogue row shows a subtitle, so each is the same fixed height and the list can be
    // virtualised: only the rows in the viewport are laid out (a kind of thousands stays cheap).
    let row_height = style::ROW_THUMB;
    let mut area = egui::ScrollArea::vertical()
        .id_salt(("catalogue-list", kind.key()))
        .auto_shrink([false, false]);
    if let Some(index) = reveal.and_then(|id| visible.iter().position(|entry| entry.id == id)) {
        // The jump sets the offset itself: the row's top, less half of the room under the header.
        let pitch = row_height + ui.spacing().item_spacing.y;
        let centred = index as f32 * pitch - (ui.available_height() - row_height) * 0.5;
        area = area.vertical_scroll_offset(centred.max(0.0));
    }
    area.show_rows(ui, row_height, visible.len(), |ui, range| {
        for entry in range.filter_map(|i| visible.get(i)) {
            let changed = state
                .dbedit
                .doc
                .as_ref()
                .is_some_and(|doc| doc.is_changed(kind.chunk(), i64::from(entry.id)));
            let selected = state.chosen.contains(&entry.id);
            // Only a row the scroll viewport shows asks for its picture: a kind with
            // thousands of rows would otherwise queue thousands of decodes.
            let texture = state.catalog.texture_for(ui.ctx(), &entry.icon);
            let tip = format!(
                "{} {} - Ctrl+click selects several; Shift+click takes the range",
                kind.singular(),
                entry.id
            );
            let row = ListRow {
                icon: texture.is_none().then(|| kind_icon(kind)),
                thumbnail: texture.as_ref().map(|texture| texture.id()),
                title: &entry.name,
                subtitle: Some(&entry.subtitle),
                selected,
                badge: changed.then_some(("changed", BadgeTone::Accent)),
                tooltip: Some(&tip),
            };
            let row_id = egui::Id::unique(("catalogue-row", kind.key(), entry.id));
            let response = widgets::list_row(ui, row_id, row);
            if response.clicked() {
                let mode = click_mode(ui);
                picked = Some((entry.id, mode));
            }
        }
    });
    if let Some((id, mode)) = picked {
        state.pick(id, mode, &ids);
    }
    false
}

/// What the frame's modifiers say a click means.
fn click_mode(ui: &egui::Ui) -> PickMode {
    ui.input(|input| {
        if input.modifiers.shift {
            PickMode::Range
        } else if input.modifiers.ctrl || input.modifiers.command {
            PickMode::Toggle
        } else {
            PickMode::Replace
        }
    })
}

/// The selected row's pane: the bulk bar, the Compare switch and the details or the comparison.
fn centre_pane(ui: &mut egui::Ui, state: &mut DataState) -> bool {
    let mut edited = false;
    if state.chosen.len() >= 2 {
        edited |= bulk_bar(ui, state);
    }
    let theme = style::theme(ui.ctx());
    ui.horizontal_wrapped(|ui| {
        let used = if state.selected.is_some() {
            super::usedby::listed(&state.used_by())
        } else {
            0
        };
        let changes = state.changed_fields_of_selection();
        if widgets::chip(ui, "Compare with original", state.compare)
            .on_hover_text("the game's value beside yours, with a reset per field")
            .clicked()
        {
            state.compare = !state.compare;
        }
        ui.label(
            egui::RichText::new(format!("used by {used}"))
                .small()
                .color(theme.mute),
        )
        .on_hover_text("the rows of other tables that name this one");
        ui.label(
            egui::RichText::new(format!("my changes {changes}"))
                .small()
                .color(if changes > 0 {
                    theme.accent
                } else {
                    theme.mute
                }),
        );
    });
    ui.separator();
    let Some(id) = state.selected else {
        ui.add_space(style::SPACE_4);
        ui.label(
            egui::RichText::new("Pick a row on the left to see and edit it.").color(theme.dim),
        );
        return edited;
    };
    if state.compare {
        edited |= compare_view(ui, state, id);
        return edited;
    }
    let kind = state.kind();
    let spec = state
        .catalog
        .catalog()
        .entry(kind, id)
        .map(|entry| entry.icon.clone());
    let texture = spec.as_ref().and_then(|spec| {
        if spec.is_empty() {
            None
        } else {
            state.catalog.texture_for(ui.ctx(), spec)
        }
    });
    state.dbedit.details().set_icon(texture);
    egui::ScrollArea::vertical()
        .id_salt(("catalogue-details", kind.key()))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.set_max_width(ui.available_width());
            edited |= details::entity_details(ui, &mut state.dbedit, kind, i64::from(id));
        });
    // The details can delete the row (a row the mod added): the selection goes with it.
    let still = state
        .dbedit
        .doc
        .as_ref()
        .is_some_and(|doc| doc.row_exists(kind.chunk(), i64::from(id)));
    if !still {
        state.chosen.remove(&id);
        state.selected = None;
    }
    edited
}

/// The multi-select bar: "Set for all", value and Apply, plus Reset selected.
fn bulk_bar(ui: &mut egui::Ui, state: &mut DataState) -> bool {
    let theme = style::theme(ui.ctx());
    let kind = state.kind();
    let chunk = kind.chunk();
    let mut edited = false;
    egui::Frame::NONE
        .fill(theme.bg2)
        .stroke(egui::Stroke::new(1.0, theme.line_strong))
        .corner_radius(egui::CornerRadius::same(style::RADIUS_LARGE))
        .inner_margin(egui::Margin::same(style::SPACE_2 as i8))
        .show(ui, |ui| {
            ui.horizontal_wrapped(|ui| {
                widgets::badge(
                    ui,
                    BadgeTone::Accent,
                    &format!("{} selected", state.chosen.len()),
                );
                ui.label(egui::RichText::new("Set for all").strong());
                let fields = state.bulk_fields();
                if state.bulk_field.is_none() {
                    state.bulk_field = state.default_bulk_field();
                    state.sync_bulk_value();
                }
                let current = state.bulk_field.map_or_else(
                    || "choose a field".to_string(),
                    |field| display::name(chunk, field),
                );
                let mut field = state.bulk_field;
                let mut changed_field = false;
                egui::ComboBox::from_id_salt("catalogue-bulk-field")
                    .selected_text(current)
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        for candidate in &fields {
                            let active = Some(*candidate) == field;
                            if ui
                                .add(egui::Button::selectable(
                                    active,
                                    display::name(chunk, candidate),
                                ))
                                .clicked()
                            {
                                field = Some(*candidate);
                                changed_field = true;
                                ui.close();
                            }
                        }
                    });
                if changed_field {
                    state.bulk_field = field;
                    state.sync_bulk_value();
                }
                ui.add(
                    crate::ui::widgets::line_edit(&mut state.bulk_text)
                        .desired_width(110.0)
                        .hint_text("value"),
                )
                .on_hover_text("the value every selected row gets, in the field's own kind");
                if ui
                    .add_enabled(
                        fields.iter().any(|field| Some(*field) == state.bulk_field),
                        egui::Button::new("Apply"),
                    )
                    .on_hover_text("set this field on every selected row, in one undo step")
                    .clicked()
                {
                    match state.bulk_apply() {
                        Ok(message) => {
                            state.notice = Some((false, message));
                            edited = true;
                        }
                        Err(e) => state.notice = Some((true, e)),
                    }
                }
                if ui
                    .add_enabled(
                        !state.chosen.is_empty(),
                        egui::Button::new("Reset selected"),
                    )
                    .on_hover_text(
                        "put every selected row back to the game's values, in one undo step",
                    )
                    .clicked()
                {
                    match state.bulk_reset() {
                        Ok(message) => {
                            state.notice = Some((false, message));
                            edited = true;
                        }
                        Err(e) => state.notice = Some((true, e)),
                    }
                }
                if ui
                    .small_button("Clear selection")
                    .on_hover_text("keep the list, drop the selection")
                    .clicked()
                {
                    state.chosen.clear();
                    state.selected = None;
                }
            });
        });
    ui.add_space(style::SPACE_1);
    let _ = edited;
    edited
}

/// The selected row's original beside its current values.
fn compare_view(ui: &mut egui::Ui, state: &mut DataState, id: u16) -> bool {
    let kind = state.kind();
    let chunk = kind.chunk();
    let Some(rows) = state
        .dbedit
        .doc
        .as_ref()
        .and_then(|doc| doc.view_row(chunk, i64::from(id)))
    else {
        ui.label("This row is not in the table.");
        return false;
    };
    let theme = style::theme(ui.ctx());
    let changed = rows.iter().filter(|field| field.changed).count();
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(format!(
                "{changed} field{} differ from the game's values",
                crate::ui::widgets::plural_suffix(changed)
            ))
            .small()
            .color(if changed > 0 { theme.accent } else { theme.ok }),
        );
        ui.checkbox(&mut state.compare_all, "Show every field")
            .on_hover_text("also list the fields you did not change");
    });
    let mut reset: Option<&'static str> = None;
    let mut shown = 0usize;
    egui::ScrollArea::vertical()
        .id_salt(("catalogue-compare", kind.key(), id))
        .auto_shrink([false, false])
        .show(ui, |ui| {
            egui::Grid::new(("catalogue-compare-grid", kind.key(), id))
                .num_columns(4)
                .striped(true)
                .spacing([style::SPACE_3, style::SPACE_1])
                .show(ui, |ui| {
                    for head in ["Field", "Original", "Mine", ""] {
                        ui.label(egui::RichText::new(head).small().color(theme.mute));
                    }
                    ui.end_row();
                    for field in &rows {
                        if !field.changed && !state.compare_all {
                            continue;
                        }
                        shown += 1;
                        ui.label(display::name(chunk, field.name))
                            .on_hover_text(display::tooltip(chunk, field.name, field.kind));
                        let doc = state.dbedit.doc.as_ref();
                        let original = field.baseline.as_ref().zip(doc).map_or_else(
                            || "(new row)".to_string(),
                            |(value, doc)| shown_value(doc, chunk, field, value),
                        );
                        ui.label(egui::RichText::new(original).color(theme.dim));
                        let mine = doc
                            .map(|doc| shown_value(doc, chunk, field, &field.value))
                            .unwrap_or_default();
                        ui.label(egui::RichText::new(mine).color(if field.changed {
                            theme.accent
                        } else {
                            theme.text
                        }));
                        if field.changed {
                            if ui
                                .small_button("reset")
                                .on_hover_text("put this field back to the game's value")
                                .clicked()
                            {
                                reset = Some(field.name);
                            }
                        } else {
                            ui.label("");
                        }
                        ui.end_row();
                    }
                });
            if shown == 0 {
                ui.add_space(style::SPACE_2);
                ui.label(
                    egui::RichText::new("This row is exactly as the game ships it.")
                        .small()
                        .color(style::theme(ui.ctx()).ok),
                );
            }
        });
    let mut edited = false;
    if let Some(field) = reset {
        if let Some(doc) = state.dbedit.doc.as_mut() {
            match doc.reset_field(chunk, i64::from(id), field) {
                Ok(()) => {
                    state.dbedit.bump();
                    edited = true;
                }
                Err(e) => state.notice = Some((true, e.to_string())),
            }
        }
    }
    edited
}

/// The right pane: the model, an item's icon, Used by and My changes.
fn inspector_pane(ui: &mut egui::Ui, state: &mut DataState, placed: Option<&PlacedSet>) -> bool {
    let kind = state.kind();
    let caption = state.selected.map_or_else(
        || "no row".to_string(),
        |id| format!("{} {id}", kind.singular()),
    );
    widgets::pane_header(ui, Some(Icon::Eye), "Inspector", Some(caption.as_str()));
    let mut edited = false;
    egui::Frame::NONE
        .inner_margin(egui::Margin::symmetric(
            style::SPACE_3 as i8,
            style::SPACE_2 as i8,
        ))
        .show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("catalogue-inspector")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    let Some(id) = state.selected else {
                        ui.label(
                            egui::RichText::new("Pick a row to see its model, uses and changes.")
                                .small()
                                .color(style::theme(ui.ctx()).mute),
                        );
                        return;
                    };
                    // The catalogue's own answers first: what names this row and what changed on
                    // it. The 3-D preview follows under them (it is taller than the panel).
                    used_by_section(ui, state, placed, id);
                    edited |= changes_section(ui, state, id);
                    preview_section(ui, state, id);
                    if kind == Kind::Items {
                        edited |= icon_section(ui, state, id);
                    }
                });
        });
    if edited {
        state.dbedit.bump();
    }
    edited
}

/// The 3-D model (or a note that this kind has none).
fn preview_section(ui: &mut egui::Ui, state: &mut DataState, id: u16) {
    let kind = state.kind();
    if !preview::previews(kind.chunk()) {
        return;
    }
    let Some(doc) = state.dbedit.doc.as_ref() else {
        return;
    };
    preview::show(
        ui,
        &mut state.preview,
        doc,
        state.dbedit.install(),
        kind.chunk(),
        i64::from(id),
        state.dbedit.revision(),
    );
    ui.add_space(style::SPACE_2);
}

/// An item's own icon and the Replace… panel.
fn icon_section(ui: &mut egui::Ui, state: &mut DataState, id: u16) -> bool {
    let kind = Kind::Items;
    let mod_dir = state.dbedit.mod_dir().to_string();
    if state.art().is_none() {
        ui.label(
            egui::RichText::new("the install's art does not open: the icon cannot be replaced")
                .small()
                .weak(),
        );
    }
    let mut edited = false;
    if let Some(doc) = state.dbedit.take_doc() {
        let mut doc = doc;
        let art = state.art.as_ref().map(|(_, art)| art);
        edited = state
            .icon
            .panel(ui, art, &mut doc, kind, i64::from(id), &mod_dir);
        state.dbedit.put_doc(doc);
    }
    edited
}

/// The rows of other tables that name this one, each clickable.
fn used_by_section(ui: &mut egui::Ui, state: &mut DataState, placed: Option<&PlacedSet>, id: u16) {
    let theme = style::theme(ui.ctx());
    let groups = state.used_by();
    section_title(ui, "Used by", usedby::listed(&groups));
    if let Some(set) = placed {
        if set.contains(state.kind(), id) {
            ui.label(
                egui::RichText::new("Placed on this map")
                    .small()
                    .color(theme.blue),
            );
        }
    }
    if groups.is_empty() {
        ui.label(
            egui::RichText::new("Nothing in the game's tables names this row.")
                .small()
                .color(theme.mute),
        );
        return;
    }
    let mut jump: Option<(u16, i64)> = None;
    {
        let Some(doc) = state.dbedit.doc.as_ref() else {
            return;
        };
        for group in &groups {
            let table = sf_data::fields::spec(group.chunk)
                .map(|spec| display::sentence(&spec.name.replace('_', " ")))
                .unwrap_or_else(|| format!("Table {}", group.chunk));
            ui.label(
                egui::RichText::new(format!("{table} ({})", group.chunk))
                    .small()
                    .color(theme.dim),
            );
            // The scan's answer is complete (EDAUD-24); the panel draws a page's worth and
            // names the true rest.
            let (drawn, hidden) = match group.hits.get(..usedby::PER_TABLE) {
                Some(head) if group.hits.len() > usedby::PER_TABLE => {
                    (head, group.hits.len() - usedby::PER_TABLE)
                }
                _ => (&group.hits[..], 0usize),
            };
            for hit in drawn {
                let name = doc.display_name(hit.chunk, hit.key);
                let label = if name.trim().is_empty() {
                    format!("#{}", hit.key)
                } else {
                    name
                };
                if ui
                    .add(egui::Link::new(
                        egui::RichText::new(label).small().color(theme.blue),
                    ))
                    .on_hover_text(format!(
                        "row {} of table {} · named by {}",
                        hit.key, hit.chunk, hit.field
                    ))
                    .clicked()
                {
                    jump = Some((hit.chunk, hit.key));
                }
            }
            if hidden > 0 {
                ui.label(
                    egui::RichText::new(format!(
                        "… {} more row{} of this table",
                        hidden,
                        crate::ui::widgets::plural_suffix(hidden)
                    ))
                    .small()
                    .color(theme.mute),
                );
            }
        }
    }
    if let Some((chunk, key)) = jump {
        if let Some(kind) = Kind::ALL.into_iter().find(|kind| kind.chunk() == chunk) {
            if let Ok(id) = u16::try_from(key) {
                let _ = state.select(kind, id);
            }
        } else {
            state.open_raw(chunk, key);
            state.notice = Some((
                false,
                format!("Showing row {key} of table {chunk} in Raw tables"),
            ));
        }
    }
}

/// The selected row's edits with a reset per field.
fn changes_section(ui: &mut egui::Ui, state: &mut DataState, id: u16) -> bool {
    let kind = state.kind();
    let chunk = kind.chunk();
    let changed: Vec<FieldView> = state
        .dbedit
        .doc
        .as_ref()
        .and_then(|doc| doc.view_row(chunk, i64::from(id)))
        .map(|rows| rows.into_iter().filter(|field| field.changed).collect())
        .unwrap_or_default();
    let theme = style::theme(ui.ctx());
    section_title(ui, "My changes", changed.len());
    if changed.is_empty() {
        ui.label(
            egui::RichText::new("No changes to this row.")
                .small()
                .color(theme.mute),
        );
        return false;
    }
    let mut reset: Option<&'static str> = None;
    {
        let Some(doc) = state.dbedit.doc.as_ref() else {
            return false;
        };
        for field in &changed {
            ui.horizontal_wrapped(|ui| {
                ui.label(egui::RichText::new(display::name(chunk, field.name)).small());
                let original = field.baseline.as_ref().map_or_else(
                    || "(new)".to_string(),
                    |value| shown_value(doc, chunk, field, value),
                );
                ui.label(egui::RichText::new(original).small().color(theme.mute));
                ui.label(Icon::ChevronRight.rich(style::ICON_SMALL, theme.mute));
                ui.label(
                    egui::RichText::new(shown_value(doc, chunk, field, &field.value))
                        .small()
                        .color(theme.accent),
                );
                if widgets::icon_button(ui, Icon::Undo, "reset this field", true).clicked() {
                    reset = Some(field.name);
                }
            });
        }
    }
    if let Some(field) = reset {
        if let Some(doc) = state.dbedit.doc.as_mut() {
            match doc.reset_field(chunk, i64::from(id), field) {
                Ok(()) => return true,
                Err(e) => state.notice = Some((true, e.to_string())),
            }
        }
    }
    false
}

/// A small uppercase section heading with the count.
fn section_title(ui: &mut egui::Ui, text: &str, count: usize) {
    let theme = style::theme(ui.ctx());
    ui.add_space(style::SPACE_2);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new(text.to_uppercase())
                .small()
                .color(theme.mute)
                .strong(),
        );
        if count > 0 {
            ui.label(egui::RichText::new(count.to_string()).small().color(
                if text == "My changes" {
                    theme.accent
                } else {
                    theme.mute
                },
            ));
        }
    });
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::dbedit::data_tab;
    use crate::dbedit::model::testutil::cff;
    use crate::dbedit::model::TableDoc;
    use serde_json::json;
    use sf_data::Database;

    /// One record of a table's field map, with the named values laid in.
    fn record(chunk: u16, values: &[(&str, i64)]) -> Vec<u8> {
        let spec = sf_data::fields::spec(chunk).unwrap();
        let mut row = vec![0u8; usize::from(spec.record_size)];
        let mut at = 0usize;
        for field in spec.fields {
            if let Some((_, value)) = values.iter().find(|(n, _)| *n == field.name) {
                match field.kind.size() {
                    1 => row[at] = *value as u8,
                    2 => row[at..at + 2].copy_from_slice(&(*value as u16).to_le_bytes()),
                    4 => row[at..at + 4].copy_from_slice(&(*value as u32).to_le_bytes()),
                    _ => {}
                }
            }
            at += field.kind.size();
        }
        row
    }

    /// Two units (7, 8) and one unit-spell row of unit 7, so Used by has a table to name.
    fn state() -> DataState {
        let units = [
            record(2024, &[("UnitID", 7), ("XP", 5)]),
            record(2024, &[("UnitID", 8), ("XP", 9)]),
        ]
        .concat();
        let spells = record(2026, &[("UnitID", 7), ("SpellID", 30)]);
        let db = Database::parse(&cff(&[(2024, 1, units), (2026, 1, spells)])).unwrap();
        let mut state = DataState::new();
        state.set_doc(TableDoc::new(db));
        state.apply_step("kind=units").unwrap();
        state
    }

    /// The text shapes of a drawn frame, for a label assertion.
    fn texts(output: &egui::FullOutput) -> Vec<String> {
        output
            .shapes
            .iter()
            .filter_map(|clipped| match &clipped.shape {
                egui::Shape::Text(text) => Some(text.galley.text().to_owned()),
                _ => None,
            })
            .collect()
    }

    fn draw(state: &mut DataState, width: f32, height: f32) -> Vec<String> {
        let ctx = egui::Context::default();
        style::apply(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(width, height),
            )),
            ..egui::RawInput::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            let edited = data_tab(ui, state, None);
            assert!(!edited, "drawing alone changes nothing");
        });
        output.textures_delta.clear();
        texts(&output)
    }

    /// The three panes are all there in a full window: the catalogue, the values and the
    /// inspector; the chips carry the five kinds and Heroes.
    #[test]
    fn the_full_window_draws_the_three_panes_and_the_chips() {
        let mut state = state();
        let labels = draw(&mut state, 1500.0, 850.0);
        for expected in [
            "Catalogue",
            "Inspector",
            "Units 2",
            "Heroes 0",
            "Compare with original",
        ] {
            assert!(
                labels.iter().any(|text| text == expected),
                "{expected:?} is drawn; labels: {labels:?}"
            );
        }
    }

    /// Two selected rows draw the bulk bar with its Set for all controls (UX-14).
    #[test]
    fn a_multi_selection_draws_the_bulk_bar() {
        let mut state = state();
        state.apply_step("select=7,8").unwrap();
        state.bulk_field = Some("XP");
        state.bulk_text = "42".to_string();
        let labels = draw(&mut state, 1500.0, 850.0);
        for expected in ["2 selected", "Set for all", "Apply", "Reset selected"] {
            assert!(
                labels.iter().any(|text| text == expected),
                "{expected:?} is drawn; labels: {labels:?}"
            );
        }
    }

    /// Compare shows the original beside mine; the inspector names the use and the change.
    #[test]
    fn compare_used_by_and_my_changes_draw_their_sections() {
        let mut state = state();
        state.apply_step("row=7").unwrap();
        state
            .dbedit
            .doc
            .as_mut()
            .unwrap()
            .set_field(2024, 7, "XP", json!(42))
            .unwrap();
        state.dbedit.bump();
        let labels = draw(&mut state, 1500.0, 850.0);
        for expected in ["USED BY", "Unit spells (2026)", "MY CHANGES", "Experience"] {
            assert!(
                labels.iter().any(|text| text == expected),
                "{expected:?} is drawn; labels: {labels:?}"
            );
        }
        state.compare = true;
        let labels = draw(&mut state, 1500.0, 850.0);
        for expected in ["Original", "Mine", "reset", "Show every field"] {
            assert!(
                labels.iter().any(|text| text == expected),
                "{expected:?} is drawn; labels: {labels:?}"
            );
        }
    }

    /// A narrow window keeps the list, the values and the inspector (the compact form).
    #[test]
    fn a_narrow_window_keeps_the_list_values_and_inspector() {
        let mut state = state();
        state.apply_step("row=7").unwrap();
        let labels = draw(&mut state, 680.0, 600.0);
        for expected in ["Catalogue", "Inspector"] {
            assert!(
                labels.iter().any(|text| text == expected),
                "{expected:?} is drawn; labels: {labels:?}"
            );
        }
    }

    /// EDAUD-44: a kind with hundreds of rows lays out only the rows the viewport shows.
    #[test]
    fn a_long_catalogue_list_lays_out_only_the_rows_in_view() {
        let units: Vec<u8> = (1..=400i64)
            .flat_map(|id| record(2024, &[("UnitID", id)]))
            .collect();
        let db = Database::parse(&cff(&[(2024, 1, units)])).unwrap();
        let mut state = DataState::new();
        state.set_doc(TableDoc::new(db));
        state.apply_step("kind=units").unwrap();
        let visible = visible_entries(&state, None);
        assert_eq!(visible.len(), 400);
        let row_id = |entry: &crate::catalog::kinds::Entry| {
            egui::Id::unique(("catalogue-row", Kind::Units.key(), entry.id))
        };
        let ids: Vec<egui::Id> = visible.iter().map(row_id).collect();

        let ctx = egui::Context::default();
        style::apply(&ctx);
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(1500.0, 850.0),
            )),
            ..egui::RawInput::default()
        };
        // Whether each row was laid out is read while the frame is still the current pass (after
        // it ends the widget registry holds the next one).
        let mut laid_out: Vec<bool> = Vec::new();
        let mut output = ctx.run_ui(input, |ui| {
            let edited = data_tab(ui, &mut state, None);
            assert!(!edited, "drawing alone changes nothing");
            laid_out = ids
                .iter()
                .map(|id| ctx.read_response(*id).is_some())
                .collect();
        });
        output.textures_delta.clear();
        assert!(laid_out[0], "the first row is laid out");
        assert!(
            !laid_out[399],
            "the last row is past the viewport, so it is never laid out"
        );
    }

    /// EDAUD-11: a row the mod added offers Delete row in the details header.
    #[test]
    fn an_added_row_offers_delete_in_the_details_header() {
        let mut state = state();
        state.dbedit.doc.as_mut().unwrap().add_row(2024, 9).unwrap();
        state.selected = Some(9);
        state.chosen.insert(9);
        let labels = draw(&mut state, 1500.0, 850.0);
        assert!(
            labels.iter().any(|text| text == "Delete row"),
            "labels: {labels:?}"
        );
    }
}
