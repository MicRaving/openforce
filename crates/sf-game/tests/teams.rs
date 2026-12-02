// SPDX-License-Identifier: GPL-3.0-or-later
//! The teams' sim proofs (MP-02, brief phase P5): two seats of one clan are never enemies
//! while two of different clans are; the friend test and the aura reach cover a team-mate; a
//! team-mate's building is never razed; the save round-trips the clan map; one changed clan
//! byte moves the world hash. No game data: a flat map, the battle rules from rows.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::battle::BattleRules;
use sf_game::sync::Subsystem;
use sf_game::{Cell, Figure, JobTable, MapGrid, World};

/// The battle rules of two human players: the same race is friendly to itself (the engine's
/// diplomacy of a race to itself is positive), a beast is at war.
fn rules() -> BattleRules {
    BattleRules::from_rows(
        &[(PLAYER, row(1)), (BEAST, row(2))],
        &[((1, 1), 100), ((1, 2), -100), ((2, 1), -100), ((2, 2), 100)],
    )
}

const PLAYER: u8 = 1;
const BEAST: u8 = 4;

fn row(faction: u16) -> sf_game::battle::RaceBattle {
    sf_game::battle::RaceBattle {
        faction,
        vis_day: 20,
        vis_night: 10,
        hear_range: 6,
        aggro_range: 50,
        ..sf_game::battle::RaceBattle::default()
    }
}

fn figure(owner: u16, race: u8, x: u16, y: u16) -> Figure {
    Figure {
        owner,
        race,
        cell: Cell::new(x, y),
        destination: Cell::new(x, y),
        ..Figure::default()
    }
}

fn team_world(clans: &[(u16, u8)]) -> World {
    let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    w.set_battle_rules(rules());
    w.set_free_game(true);
    for (owner, clan) in clans {
        w.set_clan(*owner, *clan);
    }
    w
}

#[test]
fn two_seats_of_one_clan_are_never_enemies_and_two_of_different_clans_are() {
    // Owners 1 and 2 share team byte 1; owner 3 keeps its own (byte 3).
    let w = team_world(&[(1, 1), (2, 1), (3, 3)]);
    let mate_a = figure(1, PLAYER, 10, 10);
    let mate_b = figure(2, PLAYER, 11, 10);
    let enemy = figure(3, PLAYER, 12, 10);
    assert!(
        !w.enemies(&mate_a, &mate_b),
        "a team-mate is never an enemy, whatever the race relation"
    );
    assert!(
        w.enemies(&mate_a, &enemy),
        "a different clan is the enemy test's first arm"
    );
    // The player-vs-player hostility (0x006FE888's shape): the standing gates the same way.
    assert_eq!(
        w.standing_of(1, &mate_b),
        sf_game::battle::Standing::Neutral
    );
    assert_eq!(w.standing_of(1, &enemy), sf_game::battle::Standing::Hostile);
    // The unowned figures keep the neutral side's rules (clan 0xFF).
    let creature = figure(0, BEAST, 13, 10);
    assert!(
        w.enemies(&mate_a, &creature),
        "creatures of a war race are enemies"
    );
}

#[test]
fn the_friend_test_and_the_building_rule_cover_a_team_mate() {
    let mut w = team_world(&[(1, 1), (2, 1)]);
    let a = figure(1, PLAYER, 10, 10);
    let b = figure(2, PLAYER, 11, 10);
    // The friend half (`World::friendly`, 0x006FE953) is pub(crate): its clan clause is
    // covered by the crate's own tests; the integration proof is the enemy test's shape.
    assert!(
        !w.enemies(&a, &b),
        "a team-mate is not an enemy, so the aura pick's first arm lets it through"
    );
    // A building of the team-mate: never razed by the seat's own figures (0x006DA2C0).
    w.rts.records.insert(
        9,
        sf_game::rts::construction::BuildingRecord {
            owner: 2,
            cell: Cell::new(12, 10),
            race: PLAYER,
            kind: 1,
            ..sf_game::rts::construction::BuildingRecord::default()
        },
    );
    let slot = figure_insert(&mut w, &a, 20, 10);
    assert!(
        w.own_building(slot, 9),
        "a team-mate's building is the engine's own"
    );
    // An enemy clan's building is not.
    w.rts.records.insert(
        10,
        sf_game::rts::construction::BuildingRecord {
            owner: 3,
            cell: Cell::new(13, 10),
            race: PLAYER,
            kind: 1,
            ..sf_game::rts::construction::BuildingRecord::default()
        },
    );
    w.set_clan(3, 3);
    assert!(!w.own_building(slot, 10), "an enemy's building is not own");
}

#[test]
fn hostile_player_alive_distinguishes_a_team_mate_from_an_enemy() {
    let mut w = team_world(&[(1, 1), (2, 1), (3, 3)]);
    // The local player's figure 1 and the team-mate's 2 are alive; owner 3 holds none yet.
    w.insert(1, figure(1, PLAYER, 10, 10));
    w.insert(2, figure(2, PLAYER, 11, 10));
    assert!(
        !w.hostile_player_alive(1),
        "the team-mate never blocks the win test"
    );
    w.insert(3, figure(3, PLAYER, 12, 10));
    assert!(
        w.hostile_player_alive(1),
        "an enemy clan's live player blocks the win test (0x0096797A)"
    );
    // The enemy's fall unblocks it.
    w.deal_damage(1, 3, u16::MAX);
    for _ in 0..4 {
        w.step(&mut sf_game::GridPlanner);
    }
    assert!(
        !w.hostile_player_alive(1),
        "the enemy player has no live figure left"
    );
}

#[test]
fn the_save_round_trips_the_clan_map() {
    let mut w = team_world(&[(1, 1), (2, 2), (3, 1)]);
    w.insert(1, figure(1, PLAYER, 10, 10));
    // The AI chunk's own round trip (the clans ride the economy section, MP-02-01):
    // the image the world writes loads back into a fresh world with the same bytes.
    let payload = w.ai_save_payload();
    let mut loaded = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    loaded.set_free_game(true);
    loaded.load_ai(&payload).expect("the AI chunk loads");
    for (owner, clan) in [(1u16, 1u8), (2, 2), (3, 1)] {
        assert_eq!(
            loaded.clan_of(owner),
            clan,
            "owner {owner}'s team byte survives the save"
        );
    }
    // The body colour reads the same byte (RTS-01-139), so a load does not change a figure's
    // look: owner 1's team 1 is variant 1 (`_warm`) before and after.
    assert_eq!(
        loaded.body_colour(1),
        1,
        "the loaded record's clan byte still picks the body variant"
    );
}

/// The body-mesh variant is the player record's clan byte (RTS-01-133/139, 0x0086DFD0): owner 0
/// and owners from 200 answer 0; a seat no lobby wrote is the engine's zeroed record, team 0; a
/// byte past 3 has no registered mesh and the library falls back to 0.
#[test]
fn the_body_colour_is_the_players_clan_byte() {
    let mut w = team_world(&[(1, 0), (2, 1), (3, 2), (4, 3)]);
    for (owner, colour) in [(1u16, 0u8), (2, 1), (3, 2), (4, 3)] {
        assert_eq!(w.body_colour(owner), colour, "owner {owner}'s colour");
        assert_eq!(w.player_clan_byte(owner), colour, "the record byte");
    }
    assert_eq!(
        w.body_colour(5),
        0,
        "a seat no lobby wrote keeps the zeroed record's team 0"
    );
    assert_eq!(w.body_colour(0), 0, "owner 0 draws variant 0");
    assert_eq!(w.body_colour(200), 0, "owner 200 draws variant 0");
    assert_eq!(w.body_colour(u16::MAX), 0, "any owner above 199 draws 0");
    w.set_clan(6, 7);
    assert_eq!(
        w.body_colour(6),
        0,
        "a clan byte past 3 has no mesh variant"
    );
    w.set_clan(2, 3);
    assert_eq!(w.body_colour(2), 3, "the lobby's seat table is the source");
}

#[test]
fn one_changed_clan_byte_moves_the_world_hash() {
    let mut a = team_world(&[(1, 1), (2, 1), (3, 3)]);
    a.insert(1, figure(1, PLAYER, 10, 10));
    a.insert(2, figure(2, PLAYER, 11, 10));
    a.insert(3, figure(3, PLAYER, 12, 10));
    for _ in 0..4 {
        a.step(&mut sf_game::GridPlanner);
    }
    let mut b = team_world(&[(1, 1), (2, 1), (3, 3)]);
    b.insert(1, figure(1, PLAYER, 10, 10));
    b.insert(2, figure(2, PLAYER, 11, 10));
    b.insert(3, figure(3, PLAYER, 12, 10));
    for _ in 0..4 {
        b.step(&mut sf_game::GridPlanner);
    }
    assert_eq!(a.sync_hash(), b.sync_hash(), "identical worlds agree");
    b.set_clan(2, 3); // the team-mate becomes an enemy
    assert_ne!(
        a.sync_hash(),
        b.sync_hash(),
        "the clan bytes are hash-covered (the players' subsystem)"
    );
    let report = b.sync_report();
    assert!(
        report.part(Subsystem::Players) != a.sync_report().part(Subsystem::Players),
        "the change names the players' subsystem"
    );
}

/// A figure into the world's first free slot (the tests' placement helper).
fn figure_insert(world: &mut World, figure: &Figure, x: u16, y: u16) -> u16 {
    let mut f = figure.clone();
    f.cell = Cell::new(x, y);
    f.destination = Cell::new(x, y);
    let slot = world.free_slot().unwrap_or(200);
    world.insert(slot, f);
    slot
}

/// A lobby's free game on a versus map of `map\lan` (MP-01-20b): the map has a platform row of
/// its own (`Lan\The_Pit` = 74), so the campaign test of `set_free_game` refuses the session
/// and a computer seat cannot be recorded; the multiplayer start sets the flag regardless.
#[test]
fn a_multiplayer_start_on_a_versus_map_with_a_platform_row_takes_computer_seats() {
    let mut w = World::new(MapGrid::flat(64), JobTable::from_millis(&[]));
    w.platform = 74;
    w.set_free_game(true);
    assert!(
        !w.is_free_game(),
        "the campaign test refuses a platform-row map"
    );
    assert!(!w.add_computer_seat(3, 1, Cell::new(20, 20), 1));
    w.set_multiplayer_free_game();
    assert!(w.is_free_game());
    assert!(w.add_computer_seat(3, 1, Cell::new(20, 20), 1));
    assert!(w.computer_seats().contains_key(&3));
}
