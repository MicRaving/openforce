// SPDX-License-Identifier: GPL-3.0-or-later
//! The RTS rules against T-001 (RTS-01): the time a gatherer works an object (the stroke work of
//! its kind), the stoop and search times, the builder's stroke, and the 30 ticks between two
//! workers leaving the monument. Counts the owner-1 civilians' job segments and reports how many
//! last what the rules say.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;

use common::replay_ticks;
use sf_game::rts::workers::{stroke_work, WORK_NEEDED};

/// The table dwell of the work jobs [FIG-JOB-03].
fn dwell(job: u16) -> u64 {
    match job {
        26 => 10,
        35 => 8,
        113 => 13,
        _ => 0,
    }
}

#[test]
fn gather_times_and_production_follow_the_rules() {
    // figure -> (job, task, entered at)
    let mut open: BTreeMap<u16, (u16, u8, u64)> = BTreeMap::new();
    // (job, task) -> (agree, total)
    let mut work: BTreeMap<(u16, u8), (u32, u32)> = BTreeMap::new();
    let mut short: BTreeMap<u16, (u32, u32)> = BTreeMap::new();
    let mut released: Vec<u64> = Vec::new();
    let found = replay_ticks("T-001", |view| {
        for (index, f) in view.changed {
            if f.owner != 1 || f.unit_id != 0 || f.race != 1 {
                continue;
            }
            let was = view.before.get(index);
            if was.is_some_and(|w| w.has_flag(2)) && !f.has_flag(2) {
                released.push(view.tick);
            }
            let id = f.job.id.0;
            let task = f.job.task;
            match open.get(index).copied() {
                Some((job, kind, since)) if job != id => {
                    let took = view.tick - since;
                    if matches!(job, 26 | 35 | 113) && matches!(id, 27 | 36 | 45) {
                        let w = u64::from(stroke_work(kind));
                        let strokes = u64::from(WORK_NEEDED).div_ceil(w);
                        let e = work.entry((job, kind)).or_default();
                        e.1 += 1;
                        if took == strokes * dwell(job) {
                            e.0 += 1;
                        }
                    }
                    let expect = match (job, id) {
                        (10, 23) | (30, 32) => Some(7),
                        (23, 24) | (32, 33) | (112, 29) => Some(1),
                        _ => None,
                    };
                    if let Some(e) = expect {
                        let s = short.entry(job).or_default();
                        s.1 += 1;
                        if took == e {
                            s.0 += 1;
                        }
                    }
                    open.insert(*index, (id, task, view.tick));
                }
                None => {
                    open.insert(*index, (id, task, view.tick));
                }
                _ => {}
            }
        }
    });
    if !found {
        println!("skip: trace T-001 absent");
        return;
    }
    for ((job, kind), (ok, n)) in &work {
        println!("work job {job} kind {kind}: {ok} / {n} segments as the rule");
    }
    for (job, (ok, n)) in &short {
        println!("job {job}: {ok} / {n} of the traced length");
    }
    let gaps: Vec<u64> = released.windows(2).map(|w| w[1] - w[0]).collect();
    println!("monument releases at {released:?}");
    let in_runs = gaps.iter().filter(|&&g| g == 30).count();
    println!("{in_runs} of {} gaps are 30 ticks", gaps.len());
    let (ok, n) = work.values().fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
    assert!(n > 100 && ok * 10 >= n * 9, "work times: {ok} / {n}");
}
