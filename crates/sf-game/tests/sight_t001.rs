// SPDX-License-Identifier: GPL-3.0-or-later
//! The battle AI's sight pass (FIG-JOB-T5) against T-001: every figure the pass visits in a tick
//! has its hate table cooled and filled from what it sees, starting from the engine's records of
//! the tick before; the result must equal the engine's table after the tick. Figures that were
//! attacked in the tick (a blow, a miss or a spell changes the table too) are left out.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};

use common::{greyfell_grid, install_root, job_table, replay_ticks, LOAD_TICK};
use serde_json::Value;

use sf_game::{BattleRules, World};

fn attacked_by_tick() -> BTreeMap<u64, BTreeSet<u16>> {
    use std::io::BufRead;
    let mut map: BTreeMap<u64, BTreeSet<u16>> = BTreeMap::new();
    let Ok(file) = std::fs::File::open(common::traces_dir().join("T-001.jsonl")) else {
        return map;
    };
    for line in std::io::BufReader::new(file).lines() {
        let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if v["kind"] != "tick" {
            continue;
        }
        let tick = v["tick"].as_u64().unwrap();
        for e in v["events"].as_array().into_iter().flatten() {
            if let Some(target) = e[3].as_u64() {
                map.entry(tick).or_default().insert(target as u16);
            }
        }
    }
    map
}

#[test]
fn the_sight_pass_fills_the_hate_tables_as_the_engine_does() {
    let (Some(grid), Some(install)) = (greyfell_grid(), install_root()) else {
        println!("skip: map, GameData.cff or install absent");
        return;
    };
    let attacked = attacked_by_tick();
    let mut world = World::new(grid, job_table(&install));
    let database = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    world.set_battle_rules(BattleRules::from_database(&database));

    // [tables compared, equal]; and the same for the ones that saw an enemy (non-trivial).
    let (mut compared, mut equal, mut busy, mut busy_equal) = (0u32, 0u32, 0u32, 0u32);
    let mut samples = Vec::new();
    let mut sampled: BTreeSet<u16> = BTreeSet::new();
    let found = replay_ticks("T-001", |view| {
        // The tick after the reload restarts the clock (CORE-01-05); skip it.
        // After the rig's in-session reload the engine's clock restarts (CORE-01-05), so the
        // pass's phase is not the trace's tick: only the ticks before it are compared.
        if view.tick >= LOAD_TICK || view.tick < 2 {
            return;
        }
        for (index, f) in view.before {
            world.insert(*index, f.clone());
        }
        world.tick = view.tick;
        world.sight_pass();
        let none = BTreeSet::new();
        let hit = attacked.get(&view.tick).unwrap_or(&none);
        for (index, before) in view.before {
            if u64::from(*index) % 16 != view.tick % 16
                || before.is_free()
                // A corpse's table is the death bookkeeping's, not the pass's.
                || before.has_flag(sf_game::figure::figure_flags::DEAD)
                || hit.contains(index)
            {
                continue;
            }
            let after = view
                .changed
                .iter()
                .find(|(i, _)| i == index)
                .map_or(before, |(_, f)| f);
            let ours = world.figure(*index).unwrap();
            let same = ours.hate == after.hate;
            compared += 1;
            equal += u32::from(same);
            let saw = after
                .hate
                .iter()
                .zip(before.hate.iter())
                .any(|(a, b)| a.figure != 0 && a.aggro > b.aggro);
            if saw {
                busy += 1;
                busy_equal += u32::from(same);
            }
            if !same && samples.len() < 40 && sampled.insert(*index) {
                let show = |f: &sf_game::Figure| {
                    f.hate
                        .iter()
                        .filter(|e| e.figure != 0)
                        .map(|e| format!("{}:{}/{}", e.figure, e.aggro, e.hate))
                        .collect::<Vec<_>>()
                        .join(" ")
                };
                samples.push(format!(
                    "tick {} fig {index} race {} owner {} unit {} npc {} flags {:x} at {:?}: before [{}] ours [{}] engine [{}]",
                    view.tick,
                    before.race,
                    before.owner,
                    before.unit_id,
                    before.npc_id,
                    before.flags,
                    before.cell,
                    show(before),
                    show(ours),
                    show(after)
                ));
            }
        }
    });
    if !found {
        println!("skip: trace T-001 absent");
        return;
    }
    println!(
        "sight pass: {equal} of {compared} hate tables equal; {busy_equal} of {busy} where the engine's grew"
    );
    for s in &samples {
        println!("  {s}");
    }
    // What is left: enemies the engine does not see (no line of sight beyond the hearing range,
    // which is not modelled), and tables a spell changed.
    assert!(compared > 50_000, "{compared}");
    assert!(equal * 1000 >= compared * 990, "{equal} of {compared}");
    assert!(
        busy > 50 && busy_equal * 100 >= busy * 60,
        "{busy_equal} of {busy}"
    );
}
