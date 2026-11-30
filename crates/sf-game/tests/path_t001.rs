// SPDX-License-Identifier: GPL-3.0-or-later
//! The grid search against the engine's own plans in T-001.
//!
//! A figure with no stored plan that takes a step has just planned: its new direction and path
//! code are the engine's search result. We run our search from the same cell to the same target
//! with the figures standing where they stood, and compare. Only pathing mode 1 (walk to a point)
//! within the 18-cell direct-search radius is compared first; the second test compares fresh plans
//! beyond it, which plan toward a waypoint of the coarse node graph (PATH-01-12, -T3).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::HashMap;

use common::{greyfell_grid, replay_ticks, LOAD_TICK};
use sf_game::figure::{figure_flags, Cell};
use sf_game::job::job_flags;
use sf_game::path::{
    approach_goals, heuristic, ring_goals, Occupant, OneSided, Search, SearchResult,
};
use sf_game::{GridPlanner, JobId, WalkPlan, World};

/// Occupant job ids that make a figure "stationary" for the search (PATH-01-08 list A).
const STATIONARY_JOBS: [u16; 29] = [
    4, 5, 7, 14, 18, 25, 26, 34, 35, 37, 40, 41, 43, 46, 48, 54, 60, 63, 81, 85, 87, 90, 98, 103,
    105, 113, 115, 120, 138,
];

/// The direct-search radius for plain walking: (12 * 150 + 50) / 100 cells (PATH-01-07).
const NEAR_RADIUS: u32 = 18;

#[test]
fn fresh_plans_match_the_engine() {
    let Some(grid) = greyfell_grid() else {
        println!("skip: map or GameData.cff absent");
        return;
    };
    let (mut plans, mut first_ok, mut code_ok) = (0u32, 0u32, 0u32);
    let mut samples = Vec::new();
    let found = replay_ticks("T-001", |view| {
        if view.tick == LOAD_TICK {
            return;
        }
        for (index, cur) in view.changed {
            let Some(prev) = view.before.get(index) else {
                continue;
            };
            let moved = cur.cell != prev.cell
                && prev.cell.x.abs_diff(cur.cell.x) <= 1
                && prev.cell.y.abs_diff(cur.cell.y) <= 1;
            if !moved || !prev.path_code.is_empty() || cur.job.pathing_mode != 1 {
                continue;
            }
            let goal = Cell::new(cur.job.walk_to.0, cur.job.walk_to.1);
            if heuristic(prev.cell, goal) > NEAR_RADIUS {
                continue;
            }
            // Figures are updated in index order: those before this one have already moved
            // this tick, the others stand where they stood.
            let mut now = view.before.clone();
            for (i, f) in view.changed {
                if *i < *index {
                    now.insert(*i, f.clone());
                }
            }
            let occupants: HashMap<Cell, Occupant> = now
                .iter()
                .filter(|(i, f)| **i != *index && !f.is_free() && !f.has_flag(figure_flags::DEAD))
                .map(|(_, f)| {
                    let class = if STATIONARY_JOBS.contains(&f.job.id.0) {
                        Occupant::Stationary
                    } else {
                        Occupant::Mobile
                    };
                    (f.cell, class)
                })
                .collect();
            let mut search = Search::new(&grid, |c| occupants.get(&c).copied());
            plans += 1;
            match search.run(prev.cell, goal) {
                SearchResult::Plan(plan) => {
                    let first = plan.first == cur.direction;
                    first_ok += u32::from(first);
                    let full = first && plan.code == cur.path_code;
                    code_ok += u32::from(full);
                    if !full && samples.len() < 10 {
                        samples.push(format!(
                            "tick {} fig {index} {:?}->{:?}: ours ({}, {:08x}) engine ({}, {:08x})",
                            view.tick,
                            prev.cell,
                            goal,
                            plan.first.index(),
                            plan.code.0,
                            cur.direction.index(),
                            cur.path_code.0
                        ));
                    }
                }
                other => {
                    if samples.len() < 10 {
                        samples.push(format!(
                            "tick {} fig {index} {:?}->{:?}: ours {other:?}",
                            view.tick, prev.cell, goal
                        ));
                    }
                }
            }
        }
    });
    if !found {
        println!("skip: trace T-001 absent");
        return;
    }
    println!(
        "fresh plans: {plans}; first step equal {first_ok}; first step and code equal {code_ok}"
    );
    for s in &samples {
        println!("  {s}");
    }
    assert!(plans > 10_000);
    // With the full grid (footprints included): 10,491 of 10,703 exact, 10,601 first steps.
    assert!(
        f64::from(code_ok) / f64::from(plans) > 0.975,
        "{code_ok} of {plans}"
    );
}

/// Fresh plans beyond the radius: a walking figure with no stored plan and no stored node route
/// plans a route over the quad nodes and searches the grid toward the waypoint two nodes ahead
/// (PATH-01-T3). The engine's result is the figure's first step and code after the step, and the
/// length of the route it stored.
#[test]
fn fresh_far_plans_match_the_engine() {
    let (Some(grid), Some(install)) = (greyfell_grid(), common::install_root()) else {
        println!("skip: map, GameData.cff or install absent");
        return;
    };
    let mut world = World::new(grid, common::job_table(&install));
    let (mut plans, mut first_ok, mut code_ok, mut route_ok) = (0u32, 0u32, 0u32, 0u32);
    let mut samples = Vec::new();
    let found = replay_ticks("T-001", |view| {
        if view.tick == LOAD_TICK {
            return;
        }
        for (index, cur) in view.changed {
            let Some(prev) = view.before.get(index) else {
                continue;
            };
            let moved = cur.cell != prev.cell
                && prev.cell.x.abs_diff(cur.cell.x) <= 1
                && prev.cell.y.abs_diff(cur.cell.y) <= 1;
            let goal = Cell::new(cur.job.walk_to.0, cur.job.walk_to.1);
            if !moved
                || !prev.path_code.is_empty()
                || cur.job.pathing_mode != 1
                || cur.job.id != JobId::GOTO
                || heuristic(prev.cell, goal) <= NEAR_RADIUS
            {
                continue;
            }
            // No node route stored before: the node search runs now.
            if view.before_routes.get(index).copied().unwrap_or(0) != 0 {
                continue;
            }
            let after_route = view
                .changed_routes
                .iter()
                .find(|(i, _)| i == index)
                .map_or(0, |(_, n)| *n);
            // Figures are updated in index order: those before this one have already moved.
            for (i, f) in view.before {
                world.insert(*i, f.clone());
            }
            for (i, f) in view.changed {
                if *i < *index {
                    world.insert(*i, f.clone());
                }
            }
            let mut me = prev.clone();
            me.job = cur.job;
            me.job.flags &= !job_flags::SUPERIOR_PATHING;
            world.insert(*index, me);
            world.clear_route(*index);
            plans += 1;
            match world.plan_walk(*index, &mut GridPlanner) {
                WalkPlan::Step(direction, code) => {
                    let first = direction == cur.direction;
                    first_ok += u32::from(first);
                    let full = first && code == cur.path_code;
                    code_ok += u32::from(full);
                    let ours_route = world.route(*index).len() as u32;
                    route_ok += u32::from(ours_route == after_route);
                    if !(full && ours_route == after_route) && samples.len() < 12 {
                        samples.push(format!(
                            "tick {} fig {index} {:?}->{:?}: ours ({}, {:08x}, route {ours_route}) engine ({}, {:08x}, route {after_route})",
                            view.tick,
                            prev.cell,
                            goal,
                            direction.index(),
                            code.0,
                            cur.direction.index(),
                            cur.path_code.0
                        ));
                    }
                }
                other => {
                    if samples.len() < 12 {
                        samples.push(format!(
                            "tick {} fig {index} {:?}->{:?}: ours {other:?}",
                            view.tick, prev.cell, goal
                        ));
                    }
                }
            }
        }
    });
    if !found {
        println!("skip: trace T-001 absent");
        return;
    }
    println!(
        "fresh far plans: {plans}; first step equal {first_ok}; first step and code equal {code_ok}; route length equal {route_ok}"
    );
    for s in &samples {
        println!("  {s}");
    }
    // Measured: 254 plans, 252 first steps, 247 whole plans, 243 route lengths. The misses are a
    // group of walks whose area the engine had split further since the load (it updates its
    // nodes as cells are blocked; we keep the load-time tree), a few routes one node longer, and
    // one walk whose route we seeded.
    assert!(plans > 200, "{plans} far plans");
    assert!(
        first_ok * 100 >= plans * 98,
        "{first_ok} first steps of {plans}"
    );
    assert!(code_ok * 100 >= plans * 96, "{code_ok} plans of {plans}");
    assert!(route_ok * 100 >= plans * 94, "{route_ok} routes of {plans}");
}

/// Fresh plans of the approach modes (2: attack and cast, 3: talk) within the direct-search
/// radius: a figure with no stored plan that steps has just planned toward a goal set around its
/// target (PATH-01-T4). The target is the stored walk goal, or the target figure where it stands.
#[test]
fn fresh_approach_plans_match_the_engine() {
    let Some(grid) = greyfell_grid() else {
        println!("skip: map or GameData.cff absent");
        return;
    };
    // [mode 2 melee, mode 2 spell, mode 3]
    let mut plans = [0u32; 3];
    let mut first_ok = [0u32; 3];
    let mut code_ok = [0u32; 3];
    let mut samples = Vec::new();
    let found = replay_ticks("T-001", |view| {
        if view.tick == LOAD_TICK {
            return;
        }
        for (index, cur) in view.changed {
            let Some(prev) = view.before.get(index) else {
                continue;
            };
            let moved = cur.cell != prev.cell
                && prev.cell.x.abs_diff(cur.cell.x) <= 1
                && prev.cell.y.abs_diff(cur.cell.y) <= 1;
            let mode = cur.job.pathing_mode;
            if !moved || !prev.path_code.is_empty() || !(mode == 2 || mode == 3) {
                continue;
            }
            // Attack (125, 39) and talk (110) approaches; a follower (139) has its own goal rules.
            if cur.range_max == 0
                || cur.job.target.kind != 1
                || !matches!(cur.job.id.0, 39 | 110 | 125)
            {
                continue;
            }
            let mut now = view.before.clone();
            for (i, f) in view.changed {
                if *i < *index {
                    now.insert(*i, f.clone());
                }
            }
            let Some(target_fig) = now.get(&cur.job.target.index) else {
                continue;
            };
            // The engine plans toward the target where it stands now, not the cell stored in
            // the order.
            let goal = target_fig.cell;
            if heuristic(prev.cell, goal) > NEAR_RADIUS {
                continue;
            }
            let occupants: HashMap<Cell, Occupant> = now
                .iter()
                .filter(|(i, f)| **i != *index && !f.is_free() && !f.has_flag(figure_flags::DEAD))
                .map(|(_, f)| {
                    let class = if STATIONARY_JOBS.contains(&f.job.id.0) {
                        Occupant::Stationary
                    } else {
                        Occupant::Mobile
                    };
                    (f.cell, class)
                })
                .collect();
            let (min, max) = (u32::from(cur.range_min), u32::from(cur.range_max));
            let class = match (mode, max) {
                (2, 1) => 0,
                (2, _) => 1,
                _ => 2,
            };

            let mut search = Search::new(&grid, |c| occupants.get(&c).copied());
            let result = if mode == 2 {
                let goals = approach_goals(&grid, goal, min, max, grid.sector(prev.cell), |c| {
                    occupants.contains_key(&c)
                });
                if goals.is_empty() {
                    SearchResult::NoPath
                } else {
                    search.run_goals(prev.cell, goal, &goals, max, OneSided::Approach)
                }
            } else {
                let goals = ring_goals(&grid, goal, min, max, |c| occupants.get(&c).copied());
                if goals.is_empty() {
                    SearchResult::NoPath
                } else {
                    search.run_goals(prev.cell, goal, &goals, max, OneSided::Ring)
                }
            };
            plans[class] += 1;
            match result {
                SearchResult::Plan(plan) => {
                    let first = plan.first == cur.direction;
                    first_ok[class] += u32::from(first);
                    let full = first && plan.code == cur.path_code;
                    code_ok[class] += u32::from(full);
                    if !full && samples.len() < 40 {
                        samples.push(format!(
                            "tick {} fig {index} job {} mode {mode} range {min}..{max} {:?}->{:?} (fig {} at {:?}, walk_to {:?}): ours ({}, {:08x}) engine ({}, {:08x})",
                            view.tick,
                            cur.job.id.0,
                            prev.cell,
                            goal,
                            cur.job.target.index,
                            target_fig.cell,
                            cur.job.walk_to,
                            plan.first.index(),
                            plan.code.0,
                            cur.direction.index(),
                            cur.path_code.0
                        ));
                    }
                }
                other => {
                    if samples.len() < 40 {
                        samples.push(format!(
                            "tick {} fig {index} mode {mode} {:?}->{:?}: ours {other:?}",
                            view.tick, prev.cell, goal
                        ));
                    }
                }
            }
        }
    });
    if !found {
        println!("skip: trace T-001 absent");
        return;
    }
    for (name, i) in [("mode 2 melee", 0), ("mode 2 spell", 1), ("mode 3 talk", 2)] {
        println!(
            "{name}: {} fresh plans; first step equal {}; first step and code equal {}",
            plans[i], first_ok[i], code_ok[i]
        );
    }
    for s in &samples {
        println!("  {s}");
    }
    // Measured: melee approaches 90 of 96 exact (95 first steps); the cast and talk approaches
    // are too few to judge (7 and 1), the goal set of a cast lacks the engine's line-of-sight
    // test.
    assert!(plans[0] > 80, "{} melee approaches", plans[0]);
    assert!(
        first_ok[0] * 100 >= plans[0] * 97,
        "{} first steps",
        first_ok[0]
    );
    assert!(code_ok[0] * 100 >= plans[0] * 90, "{} plans", code_ok[0]);
}
