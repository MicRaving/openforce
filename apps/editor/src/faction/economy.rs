// SPDX-License-Identifier: GPL-3.0-or-later
//! The Faction editor's Economy tab (UX-11): headquarters, the worker cap they raise, the
//! monument, the worker rune, the goods the kit spends and the engine's start resources.
//!
//! The headquarters triple, the monument object kind and the rune race live in the `2037`
//! race-extension row (RACE-NEW). A shipped race has no such row, so the first headquarters edit
//! writes one from the values the model resolved for it; every later edit changes one field. The
//! worker cap and the army caps are engine constants keyed by the standing headquarters
//! (`0x00727880`, `0x0066EB10`, RTS-01-05): the tab shows them, it does not store them.

use super::model::{Faction, ITEMS, ITEM_UI, OBJECTS, RACE_EXTENSION};
use super::view::as_step;
use crate::dbedit::buildtree;
use crate::dbedit::model::TableDoc;
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, badge, BadgeTone, ButtonKind, ListRow, PropertyState};

/// The tab's own state.
#[derive(Default)]
pub struct EconomyState {
    /// The worker rune whose row the tab shows.
    pub rune: Option<u16>,
    /// A row to show in Game data (the shell switches tab).
    pub open_row: Option<(u16, i64)>,
}

/// The three headquarters slots, in the engine's order (`HeadSmall`, `HeadMedium`, `HeadLarge`).
const HQ_FIELDS: [(&str, &str); 3] = [
    ("Small", "HeadSmall"),
    ("Medium", "HeadMedium"),
    ("Large", "HeadLarge"),
];

/// Draw the Economy tab. Returns whether it changed a table.
pub fn show(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    faction: &Faction,
    state: &mut EconomyState,
    notice: &mut Option<(bool, String)>,
) -> bool {
    let theme = style::theme(ui.ctx());
    let mut edited = false;
    if state.rune.is_none() {
        state.rune = faction.worker_runes.first().map(|rune| rune.item);
    }
    egui::ScrollArea::vertical()
        .id_salt("faction_economy")
        .auto_shrink([false, false])
        .show(ui, |ui| {
            ui.label(
                egui::RichText::new("Headquarters (race_extension)")
                    .strong()
                    .color(theme.text),
            );
            let choices = buildtree::choices(doc, faction.race);
            let hq = faction.headquarters.unwrap_or((0, 0, 0));
            let values = [hq.0, hq.1, hq.2];
            ui.horizontal(|ui| {
                for (index, ((word, _field), current)) in
                    HQ_FIELDS.iter().zip(values.iter()).enumerate()
                {
                    ui.vertical(|ui| {
                        ui.label(egui::RichText::new(*word).small().color(theme.mute));
                        let mut chosen = *current;
                        let label = if chosen == 0 {
                            "(none)".to_string()
                        } else {
                            format!(
                                "#{chosen} {}",
                                doc.display_name(super::model::BUILDINGS, i64::from(chosen))
                            )
                        };
                        egui::ComboBox::from_id_salt(("faction_hq", index))
                            .selected_text(label)
                            .width(200.0)
                            .show_ui(ui, |ui| {
                                ui.selectable_value(&mut chosen, 0, "(none)");
                                for (id, name) in &choices {
                                    ui.selectable_value(
                                        &mut chosen,
                                        u8::try_from(*id).unwrap_or(0),
                                        format!("#{id} {name}"),
                                    );
                                }
                            });
                        if chosen != *current {
                            match set_headquarters(doc, faction, index, chosen) {
                                Ok(()) => edited = true,
                                Err(e) => *notice = Some((true, e)),
                            }
                        }
                    });
                }
            });
            if choices.is_empty() {
                ui.label(
                    egui::RichText::new(
                        "This race has no buildings, so it cannot name a headquarters; copy a \
                         race or add buildings first.",
                    )
                    .small()
                    .color(theme.warn),
                );
            }

            ui.add_space(style::SPACE_2);
            let complete = |id: u8| {
                id != 0
                    && faction
                        .buildings
                        .iter()
                        .any(|building| building.id == u16::from(id))
            };
            let cap = sf_game::rts::monument::worker_cap_with(hq, complete);
            let caps = sf_game::rts::monument::WORKER_CAP;
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Worker cap").color(theme.dim));
                badge(ui, BadgeTone::Accent, &format!("{cap}"));
                ui.label(
                    egui::RichText::new(format!(
                        "{} without a complete headquarters · {} small · {} medium · {} large",
                        caps[0], caps[1], caps[2], caps[3]
                    ))
                    .small()
                    .color(theme.mute),
                );
            });
            ui.label(
                egui::RichText::new(
                    "The cap is a constant of the game, read from the standing headquarters; \
                     no faction row stores it.",
                )
                .small()
                .color(theme.mute),
            );

            ui.add_space(style::SPACE_3);
            ui.label(egui::RichText::new("Monument").strong().color(theme.text));
            match &faction.monument {
                Some(monument) => {
                    ui.horizontal(|ui| {
                        badge(ui, BadgeTone::Neutral, &format!("0x{:03X}", monument.kind));
                        ui.label(egui::RichText::new(&monument.name).color(theme.text));
                        ui.label(
                            egui::RichText::new(format!("{} ground outline{}", 
                                monument.outline_rows
                            ,  crate::ui::widgets::plural_suffix(monument.outline_rows)))
                            .small()
                            .color(theme.mute),
                        );
                        if widgets::button(
                            ui,
                            ButtonKind::Ghost,
                            None,
                            "Open object row",
                            true,
                            "the object that raises the faction's workers",
                        )
                        .clicked()
                        {
                            state.open_row = Some((OBJECTS, i64::from(monument.kind)));
                        }
                    });
                }
                None => {
                    ui.label(
                        egui::RichText::new(
                            "No monument object: the checklist's Monument object row names it.",
                        )
                        .small()
                        .color(theme.error),
                    );
                }
            }

            ui.add_space(style::SPACE_3);
            ui.horizontal(|ui| {
                ui.label(
                    egui::RichText::new("Worker runes")
                        .strong()
                        .color(theme.text),
                );
                badge(
                    ui,
                    if faction.worker_runes.is_empty() {
                        BadgeTone::Error
                    } else {
                        BadgeTone::Ok
                    },
                    &format!("{}", faction.worker_runes.len()),
                );
                ui.label(
                    egui::RichText::new(format!("rune race {}", faction.rune_race))
                        .small()
                        .color(theme.mute),
                );
            });
            egui::ScrollArea::vertical()
                .id_salt("faction_rune_list")
                .max_height(168.0)
                .auto_shrink([false, true])
                .show(ui, |ui| {
                    for rune in &faction.worker_runes {
                        let subtitle = format!(
                            "item #{} · creature #{} · level {}",
                            rune.item, rune.creature, rune.level
                        );
                        let row = ListRow {
                            icon: Some(Icon::Rune),
                            selected: state.rune == Some(rune.item),
                            subtitle: Some(subtitle.as_str()),
                            ..ListRow::new(rune.name.as_str())
                        };
                        if widgets::list_row(ui, egui::Id::unique(("faction_rune", rune.item)), row)
                            .clicked()
                        {
                            state.rune = Some(rune.item);
                        }
                    }
                });
            if let Some(rune) = state
                .rune
                .and_then(|item| faction.worker_runes.iter().find(|rune| rune.item == item))
            {
                ui.horizontal(|ui| {
                    let creature =
                        doc.display_name(super::model::CREATURES, i64::from(rune.creature));
                    ui.label(
                        egui::RichText::new(format!(
                            "worker body: #{} {}",
                            rune.creature,
                            creature.trim()
                        ))
                        .small()
                        .color(theme.dim),
                    );
                    if widgets::button(
                        ui,
                        ButtonKind::Ghost,
                        None,
                        "Open rune row",
                        true,
                        "the worker rune item the monument offers",
                    )
                    .clicked()
                    {
                        state.open_row = Some((ITEMS, i64::from(rune.item)));
                    }
                    if rune.icon.is_some()
                        && widgets::button(
                            ui,
                            ButtonKind::Ghost,
                            None,
                            "Open icon row",
                            true,
                            "the icon the rune button draws",
                        )
                        .clicked()
                    {
                        state.open_row = Some((ITEM_UI, i64::from(rune.item)));
                    }
                });
            }
            // The worker body: the engine's six are hard-coded; chunk 2038 lets a race name its
            // own body items (plain / employed) from the shipped figure-part library.
            let engine_race = doc
                .value_of(RACE_EXTENSION, i64::from(faction.race), "EngineRace")
                .and_then(|v| v.as_i64())
                .and_then(|n| u8::try_from(n).ok())
                .filter(|n| (1..=6).contains(n))
                .unwrap_or(faction.race);
            let default_body = sf_game::rts::workers::worker_body(engine_race);
            let current_body = faction.worker_body.or(default_body);
            if let Some((plain, employed)) = current_body {
                let mut bodies: Vec<(u16, String)> = doc
                    .keys(ITEMS)
                    .into_iter()
                    .filter_map(|key| {
                        let item = u16::try_from(key).ok()?;
                        let type1 = doc
                            .value_of(ITEMS, key, "ItemType1")
                            .and_then(|v| v.as_i64())?;
                        let type2 = doc
                            .value_of(ITEMS, key, "ItemType2")
                            .and_then(|v| v.as_i64())?;
                        if type1 != 1 || !matches!(type2, 11 | 13) {
                            return None;
                        }
                        let name = doc.display_name(ITEMS, key);
                        let lower = name.to_ascii_lowercase();
                        let wanted = lower.contains("worker")
                            || [
                                "skeleton", "zombie", "ghoul", "spectre", "wraith", "undead",
                            ]
                            .iter()
                            .any(|word| lower.contains(word));
                        wanted.then(|| (item, name.trim().to_string()))
                    })
                    .collect();
                for item in [plain, employed] {
                    if !bodies.iter().any(|(id, _)| *id == item) {
                        bodies.push((item, doc.display_name(ITEMS, i64::from(item)).trim().to_string()));
                    }
                }
                bodies.sort_by(|a, b| a.1.cmp(&b.1).then(a.0.cmp(&b.0)));
                let label_of = |item: u16| {
                    bodies
                        .iter()
                        .find(|(id, _)| *id == item)
                        .map_or_else(|| format!("#{item}"), |(id, name)| format!("#{id} {name}"))
                };
                let mut picked_plain = plain;
                let mut picked_employed = employed;
                ui.add_space(style::SPACE_2);
                let default_label = default_body.map_or_else(
                    || "none".to_string(),
                    |(plain, employed)| format!("#{plain}/#{employed}"),
                );
                ui.horizontal_wrapped(|ui| {
                    ui.label(
                        egui::RichText::new("Worker body")
                            .strong()
                            .color(theme.text),
                    );
                    ui.label(
                        egui::RichText::new(if faction.worker_body.is_some() {
                            format!(
                                "chunk 2038 (engine race {engine_race} default: {default_label})"
                            )
                        } else {
                            format!(
                                "engine race {engine_race} default {default_label} (chunk 2038 overrides it)"
                            )
                        })
                        .small()
                        .color(theme.mute),
                    );
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(egui::RichText::new("Plain").small().color(theme.dim));
                    egui::ComboBox::from_id_salt("faction_worker_body_plain")
                        .selected_text(label_of(picked_plain))
                        .width(210.0)
                        .show_ui(ui, |ui| {
                            for (item, name) in &bodies {
                                ui.selectable_value(
                                    &mut picked_plain,
                                    *item,
                                    format!("#{item} {name}"),
                                );
                            }
                        });
                    ui.label(egui::RichText::new("Employed").small().color(theme.dim));
                    egui::ComboBox::from_id_salt("faction_worker_body_employed")
                        .selected_text(label_of(picked_employed))
                        .width(210.0)
                        .show_ui(ui, |ui| {
                            for (item, name) in &bodies {
                                ui.selectable_value(
                                    &mut picked_employed,
                                    *item,
                                    format!("#{item} {name}"),
                                );
                            }
                        });
                });
                if picked_plain != plain || picked_employed != employed {
                    match super::edits::set_worker_body(
                        doc,
                        faction.race,
                        picked_plain,
                        picked_employed,
                    ) {
                        Ok(line) => {
                            edited = true;
                            *notice = Some((false, line));
                        }
                        Err(error) => *notice = Some((true, error)),
                    }
                }
            }
            if faction.worker_runes.is_empty() {
                ui.label(
                    egui::RichText::new(
                        "No worker rune: a race without one cannot raise a worker.",
                    )
                    .small()
                    .color(theme.error),
                );
            }

            ui.add_space(style::SPACE_3);
            ui.label(
                egui::RichText::new("Start resources (fixed by the game)")
                    .strong()
                    .color(theme.text),
            );
            let unchanged = |value: &str| PropertyState::new(value, Some(value));
            let power = sf_game::rts::monument::POWER_MAX.to_string();
            widgets::property_value(
                ui,
                "Rune power",
                &power,
                &unchanged(&power),
                None,
                "a new game's (current, maximum) rune power",
            );
            let worker = sf_game::rts::monument::WORKER_POWER.to_string();
            widgets::property_value(
                ui,
                "Worker",
                &worker,
                &unchanged(&worker),
                Some("worker_rune"),
                "what one worker costs the monument's power",
            );
            let unit = sf_game::rts::monument::POWER_UNIT.to_string();
            widgets::property_value(
                ui,
                "Army unit",
                &unit,
                &unchanged(&unit),
                Some("unit.cost"),
                "what one army unit costs",
            );
            let queue = sf_game::rts::monument::MAX_QUEUE.to_string();
            widgets::property_value(
                ui,
                "Queue",
                &queue,
                &unchanged(&queue),
                None,
                "the monument's production slots",
            );
            let caps = sf_game::rts::monument::ARMY_CAP;
            let army = format!(
                "{}..{} by army level",
                caps.first().copied().unwrap_or_default(),
                caps.last().copied().unwrap_or_default()
            );
            widgets::property_value(
                ui,
                "Army cap",
                &army,
                &unchanged(&army),
                None,
                "the army level table's caps",
            );
            ui.label(
                egui::RichText::new(
                    "These are constants of the game for every race: a faction row cannot \
                     change them. The goods below are rows shared by all races.",
                )
                .small()
                .color(theme.mute),
            );

            ui.add_space(style::SPACE_3);
            ui.label(
                egui::RichText::new("Goods the kit spends (building and unit costs)")
                    .strong()
                    .color(theme.text),
            );
            if faction.resources.is_empty() {
                ui.label(
                    egui::RichText::new("The kit names no cost rows yet.")
                        .small()
                        .color(theme.mute),
                );
            } else {
                egui::Grid::new("faction_goods")
                    .num_columns(3)
                    .striped(true)
                    .spacing([16.0, 4.0])
                    .show(ui, |ui| {
                        ui.label(egui::RichText::new("Good").small().color(theme.mute));
                        ui.label(egui::RichText::new("Buildings").small().color(theme.mute));
                        ui.label(
                            egui::RichText::new("Roster units")
                                .small()
                                .color(theme.mute),
                        );
                        ui.end_row();
                        for resource in &faction.resources {
                            ui.label(&resource.name).on_hover_text(format!(
                                "good {} · global data, not copied per faction",
                                resource.good
                            ));
                            ui.label(resource.building_amount.to_string());
                            ui.label(resource.unit_amount.to_string());
                            ui.end_row();
                        }
                    });
            }
        });
    edited
}

/// Write one headquarters slot as **one** history step: the first edit of a shipped race adds its
/// own `2037` row from the values the model resolved (so the other slots, the monument kind and the
/// rune race do not change) in the same commit as the changed slot.
fn set_headquarters(
    doc: &mut TableDoc,
    faction: &Faction,
    slot: usize,
    building: u8,
) -> Result<(), String> {
    let Some((word, field)) = HQ_FIELDS.get(slot) else {
        return Err(format!("no headquarters slot {slot}"));
    };
    if building != 0
        && !faction
            .buildings
            .iter()
            .any(|candidate| candidate.id == u16::from(building))
    {
        return Err(format!(
            "building {building} is not a building of race {}",
            faction.race
        ));
    }
    let label = if building == 0 {
        "none".to_string()
    } else {
        format!(
            "#{building} {}",
            doc.display_name(super::model::BUILDINGS, i64::from(building))
        )
    };
    let name = format!(
        "{}: {} headquarters = {label}",
        faction.name,
        word.to_ascii_lowercase()
    );
    let field = *field;
    as_step(
        doc,
        name,
        |doc| -> Result<(), crate::dbedit::model::EditError> {
            let key = i64::from(faction.race);
            if doc.row_exists(RACE_EXTENSION, key) {
                return doc.set_field(RACE_EXTENSION, key, field, i64::from(building).into());
            }
            let mut edits = crate::dbedit::model::DocEdits::default();
            let mut row = crate::dbedit::model::FieldEdits::new();
            row.insert("Race".to_string(), key.into());
            if let Some((small, medium, large)) = faction.headquarters {
                for (value, name) in
                    [small, medium, large]
                        .into_iter()
                        .zip(["HeadSmall", "HeadMedium", "HeadLarge"])
                {
                    row.insert(name.to_string(), i64::from(value).into());
                }
            }
            if let Some(monument) = &faction.monument {
                row.insert(
                    "MonumentObject".to_string(),
                    i64::from(monument.kind).into(),
                );
            }
            if faction.rune_race != 0 {
                row.insert("RuneRace".to_string(), i64::from(faction.rune_race).into());
            }
            row.insert(field.to_string(), i64::from(building).into());
            edits.rows.insert((RACE_EXTENSION, key), row);
            doc.merge_doc_edits(&edits)
        },
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::super::model::RACES;
    use super::*;
    use std::path::PathBuf;

    fn document() -> Option<TableDoc> {
        let install = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|value| !value.is_empty())
            .map(PathBuf::from)?;
        TableDoc::load_install(&install).ok()
    }

    #[test]
    fn a_headquarters_edit_writes_the_race_extension_row() {
        let Some(mut doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let faction = Faction::load(&doc, 1).unwrap();
        let hq = faction.headquarters.unwrap();
        // The shipped human race has no 2037 row: the first edit writes one.
        let had_row = doc.row_exists(RACE_EXTENSION, 1);
        set_headquarters(&mut doc, &faction, 1, hq.1).unwrap();
        assert!(doc.row_exists(RACE_EXTENSION, 1));
        let after = Faction::load(&doc, 1).unwrap();
        assert_eq!(after.headquarters, Some(hq));
        if !had_row {
            assert_eq!(
                doc.value_of(RACE_EXTENSION, 1, "MonumentObject")
                    .and_then(|v| v.as_i64()),
                faction.monument.as_ref().map(|m| i64::from(m.kind))
            );
        }
    }

    #[test]
    fn a_foreign_building_is_refused() {
        let Some(mut doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let faction = Faction::load(&doc, 1).unwrap();
        let other = Faction::load(&doc, 2).unwrap();
        let foreign = other.buildings.first().unwrap().id;
        assert!(!faction
            .buildings
            .iter()
            .any(|building| building.id == foreign));
        let foreign = u8::try_from(foreign).unwrap();
        assert!(set_headquarters(&mut doc, &faction, 0, foreign).is_err());
        assert!(doc.row_exists(RACES, 1));
    }

    #[test]
    fn the_first_headquarters_edit_is_one_named_step() {
        let Some(mut doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let faction = Faction::load(&doc, 1).unwrap();
        let hq = faction.headquarters.unwrap();
        let had_row = doc.row_exists(RACE_EXTENSION, 1);
        let _ = doc.take_steps();
        set_headquarters(&mut doc, &faction, 1, hq.1).unwrap();
        let steps = doc.take_steps();
        assert_eq!(
            steps.len(),
            1,
            "the 2027 row and the changed slot are one commit"
        );
        assert_eq!(steps[0].owner(), crate::ui::history::Owner::Faction);
        assert!(
            steps[0].name().contains("medium headquarters"),
            "{}",
            steps[0].name()
        );
        if had_row {
            // A race that already has a row edits one field only.
            set_headquarters(&mut doc, &faction, 0, hq.0).unwrap();
            assert_eq!(doc.take_steps().len(), 1);
        }
    }

    #[test]
    fn the_worker_cap_reads_the_headquarters() {
        let Some(doc) = document() else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let faction = Faction::load(&doc, 1).unwrap();
        let hq = faction.headquarters.unwrap();
        let complete = |id: u8| {
            faction
                .buildings
                .iter()
                .any(|building| building.id == u16::from(id))
        };
        let cap = sf_game::rts::monument::worker_cap_with(hq, complete);
        assert!(sf_game::rts::monument::WORKER_CAP.contains(&cap));
        assert_eq!(cap, sf_game::rts::monument::WORKER_CAP[3]);
    }

    #[test]
    fn the_tab_draws_and_names_the_goods() {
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
        let mut state = EconomyState::default();
        let mut notice = None;
        let mut output = ctx.run_ui(input, |ui| {
            let edited = show(ui, &mut doc, &faction, &mut state, &mut notice);
            assert!(!edited);
        });
        output.textures_delta.clear();
        assert!(!output.shapes.is_empty());
        assert!(state.rune.is_some());
        assert!(!faction.resources.is_empty());
    }
}
