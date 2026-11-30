// SPDX-License-Identifier: GPL-3.0-or-later
//! A save of Liannon (the second campaign map): built from the map, loaded back to it, and its
//! player database carries the bind point list (`0x815`) and the map's platform number
//! (CAMPAIGN-01-03, -13).
//!
//! Needs the install (`SPELLFORCE_INSTALL`) and the unpacked corpus (`SPELLFORCE_CORPUS`); skips
//! when either is absent. Writes only into a temporary directory.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};

use sf_assets::DesDocument;
use sf_game::footprint::FootprintCatalog;
use sf_game::units::UnitCatalog;
use sf_game::{BindPoint, Cell, JobTable, MapGrid, World};
use sf_gamesave::fresh::{build_save, retail_map_path, FreshInputs, FreshSpec, Overrides};
use sf_gamesave::LoadContext;
use sf_map::MapDocument;

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

struct Env {
    corpus: PathBuf,
    jobs: JobTable,
    database: sf_data::Database,
    footprints: FootprintCatalog,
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
    let database = sf_data::Database::load(&cff).unwrap();
    let footprints = FootprintCatalog::from_database(&database);
    Some(Env {
        corpus,
        jobs,
        database,
        footprints,
    })
}

fn liannon(env: &Env) -> Option<(MapDocument, PathBuf)> {
    let map = env.corpus.join("map/campaign/001_liannon.map");
    let doc = MapDocument::load(&map).ok()?;
    Some((doc, map))
}

/// The world a player arrives in: Liannon built from its map, platform 1, the avatar at table
/// 2053's arrival cell (114, 23) and the player's initial bind point at the map's start.
fn arrival_world(env: &Env, doc: &MapDocument) -> (World, u16) {
    let grid = MapGrid::from_map_with(doc, Some(&env.footprints)).unwrap();
    let mut world = World::new(grid, env.jobs.clone());
    world.platform = 1;
    world.place_campaign_objects(doc);
    world.loot.catalog = Some(sf_game::LootCatalog::from_database(&env.database));
    world.units = Some(std::sync::Arc::new(UnitCatalog::from_database(
        &env.database,
    )));
    world.populate_from_map(doc, &UnitCatalog::from_database(&env.database));
    world.add_bind_point(BindPoint::at(1, Cell::new(131, 116)));
    let hero = world.spawn_figure(0, Cell::new(114, 23), 1).unwrap();
    (world, hero)
}

#[test]
fn a_save_on_liannon_loads_back_to_liannon() {
    let Some(env) = env() else {
        eprintln!("skipped: no install or corpus");
        return;
    };
    let Some((doc, _map)) = liannon(&env) else {
        eprintln!("skipped: no 001_liannon.map");
        return;
    };
    let (world, hero) = arrival_world(&env, &doc);
    let spec = FreshSpec {
        player: "Grarg".into(),
        map_path: retail_map_path(Path::new("x/map/Campaign/001_liannon.map")),
        label: "QUICKSAVE".into(),
        timestamp: 1_000_000_000,
        avatar: Some(hero),
    };
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let bytes = build_save(&inputs, &Overrides::default()).unwrap();

    // The map's path in the dump, the platform number in the player database's bind point.
    let parsed = sf_save::SaveFile::parse(&bytes).unwrap();
    assert!(
        parsed
            .dump_names()
            .iter()
            .any(|n| n.eq_ignore_ascii_case("001_liannon.sav")),
        "the dump is named after the map, got {:?}",
        parsed.dump_names()
    );
    let db = parsed.dump("DB.sav").unwrap();
    let bind = db.chunk(0x815, 0).unwrap();
    assert_eq!(bind.version, 4);
    assert_eq!(
        sf_gamesave::herosave::decode_bind_points(&bind.payload).unwrap(),
        vec![BindPoint::at(1, Cell::new(131, 116))]
    );
    // The retail T-001 start save's payload is the same layout: `01 00 | {63, 62, 249}`.
    assert_eq!(
        sf_gamesave::herosave::decode_bind_points(&[
            0x01, 0x00, 0x3f, 0x00, 0x00, 0x00, 0x3e, 0x00, 0xf9, 0x00
        ])
        .unwrap(),
        vec![BindPoint {
            platform: 63,
            x: 62,
            y: 249
        }]
    );
    // A payload that is not a whole list is refused, not guessed at.
    assert_eq!(
        sf_gamesave::herosave::decode_bind_points(&[0x01, 0x00, 0x3f, 0x00]).map(|v| v.len()),
        None
    );

    let dir = std::env::temp_dir().join(format!("sf-liannon-save-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("Grarg~QUICKSAVE.sav");
    std::fs::write(&file, &bytes).unwrap();
    let corpus = env.corpus.clone();
    let read_map = move |path: &str| std::fs::read(corpus.join(path.replace('\\', "/"))).ok();
    let ctx = LoadContext {
        jobs: env.jobs.clone(),
        footprints: Some(&env.footprints),
        map_bytes: &read_map,
    };
    let (loaded, session) = sf_gamesave::load_file(&file, &ctx).unwrap();
    assert_eq!(session.map_path(), "map\\Campaign\\001_liannon.map");
    assert_eq!(loaded.portals.len(), 3, "Liannon's three portals");
    assert!(loaded.portal_at(Cell::new(112, 23)).is_some());
    assert_eq!(
        loaded.bind_points,
        vec![BindPoint::at(1, Cell::new(131, 116))]
    );
    let hero = loaded
        .figures()
        .find(|(_, f)| !f.is_free() && f.owner == 1 && f.unit_id == 0)
        .map(|(i, _)| i)
        .expect("the avatar is in the save");
    assert_eq!(loaded.figure(hero).unwrap().cell, Cell::new(114, 23));

    // An unchanged load writes the file back byte for byte.
    let again = session.save(&loaded).unwrap();
    assert_eq!(again, bytes);
    let _ = std::fs::remove_dir_all(&dir);
}
