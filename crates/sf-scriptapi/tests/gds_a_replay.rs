// SPDX-License-Identifier: GPL-3.0-or-later
//! The script pump against the original's own pump trace `GDS-A` (SCRIPT-01-67): the owner
//! recorded the Greyfell opening with `tools/trace/gds_agent.js`, and every state change of the
//! platform's main machine (the commit message 0x1F55 of its context, one tick after the fire) is
//! on a tick. The pump runs the same opening headlessly and must fire the same transitions on the
//! same ticks: the request rule (ask when `tick > last + UpdateInterval`), the one-tick bus answer
//! of the variable, timer, quest and inventory pollers, the same-tick answer of the world pollers,
//! the tick-2 start and the action latency all show up in these 29 ticks.
//!
//! The trace (206 MB) is read as a stream and only up to the end of the opening; it is never copied
//! into the repository. Skips when the install, the corpus map, T-001 (the world to start from) or
//! `GDS-A.jsonl` is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::io::BufRead;

use sf_game::{GridPlanner, World};
use sf_scriptapi::ScriptApi;

/// The last tick of the opening (its final transition fires at 1291).
const LAST_TICK: u64 = 1300;

/// The fire ticks of the main machine's state changes in the trace: the first commit message of
/// the trace names the main machine's context, and a commit whose `before` pair differs is a state
/// change (a self-loop commits `[n, n]`). The fire is one tick before its commit.
fn traced_fires() -> Option<Vec<u64>> {
    let path = common::traces_dir().join("GDS-A.jsonl");
    let file = std::fs::File::open(path).ok()?;
    let mut main_ctx: Option<String> = None;
    let mut fires = Vec::new();
    for line in std::io::BufReader::new(file).lines() {
        let line = line.ok()?;
        if !line.contains("\"kind\":\"tick\"") {
            continue;
        }
        let tick = serde_json::from_str::<serde_json::Value>(&line).ok()?;
        if tick["tick"].as_u64()? > LAST_TICK {
            break;
        }
        for e in tick["ev"].as_array().into_iter().flatten() {
            if e["k"] != "commit" {
                continue;
            }
            let ctx = e["ctx"].as_str()?.to_string();
            let main = main_ctx.get_or_insert_with(|| ctx.clone());
            if *main != ctx {
                continue;
            }
            let before = e["before"].as_array()?;
            if before[0] != before[1] {
                fires.push(e["t"].as_u64()?.checked_sub(1)?);
            }
        }
    }
    Some(fires)
}

/// Every fire of our pump over the opening: (tick, npc, transition).
fn our_all_fires() -> Option<Vec<(u64, u32, String)>> {
    let install = common::install_root()?;
    let ticks = common::read_ticks("T-001", LAST_TICK)?;
    let grid = common::greyfell_grid(&install)?;
    let trace_tables = common::tables(&ticks);
    let mut world = World::new(grid, common::job_table(&install));
    for (slot, f) in &trace_tables[0] {
        world.insert(*slot, f.clone());
    }
    world.tick = 1;
    let mut api = ScriptApi::new(&install, 63).ok()?;
    api.pump(&mut world);
    for t in 2..=LAST_TICK {
        world.step(&mut GridPlanner);
        if t == 2 {
            for (slot, f) in &ticks[1].changed {
                if !trace_tables[0].contains_key(slot) {
                    world.insert(*slot, f.clone());
                }
            }
        }
        api.pump(&mut world);
        api.take_cutscene_events();
    }
    if let Some(path) = std::env::var_os("SFSA_DUMP_FIRES") {
        let mut out = String::new();
        for f in api.fired() {
            out.push_str(&format!("{} {} {}\n", f.tick, f.npc, f.transition));
        }
        std::fs::write(path, out).unwrap();
    }
    Some(
        api.fired()
            .iter()
            .map(|f| (f.tick, f.npc, f.transition.clone()))
            .collect(),
    )
}

/// The fire ticks of the main machine's state changes in our pump (platform 63's own machine, npc 0;
/// the global events behind the opening are self-loops and not listed).
fn our_fires() -> Option<Vec<u64>> {
    Some(
        our_all_fires()?
            .into_iter()
            .filter(|(_, npc, name)| {
                *npc == 0 && (name.starts_with("Base - ") || name.starts_with("StateSystem - "))
            })
            .map(|(tick, _, _)| tick)
            .collect(),
    )
}

#[test]
fn the_greyfell_opening_fires_on_the_ticks_of_the_original_pump_trace() {
    let ran = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(|| {
            let Some(traced) = traced_fires() else {
                return false;
            };
            let Some(ours) = our_fires() else {
                return false;
            };
            assert!(
                traced.len() >= 25,
                "the trace holds the opening: {traced:?}"
            );
            assert_eq!(
                ours, traced,
                "fire ticks of the main machine: ours against GDS-A"
            );
            true
        })
        .unwrap()
        .join()
        .unwrap();
    if !ran {
        eprintln!("skipped: install, corpus map, T-001 or GDS-A.jsonl not found");
    }
}

/// Every other machine's fires of the first 200 ticks, per machine: the trace lists a context per
/// machine in the order of its tick-2 `_INIT` fire, our pump the npcs in the same order. The
/// daily-job machines (`IdleHomeSystem`: the 10-tick world pollers, a walk home and back) show the
/// request intervals of the condition classes and the walk order's timing (SCRIPT-01-75). The main
/// machine (npc 0) is covered by the test above.
#[test]
fn the_daily_job_machines_fire_on_the_ticks_of_the_original_pump_trace() {
    const FIRST: u64 = 200;
    let ran = std::thread::Builder::new()
        .stack_size(256 << 20)
        .spawn(|| {
            let path = common::traces_dir().join("GDS-A.jsonl");
            let Ok(file) = std::fs::File::open(path) else {
                return false;
            };
            let mut order: Vec<String> = Vec::new();
            let mut traced: std::collections::BTreeMap<String, Vec<u64>> = Default::default();
            for line in std::io::BufReader::new(file).lines() {
                let line = line.unwrap();
                if !line.starts_with("{\"kind\":\"tick\"") {
                    continue;
                }
                let tick: serde_json::Value = serde_json::from_str(&line).unwrap();
                if tick["tick"].as_u64().unwrap() > FIRST + 1 {
                    break;
                }
                for e in tick["ev"].as_array().into_iter().flatten() {
                    if e["k"] != "fire" {
                        continue;
                    }
                    let (ctx, t) = (e["ctx"].as_str().unwrap(), e["t"].as_u64().unwrap());
                    if t == 2 {
                        order.push(ctx.to_string());
                    }
                    if t <= FIRST {
                        traced.entry(ctx.to_string()).or_default().push(t);
                    }
                }
            }
            let Some(all) = our_all_fires() else {
                return false;
            };
            let npcs: Vec<u32> = all
                .iter()
                .filter(|(t, _, _)| *t == 2)
                .map(|(_, npc, _)| *npc)
                .collect();
            assert!(
                npcs.len() >= 100,
                "the opening starts the machines: {npcs:?}"
            );
            for (ctx, npc) in order.iter().zip(&npcs) {
                if *npc == 0 {
                    continue;
                }
                let mut ours: Vec<u64> = all
                    .iter()
                    .filter(|(t, n, _)| n == npc && *t <= FIRST)
                    .map(|(t, _, _)| *t)
                    .collect();
                ours.dedup();
                let mut theirs = traced.get(ctx).cloned().unwrap_or_default();
                theirs.dedup();
                assert_eq!(
                    ours, theirs,
                    "fire ticks of npc {npc} (trace context {ctx})"
                );
            }
            true
        })
        .unwrap()
        .join()
        .unwrap();
    if !ran {
        eprintln!("skipped: install, corpus map, T-001 or GDS-A.jsonl not found");
    }
}

/// SCRIPT-01-81: a poller tests only what its own request got. The platform machine's global event
/// 131 (three unset flags false, `P63\n0.lua`) read the answer another machine's poller had left
/// in the shared variable cache and fired the tick the machine entered `_IDLE` (26); the original's
/// trace has no fire there, because the event's own first request goes out at tick 61 (interval 60,
/// stamp 0) and is answered one tick later.
#[test]
fn a_global_event_waits_for_its_own_first_answer() {
    let Some(fires) = our_all_fires() else {
        return;
    };
    let early: Vec<_> = fires
        .iter()
        .filter(|(tick, npc, name)| {
            *npc == 0 && name.starts_with("GlobalEvent - Transition - 131 ") && *tick < 62
        })
        .collect();
    assert!(
        early.is_empty(),
        "event 131 fired before its first answer: {early:?}"
    );
}
