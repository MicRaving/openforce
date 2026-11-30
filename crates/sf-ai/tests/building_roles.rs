// SPDX-License-Identifier: GPL-3.0-or-later
//! AI-02-36: shipped building roles stay identical, and a copied faction keeps them under fresh
//! building ids. The corpus test skips when no install is named (AGENTS.md, "Never commit game
//! data").

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::PathBuf;

use sf_ai::brain::economy::deposits_of_hut;
use sf_ai::building_roles::BuildingRoles;
use sf_game::rts::catalog::{RaceDef, RtsCatalog, DEFAULT_RACE_DEFS};
use sf_game::rts::construction::{tower_unit, workplace};
use sf_game::rts::goods::good;
use sf_game::rts::monument::{producer_category, HEADQUARTERS};

fn shipped_catalog() -> Option<RtsCatalog> {
    let install = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    Some(RtsCatalog::from_database(&db))
}

/// The six races keep exactly the roles the engine-id lookups gave them before AI-02-36.
#[test]
fn shipped_roles_match_the_engine_lookups() {
    let Some(catalog) = shipped_catalog() else {
        eprintln!("skipped: SPELLFORCE_INSTALL absent");
        return;
    };
    // The former sf-ai food-store table, kept here only as the acceptance pin.
    let legacy_food_stores = [8u8, 0x1A, 0x2F, 0x3F, 0x4F, 0x5B];
    for race in 1..=6u8 {
        let roles = BuildingRoles::for_race(Some(&catalog), race);
        let expected_hq = HEADQUARTERS[usize::from(race - 1)];
        let expected_monument = DEFAULT_RACE_DEFS[usize::from(race - 1)].monument;
        assert_eq!(roles.headquarters(), Some(expected_hq), "race {race} HQ");
        assert_eq!(
            roles.monument(),
            Some(expected_monument),
            "race {race} monument"
        );
        for good_id in [
            good::WOOD,
            good::STONE,
            good::IRON,
            good::MOONSILVER,
            good::ARIA,
            good::LENYA,
            good::FOOD,
        ] {
            assert_eq!(
                roles.producer_category(good_id),
                producer_category(race, good_id),
                "race {race} good {good_id} producer category"
            );
        }
        for building in catalog.race_buildings(race) {
            let kind = building.id;
            assert_eq!(
                roles.work(kind),
                workplace(kind),
                "race {race} building {kind} work"
            );
            assert_eq!(
                roles.tower_unit(kind),
                tower_unit(kind),
                "race {race} building {kind} tower"
            );
            assert_eq!(
                roles.is_food_store(kind),
                legacy_food_stores.contains(&kind),
                "race {race} building {kind} food store"
            );
            assert_eq!(
                roles.deposits(kind),
                deposits_of_hut(kind),
                "race {race} building {kind} deposits"
            );
            let expected_level = [expected_hq.0, expected_hq.1, expected_hq.2]
                .iter()
                .position(|hq| *hq == kind)
                .map_or(0, |level| level as u8 + 1);
            assert_eq!(
                roles.headquarters_level(kind),
                expected_level,
                "race {race} building {kind} headquarters level"
            );
            assert_eq!(
                roles.is_army_producer(kind),
                catalog
                    .army
                    .values()
                    .any(|unit| unit.requires.contains(&u16::from(kind))),
                "race {race} building {kind} army producer"
            );
        }
    }
}

/// The orcs' wood exception is a property of the copied category-2 production building, not of
/// engine race 5 (0x00702310).
#[test]
fn a_copied_carpenter_keeps_the_orcs_wood_category() {
    let Some(base) = shipped_catalog() else {
        eprintln!("skipped: SPELLFORCE_INSTALL absent");
        return;
    };
    let mut copied = base.clone();
    let mut carpenter = base.buildings[&0x89].clone();
    carpenter.id = 214;
    carpenter.race = 7;
    copied.buildings.insert(carpenter.id, carpenter);
    let roles = BuildingRoles::for_race(Some(&copied), 7);
    assert_eq!(roles.work(0x89), roles.work(214));
    assert_eq!(roles.producer_category(good::WOOD), Some(2));
}

/// What the editor's faction copy does to the tables the AI reads: fresh building/unit ids, the
/// dependency and requirement graph remapped, and a 2037 row pointing at the copied headquarters
/// and a fresh monument. Every mapped building must keep its complete role.
#[test]
fn a_copied_faction_keeps_its_building_roles() {
    let Some(base) = shipped_catalog() else {
        eprintln!("skipped: SPELLFORCE_INSTALL absent");
        return;
    };
    const SOURCE: u8 = 2;
    const COPY: u8 = 7;
    let mut copied = base.clone();
    let mut building_map = BTreeMap::new();
    for (fresh, building) in (214u16..).zip(base.race_buildings(SOURCE)) {
        let fresh = u8::try_from(fresh).expect("a free byte building id");
        building_map.insert(building.id, fresh);
    }
    for building in base.race_buildings(SOURCE) {
        let fresh = building_map[&building.id];
        let mut row = building.clone();
        row.id = fresh;
        row.race = COPY;
        if let Some(required) = u8::try_from(row.requires)
            .ok()
            .and_then(|k| building_map.get(&k))
        {
            row.requires = u16::from(*required);
        }
        copied.buildings.insert(fresh, row);
    }

    let source_def = base.race_def(SOURCE).expect("the source race row");
    let map_hq = |kind: u8| {
        building_map
            .get(&kind)
            .copied()
            .unwrap_or_else(|| panic!("headquarters {kind} was not copied"))
    };
    let (small, medium, large) = source_def.headquarters;
    copied.race_defs.insert(
        COPY,
        RaceDef {
            race: COPY,
            headquarters: (map_hq(small), map_hq(medium), map_hq(large)),
            monument: 0x400,
            rune_race: 7,
            engine_race: 0,
        },
    );

    let mut next_unit = 10_000u16;
    for unit in base.army.values() {
        if !unit.requires.iter().any(|required| {
            u8::try_from(*required)
                .ok()
                .is_some_and(|kind| building_map.contains_key(&kind))
        }) {
            continue;
        }
        let mut row = unit.clone();
        row.unit_id = next_unit;
        next_unit += 1;
        for required in &mut row.requires {
            if let Some(fresh) = u8::try_from(*required)
                .ok()
                .and_then(|kind| building_map.get(&kind))
            {
                *required = u16::from(*fresh);
            }
        }
        copied.army.insert(row.unit_id, row);
    }

    let source_roles = BuildingRoles::for_race(Some(&base), SOURCE);
    let copy_roles = BuildingRoles::for_race(Some(&copied), COPY);
    assert_eq!(
        copy_roles.headquarters(),
        Some((map_hq(small), map_hq(medium), map_hq(large),))
    );
    assert_eq!(copy_roles.monument(), Some(0x400));
    for good_id in [
        good::WOOD,
        good::STONE,
        good::IRON,
        good::MOONSILVER,
        good::ARIA,
        good::LENYA,
    ] {
        assert_eq!(
            copy_roles.producer_category(good_id),
            source_roles.producer_category(good_id)
        );
    }
    for (source, fresh) in building_map {
        assert_eq!(
            copy_roles.role(fresh),
            source_roles.role(source),
            "copied building {source} -> {fresh} changed role"
        );
    }
}
