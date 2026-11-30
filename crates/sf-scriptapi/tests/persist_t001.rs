// SPDX-License-Identifier: GPL-3.0-or-later
//! After a load: the script effects of the ticks that follow the `levelup` save, against trace
//! T-001 (SCRIPT-01-T2).
//!
//! The save was written at engine tick 8911 of the T-001 session, so the trace continues it: the
//! host restored from the save's chunks (no `nXXXX.lua`) is run over the loaded world for the next
//! ticks, and the script-visible changes of the figure table (dialog flags, vanishes, spawns) are
//! compared with the trace's. The same window is run with the scripts loaded afresh over the same
//! world (what a load did before the chunks were read), as the yardstick.
//!
//! Skips when the install, the corpus map, the saves or the trace are absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    dead_code,
    clippy::type_complexity
)]

mod common;

use std::collections::{BTreeMap, BTreeSet};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::PathBuf;

use sf_game::figure::figure_flags;
use sf_game::spawn::SPAWN_FLAG;
use sf_game::{Figure, GridPlanner, World, ENGINE_RECORD_SIZE};
use sf_gamesave::LoadContext;
use sf_scriptapi::ScriptApi;

const SAVE_TICK: u64 = 8911;
const WINDOW: u64 = 600;

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
enum Change {
    DialogSet(u16),
    DialogCleared(u16),
    Vanished(u16),
    Spawned(u16, u16, (u16, u16)),
}

fn changes(before: &BTreeMap<u16, Figure>, after: &BTreeMap<u16, Figure>) -> BTreeSet<Change> {
    let mut out = BTreeSet::new();
    for (&slot, f) in after {
        match before.get(&slot) {
            Some(b) => {
                let was = b.flags & figure_flags::HAS_DIALOG != 0;
                let is = f.flags & figure_flags::HAS_DIALOG != 0;
                if !was && is {
                    out.insert(Change::DialogSet(slot));
                }
                if was && !is {
                    out.insert(Change::DialogCleared(slot));
                }
                // A spawn into a slot the table already held free.
                if b.is_free() && !f.is_free() && f.flags & SPAWN_FLAG != 0 {
                    out.insert(Change::Spawned(slot, f.unit_id, (f.cell.x, f.cell.y)));
                }
                let dead = |g: &Figure| g.flags & figure_flags::DEAD != 0;
                if !dead(b) && dead(f) && b.npc_id != 0 && f.npc_id == 0 {
                    out.insert(Change::Vanished(slot));
                }
            }
            None => {
                if f.flags & SPAWN_FLAG != 0 {
                    out.insert(Change::Spawned(slot, f.unit_id, (f.cell.x, f.cell.y)));
                }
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

/// The trace's changed records for ticks `SAVE_TICK + 1 ..= SAVE_TICK + WINDOW`.
fn trace_window() -> Option<Vec<(u64, Vec<(u16, Figure)>)>> {
    let dir = common::traces_dir();
    let meta = std::fs::File::open(dir.join("T-001.jsonl")).ok()?;
    let mut blob = std::fs::File::open(dir.join("T-001.bin")).ok()?;
    let mut out = Vec::new();
    let mut record = vec![0u8; ENGINE_RECORD_SIZE];
    for line in BufReader::new(meta).lines() {
        let v: serde_json::Value = serde_json::from_str(&line.ok()?).ok()?;
        if v["kind"] != "tick" {
            continue;
        }
        let tick = v["tick"].as_u64()?;
        if tick <= SAVE_TICK {
            continue;
        }
        if tick > SAVE_TICK + WINDOW {
            break;
        }
        blob.seek(SeekFrom::Start(v["off"].as_u64()?)).ok()?;
        let mut changed = Vec::new();
        for index in v["changed"].as_array()? {
            blob.read_exact(&mut record).ok()?;
            changed.push((index.as_u64()? as u16, Figure::from_engine_record(&record)?));
        }
        out.push((tick, changed));
    }
    Some(out)
}

fn load_world(
    install: &std::path::Path,
    path: &std::path::Path,
) -> (World, sf_gamesave::SaveSession) {
    let bytes = std::fs::read(path).unwrap();
    let corpus = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"));
    let read_map = |name: &str| std::fs::read(corpus.join(name.replace('\\', "/"))).ok();
    let cff = install.join("data").join("GameData.cff");
    let catalog = sf_game::footprint::FootprintCatalog::from_database(
        &sf_data::Database::load(&cff).unwrap(),
    );
    let ctx = LoadContext {
        jobs: common::job_table(install),
        footprints: Some(&catalog),
        map_bytes: &read_map,
    };
    sf_gamesave::load(&bytes, &ctx).unwrap()
}

/// Our script-visible changes per tick, running the world and the host over the window.
fn ours(
    world: &mut World,
    api: &mut ScriptApi,
    ticks: std::ops::RangeInclusive<u64>,
) -> BTreeMap<u64, BTreeSet<Change>> {
    let mut planner = GridPlanner;
    let mut out = BTreeMap::new();
    let mut before = table_of(world);
    for tick in ticks {
        world.step(&mut planner);
        api.pump(world);
        assert_eq!(world.tick, tick);
        let after = table_of(world);
        let c = changes(&before, &after);
        if !c.is_empty() {
            out.insert(tick, c);
        }
        before = after;
    }
    out
}

struct Score {
    matched: usize,
    missing: Vec<(u64, Change)>,
    extra: Vec<(u64, Change)>,
}

fn score(trace: &BTreeMap<u64, BTreeSet<Change>>, ours: &BTreeMap<u64, BTreeSet<Change>>) -> Score {
    let mut s = Score {
        matched: 0,
        missing: Vec::new(),
        extra: Vec::new(),
    };
    let ticks: BTreeSet<u64> = trace.keys().chain(ours.keys()).copied().collect();
    let empty = BTreeSet::new();
    for t in ticks {
        let (a, b) = (
            trace.get(&t).unwrap_or(&empty),
            ours.get(&t).unwrap_or(&empty),
        );
        s.matched += a.intersection(b).count();
        s.missing.extend(a.difference(b).map(|c| (t, c.clone())));
        s.extra.extend(b.difference(a).map(|c| (t, c.clone())));
    }
    s
}

#[test]
fn after_a_load_the_script_effects_follow_the_trace_as_well_as_a_fresh_run() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install absent");
        return;
    };
    let save = PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\rig\saves\T-001")
        .join("Grarg~000_Greyfell levelup.sav");
    let local = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/rig/saves/T-001/Grarg~000_Greyfell levelup.sav");
    let Some(save) = [local, save].into_iter().find(|p| p.is_file()) else {
        eprintln!("skipped: the T-001 saves are absent");
        return;
    };
    let Some(window) = trace_window() else {
        eprintln!("skipped: trace T-001 is absent");
        return;
    };
    if window.is_empty() {
        eprintln!("skipped: the trace does not reach the save");
        return;
    }
    assert_eq!(window.first().map(|w| w.0), Some(SAVE_TICK + 1));

    // The trace's changes over the window, from the loaded world's table.
    let (world0, session) = load_world(&install, &save);
    let mut known = table_of(&world0);
    let mut trace: BTreeMap<u64, BTreeSet<Change>> = BTreeMap::new();
    for (tick, changed) in &window {
        let mut next = known.clone();
        for (slot, f) in changed {
            next.insert(*slot, f.clone());
        }
        let c = changes(&known, &next);
        if !c.is_empty() {
            trace.insert(*tick, c);
        }
        known = next;
    }
    drop(world0);

    let last = SAVE_TICK + WINDOW;
    // Restored from the save's chunks.
    let (mut world_a, _) = load_world(&install, &save);
    let mut restored = ScriptApi::new(&install, 63).unwrap();
    restored
        .import_chunks(&session.script_chunks().unwrap())
        .unwrap();
    let a = ours(&mut world_a, &mut restored, SAVE_TICK + 1..=last);
    // The scripts loaded afresh over the loaded world.
    let (mut world_b, _) = load_world(&install, &save);
    let mut fresh = ScriptApi::new(&install, 63).unwrap();
    fresh.load(&sf_scriptapi::loader::figures_of(&world_b));
    let b = ours(&mut world_b, &mut fresh, SAVE_TICK + 1..=last);

    let (sa, sb) = (score(&trace, &a), score(&trace, &b));
    let total: usize = trace.values().map(BTreeSet::len).sum();
    eprintln!("trace: {total} script-visible changes in {WINDOW} ticks after tick {SAVE_TICK}");
    for (name, s) in [("restored", &sa), ("fresh", &sb)] {
        eprintln!(
            "{name}: matched {} missing {} extra {}",
            s.matched,
            s.missing.len(),
            s.extra.len()
        );
        for (t, c) in s.missing.iter().take(12) {
            eprintln!("   missing tick {t}: {c:?}");
        }
        for (t, c) in s.extra.iter().take(12) {
            eprintln!("   extra   tick {t}: {c:?}");
        }
    }
    eprintln!(
        "restored fired {:?}",
        restored
            .fired()
            .iter()
            .map(|f| (f.tick, f.npc, f.transition.clone()))
            .collect::<Vec<_>>()
    );
    assert!(
        sa.missing.len() + sa.extra.len() <= sb.missing.len() + sb.extra.len(),
        "restoring is no worse than a fresh load"
    );

    // The rig loaded this save in the running session, 12 ticks after it was written (rig
    // tick 8924, engine tick 8923 -> 8912; CORE-01-05), and the commands the scripts issued
    // after the load reached the figure table about 12 ticks late: the engine's own stamps say
    // when the spawn transitions fired (`ntRtsSpawnTimer4_1` 9005, `..1_1` 9015, `..2_1` 9019 in
    // the later `Grarg~000_Greyfell.sav`), the trace shows the figures at 9018, 9028 and 9032
    // (before the load the same spawns show one tick after their stamp). So the restored host
    // must make every spawn of the trace, in the same slot (goblins: the same unit and cell; the
    // animal's unit and cell come from the random stream), 10..=14 ticks before the trace does,
    // and nothing else (SCRIPT-01-T3).
    let spawns = |m: &BTreeMap<u64, BTreeSet<Change>>| -> Vec<(u64, Change)> {
        m.iter()
            .flat_map(|(t, cs)| cs.iter().map(move |c| (*t, c.clone())))
            .filter(|(_, c)| matches!(c, Change::Spawned(..)))
            .collect()
    };
    let (want, got) = (spawns(&trace), spawns(&a));
    let same = |w: &Change, g: &Change| match (w, g) {
        (Change::Spawned(ws, wu, wc), Change::Spawned(gs, gu, gc)) => {
            ws == gs && (*wu == 354 || (wu == gu && wc == gc))
        }
        _ => false,
    };
    let mut unmatched = got.clone();
    for (t, w) in &want {
        let hit = unmatched
            .iter()
            .position(|(g_t, g)| same(w, g) && (t - 14..=t - 10).contains(g_t));
        match hit {
            Some(i) => {
                let (g_t, _) = unmatched.remove(i);
                eprintln!(
                    "   spawn {w:?}: trace {t}, restored {g_t} (lag {})",
                    t - g_t
                );
            }
            None => panic!("trace spawn at {t} {w:?} has no restored spawn 10..=14 ticks before"),
        }
    }
    assert!(
        unmatched.is_empty(),
        "restored spawns the trace has not: {unmatched:?}"
    );
    let other: Vec<_> = sa
        .extra
        .iter()
        .filter(|(_, c)| !matches!(c, Change::Spawned(..)))
        .collect();
    assert!(
        other.is_empty(),
        "restored effects the trace has not: {other:?}"
    );
}
