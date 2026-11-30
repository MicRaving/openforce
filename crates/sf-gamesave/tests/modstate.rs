// SPDX-License-Identifier: GPL-3.0-or-later
//! The mod event state's section `0xF043` (EVENTS-01 4.6): written into the live map's dump by a
//! save, read back by a load, and absent from a mod-free save, which stays the source's bytes.
//!
//! Needs the install (`SPELLFORCE_INSTALL`), the unpacked corpus (`SPELLFORCE_CORPUS`) and the
//! T-001 save (`OPENFORCE_TRACES`); skips when any is absent.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};

use sf_game::footprint::FootprintCatalog;
use sf_game::JobTable;
use sf_gamesave::modstate::{mod_state_of, with_mod_state, MOD_STATE_CHUNK};
use sf_gamesave::{load, LoadContext};
use sf_save::SaveFile;

const T001: &str = "Grarg~000_Greyfell levelup.sav";

fn env_path(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map_or_else(|| PathBuf::from(default), PathBuf::from)
}

/// The T-001 save and the install's job table and footprints, or `None` when any is absent.
fn fixtures() -> Option<(Vec<u8>, JobTable, FootprintCatalog, PathBuf)> {
    let install = env_path(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_path(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    // The T-001 saves live in the main tree's rig output (the same place `t001.rs` reads).
    let rig = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../target/rig/saves/T-001");
    let rig = if rig.exists() {
        rig
    } else {
        Path::new(r"D:\spellforce_reconstruction\Rust\target\rig\saves\T-001").to_path_buf()
    };
    let save = rig.join(T001);
    let cff = install.join("data").join("GameData.cff");
    if !install.join("pak").is_dir() || !cff.is_file() || !corpus.is_dir() {
        return None;
    }
    let bytes = std::fs::read(&save).ok()?;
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

fn state() -> Vec<u8> {
    // Any bytes: the section is opaque to sf-gamesave.
    (0u8..=200).collect()
}

#[test]
fn a_mod_free_save_has_no_mod_state_section() {
    let Some((bytes, ..)) = fixtures() else {
        return;
    };
    let file = SaveFile::parse(&bytes).unwrap();
    assert!(mod_state_of(&file).unwrap().is_none());
    assert!(file.dump_names().iter().all(|name| {
        file.dump(name)
            .map(|d| d.chunk(MOD_STATE_CHUNK, 0).is_none())
            .unwrap_or(true)
    }));
}

#[test]
fn the_mod_state_round_trips_through_chunk_f043() {
    let Some((bytes, ..)) = fixtures() else {
        return;
    };
    let written = with_mod_state(&bytes, &state()).unwrap();
    assert_ne!(written, bytes, "the section is inserted");
    let file = SaveFile::parse(&written).unwrap();
    assert_eq!(mod_state_of(&file).unwrap(), Some(state()));

    // A second write replaces the section rather than adding one.
    let other: Vec<u8> = vec![7, 7, 7];
    let again = with_mod_state(&written, &other).unwrap();
    let file = SaveFile::parse(&again).unwrap();
    assert_eq!(mod_state_of(&file).unwrap(), Some(other.clone()));
    assert_eq!(
        with_mod_state(&again, &other).unwrap(),
        again,
        "the same state writes the same bytes"
    );

    // The section is the only addition: the live dump gains one chunk, the others are the same.
    let source = SaveFile::parse(&bytes).unwrap();
    let count = |f: &SaveFile| -> usize {
        f.dump_names()
            .iter()
            .map(|n| f.dump(n).map_or(0, |d| d.chunks.len()))
            .sum()
    };
    assert_eq!(count(&file), count(&source) + 1);
}

#[test]
fn a_saved_world_carries_the_mod_state_through_a_load() {
    let Some((bytes, jobs, catalog, corpus)) = fixtures() else {
        return;
    };
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = LoadContext {
        jobs,
        footprints: Some(&catalog),
        map_bytes: &read_map,
    };
    let (world, session) = load(&bytes, &ctx).unwrap();
    let saved = session.save(&world).unwrap();
    let with = with_mod_state(&saved, &state()).unwrap();

    let (_again, session) = load(&with, &ctx).unwrap();
    assert_eq!(mod_state_of(session.source()).unwrap(), Some(state()));
}
