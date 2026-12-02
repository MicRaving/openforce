// SPDX-License-Identifier: GPL-3.0-or-later
//! RTS-01-138 measured: the save's building record carries a race byte (`0x0A` `+0xB`), the map's
//! chunk-`0x0B` v3 record carries a third byte (`+10`), and the building type's row carries
//! `RaceID`. This compares all three over every retail save on the machine and over the corpus
//! maps, and prints the counts plus the rows where the two candidates disagree.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_game::footprint::FootprintCatalog;
use sf_game::rts::RtsCatalog;
use sf_game::JobTable;
use sf_gamesave::{load, LoadContext};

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
    /// The building type's `RaceID` (chunk 2029), by type id.
    type_race: BTreeMap<u8, u8>,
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
        .ok()?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x.eq_ignore_ascii_case("pak")))
        .collect();
    sf_io::pak::sort_mount_order(&mut paks);
    for pak in &paks {
        vfs.add_pak("", pak).ok()?;
    }
    let bytes = vfs.read_virtual("data/jobdata.des").ok()?;
    let jobs = JobTable::from_des(&sf_assets::DesDocument::parse(&bytes).ok()?).ok()?;
    let db = sf_data::Database::load(&cff).ok()?;
    let rts = RtsCatalog::from_database(&db);
    let type_race = rts.buildings.iter().map(|(id, d)| (*id, d.race)).collect();
    Some(Env {
        corpus,
        jobs,
        footprints: Arc::new(FootprintCatalog::from_database(&db)),
        rts: Arc::new(rts),
        type_race,
    })
}

/// Every `.sav` under the given roots that looks like a real save (a fixed 0x2F chunk).
fn saves_under(roots: &[&Path]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for root in roots {
        if !root.is_dir() {
            continue;
        }
        let mut stack = vec![root.to_path_buf()];
        while let Some(dir) = stack.pop() {
            let Ok(entries) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    stack.push(p);
                } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("sav"))
                    && p.metadata().is_ok_and(|m| m.len() > 100_000)
                {
                    out.push(p);
                }
            }
        }
    }
    out.sort();
    out
}

/// The map's chunk-`0x0B` v3 rows, keyed by `(cell, type)` with their third byte.
fn map_rows(doc: &sf_map::MapDocument) -> Option<BTreeMap<(u16, u16, u8), u8>> {
    let chunks = doc.chunks_with(0x0B);
    let chunk = chunks.iter().find(|c| c.version == 3)?;
    let mut out = BTreeMap::new();
    for r in chunk.payload.as_chunks::<11>().0 {
        let word = |at: usize| Some(u16::from_le_bytes([*r.get(at)?, *r.get(at + 1)?]));
        let (Some(x), Some(y), Some(&kind), Some(&third)) = (word(0), word(2), r.get(8), r.get(10))
        else {
            continue;
        };
        out.insert((x, y, kind), third);
    }
    Some(out)
}

impl Env {
    fn world(&self, bytes: &[u8]) -> Option<(sf_game::World, String)> {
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
        let (mut world, session) = load(bytes, &ctx).ok()?;
        let map_path = session.map_path().to_string();
        let rel = map_path.replace('\\', "/");
        let doc = sf_map::MapDocument::load(&self.corpus.join(rel)).ok()?;
        world.init_rts(&doc, Some(self.rts.clone()), Some(self.footprints.clone()));
        session.apply_rts(&mut world).ok()?;
        Some((world, map_path))
    }
}

/// 1. The save's `0x0A` race byte against the map's third byte and the type row's `RaceID`.
#[test]
fn the_saves_race_byte_is_the_type_rows_race_on_every_retail_record() {
    let Some(env) = env() else {
        println!("skip: install or corpus absent");
        return;
    };
    let roots = [
        Path::new(r"D:\spellforce_reconstruction\Rust\target\rig\saves"),
        Path::new(r"D:\spellforce_reconstruction\Rust\target\rig\game\save"),
        Path::new(r"D:\spellforce_reconstruction\game_data\gamefiles_shard\save"),
    ];
    let mut triples: BTreeMap<(u8, Option<u8>, u8), usize> = BTreeMap::new();
    let mut disagreeing = Vec::new();
    let mut maps = BTreeMap::new();
    for path in saves_under(&roots) {
        let Ok(bytes) = std::fs::read(&path) else {
            continue;
        };
        let Some((world, map_path)) = env.world(&bytes) else {
            continue;
        };
        let rel = map_path.replace('\\', "/");
        let Ok(doc) = sf_map::MapDocument::load(&env.corpus.join(&rel)) else {
            continue;
        };
        let Some(map) = map_rows(&doc) else {
            continue;
        };
        let entry = maps.entry(map_path.clone()).or_insert(0usize);
        for rec in world.rts.records.values() {
            let Some(&map_byte) = map.get(&(rec.cell.x, rec.cell.y, rec.kind)) else {
                continue;
            };
            *entry += 1;
            let row = env.type_race.get(&rec.kind).copied();
            *triples.entry((rec.race, row, map_byte)).or_default() += 1;
            if map_byte != rec.race && Some(rec.race) == row && disagreeing.len() < 25 {
                disagreeing.push((
                    path.file_name().map(|n| n.to_string_lossy().into_owned()),
                    rec.cell.x,
                    rec.cell.y,
                    rec.kind,
                    rec.race,
                    row,
                    map_byte,
                ));
            }
        }
    }
    let total: usize = triples.values().sum();
    let row_matches: usize = triples
        .iter()
        .filter(|((save, row, _), _)| Some(*save) == *row)
        .map(|(_, n)| *n)
        .sum();
    let map_matches: usize = triples
        .iter()
        .filter(|((save, _, map), _)| save == map)
        .map(|(_, n)| *n)
        .sum();
    println!("v3 maps with matched records: {}", maps.len());
    for (m, n) in &maps {
        println!("  {m}: {n} record(s) matched to a map row");
    }
    println!(
        "records: {total}, save==row: {row_matches}, save==map: {map_matches}\n\
         (save race, row race, map third): {triples:?}"
    );
    println!("rows where the map's third byte differs from the save's race but the row matches:");
    for d in &disagreeing {
        println!("  (file, x, y, kind, save_race, row_race, map_third) = {d:?}");
    }
    assert!(total > 0, "no retail v3 record was matched to a map row");
    assert_eq!(
        row_matches, total,
        "the retail saves' race byte is not the type row's race for some record"
    );
}
