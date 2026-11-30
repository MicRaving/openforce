// SPDX-License-Identifier: GPL-3.0-or-later
//! The computer player's data-driven building roles (AI-02-36).
//!
//! The original engine switches on building type ids: 0x006EDA00 assigns work, 0x006D8DE0 a
//! tower crew, and 0x006EFE10 distinguishes the mithril mines. A faction copy gives those rows
//! fresh ids, so the seat carries each engine role onto the exact copied 2029/2031 row shape.
//! Headquarters and the worker-producing monument come from the race's 2037 row (RACE-NEW).
//! The kit's category-2 production role also carries the orcs' wood/carpenter exception.

use std::collections::BTreeMap;

use sf_game::rts::catalog::{BuildingDef, RtsCatalog, DEFAULT_RACE_DEFS};
use sf_game::rts::construction::{tower_unit, workplace, Work, Workplace};
use sf_game::rts::economy::refinery_for;
use sf_game::rts::goods::good;
use sf_game::rts::monument::producer_category as engine_producer_category;
use sf_game::rts::objects::Deposit;
use sf_game::rts::{task, Resource};

/// What one building kind is to the economy.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct BuildingRole {
    /// The worker kind, first job and work of the engine's 0x006EDA00 lookup.
    pub work: Option<Workplace>,
    /// The unit a completed tower receives (0x006D8DE0).
    pub tower_unit: Option<u16>,
    /// A food store: the food worker's `Work::Refine` role, not a race-id table.
    pub food_store: bool,
    /// 1 small, 2 medium, 3 large; zero is no headquarters.
    pub headquarters: u8,
    /// A building named by a 2001 army-unit requirement.
    pub army_producer: bool,
    /// A miner whose ore bypasses the smelter (the engine's mithril-mine distinction).
    pub moonsilver_only: bool,
}

impl BuildingRole {
    /// The role the original engine's own lookups give this shipped building id.
    pub(crate) fn engine(kind: u8) -> Self {
        let work = workplace(kind);
        let mine = work.is_some_and(|w| w.work == Work::Gather(Resource::Iron));
        // 0x006EFE10 omits the smelter walk only for the dwarf and dark-elf mithril mines. Asking
        // both engine race lookups avoids carrying their two building ids in the AI.
        let moonsilver_only = mine
            && (refinery_for(Resource::Iron, 2, kind).is_none()
                || refinery_for(Resource::Iron, 6, kind).is_none());
        Self {
            work,
            tower_unit: tower_unit(kind),
            food_store: work.is_some_and(|w| w.kind == task::FOOD_WORKER),
            moonsilver_only,
            ..Self::default()
        }
    }

    fn has_work_role(&self) -> bool {
        self.work.is_some() || self.tower_unit.is_some() || self.food_store
    }

    /// The deposits this role's workers take. The slice is static so siting needs no allocation.
    pub(crate) fn deposits(&self) -> &'static [Deposit] {
        match self.work.map(|w| w.work) {
            Some(Work::Gather(Resource::Tree)) => &[Deposit::Tree],
            Some(Work::Gather(Resource::Stone)) => &[Deposit::Stone],
            Some(Work::Gather(Resource::Iron)) if self.moonsilver_only => &[Deposit::Moonsilver],
            Some(Work::Gather(Resource::Iron)) => &[Deposit::Iron, Deposit::Moonsilver],
            Some(Work::Shrine) => &[Deposit::AriaSpring, Deposit::LenyaHerb],
            Some(Work::Berries) => &[Deposit::BerryBush],
            _ => &[],
        }
    }
}

/// The part of a copied 2029/2031 row that identifies its engine role. The building id, race id
/// and remapped dependency id are deliberately absent; dependency depth preserves the tier.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
struct RowShape {
    worker_places: u8,
    max_workers: u8,
    door_ms: u16,
    life: u16,
    name_id: u16,
    dependency_depth: u8,
    cost: Vec<(u8, u16)>,
}

impl RowShape {
    fn of(catalog: &RtsCatalog, building: &BuildingDef) -> Self {
        let mut depth = 1u8;
        let mut kind = building.id;
        for _ in 0..4 {
            let Some(required) = catalog
                .buildings
                .get(&kind)
                .map(|b| b.requires)
                .filter(|r| *r != 0)
                .and_then(|r| u8::try_from(r).ok())
            else {
                break;
            };
            depth = depth.saturating_add(1);
            kind = required;
        }
        Self {
            worker_places: building.worker_places,
            max_workers: building.max_workers,
            door_ms: building.door_ms,
            life: building.life,
            name_id: building.name_id,
            dependency_depth: depth,
            cost: building.cost.clone(),
        }
    }
}

/// One race's building roles, derived from its catalog rather than a per-race id table.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct BuildingRoles {
    buildings: BTreeMap<u8, BuildingRole>,
    headquarters: Option<(u8, u8, u8)>,
    monument: Option<u16>,
    /// The engine's wood producer category for this kit: category 2 when the race has a
    /// category-2 production building (the orcs' carpenter), otherwise category 0.
    wood_category: u8,
}

impl BuildingRoles {
    /// Derive a race's roles. With no catalog the engine's shipped-id lookups and defaults still
    /// answer, which keeps headless fixtures and the public engine-id helper behaving as before.
    pub fn for_race(catalog: Option<&RtsCatalog>, race: u8) -> Self {
        let mut buildings = BTreeMap::new();
        for kind in 0..=u8::MAX {
            // A faction's building names the shipped building it plays (chunk 2033,
            // FACTION-01): the seat reads the same translation the sim does. Without one the
            // copied-row shape below still applies.
            let engine = catalog.map_or(kind, |c| c.engine_building(kind));
            let role = BuildingRole::engine(engine);
            if role != BuildingRole::default() {
                buildings.insert(kind, role);
            }
        }

        let race_def = catalog.and_then(|c| c.race_def(race)).or_else(|| {
            DEFAULT_RACE_DEFS
                .get(usize::from(race.saturating_sub(1)))
                .copied()
        });
        let headquarters = race_def.map(|d| d.headquarters);
        let monument = race_def.map(|d| d.monument).filter(|kind| *kind != 0);
        if let Some((small, medium, large)) = headquarters {
            for (level, kind) in [small, medium, large].into_iter().enumerate() {
                if let Some(role) = buildings.get_mut(&kind) {
                    role.headquarters = u8::try_from(level + 1).unwrap_or(u8::MAX);
                } else {
                    buildings.insert(
                        kind,
                        BuildingRole {
                            headquarters: u8::try_from(level + 1).unwrap_or(u8::MAX),
                            ..BuildingRole::default()
                        },
                    );
                }
            }
        }

        if let Some(catalog) = catalog {
            let mut prototypes: BTreeMap<RowShape, Vec<BuildingRole>> = BTreeMap::new();
            for building in catalog.buildings.values() {
                let role = buildings.get(&building.id).copied().unwrap_or_default();
                if role.has_work_role() {
                    prototypes
                        .entry(RowShape::of(catalog, building))
                        .or_default()
                        .push(role);
                }
            }
            for building in catalog.buildings.values() {
                let current = buildings.entry(building.id).or_default();
                if current.has_work_role() {
                    continue;
                }
                let Some(found) = prototypes.get(&RowShape::of(catalog, building)) else {
                    continue;
                };
                let Some(first) = found.first().copied() else {
                    continue;
                };
                if found.iter().all(|role| *role == first) {
                    current.work = first.work;
                    current.tower_unit = first.tower_unit;
                    current.food_store = first.food_store;
                    current.moonsilver_only = first.moonsilver_only;
                }
            }
            for unit in catalog.army.values() {
                for required in &unit.requires {
                    let Ok(kind) = u8::try_from(*required) else {
                        continue;
                    };
                    buildings.entry(kind).or_default().army_producer = true;
                }
            }
        }

        let wood_category = if let Some(catalog) = catalog {
            let carpenter = catalog.buildings.values().any(|b| {
                b.race == race
                    && buildings
                        .get(&b.id)
                        .and_then(|role| role.work)
                        .is_some_and(|work| work.work == Work::Produce(2))
            });
            if carpenter {
                2
            } else {
                0
            }
        } else {
            engine_producer_category(race, good::WOOD).unwrap_or(0)
        };

        Self {
            buildings,
            headquarters,
            monument,
            wood_category,
        }
    }

    pub fn role(&self, kind: u8) -> BuildingRole {
        self.buildings.get(&kind).copied().unwrap_or_default()
    }

    pub fn work(&self, kind: u8) -> Option<Workplace> {
        self.role(kind).work
    }

    /// The producer category for a unit good (0x00702310), with the orcs' wood/carpenter
    /// exception derived from the race kit's category-2 production role instead of its race id.
    pub fn producer_category(&self, good_id: u8) -> Option<u8> {
        match good_id {
            good::WOOD => Some(self.wood_category),
            good::STONE | good::MOONSILVER | good::IRON => Some(0),
            good::ARIA | good::LENYA => Some(1),
            _ => None,
        }
    }

    pub fn tower_unit(&self, kind: u8) -> Option<u16> {
        self.role(kind).tower_unit
    }

    pub fn is_food_store(&self, kind: u8) -> bool {
        self.role(kind).food_store
    }

    pub fn headquarters_level(&self, kind: u8) -> u8 {
        self.role(kind).headquarters
    }

    pub fn is_army_producer(&self, kind: u8) -> bool {
        self.role(kind).army_producer
    }

    pub fn deposits(&self, kind: u8) -> &'static [Deposit] {
        self.role(kind).deposits()
    }

    pub fn headquarters(&self) -> Option<(u8, u8, u8)> {
        self.headquarters
    }

    /// The special object kind whose monument produces this race's workers (0x0071D810 and
    /// RACE-NEW's 2037 row).
    pub fn monument(&self) -> Option<u16> {
        self.monument
    }

    pub fn is_monument(&self, kind: u16) -> bool {
        self.monument == Some(kind)
    }

    /// The deposit helper for a caller that has only an engine building id and no catalog.
    pub(crate) fn engine_deposits(kind: u8) -> &'static [Deposit] {
        BuildingRole::engine(kind).deposits()
    }
}
