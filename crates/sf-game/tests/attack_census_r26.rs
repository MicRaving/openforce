// SPDX-License-Identifier: GPL-3.0-or-later
//! Round 26 (fistfix26b): which of the units a player can own may attack, with a **plain** right
//! click, which of the races that stand on the campaign maps.
//!
//! The rule (`RTS-01-127`): a figure target passes the validator `0x006F85B2` when
//! `0x006FE7B9` calls it hostile - two set owners of different clans, else the faction relation of
//! the two figures' **own** race bytes (`0x0069B230`; a master's for a charmed figure) is below 0.
//! An owner change leaves the race byte alone (`0x006FCB0F`). The attack **cursor** asks the same
//! of **race 0** against the target (`0x006FE888`), so the targets a player is offered an attack on
//! are exactly the races race 0 is hostile to. A computer seat's figure has a set owner and
//! another clan, so no pair with one is ever refused; what is counted here is owner 0.
//!
//! Headless; skips without install/corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{corpus_map, install_root};
use sf_game::heroes::HeroCatalog;
use sf_game::rts::catalog::{SIEGE_CREATURES, SWARM_CREATURES, TITAN_CREATURES};
use sf_game::rts::RtsCatalog;
use sf_game::units::UnitCatalog;
use sf_game::BattleRules;

/// The figures the shipped scripts hand to a player (`ChangeFigureOwner`, which always sets the
/// player): the npc ids of every such call under `script/`, read once (lane fistfix26b). Their
/// races come from the campaign maps' placements and from the two lists below.
const GIVEN_NPCS: &[(u32, u32)] = &[
    (1366, 1375),
    (1930, 1932),
    (1958, 1964),
    (2086, 2091),
    (2095, 2096),
    (2480, 2480),
    (3031, 3031),
    (3074, 3079),
    (3165, 3179),
    (3433, 3433),
    (4354, 4363),
    (5567, 5568),
    (5581, 5581),
    (5615, 5632),
    (5679, 5693),
    (5772, 5776),
    (5895, 5919),
    (5994, 5996),
    (6004, 6007),
    (6020, 6021),
    (6028, 6029),
    (6198, 6199),
    (6396, 6400),
    (6546, 6547),
    (6807, 6816),
    (6948, 6948),
    (7105, 7105),
    (8397, 8400),
    (8410, 8412),
    (8437, 8437),
    (8439, 8440),
    (8576, 8576),
    (8591, 8591),
    (8598, 8598),
    (8694, 8694),
    (9301, 9302),
    (9307, 9310),
    (9326, 9328),
    (9664, 9666),
    (9753, 9758),
    (9811, 9812),
    (9982, 9986),
    (10062, 10077),
    (10106, 10106),
    (10286, 10286),
    (10358, 10361),
    (10513, 10513),
    (10762, 10763),
    (10767, 10770),
    (11070, 11070),
    (11147, 11147),
    (11154, 11154),
    (11167, 11168),
    (11596, 11596),
    (11648, 11648),
    (11745, 11753),
    (11770, 11772),
    (11923, 11925),
];
/// The race a handed figure has **while the player owns it**, where its script sets one with
/// `ChangeRace` (read per npc script, lane fistfix26b); every other handed figure keeps its
/// placement's unit race. `ChangeOwner` (`0x006FCB0F`) and `ChangeUnit` (`0x00700C45`) leave the
/// race byte alone. `(first npc, last npc, race)`; two rows for one range mean the scripts set
/// either, so both are counted.
const HANDOVER_RACES: &[(u32, u32, u8)] = &[
    (1366, 1375, 144),
    (2480, 2480, 175),
    (4354, 4363, 182),
    (4354, 4363, 185),
    (6198, 6199, 0),
    (6396, 6400, 135),
    (6546, 6547, 0),
    (8410, 8410, 1),
    (8437, 8440, 1),
    (9301, 9302, 148),
    (9307, 9310, 148),
    (9326, 9328, 0),
    (9664, 9666, 0),
    (9753, 9758, 139),
    (9812, 9812, 148),
    (9982, 9986, 185),
    (10106, 10106, 185),
    (10513, 10513, 4),
    (11147, 11147, 185),
    (11154, 11154, 185),
];

fn given(npc: u32) -> bool {
    GIVEN_NPCS.iter().any(|&(a, b)| (a..=b).contains(&npc))
}

/// `(unit id, npc id, map name)` of every unit placement of the three campaigns' maps.
fn campaign_placements() -> Option<Vec<(u16, u32, String)>> {
    let mut out = Vec::new();
    let root = corpus_map("map/campaign/000_Greyfell.map")?
        .parent()?
        .parent()?
        .to_path_buf();
    for dir in ["campaign", "campaign2", "campaign3"] {
        let mut files: Vec<_> = std::fs::read_dir(root.join(dir))
            .unwrap()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("map")))
            .collect();
        files.sort();
        for file in files {
            let doc = sf_map::MapDocument::load(&file).unwrap();
            let name = file.file_name().unwrap().to_string_lossy().into_owned();
            for p in &doc.views.objects {
                if !p.is_loader_skipped() {
                    out.push((p.unit_id(), u32::from(p.w4), name.clone()));
                }
            }
        }
    }
    Some(out)
}

/// race -> the kinds of ownable unit that carry it.
fn ownable_races(
    db: &sf_data::Database,
    units: &UnitCatalog,
    placements: &[(u16, u32, String)],
) -> BTreeMap<u8, BTreeSet<&'static str>> {
    let mut own: BTreeMap<u8, BTreeSet<&'static str>> = BTreeMap::new();
    let mut add = |race: u8, kind: &'static str| {
        own.entry(race).or_default().insert(kind);
    };
    add(0, "avatar");
    let heroes = HeroCatalog::from_database(db);
    for item in heroes.items.values().filter(|i| i.is_hero()) {
        if let Some(c) = heroes.creature(item.creo) {
            add(c.race, "hero");
        }
    }
    let rts = RtsCatalog::from_database(db);
    let creature_race = |creo: u16| rts.creatures.get(&creo).map(|c| c.1);
    for &creo in rts.worker_runes.values() {
        add(creature_race(creo).unwrap(), "worker");
    }
    for unit in rts.army.values() {
        if unit.creo_id == 0 {
            // The monument's race rune creature is the body.
            for &creo in rts.worker_runes.values() {
                add(creature_race(creo).unwrap(), "army");
            }
        } else if let Some(race) = creature_race(unit.creo_id) {
            add(race, "army");
        }
    }
    let row_race = |unit: u16| units.unit(unit).filter(|d| d.creo_id != 0).map(|d| d.race);
    let spawned = TITAN_CREATURES
        .iter()
        .flat_map(|&(_, a, b)| [(a, "titan"), (b, "titan")])
        .chain(SWARM_CREATURES.iter().map(|&(_, u)| (u, "swarm")))
        .chain(SIEGE_CREATURES.iter().map(|&(_, u)| (u, "siege")));
    for (unit, kind) in spawned {
        add(row_race(unit).expect("a spawned creature has a race"), kind);
    }
    for (unit, npc, _) in placements {
        if !given(*npc) {
            continue;
        }
        let set: Vec<u8> = HANDOVER_RACES
            .iter()
            .filter(|&&(first, last, _)| (first..=last).contains(npc))
            .map(|&(_, _, race)| race)
            .collect();
        if !set.is_empty() {
            for race in set {
                add(race, "companion");
            }
        } else if let Some(race) = row_race(*unit) {
            add(race, "companion");
        }
    }
    own
}

/// race -> (placements, maps) of the owner-0 figures a plain attack is offered on: not handed to
/// the player, and race 0 is hostile to their race (`0x006FE888`).
fn opponent_races(
    rules: &BattleRules,
    units: &UnitCatalog,
    placements: &[(u16, u32, String)],
) -> BTreeMap<u8, (u32, BTreeSet<String>)> {
    let mut out: BTreeMap<u8, (u32, BTreeSet<String>)> = BTreeMap::new();
    for (unit, npc, map) in placements {
        let Some(def) = units.unit(*unit).filter(|d| d.creo_id != 0) else {
            continue;
        };
        if !given(*npc) && rules.relation(0, def.race) < 0 {
            let e = out.entry(def.race).or_default();
            e.0 += 1;
            e.1.insert(map.clone());
        }
    }
    out
}

/// The opponent races race 133 (the fire elemental) is refused on.
const ELEMENTAL: &[u8] = &[
    100, 101, 102, 103, 104, 105, 107, 109, 110, 111, 112, 113, 114, 115, 116, 117, 118, 119, 121,
    122, 123, 124, 137, 138, 140, 142, 150, 154, 158, 159, 162, 163, 167, 169, 170, 174, 176, 177,
    178, 179, 181, 187, 188, 189, 190, 195, 196, 197, 198, 199, 200, 201, 202, 203, 204, 205, 206,
    207, 208, 211, 213, 214, 218,
];

/// For every ownable race, the opponent races its plain attack order is refused on.
#[test]
fn the_plain_attack_orders_a_players_units_are_refused() {
    let (Some(install), Some(placements)) = (install_root(), campaign_placements()) else {
        println!("skip: install or corpus absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let units = UnitCatalog::from_database(&db);
    let rules = BattleRules::from_database(&db);
    let own = ownable_races(&db, &units, &placements);
    let opponents = opponent_races(&rules, &units, &placements);
    println!(
        "{} opponent races: {:?}",
        opponents.len(),
        opponents
            .iter()
            .map(|(r, (n, m))| (*r, *n, m.len()))
            .collect::<Vec<_>>()
    );
    let mut got = Vec::new();
    for (&race, kinds) in &own {
        let refused: Vec<u8> = opponents
            .keys()
            .copied()
            .filter(|&t| rules.relation(race, t) >= 0)
            .collect();
        let back: Vec<u8> = refused
            .iter()
            .copied()
            .filter(|&t| rules.relation(t, race) < 0)
            .collect();
        println!("own race {race:3} {kinds:?}: refused {refused:?} (of which attack it: {back:?})");
        got.push((race, refused));
    }
    // The player's own forces - the avatar and heroes (race 0), workers, army units, titans,
    // swarms and siege creatures (races 1..=6) - are refused on none. The refusals are script
    // companions': the elves 134/144/192 on four beast races that attack them; 185/191/193 on
    // race 183; and the fire elemental of platform P111 (race 133), neutral to nearly all.
    const BEASTS: &[u8] = &[109, 110, 169, 200];
    let expected: &[(u8, &[u8])] = &[
        (0, &[]),
        (1, &[]),
        (2, &[]),
        (3, &[]),
        (4, &[]),
        (5, &[]),
        (6, &[]),
        (133, ELEMENTAL),
        (134, BEASTS),
        (135, &[]),
        (139, &[]),
        (144, BEASTS),
        (146, &[]),
        (148, &[]),
        (175, &[]),
        (182, &[]),
        (185, &[183]),
        (191, &[183]),
        (192, BEASTS),
        (193, &[183]),
        (210, &[]),
    ];
    assert_eq!(
        opponents.len(),
        64,
        "the opponent races of the campaign maps"
    );
    let got: Vec<(u8, &[u8])> = got.iter().map(|(r, v)| (*r, v.as_slice())).collect();
    assert_eq!(got, expected);
}
