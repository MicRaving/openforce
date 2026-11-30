// SPDX-License-Identifier: GPL-3.0-or-later
//! Shared helpers for the trace-diff tests: the T-001 reader, the install and corpus paths.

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

/// The rig tick at which the player loaded a save in T-001: state is replaced, not stepped.
pub const LOAD_TICK: u64 = 8924;

pub fn traces_dir() -> PathBuf {
    std::env::var_os("OPENFORCE_TRACES")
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

pub fn corpus_map(relative: &str) -> Option<PathBuf> {
    let root = std::env::var_os("SPELLFORCE_CORPUS")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\unpacked"));
    let p = root.join(relative);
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

/// One recorded tick: the figures as they were before it, and the records that changed.
pub struct TickView<'a> {
    pub tick: u64,
    pub before: &'a BTreeMap<u16, Figure>,
    pub changed: &'a [(u16, Figure)],
    /// The length of each figure's stored quad route (the vector at record +0x1AF), before and after.
    pub before_routes: &'a BTreeMap<u16, u32>,
    pub changed_routes: &'a [(u16, u32)],
}

/// Walk a trace tick by tick. Returns false when the trace is absent.
pub fn replay_ticks(name: &str, mut visit: impl FnMut(&TickView)) -> bool {
    let dir = traces_dir();
    let (Ok(meta), Ok(mut blob)) = (
        std::fs::File::open(dir.join(format!("{name}.jsonl"))),
        std::fs::File::open(dir.join(format!("{name}.bin"))),
    ) else {
        return false;
    };
    let mut known: BTreeMap<u16, Figure> = BTreeMap::new();
    let mut record = vec![0u8; ENGINE_RECORD_SIZE];
    let mut changed: Vec<(u16, Figure)> = Vec::new();
    let mut known_routes: BTreeMap<u16, u32> = BTreeMap::new();
    let mut changed_routes: Vec<(u16, u32)> = Vec::new();
    for line in BufReader::new(meta).lines() {
        let line = line.unwrap();
        let v: serde_json::Value = serde_json::from_str(&line).unwrap();
        if v["kind"] != "tick" {
            continue;
        }
        changed.clear();
        changed_routes.clear();
        blob.seek(SeekFrom::Start(v["off"].as_u64().unwrap()))
            .unwrap();
        for index in v["changed"].as_array().unwrap() {
            blob.read_exact(&mut record).unwrap();
            let figure = Figure::from_engine_record(&record).unwrap();
            let begin = u32::from_le_bytes(record[0x1AF..0x1B3].try_into().unwrap());
            let end = u32::from_le_bytes(record[0x1B3..0x1B7].try_into().unwrap());
            changed_routes.push((index.as_u64().unwrap() as u16, end.wrapping_sub(begin) / 4));
            changed.push((index.as_u64().unwrap() as u16, figure));
        }
        visit(&TickView {
            tick: v["tick"].as_u64().unwrap(),
            before: &known,
            changed: &changed,
            before_routes: &known_routes,
            changed_routes: &changed_routes,
        });
        for (index, len) in changed_routes.drain(..) {
            known_routes.insert(index, len);
        }
        for (index, figure) in changed.drain(..) {
            known.insert(index, figure);
        }
    }
    true
}

/// Visit every changed record with the record it replaces.
pub fn replay(name: &str, mut visit: impl FnMut(u64, u16, &Figure, &Figure)) -> bool {
    replay_ticks(name, |view| {
        for (index, current) in view.changed {
            if let Some(previous) = view.before.get(index) {
                visit(view.tick, *index, previous, current);
            }
        }
    })
}

/// Greyfell's world grid with object and building footprints (MAP-01-07), as the engine builds it.
pub fn greyfell_grid() -> Option<MapGrid> {
    let map = corpus_map("map/campaign/000_Greyfell.map")?;
    let cff = install_root()?.join("data").join("GameData.cff");
    if !cff.is_file() {
        return None;
    }
    let catalog = FootprintCatalog::from_database(&sf_data::Database::load(&cff).unwrap());
    let doc = sf_map::MapDocument::load(&map).unwrap();
    Some(MapGrid::from_map_with(&doc, Some(&catalog)).unwrap())
}

/// The T-001 save made at the Greyfell start (this checkout's copy, else the main checkout's).
fn start_save() -> Option<sf_save::SaveFile> {
    let local = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../target/rig/saves/T-001/Grarg~000_Greyfell start.sav");
    let path = if local.is_file() {
        local
    } else {
        PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\rig\saves\T-001")
            .join("Grarg~000_Greyfell start.sav")
    };
    sf_save::SaveFile::load(&path).ok()
}

/// The cell array (`0x1A/s0`) of the T-001 start save.
pub fn start_save_lane() -> Option<sf_save::gd::GdMainLane> {
    start_save()?
        .gd_main_lanes()
        .into_iter()
        .find(|l| l.side() == 512)
}

/// The engine's node table (save chunk 0x34) from the T-001 start save, for the lane of `side`.
pub fn start_save_quads(side: u16) -> Option<sf_save::GdOffsetsLane> {
    let save = start_save()?;
    let view = save.gd_map_views().into_iter().find(|v| {
        v.lane
            .as_ref()
            .is_some_and(|l| l.side() == usize::from(side))
    })?;
    save.gd_offsets_lane(view.chunk_id)
}
