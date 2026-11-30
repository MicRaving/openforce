// SPDX-License-Identifier: GPL-3.0-or-later
//! The follower's idle check against T-001 (FIG-JOB, 0x006DF040): the messenger (npc 2916,
//! slot 227) follows the hero (167) from tick 1297 on. Every time it set out after the hero
//! (job 42 -> 139) the rule must say "due", and on the tick before (when it was idle then) it
//! must not, but for one case (the idle check runs when the idle countdown is spent). Skips without the trace or the corpus.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use sf_game::figure::figure_flags;
use sf_game::world::follow_due;
use sf_game::Cell;

const MESSENGER: u16 = 227;
const HERO: u16 = 167;

#[test]
fn the_messenger_sets_out_when_the_hero_is_six_cells_off() {
    let Some(grid) = common::greyfell_grid() else {
        println!("skip: corpus absent");
        return;
    };
    let mut starts = Vec::new();
    let mut last_idle: Option<(Cell, Cell)> = None;
    let found = common::replay_ticks("T-001", |view| {
        let Some(before) = view.before.get(&MESSENGER) else {
            return;
        };
        let now = |i: u16| {
            view.changed
                .iter()
                .find(|(j, _)| *j == i)
                .map(|(_, f)| f.clone())
                .or_else(|| view.before.get(&i).cloned())
        };
        let (Some(after), Some(hero)) = (now(MESSENGER), now(HERO)) else {
            return;
        };
        if before.npc_id != 2916 || before.flags & figure_flags::FOLLOW == 0 {
            last_idle = None;
            return;
        }
        if before.job.id.0 == 42 && after.job.id.0 == 139 && after.job.target.index == HERO {
            starts.push((
                view.tick,
                before.cell,
                hero.cell,
                follow_due(&grid, before.cell, hero.cell),
                last_idle.map(|(m, h)| follow_due(&grid, m, h)),
                sf_game::path::heuristic(before.cell, hero.cell) > 6,
                last_idle.map(|(m, h)| sf_game::path::heuristic(m, h) > 6),
            ));
        }
        last_idle = (after.job.id.0 == 42).then_some((after.cell, hero.cell));
    });
    if !found {
        println!("skip: no trace");
        return;
    }
    println!("set-outs (tick, messenger, hero, due, due a tick earlier): {starts:?}");
    assert!(starts.len() >= 15, "{} set-outs", starts.len());
    let due = starts.iter().filter(|s| s.3).count();
    let early = starts.iter().filter(|s| s.4 == Some(true)).count();
    // The distance estimate alone (`heuristic > 6`, the rule before sim2-r39) was due at 21 of
    // the 22 set-outs and a tick early 8 times.
    let old = starts.iter().filter(|s| s.5).count();
    let old_early = starts.iter().filter(|s| s.6 == Some(true)).count();
    println!("estimate rule: due {old}, early {old_early}");
    println!(
        "due at the set-out: {due} of {}; due a tick earlier: {early}",
        starts.len()
    );
    assert_eq!(due, starts.len(), "every set-out is due");
    assert!(early <= 1, "the rule does not fire a tick early: {early}");
}
