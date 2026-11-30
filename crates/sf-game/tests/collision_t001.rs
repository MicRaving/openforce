// SPDX-License-Identifier: GPL-3.0-or-later
//! Figures in each other's way, against T-001 (PATH-01-T5, FIG-JOB-T7).
//!
//! Every run of the walk-step handler in the trace is replayed from the engine's state: the world
//! holds the records as they were when the figure's turn came (lower indices already at their
//! end-of-tick records, as the engine's pass leaves them), our handler runs once, and the result
//! must equal the engine's record: cell, facing, countdown and carry, the wait and swap marks, the
//! wish and the wait counter, and the stored plan. The outcomes are counted by what the engine did:
//! a step, a wait, or a swap with the figure in the way. For a swap the partner's record is
//! compared as well.
//!
//! Only plain walking jobs are replayed (the walk to a point, the step aside, the walk to the base
//! point and the workers' walks); jobs whose handlers test a target before walking (39, 110, 125,
//! 139) are left to their own replays. Arrivals (a job change) are left out.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;

use common::{greyfell_grid, install_root, job_table, replay_ticks, LOAD_TICK};
use sf_game::figure::{figure_flags, Cell};
use sf_game::job::job_flags;
use sf_game::path::heuristic;
use sf_game::{BattleRules, Figure, GridPlanner, World};

/// Walking jobs whose handler is the bare walk step (FIG-JOB-03; 39, 110, 125 and 139 test a
/// target first).
const WALKS: [u16; 41] = [
    2, 6, 8, 9, 13, 15, 16, 17, 22, 24, 27, 29, 33, 36, 38, 45, 49, 53, 55, 58, 61, 66, 72, 73, 77,
    79, 80, 84, 86, 88, 89, 91, 93, 96, 99, 100, 107, 127, 129, 132, 133,
];

/// The direct-search radius of plain walking (PATH-01-07).
const NEAR_RADIUS: u32 = 18;

/// Idle jobs (a figure that starts to walk from one of them this tick was given an order).
const IDLE: [u16; 2] = [1, 42];

const MARKS: u32 = figure_flags::WALK_JOB_WAIT | figure_flags::IS_SWAPPING;

fn same(ours: &Figure, engine: &Figure) -> bool {
    ours.cell == engine.cell
        && ours.direction == engine.direction
        && ours.countdown == engine.countdown
        && ours.countdown_carry == engine.countdown_carry
        && ours.flags & MARKS == engine.flags & MARKS
        && ours.path_wish == engine.path_wish
        && ours.path_wait == engine.path_wait
        && ours.path_code == engine.path_code
        && ours.job.id == engine.job.id
}

fn describe(f: &Figure) -> String {
    format!(
        "({},{}) dir {} cd {}/{} job {} marks {:x} wish {} wait {} code {:08x}",
        f.cell.x,
        f.cell.y,
        f.direction.index(),
        f.countdown,
        f.countdown_carry,
        f.job.id.0,
        f.flags & MARKS,
        f.path_wish,
        f.path_wait,
        f.path_code.0
    )
}

#[derive(Default)]
struct Tally {
    runs: u32,
    equal: u32,
}

#[test]
fn walkers_in_each_others_way_do_what_the_engine_did() {
    let (Some(grid), Some(install)) = (greyfell_grid(), install_root()) else {
        println!("skip: map, GameData.cff or install absent");
        return;
    };
    let mut world = World::new(grid, job_table(&install));
    let database = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    world.set_battle_rules(BattleRules::from_database(&database));
    let mut tally: BTreeMap<&'static str, Tally> = BTreeMap::new();
    let mut partners = Tally::default();
    let mut samples: BTreeMap<&'static str, Vec<String>> = BTreeMap::new();

    let found = replay_ticks("T-001", |view| {
        if view.tick == LOAD_TICK {
            return;
        }
        world.tick = view.tick;
        for (index, f) in view.before {
            world.insert(*index, f.clone());
        }
        // Orders the strategy pass gave this tick, before the figures' turns (an idle figure
        // that starts to walk in this tick had a pending order when the walkers looked at it).
        for (index, f) in view.changed {
            if let Some(b) = view.before.get(index) {
                if IDLE.contains(&b.job.id.0) && f.job.id.0 == 38 {
                    let mut pending = b.clone();
                    pending.next_job.flags |= job_flags::MANUAL_JOB_CHANGE;
                    world.insert(*index, pending);
                }
            }
        }
        let after: BTreeMap<u16, &Figure> = view.changed.iter().map(|(i, f)| (*i, f)).collect();
        let engine_of = |i: u16| {
            after
                .get(&i)
                .map_or(view.before[&i].clone(), |f| (*f).clone())
        };
        // The engine's swaps this tick, by either figure: its partner.
        let mut swapped: BTreeMap<u16, u16> = BTreeMap::new();
        for (a, fa) in view.changed {
            let Some(ba) = view.before.get(a) else {
                continue;
            };
            if !fa.has_flag(figure_flags::IS_SWAPPING) || fa.cell == ba.cell {
                continue;
            }
            for (b, fb) in view.changed {
                let Some(bb) = view.before.get(b) else {
                    continue;
                };
                if b != a && fb.cell == ba.cell && bb.cell == fa.cell {
                    swapped.insert(*a, *b);
                }
            }
        }
        // Higher figures our runs swapped this tick: their turn is skipped (REDO + SKIP_ONCE).
        let mut touched: BTreeMap<u16, u16> = BTreeMap::new();
        let mut far_walkers: Vec<u16> = Vec::new();
        let order: Vec<u16> = view.before.keys().copied().collect();
        for index in order {
            let before = view.before[&index].clone();
            let engine = engine_of(index);
            if let Some(&by) = touched
                .get(&index)
                .filter(|_| !far_walkers.contains(&index))
            {
                // Swapped by a lower figure in our pass: compare, then resync.
                let mine = world.figure(index).cloned().unwrap();
                partners.runs += 1;
                let ok = mine.cell == engine.cell
                    && mine.direction == engine.direction
                    && mine.job.id == engine.job.id
                    && mine.countdown == engine.countdown;
                partners.equal += u32::from(ok);
                let list = samples.entry("swap partner").or_default();
                if !ok && list.len() < 6 {
                    list.push(format!(
                        "tick {} fig {index} (partner of {by}): before {} | ours {} | engine {}",
                        view.tick,
                        describe(&before),
                        describe(&mine),
                        describe(&engine)
                    ));
                }
                world.insert(index, engine);
                continue;
            }
            let due = before.countdown <= 1
                && !before.has_flag(figure_flags::REDO)
                && !before.has_flag(figure_flags::FREEZED | figure_flags::DEAD)
                && before.job.flags & job_flags::SKIP_ONCE == 0
                && before.next_job.flags & job_flags::MANUAL_JOB_CHANGE == 0
                && WALKS.contains(&before.job.id.0)
                && engine.job.id == before.job.id
                && (before.cell.x, before.cell.y) != before.job.walk_to
                && !before.is_free();
            if !due {
                // A figure a higher walker swaps later in the pass still stands where it stood.
                // Its own turn comes first (an arrival makes it idle, and so pushable).
                let later = swapped.get(&index).is_some_and(|&p| p > index);
                if later {
                    world.insert(index, before);
                    world.step_figure(index, &mut GridPlanner);
                } else {
                    world.insert(index, engine);
                }
                continue;
            }
            let goal = Cell::new(before.job.walk_to.0, before.job.walk_to.1);
            let far = before.job.flags & job_flags::SUPERIOR_PATHING != 0
                || heuristic(before.cell, goal) > NEAR_RADIUS;
            // The figure's turn: the countdown runs out and the handler runs.
            let mut me = world.figure(index).cloned().unwrap();
            me.countdown = 0;
            world.insert(index, me);
            world.clear_route(index);
            let neighbours: Vec<(u16, Cell)> = world
                .figures()
                .filter(|(i, f)| {
                    *i != index
                        && f.cell.x.abs_diff(before.cell.x) <= 1
                        && f.cell.y.abs_diff(before.cell.y) <= 1
                })
                .map(|(i, f)| (i, f.cell))
                .collect();
            world.walk_step(index, &mut GridPlanner);
            let ours = world.figure(index).cloned().unwrap();
            for (p, was) in neighbours {
                let moved = world.figure(p).is_some_and(|f| f.cell != was);
                if moved && p > index {
                    touched.insert(p, index);
                    if far {
                        far_walkers.push(p);
                    }
                } else if moved {
                    world.insert(p, engine_of(p));
                }
            }
            // Waited at its turn and was then swapped by a later walker that came the other way.
            // (A swap with a later figure that ours did not make at this turn: the later figure
            // came the other way at its own turn and found this one waiting. The wait is
            // compared; the swap is the later figure's run.)
            let swapped_later = swapped.get(&index).is_some_and(|&p| p > index)
                && ours.cell == before.cell
                && ours.has_flag(figure_flags::WALK_JOB_WAIT);
            let class = if far {
                "far walk (route not in the trace)"
            } else if swapped_later {
                "wait, then swapped by a later walker"
            } else if engine.has_flag(figure_flags::IS_SWAPPING) && engine.cell != before.cell {
                "swap"
            } else if engine.has_flag(figure_flags::WALK_JOB_WAIT) {
                "wait"
            } else if engine.cell != before.cell {
                if before.path_code.is_empty() && before.path_wish & 8 == 0 {
                    "step (fresh plan)"
                } else {
                    "step (stored plan)"
                }
            } else {
                "other"
            };
            let t = tally.entry(class).or_default();
            t.runs += 1;
            let ok = if swapped_later {
                ours.cell == before.cell
                    && ours.has_flag(figure_flags::WALK_JOB_WAIT)
                    && ours.path_wait == engine.path_wait
                    && ours.direction == engine.direction
            } else {
                same(&ours, &engine)
            };
            t.equal += u32::from(ok);
            let list = samples.entry(class).or_default();
            if !ok && list.len() < 6 {
                list.push(format!(
                    "tick {} fig {index}: before {} | ours {} | engine {}",
                    view.tick,
                    describe(&before),
                    describe(&ours),
                    describe(&engine)
                ));
            }
            // Later figures see the engine's world, not ours (a figure a later walker swaps keeps
            // our record until that turn).
            if !swapped_later {
                world.insert(index, engine);
            }
        }
    });
    if !found {
        println!("skip: trace T-001 absent");
        return;
    }
    let (mut runs, mut equal) = (0, 0);
    for (class, t) in &tally {
        println!("{class:34} {:6} runs, {:6} equal", t.runs, t.equal);
        if !class.starts_with("far") {
            runs += t.runs;
            equal += t.equal;
        }
    }
    println!(
        "swap partners                      {:6} runs, {:6} equal",
        partners.runs, partners.equal
    );
    for (class, list) in &samples {
        for s in list {
            println!("  [{class}] {s}");
        }
    }
    assert!(runs > 10_000, "the trace holds the walking population");
    let waits = tally.get("wait").map_or((0, 0), |t| (t.runs, t.equal));
    let swaps = tally.get("swap").map_or((0, 0), |t| (t.runs, t.equal));
    assert!(
        waits.0 > 100 && swaps.0 > 100,
        "waits {waits:?} swaps {swaps:?}"
    );
    assert!(
        f64::from(equal) / f64::from(runs) > 0.9,
        "{equal} of {runs} handler runs equal"
    );
}
