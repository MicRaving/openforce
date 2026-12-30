// SPDX-License-Identifier: GPL-3.0-or-later
//! A village changes hands: which figures follow it (SCRIPT-01-62, SCRIPT-01-71).
//!
//! The engine's hand-over handler `0x006D8B00` writes the owner of the building in both tables
//! and then, of the building's figure list, moves **exactly the figure with the tower's flag
//! 0x20000** (`0x006B6D80` writes its owner word); the walk stops at the first one and every
//! other worker or village figure keeps its owner. That is the whole crew re-derivation - the
//! older note that "the village's neutral orks join when their hut changes hands" was refuted by
//! the handler's body (SCRIPT-01-71): the Skerg village's orks are map-placed clan-8 figures
//! (units 781/1535, race 193, a civilian orc race the player's race regards as friendly, +100),
//! members of no hut's crew list, and no shipped script gives them away (P102 `n0.lua` hands over
//! seven buildings only; `ChangeFigureOwner` is the action for figures, `GdsActions.lua:186`).
//!
//! The tests below change a village's hands on the campaign map that ships a neutral village and
//! check both sides of the rule: the orks keep their owner and their fights stay the race's,
//! while a handed-over tower's archer follows its tower and nothing else about it moves.
//!
//! Corpus-backed (chunk `0x0B` buildings, chunk `0x0C` figures, `GameData.cff`);
//! `SPELLFORCE_INSTALL` / `SPELLFORCE_CORPUS`, skipped when either is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::figure::{figure_flags, Figure};
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::{construction::tower_unit, RtsCatalog};
use sf_game::units::UnitCatalog;
use sf_game::{BattleRules, Cell, MapGrid, World};

/// The seven cells the unit's hand-over names in `script/P102/n0.lua:168-175` - these are the
/// buildings' own cells in the map's chunk `0x0B` (the shipped names match them exactly).
const SKERG_HUTS: [Cell; 7] = [
    Cell::new(360, 113),
    Cell::new(360, 106),
    Cell::new(352, 109),
    Cell::new(353, 114),
    Cell::new(363, 122),
    Cell::new(353, 125),
    Cell::new(352, 145),
];

/// The orc work buildings of the Skerg village (chunk `0x0B` kinds), in [`SKERG_HUTS`] order:
/// 0x3A, 0x3D, 0x3F, 0x45, 0x89, 0x46, 0x41. None is a tower kind (`tower_unit` /
/// `0x006C71B0`), so the engine's hand-over finds no figure of theirs to move.
const SKERG_KINDS: [u8; 7] = [0x3A, 0x3D, 0x3F, 0x45, 0x89, 0x46, 0x41];

/// Frostfall's orc settlement: the two fire towers (kind `0x47`, shooter unit 1167) the unit's
/// hand-over names at `script/P104/n0.lua:617-618`.
const FROSTFALL_FIRE_TOWERS: [Cell; 2] = [Cell::new(386, 132), Cell::new(389, 162)];

struct Scene {
    world: World,
    rules: BattleRules,
}

fn scene(map: &str) -> Option<Scene> {
    let install = common::install_root()?;
    let path = common::corpus_map(map)?;
    let doc = sf_map::MapDocument::load(&path).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(&install));
    world.handlers.spells = sf_game::spells::SpellCatalog::from_database(&db);
    let rules = BattleRules::from_database(&db);
    world.set_battle_rules(rules.clone());
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.init_rts(
        &doc,
        Some(Arc::new(RtsCatalog::from_database(&db))),
        Some(Arc::new(FootprintCatalog::from_database(&db))),
    );
    let units = Arc::new(UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    Some(Scene { world, rules })
}

/// The player's human figure for the relation tests (race 1; the tests read relations, they do
/// not fight).
fn player_figure() -> Figure {
    Figure {
        owner: 1,
        race: 1,
        ..Figure::default()
    }
}

fn building_owner(world: &World, cell: Cell) -> Option<u16> {
    world
        .rts
        .records
        .values()
        .find(|r| r.cell == cell)
        .map(|r| r.owner)
        .or_else(|| {
            world
                .buildings
                .iter()
                .find(|(_, b)| b.cell == cell)
                .map(|(_, b)| b.owner)
        })
}

fn building_index(world: &World, cell: Cell) -> u16 {
    world
        .rts
        .records
        .iter()
        .find(|(_, r)| r.cell == cell)
        .map(|(i, _)| *i)
        .expect("the map's building record")
}

/// The Skerg village's orks: the map's clan-8 figures standing in the village (units 781 and
/// 1535), by slot. No hut's crew list names them (the map's unit record carries no building
/// link and no script hires them), so `building` is 0 on every one of them.
fn skerg_orks(world: &World) -> Vec<u16> {
    world
        .figures()
        .filter(|(_, f)| {
            f.clan == 8
                && f.cell.x.abs_diff(355) <= 10
                && f.cell.y.abs_diff(118) <= 12
                && f.building == 0
        })
        .map(|(slot, _)| slot)
        .collect()
}

/// A village's hand-over changes the huts' owner and nothing about the village's orks: no owner,
/// no fight, no job, no flag moves (0x006D8B00 walks the crew list for the tower flag only).
#[test]
fn the_skerg_village_changes_hands_and_its_orks_keep_their_owner_and_their_friendship() {
    let Some(Scene { mut world, rules }) = scene("map/campaign2/P102_Stormcleaver_Rocks.map")
    else {
        eprintln!("skipped: install or corpus absent");
        return;
    };
    let orks = skerg_orks(&world);
    assert_eq!(orks.len(), 7, "the Skerg village holds seven clan-8 orks");
    for &slot in &orks {
        let ork = world.figure(slot).unwrap();
        assert_eq!(ork.owner, 0, "the village starts neutral");
        assert_eq!(ork.race, 193, "the villagers are the civilian orc race");
    }
    for (cell, kind) in SKERG_HUTS.into_iter().zip(SKERG_KINDS) {
        assert_eq!(
            building_owner(&world, cell),
            Some(0),
            "hut {cell:?} starts neutral"
        );
        assert_eq!(
            world.rts.records[&building_index(&world, cell)].kind,
            kind,
            "hut {cell:?} is the map's building"
        );
        assert!(
            tower_unit(kind).is_none(),
            "hut {cell:?} is a work building (kind {kind:#04x}), not a tower"
        );
    }
    // The orks' fights before the hand-over: race 193's faction is friendly to the player's
    // (relation +100), so neither side treats the other as an enemy.
    let player = player_figure();
    let before: Vec<Figure> = orks
        .iter()
        .map(|&s| world.figure(s).unwrap().clone())
        .collect();
    for ork in &before {
        assert!(
            !rules.hostile(&player, ork, |_| None, |o| world.clan_of(o)),
            "the villagers are not the player's enemies"
        );
        assert!(
            !rules.hostile(ork, &player, |_| None, |o| world.clan_of(o)),
            "and the player is not theirs"
        );
    }

    // The hand-over: the seven huts go to the player.
    for cell in SKERG_HUTS {
        assert!(
            world.change_building_owner(cell, 1),
            "the hut at {cell:?} changes hands"
        );
        assert_eq!(building_owner(&world, cell), Some(1));
    }

    // The orks keep owner 0 - no figure of a hut's crew list carries the tower flag, and these
    // seven are members of no crew list at all (SCRIPT-01-71).
    assert_eq!(
        skerg_orks(&world),
        orks,
        "the same seven figures, still alive"
    );
    for (slot, before) in orks.iter().zip(&before) {
        let after = world.figure(*slot).unwrap();
        assert_eq!(
            after.owner, 0,
            "the village's orks keep owner 0 after the hand-over"
        );
        assert_eq!(
            after, before,
            "the hand-over changes nothing about the ork: {after:?}"
        );
        assert!(
            !rules.hostile(&player, after, |_| None, |o| world.clan_of(o)),
            "and its fights stay the race's"
        );
        assert!(!rules.hostile(after, &player, |_| None, |o| world.clan_of(o)));
    }
    // The village's scripted speaker (npc 5533) keeps its owner too.
    assert!(world
        .figures()
        .filter(|(_, f)| f.npc_id == 5533)
        .all(|(_, f)| f.owner == 0));
}

/// A fallen building refuses the hand-over: `0x006D8B00` tests the owner word (not -1) and the
/// life word (+0x11, not 0) before it writes anything, and a fallen record stays in the table
/// until its teardown.
#[test]
fn a_fallen_hut_refuses_the_hand_over() {
    let Some(Scene { mut world, .. }) = scene("map/campaign2/P102_Stormcleaver_Rocks.map") else {
        eprintln!("skipped: install or corpus absent");
        return;
    };
    let cell = SKERG_HUTS[2];
    let index = building_index(&world, cell);
    let owner = world.rts.records[&index].owner;
    // The fall (0x006D85E0 / RTS-01-32) keeps the owner word in both tables until the teardown
    // (RTS-01-105); the life word is 0.
    world.rts.records.get_mut(&index).unwrap().health = 0;
    assert!(
        !world.change_building_owner(cell, 1),
        "the engine refuses a building whose life is 0 (and one whose owner word is -1)"
    );
    assert_eq!(
        world.rts.records[&index].owner, owner,
        "the ruin does not change hands"
    );
}

/// A handed-over tower's archer follows its tower - and nothing else about it moves: the handler
/// writes the owner word only (0x006B6D80), so race, clan, job and hate stay, and the fight
/// relation stays the race's (`GdsActions.lua:186-199`: an owner change does not change a
/// figure's faction - "an evil orc stays an evil orc"). The village's other figures and the
/// neighbouring tower keep their owner.
#[test]
fn a_handed_over_fire_tower_takes_its_orc_archer_and_no_other_figure() {
    let Some(Scene { mut world, rules }) = scene("map/campaign2/P104_Frostfall.map") else {
        eprintln!("skipped: install or corpus absent");
        return;
    };
    let tower = building_index(&world, FROSTFALL_FIRE_TOWERS[0]);
    let neighbour = building_index(&world, FROSTFALL_FIRE_TOWERS[1]);
    assert_eq!(world.rts.records[&tower].kind, 0x47, "the orc fire tower");
    assert_eq!(world.rts.records[&tower].owner, 0, "it starts neutral");
    let archer = world
        .tower_crew(tower)
        .expect("a complete tower carries its shooter");
    let other = world
        .tower_crew(neighbour)
        .expect("the neighbouring tower too");
    assert_eq!(
        world.figure(archer).unwrap().unit_id,
        1167,
        "the fire tower's orc"
    );
    assert_eq!(world.figure(archer).unwrap().owner, 0);
    assert_eq!(world.figure(other).unwrap().owner, 0);
    let before = world.figure(archer).unwrap().clone();
    let player = player_figure();
    let fight_before = rules.hostile(&player, &before, |_| None, |o| world.clan_of(o));
    assert!(
        fight_before,
        "the orc archer is the human player's enemy by its race"
    );
    // The village's plain figures keep their owner and state whatever the hand-over does.
    let plain: Vec<(u16, Figure)> = world
        .figures()
        .filter(|(_, f)| !f.has_flag(figure_flags::TOWER) && f.building == 0)
        .map(|(s, f)| (s, f.clone()))
        .collect();
    assert!(!plain.is_empty(), "the map has plain village figures");

    assert!(world.change_building_owner(FROSTFALL_FIRE_TOWERS[0], 1));
    assert_eq!(building_owner(&world, FROSTFALL_FIRE_TOWERS[0]), Some(1));
    let after = world.figure(archer).unwrap();
    assert_eq!(after.owner, 1, "the archer follows its tower (0x006B6D80)");
    assert_eq!(
        Figure {
            owner: 0,
            ..after.clone()
        },
        before,
        "only the owner word moved: race, clan, job and hate stay"
    );
    assert_eq!(
        rules.hostile(&player, after, |_| None, |o| world.clan_of(o)),
        fight_before,
        "the hand-over does not change the archer's faction (GdsActions.lua:199)"
    );
    assert_eq!(
        world.figure(other).unwrap().owner,
        0,
        "the neighbouring tower's archer did not change hands"
    );
    for (slot, before) in plain {
        if slot == archer || slot == other {
            continue;
        }
        assert_eq!(
            world.figure(slot).unwrap(),
            &before,
            "a plain figure of the village keeps its owner and state"
        );
    }
}
