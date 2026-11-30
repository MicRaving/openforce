// SPDX-License-Identifier: GPL-3.0-or-later
//! Cutscenes on campaign maps other than Greyfell (CUTSCENE-01): p4 Leafshade's lookout-goblin
//! scene, triggered by a player figure walking into its area, and p209 Kathai's opening scene,
//! triggered by the platform script's own first flag. Each must begin, deliver every camera
//! program (whose spline files read and parse), play its lines and end; no script raises, and a
//! nil global in a *different* file is a named warning (SCRIPT-02-02), not an error.
//!
//! Skips when the install or the corpus is absent.

#![allow(
    clippy::unwrap_used,
    clippy::expect_used,
    clippy::panic,
    clippy::indexing_slicing
)]

mod common;

use std::sync::Arc;

use sf_game::{Cell, Figure, GridPlanner, MapGrid, World};
use sf_scriptapi::cutscene::CutsceneEvent;
use sf_scriptapi::ScriptApi;

struct Run {
    api: ScriptApi,
    world: World,
    platform: u32,
    begins: u64,
    ends: u64,
    cameras: Vec<String>,
    lines: usize,
}

fn world_of(
    install: &std::path::Path,
    map: &std::path::Path,
) -> Option<(World, u32, sf_data::Database)> {
    let doc = sf_map::MapDocument::load(map).ok()?;
    let db = sf_data::Database::load(&install.join("data").join("GameData.cff")).ok()?;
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
    world.set_battle_rules(sf_game::BattleRules::from_database(&db));
    world.populate_from_map(&doc, &units);
    Some((world, platform, db))
}

fn run_map(
    install: &std::path::Path,
    corpus: &std::path::Path,
    relative: &str,
    trigger: Option<Cell>,
    max_ticks: u64,
) -> Option<Run> {
    run_map_probe(
        install,
        corpus,
        relative,
        trigger,
        max_ticks,
        true,
        &mut |_, _, _| {},
    )
}

fn run_map_probe(
    install: &std::path::Path,
    corpus: &std::path::Path,
    relative: &str,
    trigger: Option<Cell>,
    max_ticks: u64,
    stop_after_first: bool,
    probe: &mut dyn FnMut(u64, &mut World, &[CutsceneEvent]),
) -> Option<Run> {
    let map = corpus.join(relative);
    if !map.is_file() {
        return None;
    }
    let (mut world, platform, _db) = world_of(install, &map)?;
    assert_ne!(platform, 0, "{relative} is a table-2052 platform");
    // Every `CreateCutScene` begins with `FigureAlive{Avatar}` (CUTSCENE-01-01), and a headless
    // world has no player-created avatar yet: put one on the map, at the trigger's cell when the
    // scene waits for a player figure there.
    let cell = trigger.unwrap_or(Cell::new(117, 454));
    match world.avatar() {
        Some(avatar) => {
            if let Some(f) = world.figure_mut(avatar) {
                f.cell = cell;
                f.destination = cell;
            }
        }
        None => {
            let slot = world.free_slot().expect("a free figure slot");
            let mut figure = Figure {
                owner: 1,
                cell,
                ..Figure::default()
            };
            figure.job.task = sf_game::figure::KIND_AVATAR;
            world.insert(slot, figure);
        }
    }
    let mut api = ScriptApi::new(install, platform).expect("script host");
    api.load(&sf_scriptapi::loader::figures_of(&world));
    assert!(
        api.errors().is_empty(),
        "{relative} load errors: {:?}",
        api.errors()
    );
    let mut run = Run {
        api,
        world,
        platform,
        begins: 0,
        ends: 0,
        cameras: Vec::new(),
        lines: 0,
    };
    for _ in 0..max_ticks {
        run.world.step(&mut GridPlanner);
        run.api.pump(&mut run.world);
        let events = run.api.take_cutscene_events();
        probe(run.world.tick, &mut run.world, &events);
        for e in events {
            match e {
                CutsceneEvent::Begin { .. } => run.begins += 1,
                CutsceneEvent::End { .. } => run.ends += 1,
                CutsceneEvent::Camera(c) => run.cameras.push(c.script),
                CutsceneEvent::Line(_) => run.lines += 1,
            }
        }
        if run.begins > 0 && run.ends > 0 && stop_after_first {
            break;
        }
    }
    assert!(
        run.api.errors().is_empty(),
        "{relative} pump errors: {:?}",
        run.api.errors()
    );
    Some(run)
}

fn check_programs(run: &Run) {
    assert!(!run.cameras.is_empty(), "no camera program arrived");
    let mut splines = 0;
    for program in &run.cameras {
        let script = sf_script::camera_program::parse(program)
            .unwrap_or_else(|e| panic!("camera program of p{}: {e}\n{program}", run.platform));
        for call in script.calls() {
            if call.verb == "ScriptAddSpline" {
                let path = call.text_arg().expect("a spline file");
                let text = run
                    .api
                    .camera_spline(path)
                    .unwrap_or_else(|| panic!("p{}: spline {path} not in the paks", run.platform));
                let spline = sf_script::motion_spline::parse(&text)
                    .unwrap_or_else(|e| panic!("p{}: spline {path}: {e}", run.platform));
                assert!(
                    spline.points().len() >= 2,
                    "p{}: {path} has {} points",
                    run.platform,
                    spline.points().len()
                );
                for p in spline.points() {
                    assert!(
                        p.position()
                            .is_some_and(|v| v.iter().all(|x| x.is_finite())),
                        "p{}: {path} has a point without a position",
                        run.platform
                    );
                }
                splines += 1;
            }
        }
    }
    // The cutscene's end program is `ScriptDeactivateControllers` without a spline; every scene
    // must still have brought at least one flight.
    assert!(splines > 0, "p{}: no camera flight", run.platform);
}

#[test]
fn leafshades_lookout_goblin_scene_runs_and_its_cameras_read() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(corpus) = common::corpus_root() else {
        eprintln!("skipped: corpus not found");
        return;
    };
    let Some(run) = run_map(
        &install,
        &corpus,
        "map/campaign/003_leafshade.map",
        Some(Cell::new(171, 214)),
        1600,
    ) else {
        eprintln!("skipped: map 003_leafshade.map not found");
        return;
    };
    assert_eq!(run.platform, 4, "003_leafshade -> platform 4");
    assert!(run.begins >= 1, "the lookout-goblin scene began");
    assert!(run.ends >= 1, "and ended");
    assert!(run.lines >= 2, "its two lines played: {}", run.lines);
    check_programs(&run);
}

#[test]
fn kathais_opening_scene_runs_and_its_cameras_read() {
    let Some(install) = common::install_root() else {
        eprintln!("skipped: install not found");
        return;
    };
    let Some(corpus) = common::corpus_root() else {
        eprintln!("skipped: corpus not found");
        return;
    };
    let Some(run) = run_map(
        &install,
        &corpus,
        "map/campaign3/P209_Kathai.map",
        None,
        2400,
    ) else {
        eprintln!("skipped: map P209_Kathai.map not found");
        return;
    };
    assert_eq!(run.platform, 209, "P209_Kathai -> platform 209");
    assert!(run.begins >= 1, "the opening scene began");
    assert!(run.ends >= 1, "and ended");
    assert!(run.lines >= 3, "its lines played: {}", run.lines);
    check_programs(&run);
    // A nil global in a file of this platform is a warning and never a load error
    // (SCRIPT-02-02); whether `n8598.lua` is loaded depends on its figure standing on the map.
    assert!(run.api.errors().is_empty(), "{:?}", run.api.errors());
}

/// F8: the Shiel's opening is Einar's homecoming scene (`n1957_CutsceneEinar.lua`, begun by quest
/// 87, which the platform script starts), not the Utran scene `n2873_CutsceneIllirias.lua`
/// (whose begin needs the fortress cleared of enemies: the battle rules must be on for
/// `EnemyUnitInRange` to see any). The scene plays its five lines and four flights in order,
/// walks the avatar to (151, 420) and ends; Einar stays where he stands.
#[test]
fn the_shiels_opening_is_einars_scene() {
    let (Some(install), Some(corpus)) = (common::install_root(), common::corpus_root()) else {
        return;
    };
    let mut tags = Vec::new();
    let Some(run) = run_map_probe(
        &install,
        &corpus,
        "map/campaign/004_the_shiel.map",
        Some(Cell::new(153, 418)),
        900,
        true,
        &mut |_, _, events| {
            for e in events {
                if let CutsceneEvent::Line(l) = e {
                    tags.push((l.npc, l.tag.clone()));
                }
            }
        },
    ) else {
        return;
    };
    assert_eq!(run.begins, 1);
    assert_eq!(run.ends, 1, "the scene ends");
    assert_eq!(
        tags.iter().map(|(n, _)| *n).collect::<Vec<_>>(),
        [1957; 5],
        "Einar speaks all five lines: {tags:?}"
    );
    assert!(tags[0].1.starts_with("cuteinarShiel001"));
    // Four flights and the end program.
    let flights = run
        .cameras
        .iter()
        .filter(|c| c.contains("ScriptAddSpline"))
        .count();
    assert_eq!(flights, 5, "{:?}", run.cameras);
    assert!(run.cameras.iter().all(|c| !c.contains("Illirias")));
    let avatar = run
        .world
        .avatar()
        .and_then(|a| run.world.figure(a))
        .unwrap();
    assert_eq!(
        avatar.cell,
        Cell::new(151, 420),
        "Einar's Goto walks the avatar"
    );
}
