// SPDX-License-Identifier: GPL-3.0-or-later
//! The monsters that fought the hero in T-001, replayed in our World one tick at a time.
//!
//! Every tick starts from the engine's records. The figures are swept in index order, as the
//! engine does: a figure that is not replayed takes the engine's end-of-tick record (so the later
//! figures see where it stepped), and the blows it dealt to a replayed monster are applied to that
//! monster at that point. A replayed monster then takes its turn in our World and its record must
//! equal the engine's: cell, countdown, carry, job and target. Idle monsters only take a turn when
//! their countdown is spent (or was cut to 1 by an attack), which is when the battle check runs;
//! what that check decides is compared with what the engine's monster did.
//!
//! Random outcomes come from the trace's events (the hit roll and weapon damage of a swing), as in
//! `world_t001.rs`; which hits stagger is read from the engine's job change.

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
use sf_game::figure::figure_flags;
use sf_game::handlers::{ResistContext, RollSource, SwingContext, SwingRoll};
use sf_game::{BattleRules, Figure, GameRng, GridPlanner, JobId, World};

const HERO: u16 = 167;

fn u16_at(event: &Value, i: usize) -> u16 {
    event[i].as_u64().unwrap_or(0) as u16
}

fn name(event: &Value) -> &str {
    event[0].as_str().unwrap_or("")
}

/// The outcomes the original produced for one monster's swing this tick.
struct Scripted {
    swing: Option<(u16, bool)>,
}

impl RollSource for Scripted {
    fn swing(&mut self, _rng: &mut GameRng, _ctx: &SwingContext) -> SwingRoll {
        match self.swing {
            Some((raw, hit)) => SwingRoll { raw, hit },
            None => SwingRoll { raw: 0, hit: false },
        }
    }

    fn resisted(&mut self, _rng: &mut GameRng, _ctx: &ResistContext) -> bool {
        true
    }
}

fn load_events() -> BTreeMap<u64, Vec<Value>> {
    use std::io::BufRead;
    let mut map = BTreeMap::new();
    let Ok(file) = std::fs::File::open(common::traces_dir().join("T-001.jsonl")) else {
        return map;
    };
    for line in std::io::BufReader::new(file).lines() {
        let v: Value = serde_json::from_str(&line.unwrap()).unwrap();
        if v["kind"] == "tick" {
            if let Some(events) = v["events"].as_array() {
                if !events.is_empty() {
                    map.insert(v["tick"].as_u64().unwrap(), events.clone());
                }
            }
        }
    }
    map
}

fn same_core(ours: &Figure, engine: &Figure) -> bool {
    ours.cell == engine.cell
        && ours.countdown == engine.countdown
        && ours.countdown_carry == engine.countdown_carry
        && ours.job.id == engine.job.id
        && ours.job.target.kind == engine.job.target.kind
        && ours.job.target.index == engine.job.target.index
}

fn describe(f: &Figure) -> String {
    format!(
        "cell {:?} cd {}/{} job {} tg {}:{} fl {:x} pm {} wt {:?} code {:08x}",
        f.cell,
        f.countdown,
        f.countdown_carry,
        f.job.id.0,
        f.job.target.kind,
        f.job.target.index,
        f.job.flags,
        f.job.pathing_mode,
        f.job.walk_to,
        f.path_code.0
    )
}

fn is_idle(id: JobId) -> bool {
    matches!(id.0, 1 | 42 | 106 | 140)
}

#[test]
fn the_monsters_that_fought_the_hero_match_the_engine() {
    let (Some(grid), Some(install)) = (greyfell_grid(), install_root()) else {
        println!("skip: map, GameData.cff or install absent");
        return;
    };
    // The monsters under test: owner 0 figures that hunted or hit the hero at some point.
    let mut set: BTreeSet<u16> = BTreeSet::new();
    let found = replay_ticks("T-001", |view| {
        for (index, f) in view.changed {
            if f.owner == 0
                && matches!(f.job.id.0, 39 | 40)
                && f.job.target.kind == 1
                && f.job.target.index == HERO
            {
                set.insert(*index);
            }
        }
    });
    if !found {
        println!("skip: trace T-001 absent");
        return;
    }
    let events_by_tick = load_events();
    let mut world = World::new(grid, job_table(&install));
    let database = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    world.set_battle_rules(BattleRules::from_database(&database));
    // Idle monsters whose battle check ran: [runs, engine starts, ours agree, ours extra].
    let (mut runs, mut engine_starts, mut agree, mut extra) = (0u32, 0u32, 0u32, 0u32);
    // First steps of the fights we started and the engine did too: compared on core fields.
    let (mut start_steps, mut start_steps_equal) = (0u32, 0u32);
    // The fights themselves: ticks of jobs 39, 40, 111 replayed from the engine's own state.
    let mut classes: BTreeMap<u16, [u32; 2]> = BTreeMap::new();
    let mut samples: Vec<String> = Vec::new();
    let mut start_samples: Vec<String> = Vec::new();

    replay_ticks("T-001", |view| {
        if view.tick == LOAD_TICK {
            return;
        }
        let events: &[Value] = events_by_tick.get(&view.tick).map_or(&[], |v| v.as_slice());
        world.tick = view.tick;
        for (index, f) in view.before {
            world.insert(*index, f.clone());
        }
        let mut order: Vec<u16> = view.before.keys().copied().collect();
        for (index, _) in view.changed {
            if !order.contains(index) {
                order.push(*index);
            }
        }
        order.sort_unstable();
        for index in order {
            let engine_after = view
                .changed
                .iter()
                .find(|(i, _)| *i == index)
                .map(|(_, f)| f.clone())
                .or_else(|| view.before.get(&index).cloned());
            let Some(engine_after) = engine_after else {
                continue;
            };
            if !set.contains(&index) {
                // Not replayed: take the engine's record, and deal what it dealt to the monsters
                // under test (their own state is ours, not the engine's).
                world.insert(index, engine_after);
                for e in events.iter().filter(|e| u16_at(e, 2) == index) {
                    let target = u16_at(e, 3);
                    if !set.contains(&target) || target == index {
                        continue;
                    }
                    match name(e) {
                        "deal_damage" => world.deal_damage(index, target, u16_at(e, 4)),
                        "hit_chance" => {
                            let damaged = events.iter().any(|d| {
                                name(d) == "deal_damage"
                                    && u16_at(d, 2) == index
                                    && u16_at(d, 3) == target
                            });
                            if !damaged {
                                world.provoke(index, target, 0);
                            }
                        }
                        _ => {}
                    }
                }
                continue;
            }
            // A monster under test: its turn.
            let Some(before) = view.before.get(&index) else {
                world.insert(index, engine_after);
                continue;
            };
            let job_before = before.job.id;
            let reaction_entry =
                engine_after.job.id == JobId::CRITICAL_HIT && job_before != engine_after.job.id;
            let attacker = events
                .iter()
                .find(|e| name(e) == "deal_damage" && u16_at(e, 3) == index)
                .map(|e| u16_at(e, 2));
            if reaction_entry {
                world.hit_reaction(index, attacker.unwrap_or(0));
            }
            let me = world
                .figure(index)
                .cloned()
                .unwrap_or_else(|| before.clone());
            let due = me.countdown <= 1 || me.has_flag(figure_flags::REDO);
            let fighting = matches!(job_before.0, 39 | 40 | 111);
            let idle = is_idle(job_before);
            if !(fighting || (idle && due)) || engine_after.has_flag(figure_flags::DEAD) {
                // Nothing to replay (counting down, dying, or another job): the engine's record.
                world.insert(index, engine_after);
                continue;
            }
            // Its swing, as the engine rolled it.
            let mut script = Scripted { swing: None };
            for e in events.iter().filter(|e| u16_at(e, 2) == index) {
                match name(e) {
                    "hit_chance" => script.swing = Some((0, false)),
                    "reduced_damage" => {
                        if let Some((_, hit)) = script.swing {
                            script.swing = Some((u16_at(e, 4), hit));
                        }
                    }
                    "deal_damage" => {
                        if let Some((raw, _)) = script.swing {
                            script.swing = Some((raw, true));
                        }
                    }
                    _ => {}
                }
            }
            world.handlers.rolls = Box::new(script);
            world.step_figure(index, &mut GridPlanner);
            let _ = world.take_events();
            let ours = world.figure(index).cloned().unwrap();
            let engine_started = is_idle(job_before)
                && matches!(engine_after.job.id.0, 39 | 40)
                && engine_after.job.target.kind == 1;
            let ours_started = is_idle(job_before)
                && matches!(ours.job.id.0, 39 | 40)
                && ours.job.target.kind == 1;
            if idle {
                runs += 1;
                engine_starts += u32::from(engine_started);
                if engine_started && ours_started {
                    if ours.job.id == engine_after.job.id
                        && ours.job.target.index == engine_after.job.target.index
                    {
                        agree += 1;
                    }
                    start_steps += 1;
                    if same_core(&ours, &engine_after) {
                        start_steps_equal += 1;
                    } else if start_samples.len() < 12 {
                        start_samples.push(format!(
                            "tick {} fig {index}: ours {} | engine {}",
                            view.tick,
                            describe(&ours),
                            describe(&engine_after)
                        ));
                    }
                }
                if ours_started && !engine_started {
                    extra += 1;
                }
                if engine_started != ours_started && samples.len() < 30 {
                    samples.push(format!(
                        "tick {} fig {index} (unit {}): engine {} ours {} (hate {:?})",
                        view.tick,
                        before.unit_id,
                        if engine_started {
                            "starts"
                        } else {
                            "does not start"
                        },
                        if ours_started { "starts" } else { "does not" },
                        before
                            .hate
                            .iter()
                            .filter(|e| e.figure != 0)
                            .collect::<Vec<_>>()
                    ));
                }
            } else {
                let class = classes.entry(job_before.0).or_default();
                class[0] += 1;
                if same_core(&ours, &engine_after) {
                    class[1] += 1;
                } else if samples.len() < 30 {
                    samples.push(format!(
                        "tick {} fig {index} class {}: ours {} | engine {}",
                        view.tick,
                        job_before.0,
                        describe(&ours),
                        describe(&engine_after)
                    ));
                }
            }
            // One-step prediction: the next tick starts from the engine's record.
            world.insert(index, engine_after);
        }
    });
    println!("monsters replayed: {}", set.len());
    println!(
        "battle check on idle monsters: {runs} runs; engine started {engine_starts}, ours agrees on {agree}, ours started where the engine did not {extra}; first steps equal {start_steps_equal} of {start_steps}"
    );
    for (class, [seen, equal]) in &classes {
        println!("job {class:>3}: {seen:>5} ticks replayed, {equal:>5} equal");
    }
    for s in &samples {
        println!("  {s}");
    }
    for s in &start_samples {
        println!("  start: {s}");
    }
    assert!(set.len() >= 10, "{} monsters", set.len());
    // The 8 fights the AI started on its own: ours finds 5 (the other 3 are a pack woken by an
    // alarm), starts 3 the engine did not, and the first step of every shared start is equal.
    assert_eq!(engine_starts, 8);
    assert!(agree >= 5, "{agree} of {engine_starts}");
    assert!(extra <= 3, "{extra} extra starts");
    assert_eq!(start_steps_equal, start_steps);
    // Hunting, hitting and staggered ticks from the engine's own state.
    for (class, floor) in [(39u16, 97u32), (40, 98), (111, 92)] {
        let [seen, equal] = classes.get(&class).copied().unwrap_or([0, 0]);
        assert!(
            seen > 0 && equal * 100 >= seen * floor,
            "job {class}: {equal} of {seen}"
        );
    }
}
