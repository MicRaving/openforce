// SPDX-License-Identifier: GPL-3.0-or-later
//! The computer player's rules that need no game data (AI-02): the difficulties, the match
//! stream, the step dice, the command gate and the view's fog seam.
#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_ai::brain::Dice;
use sf_ai::{command, match_stream, Command, Difficulty, SeatSetup, Skirmish};
use sf_game::figure::Figure;
use sf_game::job::JobTable;
use sf_game::map::MapGrid;
use sf_game::{Cell, World};

fn world() -> World {
    World::new(MapGrid::flat(64), JobTable::from_millis(&[]))
}

fn figure(world: &mut World, index: u16, owner: u16, at: Cell) {
    world.insert(
        index,
        Figure {
            owner,
            cell: at,
            destination: at,
            ..Figure::default()
        },
    );
}

/// An ordinary soldier of the seat: a unit row and race 1 keep it out of the avatar shape, so it
/// looks with its race's sight and not with the local avatar's 80 cells (FOG-01-AVATAR). A
/// free-game seat's units are such figures; an avatar-shaped one would see 80 cells.
fn unit(world: &mut World, index: u16, owner: u16, at: Cell) {
    world.insert(
        index,
        Figure {
            owner,
            cell: at,
            destination: at,
            race: 1,
            unit_id: 1,
            ..Figure::default()
        },
    );
}

#[test]
fn the_difficulties_read_back_and_rise_in_speed_and_reach() {
    let mut last: Option<sf_ai::Params> = None;
    for d in Difficulty::ALL {
        assert_eq!(Difficulty::parse(d.name()), Some(d));
        let p = d.params();
        if let Some(l) = last {
            assert!(p.period < l.period, "{}: reacts faster", d.name());
            assert!(p.apm > l.apm, "{}: more commands a minute", d.name());
            assert!(p.workers > l.workers, "{}: a larger economy", d.name());
            assert!(
                p.inattention < l.inattention,
                "{}: more attentive",
                d.name()
            );
        }
        last = Some(p);
    }
    assert_eq!(Difficulty::parse("normal"), None);
}

#[test]
fn the_free_games_raid_constants_are_the_scripts() {
    // The table `script/AiFreeGame.lua` gives: read by the multiplayer goal's `InitByScript`
    // (0x00775D70), which stores the times as ticks (the file's seconds x10). The seat reads it
    // when the mod set mounted the file (AI-04).
    let agressive = |pairs: &[(&str, f64)]| {
        let mut table = sf_game::ai::AiTable::new();
        for (key, value) in pairs {
            table.insert((*key).to_string(), sf_game::ai::AiValue::Number(*value));
        }
        table
    };
    let mut w = world();
    w.set_ai_script(sf_game::ai::AiScript {
        free_agressive: Some(agressive(&[
            ("MinimalHomePointCrew", 6.0),
            ("MaximalHomePointCrew", 12.0),
            ("ScoutGroupSize", 1.0),
            ("AttackWaitTime", 300.0),
            ("AttackFrequency", 50.0),
            ("AttackGroupSize", 3.0),
        ])),
        ..sf_game::ai::AiScript::default()
    });
    let mut sim = Skirmish::new(1);
    sim.add_seat(
        &w,
        SeatSetup {
            owner: 2,
            race: 3,
            home: Cell::new(10, 10),
            difficulty: Difficulty::Extreme,
            control_avatar: true,
        },
        Vec::new(),
    );
    let p = sim.seat(2).expect("the seat").brain.params;
    assert_eq!(
        p.raid.attack_wait, 3_000,
        "AttackWaitTime 300 s -> 3000 ticks"
    );
    assert_eq!(p.first_raid_wait, 3_000);
    assert_eq!(p.raid.attack_frequency, 500, "AttackFrequency 50 s -> 500");
    assert_eq!(p.raid.attack_group_size, 3);
    assert_eq!(p.raid.max_home_crew, 12);
    assert_eq!(p.home_crew, 6, "MinimalHomePointCrew");
    assert_eq!(p.first_pool(), 7, "the crews plus ScoutGroupSize");
    assert_eq!(p.wave_size(10), 3, "a wave is AttackGroupSize members");

    // No table (or a file that sets none of the raid keys): the ctor's values and the shipped
    // crew (5, the file's MinimalHomePointCrew) hold, and a wave is the whole surplus.
    let mut w = world();
    w.set_ai_script(sf_game::ai::AiScript::default());
    let mut sim = Skirmish::new(1);
    sim.add_seat(
        &w,
        SeatSetup {
            owner: 2,
            race: 3,
            home: Cell::new(10, 10),
            difficulty: Difficulty::Extreme,
            control_avatar: true,
        },
        Vec::new(),
    );
    let p = sim.seat(2).expect("the seat").brain.params;
    assert_eq!(p.raid, sf_game::ai::FreeGameRaid::default());
    assert_eq!(p.first_raid_wait, 12_000);
    assert_eq!(p.home_crew, 5);
    assert_eq!(p.first_pool(), 7, "the shipped file's ScoutGroupSize 2");
    assert_eq!(p.wave_size(10), 5);
}

#[test]
fn the_match_seed_repeats_and_varies_the_stream() {
    let draw = |seed: u64| {
        let mut r = match_stream(seed);
        (0..8).map(|_| r.draw(u16::MAX)).collect::<Vec<_>>()
    };
    assert_eq!(draw(7), draw(7));
    assert_ne!(draw(7), draw(8));
}

#[test]
fn the_step_dice_stay_in_their_ranges() {
    let mut d = Dice::from_words([1, 2, 3, 4]);
    for _ in 0..1000 {
        assert!(d.below(5) < 5);
        let r = d.range(3, 9);
        assert!((3..=9).contains(&r));
    }
    assert_eq!(d.below(0), 0);
}

#[test]
fn a_seat_orders_only_its_own_figures() {
    let mut w = world();
    figure(&mut w, 5, 2, Cell::new(10, 10));
    figure(&mut w, 6, 3, Cell::new(12, 10));
    let walk = |f: u16| Command::Walk {
        figure: f,
        to: Cell::new(20, 20),
        run: false,
    };
    assert!(command::apply(&mut w, 2, &walk(5)));
    assert!(
        !command::apply(&mut w, 2, &walk(6)),
        "another player's figure"
    );
    assert!(!command::apply(&mut w, 2, &walk(99)), "no figure");
    assert!(!command::apply(
        &mut w,
        2,
        &Command::Attack {
            figure: 6,
            target: 5
        }
    ));
}

/// An attack order reports what the world took: the seat runs the same validator as the player's
/// click (0x006F85B2 through `World::issue`), so a figure with no weapon band learns it was
/// refused instead of counting an order that never happened (INPUT-01-04).
#[test]
fn an_attack_order_reports_what_the_world_took() {
    let mut w = world();
    figure(&mut w, 5, 2, Cell::new(10, 10));
    figure(&mut w, 6, 3, Cell::new(12, 10));
    let attack = || Command::Attack {
        figure: 5,
        target: 6,
    };
    // No block: the armed preamble refuses it (0x006B3050's two range words).
    let before = w.figure(5).unwrap().next_job.id;
    assert!(!command::apply(&mut w, 2, &attack()));
    assert_eq!(
        w.figure(5).unwrap().next_job.id,
        before,
        "a refused order writes nothing"
    );
    // The same order with a weapon band is taken.
    w.figure_mut(5).unwrap().melee = sf_game::figure::Weapon {
        min_damage: 1,
        max_damage: 2,
        min_range: 1,
        max_range: 1,
        ..sf_game::figure::Weapon::default()
    };
    assert!(command::apply(&mut w, 2, &attack()));
    assert_eq!(
        w.figure(5).unwrap().next_job.id,
        sf_game::JobId::MANUAL_WALK_TO_TARGET
    );
}

/// A soldier of the field is a soldier that **walks** (AI-02-31's wave, AI-02-33's gates): a
/// tower's archer (job 142 `WarTowerIdle`) and a production worker at its bench (kind 22, bound to
/// its building) are no civilians by `is_civilian`, so `Observation::soldiers` lists them - but they
/// cannot march, and the tier gates (`UNITS_BEFORE` 2 then 5) must not open on them.
#[test]
fn a_tower_archer_and_a_bench_worker_are_no_soldiers_of_the_field() {
    use sf_ai::brain::economy;
    use sf_ai::observe::{MonumentView, Role, Unit};
    use sf_ai::{Brain, Knowledge, Memory, Observation, SeatSight};
    let w = world();
    let home = Cell::new(25, 25);
    let mut memory = Memory::default();
    memory.monuments.insert(
        500,
        MonumentView {
            object: 500,
            kind: 0x305,
            cell: home,
            owner: 2,
            race: Some(3),
            bindstone: false,
            hero: false,
            queue: 0,
            seen: 0,
        },
    );
    let mut sight = SeatSight::new(w.grid.size());
    let mut obs = Observation::build(&w, 2, 3, home, &mut sight, &mut memory, Knowledge::Fair);
    let unit = |index: u16, job: u16, building: u16| Unit {
        index,
        cell: Cell::new(24 + index % 3, 25),
        owner: 2,
        race: 3,
        unit_id: 0,
        level: 1,
        life: 100,
        life_max: 100,
        mana: 0,
        mana_max: 0,
        role: Role::Soldier,
        ranged: job == 142,
        reach: 1,
        idle: matches!(job, 1 | 42),
        job,
        building,
        gathering: false,
        gathers: None,
        deposit: 0,
        hostile: false,
        damage: 10,
    };
    // Three rangers, a tower's archer (job 142, in its tower) and a production worker at its bench.
    obs.own = vec![
        unit(7, 42, 0),
        unit(8, 42, 0),
        unit(9, 42, 0),
        unit(20, 142, 39),
        unit(21, 62, 41),
    ];
    obs.tick = 100;
    assert_eq!(
        obs.soldiers().count(),
        5,
        "the seat's list of soldiers holds the two bystanders, as the HUD's does"
    );
    assert_eq!(
        obs.walking_soldiers().count(),
        3,
        "the field's soldiers are the three rangers: {:?}",
        obs.walking_soldiers()
            .map(|u| (u.index, u.job, u.building))
            .collect::<Vec<_>>()
    );
    // The tier gates count walking soldiers: stage 5 wants 2, stage 6 wants 5 (`UNITS_BEFORE`).
    let mut brain = Brain::new(Difficulty::Hard, Vec::new());
    brain.tier_ready = [Some(0), Some(0)];
    assert!(
        economy::stage_open(&mut brain, &obs, &[], 5),
        "the second tier opens on 2 walking soldiers (3 stand)"
    );
    assert!(
        !economy::stage_open(&mut brain, &obs, &[], 6),
        "the third tier waits for 5 walking soldiers: the seat has 3, and the five its list of \
         soldiers holds include a tower's archer and a bench worker"
    );
}

/// A seat whose avatar another player drives (AI-02-07, the campaign walker's `control_avatar =
/// false`): its own-avatar orders and the avatar-only claim go, its economy, army and
/// hero-summon commands stay.
#[test]
fn an_externally_driven_avatar_drops_its_own_orders_only() {
    let avatar = Some(5);
    assert!(Command::Walk {
        figure: 5,
        to: Cell::new(20, 20),
        run: false,
    }
    .without_avatar(avatar)
    .is_none());
    assert!(Command::Attack {
        figure: 5,
        target: 7
    }
    .without_avatar(avatar)
    .is_none());
    assert!(Command::Claim { object: 9 }
        .without_avatar(avatar)
        .is_none());
    // Another figure's orders and the monument commands stay.
    assert!(matches!(
        Command::Gather {
            worker: 6,
            object: 2
        }
        .without_avatar(avatar),
        Some(Command::Gather { .. })
    ));
    assert!(matches!(
        Command::SummonHero {
            monument: 9,
            slot: 0
        }
        .without_avatar(avatar),
        Some(Command::SummonHero { .. })
    ));
    assert!(matches!(
        Command::QueueWorker { monument: 9 }.without_avatar(avatar),
        Some(Command::QueueWorker { .. })
    ));
    // A group walk keeps its other members.
    match (Command::GroupWalk {
        figures: vec![5, 6, 7],
        to: Cell::new(1, 1),
    })
    .without_avatar(avatar)
    {
        Some(Command::GroupWalk { figures, .. }) => assert_eq!(figures, vec![6, 7]),
        other => panic!("{other:?}"),
    }
    // With no avatar named, nothing is dropped.
    assert!(Command::Walk {
        figure: 5,
        to: Cell::new(20, 20),
        run: false,
    }
    .without_avatar(None)
    .is_some());
}

#[test]
fn the_seats_see_through_the_worlds_fog_and_learn_each_others_seat() {
    let mut w = world();
    unit(&mut w, 5, 2, Cell::new(8, 8));
    unit(&mut w, 6, 3, Cell::new(56, 56));
    let mut ai = Skirmish::new(1);
    for (owner, home) in [(2, Cell::new(8, 8)), (3, Cell::new(56, 56))] {
        ai.add_seat(
            &w,
            SeatSetup {
                owner,
                race: 1,
                home,
                difficulty: Difficulty::Hard,
                control_avatar: true,
            },
            Vec::new(),
        );
    }
    ai.start(&mut w);
    assert!(w.visibility.is_enabled());
    assert!(w.visibility.seat(2).is_some() && w.visibility.seat(3).is_some());
    // The first seat learnt the second's place when it joined.
    assert!(ai
        .seat(2)
        .unwrap()
        .brain
        .targets
        .contains(&Cell::new(56, 56)));
    for _ in 0..60 {
        ai.before_tick(&mut w);
        w.step(&mut sf_game::GridPlanner);
    }
    // Each seat's view is its own grid: its home seen, the other corner not.
    let two = ai.seat(2).unwrap();
    assert!(two.sight.sees(Cell::new(8, 8)));
    assert!(!two.sight.explored(Cell::new(56, 56)));
}

/// FOG-01-BUILDINGS for a computer seat the world does not track: SeatSight::own_pass runs the
/// same observer list (sf_game::visibility::seat_observers), so a finished, standing building
/// sees 20 cells and neither a fallen building (life 0, in its sink window, 0x00679C60) nor an
/// unfinished site (0x00679CA0) gives the seat any sight.
#[test]
fn a_fallen_building_gives_an_ai_seat_no_sight() {
    use sf_ai::SeatSight;
    use sf_game::rts::construction::{building_flags, BuildingRecord};
    let mut w = world();
    let mut rec = BuildingRecord {
        cell: Cell::new(20, 20),
        owner: 2,
        kind: 1,
        flags: building_flags::STANDING | building_flags::COMPLETE,
        health: 100,
        life_current_max: 100,
        life_max: 100,
        ..BuildingRecord::default()
    };
    w.rts.records.insert(5, rec.clone());
    let mut sight = SeatSight::new(w.grid.size());
    sight.update(&w, 2);
    assert!(
        sight.sees(Cell::new(39, 20)),
        "finished, standing: 19 cells in"
    );
    assert!(!sight.sees(Cell::new(40, 20)), "20 cells out");
    // Fallen (life 0, still in its sink-window record): no sight.
    rec.health = 0;
    w.rts.records.insert(5, rec.clone());
    sight.update(&w, 2);
    assert!(
        !sight.sees(Cell::new(39, 20)),
        "a fallen building sees nothing"
    );
    // An unfinished site is no observer either.
    rec.health = 100;
    rec.flags = building_flags::STANDING;
    w.rts.records.insert(5, rec);
    sight.update(&w, 2);
    assert!(
        !sight.sees(Cell::new(39, 20)),
        "an unfinished site sees nothing"
    );
}

#[test]
fn huts_take_the_deposits_of_their_work() {
    use sf_ai::brain::economy::{deposit_good, deposits_of_hut};
    use sf_game::rts::goods::good;
    use sf_game::rts::objects::Deposit;
    // The mithril mines take moonsilver only, the other mines iron or moonsilver.
    assert_eq!(deposits_of_hut(0x59), &[Deposit::Moonsilver]);
    assert_eq!(deposits_of_hut(0x0E), &[Deposit::Iron, Deposit::Moonsilver]);
    // The shrines take Aria springs and Lenya herbs, the quarries stone.
    assert_eq!(
        deposits_of_hut(0x10),
        &[Deposit::AriaSpring, Deposit::LenyaHerb]
    );
    assert_eq!(deposits_of_hut(7), &[Deposit::Stone]);
    assert!(
        deposits_of_hut(8).is_empty(),
        "a food store takes no deposit"
    );
    assert_eq!(deposit_good(Deposit::AriaSpring), good::ARIA);
    assert_eq!(deposit_good(Deposit::Moonsilver), good::MOONSILVER);
}

/// WP-8 r67: a hut whose deposits are used up keeps no workers. An elves' berry picker with no
/// bush left does not idle - it searches again every few seconds (job 51, 0x006EABD0) - so the
/// economy freed it only when idle, which it never was. One economy step now moves it to a hut
/// with work (on the base the step leaves it searching: no order names it).
#[test]
fn a_worker_of_a_picked_bare_hut_is_put_to_other_work() {
    use sf_ai::brain::economy;
    use sf_ai::observe::{DepositView, MonumentView, Role, Structure, Unit};
    use sf_ai::{Brain, Knowledge, Memory, Observation, SeatSight};
    use sf_game::rts::objects::Deposit;
    use sf_game::rts::Resource;
    let w = world();
    let home = Cell::new(25, 25);
    let mut memory = Memory::default();
    memory.monuments.insert(
        500,
        MonumentView {
            object: 500,
            kind: 0x305,
            cell: home,
            owner: 2,
            race: Some(3),
            bindstone: false,
            hero: false,
            queue: 0,
            seen: 0,
        },
    );
    // Trees by the woodcutter; no berry bush anywhere.
    memory.deposits.insert(
        900,
        DepositView {
            id: 900,
            deposit: Deposit::Tree,
            resource: Some(Resource::Tree),
            cell: Cell::new(32, 30),
            amount: 100,
            reserved: false,
            seen: 0,
        },
    );
    let mut sight = SeatSight::new(w.grid.size());
    let mut obs = Observation::build(&w, 2, 3, home, &mut sight, &mut memory, Knowledge::Fair);
    let hut = |index: u16, kind: u8, cell: Cell, workers: u8| Structure {
        index,
        owner: 2,
        kind,
        cell,
        complete: true,
        health: 50,
        life_max: 50,
        workers,
        max_workers: 3,
        seen: 0,
    };
    // The elves' gatherer (0x21, berries) with one worker, and their woodcutter (28) empty.
    obs.buildings = vec![
        hut(40, 0x21, Cell::new(20, 20), 1),
        hut(41, 28, Cell::new(30, 30), 0),
    ];
    obs.own = vec![Unit {
        index: 7,
        cell: Cell::new(21, 21),
        owner: 2,
        race: 3,
        unit_id: 0,
        level: 1,
        life: 100,
        life_max: 100,
        mana: 0,
        mana_max: 0,
        role: Role::Worker,
        ranged: false,
        reach: 1,
        idle: false,
        job: 51,
        building: 40,
        gathering: false,
        gathers: None,
        deposit: 0,
        hostile: false,
        damage: 0,
    }];
    obs.tick = 100;
    let mut brain = Brain::new(Difficulty::Medium, Vec::new());
    let mut dice = Dice::from_words([1, 2, 3, 4]);
    let mut out = Vec::new();
    economy::step(&mut brain, &obs, &mut dice, &mut out);
    assert!(
        out.contains(&Command::Employ {
            worker: 7,
            building: 41
        }),
        "the picked-bare hut's worker goes to the woodcutter: {out:?}"
    );
}

/// The owner's workers round one far tree (r68, `Screenshots/workers_cluster.png`): idle plain
/// gatherers given out in one step each take a different deposit, the free ones nearest the home
/// monument they carry to - not, all of them, the tree nearest where they stand. A deposit an own
/// worker already walks to is skipped too.
#[test]
fn idle_gatherers_take_distinct_deposits_nearest_home() {
    use sf_ai::brain::economy;
    use sf_ai::observe::{DepositView, MonumentView, Role, Unit};
    use sf_ai::{Brain, Knowledge, Memory, Observation, SeatSight};
    use sf_game::rts::objects::Deposit;
    use sf_game::rts::Resource;
    let w = world();
    let home = Cell::new(25, 25);
    let mut memory = Memory::default();
    memory.monuments.insert(
        500,
        MonumentView {
            object: 500,
            kind: 0x305,
            cell: home,
            owner: 2,
            race: Some(3),
            bindstone: false,
            hero: false,
            queue: 0,
            seen: 0,
        },
    );
    // Four trees by home, one by the workers 25 cells out.
    for (id, x, y) in [
        (901u16, 29u16, 25u16),
        (902, 30, 26),
        (903, 31, 24),
        (904, 32, 25),
        (905, 50, 46),
    ] {
        memory.deposits.insert(
            id,
            DepositView {
                id,
                deposit: Deposit::Tree,
                resource: Some(Resource::Tree),
                cell: Cell::new(x, y),
                amount: 100,
                reserved: false,
                seen: 0,
            },
        );
    }
    let mut sight = SeatSight::new(w.grid.size());
    let mut obs = Observation::build(&w, 2, 3, home, &mut sight, &mut memory, Knowledge::Fair);
    let worker = |index: u16, cell: Cell, idle: bool, deposit: u16| Unit {
        index,
        cell,
        owner: 2,
        race: 3,
        unit_id: 0,
        level: 1,
        life: 100,
        life_max: 100,
        mana: 0,
        mana_max: 0,
        role: Role::Worker,
        ranged: false,
        reach: 1,
        idle,
        job: if idle { 1 } else { 24 },
        building: 0,
        gathering: !idle,
        gathers: (!idle).then_some(Resource::Tree),
        deposit,
        hostile: false,
        damage: 0,
    };
    // Three idle by the far tree; one already walks to the nearest tree by home (901).
    obs.own = vec![
        worker(7, Cell::new(50, 48), true, 0),
        worker(8, Cell::new(51, 48), true, 0),
        worker(9, Cell::new(49, 48), true, 0),
        worker(10, Cell::new(28, 25), false, 901),
    ];
    obs.tick = 100;
    let mut brain = Brain::new(Difficulty::Medium, Vec::new());
    let mut dice = Dice::from_words([1, 2, 3, 4]);
    let mut out = Vec::new();
    economy::step(&mut brain, &obs, &mut dice, &mut out);
    let mut given: Vec<(u16, u16)> = out
        .iter()
        .filter_map(|c| match c {
            Command::Gather { worker, object } => Some((*worker, *object)),
            _ => None,
        })
        .collect();
    given.sort_unstable();
    // Base: all three to tree 905 (the nearest to where they stand).
    assert_eq!(given, vec![(7, 902), (8, 903), (9, 904)], "{out:?}");
}

/// The owner's `Game.AiKnowledge` (owner decision 11-09 night, AI-01-17b): fair is the default
/// and never sees past the seat's fog; faithful carries the enemy players' whole presence, the
/// engine's global influence layer, through the fog. Nothing else of the view changes.
#[test]
fn the_faithful_view_knows_the_enemy_through_the_fog() {
    use sf_ai::{Knowledge, Memory, Observation, SeatSight};
    let mut w = world();
    unit(&mut w, 5, 2, Cell::new(8, 8));
    unit(&mut w, 6, 3, Cell::new(56, 56));
    let mut sight = SeatSight::new(w.grid.size());
    let mut memory = Memory::default();
    let fair = Observation::build(
        &w,
        2,
        1,
        Cell::new(8, 8),
        &mut sight,
        &mut memory,
        Knowledge::Fair,
    );
    assert!(!fair.sees(Cell::new(56, 56)));
    assert!(fair.enemies.is_empty(), "the fair view sees no enemy");
    assert!(fair.presence.is_empty(), "the fair view carries no layer");
    drop(fair);
    let faithful = Observation::build(
        &w,
        2,
        1,
        Cell::new(8, 8),
        &mut sight,
        &mut memory,
        Knowledge::Faithful,
    );
    assert!(faithful.presence.contains(&Cell::new(56, 56)));
    assert!(
        faithful.enemies.is_empty(),
        "the seen-figures list stays the fog's"
    );
    assert_eq!(Knowledge::default(), Knowledge::Fair);
    assert_eq!(Knowledge::parse("FAITHFUL"), Some(Knowledge::Faithful));
    assert_eq!(Knowledge::from_value(1), Knowledge::Faithful);
    assert_eq!(Knowledge::Faithful.value(), 1);
}

/// A stone another player holds is **attacked**, not claimed (lane freefix-final, RTS-01-50,
/// AI-02-25). The engine's AI has no claim at all: the claim `0x006B9D30` has exactly one caller,
/// the UI's `0xFC9` handler `0x00755E90` (reached from the monument window's button, `0x00A4EDD0`
/// -> `0x0069F7B0`), and neither `CGdAiGoalAgressiveMP` (`0x00775D70`) nor
/// `CGdAiGoalDefensiveMP` (`0x00777A10`) sends it; the engine's attack map puts the enemy
/// player's monuments in the wave's targets (`0x0077AE60`, AI-01-17b), so the army attacks the
/// stone and the blows take its power off (RTS-01-48) until the slot is nobody's.
///
/// Retired with this test: `a_computer_player_takes_a_monument_another_player_holds` (RACE-003),
/// which protected the invention that our avatar claims a held stone - the playtest's H2/H13
/// (the computer player silently re-took the player's start monument within minutes).
#[test]
fn a_computer_player_attacks_a_monument_another_player_holds_and_claims_only_free_ones() {
    use sf_ai::brain::{hero, military, ArmyMode, Brain};
    use sf_ai::observe::{MonumentView, Role, Unit};
    use sf_ai::{Knowledge, Memory, Observation, SeatSight};
    let w = world();
    let home = Cell::new(25, 25);
    let held_at = Cell::new(33, 33);
    let mut memory = Memory::default();
    memory.monuments.insert(
        900,
        MonumentView {
            object: 900,
            kind: 0x305,
            cell: held_at,
            owner: 1,
            race: Some(3),
            bindstone: false,
            hero: false,
            queue: 0,
            seen: 0,
        },
    );
    let mut sight = SeatSight::new(w.grid.size());
    let mut memory = Memory::default();
    memory.monuments.insert(
        900,
        MonumentView {
            object: 900,
            kind: 0x305,
            cell: held_at,
            owner: 1,
            race: Some(3),
            bindstone: false,
            hero: false,
            queue: 0,
            seen: 0,
        },
    );
    let soldier = Unit {
        index: 7,
        cell: Cell::new(32, 32),
        owner: 2,
        race: 3,
        unit_id: 0,
        level: 1,
        life: 100,
        life_max: 100,
        mana: 0,
        mana_max: 0,
        role: Role::Avatar,
        ranged: false,
        reach: 1,
        idle: true,
        job: 42,
        building: 0,
        gathering: false,
        gathers: None,
        deposit: 0,
        hostile: false,
        damage: 0,
    };
    let mut brain = Brain::new(Difficulty::Medium, Vec::new());
    let mut dice = Dice::from_words([1, 2, 3, 4]);
    // 1. The avatar never claims a held stone, whatever the army reports holding.
    let mut out = Vec::new();
    {
        let mut obs = Observation::build(&w, 2, 3, home, &mut sight, &mut memory, Knowledge::Fair);
        obs.own = vec![soldier.clone()];
        obs.tick = 100;
        brain.mode = ArmyMode::Attack { target: held_at };
        brain.hold = Some((held_at, 90));
        hero::step(&mut brain, &obs, &mut dice, &mut out);
    }
    assert!(
        !out.iter().any(|c| matches!(c, Command::Claim { .. })),
        "a stone another player holds is not claimed: {out:?}"
    );
    // 2. A free stone of the seat's race is still claimed (the economy's start, AI-01-05).
    if let Some(m) = memory.monuments.get_mut(&900) {
        m.owner = 0;
        m.race = Some(3);
        m.cell = home;
    }
    brain.hold = None;
    let mut out = Vec::new();
    {
        let mut obs = Observation::build(&w, 2, 3, home, &mut sight, &mut memory, Knowledge::Fair);
        obs.own = vec![soldier.clone()];
        obs.tick = 100;
        hero::step(&mut brain, &obs, &mut dice, &mut out);
    }
    assert!(
        out.contains(&Command::Claim { object: 900 }),
        "a free monument of the seat's race is claimed: {out:?}"
    );
    // 3. The army at the held stone with no guard standing by it attacks the stone (job 8).
    if let Some(m) = memory.monuments.get_mut(&900) {
        m.owner = 1;
        m.cell = held_at;
    }
    let mut out = Vec::new();
    {
        let mut obs = Observation::build(&w, 2, 3, home, &mut sight, &mut memory, Knowledge::Fair);
        obs.own = vec![
            Unit {
                index: 7,
                role: Role::Soldier,
                cell: Cell::new(32, 32),
                ..soldier.clone()
            },
            Unit {
                index: 8,
                role: Role::Soldier,
                cell: Cell::new(31, 33),
                ..soldier.clone()
            },
        ];
        obs.tick = 100;
        brain.mode = ArmyMode::Attack { target: held_at };
        military::step(&mut brain, &obs, &mut dice, &mut out);
    }
    let ordered: Vec<u16> = out
        .iter()
        .filter_map(|c| match c {
            Command::AttackMonument { figure, object } if *object == 900 => Some(*figure),
            _ => None,
        })
        .collect();
    assert_eq!(
        ordered,
        vec![7, 8],
        "the idle soldiers are ordered onto the stone: {out:?}"
    );
    // A guard by the stone goes first: no blow on the stone while it stands.
    let mut out = Vec::new();
    {
        let mut obs = Observation::build(&w, 2, 3, home, &mut sight, &mut memory, Knowledge::Fair);
        obs.own = vec![
            soldier.clone(),
            Unit {
                index: 8,
                role: Role::Soldier,
                cell: Cell::new(31, 33),
                ..soldier.clone()
            },
        ];
        obs.tick = 100;
        obs.enemies.push(Unit {
            index: 20,
            cell: Cell::new(34, 34),
            owner: 1,
            ..soldier.clone()
        });
        military::step(&mut brain, &obs, &mut dice, &mut out);
    }
    assert!(
        !out.iter()
            .any(|c| matches!(c, Command::AttackMonument { .. })),
        "a guarded stone is not attacked yet: {out:?}"
    );
}

/// AI-02-44 (round 26, ai26): the seat's army step answers a raid with its guard **before** the
/// mustering pick. Both arms belong to that step, and the engine runs the seat's step in stage 1 of
/// a tick, ahead of the figure jobs' battle checks in stage 4 (CORE-01-06): a soldier's own check
/// walks at a visible enemy inside its 40-cell leash (0x0075BB20, kinds 9..=12 may move,
/// COMBAT-01-40 item 1) on its next check (5-6 ticks idle), while the seat's step comes every
/// `period` + jitter (20-30 at Medium). So a soldier is often already within 5 cells of the raider
/// when the step lands; below the pick that masked the guard, and `computer.N.guard` stayed empty
/// in most phases of `lonehero_r25` (the flake of round 26).
#[test]
fn the_guards_two_are_named_even_when_a_soldier_already_stands_by_the_raider() {
    use sf_ai::brain::{military, Brain};
    use sf_ai::observe::{Role, Unit};
    use sf_ai::{Knowledge, Memory, Observation, SeatSight};
    let w = world();
    let home = Cell::new(25, 25);
    let mut sight = SeatSight::new(w.grid.size());
    let mut memory = Memory::default();
    let soldier = Unit {
        index: 7,
        cell: Cell::new(23, 25),
        owner: 2,
        race: 3,
        unit_id: 0,
        level: 1,
        life: 100,
        life_max: 100,
        mana: 0,
        mana_max: 0,
        role: Role::Soldier,
        ranged: false,
        reach: 1,
        idle: true,
        job: 42,
        building: 0,
        gathering: false,
        gathers: None,
        deposit: 0,
        hostile: false,
        damage: 10,
    };
    // One soldier closer to the raider than 5 cells: the mustering pick would take this fight.
    let by_the_raider = Unit {
        index: 8,
        cell: Cell::new(25, 26),
        ..soldier.clone()
    };
    let raider = Unit {
        index: 90,
        cell: Cell::new(26, 26),
        owner: 1,
        role: Role::Avatar,
        damage: 40,
        ..soldier.clone()
    };
    let mut brain = Brain::new(Difficulty::Medium, Vec::new());
    let mut dice = Dice::from_words([1, 2, 3, 4]);
    let mut out = Vec::new();
    {
        let mut obs = Observation::build(&w, 2, 3, home, &mut sight, &mut memory, Knowledge::Fair);
        obs.own = vec![soldier, by_the_raider];
        obs.enemies = vec![raider];
        obs.tick = 2000;
        military::step(&mut brain, &obs, &mut dice, &mut out);
    }
    assert_eq!(
        brain.guard.len(),
        2,
        "the guard names its two although a soldier stands by the raider: {out:?}"
    );
    let answered: Vec<u16> = out
        .iter()
        .filter_map(|c| match c {
            Command::Attack { figure, target: 90 } => Some(*figure),
            _ => None,
        })
        .collect();
    assert_eq!(answered.len(), 2, "the two go at the raider: {out:?}");
    assert!(
        brain
            .notes
            .iter()
            .any(|(_, n)| n.starts_with("home guard: 2 at #90")),
        "the alarm is named: {:?}",
        brain.notes
    );
}

/// AI-02-29 / AI-PLAN A2: the save's army mode 3 was the whole-army defence march, which the
/// engine has not got (the home crew and each figure's battle check defend). The variant stays so
/// an old save's byte still loads, and the first step musters instead of marching at a raider.
#[test]
fn an_old_saves_defence_mode_musters() {
    use sf_ai::brain::{military, ArmyMode, Brain};
    use sf_ai::observe::{Role, Unit};
    use sf_ai::{Knowledge, Memory, Observation, SeatSight};
    let w = world();
    let home = Cell::new(25, 25);
    let mut sight = SeatSight::new(w.grid.size());
    let mut memory = Memory::default();
    let soldier = Unit {
        index: 7,
        cell: Cell::new(24, 24),
        owner: 2,
        race: 3,
        unit_id: 0,
        level: 1,
        life: 100,
        life_max: 100,
        mana: 0,
        mana_max: 0,
        role: Role::Soldier,
        ranged: false,
        reach: 1,
        idle: false,
        job: 0,
        building: 0,
        gathering: false,
        gathers: None,
        deposit: 0,
        hostile: false,
        damage: 10,
    };
    let mut brain = Brain::new(Difficulty::Medium, Vec::new());
    brain.mode = ArmyMode::Defend;
    let mut dice = Dice::from_words([1, 2, 3, 4]);
    let mut out = Vec::new();
    {
        let mut obs = Observation::build(&w, 2, 3, home, &mut sight, &mut memory, Knowledge::Fair);
        obs.own = vec![soldier];
        obs.tick = 100;
        military::step(&mut brain, &obs, &mut dice, &mut out);
    }
    assert_eq!(
        brain.mode,
        ArmyMode::Muster,
        "a loaded mode 3 musters at home: {out:?}"
    );
}

/// AI-02-37 (ours, owner D8 of 2026-11-29): the defence presets move three knobs - the pass
/// rally, the tower cap and the home guard. `Light` is the seat before the presets (the old three
/// towers, no pass rally, no guard) and the default; a difficulty picks one.
#[test]
fn the_defence_presets_move_the_rally_the_towers_and_the_guard() {
    use sf_ai::Defence;
    let d = |x: Difficulty| x.params().defence;
    assert_eq!(d(Difficulty::Easy), Defence::Light, "Easy is today's seat");
    assert_eq!(d(Difficulty::Medium), Defence::Choke);
    assert_eq!(d(Difficulty::Hard), Defence::Choke);
    assert_eq!(d(Difficulty::Extreme), Defence::Fortified);
    // Light is the old behaviour: the pre-preset cap of three gorges, no pass rally, no guard.
    assert_eq!(Defence::Light.towers(), 3);
    assert!(!Defence::Light.pass_rally());
    assert_eq!(Defence::Light.guard(), 0);
    // The presets rise: a pass rally, then more towers and a larger guard.
    assert!(Defence::Choke.pass_rally() && Defence::Fortified.pass_rally());
    assert_eq!(Defence::Choke.towers(), Defence::Light.towers());
    assert!(Defence::Fortified.towers() > Defence::Choke.towers());
    assert!(Defence::Choke.guard() > 0 && Defence::Fortified.guard() > Defence::Choke.guard());
    assert_eq!(Defence::parse("choke"), Some(Defence::Choke));
    assert_eq!(Defence::parse("Fortified"), Some(Defence::Fortified));
    assert_eq!(Defence::parse("light"), Some(Defence::Light));
    assert_eq!(
        Defence::parse("defend"),
        None,
        "the removed flag is no preset"
    );
}
