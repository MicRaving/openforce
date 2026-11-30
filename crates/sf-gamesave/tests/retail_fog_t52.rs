// SPDX-License-Identifier: GPL-3.0-or-later
//! REVISIT-009 / SAVE-01-T52: the survey of the retail Liannon and Leafshade saves the nine-in-ten
//! rule refuses (or accepts). Reads copies under `target\save8-final\saves\` (never in the repo)
//! and prints what the rule weighs; it asserts only what SAVE-01-T52 records.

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
use sf_game::JobTable;
use sf_gamesave::{load, LoadContext};

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

#[test]
fn the_retail_liannon_and_leafshade_saves_fog_survey() {
    let install = env_or(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_or(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let saves = PathBuf::from(r"D:\spellforce_reconstruction\Rust\target\save8-final\saves");
    let cff = install.join("data").join("GameData.cff");
    if !install.join("pak").is_dir() || !cff.is_file() || !corpus.is_dir() || !saves.is_dir() {
        println!("skip: no install or no copied saves");
        return;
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
    let footprints = Arc::new(FootprintCatalog::from_database(&db));
    let _rts = Arc::new(RtsCatalog::from_database(&db));
    for entry in std::fs::read_dir(&saves).unwrap().flatten() {
        let path = entry.path();
        let name = path.file_name().unwrap().to_string_lossy().to_string();
        let bytes = std::fs::read(&path).unwrap();
        let c = corpus.clone();
        let read_map = move |p: &str| std::fs::read(c.join(p.replace('\\', "/"))).ok();
        let ctx = LoadContext {
            jobs: jobs.clone(),
            footprints: Some(&footprints),
            map_bytes: &read_map,
        };
        let Ok((world, session)) = load(&bytes, &ctx) else {
            println!("{name}: does not load");
            continue;
        };
        let side = world.grid.size();
        let cells: Vec<(u16, u16)> = world
            .figures()
            .filter(|(_, f)| f.owner == 1 && !f.is_free())
            .map(|(_, f)| (f.cell.x, f.cell.y))
            .collect();
        let report = session.engine_fog_report(side, &cells);
        let accepted = session.engine_fog(side, &cells).is_some();
        println!(
            "{name}: map {}, side {side}, report {report:?}, accepted {accepted}",
            session.map_path()
        );
        // SAVE-01-T52: the two Liannon saves give an explored map; Leafshade's planes are the
        // fog-off signature (every cell but the border's 3063 dark ones), so it gives none.
        if name == "MicRaving~001_liannon.sav" || name == "udo~001_liannon 2.sav" {
            assert!(accepted, "{name}: a live fog chunk is accepted");
        }
        if name == "MicRaving~003_leafshade.sav" {
            let (explored, _, total, on, own) = report.unwrap();
            assert_eq!(total - explored, 3063, "the fog-off border pattern");
            assert_eq!(on, own, "the nine-in-ten rule is not what refuses it");
            assert!(!accepted);
        }
    }
}
