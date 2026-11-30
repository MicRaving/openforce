// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared helpers for the trace-diff test: the T-001 reader, the install, corpus and trace paths.
//!
//! The reader is the one in `crates/sf-game/tests/common`, cut down to read only the first ticks
//! of a trace (the T-001 blob is over a gigabyte).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing,
    dead_code
)]

use std::collections::BTreeMap;
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

use sf_assets::DesDocument;
use sf_game::footprint::FootprintCatalog;
use sf_game::{Figure, JobTable, MapGrid, ENGINE_RECORD_SIZE};

pub fn traces_dir() -> PathBuf {
    std::env::var_os("OPENFORCE_TRACES")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rig/traces"))
}

pub fn install_root() -> Option<PathBuf> {
    let path = std::env::var_os("SPELLFORCE_INSTALL")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            PathBuf::from(r"D:\spellforce_reconstruction\game_data\gamefiles_shard")
        });
    path.join("pak").is_dir().then_some(path)
}

pub fn corpus_root() -> Option<PathBuf> {
    let root = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"));
    root.is_dir().then_some(root)
}

pub fn corpus_map(relative: &str) -> Option<PathBuf> {
    let p = corpus_root()?.join(relative);
    p.is_file().then_some(p)
}

/// The job table from the install's paks.
pub fn job_table(install: &Path) -> JobTable {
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
    let bytes = vfs
        .read_virtual("data/jobdata.des")
        .expect("JobData.des in the paks");
    JobTable::from_des(&DesDocument::parse(&bytes).unwrap()).unwrap()
}

/// Greyfell's world grid with object and building footprints (MAP-01-07).
pub fn greyfell_grid(install: &Path) -> Option<MapGrid> {
    let map = corpus_map("map/campaign/000_Greyfell.map")?;
    let cff = install.join("data").join("GameData.cff");
    if !cff.is_file() {
        return None;
    }
    let catalog = FootprintCatalog::from_database(&sf_data::Database::load(&cff).unwrap());
    let doc = sf_map::MapDocument::load(&map).unwrap();
    Some(MapGrid::from_map_with(&doc, Some(&catalog)).unwrap())
}

/// One recorded tick: the figure records that changed since the previous tick.
pub struct TraceTick {
    pub tick: u64,
    pub changed: Vec<(u16, Figure)>,
}

/// The first `max_ticks` ticks of a trace, or `None` when the trace is absent.
pub fn read_ticks(name: &str, max_ticks: u64) -> Option<Vec<TraceTick>> {
    let dir = traces_dir();
    let meta = std::fs::File::open(dir.join(format!("{name}.jsonl"))).ok()?;
    let mut blob = std::fs::File::open(dir.join(format!("{name}.bin"))).ok()?;
    let mut out = Vec::new();
    let mut record = vec![0u8; ENGINE_RECORD_SIZE];
    for line in BufReader::new(meta).lines() {
        let line = line.unwrap();
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        if v["kind"] != "tick" {
            continue;
        }
        let tick = v["tick"].as_u64().unwrap();
        if tick > max_ticks {
            break;
        }
        blob.seek(SeekFrom::Start(v["off"].as_u64().unwrap()))
            .unwrap();
        let mut changed = Vec::new();
        for index in v["changed"].as_array().unwrap() {
            blob.read_exact(&mut record).unwrap();
            let figure = Figure::from_engine_record(&record).unwrap();
            changed.push((index.as_u64().unwrap() as u16, figure));
        }
        out.push(TraceTick { tick, changed });
    }
    Some(out)
}

/// The figure table after each tick: `tables[t]` is the table at tick `t + 1`.
pub fn tables(ticks: &[TraceTick]) -> Vec<BTreeMap<u16, Figure>> {
    let mut known: BTreeMap<u16, Figure> = BTreeMap::new();
    let mut out = Vec::new();
    for t in ticks {
        for (i, f) in &t.changed {
            known.insert(*i, f.clone());
        }
        out.push(known.clone());
    }
    out
}

/// The unit table of the install's GameData (FIG-STAT-T2), for script spawns.
pub fn unit_catalog(install: &Path) -> Option<std::sync::Arc<sf_game::UnitCatalog>> {
    let cff = install.join("data").join("GameData.cff");
    cff.is_file().then(|| {
        std::sync::Arc::new(sf_game::UnitCatalog::from_database(
            &sf_data::Database::load(&cff).unwrap(),
        ))
    })
}

/// The battle rules (races, factions) of the install's GameData (FIG-JOB-T3).
pub fn battle_rules(install: &Path) -> Option<sf_game::BattleRules> {
    let cff = install.join("data").join("GameData.cff");
    cff.is_file()
        .then(|| sf_game::BattleRules::from_database(&sf_data::Database::load(&cff).unwrap()))
}

/// The drop tables and items of the install's GameData (LOOT-01), for corpses with loot.
pub fn loot_catalog(install: &Path) -> Option<sf_game::LootCatalog> {
    let cff = install.join("data").join("GameData.cff");
    cff.is_file()
        .then(|| sf_game::LootCatalog::from_database(&sf_data::Database::load(&cff).unwrap()))
}
