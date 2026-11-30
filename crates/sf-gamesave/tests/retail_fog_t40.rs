// SPDX-License-Identifier: GPL-3.0-or-later
//! REVISIT-009 / SAVE-01-T40: a retail save's explored map from the engine's fog chunk `0xFA2`.
//! Reads `target\load2\saves\<name>.sav` (copies of the owner's saves; never in the repo).

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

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

fn saves_dir() -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../../../../target/load2/saves");
    if dir.exists() {
        dir
    } else {
        PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\load2\saves")
    }
}

/// What the fog says of one save: the explored cells, the lit cells, the player's figures on explored ground.
fn fog_of(env: &Env, name: &str) -> Option<(usize, usize, usize, usize)> {
    let bytes = std::fs::read(saves_dir().join(name)).ok()?;
    let (world, session) = env.load(&bytes);
    let side = world.grid.size();
    let cells: Vec<(u16, u16)> = world
        .figures()
        .filter(|(_, f)| f.owner == 1 && !f.is_free())
        .map(|(_, f)| (f.cell.x, f.cell.y))
        .collect();
    println!(
        "{name}: side {side}, own cells {:?}",
        &cells[..cells.len().min(8)]
    );
    let fog = session.engine_fog(side, &cells)?;
    let stand = cells
        .iter()
        .filter(|c| **c != (0, 0))
        .filter(|c| fog.is_explored(c.0, c.1))
        .count();
    let lit = (0..side)
        .flat_map(|y| (0..side).map(move |x| (x, y)))
        .filter(|&(x, y)| fog.light(x, y) != 0)
        .count();
    Some((fog.explored_count(), lit, stand, cells.len()))
}

#[test]
fn a_retail_saves_fog_chunk_gives_the_explored_map_when_its_planes_are_live() {
    let Some(env) = env() else {
        println!("skip: no install");
        return;
    };
    // Fog switched on: the planes are live, the explored ground is more than the sight of the moment.
    for name in [
        "udo~001_liannon.sav",
        "udo~002_eloni.sav",
        "MicRaving~005_wildland_pass.sav",
        "MicRaving~004_the_shiel_1.sav",
        "MicRaving~007_northern_windwalls.sav",
        "MicRaving~013_whisper 1.sav",
        "MicRaving~012_howling_mounds 1.sav",
        "MicRaving~019_the_rift.sav",
    ] {
        let Some((explored, lit, stand, total)) = fog_of(&env, name) else {
            if saves_dir().join(name).is_file() {
                panic!("{name}: no explored map from the engine's fog chunk");
            }
            continue;
        };
        println!("{name}: explored {explored}, lit {lit}, figures on explored {stand} of {total}");
        assert!(explored > 0 && stand * 10 >= total.saturating_sub(1) * 9);
    }
    // Fog switched off: the planes are stale; nothing is taken from them.
    for name in [
        "MicRaving~003_leafshade.sav",
        "MicRaving~014_the_godwall.sav",
        "MicRaving~027_sharrowdale.sav",
    ] {
        if saves_dir().join(name).is_file() {
            assert!(
                fog_of(&env, name).is_none(),
                "{name}: stale planes are refused"
            );
        }
    }
}
