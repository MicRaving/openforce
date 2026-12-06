// SPDX-License-Identifier: GPL-3.0-or-later
//! The RTS goods and the database rows the economy runs on (`SF2-RTS-GOODS`, `SF2-RTS-FIELDS`).
//!
//! A player's goods are a map from a goods kind to an amount (`src: 0x0066F0C0 [decomp]`); the
//! world keeps them in its [`crate::Inventory`], the same store the script commands write, so a
//! script's `PlayerResourceGive` and a worker's delivery meet in one stock. This module holds the
//! kinds, the cost arithmetic and [`RtsTables`]: the 9006 / 9008 / 9015 rows the economy needs,
//! read once from the layer stack into plain structs (the economy then runs without the stack).

use std::collections::BTreeMap;

use sf2_data::layers::LayerStack;
use sf2_data::tables::{BuildingRts, RtsUnit};
use sf2_data::{Record, Value};

/// Goods kind 1: stone (`ResStone`, `src: 0x0060FD40 [decomp]`).
pub const STONE: u8 = 1;
/// Goods kind 4: silver (`ResSilver`; the script enum calls the same number "Iron",
/// [`crate::inventory::resource::IRON`]).
pub const SILVER: u8 = 4;
/// Goods kind 5: lenya (`ResLenya`).
pub const LENYA: u8 = 5;

/// The three kinds the HUD shows and the cheat adds to (`src: 0x0066F0C0`, `0x007AFA90`
/// [decomp]); kinds 2 and 3 have no label and no cost use (`SF2-RTS-GOODS`).
pub const LABELLED: [u8; 3] = [STONE, SILVER, LENYA];

/// The unit ids the engine treats as workers: Realm Craftsman, Pact Slave, Clans Worker,
/// Skeleton Worker, Beast and an add-on worker (`src: 0x00838F70 [decomp]`, `SF2-RTS-WORKER`).
pub const WORKER_UNITS: [u32; 6] = [69, 82, 83, 125, 126, 158];

/// The Titan unit ids: one of each may exist per player (`src: 0x00838F70 [decomp]`,
/// `SF2-RTS-CANPRODUCE` step 3).
pub const TITAN_UNITS: [u32; 4] = [80, 95, 107, 177];

/// Is this unit id a worker (`SF2-RTS-WORKER`)?
#[must_use]
pub fn is_worker(unit: u32) -> bool {
    WORKER_UNITS.contains(&unit)
}

/// Is this unit id a Titan (`SF2-RTS-CANPRODUCE`)?
#[must_use]
pub fn is_titan(unit: u32) -> bool {
    TITAN_UNITS.contains(&unit)
}

/// What a cost list asks per goods kind: repeated entries of one kind add up
/// (`SF2-RTS-GOODS`: the gate treats each entry on its own; the sum is the **stand-in** for how a
/// building's repeated entries are paid, which the code never showed).
#[must_use]
pub fn totals(entries: &[(u8, u16)]) -> BTreeMap<u8, i64> {
    let mut sums = BTreeMap::new();
    for (kind, amount) in entries {
        *sums.entry(*kind).or_insert(0) += i64::from(*amount);
    }
    sums
}

/// One RTS unit row (chunk 9006).
#[derive(Debug, Clone)]
pub struct UnitInfo {
    /// The unit id.
    pub id: u32,
    /// The population cost (`SF2-RTS-PRODUCE`).
    pub pop_cost: u8,
    /// The production time in milliseconds.
    pub time_ms: u32,
    /// The production cost list.
    pub costs: Vec<(u8, u16)>,
    /// The buildings that must stand for this unit to be trained: ids of chunk 9008
    /// (`SF2-RTS-PRODUCE`, `src: 0x007E1EA0 [decomp]`). The list is a **requirement**, not the
    /// trainer: at least one of the ids must be a finished building of the player.
    pub building_ids: Vec<u16>,
    /// The building upgrade ids the unit needs (`src: 0x007E1EA0 [decomp]`): every one must be
    /// finished on one of the player's buildings.
    pub upgrade_ids: Vec<u16>,
    /// The whole record, kept so a trained unit can be built without the stack.
    pub record: Record,
}

/// One building upgrade entry (inside a 9008 row).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeInfo {
    /// The upgrade id.
    pub id: u16,
    /// The time in milliseconds.
    pub time_ms: u32,
    /// The unit-limit bonus a completed upgrade adds.
    pub limit_bonus: u16,
    /// The cost list.
    pub costs: Vec<(u8, u16)>,
}

/// One RTS building row (chunk 9008).
#[derive(Debug, Clone)]
pub struct BuildingInfo {
    /// The building id.
    pub id: u16,
    /// The name.
    pub name: String,
    /// The faction string of the record.
    pub faction: String,
    /// The maximum health.
    pub health_max: u16,
    /// The construction time in milliseconds.
    pub time_ms: u32,
    /// The unit limit it gives its owner once built.
    pub unit_limit: u16,
    /// The two footprint floats (`SF2-RTS-BUILD-SITE`).
    pub footprint: (f32, f32),
    /// The construction cost list.
    pub costs: Vec<(u8, u16)>,
    /// The upgrade entries.
    pub upgrades: Vec<UpgradeInfo>,
    /// The units this building's menu trains (the row's `u32` list; `src: 0x00A52300
    /// [decomp]`, `SF2-RTS-PRODUCE`).
    pub trained_units: Vec<u32>,
}

/// One resource-node row (chunk 9015, `CResResource`): the goods kind it gives and the amount its
/// name states (`stone 1000`; `[data]`, `SF2-DB-FIELD-9015`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ResourceInfo {
    /// The record id (a map's object-resource `kind`, `SF2-MAP-OBJECTRESOURCES`).
    pub id: u32,
    /// The goods kind (1 stone, 2 wood, 3 moonsilver, 4 silver, 5 lenya on the base rows).
    pub goods: u8,
    /// The amount the node holds.
    pub amount: u16,
}

/// The rows the economy reads, by id.
#[derive(Debug, Clone, Default)]
pub struct RtsTables {
    units: BTreeMap<u32, UnitInfo>,
    buildings: BTreeMap<u16, BuildingInfo>,
    resources: BTreeMap<u32, ResourceInfo>,
}

impl RtsTables {
    /// Read the three tables from a layer stack (the newest layer's copy of each row wins).
    #[must_use]
    pub fn from_stack(stack: &LayerStack) -> Self {
        let mut tables = Self::default();
        for resolved in stack.iter_chunk(9006) {
            let Some(unit) = RtsUnit::of(resolved.record) else {
                continue;
            };
            let Some(id) = unit.share().id() else {
                continue;
            };
            tables.units.insert(
                id,
                UnitInfo {
                    id,
                    pop_cost: unit.pop_cost().unwrap_or(0),
                    time_ms: unit.build_time_ms().unwrap_or(0),
                    costs: unit.costs(),
                    building_ids: unit.building_ids(),
                    upgrade_ids: unit.unit_upgrade_ids(),
                    record: resolved.record.clone(),
                },
            );
        }
        for resolved in stack.iter_chunk(9008) {
            let Some(building) = BuildingRts::of(resolved.record) else {
                continue;
            };
            let share = building.share();
            let Some(id) = share.id() else { continue };
            let upgrades = building
                .upgrades()
                .iter()
                .filter_map(|entry| {
                    Some(UpgradeInfo {
                        id: entry.upgrade_id()?,
                        time_ms: entry.build_time_ms().unwrap_or(0),
                        limit_bonus: entry.unit_limit_bonus().unwrap_or(0),
                        costs: entry.costs(),
                    })
                })
                .collect();
            tables.buildings.insert(
                id,
                BuildingInfo {
                    id,
                    name: share.name().unwrap_or_default().to_owned(),
                    faction: share.faction().unwrap_or_default().to_owned(),
                    health_max: share.health_max().unwrap_or(0),
                    time_ms: building.build_time_ms().unwrap_or(0),
                    unit_limit: building.unit_limit().unwrap_or(0),
                    footprint: share.footprint().unwrap_or((0.0, 0.0)),
                    costs: building.costs(),
                    upgrades,
                    trained_units: building.trained_units(),
                },
            );
        }
        for resolved in stack.iter_chunk(9015) {
            if let Some(info) = resource_row(resolved.record) {
                tables.resources.insert(info.id, info);
            }
        }
        tables
    }

    /// One RTS unit row.
    #[must_use]
    pub fn unit(&self, id: u32) -> Option<&UnitInfo> {
        self.units.get(&id)
    }

    /// One RTS building row.
    #[must_use]
    pub fn building(&self, id: u16) -> Option<&BuildingInfo> {
        self.buildings.get(&id)
    }

    /// One resource-node row.
    #[must_use]
    pub fn resource(&self, id: u32) -> Option<&ResourceInfo> {
        self.resources.get(&id)
    }

    /// How many unit rows the tables hold.
    #[must_use]
    pub fn unit_count(&self) -> usize {
        self.units.len()
    }

    /// How many building rows the tables hold.
    #[must_use]
    pub fn building_count(&self) -> usize {
        self.buildings.len()
    }
}

/// A 9015 row: `u32 id, u8 goods kind, u16 amount, ...` (`src: 0x00728f70 [list]` plan, the
/// fields named by `[data]`: record 0 is `stone 1000` with kind 1 and amount 1000).
fn resource_row(record: &Record) -> Option<ResourceInfo> {
    match (
        record.fields.first(),
        record.fields.get(1),
        record.fields.get(2),
    ) {
        (Some(Value::U32(id)), Some(Value::U8(goods)), Some(Value::U16(amount))) => {
            Some(ResourceInfo {
                id: *id,
                goods: *goods,
                amount: *amount,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn repeated_cost_entries_add_up() {
        let sums = totals(&[(1, 300), (1, 300), (1, 300), (1, 500), (4, 60)]);
        assert_eq!(sums.get(&1), Some(&1400));
        assert_eq!(sums.get(&4), Some(&60));
        assert!(totals(&[]).is_empty());
    }

    #[test]
    fn the_id_sets_are_the_engines() {
        assert!(is_worker(69) && is_worker(158) && !is_worker(80));
        assert!(is_titan(80) && is_titan(177) && !is_titan(69));
    }

    #[test]
    fn a_resource_row_reads_kind_and_amount() {
        let record = Record {
            index: 0,
            offset: 0,
            len: 0,
            version: None,
            fields: vec![Value::U32(6), Value::U8(1), Value::U16(1000), Value::U32(0)],
        };
        assert_eq!(
            resource_row(&record),
            Some(ResourceInfo {
                id: 6,
                goods: 1,
                amount: 1000
            })
        );
    }
}
