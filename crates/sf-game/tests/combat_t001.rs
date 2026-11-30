// SPDX-License-Identifier: GPL-3.0-or-later
//! Trace-diff of the combat arithmetic against the original game: T-001 (docs/spec/TRACES.md).
//!
//! Every `hit_chance` event of the trace (`[kind, inside_step, src, tgt, result]`) must equal
//! [`hit_chance`] on the two figure records as they stood before that tick, and every
//! `reduced_damage` event (`[kind, inside_step, src, tgt, raw, result]`) must equal
//! [`reduced_damage`] on the same records. The spec counts 185 hit-chance and 166 reduction events.
//!
//! Needs the trace (`OPENFORCE_TRACES`, default `target/rig/traces`); skips when it is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use common::{replay_ticks, traces_dir};
use serde_json::Value;
use sf_game::combat::{hit_chance, reduced_damage, DamageModifiers};
use sf_game::Figure;

/// Events of every tick record, in file order (the same order `replay_ticks` visits them).
fn tick_events() -> Option<Vec<Vec<Value>>> {
    let text = std::fs::read_to_string(traces_dir().join("T-001.jsonl")).ok()?;
    let mut out = Vec::new();
    for line in text.lines() {
        let v: Value = serde_json::from_str(line).ok()?;
        if v["kind"] != "tick" {
            continue;
        }
        out.push(v["events"].as_array().cloned().unwrap_or_default());
    }
    Some(out)
}

/// Lookup helper: the event array's `n`th field as an unsigned number.
fn field(event: &[Value], n: usize) -> u64 {
    event.get(n).and_then(Value::as_u64).unwrap_or(u64::MAX)
}

/// Weapon sharpness and race sensitivities of the T-001 targets (COMBAT-01-04): sharpness 0 or 100
/// was seen and every race had blunt = slash = 100. With blunt = slash the sharpness term cancels,
/// so sharpness 0 gives the same K for every weapon the trace uses.
const T001_MODIFIERS: DamageModifiers = DamageModifiers {
    sharpness: 0,
    blunt: 100,
    slash: 100,
};

#[test]
fn every_traced_hit_chance_and_reduction_is_reproduced() {
    let Some(events) = tick_events() else {
        println!("skip: trace T-001 absent");
        return;
    };
    let mut visit = 0usize;
    let (mut hits, mut hits_ok) = (0u32, 0u32);
    let (mut cuts, mut cuts_ok) = (0u32, 0u32);
    let mut missing = 0u32;
    let mut first_mismatches: Vec<String> = Vec::new();

    let found = replay_ticks("T-001", |view| {
        let these = events.get(visit).cloned().unwrap_or_default();
        visit += 1;
        for event in &these {
            let Some(arr) = event.as_array() else {
                continue;
            };
            let kind = arr.first().and_then(Value::as_str).unwrap_or("");
            let src_id = field(arr, 2) as u16;
            let tgt_id = field(arr, 3) as u16;
            let (Some(src), Some(tgt)) = (view.before.get(&src_id), view.before.get(&tgt_id))
            else {
                missing += 1;
                continue;
            };
            match kind {
                "hit_chance" => {
                    hits += 1;
                    let ours = hit_chance(src, tgt, 0);
                    let theirs = field(arr, 4);
                    if u64::from(ours) == theirs {
                        hits_ok += 1;
                    } else if first_mismatches.len() < 8 {
                        first_mismatches.push(format!(
                            "tick {} hit_chance {src_id}->{tgt_id}: ours {ours}, trace {theirs}",
                            view.tick
                        ));
                    }
                }
                "reduced_damage" => {
                    cuts += 1;
                    let raw = field(arr, 4) as u16;
                    let ours = reduced_damage(src, tgt, raw, T001_MODIFIERS, false);
                    let theirs = field(arr, 5);
                    if u64::from(ours) == theirs {
                        cuts_ok += 1;
                    } else if first_mismatches.len() < 8 {
                        first_mismatches.push(format!(
                            "tick {} reduced_damage {src_id}->{tgt_id} raw {raw}: ours {ours}, trace {theirs}",
                            view.tick
                        ));
                    }
                }
                _ => {}
            }
        }
    });
    if !found {
        println!("skip: trace T-001 absent");
        return;
    }
    println!("T-001 hit_chance: {hits_ok} of {hits} match");
    println!("T-001 reduced_damage: {cuts_ok} of {cuts} match ({missing} events without records)");
    for m in &first_mismatches {
        println!("  {m}");
    }
    assert_eq!((hits_ok, hits), (185, 185));
    assert_eq!((cuts_ok, cuts), (166, 166));
}

fn figure(level: u8, dexterity: u16, agility: u16, armour: u16, strength: u16) -> Figure {
    let mut f = Figure {
        level,
        ..Figure::default()
    };
    f.stats.dexterity.base = dexterity;
    f.stats.agility.base = agility;
    f.stats.armor.base = armour;
    f.stats.strength.base = strength;
    f
}

/// COMBAT-01-02 vectors from T-000 and T-001: the hero (dexterity 25) against wolves.
#[test]
fn hit_chance_spec_vectors() {
    let hero = figure(1, 25, 25, 0, 25);
    assert_eq!(hit_chance(&hero, &figure(1, 0, 20, 0, 0), 0), 68);
    assert_eq!(hit_chance(&hero, &figure(1, 0, 12, 0, 0), 0), 81);
    assert_eq!(hit_chance(&hero, &figure(1, 0, 25, 0, 0), 0), 60);
}

/// COMBAT-01-04 vectors: the hero (strength 25, level 1) against armour 10 gives K = 6818.
#[test]
fn reduction_spec_vectors() {
    let hero = figure(1, 0, 0, 0, 25);
    let wolf = figure(1, 0, 0, 10, 0);
    assert_eq!(reduced_damage(&hero, &wolf, 4, T001_MODIFIERS, false), 3);
    assert_eq!(reduced_damage(&hero, &wolf, 3, T001_MODIFIERS, false), 2);
    assert_eq!(reduced_damage(&hero, &wolf, 2, T001_MODIFIERS, false), 1);
}
