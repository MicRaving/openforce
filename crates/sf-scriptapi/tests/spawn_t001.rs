// SPDX-License-Identifier: GPL-3.0-or-later
//! Script-spawned figures built from the unit table, compared with the engine's records of the
//! same spawns in trace T-001 (FIG-STAT-T2 applied to `FigureSpawn`, SCRIPT-01-T4): the patrol
//! groups of ticks 35..40, the animals of tick 41 (where the random unit agrees) and the RtsSpawn
//! groups of ticks 63..65. Each spawned slot is compared on the tick it first appears.
//!
//! Skips when the install, the corpus map or the trace is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;

use sf_game::spawn::SPAWN_FLAG;
use sf_game::{AttributeId, Figure, GridPlanner, World};
use sf_scriptapi::ScriptApi;

const LAST_TICK: u64 = 70;

fn table_of(world: &World) -> BTreeMap<u16, Figure> {
    world.figures().map(|(i, f)| (i, f.clone())).collect()
}

fn run() -> Option<String> {
    let install = common::install_root()?;
    let ticks = common::read_ticks("T-001", LAST_TICK)?;
    let grid = common::greyfell_grid(&install)?;
    let trace = common::tables(&ticks);
    let mut world = World::new(grid, common::job_table(&install));
    world.units = Some(common::unit_catalog(&install)?);
    for (slot, f) in &trace[0] {
        world.insert(*slot, f.clone());
    }
    world.tick = 1;
    let mut api = ScriptApi::new(&install, 63).expect("script host");
    api.pump(&mut world);
    let mut ours = vec![table_of(&world)];
    for t in 2..=LAST_TICK {
        world.step(&mut GridPlanner);
        if t == 2 {
            for (slot, f) in &ticks[1].changed {
                if !trace[0].contains_key(slot) {
                    world.insert(*slot, f.clone());
                }
            }
        }
        api.pump(&mut world);
        ours.push(table_of(&world));
    }

    let mut fields: BTreeMap<&str, (usize, usize)> = BTreeMap::new();
    // The `_INIT` vanishes of tick 3 (CUTSCENE-01-11): job 105 and its countdown, as the engine's.
    for (slot, e) in &trace[2] {
        if !trace[1].get(slot).is_some_and(|b| b.npc_id != 0) || e.npc_id != 0 {
            continue;
        }
        let entry = fields.entry("vanish job and countdown").or_default();
        entry.1 += 1;
        if ours[2]
            .get(slot)
            .is_some_and(|o| o.job.id == e.job.id && o.countdown == e.countdown)
        {
            entry.0 += 1;
        }
    }
    let mut lines = Vec::new();
    let mut compared = 0usize;
    let mut roaming = 0usize;
    let verbose = std::env::var_os("SFSA_VERBOSE").is_some();
    for t in 2..=LAST_TICK as usize {
        let (before, now) = (&trace[t - 2], &trace[t - 1]);
        for (slot, e) in now {
            if before.contains_key(slot) || e.flags & SPAWN_FLAG == 0 {
                continue;
            }
            let Some(o) = ours[t - 1].get(slot) else {
                lines.push(format!("tick {t} slot {slot}: not spawned by us"));
                continue;
            };
            if o.unit_id != e.unit_id {
                // The animals' units are drawn from the stream; only equal units compare.
                continue;
            }
            compared += 1;
            let mut same = |name: &'static str, ok: bool, detail: String| {
                let entry = fields.entry(name).or_default();
                entry.1 += 1;
                if ok {
                    entry.0 += 1;
                } else {
                    lines.push(format!(
                        "tick {t} slot {slot} unit {}: {name} differs {detail}",
                        e.unit_id
                    ));
                }
            };
            same(
                "race",
                o.race == e.race,
                format!("{} vs {}", o.race, e.race),
            );
            same(
                "level",
                o.level == e.level,
                format!("{} vs {}", o.level, e.level),
            );
            same(
                "owner",
                o.owner == e.owner,
                format!("{} vs {}", o.owner, e.owner),
            );
            same(
                "npc_id",
                o.npc_id == e.npc_id,
                format!("{} vs {}", o.npc_id, e.npc_id),
            );
            same(
                "clan",
                o.clan == e.clan,
                format!("{} vs {}", o.clan, e.clan),
            );
            same(
                "flags",
                o.flags == e.flags,
                format!("{:#x} vs {:#x}", o.flags, e.flags),
            );
            same(
                "equipment",
                o.equipment == e.equipment,
                format!("{:?} vs {:?}", o.equipment, e.equipment),
            );
            same(
                "melee",
                o.melee == e.melee,
                format!("{:?} vs {:?}", o.melee, e.melee),
            );
            same("ranged", o.ranged == e.ranged, String::new());
            if e.job.id.0 != 42 {
                // [trace T-001] four deer already walk on their first record: the free-roam
                // turn of an idle owner-0 figure (FIG-JOB-09, 0x006DF1F0), not modelled. Their
                // cell is one step from where they were placed.
                roaming += 1;
                let step = o.cell.x.abs_diff(e.cell.x) <= 1 && o.cell.y.abs_diff(e.cell.y) <= 1;
                same(
                    "cell (roaming, within a step)",
                    step,
                    format!("{:?} vs {:?}", o.cell, e.cell),
                );
                continue;
            }
            same(
                "cell",
                o.cell == e.cell,
                format!("{:?} vs {:?}", o.cell, e.cell),
            );
            same(
                "job",
                o.job.id == e.job.id && o.job.flags == e.job.flags,
                format!(
                    "{}/{:#x} vs {}/{:#x}",
                    o.job.id.0, o.job.flags, e.job.id.0, e.job.flags
                ),
            );
            let blocks = AttributeId::ALL.iter().all(|&id| {
                let (a, b) = (o.stats.get(id), e.stats.get(id));
                a.base == b.base
                    && a.equip == b.equip
                    && a.buff == b.buff
                    && a.kind == b.kind
                    && a.used == b.used
            });
            same("blocks", blocks, String::new());
            if verbose {
                println!(
                    "tick {t} slot {slot} unit {}: cell {:?} job {} mode {} walk_to {:?} cd {}                      next {} | ours cell {:?}",
                    e.unit_id,
                    (e.cell.x, e.cell.y),
                    e.job.id.0,
                    e.job.walking_mode,
                    e.job.walk_to,
                    e.countdown,
                    e.next_job.id.0,
                    (o.cell.x, o.cell.y)
                );
            }
            if verbose && !blocks {
                for id in AttributeId::ALL {
                    let (a, b) = (o.stats.get(id), e.stats.get(id));
                    if a != b {
                        println!("  slot {slot} {id:?}: ours {a:?} engine {b:?}");
                    }
                }
            }
        }
    }
    let mut out = vec![format!(
        "compared {compared} spawned figures ({roaming} roaming on their first record)"
    )];
    for (name, (ok, of)) in &fields {
        out.push(format!("{name}: {ok}/{of}"));
    }
    out.extend(lines);
    Some(out.join("\n"))
}

#[test]
fn script_spawns_are_built_like_the_engines() {
    let child = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(run)
        .unwrap();
    let Some(report) = child.join().unwrap() else {
        eprintln!("skipped: install, corpus map or trace T-001 not found");
        return;
    };
    println!("{report}");
    assert!(
        !report.starts_with("compared 0 "),
        "nothing compared:\n{report}"
    );
    for line in report.lines().skip(1) {
        let Some((name, score)) = line.split_once(": ") else {
            continue;
        };
        if let Some((ok, of)) = score.split_once('/') {
            assert_eq!(ok, of, "{name} differs:\n{report}");
        }
    }
}
