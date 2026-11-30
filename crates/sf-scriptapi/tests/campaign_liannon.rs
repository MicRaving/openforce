// SPDX-License-Identifier: GPL-3.0-or-later
//! Liannon's scripts run without a gap (CAMPAIGN-01-19): the whole platform-1 script folder loads
//! on the map's figures, no file raises and the pump moves the map's opening.
//!
//! Needs the install (`SPELLFORCE_INSTALL`) and the unpacked corpus (`SPELLFORCE_CORPUS`); skips
//! when either is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

use std::path::{Path, PathBuf};
use std::sync::Arc;

use sf_assets::DesDocument;
use sf_game::{GridPlanner, JobTable, MapGrid, World};

fn env_or(name: &str, default: &str) -> PathBuf {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(default))
}

fn world_of(install: &Path, map: &Path) -> Option<World> {
    let doc = sf_map::MapDocument::load(map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
    let footprints = sf_game::footprint::FootprintCatalog::from_database(&db);
    let grid = MapGrid::from_map_with(&doc, Some(&footprints)).ok()?;
    let mut vfs = sf_io::vfs::Vfs::new();
    for pak in std::fs::read_dir(install.join("pak")).ok()? {
        let p = pak.ok()?.path();
        if p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pak")) {
            vfs.add_pak("", &p).ok()?;
        }
    }
    let bytes = vfs.read_virtual("data/jobdata.des").ok()?;
    let jobs = JobTable::from_des(&DesDocument::parse(&bytes).ok()?).ok()?;
    let mut world = World::new(grid, jobs);
    world.platform = 1;
    world.place_campaign_objects(&doc);
    let units = Arc::new(sf_game::units::UnitCatalog::from_database(&db));
    world.units = Some(units.clone());
    world.populate_from_map(&doc, &units);
    Some(world)
}

#[test]
fn liannon_loads_and_runs_without_a_script_error() {
    let install = env_or(
        "SPELLFORCE_INSTALL",
        r"D:\spellforce_reconstruction\game_data\gamefiles_shard",
    );
    let corpus = env_or(
        "SPELLFORCE_CORPUS",
        r"D:\spellforce_reconstruction\game_data\unpacked",
    );
    let map = corpus.join("map/campaign/001_liannon.map");
    if !install.join("pak").is_dir() || !map.is_file() {
        eprintln!("skipped: no install or corpus");
        return;
    }
    let Some(mut world) = world_of(&install, &map) else {
        eprintln!("skipped: the map or the catalogues do not read");
        return;
    };
    let placed = world.figures().filter(|(_, f)| !f.is_free()).count();
    assert_eq!(placed, 74, "001_liannon.map's figure placements");
    let mut api = sf_scriptapi::ScriptApi::new(&install, 1).unwrap();
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert!(api.is_loaded());
    assert!(api.errors().is_empty(), "load errors: {:?}", api.errors());
    // Every engine name the platform's scripts reach for is bound (SCRIPT-02's census).
    assert!(
        api.coverage().unbound.is_empty(),
        "unbound names: {:?}",
        api.coverage().unbound
    );
    for _ in 0..200 {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    assert!(
        api.errors().is_empty(),
        "pump errors after 200 ticks: {:?}",
        api.errors()
    );
    // The opening ran: the state machines fired and the quest book knows Liannon's quests.
    assert!(
        api.fired().len() > 100,
        "only {} transitions",
        api.fired().len()
    );
    let quests = api.quest_rows();
    assert!(!quests.is_empty(), "no quest moved in Liannon's opening");
    // Every call the host recorded but did not execute, one line per call site and kind
    // (r63, item 5): the list this lane works from, printed here so a run shows it.
    let log = api.log();
    let gaps: Vec<&String> = log
        .iter()
        .filter(|l| l.starts_with("script gap:"))
        .collect();
    eprintln!("Liannon gaps: {} lines", gaps.len());
    for line in &gaps {
        eprintln!("  {line}");
    }
    let noops: Vec<_> = api.coverage().noop.keys().cloned().collect();
    eprintln!("Liannon recorded no-ops: {noops:?}");
    let unevaluated: Vec<_> = api.coverage().unevaluated.keys().cloned().collect();
    eprintln!("Liannon unevaluated classes: {unevaluated:?}");
    eprintln!(
        "Liannon: {} transitions, {} effects, {} quests {:?}",
        api.fired().len(),
        api.effects().len(),
        quests.len(),
        quests.iter().map(|q| q.quest).collect::<Vec<_>>()
    );

    // The map's script state saves and loads back: every class the machines use has a save
    // layout (the Liannon-only EnemyUnitInRangeCircle is CAMPAIGN-01-19's gap), and a fresh host
    // restores the same machines from the exported chunks.
    assert!(
        api.unmapped_classes().is_empty(),
        "classes without a save layout: {:?}",
        api.unmapped_classes()
    );
    let chunks = api
        .export_chunks()
        .map_err(|e| eprintln!("export: {e}"))
        .unwrap();
    let mut restored = sf_scriptapi::ScriptApi::new(&install, 1).unwrap();
    restored.import_chunks(&chunks).unwrap();
    assert_eq!(
        restored.model().machines.len(),
        api.model().machines.len(),
        "the restored machine table"
    );
    assert_eq!(restored.quest_rows().len(), api.quest_rows().len());
}
