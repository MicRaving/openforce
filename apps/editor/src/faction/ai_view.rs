// SPDX-License-Identifier: GPL-3.0-or-later
//! The typed controls of the Faction editor's AI & start tab (AI-02-40..42, EDITOR-FACTION-14):
//! one race's sparse profile, field by field. Every control names its bounds from the schema
//! (`sf_ai::profile`) and every committed change is one named History step
//! ([`super::ai::AiDoc::change`]); a field with no override is **Automatic**.
//!
//! The same [`Edit`] is what a button sends and what the `faction:ai=` scripted step sends, so a
//! scripted run walks the controls' own code.

use sf_ai::profile::{
    AiProfile, ArmyWeight, ATTACK_MARGIN_SHIFT_MAX, FIRST_RAID_DELAY_MAX, HOME_CREW_SHIFT_MAX,
    MAX_ARMY, MAX_BUILD_ORDER, WEIGHT_MAX, WEIGHT_MIN,
};
use sf_ai::Defence;

use super::ai::AiDoc;
use super::model::Faction;
use crate::ui::icons::Icon;
use crate::ui::style;
use crate::ui::widgets::{self, badge, BadgeTone, ButtonKind};

/// The sim's ticks in a second: the first raid's delay is shown in seconds and stored in ticks.
const TICKS_PER_SECOND: i32 = 10;
/// The width of a field's name column.
const LABEL_WIDTH: f32 = 128.0;
/// The width of a field's slider.
const SLIDER_WIDTH: f32 = 190.0;

/// The weight a unit gets when it is added: the middle of the schema's range.
const ADD_WEIGHT: u8 = (WEIGHT_MIN + WEIGHT_MAX) / 2;

/// One change to a race's profile.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Edit {
    Defence(Option<Defence>),
    AttackMargin(Option<f32>),
    FirstRaidDelay(Option<i32>),
    HomeCrew(Option<i8>),
    /// Put a building at the end of the build order.
    AddBuilding(u16),
    /// Move the build order's entry at this index one place up (`true`) or down.
    MoveBuilding(usize, bool),
    RemoveBuilding(usize),
    /// Put a unit in the army list with this weight.
    AddUnit(u16, u8),
    Weight(u16, u8),
    RemoveUnit(u16),
    /// Every field back to Automatic.
    Reset,
}

/// What a preset is called on the tab.
pub fn defence_label(preset: Option<Defence>) -> &'static str {
    match preset {
        None => "Automatic",
        Some(Defence::Light) => "Light",
        Some(Defence::Choke) => "Choke points",
        Some(Defence::Fortified) => "Fortified",
    }
}

/// How many of the six fields a profile overrides.
pub fn override_count(profile: &AiProfile) -> usize {
    [
        profile.attack_margin_shift.is_some(),
        profile.first_raid_delay.is_some(),
        profile.home_crew_shift.is_some(),
        profile.defence.is_some(),
        profile.build_order.is_some(),
        profile.army.is_some(),
    ]
    .into_iter()
    .filter(|set| *set)
    .count()
}

/// The profile in a few words: `Automatic`, or `3 overrides: defence fortified, ...`.
pub fn summary(profile: &AiProfile) -> String {
    let mut parts = Vec::new();
    if let Some(preset) = profile.defence {
        parts.push(format!("defence {}", preset.name()));
    }
    if let Some(shift) = profile.attack_margin_shift {
        parts.push(format!("attack margin {shift:+.2}"));
    }
    if let Some(delay) = profile.first_raid_delay {
        parts.push(format!("first raid {delay:+} ticks"));
    }
    if let Some(shift) = profile.home_crew_shift {
        parts.push(format!("home crew {shift:+}"));
    }
    if let Some(order) = &profile.build_order {
        let ids: Vec<String> = order.iter().map(u16::to_string).collect();
        parts.push(format!("build order {}", ids.join(" ")));
    }
    if let Some(army) = &profile.army {
        let ids: Vec<String> = army
            .iter()
            .map(|w| format!("{}:{}", w.unit, w.weight))
            .collect();
        parts.push(format!("army {}", ids.join(" ")));
    }
    if parts.is_empty() {
        "Automatic".to_string()
    } else {
        format!(
            "{} override{}: {}",
            parts.len(),
            crate::ui::widgets::plural_suffix(parts.len()),
            parts.join(", ")
        )
    }
}

/// The names a profile's lists use that the faction's kit does not have. The game skips them
/// (a mod's data may be read by a build without that race), so this is a warning, not an error.
pub fn unknown_names(faction: &Faction, profile: &AiProfile) -> Vec<String> {
    let mut out = Vec::new();
    for id in profile.build_order() {
        if !faction.buildings.iter().any(|b| b.id == *id) {
            out.push(format!("building {id}"));
        }
    }
    for entry in profile.army.iter().flatten() {
        if !faction.units.iter().any(|u| u.roster && u.id == entry.unit) {
            out.push(format!("unit {}", entry.unit));
        }
    }
    out
}

fn building_label(faction: &Faction, id: u16) -> String {
    faction.buildings.iter().find(|b| b.id == id).map_or_else(
        || format!("building {id} (not in this kit)"),
        |b| format!("{} (#{id})", b.name),
    )
}

fn unit_label(faction: &Faction, id: u16) -> String {
    faction
        .units
        .iter()
        .find(|u| u.roster && u.id == id)
        .map_or_else(
            || format!("unit {id} (not in this roster)"),
            |u| format!("{} (#{id})", u.name),
        )
}

/// The buildings of the kit the build order does not list yet.
pub fn free_buildings(faction: &Faction, profile: &AiProfile) -> Vec<u16> {
    faction
        .buildings
        .iter()
        .map(|b| b.id)
        .filter(|id| !profile.build_order().contains(id))
        .collect()
}

/// The monument roster's units the army list does not weigh yet.
pub fn free_units(faction: &Faction, profile: &AiProfile) -> Vec<u16> {
    faction
        .roster_units()
        .into_iter()
        .map(|u| u.id)
        .filter(|id| profile.weight_of(*id) == 0)
        .collect()
}

/// Apply one change to the faction's profile as one named History step. `Ok(false)` when it
/// changes nothing; an `Err` is the schema's (or the broken file's) refusal.
pub fn apply(doc: &mut AiDoc, faction: &Faction, edit: Edit) -> Result<bool, String> {
    let mut profile = doc.profile(faction.race);
    let sentence = match edit {
        Edit::Defence(preset) => {
            profile.defence = preset;
            format!("defence = {}", defence_label(preset))
        }
        Edit::AttackMargin(shift) => {
            profile.attack_margin_shift = shift;
            shift.map_or_else(
                || "attack margin = Automatic".to_string(),
                |s| format!("attack margin {s:+.2}"),
            )
        }
        Edit::FirstRaidDelay(delay) => {
            profile.first_raid_delay = delay;
            delay.map_or_else(
                || "first raid = Automatic".to_string(),
                |d| format!("first raid {:+} s", d / TICKS_PER_SECOND),
            )
        }
        Edit::HomeCrew(shift) => {
            profile.home_crew_shift = shift;
            shift.map_or_else(
                || "home crew = Automatic".to_string(),
                |s| format!("home crew {s:+}"),
            )
        }
        Edit::AddBuilding(id) => {
            let mut order = profile.build_order.take().unwrap_or_default();
            order.push(id);
            profile.build_order = Some(order);
            format!("build order adds {}", building_label(faction, id))
        }
        Edit::MoveBuilding(at, up) => {
            let mut order = profile.build_order.take().unwrap_or_default();
            let other = if up { at.checked_sub(1) } else { Some(at + 1) };
            let Some(other) = other.filter(|o| *o < order.len() && at < order.len()) else {
                return Ok(false);
            };
            let moved = order.get(at).copied().unwrap_or_default();
            order.swap(at, other);
            profile.build_order = Some(order);
            format!(
                "build order moves {} {}",
                building_label(faction, moved),
                if up { "up" } else { "down" }
            )
        }
        Edit::RemoveBuilding(at) => {
            let mut order = profile.build_order.take().unwrap_or_default();
            if at >= order.len() {
                return Ok(false);
            }
            let gone = order.remove(at);
            profile.build_order = Some(order);
            format!("build order drops {}", building_label(faction, gone))
        }
        Edit::AddUnit(unit, weight) => {
            let mut army = profile.army.take().unwrap_or_default();
            army.push(ArmyWeight { unit, weight });
            profile.army = Some(army);
            format!("army adds {} (weight {weight})", unit_label(faction, unit))
        }
        Edit::Weight(unit, weight) => {
            for entry in profile.army.iter_mut().flatten() {
                if entry.unit == unit {
                    entry.weight = weight;
                }
            }
            format!("army weight of {} = {weight}", unit_label(faction, unit))
        }
        Edit::RemoveUnit(unit) => {
            if let Some(army) = profile.army.as_mut() {
                army.retain(|entry| entry.unit != unit);
            }
            format!("army drops {}", unit_label(faction, unit))
        }
        Edit::Reset => {
            profile = AiProfile::default();
            "all fields Automatic".to_string()
        }
    };
    doc.change(
        faction.race,
        profile,
        format!("{}: AI {sentence}", faction.name),
    )
}

/// Read a `faction:ai=` argument: `defence,automatic|light|choke|fortified`,
/// `margin,SHIFT|automatic`, `delay,TICKS|automatic`, `crew,N|automatic`,
/// `add-building[,ID]`, `up,INDEX`, `down,INDEX`, `remove-building,INDEX`,
/// `add-unit[,ID[,WEIGHT]]`, `weight,ID,WEIGHT`, `remove-unit,ID` and `reset`. A missing id
/// takes the first one the list does not hold yet.
pub fn parse_edit(faction: &Faction, doc: &AiDoc, text: &str) -> Result<Edit, String> {
    let mut words = text.split(',').map(str::trim);
    let verb = words.next().unwrap_or_default().to_ascii_lowercase();
    let first = words.next().unwrap_or_default();
    let second = words.next().unwrap_or_default();
    let number = |what: &str, word: &str| -> Result<i64, String> {
        word.parse::<i64>()
            .map_err(|_| format!("faction:ai={what} needs a number, not '{word}'"))
    };
    let automatic = first.eq_ignore_ascii_case("automatic");
    let profile = doc.profile(faction.race);
    let id = |what: &str, word: &str| -> Result<u16, String> {
        u16::try_from(number(what, word)?).map_err(|_| format!("faction:ai={what}: bad id"))
    };
    let weight = |what: &str, word: &str| -> Result<u8, String> {
        u8::try_from(number(what, word)?).map_err(|_| format!("faction:ai={what}: bad weight"))
    };
    Ok(match verb.as_str() {
        "defence" => Edit::Defence(if automatic {
            None
        } else {
            Some(
                Defence::parse(first)
                    .ok_or_else(|| format!("faction:ai=defence: no preset '{first}'"))?,
            )
        }),
        "margin" => Edit::AttackMargin(if automatic {
            None
        } else {
            Some(
                first
                    .parse::<f32>()
                    .map_err(|_| format!("faction:ai=margin needs a number, not '{first}'"))?,
            )
        }),
        "delay" => Edit::FirstRaidDelay(if automatic {
            None
        } else {
            Some(
                i32::try_from(number("delay", first)?)
                    .map_err(|_| "faction:ai=delay is too large".to_string())?,
            )
        }),
        "crew" => Edit::HomeCrew(if automatic {
            None
        } else {
            Some(
                i8::try_from(number("crew", first)?)
                    .map_err(|_| "faction:ai=crew is too large".to_string())?,
            )
        }),
        "add-building" => Edit::AddBuilding(if first.is_empty() {
            *free_buildings(faction, &profile)
                .first()
                .ok_or_else(|| "faction:ai=add-building: none is left".to_string())?
        } else {
            id("add-building", first)?
        }),
        "up" | "down" => Edit::MoveBuilding(
            usize::try_from(number(&verb, first)?)
                .map_err(|_| "faction:ai: bad index".to_string())?,
            verb == "up",
        ),
        "remove-building" => Edit::RemoveBuilding(
            usize::try_from(number("remove-building", first)?)
                .map_err(|_| "faction:ai: bad index".to_string())?,
        ),
        "add-unit" => {
            let unit = if first.is_empty() {
                *free_units(faction, &profile)
                    .first()
                    .ok_or_else(|| "faction:ai=add-unit: none is left".to_string())?
            } else {
                id("add-unit", first)?
            };
            Edit::AddUnit(
                unit,
                if second.is_empty() {
                    ADD_WEIGHT
                } else {
                    weight("add-unit", second)?
                },
            )
        }
        "weight" => Edit::Weight(id("weight", first)?, weight("weight", second)?),
        "remove-unit" => Edit::RemoveUnit(id("remove-unit", first)?),
        "reset" => Edit::Reset,
        other => return Err(format!("faction:ai does not know '{other}'")),
    })
}

/// The value a slider is being dragged to, held until the drag ends so a drag is one step.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Draft {
    Margin(f32),
    Delay(i32),
    Crew(i8),
}

/// The tab's own state.
#[derive(Default)]
pub struct AiTabState {
    draft: Option<(u8, Draft)>,
}

/// Draw the profile card. Returns the change a control committed this frame, if any.
pub fn card(
    ui: &mut egui::Ui,
    faction: &Faction,
    doc: &AiDoc,
    state: &mut AiTabState,
) -> Option<Edit> {
    let theme = style::theme(ui.ctx());
    let profile = doc.profile(faction.race);
    let mut edit = None;
    let editable = doc.error().is_none();
    ui.horizontal(|ui| {
        ui.label(Icon::Cpu.rich(style::ICON, theme.accent));
        ui.label(
            egui::RichText::new("Faction AI profile")
                .strong()
                .color(theme.text),
        );
        let count = override_count(&profile);
        if count == 0 {
            badge(ui, BadgeTone::Neutral, "Automatic");
        } else {
            badge(
                ui,
                BadgeTone::Accent,
                &format!(
                    "{count} override{}",
                    crate::ui::widgets::plural_suffix(count)
                ),
            );
        }
        if widgets::button(
            ui,
            ButtonKind::Ghost,
            Some(Icon::Undo),
            "Reset to Automatic",
            editable && count > 0,
            "drop every override of this race: the difficulty and the race's data decide again",
        )
        .clicked()
        {
            edit = Some(Edit::Reset);
        }
    });
    ui.label(
        egui::RichText::new(format!(
            "Overrides for race {} on top of the difficulty, saved to the mod's ai/profiles.json \
             and read when a free game starts. A field left at Automatic changes nothing.",
            faction.race
        ))
        .small()
        .color(theme.dim),
    );
    if let Some(why) = doc.error() {
        ui.colored_label(
            theme.error,
            format!("The controls are off, and the file is left as it is: {why}"),
        );
    }
    let unknown = unknown_names(faction, &profile);
    if !unknown.is_empty() {
        ui.colored_label(
            theme.warn,
            format!(
                "Not in this race's kit, so the game skips them: {}",
                unknown.join(", ")
            ),
        );
    }
    ui.add_enabled_ui(editable, |ui| {
        ui.add_space(style::SPACE_2);
        if let Some(next) = defence_row(ui, &profile) {
            edit = Some(next);
        }
        if let Some(next) = number_rows(ui, faction.race, &profile, state) {
            edit = Some(next);
        }
        ui.add_space(style::SPACE_3);
        if let Some(next) = build_order_list(ui, faction, &profile) {
            edit = Some(next);
        }
        ui.add_space(style::SPACE_3);
        if let Some(next) = army_list(ui, faction, &profile) {
            edit = Some(next);
        }
    });
    edit
}

/// A field's name column.
fn field_label(ui: &mut egui::Ui, text: &str, tip: &str) {
    let theme = style::theme(ui.ctx());
    ui.add_sized(
        [LABEL_WIDTH, style::CONTROL_SMALL],
        egui::Label::new(egui::RichText::new(text).color(theme.dim)).halign(egui::Align::Min),
    )
    .on_hover_text(tip);
}

/// D8's control: the defence preset.
fn defence_row(ui: &mut egui::Ui, profile: &AiProfile) -> Option<Edit> {
    let mut chosen = profile.defence;
    let mut edit = None;
    ui.horizontal_wrapped(|ui| {
        field_label(
            ui,
            "Defence",
            "Light: the army musters at home. Choke points: it rallies at a pass and a small \
             home guard answers a raid. Fortified: a larger guard and a tower at every pass. \
             Automatic keeps the difficulty's own preset.",
        );
        if let Some(next) = widgets::segmented(
            ui,
            &mut chosen,
            &[
                None,
                Some(Defence::Light),
                Some(Defence::Choke),
                Some(Defence::Fortified),
            ],
            |preset| defence_label(preset).to_string(),
        ) {
            edit = Some(Edit::Defence(next));
        }
    });
    edit
}

/// One row of an optional number: a switch (off is Automatic) and, when on, its slider. The
/// value is committed when the drag ends (or at once for a click), so a drag is one step.
#[allow(clippy::too_many_arguments)]
fn number_row<T>(
    ui: &mut egui::Ui,
    label: &str,
    tip: &str,
    current: Option<T>,
    start: T,
    range: std::ops::RangeInclusive<T>,
    step: f64,
    decimals: usize,
    held: &mut Option<T>,
    suffix: &str,
) -> Option<Option<T>>
where
    T: egui::emath::Numeric,
{
    let theme = style::theme(ui.ctx());
    let mut out = None;
    ui.horizontal(|ui| {
        field_label(ui, label, tip);
        let mut on = current.is_some();
        if widgets::toggle(ui, &mut on, "override this field (off: Automatic)").clicked() {
            out = Some(on.then_some(start));
        }
        let Some(value) = current else {
            ui.label(egui::RichText::new("Automatic").color(theme.mute));
            return;
        };
        let mut shown = held.unwrap_or(value);
        ui.spacing_mut().slider_width = SLIDER_WIDTH;
        let response = ui
            .add(
                egui::Slider::new(&mut shown, range)
                    .step_by(step)
                    .fixed_decimals(decimals)
                    .suffix(suffix)
                    .update_while_editing(false),
            )
            .on_hover_text(tip);
        if response.dragged() {
            *held = Some(shown);
        } else if response.drag_stopped() || response.changed() {
            *held = None;
            out = Some(Some(shown));
        }
    });
    out
}

fn number_rows(
    ui: &mut egui::Ui,
    race: u8,
    profile: &AiProfile,
    state: &mut AiTabState,
) -> Option<Edit> {
    let held = state.draft.filter(|(r, _)| *r == race).map(|(_, d)| d);
    let mut next_draft = None;
    let mut edit = None;

    let mut margin = match held {
        Some(Draft::Margin(v)) => Some(v),
        _ => None,
    };
    if let Some(value) = number_row(
        ui,
        "Attack margin",
        "added to the difficulty's attack margin: how much stronger the seat wants to be \
         before it attacks (-0.20 to +0.20, the result stays in 0.5 to 2.0)",
        profile.attack_margin_shift,
        0.0,
        -ATTACK_MARGIN_SHIFT_MAX..=ATTACK_MARGIN_SHIFT_MAX,
        0.01,
        2,
        &mut margin,
        "",
    ) {
        // Rounded to the step: the file reads 0.1, not 0.099999994.
        edit = Some(Edit::AttackMargin(
            value.map(|v| (v * 100.0).round() / 100.0),
        ));
    }
    if let Some(v) = margin {
        next_draft = Some(Draft::Margin(v));
    }

    let seconds_max = FIRST_RAID_DELAY_MAX / TICKS_PER_SECOND;
    let mut delay = match held {
        Some(Draft::Delay(v)) => Some(v),
        _ => None,
    };
    if let Some(value) = number_row(
        ui,
        "First raid delay",
        "game seconds added to the script's wait before the first wave (negative is earlier; \
         -600 to +600 s). Stored in ticks, ten a second",
        profile.first_raid_delay.map(|d| d / TICKS_PER_SECOND),
        0,
        -seconds_max..=seconds_max,
        10.0,
        0,
        &mut delay,
        " s",
    ) {
        edit = Some(Edit::FirstRaidDelay(value.map(|s| s * TICKS_PER_SECOND)));
    }
    if let Some(v) = delay {
        next_draft = Some(Draft::Delay(v));
    }

    let mut crew = match held {
        Some(Draft::Crew(v)) => Some(v),
        _ => None,
    };
    if let Some(value) = number_row(
        ui,
        "Home crew",
        "figures added to the crew the seat keeps at its home point; the wave is the army \
         above it (-3 to +3, the result stays in 2 to 8)",
        profile.home_crew_shift,
        0,
        -HOME_CREW_SHIFT_MAX..=HOME_CREW_SHIFT_MAX,
        1.0,
        0,
        &mut crew,
        "",
    ) {
        edit = Some(Edit::HomeCrew(value));
    }
    if let Some(v) = crew {
        next_draft = Some(Draft::Crew(v));
    }
    state.draft = next_draft.map(|draft| (race, draft));
    edit
}

/// A combo that adds the picked entry at once.
fn add_combo(
    ui: &mut egui::Ui,
    salt: &str,
    words: &str,
    items: &[(u16, String)],
    enabled: bool,
) -> Option<u16> {
    let mut picked = None;
    ui.add_enabled_ui(enabled && !items.is_empty(), |ui| {
        egui::ComboBox::from_id_salt(salt)
            .selected_text(words)
            .width(260.0)
            .show_ui(ui, |ui| {
                for (id, name) in items {
                    if ui.selectable_label(false, name).clicked() {
                        picked = Some(*id);
                    }
                }
            });
    });
    picked
}

fn list_heading(ui: &mut egui::Ui, title: &str, explain: &str) {
    let theme = style::theme(ui.ctx());
    ui.label(egui::RichText::new(title).strong().color(theme.text));
    ui.label(egui::RichText::new(explain).small().color(theme.mute));
}

fn build_order_list(ui: &mut egui::Ui, faction: &Faction, profile: &AiProfile) -> Option<Edit> {
    let theme = style::theme(ui.ctx());
    let mut edit = None;
    list_heading(
        ui,
        "Build order",
        "Listed buildings come first inside the stage they already belong to; they never skip a \
         tier or a requirement.",
    );
    let order = profile.build_order();
    if order.is_empty() {
        ui.label(egui::RichText::new("Automatic: the seat's own order").color(theme.mute));
    }
    for (at, id) in order.iter().enumerate() {
        ui.horizontal(|ui| {
            ui.label(egui::RichText::new(format!("{}.", at + 1)).color(theme.mute));
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                None,
                "Earlier",
                at > 0,
                "build it earlier",
            )
            .clicked()
            {
                edit = Some(Edit::MoveBuilding(at, true));
            }
            if widgets::button(
                ui,
                ButtonKind::Ghost,
                None,
                "Later",
                at + 1 < order.len(),
                "build it later",
            )
            .clicked()
            {
                edit = Some(Edit::MoveBuilding(at, false));
            }
            if widgets::icon_button(ui, Icon::Close, "drop it from the order", true).clicked() {
                edit = Some(Edit::RemoveBuilding(at));
            }
            ui.label(egui::RichText::new(building_label(faction, *id)).color(theme.text));
        });
    }
    let items: Vec<(u16, String)> = free_buildings(faction, profile)
        .into_iter()
        .map(|id| (id, building_label(faction, id)))
        .collect();
    if let Some(id) = add_combo(
        ui,
        "ai_add_building",
        "Add a building…",
        &items,
        order.len() < MAX_BUILD_ORDER,
    ) {
        edit = Some(Edit::AddBuilding(id));
    }
    edit
}

fn army_list(ui: &mut egui::Ui, faction: &Faction, profile: &AiProfile) -> Option<Edit> {
    let theme = style::theme(ui.ctx());
    let mut edit = None;
    list_heading(
        ui,
        "Preferred army",
        "A weight ranks a unit among the ones the seat could train anyway (1 weak, 5 strong). It \
         unlocks nothing and changes no cost.",
    );
    let army = profile.army.as_deref().unwrap_or_default();
    if army.is_empty() {
        ui.label(egui::RichText::new("Automatic: the match's own taste").color(theme.mute));
    }
    for entry in army {
        ui.horizontal(|ui| {
            if widgets::icon_button(ui, Icon::Close, "drop it from the list", true).clicked() {
                edit = Some(Edit::RemoveUnit(entry.unit));
            }
            let mut weight = entry.weight;
            let weights: Vec<u8> = (WEIGHT_MIN..=WEIGHT_MAX).collect();
            if let Some(next) = widgets::segmented(ui, &mut weight, &weights, |w| format!(" {w} "))
            {
                edit = Some(Edit::Weight(entry.unit, next));
            }
            ui.label(egui::RichText::new(unit_label(faction, entry.unit)).color(theme.text));
        });
    }
    let items: Vec<(u16, String)> = free_units(faction, profile)
        .into_iter()
        .map(|id| (id, unit_label(faction, id)))
        .collect();
    if let Some(id) = add_combo(
        ui,
        "ai_add_unit",
        "Add a roster unit…",
        &items,
        army.len() < MAX_ARMY,
    ) {
        edit = Some(Edit::AddUnit(id, ADD_WEIGHT));
    }
    edit
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use crate::faction::model::{Building, StartKit, Unit};

    fn kit() -> Faction {
        let building = |id: u16, name: &str| Building {
            id,
            name: name.to_string(),
            requires: 0,
            costs: Vec::new(),
            upgrades: Vec::new(),
            units: Vec::new(),
            outline_rows: 0,
        };
        let unit = |id: u16, name: &str| Unit {
            id,
            name: name.to_string(),
            creature: 0,
            costs: Vec::new(),
            requires: Vec::new(),
            equipment_rows: 0,
            spell_rows: 0,
            loot_rows: 0,
            roster: true,
        };
        Faction {
            race: 3,
            faction: 3,
            name: "Elves".to_string(),
            name_text: 0,
            source_race: None,
            ai: None,
            ai_error: None,
            rune_race: 3,
            worker_body: None,
            headquarters: None,
            monument: None,
            buildings: vec![building(40, "Bowyer"), building(26, "Small Hall")],
            units: vec![unit(550, "Archer"), unit(552, "Rider")],
            worker_runes: Vec::new(),
            plans: Vec::new(),
            relations: Vec::new(),
            incoming_relations: Vec::new(),
            resources: Vec::new(),
            start: StartKit::default(),
        }
    }

    /// A window the card is drawn into, with a real pointer.
    struct Card {
        ctx: egui::Context,
        state: AiTabState,
    }

    impl Card {
        fn new() -> Card {
            Card {
                ctx: egui::Context::default(),
                state: AiTabState::default(),
            }
        }

        /// Draw one frame with these events; the committed edit and the drawn words with their
        /// centres.
        fn frame(
            &mut self,
            doc: &AiDoc,
            events: Vec<egui::Event>,
        ) -> (Option<Edit>, Vec<(String, egui::Pos2)>) {
            let input = egui::RawInput {
                screen_rect: Some(egui::Rect::from_min_size(
                    egui::Pos2::ZERO,
                    egui::vec2(700.0, 900.0),
                )),
                events,
                ..egui::RawInput::default()
            };
            let faction = kit();
            let mut edit = None;
            let state = &mut self.state;
            let mut output = self.ctx.run_pass(input, |ctx| {
                crate::ui::style::apply(ctx);
                ctx.root_ui(|ui| {
                    if let Some(next) = card(ui, &faction, doc, state) {
                        edit = Some(next);
                    }
                });
            });
            output.textures_delta.clear();
            let mut words = Vec::new();
            for clipped in &output.shapes {
                texts(&clipped.shape, &mut words);
            }
            (edit, words)
        }

        /// Press and release on the `nth` drawn occurrence of `word`: the edit it commits.
        fn click(&mut self, doc: &AiDoc, word: &str, nth: usize) -> Option<Edit> {
            self.frame(doc, Vec::new());
            let (_, words) = self.frame(doc, Vec::new());
            let at = words
                .iter()
                .filter(|(text, _)| text.trim() == word)
                .nth(nth)
                .unwrap_or_else(|| panic!("'{word}' is not drawn: {words:?}"))
                .1;
            let button = |pressed| egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            };
            let (first, _) = self.frame(doc, vec![egui::Event::PointerMoved(at), button(true)]);
            let (second, _) = self.frame(doc, vec![button(false)]);
            first.or(second)
        }
    }

    fn texts(shape: &egui::Shape, out: &mut Vec<(String, egui::Pos2)>) {
        match shape {
            egui::Shape::Text(text) => out.push((
                text.galley.text().to_string(),
                text.pos + text.galley.rect.center().to_vec2(),
            )),
            egui::Shape::Vec(shapes) => shapes.iter().for_each(|s| texts(s, out)),
            _ => {}
        }
    }

    #[test]
    fn the_real_controls_commit_one_edit_per_click() {
        let faction = kit();
        let mut doc = AiDoc::default();
        let mut card = Card::new();
        // D8's control: the segmented preset.
        let edit = card.click(&doc, "Fortified", 0);
        assert_eq!(edit, Some(Edit::Defence(Some(Defence::Fortified))));
        assert_eq!(apply(&mut doc, &faction, edit.unwrap()), Ok(true));
        // The list's own buttons.
        apply(&mut doc, &faction, Edit::AddBuilding(40)).unwrap();
        apply(&mut doc, &faction, Edit::AddBuilding(26)).unwrap();
        let edit = card.click(&doc, "Later", 0);
        assert_eq!(edit, Some(Edit::MoveBuilding(0, false)));
        apply(&mut doc, &faction, edit.unwrap()).unwrap();
        assert_eq!(doc.profile(3).build_order(), &[26, 40]);
        apply(&mut doc, &faction, Edit::AddUnit(550, 3)).unwrap();
        let edit = card.click(&doc, "5", 0);
        assert_eq!(edit, Some(Edit::Weight(550, 5)));
        apply(&mut doc, &faction, edit.unwrap()).unwrap();
        assert_eq!(doc.profile(3).weight_of(550), 5);
        // Reset is one edit too, and an idle frame commits nothing.
        assert_eq!(
            card.click(
                &doc,
                &format!("{}  Reset to Automatic", Icon::Undo.glyph()),
                0
            ),
            Some(Edit::Reset)
        );
        assert_eq!(card.frame(&doc, Vec::new()).0, None);
    }

    #[test]
    fn the_words_name_a_profile_and_the_ids_the_kit_lacks() {
        let faction = kit();
        assert_eq!(summary(&AiProfile::default()), "Automatic");
        let profile = AiProfile {
            defence: Some(Defence::Choke),
            build_order: Some(vec![40, 999]),
            army: Some(vec![ArmyWeight { unit: 7, weight: 2 }]),
            ..AiProfile::default()
        };
        assert_eq!(override_count(&profile), 3);
        assert_eq!(
            summary(&profile),
            "3 overrides: defence choke, build order 40 999, army 7:2"
        );
        assert_eq!(
            unknown_names(&faction, &profile),
            ["building 999", "unit 7"]
        );
        assert_eq!(free_buildings(&faction, &profile), [26]);
        assert_eq!(free_units(&faction, &profile), [550, 552]);
    }

    #[test]
    fn the_scripted_words_are_the_controls_edits() {
        let faction = kit();
        let doc = AiDoc::default();
        let parse = |text: &str| parse_edit(&faction, &doc, text);
        assert_eq!(
            parse("defence,choke"),
            Ok(Edit::Defence(Some(Defence::Choke)))
        );
        assert_eq!(parse("defence,automatic"), Ok(Edit::Defence(None)));
        assert_eq!(parse("delay,-3000"), Ok(Edit::FirstRaidDelay(Some(-3000))));
        assert_eq!(parse("crew,automatic"), Ok(Edit::HomeCrew(None)));
        assert_eq!(parse("add-building"), Ok(Edit::AddBuilding(40)));
        assert_eq!(parse("add-unit,552,4"), Ok(Edit::AddUnit(552, 4)));
        assert!(parse("wave,5").is_err(), "there is no wave size (D7)");
        assert!(parse("margin,lots").is_err());
    }
}
