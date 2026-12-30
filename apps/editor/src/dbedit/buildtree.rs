// SPDX-License-Identifier: GPL-3.0-or-later
//! The build trees: which building a race may raise, what it needs first, what it costs and what
//! it produces (`docs/EDITOR-PLAN.md` §4.5, M-E5).
//!
//! # The tables (RTS-01-02/05/11/37, `crates/sf-game/src/rts/catalog.rs`)
//!
//! | chunk | table | what the tree reads |
//! |---|---|---|
//! | 2029 `buildings` | one row per building type | `RaceID`, `DependentBuildingID`, `LifePoints`, `MaxWorkers`, `WorkerPlaces` |
//! | 2031 `building_requirements` | a row set per building | `(GoodID, Amount)`: what raising it takes |
//! | 2001 `army_unit_building_requirements` | a row set per army unit | `(UnitID, BuildingID)`: the buildings a unit needs |
//! | 2028 `army_unit_resource` | a row set per army unit | `(Good, Count)`: what fielding it takes |
//! | 2036 `upgrades` | one row per research | `BuildingID`, the seven resource columns, `ProductionTime` |
//! | 2005 `creature_parameters` | one row per creature | `CastTime`: the spawn time a unit's production takes |
//!
//! A building's own build time is not a column: it is **twice the sum of its costs**, in ticks
//! (`BuildingDef::build_work`, the engine's 0x006D6A80 - T-001's saves hold 80/100/140/200/... for
//! the buildings whose costs sum to 40/50/70/100/...). An army unit's time is its creature's
//! `CastTime` (2005) over 100 (`spawn_ticks`, 0x006BEC60), and an upgrade's is its
//! `ProductionTime` over 100 (`UpgradeDef::ticks`, 0x00726F40).
//!
//! **Prerequisites are one field, not a list.** `2029.DependentBuildingID` names the building a
//! type needs first (0 = none; the engine's `BuildingDef::requires`, "a completed building of this
//! type must stand first"). "Add a prerequisite" is therefore setting that field to a building of
//! the same race, and "remove" is setting it back to 0. Every edit goes through
//! [`super::model::TableDoc`], so it lands in the overlay like any other field.
//!
//! The depth a node sits at (0 = no prerequisite) is computed inside each race; a prerequisite
//! that names a building of another race or no row at all is kept, and reported as a note rather
//! than silently dropped.

use super::model::TableDoc;

/// `buildings`: one row per building type, keyed by `BuildingID`.
pub const BUILDINGS: u16 = 2029;
/// `building_requirements`: the costs of a building, a row set keyed by `BuildingID`.
pub const BUILDING_COSTS: u16 = 2031;
/// `army_unit_building_requirements`: the buildings an army unit needs, a row set keyed by `UnitID`.
pub const ARMY_UNIT_BUILDINGS: u16 = 2001;
/// `army_unit_resource`: what fielding an army unit takes, a row set keyed by `UnitID`.
pub const ARMY_UNIT_COSTS: u16 = 2028;
/// `upgrades`: the research a building sells, keyed by `UpgradeID`.
pub const UPGRADES: u16 = 2036;
/// `creature_parameters`: the creature behind a unit (`CastTime`, `Race`).
pub const CREATURES: u16 = 2005;
/// `units`: the army unit rows.
pub const UNITS: u16 = 2024;
/// `racevalues`: the races a building belongs to.
pub const RACES: u16 = 2022;
/// `goods`: the resources a cost names.
pub const GOODS: u16 = 2044;

/// One resource amount, as the tree shows it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cost {
    /// The `goods` row (1 wood, 2 stone, 3 iron, … RTS-01-01).
    pub good: u8,
    pub amount: u16,
}

/// What a building can produce or research.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ProductKind {
    /// An army unit the building is one of whose requirements (`2001`).
    ArmyUnit,
    /// A research row bought at the building (`2036`).
    Upgrade,
}

/// One thing a building produces, with its own cost and time.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Product {
    pub kind: ProductKind,
    /// The `units` row (2024) or the `upgrades` row (2036).
    pub id: u16,
    pub name: String,
    /// Its costs: the unit's `2028` rows, or the upgrade's seven resource columns.
    pub costs: Vec<Cost>,
    /// The production time in ticks: `CastTime / 100` for a unit, `ProductionTime / 100` for an
    /// upgrade.
    pub ticks: u16,
}

/// One building type in a race's tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildNode {
    pub building: u16,
    pub name: String,
    pub race: u8,
    /// `DependentBuildingID`: 0 when it needs nothing.
    pub requires: u16,
    /// The prerequisite's display name (empty when `requires` is 0 or names no row).
    pub requires_name: String,
    pub costs: Vec<Cost>,
    /// The construction work in ticks: twice the cost sum (`BuildingDef::build_work`).
    pub work: u16,
    pub life: u16,
    pub max_workers: u8,
    pub worker_places: u8,
    pub products: Vec<Product>,
    /// How many prerequisites deep it sits (0 = a root). A cycle keeps the depth it was found at
    /// and is flagged.
    pub depth: usize,
    /// The prerequisite chain loops (a data error; the tree still shows the row).
    pub cycle: bool,
}

/// One race's tree.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RaceTree {
    pub race: u8,
    pub name: String,
    /// Root first, then by depth, then by building id.
    pub nodes: Vec<BuildNode>,
}

/// What the tree could not place, for the panel to show under it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BuildTrees {
    pub races: Vec<RaceTree>,
    /// One line per prerequisite a tree could not place (a dangling id, another race's row).
    pub notes: Vec<String>,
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

/// The rows of a keyed child table, as `(good, amount)` pairs in table order.
fn cost_rows(doc: &TableDoc, chunk: u16, key: i64, good: &str, amount: &str) -> Vec<Cost> {
    doc.child_rows(chunk, key)
        .iter()
        .map(|row| {
            let field = |name: &str| {
                row.fields
                    .iter()
                    .find(|f| f.name == name)
                    .and_then(|f| f.value.as_i64())
                    .unwrap_or(0)
            };
            Cost {
                good: u8::try_from(field(good)).unwrap_or(0),
                amount: u16::try_from(field(amount)).unwrap_or(0),
            }
        })
        .collect()
}

/// A building's cost sum doubled, as the engine's construction work (0x006D6A80).
pub fn build_work(costs: &[Cost]) -> u16 {
    let total: u32 = costs.iter().map(|c| u32::from(c.amount)).sum();
    (total * 2).min(u32::from(u16::MAX)) as u16
}

/// The race names of the game data (2022), one per race row, in id order.
pub fn races(doc: &TableDoc) -> Vec<(u8, String)> {
    doc.keys(RACES)
        .into_iter()
        .filter_map(|key| {
            let race = u8::try_from(key).ok()?;
            let mut name = doc.display_name(RACES, key);
            if name.is_empty() {
                name = format!("race {race}");
            }
            Some((race, name))
        })
        .collect()
}

/// One army unit as a building's product: its `2028` costs and its creature's `2005`
/// `CastTime` over 100 ticks.
pub(crate) fn product_of_unit(doc: &TableDoc, unit: u16) -> Product {
    let mut costs = cost_rows(doc, ARMY_UNIT_COSTS, i64::from(unit), "Good", "Count");
    costs.retain(|c| c.good != 0 || c.amount != 0);
    let creo = u16_at(doc, UNITS, i64::from(unit), "CreoID");
    let cast_ms = if doc.chunks().contains(&CREATURES) {
        u16_at(doc, CREATURES, i64::from(creo), "CastTime")
    } else {
        0
    };
    Product {
        kind: ProductKind::ArmyUnit,
        id: unit,
        name: doc.display_name(UNITS, i64::from(unit)),
        costs,
        ticks: cast_ms / 100,
    }
}

/// The seven `2036` cost columns in record order and the good each is spent as (0x00726F40:
/// the row's word at +8 is paid as good 1, +10 as 2, +12 as 7, +14 as 19, +16 as 18, +18 as 4,
/// +20 as 5 - RTS-01-47; the good ids are the 2044 table's).
pub const UPGRADE_COST_COLUMNS: [(&str, u8); 7] = [
    ("ResWood", 1),
    ("ResStone", 2),
    ("ResIron", 7),
    ("ResLenya", 19),
    ("ResAria", 18),
    ("ResMithril", 4),
    ("ResFood", 5),
];

/// One research row as a building's product: its seven `2036` resource columns (RTS-01-47) and
/// its `ProductionTime` over 100 ticks.
pub(crate) fn product_of_upgrade(doc: &TableDoc, upgrade: u16) -> Product {
    let id = i64::from(upgrade);
    let costs = UPGRADE_COST_COLUMNS
        .iter()
        .filter_map(|(field, good)| {
            let amount = u16_at(doc, UPGRADES, id, field);
            (amount != 0).then_some(Cost {
                good: *good,
                amount,
            })
        })
        .collect();
    let time_ms = doc
        .value_of(UPGRADES, id, "ProductionTime")
        .and_then(|v| v.as_u64())
        .unwrap_or(0);
    Product {
        kind: ProductKind::Upgrade,
        id: upgrade,
        name: doc.display_name(UPGRADES, id),
        costs,
        ticks: u16::try_from(time_ms / 100).unwrap_or(u16::MAX),
    }
}

/// Read every race's build tree from the document (its edits included).
pub fn load(doc: &TableDoc) -> BuildTrees {
    let mut notes = Vec::new();
    // The army units by the buildings they need (2001), and what each costs (2028).
    let mut units_of: std::collections::BTreeMap<u16, Vec<u16>> = Default::default();
    if doc.chunks().contains(&ARMY_UNIT_BUILDINGS) {
        for unit in doc.keys(ARMY_UNIT_BUILDINGS) {
            for row in doc.child_rows(ARMY_UNIT_BUILDINGS, unit) {
                let building = row
                    .fields
                    .iter()
                    .find(|f| f.name == "BuildingID")
                    .and_then(|f| f.value.as_i64())
                    .and_then(|n| u16::try_from(n).ok())
                    .unwrap_or(0);
                if building != 0 {
                    units_of
                        .entry(building)
                        .or_default()
                        .push(u16::try_from(unit).unwrap_or(0));
                }
            }
        }
    }
    // The upgrades by the building that sells them (2036).
    let mut upgrades_of: std::collections::BTreeMap<u16, Vec<u16>> = Default::default();
    if doc.chunks().contains(&UPGRADES) {
        for key in doc.keys(UPGRADES) {
            let building = u16_at(doc, UPGRADES, key, "BuildingID");
            if building != 0 {
                upgrades_of
                    .entry(building)
                    .or_default()
                    .push(u16::try_from(key).unwrap_or(0));
            }
        }
    }

    let mut trees: Vec<RaceTree> = Vec::new();
    // The races the trees show: every 2022 row, plus every `RaceID` a building names that has no
    // row (a dangling race is still a tree; `factions::validate` reports it by name).
    let mut race_ids: Vec<u8> = doc
        .keys(RACES)
        .into_iter()
        .filter_map(|key| u8::try_from(key).ok())
        .collect();
    for key in doc.keys(BUILDINGS) {
        let race = u8_at(doc, BUILDINGS, key, "RaceID");
        if !race_ids.contains(&race) {
            race_ids.push(race);
        }
    }
    race_ids.sort_unstable();
    for race in race_ids {
        let race_key = i64::from(race);
        let race_name = {
            let name = doc.display_name(RACES, race_key);
            if name.is_empty() {
                format!("race {race}")
            } else {
                name
            }
        };
        let keys: Vec<i64> = doc
            .keys(BUILDINGS)
            .into_iter()
            .filter(|key| u8_at(doc, BUILDINGS, *key, "RaceID") == race)
            .collect();
        let mut nodes: Vec<BuildNode> = Vec::with_capacity(keys.len());
        for key in &keys {
            let building = u16::try_from(*key).unwrap_or(0);
            let requires = u16_at(doc, BUILDINGS, *key, "DependentBuildingID");
            let costs = cost_rows(doc, BUILDING_COSTS, *key, "GoodID", "Amount");
            let mut produced = Vec::new();
            for unit in units_of.get(&building).into_iter().flatten() {
                produced.push(product_of_unit(doc, *unit));
            }
            for upgrade in upgrades_of.get(&building).into_iter().flatten() {
                produced.push(product_of_upgrade(doc, *upgrade));
            }
            nodes.push(BuildNode {
                building,
                name: {
                    let name = doc.display_name(BUILDINGS, *key);
                    if name.is_empty() {
                        format!("building {building}")
                    } else {
                        name
                    }
                },
                race,
                requires,
                requires_name: if requires == 0 {
                    String::new()
                } else {
                    doc.display_name(BUILDINGS, i64::from(requires))
                },
                work: build_work(&costs),
                costs,
                life: u16_at(doc, BUILDINGS, *key, "LifePoints"),
                max_workers: u8_at(doc, BUILDINGS, *key, "MaxWorkers"),
                worker_places: u8_at(doc, BUILDINGS, *key, "WorkerPlaces"),
                products: produced,
                depth: 0,
                cycle: false,
            });
        }
        place_depths(&mut nodes, race, &mut notes);
        trees.push(RaceTree {
            race,
            name: race_name,
            nodes,
        });
    }
    BuildTrees {
        races: trees,
        notes,
    }
}

/// Set every node's depth by walking its prerequisite chain inside its race, and sort the nodes
/// root-first. A prerequisite that names no row of the same race is a note; a chain that loops
/// leaves the last node on the loop flagged and at the deepest level found.
///
/// Shared with the faction tech graph (`crate::faction::tech`): the graph and the checklist's
/// reachability rule read one analysis.
pub(crate) fn place_depths(nodes: &mut [BuildNode], race: u8, notes: &mut Vec<String>) {
    let by_id: std::collections::BTreeMap<u16, usize> = nodes
        .iter()
        .enumerate()
        .map(|(i, n)| (n.building, i))
        .collect();
    let mut depths = vec![0usize; nodes.len()];
    let mut known = vec![false; nodes.len()];
    for start in 0..nodes.len() {
        if known.get(start).copied().unwrap_or(true) {
            continue;
        }
        let mut chain = vec![start];
        let mut at = start;
        let mut cycle = false;
        while let Some(node) = nodes.get(at) {
            if node.requires == 0 {
                break;
            }
            let Some(&next) = by_id.get(&node.requires) else {
                let note = format!(
                    "{} #{race}: building {} needs {}, which is not a row of this race",
                    node.name, node.building, node.requires
                );
                if !notes.contains(&note) {
                    notes.push(note);
                }
                break;
            };
            if chain.contains(&next) {
                cycle = true;
                break;
            }
            chain.push(next);
            at = next;
        }
        // The chain is root-first when reversed; the root keeps the depth it already has (a
        // longer chain may have visited it), and every member is one deeper than its prerequisite.
        let root_first: Vec<usize> = chain.iter().rev().copied().collect();
        let base = root_first
            .first()
            .filter(|index| known.get(**index).copied().unwrap_or(false))
            .and_then(|index| depths.get(*index).copied())
            .unwrap_or(0);
        for (offset, index) in root_first.iter().enumerate() {
            if known.get(*index).copied().unwrap_or(true) {
                continue;
            }
            if let Some(slot) = depths.get_mut(*index) {
                *slot = base + offset;
            }
            if let Some(flag) = known.get_mut(*index) {
                *flag = true;
            }
        }
        if cycle {
            if let Some(node) = nodes.get_mut(start) {
                node.cycle = true;
            }
        }
    }
    for (i, node) in nodes.iter_mut().enumerate() {
        node.depth = depths.get(i).copied().unwrap_or(0);
    }
    nodes.sort_by_key(|n| (n.depth, n.building));
}

/// The buildings of `race`, in tree order, for a prerequisite picker.
pub fn choices(doc: &TableDoc, race: u8) -> Vec<(u16, String)> {
    doc.keys(BUILDINGS)
        .into_iter()
        .filter(|key| u8_at(doc, BUILDINGS, *key, "RaceID") == race)
        .filter_map(|key| {
            let id = u16::try_from(key).ok()?;
            let name = doc.display_name(BUILDINGS, key);
            Some((
                id,
                if name.is_empty() {
                    format!("building {id}")
                } else {
                    name
                },
            ))
        })
        .collect()
}

/// Set (or clear, with 0) a building's prerequisite through the document. A prerequisite must be
/// a building row of the same race: the engine checks it against the player's completed buildings.
pub fn set_requires(doc: &mut TableDoc, building: u16, requires: u16) -> Result<(), String> {
    let key = i64::from(building);
    if !doc.row_exists(BUILDINGS, key) {
        return Err(format!("there is no building {building}"));
    }
    if requires != 0 {
        let rkey = i64::from(requires);
        if !doc.row_exists(BUILDINGS, rkey) {
            return Err(format!("there is no building {requires} to require"));
        }
        if u8_at(doc, BUILDINGS, rkey, "RaceID") != u8_at(doc, BUILDINGS, key, "RaceID") {
            return Err(format!(
                "building {requires} belongs to another race: a prerequisite must be a building \
                 of the same race"
            ));
        }
        if requires == building {
            return Err("a building cannot require itself".to_string());
        }
    }
    doc.set_field(BUILDINGS, key, "DependentBuildingID", requires.into())
        .map_err(|e| e.to_string())
}

/// Change one cost row's amount (2031, a row set keyed by the building).
pub fn set_cost(
    doc: &mut TableDoc,
    building: u16,
    index: usize,
    amount: u16,
) -> Result<(), String> {
    doc.set_child_field(
        BUILDING_COSTS,
        i64::from(building),
        index,
        "Amount",
        amount.into(),
    )
    .map_err(|e| e.to_string())
}

/// Change one cost row's good (2031).
pub fn set_cost_good(
    doc: &mut TableDoc,
    building: u16,
    index: usize,
    good: u8,
) -> Result<(), String> {
    doc.set_child_field(
        BUILDING_COSTS,
        i64::from(building),
        index,
        "GoodID",
        good.into(),
    )
    .map_err(|e| e.to_string())
}

/// Append a cost row (2031) to a building.
pub fn add_cost(doc: &mut TableDoc, building: u16, good: u8, amount: u16) -> Result<(), String> {
    let key = i64::from(building);
    doc.add_child_row(BUILDING_COSTS, key)
        .map_err(|e| e.to_string())?;
    let index = doc.child_rows(BUILDING_COSTS, key).len().saturating_sub(1);
    set_cost_good(doc, building, index, good)?;
    set_cost(doc, building, index, amount)
}

/// Remove one cost row (2031) of a building.
pub fn remove_cost(doc: &mut TableDoc, building: u16, index: usize) -> Result<(), String> {
    doc.remove_child_row(BUILDING_COSTS, i64::from(building), index)
        .map_err(|e| e.to_string())
}

/// Set a building's hit points (2029 `LifePoints`, the `BuildingDef::life` the engine scales by
/// the builder's level - RTS-01-10).
pub fn set_life(doc: &mut TableDoc, building: u16, life: u16) -> Result<(), String> {
    let key = i64::from(building);
    if !doc.row_exists(BUILDINGS, key) {
        return Err(format!("there is no building {building}"));
    }
    doc.set_field(BUILDINGS, key, "LifePoints", life.into())
        .map_err(|e| e.to_string())
}

/// A new building row (2029) of `race` at the lowest free byte id, with no prerequisite and no
/// name. Returns the id it took.
pub fn add_building(doc: &mut TableDoc, race: u8) -> Result<u16, String> {
    let key = doc
        .keys(BUILDINGS)
        .into_iter()
        .chain(0..=255i64)
        .find(|k| !doc.row_exists(BUILDINGS, *k) && (1..=255).contains(k))
        .ok_or(
            "no free building id in 1..=255 (a building id is a byte in the engine's \
                readers)",
        )?;
    doc.add_row(BUILDINGS, key).map_err(|e| e.to_string())?;
    doc.set_field(BUILDINGS, key, "RaceID", i64::from(race).into())
        .map_err(|e| e.to_string())?;
    doc.set_field(BUILDINGS, key, "DependentBuildingID", 0u16.into())
        .map_err(|e| e.to_string())?;
    Ok(u16::try_from(key).unwrap_or(0))
}

/// Make `unit` producible at `building`: a 2001 row (UnitID, Count, BuildingID).
pub fn add_unit_product(doc: &mut TableDoc, unit: u16, building: u16) -> Result<(), String> {
    let key = i64::from(unit);
    if !doc.row_exists(UNITS, key) {
        return Err(format!("there is no unit {unit}"));
    }
    doc.add_child_row(ARMY_UNIT_BUILDINGS, key)
        .map_err(|e| e.to_string())?;
    let index = doc
        .child_rows(ARMY_UNIT_BUILDINGS, key)
        .len()
        .saturating_sub(1);
    doc.set_child_field(
        ARMY_UNIT_BUILDINGS,
        key,
        index,
        "BuildingID",
        i64::from(building).into(),
    )
    .map_err(|e| e.to_string())?;
    doc.set_child_field(ARMY_UNIT_BUILDINGS, key, index, "Count", 1u8.into())
        .map_err(|e| e.to_string())
}

/// Take `unit`'s production away from `building`: its 2001 row that names the building goes.
pub fn remove_unit_product(doc: &mut TableDoc, unit: u16, building: u16) -> Result<(), String> {
    let key = i64::from(unit);
    let index = doc
        .child_rows(ARMY_UNIT_BUILDINGS, key)
        .iter()
        .position(|row| {
            row.fields
                .iter()
                .find(|f| f.name == "BuildingID")
                .and_then(|f| f.value.as_i64())
                == Some(i64::from(building))
        })
        .ok_or_else(|| format!("unit {unit} does not name building {building}"))?;
    doc.remove_child_row(ARMY_UNIT_BUILDINGS, key, index)
        .map_err(|e| e.to_string())
}

#[cfg(test)]
pub(super) mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::super::model::testutil::*;
    use super::super::{model::TableDoc, overlay};
    use super::*;
    use serde_json::json;
    use sf_data::Database;
    use std::path::Path;

    /// A building row: BuildingID u16 @0, RaceID u8 @2, WorkerPlaces @3, MaxWorkers @4,
    /// LifePoints u16 @5, StringID u16 @7, DependentBuildingID u16 @... (23-byte record).
    fn building(id: u16, race: u8, life: u16, requires: u16) -> Vec<u8> {
        let mut r = vec![0u8; 23];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2] = race;
        r[3] = 2;
        r[4] = 4;
        r[5..7].copy_from_slice(&life.to_le_bytes());
        // CenterOfRotationX/Y are i16 at 9..13; DependentBuildingID is at 16 (fields.rs).
        r[16..18].copy_from_slice(&requires.to_le_bytes());
        r
    }

    /// A cost row: BuildingID u16 @0, GoodID u8 @2, Amount u16 @3.
    fn cost(building: u16, good: u8, amount: u16) -> Vec<u8> {
        let mut r = vec![0u8; 5];
        r[0..2].copy_from_slice(&building.to_le_bytes());
        r[2] = good;
        r[3..5].copy_from_slice(&amount.to_le_bytes());
        r
    }

    /// An army unit: UnitID u16 @0, StringID @2, CreoID @4 (64-byte record).
    fn unit(id: u16, creo: u16) -> Vec<u8> {
        let mut r = vec![0u8; 64];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[4..6].copy_from_slice(&creo.to_le_bytes());
        r
    }

    /// A 2001 row: UnitID u16 @0, Count u8 @2, BuildingID u16 @3.
    fn needs(unit: u16, index: u8, building: u16) -> Vec<u8> {
        let mut r = vec![0u8; 5];
        r[0..2].copy_from_slice(&unit.to_le_bytes());
        r[2] = index;
        r[3..5].copy_from_slice(&building.to_le_bytes());
        r
    }

    /// A 2036 upgrade: UpgradeID @0, BuildingID @2, StringID @4, seven u16 resources at 8..22,
    /// ProductionTime u32 at 86 (90-byte record).
    fn upgrade(id: u16, building: u16, time_ms: u32) -> Vec<u8> {
        let mut r = vec![0u8; 90];
        r[0..2].copy_from_slice(&id.to_le_bytes());
        r[2..4].copy_from_slice(&building.to_le_bytes());
        r[8..10].copy_from_slice(&30u16.to_le_bytes()); // ResWood
        r[86..90].copy_from_slice(&time_ms.to_le_bytes());
        r
    }

    pub(in crate::dbedit) fn tree_doc() -> TableDoc {
        let db = Database::parse(&cff(&[
            (
                2029,
                4,
                [
                    building(1, 1, 800, 0),
                    building(2, 1, 600, 1),
                    building(3, 1, 400, 2),
                    building(4, 2, 500, 0),
                ]
                .concat(),
            ),
            (2031, 2, [cost(1, 1, 100), cost(2, 2, 50)].concat()),
            (2001, 1, needs(9, 0, 1)),
            (2028, 1, {
                let mut r = vec![0u8; 4];
                r[0..2].copy_from_slice(&9u16.to_le_bytes());
                r[2] = 1;
                r[3] = 4;
                r
            }),
            (2024, 1, unit(9, 137)),
            (2036, 1, upgrade(3, 2, 4000)),
        ]))
        .expect("fixture parses");
        TableDoc::new(db)
    }

    #[test]
    fn the_tree_follows_the_prerequisites_and_reads_costs_and_products() {
        let doc = tree_doc();
        let trees = load(&doc);
        let human = trees
            .races
            .iter()
            .find(|t| t.race == 1)
            .expect("race 1 is in the tree");
        let ids: Vec<u16> = human.nodes.iter().map(|n| n.building).collect();
        assert_eq!(ids, vec![1, 2, 3], "root first, then the chain");
        assert_eq!(human.nodes[0].depth, 0);
        assert_eq!(human.nodes[1].depth, 1);
        assert_eq!(human.nodes[2].depth, 2);
        assert_eq!(human.nodes[1].requires, 1);
        assert_eq!(human.nodes[1].work, 100, "2 x the cost sum");
        assert_eq!(
            human.nodes[0].costs,
            vec![Cost {
                good: 1,
                amount: 100
            }]
        );
        assert!(trees.notes.is_empty(), "{:?}", trees.notes);
        // The army unit needs building 1 and costs 4 wood, 30 ticks of spawn time (CastTime
        // absent: 0); the upgrade hangs on building 2, 40 ticks for 30 wood.
        let root = &human.nodes[0];
        assert_eq!(root.products.len(), 1);
        assert_eq!(root.products[0].kind, ProductKind::ArmyUnit);
        assert_eq!(root.products[0].costs, vec![Cost { good: 1, amount: 4 }]);
        let second = &human.nodes[1];
        assert_eq!(second.products[0].kind, ProductKind::Upgrade);
        assert_eq!(second.products[0].ticks, 40);
        // The dwarf root needs nothing.
        let dwarf = trees.races.iter().find(|t| t.race == 2).expect("race 2");
        assert_eq!(dwarf.nodes.len(), 1);
    }

    /// Every `2036` cost column is reported as the good the engine pays it in (RTS-01-47),
    /// not the column's own record position.
    #[test]
    fn a_research_rows_columns_are_the_engine_goods() {
        let mut r = vec![0u8; 90];
        r[0..2].copy_from_slice(&3u16.to_le_bytes()); // UpgradeID
        r[2..4].copy_from_slice(&2u16.to_le_bytes()); // BuildingID
        for (index, amount) in [10u16, 20, 30, 40, 50, 60, 70].iter().enumerate() {
            let at = 8 + index * 2;
            r[at..at + 2].copy_from_slice(&amount.to_le_bytes());
        }
        let db = Database::parse(&cff(&[(2029, 1, building(2, 1, 600, 0)), (2036, 1, r)])).unwrap();
        let doc = TableDoc::new(db);
        let trees = load(&doc);
        let upgrade = trees.races[0].nodes[0]
            .products
            .iter()
            .find(|p| p.kind == ProductKind::Upgrade)
            .expect("building 2 sells the research");
        assert_eq!(
            upgrade.costs,
            vec![
                Cost {
                    good: 1,
                    amount: 10
                },
                Cost {
                    good: 2,
                    amount: 20
                },
                Cost {
                    good: 7,
                    amount: 30
                },
                Cost {
                    good: 19,
                    amount: 40
                },
                Cost {
                    good: 18,
                    amount: 50
                },
                Cost {
                    good: 4,
                    amount: 60
                },
                Cost {
                    good: 5,
                    amount: 70
                },
            ]
        );
    }

    #[test]
    fn a_prerequisite_of_another_race_or_no_row_is_a_note_not_a_drop() {
        let db = Database::parse(&cff(&[(
            2029,
            2,
            [building(1, 1, 800, 0), building(2, 1, 600, 99)].concat(),
        )]))
        .unwrap();
        let mut doc = TableDoc::new(db);
        let trees = load(&doc);
        assert_eq!(trees.races.len(), 1);
        assert_eq!(trees.races[0].nodes.len(), 2, "the dangling row is kept");
        assert_eq!(trees.notes.len(), 1);
        assert!(trees.notes[0].contains("99"), "{:?}", trees.notes);
        // And the edit refuses what the engine would: a self reference and another race's row.
        assert!(set_requires(&mut doc, 2, 2).is_err());
        assert!(set_requires(&mut doc, 2, 1234).is_err());
        assert!(set_requires(&mut doc, 2, 1).is_ok());
    }

    /// A prerequisite edit made in the tree comes back through the overlay byte for byte.
    #[test]
    fn a_prerequisite_edit_round_trips_through_the_overlay() {
        let mut doc = tree_doc();
        set_requires(&mut doc, 3, 0).unwrap();
        add_cost(&mut doc, 3, 2, 7).unwrap();
        set_cost(&mut doc, 3, 0, 12).unwrap();
        let json =
            overlay::overlay_json(doc.doc_edits(), BUILDINGS).expect("the edit is an overlay");
        assert!(json.contains("DependentBuildingID"));

        let mut fresh = tree_doc();
        let edits = overlay::import_overlay(BUILDINGS, json.as_bytes()).unwrap();
        fresh.merge_doc_edits(&edits).unwrap();
        assert_eq!(
            fresh.value_of(BUILDINGS, 3, "DependentBuildingID"),
            Some(json!(0))
        );
        // The costs are a row set and came back as one.
        let costs_json =
            overlay::overlay_json(doc.doc_edits(), BUILDING_COSTS).expect("costs overlay");
        let cost_edits = overlay::import_overlay(BUILDING_COSTS, costs_json.as_bytes()).unwrap();
        fresh.merge_doc_edits(&cost_edits).unwrap();
        let back: Vec<Cost> = cost_rows(&fresh, BUILDING_COSTS, 3, "GoodID", "Amount");
        assert_eq!(
            back,
            vec![Cost {
                good: 2,
                amount: 12
            }]
        );
        // The tree now shows building 3 at the root with its new cost.
        let trees = load(&fresh);
        let nodes = &trees.races[0].nodes;
        let three = nodes.iter().find(|n| n.building == 3).unwrap();
        assert_eq!(three.requires, 0);
        assert_eq!(three.work, 24);
    }

    /// The shipped database: the counts the tree shows, and every prerequisite edge inside a
    /// race. Corpus-skipped; the numbers in the message are what the panel lists.
    #[test]
    fn corpus_the_shipped_build_trees_load() {
        let Ok(install) = std::env::var("SPELLFORCE_INSTALL") else {
            println!("skip: SPELLFORCE_INSTALL is not set");
            return;
        };
        let Ok(doc) = TableDoc::load_install(Path::new(&install)) else {
            println!("skip: no GameData.cff under the install");
            return;
        };
        let trees = load(&doc);
        assert!(!trees.races.is_empty());
        let mut buildings = 0usize;
        let mut products = 0usize;
        let mut deepest = 0usize;
        for tree in &trees.races {
            buildings += tree.nodes.len();
            products += tree.nodes.iter().map(|n| n.products.len()).sum::<usize>();
            deepest = deepest.max(tree.nodes.iter().map(|n| n.depth).max().unwrap_or(0));
            // Inside a race the tree is a chain of depths: a node is never deeper than the
            // number of nodes.
            for node in &tree.nodes {
                assert!(node.depth <= tree.nodes.len(), "{}", node.name);
                if node.requires != 0 {
                    assert!(
                        tree.nodes.iter().any(|n| n.building == node.requires),
                        "{} {} needs {} outside its race",
                        tree.name,
                        node.name,
                        node.requires
                    );
                }
            }
            println!(
                "race {:>3} {:<28} {:>3} building{}, deepest {}",
                tree.race,
                tree.name,
                tree.nodes.len(),
                crate::ui::widgets::plural_suffix(tree.nodes.len()),
                tree.nodes.iter().map(|n| n.depth).max().unwrap_or(0)
            );
            if let Some(first) = tree.nodes.first() {
                println!(
                    "    first building {} {:?} (depth {}), needs {}",
                    first.building, first.name, first.depth, first.requires
                );
            }
        }
        println!(
            "{} race{}, {buildings} building{}, {products} product{}, deepest {deepest}; \
             notes {:?}",
            trees.races.len(),
            crate::ui::widgets::plural_suffix(trees.races.len()),
            crate::ui::widgets::plural_suffix(buildings),
            crate::ui::widgets::plural_suffix(products),
            trees.notes
        );
        assert!(buildings > 150, "the shipped buildings table has 207 rows");
        assert!(
            products > 50,
            "the shipped database's unit and upgrade rows"
        );
        // The player races are 1..=6 (RTS-01-02); every one has buildings.
        for race in 1..=6u8 {
            let tree = trees.races.iter().find(|t| t.race == race);
            assert!(tree.is_some(), "no tree for race {race}");
            assert!(
                !tree.unwrap().nodes.is_empty(),
                "race {race} has no building"
            );
        }
    }
}
