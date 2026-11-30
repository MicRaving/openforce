// SPDX-License-Identifier: GPL-3.0-or-later
//! Trace-diff against the original game: T-001 (docs/spec/TRACES.md), a clean recording of the
//! Greyfell opening with every figure's 691-byte record per tick.
//!
//! For every step a figure takes in the trace, our step-time rule must give the countdown and the
//! carry the engine wrote, and a figure walking a stored plan must take the step our path-code
//! decoder reads from it.
//!
//! Needs the trace (`OPENFORCE_TRACES`, default `target/rig/traces`) and the install for
//! `data\JobData.des` (`SPELLFORCE_INSTALL`); skips when either is absent. The reader is in
//! `tests/common`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use common::{install_root, job_table, replay, LOAD_TICK};
use sf_game::job::job_flags;
use sf_game::{step_timing, StepInput};

#[test]
fn every_traced_step_takes_the_ticks_our_rule_gives() {
    let Some(install) = install_root() else {
        println!("skip: install absent");
        return;
    };
    let table = job_table(&install);
    let (mut steps, mut matched, mut jumps) = (0u32, 0u32, 0u32);
    let mut first_mismatches = Vec::new();
    let found = replay("T-001", |tick, index, prev, cur| {
        if cur.cell == prev.cell || tick == LOAD_TICK {
            return;
        }
        let dx = i32::from(cur.cell.x) - i32::from(prev.cell.x);
        let dy = i32::from(cur.cell.y) - i32::from(prev.cell.y);
        if dx.abs() > 1 || dy.abs() > 1 {
            jumps += 1;
            return;
        }
        steps += 1;
        // The carry restarts at 0 whenever the figure enters a job (FIG-JOB-08), including a
        // re-entry of the same job: a new order replaces the walk target, or a switch was pending.
        let entered = prev.job.id != cur.job.id
            || prev.job.walk_to != cur.job.walk_to
            || prev.next_job.flags & job_flags::MANUAL_JOB_CHANGE != 0;
        let carry = if entered { 0 } else { prev.countdown_carry };
        let stats = &prev.stats;
        let timing = step_timing(&StepInput {
            cost_from: 10,
            cost_to: 10,
            job_row: table.row(cur.job.id),
            direction: cur.direction,
            last_direction: cur.last_direction,
            stamina_current: stats.stamina().current(),
            stamina_max: i32::from(stats.stamina().max()),
            stamina_percent_left: stats.stamina().percent_left(),
            life_current: stats.life().current(),
            life_max: i32::from(stats.life().max()),
            walk_speed: cur.stats.walk_speed().max(),
            carry,
            formation_modifier: cur.formation_walk_modifier,
            running: cur.job.flags & job_flags::RUN_MODE != 0,
            half_time: cur.has_flag(sf_game::figure::figure_flags::HALF_STEP_TIME),
        });
        if (timing.ticks, timing.carry) == (cur.countdown, cur.countdown_carry) {
            matched += 1;
        } else if first_mismatches.len() < 8 {
            first_mismatches.push(format!(
                "tick {tick} figure {index} job {} dir {}->{} carry {carry}: ours ({}, {}) engine ({}, {})",
                cur.job.id.0,
                cur.last_direction.index(),
                cur.direction.index(),
                timing.ticks,
                timing.carry,
                cur.countdown,
                cur.countdown_carry
            ));
        }
    });
    if !found {
        println!("skip: trace T-001 absent");
        return;
    }
    println!("T-001 steps: {matched} of {steps} match ({jumps} multi-cell jumps skipped)");
    for m in &first_mismatches {
        println!("  {m}");
    }
    assert!(
        steps > 60_000,
        "the trace holds the whole walking population"
    );
    assert!(
        f64::from(matched) / f64::from(steps) > 0.999,
        "{matched} of {steps}"
    );
}

#[test]
fn figures_walking_a_stored_plan_take_the_decoded_step() {
    let (mut planned, mut matched) = (0u32, 0u32);
    let found = replay("T-001", |tick, _index, prev, cur| {
        if cur.cell == prev.cell || tick == LOAD_TICK || prev.path_code.is_empty() {
            return;
        }
        let Some(stepped) = prev.cell.step(cur.direction) else {
            return;
        };
        if stepped != cur.cell {
            return;
        }
        planned += 1;
        let (expected, _) = prev.path_code.next(prev.path_direction);
        if expected == cur.direction {
            matched += 1;
        }
    });
    if !found {
        println!("skip: trace T-001 absent");
        return;
    }
    println!("T-001 planned steps: {matched} of {planned} follow the decoded code");
    assert!(planned > 1000);
    assert!(
        f64::from(matched) / f64::from(planned) > 0.95,
        "{matched} of {planned}"
    );
}
