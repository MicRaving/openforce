// SPDX-License-Identifier: GPL-3.0-or-later
//! LUA-55-PLAN §6.2, test 2: a campaign map pumped 300 ticks with the platform's scripts as
//! (a) the original Lua 4.0 sources and (b) their migrated Lua 5.5 forms ends in the same state.
//!
//! The scripts are fed through `SFSA_SOURCE_DIR`, the host's own "readable sources" override
//! (`runtime::run_file`), so both runs execute *sources*; the retail bytecode (which differs
//! from the loose sources in 104 files) is not the baseline here, see the plan.
//!
//! The state is hashed from the world (`World::state_hash`), the encoded state-machine table
//! (the save payload), the script errors, the log and the engine warnings.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_game::{GridPlanner, MapGrid, World};
use sf_scriptapi::ScriptApi;

const TICKS: u32 = 300;

fn lua_sources() -> Option<PathBuf> {
    let p = std::env::var_os("SPELLFORCE_LUA_SOURCES")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"D:\spellforce_reconstruction\game_data\lua_sources"));
    p.join("script").is_dir().then_some(p)
}

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x.eq_ignore_ascii_case("lua")) {
            out.push(p);
        }
    }
}

/// Migrate every source the 4.0 parser accepts into a scratch folder; any failure is a test
/// failure (a half-migrated tree would silently fall back to bytecode).
fn migrate_tree(src: &Path) -> PathBuf {
    let out = std::env::temp_dir().join("openforce-lua55-equivalence");
    let _ = std::fs::remove_dir_all(&out);
    let mut files = Vec::new();
    walk(src, &mut files);
    for f in files {
        let bytes = std::fs::read(&f).unwrap();
        if sf_lua::check("x", &bytes).is_err() {
            continue;
        }
        let rel = f.strip_prefix(src).unwrap();
        let m = sf_luamigrate::migrate(&rel.display().to_string(), &bytes)
            .unwrap_or_else(|e| panic!("{}: {e}", f.display()));
        let target = out.join(rel);
        std::fs::create_dir_all(target.parent().unwrap()).unwrap();
        std::fs::write(target, m.text).unwrap();
    }
    out
}

fn world_of(install: &Path, map: &Path) -> Option<(World, u32)> {
    let doc = sf_map::MapDocument::load(map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap();
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut world = World::new(grid, common::job_table(install));
    let platform = sf_game::CampaignTables::from_database(&db)
        .platform_of_map(&map.to_string_lossy())
        .unwrap_or(0);
    world.platform = platform;
    world.place_campaign_objects(&doc);
    world.buildings = sf_game::buildings::Buildings::from_map(&doc);
    world.init_rts(
        &doc,
        Some(Arc::new(sf_game::rts::RtsCatalog::from_database(&db))),
        None,
    );
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    Some((world, platform))
}

/// The 5.5 executor words a runtime error with more detail than 4.0 ("line 19: attempt to call
/// a nil value (global or local 'x')" against "attempt to call a nil value"). The words are a
/// diagnostic, not state; compare the part both dialects share.
fn wording(message: &str) -> String {
    let mut m = message.to_string();
    if let Some(i) = m.find("line ") {
        let digits = m[i + 5..].chars().take_while(char::is_ascii_digit).count();
        if digits > 0 && m[i + 5 + digits..].starts_with(": ") {
            m.replace_range(i..i + 5 + digits + 2, "");
        }
    }
    let m = m.split(" (").next().unwrap_or(&m);
    m.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn fnv(h: &mut u64, bytes: &[u8]) {
    for &b in bytes {
        *h ^= u64::from(b);
        *h = h.wrapping_mul(0x100_0000_01b3);
    }
}

/// Run the map with the scripts read from `sources` (`None`: the paks' bytecode); the state hash
/// and the number of machines.
fn run(install: &Path, map: &Path, sources: Option<&Path>) -> Option<(u64, usize, usize)> {
    match sources {
        Some(dir) => std::env::set_var("SFSA_SOURCE_DIR", dir),
        None => std::env::remove_var("SFSA_SOURCE_DIR"),
    }
    let (mut world, platform) = world_of(install, map)?;
    let mut api = ScriptApi::new(install, platform).expect("script host");
    let figures: Vec<sf_scriptapi::loader::FigureScript> = api
        .script_npcs()
        .into_iter()
        .filter(|&n| n > 22)
        .map(|npc_id| sf_scriptapi::loader::FigureScript {
            npc_id,
            x: 100,
            y: 100,
        })
        .collect();
    let script_clock = std::time::Instant::now();
    api.load(&figures);
    let mut script_time = script_clock.elapsed();
    if world.avatar().is_none() {
        let slot = world.free_slot().expect("a free figure slot");
        let mut figure = sf_game::Figure {
            owner: 1,
            cell: sf_game::Cell::new(100, 100),
            ..sf_game::Figure::default()
        };
        figure.job.task = sf_game::figure::KIND_AVATAR;
        world.insert(slot, figure);
    }
    for _ in 0..TICKS {
        world.step(&mut GridPlanner);
        let pumped = std::time::Instant::now();
        api.pump(&mut world);
        script_time += pumped.elapsed();
    }
    let mut h = 0xcbf2_9ce4_8422_2325u64;
    let tag = sources.map_or("bytecode".to_string(), |d| {
        d.file_name().unwrap().to_string_lossy().into_owned()
    });
    eprintln!("  [{tag}] script time (load + pump) {script_time:?}");
    fnv(&mut h, &world.state_hash().to_le_bytes());
    eprintln!("  [{tag}] world {:016x}", world.state_hash());
    if let Ok(chunks) = api.export_chunks() {
        let mut m = 0xcbf2_9ce4_8422_2325u64;
        fnv(&mut m, &chunks.machines.encode());
        eprintln!("  [{tag}] machines {m:016x}");
        fnv(&mut h, &chunks.machines.encode());
        if let Ok(dir) = std::env::var("LUA55_DUMP") {
            static N: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            let n = N.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let _ = std::fs::write(
                std::path::Path::new(&dir).join(format!("{tag}.{n}.machines.bin")),
                chunks.machines.encode(),
            );
        }
    }
    if let Ok(dir) = std::env::var("LUA55_DUMP") {
        let _ = std::fs::write(
            std::path::Path::new(&dir).join(format!("{tag}.log")),
            api.log().join("\n"),
        );
        let warnings: Vec<String> = api
            .warnings()
            .iter()
            .map(|w| format!("{}|{}|{}", w.platform, w.file, w.message))
            .collect();
        let _ = std::fs::write(
            std::path::Path::new(&dir).join(format!("{tag}.warnings")),
            warnings.join("\n"),
        );
    }
    for (file, msg) in api.errors() {
        fnv(&mut h, format!("{file}|{msg}\n").as_bytes());
    }
    for line in api.log() {
        fnv(&mut h, line.as_bytes());
    }
    for w in api.warnings() {
        fnv(
            &mut h,
            format!("{}|{}|{}\n", w.platform, w.file, wording(&w.message)).as_bytes(),
        );
    }
    let machines = api.model().machines.len();
    let errors = api.errors().len();
    Some((h, machines, errors))
}

fn check(maps: &[&str]) {
    let (Some(install), Some(corpus), Some(src)) =
        (common::install_root(), common::corpus_root(), lua_sources())
    else {
        eprintln!("skipped: no install, corpus or lua_sources");
        return;
    };
    // The scripts seed their random stream from the wall clock; pin it (see `now_secs`).
    std::env::set_var("OPENFORCE_LUA_FIXED_TIME", "1700000000");
    let migrated = migrate_tree(&src);
    // LUA55_ONLY=<substring>: run only the maps whose path contains it (chunked inventories).
    let only = std::env::var("LUA55_ONLY").ok().filter(|v| !v.is_empty());
    // The bytecode run is the slow third leg and is only informative; LUA55_BYTECODE=1 adds it.
    let with_bytecode = std::env::var_os("LUA55_BYTECODE").is_some() || maps.len() <= 3;
    let mut failures: Vec<String> = Vec::new();
    let mut compared = 0usize;
    for relative in maps {
        if only
            .as_ref()
            .is_some_and(|o| !relative.contains(o.as_str()))
        {
            continue;
        }
        let map = corpus.join(relative);
        if !map.is_file() {
            eprintln!("skipped: {relative} not in the corpus");
            continue;
        }
        let t = std::time::Instant::now();
        let Some(a) = run(&install, &map, Some(&src)) else {
            eprintln!("skipped: {relative} does not build");
            continue;
        };
        let ta = t.elapsed();
        let b = run(&install, &map, Some(&migrated)).expect("the migrated run builds too");
        let tb = t.elapsed() - ta;
        if std::env::var_os("LUA55_REPEAT").is_some() {
            let again = run(&install, &map, Some(&src));
            eprintln!("  4.0 sources again: {again:?} (first {a:?})");
        }
        let c = if with_bytecode {
            run(&install, &map, None)
        } else {
            None
        };
        eprintln!(
            "{relative}: 4.0 sources {:016x} ({} machines, {} errors, {ta:?}) | 5.5 migrated {:016x} ({} machines, {} errors, {tb:?}) | bytecode {:?}",
            a.0, a.1, a.2, b.0, b.1, b.2, c
        );
        compared += 1;
        if a != b {
            failures.push(format!(
                "{relative}: the migrated scripts end in another state"
            ));
        } else if a.1 == 0 {
            failures.push(format!(
                "{relative}: no machines, the comparison proves nothing"
            ));
        }
    }
    std::env::remove_var("SFSA_SOURCE_DIR");
    eprintln!("compared {compared} maps, {} differ", failures.len());
    for f in &failures {
        eprintln!("DIFFERS {f}");
    }
    assert!(failures.is_empty(), "{failures:#?}");
}

#[test]
#[ignore = "heavy: runs every migrated script twice, about 1 min"]
fn migrated_scripts_end_in_the_same_state() {
    check(&[
        "map/campaign/005_wildland_pass.map",
        "map/campaign2/P108_Fastholme.map",
        "map/campaign3/P210_The_Clockwork_Crypts.map",
    ]);
}

#[test]
#[ignore = "builds every campaign map three times; run for the LUA-55 inventory"]
fn every_campaign_map_migrates_to_the_same_state() {
    let Some(corpus) = common::corpus_root() else {
        return;
    };
    let mut all = Vec::new();
    for dir in ["campaign", "campaign2", "campaign3"] {
        let mut maps: Vec<PathBuf> = std::fs::read_dir(corpus.join("map").join(dir))
            .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
            .unwrap_or_default();
        maps.sort();
        for m in maps {
            if m.extension().is_some_and(|x| x.eq_ignore_ascii_case("map")) {
                all.push(format!(
                    "map/{dir}/{}",
                    m.file_name().unwrap().to_string_lossy()
                ));
            }
        }
    }
    let refs: Vec<&str> = all.iter().map(String::as_str).collect();
    check(&refs);
}
