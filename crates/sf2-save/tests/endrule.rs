// SPDX-License-Identifier: GPL-3.0-or-later
//! Buildings that take damage and fall, and the engine's end of a skirmish
//! (`SF2-RULES-G-BUILDINGHP`, `-BUILDINGHIT`, `-BUILDINGDEATH`, `SF2-SKIRMISH-ENDRULE`) on the
//! Gold install: `p321` started through [`SkirmishGame::start`].
//!
//! Without `SPELLFORCE2_INSTALL` the tests report that they skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::rc::Rc;

use crate::aiwire::{slot, Gold, FIRST, PACT, REALM, SECOND, SEED};
use sf2_game::{
    BuildingEvent, BuildingRow, Command, EntityClass, EntityId, JobEvent, MatchEvent, Product,
    Spawn, UnitRef, World,
};
use sf2_pak::products::Campaign;
use sf2_save::{SkirmishGame, SlotKind};

/// The Realm soldier of the headquarters' menu.
const SOLDIER: u32 = 81;
/// The Pact Titan.
const TITAN: u32 = 95;
/// The Pact headquarters and farm.
const PACT_HQ: u32 = 147;
const PACT_FARM: u16 = 146;

/// The duel with both slots played by `kind`, at slot level `level`.
fn start(gold: &Gold, kind: SlotKind, level: u16) -> SkirmishGame {
    let mut slots = [slot(FIRST, kind, REALM), slot(SECOND, kind, PACT)];
    for entry in &mut slots {
        entry.level = level;
    }
    SkirmishGame::start(
        Rc::clone(&gold.stack),
        &gold.files(),
        &gold.map("p321"),
        Product::Gold,
        &slots,
        SEED,
    )
    .expect("the match starts")
}

fn headquarters(world: &World, player: &str) -> EntityId {
    world
        .entities()
        .iter()
        .find(|e| e.alive && e.class == EntityClass::Building && e.owner.as_deref() == Some(player))
        .expect("a headquarters")
        .id
}

/// Take every figure of a player out of the world.
fn disarm(world: &mut World, player: &str) {
    let ids: Vec<EntityId> = world
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Figure && e.owner.as_deref() == Some(player))
        .map(|e| e.id)
        .collect();
    for id in ids {
        world.remove_entity(id);
    }
}

fn spawn(gold: &Gold, world: &mut World, player: &str, unit: u32, near: EntityId) -> EntityId {
    let at = world.entity(near).unwrap().position;
    world
        .spawn_figure(
            &gold.stack,
            Spawn {
                unit: UnitRef {
                    id: unit,
                    category: 2,
                },
                level: 1,
                tag: None,
                owner: Some(player),
                at: [at[0] + 8.0, at[2]],
            },
        )
        .expect("the figure")
}

#[test]
fn a_headquarters_takes_its_rows_health_times_the_slot_level() {
    let Some(gold) = Gold::open(Campaign::ShadowWars) else {
        return;
    };
    for (level, factor) in [(1u16, 1.0f32), (9, 6.0)] {
        let game = start(&gold, SlotKind::Human, level);
        let world = game.game().world();
        let hall = headquarters(world, SECOND);
        assert_eq!(world.entity(hall).unwrap().kind, PACT_HQ);
        // Chunk 9008 row 147: health 4800, armour 0 (`[data]`); (level + 1) * 3 / 5.
        assert_eq!(
            world.building_health(hall),
            Some((4800.0 * factor, 4800.0 * factor))
        );
        assert_eq!(world.building_armour(hall), 0.0);
        assert_eq!(world.building_level(hall), factor as u16);
    }
}

#[test]
fn a_soldier_destroys_an_enemy_building_in_the_blows_its_data_gives() {
    let Some(gold) = Gold::open(Campaign::ShadowWars) else {
        return;
    };
    let mut game = start(&gold, SlotKind::Human, 1);
    let world = game.game_mut().world_mut();
    disarm(world, SECOND);
    let hall = headquarters(world, SECOND);
    let soldier = spawn(&gold, world, FIRST, SOLDIER, hall);
    let attack = world.primary_attack(soldier).expect("an attack").clone();
    let (low, high): (f32, f32) = attack
        .damage
        .iter()
        .filter(|d| !sf2_game::building_hp::IGNORED_TYPES.contains(&d.kind))
        .fold((0.0, 0.0), |(l, h), d| (l + d.min, h + d.max));
    assert!(low > 0.0, "{:?}", attack.damage);
    world.push_command(Command::Attack {
        entity: soldier,
        target: hall,
    });
    let start = world.tick();
    let (mut blows, mut dealt) = (0u32, 0.0f32);
    while game.game().world().entity(hall).unwrap().alive {
        game.step();
        let world = game.game_mut().world_mut();
        for event in world.take_job_events() {
            if let JobEvent::Blow {
                victim,
                hit,
                damage,
                killed,
                ..
            } = event
            {
                assert_eq!(victim, hall);
                assert!(hit, "no hit roll against a building");
                assert!(damage <= high && (damage >= low || killed), "{damage}");
                blows += 1;
                dealt += damage;
            }
        }
        assert!(world.tick() - start < 30_000, "{blows} blows, {dealt}");
    }
    let ticks = game.game().world().tick() - start;
    eprintln!(
        "soldier: {blows} blows of {low}..{high} (attack {} ms), {ticks} ticks",
        attack.duration_ms
    );
    assert!((dealt - 4800.0).abs() < 1.0, "{dealt}");
    assert!(blows as f32 >= (4800.0 / high).ceil() && blows as f32 <= (4800.0 / low).ceil());
    // The last blow lands at 55 % of its job, so the run is just short of whole jobs.
    assert!(ticks >= u64::from(blows - 1) * u64::from(attack.ticks()));
    let world = game.game_mut().world_mut();
    assert!(world.take_building_events().iter().any(
        |e| matches!(e, BuildingEvent::Destroyed { building, by, .. }
            if *building == hall && *by == Some(soldier))
    ));
    assert_eq!(world.building_health(hall), None);
}

#[test]
fn a_blow_ignores_types_two_and_seven_and_takes_the_armour_off_physical_ones() {
    let Some(gold) = Gold::open(Campaign::ShadowWars) else {
        return;
    };
    let mut game = start(&gold, SlotKind::Human, 1);
    let world = game.game_mut().world_mut();
    let hall = headquarters(world, SECOND);
    world.set_building_row(
        true,
        PACT_HQ as u16,
        BuildingRow {
            health: 1000,
            armour: 20,
            upgrades: Vec::new(),
        },
    );
    assert_eq!(world.building_armour(hall), 20.0);
    assert_eq!(
        world.damage_building(None, hall, &[(2, 500.0), (7, 500.0)]),
        Some(0.0)
    );
    let blow = |kind, amount| sf2_game::combat::AttackEntry {
        duration_ms: 1000,
        kind: 1,
        damage: vec![sf2_game::combat::DamageRange {
            kind,
            min: amount,
            max: amount,
        }],
    };
    assert_eq!(
        world.strike_building(None, hall, &blow(1, 50.0), 0.0),
        Some(30.0)
    );
    // An arrow's pierce takes half the armour off.
    assert_eq!(
        world.strike_building(None, hall, &blow(1, 50.0), 0.5),
        Some(40.0)
    );
    assert_eq!(
        world.strike_building(None, hall, &blow(3, 50.0), 0.0),
        Some(50.0)
    );
    assert_eq!(world.building_health(hall), Some((880.0, 1000.0)));
}

#[test]
fn building_destroy_runs_through_the_receive_routine() {
    let Some(gold) = Gold::open(Campaign::ShadowWars) else {
        return;
    };
    let mut game = start(&gold, SlotKind::Human, 9);
    let world = game.game_mut().world_mut();
    let hall = headquarters(world, SECOND);
    assert!(world.destroy_building(hall));
    assert!(!world.entity(hall).unwrap().alive);
    assert!(!world.destroy_building(hall), "it is gone");
    assert!(matches!(
        world.take_building_events().as_slice(),
        [BuildingEvent::Destroyed { building, by: None, refund, .. }]
            if *building == hall && refund.is_empty()
    ));
}

#[test]
fn an_unfinished_building_falls_at_once_and_gives_back_part_of_its_cost() {
    let Some(gold) = Gold::open(Campaign::ShadowWars) else {
        return;
    };
    let mut game = start(&gold, SlotKind::Human, 1);
    let world = game.game_mut().world_mut();
    let hall = headquarters(world, SECOND);
    let at = world.entity(hall).unwrap().position;
    let before = (world.goods(SECOND, 1), world.goods(SECOND, 4));
    let spot = (1..40)
        .flat_map(|r| {
            (0..16).map(move |k| {
                let angle = k as f32 * std::f32::consts::TAU / 16.0;
                [
                    at[0] + r as f32 * angle.cos(),
                    at[2] + r as f32 * angle.sin(),
                ]
            })
        })
        .find(|p| world.site_refusal(SECOND, *p, (3.0, 3.0)).is_none())
        .expect("a site");
    world.push_command(Command::PlaceBuilding {
        player: SECOND.to_owned(),
        building: PACT_FARM,
        at: spot,
        builder: None,
    });
    game.step();
    let world = game.game_mut().world_mut();
    let farm = world
        .entities()
        .iter()
        .find(|e| e.alive && e.class == EntityClass::Building && e.kind == u32::from(PACT_FARM))
        .expect("the site")
        .id;
    let paid = (
        before.0 - world.goods(SECOND, 1),
        before.1 - world.goods(SECOND, 4),
    );
    assert!(paid.0 + paid.1 > 0, "the farm costs goods");
    let (health, max) = world.building_health(farm).unwrap();
    assert!(health <= 0.1 + 1e-6 && max <= 0.1 + 1e-6, "{health}/{max}");
    world.damage_building(None, farm, &[(1, 5.0)]);
    assert!(!world.entity(farm).unwrap().alive);
    let back = (
        world.goods(SECOND, 1) - (before.0 - paid.0),
        world.goods(SECOND, 4) - (before.1 - paid.1),
    );
    for (paid, back) in [(paid.0, back.0), (paid.1, back.1)] {
        assert_eq!(
            back,
            i64::from(sf2_game::building_hp::refund_amount(paid as u16, 0))
        );
    }
}

#[test]
fn an_idle_computer_figure_goes_for_an_enemy_building_and_a_persons_unit_leaves_it() {
    let Some(gold) = Gold::open(Campaign::ShadowWars) else {
        return;
    };
    // A skirmish world: no side is the map's human player.
    let mut game = start(&gold, SlotKind::Computer, 1);
    let world = game.game_mut().world_mut();
    disarm(world, SECOND);
    disarm(world, FIRST);
    let hall = headquarters(world, SECOND);
    let soldier = spawn(&gold, world, FIRST, SOLDIER, hall);
    assert!(!world.is_player_unit(soldier));
    assert_eq!(world.choose_target(soldier), Some(hall));

    // A campaign world: the human's figure beside a hostile RTS building leaves it alone.
    let bytes = gold
        .mount
        .read(&sf2_save::campaign::file_key(&gold.map("p301")))
        .unwrap();
    let map = sf2_map::Map::parse(&bytes).unwrap();
    let mut world = World::load(&map, &gold.stack, Product::Gold).unwrap();
    let human = sf2_game::DEFAULT_PLAYER;
    let team = world.player_team(human).expect("the human's team");
    let foe = world
        .entities()
        .iter()
        .find(|e| {
            e.alive
                && e.class == EntityClass::Building
                && e.rts
                && e.team.is_some_and(|t| {
                    world.team_grid().relation(team, t) == sf2_game::Relation::Hostile
                })
                && world.building_health(e.id).is_some()
        })
        .expect("a hostile RTS building")
        .id;
    let figures: Vec<EntityId> = world
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Figure)
        .map(|e| e.id)
        .collect();
    for id in figures {
        world.remove_entity(id);
    }
    let mine = spawn(&gold, &mut world, human, SOLDIER, foe);
    assert!(world.is_player_unit(mine));
    assert_eq!(world.choose_target(mine), None);
}
fn step_until_events(game: &mut SkirmishGame, ticks: u64) -> Vec<MatchEvent> {
    for _ in 0..ticks {
        game.step();
    }
    game.game_mut().world_mut().take_match_events()
}

#[test]
fn a_side_with_no_building_hero_or_titan_is_out_and_the_other_wins() {
    let Some(gold) = Gold::open(Campaign::ShadowWars) else {
        return;
    };
    let mut game = start(&gold, SlotKind::Human, 1);
    assert_eq!(game.game().world().match_sides().len(), 2);
    assert!(step_until_events(&mut game, 100).is_empty());
    // A Titan keeps a side in without any building; so does nothing else that it fields.
    let world = game.game_mut().world_mut();
    let hall = headquarters(world, SECOND);
    let titan = spawn(&gold, world, SECOND, TITAN, hall);
    world.destroy_building(hall);
    assert!(world.stays_in(SECOND));
    assert!(step_until_events(&mut game, 100).is_empty());
    let world = game.game_mut().world_mut();
    world.remove_entity(titan);
    assert!(!world.stays_in(SECOND), "its workers do not count");
    let events = step_until_events(&mut game, 40);
    let names: Vec<(bool, &str)> = events
        .iter()
        .map(|e| match e {
            MatchEvent::GameOver { player, .. } => (false, player.as_str()),
            MatchEvent::GameWon { player, .. } => (true, player.as_str()),
        })
        .collect();
    assert_eq!(names, [(false, SECOND), (true, FIRST)]);
    let ticks: Vec<u64> = events
        .iter()
        .map(|e| match e {
            MatchEvent::GameOver { tick, .. } | MatchEvent::GameWon { tick, .. } => *tick,
        })
        .collect();
    assert!(ticks.iter().all(|t| t % sf2_game::CHECK_PERIOD == 0));
    assert!(step_until_events(&mut game, 60).is_empty(), "decided once");
    let world = game.game().world();
    assert!(world.match_side(SECOND).unwrap().out && world.match_side(FIRST).unwrap().won);
}

#[test]
fn a_campaign_world_has_no_end_check() {
    let Some(gold) = Gold::open(Campaign::ShadowWars) else {
        return;
    };
    let bytes = gold
        .mount
        .read(&sf2_save::campaign::file_key(&gold.map("p301")))
        .unwrap();
    let map = sf2_map::Map::parse(&bytes).unwrap();
    let mut world = World::load(&map, &gold.stack, Product::Gold).unwrap();
    for _ in 0..200 {
        world.step();
    }
    assert!(world.match_sides().is_empty() && world.take_match_events().is_empty());
}

#[test]
fn a_save_in_the_middle_of_a_siege_goes_on_identically() {
    let Some(gold) = Gold::open(Campaign::ShadowWars) else {
        return;
    };
    let mut game = start(&gold, SlotKind::Human, 1);
    let world = game.game_mut().world_mut();
    disarm(world, SECOND);
    let hall = headquarters(world, SECOND);
    let soldier = spawn(&gold, world, FIRST, SOLDIER, hall);
    world.push_command(Command::Attack {
        entity: soldier,
        target: hall,
    });
    for _ in 0..600 {
        game.step();
    }
    let (health, max) = game.game().world().building_health(hall).unwrap();
    assert!(health < max, "the siege is under way");
    let bytes = game.save();
    let mut loaded = game.load(&bytes, &gold.files()).expect("the save loads");
    assert_eq!(loaded.hashes(), game.hashes());
    for tick in 1..=600_u32 {
        game.step();
        loaded.step();
        if tick.is_multiple_of(100) {
            assert_eq!(loaded.hashes(), game.hashes(), "after {tick} ticks");
        }
    }
    assert_eq!(
        loaded.game().world().building_health(hall),
        game.game().world().building_health(hall)
    );
}

/// The longest the computer duel may run: ninety minutes of game time.
const LIMIT: u64 = 54_000;
/// The tick of the save in the middle of the duel.
const SAVE_AT: u64 = 12_000;

/// Run until a side wins; `(end tick, winner, loser, hashes, buildings destroyed)`.
fn finish(game: &mut SkirmishGame) -> (u64, String, String, (u64, u64), usize) {
    let (mut winner, mut loser, mut fallen) = (None, None, 0usize);
    while winner.is_none() {
        assert!(game.game().world().tick() < LIMIT, "no end");
        game.step();
        let world = game.game_mut().world_mut();
        fallen += world.take_building_events().len();
        for event in world.take_match_events() {
            match event {
                MatchEvent::GameOver { player, .. } => loser = Some(player),
                MatchEvent::GameWon { player, .. } => winner = Some(player),
            }
        }
    }
    (
        game.game().world().tick(),
        winner.unwrap(),
        loser.expect("a loser before a winner"),
        game.hashes(),
        fallen,
    )
}

#[test]
#[ignore = "heavy: two computer duels on p321 to the end, about four minutes in a debug build"]
fn p321_two_computer_seats_end_with_one_side_out_and_the_other_won() {
    let Some(gold) = Gold::open(Campaign::ShadowWars) else {
        return;
    };
    // Slot level 1 gives the buildings their row numbers (level (1 + 1) * 3 / 5 = 1).
    let mut first = start(&gold, SlotKind::Computer, 1);
    while first.game().world().tick() < SAVE_AT {
        first.step();
        first.game_mut().world_mut().take_building_events();
        assert!(first.game_mut().world_mut().take_match_events().is_empty());
    }
    let saved = first.save();
    let mut loaded = first.load(&saved, &gold.files()).expect("the save loads");
    let mut again = start(&gold, SlotKind::Computer, 1);
    let whole = finish(&mut again);
    eprintln!(
        "p321 duel: tick {} winner {} loser {} hashes {:?}",
        whole.0, whole.1, whole.2, whole.3
    );
    let unbroken = finish(&mut first);
    let resumed = finish(&mut loaded);
    eprintln!(
        "buildings destroyed: {} / after the save {}",
        whole.4, unbroken.4
    );
    assert_ne!(unbroken.1, unbroken.2);
    assert_eq!(
        (whole.0, &whole.1, &whole.2, whole.3),
        (unbroken.0, &unbroken.1, &unbroken.2, unbroken.3),
        "two runs of one seed"
    );
    assert_eq!(unbroken, resumed, "the save in the middle of the siege");
}
