// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test: the computer player's data of the three installs (`docs/spec/SF2-AI.md`).
//!
//! The counts and values are the measured ones of SF2-AI-ROSTER, SF2-AI-CATEGORIES, SF2-AI-GROUPS,
//! SF2-AI-BLACKLIST and SF2-AI-COMBATVALUES. Every product is skipped when its install is absent,
//! and nothing is written anywhere.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf2_data::ai::{
    self, AiData, AvatarThirdPerson, ClanParameter, CombatValue, Roster, CLAN_PARAMETERS,
    COMBAT_VALUES_GLOBAL,
};
use sf2_data::factions::Faction;
use sf2_data::layers::LayerStack;
use sf2_pak::{Installs, Product, ProductMount};

fn open(product: Product) -> Option<ProductMount> {
    let installs = Installs::from_env();
    if installs.root(product).is_none() {
        eprintln!("skipped: {} is not installed", product.name());
        return None;
    }
    Some(installs.open(product).unwrap())
}

const PRODUCTS: [Product; 3] = [
    Product::Gold,
    Product::FaithInDestiny,
    Product::DemonsOfThePast,
];

/// The rosters each product ships, with the entries the loader keeps. Gold has no Demonic file: the
/// Nameless faction has no roster there (SF2-AI-ROSTER).
const GOLD_ROSTERS: [(Faction, &str, usize); 6] = [
    (Faction::Realm, "base/data/AI/RealmUnits.xml", 12),
    (Faction::Clan, "base/data/AI/ClanUnits.xml", 17),
    (Faction::Pact, "base/data/AI/PactUnits.xml", 12),
    (Faction::Undead, "base/data/AI/UndeadUnits.xml", 6),
    (Faction::Shaikan, "addon1/data/AI/ShaikanUnits.xml", 22),
    (Faction::Beast, "base/data/AI/BeastUnits.xml", 6),
];

const ADDON_ROSTERS: [(Faction, &str, usize); 7] = [
    (Faction::Realm, "base/data/AI/RealmUnits.xml", 12),
    (Faction::Clan, "base/data/AI/ClanUnits.xml", 17),
    (Faction::Pact, "base/data/AI/PactUnits.xml", 12),
    (Faction::Undead, "base/data/AI/UndeadUnits.xml", 6),
    (Faction::Shaikan, "addon1/data/AI/ShaikanUnits.xml", 22),
    (Faction::Demonic, "addon2/data/AI/DemonicUnits.xml", 9),
    (Faction::Beast, "base/data/AI/BeastUnits.xml", 6),
];

#[test]
fn every_product_reads_its_rosters_and_every_unit_id_resolves() {
    for product in PRODUCTS {
        let Some(mount) = open(product) else {
            continue;
        };
        let data = AiData::from_mount(&mount).unwrap();
        let stack = LayerStack::from_mount(&mount).unwrap();
        let expected: &[(Faction, &str, usize)] = if product == Product::Gold {
            &GOLD_ROSTERS
        } else {
            &ADDON_ROSTERS
        };
        assert_eq!(
            data.rosters.len(),
            expected.len(),
            "{}: rosters",
            product.name()
        );
        // The ids that are not 9006 rows, collected over this product's rosters.
        let mut only_9005: Vec<(Faction, u16)> = Vec::new();
        for (faction, path, count) in expected {
            let roster = data
                .roster(*faction)
                .unwrap_or_else(|| panic!("{}: no roster for {faction:?}", product.name()));
            assert_eq!(&roster.path, path, "{}: {faction:?}", product.name());
            assert_eq!(
                roster.units.len(),
                *count,
                "{}: {faction:?}",
                product.name()
            );
            // Every trainable id is a 9006 row, except the five Clans ids that are 9005 campaign
            // units; and no roster repeats an id.
            for unit in &roster.units {
                if stack.get(9006, u32::from(unit.id)).is_none() {
                    assert!(
                        stack.get(9005, u32::from(unit.id)).is_some(),
                        "{}: {faction:?} unit {} is neither a 9006 nor a 9005 id",
                        product.name(),
                        unit.id
                    );
                    only_9005.push((*faction, unit.id));
                }
                assert!(
                    roster.unit(unit.id).is_some(),
                    "{}: id lookup",
                    product.name()
                );
                assert_eq!(
                    roster
                        .units
                        .iter()
                        .filter(|other| other.id == unit.id)
                        .count(),
                    1,
                    "{}: {faction:?} repeats {}",
                    product.name(),
                    unit.id
                );
                assert!(
                    (1..=10).contains(&unit.weight),
                    "{}: {faction:?} unit {} weight {}",
                    product.name(),
                    unit.id,
                    unit.weight
                );
            }
        }
        only_9005.sort();
        let mut expected_9005: Vec<(Faction, u16)> =
            (109..=113).map(|id| (Faction::Clan, id)).collect();
        expected_9005.sort();
        assert_eq!(
            only_9005,
            expected_9005,
            "{}: ids outside 9006",
            product.name()
        );
    }
}

#[test]
fn the_worker_ids_are_skipped_and_the_add_on_worker_is_not() {
    for product in PRODUCTS {
        let Some(mount) = open(product) else {
            continue;
        };
        let data = AiData::from_mount(&mount).unwrap();
        let shaikan = data
            .roster(Faction::Shaikan)
            .unwrap_or_else(|| panic!("{}: Shaikan roster", product.name()));
        // 23 rows in the file, 158 is a worker: 22 remain and the skipped row is recorded.
        assert_eq!(shaikan.skipped.len(), 1, "{}", product.name());
        assert_eq!(shaikan.skipped[0].id, 158);
        assert_eq!(shaikan.skipped[0].reason, ai::SkipReason::Worker);
        assert!(shaikan.unit(158).is_none());
        assert_eq!(shaikan.weight(158), 0);

        if let Some(demonic) = data.roster(Faction::Demonic) {
            // The skip list is code, not data: the add-on's worker 188 is kept.
            assert!(demonic.skipped.is_empty());
            assert_eq!(demonic.weight(188), 1);
            assert_eq!(
                demonic.unit(188).unwrap().name.as_deref(),
                Some("Demonic Slave (Worker Unit)")
            );
            assert_eq!(demonic.weight(196), 1);
        }
    }
}

#[test]
fn gold_has_no_roster_for_the_nameless_faction() {
    let Some(mount) = open(Product::Gold) else {
        return;
    };
    let data = AiData::from_mount(&mount).unwrap();
    assert!(data.roster(Faction::Demonic).is_none());
    assert_eq!(
        data.missing,
        vec!["addon2/data/AI/DemonicUnits.xml".to_string()]
    );
    // The loader's own two candidates for a faction file (SF2-AI-ROSTER).
    assert_eq!(
        Roster::candidates(Faction::Shaikan),
        vec![
            "base/data/AI/ShaikanUnits.xml".to_string(),
            "addon1/data/AI/ShaikanUnits.xml".to_string()
        ]
    );
    assert!(Roster::candidates(Faction::Demon).is_empty());
    assert!(Roster::candidates(Faction::Bharatvanshi).is_empty());
}

#[test]
fn the_config_files_hold_the_measured_numbers() {
    for product in PRODUCTS {
        let Some(mount) = open(product) else {
            continue;
        };
        let data = AiData::from_mount(&mount).unwrap();
        if product == Product::Gold {
            assert_eq!(
                data.missing,
                vec!["addon2/data/AI/DemonicUnits.xml".to_string()]
            );
        } else {
            assert!(
                data.missing.is_empty(),
                "{}: {:?}",
                product.name(),
                data.missing
            );
        }

        let categories = data.categories.as_ref().unwrap();
        let expected: [(&str, usize, Vec<u16>); 6] = [
            ("Catapults", 3, vec![79, 91, 106]),
            ("Rider", 4, vec![71, 72, 86, 98]),
            ("Healer", 1, vec![76]),
            ("Mage", 2, vec![97, 99]),
            ("Airborn", 5, vec![73, 88, 93, 101, 102]),
            ("Ranged", 8, vec![70, 72, 75, 84, 89, 92, 97, 99]),
        ];
        assert_eq!(categories.categories.len(), expected.len());
        for (index, (name, count, ids)) in expected.iter().enumerate() {
            let category = &categories.categories[index];
            assert_eq!(&category.name, name);
            assert_eq!(category.units.len(), *count);
            assert_eq!(&category.units, ids);
        }
        // The file spells the category in the plural; the engine's name is `Catapult`.
        assert!(categories.get("Catapults").is_some());
        assert!(categories.get("Catapult").is_none());
        assert!(categories.unknown.is_empty());

        let groups = data.groups.as_ref().unwrap();
        let names: Vec<&str> = groups.templates.iter().map(|t| t.name.as_str()).collect();
        assert_eq!(
            names,
            vec![
                "Random",
                "Standard",
                "Defend",
                "BuildingDestroyer",
                "FlyerOnly",
                "RiderOnly",
                "LongRange"
            ]
        );
        let standard = groups.template("Standard").unwrap();
        let rows: Vec<(&str, u32)> = standard
            .members
            .iter()
            .map(|m| (m.category.as_str(), m.percent))
            .collect();
        assert_eq!(
            rows,
            vec![
                ("Healer", 1),
                ("Catapult", 10),
                ("Mage", 10),
                ("Airborn", 10),
                ("Ranged", 30),
                ("Random", 0)
            ]
        );
        assert!(standard.members.last().unwrap().is_random());
        assert!(!standard.members.iter().any(|m| m.is_stop()));
        let flyers = groups.template("FlyerOnly").unwrap();
        assert_eq!(flyers.members.len(), 2);
        assert_eq!(flyers.members[0].percent, 100);
        assert!(flyers.members[1].is_stop());
        assert_eq!(
            groups.template("RiderOnly").unwrap().members[0].category,
            "Rider"
        );
        assert_eq!(groups.template("LongRange").unwrap().members[0].percent, 50);
        assert_eq!(
            groups
                .templates
                .iter()
                .filter(|t| t.is_raid_template())
                .count(),
            5
        );
        assert!(groups.unknown.is_empty());

        let blacklist = data.blacklist.as_ref().unwrap();
        assert_eq!(blacklist.ids, vec![186, 185, 202]);
        assert!(blacklist.contains(202));
        assert!(!blacklist.contains(201));
        assert!(blacklist.unknown.is_empty());

        let combat = data.combat_values.as_ref().unwrap();
        let measured: [(CombatValue, f32); 18] = [
            (CombatValue::StickinessTarget, 0.5),
            (CombatValue::BasepointDistancePlayer, 35.0),
            (CombatValue::BasepointDistanceCreep, 60.0),
            (CombatValue::MaxPathlengthPlayer, 35.0),
            (CombatValue::MaxPathlengthAi, 80.0),
            (CombatValue::MaxPathlengthCreep, 80.0),
            (CombatValue::MaxDistanceThirdPersonAvatar, 6.0),
            (CombatValue::Hearrange, 10.0),
            (CombatValue::VisrangeUnit, 20.0),
            (CombatValue::VisrangeTower, 25.0),
            (CombatValue::VisrangeCatapult, 35.0),
            (CombatValue::RankFactorMelee, 0.49),
            (CombatValue::RankFactorRanged, 0.5),
            (CombatValue::RankFactorStaff, 1.0),
            (CombatValue::RankFactorPositiveSpell, 1.0),
            (CombatValue::RankFactorNegativeSpell, 0.25),
            (CombatValue::RankFactorAgainstBuildingNotCatapult, 0.5),
            (CombatValue::RankFactorCatapultAgainstUnit, 0.5),
        ];
        for (index, (value, expected)) in measured.iter().enumerate() {
            assert_eq!(value.index(), index);
            assert_eq!(
                combat.get(*value),
                *expected,
                "{}: {}",
                product.name(),
                value.name()
            );
            assert_eq!(value.global(), COMBAT_VALUES_GLOBAL + 4 * index as u32);
        }
        assert_eq!(combat.values(), &measured.map(|(_, value)| value));
        assert_eq!(
            combat.avatar_third_person,
            AvatarThirdPerson::RestrictedWalkRadius
        );
        assert_eq!(combat.avatar_third_person.code(), 3);
        assert!(combat.unknown.is_empty());
    }
}

#[test]
fn the_three_installs_ship_the_same_ai_data() {
    let (Some(gold), Some(fid), Some(dotp)) = (
        open(Product::Gold),
        open(Product::FaithInDestiny),
        open(Product::DemonsOfThePast),
    ) else {
        return;
    };
    let gold = AiData::from_mount(&gold).unwrap();
    let fid = AiData::from_mount(&fid).unwrap();
    let dotp = AiData::from_mount(&dotp).unwrap();
    for faction in [
        Faction::Realm,
        Faction::Clan,
        Faction::Pact,
        Faction::Undead,
        Faction::Shaikan,
        Faction::Beast,
    ] {
        assert_eq!(gold.roster(faction), fid.roster(faction), "FiD {faction:?}");
        assert_eq!(
            gold.roster(faction),
            dotp.roster(faction),
            "DotP {faction:?}"
        );
    }
    assert_eq!(fid.roster(Faction::Demonic), dotp.roster(Faction::Demonic));
    assert_eq!(gold.groups, fid.groups);
    assert_eq!(gold.groups, dotp.groups);
    assert_eq!(gold.categories, fid.categories);
    assert_eq!(gold.blacklist, fid.blacklist);
    assert_eq!(gold.combat_values, fid.combat_values);
    assert_eq!(gold.combat_values, dotp.combat_values);
}

#[test]
fn the_clan_parameter_table_needs_no_file() {
    // The one table the crate ships instead of reading (SF2-AI-PARAMS, `src: 0x00A49AD0`).
    assert_eq!(CLAN_PARAMETERS.len(), 10);
    let ids: Vec<u8> = CLAN_PARAMETERS.iter().map(|row| row.id).collect();
    assert_eq!(ids, (0..10).collect::<Vec<u8>>());
    let defaults: Vec<u32> = CLAN_PARAMETERS.iter().map(|row| row.default).collect();
    assert_eq!(defaults, vec![1, 5, 100, 50, 5, 0, 30, 2, 30, 0]);
    for parameter in ClanParameter::ALL {
        assert_eq!(parameter.row().unwrap().parameter, parameter);
        assert_eq!(
            parameter.default_value(),
            CLAN_PARAMETERS[parameter.index()].default
        );
    }
}
