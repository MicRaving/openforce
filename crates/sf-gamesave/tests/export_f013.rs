// SPDX-License-Identifier: GPL-3.0-or-later
//! FEATURE-013 (SAVE-01-T36): do the saves OpenForce writes have the shape the original's own
//! saves have? A fresh Greyfell save and a re-saved retail save are compared, chunk by chunk
//! (container, id, slot, version, length class), against every retail save in the owner's SAVE
//! folder (read-only; `OPENFORCE_RETAIL_SAVES` names another folder). A retail save is one with
//! no OpenForce trailer (`0x1B5A` of ours). Skips when the install or the saves are absent.
//! Writes nothing.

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
use sf_game::{Cell, JobTable, MapGrid, World};
use sf_gamesave::fresh::{
    build_save, compare_saves, retail_map_path, ChunkVerdict, FreshInputs, FreshSpec, Overrides,
};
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
    catalog: FootprintCatalog,
    units: UnitCatalog,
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
    let catalog = FootprintCatalog::from_database(&database);
    let units = UnitCatalog::from_database(&database);
    Some(Env {
        corpus,
        jobs,
        database,
        catalog,
        units,
    })
}

/// The world a fresh Greyfell game starts with: the map's figures and the hero on the start point.
fn fresh_world(env: &Env, doc: &MapDocument) -> (World, u16) {
    let grid = MapGrid::from_map_with(doc, Some(&env.catalog)).unwrap();
    let mut world = World::new(grid, env.jobs.clone());
    // The map's weather roulette (chunk `0x2C`, RENDER-03-19), as the app's own world build sets
    // it (`play::world::build_world`): the scheduler consumes its roll byte against these weights.
    world.set_weather_roulette(
        doc.views
            .byte_list
            .as_ref()
            .map(|b| b.values.clone())
            .unwrap_or_default(),
    );
    world.populate_from_map(doc, &env.units);
    let start = doc.views.start_points.first().unwrap();
    let hero = world
        .spawn_figure(0, Cell::new(start.w0, start.w1), 1)
        .unwrap();
    // The player's statistics record, as the app's start writes it (SAVE-01-T27: the engine's
    // placement 0x006BA730; the retail start save holds the human's lobby team 100).
    world.start_player_stats(1);
    (world, hero)
}

fn spec(hero: u16) -> FreshSpec {
    FreshSpec {
        player: "Grarg".into(),
        map_path: retail_map_path(Path::new("x/map/Campaign/000_Greyfell.map")),
        label: "000_Greyfell start".into(),
        timestamp: 1_000_000_000,
        avatar: Some(hero),
    }
}

fn greyfell() -> Option<(Env, MapDocument)> {
    let env = env()?;
    let map = env.corpus.join("map/Campaign/000_Greyfell.map");
    let doc = MapDocument::load(&map).ok()?;
    Some((env, doc))
}

fn retail_saves() -> Vec<(String, Vec<u8>)> {
    let dir = std::env::var_os("OPENFORCE_RETAIL_SAVES")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| {
            std::env::var_os("USERPROFILE")
                .map(|h| PathBuf::from(h).join("Documents/SpellForce/SAVE"))
        })
        .unwrap_or_default();
    let mut out = Vec::new();
    let mut stack = vec![dir];
    while let Some(d) = stack.pop() {
        for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
            let p = e.path();
            if p.is_dir() {
                stack.push(p);
            } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("sav")) {
                if let Ok(bytes) = std::fs::read(&p) {
                    // Ours carry the platform trailer; a retail save does not.
                    let ours = sf_save::SaveFile::parse(&bytes).ok().is_none_or(|f| {
                        f.chunks.iter().any(|c| {
                            c.base_id == sf_gamesave::platform::TRAILER_CHUNK
                                && c.payload.len()
                                    > 4 + 72
                                        * c.payload.get(..4).map_or(0, |b| {
                                            u32::from_le_bytes([b[0], b[1], b[2], b[3]]) as usize
                                        })
                        })
                    });
                    if !ours {
                        out.push((p.file_name().unwrap().to_string_lossy().into_owned(), bytes));
                    }
                }
            }
        }
    }
    out.sort();
    out
}

/// Every chunk a fresh OpenForce save holds is a chunk the original's saves hold, with a
/// version the original's saves have; what the original's saves hold and ours lacks is listed
/// (printed) per chunk id.
#[test]
fn a_fresh_save_has_the_shape_of_the_originals_saves() {
    let Some((env, doc)) = greyfell() else {
        println!("skip: install or corpus absent");
        return;
    };
    let retail = retail_saves();
    if retail.is_empty() {
        println!("skip: no retail saves");
        return;
    }
    let (world, hero) = fresh_world(&env, &doc);
    let spec = spec(hero);
    let inputs = FreshInputs {
        world: &world,
        doc: &doc,
        database: Some(&env.database),
        spec: &spec,
    };
    let bytes = build_save(&inputs, &Overrides::default()).unwrap();
    let mut ours_only: std::collections::BTreeMap<(String, u16, u16, u16), usize> =
        Default::default();
    let mut theirs_only: std::collections::BTreeMap<(String, u16, u16), usize> = Default::default();
    let mut differs_in_size: std::collections::BTreeMap<(u16, u16), usize> = Default::default();
    for (name, theirs) in &retail {
        let rows = compare_saves(&bytes, theirs).unwrap();
        for r in rows {
            let container = if r.container == "outer" {
                "outer"
            } else {
                "dump"
            };
            match r.verdict {
                ChunkVerdict::Extra { .. } => {
                    *ours_only
                        .entry((container.into(), r.id, r.slot, r.version))
                        .or_default() += 1;
                }
                ChunkVerdict::Missing { .. } => {
                    *theirs_only
                        .entry((container.into(), r.id, r.slot))
                        .or_default() += 1;
                }
                ChunkVerdict::Differs { ours, theirs, .. } if ours != theirs => {
                    *differs_in_size.entry((r.id, r.slot)).or_default() += 1;
                }
                _ => {}
            }
        }
        let _ = name;
    }
    println!("{} retail saves", retail.len());
    for ((c, id, slot, v), n) in &ours_only {
        println!(
            "ours only: {c} {id:04X} s{slot} v{v}: absent in {n} of {}",
            retail.len()
        );
    }
    for ((c, id, slot), n) in &theirs_only {
        println!(
            "retail only: {c} {id:04X} s{slot}: absent in ours, in {n} of {}",
            retail.len()
        );
    }
    // No chunk of ours is unknown to the original, or at another version: the trailer lives
    // inside the engine's own `0x1B5A`, which every retail save has.
    let own = sf_save::SaveFile::parse(&bytes).unwrap();
    let mut unknown = Vec::new();
    let mut wrong_version = Vec::new();
    let mut retail_versions: std::collections::BTreeMap<
        (bool, u16, u16),
        std::collections::BTreeSet<u16>,
    > = Default::default();
    for (_, theirs) in &retail {
        let f = sf_save::SaveFile::parse(theirs).unwrap();
        for c in f.chunks.iter().filter(|c| c.base_id != 0x24) {
            retail_versions
                .entry((true, c.base_id, c.slot))
                .or_default()
                .insert(c.version);
        }
        for name in f.dump_names() {
            if let Ok(d) = f.dump(&name) {
                for c in &d.chunks {
                    retail_versions
                        .entry((false, c.base_id, c.slot))
                        .or_default()
                        .insert(c.version);
                }
            }
        }
    }
    let mut check = |outer: bool, c: &sf_save::SaveChunk| match retail_versions
        .get(&(outer, c.base_id, c.slot))
    {
        None => unknown.push((outer, c.base_id, c.slot)),
        Some(v) if !v.contains(&c.version) => {
            wrong_version.push((outer, c.base_id, c.slot, c.version, v.clone()))
        }
        _ => {}
    };
    for c in own.chunks.iter().filter(|c| c.base_id != 0x24) {
        check(true, c);
    }
    for name in own.dump_names() {
        for c in &own.dump(&name).unwrap().chunks {
            check(false, c);
        }
    }
    println!("chunks of ours no retail save holds: {unknown:?}");
    println!("chunks of ours at a version no retail save has: {wrong_version:?}");
    assert!(unknown.is_empty(), "unknown to the original: {unknown:?}");
    assert!(
        wrong_version.is_empty(),
        "other versions: {wrong_version:?}"
    );
    // The trailer rides after the engine's list `u32 n` + `n x 72` (0x0078A910 reads the count
    // and `n` records and asks for nothing after them): the count is 0 and a chunk with the
    // trailer inside has the engine's chunk id and version.
    let trailer = own
        .chunks
        .iter()
        .find(|c| c.base_id == sf_gamesave::platform::TRAILER_CHUNK)
        .unwrap();
    assert_eq!(trailer.version, 1);
    assert_eq!(
        trailer.payload.get(..4),
        Some(&[0u8, 0, 0, 0][..]),
        "the engine's list is empty"
    );
}
