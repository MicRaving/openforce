// SPDX-License-Identifier: GPL-3.0-or-later
//! The job machine on the Gold stack (`SF2-WORLD-JOBS`, `SF2-RULES-C-JOBS`): a figure walks across
//! `p301`'s terrain around a blocked area and arrives, two figures fight to a death through
//! `Attack` commands with the blow at 55 % of the attack duration, the corpse rots on schedule,
//! and cancels, die flags and the shipped base values behave as specified. Without
//! `SPELLFORCE2_INSTALL` the tests report that they skipped.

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
use sf2_game::grid::NODE_BLOCKED;
use sf2_game::job::Job;
use sf2_game::path::Search;
use sf2_game::stats::FigureStats;
use sf2_game::{
    ChainTag, Command, DeathFlags, EntityClass, EntityId, FigureParams, GameValues, JobEvent,
    JobKind, JobResult, PathOutcome, Phase, Product, Rng, World, NODE_FREE,
};
use sf2_pak::products::Campaign;
use sf2_pak::profile::{Installs, ProductMount};

fn install() -> Option<PathBuf> {
    let raw = std::env::var("SPELLFORCE2_INSTALL").ok()?;
    let path = PathBuf::from(raw);
    path.is_dir().then_some(path)
}

struct Fixture {
    mount: ProductMount,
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
    Some(Fixture {
        mount,
        image,
        stack,
    })
}

fn world(fixture: &Fixture) -> World {
    let map = sf2_map::Map::parse(&fixture.image).expect("the map parses");
    let mut world = World::load(&map, &fixture.stack, Product::Gold).expect("the world loads");
    world.seed_rng(Rng::from_words(0x1234, 0x5678, 0x9abc));
    // These tests drive the job machine with explicit orders; the aggro loop
    // (`tests/aggro.rs`) would send hostile idle figures after the walkers.
    world.set_aggro_enabled(false);
    world
}

const NODE: f32 = 0.7;

fn centre(node: (u32, u32)) -> [f32; 2] {
    [(node.0 as f32 + 0.5) * NODE, (node.1 as f32 + 0.5) * NODE]
}

fn at(world: &World, id: EntityId) -> [f32; 2] {
    let e = world.entity(id).unwrap();
    [e.position[0], e.position[2]]
}

fn place(world: &mut World, id: EntityId, to: [f32; 2]) {
    let e = world.entity_mut(id).unwrap();
    e.position[0] = to[0];
    e.position[2] = to[1];
}

/// Two nodes on one row with a wall of blocked nodes between them and a longer way round.
fn find_detour(world: &World) -> ((u32, u32), (u32, u32)) {
    let grid = world.nodes();
    let near_something = |p: [f32; 2]| {
        world.entities().iter().any(|e| {
            e.alive
                && matches!(e.class, EntityClass::Figure | EntityClass::Building)
                && (e.position[0] - p[0]).hypot(e.position[2] - p[1]) < 6.0
        })
    };
    for y in 8..grid.height().saturating_sub(8) {
        let mut x = 8;
        while x + 16 < grid.width() {
            if grid.state(x, y) == Some(NODE_BLOCKED) && grid.state(x - 1, y) != Some(NODE_BLOCKED)
            {
                let mut end = x;
                while grid.state(end + 1, y) == Some(NODE_BLOCKED) {
                    end += 1;
                }
                let wall = end - x + 1;
                // Free nodes (clear of the wall's rim) three nodes before and after the run.
                let (a, b) = ((x - 3, y), (end + 3, y));
                if (3..=10).contains(&wall)
                    && grid.state(a.0, a.1) == Some(NODE_FREE)
                    && grid.state(b.0, b.1) == Some(NODE_FREE)
                    && !near_something(centre(a))
                    && !near_something(centre(b))
                {
                    let mut search = Search::new(a, b, NODE_FREE);
                    if let (_, Some(PathOutcome::Found(nodes))) = search.step(grid, 200_000) {
                        if nodes.len() >= (wall + 6 + 8) as usize && nodes.len() <= 120 {
                            return (a, b);
                        }
                    }
                }
                x = end;
            }
            x += 1;
        }
    }
    panic!("p301 has no wall to walk around");
}

/// One walk: the events, the length walked, the tick it ended on and the state hash.
struct Walk {
    events: Vec<JobEvent>,
    travelled: f32,
    ticks: u64,
    start: [f32; 2],
    end: [f32; 2],
    goal: [f32; 2],
    hash: u64,
}

fn walk_around_the_wall(fixture: &Fixture) -> Walk {
    let mut world = world(fixture);
    let (a, b) = find_detour(&world);
    let id = world
        .entities()
        .iter()
        .find(|e| e.class == EntityClass::Figure && e.alive)
        .expect("p301 places figures")
        .id;
    place(&mut world, id, centre(a));
    let (start, goal) = (centre(a), centre(b));
    world.push_command(Command::Goto {
        entity: id,
        target: goal,
    });
    let mut events = Vec::new();
    let mut travelled = 0.0;
    let mut last = start;
    let mut ticks = 0;
    for tick in 0..3000u64 {
        world.step();
        let now = at(&world, id);
        travelled += (now[0] - last[0]).hypot(now[1] - last[1]);
        last = now;
        let node = ((now[0] / NODE) as u32, (now[1] / NODE) as u32);
        assert_ne!(
            world.nodes().state(node.0, node.1),
            Some(NODE_BLOCKED),
            "tick {tick}: the walker stands on a blocked node"
        );
        events.extend(world.take_job_events());
        if events.iter().any(|e| {
            matches!(
                e,
                JobEvent::ChainEnded {
                    chain: ChainTag::Goto,
                    ..
                }
            )
        }) {
            ticks = tick + 1;
            break;
        }
    }
    assert_eq!(world.chains_of(id), vec![ChainTag::Idle], "back to idle");
    Walk {
        events,
        travelled,
        ticks,
        start,
        end: at(&world, id),
        goal,
        hash: world.state_hash(),
    }
}

#[test]
fn a_figure_walks_around_a_blocked_area_and_arrives_exactly() {
    let Some(fixture) = fixture() else {
        eprintln!("skipped: set SPELLFORCE2_INSTALL to the SpellForce 2 Gold folder");
        return;
    };
    let walk = walk_around_the_wall(&fixture);
    assert!(
        matches!(
            walk.events.last(),
            Some(JobEvent::ChainEnded {
                chain: ChainTag::Goto,
                result: JobResult::Done,
                ..
            })
        ),
        "{:?}",
        walk.events
    );
    assert_eq!(walk.end, walk.goal, "arrives on the destination");
    let straight = (walk.goal[0] - walk.start[0]).hypot(walk.goal[1] - walk.start[1]);
    assert!(
        walk.travelled > straight * 1.1,
        "went around: {} walked for {} straight",
        walk.travelled,
        straight
    );
    // The normal walk type runs at 4.8 world units a second: 0.48 a tick, and never faster.
    let per_tick = 4.8 * 0.1;
    let least = (walk.travelled / per_tick).floor() as u64;
    assert!(
        walk.ticks >= least && walk.ticks <= least + 4,
        "{} ticks for {} units",
        walk.ticks,
        walk.travelled
    );
    // The same inputs give the same walk, bit for bit.
    let again = walk_around_the_wall(&fixture);
    assert_eq!(again.hash, walk.hash);
    assert_eq!(again.events, walk.events);
}

/// Two fighters from `p301`'s own figures, with the stats and melee attacks of the first two NPC
/// records that have damage, standing `gap` world units apart on free ground.
fn duel(fixture: &Fixture, gap: f32) -> (World, [EntityId; 2], [AttackEntry; 2]) {
    let mut world = world(fixture);
    let ids: Vec<EntityId> = world
        .entities()
        .iter()
        .filter(|e| e.class == EntityClass::Figure)
        .map(|e| e.id)
        .take(2)
        .collect();
    assert_eq!(ids.len(), 2, "p301 places figures");
    let mut fighters = Vec::new();
    for resolved in fixture.stack.iter_chunk(9005) {
        let Some(base) = UnitBase::of(resolved.record) else {
            continue;
        };
        let list = AttackEntry::list_of(resolved.record);
        let Some(melee) = AttackEntry::first_melee(&list, true) else {
            continue;
        };
        // A hard-hitting, soft-skinned pair: the fight must end, not stall on armour.
        let stats = FigureStats::from_unit(&base, 1).expect("unit numbers");
        fighters.push((stats, melee.clone()));
        if fighters.len() == 2 {
            break;
        }
    }
    for (id, (stats, attack)) in ids.iter().zip(&fighters) {
        assert!(world.attach_stats(*id, stats.clone()));
        world.attach_attack(*id, attack.clone());
    }
    // Stand the second figure `gap` units from the first, on a free node.
    let from = at(&world, ids[0]);
    let spot = (0..32)
        .map(|k| {
            let angle = k as f32 * std::f32::consts::TAU / 32.0;
            [from[0] + gap * angle.cos(), from[1] + gap * angle.sin()]
        })
        .find(|p| {
            let node = ((p[0] / NODE) as u32, (p[1] / NODE) as u32);
            world.nodes().state(node.0, node.1) == Some(NODE_FREE)
        })
        .expect("free ground near the first figure");
    place(&mut world, ids[1], spot);
    // Nobody else stands in the way of the duel.
    let others: Vec<EntityId> = world
        .entities()
        .iter()
        .filter(|e| e.id != ids[0] && e.id != ids[1] && e.class == EntityClass::Figure)
        .map(|e| e.id)
        .collect();
    for other in others {
        world.remove_entity(other);
    }
    (
        world,
        [ids[0], ids[1]],
        [fighters[0].1.clone(), fighters[1].1.clone()],
    )
}

/// A whole fight: the AI (this loop) orders the next attack when a melee chain ends in a blow.
fn fight(fixture: &Fixture) -> (u64, Vec<JobEvent>, [AttackEntry; 2], [EntityId; 2]) {
    let (mut world, ids, attacks) = duel(fixture, 9.0);
    assert!(
        world.gap(ids[0], ids[1]).unwrap() > 3.0,
        "they start out of reach and must walk up"
    );
    world.push_command(Command::Attack {
        entity: ids[0],
        target: ids[1],
    });
    world.push_command(Command::Attack {
        entity: ids[1],
        target: ids[0],
    });
    let mut log = Vec::new();
    for _ in 0..6000 {
        world.step();
        let events = world.take_job_events();
        for event in &events {
            if let JobEvent::ChainEnded {
                entity,
                chain: ChainTag::AttackMelee,
                result: JobResult::Done,
                ..
            } = event
            {
                let other = if *entity == ids[0] { ids[1] } else { ids[0] };
                let both_alive =
                    world.entity(*entity).unwrap().alive && world.entity(other).unwrap().alive;
                if both_alive {
                    world.push_command(Command::Attack {
                        entity: *entity,
                        target: other,
                    });
                }
            }
        }
        let removed = events.iter().any(|e| matches!(e, JobEvent::Removed { .. }));
        log.extend(events);
        if removed {
            break;
        }
    }
    (world.state_hash(), log, attacks, ids)
}

#[test]
fn two_figures_fight_to_a_death_blows_at_55_percent_and_the_corpse_rots() {
    let Some(fixture) = fixture() else {
        return;
    };
    let (hash, log, attacks, ids) = fight(&fixture);
    let blows: Vec<&JobEvent> = log
        .iter()
        .filter(|e| matches!(e, JobEvent::Blow { .. }))
        .collect();
    assert!(blows.len() >= 2, "a fight has blows: {log:?}");
    for blow in &blows {
        let JobEvent::Blow {
            tick,
            job_start,
            attacker,
            ..
        } = blow
        else {
            panic!("a blow")
        };
        let attack = &attacks[usize::from(*attacker == ids[1])];
        let expected = Job::melee(0, attack.duration_ms, 1.0).blow.unwrap();
        assert_eq!(
            tick - job_start,
            expected,
            "the blow lands at round(0.55 x the duration) after the job starts"
        );
    }
    let first_blow = match blows[0] {
        JobEvent::Blow { tick, .. } => *tick,
        _ => panic!("a blow"),
    };
    assert!(
        first_blow >= 6,
        "they walked up first: blow at tick {first_blow}"
    );
    assert!(
        blows
            .iter()
            .any(|b| matches!(b, JobEvent::Blow { hit: true, damage, .. } if *damage > 0.0)),
        "damage landed"
    );
    let died: Vec<(u64, EntityId)> = log
        .iter()
        .filter_map(|e| match e {
            JobEvent::Died { tick, entity } => Some((*tick, *entity)),
            _ => None,
        })
        .collect();
    assert!(!died.is_empty(), "the fight ends in a death");
    let (died_at, dead) = died[0];
    let removed_at = log
        .iter()
        .find_map(|e| match e {
            JobEvent::Removed { tick, entity } if *entity == dead => Some(*tick),
            _ => None,
        })
        .expect("the corpse is removed");
    // 10 ticks of the die job, then the rot job to T = 190 ticks (the table value of job 11).
    assert_eq!(removed_at - died_at, 190);
    // Deterministic: the same fight again, event for event.
    let (hash_b, log_b, _, _) = fight(&fixture);
    assert_eq!(hash, hash_b);
    assert_eq!(log, log_b);
}

#[test]
fn a_dying_figure_passes_dying_corpse_and_gone_on_schedule() {
    let Some(fixture) = fixture() else {
        return;
    };
    let (mut world, ids, _) = duel(&fixture, 2.0);
    let victim = ids[1];
    assert_eq!(world.figure_phase(victim), Phase::Alive);
    world.change_health(victim, -1.0e9).unwrap();
    world.step(); // the scan sees the death
    assert_eq!(world.figure_phase(victim), Phase::Dying);
    assert_eq!(world.running_job(victim), Some(JobKind::Die));
    let died = world.tick() - 1;
    while world.tick() < died + 10 {
        world.step();
        assert_eq!(world.figure_phase(victim), Phase::Dying, "{}", world.tick());
    }
    world.step();
    assert_eq!(world.figure_phase(victim), Phase::Corpse);
    assert_eq!(world.running_job(victim), Some(JobKind::CorpseRot));
    while world.tick() <= died + 190 {
        assert_eq!(world.figure_phase(victim), Phase::Corpse);
        world.step();
    }
    assert_eq!(world.figure_phase(victim), Phase::Gone);
    assert!(!world.entity(victim).unwrap().alive);
}

/// Kill the second figure with these flags; how many ticks pass from the death to its removal.
fn ticks_to_removal(fixture: &Fixture, flags: DeathFlags, single_player: bool) -> u64 {
    let (mut world, ids, _) = duel(fixture, 2.0);
    world.set_single_player(single_player);
    world.set_figure_params(
        ids[1],
        FigureParams {
            death: flags,
            ..FigureParams::default()
        },
    );
    world.change_health(ids[1], -1.0e9).unwrap();
    let mut died = None;
    for _ in 0..5000 {
        world.step();
        for event in world.take_job_events() {
            match event {
                JobEvent::Died { tick, .. } => died = Some(tick),
                JobEvent::Removed { tick, .. } => return tick - died.unwrap(),
                _ => {}
            }
        }
    }
    panic!("never removed");
}

#[test]
fn die_and_rot_times_follow_the_figures_flags() {
    let Some(fixture) = fixture() else {
        return;
    };
    let base = DeathFlags::default();
    // No flags: 10 ticks and the table's 190 for the corpse.
    assert_eq!(ticks_to_removal(&fixture, base, true), 190);
    // Short die: 5 ticks, no corpse. Long die: 30 ticks (10 for class 5), no corpse.
    assert_eq!(
        ticks_to_removal(
            &fixture,
            DeathFlags {
                short: true,
                ..base
            },
            true
        ),
        5
    );
    assert_eq!(
        ticks_to_removal(&fixture, DeathFlags { long: true, ..base }, true),
        30
    );
    assert_eq!(
        ticks_to_removal(
            &fixture,
            DeathFlags {
                long: true,
                class: 5,
                ..base
            },
            true
        ),
        10
    );
    // Class 2 or 3: 1800 ticks from the start of the die job; class 3 in single player: 3600.
    let class = |class| DeathFlags { class, ..base };
    assert_eq!(ticks_to_removal(&fixture, class(2), true), 1800);
    assert_eq!(ticks_to_removal(&fixture, class(3), false), 1800);
    assert_eq!(ticks_to_removal(&fixture, class(3), true), 3600);
}

#[test]
fn a_cancel_is_soft_before_the_blow_hard_always_and_a_landed_blow_runs_on() {
    let Some(fixture) = fixture() else {
        return;
    };
    let blow_offset = |attack: &AttackEntry| Job::melee(0, attack.duration_ms, 1.0).blow.unwrap();
    let length = |attack: &AttackEntry| Job::melee(0, attack.duration_ms, 1.0).length();

    // Soft cancel before the blow: the job is dropped at once, no blow lands.
    let (mut world, ids, attacks) = duel(&fixture, 2.0);
    world.push_command(Command::Attack {
        entity: ids[0],
        target: ids[1],
    });
    world.step();
    assert_eq!(world.running_job(ids[0]), Some(JobKind::HitMelee));
    world.push_command(Command::Goto {
        entity: ids[0],
        target: at(&world, ids[0]),
    });
    world.step();
    let events = world.take_job_events();
    assert!(events.iter().any(|e| matches!(
        e,
        JobEvent::ChainEnded {
            chain: ChainTag::AttackMelee,
            result: JobResult::Aborted,
            ..
        }
    )));
    assert!(!events.iter().any(|e| matches!(e, JobEvent::Blow { .. })));

    // Soft cancel after the blow: the job runs to its end, then the chain finishes aborted.
    let (mut world, ids, attacks_b) = duel(&fixture, 2.0);
    assert_eq!(attacks_b[0], attacks[0]);
    world.push_command(Command::Attack {
        entity: ids[0],
        target: ids[1],
    });
    let start = world.tick();
    while world.tick() <= start + blow_offset(&attacks[0]) {
        world.step();
    }
    assert!(world
        .take_job_events()
        .iter()
        .any(|e| matches!(e, JobEvent::Blow { attacker, .. } if *attacker == ids[0])));
    world.push_command(Command::Goto {
        entity: ids[0],
        target: at(&world, ids[0]),
    });
    world.step();
    assert_eq!(
        world.running_job(ids[0]),
        Some(JobKind::HitMelee),
        "the landed blow is not cut short by a soft cancel"
    );
    while world.tick() <= start + length(&attacks[0]) + 1 {
        world.step();
    }
    let ended = world.take_job_events();
    assert!(ended.iter().any(|e| matches!(
        e,
        JobEvent::ChainEnded {
            chain: ChainTag::AttackMelee,
            result: JobResult::Aborted,
            ..
        }
    )));

    // Hard cancel (Stop) after the blow: gone at once, back to idle.
    let (mut world, ids, _) = duel(&fixture, 2.0);
    world.push_command(Command::Attack {
        entity: ids[0],
        target: ids[1],
    });
    let start = world.tick();
    while world.tick() <= start + blow_offset(&attacks[0]) {
        world.step();
    }
    world.push_command(Command::Stop { entity: ids[0] });
    world.step();
    assert_eq!(world.chains_of(ids[0]), vec![ChainTag::Idle]);
    assert_eq!(world.running_job(ids[0]), Some(JobKind::Idle));
}

#[test]
fn stop_halts_a_walk_in_place() {
    let Some(fixture) = fixture() else {
        return;
    };
    let (mut world, ids, _) = duel(&fixture, 2.0);
    let start = at(&world, ids[0]);
    world.push_command(Command::Goto {
        entity: ids[0],
        target: [start[0] + 20.0, start[1]],
    });
    for _ in 0..5 {
        world.step();
    }
    assert_eq!(world.chains_of(ids[0]), vec![ChainTag::Goto]);
    assert_eq!(world.running_job(ids[0]), Some(JobKind::Goto));
    world.push_command(Command::Stop { entity: ids[0] });
    world.step();
    let halted = at(&world, ids[0]);
    for _ in 0..5 {
        world.step();
    }
    assert_eq!(at(&world, ids[0]), halted);
    assert_eq!(world.chains_of(ids[0]), vec![ChainTag::Idle]);
}

#[test]
fn a_walker_does_not_pass_through_another_figure() {
    let Some(fixture) = fixture() else {
        return;
    };
    let (mut world, ids, _) = duel(&fixture, 6.0);
    // The second figure stands still; the first walks to the far side of it and may never come
    // closer than the two cylinders' radii.
    let from = at(&world, ids[0]);
    let blocker = at(&world, ids[1]);
    let beyond = [
        blocker[0] + (blocker[0] - from[0]),
        blocker[1] + (blocker[1] - from[1]),
    ];
    let least = world.figure_radius(ids[0]) + world.figure_radius(ids[1]);
    world.push_command(Command::Goto {
        entity: ids[0],
        target: beyond,
    });
    for _ in 0..400 {
        world.step();
        let now = at(&world, ids[0]);
        let d = (now[0] - blocker[0]).hypot(now[1] - blocker[1]);
        assert!(
            d >= least - 1e-3,
            "inside the other cylinder: {d} < {least}"
        );
    }
}

#[test]
fn the_shipped_base_values_are_the_defaults() {
    let Some(fixture) = fixture() else {
        return;
    };
    let key = fixture
        .mount
        .mount()
        .keys()
        .into_iter()
        .find(|key| key.to_ascii_lowercase().ends_with("gdbasevalues.xml"))
        .expect("the install ships gdbasevalues.xml")
        .to_owned();
    let bytes = fixture.mount.read(&key).expect("the file reads");
    let text = String::from_utf8_lossy(&bytes);
    let read = GameValues::from_xml(&text);
    let shipped = GameValues::shipped();
    assert_eq!(read.walk_types(), shipped.walk_types());
    for kind in [
        JobKind::Idle,
        JobKind::Goto,
        JobKind::HitMelee,
        JobKind::Die,
        JobKind::CorpseRot,
    ] {
        assert_eq!(read.job_ticks(kind), shipped.job_ticks(kind), "{kind:?}");
    }
    assert_eq!(read.job_ticks(JobKind::Die), 10);
    assert_eq!(read.job_ticks(JobKind::CorpseRot), 190);
}
