// SPDX-License-Identifier: GPL-3.0-or-later
//! The campaign maps past the Shiel (CAMPAIGN-MAPS): every shipped campaign map loads as its
//! table-2052 platform without a gap, and its whole state-machine table exports and encodes into a
//! payload the retail-measured layout (`sf-save`'s `0x1770`) decodes again.
//!
//! * `maps_past_the_shiel_save_their_machines` covers three maps that between them use every
//!   class the later maps added to the save table (the built-building condition, the client-state
//!   conditions, the clan attack, the end of the game and the special object list).
//! * `all_campaign_maps_inventory` (ignored: about four minutes) walks every map of the three
//!   campaigns, pumps its scripts and prints the table behind the CAMPAIGN-MAPS inventory.
//!
//! Corpus tests: they skip when the install or the unpacked corpus is absent.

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

fn database(install: &Path) -> sf_data::Database {
    sf_data::Database::load(&install.join("data").join("GameData.cff")).unwrap()
}

/// The map's world, its table-2052 platform and the game database.
fn world_of(install: &Path, map: &Path) -> Option<(World, u32, sf_data::Database)> {
    let doc = sf_map::MapDocument::load(map).ok()?;
    let db = database(install);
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
    Some((world, platform, db))
}

/// A host with the platform's whole script folder loaded, every scripted npc standing on the map
/// and one avatar figure for the scenes that wait on `FigureAlive{Avatar}`.
fn host_of(install: &Path, world: &mut World, platform: u32) -> ScriptApi {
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
    api.load(&figures);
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
    api
}

/// The export must encode into a payload the retail layout decodes, and keep every machine.
fn assert_saveable(api: &ScriptApi, stem: &str) {
    assert!(
        api.unmapped_classes().is_empty(),
        "{stem}: classes without a save layout: {:?}",
        api.unmapped_classes()
    );
    let chunks = api
        .export_chunks()
        .unwrap_or_else(|e| panic!("{stem} exports its machine table: {e}"));
    let payload = chunks.machines.encode();
    let decoded = sf_save::gdstates::GdStateMachineTable::decode(
        &payload,
        sf_save::gdstates::GD_STATE_MACHINES_VERSION,
    )
    .unwrap_or_else(|e| panic!("{stem}'s table is not the retail layout: {e}"));
    assert_eq!(
        decoded.entry_count(),
        api.model().machines.len(),
        "{stem}'s machines survive the encode"
    );
}

fn run_map(install: &Path, relative: &str, ticks: u32) -> Option<(ScriptApi, String)> {
    let map: PathBuf = common::corpus_map(relative)?;
    let (mut world, platform, _) = world_of(install, &map)?;
    assert_ne!(platform, 0, "{relative} is a table-2052 platform");
    let stem = map.file_stem().unwrap().to_string_lossy().to_string();
    let mut api = host_of(install, &mut world, platform);
    assert!(
        api.errors().is_empty(),
        "{stem} raised on load: {:?}",
        api.errors()
    );
    for _ in 0..ticks {
        world.step(&mut GridPlanner);
        api.pump(&mut world);
    }
    Some((api, stem))
}

/// Three maps that between them name every class the later maps needed: Wildland Pass
/// (`PlayerHasBuiltBuilding`), Fastholme (`SpecialSetObject`) and the Clockwork Crypts (the
/// client-state conditions, `KillNpc` and `UISoundEvent`).
#[test]
fn maps_past_the_shiel_save_their_machines() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    for relative in [
        "map/campaign/005_wildland_pass.map",
        "map/campaign2/P108_Fastholme.map",
        "map/campaign3/P210_The_Clockwork_Crypts.map",
    ] {
        let Some((api, stem)) = run_map(&install, relative, 0) else {
            eprintln!("skipped: {relative} not in the corpus");
            continue;
        };
        assert_saveable(&api, &stem);
        let cov = api.coverage();
        assert!(cov.unbound.is_empty(), "{stem} unbound: {:?}", cov.unbound);
        assert!(
            cov.unevaluated.is_empty(),
            "{stem} unevaluated: {:?}",
            cov.unevaluated
        );
    }
}

/// The table behind CAMPAIGN-MAPS: every campaign map, its platform, the coverage buckets and the
/// save round trip, after 300 ticks. Ignored because it builds 47 worlds.
#[test]
#[ignore = "loads all three campaigns; run for the CAMPAIGN-MAPS inventory"]
fn all_campaign_maps_inventory() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: no install");
        return;
    };
    let Some(corpus) = common::corpus_root() else {
        eprintln!("skipped: no corpus");
        return;
    };
    let mut failures = Vec::new();
    for dir in ["campaign", "campaign2", "campaign3"] {
        let mut maps: Vec<PathBuf> = std::fs::read_dir(corpus.join("map").join(dir))
            .map(|rd| rd.filter_map(|e| e.ok().map(|e| e.path())).collect())
            .unwrap_or_default();
        maps.sort();
        for map in maps {
            let stem = map.file_stem().unwrap().to_string_lossy().to_string();
            let relative = format!("map/{dir}/{stem}.map");
            let Some((mut world, platform, _)) = world_of(&install, &map) else {
                failures.push(format!("{stem}: the map does not build"));
                continue;
            };
            let mut api = host_of(&install, &mut world, platform);
            for _ in 0..TICKS {
                world.step(&mut GridPlanner);
                api.pump(&mut world);
            }
            let cov = api.coverage();
            let roundtrip = api
                .export_chunks()
                .map(|c| {
                    sf_save::gdstates::GdStateMachineTable::decode(
                        &c.machines.encode(),
                        sf_save::gdstates::GD_STATE_MACHINES_VERSION,
                    )
                    .map(|t| t.entry_count())
                })
                .map_err(|e| e.to_string());
            println!(
                "{stem}\tplatform {platform}\tfigures {}\tmachines {}\tbound {}\tnoop {}\tunbound {}\tunevaluated {}\tunmapped {:?}\troundtrip {:?}",
                api.script_npcs().iter().filter(|&&n| n > 22).count(),
                api.model().machines.len(),
                cov.bound.len(),
                cov.noop.len(),
                cov.unbound.len(),
                cov.unevaluated.len(),
                api.unmapped_classes(),
                roundtrip,
            );
            if !api.errors().is_empty() {
                failures.push(format!("{stem}: load errors {:?}", api.errors()));
            }
            if !cov.unbound.is_empty() || !cov.unevaluated.is_empty() {
                failures.push(format!(
                    "{relative}: unbound {:?}, unevaluated {:?}",
                    cov.unbound, cov.unevaluated
                ));
            }
            if !api.unmapped_classes().is_empty() {
                failures.push(format!(
                    "{relative}: no save layout for {:?}",
                    api.unmapped_classes()
                ));
            }
            if !matches!(roundtrip, Ok(Ok(_))) {
                failures.push(format!("{relative}: {roundtrip:?}"));
            }
        }
    }
    assert!(failures.is_empty(), "campaign maps: {failures:#?}");
}
