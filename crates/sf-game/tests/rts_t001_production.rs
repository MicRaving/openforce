// SPDX-License-Identifier: GPL-3.0-or-later
//! The monument's production against T-001 (RTS-01-05): the human player's worker clicks (a
//! figure appears waiting inside) and the ticks the workers come out, replayed through the
//! engine's rules - one production at a time, the creature's spawn time scaled by the rune
//! power, 400 power per worker and 100 back whenever the engine's step counter is a multiple of
//! 60. The step counter is the trace's `clock` (CGdMain+0x14, the word at +12): it equals the
//! trace tick until the level-up save and runs 12 behind it afterwards. Also checks the body a
//! plain and an employed worker wear (RTS-01-07).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet, VecDeque};
use std::io::BufRead;

use common::{replay_ticks, traces_dir};
use sf_game::rts::monument::{
    worker_production_ticks, POWER_MAX, POWER_REGEN, POWER_REGEN_PERIOD, WORKER_POWER,
};

/// The engine's step counter at each trace tick (`clock` bytes 12..16).
fn engine_steps() -> BTreeMap<u64, u64> {
    let Ok(f) = std::fs::File::open(traces_dir().join("T-001.jsonl")) else {
        return BTreeMap::new();
    };
    let mut out = BTreeMap::new();
    for line in std::io::BufReader::new(f).lines() {
        let v: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
        if v["kind"] != "tick" {
            continue;
        }
        let Some(clock) = v["clock"].as_array() else {
            continue;
        };
        let byte = |i: usize| clock.get(i).and_then(|b| b.as_u64()).unwrap_or(0);
        let step = byte(12) | byte(13) << 8 | byte(14) << 16 | byte(15) << 24;
        out.insert(v["tick"].as_u64().unwrap(), step);
    }
    out
}

/// Replay the queue through the rules, regenerating when `step(tick) % 60 == 0`; returns the
/// release ticks and the power at the two saves' trace ticks (8911, 11484).
fn model(clicks: &[u64], first: u64, last: u64, step: impl Fn(u64) -> u64) -> (Vec<u64>, [u32; 2]) {
    let mut queue: VecDeque<u64> = VecDeque::new();
    let mut clicks = clicks.iter().copied().peekable();
    let (mut power, mut progress) = (POWER_MAX, 0u16);
    let mut out = Vec::new();
    let mut at_saves = [0u32; 2];
    for tick in first..=last.max(11_484) {
        if tick == 8911 {
            at_saves[0] = power;
        }
        if tick == 11_484 {
            at_saves[1] = power;
        }
        while clicks.peek().is_some_and(|&c| c <= tick) {
            queue.push_back(clicks.next().unwrap());
        }
        if step(tick).is_multiple_of(POWER_REGEN_PERIOD) {
            power = (power + POWER_REGEN).min(POWER_MAX);
        }
        if progress == 0 && !queue.is_empty() {
            // Human worker creature 137: spawn time 3000 ms = 30 ticks.
            progress = worker_production_ticks(30, power);
            power = power.saturating_sub(WORKER_POWER);
        }
        if progress > 0 {
            progress -= 1;
            if progress == 0 {
                queue.pop_front();
                out.push(tick);
            }
        }
    }
    (out, at_saves)
}

#[test]
fn worker_production_follows_the_rune_power() {
    let mut clicks: Vec<u64> = Vec::new();
    let mut released: Vec<u64> = Vec::new();
    let mut bodies: Vec<(u8, u16)> = Vec::new();
    let found = replay_ticks("T-001", |view| {
        for (index, f) in view.changed {
            if f.owner != 1 || f.unit_id != 0 || f.race != 1 {
                continue;
            }
            let was = view.before.get(index);
            if f.has_flag(2) && was.is_none_or(|w| !w.has_flag(2) || w.owner != 1) {
                clicks.push(view.tick);
            }
            if was.is_some_and(|w| w.has_flag(2)) && !f.has_flag(2) {
                released.push(view.tick);
            }
            let body = (f.job.task, f.equipment[2]);
            if matches!(body.0, 2..=8) && !bodies.contains(&body) {
                bodies.push(body);
            }
        }
    });
    if !found {
        println!("skip: trace T-001 absent");
        return;
    }
    let steps = engine_steps();
    println!("clicks {clicks:?}");
    println!("released {released:?}");
    println!("(kind, chest item) worn: {bodies:?}");
    // The body rule (0x006F83D0 / 0x006F84C1): plain worker 81, employed 82.
    assert!(bodies.contains(&(2, 81)));
    assert!(bodies
        .iter()
        .all(|&(k, b)| b == if k == 2 { 81 } else { 82 }));
    let (first, last) = (clicks[0], *released.last().unwrap());
    let traced: BTreeSet<u64> = released.iter().copied().collect();
    // The engine's counter; ticks between two records run on from the last one seen.
    let step = |t: u64| {
        steps
            .range(..=t)
            .next_back()
            .map_or(t, |(&at, &s)| s + (t - at))
    };
    let (out, saves) = model(&clicks, first, last, step);
    let exact = out.iter().filter(|t| traced.contains(t)).count();
    println!(
        "engine counter: {exact} / {} exact, power at the saves {saves:?}: {out:?}",
        released.len()
    );
    // The trace tick taken for the counter: the late releases drift (the counter fell 12 behind).
    let (naive, _) = model(&clicks, first, last, |t| t);
    let naive_exact = naive.iter().filter(|t| traced.contains(t)).count();
    println!(
        "trace tick as the counter: {naive_exact} / {} exact",
        released.len()
    );
    assert_eq!(saves, [6000, 6300], "the T-001 saves' rune power");
    assert_eq!(exact, released.len());
}
