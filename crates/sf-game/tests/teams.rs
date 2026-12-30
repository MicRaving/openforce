// SPDX-License-Identifier: GPL-3.0-or-later
//! The teams' sim proofs (MP-02, brief phase P5; TEAM-HOSTILE): two seats of one clan fall
//! to the race relation (friendly same race, hostile when the race relation is negative - the
//! engine has no peace rule), while two seats of different clans are enemies; the friend test
//! and the building rule follow the same clan-then-race rule; allied troops and towers do not
//! fight each other and do fight an enemy team, fighters and buildings, automatically and by
//! order; the save round-trips the clan map; one changed clan byte moves the world hash. No
//! game data: a flat map, the battle rules from rows.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::battle::BattleRules;
use sf_game::figure::{figure_flags, Weapon};
use sf_game::job::{job_flags, JobId};
use sf_game::sync::Subsystem;
use sf_game::{Cell, Figure, JobTable, MapGrid, World};

/// The battle rules of two human players and a dark elf: the same race is friendly to itself
/// (the engine's diplomacy of a race to itself is positive), a beast is at war, and the Human /
/// Dark Elf pair is hostile by the relation even on one clan.
fn rules() -> BattleRules {
    BattleRules::from_rows(
        &[(PLAYER, row(1)), (BEAST, row(2)), (DARK_ELF, row(3))],
        &[
            ((1, 1), 100),
            ((1, 2), -100),
            ((2, 1), -100),
            ((2, 2), 100),
            ((1, 3), -100),
            ((3, 1), -100),
            ((3, 3), 100),
        ],
    )
}

const PLAYER: u8 = 1;
const BEAST: u8 = 4;
const DARK_ELF: u8 = 6;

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
fn two_seats_of_one_clan_fall_to_the_race_relation_and_two_clans_are_enemies() {
    // Owners 1 and 2 share team byte 1; owner 3 keeps its own (byte 3).
    let w = team_world(&[(1, 1), (2, 1), (3, 3)]);
    let mate_a = figure(1, PLAYER, 10, 10);
    let mate_b = figure(2, PLAYER, 11, 10);
    let enemy = figure(3, PLAYER, 12, 10);
    assert!(
        !w.enemies(&mate_a, &mate_b),
        "same clan and a friendly race relation: not enemies (0x006FE7B9)"
    );
    assert!(
        w.enemies(&mate_a, &enemy),
        "a different clan is the enemy test's first arm"
    );
    // A team-mate of a hostile race: the clan bytes are equal, so the relation decides - and
    // the engine has no peace rule on top of it.
    let dark = figure(2, DARK_ELF, 13, 10);
    assert!(
        w.enemies(&mate_a, &dark) && w.enemies(&dark, &mate_a),
        "a Human and a Dark Elf on one clan are enemies by the relation (-100)"
    );
    // The player-vs-player hostility (0x006FE888's shape): the standing gates the same way.
    assert_eq!(
        w.standing_of(1, &mate_b),
        sf_game::battle::Standing::Neutral
    );
    assert_eq!(w.standing_of(1, &enemy), sf_game::battle::Standing::Hostile);
    // The unowned figures keep the neutral side's rules (clan 0xFF).
    let creature = figure(0, BEAST, 14, 10);
    assert!(
        w.enemies(&mate_a, &creature),
        "creatures of a war race are enemies"
    );
}

#[test]
fn the_friend_test_and_the_building_rule_read_the_clan_then_the_race() {
    let mut w = team_world(&[(1, 1), (2, 1), (3, 3)]);
    let a = figure(1, PLAYER, 10, 10);
    let b = figure(2, PLAYER, 11, 10);
    assert!(
        !w.enemies(&a, &b),
        "a team-mate of the same race is not an enemy"
    );
    let record = |owner: u16, race: u8| sf_game::rts::construction::BuildingRecord {
        owner,
        cell: Cell::new(12, 10),
        race,
        kind: 1,
        health: 100,
        life_current_max: 100,
        life_max: 100,
        ..sf_game::rts::construction::BuildingRecord::default()
    };
    // 9: team-mate same race; 10: another clan; 11: team-mate of the hostile Dark Elf race;
    // 12: the figure's own building.
    w.rts.records.insert(9, record(2, PLAYER));
    w.rts.records.insert(10, record(3, PLAYER));
    w.rts.records.insert(11, record(2, DARK_ELF));
    w.rts.records.insert(12, record(1, PLAYER));
    let slot = figure_insert(&mut w, &a, 20, 10);
    // r68's own_building is the same-owner half only; a team-mate's building follows 0x006DA2C0
    // (the clan bytes, then the race relation).
    assert!(
        w.own_building(slot, 12),
        "the figure's own owner's building is own"
    );
    assert!(
        !w.own_building(slot, 9),
        "a team-mate's building is not the same-owner building"
    );
    assert_eq!(
        w.building_sides(slot, 9),
        Some((true, false)),
        "same clan, friendly race: friendly, not hostile"
    );
    assert_eq!(
        w.building_sides(slot, 11),
        Some((false, true)),
        "same clan, hostile race relation: hostile (0x006DA2C0)"
    );
    assert_eq!(
        w.building_sides(slot, 10),
        Some((false, true)),
        "another clan's building is hostile"
    );
    assert!(
        !w.building_attackable(slot, 9),
        "a friendly ally's building is no target"
    );
    assert!(
        w.building_attackable(slot, 11),
        "an ally's hostile-race building is an enemy target"
    );
    assert!(
        w.building_attackable(slot, 10),
        "an enemy's building is a target"
    );
    assert!(
        !w.building_attackable(slot, 12),
        "the own building is excluded (r68)"
    );
}

/// A fighting figure: a weapon band (the attack validator's preamble reads it), life and a
/// `CHECK_BATTLE` job the battle check's automatic path runs on.
fn fighter(owner: u16, race: u8, x: u16, y: u16) -> Figure {
    let mut f = figure(owner, race, x, y);
    f.job.task = sf_game::figure::KIND_UNIT;
    f.stats.life.base = 100;
    f.stats.strength.base = 100;
    f.stats.stamina.base = 50;
    f.stats.walk_speed.base = 100;
    f.melee = Weapon {
        min_damage: 3,
        max_damage: 3,
        min_range: 1,
        max_range: 1,
        speed: 100,
        ..Weapon::default()
    };
    f.job.id = JobId::WARRIOR_NOTHING;
    f.job.flags = job_flags::CHECK_BATTLE;
    f
}

/// Run one sight pass over every figure: the pass visits slot indices matching the tick modulo
/// `sim.sight_stride`; the test sets the stride to 1 so every inserted figure gets its look.
fn look_all(w: &mut World) {
    w.rules.sight_stride = 1;
    w.tick = 9;
    w.sight_pass();
}

/// A tower shooter: `TOWER` flag, the tower task and idle job, and the sight reach a tower's look
/// reads (`range_max`, sight.rs). Its auto-check is the tower's targeting.
fn tower_figure(owner: u16, race: u8, x: u16, y: u16) -> Figure {
    let mut f = fighter(owner, race, x, y);
    f.flags |= figure_flags::TOWER;
    f.job.task = sf_game::rts::task::WAR_TOWER;
    f.job.id = JobId::WAR_TOWER_IDLE;
    f.range_max = 8;
    f
}

#[test]
fn allied_troops_and_towers_do_not_fight_but_an_enemy_team_does() {
    use sf_game::battle::BattleOutcome;
    use sf_game::orders::{Order, OrderMode};
    // Owners 1 and 2 are clan 1; owner 3 is clan 3.
    let mut w = team_world(&[(1, 1), (2, 1), (3, 3)]);
    w.insert(10, fighter(1, PLAYER, 20, 20));
    w.insert(11, fighter(2, PLAYER, 21, 20));
    w.insert(12, fighter(3, PLAYER, 19, 20));
    look_all(&mut w);
    // Automatic: owner 1's fighter beside its ally and the enemy picks the enemy.
    assert_eq!(w.battle_check(10), BattleOutcome::Attack(12));
    assert!(
        !w.attack_order_valid(10, 11, false),
        "an ally is no attack target"
    );
    assert!(w.attack_order_valid(10, 12, false), "an enemy team's is");
    let mut ally_only = team_world(&[(1, 1), (2, 1)]);
    ally_only.insert(10, fighter(1, PLAYER, 20, 20));
    ally_only.insert(11, fighter(2, PLAYER, 21, 20));
    look_all(&mut ally_only);
    assert_eq!(ally_only.battle_check(10), BattleOutcome::None);
    assert_eq!(ally_only.battle_check(11), BattleOutcome::None);
    assert!(
        !ally_only.issue(
            10,
            Order::Attack {
                target: 11,
                all: false,
                forced: false,
            },
            OrderMode::Now,
        ),
        "the attack order on an allied figure is refused"
    );
    assert!(w.issue(
        10,
        Order::Attack {
            target: 12,
            all: false,
            forced: false,
        },
        OrderMode::Now,
    ));
    // Towers: their shooters are figures with the TOWER flag and the tower job; the same
    // automatic check decides, so an allied tower beside an allied troop stays idle, an enemy
    // team's tower shoots it.
    let mut towers = team_world(&[(1, 1), (2, 1), (3, 3)]);
    towers.insert(20, tower_figure(1, PLAYER, 18, 20));
    towers.insert(21, fighter(2, PLAYER, 19, 20));
    towers.insert(22, tower_figure(2, PLAYER, 26, 20));
    towers.insert(23, fighter(1, PLAYER, 27, 20));
    towers.insert(24, fighter(3, PLAYER, 17, 20));
    look_all(&mut towers);
    assert_eq!(
        towers.battle_check(20),
        BattleOutcome::Attack(24),
        "the tower picks the enemy beside it, not the ally"
    );
    // Tower 22 (reach 8) sees owner 1's troop at (27, 20) but not the enemy at (17, 20).
    assert_eq!(towers.battle_check(22), BattleOutcome::None);
    let mut allied = team_world(&[(1, 1), (2, 1)]);
    allied.insert(20, tower_figure(1, PLAYER, 18, 20));
    allied.insert(21, fighter(2, PLAYER, 19, 20));
    allied.insert(22, tower_figure(2, PLAYER, 26, 20));
    allied.insert(23, fighter(1, PLAYER, 27, 20));
    look_all(&mut allied);
    assert_eq!(allied.battle_check(20), BattleOutcome::None);
    assert_eq!(allied.battle_check(22), BattleOutcome::None);
}

#[test]
fn allied_buildings_are_no_target_and_an_enemy_teams_are_automatically_and_by_order() {
    use sf_game::orders::{Order, OrderMode};
    use sf_game::rts::construction::BuildingRecord;
    let building = |owner: u16, race: u8, cell: Cell| BuildingRecord {
        owner,
        cell,
        race,
        kind: 1,
        health: 100,
        life_current_max: 100,
        life_max: 100,
        ..BuildingRecord::default()
    };
    let flags = sf_game::race::flags::ATTACKS_BUILDINGS;
    // Ally same race: no automatic pick, no plain order; the forced (all) byte still takes it.
    let mut ally = team_world(&[(1, 1), (2, 1)]);
    ally.handlers.spells.set_race_flags(PLAYER, flags);
    ally.insert(10, fighter(1, PLAYER, 20, 20));
    ally.rts
        .records
        .insert(30, building(2, PLAYER, Cell::new(22, 20)));
    assert_eq!(ally.battle_pick_building(10), None);
    assert!(!ally.building_attackable(10, 30));
    assert!(!ally.issue(
        10,
        Order::AttackBuilding {
            building: 30,
            all: false,
        },
        OrderMode::Now,
    ));
    assert!(ally.issue(
        10,
        Order::AttackBuilding {
            building: 30,
            all: true,
        },
        OrderMode::Now,
    ));
    // Enemy clan: picked automatically and accepted by a plain order.
    let mut enemy = team_world(&[(1, 1), (3, 3)]);
    enemy.handlers.spells.set_race_flags(PLAYER, flags);
    enemy.insert(10, fighter(1, PLAYER, 20, 20));
    enemy
        .rts
        .records
        .insert(31, building(3, PLAYER, Cell::new(22, 20)));
    assert_eq!(enemy.battle_pick_building(10), Some(31));
    assert!(enemy.building_attackable(10, 31));
    assert!(enemy.issue(
        10,
        Order::AttackBuilding {
            building: 31,
            all: false,
        },
        OrderMode::Now,
    ));
    // A team-mate of the hostile Dark Elf race: the clan bytes match, the relation is -100, so
    // the building is a target both automatically and by a plain order.
    let mut hostile_ally = team_world(&[(1, 1), (2, 1)]);
    hostile_ally.handlers.spells.set_race_flags(PLAYER, flags);
    hostile_ally.insert(10, fighter(1, PLAYER, 20, 20));
    hostile_ally
        .rts
        .records
        .insert(32, building(2, DARK_ELF, Cell::new(22, 20)));
    assert_eq!(hostile_ally.battle_pick_building(10), Some(32));
    assert!(hostile_ally.building_attackable(10, 32));
    assert!(hostile_ally.issue(
        10,
        Order::AttackBuilding {
            building: 32,
            all: false,
        },
        OrderMode::Now,
    ));
}

#[test]
fn a_human_and_a_dark_elf_on_one_team_fight_without_a_peace_rule() {
    use sf_game::battle::BattleOutcome;
    use sf_game::orders::{Order, OrderMode};
    use sf_game::rts::Monument;
    let mut w = team_world(&[(1, 1), (2, 1), (3, 3)]);
    w.insert(10, fighter(1, PLAYER, 20, 20));
    w.insert(11, fighter(2, DARK_ELF, 21, 20));
    look_all(&mut w);
    let human = w.figure(10).unwrap().clone();
    let dark = w.figure(11).unwrap().clone();
    assert!(w.enemies(&human, &dark) && w.enemies(&dark, &human));
    assert_eq!(
        w.battle_check(10),
        BattleOutcome::Attack(11),
        "same clan, hostile race relation: automatic fight (0x006FE7B9)"
    );
    assert!(w.attack_order_valid(10, 11, false));
    w.insert(12, fighter(1, PLAYER, 20, 22));
    assert!(w.issue(
        12,
        Order::Attack {
            target: 11,
            all: false,
            forced: false,
        },
        OrderMode::Now,
    ));
    // The monument test (0x0069B5E0 kind-3) is not race-to-race: the same clan's stone falls
    // to the relation against race 0, which this table leaves at 0 (not hostile); another
    // clan's stone is hostile by its clan byte.
    let stone = |owner: u16| Monument {
        object: 99,
        kind: 0x301,
        cell: Cell::new(30, 30),
        angle: 0,
        owner,
        capacity: 0,
        timer: 0,
        exit: None,
        progress: 0,
        duration: 0,
        power: 60,
        power_max: 60,
        queue: std::collections::VecDeque::new(),
    };
    assert!(
        !w.monument_hostile(&human, &stone(2)),
        "the same clan's stone is not hostile"
    );
    assert!(
        w.monument_hostile(&human, &stone(3)),
        "another clan's stone is hostile"
    );
}

#[test]
fn a_co_op_team_only_fights_the_enemy_team() {
    use sf_game::battle::BattleOutcome;
    let mut w = team_world(&[(1, 1), (2, 1), (3, 2)]);
    w.set_free_game(true);
    // Two allied Human seats (owners 1 and 2, clan 1) and the enemy seat (owner 3, clan 2).
    w.insert(10, fighter(1, PLAYER, 20, 20));
    w.insert(11, fighter(2, PLAYER, 21, 20));
    w.insert(12, fighter(3, PLAYER, 19, 20));
    w.insert(13, fighter(3, PLAYER, 22, 20));
    look_all(&mut w);
    assert_eq!(w.battle_check(10), BattleOutcome::Attack(12));
    assert_eq!(w.battle_check(11), BattleOutcome::Attack(13));
    assert_eq!(w.battle_check(12), BattleOutcome::Attack(10));
    assert_eq!(w.battle_check(13), BattleOutcome::Attack(11));
    assert!(!w.attack_order_valid(10, 11, false));
    assert!(w.attack_order_valid(10, 12, false));
    assert!(
        w.hostile_player_alive(1),
        "the enemy seat blocks the win test"
    );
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
