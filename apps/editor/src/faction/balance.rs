// SPDX-License-Identifier: GPL-3.0-or-later
//! The Faction editor's balance check: how a race's kit measures against the six playable races
//! (Humans, Dwarves, Elves, Trolls, Orcs, Dark Elves).
//!
//! The six are measured from the same document's tables, so the bands are the game's own facts
//! rather than numbers typed into the editor: building and root count, the build tree's depth,
//! roster units, research, unit spell rows, worker runes, the goods the kit spends, and the
//! cheapest, dearest and average building and unit cost. A measure passes when the race's value
//! lies inside the six's range (the spent-goods count has a floor of two: a race needs at least
//! two resources). The Overview tab lists the rows and the `faction.balance` probe states the
//! verdict.

use super::model::{Faction, BUILDINGS, CREATURES, RACE_EXTENSION, UNIT_SPELLS, UPGRADE_EXTENSION};
use crate::dbedit::model::TableDoc;
use crate::ui::style;
use crate::ui::widgets::{badge, BadgeTone};

/// The six playable races' engine ids.
pub const PLAYABLE: [u8; 6] = [1, 2, 3, 4, 5, 6];

/// One kit measurement.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Measure {
    Buildings,
    Roots,
    Depth,
    RosterUnits,
    Upgrades,
    SpellRows,
    Resources,
    BuildingCostMin,
    BuildingCostMax,
    BuildingCostAvg,
    UnitCostMin,
    UnitCostMax,
    UnitCostAvg,
    WorkerRunes,
}

/// Every measure, in display order.
pub const MEASURES: [Measure; 14] = [
    Measure::Buildings,
    Measure::Roots,
    Measure::Depth,
    Measure::RosterUnits,
    Measure::Upgrades,
    Measure::SpellRows,
    Measure::Resources,
    Measure::BuildingCostMin,
    Measure::BuildingCostMax,
    Measure::BuildingCostAvg,
    Measure::UnitCostMin,
    Measure::UnitCostMax,
    Measure::UnitCostAvg,
    Measure::WorkerRunes,
];

impl Measure {
    pub fn label(self) -> &'static str {
        match self {
            Measure::Buildings => "Buildings",
            Measure::Roots => "Start roots",
            Measure::Depth => "Build tree depth",
            Measure::RosterUnits => "Roster units",
            Measure::Upgrades => "Research rows",
            Measure::SpellRows => "Unit spell rows",
            Measure::Resources => "Goods spent",
            Measure::BuildingCostMin => "Cheapest building",
            Measure::BuildingCostMax => "Dearest building",
            Measure::BuildingCostAvg => "Average building cost",
            Measure::UnitCostMin => "Cheapest unit",
            Measure::UnitCostMax => "Dearest unit",
            Measure::UnitCostAvg => "Average unit cost",
            Measure::WorkerRunes => "Worker runes",
        }
    }
}

/// What a race's kit measures, before the comparison.
pub struct Metrics {
    pub values: [f64; 14],
}

fn u16_at(doc: &TableDoc, chunk: u16, key: i64, field: &str) -> u16 {
    doc.value_of(chunk, key, field)
        .and_then(|v| v.as_i64())
        .and_then(|v| u16::try_from(v).ok())
        .unwrap_or(0)
}

fn depth_of(doc: &TableDoc, building: u16) -> usize {
    let mut depth = 0;
    let mut at = building;
    let mut seen = Vec::new();
    for _ in 0..6 {
        if seen.contains(&at) {
            break;
        }
        seen.push(at);
        let requires = u16_at(doc, BUILDINGS, i64::from(at), "DependentBuildingID");
        if requires == 0 || !doc.row_exists(BUILDINGS, i64::from(requires)) {
            break;
        }
        depth += 1;
        at = requires;
    }
    depth
}

/// Measure one race's kit from the effective document.
pub fn metrics(doc: &TableDoc, race: u8) -> Option<Metrics> {
    let faction = Faction::load(doc, race).ok()?;
    let trees: Vec<usize> = faction
        .buildings
        .iter()
        .map(|building| depth_of(doc, building.id))
        .collect();
    let roots = faction
        .buildings
        .iter()
        .filter(|building| building.requires == 0)
        .count();
    let building_costs: Vec<u32> = faction
        .buildings
        .iter()
        .map(|building| building.costs.iter().map(|c| u32::from(c.amount)).sum())
        .collect();
    let roster = faction.roster_units();
    let unit_costs: Vec<u32> = roster
        .iter()
        .map(|unit| unit.costs.iter().map(|c| u32::from(c.amount)).sum())
        .collect();
    let avg = |list: &[u32]| -> f64 {
        if list.is_empty() {
            0.0
        } else {
            f64::from(list.iter().sum::<u32>()) / list.len() as f64
        }
    };
    let min = |list: &[u32]| -> f64 { f64::from(list.iter().copied().min().unwrap_or(0)) };
    let max = |list: &[u32]| -> f64 { f64::from(list.iter().copied().max().unwrap_or(0)) };
    let upgrades = faction
        .buildings
        .iter()
        .map(|building| building.upgrades.len())
        .sum::<usize>();
    let spells = roster
        .iter()
        .map(|unit| doc.child_rows(UNIT_SPELLS, i64::from(unit.id)).len())
        .sum::<usize>();
    let resources = faction.resources.len();
    let values = [
        faction.buildings.len() as f64,
        roots as f64,
        trees.iter().copied().max().unwrap_or(0) as f64,
        roster.len() as f64,
        upgrades as f64,
        spells as f64,
        resources as f64,
        min(&building_costs),
        max(&building_costs),
        avg(&building_costs),
        min(&unit_costs),
        max(&unit_costs),
        avg(&unit_costs),
        faction.worker_runes.len() as f64,
    ];
    Some(Metrics { values })
}

/// One compared row.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub measure: Measure,
    pub value: f64,
    pub low: f64,
    pub high: f64,
    pub verdict: Verdict,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Verdict {
    In,
    Above,
    Below,
}

impl Verdict {
    pub fn word(self) -> &'static str {
        match self {
            Verdict::In => "in range",
            Verdict::Above => "above the six",
            Verdict::Below => "below the six",
        }
    }
}

/// The comparison of one race against the six.
#[derive(Clone, Debug, PartialEq)]
pub struct Balance {
    pub rows: Vec<Row>,
}

impl Balance {
    pub fn passed(&self) -> usize {
        self.rows
            .iter()
            .filter(|row| row.verdict == Verdict::In)
            .count()
    }

    pub fn balanced(&self) -> bool {
        self.rows.iter().all(|row| row.verdict == Verdict::In)
    }

    /// The one-line verdict the `faction.balance` probe prints.
    pub fn summary(&self) -> String {
        let head = if self.balanced() {
            format!(
                "balanced: {}/{} measures inside the six",
                self.passed(),
                self.rows.len()
            )
        } else {
            let bad: Vec<String> = self
                .rows
                .iter()
                .filter(|row| row.verdict != Verdict::In)
                .map(|row| {
                    format!(
                        "{} {} outside {}..={}",
                        row.measure.label(),
                        number(row.value),
                        number(row.low),
                        number(row.high)
                    )
                })
                .collect();
            format!(
                "unbalanced: {}/{} measures inside the six ({})",
                self.passed(),
                self.rows.len(),
                bad.join("; ")
            )
        };
        let detail: Vec<String> = self
            .rows
            .iter()
            .map(|row| {
                format!(
                    "{} {} (six {}..={})",
                    row.measure.label(),
                    number(row.value),
                    number(row.low),
                    number(row.high)
                )
            })
            .collect();
        format!("{head}; {}", detail.join(", "))
    }
}

fn number(value: f64) -> String {
    if (value - value.round()).abs() < 0.05 {
        format!("{}", value.round() as i64)
    } else {
        format!("{value:.1}")
    }
}

/// Compare a race against the six playable races in the same document.
pub fn check(doc: &TableDoc, race: u8) -> Option<Balance> {
    let own = metrics(doc, race)?;
    let others: Vec<Metrics> = PLAYABLE.iter().filter_map(|r| metrics(doc, *r)).collect();
    if others.is_empty() {
        return None;
    }
    let mut rows = Vec::with_capacity(MEASURES.len());
    for (index, measure) in MEASURES.into_iter().enumerate() {
        let mut low = others
            .iter()
            .filter_map(|m| m.values.get(index).copied())
            .fold(f64::INFINITY, f64::min);
        let high = others
            .iter()
            .filter_map(|m| m.values.get(index).copied())
            .fold(f64::NEG_INFINITY, f64::max);
        if measure == Measure::Resources {
            low = low.min(2.0);
        }
        let value = own.values.get(index).copied().unwrap_or(0.0);
        let eps = 1e-6;
        let verdict = if value < low - eps {
            Verdict::Below
        } else if value > high + eps {
            Verdict::Above
        } else {
            Verdict::In
        };
        rows.push(Row {
            measure,
            value,
            low,
            high,
            verdict,
        });
    }
    Some(Balance { rows })
}

/// The Overview tab's balance block: the race's kit against the six.
pub fn panel(ui: &mut egui::Ui, doc: &TableDoc, faction: &Faction, precomputed: Option<&Balance>) {
    let theme = style::theme(ui.ctx());
    let computed = if precomputed.is_none() {
        check(doc, faction.race)
    } else {
        None
    };
    let balance = precomputed.or(computed.as_ref());
    ui.add_space(style::SPACE_3);
    ui.horizontal(|ui| {
        ui.label(
            egui::RichText::new("Balance against the six")
                .strong()
                .color(theme.text),
        );
        if let Some(balance) = balance.as_ref() {
            if balance.balanced() {
                badge(
                    ui,
                    BadgeTone::Ok,
                    &format!("balanced {} / {}", balance.passed(), balance.rows.len()),
                );
            } else {
                badge(
                    ui,
                    BadgeTone::Warn,
                    &format!("{} / {} in range", balance.passed(), balance.rows.len()),
                );
            }
        } else {
            badge(ui, BadgeTone::Neutral, "no six to compare");
        }
    });
    let Some(balance) = balance else {
        return;
    };
    ui.label(
        egui::RichText::new(
            "Each measure is compared with the range of the six playable races, measured \
             from the same tables.",
        )
        .small()
        .color(theme.mute),
    );
    egui::Grid::new("faction_balance_grid")
        .num_columns(4)
        .striped(true)
        .spacing([14.0, 4.0])
        .show(ui, |ui| {
            ui.label(egui::RichText::new("Measure").small().color(theme.mute));
            ui.label(
                egui::RichText::new(faction.name.as_str())
                    .small()
                    .color(theme.mute),
            );
            ui.label(egui::RichText::new("The six").small().color(theme.mute));
            ui.label(egui::RichText::new("Check").small().color(theme.mute));
            ui.end_row();
            for row in &balance.rows {
                ui.label(row.measure.label());
                ui.label(egui::RichText::new(number(row.value)).strong());
                ui.label(format!("{} \u{2013} {}", number(row.low), number(row.high)));
                let tone = match row.verdict {
                    Verdict::In => BadgeTone::Ok,
                    Verdict::Above => BadgeTone::Warn,
                    Verdict::Below => BadgeTone::Error,
                };
                ui.horizontal(|ui| {
                    badge(ui, tone, row.verdict.word());
                });
                ui.end_row();
            }
        });
    // A few facts the measures above do not show: the titan's research and the unit levels.
    let upgrade_engine = |upgrade: u16| -> u16 {
        if doc.row_exists(UPGRADE_EXTENSION, i64::from(upgrade)) {
            let engine = u16_at(doc, UPGRADE_EXTENSION, i64::from(upgrade), "EngineUpgrade");
            if engine != 0 {
                return engine;
            }
        }
        upgrade
    };
    let engine_race = if doc.row_exists(RACE_EXTENSION, i64::from(faction.race)) {
        u8::try_from(u16_at(
            doc,
            RACE_EXTENSION,
            i64::from(faction.race),
            "EngineRace",
        ))
        .ok()
        .filter(|engine| *engine != 0)
        .unwrap_or(faction.race)
    } else {
        faction.race
    };
    let titan = sf_game::rts::catalog::race_titan_ids(engine_race);
    let has_titan = titan.is_some_and(|(titan, upgrade)| {
        faction
            .buildings
            .iter()
            .flat_map(|building| building.upgrades.iter().copied())
            .any(|id| {
                id == titan || id == upgrade || {
                    let engine = upgrade_engine(id);
                    engine == titan || engine == upgrade
                }
            })
    });
    let unit_levels: Vec<u8> = faction
        .roster_units()
        .iter()
        .filter_map(|unit| {
            let creature = unit.creature;
            (creature != 0).then(|| {
                u16_at(doc, CREATURES, i64::from(creature), "Level").min(u16::from(u8::MAX)) as u8
            })
        })
        .collect();
    ui.add_space(style::SPACE_2);
    let facts = format!(
        "titan research: {} \u{00b7} roster creatures' levels: {}",
        if has_titan { "yes" } else { "no" },
        if unit_levels.is_empty() {
            "none".to_string()
        } else {
            format!(
                "{}..{}",
                unit_levels.iter().copied().min().unwrap_or(0),
                unit_levels.iter().copied().max().unwrap_or(0)
            )
        }
    );
    ui.label(egui::RichText::new(facts).small().color(theme.dim));
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;
    use std::path::PathBuf;

    #[test]
    fn the_six_playable_races_measure_within_their_own_ranges() {
        let Some(install) = std::env::var_os("SPELLFORCE_INSTALL")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
        else {
            println!("skip: SPELLFORCE_INSTALL absent");
            return;
        };
        let Ok(doc) = TableDoc::load_install(&install) else {
            println!("skip: install unreadable");
            return;
        };
        for race in PLAYABLE {
            let balance = check(&doc, race).unwrap();
            let bad: Vec<String> = balance
                .rows
                .iter()
                .filter(|row| row.verdict != Verdict::In)
                .map(|row| {
                    format!(
                        "{} {} outside {}..={}",
                        row.measure.label(),
                        row.value,
                        row.low,
                        row.high
                    )
                })
                .collect();
            assert!(bad.is_empty(), "race {race}: {bad:?}");
        }
    }
}
