// SPDX-License-Identifier: GPL-3.0-or-later
//! One faction: what a playable race is made of, read from the data (docs/spec/FACTION-01.md).
//!
//! The original engine keeps a handful of facts about its six races in tables of the exe: the
//! headquarters trios, the monument kinds, the worker bodies and tools, the refineries and food
//! stores, and it decides a building's work by its **shipped building id** (0x006EDA00 and
//! kin). A new race in the original therefore needs an exe patch (docs/MODDING-COMPAT.md F1).
//! OpenForce goes by the data instead (ours): the race-extension row (chunk 2037) names the
//! race's headquarters, monument, rune race and the shipped race whose engine tables it plays
//! (`EngineRace`); the building-extension rows (chunk 2033) name, for each of the faction's own
//! buildings, the shipped building whose role it plays (`EngineBuilding`). The engine's tables
//! stay keyed by the shipped ids; every reader asks the faction first to translate a race or a
//! building into the engine's key, and back.
//!
//! For the six shipped races and their buildings every translation is the identity (the shipped
//! `GameData.cff` has no chunk 2033 and each shipped race is its own engine race), so their
//! behaviour is byte-for-byte the engine's.

use crate::rts::catalog::{RaceDef, RtsCatalog};
use crate::rts::monument::Monument;
use crate::world::World;

/// A playable race as the game reads it: the race-extension row and the buildings of the race.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Faction {
    /// The engine race number (2022 `CreoID`, 2029 `RaceID`, 2005 `Race`).
    pub race: u8,
    /// The race's `(small, medium, large)` headquarters.
    pub headquarters: (u8, u8, u8),
    /// The special object kind of the race's monument.
    pub monument: u16,
    /// The race's numbering in 2003 `ItemType2` (worker runes and plans).
    pub rune_race: u8,
    /// The shipped race whose engine tables the race plays (itself for 1..=6; 0 none).
    pub engine_race: u8,
    /// The creature the race's workers are made from (its lowest worker rune).
    pub worker_creature: Option<u16>,
    /// The race's buildings (2029 `RaceID`), in id order.
    pub buildings: Vec<u8>,
}

impl Faction {
    /// Whether the race is one the original engine knows (its own engine race).
    pub fn is_shipped(&self) -> bool {
        self.engine_race == self.race
    }
}

impl RtsCatalog {
    /// The faction of a race: a shipped race or a race the race table (2037) names.
    pub fn faction(&self, race: u8) -> Option<Faction> {
        let def: RaceDef = self.race_def(race).filter(|_| race != 0)?;
        Some(Faction {
            race,
            headquarters: def.headquarters,
            monument: def.monument,
            rune_race: def.rune_race,
            engine_race: def.engine_race,
            worker_creature: self.worker_runes.get(&race).copied(),
            buildings: self
                .buildings
                .values()
                .filter(|b| b.race == race)
                .map(|b| b.id)
                .collect(),
        })
    }

    /// Every faction, in race order.
    pub fn factions(&self) -> Vec<Faction> {
        self.race_defs
            .keys()
            .filter_map(|race| self.faction(*race))
            .collect()
    }

    /// The race whose engine tables `race` reads: the faction's `EngineRace`, else the race itself
    /// (a shipped race, or a race no engine table knows).
    pub fn engine_race(&self, race: u8) -> u8 {
        self.race_def(race)
            .map(|d| d.engine_race)
            .filter(|e| *e != 0)
            .unwrap_or(race)
    }

    /// Whether `race` is a faction that plays another (shipped) race's engine tables.
    pub fn is_mod_faction(&self, race: u8) -> bool {
        self.engine_race(race) != race
    }

    /// The shipped building whose engine role `kind` plays (chunk 2033), else `kind` itself.
    pub fn engine_building(&self, kind: u8) -> u8 {
        self.building_engine.get(&kind).copied().unwrap_or(kind)
    }

    /// The building of `race` that plays the shipped building `engine_kind`: the faction's own
    /// copy for a faction that plays another race's tables, else `engine_kind` itself.
    pub fn own_building(&self, race: u8, engine_kind: u8) -> u8 {
        if !self.is_mod_faction(race) {
            return engine_kind;
        }
        self.buildings
            .values()
            .find(|b| b.race == race && self.building_engine.get(&b.id) == Some(&engine_kind))
            .map_or(engine_kind, |b| b.id)
    }

    /// The shipped monument kind a faction's monument stands in for (its engine race's), so the
    /// monument window, the rune-board place and the art read the engine's tables; a shipped
    /// kind is its own.
    pub fn engine_monument(&self, kind: u16) -> u16 {
        let Some(race) = self.race_of_monument(kind) else {
            return kind;
        };
        if !self.is_mod_faction(race) {
            return kind;
        }
        self.race_def(self.engine_race(race))
            .map_or(kind, |d| d.monument)
    }

    /// The shipped unit whose art and family `unit` plays (chunk 2034), else `unit` itself.
    pub fn engine_unit(&self, unit: u16) -> u16 {
        self.unit_engine.get(&unit).copied().unwrap_or(unit)
    }

    /// The faction's own unit that plays the shipped unit `engine_unit`, for a race that plays
    /// another race's tables; else `engine_unit` itself.
    pub fn own_unit(&self, race: u8, engine_unit: u16) -> u16 {
        if !self.is_mod_faction(race) {
            return engine_unit;
        }
        self.unit_engine
            .iter()
            .find(|(own, engine)| {
                **engine == engine_unit && self.unit_race.get(*own) == Some(&race)
            })
            .map_or(engine_unit, |(own, _)| *own)
    }

    /// The shipped upgrade whose family `upgrade` plays (chunk 2035), else `upgrade` itself.
    pub fn engine_upgrade(&self, upgrade: u16) -> u16 {
        self.upgrade_engine
            .get(&upgrade)
            .copied()
            .unwrap_or(upgrade)
    }

    /// The faction's own upgrade that plays the shipped upgrade `engine_upgrade`, for a race that
    /// plays another race's tables; else `engine_upgrade` itself.
    pub fn own_upgrade(&self, race: u8, engine_upgrade: u16) -> u16 {
        if !self.is_mod_faction(race) {
            return engine_upgrade;
        }
        self.upgrade_engine
            .iter()
            .find(|(own, engine)| {
                **engine == engine_upgrade
                    && self
                        .upgrades
                        .get(*own)
                        .and_then(|d| self.buildings.get(&d.building))
                        .is_some_and(|b| b.race == race)
            })
            .map_or(engine_upgrade, |(own, _)| *own)
    }

    /// The rune race a plan or rune of `rune_race` is shelved under: the engine race's for a
    /// faction that plays another race's tables (its plans share that race's board page), else
    /// `rune_race` itself.
    pub fn engine_rune_race(&self, rune_race: u8) -> u8 {
        self.race_defs
            .values()
            .find(|d| d.rune_race == rune_race && d.race != 0 && d.engine_race != d.race)
            .and_then(|d| self.race_def(d.engine_race))
            .map_or(rune_race, |e| e.rune_race)
    }
}

impl World {
    /// The faction of a race (`None` without the tables or for a race no table names).
    pub fn faction(&self, race: u8) -> Option<Faction> {
        self.rts.catalog.as_ref().and_then(|c| c.faction(race))
    }

    /// [`RtsCatalog::engine_race`]; the race itself without the tables.
    pub fn engine_race(&self, race: u8) -> u8 {
        self.rts
            .catalog
            .as_ref()
            .map_or(race, |c| c.engine_race(race))
    }

    /// The worker body items (plain, employed) of a race: chunk 2038's row when it has one, else
    /// the engine race's hard-coded pair.
    pub fn worker_body(&self, race: u8) -> Option<(u16, u16)> {
        self.rts
            .catalog
            .as_ref()
            .and_then(|c| c.worker_body(race))
            .or_else(|| crate::rts::workers::worker_body(race))
    }

    /// [`RtsCatalog::engine_building`]; the kind itself without the tables.
    pub fn engine_building(&self, kind: u8) -> u8 {
        self.rts
            .catalog
            .as_ref()
            .map_or(kind, |c| c.engine_building(kind))
    }

    /// [`RtsCatalog::own_building`]; the engine kind itself without the tables.
    pub fn faction_building(&self, race: u8, engine_kind: u8) -> u8 {
        self.rts
            .catalog
            .as_ref()
            .map_or(engine_kind, |c| c.own_building(race, engine_kind))
    }

    /// [`RtsCatalog::engine_unit`]; the unit itself without the tables.
    pub fn engine_unit(&self, unit: u16) -> u16 {
        self.rts
            .catalog
            .as_ref()
            .map_or(unit, |c| c.engine_unit(unit))
    }

    /// [`RtsCatalog::own_unit`]; the shipped unit itself without the tables.
    pub fn faction_unit(&self, race: u8, engine_unit: u16) -> u16 {
        self.rts
            .catalog
            .as_ref()
            .map_or(engine_unit, |c| c.own_unit(race, engine_unit))
    }

    /// [`RtsCatalog::engine_upgrade`]; the upgrade itself without the tables.
    pub fn engine_upgrade(&self, upgrade: u16) -> u16 {
        self.rts
            .catalog
            .as_ref()
            .map_or(upgrade, |c| c.engine_upgrade(upgrade))
    }

    /// [`RtsCatalog::own_upgrade`]; the shipped upgrade itself without the tables.
    pub fn faction_upgrade(&self, race: u8, engine_upgrade: u16) -> u16 {
        self.rts
            .catalog
            .as_ref()
            .map_or(engine_upgrade, |c| c.own_upgrade(race, engine_upgrade))
    }

    /// [`RtsCatalog::engine_monument`]; the kind itself without the tables.
    pub fn engine_monument(&self, kind: u16) -> u16 {
        self.rts
            .catalog
            .as_ref()
            .map_or(kind, |c| c.engine_monument(kind))
    }

    /// The race of a monument slot: the race table's rows first, then the shipped kinds
    /// ([`Monument::race`]); `None` for the bindstone and the hero monument.
    pub fn monument_slot_race(&self, m: &Monument) -> Option<u8> {
        self.rts
            .catalog
            .as_ref()
            .and_then(|c| c.race_of_monument(m.kind))
            .or_else(|| m.race())
    }
}

#[cfg(test)]
mod tests {
    #![allow(clippy::expect_used)]

    use super::*;
    use crate::rts::catalog::{BuildingDef, DEFAULT_RACE_DEFS};

    fn copied_human() -> RtsCatalog {
        let mut c = RtsCatalog::default();
        c.race_defs
            .extend(DEFAULT_RACE_DEFS.iter().copied().map(|d| (d.race, d)));
        c.race_defs.insert(
            9,
            RaceDef {
                race: 9,
                headquarters: (200, 201, 202),
                monument: 0x400,
                rune_race: 7,
                engine_race: 1,
            },
        );
        for (id, race) in [(4u8, 1u8), (5, 1), (210, 9), (211, 9)] {
            c.buildings.insert(
                id,
                BuildingDef {
                    id,
                    race,
                    ..BuildingDef::default()
                },
            );
        }
        c.building_engine.insert(210, 4);
        c.building_engine.insert(211, 5);
        c
    }

    #[test]
    fn a_shipped_race_translates_to_itself() {
        let c = copied_human();
        for race in 1..=6 {
            assert_eq!(c.engine_race(race), race);
            assert!(!c.is_mod_faction(race));
            assert_eq!(c.own_building(race, 4), 4);
        }
        assert_eq!(c.engine_building(4), 4);
        assert_eq!(c.engine_monument(0x303), 0x303);
        assert_eq!(c.engine_rune_race(3), 3);
    }

    #[test]
    fn a_copied_faction_plays_its_sources_tables() {
        let c = copied_human();
        assert_eq!(c.engine_race(9), 1);
        assert!(c.is_mod_faction(9));
        assert_eq!(c.engine_building(210), 4);
        assert_eq!(c.own_building(9, 5), 211);
        // A role the copy has no building for stays the engine's.
        assert_eq!(c.own_building(9, 8), 8);
        assert_eq!(c.engine_monument(0x400), 0x303);
        assert_eq!(c.engine_rune_race(7), 1);
        let f = c.faction(9).expect("the copy's faction");
        assert_eq!(f.buildings, vec![210, 211]);
        assert!(!f.is_shipped());
        // A race nothing names has no faction and no translation.
        assert!(c.faction(42).is_none());
        assert_eq!(c.engine_race(42), 42);
    }
}
