// SPDX-License-Identifier: GPL-3.0-or-later
//! The walking cadence the renderer's clip is keyed to (FIG-JOB-08, FIG-JOB-T8).
//!
//! The step time is the engine's (0x006F7F68): the terrain and the job row give a base, a turn or
//! a diagonal step stretches it, and it is divided by the walk-speed block's current value
//! (`CGdFigure_GetWalkSpeedCurrent`, 0x006B2FB0 = `(base + equip) * (100 + buff) / 100`). The walk
//! clip's clock is the ground covered (0x007D9BD0), so a slow walk-speed attribute must stretch
//! the step and leave the stride alone — the clip plays slower, it does not take a shorter step.
//! A cadence that changes mid-walk (a debuff, a formation's modifier, a swap) must change the
//! step time the renderer reads from that step on.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use sf_game::figure::{figure_flags, Figure};
use sf_game::stats::AttributeId;
use sf_game::{Cell, Direction, GridPlanner, JobId, JobTable, MapGrid, World};

/// The walk jobs' table rows: 790 ms = 7 ticks, as `JobData.des` gives every walk-step job
/// (FIG-JOB-05, T-001), job 2 (StepAside) included. The idle row is the short one a figure waits
/// in; the walk tests only pass through it.
fn world() -> World {
    let jobs = JobTable::from_millis(&[
        (JobId::WARRIOR_NOTHING, 500),
        (JobId(2), 790),
        (JobId::GOTO, 790),
    ]);
    World::new(MapGrid::flat(64), jobs)
}

fn walker(cell: Cell, walk_speed: u16) -> Figure {
    let mut f = Figure {
        owner: 1,
        cell,
        destination: cell,
        ..Figure::default()
    };
    f.stats.get_mut(AttributeId::WalkSpeed).base = walk_speed;
    f.stats.get_mut(AttributeId::Life).base = 50;
    f.stats.get_mut(AttributeId::Stamina).base = 50;
    f.job.id = JobId::WARRIOR_NOTHING;
    f
}

/// One step as the renderer sees it: the cell it was taken into and the step's armed length in
/// ticks (`anim_length`, FIG-JOB-08; the clip's clock runs over it).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Step {
    cell: Cell,
    ticks: u16,
}

/// Walk east along row 20 for `ticks` ticks, recording every step taken.
fn walk_east(world: &mut World, index: u16, ticks: u32) -> Vec<Step> {
    let mut planner = GridPlanner;
    let mut steps = Vec::new();
    let mut last = world.figure(index).unwrap().cell;
    for _ in 0..ticks {
        world.step(&mut planner);
        let Some(f) = world.figure(index) else {
            break;
        };
        if f.cell != last {
            last = f.cell;
            steps.push(Step {
                cell: f.cell,
                ticks: f.anim_length,
            });
        }
    }
    steps
}

#[test]
fn a_slow_walk_speed_attribute_stretches_the_step_and_keeps_the_stride() {
    // The same straight walk at the walk-speed attributes 100, 75 and 50 (the standard, and the
    // two fractions the owner reports). The engine's step base is 20 * 10 / 2 * 7 / 100 = 7
    // ticks, * 120 / 100 = 8.4; the attribute divides it: 8.4, 11.2 and 16.8 ticks a cell.
    let mut walked = Vec::new();
    for speed in [100u16, 75, 50] {
        let mut w = world();
        w.insert(1, walker(Cell::new(10, 20), speed));
        w.order_walk(1, Cell::new(40, 20), false);
        let steps = walk_east(&mut w, 1, 600);
        // Every step is one cell east: the stride is the same at every speed.
        for (k, step) in steps.iter().enumerate() {
            assert_eq!(step.cell, Cell::new(11 + k as u16, 20), "speed {speed}");
            // The armed length is the whole step: the clip's clock spans it.
            assert!(
                (8..=17).contains(&step.ticks),
                "speed {speed} armed {} ticks",
                step.ticks
            );
        }
        let average = steps.iter().map(|s| f32::from(s.ticks)).sum::<f32>() / steps.len() as f32;
        walked.push((speed, average));
    }
    // The ratio is the attribute's: 100 / speed (within the tick the engine truncates to).
    let standard = walked[0].1;
    for (speed, average) in &walked {
        let expected = standard * 100.0 / f32::from(*speed);
        assert!(
            (average - expected).abs() < 0.6,
            "walk speed {speed}: {average} ticks a cell, the rule says {expected}"
        );
    }
    // Exactly: 8.4, 11.2 and 16.8 ticks a cell, the carries averaging the truncated ticks out.
    // The clip plays at the inverse ratio: a step that takes 4/3 as long is a clip 3/4 as fast.
    assert!((standard / walked[1].1 - 0.75).abs() < 0.03, "{walked:?}");
    assert!((standard / walked[2].1 - 0.5).abs() < 0.03, "{walked:?}");
}

#[test]
fn a_walk_that_slows_mid_walk_takes_the_new_step_time_from_the_next_step() {
    let mut w = world();
    w.insert(1, walker(Cell::new(10, 20), 100));
    w.order_walk(1, Cell::new(40, 20), false);
    let mut planner = GridPlanner;
    let mut before = Vec::new();
    let mut after = Vec::new();
    let mut last = w.figure(1).unwrap().cell;
    for tick in 0..600 {
        // The debuff lands mid-walk (the engine's attribute buff, here the block's base word).
        if tick == 60 {
            w.figure_mut(1)
                .unwrap()
                .stats
                .get_mut(AttributeId::WalkSpeed)
                .base = 50;
        }
        w.step(&mut planner);
        let f = w.figure(1).unwrap();
        if f.cell != last {
            last = f.cell;
            if tick < 60 {
                before.push(f.anim_length);
            } else {
                after.push(f.anim_length);
            }
        }
    }
    assert!(before.len() >= 3, "{before:?}");
    assert!(after.len() >= 3, "{after:?}");
    let mean = |v: &[u16]| v.iter().map(|t| f32::from(*t)).sum::<f32>() / v.len() as f32;
    // 8.4 ticks a cell at 100, 16.8 at 50: the step after the change already takes the new time.
    assert!((mean(&before) - 8.4).abs() < 0.6, "{before:?}");
    assert!((mean(&after) - 16.8).abs() < 0.6, "{after:?}");
    // No lag: the first step armed after the change is already the slow one.
    assert!(after[0] >= 15, "the first slow step took {after:?} ticks");
}

#[test]
fn a_swap_arms_both_figures_their_own_step_time() {
    // A walker runs into a figure standing in its way (job 42, the idle a worker or a bowman
    // waits in). The step check swaps the two cells and the standing one steps aside (FIG-JOB-T7,
    // 0x006D3117 / 0x006DEE90). Each arms its own step time: the slow figure's step is longer than
    // the walker's, and neither takes the other's cadence.
    let mut w = world();
    w.insert(1, walker(Cell::new(10, 20), 100));
    w.order_walk(1, Cell::new(20, 20), false);
    let mut planner = GridPlanner;
    // The other figure stands in the path after the plan was made, so the plan runs into it.
    for _ in 0..8 {
        w.step(&mut planner);
    }
    w.insert(2, walker(Cell::new(14, 20), 50));
    let mut swapped = None;
    let mut a_steps = Vec::new();
    let mut trace = Vec::new();
    for tick in 0..60 {
        w.step(&mut planner);
        let a = w.figure(1).unwrap();
        let b = w.figure(2).unwrap();
        if tick < 20 {
            trace.push(format!(
                "{tick}: a {:?} {:?} c{} w{} s{} | b {:?} {:?} c{} s{}",
                a.cell,
                a.job.id,
                a.countdown,
                a.path_wish,
                a.has_flag(figure_flags::IS_SWAPPING),
                b.cell,
                b.job.id,
                b.countdown,
                b.has_flag(figure_flags::IS_SWAPPING)
            ));
        }
        if a.has_flag(figure_flags::IS_SWAPPING) && swapped.is_none() {
            swapped = Some((a.cell, b.cell, a.anim_length, b.anim_length));
        }
        if swapped.is_some() && a.cell.x != swapped.unwrap().0.x {
            a_steps.push(a.anim_length);
        }
    }
    let (a_at, b_at, a_ticks, b_ticks) =
        swapped.unwrap_or_else(|| panic!("the walkers swapped cells: {trace:#?}"));
    // They exchanged the two cells they stood on.
    assert_eq!(
        a_at,
        Cell::new(14, 20),
        "the walker stepped into the other cell"
    );
    assert_eq!(
        b_at,
        Cell::new(13, 20),
        "the figure in the way stepped back"
    );
    // Both armed their own step time from the same tick: 8 or 9 for the walker, 16 or 17 for the
    // slow figure.
    assert!(
        (8..=9).contains(&a_ticks),
        "the walker armed {a_ticks} ticks"
    );
    assert!(
        (16..=17).contains(&b_ticks),
        "the slow figure armed {b_ticks} ticks"
    );
    // The walker's own cadence does not change through the swap.
    assert!(!a_steps.is_empty(), "{trace:#?}");
    for ticks in &a_steps {
        assert!(*ticks <= 9, "the walker took {ticks} ticks after the swap");
    }
}

/// The figure's own step length in the job's row and the direction: the guard against a step time
/// accidentally read from a neighbour or from a stale value.
#[test]
fn the_step_length_is_the_figures_own() {
    let mut w = world();
    w.insert(1, walker(Cell::new(10, 20), 100));
    w.order_walk(1, Cell::new(40, 20), false);
    let mut planner = GridPlanner;
    w.step(&mut planner);
    let f = w.figure(1).unwrap();
    assert_eq!(f.job.id, JobId::GOTO);
    assert_eq!(f.countdown, f.anim_length, "the clock is the step");
    assert_eq!(f.direction, Direction::new(0));
}
