// SPDX-License-Identifier: GPL-3.0-or-later
//! The Greyfell opening cutscene (`n0_CutsceneTheBeginning.lua`) run by the pump against a world
//! seeded from trace T-001, compared with what the original did (CUTSCENE-01-T1):
//!
//! * the ticks each speaker's IS_TALKING flag goes on and off (19 lines);
//! * the ticks the camera programs reach the client, against the ticks T-001's camera jumps to a
//!   new flight (and leaves the scripted mode);
//! * the facings `LookAtFigure` gives.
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

use sf_game::figure::figure_flags;
use sf_game::{Figure, GridPlanner, World};
use sf_scriptapi::cutscene::CutsceneEvent;
use sf_scriptapi::ScriptApi;

const LAST_TICK: u64 = 1320;

/// [trace T-001] The ticks the recorded camera starts a new scripted flight (a jump of the eye),
/// and the tick it is back in the standard mode (`target/cutscene/t001_cam.jsonl`, CUTSCENE-01-T1).
const TRACE_CAMERA: [u64; 9] = [50, 324, 604, 644, 868, 930, 1098, 1202, 1292];

/// (tick, slot, on) for every IS_TALKING change of the speakers.
fn talk_changes(tables: &[BTreeMap<u16, Figure>], slots: &[u16]) -> Vec<(u64, u16, bool)> {
    let mut out = Vec::new();
    for w in 1..tables.len() {
        for &s in slots {
            let on = |t: &BTreeMap<u16, Figure>| {
                t.get(&s)
                    .is_some_and(|f| f.flags & figure_flags::IS_TALKING != 0)
            };
            let (a, b) = (on(&tables[w - 1]), on(&tables[w]));
            if a != b {
                out.push((w as u64 + 1, s, b));
            }
        }
    }
    out
}

fn table_of(world: &World) -> BTreeMap<u16, Figure> {
    (1..sf_game::spawn::FIGURE_SLOTS)
        .filter_map(|i| world.figure(i).map(|f| (i, f.clone())))
        .collect()
}

fn run() -> Option<String> {
    let install = common::install_root()?;
    let ticks = common::read_ticks("T-001", LAST_TICK)?;
    let grid = common::greyfell_grid(&install)?;
    let trace_tables = common::tables(&ticks);

    let mut world = World::new(grid, common::job_table(&install));
    for (slot, f) in &trace_tables[0] {
        world.insert(*slot, f.clone());
    }
    world.tick = 1;
    let mut api = ScriptApi::new(&install, 63).expect("script host");
    let mut ours = Vec::new();
    let mut camera = Vec::new();
    let mut begin_end = Vec::new();
    let mut said = Vec::new();
    let mut take = |api: &mut ScriptApi| {
        for e in api.take_cutscene_events() {
            match e {
                CutsceneEvent::Camera(c) => camera.push(c.tick),
                CutsceneEvent::Begin { tick } => begin_end.push(("begin", tick)),
                CutsceneEvent::End { tick } => begin_end.push(("end", tick)),
                CutsceneEvent::Line(l) => said.push((l.tick, l.until, l.tag)),
            }
        }
    };
    api.pump(&mut world);
    take(&mut api);
    ours.push(table_of(&world));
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
        take(&mut api);
        ours.push(table_of(&world));
    }

    if std::env::var_os("SFSA_VERBOSE").is_some() {
        for t in (600..720).step_by(5) {
            if let Some(f) = ours[(t - 1) as usize].values().find(|f| f.npc_id == 2916) {
                println!(
                    "messenger t{t} cell {:?} job {} next {} walk {} cd {}",
                    (f.cell.x, f.cell.y),
                    f.job.id.0,
                    f.next_job.id.0,
                    f.stats.walk_speed.max(),
                    f.countdown
                );
            }
        }
        for f in api.fired().iter().filter(|f| {
            f.npc == 0
                && f.tick
                    < std::env::var("SFSA_FIRED_MAX")
                        .ok()
                        .and_then(|v| v.parse().ok())
                        .unwrap_or(200)
        }) {
            println!("fired {} {} -> {}", f.tick, f.transition, f.to);
        }
    }
    let npc_slot = |npc: u32| {
        trace_tables[700]
            .iter()
            .find(|(_, f)| f.npc_id == npc)
            .map(|(s, _)| *s)
            .unwrap()
    };
    let speakers = [167u16, npc_slot(3107), npc_slot(2916)];
    // The traced lines: each IS_TALKING on/off pair of any speaker, in order.
    let mut want = Vec::new();
    let mut open: BTreeMap<u16, u64> = BTreeMap::new();
    for (tick, slot, on) in talk_changes(&trace_tables, &speakers) {
        if on {
            open.insert(slot, tick);
        } else if let Some(start) = open.remove(&slot) {
            want.push((start, tick));
        }
    }
    want.sort_unstable();
    let mut lines = Vec::new();
    let mut talk_err = Vec::new();
    for (i, w) in want.iter().enumerate() {
        let g = said.get(i);
        let d = g.map(|g| (g.0 as i64 - w.0 as i64, g.1 as i64 - w.1 as i64));
        lines.push(format!(
            "line {:>2} {:<18}: trace {:>4}..{:>4}, ours {:?} (on, off error {d:?})",
            i,
            g.map_or("", |g| g.2.as_str()),
            w.0,
            w.1,
            g.map(|g| (g.0, g.1)),
        ));
        talk_err.push(d.map_or(i64::MAX, |(a, b)| a.abs().max(b.abs())));
    }
    lines.push(format!("lines: trace {}, ours {}", want.len(), said.len()));
    let cam_err: Vec<i64> = TRACE_CAMERA
        .iter()
        .zip(camera.iter())
        .map(|(w, g)| *g as i64 - *w as i64)
        .collect();
    lines.push(format!("camera cues: ours {camera:?}"));
    lines.push(format!("camera cues - trace: {cam_err:?}"));
    lines.push(format!("begin/end: {begin_end:?}"));
    for npc in [3107u32, 2916] {
        let cell = |tables: &[BTreeMap<u16, Figure>], t: u64| {
            tables[(t - 1) as usize]
                .values()
                .find(|f| f.npc_id == npc)
                .map(|f| (f.cell.x, f.cell.y))
        };
        lines.push(format!(
            "npc {npc}: trace t500 {:?} t700 {:?} t1000 {:?}; ours t500 {:?} t700 {:?} t1000 {:?}",
            cell(&trace_tables, 500),
            cell(&trace_tables, 700),
            cell(&trace_tables, 1000),
            cell(&ours, 500),
            cell(&ours, 700),
            cell(&ours, 1000)
        ));
    }
    // Facing after the first LookAtFigure (tick 56 in the trace).
    for s in speakers {
        let dir = |tables: &[BTreeMap<u16, Figure>], t: u64| {
            tables[(t - 1) as usize]
                .get(&s)
                .map(|f| f.direction.index())
        };
        lines.push(format!(
            "facing slot {s}: trace t60 {:?} t700 {:?}; ours t60 {:?} t700 {:?}",
            dir(&trace_tables, 60),
            dir(&trace_tables, 700),
            dir(&ours, 60),
            dir(&ours, 700)
        ));
    }
    let max_talk = talk_err.iter().copied().max().unwrap_or(i64::MAX);
    let max_cam = cam_err.iter().map(|e| e.abs()).max().unwrap_or(i64::MAX);
    lines.push(format!(
        "MAX talk error {max_talk} ticks, MAX camera error {max_cam} ticks, cues {}",
        camera.len()
    ));
    Some(lines.join("\n"))
}

#[test]
fn the_greyfell_opening_runs_on_the_traced_ticks() {
    let child = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(run)
        .unwrap();
    let Some(report) = child.join().unwrap() else {
        eprintln!("skipped: install, corpus map or trace T-001 not found");
        return;
    };
    println!("{report}");
    let tail = report.lines().last().unwrap_or_default().to_string();
    assert!(
        tail.contains("MAX talk error 1 ") || tail.contains("MAX talk error 0 "),
        "{report}"
    );
    assert!(
        tail.contains("MAX camera error 0 ") && tail.contains("cues 9"),
        "{report}"
    );
    // SCR-07 (CUTSCENE-01-02, "Closed"): the machine leaves DeferredPlatformInitState on 25, the
    // begin transition fires on 27 (the commit tick masks the new state's pollers, the answer
    // lands a tick later) and `CutSceneBegin` reaches the client on 28.
    assert!(
        report.contains("begin/end: [(\"begin\", 28)"),
        "the cutscene begins on the traced tick: {report}"
    );
}

/// The script API calls a Greyfell run reaches that the host does not carry out (recorded no-ops,
/// unbound names, conditions and actions the pump cannot evaluate), with their counts and first
/// ticks: 6,000 ticks (10 minutes) from the T-001 start, nobody playing.
fn gaps() -> Option<String> {
    let install = common::install_root()?;
    let ticks = common::read_ticks("T-001", 2)?;
    let grid = common::greyfell_grid(&install)?;
    let tables = common::tables(&ticks);
    let mut world = World::new(grid, common::job_table(&install));
    for (slot, f) in &tables[0] {
        world.insert(*slot, f.clone());
    }
    world.tick = 1;
    let mut api = ScriptApi::new(&install, 63).expect("script host");
    api.pump(&mut world);
    for t in 2..=6000 {
        world.step(&mut GridPlanner);
        if t == 2 {
            for (slot, f) in &ticks[1].changed {
                if !tables[0].contains_key(slot) {
                    world.insert(*slot, f.clone());
                }
            }
        }
        api.pump(&mut world);
        api.take_cutscene_events();
        api.take_dialog();
    }
    let mut lines = vec!["bucket\tname\tcount\tfirst tick".to_string()];
    for g in api.coverage().gaps() {
        lines.push(format!(
            "{}\t{}\t{}\t{}",
            g.bucket, g.name, g.count, g.first_tick
        ));
    }
    Some(lines.join("\n"))
}

#[test]
fn camera_splines_are_readable_from_the_paks() {
    let Some(install) = common::install_root() else {
        return;
    };
    let api = ScriptApi::new(&install, 63).expect("script host");
    // The paks hold the file compiled; the adapter runs it and writes the calls back out.
    let text = api
        .camera_spline("script/p63/n0_CameraTheBeginningII.lua")
        .unwrap_or_default();
    println!("{text}");
    let spline = sf_script::motion_spline::parse(&text).expect("a spline program");
    assert_eq!(spline.points().len(), 6);
    assert_eq!(spline.movement_length(), Some(31.0));
    let calls = spline.points()[3].runnable_calls().unwrap();
    assert!(calls
        .iter()
        .any(|(v, a)| *v == "ScriptSplineLookAtNpc" && a == &[2916.0]));
}

#[test]
fn greyfell_script_api_gaps_are_listed() {
    let child = std::thread::Builder::new()
        .stack_size(512 << 20)
        .spawn(gaps)
        .unwrap();
    let Some(report) = child.join().unwrap() else {
        eprintln!("skipped: install, corpus map or trace T-001 not found");
        return;
    };
    println!("{report}");
    // Since SCRIPT-02 the idle run reaches no recorded no-op, unbound or unevaluated call: the
    // report is its header alone.
    assert_eq!(report.lines().count(), 1, "{report}");
}
