// SPDX-License-Identifier: GPL-3.0-or-later
//! Greyfell's resource deposits against T-001 and its saves (RTS-01-16): the deposits the map
//! creates (counts by kind, ids, amounts) equal the start save's object table and resource data;
//! replaying the trace's takes (a gatherer leaving its work job for its walk home took 10 from
//! the object it worked) and the regrowth rule (1 % of the maximum every 600 engine steps, with
//! the 16-bit fraction) gives every deposit's amount and every fraction the level-up and the main
//! save hold; the trees used up are the ones missing from the saves, and the regrowth counter
//! of each save is `600 - step % 600`.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::collections::BTreeMap;
use std::io::BufRead;
use std::path::{Path, PathBuf};

use common::{corpus_map, install_root, replay_ticks, traces_dir};
use sf_game::rts::objects::{regrows, REGROWTH_PERIOD, TREE_COUNTDOWN_STEP, TREE_PERIOD};
use sf_game::rts::{Deposit, MapObjects, RtsCatalog};

/// The engine's step counter at each trace tick (`clock` bytes 12..16, as RTS-01-05).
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
        out.insert(
            v["tick"].as_u64().unwrap(),
            byte(12) | byte(13) << 8 | byte(14) << 16 | byte(15) << 24,
        );
    }
    out
}

fn word(b: &[u8], at: usize) -> u16 {
    u16::from_le_bytes([b[at], b[at + 1]])
}

/// What a save holds about the deposits.
#[derive(Debug, Default)]
struct SavedObjects {
    step: u64,
    header: [u16; 4],
    /// id -> (type, x, y, attributes).
    rows: BTreeMap<u16, (u16, u16, u16, BTreeMap<u8, u16>)>,
    fractions: BTreeMap<u16, u16>,
    /// The tree list (`0x1B`): `(object, type, x, y, countdown)`.
    tree_list: Vec<(u16, u16, u16, u16, u32)>,
}

fn saved(name: &str) -> Option<SavedObjects> {
    let local = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rig/saves/T-001");
    let dir = if local.is_dir() {
        local
    } else {
        PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\rig\saves\T-001")
    };
    let file = sf_save::SaveFile::load(&dir.join(name)).ok()?;
    let dump_name = file
        .dump_names()
        .into_iter()
        .find(|n| n.to_ascii_lowercase().contains("greyfell"))?;
    let dump = file.dump(&dump_name).ok()?;
    let objects = &dump.chunk(0x12, 0)?.payload;
    let xdata = &dump.chunk(0x18, 0)?.payload;
    let regrowth = &dump.chunk(0x13, 0)?.payload;
    let clock = &dump.chunk(0x09, 0)?.payload;
    let mut packets: BTreeMap<u16, BTreeMap<u8, u16>> = BTreeMap::new();
    let mut at = 2;
    while at + 34 <= xdata.len() {
        let mut values = BTreeMap::new();
        for k in 0..6 {
            let key = xdata[at + 6 + k];
            if key != 0 {
                values.insert(key, word(xdata, at + 12 + 2 * k));
            }
        }
        packets.insert(word(xdata, at), values);
        at += 34;
    }
    let mut out = SavedObjects {
        step: u64::from(word(clock, 6)) | u64::from(word(clock, 8)) << 16,
        header: [
            word(objects, 0),
            word(objects, 2),
            word(objects, 4),
            word(objects, 6),
        ],
        tree_list: dump.chunk(0x1B, 0).map_or(Vec::new(), |c| {
            c.payload
                .as_chunks::<12>()
                .0
                .iter()
                .map(|e| {
                    (
                        word(e, 0),
                        word(e, 2),
                        word(e, 4),
                        word(e, 6),
                        u32::from(word(e, 8)) | u32::from(word(e, 10)) << 16,
                    )
                })
                .collect()
        }),
        ..SavedObjects::default()
    };
    let mut at = 8;
    while at + 21 <= objects.len() {
        let packet = packets
            .get(&word(objects, at + 8))
            .cloned()
            .unwrap_or_default();
        out.rows.insert(
            word(objects, at),
            (
                word(objects, at + 2),
                word(objects, at + 4),
                word(objects, at + 6),
                packet,
            ),
        );
        at += 21;
    }
    for c in regrowth.as_chunks::<4>().0 {
        out.fractions.insert(word(c, 0), word(c, 2));
    }
    Some(out)
}

/// Every deposit of the model equals the save's row: the same object at the same cell, the
/// save's attribute 0x0D, 0x0C (and 7 for a tree), its regrowth fraction; and no deposit is
/// missing on either side.
fn compare(model: &MapObjects, save: &SavedObjects, what: &str) {
    let saved: BTreeMap<&u16, _> = save
        .rows
        .iter()
        .filter(|(_, r)| Deposit::of_type(r.0).is_some())
        .collect();
    let ours: Vec<u16> = model.resources.keys().copied().collect();
    let theirs: Vec<u16> = saved.keys().map(|k| **k).collect::<Vec<u16>>();
    assert_eq!(ours, theirs, "{what}: the deposits' ids");
    let mut wrong = Vec::new();
    for (id, o) in &model.resources {
        let (kind, x, y, attrs) = saved[id];
        assert_eq!(
            (o.kind, o.cell.x, o.cell.y),
            (*kind, *x, *y),
            "{what}: object {id}"
        );
        let expect = (
            attrs.get(&0x0D).copied(),
            attrs.get(&0x0C).copied(),
            save.fractions.get(id).copied(),
        );
        if (Some(o.amount), Some(o.max), o.regrowth) != expect {
            wrong.push(format!(
                "{id} {:#x}: ours {}/{} {:?}, save {expect:?}",
                o.kind, o.amount, o.max, o.regrowth
            ));
        }
        if Deposit::of_type(o.kind) == Some(Deposit::Tree) {
            assert_eq!(
                attrs.get(&7).copied(),
                Some(u16::from(o.size)),
                "{what}: tree {id}"
            );
        }
    }
    assert!(
        wrong.is_empty(),
        "{what}: {} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
    assert_eq!(
        save.header[3],
        REGROWTH_PERIOD - (save.step % u64::from(REGROWTH_PERIOD)) as u16,
        "{what}: the regrowth counter at step {}",
        save.step
    );
}

#[test]
fn greyfell_s_deposits_follow_t001_into_its_saves() {
    let (Some(install), Some(map)) = (install_root(), corpus_map("map/campaign/000_Greyfell.map"))
    else {
        println!("skip: install or corpus absent");
        return;
    };
    let (Some(start), Some(levelup), Some(main)) = (
        saved("Grarg~000_Greyfell start.sav"),
        saved("Grarg~000_Greyfell levelup.sav"),
        saved("Grarg~000_Greyfell.sav"),
    ) else {
        println!("skip: the T-001 saves are absent");
        return;
    };
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let catalog = RtsCatalog::from_database(&db);
    let doc = sf_map::MapDocument::load(&map).unwrap();
    let mut model = MapObjects::from_map(&doc, &catalog.object_amount);

    // What the map creates.
    let census = model.census();
    println!("Greyfell's deposits: {census:?}");
    assert_eq!(census.get(&Deposit::BerryBush), Some(&103));
    assert_eq!(census.get(&Deposit::Stone), Some(&6));
    assert_eq!(census.get(&Deposit::Iron), Some(&11));
    assert_eq!(census.get(&Deposit::Tree), Some(&500));
    let tracked = model.resources.values().filter(|o| regrows(o.kind)).count();
    assert_eq!(tracked, 120, "the regrowth map's 120 entries");
    let by_amount = |d: Deposit| -> BTreeMap<u16, usize> {
        let mut m = BTreeMap::new();
        for o in model.resources.values().filter(|o| o.deposit() == Some(d)) {
            *m.entry(o.max).or_insert(0) += 1;
        }
        m
    };
    println!(
        "amounts: berries {:?} stones {:?} iron {:?}",
        by_amount(Deposit::BerryBush),
        by_amount(Deposit::Stone),
        by_amount(Deposit::Iron)
    );
    assert!(start.tree_list.is_empty());

    // The start save (step 1338): no gatherer yet, two regrowth periods.
    let mut at_start = model.clone();
    for _ in 0..start.step {
        at_start.regrowth_step();
    }
    compare(&at_start, &start, "start save");

    // Replay T-001.
    let steps = engine_steps();
    if steps.is_empty() {
        // Like the saves above: without the trace (OPENFORCE_TRACES unset in a worktree) the
        // replay cannot run.
        println!("skip: the T-001 trace is absent");
        return;
    }
    let mut last_target: BTreeMap<u16, u16> = BTreeMap::new();
    let mut snapshot: Option<MapObjects> = None;
    let mut last_step = 0u64;
    let mut checked = [false; 2];
    let mut takes = 0usize;
    let mut cut: Vec<u16> = Vec::new();
    // The cell, type and engine step of every tree used up.
    let mut cut_at: BTreeMap<(u16, u16), (u16, u64)> = BTreeMap::new();
    replay_ticks("T-001", |view| {
        let step = steps.get(&view.tick).copied().unwrap_or(view.tick);
        if step < last_step {
            // The player loaded the level-up save: its state comes back.
            model = snapshot.clone().expect("the level-up state");
        }
        for (index, f) in view.changed {
            let job = f.job.id.0;
            if matches!(job, 26 | 35 | 113) && f.job.target.kind == 3 {
                last_target.insert(*index, f.job.target.index);
            }
            let Some(before) = view.before.get(index) else {
                continue;
            };
            let was = before.job.id.0;
            if matches!((was, job), (26, 27) | (35, 36) | (113, 45)) {
                let object = last_target
                    .get(index)
                    .copied()
                    .unwrap_or(before.job.target.index);
                let left = model.take(object, 10).expect("a deposit the worker worked");
                takes += 1;
                let tree = model.resources[&object].deposit() == Some(Deposit::Tree);
                if tree && left < 10 {
                    let o = model.remove(object).unwrap();
                    cut.push(object);
                    cut_at.insert((o.cell.x, o.cell.y), (o.kind, step));
                }
            }
        }
        // The object tool box runs after the figures (CORE-01-06 stage 8).
        if step != last_step && step.is_multiple_of(u64::from(REGROWTH_PERIOD)) {
            model.regrowth_countdown = 1;
            model.regrowth_step();
        }
        last_step = step;
        if step == levelup.step && snapshot.is_none() {
            snapshot = Some(model.clone());
            compare(&model, &levelup, "level-up save");
            checked[0] = true;
        }
        if step == main.step && !checked[1] {
            compare(&model, &main, "main save");
            checked[1] = true;
        }
    });
    println!("{takes} takes, trees used up: {cut:?}");
    assert_eq!(checked, [true, true], "both saves' steps were replayed");
    // The tree list: one entry per tree used up, object 0, its type and cell; the countdown
    // was `(d + 40) * 600` for a draw `d` in 0..=100 and lost 60 at every step that is a multiple
    // of 150 since (0x0071D920, 0x006BEA50).
    assert_eq!(main.tree_list.len(), 7, "the main save lists 7 cut trees");
    for &(object, kind, x, y, countdown) in &main.tree_list {
        let (cut_kind, cut_step) = cut_at[&(x, y)];
        assert_eq!(
            (object, kind),
            (0, cut_kind),
            "tree list entry at ({x}, {y})"
        );
        let runs = (cut_step + 1..=main.step)
            .filter(|s| s.is_multiple_of(TREE_PERIOD))
            .count() as u32;
        let first = countdown + runs * TREE_COUNTDOWN_STEP;
        assert_eq!(
            first % 600,
            0,
            "entry at ({x}, {y}): {countdown} after {runs} runs"
        );
        let d = first / 600 - 40;
        assert!(d <= 100, "the draw {d}");
        println!("tree list ({x}, {y}): cut at step {cut_step}, Random(100) = {d}");
    }
}
