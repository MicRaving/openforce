// SPDX-License-Identifier: GPL-3.0-or-later
//! MP-01: the world hash. Two identical runs agree at every 16th tick, a one-bit change in one
//! figure is caught and attributed to the figure table, every field of a figure is in the hash,
//! and two runs on different threads with different allocation histories agree. No game data
//! needed (a flat grid, 640 figures so the parallel pass of `World::step` is exercised too); the
//! real-map proofs are in `sf-scriptapi/tests/mp_sync.rs`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::figure::{Figure, HateEntry};
use sf_game::job::JobTable;
use sf_game::map::MapGrid;
use sf_game::sync::{Subsystem, SyncReport};
use sf_game::{Cell, GridPlanner, World};

const SIDE: u16 = 128;

fn world(figures: u16) -> World {
    let mut w = World::new(MapGrid::flat(SIDE), JobTable::from_millis(&[]));
    for i in 0..figures {
        let at = Cell::new(4 + i % 100, 4 + (i / 100) * 6);
        let mut f = Figure {
            owner: 1 + i % 3,
            cell: at,
            destination: at,
            ..Figure::default()
        };
        f.stats.life.base = 100 + i;
        let slot = i + 1;
        w.insert(slot, f);
        w.start_idle(slot);
    }
    w.visibility.enable(&[1, 2, 3], SIDE);
    w
}

/// The command list: a pure function of the tick, so every run issues the same orders.
fn commands(w: &mut World, tick: u64, figures: u16) {
    if tick % 23 == 5 {
        for k in 0..figures.min(40) {
            let slot = 1 + (tick as u16).wrapping_mul(7).wrapping_add(k * 13) % figures;
            let to = Cell::new(
                3 + (tick.wrapping_mul(31).wrapping_add(u64::from(k) * 17) % 120) as u16,
                3 + (tick.wrapping_mul(19).wrapping_add(u64::from(k) * 29) % 120) as u16,
            );
            w.order_walk(slot, to, k % 2 == 0);
        }
    }
    if tick % 211 == 9 {
        w.transfer_good(1, 0, sf_game::rts::good::WOOD, 25, true);
    }
}

/// Run `ticks` ticks, the report at every 16th.
fn run(w: &mut World, ticks: u64, figures: u16) -> Vec<SyncReport> {
    let mut out = Vec::new();
    for _ in 0..ticks {
        let t = w.tick;
        commands(w, t, figures);
        w.step(&mut GridPlanner);
        if w.tick.is_multiple_of(16) {
            out.push(w.sync_report());
        }
    }
    out
}

fn assert_same(a: &[SyncReport], b: &[SyncReport]) {
    assert_eq!(a.len(), b.len());
    for (x, y) in a.iter().zip(b) {
        assert_eq!(
            x.differing(y),
            Vec::<Subsystem>::new(),
            "diverged at tick {} in {:?}",
            x.tick,
            x.differing(y)
        );
        assert_eq!(x.total(), y.total());
    }
}

#[test]
fn two_identical_runs_agree_at_every_sixteenth_tick() {
    let (mut a, mut b) = (world(640), world(640));
    let ra = run(&mut a, 640, 640);
    let rb = run(&mut b, 640, 640);
    assert_eq!(ra.len(), 40);
    assert_same(&ra, &rb);
    // And the hash moves: the run is not a constant.
    assert_ne!(ra[0].total(), ra[39].total());
    assert_ne!(
        ra[0].part(Subsystem::Figures),
        ra[39].part(Subsystem::Figures)
    );
}

#[test]
fn runs_on_other_threads_with_other_allocation_histories_agree() {
    let main = {
        let mut w = world(640);
        run(&mut w, 480, 640)
    };
    let handles: Vec<_> = (0..3)
        .map(|n| {
            std::thread::Builder::new()
                .name(format!("sync-{n}"))
                // A different stack and heap history per thread: junk allocated and dropped,
                // a throwaway world stepped, before the real one is built.
                .stack_size(4 << 20)
                .spawn(move || {
                    let junk: Vec<Vec<u8>> =
                        (0..(50 + 70 * n)).map(|i| vec![i as u8; 997 + i]).collect();
                    let mut other = world(200 + 50 * n as u16);
                    run(&mut other, 40 + 10 * n as u64, 200 + 50 * n as u16);
                    drop(junk);
                    drop(other);
                    let mut w = world(640);
                    run(&mut w, 480, 640)
                })
                .unwrap()
        })
        .collect();
    for h in handles {
        assert_same(&main, &h.join().unwrap());
    }
}

#[test]
fn a_one_bit_change_in_one_figure_is_caught_and_attributed() {
    let (mut a, mut b) = (world(64), world(64));
    run(&mut a, 160, 64);
    run(&mut b, 160, 64);
    assert_eq!(a.sync_report(), b.sync_report());
    // One bit of one figure's life.
    let before = b.sync_report();
    b.figure_mut(17).unwrap().stats.life.base ^= 1;
    let after = b.sync_report();
    assert_ne!(a.sync_hash(), b.sync_hash());
    assert_eq!(a.sync_report().differing(&after), vec![Subsystem::Figures]);
    assert_eq!(before.differing(&after), vec![Subsystem::Figures]);
    // Putting the bit back puts the hash back.
    b.figure_mut(17).unwrap().stats.life.base ^= 1;
    assert_eq!(a.sync_report(), b.sync_report());
}

#[test]
fn every_subsystem_names_itself_when_it_alone_changes() {
    let mut base = world(64);
    run(&mut base, 48, 64);
    let reference = base.sync_report();
    type Change = (Subsystem, Box<dyn Fn(&mut World)>);
    let changes: Vec<Change> = vec![
        (Subsystem::Core, Box::new(|w| w.difficulty = 1)),
        (Subsystem::Core, Box::new(|w| w.tick += 1)),
        (Subsystem::Core, Box::new(|w| w.weather_roll ^= 1)),
        (
            Subsystem::Grid,
            Box::new(|w| {
                let c = Cell::new(10, 10);
                let flags = w.grid.cell(c).unwrap().flags ^ 0x4000;
                w.grid.set_dynamic(c, flags, 1, 0xFF);
            }),
        ),
        (
            Subsystem::Rts,
            Box::new(|w| {
                w.transfer_good(2, 1, sf_game::rts::good::STONE, 1, true);
            }),
        ),
        (
            Subsystem::Visibility,
            Box::new(|w| w.visibility.reveal_all(2)),
        ),
        (
            Subsystem::Figures,
            Box::new(|w| w.figure_mut(3).unwrap().cell.x ^= 1),
        ),
        (
            Subsystem::Players,
            Box::new(|w| {
                w.claimed_monuments.push(sf_game::ClaimedMonument {
                    cell: Cell::new(9, 9),
                    player: 2,
                })
            }),
        ),
        (
            Subsystem::Ai,
            Box::new(|w| w.ai.first_trigger = !w.ai.first_trigger),
        ),
    ];
    for (i, (want, change)) in changes.iter().enumerate() {
        let mut w = world(64);
        run(&mut w, 48, 64);
        assert_eq!(w.sync_report(), reference, "case {i} starts equal");
        change(&mut w);
        let got = reference.differing(&w.sync_report());
        assert!(
            got.contains(want),
            "case {i}: expected {want:?} among {got:?}"
        );
        assert_ne!(w.sync_hash(), {
            let r = reference.clone();
            r.total()
        });
    }
}

#[test]
fn output_buffers_are_reported_but_not_in_the_total() {
    let mut a = world(16);
    let mut b = world(16);
    run(&mut a, 32, 16);
    run(&mut b, 32, 16);
    b.handlers
        .events
        .push(sf_game::handlers::GameEvent::SpellUnsupported { spell: 1 });
    assert_eq!(
        a.sync_hash(),
        b.sync_hash(),
        "events do not move the world hash"
    );
    assert_eq!(
        a.sync_report().differing(&b.sync_report()),
        vec![Subsystem::Outputs]
    );
}

/// Every field a figure carries is in the hash: each mutation below moves the figure table's
/// part. (The compile-time guarantee is the exhaustive destructuring in `sync.rs`; this proves
/// no field was destructured and then forgotten.)
#[test]
fn every_figure_field_moves_the_hash() {
    type Mutate = Box<dyn Fn(&mut Figure)>;
    let mutations: Vec<(&str, Mutate)> = vec![
        ("cell.x", Box::new(|f| f.cell.x ^= 1)),
        ("cell.y", Box::new(|f| f.cell.y ^= 1)),
        ("destination.x", Box::new(|f| f.destination.x ^= 1)),
        ("destination.y", Box::new(|f| f.destination.y ^= 1)),
        ("countdown", Box::new(|f| f.countdown ^= 1)),
        ("countdown_carry", Box::new(|f| f.countdown_carry ^= 1)),
        ("anim_length", Box::new(|f| f.anim_length ^= 1)),
        ("anim_carry", Box::new(|f| f.anim_carry ^= 1)),
        ("activity", Box::new(|f| f.activity ^= 1)),
        ("retreat_count", Box::new(|f| f.retreat_count ^= 1)),
        ("building", Box::new(|f| f.building ^= 1)),
        ("flags", Box::new(|f| f.flags ^= 1 << 31)),
        ("race", Box::new(|f| f.race ^= 1)),
        ("level", Box::new(|f| f.level ^= 1)),
        ("owner", Box::new(|f| f.owner ^= 4)),
        ("npc_id", Box::new(|f| f.npc_id ^= 1)),
        ("unit_id", Box::new(|f| f.unit_id ^= 1)),
        ("stats.armor.base", Box::new(|f| f.stats.armor.base ^= 1)),
        (
            "stats.agility.equip",
            Box::new(|f| f.stats.agility.equip ^= 1),
        ),
        (
            "stats.charisma.buff",
            Box::new(|f| f.stats.charisma.buff ^= 1),
        ),
        (
            "stats.dexterity.kind",
            Box::new(|f| f.stats.dexterity.kind ^= 1),
        ),
        ("stats.life.used", Box::new(|f| f.stats.life.used ^= 1)),
        (
            "stats.intelligence",
            Box::new(|f| f.stats.intelligence.base ^= 1),
        ),
        ("stats.mana", Box::new(|f| f.stats.mana.base ^= 1)),
        ("stats.stamina", Box::new(|f| f.stats.stamina.base ^= 1)),
        ("stats.strength", Box::new(|f| f.stats.strength.base ^= 1)),
        ("stats.wisdom", Box::new(|f| f.stats.wisdom.base ^= 1)),
        (
            "stats.resist_fire",
            Box::new(|f| f.stats.resist_fire.base ^= 1),
        ),
        (
            "stats.resist_ice",
            Box::new(|f| f.stats.resist_ice.base ^= 1),
        ),
        (
            "stats.resist_mind",
            Box::new(|f| f.stats.resist_mind.base ^= 1),
        ),
        (
            "stats.resist_black",
            Box::new(|f| f.stats.resist_black.base ^= 1),
        ),
        (
            "stats.walk_speed",
            Box::new(|f| f.stats.walk_speed.base ^= 1),
        ),
        (
            "stats.fight_speed",
            Box::new(|f| f.stats.fight_speed.base ^= 1),
        ),
        (
            "stats.cast_speed",
            Box::new(|f| f.stats.cast_speed.base ^= 1),
        ),
        ("equipment[15]", Box::new(|f| f.equipment[15] ^= 1)),
        ("set_bonus", Box::new(|f| f.set_bonus ^= 1)),
        ("dwarf_rank", Box::new(|f| f.dwarf_rank ^= 1)),
        ("range_min", Box::new(|f| f.range_min ^= 1)),
        ("range_max", Box::new(|f| f.range_max ^= 1)),
        ("master", Box::new(|f| f.master ^= 1)),
        ("group_leader", Box::new(|f| f.group_leader ^= 1)),
        ("ai_flags", Box::new(|f| f.ai_flags ^= 1)),
        (
            "hate[9].hate",
            Box::new(|f| {
                f.hate[9] = HateEntry {
                    figure: 0,
                    aggro: 0,
                    hate: f.hate[9].hate ^ 1,
                }
            }),
        ),
        ("melee.speed", Box::new(|f| f.melee.speed ^= 1)),
        ("ranged.material", Box::new(|f| f.ranged.material ^= 1)),
        ("head", Box::new(|f| f.head ^= 1)),
        ("shoots", Box::new(|f| f.shoots = !f.shoots)),
        ("dual_wields", Box::new(|f| f.dual_wields = !f.dual_wields)),
        (
            "direction",
            Box::new(|f| f.direction = sf_game::Direction::new(3)),
        ),
        (
            "last_direction",
            Box::new(|f| f.last_direction = sf_game::Direction::new(3)),
        ),
        (
            "path_direction",
            Box::new(|f| f.path_direction = sf_game::Direction::new(3)),
        ),
        ("path_wish", Box::new(|f| f.path_wish ^= 1)),
        ("path_code", Box::new(|f| f.path_code.0 ^= 1 << 31)),
        ("path_wait", Box::new(|f| f.path_wait ^= 1)),
        (
            "formation_walk_modifier",
            Box::new(|f| f.formation_walk_modifier ^= 1),
        ),
        ("formation", Box::new(|f| f.formation ^= 1)),
        ("clan", Box::new(|f| f.clan ^= 1)),
        ("board_place", Box::new(|f| f.board_place ^= 1)),
        ("scale", Box::new(|f| f.scale ^= 1)),
        ("good", Box::new(|f| f.good ^= 1)),
        ("job.id", Box::new(|f| f.job.id.0 ^= 1)),
        ("job.walk_to", Box::new(|f| f.job.walk_to.1 ^= 1)),
        ("next_job.target.x", Box::new(|f| f.next_job.target.x ^= 1)),
        (
            "previous_job.action_sub",
            Box::new(|f| f.previous_job.action_sub ^= 1),
        ),
        (
            "order_queue",
            Box::new(|f| f.order_queue.push_back(sf_game::JobRecord::default())),
        ),
        (
            "manual",
            Box::new(|f| {
                f.manual = Some(sf_game::figure::ManualOrder {
                    target: 1,
                    action: 2,
                    sub: 3,
                })
            }),
        ),
        ("hold", Box::new(|f| f.hold = !f.hold)),
        (
            "role",
            Box::new(|f| f.role = sf_game::stance::FollowerRole::Defensive),
        ),
        (
            "route",
            Box::new(|f| {
                f.route = Some(sf_game::stance::Route {
                    points: vec![Cell::new(1, 2)],
                    next: 0,
                    patrol: false,
                })
            }),
        ),
        (
            "corpse",
            Box::new(|f| f.corpse = Some(sf_game::CorpsePose::default())),
        ),
    ];
    let reference = world(8).sync_report();
    let mut seen = std::collections::BTreeSet::new();
    for (name, mutate) in &mutations {
        let mut w = world(8);
        mutate(w.figure_mut(5).unwrap());
        let part = w.sync_report().part(Subsystem::Figures);
        assert_ne!(
            part,
            reference.part(Subsystem::Figures),
            "figure field {name} is not in the hash"
        );
        seen.insert(part);
    }
    // And no two mutations collide into the same value.
    assert_eq!(seen.len(), mutations.len());
}

/// AI-01-60..64 (MP-01-24): the strategy AI hashes as its own part. Two worlds
/// built with the same clans hash alike; one changed visit count of a scout's 16 x 16 grid, one
/// moved lookout sighting, one other clan race byte and one other group member each move `ai`
/// alone.
#[test]
fn a_changed_scout_grid_moves_the_ai_part() {
    let world = || {
        let mut w = world(16);
        w.enable_creature_ai();
        w.ai.clans.insert(1, ai_clan());
        w
    };
    let mut a = world();
    let mut b = world();
    assert_eq!(
        a.sync_report(),
        b.sync_report(),
        "two worlds built alike hash alike"
    );
    assert_eq!(a.sync_hash(), b.sync_hash());

    // One visit count of the scout's grid (AI-01-63, 0x0077BFF0).
    scout_counts(&mut b).get_mut(3).unwrap()[9] ^= 1;
    assert_eq!(
        a.sync_report().differing(&b.sync_report()),
        vec![Subsystem::Ai],
        "a changed scout grid moves the ai part alone"
    );
    assert_ne!(a.sync_hash(), b.sync_hash());
    scout_counts(&mut b).get_mut(3).unwrap()[9] ^= 1;
    assert_eq!(a.sync_report(), b.sync_report(), "and back again");

    // Where the lookout last saw the enemy (AI-01-64, 0x0077D558).
    lookout(&mut b).enemy_at = Cell::new(191, 299);
    assert_eq!(
        a.sync_report().differing(&b.sync_report()),
        vec![Subsystem::Ai],
        "a moved sighting moves the ai part alone"
    );
    lookout(&mut b).enemy_at = Cell::new(191, 298);
    assert_eq!(a.sync_report(), b.sync_report());

    // A clan's race byte (0x006CD500) and a group's member set (the goal's checksum).
    b.ai.clans.get_mut(&1).unwrap().race = 4;
    assert_eq!(
        a.sync_report().differing(&b.sync_report()),
        vec![Subsystem::Ai]
    );
    b.ai.clans.get_mut(&1).unwrap().race = 3;
    a.ai.clans
        .get_mut(&1)
        .unwrap()
        .goal
        .groups
        .get_mut(&7)
        .unwrap()
        .members
        .insert(12);
    assert_eq!(
        a.sync_report().differing(&b.sync_report()),
        vec![Subsystem::Ai],
        "a group's members are in the goal checksum"
    );
}

fn ai_clan() -> sf_game::ai::Clan {
    use sf_game::ai::{
        status, Activity, Area, Goal, GoalDetail, GoalKind, Group, HomePoint, Lookout, Scout,
    };
    let area = Area {
        min: Cell::new(180, 290),
        max: Cell::new(200, 310),
    };
    let scout = Activity::Scout(Box::new(Scout {
        quadrant: 3,
        area,
        counts: [[0u8; 16]; 16],
        alarmed_wait: 50,
        stage: 1,
        stage_since: 77,
        returning: false,
        seed: 1234,
        world_rng: true,
    }));
    let lookout = Activity::Lookout(Box::new(Lookout {
        post: Cell::new(191, 298),
        number: 2,
        reserved: 0,
        alarmed_wait: 50,
        waiting_since: 900,
        waiting: true,
        walk: false,
        enemy_at: Cell::new(191, 298),
        fight: 1,
        spread: 5,
        returning: false,
    }));
    let group = |kind: u8, activity| Group {
        kind,
        size: 4,
        members: std::collections::BTreeSet::from([11]),
        leader: 11,
        leader_cell: Cell::new(12, 12),
        leader_speed: 100,
        status: status::NEW,
        result: 0,
        alarmed: false,
        activity,
        formation: 0,
    };
    sf_game::ai::Clan {
        race: 3,
        members: std::collections::BTreeSet::from([11]),
        home: HomePoint::default(),
        enemy: 28,
        goal: Goal {
            kind: GoalKind::Defensive,
            pool: 0,
            groups: std::collections::BTreeMap::from([
                (7, group(7, scout)),
                (8, group(8, lookout)),
            ]),
            group_size: 4,
            initialized: true,
            joins: 3,
            detail: GoalDetail::Plain,
        },
    }
}

fn scout_counts(w: &mut World) -> &mut [[u8; 16]; 16] {
    use sf_game::ai::Activity;
    let group =
        w.ai.clans
            .get_mut(&1)
            .unwrap()
            .goal
            .groups
            .get_mut(&7)
            .unwrap();
    let Activity::Scout(scout) = &mut group.activity else {
        panic!("group 7 scouts");
    };
    &mut scout.counts
}

fn lookout(w: &mut World) -> &mut sf_game::ai::Lookout {
    use sf_game::ai::Activity;
    let group =
        w.ai.clans
            .get_mut(&1)
            .unwrap()
            .goal
            .groups
            .get_mut(&8)
            .unwrap();
    let Activity::Lookout(lookout) = &mut group.activity else {
        panic!("group 8 keeps a lookout");
    };
    lookout
}

#[test]
fn the_hash_is_cheap() {
    let mut w = world(640);
    run(&mut w, 32, 640);
    let start = std::time::Instant::now();
    let rounds = 50;
    let mut x = 0u64;
    for _ in 0..rounds {
        x ^= w.sync_hash();
    }
    let per = start.elapsed() / rounds;
    eprintln!("sync_hash of 640 figures on a flat 128x128 grid: {per:?} each ({x:x})");
    assert!(per < std::time::Duration::from_millis(50));
}
