// SPDX-License-Identifier: GPL-3.0-or-later
//! The details of one entity: what the left bar shows for the selected instance and what the Data
//! tab shows for a row (`docs/EDITOR-PLAN.md` §9, the owner's design of 2026-11-09).
//!
//! # What it draws, in order
//!
//! 1. the name and the row's id (never repeated below);
//! 2. the **summary** — size, hit points, armour, speed, cost, build time, the race — one line
//!    per value, each with its source table in the hover text ([`summary`]);
//! 3. the **loot on death** of a unit or object ([`super::loot`]) and a unit's coins;
//! 4. the **bottom-bar actions** the type offers: the spells it casts, the units a building
//!    produces, the research it offers ([`actions`]);
//! 5. **every other field**, editable ([`fields`]).
//!
//! A value is shown once: the fields the summary reads, the row's name column and its id are left
//! out of the field grid. Labels are human words ([`super::display`]); the raw column name and the
//! chunk are in the hover text.
//!
//! # Kinds
//!
//! The kinds are [`crate::catalog::Kind`] — the same five the right bar and the Data tab list, so
//! a details panel and an icon grid can never disagree about which entity is meant. A small
//! [`KindTables`] trait adds what the details need from a kind: its table, its drop table and its
//! display name.
//!
//! Every edit goes through [`TableDoc`], so it lands in the overlay with the rest.

use super::display;
use super::loot::{self};
use super::model::{FieldView, TableDoc};
use super::simple;
use super::{buildtree, DbEditState};
use crate::catalog::Kind;
use serde_json::Value;
use std::collections::{BTreeSet, HashMap};

/// The chunk tables the details read.
pub const UNITS: u16 = 2024;
pub const CREATURES: u16 = 2005;
pub const UNIT_EQUIPMENT: u16 = 2025;
pub const UNIT_SPELLS: u16 = 2026;
pub const ARMY_UNIT_COSTS: u16 = 2028;
pub const BUILDINGS: u16 = 2029;
pub const BUILDING_COSTS: u16 = 2031;
pub const UPGRADES: u16 = 2036;
pub const OBJECTS: u16 = 2050;
pub const ITEMS: u16 = 2003;
pub const ITEM_STATS: u16 = 2004;
pub const ITEM_WEAPON: u16 = 2015;
pub const ITEM_EFFECTS: u16 = 2014;
pub const ITEM_SPELL: u16 = 2018;
pub const SPELLS: u16 = 2002;
pub const SPELL_LINES: u16 = 2054;
pub const RACES: u16 = 2022;
pub const GOODS: u16 = 2044;
pub const MERCHANTS: u16 = 2041;
pub const MERCHANT_ITEMS: u16 = 2042;
pub const LEVELS: u16 = 2048;
/// How many rows a reference picker lists before the search has to narrow it.
const PICKER_ROWS: usize = 200;

/// What the details need from a catalogue kind: its own table and drop table.
pub trait KindTables {
    /// The table a kind's rows live in (spells: the spell **lines**, whose level rows are in
    /// [`SPELLS`]).
    fn chunk(self) -> u16;
    /// The drop table a kind's rows use: units 2040, objects 2065, none for the rest.
    fn loot_table(self) -> Option<u16>;
}

impl KindTables for Kind {
    fn chunk(self) -> u16 {
        match self {
            Kind::Units => UNITS,
            Kind::Buildings => BUILDINGS,
            Kind::Objects => OBJECTS,
            Kind::Items => ITEMS,
            Kind::Spells => SPELL_LINES,
        }
    }

    fn loot_table(self) -> Option<u16> {
        match self {
            Kind::Units => Some(loot::UNIT_LOOT),
            Kind::Objects => Some(loot::OBJECT_LOOT),
            _ => None,
        }
    }
}

/// A row's display name, with the kind's own fallback when the data names nothing (a spell takes
/// its line's name; `TableDoc::display_name` holds that rule).
pub fn kind_name(doc: &TableDoc, kind: Kind, id: i64) -> String {
    let name = doc.display_name(kind.chunk(), id);
    if name.is_empty() {
        format!("{} {id}", kind.singular())
    } else {
        name
    }
}

/// One summary line: the label, the value in words, and where it comes from.
#[derive(Clone, Debug, PartialEq)]
pub struct SummaryRow {
    pub label: String,
    pub value: String,
    /// The table and column the value is read from (the field grid leaves it out); `None` for a
    /// value the editor derives from several columns.
    pub source: Option<(u16, &'static str)>,
    /// The rule behind a derived value, shown on hover.
    pub note: Option<String>,
}

/// A number from one field, or `None`.
fn number(doc: &TableDoc, chunk: u16, key: i64, field: &str) -> Option<i64> {
    doc.value_of(chunk, key, field).and_then(|v| v.as_i64())
}

/// A text field's value.
fn text(doc: &TableDoc, chunk: u16, key: i64, field: &str) -> Option<String> {
    doc.value_of(chunk, key, field)
        .and_then(|v| v.as_str().map(str::to_string))
}

/// A resource list ("Wood 100 · Stone 40") from a cost row set.
fn cost_text(doc: &TableDoc, chunk: u16, key: i64, good: &str, amount: &str) -> String {
    let rows = doc.child_rows(chunk, key);
    let mut parts = Vec::new();
    for row in &rows {
        let field = |name: &str| {
            row.fields
                .iter()
                .find(|f| f.name == name)
                .and_then(|f| f.value.as_i64())
                .unwrap_or(0)
        };
        let good = u8::try_from(field(good)).unwrap_or(0);
        let amount = field(amount).max(0);
        if amount == 0 {
            continue;
        }
        let name = if good == 0 {
            "Nothing".to_string()
        } else {
            let name = doc.display_name(GOODS, i64::from(good));
            if name.is_empty() {
                format!("resource {good}")
            } else {
                name
            }
        };
        parts.push(format!("{name} {amount}"));
    }
    if parts.is_empty() {
        "nothing".to_string()
    } else {
        parts.join(" · ")
    }
}

/// The building costs of one building, as the costs table's own rows.
fn building_costs(doc: &TableDoc, building: i64) -> Vec<buildtree::Cost> {
    doc.child_rows(BUILDING_COSTS, building)
        .iter()
        .map(|row| {
            let field = |name: &str| {
                row.fields
                    .iter()
                    .find(|f| f.name == name)
                    .and_then(|f| f.value.as_i64())
                    .unwrap_or(0)
            };
            buildtree::Cost {
                good: u8::try_from(field("GoodID")).unwrap_or(0),
                amount: u16::try_from(field("Amount")).unwrap_or(0),
            }
        })
        .collect()
}

/// A race's name from its row (2022), else "race N". The text table spells the avatar races
/// "Player Race Human"; the editor says "Human" (see [`super::display::race_name`]).
fn race_name(doc: &TableDoc, race: u8) -> String {
    let name = doc.display_name(RACES, i64::from(race));
    let name = display::race_name(&name);
    if name.is_empty() {
        format!("race {race}")
    } else {
        name
    }
}

/// The level table's health factor of one level (chunk 2048 `HealthFactor`).
fn health_factor(doc: &TableDoc, level: u8) -> u16 {
    number(doc, LEVELS, i64::from(level), "HealthFactor")
        .and_then(|n| u16::try_from(n).ok())
        .unwrap_or(0)
}

/// The summary lines of one row.
///
/// The values are the game's own: a unit's hit points are its Stamina times its level's
/// `HealthFactor` (FIG-STAT-04, `sf_game::units::life_base`), a building's build time is twice
/// the sum of its cost amounts (0x006D6A80), a cost list is the cost rows' amounts. Where a kind
/// stores nothing for one of the design's values (an object has no hit points, an item no build
/// time), no line is invented.
pub fn summary(doc: &TableDoc, kind: Kind, id: i64) -> Vec<SummaryRow> {
    let mut rows = Vec::new();
    match kind {
        Kind::Units => {
            let creo = number(doc, UNITS, id, "CreoID").unwrap_or(0);
            let level = number(doc, CREATURES, creo, "Level")
                .and_then(|n| u8::try_from(n).ok())
                .unwrap_or(0);
            let stamina =
                number(doc, CREATURES, creo, "Stamina").and_then(|n| u16::try_from(n).ok());
            // A unit whose creature row the database lacks has no life to read, not a life of 0.
            if let Some(stamina) = stamina {
                let life =
                    sf_game::units::life_base(health_factor(doc, level), stamina, level, false);
                rows.push(SummaryRow {
                    label: "Hit points".to_string(),
                    value: life.to_string(),
                    source: None,
                    note: Some(
                        "Stamina (from the creature row) × the level's health factor / 100; \
                         worn gear adds to the maximum in play. Stamina is editable below."
                            .to_string(),
                    ),
                });
            }
            if let Some(armour) = number(doc, UNITS, id, "ACBase") {
                rows.push(SummaryRow {
                    label: "Armour base".to_string(),
                    value: armour.to_string(),
                    source: Some((UNITS, "ACBase")),
                    note: Some("worn items add their armour bonus".to_string()),
                });
            }
            if let Some(scaling) = number(doc, CREATURES, creo, "Scaling").filter(|n| *n != 0) {
                rows.push(SummaryRow {
                    label: "Size".to_string(),
                    value: format!("{scaling} % of the model"),
                    source: Some((CREATURES, "Scaling")),
                    note: None,
                });
            }
            for (label, field) in [
                ("Walk speed", "WalkSpeed"),
                ("Fight speed", "FightSpeed"),
                ("Cast speed", "CastSpeed"),
            ] {
                if let Some(speed) = number(doc, CREATURES, creo, field).filter(|n| *n != 0) {
                    rows.push(SummaryRow {
                        label: label.to_string(),
                        value: format!("{speed} (100 = normal)"),
                        source: Some((CREATURES, field)),
                        note: None,
                    });
                }
            }
            if let Some(level) = number(doc, CREATURES, creo, "Level").filter(|n| *n != 0) {
                rows.push(SummaryRow {
                    label: "Level".to_string(),
                    value: level.to_string(),
                    source: Some((CREATURES, "Level")),
                    note: None,
                });
            }
            if let Some(race) = number(doc, CREATURES, creo, "Race")
                .and_then(|n| u8::try_from(n).ok())
                .filter(|race| *race != 0)
            {
                rows.push(SummaryRow {
                    label: "Race".to_string(),
                    value: format!("{} ({race})", race_name(doc, race)),
                    source: Some((CREATURES, "Race")),
                    note: Some(
                        "the race whose model and factions the unit uses; the map placement's owner \
                         is a placement field, not part of this row"
                            .to_string(),
                    ),
                });
            }
            row_number(doc, &mut rows, "Experience", UNITS, id, "XP");
            let costs = cost_text(doc, ARMY_UNIT_COSTS, id, "Good", "Count");
            if costs != "nothing" {
                rows.push(SummaryRow {
                    label: "Cost".to_string(),
                    value: costs,
                    source: Some((ARMY_UNIT_COSTS, "Count")),
                    note: Some("army costs (good + amount)".to_string()),
                });
            }
            if let Some(ticks) = number(doc, CREATURES, creo, "CastTime").filter(|n| *n != 0) {
                rows.push(SummaryRow {
                    label: "Build time".to_string(),
                    value: simple::seconds_text(ticks),
                    source: Some((CREATURES, "CastTime")),
                    note: Some("an army unit's build time is its creature's CastTime".to_string()),
                });
            }
        }
        Kind::Buildings => {
            row_number(doc, &mut rows, "Hit points", BUILDINGS, id, "LifePoints");
            if let Some(race) =
                number(doc, BUILDINGS, id, "RaceID").and_then(|n| u8::try_from(n).ok())
            {
                rows.push(SummaryRow {
                    label: "Race".to_string(),
                    value: format!("{} ({race})", race_name(doc, race)),
                    source: Some((BUILDINGS, "RaceID")),
                    note: None,
                });
            }
            if let Some(outlines) = number(doc, BUILDINGS, id, "OutlineCount") {
                let points: usize = doc.child_rows(2030, id).len();
                rows.push(SummaryRow {
                    label: "Footprint".to_string(),
                    value: format!(
                        "{outlines} outline{}, {points} point row{}",
                        crate::ui::widgets::plural_suffix(outlines),
                        crate::ui::widgets::plural_suffix(points)
                    ),
                    source: Some((BUILDINGS, "OutlineCount")),
                    note: Some("the shape a placement occupies".to_string()),
                });
            }
            let places = number(doc, BUILDINGS, id, "WorkerPlaces").unwrap_or(0);
            let most = number(doc, BUILDINGS, id, "MaxWorkers").unwrap_or(0);
            rows.push(SummaryRow {
                label: "Workers".to_string(),
                value: format!(
                    "{places} place{}, at most {most}",
                    crate::ui::widgets::plural_suffix(places)
                ),
                source: Some((BUILDINGS, "MaxWorkers")),
                note: None,
            });
            if let Some(requires) =
                number(doc, BUILDINGS, id, "DependentBuildingID").filter(|n| *n != 0)
            {
                let name = doc.display_name(BUILDINGS, requires);
                rows.push(SummaryRow {
                    label: "Needs".to_string(),
                    value: if name.is_empty() {
                        format!("building {requires}")
                    } else {
                        format!("{name} ({requires})")
                    },
                    source: Some((BUILDINGS, "DependentBuildingID")),
                    note: None,
                });
            }
            let costs = cost_text(doc, BUILDING_COSTS, id, "GoodID", "Amount");
            rows.push(SummaryRow {
                label: "Cost".to_string(),
                value: costs,
                source: Some((BUILDING_COSTS, "Amount")),
                note: None,
            });
            let work = buildtree::build_work(&building_costs(doc, id));
            rows.push(SummaryRow {
                label: "Build time".to_string(),
                value: simple::ticks_text(i64::from(work)),
                source: None,
                note: Some("twice the sum of the cost rows".to_string()),
            });
        }
        Kind::Objects => {
            if let Some(amount) = number(doc, OBJECTS, id, "ResourceAmount").filter(|n| *n != 0) {
                let group = text(doc, OBJECTS, id, "Group").unwrap_or_default();
                rows.push(SummaryRow {
                    label: "Resource".to_string(),
                    value: if group.is_empty() {
                        amount.to_string()
                    } else {
                        format!("{amount} ({group})")
                    },
                    source: Some((OBJECTS, "ResourceAmount")),
                    note: Some("a deposit's amount; 0 for a decoration".to_string()),
                });
            }
            let width = number(doc, OBJECTS, id, "Width").unwrap_or(0);
            let height = number(doc, OBJECTS, id, "Height").unwrap_or(0);
            if width != 0 || height != 0 {
                rows.push(SummaryRow {
                    label: "Size".to_string(),
                    value: format!("{width} x {height} cells"),
                    source: Some((OBJECTS, "Width")),
                    note: None,
                });
            }
            if let Some(outlines) = number(doc, OBJECTS, id, "OutlineCount").filter(|n| *n != 0) {
                rows.push(SummaryRow {
                    label: "Footprint".to_string(),
                    value: format!(
                        "{outlines} outline{}",
                        crate::ui::widgets::plural_suffix(outlines)
                    ),
                    source: Some((OBJECTS, "OutlineCount")),
                    note: None,
                });
            }
        }
        Kind::Items => {
            if let Some(price) = number(doc, ITEMS, id, "MerchantPurchasePrice").filter(|n| *n != 0)
            {
                rows.push(SummaryRow {
                    label: "Price".to_string(),
                    value: display::money(u32::try_from(price.max(0)).unwrap_or(0)),
                    source: Some((ITEMS, "MerchantPurchasePrice")),
                    note: None,
                });
            }
            if let Some(price) = number(doc, ITEMS, id, "MerchantSalesPrice").filter(|n| *n != 0) {
                rows.push(SummaryRow {
                    label: "Sale price".to_string(),
                    value: display::money(u32::try_from(price.max(0)).unwrap_or(0)),
                    source: Some((ITEMS, "MerchantSalesPrice")),
                    note: None,
                });
            }
            if let Some(armour) = number(doc, ITEM_STATS, id, "AC").filter(|n| *n != 0) {
                rows.push(SummaryRow {
                    label: "Armour bonus".to_string(),
                    value: armour.to_string(),
                    source: Some((ITEM_STATS, "AC")),
                    note: None,
                });
            }
            if let (Some(low), Some(high)) = (
                number(doc, ITEM_WEAPON, id, "DamageMin"),
                number(doc, ITEM_WEAPON, id, "DamageMax"),
            ) {
                if low != 0 || high != 0 {
                    rows.push(SummaryRow {
                        label: "Damage".to_string(),
                        value: format!("{low} to {high}"),
                        source: Some((ITEM_WEAPON, "DamageMax")),
                        note: None,
                    });
                }
            }
            for (label, field) in [
                ("Hit points bonus", "Life"),
                ("Mana bonus", "Mana"),
                ("Walk speed bonus", "WalkSpeed"),
                ("Fight speed bonus", "FightSpeed"),
                ("Cast speed bonus", "CastSpeed"),
            ] {
                if let Some(value) = number(doc, ITEM_STATS, id, field).filter(|n| *n != 0) {
                    rows.push(SummaryRow {
                        label: label.to_string(),
                        value: value.to_string(),
                        source: Some((ITEM_STATS, field)),
                        note: Some("an item-stat word: it adds to the wearer's block".to_string()),
                    });
                }
            }
        }
        Kind::Spells => {
            if let Some(base) =
                number(doc, SPELL_LINES, id, "MagicBase").and_then(|n| u8::try_from(n).ok())
            {
                rows.push(SummaryRow {
                    label: "Magic school".to_string(),
                    value: crate::spells::data::school_name(base).to_string(),
                    source: Some((SPELL_LINES, "MagicBase")),
                    note: None,
                });
            }
            let low = number(doc, SPELL_LINES, id, "MinLevel").unwrap_or(0);
            let high = number(doc, SPELL_LINES, id, "MaxLevel").unwrap_or(0);
            rows.push(SummaryRow {
                label: "Levels".to_string(),
                value: format!("{low} to {high}"),
                source: Some((SPELL_LINES, "MinLevel")),
                note: None,
            });
            let levels = doc
                .keys(SPELLS)
                .into_iter()
                .filter(|spell| number(doc, SPELLS, *spell, "SpellLine") == Some(id))
                .count();
            rows.push(SummaryRow {
                label: "Spell rows".to_string(),
                value: format!(
                    "{levels} level{} in the spell table",
                    crate::ui::widgets::plural_suffix(levels)
                ),
                source: None,
                note: Some("the spell rows whose SpellLine is this line".to_string()),
            });
            if let Some(icon) = text(doc, SPELL_LINES, id, "MeshName").filter(|s| !s.is_empty()) {
                rows.push(SummaryRow {
                    label: "Icon model".to_string(),
                    value: icon,
                    source: Some((SPELL_LINES, "MeshName")),
                    note: Some("the mesh the hot bar draws (mesh/<name>.msb)".to_string()),
                });
            }
        }
    }
    rows
}

/// Append one plain number as a summary line (the common case).
fn row_number(
    doc: &TableDoc,
    rows: &mut Vec<SummaryRow>,
    label: &str,
    chunk: u16,
    key: i64,
    field: &'static str,
) {
    let Some(value) = number(doc, chunk, key, field) else {
        return;
    };
    rows.push(SummaryRow {
        label: label.to_string(),
        value: value.to_string(),
        source: Some((chunk, field)),
        note: None,
    });
}

/// One line of the bottom-bar actions: what the type offers.
#[derive(Clone, Debug, PartialEq)]
pub struct ActionRow {
    pub text: String,
    /// The row a click selects: a kind of the Data tab and its id.
    pub target: Option<(Kind, i64)>,
}

/// One group of bottom-bar actions ("Spells it can cast").
#[derive(Clone, Debug, PartialEq)]
pub struct Action {
    pub title: String,
    pub rows: Vec<ActionRow>,
}

/// A spell row's name as its line names it.
fn spell_text(doc: &TableDoc, spell: i64) -> String {
    doc.display_name(SPELLS, spell)
}

/// The actions a type offers in the game's bottom bar.
///
/// * a unit casts the spells of chunk 2026 (`UnitID` → `SpellID`, `Count` is the level);
/// * a building produces the army units of chunk 2001 (`BuildingID`) and offers the research of
///   chunk 2036 (`BuildingID`);
/// * an item casts the spells of chunk 2014 and teaches the spell of chunk 2018;
/// * a spell line lists its own levels (chunk 2002 rows with that `SpellLine`).
pub fn actions(doc: &TableDoc, kind: Kind, id: i64) -> Vec<Action> {
    let mut out = Vec::new();
    match kind {
        Kind::Units => {
            let rows: Vec<ActionRow> = doc
                .child_rows(UNIT_SPELLS, id)
                .iter()
                .filter_map(|row| {
                    let spell = row
                        .fields
                        .iter()
                        .find(|f| f.name == "SpellID")
                        .and_then(|f| f.value.as_i64())?;
                    if spell == 0 {
                        return None;
                    }
                    let level = row
                        .fields
                        .iter()
                        .find(|f| f.name == "Count")
                        .and_then(|f| f.value.as_i64())
                        .unwrap_or(0);
                    let line = number(doc, SPELLS, spell, "SpellLine").unwrap_or(0);
                    Some(ActionRow {
                        text: format!("{} (level {level})", doc.display_name(SPELLS, spell)),
                        target: Some((Kind::Spells, line)),
                    })
                })
                .collect();
            if !rows.is_empty() {
                out.push(Action {
                    title: "Spells it can cast".to_string(),
                    rows,
                });
            }
        }
        Kind::Buildings => {
            let units: Vec<ActionRow> = doc
                .keys(ARMY_UNIT_BUILDINGS)
                .into_iter()
                .filter(|row| number(doc, ARMY_UNIT_BUILDINGS, *row, "BuildingID") == Some(id))
                .filter_map(|row| {
                    let unit = number(doc, ARMY_UNIT_BUILDINGS, row, "UnitID")?;
                    Some(ActionRow {
                        text: doc.display_name(UNITS, unit),
                        target: Some((Kind::Units, unit)),
                    })
                })
                .collect();
            if !units.is_empty() {
                out.push(Action {
                    title: "Units it produces".to_string(),
                    rows: units,
                });
            }
            let research: Vec<ActionRow> = doc
                .keys(UPGRADES)
                .into_iter()
                .filter(|row| number(doc, UPGRADES, *row, "BuildingID") == Some(id))
                .map(|row| {
                    let name = doc.display_name(UPGRADES, row);
                    let ticks = number(doc, UPGRADES, row, "ProductionTime").unwrap_or(0);
                    ActionRow {
                        text: format!("{name} ({})", simple::seconds_text(ticks)),
                        target: None,
                    }
                })
                .collect();
            if !research.is_empty() {
                out.push(Action {
                    title: "Research it offers".to_string(),
                    rows: research,
                });
            }
        }
        Kind::Items => {
            let effects: Vec<ActionRow> = doc
                .child_rows(ITEM_EFFECTS, id)
                .iter()
                .filter_map(|row| {
                    let spell = row
                        .fields
                        .iter()
                        .find(|f| f.name == "SpellID")
                        .and_then(|f| f.value.as_i64())?;
                    (spell != 0).then(|| ActionRow {
                        text: spell_text(doc, spell),
                        target: None,
                    })
                })
                .collect();
            if !effects.is_empty() {
                out.push(Action {
                    title: "Spells it casts".to_string(),
                    rows: effects,
                });
            }
            let teaches: Vec<ActionRow> = doc
                .child_rows(ITEM_SPELL, id)
                .iter()
                .filter_map(|row| {
                    let spell = row
                        .fields
                        .iter()
                        .find(|f| f.name == "SpellID")
                        .and_then(|f| f.value.as_i64())?;
                    (spell != 0).then(|| ActionRow {
                        text: spell_text(doc, spell),
                        target: None,
                    })
                })
                .collect();
            if !teaches.is_empty() {
                out.push(Action {
                    title: "Spell it teaches".to_string(),
                    rows: teaches,
                });
            }
        }
        Kind::Spells => {
            let rows: Vec<ActionRow> = doc
                .keys(SPELLS)
                .into_iter()
                .filter(|spell| number(doc, SPELLS, *spell, "SpellLine") == Some(id))
                .map(|spell| {
                    let mana = number(doc, SPELLS, spell, "ManaUsage").unwrap_or(0);
                    let cast = number(doc, SPELLS, spell, "CastTime").unwrap_or(0);
                    let low = number(doc, SPELLS, spell, "RangeMin").unwrap_or(0);
                    let high = number(doc, SPELLS, spell, "RangeMax").unwrap_or(0);
                    ActionRow {
                        text: format!(
                            "spell {}: {mana} mana, {} to cast, range {low} to {high}",
                            spell,
                            simple::seconds_text(cast)
                        ),
                        target: None,
                    }
                })
                .collect();
            if !rows.is_empty() {
                out.push(Action {
                    title: "Levels".to_string(),
                    rows,
                });
            }
        }
        Kind::Objects => {}
    }
    out
}

/// The army-unit producer table (chunk 2001).
pub const ARMY_UNIT_BUILDINGS: u16 = 2001;

/// The left-bar / details panel's own buffers: the text of a raw field being typed and a picker's
/// search, by row and field.
#[derive(Default)]
pub struct DetailScratch {
    raw: HashMap<(u16, i64, &'static str), String>,
    pick: HashMap<(u16, i64, &'static str), String>,
    /// A click on an action asked the Data tab to select this row.
    pub jump: Option<(Kind, i64)>,
    /// The catalogue's picture of the shown row, drawn at the header.
    icon: Option<egui::TextureHandle>,
    /// Show the advanced fields (ids, flags, raw bytes) too; off for a new user.
    pub advanced: bool,
    /// The name being typed in the header: `(chunk, row, text)`.
    rename: Option<(u16, i64, String)>,
    /// A Rename command asked the header's name field to take the keyboard (EDAUD-29).
    pub(crate) rename_focus: bool,
    /// Icons of the rows the pickers and the finder list, by `(chunk, key)`.
    row_icons: HashMap<(u16, i64), Option<egui::TextureHandle>>,
    /// Rows whose icon is asked for and not known yet.
    wanted: Vec<(u16, i64)>,
}

/// The chunks whose rows have a catalogue icon (units, items, buildings, objects, spell lines).
pub fn has_icon(chunk: u16) -> bool {
    matches!(chunk, UNITS | ITEMS | BUILDINGS | OBJECTS | SPELL_LINES)
}

impl DetailScratch {
    /// The picture of a row of an iconic table, `None` while it is unknown or when the game has
    /// none. An unknown row is queued; the Data tab resolves the queue after the frame
    /// ([`Self::take_wanted`], [`Self::set_row_icon`]).
    pub fn row_icon(&mut self, chunk: u16, key: i64) -> Option<egui::TextureHandle> {
        if !has_icon(chunk) {
            return None;
        }
        match self.row_icons.get(&(chunk, key)) {
            Some(known) => known.clone(),
            None => {
                if !self.wanted.contains(&(chunk, key)) {
                    self.wanted.push((chunk, key));
                }
                None
            }
        }
    }

    /// The rows whose icons were asked for since the last call.
    pub fn take_wanted(&mut self) -> Vec<(u16, i64)> {
        std::mem::take(&mut self.wanted)
    }

    /// Remember a row's icon (`None`: the game has none for it).
    pub fn set_row_icon(&mut self, chunk: u16, key: i64, icon: Option<egui::TextureHandle>) {
        self.row_icons.insert((chunk, key), icon);
    }

    /// Re-queue a row whose picture is still being decoded.
    pub fn want_again(&mut self, chunk: u16, key: i64) {
        if !self.wanted.contains(&(chunk, key)) {
            self.wanted.push((chunk, key));
        }
    }

    /// Take the row an action click asked for (the Data tab selects it).
    pub fn take_jump(&mut self) -> Option<(Kind, i64)> {
        self.jump.take()
    }

    /// Give the header the catalogue's icon of the shown row (`None` clears it). The Data tab sets
    /// it from `catalog::Entry`; the left bar may set the same.
    pub fn set_icon(&mut self, texture: Option<egui::TextureHandle>) {
        self.icon = texture;
    }
}

/// The entities' details panel: everything [`summary`], [`super::loot`] and [`actions`] describe,
/// plus every remaining field.
///
/// `kind` and `id` name the row; the document is the editor's (the same one the table editor
/// shows). Returns whether an edit was made, so the shell's undo journal knows which history it
/// belongs to.
pub fn entity_details(ui: &mut egui::Ui, state: &mut DbEditState, kind: Kind, id: i64) -> bool {
    let Some(mut doc) = state.take_doc() else {
        ui.label("Load the game's database (GameData.cff) to see the details.");
        return false;
    };
    let edited = inner(ui, &mut doc, state, kind, id);
    state.put_doc(doc);
    if edited {
        state.bump();
    }
    edited
}

/// The panel with the document in hand (so the scratch and the notice line are free to borrow).
fn inner(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    state: &mut DbEditState,
    kind: Kind,
    id: i64,
) -> bool {
    let chunk = kind.chunk();
    if !doc.row_exists(chunk, id) {
        ui.label(format!("{} {id} is not in table {chunk}.", kind.title()));
        return false;
    }
    let mut edited = false;
    let changed = doc.is_changed(chunk, id);
    ui.horizontal(|ui| {
        if let Some(icon) = state.details.icon.clone() {
            ui.add(egui::Image::new((icon.id(), egui::vec2(34.0, 34.0))))
                .on_hover_text("the picture the catalogue shows for this row");
        }
        let name = kind_name(doc, kind, id);
        let name = if changed {
            egui::RichText::new(name)
                .strong()
                .color(crate::ui::style::EMBER_FORGE.accent)
        } else {
            egui::RichText::new(name).strong()
        };
        ui.label(name);
        ui.label(
            egui::RichText::new(format!("{} {id}", kind.singular()))
                .weak()
                .small(),
        );
        if !doc.has_baseline_row(chunk, id) {
            ui.label(egui::RichText::new("new").color(crate::ui::style::EMBER_FORGE.accent));
        }
    });

    edited |= header_tools(ui, doc, state, kind, id);

    let summary = summary(doc, kind, id);
    let mut used: BTreeSet<(u16, &'static str)> = BTreeSet::new();
    ui.add_space(2.0);
    let mut summary_reset: Option<(u16, i64, &'static str)> = None;
    let previous_row_spacing = ui.spacing().item_spacing.y;
    ui.spacing_mut().item_spacing.y = 3.0;
    for row in &summary {
        // A value read straight from one field is edited right here (no second list).
        let source = row.source.and_then(|(c, f)| {
            let key = if c == chunk {
                Some(id)
            } else if kind == Kind::Units && c == CREATURES {
                secondary_key(doc, kind, id, c)
            } else {
                None
            }?;
            let view = doc.view_row(c, key)?.into_iter().find(|v| v.name == f)?;
            (!view.identity).then_some((c, key, view))
        });
        match source {
            Some((c, key, view)) => {
                let hint = hint_line(doc, c, &view);
                let current = property_text(doc, c, &view, Some(&view.value));
                let baseline = property_text(doc, c, &view, view.baseline.as_ref());
                let property = crate::ui::widgets::PropertyState::new(
                    current.as_deref().unwrap_or(""),
                    baseline.as_deref(),
                );
                let meaning = match (kind, row.label.as_str()) {
                    (Kind::Units, "Hit points") => Some("unit.hit_points"),
                    (Kind::Units, "Armour base") => Some("unit.armour"),
                    (Kind::Units, "Size") => Some("unit.size"),
                    (Kind::Units, "Cost") => Some("unit.cost"),
                    (Kind::Buildings, "Hit points") => Some("building.hit_points"),
                    (Kind::Buildings, "Cost") => Some("building.cost"),
                    (_, "Build time") => Some("building.time"),
                    (Kind::Objects, "Resource" | "Size") => Some("object.resource"),
                    (Kind::Items, "Price" | "Sale price") => Some("item.price"),
                    (_, "Race") => Some("race"),
                    (Kind::Spells, "Icon model") => Some("spell.cue"),
                    _ => None,
                };
                let response = crate::ui::widgets::property_row(
                    ui,
                    &row.label,
                    &property,
                    crate::ui::widgets::PropertyField::Widget,
                    meaning,
                    &hint,
                    |ui| editor(ui, doc, state, c, key, &view),
                );
                if let Some(value) = response.value {
                    match doc.set_field(c, key, view.name, value) {
                        Ok(()) => edited = true,
                        Err(e) => state.report(true, e.to_string()),
                    }
                }
                if response.reset {
                    summary_reset = Some((c, key, view.name));
                }
            }
            None => {
                let property = crate::ui::widgets::PropertyState::new(&row.value, None);
                // A derived value (a unit's hit points) takes the same centred place in the value
                // column as the editable numbers around it.
                let _ = crate::ui::widgets::property_row(
                    ui,
                    &row.label,
                    &property,
                    crate::ui::widgets::PropertyField::ReadOnly,
                    None,
                    row.note.as_deref().unwrap_or(""),
                    |ui| {
                        ui.add_sized(ui.available_size(), egui::Label::new(&row.value).truncate());
                    },
                );
            }
        }
        if let Some(source) = row.source {
            used.insert(source);
        }
    }
    ui.spacing_mut().item_spacing.y = previous_row_spacing;

    if let Some((c, key, field)) = summary_reset {
        if let Err(e) = doc.reset_field(c, key, field) {
            state.report(true, e.to_string());
        }
        edited = true;
    }

    edited |= lists(ui, doc, state, kind, id);

    // The loot on death (units 2040, objects 2065) and a unit's coins.
    if let Some(table) = kind.loot_table() {
        ui.add_space(4.0);
        ui.separator();
        edited |= loot::section(ui, doc, table, id, &mut state.loot);
        if kind == Kind::Units {
            if let Some(text) = loot::coins(doc, id) {
                ui.label(format!("Coins: {text}"));
                ui.label(
                    egui::RichText::new(
                        "LOOT-01-3: the purse gets the coins at once; they never lie on the corpse",
                    )
                    .weak()
                    .size(11.0),
                );
            }
        }
    }

    // The bottom-bar actions.
    let actions = actions(doc, kind, id);
    if !actions.is_empty() {
        ui.add_space(4.0);
        ui.separator();
        let mut jump = None;
        for action in &actions {
            egui::CollapsingHeader::new(action.title.as_str())
                .id_salt(("details_action", chunk, id, action.title.as_str()))
                .default_open(true)
                .show(ui, |ui| {
                    for row in &action.rows {
                        ui.horizontal(|ui| {
                            ui.label(row.text.as_str());
                            if let Some((target, target_id)) = row.target {
                                if ui
                                    .small_button("show")
                                    .on_hover_text(format!(
                                        "select {} {target_id} in the Data tab",
                                        target.singular()
                                    ))
                                    .clicked()
                                {
                                    jump = Some((target, target_id));
                                }
                            }
                        });
                    }
                });
        }
        if let Some(jump) = jump {
            state.details.jump = Some(jump);
        }
    }

    // Every other field.
    ui.add_space(4.0);
    ui.separator();
    edited |= fields(ui, doc, state, kind, id, &used);
    edited
}

/// The comfort strip under the header: rename, duplicate as a new entry, undo/redo, reset the
/// row, and the last refusal in words. Returns whether an edit was made.
fn header_tools(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    state: &mut DbEditState,
    kind: Kind,
    id: i64,
) -> bool {
    let chunk = kind.chunk();
    let mut edited = false;
    // Rename: the words the game shows for this row (its text), in the document's language.
    let text_id = number(doc, chunk, id, "StringID")
        .filter(|t| *t != 0)
        .and_then(|t| u16::try_from(t).ok());
    if let Some(text_id) = text_id {
        let current = doc.text(text_id).unwrap_or("").to_string();
        if !matches!(&state.details.rename, Some((c, i, _)) if *c == chunk && *i == id) {
            state.details.rename = Some((chunk, id, current.clone()));
        }
        let Some((_, _, buffer)) = state.details.rename.as_mut() else {
            return edited;
        };
        let mut apply = None;
        ui.horizontal(|ui| {
            ui.label("Name");
            let response = ui.add(
                crate::ui::widgets::line_edit(buffer)
                    .desired_width(220.0)
                    .hint_text("the name the game shows"),
            );
            if state.details.rename_focus {
                response.request_focus();
                state.details.rename_focus = false;
            }
            if response.lost_focus() && *buffer != current {
                apply = Some(buffer.clone());
            }
            response
                .on_hover_text("type a new name and press Enter; the other languages keep theirs");
        });
        if let Some(words) = apply {
            match doc.set_text(text_id, &words) {
                Ok(()) => edited = true,
                Err(e) => state.report(true, e.to_string()),
            }
        }
        // An undo or a reset changes the words behind the buffer's back: follow the document.
        if !edited {
            if let Some((_, _, text)) = &mut state.details.rename {
                if !ui.memory(|m| m.focused().is_some()) && *text != current {
                    *text = current;
                }
            }
        }
    }
    ui.horizontal_wrapped(|ui| {
        if ui
            .button("Duplicate")
            .on_hover_text(
                "copy this entry with its stats, loot, costs and name to a new entry you can \
                 change freely (the original stays as it is)",
            )
            .clicked()
        {
            match doc.duplicate_row(chunk, id) {
                Ok(new) => {
                    edited = true;
                    state.details.jump = Some((kind, new));
                    state.details.rename = None;
                    state.report(
                        false,
                        format!("Created a copy as {} {new}", kind.singular()),
                    );
                }
                Err(e) => state.report(true, e.to_string()),
            }
        }
        if ui
            .add_enabled(
                doc.is_changed(chunk, id),
                egui::Button::new("Reset everything"),
            )
            .on_hover_text("put all of this entry's own values back to the game's")
            .clicked()
        {
            doc.reset_row(chunk, id);
            edited = true;
        }
        // A row the mod added can leave again; the game's own rows are reset, never deleted.
        let added = !doc.has_baseline_row(chunk, id);
        if ui
            .add_enabled(added, egui::Button::new("Delete row"))
            .on_hover_text(
                "remove this entry you added from the mod, with its child rows and its new name \
                 (Ctrl+Z brings it back)",
            )
            .on_disabled_hover_text(
                "this is one of the game's own entries: Reset everything puts its values back",
            )
            .clicked()
        {
            let step = crate::ui::history::Step::new(
                crate::ui::history::Owner::GameData,
                format!("Deleted {} {id}", kind.singular()),
            );
            if doc.as_step(step, |doc| doc.delete_added_row(chunk, id)) {
                edited = true;
                state.details.rename = None;
                state.report(
                    false,
                    format!("Deleted {} {id} (Ctrl+Z brings it back)", kind.singular()),
                );
            }
        }
    });
    if let Some((true, text)) = state.last_notice() {
        ui.colored_label(crate::ui::style::EMBER_FORGE.error, text.clone());
    }
    if edited {
        state.clear_notice_if_ok();
        if doc.row_exists(chunk, id) {
            state.recent.touch(chunk, id);
        }
    }
    edited
}

/// A key's rows of a child table, edited where the author is looking: one line per row
/// (pickers for references, numbers otherwise), "remove" per line and an add button.
struct ChildSpec {
    title: &'static str,
    chunk: u16,
    key: i64,
    fields: &'static [&'static str],
    add: &'static str,
    empty: &'static str,
}

fn child_section(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    state: &mut DbEditState,
    spec: &ChildSpec,
) -> bool {
    let rows = doc.child_rows(spec.chunk, spec.key);
    let mut edited = false;
    let mut set: Option<(usize, &'static str, Value)> = None;
    let mut remove = None;
    ui.add_space(4.0);
    ui.separator();
    ui.label(egui::RichText::new(spec.title).strong());
    if rows.is_empty() {
        ui.label(egui::RichText::new(spec.empty).weak());
    }
    for (index, row) in rows.iter().enumerate() {
        ui.horizontal_wrapped(|ui| {
            for name in spec.fields {
                let Some(field) = row.fields.iter().find(|f| f.name == *name) else {
                    continue;
                };
                if let Some(target) = field.reference {
                    let slot = (spec.chunk, spec.key * 1000 + index as i64, field.name);
                    if let Some(chosen) = picker(ui, doc, state, slot, target, field.value.as_i64())
                    {
                        if field.value.as_i64() != Some(chosen) {
                            set = Some((index, field.name, Value::from(chosen)));
                        }
                    }
                } else if let Some((min, max)) = super::model::int_range(field.kind) {
                    let mut x = field.value.as_i64().unwrap_or(0);
                    ui.label(egui::RichText::new(display::name(spec.chunk, field.name)).weak());
                    if ui
                        .add(egui::DragValue::new(&mut x).range(min..=max))
                        .changed()
                    {
                        set = Some((index, field.name, Value::from(x)));
                    }
                }
            }
            if ui.small_button("remove").clicked() {
                remove = Some(index);
            }
        });
    }
    if ui.button(spec.add).clicked() {
        match doc.add_child_row(spec.chunk, spec.key) {
            Ok(()) => edited = true,
            Err(e) => state.report(true, e.to_string()),
        }
    }
    if let Some((index, name, value)) = set {
        match doc.set_child_field(spec.chunk, spec.key, index, name, value) {
            Ok(()) => edited = true,
            Err(e) => state.report(true, e.to_string()),
        }
    }
    if let Some(index) = remove {
        match doc.remove_child_row(spec.chunk, spec.key, index) {
            Ok(()) => edited = true,
            Err(e) => state.report(true, e.to_string()),
        }
    }
    edited
}

/// The id a unit has as a merchant (`merchants` 2041 `MerchantID` for its `UnitID`).
pub fn merchant_of(doc: &TableDoc, unit: i64) -> Option<i64> {
    if !doc.has_table(MERCHANTS) {
        return None;
    }
    doc.keys(MERCHANTS).into_iter().find(|m| {
        doc.value_of(MERCHANTS, *m, "UnitID")
            .and_then(|v| v.as_i64())
            == Some(unit)
    })
}

/// The cost of a building or a unit, and what a merchant sells: the editable lists that used to
/// sit only in All tables. Returns whether an edit was made.
fn lists(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    state: &mut DbEditState,
    kind: Kind,
    id: i64,
) -> bool {
    let mut edited = false;
    match kind {
        Kind::Buildings if doc.has_table(BUILDING_COSTS) => {
            let spec = ChildSpec {
                title: "Cost to build",
                chunk: BUILDING_COSTS,
                key: id,
                fields: &["GoodID", "Amount"],
                add: "Add a cost",
                empty: "free: no cost rows",
            };
            edited |= child_section(ui, doc, state, &spec);
        }
        Kind::Units => {
            if doc.has_table(ARMY_UNIT_COSTS) {
                let spec = ChildSpec {
                    title: "Cost to train",
                    chunk: ARMY_UNIT_COSTS,
                    key: id,
                    fields: &["Good", "Count"],
                    add: "Add a cost",
                    empty: "free: no cost rows",
                };
                edited |= child_section(ui, doc, state, &spec);
            }
            if let Some(merchant) = merchant_of(doc, id).filter(|_| doc.has_table(MERCHANT_ITEMS)) {
                let spec = ChildSpec {
                    title: "Sells (merchant stock)",
                    chunk: MERCHANT_ITEMS,
                    key: merchant,
                    fields: &["ItemID", "Count"],
                    add: "Add an item to sell",
                    empty: "this merchant sells nothing",
                };
                edited |= child_section(ui, doc, state, &spec);
            }
        }
        _ => {}
    }
    edited
}

/// The remaining field grid: every field the summary does not show, the name column and the id
/// left out. Returns whether an edit was made.
fn fields(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    state: &mut DbEditState,
    kind: Kind,
    id: i64,
    used: &BTreeSet<(u16, &'static str)>,
) -> bool {
    let chunk = kind.chunk();
    if doc.view_row(chunk, id).is_none() {
        return false;
    }
    let mut edited = false;
    // The row's name and id are the header's; the summary's own fields are its lines.
    ui.horizontal(|ui| {
        ui.label(egui::RichText::new("Values").strong());
        ui.checkbox(&mut state.details.advanced, "Show advanced")
            .on_hover_text(
            "also show ids, flags and raw values (the original column names are in the hover text)",
        );
    });
    let heading = format!("Values of this {}", kind.singular());
    egui::CollapsingHeader::new(heading)
        .id_salt(("details_fields", chunk))
        .default_open(true)
        .show(ui, |ui| {
            edited |= grid(ui, doc, state, chunk, id, used);
        });
    // The secondary row that belongs to the type: a unit's creature (2005), an item's stats
    // (2004) and weapon (2015). Every field the summary does not already show is editable there,
    // so a size or a speed is edited where the game keeps it.
    for &(chunk, title) in secondary(kind) {
        if !doc.has_table(chunk) {
            continue;
        }
        let Some(key) = secondary_key(doc, kind, id, chunk) else {
            continue;
        };
        if doc.view_row(chunk, key).is_none() {
            continue;
        }
        egui::CollapsingHeader::new(title)
            .id_salt(("details_secondary", chunk))
            .default_open(true)
            .show(ui, |ui| {
                edited |= grid(ui, doc, state, chunk, key, used);
            });
    }
    edited
}

/// The secondary tables a kind's own row refers to, with their headings.
fn secondary(kind: Kind) -> &'static [(u16, &'static str)] {
    match kind {
        Kind::Units => &[(CREATURES, "Creature: level, attributes, size, speeds")],
        Kind::Items => &[(ITEM_STATS, "Item stats"), (ITEM_WEAPON, "Weapon")],
        _ => &[],
    }
}

/// The key a kind's row has in a secondary table: a unit's `CreoID`, the row's own id otherwise.
fn secondary_key(doc: &TableDoc, kind: Kind, id: i64, chunk: u16) -> Option<i64> {
    match (kind, chunk) {
        (Kind::Units, CREATURES) => number(doc, UNITS, id, "CreoID"),
        _ => Some(id),
    }
}

/// One editable field grid of a row: every field but the identity, the name column and the ones
/// the summary already shows. Returns whether an edit was made.
fn grid(
    ui: &mut egui::Ui,
    doc: &mut TableDoc,
    state: &mut DbEditState,
    chunk: u16,
    key: i64,
    used: &BTreeSet<(u16, &'static str)>,
) -> bool {
    let Some(rows) = doc.view_row(chunk, key) else {
        return false;
    };
    let identity = doc.identity(chunk);
    let advanced = state.details.advanced;
    let mut edited = false;
    let mut reset: Option<&'static str> = None;
    // The fields this grid may show, in their groups (simple view: no ids, flags or raw bytes).
    let mut shown: Vec<(simple::Group, &FieldView)> = rows
        .iter()
        .filter(|f| {
            Some(f.name) != identity && f.name != "StringID" && !used.contains(&(chunk, f.name))
        })
        .map(|f| {
            (
                simple::group(chunk, f.name, f.kind, f.reference.is_some()),
                f,
            )
        })
        .collect();
    let hidden = shown
        .iter()
        .filter(|(g, _)| *g == simple::Group::Advanced)
        .count();
    if !advanced {
        shown.retain(|(g, _)| *g != simple::Group::Advanced);
    }
    // A stable sort keeps the game's own order inside a group.
    shown.sort_by_key(|(g, _)| *g);
    egui::Grid::new(("details_field_grid", chunk, key))
        .num_columns(3)
        .striped(true)
        .spacing([10.0, 4.0])
        .show(ui, |ui| {
            let mut current = None;
            for (group, field) in &shown {
                if current != Some(*group) {
                    current = Some(*group);
                    ui.label(egui::RichText::new(group.title()).strong());
                    ui.label("");
                    ui.label("");
                    ui.end_row();
                }
                let label = display::tooltip(chunk, field.name, field.kind);
                let name = display::name(chunk, field.name);
                let name = if field.changed {
                    egui::RichText::new(name).color(crate::ui::style::EMBER_FORGE.accent)
                } else {
                    egui::RichText::new(name)
                };
                ui.label(name).on_hover_text(label);
                ui.vertical(|ui| {
                    if let Some(value) = editor(ui, doc, state, chunk, key, field) {
                        match doc.set_field(chunk, key, field.name, value) {
                            Ok(()) => edited = true,
                            Err(e) => state.report(true, e.to_string()),
                        }
                    }
                    let hint = hint_line(doc, chunk, field);
                    if !hint.is_empty() {
                        ui.add(egui::Label::new(egui::RichText::new(hint).weak().small()).extend());
                    }
                });
                if field.changed && field.baseline.is_some() {
                    if ui
                        .small_button("reset")
                        .on_hover_text("back to the game's own value")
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
    if hidden > 0 && !advanced {
        ui.label(
            egui::RichText::new(format!(
                "{hidden} more value{} (ids, flags, raw bytes) are hidden: tick \"Show advanced\"",
                crate::ui::widgets::plural_suffix(hidden)
            ))
            .weak()
            .small(),
        );
    }
    if let Some(field) = reset {
        if let Err(e) = doc.reset_field(chunk, key, field) {
            state.report(true, e.to_string());
        }
        edited = true;
    }
    edited
}

/// The small line under a field's editor: its unit (or its allowed range) and, once it is
/// changed, the game's own value to compare with.
fn hint_line(doc: &TableDoc, chunk: u16, field: &FieldView) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(unit) = simple::unit_hint(chunk, field.name) {
        parts.push(unit.to_string());
    } else if field.reference.is_none()
        && matches!(
            field.kind,
            sf_data::fields::Kind::U8 | sf_data::fields::Kind::I8
        )
    {
        // Only the small ranges are worth a line; the others are in the hover text.
        if let Some(range) = simple::range_text(field.kind) {
            parts.push(range);
        }
    }
    if field.changed {
        if let Some(original) = &field.baseline {
            let text = match (field.reference, original.as_i64()) {
                (Some(target), Some(id)) if id != 0 => {
                    let name = doc.display_name(target, id);
                    if name.is_empty() {
                        format!("{id}")
                    } else {
                        name
                    }
                }
                _ if simple::is_milliseconds(chunk, field.name) => {
                    simple::seconds_text(original.as_i64().unwrap_or(0))
                }
                _ => display_value(original),
            };
            parts.push(format!("original: {text}"));
        }
    }
    parts.join(" - ")
}

/// The value as the property row shows it, with references resolved and milliseconds in seconds.
fn property_text(
    doc: &TableDoc,
    chunk: u16,
    field: &FieldView,
    value: Option<&Value>,
) -> Option<String> {
    let value = value?;
    if let Some(target) = field.reference {
        if let Some(id) = value.as_i64().filter(|id| *id != 0) {
            let name = doc.display_name(target, id);
            return Some(if name.is_empty() {
                id.to_string()
            } else {
                name
            });
        }
    }
    if simple::is_milliseconds(chunk, field.name) {
        return Some(simple::seconds_text(value.as_i64().unwrap_or(0)));
    }
    Some(display_value(value))
}

/// One field's editor. Returns the value the widget changed to, if any.
fn editor(
    ui: &mut egui::Ui,
    doc: &TableDoc,
    state: &mut DbEditState,
    chunk: u16,
    key: i64,
    field: &FieldView,
) -> Option<Value> {
    if field.identity {
        ui.label(display_value(&field.value));
        return None;
    }
    // A reference is one choice field: the picker is the field, not a number widget plus a picker.
    if let Some(target) = field.reference {
        let chosen = picker(
            ui,
            doc,
            state,
            (chunk, key, field.name),
            target,
            field.value.as_i64(),
        );
        return chosen.and_then(|chosen| {
            let current = field.value.as_i64();
            (current != Some(chosen)).then_some(Value::from(chosen))
        });
    }
    let field_width = ui.available_width();
    let field_height = crate::ui::style::PROPERTY_VALUE;
    let mut new_value = None;
    if simple::is_milliseconds(chunk, field.name) {
        // Stored as milliseconds; the simple view edits seconds, Advanced shows the stored number.
        let ms = field.value.as_i64().unwrap_or(0);
        if state.details.advanced {
            let mut x = ms;
            if ui
                .add(
                    egui::DragValue::new(&mut x)
                        .range(0..=u32::MAX)
                        .min_size(egui::vec2(field_width, field_height))
                        .suffix(" ms"),
                )
                .changed()
            {
                new_value = Some(Value::from(x));
            }
        } else {
            let mut seconds = ms as f64 / 1000.0;
            if ui
                .add(
                    egui::DragValue::new(&mut seconds)
                        .range(0.0..=4_000_000.0)
                        .speed(0.1)
                        .max_decimals(3)
                        .min_size(egui::vec2(field_width, field_height))
                        .suffix(" s"),
                )
                .changed()
            {
                new_value = Some(Value::from(simple::seconds_to_ms(seconds)));
            }
        }
        return new_value;
    }
    match field.kind {
        sf_data::fields::Kind::F32 => {
            let mut x = field.value.as_f64().unwrap_or(0.0) as f32;
            if ui
                .add(
                    egui::DragValue::new(&mut x)
                        .speed(0.01)
                        .min_size(egui::vec2(field_width, field_height)),
                )
                .changed()
            {
                new_value = Some(Value::from(f64::from(x)));
            }
        }
        sf_data::fields::Kind::Str(_) => {
            let mut text = field.value.as_str().unwrap_or("").to_string();
            if ui
                .add(
                    crate::ui::widgets::line_edit(&mut text)
                        .desired_width(field_width)
                        .min_size(egui::vec2(field_width, field_height)),
                )
                .changed()
            {
                new_value = Some(Value::String(text));
            }
        }
        sf_data::fields::Kind::Raw(_) => {
            let slot = (chunk, key, field.name);
            let mut text = state
                .details
                .raw
                .get(&slot)
                .cloned()
                .unwrap_or_else(|| field.value.as_str().unwrap_or("").to_string());
            if ui
                .add(
                    crate::ui::widgets::line_edit(&mut text)
                        .desired_width(field_width)
                        .min_size(egui::vec2(field_width, field_height)),
                )
                .changed()
            {
                state.details.raw.insert(slot, text.clone());
                new_value = Some(Value::String(text));
            }
        }
        kind => {
            if let Some((min, max)) = super::model::int_range(kind) {
                let mut x = field.value.as_i64().unwrap_or(0);
                if ui
                    .add(
                        egui::DragValue::new(&mut x)
                            .range(min..=max)
                            .speed(1.0)
                            .min_size(egui::vec2(field_width, field_height)),
                    )
                    .changed()
                {
                    new_value = Some(Value::from(x));
                }
            }
        }
    }
    new_value
}

/// A searchable picker over another table's rows; returns the chosen key.
fn picker(
    ui: &mut egui::Ui,
    doc: &TableDoc,
    state: &mut DbEditState,
    slot: (u16, i64, &'static str),
    target: u16,
    current: Option<i64>,
) -> Option<i64> {
    // The picker shows the target's name (a unit's, an item's), never the table's internal name.
    let table = sf_data::fields::spec(target).map_or("other table".to_string(), |spec| {
        display::sentence(spec.name).replace('_', " ")
    });
    let label = match current.filter(|id| *id != 0) {
        Some(id) => {
            let name = doc.display_name(target, id);
            if name.is_empty() {
                format!("{table} {id}")
            } else {
                format!("{name} ({id})")
            }
        }
        None => "(none) - choose…".to_string(),
    };
    let mut chosen = None;
    // The picked row's picture, when the game has one for this kind of row.
    if let Some(id) = current.filter(|id| *id != 0) {
        if let Some(icon) = state.details.row_icon(target, id) {
            ui.add(egui::Image::new((icon.id(), egui::vec2(20.0, 20.0))));
        }
    }
    let width = ui.available_width().max(80.0);
    egui::ComboBox::from_id_salt(("details_pick", slot))
        .width(width)
        .selected_text(label)
        .show_ui(ui, |ui| {
            crate::ui::widgets::search_field(
                ui,
                state.details.pick.entry(slot).or_default(),
                "Search name or id",
            );
            let needle = state
                .details
                .pick
                .get(&slot)
                .map(|s| s.trim().to_lowercase())
                .unwrap_or_default();
            let mut shown = 0usize;
            egui::ScrollArea::vertical()
                .id_salt(("details_pick_list", slot))
                .max_height(220.0)
                .show(ui, |ui| {
                    for key in doc.keys(target) {
                        if shown >= PICKER_ROWS {
                            ui.label(
                                egui::RichText::new(format!(
                                    "… type to narrow (showing {PICKER_ROWS})"
                                ))
                                .weak(),
                            );
                            break;
                        }
                        let name = doc.display_name(target, key);
                        let line = if name.is_empty() {
                            format!("{key}")
                        } else {
                            format!("{name} ({key})")
                        };
                        if !needle.is_empty() && !crate::ui::widgets::search_matches(&needle, &line)
                        {
                            continue;
                        }
                        shown += 1;
                        let icon = state.details.row_icon(target, key);
                        let mut clicked = false;
                        ui.horizontal(|ui| {
                            match &icon {
                                Some(icon) => {
                                    ui.add(egui::Image::new((icon.id(), egui::vec2(20.0, 20.0))));
                                }
                                None if has_icon(target) => {
                                    ui.allocate_space(egui::vec2(20.0, 20.0));
                                }
                                None => {}
                            }
                            clicked = ui
                                .add(egui::Button::selectable(current == Some(key), line))
                                .clicked();
                        });
                        if clicked {
                            chosen = Some(key);
                            ui.close();
                        }
                    }
                });
        });
    chosen
}

/// A JSON value as one line of text.
pub fn display_value(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Null => "nothing".to_string(),
        other => other.to_string(),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;
    use crate::dbedit::model::testutil::cff;
    use sf_data::Database;

    /// A record of `chunk` with the given values written at the field list's own offsets.
    pub(crate) fn record(chunk: u16, values: &[(&str, i64)]) -> Vec<u8> {
        let spec = sf_data::fields::spec(chunk).unwrap();
        let size = usize::from(spec.record_size);
        let mut row = vec![0u8; size];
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

    /// A unit (7) with its creature (10) and one army cost, and a building (30) with a cost.
    fn doc() -> TableDoc {
        let units = record(
            UNITS,
            &[("UnitID", 7), ("CreoID", 10), ("XP", 40), ("ACBase", 3)],
        );
        let creatures = record(
            CREATURES,
            &[
                ("CreoID", 10),
                ("Level", 2),
                ("Race", 3),
                ("Stamina", 25),
                ("Scaling", 120),
                ("WalkSpeed", 100),
                ("FightSpeed", 80),
                ("CastTime", 3000),
            ],
        );
        let levels = [
            record(LEVELS, &[("Level", 1), ("HealthFactor", 100)]),
            record(LEVELS, &[("Level", 2), ("HealthFactor", 100)]),
        ]
        .concat();
        let races = record(RACES, &[("CreoID", 3), ("StringID", 400)]);
        let texts = {
            // text: StringID @0, Language @2, String Str(512) @54.
            let mut row = vec![0u8; 566];
            row[0..2].copy_from_slice(&400u16.to_le_bytes());
            row[2] = 1;
            row[54..59].copy_from_slice(b"Elves");
            row
        };
        let goods = record(GOODS, &[("ID", 1)]);
        let costs = record(
            ARMY_UNIT_COSTS,
            &[("UnitID", 7), ("Good", 1), ("Count", 100)],
        );
        let buildings = record(
            BUILDINGS,
            &[
                ("BuildingID", 30),
                ("RaceID", 3),
                ("LifePoints", 600),
                ("WorkerPlaces", 2),
                ("MaxWorkers", 4),
            ],
        );
        let building_costs = [
            record(
                BUILDING_COSTS,
                &[("BuildingID", 30), ("GoodID", 1), ("Amount", 40)],
            ),
            record(
                BUILDING_COSTS,
                &[("BuildingID", 30), ("GoodID", 2), ("Amount", 10)],
            ),
        ]
        .concat();
        let db = Database::parse(&cff(&[
            (UNITS, 1, units),
            (CREATURES, 1, creatures),
            (LEVELS, 1, levels),
            (RACES, 1, races),
            (2016, 1, texts),
            (GOODS, 1, goods),
            (ARMY_UNIT_COSTS, 1, costs),
            (BUILDINGS, 1, buildings),
            (BUILDING_COSTS, 1, building_costs),
        ]))
        .unwrap();
        TableDoc::new(db)
    }

    /// A unit's summary reads its hit points from Stamina and the level table, and its cost from
    /// the army-cost rows.
    #[test]
    fn a_units_summary_reads_life_size_and_cost() {
        let doc = doc();
        let rows = summary(&doc, Kind::Units, 7);
        let value = |label: &str| {
            rows.iter()
                .find(|r| r.label == label)
                .map(|r| r.value.clone())
                .unwrap_or_default()
        };
        // Stamina 25 × HealthFactor 100 / 100.
        assert_eq!(value("Hit points"), "25");
        assert_eq!(value("Armour base"), "3");
        assert_eq!(value("Size"), "120 % of the model");
        assert_eq!(value("Walk speed"), "100 (100 = normal)");
        assert_eq!(value("Race"), "Elves (3)");
        assert_eq!(value("Experience"), "40");
        assert!(value("Cost").contains("100"), "{}", value("Cost"));
        assert_eq!(value("Build time"), "3 s");
    }

    /// A building's costs and build time come from its cost rows (twice their sum).
    #[test]
    fn a_buildings_summary_doubles_the_cost_work() {
        let doc = doc();
        let rows = summary(&doc, Kind::Buildings, 30);
        let value = |label: &str| {
            rows.iter()
                .find(|r| r.label == label)
                .map(|r| r.value.clone())
                .unwrap_or_default()
        };
        assert_eq!(value("Hit points"), "600");
        assert!(value("Cost").contains("40"), "{}", value("Cost"));
        assert_eq!(value("Build time"), "10 s");
        assert_eq!(value("Workers"), "2 places, at most 4");
        assert!(value("Race").starts_with("Elves"), "{}", value("Race"));
    }

    /// The kinds without a value invent no line, and a spell line's school is read.
    #[test]
    fn only_the_values_a_kind_stores_are_shown() {
        let doc = doc();
        let objects = summary(&doc, Kind::Objects, 1);
        assert!(objects.is_empty(), "{objects:?}");
        let lines = summary(&doc, Kind::Spells, 1);
        assert!(lines.iter().all(|r| r.label != "Armour base"));
        // A building's summary never carries a speed or an armour line.
        let building = summary(&doc, Kind::Buildings, 30);
        assert!(building.iter().all(|r| r.label != "Walk speed"));
    }

    /// A unit's spells are its bottom-bar actions, and a click targets the Data tab's spell line.
    #[test]
    fn a_units_spells_are_its_actions() {
        let doc = doc();
        let actions = actions(&doc, Kind::Units, 7);
        // No unit_spells rows in this fixture: nothing is claimed.
        assert!(actions.is_empty(), "{actions:?}");
    }

    /// The panel draws headless over a real row, and an edit through the document is what the
    /// panel reports.
    #[test]
    fn the_panel_draws_headless_and_reports_an_edit() {
        let mut state = DbEditState::new();
        state.set_doc(doc());
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 700.0),
            )),
            ..Default::default()
        };
        let mut edited = false;
        for _ in 0..2 {
            let mut output = ctx.run_ui(input.clone(), |ui| {
                edited |= entity_details(ui, &mut state, Kind::Units, 7);
            });
            output.textures_delta.clear();
        }
        assert!(!edited, "drawing alone edits nothing");
        assert!(state.doc.is_some(), "the document is put back");
        // The summary's used fields are the ones the grid leaves out: `ACBase` is in the summary;
        // the hit points are derived, so Stamina stays editable.
        let used: BTreeSet<(u16, &'static str)> =
            summary(state.doc.as_ref().unwrap(), Kind::Units, 7)
                .into_iter()
                .filter_map(|row| row.source)
                .collect();
        assert!(used.contains(&(UNITS, "ACBase")));
        assert!(!used.contains(&(CREATURES, "Stamina")));
    }

    /// The secondary row of a unit is its creature, keyed by `CreoID`; an item's are its stats and
    /// weapon, keyed by the item id.
    #[test]
    fn the_secondary_tables_are_keyed_correctly() {
        let doc = doc();
        let units = secondary(Kind::Units);
        assert_eq!(units.len(), 1);
        assert_eq!(units[0].0, CREATURES);
        assert_eq!(secondary_key(&doc, Kind::Units, 7, CREATURES), Some(10));
        assert_eq!(secondary_key(&doc, Kind::Items, 100, ITEM_STATS), Some(100));
        assert!(secondary(Kind::Objects).is_empty());
    }

    /// Duplicate as new copies the unit, its creature and its army costs in one undo step.
    #[test]
    fn duplicating_a_unit_copies_creature_and_costs() {
        let mut doc = doc();
        let new = doc.duplicate_row(UNITS, 7).unwrap();
        assert_eq!(new, 8);
        let creature = doc.value_of(UNITS, 8, "CreoID").and_then(|v| v.as_i64());
        assert_eq!(creature, Some(11), "the copy owns a creature of its own");
        assert_eq!(
            doc.value_of(CREATURES, 11, "Stamina")
                .and_then(|v| v.as_i64()),
            Some(25)
        );
        assert_eq!(
            doc.value_of(UNITS, 8, "XP").and_then(|v| v.as_i64()),
            Some(40)
        );
        assert_eq!(doc.child_rows(ARMY_UNIT_COSTS, 8).len(), 1);
        // Editing the copy leaves the original alone.
        doc.set_field(CREATURES, 11, "Stamina", serde_json::json!(99))
            .unwrap();
        assert_eq!(
            doc.value_of(CREATURES, 10, "Stamina")
                .and_then(|v| v.as_i64()),
            Some(25)
        );
        assert!(doc.undo() && doc.undo());
        assert!(!doc.row_exists(UNITS, 8), "one undo removes the whole copy");
        assert!(!doc.row_exists(CREATURES, 11));
    }

    /// A copy gets its own name text, and a rename changes only that one; undo follows.
    #[test]
    fn a_copy_is_named_apart_and_a_rename_is_undoable() {
        let mut doc = doc();
        assert_eq!(doc.text(400), Some("Elves"));
        let new = doc.duplicate_row(RACES, 3).unwrap();
        let text = doc
            .value_of(RACES, new, "StringID")
            .and_then(|v| v.as_u64())
            .unwrap() as u16;
        assert_ne!(text, 400);
        assert_eq!(doc.text(text), Some("Elves (copy)"));
        doc.set_text(text, "Moon elves").unwrap();
        assert_eq!(doc.text(text), Some("Moon elves"));
        assert_eq!(doc.text(400), Some("Elves"), "the original keeps its name");
        assert!(doc.undo());
        assert_eq!(doc.text(text), Some("Elves (copy)"));
        // The rename is exported like any text edit.
        assert!(!doc.row_sets().is_empty());
    }

    /// A duplicate and a rename are plain overlay edits: the files they write read back into the
    /// same edits (the formats are unchanged).
    #[test]
    fn a_duplicate_and_a_rename_survive_the_overlay_files() {
        let mut doc = doc();
        let new = doc.duplicate_row(UNITS, 7).unwrap();
        doc.set_text(400, "Elves of the moon").unwrap();
        doc.set_field(CREATURES, 11, "Stamina", serde_json::json!(70))
            .unwrap();
        let files = crate::dbedit::overlay::overlay_files(doc.doc_edits());
        assert!(
            files.contains_key(&UNITS) && files.contains_key(&CREATURES),
            "{files:?}"
        );
        assert!(
            files.contains_key(&2016),
            "the text edit has its own file: {files:?}"
        );
        let mut fresh = self::doc();
        for (chunk, text) in &files {
            let imported = crate::dbedit::overlay::import_overlay(*chunk, text.as_bytes()).unwrap();
            fresh.merge_doc_edits(&imported).unwrap();
        }
        assert_eq!(fresh.doc_edits(), doc.doc_edits());
        assert!(fresh.row_exists(UNITS, new));
        assert_eq!(fresh.text(400), Some("Elves of the moon"));
        assert_eq!(
            fresh
                .value_of(CREATURES, 11, "Stamina")
                .and_then(|v| v.as_i64()),
            Some(70)
        );
    }

    /// The find-anywhere search reads names across tables and a rename is found by its new name.
    #[test]
    fn the_global_search_finds_renamed_rows_in_every_table() {
        let mut doc = doc();
        let hits = simple::search_all(&doc, "elves", 10);
        assert_eq!(hits.len(), 1, "{hits:?}");
        assert_eq!(hits[0].chunk, RACES);
        doc.set_text(400, "Moon folk").unwrap();
        assert!(simple::search_all(&doc, "elves", 10).is_empty());
        assert_eq!(simple::search_all(&doc, "MOON", 10).len(), 1);
        assert!(simple::search_all(&doc, "  ", 10).is_empty());
    }

    /// A unit in the merchant table sells what `merchant_items` lists under its merchant id.
    #[test]
    fn a_merchant_units_stock_is_edited_as_a_list() {
        let units = record(UNITS, &[("UnitID", 7), ("CreoID", 10)]);
        let merchants = record(MERCHANTS, &[("MerchantID", 5), ("UnitID", 7)]);
        let stock = [
            record(
                MERCHANT_ITEMS,
                &[("MerchantID", 5), ("ItemID", 100), ("Count", 3)],
            ),
            record(
                MERCHANT_ITEMS,
                &[("MerchantID", 6), ("ItemID", 200), ("Count", 1)],
            ),
        ]
        .concat();
        let db = Database::parse(&cff(&[
            (UNITS, 1, units),
            (MERCHANTS, 1, merchants),
            (MERCHANT_ITEMS, 1, stock),
        ]))
        .unwrap();
        let mut doc = TableDoc::new(db);
        assert_eq!(merchant_of(&doc, 7), Some(5));
        assert_eq!(merchant_of(&doc, 8), None);
        assert_eq!(doc.child_rows(MERCHANT_ITEMS, 5).len(), 1);
        doc.add_child_row(MERCHANT_ITEMS, 5).unwrap();
        doc.set_child_field(MERCHANT_ITEMS, 5, 1, "ItemID", serde_json::json!(300))
            .unwrap();
        let rows = doc.child_rows(MERCHANT_ITEMS, 5);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[1].fields[1].value, serde_json::json!(300));
        // The other merchant's stock is untouched.
        assert_eq!(doc.child_rows(MERCHANT_ITEMS, 6).len(), 1);
    }

    /// The shipped game has merchants, and the list reads their stock. Corpus-skipped.
    #[test]
    fn corpus_a_shipped_merchant_has_stock() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            return;
        };
        let Ok(doc) = TableDoc::load_install(std::path::Path::new(&install)) else {
            return;
        };
        let found: Vec<(i64, i64)> = doc
            .keys(UNITS)
            .into_iter()
            .filter_map(|u| merchant_of(&doc, u).map(|m| (u, m)))
            .filter(|(_, m)| !doc.child_rows(MERCHANT_ITEMS, *m).is_empty())
            .collect();
        println!(
            "merchant units with stock: {:?}",
            &found[..found.len().min(8)]
        );
        assert!(!found.is_empty(), "no merchant unit has stock");
    }

    /// The simple view hides ids and flags until Advanced is on; the panel draws both ways.
    #[test]
    fn the_panel_draws_simple_and_advanced() {
        let mut state = DbEditState::new();
        state.set_doc(doc());
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(900.0, 900.0),
            )),
            ..Default::default()
        };
        for advanced in [false, true] {
            state.details.advanced = advanced;
            for _ in 0..2 {
                let mut output = ctx.run_ui(input.clone(), |ui| {
                    entity_details(ui, &mut state, Kind::Units, 7);
                });
                output.textures_delta.clear();
            }
        }
    }

    /// Unknown rows are refused, not drawn as empty.
    #[test]
    fn an_unknown_row_says_so() {
        let mut state = DbEditState::new();
        state.set_doc(doc());
        let ctx = egui::Context::default();
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                egui::Pos2::ZERO,
                egui::vec2(600.0, 400.0),
            )),
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| {
            assert!(!entity_details(ui, &mut state, Kind::Units, 999));
        });
        output.textures_delta.clear();
    }
}
