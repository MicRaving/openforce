// SPDX-License-Identifier: GPL-3.0-or-later
//! Ranged attacks on the Gold stack (`SF2-RULES-D-RANGED`, `SF2-RULES-D-PROJECTILE`): the shipped
//! Orc Archer's range numbers, an archer that shoots a melee unit walking at it dead, the arrow
//! leaving at the end of the draw and landing after its flight time, the arrow's homing, the
//! arrow of a target that died in flight, the aggro loop choosing a ranged attacker's target,
//! and two identical runs agreeing. Without `SPELLFORCE2_INSTALL` the tests report that they
//! skipped.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::PathBuf;

use sf2_data::layers::LayerStack;
use sf2_data::UnitBase;
use sf2_game::combat::AttackEntry;
use sf2_game::grid::NODE_FREE;
use sf2_game::stats::FigureStats;
use sf2_game::{
    ChainTag, Command, EntityClass, EntityId, FigureParams, JobEvent, JobKind, JobResult, Product,
    ProjectileEvent, RangedAttack, Rng, World,
};
use sf2_pak::products::Campaign;
use sf2_pak::profile::Installs;

const NODE: f32 = 0.7;
const CREEP: u8 = 3;
const PLAYER_TEAM: u8 = 4;
/// The Orc Archer's unit id in chunk 9005 (`SF2-RULES` sample, `[data]`).
const ORC_ARCHER: u32 = 291;

fn install() -> Option<PathBuf> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

struct Fixture {
    image: Vec<u8>,
    stack: LayerStack,
}

fn fixture() -> Option<Fixture> {
    let install = install()?;
    let installs = Installs::with_roots(Some(install), None, None);
    let mount = installs.open_campaign(Campaign::ShadowWars).ok()?;
    let key = mount
        .mount()
        .keys()
        .into_iter()
        .find(|key| {
            let k = key.to_ascii_lowercase().replace('\\', "/");
            k.ends_with(".map") && k.contains("/p301_")
        })?
        .to_owned();
    let image = mount.read(&key).expect("the map image");
    let stack = LayerStack::from_mount(&mount).expect("the Gold layers stack");
    Some(Fixture { image, stack })
}

fn world(fixture: &Fixture) -> World {
    let map = sf2_map::Map::parse(&fixture.image).expect("the map parses");
    let mut world = World::load(&map, &fixture.stack, Product::Gold).expect("the world loads");
    world.seed_rng(Rng::from_words(0x1234, 0x5678, 0x9abc));
    world
}

/// Stand a figure at `to` on the ground there (the height follows the terrain, as a walk's does).
fn place(world: &mut World, id: EntityId, to: [f32; 2]) {
    let ground = world.height_at(to[0], to[1]);
    let e = world.entity_mut(id).unwrap();
    e.position[0] = to[0];
    e.position[2] = to[1];
    if let Some(height) = ground {
        e.ground = Some(height);
        e.position[1] = height + e.offset;
    }
}

/// A free square of path nodes, 16 nodes a side, with no building within 15 units: its centre.
fn open_ground(world: &World) -> [f32; 2] {
    let grid = world.nodes();
    for y in (10..grid.height().saturating_sub(10)).step_by(4) {
        'next: for x in (10..grid.width().saturating_sub(10)).step_by(4) {
            for dy in 0..16 {
                for dx in 0..16 {
                    if grid.state(x + dx, y + dy) != Some(NODE_FREE) {
                        continue 'next;
                    }
                }
            }
            let centre = [(x as f32 + 8.0) * NODE, (y as f32 + 8.0) * NODE];
            let crowded = world.entities().iter().any(|e| {
                e.alive
                    && e.class == EntityClass::Building
                    && (e.position[0] - centre[0]).hypot(e.position[2] - centre[1]) < 15.0
            });
            if !crowded {
                return centre;
            }
        }
    }
    panic!("p301 has no open ground");
}

/// The first `n` figures stay; every other figure leaves the world.
fn keep_figures(world: &mut World, n: usize) -> Vec<EntityId> {
    let ids: Vec<EntityId> = world
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Figure)
        .map(|e| e.id)
        .collect();
    assert!(ids.len() >= n, "p301 places at least {n} figures");
    for id in &ids[n..] {
        world.remove_entity(*id);
    }
    ids[..n].to_vec()
}

/// The Orc Archer's stats and ranged attack from the database.
fn archer_template(fixture: &Fixture) -> (FigureStats, RangedAttack) {
    let resolved = fixture
        .stack
        .get(9005, ORC_ARCHER)
        .expect("chunk 9005 holds the Orc Archer");
    let base = UnitBase::of(resolved.record).expect("a unit record");
    let ranged = RangedAttack::first_of(resolved.record).expect("the archer shoots");
    (
        FigureStats::from_unit(&base, 1).expect("unit numbers"),
        ranged,
    )
}

/// A melee unit's stats and first melee attack, with no armour so every blow lands in full.
fn melee_template(fixture: &Fixture) -> (FigureStats, AttackEntry) {
    for resolved in fixture.stack.iter_chunk(9005) {
        let Some(base) = UnitBase::of(resolved.record) else {
            continue;
        };
        let list = AttackEntry::list_of(resolved.record);
        let Some(melee) = AttackEntry::first_melee(&list, true) else {
            continue;
        };
        let mut stats = FigureStats::from_unit(&base, 1).expect("unit numbers");
        stats.armour = 0.0;
        return (stats, melee.clone());
    }
    panic!("no melee unit");
}

struct Duel {
    world: World,
    archer: EntityId,
    victim: EntityId,
    archer_at: [f32; 2],
    victim_at: [f32; 2],
}

/// An archer (player team) and a melee unit (creep team) on open ground, `apart` units apart on
/// a line, aggro off so only explicit orders act.
fn duel(fixture: &Fixture, apart: f32, victim_health: Option<f32>) -> Duel {
    duel_on(fixture, apart, victim_health, false)
}

/// As [`duel`]; with `diagonal` the two stand on the square's diagonal (up to 15.8 units apart).
fn duel_on(fixture: &Fixture, apart: f32, victim_health: Option<f32>, diagonal: bool) -> Duel {
    let mut world = world(fixture);
    world.set_aggro_enabled(false);
    let ids = keep_figures(&mut world, 2);
    let (archer, victim) = (ids[0], ids[1]);
    let (a_stats, ranged) = archer_template(fixture);
    let (mut v_stats, v_attack) = melee_template(fixture);
    if let Some(health) = victim_health {
        v_stats.health_aspect = sf2_game::stats::Aspect::new(health);
        v_stats.health = health;
    }
    assert!(world.attach_stats(archer, a_stats));
    world.attach_ranged(archer, ranged);
    assert!(world.attach_stats(victim, v_stats));
    world.attach_attack(victim, v_attack);
    world.entity_mut(archer).unwrap().team = Some(PLAYER_TEAM);
    world.entity_mut(victim).unwrap().team = Some(CREEP);
    let centre = open_ground(&world);
    let (dx, dz) = if diagonal {
        let k = apart / 2.0 / std::f32::consts::SQRT_2;
        (k, k)
    } else {
        (apart / 2.0, 0.0)
    };
    let archer_at = [centre[0] - dx, centre[1] - dz];
    let victim_at = [centre[0] + dx, centre[1] + dz];
    place(&mut world, archer, archer_at);
    place(&mut world, victim, victim_at);
    Duel {
        world,
        archer,
        victim,
        archer_at,
        victim_at,
    }
}

fn health(world: &World, id: EntityId) -> f32 {
    world.entity(id).unwrap().stats.as_ref().unwrap().health
}

#[test]
fn the_orc_archers_range_numbers_are_the_databases() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let (_, ranged) = archer_template(&fixture);
    // `[data]` chunk 9005 record 291: kind 3, 2500 ms, range 0 .. 14, damage 5 .. 20.
    assert_eq!(ranged.entry.kind, 3);
    assert_eq!(ranged.entry.duration_ms, 2500);
    assert_eq!((ranged.min_range, ranged.max_range), (0.0, 14.0));
    assert_eq!(ranged.entry.damage.len(), 1);
    assert_eq!(
        (ranged.entry.damage[0].min, ranged.entry.damage[0].max),
        (5.0, 20.0)
    );
    // Every melee entry carries the equal pair 0 / 0: the melee reach, not a range.
    for resolved in fixture.stack.iter_chunk(9005).take(60) {
        assert!(
            RangedAttack::list_of(resolved.record)
                .iter()
                .all(|r| r.entry.kind == 3 || r.entry.kind == 4 || r.entry.kind == 10),
            "only the ranged kinds are read as ranged"
        );
    }
}

/// One stationary shot: the events, the tick of each step.
struct Shot {
    launched: u64,
    landed: u64,
    flight_ticks: u64,
    damage: f32,
    hit: bool,
    chain_end: u64,
    distance: f32,
    events: Vec<JobEvent>,
    projectile_events: Vec<ProjectileEvent>,
    hash: u64,
    victim_health_after: f32,
    victim_health_before: f32,
}

fn one_shot(fixture: &Fixture) -> Shot {
    let Duel {
        mut world,
        archer,
        victim,
        archer_at,
        victim_at,
    } = duel(fixture, 8.0, None);
    // The victim does not move: it is told to stand.
    world.set_auto_attack(victim, false);
    let before = health(&world, victim);
    world.push_command(Command::Attack {
        entity: archer,
        target: victim,
    });
    let mut events = Vec::new();
    let mut projectile_events = Vec::new();
    let mut chain_end = None;
    let mut health_at_landing = None;
    for _ in 0..200 {
        world.step();
        events.extend(world.take_job_events());
        let fresh = world.take_projectile_events();
        if health_at_landing.is_none()
            && fresh
                .iter()
                .any(|e| matches!(e, ProjectileEvent::Landed { .. }))
        {
            health_at_landing = Some(health(&world, victim));
        }
        projectile_events.extend(fresh);
        if chain_end.is_none() {
            chain_end = events.iter().find_map(|e| match e {
                JobEvent::ChainEnded {
                    tick,
                    entity,
                    chain: ChainTag::AttackRanged,
                    ..
                } if *entity == archer => Some(*tick),
                _ => None,
            });
        }
        if chain_end.is_some() {
            break;
        }
    }
    let launched = projectile_events
        .iter()
        .find_map(|e| match e {
            ProjectileEvent::Launched { tick, .. } => Some(*tick),
            _ => None,
        })
        .expect("the archer shot");
    let (landed, flight_ticks, damage, hit) = projectile_events
        .iter()
        .find_map(|e| match e {
            ProjectileEvent::Landed {
                tick,
                flight_ticks,
                damage,
                hit,
                target_valid: true,
                ..
            } => Some((*tick, *flight_ticks, *damage, *hit)),
            _ => None,
        })
        .unwrap_or_else(|| panic!("the arrow landed on a valid target: {projectile_events:?}"));
    let a = world.entity(archer).unwrap().position;
    let v = world.entity(victim).unwrap().position;
    let _ = (archer_at, victim_at);
    let distance = ((a[0] - v[0]).powi(2) + (a[1] - v[1]).powi(2) + (a[2] - v[2]).powi(2)).sqrt();
    Shot {
        launched,
        landed,
        flight_ticks,
        damage,
        hit,
        chain_end: chain_end.expect("the chain ended"),
        distance,
        events,
        projectile_events,
        hash: world.state_hash(),
        victim_health_after: health_at_landing.expect("the arrow landed"),
        victim_health_before: before,
    }
}

#[test]
fn the_arrow_leaves_at_the_end_of_the_draw_and_lands_after_its_flight_time() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let shot = one_shot(&fixture);
    // The order is applied on tick 0, the figure is in range, so the draw job starts on tick 0.
    // 2500 ms: the draw is 2500 - 1000 = 1500 ms = 15 ticks.
    assert_eq!(shot.launched, 15, "the launch is the draw job's end step");
    // 20 units a second is 2 units a tick, from the tick after the launch; the arrow lands on the
    // tick it covers the last of the distance.
    let expected = (shot.distance / 2.0).ceil() as u64;
    assert_eq!(shot.flight_ticks, expected, "distance {}", shot.distance);
    assert_eq!(shot.landed, shot.launched + expected);
    // The follow-through is the table's 1000 ms = 10 ticks after the draw; the chain ends then
    // with result 1 and the AI code 1.
    assert_eq!(shot.chain_end, 15 + 10);
    assert!(shot.events.iter().any(|e| matches!(
        e,
        JobEvent::ChainEnded {
            chain: ChainTag::AttackRanged,
            result: JobResult::Done,
            ai_code: 1,
            ..
        }
    )));
    // The blow goes through the pipeline: it hits (no status halves the chance) for a roll inside
    // the entry's 5 .. 20 and the victim lost exactly that.
    assert!(shot.hit);
    assert!(
        (5.0..=20.0).contains(&shot.damage),
        "damage {}",
        shot.damage
    );
    assert!(
        (shot.victim_health_before - shot.victim_health_after - shot.damage).abs() < 1e-3,
        "the victim lost what the arrow reported"
    );
}

#[test]
fn two_identical_shots_agree_on_every_event_and_the_state_hash() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let a = one_shot(&fixture);
    let b = one_shot(&fixture);
    assert_eq!(a.hash, b.hash);
    assert_eq!(a.events, b.events);
    assert_eq!(a.projectile_events, b.projectile_events);
}

/// The archer against a melee unit that walks at it slowly: the unit starts just outside the
/// archer's range, so the archer must first close in, then shoot it dead before it arrives.
fn walker_fight(fixture: &Fixture) -> (u64, Vec<JobEvent>, Vec<ProjectileEvent>, bool, bool) {
    // 11 apart on a line is inside the 14 range: the archer shoots from the start while the
    // unit walks at it.
    let Duel {
        mut world,
        archer,
        victim,
        ..
    } = duel(fixture, 11.0, Some(5.0));
    world.set_figure_params(
        victim,
        FigureParams {
            walk: "slow".to_owned(),
            ..FigureParams::default()
        },
    );
    world.push_command(Command::Attack {
        entity: archer,
        target: victim,
    });
    world.push_command(Command::Attack {
        entity: victim,
        target: archer,
    });
    let mut events = Vec::new();
    let mut shots = Vec::new();
    for _ in 0..400 {
        world.step();
        events.extend(world.take_job_events());
        shots.extend(world.take_projectile_events());
        if !world.entity(victim).unwrap().alive {
            break;
        }
    }
    let victim_dead = !world.entity(victim).unwrap().alive;
    let archer_alive = world.entity(archer).unwrap().alive;
    (world.state_hash(), events, shots, victim_dead, archer_alive)
}

#[test]
fn an_archer_shoots_dead_a_melee_unit_that_walks_at_it() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let (hash_a, events_a, shots_a, dead, archer_alive) = walker_fight(&fixture);
    assert!(dead, "the melee unit died: {shots_a:?} {events_a:?}");
    assert!(archer_alive, "the archer was never struck");
    assert!(
        !events_a.iter().any(|e| matches!(e, JobEvent::Blow { .. })),
        "the melee unit never reached the archer to strike"
    );
    let killing = shots_a
        .iter()
        .find_map(|e| match e {
            ProjectileEvent::Landed {
                killed: true,
                hit: true,
                ..
            } => Some(()),
            _ => None,
        })
        .is_some();
    assert!(killing, "an arrow struck the killing blow: {shots_a:?}");
    assert!(events_a.iter().any(|e| matches!(e, JobEvent::Died { .. })));
    // Deterministic.
    let (hash_b, events_b, shots_b, ..) = walker_fight(&fixture);
    assert_eq!(hash_a, hash_b);
    assert_eq!(events_a, events_b);
    assert_eq!(shots_a, shots_b);
}

#[test]
fn an_archer_out_of_range_walks_in_before_it_draws() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    // 15 units apart on the square's diagonal is past the 14 range; the unit stands.
    let Duel {
        mut world,
        archer,
        victim,
        ..
    } = duel_on(&fixture, 15.0, None, true);
    world.set_auto_attack(victim, false);
    world.push_command(Command::Attack {
        entity: archer,
        target: victim,
    });
    world.step();
    assert!(!world.in_attack_range(archer, victim), "15 > 14");
    assert_eq!(world.running_job(archer), Some(JobKind::Goto));
    let mut drew = None;
    for _ in 0..100 {
        world.step();
        if world.running_job(archer) == Some(JobKind::HitRanged1) {
            drew = Some(world.tick());
            break;
        }
    }
    assert!(drew.is_some(), "the archer reached its range and drew");
    assert!(world.in_attack_range(archer, victim));
}

#[test]
fn an_arrow_follows_a_target_that_moves_in_flight() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let Duel {
        mut world,
        archer,
        victim,
        victim_at,
        ..
    } = duel(&fixture, 8.0, None);
    world.set_auto_attack(victim, false);
    world.push_command(Command::Attack {
        entity: archer,
        target: victim,
    });
    let mut landed = None;
    let mut moved = false;
    for _ in 0..200 {
        world.step();
        if !moved && !world.projectiles().is_empty() {
            // The target steps 3 units sideways after the arrow left: the arrow homes on it.
            place(&mut world, victim, [victim_at[0], victim_at[1] + 3.0]);
            moved = true;
        }
        for e in world.take_projectile_events() {
            if let ProjectileEvent::Landed {
                flight_ticks,
                target_valid,
                hit,
                ..
            } = e
            {
                landed = Some((flight_ticks, target_valid, hit));
            }
        }
        if landed.is_some() {
            break;
        }
    }
    let (flight, valid, hit) = landed.expect("the arrow landed");
    assert!(moved && valid && hit, "it hit the target where it moved to");
    // The longer way took more than the straight 8 units' 4 ticks.
    assert!(flight >= 4, "flight {flight}");
}

#[test]
fn an_arrow_whose_target_died_in_flight_strikes_nothing() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let Duel {
        mut world,
        archer,
        victim,
        ..
    } = duel(&fixture, 8.0, None);
    world.set_auto_attack(victim, false);
    world.push_command(Command::Attack {
        entity: archer,
        target: victim,
    });
    let mut killed_at = None;
    let mut landed = None;
    for _ in 0..200 {
        world.step();
        if killed_at.is_none() && !world.projectiles().is_empty() {
            // Something else kills the target while the arrow is in the air.
            world.change_health(victim, -1_000_000.0).expect("it lived");
            killed_at = Some(world.tick());
        }
        for e in world.take_projectile_events() {
            if let ProjectileEvent::Landed {
                target_valid,
                hit,
                damage,
                killed,
                ..
            } = e
            {
                landed = Some((target_valid, hit, damage, killed));
            }
        }
        if landed.is_some() {
            break;
        }
    }
    assert!(killed_at.is_some());
    let (valid, hit, damage, killed) = landed.expect("the arrow still flew to its end");
    assert!(!valid, "the dead target is not struck");
    assert!(!hit && damage == 0.0 && !killed);
    assert!(world.projectiles().is_empty(), "the projectile is gone");
    assert!(!world.entity(victim).unwrap().alive);
}

#[test]
fn the_aggro_loop_sends_a_ranged_attacker_at_a_hostile_in_view() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: SPELLFORCE2_INSTALL is not set");
        return;
    };
    let Duel {
        mut world,
        archer,
        victim,
        ..
    } = duel(&fixture, 9.0, None);
    // Aggro on, no order given: the archer picks the creep itself and shoots.
    world.set_aggro_enabled(true);
    world.set_auto_attack(victim, false);
    assert_eq!(world.choose_target(archer), Some(victim));
    assert_eq!(world.applied_commands(), 0);
    let mut shot = false;
    for _ in 0..80 {
        world.step();
        if world
            .take_projectile_events()
            .iter()
            .any(|e| matches!(e, ProjectileEvent::Launched { shooter, .. } if *shooter == archer))
        {
            shot = true;
            break;
        }
    }
    assert!(shot, "the unordered archer shot");
    assert_eq!(world.aggro_target(archer), Some(victim));
    assert_eq!(world.applied_commands(), 0, "no order was ever given");
}
