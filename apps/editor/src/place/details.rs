// SPDX-License-Identifier: GPL-3.0-or-later
//! The left bar's instance details: the selected placement as the map stores it.
//!
//! The panel shows the **instance** — which family, which index, its cell, its angle, its name
//! and its owner — and nothing twice: the type's own data (life, armour, build time, what it
//! produces) is the Data tab's `dbedit::entity_details`, which the shell draws below this panel.
//! Every value here is a byte of the map record, and every edit goes through
//! [`PlaceState`]'s one undo history.

use super::model::{Family, PlaceState, Rotation, Selection};
use super::overrides::{self, AfterReset, StatRow};
use crate::dbedit::model::TableDoc;
use crate::terrain::map::OpenMap;

/// What one stat row of the panel asked for.
enum StatAction {
    Set(StatRow, i64),
    Reset(StatRow),
}

/// A placed unit's stats: one row per stat with the type's value, this unit's value (editable),
/// an "overridden" dot and a reset; "Reset all" when anything differs (EDITOR-PLACE-02).
fn unit_stats(
    ui: &mut egui::Ui,
    state: &mut PlaceState,
    map: &mut OpenMap,
    doc: &mut TableDoc,
    index: usize,
) -> bool {
    overrides::adopt(state, doc);
    let Some(unit) = state.unit_records().get(index).map(|r| r.unit) else {
        return false;
    };
    let rows = overrides::stat_rows(doc, unit);
    if rows.is_empty() {
        return false;
    }
    let overridden = rows.iter().filter(|r| r.overridden()).count();
    let mut action = None;
    let mut reset_all = false;
    ui.add_space(4.0);
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Stats of this unit").strong());
        if overridden > 0 {
            ui.label(
                egui::RichText::new(format!("{overridden} changed"))
                    .small()
                    .color(OVERRIDE_COLOUR),
            );
            reset_all = ui
                .small_button("Reset all")
                .on_hover_text("Give this unit its type's stats again")
                .clicked();
        }
    });
    ui.add(
        egui::Label::new(
            egui::RichText::new(
                "Each value starts as the type's. Change one and only this placed unit gets it; \
             every other unit of the type keeps the type's value.",
            )
            .small()
            .weak(),
        )
        .wrap(),
    );
    // What differs from the type stands first, always in view; every stat is one fold away.
    let changed: Vec<StatRow> = rows.iter().filter(|r| r.overridden()).cloned().collect();
    if !changed.is_empty() {
        stat_grid(ui, "place-unit-stats-changed", &changed, &mut action);
    }
    egui::CollapsingHeader::new(format!("All stats ({})", rows.len()))
        .id_salt("place-unit-stats")
        .default_open(false)
        .show(ui, |ui| {
            stat_grid(ui, "place-unit-stats-grid", &rows, &mut action)
        });
    let shared = state.units_naming(unit) > 1;
    let mut edited = false;
    if reset_all {
        if let Some(base) = overrides::base_of(doc, unit) {
            edited |= state.set_unit_type(map, index, base);
            if state.units_naming(unit) == 0 {
                overrides::drop_variant(doc, unit);
            }
            state.variants_dirty = true;
            state.status = Some("this unit has its type's stats again".to_string());
        }
    }
    match action {
        Some(StatAction::Set(row, value)) => {
            match overrides::set_override(doc, unit, shared, &row.field, value.into()) {
                Ok(target) => {
                    if target != unit {
                        state.created_variants.insert(target);
                        state.set_unit_type(map, index, target);
                    }
                    state.variants_dirty = true;
                    edited = true;
                }
                Err(e) => state.status = Some(format!("the override was refused: {e}")),
            }
        }
        Some(StatAction::Reset(row)) => match overrides::reset_field(doc, unit, shared, &row.field)
        {
            Ok(AfterReset::Keep(target)) => {
                if target != unit {
                    state.created_variants.insert(target);
                    state.set_unit_type(map, index, target);
                }
                state.variants_dirty = true;
                edited = true;
            }
            Ok(AfterReset::Base(base)) => {
                edited |= state.set_unit_type(map, index, base);
                if state.units_naming(unit) == 0 {
                    overrides::drop_variant(doc, unit);
                }
                state.variants_dirty = true;
            }
            Err(e) => state.status = Some(format!("the reset was refused: {e}")),
        },
        None => {}
    }
    if edited {
        overrides::refresh_alias(state, doc);
    }
    edited
}

/// A placed unit as a story character (EDITOR-CAMPAIGN 3a): its NPC id, which the quest editor's
/// "Defeat" and dialog pickers name it by, with a **Free id** button, and its side.
fn story_fields(
    ui: &mut egui::Ui,
    state: &mut PlaceState,
    map: &mut OpenMap,
    index: usize,
) -> bool {
    let npc = state.unit_npc(index).unwrap_or(0);
    let clan = state.unit_clan(index).unwrap_or(0);
    let mut edited = false;
    let mut problem = None;
    ui.add_space(4.0);
    ui.label(egui::RichText::new("Story character").strong())
        .on_hover_text(
            "Quests and dialogs name a unit by its NPC id (the map record's +8 word; the scripts' \
             n<id>.lua and FigureDead). 0 means it is no story character.",
        );
    ui.horizontal(|ui| {
        ui.label("NPC id");
        let mut value = npc;
        let field = ui.add(egui::DragValue::new(&mut value).range(0..=u16::MAX));
        // The Campaign tab's link-unit button sent the user here: the field takes the focus once.
        if state.focus_story {
            field.request_focus();
            state.focus_story = false;
        }
        if field.changed() {
            match state.set_unit_npc(map, index, value) {
                Ok(changed) => edited |= changed,
                Err(e) => problem = Some(e),
            }
        }
        if ui
            .button("Free id")
            .on_hover_text("The first id from 62000 no unit or object of this map uses")
            .clicked()
        {
            match state.free_npc_id() {
                Some(id) => match state.set_unit_npc(map, index, id) {
                    Ok(changed) => edited |= changed,
                    Err(e) => problem = Some(e),
                },
                None => problem = Some("no free id is left".to_string()),
            }
        }
        if npc != 0 && ui.small_button("Clear").clicked() {
            match state.set_unit_npc(map, index, 0) {
                Ok(changed) => edited |= changed,
                Err(e) => problem = Some(e),
            }
        }
    });
    ui.horizontal(|ui| {
        ui.label("Side");
        let sides = state.sides(map);
        let mut chosen = clan;
        egui::ComboBox::from_id_salt(("place-unit-side", index))
            .selected_text(side_word(clan))
            .show_ui(ui, |ui| {
                for side in sides {
                    ui.selectable_value(&mut chosen, side, side_word(side));
                }
            });
        if chosen != clan {
            match state.set_unit_clan(map, index, chosen) {
                Ok(changed) => edited |= changed,
                Err(e) => problem = Some(e),
            }
        }
    })
    .response
    .on_hover_text(
        "Neutral units are wildlife: the battle rules never make them hostile, so a Defeat \
         objective on one never ends. Put an enemy in an NPC clan.",
    );
    if let Some(problem) = problem {
        state.status = Some(problem);
    }
    edited
}

/// A side's word for the picker.
fn side_word(clan: u8) -> String {
    match clan {
        0 => "Neutral (wildlife)".to_string(),
        n => format!("NPC clan {n}"),
    }
}

/// One grid of stat rows: the label (amber when overridden, the type's value on hover), this
/// unit's value, and for an overridden row the "overridden" dot and its reset.
fn stat_grid(ui: &mut egui::Ui, id: &str, rows: &[StatRow], action: &mut Option<StatAction>) {
    egui::Grid::new(id)
        .num_columns(4)
        .spacing([6.0, 2.0])
        .show(ui, |ui| {
            for row in rows {
                let label = row.field.label();
                let text = if row.overridden() {
                    egui::RichText::new(&label).color(OVERRIDE_COLOUR)
                } else {
                    egui::RichText::new(&label)
                };
                ui.label(text)
                    .on_hover_text(format!("The type's value: {}", row.global));
                let mut value = row.instance.as_i64().unwrap_or(0);
                let (lo, hi) = crate::dbedit::model::int_range(row.field.kind).unwrap_or((0, 0));
                if ui
                    .add(egui::DragValue::new(&mut value).range(lo..=hi))
                    .changed()
                {
                    *action = Some(StatAction::Set(row.clone(), value));
                }
                if row.overridden() {
                    let (rect, response) =
                        ui.allocate_exact_size(egui::vec2(10.0, 10.0), egui::Sense::hover());
                    ui.painter()
                        .circle_filled(rect.center(), 4.0, OVERRIDE_COLOUR);
                    response.on_hover_text(format!(
                        "Overridden for this unit (the type has {})",
                        row.global
                    ));
                    if ui
                        .small_button("Reset")
                        .on_hover_text(format!("Back to the type's value, {}", row.global))
                        .clicked()
                    {
                        *action = Some(StatAction::Reset(row.clone()));
                    }
                } else {
                    ui.label("");
                    ui.label("");
                }
                ui.end_row();
            }
        });
}

/// The colour of an overridden stat (ours: amber reads as "changed here").
const OVERRIDE_COLOUR: egui::Color32 = crate::ui::style::EMBER_FORGE.accent;

/// The details of the selected placement. Returns whether an edit was made.
///
/// The open map is a parameter because the map's **starting buildings** live on it
/// (`terrain::startbuildings::StartBuildingList`) rather than in [`PlaceState`].
pub fn instance_details(
    ui: &mut egui::Ui,
    state: &mut PlaceState,
    map: &mut OpenMap,
    doc: Option<&mut TableDoc>,
) -> bool {
    let selection = state.selection;
    let group = state.selected().len();
    if group > 1 {
        ui.label(
            egui::RichText::new(format!(
                "{group} elements selected · drag one to move them all · Del deletes them"
            ))
            .small()
            .strong(),
        );
        ui.label(
            egui::RichText::new("The first one's details:")
                .small()
                .weak(),
        );
    }
    let Some(family) = selection.family() else {
        ui.label(egui::RichText::new("Nothing is selected").small().weak());
        ui.label(
            egui::RichText::new(
                "Click a placed building, unit, object or start point in the map to edit it here.",
            )
            .small()
            .weak(),
        );
        return false;
    };
    let Some(index) = selection.index() else {
        return false;
    };
    let mut edited = false;
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new(family.label()).strong());
        ui.label(egui::RichText::new(format!("#{index}")).weak());
    });

    // The type's word (the table row a building/unit/object names) and its race/faction.
    // A unit with its own stats names an instance variant; its name and race are its type's.
    let kind = state.kind_of(map, selection).map(|kind| match family {
        Family::Unit => state.display_unit(kind),
        _ => kind,
    });
    if let Some(kind) = kind {
        let name = state
            .catalog_name(family, kind)
            .unwrap_or_else(|| format!("{} {}", family.label(), kind));
        ui.label(egui::RichText::new(name).strong());
        if let Some(race) = state.race_word(family, kind) {
            ui.horizontal(|ui| {
                ui.label(egui::RichText::new("Race").small());
                ui.label(egui::RichText::new(race).small());
            });
        }
    }

    let cell = state.cell_of(map, selection).unwrap_or((0, 0));
    let mut new_cell = cell;
    ui.horizontal(|ui| {
        ui.label("Position");
        let changed_x = ui
            .add(egui::DragValue::new(&mut new_cell.0).range(0..=map.side().saturating_sub(1)))
            .changed();
        let changed_y = ui
            .add(egui::DragValue::new(&mut new_cell.1).range(0..=map.side().saturating_sub(1)))
            .changed();
        if changed_x || changed_y {
            edited |= state.move_selected(map, new_cell);
        }
    });

    let rotation = Rotation::of(family);
    if rotation.rotation {
        let angle = state.angle_of(map, selection).unwrap_or(0);
        let mut new_angle = angle;
        ui.horizontal(|ui| {
            ui.label("Rotation");
            if ui
                .add(
                    egui::DragValue::new(&mut new_angle)
                        .range(0..=359)
                        .suffix("°"),
                )
                .on_hover_text(format!(
                    "whole degrees, stored in the record's {}",
                    family.angle_field().unwrap_or("angle")
                ))
                .changed()
            {
                edited |= state.set_selected_angle(map, new_angle);
            }
        });
    } else {
        ui.label(
            egui::RichText::new("This kind has no stored rotation")
                .small()
                .weak(),
        );
    }
    if !rotation.size {
        ui.label(egui::RichText::new("No stored size").small().weak())
            .on_hover_text(
                "A placement record has no size field: a unit's size is its creature row's \
                 Scaling, an object's its type's own scale.",
            );
    }

    // The owner: a building's owner word or a unit's clan — each with the race/faction, and the
    // building's owner and level are editable here (a starting building is a placement record,
    // MAP-01-P1). See [`owner_text`].
    if let Selection::Building(index) = selection {
        if let Some(record) = map.start_buildings().records().get(index).copied() {
            let mut owner = record.owner;
            ui.horizontal(|ui| {
                ui.label("Owner");
                if ui
                    .add(egui::DragValue::new(&mut owner).range(0..=15))
                    .on_hover_text(
                        "The building's owner word (0 is neutral). Saved with the map's \
                         starting buildings.",
                    )
                    .changed()
                {
                    edited |= state.set_selected_owner(map, owner);
                }
                ui.label(egui::RichText::new(owner_word(Some(record.owner))).small());
                if let Some(race) =
                    state.race_word(Family::Building, u16::from(record.building_type))
                {
                    ui.label(egui::RichText::new(race).small().weak());
                }
            });
            let mut level = record.level;
            ui.horizontal(|ui| {
                ui.label("Level");
                if ui
                    .add(egui::DragValue::new(&mut level).range(1..=99))
                    .on_hover_text("The level the game's start builds this building at")
                    .changed()
                {
                    edited |= state.set_selected_level(map, level);
                }
            });
        }
    } else if let Some(line) = owner_text(state, map, selection) {
        ui.horizontal(|ui| {
            ui.label("Owner");
            ui.label(line).on_hover_text(
                "A unit's clan is an id of the map's clan list: 0 is neutral or the animals, \
                 1..=27 are AI clans (NPCs), 28 + the player's race byte is a player's clan. \
                 The race's name comes from the race table.",
            );
        });
    }

    // The name: a start point's is its text id; the others are named by their type above.
    if let Selection::StartPoint(i) = selection {
        let id = state.start_name_id(i).unwrap_or(0);
        let text = (id != 0)
            .then(|| state.text_of_id(u16::try_from(id).unwrap_or(0)))
            .flatten();
        ui.horizontal(|ui| {
            ui.label("Name");
            match text {
                Some(text) => {
                    ui.label(text).on_hover_text(format!("text id {id}"));
                }
                None => {
                    ui.label("Unnamed")
                        .on_hover_text("the record's name word is 0");
                }
            }
        });
    }

    // A unit's neutral words: the u32 the loader passes to the figure, and the second byte.
    if let Selection::Unit(index) = selection {
        edited |= story_fields(ui, state, map, index);
    }

    // The stats: the type's (global) value, overridable for this one placed unit.
    match selection {
        Selection::Unit(index) => match doc {
            Some(doc) => edited |= unit_stats(ui, state, map, doc, index),
            None => {
                ui.label(
                    egui::RichText::new(
                        "The game data is still loading: this unit's stats appear here once it is.",
                    )
                    .small()
                    .weak(),
                );
            }
        },
        Selection::Building(_) | Selection::Object(_) | Selection::Monument(_) => {
            ui.label(
                egui::RichText::new(
                    "Stats: this kind's stats are its type's (below, and in the Data tab). The map \
                     keeps only the fields above for one placed element.",
                )
                .small()
                .weak(),
            )
            .on_hover_text(
                "A copy of a building or object type would lose its footprint and model: \
                 those tables cannot be copied by a mod's data files.",
            );
        }
        _ => {}
    }

    ui.separator();
    ui.horizontal(|ui| {
        if ui
            .button("Focus")
            .on_hover_text("Move the camera to this placement")
            .clicked()
        {
            state.focus_request = Some(cell);
        }
        if ui
            .button("Duplicate")
            .on_hover_text("Copy it one cell to the right (Ctrl+D)")
            .clicked()
        {
            edited |= state.duplicate_selected(map);
        }
        if ui
            .button("Delete")
            .on_hover_text("Remove the record (Del)")
            .clicked()
        {
            edited |= state.delete_selected(map);
        }
    });
    if rotation.size {
        ui.label(egui::RichText::new("Shift+wheel sizes it").small().weak());
    }
    edited
}

/// The owner word of a building (0 is neutral in every corpus record).
pub fn owner_word(owner: Option<u16>) -> String {
    match owner {
        Some(0) | None => "Neutral".to_string(),
        Some(owner) => format!("Player {owner}"),
    }
}

/// The owner line of a placement: a building's owner word, a unit's clan, each with its
/// race/faction word; `None` for the families whose record has no owner field.
pub fn owner_text(state: &PlaceState, map: &OpenMap, selection: Selection) -> Option<String> {
    match selection {
        Selection::Building(i) => {
            let record = map.start_buildings().records().get(i)?;
            let mut line = owner_word(Some(record.owner));
            if let Some(race) = state.race_word(Family::Building, u16::from(record.building_type)) {
                line.push_str(&format!(" \u{b7} {race}"));
            }
            Some(line)
        }
        Selection::Unit(i) => {
            let clan = state.owner_of(selection)?;
            let mut line = clan_role(clan);
            if let Some(race) = state
                .kind_of(map, selection)
                .and_then(|id| state.race_word(Family::Unit, state.display_unit(id)))
            {
                line.push_str(&format!(" \u{b7} {race}"));
            }
            if clan != 0 && !map_clan_declared(map, clan) {
                line.push_str(" \u{b7} not in this map's clan list");
            }
            let _ = i;
            Some(line)
        }
        _ => None,
    }
}

/// A clan id's role, from the engine's `SetClan` (0x006CCB20, AI-01-03): 0 is neutral (the
/// animals' clan), 1..=27 are the AI clans (NPCs), 28 is the campaign player's clan
/// (`PLAYER_CLAN = 28 + the player's race byte 0`) and above that another player's.
pub fn clan_role(clan: u8) -> String {
    match clan {
        0 => "No owner (clan 0: neutral or the animals)".to_string(),
        1..=27 => format!("NPC clan {clan}"),
        28 => format!("Player clan {clan} (the campaign player)"),
        _ => format!("Player clan {clan}"),
    }
}

/// Whether the map's own clan list (chunk `0x2E`) declares the clan: a unit whose clan id is not
/// in it is a record the map does not own.
fn map_clan_declared(map: &OpenMap, clan: u8) -> bool {
    map.document()
        .views
        .clan_ids
        .as_ref()
        .is_some_and(|list| list.bytes.contains(&clan))
}

/// The selection's family and index, for a heading line.
pub fn selection_line(selection: Selection) -> String {
    match (selection.family(), selection.index()) {
        (Some(family), Some(index)) => format!("{} #{index}", family.label()),
        _ => "Nothing selected".to_string(),
    }
}

/// Whether a family is one of the palettes' (the details panel's hint).
pub fn in_palette(family: Family) -> bool {
    matches!(family, Family::Building | Family::Unit | Family::Object)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    /// The clan id's role is the engine's `SetClan` numbering: 0 the animals' clan, 1..=27 the AI
    /// clans, 28 the campaign player and above that the other players.
    #[test]
    fn a_clans_role_is_its_number_range() {
        assert!(clan_role(0).contains("neutral"));
        assert_eq!(clan_role(7), "NPC clan 7");
        assert_eq!(clan_role(27), "NPC clan 27");
        assert!(clan_role(28).contains("campaign player"));
        assert_eq!(clan_role(31), "Player clan 31");
    }

    /// A real map's units read as a human owner line: the clan's role and the race/faction word of
    /// its type, never a bare "Clan 7" — and the map's own clan list is honoured.
    #[test]
    fn corpus_a_units_owner_reads_as_a_role_and_a_race() {
        let (Ok(install), Some(corpus)) = (
            std::env::var("SPELLFORCE_INSTALL"),
            std::env::var_os("SPELLFORCE_CORPUS"),
        ) else {
            eprintln!("skipped: SPELLFORCE_INSTALL / SPELLFORCE_CORPUS absent");
            return;
        };
        let path = std::path::PathBuf::from(corpus)
            .join("map")
            .join("lan")
            .join("Ashvale.map");
        if !path.is_file() {
            eprintln!("skipped: Ashvale absent");
            return;
        }
        let map = crate::terrain::map::OpenMap::open(&path).expect("Ashvale opens");
        let mut state = PlaceState::new();
        state.set_install(Some(std::path::Path::new(&install)), None);
        state.load(&map);
        assert!(state.has_database());
        let mut seen = 0usize;
        for index in 0..state.count(Family::Unit) {
            let selection = Selection::Unit(index);
            let Some(line) = owner_text(&state, &map, selection) else {
                continue;
            };
            let clan = state.owner_of(selection).unwrap_or(0);
            assert!(!line.starts_with("Clan "), "raw clan in {line:?}");
            if clan != 0 {
                assert!(
                    line.contains("NPC clan") || line.contains("Player clan"),
                    "{line:?}"
                );
            }
            if let Some(word) =
                state.race_word(Family::Unit, state.kind_of(&map, selection).unwrap_or(0))
            {
                assert!(line.contains(&word), "{line:?} lacks the race {word:?}");
                seen += 1;
            }
        }
        assert!(seen > 0, "no unit of Ashvale carries a catalogue race word");
        println!(
            "Ashvale: {seen} unit{} read as a role and a race",
            crate::ui::widgets::plural_suffix(seen)
        );
    }
}
