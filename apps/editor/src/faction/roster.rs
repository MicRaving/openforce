// SPDX-License-Identifier: GPL-3.0-or-later
//! The Faction editor's Roster tab (UX-11): the monument board and the race's units, with the
//! production costs (2028) and the buildings each unit requires (2001, all of them must stand
//! complete, RTS-01-05), both editable through the shared document.
//!
//! A unit belongs to a faction in two ways (EDITOR-FACTION-1): a **monument roster** unit is a
//! `2024` row an item plan (`2003` type 6/8, `ItemType2` = the race's rune race) names, and a
//! **creature unit** is a `2024` row dressed on a `2005` creature of the race. The tab shows both
//! groups, because a copied race owns both. Costs and requirements are the same `2028` / `2001`
//! row sets the build graph's inspector edits for buildings (RTS-01-05/-17).
//!
//! The unit's own row, its equipment, spells and loot belong to the data tables: the tab links
//! them (Open row) instead of growing a second editor for them.

use super::model::{
    Faction, Unit, BUILDINGS, CREATURES, CREATURE_SPELLS, ITEMS, TEXT, UNITS, UNIT_BUILDINGS,
    UNIT_COSTS, UNIT_EQUIPMENT, UNIT_LOOT, UNIT_SPELLS,
};
use super::view::as_step;
use crate::dbedit::buildtree;
use crate::dbedit::model::TableDoc;
use crate::spells::data::{SPELLS as SPELL_ROWS, SPELL_LINES};
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, badge, BadgeTone, ButtonKind, ListRow};

/// The unit list's width.
const LIST_WIDTH: f32 = 300.0;

/// The tab's own state.
#[derive(Default)]
pub struct RosterState {
    /// The unit whose costs and requirements are open.
    pub selected: Option<u16>,
    /// A row to show in Game data (the shell switches tab).
    pub open_row: Option<(u16, i64)>,
    /// A scripted scroll for the details' next frame (`faction:scroll=N`), consumed once.
    pub pending_scroll: Option<f32>,
}

/// Draw the Roster tab. Returns whether it changed a table.
pub fn show(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    faction: &Faction,
    state: &mut RosterState,
    notice: &mut Option<(bool, String)>,
) -> bool {
    let theme = style::theme(ui.ctx());
    let mut edited = false;
    let roster = faction.roster_units().len();
    ui.label(
        egui::RichText::new(format!(
            "{roster} monument unit{} · {} creature unit{} · units, their costs and \
             required buildings",
            crate::ui::widgets::plural_suffix(roster),
            faction.units.len().saturating_sub(roster),
            crate::ui::widgets::plural_suffix(faction.units.len().saturating_sub(roster))
        ))
        .small()
        .color(theme.mute),
    );
    ui.add_space(style::SPACE_1);
    if state.selected.is_none() {
        state.selected = faction.units.first().map(|unit| unit.id);
    }
    // The unit library under the roster keeps its own strip of the pane.
    let mut area = ui.available_rect_before_wrap();
    area.max.y = (area.max.y - super::try_map::LIBRARY_HEIGHT).max(area.min.y + 180.0);
    let list_width = LIST_WIDTH.min(area.width() * 0.34).max(180.0);
    let list_rect =
        egui::Rect::from_min_max(area.min, egui::pos2(area.min.x + list_width, area.max.y));
    let detail_rect = egui::Rect::from_min_max(
        egui::pos2(list_rect.max.x + style::SPACE_2, area.min.y),
        area.max,
    );
    {
        let mut list = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(list_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        unit_list(&mut list, faction, state);
    }
    {
        let mut detail = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(detail_rect)
                .layout(egui::Layout::top_down(egui::Align::Min)),
        );
        edited |= details(&mut detail, doc, faction, state, notice);
    }
    ui.advance_cursor_after_rect(area);
    edited
}

/// The group list: the monument board first, then the race's other units.
fn unit_list(ui: &mut egui::Ui, faction: &Faction, state: &mut RosterState) {
    let theme = style::theme(ui.ctx());
    widgets::pane(
        ui,
        crate::ui::widgets::PaneSide::List,
        Some(Icon::Unit),
        "Units",
        Some(&format!("{}", faction.units.len())),
        |ui| {
            egui::ScrollArea::vertical()
                .id_salt("faction_roster_list")
                .auto_shrink([false, false])
                .show(ui, |ui| {
                    for (title, roster) in [("Monument roster", true), ("Race units", false)] {
                        let units: Vec<&Unit> = faction
                            .units
                            .iter()
                            .filter(|unit| unit.roster == roster)
                            .collect();
                        if units.is_empty() {
                            continue;
                        }
                        ui.add_space(style::SPACE_2);
                        ui.label(
                            egui::RichText::new(format!("{title} ({})", units.len()))
                                .small()
                                .strong()
                                .color(theme.mute),
                        );
                        for unit in units {
                            let subtitle = format!(
                                "#{} · creature #{} · {} cost{}",
                                unit.id,
                                unit.creature,
                                unit.costs.len(),
                                crate::ui::widgets::plural_suffix(unit.costs.len())
                            );
                            let row = ListRow {
                                icon: Some(if unit.roster {
                                    Icon::Monument
                                } else {
                                    Icon::Sword
                                }),
                                selected: state.selected == Some(unit.id),
                                subtitle: Some(subtitle.as_str()),
                                ..ListRow::new(unit.name.as_str())
                            };
                            if widgets::list_row(
                                ui,
                                egui::Id::unique(("faction_roster", unit.id)),
                                row,
                            )
                            .clicked()
                            {
                                state.selected = Some(unit.id);
                            }
                        }
                    }
                    if faction.units.is_empty() {
                        ui.label(
                            egui::RichText::new(
                                "This race has no units: copy a race or add rows on the Game \
                                 data tab.",
                            )
                            .small()
                            .color(theme.mute),
                        );
                    }
                });
        },
    );
}

/// The selected unit: what it is, its costs, the buildings that train it, and its own rows.
fn details(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    faction: &Faction,
    state: &mut RosterState,
    notice: &mut Option<(bool, String)>,
) -> bool {
    let theme = style::theme(ui.ctx());
    let mut edited = false;
    let Some(unit) = state
        .selected
        .and_then(|id| faction.units.iter().find(|unit| unit.id == id))
    else {
        ui.label(
            egui::RichText::new("Pick a unit on the left to see its cost and requirements.")
                .small()
                .color(theme.mute),
        );
        return false;
    };
    ui.horizontal_wrapped(|ui| {
        ui.label(
            egui::RichText::new(&unit.name)
                .strong()
                .size(style::HEADING)
                .color(theme.text),
        );
        badge(ui, BadgeTone::Neutral, &format!("unit #{}", unit.id));
        badge(
            ui,
            if unit.roster {
                BadgeTone::Accent
            } else {
                BadgeTone::Blue
            },
            if unit.roster {
                "monument roster"
            } else {
                "creature unit"
            },
        );
        if unit.creature != 0 {
            let creature = doc.display_name(CREATURES, i64::from(unit.creature));
            badge(
                ui,
                BadgeTone::Neutral,
                &format!("#{} {}", unit.creature, creature.trim()),
            );
        }
        if widgets::button(
            ui,
            ButtonKind::Ghost,
            Some(Icon::Database),
            "Open unit row",
            true,
            "show this unit's row in Game data",
        )
        .clicked()
        {
            state.open_row = Some((UNITS, i64::from(unit.id)));
        }
    });
    ui.separator();
    // A scripted scroll (`faction:scroll=N`) lands the details' top at the section the
    // scenario shows; consumed on this frame only.
    let scripted_scroll = state.pending_scroll.take();
    let mut area = egui::ScrollArea::vertical()
        .id_salt("faction_roster_details")
        .auto_shrink([false, false]);
    if let Some(offset) = scripted_scroll {
        area = area.vertical_scroll_offset(offset);
    }
    area.show(ui, |ui| {
        ui.label(egui::RichText::new("Spells").strong().color(theme.text));
        let spells: Vec<u16> = doc
            .child_rows(UNIT_SPELLS, i64::from(unit.id))
            .iter()
            .filter_map(|row| {
                row.fields
                    .iter()
                    .find(|f| f.name == "SpellID")
                    .and_then(|f| f.value.as_i64())
            })
            .filter_map(|spell| u16::try_from(spell).ok())
            .collect();
        // The spell picker (the faction-editor gaps: unit and creature spells were
        // Game-data-only). A click adds the spell, a row's cross removes it; the whole list
        // is one History step.
        ui.horizontal(|ui| {
            ui.label(
                egui::RichText::new(format!("Spells: {}", spells.len()))
                    .small()
                    .color(theme.dim),
            );
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                None,
                "Open row",
                true,
                "the spells this unit knows (2026)",
            )
            .clicked()
            {
                state.open_row = Some((UNIT_SPELLS, i64::from(unit.id)));
            }
            let mut added: Option<u16> = None;
            egui::ComboBox::from_id_salt(("roster_add_spell", unit.id))
                .selected_text(format!("{}  Add a spell", Icon::Plus.glyph()))
                .show_ui(ui, |ui| {
                    for key in doc.keys(SPELL_ROWS) {
                        let Ok(spell) = u16::try_from(key) else {
                            continue;
                        };
                        if spells.contains(&spell) {
                            continue;
                        }
                        if ui
                            .selectable_label(false, spell_label(doc, spell))
                            .clicked()
                        {
                            added = Some(spell);
                        }
                    }
                });
            if let Some(spell) = added {
                let mut next = spells.clone();
                next.push(spell);
                match super::edits::set_unit_spells(doc, faction.race, unit.id, &next) {
                    Ok(_) => edited = true,
                    Err(e) => *notice = Some((true, e)),
                }
            }
        });
        let mut removed: Option<usize> = None;
        for (index, spell) in spells.iter().enumerate() {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!("   {}", spell_label(doc, *spell)))
                        .small()
                        .color(theme.mute),
                );
                if ui
                    .small_button(Icon::Trash.glyph().to_string())
                    .on_hover_text("remove this spell from the unit")
                    .clicked()
                {
                    removed = Some(index);
                }
            });
        }
        if let Some(index) = removed {
            let mut next = spells.clone();
            next.remove(index);
            match super::edits::set_unit_spells(doc, faction.race, unit.id, &next) {
                Ok(_) => edited = true,
                Err(e) => *notice = Some((true, e)),
            }
        }
        // The creature's spells (2067), when the unit has a creature row: the same picker
        // on the creature's own list.
        if unit.creature != 0 && doc.row_exists(CREATURES, i64::from(unit.creature)) {
            let creature_spells: Vec<u16> = doc
                .child_rows(CREATURE_SPELLS, i64::from(unit.creature))
                .iter()
                .filter_map(|row| {
                    row.fields
                        .iter()
                        .find(|f| f.name == "SpellID")
                        .and_then(|f| f.value.as_i64())
                })
                .filter_map(|spell| u16::try_from(spell).ok())
                .collect();
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Creature #{} spells: {}",
                        unit.creature,
                        creature_spells.len()
                    ))
                    .small()
                    .color(theme.dim),
                );
                let mut added: Option<u16> = None;
                egui::ComboBox::from_id_salt(("roster_add_creature_spell", unit.id))
                    .selected_text(format!("{}  Add a creature spell", Icon::Plus.glyph()))
                    .show_ui(ui, |ui| {
                        for key in doc.keys(SPELL_ROWS) {
                            let Ok(spell) = u16::try_from(key) else {
                                continue;
                            };
                            if creature_spells.contains(&spell) {
                                continue;
                            }
                            if ui
                                .selectable_label(false, spell_label(doc, spell))
                                .clicked()
                            {
                                added = Some(spell);
                            }
                        }
                    });
                if let Some(spell) = added {
                    let mut next = creature_spells.clone();
                    next.push(spell);
                    match super::edits::set_creature_spells(doc, unit.creature, &next) {
                        Ok(_) => edited = true,
                        Err(e) => *notice = Some((true, e)),
                    }
                }
            });
            let mut removed: Option<usize> = None;
            for (index, spell) in creature_spells.iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(
                        egui::RichText::new(format!("   {}", spell_label(doc, *spell)))
                            .small()
                            .color(theme.mute),
                    );
                    if ui
                        .small_button(Icon::Trash.glyph().to_string())
                        .on_hover_text("remove this spell from the creature")
                        .clicked()
                    {
                        removed = Some(index);
                    }
                });
            }
            if let Some(index) = removed {
                let mut next = creature_spells.clone();
                next.remove(index);
                match super::edits::set_creature_spells(doc, unit.creature, &next) {
                    Ok(_) => edited = true,
                    Err(e) => *notice = Some((true, e)),
                }
            }
        }
        ui.add_space(style::SPACE_3);
        ui.label(
            egui::RichText::new("Training cost")
                .strong()
                .color(theme.text),
        );
        let costs = cost_rows(doc, unit.id);
        if costs.is_empty() {
            ui.label(
                egui::RichText::new("no cost row: the unit trains for nothing")
                    .small()
                    .color(theme.warn),
            );
        }
        let goods = goods_list(doc);
        let mut remove_cost = None;
        for (index, (good, amount)) in costs.iter().copied().enumerate() {
            ui.horizontal(|ui| {
                let mut chosen = good;
                egui::ComboBox::from_id_salt(("unit_cost_good", unit.id, index))
                    .selected_text(goods_label(doc, chosen))
                    .width(150.0)
                    .show_ui(ui, |ui| {
                        for (id, name) in &goods {
                            ui.selectable_value(&mut chosen, *id, name.as_str());
                        }
                    });
                if chosen != good {
                    let step = format!(
                        "{}: cost {} good = {}",
                        unit.name,
                        index + 1,
                        goods_label(doc, chosen)
                    );
                    match as_step(doc, step, |doc| {
                        doc.set_child_field(
                            UNIT_COSTS,
                            i64::from(unit.id),
                            index,
                            "Good",
                            i64::from(chosen).into(),
                        )
                    }) {
                        Ok(_) => edited = true,
                        Err(e) => *notice = Some((true, e.to_string())),
                    }
                }
                let mut count = i32::from(amount);
                if ui
                    .add(
                        egui::DragValue::new(&mut count)
                            .range(0..=255)
                            .speed(1.0)
                            .prefix("× "),
                    )
                    .on_hover_text("the amount of this good")
                    .changed()
                {
                    if let Ok(count) = u8::try_from(count) {
                        let step = format!("{}: {} = {}", unit.name, goods_label(doc, good), count);
                        match as_step(doc, step, |doc| {
                            doc.set_child_field(
                                UNIT_COSTS,
                                i64::from(unit.id),
                                index,
                                "Count",
                                i64::from(count).into(),
                            )
                        }) {
                            Ok(_) => edited = true,
                            Err(e) => *notice = Some((true, e.to_string())),
                        }
                    }
                }
                if widgets::icon_button(ui, Icon::Trash, "remove this cost row", true).clicked() {
                    remove_cost = Some(index);
                }
            });
        }
        if let Some(index) = remove_cost {
            let step = format!("{}: cost {} removed", unit.name, index + 1);
            match as_step(doc, step, |doc| {
                doc.remove_child_row(UNIT_COSTS, i64::from(unit.id), index)
            }) {
                Ok(_) => edited = true,
                Err(e) => *notice = Some((true, e.to_string())),
            }
        }
        if widgets::button(
            ui,
            ButtonKind::Ghost,
            Some(Icon::Plus),
            "Add a cost",
            true,
            "append one cost row (0 goods, 0 count)",
        )
        .clicked()
        {
            let step = format!("{}: one more cost", unit.name);
            match as_step(doc, step, |doc| add_cost(doc, unit.id)) {
                Ok(_) => edited = true,
                Err(e) => *notice = Some((true, e)),
            }
        }

        ui.add_space(style::SPACE_3);
        // Chunk 2001 is the engine's army-unit building requirements (RTS-01): the buildings
        // that must exist before the unit can be produced — not the production site.
        ui.label(
            egui::RichText::new("Required buildings")
                .strong()
                .color(theme.text),
        );
        let requires = requirement_rows(doc, unit.id);
        // A unit without a row needs none: 17 of the shipped units 537..=584, each race's basic
        // ones, have costs and no 2001 row (RTS-01-05).
        if requires.is_empty() {
            ui.label(
                egui::RichText::new(
                    "none: the unit can be ordered as soon as its race's monument is held",
                )
                .small()
                .color(theme.mute),
            );
        }
        let choices = buildtree::choices(doc, faction.race);
        let mut remove_requirement = None;
        for (index, (building, count)) in requires.iter().copied().enumerate() {
            ui.horizontal(|ui| {
                let mut chosen = building;
                let label = if building == 0 {
                    "(no building)".to_string()
                } else {
                    format!(
                        "#{building} {}",
                        doc.display_name(BUILDINGS, i64::from(building))
                    )
                };
                egui::ComboBox::from_id_salt(("unit_requirement", unit.id, index))
                    .selected_text(label)
                    .width(220.0)
                    .show_ui(ui, |ui| {
                        for (id, name) in &choices {
                            ui.selectable_value(&mut chosen, *id, format!("#{id} {name}"));
                        }
                    });
                if chosen != building {
                    let step = if chosen == 0 {
                        format!("{}: no required building", unit.name)
                    } else {
                        format!(
                            "{}: requires {}",
                            unit.name,
                            doc.display_name(BUILDINGS, i64::from(chosen))
                        )
                    };
                    match as_step(doc, step, |doc| {
                        doc.set_child_field(
                            UNIT_BUILDINGS,
                            i64::from(unit.id),
                            index,
                            "BuildingID",
                            i64::from(chosen).into(),
                        )
                    }) {
                        Ok(_) => edited = true,
                        Err(e) => *notice = Some((true, e.to_string())),
                    }
                }
                let mut count = i32::from(count);
                if ui
                    .add(
                        egui::DragValue::new(&mut count)
                            .range(0..=255)
                            .speed(1.0)
                            .prefix("× "),
                    )
                    .on_hover_text("the count of this building")
                    .changed()
                {
                    if let Ok(count) = u8::try_from(count) {
                        let step = format!(
                            "{}: {} count {}",
                            unit.name,
                            if building == 0 {
                                "no building".to_string()
                            } else {
                                doc.display_name(BUILDINGS, i64::from(building))
                            },
                            count
                        );
                        match as_step(doc, step, |doc| {
                            doc.set_child_field(
                                UNIT_BUILDINGS,
                                i64::from(unit.id),
                                index,
                                "Count",
                                i64::from(count).into(),
                            )
                        }) {
                            Ok(_) => edited = true,
                            Err(e) => *notice = Some((true, e.to_string())),
                        }
                    }
                }
                if widgets::icon_button(ui, Icon::Trash, "remove this requirement row", true)
                    .clicked()
                {
                    remove_requirement = Some(index);
                }
            });
        }
        if let Some(index) = remove_requirement {
            let removed = requires
                .get(index)
                .map(|(building, _)| *building)
                .unwrap_or(0);
            let step = format!(
                "{}: no longer requires {}",
                unit.name,
                if removed == 0 {
                    "#0".to_string()
                } else {
                    doc.display_name(BUILDINGS, i64::from(removed))
                }
            );
            match as_step(doc, step, |doc| {
                doc.remove_child_row(UNIT_BUILDINGS, i64::from(unit.id), index)
            }) {
                Ok(_) => edited = true,
                Err(e) => *notice = Some((true, e.to_string())),
            }
        }
        ui.horizontal(|ui| {
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                Some(Icon::Plus),
                "Add a building",
                !choices.is_empty(),
                if choices.is_empty() {
                    "this race has no building rows to name"
                } else {
                    "append one 2001 requirement row naming the first building of the race"
                },
            )
            .clicked()
            {
                if let Some(building) = choices.first().map(|(id, _)| *id) {
                    let step = format!(
                        "{}: requires {}",
                        unit.name,
                        doc.display_name(BUILDINGS, i64::from(building))
                    );
                    match as_step(doc, step, |doc| add_requirement(doc, unit.id, building)) {
                        Ok(_) => edited = true,
                        Err(e) => *notice = Some((true, e)),
                    }
                }
            }
        });

        ui.add_space(style::SPACE_3);
        ui.label(
            egui::RichText::new("Its own rows")
                .strong()
                .color(theme.text),
        );
        let equipment = doc.child_rows(UNIT_EQUIPMENT, i64::from(unit.id)).len();
        let loot = doc.child_rows(UNIT_LOOT, i64::from(unit.id)).len();
        for (label, chunk, count, tip) in [
            (
                "Equipment",
                UNIT_EQUIPMENT,
                equipment,
                "the items this unit wears; edited in Game data",
            ),
            (
                "Loot",
                UNIT_LOOT,
                loot,
                "what the unit drops; edited in Game data",
            ),
        ] {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "{label}: {count} row{}",
                        crate::ui::widgets::plural_suffix(count)
                    ))
                    .small()
                    .color(theme.dim),
                );
                if widgets::button(ui, ButtonKind::Ghost, None, "Open row", true, tip).clicked() {
                    state.open_row = Some((chunk, i64::from(unit.id)));
                }
            });
        }
        let plans: Vec<String> = faction
            .plans
            .iter()
            .filter(|plan| plan.unit == Some(unit.id))
            .map(|plan| format!("#{} type {}", plan.item, plan.kind))
            .collect();
        if !plans.is_empty() {
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new(format!(
                        "Monument plan item{}: {}",
                        crate::ui::widgets::plural_suffix(plans.len()),
                        plans.join(", ")
                    ))
                    .small()
                    .color(theme.dim),
                );
                if widgets::button(
                    ui,
                    ButtonKind::Ghost,
                    None,
                    "Open row",
                    true,
                    "the plan item that puts this unit on the monument board",
                )
                .clicked()
                {
                    if let Some(plan) = faction.plans.iter().find(|plan| plan.unit == Some(unit.id))
                    {
                        state.open_row = Some((ITEMS, i64::from(plan.item)));
                    }
                }
            });
        }
        ui.add_space(style::SPACE_3);
        if widgets::button(
            ui,
            ButtonKind::Danger,
            Some(Icon::Trash),
            "Remove unit",
            true,
            "remove this unit from the roster: its plan item, required buildings, costs and rows",
        )
        .clicked()
        {
            match super::edits::remove_unit(doc, faction.race, unit.id) {
                Ok(line) => {
                    state.selected = None;
                    *notice = Some((false, line));
                    edited = true;
                }
                Err(error) => *notice = Some((true, error)),
            }
        }
    });
    edited
}

/// The raw 2028 rows of a unit, in table order (the same order the editors address them by).
fn cost_rows(doc: &TableDoc, unit: u16) -> Vec<(u8, u16)> {
    doc.child_rows(UNIT_COSTS, i64::from(unit))
        .iter()
        .map(|row| {
            let field = |name: &str| {
                row.fields
                    .iter()
                    .find(|field| field.name == name)
                    .and_then(|field| field.value.as_i64())
            };
            (
                field("Good")
                    .and_then(|v| u8::try_from(v).ok())
                    .unwrap_or(0),
                field("Count")
                    .and_then(|v| u16::try_from(v).ok())
                    .unwrap_or(0),
            )
        })
        .collect()
}

/// The raw 2001 rows of a unit: `(building id, count)`.
fn requirement_rows(doc: &TableDoc, unit: u16) -> Vec<(u16, u8)> {
    doc.child_rows(UNIT_BUILDINGS, i64::from(unit))
        .iter()
        .map(|row| {
            let field = |name: &str| {
                row.fields
                    .iter()
                    .find(|field| field.name == name)
                    .and_then(|field| field.value.as_i64())
            };
            (
                field("BuildingID")
                    .and_then(|v| u16::try_from(v).ok())
                    .unwrap_or(0),
                field("Count")
                    .and_then(|v| u8::try_from(v).ok())
                    .unwrap_or(0),
            )
        })
        .collect()
}

/// The 2044 goods as `(id, label)`.
fn goods_list(doc: &TableDoc) -> Vec<(u8, String)> {
    doc.keys(buildtree::GOODS)
        .into_iter()
        .filter_map(|key| u8::try_from(key).ok())
        .map(|id| (id, goods_label(doc, id)))
        .collect()
}

fn goods_label(doc: &TableDoc, id: u8) -> String {
    let name = doc.display_name(buildtree::GOODS, i64::from(id));
    if name.trim().is_empty() {
        format!("good {id}")
    } else {
        format!("{name} ({id})")
    }
}

/// A spell row's label: its spell line's name from the game's text, else the raw id.
fn spell_label(doc: &TableDoc, spell: u16) -> String {
    let line = doc
        .value_of(SPELL_ROWS, i64::from(spell), "SpellLine")
        .and_then(|v| v.as_i64())
        .unwrap_or(0);
    let text = doc
        .value_of(SPELL_LINES, line, "StringID")
        .and_then(|v| v.as_i64());
    let name = text
        .map(|text| doc.display_name(TEXT, text).trim().to_string())
        .unwrap_or_default();
    if name.is_empty() {
        format!("spell #{spell}")
    } else {
        format!("{name} (#{spell})")
    }
}

/// One row's effective fields as an editable row (a row set is replaced as a whole).
fn row_edits(row: &crate::dbedit::model::ChildRowView) -> crate::dbedit::model::FieldEdits {
    row.fields
        .iter()
        .map(|field| (field.name.to_string(), field.value.clone()))
        .collect()
}

/// Append one 2028 row as **one** edit: the row set plus the new row, merged once.
fn add_cost(doc: &mut TableDoc, unit: u16) -> Result<(), String> {
    let key = i64::from(unit);
    let identity = doc.identity(UNIT_COSTS).unwrap_or("UnitID").to_string();
    let mut rows: Vec<crate::dbedit::model::FieldEdits> = doc
        .child_rows(UNIT_COSTS, key)
        .iter()
        .map(row_edits)
        .collect();
    let mut row = crate::dbedit::model::FieldEdits::new();
    row.insert(identity, key.into());
    row.insert("Good".to_string(), 0u8.into());
    row.insert("Count".to_string(), 0u8.into());
    rows.push(row);
    let mut edits = crate::dbedit::model::DocEdits::default();
    edits.row_sets.insert((UNIT_COSTS, key), rows);
    doc.merge_doc_edits(&edits).map_err(|e| e.to_string())
}

/// Append one 2001 row naming `building` with count 1, as one edit.
fn add_requirement(doc: &mut TableDoc, unit: u16, building: u16) -> Result<(), String> {
    if !doc.row_exists(BUILDINGS, i64::from(building)) {
        return Err(format!("there is no building {building}"));
    }
    let key = i64::from(unit);
    let identity = doc.identity(UNIT_BUILDINGS).unwrap_or("UnitID").to_string();
    let mut rows: Vec<crate::dbedit::model::FieldEdits> = doc
        .child_rows(UNIT_BUILDINGS, key)
        .iter()
        .map(row_edits)
        .collect();
    let mut row = crate::dbedit::model::FieldEdits::new();
    row.insert(identity, key.into());
    row.insert("BuildingID".to_string(), i64::from(building).into());
    row.insert("Count".to_string(), 1u8.into());
    rows.push(row);
    let mut edits = crate::dbedit::model::DocEdits::default();
    edits.row_sets.insert((UNIT_BUILDINGS, key), rows);
    doc.merge_doc_edits(&edits).map_err(|e| e.to_string())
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
    fn a_cost_and_a_requirement_row_are_written_through_the_document() {
        let Some(mut doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let faction = Faction::load(&doc, 1).unwrap();
        let Some(unit) = faction.roster_units().first().map(|unit| unit.id) else {
            println!("skip: the human race has no monument roster unit");
            return;
        };
        let before = cost_rows(&doc, unit).len();
        add_cost(&mut doc, unit).unwrap();
        assert_eq!(cost_rows(&doc, unit).len(), before + 1);
        let index = before;
        doc.set_child_field(UNIT_COSTS, i64::from(unit), index, "Good", 1i64.into())
            .unwrap();
        doc.set_child_field(UNIT_COSTS, i64::from(unit), index, "Count", 7i64.into())
            .unwrap();
        assert_eq!(cost_rows(&doc, unit).get(index), Some(&(1u8, 7u16)));
        doc.remove_child_row(UNIT_COSTS, i64::from(unit), index)
            .unwrap();
        assert_eq!(cost_rows(&doc, unit).len(), before);

        let building = faction.buildings.first().unwrap().id;
        let rows = requirement_rows(&doc, unit).len();
        add_requirement(&mut doc, unit, building).unwrap();
        assert_eq!(requirement_rows(&doc, unit).len(), rows + 1);
        doc.remove_child_row(UNIT_BUILDINGS, i64::from(unit), rows)
            .unwrap();
        assert_eq!(requirement_rows(&doc, unit).len(), rows);
    }

    #[test]
    fn a_requirement_must_name_a_building_row() {
        let Some(mut doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let faction = Faction::load(&doc, 1).unwrap();
        let unit = faction.roster_units().first().unwrap().id;
        assert!(add_requirement(&mut doc, unit, 60000).is_err());
    }

    #[test]
    fn each_roster_edit_is_one_named_faction_step() {
        let Some(mut doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let faction = Faction::load(&doc, 1).unwrap();
        let unit = faction.roster_units().first().unwrap().id;
        let unit_name = faction
            .units
            .iter()
            .find(|candidate| candidate.id == unit)
            .map(|candidate| candidate.name.clone())
            .unwrap_or_default();
        let _ = doc.take_steps();
        as_step(&mut doc, format!("{unit_name}: cost 1 = 5"), |doc| {
            doc.set_child_field(UNIT_COSTS, i64::from(unit), 0, "Count", 5i64.into())
        })
        .unwrap();
        let steps = doc.take_steps();
        assert_eq!(steps.len(), 1, "one field, one step");
        assert_eq!(steps[0].owner(), crate::ui::history::Owner::Faction);
        assert!(steps[0].name().contains("cost 1 = 5"));

        // Adding a row writes one row set in one commit, not one step per field.
        as_step(&mut doc, "add a cost".to_string(), |doc| {
            add_cost(doc, unit)
        })
        .unwrap();
        assert_eq!(doc.take_steps().len(), 1);
        // A refused requirement (no such building) notes nothing.
        let before = requirement_rows(&doc, unit).len();
        assert!(
            as_step(&mut doc, "refused".to_string(), |doc| add_requirement(
                doc, unit, 60000
            ))
            .is_err()
        );
        assert_eq!(requirement_rows(&doc, unit).len(), before);
        assert!(doc.take_steps().is_empty());
    }

    #[test]
    fn the_tab_draws_and_the_list_holds_both_groups() {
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
                egui::vec2(900.0, 700.0),
            )),
            ..egui::RawInput::default()
        };
        let mut state = RosterState::default();
        let mut notice = None;
        let mut output = ctx.run_ui(input, |ui| {
            let edited = show(ui, &mut doc, &faction, &mut state, &mut notice);
            assert!(!edited);
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty());
        assert!(state.selected.is_some());
    }
}
