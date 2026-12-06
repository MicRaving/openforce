// SPDX-License-Identifier: GPL-3.0-or-later
//! Corpus test: the database layer stacks of the three installs and the faction table over them
//! (`docs/spec/SF2-PRODUCTS.md`). The numbers are the ones lane sf2addons measured with its own
//! probes (`REPORT.md` 2.1/2.2). Each product is skipped when its install is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;

use sf2_data::factions::{self, Faction, Rosters};
use sf2_data::layers::LayerStack;
use sf2_pak::{Installs, Layer, Product};

/// The chunks the probe's census leaves out of its 8,890 / 9,559 / 11,791 totals: the race table
/// (re-listed whole by every layer), the two building chunks and the resources chunk.
const NOT_IN_CENSUS: [u16; 4] = [9004, 9007, 9008, 9015];

fn stack(product: Product) -> Option<LayerStack> {
    let installs = Installs::from_env();
    if installs.root(product).is_none() {
        eprintln!("skipped: {} is not installed", product.name());
        return None;
    }
    let mount = installs.open(product).unwrap();
    Some(LayerStack::from_mount(&mount).unwrap())
}

fn census_len(stack: &LayerStack) -> usize {
    stack
        .iter()
        .filter(|r| !NOT_IN_CENSUS.contains(&r.chunk))
        .count()
}

#[test]
fn the_gold_stack_is_base_plus_addon1_with_no_overrides() {
    let Some(gold) = stack(Product::Gold) else {
        return;
    };
    assert_eq!(
        gold.layers().collect::<Vec<_>>(),
        [Layer::Base, Layer::Addon1]
    );
    assert_eq!(census_len(&gold), 8_890, "6,269 base + 2,621 addon1");
    assert_eq!(gold.within_layer_duplicates(), 0);
    assert_eq!(gold.unkeyed_records(), 0);
    // addon1 re-lists nothing that is keyed, except the race table (chunk 9004), which every
    // layer carries whole.
    let overrides: Vec<_> = gold
        .overrides()
        .iter()
        .filter(|o| !NOT_IN_CENSUS.contains(&o.chunk))
        .collect();
    assert!(overrides.is_empty(), "{overrides:?}");
    assert_eq!(gold.changed_overrides().count(), 0);
    assert!(gold.survival().is_none());
}

#[test]
fn faith_in_destiny_addon2_overrides_297_records() {
    let Some(fid) = stack(Product::FaithInDestiny) else {
        return;
    };
    assert_eq!(
        fid.layers().collect::<Vec<_>>(),
        [Layer::Base, Layer::Addon1, Layer::Addon2, Layer::Dlc]
    );
    assert_eq!(census_len(&fid), 9_559);
    // Three item ids are listed twice inside addon2's own file (the later copy wins, as in a map).
    assert_eq!(
        fid.duplicate_keys(),
        [
            (9001, 108, Layer::Addon2),
            (9001, 393, Layer::Addon2),
            (9001, 893, Layer::Addon2)
        ]
    );
    assert_eq!(fid.unkeyed_records(), 0);

    let census = |o: &&sf2_data::layers::Override| !NOT_IN_CENSUS.contains(&o.chunk);
    let by_addon2: Vec<_> = fid
        .overrides()
        .iter()
        .filter(census)
        .filter(|o| o.to == Layer::Addon2)
        .collect();
    let changed: Vec<_> = by_addon2.iter().filter(|o| o.changed).collect();
    let mut by_chunk: BTreeMap<u16, usize> = BTreeMap::new();
    for o in &changed {
        *by_chunk.entry(o.chunk).or_default() += 1;
    }
    eprintln!(
        "addon2: {} re-listed, changed by chunk {by_chunk:?}",
        by_addon2.len()
    );
    // 2,020 distinct ids are listed again, 294 of them with changed content. The three item ids
    // that addon2 lists twice in its own file are three more repeats: the probe's 297 is
    // 294 + 3, and its 1,726 "re-listed unchanged" are the 1,726 left of the 2,020.
    assert_eq!(by_addon2.len(), 2_020);
    assert_eq!(by_addon2.len() - changed.len(), 1_726);
    assert_eq!(changed.len(), 294);
    assert_eq!(changed.len() + fid.duplicate_keys().len(), 297);
    assert_eq!(by_chunk.get(&9027), Some(&119), "skills");
    assert_eq!(by_chunk.get(&9002), Some(&58), "spells");
    assert_eq!(by_chunk.get(&9030), Some(&79), "generic items");
    assert_eq!(by_chunk.get(&9029), Some(&13), "player templates");
    assert_eq!(by_chunk.get(&9049), Some(&8), "heroes");
    // Items: 17 against the earlier layers; the second copy of the three duplicate ids returns
    // to the earlier content, so the net change against Gold is 14 (next test).
    assert_eq!(by_chunk.get(&9001), Some(&17), "items");
    assert_eq!(by_chunk.len(), 6);

    // The net change of the whole FiD stack against Gold: 293 records (skills 119, spells 58,
    // generic items 79, items 14, templates 13, heroes 8, quests 2), 669 records new.
    if let Some(gold) = stack(Product::Gold) {
        let mut net: BTreeMap<u16, usize> = BTreeMap::new();
        let mut only_fid = 0;
        for r in fid.iter().filter(|r| !NOT_IN_CENSUS.contains(&r.chunk)) {
            match gold.get(r.chunk, r.id) {
                None => only_fid += 1,
                Some(g) if g.record.fields != r.record.fields => {
                    *net.entry(r.chunk).or_default() += 1;
                }
                Some(_) => {}
            }
        }
        assert_eq!(only_fid, 669);
        assert_eq!(net.values().sum::<usize>(), 293, "{net:?}");
        assert_eq!(net.get(&9001), Some(&14));
        assert_eq!(net.get(&9025), Some(&2));
    }

    // The dlc layer changes exactly one more record.
    assert_eq!(
        fid.overrides()
            .iter()
            .filter(census)
            .filter(|o| o.to == Layer::Dlc && o.changed)
            .count(),
        1
    );

    // A changed record carries its origin: the winning copy is addon2's, the id was introduced
    // by the base (or addon1) and both layers list it.
    let first = changed.first().unwrap();
    let r = fid.get(first.chunk, first.id).unwrap();
    assert!(r.changed && r.origin >= Layer::Addon2);
    assert!(r.listed_in.contains(Layer::Addon2) && r.listed_in.len() >= 2);
    assert!(r.introduced < Layer::Addon2);
}

#[test]
fn the_dotp_stack_is_a_superset_that_differs_from_gold_in_299_records() {
    let (Some(dotp), Some(gold)) = (stack(Product::DemonsOfThePast), stack(Product::Gold)) else {
        return;
    };
    assert_eq!(dotp.layers().count(), 5);
    assert_eq!(census_len(&dotp), 11_791);
    assert_eq!(
        dotp.within_layer_duplicates(),
        3,
        "the same three addon2 items"
    );

    let mut differing = 0;
    let mut missing = 0;
    for g in gold.iter().filter(|r| !NOT_IN_CENSUS.contains(&r.chunk)) {
        match dotp.get(g.chunk, g.id) {
            None => missing += 1,
            Some(d)
                if d.record.version != g.record.version || d.record.fields != g.record.fields =>
            {
                differing += 1;
            }
            Some(_) => {}
        }
    }
    assert_eq!(missing, 0, "every Gold record exists in the DotP stack");
    assert_eq!(differing, 299);
}

#[test]
fn survival_is_a_second_namespace() {
    let Some(dotp) = stack(Product::DemonsOfThePast) else {
        return;
    };
    let survival = dotp.survival().expect("addon3 carries Survival.cff");
    let units = survival.records(9006).unwrap();
    assert_eq!(units.len(), 84);
    // Every survival unit id also exists in the main table; 51 are identical, 33 differ.
    let mut identical = 0;
    let mut differ = 0;
    for unit in units {
        let id = sf2_data::layers::record_key(9006, unit).unwrap();
        let main = dotp.get(9006, id).expect("the id exists in the main table");
        if main.record.fields == unit.fields {
            identical += 1;
        } else {
            differ += 1;
        }
        assert_eq!(dotp.survival_get(9006, id).unwrap().fields, unit.fields);
    }
    assert_eq!((identical, differ), (51, 33));
    // Merging was refused: the main 9006 table still has its own 116 rows.
    assert_eq!(dotp.chunk_len(9006), 116);
}

#[test]
fn the_race_table_grows_by_three_in_addon2() {
    let Some(dotp) = stack(Product::DemonsOfThePast) else {
        return;
    };
    let races = factions::races(&dotp);
    assert_eq!(races.len(), 42);
    assert_eq!(
        races.iter().filter(|r| r.introduced == Layer::Base).count(),
        39
    );
    let late: Vec<u32> = races
        .iter()
        .filter(|r| r.introduced == Layer::Addon2)
        .map(|r| r.id)
        .collect();
    assert_eq!(late, [50, 51, 52]);
    assert_eq!(races.iter().map(|r| r.id).max(), Some(52));
}

#[test]
fn the_faction_rosters_match_the_measured_counts() {
    let Some(dotp) = stack(Product::DemonsOfThePast) else {
        return;
    };
    let rosters = Rosters::build(&dotp);
    let from = |f: Faction, l: Layer| rosters.get(f).map_or(0, |r| r.units_from(l));
    eprintln!(
        "units: {:?}",
        Faction::ALL
            .iter()
            .map(|f| (
                f.info().class,
                rosters.unit_count(*f),
                rosters.building_count(*f)
            ))
            .collect::<Vec<_>>()
    );
    // The base table: Realm 13, Clans 13, Pact 13, Undead 7, Beast 7, Demon 6.
    assert_eq!(from(Faction::Realm, Layer::Base), 13);
    assert_eq!(from(Faction::Clan, Layer::Base), 13);
    assert_eq!(from(Faction::Pact, Layer::Base), 13);
    assert_eq!(from(Faction::Undead, Layer::Base), 7);
    assert_eq!(from(Faction::Beast, Layer::Base), 7);
    assert_eq!(from(Faction::Demon, Layer::Base), 6);
    // addon2 adds one Realm and one Clans row beside the new rosters.
    assert_eq!(from(Faction::Realm, Layer::Addon2), 1);
    assert_eq!(from(Faction::Clan, Layer::Addon2), 1);
    // Shaikan: 23 rows carry the class string.
    assert_eq!(from(Faction::Shaikan, Layer::Addon1), 23);
    // Demonic: 9 units and 7 buildings; Bharatvanshi: 6 units.
    assert_eq!(rosters.unit_count(Faction::Demonic), 9);
    assert_eq!(rosters.building_count(Faction::Demonic), 7);
    assert_eq!(rosters.unit_count(Faction::Bharatvanshi), 6);
    assert_eq!(from(Faction::Demonic, Layer::Addon2), 9);
    // Only the base introduces undead and the neutral rosters.
    assert_eq!(rosters.unit_count(Faction::Undead), 7);
    // `!DO NOT PLACE` rows are kept apart, not dropped: 8 in the base, 8 in addon1.
    let do_not_place = rosters
        .unplaced
        .iter()
        .filter(|r| r.class == "!DO NOT PLACE")
        .count();
    assert_eq!(do_not_place, 16);
    // Every race id a roster row carries is one of the 0-52 of the race table.
    for faction in Faction::ALL {
        assert!(
            rosters.races(faction).iter().all(|r| *r <= 52),
            "{faction:?}"
        );
    }
    assert!(rosters.races(Faction::Demonic).contains(&50));
}

#[test]
fn the_survival_rosters_are_their_own() {
    let Some(dotp) = stack(Product::DemonsOfThePast) else {
        return;
    };
    let rosters = Rosters::build_survival(&dotp).unwrap();
    // Survival uses Realm, Shaikan, Pact, Clans and Nameless; Undead is not in it.
    assert_eq!(rosters.unit_count(Faction::Realm), 13);
    assert_eq!(rosters.unit_count(Faction::Clan), 13);
    assert_eq!(rosters.unit_count(Faction::Pact), 12);
    assert_eq!(rosters.unit_count(Faction::Shaikan), 23);
    assert_eq!(rosters.unit_count(Faction::Demonic), 9);
    assert_eq!(rosters.unit_count(Faction::Bharatvanshi), 6);
    assert_eq!(rosters.unit_count(Faction::Undead), 0);
    assert_eq!(rosters.unplaced.len(), 8);
}

#[test]
fn the_computer_players_unit_lists_name_roster_units() {
    let installs = Installs::from_env();
    let Some(root) = installs.root(Product::DemonsOfThePast) else {
        eprintln!("skipped: DotP is not installed");
        return;
    };
    let mount = installs.open(Product::DemonsOfThePast).unwrap();
    let dotp = LayerStack::from_mount(&mount).unwrap();
    let rosters = Rosters::build(&dotp);
    let _ = root;
    for faction in Faction::ALL {
        let Some(path) = faction.info().ai_units else {
            continue;
        };
        let xml = String::from_utf8(mount.read(path).unwrap()).unwrap();
        let ids: Vec<u32> = xml
            .split("Id=\"")
            .skip(1)
            .filter_map(|s| s.split('"').next()?.parse().ok())
            .collect();
        assert!(!ids.is_empty(), "{path}");
        // A list may name ids the table no longer has (the five scaled Clans variants 109-113),
        // but a row it does name is never another faction's.
        let roster: Vec<u32> = rosters
            .get(faction)
            .unwrap()
            .units
            .iter()
            .map(|r| r.id)
            .collect();
        let own: Vec<u32> = roster
            .iter()
            .copied()
            .chain(rosters.unplaced.iter().map(|r| r.id))
            .collect();
        let mut resolved = 0;
        for id in &ids {
            if dotp.get(9006, *id).is_some() {
                resolved += 1;
                assert!(own.contains(id), "{path}: unit {id} is another faction's");
            }
        }
        assert!(resolved > 0, "{path}");
        if faction == Faction::Demonic {
            let mut sorted = roster.clone();
            sorted.sort_unstable();
            assert_eq!(ids, sorted, "the nine Nameless units are the AI list");
        }
    }
}
