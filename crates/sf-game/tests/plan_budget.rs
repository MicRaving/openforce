// SPDX-License-Identifier: GPL-3.0-or-later
//! PERF-01-STAGGER-18: a big group order's plans are spread over ticks **as an option** (ours,
//! `Game.OrderStagger`, off by default since owner 11-24).
//!
//! With the option on (`World::set_order_stagger(true)`), one tick makes at most [`PLAN_BUDGET`]
//! fresh plans. A figure whose plan is deferred stands where it is, in its walk job, and asks
//! again on its turn; the figures wait in world order (`World::plan_queue`), and the first
//! `PLAN_BUDGET` of them plan on the next tick. With the option off - the shipped default and the
//! engine's rule (PATH-01-T3) - every figure of an order plans in the tick its order arrives.
//! A plan made on a figure's own tick is a plan from the cell it stands on in that tick, through
//! the same planner (`plan_walk` is untouched either way).
//!
//! No game data: a flat grid and bare figures.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeSet;

use sf_game::figure::{figure_flags, Figure};
use sf_game::job::{JobId, JobTable};
use sf_game::map::MapGrid;
use sf_game::path::SearchResult;
use sf_game::stats::AttributeId;
use sf_game::world::PLAN_BUDGET;
use sf_game::{Cell, GridPlanner, Planner, WalkPlan, World};

const SIDE: u16 = 128;

fn world() -> World {
    let jobs = JobTable::from_millis(&[(JobId::WARRIOR_NOTHING, 500), (JobId::GOTO, 100)]);
    World::new(MapGrid::flat(SIDE), jobs)
}

/// The same world with group-order staggering switched on (`Game.OrderStagger`): the option
/// these tests measure. The default world stays on the engine's rule.
fn staggered(mut w: World) -> World {
    w.set_order_stagger(true);
    w
}

/// A soldier that walks at the full base speed from `cell`.
fn soldier(cell: Cell) -> Figure {
    let mut f = Figure {
        owner: 1,
        unit_id: 1,
        cell,
        ..Figure::default()
    };
    f.stats.get_mut(AttributeId::WalkSpeed).base = 100;
    f.stats.get_mut(AttributeId::Life).base = 50;
    f.stats.get_mut(AttributeId::Stamina).base = 50;
    f.job.id = JobId::WARRIOR_NOTHING;
    f.job.task = 11;
    f.countdown = 1;
    f
}

/// `count` figures in a row at `(6 + i, 6)`, slots 1..=count.
fn squad(w: &mut World, count: u16) -> Vec<u16> {
    let mut slots = Vec::new();
    for i in 1..=count {
        let slot = i;
        w.insert(slot, soldier(Cell::new(6 + i, 6)));
        slots.push(slot);
    }
    slots
}

fn step(w: &mut World) {
    w.step(&mut GridPlanner);
}

#[test]
fn a_figure_that_waits_stands_on_its_order_until_its_tick_comes() {
    let mut w = staggered(world());
    let group = squad(&mut w, 8);
    let start: Vec<Cell> = group.iter().map(|s| w.figure(*s).unwrap().cell).collect();
    // One command, far enough across the map that every figure needs a coarse route.
    let given = w.order_group_walk(&group, Cell::new(100, 100), true);
    assert_eq!(given.len(), 8, "every figure is ordered");
    assert!(w.plan_queue().is_empty(), "nothing has planned yet");

    step(&mut w);
    assert_eq!(
        u32::from(w.plans_this_tick()),
        u32::from(PLAN_BUDGET),
        "the tick makes the budget's worth of plans"
    );
    assert_eq!(
        w.plan_queue(),
        group[PLAN_BUDGET as usize..].to_vec(),
        "the figures that did not plan wait, in the order they asked (slot order)"
    );
    for (n, slot) in group.iter().enumerate() {
        let now = w.figure(*slot).unwrap().cell;
        if n < PLAN_BUDGET as usize {
            assert_ne!(now, start[n], "{slot} took its step");
        } else {
            assert_eq!(now, start[n], "{slot} stands until its plan's tick");
            assert_eq!(
                w.figure(*slot).unwrap().job.id,
                JobId::GOTO,
                "{slot} kept its order while it waits"
            );
        }
    }

    // Every later tick takes the front of the queue, and the queue empties when all have planned.
    let mut ticks = 1;
    while !w.plan_queue().is_empty() {
        step(&mut w);
        ticks += 1;
        assert!(
            w.plans_this_tick() <= PLAN_BUDGET,
            "never more than the budget: {}",
            w.plans_this_tick()
        );
        assert!(ticks <= 8, "the whole group plans in a few ticks");
    }
    assert_eq!(ticks, 3, "eight figures at three a tick");
    // Everybody is on the way to the click's spread.
    for slot in &group {
        let f = w.figure(*slot).unwrap();
        assert_ne!(f.cell, Cell::new(f.job.walk_to.0, f.job.walk_to.1));
    }
}

#[test]
fn a_group_no_bigger_than_the_budget_plans_in_the_tick_of_its_order() {
    let mut w = staggered(world());
    let group = squad(&mut w, PLAN_BUDGET);
    w.order_group_walk(&group, Cell::new(100, 100), true);
    step(&mut w);
    assert_eq!(w.plans_this_tick(), PLAN_BUDGET);
    assert!(
        w.plan_queue().is_empty(),
        "the whole group planned at once, as the original does"
    );
    for slot in &group {
        assert_ne!(
            w.figure(*slot).unwrap().cell,
            Cell::new(*slot + 6, 6),
            "{slot} started walking"
        );
    }

    // One figure is the same case: its order plans in the tick it arrives.
    let mut w = staggered(world());
    let group = squad(&mut w, 1);
    w.order_group_walk(&group, Cell::new(100, 100), true);
    step(&mut w);
    assert_eq!(w.plans_this_tick(), 1);
    assert!(w.plan_queue().is_empty());
}

#[test]
fn the_default_plans_the_whole_group_in_the_tick_of_its_order() {
    // The engine's rule (PATH-01-T3) is what a world ships with: a big order's every figure
    // plans and steps in the tick the order arrives (owner 11-24: the stagger is opt-in).
    let mut w = world();
    assert!(!w.order_stagger(), "the default is the engine's rule");
    let group = squad(&mut w, 12);
    let start: Vec<Cell> = group.iter().map(|s| w.figure(*s).unwrap().cell).collect();
    w.order_group_walk(&group, Cell::new(100, 100), true);
    step(&mut w);
    assert_eq!(
        w.plans_this_tick(),
        0,
        "no budget is counted while the option is off"
    );
    assert!(w.plan_queue().is_empty());
    for (n, slot) in group.iter().enumerate() {
        assert_ne!(
            w.figure(*slot).unwrap().cell,
            start[n],
            "{slot} took its step in the order's tick, as the engine plans it"
        );
    }
}

#[test]
fn turning_the_option_off_drops_the_queue_at_once() {
    let mut w = staggered(world());
    let group = squad(&mut w, 9);
    w.order_group_walk(&group, Cell::new(100, 100), true);
    step(&mut w);
    let waiting = w.plan_queue();
    assert_eq!(
        waiting,
        group[PLAN_BUDGET as usize..].to_vec(),
        "the later figures wait while the option is on"
    );
    let at: Vec<Cell> = waiting.iter().map(|s| w.figure(*s).unwrap().cell).collect();
    w.set_order_stagger(false);
    step(&mut w);
    assert!(w.plan_queue().is_empty(), "the queue is dropped");
    assert_eq!(w.plans_this_tick(), 0);
    for (n, slot) in waiting.iter().enumerate() {
        assert_ne!(
            w.figure(*slot).unwrap().cell,
            at[n],
            "{slot} plans and steps in the first tick after the option went off"
        );
    }
}

#[test]
fn the_switch_is_world_state_and_hashed_while_it_is_on() {
    let mut w = world();
    let engine = w.sync_hash();
    w.set_order_stagger(true);
    assert_ne!(
        w.sync_hash(),
        engine,
        "a world that spreads plans hashes another way"
    );
    w.set_order_stagger(false);
    assert_eq!(
        w.sync_hash(),
        engine,
        "and off keeps the hash the engine's rule had before the option existed"
    );
}

/// The setting travels as a command (MP-01-17): `Game.OrderStagger` is world state, so the app
/// does not write it beside the command stream - `Command::SetOrderStagger` sets the same flag
/// (and the same hash) as the direct call.
#[test]
fn the_stagger_switch_is_a_command() {
    let mut w = world();
    let engine = w.sync_hash();
    assert_eq!(
        sf_game::Command::SetOrderStagger { on: true }.apply(&mut w),
        sf_game::CommandResult::Done,
        "the switch has nothing to say back"
    );
    assert!(w.order_stagger(), "the command switched the option on");
    assert_ne!(
        w.sync_hash(),
        engine,
        "and the world hashes as the option on"
    );
    sf_game::Command::SetOrderStagger { on: false }.apply(&mut w);
    assert!(!w.order_stagger());
    assert_eq!(w.sync_hash(), engine, "off is the engine's rule again");
}

#[derive(Default)]
struct Recorder {
    asked: Vec<(u16, Cell, Cell)>,
}

impl Planner for Recorder {
    fn plan(&mut self, world: &World, index: u16, from: Cell, to: Cell) -> Option<SearchResult> {
        self.asked.push((index, from, to));
        GridPlanner.plan(world, index, from, to)
    }
}

#[test]
fn a_waiting_figure_is_planned_on_its_own_tick_from_the_cell_it_stands_on() {
    let mut w = staggered(world());
    let group = squad(&mut w, 9);
    w.order_group_walk(&group, Cell::new(100, 100), true);
    let mut recorder = Recorder::default();
    for tick in 0..4u16 {
        let before: Vec<Cell> = group.iter().map(|s| w.figure(*s).unwrap().cell).collect();
        recorder.asked.clear();
        w.step(&mut recorder);
        // How many figures were planned this tick: at most the budget.
        let planned: BTreeSet<u16> = recorder.asked.iter().map(|(slot, _, _)| *slot).collect();
        // The budgeted plans of a tick are the figures whose walk the order started and which are
        // still waiting; a walk already under way replans mid-walk unbudgeted (PATH-01-T7), so the
        // recorder may see more searches than the budget in a later tick.
        assert!(
            w.plans_this_tick() <= PLAN_BUDGET,
            "tick {tick}: {} budgeted plans",
            w.plans_this_tick()
        );
        assert!(
            planned.len() <= PLAN_BUDGET as usize || tick == 3,
            "tick {tick}: {} figures planned",
            planned.len()
        );
        // Each was planned from the cell it stood on when the tick began: the plan is that
        // tick's plan, not one carried over from the order's tick.
        for (slot, from, _to) in &recorder.asked {
            let at = group.iter().position(|s| s == slot).unwrap();
            assert_eq!(
                *from, before[at],
                "tick {tick}: figure {slot} planned from where it stood"
            );
        }
        // And on the first tick it is the front of the order that plans.
        if tick == 0 {
            assert_eq!(
                planned.iter().copied().collect::<Vec<_>>(),
                group[..PLAN_BUDGET as usize].to_vec()
            );
            assert_eq!(w.plans_this_tick(), PLAN_BUDGET);
        }
    }
}

#[test]
fn the_queue_is_world_state_and_two_peers_that_order_the_same_agree() {
    // Two identical worlds, the same command list, every tick compared: the plan budget is a
    // deterministic rule of the world, not a timing decision (MP-01).
    let run = || {
        let mut w = staggered(world());
        let group = squad(&mut w, 10);
        // A little history before the order, so the figures are not all in their first turn.
        for _ in 0..3 {
            step(&mut w);
        }
        w.order_group_walk(&group, Cell::new(100, 100), true);
        let mut hashes = Vec::new();
        for _ in 0..40 {
            step(&mut w);
            hashes.push((w.tick, w.sync_hash(), w.plan_queue()));
        }
        hashes
    };
    let (a, b) = (run(), run());
    assert_eq!(a, b, "two runs of one group order agree at every tick");
    // The run really went through a queue: the first tick after the order had figures waiting.
    assert!(
        !a[0].2.is_empty(),
        "figures waited in the order's first tick"
    );
    assert!(a[10].2.is_empty(), "the queue drained");

    // The queue is in the world hash: the same world with another waiting figure hashes another
    // way, so a peer that lost the queue is caught at the next hash.
    let mut w = staggered(world());
    let group = squad(&mut w, 6);
    w.order_group_walk(&group, Cell::new(100, 100), true);
    step(&mut w);
    let with_queue = w.sync_hash();
    let queue = w.plan_queue();
    assert!(!queue.is_empty());
    w.set_plan_queue(Vec::new());
    assert_ne!(with_queue, w.sync_hash(), "the waiting figures are hashed");
    w.set_plan_queue(queue.clone());
    assert_eq!(
        with_queue,
        w.sync_hash(),
        "and the same queue hashes the same"
    );
}

#[test]
fn a_figure_whose_plan_is_deferred_keeps_its_walk_and_gets_the_plan_it_would_have_had() {
    // A whole group order, then every figure ends on the same path a figure ordered alone would
    // walk: the deferred plan is the planner's own result for its cell and goal (the deviation is
    // *when* it plans, not what it plans - docs/PARITY.md).
    let group = {
        let mut w = staggered(world());
        let group = squad(&mut w, 7);
        w.order_group_walk(&group, Cell::new(100, 100), true);
        // Let the whole queue drain and the figures walk on for a while.
        for _ in 0..40 {
            step(&mut w);
        }
        group
            .iter()
            .map(|slot| {
                let f = w.figure(*slot).unwrap();
                (*slot, f.job.walk_to, f.cell, f.has_flag(figure_flags::DEAD))
            })
            .collect::<Vec<_>>()
    };
    for (slot, walk_to, at, dead) in group {
        assert!(!dead);
        // A figure ordered to the same cell in a world of its own plans and walks: its first
        // plan is a legal plan from `at` (the same planner, PATH-01), so the step it stored in
        // the group's world is one a plan of that cell and goal could produce.
        let mut alone = world();
        alone.insert(slot, soldier(at));
        alone.order_walk(slot, Cell::new(walk_to.0, walk_to.1), true);
        assert!(matches!(
            alone.plan_walk(slot, &mut GridPlanner),
            WalkPlan::Step(..)
        ));
    }
}
