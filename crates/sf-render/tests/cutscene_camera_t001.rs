// SPDX-License-Identifier: GPL-3.0-or-later
//! The Greyfell opening's camera flights, played by `CutsceneCamera`, against the camera T-001
//! recorded every tick (CUTSCENE-01-T2): the eye position and the forward direction.
//!
//! The programs are the eight `CameraTheBeginning*` strings of `n0_CutsceneTheBeginning.lua`,
//! started on the ticks the sim delivers them (`sf-scriptapi` test `cutscene_t001`); the spline
//! files come from the corpus, the look-at figures from the trace's own records (cell * 1.4, the
//! terrain height under the cell). Skips without the corpus or the trace.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::PathBuf;

use sf_render::cutscene_camera::CutsceneCamera;
use sf_render::std_camera::HeightGrid;

const STRIDE: usize = 0x2B3;

/// (tick the sim delivers the program, spline file, window seconds), in order; the flight ends
/// where the next begins, the last one at 1292 (the cutscene's end).
const FLIGHTS: [(u64, &str, u32); 8] = [
    (52, "I", 34),
    (324, "III", 31),
    (604, "V", 10),
    (644, "II", 31),
    (868, "IV", 46),
    (930, "VII", 20),
    (1098, "VIII", 20),
    (1202, "VI", 20),
];
const END: u64 = 1292;

struct Sample {
    eye: [f64; 3],
    forward: [f64; 3],
    scripted: bool,
}

fn dir(var: &str, fallback: &str) -> PathBuf {
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(fallback))
}

/// Per tick: the camera sample (when it changed) and the cells of the figures by npc id.
type Trace = (
    BTreeMap<u64, Sample>,
    BTreeMap<u64, BTreeMap<u32, (u16, u16)>>,
);

fn read_trace() -> Option<Trace> {
    let traces = dir(
        "OPENFORCE_TRACES",
        r"D:\spellforce_reconstruction\Rust\target\rig\traces",
    );
    let meta = std::fs::File::open(traces.join("T-001.jsonl")).ok()?;
    let mut blob = std::fs::File::open(traces.join("T-001.bin")).ok()?;
    let mut cam_ptr = 0u32;
    let mut cams = BTreeMap::new();
    let mut cells = BTreeMap::new();
    let mut known: BTreeMap<u16, (u32, u16, u16)> = BTreeMap::new();
    for line in BufReader::new(meta).lines() {
        let v: serde_json::Value = serde_json::from_str(&line.unwrap()).unwrap();
        if v["kind"] == "camera" {
            let p = v["ptr"].as_str().unwrap().trim_start_matches("0x");
            cam_ptr = u32::from_str_radix(p, 16).unwrap();
            continue;
        }
        if v["kind"] != "tick" {
            continue;
        }
        let tick = v["tick"].as_u64().unwrap();
        if tick > END + 2 {
            break;
        }
        let changed = v["changed"].as_array().unwrap();
        let cam = v["cam"].as_u64().unwrap_or(0) as usize;
        blob.seek(SeekFrom::Start(v["off"].as_u64().unwrap()))
            .unwrap();
        let mut data = vec![0u8; changed.len() * STRIDE + cam];
        blob.read_exact(&mut data).unwrap();
        for (n, i) in changed.iter().enumerate() {
            let r = &data[n * STRIDE..(n + 1) * STRIDE];
            let u16_at = |o: usize| u16::from_le_bytes([r[o], r[o + 1]]);
            let npc = u32::from_le_bytes([r[34], r[35], r[36], r[37]]);
            known.insert(i.as_u64().unwrap() as u16, (npc, u16_at(0), u16_at(2)));
        }
        let mut by_npc = BTreeMap::new();
        for (slot, (npc, x, y)) in &known {
            if *slot == 167 {
                by_npc.insert(0, (*x, *y));
            } else if *npc != 0 {
                by_npc.insert(*npc, (*x, *y));
            }
        }
        cells.insert(tick, by_npc);
        if cam > 0 {
            let c = &data[changed.len() * STRIDE..];
            let f = |o: usize| f64::from(f32::from_le_bytes([c[o], c[o + 1], c[o + 2], c[o + 3]]));
            let mode = u32::from_le_bytes([c[0x7D4], c[0x7D5], c[0x7D6], c[0x7D7]]);
            cams.insert(
                tick,
                Sample {
                    eye: [f(0x1030), f(0x1034), f(0x1038)],
                    forward: [f(0x103C + 12), f(0x103C + 16), f(0x103C + 20)],
                    scripted: mode.wrapping_sub(cam_ptr) == 0x910,
                },
            );
        }
    }
    Some((cams, cells))
}

fn program(file: &str, window: u32) -> String {
    format!(
        "Camera:ScriptReset()\nCamera:ScriptAddSpline(0,{window},1,\"script\\\\p63\\\\n0_CameraTheBeginning{file}.lua\")\nCamera:ScriptStart()"
    )
}

#[test]
fn the_opening_flights_follow_the_traced_camera() {
    let corpus = dir(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let map = corpus.join("map/campaign/000_Greyfell.map");
    let Some((cams, cells)) = read_trace() else {
        eprintln!("skipped: trace T-001 not found");
        return;
    };
    let Ok(doc) = sf_map::MapDocument::load(&map) else {
        eprintln!("skipped: corpus map not found");
        return;
    };
    let side = doc.map_size().unwrap();
    let grid = HeightGrid::new(side, doc.height_field().unwrap());
    let read = |path: &str| std::fs::read_to_string(corpus.join(path.to_ascii_lowercase())).ok();

    let mut report = Vec::new();
    let mut worst_eye = 0.0f64;
    let mut worst_angle = 0.0f64;
    let mut sum_eye = 0.0f64;
    let mut sum_angle = 0.0f64;
    let mut n = 0u32;
    for (k, &(start, file, window)) in FLIGHTS.iter().enumerate() {
        let end = FLIGHTS.get(k + 1).map_or(END, |f| f.0);
        let mut cam = CutsceneCamera::new();
        cam.run_program(&program(file, window), &read);
        assert!(cam.notes.is_empty(), "{:?}", cam.notes);
        let (mut fe, mut fa) = (0.0f64, 0.0f64);
        for tick in start..end {
            let Some(want) = cams.get(&tick) else {
                continue;
            };
            assert!(want.scripted, "tick {tick} not in the scripted mode");
            let by_npc = cells.get(&tick).cloned().unwrap_or_default();
            let anchors = |id: i32| -> Option<[f64; 3]> {
                let (x, y) = *by_npc.get(&(id.max(0) as u32))?;
                let (wx, wy) = (f32::from(x) * 1.4, f32::from(y) * 1.4);
                Some([
                    f64::from(wx),
                    f64::from(wy),
                    f64::from(grid.world_height(wx, wy)),
                ])
            };
            // The program starts at the beginning of its tick; the trace samples at its end.
            cam.advance_to((tick - start) as f64 * 0.1 + 0.1, &anchors);
            let Some((eye, fwd)) = cam.view() else {
                continue;
            };
            let e = [f64::from(eye.x), f64::from(eye.y), f64::from(eye.z)];
            let d = ((e[0] - want.eye[0]).powi(2)
                + (e[1] - want.eye[1]).powi(2)
                + (e[2] - want.eye[2]).powi(2))
            .sqrt();
            let dot = f64::from(fwd.x) * want.forward[0]
                + f64::from(fwd.y) * want.forward[1]
                + f64::from(fwd.z) * want.forward[2];
            let a = dot.clamp(-1.0, 1.0).acos().to_degrees();
            fe = fe.max(d);
            fa = fa.max(a);
            sum_eye += d;
            sum_angle += a;
            n += 1;
        }
        report.push(format!(
            "flight {file:<4} ticks {start}..{end}: max eye error {fe:.3} units, max look error {fa:.2} deg"
        ));
        worst_eye = worst_eye.max(fe);
        worst_angle = worst_angle.max(fa);
    }
    report.push(format!(
        "all {n} ticks: mean eye error {:.3} units (max {worst_eye:.3}), mean look error {:.2} deg (max {worst_angle:.2})",
        sum_eye / f64::from(n.max(1)),
        sum_angle / f64::from(n.max(1)),
    ));
    let text = report.join("\n");
    println!("{text}");
    assert!(n > 1000, "{text}");
    assert!(worst_eye < 0.5, "{text}");
}

/// [trace T-001] The one dialog of the trace (the Captain, ticks 3572..3844) holds the eye at
/// (90.618, 216.716, 32.096) looking (0.6519, -0.7565, -0.0526): the hero at (66,154) listens,
/// the Captain at (68,151) talks.
#[test]
fn the_dialog_shot_matches_the_traced_one() {
    let corpus = dir(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let Ok(doc) = sf_map::MapDocument::load(&corpus.join("map/campaign/000_Greyfell.map")) else {
        eprintln!("skipped: corpus map not found");
        return;
    };
    let grid = HeightGrid::new(doc.map_size().unwrap(), doc.height_field().unwrap());
    let ground = |x: u16, y: u16| {
        let (wx, wy) = (f32::from(x) * 1.4, f32::from(y) * 1.4);
        [
            f64::from(wx),
            f64::from(wy),
            f64::from(grid.world_height(wx, wy)),
        ]
    };
    let (hero, captain) = (ground(66, 154), ground(68, 151));
    println!("ground hero {hero:?} captain {captain:?}");
    let (eye, fwd) = sf_render::cutscene_camera::dialog_view(hero, captain).unwrap();
    let want_eye = [90.618f32, 216.716, 32.096];
    let want_fwd = [0.6519f32, -0.7565, -0.0526];
    let d = ((eye.x - want_eye[0]).powi(2)
        + (eye.y - want_eye[1]).powi(2)
        + (eye.z - want_eye[2]).powi(2))
    .sqrt();
    let dot = fwd.x * want_fwd[0] + fwd.y * want_fwd[1] + fwd.z * want_fwd[2];
    let angle = dot.clamp(-1.0, 1.0).acos().to_degrees();
    println!("dialog shot: eye {eye:?} error {d:.3}, look error {angle:.2} deg");
    assert!(d < 0.05 && angle < 0.5, "eye {eye:?} {d}, look {angle}");
}
