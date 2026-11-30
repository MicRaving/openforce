// SPDX-License-Identifier: GPL-3.0-or-later
//! The per-player statistics counters through a save (chunk `0x05` v3, UI-01-91c): the counters
//! a world holds are written into the source save's chunk and read back by a load.
//!
//! Needs the install (`SPELLFORCE_INSTALL`), the unpacked corpus (`SPELLFORCE_CORPUS`) and the
//! T-001 save (`OPENFORCE_TRACES`); skips when any is absent.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use sf_game::footprint::FootprintCatalog;
use sf_game::player_stats::PlayerStats;
use sf_game::JobTable;
use sf_gamesave::{load, LoadContext};

const T001: &str = "Grarg~000_Greyfell levelup.sav";

fn env_path(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from(default), PathBuf::from)
}

fn fixtures() -> Option<(Vec<u8>, JobTable, FootprintCatalog, PathBuf)> {
    let install = env_path(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_path(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let rig = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rig/saves/T-001");
    let rig = if rig.exists() {
        rig
    } else {
        Path::new(r"D:\spellforce_reconstruction\Rust\target\rig\saves\T-001").to_path_buf()
    };
    let cff = install.join("data").join("GameData.cff");
    if !install.join("pak").is_dir() || !cff.is_file() || !corpus.is_dir() {
        return None;
    }
    let bytes = std::fs::read(rig.join(T001)).ok()?;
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
    let des = vfs.read_virtual("data/jobdata.des").ok()?;
    let jobs = JobTable::from_des(&sf_assets::DesDocument::parse(&des).ok()?).ok()?;
    let catalog = FootprintCatalog::from_database(&sf_data::Database::load(&cff).ok()?);
    Some((bytes, jobs, catalog, corpus))
}

#[test]
fn the_counters_survive_a_save_and_a_load() {
    let Some((bytes, jobs, catalog, corpus)) = fixtures() else {
        println!("skip: no install, corpus or T-001 save");
        return;
    };
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = LoadContext {
        jobs,
        footprints: Some(&catalog),
        map_bytes: &read_map,
    };
    let (mut world, session) = load(&bytes, &ctx).unwrap();
    // An unchanged world writes the source file itself.
    assert_eq!(session.save(&world).unwrap(), bytes);

    let mine = PlayerStats {
        resources: [120, 80, 0, 0, 0, 0, 340],
        created_units: 14,
        lost_units: 3,
        defeated_credit: 7 * 65_536 + 21_845,
        buildings_produced: 9,
        buildings_lost: 1,
        buildings_destroyed: 2,
        largest_army: 23,
        // The human's lobby team is the placement's write (100), not a counter: a load runs the
        // placement again (SAVE-01-T27), so a world that saved another value gets 100 back.
        lobby_team: 100,
        lobby_slot: 0,
    };
    world.player_stats.set(1, mine.clone());
    world.player_stats.set(
        2,
        PlayerStats {
            created_units: 40,
            // An AI seat is no avatar: its saved lobby words are the file's own and come back
            // unchanged.
            lobby_team: 7,
            ..PlayerStats::default()
        },
    );
    let saved = session.save(&world).unwrap();
    assert_ne!(saved, bytes, "the counters are written");

    let (again, session2) = load(&saved, &ctx).unwrap();
    assert_eq!(again.player_stats.get(1), Some(&mine));
    assert_eq!(again.player_stats.get(2).map(|s| s.created_units), Some(40));
    assert_eq!(again.player_stats.get(2).map(|s| s.lobby_team), Some(7));
    assert_eq!(again.player_stats.iter().count(), 2);
    // Written again unchanged, the same bytes.
    assert_eq!(session2.save(&again).unwrap(), saved);
}

/// SAVE-01-T27: the avatar placement runs on a load too (`0x006BA730` -> `0x0074CE10`), so a
/// statistics chunk that holds no record - the engine never writes one, but a save without the
/// chunk or with an empty table can occur - loads with the human's start record: lobby team 100,
/// slot 0, every counter 0. A world loaded that way saves the record its own save would hold.
#[test]
fn an_empty_statistics_chunk_stays_empty_until_a_start_writes_the_record() {
    let Some((bytes, jobs, catalog, corpus)) = fixtures() else {
        println!("skip: no install, corpus or T-001 save");
        return;
    };
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = LoadContext {
        jobs,
        footprints: Some(&catalog),
        map_bytes: &read_map,
    };
    // The levelup save with its dump's 0x05 replaced by the engine's empty table.
    let file = sf_save::SaveFile::parse(&bytes).unwrap();
    let empty = file
        .write_dump_chunk("000_Greyfell.sav", 5, 3, &0u16.to_le_bytes())
        .unwrap();
    assert_ne!(empty, bytes, "the chunk is rewritten");

    let (world, session) = load(&empty, &ctx).unwrap();
    assert!(
        world.player_stats.iter().next().is_none(),
        "an empty table loads empty; the placement runs at a game start, not at the load"
    );

    // The start's placement (0x006BA730 -> 0x0074CE10, SAVE-01-T27): every start path calls it.
    let mut started = world;
    started.start_player_stats(sf_game::avatar::HERO_OWNER);
    let human = started
        .player_stats
        .get(1)
        .cloned()
        .expect("the start creates the human's record");
    assert_eq!((human.lobby_team, human.lobby_slot), (100, 0));
    assert_eq!(human.created_units, 0);
    assert_eq!(human.resources, [0; 7]);
    assert_eq!(human.largest_army, 0);
    assert_eq!(
        started.player_stats.iter().count(),
        1,
        "only the human's record: the file held none"
    );

    // The record is a record of the world now: a save writes it and a load reads it back.
    let saved = session.save(&started).unwrap();
    assert_ne!(saved, empty, "the start record is written");
    let (again, _) = load(&saved, &ctx).unwrap();
    assert_eq!(again.player_stats.get(1), Some(&human));
    assert_eq!(again.player_stats.iter().count(), 1);
}

/// SAVE-01-T27: the player's statistics record our start creates is the retail start save's (the
/// human's lobby team 100, the slot 0, every counter 0), a load keeps it (it used to be dropped as
/// "the start record"), and the unchanged world writes the file's own bytes.
#[test]
fn the_start_record_of_a_retail_save_is_kept_and_resealed() {
    let Some((_bytes, jobs, catalog, corpus)) = fixtures() else {
        println!("skip: no install, corpus or T-001 save");
        return;
    };
    let rig = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rig/saves/T-001");
    let rig = if rig.exists() {
        rig
    } else {
        Path::new(r"D:\spellforce_reconstruction\Rust\target\rig\saves\T-001").to_path_buf()
    };
    let Ok(bytes) = std::fs::read(rig.join("Grarg~000_Greyfell start.sav")) else {
        println!("skip: no T-001 start save");
        return;
    };
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = LoadContext {
        jobs,
        footprints: Some(&catalog),
        map_bytes: &read_map,
    };
    let (world, session) = load(&bytes, &ctx).unwrap();
    let human = world
        .player_stats
        .get(1)
        .expect("the start save's record is kept");
    assert_eq!(human.lobby_team, 100, "the human's global player id");
    assert_eq!(human.lobby_slot, 0);
    assert_eq!(human.created_units, 0);
    assert_eq!(human.resources, [0; 7]);
    assert_eq!(
        session.save(&world).unwrap(),
        bytes,
        "the kept record is the file's own words"
    );
    // Our own start writes the same record; the writer writes it (no forcing, SAVE-01-T27).
    let mut started = load(&bytes, &ctx).unwrap().0;
    started.player_stats.clear();
    started.start_player_stats(1);
    assert_eq!(started.player_stats.get(1), world.player_stats.get(1));
}
