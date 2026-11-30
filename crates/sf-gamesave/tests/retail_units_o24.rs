// SPDX-License-Identifier: GPL-3.0-or-later
//! O2-4: what a retail save's unit records say and what the world makes of them.
//! Reads `target\load2\saves\<name>.sav` (copied from the owner's SAVE folder; never in the repo).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use sf_assets::DesDocument;
use sf_game::footprint::FootprintCatalog;
use sf_game::rts::RtsCatalog;
use sf_game::{JobTable, World};
use sf_gamesave::{load, LoadContext, SaveSession};

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

struct Env {
    corpus: PathBuf,
    jobs: JobTable,
    footprints: Arc<FootprintCatalog>,
    rts: Arc<RtsCatalog>,
}

fn env() -> Option<Env> {
    let install = env_or(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_or(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let cff = install.join("data").join("GameData.cff");
    if !install.join("pak").is_dir() || !cff.is_file() || !corpus.is_dir() {
        return None;
    }
    let mut vfs = sf_io::vfs::Vfs::new();
    let mut paks: Vec<PathBuf> = std::fs::read_dir(install.join("pak"))
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
        .collect();
    sf_io::pak::sort_mount_order(&mut paks);
    for pak in &paks {
        vfs.add_pak("", pak).unwrap();
    }
    let bytes = vfs.read_virtual("data/jobdata.des").expect("JobData.des");
    let jobs = JobTable::from_des(&DesDocument::parse(&bytes).unwrap()).unwrap();
    let db = sf_data::Database::load(&cff).unwrap();
    Some(Env {
        corpus,
        jobs,
        footprints: Arc::new(FootprintCatalog::from_database(&db)),
        rts: Arc::new(RtsCatalog::from_database(&db)),
    })
}

impl Env {
    fn load(&self, bytes: &[u8]) -> (World, SaveSession) {
        let corpus = self.corpus.clone();
        let read_map = move |path: &str| {
            let rel = path.replace('\\', "/");
            std::fs::read(corpus.join(rel)).ok()
        };
        let ctx = LoadContext {
            jobs: self.jobs.clone(),
            footprints: Some(&self.footprints),
            map_bytes: &read_map,
        };
        let (mut world, session) = load(bytes, &ctx).unwrap();
        let rel = session.map_path().replace('\\', "/");
        let doc = sf_map::MapDocument::load(&self.corpus.join(rel)).unwrap();
        world.init_rts(&doc, Some(self.rts.clone()), Some(self.footprints.clone()));
        session.apply_rts(&mut world).unwrap();
        (world, session)
    }
}

#[test]
fn dump_retail_units() {
    let Some(env) = env() else {
        println!("skip: no install");
        return;
    };
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../../target/load2/saves");
    let dir = if dir.exists() {
        dir
    } else {
        PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\load2\saves")
    };
    let name = std::env::var("O24_SAVE").unwrap_or_else(|_| "udo~002_eloni.sav".into());
    let Ok(bytes) = std::fs::read(dir.join(&name)) else {
        println!("skip: {name} absent");
        return;
    };
    let (world, session) = env.load(&bytes);
    // O2-4 item 3: the HUD-relevant state, and whether writing it back reproduces the file.
    for side in 0..2usize {
        let s = world.rts.stocks.get(1);
        println!(
            "stock side {side}: {:?}",
            (0..8u8).map(|g| s.amount(side, g)).collect::<Vec<_>>()
        );
    }
    let mut by_owner: BTreeMap<(u16, u8, bool), u32> = BTreeMap::new();
    for r in world.rts.records.values() {
        *by_owner
            .entry((r.owner, r.kind, r.is_complete()))
            .or_default() += 1;
    }
    println!("buildings (owner, kind, complete): n = {by_owner:?}");
    let mut mon: BTreeMap<u16, u32> = BTreeMap::new();
    for m in world.rts.monuments.values() {
        *mon.entry(m.owner).or_default() += 1;
    }
    println!("monuments by owner: {mon:?}");
    match session.save(&world) {
        Ok(out) => {
            let same = out == bytes;
            println!(
                "write-back: {} bytes vs file {} bytes, identical: {same}",
                out.len(),
                bytes.len()
            );
            if !same {
                let first = out.iter().zip(bytes.iter()).position(|(a, b)| a != b);
                println!("first differing byte: {first:?}");
                // Chunk by chunk: the outer chunks, then every dump's.
                let (a, b) = (
                    sf_save::SaveFile::parse(&bytes).unwrap(),
                    sf_save::SaveFile::parse(&out).unwrap(),
                );
                let diff = |what: &str, x: &[sf_save::SaveChunk], y: &[sf_save::SaveChunk]| {
                    let ym: BTreeMap<u32, &sf_save::SaveChunk> =
                        y.iter().map(|c| (c.id, c)).collect();
                    let xm: BTreeMap<u32, &sf_save::SaveChunk> =
                        x.iter().map(|c| (c.id, c)).collect();
                    for c in x {
                        match ym.get(&c.id) {
                            None => println!(
                                "DIFF {what}: chunk {:#x}/{} only in the file ({} bytes)",
                                c.base_id,
                                c.slot,
                                c.payload.len()
                            ),
                            Some(d) if d.payload != c.payload => {
                                let at = c.payload.iter().zip(&d.payload).position(|(p, q)| p != q);
                                println!(
                                    "DIFF {what}: chunk {:#x}/{} v{} file {} bytes, ours {} bytes, first differing payload byte {at:?}",
                                    c.base_id, c.slot, c.version, c.payload.len(), d.payload.len()
                                );
                                if let Some(at) = at {
                                    let lo = at.saturating_sub(12);
                                    let hi = (at + 12).min(c.payload.len()).min(d.payload.len());
                                    println!(
                                        "  file {:02x?}\n  ours {:02x?}",
                                        &c.payload[lo..hi],
                                        &d.payload[lo..hi]
                                    );
                                }
                            }
                            _ => {}
                        }
                    }
                    for d in y {
                        if !xm.contains_key(&d.id) {
                            println!(
                                "DIFF {what}: chunk {:#x}/{} only in ours ({} bytes)",
                                d.base_id,
                                d.slot,
                                d.payload.len()
                            );
                        }
                    }
                };
                diff("outer", &a.chunks, &b.chunks);
                for name in a.dump_names() {
                    if let (Ok(x), Ok(y)) = (a.dump(&name), b.dump(&name)) {
                        if let (Some(px), Some(py)) = (x.chunk(0x18, 0), y.chunk(0x18, 0)) {
                            let mut at = 2usize;
                            while at + 34 <= px.payload.len() {
                                if px.payload[at..at + 34] != py.payload[at..at + 34] {
                                    let id =
                                        u16::from_le_bytes([px.payload[at], px.payload[at + 1]]);
                                    println!(
                                        "PACKET {id} differs:\n  file {:02x?}\n  ours {:02x?}",
                                        &px.payload[at..at + 34],
                                        &py.payload[at..at + 34]
                                    );
                                    if let Some(rows) = x.chunk(0x12, 0) {
                                        let (_, rr) =
                                            sf_gamesave::depositsave::object_rows(&rows.payload);
                                        for r in rr.iter().filter(|r| r.packet == id) {
                                            println!("  owned by object row id {} kind {} cell {:?} flags {}", r.id, r.kind, r.cell, r.flags);
                                        }
                                    }
                                }
                                at += 34;
                            }
                        }
                        diff(&format!("dump {name}"), &x.chunks, &y.chunks);
                    }
                }
            }
        }
        Err(e) => println!("write-back failed: {e}"),
    }
    let mut hist: BTreeMap<(u16, u8, u8, u16, bool, bool), u32> = BTreeMap::new();
    for (i, f) in world.figures() {
        if f.is_free() {
            continue;
        }
        *hist
            .entry((
                f.owner,
                f.race,
                f.job.task,
                f.unit_id,
                world.is_worker(i),
                f.has_flag(sf_game::figure::figure_flags::DEAD),
            ))
            .or_default() += 1;
    }
    println!("# owner race task unit is_worker dead : n");
    for (k, n) in &hist {
        if k.0 == 1 {
            println!("{k:?} : {n}");
        }
    }
    for p in 1..=2u16 {
        for race in 1..=6u8 {
            let w = world.worker_count(p, race);
            let a = world.army_count(p, sf_game::rts::goods::side_of_race(race));
            if w + a > 0 {
                println!("player {p} race {race}: workers {w} army {a}");
            }
        }
    }
}

/// SAVE-01-T34: a retail save loaded and written back unchanged is the same file (the Eloni
/// save used to differ in two workers' x-data: the load clamped the phase word, 5 and 6, to 1).
#[test]
fn retail_saves_written_back_unchanged_are_identical() {
    let Some(env) = env() else {
        return;
    };
    let dir = PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\load2\saves");
    // `O24_DIR` points at a folder of retail saves to sweep (the owner's SAVE folder); the
    // default is the four copies under `target\load2\saves`.
    let (dir, names): (PathBuf, Vec<String>) = match std::env::var_os("O24_DIR") {
        Some(d) => {
            let d = PathBuf::from(d);
            let mut v: Vec<String> = std::fs::read_dir(&d)
                .unwrap()
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().to_string())
                .filter(|n| n.ends_with(".sav") && n.contains("~0"))
                .collect();
            v.sort();
            (d, v)
        }
        None => (
            dir,
            [
                "udo~002_eloni.sav",
                "udo~001_liannon.sav",
                "MicRaving~003_leafshade.sav",
                "MicRaving~027_sharrowdale.sav",
            ]
            .map(String::from)
            .to_vec(),
        ),
    };
    let mut failures = Vec::new();
    for name in &names {
        let Ok(bytes) = std::fs::read(dir.join(name)) else {
            println!("skip: {name} absent");
            continue;
        };
        let loaded = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let (world, session) = env.load(&bytes);
            session.save(&world).map(|o| o == bytes)
        }));
        match loaded {
            Ok(Ok(true)) => println!("identical: {name}"),
            Ok(Ok(false)) => failures.push(format!("{name}: differs")),
            Ok(Err(e)) => failures.push(format!("{name}: write failed {e}")),
            Err(_) => failures.push(format!("{name}: load panicked")),
        }
    }
    assert!(failures.is_empty(), "not byte-identical: {failures:?}");
}
