// SPDX-License-Identifier: GPL-3.0-or-later
//! The effective faction model: one race row and every RTS row that belongs to it.
//!
//! A faction is keyed by the **engine race** (2022 `CreoID`, 2029 `RaceID`, 2005 `Race`), not by
//! the diplomacy faction (2022 `Faction` -> 2023). Several creature races may share a diplomacy
//! faction, but a seat plays one race. The model therefore reads both numbers and never uses a
//! map/unit name to decide membership.
//!
//! Sources: RACE-01-01/-06 (2022/2023), RTS-01-02/-05/-17 (2029/2031/2001/2028/2003/2005),
//! RACE-NEW (2037), EDITOR-DATA-6 (2012 icons), RTS-01-41 (map chunk `0xB` starts).

use crate::dbedit::buildtree;
use crate::dbedit::factions;
use crate::dbedit::model::TableDoc;
use std::collections::{BTreeMap, BTreeSet};

pub use factions::Relation;

/// `racevalues` (2022).
pub const RACES: u16 = factions::RACES;
/// The directed diplomacy matrix (2023).
pub const RELATIONS: u16 = factions::FACTIONS_AGGRO;
/// `items` (2003): worker runes and plan scrolls/board entries.
pub const ITEMS: u16 = factions::ITEMS;
/// `creature_parameters` (2005).
pub const CREATURES: u16 = factions::CREATURES;
/// `units` (2024).
pub const UNITS: u16 = factions::UNITS;
/// `buildings` (2029).
pub const BUILDINGS: u16 = factions::BUILDINGS;
/// Building costs (2031).
pub const BUILDING_COSTS: u16 = factions::BUILDING_COSTS;
/// Research (2036).
pub const UPGRADES: u16 = factions::UPGRADES;
/// Army-unit building requirements (2001).
pub const UNIT_BUILDINGS: u16 = buildtree::ARMY_UNIT_BUILDINGS;
/// Army-unit costs (2028).
pub const UNIT_COSTS: u16 = buildtree::ARMY_UNIT_COSTS;
/// Unit equipment (2025).
pub const UNIT_EQUIPMENT: u16 = 2025;
/// Unit spells (2026).
pub const UNIT_SPELLS: u16 = 2026;
/// Unit loot (2040).
pub const UNIT_LOOT: u16 = 2040;
/// Creature skills (2006).
pub const CREATURE_SKILLS: u16 = 2006;
/// Creature spells (2067).
pub const CREATURE_SPELLS: u16 = 2067;
/// Item UI/icon rows (2012).
pub const ITEM_UI: u16 = 2012;
/// Text rows (2016).
pub const TEXT: u16 = 2016;
/// Goods/resource names (2044).
pub const GOODS: u16 = buildtree::GOODS;
/// Object types, including monuments and deposits (2050).
pub const OBJECTS: u16 = 2050;
/// Object outlines (2057, variable-length).
pub const OBJECT_OUTLINES: u16 = 2057;
/// Building outlines (2030, variable-length).
pub const BUILDING_OUTLINES: u16 = 2030;
/// Extended descriptions (2059).
pub const DESCRIPTIONS: u16 = 2059;
/// OpenForce's race extension (2037) and race body extension (2038).
pub const RACE_EXTENSION: u16 = sf_game::rts::catalog::RACE_EXTENSION;
pub const RACE_BODY_EXTENSION: u16 = sf_game::rts::catalog::RACE_BODY_EXTENSION;
pub const BUILDING_EXTENSION: u16 = sf_game::rts::catalog::BUILDING_EXTENSION;
pub const UNIT_EXTENSION: u16 = sf_game::rts::catalog::UNIT_EXTENSION;
pub const UPGRADE_EXTENSION: u16 = sf_game::rts::catalog::UPGRADE_EXTENSION;

/// A race's typed AI profile (AI-02-40): `sf-ai`'s own sparse schema. The editor keeps no copy
/// of its rules; the section the project writes is [`super::ai::AiDoc`].
pub use sf_ai::profile::AiProfile;

/// One building in a faction's kit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Building {
    pub id: u16,
    pub name: String,
    pub requires: u16,
    pub costs: Vec<buildtree::Cost>,
    pub upgrades: Vec<u16>,
    pub units: Vec<u16>,
    pub outline_rows: usize,
}

/// One unit in a faction's kit.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Unit {
    pub id: u16,
    pub name: String,
    pub creature: u16,
    pub costs: Vec<buildtree::Cost>,
    pub requires: Vec<u16>,
    pub equipment_rows: usize,
    pub spell_rows: usize,
    pub loot_rows: usize,
    /// A unit plan (2003 type 6/8) makes this a monument-roster unit.
    pub roster: bool,
}

/// One worker rune (2003 type 2).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkerRune {
    pub item: u16,
    pub name: String,
    pub creature: u16,
    pub level: u8,
    pub icon: Option<String>,
}

/// One plan item (2003 type 6..=9).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Plan {
    pub item: u16,
    pub kind: u8,
    pub race: u8,
    pub building: Option<u16>,
    pub unit: Option<u16>,
    pub icon: Option<String>,
}

/// The race monument's object row.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Monument {
    pub kind: u16,
    pub name: String,
    pub outline_rows: usize,
}

/// One good used by the kit. Goods themselves are global rows, not copied per faction.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ResourceUse {
    pub good: u8,
    pub name: String,
    pub building_amount: u32,
    pub unit_amount: u32,
}

/// The map-start template carried by the model.
///
/// Coordinates and owners belong to a map (`0xB`, RTS-01-41), not to `GameData.cff`. The faction
/// therefore carries the building types a map can start with; UX-13 adds placement templates.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct StartKit {
    pub buildings: Vec<u8>,
    pub monument: Option<u16>,
}

/// One race and its complete effective RTS kit.
#[derive(Clone, Debug, PartialEq)]
pub struct Faction {
    pub race: u8,
    pub faction: u16,
    pub name: String,
    pub name_text: u16,
    /// The race this kit was copied from; `None` for a shipped/blank race.
    pub source_race: Option<u8>,
    /// The race's overrides in the project's AI section; `None` is Automatic. The tables do not
    /// hold it: the caller that has the project's section fills it ([`super::rules::Facts`]).
    pub ai: Option<AiProfile>,
    /// Why the project's `ai/profiles.json` cannot be read, when it cannot (filled like `ai`).
    pub ai_error: Option<String>,
    pub rune_race: u8,
    /// The race's own worker body items (plain, employed) from chunk 2038, when it has them;
    /// `None` means the engine race's hard-coded pair.
    pub worker_body: Option<(u16, u16)>,
    pub headquarters: Option<(u8, u8, u8)>,
    pub monument: Option<Monument>,
    pub buildings: Vec<Building>,
    pub units: Vec<Unit>,
    pub worker_runes: Vec<WorkerRune>,
    pub plans: Vec<Plan>,
    pub relations: Vec<Relation>,
    pub incoming_relations: Vec<Relation>,
    pub resources: Vec<ResourceUse>,
    pub start: StartKit,
}

impl Faction {
    /// Read a race from the effective document, including every overlay edit.
    pub fn load(doc: &TableDoc, race: u8) -> Result<Self, String> {
        let key = i64::from(race);
        if !doc.row_exists(RACES, key) {
            return Err(format!("there is no race {race}"));
        }
        let name_text = u16_at(doc, RACES, key, "StringID");
        let name = nonempty(
            crate::dbedit::display::race_name(&doc.display_name(RACES, key)),
            || format!("race {race}"),
        );
        let faction = u16_at(doc, RACES, key, "Faction");
        if faction > u16::from(u8::MAX) {
            return Err(format!(
                "race {race} names diplomacy faction {faction}, outside the range the \
                 relations matrix holds"
            ));
        }
        let rune_race = rune_race_of(doc, race);
        let worker_body = doc
            .row_exists(RACE_BODY_EXTENSION, key)
            .then(|| {
                let plain = u16_at(doc, RACE_BODY_EXTENSION, key, "BodyPlain");
                let employed = u16_at(doc, RACE_BODY_EXTENSION, key, "BodyEmployed");
                (plain != 0).then_some((plain, if employed == 0 { plain } else { employed }))
            })
            .flatten();
        let headquarters = headquarters_of(doc, race);
        let monument_kind = monument_of(doc, race);
        let monument = monument_kind.and_then(|kind| {
            doc.row_exists(OBJECTS, i64::from(kind)).then(|| Monument {
                kind,
                name: nonempty(doc.display_name(OBJECTS, i64::from(kind)), || {
                    format!("object {kind}")
                }),
                outline_rows: doc.child_rows(OBJECT_OUTLINES, i64::from(kind)).len(),
            })
        });

        let building_ids: Vec<u16> = doc
            .keys(BUILDINGS)
            .into_iter()
            .filter(|id| u8_at(doc, BUILDINGS, *id, "RaceID") == race)
            .filter_map(|id| u16::try_from(id).ok())
            .collect();
        let building_set: BTreeSet<u16> = building_ids.iter().copied().collect();

        let roster_units: BTreeSet<u16> = doc
            .keys(ITEMS)
            .into_iter()
            .filter(|id| matches!(u8_at(doc, ITEMS, *id, "ItemType1"), 6 | 8))
            .filter(|id| rune_race != 0 && u8_at(doc, ITEMS, *id, "ItemType2") == rune_race)
            .map(|id| u16_at(doc, ITEMS, id, "UnitID"))
            .filter(|id| *id != 0 && doc.row_exists(UNITS, i64::from(*id)))
            .collect();
        let unit_ids: Vec<u16> = doc
            .keys(UNITS)
            .into_iter()
            .filter(|id| {
                let creature = u16_at(doc, UNITS, *id, "CreoID");
                roster_units.contains(&u16::try_from(*id).unwrap_or(0))
                    || (creature != 0 && u8_at(doc, CREATURES, i64::from(creature), "Race") == race)
            })
            .filter_map(|id| u16::try_from(id).ok())
            .collect();

        let upgrades_by_building: BTreeMap<u16, Vec<u16>> = {
            let mut out: BTreeMap<u16, Vec<u16>> = BTreeMap::new();
            for id in doc.keys(UPGRADES) {
                let building = u16_at(doc, UPGRADES, id, "BuildingID");
                if let Ok(upgrade) = u16::try_from(id) {
                    out.entry(building).or_default().push(upgrade);
                }
            }
            out
        };
        let units_by_building: BTreeMap<u16, Vec<u16>> = {
            let mut out: BTreeMap<u16, Vec<u16>> = BTreeMap::new();
            for unit in &unit_ids {
                for row in doc.child_rows(UNIT_BUILDINGS, i64::from(*unit)) {
                    let building = field_u16(&row, "BuildingID");
                    if building != 0 {
                        out.entry(building).or_default().push(*unit);
                    }
                }
            }
            out
        };
        let buildings: Vec<Building> = building_ids
            .iter()
            .map(|id| Building {
                id: *id,
                name: nonempty(doc.display_name(BUILDINGS, i64::from(*id)), || {
                    format!("building {id}")
                }),
                requires: u16_at(doc, BUILDINGS, i64::from(*id), "DependentBuildingID"),
                costs: costs(doc, BUILDING_COSTS, i64::from(*id), "GoodID", "Amount"),
                upgrades: upgrades_by_building.get(id).cloned().unwrap_or_default(),
                units: units_by_building.get(id).cloned().unwrap_or_default(),
                outline_rows: doc.child_rows(BUILDING_OUTLINES, i64::from(*id)).len(),
            })
            .collect();

        let units: Vec<Unit> = unit_ids
            .iter()
            .map(|id| Unit {
                id: *id,
                name: nonempty(doc.display_name(UNITS, i64::from(*id)), || {
                    format!("unit {id}")
                }),
                creature: u16_at(doc, UNITS, i64::from(*id), "CreoID"),
                costs: costs(doc, UNIT_COSTS, i64::from(*id), "Good", "Count"),
                requires: doc
                    .child_rows(UNIT_BUILDINGS, i64::from(*id))
                    .iter()
                    .map(|row| field_u16(row, "BuildingID"))
                    .filter(|id| *id != 0)
                    .collect(),
                equipment_rows: doc.child_rows(UNIT_EQUIPMENT, i64::from(*id)).len(),
                spell_rows: doc.child_rows(UNIT_SPELLS, i64::from(*id)).len(),
                loot_rows: doc.child_rows(UNIT_LOOT, i64::from(*id)).len(),
                roster: roster_units.contains(id),
            })
            .collect();

        let worker_runes = doc
            .keys(ITEMS)
            .into_iter()
            .filter(|id| u8_at(doc, ITEMS, *id, "ItemType1") == 2)
            .filter(|id| {
                let creature = u16_at(doc, ITEMS, *id, "CreoID");
                (rune_race != 0 && u8_at(doc, ITEMS, *id, "ItemType2") == rune_race)
                    || (creature != 0 && u8_at(doc, CREATURES, i64::from(creature), "Race") == race)
            })
            .filter_map(|id| u16::try_from(id).ok())
            .map(|id| {
                let creature = u16_at(doc, ITEMS, i64::from(id), "CreoID");
                WorkerRune {
                    item: id,
                    name: nonempty(doc.display_name(ITEMS, i64::from(id)), || {
                        format!("rune {id}")
                    }),
                    creature,
                    level: u8_at(doc, CREATURES, i64::from(creature), "Level"),
                    icon: icon_of(doc, id),
                }
            })
            .collect();

        let plans = doc
            .keys(ITEMS)
            .into_iter()
            .filter(|id| matches!(u8_at(doc, ITEMS, *id, "ItemType1"), 6..=9))
            .filter_map(|id| {
                let kind = u8_at(doc, ITEMS, id, "ItemType1");
                let building = u16_at(doc, ITEMS, id, "BuildingID");
                let unit = u16_at(doc, ITEMS, id, "UnitID");
                let belongs = match kind {
                    7 | 9 => {
                        rune_race != 0
                            && building_set.contains(&building)
                            && u8_at(doc, ITEMS, id, "ItemType2") == rune_race
                    }
                    6 | 8 => roster_units.contains(&unit),
                    _ => false,
                };
                let item = u16::try_from(id).ok()?;
                belongs.then(|| Plan {
                    item,
                    kind,
                    race: u8_at(doc, ITEMS, id, "ItemType2"),
                    building: (building != 0).then_some(building),
                    unit: (unit != 0).then_some(unit),
                    icon: icon_of(doc, item),
                })
            })
            .collect();

        let relations = factions::relations(doc, faction);
        let incoming_relations = incoming_relations(doc, faction);
        let resources = resource_uses(doc, &buildings, &units);
        let start = StartKit {
            buildings: headquarters
                .map(|(small, medium, large)| {
                    [small, medium, large]
                        .into_iter()
                        .filter(|id| *id != 0)
                        .collect()
                })
                .unwrap_or_default(),
            monument: monument_kind,
        };

        Ok(Self {
            race,
            faction,
            name,
            name_text,
            source_race: None,
            ai: None,
            ai_error: None,
            rune_race,
            worker_body,
            headquarters,
            monument,
            buildings,
            units,
            worker_runes,
            plans,
            relations,
            incoming_relations,
            resources,
            start,
        })
    }

    /// The units the monument offers: the race's unit-plan rows, in item-id order.
    pub fn roster_units(&self) -> Vec<&Unit> {
        self.units.iter().filter(|unit| unit.roster).collect()
    }

    /// Whether every relation source has a cell to and from this faction.
    pub fn has_complete_relations(&self, doc: &TableDoc) -> bool {
        let sources: BTreeSet<u8> = factions::relation_sources(doc).into_iter().collect();
        !sources.is_empty()
            && sources.iter().all(|source| {
                self.relations.iter().any(|row| row.target == *source)
                    && self
                        .incoming_relations
                        .iter()
                        .any(|row| row.target == *source)
            })
    }
}

fn nonempty(value: String, fallback: impl FnOnce() -> String) -> String {
    if value.trim().is_empty() {
        fallback()
    } else {
        value
    }
}

fn u8_at(doc: &TableDoc, chunk: u16, key: i64, field: &str) -> u8 {
    doc.value_of(chunk, key, field)
        .and_then(|v| v.as_i64())
        .and_then(|n| u8::try_from(n).ok())
        .unwrap_or(0)
}

fn u16_at(doc: &TableDoc, chunk: u16, key: i64, field: &str) -> u16 {
    doc.value_of(chunk, key, field)
        .and_then(|v| v.as_i64())
        .and_then(|n| u16::try_from(n).ok())
        .unwrap_or(0)
}

fn field_u16(row: &crate::dbedit::model::ChildRowView, field: &str) -> u16 {
    row.fields
        .iter()
        .find(|f| f.name == field)
        .and_then(|f| f.value.as_i64())
        .and_then(|n| u16::try_from(n).ok())
        .unwrap_or(0)
}

fn costs(
    doc: &TableDoc,
    chunk: u16,
    key: i64,
    good_field: &str,
    amount_field: &str,
) -> Vec<buildtree::Cost> {
    doc.child_rows(chunk, key)
        .iter()
        .map(|row| buildtree::Cost {
            good: row
                .fields
                .iter()
                .find(|f| f.name == good_field)
                .and_then(|f| f.value.as_i64())
                .and_then(|n| u8::try_from(n).ok())
                .unwrap_or(0),
            amount: row
                .fields
                .iter()
                .find(|f| f.name == amount_field)
                .and_then(|f| f.value.as_i64())
                .and_then(|n| u16::try_from(n).ok())
                .unwrap_or(0),
        })
        .filter(|cost| cost.good != 0 || cost.amount != 0)
        .collect()
}

fn icon_of(doc: &TableDoc, item: u16) -> Option<String> {
    doc.value_of(ITEM_UI, i64::from(item), "MeshName")
        .and_then(|v| v.as_str().map(str::to_string))
        .map(|mesh| mesh.trim().to_string())
        .filter(|mesh| !mesh.is_empty())
}

fn headquarters_of(doc: &TableDoc, race: u8) -> Option<(u8, u8, u8)> {
    let key = i64::from(race);
    if doc.row_exists(RACE_EXTENSION, key) {
        let hq = (
            u8_at(doc, RACE_EXTENSION, key, "HeadSmall"),
            u8_at(doc, RACE_EXTENSION, key, "HeadMedium"),
            u8_at(doc, RACE_EXTENSION, key, "HeadLarge"),
        );
        if hq != (0, 0, 0) {
            return Some(hq);
        }
    }
    sf_game::rts::catalog::DEFAULT_RACE_DEFS
        .iter()
        .find(|def| def.race == race)
        .map(|def| def.headquarters)
}

fn monument_of(doc: &TableDoc, race: u8) -> Option<u16> {
    let key = i64::from(race);
    if doc.row_exists(RACE_EXTENSION, key) {
        let kind = u16_at(doc, RACE_EXTENSION, key, "MonumentObject");
        if kind != 0 {
            return Some(kind);
        }
    }
    sf_game::rts::catalog::DEFAULT_RACE_DEFS
        .iter()
        .find(|def| def.race == race)
        .map(|def| def.monument)
}

/// The item-table race number of a race: 2037 first, then the shipped mapping, then the same
/// creature vote `RtsCatalog::worker_runes` uses for a mod race.
fn rune_race_of(doc: &TableDoc, race: u8) -> u8 {
    let key = i64::from(race);
    if doc.row_exists(RACE_EXTENSION, key) {
        let rune = u8_at(doc, RACE_EXTENSION, key, "RuneRace");
        if rune != 0 {
            return rune;
        }
    }
    if let Some(rune) = factions::rune_race(race) {
        return rune;
    }
    let mut votes: BTreeMap<(u8, u8), usize> = BTreeMap::new();
    for item in doc.keys(ITEMS) {
        if u8_at(doc, ITEMS, item, "ItemType1") != 2 {
            continue;
        }
        let creature = u16_at(doc, ITEMS, item, "CreoID");
        let creature_race = u8_at(doc, CREATURES, i64::from(creature), "Race");
        if creature_race != 0 {
            *votes
                .entry((u8_at(doc, ITEMS, item, "ItemType2"), creature_race))
                .or_default() += 1;
        }
    }
    votes
        .into_iter()
        .filter(|((kind, _), _)| *kind != 0)
        .filter(|((_, creature_race), _)| *creature_race == race)
        .max_by_key(|((kind, _), count)| (*count, std::cmp::Reverse(*kind)))
        .map(|((kind, _), _)| kind)
        .unwrap_or(0)
}

fn incoming_relations(doc: &TableDoc, faction: u16) -> Vec<Relation> {
    let mut out = Vec::new();
    for source in factions::relation_sources(doc) {
        for row in doc.child_rows(RELATIONS, i64::from(source)) {
            let target = row
                .fields
                .iter()
                .find(|f| f.name == "FactionTarget")
                .and_then(|f| f.value.as_i64())
                .and_then(|n| u8::try_from(n).ok());
            if target != Some(u8::try_from(faction).unwrap_or(0)) {
                continue;
            }
            let value = row
                .fields
                .iter()
                .find(|f| f.name == "AggressionValue")
                .and_then(|f| f.value.as_i64())
                .and_then(|n| i8::try_from(n).ok())
                .unwrap_or(0);
            out.push(Relation {
                target: source,
                value,
            });
        }
    }
    out
}

fn resource_uses(doc: &TableDoc, buildings: &[Building], units: &[Unit]) -> Vec<ResourceUse> {
    let mut amounts: BTreeMap<u8, (u32, u32)> = BTreeMap::new();
    for building in buildings {
        for cost in &building.costs {
            let entry = amounts.entry(cost.good).or_default();
            entry.0 = entry.0.saturating_add(u32::from(cost.amount));
        }
    }
    for unit in units.iter().filter(|unit| unit.roster) {
        for cost in &unit.costs {
            let entry = amounts.entry(cost.good).or_default();
            entry.1 = entry.1.saturating_add(u32::from(cost.amount));
        }
    }
    amounts
        .into_iter()
        .filter(|(good, _)| *good != 0)
        .map(|(good, (building_amount, unit_amount))| ResourceUse {
            good,
            name: nonempty(doc.display_name(GOODS, i64::from(good)), || {
                format!("good {good}")
            }),
            building_amount,
            unit_amount,
        })
        .collect()
}
